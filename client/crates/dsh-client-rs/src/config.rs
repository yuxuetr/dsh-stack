use std::time::Duration;
use url::Url;

use crate::error::{DshError, Result};
use crate::protocol::{
  CHANGED_FILES_PATH, CHANGES_DIFF_PATH, FILE_UPLOAD_PATH, REMOTE_STREAM_MUX_PATH,
  SESSION_LOG_EXPORT_PATH, SESSION_MARKDOWN_EXPORT_PATH, validate_endpoint,
};

/// Exponential backoff settings for `/api/remote.mux` automatic reconnection.
#[derive(Debug, Clone)]
pub struct ReconnectPolicy {
  pub enabled: bool,
  pub initial_delay: Duration,
  pub max_delay: Duration,
  /// Wait timeout when opening a logical stream while the socket is connecting.
  pub open_wait_timeout: Duration,
}

impl Default for ReconnectPolicy {
  fn default() -> Self {
    Self {
      enabled: true,
      initial_delay: Duration::from_millis(500),
      max_delay: Duration::from_secs(15),
      open_wait_timeout: Duration::from_secs(10),
    }
  }
}

impl ReconnectPolicy {
  /// Compute the backoff delay for a 1-based retry attempt (clamped to `max_delay`).
  pub fn delay_for_attempt(&self, attempt: u32) -> Duration {
    let shift = attempt.saturating_sub(1).min(16);
    let factor = 1u32 << shift;
    let candidate = self.initial_delay.saturating_mul(factor);
    candidate.min(self.max_delay)
  }
}

/// Connection parameters for one DSH API Server instance (direct or bridged Desktop node).
#[derive(Debug, Clone)]
pub struct ConnectionConfig {
  base_url: Url,
  mux_url_override: Option<Url>,
  bearer_token: Option<String>,
  reconnect: ReconnectPolicy,
  bypass_proxy: bool,
}

impl ConnectionConfig {
  /// Create a validated connection config from an `http://` or `https://` server URL.
  pub fn new(base_url: impl AsRef<str>, bearer_token: Option<String>) -> Result<Self> {
    let raw = base_url.as_ref().trim();
    let mut url = Url::parse(raw)
      .map_err(|err| DshError::InvalidConfig(format!("invalid base_url {raw:?}: {err}")))?;
    match url.scheme() {
      "http" | "https" => {}
      other => {
        return Err(DshError::InvalidConfig(format!(
          "base_url must use http or https scheme, got {other:?}"
        )));
      }
    }
    if url.host_str().is_none() {
      return Err(DshError::InvalidConfig(
        "base_url must include a host".to_string(),
      ));
    }
    // Strip trailing slashes on non-root paths so relative joins remain canonical.
    let trimmed_path = url.path().trim_end_matches('/').to_string();
    url.set_path(&trimmed_path);
    url.set_query(None);
    url.set_fragment(None);

    let normalized_token = match bearer_token {
      Some(token) => {
        let trimmed = token.trim();
        if trimmed.is_empty() {
          None
        } else {
          Some(trimmed.to_string())
        }
      }
      None => None,
    };

    Ok(Self {
      base_url: url,
      mux_url_override: None,
      bearer_token: normalized_token,
      reconnect: ReconnectPolicy::default(),
      bypass_proxy: false,
    })
  }

