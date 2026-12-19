//! Cross-platform (Native + WASM) Rust client SDK for DeepSeek Harness (DSH) Typert API Server.

pub mod config;
pub mod error;
pub mod http;
pub mod mux;
pub mod protocol;
pub mod transport;
pub mod types;

use std::sync::Arc;

use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use tokio::sync::watch;

pub use config::{ConnectionConfig, ReconnectPolicy};
pub use error::{DshError, Result};
pub use http::HttpRpcClient;
pub use mux::{ConnectionState, LogicalStream, MuxClient, UplinkSender};
pub use protocol::{
  BinaryAttachment, BinaryRpcResponse, REMOTE_EVENT_RESULT_ENDPOINT, REMOTE_EVENT_STREAM_ENDPOINT,
  RemoteEventDownlinkFrame, RemoteEventHostInfo, RemoteEventOutcome, RemoteEventRejection,
  RemoteEventResultArgs,
};
pub use types::*;

/// High-level DSH API Server client combining HTTP unary RPC, binary uploads,
/// and multiplexed `/api/remote.mux` WebSocket streams.
#[derive(Clone)]
pub struct DshClient {
  config: Arc<ConnectionConfig>,
  http: HttpRpcClient,
  mux: MuxClient,
}

impl DshClient {
  /// Create a client with a default `reqwest::Client`.
  pub fn new(config: ConnectionConfig) -> Result<Self> {
    Self::new_with_options(config, false)
  }

