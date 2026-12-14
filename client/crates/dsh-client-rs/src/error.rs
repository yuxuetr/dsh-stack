use serde_json::Value;
use thiserror::Error;

/// Carrier-neutral error returned by the DSH client SDK.
#[derive(Debug, Error)]
pub enum DshError {
  #[error("invalid client configuration: {0}")]
  InvalidConfig(String),

  #[error("invalid RPC endpoint {endpoint:?}: {reason}")]
  InvalidEndpoint { endpoint: String, reason: String },

  #[error("HTTP {status} for {path}: {body}")]
  HttpStatus {
    status: u16,
    path: String,
    body: String,
  },

  #[error("transport error: {0}")]
  Transport(String),

  #[error("JSON serialization/deserialization error: {0}")]
  Json(#[from] serde_json::Error),

  #[error("wire protocol violation: {0}")]
  Protocol(String),

  #[error("multipart attachment error: {0}")]
  Multipart(String),

  #[error("remote RPC error [{code}]: {message}")]
  Rpc {
    code: String,
    message: String,
    details: Value,
  },

  #[error("remote stream carrier lost: {0}")]
  CarrierLost(String),

  #[error("mux client or logical stream is closed: {0}")]
  Closed(String),
}

impl DshError {
  /// Whether this error represents a retryable physical WebSocket loss.
  pub fn is_carrier_lost(&self) -> bool {
    matches!(self, Self::CarrierLost(_))
  }

  /// Whether this error is a non-retryable HTTP authentication or origin rejection (`401`/`403`).
  pub fn is_auth_rejected(&self) -> bool {
    matches!(self, Self::HttpStatus { status: 401 | 403, .. })
  }

  /// Remote gateway/domain error code when the failure came from the server.
  pub fn rpc_code(&self) -> Option<&str> {
    match self {
      Self::Rpc { code, .. } => Some(code.as_str()),
      _ => None,
    }
  }
}

pub type Result<T> = std::result::Result<T, DshError>;
