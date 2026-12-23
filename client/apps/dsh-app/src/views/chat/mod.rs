//! Core Agent interaction workspace split by concern across `sidebar`, `messages`,
//! `composer`, and `dialogs`.

mod composer;
mod dialogs;
mod messages;
mod sidebar;

pub use composer::{
  AttachmentDock, QueueDockPanel, QuoteSourceKind, QuotedSnippet, QuotedSnippetsDock,
  format_quoted_prompt, quote_preview_excerpt,
};
pub use dialogs::{ExecHostPickerDialog, ExecHostPickerSeed, HandoffDialogSeed, SessionHandoffDialog};
pub use messages::{
  ArchivedSessionBanner, DeliverablesCard, DiffHunksView, GoalStatusBar, PlanModeBanner,
  ReasoningCollapsible, SessionAutoResumeBanner, TimelineTaskTreeCard, UserMessageBubble,
  split_text_for_translation,
};
pub use sidebar::SessionOutlineStatsPanel;

use composer::{
  CompletionOption, build_completion_options, permission_preset_label,
  permission_preset_option_label,
};
use dialogs::WorkspacePickerDialog;
use messages::{StreamingDraftHost, TranscriptEntryRow};
use sidebar::SessionRailContent;

use std::rc::Rc;

use dioxus::html::HasFileData;
use dioxus::prelude::*;
use dioxus_shadcn::{
  Alert, AlertDescription, AlertStyle, AlertVariant, Badge, BadgeSize, BadgeStyle, BadgeVariant,
  Button, ButtonSize, ButtonVariant, Dialog, DialogClose, DialogContent, DialogDescription,
  DialogOverlay, DialogTitle, Dropdown, DropdownContent, DropdownItem, DropdownSeparator,
  DropdownTrigger, Empty, EmptyActions, EmptyDescription, EmptyHeader, EmptyTitle,
  InputSize, Kbd, KbdSize, Label, LayoutOrientation, MessageGroup, NativeSelect,
  NativeSelectGroup, NativeSelectOption, NativeSelectSize, ResizableHandle, ResizablePanel,
  ResizablePanelGroup, Sheet, SheetClose, SheetContent, SheetOverlay, SheetSide, SheetSize,
  Spinner, SpinnerSize, Switch, TextareaSize, button_class, use_density,
};
use crate::ime_input::{Input, Textarea};
use dsh_client_rs::{
  CommandDescriptor, CommandResult, CommandSubmitAttachment, ConnectionState, CreateGoalRequest,
  EditGoalRequest, ExecHostOptionState, FileReferenceCandidate, GoalRef,
  MessageFeedbackDeleteRequest, MessageFeedbackItem, MessageFeedbackPutRequest, PromptContentPart,
  PromptMode, RewindRequest, SessionAddress, SessionCreateRequest, SessionFollowFrame,
  SessionFollowRequest, SessionForkRequest, SessionListRequest, SessionPageRequest,
  SessionPromptRequest, SessionReferenceMentionCandidate, SessionSearchValue,
  SessionSelectModelRequest, SessionSummary, SidechatForkRequest, SkillEntry, WorkspaceByteRange,
  WorkspaceByteReadOptions,
};
use uuid::Uuid;

use crate::attachments::{AttachmentKind, AttachmentQueue};
use crate::clipboard;
use crate::composer::{
  ComposerTrigger, apply_completion, detect_composer_trigger, parse_leading_slash_command,
};
use crate::download;
use crate::hosts::{ComposerSendMode, is_loopback_url};
use crate::i18n::{CopyKey, Locale};
use crate::local_agent::{
  DEFAULT_BRIDGE_TTL_SECONDS, StartDesktopBridgeRequest, probe_desktop_bridge,
  start_desktop_bridge, stop_desktop_bridge,
};
use crate::local_fs::read_local_file_bytes;
use crate::state::{AppState, BannerKind, NavSection, append_mention_to_draft};
use crate::transcript::{
  StreamingDraft, TranscriptEntry, TranscriptState, WorktreeBadgeInfo,
  apply_assistant_stream_frame, session_display_title,
};
use crate::views::file_preview::{MAX_IMAGE_PREVIEW_BYTES, image_mime_for_path};
use crate::views::files::format_file_at_mention;
use crate::views::subagents::{
  AgentTeamPanel, SubagentNavTarget, SubagentTreeBar, SubagentViewerDialog,
};
use crate::views::workbench::{RightWorkbenchPanel, WorkbenchState};


pub const DEFAULT_VISIBLE_ENTRIES: usize = 80;
pub const AUTO_SCROLL_BOTTOM_THRESHOLD_PX: f64 = 56.0;

/// Compute the starting index for segmented long-session rendering so ultra-long
/// transcripts render only the trailing `window` entries until expanded.
pub fn compute_visible_window_start(total: usize, window: usize) -> usize {
  total.saturating_sub(window.max(1))
}

/// Return true when a scrollable viewport is already positioned at (or within
/// `threshold_px` of) its bottom edge.
pub fn is_near_bottom(
  scroll_top: f64,
  client_height: f64,
  scroll_height: f64,
  threshold_px: f64,
) -> bool {
  if !scroll_top.is_finite() || !client_height.is_finite() || !scroll_height.is_finite() {
    return true;
  }
  if scroll_height <= client_height {
    return true;
  }
  let remaining = scroll_height - (scroll_top + client_height);
  remaining <= threshold_px.max(0.0)
}

/// Pick the first visible entry sequence number that satisfies an outline jump to `target_seq`.
pub fn find_scroll_target_entry_seq(entries: &[TranscriptEntry], target_seq: u64) -> Option<u64> {
  entries
    .iter()
    .find(|e| e.seq() >= target_seq)
    .map(TranscriptEntry::seq)
}

/// Determine whether a composer keydown should submit the prompt.
/// Always guards against active IME composition (`is_composing`) and lets `Ctrl/⌘+Enter` submit in both modes.
pub fn should_submit_composer(
  mode: ComposerSendMode,
  key: &Key,
  modifiers: Modifiers,
  is_composing: bool,
  completion_open: bool,
) -> bool {
  if is_composing || *key != Key::Enter {
    return false;
  }
  if modifiers.ctrl() || modifiers.meta() {
    return true;
  }
  mode == ComposerSendMode::Enter
    && !completion_open
    && !modifiers.shift()
    && !modifiers.alt()
}

/// Determine whether pressing `Esc` in the composer should abort the currently running turn.
pub fn should_abort_turn_on_escape(
  key: &Key,
  is_composing: bool,
  completion_open: bool,
  is_running: bool,
) -> bool {
  *key == Key::Escape && !is_composing && !completion_open && is_running
}

/// Clamp desktop 3-pane split percentages `(session_rail, main_chat, workbench)` so all
/// visible panes stay legible and sum cleanly to `100.0%`.
pub fn clamp_pane_layout(rail_pct: f64, wb_pct: f64, workbench_open: bool) -> (f64, f64, f64) {
  let rail_raw = if rail_pct.is_finite() { rail_pct } else { 22.0 };
  let wb_raw = if wb_pct.is_finite() { wb_pct } else { 32.0 };
  if !workbench_open {
    let rail = rail_raw.clamp(14.0, 36.0);
    return (rail, 100.0 - rail, 0.0);
  }
  let rail = rail_raw.clamp(14.0, 34.0);
  let max_wb = (100.0 - rail - 30.0).clamp(22.0, 50.0);
  let wb = wb_raw.clamp(22.0, max_wb);
  let main = (100.0 - rail - wb).max(30.0);
  (rail, main, wb)
}

fn find_session<'a>(sessions: &'a [SessionSummary], id: &str) -> Option<&'a SessionSummary> {
  sessions.iter().find(|s| s.session_id == id)
}

