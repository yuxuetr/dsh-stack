//! Multi-Host profile management, secure local persistence, and connection probing.

use std::fmt;

use dsh_client_rs::{ConnectionConfig, DshClient, HealthStatus};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::terminal_theme::TerminalAppearance;

/// Persisted connection configuration for one self-hosted DSH API Server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostProfile {
  pub id: String,
  pub name: String,
  pub base_url: String,
  #[serde(default)]
  pub bearer_token: String,
  #[serde(default = "default_true")]
  pub bypass_proxy: bool,
  #[serde(default = "default_true")]
  pub auto_connect: bool,
  #[serde(default)]
  pub notes: String,
  #[serde(default, skip_serializing_if = "String::is_empty")]
  pub ssh_target: String,
  #[serde(default, skip_serializing_if = "String::is_empty")]
  pub docker_container: String,
}

fn default_true() -> bool {
  true
}

impl HostProfile {
  /// Create a new host profile with a generated UUID and smart proxy default.
  pub fn new(
    name: impl Into<String>,
    base_url: impl Into<String>,
    bearer_token: impl Into<String>,
  ) -> Self {
    let url = base_url.into();
    let bypass_proxy = is_loopback_url(&url);
    Self {
      id: Uuid::new_v4().to_string(),
      name: name.into(),
      base_url: url,
      bearer_token: bearer_token.into(),
      bypass_proxy,
      auto_connect: true,
      notes: String::new(),
      ssh_target: String::new(),
      docker_container: String::new(),
    }
  }

  /// Validate fields and produce a canonical `ConnectionConfig`.
  pub fn to_connection_config(&self) -> Result<ConnectionConfig, String> {
    if self.name.trim().is_empty() {
      return Err("服务器名称不能为空".to_string());
    }
    let token = {
      let trimmed = self.bearer_token.trim();
      if trimmed.is_empty() {
        None
      } else {
        Some(trimmed.to_string())
      }
    };
    ConnectionConfig::new(&self.base_url, token).map_err(|err| format!("服务地址无效：{err}"))
  }

  /// Construct a `DshClient` honoring this profile's proxy preference.
  pub fn build_client(&self) -> Result<DshClient, String> {
    let config = self.to_connection_config()?;
    DshClient::new_with_options(config, self.bypass_proxy)
      .map_err(|err| format!("初始化客户端失败：{err}"))
  }

  /// Whether a non-empty bearer token is configured.
  pub fn has_token(&self) -> bool {
    !self.bearer_token.trim().is_empty()
  }
}

/// Detect whether a URL string targets a loopback host (`localhost`, `127.0.0.1`, `::1`).
pub fn is_loopback_url(raw: &str) -> bool {
  ConnectionConfig::new(raw, None)
    .map(|cfg| cfg.is_loopback())
    .unwrap_or(false)
}

/// Keyboard shortcut behavior for submitting the chat composer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ComposerSendMode {
  /// Default: `Ctrl/⌘ + Enter` sends; `Enter` inserts a newline.
  #[default]
  CmdEnter,
  /// Chat-style: `Enter` sends (with IME guard); `Shift + Enter` inserts a newline.
  Enter,
}

impl ComposerSendMode {
  pub fn parse(raw: &str) -> Self {
    if raw.trim().eq_ignore_ascii_case("enter") {
      Self::Enter
    } else {
      Self::CmdEnter
    }
  }

  pub const fn as_str(self) -> &'static str {
    match self {
      Self::CmdEnter => "cmd-enter",
      Self::Enter => "enter",
    }
  }

  pub const fn toggle(self) -> Self {
    match self {
      Self::CmdEnter => Self::Enter,
      Self::Enter => Self::CmdEnter,
    }
  }

  pub const fn kbd_hint(self) -> &'static str {
    match self {
      Self::CmdEnter => "Ctrl/⌘ + Enter",
      Self::Enter => "Enter",
    }
  }
}

/// Persisted native desktop window size & optional screen coordinates (logical pixels).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowGeometry {
  pub width: u32,
  pub height: u32,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub x: Option<i32>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub y: Option<i32>,
}

impl WindowGeometry {
  pub const DEFAULT_WIDTH: u32 = 1360;
  pub const DEFAULT_HEIGHT: u32 = 860;
  pub const MIN_WIDTH: u32 = 900;
  pub const MIN_HEIGHT: u32 = 600;
  pub const MAX_WIDTH: u32 = 3840;
  pub const MAX_HEIGHT: u32 = 2400;

