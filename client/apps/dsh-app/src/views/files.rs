//! Remote Workspace file browser, search, and paginated text viewer (`workspaceFiles/*`).

use dioxus::prelude::*;
use dioxus_shadcn::{
  Alert, AlertDescription, AlertStyle, AlertVariant, Badge, BadgeSize, BadgeStyle, BadgeVariant,
  Button, ButtonSize, ButtonVariant, CardContent, CardHeader, CardTitle, Empty, EmptyActions,
  EmptyDescription, EmptyHeader, EmptyTitle, Input, InputSize, NativeSelect, NativeSelectOption,
  NativeSelectSize, Separator,
};
use dsh_client_rs::{
  WorkspaceByteRange, WorkspaceByteReadOptions, WorkspaceDirectoryEntry, WorkspaceFileRange,
  WorkspaceFileSearchMatch, WorkspaceFileSearchRequest, WorkspaceFileText,
};

use crate::clipboard;
use crate::download;
use crate::i18n::{CopyKey, Locale};
use crate::markdown::HighlightedCodeView;
use crate::state::{AppState, BannerKind, NavSection};
use crate::syntax::SyntaxLang;
use crate::transcript::session_display_title;

const FILE_PAGE_LINES: u64 = 200;

/// Format a workspace-relative path as a canonical `@file` composer mention token.
pub fn format_file_at_mention(rel_path: &str) -> String {
  let clean = rel_path.trim().trim_start_matches("./");
  if clean.is_empty() {
    return String::new();
  }
  if clean.chars().any(|c| c.is_whitespace() || c == '"') {
    let escaped = clean.replace('\\', "\\\\").replace('"', "\\\"");
    format!("@\"{escaped}\"")
  } else {
    format!("@{clean}")
  }
}

fn format_bytes(bytes: u64) -> String {
  if bytes < 1024 {
    format!("{bytes} B")
  } else if bytes < 1024 * 1024 {
    format!("{:.1} KB", bytes as f64 / 1024.0)
  } else {
    format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
  }
}

fn join_rel_path(parent: &str, name: &str) -> String {
  if parent.is_empty() || parent == "." {
    name.to_string()
  } else {
    format!("{}/{name}", parent.trim_end_matches('/'))
  }
}

fn parent_rel_path(current: &str) -> String {
  let trimmed = current.trim_matches('/');
  if trimmed.is_empty() || trimmed == "." {
    return ".".to_string();
  }
  match trimmed.rsplit_once('/') {
    Some((parent, _)) if !parent.is_empty() => parent.to_string(),
    _ => ".".to_string(),
  }
}

fn sort_entries(entries: &mut [WorkspaceDirectoryEntry]) {
  entries.sort_by(|a, b| {
    let a_dir = a.entry_type == "directory";
    let b_dir = b.entry_type == "directory";
    b_dir
      .cmp(&a_dir)
      .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
  });
}

