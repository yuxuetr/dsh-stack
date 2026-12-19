//! Global interactive modal dialogs for forwarded `$events` waterfalls:
//! `approval/request` and `user-questions/request`.

use std::collections::HashMap;

use dioxus::prelude::*;
use dioxus_shadcn::{
  Alert, AlertDescription, AlertStyle, AlertVariant, Badge, BadgeSize, BadgeStyle, BadgeVariant,
  Button, ButtonSize, ButtonVariant, Dialog, DialogContent, DialogDescription, DialogOverlay,
  DialogTitle, InputSize, Separator,
};
use crate::ime_input::Input;
use dsh_client_rs::{
  ApprovalOutcome, AskUserQuestionAnswer, AskUserQuestionAnswerItem, AskUserQuestionItem,
};

use crate::i18n::{CopyKey, Locale};
use crate::state::{AppState, BannerKind, PendingApproval, PendingQuestions};

fn pick_approval_reason(approval: &PendingApproval, locale: Locale) -> String {
  if let Some(map) = &approval.payload.display_reason {
    let keys: [&str; 3] = match locale {
      Locale::ZhCn => ["zh-CN", "zh", "en"],
      Locale::EnUs => ["en-US", "en", "zh-CN"],
    };
    for key in keys {
      if let Some(val) = map.get(key)
        && !val.trim().is_empty()
      {
        return val.clone();
      }
    }
    if let Some(first) = map.values().find(|v| !v.trim().is_empty()) {
      return first.clone();
    }
  }
  let fallback = match locale {
    Locale::ZhCn => "Agent 请求执行受保护工具操作，请确认是否放行。",
    Locale::EnUs => "The remote Agent requested permission to run a protected tool.",
  };
  approval
    .payload
    .reason
    .clone()
    .filter(|r| !r.trim().is_empty())
    .unwrap_or_else(|| fallback.to_string())
}

/// Global modal host rendering the top pending approval or user-question waterfall.
#[component]
pub fn InteractionModals() -> Element {
  let state = use_context::<AppState>();
  let snap = state.snapshot.read();
  let top_approval = snap.pending_approvals.first().cloned();
  let top_questions = snap.pending_questions.first().cloned();
  let approval_count = snap.pending_approvals.len();
  let question_count = snap.pending_questions.len();
  drop(snap);

  if let Some(approval) = top_approval {
    return rsx! {
      ApprovalDialog {
        key: "{approval.event_id}",
        approval,
        queue_len: approval_count,
      }
    };
  }

  if let Some(questions) = top_questions {
    return rsx! {
      QuestionsDialog {
        key: "{questions.event_id}",
        pending: questions,
        queue_len: question_count,
      }
    };
  }

  rsx! {}
}

