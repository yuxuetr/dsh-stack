//! Subagent tree & viewer (`ui-subagent`), Agent Teams task board (`ui-agent-team`),
//! and collapsible Workflow run cards (`ui-workflow-run`).

use std::sync::atomic::{AtomicU64, Ordering};

use dioxus::prelude::*;
use dioxus_shadcn::{
  Alert, AlertDescription, AlertStyle, AlertVariant, Badge, BadgeSize, BadgeStyle, BadgeVariant,
  Button, ButtonSize, ButtonVariant, Dialog, DialogClose, DialogContent, DialogDescription,
  DialogOverlay, DialogTitle, NativeSelect, NativeSelectGroup, NativeSelectOption,
  NativeSelectSize, Spinner, SpinnerSize, TextareaSize,
};
use crate::ime_input::Textarea;
use dsh_client_rs::{
  PromptContentPart, PromptMode, SessionAddress, SessionFollowRequest, SubagentCatalogEntry,
  SubagentPromptRequest, SubagentSelectModelRequest, TeamProjection, TeamTaskView,
};

use crate::i18n::{CopyKey, Locale};
use crate::markdown::MarkdownView;
use crate::state::{AppState, BannerKind};
use crate::transcript::{
  TranscriptEntry, TranscriptState, WorkflowRunMemberView, WorkflowRunView,
  format_arguments_pretty,
};

static SUBAGENT_REQ_SEQ: AtomicU64 = AtomicU64::new(1);

fn next_subagent_request_id() -> String {
  let seq = SUBAGENT_REQ_SEQ.fetch_add(1, Ordering::Relaxed);
  format!("dsh-sub-req-{seq}")
}

/// Addressed subagent target opened inside `SubagentViewerDialog`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentNavTarget {
  pub parent_session_id: String,
  pub child_session_id: String,
  /// `"continuable" | "one-shot" | "external" | "unknown"`
  pub mode: String,
  pub label: String,
}

impl SubagentNavTarget {
  pub fn from_catalog(parent_session_id: String, entry: &SubagentCatalogEntry) -> Self {
    let label = entry
      .name
      .clone()
      .or_else(|| entry.label.clone())
      .unwrap_or_else(|| entry.id.chars().take(12).collect());
    Self {
      parent_session_id,
      child_session_id: entry.id.clone(),
      mode: entry.mode.clone(),
      label,
    }
  }
}

fn subagent_mode_badge(mode: &str, locale: Locale) -> (&'static str, BadgeVariant) {
  match mode {
    "continuable" => (locale.pick("可续接", "Continuable"), BadgeVariant::Info),
    "one-shot" => (locale.pick("单次", "One-shot"), BadgeVariant::Secondary),
    "external" => (locale.pick("外部", "External"), BadgeVariant::Outline),
    _ => (locale.pick("未知模式", "Unknown"), BadgeVariant::Warning),
  }
}

fn workflow_status_meta(status: &str, locale: Locale) -> (&'static str, BadgeVariant, &'static str) {
  match status {
    "running" => (locale.pick("运行中", "Running"), BadgeVariant::Info, "bg-sky-500 animate-pulse"),
    "completed" => (locale.pick("已完成", "Completed"), BadgeVariant::Success, "bg-emerald-500"),
    "failed" => (locale.pick("失败", "Failed"), BadgeVariant::Destructive, "bg-destructive"),
    "cancelled" => (locale.pick("已取消", "Cancelled"), BadgeVariant::Warning, "bg-amber-500"),
    _ => (locale.pick("已中断", "Interrupted"), BadgeVariant::Warning, "bg-amber-500"),
  }
}

/// Pure ordering matching official `ui-agent-team`: `in_progress` first, then `pending`,
/// then `completed` (reverse source order), omitting `deleted`.
pub fn ordered_team_tasks(tasks: &[TeamTaskView]) -> Vec<TeamTaskView> {
  let mut in_progress = Vec::new();
  let mut pending = Vec::new();
  let mut completed = Vec::new();
  for task in tasks {
    match task.status.as_str() {
      "in_progress" => in_progress.push(task.clone()),
      "pending" => pending.push(task.clone()),
      "completed" => completed.push(task.clone()),
      _ => {}
    }
  }
  completed.reverse();
  let mut out = Vec::with_capacity(in_progress.len() + pending.len() + completed.len());
  out.extend(in_progress);
  out.extend(pending);
  out.extend(completed);
  out
}

