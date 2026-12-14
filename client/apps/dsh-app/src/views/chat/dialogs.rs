//! Remote workspace picker dialog (directory browsing, mkdir, and controlled Git clone).

use dioxus::prelude::*;
use dioxus_shadcn::{
  Alert, AlertDescription, AlertStyle, AlertVariant, Button, ButtonSize, ButtonVariant, Dialog,
  DialogClose, DialogContent, DialogDescription, DialogOverlay, DialogTitle, Input, InputSize,
  Label, Switch, SwitchSize, Tabs, TabsContent, TabsList, TabsTrigger, TabsVariant,
};
use dsh_client_rs::{DirectoryListing, WorkspaceCloneRequest};

use crate::i18n::{CopyKey, Locale};
use crate::state::{AppState, BannerKind};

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
