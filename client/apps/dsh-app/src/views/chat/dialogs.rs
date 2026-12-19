//! Remote workspace picker dialog (directory browsing, mkdir, and controlled Git clone).

use dioxus::prelude::*;
use dioxus_shadcn::{
  Alert, AlertDescription, AlertStyle, AlertVariant, Badge, BadgeSize, BadgeStyle, BadgeVariant,
  Button, ButtonSize, ButtonVariant, Dialog, DialogClose, DialogContent, DialogDescription,
  DialogOverlay, DialogTitle, InputSize, Label, Spinner, SpinnerSize, Switch, SwitchSize,
  Tabs, TabsContent, TabsList, TabsTrigger, TabsVariant,
};
use crate::ime_input::Input;
use dsh_client_rs::{
  DirectoryListing, ExecHostOptionListing, ExecHostOptionState, HandoffPublishRequest,
  PairCodeRequest, SessionHandoffRecord, WorkspaceCloneRequest, build_pairing_deep_link,
};

use crate::clipboard;
use crate::hosts::is_loopback_url;
use crate::i18n::{CopyKey, Locale};
use crate::local_agent::probe_desktop_bridge;
use crate::state::{AppState, BannerKind, mark_published_handoff};
use crate::views::im_bots::qr_svg_geometry;

pub(super) fn preview_clone_target_dir(url: &str, custom_name: &str) -> String {
  let trimmed_name = custom_name.trim();
  if !trimmed_name.is_empty() {
    return trimmed_name.to_string();
  }
  let mut tail = url.trim().trim_end_matches('/');
  if let Some(stripped) = tail.strip_suffix(".git") {
    tail = stripped;
  }
  let slash = tail.rfind('/').map(|idx| idx + 1).unwrap_or(0);
  let colon = tail.rfind(':').map(|idx| idx + 1).unwrap_or(0);
  let start = slash.max(colon);
  tail.get(start..).unwrap_or("").trim().to_string()
}