/// Primary Agent Chat view mounted at `NavSection::Chat`.
#[component]
pub fn ChatView() -> Element {
  let state = use_context::<AppState>();
  let locale = (state.locale)();
  let connected = state.client.read().is_some();
  let snap = state.snapshot.read().clone();

  let mut transcript = use_signal(TranscriptState::default);
  let mut streaming_draft = use_signal(|| None::<StreamingDraft>);
  let mut follow_seq = use_signal(|| 0u64);
  let mut follow_error = use_signal(|| None::<String>);
  let mut loading_older = use_signal(|| false);

  let mut session_skills = use_signal(Vec::<SkillEntry>::new);
  let mut session_commands = use_signal(Vec::<CommandDescriptor>::new);
  let mut at_file_candidates = use_signal(Vec::<FileReferenceCandidate>::new);
  let mut at_session_candidates = use_signal(Vec::<SessionReferenceMentionCandidate>::new);
  let mut at_lookup_seq = use_signal(|| 0u64);
  let mut at_loading = use_signal(|| false);
  let mut completion_index = use_signal(|| 0usize);
  let mut completion_dismissed_draft = use_signal(|| None::<String>);

  let mut attachment_queue = use_signal(AttachmentQueue::default);
  let mut pending_quotes = use_signal(Vec::<QuotedSnippet>::new);
  let mut drag_depth = use_signal(|| 0i32);
  let mut pasting_image = use_signal(|| false);
  let mut sending = use_signal(|| false);
  let mut prompt_mode = use_signal(|| PromptMode::Queue);

  let mut mobile_sessions_open = use_signal(|| false);
  let mut workbench = use_signal(WorkbenchState::default);
  let mut session_rail_pct = use_signal(|| state.hosts.peek().session_rail_pct_f64());
  let mut workbench_pct = use_signal(|| state.hosts.peek().workbench_pct_f64());
  let mut ws_picker_open = use_signal(|| false);
  let mut exec_host_state = use_signal(|| None::<ExecHostOptionState>);
  let mut exec_host_dialog_open = use_signal(|| false);
  let mut rename_dialog_open = use_signal(|| false);
  let mut rename_input = use_signal(String::new);

  let perm_busy = use_signal(|| false);
  let mut perm_confirm_target = use_signal(|| None::<(String, String)>);
  let mut forking = use_signal(|| false);
  let mut export_dialog_open = use_signal(|| false);
  let mut handoff_dialog_open = use_signal(|| false);
  let mut export_include_descendants = use_signal(|| false);
  let mut export_busy = use_signal(|| false);
  let mut ws_rename_target = use_signal(|| None::<(String, String)>);
  let mut ws_rename_input = use_signal(String::new);
  let mut ws_delete_target = use_signal(|| None::<(String, String, String)>);
  let mut goal_dialog_open = use_signal(|| false);
  let mut goal_edit_ref = use_signal(|| None::<GoalRef>);
  let mut goal_objective_input = use_signal(String::new);
  let mut goal_max_rounds_input = use_signal(String::new);
  let mut goal_submitting = use_signal(|| false);
  let mut feedback_note_target = use_signal(|| None::<(String, String, Option<MessageFeedbackItem>)>);
  let mut feedback_note_input = use_signal(String::new);
  let mut feedback_submitting = use_signal(|| false);
  let mut subagent_viewer_target = use_signal(|| None::<SubagentNavTarget>);
  let mut team_busy = use_signal(|| false);
  let mut team_disable_confirm = use_signal(|| None::<String>);
  let mut rewind_target = use_signal(|| None::<(String, String, String)>);
  let mut rewinding = use_signal(|| false);

  let show_archived = use_signal(|| false);
  let session_search = use_signal(String::new);
  let search_hits = use_signal(|| None::<SessionSearchValue>);
  let mut outline_open = use_signal(|| false);
  let mut highlighted_seq = use_signal(|| None::<u64>);
  let mut scroll_target_seq = use_signal(|| None::<u64>);
  let mut jumping_to_seq = use_signal(|| false);
  let mut visible_entry_window = use_signal(|| DEFAULT_VISIBLE_ENTRIES);
  let mut messages_viewport = use_signal(|| None::<Rc<MountedData>>);
  let mut bottom_sentinel = use_signal(|| None::<Rc<MountedData>>);
  let mut pinned_to_bottom = use_signal(|| true);
  let mut scroll_tick = use_signal(|| 0u64);

  let active_session_id = snap.active_session_id.clone();
  let conn_seq = (state.connection_seq)();
  let perm_tick = snap.permission_catalog_tick;

  // Refresh permission catalog whenever the Host broadcasts `permission-presets/catalog-changed`.
  use_effect(use_reactive(&perm_tick, move |tick| {
    if tick == 0 {
      return;
    }
    spawn(async move {
      if let Some(client) = state.client.peek().clone()
        && let Ok(catalog) = client.permission_presets_catalog().await
      {
        let mut s = state.snapshot;
        s.write().permission_catalog = Some(catalog);
      }
    });
  }));

  // Follow active session live (`session/follow` with `assistant_stream: true`) and refresh its skills.
  use_effect(use_reactive(
    (&active_session_id, &conn_seq),
    move |(maybe_sid, _seq)| {
      let next_fseq = follow_seq.peek().wrapping_add(1);
      follow_seq.set(next_fseq);
      follow_error.set(None);
      attachment_queue.write().clear();
      pending_quotes.write().clear();
      drag_depth.set(0);
      highlighted_seq.set(None);
      scroll_target_seq.set(None);
      pinned_to_bottom.set(true);
      visible_entry_window.set(DEFAULT_VISIBLE_ENTRIES);
      session_skills.set(Vec::new());
      session_commands.set(Vec::new());
      at_file_candidates.set(Vec::new());
      at_session_candidates.set(Vec::new());
      let stale_sidechats = workbench.peek().sidechat_session_ids();
      workbench.write().reset_for_session();
      if !stale_sidechats.is_empty()
        && let Some(client_cleanup) = state.client.peek().clone()
      {
        spawn(async move {
          for side_id in stale_sidechats {
            let _ = client_cleanup.archive_unused_sidechat(side_id).await;
          }
        });
      }

      let Some(sid) = maybe_sid else {
        transcript.set(TranscriptState::default());
        streaming_draft.set(None);
        exec_host_state.set(None);
        exec_host_dialog_open.set(false);
        return;
      };
      transcript.set(TranscriptState::new(sid.clone()));
      streaming_draft.set(None);
      exec_host_state.set(None);
      exec_host_dialog_open.set(false);

      let Some(client) = state.client.peek().clone() else {
        return;
      };

      // Load skills catalog for this session.
      {
        let client_skills = client.clone();
        let sid_skills = sid.clone();
        spawn(async move {
          if let Ok(list) = client_skills.list_skills(sid_skills).await
            && *follow_seq.peek() == next_fseq
          {
            session_skills.set(list.skills);
          }
        });
      }

      // Open `session/follow` live stream with automatic re-follow on carrier reconnect.
      spawn(async move {
        let mut conn_rx = client.subscribe_connection_state();
        loop {
          if *follow_seq.peek() != next_fseq {
            return;
          }
          let req = SessionFollowRequest {
            address: SessionAddress::session(sid.clone()),
            max_messages: Some(60),
            turn_window: None,
            activate: Some(true),
            assistant_stream: Some(true),
          };
          match client.follow_session(req).await {
            Ok(mut stream) => {
              follow_error.set(None);
              let mut commands_loaded = false;
              while let Some(item) = stream.next_item().await {
                if *follow_seq.peek() != next_fseq {
                  return;
                }
                match item {
                  Ok(frame) => {
                    match frame {
                      SessionFollowFrame::AssistantStream { frame: stream_frame } => {
                        let active = apply_assistant_stream_frame(
                          &mut streaming_draft.write(),
                          stream_frame,
                        );
                        if active && !transcript.peek().running {
                          transcript.write().running = true;
                        }
                        let next_tick = scroll_tick.peek().wrapping_add(1);
                        scroll_tick.set(next_tick);
                      }
                      other_frame => {
                        let is_snapshot =
                          matches!(other_frame, SessionFollowFrame::Snapshot { .. });
                        let is_title_event = matches!(
                          &other_frame,
                          SessionFollowFrame::Event { event }
                            if matches!(event.kind.as_str(), "session/title" | "title/set")
                        );
                        let is_turn_end = matches!(
                          &other_frame,
                          SessionFollowFrame::Event { event } if event.kind == "turn/end"
                        );
                        let is_timeline_event = matches!(
                          &other_frame,
                          SessionFollowFrame::Event { event }
                            if event.kind == "plugin"
                              && event
                                .data
                                .get("type")
                                .and_then(|v| v.as_str())
                                .is_some_and(|t| t.starts_with("plugin:timeline/"))
                        );
                        let clears_stream = matches!(
                          &other_frame,
                          SessionFollowFrame::Event { event }
                            if matches!(event.kind.as_str(), "assistant/message" | "turn/end")
                        );
                        {
                          let mut tr = transcript.write();
                          tr.apply_follow_frame(other_frame);
                          if is_snapshot {
                            streaming_draft.set(tr.streaming.take());
                          } else if clears_stream {
                            streaming_draft.set(None);
                          }
                        }
                        let next_tick = scroll_tick.peek().wrapping_add(1);
                        scroll_tick.set(next_tick);
                        if is_snapshot || is_title_event {
                          let latest_title = transcript.peek().title.clone();
                          if let Some(new_title) = latest_title {
                            let mut snap_mut = state.snapshot;
                            if let Some(summary) = snap_mut
                              .write()
                              .sessions
                              .iter_mut()
                              .find(|s| s.session_id == sid)
                            {
                              crate::transcript::apply_session_title_override(summary, &new_title);
                            }
                          }
                        }
                        if is_turn_end || is_timeline_event {
                          let client_proj = client.clone();
                          let sid_proj = sid.clone();
                          spawn(async move {
                            if let Ok(raw) = client_proj.session_projections(&sid_proj).await
                              && let Some(vals) = raw.get("values").and_then(|v| v.as_object())
                              && *follow_seq.peek() == next_fseq
                            {
                              let map: std::collections::BTreeMap<String, serde_json::Value> = vals
                                .iter()
                                .map(|(k, v)| (k.clone(), v.clone()))
                                .collect();
                              transcript
                                .write()
                                .apply_stats_and_outline_from_projections(&map);
                            }
                          });
                        }
                        if is_snapshot && !commands_loaded {
                          commands_loaded = true;
                          let client_cmd = client.clone();
                          let sid_cmd = sid.clone();
                          spawn(async move {
                            if let Ok(cmds) = client_cmd.list_commands(sid_cmd).await
                              && *follow_seq.peek() == next_fseq
                            {
                              session_commands.set(cmds);
                            }
                          });
                          let client_fb = client.clone();
                          let sid_fb = sid.clone();
                          spawn(async move {
                            if let Ok(res) = client_fb.list_message_feedback(sid_fb).await
                              && res.ok
                              && let Some(val) = res.value
                              && *follow_seq.peek() == next_fseq
                            {
                              let mut tr = transcript.write();
                              for item in val.items {
                                tr.feedback.insert(item.message_id.clone(), item);
                              }
                            }
                          });
                          // Probe optional SSH Execution Host Remote (`execHostOption/state`, hidden when disabled).
                          let client_eh = client.clone();
                          let sid_eh = sid.clone();
                          spawn(async move {
                            if let Ok(eh) = client_eh.exec_host_state(sid_eh).await
                              && *follow_seq.peek() == next_fseq
                              && (!eh.hosts.is_empty() || eh.selection.is_some())
                            {
                              exec_host_state.set(Some(eh));
                            }
                          });
                        }
                      }
                    }
                  }
                  Err(err) => {
                    if err.is_carrier_lost() {
                      break;
                    }
                    let loc = *state.locale.peek();
                    follow_error.set(Some(format!(
                      "{}{err}",
                      loc.pick("会话流中断：", "Session stream interrupted: ")
                    )));
                    break;
                  }
                }
              }
            }
            Err(err) => {
              if !err.is_carrier_lost() {
                let loc = *state.locale.peek();
                follow_error.set(Some(format!(
                  "{}{err}",
                  loc.pick("无法订阅会话流：", "Failed to subscribe to session stream: ")
                )));
                return;
              }
            }
          }

          // Wait for a fresh Connected state before re-subscribing.
          loop {
            if *follow_seq.peek() != next_fseq {
              return;
            }
            if conn_rx.changed().await.is_err() {
              return;
            }
            match &*conn_rx.borrow() {
              ConnectionState::Connected { .. } => break,
              ConnectionState::Closed => return,
              _ => {}
            }
          }
        }
      });
    },
  ));

  // Keep the viewport anchored to the bottom on new messages/deltas while pinned.
  use_effect(move || {
    let _tick = scroll_tick();
    if !*pinned_to_bottom.peek() || scroll_target_seq.peek().is_some() {
      return;
    }
    if let Some(sentinel) = bottom_sentinel.peek().clone() {
      spawn(async move {
        let _ = sentinel
          .scroll_to_with_options(ScrollToOptions {
            behavior: ScrollBehavior::Instant,
            vertical: ScrollLogicalPosition::End,
            horizontal: ScrollLogicalPosition::Nearest,
          })
          .await;
      });
    }
  });

  // Trigger `@file` and `@session` remote discovery whenever the active draft ends in an `@` token.
  let draft_now = state.draft_for_session(active_session_id.as_deref());
  let active_trigger = detect_composer_trigger(&draft_now);
  let at_query_key = match &active_trigger {
    Some(ComposerTrigger::At { query, .. }) => Some(query.clone()),
    _ => None,
  };
  use_effect(use_reactive(
    (&active_session_id, &at_query_key),
    move |(maybe_sid, maybe_query)| {
      let next_lseq = at_lookup_seq.peek().wrapping_add(1);
      at_lookup_seq.set(next_lseq);
      completion_index.set(0);

      let (Some(sid), Some(query)) = (maybe_sid, maybe_query) else {
        at_loading.set(false);
        at_file_candidates.set(Vec::new());
        at_session_candidates.set(Vec::new());
        return;
      };
      let Some(client) = state.client.peek().clone() else {
        return;
      };
      at_loading.set(true);

      let client_files = client.clone();
      let sid_files = sid.clone();
      let q_files = query.clone();
      spawn(async move {
        let files = client_files
          .list_file_references(sid_files, q_files)
          .await
          .unwrap_or_default();
        if *at_lookup_seq.peek() == next_lseq {
          at_file_candidates.set(files);
          at_loading.set(false);
        }
      });

      let client_sess = client;
      let sid_sess = sid;
      let q_sess = query;
      spawn(async move {
        let sessions = client_sess
          .list_session_reference_candidates(sid_sess, q_sess)
          .await
          .unwrap_or_default();
        if *at_lookup_seq.peek() == next_lseq {
          at_session_candidates.set(sessions);
        }
      });
    },
  ));

  if !connected {
    return rsx! {
      div { class: "mx-auto max-w-2xl p-6",
        Empty {
          EmptyHeader {
            EmptyTitle {
              if locale == Locale::EnUs { "Not connected to DSH Server" } else { "尚未连接到 DSH Server" }
            }
            EmptyDescription {
              if locale == Locale::EnUs {
                "Configure and connect to a remote DSH Server (via public HTTPS or SSH tunnel) on the Servers page to start chatting with the Agent."
              } else {
                "请先在「服务器」页配置并连接远端 DSH Server（公网 HTTPS 或 SSH 隧道），即可开始 Agent 对话。"
              }
            }
          }
          EmptyActions {
            Button {
              size: ButtonSize::Sm,
              class: "whitespace-nowrap shrink-0",
              onclick: move |_| {
                let mut nav = state.nav;
                nav.set(NavSection::Hosts);
              },
              "{locale.t(CopyKey::CommonGoToHosts)}"
            }
          }
        }
      }
    };
  }

  let refresh_sessions = move || {
    spawn(async move {
      if let Some(client) = state.client.peek().clone()
        && let Ok(list) = client.list_sessions(SessionListRequest::default()).await
      {
        let mut s = state.snapshot;
        s.write().sessions = list.items;
      }
    });
  };

  let create_session_in_workspace = move |workspace_id: Option<String>| {
    spawn(async move {
      let Some(client) = state.client.peek().clone() else {
        return;
      };
      let req = SessionCreateRequest {
        workspace_id,
        ..SessionCreateRequest::default()
      };
      match client.create_session(req).await {
        Ok(created) => {
          let new_sid = created.session_id.clone();
          if let Ok(list) = client.list_sessions(SessionListRequest::default()).await {
            let mut s = state.snapshot;
            let mut w = s.write();
            w.sessions = list.items;
            w.active_session_id = Some(new_sid);
          } else {
            let mut s = state.snapshot;
            s.write().active_session_id = Some(new_sid);
          }
          mobile_sessions_open.set(false);
        }
        Err(err) => {
          state.notify(
            BannerKind::Error,
            format!("{}{err}", locale.pick("创建会话失败：", "Failed to create session: ")),
          );
        }
      }
    });
  };

  let upload_local_item = move |sid: String, local_id: String| {
    let mut queue = attachment_queue;
    spawn(async move {
      let Some((name, kind, payload)) = queue.write().begin_upload(&local_id) else {
        return;
      };
      let Some(client) = state.client.peek().clone() else {
        queue.write().mark_failed(
          &local_id,
          locale
            .pick("当前未连接到 DSH Server", "Not connected to DSH Server")
            .to_string(),
        );
        return;
      };
      let res = match kind {
        AttachmentKind::Image { mime } => {
          client.upload_image(&sid, payload, mime, Some(&name)).await
        }
        AttachmentKind::File => client.upload_file(&sid, payload, Some(&name)).await,
      };
      match res {
        Ok(receipt) => {
          queue.write().mark_uploaded(&local_id, receipt.receipt_id);
        }
        Err(err) => {
          let err_text = err.to_string();
          queue.write().mark_failed(&local_id, err_text.clone());
          let msg = if locale == Locale::EnUs {
            format!("Failed to upload {name}: {err_text}")
          } else {
            format!("上传 {name} 失败：{err_text}")
          };
          state.notify(BannerKind::Error, msg);
        }
      }
    });
  };

  let mut stage_and_upload =
    move |sid: String, raw_name: String, mime_hint: Option<String>, bytes: Vec<u8>| {
      match attachment_queue
        .write()
        .enqueue(&raw_name, mime_hint.as_deref(), bytes)
      {
        Ok(local_id) => upload_local_item(sid, local_id),
        Err(reason) => state.notify(BannerKind::Error, reason),
      }
    };

  // Web (WASM): listen to native `window` paste events via pure `web-sys` (zero `eval`)
  // so pressing Ctrl/⌘+V with a screenshot uploads immediately without touching text paste.
  #[cfg(target_arch = "wasm32")]
  use_effect(move || {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<clipboard::ClipboardImage>();
    let Some(guard) = clipboard::attach_web_paste_listener(tx) else {
      return;
    };
    spawn(async move {
      let _keep_guard = guard;
      while let Some(img) = rx.recv().await {
        if let Some(sid) = state.snapshot.peek().active_session_id.clone() {
          stage_and_upload(sid, img.name, Some(img.mime.to_string()), img.bytes);
        } else {
          let loc = *state.locale.peek();
          state.notify(
            BannerKind::Info,
            loc.pick(
              "请先选择或新建一个会话后再粘贴截图",
              "Please select or create a session before pasting a screenshot",
            ),
          );
        }
      }
    });
  });

  let mut send_prompt = move || {
    let Some(sid) = state.snapshot.peek().active_session_id.clone() else {
      state.notify(
        BannerKind::Error,
        locale.pick("请先选择或新建一个会话", "Please select or create a session first"),
      );
      return;
    };
    if state.snapshot.peek().is_session_archived(&sid) {
      state.notify(
        BannerKind::Error,
        locale.pick(
          "当前会话已归档，服务端会拦截推理；请先点击上方「取消归档并恢复」再发送消息",
          "This session is archived and cannot run turns. Click \"Unarchive & Restore\" first.",
        ),
      );
      return;
    }
    let text = state
      .peek_draft_for_session(Some(&sid))
      .trim()
      .to_string();
    if attachment_queue.read().has_in_flight() {
      state.notify(
        BannerKind::Info,
        locale.pick(
          "附件正在上传中，请稍候完成后再发送",
          "Attachments are still uploading; please wait before sending",
        ),
      );
      return;
    }
    let ready_receipts = attachment_queue.read().ready_receipt_ids();
    let staged_quotes = pending_quotes.read().clone();
    if text.is_empty() && ready_receipts.is_empty() && staged_quotes.is_empty() {
      return;
    }

    // Client-side `/handoff` and `/mobile` slash commands open the Continue on Mobile dialog.
    if staged_quotes.is_empty()
      && ready_receipts.is_empty()
      && parse_leading_slash_command(&text)
        .is_some_and(|cmd| cmd.eq_ignore_ascii_case("handoff") || cmd.eq_ignore_ascii_case("mobile"))
    {
      state.clear_draft_for_session(Some(&sid));
      completion_dismissed_draft.set(None);
      handoff_dialog_open.set(true);
      return;
    }

    // Client-side `/rc [on|off|status]` slash command manages Desktop Remote Control Bridge.
    if staged_quotes.is_empty()
      && ready_receipts.is_empty()
      && parse_leading_slash_command(&text).is_some_and(|cmd| cmd.eq_ignore_ascii_case("rc"))
    {
      state.clear_draft_for_session(Some(&sid));
      completion_dismissed_draft.set(None);
      let arg = text
        .split_whitespace()
        .nth(1)
        .unwrap_or("status")
        .to_ascii_lowercase();
      let loc = *state.locale.peek();
      if !state.peek_capabilities().local_agent_host {
        state.notify(
          BannerKind::Info,
          loc.pick(
            "/rc 远程控制桥接仅可在 macOS / Linux 桌面端开启；请在手机「节点」页选择在线桌面节点。",
            "/rc remote control bridge runs on macOS / Linux Desktop; select an online desktop node from the Nodes page on Mobile.",
          ),
        );
        return;
      }
      let projects = state.local_projects.peek().clone();
      let ws_dir = state.active_local_project.peek().clone();
      let relay_host = state
        .hosts
        .peek()
        .hosts
        .iter()
        .find(|h| !is_loopback_url(&h.base_url) && h.has_token())
        .cloned();
      spawn(async move {
        match arg.as_str() {
          "on" | "start" => {
            let Some(relay) = relay_host else {
              state.notify(
                BannerKind::Error,
                loc.pick(
                  "请先在「服务器」页保存一个带 Token 的公网云端服务器，再运行 /rc on。",
                  "Save a remote cloud server profile with a Bearer token in Hosts before running /rc on.",
                ),
              );
              return;
            };
            let req = StartDesktopBridgeRequest {
              relay_url: relay.base_url.clone(),
              relay_token: relay.bearer_token.clone(),
              node_id: None,
              node_name: None,
              workspace_dir: ws_dir,
              ttl_seconds: DEFAULT_BRIDGE_TTL_SECONDS,
              caffeinate: true,
            };
            let res = {
              #[cfg(not(target_arch = "wasm32"))]
              {
                let (tx, rx) = tokio::sync::oneshot::channel();
                let _ = std::thread::Builder::new()
                  .name("dsh-rc-on".to_string())
                  .spawn(move || {
                    let _ = tx.send(start_desktop_bridge(&projects, &req));
                  });
                rx.await
                  .unwrap_or_else(|_| Err("Remote control worker cancelled".to_string()))
              }
              #[cfg(target_arch = "wasm32")]
              {
                start_desktop_bridge(&projects, &req)
              }
            };
            match res {
              Ok(st) => {
                let lbl = st.node_name.or(st.node_id).unwrap_or_default();
                let exp = st.expires_at.unwrap_or_else(|| "4h".to_string());
                state.notify(
                  BannerKind::Success,
                  if loc == Locale::EnUs {
                    format!("Remote Control ON ({lbl}) via {} · expires {exp}. Run /handoff to send this session to Mobile.", relay.base_url)
                  } else {
                    format!("远程控制已开启（{lbl}，经由 {}，到期 {exp}）。输入 /handoff 即可把当前 Mac 会话推送到手机。", relay.base_url)
                  },
                );
              }
              Err(err) => state.notify(BannerKind::Error, err),
            }
          }
          "off" | "stop" => {
            let res = {
              #[cfg(not(target_arch = "wasm32"))]
              {
                let (tx, rx) = tokio::sync::oneshot::channel();
                let _ = std::thread::Builder::new()
                  .name("dsh-rc-off".to_string())
                  .spawn(move || {
                    let _ = tx.send(stop_desktop_bridge(&projects));
                  });
                rx.await
                  .unwrap_or_else(|_| Err("Remote control stop cancelled".to_string()))
              }
              #[cfg(target_arch = "wasm32")]
              {
                stop_desktop_bridge(&projects)
              }
            };
            match res {
              Ok(_) => state.notify(
                BannerKind::Info,
                loc.pick("已关闭手机远程控制桥接 (/rc off)", "Remote Control bridge disabled (/rc off)"),
              ),
              Err(err) => state.notify(BannerKind::Error, err),
            }
          }
          _ => {
            let st = {
              #[cfg(not(target_arch = "wasm32"))]
              {
                let (tx, rx) = tokio::sync::oneshot::channel();
                let _ = std::thread::Builder::new()
                  .name("dsh-rc-status".to_string())
                  .spawn(move || {
                    let _ = tx.send(probe_desktop_bridge(&projects));
                  });
                rx.await.unwrap_or_default()
              }
              #[cfg(target_arch = "wasm32")]
              {
                probe_desktop_bridge(&projects)
              }
            };
            if st.running {
              let lbl = st.node_name.or(st.node_id).unwrap_or_default();
              let relay = st.relay_url.unwrap_or_default();
              let exp = st.expires_at.unwrap_or_default();
              let conn = if st.connected {
                loc.pick("在线", "online")
              } else {
                loc.pick("重连中", "reconnecting")
              };
              state.notify(
                BannerKind::Info,
                if loc == Locale::EnUs {
                  format!("Remote Control: {conn} ({lbl} -> {relay}, expires {exp}). Use `/rc off` to stop.")
                } else {
                  format!("远程控制状态：{conn}（{lbl} -> {relay}，到期 {exp}）。输入 `/rc off` 可立即断开。")
                },
              );
            } else {
              state.notify(
                BannerKind::Info,
                loc.pick(
                  "远程控制桥接当前未开启。输入 `/rc on` 即可开启手机远程接管本机 Mac 会话。",
                  "Remote Control bridge is OFF. Run `/rc on` to allow Mobile takeover of local Mac sessions.",
                ),
              );
            }
          }
        }
      });
      return;
    }
    let final_text = if staged_quotes.is_empty() {
      text.clone()
    } else {
      format_quoted_prompt(&staged_quotes, &text, *state.locale.peek())
    };
    let mode = prompt_mode();
    let matched_host_cmd = staged_quotes.is_empty()
      && parse_leading_slash_command(&text)
        .map(|name| {
          let known = session_commands.peek();
          known.iter().any(|c| c.name.eq_ignore_ascii_case(name))
        })
        .unwrap_or(false);

    sending.set(true);
    pinned_to_bottom.set(true);
    scroll_target_seq.set(None);
    state.clear_draft_for_session(Some(&sid));
    attachment_queue.write().retain_unsent(&ready_receipts);
    pending_quotes.write().clear();
    completion_dismissed_draft.set(None);

    spawn(async move {
      let Some(client) = state.client.peek().clone() else {
        sending.set(false);
        return;
      };

      if matched_host_cmd {
        let cmd_attachments: Vec<CommandSubmitAttachment> = ready_receipts
          .iter()
          .map(|rid| CommandSubmitAttachment::File {
            receipt_id: rid.clone(),
          })
          .collect();
        match client
          .execute_command(sid.clone(), text.clone(), cmd_attachments)
          .await
        {
          Ok(Some(exec)) => {
            match exec.result {
              CommandResult::Success { text: msg, .. } => {
                let notice = msg.unwrap_or_else(|| {
                  format!("{}{text}", locale.pick("已执行命令：", "Executed command: "))
                });
                state.notify(BannerKind::Success, notice);
                if parse_leading_slash_command(&text)
                  .is_some_and(|n| n.eq_ignore_ascii_case("export"))
                {
                  export_dialog_open.set(true);
                }
              }
              CommandResult::Error { text: err } => {
                state.notify(
                  BannerKind::Error,
                  format!("{}{err}", locale.pick("命令执行失败：", "Command failed: ")),
                );
              }
            }
            sending.set(false);
            return;
          }
          Ok(None) => {
            // Unmatched command falls through to normal prompt submission (e.g. Skills).
          }
          Err(err) => {
            state.notify(
              BannerKind::Error,
              format!(
                "{}{err}",
                locale.pick("执行斜杠命令失败：", "Failed to execute slash command: ")
              ),
            );
            sending.set(false);
            return;
          }
        }
      }

      let mut parts = Vec::new();
      for rid in ready_receipts {
        parts.push(PromptContentPart::file(rid));
      }
      if !final_text.is_empty() {
        parts.push(PromptContentPart::text(final_text));
      }
      let req = SessionPromptRequest {
        request_id: format!("req-{}", Uuid::new_v4()),
        session_id: sid,
        mode,
        content: parts,
        client_time_zone: None,
      };
      if let Err(err) = client.prompt_session(req).await {
        state.notify(
          BannerKind::Error,
          format!("{}{err}", locale.pick("发送消息失败：", "Failed to send message: ")),
        );
      }
      sending.set(false);
    });
  };

  let current_transcript = transcript.read().clone();
  let current_summary = active_session_id
    .as_deref()
    .and_then(|id| find_session(&snap.sessions, id))
    .cloned();
  let is_active_archived = active_session_id
    .as_deref()
    .is_some_and(|sid| snap.is_session_archived(sid));
  let is_running = current_transcript.running
    || current_summary.as_ref().is_some_and(|s| s.running);
  let header_title = current_transcript
    .title
    .clone()
    .or_else(|| current_summary.as_ref().map(session_display_title))
    .unwrap_or_else(|| locale.pick("未选择会话", "No session selected").to_string());
  let current_preset = current_transcript
    .header
    .as_ref()
    .and_then(|h| h.agent_preset.clone());
  let is_blank_session = current_summary
    .as_ref()
    .is_some_and(|s| s.blank)
    && current_transcript.entries.is_empty();

  // Resolve current model key (`provider::model`) for the NativeSelect control.
  let current_model_key = current_transcript
    .selected_model
    .as_ref()
    .or_else(|| snap.models.as_ref().map(|m| &m.default))
    .map(|m| format!("{}::{}", m.provider, m.model))
    .unwrap_or_default();

  let current_permission_key = current_transcript
    .permission_preset
    .clone()
    .or_else(|| {
      snap
        .permission_catalog
        .as_ref()
        .map(|c| c.default_preset.clone())
    })
    .unwrap_or_default();

  let apply_permission_preset = move |sid: String, preset: String| {
    let mut busy = perm_busy;
    let mut tr = transcript;
    busy.set(true);
    spawn(async move {
      if let Some(client) = state.client.peek().clone() {
        match client.set_permission_preset(sid, preset.clone()).await {
          Ok(sel) => {
            tr.write().permission_preset = Some(sel.current_value.clone());
            state.notify(
              BannerKind::Success,
              format!(
                "{}{}",
                locale.pick("已切换权限预设：", "Switched permission preset: "),
                permission_preset_label(&sel.current_value, locale)
              ),
            );
          }
          Err(err) => {
            state.notify(
              BannerKind::Error,
              format!(
                "{}{err}",
                locale.pick("切换权限预设失败：", "Failed to switch permission preset: ")
              ),
            );
          }
        }
      }
      busy.set(false);
    });
  };

  let send_mode = (state.composer_send_mode)();
  let workbench_docked_open = workbench.read().open && active_session_id.is_some();
  let workbench_is_split = workbench.read().secondary_tab_id.is_some();
  let wb_ceiling = if workbench_is_split { 64.0 } else { 50.0 };
  let (rail_size, main_size, wb_size) =
    clamp_pane_layout(session_rail_pct(), workbench_pct(), workbench_docked_open);
  let wb_max_pct = (100.0 - rail_size - 26.0).clamp(22.0, wb_ceiling);
  let more_trigger_cls = button_class(ButtonVariant::Outline, ButtonSize::Xs, use_density(), "");

  rsx! {
    div { class: "flex h-full min-h-0 overflow-hidden",
      ResizablePanelGroup {
        orientation: LayoutOrientation::Horizontal,
        class: "h-full min-h-0 flex-1 overflow-hidden",

        // Desktop Workspace & Session rail (hidden below lg, where a Sheet provides it)
        ResizablePanel {
          size: rail_size,
          min_size: 14.0,
          max_size: 36.0,
          class: "hidden shrink-0 flex-col border-r border-border bg-card/50 lg:flex overflow-hidden",
          SessionRailContent {
            show_archived,
            session_search,
            search_hits,
            on_open_ws_picker: move |_| ws_picker_open.set(true),
            on_create_session: create_session_in_workspace,
            on_select_session: move |sid: String| {
              let mut s = state.snapshot;
              s.write().select_session(sid);
            },
            on_refresh: move |_| refresh_sessions(),
            on_rename_workspace: move |(ws_id, current_title): (String, String)| {
              ws_rename_input.set(current_title.clone());
              ws_rename_target.set(Some((ws_id, current_title)));
            },
            on_delete_workspace: move |(ws_id, title, path): (String, String, String)| {
              ws_delete_target.set(Some((ws_id, title, path)));
            },
          }
        }

        ResizableHandle {
          orientation: LayoutOrientation::Horizontal,
          value: rail_size,
          min: 14.0,
          max: 36.0,
          step: 2.0,
          class: "hidden lg:flex shrink-0",
          title: locale.pick("拖拽调整会话栏宽度", "Drag to resize session rail"),
          on_resize: move |delta: f64| {
            let next = (session_rail_pct() + delta).clamp(14.0, 36.0);
            session_rail_pct.set(next);
          },
          on_resize_commit: move |committed: f64| {
            let clean = committed.round().clamp(14.0, 36.0);
            session_rail_pct.set(clean);
            state.save_pane_splits(Some(clean as u8), None);
          },
        }

        // Main Conversation Column (with full-area file drag-and-drop upload zone)
        ResizablePanel {
          size: main_size,
          min_size: 30.0,
          max_size: 100.0,
          class: "flex min-w-0 flex-1 flex-col overflow-hidden",
          div {
            class: "relative flex h-full min-h-0 min-w-0 flex-1 flex-col overflow-hidden",
        ondragenter: move |evt: DragEvent| {
          evt.prevent_default();
          drag_depth.set(drag_depth().saturating_add(1));
        },
        ondragover: move |evt: DragEvent| {
          evt.prevent_default();
        },
        ondragleave: move |_evt: DragEvent| {
          drag_depth.set(drag_depth().saturating_sub(1).max(0));
        },
        ondrop: move |evt: DragEvent| {
          evt.prevent_default();
          drag_depth.set(0);
          let mut df_sig = state.dragged_file;
          let internal_drag = df_sig.write().take();
          let Some(sid) = state.snapshot.peek().active_session_id.clone() else {
            state.notify(
              BannerKind::Info,
              locale.pick(
                "请先选择或新建一个会话后再拖入文件",
                "Please select or create a session before dropping files",
              ),
            );
            return;
          };
          if let Some(dragged) = internal_drag {
            let loc = *state.locale.peek();
            let mention_target = if let Some(root) = dragged.local_root.as_deref() {
              format!(
                "{}/{}",
                root.trim_end_matches('/'),
                dragged.path.trim_start_matches('/')
              )
            } else {
              dragged.path.clone()
            };
            let mention = format_file_at_mention(&mention_target);
            if !dragged.is_dir
              && let Some(mime) = image_mime_for_path(&dragged.path)
            {
              let drag_path = dragged.path.clone();
              let drag_root = dragged.local_root.clone();
              let fallback_mention = mention.clone();
              let file_name = drag_path
                .rsplit('/')
                .next()
                .filter(|s| !s.is_empty())
                .unwrap_or("image.png")
                .to_string();
              spawn(async move {
                let bytes_opt: Option<Vec<u8>> = if let Some(root) = drag_root {
                  #[cfg(not(target_arch = "wasm32"))]
                  {
                    let (tx, rx) = tokio::sync::oneshot::channel();
                    let _ = std::thread::Builder::new()
                      .name("dsh-drag-local-img".to_string())
                      .spawn(move || {
                        let _ = tx.send(read_local_file_bytes(
                          &root,
                          &drag_path,
                          MAX_IMAGE_PREVIEW_BYTES,
                        ));
                      });
                    rx.await
                      .ok()
                      .and_then(Result::ok)
                      .filter(|b| b.eof && b.data.len() <= MAX_IMAGE_PREVIEW_BYTES)
                      .map(|b| b.data)
                  }
                  #[cfg(target_arch = "wasm32")]
                  {
                    read_local_file_bytes(&root, &drag_path, MAX_IMAGE_PREVIEW_BYTES)
                      .ok()
                      .filter(|b| b.eof && b.data.len() <= MAX_IMAGE_PREVIEW_BYTES)
                      .map(|b| b.data)
                  }
                } else if let Some(client) = state.client.peek().clone() {
                  client
                    .read_workspace_file_bytes(
                      sid.clone(),
                      drag_path,
                      WorkspaceByteReadOptions {
                        range: Some(WorkspaceByteRange {
                          offset: Some(0),
                          length: Some((MAX_IMAGE_PREVIEW_BYTES + 1) as u64),
                        }),
                        base_file: None,
                      },
                    )
                    .await
                    .ok()
                    .filter(|b| b.eof && b.data.len() <= MAX_IMAGE_PREVIEW_BYTES)
                    .map(|b| b.data)
                } else {
                  None
                };

                if let Some(bytes) = bytes_opt {
                  stage_and_upload(sid, file_name.clone(), Some(mime.to_string()), bytes);
                  state.notify(
                    BannerKind::Info,
                    if loc == Locale::EnUs {
                      format!("Staged image attachment from workspace: {file_name}")
                    } else {
                      format!("已暂存拖入图片附件：{file_name}")
                    },
                  );
                } else if !fallback_mention.is_empty() {
                  let existing = state.peek_draft_for_session(Some(&sid));
                  let next = append_mention_to_draft(&existing, &fallback_mention);
                  state.set_draft_for_session(Some(&sid), next);
                  state.notify(
                    BannerKind::Info,
                    if loc == Locale::EnUs {
                      format!("Inserted file reference {fallback_mention}")
                    } else {
                      format!("已插入文件引用 {fallback_mention}")
                    },
                  );
                }
              });
            } else if !mention.is_empty() {
              let existing = state.peek_draft_for_session(Some(&sid));
              let next = append_mention_to_draft(&existing, &mention);
              state.set_draft_for_session(Some(&sid), next);
              state.notify(
                BannerKind::Info,
                if loc == Locale::EnUs {
                  format!("Inserted file reference {mention}")
                } else {
                  format!("已插入文件引用 {mention}")
                },
              );
            }
            return;
          }
          let files = evt.files();
          if files.is_empty() {
            return;
          }
          spawn(async move {
            for file in files {
              let name = file.name();
              let mime_hint = file.content_type();
              match file.read_bytes().await {
                Ok(bytes) => stage_and_upload(sid.clone(), name, mime_hint, bytes.to_vec()),
                Err(err) => {
                  let msg = if locale == Locale::EnUs {
                    format!("Failed to read dropped file {name}: {err}")
                  } else {
                    format!("读取拖入文件 {name} 失败：{err}")
                  };
                  state.notify(BannerKind::Error, msg);
                }
              }
            }
          });
        },

        if drag_depth() > 0 && active_session_id.is_some() {
          {
            let active_internal_drag = state.dragged_file.read().clone();
            rsx! {
              div { class: "pointer-events-none absolute inset-3 z-30 flex flex-col items-center justify-center gap-2 rounded-xl border-2 border-dashed border-primary bg-background/90 backdrop-blur-xs shadow-lg",
                if let Some(df) = active_internal_drag {
                  if !df.is_dir && image_mime_for_path(&df.path).is_some() {
                    div { class: "text-base font-semibold text-primary",
                      if locale == Locale::EnUs {
                        "Drop to stage image attachment"
                      } else {
                        "松开鼠标即可暂存图片附件"
                      }
                    }
                  } else {
                    div { class: "text-base font-semibold text-primary",
                      if locale == Locale::EnUs {
                        "Drop to insert @mention into composer"
                      } else {
                        "松开鼠标即可插入 @路径引用"
                      }
                    }
                  }
                  div { class: "dsh-mono text-xs text-muted-foreground", "{df.path}" }
                } else {
                  div { class: "text-base font-semibold text-primary",
                    if locale == Locale::EnUs { "Drop files to upload attachments" } else { "松开鼠标即可上传附件" }
                  }
                  div { class: "text-xs text-muted-foreground",
                    if locale == Locale::EnUs {
                      "Supports multiple files and image thumbnail previews (up to 20 MB per file, max 12 files)"
                    } else {
                      "支持多文件拖放与图片缩略图预览（单文件上限 20 MB，最多 12 个）"
                    }
                  }
                }
              }
            }
          }
        }

        // Session Top Toolbar — stable 2-zone header (Title + Actions on row 1, Selectors on row 2)
        // so zh-CN / en-US copy changes and resizable pane drags never produce jagged 2–3 line wraps.
        div { class: "flex flex-col gap-2 border-b border-border bg-card/60 px-3 py-2 sm:px-4 shrink-0",
          div { class: "flex items-center justify-between gap-2 min-w-0",
            div { class: "flex min-w-0 flex-1 items-center gap-2",
              Button {
                variant: ButtonVariant::Outline,
                size: ButtonSize::Xs,
                class: "lg:hidden shrink-0",
                onclick: move |_| mobile_sessions_open.set(true),
                if locale == Locale::EnUs { "Sessions" } else { "会话列表" }
              }
              if is_running {
                Spinner { size: SpinnerSize::Sm, class: "text-primary shrink-0" }
              }
              div { class: "min-w-0 flex-1",
                div { class: "flex items-center gap-1.5 min-w-0",
                  span { class: "truncate text-sm font-semibold leading-tight text-foreground", "{header_title}" }
                  if is_active_archived {
                    Badge {
                      variant: BadgeVariant::Warning,
                      style: BadgeStyle::Soft,
                      size: BadgeSize::Xs,
                      class: "whitespace-nowrap shrink-0",
                      if locale == Locale::EnUs { "Archived" } else { "已归档" }
                    }
                  }
                  if active_session_id.is_some() {
                    Button {
                      variant: ButtonVariant::Ghost,
                      size: ButtonSize::Xs,
                      class: "h-6 px-1.5 text-[11px] text-muted-foreground hover:text-foreground shrink-0",
                      onclick: move |_| {
                        rename_input.set(header_title.clone());
                        rename_dialog_open.set(true);
                      },
                      "{locale.t(CopyKey::ChatRename)}"
                    }
                  }
                }
                {
                  let effective_cwd = current_transcript.effective_cwd().map(String::from);
                  let wt_badge = current_transcript.worktree_badge();
                  rsx! {
                    if wt_badge.is_some() || effective_cwd.is_some() {
                      div { class: "mt-0.5 flex flex-wrap items-center gap-1.5 min-w-0",
                        if let Some(badge) = wt_badge {
                          WorktreeStatusBadge { badge }
                        }
                        if let Some(cwd) = effective_cwd {
                          div { class: "truncate text-[11px] text-muted-foreground dsh-mono", "{cwd}" }
                        }
                      }
                    }
                  }
                }
              }
            }

            div { class: "flex shrink-0 items-center gap-1.5",
              if let Some(sid_actions) = active_session_id.clone() {
                {
                  let sid_fork = sid_actions.clone();
                  let sid_team = sid_actions.clone();
                  let team_enabled = current_transcript
                    .agent_team
                    .as_ref()
                    .is_some_and(|t| t.enabled);
                  let is_root_session = current_transcript.subagent_identity.is_none();
                  let outline_count = current_transcript.turn_outline.len();
                  let side_count = current_transcript.side_conversations.len();
                  rsx! {
                    if is_root_session && team_enabled {
                      Badge {
                        variant: BadgeVariant::Info,
                        style: BadgeStyle::Soft,
                        size: BadgeSize::Xs,
                        class: "shrink-0 whitespace-nowrap",
                        if locale == Locale::EnUs { "Team" } else { "团队协作" }
                      }
                    }
                    Button {
                      variant: if workbench.read().open { ButtonVariant::Soft } else { ButtonVariant::Outline },
                      size: ButtonSize::Xs,
                      class: "whitespace-nowrap",
                      onclick: move |_| {
                        let mut wb = workbench.write();
                        if wb.open {
                          wb.open = false;
                        } else if wb.tabs.is_empty() {
                          wb.open_browser();
                        } else {
                          wb.open = true;
                        }
                      },
                      if workbench.read().open {
                        "{locale.t(CopyKey::ChatWorkbench)} ({workbench.read().tabs.len()})"
                      } else {
                        "{locale.t(CopyKey::ChatWorkbench)}"
                      }
                    }
                    Dropdown {
                      DropdownTrigger { class: "{more_trigger_cls} whitespace-nowrap",
                        "aria-label": if locale == Locale::EnUs { "More session actions" } else { "更多会话操作" },
                        if locale == Locale::EnUs { "More ▾" } else { "更多 ▾" }
                      }
                      DropdownContent { class: "w-52",
                        DropdownItem {
                          onclick: move |_| outline_open.set(!outline_open()),
                          if outline_count == 0 {
                            "{locale.t(CopyKey::ChatOutlineStats)}"
                          } else if outline_open() {
                            if locale == Locale::EnUs {
                              "Hide Outline ({outline_count})"
                            } else {
                              "收起大纲与统计 ({outline_count})"
                            }
                          } else if locale == Locale::EnUs {
                            "Outline & Stats ({outline_count})"
                          } else {
                            "大纲与统计 ({outline_count})"
                          }
                        }
                        DropdownItem {
                          disabled: forking(),
                          onclick: move |_| {
                            let Some(sid) = state.snapshot.peek().active_session_id.clone() else {
                              return;
                            };
                            forking.set(true);
                            spawn(async move {
                              if let Some(client) = state.client.peek().clone() {
                                match client
                                  .fork_sidechat(SidechatForkRequest {
                                    session_id: sid,
                                    title_prefix: Some(if locale == Locale::EnUs {
                                      "Sidechat".to_string()
                                    } else {
                                      "支线问答".to_string()
                                    }),
                                  })
                                  .await
                                {
                                  Ok(forked) => {
                                    workbench.write().open_sidechat(forked.session_id, None);
                                    state.notify(
                                      BannerKind::Success,
                                      if locale == Locale::EnUs {
                                        "Opened sidechat in right workbench"
                                      } else {
                                        "已在右侧工作台开启支线问答"
                                      },
                                    );
                                  }
                                  Err(err) => {
                                    state.notify(
                                      BannerKind::Error,
                                      if locale == Locale::EnUs {
                                        format!("Failed to start sidechat: {err}")
                                      } else {
                                        format!("开启支线问答失败：{err}")
                                      },
                                    );
                                  }
                                }
                              }
                              forking.set(false);
                            });
                          },
                          if side_count == 0 {
                            "{locale.t(CopyKey::ChatSidechat)}"
                          } else {
                            "{locale.t(CopyKey::ChatSidechat)} ({side_count})"
                          }
                        }
                        DropdownItem {
                          disabled: forking(),
                          onclick: move |_| {
                            let sid = sid_fork.clone();
                            forking.set(true);
                            spawn(async move {
                              if let Some(client) = state.client.peek().clone() {
                                let req = SessionForkRequest {
                                  session_id: sid,
                                  at_seq: None,
                                  allow_migration: None,
                                  origin: None,
                                };
                                match client.fork_session(req).await {
                                  Ok(forked) => {
                                    let new_id = forked.session_id;
                                    if let Ok(list) = client.list_sessions(SessionListRequest::default()).await {
                                      let mut s = state.snapshot;
                                      let mut w = s.write();
                                      w.sessions = list.items;
                                      w.active_session_id = Some(new_id.clone());
                                    } else {
                                      let mut s = state.snapshot;
                                      s.write().active_session_id = Some(new_id.clone());
                                    }
                                    state.notify(
                                      BannerKind::Success,
                                      if locale == Locale::EnUs {
                                        "Forked a new session from current conversation"
                                      } else {
                                        "已从当前会话分叉创建新会话"
                                      },
                                    );
                                  }
                                  Err(err) => {
                                    let text = err.to_string();
                                    let msg = if text.contains("session/fork-unavailable") {
                                      if locale == Locale::EnUs {
                                        "Cannot fork: current session has no completed turns yet".to_string()
                                      } else {
                                        "无法分叉：当前会话尚无已完成轮次".to_string()
                                      }
                                    } else if locale == Locale::EnUs {
                                      format!("Failed to fork session: {err}")
                                    } else {
                                      format!("分叉会话失败：{err}")
                                    };
                                    state.notify(BannerKind::Error, msg);
                                  }
                                }
                              }
                              forking.set(false);
                            });
                          },
                          "{locale.t(CopyKey::ChatFork)}"
                        }
                        DropdownItem {
                          onclick: move |_| handoff_dialog_open.set(true),
                          if locale == Locale::EnUs {
                            "Continue on Mobile (/handoff)"
                          } else {
                            "转到手机继续 (/handoff)"
                          }
                        }
                        DropdownItem {
                          onclick: move |_| export_dialog_open.set(true),
                          "{locale.t(CopyKey::ChatExport)}"
                        }
                        DropdownItem {
                          onclick: move |_| workbench.write().open_event_inspector(),
                          if locale == Locale::EnUs {
                            "Raw Event Inspector"
                          } else {
                            "原始事件检查器"
                          }
                        }
                        DropdownSeparator {}
                        if is_root_session {
                          DropdownItem {
                            disabled: team_busy(),
                            onclick: move |_| {
                              let sid = sid_team.clone();
                              if team_enabled {
                                team_disable_confirm.set(Some(sid));
                                return;
                              }
                              team_busy.set(true);
                              spawn(async move {
                                if let Some(client) = state.client.peek().clone() {
                                  match client.set_agent_team_enabled(sid, true).await {
                                    Ok(()) => {
                                      let mut t = transcript.write();
                                      match t.agent_team.as_mut() {
                                        Some(team) => team.enabled = true,
                                        None => {
                                          t.agent_team = Some(dsh_client_rs::TeamProjection {
                                            enabled: true,
                                            tasks: Vec::new(),
                                            failure: None,
                                          });
                                        }
                                      }
                                      state.notify(
                                        BannerKind::Success,
                                        if locale == Locale::EnUs {
                                          "Enabled Agent Team mode"
                                        } else {
                                          "已开启智能体团队协作模式"
                                        },
                                      );
                                    }
                                    Err(err) => {
                                      state.notify(
                                        BannerKind::Error,
                                        if locale == Locale::EnUs {
                                          format!("Failed to enable Agent Team: {err}")
                                        } else {
                                          format!("开启团队协作失败：{err}")
                                        },
                                      );
                                    }
                                  }
                                }
                                team_busy.set(false);
                              });
                            },
                            if team_enabled {
                              if locale == Locale::EnUs { "Disable Agent Team" } else { "关闭团队协作" }
                            } else if locale == Locale::EnUs {
                              "Enable Agent Team"
                            } else {
                              "开启团队协作"
                            }
                          }
                        }
                        DropdownItem {
                          onclick: move |_| {
                            let mut nav = state.nav;
                            nav.set(NavSection::Runtime);
                          },
                          "{locale.t(CopyKey::ChatRuntimeShortcut)}"
                        }
                      }
                    }
                  }
                }
              } else {
                Button {
                  variant: ButtonVariant::Outline,
                  size: ButtonSize::Xs,
                  onclick: move |_| {
                    let mut nav = state.nav;
                    nav.set(NavSection::Runtime);
                  },
                  "{locale.t(CopyKey::ChatRuntimeShortcut)}"
                }
              }
            }
          }

          // Row 2: Model, Agent Preset, and Permission Preset controls
          if active_session_id.is_some()
            && (snap.models.is_some()
              || current_preset.is_some()
              || (is_blank_session && !snap.presets.is_empty())
              || snap.permission_catalog.as_ref().is_some_and(|c| !c.options.is_empty()))
          {
            div { class: "flex flex-wrap items-center gap-2",
              // Model selector
              if let Some(catalog) = &snap.models
                && let Some(sid_model) = active_session_id.clone()
              {
                div { class: "min-w-[10.5rem] flex-1 sm:flex-none sm:w-52",
                  NativeSelect {
                    size: NativeSelectSize::Sm,
                    "aria-label": if locale == Locale::EnUs { "Select model" } else { "选择模型" },
                    on_value_change: move |val: String| {
                      if let Some((provider, model)) = val.split_once("::") {
                        let req = SessionSelectModelRequest {
                          session_id: sid_model.clone(),
                          provider: provider.to_string(),
                          model: model.to_string(),
                          reasoning_effort: None,
                        };
                        spawn(async move {
                          if let Some(client) = state.client.peek().clone() {
                            match client.select_model(req).await {
                              Ok(res) => {
                                transcript.write().selected_model = Some(res.selected);
                                state.notify(
                                  BannerKind::Success,
                                  if locale == Locale::EnUs {
                                    "Updated session model"
                                  } else {
                                    "已切换会话模型"
                                  },
                                );
                              }
                              Err(err) => {
                                state.notify(
                                  BannerKind::Error,
                                  if locale == Locale::EnUs {
                                    format!("Failed to select model: {err}")
                                  } else {
                                    format!("切换模型失败：{err}")
                                  },
                                );
                              }
                            }
                          }
                        });
                      }
                    },
                    for group in catalog.groups.iter() {
                      NativeSelectGroup { key: "{group.id}", label: group.name.clone(),
                        for m in group.models.iter() {
                          {
                            let opt_val = format!("{}::{}", group.id, m.id);
                            rsx! {
                              NativeSelectOption {
                                key: "{opt_val}",
                                value: opt_val.clone(),
                                selected: current_model_key == opt_val,
                                "{m.name}"
                              }
                            }
                          }
                        }
                      }
                    }
                  }
                }
              }

              // Agent Preset selector (editable on blank session, badge otherwise)
              if is_blank_session
                && !snap.presets.is_empty()
                && let Some(sid_preset) = active_session_id.clone()
              {
                div { class: "w-32 shrink-0",
                  NativeSelect {
                    size: NativeSelectSize::Sm,
                    "aria-label": if locale == Locale::EnUs { "Select Agent Preset" } else { "选择 Agent Preset" },
                    on_value_change: move |preset_id: String| {
                      let sid = sid_preset.clone();
                      spawn(async move {
                        if let Some(client) = state.client.peek().clone() {
                          match client.select_agent_preset(sid, preset_id).await {
                            Ok(chosen) => {
                              if let Some(h) = transcript.write().header.as_mut() {
                                h.agent_preset = Some(chosen.clone());
                              }
                              state.notify(
                                BannerKind::Success,
                                if locale == Locale::EnUs {
                                  format!("Selected preset: {chosen}")
                                } else {
                                  format!("已选择 Preset：{chosen}")
                                },
                              );
                            }
                            Err(err) => {
                              state.notify(
                                BannerKind::Error,
                                if locale == Locale::EnUs {
                                  format!("Failed to select preset: {err}")
                                } else {
                                  format!("切换 Preset 失败：{err}")
                                },
                              );
                            }
                          }
                        }
                      });
                    },
                    for p in snap.presets.iter() {
                      NativeSelectOption {
                        key: "{p.id}",
                        value: p.id.clone(),
                        selected: current_preset.as_deref() == Some(p.id.as_str())
                          || (current_preset.is_none() && p.is_default),
                        "{p.name.as_deref().unwrap_or(&p.id)}"
                      }
                    }
                  }
                }
              } else if let Some(preset) = &current_preset {
                Badge {
                  variant: BadgeVariant::Outline,
                  style: BadgeStyle::Outline,
                  size: BadgeSize::Sm,
                  class: "shrink-0 whitespace-nowrap",
                  "Preset: {preset}"
                }
              }

              // Permission Preset switcher (`permissionPresets/{catalog,set}`)
              if let Some(perm_catalog) = &snap.permission_catalog
                && !perm_catalog.options.is_empty()
                && let Some(sid_perm) = active_session_id.clone()
              {
                {
                  let has_current = perm_catalog
                    .options
                    .iter()
                    .any(|o| o.value == current_permission_key);
                  let current_perm_for_change = current_permission_key.clone();
                  rsx! {
                    div { class: "w-40 shrink-0",
                      NativeSelect {
                        size: NativeSelectSize::Sm,
                        disabled: perm_busy(),
                        "aria-label": if locale == Locale::EnUs { "Permission preset" } else { "权限预设" },
                        on_value_change: move |val: String| {
                          if val == "custom" || val == current_perm_for_change {
                            return;
                          }
                          if matches!(val.as_str(), "danger-full-access" | "auto") {
                            perm_confirm_target.set(Some((sid_perm.clone(), val)));
                          } else {
                            apply_permission_preset(sid_perm.clone(), val);
                          }
                        },
                        for opt in perm_catalog.options.iter() {
                          NativeSelectOption {
                            key: "{opt.value}",
                            value: opt.value.clone(),
                            selected: current_permission_key == opt.value,
                            "{permission_preset_option_label(opt, locale)}"
                          }
                        }
                        if !has_current && !current_permission_key.is_empty() {
                          NativeSelectOption {
                            value: "custom".to_string(),
                            selected: true,
                            disabled: true,
                            if locale == Locale::EnUs {
                              "Custom ({current_permission_key})"
                            } else {
                              "自定义 ({current_permission_key})"
                            }
                          }
                        }
                      }
                    }
                  }
                }
              }

              // Optional SSH Execution Host selector (`execHostOption/*`, hidden when server disables it)
              if let Some(eh) = exec_host_state.read().clone()
                && active_session_id.is_some()
              {
                {
                  let sel_label = match &eh.selection {
                    Some(sel) => {
                      let host_name = eh
                        .hosts
                        .iter()
                        .find(|h| h.handle == sel.host)
                        .map(|h| h.display_name.as_str())
                        .unwrap_or(sel.host.as_str());
                      format!("SSH: {host_name} · {}", sel.cwd)
                    }
                    None => locale
                      .pick("执行主机: 本机", "Exec Host: Local")
                      .to_string(),
                  };
                  let has_remote = eh.selection.is_some();
                  rsx! {
                    Button {
                      variant: if has_remote { ButtonVariant::Soft } else { ButtonVariant::Outline },
                      size: ButtonSize::Xs,
                      class: "max-w-56 truncate whitespace-nowrap shrink-0 dsh-mono text-[11px]",
                      title: locale.pick(
                        "切换本会话的 SSH 远程执行主机与工作目录",
                        "Select SSH remote execution host and working directory for this session",
                      ),
                      onclick: move |_| exec_host_dialog_open.set(true),
                      "{sel_label}"
                    }
                  }
                }
              }

              // Desktop -> Mobile Session Handoff quick trigger (`/handoff`)
              if !state.capabilities().form_factor.is_mobile() && active_session_id.is_some() {
                Button {
                  variant: ButtonVariant::Outline,
                  size: ButtonSize::Xs,
                  class: "whitespace-nowrap shrink-0 text-[11px]",
                  title: locale.pick(
                    "发送当前会话到手机继续（或输入 /handoff）",
                    "Continue this session on Mobile (or run /handoff)",
                  ),
                  onclick: move |_| handoff_dialog_open.set(true),
                  {locale.pick("转到手机", "To Mobile")}
                }
              }
            }
          }
        }

        // Session Auto-Resume recovery confirmation banner (`sessionAutoResume/watch`, hidden when empty/disabled)
        if let Some(auto_resume_view) = snap.auto_resume.clone()
          && !auto_resume_view.is_empty()
        {
          SessionAutoResumeBanner {
            view: auto_resume_view,
            on_select_session: move |sid: String| {
              let mut s = state.snapshot;
              s.write().select_session(sid);
            },
          }
        }

        // Side conversations quick reopen bar (`sideConversations` projection)
        if !current_transcript.side_conversations.is_empty() {
          div { class: "flex flex-wrap items-center gap-1.5 border-b border-border bg-muted/20 px-4 py-1.5 text-xs shrink-0",
            span { class: "text-[11px] text-muted-foreground",
              if locale == Locale::EnUs { "Sidechats:" } else { "已有支线问答：" }
            }
            for (idx, side_id) in current_transcript.side_conversations.iter().enumerate() {
              {
                let open_id = side_id.clone();
                let label = format!("{} #{}", locale.pick("支线", "Sidechat"), idx + 1);
                let label_cb = label.clone();
                rsx! {
                  button {
                    key: "side-chip-{side_id}",
                    r#type: "button",
                    class: "rounded-full border border-border bg-card px-2 py-0.5 text-[11px] whitespace-nowrap text-foreground hover:bg-accent",
                    onclick: move |_| {
                      workbench.write().open_sidechat(open_id.clone(), Some(label_cb.clone()));
                    },
                    "💬 {label}"
                  }
                }
              }
            }
          }
        }

        // Turn Outline & Whole-Session Stats Panel (`turnOutline` + `sessionStats`)
        if outline_open()
          && let Some(sid_outline) = active_session_id.clone()
        {
          {
            let loaded_tokens = current_transcript.computed_token_totals();
            rsx! {
              SessionOutlineStatsPanel {
                stats: current_transcript.session_stats.clone(),
                outline: current_transcript.turn_outline.clone(),
                loaded_tokens,
                highlighted_seq: highlighted_seq(),
                jumping: jumping_to_seq(),
                on_close: move |_| outline_open.set(false),
                on_jump_seq: move |target_seq: u64| {
                  highlighted_seq.set(Some(target_seq));
                  scroll_target_seq.set(Some(target_seq));
                  pinned_to_bottom.set(false);
                  // Expand segmented render window if target_seq lies in currently collapsed entries.
                  let entries_snapshot = transcript.peek().entries.clone();
                  if let Some(pos) = entries_snapshot.iter().position(|e| e.seq() >= target_seq) {
                    let needed = entries_snapshot.len().saturating_sub(pos).saturating_add(16);
                    if needed > *visible_entry_window.peek() {
                      visible_entry_window.set(needed);
                    }
                  }
                  let already_loaded = transcript
                    .peek()
                    .oldest_seq
                    .is_some_and(|oldest| oldest <= target_seq);
                  if already_loaded {
                    return;
                  }
                  let sid = sid_outline.clone();
                  jumping_to_seq.set(true);
                  spawn(async move {
                    if let Some(client) = state.client.peek().clone() {
                      let before_seq = transcript.peek().oldest_seq;
                      let req = SessionPageRequest {
                        address: SessionAddress::session(sid),
                        through_seq: Some(target_seq),
                        before_seq,
                        max_messages: Some(120),
                        turn_window: None,
                      };
                      match client.session_events(req).await {
                        Ok(page) => {
                          let total_after = {
                            let mut tr = transcript.write();
                            tr.prepend_page(page);
                            tr.entries.len()
                          };
                          // Ensure the newly prepended target entry stays within the visible render window.
                          let entries_after = transcript.peek().entries.clone();
                          if let Some(pos) =
                            entries_after.iter().position(|e| e.seq() >= target_seq)
                          {
                            let needed = total_after.saturating_sub(pos).saturating_add(16);
                            if needed > *visible_entry_window.peek() {
                              visible_entry_window.set(needed);
                            }
                          }
                        }
                        Err(err) => {
                          scroll_target_seq.set(None);
                          state.notify(
                            BannerKind::Error,
                            format!(
                              "{}{err}",
                              locale.pick("跳转加载历史回合失败：", "Failed to load historical turn: ")
                            ),
                          );
                        }
                      }
                    }
                    jumping_to_seq.set(false);
                  });
                },
              }
            }
          }
        }

        // Subagent tree & Agent Teams shared task board
        if let Some(sid_bar) = active_session_id.clone() {
          if !current_transcript.subagent_catalog.is_empty() {
            SubagentTreeBar {
              parent_session_id: sid_bar.clone(),
              entries: current_transcript.subagent_catalog.clone(),
              on_open: move |tgt: SubagentNavTarget| {
                subagent_viewer_target.set(Some(tgt));
              },
            }
          }
          if let Some(team) = current_transcript.agent_team.clone() {
            AgentTeamPanel { team }
          }
          if let Some(tl) = current_transcript.timeline.clone()
            && !tl.is_empty()
          {
            TimelineTaskTreeCard { timeline: tl }
          }
        }

        // Conversation Messages Area (with native auto-scroll tracking & floating Jump-to-Bottom button)
        div { class: "relative flex-1 min-h-0 overflow-hidden",
          div {
            class: "h-full overflow-y-auto px-3 py-4 sm:px-6",
            onmounted: move |evt: MountedEvent| {
              messages_viewport.set(Some(evt.data()));
            },
            onscroll: move |_| {
              if let Some(el) = messages_viewport.peek().clone() {
                spawn(async move {
                  if let (Ok(offset), Ok(rect), Ok(size)) = (
                    el.get_scroll_offset().await,
                    el.get_client_rect().await,
                    el.get_scroll_size().await,
                  ) {
                    let near = is_near_bottom(
                      offset.y,
                      rect.size.height,
                      size.height,
                      AUTO_SCROLL_BOTTOM_THRESHOLD_PX,
                    );
                    if *pinned_to_bottom.peek() != near {
                      pinned_to_bottom.set(near);
                    }
                  }
                });
              }
            },
          if active_session_id.is_none() {
            div { class: "mx-auto max-w-lg py-12",
              Empty {
                EmptyHeader {
                  EmptyTitle { "{locale.t(CopyKey::ChatEmptyTitle)}" }
                  EmptyDescription {
                    if locale == Locale::EnUs {
                      "Select an existing session on the left, or create a new session in a remote workspace to drive the Agent."
                    } else {
                      "从左侧选择一个已有会话，或在远端工作区中新建会话即可驱动 Agent。"
                    }
                  }
                }
                EmptyActions {
                  if let Some(first_ws) = snap.workspaces.first() {
                    {
                      let ws_id = first_ws.workspace_id.clone();
                      rsx! {
                        Button {
                          variant: ButtonVariant::Primary,
                          size: ButtonSize::Sm,
                          class: "whitespace-nowrap shrink-0",
                          onclick: move |_| create_session_in_workspace(Some(ws_id.clone())),
                          if locale == Locale::EnUs {
                            "New session in \"{first_ws.title}\""
                          } else {
                            "在「{first_ws.title}」新建会话"
                          }
                        }
                      }
                    }
                  }
                  Button {
                    variant: ButtonVariant::Outline,
                    size: ButtonSize::Sm,
                    class: "whitespace-nowrap shrink-0",
                    onclick: move |_| ws_picker_open.set(true),
                    if locale == Locale::EnUs { "+ Add Remote Workspace" } else { "+ 添加远端工作区" }
                  }
                }
              }
            }
          } else {
            div { class: "mx-auto flex w-full max-w-3xl flex-col gap-4",
              if let Some(err) = follow_error.read().clone() {
                Alert { variant: AlertVariant::Destructive, style: AlertStyle::Soft, class: "p-3",
                  AlertDescription { class: "text-xs", "{err}" }
                }
              }

              if current_transcript.has_more {
                div { class: "flex justify-center",
                  Button {
                    variant: ButtonVariant::Outline,
                    size: ButtonSize::Xs,
                    loading: loading_older(),
                    onclick: move |_| {
                      let Some(sid) = state.snapshot.peek().active_session_id.clone() else {
                        return;
                      };
                      let before_seq = transcript.peek().oldest_seq;
                      loading_older.set(true);
                      spawn(async move {
                        if let Some(client) = state.client.peek().clone() {
                          let req = SessionPageRequest {
                            address: SessionAddress::session(sid),
                            through_seq: None,
                            before_seq,
                            max_messages: Some(40),
                            turn_window: None,
                          };
                          if let Ok(page) = client.session_events(req).await {
                            transcript.write().prepend_page(page);
                          }
                        }
                        loading_older.set(false);
                      });
                    },
                    if locale == Locale::EnUs { "Load Earlier Messages" } else { "加载更早消息" }
                  }
                }
              }

              if current_transcript.entries.is_empty() && !is_running {
                div { class: "rounded-md border border-dashed border-border bg-card/50 p-8 text-center text-sm text-muted-foreground",
                  if locale == Locale::EnUs {
                    "Session ready. Enter a task below (supports remote file/terminal tools and /skill), press {send_mode.kbd_hint()} to send."
                  } else {
                    "会话已就绪。在下方输入指令（支持调用远端文件/终端工具与 /skill），按 {send_mode.kbd_hint()} 发送。"
                  }
                }
              } else {
                {
                  let sid_for_rows = active_session_id.clone().unwrap_or_default();
                  rsx! {
                    MessageGroup { class: "gap-4",
                      {
                        let total_entries = current_transcript.entries.len();
                        let win_start = compute_visible_window_start(total_entries, visible_entry_window());
                        let visible_entries = &current_transcript.entries[win_start..];
                        let resolved_scroll_seq = scroll_target_seq()
                          .and_then(|t| find_scroll_target_entry_seq(visible_entries, t));
                        let first_user_seq = current_transcript.entries.iter().find_map(|e| match e {
                          TranscriptEntry::User { seq, .. } => Some(*seq),
                          _ => None,
                        });
                        rsx! {
                          if win_start > 0 {
                            div { class: "flex flex-wrap items-center justify-center gap-2 rounded-md border border-dashed border-border bg-muted/25 px-3 py-2 text-xs text-muted-foreground",
                              span {
                                if locale == Locale::EnUs {
                                  "Folded {win_start} earlier messages for smooth rendering (showing latest {visible_entries.len()} / {total_entries})"
                                } else {
                                  "为保持流畅，已按需折叠更早的 {win_start} 条消息（当前渲染最近 {visible_entries.len()} / {total_entries} 条）"
                                }
                              }
                              Button {
                                variant: ButtonVariant::Outline,
                                size: ButtonSize::Xs,
                                class: "whitespace-nowrap shrink-0",
                                onclick: move |_| {
                                  let next = visible_entry_window.peek().saturating_add(DEFAULT_VISIBLE_ENTRIES);
                                  visible_entry_window.set(next);
                                },
                                if locale == Locale::EnUs {
                                  "Show {DEFAULT_VISIBLE_ENTRIES} Earlier"
                                } else {
                                  "展开更早 {DEFAULT_VISIBLE_ENTRIES} 条"
                                }
                              }
                              Button {
                                variant: ButtonVariant::Ghost,
                                size: ButtonSize::Xs,
                                class: "whitespace-nowrap shrink-0",
                                onclick: move |_| {
                                  visible_entry_window.set(total_entries.max(DEFAULT_VISIBLE_ENTRIES));
                                },
                                if locale == Locale::EnUs { "Show All" } else { "全部展开" }
                              }
                            }
                          }
                          for entry in visible_entries.iter() {
                            {
                              let feedback_item = match entry {
                                TranscriptEntry::Assistant {
                                  message_id: Some(mid),
                                  ..
                                } => current_transcript.feedback.get(mid).cloned(),
                                _ => None,
                              };
                              let can_rewind = match entry {
                                TranscriptEntry::User {
                                  seq,
                                  message_id: Some(_),
                                  ..
                                } => first_user_seq.is_some_and(|first| *seq > first),
                                _ => false,
                              };
                              let sid_fb_rate = sid_for_rows.clone();
                              let sid_open_sub = sid_for_rows.clone();
                              let sid_rewind = sid_for_rows.clone();
                              let entry_seq = entry.seq();
                              let is_highlighted = highlighted_seq()
                                .is_some_and(|t| entry_seq >= t && entry_seq <= t.saturating_add(2));
                              let is_scroll_target = resolved_scroll_seq == Some(entry_seq);
                              rsx! {
                                TranscriptEntryRow {
                                  key: "{entry_seq}",
                                  session_id: sid_for_rows.clone(),
                                  entry: entry.clone(),
                                  feedback: feedback_item,
                                  highlighted: is_highlighted,
                                  scroll_into_view: is_scroll_target,
                                  on_scrolled_into_view: move |_| {
                                    scroll_target_seq.set(None);
                                  },
                                  can_rewind,
                                  on_rewind: move |(mid, raw_text): (String, String)| {
                                    rewind_target.set(Some((sid_rewind.clone(), mid, raw_text)));
                                  },
                                  on_quote: move |(kind, lang, raw_content): (QuoteSourceKind, Option<String>, String)| {
                                    let trimmed = raw_content.trim().to_string();
                                    if trimmed.is_empty() {
                                      return;
                                    }
                                    let mut list = pending_quotes.write();
                                    if !list.iter().any(|q| q.kind == kind && q.content == trimmed) {
                                      if list.len() >= 6 {
                                        list.remove(0);
                                      }
                                      list.push(QuotedSnippet {
                                        id: format!("quote-{}", Uuid::new_v4()),
                                        kind,
                                        lang,
                                        content: trimmed,
                                      });
                                    }
                                  },
                                  on_open_file: move |path: String| {
                                    workbench.write().open_file(path);
                                  },
                                  on_open_diff: move |(seq, idx, display): (u64, usize, String)| {
                                    workbench.write().open_diff(seq, idx, display);
                                  },
                                  on_open_subagent: move |(cid, clabel): (String, String)| {
                                    let mode = transcript
                                      .peek()
                                      .subagent_catalog
                                      .iter()
                                      .find(|e| e.id == cid)
                                      .map(|e| e.mode.clone())
                                      .unwrap_or_else(|| "unknown".to_string());
                                    subagent_viewer_target.set(Some(SubagentNavTarget {
                                      parent_session_id: sid_open_sub.clone(),
                                      child_session_id: cid,
                                      mode,
                                      label: clabel,
                                    }));
                                  },
                                  on_rate_message: move |(msg_id, rating, existing): (String, String, Option<MessageFeedbackItem>)| {
                                    let sid = sid_fb_rate.clone();
                                    // Clicking the already-selected rating deletes feedback; otherwise put rating.
                                    if let Some(cur) = existing.as_ref()
                                      && cur.rating == rating
                                    {
                                      let if_version = cur.version.clone();
                                      spawn(async move {
                                        if let Some(client) = state.client.peek().clone() {
                                          match client
                                            .delete_message_feedback(MessageFeedbackDeleteRequest {
                                              session_id: sid,
                                              message_id: msg_id.clone(),
                                              if_version,
                                            })
                                            .await
                                          {
                                            Ok(res) if res.ok => {
                                              transcript.write().feedback.remove(&msg_id);
                                            }
                                            Ok(_) => state.notify(
                                              BannerKind::Error,
                                              locale.pick(
                                                "反馈版本冲突，请稍后重试",
                                                "Feedback version conflict; please retry",
                                              ),
                                            ),
                                            Err(err) => state.notify(
                                              BannerKind::Error,
                                              format!(
                                                "{}{err}",
                                                locale.pick("撤销反馈失败：", "Failed to remove feedback: ")
                                              ),
                                            ),
                                          }
                                        }
                                      });
                                    } else {
                                      let if_version = existing.as_ref().map(|c| c.version.clone());
                                      let existing_note = existing.as_ref().and_then(|c| c.note.clone());
                                      spawn(async move {
                                        if let Some(client) = state.client.peek().clone() {
                                          match client
                                            .put_message_feedback(MessageFeedbackPutRequest {
                                              session_id: sid,
                                              message_id: msg_id.clone(),
                                              rating,
                                              note: existing_note,
                                              category: None,
                                              if_version,
                                            })
                                        .await
                                      {
                                        Ok(res) if res.ok => {
                                          if let Some(item) = res.value {
                                            transcript.write().feedback.insert(msg_id, item);
                                          }
                                        }
                                        Ok(res) => {
                                          state.notify(
                                            BannerKind::Error,
                                            format!(
                                              "{}{:?}",
                                              locale.pick("提交反馈被拒绝：", "Feedback rejected: "),
                                              res.error
                                            ),
                                          );
                                        }
                                        Err(err) => {
                                          state.notify(
                                            BannerKind::Error,
                                            format!(
                                              "{}{err}",
                                              locale.pick("提交反馈失败：", "Failed to submit feedback: ")
                                            ),
                                          );
                                        }
                                      }
                                    }
                                  });
                                }
                              },
                              on_edit_feedback_note: move |(msg_id, rating, existing): (String, String, Option<MessageFeedbackItem>)| {
                                feedback_note_input.set(
                                  existing
                                    .as_ref()
                                    .and_then(|c| c.note.clone())
                                    .unwrap_or_default(),
                                );
                                feedback_note_target.set(Some((msg_id, rating, existing)));
                              },
                            }
                          }
                        }
                      }
                        }
                      }
                      StreamingDraftHost { streaming: streaming_draft }
                    }
                  }
                }
              }
              div {
                class: "h-px w-full shrink-0",
                "aria-hidden": "true",
                onmounted: move |evt: MountedEvent| {
                  bottom_sentinel.set(Some(evt.data()));
                },
              }
            }
          }
          }
          if active_session_id.is_some() && !pinned_to_bottom() {
            div { class: "pointer-events-none absolute inset-x-0 bottom-3 z-20 flex justify-center",
              Button {
                variant: ButtonVariant::Secondary,
                size: ButtonSize::Xs,
                class: "pointer-events-auto rounded-full border border-border bg-card/95 shadow-md backdrop-blur-xs",
                onclick: move |_| {
                  pinned_to_bottom.set(true);
                  scroll_target_seq.set(None);
                  if let Some(sentinel) = bottom_sentinel.peek().clone() {
                    spawn(async move {
                      let _ = sentinel
                        .scroll_to_with_options(ScrollToOptions {
                          behavior: ScrollBehavior::Smooth,
                          vertical: ScrollLogicalPosition::End,
                          horizontal: ScrollLogicalPosition::Nearest,
                        })
                        .await;
                    });
                  }
                },
                if is_running {
                  if locale == Locale::EnUs { "↓ Follow Latest Output" } else { "↓ 跟随最新输出" }
                } else if locale == Locale::EnUs {
                  "↓ Jump to Bottom"
                } else {
                  "↓ 回到底部"
                }
              }
            }
          }
        }

        // Composer Bar
        if let Some(sid_compose) = active_session_id.clone() {
          div { class: "shrink-0 border-t border-border bg-card px-3 py-3 sm:px-6",
            div { class: "mx-auto flex w-full max-w-3xl flex-col gap-2",
              // Archived Session Guard Banner (`workspace/unarchiveSession`)
              if is_active_archived {
                ArchivedSessionBanner { session_id: sid_compose.clone() }
              }

              // Plan Mode Status Banner (`plan` projection + `/plan off`)
              if current_transcript.plan_mode.active || current_transcript.plan_mode.pending {
                PlanModeBanner {
                  session_id: sid_compose.clone(),
                  plan: current_transcript.plan_mode,
                }
              }

              // Long-running Goal Panel (`goal` projection + `goals/{pause,resume,complete,clear,edit}`)
              if let Some(active_goal) = current_transcript.goal.clone() {
                GoalStatusBar {
                  session_id: sid_compose.clone(),
                  goal: active_goal,
                  on_request_edit: move |(g_ref, objective, max_rounds): (GoalRef, String, u64)| {
                    goal_edit_ref.set(Some(g_ref));
                    goal_objective_input.set(objective);
                    goal_max_rounds_input.set(max_rounds.to_string());
                    goal_dialog_open.set(true);
                  },
                }
              }

              // Pending Queued Prompts Dock (`inbox` projection + `session/updateQueue`; user-authored items only)
              {
                let visible_next_turn = current_transcript.visible_queued_next_turn();
                let visible_next_step = current_transcript.visible_queued_next_step();
                rsx! {
                  if !visible_next_turn.is_empty() || !visible_next_step.is_empty() {
                    QueueDockPanel {
                      session_id: sid_compose.clone(),
                      running: is_running,
                      next_turn: visible_next_turn,
                      next_step: visible_next_step,
                    }
                  }
                }
              }

              // Quick Skill chips discovered from `skills/list`
              if !session_skills.read().is_empty() {
                div { class: "flex items-center gap-1.5 overflow-x-auto pb-0.5",
                  span { class: "shrink-0 text-[11px] text-muted-foreground", "Skills:" }
                  for skill in session_skills.read().iter() {
                    {
                      let skill_name = skill.name.clone();
                      let sid_skill = sid_compose.clone();
                      rsx! {
                        button {
                          key: "{skill.name}",
                          r#type: "button",
                          title: "{skill.description}",
                          class: "shrink-0 rounded-full border border-border bg-muted/60 px-2.5 py-0.5 text-[11px] font-medium text-foreground hover:bg-accent transition-colors dsh-mono",
                          onclick: move |_| {
                            let existing = state.peek_draft_for_session(Some(&sid_skill));
                            let prefix = format!("/{skill_name} ");
                            if !existing.starts_with(&prefix) {
                              state.set_draft_for_session(
                                Some(&sid_skill),
                                format!("{prefix}{existing}"),
                              );
                            }
                          },
                          "/{skill.name}"
                        }
                      }
                    }
                  }
                }
              }

              // Staged quote-reply context capsules
              if !pending_quotes.read().is_empty() {
                QuotedSnippetsDock {
                  quotes: pending_quotes.read().clone(),
                  on_remove: move |qid: String| {
                    pending_quotes.write().retain(|q| q.id != qid);
                  },
                  on_clear: move |_| {
                    pending_quotes.write().clear();
                  },
                }
              }

              // Pending / uploading / failed attachments dock with thumbnails & retry
              if !attachment_queue.read().is_empty() {
                {
                  let sid_retry = sid_compose.clone();
                  let items_snapshot = attachment_queue.read().items.clone();
                  rsx! {
                    AttachmentDock {
                      items: items_snapshot,
                      on_remove: move |local_id: String| {
                        attachment_queue.write().remove(&local_id);
                      },
                      on_retry: move |local_id: String| {
                        if attachment_queue.write().prepare_retry(&local_id) {
                          upload_local_item(sid_retry.clone(), local_id);
                        }
                      },
                    }
                  }
                }
              }

              // Trigger-driven inline autocomplete popup (`/` commands + skills, `@` files + sessions)
              {
                let popup_dismissed = completion_dismissed_draft.read().as_deref() == Some(draft_now.as_str());
                let completion_items: Vec<CompletionOption> = if popup_dismissed {
                  Vec::new()
                } else {
                  build_completion_options(
                    active_trigger.as_ref(),
                    &session_commands.read(),
                    &session_skills.read(),
                    &at_file_candidates.read(),
                    &at_session_candidates.read(),
                    locale,
                  )
                };
                let selected_idx = if completion_items.is_empty() {
                  0
                } else {
                  completion_index().min(completion_items.len() - 1)
                };
                let show_popup = !popup_dismissed
                  && active_trigger.is_some()
                  && (!completion_items.is_empty() || at_loading());

                let items_for_key = completion_items.clone();
                let trigger_for_key = active_trigger.clone();
                let draft_for_key = draft_now.clone();
                let trigger_hint = match active_trigger.as_ref() {
                  Some(ComposerTrigger::Slash { .. }) => locale.pick(
                    "斜杠命令与 Skill（↑↓ 选择 · Enter/Tab 插入 · Esc 关闭）",
                    "Slash commands & Skills (↑↓ select · Enter/Tab insert · Esc close)",
                  ),
                  Some(ComposerTrigger::At { .. }) => locale.pick(
                    "工作区文件与历史会话引用（↑↓ 选择 · Enter/Tab 插入）",
                    "Workspace files & session mentions (↑↓ select · Enter/Tab insert)",
                  ),
                  None => "",
                };

                rsx! {
                  if show_popup {
                    div { class: "max-h-56 overflow-y-auto rounded-md border border-border bg-popover p-1 shadow-md space-y-0.5",
                      div { class: "flex items-center justify-between px-2 py-1 text-[11px] text-muted-foreground",
                        span { "{trigger_hint}" }
                        if at_loading() {
                          Spinner { size: SpinnerSize::Sm }
                        }
                      }
                      if completion_items.is_empty() {
                        div { class: "px-2 py-2 text-xs text-muted-foreground",
                          if locale == Locale::EnUs { "Searching matches..." } else { "正在检索匹配项..." }
                        }
                      } else {
                        for (idx, item) in completion_items.iter().enumerate() {
                          {
                            let is_selected = idx == selected_idx;
                            let trigger_click = active_trigger.clone();
                            let draft_click = draft_now.clone();
                            let sid_comp_click = sid_compose.clone();
                            let rep = item.replacement.clone();
                            let add_sp = item.append_space;
                            let row_cls = if is_selected {
                              "flex w-full items-center justify-between gap-2 rounded bg-accent px-2 py-1.5 text-left text-xs text-accent-foreground"
                            } else {
                              "flex w-full items-center justify-between gap-2 rounded px-2 py-1.5 text-left text-xs text-foreground hover:bg-accent/60"
                            };
                            rsx! {
                              button {
                                key: "{item.id}",
                                r#type: "button",
                                class: "{row_cls}",
                                onmouseenter: move |_| completion_index.set(idx),
                                onclick: move |_| {
                                  if let Some(trig) = trigger_click.as_ref() {
                                    let next = apply_completion(&draft_click, trig, &rep, add_sp);
                                    state.set_draft_for_session(Some(&sid_comp_click), next);
                                    completion_index.set(0);
                                  }
                                },
                                div { class: "flex min-w-0 items-center gap-2",
                                  Badge { variant: BadgeVariant::Secondary, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                                    "{item.badge}"
                                  }
                                  span { class: "truncate font-medium dsh-mono", "{item.title}" }
                                }
                                if !item.subtitle.is_empty() {
                                  span { class: "truncate max-w-[45%] text-[11px] text-muted-foreground", "{item.subtitle}" }
                                }
                              }
                            }
                          }
                        }
                      }
                    }
                  }

                  div {
                    onpaste: move |_evt: ClipboardEvent| {
                      // On macOS Desktop, probe system clipboard for image data on paste;
                      // plain-text pastes return `Ok(None)` and pass through untouched.
                      #[cfg(target_os = "macos")]
                      {
                        let Some(sid) = state.snapshot.peek().active_session_id.clone() else {
                          return;
                        };
                        spawn(async move {
                          if let Ok(Some(img)) = clipboard::read_clipboard_image().await {
                            stage_and_upload(sid, img.name, Some(img.mime.to_string()), img.bytes);
                          }
                        });
                      }
                    },
                    {
                      let sid_change = sid_compose.clone();
                      let sid_key = sid_compose.clone();
                      let sid_esc = sid_compose.clone();
                      let completion_open = !items_for_key.is_empty() && !popup_dismissed;
                      rsx! {
                        Textarea {
                          size: TextareaSize::Sm,
                          class: "min-h-16 sm:min-h-20 resize-y",
                          placeholder: locale.pick(
                            "向远端 Agent 下达任务（支持拖入文件、粘贴截图，/ 调出命令与 Skill，@ 引用文件或会话）...",
                            "Send a task to the remote Agent (drop files, paste screenshots, / for commands & skills, @ to mention files or sessions)...",
                          ),
                          value: draft_now.clone(),
                          on_value_change: move |v: String| {
                            if completion_dismissed_draft.read().as_deref() != Some(v.as_str()) {
                              completion_dismissed_draft.set(None);
                            }
                            completion_index.set(0);
                            state.set_draft_for_session(Some(&sid_change), v);
                          },
                          onkeydown: move |evt: KeyboardEvent| {
                            let composing = evt.is_composing();
                            if should_submit_composer(
                              send_mode,
                              &evt.key(),
                              evt.modifiers(),
                              composing,
                              completion_open,
                            ) {
                              evt.prevent_default();
                              send_prompt();
                              return;
                            }
                            if should_abort_turn_on_escape(
                              &evt.key(),
                              composing,
                              completion_open,
                              is_running,
                            ) {
                              evt.prevent_default();
                              let sid_abort = sid_esc.clone();
                              spawn(async move {
                                if let Some(client) = state.client.peek().clone()
                                  && let Err(err) = client.cancel_session(sid_abort).await
                                {
                                  state.notify(
                                    BannerKind::Error,
                                    format!(
                                      "{}{err}",
                                      locale.pick("取消轮次失败：", "Failed to cancel turn: ")
                                    ),
                                  );
                                }
                              });
                              return;
                            }
                            if completion_open && !composing {
                              match evt.key() {
                                Key::ArrowDown => {
                                  evt.prevent_default();
                                  let next = (selected_idx + 1) % items_for_key.len();
                                  completion_index.set(next);
                                }
                                Key::ArrowUp => {
                                  evt.prevent_default();
                                  let next = if selected_idx == 0 {
                                    items_for_key.len() - 1
                                  } else {
                                    selected_idx - 1
                                  };
                                  completion_index.set(next);
                                }
                                Key::Escape => {
                                  evt.prevent_default();
                                  completion_dismissed_draft.set(Some(draft_for_key.clone()));
                                }
                                Key::Tab => {
                                  evt.prevent_default();
                                  if let (Some(trig), Some(chosen)) =
                                    (trigger_for_key.as_ref(), items_for_key.get(selected_idx))
                                  {
                                    let next = apply_completion(
                                      &draft_for_key,
                                      trig,
                                      &chosen.replacement,
                                      chosen.append_space,
                                    );
                                    state.set_draft_for_session(Some(&sid_key), next);
                                    completion_index.set(0);
                                  }
                                }
                                Key::Enter if !evt.modifiers().shift() => {
                                  evt.prevent_default();
                                  if let (Some(trig), Some(chosen)) =
                                    (trigger_for_key.as_ref(), items_for_key.get(selected_idx))
                                  {
                                    let next = apply_completion(
                                      &draft_for_key,
                                      trig,
                                      &chosen.replacement,
                                      chosen.append_space,
                                    );
                                    state.set_draft_for_session(Some(&sid_key), next);
                                    completion_index.set(0);
                                  }
                                }
                                _ => {}
                              }
                            }
                          },
                        }
                      }
                    }
                  }
                }
              }

              div { class: "flex flex-wrap items-center justify-between gap-2",
                div { class: "flex flex-wrap items-center gap-2",
                  // Multi-file binary / image upload input (`POST /api/session/uploadFileBinary`)
                  label {
                    class: "inline-flex min-h-[38px] sm:min-h-0 sm:h-7 cursor-pointer items-center gap-1 whitespace-nowrap shrink-0 rounded-md border border-input bg-background px-2.5 text-xs font-medium text-foreground hover:bg-accent transition-colors",
                    if attachment_queue.read().has_in_flight() {
                      if locale == Locale::EnUs { "Uploading..." } else { "上传中..." }
                    } else {
                      "{locale.t(CopyKey::ChatUploadFile)}"
                    }
                    input {
                      r#type: "file",
                      multiple: true,
                      class: "hidden",
                      onchange: move |evt: FormEvent| {
                        let sid = sid_compose.clone();
                        let files = evt.files();
                        if files.is_empty() {
                          return;
                        }
                        spawn(async move {
                          for file in files {
                            let name = file.name();
                            let mime_hint = file.content_type();
                            match file.read_bytes().await {
                              Ok(bytes) => {
                                stage_and_upload(sid.clone(), name, mime_hint, bytes.to_vec())
                              }
                              Err(err) => {
                                let msg = if locale == Locale::EnUs {
                                  format!("Failed to read local file {name}: {err}")
                                } else {
                                  format!("读取本地文件 {name} 失败：{err}")
                                };
                                state.notify(BannerKind::Error, msg);
                              }
                            }
                          }
                        });
                      },
                    }
                  }
                  {
                    let sid_paste = sid_compose.clone();
                    rsx! {
                      Button {
                        variant: ButtonVariant::Outline,
                        size: ButtonSize::Xs,
                        class: "whitespace-nowrap shrink-0",
                        loading: pasting_image(),
                        onclick: move |_| {
                          let sid = sid_paste.clone();
                          pasting_image.set(true);
                          spawn(async move {
                            match clipboard::read_clipboard_image().await {
                              Ok(Some(img)) => {
                                stage_and_upload(sid, img.name, Some(img.mime.to_string()), img.bytes);
                              }
                              Ok(None) => {
                                state.notify(
                                  BannerKind::Info,
                                  locale.pick(
                                    "当前剪贴板中未检测到图片，可直接按 Ctrl/⌘+V 粘贴截图",
                                    "No image found in clipboard; press Ctrl/⌘+V directly to paste screenshots",
                                  ),
                                );
                              }
                              Err(err) => {
                                state.notify(BannerKind::Error, err);
                              }
                            }
                            pasting_image.set(false);
                          });
                        },
                        "{locale.t(CopyKey::ChatPasteImage)}"
                      }
                    }
                  }

                  if is_running {
                    Button {
                      variant: if prompt_mode() == PromptMode::Steer { ButtonVariant::Soft } else { ButtonVariant::Outline },
                      size: ButtonSize::Xs,
                      class: "whitespace-nowrap shrink-0",
                      onclick: move |_| {
                        let next = match prompt_mode() {
                          PromptMode::Queue => PromptMode::Steer,
                          PromptMode::Steer => PromptMode::Queue,
                        };
                        prompt_mode.set(next);
                      },
                      if prompt_mode() == PromptMode::Steer {
                        if locale == Locale::EnUs { "Mode: Steer" } else { "模式：插队 (steer)" }
                      } else if locale == Locale::EnUs {
                        "Mode: Queue"
                      } else {
                        "模式：排队 (queue)"
                      }
                    }
                  }
                  if !current_transcript.plan_mode.active {
                    {
                      let sid_plan = sid_compose.clone();
                      rsx! {
                        Button {
                          variant: ButtonVariant::Ghost,
                          size: ButtonSize::Xs,
                          class: "whitespace-nowrap shrink-0",
                          onclick: move |_| {
                            let sid = sid_plan.clone();
                            spawn(async move {
                              if let Some(client) = state.client.peek().clone() {
                                match client.execute_command(sid, "/plan", Vec::new()).await {
                                  Ok(Some(exec)) => match exec.result {
                                    CommandResult::Success { text, .. } => {
                                      state.notify(
                                        BannerKind::Info,
                                        text.unwrap_or_else(|| {
                                          locale.pick("已开启 Plan Mode", "Enabled Plan Mode").to_string()
                                        }),
                                      );
                                    }
                                    CommandResult::Error { text } => {
                                      state.notify(BannerKind::Error, text);
                                    }
                                  },
                                  Ok(None) => state.notify(
                                    BannerKind::Info,
                                    locale.pick(
                                      "当前服务端未启用 /plan 命令",
                                      "The /plan command is not enabled on this server",
                                    ),
                                  ),
                                  Err(err) => state.notify(
                                    BannerKind::Error,
                                    format!(
                                      "{}{err}",
                                      locale.pick("开启规划模式失败：", "Failed to enable Plan Mode: ")
                                    ),
                                  ),
                                }
                              }
                            });
                          },
                          if locale == Locale::EnUs { "Plan Mode" } else { "规划模式" }
                        }
                      }
                    }
                  }
                  if current_transcript.goal.is_none()
                    || current_transcript
                      .goal
                      .as_ref()
                      .is_some_and(|g| g.goal.phase == "complete")
                  {
                    Button {
                      variant: ButtonVariant::Ghost,
                      size: ButtonSize::Xs,
                      class: "whitespace-nowrap shrink-0",
                      onclick: move |_| {
                        goal_edit_ref.set(None);
                        goal_objective_input.set(String::new());
                        goal_max_rounds_input.set(String::new());
                        goal_dialog_open.set(true);
                      },
                      if locale == Locale::EnUs { "Set Goal" } else { "设定目标" }
                    }
                  }
                  button {
                    r#type: "button",
                    title: match send_mode {
                      ComposerSendMode::CmdEnter => locale.pick(
                        "当前：Ctrl/⌘+Enter 发送，Enter 换行（点击切换为 Enter 发送）",
                        "Current: Ctrl/⌘+Enter to send, Enter for newline (click to switch to Enter to send)",
                      ),
                      ComposerSendMode::Enter => locale.pick(
                        "当前：Enter 发送，Shift+Enter 换行（点击切换为 Ctrl/⌘+Enter 发送）",
                        "Current: Enter to send, Shift+Enter for newline (click to switch to Ctrl/⌘+Enter to send)",
                      ),
                    },
                    class: "hidden items-center gap-1 whitespace-nowrap rounded px-1.5 py-0.5 text-[11px] text-muted-foreground hover:bg-accent hover:text-foreground transition-colors sm:inline-flex",
                    onclick: move |_| {
                      state.set_composer_send_mode(send_mode.toggle());
                    },
                    Kbd { size: KbdSize::Sm, "{send_mode.kbd_hint()}" }
                    span { "{locale.t(CopyKey::ChatSend)}" }
                  }
                  if is_running {
                    span { class: "hidden items-center gap-1 whitespace-nowrap text-[11px] text-muted-foreground md:inline-flex",
                      Kbd { size: KbdSize::Sm, "Esc" }
                      if locale == Locale::EnUs { "Abort" } else { "中止" }
                    }
                  }
                }

                div { class: "flex items-center gap-2",
                  if is_running {
                    {
                      let sid_cancel = active_session_id.clone().unwrap_or_default();
                      rsx! {
                        Button {
                          variant: ButtonVariant::Destructive,
                          size: ButtonSize::Sm,
                          class: "min-h-[44px] sm:min-h-0 whitespace-nowrap shrink-0",
                          onclick: move |_| {
                            let sid = sid_cancel.clone();
                            spawn(async move {
                              if let Some(client) = state.client.peek().clone()
                                && let Err(err) = client.cancel_session(sid).await
                              {
                                state.notify(
                                  BannerKind::Error,
                                  format!(
                                    "{}{err}",
                                    locale.pick("取消轮次失败：", "Failed to cancel turn: ")
                                  ),
                                );
                              }
                            });
                          },
                          "{locale.t(CopyKey::ChatStop)}"
                        }
                      }
                    }
                  }
                  Button {
                    variant: ButtonVariant::Primary,
                    size: ButtonSize::Sm,
                    class: "min-h-[44px] px-4 sm:min-h-0 sm:px-3 whitespace-nowrap shrink-0",
                    loading: sending(),
                    disabled: is_active_archived
                      || attachment_queue.read().has_in_flight()
                      || (draft_now.trim().is_empty()
                        && attachment_queue.read().ready_count() == 0
                        && pending_quotes.read().is_empty()),
                    onclick: move |_| send_prompt(),
                    "{locale.t(CopyKey::ChatSend)}"
                  }
                }
              }
            }
          }
        }
        }
      }

      // Docked Desktop Right Multi-Tab Workbench (`xl:flex`, drag-resizable & persisted)
      if workbench.read().open
        && let Some(sid_wb) = active_session_id.clone()
      {
        ResizableHandle {
          orientation: LayoutOrientation::Horizontal,
          value: 100.0 - wb_size,
          min: 100.0 - wb_max_pct,
          max: 100.0 - 22.0,
          step: 2.0,
          class: "hidden xl:flex shrink-0",
          title: locale.pick("拖拽调整右侧工作台宽度", "Drag to resize right workbench"),
          on_resize: move |delta: f64| {
            let next = (workbench_pct() - delta).clamp(22.0, wb_max_pct);
            workbench_pct.set(next);
          },
          on_resize_commit: move |committed_left: f64| {
            let next = (100.0 - committed_left).round().clamp(22.0, 64.0);
            workbench_pct.set(next);
            state.save_pane_splits(None, Some(next as u8));
          },
        }
        ResizablePanel {
          size: wb_size,
          min_size: 22.0,
          max_size: wb_max_pct,
          class: "hidden shrink-0 border-l border-border xl:flex flex-col overflow-hidden",
          RightWorkbenchPanel {
            session_id: sid_wb,
            workbench,
            raw_events: current_transcript.raw_events.clone(),
            show_width_toggle: false,
            allow_split: true,
          }
        }
      }
      }

      // Mobile Session List Sheet (< lg)
      Sheet {
        open: Some(mobile_sessions_open()),
        on_open_change: move |open| mobile_sessions_open.set(open),
        SheetOverlay {}
        SheetContent { side: SheetSide::Left, size: SheetSize::Sm, class: "flex flex-col p-0",
          SheetClose { "✕" }
          div { class: "flex h-full flex-col pt-2 overflow-hidden",
            SessionRailContent {
              show_archived,
              session_search,
              search_hits,
              on_open_ws_picker: move |_| {
                mobile_sessions_open.set(false);
                ws_picker_open.set(true);
              },
              on_create_session: create_session_in_workspace,
              on_select_session: move |sid: String| {
                let mut s = state.snapshot;
                s.write().select_session(sid);
                mobile_sessions_open.set(false);
              },
              on_refresh: move |_| refresh_sessions(),
              on_rename_workspace: move |(ws_id, current_title): (String, String)| {
                mobile_sessions_open.set(false);
                ws_rename_input.set(current_title.clone());
                ws_rename_target.set(Some((ws_id, current_title)));
              },
              on_delete_workspace: move |(ws_id, title, path): (String, String, String)| {
                mobile_sessions_open.set(false);
                ws_delete_target.set(Some((ws_id, title, path)));
              },
            }
          }
        }
      }

      // Responsive Right Workbench Sheet for screens below `xl`
      if let Some(sid_wb_sheet) = active_session_id.clone() {
        Sheet {
          open: Some(workbench.read().open),
          on_open_change: move |open: bool| {
            workbench.write().open = open;
          },
          SheetOverlay { class: "xl:hidden" }
          SheetContent { side: SheetSide::Right, size: SheetSize::Lg, class: "flex flex-col p-0 xl:hidden",
            RightWorkbenchPanel {
              session_id: sid_wb_sheet,
              workbench,
              raw_events: current_transcript.raw_events.clone(),
              show_width_toggle: false,
              allow_split: false,
            }
          }
        }
      }

      // Create / Edit Session Goal Dialog (`goals/create`, `goals/edit`)
      Dialog {
        open: Some(goal_dialog_open()),
        on_open_change: move |open: bool| goal_dialog_open.set(open),
        DialogOverlay {}
        DialogContent { class: "max-w-lg",
          DialogClose { "✕" }
          DialogTitle {
            if goal_edit_ref.read().is_some() {
              if locale == Locale::EnUs { "Edit Session Goal" } else { "编辑会话目标 (Goal)" }
            } else if locale == Locale::EnUs {
              "Set Long-Running Goal"
            } else {
              "设定长任务目标 (Goal)"
            }
          }
          DialogDescription {
            if locale == Locale::EnUs {
              "Set an ongoing objective and maximum auto-round limit for this session (supports cross-turn continuation and pause/resume)."
            } else {
              "为当前会话设定可持续推进的完成目标与最大自动轮次上限（服务端支持跨轮自动续行与暂停/恢复）。"
            }
          }
          div { class: "space-y-3 py-2",
            div { class: "space-y-1.5",
              Label { r#for: "goal-objective-input",
                if locale == Locale::EnUs { "Goal objective" } else { "目标描述" }
              }
              Textarea {
                id: "goal-objective-input",
                size: TextareaSize::Sm,
                class: "min-h-24",
                placeholder: locale.pick(
                  "例如：完成全量单元测试修复并通过 clippy 检查...",
                  "e.g., Fix all unit tests and pass clippy checks...",
                ),
                value: goal_objective_input(),
                on_value_change: move |v: String| goal_objective_input.set(v),
              }
            }
            div { class: "space-y-1.5",
              Label { r#for: "goal-rounds-input",
                if locale == Locale::EnUs {
                  "Max auto rounds (optional, uses server default if empty)"
                } else {
                  "最大自动轮次（可选，留空使用服务端默认值）"
                }
              }
              Input {
                id: "goal-rounds-input",
                size: InputSize::Sm,
                placeholder: locale.pick("例如：32", "e.g., 32"),
                value: goal_max_rounds_input(),
                on_value_change: move |v: String| goal_max_rounds_input.set(v),
              }
            }
          }
          div { class: "flex justify-end gap-2 pt-2",
            Button {
              variant: ButtonVariant::Outline,
              size: ButtonSize::Sm,
              class: "whitespace-nowrap shrink-0",
              onclick: move |_| goal_dialog_open.set(false),
              "{locale.t(CopyKey::CommonCancel)}"
            }
            Button {
              variant: ButtonVariant::Primary,
              size: ButtonSize::Sm,
              class: "whitespace-nowrap shrink-0",
              loading: goal_submitting(),
              disabled: goal_objective_input.read().trim().is_empty(),
              onclick: move |_| {
                let objective = goal_objective_input.read().trim().to_string();
                if objective.is_empty() {
                  return;
                }
                let raw_rounds = goal_max_rounds_input.read().trim().to_string();
                let max_goal_rounds = if raw_rounds.is_empty() {
                  None
                } else {
                  match raw_rounds.parse::<u64>() {
                    Ok(n) if n >= 1 => Some(n),
                    _ => {
                      state.notify(
                        BannerKind::Error,
                        locale.pick(
                          "最大轮次必须为大于等于 1 的整数",
                          "Max rounds must be an integer >= 1",
                        ),
                      );
                      return;
                    }
                  }
                };
                let Some(sid) = state.snapshot.peek().active_session_id.clone() else {
                  return;
                };
                let editing = goal_edit_ref.read().clone();
                goal_submitting.set(true);
                spawn(async move {
                  if let Some(client) = state.client.peek().clone() {
                    let result = match editing {
                      Some(g_ref) => client
                        .edit_goal(
                          sid,
                          g_ref,
                          EditGoalRequest {
                            objective: Some(objective),
                            max_goal_rounds,
                          },
                        )
                        .await
                        .map(|view| {
                          transcript.write().goal = Some(view.into_projection());
                          locale.pick("已更新会话目标", "Updated session goal")
                        }),
                      None => client
                        .create_goal(
                          sid.clone(),
                          CreateGoalRequest {
                            objective,
                            max_goal_rounds,
                          },
                        )
                        .await
                        .map(|_| locale.pick("已设定并启动会话目标", "Created and started session goal")),
                    };
                    match result {
                      Ok(msg) => {
                        goal_dialog_open.set(false);
                        state.notify(BannerKind::Success, msg);
                      }
                      Err(err) => {
                        state.notify(
                          BannerKind::Error,
                          format!("{}{err}", locale.pick("目标操作失败：", "Goal operation failed: ")),
                        );
                      }
                    }
                  }
                  goal_submitting.set(false);
                });
              },
              if goal_edit_ref.read().is_some() {
                if locale == Locale::EnUs { "Save Changes" } else { "保存修改" }
              } else if locale == Locale::EnUs {
                "Create Goal"
              } else {
                "创建目标"
              }
            }
          }
        }
      }

      // Message Feedback Note Dialog (`messageFeedback/put`)
      {
        let fb_target = feedback_note_target.read().clone();
        rsx! {
          Dialog {
            open: Some(fb_target.is_some()),
            on_open_change: move |open: bool| {
              if !open {
                feedback_note_target.set(None);
              }
            },
            DialogOverlay {}
            DialogContent { class: "max-w-md",
              DialogClose { "✕" }
              DialogTitle {
                if locale == Locale::EnUs { "Add Feedback Note" } else { "补充消息反馈备注" }
              }
              DialogDescription {
                if locale == Locale::EnUs {
                  "Record detailed feedback for this assistant response, persisted alongside session events."
                } else {
                  "记录对本条助手回答的具体评价，随会话事件一并持久化。"
                }
              }
              div { class: "py-2 space-y-2",
                Label { r#for: "feedback-note-input",
                  if locale == Locale::EnUs { "Note (optional)" } else { "备注说明（可选）" }
                }
                Textarea {
                  id: "feedback-note-input",
                  size: TextareaSize::Sm,
                  class: "min-h-24",
                  placeholder: locale.pick(
                    "例如：结论准确 / 遗漏了某边界条件...",
                    "e.g., Accurate conclusion / missed an edge case...",
                  ),
                  value: feedback_note_input(),
                  on_value_change: move |v: String| feedback_note_input.set(v),
                }
              }
              if let Some((msg_id, rating, existing)) = fb_target {
                div { class: "flex justify-end gap-2 pt-2",
                  Button {
                    variant: ButtonVariant::Outline,
                    size: ButtonSize::Sm,
                    class: "whitespace-nowrap shrink-0",
                    onclick: move |_| feedback_note_target.set(None),
                    "{locale.t(CopyKey::CommonCancel)}"
                  }
                  Button {
                    variant: ButtonVariant::Primary,
                    size: ButtonSize::Sm,
                    class: "whitespace-nowrap shrink-0",
                    loading: feedback_submitting(),
                    onclick: move |_| {
                      let Some(sid) = state.snapshot.peek().active_session_id.clone() else {
                        return;
                      };
                      let note_clean = feedback_note_input.read().trim().to_string();
                      let note = (!note_clean.is_empty()).then_some(note_clean);
                      let if_version = existing.as_ref().map(|c| c.version.clone());
                      let mid = msg_id.clone();
                      let r = rating.clone();
                      feedback_submitting.set(true);
                      spawn(async move {
                        if let Some(client) = state.client.peek().clone() {
                          match client
                            .put_message_feedback(MessageFeedbackPutRequest {
                              session_id: sid,
                              message_id: mid.clone(),
                              rating: r,
                              note,
                              category: None,
                              if_version,
                            })
                            .await
                          {
                            Ok(res) if res.ok => {
                              if let Some(item) = res.value {
                                transcript.write().feedback.insert(mid, item);
                              }
                              feedback_note_target.set(None);
                              state.notify(
                                BannerKind::Success,
                                locale.pick("已保存消息反馈备注", "Saved feedback note"),
                              );
                            }
                            Ok(res) => {
                              state.notify(
                                BannerKind::Error,
                                format!(
                                  "{}{:?}",
                                  locale.pick("保存反馈被拒绝：", "Failed to save feedback (rejected): "),
                                  res.error
                                ),
                              );
                            }
                            Err(err) => {
                              state.notify(
                                BannerKind::Error,
                                format!("{}{err}", locale.pick("保存反馈失败：", "Failed to save feedback: ")),
                              );
                            }
                          }
                        }
                        feedback_submitting.set(false);
                      });
                    },
                    if locale == Locale::EnUs { "Submit Feedback" } else { "提交反馈" }
                  }
                }
              }
            }
          }
        }
      }

      // Remote Directory Picker Dialog (`directoryPicker/list` + `workspace/create`)
      WorkspacePickerDialog {
        open: ws_picker_open,
      }

      // SSH Remote Execution Host Picker Dialog (`execHostOption/*`)
      if let Some(sid_eh) = active_session_id.clone() {
        ExecHostPickerDialog {
          open: exec_host_dialog_open,
          session_id: sid_eh,
          state_data: exec_host_state.read().clone(),
          on_updated: move |next: ExecHostOptionState| {
            exec_host_state.set(Some(next));
          },
        }
      }

      // Interactive Subagent Viewer Dialog (`session/follow` + `subagents/{prompt,interruptByUser,selectModelByUser}`)
      SubagentViewerDialog {
        target: subagent_viewer_target,
      }

      // Rewind Confirmation Dialog (`rewind/rewind`)
      {
        let pending_rewind = rewind_target.read().clone();
        rsx! {
          Dialog {
            open: Some(pending_rewind.is_some()),
            on_open_change: move |open: bool| {
              if !open && !rewinding() {
                rewind_target.set(None);
              }
            },
            DialogOverlay {}
            DialogContent { class: "max-w-md space-y-3",
              DialogClose { "✕" }
              DialogTitle {
                if locale == Locale::EnUs { "Confirm Rewind Here" } else { "确认从此消息回退 (Rewind)" }
              }
              DialogDescription {
                if locale == Locale::EnUs {
                  "The server will fork a new session before this message preserving prior history. The original session (from this message onward) will be stopped and archived, and the retracted prompt will be restored to the composer."
                } else {
                  "服务端将在本条消息之前分叉创建新会话并继承之前的完整对话，原会话（含本条及之后内容）将被停止并归档，撤回的消息文本会自动回填到输入框。"
                }
              }
              if let Some((source_sid, msg_id, retracted_text)) = pending_rewind {
                if !retracted_text.trim().is_empty() {
                  div { class: "max-h-28 overflow-y-auto rounded-md border border-border bg-muted/40 p-2.5 text-xs text-foreground dsh-pre",
                    "{retracted_text}"
                  }
                }
                div { class: "flex justify-end gap-2 pt-2",
                  Button {
                    variant: ButtonVariant::Outline,
                    size: ButtonSize::Sm,
                    class: "whitespace-nowrap shrink-0",
                    disabled: rewinding(),
                    onclick: move |_| rewind_target.set(None),
                    "{locale.t(CopyKey::CommonCancel)}"
                  }
                  Button {
                    variant: ButtonVariant::Primary,
                    size: ButtonSize::Sm,
                    class: "whitespace-nowrap shrink-0",
                    loading: rewinding(),
                    onclick: move |_| {
                      let sid_req = source_sid.clone();
                      let mid_req = msg_id.clone();
                      let draft_back = retracted_text.clone();
                      rewinding.set(true);
                      spawn(async move {
                        if let Some(client) = state.client.peek().clone() {
                          match client
                            .rewind_session(RewindRequest {
                              session_id: sid_req,
                              retracted_user_message_id: mid_req,
                            })
                            .await
                          {
                            Ok(res) => {
                              rewind_target.set(None);
                              state.set_draft_for_session(Some(&res.new_session_id), draft_back);
                              let mut snap_sig = state.snapshot;
                              snap_sig.write().active_session_id = Some(res.new_session_id.clone());
                              let msg = if res.source_archived {
                                locale.pick(
                                  "已回退至新会话，原会话已归档，撤回内容已回填输入框",
                                  "Rewound to a new session, archived the original, and restored the prompt to the composer",
                                )
                              } else {
                                locale.pick(
                                  "已回退至新会话并回填输入框（注意：原会话归档未完成，请按需手动归档）",
                                  "Rewound to a new session and restored the prompt (note: archiving the original session did not finish; archive manually if needed)",
                                )
                              };
                              state.notify(
                                if res.source_archived {
                                  BannerKind::Success
                                } else {
                                  BannerKind::Info
                                },
                                msg,
                              );
                            }
                            Err(err) => {
                              state.notify(
                                BannerKind::Error,
                                format!("{}{err}", locale.pick("回退会话失败：", "Failed to rewind session: ")),
                              );
                            }
                          }
                        }
                        rewinding.set(false);
                      });
                    },
                    if locale == Locale::EnUs { "Confirm Rewind" } else { "确认回退" }
                  }
                }
              }
            }
          }
        }
      }

      // Agent Teams Disable Confirmation Dialog
      {
        let pending_disable_sid = team_disable_confirm.read().clone();
        rsx! {
          Dialog {
            open: Some(pending_disable_sid.is_some()),
            on_open_change: move |open: bool| {
              if !open {
                team_disable_confirm.set(None);
              }
            },
            DialogOverlay {}
            DialogContent { class: "max-w-md",
              DialogClose { "✕" }
              DialogTitle {
                if locale == Locale::EnUs { "Confirm Disabling Agent Team" } else { "确认关闭智能体团队协作" }
              }
              DialogDescription {
                if locale == Locale::EnUs {
                  "Existing shared tasks and subagent records will be preserved, but team collaboration tools will be disabled in subsequent turns."
                } else {
                  "关闭后将保留已有的共享任务和子代理记录，但后续轮次将不再启用团队协作工具。"
                }
              }
              if let Some(sid) = pending_disable_sid {
                div { class: "flex justify-end gap-2 pt-3",
                  Button {
                    variant: ButtonVariant::Outline,
                    size: ButtonSize::Sm,
                    class: "whitespace-nowrap shrink-0",
                    onclick: move |_| team_disable_confirm.set(None),
                    "{locale.t(CopyKey::CommonCancel)}"
                  }
                  Button {
                    variant: ButtonVariant::Destructive,
                    size: ButtonSize::Sm,
                    class: "whitespace-nowrap shrink-0",
                    loading: team_busy(),
                    onclick: move |_| {
                      let sid_ok = sid.clone();
                      team_disable_confirm.set(None);
                      team_busy.set(true);
                      spawn(async move {
                        if let Some(client) = state.client.peek().clone() {
                          match client.set_agent_team_enabled(sid_ok, false).await {
                            Ok(()) => {
                              if let Some(team) = transcript.write().agent_team.as_mut() {
                                team.enabled = false;
                              }
                              state.notify(
                                BannerKind::Info,
                                locale.pick("已关闭智能体团队协作模式", "Disabled Agent Team mode"),
                              );
                            }
                            Err(err) => {
                              state.notify(
                                BannerKind::Error,
                                format!(
                                  "{}{err}",
                                  locale.pick("关闭团队协作失败：", "Failed to disable Agent Team: ")
                                ),
                              );
                            }
                          }
                        }
                        team_busy.set(false);
                      });
                    },
                    if locale == Locale::EnUs { "Confirm Disable" } else { "确认关闭" }
                  }
                }
              }
            }
          }
        }
      }

      // Rename Session Dialog
      Dialog {
        open: Some(rename_dialog_open()),
        on_open_change: move |open| rename_dialog_open.set(open),
        DialogOverlay {}
        DialogContent { class: "max-w-md",
          DialogClose { "✕" }
          DialogTitle {
            if locale == Locale::EnUs { "Rename Session" } else { "重命名会话" }
          }
          DialogDescription {
            if locale == Locale::EnUs {
              "Set a clear title for the current session."
            } else {
              "为当前会话设置便于识别的标题。"
            }
          }
          div { class: "py-2 space-y-2",
            Label { r#for: "rename-session-input",
              if locale == Locale::EnUs { "Session title" } else { "会话标题" }
            }
            Input {
              id: "rename-session-input",
              size: InputSize::Sm,
              value: rename_input(),
              on_value_change: move |v: String| rename_input.set(v),
            }
          }
          div { class: "flex justify-end gap-2 pt-2",
            Button {
              variant: ButtonVariant::Outline,
              size: ButtonSize::Sm,
              class: "whitespace-nowrap shrink-0",
              onclick: move |_| rename_dialog_open.set(false),
              "{locale.t(CopyKey::CommonCancel)}"
            }
            Button {
              variant: ButtonVariant::Primary,
              size: ButtonSize::Sm,
              class: "whitespace-nowrap shrink-0",
              onclick: move |_| {
                let title = rename_input.read().trim().to_string();
                let Some(sid) = state.snapshot.peek().active_session_id.clone() else {
                  return;
                };
                if title.is_empty() {
                  return;
                }
                rename_dialog_open.set(false);
                spawn(async move {
                  if let Some(client) = state.client.peek().clone() {
                    match client.rename_session(sid, title.clone()).await {
                      Ok(_) => {
                        transcript.write().title = Some(title);
                        if let Ok(list) = client.list_sessions(SessionListRequest::default()).await {
                          let mut s = state.snapshot;
                          s.write().sessions = list.items;
                        }
                      }
                      Err(err) => state.notify(
                        BannerKind::Error,
                        format!("{}{err}", locale.pick("重命名失败：", "Failed to rename session: ")),
                      ),
                    }
                  }
                });
              },
              "{locale.t(CopyKey::CommonSave)}"
            }
          }
        }
      }

      // High-Risk Permission Preset Confirmation Dialog (`danger-full-access` / `auto`)
      {
        let pending_perm = perm_confirm_target.read().clone();
        rsx! {
          Dialog {
            open: Some(pending_perm.is_some()),
            on_open_change: move |open: bool| {
              if !open {
                perm_confirm_target.set(None);
              }
            },
            DialogOverlay {}
            DialogContent { class: "max-w-md",
              DialogClose { "✕" }
              DialogTitle {
                if locale == Locale::EnUs { "Confirm High-Privilege Mode" } else { "确认切换高权限模式" }
              }
              if let Some((sid, preset)) = pending_perm {
                {
                  let label = permission_preset_label(&preset, locale);
                  let sid_ok = sid.clone();
                  let preset_ok = preset.clone();
                  rsx! {
                    DialogDescription {
                      if locale == Locale::EnUs {
                        "About to switch session permissions to \"{label}\". In this mode the remote Agent may execute commands or modify files outside the workspace without manual approval prompts. Confirm that you trust the current task."
                      } else {
                        "即将将当前会话权限切换至「{label}」。此模式下远端 Agent 可能会在无人工审批提示的情况下执行命令或修改工作区之外的文件，请确认你信任当前任务。"
                      }
                    }
                    div { class: "flex justify-end gap-2 pt-3",
                      Button {
                        variant: ButtonVariant::Outline,
                        size: ButtonSize::Sm,
                        class: "whitespace-nowrap shrink-0",
                        onclick: move |_| perm_confirm_target.set(None),
                        "{locale.t(CopyKey::CommonCancel)}"
                      }
                      Button {
                        variant: ButtonVariant::Destructive,
                        size: ButtonSize::Sm,
                        class: "whitespace-nowrap shrink-0",
                        onclick: move |_| {
                          perm_confirm_target.set(None);
                          apply_permission_preset(sid_ok.clone(), preset_ok.clone());
                        },
                        if locale == Locale::EnUs { "Confirm Enable" } else { "确认启用" }
                      }
                    }
                  }
                }
              }
            }
          }
        }
      }

      // Desktop -> Mobile Session Handoff & One-Time QR Pairing Dialog (`/handoff`)
      if let Some(sid_ho) = active_session_id.clone() {
        {
          let ho_title = current_summary
            .as_ref()
            .map(session_display_title)
            .unwrap_or_else(|| sid_ho.clone());
          rsx! {
            SessionHandoffDialog {
              open: handoff_dialog_open,
              session_id: sid_ho,
              session_title: ho_title,
            }
          }
        }
      }

      // Session Export Dialog (`GET /api/session.markdown` & `GET /api/session.export`)
      Dialog {
        open: Some(export_dialog_open()),
        on_open_change: move |open| export_dialog_open.set(open),
        DialogOverlay {}
        DialogContent { class: "max-w-md",
          DialogClose { "✕" }
          DialogTitle {
            if locale == Locale::EnUs { "Export Current Session" } else { "导出当前会话" }
          }
          DialogDescription {
            if locale == Locale::EnUs {
              "Export full Markdown text or a raw event and attachment ZIP archive from the remote server via authenticated APIs."
            } else {
              "通过认证接口从远端服务端导出完整 Markdown 文本或原始事件与附件 ZIP 归档。"
            }
          }
          if let Some(sid_exp) = active_session_id.clone() {
            {
              let sid_copy = sid_exp.clone();
              let sid_md = sid_exp.clone();
              let sid_zip = sid_exp.clone();
              rsx! {
                div { class: "space-y-3 py-2",
                  div { class: "flex items-center justify-between rounded-md border border-border bg-muted/30 px-3 py-2",
                    div { class: "space-y-0.5",
                      div { class: "text-xs font-medium text-foreground",
                        if locale == Locale::EnUs { "Include subagent sessions in ZIP" } else { "ZIP 包含子会话" }
                      }
                      div { class: "text-[11px] text-muted-foreground",
                        if locale == Locale::EnUs {
                          "Also bundle logs from derived subagent sessions when exporting ZIP"
                        } else {
                          "导出 ZIP 时一并打包 Subagent 派生会话日志"
                        }
                      }
                    }
                    Switch {
                      checked: export_include_descendants(),
                      on_checked_change: move |next| export_include_descendants.set(next),
                    }
                  }

                  div { class: "flex flex-col gap-2",
                    Button {
                      variant: ButtonVariant::Outline,
                      size: ButtonSize::Sm,
                      loading: export_busy(),
                      onclick: move |_| {
                        let sid = sid_copy.clone();
                        export_busy.set(true);
                        spawn(async move {
                          if let Some(client) = state.client.peek().clone() {
                            match client.export_session_markdown(&sid).await {
                              Ok(md) => match clipboard::copy_text(md).await {
                                Ok(()) => {
                                  export_dialog_open.set(false);
                                  state.notify(
                                    BannerKind::Success,
                                    locale.pick(
                                      "已复制会话 Markdown 至剪贴板",
                                      "Copied session Markdown to clipboard",
                                    ),
                                  );
                                }
                                Err(err) => state.notify(BannerKind::Error, err),
                              },
                              Err(err) => {
                                state.notify(
                                  BannerKind::Error,
                                  format!(
                                    "{}{err}",
                                    locale.pick("导出 Markdown 失败：", "Failed to export Markdown: ")
                                  ),
                                );
                              }
                            }
                          }
                          export_busy.set(false);
                        });
                      },
                      if locale == Locale::EnUs { "Copy Markdown to Clipboard" } else { "复制 Markdown 到剪贴板" }
                    }
                    Button {
                      variant: ButtonVariant::Outline,
                      size: ButtonSize::Sm,
                      loading: export_busy(),
                      onclick: move |_| {
                        let sid = sid_md.clone();
                        export_busy.set(true);
                        spawn(async move {
                          if let Some(client) = state.client.peek().clone() {
                            match client.export_session_markdown(&sid).await {
                              Ok(md) => {
                                let name = format!("{sid}.md");
                                match download::save_exported_bytes(
                                  &name,
                                  "text/markdown; charset=utf-8",
                                  md.as_bytes(),
                                ) {
                                  Ok(saved) => {
                                    export_dialog_open.set(false);
                                    state.notify_with_reveal(
                                      BannerKind::Success,
                                      format!(
                                        "{}{saved}",
                                        locale.pick("已导出 Markdown：", "Exported Markdown: ")
                                      ),
                                      saved,
                                    );
                                  }
                                  Err(err) => state.notify(BannerKind::Error, err),
                                }
                              }
                              Err(err) => {
                                state.notify(
                                  BannerKind::Error,
                                  format!(
                                    "{}{err}",
                                    locale.pick("导出 Markdown 失败：", "Failed to export Markdown: ")
                                  ),
                                );
                              }
                            }
                          }
                          export_busy.set(false);
                        });
                      },
                      if locale == Locale::EnUs { "Download Markdown (.md)" } else { "下载 Markdown (.md)" }
                    }
                    Button {
                      variant: ButtonVariant::Primary,
                      size: ButtonSize::Sm,
                      loading: export_busy(),
                      onclick: move |_| {
                        let sid = sid_zip.clone();
                        let include_desc = export_include_descendants();
                        export_busy.set(true);
                        spawn(async move {
                          if let Some(client) = state.client.peek().clone() {
                            match client.export_session_zip(&sid, include_desc).await {
                              Ok(zip) => {
                                match download::save_exported_bytes(
                                  &zip.filename,
                                  "application/zip",
                                  &zip.bytes,
                                ) {
                                  Ok(saved) => {
                                    export_dialog_open.set(false);
                                    let msg = if locale == Locale::EnUs {
                                      format!("Exported session ZIP ({} bytes): {saved}", zip.bytes.len())
                                    } else {
                                      format!("已导出会话 ZIP（{} 字节）：{saved}", zip.bytes.len())
                                    };
                                    state.notify_with_reveal(BannerKind::Success, msg, saved);
                                  }
                                  Err(err) => state.notify(BannerKind::Error, err),
                                }
                              }
                              Err(err) => {
                                state.notify(
                                  BannerKind::Error,
                                  format!("{}{err}", locale.pick("导出 ZIP 失败：", "Failed to export ZIP: ")),
                                );
                              }
                            }
                          }
                          export_busy.set(false);
                        });
                      },
                      if locale == Locale::EnUs { "Download Full Archive (.zip)" } else { "下载完整日志归档 (.zip)" }
                    }
                  }
                }
              }
            }
          }
        }
      }

      // Rename Workspace Dialog (`workspace/rename`)
      {
        let target = ws_rename_target.read().clone();
        rsx! {
          Dialog {
            open: Some(target.is_some()),
            on_open_change: move |open: bool| {
              if !open {
                ws_rename_target.set(None);
              }
            },
            DialogOverlay {}
            DialogContent { class: "max-w-md",
              DialogClose { "✕" }
              DialogTitle {
                if locale == Locale::EnUs { "Rename Workspace" } else { "重命名工作区" }
              }
              DialogDescription {
                if locale == Locale::EnUs {
                  "Only changes the workspace display name without modifying the remote server directory path."
                } else {
                  "仅修改工作区显示名称，不会改动远端服务器目录路径。"
                }
              }
              div { class: "py-2 space-y-2",
                Label { r#for: "rename-workspace-input",
                  if locale == Locale::EnUs { "Workspace name" } else { "工作区名称" }
                }
                Input {
                  id: "rename-workspace-input",
                  size: InputSize::Sm,
                  value: ws_rename_input(),
                  on_value_change: move |v: String| ws_rename_input.set(v),
                }
              }
              if let Some((ws_id, _)) = target {
                div { class: "flex justify-end gap-2 pt-2",
                  Button {
                    variant: ButtonVariant::Outline,
                    size: ButtonSize::Sm,
                    class: "whitespace-nowrap shrink-0",
                    onclick: move |_| ws_rename_target.set(None),
                    "{locale.t(CopyKey::CommonCancel)}"
                  }
                  Button {
                    variant: ButtonVariant::Primary,
                    size: ButtonSize::Sm,
                    class: "whitespace-nowrap shrink-0",
                    onclick: move |_| {
                      let next_title = ws_rename_input.read().trim().to_string();
                      if next_title.is_empty() {
                        return;
                      }
                      let id = ws_id.clone();
                      ws_rename_target.set(None);
                      spawn(async move {
                        if let Some(client) = state.client.peek().clone() {
                          match client.rename_workspace(id, next_title.clone()).await {
                            Ok(_) => {
                              let msg = if locale == Locale::EnUs {
                                format!("Renamed workspace to \"{next_title}\"")
                              } else {
                                format!("已将工作区重命名为「{next_title}」")
                              };
                              state.notify(BannerKind::Success, msg);
                            }
                            Err(err) => {
                              state.notify(
                                BannerKind::Error,
                                format!(
                                  "{}{err}",
                                  locale.pick("重命名工作区失败：", "Failed to rename workspace: ")
                                ),
                              );
                            }
                          }
                        }
                      });
                    },
                    "{locale.t(CopyKey::CommonSave)}"
                  }
                }
              }
            }
          }
        }
      }

      // Delete Workspace Confirmation Dialog (`workspace/delete`)
      {
        let target = ws_delete_target.read().clone();
        rsx! {
          Dialog {
            open: Some(target.is_some()),
            on_open_change: move |open: bool| {
              if !open {
                ws_delete_target.set(None);
              }
            },
            DialogOverlay {}
            DialogContent { class: "max-w-md",
              DialogClose { "✕" }
              DialogTitle {
                if locale == Locale::EnUs { "Remove Workspace" } else { "移除工作区" }
              }
              if let Some((ws_id, title, path)) = target {
                DialogDescription {
                  if locale == Locale::EnUs {
                    "Remove \"{title}\" ({path}) from the workspace list? This only unregisters it and will not delete the remote directory or session history files."
                  } else {
                    "确定从工作区列表中移除「{title}」（{path}）吗？此操作仅解除注册关系，不会删除远端磁盘目录或历史会话文件。"
                  }
                }
                div { class: "flex justify-end gap-2 pt-3",
                  Button {
                    variant: ButtonVariant::Outline,
                    size: ButtonSize::Sm,
                    class: "whitespace-nowrap shrink-0",
                    onclick: move |_| ws_delete_target.set(None),
                    "{locale.t(CopyKey::CommonCancel)}"
                  }
                  Button {
                    variant: ButtonVariant::Destructive,
                    size: ButtonSize::Sm,
                    class: "whitespace-nowrap shrink-0",
                    onclick: move |_| {
                      let id = ws_id.clone();
                      let name = title.clone();
                      ws_delete_target.set(None);
                      spawn(async move {
                        if let Some(client) = state.client.peek().clone() {
                          match client.delete_workspace(id).await {
                            Ok(_) => {
                              let msg = if locale == Locale::EnUs {
                                format!("Removed workspace \"{name}\"")
                              } else {
                                format!("已移除工作区「{name}」")
                              };
                              state.notify(BannerKind::Info, msg);
                            }
                            Err(err) => {
                              state.notify(
                                BannerKind::Error,
                                format!(
                                  "{}{err}",
                                  locale.pick("移除工作区失败：", "Failed to remove workspace: ")
                                ),
                              );
                            }
                          }
                        }
                      });
                    },
                    if locale == Locale::EnUs { "Confirm Remove" } else { "确认移除" }
                  }
                }
              }
            }
          }
        }
      }
    }
  }
}