/// Compact collapsible subagent tree bar displayed inside a session when children exist.
#[component]
pub fn SubagentTreeBar(
  parent_session_id: String,
  entries: Vec<SubagentCatalogEntry>,
  on_open: EventHandler<SubagentNavTarget>,
) -> Element {
  let state = try_use_context::<AppState>();
  let locale = state
    .as_ref()
    .map(|s| (s.locale)())
    .unwrap_or(Locale::ZhCn);
  let mut expanded = use_signal(|| true);

  if entries.is_empty() {
    return rsx! {};
  }

  let running_ids: std::collections::HashSet<String> = state
    .map(|s| {
      s.snapshot
        .read()
        .sessions
        .iter()
        .filter(|sess| sess.running)
        .map(|sess| sess.session_id.clone())
        .collect()
    })
    .unwrap_or_default();
  let running_count = entries
    .iter()
    .filter(|e| running_ids.contains(&e.id))
    .count();

  rsx! {
    div { class: "border-b border-border bg-muted/20 px-3 py-2 sm:px-6",
      div { class: "mx-auto flex max-w-3xl flex-col gap-2",
        div { class: "flex items-center justify-between gap-2",
          button {
            r#type: "button",
            class: "flex items-center gap-2 text-xs font-medium text-foreground hover:text-primary",
            onclick: move |_| expanded.toggle(),
            span { class: "text-[10px] text-muted-foreground",
              if expanded() { "▾" } else { "▸" }
            }
            span { "{locale.t(CopyKey::SubagentsBarTitle)} ({entries.len()})" }
            if running_count > 0 {
              Badge { variant: BadgeVariant::Info, style: BadgeStyle::Soft, size: BadgeSize::Sm,
                "{running_count} {locale.pick(\"运行中\", \"running\")}"
              }
            }
          }
          span { class: "text-[11px] text-muted-foreground",
            {locale.pick(
              "点击任意子代理可打开独立追踪与控制视图",
              "Click any subagent to open its live trace and controls",
            )}
          }
        }

        if expanded() {
          div { class: "flex flex-wrap gap-1.5",
            for entry in entries.iter() {
              {
                let (mode_label, mode_variant) = subagent_mode_badge(&entry.mode, locale);
                let is_running = running_ids.contains(&entry.id);
                let display_name = entry
                  .name
                  .clone()
                  .or_else(|| entry.label.clone())
                  .unwrap_or_else(|| entry.id.chars().take(10).collect());
                let target = SubagentNavTarget::from_catalog(parent_session_id.clone(), entry);
                let is_external = entry.mode == "external";
                rsx! {
                  button {
                    key: "{entry.id}",
                    r#type: "button",
                    disabled: is_external,
                    class: if is_external {
                      "inline-flex items-center gap-1.5 rounded-md border border-border/70 bg-card/50 px-2.5 py-1 text-xs text-muted-foreground cursor-not-allowed"
                    } else {
                      "inline-flex items-center gap-1.5 rounded-md border border-border bg-card px-2.5 py-1 text-xs text-foreground transition-colors hover:border-primary/50 hover:bg-accent/50"
                    },
                    onclick: move |_| {
                      if !is_external {
                        on_open.call(target.clone());
                      }
                    },
                    span {
                      class: if is_running {
                        "inline-block h-2 w-2 rounded-full bg-emerald-500 animate-pulse"
                      } else {
                        "inline-block h-2 w-2 rounded-full bg-muted-foreground/40"
                      },
                    }
                    span { class: "max-w-[180px] truncate font-medium", "{display_name}" }
                    Badge { variant: mode_variant, style: BadgeStyle::Soft, size: BadgeSize::Sm,
                      "{mode_label}"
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
}

/// Shared Agent Teams task board (`agentTeam` projection).
#[component]
pub fn AgentTeamPanel(team: TeamProjection) -> Element {
  let locale = try_use_context::<AppState>()
    .map(|s| (s.locale)())
    .unwrap_or(Locale::ZhCn);
  let mut expanded = use_signal(|| true);
  let mut expanded_task_id = use_signal(|| None::<String>);

  let tasks = ordered_team_tasks(&team.tasks);
  if !team.enabled && tasks.is_empty() && team.failure.is_none() {
    return rsx! {};
  }

  let active_cnt = tasks
    .iter()
    .filter(|t| t.status == "in_progress" || t.status == "pending")
    .count();
  let done_cnt = tasks.iter().filter(|t| t.status == "completed").count();

  rsx! {
    div { class: "border-b border-border bg-indigo-500/5 px-3 py-2 sm:px-6",
      div { class: "mx-auto flex max-w-3xl flex-col gap-2",
        div { class: "flex flex-wrap items-center justify-between gap-2",
          button {
            r#type: "button",
            class: "flex items-center gap-2 text-xs font-medium text-foreground hover:text-primary",
            onclick: move |_| expanded.toggle(),
            span { class: "text-[10px] text-muted-foreground",
              if expanded() { "▾" } else { "▸" }
            }
            span { "{locale.t(CopyKey::TeamBoardTitle)}" }
            if team.enabled {
              Badge { variant: BadgeVariant::Success, style: BadgeStyle::Soft, size: BadgeSize::Sm,
                {locale.pick("已开启", "Enabled")}
              }
            } else {
              Badge { variant: BadgeVariant::Secondary, style: BadgeStyle::Soft, size: BadgeSize::Sm,
                {locale.pick("已关闭（保留任务记录）", "Closed (history retained)")}
              }
            }
            if !tasks.is_empty() {
              span { class: "text-[11px] text-muted-foreground",
                if locale == Locale::EnUs {
                  "Active/Pending {active_cnt} · Done {done_cnt}"
                } else {
                  "进行/待办 {active_cnt} · 已完成 {done_cnt}"
                }
              }
            }
          }
        }

        if let Some(failure) = &team.failure {
          Alert { variant: AlertVariant::Destructive, style: AlertStyle::Soft, class: "p-2",
            AlertDescription { class: "text-xs",
              {locale.pick("团队任务板异常：", "Team task board error: ")}
              "{failure}"
            }
          }
        }

        if expanded() {
          if tasks.is_empty() {
            div { class: "text-[11px] text-muted-foreground",
              {locale.pick(
                "尚未创建共享任务。Agent 在团队协作模式下会自动拆分任务并分配给子代理。",
                "No shared tasks yet. In team mode, the Agent automatically splits tasks and assigns them to subagents.",
              )}
            }
          } else {
            div { class: "flex flex-col gap-1.5",
              for task in tasks.iter() {
                {
                  let is_open = expanded_task_id().as_deref() == Some(task.id.as_str());
                  let task_id_toggle = task.id.clone();
                  let (status_text, status_variant) = match task.status.as_str() {
                    "in_progress" => (locale.pick("进行中", "In Progress"), BadgeVariant::Info),
                    "completed" => (locale.pick("已完成", "Completed"), BadgeVariant::Success),
                    "pending" if !task.ready => (locale.pick("阻塞等待", "Blocked"), BadgeVariant::Warning),
                    _ => (locale.pick("待认领", "Pending"), BadgeVariant::Secondary),
                  };
                  let owner = task
                    .owner_name
                    .clone()
                    .or_else(|| task.owner_id.clone())
                    .unwrap_or_else(|| locale.pick("未认领", "Unassigned").to_string());
                  rsx! {
                    div {
                      key: "{task.id}",
                      class: "rounded-md border border-border bg-card px-2.5 py-1.5 text-xs",
                      button {
                        r#type: "button",
                        class: "flex w-full items-center justify-between gap-2 text-left",
                        onclick: move |_| {
                          if expanded_task_id.peek().as_deref() == Some(task_id_toggle.as_str()) {
                            expanded_task_id.set(None);
                          } else {
                            expanded_task_id.set(Some(task_id_toggle.clone()));
                          }
                        },
                        div { class: "flex min-w-0 items-center gap-2",
                          span { class: "font-mono text-[10px] text-muted-foreground", "{task.id}" }
                          span { class: "truncate font-medium text-foreground", "{task.subject}" }
                        }
                        div { class: "flex shrink-0 items-center gap-1.5",
                          span { class: "max-w-[120px] truncate text-[11px] text-muted-foreground",
                            "{owner}"
                          }
                          Badge { variant: status_variant, style: BadgeStyle::Soft, size: BadgeSize::Sm,
                            "{status_text}"
                          }
                        }
                      }

                      if is_open {
                        div { class: "mt-2 flex flex-col gap-1 border-t border-border/60 pt-2 text-[11px] text-muted-foreground",
                          if !task.description.trim().is_empty() {
                            p { class: "whitespace-pre-wrap text-foreground/90", "{task.description}" }
                          }
                          div { class: "flex flex-wrap items-center gap-2",
                            span { {locale.pick("负责人：", "Owner: ")} "{owner}" }
                            span { {locale.pick("版本：", "Rev: ")} "r{task.revision}" }
                            if !task.blocked_by.is_empty() {
                              span { {locale.pick("依赖：", "Blocked by: ")} "{task.blocked_by.join(\", \")}" }
                            }
                          }
                          if !task.write_scopes.is_empty() {
                            div { class: "font-mono text-[10px]",
                              {locale.pick("写范围：", "Write scopes: ")}
                              "{task.write_scopes.join(\", \")}"
                            }
                          }
                          for warn in task.write_scope_warnings.iter() {
                            div { class: "text-amber-600 dark:text-amber-400",
                              {locale.pick("警告：", "Warning: ")}
                              "{warn}"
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
        }
      }
    }
  }
}

/// Group workflow members by exact phase identity while preserving insertion order.
fn group_workflow_phases(
  members: &[WorkflowRunMemberView],
) -> Vec<(Option<String>, Vec<WorkflowRunMemberView>)> {
  let mut groups: Vec<(Option<String>, Vec<WorkflowRunMemberView>)> = Vec::new();
  for m in members {
    if let Some((_, list)) = groups.iter_mut().find(|(p, _)| *p == m.phase) {
      list.push(m.clone());
    } else {
      groups.push((m.phase.clone(), vec![m.clone()]));
    }
  }
  groups
}

/// Collapsible `tool-workflow` execution card rendered inside the conversation timeline.
#[component]
pub fn WorkflowRunCard(
  run: WorkflowRunView,
  on_open_child: EventHandler<(String, String)>,
) -> Element {
  let locale = try_use_context::<AppState>()
    .map(|s| (s.locale)())
    .unwrap_or(Locale::ZhCn);
  let default_open = run.status != "completed";
  let mut open = use_signal(move || default_open);

  let (status_label, status_variant, dot_cls) = workflow_status_meta(&run.status, locale);
  let phases = group_workflow_phases(&run.members);
  let member_count = run.members.len();

  rsx! {
    div { class: "rounded-lg border border-border bg-card/80 text-xs shadow-xs",
      button {
        r#type: "button",
        class: "flex w-full items-center justify-between gap-2 px-3 py-2 text-left transition-colors hover:bg-accent/40",
        onclick: move |_| open.toggle(),
        div { class: "flex min-w-0 items-center gap-2",
          span { class: "text-[10px] text-muted-foreground",
            if open() { "▾" } else { "▸" }
          }
          span { class: "font-semibold text-foreground truncate",
            "{locale.pick(\"工作流\", \"Workflow\")} · {run.name}"
          }
          span { class: "text-[11px] text-muted-foreground whitespace-nowrap shrink-0",
            if locale == Locale::EnUs {
              if member_count == 1 {
                "1 step"
              } else {
                "{member_count} steps"
              }
            } else {
              "{member_count} 个子步骤"
            }
          }
        }
        div { class: "flex shrink-0 items-center gap-1.5",
          span { class: "inline-block h-2 w-2 rounded-full {dot_cls}" }
          Badge { variant: status_variant, style: BadgeStyle::Soft, size: BadgeSize::Sm,
            "{status_label}"
          }
        }
      }

      if open() {
        div { class: "flex flex-col gap-2 border-t border-border/70 px-3 py-2.5",
          if phases.is_empty() {
            div { class: "text-[11px] text-muted-foreground",
              {locale.pick(
                "工作流已启动，等待子步骤派发...",
                "Workflow started, waiting for steps to dispatch...",
              )}
            }
          } else {
            for (idx, (phase_name, members)) in phases.iter().enumerate() {
              div {
                key: "{idx}",
                class: "flex flex-col gap-1",
                div { class: "text-[11px] font-medium text-muted-foreground",
                  {match phase_name.as_deref() {
                    Some("") => locale.pick("未命名阶段", "Unnamed phase").to_string(),
                    Some(name) => name.to_string(),
                    None => locale.pick("默认阶段", "Default phase").to_string(),
                  }}
                }
                div { class: "flex flex-col gap-1 pl-2 border-l border-border",
                  for member in members.iter() {
                    {
                      let (m_label, m_variant, m_dot) = workflow_status_meta(&member.status, locale);
                      let cid = member.child_id.clone();
                      let clabel = if member.label.is_empty() {
                        format!("{} #{}", locale.pick("步骤", "Step"), member.seq)
                      } else {
                        member.label.clone()
                      };
                      let open_label = clabel.clone();
                      rsx! {
                        div {
                          key: "{member.seq}",
                          class: "flex items-center justify-between gap-2 rounded border border-border/60 bg-background/60 px-2 py-1",
                          div { class: "flex min-w-0 items-center gap-2",
                            span { class: "inline-block h-1.5 w-1.5 shrink-0 rounded-full {m_dot}" }
                            span { class: "font-mono text-[10px] text-muted-foreground", "#{member.seq}" }
                            span { class: "truncate text-foreground", "{clabel}" }
                          }
                          div { class: "flex shrink-0 items-center gap-1.5",
                            Badge { variant: m_variant, style: BadgeStyle::Soft, size: BadgeSize::Sm,
                              "{m_label}"
                            }
                            Button {
                              variant: ButtonVariant::Ghost,
                              size: ButtonSize::Xs,
                              class: "whitespace-nowrap shrink-0",
                              onclick: move |_| on_open_child.call((cid.clone(), open_label.clone())),
                              {locale.pick("查看", "Inspect")}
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
        }
      }
    }
  }
}

/// Interactive Subagent viewer dialog (`session/follow` with `SessionAddress::Subagent`,
/// nested lineage navigation, follow-up prompt, interrupt & model selection).
#[component]
pub fn SubagentViewerDialog(
  target: Signal<Option<SubagentNavTarget>>,
) -> Element {
  let state = use_context::<AppState>();
  let locale = try_use_context::<AppState>()
    .map(|s| (s.locale)())
    .unwrap_or(Locale::ZhCn);
  let snap = state.snapshot.read().clone();
  let conn_seq = (state.connection_seq)();

  let mut lineage = use_signal(Vec::<SubagentNavTarget>::new);
  let mut child_transcript = use_signal(TranscriptState::default);
  let mut follow_error = use_signal(|| None::<String>);
  let mut loading = use_signal(|| false);
  let mut follow_gen = use_signal(|| 0u64);

  let mut prompt_text = use_signal(String::new);
  let sending = use_signal(|| false);
  let mut interrupting = use_signal(|| false);
  let mut switching_model = use_signal(|| false);

  let current_target = target();
  let is_open = current_target.is_some();

  // Keep lineage stack aligned whenever the external `target` changes.
  use_effect(use_reactive((&current_target,), move |(tgt,)| {
    match tgt {
      None => {
        lineage.set(Vec::new());
      }
      Some(t) => {
        let mut stack = lineage.peek().clone();
        if let Some(pos) = stack
          .iter()
          .position(|item| item.child_session_id == t.child_session_id)
        {
          stack.truncate(pos + 1);
        } else if stack.is_empty()
          || stack
            .last()
            .is_some_and(|last| last.child_session_id == t.parent_session_id)
        {
          stack.push(t);
        } else {
          stack = vec![t];
        }
        lineage.set(stack);
      }
    }
  }));

  // Open independent `session/follow` stream addressed by `SessionAddress::Subagent`.
  use_effect(use_reactive(
    (&conn_seq, &current_target),
    move |(_, tgt)| {
      let next_gen = follow_gen.peek().wrapping_add(1);
      follow_gen.set(next_gen);
      follow_error.set(None);

      let Some(t) = tgt else {
        child_transcript.set(TranscriptState::default());
        loading.set(false);
        return;
      };

      child_transcript.set(TranscriptState::new(t.child_session_id.clone()));
      loading.set(true);

      spawn(async move {
        let Some(client) = state.client.peek().clone() else {
          loading.set(false);
          return;
        };
        let req = SessionFollowRequest {
          address: SessionAddress::subagent(
            t.parent_session_id.clone(),
            t.child_session_id.clone(),
            t.mode.clone(),
          ),
          activate: Some(false),
          max_messages: Some(80),
          turn_window: None,
          assistant_stream: Some(true),
        };
        match client.follow_session(req).await {
          Ok(mut stream) => {
            loading.set(false);
            while let Some(frame_res) = stream.next_item().await {
              if *follow_gen.peek() != next_gen {
                break;
              }
              match frame_res {
                Ok(frame) => {
                  child_transcript.write().apply_follow_frame(frame);
                }
                Err(err) => {
                  let loc = *state.locale.peek();
                  follow_error.set(Some(format!(
                    "{}{err}",
                    loc.pick("子会话流中断：", "Subagent stream interrupted: ")
                  )));
                  break;
                }
              }
            }
          }
          Err(err) => {
            if *follow_gen.peek() == next_gen {
              let loc = *state.locale.peek();
              follow_error.set(Some(format!(
                "{}{err}",
                loc.pick("无法跟随子代理会话：", "Failed to follow subagent session: ")
              )));
              loading.set(false);
            }
          }
        }
      });
    },
  ));

  let Some(active) = current_target else {
    return rsx! {};
  };

  let ct = child_transcript.read().clone();
  let effective_mode = ct
    .subagent_identity
    .as_ref()
    .map(|id| id.mode.clone())
    .unwrap_or_else(|| active.mode.clone());
  let is_continuable = effective_mode == "continuable";
  let (mode_label, mode_variant) = subagent_mode_badge(&effective_mode, locale);

  let current_model_key = ct
    .selected_model
    .as_ref()
    .map(|m| format!("{}::{}", m.provider, m.model))
    .unwrap_or_default();

  let child_id_for_interrupt = active.child_session_id.clone();
  let child_id_for_model = active.child_session_id.clone();
  let child_id_for_prompt_queue = active.child_session_id.clone();
  let child_id_for_prompt_steer = active.child_session_id.clone();
  let child_id_for_nested = active.child_session_id.clone();

  let send_followup = move |child_id: String, delivery: PromptMode| {
    let mut sending_sig = sending;
    let mut prompt_sig = prompt_text;
    let text = prompt_sig.peek().trim().to_string();
    if text.is_empty() || *sending_sig.peek() {
      return;
    }
    sending_sig.set(true);
    spawn(async move {
      if let Some(client) = state.client.peek().clone() {
        let loc = *state.locale.peek();
        let req = SubagentPromptRequest {
          request_id: next_subagent_request_id(),
          child_session_id: child_id,
          delivery,
          content: vec![PromptContentPart::text(text)],
          client_time_zone: None,
        };
        match client.subagent_prompt(req).await {
          Ok(_) => {
            prompt_sig.set(String::new());
            state.notify(
              BannerKind::Success,
              loc.pick("已向子代理发送追问", "Sent follow-up prompt to subagent"),
            );
          }
          Err(err) => {
            state.notify(
              BannerKind::Error,
              format!("{}{err}", loc.pick("发送子代理追问失败：", "Failed to send subagent follow-up: ")),
            );
          }
        }
      }
      sending_sig.set(false);
    });
  };

  let crumbs = lineage.read().clone();

  rsx! {
    Dialog {
      open: Some(is_open),
      on_open_change: move |open: bool| {
        if !open {
          target.set(None);
        }
      },
      DialogOverlay {}
      DialogContent { class: "flex max-h-[88vh] w-[min(92vw,860px)] max-w-4xl flex-col gap-3 p-4 sm:p-5",
        div { class: "flex flex-wrap items-start justify-between gap-2 border-b border-border pb-3",
          div { class: "flex min-w-0 flex-col gap-1",
            div { class: "flex flex-wrap items-center gap-1.5 text-[11px] text-muted-foreground",
              button {
                r#type: "button",
                class: "hover:text-foreground",
                onclick: move |_| target.set(None),
                {locale.pick("主会话", "Main Session")}
              }
              for crumb in crumbs.iter() {
                {
                  let crumb_clone = crumb.clone();
                  let is_last = crumb.child_session_id == active.child_session_id;
                  rsx! {
                    span {
                      key: "{crumb.child_session_id}",
                      class: "inline-flex items-center gap-1.5",
                      span { "/" }
                      button {
                        r#type: "button",
                        class: if is_last {
                          "font-semibold text-foreground"
                        } else {
                          "hover:text-foreground"
                        },
                        onclick: move |_| {
                          if !is_last {
                            target.set(Some(crumb_clone.clone()));
                          }
                        },
                        "{crumb.label}"
                      }
                    }
                  }
                }
              }
            }
            DialogTitle { class: "flex items-center gap-2 text-base",
              span { class: "truncate", "{active.label}" }
              Badge { variant: mode_variant, style: BadgeStyle::Soft, size: BadgeSize::Sm,
                "{mode_label}"
              }
              if ct.running {
                Badge { variant: BadgeVariant::Info, style: BadgeStyle::Soft, size: BadgeSize::Sm,
                  {locale.pick("运行中", "Running")}
                }
              }
            }
            DialogDescription { class: "font-mono text-[11px]",
              {locale.pick("子会话 ID: ", "Child Session ID: ")}
              "{active.child_session_id}"
            }
          }

          div { class: "flex flex-wrap items-center gap-2",
            if is_continuable
              && let Some(catalog) = &snap.models
              && !catalog.groups.is_empty()
            {
              div { class: "w-44",
                NativeSelect {
                  size: NativeSelectSize::Sm,
                  disabled: switching_model(),
                  "aria-label": locale.pick("子代理模型", "Subagent model"),
                  on_value_change: move |val: String| {
                    let Some((provider, model)) = val.split_once("::") else {
                      return;
                    };
                    let cid = child_id_for_model.clone();
                    let provider = provider.to_string();
                    let model = model.to_string();
                    switching_model.set(true);
                    spawn(async move {
                      if let Some(client) = state.client.peek().clone() {
                        let loc = *state.locale.peek();
                        let req = SubagentSelectModelRequest {
                          child_session_id: cid,
                          provider,
                          model,
                          reasoning_effort: None,
                        };
                        match client.select_subagent_model(req).await {
                          Ok(res) => {
                            child_transcript.write().selected_model = Some(res.selected.clone());
                            state.notify(
                              BannerKind::Success,
                              format!(
                                "{}{} / {}",
                                loc.pick("已切换子代理模型：", "Switched subagent model: "),
                                res.selected.provider,
                                res.selected.model
                              ),
                            );
                          }
                          Err(err) => {
                            state.notify(
                              BannerKind::Error,
                              format!("{}{err}", loc.pick("切换子代理模型失败：", "Failed to switch subagent model: ")),
                            );
                          }
                        }
                      }
                      switching_model.set(false);
                    });
                  },
                  if current_model_key.is_empty() {
                    NativeSelectOption { value: String::new(), selected: true, disabled: true,
                      {locale.pick("选择子代理模型", "Select subagent model")}
                    }
                  }
                  for group in catalog.groups.iter() {
                    NativeSelectGroup { key: "{group.id}", label: group.name.clone(),
                      for m in group.models.iter() {
                        {
                          let key_val = format!("{}::{}", group.id, m.id);
                          rsx! {
                            NativeSelectOption {
                              key: "{key_val}",
                              value: key_val.clone(),
                              selected: current_model_key == key_val,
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

            if ct.running || is_continuable {
              Button {
                variant: ButtonVariant::Destructive,
                size: ButtonSize::Xs,
                class: "whitespace-nowrap shrink-0",
                loading: interrupting(),
                onclick: move |_| {
                  let cid = child_id_for_interrupt.clone();
                  interrupting.set(true);
                  spawn(async move {
                    if let Some(client) = state.client.peek().clone() {
                      let loc = *state.locale.peek();
                      match client.interrupt_subagent(cid).await {
                        Ok(_) => {
                          state.notify(
                            BannerKind::Info,
                            loc.pick("已发送子代理中断请求", "Sent interrupt request to subagent"),
                          );
                        }
                        Err(err) => {
                          state.notify(
                            BannerKind::Error,
                            format!("{}{err}", loc.pick("中断子代理失败：", "Failed to interrupt subagent: ")),
                          );
                        }
                      }
                    }
                    interrupting.set(false);
                  });
                },
                {locale.pick("中断", "Interrupt")}
              }
            }

            DialogClose {
              Button { variant: ButtonVariant::Outline, size: ButtonSize::Xs, class: "whitespace-nowrap shrink-0",
                "{locale.t(CopyKey::Close)}"
              }
            }
          }
        }

        // Nested children bar if this child itself spawned subagents
        if !ct.subagent_catalog.is_empty() {
          SubagentTreeBar {
            parent_session_id: child_id_for_nested.clone(),
            entries: ct.subagent_catalog.clone(),
            on_open: move |nested: SubagentNavTarget| {
              target.set(Some(nested));
            },
          }
        }

        // Scrollable child conversation transcript
        div { class: "flex-1 overflow-y-auto rounded-md border border-border bg-background/50 p-3",
          if let Some(err) = follow_error.read().clone() {
            Alert { variant: AlertVariant::Destructive, style: AlertStyle::Soft, class: "mb-3 p-2.5",
              AlertDescription { class: "text-xs", "{err}" }
            }
          }
          if loading() {
            div { class: "flex items-center justify-center gap-2 py-8 text-xs text-muted-foreground",
              Spinner { size: SpinnerSize::Sm }
              {locale.pick("正在同步子代理会话日志...", "Syncing subagent session transcript...")}
            }
          } else if ct.entries.is_empty() && ct.streaming.is_none() {
            div { class: "py-8 text-center text-xs text-muted-foreground",
              {locale.pick("子代理尚无对话记录。", "No messages in this subagent yet.")}
            }
          } else {
            div { class: "flex flex-col gap-3",
              for entry in ct.entries.iter() {
                match entry {
                  TranscriptEntry::User { seq, text, attachments, .. } => rsx! {
                    div {
                      key: "{seq}",
                      class: "ml-auto max-w-[85%] rounded-lg bg-primary/10 px-3 py-2 text-xs text-foreground",
                      div { class: "whitespace-pre-wrap break-words", "{text}" }
                      if !attachments.is_empty() {
                        div { class: "mt-1 text-[10px] text-muted-foreground",
                          {locale.pick("附件：", "Attachments: ")}
                          "{attachments.join(\", \")}"
                        }
                      }
                    }
                  },
                  TranscriptEntry::Assistant { seq, reasoning, text, tool_calls, interrupted, .. } => rsx! {
                    div {
                      key: "{seq}",
                      class: "flex flex-col gap-1.5 rounded-lg border border-border bg-card px-3 py-2 text-xs",
                      if let Some(r) = reasoning {
                        details { class: "rounded bg-muted/50 px-2 py-1 text-[11px] text-muted-foreground",
                          summary { class: "cursor-pointer select-none font-medium",
                            {locale.pick("思考过程", "Reasoning")}
                          }
                          div { class: "mt-1 whitespace-pre-wrap", "{r}" }
                        }
                      }
                      if !text.is_empty() {
                        MarkdownView { content: text.clone() }
                      }
                      for tc in tool_calls.iter() {
                        details {
                          key: "{tc.id}",
                          class: "rounded border border-border/60 bg-muted/30 px-2 py-1 text-[11px]",
                          summary { class: "cursor-pointer select-none font-mono",
                            {locale.pick("调用工具：", "Tool call: ")}
                            "{tc.name}"
                          }
                          pre { class: "mt-1 overflow-x-auto whitespace-pre-wrap font-mono text-[10px]",
                            "{format_arguments_pretty(&tc.arguments)}"
                          }
                        }
                      }
                      if *interrupted {
                        span { class: "text-[10px] text-amber-600 dark:text-amber-400",
                          {locale.pick("已中断", "Interrupted")}
                        }
                      }
                    }
                  },
                  TranscriptEntry::ToolResult { seq, tool_name, is_error, output, .. } => rsx! {
                    details {
                      key: "{seq}",
                      class: if *is_error {
                        "rounded border border-destructive/40 bg-destructive/5 px-2.5 py-1.5 text-[11px]"
                      } else {
                        "rounded border border-border/60 bg-muted/20 px-2.5 py-1.5 text-[11px]"
                      },
                      summary { class: "cursor-pointer select-none font-mono",
                        if *is_error {
                          "{locale.pick(\"工具失败\", \"Tool failed\")} · {tool_name.as_deref().unwrap_or(\"tool\")}"
                        } else {
                          "{locale.pick(\"工具输出\", \"Tool output\")} · {tool_name.as_deref().unwrap_or(\"tool\")}"
                        }
                      }
                      pre { class: "mt-1 max-h-56 overflow-auto whitespace-pre-wrap font-mono text-[10px]",
                        "{output}"
                      }
                    }
                  },
                  TranscriptEntry::WorkflowRun { seq, run } => {
                    let parent_id = child_id_for_nested.clone();
                    let catalog_snapshot = ct.subagent_catalog.clone();
                    rsx! {
                      div { key: "{seq}",
                        WorkflowRunCard {
                          run: run.clone(),
                          on_open_child: move |(cid, clabel): (String, String)| {
                            let mode = catalog_snapshot
                              .iter()
                              .find(|e| e.id == cid)
                              .map(|e| e.mode.clone())
                              .unwrap_or_else(|| "unknown".to_string());
                            target.set(Some(SubagentNavTarget {
                              parent_session_id: parent_id.clone(),
                              child_session_id: cid,
                              mode,
                              label: clabel,
                            }));
                          },
                        }
                      }
                    }
                  }
                  TranscriptEntry::SystemNote { seq, label, detail } => {
                    let (display_label, display_detail) =
                      crate::transcript::format_system_note(label, detail, locale);
                    rsx! {
                      div {
                        key: "{seq}",
                        class: "rounded border border-border/60 bg-muted/30 px-2.5 py-1 text-[11px] text-muted-foreground",
                        span { class: "font-medium text-foreground", "{display_label}" }
                        if !display_detail.is_empty() {
                          span { " · {display_detail}" }
                        }
                      }
                    }
                  }
                  TranscriptEntry::ContextInjection {
                    seq,
                    source_kind,
                    label,
                    ..
                  } => {
                    let title =
                      crate::transcript::format_context_injection_title(source_kind, locale);
                    rsx! {
                      div {
                        key: "{seq}",
                        class: "rounded border border-border/50 bg-muted/20 px-2.5 py-1 text-[11px] text-muted-foreground",
                        span { "{title}" }
                        if let Some(producer_label) = label {
                          span { class: "dsh-mono", " · {producer_label}" }
                        }
                      }
                    }
                  }
                  TranscriptEntry::WorkspaceChanges { seq, turn } => rsx! {
                    div {
                      key: "{seq}",
                      class: "rounded border border-border/60 bg-muted/30 px-2.5 py-1 text-[11px] text-muted-foreground",
                      if locale == Locale::EnUs {
                        "Turn {turn} modified workspace files"
                      } else {
                        "第 {turn} 轮产生了工作区文件改动"
                      }
                    }
                  },
                  TranscriptEntry::Deliverables { seq, files, .. } => rsx! {
                    div {
                      key: "{seq}",
                      class: "rounded border border-border/60 bg-muted/30 px-2.5 py-1 text-[11px] text-muted-foreground",
                      {locale.pick("交付文件：", "Deliverables: ")}
                      "{files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>().join(\", \")}"
                    }
                  },
                }
              }

              if let Some(draft) = &ct.streaming {
                div { class: "flex flex-col gap-1.5 rounded-lg border border-primary/40 bg-card px-3 py-2 text-xs",
                  div { class: "flex items-center gap-1.5 text-[11px] text-primary",
                    Spinner { size: SpinnerSize::Sm }
                    {locale.pick("子代理正在生成...", "Subagent is generating...")}
                  }
                  if !draft.reasoning.is_empty() {
                    div { class: "whitespace-pre-wrap rounded bg-muted/50 px-2 py-1 text-[11px] text-muted-foreground",
                      "{draft.reasoning}"
                    }
                  }
                  if !draft.text.is_empty() {
                    MarkdownView { content: draft.text.clone() }
                  }
                }
              }
            }
          }
        }

        // Composer or read-only banner
        if is_continuable {
          div { class: "flex flex-col gap-2 border-t border-border pt-2",
            Textarea {
              size: TextareaSize::Sm,
              rows: 2,
              value: prompt_text(),
              placeholder: locale.pick(
                "向此可续接子代理发送追问指令...",
                "Send a follow-up instruction to this continuable subagent...",
              ),
              on_value_change: move |val: String| prompt_text.set(val),
            }
            div { class: "flex items-center justify-end gap-2",
              if ct.running {
                Button {
                  variant: ButtonVariant::Outline,
                  size: ButtonSize::Xs,
                  class: "whitespace-nowrap shrink-0",
                  disabled: sending() || prompt_text().trim().is_empty(),
                  onclick: move |_| send_followup(child_id_for_prompt_steer.clone(), PromptMode::Steer),
                  {locale.pick("立即插队 (Steer)", "Steer Now")}
                }
              }
              Button {
                variant: ButtonVariant::Primary,
                size: ButtonSize::Xs,
                class: "whitespace-nowrap shrink-0",
                loading: sending(),
                disabled: prompt_text().trim().is_empty(),
                onclick: move |_| send_followup(child_id_for_prompt_queue.clone(), PromptMode::Queue),
                {locale.pick("发送追问", "Send Follow-up")}
              }
            }
          }
        } else {
          div { class: "rounded-md border border-border bg-muted/40 px-3 py-2 text-xs text-muted-foreground",
            if effective_mode == "one-shot" {
              {locale.pick(
                "此子代理为单次执行模式（one-shot），仅支持只读回放。",
                "This subagent is one-shot and only supports read-only replay.",
              )}
            } else {
              {locale.pick(
                "当前子代理模式不支持直接续接输入，仅支持只读查看。",
                "This subagent mode does not accept follow-up prompts (read-only view).",
              )}
            }
          }
        }
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn orders_team_tasks_in_progress_then_pending_then_latest_completed() {
    let make = |id: &str, status: &str| TeamTaskView {
      id: id.to_string(),
      revision: 1,
      subject: id.to_string(),
      description: String::new(),
      status: status.to_string(),
      blocked_by: vec![],
      write_scopes: vec![],
      owner_id: None,
      owner_name: None,
      ready: status == "pending",
      write_scope_warnings: vec![],
    };
    let tasks = vec![
      make("task-1", "completed"),
      make("task-2", "pending"),
      make("task-3", "deleted"),
      make("task-4", "in_progress"),
      make("task-5", "completed"),
      make("task-6", "pending"),
    ];
    let ordered = ordered_team_tasks(&tasks);
    let ids: Vec<&str> = ordered.iter().map(|t| t.id.as_str()).collect();
    assert_eq!(ids, vec!["task-4", "task-2", "task-6", "task-5", "task-1"]);
  }
}