/// Standalone Workspace Files view mounted at `NavSection::Files`.
#[component]
pub fn FilesView() -> Element {
  let state = use_context::<AppState>();
  let locale = (state.locale)();
  let is_en = locale == Locale::EnUs;
  let snap = state.snapshot.read().clone();
  let connected = state.client.read().is_some();

  if !connected {
    return rsx! {
      div { class: "mx-auto max-w-2xl p-6",
        Empty {
          EmptyHeader {
            EmptyTitle { "{locale.t(CopyKey::CommonNotConnected)}" }
            EmptyDescription {
              if is_en {
                "Connect to a DSH Server first to browse remote workspace files."
              } else {
                "请先连接到一台 DSH Server，再浏览远端工作区文件。"
              }
            }
          }
          EmptyActions {
            Button {
              size: ButtonSize::Sm,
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

  let active_sid = snap
    .active_session_id
    .clone()
    .or_else(|| snap.sessions.first().map(|s| s.session_id.clone()));

  rsx! {
    div { class: "flex h-full flex-col gap-3 p-4 sm:p-5 overflow-hidden",
      div { class: "flex flex-col gap-2 sm:flex-row sm:items-center sm:justify-between shrink-0",
        div {
          h1 { class: "text-lg font-semibold text-foreground", "{locale.t(CopyKey::FilesHeading)}" }
          p { class: "text-xs text-muted-foreground",
            if is_en {
              "Browse and search remote workspace files on demand via workspaceFiles/*."
            } else {
              "通过 workspaceFiles/* 远端按需读取与搜索目录内容。"
            }
          }
        }
        if !snap.sessions.is_empty() {
          div { class: "flex items-center gap-2 sm:w-80",
            NativeSelect {
              size: NativeSelectSize::Sm,
              "aria-label": locale.pick("选择会话作用域", "Select session scope"),
              on_value_change: move |sid: String| {
                let mut s = state.snapshot;
                s.write().active_session_id = Some(sid);
              },
              for session in snap.sessions.iter() {
                NativeSelectOption {
                  key: "{session.session_id}",
                  value: session.session_id.clone(),
                  selected: active_sid.as_deref() == Some(session.session_id.as_str()),
                  "{session_display_title(session)}"
                }
              }
            }
          }
        }
      }

      if let Some(sid) = active_sid {
        div { class: "min-h-0 flex-1 overflow-hidden",
          WorkspaceFilesPanel { session_id: sid, compact: false }
        }
      } else {
        Empty {
          EmptyHeader {
            EmptyTitle {
              if is_en { "No available sessions" } else { "暂无可用会话" }
            }
            EmptyDescription {
              if is_en {
                "Workspace files are scoped to a session; create a workspace and session in Sessions first."
              } else {
                "工作区文件作用域绑定到会话；请先在「会话」页创建一个工作区和会话。"
              }
            }
          }
          EmptyActions {
            Button {
              size: ButtonSize::Sm,
              onclick: move |_| {
                let mut nav = state.nav;
                nav.set(NavSection::Chat);
              },
              if is_en { "Open Sessions" } else { "前往会话页" }
            }
          }
        }
      }
    }
  }
}

/// Reusable Workspace file tree, search, and paginated file content reader.
#[component]
pub fn WorkspaceFilesPanel(
  session_id: String,
  #[props(default)] compact: bool,
  #[props(default)] initial_path: Option<String>,
  #[props(default)] on_select_file: Option<EventHandler<String>>,
) -> Element {
  let state = try_use_context::<AppState>();
  let locale = state.map(|s| (s.locale)()).unwrap_or(Locale::ZhCn);
  let is_en = locale == Locale::EnUs;
  let mut current_dir = use_signal(|| ".".to_string());
  let mut entries = use_signal(Vec::<WorkspaceDirectoryEntry>::new);
  let mut truncated = use_signal(|| false);
  let mut loading_dir = use_signal(|| false);
  let mut dir_error = use_signal(|| None::<String>);

  let mut search_query = use_signal(String::new);
  let mut search_results = use_signal(|| None::<Vec<WorkspaceFileSearchMatch>>);
  let mut searching = use_signal(|| false);

  let mut selected_file_path = use_signal(|| None::<String>);
  let mut file_preview = use_signal(|| None::<WorkspaceFileText>);
  let mut file_error = use_signal(|| None::<String>);
  let mut loading_file = use_signal(|| false);

  let mut load_dir = move |sid: String, path: String| {
    let target = if path.trim().is_empty() {
      ".".to_string()
    } else {
      path
    };
    loading_dir.set(true);
    dir_error.set(None);
    spawn(async move {
      let Some(client) = state.and_then(|s| s.client.peek().clone()) else {
        loading_dir.set(false);
        return;
      };
      match client.list_workspace_files(sid, target.clone()).await {
        Ok(listing) => {
          let mut items = listing.entries;
          sort_entries(&mut items);
          let display_dir = if listing.path.is_empty() {
            ".".to_string()
          } else {
            listing.path
          };
          current_dir.set(display_dir);
          entries.set(items);
          truncated.set(listing.truncated);
          loading_dir.set(false);
        }
        Err(err) => {
          let loc = state.map(|s| *s.locale.peek()).unwrap_or(Locale::ZhCn);
          let msg = if loc == Locale::EnUs {
            format!("Failed to list directory: {err}")
          } else {
            format!("读取目录失败：{err}")
          };
          dir_error.set(Some(msg));
          loading_dir.set(false);
        }
      }
    });
  };

  let mut open_file = move |sid: String, rel_path: String, append_from: Option<u64>| {
    loading_file.set(true);
    file_error.set(None);
    if append_from.is_none() {
      selected_file_path.set(Some(rel_path.clone()));
    }
    spawn(async move {
      let Some(client) = state.and_then(|s| s.client.peek().clone()) else {
        loading_file.set(false);
        return;
      };
      let range = WorkspaceFileRange {
        offset: append_from,
        limit: Some(FILE_PAGE_LINES),
      };
      match client.read_workspace_file(sid, rel_path, range).await {
        Ok(page) => {
          if append_from.is_some()
            && let Some(prev) = file_preview.write().as_mut()
          {
            if !prev.text.is_empty() && !prev.text.ends_with('\n') && !page.text.is_empty() {
              prev.text.push('\n');
            }
            prev.text.push_str(&page.text);
            prev.lines = prev.lines.saturating_add(page.lines);
            prev.eof = page.eof;
            prev.version = page.version;
          } else {
            file_preview.set(Some(page));
          }
          loading_file.set(false);
        }
        Err(err) => {
          let loc = state.map(|s| *s.locale.peek()).unwrap_or(Locale::ZhCn);
          let msg = if loc == Locale::EnUs {
            format!("Unable to read file as text: {err}")
          } else {
            format!("无法以文本方式读取该文件：{err}")
          };
          file_error.set(Some(msg));
          loading_file.set(false);
        }
      }
    });
  };

  // Reload workspace root whenever `session_id` or `initial_path` changes.
  let sid_for_effect = session_id.clone();
  let init_path_for_effect = initial_path.clone();
  use_effect(use_reactive(
    (&sid_for_effect, &init_path_for_effect),
    move |(sid, maybe_path)| {
      selected_file_path.set(None);
      file_preview.set(None);
      file_error.set(None);
      search_results.set(None);
      search_query.set(String::new());
      if let Some(target_path) = maybe_path
        && !target_path.trim().is_empty()
      {
        let parent = parent_rel_path(&target_path);
        load_dir(sid.clone(), parent);
        open_file(sid, target_path, None);
      } else {
        load_dir(sid, ".".to_string());
      }
    },
  ));

  let sid_search = session_id.clone();
  let sid_up = session_id.clone();
  let sid_refresh = session_id.clone();
  let dir_now = current_dir();
  let is_root = dir_now == "." || dir_now.is_empty();

  let external_preview = on_select_file.is_some();
  let grid_cls = if compact || external_preview {
    "flex h-full flex-col gap-3 overflow-hidden"
  } else {
    "grid h-full grid-cols-1 gap-4 lg:grid-cols-12 overflow-hidden"
  };
  let tree_col_cls = if external_preview {
    "flex min-h-0 flex-1 flex-col overflow-hidden rounded-md border border-border bg-card"
  } else if compact {
    "flex max-h-[45%] flex-col overflow-hidden rounded-md border border-border bg-card"
  } else {
    "flex min-h-0 flex-col overflow-hidden rounded-md border border-border bg-card lg:col-span-5"
  };
  let preview_col_cls = if compact {
    "flex min-h-0 flex-1 flex-col overflow-hidden rounded-md border border-border bg-card"
  } else {
    "flex min-h-0 flex-col overflow-hidden rounded-md border border-border bg-card lg:col-span-7"
  };

  rsx! {
    div { class: "{grid_cls}",
      // Left / Top: Search + Directory List
      div { class: "{tree_col_cls}",
        div { class: "flex flex-col gap-2 border-b border-border p-3 shrink-0",
          div { class: "flex items-center gap-1.5",
            Input {
              size: InputSize::Sm,
              placeholder: locale.pick("搜索工作区文件名...", "Search workspace files..."),
              value: search_query(),
              on_value_change: move |v: String| {
                if v.trim().is_empty() {
                  search_results.set(None);
                }
                search_query.set(v);
              },
            }
            Button {
              variant: ButtonVariant::Secondary,
              size: ButtonSize::Xs,
              loading: searching(),
              onclick: move |_| {
                let q = search_query.read().trim().to_string();
                if q.is_empty() {
                  search_results.set(None);
                  return;
                }
                let sid = sid_search.clone();
                searching.set(true);
                dir_error.set(None);
                spawn(async move {
                  if let Some(client) = state.and_then(|s| s.client.peek().clone()) {
                    let req = WorkspaceFileSearchRequest {
                      query: q,
                      excluded_paths: vec![".git".to_string(), "node_modules".to_string()],
                      include_hidden: false,
                      respect_gitignore: true,
                    };
                    match client.search_workspace_files(sid, req).await {
                      Ok(res) => search_results.set(Some(res.matches)),
                      Err(err) => {
                        let loc = state.map(|s| *s.locale.peek()).unwrap_or(Locale::ZhCn);
                        let msg = if loc == Locale::EnUs {
                          format!("Search failed: {err}")
                        } else {
                          format!("搜索失败：{err}")
                        };
                        dir_error.set(Some(msg));
                      }
                    }
                  }
                  searching.set(false);
                });
              },
              "{locale.t(CopyKey::CommonSearch)}"
            }
          }

          div { class: "flex items-center justify-between gap-2 text-xs",
            div { class: "flex min-w-0 items-center gap-1.5",
              if !is_root {
                Button {
                  variant: ButtonVariant::Ghost,
                  size: ButtonSize::Xs,
                  onclick: move |_| {
                    let parent = parent_rel_path(&current_dir.read());
                    load_dir(sid_up.clone(), parent);
                  },
                  if is_en { "↑ Up" } else { "↑ 上级" }
                }
              }
              span { class: "truncate dsh-mono text-muted-foreground",
                if is_root { "/" } else { "/{dir_now}" }
              }
            }
            Button {
              variant: ButtonVariant::Ghost,
              size: ButtonSize::Xs,
              loading: loading_dir(),
              onclick: move |_| {
                let path = current_dir.read().clone();
                load_dir(sid_refresh.clone(), path);
              },
              "{locale.t(CopyKey::CommonRefresh)}"
            }
          }
        }

        if let Some(err) = dir_error.read().clone() {
          div { class: "p-2.5",
            Alert { variant: AlertVariant::Destructive, style: AlertStyle::Soft, class: "p-2.5",
              AlertDescription { class: "text-xs", "{err}" }
            }
          }
        }

        div { class: "flex-1 overflow-y-auto p-1.5",
          if let Some(matches) = search_results.read().clone() {
            div { class: "space-y-1",
              div { class: "flex items-center justify-between px-2 py-1 text-[11px] text-muted-foreground",
                span {
                  if is_en { "Search results ({matches.len()})" } else { "搜索结果 ({matches.len()})" }
                }
                Button {
                  variant: ButtonVariant::Link,
                  size: ButtonSize::Xs,
                  onclick: move |_| {
                    search_results.set(None);
                    search_query.set(String::new());
                  },
                  if is_en { "Back to directory" } else { "返回目录" }
                }
              }
              if matches.is_empty() {
                div { class: "px-3 py-6 text-center text-xs text-muted-foreground",
                  if is_en { "No matching files found" } else { "未找到匹配文件" }
                }
              } else {
                for m in matches.iter() {
                  {
                    let m_path = m.path.clone();
                    let is_dir = m.entry_type == "directory";
                    let sid = session_id.clone();
                    rsx! {
                      button {
                        key: "{m.path}",
                        r#type: "button",
                        class: "flex w-full items-center justify-between gap-2 rounded-md px-2.5 py-1.5 text-left text-xs hover:bg-accent transition-colors",
                        onclick: move |_| {
                          if is_dir {
                            search_results.set(None);
                            load_dir(sid.clone(), m_path.clone());
                          } else if let Some(handler) = &on_select_file {
                            handler.call(m_path.clone());
                          } else {
                            open_file(sid.clone(), m_path.clone(), None);
                          }
                        },
                        span { class: "truncate dsh-mono text-foreground",
                          if is_dir { "📁 " } else { "📄 " }
                          "{m.path}"
                        }
                      }
                    }
                  }
                }
              }
            }
          } else if entries.read().is_empty() && !loading_dir() {
            div { class: "px-3 py-8 text-center text-xs text-muted-foreground",
              if is_en { "This directory is empty" } else { "此目录为空" }
            }
          } else {
            div { class: "space-y-0.5",
              for entry in entries.read().iter() {
                {
                  let rel = join_rel_path(&dir_now, &entry.name);
                  let is_dir = entry.entry_type == "directory";
                  let is_selected = selected_file_path.read().as_deref() == Some(rel.as_str());
                  let sid = session_id.clone();
                  let row_cls = if is_selected {
                    "flex w-full items-center justify-between gap-2 rounded-md bg-accent px-2.5 py-1.5 text-left text-xs text-accent-foreground"
                  } else {
                    "flex w-full items-center justify-between gap-2 rounded-md px-2.5 py-1.5 text-left text-xs hover:bg-accent/60 transition-colors"
                  };
                  rsx! {
                    button {
                      key: "{rel}",
                      r#type: "button",
                      class: "{row_cls}",
                      onclick: move |_| {
                        if is_dir {
                          load_dir(sid.clone(), rel.clone());
                        } else if let Some(handler) = &on_select_file {
                          handler.call(rel.clone());
                        } else {
                          open_file(sid.clone(), rel.clone(), None);
                        }
                      },
                      span { class: "truncate dsh-mono text-foreground",
                        if is_dir { "📁 " } else { "📄 " }
                        "{entry.name}"
                      }
                      if let Some(size) = entry.size {
                        span { class: "shrink-0 text-[11px] text-muted-foreground dsh-mono",
                          "{format_bytes(size)}"
                        }
                      }
                    }
                  }
                }
              }
              if truncated() {
                div { class: "px-2.5 py-2 text-[11px] text-muted-foreground",
                  if is_en {
                    "Directory listing truncated due to entry limit; use search above to locate files."
                  } else {
                    "目录条目过多，已截断显示；可使用上方搜索定位。"
                  }
                }
              }
            }
          }
        }
      }

      // Right / Bottom: File Content Viewer (hidden when parent multi-tab workbench owns previews)
      if !external_preview {
      div { class: "{preview_col_cls}",
        if let Some(preview) = file_preview.read().clone() {
          {
            let sid_more = session_id.clone();
            let sid_cite = session_id.clone();
            let sid_dl = session_id.clone();
            let path_more = selected_file_path.read().clone().unwrap_or_default();
            let path_copy = path_more.clone();
            let path_cite = path_more.clone();
            let path_dl = path_more.clone();
            let fallback_text_dl = preview.text.clone();
            let syntax_lang = SyntaxLang::from_path(&path_more);
            let next_offset = preview.offset.saturating_add(preview.lines);
            rsx! {
              CardHeader { class: "flex-row flex-wrap items-center justify-between gap-2 border-b border-border p-3 shrink-0",
                div { class: "min-w-0",
                  CardTitle { class: "truncate text-xs dsh-mono",
                    "{selected_file_path.read().as_deref().unwrap_or(&preview.absolute_path)}"
                  }
                  div { class: "truncate text-[11px] text-muted-foreground dsh-mono",
                    "{preview.absolute_path}"
                  }
                }
                div { class: "flex flex-wrap items-center gap-1.5 shrink-0",
                  if let Some(bytes) = preview.bytes {
                    Badge { variant: BadgeVariant::Secondary, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                      "{format_bytes(bytes)}"
                    }
                  }
                  Badge { variant: BadgeVariant::Outline, style: BadgeStyle::Outline, size: BadgeSize::Xs,
                    if is_en { "{preview.lines} lines" } else { "{preview.lines} 行" }
                  }
                  if !path_copy.is_empty() {
                    Button {
                      variant: ButtonVariant::Ghost,
                      size: ButtonSize::Xs,
                      onclick: move |_| {
                        let p = path_copy.clone();
                        spawn(async move {
                          let loc = state.map(|s| *s.locale.peek()).unwrap_or(Locale::ZhCn);
                          match clipboard::copy_text(p.clone()).await {
                            Ok(()) => {
                              if let Some(state) = state {
                                let msg = if loc == Locale::EnUs {
                                  format!("Copied path: {p}")
                                } else {
                                  format!("已复制路径：{p}")
                                };
                                state.notify(BannerKind::Success, msg);
                              }
                            }
                            Err(err) => {
                              if let Some(state) = state {
                                let msg = if loc == Locale::EnUs {
                                  format!("Failed to copy path: {err}")
                                } else {
                                  format!("复制路径失败：{err}")
                                };
                                state.notify(BannerKind::Error, msg);
                              }
                            }
                          }
                        });
                      },
                      if is_en { "Copy Path" } else { "复制路径" }
                    }
                    Button {
                      variant: ButtonVariant::Outline,
                      size: ButtonSize::Xs,
                      onclick: move |_| {
                        let mention = format_file_at_mention(&path_cite);
                        if mention.is_empty() {
                          return;
                        }
                        if let Some(state) = state {
                          let existing = state.peek_draft_for_session(Some(&sid_cite));
                          let next = if existing.is_empty() {
                            format!("{mention} ")
                          } else if existing.ends_with(char::is_whitespace) {
                            format!("{existing}{mention} ")
                          } else {
                            format!("{existing} {mention} ")
                          };
                          state.set_draft_for_session(Some(&sid_cite), next);
                          let mut nav = state.nav;
                          nav.set(NavSection::Chat);
                          let loc = *state.locale.peek();
                          let msg = if loc == Locale::EnUs {
                            format!("Inserted mention {mention} into active session")
                          } else {
                            format!("已插入引用 {mention} 至当前会话")
                          };
                          state.notify(BannerKind::Info, msg);
                        }
                      },
                      if is_en { "Insert @Mention" } else { "插入 @引用" }
                    }
                    Button {
                      variant: ButtonVariant::Outline,
                      size: ButtonSize::Xs,
                      onclick: move |_| {
                        let sid = sid_dl.clone();
                        let rel = path_dl.clone();
                        let fallback_text = fallback_text_dl.clone();
                        spawn(async move {
                          let filename = rel
                            .rsplit('/')
                            .next()
                            .filter(|s| !s.is_empty())
                            .unwrap_or("workspace-file.txt")
                            .to_string();
                          let bytes = if let Some(client) = state.and_then(|s| s.client.peek().clone()) {
                            match client
                              .read_workspace_file_bytes(
                                sid,
                                rel.clone(),
                                WorkspaceByteReadOptions {
                                  range: Some(WorkspaceByteRange {
                                    offset: Some(0),
                                    length: Some(20 * 1024 * 1024),
                                  }),
                                  base_file: None,
                                },
                              )
                              .await
                            {
                              Ok(raw) => raw.data,
                              Err(_) => fallback_text.into_bytes(),
                            }
                          } else {
                            fallback_text.into_bytes()
                          };
                          let loc = state.map(|s| *s.locale.peek()).unwrap_or(Locale::ZhCn);
                          match download::save_exported_bytes(
                            &filename,
                            "application/octet-stream",
                            &bytes,
                          ) {
                            Ok(saved) => {
                              if let Some(state) = state {
                                let msg = if loc == Locale::EnUs {
                                  format!("Downloaded file: {saved}")
                                } else {
                                  format!("已下载文件：{saved}")
                                };
                                state.notify_with_reveal(BannerKind::Success, msg, saved);
                              }
                            }
                            Err(err) => {
                              if let Some(state) = state {
                                state.notify(BannerKind::Error, err);
                              }
                            }
                          }
                        });
                      },
                      if is_en { "Download" } else { "下载" }
                    }
                  }
                }
              }
              div { class: "flex-1 overflow-auto bg-muted/20 p-3",
                HighlightedCodeView {
                  lang: syntax_lang,
                  code: preview.text.clone(),
                  show_line_numbers: true,
                }
                if !preview.eof {
                  div { class: "pt-3",
                    Separator {}
                    div { class: "pt-3 flex justify-center",
                      Button {
                        variant: ButtonVariant::Outline,
                        size: ButtonSize::Xs,
                        loading: loading_file(),
                        onclick: move |_| {
                          open_file(sid_more.clone(), path_more.clone(), Some(next_offset));
                        },
                        if is_en {
                          "Load more lines (from line {next_offset})"
                        } else {
                          "加载更多行（从第 {next_offset} 行继续）"
                        }
                      }
                    }
                  }
                }
              }
            }
          }
        } else if let Some(err) = file_error.read().clone() {
          CardContent { class: "p-4",
            Alert { variant: AlertVariant::Destructive, style: AlertStyle::Soft,
              AlertDescription { class: "text-xs break-all", "{err}" }
            }
          }
        } else {
          div { class: "flex h-full items-center justify-center p-6 text-center text-xs text-muted-foreground",
            if loading_file() {
              if is_en { "Loading file contents..." } else { "正在读取文件内容..." }
            } else if is_en {
              "Select a file on the left to preview its contents."
            } else {
              "点击左侧任意文件即可预览内容。"
            }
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
  fn formats_workspace_file_at_mentions_safely() {
    assert_eq!(format_file_at_mention("src/main.rs"), "@src/main.rs");
    assert_eq!(format_file_at_mention("./docs/api.md"), "@docs/api.md");
    assert_eq!(
      format_file_at_mention("docs/my spec.md"),
      "@\"docs/my spec.md\""
    );
    assert_eq!(format_file_at_mention("  "), "");
  }
}
