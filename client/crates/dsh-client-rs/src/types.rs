use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

// ---------------------------------------------------------------------------
// Health
// ---------------------------------------------------------------------------

/// Response from `GET /healthz` (`api-server-runtime`).
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct HealthStatus {
  pub ok: bool,
  pub ready: bool,
  #[serde(default)]
  pub mode: Option<String>,
}

// ---------------------------------------------------------------------------
// LLM Content Blocks & Streaming Chunks (merge-extensible)
// ---------------------------------------------------------------------------

/// Token accounting reported on `assistant/message` or `usage` stream chunks.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenUsage {
  pub input_tokens: u64,
  pub output_tokens: u64,
  #[serde(default)]
  pub total_tokens: Option<u64>,
  #[serde(default)]
  pub cache_read_tokens: Option<u64>,
  #[serde(default)]
  pub cache_write_tokens: Option<u64>,
  #[serde(default)]
  pub reasoning_tokens: Option<u64>,
}

/// Known canonical `ContentBlock` variants (`packages/llm/llm/src/types.ts`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum KnownContentBlock {
  Text {
    text: String,
  },
  Reasoning {
    text: String,
  },
  ToolCall {
    id: String,
    name: String,
    arguments: String,
  },
  Image {
    attachment: Value,
    #[serde(default)]
    offloaded: Option<bool>,
  },
  File {
    attachment: Value,
  },
  ToolAddition {
    #[serde(rename = "toolName")]
    tool_name: String,
  },
  ToolRemoval {
    #[serde(rename = "toolName")]
    tool_name: String,
  },
}

/// Merge-extensible message content block; unknown plugin blocks fall through to `Unknown`.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(untagged)]
pub enum ContentBlock {
  Known(KnownContentBlock),
  Unknown(Value),
}

/// Known `StreamChunk` variants inside `SessionAssistantStreamFrame::Chunk`.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum KnownStreamChunk {
  BlockStart {
    index: usize,
    #[serde(rename = "blockType")]
    block_type: String,
  },
  TextDelta {
    index: usize,
    text: String,
  },
  ReasoningDelta {
    index: usize,
    text: String,
  },
  ToolCallDelta {
    index: usize,
    id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(rename = "argumentsDelta")]
    arguments_delta: String,
  },
  BlockEnd {
    index: usize,
    block: ContentBlock,
  },
  Usage {
    usage: TokenUsage,
  },
  Finish {
    reason: Value,
    #[serde(default, rename = "replayState")]
    replay_state: Option<Value>,
  },
}

/// Merge-extensible LLM stream chunk.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(untagged)]
pub enum StreamChunk {
  Known(KnownStreamChunk),
  Unknown(Value),
}

