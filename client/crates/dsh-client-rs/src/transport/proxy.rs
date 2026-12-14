//! Native HTTP/HTTPS proxy resolution (env vars + macOS `scutil --proxy`) and HTTP CONNECT
//! tunneling so both `reqwest` and `tokio-tungstenite` share identical proxy behavior.

use std::net::Ipv4Addr;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use url::Url;

use crate::error::{DshError, Result};

const MAX_PROXY_HEADER_BYTES: usize = 16 * 1024;

/// Resolve an effective HTTP/HTTPS proxy URL for `target` from environment variables
/// (`HTTPS_PROXY`/`HTTP_PROXY`/`ALL_PROXY` + `NO_PROXY`) and, on macOS, system proxy settings.
pub fn resolve_http_proxy(target: &Url) -> Option<Url> {
  let host = target.host_str()?;
  let port = target.port_or_known_default();
  if is_loopback_host(host) {
    return None;
  }

  if let Some(no_proxy) = read_env_any(&["NO_PROXY", "no_proxy"])
    && matches_no_proxy(host, port, &no_proxy)
  {
    return None;
  }

  let is_secure = matches!(target.scheme(), "https" | "wss");
  let env_keys: &[&str] = if is_secure {
    &["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"]
  } else {
    &["HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"]
  };
  for key in env_keys {
    if let Some(raw) = read_env_any(&[key])
      && let Some(parsed) = parse_http_proxy_url(&raw)
    {
      return Some(parsed);
    }
  }

  #[cfg(target_os = "macos")]
  {
    if let Some(output) = read_macos_scutil_proxy()
      && let Some(cfg) = parse_scutil_proxy(&output)
    {
      return cfg.select_proxy(host, is_secure);
    }
  }

  None
}

/// Establish a TCP tunnel to `target_host:target_port` via an HTTP proxy `CONNECT` handshake.
pub async fn open_http_connect_tunnel(
  proxy: &Url,
  target_host: &str,
  target_port: u16,
) -> Result<TcpStream> {
  let proxy_host = proxy
    .host_str()
    .ok_or_else(|| DshError::InvalidConfig(format!("proxy URL missing host: {proxy}")))?;
  let proxy_port = proxy.port_or_known_default().unwrap_or(8080);

  let mut stream = TcpStream::connect((proxy_host, proxy_port))
    .await
    .map_err(|err| {
      DshError::CarrierLost(format!(
        "failed to connect to HTTP proxy {proxy_host}:{proxy_port}: {err}"
      ))
    })?;

  let authority = if target_host.contains(':') && !target_host.starts_with('[') {
    format!("[{target_host}]:{target_port}")
  } else {
    format!("{target_host}:{target_port}")
  };

  let mut req = format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n");
  if !proxy.username().is_empty() || proxy.password().is_some() {
    let creds = format!("{}:{}", proxy.username(), proxy.password().unwrap_or(""));
    let encoded = base64_encode(creds.as_bytes());
    req.push_str(&format!("Proxy-Authorization: Basic {encoded}\r\n"));
  }
  req.push_str("\r\n");

  stream.write_all(req.as_bytes()).await.map_err(|err| {
    DshError::CarrierLost(format!("failed to send HTTP CONNECT to proxy: {err}"))
  })?;
  stream.flush().await.map_err(|err| {
    DshError::CarrierLost(format!("failed to flush HTTP CONNECT to proxy: {err}"))
  })?;

  // Read one byte at a time until `\r\n\r\n` so we never over-read past the proxy headers into
  // the tunneled TLS/WebSocket payload.
  let mut headers = Vec::with_capacity(128);
  let mut byte = [0u8; 1];
  loop {
    let n = stream.read(&mut byte).await.map_err(|err| {
      DshError::CarrierLost(format!("failed reading HTTP CONNECT response: {err}"))
    })?;
    if n == 0 {
      return Err(DshError::CarrierLost(
        "HTTP proxy closed connection before completing CONNECT".to_string(),
      ));
    }
    headers.push(byte[0]);
    if headers.ends_with(b"\r\n\r\n") {
      break;
    }
    if headers.len() >= MAX_PROXY_HEADER_BYTES {
      return Err(DshError::CarrierLost(
        "HTTP proxy CONNECT response headers exceeded 16 KiB".to_string(),
      ));
    }
  }

  let header_text = String::from_utf8_lossy(&headers);
  let status_line = header_text.lines().next().unwrap_or("").trim();
  let status_code = status_line
    .split_whitespace()
    .nth(1)
    .and_then(|s| s.parse::<u16>().ok());
  if status_code != Some(200) {
    return Err(DshError::CarrierLost(format!(
      "HTTP proxy rejected CONNECT {authority}: {status_line}"
    )));
  }

  Ok(stream)
}