#[component]
pub(super) fn WorkspacePickerDialog(mut open: Signal<bool>) -> Element {
  let state = use_context::<AppState>();
  let locale = (state.locale)();
  let mut active_tab = use_signal(|| "browse".to_string());
  let mut listing = use_signal(|| None::<DirectoryListing>);
  let mut path_input = use_signal(|| "/workspaces".to_string());
  let mut new_folder = use_signal(String::new);
  let mut loading = use_signal(|| false);
  let mut creating_dir = use_signal(|| false);
  let mut clone_url = use_signal(String::new);
  let mut clone_parent = use_signal(|| "/workspaces".to_string());
  let mut clone_dir_name = use_signal(String::new);
  let mut clone_branch = use_signal(String::new);
  let mut clone_shallow = use_signal(|| true);
  let mut cloning = use_signal(|| false);
  let mut error_msg = use_signal(|| None::<String>);

  let mut browse = move |target: Option<String>| {
    loading.set(true);
    error_msg.set(None);
    spawn(async move {
      let Some(client) = state.client.peek().clone() else {
        loading.set(false);
        return;
      };
      match client.list_directories(target.as_deref()).await {
        Ok(dir) => {
          path_input.set(dir.path.clone());
          if dir.path.starts_with("/workspaces") {
            clone_parent.set(dir.path.clone());
          }
          listing.set(Some(dir));
        }
        Err(err) => {
          let loc = *state.locale.peek();
          error_msg.set(Some(format!(
            "{}{err}",
            loc.pick("读取远端目录失败：", "Failed to list remote directory: ")
          )));
        }
      }
      loading.set(false);
    });
  };

  use_effect(move || {
    if open() {
      error_msg.set(None);
      browse(Some("/workspaces".to_string()));
    }
  });

  let inferred_name = preview_clone_target_dir(&clone_url.read(), &clone_dir_name.read());
  let preview_full_path = {
    let parent = clone_parent.read().trim().trim_end_matches('/').to_string();
    if inferred_name.is_empty() {
      String::new()
    } else if parent.is_empty() {
      format!("/workspaces/{inferred_name}")
    } else {
      format!("{parent}/{inferred_name}")
    }
  };

  rsx! {
    Dialog {
      open: Some(open()),
      on_open_change: move |next| open.set(next),
      DialogOverlay {}
      DialogContent { class: "max-w-lg max-h-[85vh] flex flex-col gap-3 overflow-hidden",
        DialogClose { "✕" }
        DialogTitle {
          if locale == Locale::EnUs { "Add Remote Workspace" } else { "添加远端工作区" }
        }
        DialogDescription {
          if locale == Locale::EnUs {
            "Browse or create a remote directory, or clone a Git repository into server /workspaces and register it as a Workspace."
          } else {
            "浏览/新建远端目录，或直接将 Git 仓库克隆到服务端 /workspaces 并注册为 Workspace。"
          }
        }

        Tabs {
          value: Some(active_tab()),
          on_value_change: move |next: String| {
            error_msg.set(None);
            active_tab.set(next);
          },
          variant: TabsVariant::Underline,
          TabsList { class: "w-full",
            TabsTrigger { value: "browse",
              span {
                if locale == Locale::EnUs { "Browse / New Folder" } else { "浏览 / 新建目录" }
              }
            }
            TabsTrigger { value: "clone",
              span {
                if locale == Locale::EnUs { "Clone Git Repo" } else { "克隆 Git 仓库" }
              }
            }
          }

          TabsContent { value: "browse", class: "pt-3 space-y-3",
            div { class: "flex items-center gap-1.5",
              Input {
                size: InputSize::Sm,
                class: "dsh-mono",
                value: path_input(),
                on_value_change: move |v: String| path_input.set(v),
              }
              Button {
                variant: ButtonVariant::Outline,
                size: ButtonSize::Xs,
                class: "whitespace-nowrap shrink-0",
                loading: loading(),
                onclick: move |_| {
                  let p = path_input.read().trim().to_string();
                  browse((!p.is_empty()).then_some(p));
                },
                if locale == Locale::EnUs { "Go" } else { "跳转" }
              }
            }

            if let Some(dir) = listing.read().clone() {
              div { class: "flex flex-wrap items-center gap-1 text-xs",
                for crumb in dir.crumbs.iter() {
                  {
                    let cpath = crumb.path.clone();
                    rsx! {
                      button {
                        key: "{crumb.path}",
                        r#type: "button",
                        class: "rounded bg-muted px-1.5 py-0.5 text-[11px] text-foreground hover:bg-accent dsh-mono",
                        onclick: move |_| browse(Some(cpath.clone())),
                        "{crumb.name}"
                      }
                    }
                  }
                }
              }

              div { class: "min-h-36 max-h-52 overflow-y-auto rounded-md border border-border p-1.5 space-y-0.5",
                if dir.entries.is_empty() {
                  div { class: "py-6 text-center text-xs text-muted-foreground",
                    if locale == Locale::EnUs { "No subdirectories in this folder" } else { "此目录下无子文件夹" }
                  }
                } else {
                  for entry in dir.entries.iter() {
                    {
                      let epath = entry.path.clone();
                      rsx! {
                        button {
                          key: "{entry.path}",
                          r#type: "button",
                          class: "flex w-full items-center gap-2 rounded px-2 py-1.5 text-left text-xs hover:bg-accent dsh-mono",
                          onclick: move |_| browse(Some(epath.clone())),
                          span { "📁 {entry.name}" }
                        }
                      }
                    }
                  }
                }
              }
            }

            div { class: "space-y-1.5",
              div { class: "flex items-center gap-1.5",
                Input {
                  size: InputSize::Sm,
                  placeholder: locale.pick("在当前目录新建子文件夹名称...", "New subfolder name in current directory..."),
                  value: new_folder(),
                  on_value_change: move |v: String| new_folder.set(v),
                }
                Button {
                  variant: ButtonVariant::Secondary,
                  size: ButtonSize::Xs,
                  class: "whitespace-nowrap shrink-0",
                  loading: creating_dir(),
                  disabled: new_folder.read().trim().is_empty() || creating_dir(),
                  onclick: move |_| {
                    let base = path_input.read().trim().to_string();
                    let name = new_folder.read().trim().to_string();
                    if base.is_empty() || name.is_empty() {
                      return;
                    }
                    creating_dir.set(true);
                    error_msg.set(None);
                    spawn(async move {
                      if let Some(client) = state.client.peek().clone() {
                        match client.create_directory(base, name).await {
                          Ok(created_path) => {
                            new_folder.set(String::new());
                            browse(Some(created_path));
                          }
                          Err(err) => error_msg.set(Some(format!(
                            "{}{err}",
                            locale.pick("新建目录失败：", "Failed to create directory: ")
                          ))),
                        }
                      }
                      creating_dir.set(false);
                    });
                  },
                  if locale == Locale::EnUs { "+ New Folder" } else { "+ 新建目录" }
                }
              }
              if !new_folder.read().trim().is_empty() {
                div { class: "flex justify-end",
                  Button {
                    variant: ButtonVariant::Outline,
                    size: ButtonSize::Xs,
                    class: "whitespace-nowrap shrink-0",
                    loading: creating_dir(),
                    onclick: move |_| {
                      let base = path_input.read().trim().to_string();
                      let name = new_folder.read().trim().to_string();
                      if base.is_empty() || name.is_empty() {
                        return;
                      }
                      creating_dir.set(true);
                      error_msg.set(None);
                      spawn(async move {
                        if let Some(client) = state.client.peek().clone() {
                          match client.create_directory(base, name).await {
                            Ok(created_path) => {
                              new_folder.set(String::new());
                              match client.create_workspace(created_path).await {
                                Ok(res) => {
                                  open.set(false);
                                  let msg = if locale == Locale::EnUs {
                                    format!("Created folder and registered workspace \"{}\"", res.workspace.title)
                                  } else {
                                    format!("已新建目录并注册工作区「{}」", res.workspace.title)
                                  };
                                  state.notify(BannerKind::Success, msg);
                                }
                                Err(err) => error_msg.set(Some(format!(
                                  "{}{err}",
                                  locale.pick(
                                    "目录已创建，但注册工作区失败：",
                                    "Directory created, but failed to register workspace: "
                                  )
                                ))),
                              }
                            }
                            Err(err) => error_msg.set(Some(format!(
                              "{}{err}",
                              locale.pick("新建目录失败：", "Failed to create directory: ")
                            ))),
                          }
                        }
                        creating_dir.set(false);
                      });
                    },
                    if locale == Locale::EnUs { "Create & Register Workspace" } else { "新建并设为工作区" }
                  }
                }
              }
            }

            div { class: "flex justify-end gap-2 pt-1",
              Button {
                variant: ButtonVariant::Outline,
                size: ButtonSize::Sm,
                class: "whitespace-nowrap shrink-0",
                onclick: move |_| open.set(false),
                "{locale.t(CopyKey::CommonCancel)}"
              }
              Button {
                variant: ButtonVariant::Primary,
                size: ButtonSize::Sm,
                class: "whitespace-nowrap shrink-0",
                onclick: move |_| {
                  let target = path_input.read().trim().to_string();
                  if target.is_empty() {
                    return;
                  }
                  spawn(async move {
                    if let Some(client) = state.client.peek().clone() {
                      match client.create_workspace(target).await {
                        Ok(res) => {
                          open.set(false);
                          let msg = if locale == Locale::EnUs {
                            format!("Registered workspace \"{}\"", res.workspace.title)
                          } else {
                            format!("已注册工作区「{}」", res.workspace.title)
                          };
                          state.notify(BannerKind::Success, msg);
                        }
                        Err(err) => error_msg.set(Some(format!(
                          "{}{err}",
                          locale.pick("注册工作区失败：", "Failed to register workspace: ")
                        ))),
                      }
                    }
                  });
                },
                if locale == Locale::EnUs { "Use Current Folder" } else { "将当前目录设为工作区" }
              }
            }
          }

          TabsContent { value: "clone", class: "pt-3 space-y-3",
            div { class: "space-y-1",
              Label { class: "text-xs",
                if locale == Locale::EnUs { "Git repository URL (HTTPS / SSH)" } else { "Git 仓库地址（HTTPS / SSH）" }
              }
              Input {
                size: InputSize::Sm,
                class: "dsh-mono",
                r#type: "url",
                inputmode: "url",
                autocomplete: "off",
                autocapitalize: "none",
                autocorrect: "off",
                "spellcheck": "false",
                placeholder: locale.pick(
                  "https://github.com/org/repo.git 或 git@github.com:org/repo.git",
                  "https://github.com/org/repo.git or git@github.com:org/repo.git"
                ),
                value: clone_url(),
                on_value_change: move |v: String| {
                  error_msg.set(None);
                  clone_url.set(v);
                },
              }
            }

            div { class: "grid grid-cols-1 gap-2 sm:grid-cols-2",
              div { class: "space-y-1",
                Label { class: "text-xs",
                  if locale == Locale::EnUs {
                    "Target parent directory (within /workspaces)"
                  } else {
                    "目标父目录（限定在 /workspaces 内）"
                  }
                }
                Input {
                  size: InputSize::Sm,
                  class: "dsh-mono",
                  placeholder: "/workspaces",
                  value: clone_parent(),
                  on_value_change: move |v: String| clone_parent.set(v),
                }
              }
              div { class: "space-y-1",
                Label { class: "text-xs",
                  if locale == Locale::EnUs {
                    "Target folder name (optional, auto-inferred)"
                  } else {
                    "目标目录名（可选，留空自动推导）"
                  }
                }
                Input {
                  size: InputSize::Sm,
                  class: "dsh-mono",
                  placeholder: if inferred_name.is_empty() { "repo-name".to_string() } else { inferred_name.clone() },
                  value: clone_dir_name(),
                  on_value_change: move |v: String| clone_dir_name.set(v),
                }
              }
            }

            div { class: "grid grid-cols-1 gap-2 sm:grid-cols-2 sm:items-end",
              div { class: "space-y-1",
                Label { class: "text-xs",
                  if locale == Locale::EnUs { "Branch (optional)" } else { "指定分支（可选）" }
                }
                Input {
                  size: InputSize::Sm,
                  class: "dsh-mono",
                  placeholder: locale.pick("留空使用默认分支", "Leave empty for default branch"),
                  value: clone_branch(),
                  on_value_change: move |v: String| clone_branch.set(v),
                }
              }
              div { class: "flex items-center justify-between rounded-md border border-border px-2.5 py-1.5",
                span { class: "text-xs text-foreground",
                  if locale == Locale::EnUs { "Shallow clone (--depth 1)" } else { "浅克隆 (--depth 1)" }
                }
                Switch {
                  size: SwitchSize::Sm,
                  checked: clone_shallow(),
                  on_checked_change: move |checked: bool| clone_shallow.set(checked),
                }
              }
            }

            if !preview_full_path.is_empty() {
              div { class: "rounded-md bg-muted/40 px-2.5 py-1.5 text-[11px] text-muted-foreground dsh-mono break-all",
                if locale == Locale::EnUs {
                  "Target path: {preview_full_path}"
                } else {
                  "目标路径：{preview_full_path}"
                }
              }
            }

            div { class: "flex justify-end gap-2 pt-1",
              Button {
                variant: ButtonVariant::Outline,
                size: ButtonSize::Sm,
                class: "whitespace-nowrap shrink-0",
                disabled: cloning(),
                onclick: move |_| open.set(false),
                "{locale.t(CopyKey::CommonCancel)}"
              }
              Button {
                variant: ButtonVariant::Primary,
                size: ButtonSize::Sm,
                class: "whitespace-nowrap shrink-0",
                loading: cloning(),
                disabled: clone_url.read().trim().is_empty() || cloning(),
                onclick: move |_| {
                  let url = clone_url.read().trim().to_string();
                  if url.is_empty() {
                    return;
                  }
                  let parent = clone_parent.read().trim().to_string();
                  let dir_name = clone_dir_name.read().trim().to_string();
                  let branch = clone_branch.read().trim().to_string();
                  let shallow = clone_shallow();
                  let req = WorkspaceCloneRequest {
                    url,
                    parent_dir: (!parent.is_empty()).then_some(parent),
                    directory_name: (!dir_name.is_empty()).then_some(dir_name),
                    branch: (!branch.is_empty()).then_some(branch),
                    depth: shallow.then_some(1),
                  };
                  cloning.set(true);
                  error_msg.set(None);
                  spawn(async move {
                    if let Some(client) = state.client.peek().clone() {
                      match client.clone_workspace(req).await {
                        Ok(cloned) => {
                          match client.create_workspace(cloned.path.clone()).await {
                            Ok(res) => {
                              clone_url.set(String::new());
                              clone_dir_name.set(String::new());
                              clone_branch.set(String::new());
                              open.set(false);
                              let msg = if locale == Locale::EnUs {
                                format!(
                                  "Cloned repository and registered workspace \"{}\" ({})",
                                  res.workspace.title, cloned.path
                                )
                              } else {
                                format!("已克隆仓库并注册工作区「{}」（{}）", res.workspace.title, cloned.path)
                              };
                              state.notify(BannerKind::Success, msg);
                            }
                            Err(err) => {
                              let msg = if locale == Locale::EnUs {
                                format!(
                                  "Repository cloned to {}, but failed to register workspace: {err}",
                                  cloned.path
                                )
                              } else {
                                format!("仓库已克隆到 {}，但注册工作区失败：{err}", cloned.path)
                              };
                              error_msg.set(Some(msg));
                            }
                          }
                        }
                        Err(err) => {
                          error_msg.set(Some(format!(
                            "{}{err}",
                            locale.pick("克隆 Git 仓库失败：", "Failed to clone Git repository: ")
                          )));
                        }
                      }
                    }
                    cloning.set(false);
                  });
                },
                if locale == Locale::EnUs { "Clone & Register Workspace" } else { "克隆并注册为工作区" }
              }
            }
          }
        }

        if let Some(err) = error_msg.read().clone() {
          Alert { variant: AlertVariant::Destructive, style: AlertStyle::Soft, class: "p-2.5",
            AlertDescription { class: "text-xs break-all", "{err}" }
          }
        }
      }
    }
  }
}

