//! Reactive application state, multi-host connection lifecycle, and live stream supervision.

use std::collections::HashMap;

use dioxus::prelude::*;
use dioxus_shadcn::Theme;
use dsh_client_rs::{
  AgentPresetRow, ApprovalRequestPayload, AskUserQuestionRequestPayload, BundleInfo,
  ConnectionState, DshClient, HealthStatus, McpManagedServerView, ModelCatalog, PermissionCatalog,
  PluginInventorySnapshot, RemoteEventDownlinkFrame, ScheduleCatalogEntry, SessionCreateRequest,
  SessionListRequest, SessionSummary, WorkspaceFollowFrame, WorkspaceView,
};

use crate::hosts::{ComposerSendMode, HostsStore, load_hosts_store, save_hosts_store};
use crate::i18n::{CopyKey, Locale};
use crate::local_fs::is_local_fs_supported;
use crate::local_pty::is_local_pty_supported;
use crate::terminal_theme::TerminalAppearance;

/// Top-level workspace navigation sections.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavSection {
  Chat,
  Files,
  Runtime,
  Schedule,
  Extensions,
  Settings,
  Hosts,
}

impl NavSection {
  pub const fn label(self) -> &'static str {
    self.label_for(Locale::ZhCn)
  }

  pub const fn label_for(self, locale: Locale) -> &'static str {
    let key = match self {
      Self::Chat => CopyKey::NavChat,
      Self::Files => CopyKey::NavFiles,
      Self::Runtime => CopyKey::NavRuntime,
      Self::Schedule => CopyKey::NavSchedule,
      Self::Extensions => CopyKey::NavExtensions,
      Self::Settings => CopyKey::NavSettings,
      Self::Hosts => CopyKey::NavHosts,
    };
    locale.t(key)
  }

  pub const fn subtitle(self) -> &'static str {
    self.subtitle_for(Locale::ZhCn)
  }

  pub const fn subtitle_for(self, locale: Locale) -> &'static str {
    let key = match self {
      Self::Chat => CopyKey::NavDescChat,
      Self::Files => CopyKey::NavDescFiles,
      Self::Runtime => CopyKey::NavDescRuntime,
      Self::Schedule => CopyKey::NavDescSchedule,
      Self::Extensions => CopyKey::NavDescExtensions,
      Self::Settings => CopyKey::NavDescSettings,
      Self::Hosts => CopyKey::NavDescHosts,
    };
    locale.t(key)
  }
}

/// Global feedback banner severity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BannerKind {
  Info,
  Success,
  Error,
}

/// Optional interactive CTA displayed inside the global notification banner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BannerAction {
  RevealPath(String),
}

/// Dismissible notification banner shown above the main workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BannerMessage {
  pub kind: BannerKind,
  pub text: String,
  pub action: Option<BannerAction>,
}

/// Active approval waterfall awaiting user decision (`approval/request`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingApproval {
  pub client_id: String,
  pub event_id: String,
  pub agent_id: String,
  pub payload: ApprovalRequestPayload,
}

/// Active question waterfall awaiting user answers (`user-questions/request`).
#[derive(Debug, Clone, PartialEq)]
pub struct PendingQuestions {
  pub client_id: String,
  pub event_id: String,
  pub agent_id: String,
  pub payload: AskUserQuestionRequestPayload,
}

/// Live server state synced over HTTP RPC and `/api/remote.mux`.
#[derive(Debug, Clone, Default)]
pub struct ServerSnapshot {
  pub health: Option<HealthStatus>,
  pub host_home: Option<String>,
  pub client_id: Option<String>,
  pub models: Option<ModelCatalog>,
  pub presets: Vec<AgentPresetRow>,
  pub permission_catalog: Option<PermissionCatalog>,
  pub permission_catalog_tick: u64,
  pub workspaces: Vec<WorkspaceView>,
  pub archived_session_ids: Vec<String>,
  pub pinned_session_ids: Vec<String>,
  pub sessions: Vec<SessionSummary>,
  pub active_session_id: Option<String>,
  pub bundles: Vec<BundleInfo>,
  pub plugin_inventory: Option<PluginInventorySnapshot>,
  pub mcp_servers: Vec<McpManagedServerView>,
  pub schedules: Vec<ScheduleCatalogEntry>,
  pub schedule_tick: u64,
  pub plugin_logs: Vec<String>,
  pub settings_revision_tick: u64,
  pub pending_approvals: Vec<PendingApproval>,
  pub pending_questions: Vec<PendingQuestions>,
}

impl ServerSnapshot {
  /// Total number of declared models across all provider groups.
  pub fn model_count(&self) -> usize {
    self
      .models
      .as_ref()
      .map(|catalog| catalog.groups.iter().map(|g| g.models.len()).sum())
      .unwrap_or(0)
  }

  /// Display string for the host's default `provider/model`.
  pub fn default_model_label(&self) -> Option<String> {
    self
      .models
      .as_ref()
      .map(|m| format!("{}/{}", m.default.provider, m.default.model))
  }

