//! Interactive Remote Terminals (`terminal/*`) and Background Jobs (`job/*`) workbench.

use std::rc::Rc;

use dioxus::prelude::*;
use dioxus_shadcn::{
  Alert, AlertDescription, AlertStyle, AlertVariant, Badge, BadgeSize, BadgeStyle, BadgeVariant,
  Button, ButtonSize, ButtonVariant, Card, CardContent, CardDescription, CardHeader, CardTitle,
  Empty, EmptyActions, EmptyDescription, EmptyHeader, EmptyTitle, Input, InputSize, NativeSelect,
  NativeSelectOption, NativeSelectSize, Spinner, SpinnerSize, Tabs, TabsContent, TabsList,
  TabsTrigger,
};
use dsh_client_rs::{
  ConnectionState, JobChunk, JobFollowFrame, JobView, TerminalCreateRequest, TerminalFrame,
  TerminalInput, TerminalShell, UplinkSender, WebTerminalInfo,
};
use uuid::Uuid;

use crate::clipboard;
use crate::i18n::{CopyKey, Locale};
use crate::state::{AppState, BannerKind, NavSection};
use crate::transcript::session_display_title;
use crate::vt_screen::{DEFAULT_TERM_COLS, DEFAULT_TERM_ROWS, VtScreen, encode_terminal_key};

const MAX_JOB_CHUNKS: usize = 800;

const TERMINAL_SIZE_PRESETS: [(&str, u16, u16); 4] = [
  ("80×24", 80, 24),
  ("100×30", 100, 30),
  ("120×36", 120, 36),
  ("160×44", 160, 44),
];

const MAX_TERMINAL_PASTE_BYTES: usize = 64 * 1024;

/// Estimate PTY `(cols, rows)` from the rendered terminal canvas pixel rectangle.
pub fn compute_fit_terminal_dims(width_px: f64, height_px: f64) -> (u16, u16) {
  if !width_px.is_finite() || !height_px.is_finite() || width_px <= 40.0 || height_px <= 40.0 {
    return (DEFAULT_TERM_COLS, DEFAULT_TERM_ROWS);
  }
  let inner_w = (width_px - 28.0).max(0.0);
  let inner_h = (height_px - 28.0).max(0.0);
  let cols = (inner_w / 7.25).floor().clamp(40.0, 240.0) as u16;
  let rows = (inner_h / 16.5).floor().clamp(12.0, 80.0) as u16;
  (cols, rows)
}

/// Normalize clipboard text for PTY injection (`\r\n`/`\n` -> `\r`, strip NUL, cap at 64 KiB).
pub fn normalize_terminal_paste(raw: &str) -> String {
  let mut out = String::with_capacity(raw.len().min(MAX_TERMINAL_PASTE_BYTES));
  let mut chars = raw.chars().peekable();
  while let Some(ch) = chars.next() {
    if ch == '\0' {
      continue;
    }
    let next = if ch == '\r' {
      if chars.peek() == Some(&'\n') {
        chars.next();
      }
      '\r'
    } else if ch == '\n' {
      '\r'
    } else {
      ch
    };
    if out.len() + next.len_utf8() > MAX_TERMINAL_PASTE_BYTES {
      break;
    }
    out.push(next);
  }
  out
}

fn job_badge_variant(status: &str) -> BadgeVariant {
  match status {
    "running" => BadgeVariant::Info,
    "stopping" => BadgeVariant::Warning,
    "completed" => BadgeVariant::Success,
    "killed" => BadgeVariant::Secondary,
    "failed" => BadgeVariant::Destructive,
    _ => BadgeVariant::Outline,
  }
}

fn terminal_badge_variant(state: &str) -> BadgeVariant {
  match state {
    "running" => BadgeVariant::Success,
    "exited" => BadgeVariant::Secondary,
    "failed" => BadgeVariant::Destructive,
    _ => BadgeVariant::Outline,
  }
}

