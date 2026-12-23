//! Pure session transcript fold & streaming assistant state model.

use std::collections::HashMap;

use dsh_client_rs::{
  ContentBlock, CreatedWorktree, EnteredWorktree, GoalProjection, GoalSnapshot, InboxWireMessage,
  InboxWireState, KnownContentBlock, KnownStreamChunk, MessageFeedbackItem, ModelSelection,
  PermissionSelection, PlanModeProjection, PresentedFile, SessionAssistantEndOutcome,
  SessionAssistantStreamFrame, SessionEventsPage, SessionFollowFrame, SessionStatsProjection,
  SessionSummary, SessionWireEvent, SessionWireHeader, StreamChunk, SubagentCatalogEntry,
  SubagentIdentityProjection, TeamProjection, TeamTaskView, TokenUsage, TurnOutlineEntry,
  WorktreeCreation,
};
use serde_json::Value;

/// One rendered tool invocation inside an assistant turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolCallView {
  pub id: String,
  pub name: String,
  pub arguments: String,
}

/// One member agent started inside a `tool-workflow` run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowRunMemberView {
  pub seq: u64,
  pub label: String,
  pub phase: Option<String>,
  pub child_id: String,
  /// `"running" | "completed" | "failed" | "cancelled"`
  pub status: String,
}

/// One folded top-level `tool-workflow` run rendered as a collapsible transcript card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowRunView {
  pub run_id: String,
  pub name: String,
  /// `"running" | "completed" | "failed" | "cancelled"`
  pub status: String,
  pub members: Vec<WorkflowRunMemberView>,
}

/// One settled item in the session conversation timeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TranscriptEntry {
  User {
    seq: u64,
    message_id: Option<String>,
    text: String,
    attachments: Vec<String>,
  },
  Assistant {
    seq: u64,
    message_id: Option<String>,
    reasoning: Option<String>,
    text: String,
    tool_calls: Vec<ToolCallView>,
    usage: Option<TokenUsage>,
    interrupted: bool,
  },
  ToolResult {
    seq: u64,
    tool_call_id: String,
    tool_name: Option<String>,
    is_error: bool,
    output: String,
  },
  SystemNote {
    seq: u64,
    label: String,
    detail: String,
  },
  /// Non-user context or `<system-reminder>` injected into model history (`user/message` with `source.kind != "user"`).
  ContextInjection {
    seq: u64,
    source_kind: String,
    label: Option<String>,
    text: String,
  },
  WorkspaceChanges {
    seq: u64,
    turn: u64,
  },
  Deliverables {
    seq: u64,
    turn: u64,
    call_id: String,
    files: Vec<PresentedFile>,
  },
  WorkflowRun {
    seq: u64,
    run: WorkflowRunView,
  },
}

impl TranscriptEntry {
  pub fn seq(&self) -> u64 {
    match self {
      Self::User { seq, .. }
      | Self::Assistant { seq, .. }
      | Self::ToolResult { seq, .. }
      | Self::SystemNote { seq, .. }
      | Self::ContextInjection { seq, .. }
      | Self::WorkspaceChanges { seq, .. }
      | Self::Deliverables { seq, .. }
      | Self::WorkflowRun { seq, .. } => *seq,
    }
  }
}

/// Live in-flight streaming assistant attempt before `assistant/message` commits.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StreamingDraft {
  pub attempt_id: String,
  pub turn: u64,
  pub step: u64,
  pub reasoning: String,
  pub text: String,
  pub tool_calls: Vec<ToolCallView>,
  pub usage: Option<TokenUsage>,
}

impl StreamingDraft {
  fn apply_chunk(&mut self, chunk: &StreamChunk) {
    let StreamChunk::Known(known) = chunk else {
      return;
    };
    match known {
      KnownStreamChunk::TextDelta { text, .. } => {
        self.text.push_str(text);
      }
      KnownStreamChunk::ReasoningDelta { text, .. } => {
        self.reasoning.push_str(text);
      }
      KnownStreamChunk::ToolCallDelta {
        id,
        name,
        arguments_delta,
        ..
      } => {
        if let Some(existing) = self.tool_calls.iter_mut().find(|tc| &tc.id == id) {
          if let Some(n) = name
            && !n.is_empty()
          {
            existing.name = n.clone();
          }
          existing.arguments.push_str(arguments_delta);
        } else {
          self.tool_calls.push(ToolCallView {
            id: id.clone(),
            name: name.clone().unwrap_or_else(|| "tool".to_string()),
            arguments: arguments_delta.clone(),
          });
        }
      }
      KnownStreamChunk::Usage { usage } => {
        self.usage = Some(usage.clone());
      }
      KnownStreamChunk::BlockStart { .. }
      | KnownStreamChunk::BlockEnd { .. }
      | KnownStreamChunk::Finish { .. } => {}
    }
  }
}

/// Apply one `SessionAssistantStreamFrame` onto an isolated `Option<StreamingDraft>` slot.
/// Returns `true` when the frame marks an active streaming attempt (`Start` or `Chunk`).
pub fn apply_assistant_stream_frame(
  slot: &mut Option<StreamingDraft>,
  frame: SessionAssistantStreamFrame,
) -> bool {
  match frame {
    SessionAssistantStreamFrame::Start {
      attempt_id,
      turn,
      step,
      ..
    } => {
      *slot = Some(StreamingDraft {
        attempt_id,
        turn,
        step,
        ..StreamingDraft::default()
      });
      true
    }
    SessionAssistantStreamFrame::Chunk {
      attempt_id, chunk, ..
    } => {
      let draft = slot.get_or_insert_with(|| StreamingDraft {
        attempt_id: attempt_id.clone(),
        ..StreamingDraft::default()
      });
      if draft.attempt_id != attempt_id {
        *draft = StreamingDraft {
          attempt_id,
          ..StreamingDraft::default()
        };
      }
      draft.apply_chunk(&chunk);
      true
    }
    SessionAssistantStreamFrame::End {
      attempt_id,
      outcome,
      ..
    } => {
      let should_clear = slot.as_ref().is_some_and(|d| d.attempt_id == attempt_id);
      if should_clear {
        match outcome {
          SessionAssistantEndOutcome::Committed { .. }
          | SessionAssistantEndOutcome::Abandoned => {
            *slot = None;
          }
        }
      }
      false
    }
  }
}

/// One queued prompt waiting in the session inbox (`next-turn` or `next-step`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedMessageView {
  pub id: String,
  pub text: String,
  pub attachments: Vec<String>,
  pub editable: bool,
  /// False for internal plugin-injected notices (e.g. `plan-mode`, `working-directory`),
  /// which remain tracked in the wire queue for splice index alignment but are hidden from
  /// the user's editable Queue Dock.
  pub user_visible: bool,
}

impl QueuedMessageView {
  fn from_wire(msg: &InboxWireMessage) -> Self {
    let blocks = parse_content_blocks(Some(&Value::Array(msg.content.clone())));
    let (text, attachments) = extract_user_content(&blocks);
    let user_visible = match msg.source.as_ref() {
      None => true,
      Some(src) => src
        .get("kind")
        .and_then(Value::as_str)
        .is_none_or(|kind| kind == "user"),
    };
    let editable = user_visible
      && attachments.is_empty()
      && blocks
        .iter()
        .all(|b| matches!(b, ContentBlock::Known(KnownContentBlock::Text { .. })));
    Self {
      id: msg.id.clone(),
      text,
      attachments,
      editable,
      user_visible,
    }
  }
}

/// Compact Git Worktree isolation indicator derived from session projections/events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeBadgeInfo {
  pub branch: String,
  pub path: String,
  pub repository_root: String,
  /// True when the session's current working directory is inside this linked worktree checkout.
  pub active_inside: bool,
  /// False when inherited from a forked ancestor session rather than created by this session.
  pub owned: bool,
}

/// Maximum number of raw `SessionWireEvent` records retained per session for the read-only Event Inspector.
pub const MAX_RAW_EVENTS: usize = 300;

/// One bounded raw session event retained for read-only developer protocol inspection.
#[derive(Debug, Clone, PartialEq)]
pub struct RawSessionEventRecord {
  pub seq: u64,
  pub time: u64,
  pub kind: String,
  pub summary: String,
  pub data: Value,
}

/// One task node inside an experimental `timeline` projection tree.
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineTaskView {
  pub id: String,
  #[serde(default)]
  pub parent: Option<String>,
  #[serde(default)]
  pub title: String,
  #[serde(default)]
  pub description: String,
  /// `"pending" | "active" | "paused" | "blocked" | "done" | "retired"`
  #[serde(default)]
  pub status: String,
  #[serde(default)]
  pub done: [f64; 2],
  #[serde(default)]
  pub priority: Option<String>,
  #[serde(default)]
  pub note: String,
}

impl TimelineTaskView {
  /// Clamped fractional completion `0.0..=1.0`, safe against zero/NaN denominators.
  pub fn progress_ratio(&self) -> f64 {
    let denom = self.done[1];
    if denom.is_finite() && denom > 0.0 && self.done[0].is_finite() {
      (self.done[0] / denom).clamp(0.0, 1.0)
    } else if self.status == "done" {
      1.0
    } else {
      0.0
    }
  }
}

/// One hierarchical task tree inside `projections.timeline`.
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineTreeView {
  pub id: String,
  #[serde(default)]
  pub title: String,
  #[serde(default)]
  pub description: String,
  #[serde(default)]
  pub tasks: Vec<TimelineTaskView>,
}

impl TimelineTreeView {
  /// Count `(done, active_total)` excluding `"retired"` tasks.
  pub fn completed_and_total(&self) -> (usize, usize) {
    let mut done = 0usize;
    let mut total = 0usize;
    for t in &self.tasks {
      if t.status == "retired" {
        continue;
      }
      total += 1;
      if t.status == "done" {
        done += 1;
      }
    }
    (done, total)
  }
}

/// Progress summary groups inside one `timeline` interval report.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineReportSummary {
  #[serde(default)]
  pub progress: Vec<String>,
  #[serde(default)]
  pub uncertainties: Vec<String>,
  #[serde(default)]
  pub user_actions: Vec<String>,
}

/// One interval/stage summary report emitted by `@deepseek-ai/dsh-timeline`.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineIntervalReport {
  pub id: String,
  #[serde(default)]
  pub level: u8,
  #[serde(default)]
  pub start: u64,
  #[serde(default)]
  pub end: u64,
  #[serde(default)]
  pub tool_count: u64,
  #[serde(default)]
  pub covered: u64,
  #[serde(default)]
  pub summary: TimelineReportSummary,
}

/// Wire view of the optional `timeline` session projection (`projections["timeline"]`).
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineProjectionView {
  #[serde(default)]
  pub trees: Vec<TimelineTreeView>,
  #[serde(default)]
  pub active_tree_id: Option<String>,
  #[serde(default)]
  pub reports: Vec<TimelineIntervalReport>,
  #[serde(default)]
  pub error: Option<String>,
}

impl TimelineProjectionView {
  pub fn is_empty(&self) -> bool {
    self.trees.is_empty() && self.reports.is_empty() && self.error.is_none()
  }

  pub fn active_tree(&self) -> Option<&TimelineTreeView> {
    if let Some(active_id) = self.active_tree_id.as_deref()
      && let Some(found) = self.trees.iter().find(|t| t.id == active_id)
    {
      return Some(found);
    }
    self.trees.last()
  }
}

/// Complete client-side conversation state for one followed session.
#[derive(Debug, Clone, Default)]
pub struct TranscriptState {
  pub session_id: String,
  pub header: Option<SessionWireHeader>,
  pub cursor: u64,
  pub oldest_seq: Option<u64>,
  pub has_more: bool,
  pub running: bool,
  pub title: Option<String>,
  pub working_directory: Option<String>,
  pub worktrees: Vec<WorktreeCreation>,
  pub entered_worktrees: Vec<EnteredWorktree>,
  pub selected_model: Option<ModelSelection>,
  pub permission_preset: Option<String>,
  pub plan_mode: PlanModeProjection,
  pub goal: Option<GoalProjection>,
  pub timeline: Option<TimelineProjectionView>,
  pub subagent_catalog: Vec<SubagentCatalogEntry>,
  pub subagent_identity: Option<SubagentIdentityProjection>,
  pub agent_team: Option<TeamProjection>,
  pub session_stats: Option<SessionStatsProjection>,
  pub turn_outline: Vec<TurnOutlineEntry>,
  pub side_conversations: Vec<String>,
  pub queued_next_turn: Vec<QueuedMessageView>,
  pub queued_next_step: Vec<QueuedMessageView>,
  pub feedback: HashMap<String, MessageFeedbackItem>,
  pub entries: Vec<TranscriptEntry>,
  pub raw_events: Vec<RawSessionEventRecord>,
  pub streaming: Option<StreamingDraft>,
  tool_names: HashMap<String, String>,
  command_seqs: HashMap<String, (u64, String)>,
}