  /// Apply one `workspace/follow` frame to the in-memory workspace state.
  pub fn apply_workspace_frame(&mut self, frame: WorkspaceFollowFrame) {
    match frame {
      WorkspaceFollowFrame::Baseline { value } | WorkspaceFollowFrame::Replace { value } => {
        self.workspaces = value.items;
        self.archived_session_ids = value.archived_session_ids;
        self.pinned_session_ids = value.pinned_session_ids;
      }
      WorkspaceFollowFrame::Upsert { workspace } => {
        if let Some(existing) = self
          .workspaces
          .iter_mut()
          .find(|w| w.workspace_id == workspace.workspace_id)
        {
          *existing = workspace;
        } else {
          self.workspaces.push(workspace);
        }
      }
      WorkspaceFollowFrame::Remove { workspace_id } => {
        self.workspaces.retain(|w| w.workspace_id != workspace_id);
      }
      WorkspaceFollowFrame::Order { workspace_ids } => {
        let mut reordered = Vec::with_capacity(self.workspaces.len());
        for id in &workspace_ids {
          if let Some(pos) = self.workspaces.iter().position(|w| &w.workspace_id == id) {
            reordered.push(self.workspaces.remove(pos));
          }
        }
        reordered.append(&mut self.workspaces);
        self.workspaces = reordered;
      }
      WorkspaceFollowFrame::Archived {
        archived_session_ids,
      } => {
        self.archived_session_ids = archived_session_ids;
      }
      WorkspaceFollowFrame::Pinned { pinned_session_ids } => {
        self.pinned_session_ids = pinned_session_ids;
      }
    }
  }

  /// Apply one `$events` downlink frame (`ready`, `emit`, `waterfall`, `cancel`).
  pub fn apply_remote_event(&mut self, frame: RemoteEventDownlinkFrame) {
    match frame {
      RemoteEventDownlinkFrame::Ready { client_id, host } => {
        self.client_id = Some(client_id);
        self.host_home = Some(host.home);
      }
      RemoteEventDownlinkFrame::Emit { event, args } => {
        if event.starts_with("plugin-manager/") {
          let line = format!(
            "[{}] {}",
            event,
            serde_json::to_string(&args).unwrap_or_else(|_| "[]".to_string())
          );
          self.plugin_logs.push(line);
          if self.plugin_logs.len() > 200 {
            let overflow = self.plugin_logs.len() - 200;
            self.plugin_logs.drain(0..overflow);
          }
        } else if event == "api-session/added" {
          if let Some(first) = args.first()
            && let Ok(summary) = serde_json::from_value::<SessionSummary>(first.clone())
          {
            if let Some(existing) = self
              .sessions
              .iter_mut()
              .find(|s| s.session_id == summary.session_id)
            {
              *existing = summary;
            } else {
              self.sessions.insert(0, summary);
            }
          }
        } else if event == "api-session/removed" {
          if let Some(id) = args.first().and_then(|v| v.as_str()) {
            self.sessions.retain(|s| s.session_id != id);
            if self.active_session_id.as_deref() == Some(id) {
              self.active_session_id = self.sessions.first().map(|s| s.session_id.clone());
            }
          }
        } else if event == "api-session/status" {
          if let (Some(id), Some(running)) = (
            args.first().and_then(|v| v.as_str()),
            args.get(1).and_then(|v| v.as_bool()),
          ) && let Some(session) = self.sessions.iter_mut().find(|s| s.session_id == id)
          {
            session.running = running;
          }
        } else if event == "settings/document-updated" {
          self.settings_revision_tick = self.settings_revision_tick.wrapping_add(1);
        } else if event == "permission-presets/catalog-changed" {
          self.permission_catalog_tick = self.permission_catalog_tick.wrapping_add(1);
        } else if event == "schedule/changed" {
          self.schedule_tick = self.schedule_tick.wrapping_add(1);
        } else if event == "api-session/activity"
          && let (Some(id), Some(updated_at)) = (
            args.first().and_then(|v| v.as_str()),
            args.get(1).and_then(|v| v.as_u64()),
          )
          && let Some(session) = self.sessions.iter_mut().find(|s| s.session_id == id)
        {
          session.updated_at = updated_at;
        }
      }
      RemoteEventDownlinkFrame::Waterfall {
        event,
        event_id,
        agent_id,
        request,
      } => {
        let client_id = self.client_id.clone().unwrap_or_default();
        if event == "approval/request"
          && let Ok(payload) = serde_json::from_value::<ApprovalRequestPayload>(request.clone())
        {
          self.pending_approvals.retain(|p| p.event_id != event_id);
          self.pending_approvals.push(PendingApproval {
            client_id,
            event_id,
            agent_id,
            payload,
          });
        } else if event == "user-questions/request"
          && let Ok(payload) = serde_json::from_value::<AskUserQuestionRequestPayload>(request)
        {
          self.pending_questions.retain(|p| p.event_id != event_id);
          self.pending_questions.push(PendingQuestions {
            client_id,
            event_id,
            agent_id,
            payload,
          });
        }
      }
      RemoteEventDownlinkFrame::Cancel { event_id } => {
        self.pending_approvals.retain(|p| p.event_id != event_id);
        self.pending_questions.retain(|p| p.event_id != event_id);
      }
    }
  }
}

/// Maximum number of per-session composer drafts retained in memory.
pub const MAX_SESSION_DRAFTS: usize = 64;

fn draft_key(session_id: Option<&str>) -> String {
  session_id.unwrap_or_default().to_string()
}

/// Read the stored composer draft for `session_id` (empty string when absent).
pub fn get_session_draft<'a>(
  drafts: &'a HashMap<String, String>,
  session_id: Option<&str>,
) -> &'a str {
  let key = session_id.unwrap_or_default();
  drafts.get(key).map(String::as_str).unwrap_or("")
}

