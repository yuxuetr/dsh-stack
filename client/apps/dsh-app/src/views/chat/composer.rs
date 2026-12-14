//! Composer helpers, completion option builder, attachment dock, and message queue panel.

use dioxus::prelude::*;
use dioxus_shadcn::{
  Badge, BadgeSize, BadgeStyle, BadgeVariant, Button, ButtonSize, ButtonVariant, Input, InputSize,
  Spinner, SpinnerSize,
};
use dsh_client_rs::{
  CommandDescriptor, FileReferenceCandidate, QueueAction, SessionReferenceMentionCandidate,
  SkillEntry, TextPart,
};

use crate::attachments::{AttachmentItem, AttachmentKind, AttachmentStatus, format_byte_size};
use crate::composer::{ComposerTrigger, format_file_mention};
use crate::i18n::{CopyKey, Locale};
use crate::state::{AppState, BannerKind};
use crate::transcript::QueuedMessageView;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CompletionOption {
  pub(super) id: String,
  pub(super) badge: String,
  pub(super) title: String,
  pub(super) subtitle: String,
  pub(super) replacement: String,
  pub(super) append_space: bool,
}

pub(super) fn permission_preset_label(value: &str, locale: Locale) -> String {
  match value {
    "read-only" => locale.pick("只读 (read-only)", "Read-only").to_string(),
    "workspace-write" => locale
      .pick("工作区写入 (默认)", "Workspace Write (Default)")
      .to_string(),
    "danger-full-access" => locale
      .pick("完全访问 (免审批)", "Full Access (No Approval)")
      .to_string(),
    "auto" => locale.pick("Auto 自动审查", "Auto Review").to_string(),
    "custom" => locale.pick("自定义", "Custom").to_string(),
    other => other.to_string(),
  }
}

pub(super) fn permission_preset_option_label(
  opt: &dsh_client_rs::PresetOption,
  locale: Locale,
) -> String {
  match opt.value.as_str() {
    "read-only" | "workspace-write" | "danger-full-access" | "auto" => {
      permission_preset_label(&opt.value, locale)
    }
    _ => opt.name.clone(),
  }
}

