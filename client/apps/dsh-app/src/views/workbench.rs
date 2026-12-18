//! Dockable right multi-tab workbench for desktop and responsive mobile Sheet:
//! - Workspace file browser tab (`workspaceFiles/*`)
//! - Multiple concurrent rich file preview tabs via shared [`FilePreviewPane`]
//! - Unified turn diff tabs (`GET /api/changes.diff`)
//! - Sidechat tabs (`sidechat/{fork,archiveUnused}`)

use dioxus::prelude::*;
use dioxus_shadcn::{
  Alert, AlertDescription, AlertStyle, AlertVariant, Badge, BadgeSize, BadgeStyle, BadgeVariant,
  Button, ButtonSize, ButtonVariant, Spinner, SpinnerSize, Textarea, TextareaSize,
};
use dsh_client_rs::{
  PromptContentPart, PromptMode, SessionAddress, SessionFollowRequest, SessionPromptRequest,
  SidechatForkRequest, WorkspaceFileDiff,
};
use uuid::Uuid;

use crate::i18n::{CopyKey, Locale};
use crate::markdown::MarkdownView;
use crate::state::{AppState, BannerKind};
use crate::transcript::{TranscriptEntry, TranscriptState};
use crate::views::chat::DiffHunksView;
pub use crate::views::file_preview::{
  CsvTablePreview, FilePreviewPane, JsonTreePreview, MAX_IMAGE_PREVIEW_BYTES,
  encode_image_data_uri, encode_image_data_uri_for, image_mime_for_path,
};
use crate::views::files::WorkspaceFilesPanel;

fn short_tab_title(path: &str) -> String {
  let trimmed = path.trim_end_matches('/');
  match trimmed.rsplit_once('/') {
    Some((_, name)) if !name.is_empty() => name.to_string(),
    _ if !trimmed.is_empty() => trimmed.to_string(),
    _ => "文件".to_string(),
  }
}

/// Content kind hosted by one right-workbench tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkbenchTabKind {
  FilesBrowser,
  File {
    path: String,
  },
  Diff {
    seq: u64,
    index: usize,
    display: String,
  },
  Sidechat {
    side_session_id: String,
  },
}

/// One open tab in the dockable right workbench.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkbenchTab {
  pub id: String,
  pub title: String,
  pub kind: WorkbenchTabKind,
}

/// Width presets for the docked desktop right panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkbenchWidth {
  Compact,
  Medium,
  Wide,
}

impl WorkbenchWidth {
  pub const fn label(self) -> &'static str {
    self.label_for(Locale::ZhCn)
  }

  pub const fn label_for(self, locale: Locale) -> &'static str {
    match (locale, self) {
      (Locale::ZhCn, Self::Compact) => "窄",
      (Locale::ZhCn, Self::Medium) => "中",
      (Locale::ZhCn, Self::Wide) => "宽",
      (Locale::EnUs, Self::Compact) => "S",
      (Locale::EnUs, Self::Medium) => "M",
      (Locale::EnUs, Self::Wide) => "L",
    }
  }

  pub const fn class(self) -> &'static str {
    match self {
      Self::Compact => "w-[360px]",
      Self::Medium => "w-[480px]",
      Self::Wide => "w-[640px]",
    }
  }

  pub const fn cycle(self) -> Self {
    match self {
      Self::Compact => Self::Medium,
      Self::Medium => Self::Wide,
      Self::Wide => Self::Compact,
    }
  }
}

/// Complete multi-tab state for the right-side workbench panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkbenchState {
  pub open: bool,
  pub width: WorkbenchWidth,
  pub tabs: Vec<WorkbenchTab>,
  pub active_tab_id: Option<String>,
}

impl Default for WorkbenchState {
  fn default() -> Self {
    Self {
      open: false,
      width: WorkbenchWidth::Medium,
      tabs: Vec::new(),
      active_tab_id: None,
    }
  }
}

