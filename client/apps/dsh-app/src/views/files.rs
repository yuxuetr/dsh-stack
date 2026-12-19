//! Workspace file browser, search, paginated rich preview, and Git/PR hub.
//! Supports both Desktop native Local Projects (`local_fs`) and Remote Sessions (`workspaceFiles/*`).

use dioxus::prelude::*;
use dioxus_shadcn::{
  Alert, AlertDescription, AlertStyle, AlertVariant, Button, ButtonSize, ButtonVariant, Empty,
  EmptyActions, EmptyDescription, EmptyHeader, EmptyTitle, InputSize, NativeSelect,
  NativeSelectOption, NativeSelectSize,
};
use crate::ime_input::Input;
use dsh_client_rs::{
  WorkspaceDirectoryEntry, WorkspaceFileSearchMatch, WorkspaceFileSearchRequest,
};

use crate::desktop;
use crate::i18n::{CopyKey, Locale};
use crate::local_fs::{
  list_local_directory, local_project_name, resolve_local_dir_string, search_local_files,
};
use crate::local_pty::default_local_cwd;
use crate::state::{AppState, BannerKind, InternalDraggedFile, NavSection};
use crate::transcript::session_display_title;
use crate::views::file_preview::FilePreviewPane;
use crate::views::git::GitExplorerPanel;
use crate::views::pr::{LocalPrPanel, PrReviewPanel};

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