#[component]
fn ApprovalDialog(approval: PendingApproval, queue_len: usize) -> Element {
  let state = use_context::<AppState>();
  let locale = (state.locale)();
  let is_en = locale == Locale::EnUs;
  let mut submitting = use_signal(|| false);
  let mut error_msg = use_signal(|| None::<String>);

  let reason = pick_approval_reason(&approval, locale);
  let client_id = approval.client_id.clone();
  let event_id = approval.event_id.clone();

  let respond = move |outcome: ApprovalOutcome| {
    let cid = client_id.clone();
    let eid = event_id.clone();
    submitting.set(true);
    error_msg.set(None);
    spawn(async move {
      let loc = *state.locale.peek();
      let Some(client) = state.client.peek().clone() else {
        submitting.set(false);
        error_msg.set(Some(
          loc
            .pick("当前未连接到服务器", "Not connected to server")
            .to_string(),
        ));
        return;
      };
      match client.answer_approval(cid, eid.clone(), outcome).await {
        Ok(()) => {
          let mut snap = state.snapshot;
          snap.write().pending_approvals.retain(|p| p.event_id != eid);
          submitting.set(false);
        }
        Err(err) => {
          submitting.set(false);
          let msg = if loc == Locale::EnUs {
            format!("Failed to submit approval decision: {err}")
          } else {
            format!("提交审批结果失败：{err}")
          };
          error_msg.set(Some(msg));
        }
      }
    });
  };

  let mut respond_allow = respond.clone();
  let mut respond_reject = respond.clone();
  let mut respond_cancel = respond;

  rsx! {
    Dialog { open: Some(true),
      DialogOverlay {}
      DialogContent { class: "w-[calc(100vw-1rem)] max-w-lg max-h-[88dvh] overflow-y-auto p-4 sm:p-6",
        div { class: "flex items-center justify-between gap-2",
          DialogTitle { "{locale.t(CopyKey::ModalApprovalTitle)}" }
          if queue_len > 1 {
            Badge {
              variant: BadgeVariant::Warning,
              style: BadgeStyle::Soft,
              size: BadgeSize::Xs,
              pill: true,
              if is_en { "{queue_len} pending" } else { "待处理 {queue_len}" }
            }
          }
        }
        DialogDescription {
          if is_en {
            "The remote Agent is waiting for your confirmation (session: {approval.agent_id})."
          } else {
            "远端 Agent 正在等待你的确认（会话：{approval.agent_id}）。"
          }
        }

        div { class: "space-y-3 py-2",
          div { class: "flex flex-wrap items-center gap-2",
            Badge {
              variant: BadgeVariant::Default,
              style: BadgeStyle::Soft,
              size: BadgeSize::Sm,
              class: "dsh-mono",
              "{approval.payload.tool_name}"
            }
            if let Some(call_id) = &approval.payload.call_id {
              span { class: "text-xs text-muted-foreground dsh-mono", "call: {call_id}" }
            }
          }

          div { class: "rounded-md border border-border bg-muted/40 p-3 text-sm text-foreground dsh-pre",
            "{reason}"
          }

          if let Some(err) = error_msg.read().clone() {
            Alert { variant: AlertVariant::Destructive, style: AlertStyle::Soft, class: "p-2.5",
              AlertDescription { class: "text-xs", "{err}" }
            }
          }
        }

        div { class: "flex flex-col-reverse gap-2 pt-2 sm:flex-row sm:flex-wrap sm:items-center sm:justify-end",
          Button {
            variant: ButtonVariant::Ghost,
            size: ButtonSize::Sm,
            class: "min-h-[44px] w-full sm:min-h-0 sm:w-auto",
            disabled: submitting(),
            onclick: move |_| respond_cancel(ApprovalOutcome::Cancelled),
            if is_en { "Cancel Turn" } else { "取消本次轮次" }
          }
          Button {
            variant: ButtonVariant::Destructive,
            size: ButtonSize::Sm,
            class: "min-h-[44px] w-full sm:min-h-0 sm:w-auto",
            disabled: submitting(),
            onclick: move |_| respond_reject(ApprovalOutcome::Rejected),
            "{locale.t(CopyKey::ModalApprovalReject)}"
          }
          Button {
            variant: ButtonVariant::Primary,
            size: ButtonSize::Sm,
            class: "min-h-[44px] w-full sm:min-h-0 sm:w-auto",
            loading: submitting(),
            onclick: move |_| respond_allow(ApprovalOutcome::AllowedOnce),
            "{locale.t(CopyKey::ModalApprovalAllowOnce)}"
          }
        }
      }
    }
  }
}

