use std::time::Duration;

use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use http::header::{AUTHORIZATION, HeaderValue};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, client_async_tls, connect_async};

use crate::config::ConnectionConfig;
use crate::error::{DshError, Result};
use crate::transport::WsInbound;
use crate::transport::proxy::{open_http_connect_tunnel, resolve_http_proxy};

const WS_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

type NativeWs = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Native WebSocket outbound half (`tokio-tungstenite`).
pub struct WsSender {
  sink: SplitSink<NativeWs, Message>,
}

/// Native WebSocket inbound half (`tokio-tungstenite`).
pub struct WsReceiver {
  stream: SplitStream<NativeWs>,
}

impl WsSender {
  pub async fn send_text(&mut self, text: String) -> Result<()> {
    self
      .sink
      .send(Message::Text(text.into()))
      .await
      .map_err(|err| DshError::CarrierLost(format!("websocket send failed: {err}")))
  }

  pub async fn send_pong(&mut self, payload: Vec<u8>) -> Result<()> {
    self
      .sink
      .send(Message::Pong(payload.into()))
      .await
      .map_err(|err| DshError::CarrierLost(format!("websocket pong failed: {err}")))
  }

  pub async fn close(&mut self) {
    let _ = self.sink.send(Message::Close(None)).await;
    let _ = self.sink.close().await;
  }
}

impl WsReceiver {
  pub async fn recv(&mut self) -> Result<WsInbound> {
    loop {
      match self.stream.next().await {
        Some(Ok(Message::Text(text))) => return Ok(WsInbound::Text(text.to_string())),
        Some(Ok(Message::Ping(payload))) => return Ok(WsInbound::Ping(payload.to_vec())),
        Some(Ok(Message::Pong(_))) => continue,
        Some(Ok(Message::Binary(_))) => {
          return Err(DshError::Protocol(
            "server sent unexpected binary WebSocket frame".to_string(),
          ));
        }
        Some(Ok(Message::Close(frame))) => {
          let reason = frame.map(|f| format!("{} {}", f.code, f.reason));
          return Ok(WsInbound::Closed(reason));
        }
        Some(Ok(Message::Frame(_))) => continue,
        Some(Err(err)) => {
          return Err(DshError::CarrierLost(format!("websocket read failed: {err}")));
        }
        None => return Ok(WsInbound::Closed(None)),
      }
    }
  }
}

fn map_ws_handshake_error(
  err: tokio_tungstenite::tungstenite::Error,
  ws_url: &url::Url,
  via_proxy: bool,
) -> DshError {
  if let tokio_tungstenite::tungstenite::Error::Http(resp) = &err {
    let status = resp.status().as_u16();
    if status == 401 || status == 403 {
      let body = resp
        .body()
        .as_deref()
        .and_then(|bytes| std::str::from_utf8(bytes).ok())
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| {
          resp
            .status()
            .canonical_reason()
            .unwrap_or("Unauthorized")
            .to_string()
        });
      return DshError::HttpStatus {
        status,
        path: ws_url.path().to_string(),
        body,
      };
    }
  }
  if via_proxy {
    DshError::CarrierLost(format!(
      "websocket TLS handshake via proxy to {ws_url} failed: {err}"
    ))
  } else {
    DshError::CarrierLost(format!("websocket connect to {ws_url} failed: {err}"))
  }
}

/// Dial `/api/remote.mux` over `tokio-tungstenite` with `Authorization: Bearer` header,
/// transparently tunneling over an HTTP CONNECT proxy when configured and not bypassed.
pub async fn connect_ws(config: &ConnectionConfig) -> Result<(WsSender, WsReceiver)> {
  let ws_url = config.ws_mux_url()?;
  let mut request = ws_url
    .as_str()
    .into_client_request()
    .map_err(|err| DshError::InvalidConfig(format!("failed to build WS request: {err}")))?;

  if let Some(token) = config.bearer_token() {
    let header_value = HeaderValue::from_str(&format!("Bearer {token}"))
      .map_err(|err| DshError::InvalidConfig(format!("invalid bearer token header: {err}")))?;
    request.headers_mut().insert(AUTHORIZATION, header_value);
  }

  let proxy_url = if config.bypass_proxy() {
    None
  } else {
    resolve_http_proxy(&ws_url)
  };

  let stream = tokio::time::timeout(WS_CONNECT_TIMEOUT, async {
    if let Some(proxy) = proxy_url {
      let target_host = ws_url
        .host_str()
        .ok_or_else(|| DshError::InvalidConfig("websocket URL missing host".to_string()))?;
      let target_port = ws_url.port_or_known_default().unwrap_or(443);
      let tcp = open_http_connect_tunnel(&proxy, target_host, target_port).await?;
      let (ws_stream, _response) = client_async_tls(request, tcp)
        .await
        .map_err(|err| map_ws_handshake_error(err, &ws_url, true))?;
      Ok::<NativeWs, DshError>(ws_stream)
    } else {
      let (ws_stream, _response) = connect_async(request)
        .await
        .map_err(|err| map_ws_handshake_error(err, &ws_url, false))?;
      Ok::<NativeWs, DshError>(ws_stream)
    }
  })
  .await
  .map_err(|_| {
    DshError::CarrierLost(format!(
      "websocket connect to {ws_url} timed out after {}s",
      WS_CONNECT_TIMEOUT.as_secs()
    ))
  })??;

  let (sink, stream) = stream.split();
  Ok((WsSender { sink }, WsReceiver { stream }))
}
