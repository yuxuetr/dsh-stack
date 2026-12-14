//! Dockable right multi-tab workbench for desktop and responsive mobile Sheet:
//! - Workspace file browser tab (`workspaceFiles/*`)
//! - Multiple concurrent text file & binary image preview tabs (`read_workspace_file` / `read_workspace_file_bytes`)
//! - Live remote file change notification (`watch_workspace_file`)
//! - Unified turn diff tabs (`GET /api/changes.diff`)

use dioxus::prelude::*;
use dioxus_shadcn::{
  Alert, AlertDescription, AlertStyle, AlertVariant, Badge, BadgeSize, BadgeStyle, BadgeVariant,
  Button, ButtonSize, ButtonVariant, Dialog, DialogClose, DialogContent, DialogOverlay,
  DialogTitle, Spinner, SpinnerSize, Textarea, TextareaSize,
};
use dsh_client_rs::{
  PromptContentPart, PromptMode, SessionAddress, SessionFollowRequest, SessionPromptRequest,
  SidechatForkRequest, WorkspaceByteRange, WorkspaceByteReadOptions, WorkspaceFileChange,
  WorkspaceFileDiff, WorkspaceFileRange, WorkspaceFileText, WorkspaceFileWatchFrame,
};
use uuid::Uuid;

use crate::clipboard;
use crate::download;
use crate::i18n::{CopyKey, Locale};
use crate::markdown::{HighlightedCodeView, MarkdownView};
use crate::state::{AppState, BannerKind};
use crate::syntax::{
  MAX_PDF_PREVIEW_BYTES, SyntaxLang, delimited_table_kind, encode_pdf_data_uri, is_json_path,
  is_pdf_path, parse_delimited_table,
};
use crate::transcript::{TranscriptEntry, TranscriptState};
use crate::views::chat::DiffHunksView;
use crate::views::files::WorkspaceFilesPanel;

/// Hard binary preview ceiling (5 MiB) to protect desktop WebView and browser WASM memory.
pub const MAX_IMAGE_PREVIEW_BYTES: usize = 5 * 1024 * 1024;

const FILE_PAGE_LINES: u64 = 250;

/// Supported safe raster image MIME types (SVG intentionally excluded to avoid embedded script risks).
pub fn image_mime_for_path(path: &str) -> Option<&'static str> {
  let lower = path.trim().to_ascii_lowercase();
  if lower.ends_with(".png") {
    Some("image/png")
  } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
    Some("image/jpeg")
  } else if lower.ends_with(".webp") {
    Some("image/webp")
  } else if lower.ends_with(".gif") {
    Some("image/gif")
  } else {
    None
  }
}

/// Encode image bytes into a bounded RFC 2397 data URI without invoking JS `eval`.
pub fn encode_image_data_uri(mime: &str, bytes: &[u8]) -> Result<String, String> {
  encode_image_data_uri_for(mime, bytes, Locale::ZhCn)
}

/// Encode image bytes into a bounded RFC 2397 data URI with localized validation errors.
pub fn encode_image_data_uri_for(
  mime: &str,
  bytes: &[u8],
  locale: Locale,
) -> Result<String, String> {
  if !matches!(
    mime,
    "image/png" | "image/jpeg" | "image/webp" | "image/gif"
  ) {
    return Err(format!(
      "{}{mime}",
      locale.pick("不支持的图片预览 MIME 类型：", "Unsupported image preview MIME type: ")
    ));
  }
  if bytes.is_empty() {
    return Err(locale.pick("图片文件为空", "Image file is empty").to_string());
  }
  if bytes.len() > MAX_IMAGE_PREVIEW_BYTES {
    let msg = if locale == Locale::EnUs {
      format!(
        "Image size ({} bytes) exceeds the 5 MiB safe preview limit",
        bytes.len()
      )
    } else {
      format!(
        "图片大小（{} 字节）超过 5 MiB 安全预览上限",
        bytes.len()
      )
    };
    return Err(msg);
  }
  let encoded = base64_encode(bytes);
  Ok(format!("data:{mime};base64,{encoded}"))
}