fn read_env_any(keys: &[&str]) -> Option<String> {
  for key in keys {
    if let Ok(val) = std::env::var(key) {
      let trimmed = val.trim();
      if !trimmed.is_empty() {
        return Some(trimmed.to_string());
      }
    }
  }
  None
}

fn parse_http_proxy_url(raw: &str) -> Option<Url> {
  let trimmed = raw.trim();
  if trimmed.is_empty() {
    return None;
  }
  let normalized = if trimmed.contains("://") {
    trimmed.to_string()
  } else {
    format!("http://{trimmed}")
  };
  let url = Url::parse(&normalized).ok()?;
  if matches!(url.scheme(), "http" | "https") && url.host_str().is_some() {
    Some(url)
  } else {
    None
  }
}

fn is_loopback_host(host: &str) -> bool {
  let clean = host.trim_matches(['[', ']']);
  if clean.eq_ignore_ascii_case("localhost") {
    return true;
  }
  clean
    .parse::<std::net::IpAddr>()
    .is_ok_and(|ip| ip.is_loopback())
}

fn matches_no_proxy(host: &str, port: Option<u16>, raw: &str) -> bool {
  let host_lower = host.trim_matches(['[', ']']).to_ascii_lowercase();
  for item in raw.split(',') {
    let entry = item.trim();
    if entry.is_empty() {
      continue;
    }
    if entry == "*" {
      return true;
    }
    if entry.contains('/') && ipv4_matches_cidr(&host_lower, entry) {
      return true;
    }
    let (pattern_host, pattern_port) = split_host_port(entry);
    if let Some(req_port) = pattern_port
      && port != Some(req_port)
    {
      continue;
    }
    if host_matches_pattern(&host_lower, &pattern_host.to_ascii_lowercase()) {
      return true;
    }
  }
  false
}

fn split_host_port(entry: &str) -> (&str, Option<u16>) {
  if let Some(rest) = entry.strip_prefix('[') {
    if let Some((host, tail)) = rest.split_once(']') {
      let port = tail.strip_prefix(':').and_then(|p| p.parse::<u16>().ok());
      return (host, port);
    }
    return (entry, None);
  }
  if let Some((host, port_str)) = entry.rsplit_once(':')
    && !host.contains(':')
    && let Ok(port) = port_str.parse::<u16>()
  {
    return (host, Some(port));
  }
  (entry, None)
}

fn host_matches_pattern(host_lower: &str, pattern_lower: &str) -> bool {
  let pat = pattern_lower.trim_start_matches('*');
  if let Some(suffix) = pat.strip_prefix('.') {
    host_lower == suffix
      || host_lower
        .strip_suffix(suffix)
        .is_some_and(|prefix| prefix.ends_with('.'))
  } else {
    host_lower == pat
      || host_lower
        .strip_suffix(pat)
        .is_some_and(|prefix| prefix.ends_with('.'))
  }
}

fn ipv4_matches_cidr(host: &str, cidr: &str) -> bool {
  let Ok(ip) = host.parse::<Ipv4Addr>() else {
    return false;
  };
  let Some((net_str, prefix_str)) = cidr.split_once('/') else {
    return false;
  };
  let Ok(net) = net_str.trim().parse::<Ipv4Addr>() else {
    return false;
  };
  let Ok(prefix) = prefix_str.trim().parse::<u32>() else {
    return false;
  };
  if prefix > 32 {
    return false;
  }
  let mask = if prefix == 0 {
    0u32
  } else {
    !0u32 << (32 - prefix)
  };
  (u32::from(ip) & mask) == (u32::from(net) & mask)
}