impl WorkbenchState {
  /// Open (or focus) the workspace file tree browser tab.
  pub fn open_browser(&mut self) {
    let id = "browser".to_string();
    if !self.tabs.iter().any(|t| t.id == id) {
      self.tabs.insert(
        0,
        WorkbenchTab {
          id: id.clone(),
          title: "文件树".to_string(),
          kind: WorkbenchTabKind::FilesBrowser,
        },
      );
    }
    self.active_tab_id = Some(id);
    self.open = true;
  }

  /// Open (or focus) a workspace file preview tab (text or image).
  pub fn open_file(&mut self, path: String) {
    let id = format!("file:{path}");
    if !self.tabs.iter().any(|t| t.id == id) {
      self.tabs.push(WorkbenchTab {
        id: id.clone(),
        title: short_tab_title(&path),
        kind: WorkbenchTabKind::File { path },
      });
    }
    self.active_tab_id = Some(id);
    self.open = true;
  }

  /// Open (or focus) a unified diff tab for one changed file.
  pub fn open_diff(&mut self, seq: u64, index: usize, display: String) {
    let id = format!("diff:{seq}:{index}");
    if !self.tabs.iter().any(|t| t.id == id) {
      self.tabs.push(WorkbenchTab {
        id: id.clone(),
        title: format!("Diff · {}", short_tab_title(&display)),
        kind: WorkbenchTabKind::Diff {
          seq,
          index,
          display,
        },
      });
    }
    self.active_tab_id = Some(id);
    self.open = true;
  }

  /// Open (or focus) a Sidechat tab following an isolated side conversation.
  pub fn open_sidechat(&mut self, side_session_id: String, title: Option<String>) {
    let id = format!("sidechat:{side_session_id}");
    if !self.tabs.iter().any(|t| t.id == id) {
      let short: String = side_session_id.chars().take(8).collect();
      let label = title
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| format!("支线 · {short}"));
      self.tabs.push(WorkbenchTab {
        id: id.clone(),
        title: label,
        kind: WorkbenchTabKind::Sidechat { side_session_id },
      });
    }
    self.active_tab_id = Some(id);
    self.open = true;
  }

  /// Collect all currently open sidechat session ids (used to call `sidechat/archiveUnused` on reset).
  pub fn sidechat_session_ids(&self) -> Vec<String> {
    self
      .tabs
      .iter()
      .filter_map(|tab| match &tab.kind {
        WorkbenchTabKind::Sidechat { side_session_id } => Some(side_session_id.clone()),
        _ => None,
      })
      .collect()
  }

  /// Close one tab by id, returning the closed tab and falling back to an adjacent tab.
  pub fn close_tab(&mut self, id: &str) -> Option<WorkbenchTab> {
    let pos = self.tabs.iter().position(|t| t.id == id)?;
    let removed = self.tabs.remove(pos);
    if self.active_tab_id.as_deref() == Some(id) {
      self.active_tab_id = self
        .tabs
        .get(pos)
        .or_else(|| pos.checked_sub(1).and_then(|p| self.tabs.get(p)))
        .map(|t| t.id.clone());
    }
    if self.tabs.is_empty() {
      self.open = false;
    }
    Some(removed)
  }

  /// Reset tabs when switching sessions while preserving open/width preference.
  pub fn reset_for_session(&mut self) {
    self.tabs.clear();
    self.active_tab_id = None;
    if self.open {
      self.open_browser();
    }
  }

  pub fn active_tab(&self) -> Option<&WorkbenchTab> {
    let active_id = self.active_tab_id.as_deref()?;
    self.tabs.iter().find(|t| t.id == active_id)
  }
}