  /// Clamp persisted geometry to safe desktop bounds so off-screen or zero sizes never trap the window.
  pub fn sanitized(self) -> Self {
    let width = self.width.clamp(Self::MIN_WIDTH, Self::MAX_WIDTH);
    let height = self.height.clamp(Self::MIN_HEIGHT, Self::MAX_HEIGHT);
    let (x, y) = match (self.x, self.y) {
      (Some(px), Some(py)) if (-4000..=8000).contains(&px) && (-2000..=6000).contains(&py) => {
        (Some(px), Some(py))
      }
      _ => (None, None),
    };
    Self {
      width,
      height,
      x,
      y,
    }
  }
}

/// On-disk JSON store holding all configured DSH Server profiles and client preferences.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostsStore {
  #[serde(default = "default_store_version")]
  pub version: u32,
  #[serde(default)]
  pub active_host_id: Option<String>,
  #[serde(default)]
  pub theme: String,
  #[serde(default)]
  pub locale: String,
  #[serde(default)]
  pub use_macos_keychain: bool,
  #[serde(default = "default_true")]
  pub desktop_notifications: bool,
  #[serde(default = "default_true")]
  pub minimize_to_tray: bool,
  #[serde(default)]
  pub sidebar_collapsed: bool,
  #[serde(default)]
  pub composer_send_mode: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub session_rail_pct: Option<u8>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub workbench_pct: Option<u8>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub workbench_inner_split_pct: Option<u8>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub window_geometry: Option<WindowGeometry>,
  #[serde(default)]
  pub terminal_appearance: TerminalAppearance,
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub local_projects: Vec<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub active_local_project: Option<String>,
  #[serde(default)]
  pub hosts: Vec<HostProfile>,
}

fn default_store_version() -> u32 {
  1
}

impl Default for HostsStore {
  fn default() -> Self {
    let remote_https = HostProfile {
      id: "remote-https".to_string(),
      name: "远端云主机 (HTTPS 公网)".to_string(),
      base_url: "https://dsh.example.com".to_string(),
      bearer_token: String::new(),
      bypass_proxy: false,
      auto_connect: true,
      notes: "公网 HTTPS/WSS 直连（经 TLS 反向代理）".to_string(),
      ssh_target: String::new(),
      docker_container: String::new(),
    };
    let remote_tunnel = HostProfile {
      id: "remote-tunnel".to_string(),
      name: "远端云主机 (SSH 隧道)".to_string(),
      base_url: "http://127.0.0.1:23080".to_string(),
      bearer_token: String::new(),
      bypass_proxy: true,
      auto_connect: false,
      notes: "ssh -N -L 23080:127.0.0.1:23080 <your-server>".to_string(),
      ssh_target: String::new(),
      docker_container: String::new(),
    };
    let local_dev = HostProfile {
      id: "local-dev".to_string(),
      name: "本地 DSH Server".to_string(),
      base_url: "http://127.0.0.1:3080".to_string(),
      bearer_token: String::new(),
      bypass_proxy: true,
      auto_connect: false,
      notes: "本机直接启动的纯 API Server".to_string(),
      ssh_target: String::new(),
      docker_container: String::new(),
    };
    Self {
      version: 1,
      active_host_id: Some(remote_https.id.clone()),
      theme: String::new(),
      locale: String::new(),
      use_macos_keychain: false,
      desktop_notifications: true,
      minimize_to_tray: true,
      sidebar_collapsed: false,
      composer_send_mode: String::new(),
      session_rail_pct: None,
      workbench_pct: None,
      workbench_inner_split_pct: None,
      window_geometry: None,
      terminal_appearance: TerminalAppearance::default(),
      local_projects: Vec::new(),
      active_local_project: None,
      hosts: vec![remote_https, remote_tunnel, local_dev],
    }
  }
}

impl HostsStore {
  /// Stored theme identifier (`""`/`"system"`, `"light"`, `"dark"`, or custom preset).
  pub fn theme_name(&self) -> &str {
    let trimmed = self.theme.trim();
    if trimmed.is_empty() {
      "system"
    } else {
      trimmed
    }
  }