// ---------------------------------------------------------------------------
// Session namespace (`packages/api/session-controller/src/types.ts`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionProjectionHints {
  pub kind: String,
  pub as_of_seq: u64,
  #[serde(default)]
  pub values: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionProjectionBaseline {
  pub as_of_seq: u64,
  #[serde(default)]
  pub values: BTreeMap<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSummary {
  pub agent_available: bool,
  #[serde(default)]
  pub format_status: Option<String>,
  pub session_id: String,
  pub updated_at: u64,
  pub running: bool,
  pub blank: bool,
  #[serde(default)]
  pub parent_session_id: Option<String>,
  #[serde(default)]
  pub origin: Option<Value>,
  #[serde(default)]
  pub cwd: Option<String>,
  #[serde(default)]
  pub projections: Option<SessionProjectionHints>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionListRequest {
  #[serde(skip_serializing_if = "Option::is_none")]
  pub cursor: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SessionListValue {
  pub items: Vec<SessionSummary>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSearchRequest {
  pub query: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSearchItem {
  pub session_id: String,
  pub snippet: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSearchValue {
  pub items: Vec<SessionSearchItem>,
  pub has_more: bool,
}

/// Whole-log turn/step counts and LLM/tool/TTFT/decode timings (`sessionStats` projection).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SessionStatsProjection {
  pub turns: u64,
  pub steps: u64,
  pub llm_ms: u64,
  pub tool_ms: u64,
  pub ttft_ms: u64,
  pub ttft_steps: u64,
  pub decode_ms: u64,
  pub decode_tokens: u64,
}

/// One started turn's outline entry (`turnOutline` projection).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TurnOutlineEntry {
  pub turn: u64,
  pub seq: u64,
  pub prompt: String,
  pub response: String,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionCreateRequest {
  #[serde(skip_serializing_if = "Option::is_none")]
  pub workspace_id: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub cwd: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub session_id: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub agent_preset: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionCreateValue {
  pub session_id: String,
  #[serde(default)]
  pub agent_preset: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelSelection {
  pub provider: String,
  pub model: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub reasoning_effort: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSelectModelRequest {
  pub session_id: String,
  pub provider: String,
  pub model: String,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub reasoning_effort: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SessionSelectModelValue {
  pub selected: ModelSelection,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SessionRenameValue {
  pub title: String,
  pub seq: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionForkRequest {
  pub session_id: String,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub at_seq: Option<u64>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub allow_migration: Option<bool>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub origin: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionForkValue {
  pub session_id: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum PromptMode {
  Queue,
  Steer,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum PromptContentPart {
  Text {
    text: String,
  },
  Image {
    #[serde(rename = "mediaType")]
    media_type: String,
    data: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
  },
  File {
    #[serde(rename = "receiptId")]
    receipt_id: String,
  },
}

impl PromptContentPart {
  pub fn text(text: impl Into<String>) -> Self {
    Self::Text { text: text.into() }
  }

  pub fn file(receipt_id: impl Into<String>) -> Self {
    Self::File {
      receipt_id: receipt_id.into(),
    }
  }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionPromptRequest {
  pub request_id: String,
  pub session_id: String,
  pub mode: PromptMode,
  pub content: Vec<PromptContentPart>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub client_time_zone: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct AcceptedValue {
  pub accepted: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum QueueAction {
  Edit { content: Vec<TextPart> },
  Remove,
  Steer,
}

#[derive(Debug, Clone, Serialize)]
pub struct TextPart {
  #[serde(rename = "type")]
  pub kind: &'static str,
  pub text: String,
}

impl TextPart {
  pub fn new(text: impl Into<String>) -> Self {
    Self {
      kind: "text",
      text: text.into(),
    }
  }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum SessionAddress {
  Session {
    #[serde(rename = "sessionId")]
    session_id: String,
  },
  Subagent {
    #[serde(rename = "parentSessionId")]
    parent_session_id: String,
    #[serde(rename = "childSessionId")]
    child_session_id: String,
    mode: String,
  },
}

impl SessionAddress {
  pub fn session(session_id: impl Into<String>) -> Self {
    Self::Session {
      session_id: session_id.into(),
    }
  }

  pub fn subagent(
    parent_session_id: impl Into<String>,
    child_session_id: impl Into<String>,
    mode: impl Into<String>,
  ) -> Self {
    Self::Subagent {
      parent_session_id: parent_session_id.into(),
      child_session_id: child_session_id.into(),
      mode: mode.into(),
    }
  }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionWireHeader {
  pub version: u32,
  pub id: String,
  pub created_at: u64,
  #[serde(default)]
  pub cwd: Option<String>,
  #[serde(default)]
  pub parent_session: Option<String>,
  pub is_seeded: bool,
  #[serde(default)]
  pub origin: Option<Value>,
  #[serde(default)]
  pub delegation_depth: Option<u32>,
  #[serde(default)]
  pub agent_preset: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionWireEvent {
  #[serde(rename = "type")]
  pub kind: String,
  pub seq: u64,
  pub time: u64,
  pub data: Value,
  #[serde(default)]
  pub ignorable: Option<bool>,
  #[serde(default)]
  pub source_event_seqs: Option<Value>,
  #[serde(default)]
  pub surface_op: Option<Value>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SessionEventEntry {
  #[serde(rename = "type")]
  pub kind: String,
  pub event: SessionWireEvent,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionTurnWindow {
  pub min_messages: u32,
  pub min_turns: u32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionPageRequest {
  pub address: SessionAddress,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub through_seq: Option<u64>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub before_seq: Option<u64>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub max_messages: Option<u32>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub turn_window: Option<SessionTurnWindow>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionEventsPage {
  pub records: Vec<SessionEventEntry>,
  pub has_more: bool,
  pub cursor: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionFollowRequest {
  pub address: SessionAddress,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub max_messages: Option<u32>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub turn_window: Option<SessionTurnWindow>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub activate: Option<bool>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub assistant_stream: Option<bool>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionAssistantStreamAttempt {
  pub attempt_id: String,
  pub started_after_seq: u64,
  pub turn: u64,
  pub step: u64,
  pub next_index: u64,
  #[serde(default)]
  pub stream: Vec<Value>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionAssistantStreamBaseline {
  pub revision: u64,
  #[serde(default)]
  pub active_attempt: Option<SessionAssistantStreamAttempt>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum SessionAssistantEndOutcome {
  Committed {
    #[serde(rename = "eventType")]
    event_type: String,
    seq: u64,
  },
  Abandoned,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum SessionAssistantStreamFrame {
  Start {
    #[serde(rename = "attemptId")]
    attempt_id: String,
    revision: u64,
    #[serde(rename = "startedAfterSeq")]
    started_after_seq: u64,
    turn: u64,
    step: u64,
  },
  Chunk {
    #[serde(rename = "attemptId")]
    attempt_id: String,
    revision: u64,
    index: u64,
    time: u64,
    chunk: StreamChunk,
  },
  End {
    #[serde(rename = "attemptId")]
    attempt_id: String,
    revision: u64,
    index: u64,
    outcome: SessionAssistantEndOutcome,
  },
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum SessionFollowFrame {
  Snapshot {
    header: SessionWireHeader,
    cursor: u64,
    records: Vec<SessionEventEntry>,
    #[serde(rename = "hasMore")]
    has_more: bool,
    projections: SessionProjectionBaseline,
    #[serde(default, rename = "assistantStream")]
    assistant_stream: Option<SessionAssistantStreamBaseline>,
  },
  Event {
    event: SessionWireEvent,
  },
  AssistantStream {
    frame: SessionAssistantStreamFrame,
  },
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SessionControlBaseline {
  #[serde(default)]
  pub projections: BTreeMap<String, SessionProjectionBaseline>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SessionProjectionChangeItem {
  pub key: String,
  pub val: Value,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum SessionControlFrame {
  Baseline {
    value: SessionControlBaseline,
  },
  Projection {
    #[serde(rename = "sessionId")]
    session_id: String,
    seq: u64,
    changes: Vec<SessionProjectionChangeItem>,
  },
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionQueuedItem {
  pub id: String,
  pub placement: String,
  #[serde(default)]
  pub rpc_id: Option<String>,
  #[serde(default)]
  pub content: Vec<Value>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionState {
  pub cursor: u64,
  pub active: bool,
  pub running: bool,
  #[serde(default)]
  pub queue: Option<Vec<SessionQueuedItem>>,
  #[serde(default)]
  pub pending_input: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionWaitRequest {
  pub session_id: String,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub timeout_ms: Option<u64>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub after_seq: Option<u64>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub max_messages: Option<u32>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SessionWaitOutput {
  pub records: Vec<SessionEventEntry>,
  pub truncated: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SessionWaitValue {
  pub reason: String,
  pub state: SessionState,
  pub output: SessionWaitOutput,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum SessionEventFrame {
  Ready,
  Event { event: SessionWireEvent },
}

// ---------------------------------------------------------------------------
// Skills namespace (`packages/api/session-controller/src/skill-catalog.ts`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillEntry {
  #[serde(default)]
  pub path: Option<String>,
  pub name: String,
  pub description: String,
  #[serde(default)]
  pub when_to_use: Option<String>,
  pub model_invocable: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SkillListValue {
  pub skills: Vec<SkillEntry>,
}

// ---------------------------------------------------------------------------
// Workspace & DirectoryPicker namespaces
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceView {
  pub workspace_id: String,
  pub path: String,
  pub title: String,
  pub session_ids: Vec<String>,
  pub created_at: String,
  pub updated_at: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceBaseline {
  pub items: Vec<WorkspaceView>,
  pub archived_session_ids: Vec<String>,
  pub pinned_session_ids: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum WorkspaceFollowFrame {
  Baseline {
    value: WorkspaceBaseline,
  },
  Replace {
    value: WorkspaceBaseline,
  },
  Upsert {
    workspace: WorkspaceView,
  },
  Remove {
    #[serde(rename = "workspaceId")]
    workspace_id: String,
  },
  Order {
    #[serde(rename = "workspaceIds")]
    workspace_ids: Vec<String>,
  },
  Archived {
    #[serde(rename = "archivedSessionIds")]
    archived_session_ids: Vec<String>,
  },
  Pinned {
    #[serde(rename = "pinnedSessionIds")]
    pinned_session_ids: Vec<String>,
  },
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct WorkspaceCreateValue {
  pub workspace: WorkspaceView,
  pub created: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct WorkspaceValue {
  pub workspace: WorkspaceView,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct WorkspaceDeleteValue {
  pub deleted: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceArchiveValue {
  pub archived_session_ids: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspacePinValue {
  pub pinned_session_ids: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DirectoryEntry {
  pub name: String,
  pub path: String,
  pub hidden: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DirectoryListing {
  pub path: String,
  pub home: String,
  pub crumbs: Vec<DirectoryEntry>,
  pub entries: Vec<DirectoryEntry>,
  pub truncated: bool,
}

// ---------------------------------------------------------------------------
// WorkspaceFiles namespace (`packages/api/workspace-files/src/types.ts`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceFileStat {
  pub absolute_path: String,
  pub version: String,
  #[serde(default)]
  pub bytes: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct WorkspaceFileRange {
  #[serde(skip_serializing_if = "Option::is_none")]
  pub offset: Option<u64>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub limit: Option<u64>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceFileText {
  pub absolute_path: String,
  pub version: String,
  #[serde(default)]
  pub bytes: Option<u64>,
  pub offset: u64,
  pub text: String,
  pub lines: u64,
  pub eof: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct WorkspaceByteRange {
  #[serde(skip_serializing_if = "Option::is_none")]
  pub offset: Option<u64>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub length: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceByteReadOptions {
  #[serde(skip_serializing_if = "Option::is_none")]
  pub range: Option<WorkspaceByteRange>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub base_file: Option<String>,
}

/// Decoded binary file response after splicing the `bytes-0` multipart attachment.
#[derive(Debug, Clone)]
pub struct WorkspaceFileBytes {
  pub absolute_path: String,
  pub version: String,
  pub bytes: Option<u64>,
  pub offset: u64,
  pub data: Vec<u8>,
  pub eof: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct WorkspaceDirectoryEntry {
  pub name: String,
  #[serde(rename = "type")]
  pub entry_type: String,
  #[serde(default)]
  pub size: Option<u64>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct WorkspaceDirectoryListing {
  pub path: String,
  pub entries: Vec<WorkspaceDirectoryEntry>,
  pub truncated: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceFileSearchRequest {
  pub query: String,
  pub excluded_paths: Vec<String>,
  pub include_hidden: bool,
  pub respect_gitignore: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct WorkspaceFileSearchMatch {
  pub path: String,
  #[serde(rename = "type")]
  pub entry_type: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct WorkspaceFileSearchResult {
  pub matches: Vec<WorkspaceFileSearchMatch>,
  pub truncated: bool,
  pub incomplete: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(untagged)]
pub enum WorkspaceFileChange {
  Present {
    #[serde(rename = "absolutePath")]
    absolute_path: String,
    version: String,
  },
  Absent {
    #[serde(rename = "absolutePath")]
    absolute_path: String,
    absent: bool,
  },
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum WorkspaceFileWatchFrame {
  Ready,
  Change { change: WorkspaceFileChange },
}

// ---------------------------------------------------------------------------
// File Uploads (`POST /api/session/uploadFileBinary`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadReceipt {
  pub receipt_id: String,
  #[serde(default)]
  pub file: Option<Value>,
  #[serde(default)]
  pub image: Option<Value>,
}

// ---------------------------------------------------------------------------
// Settings, Models, Agent Presets
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct SettingsSecretView {
  #[serde(default)]
  pub path: Vec<String>,
  #[serde(default)]
  pub set: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsNamespaceView {
  #[serde(default)]
  pub auto_generate: bool,
  pub ns: String,
  #[serde(default)]
  pub schema: Value,
  #[serde(default)]
  pub value: Value,
  #[serde(default)]
  pub base: Option<Value>,
  #[serde(default)]
  pub user: Option<Value>,
  #[serde(default)]
  pub applies: Option<String>,
  #[serde(default)]
  pub secrets: Vec<SettingsSecretView>,
  #[serde(default)]
  pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsDescribeValue {
  pub writable: bool,
  pub has_document: bool,
  #[serde(default)]
  pub namespaces: Vec<SettingsNamespaceView>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ModelReasoningEffort {
  pub id: String,
  pub name: String,
  #[serde(default)]
  pub description: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelReasoning {
  pub efforts: Vec<ModelReasoningEffort>,
  #[serde(default)]
  pub default_effort: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ModelCatalogModel {
  pub id: String,
  pub name: String,
  #[serde(default)]
  pub description: Option<String>,
  #[serde(default)]
  pub reasoning: Option<ModelReasoning>,
  #[serde(default)]
  pub badge: Option<Value>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ModelProviderGroup {
  pub id: String,
  pub name: String,
  pub models: Vec<ModelCatalogModel>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ModelCatalogFailure {
  pub id: String,
  pub name: String,
  pub message: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelCatalog {
  pub default: ModelSelection,
  #[serde(default)]
  pub routable_providers: Vec<String>,
  #[serde(default)]
  pub groups: Vec<ModelProviderGroup>,
  #[serde(default)]
  pub failures: Vec<ModelCatalogFailure>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentPresetRow {
  pub id: String,
  pub is_default: bool,
  #[serde(default)]
  pub name: Option<String>,
  #[serde(default)]
  pub description: Option<String>,
  #[serde(default)]
  pub broken: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct AgentPresetRoster {
  pub presets: Vec<AgentPresetRow>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentPresetDocument {
  pub agent_preset: String,
  pub content: String,
  #[serde(default)]
  pub name: Option<String>,
  #[serde(default)]
  pub description: Option<String>,
}

// ---------------------------------------------------------------------------
// Plugins & MCP (`pluginInventory`, `pluginManager`, `mcpManager`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginInventoryEntry {
  pub entry_id: String,
  pub module_name: String,
  #[serde(default)]
  pub meta: Option<Value>,
  pub enabled: bool,
  #[serde(default)]
  pub fiber_phase: Option<String>,
  #[serde(default)]
  pub diagnostic: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginInventorySnapshot {
  #[serde(default)]
  pub management_available: Option<bool>,
  pub entries: Vec<PluginInventoryEntry>,
  #[serde(default)]
  pub agent_presets: Option<Vec<Value>>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BundleRowInfo {
  pub row_id: String,
  pub module_name: String,
  #[serde(default)]
  pub meta: Option<Value>,
  #[serde(default)]
  pub entry_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BundleInfo {
  pub name: String,
  pub official: bool,
  pub availability: String,
  #[serde(default)]
  pub version: Option<String>,
  #[serde(default)]
  pub meta: Option<Value>,
  #[serde(default)]
  pub description: Option<String>,
  #[serde(default)]
  pub listed_by_default: Option<bool>,
  pub enabled: bool,
  pub installed: bool,
  #[serde(default)]
  pub source: Option<String>,
  pub optional: bool,
  pub removable: bool,
  #[serde(default)]
  pub update: Option<String>,
  #[serde(default)]
  pub read_only_reason: Option<String>,
  #[serde(default)]
  pub error: Option<Value>,
  #[serde(default)]
  pub rows: Vec<BundleRowInfo>,
  #[serde(default)]
  pub overrides: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallBundleOptions {
  #[serde(skip_serializing_if = "Option::is_none")]
  pub enabled: Option<bool>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub save_exact: Option<bool>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub request_id: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub approved_builds: Option<Vec<String>>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub registry: Option<Option<String>>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeResult {
  pub changed: bool,
  pub application: String,
  #[serde(default)]
  pub restart_reason: Option<String>,
  pub stage: String,
  pub target: String,
  #[serde(default)]
  pub enabled: Option<bool>,
  #[serde(default)]
  pub error: Option<Value>,
  #[serde(default)]
  pub warnings: Option<Vec<String>>,
  #[serde(default)]
  pub package_result: Option<Value>,
  #[serde(default)]
  pub bundle: Option<String>,
  #[serde(default)]
  pub version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct McpManagedServerView {
  #[serde(default)]
  pub authorization: Option<Value>,
  pub name: String,
  pub configured: bool,
  pub status: Value,
}

// ---------------------------------------------------------------------------
// Interactive Waterfalls (`approval/request`, `user-questions/request`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum ApprovalOutcome {
  AllowedOnce,
  Rejected,
  Cancelled,
  Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalRequestPayload {
  pub tool_name: String,
  #[serde(default)]
  pub call_id: Option<String>,
  #[serde(default)]
  pub reason: Option<String>,
  #[serde(default)]
  pub display_reason: Option<BTreeMap<String, String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct AskUserQuestionOption {
  pub label: String,
  #[serde(default)]
  pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AskUserQuestionItem {
  pub id: String,
  pub question: String,
  #[serde(default)]
  pub detail: Option<String>,
  #[serde(default)]
  pub header: Option<String>,
  #[serde(default)]
  pub options: Option<Vec<AskUserQuestionOption>>,
  #[serde(default)]
  pub multi_select: Option<bool>,
  #[serde(default)]
  pub intent: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AskUserQuestionWait {
  pub call_id: String,
  #[serde(default)]
  pub timed: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
pub struct AskUserQuestionRequestPayload {
  pub questions: Vec<AskUserQuestionItem>,
  #[serde(default)]
  pub wait: Option<AskUserQuestionWait>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct AskUserQuestionAnswerItem {
  pub id: String,
  pub selected: Vec<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub custom: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct AskUserQuestionAnswer {
  pub answers: Vec<AskUserQuestionAnswerItem>,
}

// ---------------------------------------------------------------------------
// Terminal & Job namespaces
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct TerminalShell {
  pub path: String,
  pub args: Vec<String>,
  pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebTerminalInfo {
  pub id: String,
  pub title: String,
  pub shell: TerminalShell,
  pub cwd: String,
  pub cols: u16,
  pub rows: u16,
  pub state: String,
  #[serde(default)]
  pub exit_code: Option<i32>,
  #[serde(default)]
  pub error: Option<String>,
  pub origin: String,
  pub control: String,
  #[serde(default)]
  pub agent_released: Option<bool>,
  #[serde(default)]
  pub sandbox_mode: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalCreateRequest {
  #[serde(skip_serializing_if = "Option::is_none")]
  pub shell_path: Option<String>,
  pub id: String,
  pub cols: u16,
  pub rows: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum TerminalInput {
  Write {
    sequence: u64,
    data: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    typed: Option<bool>,
  },
  Resize {
    sequence: u64,
    cols: u16,
    rows: u16,
  },
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum TerminalFrame {
  Snapshot {
    sequence: u64,
    screen: String,
    info: WebTerminalInfo,
    writable: bool,
    #[serde(default, rename = "inputWindow")]
    input_window: Option<Value>,
  },
  Output {
    sequence: u64,
    data: String,
  },
  State {
    info: WebTerminalInfo,
    writable: bool,
  },
  Ack {
    sequence: u64,
    #[serde(default)]
    refusal: Option<String>,
  },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JobOutputMeta {
  #[serde(default)]
  pub total: u64,
  #[serde(default)]
  pub earliest: u64,
  #[serde(default)]
  pub spill_paths: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JobView {
  pub id: String,
  pub kind: String,
  pub label: String,
  #[serde(default)]
  pub owner: Option<String>,
  #[serde(default)]
  pub output_limit_bytes: Option<u64>,
  pub status: String,
  #[serde(default)]
  pub progress: Option<String>,
  #[serde(default)]
  pub detail: Option<String>,
  #[serde(default)]
  pub exit_code: Option<i32>,
  #[serde(default)]
  pub started_at: u64,
  #[serde(default)]
  pub finished_at: Option<u64>,
  #[serde(default)]
  pub output: JobOutputMeta,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JobChunk {
  #[serde(default)]
  pub at: u64,
  #[serde(default)]
  pub text: String,
  #[serde(default)]
  pub channel: Option<String>,
  #[serde(default)]
  pub gap_before: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct JobListFrame {
  #[serde(rename = "type")]
  pub kind: String,
  #[serde(default)]
  pub jobs: Vec<JobView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum JobFollowFrame {
  Opened {
    job: JobView,
    from: u64,
  },
  Output {
    #[serde(default)]
    chunks: Vec<JobChunk>,
    next: u64,
    #[serde(default)]
    lossy: Option<bool>,
  },
  Status {
    job: JobView,
  },
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct JobKillValue {
  pub outcome: String,
}

// ---------------------------------------------------------------------------
// Permission Presets (`packages/interaction/permission-presets/src/types.ts`)
// ---------------------------------------------------------------------------

/// One selectable permission preset or the derived `custom` state.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PresetOption {
  pub value: String,
  pub name: String,
  #[serde(default)]
  pub description: Option<String>,
}

/// Process-level permission preset catalog returned by `permissionPresets/catalog`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionCatalog {
  #[serde(default)]
  pub options: Vec<PresetOption>,
  #[serde(default)]
  pub default_options: Vec<PresetOption>,
  pub default_preset: String,
}

/// Session `permissions` projection and return value of `permissionPresets/set`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionSelection {
  pub current_value: String,
}

/// Request payload for `permissionPresets/set`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionPresetSetRequest {
  pub session_id: String,
  pub preset: String,
}

// ---------------------------------------------------------------------------
// Session Inbox Projection & Log Export (`dsh-agent-loop/inbox`, `dsh-session-log-export`)
// ---------------------------------------------------------------------------

/// Wire message pending in `inbox` projection (`next-turn` or `next-step`).
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InboxWireMessage {
  pub id: String,
  #[serde(default)]
  pub content: Vec<Value>,
  #[serde(default)]
  pub source: Option<Value>,
}

/// Wire view of the `inbox` session projection.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
pub struct InboxWireState {
  #[serde(default, rename = "next-turn")]
  pub next_turn: Vec<InboxWireMessage>,
  #[serde(default, rename = "next-step")]
  pub next_step: Vec<InboxWireMessage>,
}

/// Downloaded Session ZIP archive returned by `GET /api/session.export`.
#[derive(Debug, Clone)]
pub struct ExportedSessionZip {
  pub filename: String,
  pub bytes: Vec<u8>,
}

// ---------------------------------------------------------------------------
// Slash Commands & Context References (`dsh-commands`, `dsh-file-reference`, `dsh-session-reference`)
// ---------------------------------------------------------------------------

/// Input metadata advertised by a slash command descriptor.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandInputDescriptor {
  pub hint: String,
  #[serde(default)]
  pub attachments: Option<bool>,
}

/// Immutable slash command descriptor returned by `commands/list`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandDescriptor {
  #[serde(default)]
  pub definition_id: Option<String>,
  pub name: String,
  pub description: String,
  #[serde(default)]
  pub input: Option<CommandInputDescriptor>,
}

/// Attachment forwarded alongside `commands/execute`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum CommandSubmitAttachment {
  File {
    #[serde(rename = "receiptId")]
    receipt_id: String,
  },
  Image {
    #[serde(rename = "mediaType")]
    media_type: String,
    data: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
  },
}

/// Normalized result returned inside `CommandExecution`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum CommandResult {
  Success {
    #[serde(default)]
    text: Option<String>,
    #[serde(default, rename = "sourceEventSeq")]
    source_event_seq: Option<u64>,
  },
  Error {
    text: String,
  },
}

/// Settled execution response returned by `commands/execute` (or `None` if unmatched).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandExecution {
  pub command_id: String,
  pub result: CommandResult,
}

/// Path-only file or directory candidate returned by `fileReferences/list`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileReferenceCandidate {
  pub path: String,
  pub kind: String,
}

/// Session reference completion candidate returned by `sessionReferenceResolver/candidates`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionReferenceMentionCandidate {
  pub session_id: String,
  pub label: String,
  #[serde(default)]
  pub display_title: Option<String>,
  #[serde(default)]
  pub cwd: Option<String>,
  pub same_workspace: bool,
  pub created_at: u64,
  pub mention: String,
}

// ---------------------------------------------------------------------------
// Workspace Changes & Deliverables (`dsh-workspace-changes`, `dsh-tool-present`)
// ---------------------------------------------------------------------------

/// One file changed during a top-level turn (`workspace-changes`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceChangedFile {
  pub path: String,
  pub display: String,
  pub added: u64,
  pub deleted: u64,
  #[serde(default)]
  pub binary: Option<bool>,
  #[serde(default)]
  pub oversized: Option<bool>,
}

/// Summary served by `GET /api/changes.summary`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceChangesSummary {
  pub turn: u64,
  pub cwd: String,
  #[serde(default)]
  pub files: Vec<WorkspaceChangedFile>,
  pub total: u64,
  pub added: u64,
  pub deleted: u64,
}

/// One unified-diff hunk with context lines (`+`, `-`, or space prefixed).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceDiffHunk {
  pub old_start: u64,
  pub old_lines: u64,
  pub new_start: u64,
  pub new_lines: u64,
  #[serde(default)]
  pub lines: Vec<String>,
}

/// Per-file comparison served by `GET /api/changes.diff`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum WorkspaceFileDiff {
  Text {
    path: String,
    display: String,
    before: bool,
    after: bool,
    #[serde(default)]
    hunks: Vec<WorkspaceDiffHunk>,
    #[serde(default)]
    coarse: bool,
  },
  Binary {
    path: String,
    display: String,
  },
  Oversized {
    path: String,
    display: String,
  },
}

/// One declared deliverable file in a `deliverables/presented` event.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PresentedFile {
  pub path: String,
  #[serde(default)]
  pub description: Option<String>,
}

// ---------------------------------------------------------------------------
// Plan Mode & Goal Domain (`dsh-plan-mode`, `dsh-goal`)
// ---------------------------------------------------------------------------

/// Wire view of the `plan` session projection (`packages/plan/plan-mode/src/index.ts`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanModeProjection {
  #[serde(default)]
  pub active: bool,
  #[serde(default)]
  pub pending: bool,
}

/// Compare-and-set goal identity passed to `goals/{edit,pause,resume,complete,clear}`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GoalRef {
  pub id: String,
  pub revision: u64,
}

/// Blocker explanation attached when a goal's phase is `blocked`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GoalBlockReason {
  pub code: String,
  pub message: String,
}

/// Durable snapshot of one goal.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GoalSnapshot {
  pub id: String,
  pub revision: u64,
  pub objective: String,
  pub phase: String,
  #[serde(default)]
  pub blocked_reason: Option<GoalBlockReason>,
  pub max_goal_rounds: u64,
}

/// Wire view of the `goal` session projection (`packages/goal/goal/src/types.ts`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GoalProjection {
  pub goal: GoalSnapshot,
  pub rounds_started: u64,
  pub created_at: u64,
  pub updated_at: u64,
}

/// Live goal view returned by `goals/{get,edit,pause,resume,complete}`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GoalView {
  pub id: String,
  pub revision: u64,
  pub objective: String,
  pub phase: String,
  #[serde(default)]
  pub blocked_reason: Option<GoalBlockReason>,
  pub max_goal_rounds: u64,
  pub rounds_started: u64,
  pub created_at: u64,
  pub updated_at: u64,
  pub activation: String,
}

impl GoalView {
  pub fn into_projection(self) -> GoalProjection {
    GoalProjection {
      goal: GoalSnapshot {
        id: self.id,
        revision: self.revision,
        objective: self.objective,
        phase: self.phase,
        blocked_reason: self.blocked_reason,
        max_goal_rounds: self.max_goal_rounds,
      },
      rounds_started: self.rounds_started,
      created_at: self.created_at,
      updated_at: self.updated_at,
    }
  }
}

/// Request payload for `goals/create`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateGoalRequest {
  pub objective: String,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub max_goal_rounds: Option<u64>,
}

/// Return value of `goals/create`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateGoalResult {
  #[serde(rename = "ref")]
  pub goal_ref: GoalRef,
}

/// Request payload for `goals/edit`.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EditGoalRequest {
  #[serde(skip_serializing_if = "Option::is_none")]
  pub objective: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub max_goal_rounds: Option<u64>,
}

// ---------------------------------------------------------------------------
// Credentials, LLM Providers, and Settings Path Mutations
// ---------------------------------------------------------------------------

/// Masked credential metadata returned by `credentials/describe` (full secrets never leave the Host).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CredentialInfo {
  pub configured: bool,
  #[serde(default)]
  pub source: Option<String>,
  pub writable: bool,
  #[serde(default)]
  pub masked: Option<String>,
}

/// Active LLM provider summary returned by `llm/listProviders`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LlmProviderInfo {
  pub id: String,
  pub name: String,
}

/// Native ambient auth capabilities reported for one configurable provider.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LlmNativeAuth {
  #[serde(default)]
  pub env: Vec<String>,
  #[serde(default)]
  pub oauth: bool,
}

/// Configurable LLM provider route returned by `llm/listConfigurableProviders`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LlmConfigurableProvider {
  pub provider: String,
  pub display_name: String,
  pub settings_ns: String,
  #[serde(default)]
  pub settings_path: Vec<String>,
  #[serde(default)]
  pub declared: Option<bool>,
  #[serde(default, rename = "defaultBaseURL")]
  pub default_base_url: Option<String>,
  #[serde(default, rename = "baseURLEnv")]
  pub base_url_env: Vec<String>,
  #[serde(default)]
  pub native_auth: Option<LlmNativeAuth>,
  #[serde(default)]
  pub error: Option<String>,
}

/// Request payload for `llm/discoverModels`.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LlmModelDiscoveryRequest {
  #[serde(skip_serializing_if = "Option::is_none")]
  pub provider: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none", rename = "baseURL")]
  pub base_url: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub api: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub api_key: Option<String>,
}

/// One model entry returned by `llm/discoverModels`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LlmDiscoveredModel {
  pub id: String,
  #[serde(default)]
  pub name: Option<String>,
  #[serde(default)]
  pub context_window: Option<u64>,
  #[serde(default)]
  pub max_tokens: Option<u64>,
  #[serde(default)]
  pub input_modalities: Vec<String>,
}

/// Path mutation operation accepted by `settings/mutate`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
pub enum SettingsPathOp {
  Set { path: Vec<String>, value: Value },
  Unset { path: Vec<String> },
}

// ---------------------------------------------------------------------------
// Profile Plugin Entries, Plugin Market, and Message Feedback
// ---------------------------------------------------------------------------

/// Typed projection of one entry returned by `pluginManager/listPlugins`.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginEntryInfo {
  pub entry_id: String,
  #[serde(default)]
  pub module_name: Option<String>,
  #[serde(default)]
  pub patch_id: Option<String>,
  #[serde(default)]
  pub enabled: bool,
  #[serde(default)]
  pub read_only_reason: Option<String>,
  #[serde(default)]
  pub fiber_phase: Option<String>,
}

/// Configured plugin market index summary returned by `pluginMarket/listIndexes`.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MarketIndexSummary {
  pub url: String,
  #[serde(default)]
  pub title: Option<Value>,
  #[serde(default)]
  pub description: Option<Value>,
  #[serde(default)]
  pub error: Option<String>,
}

/// Sort specification inside `MarketQuery`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum MarketSort {
  Index,
  Relevance,
  Published { direction: String },
}

/// Page search request for `pluginMarket/search`.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MarketQuery {
  #[serde(skip_serializing_if = "Option::is_none")]
  pub text: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub category: Option<String>,
  pub sort: MarketSort,
  pub offset: u64,
  pub limit: u64,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub refresh: Option<bool>,
}

/// Installation relation for one market plugin entry.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MarketInstallation {
  pub status: String,
  #[serde(default)]
  pub installed_version: Option<String>,
}

/// One listed version inside `MarketListingEntry`.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MarketListingVersion {
  pub version: String,
  #[serde(default)]
  pub install: Value,
  #[serde(default)]
  pub compatibility: Value,
  #[serde(default)]
  pub update: bool,
}

/// One plugin entry returned by `pluginMarket/search`.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MarketListingEntry {
  pub name: String,
  #[serde(default)]
  pub title: Option<Value>,
  #[serde(default)]
  pub description: Option<Value>,
  #[serde(default)]
  pub author: Option<Value>,
  #[serde(default)]
  pub versions: Vec<MarketListingVersion>,
  #[serde(default)]
  pub default_version: Option<String>,
  pub installation: MarketInstallation,
}

/// One search result page returned by `pluginMarket/search`.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MarketSearchResult {
  pub url: String,
  #[serde(default)]
  pub title: Value,
  #[serde(default)]
  pub description: Option<Value>,
  #[serde(default)]
  pub fetched_at: u64,
  #[serde(default)]
  pub entries: Vec<MarketListingEntry>,
  #[serde(default)]
  pub total: u64,
  #[serde(default)]
  pub next_offset: Option<u64>,
}

/// Markdown detail result returned by `pluginMarket/readEntryDetail`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "status", rename_all = "lowercase")]
pub enum PluginDetail {
  Found {
    origin: String,
    markdown: String,
    document: String,
  },
  None,
}

/// One message feedback record (`packages/feedback/message-feedback/src/types.ts`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageFeedbackItem {
  pub message_id: String,
  pub rating: String,
  #[serde(default)]
  pub note: Option<String>,
  #[serde(default)]
  pub category: Option<String>,
  pub version: String,
  pub created_at: u64,
  pub updated_at: u64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageFeedbackListValue {
  #[serde(default)]
  pub items: Vec<MessageFeedbackItem>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageFeedbackListResult {
  pub ok: bool,
  #[serde(default)]
  pub value: Option<MessageFeedbackListValue>,
  #[serde(default)]
  pub error: Option<Value>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageFeedbackPutRequest {
  pub session_id: String,
  pub message_id: String,
  pub rating: String,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub note: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub category: Option<String>,
  pub if_version: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageFeedbackPutResult {
  pub ok: bool,
  #[serde(default)]
  pub value: Option<MessageFeedbackItem>,
  #[serde(default)]
  pub error: Option<Value>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageFeedbackDeleteRequest {
  pub session_id: String,
  pub message_id: String,
  pub if_version: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageFeedbackDeleteResult {
  pub ok: bool,
  #[serde(default)]
  pub value: Option<Value>,
  #[serde(default)]
  pub error: Option<Value>,
}

// ---------------------------------------------------------------------------
// Scheduled Automation (`packages/schedule/schedule/src/types.ts`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleDeliveryLimits {
  pub new_session_interval_seconds: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleDailyInput {
  pub time: String,
  pub time_zone: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleWeeklyInput {
  pub time: String,
  pub time_zone: String,
  pub weekdays: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleCronInput {
  pub expression: String,
  pub time_zone: String,
}

/// Authoritative typed timing input accepted by `schedule/create` and `schedule/edit`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ScheduleTiming {
  After { after_seconds: u64 },
  At { at: String },
  Every { every_seconds: u64 },
  Daily { daily: ScheduleDailyInput },
  Weekly { weekly: ScheduleWeeklyInput },
  Cron { cron: ScheduleCronInput },
  Rrule { rrule: String },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleSessionCreateSpec {
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub cwd: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub agent_preset: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ScheduleTargetRequest {
  Session {
    #[serde(rename = "sessionId")]
    session_id: String,
  },
  NewOnce {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    create: Option<ScheduleSessionCreateSpec>,
  },
  New {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    create: Option<ScheduleSessionCreateSpec>,
  },
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleDeliveryReceipt {
  pub scheduled_at: String,
  pub delivered_at: String,
  pub message_id: String,
  pub target_session_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleDeliveryRecord {
  pub scheduled_at: String,
  pub delivered_at: String,
  pub message_id: String,
  pub target_session_id: String,
  #[serde(default)]
  pub prompt: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleCatalogEntry {
  pub id: String,
  pub kind: String,
  pub title: String,
  pub prompt: String,
  pub scheduled_at: String,
  pub status: String,
  pub target: Value,
  #[serde(default)]
  pub involved_session_ids: Vec<String>,
  #[serde(default)]
  pub created_at: Option<String>,
  #[serde(default)]
  pub updated_at: Option<String>,
  #[serde(default)]
  pub execution_active: Option<bool>,
  #[serde(default)]
  pub delivery_floor_ends_at: Option<String>,
  #[serde(default)]
  pub last_delivery: Option<ScheduleDeliveryReceipt>,
  #[serde(default)]
  pub after_seconds: Option<u64>,
  #[serde(default)]
  pub every_seconds: Option<u64>,
  #[serde(default)]
  pub time: Option<String>,
  #[serde(default)]
  pub time_zone: Option<String>,
  #[serde(default)]
  pub weekdays: Option<Vec<u8>>,
  #[serde(default)]
  pub expression: Option<String>,
  #[serde(default)]
  pub rrule: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleCreateRequest {
  pub title: String,
  pub prompt: String,
  pub timing: ScheduleTiming,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub target: Option<ScheduleTargetRequest>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleListRequest {
  #[serde(skip_serializing_if = "Option::is_none")]
  pub active: Option<bool>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub limit: Option<u32>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub offset: Option<u32>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleListResult {
  #[serde(default)]
  pub items: Vec<ScheduleCatalogEntry>,
  pub shown: u64,
  pub total: u64,
  pub limit: u64,
  pub offset: u64,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SchedulePatch {
  #[serde(skip_serializing_if = "Option::is_none")]
  pub title: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub prompt: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub timing: Option<ScheduleTiming>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub target: Option<ScheduleTargetRequest>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub active: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "action", rename_all = "lowercase")]
pub enum ScheduleEditRequest {
  Update {
    id: String,
    patch: SchedulePatch,
    #[serde(rename = "expectedUpdatedAt", skip_serializing_if = "Option::is_none")]
    expected_updated_at: Option<String>,
  },
  Delete {
    id: String,
    #[serde(rename = "expectedUpdatedAt", skip_serializing_if = "Option::is_none")]
    expected_updated_at: Option<String>,
  },
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleDeliveryHistoryRequest {
  pub id: String,
  pub limit: u32,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub before: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleDeliveryHistoryPage {
  pub id: String,
  #[serde(default)]
  pub records: Vec<ScheduleDeliveryRecord>,
  #[serde(default)]
  pub earlier_records_unavailable: bool,
  #[serde(default)]
  pub earlier_records_pruned: bool,
  #[serde(default)]
  pub next_before: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleDeleteInactiveResult {
  pub deleted: u64,
}

// ---------------------------------------------------------------------------
// Subagents & Agent Teams (`packages/subagent/subagent`, `packages/team/agent-team`)
// ---------------------------------------------------------------------------

/// Direct child row from the parent's `subagentCatalog` projection.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubagentCatalogEntry {
  pub id: String,
  pub created_at: u64,
  /// `"one-shot" | "continuable" | "external" | "unknown"`
  pub mode: String,
  #[serde(default)]
  pub label: Option<String>,
  #[serde(default)]
  pub name: Option<String>,
}

/// Active open turn bounds on `subagentTiming` projection.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubagentTimingActive {
  pub since: u64,
  pub through: u64,
}

/// Durable active-turn timing for a descriptor-backed child session.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubagentTimingProjection {
  #[serde(default)]
  pub settled_ms: u64,
  #[serde(default)]
  pub active: Option<SubagentTimingActive>,
  #[serde(default)]
  pub last_turn_completed: Option<bool>,
  #[serde(default)]
  pub last_turn_ended_at: Option<u64>,
}

/// Durable identity of a descriptor-backed subagent session (`subagent` projection).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubagentIdentityProjection {
  pub mode: String,
  #[serde(default)]
  pub label: Option<String>,
  pub seq: u64,
}

/// Follow-up prompt request addressed to a continuable subagent (`subagents/prompt`).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubagentPromptRequest {
  pub request_id: String,
  pub child_session_id: String,
  pub delivery: PromptMode,
  pub content: Vec<PromptContentPart>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub client_time_zone: Option<String>,
}

/// Receipt returned by `subagents/prompt`.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubagentPromptReceipt {
  pub message_id: String,
}

/// Receipt returned by `subagents/interruptByUser`.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubagentInterruptReceipt {
  pub accepted: bool,
}

/// Model override request for a continuable subagent (`subagents/selectModelByUser`).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubagentSelectModelRequest {
  pub child_session_id: String,
  pub provider: String,
  pub model: String,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub reasoning_effort: Option<String>,
}

/// Receipt returned by `subagents/selectModelByUser`.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubagentSelectModelReceipt {
  pub selected: ModelSelection,
}

/// One task entry in the `agentTeam` session projection.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamTaskView {
  pub id: String,
  pub revision: u64,
  pub subject: String,
  #[serde(default)]
  pub description: String,
  /// `"pending" | "in_progress" | "completed" | "deleted"`
  pub status: String,
  #[serde(default)]
  pub blocked_by: Vec<String>,
  #[serde(default)]
  pub write_scopes: Vec<String>,
  #[serde(default)]
  pub owner_id: Option<String>,
  #[serde(default)]
  pub owner_name: Option<String>,
  #[serde(default)]
  pub ready: bool,
  #[serde(default)]
  pub write_scope_warnings: Vec<String>,
}

/// Wire view of the `agentTeam` session projection.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TeamProjection {
  #[serde(default)]
  pub enabled: bool,
  #[serde(default)]
  pub tasks: Vec<TeamTaskView>,
  #[serde(default)]
  pub failure: Option<String>,
}

// ---------------------------------------------------------------------------
// Workspace Git Clone (`POST /api/workspace.clone`)
// ---------------------------------------------------------------------------

/// Authenticated request payload for `POST /api/workspace.clone`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceCloneRequest {
  pub url: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub parent_dir: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub directory_name: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub branch: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub depth: Option<u32>,
}

/// Successful response from `POST /api/workspace.clone`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceCloneResult {
  pub path: String,
  pub directory_name: String,
  pub url: String,
  #[serde(default)]
  pub branch: Option<String>,
  #[serde(default)]
  pub output: String,
}

// ---------------------------------------------------------------------------
// Rewind (`rewind/rewind`)
// ---------------------------------------------------------------------------

/// Request payload for `rewind/rewind` (`packages/experimental/client-ui-rewind/src/types.ts`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RewindRequest {
  pub session_id: String,
  pub retracted_user_message_id: String,
}

/// Response returned by `rewind/rewind`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RewindResponse {
  pub new_session_id: String,
  pub source_archived: bool,
}

// ---------------------------------------------------------------------------
// Sidechat (`sidechat/fork`, `sidechat/archiveUnused`)
// ---------------------------------------------------------------------------

/// Request payload for `sidechat/fork` (`packages/experimental/client-ui-sidechat/src/types.ts`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SidechatForkRequest {
  pub session_id: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub title_prefix: Option<String>,
}

/// Response value returned by `sidechat/fork`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidechatForkValue {
  pub session_id: String,
}

/// Request payload for `sidechat/archiveUnused`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SidechatArchiveUnusedRequest {
  pub session_id: String,
}

/// Response value returned by `sidechat/archiveUnused`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SidechatArchiveUnusedValue {
  pub archived: bool,
}

// ---------------------------------------------------------------------------
// Git Worktree Multi-Session Isolation (`@deepseek-ai/dsh-experimental-worktree`)
// ---------------------------------------------------------------------------

/// A Git worktree created by `WorktreeService` and recorded in `plugin:worktree/created`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatedWorktree {
  pub path: String,
  pub branch: String,
  pub base_commit: String,
  pub repository_root: String,
}

/// An existing Git worktree entered by a session (`plugin:worktree/entered`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EnteredWorktree {
  pub path: String,
  #[serde(default)]
  pub branch: Option<String>,
  pub repository_root: String,
}

/// One wire entry in the `worktree` session projection (`packages/experimental/worktree/src/projection.ts`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeCreation {
  pub worktree: CreatedWorktree,
  pub owned: bool,
}

// ---------------------------------------------------------------------------
// Read-only Ops & Security Status (`GET /api/ops/status`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpsServerRuntime {
  pub uptime_seconds: u64,
  pub node_version: String,
  pub platform: String,
  pub arch: String,
  pub memory_rss_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpsDiskStats {
  pub path: String,
  pub total_bytes: u64,
  pub free_bytes: u64,
  pub available_bytes: u64,
  pub used_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpsBackupSummary {
  pub filename: String,
  pub size_bytes: u64,
  pub mtime_ms: u64,
  pub has_sha256: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpsBackupStatus {
  pub count: usize,
  #[serde(default)]
  pub latest: Option<OpsBackupSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpsTokenItem {
  pub id: String,
  pub label: String,
  pub status: String,
  #[serde(default)]
  pub built_in: bool,
  #[serde(default)]
  pub created_at: Option<String>,
  #[serde(default)]
  pub revoked_at: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpsTokensStatus {
  pub total: usize,
  pub active: usize,
  pub revoked: usize,
  #[serde(default)]
  pub items: Vec<OpsTokenItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpsAuditItem {
  #[serde(default)]
  pub ts: String,
  pub event: String,
  pub outcome: String,
  #[serde(default)]
  pub token_id: Option<String>,
  #[serde(default)]
  pub method: Option<String>,
  #[serde(default)]
  pub path: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpsAuditStatus {
  pub recent_count: usize,
  #[serde(default)]
  pub recent: Vec<OpsAuditItem>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpsLspCapabilities {
  #[serde(default)]
  pub enabled: bool,
  #[serde(default)]
  pub rust_analyzer: bool,
  #[serde(default)]
  pub typescript: bool,
  #[serde(default)]
  pub pyright: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpsBrowserCapabilities {
  #[serde(default)]
  pub enabled: bool,
  #[serde(default)]
  pub chromium_available: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpsImCapabilities {
  #[serde(default)]
  pub overlay_enabled: bool,
  #[serde(default)]
  pub telegram_configured: bool,
  #[serde(default)]
  pub qq_enabled: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpsToolchainCapabilities {
  #[serde(default)]
  pub rustc: bool,
  #[serde(default)]
  pub cargo: bool,
  #[serde(default)]
  pub python3: bool,
  #[serde(default)]
  pub ruff: bool,
  #[serde(default)]
  pub typescript: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpsCapabilitiesStatus {
  #[serde(default)]
  pub lsp: OpsLspCapabilities,
  #[serde(default)]
  pub browser_use: OpsBrowserCapabilities,
  #[serde(default)]
  pub im_connector: OpsImCapabilities,
  #[serde(default)]
  pub toolchains: OpsToolchainCapabilities,
}

/// Strictly read-only ops & security snapshot returned by `GET /api/ops/status`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpsStatusResponse {
  pub generated_at: String,
  pub read_only: bool,
  pub server: OpsServerRuntime,
  #[serde(default)]
  pub data_disk: Option<OpsDiskStats>,
  #[serde(default)]
  pub workspaces_disk: Option<OpsDiskStats>,
  #[serde(default)]
  pub backups: OpsBackupStatus,
  #[serde(default)]
  pub tokens: OpsTokensStatus,
  #[serde(default)]
  pub audit: OpsAuditStatus,
  #[serde(default)]
  pub capabilities: Option<OpsCapabilitiesStatus>,
}

// ---------------------------------------------------------------------------
// Background Webhook & Web Push Notification Relay (`/api/notifications/*`, `/api/push/*`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationEventsConfig {
  #[serde(default = "default_true_bool")]
  pub approval: bool,
  #[serde(default = "default_true_bool")]
  pub questions: bool,
  #[serde(default = "default_true_bool")]
  pub long_turn: bool,
  #[serde(default = "default_true_bool")]
  pub schedule: bool,
}

fn default_true_bool() -> bool {
  true
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebhookChannelView {
  pub id: String,
  pub name: String,
  pub kind: String,
  pub enabled: bool,
  pub url: String,
  #[serde(default)]
  pub chat_id: String,
  #[serde(default)]
  pub secret_set: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebhookChannelInput {
  pub id: String,
  pub name: String,
  pub kind: String,
  pub enabled: bool,
  pub url: String,
  #[serde(default)]
  pub chat_id: String,
  #[serde(default, skip_serializing_if = "String::is_empty")]
  pub secret: String,
  #[serde(default, skip_serializing_if = "is_false")]
  pub clear_secret: bool,
}

fn is_false(b: &bool) -> bool {
  !*b
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationConfigView {
  #[serde(default)]
  pub version: u32,
  #[serde(default = "default_true_bool")]
  pub enabled: bool,
  #[serde(default)]
  pub min_turn_seconds: u32,
  #[serde(default)]
  pub events: NotificationEventsConfig,
  #[serde(default)]
  pub webhooks: Vec<WebhookChannelView>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationConfigUpdate {
  pub enabled: bool,
  pub min_turn_seconds: u32,
  pub events: NotificationEventsConfig,
  pub webhooks: Vec<WebhookChannelInput>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebPushSubscriptionSummary {
  pub id: String,
  pub label: String,
  pub endpoint_host: String,
  #[serde(default)]
  pub created_at: Option<String>,
  #[serde(default)]
  pub last_success_at: Option<String>,
  #[serde(default)]
  pub last_error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebPushStateView {
  pub public_key: String,
  #[serde(default)]
  pub subject: String,
  #[serde(default)]
  pub subscriptions: Vec<WebPushSubscriptionSummary>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationsStateResponse {
  pub config: NotificationConfigView,
  pub web_push: WebPushStateView,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationDeliveryOutcome {
  pub id: String,
  #[serde(default)]
  pub name: Option<String>,
  #[serde(default)]
  pub label: Option<String>,
  #[serde(default)]
  pub kind: Option<String>,
  pub ok: bool,
  #[serde(default)]
  pub status: u16,
  #[serde(default)]
  pub expired: Option<bool>,
  #[serde(default)]
  pub error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationTestResponse {
  #[serde(default)]
  pub webhooks: Vec<NotificationDeliveryOutcome>,
  #[serde(default)]
  pub web_push: Vec<NotificationDeliveryOutcome>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebPushKeysInput {
  pub p256dh: String,
  pub auth: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebPushSubscribeRequest {
  pub endpoint: String,
  pub keys: WebPushKeysInput,
  #[serde(default, skip_serializing_if = "String::is_empty")]
  pub label: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebPushUnsubscribeRequest {
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub id: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub endpoint: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebPushSubscribeResponse {
  pub ok: bool,
  #[serde(default)]
  pub id: Option<String>,
  #[serde(default)]
  pub subscriptions: Vec<WebPushSubscriptionSummary>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WebPushTestResponse {
  #[serde(default)]
  pub results: Vec<NotificationDeliveryOutcome>,
}

// ---------------------------------------------------------------------------
// Read-only Git Inspection API (`/api/git/*`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitStatusEntry {
  pub path: String,
  #[serde(default)]
  pub orig_path: Option<String>,
  pub status: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitStatusResponse {
  pub is_git_repo: bool,
  #[serde(default)]
  pub repo_root: Option<String>,
  #[serde(default)]
  pub branch: Option<String>,
  #[serde(default)]
  pub oid: Option<String>,
  #[serde(default)]
  pub upstream: Option<String>,
  #[serde(default)]
  pub ahead: u32,
  #[serde(default)]
  pub behind: u32,
  #[serde(default)]
  pub detached: bool,
  #[serde(default)]
  pub clean: bool,
  #[serde(default)]
  pub staged: Vec<GitStatusEntry>,
  #[serde(default)]
  pub unstaged: Vec<GitStatusEntry>,
  #[serde(default)]
  pub untracked: Vec<String>,
  #[serde(default)]
  pub truncated: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitLocalBranch {
  pub name: String,
  pub oid: String,
  #[serde(default)]
  pub upstream: Option<String>,
  #[serde(default)]
  pub subject: String,
  #[serde(default)]
  pub date: i64,
  #[serde(default)]
  pub is_current: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitRefEntry {
  pub name: String,
  pub oid: String,
  #[serde(default)]
  pub subject: String,
  #[serde(default)]
  pub date: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitBranchesResponse {
  pub is_git_repo: bool,
  #[serde(default)]
  pub repo_root: Option<String>,
  #[serde(default)]
  pub current: Option<String>,
  #[serde(default)]
  pub locals: Vec<GitLocalBranch>,
  #[serde(default)]
  pub remotes: Vec<GitRefEntry>,
  #[serde(default)]
  pub tags: Vec<GitRefEntry>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitCommitRefBadge {
  /// `"local" | "remote" | "tag" | "head"`
  pub kind: String,
  pub name: String,
  #[serde(default)]
  pub is_head: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitGraphCommit {
  pub oid: String,
  pub short_oid: String,
  #[serde(default)]
  pub parents: Vec<String>,
  #[serde(default)]
  pub author_name: String,
  #[serde(default)]
  pub author_email: String,
  #[serde(default)]
  pub timestamp: i64,
  #[serde(default)]
  pub subject: String,
  #[serde(default)]
  pub refs: Vec<GitCommitRefBadge>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitGraphResponse {
  pub is_git_repo: bool,
  #[serde(default)]
  pub repo_root: Option<String>,
  #[serde(default)]
  pub head_oid: Option<String>,
  #[serde(default)]
  pub commits: Vec<GitGraphCommit>,
  #[serde(default)]
  pub has_more: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GitGraphQuery {
  pub path: String,
  pub branch: Option<String>,
  pub limit: Option<u32>,
  pub skip: Option<u32>,
  pub search: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitCommitMetadata {
  pub oid: String,
  pub short_oid: String,
  #[serde(default)]
  pub parents: Vec<String>,
  #[serde(default)]
  pub author_name: String,
  #[serde(default)]
  pub author_email: String,
  #[serde(default)]
  pub timestamp: i64,
  #[serde(default)]
  pub committer_name: String,
  #[serde(default)]
  pub committer_timestamp: i64,
  #[serde(default)]
  pub subject: String,
  #[serde(default)]
  pub body: String,
  #[serde(default)]
  pub refs: Vec<GitCommitRefBadge>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitCommitFileStat {
  pub path: String,
  #[serde(default)]
  pub old_path: Option<String>,
  pub status: String,
  #[serde(default)]
  pub additions: u32,
  #[serde(default)]
  pub deletions: u32,
  #[serde(default)]
  pub binary: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitCommitDetailResponse {
  pub repo_root: String,
  pub commit: GitCommitMetadata,
  #[serde(default)]
  pub files: Vec<GitCommitFileStat>,
  #[serde(default)]
  pub total_files: usize,
  #[serde(default)]
  pub truncated: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitDiffScope {
  Commit,
  Staged,
  Unstaged,
}

impl GitDiffScope {
  pub const fn as_query_str(self) -> &'static str {
    match self {
      Self::Commit => "commit",
      Self::Staged => "staged",
      Self::Unstaged => "unstaged",
    }
  }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitDiffQuery {
  pub path: String,
  pub scope: GitDiffScope,
  pub sha: Option<String>,
  pub file: Option<String>,
  pub context: Option<u8>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitDiffHunk {
  pub header: String,
  pub old_start: u32,
  pub old_lines: u32,
  pub new_start: u32,
  pub new_lines: u32,
  #[serde(default)]
  pub lines: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitDiffFile {
  pub path: String,
  #[serde(default)]
  pub old_path: Option<String>,
  pub status: String,
  #[serde(default)]
  pub binary: bool,
  #[serde(default)]
  pub additions: u32,
  #[serde(default)]
  pub deletions: u32,
  #[serde(default)]
  pub hunks: Vec<GitDiffHunk>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GitDiffResponse {
  pub repo_root: String,
  pub scope: String,
  #[serde(default)]
  pub sha: Option<String>,
  #[serde(default)]
  pub truncated: bool,
  #[serde(default)]
  pub files: Vec<GitDiffFile>,
}

// ---------------------------------------------------------------------------
// Forge Panel (`forgePanel/*`: GitHub, GHES, GitLab.com, self-managed GitLab)
// ---------------------------------------------------------------------------

/// One repository on a code host (`ForgeRepository`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeRepository {
  pub forge: String,
  pub host: String,
  pub owner: String,
  pub name: String,
}

/// One change request (PR / MR) in a repository (`ChangeRequestRef`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeRequestRef {
  pub repository: ForgeRepository,
  pub number: u64,
}

/// How readers name a forge family and its change requests (`ForgeDescription`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeDescription {
  pub forge: String,
  pub label: String,
  #[serde(default)]
  pub change_request_noun: String,
}

/// Why a forge provider could not read a change request (`ForgeFailure`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeFailure {
  pub code: String,
  pub message: String,
}

/// Shell command hint to sign a CLI provider into a host.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeSignInHint {
  pub command: String,
}

/// Provider readiness state for one host (`ForgeReadiness`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeReadiness {
  pub state: String,
  #[serde(default)]
  pub message: Option<String>,
  #[serde(default)]
  pub sign_in: Option<ForgeSignInHint>,
}

/// Account that authored a PR/MR, comment, or activity entry (`ForgeCommentAuthor`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeCommentAuthor {
  pub login: String,
  #[serde(default)]
  pub avatar_url: Option<String>,
  #[serde(default)]
  pub bot: bool,
}

/// Hosts served by one registered forge provider (`ForgeProviderHosts`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeProviderHosts {
  pub forge: String,
  #[serde(default)]
  pub hosts: Vec<String>,
}

/// Stream frame from `forgePanel/providerHosts`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeProviderHostsFrame {
  #[serde(default)]
  pub providers: Vec<ForgeProviderHosts>,
}

/// Stream frame from `forgePanel/reviewCount`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeReviewCountFrame {
  #[serde(default)]
  pub review_requested: Option<u64>,
}

/// One repository scope in `ForgeReviewQuery`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeReviewRepository {
  pub host: String,
  pub owner: String,
  pub name: String,
}

/// Stream query for `forgePanel/reviewLists`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeReviewQuery {
  pub repository: Option<ForgeReviewRepository>,
  pub states: Vec<String>,
  pub order: String,
  pub author: Option<String>,
}

impl Default for ForgeReviewQuery {
  fn default() -> Self {
    Self {
      repository: None,
      states: vec!["open".to_string()],
      order: "updated".to_string(),
      author: None,
    }
  }
}

/// Signed-in user's latest review on a listed change request.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeRequestViewerReview {
  pub verdict: String,
  #[serde(default)]
  pub reviewed_sha: Option<String>,
}

/// Review request targeting the signed-in user or one of their teams.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeRequestViewerRequest {
  #[serde(default)]
  pub team: Option<String>,
}

/// Summary row inside `ForgeReviewList` (`ChangeRequestSummary`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeRequestSummary {
  #[serde(rename = "ref")]
  pub cr_ref: ChangeRequestRef,
  pub state: String,
  pub url: String,
  pub title: String,
  #[serde(default)]
  pub draft: bool,
  #[serde(default)]
  pub author: Option<ForgeCommentAuthor>,
  #[serde(default)]
  pub head_sha: String,
  #[serde(default)]
  pub checks_rollup: String,
  #[serde(default)]
  pub review_decision: String,
  #[serde(default)]
  pub viewer_review: Option<ChangeRequestViewerReview>,
  #[serde(default)]
  pub viewer_request: Option<ChangeRequestViewerRequest>,
  #[serde(default)]
  pub updated_at: String,
  #[serde(default)]
  pub created_at: String,
}

/// One viewer list bucket (`review-requested`, `authored`, or `involved`) on one host.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeReviewList {
  #[serde(default)]
  pub items: Option<Vec<ChangeRequestSummary>>,
  #[serde(default)]
  pub total: u64,
  #[serde(default)]
  pub fetched_at: Option<u64>,
  #[serde(default)]
  pub failure: Option<ForgeFailure>,
}

/// All review lists for one host of one forge provider (`ForgeReviewHost`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeReviewHost {
  pub forge: String,
  pub host: String,
  #[serde(default)]
  pub viewer: Option<String>,
  #[serde(default)]
  pub sign_in: Option<String>,
  #[serde(default)]
  pub lists: BTreeMap<String, ForgeReviewList>,
}

/// Stream frame from `forgePanel/reviewLists`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeReviewFrame {
  #[serde(default)]
  pub hosts: Vec<ForgeReviewHost>,
  #[serde(default)]
  pub reading: bool,
}

/// One CI check / pipeline job on a change request (`ChangeRequestCheck`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeRequestCheck {
  pub name: String,
  pub state: String,
  #[serde(default)]
  pub url: Option<String>,
  #[serde(default)]
  pub workflow: Option<String>,
  #[serde(default)]
  pub started_at: Option<String>,
  #[serde(default)]
  pub completed_at: Option<String>,
  #[serde(default)]
  pub rerun: Option<String>,
}

/// One reviewer or requested reviewer (`ChangeRequestReviewer`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeRequestReviewer {
  pub kind: String,
  pub login: String,
  #[serde(default)]
  pub avatar_url: Option<String>,
  #[serde(default)]
  pub requested: bool,
  #[serde(default)]
  pub code_owner: bool,
  #[serde(default)]
  pub verdict: Option<String>,
  #[serde(default)]
  pub reviewed_sha: Option<String>,
}

/// One linked issue closed by merging a change request (`ChangeRequestIssue`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeRequestIssue {
  pub repository: ForgeRepository,
  pub number: u64,
  pub title: String,
  pub state: String,
  pub url: String,
}

/// Automatic merge state on a change request (`ChangeRequestAutoMerge`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeRequestAutoMerge {
  pub enabled: bool,
  #[serde(default)]
  pub method: Option<String>,
  #[serde(default)]
  pub enabled_by: Option<String>,
  #[serde(default)]
  pub can_enable: bool,
  #[serde(default)]
  pub can_disable: bool,
}

/// Full polled snapshot of one change request (`ChangeRequestSnapshot`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeRequestSnapshot {
  #[serde(rename = "ref")]
  pub cr_ref: ChangeRequestRef,
  pub url: String,
  pub title: String,
  pub state: String,
  #[serde(default)]
  pub draft: bool,
  #[serde(default)]
  pub state_changes: Option<Vec<String>>,
  #[serde(default)]
  pub author: Option<String>,
  #[serde(default)]
  pub head_branch: String,
  #[serde(default)]
  pub head_sha: String,
  #[serde(default)]
  pub base_branch: String,
  #[serde(default)]
  pub base_sha: Option<String>,
  #[serde(default)]
  pub additions: u32,
  #[serde(default)]
  pub deletions: u32,
  #[serde(default)]
  pub mergeability: String,
  #[serde(default)]
  pub merge_ready: bool,
  #[serde(default)]
  pub merge_methods: Vec<String>,
  #[serde(default)]
  pub auto_merge: Option<ChangeRequestAutoMerge>,
  #[serde(default)]
  pub branch_updates: Vec<String>,
  #[serde(default)]
  pub review_decision: String,
  #[serde(default)]
  pub reviewers: Vec<ChangeRequestReviewer>,
  #[serde(default)]
  pub reviewers_truncated: bool,
  #[serde(default)]
  pub can_request_reviews: bool,
  #[serde(default)]
  pub checks: Vec<ChangeRequestCheck>,
  #[serde(default)]
  pub checks_rollup: String,
  #[serde(default)]
  pub checks_truncated: bool,
  #[serde(default)]
  pub can_rerun_checks: bool,
  #[serde(default)]
  pub unresolved_threads: u64,
  #[serde(default)]
  pub threads_truncated: bool,
  #[serde(default)]
  pub closing_issues: Vec<ChangeRequestIssue>,
  #[serde(default)]
  pub closing_issues_truncated: bool,
  #[serde(default)]
  pub updated_at: String,
  #[serde(default)]
  pub closed_at: Option<String>,
}

/// Latest polling update (`ChangeRequestUpdate`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeRequestUpdate {
  pub key: String,
  pub fetched_at: u64,
  #[serde(default)]
  pub snapshot: Option<ChangeRequestSnapshot>,
  #[serde(default)]
  pub failure: Option<ForgeFailure>,
}

/// Stream frame from `forgePanel/reviewChangeRequest`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeReviewChangeRequest {
  pub url: String,
  #[serde(rename = "ref")]
  pub cr_ref: ChangeRequestRef,
  #[serde(default)]
  pub forge: Option<ForgeDescription>,
  #[serde(default)]
  pub update: Option<ChangeRequestUpdate>,
  #[serde(default)]
  pub snapshot: Option<ChangeRequestSnapshot>,
  #[serde(default)]
  pub review_revision: u64,
}

/// One label attached to a change request (`ChangeRequestLabel`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeRequestLabel {
  pub name: String,
  #[serde(default)]
  pub color: Option<String>,
}

/// Description & labels returned by `forgePanel/reviewDescription`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeRequestDescription {
  #[serde(default)]
  pub body: String,
  #[serde(default)]
  pub labels: Vec<ChangeRequestLabel>,
  #[serde(default)]
  pub labels_truncated: bool,
  #[serde(default)]
  pub images: BTreeMap<String, String>,
  #[serde(default)]
  pub images_expire_at: Option<String>,
  #[serde(default)]
  pub created_at: String,
}

/// One timeline entry returned by `forgePanel/reviewActivity`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeRequestActivityItem {
  pub kind: String,
  pub at: String,
  #[serde(default)]
  pub actor: Option<ForgeCommentAuthor>,
  #[serde(default)]
  pub body: Option<String>,
  #[serde(default)]
  pub url: Option<String>,
  #[serde(default)]
  pub verdict: Option<String>,
  #[serde(default)]
  pub comments: Option<u32>,
  #[serde(default)]
  pub sha: Option<String>,
  #[serde(default)]
  pub title: Option<String>,
  #[serde(default)]
  pub reviewer: Option<String>,
  #[serde(default)]
  pub from: Option<String>,
  #[serde(default)]
  pub to: Option<String>,
  #[serde(default)]
  pub text: Option<String>,
}

/// Activity feed returned by `forgePanel/reviewActivity`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangeRequestActivity {
  #[serde(default)]
  pub items: Vec<ChangeRequestActivityItem>,
  #[serde(default)]
  pub truncated: bool,
  #[serde(default)]
  pub viewer_can_comment: bool,
}

/// One hunk in `ForgeDiffFile` (`ForgeDiffHunk`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeDiffHunk {
  pub old_start: u32,
  pub old_lines: u32,
  pub new_start: u32,
  pub new_lines: u32,
  #[serde(default)]
  pub lines: Vec<String>,
}

/// One changed file in `ForgeChangeRequestDiff` (`ForgeDiffFile`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeDiffFile {
  pub path: String,
  #[serde(default)]
  pub previous_path: Option<String>,
  pub status: String,
  #[serde(default)]
  pub binary: bool,
  #[serde(default)]
  pub oversized: bool,
  #[serde(default)]
  pub untracked: bool,
  #[serde(default)]
  pub submodule: bool,
  #[serde(default)]
  pub additions: u32,
  #[serde(default)]
  pub deletions: u32,
  #[serde(default)]
  pub hunks: Vec<ForgeDiffHunk>,
  #[serde(default)]
  pub layer: String,
  #[serde(default)]
  pub digest: String,
}

/// Optional commit range selector for `forgePanel/reviewDiff`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(untagged)]
pub enum ForgeChangeCommits {
  Range {
    from: String,
    to: String,
  },
  UpTo {
    #[serde(rename = "upTo")]
    up_to: String,
  },
}

/// Diff returned by `forgePanel/reviewDiff`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeChangeRequestDiff {
  pub head_sha: String,
  #[serde(default)]
  pub files: Vec<ForgeDiffFile>,
  #[serde(default)]
  pub local_ahead: Option<u32>,
  #[serde(default)]
  pub file_urls: BTreeMap<String, String>,
}

/// One commit inside `ForgeCommitList`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeCommit {
  pub sha: String,
  #[serde(default)]
  pub parent: Option<String>,
  pub title: String,
  #[serde(default)]
  pub author: Option<String>,
  #[serde(default)]
  pub authored_at: String,
}

/// Commit list returned by `forgePanel/reviewCommits`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeCommitList {
  pub head_sha: String,
  #[serde(default)]
  pub commits: Vec<ForgeCommit>,
  #[serde(default)]
  pub truncated: bool,
}

/// Line anchor of a review thread (`ForgeAnchor`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeAnchor {
  pub commit: String,
  pub start_line: u32,
  pub end_line: u32,
}

/// One comment inside a review thread (`ForgeReviewComment`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeReviewComment {
  pub id: String,
  #[serde(default)]
  pub author: Option<ForgeCommentAuthor>,
  #[serde(default)]
  pub body: String,
  #[serde(default)]
  pub created_at: String,
  #[serde(default)]
  pub pending: bool,
  #[serde(default)]
  pub url: Option<String>,
  #[serde(default)]
  pub viewer_can_edit: bool,
  #[serde(default)]
  pub viewer_can_delete: bool,
}

/// One line or file review thread (`ForgeReviewThread`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeReviewThread {
  pub id: String,
  pub path: String,
  #[serde(default)]
  pub side: String,
  #[serde(default)]
  pub subject: String,
  #[serde(default)]
  pub current: Option<ForgeAnchor>,
  #[serde(default)]
  pub original: Option<ForgeAnchor>,
  #[serde(default)]
  pub diff_hunk: Option<String>,
  #[serde(default)]
  pub resolved: bool,
  #[serde(default)]
  pub viewer_can_reply: bool,
  #[serde(default)]
  pub viewer_can_resolve: bool,
  #[serde(default)]
  pub comments: Vec<ForgeReviewComment>,
}

/// Viewer's unsubmitted pending review (`ForgePendingReview`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgePendingReview {
  pub id: String,
  #[serde(default)]
  pub comments: u32,
}

/// Review threads returned by `forgePanel/reviewThreads`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeReviewData {
  pub head_sha: String,
  #[serde(default)]
  pub viewer: Option<String>,
  #[serde(default)]
  pub threads: Vec<ForgeReviewThread>,
  #[serde(default)]
  pub truncated: bool,
  #[serde(default)]
  pub pending_review: Option<ForgePendingReview>,
  #[serde(default)]
  pub viewer_can_review: bool,
  #[serde(default)]
  pub review_events: Vec<String>,
}

/// One inline diff comment payload (`ForgeLineComment`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeLineComment {
  pub path: String,
  pub side: String,
  pub start_line: u32,
  pub end_line: u32,
  pub body: String,
}

/// Action variant flattened inside `ForgeReviewWrite`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum ForgeReviewWriteAction {
  Reply {
    thread: String,
    body: String,
    pending: bool,
  },
  Resolve {
    thread: String,
    resolved: bool,
  },
  EditComment {
    comment: String,
    body: String,
  },
  DeleteComment {
    comment: String,
  },
  AddPending {
    comment: ForgeLineComment,
  },
  SubmitPending {
    review: String,
    event: String,
    body: String,
  },
  DiscardPending {
    review: String,
  },
}

/// Payload for `forgePanel/reviewThreadWrite`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeReviewWrite {
  pub head_sha: String,
  #[serde(flatten)]
  pub action: ForgeReviewWriteAction,
}

/// Result of `forgePanel/reviewThreadWrite`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeReviewWriteResult {
  pub ok: bool,
  #[serde(default)]
  pub code: Option<String>,
  #[serde(default)]
  pub message: Option<String>,
}

/// Action variant flattened inside `ForgeReviewRequest`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum ForgeReviewRequestAction {
  Comment {
    comment: ForgeLineComment,
  },
  Review {
    event: String,
    body: String,
    comments: Vec<ForgeLineComment>,
  },
}

/// Payload for `forgePanel/reviewSubmit`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeReviewRequest {
  pub head_sha: String,
  #[serde(flatten)]
  pub action: ForgeReviewRequestAction,
}

/// Result of `forgePanel/reviewSubmit`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgeReviewResult {
  pub ok: bool,
  #[serde(default)]
  pub url: Option<String>,
  #[serde(default)]
  pub code: Option<String>,
  #[serde(default)]
  pub message: Option<String>,
}

/// Payload for `forgePanel/reviewSetAutoMerge`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoMergeRequest {
  pub enabled: bool,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub method: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub head_sha: Option<String>,
}

impl AutoMergeRequest {
  /// Enable automatic merge with the given merge method and confirmed head commit SHA.
  pub fn enable(method: impl Into<String>, head_sha: impl Into<String>) -> Self {
    Self {
      enabled: true,
      method: Some(method.into()),
      head_sha: Some(head_sha.into()),
    }
  }

  /// Disable automatic merge on the change request.
  pub fn disable() -> Self {
    Self {
      enabled: false,
      method: None,
      head_sha: None,
    }
  }
}

#[cfg(test)]
mod forge_types_tests {
  use super::*;
  use serde_json::json;

  #[test]
  fn forge_review_query_preserves_explicit_null_fields() {
    let q = ForgeReviewQuery::default();
    let v = serde_json::to_value(&q).expect("serialize ForgeReviewQuery");
    assert!(v.get("repository").is_some_and(Value::is_null));
    assert!(v.get("author").is_some_and(Value::is_null));
    assert_eq!(v["states"], json!(["open"]));
    assert_eq!(v["order"], json!("updated"));
  }

  #[test]
  fn forge_review_write_and_submit_flatten_kind_with_head_sha() {
    let write = ForgeReviewWrite {
      head_sha: "abc1234".to_string(),
      action: ForgeReviewWriteAction::Reply {
        thread: "thr-1".to_string(),
        body: "Looks good".to_string(),
        pending: false,
      },
    };
    let wv = serde_json::to_value(&write).expect("serialize ForgeReviewWrite");
    assert_eq!(
      wv,
      json!({
        "headSha": "abc1234",
        "kind": "reply",
        "thread": "thr-1",
        "body": "Looks good",
        "pending": false
      })
    );

    let resolve = ForgeReviewWrite {
      head_sha: "abc1234".to_string(),
      action: ForgeReviewWriteAction::Resolve {
        thread: "thr-1".to_string(),
        resolved: true,
      },
    };
    let rv = serde_json::to_value(&resolve).expect("serialize resolve");
    assert_eq!(rv["kind"], json!("resolve"));
    assert_eq!(rv["resolved"], json!(true));

    let submit = ForgeReviewRequest {
      head_sha: "abc1234".to_string(),
      action: ForgeReviewRequestAction::Review {
        event: "approve".to_string(),
        body: "LGTM".to_string(),
        comments: vec![],
      },
    };
    let sv = serde_json::to_value(&submit).expect("serialize ForgeReviewRequest");
    assert_eq!(
      sv,
      json!({
        "headSha": "abc1234",
        "kind": "review",
        "event": "approve",
        "body": "LGTM",
        "comments": []
      })
    );

    assert_eq!(
      serde_json::to_value(AutoMergeRequest::enable("squash", "abc1234")).expect("enable"),
      json!({ "enabled": true, "method": "squash", "headSha": "abc1234" })
    );
    assert_eq!(
      serde_json::to_value(AutoMergeRequest::disable()).expect("disable"),
      json!({ "enabled": false })
    );
  }

  #[test]
  fn forge_review_frame_and_self_managed_gitlab_mr_deserialize() {
    let raw = json!({
      "hosts": [{
        "forge": "gitlab",
        "host": "gitlab.internal.example",
        "viewer": "alice",
        "signIn": null,
        "lists": {
          "review-requested": {
            "items": [{
              "ref": {
                "repository": {
                  "forge": "gitlab",
                  "host": "gitlab.internal.example",
                  "owner": "platform/core",
                  "name": "service-api"
                },
                "number": 42
              },
              "state": "open",
              "url": "https://gitlab.internal.example/platform/core/service-api/-/merge_requests/42",
              "title": "feat: add rate limiter",
              "draft": false,
              "author": { "login": "bob", "avatarUrl": null, "bot": false },
              "headSha": "deadbeef",
              "checksRollup": "success",
              "reviewDecision": "review-required",
              "viewerReview": null,
              "viewerRequest": { "team": null },
              "updatedAt": "2026-12-18T00:00:00Z",
              "createdAt": "2026-12-17T00:00:00Z"
            }],
            "total": 1,
            "fetchedAt": 1734500000000u64,
            "failure": null
          }
        }
      }],
      "reading": false
    });
    let frame: ForgeReviewFrame = serde_json::from_value(raw).expect("parse ForgeReviewFrame");
    assert_eq!(frame.hosts.len(), 1);
    assert_eq!(frame.hosts[0].host, "gitlab.internal.example");
    let list = frame.hosts[0]
      .lists
      .get("review-requested")
      .expect("review-requested bucket");
    let items = list.items.as_ref().expect("items");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].cr_ref.repository.owner, "platform/core");
    assert_eq!(items[0].cr_ref.number, 42);
  }
}

// ---------------------------------------------------------------------------
// IM Connector (`imConnector/*`: Feishu/Lark & QQ two-way bot provisioning/CRUD)
// ---------------------------------------------------------------------------

/// Scalar platform option value accepted by `imConnector/*`.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(untagged)]
pub enum ImBotOptionValue {
  Bool(bool),
  Number(f64),
  String(String),
}

pub type ImBotOptions = std::collections::BTreeMap<String, ImBotOptionValue>;

/// Dispatcher target binding a bot's admitted chats/users to an Agent preset, model, and workspace cwd.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImBotDispatchView {
  pub agent_preset: String,
  pub provider: String,
  pub model: String,
  pub cwd: String,
}

/// Admission allowlists and optional dispatcher binding of one IM bot.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImBotAccessView {
  #[serde(default)]
  pub chats: Vec<String>,
  #[serde(default)]
  pub users: Vec<String>,
  #[serde(default)]
  pub writable: bool,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub dispatch: Option<ImBotDispatchView>,
}

/// Runtime adapter state of one stored IM bot (`ImBotStateView`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ImBotStateView {
  #[default]
  Stopped,
  Unavailable,
  Conflict,
  Starting,
  Running {
    #[serde(default)]
    status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    avatar: Option<String>,
  },
  Failed {
    #[serde(default)]
    error: String,
  },
}

/// One stored IM bot returned by `imConnector/*` (secrets never leave the Host).
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImBotView {
  pub id: String,
  pub platform: String,
  pub label: String,
  pub app_id: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub owner: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub owner_avatar: Option<String>,
  #[serde(default)]
  pub enabled: bool,
  #[serde(default)]
  pub options: ImBotOptions,
  #[serde(default)]
  pub access: ImBotAccessView,
  #[serde(default)]
  pub state: ImBotStateView,
  #[serde(default)]
  pub created_at: u64,
  #[serde(default)]
  pub updated_at: u64,
}

/// Complete snapshot streamed by `imConnector/watch`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImConnectorSnapshot {
  #[serde(default)]
  pub platforms: Vec<String>,
  #[serde(default)]
  pub bots: Vec<ImBotView>,
}

/// Request payload for `imConnector/create` (credentials mode).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImBotCreateRequest {
  pub platform: String,
  pub label: String,
  pub app_id: String,
  pub secret: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub options: Option<ImBotOptions>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub enabled: Option<bool>,
  pub access: ImBotAccessView,
}

/// Patch payload for `imConnector/update`.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImBotUpdateRequest {
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub label: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub options: Option<ImBotOptions>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub enabled: Option<bool>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub access: Option<ImBotAccessView>,
}

/// Request payload for `imConnector/provision` (streaming QR-code / link provisioning).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImProvisionStart {
  pub platform: String,
  pub label: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub options: Option<ImBotOptions>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub enabled: Option<bool>,
  pub access: ImBotAccessView,
  pub admit_owner: bool,
}

/// One streamed frame yielded by `imConnector/provision`.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ImProvisionFrame {
  Notice {
    message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    code: Option<String>,
  },
  Created {
    bot: Box<ImBotView>,
  },
}

/// One missing setup/permission issue reported by `imConnector/check`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImBotIssueView {
  pub code: String,
  pub message: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub items: Option<Vec<String>>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub url: Option<String>,
}

/// Readiness inspection outcome returned by `imConnector/check`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ImBotReadinessView {
  Ready,
  Incomplete {
    #[serde(default)]
    issues: Vec<ImBotIssueView>,
  },
  Unknown {
    #[serde(default)]
    error: String,
  },
}

/// Typed `imConnector/*` remote failure codes emitted by `ImConnectorController`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImConnectorErrorCode {
  Configuration,
  Conflict,
  NotFound,
  Unavailable,
  ProvisionFailed { reason: Option<String> },
}

impl ImConnectorErrorCode {
  /// Classify a [`crate::DshError`] returned by any `imConnector/*` call.
  pub fn from_dsh_error(err: &crate::DshError) -> Option<Self> {
    let crate::DshError::Rpc { code, details, .. } = err else {
      return None;
    };
    match code.as_str() {
      "imConnector/configuration" => Some(Self::Configuration),
      "imConnector/conflict" => Some(Self::Conflict),
      "imConnector/not-found" => Some(Self::NotFound),
      "imConnector/unavailable" => Some(Self::Unavailable),
      "imConnector/provision-failed" => Some(Self::ProvisionFailed {
        reason: details
          .get("reason")
          .and_then(Value::as_str)
          .map(ToOwned::to_owned),
      }),
      _ => None,
    }
  }
}

// ---------------------------------------------------------------------------
// Session Auto-Resume (`sessionAutoResume/{watch,decide}`)
// ---------------------------------------------------------------------------

/// Whether the previous Host process ran past its settle interval before stopping.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SessionAutoResumePreviousRun {
  #[default]
  Settled,
  Unsettled,
}

/// Progress of one interrupted session startup candidate.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SessionAutoResumeStatus {
  #[default]
  AwaitingDecision,
  Queued,
  Resuming,
  Resumed,
  Failed,
}

/// One interrupted session candidate in the current Host run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionAutoResumeItem {
  pub session_id: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub title: Option<String>,
  #[serde(default)]
  pub status: SessionAutoResumeStatus,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub error: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub error_code: Option<String>,
}

/// One settled candidate kept in an earlier Host run's stored report.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionAutoResumeReportItem {
  pub session_id: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub title: Option<String>,
  pub status: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub error: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub error_code: Option<String>,
}

/// Unclosed recovery report of an earlier Host run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionAutoResumeEarlierRun {
  pub run_id: String,
  #[serde(default)]
  pub started_at: u64,
  #[serde(default)]
  pub items: Vec<SessionAutoResumeReportItem>,
}

/// Whole-view snapshot frame yielded by `sessionAutoResume/watch`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionAutoResumeView {
  #[serde(default)]
  pub previous_run: SessionAutoResumePreviousRun,
  #[serde(default)]
  pub selection_limit: u32,
  #[serde(default)]
  pub items: Vec<SessionAutoResumeItem>,
  #[serde(default)]
  pub earlier_runs: Vec<SessionAutoResumeEarlierRun>,
}

impl SessionAutoResumeView {
  /// Returns `true` when there are neither active candidates nor unclosed earlier run reports.
  pub fn is_empty(&self) -> bool {
    self.items.is_empty() && self.earlier_runs.is_empty()
  }
}

/// User decision payload accepted by `sessionAutoResume/decide`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionAutoResumeDecision {
  #[serde(default)]
  pub resume: Vec<String>,
  #[serde(default)]
  pub dismiss: Vec<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub acknowledge: Option<Vec<String>>,
}

// ---------------------------------------------------------------------------
// Reasoning / Chain-of-Thought Translation (`cotTranslation/{limits,translate}`)
// ---------------------------------------------------------------------------

/// Accepted Host translation preferences (`auto` follows the UI locale).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CotTranslationPreferences {
  pub provider: String,
  pub target_language: String,
}

/// Authoritative Host translation metadata returned by `cotTranslation/limits`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CotTranslationSnapshot {
  pub max_text_chars: usize,
  pub preferences: CotTranslationPreferences,
  #[serde(default)]
  pub available_providers: Vec<String>,
}

/// Request payload accepted by `cotTranslation/translate`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CotTranslationRequest {
  pub text: String,
  pub target_language: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub source_language: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub provider: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub session_id: Option<String>,
}

// ---------------------------------------------------------------------------
// SSH Remote Execution Host (`execHostOption/{state,listDirectories,setSelection,clearSelection}`)
// ---------------------------------------------------------------------------

/// One remote SSH execution host available to a session (the local server is never listed).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecHostOptionHost {
  pub handle: String,
  pub display_name: String,
}

/// Active remote execution host and working directory bound to a session.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecHostOptionSelection {
  pub host: String,
  pub cwd: String,
}

/// One directory entry or breadcrumb segment returned by `execHostOption/listDirectories`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecHostOptionDirectory {
  pub name: String,
  pub path: String,
  #[serde(default)]
  pub hidden: bool,
}

/// Directory listing on a remote SSH execution host (`execHostOption/listDirectories`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecHostOptionListing {
  pub path: String,
  pub root: String,
  pub home: String,
  #[serde(default)]
  pub crumbs: Vec<ExecHostOptionDirectory>,
  #[serde(default)]
  pub directories: Vec<ExecHostOptionDirectory>,
  #[serde(default)]
  pub truncated: bool,
}

/// Available SSH execution hosts and the session's current selection (`execHostOption/state`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExecHostOptionState {
  #[serde(default)]
  pub hosts: Vec<ExecHostOptionHost>,
  #[serde(default)]
  pub selection: Option<ExecHostOptionSelection>,
}

// ============================================================================
// Session Handoff & One-Time Mobile Pairing (`/api/handoff/*`)
// ============================================================================

/// Active short-TTL handoff record published by a Desktop client for one-tap Mobile takeover.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionHandoffRecord {
  pub id: String,
  pub session_id: String,
  #[serde(default)]
  pub title: String,
  #[serde(default)]
  pub node_id: Option<String>,
  #[serde(default)]
  pub node_name: Option<String>,
  #[serde(default)]
  pub source_device: String,
  #[serde(default)]
  pub workspace_path: Option<String>,
  #[serde(default)]
  pub created_at: String,
  #[serde(default)]
  pub expires_at: String,
}

/// Request payload for `POST /api/handoff/publish`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HandoffPublishRequest {
  pub session_id: String,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub title: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub node_id: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub node_name: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub source_device: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub workspace_path: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub ttl_seconds: Option<u64>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub notify: Option<bool>,
}

/// Wire envelope returned by `POST /api/handoff/publish`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandoffPublishResponse {
  pub ok: bool,
  pub handoff: SessionHandoffRecord,
}

/// Wire envelope returned by `GET /api/handoff/active`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandoffActiveResponse {
  #[serde(default)]
  pub ok: bool,
  #[serde(default)]
  pub handoffs: Vec<SessionHandoffRecord>,
}

/// Wire envelope returned by `DELETE /api/handoff/:id`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HandoffDismissResponse {
  #[serde(default)]
  pub ok: bool,
  #[serde(default)]
  pub deleted: bool,
}

/// Request payload for `POST /api/handoff/pair-code`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PairCodeRequest {
  #[serde(skip_serializing_if = "Option::is_none")]
  pub label: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub handoff_id: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub ttl_seconds: Option<u64>,
}