  /// Build a [`ConnectionConfig`] targeting an online bridged Desktop node (`node_id`) via a
  /// public `dsh-server` relay.
  ///
  /// Routes all HTTP RPCs, binary uploads, Git, Changes, and `/healthz` through
  /// `<relay_base>/api/bridge/proxy/<node_id>/*` and WebSocket `/api/remote.mux` frames through
  /// `ws(s)://<relay_host><base_path>/api/bridge/mux?node=<node_id>`, reusing every existing
  /// `DshClient` method with zero protocol duplication across Native Bearer and Web Cookie clients.
  pub fn for_bridge_node(
    relay_base_url: impl AsRef<str>,
    node_id: &str,
    bearer_token: Option<String>,
  ) -> Result<Self> {
    let clean_node = node_id.trim();
    if clean_node.is_empty()
      || clean_node.len() > 64
      || !clean_node
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
      return Err(DshError::InvalidConfig(format!(
        "invalid bridge node_id {node_id:?}"
      )));
    }
    let relay = Self::new(relay_base_url, bearer_token.clone())?;
    let proxy_base = relay.path_url(&format!("/api/bridge/proxy/{clean_node}"));
    let mut mux_url = relay.path_url("/api/bridge/mux");
    mux_url.query_pairs_mut().append_pair("node", clean_node);
    let ws_scheme = match mux_url.scheme() {
      "https" => "wss",
      "http" => "ws",
      other => {
        return Err(DshError::InvalidConfig(format!(
          "unsupported relay scheme for bridge mux: {other:?}"
        )));
      }
    };
    mux_url
      .set_scheme(ws_scheme)
      .map_err(|()| DshError::InvalidConfig("failed to switch bridge mux scheme".to_string()))?;

