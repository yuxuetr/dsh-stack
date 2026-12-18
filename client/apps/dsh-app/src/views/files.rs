//! Remote Workspace file browser, search, and paginated text viewer (`workspaceFiles/*`).

use dioxus::prelude::*;
use dioxus_shadcn::{
  Alert, AlertDescription, AlertStyle, AlertVariant, Button, ButtonSize, ButtonVariant, Empty,
  EmptyActions, EmptyDescription, EmptyHeader, EmptyTitle, Input, InputSize, NativeSelect,
  NativeSelectOption, NativeSelectSize,
};
use dsh_client_rs::{
  WorkspaceDirectoryEntry, WorkspaceFileSearchMatch, WorkspaceFileSearchRequest,
};

use crate::i18n::{CopyKey, Locale};
use crate::state::{AppState, NavSection};
use crate::transcript::session_display_title;
use crate::views::file_preview::FilePreviewPane;
use crate::views::git::GitExplorerPanel;

/// Top-level tab active inside the Workspace Code Center (`NavSection::Files`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeHubTab {
  Files,
  Git,
  Pr,
}

/// Directory entries hidden by default to keep workspace trees clean (`.git` & OS metadata).
pub fn is_default_hidden_entry(name: &str) -> bool {
  matches!(name, ".git" | ".DS_Store" | ".svn" | ".hg" | "Thumbs.db")
}

