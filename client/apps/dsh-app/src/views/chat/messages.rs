//! Conversation transcript entries, streaming draft, tool/diff/deliverable cards,
//! plan mode banner, and goal status bar.

use std::rc::Rc;

use dioxus::prelude::*;
use dioxus_shadcn::{
  Badge, BadgeSize, BadgeStyle, BadgeVariant, Button, ButtonSize, ButtonVariant, Card, CardContent,
  Collapsible, CollapsibleContent, CollapsibleTrigger, Message, MessageAlign, MessageAvatar,
  MessageContent, MessageFooter, MessageHeader, Spinner, SpinnerSize,
};
use dsh_client_rs::{
  CommandResult, CotTranslationRequest, CotTranslationSnapshot, GoalProjection, GoalRef,
  MessageFeedbackItem, PlanModeProjection, PresentedFile, SessionAutoResumeDecision,
  SessionAutoResumePreviousRun, SessionAutoResumeStatus, SessionAutoResumeView,
  WorkspaceChangesSummary, WorkspaceFileDiff,
};

use crate::clipboard;
use crate::composer;
use crate::i18n::{CopyKey, Locale};
use crate::markdown::MarkdownView;
use crate::state::{AppState, BannerKind};
use crate::transcript::{
  StreamingDraft, TimelineProjectionView, TimelineTaskView, ToolCallView, TranscriptEntry,
  format_arguments_pretty,
};
use crate::views::chat::composer::QuoteSourceKind;
use crate::views::subagents::WorkflowRunCard;