fn base64_encode(input: &[u8]) -> String {
  const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
  let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
  for chunk in input.chunks(3) {
    let b0 = chunk[0];
    let b1 = chunk.get(1).copied().unwrap_or(0);
    let b2 = chunk.get(2).copied().unwrap_or(0);
    out.push(TABLE[(b0 >> 2) as usize] as char);
    out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
    if chunk.len() > 1 {
      out.push(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
    } else {
      out.push('=');
    }
    if chunk.len() > 2 {
      out.push(TABLE[(b2 & 0x3f) as usize] as char);
    } else {
      out.push('=');
    }
  }
  out
}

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
            WorkbenchFileTab {
              key: "{id}",
              session_id: session_id.clone(),
              path,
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

#[derive(Debug, Clone)]
enum FileTabPayload {
  Text(WorkspaceFileText),
  Image {
    data_uri: String,
    mime: &'static str,
    bytes: usize,
    version: String,
  },
  Pdf {
    data_uri: String,
    bytes: usize,
    version: String,
    raw_bytes: Vec<u8>,
  },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TextPreviewMode {
  Structured,
  Source,
}

#[component]
fn WorkbenchFileTab(session_id: String, path: String) -> Element {
  let state = use_context::<AppState>();
  let locale = try_use_context::<AppState>()
    .map(|s| (s.locale)())
    .unwrap_or(Locale::ZhCn);
  let mut payload = use_signal(|| None::<FileTabPayload>);
  let mut loading = use_signal(|| true);
  let mut error_msg = use_signal(|| None::<String>);
  let mut remote_notice = use_signal(|| None::<String>);
  let mut reload_tick = use_signal(|| 0u64);
  let mut watch_seq = use_signal(|| 0u64);
  let mut text_mode = use_signal(|| TextPreviewMode::Structured);
  let mut lightbox_open = use_signal(|| false);

  let sid_load = session_id.clone();
  let path_load = path.clone();
  use_effect(use_reactive(
    (&sid_load, &path_load, &reload_tick),
    move |(sid, p, _tick)| {
      loading.set(true);
      error_msg.set(None);
      remote_notice.set(None);
      spawn(async move {
        let Some(client) = state.client.peek().clone() else {
          loading.set(false);
          return;
        };
        let loc = *state.locale.peek();
        if let Some(mime) = image_mime_for_path(&p) {
          let opts = WorkspaceByteReadOptions {
            range: Some(WorkspaceByteRange {
              offset: Some(0),
              length: Some((MAX_IMAGE_PREVIEW_BYTES + 1) as u64),
            }),
            base_file: None,
          };
          match client.read_workspace_file_bytes(sid, p, opts).await {
            Ok(bin) => {
              if !bin.eof || bin.data.len() > MAX_IMAGE_PREVIEW_BYTES {
                error_msg.set(Some(
                  loc
                    .pick(
                      "图片超过 5 MiB 安全预览上限，无法直接内联展示。",
                      "Image exceeds the 5 MiB safe preview limit and cannot be displayed inline.",
                    )
                    .to_string(),
                ));
              } else {
                match encode_image_data_uri_for(mime, &bin.data, loc) {
                  Ok(data_uri) => {
                    payload.set(Some(FileTabPayload::Image {
                      data_uri,
                      mime,
                      bytes: bin.data.len(),
                      version: bin.version,
                    }));
                  }
                  Err(err) => error_msg.set(Some(err)),
                }
              }
            }
            Err(err) => error_msg.set(Some(format!(
              "{}{err}",
              loc.pick("读取远端图片失败：", "Failed to read remote image: ")
            ))),
          }
        } else if is_pdf_path(&p) {
          let opts = WorkspaceByteReadOptions {
            range: Some(WorkspaceByteRange {
              offset: Some(0),
              length: Some((MAX_PDF_PREVIEW_BYTES + 1) as u64),
            }),
            base_file: None,
          };
          match client.read_workspace_file_bytes(sid, p, opts).await {
            Ok(bin) => {
              if !bin.eof || bin.data.len() > MAX_PDF_PREVIEW_BYTES {
                error_msg.set(Some(
                  loc
                    .pick(
                      "PDF 超过 10 MiB 安全预览上限，无法直接内联展示。",
                      "PDF exceeds the 10 MiB safe preview limit and cannot be displayed inline.",
                    )
                    .to_string(),
                ));
              } else {
                match encode_pdf_data_uri(&bin.data) {
                  Ok(data_uri) => {
                    payload.set(Some(FileTabPayload::Pdf {
                      data_uri,
                      bytes: bin.data.len(),
                      version: bin.version,
                      raw_bytes: bin.data,
                    }));
                  }
                  Err(err) => error_msg.set(Some(err)),
                }
              }
            }
            Err(err) => error_msg.set(Some(format!(
              "{}{err}",
              loc.pick("读取远端 PDF 失败：", "Failed to read remote PDF: ")
            ))),
          }
        } else {
          let range = WorkspaceFileRange {
            offset: None,
            limit: Some(FILE_PAGE_LINES),
          };
          match client.read_workspace_file(sid, p, range).await {
            Ok(page) => payload.set(Some(FileTabPayload::Text(page))),
            Err(err) => error_msg.set(Some(format!(
              "{}{err}",
              loc.pick("无法以文本方式读取该文件：", "Failed to read file as text: ")
            ))),
          }
        }
        loading.set(false);
      });
    },
  ));

  // Subscribe to `workspaceFiles/changes` (`watch_workspace_file`) for live refresh hints.
  let sid_watch = session_id.clone();
  let path_watch = path.clone();
  use_effect(use_reactive((&sid_watch, &path_watch), move |(sid, p)| {
    let my_wseq = watch_seq.peek().wrapping_add(1);
    watch_seq.set(my_wseq);
    spawn(async move {
      let Some(client) = state.client.peek().clone() else {
        return;
      };
      let Ok(mut stream) = client.watch_workspace_file(sid, p).await else {
        return;
      };
      while let Some(item) = stream.next_item().await {
        if *watch_seq.peek() != my_wseq {
          return;
        }
        match item {
          Ok(WorkspaceFileWatchFrame::Ready) => {}
          Ok(WorkspaceFileWatchFrame::Change { change }) => {
            let loc = *state.locale.peek();
            match change {
              WorkspaceFileChange::Present { version, .. } => {
                let current_ver = match payload.peek().as_ref() {
                  Some(FileTabPayload::Text(t)) => Some(t.version.clone()),
                  Some(FileTabPayload::Image { version, .. })
                  | Some(FileTabPayload::Pdf { version, .. }) => Some(version.clone()),
                  None => None,
                };
                if current_ver.as_deref() != Some(version.as_str()) {
                  remote_notice.set(Some(
                    loc
                      .pick(
                        "远端文件已发生变更，点击刷新查看最新内容。",
                        "Remote file changed. Click Refresh to load the latest content.",
                      )
                      .to_string(),
                  ));
                }
              }
              WorkspaceFileChange::Absent { .. } => {
                remote_notice.set(Some(
                  loc
                    .pick("远端文件已被删除或移动。", "Remote file was deleted or moved.")
                    .to_string(),
                ));
              }
            }
          }
          Err(_) => break,
        }
      }
    });
  }));

  let path_copy = path.clone();
  let sid_more = session_id.clone();
  let path_more = path.clone();

  rsx! {
    div { class: "flex h-full min-h-0 flex-col overflow-hidden",
      div { class: "flex items-center justify-between gap-2 border-b border-border bg-muted/30 px-3 py-1.5 text-xs shrink-0",
        span { class: "truncate dsh-mono text-foreground", "{path}" }
        div { class: "flex shrink-0 items-center gap-1",
          Button {
            variant: ButtonVariant::Ghost,
            size: ButtonSize::Xs,
            class: "whitespace-nowrap shrink-0",
            onclick: move |_| {
              let p = path_copy.clone();
              spawn(async move {
                let loc = *state.locale.peek();
                match clipboard::copy_text(p).await {
                  Ok(()) => state.notify(
                    BannerKind::Success,
                    loc.pick("已复制文件路径", "Copied file path"),
                  ),
                  Err(err) => state.notify(BannerKind::Error, err),
                }
              });
            },
            {locale.pick("复制路径", "Copy Path")}
          }
          Button {
            variant: ButtonVariant::Outline,
            size: ButtonSize::Xs,
            class: "whitespace-nowrap shrink-0",
            loading: loading(),
            onclick: move |_| {
              let next = reload_tick.peek().wrapping_add(1);
              reload_tick.set(next);
            },
            "{locale.t(CopyKey::CommonRefresh)}"
          }
        }
      }

      if let Some(notice) = remote_notice.read().clone() {
        div { class: "flex items-center justify-between gap-2 border-b border-border bg-primary/10 px-3 py-1.5 text-xs shrink-0",
          span { class: "text-foreground", "🔔 {notice}" }
          Button {
            variant: ButtonVariant::Primary,
            size: ButtonSize::Xs,
            class: "whitespace-nowrap shrink-0",
            onclick: move |_| {
              let next = reload_tick.peek().wrapping_add(1);
              reload_tick.set(next);
            },
            {locale.pick("立即刷新", "Refresh Now")}
          }
        }
      }

      div { class: "min-h-0 flex-1 overflow-auto p-3",
        if loading() {
          div { class: "flex items-center justify-center gap-2 py-12 text-xs text-muted-foreground",
            Spinner { size: SpinnerSize::Sm }
            span { {locale.pick("正在读取远端文件...", "Loading remote file...")} }
          }
        } else if let Some(err) = error_msg.read().clone() {
          Alert { variant: AlertVariant::Destructive, style: AlertStyle::Soft, class: "p-3",
            AlertDescription { class: "text-xs", "{err}" }
          }
        } else if let Some(data) = payload.read().clone() {
          match data {
            FileTabPayload::Image {
              data_uri,
              mime,
              bytes,
              ..
            } => rsx! {
              div { class: "flex flex-col items-center gap-3",
                div { class: "flex flex-wrap items-center gap-2 text-[11px] text-muted-foreground",
                  Badge { variant: BadgeVariant::Secondary, style: BadgeStyle::Soft, size: BadgeSize::Xs, "{mime}" }
                  span { "{bytes} {locale.pick(\"字节\", \"bytes\")}" }
                  Button {
                    variant: ButtonVariant::Outline,
                    size: ButtonSize::Xs,
                    class: "whitespace-nowrap shrink-0",
                    onclick: move |_| lightbox_open.set(true),
                    {locale.pick("🔍 放大预览", "🔍 Zoom In")}
                  }
                }
                button {
                  r#type: "button",
                  class: "cursor-zoom-in rounded-md focus:outline-none focus:ring-2 focus:ring-primary/50",
                  title: locale.pick("点击放大查看原图", "Click to view full-size image"),
                  onclick: move |_| lightbox_open.set(true),
                  img {
                    src: "{data_uri}",
                    alt: "{path}",
                    class: "max-h-[68vh] max-w-full rounded-md border border-border object-contain bg-background",
                  }
                }
                Dialog {
                  open: Some(lightbox_open()),
                  on_open_change: move |next: bool| lightbox_open.set(next),
                  DialogOverlay {}
                  DialogContent { class: "max-w-[92vw] max-h-[92vh] flex flex-col gap-3 overflow-hidden",
                    DialogClose { "✕" }
                    DialogTitle { class: "dsh-mono text-xs truncate pr-8",
                      "{path} ({mime}, {bytes} {locale.pick(\"字节\", \"bytes\")})"
                    }
                    div { class: "flex min-h-40 flex-1 items-center justify-center overflow-auto rounded-md bg-muted/30 p-2",
                      img {
                        src: "{data_uri}",
                        alt: "{path}",
                        class: "max-h-[78vh] max-w-full object-contain",
                      }
                    }
                  }
                }
              }
            },
            FileTabPayload::Pdf {
              data_uri,
              bytes,
              raw_bytes,
              ..
            } => {
              let download_name = short_tab_title(&path);
              rsx! {
                div { class: "flex h-full min-h-[60vh] flex-col gap-2",
                  div { class: "flex flex-wrap items-center justify-between gap-2 text-[11px] text-muted-foreground",
                    div { class: "flex items-center gap-2",
                      Badge { variant: BadgeVariant::Secondary, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                        {locale.pick("PDF · 只读预览", "PDF · Read-only")}
                      }
                      span { "{bytes} {locale.pick(\"字节\", \"bytes\")}" }
                    }
                    Button {
                      variant: ButtonVariant::Outline,
                      size: ButtonSize::Xs,
                      class: "whitespace-nowrap shrink-0",
                      onclick: move |_| {
                        let data = raw_bytes.clone();
                        let name = download_name.clone();
                        spawn(async move {
                          let loc = *state.locale.peek();
                          match download::save_exported_bytes(&name, "application/pdf", &data) {
                            Ok(saved) => state.notify_with_reveal(
                              BannerKind::Success,
                              format!("{}{saved}", loc.pick("已保存 PDF：", "Saved PDF: ")),
                              saved,
                            ),
                            Err(err) => state.notify(BannerKind::Error, err),
                          }
                        });
                      },
                      {locale.pick("下载 PDF", "Download PDF")}
                    }
                  }
                  iframe {
                    src: "{data_uri}",
                    title: "{path}",
                    class: "min-h-[64vh] w-full flex-1 rounded-md border border-border bg-background",
                  }
                }
              }
            }
            FileTabPayload::Text(file) => {
              let next_offset = file.offset.saturating_add(file.lines);
              let syntax_lang = SyntaxLang::from_path(&path);
              let csv_meta = delimited_table_kind(&path);
              let is_markdown = path.to_ascii_lowercase().ends_with(".md")
                || path.to_ascii_lowercase().ends_with(".markdown");
              let parsed_json = if is_json_path(&path) {
                serde_json::from_str::<serde_json::Value>(&file.text).ok()
              } else {
                None
              };
              let has_structured_view = csv_meta.is_some() || parsed_json.is_some() || is_markdown;
              let structured_label = if let Some((_, lbl)) = csv_meta {
                format!("{lbl} {}", locale.pick("表格", "Table"))
              } else if parsed_json.is_some() {
                locale.pick("JSON 树", "JSON Tree").to_string()
              } else {
                locale.pick("Markdown 预览", "Markdown Preview").to_string()
              };
              let active_mode = if has_structured_view {
                text_mode()
              } else {
                TextPreviewMode::Source
              };
              rsx! {
                div { class: "space-y-2",
                  div { class: "flex flex-wrap items-center justify-between gap-2 text-[11px] text-muted-foreground",
                    div { class: "flex items-center gap-2",
                      Badge { variant: BadgeVariant::Secondary, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                        "{syntax_lang.label()}"
                      }
                      span {
                        if locale == Locale::EnUs {
                          "Loaded {file.lines} lines"
                        } else {
                          "已加载 {file.lines} 行"
                        }
                      }
                    }
                    div { class: "flex items-center gap-1.5",
                      if has_structured_view {
                        Button {
                          variant: if active_mode == TextPreviewMode::Structured { ButtonVariant::Soft } else { ButtonVariant::Ghost },
                          size: ButtonSize::Xs,
                          class: "whitespace-nowrap shrink-0",
                          onclick: move |_| text_mode.set(TextPreviewMode::Structured),
                          "{structured_label}"
                        }
                        Button {
                          variant: if active_mode == TextPreviewMode::Source { ButtonVariant::Soft } else { ButtonVariant::Ghost },
                          size: ButtonSize::Xs,
                          class: "whitespace-nowrap shrink-0",
                          onclick: move |_| text_mode.set(TextPreviewMode::Source),
                          {locale.pick("高亮源码", "Source")}
                        }
                      }
                      if !file.eof {
                        Button {
                          variant: ButtonVariant::Outline,
                          size: ButtonSize::Xs,
                          class: "whitespace-nowrap shrink-0",
                          onclick: move |_| {
                            let sid = sid_more.clone();
                            let p = path_more.clone();
                            spawn(async move {
                              if let Some(client) = state.client.peek().clone()
                                && let Ok(page) = client
                                  .read_workspace_file(
                                    sid,
                                    p,
                                    WorkspaceFileRange {
                                      offset: Some(next_offset),
                                      limit: Some(FILE_PAGE_LINES),
                                    },
                                  )
                                  .await
                                && let Some(FileTabPayload::Text(prev)) = payload.write().as_mut()
                              {
                                if !prev.text.is_empty() && !prev.text.ends_with('\n') && !page.text.is_empty() {
                                  prev.text.push('\n');
                                }
                                prev.text.push_str(&page.text);
                                prev.lines = prev.lines.saturating_add(page.lines);
                                prev.eof = page.eof;
                                prev.version = page.version;
                              }
                            });
                          },
                          {locale.pick("加载更多", "Load More")}
                        }
                      }
                    }
                  }
                  if active_mode == TextPreviewMode::Structured {
                    if let Some((delim, lbl)) = csv_meta {
                      CsvTablePreview {
                        content: file.text.clone(),
                        delimiter: delim,
                        kind_label: lbl.to_string(),
                      }
                    } else if let Some(val) = parsed_json {
                      JsonTreePreview { value: val }
                    } else {
                      div { class: "rounded-md border border-border bg-background p-3",
                        MarkdownView { content: file.text.clone() }
                      }
                    }
                  } else {
                    div { class: "overflow-x-auto rounded-md border border-border bg-background p-3",
                      HighlightedCodeView {
                        lang: syntax_lang,
                        code: file.text.clone(),
                        show_line_numbers: true,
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

/// Structured CSV / TSV table preview with bounded row count.
#[component]
pub fn CsvTablePreview(content: String, delimiter: char, kind_label: String) -> Element {
  let locale = try_use_context::<AppState>()
    .map(|s| (s.locale)())
    .unwrap_or(Locale::ZhCn);
  let parsed = parse_delimited_table(&content, delimiter, 300);
  if parsed.headers.is_empty() && parsed.rows.is_empty() {
    return rsx! {
      div { class: "rounded-md border border-border bg-muted/20 p-4 text-xs text-muted-foreground",
        if locale == Locale::EnUs {
          "This {kind_label} file is empty or has no valid rows."
        } else {
          "该 {kind_label} 文件为空或不包含有效行。"
        }
      }
    };
  }
  rsx! {
    div { class: "space-y-2",
      div { class: "flex items-center justify-between text-[11px] text-muted-foreground",
        span {
          if locale == Locale::EnUs {
            "{kind_label} · {parsed.headers.len()} cols · {parsed.total_rows} rows"
          } else {
            "{kind_label} · {parsed.headers.len()} 列 · 共 {parsed.total_rows} 行数据"
          }
        }
        if parsed.truncated {
          span { class: "text-amber-600 dark:text-amber-400",
            if locale == Locale::EnUs {
              "Truncated, showing first {parsed.rows.len()} rows"
            } else {
              "已截断，仅渲染前 {parsed.rows.len()} 行"
            }
          }
        }
      }
      div { class: "overflow-x-auto rounded-md border border-border bg-background",
        table { class: "w-full border-collapse text-xs",
          thead { class: "sticky top-0 bg-muted/70 text-foreground",
            tr {
              th { class: "w-10 border-b border-r border-border px-2 py-1.5 text-right font-mono text-[10px] text-muted-foreground",
                "#"
              }
              for (ci, header) in parsed.headers.iter().enumerate() {
                th {
                  key: "{ci}",
                  class: "border-b border-border px-2.5 py-1.5 text-left font-semibold whitespace-nowrap",
                  "{header}"
                }
              }
            }
          }
          tbody {
            for (ri, row) in parsed.rows.iter().enumerate() {
              tr { key: "{ri}", class: "border-t border-border/60 even:bg-muted/20 hover:bg-accent/40",
                td { class: "border-r border-border/60 px-2 py-1 text-right font-mono text-[10px] text-muted-foreground",
                  "{ri + 1}"
                }
                for (ci, cell) in row.iter().enumerate() {
                  td { key: "{ci}", class: "px-2.5 py-1 align-top whitespace-pre-wrap break-words max-w-[260px]",
                    "{cell}"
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

/// Interactive collapsible JSON tree viewer (defaults to expanding the top 2 levels).
#[component]
pub fn JsonTreePreview(value: serde_json::Value) -> Element {
  let locale = try_use_context::<AppState>()
    .map(|s| (s.locale)())
    .unwrap_or(Locale::ZhCn);
  let mut copied = use_signal(|| false);
  let pretty = serde_json::to_string_pretty(&value).unwrap_or_default();
  rsx! {
    div { class: "space-y-2",
      div { class: "flex items-center justify-between text-[11px] text-muted-foreground",
        span {
          {locale.pick(
            "可折叠 JSON 结构视图（点击对象或数组节点展开/收起）",
            "Collapsible JSON tree (click object or array nodes to expand/collapse)",
          )}
        }
        Button {
          variant: ButtonVariant::Ghost,
          size: ButtonSize::Xs,
          class: "whitespace-nowrap shrink-0",
          onclick: move |_| {
            let text = pretty.clone();
            spawn(async move {
              if clipboard::copy_text(text).await.is_ok() {
                copied.set(true);
              }
            });
          },
          {if copied() {
            locale.pick("✓ 已复制格式化 JSON", "✓ Copied formatted JSON")
          } else {
            locale.pick("复制格式化 JSON", "Copy Formatted JSON")
          }}
        }
      }
      div { class: "overflow-x-auto rounded-md border border-border bg-background p-3 dsh-mono text-xs leading-relaxed",
        JsonTreeNode { key_name: None, value, depth: 0 }
      }
    }
  }
}

#[component]
fn JsonTreeNode(key_name: Option<String>, value: serde_json::Value, depth: usize) -> Element {
  let mut expanded = use_signal(move || depth < 2);
  let indent_cls = if depth > 0 { "pl-4 border-l border-border/60" } else { "" };

  match value {
    serde_json::Value::Object(map) => {
      let count = map.len();
      let is_open = expanded();
      rsx! {
        div { class: "{indent_cls}",
          button {
            r#type: "button",
            class: "inline-flex items-center gap-1 rounded px-1 py-0.5 text-left hover:bg-accent/60",
            onclick: move |_| expanded.set(!is_open),
            span { class: "w-3 text-[10px] text-muted-foreground",
              if is_open { "▾" } else { "▸" }
            }
            if let Some(k) = key_name.as_deref() {
              span { class: "text-blue-600 dark:text-blue-400", "\"{k}\"" }
              span { class: "text-muted-foreground", ":" }
            }
            span { class: "text-muted-foreground",
              if is_open { "{{" } else { "{{ {count} keys }}" }
            }
          }
          if is_open {
            div { class: "space-y-0.5",
              for (k, v) in map.into_iter() {
                JsonTreeNode { key: "{k}", key_name: Some(k), value: v, depth: depth + 1 }
              }
            }
            div { class: "pl-4 text-muted-foreground", "}}" }
          }
        }
      }
    }
    serde_json::Value::Array(items) => {
      let count = items.len();
      let is_open = expanded();
      rsx! {
        div { class: "{indent_cls}",
          button {
            r#type: "button",
            class: "inline-flex items-center gap-1 rounded px-1 py-0.5 text-left hover:bg-accent/60",
            onclick: move |_| expanded.set(!is_open),
            span { class: "w-3 text-[10px] text-muted-foreground",
              if is_open { "▾" } else { "▸" }
            }
            if let Some(k) = key_name.as_deref() {
              span { class: "text-blue-600 dark:text-blue-400", "\"{k}\"" }
              span { class: "text-muted-foreground", ":" }
            }
            span { class: "text-muted-foreground",
              if is_open { "[" } else { "[ {count} items ]" }
            }
          }
          if is_open {
            div { class: "space-y-0.5",
              for (idx, item) in items.into_iter().enumerate() {
                JsonTreeNode { key: "{idx}", key_name: None, value: item, depth: depth + 1 }
              }
            }
            div { class: "pl-4 text-muted-foreground", "]" }
          }
        }
      }
    }
    primitive => {
      let (val_cls, rendered) = match primitive {
        serde_json::Value::String(s) => (
          "text-emerald-600 dark:text-emerald-400",
          serde_json::to_string(&s).unwrap_or(s),
        ),
        serde_json::Value::Number(n) => ("text-amber-600 dark:text-amber-300", n.to_string()),
        serde_json::Value::Bool(b) => ("text-purple-600 dark:text-purple-400 font-medium", b.to_string()),
        serde_json::Value::Null => ("text-purple-600 dark:text-purple-400 italic", "null".to_string()),
        serde_json::Value::Object(_) | serde_json::Value::Array(_) => ("", String::new()),
      };
      rsx! {
        div { class: "flex items-start gap-1 py-0.5 {indent_cls}",
          span { class: "w-3 shrink-0" }
          if let Some(k) = key_name.as_deref() {
            span { class: "shrink-0 text-blue-600 dark:text-blue-400", "\"{k}\"" }
            span { class: "shrink-0 text-muted-foreground", ":" }
          }
          span { class: "break-all {val_cls}", "{rendered}" }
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