  /// Update stored theme identifier for persistence across app launches.
  pub fn set_theme_name(&mut self, name: &str) {
    self.theme = name.trim().to_string();
  }

  /// Stored client UI locale code (`"zh-CN"` / `"en-US"`).
  pub fn locale_code(&self) -> &str {
    let trimmed = self.locale.trim();
    if trimmed.is_empty() {
      "zh-CN"
    } else {
      trimmed
    }
  }

  /// Update stored UI locale code for persistence across launches.
  pub fn set_locale_code(&mut self, code: &str) {
    self.locale = code.trim().to_string();
  }

  /// Sanitized session rail split width percentage (`14..=36`, default `22`).
  pub fn session_rail_pct_f64(&self) -> f64 {
    f64::from(self.session_rail_pct.unwrap_or(22).clamp(14, 36))
  }

  /// Sanitized right workbench split width percentage (`22..=64`, default `32`).
  pub fn workbench_pct_f64(&self) -> f64 {
    f64::from(self.workbench_pct.unwrap_or(32).clamp(22, 64))
  }

  /// Sanitized inner 2-pane horizontal split percentage inside the right workbench (`25..=75`, default `50`).
  pub fn workbench_inner_split_pct_f64(&self) -> f64 {
    f64::from(self.workbench_inner_split_pct.unwrap_or(50).clamp(25, 75))
  }

  /// Persisted composer submit shortcut mode (`CmdEnter` default / `Enter`).
  pub fn composer_send_mode(&self) -> ComposerSendMode {
    ComposerSendMode::parse(&self.composer_send_mode)
  }

  /// Update stored composer submit shortcut mode.
  pub fn set_composer_send_mode(&mut self, mode: ComposerSendMode) {
    self.composer_send_mode = mode.as_str().to_string();
  }

  /// Currently selected host profile, falling back to the first profile if needed.
  pub fn active_host(&self) -> Option<&HostProfile> {
    if let Some(id) = &self.active_host_id
      && let Some(found) = self.hosts.iter().find(|h| &h.id == id)
    {
      return Some(found);
    }
    self.hosts.first()
  }

  /// Find a host profile by id.
  pub fn find(&self, id: &str) -> Option<&HostProfile> {
    self.hosts.iter().find(|h| h.id == id)
  }

  /// Switch active host id; returns `false` if `id` does not exist.
  pub fn set_active(&mut self, id: &str) -> bool {
    if self.hosts.iter().any(|h| h.id == id) {
      self.active_host_id = Some(id.to_string());
      true
    } else {
      false
    }
  }

  /// Normalize and pin a local project directory to the front of `local_projects` (max 20)
  /// and mark it as `active_local_project`.
  pub fn add_local_project(&mut self, raw_path: &str) -> Option<String> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
      return None;
    }
    let clean = if trimmed.len() > 1 {
      trimmed.trim_end_matches('/').to_string()
    } else {
      trimmed.to_string()
    };
    self.local_projects.retain(|p| p != &clean);
    self.local_projects.insert(0, clean.clone());
    if self.local_projects.len() > 20 {
      self.local_projects.truncate(20);
    }
    self.active_local_project = Some(clean.clone());
    Some(clean)
  }

  /// Remove a saved local project directory and fall back `active_local_project` to the next entry.
  pub fn remove_local_project(&mut self, path: &str) -> bool {
    let before = self.local_projects.len();
    self.local_projects.retain(|p| p != path);
    let removed = self.local_projects.len() != before;
    if self.active_local_project.as_deref() == Some(path) {
      self.active_local_project = self.local_projects.first().cloned();
    }
    removed
  }

  /// Insert or update a host profile by `id`.
  pub fn upsert(&mut self, profile: HostProfile) {
    if let Some(existing) = self.hosts.iter_mut().find(|h| h.id == profile.id) {
      *existing = profile;
    } else {
      if self.active_host_id.is_none() {
        self.active_host_id = Some(profile.id.clone());
      }
      self.hosts.push(profile);
    }
  }

  /// Remove a host profile by `id`; re-selects the first remaining host if active was removed.
  pub fn remove(&mut self, id: &str) -> bool {
    let before = self.hosts.len();
    self.hosts.retain(|h| h.id != id);
    let removed = self.hosts.len() != before;
    if removed && self.active_host_id.as_deref() == Some(id) {
      self.active_host_id = self.hosts.first().map(|h| h.id.clone());
    }
    removed
  }

  /// Apply non-destructive environment overrides (`DSH_DEFAULT_BASE_URL` / `DSH_DEFAULT_API_TOKEN`)
  /// so launch scripts can inject credentials in memory without printing or hardcoding secrets.
  pub fn apply_env_overrides(
    &mut self,
    env_url: Option<String>,
    env_token: Option<String>,
    env_name: Option<String>,
  ) {
    let url = env_url
      .map(|v| v.trim().to_string())
      .filter(|v| !v.is_empty());
    let token = env_token
      .map(|v| v.trim().to_string())
      .filter(|v| !v.is_empty());

    if url.is_none() && token.is_none() {
      return;
    }

    let target_url = url.unwrap_or_else(|| "https://dsh.example.com".to_string());
    if let Some(existing) = self
      .hosts
      .iter_mut()
      .find(|h| h.base_url.trim_end_matches('/') == target_url.trim_end_matches('/'))
    {
      if let Some(tok) = token {
        existing.bearer_token = tok;
      }
      self.active_host_id = Some(existing.id.clone());
      return;
    }

    let profile = HostProfile {
      id: "env-host".to_string(),
      name: env_name
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| "远端云主机 (环境注入)".to_string()),
      bypass_proxy: is_loopback_url(&target_url),
      base_url: target_url,
      bearer_token: token.unwrap_or_default(),
      auto_connect: true,
      notes: "由启动环境变量注入".to_string(),
      ssh_target: String::new(),
      docker_container: String::new(),
    };
    let id = profile.id.clone();
    self.upsert(profile);
    self.active_host_id = Some(id);
  }
}