/// Wire response returned by `POST /api/handoff/pair-code`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairCodeResponse {
  pub ok: bool,
  pub code: String,
  #[serde(default)]
  pub label: String,
  #[serde(default)]
  pub handoff_id: Option<String>,
  #[serde(default)]
  pub ttl_seconds: u64,
  #[serde(default)]
  pub expires_at: String,
}

/// Request payload for anonymous `POST /api/handoff/redeem`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PairRedeemRequest {
  pub code: String,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub device_label: Option<String>,
}

/// Wire response returned by `POST /api/handoff/redeem` (single-use code exchanged for a revocable per-device token).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairRedeemResponse {
  pub ok: bool,
  pub token_id: String,
  #[serde(default)]
  pub label: String,
  pub bearer_token: String,
  #[serde(default)]
  pub handoff: Option<SessionHandoffRecord>,
}

// ============================================================================
// Desktop Bridge Remote Control (`/api/bridge/*`)
// ============================================================================

/// Redacted metadata for one online Desktop node connected via `/api/bridge/agent`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeNodeInfo {
  pub node_id: String,
  #[serde(default)]
  pub name: String,
  #[serde(default)]
  pub platform: String,
  #[serde(default)]
  pub workspace: Option<String>,
  #[serde(default)]
  pub connected_at: String,
  #[serde(default)]
  pub last_seen_at: String,
  #[serde(default)]
  pub expires_at: Option<String>,
  #[serde(default)]
  pub active_streams: usize,
}

