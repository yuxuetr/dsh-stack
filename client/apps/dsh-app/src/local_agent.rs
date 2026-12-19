//! Optional loopback-only (`127.0.0.1`) Local DSH API Server launcher integration for Desktop.
//!
//! Allows Desktop users to start/stop a local Node-backed `dsh-api-server` bound exclusively to
//! `127.0.0.1` so AI Agents can directly read, edit, and test local projects alongside a remote
//! 24×7 DSH Server profile.

use serde_json::Value;

use crate::hosts::{HostProfile, HostsStore};

/// Stable profile ID reserved for the Desktop loopback Local Agent host.
pub const LOCAL_AGENT_HOST_ID: &str = "local-agent-loopback";

/// Default loopback port for the local `dsh-api-server` node.
pub const DEFAULT_LOCAL_AGENT_PORT: u16 = 23081;

/// Whether launching a local loopback `dsh-api-server` node is supported on this build target.
pub const fn is_local_agent_supported() -> bool {
  cfg!(all(
    feature = "desktop",
    unix,
    not(target_os = "ios"),
    not(target_os = "android")
  ))
}

/// Live status snapshot of the local loopback `dsh-api-server` node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalAgentStatus {
  pub running: bool,
  pub ready: bool,
  pub pid: Option<u32>,
  pub port: u16,
  pub url: String,
  pub has_token: bool,
  pub has_api_key: bool,
  pub script_found: bool,
  pub script_path: Option<String>,
  pub log_file: String,
}

impl Default for LocalAgentStatus {
  fn default() -> Self {
    Self {
      running: false,
      ready: false,
      pid: None,
      port: DEFAULT_LOCAL_AGENT_PORT,
      url: format!("http://127.0.0.1:{DEFAULT_LOCAL_AGENT_PORT}"),
      has_token: false,
      has_api_key: false,
      script_found: false,
      script_path: None,
      log_file: String::new(),
    }
  }
}

/// Parse single-line JSON status returned by `local-agent.sh status|start|stop`.
pub fn parse_local_agent_status_json(
  raw: &str,
  script_path: Option<String>,
) -> Result<LocalAgentStatus, String> {
  let line = raw
    .lines()
    .rev()
    .map(str::trim)
    .find(|l| l.starts_with('{') && l.ends_with('}'))
    .ok_or_else(|| "local-agent.sh did not emit a JSON status object".to_string())?;
  let val: Value =
    serde_json::from_str(line).map_err(|err| format!("Invalid local-agent status JSON: {err}"))?;

  let port = val
    .get("port")
    .and_then(Value::as_u64)
    .and_then(|p| u16::try_from(p).ok())
    .unwrap_or(DEFAULT_LOCAL_AGENT_PORT);
  let url = val
    .get("url")
    .and_then(Value::as_str)
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .map(str::to_string)
    .unwrap_or_else(|| format!("http://127.0.0.1:{port}"));
  let pid = val
    .get("pid")
    .and_then(Value::as_u64)
    .and_then(|p| u32::try_from(p).ok());

  Ok(LocalAgentStatus {
    running: val.get("running").and_then(Value::as_bool).unwrap_or(false),
    ready: val.get("ready").and_then(Value::as_bool).unwrap_or(false),
    pid,
    port,
    url,
    has_token: val.get("has_token").and_then(Value::as_bool).unwrap_or(false),
    has_api_key: val
      .get("has_api_key")
      .and_then(Value::as_bool)
      .unwrap_or(false),
    script_found: script_path.is_some(),
    script_path,
    log_file: val
      .get("log_file")
      .and_then(Value::as_str)
      .unwrap_or("")
      .to_string(),
  })
}