impl TranscriptState {
  pub fn new(session_id: impl Into<String>) -> Self {
    Self {
      session_id: session_id.into(),
      ..Self::default()
    }
  }

  /// Apply one `session/follow` downlink frame (`snapshot`, `event`, or `assistant-stream`).
  pub fn apply_follow_frame(&mut self, frame: SessionFollowFrame) {
    match frame {
      SessionFollowFrame::Snapshot {
        header,
        cursor,
        records,
        has_more,
        projections,
        assistant_stream,
      } => {
        self.session_id = header.id.clone();
        self.header = Some(header);
        self.cursor = cursor;
        self.has_more = has_more;
        self.entries.clear();
        self.raw_events.clear();
        self.tool_names.clear();
        self.command_seqs.clear();
        self.oldest_seq = None;
        self.running = false;
        self.streaming = None;
        self.permission_preset = None;
        self.plan_mode = PlanModeProjection::default();
        self.goal = None;
        self.timeline = None;
        self.subagent_catalog.clear();
        self.subagent_identity = None;
        self.agent_team = None;
        self.session_stats = None;
        self.turn_outline.clear();
        self.working_directory = self.header.as_ref().and_then(|h| h.cwd.clone());
        self.worktrees.clear();
        self.entered_worktrees.clear();
        self.queued_next_turn.clear();
        self.queued_next_step.clear();
        self.feedback.clear();

        // Extract title, working directory, worktree, model, permission, plan, goal, subagent, team, and inbox projections from snapshot baseline.
        if let Some(title) = extract_title_from_projections(&projections.values) {
          self.title = Some(title);
        }
        if let Some(wd) = extract_working_directory_from_projections(&projections.values) {
          self.working_directory = Some(wd);
        }
        if let Some(wt) = extract_worktrees_from_projections(&projections.values) {
          self.worktrees = wt;
        }
        if let Some(model) = extract_model_from_projections(&projections.values) {
          self.selected_model = Some(model);
        }
        if let Some(perm) = extract_permission_from_projections(&projections.values) {
          self.permission_preset = Some(perm.current_value);
        }
        let plan_seeded_upto = if let Some(plan) = extract_plan_from_projections(&projections.values)
        {
          self.plan_mode = plan;
          Some(projections.as_of_seq)
        } else {
          None
        };
        if let Some(goal) = extract_goal_from_projections(&projections.values) {
          self.goal = Some(goal);
        }
        if let Some(tl) = extract_timeline_from_projections(&projections.values) {
          self.timeline = Some(tl);
        }
        if let Some(catalog) = extract_subagent_catalog_from_projections(&projections.values) {
          self.subagent_catalog = catalog;
        }
        if let Some(identity) = extract_subagent_identity_from_projections(&projections.values) {
          self.subagent_identity = Some(identity);
        }
        if let Some(team) = extract_agent_team_from_projections(&projections.values) {
          self.agent_team = Some(team);
        }
        if let Some(stats) = extract_session_stats_from_projections(&projections.values) {
          self.session_stats = Some(stats);
        }
        if let Some(outline) = extract_turn_outline_from_projections(&projections.values) {
          self.turn_outline = outline;
        }
        if let Some(sides) = extract_side_conversations_from_projections(&projections.values) {
          self.side_conversations = sides;
        }
        let inbox_seeded_upto =
          if let Some(inbox) = extract_inbox_from_projections(&projections.values) {
            self.queued_next_turn = inbox
              .next_turn
              .iter()
              .map(QueuedMessageView::from_wire)
              .collect();
            self.queued_next_step = inbox
              .next_step
              .iter()
              .map(QueuedMessageView::from_wire)
              .collect();
            Some(projections.as_of_seq)
          } else {
            None
          };

        for record in records {
          self.ingest_event(record.event, false, inbox_seeded_upto, plan_seeded_upto);
        }
        self.entries.sort_by_key(TranscriptEntry::seq);

        if let Some(baseline) = assistant_stream
          && let Some(active) = baseline.active_attempt
        {
          let mut draft = StreamingDraft {
            attempt_id: active.attempt_id,
            turn: active.turn,
            step: active.step,
            ..StreamingDraft::default()
          };
          for raw in active.stream {
            if let Ok(chunk) = serde_json::from_value::<StreamChunk>(raw) {
              draft.apply_chunk(&chunk);
            }
          }
          self.running = true;
          self.streaming = Some(draft);
        }
      }
      SessionFollowFrame::Event { event } => {
        if event.seq > self.cursor {
          self.cursor = event.seq;
        }
        self.ingest_event(event, false, None, None);
      }
      SessionFollowFrame::AssistantStream { frame } => {
        self.apply_stream_frame(frame);
      }
    }
  }

  /// Refresh whole-session stats and turn outline from an explicit `session/projections` response.
  pub fn apply_stats_and_outline_from_projections(
    &mut self,
    values: &std::collections::BTreeMap<String, Value>,
  ) {
    if let Some(stats) = extract_session_stats_from_projections(values) {
      self.session_stats = Some(stats);
    }
    if let Some(outline) = extract_turn_outline_from_projections(values) {
      self.turn_outline = outline;
    }
    if let Some(sides) = extract_side_conversations_from_projections(values) {
      self.side_conversations = sides;
    }
    if let Some(wd) = extract_working_directory_from_projections(values) {
      self.working_directory = Some(wd);
    }
    if let Some(wt) = extract_worktrees_from_projections(values) {
      self.worktrees = wt;
    }
    if let Some(tl) = extract_timeline_from_projections(values) {
      self.timeline = Some(tl);
    }
  }

  /// Effective session working directory (latest `workspace-root/change` or snapshot header `cwd`).
  pub fn effective_cwd(&self) -> Option<&str> {
    self
      .working_directory
      .as_deref()
      .or_else(|| self.header.as_ref().and_then(|h| h.cwd.as_deref()))
  }

  /// Resolve the most relevant Git Worktree badge for this session (prefers the deepest checkout
  /// currently containing `effective_cwd()`, otherwise falls back to the latest created/entered worktree).
  pub fn worktree_badge(&self) -> Option<WorktreeBadgeInfo> {
    resolve_worktree_badge(
      &self.worktrees,
      &self.entered_worktrees,
      self.effective_cwd(),
    )
  }

  /// Sum input, output, and cached tokens across currently loaded assistant messages.
  pub fn computed_token_totals(&self) -> (u64, u64, u64) {
    let mut input = 0u64;
    let mut output = 0u64;
    let mut cached = 0u64;
    for entry in &self.entries {
      if let TranscriptEntry::Assistant {
        usage: Some(u), ..
      } = entry
      {
        input = input.saturating_add(u.input_tokens);
        output = output.saturating_add(u.output_tokens);
        cached = cached.saturating_add(u.cache_read_tokens.unwrap_or(0));
      }
    }
    (input, output, cached)
  }

  /// User-submitted `next-turn` queued messages (excluding internal plugin notices).
  pub fn visible_queued_next_turn(&self) -> Vec<QueuedMessageView> {
    self
      .queued_next_turn
      .iter()
      .filter(|m| m.user_visible)
      .cloned()
      .collect()
  }

  /// User-submitted `next-step` steer messages (excluding internal plugin notices).
  pub fn visible_queued_next_step(&self) -> Vec<QueuedMessageView> {
    self
      .queued_next_step
      .iter()
      .filter(|m| m.user_visible)
      .cloned()
      .collect()
  }

  /// Prepend an older history page retrieved from `session/events`.
  pub fn prepend_page(&mut self, page: SessionEventsPage) {
    self.has_more = page.has_more;
    for record in page.records {
      self.ingest_event(record.event, true, None, None);
    }
    self.entries.sort_by_key(TranscriptEntry::seq);
  }

  fn apply_stream_frame(&mut self, frame: SessionAssistantStreamFrame) {
    if apply_assistant_stream_frame(&mut self.streaming, frame) {
      self.running = true;
    }
  }