/// Optional deterministic seed for SSR tests of [`ExecHostPickerDialog`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExecHostPickerSeed {
  pub state: ExecHostOptionState,
  pub selected_handle: Option<String>,
  pub listing: Option<ExecHostOptionListing>,
}

fn format_exec_host_error(err: &dsh_client_rs::DshError, locale: Locale) -> String {
  if let dsh_client_rs::DshError::Rpc { code, details, .. } = err {
    let reason = details.get("reason").and_then(|v| v.as_str());
    match (code.as_str(), reason) {
      ("execHostOption/refused", Some("sessionLocked")) => {
        return locale
          .pick(
            "当前会话已启用 Git Worktree，无法再切换远程执行主机。",
            "This session already uses a Git worktree and cannot switch execution hosts.",
          )
          .to_string();
      }
      ("execHostOption/unavailable", Some("sshHostKeyUntrusted")) => {
        return locale
          .pick(
            "SSH 主机指纹尚未受信任，请先在服务端写入 known_hosts。",
            "SSH host key is untrusted; add it to known_hosts on the server first.",
          )
          .to_string();
      }
      ("execHostOption/unavailable", Some("nodeNotFound" | "nodeUnsupported")) => {
        return locale
          .pick(
            "目标 SSH 主机缺少兼容版本的 Node.js 运行时。",
            "Remote SSH host is missing a compatible Node.js runtime.",
          )
          .to_string();
      }
      ("execHostOption/not-a-directory", _) => {
        return locale
          .pick(
            "目标路径不存在或不是目录。",
            "Target path does not exist or is not a directory.",
          )
          .to_string();
      }
      _ => {}
    }
  }
  format!(
    "{}{err}",
    locale.pick("远程执行主机操作失败：", "Execution host request failed: ")
  )
}