#[component]
fn QuestionsDialog(pending: PendingQuestions, queue_len: usize) -> Element {
  let state = use_context::<AppState>();
  let locale = (state.locale)();
  let is_en = locale == Locale::EnUs;
  let mut selected_map = use_signal(HashMap::<String, Vec<String>>::new);
  let mut custom_map = use_signal(HashMap::<String, String>::new);
  let mut submitting = use_signal(|| false);
  let mut error_msg = use_signal(|| None::<String>);

  let questions = pending.payload.questions.clone();
  let client_id_submit = pending.client_id.clone();
  let event_id_submit = pending.event_id.clone();
  let questions_for_submit = questions.clone();

  let client_id_delegate = pending.client_id.clone();
  let event_id_delegate = pending.event_id.clone();

  rsx! {
    Dialog { open: Some(true),
      DialogOverlay {}
      DialogContent { class: "w-[calc(100vw-1rem)] max-w-xl max-h-[88dvh] overflow-y-auto p-4 sm:p-6",
        div { class: "flex items-center justify-between gap-2",
          DialogTitle { "{locale.t(CopyKey::ModalQuestionsTitle)}" }
          if queue_len > 1 {
            Badge {
              variant: BadgeVariant::Info,
              style: BadgeStyle::Soft,
              size: BadgeSize::Xs,
              pill: true,
              if is_en { "{queue_len} pending" } else { "待回复 {queue_len}" }
            }
          }
        }
        DialogDescription {
          if is_en {
            "Please answer the following questions to continue (session: {pending.agent_id})."
          } else {
            "请回答以下问题后提交（会话：{pending.agent_id}）。"
          }
        }

        div { class: "space-y-4 py-2",
          for (idx, q) in questions.iter().enumerate() {
            {
              let q_id = q.id.clone();
              let is_multi = q.multi_select.unwrap_or(false);
              let current_selected = selected_map
                .read()
                .get(&q_id)
                .cloned()
                .unwrap_or_default();
              let current_custom = custom_map
                .read()
                .get(&q_id)
                .cloned()
                .unwrap_or_default();
              let q_id_custom = q_id.clone();

              rsx! {
                div { key: "{q.id}", class: "space-y-2 rounded-md border border-border bg-card p-3",
                  div { class: "flex items-center justify-between gap-2",
                    div { class: "text-sm font-medium text-foreground",
                      if let Some(header) = &q.header {
                        span { class: "mr-1.5 text-xs text-muted-foreground", "[{header}]" }
                      }
                      "{idx + 1}. {q.question}"
                    }
                    if is_multi {
                      Badge { variant: BadgeVariant::Secondary, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                        if is_en { "Multi-select" } else { "可多选" }
                      }
                    }
                  }
                  if let Some(detail) = &q.detail
                    && !detail.trim().is_empty()
                  {
                    p { class: "text-xs text-muted-foreground dsh-pre", "{detail}" }
                  }

                  if let Some(options) = &q.options
                    && !options.is_empty()
                  {
                    div { class: "grid gap-1.5 pt-1",
                      for opt in options.iter() {
                        {
                          let opt_label = opt.label.clone();
                          let q_id_opt = q_id.clone();
                          let is_checked = current_selected.contains(&opt_label);
                          let row_cls = if is_checked {
                            "flex min-h-[44px] sm:min-h-0 flex-col items-start justify-center gap-0.5 rounded-md border border-primary bg-primary/10 px-3 py-2 text-left text-xs transition-colors"
                          } else {
                            "flex min-h-[44px] sm:min-h-0 flex-col items-start justify-center gap-0.5 rounded-md border border-border bg-background px-3 py-2 text-left text-xs hover:bg-accent transition-colors"
                          };
                          rsx! {
                            button {
                              key: "{opt.label}",
                              r#type: "button",
                              class: "{row_cls}",
                              onclick: move |_| {
                                let mut map = selected_map.write();
                                let entry = map.entry(q_id_opt.clone()).or_default();
                                if is_multi {
                                  if let Some(pos) = entry.iter().position(|v| v == &opt_label) {
                                    entry.remove(pos);
                                  } else {
                                    entry.push(opt_label.clone());
                                  }
                                } else {
                                  entry.clear();
                                  entry.push(opt_label.clone());
                                }
                              },
                              span { class: "font-medium text-foreground",
                                if is_checked { "✓ " } else { "" }
                                "{opt.label}"
                              }
                              if let Some(desc) = &opt.description
                                && !desc.trim().is_empty()
                              {
                                span { class: "text-muted-foreground", "{desc}" }
                              }
                            }
                          }
                        }
                      }
                    }
                  }

                  div { class: "pt-1",
                    Input {
                      size: InputSize::Sm,
                      placeholder: locale.pick("补充自定义回答（可选）...", "Add a custom answer (optional)..."),
                      value: current_custom,
                      on_value_change: move |val: String| {
                        custom_map.write().insert(q_id_custom.clone(), val);
                      },
                    }
                  }
                }
              }
            }
          }

          if let Some(err) = error_msg.read().clone() {
            Alert { variant: AlertVariant::Destructive, style: AlertStyle::Soft, class: "p-2.5",
              AlertDescription { class: "text-xs", "{err}" }
            }
          }
        }

        Separator {}

        div { class: "flex flex-col-reverse gap-2 pt-2 sm:flex-row sm:flex-wrap sm:items-center sm:justify-end",
          Button {
            variant: ButtonVariant::Ghost,
            size: ButtonSize::Sm,
            class: "min-h-[44px] w-full sm:min-h-0 sm:w-auto",
            disabled: submitting(),
            onclick: move |_| {
              let cid = client_id_delegate.clone();
              let eid = event_id_delegate.clone();
              submitting.set(true);
              spawn(async move {
                if let Some(client) = state.client.peek().clone() {
                  let _ = client.delegate_remote_event(cid, eid.clone()).await;
                }
                let mut snap = state.snapshot;
                snap.write().pending_questions.retain(|p| p.event_id != eid);
                submitting.set(false);
              });
            },
            if is_en { "Skip / Delegate" } else { "跳过 / 委派" }
          }
          Button {
            variant: ButtonVariant::Primary,
            size: ButtonSize::Sm,
            class: "min-h-[44px] w-full sm:min-h-0 sm:w-auto",
            loading: submitting(),
            onclick: move |_| {
              let cid = client_id_submit.clone();
              let eid = event_id_submit.clone();
              let answer = build_question_answer(
                &questions_for_submit,
                &selected_map.read(),
                &custom_map.read(),
              );
              submitting.set(true);
              error_msg.set(None);
              spawn(async move {
                let loc = *state.locale.peek();
                let Some(client) = state.client.peek().clone() else {
                  submitting.set(false);
                  error_msg.set(Some(
                    loc
                      .pick("当前未连接到服务器", "Not connected to server")
                      .to_string(),
                  ));
                  return;
                };
                match client.answer_user_questions(cid, eid.clone(), &answer).await {
                  Ok(()) => {
                    let mut snap = state.snapshot;
                    snap.write().pending_questions.retain(|p| p.event_id != eid);
                    submitting.set(false);
                    state.notify(
                      BannerKind::Success,
                      loc.pick("已提交回答", "Answers submitted"),
                    );
                  }
                  Err(err) => {
                    submitting.set(false);
                    let msg = if loc == Locale::EnUs {
                      format!("Failed to submit answers: {err}")
                    } else {
                      format!("提交回答失败：{err}")
                    };
                    error_msg.set(Some(msg));
                  }
                }
              });
            },
            if is_en { "Submit Answers" } else { "提交回答" }
          }
        }
      }
    }
  }
}

fn build_question_answer(
  questions: &[AskUserQuestionItem],
  selected: &HashMap<String, Vec<String>>,
  custom: &HashMap<String, String>,
) -> AskUserQuestionAnswer {
  let answers = questions
    .iter()
    .map(|q| {
      let chosen = selected.get(&q.id).cloned().unwrap_or_default();
      let custom_text = custom
        .get(&q.id)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
      AskUserQuestionAnswerItem {
        id: q.id.clone(),
        selected: chosen,
        custom: custom_text,
      }
    })
    .collect();
  AskUserQuestionAnswer { answers }
}