/// Insert or refresh the loopback `Local Agent (127.0.0.1)` profile inside [`HostsStore`].
/// Always sets `bypass_proxy = true` so corporate/system proxies never intercept loopback traffic,
/// and leaves `auto_connect = false` so existing remote servers remain the startup default.
pub fn upsert_local_agent_host_profile(store: &mut HostsStore, url: &str, token: &str) -> String {
  let clean_url = url.trim().trim_end_matches('/').to_string();
  let clean_tok = token.trim().to_string();
  if let Some(existing) = store
    .hosts
    .iter_mut()
    .find(|h| h.id == LOCAL_AGENT_HOST_ID || h.base_url.trim_end_matches('/') == clean_url)
  {
    existing.base_url = clean_url;
    if !clean_tok.is_empty() {
      existing.bearer_token = clean_tok;
    }
    existing.bypass_proxy = true;
    return existing.id.clone();
  }

  let profile = HostProfile {
    id: LOCAL_AGENT_HOST_ID.to_string(),
    name: "Local Agent (127.0.0.1)".to_string(),
    base_url: clean_url,
    bearer_token: clean_tok,
    bypass_proxy: true,
    auto_connect: false,
    notes: "Local loopback DSH API Server for direct access to local Mac projects".to_string(),
    ssh_target: String::new(),
    docker_container: String::new(),
  };
  store.hosts.push(profile);
  LOCAL_AGENT_HOST_ID.to_string()
}

#[cfg(all(
  feature = "desktop",
  unix,
  not(target_os = "ios"),
  not(target_os = "android")
))]
mod native_agent {
  use std::path::{Path, PathBuf};
  use std::process::{Command, Stdio};

  use super::*;

  fn check_script_under(dir: &Path) -> Option<PathBuf> {
    [
      dir.join("server/scripts/local-agent.sh"),
      dir.join("dsh-stack/server/scripts/local-agent.sh"),
    ]
    .into_iter()
    .find(|cand| cand.is_file())
  }

  /// Locate `dsh-stack/server/scripts/local-agent.sh` portably across env var,
  /// saved `script-path` pointer, registered `local_projects`, and current working directory.
  pub fn discover_local_agent_script(local_projects: &[String]) -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("DSH_LOCAL_AGENT_SCRIPT") {
      let p = PathBuf::from(explicit.trim());
      if p.is_file() {
        return Some(p);
      }
    }

    if let Ok(home) = std::env::var("HOME") {
      let ptr = PathBuf::from(&home).join(".local/share/dsh-local-agent/script-path");
      if let Ok(saved) = std::fs::read_to_string(&ptr) {
        let p = PathBuf::from(saved.trim());
        if p.is_file() {
          return Some(p);
        }
      }
    }

    for proj in local_projects {
      let base = Path::new(proj.trim());
      if let Some(found) = check_script_under(base) {
        return Some(found);
      }
      if let Some(parent) = base.parent()
        && let Some(found) = check_script_under(parent)
      {
        return Some(found);
      }
    }

    if let Ok(cwd) = std::env::current_dir() {
      let mut cur: Option<&Path> = Some(cwd.as_path());
      for _ in 0..5 {
        if let Some(dir) = cur {
          if let Some(found) = check_script_under(dir) {
            return Some(found);
          }
          cur = dir.parent();
        } else {
          break;
        }
      }
    }