/// Diagnostic result produced by `probe_host` without mutating the active connection.
#[derive(Debug, Clone)]
pub struct HostProbeResult {
  pub health: HealthStatus,
  pub auth_ok: bool,
  pub auth_error: Option<String>,
  pub default_model: Option<String>,
  pub model_count: usize,
  pub preset_count: usize,
}

impl fmt::Display for HostProbeResult {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    let ready = if self.health.ready {
      "ready"
    } else {
      "starting"
    };
    if self.auth_ok {
      write!(
        f,
        "健康({ready}) · 认证通过 · {} 个模型 / {} 个 Preset",
        self.model_count, self.preset_count
      )
    } else {
      let reason = self.auth_error.as_deref().unwrap_or("认证失败");
      write!(f, "健康({ready}) · 认证未通过：{reason}")
    }
  }
}

/// Probe a host profile's `/healthz` and authenticated read-only RPCs (`models/catalog`, `agentPresets/list`).
pub async fn probe_host(profile: &HostProfile) -> Result<HostProbeResult, String> {
  let client = profile.build_client()?;
  let health_res = client.healthz().await;
  let health = match health_res {
    Ok(status) => status,
    Err(err) => {
      client.close();
      return Err(format!("无法访问 /healthz：{err}"));
    }
  };

  let (auth_ok, auth_error, default_model, model_count, preset_count) =
    match client.models_catalog().await {
      Ok(catalog) => {
        let model_count: usize = catalog.groups.iter().map(|g| g.models.len()).sum();
        let default_model = Some(format!(
          "{}/{}",
          catalog.default.provider, catalog.default.model
        ));
        let preset_count = client
          .list_agent_presets()
          .await
          .map(|r| r.presets.len())
          .unwrap_or(0);
        (true, None, default_model, model_count, preset_count)
      }
      Err(err) => (false, Some(err.to_string()), None, 0, 0),
    };

  client.close();
  Ok(HostProbeResult {
    health,
    auth_ok,
    auth_error,
    default_model,
    model_count,
    preset_count,
  })
}

// ---------------------------------------------------------------------------
// macOS Keychain helper (optional credential storage using `/usr/bin/security -i`)
// ---------------------------------------------------------------------------

pub const MACOS_KEYCHAIN_SERVICE: &str = "dev.dshstack.desktop";

/// Format a `/usr/bin/security -i` stdin command line with safe double-quote escaping
/// so bearer tokens never appear in process `argv` (`ps`).
pub fn format_security_add_command(service: &str, account: &str, secret: &str) -> String {
  let esc = |s: &str| {
    s.replace('\\', "\\\\")
      .replace('"', "\\\"")
      .replace(['\r', '\n'], "")
  };
  format!(
    "add-generic-password -U -s \"{}\" -a \"{}\" -w \"{}\"\n",
    esc(service),
    esc(account),
    esc(secret)
  )
}