/// Multi-tab right workbench body reusable inside both the docked desktop pane and mobile Sheet.
#[component]
pub fn RightWorkbenchPanel(
  session_id: String,
  mut workbench: Signal<WorkbenchState>,
  #[props(default)] show_width_toggle: bool,
) -> Element {
  let state = try_use_context::<AppState>();
  let locale = state
    .as_ref()
    .map(|s| (s.locale)())
    .unwrap_or(Locale::ZhCn);
  let mut forking_side = use_signal(|| false);
  let wb = workbench.read().clone();
  let active_tab = wb.active_tab().cloned();
  let sid_for_fork = session_id.clone();

  rsx! {
    div { class: "flex h-full min-h-0 flex-col bg-card/60 overflow-hidden",
      // Top tab bar + actions
      div { class: "flex items-center justify-between gap-1.5 border-b border-border bg-card px-2 py-1.5 shrink-0",
        div { class: "flex min-w-0 flex-1 items-center gap-1 overflow-x-auto",
          for tab in wb.tabs.iter() {
            {
              let tid = tab.id.clone();
              let tid_close = tab.id.clone();
              let is_active = wb.active_tab_id.as_deref() == Some(tab.id.as_str());
              let tab_display_title = match &tab.kind {
                WorkbenchTabKind::FilesBrowser => locale.t(CopyKey::WbFilesTree).to_string(),
                WorkbenchTabKind::Sidechat { side_session_id } => {
                  if let Some(rest) = tab.title.strip_prefix("支线 · ") {
                    format!("{} · {rest}", locale.t(CopyKey::ChatSidechat))
                  } else if tab.title.trim().is_empty() {
                    let short: String = side_session_id.chars().take(8).collect();
                    format!("{} · {short}", locale.t(CopyKey::ChatSidechat))
                  } else {
                    tab.title.clone()
                  }
                }
                WorkbenchTabKind::File { path } if path.trim_matches('/').is_empty() => {
                  locale.pick("文件", "File").to_string()
                }
                _ => tab.title.clone(),
              };
              let tab_cls = if is_active {
                "group inline-flex shrink-0 items-center gap-1 rounded border border-primary/40 bg-accent px-2 py-1 text-[11px] font-medium text-accent-foreground"
              } else {
                "group inline-flex shrink-0 items-center gap-1 rounded border border-transparent px-2 py-1 text-[11px] text-muted-foreground hover:bg-accent/50 hover:text-foreground"
              };
              rsx! {
                div { key: "{tab.id}", class: "{tab_cls}",
                  button {
                    r#type: "button",
                    class: "max-w-32 truncate dsh-mono",
                    onclick: move |_| {
                      workbench.write().active_tab_id = Some(tid.clone());
                    },
                    "{tab_display_title}"
                  }
                  button {
                    r#type: "button",
                    title: locale.pick("关闭标签", "Close tab"),
                    class: "rounded px-0.5 text-[10px] opacity-60 hover:bg-background hover:opacity-100",
                    onclick: move |_| {
                      if let Some(WorkbenchTab {
                        kind: WorkbenchTabKind::Sidechat { side_session_id },
                        ..
                      }) = workbench.write().close_tab(&tid_close)
                      {
                        spawn(async move {
                          if let Some(state) = state
                            && let Some(client) = state.client.peek().clone()
                          {
                            let _ = client.archive_unused_sidechat(side_session_id).await;
                          }
                        });
                      }
                    },
                    "✕"
                  }
                }
              }
            }
          }
          Button {
            variant: ButtonVariant::Ghost,
            size: ButtonSize::Xs,
            class: "whitespace-nowrap shrink-0",
            onclick: move |_| workbench.write().open_browser(),
            "{locale.t(CopyKey::WbAddBrowser)}"
          }
          Button {
            variant: ButtonVariant::Ghost,
            size: ButtonSize::Xs,
            class: "whitespace-nowrap shrink-0",
            loading: forking_side(),
            onclick: move |_| {
              let source_sid = sid_for_fork.clone();
              forking_side.set(true);
              spawn(async move {
                if let Some(state) = state
                  && let Some(client) = state.client.peek().clone()
                {
                  let loc = *state.locale.peek();
                  match client
                    .fork_sidechat(SidechatForkRequest {
                      session_id: source_sid,
                      title_prefix: Some(loc.pick("支线问答", "Sidechat").to_string()),
                    })
                    .await
                  {
                    Ok(forked) => {
                      workbench.write().open_sidechat(forked.session_id, None);
                    }
                    Err(err) => {
                      state.notify(
                        BannerKind::Error,
                        format!("{}{err}", loc.pick("创建支线问答失败：", "Failed to create sidechat: ")),
                      );
                    }
                  }
                }
                forking_side.set(false);
              });
            },
            "{locale.t(CopyKey::WbAddSidechat)}"
          }
        }

        div { class: "flex shrink-0 items-center gap-1",
          if show_width_toggle {
            Button {
              variant: ButtonVariant::Ghost,
              size: ButtonSize::Xs,
              class: "whitespace-nowrap shrink-0",
              title: locale.pick("切换工作台宽度", "Cycle workbench width"),
              onclick: move |_| {
                let mut w = workbench.write();
                w.width = w.width.cycle();
              },
              if locale == Locale::EnUs {
                "W:{wb.width.label_for(locale)}"
              } else {
                "宽:{wb.width.label_for(locale)}"
              }
            }
          }
          Button {
            variant: ButtonVariant::Ghost,
            size: ButtonSize::Xs,
            class: "whitespace-nowrap shrink-0",
            onclick: move |_| {
              workbench.write().open = false;
            },
            "{locale.t(CopyKey::WbCollapse)}"
          }
        }
      }

      // Active tab body
      div { class: "min-h-0 flex-1 overflow-hidden",
        match active_tab {
          Some(WorkbenchTab {
            kind: WorkbenchTabKind::FilesBrowser,
            ..
          }) => rsx! {
            div { class: "h-full p-2.5 overflow-hidden",
              WorkspaceFilesPanel {
                session_id: session_id.clone(),
                compact: true,
                on_select_file: move |path: String| {
                  workbench.write().open_file(path);
                },
              }
            }
          },
          Some(WorkbenchTab {
            id,
            kind: WorkbenchTabKind::File { path },
            ..
          }) => rsx! {
            FilePreviewPane {
              key: "{id}",
              session_id: session_id.clone(),
              path,
              show_mention_and_download: false,
              on_navigate_file: move |next_path: String| {
                workbench.write().open_file(next_path);
              },
            }
          },
          Some(WorkbenchTab {
            id,
            kind: WorkbenchTabKind::Diff {
              seq,
              index,
              display,
            },
            ..
          }) => rsx! {
            WorkbenchDiffTab {
              key: "{id}",
              session_id: session_id.clone(),
              seq,
              index,
              display,
              on_open_file: move |path: String| {
                workbench.write().open_file(path);
              },
            }
          },
          Some(WorkbenchTab {
            id,
            kind: WorkbenchTabKind::Sidechat { side_session_id },
            ..
          }) => rsx! {
            WorkbenchSidechatTab {
              key: "{id}",
              side_session_id,
            }
          },
          None => rsx! {
            div { class: "flex h-full flex-col items-center justify-center gap-2 p-6 text-center text-xs text-muted-foreground",
              span { "{locale.t(CopyKey::WbEmpty)}" }
              Button {
                variant: ButtonVariant::Outline,
                size: ButtonSize::Xs,
                onclick: move |_| workbench.write().open_browser(),
                "{locale.t(CopyKey::WbFilesTree)}"
              }
            }
          },
        }
      }
    }
  }
}