/// Launch the native macOS folder picker off-thread and register the chosen local project.
pub fn pick_and_open_local_project(state: AppState, open_terminal: bool) {
  spawn(async move {
    let loc = *state.locale.peek();
    let default_dir = state
      .active_local_project
      .peek()
      .clone()
      .unwrap_or_else(default_local_cwd);
    let prompt = loc
      .pick("选择本地项目文件夹", "Select a local project folder")
      .to_string();
    let res = {
      #[cfg(not(target_arch = "wasm32"))]
      {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let _ = std::thread::Builder::new()
          .name("dsh-pick-folder".to_string())
          .spawn(move || {
            let _ = tx.send(desktop::pick_local_folder(&prompt, Some(&default_dir)));
          });
        rx.await
          .unwrap_or_else(|_| Err("Folder picker thread cancelled".to_string()))
      }
      #[cfg(target_arch = "wasm32")]
      {
        desktop::pick_local_folder(&prompt, Some(&default_dir))
      }
    };

    match res {
      Ok(Some(folder)) => {
        if let Some(clean) = state.add_or_select_local_project(&folder) {
          if open_terminal {
            state.open_local_terminal_at(clean.clone());
          } else {
            let mut scope = state.preferred_files_scope;
            scope.set("local".to_string());
            let mut nav = state.nav;
            nav.set(NavSection::Files);
          }
          let name = local_project_name(&clean);
          state.notify(
            BannerKind::Success,
            if loc == Locale::EnUs {
              format!("Opened local project \"{name}\"")
            } else {
              format!("已打开本地项目「{name}」")
            },
          );
        }
      }
      Ok(None) => {}
      Err(err) => {
        state.notify(
          BannerKind::Error,
          format!(
            "{}{err}",
            loc.pick("选择本地文件夹失败：", "Failed to pick local folder: ")
          ),
        );
      }
    }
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
  let caps = state.capabilities();
  let supports_local = caps.local_workspace_tools;
  let local_projects = state.local_projects.read().clone();
  let active_local = state.active_local_project.read().clone();

  let scope_now = if supports_local {
    (state.preferred_files_scope)()
  } else {
    "remote".to_string()
  };
  let is_local_scope = supports_local && scope_now != "remote";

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
  let mut manual_path = use_signal(String::new);
  let mut show_manual_input = use_signal(|| false);

  let effective_tab = active_tab();

  let effective_remote_repo_path = {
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

  let effective_local_dir = active_local
    .as_deref()
    .map(|root| resolve_local_dir_string(root, &browsed_subdir.read()));

  let mut open_manual_local_dir = move || {
    let raw = manual_path.read().trim().to_string();
    if raw.is_empty() {
      return;
    }
    let loc = *state.locale.peek();
    if !std::path::Path::new(&raw).is_dir() {
      state.notify(
        BannerKind::Error,
        if loc == Locale::EnUs {
          format!("Directory does not exist: {raw}")
        } else {
          format!("本地目录不存在：{raw}")
        },
      );
      return;
    }
    if state.add_or_select_local_project(&raw).is_some() {
      browsed_subdir.set(".".to_string());
      manual_path.set(String::new());
      show_manual_input.set(false);
    }
  };

  rsx! {
    div { class: "flex h-full flex-col gap-3 p-4 sm:p-5 overflow-hidden",
      div { class: "flex flex-col gap-2 lg:flex-row lg:items-center lg:justify-between shrink-0",
        div { class: "space-y-1 min-w-0",
          div { class: "flex flex-wrap items-center gap-2",
            h1 { class: "text-lg font-semibold text-foreground", "{locale.t(CopyKey::FilesHeading)}" }

            if supports_local {
              div { class: "inline-flex items-center gap-1 rounded-md border border-border bg-muted/40 p-0.5",
                Button {
                  variant: if is_local_scope { ButtonVariant::Primary } else { ButtonVariant::Ghost },
                  size: ButtonSize::Xs,
                  class: "whitespace-nowrap shrink-0",
                  onclick: move |_| {
                    let mut sc = state.preferred_files_scope;
                    sc.set("local".to_string());
                    browsed_subdir.set(".".to_string());
                  },
                  {locale.pick("本机项目 (Local)", "Local Project")}
                }
                Button {
                  variant: if !is_local_scope { ButtonVariant::Primary } else { ButtonVariant::Ghost },
                  size: ButtonSize::Xs,
                  class: "whitespace-nowrap shrink-0",
                  onclick: move |_| {
                    let mut sc = state.preferred_files_scope;
                    sc.set("remote".to_string());
                    browsed_subdir.set(".".to_string());
                  },
                  {locale.pick("远端工作区 (Server)", "Remote Server")}
                }
              }
            }

            div { class: "dsh-tabs-scroll inline-flex items-center gap-1 rounded-md border border-border bg-muted/40 p-0.5",
              Button {
                variant: if effective_tab == CodeHubTab::Files { ButtonVariant::Soft } else { ButtonVariant::Ghost },
                size: ButtonSize::Xs,
                class: "whitespace-nowrap shrink-0",
                onclick: move |_| active_tab.set(CodeHubTab::Files),
                {locale.pick("文件", "Files")}
              }
              Button {
                variant: if effective_tab == CodeHubTab::Git { ButtonVariant::Soft } else { ButtonVariant::Ghost },
                size: ButtonSize::Xs,
                class: "whitespace-nowrap shrink-0",
                onclick: move |_| active_tab.set(CodeHubTab::Git),
                "Git"
              }
              Button {
                variant: if effective_tab == CodeHubTab::Pr { ButtonVariant::Soft } else { ButtonVariant::Ghost },
                size: ButtonSize::Xs,
                class: "whitespace-nowrap shrink-0",
                onclick: move |_| active_tab.set(CodeHubTab::Pr),
                "PR / MR"
              }
            }
          }
          p { class: "text-xs text-muted-foreground",
            match (is_local_scope, effective_tab) {
              (true, CodeHubTab::Files) => {
                if is_en {
                  "Browse, search, and preview local Mac project files directly; open any folder in Local Terminal or Finder."
                } else {
                  "直接浏览、搜索并富预览本机项目文件（Markdown、代码、JSON、CSV、图片、PDF），支持一键打开本机终端或 Finder。"
                }
              }
              (true, CodeHubTab::Git) => {
                if is_en {
                  "Inspect your local repository's multi-branch SVG commit graph, uncommitted changes, and Unified / Split diffs."
                } else {
                  "直接查看本机仓库的多分支 SVG 提交拓扑图、工作区未提交变更及 Unified / Split 双栏代码 Diff。"
                }
              }
              (false, CodeHubTab::Files) => {
                if is_en {
                  "Browse, search, and rich-preview remote server workspace files (Markdown, images, PDF, JSON, CSV, code)."
                } else {
                  "按需浏览、搜索并富预览远端服务器工作区文件（Markdown、图片、PDF、JSON、CSV 与源码高亮）。"
                }
              }
              (false, CodeHubTab::Git) => {
                if is_en {
                  "Inspect remote repository branch graphs, working-tree changes, and Unified / Split diffs."
                } else {
                  "查看远端仓库的多分支 SVG 提交拓扑图、工作区未提交变更及 Unified / Split 双栏代码 Diff。"
                }
              }
              (true, CodeHubTab::Pr) => {
                if is_en {
                  "Review GitHub, GHES, GitLab, and self-managed HTTPS GitLab PR / MR directly via local gh / glab CLI."
                } else {
                  "直接调用本机 gh / glab CLI 审查当前本地仓库在 GitHub、GHES 或企业私有 GitLab 上的 PR / MR 与 Diff。"
                }
              }
              (false, CodeHubTab::Pr) => {
                if is_en {
                  "Review GitHub, GitHub Enterprise, and self-managed GitLab pull/merge requests via Forge."
                } else {
                  "通过上游 Forge 审查 GitHub、GitHub Enterprise 与私有自托管 GitLab 的 PR / MR。"
                }
              }
            }
          }
        }

        if is_local_scope {
          div { class: "flex flex-wrap items-center gap-1.5",
            if !local_projects.is_empty() {
              div { class: "w-56 sm:w-64",
                NativeSelect {
                  size: NativeSelectSize::Sm,
                  "aria-label": locale.pick("选择本地项目", "Select local project"),
                  on_value_change: move |dir: String| {
                    let _ = state.add_or_select_local_project(&dir);
                    browsed_subdir.set(".".to_string());
                  },
                  for proj in local_projects.iter() {
                    NativeSelectOption {
                      key: "{proj}",
                      value: proj.clone(),
                      selected: active_local.as_deref() == Some(proj.as_str()),
                      "{local_project_name(proj)} ({proj})"
                    }
                  }
                }
              }
            }
            if desktop::can_pick_local_folder() {
              Button {
                variant: ButtonVariant::Primary,
                size: ButtonSize::Xs,
                class: "whitespace-nowrap shrink-0",
                onclick: move |_| pick_and_open_local_project(state, false),
                {locale.pick("+ 打开本地文件夹…", "+ Open Folder…")}
              }
            }
            Button {
              variant: ButtonVariant::Outline,
              size: ButtonSize::Xs,
              class: "whitespace-nowrap shrink-0",
              onclick: move |_| {
                let next = !*show_manual_input.peek();
                show_manual_input.set(next);
              },
              {locale.pick("输入路径", "Enter Path")}
            }
            if let Some(dir_now) = effective_local_dir.clone() {
              {
                let dir_for_term = dir_now.clone();
                let dir_for_finder = dir_now.clone();
                rsx! {
                  Button {
                    variant: ButtonVariant::Secondary,
                    size: ButtonSize::Xs,
                    class: "whitespace-nowrap shrink-0",
                    title: locale.pick("在底部快捷终端打开此目录 (⌃`)", "Open this directory in bottom Quick Terminal (⌃`)"),
                    onclick: move |_| state.open_quick_terminal_at(dir_for_term.clone()),
                    {locale.pick(">_ 本机终端", ">_ Terminal")}
                  }
                  Button {
                    variant: ButtonVariant::Outline,
                    size: ButtonSize::Xs,
                    class: "whitespace-nowrap shrink-0",
                    onclick: move |_| {
                      let _ = desktop::reveal_in_finder(&dir_for_finder);
                    },
                    "Finder"
                  }
                }
              }
            }
            if let Some(cur_proj) = active_local.clone() {
              Button {
                variant: ButtonVariant::Ghost,
                size: ButtonSize::Xs,
                class: "whitespace-nowrap shrink-0",
                title: locale.pick("从列表移除当前本地项目（不删除磁盘文件）", "Remove from list (files on disk are untouched)"),
                onclick: move |_| {
                  state.remove_local_project(&cur_proj);
                  browsed_subdir.set(".".to_string());
                },
                "✕"
              }
            }
          }
        } else if connected && !snap.sessions.is_empty() {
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

      if is_local_scope && show_manual_input() {
        div { class: "flex flex-wrap items-center gap-2 rounded-md border border-border bg-muted/30 p-2.5 shrink-0",
          Input {
            size: InputSize::Sm,
            class: "dsh-mono flex-1 min-w-52",
            placeholder: locale.pick("粘贴本地项目绝对路径并按 Enter…", "Paste local project directory path and press Enter…"),
            value: manual_path(),
            on_value_change: move |v: String| manual_path.set(v),
            onkeydown: move |evt: KeyboardEvent| {
              if evt.key() == Key::Enter {
                evt.prevent_default();
                open_manual_local_dir();
              }
            },
          }
          Button {
            variant: ButtonVariant::Primary,
            size: ButtonSize::Xs,
            onclick: move |_| open_manual_local_dir(),
            {locale.pick("打开目录", "Open")}
          }
          Button {
            variant: ButtonVariant::Ghost,
            size: ButtonSize::Xs,
            onclick: move |_| show_manual_input.set(false),
            "{locale.t(CopyKey::CommonCancel)}"
          }
        }
      }

      if is_local_scope {
        if let Some(root_dir) = active_local {
          div { class: "min-h-0 flex-1 overflow-hidden",
            match effective_tab {
              CodeHubTab::Files => rsx! {
                WorkspaceFilesPanel {
                  key: "local-files:{root_dir}",
                  session_id: active_sid.clone().unwrap_or_default(),
                  local_root: Some(root_dir.clone()),
                  compact: false,
                  on_dir_change: move |dir: String| {
                    browsed_subdir.set(dir);
                  },
                }
              },
              CodeHubTab::Git => rsx! {
                GitExplorerPanel {
                  key: "local-git:{root_dir}",
                  session_id: active_sid.clone().unwrap_or_default(),
                  repo_path: effective_local_dir.unwrap_or(root_dir),
                  local_mode: true,
                }
              },
              CodeHubTab::Pr => rsx! {
                LocalPrPanel {
                  key: "local-pr:{root_dir}",
                  repo_path: effective_local_dir.unwrap_or(root_dir),
                }
              },
            }
          }
        } else {
          div { class: "mx-auto flex max-w-xl flex-1 items-center justify-center py-6",
            Empty {
              EmptyHeader {
                EmptyTitle {
                  {locale.pick("打开一个本地项目文件夹", "Open a Local Project Folder")}
                }
                EmptyDescription {
                  {locale.pick(
                    "无需把代码放到远端服务器：直接选择你电脑上的项目目录，即可浏览代码/Markdown、查看本地 Git 分支图，并一键在当前目录启动本机 Zsh / Starship 终端。",
                    "No need to put your code on the remote server: pick any folder on your machine to browse files/Markdown, inspect its local Git graph, and launch your local Zsh / Starship terminal in one click.",
                  )}
                }
              }
              EmptyActions {
                if desktop::can_pick_local_folder() {
                  Button {
                    variant: ButtonVariant::Primary,
                    size: ButtonSize::Sm,
                    onclick: move |_| pick_and_open_local_project(state, false),
                    {locale.pick("选择本地项目文件夹…", "Choose Local Folder…")}
                  }
                }
                Button {
                  variant: ButtonVariant::Outline,
                  size: ButtonSize::Sm,
                  onclick: move |_| {
                    let home = default_local_cwd();
                    let _ = state.add_or_select_local_project(&home);
                    browsed_subdir.set(".".to_string());
                  },
                  {locale.pick("打开主目录 ($HOME)", "Open Home ($HOME)")}
                }
                Button {
                  variant: ButtonVariant::Ghost,
                  size: ButtonSize::Sm,
                  onclick: move |_| show_manual_input.set(true),
                  {locale.pick("手动输入路径", "Enter Path")}
                }
              }
            }
          }
        }
      } else if !connected {
        div { class: "mx-auto max-w-2xl p-6",
          Empty {
            EmptyHeader {
              EmptyTitle { "{locale.t(CopyKey::CommonNotConnected)}" }
              EmptyDescription {
                if is_en {
                  "Connect to a DSH Server first to browse remote workspace files, or switch to Local Project mode."
                } else {
                  "请先连接到一台 DSH Server 以浏览远端工作区文件，或切换到「本机项目 (Local)」直接打开本地目录。"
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
              if supports_local {
                Button {
                  variant: ButtonVariant::Outline,
                  size: ButtonSize::Sm,
                  onclick: move |_| {
                    let mut sc = state.preferred_files_scope;
                    sc.set("local".to_string());
                  },
                  {locale.pick("切换到本机项目", "Switch to Local Project")}
                }
              }
            }
          }
        }
      } else if let Some(sid) = active_sid {
        div { class: "min-h-0 flex-1 overflow-hidden",
          match effective_tab {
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
                repo_path: effective_remote_repo_path,
              }
            },
            CodeHubTab::Pr => rsx! {
              PrReviewPanel {
                session_id: sid,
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
                "Remote workspace files are scoped to a session; create a workspace and session in Sessions first."
              } else {
                "远端工作区文件作用域绑定到会话；请先在「会话」页创建一个工作区和会话。"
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
/// Supports both remote server sessions (`workspaceFiles/*`) and direct Desktop local roots (`local_root`).
#[component]
pub fn WorkspaceFilesPanel(
  session_id: String,
  #[props(default)] local_root: Option<String>,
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

  let mut local_root_sig = use_signal(|| local_root.clone());
  if *local_root_sig.peek() != local_root {
    local_root_sig.set(local_root.clone());
  }
  let mut load_dir = move |sid: String, path: String| {
    let target = if path.trim().is_empty() {
      ".".to_string()
    } else {
      path
    };
    let lroot = local_root_sig.peek().clone();
    loading_dir.set(true);
    dir_error.set(None);
    spawn(async move {
      let res = if let Some(root) = lroot {
        #[cfg(not(target_arch = "wasm32"))]
        {
          let (tx, rx) = tokio::sync::oneshot::channel();
          let t_c = target.clone();
          let _ = std::thread::Builder::new()
            .name("dsh-local-readdir".to_string())
            .spawn(move || {
              let _ = tx.send(list_local_directory(&root, &t_c));
            });
          rx.await
            .unwrap_or_else(|_| Err("Local directory read cancelled".to_string()))
        }
        #[cfg(target_arch = "wasm32")]
        {
          list_local_directory(&root, &target)
        }
      } else {
        let Some(client) = state.and_then(|s| s.client.peek().clone()) else {
          loading_dir.set(false);
          return;
        };
        client
          .list_workspace_files(sid, target.clone())
          .await
          .map_err(|e| e.to_string())
      };

      match res {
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

  // Reload workspace root whenever `session_id`, `local_root`, or `initial_path` changes.
  let sid_for_effect = session_id.clone();
  let lroot_for_effect = local_root.clone();
  let init_path_for_effect = initial_path.clone();
  use_effect(use_reactive(
    (&sid_for_effect, &lroot_for_effect, &init_path_for_effect),
    move |(sid, _lroot, maybe_path)| {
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
  let lroot_search = local_root.clone();
  let sid_up = session_id.clone();
  let sid_refresh = session_id.clone();
  let sid_nav = session_id.clone();
  let lroot_term = local_root.clone();
  let dir_now = current_dir();
  let is_root = dir_now == "." || dir_now.is_empty();
  let (visible_entries, hidden_count) = filter_directory_entries(&entries.read(), show_hidden());

  let external_preview = on_select_file.is_some();
  let allow_drag = state
    .map(|s| s.capabilities().desktop_drag_and_split)
    .unwrap_or(true);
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
                let lroot = lroot_search.clone();
                searching.set(true);
                dir_error.set(None);
                spawn(async move {
                  let res = if let Some(root) = lroot {
                    #[cfg(not(target_arch = "wasm32"))]
                    {
                      let (tx, rx) = tokio::sync::oneshot::channel();
                      let _ = std::thread::Builder::new()
                        .name("dsh-local-search".to_string())
                        .spawn(move || {
                          let _ = tx.send(search_local_files(&root, &q, 80));
                        });
                      rx.await
                        .unwrap_or_else(|_| Err("Local search worker cancelled".to_string()))
                    }
                    #[cfg(target_arch = "wasm32")]
                    {
                      search_local_files(&root, &q, 80)
                    }
                  } else if let Some(client) = state.and_then(|s| s.client.peek().clone()) {
                    let req = WorkspaceFileSearchRequest {
                      query: q,
                      excluded_paths: vec![".git".to_string(), "node_modules".to_string()],
                      include_hidden: false,
                      respect_gitignore: true,
                    };
                    client
                      .search_workspace_files(sid, req)
                      .await
                      .map(|r| r.matches)
                      .map_err(|e| e.to_string())
                  } else {
                    searching.set(false);
                    return;
                  };
                  match res {
                    Ok(matches) => search_results.set(Some(matches)),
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
              if let Some(root) = lroot_term.clone() {
                {
                  let term_dir = resolve_local_dir_string(&root, &dir_now);
                  rsx! {
                    Button {
                      variant: ButtonVariant::Ghost,
                      size: ButtonSize::Xs,
                      class: "whitespace-nowrap shrink-0",
                      title: locale.pick("在此目录打开本机终端", "Open Local Terminal in this folder"),
                      onclick: move |_| {
                        if let Some(state) = state {
                          state.open_local_terminal_at(term_dir.clone());
                        }
                      },
                      ">_"
                    }
                  }
                }
              }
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
                    let drag_path = m.path.clone();
                    let drag_root = local_root.clone();
                    let is_dir = m.entry_type == "directory";
                    let sid = session_id.clone();
                    let match_cls = if allow_drag {
                      "flex w-full cursor-grab active:cursor-grabbing items-center justify-between gap-2 rounded-md px-2.5 py-1.5 text-left text-xs hover:bg-accent transition-colors"
                    } else {
                      "flex w-full items-center justify-between gap-2 rounded-md px-2.5 py-2 text-left text-xs hover:bg-accent transition-colors"
                    };
                    rsx! {
                      button {
                        key: "{m.path}",
                        r#type: "button",
                        draggable: if allow_drag { "true" } else { "false" },
                        title: if allow_drag {
                          locale.pick(
                            "拖入对话区即可插入 @引用或图片附件",
                            "Drag into chat to insert @mention or attach image",
                          )
                        } else {
                          ""
                        },
                        class: "{match_cls}",
                        ondragstart: move |_| {
                          if allow_drag && let Some(st) = state {
                            let mut df = st.dragged_file;
                            df.set(Some(InternalDraggedFile {
                              path: drag_path.clone(),
                              local_root: drag_root.clone(),
                              is_dir,
                            }));
                          }
                        },
                        ondragend: move |_| {
                          if let Some(st) = state {
                            let mut df = st.dragged_file;
                            df.set(None);
                          }
                        },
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
                  let drag_path = rel.clone();
                  let drag_root = local_root.clone();
                  let is_dir = entry.entry_type == "directory";
                  let is_selected = selected_file_path.read().as_deref() == Some(rel.as_str());
                  let sid = session_id.clone();
                  let row_cls = match (is_selected, allow_drag) {
                    (true, true) => "flex w-full cursor-grab active:cursor-grabbing items-center justify-between gap-2 rounded-md bg-accent px-2.5 py-1.5 text-left text-xs text-accent-foreground",
                    (false, true) => "flex w-full cursor-grab active:cursor-grabbing items-center justify-between gap-2 rounded-md px-2.5 py-1.5 text-left text-xs hover:bg-accent/60 transition-colors",
                    (true, false) => "flex w-full items-center justify-between gap-2 rounded-md bg-accent px-2.5 py-2 text-left text-xs text-accent-foreground",
                    (false, false) => "flex w-full items-center justify-between gap-2 rounded-md px-2.5 py-2 text-left text-xs hover:bg-accent/60 transition-colors",
                  };
                  rsx! {
                    button {
                      key: "{rel}",
                      r#type: "button",
                      draggable: if allow_drag { "true" } else { "false" },
                      title: if allow_drag {
                        locale.pick(
                          "拖入对话区即可插入 @引用或图片附件",
                          "Drag into chat to insert @mention or attach image",
                        )
                      } else {
                        ""
                      },
                      class: "{row_cls}",
                      ondragstart: move |_| {
                        if allow_drag && let Some(st) = state {
                          let mut df = st.dragged_file;
                          df.set(Some(InternalDraggedFile {
                            path: drag_path.clone(),
                            local_root: drag_root.clone(),
                            is_dir,
                          }));
                        }
                      },
                      ondragend: move |_| {
                        if let Some(st) = state {
                          let mut df = st.dragged_file;
                          df.set(None);
                        }
                      },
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
              key: "{session_id}:{local_root.as_deref().unwrap_or(\"\")}:{rel_path}",
              session_id: session_id.clone(),
              local_root: local_root.clone(),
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
