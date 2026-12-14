use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use gloo_net::websocket::Message;
use gloo_net::websocket::futures::WebSocket;

use crate::config::ConnectionConfig;
use crate::error::{DshError, Result};
use crate::transport::WsInbound;

/// Browser WASM WebSocket outbound half (`gloo-net`).
pub struct WsSender {
  sink: SplitSink<WebSocket, Message>,
}

/// Browser WASM WebSocket inbound half (`gloo-net`).
pub struct WsReceiver {
  stream: SplitStream<WebSocket>,
}

impl WsSender {
  pub async fn send_text(&mut self, text: String) -> Result<()> {
    self
      .sink
      .send(Message::Text(text))
      .await
      .map_err(|err| DshError::CarrierLost(format!("wasm websocket send failed: {err}")))
  }

  pub async fn send_pong(&mut self, _payload: Vec<u8>) -> Result<()> {
    // Browser engines answer WebSocket Ping control frames internally.
    Ok(())
  }

  pub async fn close(&mut self) {
    let _ = self.sink.close().await;
  }
}

impl WsReceiver {
  pub async fn recv(&mut self) -> Result<WsInbound> {
    match self.stream.next().await {
      Some(Ok(Message::Text(text))) => Ok(WsInbound::Text(text)),
      Some(Ok(Message::Bytes(_))) => Err(DshError::Protocol(
        "server sent unexpected binary WebSocket frame".to_string(),
      )),
      Some(Err(err)) => Err(DshError::CarrierLost(format!(
        "wasm websocket read failed: {err}"
      ))),
      None => Ok(WsInbound::Closed(None)),
    }
  }
}

/// Open `/api/remote.mux` via browser `WebSocket`.
/// Note: browser WebSocket API does not allow custom `Authorization` headers;
/// same-origin proxy auth or query/cookie auth should front the endpoint on web.
pub async fn connect_ws(config: &ConnectionConfig) -> Result<(WsSender, WsReceiver)> {
  let ws_url = config.ws_mux_url()?;
  let socket = WebSocket::open(ws_url.as_str()).map_err(|err| {
    DshError::CarrierLost(format!("wasm websocket open {ws_url} failed: {err}"))
  })?;
  let (sink, stream) = socket.split();
  Ok((WsSender { sink }, WsReceiver { stream }))
}