#[component]
fn WorkbenchDiffTab(
  session_id: String,
  seq: u64,
  index: usize,
  display: String,
  on_open_file: EventHandler<String>,
) -> Element {
  let state = use_context::<AppState>();
  let locale = try_use_context::<AppState>()
    .map(|s| (s.locale)())
    .unwrap_or(Locale::ZhCn);
  let mut diff = use_signal(|| None::<WorkspaceFileDiff>);
  let mut loading = use_signal(|| true);
  let mut error_msg = use_signal(|| None::<String>);

  let sid_eff = session_id.clone();
  use_effect(use_reactive((&sid_eff, &seq, &index), move |(sid, s, idx)| {
    loading.set(true);
    error_msg.set(None);
    spawn(async move {
      if let Some(client) = state.client.peek().clone() {
        let loc = *state.locale.peek();
        match client.workspace_changes_diff(&sid, s, idx).await {
          Ok(Some(d)) => diff.set(Some(d)),
          Ok(None) => error_msg.set(Some(
            loc
              .pick(
                "该改动对比已过期或不可用（服务端会话已释放）。",
                "This diff is expired or unavailable (released on the server).",
              )
              .to_string(),
          )),
          Err(err) => error_msg.set(Some(format!(
            "{}{err}",
            loc.pick("读取 Diff 失败：", "Failed to load diff: ")
          ))),
        }
      }
      loading.set(false);
    });
  }));

  rsx! {
    div { class: "flex h-full min-h-0 flex-col overflow-hidden",
      div { class: "flex items-center justify-between gap-2 border-b border-border bg-muted/30 px-3 py-1.5 text-xs shrink-0",
        span { class: "truncate dsh-mono text-foreground", "{display}" }
        if let Some(d) = diff.read().clone() {
          {
            let file_path = match &d {
              WorkspaceFileDiff::Text { path, .. }
              | WorkspaceFileDiff::Binary { path, .. }
              | WorkspaceFileDiff::Oversized { path, .. } => path.clone(),
            };
            rsx! {
              Button {
                variant: ButtonVariant::Outline,
                size: ButtonSize::Xs,
                class: "whitespace-nowrap shrink-0",
                onclick: move |_| on_open_file.call(file_path.clone()),
                {locale.pick("打开完整文件", "Open Full File")}
              }
            }
          }
        }
      }
      div { class: "min-h-0 flex-1 overflow-auto",
        if loading() {
          div { class: "flex items-center justify-center gap-2 py-12 text-xs text-muted-foreground",
            Spinner { size: SpinnerSize::Sm }
            span { {locale.pick("正在计算 Unified Diff...", "Computing unified diff...")} }
          }
        } else if let Some(err) = error_msg.read().clone() {
          div { class: "p-4 text-xs text-destructive", "{err}" }
        } else if let Some(d) = diff.read().clone() {
          DiffHunksView { diff: d }
        }
      }
    }
  }
}