/// Store or clear the composer draft for `session_id` with bounded capacity.
pub fn set_session_draft(
  drafts: &mut HashMap<String, String>,
  session_id: Option<&str>,
  text: String,
) {
  let key = draft_key(session_id);
  if text.is_empty() {
    drafts.remove(&key);
    return;
  }
  if !drafts.contains_key(&key)
    && drafts.len() >= MAX_SESSION_DRAFTS
    && let Some(evict) = drafts.keys().find(|k| k.as_str() != key.as_str()).cloned()
  {
    drafts.remove(&evict);
  }
  drafts.insert(key, text);
}

/// Shared copyable reactive context for the entire Dioxus application.
#[derive(Clone, Copy)]
pub struct AppState {
  pub hosts: Signal<HostsStore>,
  pub client: Signal<Option<DshClient>>,
  pub connection_state: Signal<ConnectionState>,
  pub connection_seq: Signal<u64>,
  pub snapshot: Signal<ServerSnapshot>,
  pub nav: Signal<NavSection>,
  pub banner: Signal<Option<BannerMessage>>,
  pub theme: Signal<Theme>,
  pub locale: Signal<Locale>,
  pub sidebar_collapsed: Signal<bool>,
  pub composer_send_mode: Signal<ComposerSendMode>,
  pub connecting: Signal<bool>,
  pub last_error: Signal<Option<String>>,
  pub composer_drafts: Signal<HashMap<String, String>>,
  pub terminal_appearance: Signal<TerminalAppearance>,
  pub local_projects: Signal<Vec<String>>,
  pub active_local_project: Signal<Option<String>>,
  pub preferred_runtime_tab: Signal<String>,
  pub preferred_files_scope: Signal<String>,
  pub pending_local_terminal_cwd: Signal<Option<String>>,
}

impl AppState {
  /// Initialize signals inside the root `App` component.
  pub fn init() -> Self {
    let loaded_hosts = load_hosts_store();
    let initial_theme = Theme::parse(loaded_hosts.theme_name());
    let initial_locale = Locale::parse(loaded_hosts.locale_code());
    let initial_sidebar_collapsed = loaded_hosts.sidebar_collapsed;
    let initial_send_mode = loaded_hosts.composer_send_mode();
    let initial_terminal_appearance = loaded_hosts.terminal_appearance.clone().sanitized();
    let initial_local_projects = loaded_hosts.local_projects.clone();
    let initial_active_local = loaded_hosts
      .active_local_project
      .clone()
      .or_else(|| initial_local_projects.first().cloned());
    let initial_runtime_tab = if is_local_pty_supported() {
      "local".to_string()
    } else {
      "terminals".to_string()
    };
    let initial_files_scope = if is_local_fs_supported() {
      "local".to_string()
    } else {
      "remote".to_string()
    };
    let initial_nav = match loaded_hosts.active_host() {
      Some(host) if host.has_token() && host.auto_connect => NavSection::Chat,
      _ => NavSection::Hosts,
    };

    Self {
      hosts: use_signal(|| loaded_hosts),
      client: use_signal(|| None),
      connection_state: use_signal(|| ConnectionState::Disconnected),
      connection_seq: use_signal(|| 0u64),
      snapshot: use_signal(ServerSnapshot::default),
      nav: use_signal(|| initial_nav),
      banner: use_signal(|| None),
      theme: use_signal(|| initial_theme),
      locale: use_signal(|| initial_locale),
      sidebar_collapsed: use_signal(|| initial_sidebar_collapsed),
      composer_send_mode: use_signal(|| initial_send_mode),
      connecting: use_signal(|| false),
      last_error: use_signal(|| None),
      composer_drafts: use_signal(HashMap::new),
      terminal_appearance: use_signal(|| initial_terminal_appearance),
      local_projects: use_signal(|| initial_local_projects),
      active_local_project: use_signal(|| initial_active_local),
      preferred_runtime_tab: use_signal(|| initial_runtime_tab),
      preferred_files_scope: use_signal(|| initial_files_scope),
      pending_local_terminal_cwd: use_signal(|| None),
    }
  }

  /// Reactively read the composer draft belonging to `session_id`.
  pub fn draft_for_session(self, session_id: Option<&str>) -> String {
    let map = self.composer_drafts.read();
    get_session_draft(&map, session_id).to_string()
  }

  /// Non-reactively peek the composer draft belonging to `session_id`.
  pub fn peek_draft_for_session(self, session_id: Option<&str>) -> String {
    let map = self.composer_drafts.peek();
    get_session_draft(&map, session_id).to_string()
  }

  /// Update or clear the composer draft belonging to `session_id`.
  pub fn set_draft_for_session(mut self, session_id: Option<&str>, text: String) {
    let mut map = self.composer_drafts.write();
    set_session_draft(&mut map, session_id, text);
  }

  /// Clear the composer draft for `session_id`.
  pub fn clear_draft_for_session(self, session_id: Option<&str>) {
    self.set_draft_for_session(session_id, String::new());
  }

  /// Apply and persist the selected UI theme (`System` / `Light` / `Dark`).
  pub fn set_theme(mut self, next: Theme) {
    self.theme.set(next.clone());
    self.hosts.write().set_theme_name(next.as_str());
    let _ = self.persist_hosts();
  }

  /// Apply and persist the selected UI locale (`zh-CN` / `en-US`).
  pub fn set_locale(mut self, next: Locale) {
    self.locale.set(next);
    self.hosts.write().set_locale_code(next.code());
    let _ = self.persist_hosts();
  }