/// Compact Git Worktree branch & isolation status badge rendered in the session header.
#[component]
pub fn WorktreeStatusBadge(badge: WorktreeBadgeInfo) -> Element {
  let locale = try_use_context::<AppState>()
    .map(|s| (s.locale)())
    .unwrap_or(Locale::ZhCn);
  let tooltip = if locale == Locale::EnUs {
    format!(
      "Worktree branch: {} | Path: {} | Repo: {}",
      badge.branch, badge.path, badge.repository_root
    )
  } else {
    format!(
      "Worktree 分支：{} | 路径：{} | 源仓库：{}",
      badge.branch, badge.path, badge.repository_root
    )
  };
  rsx! {
    span { class: "inline-flex shrink-0", title: "{tooltip}",
      Badge {
        variant: if badge.active_inside {
          BadgeVariant::Success
        } else {
          BadgeVariant::Secondary
        },
        style: BadgeStyle::Soft,
        size: BadgeSize::Xs,
        pill: true,
        class: "shrink-0 whitespace-nowrap dsh-mono",
        if badge.active_inside {
          if locale == Locale::EnUs {
            "⎇ {badge.branch} · Worktree Isolated"
          } else {
            "⎇ {badge.branch} · Worktree 隔离中"
          }
        } else if locale == Locale::EnUs {
          "⎇ {badge.branch} · Back on Main Repo"
        } else {
          "⎇ {badge.branch} · 已返回主仓"
        }
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn computes_near_bottom_scroll_pin_and_outline_target_seq() {
    assert!(is_near_bottom(0.0, 600.0, 400.0, AUTO_SCROLL_BOTTOM_THRESHOLD_PX));
    assert!(is_near_bottom(350.0, 600.0, 1000.0, 56.0));
    assert!(!is_near_bottom(200.0, 600.0, 1000.0, 56.0));
    assert!(is_near_bottom(f64::NAN, 600.0, 1000.0, 56.0));

    let entries = vec![
      TranscriptEntry::User {
        seq: 2,
        message_id: None,
        text: "first".into(),
        attachments: vec![],
      },
      TranscriptEntry::Assistant {
        seq: 5,
        message_id: None,
        reasoning: None,
        text: "reply".into(),
        tool_calls: vec![],
        usage: None,
        interrupted: false,
      },
    ];
    assert_eq!(find_scroll_target_entry_seq(&entries, 1), Some(2));
    assert_eq!(find_scroll_target_entry_seq(&entries, 3), Some(5));
    assert_eq!(find_scroll_target_entry_seq(&entries, 9), None);
  }

  #[test]
  fn clamps_three_pane_layout_to_safe_percentages() {
    let (r, m, w) = clamp_pane_layout(22.0, 32.0, false);
    assert_eq!((r, m, w), (22.0, 78.0, 0.0));

    let (r2, m2, w2) = clamp_pane_layout(5.0, 90.0, true);
    assert_eq!(r2, 14.0);
    assert_eq!(w2, 50.0);
    assert_eq!(m2, 36.0);
    assert!((r2 + m2 + w2 - 100.0).abs() < f64::EPSILON);

    let (r3, m3, w3) = clamp_pane_layout(34.0, 48.0, true);
    assert_eq!(r3, 34.0);
    assert_eq!(w3, 36.0);
    assert_eq!(m3, 30.0);
  }

  #[test]
  fn honors_composer_send_mode_ime_guard_and_escape_abort() {
    assert!(!should_submit_composer(
      ComposerSendMode::CmdEnter,
      &Key::Enter,
      Modifiers::empty(),
      false,
      false
    ));
    assert!(should_submit_composer(
      ComposerSendMode::CmdEnter,
      &Key::Enter,
      Modifiers::META,
      false,
      false
    ));
    assert!(should_submit_composer(
      ComposerSendMode::Enter,
      &Key::Enter,
      Modifiers::empty(),
      false,
      false
    ));
    assert!(!should_submit_composer(
      ComposerSendMode::Enter,
      &Key::Enter,
      Modifiers::SHIFT,
      false,
      false
    ));
    assert!(!should_submit_composer(
      ComposerSendMode::Enter,
      &Key::Enter,
      Modifiers::empty(),
      true,
      false
    ));
    assert!(!should_submit_composer(
      ComposerSendMode::Enter,
      &Key::Enter,
      Modifiers::empty(),
      false,
      true
    ));
    assert!(should_abort_turn_on_escape(&Key::Escape, false, false, true));
    assert!(!should_abort_turn_on_escape(&Key::Escape, true, false, true));
    assert!(!should_abort_turn_on_escape(&Key::Escape, false, true, true));
    assert!(!should_abort_turn_on_escape(&Key::Escape, false, false, false));
  }
}