    None
  }

  fn run_script(script: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("/usr/bin/env")
      .arg("bash")
      .arg(script)
      .args(args)
      .stdin(Stdio::null())
      .output()
      .map_err(|err| format!("Failed to invoke local-agent.sh: {err}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    if !output.status.success() {
      let msg = stderr.trim();
      return Err(if msg.is_empty() {
        format!("local-agent.sh exited with {}", output.status)
      } else {
        msg.to_string()
      });
    }
    Ok(stdout)
  }

  pub fn probe_local_agent(local_projects: &[String]) -> LocalAgentStatus {
    let Some(script) = discover_local_agent_script(local_projects) else {
      return LocalAgentStatus::default();
    };
    let path_str = script.to_string_lossy().to_string();
    match run_script(&script, &["status"]) {
      Ok(out) => parse_local_agent_status_json(&out, Some(path_str.clone())).unwrap_or_else(|_| {
        LocalAgentStatus {
          script_found: true,
          script_path: Some(path_str),
          ..LocalAgentStatus::default()
        }
      }),
      Err(_) => LocalAgentStatus {
        script_found: true,
        script_path: Some(path_str),
        ..LocalAgentStatus::default()
      },
    }
  }

  pub fn start_local_agent(
    local_projects: &[String],
    workspace_dir: Option<&str>,
  ) -> Result<(LocalAgentStatus, String), String> {
    let script = discover_local_agent_script(local_projects).ok_or_else(|| {
      "Could not locate dsh-stack/server/scripts/local-agent.sh. Add your dsh-stack folder under Local Projects or set DSH_LOCAL_AGENT_SCRIPT."
        .to_string()
    })?;
    let mut args: Vec<&str> = vec!["start"];
    if let Some(dir) = workspace_dir.map(str::trim).filter(|s| !s.is_empty()) {
      args.push("--workspace");
      args.push(dir);
    }
    let out = run_script(&script, &args)?;
    let status = parse_local_agent_status_json(&out, Some(script.to_string_lossy().to_string()))?;
    let token = run_script(&script, &["token"])?.trim().to_string();
    Ok((status, token))
  }

  pub fn stop_local_agent(local_projects: &[String]) -> Result<LocalAgentStatus, String> {
    let script = discover_local_agent_script(local_projects)
      .ok_or_else(|| "Could not locate dsh-stack/server/scripts/local-agent.sh".to_string())?;
    let out = run_script(&script, &["stop"])?;
    parse_local_agent_status_json(&out, Some(script.to_string_lossy().to_string()))
  }

  pub fn read_local_agent_token(local_projects: &[String]) -> Result<String, String> {
    let script = discover_local_agent_script(local_projects)
      .ok_or_else(|| "Could not locate dsh-stack/server/scripts/local-agent.sh".to_string())?;
    Ok(run_script(&script, &["token"])?.trim().to_string())
  }
}

#[cfg(not(all(
  feature = "desktop",
  unix,
  not(target_os = "ios"),
  not(target_os = "android")
)))]
mod native_agent {
  use super::*;

  pub fn probe_local_agent(_local_projects: &[String]) -> LocalAgentStatus {
    LocalAgentStatus::default()
  }

  pub fn start_local_agent(
    _local_projects: &[String],
    _workspace_dir: Option<&str>,
  ) -> Result<(LocalAgentStatus, String), String> {
    Err("Local Agent node is only supported on Desktop targets".to_string())
  }

  pub fn stop_local_agent(_local_projects: &[String]) -> Result<LocalAgentStatus, String> {
    Err("Local Agent node is only supported on Desktop targets".to_string())
  }

  pub fn read_local_agent_token(_local_projects: &[String]) -> Result<String, String> {
    Err("Local Agent node is only supported on Desktop targets".to_string())
  }
}

pub use native_agent::{
  probe_local_agent, read_local_agent_token, start_local_agent, stop_local_agent,
};

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn parses_local_agent_status_json_cleanly() {
    let raw = r#"{"running":true,"ready":true,"pid":4242,"port":23081,"url":"http://127.0.0.1:23081","has_token":true,"has_api_key":true,"log_file":"/tmp/server.log"}"#;
    let st = parse_local_agent_status_json(raw, Some("/tmp/local-agent.sh".into())).unwrap();
    assert!(st.running);
    assert!(st.ready);
    assert_eq!(st.pid, Some(4242));
    assert_eq!(st.port, 23081);
    assert_eq!(st.url, "http://127.0.0.1:23081");
    assert!(st.has_token);
    assert!(st.has_api_key);
    assert!(st.script_found);
  }

  #[test]
  fn upserts_loopback_local_agent_host_with_proxy_bypass() {
    let mut store = HostsStore::default();
    let id1 = upsert_local_agent_host_profile(
      &mut store,
      "http://127.0.0.1:23081/",
      "tok-11111111111111111111111111111111",
    );
    assert_eq!(id1, LOCAL_AGENT_HOST_ID);
    let found = store.find(&id1).unwrap();
    assert_eq!(found.base_url, "http://127.0.0.1:23081");
    assert!(found.bypass_proxy);
    assert!(!found.auto_connect);

    // Updating refreshes token without creating duplicate hosts.
    let count_before = store.hosts.len();
    let id2 = upsert_local_agent_host_profile(
      &mut store,
      "http://127.0.0.1:23081",
      "tok-22222222222222222222222222222222",
    );
    assert_eq!(id2, id1);
    assert_eq!(store.hosts.len(), count_before);
    assert_eq!(
      store.find(&id2).unwrap().bearer_token,
      "tok-22222222222222222222222222222222"
    );
  }
}