#[cfg(all(not(target_arch = "wasm32"), target_os = "macos"))]
mod keychain {
  use std::io::Write;
  use std::process::{Command, Stdio};

  use super::{MACOS_KEYCHAIN_SERVICE, format_security_add_command};

  pub fn read_token(host_id: &str) -> Option<String> {
    if host_id.trim().is_empty() {
      return None;
    }
    let output = Command::new("/usr/bin/security")
      .args([
        "find-generic-password",
        "-s",
        MACOS_KEYCHAIN_SERVICE,
        "-a",
        host_id,
        "-w",
      ])
      .stdin(Stdio::null())
      .stderr(Stdio::null())
      .output()
      .ok()?;
    if !output.status.success() {
      return None;
    }
    let token = String::from_utf8(output.stdout).ok()?;
    let trimmed = token.trim().to_string();
    (!trimmed.is_empty()).then_some(trimmed)
  }

  pub fn write_token(host_id: &str, token: &str) -> Result<(), String> {
    if host_id.trim().is_empty() {
      return Ok(());
    }
    let trimmed = token.trim();
    if trimmed.is_empty() {
      delete_token(host_id);
      return Ok(());
    }
    let cmd_line = format_security_add_command(MACOS_KEYCHAIN_SERVICE, host_id, trimmed);
    let mut child = Command::new("/usr/bin/security")
      .arg("-i")
      .stdin(Stdio::piped())
      .stdout(Stdio::null())
      .stderr(Stdio::piped())
      .spawn()
      .map_err(|err| format!("启动 macOS security 失败：{err}"))?;
    if let Some(mut stdin) = child.stdin.take() {
      stdin
        .write_all(cmd_line.as_bytes())
        .map_err(|err| format!("写入 Keychain 命令失败：{err}"))?;
    }
    let output = child
      .wait_with_output()
      .map_err(|err| format!("等待 Keychain 写入失败：{err}"))?;
    if !output.status.success() {
      let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
      return Err(if stderr.is_empty() {
        "macOS Keychain 拒绝写入凭证".to_string()
      } else {
        format!("macOS Keychain 写入失败：{stderr}")
      });
    }
    Ok(())
  }

  pub fn delete_token(host_id: &str) {
    if host_id.trim().is_empty() {
      return;
    }
    let _ = Command::new("/usr/bin/security")
      .args([
        "delete-generic-password",
        "-s",
        MACOS_KEYCHAIN_SERVICE,
        "-a",
        host_id,
      ])
      .stdin(Stdio::null())
      .stdout(Stdio::null())
      .stderr(Stdio::null())
      .status();
  }
}

#[cfg(not(all(not(target_arch = "wasm32"), target_os = "macos")))]
mod keychain {
  #[cfg(not(target_arch = "wasm32"))]
  pub fn read_token(_host_id: &str) -> Option<String> {
    None
  }

  #[cfg(not(target_arch = "wasm32"))]
  pub fn write_token(_host_id: &str, _token: &str) -> Result<(), String> {
    Ok(())
  }

  pub fn delete_token(_host_id: &str) {}
}

/// Remove a deleted host's token from macOS Keychain when present.
pub fn delete_keychain_token(host_id: &str) {
  if !cfg!(test) {
    keychain::delete_token(host_id);
  }
}

// ---------------------------------------------------------------------------
// Platform Persistence (Native JSON file with 0600 permissions / WASM fallback)
// ---------------------------------------------------------------------------

#[cfg(not(target_arch = "wasm32"))]
mod storage {
  use std::fs;
  use std::io::Write;
  use std::path::{Path, PathBuf};

  use super::{HostsStore, WindowGeometry, keychain};