/// Top-level Terminal & Background Jobs workbench mounted at `NavSection::Runtime`.
#[component]
pub fn RuntimeView() -> Element {
  let state = use_context::<AppState>();
  let locale = (state.locale)();
  let connected = state.client.read().is_some();
  let snap = state.snapshot.read().clone();

  let mut active_tab = use_signal(|| "terminals".to_string());
  let mut selected_session = use_signal(|| snap.active_session_id.clone());

  // Sync default selected session when active_session_id becomes available.
  if selected_session.read().is_none()
    && let Some(sid) = snap.active_session_id.clone()
  {
    selected_session.set(Some(sid));
  }

  if !connected {
    return rsx! {
      div { class: "mx-auto max-w-2xl p-6",
        Empty {
          EmptyHeader {
            EmptyTitle { "{locale.t(CopyKey::CommonNotConnected)}" }
            EmptyDescription {
              {locale.pick(
                "连接远端服务器后，即可在此打开交互式 PTY 终端并监控后台任务输出。",
                "Connect to a remote server to open interactive PTY terminals and monitor background job output.",
              )}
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

  let current_sid = selected_session.read().clone();

  rsx! {
    div { class: "mx-auto flex w-full max-w-6xl flex-col gap-5 p-4 sm:p-6",
      // Top header + Session selector
      div { class: "flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between",
        div { class: "space-y-1",
          h1 { class: "text-xl font-semibold tracking-tight text-foreground",
            "{locale.t(CopyKey::RuntimeHeading)}"
          }
          p { class: "text-sm text-muted-foreground",
            "{locale.t(CopyKey::RuntimeSubtitle)}"
          }
        }
        div { class: "flex items-center gap-2 sm:w-72",
          if !snap.sessions.is_empty() {
            NativeSelect {
              size: NativeSelectSize::Sm,
              "aria-label": locale.pick("选择会话作用域", "Select session scope"),
              on_value_change: move |sid: String| {
                selected_session.set(Some(sid.clone()));
                let mut s = state.snapshot;
                s.write().active_session_id = Some(sid);
              },
              for s in snap.sessions.iter() {
                NativeSelectOption {
                  key: "{s.session_id}",
                  value: s.session_id.clone(),
                  selected: current_sid.as_deref() == Some(s.session_id.as_str()),
                  "{session_display_title(s)}"
                }
              }
            }
          }
        }
      }

      if let Some(sid) = current_sid {
        Tabs {
          value: active_tab(),
          on_value_change: move |v| active_tab.set(v),
          div { class: "w-full dsh-tabs-scroll pb-0.5",
            TabsList { class: "inline-flex w-max min-w-full sm:min-w-0",
              TabsTrigger { value: "terminals",
                span { class: "whitespace-nowrap", "{locale.t(CopyKey::RuntimeTabTerminals)}" }
              }
              TabsTrigger { value: "jobs",
                span { class: "whitespace-nowrap", "{locale.t(CopyKey::RuntimeTabJobs)}" }
              }
            }
          }

          TabsContent { value: "terminals", class: "pt-3",
            TerminalPanel { session_id: sid.clone() }
          }

          TabsContent { value: "jobs", class: "pt-3",
            JobsPanel { session_id: sid }
          }
        }
      } else {
        Empty {
          EmptyHeader {
            EmptyTitle { {locale.pick("暂无可用会话", "No sessions available")} }
            EmptyDescription {
              {locale.pick(
                "终端与后台任务绑定到会话作用域，请先在「会话」页新建或打开一个会话。",
                "Terminals and background jobs are scoped to a session. Create or open a session in the Sessions page first.",
              )}
            }
          }
          EmptyActions {
            Button {
              size: ButtonSize::Sm,
              onclick: move |_| {
                let mut nav = state.nav;
                nav.set(NavSection::Chat);
              },
              {locale.pick("前往会话", "Go to Sessions")}
            }
          }
        }
      }
    }
  }
}

#[component]
fn TerminalPanel(session_id: String) -> Element {
  let state = use_context::<AppState>();
  let locale = try_use_context::<AppState>()
    .map(|s| (s.locale)())
    .unwrap_or(Locale::ZhCn);
  let conn_seq = (state.connection_seq)();

  let mut terminals = use_signal(Vec::<WebTerminalInfo>::new);
  let mut shells = use_signal(Vec::<TerminalShell>::new);
  let mut selected_shell = use_signal(String::new);
  let mut active_terminal_id = use_signal(|| None::<String>);
  let mut watch_seq = use_signal(|| 0u64);
  let mut attach_seq = use_signal(|| 0u64);

  let mut screen = use_signal(VtScreen::default);
  let mut term_dims = use_signal(|| (DEFAULT_TERM_COLS, DEFAULT_TERM_ROWS));
  let mut term_viewport = use_signal(|| None::<Rc<MountedData>>);
  let mut term_bottom_sentinel = use_signal(|| None::<Rc<MountedData>>);
  let mut term_pinned_bottom = use_signal(|| true);
  let mut term_output_tick = use_signal(|| 0u64);
  let mut writable = use_signal(|| true);
  let mut attached_info = use_signal(|| None::<WebTerminalInfo>);
  let mut uplink_sender = use_signal(|| None::<UplinkSender>);
  let write_seq = use_signal(|| 0u64);
  let mut cmd_input = use_signal(String::new);
  let mut busy = use_signal(|| false);
  let mut error_msg = use_signal(|| None::<String>);

  // Watch session terminal roster (`terminal/watch`) and load available shells (`terminal/shells`).
  use_effect(use_reactive((&session_id, &conn_seq), move |(sid, _cseq)| {
    let my_wseq = watch_seq.peek().wrapping_add(1);
    watch_seq.set(my_wseq);
    terminals.set(Vec::new());
    shells.set(Vec::new());
    active_terminal_id.set(None);
    error_msg.set(None);

    let Some(client) = state.client.peek().clone() else {
      return;
    };

    // Discover shells in parallel (best effort; default shell works even if omitted).
    {
      let client_s = client.clone();
      let sid_s = sid.clone();
      spawn(async move {
        if let Ok(found) = client_s.terminal_shells(sid_s).await
          && *watch_seq.peek() == my_wseq
        {
          if let Some(first) = found.first() {
            selected_shell.set(first.path.clone());
          }
          shells.set(found);
        }
      });
    }

    // Stream `terminal/watch` with automatic re-subscribe on reconnect.
    spawn(async move {
      let mut conn_rx = client.subscribe_connection_state();
      loop {
        if *watch_seq.peek() != my_wseq {
          return;
        }
        match client.watch_terminals(sid.clone()).await {
          Ok(mut stream) => {
            while let Some(item) = stream.next_item().await {
              if *watch_seq.peek() != my_wseq {
                return;
              }
              match item {
                Ok(list) => {
                  let current_sel = active_terminal_id.peek().clone();
                  let still_exists = current_sel
                    .as_deref()
                    .is_some_and(|id| list.iter().any(|t| t.id == id));
                  if !still_exists {
                    active_terminal_id.set(list.first().map(|t| t.id.clone()));
                  }
                  terminals.set(list);
                }
                Err(err) => {
                  if err.is_carrier_lost() {
                    break;
                  }
                  let loc = *state.locale.peek();
                  error_msg.set(Some(format!(
                    "{}{err}",
                    loc.pick("终端列表流中断：", "Terminal list stream interrupted: ")
                  )));
                  break;
                }
              }
            }
          }
          Err(err) => {
            if !err.is_carrier_lost() {
              let loc = *state.locale.peek();
              error_msg.set(Some(format!(
                "{}{err}",
                loc.pick("无法监听终端列表：", "Failed to watch terminal list: ")
              )));
              return;
            }
          }
        }
        loop {
          if *watch_seq.peek() != my_wseq {
            return;
          }
          if conn_rx.changed().await.is_err() {
            return;
          }
          match &*conn_rx.borrow() {
            ConnectionState::Connected { .. } => break,
            ConnectionState::Closed => return,
            _ => {}
          }
        }
      }
    });
  }));

  let selected_tid = active_terminal_id.read().clone();

  // Attach bidirectionally (`terminal/attach`) whenever active terminal changes.
  use_effect(use_reactive(
    (&session_id, &selected_tid, &conn_seq),
    move |(sid, maybe_tid, _cseq)| {
      let my_aseq = attach_seq.peek().wrapping_add(1);
      attach_seq.set(my_aseq);
      uplink_sender.set(None);
      attached_info.set(None);
      {
        let mut ws = write_seq;
        ws.set(0);
      }
      screen.write().clear();

      let Some(tid) = maybe_tid else {
        return;
      };
      let Some(client) = state.client.peek().clone() else {
        return;
      };

      spawn(async move {
        match client.attach_terminal(sid, tid).await {
          Ok((mut stream, uplink)) => {
            if *attach_seq.peek() != my_aseq {
              return;
            }
            uplink_sender.set(Some(uplink));
            error_msg.set(None);
            while let Some(item) = stream.next_item().await {
              if *attach_seq.peek() != my_aseq {
                return;
              }
              match item {
                Ok(TerminalFrame::Snapshot {
                  screen: initial,
                  info,
                  writable: is_writable,
                  ..
                }) => {
                  term_dims.set((info.cols, info.rows));
                  {
                    let mut sc = screen.write();
                    sc.resize(info.cols, info.rows);
                    sc.reset_with(&initial);
                  }
                  attached_info.set(Some(info));
                  writable.set(is_writable);
                  term_pinned_bottom.set(true);
                  let next = term_output_tick.peek().wrapping_add(1);
                  term_output_tick.set(next);
                }
                Ok(TerminalFrame::Output { data, .. }) => {
                  screen.write().push_chunk(&data);
                  let next = term_output_tick.peek().wrapping_add(1);
                  term_output_tick.set(next);
                }
                Ok(TerminalFrame::State {
                  info,
                  writable: is_writable,
                }) => {
                  term_dims.set((info.cols, info.rows));
                  screen.write().resize(info.cols, info.rows);
                  attached_info.set(Some(info));
                  writable.set(is_writable);
                }
                Ok(TerminalFrame::Ack {
                  refusal: Some(reason),
                  ..
                }) => {
                  let loc = *state.locale.peek();
                  error_msg.set(Some(format!(
                    "{}{reason}",
                    loc.pick("终端输入被拒绝：", "Terminal input rejected: ")
                  )));
                }
                Ok(TerminalFrame::Ack { refusal: None, .. }) => {}
                Err(err) => {
                  if !err.is_carrier_lost() {
                    let loc = *state.locale.peek();
                    error_msg.set(Some(format!(
                      "{}{err}",
                      loc.pick("终端流错误：", "Terminal stream error: ")
                    )));
                  }
                  break;
                }
              }
            }
            if *attach_seq.peek() == my_aseq {
              uplink_sender.set(None);
            }
          }
          Err(err) => {
            if *attach_seq.peek() == my_aseq {
              let loc = *state.locale.peek();
              error_msg.set(Some(format!(
                "{}{err}",
                loc.pick("附加终端失败：", "Failed to attach terminal: ")
              )));
            }
          }
        }
      });
    },
  ));

  let send_terminal_bytes = move |data: String| {
    let mut err_sig = error_msg;
    let mut seq_sig = write_seq;
    let loc = *state.locale.peek();
    let Some(sender) = uplink_sender.peek().clone() else {
      err_sig.set(Some(
        loc
          .pick("终端尚未附着，无法发送输入", "Terminal is not attached; cannot send input")
          .to_string(),
      ));
      return;
    };
    let next_seq = seq_sig.peek().saturating_add(1);
    seq_sig.set(next_seq);
    let msg = TerminalInput::Write {
      sequence: next_seq,
      data,
      typed: Some(true),
    };
    if let Err(err) = sender.send(&msg) {
      err_sig.set(Some(format!(
        "{}{err}",
        loc.pick("写入终端失败：", "Failed to write to terminal: ")
      )));
    }
  };

  let send_terminal_resize = move |cols: u16, rows: u16| {
    let mut err_sig = error_msg;
    let mut seq_sig = write_seq;
    let mut dims_sig = term_dims;
    let mut sc_sig = screen;
    dims_sig.set((cols, rows));
    sc_sig.write().resize(cols, rows);
    let Some(sender) = uplink_sender.peek().clone() else {
      return;
    };
    let next_seq = seq_sig.peek().saturating_add(1);
    seq_sig.set(next_seq);
    let msg = TerminalInput::Resize {
      sequence: next_seq,
      cols,
      rows,
    };
    if let Err(err) = sender.send(&msg) {
      let loc = *state.locale.peek();
      err_sig.set(Some(format!(
        "{}{err}",
        loc.pick("同步终端尺寸失败：", "Failed to resize terminal: ")
      )));
    }
  };

  let submit_command = move || {
    let mut cmd_sig = cmd_input;
    let line = cmd_sig.read().clone();
    cmd_sig.set(String::new());
    send_terminal_bytes(format!("{line}\r"));
  };

  let fit_terminal_to_viewport = move || {
    if let Some(el) = term_viewport.peek().clone() {
      spawn(async move {
        if let Ok(rect) = el.get_client_rect().await {
          let (cols, rows) = compute_fit_terminal_dims(rect.size.width, rect.size.height);
          if *term_dims.peek() != (cols, rows) {
            send_terminal_resize(cols, rows);
          }
        }
      });
    }
  };

  let paste_clipboard_to_terminal = move || {
    spawn(async move {
      match clipboard::read_text().await {
        Ok(raw) => {
          let normalized = normalize_terminal_paste(&raw);
          if !normalized.is_empty() {
            send_terminal_bytes(normalized);
          }
        }
        Err(err) => {
          let loc = *state.locale.peek();
          state.notify(
            BannerKind::Error,
            format!("{}{err}", loc.pick("粘贴到终端失败：", "Failed to paste into terminal: ")),
          );
        }
      }
    });
  };

  // Auto-scroll terminal viewport to bottom when new output arrives while pinned.
  use_effect(move || {
    let _tick = term_output_tick();
    if !*term_pinned_bottom.peek() {
      return;
    }
    if let Some(sentinel) = term_bottom_sentinel.peek().clone() {
      spawn(async move {
        let _ = sentinel
          .scroll_to_with_options(ScrollToOptions {
            behavior: ScrollBehavior::Instant,
            vertical: ScrollLogicalPosition::End,
            horizontal: ScrollLogicalPosition::Nearest,
          })
          .await;
      });
    }
  });

  let sid_create = session_id.clone();
  let sid_close = session_id.clone();
  let list = terminals.read().clone();
  let current_info = attached_info.read().clone();
  let is_attached = uplink_sender.read().is_some();

  rsx! {
    div { class: "grid gap-4 lg:grid-cols-12",
      // Left terminal list + create controls
      div { class: "lg:col-span-4 space-y-3",
        Card { class: "shadow-none",
          CardHeader { class: "p-4 pb-2",
            CardTitle { class: "text-sm",
              "{locale.pick(\"会话终端\", \"Session Terminals\")} ({list.len()})"
            }
            CardDescription { class: "text-xs",
              {locale.pick(
                "与当前会话共享工作目录的远端 PTY。",
                "Remote PTY sharing the active session's working directory.",
              )}
            }
          }
          CardContent { class: "p-4 pt-2 space-y-3",
            div { class: "flex items-center gap-2",
              if !shells.read().is_empty() {
                div { class: "flex-1",
                  NativeSelect {
                    size: NativeSelectSize::Sm,
                    "aria-label": locale.pick("选择 Shell", "Select shell"),
                    on_value_change: move |p: String| selected_shell.set(p),
                    for sh in shells.read().iter() {
                      NativeSelectOption {
                        key: "{sh.path}",
                        value: sh.path.clone(),
                        selected: selected_shell() == sh.path,
                        "{sh.name}"
                      }
                    }
                  }
                }
              }
              Button {
                variant: ButtonVariant::Primary,
                size: ButtonSize::Sm,
                class: "whitespace-nowrap shrink-0",
                loading: busy(),
                onclick: move |_| {
                  let sid = sid_create.clone();
                  let shell_path = {
                    let s = selected_shell.read().trim().to_string();
                    (!s.is_empty()).then_some(s)
                  };
                  busy.set(true);
                  error_msg.set(None);
                  spawn(async move {
                    if let Some(client) = state.client.peek().clone() {
                      let loc = *state.locale.peek();
                      let tid = format!("term-{}", &Uuid::new_v4().simple().to_string()[..12]);
                      let (create_cols, create_rows) = *term_dims.peek();
                      let req = TerminalCreateRequest {
                        shell_path,
                        id: tid,
                        cols: create_cols,
                        rows: create_rows,
                      };
                      match client.create_terminal(sid, req).await {
                        Ok(info) => {
                          active_terminal_id.set(Some(info.id.clone()));
                          state.notify(
                            BannerKind::Success,
                            format!("{}{}", loc.pick("已创建远端终端 ", "Created remote terminal "), info.title),
                          );
                        }
                        Err(err) => {
                          error_msg.set(Some(format!(
                            "{}{err}",
                            loc.pick("创建终端失败：", "Failed to create terminal: ")
                          )));
                        }
                      }
                    }
                    busy.set(false);
                  });
                },
                "{locale.t(CopyKey::RuntimeNewTerminal)}"
              }
            }

            if list.is_empty() {
              div { class: "rounded-md border border-dashed border-border p-4 text-center text-xs text-muted-foreground",
                {locale.pick(
                  "当前会话尚未创建交互终端，点击「+ 新建终端」即可在远端开启 Shell。",
                  "No interactive terminals in this session yet. Click \"+ New Terminal\" to open a remote shell.",
                )}
              }
            } else {
              div { class: "space-y-1.5",
                for term in list.iter() {
                  {
                    let tid = term.id.clone();
                    let is_sel = selected_tid.as_deref() == Some(term.id.as_str());
                    let cls = if is_sel {
                      "flex w-full items-center justify-between gap-2 rounded-md border border-primary/50 bg-accent px-2.5 py-2 text-left text-xs"
                    } else {
                      "flex w-full items-center justify-between gap-2 rounded-md border border-border bg-card px-2.5 py-2 text-left text-xs hover:bg-accent/50 transition-colors"
                    };
                    rsx! {
                      button {
                        key: "{term.id}",
                        r#type: "button",
                        class: "{cls}",
                        onclick: move |_| active_terminal_id.set(Some(tid.clone())),
                        div { class: "min-w-0 space-y-0.5",
                          div { class: "truncate font-medium text-foreground", "{term.title}" }
                          div { class: "truncate dsh-mono text-[10px] text-muted-foreground",
                            "{term.cwd} · {term.cols}x{term.rows}"
                          }
                        }
                        Badge {
                          variant: terminal_badge_variant(&term.state),
                          style: BadgeStyle::Soft,
                          size: BadgeSize::Xs,
                          "{term.state}"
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

      // Right terminal viewport + interactive command bar
      div { class: "lg:col-span-8 space-y-3",
        if let Some(err) = error_msg.read().clone() {
          Alert { variant: AlertVariant::Destructive, style: AlertStyle::Soft, class: "p-3",
            AlertDescription { class: "text-xs", "{err}" }
          }
        }

        Card { class: "shadow-none overflow-hidden",
          CardHeader { class: "p-3 sm:p-4 border-b border-border",
            div { class: "flex flex-wrap items-center justify-between gap-2",
              div { class: "min-w-0 flex items-center gap-2",
                if let Some(info) = &current_info {
                  span { class: "truncate text-sm font-semibold text-foreground", "{info.title}" }
                  Badge {
                    variant: terminal_badge_variant(&info.state),
                    style: BadgeStyle::Soft,
                    size: BadgeSize::Xs,
                    "{info.state}"
                  }
                  Badge { variant: BadgeVariant::Outline, style: BadgeStyle::Outline, size: BadgeSize::Xs,
                    if writable() {
                      {locale.pick("可写", "Writable")}
                    } else {
                      "{locale.pick(\"只读\", \"Read-only\")} ({info.control})"
                    }
                  }
                } else {
                  span { class: "text-sm font-semibold text-muted-foreground",
                    {locale.pick("未选择终端", "No terminal selected")}
                  }
                }
              }
              if let Some(tid) = selected_tid.clone() {
                {
                  let (cur_cols, cur_rows) = term_dims();
                  let size_key = format!("{cur_cols}x{cur_rows}");
                  rsx! {
                    div { class: "flex flex-wrap items-center gap-1.5",
                      div { class: "w-24",
                        NativeSelect {
                          size: NativeSelectSize::Sm,
                          "aria-label": locale.pick("终端尺寸", "Terminal size"),
                          on_value_change: move |val: String| {
                            if let Some((c_s, r_s)) = val.split_once('x')
                              && let (Ok(c), Ok(r)) = (c_s.parse::<u16>(), r_s.parse::<u16>())
                            {
                              send_terminal_resize(c, r);
                            }
                          },
                          for (label, cols, rows) in TERMINAL_SIZE_PRESETS.iter() {
                            {
                              let opt = format!("{cols}x{rows}");
                              rsx! {
                                NativeSelectOption {
                                  key: "{opt}",
                                  value: opt.clone(),
                                  selected: size_key == opt,
                                  "{label}"
                                }
                              }
                            }
                          }
                        }
                      }
                      Button {
                        variant: ButtonVariant::Outline,
                        size: ButtonSize::Xs,
                        class: "whitespace-nowrap shrink-0",
                        disabled: !is_attached,
                        title: locale.pick(
                          "根据当前终端窗口尺寸自动同步 PTY 行列数",
                          "Fit PTY columns and rows to the current terminal viewport",
                        ),
                        onclick: move |_| fit_terminal_to_viewport(),
                        {locale.pick("适配窗口", "Fit")}
                      }
                      Button {
                        variant: ButtonVariant::Outline,
                        size: ButtonSize::Xs,
                        class: "whitespace-nowrap shrink-0",
                        disabled: !is_attached || !writable(),
                        title: locale.pick(
                          "将系统剪贴板文本粘贴到远端 PTY（也可在终端画布按 ⌘V）",
                          "Paste clipboard text into the remote PTY (or press ⌘V / Ctrl+Shift+V in the canvas)",
                        ),
                        onclick: move |_| paste_clipboard_to_terminal(),
                        {locale.pick("粘贴", "Paste")}
                      }
                      Button {
                        variant: ButtonVariant::Outline,
                        size: ButtonSize::Xs,
                        class: "whitespace-nowrap shrink-0",
                        disabled: !is_attached || !writable(),
                        onclick: move |_| send_terminal_bytes("\x03".to_string()),
                        "Ctrl+C"
                      }
                      Button {
                        variant: ButtonVariant::Outline,
                        size: ButtonSize::Xs,
                        class: "whitespace-nowrap shrink-0",
                        disabled: !is_attached || !writable(),
                        onclick: move |_| send_terminal_bytes("\x04".to_string()),
                        "Ctrl+D"
                      }
                      Button {
                        variant: ButtonVariant::Outline,
                        size: ButtonSize::Xs,
                        class: "whitespace-nowrap shrink-0",
                        disabled: !is_attached || !writable(),
                        onclick: move |_| send_terminal_bytes("\t".to_string()),
                        "Tab"
                      }
                      Button {
                        variant: ButtonVariant::Outline,
                        size: ButtonSize::Xs,
                        disabled: !is_attached || !writable(),
                        onclick: move |_| send_terminal_bytes("\x1b[A".to_string()),
                        "↑"
                      }
                      Button {
                        variant: ButtonVariant::Outline,
                        size: ButtonSize::Xs,
                        disabled: !is_attached || !writable(),
                        onclick: move |_| send_terminal_bytes("\x1b[B".to_string()),
                        "↓"
                      }
                      Button {
                        variant: ButtonVariant::Ghost,
                        size: ButtonSize::Xs,
                        class: "whitespace-nowrap shrink-0",
                        onclick: move |_| {
                          let text = screen.read().plain_text();
                          if !text.is_empty() {
                            spawn(async move {
                              let loc = *state.locale.peek();
                              match clipboard::copy_text(text).await {
                                Ok(()) => state.notify(
                                  BannerKind::Success,
                                  loc.pick("已复制终端文本", "Copied terminal output"),
                                ),
                                Err(err) => state.notify(
                                  BannerKind::Error,
                                  format!("{}{err}", loc.pick("复制失败：", "Copy failed: ")),
                                ),
                              }
                            });
                          }
                        },
                        {locale.pick("复制", "Copy")}
                      }
                      Button {
                        variant: ButtonVariant::Ghost,
                        size: ButtonSize::Xs,
                        class: "whitespace-nowrap shrink-0",
                        onclick: move |_| screen.write().clear(),
                        {locale.pick("清屏", "Clear")}
                      }
                      Button {
                        variant: ButtonVariant::Destructive,
                        size: ButtonSize::Xs,
                        class: "whitespace-nowrap shrink-0",
                        onclick: move |_| {
                          let sid = sid_close.clone();
                          let id = tid.clone();
                          spawn(async move {
                            if let Some(client) = state.client.peek().clone() {
                              let loc = *state.locale.peek();
                              match client.close_terminal(sid, id).await {
                                Ok(()) => state.notify(
                                  BannerKind::Info,
                                  loc.pick("已关闭远端终端", "Closed remote terminal"),
                                ),
                                Err(err) => error_msg.set(Some(format!(
                                  "{}{err}",
                                  loc.pick("关闭终端失败：", "Failed to close terminal: ")
                                ))),
                              }
                            }
                          });
                        },
                        {locale.pick("关闭终端", "Close")}
                      }
                    }
                  }
                }
              }
            }
          }
          CardContent { class: "p-0",
            {
              let sc = screen.read();
              let is_empty = sc.is_empty();
              let alt_mode = sc.in_alt_screen();
              let osc_title = sc.title().map(str::to_string);
              let lines = sc.rendered_lines(is_attached);
              rsx! {
                div { class: "flex items-center justify-between border-b border-border/50 bg-[#0d1117] px-3 py-1 text-[10px] text-[#8b949e]",
                  span {
                    if let Some(t) = osc_title {
                      "ANSI VT100 · {t}"
                    } else {
                      {locale.pick(
                        "ANSI VT100 · 点击下方画布直接实时输入（Ctrl+C / Tab / 方向键）",
                        "ANSI VT100 · Click canvas below to type live (Ctrl+C / Tab / Arrow keys)",
                      )}
                    }
                  }
                  div { class: "flex items-center gap-2 dsh-mono",
                    if alt_mode {
                      span { class: "rounded bg-sky-500/20 px-1.5 py-0.5 text-sky-300", "ALT-SCREEN" }
                    }
                    span { "{sc.cols()}×{sc.rows()}" }
                  }
                }
                div {
                  tabindex: "0",
                  role: "textbox",
                  "aria-label": locale.pick("交互式 ANSI 虚拟终端", "Interactive ANSI virtual terminal"),
                  class: "h-80 sm:h-[26rem] overflow-auto bg-[#0B0F17] p-3.5 text-xs leading-snug text-[#E6EDF3] dsh-mono outline-none focus:ring-2 focus:ring-primary/60 focus:ring-inset select-text",
                  onmounted: move |evt: MountedEvent| {
                    term_viewport.set(Some(evt.data()));
                    if is_attached {
                      fit_terminal_to_viewport();
                    }
                  },
                  onscroll: move |_| {
                    if let Some(el) = term_viewport.peek().clone() {
                      spawn(async move {
                        if let (Ok(offset), Ok(rect), Ok(size)) = (
                          el.get_scroll_offset().await,
                          el.get_client_rect().await,
                          el.get_scroll_size().await,
                        ) {
                          let near = crate::views::chat::is_near_bottom(
                            offset.y,
                            rect.size.height,
                            size.height,
                            40.0,
                          );
                          if *term_pinned_bottom.peek() != near {
                            term_pinned_bottom.set(near);
                          }
                        }
                      });
                    }
                  },
                  onpaste: move |evt: ClipboardEvent| {
                    if !is_attached || !writable() {
                      return;
                    }
                    evt.prevent_default();
                    paste_clipboard_to_terminal();
                  },
                  onkeydown: move |evt: KeyboardEvent| {
                    if !is_attached || !writable() {
                      return;
                    }
                    let is_paste = matches!(&evt.key(), Key::Character(c) if c.eq_ignore_ascii_case("v"))
                      && (evt.modifiers().meta()
                        || (evt.modifiers().ctrl() && evt.modifiers().shift()));
                    if is_paste {
                      evt.prevent_default();
                      paste_clipboard_to_terminal();
                      return;
                    }
                    if let Some(seq) = encode_terminal_key(&evt.key(), evt.modifiers()) {
                      evt.prevent_default();
                      send_terminal_bytes(seq);
                    }
                  },
                  if is_empty {
                    div { class: "text-[#8b949e]",
                      if is_attached {
                        {locale.pick(
                          "(已连接 PTY，等待输出或在终端画布 / 下方输入栏键入命令...)",
                          "(PTY connected. Waiting for output — type in the canvas or command bar below...)",
                        )}
                      } else {
                        {locale.pick(
                          "(请在左侧新建或选择一个远端终端)",
                          "(Create or select a remote terminal on the left)",
                        )}
                      }
                    }
                  } else {
                    for (line_idx, line) in lines.iter().enumerate() {
                      div {
                        key: "{line_idx}",
                        class: "min-h-[1.25em] whitespace-pre",
                        if line.runs.is_empty() {
                          " "
                        } else {
                          for (run_idx, run) in line.runs.iter().enumerate() {
                            {
                              let css = run.style.to_inline_css(run.is_cursor);
                              rsx! {
                                span {
                                  key: "{run_idx}",
                                  style: "{css}",
                                  "{run.text}"
                                }
                              }
                            }
                          }
                        }
                      }
                    }
                  }
                  div {
                    class: "h-px w-full",
                    "aria-hidden": "true",
                    onmounted: move |evt: MountedEvent| {
                      term_bottom_sentinel.set(Some(evt.data()));
                    },
                  }
                }
              }
            }

            div { class: "flex items-center gap-2 border-t border-border bg-card p-3",
              Input {
                size: InputSize::Sm,
                class: "dsh-mono flex-1",
                placeholder: locale.pick(
                  "输入 Shell 命令并按 Enter 发送到远端 PTY...",
                  "Enter a shell command and press Enter to send to remote PTY...",
                ),
                disabled: !is_attached || !writable(),
                value: cmd_input(),
                on_value_change: move |v: String| cmd_input.set(v),
                onkeydown: move |evt: KeyboardEvent| {
                  if evt.key() == Key::Enter {
                    evt.prevent_default();
                    submit_command();
                  }
                },
              }
              Button {
                variant: ButtonVariant::Primary,
                size: ButtonSize::Sm,
                class: "whitespace-nowrap shrink-0",
                disabled: !is_attached || !writable(),
                onclick: move |_| submit_command(),
                {locale.pick("执行", "Run")}
              }
            }
          }
        }
      }
    }
  }
}

#[component]
fn JobsPanel(session_id: String) -> Element {
  let state = use_context::<AppState>();
  let locale = try_use_context::<AppState>()
    .map(|s| (s.locale)())
    .unwrap_or(Locale::ZhCn);
  let conn_seq = (state.connection_seq)();

  let mut jobs = use_signal(Vec::<JobView>::new);
  let mut selected_job_id = use_signal(|| None::<String>);
  let mut job_chunks = use_signal(Vec::<JobChunk>::new);
  let mut lossy = use_signal(|| false);
  let mut list_seq = use_signal(|| 0u64);
  let mut follow_seq = use_signal(|| 0u64);
  let mut error_msg = use_signal(|| None::<String>);

  // Subscribe to `job/list` stream for the active session.
  use_effect(use_reactive((&session_id, &conn_seq), move |(sid, _cseq)| {
    let my_lseq = list_seq.peek().wrapping_add(1);
    list_seq.set(my_lseq);
    jobs.set(Vec::new());
    selected_job_id.set(None);
    error_msg.set(None);

    let Some(client) = state.client.peek().clone() else {
      return;
    };

    spawn(async move {
      let mut conn_rx = client.subscribe_connection_state();
      loop {
        if *list_seq.peek() != my_lseq {
          return;
        }
        match client.list_jobs(sid.clone()).await {
          Ok(mut stream) => {
            while let Some(item) = stream.next_item().await {
              if *list_seq.peek() != my_lseq {
                return;
              }
              match item {
                Ok(frame) => {
                  let cur = selected_job_id.peek().clone();
                  let kept = cur
                    .as_deref()
                    .is_some_and(|id| frame.jobs.iter().any(|j| j.id == id));
                  if !kept {
                    selected_job_id.set(frame.jobs.first().map(|j| j.id.clone()));
                  }
                  jobs.set(frame.jobs);
                }
                Err(err) => {
                  if err.is_carrier_lost() {
                    break;
                  }
                  let loc = *state.locale.peek();
                  error_msg.set(Some(format!(
                    "{}{err}",
                    loc.pick("后台任务流中断：", "Background jobs stream interrupted: ")
                  )));
                  break;
                }
              }
            }
          }
          Err(err) => {
            if !err.is_carrier_lost() {
              let loc = *state.locale.peek();
              error_msg.set(Some(format!(
                "{}{err}",
                loc.pick("无法订阅后台任务：", "Failed to subscribe to background jobs: ")
              )));
              return;
            }
          }
        }
        loop {
          if *list_seq.peek() != my_lseq {
            return;
          }
          if conn_rx.changed().await.is_err() {
            return;
          }
          match &*conn_rx.borrow() {
            ConnectionState::Connected { .. } => break,
            ConnectionState::Closed => return,
            _ => {}
          }
        }
      }
    });
  }));

  let active_jid = selected_job_id.read().clone();

  // Follow selected job output via `job/follow`.
  use_effect(use_reactive(
    (&session_id, &active_jid, &conn_seq),
    move |(sid, maybe_jid, _cseq)| {
      let my_fseq = follow_seq.peek().wrapping_add(1);
      follow_seq.set(my_fseq);
      job_chunks.set(Vec::new());
      lossy.set(false);

      let Some(jid) = maybe_jid else {
        return;
      };
      let Some(client) = state.client.peek().clone() else {
        return;
      };

      spawn(async move {
        match client.follow_job(jid, Some(sid), None).await {
          Ok(mut stream) => {
            while let Some(item) = stream.next_item().await {
              if *follow_seq.peek() != my_fseq {
                return;
              }
              match item {
                Ok(JobFollowFrame::Opened { .. }) => {}
                Ok(JobFollowFrame::Output {
                  chunks,
                  lossy: is_lossy,
                  ..
                }) => {
                  if is_lossy == Some(true) {
                    lossy.set(true);
                  }
                  let mut buf = job_chunks.write();
                  buf.extend(chunks);
                  if buf.len() > MAX_JOB_CHUNKS {
                    let overflow = buf.len() - MAX_JOB_CHUNKS;
                    buf.drain(0..overflow);
                  }
                }
                Ok(JobFollowFrame::Status { job }) => {
                  let mut rows = jobs.write();
                  if let Some(existing) = rows.iter_mut().find(|r| r.id == job.id) {
                    *existing = job;
                  }
                }
                Err(err) => {
                  if !err.is_carrier_lost() {
                    let loc = *state.locale.peek();
                    error_msg.set(Some(format!(
                      "{}{err}",
                      loc.pick("读取任务日志失败：", "Failed to read job output: ")
                    )));
                  }
                  break;
                }
              }
            }
          }
          Err(err) => {
            if *follow_seq.peek() == my_fseq {
              let loc = *state.locale.peek();
              error_msg.set(Some(format!(
                "{}{err}",
                loc.pick("无法跟踪任务日志：", "Failed to follow job output: ")
              )));
            }
          }
        }
      });
    },
  ));

  let job_list = jobs.read().clone();
  let selected_job = active_jid
    .as_deref()
    .and_then(|id| job_list.iter().find(|j| j.id == id))
    .cloned();
  let sid_kill = session_id.clone();

  rsx! {
    div { class: "grid gap-4 lg:grid-cols-12",
      div { class: "lg:col-span-5 space-y-2",
        if job_list.is_empty() {
          Empty {
            EmptyHeader {
              EmptyTitle { {locale.pick("当前会话暂无后台任务", "No background jobs in this session")} }
              EmptyDescription {
                {locale.pick(
                  "当 Agent 启动后台 shell 命令或长时间作业时，会自动实时同步到此列表。",
                  "Background shell commands and long-running jobs started by the Agent appear here live.",
                )}
              }
            }
          }
        } else {
          for job in job_list.iter() {
            {
              let jid = job.id.clone();
              let jid_kill = job.id.clone();
              let sid_k = sid_kill.clone();
              let is_sel = active_jid.as_deref() == Some(job.id.as_str());
              let can_kill = job.status == "running" || job.status == "stopping";
              let border_cls = if is_sel {
                "border-primary/50 shadow-none"
              } else {
                "shadow-none"
              };
              rsx! {
                Card { key: "{job.id}", class: "{border_cls}",
                  CardContent { class: "p-3 space-y-2",
                    div { class: "flex items-start justify-between gap-2",
                      button {
                        r#type: "button",
                        class: "min-w-0 flex-1 text-left space-y-1",
                        onclick: move |_| selected_job_id.set(Some(jid.clone())),
                        div { class: "flex flex-wrap items-center gap-1.5",
                          if job.status == "running" {
                            Spinner { size: SpinnerSize::Sm, class: "text-primary" }
                          }
                          Badge {
                            variant: job_badge_variant(&job.status),
                            style: BadgeStyle::Soft,
                            size: BadgeSize::Xs,
                            "{job.status}"
                          }
                          Badge { variant: BadgeVariant::Outline, style: BadgeStyle::Outline, size: BadgeSize::Xs,
                            "{job.kind}"
                          }
                          span { class: "truncate dsh-mono text-[11px] text-muted-foreground", "{job.id}" }
                        }
                        div { class: "truncate text-xs font-medium text-foreground dsh-mono", "{job.label}" }
                        if let Some(prog) = &job.progress {
                          div { class: "text-[11px] text-muted-foreground", "{prog}" }
                        }
                        if let Some(detail) = &job.detail {
                          div { class: "text-[11px] text-muted-foreground", "{detail}" }
                        }
                      }
                      if can_kill {
                        Button {
                          variant: ButtonVariant::Destructive,
                          size: ButtonSize::Xs,
                          class: "whitespace-nowrap shrink-0",
                          onclick: move |_| {
                            let s = sid_k.clone();
                            let id = jid_kill.clone();
                            spawn(async move {
                              if let Some(client) = state.client.peek().clone() {
                                let loc = *state.locale.peek();
                                match client.kill_job(s, id).await {
                                  Ok(res) => state.notify(
                                    BannerKind::Info,
                                    format!("{}{}", loc.pick("终止任务：", "Kill job: "), res.outcome),
                                  ),
                                  Err(err) => error_msg.set(Some(format!(
                                    "{}{err}",
                                    loc.pick("终止任务失败：", "Failed to kill job: ")
                                  ))),
                                }
                              }
                            });
                          },
                          {locale.pick("终止", "Kill")}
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

      div { class: "lg:col-span-7 space-y-3",
        if let Some(err) = error_msg.read().clone() {
          Alert { variant: AlertVariant::Destructive, style: AlertStyle::Soft, class: "p-3",
            AlertDescription { class: "text-xs", "{err}" }
          }
        }
        Card { class: "shadow-none overflow-hidden",
          CardHeader { class: "p-3 sm:p-4 border-b border-border",
            div { class: "flex flex-wrap items-center justify-between gap-2",
              if let Some(job) = &selected_job {
                div { class: "min-w-0",
                  CardTitle { class: "truncate text-sm dsh-mono", "{job.label}" }
                  CardDescription { class: "text-xs dsh-mono",
                    "{job.id} · {locale.pick(\"输出\", \"Output\")} {job.output.total} B"
                    if let Some(code) = job.exit_code {
                      " · exit {code}"
                    }
                  }
                }
                Badge {
                  variant: job_badge_variant(&job.status),
                  style: BadgeStyle::Soft,
                  size: BadgeSize::Xs,
                  "{job.status}"
                }
              } else {
                CardTitle { class: "text-sm text-muted-foreground",
                  {locale.pick("任务实时输出", "Live Job Output")}
                }
              }
            }
          }
          CardContent { class: "p-0",
            if lossy() {
              div { class: "border-b border-border bg-warning/10 px-3 py-1.5 text-[11px] text-warning",
                {locale.pick(
                  "部分早期输出已超出服务端环形缓冲窗口，当前展示保留尾部。",
                  "Earlier output exceeded the server ring buffer window; showing retained tail.",
                )}
              }
            }
            pre { class: "h-80 sm:h-96 overflow-auto bg-[#0B0F17] p-3.5 text-xs leading-relaxed text-[#E6EDF3] dsh-mono whitespace-pre-wrap break-words",
              if job_chunks.read().is_empty() {
                {locale.pick("(暂无输出日志)", "(No output logs yet)")}
              } else {
                for (i, ch) in job_chunks.read().iter().enumerate() {
                  {
                    let cls = match ch.channel.as_deref() {
                      Some("stderr") => "text-[#FCA5A5]",
                      Some("log") => "text-[#93C5FD]",
                      _ => "text-[#E6EDF3]",
                    };
                    rsx! {
                      span { key: "chunk-{i}",
                        if ch.gap_before == Some(true) {
                          span { class: "block text-[#FBBF24]",
                            {locale.pick("\n[...输出存在截断间隙...]\n", "\n[...output gap truncated...]\n")}
                          }
                        }
                        span { class: "{cls}", "{ch.text}" }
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

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn vt_screen_preserves_ansi_colors_and_carriage_return_overwrites() {
    let mut vt = VtScreen::new(80, 12);
    vt.push_chunk("\x1b]0;bash title\x07\x1b[32mhello\x1b[0m world\r\nprogress 10%\rprogress 100%\r\n");
    assert_eq!(vt.title(), Some("bash title"));
    assert_eq!(vt.plain_text(), "hello world\nprogress 100%");
    assert_eq!(
      vt.cell(0, 0).map(|c| c.style.fg),
      Some(crate::vt_screen::TermColor::Indexed(2))
    );

    vt.push_chunk("ab\x08c");
    assert_eq!(vt.plain_text(), "hello world\nprogress 100%\nac");
  }

  #[test]
  fn computes_fit_terminal_dims_and_normalizes_paste_safely() {
    assert_eq!(compute_fit_terminal_dims(0.0, 0.0), (DEFAULT_TERM_COLS, DEFAULT_TERM_ROWS));
    let (c, r) = compute_fit_terminal_dims(900.0, 440.0);
    assert!((100..=140).contains(&c));
    assert!((20..=30).contains(&r));

    assert_eq!(
      normalize_terminal_paste("echo hi\r\necho bye\n\0ok"),
      "echo hi\recho bye\rok"
    );
  }
}