  /// Create a client with optional system-proxy bypass (on native targets, useful
  /// when connecting to local SSH tunnels such as `http://127.0.0.1:23080`).
  pub fn new_with_options(config: ConnectionConfig, bypass_proxy: bool) -> Result<Self> {
    let effective_bypass = bypass_proxy || config.bypass_proxy();
    let config = config.with_bypass_proxy(effective_bypass);

    #[cfg(not(target_arch = "wasm32"))]
    let builder = {
      let mut builder = reqwest::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(15))
        .no_proxy();
      if !effective_bypass
        && let Some(proxy_url) = crate::transport::resolve_http_proxy(config.base_url())
      {
        let proxy = reqwest::Proxy::all(proxy_url.as_str())
          .map_err(|err| DshError::InvalidConfig(format!("invalid HTTP proxy {proxy_url}: {err}")))?;
        builder = builder.proxy(proxy);
      }
      builder
    };
    #[cfg(target_arch = "wasm32")]
    let builder = {
      let _ = effective_bypass;
      reqwest::Client::builder()
    };
    let http_client = builder
      .build()
      .map_err(|err| DshError::InvalidConfig(format!("failed to build HTTP client: {err}")))?;
    Ok(Self::with_http_client(config, http_client))
  }

  /// Create a client with an injected `reqwest::Client` (for `.no_proxy()` local tests,
  /// shared connection pools, custom timeouts, or pinned TLS roots).
  pub fn with_http_client(config: ConnectionConfig, http_client: reqwest::Client) -> Self {
    let config = Arc::new(config);
    let http = HttpRpcClient::new(Arc::clone(&config), http_client);
    let mux = MuxClient::new(Arc::clone(&config));
    Self { config, http, mux }
  }

  pub fn config(&self) -> &ConnectionConfig {
    &self.config
  }

  pub fn http(&self) -> &HttpRpcClient {
    &self.http
  }

  pub fn mux(&self) -> &MuxClient {
    &self.mux
  }

  // -------------------------------------------------------------------------
  // Health & Mux Lifecycle
  // -------------------------------------------------------------------------

  /// Call anonymous `GET /healthz`.
  pub async fn healthz(&self) -> Result<HealthStatus> {
    self.http.healthz().await
  }

  /// Check whether Bearer or same-origin browser session cookie is authenticated (`GET /auth/status`).
  pub async fn auth_status(&self) -> Result<bool> {
    self.http.auth_status().await
  }

  /// Exchange the configured Bearer Token for a same-origin `HttpOnly` cookie (`POST /auth/session`).
  pub async fn establish_web_session(&self) -> Result<()> {
    self.http.establish_web_session().await
  }

  /// Clear the same-origin browser session cookie (`POST /auth/logout`).
  pub async fn logout_web_session(&self) -> Result<()> {
    self.http.logout_web_session().await
  }

  /// Connect `/api/remote.mux` and return the active generation number.
  pub async fn connect(&self) -> Result<u64> {
    self.mux.connect().await
  }

  /// Current `/api/remote.mux` connection state.
  pub fn connection_state(&self) -> ConnectionState {
    self.mux.state()
  }

  /// Watch `/api/remote.mux` connection state transitions.
  pub fn subscribe_connection_state(&self) -> watch::Receiver<ConnectionState> {
    self.mux.subscribe_state()
  }

  /// Drop the active socket or retry timer and reconnect immediately.
  pub fn reconnect_now(&self) {
    self.mux.reconnect_now();
  }

  /// Probe `/healthz` on foreground resume (mobile/PWA/desktop wake) and trigger
  /// an immediate `/api/remote.mux` reconnect without waiting out exponential backoff.
  ///
  /// Returns `Ok(true)` if an immediate reconnect was triggered, `Ok(false)` if already healthy
  /// or intentionally disconnected/closed.
  pub async fn resume_foreground(&self, probe_when_connected: bool) -> Result<bool> {
    match self.connection_state() {
      ConnectionState::Disconnected | ConnectionState::Closed => Ok(false),
      ConnectionState::Connected { .. } => {
        if !probe_when_connected {
          return Ok(false);
        }
        match self.healthz().await {
          Ok(status) if status.ok => Ok(false),
          Ok(_) | Err(_) => {
            self.mux.reconnect_now();
            Ok(true)
          }
        }
      }
      ConnectionState::Connecting
      | ConnectionState::Reconnecting { .. }
      | ConnectionState::Failed { .. } => {
        let health = self.healthz().await?;
        if health.ok {
          self.mux.reconnect_now();
          Ok(true)
        } else {
          Ok(false)
        }
      }
    }
  }

  /// Permanently close the mux client and stop automatic reconnection.
  pub fn close(&self) {
    self.mux.close();
  }

  // -------------------------------------------------------------------------
  // Generic Escape Hatches
  // -------------------------------------------------------------------------

  /// Invoke any unary `<namespace>/<method>` with raw JSON `args`.
  pub async fn call_raw<T: DeserializeOwned>(&self, endpoint: &str, args: Value) -> Result<T> {
    self.http.call(endpoint, args).await
  }

  /// Open any multiplexed stream `<namespace>/<method>` with raw JSON `args`.
  pub async fn open_raw_stream<T: DeserializeOwned>(
    &self,
    endpoint: &str,
    args: Value,
  ) -> Result<(LogicalStream<T>, UplinkSender)> {
    self.mux.open_stream(endpoint, args).await
  }

  // -------------------------------------------------------------------------
  // Forwarded Cordis Events (`$events` + `$events/result`)
  // -------------------------------------------------------------------------

  /// Open the Gateway-internal `$events` stream (`ready`, `emit`, `waterfall`, `cancel`).
  pub async fn open_events(&self) -> Result<LogicalStream<RemoteEventDownlinkFrame>> {
    let (stream, _uplink) = self
      .mux
      .open_stream(REMOTE_EVENT_STREAM_ENDPOINT, json!({}))
      .await?;
    Ok(stream)
  }

  /// Submit a settlement outcome to `POST /api/$events/result`.
  pub async fn reply_remote_event(
    &self,
    client_id: impl Into<String>,
    event_id: impl Into<String>,
    outcome: RemoteEventOutcome,
  ) -> Result<()> {
    let args = serde_json::to_value(RemoteEventResultArgs {
      client_id: client_id.into(),
      event_id: event_id.into(),
      outcome,
    })?;
    self.http.call_void(REMOTE_EVENT_RESULT_ENDPOINT, args).await
  }

  /// Answer a pending `approval/request` waterfall.
  pub async fn answer_approval(
    &self,
    client_id: impl Into<String>,
    event_id: impl Into<String>,
    outcome: ApprovalOutcome,
  ) -> Result<()> {
    let value = serde_json::to_value(outcome)?;
    self
      .reply_remote_event(
        client_id,
        event_id,
        RemoteEventOutcome::Result { value: Some(value) },
      )
      .await
  }

  /// Answer a pending `user-questions/request` waterfall.
  pub async fn answer_user_questions(
    &self,
    client_id: impl Into<String>,
    event_id: impl Into<String>,
    answer: &AskUserQuestionAnswer,
  ) -> Result<()> {
    let value = serde_json::to_value(answer)?;
    self
      .reply_remote_event(
        client_id,
        event_id,
        RemoteEventOutcome::Result { value: Some(value) },
      )
      .await
  }

  /// Delegate a forwarded waterfall (`outcome: { kind: "next" }`).
  pub async fn delegate_remote_event(
    &self,
    client_id: impl Into<String>,
    event_id: impl Into<String>,
  ) -> Result<()> {
    self
      .reply_remote_event(client_id, event_id, RemoteEventOutcome::Next)
      .await
  }

  // -------------------------------------------------------------------------
  // Session Namespace (`session/*`)
  // -------------------------------------------------------------------------

  /// List visible sessions (`session/list`, note exact `_request` wire key).
  pub async fn list_sessions(&self, request: SessionListRequest) -> Result<SessionListValue> {
    self
      .http
      .call("session/list", json!({ "_request": request }))
      .await
  }

  /// Search session message contents (`session/search`).
  pub async fn search_sessions(&self, query: impl Into<String>) -> Result<SessionSearchValue> {
    let request = SessionSearchRequest {
      query: query.into(),
    };
    self
      .http
      .call("session/search", json!({ "request": request }))
      .await
  }

  /// Create or reuse a blank session (`session/create`).
  pub async fn create_session(&self, request: SessionCreateRequest) -> Result<SessionCreateValue> {
    self
      .http
      .call("session/create", json!({ "request": request }))
      .await
  }

  /// Select a model for a session (`session/selectModel`).
  pub async fn select_model(
    &self,
    request: SessionSelectModelRequest,
  ) -> Result<SessionSelectModelValue> {
    self
      .http
      .call("session/selectModel", json!({ "request": request }))
      .await
  }

  /// Rename a session (`session/rename`).
  pub async fn rename_session(
    &self,
    session_id: impl Into<String>,
    title: impl Into<String>,
  ) -> Result<SessionRenameValue> {
    self
      .http
      .call(
        "session/rename",
        json!({ "request": { "sessionId": session_id.into(), "title": title.into() } }),
      )
      .await
  }

  /// Retract a sent user message and continue from before its turn in a new session (`rewind/rewind`).
  pub async fn rewind_session(&self, request: RewindRequest) -> Result<RewindResponse> {
    self
      .http
      .call("rewind/rewind", json!({ "request": request }))
      .await
  }

  /// Fork a side conversation from the source session's latest event (`sidechat/fork`).
  pub async fn fork_sidechat(&self, request: SidechatForkRequest) -> Result<SidechatForkValue> {
    self
      .http
      .call("sidechat/fork", json!({ "request": request }))
      .await
  }

  /// Archive a side conversation if no post-fork usage occurred (`sidechat/archiveUnused`).
  pub async fn archive_unused_sidechat(
    &self,
    session_id: impl Into<String>,
  ) -> Result<SidechatArchiveUnusedValue> {
    self
      .http
      .call(
        "sidechat/archiveUnused",
        json!({ "request": { "sessionId": session_id.into() } }),
      )
      .await
  }

  /// Fork a session (`session/fork`).
  pub async fn fork_session(&self, request: SessionForkRequest) -> Result<SessionForkValue> {
    self
      .http
      .call("session/fork", json!({ "request": request }))
      .await
  }

  /// Submit a prompt (`queue` or `steer`) to a session (`session/prompt`).
  pub async fn prompt_session(&self, request: SessionPromptRequest) -> Result<AcceptedValue> {
    self
      .http
      .call("session/prompt", json!({ "request": request }))
      .await
  }

  /// Mutate a queued prompt (`session/updateQueue`).
  pub async fn update_session_queue(
    &self,
    session_id: impl Into<String>,
    item_id: impl Into<String>,
    action: QueueAction,
  ) -> Result<AcceptedValue> {
    self
      .http
      .call(
        "session/updateQueue",
        json!({
          "request": {
            "sessionId": session_id.into(),
            "itemId": item_id.into(),
            "action": action,
          }
        }),
      )
      .await
  }

  /// Cancel an active turn (`session/cancel`).
  pub async fn cancel_session(&self, session_id: impl Into<String>) -> Result<AcceptedValue> {
    self
      .http
      .call("session/cancel", json!({ "request": { "sessionId": session_id.into() } }))
      .await
  }

  /// Read one backwards history page (`session/events`).
  pub async fn session_events(&self, request: SessionPageRequest) -> Result<SessionEventsPage> {
    self
      .http
      .call("session/events", json!({ "request": request }))
      .await
  }

  /// Read passive session state (`session/state`).
  pub async fn session_state(&self, session_id: impl Into<String>) -> Result<SessionState> {
    self
      .http
      .call("session/state", json!({ "request": { "sessionId": session_id.into() } }))
      .await
  }

  /// Block until a session reaches idle, input-required, or timeout (`session/wait`).
  pub async fn wait_session(&self, request: SessionWaitRequest) -> Result<SessionWaitValue> {
    self
      .http
      .call("session/wait", json!({ "request": request }))
      .await
  }

  /// Read passive session projections (`session/projections`).
  pub async fn session_projections(&self, session_id: impl Into<String>) -> Result<Value> {
    self
      .http
      .call(
        "session/projections",
        json!({ "request": { "sessionId": session_id.into() } }),
      )
      .await
  }

  /// Follow a session live with initial snapshot, events, and optional streaming chunks (`session/follow`).
  pub async fn follow_session(
    &self,
    request: SessionFollowRequest,
  ) -> Result<LogicalStream<SessionFollowFrame>> {
    let (stream, _uplink) = self
      .mux
      .open_stream("session/follow", json!({ "request": request }))
      .await?;
    Ok(stream)
  }

  /// Subscribe to host-wide session projection updates (`session/control`).
  pub async fn control_sessions(&self) -> Result<LogicalStream<SessionControlFrame>> {
    let (stream, _uplink) = self.mux.open_stream("session/control", json!({})).await?;
    Ok(stream)
  }

  /// Subscribe to passive session events (`session/observeEvent`).
  pub async fn observe_session_events(
    &self,
    address: SessionAddress,
  ) -> Result<LogicalStream<SessionEventFrame>> {
    let (stream, _uplink) = self
      .mux
      .open_stream("session/observeEvent", json!({ "request": { "address": address } }))
      .await?;
    Ok(stream)
  }

  /// Subscribe to session state transitions (`session/observeState`).
  pub async fn observe_session_state(
    &self,
    session_id: impl Into<String>,
  ) -> Result<LogicalStream<SessionState>> {
    let (stream, _uplink) = self
      .mux
      .open_stream(
        "session/observeState",
        json!({ "request": { "sessionId": session_id.into() } }),
      )
      .await?;
    Ok(stream)
  }

  // -------------------------------------------------------------------------
  // Skills & Binary File Uploads
  // -------------------------------------------------------------------------

  /// List human-invocable skills for a session (`skills/list`).
  pub async fn list_skills(&self, session_id: impl Into<String>) -> Result<SkillListValue> {
    self
      .http
      .call("skills/list", json!({ "request": { "sessionId": session_id.into() } }))
      .await
  }

  /// Upload raw file bytes (`POST /api/session/uploadFileBinary`).
  pub async fn upload_file(
    &self,
    session_id: &str,
    bytes: Vec<u8>,
    name: Option<&str>,
  ) -> Result<UploadReceipt> {
    self.http.upload_file_binary(session_id, bytes, name, None).await
  }

  /// Upload image bytes (`POST /api/session/uploadFileBinary?mediaType=...`).
  pub async fn upload_image(
    &self,
    session_id: &str,
    bytes: Vec<u8>,
    media_type: &str,
    name: Option<&str>,
  ) -> Result<UploadReceipt> {
    self
      .http
      .upload_file_binary(session_id, bytes, name, Some(media_type))
      .await
  }

  // -------------------------------------------------------------------------
  // Workspace & DirectoryPicker (`workspace/*`, `directoryPicker/*`)
  // -------------------------------------------------------------------------

  /// Stream live workspace baseline and increments (`workspace/follow`).
  pub async fn follow_workspaces(&self) -> Result<LogicalStream<WorkspaceFollowFrame>> {
    let (stream, _uplink) = self.mux.open_stream("workspace/follow", json!({})).await?;
    Ok(stream)
  }

  /// Register or resolve a workspace directory (`workspace/create`).
  pub async fn create_workspace(&self, path: impl Into<String>) -> Result<WorkspaceCreateValue> {
    self
      .http
      .call("workspace/create", json!({ "request": { "path": path.into() } }))
      .await
  }

  /// Rename a workspace (`workspace/rename`).
  pub async fn rename_workspace(
    &self,
    workspace_id: impl Into<String>,
    title: impl Into<String>,
  ) -> Result<WorkspaceValue> {
    self
      .http
      .call(
        "workspace/rename",
        json!({ "request": { "workspaceId": workspace_id.into(), "title": title.into() } }),
      )
      .await
  }

  /// Delete a workspace registration (`workspace/delete`).
  pub async fn delete_workspace(&self, workspace_id: impl Into<String>) -> Result<WorkspaceDeleteValue> {
    self
      .http
      .call(
        "workspace/delete",
        json!({ "request": { "workspaceId": workspace_id.into() } }),
      )
      .await
  }

  /// Archive a session (`workspace/archiveSession`).
  pub async fn archive_session(
    &self,
    session_id: impl Into<String>,
    stop_activity: Option<bool>,
  ) -> Result<WorkspaceArchiveValue> {
    let mut req = Map::new();
    req.insert("sessionId".to_string(), Value::String(session_id.into()));
    if let Some(stop) = stop_activity {
      req.insert("stopActivity".to_string(), Value::Bool(stop));
    }
    self
      .http
      .call("workspace/archiveSession", json!({ "request": Value::Object(req) }))
      .await
  }

  /// Unarchive a session (`workspace/unarchiveSession`).
  pub async fn unarchive_session(
    &self,
    session_id: impl Into<String>,
  ) -> Result<WorkspaceArchiveValue> {
    self
      .http
      .call(
        "workspace/unarchiveSession",
        json!({ "request": { "sessionId": session_id.into() } }),
      )
      .await
  }

  /// Pin a session (`workspace/pinSession`).
  pub async fn pin_session(&self, session_id: impl Into<String>) -> Result<WorkspacePinValue> {
    self
      .http
      .call(
        "workspace/pinSession",
        json!({ "request": { "sessionId": session_id.into() } }),
      )
      .await
  }

  /// Unpin a session (`workspace/unpinSession`).
  pub async fn unpin_session(&self, session_id: impl Into<String>) -> Result<WorkspacePinValue> {
    self
      .http
      .call(
        "workspace/unpinSession",
        json!({ "request": { "sessionId": session_id.into() } }),
      )
      .await
  }

  /// List host directories for workspace browsing (`directoryPicker/list`).
  pub async fn list_directories(&self, path: Option<&str>) -> Result<DirectoryListing> {
    let args = match path {
      Some(p) => json!({ "path": p }),
      None => json!({}),
    };
    self.http.call("directoryPicker/list", args).await
  }

  /// Create a directory on the Host (`directoryPicker/createDirectory`).
  pub async fn create_directory(
    &self,
    path: impl Into<String>,
    name: impl Into<String>,
  ) -> Result<String> {
    self
      .http
      .call(
        "directoryPicker/createDirectory",
        json!({ "path": path.into(), "name": name.into() }),
      )
      .await
  }

  /// Clone a Git repository into the remote workspace root (`POST /api/workspace.clone`).
  pub async fn clone_workspace(
    &self,
    request: WorkspaceCloneRequest,
  ) -> Result<WorkspaceCloneResult> {
    let url = self.config.path_url("/api/workspace.clone");
    self.http.post_json(url, &request).await
  }

  /// Fetch read-only ops & security status (`GET /api/ops/status`).
  pub async fn ops_status(&self) -> Result<OpsStatusResponse> {
    let url = self.config.path_url("/api/ops/status");
    self.http.get_json(url).await
  }

  /// Fetch redacted background Webhook & Web Push state (`GET /api/notifications/config`).
  pub async fn notifications_config(&self) -> Result<NotificationsStateResponse> {
    let url = self.config.path_url("/api/notifications/config");
    self.http.get_json(url).await
  }

  /// Save background Webhook notification settings (`PUT /api/notifications/config`).
  pub async fn update_notifications_config(
    &self,
    update: NotificationConfigUpdate,
  ) -> Result<NotificationsStateResponse> {
    let url = self.config.path_url("/api/notifications/config");
    self.http.put_json(url, &update).await
  }

  /// Send a test notification through enabled Webhook and/or Web Push channels (`POST /api/notifications/test`).
  pub async fn test_notifications(
    &self,
    webhook_id: Option<String>,
    include_web_push: bool,
  ) -> Result<NotificationTestResponse> {
    let url = self.config.path_url("/api/notifications/test");
    let body = serde_json::json!({
      "webhookId": webhook_id,
      "includeWebPush": include_web_push,
    });
    self.http.post_json(url, &body).await
  }

  /// Register or update a browser Web Push subscription (`POST /api/push/subscribe`).
  pub async fn subscribe_web_push(
    &self,
    request: WebPushSubscribeRequest,
  ) -> Result<WebPushSubscribeResponse> {
    let url = self.config.path_url("/api/push/subscribe");
    self.http.post_json(url, &request).await
  }

  /// Remove a browser Web Push subscription by id or endpoint (`DELETE /api/push/subscribe`).
  pub async fn unsubscribe_web_push(
    &self,
    request: WebPushUnsubscribeRequest,
  ) -> Result<WebPushSubscribeResponse> {
    let url = self.config.path_url("/api/push/subscribe");
    self.http.delete_json(url, &request).await
  }

  /// Trigger a Web Push test notification (`POST /api/push/test`).
  pub async fn test_web_push(&self, id: Option<String>) -> Result<WebPushTestResponse> {
    let url = self.config.path_url("/api/push/test");
    let body = serde_json::json!({ "id": id });
    self.http.post_json(url, &body).await
  }

  // -------------------------------------------------------------------------
  // WorkspaceFiles (`workspaceFiles/*`, wire lookup `workspaceFileScopeId`)
  // -------------------------------------------------------------------------

  /// List direct children of a workspace directory (`workspaceFiles/list`).
  pub async fn list_workspace_files(
    &self,
    session_id: impl Into<String>,
    path: impl Into<String>,
  ) -> Result<WorkspaceDirectoryListing> {
    self
      .http
      .call(
        "workspaceFiles/list",
        json!({
          "workspaceFileScopeId": session_id.into(),
          "path": path.into(),
        }),
      )
      .await
  }

  /// Stat a workspace file (`workspaceFiles/stat`).
  pub async fn stat_workspace_file(
    &self,
    session_id: impl Into<String>,
    path: impl Into<String>,
  ) -> Result<WorkspaceFileStat> {
    self
      .http
      .call(
        "workspaceFiles/stat",
        json!({
          "workspaceFileScopeId": session_id.into(),
          "path": path.into(),
        }),
      )
      .await
  }

  /// Read one text page from a workspace file (`workspaceFiles/read`).
  pub async fn read_workspace_file(
    &self,
    session_id: impl Into<String>,
    path: impl Into<String>,
    range: WorkspaceFileRange,
  ) -> Result<WorkspaceFileText> {
    self
      .http
      .call(
        "workspaceFiles/read",
        json!({
          "workspaceFileScopeId": session_id.into(),
          "path": path.into(),
          "range": range,
        }),
      )
      .await
  }

  /// Read raw binary bytes from a workspace file via multipart attachment (`workspaceFiles/readBytes`).
  pub async fn read_workspace_file_bytes(
    &self,
    session_id: impl Into<String>,
    path: impl Into<String>,
    options: WorkspaceByteReadOptions,
  ) -> Result<WorkspaceFileBytes> {
    let mut response = self
      .http
      .call_binary(
        "workspaceFiles/readBytes",
        json!({
          "workspaceFileScopeId": session_id.into(),
          "path": path.into(),
          "options": options,
        }),
      )
      .await?;

    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct WireMeta {
      absolute_path: String,
      version: String,
      #[serde(default)]
      bytes: Option<u64>,
      offset: u64,
      eof: bool,
    }

    let meta: WireMeta = serde_json::from_value(response.value.clone())?;
    let data = response.take_bytes_at(&["data"]).ok_or_else(|| {
      DshError::Multipart("workspaceFiles/readBytes response missing 'data' binary part".to_string())
    })?;
    Ok(WorkspaceFileBytes {
      absolute_path: meta.absolute_path,
      version: meta.version,
      bytes: meta.bytes,
      offset: meta.offset,
      data,
      eof: meta.eof,
    })
  }

  /// Search workspace files (`workspaceFiles/search`).
  pub async fn search_workspace_files(
    &self,
    session_id: impl Into<String>,
    request: WorkspaceFileSearchRequest,
  ) -> Result<WorkspaceFileSearchResult> {
    self
      .http
      .call(
        "workspaceFiles/search",
        json!({
          "workspaceFileScopeId": session_id.into(),
          "request": request,
        }),
      )
      .await
  }

  /// Watch one workspace file or directory for invalidations (`workspaceFiles/changes`).
  pub async fn watch_workspace_file(
    &self,
    session_id: impl Into<String>,
    path: impl Into<String>,
  ) -> Result<LogicalStream<WorkspaceFileWatchFrame>> {
    let (stream, _uplink) = self
      .mux
      .open_stream(
        "workspaceFiles/changes",
        json!({
          "workspaceFileScopeId": session_id.into(),
          "path": path.into(),
        }),
      )
      .await?;
    Ok(stream)
  }

  // -------------------------------------------------------------------------
  // Settings, Models, Agent Presets
  // -------------------------------------------------------------------------

  /// Read settings namespaces (`settings/describe`).
  pub async fn describe_settings(&self) -> Result<SettingsDescribeValue> {
    self.http.call("settings/describe", json!({})).await
  }

  /// Patch one settings namespace (`settings/update`).
  pub async fn update_settings(
    &self,
    ns: impl Into<String>,
    patch: Value,
    expected_revision: Option<u64>,
  ) -> Result<SettingsNamespaceView> {
    let mut args = Map::new();
    args.insert("ns".to_string(), Value::String(ns.into()));
    args.insert("patch".to_string(), patch);
    if let Some(rev) = expected_revision {
      args.insert("expectedRevision".to_string(), json!(rev));
    }
    self.http.call("settings/update", Value::Object(args)).await
  }

  /// Replace one settings namespace user section (`settings/replace`).
  pub async fn replace_settings(
    &self,
    ns: impl Into<String>,
    section: Value,
    expected_revision: Option<u64>,
  ) -> Result<SettingsNamespaceView> {
    let mut args = Map::new();
    args.insert("ns".to_string(), Value::String(ns.into()));
    args.insert("section".to_string(), section);
    if let Some(rev) = expected_revision {
      args.insert("expectedRevision".to_string(), json!(rev));
    }
    self
      .http
      .call("settings/replace", Value::Object(args))
      .await
  }

  /// Read host model catalog (`models/catalog`).
  pub async fn models_catalog(&self) -> Result<ModelCatalog> {
    self.http.call("models/catalog", json!({})).await
  }

  /// List declared agent presets (`agentPresets/list`).
  pub async fn list_agent_presets(&self) -> Result<AgentPresetRoster> {
    self.http.call("agentPresets/list", json!({})).await
  }

  /// Read one agent preset YAML document (`agentPresets/read`).
  pub async fn read_agent_preset(
    &self,
    agent_preset: impl Into<String>,
  ) -> Result<AgentPresetDocument> {
    self
      .http
      .call("agentPresets/read", json!({ "agentPreset": agent_preset.into() }))
      .await
  }

  /// Select an agent preset for a session before its first turn (`agentPresets/select`).
  pub async fn select_agent_preset(
    &self,
    agent_id: impl Into<String>,
    agent_preset: impl Into<String>,
  ) -> Result<String> {
    self
      .http
      .call(
        "agentPresets/select",
        json!({ "agentId": agent_id.into(), "agentPreset": agent_preset.into() }),
      )
      .await
  }

  // -------------------------------------------------------------------------
  // Plugins & MCP (`pluginInventory/*`, `pluginManager/*`, `mcpManager/*`)
  // -------------------------------------------------------------------------

  /// Read active plugin inventory (`pluginInventory/list`).
  pub async fn list_plugin_inventory(&self) -> Result<PluginInventorySnapshot> {
    self.http.call("pluginInventory/list", json!({})).await
  }

  /// List profile plugins (`pluginManager/listPlugins`).
  pub async fn list_plugins(&self) -> Result<Vec<Value>> {
    self.http.call("pluginManager/listPlugins", json!({})).await
  }

  /// List shipped and profile bundles (`pluginManager/listBundles`).
  pub async fn list_bundles(&self, names: Option<Vec<String>>) -> Result<Vec<BundleInfo>> {
    let args = match names {
      Some(names) => json!({ "options": { "names": names } }),
      None => json!({}),
    };
    self.http.call("pluginManager/listBundles", args).await
  }

  /// Inspect a plugin install spec before installing (`pluginManager/inspect`).
  pub async fn inspect_plugin(&self, spec: impl Into<String>) -> Result<Value> {
    self
      .http
      .call("pluginManager/inspect", json!({ "spec": spec.into() }))
      .await
  }

  /// Install a plugin bundle onto the remote Server (`pluginManager/installBundle`).
  pub async fn install_bundle(
    &self,
    spec: impl Into<String>,
    options: Option<InstallBundleOptions>,
  ) -> Result<ChangeResult> {
    let args = match options {
      Some(opts) => json!({ "spec": spec.into(), "options": opts }),
      None => json!({ "spec": spec.into() }),
    };
    self.http.call("pluginManager/installBundle", args).await
  }

  /// Enable or disable a plugin bundle (`pluginManager/setBundleEnabled`).
  pub async fn set_bundle_enabled(
    &self,
    name: impl Into<String>,
    enabled: bool,
  ) -> Result<ChangeResult> {
    self
      .http
      .call(
        "pluginManager/setBundleEnabled",
        json!({ "name": name.into(), "enabled": enabled }),
      )
      .await
  }

  /// Enable or disable an individual plugin entry (`pluginManager/setPluginEnabled`).
  pub async fn set_plugin_enabled(
    &self,
    id: impl Into<String>,
    enabled: bool,
  ) -> Result<ChangeResult> {
    self
      .http
      .call(
        "pluginManager/setPluginEnabled",
        json!({ "id": id.into(), "enabled": enabled }),
      )
      .await
  }

  /// Remove a profile-installed bundle (`pluginManager/removeBundle`).
  pub async fn remove_bundle(&self, name: impl Into<String>) -> Result<ChangeResult> {
    self
      .http
      .call("pluginManager/removeBundle", json!({ "name": name.into() }))
      .await
  }

  /// Watch managed MCP servers live (`mcpManager/watch`).
  pub async fn watch_mcp(&self) -> Result<LogicalStream<Vec<McpManagedServerView>>> {
    let (stream, _uplink) = self.mux.open_stream("mcpManager/watch", json!({})).await?;
    Ok(stream)
  }

  /// Restart a managed MCP server (`mcpManager/restart`).
  pub async fn restart_mcp(&self, name: impl Into<String>) -> Result<()> {
    self
      .http
      .call_void("mcpManager/restart", json!({ "name": name.into() }))
      .await
  }

  /// Probe a managed MCP server (`mcpManager/probe`).
  pub async fn probe_mcp(&self, name: impl Into<String>) -> Result<Value> {
    self
      .http
      .call("mcpManager/probe", json!({ "name": name.into() }))
      .await
  }

  // -------------------------------------------------------------------------
  // Terminal & Job (`terminal/*`, `job/*`)
  // -------------------------------------------------------------------------

  /// Discover installed shells for a session (`terminal/shells`).
  pub async fn terminal_shells(&self, agent_id: impl Into<String>) -> Result<Vec<TerminalShell>> {
    self
      .http
      .call("terminal/shells", json!({ "agentId": agent_id.into() }))
      .await
  }

  /// List terminals for a session (`terminal/list`).
  pub async fn list_terminals(&self, session_id: impl Into<String>) -> Result<Vec<WebTerminalInfo>> {
    self
      .http
      .call("terminal/list", json!({ "sessionId": session_id.into() }))
      .await
  }

  /// Stream live terminal roster changes for a session (`terminal/watch`).
  pub async fn watch_terminals(
    &self,
    session_id: impl Into<String>,
  ) -> Result<LogicalStream<Vec<WebTerminalInfo>>> {
    let (stream, _uplink) = self
      .mux
      .open_stream("terminal/watch", json!({ "sessionId": session_id.into() }))
      .await?;
    Ok(stream)
  }

  /// Create a terminal for an active agent (`terminal/create`).
  pub async fn create_terminal(
    &self,
    agent_id: impl Into<String>,
    request: TerminalCreateRequest,
  ) -> Result<WebTerminalInfo> {
    self
      .http
      .call(
        "terminal/create",
        json!({ "agentId": agent_id.into(), "request": request }),
      )
      .await
  }

  /// Attach bidirectionally to a terminal (`terminal/attach`).
  pub async fn attach_terminal(
    &self,
    agent_id: impl Into<String>,
    id: impl Into<String>,
  ) -> Result<(LogicalStream<TerminalFrame>, UplinkSender)> {
    self
      .mux
      .open_stream(
        "terminal/attach",
        json!({ "agentId": agent_id.into(), "id": id.into() }),
      )
      .await
  }

  /// Close a terminal (`terminal/close`).
  pub async fn close_terminal(
    &self,
    agent_id: impl Into<String>,
    id: impl Into<String>,
  ) -> Result<()> {
    self
      .http
      .call_void(
        "terminal/close",
        json!({ "agentId": agent_id.into(), "id": id.into() }),
      )
      .await
  }

  /// Stream visible background jobs for a session (`job/list`).
  pub async fn list_jobs(&self, session_id: impl Into<String>) -> Result<LogicalStream<JobListFrame>> {
    let (stream, _uplink) = self
      .mux
      .open_stream("job/list", json!({ "request": { "sessionId": session_id.into() } }))
      .await?;
    Ok(stream)
  }

  /// Follow a background job's output stream (`job/follow`).
  pub async fn follow_job(
    &self,
    job_id: impl Into<String>,
    session_id: Option<String>,
    from: Option<u64>,
  ) -> Result<LogicalStream<JobFollowFrame>> {
    let mut req = Map::new();
    req.insert("jobId".to_string(), Value::String(job_id.into()));
    if let Some(sid) = session_id {
      req.insert("sessionId".to_string(), Value::String(sid));
    }
    if let Some(offset) = from {
      req.insert("from".to_string(), json!(offset));
    }
    let (stream, _uplink) = self
      .mux
      .open_stream("job/follow", json!({ "request": Value::Object(req) }))
      .await?;
    Ok(stream)
  }

  /// Kill a background job (`job/kill`).
  pub async fn kill_job(
    &self,
    session_id: impl Into<String>,
    job_id: impl Into<String>,
  ) -> Result<JobKillValue> {
    self
      .http
      .call(
        "job/kill",
        json!({ "request": { "sessionId": session_id.into(), "jobId": job_id.into() } }),
      )
      .await
  }

  // -------------------------------------------------------------------------
  // Permission Presets & Session Export (`permissionPresets/*`, `session-log-export`)
  // -------------------------------------------------------------------------

  /// Read the Host's selectable permission preset catalog (`permissionPresets/catalog`).
  pub async fn permission_presets_catalog(&self) -> Result<PermissionCatalog> {
    self.http.call("permissionPresets/catalog", json!({})).await
  }

  /// Switch a live session to another permission preset (`permissionPresets/set`).
  pub async fn set_permission_preset(
    &self,
    session_id: impl Into<String>,
    preset: impl Into<String>,
  ) -> Result<PermissionSelection> {
    let req = PermissionPresetSetRequest {
      session_id: session_id.into(),
      preset: preset.into(),
    };
    self
      .http
      .call("permissionPresets/set", json!({ "request": req }))
      .await
  }

  /// Export a complete session transcript as Markdown (`GET /api/session.markdown`).
  pub async fn export_session_markdown(&self, session_id: &str) -> Result<String> {
    let url = self.config.session_markdown_export_url(session_id)?;
    self.http.get_text(url).await
  }

  /// Export a session log as a ZIP archive (`GET /api/session.export`).
  pub async fn export_session_zip(
    &self,
    session_id: &str,
    include_descendants: bool,
  ) -> Result<ExportedSessionZip> {
    let url = self
      .config
      .session_zip_export_url(session_id, include_descendants)?;
    let (bytes, header_name) = self.http.get_bytes(url).await?;
    let filename = header_name.unwrap_or_else(|| format!("{session_id}.zip"));
    Ok(ExportedSessionZip { filename, bytes })
  }

  // -------------------------------------------------------------------------
  // Slash Commands & Context References (`commands/*`, `fileReferences/*`, `sessionReferenceResolver/*`)
  // -------------------------------------------------------------------------

  /// List slash commands available to an active session (`commands/list`).
  pub async fn list_commands(
    &self,
    session_id: impl Into<String>,
  ) -> Result<Vec<CommandDescriptor>> {
    self
      .http
      .call("commands/list", json!({ "agentId": session_id.into() }))
      .await
  }

  /// Execute a slash command line against an active session (`commands/execute`).
  /// Returns `Ok(None)` when the command name does not resolve on the Host.
  pub async fn execute_command(
    &self,
    session_id: impl Into<String>,
    line: impl Into<String>,
    submitted_attachments: Vec<CommandSubmitAttachment>,
  ) -> Result<Option<CommandExecution>> {
    let val = self
      .http
      .call_value(
        "commands/execute",
        json!({
          "agentId": session_id.into(),
          "line": line.into(),
          "submittedAttachments": submitted_attachments,
        }),
      )
      .await?;
    if val.is_null() {
      Ok(None)
    } else {
      serde_json::from_value(val).map(Some).map_err(DshError::Json)
    }
  }

  /// List `@file` completion candidates inside a session workspace (`fileReferences/list`).
  pub async fn list_file_references(
    &self,
    session_id: impl Into<String>,
    query: impl Into<String>,
  ) -> Result<Vec<FileReferenceCandidate>> {
    self
      .http
      .call(
        "fileReferences/list",
        json!({
          "agentId": session_id.into(),
          "query": query.into(),
        }),
      )
      .await
  }

  /// List `@session` cross-session reference candidates (`sessionReferenceResolver/candidates`).
  pub async fn list_session_reference_candidates(
    &self,
    session_id: impl Into<String>,
    query: impl Into<String>,
  ) -> Result<Vec<SessionReferenceMentionCandidate>> {
    self
      .http
      .call(
        "sessionReferenceResolver/candidates",
        json!({
          "agentId": session_id.into(),
          "query": query.into(),
        }),
      )
      .await
  }

  // -------------------------------------------------------------------------
  // Workspace Changes (`GET /api/changes.summary`, `GET /api/changes.diff`)
  // -------------------------------------------------------------------------

  /// Fetch one turn's changed-file summary (`GET /api/changes.summary`).
  /// Returns `Ok(None)` when the Host returns 404 (e.g. after server restart or eviction).
  pub async fn workspace_changes_summary(
    &self,
    session_id: &str,
    seq: u64,
  ) -> Result<Option<WorkspaceChangesSummary>> {
    let url = self.config.changes_summary_url(session_id, seq)?;
    match self.http.get_text(url).await {
      Ok(body) => serde_json::from_str(&body).map(Some).map_err(DshError::Json),
      Err(DshError::HttpStatus { status: 404, .. }) => Ok(None),
      Err(err) => Err(err),
    }
  }

  /// Fetch one changed file's unified diff comparison (`GET /api/changes.diff`).
  /// Returns `Ok(None)` when the Host returns 404.
  pub async fn workspace_changes_diff(
    &self,
    session_id: &str,
    seq: u64,
    index: usize,
  ) -> Result<Option<WorkspaceFileDiff>> {
    let url = self.config.changes_diff_url(session_id, seq, index)?;
    match self.http.get_text(url).await {
      Ok(body) => serde_json::from_str(&body).map(Some).map_err(DshError::Json),
      Err(DshError::HttpStatus { status: 404, .. }) => Ok(None),
      Err(err) => Err(err),
    }
  }

  // -------------------------------------------------------------------------
  // Goals (`goals/{get,create,edit,pause,resume,complete,clear}`)
  // -------------------------------------------------------------------------

  /// Read the current goal for an active session (`goals/get`).
  pub async fn get_goal(&self, session_id: impl Into<String>) -> Result<Option<GoalView>> {
    let val = self
      .http
      .call_value("goals/get", json!({ "agentId": session_id.into() }))
      .await?;
    if val.is_null() {
      Ok(None)
    } else {
      serde_json::from_value(val).map(Some).map_err(DshError::Json)
    }
  }

  /// Create and arm a goal on an active session (`goals/create`).
  pub async fn create_goal(
    &self,
    session_id: impl Into<String>,
    request: CreateGoalRequest,
  ) -> Result<CreateGoalResult> {
    self
      .http
      .call(
        "goals/create",
        json!({ "agentId": session_id.into(), "request": request }),
      )
      .await
  }

  /// Edit the current goal's objective or round cap (`goals/edit`).
  pub async fn edit_goal(
    &self,
    session_id: impl Into<String>,
    goal_ref: GoalRef,
    request: EditGoalRequest,
  ) -> Result<GoalView> {
    self
      .http
      .call(
        "goals/edit",
        json!({
          "agentId": session_id.into(),
          "ref": goal_ref,
          "request": request,
        }),
      )
      .await
  }

  /// Pause an active goal (`goals/pause`).
  pub async fn pause_goal(
    &self,
    session_id: impl Into<String>,
    goal_ref: GoalRef,
  ) -> Result<GoalView> {
    self
      .http
      .call(
        "goals/pause",
        json!({ "agentId": session_id.into(), "ref": goal_ref }),
      )
      .await
  }

  /// Resume a paused, blocked, or disarmed goal (`goals/resume`).
  pub async fn resume_goal(
    &self,
    session_id: impl Into<String>,
    goal_ref: GoalRef,
  ) -> Result<GoalView> {
    self
      .http
      .call(
        "goals/resume",
        json!({ "agentId": session_id.into(), "ref": goal_ref }),
      )
      .await
  }

  /// Mark a goal complete (`goals/complete`).
  pub async fn complete_goal(
    &self,
    session_id: impl Into<String>,
    goal_ref: GoalRef,
  ) -> Result<GoalView> {
    self
      .http
      .call(
        "goals/complete",
        json!({ "agentId": session_id.into(), "ref": goal_ref }),
      )
      .await
  }

  /// Clear the current goal (`goals/clear`).
  pub async fn clear_goal(
    &self,
    session_id: impl Into<String>,
    goal_ref: GoalRef,
  ) -> Result<GoalRef> {
    self
      .http
      .call(
        "goals/clear",
        json!({ "agentId": session_id.into(), "ref": goal_ref }),
      )
      .await
  }

  // -------------------------------------------------------------------------
  // Credentials, LLM Providers & Path-level Settings Mutations
  // -------------------------------------------------------------------------

  /// Describe one or more credential references without exposing raw secret values (`credentials/describe`).
  pub async fn describe_credentials(
    &self,
    refs: Vec<String>,
  ) -> Result<std::collections::BTreeMap<String, CredentialInfo>> {
    self
      .http
      .call("credentials/describe", json!({ "refs": refs }))
      .await
  }

  /// Write one secret credential reference (`credentials/set`).
  pub async fn set_credential(
    &self,
    ref_name: impl Into<String>,
    value: impl Into<String>,
  ) -> Result<()> {
    self
      .http
      .call_void(
        "credentials/set",
        json!({ "ref": ref_name.into(), "value": value.into() }),
      )
      .await
  }

  /// Unset / delete one stored credential reference (`credentials/unset`).
  pub async fn unset_credential(&self, ref_name: impl Into<String>) -> Result<()> {
    self
      .http
      .call_void("credentials/unset", json!({ "ref": ref_name.into() }))
      .await
  }

  /// List active registered LLM providers (`llm/listProviders`).
  pub async fn list_llm_providers(&self) -> Result<Vec<LlmProviderInfo>> {
    self.http.call("llm/listProviders", json!({})).await
  }

  /// List all configurable LLM provider routes (`llm/listConfigurableProviders`).
  pub async fn list_configurable_llm_providers(&self) -> Result<Vec<LlmConfigurableProvider>> {
    self
      .http
      .call("llm/listConfigurableProviders", json!({}))
      .await
  }

  /// Discover models available from a provider adapter or endpoint (`llm/discoverModels`).
  pub async fn discover_llm_models(
    &self,
    settings_ns: impl Into<String>,
    request: LlmModelDiscoveryRequest,
  ) -> Result<Vec<LlmDiscoveredModel>> {
    self
      .http
      .call(
        "llm/discoverModels",
        json!({
          "settingsNs": settings_ns.into(),
          "request": request,
        }),
      )
      .await
  }

  /// Apply atomic path-level set/unset mutations to one settings namespace (`settings/mutate`).
  pub async fn mutate_settings(
    &self,
    ns: impl Into<String>,
    ops: Vec<SettingsPathOp>,
    expected_revision: Option<u64>,
  ) -> Result<SettingsNamespaceView> {
    let mut args = Map::new();
    args.insert("ns".to_string(), Value::String(ns.into()));
    args.insert("ops".to_string(), serde_json::to_value(ops)?);
    if let Some(rev) = expected_revision {
      args.insert("expectedRevision".to_string(), json!(rev));
    }
    self
      .http
      .call("settings/mutate", Value::Object(args))
      .await
  }

  // -------------------------------------------------------------------------
  // Profile Plugin Entries, Plugin Market & Message Feedback
  // -------------------------------------------------------------------------

  /// List profile plugin entries with typed enablement metadata (`pluginManager/listPlugins`).
  pub async fn list_profile_plugins(&self) -> Result<Vec<PluginEntryInfo>> {
    self.http.call("pluginManager/listPlugins", json!({})).await
  }

  /// List configured plugin market index sources (`pluginMarket/listIndexes`).
  pub async fn list_market_indexes(&self) -> Result<Vec<MarketIndexSummary>> {
    self.http.call("pluginMarket/listIndexes", json!({})).await
  }

  /// Search one plugin market index (`pluginMarket/search`).
  pub async fn search_market(
    &self,
    url: impl Into<String>,
    query: MarketQuery,
  ) -> Result<MarketSearchResult> {
    self
      .http
      .call(
        "pluginMarket/search",
        json!({ "url": url.into(), "query": query }),
      )
      .await
  }

  /// Read one plugin's Markdown detail document from the market (`pluginMarket/readEntryDetail`).
  pub async fn read_market_entry_detail(
    &self,
    url: impl Into<String>,
    name: impl Into<String>,
    version: impl Into<String>,
    language: impl Into<String>,
  ) -> Result<PluginDetail> {
    self
      .http
      .call(
        "pluginMarket/readEntryDetail",
        json!({
          "url": url.into(),
          "name": name.into(),
          "version": version.into(),
          "language": language.into(),
        }),
      )
      .await
  }

  /// Read every current per-message feedback item for a session (`messageFeedback/list`).
  pub async fn list_message_feedback(
    &self,
    session_id: impl Into<String>,
  ) -> Result<MessageFeedbackListResult> {
    self
      .http
      .call(
        "messageFeedback/list",
        json!({ "request": { "sessionId": session_id.into() } }),
      )
      .await
  }

  /// Create or replace per-message feedback (`messageFeedback/put`).
  pub async fn put_message_feedback(
    &self,
    request: MessageFeedbackPutRequest,
  ) -> Result<MessageFeedbackPutResult> {
    self
      .http
      .call("messageFeedback/put", json!({ "request": request }))
      .await
  }

  /// Delete per-message feedback (`messageFeedback/delete`).
  pub async fn delete_message_feedback(
    &self,
    request: MessageFeedbackDeleteRequest,
  ) -> Result<MessageFeedbackDeleteResult> {
    self
      .http
      .call("messageFeedback/delete", json!({ "request": request }))
      .await
  }

  // -------------------------------------------------------------------------
  // Scheduled Automation (`schedule/*`)
  // -------------------------------------------------------------------------

  /// Read Host schedule delivery limits (`schedule/deliveryLimits`).
  pub async fn schedule_delivery_limits(&self) -> Result<ScheduleDeliveryLimits> {
    self.http.call("schedule/deliveryLimits", json!({})).await
  }

  /// Read the complete schedule catalog (`schedule/catalog`).
  pub async fn schedule_catalog(&self) -> Result<Vec<ScheduleCatalogEntry>> {
    self.http.call("schedule/catalog", json!({})).await
  }

  /// List schedules with optional active filter and pagination (`schedule/list`).
  pub async fn list_schedules(&self, request: ScheduleListRequest) -> Result<ScheduleListResult> {
    self
      .http
      .call("schedule/list", json!({ "request": request }))
      .await
  }

  /// View one schedule by id (`schedule/view`), returning `Ok(None)` when not found.
  pub async fn view_schedule(&self, id: impl Into<String>) -> Result<Option<ScheduleCatalogEntry>> {
    let val = self
      .http
      .call_value("schedule/view", json!({ "request": { "id": id.into() } }))
      .await?;
    if val.get("code").and_then(Value::as_str) == Some("schedule_not_found") {
      Ok(None)
    } else {
      serde_json::from_value(val).map(Some).map_err(DshError::Json)
    }
  }

  /// Create one scheduled task (`schedule/create`).
  pub async fn create_schedule(
    &self,
    request: ScheduleCreateRequest,
  ) -> Result<ScheduleCatalogEntry> {
    self
      .http
      .call("schedule/create", json!({ "request": request }))
      .await
  }

  /// Atomically update or delete one scheduled task (`schedule/edit`).
  pub async fn edit_schedule(&self, request: ScheduleEditRequest) -> Result<Value> {
    self
      .http
      .call("schedule/edit", json!({ "request": request }))
      .await
  }

  /// Trigger an immediate delivery of one scheduled task (`schedule/run`).
  pub async fn run_schedule(&self, id: impl Into<String>) -> Result<Value> {
    self
      .http
      .call("schedule/run", json!({ "request": { "id": id.into() } }))
      .await
  }

  /// Read delivery history records for one scheduled task (`schedule/history`).
  pub async fn schedule_history(
    &self,
    request: ScheduleDeliveryHistoryRequest,
  ) -> Result<Option<ScheduleDeliveryHistoryPage>> {
    let val = self
      .http
      .call_value("schedule/history", json!({ "request": request }))
      .await?;
    if val.get("code").is_some() {
      Ok(None)
    } else {
      serde_json::from_value(val).map(Some).map_err(DshError::Json)
    }
  }

  /// Delete all ended (inactive) scheduled tasks (`schedule/deleteInactive`).
  pub async fn delete_inactive_schedules(&self) -> Result<ScheduleDeleteInactiveResult> {
    self.http.call("schedule/deleteInactive", json!({})).await
  }

  // -------------------------------------------------------------------------
  // Subagents & Agent Teams (`subagents/*`, `agentTeams/*`)
  // -------------------------------------------------------------------------

  /// Deliver a follow-up prompt (`queue` or `steer`) to a continuable subagent (`subagents/prompt`).
  pub async fn subagent_prompt(
    &self,
    request: SubagentPromptRequest,
  ) -> Result<SubagentPromptReceipt> {
    self
      .http
      .call("subagents/prompt", json!({ "request": request }))
      .await
  }

  /// Interrupt a running subagent child session (`subagents/interruptByUser`).
  pub async fn interrupt_subagent(
    &self,
    child_session_id: impl Into<String>,
  ) -> Result<SubagentInterruptReceipt> {
    self
      .http
      .call(
        "subagents/interruptByUser",
        json!({ "childSessionId": child_session_id.into() }),
      )
      .await
  }

  /// Select a model for a continuable subagent child (`subagents/selectModelByUser`).
  pub async fn select_subagent_model(
    &self,
    request: SubagentSelectModelRequest,
  ) -> Result<SubagentSelectModelReceipt> {
    self
      .http
      .call("subagents/selectModelByUser", json!({ "request": request }))
      .await
  }

  /// Enable or disable Agent Teams collaboration on a root session (`agentTeams/setEnabled`).
  pub async fn set_agent_team_enabled(
    &self,
    agent_id: impl Into<String>,
    enabled: bool,
  ) -> Result<()> {
    self
      .http
      .call_void(
        "agentTeams/setEnabled",
        json!({ "agentId": agent_id.into(), "enabled": enabled }),
      )
      .await
  }

  // -------------------------------------------------------------------------
  // Read-only Git Inspection API (`/api/git/*`)
  // -------------------------------------------------------------------------

  /// Inspect Git branch & working-tree status (`GET /api/git/status`).
  pub async fn git_status(&self, path: &str) -> Result<GitStatusResponse> {
    let mut url = self.config.path_url("/api/git/status");
    if !path.trim().is_empty() {
      url.query_pairs_mut().append_pair("path", path.trim());
    }
    self.http.get_json(url).await
  }

  /// List local branches, remote branches, and tags (`GET /api/git/branches`).
  pub async fn git_branches(&self, path: &str) -> Result<GitBranchesResponse> {
    let mut url = self.config.path_url("/api/git/branches");
    if !path.trim().is_empty() {
      url.query_pairs_mut().append_pair("path", path.trim());
    }
    self.http.get_json(url).await
  }

  /// Read one topological commit graph page (`GET /api/git/graph`).
  pub async fn git_graph(&self, query: &GitGraphQuery) -> Result<GitGraphResponse> {
    let mut url = self.config.path_url("/api/git/graph");
    {
      let mut pairs = url.query_pairs_mut();
      if !query.path.trim().is_empty() {
        pairs.append_pair("path", query.path.trim());
      }
      if let Some(branch) = query.branch.as_deref().filter(|b| !b.trim().is_empty()) {
        pairs.append_pair("branch", branch.trim());
      }
      if let Some(limit) = query.limit {
        pairs.append_pair("limit", &limit.to_string());
      }
      if let Some(skip) = query.skip {
        pairs.append_pair("skip", &skip.to_string());
      }
      if let Some(search) = query.search.as_deref().filter(|s| !s.trim().is_empty()) {
        pairs.append_pair("search", search.trim());
      }
    }
    self.http.get_json(url).await
  }

  /// Read commit metadata and changed file list (`GET /api/git/commit`).
  pub async fn git_commit(&self, path: &str, sha: &str) -> Result<GitCommitDetailResponse> {
    let mut url = self.config.path_url("/api/git/commit");
    {
      let mut pairs = url.query_pairs_mut();
      if !path.trim().is_empty() {
        pairs.append_pair("path", path.trim());
      }
      pairs.append_pair("sha", sha.trim());
    }
    self.http.get_json(url).await
  }

  /// Read structured unified diff for a commit, staged, or unstaged working-tree changes (`GET /api/git/diff`).
  pub async fn git_diff(&self, query: &GitDiffQuery) -> Result<GitDiffResponse> {
    let mut url = self.config.path_url("/api/git/diff");
    {
      let mut pairs = url.query_pairs_mut();
      if !query.path.trim().is_empty() {
        pairs.append_pair("path", query.path.trim());
      }
      pairs.append_pair("scope", query.scope.as_query_str());
      if let Some(sha) = query.sha.as_deref().filter(|s| !s.trim().is_empty()) {
        pairs.append_pair("sha", sha.trim());
      }
      if let Some(file) = query.file.as_deref().filter(|f| !f.trim().is_empty()) {
        pairs.append_pair("file", file.trim());
      }
      if let Some(context) = query.context {
        pairs.append_pair("context", &context.to_string());
      }
    }
    self.http.get_json(url).await
  }

  // -------------------------------------------------------------------------
  // Forge Panel (`forgePanel/*`: GitHub, GHES, GitLab.com, self-managed GitLab)
  // -------------------------------------------------------------------------

  /// Stream registered forge providers and their served host lists (`forgePanel/providerHosts`).
  pub async fn forge_provider_hosts(&self) -> Result<LogicalStream<ForgeProviderHostsFrame>> {
    let (stream, _uplink) = self
      .mux
      .open_stream("forgePanel/providerHosts", json!({}))
      .await?;
    Ok(stream)
  }

  /// Stream review-page change request lists across configured hosts (`forgePanel/reviewLists`).
  pub async fn forge_review_lists(
    &self,
    query: ForgeReviewQuery,
  ) -> Result<LogicalStream<ForgeReviewFrame>> {
    let (stream, _uplink) = self
      .mux
      .open_stream("forgePanel/reviewLists", json!({ "query": query }))
      .await?;
    Ok(stream)
  }

  /// Stream the open review-requested count across configured hosts (`forgePanel/reviewCount`).
  pub async fn forge_review_count(&self) -> Result<LogicalStream<ForgeReviewCountFrame>> {
    let (stream, _uplink) = self
      .mux
      .open_stream("forgePanel/reviewCount", json!({}))
      .await?;
    Ok(stream)
  }

  /// Stream live polled state of one PR / MR by web URL (`forgePanel/reviewChangeRequest`).
  pub async fn forge_review_change_request(
    &self,
    url: impl Into<String>,
  ) -> Result<LogicalStream<ForgeReviewChangeRequest>> {
    let (stream, _uplink) = self
      .mux
      .open_stream("forgePanel/reviewChangeRequest", json!({ "url": url.into() }))
      .await?;
    Ok(stream)
  }

  /// Probe CLI sign-in & reachability for one forge host (`forgePanel/hostReadiness`).
  pub async fn forge_host_readiness(
    &self,
    forge: impl Into<String>,
    host: impl Into<String>,
  ) -> Result<ForgeReadiness> {
    self
      .http
      .call(
        "forgePanel/hostReadiness",
        json!({ "forge": forge.into(), "host": host.into() }),
      )
      .await
  }

  /// Force immediate refresh of all active review lists (`forgePanel/reviewRefresh`).
  pub async fn forge_review_refresh(&self) -> Result<()> {
    self.http.call_void("forgePanel/reviewRefresh", json!({})).await
  }

  /// Trigger immediate status poll of one PR / MR URL (`forgePanel/reviewPoll`).
  pub async fn forge_review_poll(&self, url: impl Into<String>) -> Result<()> {
    self
      .http
      .call_void("forgePanel/reviewPoll", json!({ "url": url.into() }))
      .await
  }

  /// Read Markdown description and labels of a PR / MR (`forgePanel/reviewDescription`).
  pub async fn forge_review_description(
    &self,
    url: impl Into<String>,
  ) -> Result<ChangeRequestDescription> {
    self
      .http
      .call("forgePanel/reviewDescription", json!({ "url": url.into() }))
      .await
  }

  /// Read conversation activity timeline of a PR / MR (`forgePanel/reviewActivity`).
  pub async fn forge_review_activity(
    &self,
    url: impl Into<String>,
  ) -> Result<Option<ChangeRequestActivity>> {
    self
      .http
      .call("forgePanel/reviewActivity", json!({ "url": url.into() }))
      .await
  }

  /// Read complete CI checks / pipeline jobs at `head_sha` (`forgePanel/reviewChecks`).
  pub async fn forge_review_checks(
    &self,
    url: impl Into<String>,
    head_sha: impl Into<String>,
  ) -> Result<ChangeRequestSnapshot> {
    self
      .http
      .call(
        "forgePanel/reviewChecks",
        json!({ "url": url.into(), "headSha": head_sha.into() }),
      )
      .await
  }

  /// Read inline review threads at `head_sha` (`forgePanel/reviewThreads`).
  pub async fn forge_review_threads(
    &self,
    url: impl Into<String>,
    head_sha: impl Into<String>,
    fresh: bool,
  ) -> Result<ForgeReviewData> {
    self
      .http
      .call(
        "forgePanel/reviewThreads",
        json!({
          "url": url.into(),
          "headSha": head_sha.into(),
          "fresh": fresh,
        }),
      )
      .await
  }

  /// Read structured file diff of a PR / MR (`forgePanel/reviewDiff`).
  pub async fn forge_review_diff(
    &self,
    url: impl Into<String>,
    commits: Option<ForgeChangeCommits>,
  ) -> Result<ForgeChangeRequestDiff> {
    self
      .http
      .call(
        "forgePanel/reviewDiff",
        json!({ "url": url.into(), "commits": commits }),
      )
      .await
  }

  /// List commits of a PR / MR (`forgePanel/reviewCommits`).
  pub async fn forge_review_commits(
    &self,
    url: impl Into<String>,
  ) -> Result<Option<ForgeCommitList>> {
    self
      .http
      .call("forgePanel/reviewCommits", json!({ "url": url.into() }))
      .await
  }

  /// Post a top-level Markdown comment to a PR / MR conversation (`forgePanel/reviewComment`).
  pub async fn forge_review_comment(
    &self,
    url: impl Into<String>,
    body: impl Into<String>,
  ) -> Result<()> {
    self
      .http
      .call_void(
        "forgePanel/reviewComment",
        json!({ "url": url.into(), "body": body.into() }),
      )
      .await
  }

  /// Reply, resolve, edit, delete, or manage pending review threads (`forgePanel/reviewThreadWrite`).
  pub async fn forge_review_thread_write(
    &self,
    url: impl Into<String>,
    write: ForgeReviewWrite,
  ) -> Result<ForgeReviewWriteResult> {
    self
      .http
      .call(
        "forgePanel/reviewThreadWrite",
        json!({ "url": url.into(), "write": write }),
      )
      .await
  }

  /// Publish a single line comment or completed review (`forgePanel/reviewSubmit`).
  pub async fn forge_review_submit(
    &self,
    url: impl Into<String>,
    request: ForgeReviewRequest,
  ) -> Result<ForgeReviewResult> {
    self
      .http
      .call(
        "forgePanel/reviewSubmit",
        json!({ "url": url.into(), "request": request }),
      )
      .await
  }

  /// Mark a draft PR / MR ready for review (`forgePanel/reviewMarkReady`).
  pub async fn forge_review_mark_ready(&self, url: impl Into<String>) -> Result<()> {
    self
      .http
      .call_void("forgePanel/reviewMarkReady", json!({ "url": url.into() }))
      .await
  }

  /// Transition PR / MR state (`ready`, `draft`, `close`, or `reopen`) (`forgePanel/reviewChangeState`).
  pub async fn forge_review_change_state(
    &self,
    url: impl Into<String>,
    change: impl Into<String>,
  ) -> Result<()> {
    self
      .http
      .call_void(
        "forgePanel/reviewChangeState",
        json!({ "url": url.into(), "change": change.into() }),
      )
      .await
  }

  /// Merge a PR / MR (`merge`, `squash`, or `rebase`) at `head_sha` (`forgePanel/reviewMerge`).
  pub async fn forge_review_merge(
    &self,
    url: impl Into<String>,
    method: impl Into<String>,
    head_sha: impl Into<String>,
  ) -> Result<()> {
    self
      .http
      .call_void(
        "forgePanel/reviewMerge",
        json!({
          "url": url.into(),
          "method": method.into(),
          "headSha": head_sha.into(),
        }),
      )
      .await
  }

  /// Enable or disable automatic merge (`forgePanel/reviewSetAutoMerge`).
  pub async fn forge_review_set_auto_merge(
    &self,
    url: impl Into<String>,
    request: AutoMergeRequest,
  ) -> Result<()> {
    self
      .http
      .call_void(
        "forgePanel/reviewSetAutoMerge",
        json!({ "url": url.into(), "request": request }),
      )
      .await
  }

  /// Rerun failed checks on `head_sha` (`forgePanel/reviewRerunChecks`).
  pub async fn forge_review_rerun_checks(
    &self,
    url: impl Into<String>,
    head_sha: impl Into<String>,
  ) -> Result<()> {
    self
      .http
      .call_void(
        "forgePanel/reviewRerunChecks",
        json!({ "url": url.into(), "request": { "headSha": head_sha.into() } }),
      )
      .await
  }

  /// Update PR / MR head branch from base (`merge` or `rebase`) (`forgePanel/reviewUpdateBranch`).
  pub async fn forge_review_update_branch(
    &self,
    url: impl Into<String>,
    method: impl Into<String>,
    head_sha: impl Into<String>,
  ) -> Result<()> {
    self
      .http
      .call_void(
        "forgePanel/reviewUpdateBranch",
        json!({
          "url": url.into(),
          "method": method.into(),
          "headSha": head_sha.into(),
        }),
      )
      .await
  }

  // -------------------------------------------------------------------------
  // IM Connector (`imConnector/*`: Feishu/Lark & QQ two-way bot management)
  // -------------------------------------------------------------------------

  /// Stream registered IM platforms and stored bots with live run states (`imConnector/watch`).
  pub async fn watch_im_connector(&self) -> Result<LogicalStream<ImConnectorSnapshot>> {
    let (stream, _uplink) = self.mux.open_stream("imConnector/watch", json!({})).await?;
    Ok(stream)
  }

  /// Stream QR-code / link provisioning notices and finally the newly stored bot (`imConnector/provision`).
  pub async fn provision_im_bot(
    &self,
    request: ImProvisionStart,
  ) -> Result<LogicalStream<ImProvisionFrame>> {
    let (stream, _uplink) = self
      .mux
      .open_stream("imConnector/provision", json!({ "request": request }))
      .await?;
    Ok(stream)
  }

  /// Store and optionally start an IM bot from existing app credentials (`imConnector/create`).
  pub async fn create_im_bot(&self, request: ImBotCreateRequest) -> Result<ImBotView> {
    self
      .http
      .call("imConnector/create", json!({ "request": request }))
      .await
  }

  /// Update one IM bot's label, options, enablement, or access/dispatcher rules (`imConnector/update`).
  pub async fn update_im_bot(
    &self,
    id: impl Into<String>,
    patch: ImBotUpdateRequest,
  ) -> Result<ImBotView> {
    self
      .http
      .call(
        "imConnector/update",
        json!({ "id": id.into(), "patch": patch }),
      )
      .await
  }

  /// Replace one IM bot's secret on the Host credential store and restart its adapter (`imConnector/setSecret`).
  pub async fn set_im_bot_secret(
    &self,
    id: impl Into<String>,
    secret: impl Into<String>,
  ) -> Result<()> {
    self
      .http
      .call_void(
        "imConnector/setSecret",
        json!({ "id": id.into(), "secret": secret.into() }),
      )
      .await
  }

  /// Stop and remove one stored IM bot along with its Host secret and admission rule (`imConnector/removeBot`).
  pub async fn remove_im_bot(&self, id: impl Into<String>) -> Result<()> {
    self
      .http
      .call_void("imConnector/removeBot", json!({ "id": id.into() }))
      .await
  }

  /// Inspect one IM bot's platform permissions and readiness status (`imConnector/check`).
  pub async fn check_im_bot(&self, id: impl Into<String>) -> Result<ImBotReadinessView> {
    self
      .http
      .call("imConnector/check", json!({ "id": id.into() }))
      .await
  }

  // -------------------------------------------------------------------------
  // Session Auto-Resume & Reasoning Translation (`sessionAutoResume/*`, `cotTranslation/*`)
  // -------------------------------------------------------------------------

  /// Stream interrupted-session recovery candidates and unclosed earlier run reports (`sessionAutoResume/watch`).
  pub async fn watch_session_auto_resume(&self) -> Result<LogicalStream<SessionAutoResumeView>> {
    let (stream, _uplink) = self
      .mux
      .open_stream("sessionAutoResume/watch", json!({}))
      .await?;
    Ok(stream)
  }

  /// Apply one user recovery decision (`sessionAutoResume/decide`).
  pub async fn decide_session_auto_resume(
    &self,
    decision: SessionAutoResumeDecision,
  ) -> Result<()> {
    self
      .http
      .call_void("sessionAutoResume/decide", json!({ "decision": decision }))
      .await
  }

  /// Read Host reasoning-translation limits and active preferences (`cotTranslation/limits`).
  pub async fn cot_translation_limits(&self) -> Result<CotTranslationSnapshot> {
    self.http.call("cotTranslation/limits", json!({})).await
  }

  /// Translate one displayed reasoning fragment via the selected Host provider (`cotTranslation/translate`).
  pub async fn translate_cot(&self, request: CotTranslationRequest) -> Result<String> {
    self
      .http
      .call("cotTranslation/translate", json!({ "request": request }))
      .await
  }

  // -------------------------------------------------------------------------
  // SSH Remote Execution Host (`execHostOption/*`)
  // -------------------------------------------------------------------------

  /// Read available SSH execution hosts and the session's active selection (`execHostOption/state`).
  pub async fn exec_host_state(
    &self,
    session_id: impl Into<String>,
  ) -> Result<ExecHostOptionState> {
    self
      .http
      .call("execHostOption/state", json!({ "sessionId": session_id.into() }))
      .await
  }

  /// List subdirectories on a remote SSH execution host (`execHostOption/listDirectories`).
  /// Passing `None` for `path` lists the execution host's home directory.
  pub async fn exec_host_list_directories(
    &self,
    handle: impl Into<String>,
    path: Option<&str>,
  ) -> Result<ExecHostOptionListing> {
    let mut args = Map::new();
    args.insert("handle".to_string(), Value::String(handle.into()));
    if let Some(p) = path {
      args.insert("path".to_string(), Value::String(p.to_string()));
    }
    self
      .http
      .call("execHostOption/listDirectories", Value::Object(args))
      .await
  }

  /// Bind a session's subsequent tool executions to a remote SSH host & directory (`execHostOption/setSelection`).
  pub async fn exec_host_set_selection(
    &self,
    session_id: impl Into<String>,
    handle: impl Into<String>,
    cwd: impl Into<String>,
  ) -> Result<ExecHostOptionSelection> {
    self
      .http
      .call(
        "execHostOption/setSelection",
        json!({
          "sessionId": session_id.into(),
          "handle": handle.into(),
          "cwd": cwd.into(),
        }),
      )
      .await
  }

  /// Return a session's subsequent tool executions to the local Host server (`execHostOption/clearSelection`).
  pub async fn exec_host_clear_selection(&self, session_id: impl Into<String>) -> Result<()> {
    self
      .http
      .call_void(
        "execHostOption/clearSelection",
        json!({ "sessionId": session_id.into() }),
      )
      .await
  }

  // -------------------------------------------------------------------------
  // Session Handoff & One-Time Mobile Pairing (`/api/handoff/*`)
  // -------------------------------------------------------------------------

  /// Publish a short-TTL handoff record (`POST /api/handoff/publish`) so phones signed in to the
  /// same server can take over the session without scanning a QR code.
  pub async fn publish_handoff(
    &self,
    request: &HandoffPublishRequest,
  ) -> Result<SessionHandoffRecord> {
    let url = self.config.path_url("/api/handoff/publish");
    let resp: HandoffPublishResponse = self.http.post_json(url, request).await?;
    Ok(resp.handoff)
  }

  /// Fetch active non-expired session handoffs (`GET /api/handoff/active`).
  pub async fn list_active_handoffs(&self) -> Result<Vec<SessionHandoffRecord>> {
    let url = self.config.path_url("/api/handoff/active");
    let resp: HandoffActiveResponse = self.http.get_json(url).await?;
    Ok(resp.handoffs)
  }

  /// Dismiss an active handoff record after takeover or cancellation (`DELETE /api/handoff/:id`).
  pub async fn dismiss_handoff(&self, id: &str) -> Result<bool> {
    let clean = id.trim();
    if clean.is_empty() || clean.contains('/') || clean.contains("..") {
      return Err(DshError::InvalidConfig("invalid handoff id".to_string()));
    }
    let url = self.config.path_url(&format!("/api/handoff/{clean}"));
    let resp: HandoffDismissResponse = self.http.delete_json(url, &json!({})).await?;
    Ok(resp.deleted)
  }

  /// Mint a short-TTL (default 60s) single-use mobile pairing code (`POST /api/handoff/pair-code`).
  pub async fn create_pair_code(&self, request: &PairCodeRequest) -> Result<PairCodeResponse> {
    let url = self.config.path_url("/api/handoff/pair-code");
    self.http.post_json(url, request).await
  }

  // -------------------------------------------------------------------------
  // Desktop Bridge Discovery (`/api/bridge/nodes`)
  // -------------------------------------------------------------------------

  /// List online Desktop nodes currently bridged to this relay server (`GET /api/bridge/nodes`).
  pub async fn list_bridge_nodes(&self) -> Result<Vec<BridgeNodeInfo>> {
    let url = self.config.path_url("/api/bridge/nodes");
    let resp: BridgeNodesResponse = self.http.get_json(url).await?;
    Ok(resp.nodes)
  }
}