  /// Apply and persist desktop sidebar collapse preference.
  pub fn set_sidebar_collapsed(mut self, collapsed: bool) {
    self.sidebar_collapsed.set(collapsed);
    self.hosts.write().sidebar_collapsed = collapsed;
    let _ = self.persist_hosts();
  }

  /// Apply and persist terminal palette, Nerd Font stack, font size, line height, and external terminal app.
  pub fn set_terminal_appearance(mut self, mut next: TerminalAppearance) {
    next.user_configured = true;
    let clean = next.sanitized();
    self.terminal_appearance.set(clean.clone());
    self.hosts.write().terminal_appearance = clean;
    let _ = self.persist_hosts();
  }

  /// Register or focus a local project directory, persisting it to `hosts.json`.
  pub fn add_or_select_local_project(mut self, raw_path: &str) -> Option<String> {
    let added = {
      let mut store = self.hosts.write();
      let res = store.add_local_project(raw_path)?;
      self.local_projects.set(store.local_projects.clone());
      self.active_local_project.set(store.active_local_project.clone());
      res
    };
    let _ = self.persist_hosts();
    Some(added)
  }

  /// Remove a saved local project directory from `hosts.json`.
  pub fn remove_local_project(mut self, path: &str) {
    {
      let mut store = self.hosts.write();
      if !store.remove_local_project(path) {
        return;
      }
      self.local_projects.set(store.local_projects.clone());
      self.active_local_project.set(store.active_local_project.clone());
    }
    let _ = self.persist_hosts();
  }

  /// Navigate to Runtime -> Local Terminal and request an immediate PTY in `cwd`.
  pub fn open_local_terminal_at(mut self, cwd: String) {
    let trimmed = cwd.trim();
    if trimmed.is_empty() {
      return;
    }
    self.preferred_runtime_tab.set("local".to_string());
    self.pending_local_terminal_cwd.set(Some(trimmed.to_string()));
    self.nav.set(NavSection::Runtime);
  }

  /// Open `dir` in Files -> Local Project mode and persist it in `local_projects`.
  pub fn open_local_files_at(mut self, dir: String) {
    if self.add_or_select_local_project(&dir).is_some() {
      self.preferred_files_scope.set("local".to_string());
      self.nav.set(NavSection::Files);
    }
  }

  /// Apply and persist composer send shortcut mode (`CmdEnter` / `Enter`).
  pub fn set_composer_send_mode(mut self, mode: ComposerSendMode) {
    self.composer_send_mode.set(mode);
    self.hosts.write().set_composer_send_mode(mode);
    let _ = self.persist_hosts();
  }

  /// Persist desktop Chat 3-pane split percentages (`session_rail_pct`, `workbench_pct`).
  pub fn save_pane_splits(mut self, session_rail_pct: Option<u8>, workbench_pct: Option<u8>) {
    {
      let mut h = self.hosts.write();
      if let Some(r) = session_rail_pct {
        h.session_rail_pct = Some(r.clamp(14, 36));
      }
      if let Some(w) = workbench_pct {
        h.workbench_pct = Some(w.clamp(22, 50));
      }
    }
    let _ = self.persist_hosts();
  }

  pub fn notify(mut self, kind: BannerKind, text: impl Into<String>) {
    self.banner.set(Some(BannerMessage {
      kind,
      text: text.into(),
      action: None,
    }));
  }

  /// Show a banner with an optional "Reveal in Finder" action on native Desktop targets.
  pub fn notify_with_reveal(
    mut self,
    kind: BannerKind,
    text: impl Into<String>,
    saved_path: impl Into<String>,
  ) {
    let action = if cfg!(all(
      feature = "desktop",
      not(target_os = "ios"),
      not(target_os = "android")
    )) {
      Some(BannerAction::RevealPath(saved_path.into()))
    } else {
      None
    };
    self.banner.set(Some(BannerMessage {
      kind,
      text: text.into(),
      action,
    }));
  }

  /// Persist the current `HostsStore` to disk and surface any storage failure cleanly.
  pub fn persist_hosts(self) -> bool {
    let store = self.hosts.peek().clone();
    let locale = *self.locale.peek();
    match save_hosts_store(&store) {
      Ok(()) => true,
      Err(err) => {
        let msg = if locale == Locale::EnUs {
          format!("Failed to save server configuration: {err}")
        } else {
          format!("保存服务器配置失败：{err}")
        };
        self.notify(BannerKind::Error, msg);
        false
      }
    }
  }
}

/// Human-readable label for a `ConnectionState` in Chinese (default).
pub fn connection_state_label(state: &ConnectionState) -> &'static str {
  connection_state_label_for(state, Locale::ZhCn)
}

/// Human-readable localized label for a `ConnectionState`.
pub fn connection_state_label_for(state: &ConnectionState, locale: Locale) -> &'static str {
  let key = match state {
    ConnectionState::Disconnected => CopyKey::ConnDisconnected,
    ConnectionState::Connecting => CopyKey::ConnConnecting,
    ConnectionState::Connected { .. } => CopyKey::ConnConnected,
    ConnectionState::Reconnecting { .. } => CopyKey::ConnReconnecting,
    ConnectionState::Failed { .. } => CopyKey::ConnFailed,
    ConnectionState::Closed => CopyKey::ConnClosed,
  };
  locale.t(key)
}