  /// Resolve the local config file path (`DSH_CLIENT_CONFIG` or `~/.config/dsh-client/hosts.json`).
  pub fn config_file_path() -> Result<PathBuf, String> {
    if let Ok(explicit) = std::env::var("DSH_CLIENT_CONFIG") {
      let trimmed = explicit.trim();
      if !trimmed.is_empty() {
        return Ok(PathBuf::from(trimmed));
      }
    }
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
      let trimmed = xdg.trim();
      if !trimmed.is_empty() {
        return Ok(PathBuf::from(trimmed).join("dsh-client").join("hosts.json"));
      }
    }
    if let Ok(home) = std::env::var("HOME") {
      let trimmed = home.trim();
      if !trimmed.is_empty() {
        #[cfg(target_os = "ios")]
        {
          return Ok(
            PathBuf::from(trimmed)
              .join("Library")
              .join("Application Support")
              .join("dsh-client")
              .join("hosts.json"),
          );
        }
        #[cfg(not(target_os = "ios"))]
        {
          return Ok(
            PathBuf::from(trimmed)
              .join(".config")
              .join("dsh-client")
              .join("hosts.json"),
          );
        }
      }
    }
    Ok(std::env::temp_dir().join("dsh-client-hosts.json"))
  }

  /// Load `HostsStore` from disk (creating default starter profiles if absent) and hydrate Keychain tokens when enabled.
  pub fn load_from_path(path: &Path) -> HostsStore {
    let mut store = match fs::read_to_string(path) {
      Ok(raw) => serde_json::from_str::<HostsStore>(&raw).unwrap_or_default(),
      Err(_) => HostsStore::default(),
    };
    if store.hosts.is_empty() {
      store = HostsStore::default();
    }
    if store.use_macos_keychain && !cfg!(test) {
      for host in &mut store.hosts {
        if host.bearer_token.trim().is_empty()
          && let Some(secret) = keychain::read_token(&host.id)
        {
          host.bearer_token = secret;
        }
      }
    }
    store
  }

  /// Atomically save `HostsStore` to `path` with owner-only `0600` permissions on Unix.
  /// When `store.use_macos_keychain` is enabled on macOS, bearer tokens are stored in
  /// Keychain and redacted before writing `hosts.json`.
  pub fn save_to_path(path: &Path, store: &HostsStore) -> Result<(), String> {
    if let Some(parent) = path.parent() {
      fs::create_dir_all(parent).map_err(|err| format!("创建配置目录失败：{err}"))?;
      #[cfg(unix)]
      {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
      }
    }

    let mut disk_store = store.clone();
    if disk_store.use_macos_keychain && !cfg!(test) {
      for host in &mut disk_store.hosts {
        keychain::write_token(&host.id, &host.bearer_token)?;
        host.bearer_token.clear();
      }
    }

    let serialized = serde_json::to_string_pretty(&disk_store)
      .map_err(|err| format!("序列化配置失败：{err}"))?;
    let tmp_path = path.with_extension(format!("json.tmp.{}", std::process::id()));

    {
      let mut file =
        fs::File::create(&tmp_path).map_err(|err| format!("写入临时配置文件失败：{err}"))?;
      #[cfg(unix)]
      {
        use std::os::unix::fs::PermissionsExt;
        file
          .set_permissions(fs::Permissions::from_mode(0o600))
          .map_err(|err| format!("设置凭证文件权限 0600 失败：{err}"))?;
      }
      file
        .write_all(serialized.as_bytes())
        .and_then(|()| file.write_all(b"\n"))
        .and_then(|()| file.sync_all())
        .map_err(|err| format!("写入配置内容失败：{err}"))?;
    }

    fs::rename(&tmp_path, path).map_err(|err| format!("原子替换配置文件失败：{err}"))?;
    Ok(())
  }

  pub fn load_hosts_store() -> HostsStore {
    let mut store = if cfg!(test) && std::env::var_os("DSH_CLIENT_CONFIG").is_none() {
      HostsStore::default()
    } else {
      match config_file_path() {
        Ok(path) => load_from_path(&path),
        Err(_) => HostsStore::default(),
      }
    };
    store.apply_env_overrides(
      std::env::var("DSH_DEFAULT_BASE_URL").ok(),
      std::env::var("DSH_DEFAULT_API_TOKEN").ok(),
      std::env::var("DSH_DEFAULT_HOST_NAME").ok(),
    );
    store
  }

  pub fn save_hosts_store(store: &HostsStore) -> Result<(), String> {
    let path = config_file_path()?;
    save_to_path(&path, store)
  }

  /// Persist updated window geometry into `hosts.json` without modifying tokens or other fields.
  pub fn update_window_geometry_on_disk(geometry: WindowGeometry) {
    if cfg!(test) {
      return;
    }
    let Ok(path) = config_file_path() else {
      return;
    };
    let mut store = match fs::read_to_string(&path) {
      Ok(raw) => serde_json::from_str::<HostsStore>(&raw).unwrap_or_default(),
      Err(_) => HostsStore::default(),
    };
    if store.hosts.is_empty() {
      store = HostsStore::default();
    }
    let clean = geometry.sanitized();
    if store.window_geometry == Some(clean) {
      return;
    }
    store.window_geometry = Some(clean);
    // Do not touch Keychain on window resize/move; preserve existing on-disk token storage intact.
    if let Some(parent) = path.parent() {
      let _ = fs::create_dir_all(parent);
    }
    if let Ok(serialized) = serde_json::to_string_pretty(&store) {
      let tmp_path = path.with_extension(format!("json.geom.{}", std::process::id()));
      if let Ok(mut file) = fs::File::create(&tmp_path) {
        #[cfg(unix)]
        {
          use std::os::unix::fs::PermissionsExt;
          let _ = file.set_permissions(fs::Permissions::from_mode(0o600));
        }
        if file.write_all(serialized.as_bytes()).is_ok()
          && file.write_all(b"\n").is_ok()
          && file.sync_all().is_ok()
        {
          let _ = fs::rename(&tmp_path, &path);
        }
      }
    }
  }

  pub fn config_path_display() -> String {
    config_file_path()
      .map(|p| p.display().to_string())
      .unwrap_or_else(|_| "~/.config/dsh-client/hosts.json".to_string())
  }
}