#[component]
pub(crate) fn TranscriptEntryRow(
  session_id: String,
  entry: TranscriptEntry,
  #[props(default)] feedback: Option<MessageFeedbackItem>,
  #[props(default = false)] highlighted: bool,
  #[props(default = false)] scroll_into_view: bool,
  #[props(default)] on_scrolled_into_view: Option<EventHandler<()>>,
  #[props(default = false)] can_rewind: bool,
  #[props(default)] on_rewind: Option<EventHandler<(String, String)>>,
  #[props(default)] on_quote: Option<EventHandler<(QuoteSourceKind, Option<String>, String)>>,
  on_open_file: EventHandler<String>,
  on_open_diff: EventHandler<(u64, usize, String)>,
  on_open_subagent: EventHandler<(String, String)>,
  on_rate_message: EventHandler<(String, String, Option<MessageFeedbackItem>)>,
  on_edit_feedback_note: EventHandler<(String, String, Option<MessageFeedbackItem>)>,
) -> Element {
  let locale = try_use_context::<AppState>()
    .map(|s| (s.locale)())
    .unwrap_or(Locale::ZhCn);
  let mut copied_md = use_signal(|| false);
  let mut row_el = use_signal(|| None::<Rc<MountedData>>);

  use_effect(use_reactive(&scroll_into_view, move |should_scroll| {
    if !should_scroll {
      return;
    }
    if let Some(el) = row_el.peek().clone() {
      spawn(async move {
        let _ = el
          .scroll_to_with_options(ScrollToOptions {
            behavior: ScrollBehavior::Smooth,
            vertical: ScrollLogicalPosition::Center,
            horizontal: ScrollLogicalPosition::Nearest,
          })
          .await;
        if let Some(cb) = on_scrolled_into_view {
          cb.call(());
        }
      });
    }
  }));
  let body = match entry {
    TranscriptEntry::User {
      message_id,
      text,
      attachments,
      ..
    } => {
      let rewind_cb = if can_rewind
        && let Some(mid) = message_id
        && let Some(handler) = on_rewind
      {
        let text_for_rewind = text.clone();
        Some(EventHandler::new(move |()| {
          handler.call((mid.clone(), text_for_rewind.clone()));
        }))
      } else {
        None
      };
      let quote_user_cb = on_quote.map(|handler| {
        let raw_q = text.clone();
        EventHandler::new(move |()| {
          handler.call((QuoteSourceKind::UserMessage, None, raw_q.clone()));
        })
      });
      rsx! {
        UserMessageBubble {
          text,
          attachments,
          can_rewind: rewind_cb.is_some(),
          on_rewind: rewind_cb,
          on_quote: quote_user_cb,
        }
      }
    }
    TranscriptEntry::Assistant {
      message_id,
      reasoning,
      text,
      tool_calls,
      usage,
      interrupted,
      ..
    } => {
      let current_rating = feedback.as_ref().map(|f| f.rating.as_str());
      let current_note = feedback.as_ref().and_then(|f| f.note.clone());
      rsx! {
      Message { align: MessageAlign::Start,
        MessageAvatar { class: "bg-secondary text-secondary-foreground font-semibold", "AI" }
        MessageContent { align: MessageAlign::Start, class: "w-full",
          MessageHeader {
            span { "DeepSeek Agent" }
            if interrupted {
              Badge {
                variant: BadgeVariant::Warning,
                style: BadgeStyle::Soft,
                size: BadgeSize::Xs,
                class: "whitespace-nowrap shrink-0",
                if locale == Locale::EnUs { "Aborted" } else { "已中止" }
              }
            }
          }

          div { class: "w-full space-y-2.5",
            if let Some(reason) = reasoning
              && !reason.trim().is_empty()
            {
              ReasoningCollapsible {
                session_id: session_id.clone(),
                reasoning: reason,
              }
            }

            if !text.trim().is_empty() {
              div { class: "rounded-lg border border-border bg-card px-4 py-3 text-sm text-foreground",
                MarkdownView {
                  content: text.clone(),
                  on_quote_code: on_quote.map(|handler| {
                    EventHandler::new(move |(lang, code): (Option<String>, String)| {
                      handler.call((QuoteSourceKind::CodeBlock, lang, code));
                    })
                  }),
                }
              }
            }

            for tc in tool_calls {
              ToolCallCard { key: "{tc.id}", tool_call: tc }
            }
          }

          if usage.is_some() || message_id.is_some() || !text.trim().is_empty() {
            MessageFooter { class: "flex flex-wrap items-center justify-between gap-2 text-[11px]",
              div { class: "flex items-center gap-2 dsh-mono",
                if let Some(u) = usage {
                  span { "in {u.input_tokens} / out {u.output_tokens}" }
                  if let Some(cache) = u.cache_read_tokens
                    && cache > 0
                  {
                    span { "cache {cache}" }
                  }
                }
              }
              {
                let has_text_for_copy = !text.trim().is_empty();
                let raw_md_copy = text.clone();
                let raw_md_quote = text.clone();
                rsx! {
                  if has_text_for_copy {
                    div { class: "flex items-center gap-1.5",
                      if let Some(quote_handler) = on_quote {
                        button {
                          r#type: "button",
                          title: locale.pick("引用此助手回复", "Quote this assistant reply"),
                          class: "rounded px-1.5 py-0.5 whitespace-nowrap shrink-0 text-muted-foreground hover:bg-accent hover:text-foreground",
                          onclick: move |_| {
                            quote_handler.call((
                              QuoteSourceKind::AssistantMessage,
                              None,
                              raw_md_quote.clone(),
                            ));
                          },
                          {locale.pick("引用回复", "Quote")}
                        }
                      }
                      button {
                        r#type: "button",
                        title: locale.pick("复制原始 Markdown", "Copy raw Markdown"),
                        class: "rounded px-1.5 py-0.5 whitespace-nowrap shrink-0 text-muted-foreground hover:bg-accent hover:text-foreground",
                        onclick: move |_| {
                          let payload = raw_md_copy.clone();
                          spawn(async move {
                            if clipboard::copy_text(payload).await.is_ok() {
                              copied_md.set(true);
                            }
                          });
                        },
                        if copied_md() {
                          if locale == Locale::EnUs { "✓ Copied MD" } else { "✓ 已复制 MD" }
                        } else if locale == Locale::EnUs {
                          "Copy Markdown"
                        } else {
                          "复制 Markdown"
                        }
                      }
                    }
                  }
                }
              }
              if let Some(mid) = message_id {
                {
                  let mid_up = mid.clone();
                  let mid_down = mid.clone();
                  let mid_note = mid;
                  let fb_up = feedback.clone();
                  let fb_down = feedback.clone();
                  let fb_note = feedback.clone();
                  let is_up = current_rating == Some("positive");
                  let is_down = current_rating == Some("negative");
                  let up_cls = if is_up {
                    "rounded border border-primary/50 bg-primary/15 px-1.5 py-0.5 text-foreground"
                  } else {
                    "rounded border border-transparent px-1.5 py-0.5 text-muted-foreground hover:bg-accent hover:text-foreground"
                  };
                  let down_cls = if is_down {
                    "rounded border border-destructive/50 bg-destructive/15 px-1.5 py-0.5 text-destructive"
                  } else {
                    "rounded border border-transparent px-1.5 py-0.5 text-muted-foreground hover:bg-accent hover:text-foreground"
                  };
                  let default_note_rating = current_rating.unwrap_or("positive").to_string();
                  rsx! {
                    div { class: "flex items-center gap-1",
                      button {
                        r#type: "button",
                        title: if is_up {
                          locale.pick("取消点赞", "Remove upvote")
                        } else {
                          locale.pick("点赞回答", "Upvote response")
                        },
                        "aria-label": if is_up {
                          locale.pick("取消点赞", "Remove upvote")
                        } else {
                          locale.pick("点赞回答", "Upvote response")
                        },
                        class: "{up_cls}",
                        onclick: move |_| {
                          on_rate_message.call((mid_up.clone(), "positive".to_string(), fb_up.clone()));
                        },
                        "👍"
                      }
                      button {
                        r#type: "button",
                        title: if is_down {
                          locale.pick("取消点踩", "Remove downvote")
                        } else {
                          locale.pick("反馈问题", "Report issue")
                        },
                        "aria-label": if is_down {
                          locale.pick("取消点踩", "Remove downvote")
                        } else {
                          locale.pick("反馈问题", "Report issue")
                        },
                        class: "{down_cls}",
                        onclick: move |_| {
                          on_rate_message.call((mid_down.clone(), "negative".to_string(), fb_down.clone()));
                        },
                        "👎"
                      }
                      button {
                        r#type: "button",
                        title: locale.pick("添加或修改反馈备注", "Add or edit feedback note"),
                        class: "rounded px-1.5 py-0.5 whitespace-nowrap shrink-0 text-muted-foreground hover:bg-accent hover:text-foreground",
                        onclick: move |_| {
                          on_edit_feedback_note.call((mid_note.clone(), default_note_rating.clone(), fb_note.clone()));
                        },
                        if current_note.is_some() {
                          if locale == Locale::EnUs { "Note ✓" } else { "备注✓" }
                        } else if locale == Locale::EnUs {
                          "Note"
                        } else {
                          "备注"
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
    },
    TranscriptEntry::ToolResult {
      tool_call_id,
      tool_name,
      is_error,
      output,
      ..
    } => {
      let line_count = output.lines().count();
      let default_open = is_error || line_count <= 8;
      let label = tool_name.unwrap_or_else(|| "tool".to_string());
      let border_cls = if is_error {
        "rounded-md border border-destructive/40 bg-destructive/5 px-3 py-2"
      } else {
        "rounded-md border border-border bg-muted/25 px-3 py-2"
      };
      let badge_text = if is_error {
        locale.pick("工具报错", "Tool Error")
      } else {
        locale.pick("工具输出", "Tool Output")
      };
      rsx! {
        div { class: "pl-11",
          Collapsible { default_open, class: "{border_cls}",
            CollapsibleTrigger { class: "w-full text-xs",
              div { class: "flex items-center gap-2 min-w-0",
                Badge {
                  variant: if is_error { BadgeVariant::Destructive } else { BadgeVariant::Success },
                  style: BadgeStyle::Soft,
                  size: BadgeSize::Xs,
                  class: "whitespace-nowrap shrink-0",
                  "{badge_text}"
                }
                span { class: "truncate dsh-mono font-medium text-foreground", "{label}" }
                span { class: "hidden truncate dsh-mono text-[10px] text-muted-foreground sm:inline", "{tool_call_id}" }
              }
              span { class: "shrink-0 whitespace-nowrap text-[11px] text-muted-foreground",
                if locale == Locale::EnUs { "{line_count} lines" } else { "{line_count} 行" }
              }
            }
            CollapsibleContent { class: "pt-2",
              pre { class: "max-h-72 overflow-auto rounded bg-background/80 p-2.5 dsh-mono text-xs text-foreground whitespace-pre-wrap break-words",
                if output.trim().is_empty() {
                  if locale == Locale::EnUs { "(No output)" } else { "(无输出)" }
                } else {
                  "{output}"
                }
              }
            }
          }
        }
      }
    }
    TranscriptEntry::SystemNote { label, detail, .. } => {
      let (display_label, display_detail) =
        crate::transcript::format_system_note(&label, &detail, locale);
      let badge_variant = match label.as_str() {
        "turn/error" => BadgeVariant::Destructive,
        "turn/blocked" | "turn/max-tokens" | "turn/interrupted" => BadgeVariant::Warning,
        _ => BadgeVariant::Outline,
      };
      let badge_style = match label.as_str() {
        "turn/error" | "turn/blocked" | "turn/max-tokens" | "turn/interrupted" => BadgeStyle::Soft,
        _ => BadgeStyle::Outline,
      };
      rsx! {
        div { class: "flex flex-wrap items-center justify-center gap-2 py-1 text-xs text-muted-foreground",
          Badge { variant: badge_variant, style: badge_style, size: BadgeSize::Xs,
            "{display_label}"
          }
          if !display_detail.is_empty() {
            span { class: "max-w-lg text-center break-words", "{display_detail}" }
          }
        }
      }
    }
    TranscriptEntry::ContextInjection {
      source_kind,
      label,
      text,
      ..
    } => {
      let title = crate::transcript::format_context_injection_title(&source_kind, locale);
      let line_count = text.lines().count().max(1);
      rsx! {
        div { class: "pl-11",
          Collapsible {
            default_open: false,
            class: "rounded-md border border-border/60 bg-muted/20 px-3 py-1.5",
            CollapsibleTrigger { class: "w-full text-xs",
              div { class: "flex items-center gap-2 min-w-0",
                Badge {
                  variant: BadgeVariant::Outline,
                  style: BadgeStyle::Outline,
                  size: BadgeSize::Xs,
                  class: "whitespace-nowrap shrink-0 text-muted-foreground",
                  "{title}"
                }
                if let Some(producer_label) = label {
                  span { class: "truncate dsh-mono text-[11px] text-muted-foreground",
                    "{producer_label}"
                  }
                }
              }
              span { class: "shrink-0 whitespace-nowrap text-[11px] text-muted-foreground",
                if locale == Locale::EnUs { "{line_count} lines" } else { "{line_count} 行" }
              }
            }
            CollapsibleContent { class: "pt-2",
              pre { class: "max-h-72 overflow-auto rounded bg-background/80 p-2.5 dsh-mono text-xs text-muted-foreground whitespace-pre-wrap break-words",
                "{text}"
              }
            }
          }
        }
      }
    }
    TranscriptEntry::WorkspaceChanges { seq, turn } => rsx! {
      WorkspaceChangesCard {
        session_id,
        seq,
        turn,
        on_open_file,
        on_open_diff,
      }
    },
    TranscriptEntry::Deliverables { turn, files, .. } => rsx! {
      DeliverablesCard {
        turn,
        files,
        on_open_file,
      }
    },
    TranscriptEntry::WorkflowRun { run, .. } => rsx! {
      WorkflowRunCard {
        run,
        on_open_child: on_open_subagent,
      }
    },
  };
  let wrapper_cls = if highlighted {
    "rounded-lg ring-2 ring-primary/60 bg-primary/5 p-1 -m-1 transition-all"
  } else {
    ""
  };
  rsx! {
    div {
      class: "{wrapper_cls}",
      onmounted: move |evt: MountedEvent| {
        let data = evt.data();
        row_el.set(Some(data.clone()));
        if scroll_into_view {
          spawn(async move {
            let _ = data
              .scroll_to_with_options(ScrollToOptions {
                behavior: ScrollBehavior::Smooth,
                vertical: ScrollLogicalPosition::Center,
                horizontal: ScrollLogicalPosition::Nearest,
              })
              .await;
            if let Some(cb) = on_scrolled_into_view {
              cb.call(());
            }
          });
        }
      },
      {body}
    }
  }
}

#[component]
pub(super) fn ToolCallCard(tool_call: ToolCallView) -> Element {
  let locale = try_use_context::<AppState>()
    .map(|s| (s.locale)())
    .unwrap_or(Locale::ZhCn);
  let formatted = format_arguments_pretty(&tool_call.arguments);
  rsx! {
    Card { class: "shadow-none bg-muted/25",
      CardContent { class: "p-3",
        Collapsible { default_open: formatted.lines().count() <= 6,
          CollapsibleTrigger { class: "w-full text-xs",
            div { class: "flex items-center gap-2 min-w-0",
              Badge {
                variant: BadgeVariant::Info,
                style: BadgeStyle::Soft,
                size: BadgeSize::Xs,
                class: "whitespace-nowrap shrink-0",
                if locale == Locale::EnUs { "Tool Call" } else { "调用工具" }
              }
              span { class: "truncate dsh-mono font-semibold text-foreground", "{tool_call.name}" }
              span { class: "hidden truncate dsh-mono text-[10px] text-muted-foreground sm:inline", "{tool_call.id}" }
            }
            span { class: "shrink-0 whitespace-nowrap text-[11px] text-muted-foreground",
              if locale == Locale::EnUs { "Args" } else { "参数" }
            }
          }
          CollapsibleContent { class: "pt-2",
            pre { class: "max-h-60 overflow-auto rounded bg-background/90 p-2.5 dsh-mono text-xs text-foreground whitespace-pre-wrap break-words",
              "{formatted}"
            }
          }
        }
      }
    }
  }
}

/// Isolated reactive host for the live streaming assistant draft so token deltas
/// only re-render this leaf card instead of cloning/diffing the full transcript.
#[component]
pub(super) fn StreamingDraftHost(streaming: Signal<Option<StreamingDraft>>) -> Element {
  let maybe_draft = streaming.read().clone();
  match maybe_draft {
    Some(draft) => rsx! { StreamingDraftCard { draft } },
    None => rsx! {},
  }
}

#[component]
pub(super) fn StreamingDraftCard(draft: StreamingDraft) -> Element {
  let locale = try_use_context::<AppState>()
    .map(|s| (s.locale)())
    .unwrap_or(Locale::ZhCn);
  rsx! {
    Message { align: MessageAlign::Start,
      MessageAvatar { class: "bg-primary/15 text-primary font-semibold", "AI" }
      MessageContent { align: MessageAlign::Start, class: "w-full",
        MessageHeader {
          Spinner { size: SpinnerSize::Sm, class: "text-primary" }
          span {
            if locale == Locale::EnUs {
              "Generating · Turn {draft.turn} / Step {draft.step}"
            } else {
              "正在生成 · Turn {draft.turn} / Step {draft.step}"
            }
          }
        }
        div { class: "w-full space-y-2.5",
          if !draft.reasoning.is_empty() {
            div { class: "rounded-md border-l-2 border-primary/50 bg-muted/40 px-3 py-2 text-xs text-muted-foreground dsh-pre leading-relaxed",
              "{draft.reasoning}"
            }
          }
          if !draft.text.is_empty() {
            div { class: "rounded-lg border border-primary/30 bg-card px-4 py-3 text-sm text-foreground",
              MarkdownView { content: draft.text, streaming: true }
            }
          }
          for tc in draft.tool_calls {
            ToolCallCard { key: "{tc.id}", tool_call: tc }
          }
        }
      }
    }
  }
}


#[component]
pub fn UserMessageBubble(
  text: String,
  attachments: Vec<String>,
  #[props(default = false)] can_rewind: bool,
  #[props(default)] on_rewind: Option<EventHandler<()>>,
  #[props(default)] on_quote: Option<EventHandler<()>>,
) -> Element {
  let locale = try_use_context::<AppState>()
    .map(|s| (s.locale)())
    .unwrap_or(Locale::ZhCn);
  let mut revealed = use_signal(|| false);
  let mut copied = use_signal(|| false);
  let raw_for_copy = text.clone();
  let masked = composer::mask_secrets(&text);
  let has_secrets = masked.redaction_count > 0;
  let displayed = if has_secrets && !revealed() {
    masked.masked
  } else {
    text
  };

  rsx! {
    Message { align: MessageAlign::End,
      MessageAvatar { class: "bg-primary text-primary-foreground",
        if locale == Locale::EnUs { "Me" } else { "我" }
      }
      MessageContent { align: MessageAlign::End,
        MessageHeader {
          if locale == Locale::EnUs { "User" } else { "用户" }
        }
        div { class: "max-w-[90%] rounded-lg border border-primary/25 bg-primary/10 px-3.5 py-2.5 text-sm text-foreground space-y-2",
          if !attachments.is_empty() {
            div { class: "flex flex-wrap gap-1.5",
              for att in attachments {
                Badge { variant: BadgeVariant::Secondary, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                  "📎 {att}"
                }
              }
            }
          }
          if !displayed.is_empty() {
            div { class: "dsh-pre leading-relaxed", "{displayed}" }
          }
          if has_secrets {
            div { class: "flex items-center justify-between gap-2 border-t border-primary/15 pt-1.5 text-[11px] text-muted-foreground",
              span {
                if locale == Locale::EnUs {
                  "🔒 Masked {masked.redaction_count} sensitive secret(s)"
                } else {
                  "🔒 已遮挡 {masked.redaction_count} 处敏感凭证"
                }
              }
              button {
                r#type: "button",
                class: "whitespace-nowrap shrink-0 font-medium text-foreground underline-offset-2 hover:underline",
                onclick: move |_| revealed.set(!revealed()),
                if revealed() {
                  if locale == Locale::EnUs { "Mask Again" } else { "恢复遮挡" }
                } else if locale == Locale::EnUs {
                  "Reveal"
                } else {
                  "显示原文"
                }
              }
            }
          }
        }
        MessageFooter { class: "justify-end gap-2",
          if !raw_for_copy.trim().is_empty()
            && let Some(quote_handler) = on_quote
          {
            button {
              r#type: "button",
              class: "rounded px-1.5 py-0.5 whitespace-nowrap shrink-0 text-[11px] text-muted-foreground hover:bg-accent hover:text-foreground",
              title: locale.pick("引用此消息回复", "Quote this message"),
              onclick: move |_| quote_handler.call(()),
              {locale.pick("引用回复", "Quote")}
            }
          }
          if !raw_for_copy.trim().is_empty() {
            button {
              r#type: "button",
              class: "rounded px-1.5 py-0.5 whitespace-nowrap shrink-0 text-[11px] text-muted-foreground hover:bg-accent hover:text-foreground",
              title: locale.pick("复制消息内容", "Copy message"),
              onclick: move |_| {
                let payload = raw_for_copy.clone();
                spawn(async move {
                  if clipboard::copy_text(payload).await.is_ok() {
                    copied.set(true);
                  }
                });
              },
              if copied() {
                if locale == Locale::EnUs { "✓ Copied" } else { "✓ 已复制" }
              } else if locale == Locale::EnUs {
                "Copy"
              } else {
                "复制"
              }
            }
          }
          if can_rewind && let Some(rewind_handler) = on_rewind {
            button {
              r#type: "button",
              class: "rounded px-1.5 py-0.5 whitespace-nowrap shrink-0 text-[11px] text-muted-foreground hover:bg-accent hover:text-foreground",
              title: "{locale.t(CopyKey::ChatRewind)}",
              onclick: move |_| rewind_handler.call(()),
              "{locale.t(CopyKey::ChatRewind)}"
            }
          }
        }
      }
    }
  }
}

#[component]
pub(super) fn WorkspaceChangesCard(
  session_id: String,
  seq: u64,
  turn: u64,
  on_open_file: EventHandler<String>,
  on_open_diff: EventHandler<(u64, usize, String)>,
) -> Element {
  let state = try_use_context::<AppState>();
  let locale = state.map(|s| (s.locale)()).unwrap_or(Locale::ZhCn);
  let mut summary = use_signal(|| None::<WorkspaceChangesSummary>);
  let mut unavailable = use_signal(|| false);
  let mut loading = use_signal(|| true);
  let mut error_msg = use_signal(|| None::<String>);

  let sid_eff = session_id.clone();
  use_effect(use_reactive((&sid_eff, &seq), move |(sid, s)| {
    loading.set(true);
    unavailable.set(false);
    error_msg.set(None);
    spawn(async move {
      if let Some(state) = state
        && let Some(client) = state.client.peek().clone()
      {
        match client.workspace_changes_summary(&sid, s).await {
          Ok(Some(sum)) => summary.set(Some(sum)),
          Ok(None) => {
            summary.set(None);
            unavailable.set(true);
          }
          Err(err) => {
            let loc = *state.locale.peek();
            error_msg.set(Some(format!(
              "{}{err}",
              loc.pick("读取改动文件摘要失败：", "Failed to load changed files summary: ")
            )));
          }
        }
      }
      loading.set(false);
    });
  }));

  rsx! {
    div { class: "pl-11",
      Card { class: "shadow-none bg-muted/20",
        CardContent { class: "p-3 space-y-2",
          if loading() {
            div { class: "flex items-center gap-2 text-xs text-muted-foreground",
              Spinner { size: SpinnerSize::Sm }
              span {
                if locale == Locale::EnUs {
                  "Loading file changes for turn {turn}..."
                } else {
                  "正在读取第 {turn} 轮文件改动摘要..."
                }
              }
            }
          } else if let Some(err) = error_msg.read().clone() {
            div { class: "text-xs text-destructive", "{err}" }
          } else if unavailable() {
            div { class: "flex items-center gap-2 text-xs text-muted-foreground",
              Badge {
                variant: BadgeVariant::Outline,
                style: BadgeStyle::Outline,
                size: BadgeSize::Xs,
                class: "whitespace-nowrap shrink-0",
                if locale == Locale::EnUs { "Turn {turn} Changes" } else { "第 {turn} 轮改动" }
              }
              span {
                if locale == Locale::EnUs {
                  "Change snapshot for this turn is only available while the server session is active"
                } else {
                  "该轮改动快照仅在服务端会话存活期间提供"
                }
              }
            }
          } else if let Some(sum) = summary.read().clone() {
            Collapsible { default_open: sum.files.len() <= 8,
              CollapsibleTrigger { class: "w-full text-xs",
                div { class: "flex flex-wrap items-center gap-2 min-w-0",
                  Badge {
                    variant: BadgeVariant::Info,
                    style: BadgeStyle::Soft,
                    size: BadgeSize::Xs,
                    class: "whitespace-nowrap shrink-0",
                    if locale == Locale::EnUs { "Changed Files ({sum.total})" } else { "改动文件 ({sum.total})" }
                  }
                  span { class: "text-emerald-600 dark:text-emerald-400 dsh-mono font-medium", "+{sum.added}" }
                  span { class: "text-destructive dsh-mono font-medium", "-{sum.deleted}" }
                  span { class: "text-muted-foreground", "Turn {sum.turn}" }
                }
                span { class: "shrink-0 whitespace-nowrap text-[11px] text-muted-foreground",
                  if locale == Locale::EnUs { "Expand / Collapse" } else { "展开 / 收起" }
                }
              }
              CollapsibleContent { class: "pt-2 space-y-1",
                for (idx, file) in sum.files.into_iter().enumerate() {
                  {
                    let display_diff = file.display.clone();
                    let display_diff_btn = file.display.clone();
                    let open_path = file.path.clone();
                    let is_binary = file.binary.unwrap_or(false);
                    let is_oversized = file.oversized.unwrap_or(false);
                    rsx! {
                      div {
                        key: "{idx}:{file.path}",
                        class: "flex items-center justify-between gap-2 rounded border border-border/70 bg-background/80 px-2.5 py-1.5 text-xs",
                        button {
                          r#type: "button",
                          class: "flex min-w-0 flex-1 items-center gap-2 text-left hover:text-primary transition-colors",
                          onclick: move |_| on_open_diff.call((seq, idx, display_diff.clone())),
                          span { class: "truncate dsh-mono font-medium text-foreground", "{file.display}" }
                          if is_binary {
                            Badge {
                              variant: BadgeVariant::Outline,
                              style: BadgeStyle::Outline,
                              size: BadgeSize::Xs,
                              class: "whitespace-nowrap shrink-0",
                              if locale == Locale::EnUs { "Binary" } else { "二进制" }
                            }
                          } else if is_oversized {
                            Badge {
                              variant: BadgeVariant::Warning,
                              style: BadgeStyle::Soft,
                              size: BadgeSize::Xs,
                              class: "whitespace-nowrap shrink-0",
                              if locale == Locale::EnUs { "Oversized" } else { "超大文件" }
                            }
                          } else {
                            span { class: "shrink-0 text-[11px] text-emerald-600 dark:text-emerald-400 dsh-mono", "+{file.added}" }
                            span { class: "shrink-0 text-[11px] text-destructive dsh-mono", "-{file.deleted}" }
                          }
                        }
                        div { class: "flex shrink-0 items-center gap-1",
                          Button {
                            variant: ButtonVariant::Ghost,
                            size: ButtonSize::Xs,
                            class: "whitespace-nowrap shrink-0",
                            onclick: move |_| on_open_diff.call((seq, idx, display_diff_btn.clone())),
                            "Diff"
                          }
                          Button {
                            variant: ButtonVariant::Ghost,
                            size: ButtonSize::Xs,
                            class: "whitespace-nowrap shrink-0",
                            onclick: move |_| on_open_file.call(open_path.clone()),
                            if locale == Locale::EnUs { "Open" } else { "打开" }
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

#[component]
pub fn DeliverablesCard(
  turn: u64,
  files: Vec<PresentedFile>,
  on_open_file: EventHandler<String>,
) -> Element {
  let locale = try_use_context::<AppState>()
    .map(|s| (s.locale)())
    .unwrap_or(Locale::ZhCn);
  rsx! {
    div { class: "pl-11",
      Card { class: "shadow-none border-primary/30 bg-primary/5",
        CardContent { class: "p-3 space-y-2",
          div { class: "flex items-center gap-2 text-xs",
            Badge {
              variant: BadgeVariant::Default,
              style: BadgeStyle::Soft,
              size: BadgeSize::Xs,
              class: "whitespace-nowrap shrink-0",
              if locale == Locale::EnUs { "Deliverables ({files.len()})" } else { "交付物 ({files.len()})" }
            }
            if turn > 0 {
              span { class: "text-muted-foreground", "Turn {turn}" }
            }
          }
          div { class: "space-y-1.5",
            for file in files {
              {
                let open_path = file.path.clone();
                rsx! {
                  div {
                    key: "{file.path}",
                    class: "flex items-center justify-between gap-2 rounded border border-border bg-background/90 px-2.5 py-2 text-xs",
                    div { class: "min-w-0 space-y-0.5",
                      div { class: "truncate dsh-mono font-medium text-foreground", "📄 {file.path}" }
                      if let Some(desc) = &file.description
                        && !desc.trim().is_empty()
                      {
                        div { class: "text-[11px] text-muted-foreground", "{desc}" }
                      }
                    }
                    Button {
                      variant: ButtonVariant::Outline,
                      size: ButtonSize::Xs,
                      class: "whitespace-nowrap shrink-0",
                      onclick: move |_| on_open_file.call(open_path.clone()),
                      if locale == Locale::EnUs { "Preview" } else { "预览" }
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

#[component]
pub fn DiffHunksView(diff: WorkspaceFileDiff) -> Element {
  let locale = try_use_context::<AppState>()
    .map(|s| (s.locale)())
    .unwrap_or(Locale::ZhCn);
  match diff {
    WorkspaceFileDiff::Binary { display, .. } => rsx! {
      div { class: "p-6 text-center text-xs text-muted-foreground",
        if locale == Locale::EnUs {
          "File {display} is binary; line-by-line text diff is unavailable."
        } else {
          "文件 {display} 为二进制文件，无法显示逐行文本 Diff。"
        }
      }
    },
    WorkspaceFileDiff::Oversized { display, .. } => rsx! {
      div { class: "p-6 text-center text-xs text-muted-foreground",
        if locale == Locale::EnUs {
          "File {display} exceeds the server single-file diff size limit."
        } else {
          "文件 {display} 超过服务端单文件 Diff 大小上限。"
        }
      }
    },
    WorkspaceFileDiff::Text {
      before,
      after,
      hunks,
      coarse,
      ..
    } => rsx! {
      div { class: "min-w-0 max-w-full overflow-x-auto dsh-mono text-xs",
        div { class: "flex flex-wrap items-center gap-2 border-b border-border bg-muted/40 px-3 py-1.5 text-[11px] text-muted-foreground",
          if !before && after {
            Badge {
              variant: BadgeVariant::Success,
              style: BadgeStyle::Soft,
              size: BadgeSize::Xs,
              class: "whitespace-nowrap shrink-0",
              if locale == Locale::EnUs { "Added" } else { "新增文件" }
            }
          } else if before && !after {
            Badge {
              variant: BadgeVariant::Destructive,
              style: BadgeStyle::Soft,
              size: BadgeSize::Xs,
              class: "whitespace-nowrap shrink-0",
              if locale == Locale::EnUs { "Deleted" } else { "已删除" }
            }
          } else {
            Badge {
              variant: BadgeVariant::Info,
              style: BadgeStyle::Soft,
              size: BadgeSize::Xs,
              class: "whitespace-nowrap shrink-0",
              if locale == Locale::EnUs { "Modified" } else { "已修改" }
            }
          }
          if coarse {
            Badge {
              variant: BadgeVariant::Warning,
              style: BadgeStyle::Soft,
              size: BadgeSize::Xs,
              class: "whitespace-nowrap shrink-0",
              if locale == Locale::EnUs { "Coarse Block Replace" } else { "粗粒度整段替换" }
            }
          }
          span {
            if locale == Locale::EnUs { "{hunks.len()} diff hunk(s)" } else { "{hunks.len()} 个差异块" }
          }
        }
        if hunks.is_empty() {
          div { class: "p-6 text-center text-muted-foreground",
            if locale == Locale::EnUs {
              "Before and after contents are identical; no line-level diff."
            } else {
              "起止内容一致，无行级差异。"
            }
          }
        } else {
          for (h_idx, hunk) in hunks.iter().enumerate() {
            div { key: "{h_idx}", class: "border-b border-border/60 last:border-b-0",
              div { class: "bg-muted/50 px-3 py-1 text-[11px] text-muted-foreground",
                "@@ -{hunk.old_start},{hunk.old_lines} +{hunk.new_start},{hunk.new_lines} @@"
              }
              for (l_idx, line) in hunk.lines.iter().enumerate() {
                {
                  let cls = if line.starts_with('+') {
                    "bg-emerald-500/15 text-emerald-700 dark:text-emerald-300 px-3 py-0.5 whitespace-pre-wrap break-all"
                  } else if line.starts_with('-') {
                    "bg-destructive/15 text-destructive px-3 py-0.5 whitespace-pre-wrap break-all"
                  } else {
                    "px-3 py-0.5 text-foreground/85 whitespace-pre-wrap break-all"
                  };
                  rsx! {
                    div { key: "{h_idx}:{l_idx}", class: "{cls}", "{line}" }
                  }
                }
              }
            }
          }
        }
      }
    },
  }
}

#[component]
pub fn ArchivedSessionBanner(session_id: String) -> Element {
  let state = try_use_context::<AppState>();
  let locale = state.map(|s| (s.locale)()).unwrap_or(Locale::ZhCn);
  let mut busy = use_signal(|| false);

  rsx! {
    div { class: "flex flex-wrap items-center justify-between gap-2 rounded-md border border-amber-500/35 bg-amber-500/10 px-3 py-1.5 text-xs",
      div { class: "flex items-center gap-2 min-w-0",
        Badge {
          variant: BadgeVariant::Warning,
          style: BadgeStyle::Soft,
          size: BadgeSize::Xs,
          class: "whitespace-nowrap shrink-0",
          if locale == Locale::EnUs { "Archived" } else { "已归档" }
        }
        span { class: "text-foreground",
          if locale == Locale::EnUs {
            "This session is archived; the server blocks model turns until it is restored."
          } else {
            "此会话已归档，服务端会拦截归档会话的推理；请先取消归档再发送消息。"
          }
        }
      }
      Button {
        variant: ButtonVariant::Outline,
        size: ButtonSize::Xs,
        class: "whitespace-nowrap shrink-0",
        loading: busy(),
        onclick: move |_| {
          let Some(state) = state else {
            return;
          };
          let sid = session_id.clone();
          busy.set(true);
          spawn(async move {
            if let Some(client) = state.client.peek().clone() {
              match client.unarchive_session(sid).await {
                Ok(_) => state.notify(
                  BannerKind::Success,
                  locale.pick("已取消归档，现在可以继续发送消息", "Session restored; you can send messages now"),
                ),
                Err(err) => state.notify(
                  BannerKind::Error,
                  format!(
                    "{}{err}",
                    locale.pick("取消归档失败：", "Failed to restore archived session: ")
                  ),
                ),
              }
            }
            busy.set(false);
          });
        },
        if locale == Locale::EnUs { "Unarchive & Restore" } else { "取消归档并恢复" }
      }
    }
  }
}

#[component]
pub fn PlanModeBanner(session_id: String, plan: PlanModeProjection) -> Element {
  let state = try_use_context::<AppState>();
  let locale = state.map(|s| (s.locale)()).unwrap_or(Locale::ZhCn);
  let mut busy = use_signal(|| false);
  let badge_text = if plan.pending {
    locale.pick("Plan Mode 切换中", "Switching Plan Mode")
  } else {
    locale.pick("Plan Mode 已启用", "Plan Mode Active")
  };

  rsx! {
    div { class: "flex flex-wrap items-center justify-between gap-2 rounded-md border border-primary/35 bg-primary/10 px-3 py-1.5 text-xs",
      div { class: "flex items-center gap-2 min-w-0",
        Badge {
          variant: BadgeVariant::Info,
          style: BadgeStyle::Soft,
          size: BadgeSize::Xs,
          class: "whitespace-nowrap shrink-0",
          "{badge_text}"
        }
        span { class: "truncate text-foreground",
          if locale == Locale::EnUs {
            "Read-only planning mode active: Agent will research and draft an implementation plan without directly modifying code."
          } else {
            "当前处于规划只读模式：Agent 将优先调研并撰写实施计划，暂不直接修改代码。"
          }
        }
      }
      Button {
        variant: ButtonVariant::Outline,
        size: ButtonSize::Xs,
        class: "whitespace-nowrap shrink-0",
        loading: busy(),
        onclick: move |_| {
          let Some(state) = state else {
            return;
          };
          let sid = session_id.clone();
          busy.set(true);
          spawn(async move {
            if let Some(client) = state.client.peek().clone() {
              match client.execute_command(sid, "/plan off", Vec::new()).await {
                Ok(Some(exec)) => match exec.result {
                  CommandResult::Success { text, .. } => {
                    state.notify(
                      BannerKind::Info,
                      text.unwrap_or_else(|| {
                        locale.pick("已退出 Plan Mode", "Exited Plan Mode").to_string()
                      }),
                    );
                  }
                  CommandResult::Error { text } => {
                    state.notify(BannerKind::Error, text);
                  }
                },
                Ok(None) => state.notify(
                  BannerKind::Error,
                  locale.pick("服务端未注册 /plan 命令", "Server does not have /plan command registered"),
                ),
                Err(err) => state.notify(
                  BannerKind::Error,
                  format!(
                    "{}{err}",
                    locale.pick("退出规划模式失败：", "Failed to exit Plan Mode: ")
                  ),
                ),
              }
            }
            busy.set(false);
          });
        },
        if locale == Locale::EnUs { "Exit Plan Mode (/plan off)" } else { "退出规划模式 (/plan off)" }
      }
    }
  }
}

#[component]
pub fn GoalStatusBar(
  session_id: String,
  goal: GoalProjection,
  on_request_edit: EventHandler<(GoalRef, String, u64)>,
) -> Element {
  let state = try_use_context::<AppState>();
  let locale = state.map(|s| (s.locale)()).unwrap_or(Locale::ZhCn);
  let mut busy = use_signal(|| false);

  let snap = goal.goal;
  let phase = snap.phase.clone();
  let (phase_label, phase_variant) = match phase.as_str() {
    "active" => (locale.pick("目标进行中", "Goal Active"), BadgeVariant::Info),
    "paused" => (locale.pick("目标已暂停", "Goal Paused"), BadgeVariant::Warning),
    "blocked" => (locale.pick("目标已阻塞", "Goal Blocked"), BadgeVariant::Destructive),
    "complete" => (locale.pick("目标已完成", "Goal Complete"), BadgeVariant::Success),
    _ => (locale.pick("目标", "Goal"), BadgeVariant::Secondary),
  };

  let goal_ref = GoalRef {
    id: snap.id.clone(),
    revision: snap.revision,
  };
  let ref_edit = goal_ref.clone();
  let obj_edit = snap.objective.clone();
  let max_edit = snap.max_goal_rounds;
  let ref_pause = goal_ref.clone();
  let ref_resume = goal_ref.clone();
  let ref_complete = goal_ref.clone();
  let ref_clear = goal_ref;

  let sid_pause = session_id.clone();
  let sid_resume = session_id.clone();
  let sid_complete = session_id.clone();
  let sid_clear = session_id;

  rsx! {
    div { class: "rounded-md border border-border bg-muted/35 px-3 py-2 text-xs space-y-1.5",
      div { class: "flex flex-wrap items-center justify-between gap-2",
        div { class: "flex min-w-0 items-center gap-2",
          Badge {
            variant: phase_variant,
            style: BadgeStyle::Soft,
            size: BadgeSize::Xs,
            class: "whitespace-nowrap shrink-0",
            "{phase_label}"
          }
          span { class: "dsh-mono text-[11px] text-muted-foreground whitespace-nowrap",
            if locale == Locale::EnUs {
              "Round {goal.rounds_started}/{snap.max_goal_rounds}"
            } else {
              "轮次 {goal.rounds_started}/{snap.max_goal_rounds}"
            }
          }
        }
        div { class: "flex shrink-0 flex-wrap items-center gap-1",
          if phase != "complete" {
            Button {
              variant: ButtonVariant::Ghost,
              size: ButtonSize::Xs,
              class: "whitespace-nowrap shrink-0",
              disabled: busy(),
              onclick: move |_| {
                on_request_edit.call((ref_edit.clone(), obj_edit.clone(), max_edit));
              },
              "{locale.t(CopyKey::CommonEdit)}"
            }
          }
          if phase == "active" {
            Button {
              variant: ButtonVariant::Outline,
              size: ButtonSize::Xs,
              class: "whitespace-nowrap shrink-0",
              loading: busy(),
              onclick: move |_| {
                let Some(state) = state else {
                  return;
                };
                let sid = sid_pause.clone();
                let r = ref_pause.clone();
                busy.set(true);
                spawn(async move {
                  if let Some(client) = state.client.peek().clone()
                    && let Err(err) = client.pause_goal(sid, r).await
                  {
                    state.notify(
                      BannerKind::Error,
                      format!("{}{err}", locale.pick("暂停目标失败：", "Failed to pause goal: ")),
                    );
                  }
                  busy.set(false);
                });
              },
              if locale == Locale::EnUs { "Pause" } else { "暂停" }
            }
          }
          if phase == "paused" || phase == "blocked" {
            Button {
              variant: ButtonVariant::Soft,
              size: ButtonSize::Xs,
              class: "whitespace-nowrap shrink-0",
              loading: busy(),
              onclick: move |_| {
                let Some(state) = state else {
                  return;
                };
                let sid = sid_resume.clone();
                let r = ref_resume.clone();
                busy.set(true);
                spawn(async move {
                  if let Some(client) = state.client.peek().clone()
                    && let Err(err) = client.resume_goal(sid, r).await
                  {
                    state.notify(
                      BannerKind::Error,
                      format!("{}{err}", locale.pick("恢复目标失败：", "Failed to resume goal: ")),
                    );
                  }
                  busy.set(false);
                });
              },
              if locale == Locale::EnUs { "Resume" } else { "恢复" }
            }
          }
          if phase != "complete" {
            Button {
              variant: ButtonVariant::Outline,
              size: ButtonSize::Xs,
              class: "whitespace-nowrap shrink-0",
              loading: busy(),
              onclick: move |_| {
                let Some(state) = state else {
                  return;
                };
                let sid = sid_complete.clone();
                let r = ref_complete.clone();
                busy.set(true);
                spawn(async move {
                  if let Some(client) = state.client.peek().clone()
                    && let Err(err) = client.complete_goal(sid, r).await
                  {
                    state.notify(
                      BannerKind::Error,
                      format!("{}{err}", locale.pick("标记完成失败：", "Failed to complete goal: ")),
                    );
                  }
                  busy.set(false);
                });
              },
              if locale == Locale::EnUs { "Complete" } else { "完成" }
            }
          }
          Button {
            variant: ButtonVariant::Ghost,
            size: ButtonSize::Xs,
            class: "whitespace-nowrap shrink-0",
            disabled: busy(),
            onclick: move |_| {
              let Some(state) = state else {
                return;
              };
              let sid = sid_clear.clone();
              let r = ref_clear.clone();
              busy.set(true);
              spawn(async move {
                if let Some(client) = state.client.peek().clone()
                  && let Err(err) = client.clear_goal(sid, r).await
                {
                  state.notify(
                    BannerKind::Error,
                    format!("{}{err}", locale.pick("清除目标失败：", "Failed to clear goal: ")),
                  );
                }
                busy.set(false);
              });
            },
            if locale == Locale::EnUs { "Clear" } else { "清除" }
          }
        }
      }
      div { class: "text-foreground leading-relaxed break-words", "{snap.objective}" }
      if let Some(reason) = &snap.blocked_reason {
        div { class: "text-[11px] text-destructive",
          if locale == Locale::EnUs {
            "Blocked ({reason.code}): {reason.message}"
          } else {
            "阻塞原因（{reason.code}）：{reason.message}"
          }
        }
      }
    }
  }
}

/// Split `text` into bounded chunks whose UTF-16 code unit count does not exceed `max_utf16_chars`
/// (matching upstream `dsh-experimental-translator`'s UTF-16 `maxTextChars` limit).
pub fn split_text_for_translation(text: &str, max_utf16_chars: usize) -> Vec<String> {
  let limit = max_utf16_chars.max(2);
  if text.is_empty() {
    return Vec::new();
  }
  if text.encode_utf16().count() <= limit {
    return vec![text.to_string()];
  }
  let mut out = Vec::new();
  let mut current = String::new();
  let mut current_u16 = 0usize;

  for piece in text.split_inclusive('\n') {
    let piece_u16 = piece.encode_utf16().count();
    if piece_u16 <= limit {
      if current_u16 > 0 && current_u16 + piece_u16 > limit {
        out.push(std::mem::take(&mut current));
        current_u16 = 0;
      }
      current.push_str(piece);
      current_u16 += piece_u16;
    } else {
      if !current.is_empty() {
        out.push(std::mem::take(&mut current));
        current_u16 = 0;
      }
      for ch in piece.chars() {
        let ch_u16 = ch.len_utf16();
        if current_u16 > 0 && current_u16 + ch_u16 > limit {
          out.push(std::mem::take(&mut current));
          current_u16 = 0;
        }
        current.push(ch);
        current_u16 += ch_u16;
      }
    }
  }
  if !current.is_empty() {
    out.push(current);
  }
  out
}

/// Collapsible assistant reasoning block with optional one-click Host translation
/// (`cotTranslation/{limits,translate}`). The translation button is automatically
/// hidden when the server does not enable `cotTranslation`.
#[component]
pub fn ReasoningCollapsible(
  session_id: String,
  reasoning: String,
  #[props(default = false)] default_open: bool,
  #[props(default)] cot_limits_override: Option<CotTranslationSnapshot>,
) -> Element {
  let state = try_use_context::<AppState>();
  let locale = state.map(|s| (s.locale)()).unwrap_or(Locale::ZhCn);
  let cot_limits = cot_limits_override
    .or_else(|| state.and_then(|s| s.snapshot.read().cot_translation.clone()));

  let mut translated = use_signal(|| None::<String>);
  let mut show_translated = use_signal(|| false);
  let mut translating = use_signal(|| false);
  let mut translate_error = use_signal(|| None::<String>);

  let char_count = reasoning.chars().count();
  let displayed_text = if show_translated() {
    translated().unwrap_or_else(|| reasoning.clone())
  } else {
    reasoning.clone()
  };

  rsx! {
    Collapsible { default_open, class: "rounded-md border border-border bg-muted/35 px-3 py-2",
      CollapsibleTrigger { class: "w-full text-xs text-muted-foreground",
        span {
          if locale == Locale::EnUs {
            "Reasoning ({char_count} chars)"
          } else {
            "思考过程 ({char_count} 字)"
          }
        }
        span { class: "text-[11px] whitespace-nowrap shrink-0",
          if locale == Locale::EnUs { "Expand / Collapse" } else { "展开 / 收起" }
        }
      }
      CollapsibleContent { class: "pt-2 space-y-2",
        if let Some(limits) = cot_limits {
          {
            let provider = limits.preferences.provider.clone();
            let pref_lang = limits.preferences.target_language.clone();
            let max_chars = limits.max_text_chars;
            let sid = session_id.clone();
            let src_text = reasoning.clone();
            let has_translation = translated().is_some();
            let showing_tr = show_translated();
            rsx! {
              div { class: "flex flex-wrap items-center justify-between gap-2 border-b border-border/60 pb-1.5 text-[11px]",
                div { class: "flex items-center gap-1.5 text-muted-foreground",
                  if showing_tr {
                    Badge {
                      variant: BadgeVariant::Info,
                      style: BadgeStyle::Soft,
                      size: BadgeSize::Xs,
                      class: "whitespace-nowrap shrink-0",
                      if locale == Locale::EnUs { "Translated" } else { "已翻译" }
                    }
                  }
                  span { class: "dsh-mono text-[10px]", "{provider}" }
                }
                div { class: "flex items-center gap-1.5",
                  if has_translation {
                    Button {
                      variant: ButtonVariant::Ghost,
                      size: ButtonSize::Xs,
                      class: "h-6 px-2 text-[11px] whitespace-nowrap shrink-0",
                      onclick: move |_| show_translated.set(!show_translated()),
                      if showing_tr {
                        if locale == Locale::EnUs { "Show Original" } else { "查看原文" }
                      } else if locale == Locale::EnUs {
                        "Show Translation"
                      } else {
                        "查看译文"
                      }
                    }
                  } else {
                    Button {
                      variant: ButtonVariant::Outline,
                      size: ButtonSize::Xs,
                      class: "h-6 px-2 text-[11px] whitespace-nowrap shrink-0",
                      loading: translating(),
                      onclick: move |_| {
                        let Some(app_state) = state else {
                          return;
                        };
                        let Some(client) = app_state.client.peek().clone() else {
                          return;
                        };
                        let loc = *app_state.locale.peek();
                        let target_lang = if pref_lang == "auto" || pref_lang.trim().is_empty() {
                          if loc == Locale::EnUs {
                            "en".to_string()
                          } else {
                            "zh-CN".to_string()
                          }
                        } else {
                          pref_lang.clone()
                        };
                        let chunks = split_text_for_translation(&src_text, max_chars);
                        let provider_req = provider.clone();
                        let sid_req = sid.clone();
                        translating.set(true);
                        translate_error.set(None);
                        spawn(async move {
                          let mut assembled = Vec::with_capacity(chunks.len());
                          for chunk in chunks {
                            let req = CotTranslationRequest {
                              text: chunk,
                              target_language: target_lang.clone(),
                              source_language: None,
                              provider: Some(provider_req.clone()),
                              session_id: if sid_req.is_empty() {
                                None
                              } else {
                                Some(sid_req.clone())
                              },
                            };
                            match client.translate_cot(req).await {
                              Ok(part) => assembled.push(part),
                              Err(err) => {
                                translate_error.set(Some(if loc == Locale::EnUs {
                                  format!("Translation failed: {err}")
                                } else {
                                  format!("翻译失败：{err}")
                                }));
                                translating.set(false);
                                return;
                              }
                            }
                          }
                          translated.set(Some(assembled.join("")));
                          show_translated.set(true);
                          translating.set(false);
                        });
                      },
                      if translating() {
                        if locale == Locale::EnUs { "Translating..." } else { "翻译中…" }
                      } else if locale == Locale::EnUs {
                        "Translate Reasoning"
                      } else {
                        "翻译思考过程"
                      }
                    }
                  }
                }
              }
              if let Some(err) = translate_error() {
                div { class: "text-[11px] text-destructive", "{err}" }
              }
            }
          }
        }
        div { class: "text-xs text-muted-foreground dsh-pre leading-relaxed", "{displayed_text}" }
      }
    }
  }
}

/// Top recovery confirmation banner rendered when `sessionAutoResume/watch` reports
/// interrupted sessions awaiting decision or unclosed recovery reports.
#[component]
pub fn SessionAutoResumeBanner(
  view: SessionAutoResumeView,
  on_select_session: EventHandler<String>,
) -> Element {
  let state = try_use_context::<AppState>();
  let locale = state.map(|s| (s.locale)()).unwrap_or(Locale::ZhCn);
  let busy = use_signal(|| false);
  let mut expanded = use_signal(|| true);

  if view.is_empty() {
    return rsx! {};
  }

  let awaiting_ids: Vec<String> = view
    .items
    .iter()
    .filter(|i| i.status == SessionAutoResumeStatus::AwaitingDecision)
    .map(|i| i.session_id.clone())
    .collect();
  let settled_ids: Vec<String> = view
    .items
    .iter()
    .filter(|i| {
      matches!(
        i.status,
        SessionAutoResumeStatus::Resumed | SessionAutoResumeStatus::Failed
      )
    })
    .map(|i| i.session_id.clone())
    .collect();
  let earlier_run_ids: Vec<String> = view
    .earlier_runs
    .iter()
    .map(|r| r.run_id.clone())
    .collect();

  let awaiting_count = awaiting_ids.len();
  let active_count = view
    .items
    .iter()
    .filter(|i| {
      matches!(
        i.status,
        SessionAutoResumeStatus::Queued | SessionAutoResumeStatus::Resuming
      )
    })
    .count();
  let failed_count = view
    .items
    .iter()
    .filter(|i| i.status == SessionAutoResumeStatus::Failed)
    .count();
  let selection_limit = (view.selection_limit as usize).max(1);
  let hidden_count = view.items.len().saturating_sub(selection_limit);

  let send_decision = move |decision: SessionAutoResumeDecision| {
    let Some(app_state) = state else {
      return;
    };
    let Some(client) = app_state.client.peek().clone() else {
      return;
    };
    let loc = *app_state.locale.peek();
    let mut busy_sig = busy;
    busy_sig.set(true);
    spawn(async move {
      if let Err(err) = client.decide_session_auto_resume(decision).await {
        app_state.notify(
          BannerKind::Error,
          if loc == Locale::EnUs {
            format!("Auto-resume action failed: {err}")
          } else {
            format!("会话恢复操作失败：{err}")
          },
        );
      }
      busy_sig.set(false);
    });
  };

  let resume_all_ids = awaiting_ids.clone();
  let dismiss_all_ids = awaiting_ids.clone();
  let close_settled_ids = settled_ids.clone();
  let close_earlier_ids = earlier_run_ids.clone();

  rsx! {
    div { class: "border-b border-amber-500/35 bg-amber-500/10 px-4 py-2.5 text-xs shrink-0 space-y-2",
      div { class: "flex flex-wrap items-center justify-between gap-2",
        div { class: "flex flex-wrap items-center gap-2 min-w-0",
          Badge {
            variant: if failed_count > 0 || view.previous_run == SessionAutoResumePreviousRun::Unsettled {
              BadgeVariant::Warning
            } else {
              BadgeVariant::Info
            },
            style: BadgeStyle::Soft,
            size: BadgeSize::Xs,
            class: "whitespace-nowrap shrink-0",
            if locale == Locale::EnUs { "Session Recovery" } else { "会话崩溃恢复" }
          }
          if view.previous_run == SessionAutoResumePreviousRun::Unsettled {
            Badge {
              variant: BadgeVariant::Destructive,
              style: BadgeStyle::Soft,
              size: BadgeSize::Xs,
              class: "whitespace-nowrap shrink-0",
              if locale == Locale::EnUs {
                "Previous run exited early"
              } else {
                "上次服务未稳定退出"
              }
            }
          }
          span { class: "font-medium text-foreground",
            if awaiting_count > 0 {
              if locale == Locale::EnUs {
                "{awaiting_count} interrupted session(s) awaiting confirmation"
              } else {
                "检测到 {awaiting_count} 个中断会话待确认是否恢复"
              }
            } else if active_count > 0 {
              if locale == Locale::EnUs {
                "Resuming {active_count} interrupted session(s)..."
              } else {
                "正在恢复 {active_count} 个中断会话…"
              }
            } else if locale == Locale::EnUs {
              "Startup session recovery report ({view.items.len()} current, {view.earlier_runs.len()} earlier)"
            } else {
              "重启会话恢复报告（本轮 {view.items.len()} 项，更早 {view.earlier_runs.len()} 次）"
            }
          }
        }
        div { class: "flex flex-wrap items-center gap-1.5 shrink-0",
          if !resume_all_ids.is_empty() {
            Button {
              variant: ButtonVariant::Primary,
              size: ButtonSize::Xs,
              class: "whitespace-nowrap shrink-0",
              loading: busy(),
              onclick: move |_| {
                send_decision(SessionAutoResumeDecision {
                  resume: resume_all_ids.clone(),
                  dismiss: Vec::new(),
                  acknowledge: None,
                });
              },
              if locale == Locale::EnUs { "Resume All" } else { "全部恢复" }
            }
            Button {
              variant: ButtonVariant::Outline,
              size: ButtonSize::Xs,
              class: "whitespace-nowrap shrink-0",
              disabled: busy(),
              onclick: move |_| {
                send_decision(SessionAutoResumeDecision {
                  resume: Vec::new(),
                  dismiss: dismiss_all_ids.clone(),
                  acknowledge: None,
                });
              },
              if locale == Locale::EnUs { "Dismiss All" } else { "全部忽略" }
            }
          }
          if !close_settled_ids.is_empty() || !close_earlier_ids.is_empty() {
            Button {
              variant: ButtonVariant::Ghost,
              size: ButtonSize::Xs,
              class: "whitespace-nowrap shrink-0",
              disabled: busy(),
              onclick: move |_| {
                send_decision(SessionAutoResumeDecision {
                  resume: Vec::new(),
                  dismiss: close_settled_ids.clone(),
                  acknowledge: if close_earlier_ids.is_empty() {
                    None
                  } else {
                    Some(close_earlier_ids.clone())
                  },
                });
              },
              if locale == Locale::EnUs { "Close Report" } else { "关闭报告" }
            }
          }
          Button {
            variant: ButtonVariant::Ghost,
            size: ButtonSize::Xs,
            class: "whitespace-nowrap shrink-0",
            onclick: move |_| expanded.set(!expanded()),
            if expanded() {
              if locale == Locale::EnUs { "Collapse" } else { "收起" }
            } else if locale == Locale::EnUs {
              "Details"
            } else {
              "详情"
            }
          }
        }
      }

      if expanded() {
        div { class: "space-y-1.5",
          for item in view.items.iter().take(selection_limit) {
            {
              let sid_open = item.session_id.clone();
              let sid_resume = item.session_id.clone();
              let sid_dismiss = item.session_id.clone();
              let title = item
                .title
                .as_deref()
                .filter(|t| !t.trim().is_empty())
                .unwrap_or(&item.session_id)
                .to_string();
              let (status_variant, status_label) = match item.status {
                SessionAutoResumeStatus::AwaitingDecision => (
                  BadgeVariant::Warning,
                  locale.pick("待确认", "Awaiting"),
                ),
                SessionAutoResumeStatus::Queued => {
                  (BadgeVariant::Secondary, locale.pick("排队中", "Queued"))
                }
                SessionAutoResumeStatus::Resuming => {
                  (BadgeVariant::Info, locale.pick("恢复中", "Resuming"))
                }
                SessionAutoResumeStatus::Resumed => {
                  (BadgeVariant::Success, locale.pick("已恢复", "Resumed"))
                }
                SessionAutoResumeStatus::Failed => {
                  (BadgeVariant::Destructive, locale.pick("失败", "Failed"))
                }
              };
              let can_decide = item.status == SessionAutoResumeStatus::AwaitingDecision;
              let can_clear = matches!(
                item.status,
                SessionAutoResumeStatus::Resumed | SessionAutoResumeStatus::Failed
              );
              rsx! {
                div {
                  key: "auto-resume-{item.session_id}",
                  class: "flex flex-wrap items-center justify-between gap-2 rounded-md border border-border/70 bg-card/85 px-2.5 py-1.5",
                  div { class: "flex min-w-0 flex-1 items-center gap-2",
                    Badge {
                      variant: status_variant,
                      style: BadgeStyle::Soft,
                      size: BadgeSize::Xs,
                      class: "whitespace-nowrap shrink-0",
                      "{status_label}"
                    }
                    button {
                      r#type: "button",
                      class: "truncate text-left font-medium text-foreground hover:text-primary hover:underline",
                      onclick: move |_| on_select_session.call(sid_open.clone()),
                      "{title}"
                    }
                    if let Some(err) = &item.error {
                      span { class: "truncate text-[11px] text-destructive", "{err}" }
                    }
                  }
                  div { class: "flex items-center gap-1 shrink-0",
                    if can_decide {
                      Button {
                        variant: ButtonVariant::Outline,
                        size: ButtonSize::Xs,
                        class: "h-6 px-2 text-[11px] whitespace-nowrap",
                        disabled: busy(),
                        onclick: move |_| {
                          send_decision(SessionAutoResumeDecision {
                            resume: vec![sid_resume.clone()],
                            dismiss: Vec::new(),
                            acknowledge: None,
                          });
                        },
                        if locale == Locale::EnUs { "Resume" } else { "恢复" }
                      }
                      Button {
                        variant: ButtonVariant::Ghost,
                        size: ButtonSize::Xs,
                        class: "h-6 px-2 text-[11px] whitespace-nowrap",
                        disabled: busy(),
                        onclick: move |_| {
                          send_decision(SessionAutoResumeDecision {
                            resume: Vec::new(),
                            dismiss: vec![sid_dismiss.clone()],
                            acknowledge: None,
                          });
                        },
                        if locale == Locale::EnUs { "Dismiss" } else { "忽略" }
                      }
                    } else if can_clear {
                      Button {
                        variant: ButtonVariant::Ghost,
                        size: ButtonSize::Xs,
                        class: "h-6 px-2 text-[11px] whitespace-nowrap",
                        disabled: busy(),
                        onclick: move |_| {
                          send_decision(SessionAutoResumeDecision {
                            resume: Vec::new(),
                            dismiss: vec![sid_dismiss.clone()],
                            acknowledge: None,
                          });
                        },
                        if locale == Locale::EnUs { "Clear" } else { "清除" }
                      }
                    }
                  }
                }
              }
            }
          }
          if hidden_count > 0 {
            div { class: "text-[11px] text-muted-foreground",
              if locale == Locale::EnUs {
                "+{hidden_count} more session(s); use Resume All / Dismiss All to handle all at once."
              } else {
                "另有 {hidden_count} 个会话未逐条展开，可点击「全部恢复」或「全部忽略」批量处理。"
              }
            }
          }
          for run in &view.earlier_runs {
            {
              let run_id_ack = run.run_id.clone();
              let item_count = run.items.len();
              rsx! {
                div {
                  key: "earlier-run-{run.run_id}",
                  class: "flex flex-wrap items-center justify-between gap-2 rounded-md border border-dashed border-border/70 bg-muted/30 px-2.5 py-1.5 text-[11px]",
                  span { class: "text-muted-foreground",
                    if locale == Locale::EnUs {
                      "Earlier restart report ({run.run_id}): {item_count} settled session(s)"
                    } else {
                      "更早启动恢复报告（{run.run_id}）：{item_count} 个已结算会话"
                    }
                  }
                  Button {
                    variant: ButtonVariant::Ghost,
                    size: ButtonSize::Xs,
                    class: "h-6 px-2 text-[11px] whitespace-nowrap shrink-0",
                    disabled: busy(),
                    onclick: move |_| {
                      send_decision(SessionAutoResumeDecision {
                        resume: Vec::new(),
                        dismiss: Vec::new(),
                        acknowledge: Some(vec![run_id_ack.clone()]),
                      });
                    },
                    if locale == Locale::EnUs { "Acknowledge" } else { "确认关闭" }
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

/// Flatten one tree's tasks in depth-first parent-child order, capping depth and preventing cycles.
fn flatten_timeline_tasks(tasks: &[TimelineTaskView]) -> Vec<(usize, &TimelineTaskView)> {
  fn visit<'a>(
    tasks: &'a [TimelineTaskView],
    parent: Option<&str>,
    depth: usize,
    visited: &mut std::collections::HashSet<&'a str>,
    out: &mut Vec<(usize, &'a TimelineTaskView)>,
  ) {
    if depth > 4 {
      return;
    }
    for task in tasks {
      if task.status == "retired" {
        continue;
      }
      if task.parent.as_deref() == parent && visited.insert(task.id.as_str()) {
        out.push((depth, task));
        visit(tasks, Some(task.id.as_str()), depth + 1, visited, out);
      }
    }
  }

  let mut out = Vec::new();
  let mut visited = std::collections::HashSet::new();
  visit(tasks, None, 0, &mut visited, &mut out);
  // Append any orphaned tasks whose parent id wasn't found among non-retired nodes.
  for task in tasks {
    if task.status != "retired" && visited.insert(task.id.as_str()) {
      out.push((0, task));
    }
  }
  out
}

/// Compact collapsible hierarchical task tree & stage report card rendered from `projections.timeline`.
#[component]
pub fn TimelineTaskTreeCard(
  timeline: TimelineProjectionView,
  #[props(default = false)] default_open: bool,
) -> Element {
  let state = try_use_context::<AppState>();
  let locale = state.map(|s| (s.locale)()).unwrap_or(Locale::ZhCn);
  let mut selected_tree_id = use_signal(|| timeline.active_tree_id.clone());
  let mut show_reports = use_signal(|| false);

  if timeline.is_empty() {
    return rsx! {};
  }

  let active_tree = selected_tree_id()
    .as_deref()
    .and_then(|id| timeline.trees.iter().find(|t| t.id == id))
    .or_else(|| timeline.active_tree());

  let (done_count, total_count) = active_tree
    .map(|t| t.completed_and_total())
    .unwrap_or((0, 0));
  let pct = if total_count > 0 {
    ((done_count as f64 / total_count as f64) * 100.0).round() as u32
  } else {
    0
  };
  let tree_title = active_tree
    .map(|t| t.title.clone())
    .filter(|t| !t.trim().is_empty())
    .unwrap_or_else(|| locale.pick("任务时间线", "Task Timeline").to_string());
  let ordered_tasks = active_tree
    .map(|t| flatten_timeline_tasks(&t.tasks))
    .unwrap_or_default();
  let report_count = timeline.reports.len();

  rsx! {
    div { class: "border-b border-border bg-card/50 px-4 py-2 text-xs shrink-0",
      Collapsible { default_open, class: "space-y-2",
        CollapsibleTrigger { class: "w-full flex flex-wrap items-center justify-between gap-2 text-left",
          div { class: "flex flex-wrap items-center gap-2 min-w-0",
            Badge {
              variant: BadgeVariant::Info,
              style: BadgeStyle::Soft,
              size: BadgeSize::Xs,
              class: "whitespace-nowrap shrink-0",
              if locale == Locale::EnUs { "Task Timeline" } else { "任务时间线" }
            }
            span { class: "truncate font-medium text-foreground", "{tree_title}" }
            if total_count > 0 {
              Badge {
                variant: if done_count == total_count { BadgeVariant::Success } else { BadgeVariant::Secondary },
                style: BadgeStyle::Soft,
                size: BadgeSize::Xs,
                class: "dsh-mono whitespace-nowrap shrink-0",
                "{done_count}/{total_count} ({pct}%)"
              }
            }
            if report_count > 0 {
              Badge {
                variant: BadgeVariant::Outline,
                style: BadgeStyle::Outline,
                size: BadgeSize::Xs,
                class: "whitespace-nowrap shrink-0",
                if locale == Locale::EnUs {
                  "{report_count} report(s)"
                } else {
                  "{report_count} 份阶段报告"
                }
              }
            }
          }
          span { class: "text-[11px] text-muted-foreground whitespace-nowrap shrink-0",
            if locale == Locale::EnUs { "Expand / Collapse" } else { "展开 / 收起" }
          }
        }

        CollapsibleContent { class: "space-y-2 pt-1",
          if let Some(err) = &timeline.error {
            div { class: "rounded-md border border-destructive/40 bg-destructive/10 px-2.5 py-1.5 text-[11px] text-destructive",
              "{err}"
            }
          }

          if timeline.trees.len() > 1 {
            div { class: "flex flex-wrap items-center gap-1",
              for tree in &timeline.trees {
                {
                  let tid = tree.id.clone();
                  let is_sel = active_tree.is_some_and(|a| a.id == tree.id);
                  rsx! {
                    button {
                      key: "tl-tree-{tree.id}",
                      r#type: "button",
                      class: if is_sel {
                        "rounded-full border border-primary/50 bg-primary/10 px-2 py-0.5 text-[11px] font-medium text-primary"
                      } else {
                        "rounded-full border border-border bg-background px-2 py-0.5 text-[11px] text-muted-foreground hover:text-foreground"
                      },
                      onclick: move |_| selected_tree_id.set(Some(tid.clone())),
                      "{tree.title}"
                    }
                  }
                }
              }
            }
          }

          if total_count > 0 {
            div { class: "h-1.5 w-full overflow-hidden rounded-full bg-muted",
              div {
                class: "h-full rounded-full bg-primary transition-all",
                style: "width: {pct}%;",
              }
            }
          }

          if !ordered_tasks.is_empty() {
            div { class: "max-h-56 space-y-1 overflow-y-auto pr-1",
              for (depth, task) in ordered_tasks {
                {
                  let indent_px = depth * 14;
                  let ratio_pct = (task.progress_ratio() * 100.0).round() as u32;
                  let (status_variant, status_text) = match task.status.as_str() {
                    "done" => (BadgeVariant::Success, locale.pick("已完成", "Done")),
                    "active" => (BadgeVariant::Info, locale.pick("进行中", "Active")),
                    "blocked" => (BadgeVariant::Destructive, locale.pick("阻塞", "Blocked")),
                    "paused" => (BadgeVariant::Warning, locale.pick("已暂停", "Paused")),
                    _ => (BadgeVariant::Secondary, locale.pick("待处理", "Pending")),
                  };
                  rsx! {
                    div {
                      key: "tl-task-{task.id}",
                      class: "flex flex-wrap items-center justify-between gap-2 rounded-md border border-border/60 bg-background/70 px-2.5 py-1.5",
                      style: "margin-left: {indent_px}px;",
                      div { class: "flex min-w-0 flex-1 items-center gap-1.5",
                        Badge {
                          variant: status_variant,
                          style: BadgeStyle::Soft,
                          size: BadgeSize::Xs,
                          class: "whitespace-nowrap shrink-0",
                          "{status_text}"
                        }
                        if let Some(prio) = &task.priority {
                          Badge {
                            variant: BadgeVariant::Outline,
                            style: BadgeStyle::Outline,
                            size: BadgeSize::Xs,
                            class: "dsh-mono whitespace-nowrap shrink-0",
                            "{prio}"
                          }
                        }
                        span { class: "truncate font-medium text-foreground", "{task.title}" }
                        if !task.note.trim().is_empty() {
                          span { class: "truncate text-[11px] text-muted-foreground", "— {task.note}" }
                        }
                      }
                      span { class: "dsh-mono text-[10px] text-muted-foreground shrink-0",
                        "{ratio_pct}%"
                      }
                    }
                  }
                }
              }
            }
          }

          if report_count > 0 {
            div { class: "space-y-1.5 pt-1 border-t border-border/60",
              div { class: "flex items-center justify-between gap-2",
                span { class: "font-medium text-muted-foreground",
                  if locale == Locale::EnUs { "Stage Reports" } else { "阶段进展报告" }
                }
                Button {
                  variant: ButtonVariant::Ghost,
                  size: ButtonSize::Xs,
                  class: "h-6 px-2 text-[11px]",
                  onclick: move |_| show_reports.set(!show_reports()),
                  if show_reports() {
                    if locale == Locale::EnUs { "Hide Reports" } else { "收起报告" }
                  } else if locale == Locale::EnUs {
                    "Show Reports ({report_count})"
                  } else {
                    "查看报告 ({report_count})"
                  }
                }
              }
              if show_reports() {
                div { class: "max-h-48 space-y-1.5 overflow-y-auto pr-1",
                  for report in timeline.reports.iter().rev().take(6) {
                    div {
                      key: "tl-report-{report.id}",
                      class: "rounded-md border border-border/60 bg-muted/25 p-2 space-y-1 text-[11px]",
                      div { class: "flex items-center justify-between text-[10px] text-muted-foreground dsh-mono",
                        span { "L{report.level} · {report.id}" }
                        span {
                          if locale == Locale::EnUs {
                            "{report.tool_count} tool(s)"
                          } else {
                            "{report.tool_count} 次工具调用"
                          }
                        }
                      }
                      for item in &report.summary.progress {
                        div { class: "text-foreground", "• {item}" }
                      }
                      for q in &report.summary.uncertainties {
                        div { class: "text-amber-600 dark:text-amber-400", "? {q}" }
                      }
                      for act in &report.summary.user_actions {
                        div { class: "text-primary font-medium", "→ {act}" }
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

#[cfg(test)]
mod translation_chunk_tests {
  use super::split_text_for_translation;

  #[test]
  fn splits_reasoning_respecting_utf16_limits_and_newlines() {
    assert!(split_text_for_translation("", 100).is_empty());
    assert_eq!(
      split_text_for_translation("hello\nworld", 100),
      vec!["hello\nworld"]
    );
    // Supplementary-plane emoji takes 2 UTF-16 code units.
    let emoji = "😀😀😀";
    let chunks = split_text_for_translation(emoji, 4);
    assert_eq!(chunks, vec!["😀😀", "😀"]);
    assert!(chunks.iter().all(|c| c.encode_utf16().count() <= 4));

    let lines = "alpha\nbeta\ngamma\n";
    let line_chunks = split_text_for_translation(lines, 11);
    assert_eq!(line_chunks, vec!["alpha\nbeta\n", "gamma\n"]);
    assert_eq!(line_chunks.join(""), lines);
  }
}
