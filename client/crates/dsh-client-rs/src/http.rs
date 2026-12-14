use std::sync::Arc;

use serde::de::DeserializeOwned;
use serde_json::Value;
use uuid::Uuid;

use crate::config::ConnectionConfig;
use crate::error::{DshError, Result};
use crate::protocol::{
  BinaryRpcResponse, ClientRequestEnvelope, RpcFailure, ServerResponseEnvelope,
  parse_multipart_rpc_response, unwrap_server_response,
};
use crate::types::{HealthStatus, UploadReceipt};

/// HTTP client for `/healthz`, unary `/api/<endpoint>`, and `/api/session/uploadFileBinary`.
#[derive(Debug, Clone)]
pub struct HttpRpcClient {
  config: Arc<ConnectionConfig>,
  http: reqwest::Client,
}

impl HttpRpcClient {
  pub fn new(config: Arc<ConnectionConfig>, http: reqwest::Client) -> Self {
    Self { config, http }
  }

  fn apply_auth(&self, req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
    match self.config.bearer_token() {
      Some(token) => req.bearer_auth(token),
      None => req,
    }
  }

  /// Query `GET /healthz`. Accepts both `200` (ready) and `503` (booting) JSON responses.
  pub async fn healthz(&self) -> Result<HealthStatus> {
    let url = self.config.healthz_url();
    let resp = self
      .http
      .get(url.clone())
      .send()
      .await
      .map_err(|err| DshError::Transport(format!("GET {url} failed: {err}")))?;
    let status = resp.status().as_u16();
    let text = resp
      .text()
      .await
      .map_err(|err| DshError::Transport(format!("reading /healthz body failed: {err}")))?;
    if status == 200 || status == 503 {
      serde_json::from_str(&text).map_err(|_| DshError::HttpStatus {
        status,
        path: "/healthz".to_string(),
        body: text,
      })
    } else {
      Err(DshError::HttpStatus {
        status,
        path: "/healthz".to_string(),
        body: text,
      })
    }
  }

  /// Check whether the current Bearer header or browser `HttpOnly` cookie is authenticated (`GET /auth/status`).
  pub async fn auth_status(&self) -> Result<bool> {
    let url = self.config.path_url("/auth/status");
    let resp = self
      .apply_auth(self.http.get(url.clone()))
      .send()
      .await
      .map_err(|err| DshError::Transport(format!("GET {url} failed: {err}")))?;
    let status = resp.status().as_u16();
    if status == 404 {
      return Ok(false);
    }
    if status != 200 {
      let body = resp.text().await.unwrap_or_default();
      return Err(DshError::HttpStatus {
        status,
        path: "/auth/status".to_string(),
        body,
      });
    }
    let val: Value = resp
      .json()
      .await
      .map_err(|err| DshError::Protocol(format!("invalid /auth/status JSON: {err}")))?;
    Ok(
      val
        .get("authenticated")
        .and_then(Value::as_bool)
        .unwrap_or(false),
    )
  }

  /// Exchange the configured Bearer Token for a same-origin `HttpOnly; SameSite=Strict` session cookie (`POST /auth/session`).
  pub async fn establish_web_session(&self) -> Result<()> {
    let url = self.config.path_url("/auth/session");
    let resp = self
      .apply_auth(self.http.post(url.clone()))
      .send()
      .await
      .map_err(|err| DshError::Transport(format!("POST {url} failed: {err}")))?;
    let status = resp.status().as_u16();
    if status == 200 {
      Ok(())
    } else {
      let body = resp.text().await.unwrap_or_default();
      Err(DshError::HttpStatus {
        status,
        path: "/auth/session".to_string(),
        body,
      })
    }
  }

  /// Clear any active same-origin `HttpOnly` browser session cookie (`POST /auth/logout`).
  pub async fn logout_web_session(&self) -> Result<()> {
    let url = self.config.path_url("/auth/logout");
    let resp = self
      .apply_auth(self.http.post(url.clone()))
      .send()
      .await
      .map_err(|err| DshError::Transport(format!("POST {url} failed: {err}")))?;
    let status = resp.status().as_u16();
    if status == 200 || status == 404 {
      Ok(())
    } else {
      let body = resp.text().await.unwrap_or_default();
      Err(DshError::HttpStatus {
        status,
        path: "/auth/logout".to_string(),
        body,
      })
    }
  }