  fn ingest_event(
    &mut self,
    event: SessionWireEvent,
    is_backfill: bool,
    skip_inbox_upto: Option<u64>,
    skip_plan_upto: Option<u64>,
  ) {
    let seq = event.seq;
    self.oldest_seq = Some(match self.oldest_seq {
      Some(prev) => prev.min(seq),
      None => seq,
    });
    self.record_raw_event(&event);

    match event.kind.as_str() {
      "turn/start" => {
        if !is_backfill {
          self.running = true;
          let turn_num = event
            .data
            .get("turn")
            .and_then(Value::as_u64)
            .unwrap_or_else(|| self.turn_outline.last().map_or(1, |e| e.turn.saturating_add(1)));
          if !self.turn_outline.iter().any(|e| e.turn == turn_num) {
            self.turn_outline.push(TurnOutlineEntry {
              turn: turn_num,
              seq,
              prompt: String::new(),
              response: String::new(),
            });
          }
        }
      }
      "turn/end" => {
        if !is_backfill {
          self.running = false;
          self.streaming = None;
        }
        if let Some((label, detail)) = parse_turn_end_reason(event.data.get("reason")) {
          self.push_unique(TranscriptEntry::SystemNote { seq, label, detail });
        }
      }
      "session/title" | "title/set" => {
        if let Some(title) = event.data.get("title").and_then(Value::as_str)
          && !title.trim().is_empty()
        {
          self.title = Some(title.to_string());
        }
      }
      "model/selected" | "session/model" => {
        if let Ok(sel) = serde_json::from_value::<ModelSelection>(event.data.clone()) {
          self.selected_model = Some(sel);
        } else if let Some(selected) = event.data.get("selected")
          && let Ok(sel) = serde_json::from_value::<ModelSelection>(selected.clone())
        {
          self.selected_model = Some(sel);
        }
      }
      "permission/preset" => {
        if let Some(preset) = event.data.get("preset").and_then(Value::as_str)
          && !preset.trim().is_empty()
        {
          self.permission_preset = Some(preset.to_string());
        }
      }
      "agent/inbox/spliced" => {
        let already_in_projection = skip_inbox_upto.is_some_and(|upto| seq <= upto);
        if !is_backfill && !already_in_projection {
          self.apply_inbox_splice(&event.data);
        }
      }
      "user/message" => {
        let source = event.data.get("source");
        let source_kind = source.and_then(|s| s.get("kind")).and_then(Value::as_str);
        if !is_backfill
          && let Some(src) = source
          && source_kind == Some("goal")
          && let (Some(goal_id), Some(round)) = (
            src.get("goalId").and_then(Value::as_str),
            src.get("round").and_then(Value::as_u64),
          )
          && let Some(active_goal) = self.goal.as_mut()
          && active_goal.goal.id == goal_id
        {
          active_goal.rounds_started = active_goal.rounds_started.max(round);
        }
        let blocks = parse_content_blocks(
          event
            .data
            .get("content")
            .or_else(|| event.data.get("message").and_then(|m| m.get("content"))),
        );
        let (text, attachments) = extract_user_content(&blocks);
        let is_human_user = source_kind.is_none() || source_kind == Some("user");
        if is_human_user {
          if !is_backfill
            && !text.is_empty()
            && let Some(last_turn) = self.turn_outline.last_mut()
            && last_turn.prompt.is_empty()
          {
            last_turn.prompt = preview_line(&text, 120);
          }
          let user_msg_obj = event.data.get("message").unwrap_or(&event.data);
          let message_id = user_msg_obj
            .get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(String::from);
          if !text.is_empty() || !attachments.is_empty() {
            self.push_unique(TranscriptEntry::User {
              seq,
              message_id,
              text,
              attachments,
            });
          }
        } else if let Some(kind) = source_kind {
          if kind == "retry" && text.is_empty() && attachments.is_empty() {
            self.push_unique(TranscriptEntry::SystemNote {
              seq,
              label: "retry".to_string(),
              detail: String::new(),
            });
          } else if !text.is_empty() {
            let label = extract_context_injection_label(source, kind);
            let cleaned = strip_system_reminder_wrapper(&text);
            self.push_unique(TranscriptEntry::ContextInjection {
              seq,
              source_kind: kind.to_string(),
              label,
              text: cleaned,
            });
          }
        }
      }
      "assistant/message" => {
        if !is_backfill {
          self.streaming = None;
        }
        let msg = event.data.get("message").unwrap_or(&event.data);
        let message_id = msg
          .get("id")
          .and_then(Value::as_str)
          .map(String::from);
        let blocks = parse_content_blocks(msg.get("content"));
        let mut text_parts = Vec::new();
        let mut reasoning_parts = Vec::new();
        let mut tool_calls = Vec::new();
        for block in blocks {
          match block {
            ContentBlock::Known(KnownContentBlock::Text { text }) => {
              if !text.is_empty() {
                text_parts.push(text);
              }
            }
            ContentBlock::Known(KnownContentBlock::Reasoning { text }) => {
              if !text.is_empty() {
                reasoning_parts.push(text);
              }
            }
            ContentBlock::Known(KnownContentBlock::ToolCall {
              id,
              name,
              arguments,
            }) => {
              self.tool_names.insert(id.clone(), name.clone());
              tool_calls.push(ToolCallView {
                id,
                name,
                arguments,
              });
            }
            ContentBlock::Known(KnownContentBlock::ToolAddition { tool_name }) => {
              text_parts.push(format!("[工具已添加: {tool_name}]"));
            }
            ContentBlock::Known(KnownContentBlock::ToolRemoval { tool_name }) => {
              text_parts.push(format!("[工具已移除: {tool_name}]"));
            }
            ContentBlock::Known(KnownContentBlock::Image { .. }) => {
              text_parts.push("[图片内容]".to_string());
            }
            ContentBlock::Known(KnownContentBlock::File { .. }) => {
              text_parts.push("[文件内容]".to_string());
            }
            ContentBlock::Unknown(_) => {}
          }
        }
        let usage = event
          .data
          .get("usage")
          .and_then(|u| serde_json::from_value::<TokenUsage>(u.clone()).ok());
        let interrupted = event
          .data
          .get("interrupted")
          .and_then(Value::as_bool)
          .unwrap_or(false);
        let reasoning = if reasoning_parts.is_empty() {
          None
        } else {
          Some(reasoning_parts.join("\n"))
        };
        self.push_unique(TranscriptEntry::Assistant {
          seq,
          message_id,
          reasoning,
          text: text_parts.join("\n"),
          tool_calls,
          usage,
          interrupted,
        });
      }
      "tool/call" => {
        if let (Some(call_id), Some(name)) = (
          event.data.get("callId").and_then(Value::as_str),
          event.data.get("name").and_then(Value::as_str),
        ) {
          self.tool_names.insert(call_id.to_string(), name.to_string());
        }
      }
      "tool/result" => {
        let msg = event.data.get("message").unwrap_or(&event.data);
        let tool_call_id = msg
          .get("toolCallId")
          .or_else(|| event.data.get("callId"))
          .and_then(Value::as_str)
          .unwrap_or("unknown")
          .to_string();
        let is_error = msg
          .get("isError")
          .and_then(Value::as_bool)
          .unwrap_or(false)
          || event.data.get("error").is_some_and(|v| !v.is_null());
        let blocks = parse_content_blocks(msg.get("content"));
        let mut output = extract_plain_text(&blocks);
        if output.is_empty()
          && let Some(err) = event.data.get("error")
          && !err.is_null()
        {
          output = format_json_compact(err);
        }
        let tool_name = self.tool_names.get(&tool_call_id).cloned().or_else(|| {
          event
            .data
            .get("name")
            .and_then(Value::as_str)
            .map(String::from)
        });
        self.push_unique(TranscriptEntry::ToolResult {
          seq,
          tool_call_id,
          tool_name,
          is_error,
          output,
        });
      }
      "approval/asked" => {
        let tool = event
          .data
          .get("toolName")
          .and_then(Value::as_str)
          .unwrap_or("tool");
        let reason = event
          .data
          .get("reason")
          .and_then(Value::as_str)
          .unwrap_or("");
        self.push_unique(TranscriptEntry::SystemNote {
          seq,
          label: format!("请求审批 · {tool}"),
          detail: reason.to_string(),
        });
      }
      "approval/decided" => {
        let outcome = event
          .data
          .get("outcome")
          .and_then(Value::as_str)
          .unwrap_or("decided");
        self.push_unique(TranscriptEntry::SystemNote {
          seq,
          label: "审批结果".to_string(),
          detail: outcome.to_string(),
        });
      }
      "command/run" => {
        let cmd_id = event
          .data
          .get("commandId")
          .and_then(Value::as_str)
          .unwrap_or("")
          .to_string();
        let name = event
          .data
          .get("name")
          .and_then(Value::as_str)
          .unwrap_or("command");
        let args = event
          .data
          .get("args")
          .and_then(Value::as_str)
          .unwrap_or("")
          .trim();
        let label = if args.is_empty() {
          format!("/{name}")
        } else {
          format!("/{name} {args}")
        };
        if !cmd_id.is_empty() {
          self.command_seqs.insert(cmd_id, (seq, label.clone()));
        }
        self.push_unique(TranscriptEntry::SystemNote {
          seq,
          label,
          detail: "执行中...".to_string(),
        });
      }
      "command/done" => {
        let cmd_id = event
          .data
          .get("commandId")
          .and_then(Value::as_str)
          .unwrap_or("");
        let kind = event
          .data
          .get("kind")
          .and_then(Value::as_str)
          .unwrap_or("success");
        let text = event
          .data
          .get("text")
          .and_then(Value::as_str)
          .unwrap_or("")
          .trim();
        let detail = match (kind, text.is_empty()) {
          ("error", false) => format!("错误：{text}"),
          ("error", true) => "执行失败".to_string(),
          (_, false) => text.to_string(),
          (_, true) => "已完成".to_string(),
        };
        if let Some((run_seq, label)) = self.command_seqs.get(cmd_id).cloned() {
          self.push_unique(TranscriptEntry::SystemNote {
            seq: run_seq,
            label,
            detail,
          });
        } else {
          self.push_unique(TranscriptEntry::SystemNote {
            seq,
            label: "斜杠命令".to_string(),
            detail,
          });
        }
      }
      "plan/mode" => {
        let already_in_projection = skip_plan_upto.is_some_and(|upto| seq <= upto);
        if !already_in_projection
          && let Some(active) = event.data.get("active").and_then(Value::as_bool)
        {
          self.plan_mode = PlanModeProjection {
            active,
            pending: false,
          };
        }
      }
      "plugin:client-ui-sidechat/forked" => {
        let source_id = event
          .data
          .get("sourceId")
          .and_then(Value::as_str)
          .unwrap_or("");
        let child_id = event
          .data
          .get("childId")
          .and_then(Value::as_str)
          .unwrap_or("");
        if !child_id.is_empty()
          && (self.session_id.is_empty() || source_id == self.session_id)
          && !self.side_conversations.iter().any(|id| id == child_id)
        {
          self.side_conversations.push(child_id.to_string());
        }
      }
      "workspace-root/change" => {
        if !is_backfill
          && let Some(cwd) = event.data.get("cwd").and_then(Value::as_str)
          && !cwd.trim().is_empty()
        {
          self.working_directory = Some(cwd.to_string());
        }
      }
      "plugin:worktree/created" => {
        if let Ok(wt) = serde_json::from_value::<CreatedWorktree>(event.data.clone()) {
          if !self.worktrees.iter().any(|c| c.worktree.path == wt.path) {
            self.worktrees.push(WorktreeCreation {
              worktree: wt.clone(),
              owned: true,
            });
          }
          if !is_backfill {
            self.working_directory = Some(wt.path.clone());
          }
          self.push_unique(TranscriptEntry::SystemNote {
            seq,
            label: format!("⎇ 创建并进入 Worktree · {}", wt.branch),
            detail: wt.path,
          });
        }
      }
      "plugin:worktree/entered" => {
        if let Ok(ent) = serde_json::from_value::<EnteredWorktree>(event.data.clone()) {
          self.entered_worktrees.retain(|e| e.path != ent.path);
          self.entered_worktrees.push(ent.clone());
          if !is_backfill {
            self.working_directory = Some(ent.path.clone());
          }
          let branch_label = ent.branch.as_deref().unwrap_or("detached");
          self.push_unique(TranscriptEntry::SystemNote {
            seq,
            label: format!("⎇ 进入 Worktree · {branch_label}"),
            detail: ent.path,
          });
        }
      }
      "goal/change" => {
        if !is_backfill {
          let op = event
            .data
            .get("operation")
            .and_then(Value::as_str)
            .unwrap_or("");
          if op == "clear" {
            self.goal = None;
          } else if let Some(goal_val) = event.data.get("goal")
            && let Ok(goal_snap) = serde_json::from_value::<GoalSnapshot>(goal_val.clone())
          {
            let rounds_started = event
              .data
              .get("roundsStarted")
              .and_then(Value::as_u64)
              .unwrap_or(0);
            let created_at = event
              .data
              .get("createdAt")
              .and_then(Value::as_u64)
              .unwrap_or(0);
            let updated_at = event
              .data
              .get("updatedAt")
              .and_then(Value::as_u64)
              .unwrap_or(0);
            self.goal = Some(GoalProjection {
              goal: goal_snap,
              rounds_started,
              created_at,
              updated_at,
            });
          }
        }
      }
      "feedback/message-put" => {
        if let Some(item_val) = event.data.get("item")
          && let Ok(item) = serde_json::from_value::<MessageFeedbackItem>(item_val.clone())
        {
          self.feedback.insert(item.message_id.clone(), item);
        }
      }
      "feedback/message-delete" => {
        if let Some(mid) = event.data.get("messageId").and_then(Value::as_str) {
          self.feedback.remove(mid);
        }
      }
      "workspace/changes" => {
        if let Some(turn) = event.data.get("turn").and_then(Value::as_u64) {
          // Per official workspace-changes semantics, a later event for the same turn replaces earlier ones.
          let existing_newer = self.entries.iter().any(|e| {
            matches!(e, TranscriptEntry::WorkspaceChanges { seq: s, turn: t } if *t == turn && *s > seq)
          });
          if !existing_newer {
            self.entries.retain(|e| {
              !matches!(e, TranscriptEntry::WorkspaceChanges { turn: t, .. } if *t == turn)
            });
            self.push_unique(TranscriptEntry::WorkspaceChanges { seq, turn });
          }
        }
      }
      "deliverables/presented" => {
        let turn = event.data.get("turn").and_then(Value::as_u64).unwrap_or(0);
        let call_id = event
          .data
          .get("callId")
          .and_then(Value::as_str)
          .unwrap_or("")
          .to_string();
        let files = event
          .data
          .get("files")
          .and_then(|v| serde_json::from_value::<Vec<PresentedFile>>(v.clone()).ok())
          .unwrap_or_default();
        if !files.is_empty() {
          self.push_unique(TranscriptEntry::Deliverables {
            seq,
            turn,
            call_id,
            files,
          });
        }
      }
      "subagent/catalog" => {
        if let (Some(child_id), Some(mode)) = (
          event.data.get("childId").and_then(Value::as_str),
          event.data.get("mode").and_then(Value::as_str),
        ) {
          let created_at = event
            .data
            .get("childCreatedAt")
            .and_then(Value::as_u64)
            .unwrap_or(event.time);
          let label = event
            .data
            .get("label")
            .and_then(Value::as_str)
            .map(String::from);
          let name = event
            .data
            .get("name")
            .and_then(Value::as_str)
            .map(String::from);
          let entry = SubagentCatalogEntry {
            id: child_id.to_string(),
            created_at,
            mode: mode.to_string(),
            label,
            name,
          };
          if let Some(existing) = self.subagent_catalog.iter_mut().find(|e| e.id == child_id) {
            *existing = entry;
          } else {
            self.subagent_catalog.push(entry);
          }
        }
      }
      "team/mode" => {
        if !is_backfill
          && let Some(enabled) = event.data.get("enabled").and_then(Value::as_bool)
        {
          match self.agent_team.as_mut() {
            Some(team) => team.enabled = enabled,
            None => {
              self.agent_team = Some(TeamProjection {
                enabled,
                tasks: Vec::new(),
                failure: None,
              });
            }
          }
        }
      }
      "team/task" => {
        if !is_backfill
          && let Some(task_val) = event.data.get("task")
          && let Ok(task) = serde_json::from_value::<TeamTaskView>(task_val.clone())
        {
          let team = self.agent_team.get_or_insert_with(|| TeamProjection {
            enabled: true,
            tasks: Vec::new(),
            failure: None,
          });
          if task.status == "deleted" {
            team.tasks.retain(|t| t.id != task.id);
          } else if let Some(existing) = team.tasks.iter_mut().find(|t| t.id == task.id) {
            if task.revision >= existing.revision {
              *existing = task;
            }
          } else {
            team.tasks.push(task);
          }
          recompute_team_task_readiness(&mut team.tasks);
        }
      }
      "tool-workflow/run-start" => {
        if let (Some(run_id), Some(name)) = (
          event.data.get("runId").and_then(Value::as_str),
          event.data.get("name").and_then(Value::as_str),
        ) {
          let exists = self.entries.iter().any(|e| {
            matches!(e, TranscriptEntry::WorkflowRun { run, .. } if run.run_id == run_id)
          });
          if !exists {
            self.push_unique(TranscriptEntry::WorkflowRun {
              seq,
              run: WorkflowRunView {
                run_id: run_id.to_string(),
                name: name.to_string(),
                status: "running".to_string(),
                members: Vec::new(),
              },
            });
          }
        }
      }
      "tool-workflow/agent-start" => {
        if let (Some(run_id), Some(member_seq), Some(label), Some(child_id)) = (
          event.data.get("runId").and_then(Value::as_str),
          event.data.get("seq").and_then(Value::as_u64),
          event.data.get("label").and_then(Value::as_str),
          event.data.get("childId").and_then(Value::as_str),
        ) {
          let phase = event
            .data
            .get("phase")
            .and_then(Value::as_str)
            .map(String::from);
          if let Some(TranscriptEntry::WorkflowRun { run, .. }) = self.entries.iter_mut().find(|e| {
            matches!(e, TranscriptEntry::WorkflowRun { run, .. } if run.run_id == run_id)
          }) && !run.members.iter().any(|m| m.seq == member_seq)
          {
            run.members.push(WorkflowRunMemberView {
              seq: member_seq,
              label: label.to_string(),
              phase,
              child_id: child_id.to_string(),
              status: "running".to_string(),
            });
          }
        }
      }
      "tool-workflow/agent-end" => {
        if let (Some(run_id), Some(member_seq), Some(outcome)) = (
          event.data.get("runId").and_then(Value::as_str),
          event.data.get("seq").and_then(Value::as_u64),
          event.data.get("outcome").and_then(Value::as_str),
        ) && let Some(TranscriptEntry::WorkflowRun { run, .. }) =
          self.entries.iter_mut().find(|e| {
            matches!(e, TranscriptEntry::WorkflowRun { run, .. } if run.run_id == run_id)
          })
          && let Some(member) = run.members.iter_mut().find(|m| m.seq == member_seq)
        {
          member.status = outcome.to_string();
        }
      }
      "tool-workflow/run-end" => {
        if let (Some(run_id), Some(stop_reason)) = (
          event.data.get("runId").and_then(Value::as_str),
          event.data.get("stopReason").and_then(Value::as_str),
        ) && let Some(TranscriptEntry::WorkflowRun { run, .. }) =
          self.entries.iter_mut().find(|e| {
            matches!(e, TranscriptEntry::WorkflowRun { run, .. } if run.run_id == run_id)
          })
        {
          run.status = match stop_reason {
            "error" => "failed".to_string(),
            other => other.to_string(),
          };
        }
      }
      _ => {}
    }
  }