/// Disconnect the currently active host and stop all its background stream loops.
pub fn disconnect_host(mut state: AppState) {
  let next_seq = state.connection_seq.peek().wrapping_add(1);
  state.connection_seq.set(next_seq);
  if let Some(old_client) = state.client.write().take() {
    old_client.close();
  }
  state.connecting.set(false);
  state.connection_state.set(ConnectionState::Disconnected);
  state.snapshot.set(ServerSnapshot::default());
  state.last_error.set(None);
}

/// Clear the browser `HttpOnly` session cookie (on Web) and disconnect the active host.
pub async fn logout_web_host(mut state: AppState) {
  if let Some(client) = state.client.peek().clone() {
    let _ = client.logout_web_session().await;
  } else if let Some(host) = state.hosts.peek().active_host().cloned()
    && let Ok(client) = host.build_client()
  {
    let _ = client.logout_web_session().await;
    client.close();
  }
  {
    let mut store = state.hosts.write();
    if let Some(active_id) = store.active_host_id.clone()
      && let Some(profile) = store.hosts.iter_mut().find(|h| h.id == active_id)
    {
      profile.bearer_token.clear();
    }
  }
  disconnect_host(state);
  let locale = *state.locale.peek();
  state.notify(
    BannerKind::Info,
    locale.pick(
      "已退出当前浏览器会话并清除认证 Cookie",
      "Signed out of browser session and cleared authentication cookie",
    ),
  );
}

/// Connect to the specified host profile id, replacing any previous active client.
pub async fn connect_host(mut state: AppState, host_id: String) {
  let locale = *state.locale.peek();
  let profile = {
    let mut store = state.hosts.write();
    if store.set_active(&host_id) {
      store.find(&host_id).cloned()
    } else {
      None
    }
  };
  let Some(profile) = profile else {
    state.notify(
      BannerKind::Error,
      locale.pick("未找到指定的服务器配置", "Selected server profile was not found"),
    );
    return;
  };
  let _ = state.persist_hosts();

  // Invalidate any stale background stream tasks from previous connections.
  let my_seq = state.connection_seq.peek().wrapping_add(1);
  state.connection_seq.set(my_seq);
  if let Some(old_client) = state.client.write().take() {
    old_client.close();
  }

  state.connecting.set(true);
  state.last_error.set(None);
  state.connection_state.set(ConnectionState::Connecting);
  state.snapshot.set(ServerSnapshot::default());

  let client = match profile.build_client() {
    Ok(c) => c,
    Err(err) => {
      state.connecting.set(false);
      state.connection_state.set(ConnectionState::Failed {
        error: err.clone(),
      });
      state.last_error.set(Some(err.clone()));
      state.notify(BannerKind::Error, err);
      return;
    }
  };

  state.client.set(Some(client.clone()));

  // Start watching mux connection state transitions immediately.
  {
    let mut rx = client.subscribe_connection_state();
    let mut watcher_state = state;
    spawn(async move {
      loop {
        if *watcher_state.connection_seq.peek() != my_seq {
          break;
        }
        let current = rx.borrow().clone();
        watcher_state.connection_state.set(current);
        if rx.changed().await.is_err() {
          break;
        }
      }
    });
  }

  // Step 1: Verify `/healthz` reachability.
  match client.healthz().await {
    Ok(health) => {
      if *state.connection_seq.peek() != my_seq {
        return;
      }
      state.snapshot.write().health = Some(health);
    }
    Err(err) => {
      if *state.connection_seq.peek() != my_seq {
        return;
      }
      let msg = if locale == Locale::EnUs {
        format!("Unable to connect to {} ({}): {err}", profile.name, profile.base_url)
      } else {
        format!("无法连接 {} ({})：{err}", profile.name, profile.base_url)
      };
      state.connecting.set(false);
      state.connection_state.set(ConnectionState::Failed {
        error: msg.clone(),
      });
      state.last_error.set(Some(msg.clone()));
      state.notify(BannerKind::Error, msg);
      return;
    }
  }

  // Step 1.2 (Native Desktop / Mobile): Fail fast if Bearer Token is not configured yet.
  #[cfg(not(target_arch = "wasm32"))]
  if !profile.has_token() {
    let msg = if locale == Locale::EnUs {
      format!(
        "Server \"{}\" is healthy, but DSH_API_TOKEN is not set yet. Enter your token below to save and connect.",
        profile.name
      )
    } else {
      format!(
        "服务器「{}」健康就绪，但尚未填写 DSH_API_TOKEN。请在下方输入访问凭证后再保存连接。",
        profile.name
      )
    };
    state.connecting.set(false);
    state.connection_state.set(ConnectionState::Failed {
      error: msg.clone(),
    });
    state.last_error.set(Some(msg.clone()));
    state.notify(BannerKind::Info, msg);
    return;
  }

  // Step 1.5 (Web WASM): Exchange Bearer Token for a same-origin `HttpOnly; SameSite=Strict` cookie
  // so browser `new WebSocket("/api/remote.mux")` authenticates without putting secrets in URLs.
  #[cfg(target_arch = "wasm32")]
  if profile.has_token() {
    if let Err(err) = client.establish_web_session().await {
      if *state.connection_seq.peek() != my_seq {
        return;
      }
      let msg = if locale == Locale::EnUs {
        format!("Browser session authentication failed (check DSH_API_TOKEN): {err}")
      } else {
        format!("浏览器会话认证失败（请检查 DSH_API_TOKEN）：{err}")
      };
      state.connecting.set(false);
      state.connection_state.set(ConnectionState::Failed {
        error: msg.clone(),
      });
      state.last_error.set(Some(msg.clone()));
      state.notify(BannerKind::Error, msg);
      return;
    }
  }

  // Step 2: Establish `/api/remote.mux` WebSocket.
  if let Err(err) = client.connect().await {
    if *state.connection_seq.peek() != my_seq {
      return;
    }
    let err_text = err.to_string();
    let msg = if err_text.contains("HTTP 401") || err_text.contains("401 Unauthorized") {
      locale
        .pick(
          "认证未通过（HTTP 401）：请检查并更新正确的 DSH_API_TOKEN。",
          "Authentication failed (HTTP 401): please check and update DSH_API_TOKEN.",
        )
        .to_string()
    } else if err_text.contains("HTTP 403") || err_text.contains("403 Forbidden") {
      locale
        .pick(
          "访问被拒绝（HTTP 403）：请确认服务端 DSH_TRUSTED_HOSTS 已包含当前域名。",
          "Access denied (HTTP 403): verify that DSH_TRUSTED_HOSTS includes this host.",
        )
        .to_string()
    } else if locale == Locale::EnUs {
      format!("WebSocket /api/remote.mux handshake failed: {err_text}")
    } else {
      format!("WebSocket /api/remote.mux 握手失败：{err_text}")
    };
    state.connecting.set(false);
    state.connection_state.set(ConnectionState::Failed {
      error: msg.clone(),
    });
    state.last_error.set(Some(msg.clone()));
    state.notify(BannerKind::Error, msg);
    return;
  }

  if *state.connection_seq.peek() != my_seq {
    return;
  }

  // Step 3: Load initial read-only server metadata.
  refresh_snapshot(state, my_seq).await;

  if *state.connection_seq.peek() != my_seq {
    return;
  }

  // Step 4: Spawn live multiplexed streams (`$events`, `workspace/follow`, `mcpManager/watch`).
  spawn_events_supervisor(state, client.clone(), my_seq);
  spawn_workspaces_supervisor(state, client.clone(), my_seq);
  spawn_mcp_supervisor(state, client, my_seq);

  state.connecting.set(false);
  state.notify(
    BannerKind::Success,
    if locale == Locale::EnUs {
      format!("Connected to {} ({})", profile.name, profile.base_url)
    } else {
      format!("已连接到 {} ({})", profile.name, profile.base_url)
    },
  );
}

