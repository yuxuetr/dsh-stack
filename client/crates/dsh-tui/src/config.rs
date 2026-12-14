//! Configuration resolution for `dsh-tui`, reusing `~/.config/dsh-client/hosts.json`
//! and optional macOS Keychain credentials shared with DSH Desktop.

use std::fs;
use std::path::{Path, PathBuf};

use dsh_client_rs::{ConnectionConfig, DshClient};
use serde::Deserialize;

#[cfg(target_os = "macos")]
const KEYCHAIN_SERVICE: &str = "dev.dshstack.desktop";

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedHost {
  pub id: String,
  pub name: String,
  pub base_url: String,
  #[serde(default)]
  pub bearer_token: String,
  #[serde(default)]
  pub bypass_proxy: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedHostsFile {
  #[serde(default)]
  pub active_host_id: Option<String>,
  #[serde(default)]
  pub use_macos_keychain: bool,
  #[serde(default)]
  pub hosts: Vec<PersistedHost>,
}

/// Resolved runtime connection parameters for a CLI or TUI invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedTarget {
  pub host_label: String,
  pub base_url: String,
  pub bearer_token: Option<String>,
  pub bypass_proxy: bool,
}

impl ResolvedTarget {
  pub fn build_client(&self) -> Result<DshClient, String> {
    let cfg = ConnectionConfig::new(&self.base_url, self.bearer_token.clone())
      .map_err(|err| format!("invalid server URL '{}': {err}", self.base_url))?;
    DshClient::new_with_options(cfg, self.bypass_proxy)
      .map_err(|err| format!("failed to construct DshClient: {err}"))
  }
}

/// Default config path shared with DSH Desktop (`~/.config/dsh-client/hosts.json`).
pub fn default_hosts_path() -> Option<PathBuf> {
  if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME")
    && !xdg.is_empty()
  {
    return Some(PathBuf::from(xdg).join("dsh-client").join("hosts.json"));
  }
  std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config").join("dsh-client").join("hosts.json"))
}

pub fn load_hosts_file(path: &Path) -> PersistedHostsFile {
  match fs::read_to_string(path) {
    Ok(raw) => serde_json::from_str(&raw).unwrap_or_default(),
    Err(_) => PersistedHostsFile::default(),
  }
}

#[cfg(target_os = "macos")]
fn read_macos_keychain_token(host_id: &str) -> Option<String> {
  let account = format!("host:{host_id}");
  let out = std::process::Command::new("/usr/bin/security")
    .args([
      "find-generic-password",
      "-s",
      KEYCHAIN_SERVICE,
      "-a",
      &account,
      "-w",
    ])
    .output()
    .ok()?;
  if !out.status.success() {
    return None;
  }
  let token = String::from_utf8_lossy(&out.stdout).trim().to_string();
  if token.is_empty() { None } else { Some(token) }
}

#[cfg(not(target_os = "macos"))]
fn read_macos_keychain_token(_host_id: &str) -> Option<String> {
  None
}

/// Resolve connection target using precedence:
/// CLI flags (`--url`, `--token`, `--host`) / env vars > `hosts.json` active host > `https://dsh.example.com`.
pub fn resolve_target(
  store: &PersistedHostsFile,
  host_selector: Option<&str>,
  url_override: Option<&str>,
  token_override: Option<&str>,
  bypass_proxy_override: Option<bool>,
) -> ResolvedTarget {
  let selected_host = if let Some(sel) = host_selector.map(str::trim).filter(|s| !s.is_empty()) {
    store
      .hosts
      .iter()
      .find(|h| h.id.eq_ignore_ascii_case(sel) || h.name.eq_ignore_ascii_case(sel))
  } else if let Some(active_id) = store.active_host_id.as_deref() {
    store
      .hosts
      .iter()
      .find(|h| h.id == active_id)
      .or_else(|| store.hosts.first())
  } else {
    store.hosts.first()
  };

  let base_url = url_override
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .map(ToString::to_string)
    .or_else(|| selected_host.map(|h| h.base_url.clone()))
    .unwrap_or_else(|| "https://dsh.example.com".to_string());

  let host_label = match (url_override, selected_host) {
    (Some(_), _) => base_url.clone(),
    (None, Some(h)) => format!("{} ({})", h.name, h.base_url),
    (None, None) => base_url.clone(),
  };

  let stored_token = selected_host.and_then(|h| {
    let trimmed = h.bearer_token.trim();
    if !trimmed.is_empty() {
      Some(trimmed.to_string())
    } else if store.use_macos_keychain {
      read_macos_keychain_token(&h.id)
    } else {
      None
    }
  });

  let bearer_token = token_override
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .map(ToString::to_string)
    .or(stored_token);

  let is_loopback = ConnectionConfig::new(&base_url, None)
    .map(|c| c.is_loopback())
    .unwrap_or(false);
  let bypass_proxy = bypass_proxy_override.unwrap_or_else(|| {
    if url_override.is_some() {
      is_loopback
    } else {
      selected_host.map_or(is_loopback, |h| h.bypass_proxy)
    }
  });

  ResolvedTarget {
    host_label,
    base_url,
    bearer_token,
    bypass_proxy,
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn resolves_host_precedence_and_loopback_proxy_defaults() {
    let store: PersistedHostsFile = serde_json::from_str(
      r#"{
        "activeHostId": "remote-https",
        "useMacosKeychain": false,
        "hosts": [
          {
            "id": "remote-https",
            "name": "远端云主机",
            "baseUrl": "https://dsh.example.com",
            "bearerToken": "tok-remote",
            "bypassProxy": false
          },
          {
            "id": "local",
            "name": "Local",
            "baseUrl": "http://127.0.0.1:3080",
            "bearerToken": "tok-local",
            "bypassProxy": true
          }
        ]
      }"#,
    )
    .expect("parse hosts");

    let active = resolve_target(&store, None, None, None, None);
    assert_eq!(active.base_url, "https://dsh.example.com");
    assert_eq!(active.bearer_token.as_deref(), Some("tok-remote"));
    assert!(!active.bypass_proxy);

    let local = resolve_target(&store, Some("local"), None, None, None);
    assert_eq!(local.base_url, "http://127.0.0.1:3080");
    assert_eq!(local.bearer_token.as_deref(), Some("tok-local"));
    assert!(local.bypass_proxy);

    let overridden = resolve_target(
      &store,
      None,
      Some("http://127.0.0.1:23080"),
      Some("tok-cli"),
      None,
    );
    assert_eq!(overridden.base_url, "http://127.0.0.1:23080");
    assert_eq!(overridden.bearer_token.as_deref(), Some("tok-cli"));
    assert!(overridden.bypass_proxy);
  }
}