  fn apply_inbox_splice(&mut self, data: &Value) {
    let Some(target) = data.get("target").and_then(Value::as_str) else {
      return;
    };
    let start = data
      .get("start")
      .and_then(Value::as_u64)
      .and_then(|v| usize::try_from(v).ok())
      .unwrap_or(0);
    let removed_count = data
      .get("removedCount")
      .and_then(Value::as_u64)
      .and_then(|v| usize::try_from(v).ok())
      .unwrap_or(0);
    let inserted: Vec<QueuedMessageView> = data
      .get("inserted")
      .and_then(|v| serde_json::from_value::<Vec<InboxWireMessage>>(v.clone()).ok())
      .unwrap_or_default()
      .iter()
      .map(QueuedMessageView::from_wire)
      .collect();

    let queue = match target {
      "next-turn" => &mut self.queued_next_turn,
      "next-step" => &mut self.queued_next_step,
      _ => return,
    };
    let clamped_start = start.min(queue.len());
    let clamped_end = clamped_start.saturating_add(removed_count).min(queue.len());
    queue.splice(clamped_start..clamped_end, inserted);
  }

  fn push_unique(&mut self, entry: TranscriptEntry) {
    let seq = entry.seq();
    if let Some(existing) = self.entries.iter_mut().find(|e| e.seq() == seq) {
      *existing = entry;
    } else {
      self.entries.push(entry);
    }
  }

  fn record_raw_event(&mut self, event: &SessionWireEvent) {
    let record = RawSessionEventRecord {
      seq: event.seq,
      time: event.time,
      kind: event.kind.clone(),
      summary: summarize_raw_event(event),
      data: event.data.clone(),
    };
    if let Some(existing) = self.raw_events.iter_mut().find(|r| r.seq == record.seq) {
      *existing = record;
    } else {
      self.raw_events.push(record);
      self.raw_events.sort_by_key(|r| r.seq);
      if self.raw_events.len() > MAX_RAW_EVENTS {
        let overflow = self.raw_events.len() - MAX_RAW_EVENTS;
        self.raw_events.drain(0..overflow);
      }
    }
  }
}

/// Parse structured `turn/end` `data.reason` payloads (`{ kind, ... }`) as well as legacy bare
/// strings. Normal completion returns `None`; abnormal outcomes return a canonical `(tag, detail)`
/// pair rendered cleanly in both locales by [`format_system_note`].
pub fn parse_turn_end_reason(reason: Option<&Value>) -> Option<(String, String)> {
  let reason = reason?;
  if let Some(obj) = reason.as_object() {
    let kind = obj.get("kind").and_then(Value::as_str)?;
    return match kind {
      "completed" | "done" | "stop" | "end_turn" => None,
      "blocked" => Some(("turn/blocked".to_string(), String::new())),
      "max-tokens" => Some(("turn/max-tokens".to_string(), String::new())),
      "interrupted" => Some(("turn/interrupted".to_string(), String::new())),
      "forked" => Some(("turn/forked".to_string(), String::new())),
      "aborted" => {
        let detail = obj
          .get("reason")
          .and_then(|r| {
            r.get("reason")
              .and_then(Value::as_str)
              .or_else(|| r.get("kind").and_then(Value::as_str))
              .or_else(|| r.as_str())
          })
          .unwrap_or("")
          .to_string();
        Some(("turn/aborted".to_string(), detail))
      }
      "error" => {
        let err_val = obj.get("error");
        let msg = err_val
          .and_then(|e| {
            e.get("message")
              .and_then(Value::as_str)
              .or_else(|| e.as_str())
          })
          .unwrap_or("")
          .trim()
          .to_string();
        let code = err_val
          .and_then(|e| e.get("code").and_then(Value::as_str))
          .map(str::trim)
          .filter(|c| !c.is_empty());
        let detail = match (msg.is_empty(), code) {
          (false, Some(c)) if !msg.contains(c) => format!("{msg} ({c})"),
          (false, _) => msg,
          (true, Some(c)) => c.to_string(),
          (true, None) => String::new(),
        };
        Some(("turn/error".to_string(), detail))
      }
      other => Some(("turn/end".to_string(), other.to_string())),
    };
  }
  if let Some(s) = reason.as_str() {
    return match s {
      "completed" | "done" | "stop" | "end_turn" => None,
      "blocked" => Some(("turn/blocked".to_string(), String::new())),
      "max-tokens" => Some(("turn/max-tokens".to_string(), String::new())),
      "interrupted" => Some(("turn/interrupted".to_string(), String::new())),
      "forked" => Some(("turn/forked".to_string(), String::new())),
      "aborted" => Some(("turn/aborted".to_string(), String::new())),
      other => Some(("turn/end".to_string(), other.to_string())),
    };
  }
  None
}

/// Format a `TranscriptEntry::SystemNote` `(label, detail)` pair into localized display copy.
pub fn format_system_note(
  label: &str,
  detail: &str,
  locale: crate::i18n::Locale,
) -> (String, String) {
  use crate::i18n::Locale;
  match label {
    "turn/blocked" => (
      locale.pick("轮次已拦截", "Turn blocked").to_string(),
      if detail.is_empty() {
        locale
          .pick(
            "本轮未执行模型推理（常见原因：会话已归档或被安全钩子拦截）",
            "Turn did not run inference (e.g. archived session or hook guard)",
          )
          .to_string()
      } else {
        detail.to_string()
      },
    ),
    "turn/error" => (
      locale.pick("轮次出错", "Turn failed").to_string(),
      if detail.is_empty() {
        locale
          .pick("模型调用或工具执行失败", "Model request or tool execution failed")
          .to_string()
      } else {
        detail.to_string()
      },
    ),
    "turn/aborted" => {
      let mapped = match detail {
        "" => String::new(),
        "user" => locale.pick("用户手动停止", "Stopped by user").to_string(),
        "parent" => locale
          .pick("由父会话中止", "Aborted by parent session")
          .to_string(),
        "disposed" => locale.pick("会话资源已释放", "Session disposed").to_string(),
        "legacy" => locale.pick("已取消", "Cancelled").to_string(),
        other => other.to_string(),
      };
      (
        locale.pick("轮次已中止", "Turn aborted").to_string(),
        mapped,
      )
    }
    "turn/max-tokens" => (
      locale.pick("达到输出上限", "Max tokens").to_string(),
      locale
        .pick(
          "模型输出达到最大 Token 上限",
          "Model output reached the token limit",
        )
        .to_string(),
    ),
    "turn/interrupted" => (
      locale.pick("轮次已中断", "Turn interrupted").to_string(),
      locale
        .pick(
          "服务端重启或异常导致轮次中断",
          "Turn was interrupted before completion",
        )
        .to_string(),
    ),
    "turn/forked" => (
      locale.pick("分叉边界", "Turn forked").to_string(),
      locale
        .pick("轮次在会话分叉边界关闭", "Closed at session fork boundary")
        .to_string(),
    ),
    "turn/end" => (
      if locale == Locale::EnUs {
        "Turn ended".to_string()
      } else {
        "轮次结束".to_string()
      },
      detail.to_string(),
    ),
    "retry" => (
      locale.pick("继续生成", "Continuation").to_string(),
      locale
        .pick("请求继续上一轮输出", "Requested continuation of previous turn")
        .to_string(),
    ),
    _ => (label.to_string(), detail.to_string()),
  }
}

/// Format a non-user injected context `source.kind` into a localized row title.
pub fn format_context_injection_title(source_kind: &str, locale: crate::i18n::Locale) -> String {
  match source_kind {
    "latest-reminder" | "runtime-context" | "working-directory" => {
      locale.pick("会话上下文", "Session context").to_string()
    }
    "skill-catalog" => locale.pick("可用技能目录", "Skill catalog").to_string(),
    "skill-invocation" => locale.pick("加载技能", "Skill loaded").to_string(),
    "time-context" => locale.pick("时间上下文", "Time context").to_string(),
    "session-reference" => locale.pick("会话引用", "Session recall").to_string(),
    "agent-instructions" => locale.pick("工作区指令", "Workspace instructions").to_string(),
    "plan-mode" => locale.pick("规划模式提示", "Plan mode notice").to_string(),
    "goal" => locale.pick("目标推进", "Goal trigger").to_string(),
    "schedule" => locale.pick("自动化任务", "Automation task").to_string(),
    "tool-jobs" => locale.pick("后台任务", "Background job").to_string(),
    "subagent" | "agent" | "team" => locale.pick("协作代理消息", "Agent handoff").to_string(),
    "tmux-context" => locale.pick("终端上下文", "Terminal context").to_string(),
    "ptc-mode" => locale.pick("代码执行上下文", "PTC context").to_string(),
    "compact-checkpoint" => locale
      .pick("压缩上下文检查点", "Compaction checkpoint")
      .to_string(),
    "webhook" => locale.pick("Webhook 触发", "Webhook trigger").to_string(),
    other => format!("{}: {other}", locale.pick("上下文注入", "Context")),
  }
}

/// Extract a compact language-neutral producer label from a durable `user/message` source object.
fn extract_context_injection_label(source: Option<&Value>, source_kind: &str) -> Option<String> {
  let src = source?;
  match source_kind {
    "session-reference" => collect_unique_field(src, "references", "label"),
    "agent-instructions" => collect_unique_field(src, "changes", "path"),
    "skill-invocation" => src
      .get("name")
      .and_then(Value::as_str)
      .filter(|s| !s.is_empty())
      .map(String::from),
    "goal" => src.get("round").and_then(Value::as_u64).map(|r| format!("#{r}")),
    _ => None,
  }
}

fn collect_unique_field(source: &Value, array_key: &str, field_key: &str) -> Option<String> {
  let items = source.get(array_key)?.as_array()?;
  let mut seen: Vec<String> = Vec::new();
  for item in items {
    if let Some(v) = item.get(field_key).and_then(Value::as_str)
      && !v.is_empty()
      && !seen.iter().any(|existing| existing == v)
    {
      seen.push(v.to_string());
    }
  }
  if seen.is_empty() {
    None
  } else {
    Some(seen.join(", "))
  }
}

/// Strip a single outer `<system-reminder>...</system-reminder>` tag pair for cleaner disclosure inspection.
fn strip_system_reminder_wrapper(raw: &str) -> String {
  let trimmed = raw.trim();
  if let Some(rest) = trimmed.strip_prefix("<system-reminder>")
    && let Some(inner) = rest.strip_suffix("</system-reminder>")
  {
    return inner.trim().to_string();
  }
  trimmed.to_string()
}

/// Extract a human-readable session title from `SessionSummary` projections, with ID fallback.
pub fn session_display_title(summary: &SessionSummary) -> String {
  session_display_title_for(summary, crate::i18n::Locale::ZhCn)
}