/// Filter workspace directory entries according to `show_hidden`, returning visible items and hidden count.
pub fn filter_directory_entries(
  entries: &[WorkspaceDirectoryEntry],
  show_hidden: bool,
) -> (Vec<WorkspaceDirectoryEntry>, usize) {
  if show_hidden {
    return (entries.to_vec(), 0);
  }
  let mut visible = Vec::with_capacity(entries.len());
  let mut hidden = 0usize;
  for entry in entries {
    if is_default_hidden_entry(&entry.name) {
      hidden += 1;
    } else {
      visible.push(entry.clone());
    }
  }
  (visible, hidden)
}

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

  let active_session_cwd = active_sid
    .as_deref()
    .and_then(|sid| snap.sessions.iter().find(|s| s.session_id == sid))
    .and_then(|s| s.cwd.clone())
    .or_else(|| snap.workspaces.first().map(|w| w.path.clone()))
    .unwrap_or_else(|| ".".to_string());

  let mut active_tab = use_signal(|| CodeHubTab::Files);
  let mut browsed_subdir = use_signal(|| ".".to_string());

  let effective_repo_path = {
    let sub = browsed_subdir();
    let sub_clean = sub.trim().trim_matches('/');
    if sub_clean.is_empty() || sub_clean == "." {
      active_session_cwd.clone()
    } else if active_session_cwd == "." || active_session_cwd.is_empty() {
      sub_clean.to_string()
    } else {
      format!("{}/{sub_clean}", active_session_cwd.trim_end_matches('/'))
    }
  };

  rsx! {
    div { class: "flex h-full flex-col gap-3 p-4 sm:p-5 overflow-hidden",
      div { class: "flex flex-col gap-2 sm:flex-row sm:items-center sm:justify-between shrink-0",
        div { class: "space-y-1",
          div { class: "flex flex-wrap items-center gap-2",
            h1 { class: "text-lg font-semibold text-foreground", "{locale.t(CopyKey::FilesHeading)}" }
            div { class: "dsh-tabs-scroll inline-flex items-center gap-1 rounded-md border border-border bg-muted/40 p-0.5",
              Button {
                variant: if active_tab() == CodeHubTab::Files { ButtonVariant::Soft } else { ButtonVariant::Ghost },
                size: ButtonSize::Xs,
                class: "whitespace-nowrap shrink-0",
                onclick: move |_| active_tab.set(CodeHubTab::Files),
                {locale.pick("文件", "Files")}
              }
              Button {
                variant: if active_tab() == CodeHubTab::Git { ButtonVariant::Soft } else { ButtonVariant::Ghost },
                size: ButtonSize::Xs,
                class: "whitespace-nowrap shrink-0",
                onclick: move |_| active_tab.set(CodeHubTab::Git),
                "Git"
              }
              Button {
                variant: if active_tab() == CodeHubTab::Pr { ButtonVariant::Soft } else { ButtonVariant::Ghost },
                size: ButtonSize::Xs,
                class: "whitespace-nowrap shrink-0",
                onclick: move |_| active_tab.set(CodeHubTab::Pr),
                "PR / MR"
              }
            }
          }
          p { class: "text-xs text-muted-foreground",
            match active_tab() {
              CodeHubTab::Files => {
                if is_en {
                  "Browse, search, and rich-preview workspace files (Markdown, images, PDF, JSON, CSV, code)."
                } else {
                  "按需浏览、搜索并富预览工作区文件（Markdown、图片、PDF、JSON、CSV 与源码高亮）。"
                }
              }
              CodeHubTab::Git => {
                if is_en {
                  "Inspect multi-branch SVG commit graphs, working-tree changes, and Unified / Split diffs."
                } else {
                  "查看多分支 SVG 提交拓扑图、工作区未提交变更及 Unified / Split 双栏代码 Diff。"
                }
              }
              CodeHubTab::Pr => {
                if is_en {
                  "Review GitHub, GitHub Enterprise, and self-managed GitLab pull/merge requests via Forge."
                } else {
                  "通过上游 Forge 审查 GitHub、GitHub Enterprise 与私有自托管 GitLab 的 PR / MR。"
                }
              }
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
                browsed_subdir.set(".".to_string());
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
          match active_tab() {
            CodeHubTab::Files => rsx! {
              WorkspaceFilesPanel {
                session_id: sid,
                compact: false,
                on_dir_change: move |dir: String| {
                  browsed_subdir.set(dir);
                },
              }
            },
            CodeHubTab::Git => rsx! {
              GitExplorerPanel {
                session_id: sid,
                repo_path: effective_repo_path,
              }
            },
            CodeHubTab::Pr => rsx! {
              div { class: "flex h-full items-center justify-center rounded-md border border-dashed border-border bg-card p-8 text-center",
                div { class: "max-w-md space-y-2",
                  div { class: "text-sm font-semibold text-foreground",
                    {locale.pick("PR / MR 审查中心即将接入 Forge", "PR / MR Review Center (Forge)")}
                  }
                  div { class: "text-xs text-muted-foreground",
                    {locale.pick(
                      "在服务端启用 DSH_ENABLE_FORGE=1 并登录 gh / glab CLI 后，即可在此查看与审阅 GitHub / 私有 GitLab 合并请求。",
                      "Enable DSH_ENABLE_FORGE=1 on the server and sign in with gh / glab CLI to review GitHub and self-managed GitLab pull/merge requests here.",
                    )}
                  }
                }
              }
            },
          }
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
  #[props(default)] on_dir_change: Option<EventHandler<String>>,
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
  let mut show_hidden = use_signal(|| false);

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
          current_dir.set(display_dir.clone());
          if let Some(handler) = on_dir_change {
            handler.call(display_dir);
          }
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

  // Reload workspace root whenever `session_id` or `initial_path` changes.
  let sid_for_effect = session_id.clone();
  let init_path_for_effect = initial_path.clone();
  use_effect(use_reactive(
    (&sid_for_effect, &init_path_for_effect),
    move |(sid, maybe_path)| {
      selected_file_path.set(None);
      search_results.set(None);
      search_query.set(String::new());
      if let Some(target_path) = maybe_path
        && !target_path.trim().is_empty()
      {
        let parent = parent_rel_path(&target_path);
        load_dir(sid.clone(), parent);
        selected_file_path.set(Some(target_path));
      } else {
        load_dir(sid, ".".to_string());
      }
    },
  ));

  let sid_search = session_id.clone();
  let sid_up = session_id.clone();
  let sid_refresh = session_id.clone();
  let sid_nav = session_id.clone();
  let dir_now = current_dir();
  let is_root = dir_now == "." || dir_now.is_empty();
  let (visible_entries, hidden_count) = filter_directory_entries(&entries.read(), show_hidden());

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
            div { class: "flex shrink-0 items-center gap-1",
              if hidden_count > 0 || show_hidden() {
                Button {
                  variant: if show_hidden() { ButtonVariant::Soft } else { ButtonVariant::Ghost },
                  size: ButtonSize::Xs,
                  class: "whitespace-nowrap shrink-0",
                  title: locale.pick(
                    "切换是否显示 .git 等默认隐藏的系统目录",
                    "Toggle visibility of default-hidden entries such as .git",
                  ),
                  onclick: move |_| show_hidden.set(!show_hidden()),
                  if show_hidden() {
                    if is_en { "Hide .git" } else { "隐藏 .git" }
                  } else if is_en {
                    "Show hidden ({hidden_count})"
                  } else {
                    "显示隐藏 ({hidden_count})"
                  }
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
                            selected_file_path.set(Some(m_path.clone()));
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
          } else if visible_entries.is_empty() && !loading_dir() {
            div { class: "px-3 py-8 text-center text-xs text-muted-foreground space-y-2",
              div {
                if hidden_count > 0 {
                  if is_en {
                    "No visible files ({hidden_count} hidden)"
                  } else {
                    "当前无可见文件（已隐藏 {hidden_count} 项）"
                  }
                } else if is_en {
                  "This directory is empty"
                } else {
                  "此目录为空"
                }
              }
              if hidden_count > 0 {
                Button {
                  variant: ButtonVariant::Outline,
                  size: ButtonSize::Xs,
                  onclick: move |_| show_hidden.set(true),
                  if is_en { "Show hidden files" } else { "显示隐藏文件" }
                }
              }
            }
          } else {
            div { class: "space-y-0.5",
              for entry in visible_entries.iter() {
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
                          selected_file_path.set(Some(rel.clone()));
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

      // Right / Bottom: Shared Rich File Preview Pane (hidden when parent multi-tab workbench owns previews)
      if !external_preview {
        div { class: "{preview_col_cls}",
          if let Some(rel_path) = selected_file_path.read().clone() {
            FilePreviewPane {
              key: "{session_id}:{rel_path}",
              session_id: session_id.clone(),
              path: rel_path,
              show_mention_and_download: true,
              on_navigate_file: move |next_path: String| {
                let parent = parent_rel_path(&next_path);
                if parent != *current_dir.peek() {
                  load_dir(sid_nav.clone(), parent);
                }
                selected_file_path.set(Some(next_path));
              },
            }
          } else {
            div { class: "flex h-full items-center justify-center p-6 text-center text-xs text-muted-foreground",
              if is_en {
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

  #[test]
  fn hides_dot_git_and_os_metadata_by_default_until_toggled() {
    let entries = vec![
      WorkspaceDirectoryEntry {
        name: ".git".to_string(),
        entry_type: "directory".to_string(),
        size: None,
      },
      WorkspaceDirectoryEntry {
        name: ".gitignore".to_string(),
        entry_type: "file".to_string(),
        size: Some(42),
      },
      WorkspaceDirectoryEntry {
        name: ".DS_Store".to_string(),
        entry_type: "file".to_string(),
        size: Some(12),
      },
      WorkspaceDirectoryEntry {
        name: "README".to_string(),
        entry_type: "file".to_string(),
        size: Some(13),
      },
    ];

    let (visible, hidden) = filter_directory_entries(&entries, false);
    assert_eq!(hidden, 2);
    let names: Vec<&str> = visible.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, vec![".gitignore", "README"]);

    let (all_visible, hidden_after) = filter_directory_entries(&entries, true);
    assert_eq!(hidden_after, 0);
    assert_eq!(all_visible.len(), 4);
  }
}