/// Wire envelope returned by `GET /api/bridge/nodes`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BridgeNodesResponse {
  #[serde(default)]
  pub ok: bool,
  #[serde(default)]
  pub nodes: Vec<BridgeNodeInfo>,
}

/// Validated fields parsed from a `dsh://pair?...` deep link (never carries a permanent token).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedPairingLink {
  pub server_url: String,
  pub code: String,
  pub handoff_id: Option<String>,
}

/// Build a safe `dsh://pair?server=...&code=...[&handoff=...]` deep link suitable for QR codes.
/// Returns `None` if `server_url` is not a valid `http://` or `https://` URL or `code` is empty.
pub fn build_pairing_deep_link(
  server_url: &str,
  code: &str,
  handoff_id: Option<&str>,
) -> Option<String> {
  let parsed_srv = url::Url::parse(server_url.trim()).ok()?;
  if !matches!(parsed_srv.scheme(), "http" | "https") || parsed_srv.host_str().is_none() {
    return None;
  }
  if !parsed_srv.username().is_empty() || parsed_srv.password().is_some() {
    return None;
  }
  let clean_code = code.trim();
  if clean_code.len() < 16 || clean_code.len() > 128 || clean_code.chars().any(char::is_whitespace) {
    return None;
  }
  let canonical_server = parsed_srv.as_str().trim_end_matches('/').to_string();
  let mut link = url::Url::parse("dsh://pair").ok()?;
  {
    let mut qp = link.query_pairs_mut();
    qp.append_pair("server", &canonical_server);
    qp.append_pair("code", clean_code);
    if let Some(hid) = handoff_id.map(str::trim).filter(|s| !s.is_empty()) {
      qp.append_pair("handoff", hid);
    }
  }
  Some(link.to_string())
}