#[component]
fn WorkbenchSidechatTab(side_session_id: String) -> Element {
  let state = use_context::<AppState>();
  let locale = (state.locale)();
  let mut side_transcript = use_signal(|| TranscriptState::new(side_session_id.clone()));
  let mut follow_gen = use_signal(|| 0u64);
  let mut draft = use_signal(String::new);
  let mut sending = use_signal(|| false);
  let mut err_msg = use_signal(|| None::<String>);

  let sid_eff = side_session_id.clone();
  use_effect(use_reactive((&sid_eff,), move |(sid,)| {
    let next_gen = follow_gen.peek().wrapping_add(1);
    follow_gen.set(next_gen);
    side_transcript.set(TranscriptState::new(sid.clone()));
    err_msg.set(None);
    spawn(async move {
      let Some(client) = state.client.peek().clone() else {
        return;
      };
      let req = SessionFollowRequest {
        address: SessionAddress::session(sid.clone()),
        max_messages: Some(40),
        turn_window: None,
        activate: Some(true),
        assistant_stream: Some(true),
      };
      match client.follow_session(req).await {
        Ok(mut stream) => {
          while let Some(item) = stream.next_item().await {
            if *follow_gen.peek() != next_gen {
              return;
            }
            match item {
              Ok(frame) => side_transcript.write().apply_follow_frame(frame),
              Err(err) => {
                let loc = *state.locale.peek();
                err_msg.set(Some(format!(
                  "{}{err}",
                  loc.pick("支线流中断：", "Sidechat stream interrupted: ")
                )));
                break;
              }
            }
          }
        }
        Err(err) => {
          let loc = *state.locale.peek();
          err_msg.set(Some(format!(
            "{}{err}",
            loc.pick("订阅支线会话失败：", "Failed to follow sidechat session: ")
          )));
        }
      }
    });
  }));

  let cur = side_transcript.read().clone();
  let sid_send = side_session_id.clone();
  let sid_stop = side_session_id.clone();
  let sid_promote = side_session_id.clone();
  let short_id: String = side_session_id.chars().take(10).collect();

  rsx! {
    div { class: "flex h-full min-h-0 flex-col overflow-hidden",
      div { class: "flex items-center justify-between gap-2 border-b border-border bg-muted/20 px-3 py-1.5 shrink-0",
        div { class: "flex min-w-0 items-center gap-1.5",
          Badge { variant: BadgeVariant::Info, style: BadgeStyle::Soft, size: BadgeSize::Xs,
            "{locale.t(CopyKey::ChatSidechat)}"
          }
          span { class: "truncate text-xs font-medium text-foreground",
            {cur.title.clone().unwrap_or_else(|| format!("{} · {short_id}", locale.pick("支线问答", "Sidechat")))}
          }
          if cur.running {
            Spinner { size: SpinnerSize::Sm }
          }
        }
        Button {
          variant: ButtonVariant::Ghost,
          size: ButtonSize::Xs,
          class: "whitespace-nowrap shrink-0",
          onclick: move |_| {
            let mut snap = state.snapshot;
            snap.write().active_session_id = Some(sid_promote.clone());
          },
          "{locale.t(CopyKey::WbOpenInMain)}"
        }
      }

      if let Some(err) = err_msg.read().clone() {
        div { class: "p-2 shrink-0",
          Alert { variant: AlertVariant::Destructive, style: AlertStyle::Soft, class: "p-2",
            AlertDescription { class: "text-xs", "{err}" }
          }
        }
      }

      div { class: "min-h-0 flex-1 overflow-y-auto px-3 py-2.5 space-y-2.5",
        if cur.entries.is_empty() && cur.streaming.is_none() {
          div { class: "rounded-md border border-dashed border-border p-3 text-xs text-muted-foreground leading-relaxed",
            {locale.pick(
              "支线问答已继承当前主会话上下文快照。在这里独立追问不会污染主会话；若未发言直接关闭标签，服务端会自动归档清理空支线。",
              "Sidechat inherits a snapshot of the main session context. Follow-up questions here will not pollute the main session; closing an unused tab archives it automatically on the server.",
            )}
          }
        }
        for entry in cur.entries.iter() {
          match entry {
            TranscriptEntry::User { seq, text, .. } => rsx! {
              div { key: "side-u-{seq}", class: "flex justify-end",
                div { class: "max-w-[90%] rounded-lg border border-primary/25 bg-primary/10 px-3 py-2 text-xs text-foreground dsh-pre",
                  "{text}"
                }
              }
            },
            TranscriptEntry::Assistant { seq, text, reasoning, tool_calls, .. } => rsx! {
              div { key: "side-a-{seq}", class: "rounded-lg border border-border bg-card px-3 py-2 text-xs text-foreground space-y-1.5",
                if let Some(r) = reasoning
                  && !r.trim().is_empty()
                {
                  div { class: "border-l-2 border-primary/40 pl-2 text-[11px] text-muted-foreground dsh-pre",
                    "{r}"
                  }
                }
                if !text.trim().is_empty() {
                  MarkdownView { content: text.clone() }
                }
                if !tool_calls.is_empty() {
                  div { class: "flex flex-wrap gap-1 pt-0.5",
                    for tc in tool_calls.iter() {
                      Badge { key: "{tc.id}", variant: BadgeVariant::Secondary, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                        "🔧 {tc.name}"
                      }
                    }
                  }
                }
              }
            },
            TranscriptEntry::SystemNote { seq, label, detail } => rsx! {
              div { key: "side-n-{seq}", class: "text-[11px] text-muted-foreground",
                "• {label}: {detail}"
              }
            },
            _ => rsx! {},
          }
        }
        if let Some(stream_draft) = cur.streaming.clone() {
          div { class: "rounded-lg border border-primary/30 bg-card px-3 py-2 text-xs text-foreground space-y-1.5",
            if !stream_draft.reasoning.is_empty() {
              div { class: "border-l-2 border-primary/40 pl-2 text-[11px] text-muted-foreground dsh-pre",
                "{stream_draft.reasoning}"
              }
            }
            if !stream_draft.text.is_empty() {
              MarkdownView { content: stream_draft.text, streaming: true }
            }
          }
        }
      }

      div { class: "border-t border-border bg-card p-2 space-y-1.5 shrink-0",
        Textarea {
          size: TextareaSize::Sm,
          class: "min-h-14 text-xs",
          placeholder: "{locale.t(CopyKey::WbSidechatPlaceholder)}",
          value: draft(),
          on_value_change: move |v: String| draft.set(v),
        }
        div { class: "flex items-center justify-end gap-1.5",
          if cur.running {
            Button {
              variant: ButtonVariant::Destructive,
              size: ButtonSize::Xs,
              onclick: move |_| {
                let sid = sid_stop.clone();
                spawn(async move {
                  if let Some(client) = state.client.peek().clone() {
                    let _ = client.cancel_session(sid).await;
                  }
                });
              },
              "{locale.t(CopyKey::CommonStop)}"
            }
          }
          Button {
            variant: ButtonVariant::Primary,
            size: ButtonSize::Xs,
            loading: sending(),
            disabled: draft.read().trim().is_empty() || sending(),
            onclick: move |_| {
              let text = draft.read().trim().to_string();
              if text.is_empty() {
                return;
              }
              let sid = sid_send.clone();
              sending.set(true);
              err_msg.set(None);
              spawn(async move {
                if let Some(client) = state.client.peek().clone() {
                  let req = SessionPromptRequest {
                    request_id: format!("side-{}", Uuid::new_v4()),
                    session_id: sid,
                    mode: PromptMode::Queue,
                    content: vec![PromptContentPart::text(text)],
                    client_time_zone: None,
                  };
                  match client.prompt_session(req).await {
                    Ok(_) => draft.set(String::new()),
                    Err(err) => {
                      let loc = *state.locale.peek();
                      err_msg.set(Some(format!(
                        "{}{err}",
                        loc.pick("发送支线消息失败：", "Failed to send sidechat message: ")
                      )));
                    }
                  }
                }
                sending.set(false);
              });
            },
            "{locale.t(CopyKey::WbSidechatSend)}"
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
  fn manages_multi_tab_lifecycle_dedup_and_closing() {
    let mut wb = WorkbenchState::default();
    assert!(!wb.open);

    wb.open_file("src/main.rs".to_string());
    wb.open_file("src/main.rs".to_string()); // dedup
    wb.open_diff(12, 0, "src/lib.rs".to_string());
    wb.open_sidechat("side-001".to_string(), Some("支线 · 1".to_string()));
    wb.open_sidechat("side-001".to_string(), None); // dedup
    wb.open_browser();

    assert!(wb.open);
    assert_eq!(wb.tabs.len(), 4);
    assert_eq!(wb.sidechat_session_ids(), vec!["side-001".to_string()]);
    assert_eq!(wb.active_tab_id.as_deref(), Some("browser"));

    let closed = wb.close_tab("sidechat:side-001");
    assert!(matches!(
      closed,
      Some(WorkbenchTab {
        kind: WorkbenchTabKind::Sidechat { ref side_session_id },
        ..
      }) if side_session_id == "side-001"
    ));

    wb.close_tab("browser");
    assert_eq!(wb.tabs.len(), 2);
    assert_eq!(wb.active_tab_id.as_deref(), Some("file:src/main.rs"));

    wb.close_tab("file:src/main.rs");
    assert_eq!(wb.active_tab_id.as_deref(), Some("diff:12:0"));

    wb.close_tab("diff:12:0");
    assert!(!wb.open);
    assert!(wb.active_tab_id.is_none());
  }

  #[test]
  fn validates_image_mime_and_size_bounds_and_encodes_base64() {
    assert_eq!(image_mime_for_path("pic.PNG"), Some("image/png"));
    assert_eq!(image_mime_for_path("photo.jpeg"), Some("image/jpeg"));
    assert_eq!(image_mime_for_path("anim.webp"), Some("image/webp"));
    // SVG is intentionally rejected for inline img data URI security.
    assert_eq!(image_mime_for_path("icon.svg"), None);
    assert_eq!(image_mime_for_path("src/main.rs"), None);

    let uri = encode_image_data_uri("image/png", b"hello").unwrap();
    assert_eq!(uri, "data:image/png;base64,aGVsbG8=");

    assert!(encode_image_data_uri("image/svg+xml", b"<svg/>").is_err());
    assert!(encode_image_data_uri("image/png", &[]).is_err());
    let oversized = vec![0u8; MAX_IMAGE_PREVIEW_BYTES + 1];
    assert!(encode_image_data_uri("image/png", &oversized).is_err());
  }
}