/// Create a new session in the active (or first) remote workspace and switch to `NavSection::Chat`.
pub async fn create_quick_session(mut state: AppState) {
  let locale = *state.locale.peek();
  let Some(client) = state.client.peek().clone() else {
    state.nav.set(NavSection::Hosts);
    state.notify(
      BannerKind::Info,
      locale.pick(
        "请先连接到 DSH Server 再新建会话",
        "Connect to a DSH Server before creating a session",
      ),
    );
    return;
  };
  let workspace_id = {
    let snap = state.snapshot.peek();
    snap
      .active_session_id
      .as_deref()
      .and_then(|sid| {
        snap
          .workspaces
          .iter()
          .find(|w| w.session_ids.iter().any(|id| id == sid))
          .map(|w| w.workspace_id.clone())
      })
      .or_else(|| snap.workspaces.first().map(|w| w.workspace_id.clone()))
  };
  let req = SessionCreateRequest {
    workspace_id,
    ..SessionCreateRequest::default()
  };
  match client.create_session(req).await {
    Ok(created) => {
      let new_sid = created.session_id.clone();
      if let Ok(list) = client.list_sessions(SessionListRequest::default()).await {
        let mut snap = state.snapshot.write();
        snap.sessions = list.items;
        snap.active_session_id = Some(new_sid);
      } else {
        state.snapshot.write().active_session_id = Some(new_sid);
      }
      state.nav.set(NavSection::Chat);
    }
    Err(err) => {
      let msg = if locale == Locale::EnUs {
        format!("Failed to create session: {err}")
      } else {
        format!("创建会话失败：{err}")
      };
      state.notify(BannerKind::Error, msg);
    }
  }
}

/// Pull fresh models, presets, sessions, bundles, and plugin inventory from the active client.
pub async fn refresh_snapshot(mut state: AppState, expected_seq: u64) {
  let Some(client) = state.client.peek().clone() else {
    return;
  };

  if let Ok(health) = client.healthz().await
    && *state.connection_seq.peek() == expected_seq
  {
    state.snapshot.write().health = Some(health);
  }

  match client.models_catalog().await {
    Ok(catalog) if *state.connection_seq.peek() == expected_seq => {
      state.snapshot.write().models = Some(catalog);
    }
    Err(err) if *state.connection_seq.peek() == expected_seq => {
      let locale = *state.locale.peek();
      let msg = if locale == Locale::EnUs {
        format!("Failed to fetch model catalog (check Bearer Token): {err}")
      } else {
        format!("读取模型列表失败（请检查 Bearer Token）：{err}")
      };
      state.last_error.set(Some(msg));
    }
    _ => {}
  }

  if let Ok(roster) = client.list_agent_presets().await
    && *state.connection_seq.peek() == expected_seq
  {
    state.snapshot.write().presets = roster.presets;
  }

  if let Ok(perm_catalog) = client.permission_presets_catalog().await
    && *state.connection_seq.peek() == expected_seq
  {
    state.snapshot.write().permission_catalog = Some(perm_catalog);
  }

  if let Ok(list) = client.list_sessions(SessionListRequest::default()).await
    && *state.connection_seq.peek() == expected_seq
  {
    let mut snap = state.snapshot.write();
    snap.sessions = list.items;
    if snap.active_session_id.is_none()
      && let Some(first) = snap.sessions.first()
    {
      snap.active_session_id = Some(first.session_id.clone());
    }
  }

  if let Ok(bundles) = client.list_bundles(None).await
    && *state.connection_seq.peek() == expected_seq
  {
    state.snapshot.write().bundles = bundles;
  }

  if let Ok(inventory) = client.list_plugin_inventory().await
    && *state.connection_seq.peek() == expected_seq
  {
    state.snapshot.write().plugin_inventory = Some(inventory);
  }

  if let Ok(schedules) = client.schedule_catalog().await
    && *state.connection_seq.peek() == expected_seq
  {
    state.snapshot.write().schedules = schedules;
  }
}