/// Parse and validate a `dsh://pair?...` deep link, rejecting embedded secrets or invalid servers.
pub fn parse_pairing_deep_link(raw: &str) -> Option<ParsedPairingLink> {
  let trimmed = raw.trim();
  let parsed = url::Url::parse(trimmed).ok()?;
  if !parsed.scheme().eq_ignore_ascii_case("dsh") {
    return None;
  }
  let host_or_path = parsed
    .host_str()
    .unwrap_or_else(|| parsed.path().trim_start_matches('/'));
  if !host_or_path.eq_ignore_ascii_case("pair") {
    return None;
  }

  let mut server: Option<String> = None;
  let mut code: Option<String> = None;
  let mut handoff_id: Option<String> = None;
  for (k, v) in parsed.query_pairs() {
    let key = k.to_ascii_lowercase();
    // Defense-in-depth: refuse any URL attempting to pass permanent credentials directly.
    if matches!(key.as_str(), "token" | "bearer" | "bearertoken" | "secret" | "apikey") {
      return None;
    }
    match key.as_str() {
      "server" | "url" => server = Some(v.trim().to_string()),
      "code" => code = Some(v.trim().to_string()),
      "handoff" | "handoffid" => {
        let h = v.trim();
        if !h.is_empty() && h.len() <= 64 {
          handoff_id = Some(h.to_string());
        }
      }
      _ => {}
    }
  }

  let server_raw = server?;
  let srv_url = url::Url::parse(&server_raw).ok()?;
  if !matches!(srv_url.scheme(), "http" | "https") || srv_url.host_str().is_none() {
    return None;
  }
  if !srv_url.username().is_empty() || srv_url.password().is_some() {
    return None;
  }
  let code_val = code?;
  if code_val.len() < 16 || code_val.len() > 128 || code_val.chars().any(char::is_whitespace) {
    return None;
  }

  Some(ParsedPairingLink {
    server_url: srv_url.as_str().trim_end_matches('/').to_string(),
    code: code_val,
    handoff_id,
  })
}