/// Extract a localized session title from `SessionSummary` projections, with ID fallback.
pub fn session_display_title_for(summary: &SessionSummary, locale: crate::i18n::Locale) -> String {
  if let Some(hints) = &summary.projections
    && let Some(title) = extract_title_from_projections(&hints.values)
  {
    return title;
  }
  let short: String = summary.session_id.chars().take(12).collect();
  match (locale, summary.blank) {
    (crate::i18n::Locale::EnUs, true) => format!("New Session ({short})"),
    (crate::i18n::Locale::EnUs, false) => format!("Session {short}"),
    (crate::i18n::Locale::ZhCn, true) => format!("新会话 ({short})"),
    (crate::i18n::Locale::ZhCn, false) => format!("会话 {short}"),
  }
}

/// Update the cached title inside a `SessionSummary`'s projection hints so sidebar
/// titles refresh immediately when live `session/title` events arrive.
pub fn apply_session_title_override(summary: &mut SessionSummary, new_title: &str) -> bool {
  let trimmed = new_title.trim();
  if trimmed.is_empty() {
    return false;
  }
  if let Some(hints) = &summary.projections
    && extract_title_from_projections(&hints.values).as_deref() == Some(trimmed)
  {
    return false;
  }
  let hints = summary
    .projections
    .get_or_insert_with(dsh_client_rs::SessionProjectionHints::default);
  hints
    .values
    .insert("title".to_string(), Value::String(trimmed.to_string()));
  summary.blank = false;
  true
}

/// Pretty-print JSON string arguments when valid JSON, otherwise return raw text.
pub fn format_arguments_pretty(raw: &str) -> String {
  match serde_json::from_str::<Value>(raw) {
    Ok(val) => serde_json::to_string_pretty(&val).unwrap_or_else(|_| raw.to_string()),
    Err(_) => raw.to_string(),
  }
}

fn format_json_compact(val: &Value) -> String {
  if let Some(s) = val.as_str() {
    s.to_string()
  } else {
    serde_json::to_string_pretty(val).unwrap_or_default()
  }
}

fn extract_title_from_projections(
  values: &std::collections::BTreeMap<String, Value>,
) -> Option<String> {
  for key in ["title", "sessionTitle", "session/title"] {
    if let Some(val) = values.get(key) {
      if let Some(s) = val.as_str()
        && !s.trim().is_empty()
      {
        return Some(s.trim().to_string());
      }
      if let Some(s) = val.get("title").and_then(Value::as_str)
        && !s.trim().is_empty()
      {
        return Some(s.trim().to_string());
      }
    }
  }
  None
}

fn extract_model_from_projections(
  values: &std::collections::BTreeMap<String, Value>,
) -> Option<ModelSelection> {
  for key in ["model", "selectedModel", "session/model"] {
    if let Some(val) = values.get(key) {
      if let Ok(sel) = serde_json::from_value::<ModelSelection>(val.clone()) {
        return Some(sel);
      }
      if let Some(inner) = val.get("selected")
        && let Ok(sel) = serde_json::from_value::<ModelSelection>(inner.clone())
      {
        return Some(sel);
      }
    }
  }
  None
}

fn extract_permission_from_projections(
  values: &std::collections::BTreeMap<String, Value>,
) -> Option<PermissionSelection> {
  values
    .get("permissions")
    .and_then(|val| serde_json::from_value::<PermissionSelection>(val.clone()).ok())
}

fn extract_plan_from_projections(
  values: &std::collections::BTreeMap<String, Value>,
) -> Option<PlanModeProjection> {
  values
    .get("plan")
    .and_then(|val| serde_json::from_value::<PlanModeProjection>(val.clone()).ok())
}

fn extract_goal_from_projections(
  values: &std::collections::BTreeMap<String, Value>,
) -> Option<GoalProjection> {
  let val = values.get("goal")?;
  if val.is_null() {
    return None;
  }
  serde_json::from_value::<GoalProjection>(val.clone()).ok()
}

fn extract_timeline_from_projections(
  values: &std::collections::BTreeMap<String, Value>,
) -> Option<TimelineProjectionView> {
  let val = values.get("timeline")?;
  if val.is_null() {
    return None;
  }
  serde_json::from_value::<TimelineProjectionView>(val.clone()).ok()
}

fn summarize_raw_event(event: &SessionWireEvent) -> String {
  match event.kind.as_str() {
    "plugin" => event
      .data
      .get("type")
      .and_then(Value::as_str)
      .unwrap_or("plugin")
      .to_string(),
    "tool/call" => event
      .data
      .get("name")
      .or_else(|| event.data.get("toolName"))
      .and_then(Value::as_str)
      .unwrap_or("tool/call")
      .to_string(),
    "tool/result" => {
      let id = event
        .data
        .get("toolCallId")
        .or_else(|| event.data.get("id"))
        .and_then(Value::as_str)
        .unwrap_or("");
      let err_tag = if event
        .data
        .get("isError")
        .and_then(Value::as_bool)
        .unwrap_or(false)
      {
        " [error]"
      } else {
        ""
      };
      if id.is_empty() {
        format!("result{err_tag}")
      } else {
        format!("{id}{err_tag}")
      }
    }
    "user/message" => {
      let blocks = parse_content_blocks(
        event
          .data
          .get("content")
          .or_else(|| event.data.get("message").and_then(|m| m.get("content"))),
      );
      let (text, attachments) = extract_user_content(&blocks);
      if !text.trim().is_empty() {
        preview_line(&text, 72)
      } else if !attachments.is_empty() {
        format!("{} attachment(s)", attachments.len())
      } else {
        "user/message".to_string()
      }
    }
    "assistant/message" => {
      let msg = event.data.get("message").unwrap_or(&event.data);
      let blocks = parse_content_blocks(msg.get("content"));
      let mut text = String::new();
      let mut tools = 0usize;
      for block in blocks {
        match block {
          ContentBlock::Known(KnownContentBlock::Text { text: t }) if text.is_empty() => {
            text = preview_line(&t, 72);
          }
          ContentBlock::Known(KnownContentBlock::ToolCall { .. }) => tools += 1,
          _ => {}
        }
      }
      if !text.is_empty() {
        text
      } else if tools > 0 {
        format!("{tools} tool call(s)")
      } else {
        "assistant/message".to_string()
      }
    }
    "turn/end" => event
      .data
      .get("reason")
      .and_then(Value::as_str)
      .or_else(|| {
        event
          .data
          .get("reason")
          .and_then(|r| r.get("kind"))
          .and_then(Value::as_str)
      })
      .unwrap_or("completed")
      .to_string(),
    "session/title" | "title/set" => event
      .data
      .get("title")
      .and_then(Value::as_str)
      .map(|t| preview_line(t, 72))
      .unwrap_or_else(|| event.kind.clone()),
    "workspace-root/change" => event
      .data
      .get("cwd")
      .and_then(Value::as_str)
      .unwrap_or("workspace-root/change")
      .to_string(),
    _ => preview_line(&format_json_compact(&event.data), 72),
  }
}

fn extract_inbox_from_projections(
  values: &std::collections::BTreeMap<String, Value>,
) -> Option<InboxWireState> {
  values
    .get("inbox")
    .and_then(|val| serde_json::from_value::<InboxWireState>(val.clone()).ok())
}

fn extract_subagent_catalog_from_projections(
  values: &std::collections::BTreeMap<String, Value>,
) -> Option<Vec<SubagentCatalogEntry>> {
  values
    .get("subagentCatalog")
    .and_then(|val| serde_json::from_value::<Vec<SubagentCatalogEntry>>(val.clone()).ok())
}

fn extract_subagent_identity_from_projections(
  values: &std::collections::BTreeMap<String, Value>,
) -> Option<SubagentIdentityProjection> {
  let val = values.get("subagent")?;
  if val.is_null() {
    return None;
  }
  serde_json::from_value::<SubagentIdentityProjection>(val.clone()).ok()
}

fn extract_agent_team_from_projections(
  values: &std::collections::BTreeMap<String, Value>,
) -> Option<TeamProjection> {
  values
    .get("agentTeam")
    .and_then(|val| serde_json::from_value::<TeamProjection>(val.clone()).ok())
}

fn extract_session_stats_from_projections(
  values: &std::collections::BTreeMap<String, Value>,
) -> Option<SessionStatsProjection> {
  values
    .get("sessionStats")
    .and_then(|val| serde_json::from_value::<SessionStatsProjection>(val.clone()).ok())
}

fn extract_turn_outline_from_projections(
  values: &std::collections::BTreeMap<String, Value>,
) -> Option<Vec<TurnOutlineEntry>> {
  values
    .get("turnOutline")
    .and_then(|val| serde_json::from_value::<Vec<TurnOutlineEntry>>(val.clone()).ok())
}

/// Extract a compact Git Worktree badge from a `SessionSummary`'s projection hints (for sidebar rows).
pub fn session_worktree_badge(summary: &SessionSummary) -> Option<WorktreeBadgeInfo> {
  let hints = summary.projections.as_ref()?;
  let worktrees = extract_worktrees_from_projections(&hints.values).unwrap_or_default();
  if worktrees.is_empty() {
    return None;
  }
  let cwd = extract_working_directory_from_projections(&hints.values);
  resolve_worktree_badge(&worktrees, &[], cwd.as_deref())
}

fn path_within(root: &str, candidate: &str) -> bool {
  let r = root.trim_end_matches('/');
  let c = candidate.trim_end_matches('/');
  if r.is_empty() || c.is_empty() {
    return false;
  }
  if c == r {
    return true;
  }
  c.starts_with(r) && c.as_bytes().get(r.len()) == Some(&b'/')
}

fn resolve_worktree_badge(
  created: &[WorktreeCreation],
  entered: &[EnteredWorktree],
  cwd: Option<&str>,
) -> Option<WorktreeBadgeInfo> {
  if let Some(curr) = cwd {
    let mut best: Option<WorktreeBadgeInfo> = None;
    for item in entered {
      if path_within(&item.path, curr)
        && best
          .as_ref()
          .is_none_or(|prev| item.path.len() >= prev.path.len())
      {
        best = Some(WorktreeBadgeInfo {
          branch: item
            .branch
            .clone()
            .unwrap_or_else(|| "detached".to_string()),
          path: item.path.clone(),
          repository_root: item.repository_root.clone(),
          active_inside: true,
          owned: false,
        });
      }
    }
    for item in created {
      if path_within(&item.worktree.path, curr)
        && best
          .as_ref()
          .is_none_or(|prev| item.worktree.path.len() >= prev.path.len())
      {
        best = Some(WorktreeBadgeInfo {
          branch: item.worktree.branch.clone(),
          path: item.worktree.path.clone(),
          repository_root: item.worktree.repository_root.clone(),
          active_inside: true,
          owned: item.owned,
        });
      }
    }
    if best.is_some() {
      return best;
    }
  }

  if let Some(last) = created.last() {
    return Some(WorktreeBadgeInfo {
      branch: last.worktree.branch.clone(),
      path: last.worktree.path.clone(),
      repository_root: last.worktree.repository_root.clone(),
      active_inside: false,
      owned: last.owned,
    });
  }
  entered.last().map(|ent| WorktreeBadgeInfo {
    branch: ent
      .branch
      .clone()
      .unwrap_or_else(|| "detached".to_string()),
    path: ent.path.clone(),
    repository_root: ent.repository_root.clone(),
    active_inside: false,
    owned: false,
  })
}

fn extract_working_directory_from_projections(
  values: &std::collections::BTreeMap<String, Value>,
) -> Option<String> {
  values
    .get("workingDirectory")
    .and_then(Value::as_str)
    .map(str::trim)
    .filter(|s| !s.is_empty())
    .map(String::from)
}

fn extract_worktrees_from_projections(
  values: &std::collections::BTreeMap<String, Value>,
) -> Option<Vec<WorktreeCreation>> {
  values
    .get("worktree")
    .and_then(|val| serde_json::from_value::<Vec<WorktreeCreation>>(val.clone()).ok())
}

fn extract_side_conversations_from_projections(
  values: &std::collections::BTreeMap<String, Value>,
) -> Option<Vec<String>> {
  values
    .get("sideConversations")
    .and_then(|val| serde_json::from_value::<Vec<String>>(val.clone()).ok())
}

fn preview_line(raw: &str, max_chars: usize) -> String {
  let single = raw.split_whitespace().collect::<Vec<_>>().join(" ");
  let mut out = String::new();
  for (i, ch) in single.chars().enumerate() {
    if i >= max_chars {
      out.push('…');
      break;
    }
    out.push(ch);
  }
  out
}

/// Format milliseconds into compact human-readable duration (`ms` / `s` / `m`).
pub fn format_duration_ms(ms: u64) -> String {
  if ms < 1000 {
    format!("{ms}ms")
  } else if ms < 60_000 {
    format!("{:.1}s", ms as f64 / 1000.0)
  } else {
    let secs = ms / 1000;
    format!("{}m {}s", secs / 60, secs % 60)
  }
}