fn spawn_events_supervisor(mut state: AppState, client: DshClient, my_seq: u64) {
  spawn(async move {
    let mut rx = client.subscribe_connection_state();
    #[cfg(not(target_arch = "wasm32"))]
    let mut turn_started_at = std::collections::HashMap::<String, std::time::Instant>::new();
    loop {
      if *state.connection_seq.peek() != my_seq {
        break;
      }
      if let Ok(mut stream) = client.open_events().await {
        while let Some(item) = stream.next_item().await {
          if *state.connection_seq.peek() != my_seq {
            return;
          }
          match item {
            Ok(frame) => {
              let notify_enabled = state.hosts.peek().desktop_notifications;
              let locale = *state.locale.peek();
              if notify_enabled {
                match &frame {
                  RemoteEventDownlinkFrame::Waterfall { event, request, .. }
                    if event == "approval/request" =>
                  {
                    let tool_name = request
                      .get("toolName")
                      .and_then(|v| v.as_str())
                      .unwrap_or("tool");
                    let body = if locale == Locale::EnUs {
                      format!("Agent requested to run tool: {tool_name}")
                    } else {
                      format!("Agent 请求执行工具：{tool_name}")
                    };
                    crate::desktop::send_os_notification(
                      "DSH Desktop",
                      locale.pick("需要工具审批", "Tool Approval Needed"),
                      &body,
                      false,
                    );
                  }
                  RemoteEventDownlinkFrame::Waterfall { event, request, .. }
                    if event == "user-questions/request" =>
                  {
                    let question = request
                      .get("questions")
                      .and_then(|v| v.as_array())
                      .and_then(|arr| arr.first())
                      .and_then(|q| q.get("question"))
                      .and_then(|s| s.as_str())
                      .unwrap_or_else(|| {
                        locale.pick("Agent 正在等待你的回复", "Agent is waiting for your reply")
                      });
                    crate::desktop::send_os_notification(
                      "DSH Desktop",
                      locale.pick("Agent 需要你的输入", "Agent Needs Your Input"),
                      question,
                      false,
                    );
                  }
                  #[cfg(not(target_arch = "wasm32"))]
                  RemoteEventDownlinkFrame::Emit { event, args }
                    if event == "api-session/status" =>
                  {
                    if let (Some(sid), Some(running)) = (
                      args.first().and_then(|v| v.as_str()),
                      args.get(1).and_then(|v| v.as_bool()),
                    ) {
                      if running {
                        turn_started_at
                          .entry(sid.to_string())
                          .or_insert_with(std::time::Instant::now);
                      } else if let Some(started) = turn_started_at.remove(sid)
                        && started.elapsed() >= std::time::Duration::from_secs(8)
                      {
                        let title = state
                          .snapshot
                          .peek()
                          .sessions
                          .iter()
                          .find(|s| s.session_id == sid)
                          .map(crate::transcript::session_display_title)
                          .unwrap_or_else(|| sid.chars().take(12).collect());
                        let body = if locale == Locale::EnUs {
                          format!("Session \"{title}\" finished its turn")
                        } else {
                          format!("会话「{title}」已完成本轮执行")
                        };
                        crate::desktop::send_os_notification(
                          "DSH Desktop",
                          locale.pick("长回合任务已完成", "Long Turn Completed"),
                          &body,
                          false,
                        );
                      }
                    }
                  }
                  _ => {}
                }
              }
              state.snapshot.write().apply_remote_event(frame);
            }
            Err(err) => {
              if err.is_carrier_lost() {
                break;
              }
              let locale = *state.locale.peek();
              let msg = if locale == Locale::EnUs {
                format!("$events stream error: {err}")
              } else {
                format!("$events 流错误：{err}")
              };
              state.last_error.set(Some(msg));
              break;
            }
          }
        }
      }
      if !wait_for_reconnect(&mut rx, state, my_seq).await {
        break;
      }
    }
  });
}

fn spawn_workspaces_supervisor(mut state: AppState, client: DshClient, my_seq: u64) {
  spawn(async move {
    let mut rx = client.subscribe_connection_state();
    loop {
      if *state.connection_seq.peek() != my_seq {
        break;
      }
      if let Ok(mut stream) = client.follow_workspaces().await {
        while let Some(item) = stream.next_item().await {
          if *state.connection_seq.peek() != my_seq {
            return;
          }
          match item {
            Ok(frame) => {
              state.snapshot.write().apply_workspace_frame(frame);
            }
            Err(_) => break,
          }
        }
      }
      if !wait_for_reconnect(&mut rx, state, my_seq).await {
        break;
      }
    }
  });
}