#[component]
pub fn QueueDockPanel(
  session_id: String,
  running: bool,
  next_turn: Vec<QueuedMessageView>,
  next_step: Vec<QueuedMessageView>,
) -> Element {
  let state = try_use_context::<AppState>();
  let locale = state.map(|s| (s.locale)()).unwrap_or(Locale::ZhCn);
  let mut editing_id = use_signal(|| None::<String>);
  let mut editing_text = use_signal(String::new);
  let mut busy_id = use_signal(|| None::<String>);

  let total = next_turn.len() + next_step.len();

  rsx! {
    div { class: "rounded-md border border-border bg-muted/35 p-2 space-y-1.5",
      div { class: "flex items-center justify-between text-[11px] text-muted-foreground",
        span { class: "font-medium text-foreground",
          if locale == Locale::EnUs { "Queued Messages ({total})" } else { "待发送队列 ({total})" }
        }
        span {
          if locale == Locale::EnUs {
            "Cancel, edit, or steer anytime"
          } else {
            "可随时取消、编辑或转向插队"
          }
        }
      }

      for (is_next_turn, item) in next_turn
        .into_iter()
        .map(|i| (true, i))
        .chain(next_step.into_iter().map(|i| (false, i)))
      {
        {
          let item_id = item.id.clone();
          let is_editing = editing_id.read().as_deref() == Some(item_id.as_str());
          let is_busy = busy_id.read().as_deref() == Some(item_id.as_str());
          let sid_save = session_id.clone();
          let sid_steer = session_id.clone();
          let sid_remove = session_id.clone();
          let id_edit_start = item_id.clone();
          let id_save = item_id.clone();
          let id_steer = item_id.clone();
          let id_remove = item_id.clone();
          let original_text = item.text.clone();
          let queue_badge = if is_next_turn {
            locale.pick("下一轮", "Next Turn")
          } else {
            locale.pick("下一步插队", "Steer")
          };

          rsx! {
            div {
              key: "{item.id}",
              class: "rounded border border-border/80 bg-background px-2.5 py-1.5 text-xs space-y-1.5",
              if is_editing {
                div { class: "flex flex-col gap-1.5",
                  Input {
                    size: InputSize::Sm,
                    value: editing_text(),
                    on_value_change: move |v: String| editing_text.set(v),
                  }
                  div { class: "flex justify-end gap-1.5",
                    Button {
                      variant: ButtonVariant::Ghost,
                      size: ButtonSize::Xs,
                      class: "whitespace-nowrap shrink-0",
                      onclick: move |_| editing_id.set(None),
                      "{locale.t(CopyKey::CommonCancel)}"
                    }
                    Button {
                      variant: ButtonVariant::Primary,
                      size: ButtonSize::Xs,
                      class: "whitespace-nowrap shrink-0",
                      loading: is_busy,
                      disabled: editing_text.read().trim().is_empty(),
                      onclick: move |_| {
                        let new_text = editing_text.read().trim().to_string();
                        if new_text.is_empty() {
                          return;
                        }
                        let Some(state) = state else {
                          return;
                        };
                        let sid = sid_save.clone();
                        let iid = id_save.clone();
                        busy_id.set(Some(iid.clone()));
                        spawn(async move {
                          if let Some(client) = state.client.peek().clone() {
                            match client
                              .update_session_queue(
                                sid,
                                iid,
                                QueueAction::Edit {
                                  content: vec![TextPart::new(new_text)],
                                },
                              )
                              .await
                            {
                              Ok(_) => editing_id.set(None),
                              Err(err) => {
                                state.notify(
                                  BannerKind::Error,
                                  format!(
                                    "{}{err}",
                                    locale.pick("编辑排队消息失败：", "Failed to edit queued message: ")
                                  ),
                                );
                              }
                            }
                          }
                          busy_id.set(None);
                        });
                      },
                      "{locale.t(CopyKey::CommonSave)}"
                    }
                  }
                }
              } else {
                div { class: "flex items-center justify-between gap-2",
                  div { class: "flex min-w-0 items-center gap-1.5",
                    Badge {
                      variant: if is_next_turn { BadgeVariant::Secondary } else { BadgeVariant::Info },
                      style: BadgeStyle::Soft,
                      size: BadgeSize::Xs,
                      class: "whitespace-nowrap shrink-0",
                      "{queue_badge}"
                    }
                    span { class: "truncate text-foreground",
                      if item.text.is_empty() {
                        if locale == Locale::EnUs { "(Attachments only)" } else { "(仅附件)" }
                      } else {
                        "{item.text}"
                      }
                    }
                    for att in item.attachments.iter() {
                      Badge { variant: BadgeVariant::Outline, style: BadgeStyle::Outline, size: BadgeSize::Xs,
                        "📎 {att}"
                      }
                    }
                  }
                  div { class: "flex shrink-0 items-center gap-1",
                    if item.editable {
                      Button {
                        variant: ButtonVariant::Ghost,
                        size: ButtonSize::Xs,
                        class: "whitespace-nowrap shrink-0",
                        disabled: is_busy,
                        onclick: move |_| {
                          editing_text.set(original_text.clone());
                          editing_id.set(Some(id_edit_start.clone()));
                        },
                        "{locale.t(CopyKey::CommonEdit)}"
                      }
                    }
                    if is_next_turn && running {
                      Button {
                        variant: ButtonVariant::Soft,
                        size: ButtonSize::Xs,
                        class: "whitespace-nowrap shrink-0",
                        loading: is_busy,
                        onclick: move |_| {
                          let Some(state) = state else {
                            return;
                          };
                          let sid = sid_steer.clone();
                          let iid = id_steer.clone();
                          busy_id.set(Some(iid.clone()));
                          spawn(async move {
                            if let Some(client) = state.client.peek().clone()
                              && let Err(err) = client
                                .update_session_queue(sid, iid, QueueAction::Steer)
                                .await
                            {
                              state.notify(
                                BannerKind::Error,
                                format!(
                                  "{}{err}",
                                  locale.pick("转向插队失败：", "Failed to steer message: ")
                                ),
                              );
                            }
                            busy_id.set(None);
                          });
                        },
                        if locale == Locale::EnUs { "Steer Now" } else { "立即插队" }
                      }
                    }
                    Button {
                      variant: ButtonVariant::Ghost,
                      size: ButtonSize::Xs,
                      class: "whitespace-nowrap shrink-0",
                      disabled: is_busy,
                      onclick: move |_| {
                        let Some(state) = state else {
                          return;
                        };
                        let sid = sid_remove.clone();
                        let iid = id_remove.clone();
                        busy_id.set(Some(iid.clone()));
                        spawn(async move {
                          if let Some(client) = state.client.peek().clone()
                            && let Err(err) = client
                              .update_session_queue(sid, iid, QueueAction::Remove)
                              .await
                          {
                            state.notify(
                              BannerKind::Error,
                              format!(
                                "{}{err}",
                                locale.pick("取消排队消息失败：", "Failed to remove queued message: ")
                              ),
                            );
                          }
                          busy_id.set(None);
                        });
                      },
                      "{locale.t(CopyKey::CommonCancel)}"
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


pub(super) fn build_completion_options(
  trigger: Option<&ComposerTrigger>,
  commands: &[CommandDescriptor],
  skills: &[SkillEntry],
  files: &[FileReferenceCandidate],
  sessions: &[SessionReferenceMentionCandidate],
  locale: Locale,
) -> Vec<CompletionOption> {
  let Some(trig) = trigger else {
    return Vec::new();
  };
  let mut out = Vec::new();
  match trig {
    ComposerTrigger::Slash { query, .. } => {
      let q = query.trim().to_ascii_lowercase();
      for cmd in commands {
        let matched = q.is_empty()
          || cmd.name.to_ascii_lowercase().contains(&q)
          || cmd.description.to_ascii_lowercase().contains(&q);
        if matched {
          let hint = cmd
            .input
            .as_ref()
            .map(|i| format!(" {}", i.hint))
            .unwrap_or_default();
          out.push(CompletionOption {
            id: format!("cmd:{}", cmd.name),
            badge: locale.pick("命令", "Cmd").to_string(),
            title: format!("/{}{hint}", cmd.name),
            subtitle: cmd.description.clone(),
            replacement: format!("/{}", cmd.name),
            append_space: cmd.input.is_some(),
          });
        }
      }
      for skill in skills {
        let matched = q.is_empty()
          || skill.name.to_ascii_lowercase().contains(&q)
          || skill.description.to_ascii_lowercase().contains(&q);
        if matched {
          out.push(CompletionOption {
            id: format!("skill:{}", skill.name),
            badge: "Skill".to_string(),
            title: format!("/{}", skill.name),
            subtitle: skill.description.clone(),
            replacement: format!("/{}", skill.name),
            append_space: true,
          });
        }
      }
    }
    ComposerTrigger::At { quoted, .. } => {
      for file in files.iter().take(10) {
        if let Some(mention) = format_file_mention(file, *quoted) {
          let is_dir = file.kind == "directory";
          out.push(CompletionOption {
            id: format!("file:{}:{}", file.kind, file.path),
            badge: if is_dir {
              locale.pick("目录", "Dir")
            } else {
              locale.pick("文件", "File")
            }
            .to_string(),
            title: if is_dir {
              format!("{}/", file.path)
            } else {
              file.path.clone()
            },
            subtitle: String::new(),
            replacement: mention,
            append_space: !is_dir,
          });
        }
      }
      for sess in sessions.iter().take(6) {
        let label = sess
          .display_title
          .as_deref()
          .unwrap_or(sess.label.as_str())
          .to_string();
        let subtitle = if sess.same_workspace {
          locale.pick("当前工作区", "Current workspace").to_string()
        } else {
          sess.cwd.clone().unwrap_or_default()
        };
        out.push(CompletionOption {
          id: format!("sess:{}", sess.session_id),
          badge: locale.pick("会话", "Session").to_string(),
          title: label,
          subtitle,
          replacement: sess.mention.clone(),
          append_space: true,
        });
      }
    }
  }
  out.truncate(14);
  out
}


/// Visual staged-attachment strip showing image thumbnails, file sizes, upload progress,
/// and per-item retry / remove controls.
#[component]
pub fn AttachmentDock(
  items: Vec<AttachmentItem>,
  on_remove: EventHandler<String>,
  on_retry: EventHandler<String>,
) -> Element {
  let locale = try_use_context::<AppState>()
    .map(|s| (s.locale)())
    .unwrap_or(Locale::ZhCn);
  if items.is_empty() {
    return rsx! {};
  }
  rsx! {
    div { class: "flex flex-wrap items-center gap-2",
      for item in items.into_iter() {
        {
          let lid_remove = item.local_id.clone();
          let lid_retry = item.local_id.clone();
          let size_text = format_byte_size(item.size_bytes);
          let is_failed = item.is_failed();
          let card_cls = if is_failed {
            "flex max-w-xs items-center gap-2 rounded-lg border border-destructive/60 bg-destructive/5 px-2 py-1.5 text-xs"
          } else {
            "flex max-w-xs items-center gap-2 rounded-lg border border-border bg-muted/40 px-2 py-1.5 text-xs"
          };
          rsx! {
            div { key: "{item.local_id}", class: "{card_cls}",
              if let Some(thumb) = item.preview_data_uri.as_deref() {
                img {
                  src: "{thumb}",
                  alt: "{item.name}",
                  class: "h-9 w-9 shrink-0 rounded object-cover border border-border bg-background",
                }
              } else {
                div { class: "flex h-9 w-9 shrink-0 items-center justify-center rounded border border-border bg-background text-sm",
                  match item.kind {
                    AttachmentKind::Image { .. } => "🖼️",
                    AttachmentKind::File => "📎",
                  }
                }
              }
              div { class: "min-w-0 flex-1",
                div { class: "truncate font-medium text-foreground", title: "{item.name}", "{item.name}" }
                div { class: "flex items-center gap-1.5 text-[10px] text-muted-foreground",
                  span { "{size_text}" }
                  match &item.status {
                    AttachmentStatus::Queued => rsx! {
                      span {
                        if locale == Locale::EnUs { "· Queued" } else { "· 等待上传" }
                      }
                    },
                    AttachmentStatus::Uploading => rsx! {
                      span { class: "inline-flex items-center gap-1 text-primary",
                        Spinner { size: SpinnerSize::Sm }
                        if locale == Locale::EnUs { "Uploading" } else { "上传中" }
                      }
                    },
                    AttachmentStatus::Uploaded { .. } => rsx! {
                      span { class: "text-emerald-600 dark:text-emerald-400",
                        if locale == Locale::EnUs { "· Ready" } else { "· 已就绪" }
                      }
                    },
                    AttachmentStatus::Failed { error } => rsx! {
                      span { class: "truncate text-destructive", title: "{error}",
                        if locale == Locale::EnUs { "· Failed: {error}" } else { "· 失败：{error}" }
                      }
                    },
                  }
                }
              }
              if is_failed && item.bytes.is_some() {
                Button {
                  variant: ButtonVariant::Outline,
                  size: ButtonSize::Xs,
                  class: "whitespace-nowrap shrink-0",
                  onclick: move |_| on_retry.call(lid_retry.clone()),
                  if locale == Locale::EnUs { "Retry" } else { "重试" }
                }
              }
              button {
                r#type: "button",
                class: "shrink-0 rounded p-0.5 text-muted-foreground hover:bg-accent hover:text-foreground",
                "aria-label": locale.pick("移除附件", "Remove attachment"),
                onclick: move |_| on_remove.call(lid_remove.clone()),
                "✕"
              }
            }
          }
        }
      }
    }
  }
}