#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Default)]
struct ScutilProxyConfig {
  http_enabled: bool,
  http_host: Option<String>,
  http_port: Option<u16>,
  https_enabled: bool,
  https_host: Option<String>,
  https_port: Option<u16>,
  exclude_simple_hostnames: bool,
  exceptions: Vec<String>,
}

#[cfg(any(target_os = "macos", test))]
impl ScutilProxyConfig {
  fn select_proxy(&self, host: &str, is_secure: bool) -> Option<Url> {
    let host_lower = host.trim_matches(['[', ']']).to_ascii_lowercase();
    if self.exclude_simple_hostnames && !host_lower.contains('.') {
      return None;
    }
    for exc in &self.exceptions {
      if exc.contains('/') && ipv4_matches_cidr(&host_lower, exc) {
        return None;
      }
      if host_matches_pattern(&host_lower, &exc.to_ascii_lowercase()) {
        return None;
      }
    }

    let selected = if is_secure && self.https_enabled {
      self.https_host.as_deref().zip(self.https_port)
    } else if self.http_enabled {
      self.http_host.as_deref().zip(self.http_port)
    } else {
      None
    };

    let (proxy_host, proxy_port) = selected?;
    let formatted_host = if proxy_host.contains(':') && !proxy_host.starts_with('[') {
      format!("[{proxy_host}]")
    } else {
      proxy_host.to_string()
    };
    Url::parse(&format!("http://{formatted_host}:{proxy_port}")).ok()
  }
}

#[cfg(target_os = "macos")]
fn read_macos_scutil_proxy() -> Option<String> {
  let output = std::process::Command::new("/usr/sbin/scutil")
    .arg("--proxy")
    .output()
    .ok()?;
  if !output.status.success() {
    return None;
  }
  String::from_utf8(output.stdout).ok()
}

#[cfg(any(target_os = "macos", test))]
fn parse_scutil_proxy(raw: &str) -> Option<ScutilProxyConfig> {
  let mut cfg = ScutilProxyConfig::default();
  let mut in_exceptions = false;

  for line in raw.lines() {
    let trimmed = line.trim();
    if trimmed.starts_with("ExceptionsList") && trimmed.contains("<array>") {
      in_exceptions = true;
      continue;
    }
    if in_exceptions {
      if trimmed == "}" {
        in_exceptions = false;
        continue;
      }
      if let Some((_, val)) = trimmed.split_once(':') {
        let entry = val.trim();
        if !entry.is_empty() {
          cfg.exceptions.push(entry.to_string());
        }
      }
      continue;
    }

    let Some((key, val)) = trimmed.split_once(':') else {
      continue;
    };
    let key = key.trim();
    let val = val.trim();
    match key {
      "HTTPEnable" => cfg.http_enabled = val == "1",
      "HTTPProxy" if !val.is_empty() => cfg.http_host = Some(val.to_string()),
      "HTTPPort" => cfg.http_port = val.parse::<u16>().ok(),
      "HTTPSEnable" => cfg.https_enabled = val == "1",
      "HTTPSProxy" if !val.is_empty() => cfg.https_host = Some(val.to_string()),
      "HTTPSPort" => cfg.https_port = val.parse::<u16>().ok(),
      "ExcludeSimpleHostnames" => cfg.exclude_simple_hostnames = val == "1",
      _ => {}
    }
  }

  Some(cfg)
}

fn base64_encode(input: &[u8]) -> String {
  const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
  let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
  for chunk in input.chunks(3) {
    let b0 = u32::from(chunk[0]);
    let b1 = if chunk.len() > 1 {
      u32::from(chunk[1])
    } else {
      0
    };
    let b2 = if chunk.len() > 2 {
      u32::from(chunk[2])
    } else {
      0
    };
    let triple = (b0 << 16) | (b1 << 8) | b2;
    out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
    out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
    if chunk.len() > 1 {
      out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
    } else {
      out.push('=');
    }
    if chunk.len() > 2 {
      out.push(TABLE[(triple & 0x3F) as usize] as char);
    } else {
      out.push('=');
    }
  }
  out
}