#[cfg(test)]
mod im_connector_types_tests {
  use super::*;
  use serde_json::json;

  #[test]
  fn deserializes_im_connector_snapshot_provision_frames_and_readiness() {
    let snap_raw = json!({
      "platforms": ["lark", "qq"],
      "bots": [{
        "id": "bot-01ab",
        "platform": "lark",
        "label": "Ops Feishu Bot",
        "appId": "cli_a1b2c3",
        "owner": "ou_123",
        "enabled": true,
        "options": { "domain": "feishu" },
        "access": {
          "chats": ["oc_abc"],
          "users": ["ou_123"],
          "writable": true,
          "dispatch": {
            "agentPreset": "standard",
            "provider": "deepseek",
            "model": "deepseek-chat",
            "cwd": "/workspaces"
          }
        },
        "state": { "kind": "running", "status": "online" },
        "createdAt": 1734500000000u64,
        "updatedAt": 1734500001000u64
      }]
    });
    let snap: ImConnectorSnapshot = serde_json::from_value(snap_raw).expect("parse snapshot");
    assert_eq!(snap.platforms, vec!["lark", "qq"]);
    assert_eq!(snap.bots.len(), 1);
    assert_eq!(snap.bots[0].app_id, "cli_a1b2c3");
    assert_eq!(
      snap.bots[0].state,
      ImBotStateView::Running {
        status: "online".to_string(),
        avatar: None,
      }
    );

    let notice: ImProvisionFrame = serde_json::from_value(json!({
      "kind": "notice",
      "message": "Scan the QR code in Feishu",
      "url": "https://open.feishu.cn/qr/123",
      "code": "ABCD-1234"
    }))
    .expect("parse notice frame");
    assert!(matches!(
      notice,
      ImProvisionFrame::Notice {
        url: Some(ref u),
        code: Some(ref c),
        ..
      } if u == "https://open.feishu.cn/qr/123" && c == "ABCD-1234"
    ));

    let readiness: ImBotReadinessView = serde_json::from_value(json!({
      "kind": "incomplete",
      "issues": [{
        "code": "missing-scopes",
        "message": "Missing message permission",
        "items": ["im:message"],
        "url": "https://open.feishu.cn/app/cli_a1b2c3/auth"
      }]
    }))
    .expect("parse readiness");
    assert!(matches!(
      readiness,
      ImBotReadinessView::Incomplete { ref issues } if issues.len() == 1 && issues[0].code == "missing-scopes"
    ));

    let err = crate::DshError::Rpc {
      code: "imConnector/provision-failed".to_string(),
      message: "QR code expired".to_string(),
      details: json!({ "reason": "expired" }),
    };
    assert_eq!(
      ImConnectorErrorCode::from_dsh_error(&err),
      Some(ImConnectorErrorCode::ProvisionFailed {
        reason: Some("expired".to_string())
      })
    );
  }