/// Compute average decode throughput (`tok/s`) when both tokens and duration are positive.
pub fn format_decode_tps(tokens: u64, decode_ms: u64) -> Option<String> {
  if tokens == 0 || decode_ms == 0 {
    return None;
  }
  let tps = (tokens as f64) / (decode_ms as f64 / 1000.0);
  Some(format!("{tps:.1} tok/s"))
}

fn recompute_team_task_readiness(tasks: &mut [TeamTaskView]) {
  let completed: std::collections::HashSet<String> = tasks
    .iter()
    .filter(|t| t.status == "completed")
    .map(|t| t.id.clone())
    .collect();
  for task in tasks.iter_mut() {
    task.ready = task.status == "pending"
      && task.blocked_by.iter().all(|dep| completed.contains(dep));
  }
}

fn parse_content_blocks(raw: Option<&Value>) -> Vec<ContentBlock> {
  let Some(val) = raw else {
    return Vec::new();
  };
  if let Some(s) = val.as_str() {
    return vec![ContentBlock::Known(KnownContentBlock::Text {
      text: s.to_string(),
    })];
  }
  serde_json::from_value::<Vec<ContentBlock>>(val.clone()).unwrap_or_default()
}

fn extract_user_content(blocks: &[ContentBlock]) -> (String, Vec<String>) {
  let mut texts = Vec::new();
  let mut attachments = Vec::new();
  for block in blocks {
    match block {
      ContentBlock::Known(KnownContentBlock::Text { text }) => {
        if !text.is_empty() {
          texts.push(text.clone());
        }
      }
      ContentBlock::Known(KnownContentBlock::File { attachment }) => {
        let name = attachment
          .get("name")
          .or_else(|| attachment.get("path"))
          .and_then(Value::as_str)
          .unwrap_or("附件文件");
        attachments.push(format!("文件：{name}"));
      }
      ContentBlock::Known(KnownContentBlock::Image { attachment, .. }) => {
        let name = attachment
          .get("name")
          .or_else(|| attachment.get("mediaType"))
          .and_then(Value::as_str)
          .unwrap_or("图片");
        attachments.push(format!("图片：{name}"));
      }
      ContentBlock::Known(_) | ContentBlock::Unknown(_) => {}
    }
  }
  (texts.join("\n"), attachments)
}

fn extract_plain_text(blocks: &[ContentBlock]) -> String {
  let mut parts = Vec::new();
  for block in blocks {
    match block {
      ContentBlock::Known(KnownContentBlock::Text { text }) => {
        if !text.is_empty() {
          parts.push(text.clone());
        }
      }
      ContentBlock::Known(KnownContentBlock::Image { .. }) => {
        parts.push("[图片输出]".to_string());
      }
      ContentBlock::Known(KnownContentBlock::File { .. }) => {
        parts.push("[文件输出]".to_string());
      }
      ContentBlock::Unknown(val) => {
        if let Some(s) = val.get("text").and_then(Value::as_str) {
          parts.push(s.to_string());
        }
      }
      _ => {}
    }
  }
  parts.join("\n")
}

#[cfg(test)]
mod tests {
  use std::collections::BTreeMap;

  use dsh_client_rs::{SessionEventEntry, SessionProjectionBaseline};
  use serde_json::json;

  use super::*;

  fn make_event(kind: &str, seq: u64, data: Value) -> SessionWireEvent {
    SessionWireEvent {
      kind: kind.to_string(),
      seq,
      time: 1_700_000_000 + seq,
      data,
      ignorable: None,
      source_event_seqs: None,
      surface_op: None,
    }
  }

  #[test]
  fn folds_snapshot_streaming_deltas_and_tool_results() {
    let mut state = TranscriptState::new("sess-1");
    let mut projections = BTreeMap::new();
    projections.insert("title".to_string(), json!("Smoke Demo"));

    state.apply_follow_frame(SessionFollowFrame::Snapshot {
      header: SessionWireHeader {
        version: 1,
        id: "sess-1".into(),
        created_at: 100,
        cwd: Some("/workspaces/demo".into()),
        parent_session: None,
        is_seeded: false,
        origin: None,
        delegation_depth: None,
        agent_preset: Some("standard".into()),
      },
      cursor: 1,
      records: vec![SessionEventEntry {
        kind: "event".into(),
        event: make_event(
          "user/message",
          1,
          json!({
            "id": "u1",
            "role": "user",
            "content": [{ "type": "text", "text": "Read smoke-target.txt" }]
          }),
        ),
      }],
      has_more: false,
      projections: SessionProjectionBaseline {
        as_of_seq: 1,
        values: projections,
      },
      assistant_stream: None,
    });

    assert_eq!(state.title.as_deref(), Some("Smoke Demo"));
    assert_eq!(state.entries.len(), 1);

    // Live streaming deltas
    state.apply_follow_frame(SessionFollowFrame::AssistantStream {
      frame: SessionAssistantStreamFrame::Start {
        attempt_id: "att-1".into(),
        revision: 1,
        started_after_seq: 1,
        turn: 1,
        step: 1,
      },
    });
    state.apply_follow_frame(SessionFollowFrame::AssistantStream {
      frame: SessionAssistantStreamFrame::Chunk {
        attempt_id: "att-1".into(),
        revision: 1,
        index: 0,
        time: 101,
        chunk: StreamChunk::Known(KnownStreamChunk::ReasoningDelta {
          index: 0,
          text: "Need to read file.".into(),
        }),
      },
    });
    state.apply_follow_frame(SessionFollowFrame::AssistantStream {
      frame: SessionAssistantStreamFrame::Chunk {
        attempt_id: "att-1".into(),
        revision: 1,
        index: 1,
        time: 102,
        chunk: StreamChunk::Known(KnownStreamChunk::TextDelta {
          index: 1,
          text: "Reading...".into(),
        }),
      },
    });
    assert!(state.running);
    let draft = state.streaming.as_ref().unwrap();
    assert_eq!(draft.reasoning, "Need to read file.");
    assert_eq!(draft.text, "Reading...");

    // Committed assistant/message with tool-call + tool/result
    state.apply_follow_frame(SessionFollowFrame::Event {
      event: make_event(
        "assistant/message",
        2,
        json!({
          "turn": 1,
          "step": 1,
          "message": {
            "id": "a1",
            "role": "assistant",
            "content": [
              { "type": "reasoning", "text": "Need to read file." },
              { "type": "text", "text": "Reading..." },
              { "type": "tool-call", "id": "call-9", "name": "read", "arguments": "{\"path\":\"smoke-target.txt\"}" }
            ]
          },
          "usage": { "inputTokens": 120, "outputTokens": 45 }
        }),
      ),
    });
    assert!(state.streaming.is_none());

    state.apply_follow_frame(SessionFollowFrame::Event {
      event: make_event(
        "tool/result",
        3,
        json!({
          "turn": 1,
          "step": 1,
          "message": {
            "id": "t1",
            "role": "tool",
            "toolCallId": "call-9",
            "isError": false,
            "content": [{ "type": "text", "text": "DSH_SMOKE_PAYLOAD_42" }]
          }
        }),
      ),
    });

    assert_eq!(state.entries.len(), 3);
    match &state.entries[2] {
      TranscriptEntry::ToolResult {
        tool_call_id,
        tool_name,
        is_error,
        output,
        ..
      } => {
        assert_eq!(tool_call_id, "call-9");
        assert_eq!(tool_name.as_deref(), Some("read"));
        assert!(!is_error);
        assert_eq!(output, "DSH_SMOKE_PAYLOAD_42");
      }
      other => panic!("expected ToolResult, got {other:?}"),
    }
  }

  #[test]
  fn folds_permissions_projection_and_inbox_splices() {
    let mut state = TranscriptState::new("sess-2");
    let mut projections = BTreeMap::new();
    projections.insert(
      "permissions".to_string(),
      json!({ "currentValue": "workspace-write" }),
    );
    projections.insert(
      "inbox".to_string(),
      json!({
        "next-turn": [
          { "id": "q-1", "content": [{ "type": "text", "text": "Follow up A" }] }
        ],
        "next-step": []
      }),
    );

    state.apply_follow_frame(SessionFollowFrame::Snapshot {
      header: SessionWireHeader {
        version: 1,
        id: "sess-2".into(),
        created_at: 100,
        cwd: None,
        parent_session: None,
        is_seeded: false,
        origin: None,
        delegation_depth: None,
        agent_preset: None,
      },
      cursor: 1,
      records: vec![],
      has_more: false,
      projections: SessionProjectionBaseline {
        as_of_seq: 1,
        values: projections,
      },
      assistant_stream: None,
    });

    assert_eq!(state.permission_preset.as_deref(), Some("workspace-write"));
    assert_eq!(state.queued_next_turn.len(), 1);
    assert_eq!(state.queued_next_turn[0].text, "Follow up A");
    assert!(state.queued_next_turn[0].editable);

    // Permission preset switch event
    state.apply_follow_frame(SessionFollowFrame::Event {
      event: make_event(
        "permission/preset",
        2,
        json!({ "preset": "danger-full-access" }),
      ),
    });
    assert_eq!(
      state.permission_preset.as_deref(),
      Some("danger-full-access")
    );

    // Inbox edit splice replaces q-1 text
    state.apply_follow_frame(SessionFollowFrame::Event {
      event: make_event(
        "agent/inbox/spliced",
        3,
        json!({
          "target": "next-turn",
          "start": 0,
          "removedCount": 1,
          "inserted": [
            { "id": "q-1", "content": [{ "type": "text", "text": "Follow up A edited" }] }
          ],
          "outcome": "canceled"
        }),
      ),
    });
    assert_eq!(state.queued_next_turn.len(), 1);
    assert_eq!(state.queued_next_turn[0].text, "Follow up A edited");

    // Inbox remove splice empties queue
    state.apply_follow_frame(SessionFollowFrame::Event {
      event: make_event(
        "agent/inbox/spliced",
        4,
        json!({
          "target": "next-turn",
          "start": 0,
          "removedCount": 1,
          "inserted": [],
          "outcome": "canceled"
        }),
      ),
    });
    assert!(state.queued_next_turn.is_empty());
  }