#[cfg(test)]
mod tests {
  use super::*;
  use tokio::net::TcpListener;

  #[test]
  fn parses_scutil_proxy_and_respects_exceptions() {
    let sample = r#"
<dictionary> {
  ExceptionsList : <array> {
    0 : localhost
    1 : *.local
    2 : 192.168.0.0/16
    3 : 198.18.0.0/15
  }
  ExcludeSimpleHostnames : 1
  HTTPEnable : 1
  HTTPPort : 7890
  HTTPProxy : 127.0.0.1
  HTTPSEnable : 1
  HTTPSPort : 7890
  HTTPSProxy : 127.0.0.1
}
"#;
    let cfg = parse_scutil_proxy(sample).unwrap();
    assert_eq!(
      cfg
        .select_proxy("dsh.example.com", true)
        .map(|u| u.to_string()),
      Some("http://127.0.0.1:7890/".to_string())
    );
    assert!(cfg.select_proxy("localhost", true).is_none());
    assert!(cfg.select_proxy("printer.local", true).is_none());
    assert!(cfg.select_proxy("intranet", true).is_none());
    assert!(cfg.select_proxy("192.168.31.10", true).is_none());
    assert!(cfg.select_proxy("198.18.0.171", true).is_none());
  }

  #[test]
  fn matches_no_proxy_suffixes_ports_and_cidrs() {
    assert!(matches_no_proxy(
      "api.internal.example",
      Some(443),
      "localhost,.internal.example"
    ));
    assert!(matches_no_proxy("10.1.2.3", Some(80), "10.0.0.0/8"));
    assert!(!matches_no_proxy(
      "dsh.example.com",
      Some(443),
      "localhost,127.0.0.1,.local"
    ));
    assert!(matches_no_proxy(
      "dsh.example.com",
      Some(443),
      "dsh.example.com:443"
    ));
    assert!(!matches_no_proxy(
      "dsh.example.com",
      Some(8443),
      "dsh.example.com:443"
    ));
  }

  #[test]
  fn encodes_basic_auth_base64() {
    assert_eq!(base64_encode(b"user:pass"), "dXNlcjpwYXNz");
    assert_eq!(base64_encode(b"a:b"), "YTpi");
    assert_eq!(base64_encode(b"a"), "YQ==");
  }

  #[tokio::test]
  async fn http_connect_tunnel_roundtrips_through_mock_proxy() {
    let target_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let target_addr = target_listener.local_addr().unwrap();
    let target_task = tokio::spawn(async move {
      let (mut sock, _) = target_listener.accept().await.unwrap();
      let mut buf = [0u8; 4];
      sock.read_exact(&mut buf).await.unwrap();
      assert_eq!(&buf, b"ping");
      sock.write_all(b"pong").await.unwrap();
    });

    let proxy_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy_addr = proxy_listener.local_addr().unwrap();
    let proxy_task = tokio::spawn(async move {
      let (mut client, _) = proxy_listener.accept().await.unwrap();
      let mut req = Vec::new();
      let mut b = [0u8; 1];
      while !req.ends_with(b"\r\n\r\n") {
        client.read_exact(&mut b).await.unwrap();
        req.push(b[0]);
      }
      let req_text = String::from_utf8(req).unwrap();
      assert!(req_text.starts_with(&format!("CONNECT 127.0.0.1:{} HTTP/1.1", target_addr.port())));
      assert!(req_text.contains("Proxy-Authorization: Basic dXNlcjpwYXNz\r\n"));

      let mut upstream = TcpStream::connect(target_addr).await.unwrap();
      client
        .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
        .await
        .unwrap();
      let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
    });

    let proxy_url = Url::parse(&format!("http://user:pass@{proxy_addr}")).unwrap();
    let mut tunnel = open_http_connect_tunnel(&proxy_url, "127.0.0.1", target_addr.port())
      .await
      .unwrap();
    tunnel.write_all(b"ping").await.unwrap();
    let mut reply = [0u8; 4];
    tunnel.read_exact(&mut reply).await.unwrap();
    assert_eq!(&reply, b"pong");

    drop(tunnel);
    target_task.await.unwrap();
    proxy_task.await.unwrap();
  }
}
