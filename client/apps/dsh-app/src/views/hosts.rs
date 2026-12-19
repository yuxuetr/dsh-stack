//! Multi-Host configuration manager, credential editor, live probing, and active server diagnostics.

use std::collections::HashMap;

use dioxus::prelude::*;
use dioxus_shadcn::{
  Alert, AlertDescription, AlertStyle, AlertTitle, AlertVariant, Badge, BadgeSize, BadgeStyle,
  BadgeVariant, Button, ButtonSize, ButtonVariant, Card, CardContent, CardDescription, CardHeader,
  CardTitle, Dialog, DialogClose, DialogContent, DialogDescription, DialogOverlay, DialogTitle,
  Empty, EmptyActions, EmptyDescription, EmptyHeader, EmptyTitle, InputSize, Label,
  Separator, Status, StatusSize, StatusVariant, Switch, SwitchSize,
};
use dsh_client_rs::{BridgeNodeInfo, ConnectionState, OpsDiskStats, OpsStatusResponse};

use crate::desktop;
use crate::hosts::{
  HostProbeResult, HostProfile, config_path_display, delete_keychain_token, is_loopback_url,
  probe_host,
};
use crate::i18n::{CopyKey, Locale};
use crate::ime_input::Input;
use crate::local_agent::{
  DEFAULT_BRIDGE_TTL_SECONDS, DesktopBridgeStatus, LocalAgentStatus, StartDesktopBridgeRequest,
  probe_desktop_bridge, probe_local_agent, read_local_agent_token, start_desktop_bridge,
  start_local_agent, stop_desktop_bridge, stop_local_agent, upsert_local_agent_host_profile,
};
use crate::state::{
  AppState, BannerKind, NavSection, apply_pairing_deep_link, connect_bridge_node, connect_host,
  connection_state_label_for, disconnect_bridge_node, disconnect_host, logout_web_host,
  refresh_snapshot,
};

#[derive(Clone, Debug, Default)]
struct HostFormState {
  editing_id: Option<String>,
  name: String,
  base_url: String,
  bearer_token: String,
  notes: String,
  ssh_target: String,
  docker_container: String,
  bypass_proxy: bool,
  auto_connect: bool,
  show_token: bool,
  error: Option<String>,
}

impl HostFormState {
  fn new_empty() -> Self {
    Self {
      editing_id: None,
      name: String::new(),
      base_url: "https://".to_string(),
      bearer_token: String::new(),
      notes: String::new(),
      ssh_target: String::new(),
      docker_container: String::new(),
      bypass_proxy: false,
      auto_connect: true,
      show_token: false,
      error: None,
    }
  }

  fn from_profile(profile: &HostProfile) -> Self {
    Self {
      editing_id: Some(profile.id.clone()),
      name: profile.name.clone(),
      base_url: profile.base_url.clone(),
      bearer_token: profile.bearer_token.clone(),
      notes: profile.notes.clone(),
      ssh_target: profile.ssh_target.clone(),
      docker_container: profile.docker_container.clone(),
      bypass_proxy: profile.bypass_proxy,
      auto_connect: profile.auto_connect,
      show_token: false,
      error: None,
    }
  }
}

#[derive(Clone, Debug)]
enum ProbeUiState {
  Running,
  Ok(HostProbeResult),
  Err(String),
}

fn status_variant_for(conn: &ConnectionState) -> StatusVariant {
  match conn {
    ConnectionState::Connected { .. } => StatusVariant::Success,
    ConnectionState::Connecting | ConnectionState::Reconnecting { .. } => StatusVariant::Warning,
    ConnectionState::Failed { .. } => StatusVariant::Destructive,
    ConnectionState::Disconnected | ConnectionState::Closed => StatusVariant::Neutral,
  }
}

fn badge_variant_for(conn: &ConnectionState) -> BadgeVariant {
  match conn {
    ConnectionState::Connected { .. } => BadgeVariant::Success,
    ConnectionState::Connecting | ConnectionState::Reconnecting { .. } => BadgeVariant::Warning,
    ConnectionState::Failed { .. } => BadgeVariant::Destructive,
    ConnectionState::Disconnected | ConnectionState::Closed => BadgeVariant::Secondary,
  }
}

fn localize_host_error(err: &str, locale: Locale) -> String {
  if locale == Locale::ZhCn {
    return err.to_string();
  }
  if err == "服务器名称不能为空" {
    return "Server name cannot be empty".to_string();
  }
  if let Some(rest) = err.strip_prefix("服务地址无效：") {
    return format!("Invalid server URL: {rest}");
  }
  if let Some(rest) = err.strip_prefix("初始化客户端失败：") {
    return format!("Failed to initialize client: {rest}");
  }
  if let Some(rest) = err.strip_prefix("无法访问 /healthz：") {
    return format!("Unable to reach /healthz: {rest}");
  }
  err.to_string()
}

fn format_probe_result(result: &HostProbeResult, locale: Locale) -> String {
  if locale == Locale::ZhCn {
    return result.to_string();
  }
  let ready = if result.health.ready {
    "ready"
  } else {
    "starting"
  };
  if result.auth_ok {
    format!(
      "Healthy ({ready}) · Auth OK · {} models / {} presets",
      result.model_count, result.preset_count
    )
  } else {
    let reason = result
      .auth_error
      .as_deref()
      .unwrap_or("authentication failed");
    format!("Healthy ({ready}) · Auth failed: {reason}")
  }
}

