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
  CommandResult, GoalProjection, GoalRef, MessageFeedbackItem, PlanModeProjection, PresentedFile,
  WorkspaceChangesSummary, WorkspaceFileDiff,
};

use crate::clipboard;
use crate::composer;
use crate::i18n::{CopyKey, Locale};
use crate::markdown::MarkdownView;
use crate::state::{AppState, BannerKind};
use crate::transcript::{
  StreamingDraft, ToolCallView, TranscriptEntry, format_arguments_pretty,
};
use crate::views::chat::composer::QuoteSourceKind;
use crate::views::subagents::WorkflowRunCard;

#[component]
pub(super) fn TranscriptEntryRow(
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
              Collapsible { default_open: false, class: "rounded-md border border-border bg-muted/35 px-3 py-2",
                CollapsibleTrigger { class: "w-full text-xs text-muted-foreground",
                  span {
                    if locale == Locale::EnUs {
                      "Reasoning ({reason.chars().count()} chars)"
                    } else {
                      "思考过程 ({reason.chars().count()} 字)"
                    }
                  }
                  span { class: "text-[11px] whitespace-nowrap shrink-0",
                    if locale == Locale::EnUs { "Expand / Collapse" } else { "展开 / 收起" }
                  }
                }
                CollapsibleContent { class: "pt-2 text-xs text-muted-foreground dsh-pre leading-relaxed",
                  "{reason}"
                }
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
    TranscriptEntry::SystemNote { label, detail, .. } => rsx! {
      div { class: "flex items-center justify-center gap-2 py-1 text-xs text-muted-foreground",
        Badge { variant: BadgeVariant::Outline, style: BadgeStyle::Outline, size: BadgeSize::Xs,
          "{label}"
        }
        if !detail.is_empty() {
          span { class: "truncate max-w-md", "{detail}" }
        }
      }
    },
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