  #[test]
  fn folds_workspace_changes_and_deliverables_events() {
    let mut state = TranscriptState::new("sess-3");
    state.apply_follow_frame(SessionFollowFrame::Event {
      event: make_event("workspace/changes", 10, json!({ "turn": 1 })),
    });
    // Later workspace/changes for the same turn replaces seq 10.
    state.apply_follow_frame(SessionFollowFrame::Event {
      event: make_event("workspace/changes", 14, json!({ "turn": 1 })),
    });
    state.apply_follow_frame(SessionFollowFrame::Event {
      event: make_event(
        "deliverables/presented",
        15,
        json!({
          "turn": 1,
          "callId": "call-present-1",
          "files": [
            { "path": "reports/summary.md", "description": "Final audit report" }
          ]
        }),
      ),
    });

    assert_eq!(state.entries.len(), 2);
    assert_eq!(
      state.entries[0],
      TranscriptEntry::WorkspaceChanges { seq: 14, turn: 1 }
    );
    match &state.entries[1] {
      TranscriptEntry::Deliverables { turn, files, .. } => {
        assert_eq!(*turn, 1);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, "reports/summary.md");
        assert_eq!(files[0].description.as_deref(), Some("Final audit report"));
      }
      other => panic!("expected Deliverables, got {other:?}"),
    }
  }

  #[test]
  fn folds_plan_mode_and_goal_projections_and_events() {
    let mut state = TranscriptState::new("sess-4");
    let mut projections = BTreeMap::new();
    projections.insert("plan".to_string(), json!({ "active": true, "pending": false }));
    projections.insert(
      "goal".to_string(),
      json!({
        "goal": {
          "id": "goal-1",
          "revision": 1,
          "objective": "Ship Phase 9",
          "phase": "active",
          "maxGoalRounds": 10
        },
        "roundsStarted": 2,
        "createdAt": 1000,
        "updatedAt": 1005
      }),
    );

    state.apply_follow_frame(SessionFollowFrame::Snapshot {
      header: SessionWireHeader {
        version: 1,
        id: "sess-4".into(),
        created_at: 100,
        cwd: None,
        parent_session: None,
        is_seeded: false,
        origin: None,
        delegation_depth: None,
        agent_preset: None,
      },
      cursor: 1,
      records: vec![],
      has_more: false,
      projections: SessionProjectionBaseline {
        as_of_seq: 1,
        values: projections,
      },
      assistant_stream: None,
    });

    assert!(state.plan_mode.active);
    let g = state.goal.as_ref().unwrap();
    assert_eq!(g.goal.objective, "Ship Phase 9");
    assert_eq!(g.rounds_started, 2);

    // Plan mode exit event
    state.apply_follow_frame(SessionFollowFrame::Event {
      event: make_event("plan/mode", 2, json!({ "active": false })),
    });
    assert!(!state.plan_mode.active);

    // Goal pause event updates phase & revision
    state.apply_follow_frame(SessionFollowFrame::Event {
      event: make_event(
        "goal/change",
        3,
        json!({
          "kind": "goal/change",
          "version": 1,
          "operation": "pause",
          "goal": {
            "id": "goal-1",
            "revision": 2,
            "objective": "Ship Phase 9",
            "phase": "paused",
            "maxGoalRounds": 10
          },
          "roundsStarted": 2,
          "createdAt": 1000,
          "updatedAt": 1010
        }),
      ),
    });
    assert_eq!(state.goal.as_ref().unwrap().goal.phase, "paused");
    assert_eq!(state.goal.as_ref().unwrap().goal.revision, 2);

    // Goal clear removes current goal
    state.apply_follow_frame(SessionFollowFrame::Event {
      event: make_event(
        "goal/change",
        4,
        json!({
          "kind": "goal/change",
          "version": 1,
          "operation": "clear",
          "cleared": { "id": "goal-1", "revision": 3 },
          "clearedAt": 1020
        }),
      ),
    });
    assert!(state.goal.is_none());
  }

  #[test]
  fn folds_subagent_catalog_agent_team_and_workflow_runs() {
    let mut state = TranscriptState::new("root-1");
    let mut projections = BTreeMap::new();
    projections.insert(
      "subagentCatalog".into(),
      json!([
        {
          "id": "child-1",
          "createdAt": 100,
          "mode": "continuable",
          "label": "Researcher",
          "name": "researcher"
        }
      ]),
    );
    projections.insert(
      "agentTeam".into(),
      json!({
        "enabled": true,
        "tasks": [
          {
            "id": "task-1",
            "revision": 1,
            "subject": "Inspect protocol",
            "description": "Verify wire types",
            "status": "in_progress",
            "blockedBy": [],
            "writeScopes": ["src/types.rs"],
            "ownerId": "child-1",
            "ownerName": "researcher",
            "ready": false,
            "writeScopeWarnings": []
          }
        ]
      }),
    );

    state.apply_follow_frame(SessionFollowFrame::Snapshot {
      header: SessionWireHeader {
        version: 1,
        id: "root-1".into(),
        created_at: 1,
        cwd: None,
        parent_session: None,
        is_seeded: false,
        origin: None,
        delegation_depth: None,
        agent_preset: None,
      },
      cursor: 1,
      records: vec![],
      has_more: false,
      projections: SessionProjectionBaseline {
        as_of_seq: 1,
        values: projections,
      },
      assistant_stream: None,
    });

    assert_eq!(state.subagent_catalog.len(), 1);
    assert_eq!(state.subagent_catalog[0].id, "child-1");
    assert!(state.agent_team.as_ref().unwrap().enabled);
    assert_eq!(state.agent_team.as_ref().unwrap().tasks.len(), 1);

    // Live subagent catalog append
    state.apply_follow_frame(SessionFollowFrame::Event {
      event: make_event(
        "subagent/catalog",
        2,
        json!({
          "version": 3,
          "childId": "child-2",
          "childCreatedAt": 200,
          "mode": "continuable",
          "label": "Implementer",
          "name": "impl"
        }),
      ),
    });
    assert_eq!(state.subagent_catalog.len(), 2);

    // Live team task creation & completion readiness recomputation
    state.apply_follow_frame(SessionFollowFrame::Event {
      event: make_event(
        "team/task",
        3,
        json!({
          "version": 2,
          "teamId": "root-1",
          "task": {
            "id": "task-2",
            "revision": 1,
            "subject": "Write tests",
            "description": "",
            "status": "pending",
            "blockedBy": ["task-1"],
            "writeScopes": []
          }
        }),
      ),
    });
    let t2 = state
      .agent_team
      .as_ref()
      .unwrap()
      .tasks
      .iter()
      .find(|t| t.id == "task-2")
      .unwrap();
    assert!(!t2.ready, "task-2 should be blocked by incomplete task-1");

    state.apply_follow_frame(SessionFollowFrame::Event {
      event: make_event(
        "team/task",
        4,
        json!({
          "version": 2,
          "teamId": "root-1",
          "task": {
            "id": "task-1",
            "revision": 2,
            "subject": "Inspect protocol",
            "description": "Verify wire types",
            "status": "completed",
            "blockedBy": [],
            "writeScopes": ["src/types.rs"],
            "ownerId": "child-1",
            "ownerName": "researcher"
          }
        }),
      ),
    });
    let t2_after = state
      .agent_team
      .as_ref()
      .unwrap()
      .tasks
      .iter()
      .find(|t| t.id == "task-2")
      .unwrap();
    assert!(t2_after.ready, "task-2 should become ready after task-1 completes");

    // Workflow run lifecycle across two phases
    state.apply_follow_frame(SessionFollowFrame::Event {
      event: make_event(
        "tool-workflow/run-start",
        5,
        json!({ "runId": "wf-1", "name": "audit-pr" }),
      ),
    });
    state.apply_follow_frame(SessionFollowFrame::Event {
      event: make_event(
        "tool-workflow/agent-start",
        6,
        json!({ "runId": "wf-1", "seq": 1, "label": "Lint", "phase": "Checks", "childId": "child-1" }),
      ),
    });
    state.apply_follow_frame(SessionFollowFrame::Event {
      event: make_event(
        "tool-workflow/agent-end",
        7,
        json!({ "runId": "wf-1", "seq": 1, "outcome": "completed" }),
      ),
    });
    state.apply_follow_frame(SessionFollowFrame::Event {
      event: make_event(
        "tool-workflow/run-end",
        8,
        json!({ "runId": "wf-1", "stopReason": "completed" }),
      ),
    });

    let wf = state.entries.iter().find_map(|e| match e {
      TranscriptEntry::WorkflowRun { run, .. } => Some(run),
      _ => None,
    });
    let wf = wf.expect("workflow entry present");
    assert_eq!(wf.name, "audit-pr");
    assert_eq!(wf.status, "completed");
    assert_eq!(wf.members.len(), 1);
    assert_eq!(wf.members[0].status, "completed");
    assert_eq!(wf.members[0].phase.as_deref(), Some("Checks"));
  }

  #[test]
  fn folds_session_stats_and_turn_outline_projections_and_live_turns() {
    let mut state = TranscriptState::new("sess-stats");
    let mut projections = std::collections::BTreeMap::new();
    projections.insert(
      "sessionStats".to_string(),
      json!({
        "turns": 3,
        "steps": 7,
        "llmMs": 4200,
        "toolMs": 1500,
        "ttftMs": 1200,
        "ttftSteps": 3,
        "decodeMs": 2000,
        "decodeTokens": 120
      }),
    );
    projections.insert(
      "turnOutline".to_string(),
      json!([
        { "turn": 1, "seq": 2, "prompt": "检查 Cargo.toml 依赖", "response": "已完成依赖分析" },
        { "turn": 2, "seq": 15, "prompt": "运行单测并修复错误", "response": "全部测试通过" }
      ]),
    );

    state.apply_follow_frame(SessionFollowFrame::Snapshot {
      header: SessionWireHeader {
        version: 1,
        id: "sess-stats".to_string(),
        created_at: 100,
        cwd: None,
        parent_session: None,
        is_seeded: false,
        origin: None,
        delegation_depth: None,
        agent_preset: Some("standard".to_string()),
      },
      cursor: 20,
      records: vec![],
      has_more: true,
      projections: dsh_client_rs::SessionProjectionBaseline {
        as_of_seq: 20,
        values: projections,
      },
      assistant_stream: None,
    });

    let stats = state.session_stats.as_ref().expect("sessionStats folded");
    assert_eq!(stats.turns, 3);
    assert_eq!(stats.steps, 7);
    assert_eq!(stats.llm_ms, 4200);
    assert_eq!(stats.tool_ms, 1500);
    assert_eq!(format_duration_ms(stats.llm_ms), "4.2s");
    assert_eq!(
      format_decode_tps(stats.decode_tokens, stats.decode_ms).as_deref(),
      Some("60.0 tok/s")
    );
    assert_eq!(state.turn_outline.len(), 2);
    assert_eq!(state.turn_outline[0].seq, 2);
    assert_eq!(state.turn_outline[1].prompt, "运行单测并修复错误");

    // Live turn appends dynamically to the outline
    state.apply_follow_frame(SessionFollowFrame::Event {
      event: make_event("turn/start", 21, json!({ "turn": 3 })),
    });
    state.apply_follow_frame(SessionFollowFrame::Event {
      event: make_event("user/message", 22, json!({ "content": "准备发布版本" })),
    });
    assert_eq!(state.turn_outline.len(), 3);
    assert_eq!(state.turn_outline[2].turn, 3);
    assert_eq!(state.turn_outline[2].seq, 21);
    assert_eq!(state.turn_outline[2].prompt, "准备发布版本");
  }

  #[test]
  fn folds_worktree_projection_and_live_enter_exit_transitions() {
    let mut state = TranscriptState::new("sess-wt");
    let mut projections = std::collections::BTreeMap::new();
    projections.insert(
      "workingDirectory".to_string(),
      json!("/workspaces/repo/.agents/worktrees/fix-auth"),
    );
    projections.insert(
      "worktree".to_string(),
      json!([
        {
          "worktree": {
            "path": "/workspaces/repo/.agents/worktrees/fix-auth",
            "branch": "fix-auth",
            "baseCommit": "abc1234",
            "repositoryRoot": "/workspaces/repo"
          },
          "owned": true
        }
      ]),
    );

    state.apply_follow_frame(SessionFollowFrame::Snapshot {
      header: SessionWireHeader {
        version: 1,
        id: "sess-wt".to_string(),
        created_at: 100,
        cwd: Some("/workspaces/repo".to_string()),
        parent_session: None,
        is_seeded: false,
        origin: None,
        delegation_depth: None,
        agent_preset: Some("standard".to_string()),
      },
      cursor: 10,
      records: vec![],
      has_more: false,
      projections: dsh_client_rs::SessionProjectionBaseline {
        as_of_seq: 10,
        values: projections.clone(),
      },
      assistant_stream: None,
    });

    let active_badge = state.worktree_badge().expect("expected active worktree badge");
    assert_eq!(active_badge.branch, "fix-auth");
    assert!(active_badge.active_inside);
    assert!(active_badge.owned);
    assert_eq!(
      state.effective_cwd(),
      Some("/workspaces/repo/.agents/worktrees/fix-auth")
    );

    // Returning to source repository marks active_inside = false without losing branch context.
    state.apply_follow_frame(SessionFollowFrame::Event {
      event: make_event("workspace-root/change", 11, json!({ "cwd": "/workspaces/repo" })),
    });
    let exited_badge = state.worktree_badge().expect("expected historical worktree badge");
    assert_eq!(exited_badge.branch, "fix-auth");
    assert!(!exited_badge.active_inside);

    // Segment boundary check: sibling prefix must not falsely match.
    assert!(!path_within(
      "/workspaces/repo/.agents/worktrees/fix",
      "/workspaces/repo/.agents/worktrees/fix-auth"
    ));

    // Sidebar summary helper extracts active worktree directly from projections.
    let summary = SessionSummary {
      session_id: "sess-wt".to_string(),
      updated_at: 200,
      running: false,
      agent_available: true,
      format_status: None,
      parent_session_id: None,
      origin: None,
      blank: false,
      cwd: Some("/workspaces/repo".to_string()),
      projections: Some(dsh_client_rs::SessionProjectionHints {
        kind: "complete".to_string(),
        as_of_seq: 10,
        values: projections,
      }),
    };
    let sidebar_badge = session_worktree_badge(&summary).expect("sidebar worktree badge");
    assert_eq!(sidebar_badge.branch, "fix-auth");
    assert!(sidebar_badge.active_inside);
  }

  #[test]
  fn applies_isolated_assistant_stream_frames_cleanly() {
    let mut slot = None;
    assert!(apply_assistant_stream_frame(
      &mut slot,
      SessionAssistantStreamFrame::Start {
        attempt_id: "att-1".into(),
        revision: 1,
        turn: 1,
        step: 1,
        started_after_seq: 10,
      },
    ));
    assert!(apply_assistant_stream_frame(
      &mut slot,
      SessionAssistantStreamFrame::Chunk {
        attempt_id: "att-1".into(),
        revision: 1,
        index: 0,
        time: 101,
        chunk: StreamChunk::Known(KnownStreamChunk::TextDelta {
          index: 0,
          text: "Hello ".into(),
        }),
      },
    ));
    assert!(apply_assistant_stream_frame(
      &mut slot,
      SessionAssistantStreamFrame::Chunk {
        attempt_id: "att-1".into(),
        revision: 1,
        index: 1,
        time: 102,
        chunk: StreamChunk::Known(KnownStreamChunk::TextDelta {
          index: 0,
          text: "world".into(),
        }),
      },
    ));
    assert_eq!(slot.as_ref().map(|d| d.text.as_str()), Some("Hello world"));

    // Mismatched attempt end must not clear the active attempt.
    assert!(!apply_assistant_stream_frame(
      &mut slot,
      SessionAssistantStreamFrame::End {
        attempt_id: "att-other".into(),
        revision: 1,
        index: 2,
        outcome: SessionAssistantEndOutcome::Abandoned,
      },
    ));
    assert!(slot.is_some());

    // Matching attempt end clears the isolated slot cleanly.
    assert!(!apply_assistant_stream_frame(
      &mut slot,
      SessionAssistantStreamFrame::End {
        attempt_id: "att-1".into(),
        revision: 1,
        index: 2,
        outcome: SessionAssistantEndOutcome::Committed {
          seq: 12,
          event_type: "assistant/message".into(),
        },
      },
    ));
    assert!(slot.is_none());
  }

  #[test]
  fn parses_timeline_projection_and_bounds_raw_event_ring_buffer() {
    let mut values = BTreeMap::new();
    values.insert(
      "timeline".to_string(),
      json!({
        "activeTreeId": "tree-1",
        "trees": [{
          "id": "tree-1",
          "title": "Release v1.0",
          "description": "Ship desktop & web",
          "tasks": [
            {
              "id": "t-1",
              "parent": null,
              "title": "Build artifacts",
              "description": "",
              "status": "done",
              "done": [2, 2],
              "priority": "P0",
              "note": "Completed cleanly"
            },
            {
              "id": "t-2",
              "parent": "t-1",
              "title": "Run smoke checks",
              "description": "",
              "status": "active",
              "done": [1, 2],
              "priority": "P1",
              "note": "Checking macOS"
            }
          ]
        }],
        "reports": [{
          "id": "rep-1",
          "level": 0,
          "start": 1000,
          "end": 2000,
          "toolCount": 5,
          "covered": 5,
          "summary": {
            "progress": ["Compiled release binary"],
            "uncertainties": [],
            "userActions": ["Approve deploy"]
          }
        }],
        "error": null
      }),
    );

    let mut tr = TranscriptState::new("sess-tl");
    tr.apply_follow_frame(SessionFollowFrame::Snapshot {
      header: SessionWireHeader {
        version: 1,
        id: "sess-tl".to_string(),
        created_at: 1000,
        cwd: Some("/workspaces".to_string()),
        parent_session: None,
        is_seeded: false,
        origin: None,
        delegation_depth: None,
        agent_preset: None,
      },
      cursor: 5,
      records: vec![SessionEventEntry {
        kind: "event".into(),
        event: make_event("turn/start", 1, json!({ "turn": 1 })),
      }],
      has_more: false,
      projections: SessionProjectionBaseline {
        as_of_seq: 1,
        values,
      },
      assistant_stream: None,
    });

    let tl = tr.timeline.as_ref().expect("timeline projection parsed");
    assert!(!tl.is_empty());
    let active = tl.active_tree().expect("active tree resolved");
    assert_eq!(active.title, "Release v1.0");
    assert_eq!(active.completed_and_total(), (1, 2));
    assert!((active.tasks[1].progress_ratio() - 0.5).abs() < 1e-6);
    assert_eq!(tl.reports.len(), 1);

    // Bounded raw-event ring buffer never exceeds MAX_RAW_EVENTS.
    for seq in 2..=(MAX_RAW_EVENTS as u64 + 25) {
      tr.apply_follow_frame(SessionFollowFrame::Event {
        event: make_event(
          "plugin",
          seq,
          json!({ "type": "plugin:timeline/tree", "seq": seq }),
        ),
      });
    }
    assert_eq!(tr.raw_events.len(), MAX_RAW_EVENTS);
    assert_eq!(
      tr.raw_events.last().map(|r| r.seq),
      Some(MAX_RAW_EVENTS as u64 + 25)
    );
    assert_eq!(
      tr.raw_events.last().map(|r| r.summary.as_str()),
      Some("plugin:timeline/tree")
    );
  }

  #[test]
  fn snapshot_does_not_double_apply_inbox_splices_and_hides_non_user_notices() {
    let plan_notice = json!({
      "id": "notice-1",
      "role": "user",
      "content": [{ "type": "text", "text": "The user switched this session to plan mode." }],
      "source": { "kind": "plan-mode", "form": "notice", "summary": "The user switched this session to plan mode." }
    });
    let user_steer = json!({
      "id": "steer-1",
      "role": "user",
      "content": [{ "type": "text", "text": "Focus on tests first" }],
      "source": { "kind": "user", "rpcId": "req-1" }
    });

    let mut values = BTreeMap::new();
    values.insert(
      "inbox".to_string(),
      json!({
        "next-turn": [],
        "next-step": [plan_notice, user_steer]
      }),
    );
    values.insert(
      "plan".to_string(),
      json!({ "active": false, "pending": true }),
    );

    let mut state = TranscriptState::new("sess-c71a");
    state.apply_follow_frame(SessionFollowFrame::Snapshot {
      header: SessionWireHeader {
        version: 4,
        id: "sess-c71a".into(),
        created_at: 100,
        cwd: Some("/workspaces".into()),
        parent_session: None,
        is_seeded: false,
        origin: None,
        delegation_depth: None,
        agent_preset: Some("standard".into()),
      },
      cursor: 7,
      records: vec![
        SessionEventEntry {
          kind: "event".into(),
          event: make_event("plan/mode", 5, json!({ "active": true })),
        },
        SessionEventEntry {
          kind: "event".into(),
          event: make_event(
            "agent/inbox/spliced",
            6,
            json!({
              "target": "next-step",
              "start": 0,
              "inserted": [plan_notice]
            }),
          ),
        },
        SessionEventEntry {
          kind: "event".into(),
          event: make_event(
            "agent/inbox/spliced",
            7,
            json!({
              "target": "next-step",
              "start": 1,
              "inserted": [user_steer]
            }),
          ),
        },
      ],
      has_more: false,
      projections: SessionProjectionBaseline {
        as_of_seq: 7,
        values,
      },
      assistant_stream: None,
    });

    // Historical splices <= as_of_seq must NOT duplicate items already in projections.values.inbox.
    assert_eq!(state.queued_next_step.len(), 2);
    // Plan projection's pending=true must not be overwritten by historical plan/mode <= as_of_seq.
    assert!(!state.plan_mode.active);
    assert!(state.plan_mode.pending);

    // Only user-authored queued messages are surfaced to the Queue Dock.
    let visible = state.visible_queued_next_step();
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0].id, "steer-1");
    assert!(visible[0].editable);

    // Removing index 0 (the hidden internal plan-mode notice) must preserve user_steer at index 1.
    state.apply_follow_frame(SessionFollowFrame::Event {
      event: make_event(
        "agent/inbox/spliced",
        10,
        json!({
          "target": "next-step",
          "start": 0,
          "removedCount": 1,
          "inserted": []
        }),
      ),
    });
    assert_eq!(state.queued_next_step.len(), 1);
    assert_eq!(state.visible_queued_next_step().len(), 1);
    assert_eq!(state.visible_queued_next_step()[0].id, "steer-1");

    // Removing the user steer empties both raw and visible queues cleanly.
    state.apply_follow_frame(SessionFollowFrame::Event {
      event: make_event(
        "agent/inbox/spliced",
        11,
        json!({
          "target": "next-step",
          "start": 0,
          "removedCount": 1,
          "inserted": []
        }),
      ),
    });
    assert!(state.queued_next_step.is_empty());
    assert!(state.visible_queued_next_step().is_empty());
  }

  #[test]
  fn parses_structured_turn_end_reasons_and_localizes_notes() {
    use crate::i18n::Locale;

    assert_eq!(
      parse_turn_end_reason(Some(&json!({ "kind": "completed" }))),
      None
    );
    assert_eq!(
      parse_turn_end_reason(Some(&json!({ "kind": "blocked" }))),
      Some(("turn/blocked".to_string(), String::new()))
    );
    assert_eq!(
      parse_turn_end_reason(Some(&json!({
        "kind": "error",
        "error": { "code": "RATE_LIMIT", "message": "Quota exceeded" }
      }))),
      Some((
        "turn/error".to_string(),
        "Quota exceeded (RATE_LIMIT)".to_string(),
      ))
    );
    assert_eq!(
      parse_turn_end_reason(Some(&json!({
        "kind": "aborted",
        "reason": { "kind": "user" }
      }))),
      Some(("turn/aborted".to_string(), "user".to_string()))
    );

    let mut state = TranscriptState::new("sess-blocked");
    state.apply_follow_frame(SessionFollowFrame::Event {
      event: make_event(
        "turn/end",
        12,
        json!({ "turn": 1, "reason": { "kind": "blocked" } }),
      ),
    });
    assert!(matches!(
      state.entries.last(),
      Some(TranscriptEntry::SystemNote { label, detail, .. })
        if label == "turn/blocked" && detail.is_empty()
    ));

    let (en_label, en_detail) = format_system_note("turn/blocked", "", Locale::EnUs);
    assert_eq!(en_label, "Turn blocked");
    assert!(en_detail.contains("archived"));
    let (zh_label, zh_detail) = format_system_note("turn/blocked", "", Locale::ZhCn);
    assert_eq!(zh_label, "轮次已拦截");
    assert!(zh_detail.contains("归档"));
  }

  #[test]
  fn folds_non_user_system_reminders_into_context_injections_not_user_bubbles() {
    use crate::i18n::Locale;

    let mut state = TranscriptState::new("sess-ctx");
    state.apply_follow_frame(SessionFollowFrame::Event {
      event: make_event("turn/start", 7, json!({ "turn": 1 })),
    });
    state.apply_follow_frame(SessionFollowFrame::Event {
      event: make_event(
        "user/message",
        8,
        json!({
          "id": "m-user-1",
          "source": { "kind": "user" },
          "content": [{ "type": "text", "text": "What skills do you have?" }],
        }),
      ),
    });
    state.apply_follow_frame(SessionFollowFrame::Event {
      event: make_event(
        "user/message",
        9,
        json!({
          "id": "m-ctx-1",
          "source": { "kind": "latest-reminder", "form": "snapshot" },
          "content": [{
            "type": "text",
            "text": "<system-reminder>\nCurrent working directory: \"/workspaces\".\n</system-reminder>",
          }],
        }),
      ),
    });
    state.apply_follow_frame(SessionFollowFrame::Event {
      event: make_event(
        "user/message",
        10,
        json!({
          "id": "m-ctx-2",
          "source": { "kind": "skill-catalog", "form": "catalog" },
          "content": [{
            "type": "text",
            "text": "<system-reminder>\n<available_skills>dsh-doc</available_skills>\n</system-reminder>",
          }],
        }),
      ),
    });
    state.apply_follow_frame(SessionFollowFrame::Event {
      event: make_event(
        "user/message",
        11,
        json!({
          "id": "m-ctx-3",
          "source": { "kind": "skill-invocation", "name": "dsh-doc" },
          "content": [{ "type": "text", "text": "<skill_content>docs</skill_content>" }],
        }),
      ),
    });
    state.apply_follow_frame(SessionFollowFrame::Event {
      event: make_event(
        "user/message",
        12,
        json!({
          "id": "m-retry-1",
          "source": { "kind": "retry" },
          "content": [],
        }),
      ),
    });

    assert_eq!(state.entries.len(), 5);
    assert!(matches!(
      &state.entries[0],
      TranscriptEntry::User { seq: 8, text, .. } if text == "What skills do you have?"
    ));
    assert!(matches!(
      &state.entries[1],
      TranscriptEntry::ContextInjection { seq: 9, source_kind, label: None, text }
        if source_kind == "latest-reminder" && text == "Current working directory: \"/workspaces\"."
    ));
    assert!(matches!(
      &state.entries[2],
      TranscriptEntry::ContextInjection { seq: 10, source_kind, .. }
        if source_kind == "skill-catalog"
    ));
    assert!(matches!(
      &state.entries[3],
      TranscriptEntry::ContextInjection { seq: 11, source_kind, label: Some(name), .. }
        if source_kind == "skill-invocation" && name == "dsh-doc"
    ));
    assert!(matches!(
      &state.entries[4],
      TranscriptEntry::SystemNote { seq: 12, label, .. } if label == "retry"
    ));
    assert_eq!(state.turn_outline.len(), 1);
    assert_eq!(state.turn_outline[0].prompt, "What skills do you have?");

    assert_eq!(
      format_context_injection_title("latest-reminder", Locale::EnUs),
      "Session context"
    );
    assert_eq!(
      format_context_injection_title("skill-catalog", Locale::ZhCn),
      "可用技能目录"
    );
    assert_eq!(
      format_context_injection_title("time-context", Locale::EnUs),
      "Time context"
    );
  }
}