  #[test]
  fn deserializes_auto_resume_view_and_cot_translation_snapshot() {
    let view: SessionAutoResumeView = serde_json::from_value(json!({
      "previousRun": "unsettled",
      "selectionLimit": 10,
      "items": [
        {
          "sessionId": "sess-001",
          "title": "Build release",
          "status": "awaiting-decision"
        },
        {
          "sessionId": "sess-002",
          "status": "failed",
          "error": "writer held",
          "errorCode": "session/writer-held"
        }
      ],
      "earlierRuns": [
        {
          "runId": "run-1",
          "startedAt": 1734500000000u64,
          "items": [
            { "sessionId": "sess-000", "title": "Old run", "status": "resumed" }
          ]
        }
      ]
    }))
    .expect("parse auto-resume view");
    assert_eq!(view.previous_run, SessionAutoResumePreviousRun::Unsettled);
    assert_eq!(view.selection_limit, 10);
    assert!(!view.is_empty());
    assert_eq!(view.items.len(), 2);
    assert_eq!(view.items[0].status, SessionAutoResumeStatus::AwaitingDecision);
    assert_eq!(view.items[1].status, SessionAutoResumeStatus::Failed);
    assert_eq!(view.earlier_runs.len(), 1);

    let decision = SessionAutoResumeDecision {
      resume: vec!["sess-001".to_string()],
      dismiss: vec!["sess-002".to_string()],
      acknowledge: Some(vec!["run-1".to_string()]),
    };
    let decision_json = serde_json::to_value(&decision).expect("serialize decision");
    assert_eq!(decision_json["resume"], json!(["sess-001"]));
    assert_eq!(decision_json["acknowledge"], json!(["run-1"]));

    let cot: CotTranslationSnapshot = serde_json::from_value(json!({
      "maxTextChars": 4000,
      "preferences": { "provider": "bing", "targetLanguage": "auto" },
      "availableProviders": ["google", "bing", "deepseek-official"]
    }))
    .expect("parse cot translation limits");
    assert_eq!(cot.max_text_chars, 4000);
    assert_eq!(cot.preferences.provider, "bing");
    assert_eq!(cot.preferences.target_language, "auto");
    assert_eq!(cot.available_providers.len(), 3);

    let eh_state: ExecHostOptionState = serde_json::from_value(json!({
      "hosts": [
        { "handle": "ssh-gpu", "displayName": "gpu" }
      ],
      "selection": { "host": "ssh-gpu", "cwd": "/srv/app" }
    }))
    .expect("parse exec host state");
    assert_eq!(eh_state.hosts.len(), 1);
    assert_eq!(eh_state.hosts[0].handle, "ssh-gpu");
    assert_eq!(
      eh_state.selection.as_ref().map(|s| s.cwd.as_str()),
      Some("/srv/app")
    );

    let listing: ExecHostOptionListing = serde_json::from_value(json!({
      "path": "/srv/app",
      "root": "/",
      "home": "/home/dev",
      "crumbs": [
        { "name": "/", "path": "/", "hidden": false },
        { "name": "srv", "path": "/srv", "hidden": false },
        { "name": "app", "path": "/srv/app", "hidden": false }
      ],
      "directories": [
        { "name": "src", "path": "/srv/app/src", "hidden": false },
        { "name": ".git", "path": "/srv/app/.git", "hidden": true }
      ],
      "truncated": false
    }))
    .expect("parse exec host directory listing");
    assert_eq!(listing.crumbs.len(), 3);
    assert_eq!(listing.directories.len(), 2);
    assert!(listing.directories[1].hidden);
  }