/// Interactive dialog for selecting a session's SSH remote execution host and working directory
/// (`execHostOption/{state,listDirectories,setSelection,clearSelection}`).
#[component]
pub fn ExecHostPickerDialog(
  mut open: Signal<bool>,
  session_id: String,
  state_data: Option<ExecHostOptionState>,
  on_updated: EventHandler<ExecHostOptionState>,
  #[props(default)] initial_seed: Option<ExecHostPickerSeed>,
) -> Element {
  let app_state = try_use_context::<AppState>();
  let locale = app_state.map(|s| (s.locale)()).unwrap_or(Locale::ZhCn);

  let effective_state = initial_seed
    .as_ref()
    .map(|s| s.state.clone())
    .or(state_data)
    .unwrap_or_default();

  let init_handle = initial_seed
    .as_ref()
    .and_then(|s| s.selected_handle.clone())
    .or_else(|| effective_state.selection.as_ref().map(|s| s.host.clone()));
  let init_cwd = initial_seed
    .as_ref()
    .and_then(|s| s.listing.as_ref().map(|l| l.path.clone()))
    .or_else(|| effective_state.selection.as_ref().map(|s| s.cwd.clone()))
    .unwrap_or_default();
  let init_listing = initial_seed.as_ref().and_then(|s| s.listing.clone());

  let mut selected_handle = use_signal(move || init_handle);
  let mut cwd_input = use_signal(move || init_cwd);
  let mut listing = use_signal(move || init_listing);
  let mut show_hidden = use_signal(|| false);
  let loading_dirs = use_signal(|| false);
  let mut saving = use_signal(|| false);
  let mut error_msg = use_signal(|| None::<String>);

  let browse_remote = move |handle: String, target_path: Option<String>| {
    let Some(st) = app_state else {
      return;
    };
    let Some(client) = st.client.peek().clone() else {
      return;
    };
    let loc = *st.locale.peek();
    let mut loading_sig = loading_dirs;
    let mut err_sig = error_msg;
    let mut cwd_sig = cwd_input;
    let mut list_sig = listing;
    loading_sig.set(true);
    err_sig.set(None);
    spawn(async move {
      match client
        .exec_host_list_directories(handle, target_path.as_deref())
        .await
      {
        Ok(dir) => {
          cwd_sig.set(dir.path.clone());
          list_sig.set(Some(dir));
        }
        Err(err) => {
          err_sig.set(Some(format_exec_host_error(&err, loc)));
        }
      }
      loading_sig.set(false);
    });
  };

  let state_for_open = effective_state.clone();
  use_effect(move || {
    if open() && initial_seed.is_none() {
      error_msg.set(None);
      if let Some(sel) = &state_for_open.selection {
        selected_handle.set(Some(sel.host.clone()));
        cwd_input.set(sel.cwd.clone());
        browse_remote(sel.host.clone(), Some(sel.cwd.clone()));
      } else {
        selected_handle.set(None);
        cwd_input.set(String::new());
        listing.set(None);
      }
    }
  });

  let current_sel_host = effective_state.selection.as_ref().map(|s| s.host.clone());
  let current_sel_cwd = effective_state.selection.as_ref().map(|s| s.cwd.clone());
  let chosen_handle = selected_handle();
  let chosen_cwd = cwd_input();
  let current_listing = listing();

  let sid_save = session_id.clone();

  rsx! {
    Dialog {
      open: Some(open()),
      on_open_change: move |next| open.set(next),
      DialogOverlay {}
      DialogContent { class: "max-w-xl max-h-[85vh] flex flex-col gap-3 overflow-hidden",
        DialogClose { "✕" }
        DialogTitle {
          if locale == Locale::EnUs { "Remote SSH Execution Host" } else { "SSH 远程执行主机" }
        }
        DialogDescription {
          if locale == Locale::EnUs {
            "Run this session's shell and file tools over an SSH host discovered from the server's ~/.ssh/config, or stay on the local server."
          } else {
            "将本会话的 Shell 与文件工具路由到服务端 ~/.ssh/config 发现的 SSH 远程主机执行，或保留在本机服务端。"
          }
        }

        // Host roster selector
        div { class: "space-y-1.5",
          Label {
            if locale == Locale::EnUs { "Target Execution Host" } else { "目标执行主机" }
          }
          div { class: "flex flex-wrap gap-1.5",
            {
              let is_local = chosen_handle.is_none();
              rsx! {
                Button {
                  variant: if is_local { ButtonVariant::Primary } else { ButtonVariant::Outline },
                  size: ButtonSize::Xs,
                  class: "whitespace-nowrap",
                  onclick: move |_| {
                    selected_handle.set(None);
                    listing.set(None);
                    cwd_input.set(String::new());
                    error_msg.set(None);
                  },
                  if locale == Locale::EnUs { "Local Server (Default)" } else { "本机服务端（默认）" }
                }
              }
            }
            for host in &effective_state.hosts {
              {
                let h_handle = host.handle.clone();
                let h_click = host.handle.clone();
                let is_selected = chosen_handle.as_deref() == Some(h_handle.as_str());
                let is_active = current_sel_host.as_deref() == Some(h_handle.as_str());
                rsx! {
                  Button {
                    key: "exec-host-{h_handle}",
                    variant: if is_selected { ButtonVariant::Primary } else { ButtonVariant::Outline },
                    size: ButtonSize::Xs,
                    class: "whitespace-nowrap gap-1",
                    onclick: move |_| {
                      selected_handle.set(Some(h_click.clone()));
                      listing.set(None);
                      browse_remote(h_click.clone(), None);
                    },
                    span { "SSH · {host.display_name}" }
                    if is_active {
                      Badge {
                        variant: BadgeVariant::Success,
                        style: BadgeStyle::Soft,
                        size: BadgeSize::Xs,
                        if locale == Locale::EnUs { "Active" } else { "当前" }
                      }
                    }
                  }
                }
              }
            }
          }
          if effective_state.hosts.is_empty() {
            div { class: "rounded-md border border-dashed border-border bg-muted/30 px-3 py-2 text-xs text-muted-foreground",
              if locale == Locale::EnUs {
                "No concrete SSH Host aliases discovered. Add Host entries to $DSH_HOME/ssh/config on the server."
              } else {
                "未发现可用的 SSH Host 别名，请在服务端 $DSH_HOME/ssh/config 中配置具体 Host 条目。"
              }
            }
          }
        }

        // Remote directory browser when an SSH host is chosen
        if let Some(active_handle) = chosen_handle.clone() {
          {
            let h_go = active_handle.clone();
            let h_home = active_handle.clone();
            rsx! {
              div { class: "flex min-h-0 flex-1 flex-col gap-2 overflow-hidden rounded-lg border border-border bg-card/60 p-3",
                div { class: "flex items-center gap-1.5",
                  Input {
                    size: InputSize::Sm,
                    class: "flex-1 dsh-mono text-xs",
                    value: chosen_cwd.clone(),
                    placeholder: locale.pick("输入远端绝对路径，例如 /srv/project", "Enter remote absolute path, e.g. /srv/project"),
                    on_value_change: move |val: String| cwd_input.set(val),
                  }
                  Button {
                    variant: ButtonVariant::Outline,
                    size: ButtonSize::Xs,
                    class: "whitespace-nowrap shrink-0",
                    disabled: loading_dirs(),
                    onclick: move |_| {
                      let raw = cwd_input.read().trim().to_string();
                      let target = (!raw.is_empty()).then_some(raw);
                      browse_remote(h_go.clone(), target);
                    },
                    if locale == Locale::EnUs { "Browse" } else { "跳转" }
                  }
                  Button {
                    variant: ButtonVariant::Ghost,
                    size: ButtonSize::Xs,
                    class: "whitespace-nowrap shrink-0",
                    disabled: loading_dirs(),
                    onclick: move |_| browse_remote(h_home.clone(), None),
                    if locale == Locale::EnUs { "Home" } else { "主目录" }
                  }
                }

                div { class: "flex items-center justify-between gap-2 text-[11px] text-muted-foreground",
                  if let Some(dir) = &current_listing {
                    div { class: "flex flex-wrap items-center gap-1 min-w-0",
                      for crumb in &dir.crumbs {
                        {
                          let c_path = crumb.path.clone();
                          let h_crumb = active_handle.clone();
                          rsx! {
                            button {
                              key: "crumb-{crumb.path}",
                              r#type: "button",
                              class: "rounded px-1.5 py-0.5 dsh-mono hover:bg-accent hover:text-foreground",
                              onclick: move |_| browse_remote(h_crumb.clone(), Some(c_path.clone())),
                              "{crumb.name}"
                            }
                            span { class: "opacity-40", "/" }
                          }
                        }
                      }
                    }
                  } else {
                    span {
                      if locale == Locale::EnUs { "Select or enter a remote working directory" } else { "选择或输入远端工作目录" }
                    }
                  }
                  div { class: "flex items-center gap-1.5 shrink-0",
                    Switch {
                      size: SwitchSize::Sm,
                      checked: show_hidden(),
                      on_checked_change: move |v| show_hidden.set(v),
                    }
                    span { class: "whitespace-nowrap",
                      if locale == Locale::EnUs { "Hidden" } else { "隐藏目录" }
                    }
                  }
                }

                div { class: "min-h-[140px] max-h-56 overflow-y-auto rounded-md border border-border/70 bg-background/70 divide-y divide-border/50",
                  if loading_dirs() {
                    div { class: "flex items-center justify-center gap-2 py-8 text-xs text-muted-foreground",
                      Spinner { size: SpinnerSize::Sm }
                      span {
                        if locale == Locale::EnUs { "Listing remote directories..." } else { "正在读取远端目录…" }
                      }
                    }
                  } else if let Some(dir) = &current_listing {
                    {
                      let visible_dirs: Vec<_> = dir
                        .directories
                        .iter()
                        .filter(|d| show_hidden() || !d.hidden)
                        .collect();
                      rsx! {
                        if visible_dirs.is_empty() {
                          div { class: "py-6 text-center text-xs text-muted-foreground",
                            if locale == Locale::EnUs { "No subdirectories here" } else { "当前目录无子文件夹" }
                          }
                        } else {
                          for sub in visible_dirs {
                            {
                              let sub_path = sub.path.clone();
                              let h_sub = active_handle.clone();
                              rsx! {
                                button {
                                  key: "sub-{sub.path}",
                                  r#type: "button",
                                  class: "flex w-full items-center justify-between gap-2 px-3 py-1.5 text-left text-xs hover:bg-accent",
                                  onclick: move |_| browse_remote(h_sub.clone(), Some(sub_path.clone())),
                                  span { class: "truncate dsh-mono text-foreground", "📁 {sub.name}" }
                                  span { class: "text-[10px] text-muted-foreground shrink-0", "→" }
                                }
                              }
                            }
                          }
                        }
                        if dir.truncated {
                          div { class: "px-3 py-1.5 text-[11px] text-amber-600 dark:text-amber-400",
                            if locale == Locale::EnUs {
                              "Directory listing was truncated by host limits."
                            } else {
                              "目录项过多，已按主机上限截断展示。"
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
        } else if let Some(prev_cwd) = &current_sel_cwd {
          div { class: "rounded-md border border-border bg-muted/30 px-3 py-2 text-xs text-muted-foreground",
            if locale == Locale::EnUs {
              "Confirming will return tool calls from remote directory ({prev_cwd}) back to the local server."
            } else {
              "确认后将把后续工具调用从远端目录（{prev_cwd}）切回服务端本机执行。"
            }
          }
        }

        if let Some(err) = error_msg.read().clone() {
          Alert { variant: AlertVariant::Destructive, style: AlertStyle::Soft, class: "p-2.5",
            AlertDescription { class: "text-xs break-all", "{err}" }
          }
        }

        div { class: "flex items-center justify-end gap-2 pt-1",
          Button {
            variant: ButtonVariant::Outline,
            size: ButtonSize::Sm,
            disabled: saving(),
            onclick: move |_| open.set(false),
            if locale == Locale::EnUs { "Cancel" } else { "取消" }
          }
          Button {
            variant: ButtonVariant::Primary,
            size: ButtonSize::Sm,
            loading: saving(),
            disabled: chosen_handle.is_some() && chosen_cwd.trim().is_empty(),
            onclick: move |_| {
              let Some(st) = app_state else {
                return;
              };
              let Some(client) = st.client.peek().clone() else {
                return;
              };
              let loc = *st.locale.peek();
              let sid = sid_save.clone();
              let handle_opt = selected_handle.peek().clone();
              let cwd_val = cwd_input.peek().trim().to_string();
              let hosts_copy = effective_state.hosts.clone();
              saving.set(true);
              error_msg.set(None);
              spawn(async move {
                match handle_opt {
                  Some(handle) => match client.exec_host_set_selection(sid, handle, cwd_val).await {
                    Ok(committed) => {
                      let msg = if loc == Locale::EnUs {
                        format!("Switched execution host to {} ({})", committed.host, committed.cwd)
                      } else {
                        format!("已切换执行主机至 {}（{}）", committed.host, committed.cwd)
                      };
                      on_updated.call(ExecHostOptionState {
                        hosts: hosts_copy,
                        selection: Some(committed),
                      });
                      open.set(false);
                      st.notify(BannerKind::Success, msg);
                    }
                    Err(err) => {
                      error_msg.set(Some(format_exec_host_error(&err, loc)));
                    }
                  },
                  None => match client.exec_host_clear_selection(sid).await {
                    Ok(()) => {
                      on_updated.call(ExecHostOptionState {
                        hosts: hosts_copy,
                        selection: None,
                      });
                      open.set(false);
                      st.notify(
                        BannerKind::Success,
                        loc.pick(
                          "已切回服务端本机执行主机",
                          "Switched execution host back to local server",
                        ),
                      );
                    }
                    Err(err) => {
                      error_msg.set(Some(format_exec_host_error(&err, loc)));
                    }
                  },
                }
                saving.set(false);
              });
            },
            if chosen_handle.is_some() {
              if locale == Locale::EnUs { "Use SSH Host" } else { "绑定此 SSH 主机" }
            } else if locale == Locale::EnUs {
              "Use Local Server"
            } else {
              "切回本机服务端"
            }
          }
        }
      }
    }
  }
}

/// Optional seed state passed into [`SessionHandoffDialog`] for deterministic SSR rendering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandoffDialogSeed {
  pub handoff: SessionHandoffRecord,
  pub pairing_url: String,
  pub expires_at: String,
}

/// Modal dialog for Desktop -> Mobile Session Handoff (`/handoff`) with zero-scan server broadcast
/// and a pure-Rust SVG QR code encoding a 60s single-use pairing code (never permanent tokens).
#[component]
pub fn SessionHandoffDialog(
  mut open: Signal<bool>,
  session_id: String,
  session_title: String,
  #[props(default)] node_id: Option<String>,
  #[props(default)] node_name: Option<String>,
  #[props(default)] seed: Option<HandoffDialogSeed>,
) -> Element {
  let state = try_use_context::<AppState>();
  let locale = state.map(|s| (s.locale)()).unwrap_or(Locale::ZhCn);
  let is_en = locale == Locale::EnUs;

  let initial_handoff = seed.as_ref().map(|s| s.handoff.clone());
  let initial_url = seed.as_ref().map(|s| s.pairing_url.clone());
  let initial_exp = seed.as_ref().map(|s| s.expires_at.clone());

  let mut busy = use_signal(|| false);
  let mut error_msg = use_signal(|| None::<String>);
  let mut active_handoff = use_signal(move || initial_handoff);
  let mut pairing_url = use_signal(move || initial_url);
  let mut pair_expires = use_signal(move || initial_exp);
  let mut pair_note = use_signal(|| None::<String>);
  let mut last_published_sid = use_signal(|| None::<String>);

  let has_seed = seed.is_some();
  let sid_trigger = session_id.clone();
  let title_trigger = session_title.clone();
  let node_id_trigger = node_id.clone();
  let node_name_trigger = node_name.clone();

  let trigger_publish = move |force_new_handoff: bool| {
    let Some(st) = state else {
      return;
    };
    let Some(active_client) = st.client.peek().clone() else {
      return;
    };
    let active_host = st.hosts.peek().active_host().cloned();
    let cloud_relay_host = st
      .hosts
      .peek()
      .hosts
      .iter()
      .find(|h| !is_loopback_url(&h.base_url) && h.has_token())
      .cloned();
    let local_projects = st.local_projects.peek().clone();
    let sid = sid_trigger.clone();
    let title = title_trigger.clone();
    let explicit_nid = node_id_trigger.clone();
    let explicit_nname = node_name_trigger.clone();
    let existing_hid = active_handoff.peek().as_ref().map(|h| h.id.clone());

    busy.set(true);
    error_msg.set(None);
    pair_note.set(None);
    spawn(async move {
      let loc = *st.locale.peek();

      // If Desktop is currently driving its loopback Local Agent and Desktop Bridge (`/rc`) is
      // online, publish the handoff & pairing code against the cloud relay carrying `node_id`
      // so the phone signed in to the cloud relay can jump straight into this Mac local session.
      let mut target_client = active_client.clone();
      let mut owns_temp_client = false;
      let mut server_base = active_host
        .as_ref()
        .map(|h| h.base_url.clone())
        .unwrap_or_default();
      let mut effective_nid = explicit_nid.clone();
      let mut effective_nname = explicit_nname.clone();

      if active_host
        .as_ref()
        .is_some_and(|h| is_loopback_url(&h.base_url))
      {
        let br = probe_desktop_bridge(&local_projects);
        if br.connected
          && let Some(br_nid) = br.node_id.clone()
          && let Some(relay) = cloud_relay_host.as_ref()
          && let Ok(relay_cli) = relay.build_client()
        {
          target_client = relay_cli;
          owns_temp_client = true;
          server_base = relay.base_url.clone();
          effective_nid = Some(br_nid);
          effective_nname = br.node_name.clone();
        } else {
          pair_note.set(Some(
            loc
              .pick(
                "当前位于本机 Agent (127.0.0.1) 且尚未开启远程控制。运行 /rc on 开启桥接后，手机即可接管本机 Mac 会话。",
                "Currently on Local Agent (127.0.0.1) with Remote Control off. Run /rc on to bridge this Mac so your phone can take over local sessions.",
              )
              .to_string(),
          ));
        }
      }

      let handoff_res = if !force_new_handoff && let Some(prev) = active_handoff.peek().clone() {
        Ok(prev)
      } else {
        let req = HandoffPublishRequest {
          session_id: sid.clone(),
          title: Some(title.clone()),
          node_id: effective_nid,
          node_name: effective_nname,
          source_device: Some("DSH Desktop".to_string()),
          workspace_path: None,
          ttl_seconds: Some(900),
          notify: Some(true),
        };
        target_client.publish_handoff(&req).await
      };

      match handoff_res {
        Ok(handoff) => {
          let hid = handoff.id.clone();
          mark_published_handoff(st, hid.clone());
          active_handoff.set(Some(handoff));
          last_published_sid.set(Some(sid));
          let pair_req = PairCodeRequest {
            label: Some("DSH Mobile".to_string()),
            handoff_id: Some(hid.clone()),
            ttl_seconds: Some(60),
          };
          match target_client.create_pair_code(&pair_req).await {
            Ok(code_resp) => {
              if let Some(link) =
                build_pairing_deep_link(&server_base, &code_resp.code, Some(&hid))
              {
                pairing_url.set(Some(link));
                pair_expires.set(Some(code_resp.expires_at));
              } else {
                pair_note.set(Some(
                  loc
                    .pick(
                      "当前服务器地址无法生成移动端扫码链接，已登录同一服务器的手机仍可通过顶部横幅一键接管。",
                      "Current server URL cannot form a mobile pairing link, but phones signed in to this server will still see the one-tap banner.",
                    )
                    .to_string(),
                ));
              }
            }
            Err(err) => {
              pair_note.set(Some(format!(
                "{}{err}",
                loc.pick(
                  "已发布同服接力横幅；生成一次性扫码配对码失败：",
                  "Handoff banner published; failed to mint one-time pairing code: ",
                )
              )));
            }
          }
        }
        Err(err) => {
          let _ = existing_hid;
          error_msg.set(Some(format!(
            "{}{err}",
            loc.pick(
              "发布会话接力失败（请确认服务端已升级包含 session-handoff 插件）：",
              "Failed to publish session handoff (ensure server includes session-handoff plugin): ",
            )
          )));
        }
      }
      if owns_temp_client {
        target_client.close();
      }
      busy.set(false);
    });
  };

  let mut trigger_on_open = trigger_publish.clone();
  let sid_watch = session_id.clone();
  use_effect(use_reactive((&open(), &sid_watch), move |(is_open, sid)| {
    if is_open && !has_seed && !cfg!(test) && last_published_sid.peek().as_deref() != Some(sid.as_str()) {
      trigger_on_open(true);
    }
  }));

  let qr_geom = pairing_url
    .read()
    .as_deref()
    .and_then(qr_svg_geometry);
  let url_display = pairing_url.read().clone();
  let exp_display = pair_expires.read().clone();
  let handoff_now = active_handoff.read().clone();

  let mut trigger_refresh_code = trigger_publish.clone();
  let mut trigger_republish = trigger_publish;

  rsx! {
    Dialog {
      open: Some(open()),
      on_open_change: move |v| open.set(v),
      DialogOverlay {}
      DialogContent { class: "max-w-md space-y-4",
        DialogClose { "✕" }
        DialogTitle {
          {locale.pick("转到手机继续（会话接力）", "Continue on Mobile (Session Handoff)")}
        }
        DialogDescription {
          {locale.pick(
            "已登录同一服务器的手机将零扫码弹出「一键接管」横幅；未登录设备可扫描下方 60 秒一次性安全二维码配对并直达当前会话。",
            "Phones signed in to this server will pop a zero-scan \"Take Over\" banner; unpaired devices can scan the 60s single-use QR code below to pair and open this session.",
          )}
        }

        div { class: "rounded-md border border-border bg-muted/30 px-3 py-2 text-xs space-y-0.5",
          div { class: "font-medium text-foreground truncate", "{session_title}" }
          div { class: "dsh-mono text-[11px] text-muted-foreground truncate", "{session_id}" }
        }

        if let Some(err) = error_msg.read().clone() {
          Alert { variant: AlertVariant::Destructive, style: AlertStyle::Soft, class: "p-3",
            AlertDescription { class: "text-xs break-all", "{err}" }
          }
        }

        if busy() && handoff_now.is_none() {
          div { class: "flex items-center justify-center gap-2 py-8 text-xs text-muted-foreground",
            Spinner { size: SpinnerSize::Sm }
            span { {locale.pick("正在发布会话接力与一次性配对码…", "Publishing handoff and one-time pairing code…")} }
          }
        } else {
          if handoff_now.is_some() {
            Alert { variant: AlertVariant::Success, style: AlertStyle::Soft, class: "p-2.5",
              AlertDescription { class: "text-xs",
                {locale.pick(
                  "已发布接力信号（15 分钟有效）：在手机端打开 DSH 即可一键接管当前会话。",
                  "Handoff broadcast is active (15 min TTL): open DSH on your phone to take over in one tap.",
                )}
              }
            }
          }

          if let Some(note) = pair_note.read().clone() {
            Alert { variant: AlertVariant::Info, style: AlertStyle::Soft, class: "p-2.5",
              AlertDescription { class: "text-xs break-all", "{note}" }
            }
          }

          if let Some((vb_size, svg_path)) = qr_geom {
            div { class: "flex flex-col items-center gap-3 rounded-lg border border-border bg-card p-4",
              div { class: "rounded-md bg-white p-2.5 shadow-xs",
                svg {
                  xmlns: "http://www.w3.org/2000/svg",
                  view_box: "0 0 {vb_size} {vb_size}",
                  width: "192",
                  height: "192",
                  shape_rendering: "crispEdges",
                  "aria-label": locale.pick("一次性安全配对二维码", "One-time mobile pairing QR code"),
                  rect { width: "{vb_size}", height: "{vb_size}", fill: "#ffffff" }
                  path { d: "{svg_path}", fill: "#09090b" }
                }
              }
              div { class: "flex flex-wrap items-center justify-center gap-1.5 text-[11px] text-muted-foreground",
                Badge { variant: BadgeVariant::Secondary, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                  {locale.pick("不含永久密钥 · 单次消费", "Zero Permanent Token · Single-Use")}
                }
                if let Some(exp) = exp_display {
                  span { class: "dsh-mono",
                    if is_en { "Expires {exp}" } else { "过期 {exp}" }
                  }
                }
              }
              if let Some(link) = url_display {
                {
                  let link_copy = link.clone();
                  rsx! {
                    div { class: "w-full space-y-2",
                      div { class: "rounded border border-border bg-muted/40 px-2.5 py-1.5 dsh-mono text-[10px] text-muted-foreground break-all select-all",
                        "{link}"
                      }
                      div { class: "flex flex-wrap items-center justify-end gap-2",
                        Button {
                          variant: ButtonVariant::Outline,
                          size: ButtonSize::Xs,
                          loading: busy(),
                          onclick: move |_| trigger_refresh_code(false),
                          {locale.pick("刷新配对码", "Refresh Code")}
                        }
                        Button {
                          variant: ButtonVariant::Primary,
                          size: ButtonSize::Xs,
                          onclick: move |_| {
                            let l = link_copy.clone();
                            spawn(async move {
                              let loc = state.map(|s| *s.locale.peek()).unwrap_or(Locale::ZhCn);
                              match clipboard::copy_text(l).await {
                                Ok(()) => {
                                  if let Some(st) = state {
                                    st.notify(
                                      BannerKind::Success,
                                      loc.pick("已复制一次性配对链接", "Copied one-time pairing link"),
                                    );
                                  }
                                }
                                Err(err) => {
                                  if let Some(st) = state {
                                    st.notify(
                                      BannerKind::Error,
                                      format!("{}{err}", loc.pick("复制失败：", "Copy failed: ")),
                                    );
                                  }
                                }
                              }
                            });
                          },
                          {locale.pick("复制配对链接", "Copy Pairing Link")}
                        }
                      }
                    }
                  }
                }
              }
            }
          } else {
            div { class: "flex justify-end gap-2",
              Button {
                variant: ButtonVariant::Primary,
                size: ButtonSize::Sm,
                loading: busy(),
                onclick: move |_| trigger_republish(true),
                {locale.pick("重新生成配对码", "Generate Pairing Code")}
              }
            }
          }
        }
      }
    }
  }
}