/// Redeem a 60s single-use pairing code anonymously against `server_url` (`POST /api/handoff/redeem`)
/// to receive a revocable per-device Bearer token and any linked session handoff metadata.
pub async fn redeem_pair_code(
  server_url: &str,
  code: &str,
  device_label: Option<&str>,
  bypass_proxy: bool,
) -> Result<PairRedeemResponse> {
  let cfg = ConnectionConfig::new(server_url, None)?;
  let url = cfg.path_url("/api/handoff/redeem");
  #[cfg(not(target_arch = "wasm32"))]
  let http = {
    let mut builder = reqwest::Client::builder();
    if bypass_proxy {
      builder = builder.no_proxy();
    }
    builder
      .build()
      .map_err(|err| DshError::Transport(format!("failed to build HTTP client: {err}")))?
  };
  #[cfg(target_arch = "wasm32")]
  let http = {
    let _ = bypass_proxy;
    reqwest::Client::new()
  };

  let body = PairRedeemRequest {
    code: code.trim().to_string(),
    device_label: device_label
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .map(str::to_string),
  };
  let resp = http
    .post(url.clone())
    .header(reqwest::header::CONTENT_TYPE, "application/json")
    .json(&body)
    .send()
    .await
    .map_err(|err| DshError::Transport(format!("POST {url} failed: {err}")))?;
  let status = resp.status().as_u16();
  let text = resp
    .text()
    .await
    .map_err(|err| DshError::Transport(format!("reading /api/handoff/redeem body failed: {err}")))?;
  if status == 200 {
    serde_json::from_str(&text)
      .map_err(|err| DshError::Protocol(format!("invalid JSON for /api/handoff/redeem: {err}")))
  } else {
    let friendly = serde_json::from_str::<Value>(&text)
      .ok()
      .and_then(|v| v.get("error").and_then(Value::as_str).map(String::from))
      .unwrap_or(text);
    Err(DshError::HttpStatus {
      status,
      path: "/api/handoff/redeem".to_string(),
      body: friendly,
    })
  }
}