/// Multi-Host management and live server diagnostics workspace.
#[component]
pub fn HostsView() -> Element {
  let state = use_context::<AppState>();
  let mut dialog_open = use_signal(|| false);
  let mut form = use_signal(HostFormState::new_empty);
  let mut probes = use_signal(HashMap::<String, ProbeUiState>::new);
  let mut web_token_input = use_signal(String::new);
  let mut pair_link_input = use_signal(String::new);
  let mut pair_busy = use_signal(|| false);
  let mut pair_err = use_signal(|| None::<String>);
  let local_agent_status = use_signal(|| None::<LocalAgentStatus>);
  let local_agent_busy = use_signal(|| false);
  let local_agent_err = use_signal(|| None::<String>);
  let bridge_status = use_signal(|| None::<DesktopBridgeStatus>);
  let bridge_busy = use_signal(|| false);
  let bridge_err = use_signal(|| None::<String>);
  let mut bridge_caffeinate = use_signal(|| true);

  let refresh_local_agent = move || {
    if !state.peek_capabilities().local_agent_host || cfg!(test) {
      return;
    }
    let mut st_sig = local_agent_status;
    let mut br_sig = bridge_status;
    let projects = state.local_projects.peek().clone();
    spawn(async move {
      let (probed, br_probed) = {
        #[cfg(not(target_arch = "wasm32"))]
        {
          let (tx, rx) = tokio::sync::oneshot::channel();
          let _ = std::thread::Builder::new()
            .name("dsh-local-agent-probe".to_string())
            .spawn(move || {
              let la = probe_local_agent(&projects);
              let br = probe_desktop_bridge(&projects);
              let _ = tx.send((la, br));
            });
          rx.await.unwrap_or_default()
        }
        #[cfg(target_arch = "wasm32")]
        {
          (probe_local_agent(&projects), probe_desktop_bridge(&projects))
        }
      };
      st_sig.set(Some(probed));
      br_sig.set(Some(br_probed));
    });
  };

  use_effect(move || {
    if state.peek_capabilities().local_agent_host
      && !cfg!(test)
      && local_agent_status.peek().is_none()
    {
      refresh_local_agent();
    }
  });

  let caps = state.capabilities();
  let store = state.hosts.read().clone();
  let active_host = store.active_host().cloned();
  let conn_state = state.connection_state.read().clone();
  let snap = state.snapshot.read().clone();
  let is_connecting = (state.connecting)();
  let last_err = state.last_error.read().clone();
  let locale = (state.locale)();
  let is_en = locale == Locale::EnUs;
  let config_path = if cfg!(target_arch = "wasm32") && is_en {
    "Same-origin browser HttpOnly session (no plaintext token on disk)".to_string()
  } else {
    config_path_display()
  };

  let open_create = move |_| {
    form.set(HostFormState::new_empty());
    dialog_open.set(true);
  };

  let mut save_form = move |connect_after: bool| {
    let current = form.read().clone();
    let mut profile = match current.editing_id {
      Some(id) => HostProfile {
        id,
        name: current.name.trim().to_string(),
        base_url: current.base_url.trim().to_string(),
        bearer_token: current.bearer_token.trim().to_string(),
        bypass_proxy: current.bypass_proxy,
        auto_connect: current.auto_connect,
        notes: current.notes.trim().to_string(),
        ssh_target: current.ssh_target.trim().to_string(),
        docker_container: current.docker_container.trim().to_string(),
      },
      None => {
        let mut created = HostProfile::new(
          current.name.trim(),
          current.base_url.trim(),
          current.bearer_token.trim(),
        );
        created.bypass_proxy = current.bypass_proxy;
        created.auto_connect = current.auto_connect;
        created.notes = current.notes.trim().to_string();
        created.ssh_target = current.ssh_target.trim().to_string();
        created.docker_container = current.docker_container.trim().to_string();
        created
      }
    };

    let current_locale = *state.locale.peek();
    if let Err(err) = profile.to_connection_config() {
      form.write().error = Some(localize_host_error(&err, current_locale));
      return;
    }

    let host_id = profile.id.clone();
    let host_name = profile.name.clone();
    {
      let mut hosts_signal = state.hosts;
      hosts_signal.write().upsert(profile.clone());
    }
    profile.bearer_token.clear();

    if state.persist_hosts() {
      dialog_open.set(false);
      let saved_msg = if current_locale == Locale::EnUs {
        format!("Saved server \"{host_name}\"")
      } else {
        format!("已保存服务器「{host_name}」")
      };
      state.notify(BannerKind::Success, saved_msg);
      if connect_after {
        spawn(async move {
          connect_host(state, host_id).await;
        });
      }
    }
  };

  rsx! {
    div { class: "mx-auto flex w-full max-w-5xl flex-col gap-6 p-4 sm:p-6",
      // Top section header
      div { class: "flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between",
        div { class: "space-y-1",
          h1 { class: "text-xl font-semibold tracking-tight text-foreground",
            "{locale.t(CopyKey::HostsHeading)}"
          }
          p { class: "text-sm text-muted-foreground",
            "{locale.t(CopyKey::HostsSubtitle)}"
          }
        }
        div { class: "flex flex-wrap items-center gap-2",
          if let Some(active) = &active_host {
            {
              let active_id = active.id.clone();
              let seq = *state.connection_seq.read();
              rsx! {
                Button {
                  variant: ButtonVariant::Outline,
                  size: ButtonSize::Sm,
                  disabled: is_connecting,
                  onclick: move |_| {
                    let id = active_id.clone();
                    spawn(async move {
                      if matches!(*state.connection_state.peek(), ConnectionState::Connected { .. }) {
                        refresh_snapshot(state, seq).await;
                      } else {
                        connect_host(state, id).await;
                      }
                    });
                  },
                  "{locale.t(CopyKey::HostsRefresh)}"
                }
              }
            }
          }
          Button {
            variant: ButtonVariant::Primary,
            size: ButtonSize::Sm,
            onclick: open_create,
            "{locale.t(CopyKey::HostsAddServer)}"
          }
        }
      }

      // Zero-typing Pairing Link quick-import card (`dsh://pair?server=...&code=...`)
      Card { class: "border-border shadow-none",
        CardHeader { class: "p-4 pb-2",
          div { class: "flex flex-wrap items-center justify-between gap-2",
            CardTitle { class: "text-sm",
              {locale.pick("配对链接快速接入（零手输配置）", "Quick Pair via Link (Zero-Typing)")}
            }
            Badge { variant: BadgeVariant::Secondary, style: BadgeStyle::Soft, size: BadgeSize::Xs,
              {locale.pick("60 秒一次性配对码", "60s Single-Use Code")}
            }
          }
          CardDescription { class: "text-xs",
            {locale.pick(
              "在桌面端输入 /handoff 或点击「转到手机」生成安全配对链接（不含永久 Token），粘贴后一键签发本设备独立凭证并直达会话。",
              "Generate a safe pairing link via /handoff or \"To Mobile\" on Desktop (zero permanent tokens), then paste below to pair and jump straight into the session.",
            )}
          }
        }
        CardContent { class: "p-4 pt-2 space-y-2",
          div { class: "flex flex-col gap-2 sm:flex-row sm:items-center",
            Input {
              size: InputSize::Sm,
              r#type: "url",
              inputmode: "url",
              autocapitalize: "none",
              autocorrect: "off",
              "spellcheck": "false",
              class: "dsh-mono flex-1",
              placeholder: "dsh://pair?server=https://...&code=...",
              value: pair_link_input(),
              on_value_change: move |v: String| {
                pair_err.set(None);
                pair_link_input.set(v);
              },
            }
            Button {
              variant: ButtonVariant::Primary,
              size: ButtonSize::Sm,
              class: "whitespace-nowrap shrink-0",
              loading: pair_busy(),
              disabled: pair_busy() || pair_link_input.read().trim().is_empty(),
              onclick: move |_| {
                let raw = pair_link_input.peek().clone();
                if raw.trim().is_empty() {
                  return;
                }
                pair_busy.set(true);
                pair_err.set(None);
                spawn(async move {
                  match apply_pairing_deep_link(state, &raw).await {
                    Ok(msg) => {
                      pair_link_input.set(String::new());
                      state.notify(BannerKind::Success, msg);
                    }
                    Err(err) => {
                      pair_err.set(Some(err));
                    }
                  }
                  pair_busy.set(false);
                });
              },
              {locale.pick("配对并连接", "Pair & Connect")}
            }
          }
          if let Some(err) = pair_err.read().clone() {
            Alert { variant: AlertVariant::Destructive, style: AlertStyle::Soft, class: "p-2.5",
              AlertDescription { class: "text-xs break-all", "{err}" }
            }
          }
        }
      }

      // Quick inline Token onboarding card:
      // - Web (WASM): exchanges DSH_API_TOKEN for an HttpOnly SameSite=Strict session cookie.
      // - Native (Desktop / Mobile): shown whenever the active host is missing a Token or auth failed,
      //   persisting 0600 to `hosts.json` and connecting immediately.
      if !matches!(conn_state, ConnectionState::Connected { .. }) {
        if let Some(active) = active_host.clone()
          && (cfg!(target_arch = "wasm32")
            || !active.has_token()
            || matches!(conn_state, ConnectionState::Failed { .. }))
        {
          {
            let target_id = active.id.clone();
            let is_web = cfg!(target_arch = "wasm32");
            let card_title = if is_web {
              locale.pick(
                "浏览器安全登录（同源 HttpOnly Cookie）",
                "Browser Secure Sign-In (Same-Origin HttpOnly Cookie)",
              )
            } else if !active.has_token() {
              locale.pick(
                "首次连接：填入 DSH_API_TOKEN",
                "First Connection: Enter DSH_API_TOKEN",
              )
            } else {
              locale.pick(
                "更新访问凭证（DSH_API_TOKEN）",
                "Update Access Token (DSH_API_TOKEN)",
              )
            };
            let card_desc = if is_web {
              locale.pick(
                "输入 DSH_API_TOKEN 换取同源 HttpOnly + SameSite=Strict Cookie；Token 不写入 URL 或 localStorage，刷新页面自动保持登录。",
                "Enter DSH_API_TOKEN to exchange for a same-origin HttpOnly + SameSite=Strict cookie. The token is never stored in URLs or localStorage and persists across reloads.",
              )
            } else {
              locale.pick(
                "粘贴服务端 /data/dsh-server/.env 中的 DSH_API_TOKEN；将以 0600 仅当前用户可读权限保存在本地，之后打开自动连接。",
                "Paste DSH_API_TOKEN from your server's /data/dsh-server/.env. Saved locally with 0600 owner-only permissions for automatic reconnection.",
              )
            };
            let submit_label = if is_web {
              locale.pick("登录并连接", "Sign In & Connect")
            } else {
              locale.pick("保存并连接", "Save & Connect")
            };
            rsx! {
              Card { class: "border-primary/40 shadow-none",
                CardHeader { class: "p-4 pb-2 sm:p-5 sm:pb-2",
                  CardTitle { class: "text-base", "{card_title}" }
                  CardDescription { class: "text-xs", "{card_desc}" }
                }
                CardContent { class: "p-4 pt-2 sm:p-5 sm:pt-2 space-y-2",
                  div { class: "flex flex-col gap-2 sm:flex-row sm:items-center",
                    Input {
                      size: InputSize::Sm,
                      class: "dsh-mono flex-1",
                      r#type: "password",
                      autocomplete: "off",
                      autocapitalize: "none",
                      autocorrect: "off",
                      "spellcheck": "false",
                      placeholder: locale.pick(
                        "粘贴服务端 /data/dsh-server/.env 中的 DSH_API_TOKEN",
                        "Paste DSH_API_TOKEN from /data/dsh-server/.env",
                      ),
                      value: web_token_input(),
                      on_value_change: move |v: String| web_token_input.set(v),
                    }
                    Button {
                      variant: ButtonVariant::Primary,
                      size: ButtonSize::Sm,
                      loading: is_connecting,
                      disabled: web_token_input.read().trim().is_empty(),
                      onclick: move |_| {
                        let tok = web_token_input.read().trim().to_string();
                        if tok.is_empty() {
                          return;
                        }
                        let id = target_id.clone();
                        {
                          let mut hosts_sig = state.hosts;
                          if let Some(h) = hosts_sig.write().hosts.iter_mut().find(|h| h.id == id) {
                            h.bearer_token = tok;
                          }
                        }
                        if !is_web {
                          let _ = state.persist_hosts();
                        }
                        web_token_input.set(String::new());
                        spawn(async move {
                          connect_host(state, id).await;
                        });
                      },
                      "{submit_label}"
                    }
                  }
                  if !is_web {
                    {
                      let hint_cmd = r#"ssh <your-server> "awk -F= '/^DSH_API_TOKEN=/{print substr($0, index($0, \"=\")+1)}' /data/dsh-server/.env" | pbcopy"#;
                      rsx! {
                        div { class: "text-[11px] text-muted-foreground break-all",
                          if is_en { "Quick copy command (no terminal echo): " } else { "快捷复制命令（不回显到终端）：" }
                          code { class: "dsh-mono text-foreground", "{hint_cmd}" }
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

      // Online Bridged Desktop Nodes discovered via the active cloud relay (`GET /api/bridge/nodes`)
      {
        let active_bridge = state.active_bridge_node.read().clone();
        if !snap.bridge_nodes.is_empty() || active_bridge.is_some() {
          rsx! {
            OnlineBridgeNodesCard {
              nodes: snap.bridge_nodes.clone(),
              active_bridge,
              on_connect_node: move |(nid, nname): (String, String)| {
                spawn(async move {
                  let _ = connect_bridge_node(state, nid, nname).await;
                });
              },
              on_return_cloud: move |_| {
                spawn(async move {
                  disconnect_bridge_node(state).await;
                });
              },
            }
          }
        } else {
          rsx! {}
        }
      }

      // Optional Desktop Loopback Local Agent Node (127.0.0.1)
      if caps.local_agent_host {
        {
          let agent_st = local_agent_status.read().clone().unwrap_or_default();
          let agent_running = agent_st.running;
          let agent_ready = agent_st.ready;
          let agent_url = agent_st.url.clone();
          let agent_log = agent_st.log_file.clone();
          let agent_err = local_agent_err.read().clone();
          rsx! {
            Card { class: "border-border shadow-none",
              CardHeader { class: "p-4 pb-2 sm:p-5 sm:pb-2",
                div { class: "flex flex-wrap items-center justify-between gap-2",
                  div { class: "flex flex-wrap items-center gap-2",
                    CardTitle { class: "text-base",
                      {locale.pick("本机 Agent 节点（仅 127.0.0.1）", "Local Agent Node (127.0.0.1 only)")}
                    }
                    Badge {
                      variant: if agent_ready {
                        BadgeVariant::Success
                      } else if agent_running {
                        BadgeVariant::Warning
                      } else {
                        BadgeVariant::Secondary
                      },
                      style: BadgeStyle::Soft,
                      size: BadgeSize::Xs,
                      if agent_ready {
                        {locale.pick("运行中", "Running")}
                      } else if agent_running {
                        {locale.pick("启动中", "Starting")}
                      } else {
                        {locale.pick("未运行", "Stopped")}
                      }
                    }
                    span { class: "dsh-mono text-xs text-muted-foreground", "{agent_url}" }
                    if let Some(pid) = agent_st.pid {
                      span { class: "dsh-mono text-[11px] text-muted-foreground", "PID {pid}" }
                    }
                  }

                  div { class: "flex flex-wrap items-center gap-1.5",
                    if !agent_running {
                      Button {
                        variant: ButtonVariant::Primary,
                        size: ButtonSize::Xs,
                        class: "whitespace-nowrap shrink-0",
                        loading: local_agent_busy(),
                        disabled: local_agent_busy(),
                        onclick: move |_| {
                          let mut busy_sig = local_agent_busy;
                          let mut st_sig = local_agent_status;
                          let mut err_sig = local_agent_err;
                          let projects = state.local_projects.peek().clone();
                          let ws_dir = state.active_local_project.peek().clone();
                          busy_sig.set(true);
                          err_sig.set(None);
                          spawn(async move {
                            let res = {
                              #[cfg(not(target_arch = "wasm32"))]
                              {
                                let (tx, rx) = tokio::sync::oneshot::channel();
                                let _ = std::thread::Builder::new()
                                  .name("dsh-local-agent-start".to_string())
                                  .spawn(move || {
                                    let _ = tx.send(start_local_agent(&projects, ws_dir.as_deref()));
                                  });
                                rx.await.unwrap_or_else(|_| {
                                  Err("Local Agent start worker cancelled".to_string())
                                })
                              }
                              #[cfg(target_arch = "wasm32")]
                              {
                                start_local_agent(&projects, ws_dir.as_deref())
                              }
                            };
                            match res {
                              Ok((new_st, token)) => {
                                let host_id = {
                                  let mut hosts_sig = state.hosts;
                                  let mut store = hosts_sig.write();
                                  upsert_local_agent_host_profile(&mut store, &new_st.url, &token)
                                };
                                let _ = state.persist_hosts();
                                st_sig.set(Some(new_st));
                                busy_sig.set(false);
                                connect_host(state, host_id).await;
                              }
                              Err(err) => {
                                err_sig.set(Some(err));
                                busy_sig.set(false);
                              }
                            }
                          });
                        },
                        {locale.pick("启动本机 Agent 并连接", "Start Local Agent & Connect")}
                      }
                    } else {
                      Button {
                        variant: ButtonVariant::Primary,
                        size: ButtonSize::Xs,
                        class: "whitespace-nowrap shrink-0",
                        loading: local_agent_busy(),
                        disabled: local_agent_busy(),
                        onclick: move |_| {
                          let mut busy_sig = local_agent_busy;
                          let mut err_sig = local_agent_err;
                          let projects = state.local_projects.peek().clone();
                          let target_url = agent_url.clone();
                          busy_sig.set(true);
                          err_sig.set(None);
                          spawn(async move {
                            let tok_res = {
                              #[cfg(not(target_arch = "wasm32"))]
                              {
                                let (tx, rx) = tokio::sync::oneshot::channel();
                                let _ = std::thread::Builder::new()
                                  .name("dsh-local-agent-tok".to_string())
                                  .spawn(move || {
                                    let _ = tx.send(read_local_agent_token(&projects));
                                  });
                                rx.await.unwrap_or_else(|_| {
                                  Err("Local Agent token read cancelled".to_string())
                                })
                              }
                              #[cfg(target_arch = "wasm32")]
                              {
                                read_local_agent_token(&projects)
                              }
                            };
                            match tok_res {
                              Ok(token) => {
                                let host_id = {
                                  let mut hosts_sig = state.hosts;
                                  let mut store = hosts_sig.write();
                                  upsert_local_agent_host_profile(&mut store, &target_url, &token)
                                };
                                let _ = state.persist_hosts();
                                busy_sig.set(false);
                                connect_host(state, host_id).await;
                              }
                              Err(err) => {
                                err_sig.set(Some(err));
                                busy_sig.set(false);
                              }
                            }
                          });
                        },
                        {locale.pick("切换到本机 Agent", "Connect Local Agent")}
                      }
                      Button {
                        variant: ButtonVariant::Destructive,
                        size: ButtonSize::Xs,
                        class: "whitespace-nowrap shrink-0",
                        disabled: local_agent_busy(),
                        onclick: move |_| {
                          let mut busy_sig = local_agent_busy;
                          let mut st_sig = local_agent_status;
                          let mut err_sig = local_agent_err;
                          let projects = state.local_projects.peek().clone();
                          busy_sig.set(true);
                          err_sig.set(None);
                          spawn(async move {
                            let res = {
                              #[cfg(not(target_arch = "wasm32"))]
                              {
                                let (tx, rx) = tokio::sync::oneshot::channel();
                                let _ = std::thread::Builder::new()
                                  .name("dsh-local-agent-stop".to_string())
                                  .spawn(move || {
                                    let _ = tx.send(stop_local_agent(&projects));
                                  });
                                rx.await.unwrap_or_else(|_| {
                                  Err("Local Agent stop worker cancelled".to_string())
                                })
                              }
                              #[cfg(target_arch = "wasm32")]
                              {
                                stop_local_agent(&projects)
                              }
                            };
                            match res {
                              Ok(new_st) => {
                                st_sig.set(Some(new_st));
                                let loc = *state.locale.peek();
                                state.notify(
                                  BannerKind::Info,
                                  loc.pick("已停止本机 Agent 节点", "Stopped Local Agent node"),
                                );
                              }
                              Err(err) => err_sig.set(Some(err)),
                            }
                            busy_sig.set(false);
                          });
                        },
                        {locale.pick("停止", "Stop")}
                      }
                    }
                    if !agent_log.is_empty() {
                      Button {
                        variant: ButtonVariant::Outline,
                        size: ButtonSize::Xs,
                        class: "whitespace-nowrap shrink-0",
                        onclick: move |_| {
                          let _ = desktop::reveal_in_finder(&agent_log);
                        },
                        {locale.pick("日志", "Log")}
                      }
                    }
                    Button {
                      variant: ButtonVariant::Ghost,
                      size: ButtonSize::Xs,
                      class: "whitespace-nowrap shrink-0",
                      disabled: local_agent_busy(),
                      onclick: move |_| refresh_local_agent(),
                      {locale.pick("刷新状态", "Refresh")}
                    }
                  }
                }
                CardDescription { class: "text-xs",
                  {locale.pick(
                    "可选在本机启动仅监听 127.0.0.1 的 DSH API Server，让 AI Agent 直接读写与测试你电脑上的本地项目；远端 24×7 与手机端仍使用上方云端节点。",
                    "Optionally launch a loopback-only (127.0.0.1) DSH API Server so AI Agents can directly read, edit, and test your local Mac projects alongside your remote 24x7 server.",
                  )}
                }
              }
              if let Some(err) = agent_err {
                CardContent { class: "p-4 pt-1 sm:p-5 sm:pt-1",
                  Alert { variant: AlertVariant::Destructive, style: AlertStyle::Soft, class: "p-2.5",
                    AlertDescription { class: "text-xs break-all", "{err}" }
                  }
                }
              } else if agent_st.script_found && !agent_st.has_api_key {
                CardContent { class: "p-4 pt-1 sm:p-5 sm:pt-1",
                  div { class: "text-[11px] text-muted-foreground",
                    {locale.pick(
                      "提示：尚未检测到 DEEPSEEK_API_KEY，可在 ~/.local/share/dsh-local-agent/local.env 中配置或在连接后于「设置 -> 凭证管理」录入。",
                      "Tip: DEEPSEEK_API_KEY was not detected yet. Add it in ~/.local/share/dsh-local-agent/local.env or under Settings -> Credentials after connecting.",
                    )}
                  }
                }
              }

              // Opt-in Outbound WSS Remote Control Bridge (`/rc`) for mobile takeover of Mac projects
              {
                let br = bridge_status.read().clone().unwrap_or_default();
                let br_err = bridge_err.read().clone();
                let relay_candidate = store
                  .hosts
                  .iter()
                  .find(|h| !is_loopback_url(&h.base_url) && h.has_token())
                  .cloned();
                let relay_label = relay_candidate
                  .as_ref()
                  .map(|h| format!("{} ({})", h.name, h.base_url));
                rsx! {
                  CardContent { class: "border-t border-border p-4 pt-3 sm:p-5 sm:pt-3 space-y-2.5",
                    div { class: "flex flex-wrap items-center justify-between gap-2",
                      div { class: "flex flex-wrap items-center gap-2",
                        span { class: "text-xs font-semibold text-foreground",
                          {locale.pick("手机远程接管桥接 (/rc)", "Mobile Remote Control Bridge (/rc)")}
                        }
                        Badge {
                          variant: if br.connected {
                            BadgeVariant::Success
                          } else if br.running {
                            BadgeVariant::Warning
                          } else {
                            BadgeVariant::Secondary
                          },
                          style: BadgeStyle::Soft,
                          size: BadgeSize::Xs,
                          if br.connected {
                            {locale.pick("远程已在线", "Remote Online")}
                          } else if br.running {
                            {locale.pick("重连中", "Reconnecting")}
                          } else {
                            {locale.pick("未开启", "Off")}
                          }
                        }
                        if let Some(nid) = &br.node_id {
                          span { class: "dsh-mono text-[11px] text-muted-foreground", "{nid}" }
                        }
                        if br.caffeinate {
                          Badge { variant: BadgeVariant::Outline, style: BadgeStyle::Outline, size: BadgeSize::Xs,
                            "caffeinate -i"
                          }
                        }
                      }

                      div { class: "flex flex-wrap items-center gap-2",
                        if !br.running {
                          label { class: "inline-flex items-center gap-1.5 text-[11px] text-muted-foreground cursor-pointer",
                            input {
                              r#type: "checkbox",
                              checked: bridge_caffeinate(),
                              onchange: move |evt| bridge_caffeinate.set(evt.checked()),
                            }
                            {locale.pick("防空闲休眠 (保持锁屏)", "Prevent idle sleep")}
                          }
                          Button {
                            variant: ButtonVariant::Primary,
                            size: ButtonSize::Xs,
                            class: "whitespace-nowrap shrink-0",
                            loading: bridge_busy(),
                            disabled: bridge_busy() || relay_candidate.is_none(),
                            onclick: move |_| {
                              let Some(relay) = relay_candidate.clone() else {
                                return;
                              };
                              let mut busy_sig = bridge_busy;
                              let mut br_sig = bridge_status;
                              let mut err_sig = bridge_err;
                              let projects = state.local_projects.peek().clone();
                              let ws_dir = state.active_local_project.peek().clone();
                              let use_caff = *bridge_caffeinate.peek();
                              busy_sig.set(true);
                              err_sig.set(None);
                              spawn(async move {
                                let req = StartDesktopBridgeRequest {
                                  relay_url: relay.base_url.clone(),
                                  relay_token: relay.bearer_token.clone(),
                                  node_id: None,
                                  node_name: None,
                                  workspace_dir: ws_dir,
                                  ttl_seconds: DEFAULT_BRIDGE_TTL_SECONDS,
                                  caffeinate: use_caff,
                                };
                                let res = {
                                  #[cfg(not(target_arch = "wasm32"))]
                                  {
                                    let (tx, rx) = tokio::sync::oneshot::channel();
                                    let _ = std::thread::Builder::new()
                                      .name("dsh-bridge-start".to_string())
                                      .spawn(move || {
                                        let _ = tx.send(start_desktop_bridge(&projects, &req));
                                      });
                                    rx.await.unwrap_or_else(|_| {
                                      Err("Desktop bridge worker cancelled".to_string())
                                    })
                                  }
                                  #[cfg(target_arch = "wasm32")]
                                  {
                                    start_desktop_bridge(&projects, &req)
                                  }
                                };
                                let loc = *state.locale.peek();
                                match res {
                                  Ok(st) => {
                                    let label = st.node_name.clone().or(st.node_id.clone()).unwrap_or_default();
                                    br_sig.set(Some(st));
                                    state.notify(
                                      BannerKind::Success,
                                      if loc == Locale::EnUs {
                                        format!("Remote Control bridge enabled ({label}); expires in 4h")
                                      } else {
                                        format!("已开启手机远程接管桥接（{label}，4 小时自动断开）")
                                      },
                                    );
                                  }
                                  Err(err) => err_sig.set(Some(err)),
                                }
                                busy_sig.set(false);
                              });
                            },
                            {locale.pick("开启远程控制", "Enable Remote Control")}
                          }
                        } else {
                          Button {
                            variant: ButtonVariant::Destructive,
                            size: ButtonSize::Xs,
                            class: "whitespace-nowrap shrink-0",
                            loading: bridge_busy(),
                            disabled: bridge_busy(),
                            onclick: move |_| {
                              let mut busy_sig = bridge_busy;
                              let mut br_sig = bridge_status;
                              let mut err_sig = bridge_err;
                              let projects = state.local_projects.peek().clone();
                              busy_sig.set(true);
                              err_sig.set(None);
                              spawn(async move {
                                let res = {
                                  #[cfg(not(target_arch = "wasm32"))]
                                  {
                                    let (tx, rx) = tokio::sync::oneshot::channel();
                                    let _ = std::thread::Builder::new()
                                      .name("dsh-bridge-stop".to_string())
                                      .spawn(move || {
                                        let _ = tx.send(stop_desktop_bridge(&projects));
                                      });
                                    rx.await.unwrap_or_else(|_| {
                                      Err("Desktop bridge stop worker cancelled".to_string())
                                    })
                                  }
                                  #[cfg(target_arch = "wasm32")]
                                  {
                                    stop_desktop_bridge(&projects)
                                  }
                                };
                                let loc = *state.locale.peek();
                                match res {
                                  Ok(st) => {
                                    br_sig.set(Some(st));
                                    state.notify(
                                      BannerKind::Info,
                                      loc.pick("已关闭手机远程控制桥接", "Disabled Remote Control bridge"),
                                    );
                                  }
                                  Err(err) => err_sig.set(Some(err)),
                                }
                                busy_sig.set(false);
                              });
                            },
                            {locale.pick("关闭远程控制", "Disable Remote Control")}
                          }
                        }
                      }
                    }

                    div { class: "text-[11px] text-muted-foreground",
                      if br.running {
                        if is_en {
                          "Active outbound tunnel via {br.relay_url.as_deref().unwrap_or(\"relay\")}. Auto-disconnects at {br.expires_at.as_deref().unwrap_or(\"TTL\")} or when DSH Desktop quits."
                        } else {
                          "已建立出站加密隧道至 {br.relay_url.as_deref().unwrap_or(\"云端中继\")}（到期时间：{br.expires_at.as_deref().unwrap_or(\"4h\")}，退出桌面端自动断开）。"
                        }
                      } else if let Some(lbl) = relay_label {
                        if is_en {
                          "Keep Local Agent on 127.0.0.1 only; opt in to bridge via {lbl} so your iPhone can control Mac sessions over 5G/Wi-Fi with zero VPN conflict."
                        } else {
                          "本机 Agent 始终仅监听 127.0.0.1；显式开启后将主动出站连接 {lbl}，手机通过 5G/Wi-Fi 即可接管 Mac 本地项目（不占 iOS VPN 槽位）。"
                        }
                      } else {
                        {locale.pick(
                          "请先在下方配置并保存一个带 Token 的公网云端服务器，即可开启出站远程控制桥接。",
                          "Configure a remote cloud server profile with a Bearer token below to enable outbound Remote Control bridging.",
                        )}
                      }
                    }
                    if let Some(err) = br_err.or(br.last_error) {
                      Alert { variant: AlertVariant::Destructive, style: AlertStyle::Soft, class: "p-2.5",
                        AlertDescription { class: "text-xs break-all", "{err}" }
                      }
                    }
                  }
                }
              }
            }
          }
        }
      }

      // Active connection live diagnostics panel
      Card { class: "shadow-none",
        CardHeader { class: "p-4 pb-3 sm:p-5 sm:pb-3",
          div { class: "flex flex-wrap items-center justify-between gap-3",
            div { class: "flex items-center gap-2.5",
              Status {
                variant: status_variant_for(&conn_state),
                size: StatusSize::Md,
                label: connection_state_label_for(&conn_state, locale).to_string(),
              }
              CardTitle { class: "text-base",
                if let Some(active) = &active_host {
                  if is_en { "Current Server: {active.name}" } else { "当前节点：{active.name}" }
                } else if is_en {
                  "No server selected"
                } else {
                  "尚未选择服务器"
                }
              }
              Badge {
                variant: badge_variant_for(&conn_state),
                style: BadgeStyle::Soft,
                size: BadgeSize::Sm,
                pill: true,
                class: "shrink-0 whitespace-nowrap",
                "{connection_state_label_for(&conn_state, locale)}"
              }
            }
            div { class: "flex flex-wrap items-center gap-2",
              if let Some(active) = &active_host {
                {
                  let active_id = active.id.clone();
                  let connected = matches!(conn_state, ConnectionState::Connected { .. });
                  rsx! {
                    if connected {
                      Button {
                        variant: ButtonVariant::Soft,
                        size: ButtonSize::Xs,
                        onclick: move |_| {
                          let mut nav = state.nav;
                          nav.set(NavSection::Chat);
                        },
                        if is_en { "Open Sessions" } else { "进入会话" }
                      }
                      Button {
                        variant: ButtonVariant::Outline,
                        size: ButtonSize::Xs,
                        onclick: move |_| {
                          if let Some(client) = state.client.peek().clone() {
                            client.reconnect_now();
                          }
                        },
                        if is_en { "Reconnect Now" } else { "立即重连" }
                      }
                      Button {
                        variant: ButtonVariant::Ghost,
                        size: ButtonSize::Xs,
                        onclick: move |_| disconnect_host(state),
                        if is_en { "Disconnect" } else { "断开" }
                      }
                      if cfg!(target_arch = "wasm32") {
                        Button {
                          variant: ButtonVariant::Destructive,
                          size: ButtonSize::Xs,
                          onclick: move |_| {
                            spawn(async move {
                              logout_web_host(state).await;
                            });
                          },
                          if is_en { "Sign Out" } else { "退出登录" }
                        }
                      }
                    } else {
                      Button {
                        variant: ButtonVariant::Primary,
                        size: ButtonSize::Xs,
                        loading: is_connecting,
                        onclick: move |_| {
                          let id = active_id.clone();
                          spawn(async move {
                            connect_host(state, id).await;
                          });
                        },
                        if is_en { "Connect Server" } else { "连接此服务器" }
                      }
                    }
                  }
                }
              }
            }
          }
          if let Some(active) = &active_host {
            CardDescription { class: "dsh-mono text-xs break-all",
              "{active.base_url}"
            }
          }
        }
        CardContent { class: "p-4 pt-2 sm:p-5 sm:pt-2 space-y-4",
          if let Some(err) = &last_err {
            Alert { variant: AlertVariant::Destructive, style: AlertStyle::Soft, class: "p-3",
              AlertTitle { class: "text-xs font-semibold",
                if is_en { "Recent Connection Diagnostics" } else { "最近连接诊断" }
              }
              AlertDescription { class: "text-xs break-all", "{err}" }
            }
          }

          div { class: "grid grid-cols-2 gap-3 sm:grid-cols-4",
            div { class: "rounded-md border border-border bg-muted/40 p-3",
              div { class: "text-xs text-muted-foreground",
                if is_en { "Health Status" } else { "健康状态" }
              }
              div { class: "mt-1 text-sm font-medium text-foreground",
                if let Some(h) = &snap.health {
                  if h.ready {
                    if is_en {
                      "{h.mode.as_deref().unwrap_or(\"api-server\")} · Ready"
                    } else {
                      "{h.mode.as_deref().unwrap_or(\"api-server\")} · 就绪"
                    }
                  } else if is_en {
                    "Starting"
                  } else {
                    "启动中"
                  }
                } else if is_en {
                  "Not probed"
                } else {
                  "未探测"
                }
              }
            }
            div { class: "rounded-md border border-border bg-muted/40 p-3",
              div { class: "text-xs text-muted-foreground",
                if is_en { "Multiplex Stream" } else { "多路复用流" }
              }
              div { class: "mt-1 text-sm font-medium text-foreground dsh-mono",
                match &conn_state {
                  ConnectionState::Connected { generation } => format!("WS gen #{generation}"),
                  ConnectionState::Reconnecting { attempt, .. } => {
                    if is_en {
                      format!("Retry #{attempt}")
                    } else {
                      format!("第 {attempt} 次重试")
                    }
                  }
                  _ => connection_state_label_for(&conn_state, locale).to_string(),
                }
              }
            }
            div { class: "rounded-md border border-border bg-muted/40 p-3",
              div { class: "text-xs text-muted-foreground",
                if is_en { "Models & Presets" } else { "模型与预设" }
              }
              div { class: "mt-1 text-sm font-medium text-foreground",
                if is_en {
                  "{snap.model_count()} Models / {snap.presets.len()} Presets"
                } else {
                  "{snap.model_count()} 模型 / {snap.presets.len()} Preset"
                }
              }
            }
            div { class: "rounded-md border border-border bg-muted/40 p-3",
              div { class: "text-xs text-muted-foreground",
                if is_en { "Workspaces & Sessions" } else { "工作区与会话" }
              }
              div { class: "mt-1 text-sm font-medium text-foreground",
                if is_en {
                  "{snap.workspaces.len()} Workspaces / {snap.sessions.len()} Sessions"
                } else {
                  "{snap.workspaces.len()} 工作区 / {snap.sessions.len()} 会话"
                }
              }
            }
          }

          if snap.host_home.is_some() || snap.default_model_label().is_some() {
            div { class: "flex flex-wrap items-center gap-x-6 gap-y-1.5 text-xs text-muted-foreground",
              if let Some(home) = &snap.host_home {
                span {
                  if is_en { "Remote Home: " } else { "远端主目录：" }
                  code { class: "text-foreground", "{home}" }
                }
              }
              if let Some(model) = snap.default_model_label() {
                span {
                  if is_en { "Default Model: " } else { "默认模型：" }
                  code { class: "text-foreground", "{model}" }
                }
              }
              span {
                if is_en { "Synced Extensions: " } else { "已同步扩展：" }
                code { class: "text-foreground", "{snap.bundles.len()} bundles / {snap.mcp_servers.len()} MCP" }
              }
            }
          }
        }
      }

      // Read-only Ops & Security Status card (authenticated GET /api/ops/status)
      if matches!(conn_state, ConnectionState::Connected { .. }) {
        OpsStatusPanel {
          connection_seq: *state.connection_seq.read(),
        }
      }

      // Configured hosts list
      div { class: "space-y-3",
        div { class: "flex flex-wrap items-center justify-between gap-2",
          h2 { class: "text-sm font-semibold text-foreground",
            if is_en {
              "Configured Servers ({store.hosts.len()})"
            } else {
              "已配置的服务器列表 ({store.hosts.len()})"
            }
          }
          span { class: "text-xs text-muted-foreground dsh-mono break-all",
            if is_en { "Storage: {config_path}" } else { "持久化路径：{config_path}" }
          }
        }

        if store.hosts.is_empty() {
          Empty {
            EmptyHeader {
              EmptyTitle {
                if is_en { "No servers configured" } else { "暂无服务器配置" }
              }
              EmptyDescription {
                if is_en {
                  "Add a DSH API Server (such as an SSH tunnel or public HTTPS endpoint) to get started."
                } else {
                  "添加一台 DSH API Server（如 SSH 隧道或公网 HTTPS 地址）即可开始。"
                }
              }
            }
            EmptyActions {
              Button { onclick: open_create,
                if is_en { "Add First Server" } else { "添加第一台服务器" }
              }
            }
          }
        } else {
          div { class: "grid gap-3",
            for host in store.hosts.iter() {
              {
                let is_active = store.active_host_id.as_deref() == Some(host.id.as_str());
                let host_id_connect = host.id.clone();
                let host_id_probe = host.id.clone();
                let host_id_delete = host.id.clone();
                let host_for_edit = host.clone();
                let host_for_probe = host.clone();
                let probe_state = probes.read().get(&host.id).cloned();
                let can_delete = store.hosts.len() > 1;
                let border_cls = if is_active {
                  "border-primary/50 bg-card shadow-none"
                } else {
                  "shadow-none"
                };

                rsx! {
                  Card { key: "{host.id}", class: "{border_cls}",
                    CardContent { class: "p-4 space-y-3",
                      div { class: "flex flex-col gap-3 sm:flex-row sm:items-start sm:justify-between",
                        div { class: "min-w-0 space-y-1.5",
                          div { class: "flex flex-wrap items-center gap-2",
                            span { class: "font-medium text-sm text-foreground", "{host.name}" }
                            if is_active {
                              Badge {
                                variant: BadgeVariant::Default,
                                style: BadgeStyle::Soft,
                                size: BadgeSize::Xs,
                                pill: true,
                                if is_en { "Active" } else { "当前选中" }
                              }
                            }
                            if host.has_token() {
                              Badge {
                                variant: BadgeVariant::Success,
                                style: BadgeStyle::Outline,
                                size: BadgeSize::Xs,
                                if is_en { "Token Set" } else { "已配置 Token" }
                              }
                            } else {
                              Badge {
                                variant: BadgeVariant::Warning,
                                style: BadgeStyle::Soft,
                                size: BadgeSize::Xs,
                                if is_en { "No Token" } else { "未填 Token" }
                              }
                            }
                            if host.bypass_proxy {
                              Badge {
                                variant: BadgeVariant::Secondary,
                                style: BadgeStyle::Soft,
                                size: BadgeSize::Xs,
                                if is_en { "Direct (Bypass Proxy)" } else { "直连(绕过代理)" }
                              }
                            }
                          }
                          div { class: "text-xs text-muted-foreground dsh-mono break-all",
                            "{host.base_url}"
                          }
                          if !host.notes.trim().is_empty() {
                            div { class: "text-xs text-muted-foreground break-all",
                              "{host.notes}"
                            }
                          }
                        }

                        div { class: "flex flex-wrap items-center gap-1.5 shrink-0",
                          Button {
                            variant: if is_active { ButtonVariant::Secondary } else { ButtonVariant::Primary },
                            size: ButtonSize::Xs,
                            disabled: is_connecting,
                            onclick: move |_| {
                              let id = host_id_connect.clone();
                              spawn(async move {
                                connect_host(state, id).await;
                              });
                            },
                            if is_active {
                              if is_en { "Reconnect" } else { "重新连接" }
                            } else if is_en {
                              "Switch & Connect"
                            } else {
                              "切换并连接"
                            }
                          }
                          Button {
                            variant: ButtonVariant::Outline,
                            size: ButtonSize::Xs,
                            loading: matches!(probe_state, Some(ProbeUiState::Running)),
                            onclick: move |_| {
                              let id = host_id_probe.clone();
                              let target = host_for_probe.clone();
                              probes.write().insert(id.clone(), ProbeUiState::Running);
                              spawn(async move {
                                let outcome = match probe_host(&target).await {
                                  Ok(res) => ProbeUiState::Ok(res),
                                  Err(err) => ProbeUiState::Err(err),
                                };
                                probes.write().insert(id, outcome);
                              });
                            },
                            if is_en { "Probe" } else { "测试" }
                          }
                          Button {
                            variant: ButtonVariant::Ghost,
                            size: ButtonSize::Xs,
                            onclick: move |_| {
                              form.set(HostFormState::from_profile(&host_for_edit));
                              dialog_open.set(true);
                            },
                            "{locale.t(CopyKey::CommonEdit)}"
                          }
                          if can_delete {
                            Button {
                              variant: ButtonVariant::Ghost,
                              size: ButtonSize::Xs,
                              class: "text-destructive hover:text-destructive",
                              onclick: move |_| {
                                let was_active = state.hosts.peek().active_host_id.as_deref()
                                  == Some(host_id_delete.as_str());
                                {
                                  let mut hosts_signal = state.hosts;
                                  hosts_signal.write().remove(&host_id_delete);
                                }
                                delete_keychain_token(&host_id_delete);
                                let _ = state.persist_hosts();
                                if was_active {
                                  disconnect_host(state);
                                }
                                let loc = *state.locale.peek();
                                state.notify(
                                  BannerKind::Info,
                                  loc.pick("已删除服务器配置", "Server configuration deleted"),
                                );
                              },
                              "{locale.t(CopyKey::CommonDelete)}"
                            }
                          }
                        }
                      }

                      if let Some(probe) = probe_state {
                        match probe {
                          ProbeUiState::Running => rsx! {
                            div { class: "text-xs text-muted-foreground",
                              if is_en {
                                "Probing /healthz and auth endpoints..."
                              } else {
                                "正在探测 /healthz 与认证接口..."
                              }
                            }
                          },
                          ProbeUiState::Ok(result) => rsx! {
                            div {
                              class: if result.auth_ok {
                                "rounded-md border border-success/40 bg-success/10 px-3 py-2 text-xs text-foreground"
                              } else {
                                "rounded-md border border-warning/40 bg-warning/10 px-3 py-2 text-xs text-foreground"
                              },
                              "{format_probe_result(&result, locale)}"
                              if let Some(model) = &result.default_model {
                                span { class: "ml-2 dsh-mono text-muted-foreground", "({model})" }
                              }
                            }
                          },
                          ProbeUiState::Err(err) => {
                            let localized_err = localize_host_error(&err, locale);
                            rsx! {
                              div { class: "rounded-md border border-destructive/40 bg-destructive/10 px-3 py-2 text-xs text-destructive break-all",
                                if is_en {
                                  "Probe failed: {localized_err}"
                                } else {
                                  "探测失败：{localized_err}"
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

      if cfg!(all(feature = "desktop", target_os = "macos")) {
        Card { class: "shadow-none",
          CardHeader { class: "p-4 pb-2 sm:p-5 sm:pb-2",
            CardTitle { class: "text-base",
              if is_en { "macOS Preferences" } else { "macOS 原生偏好" }
            }
            CardDescription { class: "text-xs",
              if is_en {
                "System Keychain credential storage, background OS notifications, and remembered window geometry (backwards-compatible with 0600 hosts.json)."
              } else {
                "系统钥匙串安全凭证、后台系统通知与窗口位置记忆（完全向后兼容 0600 hosts.json）。"
              }
            }
          }
          CardContent { class: "p-4 pt-2 sm:p-5 sm:pt-2 space-y-4",
            div { class: "flex items-center justify-between gap-3",
              div { class: "space-y-0.5",
                div { class: "flex items-center gap-2 text-sm font-medium text-foreground",
                  span {
                    if is_en {
                      "Store access tokens in macOS Keychain"
                    } else {
                      "使用 macOS 钥匙串（Keychain）保存访问令牌"
                    }
                  }
                  Badge {
                    variant: if store.use_macos_keychain { BadgeVariant::Success } else { BadgeVariant::Secondary },
                    style: BadgeStyle::Soft,
                    size: BadgeSize::Xs,
                    if store.use_macos_keychain {
                      if is_en { "Keychain Enabled" } else { "Keychain 已启用" }
                    } else if is_en {
                      "0600 File Mode"
                    } else {
                      "0600 文件模式"
                    }
                  }
                }
                div { class: "text-xs text-muted-foreground",
                  if is_en {
                    "When enabled, DSH_API_TOKEN is stored in macOS Keychain (service dev.dshstack.desktop) and never written in plaintext to hosts.json."
                  } else {
                    "启用后将 DSH_API_TOKEN 存入系统钥匙串（服务名 dev.dshstack.desktop），本地 hosts.json 不再落盘明文令牌。"
                  }
                }
              }
              Switch {
                size: SwitchSize::Sm,
                checked: store.use_macos_keychain,
                on_checked_change: move |next: bool| {
                  {
                    let mut hosts_sig = state.hosts;
                    hosts_sig.write().use_macos_keychain = next;
                  }
                  if state.persist_hosts() {
                    let loc = *state.locale.peek();
                    if next {
                      state.notify(
                        BannerKind::Success,
                        loc.pick(
                          "已切换为 macOS 钥匙串保存令牌，并清理 hosts.json 中的明文令牌",
                          "Switched token storage to macOS Keychain and scrubbed plaintext tokens from hosts.json",
                        ),
                      );
                    } else {
                      state.notify(
                        BannerKind::Info,
                        loc.pick(
                          "已切回 0600 本地文件模式保存令牌",
                          "Switched token storage back to local 0600 file mode",
                        ),
                      );
                    }
                  } else {
                    let mut hosts_sig = state.hosts;
                    hosts_sig.write().use_macos_keychain = !next;
                  }
                },
              }
            }

            Separator {}

            div { class: "flex items-center justify-between gap-3",
              div { class: "space-y-0.5",
                div { class: "text-sm font-medium text-foreground",
                  if is_en { "Background OS Notifications" } else { "后台系统通知" }
                }
                div { class: "text-xs text-muted-foreground",
                  if is_en {
                    "Deliver macOS notifications when the window is in the background for tool approvals, agent questions, or long turns over 8 seconds."
                  } else {
                    "当窗口处于后台时，收到工具审批、Agent 提问或超过 8 秒的长回合完成时推送 macOS 通知。"
                  }
                }
              }
              div { class: "flex items-center gap-2 shrink-0",
                Button {
                  variant: ButtonVariant::Outline,
                  size: ButtonSize::Xs,
                  onclick: move |_| {
                    let loc = *state.locale.peek();
                    desktop::send_os_notification(
                      "DSH Desktop",
                      loc.pick("系统通知测试", "Notification Test"),
                      loc.pick(
                        "后台工具审批与长回合完成提醒已就绪",
                        "Background alerts for tool approvals and completed long turns are ready",
                      ),
                      true,
                    );
                    state.notify(
                      BannerKind::Info,
                      loc.pick("已触发 macOS 测试通知", "Triggered macOS test notification"),
                    );
                  },
                  if is_en { "Test Notification" } else { "测试通知" }
                }
                Switch {
                  size: SwitchSize::Sm,
                  checked: store.desktop_notifications,
                  on_checked_change: move |next: bool| {
                    {
                      let mut hosts_sig = state.hosts;
                      hosts_sig.write().desktop_notifications = next;
                    }
                    let _ = state.persist_hosts();
                  },
                }
              }
            }

            Separator {}

            div { class: "flex items-center justify-between gap-3",
              div { class: "space-y-0.5",
                div { class: "text-sm font-medium text-foreground",
                  if is_en {
                    "Keep running in menu bar tray on window close"
                  } else {
                    "关闭窗口时驻留顶部菜单栏托盘"
                  }
                }
                div { class: "text-xs text-muted-foreground",
                  if is_en {
                    "Closing the window hides it to the macOS menu bar tray while keeping connections alive. Quit fully via the tray menu, Dock, or ⌘Q (takes effect immediately)."
                  } else {
                    "开启后点击窗口关闭按钮将隐藏到 macOS 菜单栏托盘并保持后台连接；可通过托盘菜单、点击 Dock 图标或 ⌘Q 彻底退出（即时生效）。"
                  }
                }
              }
              Switch {
                size: SwitchSize::Sm,
                checked: store.minimize_to_tray,
                on_checked_change: move |next: bool| {
                  {
                    let mut hosts_sig = state.hosts;
                    hosts_sig.write().minimize_to_tray = next;
                  }
                  desktop::set_minimize_to_tray_live(next);
                  let _ = state.persist_hosts();
                  let loc = *state.locale.peek();
                  state.notify(
                    BannerKind::Info,
                    if next {
                      loc.pick(
                        "已开启关闭主窗驻留菜单栏托盘（即时生效）",
                        "Enabled minimizing to menu bar tray on close (active immediately)",
                      )
                    } else {
                      loc.pick(
                        "已关闭托盘驻留，关闭主窗将直接退出（即时生效）",
                        "Disabled tray persistence; closing the window now quits directly",
                      )
                    },
                  );
                },
              }
            }

            Separator {}

            div { class: "flex items-center justify-between gap-3",
              div { class: "space-y-0.5",
                div { class: "text-sm font-medium text-foreground",
                  if is_en { "Window Geometry Memory" } else { "窗口几何记忆" }
                }
                div { class: "text-xs text-muted-foreground dsh-mono",
                  if let Some(geom) = store.window_geometry {
                    if let (Some(x), Some(y)) = (geom.x, geom.y) {
                      if is_en {
                        "Saved: {geom.width}×{geom.height} @ ({x}, {y})"
                      } else {
                        "已记录：{geom.width}×{geom.height} @ ({x}, {y})"
                      }
                    } else if is_en {
                      "Saved: {geom.width}×{geom.height}"
                    } else {
                      "已记录：{geom.width}×{geom.height}"
                    }
                  } else if is_en {
                    "Default: 1360×860 (saved automatically when resized or moved)"
                  } else {
                    "默认：1360×860（调整窗口尺寸或位置后自动记忆）"
                  }
                }
              }
              if store.window_geometry.is_some() {
                Button {
                  variant: ButtonVariant::Ghost,
                  size: ButtonSize::Xs,
                  onclick: move |_| {
                    {
                      let mut hosts_sig = state.hosts;
                      hosts_sig.write().window_geometry = None;
                    }
                    let _ = state.persist_hosts();
                    let loc = *state.locale.peek();
                    state.notify(
                      BannerKind::Info,
                      loc.pick(
                        "已重置为默认窗口尺寸（下次启动生效）",
                        "Reset to default window size (applies on next launch)",
                      ),
                    );
                  },
                  if is_en { "Reset Default" } else { "重置默认" }
                }
              }
            }
          }
        }
      }

      Separator {}

      // Compact operational reference for public HTTPS domain & SSH tunnel fallback
      div { class: "rounded-md border border-border bg-muted/30 p-4 text-xs text-muted-foreground space-y-2",
        div { class: "font-medium text-foreground",
          if is_en { "Remote Connection Quick Reference" } else { "远程连接速查" }
        }
        div {
          if is_en {
            "Public HTTPS/WSS endpoint example: "
            code { class: "rounded bg-muted px-1.5 py-0.5 text-foreground", "https://dsh.example.com" }
            " (TLS terminated by your reverse proxy such as Caddy, Nginx, or Pingora, forwarding "
            code { class: "text-foreground", "Host" }
            " and WebSocket Upgrade; when \"Bypass system proxy\" is off, both HTTP and WSS follow system/env proxies)."
          } else {
            "公网 HTTPS/WSS 入口示例："
            code { class: "rounded bg-muted px-1.5 py-0.5 text-foreground", "https://dsh.example.com" }
            "（由 Caddy / Nginx / Pingora 等反向代理终止 TLS 并透传 "
            code { class: "text-foreground", "Host" }
            " 与 WebSocket Upgrade；关闭「绕过系统代理直连」时 HTTP 与 WSS 均自动遵循系统/环境代理）。"
          }
        }
        div {
          if is_en {
            "Offline debug or SSH tunnel fallback: run "
            code { class: "rounded bg-muted px-1.5 py-0.5 text-foreground", "ssh -N -L 23080:127.0.0.1:23080 <your-server>" }
            " locally, switch to "
            code { class: "rounded bg-muted px-1.5 py-0.5 text-foreground", "http://127.0.0.1:23080" }
            ", and keep \"Bypass system proxy\" enabled."
          } else {
            "离线调试或免公网回退通道：本机执行 "
            code { class: "rounded bg-muted px-1.5 py-0.5 text-foreground", "ssh -N -L 23080:127.0.0.1:23080 <your-server>" }
            "，切换至 "
            code { class: "rounded bg-muted px-1.5 py-0.5 text-foreground", "http://127.0.0.1:23080" }
            " 并保持「绕过系统代理直连」开启。"
          }
        }
      }

      // Add / Edit Host Dialog
      Dialog {
        open: Some(dialog_open()),
        on_open_change: move |open| dialog_open.set(open),
        DialogOverlay {}
        DialogContent { class: "max-w-lg max-h-[90vh] overflow-y-auto",
          DialogClose { "✕" }
          DialogTitle {
            if form.read().editing_id.is_some() {
              if is_en { "Edit Server Profile" } else { "编辑服务器配置" }
            } else if is_en {
              "Add DSH Server"
            } else {
              "新建 DSH 服务器"
            }
          }
          DialogDescription {
            if is_en {
              "Configure the address and persistent Bearer Token of a self-hosted DSH API Server. Credentials are saved only to the local 0600 config file."
            } else {
              "配置自托管 DSH API Server 的地址与常驻 Bearer Token；凭证仅写入本机 0600 配置文件。"
            }
          }

          div { class: "grid gap-4 py-2",
            if let Some(err) = form.read().error.clone() {
              Alert { variant: AlertVariant::Destructive, style: AlertStyle::Soft, class: "p-3",
                AlertDescription { class: "text-xs", "{err}" }
              }
            }

            div { class: "grid gap-1.5",
              Label { r#for: "host-name",
                if is_en { "Display Name" } else { "显示名称" }
              }
              Input {
                id: "host-name",
                size: InputSize::Sm,
                placeholder: locale.pick("例如：远端云主机 (HTTPS 公网)", "e.g. Cloud Server (Public HTTPS)"),
                value: form.read().name.clone(),
                on_value_change: move |v| {
                  let mut f = form.write();
                  f.name = v;
                  f.error = None;
                },
              }
            }

            div { class: "grid gap-1.5",
              Label { r#for: "host-url",
                if is_en { "Server URL (HTTP / HTTPS)" } else { "服务地址 (HTTP / HTTPS)" }
              }
              Input {
                id: "host-url",
                size: InputSize::Sm,
                class: "dsh-mono",
                r#type: "url",
                inputmode: "url",
                autocomplete: "url",
                autocapitalize: "none",
                autocorrect: "off",
                "spellcheck": "false",
                placeholder: locale.pick(
                  "https://dsh.example.com 或 http://127.0.0.1:23080",
                  "https://dsh.example.com or http://127.0.0.1:23080",
                ),
                value: form.read().base_url.clone(),
                on_value_change: move |v: String| {
                  let loopback = is_loopback_url(&v);
                  let mut f = form.write();
                  f.base_url = v;
                  f.bypass_proxy = loopback;
                  f.error = None;
                },
              }
            }

            div { class: "grid gap-1.5",
              div { class: "flex items-center justify-between",
                Label { r#for: "host-token", "Bearer Token (DSH_API_TOKEN)" }
                Button {
                  variant: ButtonVariant::Link,
                  size: ButtonSize::Xs,
                  r#type: "button",
                  onclick: move |_| {
                    let next = !form.read().show_token;
                    form.write().show_token = next;
                  },
                  if form.read().show_token {
                    if is_en { "Hide" } else { "隐藏" }
                  } else if is_en {
                    "Show"
                  } else {
                    "显示"
                  }
                }
              }
              Input {
                id: "host-token",
                size: InputSize::Sm,
                class: "dsh-mono",
                r#type: if form.read().show_token { "text" } else { "password" },
                autocomplete: "off",
                autocapitalize: "none",
                autocorrect: "off",
                "spellcheck": "false",
                placeholder: locale.pick(
                  "粘贴服务端 /data/dsh-server/.env 中的 DSH_API_TOKEN",
                  "Paste DSH_API_TOKEN from /data/dsh-server/.env",
                ),
                value: form.read().bearer_token.clone(),
                on_value_change: move |v| {
                  let mut f = form.write();
                  f.bearer_token = v;
                  f.error = None;
                },
              }
            }

            div { class: "grid gap-1.5",
              Label { r#for: "host-notes",
                if is_en { "Notes (optional)" } else { "备注（可选）" }
              }
              Input {
                id: "host-notes",
                size: InputSize::Sm,
                placeholder: locale.pick(
                  "例如：ssh -N -L 23080:127.0.0.1:23080 <server>",
                  "e.g. ssh -N -L 23080:127.0.0.1:23080 <server>",
                ),
                value: form.read().notes.clone(),
                on_value_change: move |v| {
                  form.write().notes = v;
                },
              }
            }

            div { class: "grid gap-3 sm:grid-cols-2",
              div { class: "grid gap-1.5",
                Label { r#for: "host-ssh-target",
                  if is_en {
                    "SSH Host Alias (optional)"
                  } else {
                    "SSH 宿主机别名（可选）"
                  }
                }
                Input {
                  id: "host-ssh-target",
                  size: InputSize::Sm,
                  class: "dsh-mono",
                  autocomplete: "off",
                  autocapitalize: "none",
                  autocorrect: "off",
                  "spellcheck": "false",
                  placeholder: locale.pick(
                    "例如：my-server 或 user@host（外部终端直连用）",
                    "e.g. my-server or user@host (for external terminal)",
                  ),
                  value: form.read().ssh_target.clone(),
                  on_value_change: move |v| {
                    form.write().ssh_target = v;
                  },
                }
              }
              div { class: "grid gap-1.5",
                Label { r#for: "host-docker-container",
                  if is_en {
                    "Docker Container (optional)"
                  } else {
                    "Docker 容器名（可选）"
                  }
                }
                Input {
                  id: "host-docker-container",
                  size: InputSize::Sm,
                  class: "dsh-mono",
                  autocomplete: "off",
                  autocapitalize: "none",
                  autocorrect: "off",
                  "spellcheck": "false",
                  placeholder: locale.pick(
                    "默认 dsh-server；直连宿主机留空",
                    "Default dsh-server; leave empty for bare host",
                  ),
                  value: form.read().docker_container.clone(),
                  on_value_change: move |v| {
                    form.write().docker_container = v;
                  },
                }
              }
            }

            div { class: "flex items-center justify-between gap-3 rounded-md border border-border bg-muted/30 p-3",
              div { class: "space-y-0.5",
                div { class: "text-xs font-medium text-foreground",
                  if is_en { "Bypass system proxy" } else { "绕过系统代理直连" }
                }
                div { class: "text-xs text-muted-foreground",
                  if is_en {
                    "Recommended for 127.0.0.1 SSH tunnels to avoid local proxy interception."
                  } else {
                    "连接 127.0.0.1 SSH 隧道时建议开启，避免被本地代理软件劫持。"
                  }
                }
              }
              Switch {
                size: SwitchSize::Sm,
                checked: form.read().bypass_proxy,
                on_checked_change: move |checked| {
                  form.write().bypass_proxy = checked;
                },
              }
            }

            div { class: "flex items-center justify-between gap-3 rounded-md border border-border bg-muted/30 p-3",
              div { class: "space-y-0.5",
                div { class: "text-xs font-medium text-foreground",
                  if is_en { "Auto-connect on launch" } else { "启动时自动连接" }
                }
                div { class: "text-xs text-muted-foreground",
                  if is_en {
                    "Automatically establish the WebSocket multiplex connection on startup when a token is set."
                  } else {
                    "下次打开应用且已配置 Token 时自动建立 WebSocket 多路复用。"
                  }
                }
              }
              Switch {
                size: SwitchSize::Sm,
                checked: form.read().auto_connect,
                on_checked_change: move |checked| {
                  form.write().auto_connect = checked;
                },
              }
            }
          }

          div { class: "flex flex-wrap items-center justify-end gap-2 pt-2",
            Button {
              variant: ButtonVariant::Outline,
              size: ButtonSize::Sm,
              r#type: "button",
              onclick: move |_| dialog_open.set(false),
              "{locale.t(CopyKey::CommonCancel)}"
            }
            Button {
              variant: ButtonVariant::Secondary,
              size: ButtonSize::Sm,
              r#type: "button",
              onclick: move |_| save_form(false),
              if is_en { "Save Only" } else { "仅保存" }
            }
            Button {
              variant: ButtonVariant::Primary,
              size: ButtonSize::Sm,
              r#type: "button",
              onclick: move |_| save_form(true),
              if is_en { "Save & Connect" } else { "保存并连接" }
            }
          }
        }
      }
    }
  }
}

fn format_ops_bytes(bytes: u64) -> String {
  const KIB: f64 = 1024.0;
  const MIB: f64 = KIB * 1024.0;
  const GIB: f64 = MIB * 1024.0;
  let b = bytes as f64;
  if b >= GIB {
    format!("{:.2} GiB", b / GIB)
  } else if b >= MIB {
    format!("{:.1} MiB", b / MIB)
  } else if b >= KIB {
    format!("{:.1} KiB", b / KIB)
  } else {
    format!("{bytes} B")
  }
}

fn format_ops_uptime(seconds: u64) -> String {
  let days = seconds / 86_400;
  let hours = (seconds % 86_400) / 3_600;
  let mins = (seconds % 3_600) / 60;
  if days > 0 {
    format!("{days}d {hours}h {mins}m")
  } else if hours > 0 {
    format!("{hours}h {mins}m")
  } else {
    format!("{mins}m {}s", seconds % 60)
  }
}

fn disk_usage_percent(disk: &OpsDiskStats) -> u8 {
  if disk.total_bytes == 0 {
    return 0;
  }
  let pct = ((disk.used_bytes as f64 / disk.total_bytes as f64) * 100.0).round();
  pct.clamp(0.0, 100.0) as u8
}

#[component]
fn OpsStatusPanel(connection_seq: u64) -> Element {
  let state = use_context::<AppState>();
  let locale = (state.locale)();
  let mut loading = use_signal(|| false);
  let mut status = use_signal(|| Option::<OpsStatusResponse>::None);
  let mut error = use_signal(|| Option::<String>::None);
  let mut refresh_nonce = use_signal(|| 0u64);

  use_effect(move || {
    let _seq = connection_seq;
    let _nonce = refresh_nonce();
    let Some(client) = state.client.read().clone() else {
      status.set(None);
      return;
    };
    loading.set(true);
    error.set(None);
    spawn(async move {
      match client.ops_status().await {
        Ok(data) => {
          status.set(Some(data));
          error.set(None);
        }
        Err(err) => {
          error.set(Some(err.to_string()));
        }
      }
      loading.set(false);
    });
  });

  let is_en = matches!(locale, Locale::EnUs);
  let current_status = status.read().clone();
  let current_error = error.read().clone();

  rsx! {
    Card { class: "shadow-none",
      CardHeader { class: "p-4 pb-2 sm:p-5 sm:pb-2",
        div { class: "flex flex-wrap items-center justify-between gap-2",
          div { class: "flex flex-wrap items-center gap-2",
            CardTitle { class: "text-base",
              if is_en { "Ops & Security Status" } else { "运维与安全状态" }
            }
            Badge {
              variant: BadgeVariant::Secondary,
              style: BadgeStyle::Soft,
              size: BadgeSize::Xs,
              pill: true,
              if is_en { "Read-only" } else { "只读" }
            }
          }
          Button {
            variant: ButtonVariant::Outline,
            size: ButtonSize::Xs,
            loading: loading(),
            onclick: move |_| {
              let next = refresh_nonce.peek().wrapping_add(1);
              refresh_nonce.set(next);
            },
            if is_en { "Refresh Ops" } else { "刷新运维状态" }
          }
        }
        CardDescription { class: "text-xs",
          if is_en {
            "Disk usage, latest backup verification, redacted device tokens, and recent auth audit entries via GET /api/ops/status."
          } else {
            "通过 GET /api/ops/status 实时查看数据/工作区磁盘、最近备份、脱敏设备 Token 与认证审计摘要（绝不暴露明文凭证）。"
          }
        }
      }
      CardContent { class: "p-4 pt-2 sm:p-5 sm:pt-2 space-y-4",
        if let Some(err) = current_error {
          Alert { variant: AlertVariant::Destructive, style: AlertStyle::Soft, class: "p-3",
            AlertTitle { class: "text-xs font-semibold",
              if is_en { "Failed to load ops status" } else { "运维状态加载失败" }
            }
            AlertDescription { class: "text-xs break-all", "{err}" }
          }
        }
        if let Some(data) = current_status {
          OpsStatusCardBody { status: data, locale }
        } else if loading() {
          div { class: "text-xs text-muted-foreground",
            if is_en { "Loading server ops status..." } else { "正在拉取服务端运维与安全快照..." }
          }
        } else {
          div { class: "text-xs text-muted-foreground",
            if is_en { "No ops snapshot available yet." } else { "暂未获取到运维状态快照。" }
          }
        }
      }
    }
  }
}

/// Pure presentational body for `GET /api/ops/status`, exported for SSR verification.
#[component]
pub fn OpsStatusCardBody(status: OpsStatusResponse, locale: Locale) -> Element {
  let is_en = matches!(locale, Locale::EnUs);
  let uptime = format_ops_uptime(status.server.uptime_seconds);
  let rss = format_ops_bytes(status.server.memory_rss_bytes);

  let render_disk = |label: &str, disk: &Option<OpsDiskStats>| -> Element {
    match disk {
      Some(d) => {
        let pct = disk_usage_percent(d);
        let used = format_ops_bytes(d.used_bytes);
        let total = format_ops_bytes(d.total_bytes);
        let avail = format_ops_bytes(d.available_bytes);
        let bar_cls = if pct >= 85 {
          "h-1.5 rounded-full bg-destructive"
        } else if pct >= 70 {
          "h-1.5 rounded-full bg-warning"
        } else {
          "h-1.5 rounded-full bg-primary"
        };
        let width_style = format!("width: {pct}%");
        rsx! {
          div { class: "rounded-md border border-border bg-muted/30 p-3 space-y-1.5",
            div { class: "flex items-center justify-between gap-2 text-xs",
              span { class: "font-medium text-foreground", "{label}" }
              span { class: "dsh-mono text-muted-foreground", "{pct}%" }
            }
            div { class: "h-1.5 w-full overflow-hidden rounded-full bg-muted",
              div { class: "{bar_cls}", style: "{width_style}" }
            }
            div { class: "flex flex-wrap items-center justify-between gap-1 text-[11px] text-muted-foreground dsh-mono",
              span { "{used} / {total}" }
              span {
                if is_en { "Free {avail}" } else { "可用 {avail}" }
              }
            }
            div { class: "text-[11px] text-muted-foreground dsh-mono truncate", "{d.path}" }
          }
        }
      }
      None => rsx! {
        div { class: "rounded-md border border-border bg-muted/30 p-3 text-xs text-muted-foreground",
          "{label}: N/A"
        }
      },
    }
  };

  rsx! {
    div { class: "space-y-4",
      // Runtime & storage summary grid
      div { class: "grid gap-3 sm:grid-cols-3",
        {render_disk(if is_en { "Data Disk" } else { "数据目录磁盘" }, &status.data_disk)}
        {render_disk(if is_en { "Workspaces Disk" } else { "工作区磁盘" }, &status.workspaces_disk)}
        div { class: "rounded-md border border-border bg-muted/30 p-3 space-y-1.5",
          div { class: "flex items-center justify-between gap-2 text-xs",
            span { class: "font-medium text-foreground",
              if is_en { "Latest Backup" } else { "最近备份" }
            }
            Badge {
              variant: if status.backups.latest.as_ref().is_some_and(|b| b.has_sha256) {
                BadgeVariant::Success
              } else {
                BadgeVariant::Secondary
              },
              style: BadgeStyle::Soft,
              size: BadgeSize::Xs,
              if status.backups.latest.as_ref().is_some_and(|b| b.has_sha256) {
                "SHA-256 ✓"
              } else if is_en {
                "{status.backups.count} archives"
              } else {
                "{status.backups.count} 份"
              }
            }
          }
          if let Some(latest) = &status.backups.latest {
            div { class: "text-xs text-foreground dsh-mono break-all", "{latest.filename}" }
            div { class: "text-[11px] text-muted-foreground dsh-mono",
              if is_en {
                "{format_ops_bytes(latest.size_bytes)} · {status.backups.count} archives total"
              } else {
                "{format_ops_bytes(latest.size_bytes)} · 共 {status.backups.count} 份归档"
              }
            }
          } else {
            div { class: "text-xs text-muted-foreground",
              if is_en { "No backup archive mounted yet." } else { "暂无已挂载的备份归档。" }
            }
          }
          div { class: "text-[11px] text-muted-foreground dsh-mono",
            "Node {status.server.node_version} · {status.server.platform}/{status.server.arch} · up {uptime} · RSS {rss}"
          }
        }
      }

      // Redacted device tokens table
      div { class: "space-y-2",
        div { class: "flex flex-wrap items-center justify-between gap-2",
          div { class: "flex items-center gap-2 text-xs font-semibold text-foreground",
            span {
              if is_en {
                "Device Tokens ({status.tokens.active} active / {status.tokens.revoked} revoked)"
              } else {
                "设备访问令牌（活跃 {status.tokens.active} / 已吊销 {status.tokens.revoked}）"
              }
            }
          }
          span { class: "text-[11px] text-muted-foreground",
            if is_en {
              "Write ops (add/rotate/revoke) are SSH-only via manage-tokens.sh"
            } else {
              "写操作（新增/轮换/吊销）仅限 SSH 执行 manage-tokens.sh"
            }
          }
        }
        div { class: "rounded-md border border-border overflow-hidden",
          for token in status.tokens.items.iter() {
            div {
              key: "{token.id}",
              class: "flex flex-wrap items-center justify-between gap-2 border-b border-border/60 last:border-b-0 px-3 py-2 text-xs",
              div { class: "flex flex-wrap items-center gap-2 min-w-0",
                code { class: "dsh-mono font-medium text-foreground", "{token.id}" }
                span { class: "text-muted-foreground truncate", "{token.label}" }
                if token.built_in {
                  Badge {
                    variant: BadgeVariant::Secondary,
                    style: BadgeStyle::Outline,
                    size: BadgeSize::Xs,
                    "env"
                  }
                }
              }
              div { class: "flex flex-wrap items-center gap-2 shrink-0",
                Badge {
                  variant: if token.status == "active" {
                    BadgeVariant::Success
                  } else {
                    BadgeVariant::Destructive
                  },
                  style: BadgeStyle::Soft,
                  size: BadgeSize::Xs,
                  "{token.status}"
                }
                if let Some(revoked_at) = &token.revoked_at {
                  span { class: "text-[11px] text-muted-foreground dsh-mono", "revoked {revoked_at}" }
                } else if let Some(created_at) = &token.created_at {
                  span { class: "text-[11px] text-muted-foreground dsh-mono", "{created_at}" }
                }
              }
            }
          }
        }
      }

      // Workstation Capabilities (LSP / Toolchains / Headless Browser / IM Bot)
      if let Some(caps) = &status.capabilities {
        div { class: "space-y-2 rounded-md border border-border bg-muted/20 p-3",
          div { class: "flex flex-wrap items-center justify-between gap-2 text-xs font-semibold text-foreground",
            span {
              if is_en { "Cloud Workstation Capabilities" } else { "云端开发工作站能力" }
            }
            span { class: "text-[11px] font-normal text-muted-foreground dsh-mono",
              "configure-im.sh · DSH_ENABLE_LSP / DSH_ENABLE_BROWSER"
            }
          }
          div { class: "flex flex-wrap items-center gap-1.5",
            Badge {
              variant: if caps.lsp.enabled { BadgeVariant::Success } else { BadgeVariant::Secondary },
              style: BadgeStyle::Soft,
              size: BadgeSize::Xs,
              if caps.lsp.enabled {
                if is_en { "LSP: Active (Rust / TS / Python)" } else { "LSP：已启用（Rust / TS / Python）" }
              } else if is_en {
                "LSP: Inactive"
              } else {
                "LSP：未启用"
              }
            }
            Badge {
              variant: if caps.browser_use.enabled {
                BadgeVariant::Success
              } else if caps.browser_use.chromium_available {
                BadgeVariant::Info
              } else {
                BadgeVariant::Secondary
              },
              style: BadgeStyle::Soft,
              size: BadgeSize::Xs,
              if caps.browser_use.enabled {
                if is_en { "Browser MCP: Active" } else { "无头浏览器：已启用" }
              } else if caps.browser_use.chromium_available {
                if is_en { "Chromium: Ready (Opt-in)" } else { "Chromium：已预装（按需开启）" }
              } else if is_en {
                "Chromium: Unavailable"
              } else {
                "Chromium：未安装"
              }
            }
            Badge {
              variant: if caps.im_connector.overlay_enabled { BadgeVariant::Success } else { BadgeVariant::Secondary },
              style: BadgeStyle::Soft,
              size: BadgeSize::Xs,
              if caps.im_connector.overlay_enabled {
                if is_en { "IM Bot Overlay: Active" } else { "IM 机器人叠加层：已启用" }
              } else if is_en {
                "IM Bot Overlay: Opt-in"
              } else {
                "IM 机器人：按需启用"
              }
            }
            if caps.toolchains.rustc && caps.toolchains.cargo {
              Badge { variant: BadgeVariant::Outline, style: BadgeStyle::Outline, size: BadgeSize::Xs, "Rust / Cargo" }
            }
            if caps.toolchains.typescript {
              Badge { variant: BadgeVariant::Outline, style: BadgeStyle::Outline, size: BadgeSize::Xs, "TypeScript" }
            }
            if caps.toolchains.python3 {
              Badge {
                variant: BadgeVariant::Outline,
                style: BadgeStyle::Outline,
                size: BadgeSize::Xs,
                if caps.toolchains.ruff { "Python / Ruff" } else { "Python 3" }
              }
            }
          }
        }
      }

      // Recent redacted auth audit entries
      div { class: "space-y-2",
        div { class: "flex items-center justify-between gap-2 text-xs font-semibold text-foreground",
          span {
            if is_en {
              "Recent Auth Audit ({status.audit.recent_count})"
            } else {
              "近期认证审计摘要（最近 {status.audit.recent_count} 条）"
            }
          }
          span { class: "text-[11px] font-normal text-muted-foreground dsh-mono",
            "{status.generated_at}"
          }
        }
        if status.audit.recent.is_empty() {
          div { class: "rounded-md border border-border bg-muted/20 px-3 py-2 text-xs text-muted-foreground",
            if is_en { "No recent audit records." } else { "暂无近期认证审计记录。" }
          }
        } else {
          div { class: "max-h-48 overflow-y-auto rounded-md border border-border divide-y divide-border/60",
            for (idx, item) in status.audit.recent.iter().enumerate() {
              div {
                key: "{idx}-{item.ts}-{item.event}",
                class: "flex flex-wrap items-center justify-between gap-2 px-3 py-1.5 text-[11px]",
                div { class: "flex flex-wrap items-center gap-2 min-w-0",
                  Badge {
                    variant: if item.outcome == "allow" || item.outcome == "ok" || item.outcome == "success" {
                      BadgeVariant::Success
                    } else {
                      BadgeVariant::Warning
                    },
                    style: BadgeStyle::Soft,
                    size: BadgeSize::Xs,
                    "{item.outcome}"
                  }
                  code { class: "dsh-mono text-foreground", "{item.event}" }
                  if let Some(tid) = &item.token_id {
                    span { class: "dsh-mono text-muted-foreground", "token={tid}" }
                  }
                  if let (Some(method), Some(path)) = (&item.method, &item.path) {
                    span { class: "dsh-mono text-muted-foreground truncate", "{method} {path}" }
                  }
                }
                span { class: "dsh-mono text-muted-foreground shrink-0", "{item.ts}" }
              }
            }
          }
        }
      }
    }
  }
}

/// Discovered online bridged Desktop nodes panel for Mobile / Web / cross-device one-tap takeover.
#[component]
pub fn OnlineBridgeNodesCard(
  nodes: Vec<BridgeNodeInfo>,
  active_bridge: Option<(String, String)>,
  on_connect_node: EventHandler<(String, String)>,
  on_return_cloud: EventHandler<()>,
) -> Element {
  let state = try_use_context::<AppState>();
  let locale = state.map(|s| (s.locale)()).unwrap_or(Locale::ZhCn);
  let is_en = locale == Locale::EnUs;

  rsx! {
    Card { class: "border-primary/40 shadow-none",
      CardHeader { class: "p-4 pb-2 sm:p-5 sm:pb-2",
        div { class: "flex flex-wrap items-center justify-between gap-2",
          div { class: "flex flex-wrap items-center gap-2",
            CardTitle { class: "text-base",
              {locale.pick("在线远程桌面节点", "Online Bridged Desktop Nodes")}
            }
            Badge { variant: BadgeVariant::Success, style: BadgeStyle::Soft, size: BadgeSize::Xs,
              if is_en { "{nodes.len()} online" } else { "{nodes.len()} 台在线" }
            }
          }
          if let Some((_, active_name)) = &active_bridge {
            div { class: "flex items-center gap-2",
              Badge { variant: BadgeVariant::Default, style: BadgeStyle::Solid, size: BadgeSize::Xs,
                if is_en { "Controlling: {active_name}" } else { "正在操控：{active_name}" }
              }
              Button {
                variant: ButtonVariant::Outline,
                size: ButtonSize::Xs,
                class: "whitespace-nowrap shrink-0",
                onclick: move |_| on_return_cloud.call(()),
                {locale.pick("返回云端服务器", "Return to Cloud Server")}
              }
            }
          }
        }
        CardDescription { class: "text-xs",
          {locale.pick(
            "以下桌面端已通过出站加密隧道接入当前中继服务器，一键切换即可在手机上操控电脑本地项目会话、审批工具与查看 Git Diff。",
            "Desktop workstations bridged via outbound encrypted tunnel to this relay. Tap to live-control local Mac/Linux sessions, approve tools, and inspect Git diffs.",
          )}
        }
      }
      CardContent { class: "p-4 pt-2 sm:p-5 sm:pt-2 space-y-2",
        for node in nodes.iter() {
          {
            let nid = node.node_id.clone();
            let display = if node.name.trim().is_empty() {
              node.node_id.clone()
            } else {
              node.name.clone()
            };
            let is_active = active_bridge
              .as_ref()
              .is_some_and(|(cur_id, _)| cur_id == &node.node_id);
            let nid_click = nid.clone();
            let name_click = display.clone();
            rsx! {
              div {
                key: "bridge-node-{nid}",
                class: "flex flex-col gap-2 rounded-md border border-border bg-card p-3 sm:flex-row sm:items-center sm:justify-between",
                div { class: "min-w-0 space-y-0.5",
                  div { class: "flex flex-wrap items-center gap-1.5",
                    Status { variant: StatusVariant::Success, size: StatusSize::Sm }
                    span { class: "text-sm font-semibold text-foreground", "{display}" }
                    Badge { variant: BadgeVariant::Outline, style: BadgeStyle::Outline, size: BadgeSize::Xs, class: "dsh-mono",
                      "{node.platform}"
                    }
                    span { class: "dsh-mono text-[11px] text-muted-foreground", "{nid}" }
                  }
                  if let Some(ws) = &node.workspace {
                    div { class: "truncate dsh-mono text-[11px] text-muted-foreground", "{ws}" }
                  }
                  if let Some(exp) = &node.expires_at {
                    div { class: "text-[10px] text-muted-foreground",
                      if is_en { "Expires: {exp}" } else { "自动断开：{exp}" }
                    }
                  }
                }
                div { class: "flex shrink-0 items-center gap-1.5",
                  if is_active {
                    Button {
                      variant: ButtonVariant::Outline,
                      size: ButtonSize::Xs,
                      class: "whitespace-nowrap shrink-0",
                      onclick: move |_| on_return_cloud.call(()),
                      {locale.pick("切回云端", "Return to Cloud")}
                    }
                  } else {
                    Button {
                      variant: ButtonVariant::Primary,
                      size: ButtonSize::Xs,
                      class: "whitespace-nowrap shrink-0",
                      onclick: move |_| on_connect_node.call((nid_click.clone(), name_click.clone())),
                      {locale.pick("远程接管", "Control Node")}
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
mod tests {
  use super::*;

  #[test]
  fn ops_format_helpers_cover_units_and_bounds() {
    assert_eq!(format_ops_bytes(512), "512 B");
    assert_eq!(format_ops_bytes(2048), "2.0 KiB");
    assert_eq!(format_ops_bytes(3 * 1024 * 1024), "3.0 MiB");
    assert_eq!(format_ops_bytes(2 * 1024 * 1024 * 1024), "2.00 GiB");
    assert_eq!(format_ops_uptime(45), "0m 45s");
    assert_eq!(format_ops_uptime(3_720), "1h 2m");
    assert_eq!(format_ops_uptime(90_060), "1d 1h 1m");
    let zero_disk = OpsDiskStats {
      path: "/var/lib/dsh".into(),
      total_bytes: 0,
      free_bytes: 0,
      available_bytes: 0,
      used_bytes: 0,
    };
    assert_eq!(disk_usage_percent(&zero_disk), 0);
  }
}