  /// Invoke a unary Typert endpoint and return its raw JSON `result.value`.
  pub async fn call_value(&self, endpoint: &str, args: Value) -> Result<Value> {
    let url = self.config.rpc_url(endpoint)?;
    let rpc_id = Uuid::new_v4().to_string();
    let envelope = ClientRequestEnvelope::new(&rpc_id, endpoint, args)?;

    let resp = self
      .apply_auth(self.http.post(url.clone()))
      .header(reqwest::header::CONTENT_TYPE, "application/json")
      .json(&envelope)
      .send()
      .await
      .map_err(|err| DshError::Transport(format!("POST {url} failed: {err}")))?;

    let status = resp.status().as_u16();
    if status != 200 {
      let body = resp.text().await.unwrap_or_default();
      return Err(DshError::HttpStatus {
        status,
        path: format!("/api/{endpoint}"),
        body,
      });
    }

    let content_type = resp
      .headers()
      .get(reqwest::header::CONTENT_TYPE)
      .and_then(|val| val.to_str().ok())
      .unwrap_or("")
      .to_string();
    if is_multipart(&content_type) {
      return Err(DshError::Protocol(format!(
        "endpoint {endpoint:?} returned multipart binary response; use call_binary instead"
      )));
    }

    let parsed: ServerResponseEnvelope = resp
      .json()
      .await
      .map_err(|err| DshError::Protocol(format!("invalid JSON response for {endpoint}: {err}")))?;
    unwrap_server_response(parsed, &rpc_id)
  }

  /// Invoke a unary Typert endpoint and deserialize its `result.value` into `T`.
  pub async fn call<T: DeserializeOwned>(&self, endpoint: &str, args: Value) -> Result<T> {
    let value = self.call_value(endpoint, args).await?;
    serde_json::from_value(value).map_err(DshError::Json)
  }

  /// Invoke a void-returning unary Typert endpoint (`value` may be absent or null).
  pub async fn call_void(&self, endpoint: &str, args: Value) -> Result<()> {
    let _ = self.call_value(endpoint, args).await?;
    Ok(())
  }

  /// Invoke a unary endpoint that may return `multipart/form-data` binary attachments
  /// (e.g. `workspaceFiles/readBytes`).
  pub async fn call_binary(&self, endpoint: &str, args: Value) -> Result<BinaryRpcResponse> {
    let url = self.config.rpc_url(endpoint)?;
    let rpc_id = Uuid::new_v4().to_string();
    let envelope = ClientRequestEnvelope::new(&rpc_id, endpoint, args)?;

    let resp = self
      .apply_auth(self.http.post(url.clone()))
      .header(reqwest::header::CONTENT_TYPE, "application/json")
      .json(&envelope)
      .send()
      .await
      .map_err(|err| DshError::Transport(format!("POST {url} failed: {err}")))?;

    let status = resp.status().as_u16();
    if status != 200 {
      let body = resp.text().await.unwrap_or_default();
      return Err(DshError::HttpStatus {
        status,
        path: format!("/api/{endpoint}"),
        body,
      });
    }

    let content_type = resp
      .headers()
      .get(reqwest::header::CONTENT_TYPE)
      .and_then(|val| val.to_str().ok())
      .unwrap_or("")
      .to_string();
    let body = resp
      .bytes()
      .await
      .map_err(|err| DshError::Transport(format!("reading response body for {endpoint}: {err}")))?;

    if is_multipart(&content_type) {
      parse_multipart_rpc_response(&content_type, &body, &rpc_id)
    } else {
      let parsed: ServerResponseEnvelope = serde_json::from_slice(&body)?;
      let value = unwrap_server_response(parsed, &rpc_id)?;
      Ok(BinaryRpcResponse {
        rpc_id,
        value,
        attachments: Vec::new(),
      })
    }
  }

  /// Upload raw file or image bytes via `POST /api/session/uploadFileBinary`.
  pub async fn upload_file_binary(
    &self,
    session_id: &str,
    bytes: Vec<u8>,
    name: Option<&str>,
    media_type: Option<&str>,
  ) -> Result<UploadReceipt> {
    let url = self.config.upload_url(session_id, name, media_type)?;
    let resp = self
      .apply_auth(self.http.post(url.clone()))
      .header(reqwest::header::CONTENT_TYPE, "application/octet-stream")
      .body(bytes)
      .send()
      .await
      .map_err(|err| DshError::Transport(format!("POST {url} failed: {err}")))?;

    let status = resp.status().as_u16();
    if status != 200 {
      let body = resp.text().await.unwrap_or_default();
      return Err(DshError::HttpStatus {
        status,
        path: url.path().to_string(),
        body,
      });
    }

    let raw: Value = resp
      .json()
      .await
      .map_err(|err| DshError::Protocol(format!("invalid upload JSON response: {err}")))?;
    let obj = raw
      .as_object()
      .ok_or_else(|| DshError::Protocol("upload response must be an object".to_string()))?;
    let ok = obj
      .get("ok")
      .and_then(Value::as_bool)
      .ok_or_else(|| DshError::Protocol("upload response missing boolean 'ok'".to_string()))?;
    if ok {
      let val = obj
        .get("value")
        .cloned()
        .ok_or_else(|| DshError::Protocol("upload response missing 'value'".to_string()))?;
      serde_json::from_value(val).map_err(DshError::Json)
    } else {
      let err_val = obj
        .get("error")
        .cloned()
        .ok_or_else(|| DshError::Protocol("upload error response missing 'error'".to_string()))?;
      let failure: RpcFailure = serde_json::from_value(err_val)?;
      Err(failure.into_error())
    }
  }

