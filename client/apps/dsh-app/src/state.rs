//! Reactive application state, multi-host connection lifecycle, and live stream supervision.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use dioxus::prelude::*;
use dioxus_shadcn::Theme;
use dsh_client_rs::{
  AgentPresetRow, ApprovalRequestPayload, AskUserQuestionRequestPayload, BridgeNodeInfo,
  BundleInfo, ConnectionConfig, ConnectionState, CotTranslationSnapshot, DshClient, HealthStatus,
  McpManagedServerView, ModelCatalog, PermissionCatalog, PluginInventorySnapshot,
  RemoteEventDownlinkFrame, ScheduleCatalogEntry, SessionAutoResumeView, SessionCreateRequest,
  SessionHandoffRecord, SessionListRequest, SessionSummary, WorkspaceFollowFrame, WorkspaceView,
  parse_pairing_deep_link, redeem_pair_code,
};
use uuid::Uuid;

use crate::hosts::{
  ComposerSendMode, HostProfile, HostsStore, is_loopback_url, load_hosts_store, save_hosts_store,
};
use crate::i18n::{CopyKey, Locale};
use crate::local_pty::{LocalPtyEvent, LocalPtyHandle, LocalPtySpawnRequest, spawn_local_pty};
use crate::platform::{ClientCapabilities, ClientFormFactor, PrimaryNavMode};
use crate::terminal_theme::TerminalAppearance;
use crate::vt_screen::{DEFAULT_TERM_COLS, DEFAULT_TERM_ROWS, VtScreen};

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

  /// Localized navigation label adapted to the active [`ClientCapabilities`].
  pub const fn label_for_caps(self, locale: Locale, caps: ClientCapabilities) -> &'static str {
    if matches!(caps.primary_nav, PrimaryNavMode::MobileCompanionTabs) {
      return match self {
        Self::Schedule => locale.pick("任务", "Tasks"),
        Self::Hosts => locale.pick("节点", "Nodes"),
        Self::Runtime => locale.pick("后台任务", "Background Jobs"),
        _ => self.label_for(locale),
      };
    }
    self.label_for(locale)
  }

  /// Localized navigation subtitle adapted to the active [`ClientCapabilities`].
  pub const fn subtitle_for_caps(self, locale: Locale, caps: ClientCapabilities) -> &'static str {
    if matches!(caps.primary_nav, PrimaryNavMode::MobileCompanionTabs) {
      return match self {
        Self::Schedule => locale.pick(
          "定时自动化任务与只读后台任务状态/日志监控",
          "Scheduled automations and read-only background job monitoring",
        ),
        Self::Hosts => locale.pick(
          "切换云端服务器与在线远程桌面节点",
          "Switch cloud servers and online bridged desktop nodes",
        ),
        Self::Runtime => locale.pick(
          "实时查看后台任务状态、日志流与终止操作",
          "Inspect live background job status, log streams, and termination",
        ),
        _ => self.subtitle_for(locale),
      };
    }
    self.subtitle_for(locale)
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
  /// True when the active session was chosen explicitly by the user (preserving deliberate views
  /// of archived sessions), false when auto-selected on connect or fallback.
  pub active_session_explicit: bool,
  pub bundles: Vec<BundleInfo>,
  pub plugin_inventory: Option<PluginInventorySnapshot>,
  pub mcp_servers: Vec<McpManagedServerView>,
  pub schedules: Vec<ScheduleCatalogEntry>,
  pub schedule_tick: u64,
  pub plugin_logs: Vec<String>,
  pub settings_revision_tick: u64,
  pub pending_approvals: Vec<PendingApproval>,
  pub pending_questions: Vec<PendingQuestions>,
  pub auto_resume: Option<SessionAutoResumeView>,
  pub cot_translation: Option<CotTranslationSnapshot>,
  pub active_handoffs: Vec<SessionHandoffRecord>,
  pub bridge_nodes: Vec<BridgeNodeInfo>,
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

  /// Return true when `session_id` is currently archived in workspace metadata.
  pub fn is_session_archived(&self, session_id: &str) -> bool {
    self.archived_session_ids.iter().any(|id| id == session_id)
  }

  /// Return the first session id that is not archived (preferring active conversations).
  pub fn first_unarchived_session_id(&self) -> Option<String> {
    self
      .sessions
      .iter()
      .find(|s| !self.is_session_archived(&s.session_id))
      .map(|s| s.session_id.clone())
  }

  /// Record an explicit user session selection.
  pub fn select_session(&mut self, session_id: String) {
    self.active_session_id = Some(session_id);
    self.active_session_explicit = true;
  }

  /// Apply one `workspace/follow` frame to the in-memory workspace state.
  pub fn apply_workspace_frame(&mut self, frame: WorkspaceFollowFrame) {
    match frame {
      WorkspaceFollowFrame::Baseline { value } | WorkspaceFollowFrame::Replace { value } => {
        self.workspaces = value.items;
        self.archived_session_ids = value.archived_session_ids;
        self.pinned_session_ids = value.pinned_session_ids;
        if !self.active_session_explicit
          && let Some(cur) = self.active_session_id.as_deref()
          && self.is_session_archived(cur)
        {
          self.active_session_id = self.first_unarchived_session_id();
        }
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
        let was_active_archived = self
          .active_session_id
          .as_deref()
          .is_some_and(|cur| self.is_session_archived(cur));
        self.archived_session_ids = archived_session_ids;
        if let Some(cur) = self.active_session_id.as_deref()
          && self.is_session_archived(cur)
          && (!was_active_archived || !self.active_session_explicit)
        {
          self.active_session_id = self.first_unarchived_session_id();
          self.active_session_explicit = false;
        }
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
              self.active_session_id = self.first_unarchived_session_id();
              self.active_session_explicit = false;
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

/// Persistent in-process local PTY session owned by [`AppState`] so it survives
/// `NavSection` navigation and `RuntimeView` tab switches.
#[derive(Clone)]
pub struct LocalTerminalSession {
  pub id: String,
  pub title: String,
  pub cwd: String,
  pub cols: u16,
  pub rows: u16,
  pub exited: Option<Option<i32>>,
  pub handle: LocalPtyHandle,
  pub screen: Rc<RefCell<VtScreen>>,
}

/// Target frame coalescing interval (ms) for high-throughput PTY output (~60 fps cap).
pub const PTY_FRAME_INTERVAL_MS: u64 = 16;
const MAX_PTY_BATCH_BYTES: usize = 256 * 1024;

/// Compute remaining wait milliseconds before the next throttled terminal flush
/// (0 ms on leading edge when at least `interval_ms` has elapsed since the prior flush).
pub const fn coalesce_delay_ms(elapsed_ms: u64, interval_ms: u64) -> u64 {
  interval_ms.saturating_sub(elapsed_ms)
}

/// Remove a session by `id` from `ids` and choose the next active session id cleanly.
pub fn pick_next_active_session_id(
  remaining_ids: &[String],
  current_active: Option<&str>,
  removed_id: &str,
) -> Option<String> {
  if let Some(cur) = current_active
    && cur != removed_id
    && remaining_ids.iter().any(|id| id == cur)
  {
    return Some(cur.to_string());
  }
  remaining_ids.first().cloned()
}

/// In-app drag payload for dragging files from the file tree or preview header into chat
/// (pure Dioxus state, zero JS `eval`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InternalDraggedFile {
  pub path: String,
  pub local_root: Option<String>,
  pub is_dir: bool,
}

/// Append a formatted `@path` mention to an existing composer draft with clean spacing.
pub fn append_mention_to_draft(existing: &str, mention: &str) -> String {
  let clean = mention.trim();
  if clean.is_empty() {
    return existing.to_string();
  }
  if existing.is_empty() {
    format!("{clean} ")
  } else if existing.ends_with(char::is_whitespace) {
    format!("{existing}{clean} ")
  } else {
    format!("{existing} {clean} ")
  }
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
  pub local_terminals: Signal<Vec<LocalTerminalSession>>,
  pub active_local_terminal_id: Signal<Option<String>>,
  pub local_terminal_dims: Signal<(u16, u16)>,
  pub local_terminal_tick: Signal<u64>,
  pub local_terminal_running_count: Signal<usize>,
  pub local_terminal_error: Signal<Option<String>>,
  pub quick_terminal_open: Signal<bool>,
  pub quick_terminal_height_px: Signal<u16>,
  pub dragged_file: Signal<Option<InternalDraggedFile>>,
  pub form_factor: Signal<ClientFormFactor>,
  pub published_handoff_ids: Signal<Vec<String>>,
  pub active_bridge_node: Signal<Option<(String, String)>>,
}

impl AppState {
  /// Initialize signals inside the root `App` component using the build target's default
  /// [`ClientFormFactor`].
  pub fn init() -> Self {
    Self::init_with_form_factor(ClientFormFactor::current())
  }

  /// Initialize signals with an explicit [`ClientFormFactor`] (used by tests to exercise
  /// Desktop, Mobile, and Web layouts deterministically).
  pub fn init_with_form_factor(form_factor: ClientFormFactor) -> Self {
    let caps = ClientCapabilities::for_form_factor(form_factor);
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
    let initial_runtime_tab = caps.default_runtime_tab().to_string();
    let initial_files_scope = caps.default_files_scope().to_string();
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
      local_terminals: use_signal(Vec::new),
      active_local_terminal_id: use_signal(|| None),
      local_terminal_dims: use_signal(|| (DEFAULT_TERM_COLS, DEFAULT_TERM_ROWS)),
      local_terminal_tick: use_signal(|| 0u64),
      local_terminal_running_count: use_signal(|| 0usize),
      local_terminal_error: use_signal(|| None),
      quick_terminal_open: use_signal(|| false),
      quick_terminal_height_px: use_signal(|| 280u16),
      dragged_file: use_signal(|| None),
      form_factor: use_signal(|| form_factor),
      published_handoff_ids: use_signal(Vec::new),
      active_bridge_node: use_signal(|| None),
    }
  }

  /// Reactively resolve the active [`ClientCapabilities`] for UI rendering.
  pub fn capabilities(self) -> ClientCapabilities {
    ClientCapabilities::for_form_factor((self.form_factor)())
  }

  /// Non-reactively resolve [`ClientCapabilities`] inside event handlers and async tasks.
  pub fn peek_capabilities(self) -> ClientCapabilities {
    ClientCapabilities::for_form_factor(*self.form_factor.peek())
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
    self.quick_terminal_open.set(false);
    self.nav.set(NavSection::Runtime);
  }

  /// Toggle the collapsible bottom Quick Local Terminal drawer (`Ctrl+\``), auto-spawning
  /// a shell in the active local project directory when no local session is running yet.
  pub fn toggle_quick_terminal(mut self) {
    if !self.peek_capabilities().local_pty {
      return;
    }
    if *self.nav.peek() == NavSection::Runtime {
      self.preferred_runtime_tab.set("local".to_string());
      return;
    }
    let next = !*self.quick_terminal_open.peek();
    self.quick_terminal_open.set(next);
    if next
      && !cfg!(test)
      && self
        .local_terminals
        .peek()
        .iter()
        .all(|s| s.exited.is_some())
    {
      let cwd = self
        .active_local_project
        .peek()
        .clone()
        .unwrap_or_else(crate::local_pty::default_local_cwd);
      let _ = self.spawn_local_terminal(None, Some(cwd), true);
    }
  }

  /// Open the bottom Quick Local Terminal drawer at `cwd` (reusing a running session for
  /// that directory when available) without leaving the current page.
  pub fn open_quick_terminal_at(mut self, cwd: String) {
    let trimmed = cwd.trim();
    if trimmed.is_empty() {
      return;
    }
    if !self.peek_capabilities().local_pty || *self.nav.peek() == NavSection::Runtime {
      self.open_local_terminal_at(trimmed.to_string());
      return;
    }
    if !cfg!(test) {
      let _ = self.spawn_local_terminal(None, Some(trimmed.to_string()), true);
    }
    self.quick_terminal_open.set(true);
  }

  fn sync_local_terminal_running_count(mut self) {
    let count = self
      .local_terminals
      .peek()
      .iter()
      .filter(|s| s.exited.is_none())
      .count();
    if *self.local_terminal_running_count.peek() != count {
      self.local_terminal_running_count.set(count);
    }
  }

  fn bump_local_terminal_tick(mut self) {
    let next = self.local_terminal_tick.peek().wrapping_add(1);
    self.local_terminal_tick.set(next);
  }

  /// Spawn (or focus an existing running session for the same directory) a persistent
  /// root-scoped local PTY whose reader task survives navigation and tab switches.
  pub fn spawn_local_terminal(
    mut self,
    shell_path: Option<String>,
    target_cwd: Option<String>,
    reuse_running_same_cwd: bool,
  ) -> Result<String, String> {
    let cwd_clean = target_cwd
      .as_deref()
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .map(str::to_string);

    if reuse_running_same_cwd
      && let Some(ref want) = cwd_clean
      && let Some(existing_id) = self
        .local_terminals
        .peek()
        .iter()
        .find(|s| s.exited.is_none() && s.cwd == *want)
        .map(|s| s.id.clone())
    {
      self.active_local_terminal_id.set(Some(existing_id.clone()));
      self.local_terminal_error.set(None);
      self.bump_local_terminal_tick();
      return Ok(existing_id);
    }

    let (cols, rows) = *self.local_terminal_dims.peek();
    let (handle, mut rx) = match spawn_local_pty(LocalPtySpawnRequest {
      shell_path,
      cwd: cwd_clean,
      cols,
      rows,
    }) {
      Ok(pair) => pair,
      Err(err) => {
        self.local_terminal_error.set(Some(err.clone()));
        return Err(err);
      }
    };

    let id = format!("local-{}", &Uuid::new_v4().simple().to_string()[..10]);
    let title = handle.shell_name().to_string();
    let actual_cwd = handle.cwd().to_string();
    let screen = Rc::new(RefCell::new(VtScreen::new(cols, rows)));

    let sess = LocalTerminalSession {
      id: id.clone(),
      title,
      cwd: actual_cwd,
      cols,
      rows,
      exited: None,
      handle: handle.clone(),
      screen: Rc::clone(&screen),
    };
    self.local_terminals.write().push(sess);
    self.active_local_terminal_id.set(Some(id.clone()));
    self.local_terminal_error.set(None);
    self.sync_local_terminal_running_count();
    self.bump_local_terminal_tick();

    let reader_state = self;
    let reader_id = id.clone();
    let reader_screen = Rc::clone(&screen);
    dioxus::core::spawn_forever(async move {
      let mut st = reader_state;
      #[cfg(not(target_arch = "wasm32"))]
      let mut last_flush_at: Option<std::time::Instant> = None;

      let apply_chunk_and_sync = |st: &mut AppState, chunk: &str| -> bool {
        let still_present = st
          .local_terminals
          .peek()
          .iter()
          .any(|s| s.id == reader_id);
        if !still_present {
          return false;
        }
        let pal = st.terminal_appearance.peek().effective_palette();
        let (replies, osc_cwd) = if let Ok(mut scr) = reader_screen.try_borrow_mut() {
          scr.push_chunk_with_palette(chunk, &pal);
          (scr.take_replies(), scr.cwd().map(str::to_string))
        } else {
          (Vec::new(), None)
        };
        for reply in replies {
          let _ = handle.write_bytes(reply.as_bytes());
        }
        if let Some(next_cwd) = osc_cwd
          && std::path::Path::new(&next_cwd).is_dir()
        {
          let changed = st
            .local_terminals
            .peek()
            .iter()
            .find(|s| s.id == reader_id)
            .is_some_and(|s| s.cwd != next_cwd);
          if changed {
            let mut list = st.local_terminals.write();
            if let Some(s) = list.iter_mut().find(|s| s.id == reader_id) {
              s.cwd = next_cwd;
            }
          }
        }
        true
      };

      while let Some(evt) = rx.recv().await {
        match evt {
          LocalPtyEvent::Output(first_chunk) => {
            let mut batch = first_chunk;
            let mut exited_code: Option<Option<i32>> = None;

            // Drain any already-buffered chunks immediately without sleeping.
            while batch.len() < MAX_PTY_BATCH_BYTES {
              match rx.try_recv() {
                Ok(LocalPtyEvent::Output(more)) => batch.push_str(&more),
                Ok(LocalPtyEvent::Exited(code)) => {
                  exited_code = Some(code);
                  break;
                }
                Err(_) => break,
              }
            }

            if !apply_chunk_and_sync(&mut st, &batch) {
              break;
            }

            if let Some(code) = exited_code {
              {
                let mut list = st.local_terminals.write();
                if let Some(s) = list.iter_mut().find(|s| s.id == reader_id) {
                  s.exited = Some(code);
                }
              }
              st.sync_local_terminal_running_count();
              st.bump_local_terminal_tick();
              break;
            }

            // Leading-edge flush gives 0ms typing latency; bursts within 16ms coalesce into one frame.
            #[cfg(not(target_arch = "wasm32"))]
            let wait_ms = last_flush_at
              .map(|prev| {
                let elapsed = u64::try_from(prev.elapsed().as_millis()).unwrap_or(u64::MAX);
                coalesce_delay_ms(elapsed, PTY_FRAME_INTERVAL_MS)
              })
              .unwrap_or(0);
            #[cfg(target_arch = "wasm32")]
            let wait_ms = 0u64;

            if wait_ms > 0 {
              dsh_client_rs::transport::sleep(std::time::Duration::from_millis(wait_ms)).await;
              let mut trailing = String::new();
              let mut trailing_exit: Option<Option<i32>> = None;
              while trailing.len() < MAX_PTY_BATCH_BYTES {
                match rx.try_recv() {
                  Ok(LocalPtyEvent::Output(more)) => trailing.push_str(&more),
                  Ok(LocalPtyEvent::Exited(code)) => {
                    trailing_exit = Some(code);
                    break;
                  }
                  Err(_) => break,
                }
              }
              if !trailing.is_empty() && !apply_chunk_and_sync(&mut st, &trailing) {
                break;
              }
              if let Some(code) = trailing_exit {
                {
                  let mut list = st.local_terminals.write();
                  if let Some(s) = list.iter_mut().find(|s| s.id == reader_id) {
                    s.exited = Some(code);
                  }
                }
                st.sync_local_terminal_running_count();
                st.bump_local_terminal_tick();
                break;
              }
            }

            #[cfg(not(target_arch = "wasm32"))]
            {
              last_flush_at = Some(std::time::Instant::now());
            }
            st.bump_local_terminal_tick();
          }
          LocalPtyEvent::Exited(code) => {
            {
              let mut list = st.local_terminals.write();
              if let Some(s) = list.iter_mut().find(|s| s.id == reader_id) {
                s.exited = Some(code);
              }
            }
            st.sync_local_terminal_running_count();
            st.bump_local_terminal_tick();
            break;
          }
        }
      }
    });

    Ok(id)
  }

  /// Whether the currently active local PTY session has DEC `?2004` bracketed paste enabled.
  pub fn active_local_terminal_bracketed_paste(self) -> bool {
    let Some(cur_id) = self.active_local_terminal_id.peek().clone() else {
      return false;
    };
    self
      .local_terminals
      .peek()
      .iter()
      .find(|s| s.id == cur_id)
      .and_then(|s| s.screen.try_borrow().ok().map(|scr| scr.bracketed_paste()))
      .unwrap_or(false)
  }

  /// Send raw keystrokes or pasted bytes to the currently active running local PTY.
  pub fn send_local_terminal_bytes(mut self, data: &str) {
    let Some(cur_id) = self.active_local_terminal_id.peek().clone() else {
      return;
    };
    let handle_opt = self
      .local_terminals
      .peek()
      .iter()
      .find(|s| s.id == cur_id && s.exited.is_none())
      .map(|s| s.handle.clone());
    if let Some(handle) = handle_opt
      && let Err(err) = handle.write_bytes(data.as_bytes())
    {
      self.local_terminal_error.set(Some(err));
    }
  }

  /// Resize the active local PTY grid and notify the OS PTY (`TIOCSWINSZ`).
  pub fn resize_local_terminal(mut self, cols: u16, rows: u16) {
    if *self.local_terminal_dims.peek() != (cols, rows) {
      self.local_terminal_dims.set((cols, rows));
    }
    let Some(cur_id) = self.active_local_terminal_id.peek().clone() else {
      return;
    };
    let needs_resize = self
      .local_terminals
      .peek()
      .iter()
      .find(|s| s.id == cur_id)
      .is_some_and(|s| s.cols != cols || s.rows != rows);
    if !needs_resize {
      return;
    }
    let resize_err = {
      let mut list = self.local_terminals.write();
      if let Some(sess) = list.iter_mut().find(|s| s.id == cur_id) {
        sess.cols = cols;
        sess.rows = rows;
        if let Ok(mut scr) = sess.screen.try_borrow_mut() {
          scr.resize(cols, rows);
        }
        if sess.exited.is_none() {
          sess.handle.resize(cols, rows).err()
        } else {
          None
        }
      } else {
        None
      }
    };
    if let Some(err) = resize_err {
      self.local_terminal_error.set(Some(err));
    }
    self.bump_local_terminal_tick();
  }

  /// Clear screen and scrollback for one local PTY session.
  pub fn clear_local_terminal(self, id: &str) {
    let screen_opt = self
      .local_terminals
      .peek()
      .iter()
      .find(|s| s.id == id)
      .map(|s| Rc::clone(&s.screen));
    if let Some(screen) = screen_opt
      && let Ok(mut scr) = screen.try_borrow_mut()
    {
      scr.clear();
    }
    self.bump_local_terminal_tick();
  }

  /// Terminate and remove one local PTY session, keeping another active session focused.
  pub fn close_local_terminal(mut self, id: &str) {
    let current_active = self.active_local_terminal_id.peek().clone();
    let next_active = {
      let mut list = self.local_terminals.write();
      if let Some(pos) = list.iter().position(|s| s.id == id) {
        let removed = list.remove(pos);
        removed.handle.close();
      }
      let remaining: Vec<String> = list.iter().map(|s| s.id.clone()).collect();
      pick_next_active_session_id(&remaining, current_active.as_deref(), id)
    };
    self.active_local_terminal_id.set(next_active);
    self.sync_local_terminal_running_count();
    self.bump_local_terminal_tick();
  }

  /// Cleanly close all local PTY process groups (e.g. on desktop app quit).
  pub fn close_all_local_terminals(mut self) {
    let drained: Vec<LocalTerminalSession> = {
      let mut list = self.local_terminals.write();
      std::mem::take(&mut *list)
    };
    for sess in drained {
      sess.handle.close();
    }
    self.active_local_terminal_id.set(None);
    self.sync_local_terminal_running_count();
    self.bump_local_terminal_tick();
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
        h.workbench_pct = Some(w.clamp(22, 64));
      }
    }
    let _ = self.persist_hosts();
  }

  /// Persist right workbench inner side-by-side split percentage (`25..=75`).
  pub fn save_workbench_inner_split(mut self, left_pct: u8) {
    self.hosts.write().workbench_inner_split_pct = Some(left_pct.clamp(25, 75));
    let _ = self.persist_hosts();
  }

  pub fn notify(mut self, kind: BannerKind, text: impl Into<String>) {
    self.banner.set(Some(BannerMessage {
      kind,
      text: text.into(),
      action: None,
    }));
  }

  /// Explicitly switch active session and clear stale informational banners from the previous session.
  pub fn select_session(mut self, session_id: String) {
    let changed = self.snapshot.peek().active_session_id.as_deref() != Some(session_id.as_str());
    self.snapshot.write().select_session(session_id);
    if changed
      && self
        .banner
        .peek()
        .as_ref()
        .is_some_and(|b| b.kind == BannerKind::Info)
    {
      self.banner.set(None);
    }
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
  state.active_bridge_node.set(None);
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
  state.active_bridge_node.set(None);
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

  // Step 4: Spawn live multiplexed streams (`$events`, `workspace/follow`, `mcpManager/watch`,
  // and optional `sessionAutoResume/watch` when the server enables experimental auto-resume).
  spawn_events_supervisor(state, client.clone(), my_seq);
  spawn_workspaces_supervisor(state, client.clone(), my_seq);
  spawn_mcp_supervisor(state, client.clone(), my_seq);
  spawn_auto_resume_supervisor(state, client, my_seq);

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

/// Connect through the active cloud relay host to an online bridged Desktop node (`node_id`),
/// reusing every existing RPC, file/Git browser, approval flow, and `/api/remote.mux` stream.
pub async fn connect_bridge_node(
  mut state: AppState,
  node_id: String,
  node_name: String,
) -> bool {
  let locale = *state.locale.peek();
  let relay_host = {
    let store = state.hosts.peek();
    store
      .active_host()
      .filter(|h| !is_loopback_url(&h.base_url))
      .or_else(|| store.hosts.iter().find(|h| !is_loopback_url(&h.base_url) && h.has_token()))
      .or_else(|| store.active_host())
      .cloned()
  };
  let Some(relay) = relay_host else {
    state.notify(
      BannerKind::Error,
      locale.pick("未找到可用的云端中继服务器配置", "No cloud relay host profile available"),
    );
    return false;
  };

  let token = {
    let trimmed = relay.bearer_token.trim();
    if trimmed.is_empty() {
      None
    } else {
      Some(trimmed.to_string())
    }
  };
  let cfg = match ConnectionConfig::for_bridge_node(&relay.base_url, &node_id, token) {
    Ok(c) => c,
    Err(err) => {
      state.notify(BannerKind::Error, format!("{err}"));
      return false;
    }
  };
  let client = match DshClient::new_with_options(cfg, relay.bypass_proxy) {
    Ok(c) => c,
    Err(err) => {
      state.notify(BannerKind::Error, format!("{err}"));
      return false;
    }
  };

  let prev_nodes = state.snapshot.peek().bridge_nodes.clone();
  let my_seq = state.connection_seq.peek().wrapping_add(1);
  state.connection_seq.set(my_seq);
  if let Some(old_client) = state.client.write().take() {
    old_client.close();
  }

  state.connecting.set(true);
  state.last_error.set(None);
  state.active_bridge_node.set(Some((node_id.clone(), node_name.clone())));
  state.connection_state.set(ConnectionState::Connecting);
  state.snapshot.set(ServerSnapshot {
    bridge_nodes: prev_nodes,
    ..Default::default()
  });
  state.client.set(Some(client.clone()));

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

  match client.healthz().await {
    Ok(health) => {
      if *state.connection_seq.peek() != my_seq {
        return false;
      }
      state.snapshot.write().health = Some(health);
    }
    Err(err) => {
      if *state.connection_seq.peek() != my_seq {
        return false;
      }
      let msg = if locale == Locale::EnUs {
        format!("Desktop node \"{node_name}\" is unreachable via bridge: {err}")
      } else {
        format!("无法通过桥接访问桌面节点「{node_name}」：{err}")
      };
      state.connecting.set(false);
      state.connection_state.set(ConnectionState::Failed {
        error: msg.clone(),
      });
      state.last_error.set(Some(msg.clone()));
      state.notify(BannerKind::Error, msg);
      return false;
    }
  }

  if let Err(err) = client.connect().await {
    if *state.connection_seq.peek() != my_seq {
      return false;
    }
    let msg = if locale == Locale::EnUs {
      format!("Bridge WebSocket /api/bridge/mux handshake failed for \"{node_name}\": {err}")
    } else {
      format!("桥接节点「{node_name}」实时通道连接失败：{err}")
    };
    state.connecting.set(false);
    state.connection_state.set(ConnectionState::Failed {
      error: msg.clone(),
    });
    state.last_error.set(Some(msg.clone()));
    state.notify(BannerKind::Error, msg);
    return false;
  }

  if *state.connection_seq.peek() != my_seq {
    return false;
  }

  refresh_snapshot(state, my_seq).await;
  if *state.connection_seq.peek() != my_seq {
    return false;
  }

  spawn_events_supervisor(state, client.clone(), my_seq);
  spawn_workspaces_supervisor(state, client.clone(), my_seq);
  spawn_mcp_supervisor(state, client.clone(), my_seq);
  spawn_auto_resume_supervisor(state, client, my_seq);

  state.connecting.set(false);
  state.nav.set(NavSection::Chat);
  state.notify(
    BannerKind::Success,
    if locale == Locale::EnUs {
      format!("Connected to bridged Desktop node \"{node_name}\" ({node_id})")
    } else {
      format!("已远程接管桌面节点「{node_name}」({node_id})")
    },
  );
  true
}

/// Exit remote Desktop bridge control and reconnect directly to the active cloud host.
pub async fn disconnect_bridge_node(mut state: AppState) {
  state.active_bridge_node.set(None);
  let active_id = state
    .hosts
    .peek()
    .active_host()
    .map(|h| h.id.clone());
  if let Some(id) = active_id {
    connect_host(state, id).await;
  } else {
    disconnect_host(state);
  }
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
        snap.select_session(new_sid);
      } else {
        state.snapshot.write().select_session(new_sid);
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
    if snap.active_session_id.is_none() {
      snap.active_session_id = snap.first_unarchived_session_id();
      snap.active_session_explicit = false;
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

  // Probe optional CoT reasoning translation Host Remote silently (stays None when disabled).
  if let Ok(cot_limits) = client.cot_translation_limits().await
    && *state.connection_seq.peek() == expected_seq
  {
    state.snapshot.write().cot_translation = Some(cot_limits);
  }

  refresh_active_handoffs(state, expected_seq).await;
}

/// Silently refresh active short-TTL session handoff banners (`GET /api/handoff/active`) and
/// online bridged Desktop nodes (`GET /api/bridge/nodes`) when connected directly to a relay server.
pub async fn refresh_active_handoffs(mut state: AppState, expected_seq: u64) {
  let Some(client) = state.client.peek().clone() else {
    return;
  };
  if state.active_bridge_node.peek().is_some() {
    return;
  }
  if let Ok(handoffs) = client.list_active_handoffs().await
    && *state.connection_seq.peek() == expected_seq
  {
    state.snapshot.write().active_handoffs = handoffs;
  }
  if let Ok(nodes) = client.list_bridge_nodes().await
    && *state.connection_seq.peek() == expected_seq
  {
    state.snapshot.write().bridge_nodes = nodes;
  }
}

/// Record one handoff ID published by this client instance so it does not show a self-takeover banner.
pub fn mark_published_handoff(mut state: AppState, handoff_id: String) {
  let mut ids = state.published_handoff_ids.write();
  if !ids.iter().any(|existing| existing == &handoff_id) {
    ids.push(handoff_id);
    if ids.len() > 32 {
      let overflow = ids.len() - 32;
      ids.drain(0..overflow);
    }
  }
}

/// Take over an incoming session handoff: if it targets a bridged Desktop node, connect through
/// `/api/bridge/*` first, then focus its session, navigate to Chat, and dismiss it on the relay.
pub async fn take_over_handoff(mut state: AppState, handoff: SessionHandoffRecord) {
  let target_sid = handoff.session_id.clone();
  let handoff_id = handoff.id.clone();
  let target_node_id = handoff.node_id.clone();
  let target_node_name = handoff
    .node_name
    .clone()
    .or_else(|| target_node_id.clone());

  // Dismiss on the cloud relay before switching clients.
  state
    .snapshot
    .write()
    .active_handoffs
    .retain(|h| h.id != handoff_id);
  if let Some(client) = state.client.peek().clone() {
    let _ = client.dismiss_handoff(&handoff_id).await;
  }

  let is_already_on_local = state
    .hosts
    .peek()
    .active_host()
    .is_some_and(|h| is_loopback_url(&h.base_url));
  if let Some(nid) = target_node_id
    && !is_already_on_local
    && state
      .active_bridge_node
      .peek()
      .as_ref()
      .map(|(cur, _)| cur.as_str())
      != Some(nid.as_str())
  {
    let nname = target_node_name.unwrap_or_else(|| nid.clone());
    if !connect_bridge_node(state, nid, nname).await {
      return;
    }
  }

  state.snapshot.write().active_session_id = Some(target_sid.clone());
  state.nav.set(NavSection::Chat);
  if let Some(client) = state.client.peek().clone()
    && let Ok(list) = client.list_sessions(SessionListRequest::default()).await
  {
    let mut snap = state.snapshot.write();
    snap.sessions = list.items;
    snap.active_session_id = Some(target_sid);
  }
}

/// Dismiss one active handoff without taking over.
pub async fn dismiss_active_handoff(mut state: AppState, handoff_id: String) {
  state
    .snapshot
    .write()
    .active_handoffs
    .retain(|h| h.id != handoff_id);
  if let Some(client) = state.client.peek().clone() {
    let _ = client.dismiss_handoff(&handoff_id).await;
  }
}

/// Redeem a `dsh://pair?...` deep link (60s single-use code, zero permanent token in URL),
/// save the minted revocable device token into `HostsStore`, connect immediately, and open any
/// linked handed-off session.
pub async fn apply_pairing_deep_link(mut state: AppState, raw_link: &str) -> Result<String, String> {
  let locale = *state.locale.peek();
  let parsed = parse_pairing_deep_link(raw_link).ok_or_else(|| {
    locale
      .pick(
        "配对链接格式无效（需要 dsh://pair?server=...&code=...，且禁止包含永久 Token）。",
        "Invalid pairing link (expected dsh://pair?server=...&code=... without permanent tokens).",
      )
      .to_string()
  })?;

  let device_label = match state.peek_capabilities().form_factor {
    ClientFormFactor::Mobile => "DSH Mobile",
    ClientFormFactor::Web => "DSH Web",
    ClientFormFactor::Desktop => "DSH Desktop",
  };
  let bypass_proxy = is_loopback_url(&parsed.server_url);
  let redeemed = redeem_pair_code(&parsed.server_url, &parsed.code, Some(device_label), bypass_proxy)
    .await
    .map_err(|err| {
      format!(
        "{}{err}",
        locale.pick("配对码无效或已过期：", "Pairing code is invalid or expired: ")
      )
    })?;

  let host_name = parsed
    .server_url
    .split_once("://")
    .map(|(_, rest)| rest)
    .unwrap_or(parsed.server_url.as_str())
    .split('/')
    .next()
    .and_then(|authority| authority.split(':').next())
    .filter(|h| !h.is_empty())
    .unwrap_or("DSH Server")
    .to_string();

  let canonical = parsed.server_url.trim_end_matches('/').to_string();
  let host_id = {
    let mut store = state.hosts.write();
    if let Some(existing) = store
      .hosts
      .iter_mut()
      .find(|h| h.base_url.trim_end_matches('/').eq_ignore_ascii_case(&canonical))
    {
      existing.bearer_token = redeemed.bearer_token.clone();
      existing.auto_connect = true;
      let id = existing.id.clone();
      store.set_active(&id);
      let _ = save_hosts_store(&store);
      id
    } else {
      let mut profile = HostProfile::new(host_name.clone(), canonical.clone(), redeemed.bearer_token.clone());
      profile.notes = format!("Paired ({})", redeemed.token_id);
      let id = profile.id.clone();
      store.upsert(profile);
      store.set_active(&id);
      let _ = save_hosts_store(&store);
      id
    }
  };

  connect_host(state, host_id).await;

  if let Some(handoff) = redeemed.handoff {
    let title = handoff.title.clone();
    take_over_handoff(state, handoff).await;
    Ok(if locale == Locale::EnUs {
      format!("Paired with {host_name} and opened session \"{title}\"")
    } else {
      format!("已配对连接 {host_name} 并接管会话「{title}」")
    })
  } else {
    state.nav.set(NavSection::Chat);
    Ok(if locale == Locale::EnUs {
      format!("Paired and connected to {host_name} ({})", redeemed.token_id)
    } else {
      format!("已配对并连接到 {host_name}（{}）", redeemed.token_id)
    })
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

fn spawn_auto_resume_supervisor(mut state: AppState, client: DshClient, my_seq: u64) {
  spawn(async move {
    let mut rx = client.subscribe_connection_state();
    let mut seen_supported = false;
    loop {
      if *state.connection_seq.peek() != my_seq {
        break;
      }
      match client.watch_session_auto_resume().await {
        Ok(mut stream) => {
          while let Some(item) = stream.next_item().await {
            if *state.connection_seq.peek() != my_seq {
              return;
            }
            match item {
              Ok(view) => {
                seen_supported = true;
                state.snapshot.write().auto_resume = Some(view);
              }
              Err(err) => {
                if !seen_supported && !err.is_carrier_lost() {
                  // Server does not mount `session-auto-resume`; exit silently without spinning.
                  return;
                }
                break;
              }
            }
          }
        }
        Err(err) if !seen_supported && !err.is_carrier_lost() => {
          return;
        }
        Err(_) => {}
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

  #[test]
  fn picks_next_active_local_terminal_session_deterministically() {
    let remaining = vec!["t1".to_string(), "t3".to_string()];
    // Removing a non-active tab keeps the currently active tab focused.
    assert_eq!(
      pick_next_active_session_id(&remaining, Some("t3"), "t2"),
      Some("t3".to_string())
    );
    // Removing the active tab falls back to the first remaining tab.
    assert_eq!(
      pick_next_active_session_id(&remaining, Some("t2"), "t2"),
      Some("t1".to_string())
    );
    // Removing the last tab yields None.
    assert_eq!(pick_next_active_session_id(&[], Some("t1"), "t1"), None);

    // Frame coalescing helper: leading edge has 0ms latency, bursts wait remaining interval.
    assert_eq!(coalesce_delay_ms(20, PTY_FRAME_INTERVAL_MS), 0);
    assert_eq!(coalesce_delay_ms(16, PTY_FRAME_INTERVAL_MS), 0);
    assert_eq!(coalesce_delay_ms(5, PTY_FRAME_INTERVAL_MS), 11);
    assert_eq!(coalesce_delay_ms(0, PTY_FRAME_INTERVAL_MS), 16);
  }

  fn sample_session_summary(id: &str) -> SessionSummary {
    SessionSummary {
      agent_available: true,
      format_status: None,
      session_id: id.to_string(),
      updated_at: 100,
      running: false,
      blank: false,
      parent_session_id: None,
      origin: None,
      cwd: Some("/workspaces".to_string()),
      projections: None,
    }
  }

  #[test]
  fn skips_and_reconciles_archived_sessions_unless_explicitly_selected() {
    let mut snap = ServerSnapshot {
      sessions: vec![
        sample_session_summary("s-arch-1"),
        sample_session_summary("s-live-1"),
        sample_session_summary("s-live-2"),
      ],
      ..ServerSnapshot::default()
    };

    // Simulate list_sessions completing before workspace/follow baseline: auto-select lands on s-arch-1.
    snap.active_session_id = snap.first_unarchived_session_id();
    snap.active_session_explicit = false;
    assert_eq!(snap.active_session_id.as_deref(), Some("s-arch-1"));

    // Baseline arrives marking s-arch-1 archived -> auto-selected active session switches to s-live-1.
    snap.apply_workspace_frame(WorkspaceFollowFrame::Baseline {
      value: WorkspaceBaseline {
        items: vec![],
        archived_session_ids: vec!["s-arch-1".into()],
        pinned_session_ids: vec![],
      },
    });
    assert_eq!(snap.active_session_id.as_deref(), Some("s-live-1"));

    // Deliberately opening an archived session is preserved across subsequent Baseline/Replace frames.
    snap.select_session("s-arch-1".into());
    snap.apply_workspace_frame(WorkspaceFollowFrame::Replace {
      value: WorkspaceBaseline {
        items: vec![],
        archived_session_ids: vec!["s-arch-1".into()],
        pinned_session_ids: vec![],
      },
    });
    assert_eq!(snap.active_session_id.as_deref(), Some("s-arch-1"));

    // Archiving a currently active unarchived session automatically moves focus to the next unarchived session.
    snap.select_session("s-live-1".into());
    snap.apply_workspace_frame(WorkspaceFollowFrame::Archived {
      archived_session_ids: vec!["s-arch-1".into(), "s-live-1".into()],
    });
    assert_eq!(snap.active_session_id.as_deref(), Some("s-live-2"));
    assert!(!snap.active_session_explicit);

    // Removing the last active unarchived session yields None instead of jumping back to archived history.
    snap.apply_remote_event(RemoteEventDownlinkFrame::Emit {
      event: "api-session/removed".into(),
      args: vec![json!("s-live-2")],
    });
    assert_eq!(snap.active_session_id, None);
  }
}