#[cfg(target_arch = "wasm32")]
mod storage {
  use super::{HostProfile, HostsStore, is_loopback_url};

  pub fn load_hosts_store() -> HostsStore {
    let origin = web_sys::window()
      .and_then(|w| w.location().origin().ok())
      .filter(|o| o.starts_with("http://") || o.starts_with("https://"))
      .unwrap_or_else(|| "https://dsh.example.com".to_string());

    let same_origin = HostProfile {
      id: "same-origin".to_string(),
      name: format!("当前站点 ({origin})"),
      bypass_proxy: is_loopback_url(&origin),
      base_url: origin,
      bearer_token: String::new(),
      auto_connect: true,
      notes: "同源浏览器托管（通过 HttpOnly SameSite=Strict Cookie 鉴权 HTTP 与 WSS）".to_string(),
      ssh_target: String::new(),
      docker_container: String::new(),
    };
    HostsStore {
      version: 1,
      active_host_id: Some(same_origin.id.clone()),
      theme: String::new(),
      locale: String::new(),
      use_macos_keychain: false,
      desktop_notifications: false,
      minimize_to_tray: false,
      sidebar_collapsed: false,
      composer_send_mode: String::new(),
      session_rail_pct: None,
      workbench_pct: None,
      workbench_inner_split_pct: None,
      window_geometry: None,
      terminal_appearance: crate::terminal_theme::TerminalAppearance::default(),
      local_projects: Vec::new(),
      active_local_project: None,
      hosts: vec![same_origin],
    }
  }

  pub fn save_hosts_store(_store: &HostsStore) -> Result<(), String> {
    Ok(())
  }

  pub fn update_window_geometry_on_disk(_geometry: super::WindowGeometry) {}

  pub fn config_path_display() -> String {
    "同源浏览器 HttpOnly 会话（不落盘明文 Token）".to_string()
  }
}