    let mut cfg = Self::new(proxy_base.as_str(), bearer_token)?;
    cfg.mux_url_override = Some(mux_url);
    Ok(cfg)
  }

  /// Override the WebSocket multiplexer endpoint URL (`ws://` or `wss://`).
  pub fn with_mux_url(mut self, url: Url) -> Result<Self> {
    if !matches!(url.scheme(), "ws" | "wss") || url.host_str().is_none() {
      return Err(DshError::InvalidConfig(format!(
        "mux_url must use ws or wss scheme with host, got {:?}",
        url.as_str()
      )));
    }
    self.mux_url_override = Some(url);
    Ok(self)
  }

  /// Override the default reconnection policy.
  pub fn with_reconnect_policy(mut self, reconnect: ReconnectPolicy) -> Self {
    self.reconnect = reconnect;
    self
  }

  /// Configure whether HTTP and WebSocket connections should bypass system/environment proxies.
  pub fn with_bypass_proxy(mut self, bypass_proxy: bool) -> Self {
    self.bypass_proxy = bypass_proxy;
    self
  }

  pub fn base_url(&self) -> &Url {
    &self.base_url
  }

  pub fn bearer_token(&self) -> Option<&str> {
    self.bearer_token.as_deref()
  }

  pub fn reconnect_policy(&self) -> &ReconnectPolicy {
    &self.reconnect
  }

  pub fn bypass_proxy(&self) -> bool {
    self.bypass_proxy
  }

  /// Build an HTTP URL by appending an absolute path (starting with `/`) below `base_url`.
  pub fn path_url(&self, absolute_path: &str) -> Url {
    let mut url = self.base_url.clone();
    let base_path = url.path().trim_end_matches('/');
    let suffix = absolute_path.trim_start_matches('/');
    let full = if base_path.is_empty() {
      format!("/{suffix}")
    } else {
      format!("{base_path}/{suffix}")
    };
    url.set_path(&full);
    url
  }

  /// URL for `GET /healthz`.
  pub fn healthz_url(&self) -> Url {
    self.path_url("/healthz")
  }

  /// URL for `POST /api/<endpoint>`.
  pub fn rpc_url(&self, endpoint: &str) -> Result<Url> {
    validate_endpoint(endpoint)?;
    Ok(self.path_url(&format!("/api/{endpoint}")))
  }

  /// URL for `POST /api/session/uploadFileBinary` with query parameters.
  pub fn upload_url(
    &self,
    session_id: &str,
    name: Option<&str>,
    media_type: Option<&str>,
  ) -> Result<Url> {
    if session_id.is_empty() {
      return Err(DshError::InvalidConfig(
        "session_id cannot be empty for file upload".to_string(),
      ));
    }
    let mut url = self.path_url(FILE_UPLOAD_PATH);
    {
      let mut pairs = url.query_pairs_mut();
      pairs.append_pair("sessionId", session_id);
      if let Some(file_name) = name {
        pairs.append_pair("name", file_name);
      }
      if let Some(mime) = media_type {
        pairs.append_pair("mediaType", mime);
      }
    }
    Ok(url)
  }

  /// URL for `GET /api/session.markdown?sessionId=...`.
  pub fn session_markdown_export_url(&self, session_id: &str) -> Result<Url> {
    if session_id.trim().is_empty() {
      return Err(DshError::InvalidConfig(
        "session_id cannot be empty for markdown export".to_string(),
      ));
    }
    let mut url = self.path_url(SESSION_MARKDOWN_EXPORT_PATH);
    url.query_pairs_mut().append_pair("sessionId", session_id);
    Ok(url)
  }

  /// URL for `GET /api/session.export?sessionId=...&includeDescendants=...`.
  pub fn session_zip_export_url(&self, session_id: &str, include_descendants: bool) -> Result<Url> {
    if session_id.trim().is_empty() {
      return Err(DshError::InvalidConfig(
        "session_id cannot be empty for zip export".to_string(),
      ));
    }
    let mut url = self.path_url(SESSION_LOG_EXPORT_PATH);
    {
      let mut pairs = url.query_pairs_mut();
      pairs.append_pair("sessionId", session_id);
      if include_descendants {
        pairs.append_pair("includeDescendants", "true");
      }
    }
    Ok(url)
  }

  /// URL for `GET /api/changes.summary?sessionId=...&seq=...`.
  pub fn changes_summary_url(&self, session_id: &str, seq: u64) -> Result<Url> {
    if session_id.trim().is_empty() {
      return Err(DshError::InvalidConfig(
        "session_id cannot be empty for changes summary".to_string(),
      ));
    }
    let mut url = self.path_url(CHANGED_FILES_PATH);
    {
      let mut pairs = url.query_pairs_mut();
      pairs.append_pair("sessionId", session_id);
      pairs.append_pair("seq", &seq.to_string());
    }
    Ok(url)
  }

  /// URL for `GET /api/changes.diff?sessionId=...&seq=...&index=...`.
  pub fn changes_diff_url(&self, session_id: &str, seq: u64, index: usize) -> Result<Url> {
    if session_id.trim().is_empty() {
      return Err(DshError::InvalidConfig(
        "session_id cannot be empty for changes diff".to_string(),
      ));
    }
    let mut url = self.path_url(CHANGES_DIFF_PATH);
    {
      let mut pairs = url.query_pairs_mut();
      pairs.append_pair("sessionId", session_id);
      pairs.append_pair("seq", &seq.to_string());
      pairs.append_pair("index", &index.to_string());
    }
    Ok(url)
  }

  /// WebSocket URL (`ws://` or `wss://`) for `/api/remote.mux` (or the configured bridge mux override).
  pub fn ws_mux_url(&self) -> Result<Url> {
    if let Some(override_url) = &self.mux_url_override {
      return Ok(override_url.clone());
    }
    let mut url = self.path_url(REMOTE_STREAM_MUX_PATH);
    let ws_scheme = match url.scheme() {
      "https" => "wss",
      "http" => "ws",
      other => {
        return Err(DshError::InvalidConfig(format!(
          "unsupported scheme for websocket: {other:?}"
        )));
      }
    };
    url
      .set_scheme(ws_scheme)
      .map_err(|()| DshError::InvalidConfig("failed to switch scheme to ws/wss".to_string()))?;
    Ok(url)
  }

  /// Whether `base_url` points to a loopback address (`127.0.0.1`, `localhost`, `::1`).
  pub fn is_loopback(&self) -> bool {
    match self.base_url.host_str() {
      Some("localhost" | "127.0.0.1" | "::1" | "[::1]") => true,
      Some(host) => host
        .parse::<std::net::IpAddr>()
        .is_ok_and(|ip| ip.is_loopback()),
      None => false,
    }
  }

  /// Canonical `Host` header authority (`host` or `host:port` when non-default).
  pub fn host_header(&self) -> Option<String> {
    let host = self.base_url.host_str()?;
    let formatted_host = if host.contains(':') && !host.starts_with('[') {
      format!("[{host}]")
    } else {
      host.to_string()
    };
    match self.base_url.port() {
      Some(port) => Some(format!("{formatted_host}:{port}")),
      None => Some(formatted_host),
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn builds_canonical_urls_with_and_without_prefix() {
    let cfg = ConnectionConfig::new("http://127.0.0.1:23080/", Some("secret".into())).unwrap();
    assert_eq!(cfg.healthz_url().as_str(), "http://127.0.0.1:23080/healthz");
    assert_eq!(
      cfg.rpc_url("session/list").unwrap().as_str(),
      "http://127.0.0.1:23080/api/session/list"
    );
    assert_eq!(
      cfg.ws_mux_url().unwrap().as_str(),
      "ws://127.0.0.1:23080/api/remote.mux"
    );
    assert_eq!(cfg.host_header().as_deref(), Some("127.0.0.1:23080"));

    let prefixed = ConnectionConfig::new("https://dsh.example.com/sub/", None).unwrap();
    assert_eq!(
      prefixed.ws_mux_url().unwrap().as_str(),
      "wss://dsh.example.com/sub/api/remote.mux"
    );
    assert_eq!(prefixed.host_header().as_deref(), Some("dsh.example.com"));
    assert_eq!(
      prefixed
        .session_markdown_export_url("sess-1")
        .unwrap()
        .as_str(),
      "https://dsh.example.com/sub/api/session.markdown?sessionId=sess-1"
    );
    assert_eq!(
      prefixed
        .session_zip_export_url("sess-1", true)
        .unwrap()
        .as_str(),
      "https://dsh.example.com/sub/api/session.export?sessionId=sess-1&includeDescendants=true"
    );
  }

  #[test]
  fn rejects_invalid_scheme() {
    let err = ConnectionConfig::new("ftp://example.com", None).unwrap_err();
    assert!(matches!(err, DshError::InvalidConfig(_)));
  }

  #[test]
  fn backoff_clamps_to_max_delay() {
    let policy = ReconnectPolicy {
      enabled: true,
      initial_delay: Duration::from_millis(500),
      max_delay: Duration::from_secs(4),
      open_wait_timeout: Duration::from_secs(5),
    };
    assert_eq!(policy.delay_for_attempt(1), Duration::from_millis(500));
    assert_eq!(policy.delay_for_attempt(2), Duration::from_millis(1000));
    assert_eq!(policy.delay_for_attempt(3), Duration::from_millis(2000));
    assert_eq!(policy.delay_for_attempt(4), Duration::from_millis(4000));
    assert_eq!(policy.delay_for_attempt(10), Duration::from_millis(4000));
  }

  #[test]
  fn builds_bridged_node_proxy_and_mux_urls() {
    let cfg = ConnectionConfig::for_bridge_node(
      "https://dsh.example.dev/sub/",
      "mac-studio",
      Some("relay-token".to_string()),
    )
    .expect("valid bridge node config");

    assert_eq!(
      cfg.healthz_url().as_str(),
      "https://dsh.example.dev/sub/api/bridge/proxy/mac-studio/healthz"
    );
    assert_eq!(
      cfg.rpc_url("session/list").unwrap().as_str(),
      "https://dsh.example.dev/sub/api/bridge/proxy/mac-studio/api/session/list"
    );
    assert_eq!(
      cfg.ws_mux_url().unwrap().as_str(),
      "wss://dsh.example.dev/sub/api/bridge/mux?node=mac-studio"
    );
    assert_eq!(cfg.bearer_token(), Some("relay-token"));

    assert!(ConnectionConfig::for_bridge_node("https://dsh.example.dev", "../evil", None).is_err());
    assert!(ConnectionConfig::for_bridge_node("https://dsh.example.dev", "bad id", None).is_err());
  }
}