fn spawn_mcp_supervisor(mut state: AppState, client: DshClient, my_seq: u64) {
  spawn(async move {
    let mut rx = client.subscribe_connection_state();
    loop {
      if *state.connection_seq.peek() != my_seq {
        break;
      }
      if let Ok(mut stream) = client.watch_mcp().await {
        while let Some(item) = stream.next_item().await {
          if *state.connection_seq.peek() != my_seq {
            return;
          }
          match item {
            Ok(servers) => {
              state.snapshot.write().mcp_servers = servers;
            }
            Err(_) => break,
          }
        }
      }
      if !wait_for_reconnect(&mut rx, state, my_seq).await {
        break;
      }
    }
  });
}

/// Wait until the mux reaches a new `Connected` state, returning `false` if this connection was superseded or closed.
async fn wait_for_reconnect(
  rx: &mut tokio::sync::watch::Receiver<ConnectionState>,
  state: AppState,
  my_seq: u64,
) -> bool {
  loop {
    if *state.connection_seq.peek() != my_seq {
      return false;
    }
    if rx.changed().await.is_err() {
      return false;
    }
    match &*rx.borrow() {
      ConnectionState::Connected { .. } => return *state.connection_seq.peek() == my_seq,
      ConnectionState::Closed => return false,
      _ => {}
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use dsh_client_rs::{RemoteEventHostInfo, WorkspaceBaseline};
  use serde_json::json;

  fn sample_ws(id: &str, title: &str) -> WorkspaceView {
    WorkspaceView {
      workspace_id: id.to_string(),
      path: format!("/workspaces/{id}"),
      title: title.to_string(),
      session_ids: vec![],
      created_at: "2026-01-01T00:00:00Z".to_string(),
      updated_at: "2026-01-01T00:00:00Z".to_string(),
    }
  }

  #[test]
  fn applies_workspace_follow_frames_cleanly() {
    let mut snap = ServerSnapshot::default();
    snap.apply_workspace_frame(WorkspaceFollowFrame::Baseline {
      value: WorkspaceBaseline {
        items: vec![sample_ws("w1", "Alpha"), sample_ws("w2", "Beta")],
        archived_session_ids: vec!["s-old".into()],
        pinned_session_ids: vec!["s-pin".into()],
      },
    });
    assert_eq!(snap.workspaces.len(), 2);
    assert_eq!(snap.archived_session_ids, vec!["s-old"]);

    snap.apply_workspace_frame(WorkspaceFollowFrame::Upsert {
      workspace: sample_ws("w2", "Beta Renamed"),
    });
    assert_eq!(snap.workspaces[1].title, "Beta Renamed");

    snap.apply_workspace_frame(WorkspaceFollowFrame::Order {
      workspace_ids: vec!["w2".into(), "w1".into()],
    });
    assert_eq!(snap.workspaces[0].workspace_id, "w2");

    snap.apply_workspace_frame(WorkspaceFollowFrame::Remove {
      workspace_id: "w1".into(),
    });
    assert_eq!(snap.workspaces.len(), 1);
  }

  #[test]
  fn applies_remote_events_for_ready_approval_and_cancel() {
    let mut snap = ServerSnapshot::default();
    snap.apply_remote_event(RemoteEventDownlinkFrame::Ready {
      client_id: "cid-1".into(),
      host: RemoteEventHostInfo {
        home: "/home/dsh".into(),
      },
    });
    assert_eq!(snap.client_id.as_deref(), Some("cid-1"));
    assert_eq!(snap.host_home.as_deref(), Some("/home/dsh"));

    snap.apply_remote_event(RemoteEventDownlinkFrame::Waterfall {
      event: "approval/request".into(),
      event_id: "evt-1".into(),
      agent_id: "agent-1".into(),
      request: json!({
        "toolName": "bash",
        "callId": "call-1",
        "reason": "run ls"
      }),
    });
    assert_eq!(snap.pending_approvals.len(), 1);
    assert_eq!(snap.pending_approvals[0].payload.tool_name, "bash");

    snap.apply_remote_event(RemoteEventDownlinkFrame::Cancel {
      event_id: "evt-1".into(),
    });
    assert!(snap.pending_approvals.is_empty());
  }

  #[test]
  fn isolates_composer_drafts_per_session_with_bounded_capacity() {
    let mut map = HashMap::new();
    set_session_draft(&mut map, Some("sess-a"), "fix tests".into());
    set_session_draft(&mut map, Some("sess-b"), "refactor router".into());
    assert_eq!(get_session_draft(&map, Some("sess-a")), "fix tests");
    assert_eq!(get_session_draft(&map, Some("sess-b")), "refactor router");
    assert_eq!(get_session_draft(&map, Some("sess-c")), "");

    set_session_draft(&mut map, Some("sess-a"), String::new());
    assert_eq!(get_session_draft(&map, Some("sess-a")), "");
    assert_eq!(get_session_draft(&map, Some("sess-b")), "refactor router");

    for i in 0..(MAX_SESSION_DRAFTS + 10) {
      set_session_draft(&mut map, Some(&format!("s-{i}")), format!("draft-{i}"));
    }
    assert!(map.len() <= MAX_SESSION_DRAFTS);
  }
}