pub use storage::{
  config_path_display, load_hosts_store, save_hosts_store, update_window_geometry_on_disk,
};

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn validates_host_profile_and_detects_loopback() {
    let mut profile = HostProfile::new("remote", "http://127.0.0.1:23080", "tok-123");
    assert!(profile.bypass_proxy);
    assert!(profile.has_token());
    let cfg = profile.to_connection_config().unwrap();
    assert_eq!(cfg.healthz_url().as_str(), "http://127.0.0.1:23080/healthz");

    let remote = HostProfile::new("prod", "https://dsh.example.com", "");
    assert!(!remote.bypass_proxy);
    assert!(!remote.has_token());

    profile.base_url = "ftp://invalid.host".to_string();
    assert!(profile.to_connection_config().is_err());

    profile.base_url = "http://127.0.0.1:23080".to_string();
    profile.name = "   ".to_string();
    assert!(profile.to_connection_config().is_err());
  }

  #[test]
  fn crud_and_active_host_fallback() {
    let mut store = HostsStore::default();
    assert_eq!(store.active_host().map(|h| h.id.as_str()), Some("remote-https"));

    let custom = HostProfile::new("staging", "https://staging.example.com", "secret");
    let custom_id = custom.id.clone();
    store.upsert(custom);
    assert!(store.set_active(&custom_id));
    assert_eq!(
      store.active_host().map(|h| h.name.as_str()),
      Some("staging")
    );

    assert!(store.remove(&custom_id));
    assert_eq!(store.active_host().map(|h| h.id.as_str()), Some("remote-https"));
    assert!(!store.set_active("non-existent"));
  }

  #[test]
  fn env_overrides_match_existing_host_or_insert_new() {
    let mut store = HostsStore::default();
    store.apply_env_overrides(
      Some("https://dsh.example.com/".to_string()),
      Some("injected-secret".to_string()),
      None,
    );
    let active = store.active_host().unwrap();
    assert_eq!(active.id, "remote-https");
    assert_eq!(active.bearer_token, "injected-secret");

    store.apply_env_overrides(
      Some("http://127.0.0.1:23080/".to_string()),
      Some("tunnel-secret".to_string()),
      None,
    );
    let active = store.active_host().unwrap();
    assert_eq!(active.id, "remote-tunnel");
    assert_eq!(active.bearer_token, "tunnel-secret");

    store.apply_env_overrides(
      Some("https://remote.example.com".to_string()),
      Some("remote-tok".to_string()),
      Some("远端节点".to_string()),
    );
    let active = store.active_host().unwrap();
    assert_eq!(active.id, "env-host");
    assert_eq!(active.name, "远端节点");
    assert!(!active.bypass_proxy);
  }

  #[cfg(not(target_arch = "wasm32"))]
  #[test]
  fn persists_hosts_atomically_with_owner_only_permissions() {
    let dir = std::env::temp_dir().join(format!("dsh-app-test-{}", Uuid::new_v4()));
    let path = dir.join("hosts.json");

    let mut store = HostsStore::default();
    store.set_theme_name("dark");
    let custom = HostProfile::new("remote-prod", "https://dsh.prod.example.com", "token-xyz");
    let custom_id = custom.id.clone();
    store.upsert(custom);
    store.set_active(&custom_id);

    storage::save_to_path(&path, &store).unwrap();
    #[cfg(unix)]
    {
      use std::os::unix::fs::PermissionsExt;
      let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
      assert_eq!(mode, 0o600);
    }

    let reloaded = storage::load_from_path(&path);
    assert_eq!(reloaded, store);
    assert_eq!(reloaded.theme_name(), "dark");

    // Legacy JSON without `theme`, `useMacosKeychain`, `desktopNotifications`, `windowGeometry` must default cleanly.
    let legacy: HostsStore =
      serde_json::from_str(r#"{"version":1,"activeHostId":null,"hosts":[]}"#).unwrap();
    assert_eq!(legacy.theme_name(), "system");
    assert!(!legacy.use_macos_keychain);
    assert!(legacy.desktop_notifications);
    assert_eq!(legacy.window_geometry, None);

    let _ = std::fs::remove_dir_all(&dir);
  }

  #[test]
  fn sanitizes_window_geometry_and_formats_keychain_command_safely() {
    let clamped = WindowGeometry {
      width: 200,
      height: 9999,
      x: Some(-99999),
      y: Some(120),
    }
    .sanitized();
    assert_eq!(clamped.width, WindowGeometry::MIN_WIDTH);
    assert_eq!(clamped.height, WindowGeometry::MAX_HEIGHT);
    assert_eq!(clamped.x, None);
    assert_eq!(clamped.y, None);

    let valid = WindowGeometry {
      width: 1440,
      height: 900,
      x: Some(100),
      y: Some(80),
    }
    .sanitized();
    assert_eq!(valid.x, Some(100));
    assert_eq!(valid.y, Some(80));

    let cmd = format_security_add_command(
      MACOS_KEYCHAIN_SERVICE,
      "remote-https",
      "tok\"with\\slash\nnewline",
    );
    assert!(cmd.contains("add-generic-password -U -s \"dev.dshstack.desktop\" -a \"remote-https\""));
    assert!(cmd.contains("-w \"tok\\\"with\\\\slashnewline\""));
    assert_eq!(cmd.matches('\n').count(), 1);
  }
}