  #[test]
  fn builds_and_parses_pairing_deep_links_and_rejects_secrets() {
    let link = build_pairing_deep_link(
      "https://dsh.example.dev/",
      "pairCode0123456789abcdef",
      Some("ho_0123456789abcdef"),
    )
    .expect("build valid pairing deep link");
    assert!(link.starts_with("dsh://pair?"));

    let parsed = parse_pairing_deep_link(&link).expect("parse valid pairing link");
    assert_eq!(parsed.server_url, "https://dsh.example.dev");
    assert_eq!(parsed.code, "pairCode0123456789abcdef");
    assert_eq!(parsed.handoff_id.as_deref(), Some("ho_0123456789abcdef"));

    // Rejects permanent token query parameter, non-dsh scheme, embedded userinfo, short code
    assert!(parse_pairing_deep_link("dsh://pair?server=https://dsh.example.dev&code=pairCode0123456789abcdef&token=leaked").is_none());
    assert!(parse_pairing_deep_link("https://dsh.example.dev/pair?server=https://dsh.example.dev&code=pairCode0123456789abcdef").is_none());
    assert!(parse_pairing_deep_link("dsh://pair?server=https://user:pass@dsh.example.dev&code=pairCode0123456789abcdef").is_none());
    assert!(parse_pairing_deep_link("dsh://pair?server=https://dsh.example.dev&code=short").is_none());

    let handoff: SessionHandoffRecord = serde_json::from_value(json!({
      "id": "ho_0123456789abcdef",
      "sessionId": "sess-1",
      "title": "Mobile UX",
      "nodeId": "macbook",
      "nodeName": "My Mac",
      "sourceDevice": "DSH Desktop",
      "workspacePath": "/workspaces/app",
      "createdAt": "2026-12-19T12:00:00Z",
      "expiresAt": "2026-12-19T12:15:00Z"
    }))
    .expect("parse handoff record");
    assert_eq!(handoff.session_id, "sess-1");
    assert_eq!(handoff.node_id.as_deref(), Some("macbook"));
  }
}