  /// Authenticated `GET` returning UTF-8 text (used by `/api/session.markdown` and custom routes).
  pub async fn get_text(&self, url: url::Url) -> Result<String> {
    let resp = self
      .apply_auth(self.http.get(url.clone()))
      .send()
      .await
      .map_err(|err| DshError::Transport(format!("GET {url} failed: {err}")))?;
    let status = resp.status().as_u16();
    let body = resp
      .text()
      .await
      .map_err(|err| DshError::Transport(format!("reading GET {url} text failed: {err}")))?;
    if status == 200 {
      Ok(body)
    } else {
      Err(DshError::HttpStatus {
        status,
        path: url.path().to_string(),
        body,
      })
    }
  }

  /// Authenticated `GET` returning raw bytes and optional `Content-Disposition` filename.
  pub async fn get_bytes(&self, url: url::Url) -> Result<(Vec<u8>, Option<String>)> {
    let resp = self
      .apply_auth(self.http.get(url.clone()))
      .send()
      .await
      .map_err(|err| DshError::Transport(format!("GET {url} failed: {err}")))?;
    let status = resp.status().as_u16();
    if status != 200 {
      let body = resp.text().await.unwrap_or_default();
      return Err(DshError::HttpStatus {
        status,
        path: url.path().to_string(),
        body,
      });
    }
    let filename = resp
      .headers()
      .get(reqwest::header::CONTENT_DISPOSITION)
      .and_then(|val| val.to_str().ok())
      .and_then(parse_content_disposition_filename);
    let bytes = resp
      .bytes()
      .await
      .map_err(|err| DshError::Transport(format!("reading GET {url} bytes failed: {err}")))?;
    Ok((bytes.to_vec(), filename))
  }

  /// Authenticated `GET` returning parsed JSON `T` (used by `/api/ops/status` and custom routes).
  pub async fn get_json<T: DeserializeOwned>(&self, url: url::Url) -> Result<T> {
    let text = self.get_text(url.clone()).await?;
    serde_json::from_str(&text)
      .map_err(|err| DshError::Protocol(format!("invalid JSON response for GET {}: {err}", url.path())))
  }

  /// Authenticated `POST` with JSON body returning parsed JSON `TRes`.
  pub async fn post_json<TReq: serde::Serialize, TRes: DeserializeOwned>(
    &self,
    url: url::Url,
    body: &TReq,
  ) -> Result<TRes> {
    self.send_json(reqwest::Method::POST, url, body).await
  }

  /// Authenticated `PUT` with JSON body returning parsed JSON `TRes`.
  pub async fn put_json<TReq: serde::Serialize, TRes: DeserializeOwned>(
    &self,
    url: url::Url,
    body: &TReq,
  ) -> Result<TRes> {
    self.send_json(reqwest::Method::PUT, url, body).await
  }

  /// Authenticated `DELETE` with JSON body returning parsed JSON `TRes`.
  pub async fn delete_json<TReq: serde::Serialize, TRes: DeserializeOwned>(
    &self,
    url: url::Url,
    body: &TReq,
  ) -> Result<TRes> {
    self.send_json(reqwest::Method::DELETE, url, body).await
  }

  async fn send_json<TReq: serde::Serialize, TRes: DeserializeOwned>(
    &self,
    method: reqwest::Method,
    url: url::Url,
    body: &TReq,
  ) -> Result<TRes> {
    let verb = method.as_str().to_string();
    let resp = self
      .apply_auth(self.http.request(method, url.clone()))
      .header(reqwest::header::CONTENT_TYPE, "application/json")
      .json(body)
      .send()
      .await
      .map_err(|err| DshError::Transport(format!("{verb} {url} failed: {err}")))?;
    let status = resp.status().as_u16();
    let text = resp
      .text()
      .await
      .map_err(|err| DshError::Transport(format!("reading {verb} {url} body failed: {err}")))?;
    if status == 200 {
      serde_json::from_str(&text).map_err(|err| {
        DshError::Protocol(format!(
          "invalid JSON response for {verb} {}: {err}",
          url.path()
        ))
      })
    } else {
      let friendly = serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|v| v.get("error").and_then(Value::as_str).map(String::from))
        .unwrap_or(text);
      Err(DshError::HttpStatus {
        status,
        path: url.path().to_string(),
        body: friendly,
      })
    }
  }
}

fn parse_content_disposition_filename(header: &str) -> Option<String> {
  for segment in header.split(';') {
    let trimmed = segment.trim();
    if let Some(rest) = trimmed.strip_prefix("filename=") {
      let cleaned = rest.trim().trim_matches('"').trim();
      if !cleaned.is_empty() {
        return Some(cleaned.to_string());
      }
    }
  }
  None
}

fn is_multipart(content_type: &str) -> bool {
  content_type
    .split(';')
    .next()
    .map(|media| media.trim().eq_ignore_ascii_case("multipart/form-data"))
    .unwrap_or(false)
}
