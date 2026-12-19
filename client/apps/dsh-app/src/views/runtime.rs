//! Interactive Remote Terminals (`terminal/*`), Native Local Desktop PTY (`local_pty`),
//! Terminal Themes / Nerd Font Appearance (`terminal_theme`), External iTerm2 / Terminal.app
//! Launch (`desktop`), and Background Jobs (`job/*`) workbench.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use dioxus::prelude::*;
use dioxus_shadcn::{
  Alert, AlertDescription, AlertStyle, AlertVariant, Badge, BadgeSize, BadgeStyle, BadgeVariant,
  Button, ButtonSize, ButtonVariant, Card, CardContent, CardDescription, CardHeader, CardTitle,
  Empty, EmptyActions, EmptyDescription, EmptyHeader, EmptyTitle, InputSize, Label,
  NativeSelect, NativeSelectOption, NativeSelectSize, Spinner, SpinnerSize, Tabs, TabsContent,
  TabsList, TabsTrigger, TextareaSize,
};
use crate::ime_input::{Input, Textarea};
use dsh_client_rs::{
  ConnectionState, JobChunk, JobFollowFrame, JobView, TerminalCreateRequest, TerminalFrame,
  TerminalInput, TerminalShell, UplinkSender, WebTerminalInfo,
};
use uuid::Uuid;

use crate::clipboard;
use crate::desktop::{
  build_local_terminal_command, build_remote_terminal_command, can_open_external_terminal,
  can_pick_local_folder, is_iterm2_installed, open_in_external_terminal, pick_local_folder,
  resolve_external_terminal, reveal_in_finder,
};
use crate::hosts::is_loopback_url;
use crate::i18n::{CopyKey, Locale};
use crate::local_fs::local_project_name;
use crate::local_pty::{LocalShellProfile, default_local_cwd, detect_local_shells};
#[cfg(not(target_arch = "wasm32"))]
use crate::state::{PTY_FRAME_INTERVAL_MS, coalesce_delay_ms};
use crate::state::{AppState, BannerKind, NavSection};
use crate::terminal_theme::{
  BUILTIN_TERMINAL_THEMES, CUSTOM_TERMINAL_THEME_ID, ExternalTerminalApp, ImportedTerminalTheme,
  MAX_TERMINAL_FONT_SIZE_PX, MIN_TERMINAL_FONT_SIZE_PX, TERMINAL_FONT_PRESETS, TerminalAppearance,
  TerminalPalette, can_detect_macos_terminal_themes, detect_macos_terminal_themes,
  parse_itermcolors_xml,
};
use crate::transcript::session_display_title;
use crate::vt_screen::{
  DEFAULT_TERM_COLS, DEFAULT_TERM_ROWS, KeyedRenderedLine, SharedRenderedLine, VtScreen,
  encode_terminal_key,
};

/// Pointer-equality short-circuiting handle to the active terminal palette so memoized
/// scrollback rows (`TerminalRowView`) skip diffing in O(1) unless the theme changes.
#[derive(Clone)]
pub(crate) struct SharedPalette(pub Arc<TerminalPalette>);

impl PartialEq for SharedPalette {
  fn eq(&self, other: &Self) -> bool {
    Arc::ptr_eq(&self.0, &other.0) || *self.0 == *other.0
  }
}

impl Eq for SharedPalette {}

/// Memoized single-row terminal renderer shared across Remote, Local, and Quick Drawer canvases.
/// Because `SharedRenderedLine` and `SharedPalette` short-circuit on `Arc::ptr_eq`, unchanged
/// scrollback rows bypass VDOM diffing in O(1) during high-throughput output bursts.
#[component]
pub(crate) fn TerminalRowView(line: SharedRenderedLine, palette: SharedPalette) -> Element {
  rsx! {
    div { class: "min-h-[1.2em] whitespace-pre",
      if line.0.runs.is_empty() {
        " "
      } else {
        for (run_idx, run) in line.0.runs.iter().enumerate() {
          {
            let css = run.style.to_inline_css_with_palette(run.is_cursor, &palette.0);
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

const MAX_JOB_CHUNKS: usize = 800;

const TERMINAL_SIZE_PRESETS: [(&str, u16, u16); 4] = [
  ("80×24", 80, 24),
  ("100×30", 100, 30),
  ("120×36", 120, 36),
  ("160×44", 160, 44),
];

const LINE_HEIGHT_PRESETS: [(&str, u8); 5] = [
  ("1.10", 110),
  ("1.15", 115),
  ("1.20", 120),
  ("1.30", 130),
  ("1.40", 140),
];

const MAX_TERMINAL_PASTE_BYTES: usize = 64 * 1024;

/// Estimate PTY `(cols, rows)` from the rendered terminal canvas pixel rectangle using default metrics.
pub fn compute_fit_terminal_dims(width_px: f64, height_px: f64) -> (u16, u16) {
  compute_fit_terminal_dims_for(width_px, height_px, &TerminalAppearance::default())
}

/// Estimate PTY `(cols, rows)` from pixel dimensions using the active terminal font size & line height.
pub fn compute_fit_terminal_dims_for(
  width_px: f64,
  height_px: f64,
  appearance: &TerminalAppearance,
) -> (u16, u16) {
  if !width_px.is_finite() || !height_px.is_finite() || width_px <= 40.0 || height_px <= 40.0 {
    return (DEFAULT_TERM_COLS, DEFAULT_TERM_ROWS);
  }
  let (cell_w, cell_h) = appearance.estimated_cell_px();
  let inner_w = (width_px - 28.0).max(0.0);
  let inner_h = (height_px - 28.0).max(0.0);
  let cols = (inner_w / cell_w).floor().clamp(40.0, 240.0) as u16;
  let rows = (inner_h / cell_h).floor().clamp(12.0, 80.0) as u16;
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

/// Format clipboard text for PTY injection, wrapping in DEC `?2004` bracketed paste
/// delimiters (`ESC [ 200 ~ ... ESC [ 201 ~`) when enabled by the active shell while
/// stripping any embedded bracketed-paste markers to prevent command-injection breakout.
pub fn format_terminal_paste(raw: &str, bracketed: bool) -> String {
  let normalized = normalize_terminal_paste(raw);
  if normalized.is_empty() {
    return normalized;
  }
  if bracketed {
    let safe = normalized
      .replace("\x1b[200~", "")
      .replace("\x1b[201~", "");
    format!("\x1b[200~{safe}\x1b[201~")
  } else {
    normalized
  }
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

fn external_terminal_button_label(pref: ExternalTerminalApp, locale: Locale) -> &'static str {
  match resolve_external_terminal(pref) {
    ExternalTerminalApp::ITerm2 => locale.pick("在 iTerm2 打开", "Open in iTerm2"),
    ExternalTerminalApp::AppleTerminal | ExternalTerminalApp::Auto => {
      locale.pick("在 Terminal 打开", "Open in Terminal")
    }
  }
}

/// Spawn external macOS terminal launch off the UI thread and report status via banner notification.
fn launch_external_terminal_async(state: AppState, pref: ExternalTerminalApp, command: String) {
  spawn(async move {
    let loc = *state.locale.peek();
    let res = {
      #[cfg(not(target_arch = "wasm32"))]
      {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let _ = std::thread::Builder::new()
          .name("dsh-ext-term".to_string())
          .spawn(move || {
            let _ = tx.send(open_in_external_terminal(pref, &command));
          });
        rx.await
          .unwrap_or_else(|_| Err("External terminal launcher thread cancelled".to_string()))
      }
      #[cfg(target_arch = "wasm32")]
      {
        open_in_external_terminal(pref, &command)
      }
    };

    match res {
      Ok(app) => {
        let app_name = match app {
          ExternalTerminalApp::ITerm2 => "iTerm2",
          ExternalTerminalApp::AppleTerminal | ExternalTerminalApp::Auto => "Terminal.app",
        };
        state.notify(
          BannerKind::Success,
          if loc == Locale::EnUs {
            format!("Opened session in {app_name}")
          } else {
            format!("已在 {app_name} 打开终端")
          },
        );
      }
      Err(err) => {
        state.notify(
          BannerKind::Error,
          format!(
            "{}{err}",
            loc.pick("打开外部终端失败：", "Failed to open external terminal: ")
          ),
        );
      }
    }
  });
}

/// Top-level Terminal & Background Jobs workbench mounted at `NavSection::Runtime`.
#[component]
pub fn RuntimeView() -> Element {
  let state = use_context::<AppState>();
  let locale = (state.locale)();
  let connected = state.client.read().is_some();
  let snap = state.snapshot.read().clone();
  let appearance = state.terminal_appearance.read().clone();
  let palette = appearance.effective_palette();
  let caps = state.capabilities();
  let supports_local = caps.local_pty;
  let show_remote_pty = caps.interactive_remote_pty;

  let mut preferred_tab = state.preferred_runtime_tab;
  let active_tab_val = {
    let cur = preferred_tab();
    if (cur == "local" && !supports_local) || (cur == "terminals" && !show_remote_pty) {
      caps.default_runtime_tab().to_string()
    } else {
      cur
    }
  };
  let mut selected_session = use_signal(|| snap.active_session_id.clone());
  let mut show_appearance = use_signal(|| false);

  // Sync default selected session when active_session_id becomes available.
  if selected_session.read().is_none()
    && let Some(sid) = snap.active_session_id.clone()
  {
    selected_session.set(Some(sid));
  }

  let current_sid = selected_session.read().clone();
  let theme_dot_style = format!("background-color:{};border-color:{};", palette.bg, palette.fg);

  if !supports_local && !show_remote_pty {
    return rsx! {
      div { class: "mx-auto flex w-full max-w-5xl flex-col gap-5 p-4 sm:p-6",
        div { class: "space-y-1",
          h1 { class: "text-xl font-semibold tracking-tight text-foreground",
            {locale.pick("后台任务", "Background Jobs")}
          }
          p { class: "text-sm text-muted-foreground",
            {locale.pick(
              "实时监控当前会话的后台任务状态、日志输出与终止操作。",
              "Monitor live background job status, streaming logs, and termination for the active session.",
            )}
          }
        }
        SessionJobsSection {}
      }
    };
  }

  rsx! {
    div { class: "mx-auto flex w-full max-w-6xl flex-col gap-5 p-4 sm:p-6",
      // Top header + Appearance toggle + Session selector
      div { class: "flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between",
        div { class: "space-y-1",
          h1 { class: "text-xl font-semibold tracking-tight text-foreground",
            "{locale.t(CopyKey::RuntimeHeading)}"
          }
          p { class: "text-sm text-muted-foreground",
            "{locale.t(CopyKey::RuntimeSubtitle)}"
          }
        }
        div { class: "flex flex-wrap items-center gap-2",
          Button {
            variant: if show_appearance() { ButtonVariant::Secondary } else { ButtonVariant::Outline },
            size: ButtonSize::Sm,
            class: "whitespace-nowrap shrink-0",
            onclick: move |_| {
              let cur = *show_appearance.peek();
              show_appearance.set(!cur);
            },
            span {
              class: "mr-1.5 inline-block h-2.5 w-2.5 rounded-full border",
              style: "{theme_dot_style}",
            }
            "{locale.pick(\"外观与主题\", \"Theme & Font\")} · {appearance.active_theme_label()}"
          }
          if connected && !snap.sessions.is_empty() {
            div { class: "w-full sm:w-64",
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
      }

      if show_appearance() {
        TerminalAppearancePanel {}
      }

      Tabs {
        value: active_tab_val,
        on_value_change: move |v| preferred_tab.set(v),
        div { class: "w-full dsh-tabs-scroll pb-0.5",
          TabsList { class: "inline-flex w-max min-w-full sm:min-w-0",
            if supports_local {
              {
                let running_local = (state.local_terminal_running_count)();
                rsx! {
                  TabsTrigger { value: "local",
                    span { class: "whitespace-nowrap",
                      if running_local > 0 {
                        "{locale.pick(\"本机终端 (Local)\", \"Local Terminal\")} ({running_local})"
                      } else {
                        {locale.pick("本机终端 (Local)", "Local Terminal")}
                      }
                    }
                  }
                }
              }
            }
            if show_remote_pty {
              TabsTrigger { value: "terminals",
                span { class: "whitespace-nowrap", "{locale.t(CopyKey::RuntimeTabTerminals)}" }
              }
            }
            TabsTrigger { value: "jobs",
              span { class: "whitespace-nowrap", "{locale.t(CopyKey::RuntimeTabJobs)}" }
            }
          }
        }

        if supports_local {
          TabsContent { value: "local", class: "pt-3",
            LocalTerminalPanel {}
          }
        }

        if show_remote_pty {
          TabsContent { value: "terminals", class: "pt-3",
            if !connected {
              DisconnectedRemoteCard { locale }
            } else if let Some(sid) = current_sid.clone() {
              TerminalPanel { session_id: sid }
            } else {
              NoSessionSelectedCard { locale }
            }
          }
        }

        TabsContent { value: "jobs", class: "pt-3",
          if !connected {
            DisconnectedRemoteCard { locale }
          } else if let Some(sid) = current_sid {
            JobsPanel { session_id: sid }
          } else {
            NoSessionSelectedCard { locale }
          }
        }
      }
    }
  }
}

/// Self-contained read-only Background Jobs monitor with session selector.
/// Embedded inside the Mobile unified `Tasks` view and Mobile fallback `RuntimeView`.
#[component]
pub fn SessionJobsSection() -> Element {
  let state = use_context::<AppState>();
  let locale = (state.locale)();
  let connected = state.client.read().is_some();
  let snap = state.snapshot.read().clone();
  let mut selected_session = use_signal(|| snap.active_session_id.clone());

  if selected_session.read().is_none()
    && let Some(sid) = snap.active_session_id.clone()
  {
    selected_session.set(Some(sid));
  }
  let current_sid = selected_session.read().clone();

  if !connected {
    return rsx! {
      div { class: "mx-auto max-w-2xl py-4",
        Empty {
          EmptyHeader {
            EmptyTitle { "{locale.t(CopyKey::CommonNotConnected)}" }
            EmptyDescription {
              {locale.pick(
                "连接远端服务器后，即可实时查看当前会话的后台任务状态、日志输出并支持一键终止。",
                "Connect to a remote server to monitor background job status, live log output, and stop running jobs.",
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

  let Some(sid) = current_sid else {
    return rsx! { NoSessionSelectedCard { locale } };
  };

  rsx! {
    div { class: "space-y-3",
      if !snap.sessions.is_empty() {
        div { class: "flex flex-col gap-1.5 sm:flex-row sm:items-center sm:justify-between",
          span { class: "text-xs text-muted-foreground",
            {locale.pick("监听会话", "Session scope")}
          }
          div { class: "w-full sm:w-64",
            NativeSelect {
              size: NativeSelectSize::Sm,
              "aria-label": locale.pick("选择会话作用域", "Select session scope"),
              on_value_change: move |next_sid: String| {
                selected_session.set(Some(next_sid.clone()));
                let mut s = state.snapshot;
                s.write().active_session_id = Some(next_sid);
              },
              for s in snap.sessions.iter() {
                NativeSelectOption {
                  key: "{s.session_id}",
                  value: s.session_id.clone(),
                  selected: sid == s.session_id,
                  "{session_display_title(s)}"
                }
              }
            }
          }
        }
      }
      JobsPanel { session_id: sid }
    }
  }
}

#[component]
fn DisconnectedRemoteCard(locale: Locale) -> Element {
  let state = use_context::<AppState>();
  rsx! {
    div { class: "mx-auto max-w-2xl py-4",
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
  }
}

#[component]
fn NoSessionSelectedCard(locale: Locale) -> Element {
  let state = use_context::<AppState>();
  rsx! {
    Empty {
      EmptyHeader {
        EmptyTitle { {locale.pick("暂无可用会话", "No sessions available")} }
        EmptyDescription {
          {locale.pick(
            "远端终端与后台任务绑定到会话作用域，请先在「会话」页新建或打开一个会话。",
            "Remote terminals and background jobs are scoped to a session. Create or open a session in the Sessions page first.",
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

fn update_terminal_appearance(state: AppState, mutate: impl FnOnce(&mut TerminalAppearance)) {
  let mut next = state.terminal_appearance.peek().clone();
  mutate(&mut next);
  state.set_terminal_appearance(next);
}

/// Shared terminal appearance & theme panel (built-in themes, Nerd Font, size/line-height,
/// one-click macOS iTerm2 + Terminal.app importer, and cross-platform `.itermcolors` XML import).
#[component]
pub fn TerminalAppearancePanel() -> Element {
  let state = use_context::<AppState>();
  let locale = (state.locale)();
  let appearance = state.terminal_appearance.read().clone();
  let palette = appearance.effective_palette();

  let mut detected_macos = use_signal(Vec::<ImportedTerminalTheme>::new);
  let mut scanning_macos = use_signal(|| false);
  let mut scanned_once = use_signal(|| false);
  let mut show_xml_import = use_signal(|| false);
  let mut xml_name = use_signal(String::new);
  let mut xml_input = use_signal(String::new);
  let mut xml_error = use_signal(|| None::<String>);

  let has_custom = appearance.custom_palette.is_some();
  let custom_label = appearance
    .custom_name
    .clone()
    .unwrap_or_else(|| locale.pick("已导入主题", "Imported Theme").to_string());
  let current_font = appearance.font_family.clone();
  let current_size = appearance.font_size_px;
  let current_lh = appearance.line_height_pct;
  let current_ext = appearance.external_terminal;

  rsx! {
    Card { class: "shadow-none border-primary/25",
      CardHeader { class: "p-4 pb-2",
        div { class: "flex flex-wrap items-center justify-between gap-2",
          div { class: "space-y-0.5",
            CardTitle { class: "text-sm",
              {locale.pick("终端主题、Nerd Font 与外部终端集成", "Terminal Theme, Nerd Font & External Terminal")}
            }
            CardDescription { class: "text-xs",
              {locale.pick(
                "同时作用于远端会话终端与本机终端；支持 Starship TrueColor、Nerd Font 图标、macOS iTerm2 / Terminal.app 配色同步与 .itermcolors 导入。",
                "Applies to both remote and local terminals; supports Starship TrueColor, Nerd Font glyphs, macOS iTerm2 / Terminal.app profile sync, and .itermcolors import.",
              )}
            }
          }
          Button {
            variant: ButtonVariant::Ghost,
            size: ButtonSize::Xs,
            onclick: move |_| {
              state.set_terminal_appearance(TerminalAppearance::default());
              let loc = *state.locale.peek();
              state.notify(
                BannerKind::Info,
                loc.pick("已恢复默认终端外观", "Restored default terminal appearance"),
              );
            },
            {locale.pick("恢复默认", "Reset")}
          }
        }
      }
      CardContent { class: "p-4 pt-2 space-y-4",
        // Row 1: Theme preset + Font preset + Font size + Line height
        div { class: "grid gap-3 sm:grid-cols-2 lg:grid-cols-4",
          // Color theme
          div { class: "space-y-1.5",
            Label { class: "text-xs",
              {locale.pick("配色方案", "Color Theme")}
            }
            NativeSelect {
              size: NativeSelectSize::Sm,
              "aria-label": locale.pick("选择终端配色方案", "Select terminal color theme"),
              on_value_change: move |val: String| {
                update_terminal_appearance(state, |a| a.theme_id = val);
              },
              for item in BUILTIN_TERMINAL_THEMES.iter() {
                NativeSelectOption {
                  key: "{item.id}",
                  value: item.id.to_string(),
                  selected: appearance.theme_id == item.id,
                  "{item.label}"
                }
              }
              if has_custom {
                NativeSelectOption {
                  value: CUSTOM_TERMINAL_THEME_ID.to_string(),
                  selected: appearance.theme_id == CUSTOM_TERMINAL_THEME_ID,
                  "★ {custom_label}"
                }
              }
            }
            // Live 8-color swatch preview
            div { class: "flex items-center gap-1 pt-0.5",
              span {
                class: "h-3.5 w-5 rounded border border-border",
                style: "background-color:{palette.bg};",
                title: "bg {palette.bg}",
              }
              for idx in 1u8..=7u8 {
                span {
                  key: "swatch-{idx}",
                  class: "h-3.5 w-3.5 rounded-sm border border-border/40",
                  style: "background-color:{palette.ansi16(idx)};",
                }
              }
            }
          }

          // Font family
          div { class: "space-y-1.5",
            Label { class: "text-xs",
              {locale.pick("终端字体（推荐 Nerd Font）", "Font Family (Nerd Font)")}
            }
            NativeSelect {
              size: NativeSelectSize::Sm,
              "aria-label": locale.pick("快捷字体预设", "Quick font preset"),
              on_value_change: move |val: String| {
                update_terminal_appearance(state, |a| a.font_family = val);
              },
              for (label, family) in TERMINAL_FONT_PRESETS.iter() {
                NativeSelectOption {
                  key: "{label}",
                  value: (*family).to_string(),
                  selected: current_font == *family,
                  "{label}"
                }
              }
            }
            Input {
              size: InputSize::Sm,
              class: "dsh-mono text-xs",
              placeholder: locale.pick(
                "自定义字体名，例如 JetBrainsMono Nerd Font",
                "Custom font family, e.g. JetBrainsMono Nerd Font",
              ),
              value: current_font.clone(),
              on_value_change: move |val: String| {
                update_terminal_appearance(state, |a| a.font_family = val);
              },
            }
          }

          // Font size & Line height
          div { class: "space-y-1.5",
            Label { class: "text-xs",
              {locale.pick("字号与行高", "Font Size & Line Height")}
            }
            div { class: "flex items-center gap-1.5",
              Button {
                variant: ButtonVariant::Outline,
                size: ButtonSize::Xs,
                disabled: current_size <= MIN_TERMINAL_FONT_SIZE_PX,
                onclick: move |_| {
                  update_terminal_appearance(state, |a| a.font_size_px = a.font_size_px.saturating_sub(1));
                },
                "A-"
              }
              span { class: "min-w-11 text-center dsh-mono text-xs font-medium text-foreground",
                "{current_size}px"
              }
              Button {
                variant: ButtonVariant::Outline,
                size: ButtonSize::Xs,
                disabled: current_size >= MAX_TERMINAL_FONT_SIZE_PX,
                onclick: move |_| {
                  update_terminal_appearance(state, |a| a.font_size_px = a.font_size_px.saturating_add(1));
                },
                "A+"
              }
              div { class: "flex-1",
                NativeSelect {
                  size: NativeSelectSize::Sm,
                  "aria-label": locale.pick("行高", "Line height"),
                  on_value_change: move |val: String| {
                    if let Ok(pct) = val.parse::<u8>() {
                      update_terminal_appearance(state, |a| a.line_height_pct = pct);
                    }
                  },
                  for (label, pct) in LINE_HEIGHT_PRESETS.iter() {
                    NativeSelectOption {
                      key: "{pct}",
                      value: pct.to_string(),
                      selected: current_lh == *pct,
                      "LH {label}"
                    }
                  }
                }
              }
            }
            p { class: "text-[11px] text-muted-foreground",
              {locale.pick(
                "推荐 1.20–1.25 保持 Starship 图标与行距舒适。",
                "1.20–1.25 keeps Starship glyphs and vertical rhythm crisp.",
              )}
            }
          }

          // External native terminal selector (macOS Desktop)
          div { class: "space-y-1.5",
            Label { class: "text-xs",
              {locale.pick("外部原生终端（macOS）", "External Terminal (macOS)")}
            }
            if can_open_external_terminal() {
              NativeSelect {
                size: NativeSelectSize::Sm,
                "aria-label": locale.pick("默认外部终端应用", "Preferred external terminal app"),
                on_value_change: move |val: String| {
                  let parsed = ExternalTerminalApp::parse(&val);
                  update_terminal_appearance(state, |a| a.external_terminal = parsed);
                },
                for opt in [
                  ExternalTerminalApp::Auto,
                  ExternalTerminalApp::ITerm2,
                  ExternalTerminalApp::AppleTerminal,
                ] {
                  NativeSelectOption {
                    key: "{opt.as_str()}",
                    value: opt.as_str().to_string(),
                    selected: current_ext == opt,
                    "{opt.label(locale)}"
                  }
                }
              }
              div { class: "flex items-center gap-1.5 pt-0.5 text-[11px] text-muted-foreground",
                if is_iterm2_installed() {
                  Badge { variant: BadgeVariant::Success, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                    "iTerm2 ✓"
                  }
                }
                Badge { variant: BadgeVariant::Outline, style: BadgeStyle::Outline, size: BadgeSize::Xs,
                  "Terminal.app ✓"
                }
              }
            } else {
              p { class: "text-xs text-muted-foreground",
                {locale.pick(
                  "外部终端拉起与本机主题扫描仅在 macOS Desktop 客户端可用；Web 端仍可导入 .itermcolors XML。",
                  "External terminal launch and local profile scanning are macOS Desktop features; Web still supports .itermcolors XML import.",
                )}
              }
            }
          }
        }

        // Row 2: One-click local iTerm2 / Terminal.app theme sync + `.itermcolors` XML import
        div { class: "flex flex-wrap items-center gap-2 border-t border-border pt-3",
          if can_detect_macos_terminal_themes() {
            Button {
              variant: ButtonVariant::Primary,
              size: ButtonSize::Xs,
              loading: scanning_macos(),
              onclick: move |_| {
                scanning_macos.set(true);
                spawn(async move {
                  let found = {
                    #[cfg(not(target_arch = "wasm32"))]
                    {
                      let (tx, rx) = tokio::sync::oneshot::channel();
                      let _ = std::thread::Builder::new()
                        .name("dsh-scan-term-themes".to_string())
                        .spawn(move || {
                          let _ = tx.send(detect_macos_terminal_themes());
                        });
                      rx.await.unwrap_or_default()
                    }
                    #[cfg(target_arch = "wasm32")]
                    {
                      detect_macos_terminal_themes()
                    }
                  };
                  detected_macos.set(found);
                  scanned_once.set(true);
                  scanning_macos.set(false);
                });
              },
              {locale.pick("读取本机 iTerm2 / Terminal 配色与字体", "Scan Local iTerm2 / Terminal.app Themes")}
            }
          }
          Button {
            variant: ButtonVariant::Outline,
            size: ButtonSize::Xs,
            onclick: move |_| {
              let cur = *show_xml_import.peek();
              show_xml_import.set(!cur);
              xml_error.set(None);
            },
            {locale.pick("粘贴导入 .itermcolors XML", "Paste .itermcolors XML")}
          }
        }

        // Detected macOS local profiles list
        if can_detect_macos_terminal_themes() && scanned_once() {
          {
            let profiles = detected_macos.read().clone();
            rsx! {
              if profiles.is_empty() {
                div { class: "rounded-md border border-dashed border-border p-2.5 text-xs text-muted-foreground",
                  {locale.pick(
                    "未在 ~/Library/Preferences 检测到可用的 iTerm2 或 Terminal.app 配色配置。",
                    "No readable iTerm2 or Terminal.app color profiles found under ~/Library/Preferences.",
                  )}
                }
              } else {
                div { class: "space-y-1.5",
                  div { class: "text-xs font-medium text-foreground",
                    {locale.pick(
                      "点击任意本机配置即可一键应用配色与字体：",
                      "Click any detected local profile to apply its colors and font:",
                    )}
                  }
                  div { class: "flex flex-wrap gap-2",
                    for (idx, prof) in profiles.iter().enumerate() {
                      {
                        let prof_clone = prof.clone();
                        let font_hint = match (&prof.font_family, prof.font_size_px) {
                          (Some(f), Some(s)) => format!(" · {f} {s}px"),
                          (Some(f), None) => format!(" · {f}"),
                          _ => String::new(),
                        };
                        rsx! {
                          button {
                            key: "macos-prof-{idx}-{prof.source}-{prof.name}",
                            r#type: "button",
                            class: "inline-flex items-center gap-1.5 rounded-md border border-border bg-card px-2.5 py-1.5 text-xs hover:border-primary/60 hover:bg-accent/60 transition-colors",
                            onclick: move |_| {
                              let mut next = state.terminal_appearance.peek().clone();
                              next.apply_imported(&prof_clone);
                              state.set_terminal_appearance(next);
                              let loc = *state.locale.peek();
                              state.notify(
                                BannerKind::Success,
                                if loc == Locale::EnUs {
                                  format!("Applied {} profile \"{}\"", prof_clone.source, prof_clone.name)
                                } else {
                                  format!("已应用 {} 配色「{}」", prof_clone.source, prof_clone.name)
                                },
                              );
                            },
                            span {
                              class: "h-3 w-3 rounded-full border",
                              style: "background-color:{prof.palette.bg};border-color:{prof.palette.fg};",
                            }
                            span { class: "font-medium text-foreground", "{prof.source} · {prof.name}" }
                            if prof.is_default {
                              Badge { variant: BadgeVariant::Info, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                                {locale.pick("当前默认", "Default")}
                              }
                            }
                            if !font_hint.is_empty() {
                              span { class: "text-[10px] text-muted-foreground dsh-mono", "{font_hint}" }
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

        // Cross-platform `.itermcolors` XML paste importer
        if show_xml_import() {
          div { class: "space-y-2 rounded-md border border-border bg-muted/20 p-3",
            div { class: "grid gap-2 sm:grid-cols-3",
              Input {
                size: InputSize::Sm,
                placeholder: locale.pick("主题名称（可选，例如 MyCatppuccin）", "Theme name (optional, e.g. MyCatppuccin)"),
                value: xml_name(),
                on_value_change: move |v| xml_name.set(v),
              }
              div { class: "sm:col-span-2 flex items-center justify-end gap-2",
                Button {
                  variant: ButtonVariant::Primary,
                  size: ButtonSize::Xs,
                  onclick: move |_| {
                    let raw = xml_input.read().clone();
                    let name = xml_name.read().clone();
                    match parse_itermcolors_xml(&raw, &name) {
                      Ok(imported) => {
                        let mut next = state.terminal_appearance.peek().clone();
                        next.apply_imported(&imported);
                        state.set_terminal_appearance(next);
                        xml_error.set(None);
                        show_xml_import.set(false);
                        let loc = *state.locale.peek();
                        state.notify(
                          BannerKind::Success,
                          if loc == Locale::EnUs {
                            format!("Imported .itermcolors theme \"{}\"", imported.name)
                          } else {
                            format!("已导入 .itermcolors 主题「{}」", imported.name)
                          },
                        );
                      }
                      Err(err) => xml_error.set(Some(err)),
                    }
                  },
                  {locale.pick("解析并应用", "Parse & Apply")}
                }
              }
            }
            Textarea {
              size: TextareaSize::Sm,
              class: "dsh-mono min-h-24 text-xs",
              placeholder: locale.pick(
                "粘贴 iTerm2 导出的 .itermcolors XML 内容（<?xml ... <plist>...）",
                "Paste exported .itermcolors XML content (<?xml ... <plist>...)",
              ),
              value: xml_input(),
              on_value_change: move |v| {
                xml_input.set(v);
                xml_error.set(None);
              },
            }
            if let Some(err) = xml_error.read().clone() {
              div { class: "text-xs text-destructive", "{err}" }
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
  let appearance = state.terminal_appearance.read().clone();
  let shared_palette = use_memo(move || {
    SharedPalette(Arc::new(state.terminal_appearance.read().effective_palette()))
  });

  let mut terminals = use_signal(Vec::<WebTerminalInfo>::new);
  let mut shells = use_signal(Vec::<TerminalShell>::new);
  let mut selected_shell = use_signal(String::new);
  let mut active_terminal_id = use_signal(|| None::<String>);
  let mut watch_seq = use_signal(|| 0u64);
  let mut attach_seq = use_signal(|| 0u64);

  let screen = use_signal(|| Rc::new(RefCell::new(VtScreen::default())));
  let mut term_dims = use_signal(|| (DEFAULT_TERM_COLS, DEFAULT_TERM_ROWS));
  let mut term_viewport = use_signal(|| None::<Rc<MountedData>>);
  let mut term_bottom_sentinel = use_signal(|| None::<Rc<MountedData>>);
  let mut term_pinned_bottom = use_signal(|| true);
  let mut term_output_tick = use_signal(|| 0u64);
  let mut flush_scheduled = use_signal(|| false);
  #[cfg(not(target_arch = "wasm32"))]
  let mut last_flush_at = use_signal(|| None::<std::time::Instant>);
  let mut writable = use_signal(|| true);
  let mut attached_info = use_signal(|| None::<WebTerminalInfo>);
  let mut uplink_sender = use_signal(|| None::<UplinkSender>);
  let write_seq = use_signal(|| 0u64);
  let mut cmd_input = use_signal(String::new);
  let mut busy = use_signal(|| false);
  let mut error_msg = use_signal(|| None::<String>);

  // Inline quick SSH config prompt when user clicks "Open in iTerm2/Terminal" without ssh_target set.
  let mut show_ssh_prompt = use_signal(|| false);
  let mut ssh_target_draft = use_signal(String::new);
  let mut ssh_container_draft = use_signal(|| "dsh-server".to_string());
  let mut show_extra_keys = use_signal(|| false);
  let mut show_cmd_bar = use_signal(|| false);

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
      if let Ok(mut sc) = screen.peek().try_borrow_mut() {
        sc.clear();
      }
      {
        let next = term_output_tick.peek().wrapping_add(1);
        term_output_tick.set(next);
      }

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
                  let pal = state.terminal_appearance.peek().effective_palette();
                  term_dims.set((info.cols, info.rows));
                  if let Ok(mut sc) = screen.peek().try_borrow_mut() {
                    sc.resize(info.cols, info.rows);
                    sc.reset_with("");
                    sc.push_chunk_with_palette(&initial, &pal);
                    let _ = sc.take_replies();
                  }
                  attached_info.set(Some(info));
                  writable.set(is_writable);
                  term_pinned_bottom.set(true);
                  #[cfg(not(target_arch = "wasm32"))]
                  last_flush_at.set(Some(std::time::Instant::now()));
                  let next = term_output_tick.peek().wrapping_add(1);
                  term_output_tick.set(next);
                }
                Ok(TerminalFrame::Output { data, .. }) => {
                  let pal = state.terminal_appearance.peek().effective_palette();
                  let replies = if let Ok(mut sc) = screen.peek().try_borrow_mut() {
                    sc.push_chunk_with_palette(&data, &pal);
                    sc.take_replies()
                  } else {
                    Vec::new()
                  };
                  if *writable.peek() {
                    for reply in replies {
                      send_terminal_bytes(reply);
                    }
                  }
                  if !*flush_scheduled.peek() {
                    #[cfg(not(target_arch = "wasm32"))]
                    let wait_ms = (*last_flush_at.peek())
                      .map(|prev| {
                        let elapsed = u64::try_from(prev.elapsed().as_millis()).unwrap_or(u64::MAX);
                        coalesce_delay_ms(elapsed, PTY_FRAME_INTERVAL_MS)
                      })
                      .unwrap_or(0);
                    #[cfg(target_arch = "wasm32")]
                    let wait_ms = 0u64;

                    if wait_ms == 0 {
                      #[cfg(not(target_arch = "wasm32"))]
                      last_flush_at.set(Some(std::time::Instant::now()));
                      let next = term_output_tick.peek().wrapping_add(1);
                      term_output_tick.set(next);
                    } else {
                      flush_scheduled.set(true);
                      spawn(async move {
                        dsh_client_rs::transport::sleep(Duration::from_millis(wait_ms)).await;
                        flush_scheduled.set(false);
                        #[cfg(not(target_arch = "wasm32"))]
                        last_flush_at.set(Some(std::time::Instant::now()));
                        let next = term_output_tick.peek().wrapping_add(1);
                        term_output_tick.set(next);
                      });
                    }
                  }
                }
                Ok(TerminalFrame::State {
                  info,
                  writable: is_writable,
                }) => {
                  term_dims.set((info.cols, info.rows));
                  if let Ok(mut sc) = screen.peek().try_borrow_mut() {
                    sc.resize(info.cols, info.rows);
                  }
                  attached_info.set(Some(info));
                  writable.set(is_writable);
                  let next = term_output_tick.peek().wrapping_add(1);
                  term_output_tick.set(next);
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

  let send_terminal_resize = move |cols: u16, rows: u16| {
    let mut err_sig = error_msg;
    let mut seq_sig = write_seq;
    let mut dims_sig = term_dims;
    let mut tick_sig = term_output_tick;
    dims_sig.set((cols, rows));
    if let Ok(mut sc) = screen.peek().try_borrow_mut() {
      sc.resize(cols, rows);
    }
    let next_tick = tick_sig.peek().wrapping_add(1);
    tick_sig.set(next_tick);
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

  let mut fit_gen = use_signal(|| 0u64);

  let fit_terminal_to_viewport = move || {
    if let Some(el) = term_viewport.peek().clone() {
      spawn(async move {
        if let Ok(rect) = el.get_client_rect().await {
          let app = state.terminal_appearance.peek().clone();
          let (cols, rows) =
            compute_fit_terminal_dims_for(rect.size.width, rect.size.height, &app);
          if *term_dims.peek() != (cols, rows) {
            send_terminal_resize(cols, rows);
          }
        }
      });
    }
  };

  let mut schedule_remote_fit = move || {
    let next = fit_gen.peek().wrapping_add(1);
    fit_gen.set(next);
    spawn(async move {
      dsh_client_rs::transport::sleep(Duration::from_millis(60)).await;
      if *fit_gen.peek() != next {
        return;
      }
      fit_terminal_to_viewport();
    });
  };

  let font_metrics = (appearance.font_size_px, appearance.line_height_pct);
  use_effect(use_reactive(&font_metrics, move |_| {
    if uplink_sender.peek().is_some() {
      schedule_remote_fit();
    }
  }));

  let paste_clipboard_to_terminal = move || {
    spawn(async move {
      match clipboard::read_text().await {
        Ok(raw) => {
          let bracketed = screen
            .peek()
            .try_borrow()
            .ok()
            .is_some_and(|sc| sc.bracketed_paste());
          let payload = format_terminal_paste(&raw, bracketed);
          if !payload.is_empty() {
            send_terminal_bytes(payload);
          }
        }
        Err(err) => {
          let loc = *state.locale.peek();
          state.notify(
            BannerKind::Error,
            format!(
              "{}{err}",
              loc.pick("粘贴到终端失败：", "Failed to paste into terminal: ")
            ),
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
  let canvas_css = appearance.canvas_style_css();
  let header_css = appearance.header_style_css();
  let ext_btn_label = external_terminal_button_label(appearance.external_terminal, locale);
  let theme_meta_label = format!("{} · {}px", appearance.active_theme_label(), appearance.font_size_px);

  rsx! {
    div { class: "grid gap-4 lg:grid-cols-12",
      // Left terminal list + create controls
      div { class: "lg:col-span-3 space-y-3",
        Card { class: "shadow-none",
          CardHeader { class: "p-4 pb-2",
            CardTitle { class: "text-sm",
              "{locale.pick(\"会话终端\", \"Session Terminals\")} ({list.len()})"
            }
            CardDescription { class: "text-xs",
              {locale.pick(
                "与当前会话共享工作目录的远端 PTY（支持 Zsh / Starship）。",
                "Remote PTY sharing the active session's working directory (supports Zsh / Starship).",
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
                            format!(
                              "{}{}",
                              loc.pick("已创建远端终端 ", "Created remote terminal "),
                              info.title
                            ),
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

      // Right terminal viewport + compact native-style chrome
      div { class: "lg:col-span-9 space-y-3",
        if let Some(err) = error_msg.read().clone() {
          Alert { variant: AlertVariant::Destructive, style: AlertStyle::Soft, class: "p-3",
            AlertDescription { class: "text-xs", "{err}" }
          }
        }

        Card { class: "shadow-none overflow-hidden",
          CardHeader { class: "px-3 py-2.5 border-b border-border",
            div { class: "flex flex-wrap items-center justify-between gap-2",
              div { class: "min-w-0 flex items-center gap-2",
                if let Some(info) = &current_info {
                  {
                    let _ = term_output_tick();
                    let live_remote_cwd = screen
                      .peek()
                      .try_borrow()
                      .ok()
                      .and_then(|sc| sc.cwd().map(str::to_string))
                      .unwrap_or_else(|| info.cwd.clone());
                    rsx! {
                      span { class: "truncate text-sm font-semibold text-foreground", "{info.title}" }
                      Badge {
                        variant: terminal_badge_variant(&info.state),
                        style: BadgeStyle::Soft,
                        size: BadgeSize::Xs,
                        "{info.state}"
                      }
                      if !writable() {
                        Badge { variant: BadgeVariant::Outline, style: BadgeStyle::Outline, size: BadgeSize::Xs,
                          "{locale.pick(\"只读\", \"Read-only\")} ({info.control})"
                        }
                      }
                      span { class: "hidden sm:inline truncate dsh-mono text-[11px] text-muted-foreground max-w-52",
                        "{live_remote_cwd}"
                      }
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
                  let ext_cwd = screen
                    .peek()
                    .try_borrow()
                    .ok()
                    .and_then(|sc| sc.cwd().map(str::to_string))
                    .or_else(|| current_info.as_ref().map(|i| i.cwd.clone()))
                    .unwrap_or_else(|| "/workspaces".to_string());
                  rsx! {
                    div { class: "flex flex-wrap items-center gap-1.5",
                      if can_open_external_terminal() {
                        Button {
                          variant: ButtonVariant::Secondary,
                          size: ButtonSize::Xs,
                          class: "whitespace-nowrap shrink-0",
                          title: locale.pick(
                            "在外部 iTerm2 / 系统 Terminal 中直连当前会话目录",
                            "Open this session directory directly in iTerm2 or macOS Terminal",
                          ),
                          onclick: move |_| {
                            let host_opt = state.hosts.peek().active_host().cloned();
                            let pref = state.terminal_appearance.peek().external_terminal;
                            let cwd_now = ext_cwd.clone();
                            if let Some(host) = host_opt {
                              let ssh_t = host.ssh_target.trim();
                              if !ssh_t.is_empty() {
                                let container = host.docker_container.trim();
                                let container_opt = (!container.is_empty()).then_some(container);
                                match build_remote_terminal_command(ssh_t, container_opt, &cwd_now) {
                                  Ok(cmd) => launch_external_terminal_async(state, pref, cmd),
                                  Err(err) => error_msg.set(Some(err)),
                                }
                                return;
                              }
                              if is_loopback_url(&host.base_url) && std::path::Path::new(&cwd_now).is_dir() {
                                match build_local_terminal_command(&cwd_now) {
                                  Ok(cmd) => launch_external_terminal_async(state, pref, cmd),
                                  Err(err) => error_msg.set(Some(err)),
                                }
                                return;
                              }
                            }
                            show_ssh_prompt.set(true);
                          },
                          "{ext_btn_label}"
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
                        variant: ButtonVariant::Ghost,
                        size: ButtonSize::Xs,
                        class: "whitespace-nowrap shrink-0",
                        onclick: move |_| {
                          let text = screen
                            .peek()
                            .try_borrow()
                            .ok()
                            .map(|sc| sc.plain_text())
                            .unwrap_or_default();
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
                        onclick: move |_| {
                          if let Ok(mut sc) = screen.peek().try_borrow_mut() {
                            sc.clear();
                          }
                          let next = term_output_tick.peek().wrapping_add(1);
                          term_output_tick.set(next);
                        },
                        {locale.pick("清屏", "Clear")}
                      }
                      Button {
                        variant: if show_extra_keys() { ButtonVariant::Secondary } else { ButtonVariant::Ghost },
                        size: ButtonSize::Xs,
                        class: "whitespace-nowrap shrink-0",
                        onclick: move |_| {
                          let cur = *show_extra_keys.peek();
                          show_extra_keys.set(!cur);
                        },
                        {locale.pick("按键/尺寸", "Keys/Size")}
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
                        {locale.pick("关闭", "Close")}
                      }
                    }
                  }
                }
              }
            }

            if show_extra_keys() && selected_tid.is_some() {
              {
                let (cur_cols, cur_rows) = term_dims();
                let size_key = format!("{cur_cols}x{cur_rows}");
                rsx! {
                  div { class: "mt-2 flex flex-wrap items-center gap-1.5 border-t border-border/60 pt-2",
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
                      disabled: !is_attached || !writable(),
                      onclick: move |_| send_terminal_bytes("\x04".to_string()),
                      "Ctrl+D"
                    }
                    Button {
                      variant: ButtonVariant::Outline,
                      size: ButtonSize::Xs,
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
                      variant: if show_cmd_bar() { ButtonVariant::Secondary } else { ButtonVariant::Outline },
                      size: ButtonSize::Xs,
                      class: "whitespace-nowrap shrink-0",
                      onclick: move |_| {
                        let cur = *show_cmd_bar.peek();
                        show_cmd_bar.set(!cur);
                      },
                      if show_cmd_bar() {
                        {locale.pick("隐藏命令输入栏", "Hide Command Bar")}
                      } else {
                        {locale.pick("显示命令输入栏", "Show Command Bar")}
                      }
                    }
                  }
                }
              }
            }

            // Inline one-time SSH alias setup bar for external terminal launch
            if show_ssh_prompt() && can_open_external_terminal() {
              {
                let prompt_cwd = current_info
                  .as_ref()
                  .map(|i| i.cwd.clone())
                  .unwrap_or_else(|| "/workspaces".to_string());
                rsx! {
                  div { class: "mt-3 flex flex-wrap items-center gap-2 rounded-md border border-primary/30 bg-muted/40 p-2.5",
                    span { class: "text-xs text-muted-foreground",
                      {locale.pick(
                        "填入当前服务器的 SSH 别名与可选容器名（保存后下次一键直连）：",
                        "Enter this server's SSH host alias and optional container name (saved for one-click launch):",
                      )}
                    }
                    div { class: "flex flex-1 flex-wrap items-center gap-2",
                      Input {
                        size: InputSize::Sm,
                        class: "dsh-mono min-w-32 flex-1",
                        placeholder: locale.pick("SSH 别名（如 my-server）", "SSH alias (e.g. my-server)"),
                        value: ssh_target_draft(),
                        on_value_change: move |v| ssh_target_draft.set(v),
                      }
                      Input {
                        size: InputSize::Sm,
                        class: "dsh-mono w-36",
                        placeholder: locale.pick("容器名（可留空）", "Container (optional)"),
                        value: ssh_container_draft(),
                        on_value_change: move |v| ssh_container_draft.set(v),
                      }
                      Button {
                        variant: ButtonVariant::Primary,
                        size: ButtonSize::Xs,
                        onclick: move |_| {
                          let target = ssh_target_draft.read().trim().to_string();
                          let container = ssh_container_draft.read().trim().to_string();
                          let container_opt = (!container.is_empty()).then_some(container.as_str());
                          match build_remote_terminal_command(&target, container_opt, &prompt_cwd) {
                            Ok(cmd) => {
                              // Persist into active HostProfile so future launches are 1-click.
                              {
                                let mut hosts_sig = state.hosts;
                                let mut store = hosts_sig.write();
                                if let Some(active_id) = store.active_host_id.clone()
                                  && let Some(h) = store.hosts.iter_mut().find(|h| h.id == active_id)
                                {
                                  h.ssh_target = target;
                                  h.docker_container = container;
                                }
                              }
                              let _ = state.persist_hosts();
                              show_ssh_prompt.set(false);
                              error_msg.set(None);
                              let pref = state.terminal_appearance.peek().external_terminal;
                              launch_external_terminal_async(state, pref, cmd);
                            }
                            Err(err) => error_msg.set(Some(err)),
                          }
                        },
                        {locale.pick("保存并打开", "Save & Open")}
                      }
                      Button {
                        variant: ButtonVariant::Ghost,
                        size: ButtonSize::Xs,
                        onclick: move |_| show_ssh_prompt.set(false),
                        "{locale.t(CopyKey::CommonCancel)}"
                      }
                    }
                  }
                }
              }
            }
          }
          CardContent { class: "p-0",
            {
              let _render_tick = term_output_tick();
              let pal_shared = shared_palette();
              let (is_empty, alt_mode, osc_title, sc_cols, sc_rows, lines) = screen
                .peek()
                .try_borrow()
                .ok()
                .map(|sc| {
                  (
                    sc.is_empty(),
                    sc.in_alt_screen(),
                    sc.title().map(str::to_string),
                    sc.cols(),
                    sc.rows(),
                    sc.rendered_lines_keyed(is_attached),
                  )
                })
                .unwrap_or((true, false, None, DEFAULT_TERM_COLS, DEFAULT_TERM_ROWS, Vec::new()));
              rsx! {
                div {
                  class: "flex items-center justify-between border-b border-white/10 px-4 py-1 text-[11px] opacity-80",
                  style: "{header_css}",
                  span { class: "truncate",
                    if let Some(t) = osc_title {
                      "{t}"
                    } else {
                      {locale.pick(
                        "点击画布直接键入 · 支持 Ctrl+C / Tab / 方向键 / ⌘V 粘贴",
                        "Click canvas to type live · Ctrl+C / Tab / Arrows / ⌘V Paste",
                      )}
                    }
                  }
                  div { class: "flex shrink-0 items-center gap-2 dsh-mono text-[10px]",
                    if alt_mode {
                      span { class: "rounded bg-sky-500/20 px-1.5 py-0.5 text-sky-300", "ALT-SCREEN" }
                    }
                    span { class: "hidden sm:inline opacity-75", "{theme_meta_label}" }
                    span { "{sc_cols}×{sc_rows}" }
                  }
                }
                div {
                  tabindex: "0",
                  role: "textbox",
                  "aria-label": locale.pick("交互式 ANSI 虚拟终端", "Interactive ANSI virtual terminal"),
                  class: "h-[30rem] sm:h-[36rem] xl:h-[42rem] overflow-auto p-4 outline-none focus:ring-1 focus:ring-primary/50 focus:ring-inset select-text",
                  style: "{canvas_css}",
                  onmounted: move |evt: MountedEvent| {
                    term_viewport.set(Some(evt.data()));
                    if is_attached {
                      schedule_remote_fit();
                    }
                  },
                  onresize: move |_: ResizeEvent| {
                    if is_attached {
                      schedule_remote_fit();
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
                    div { class: "opacity-65",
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
                    for row in lines.iter() {
                      TerminalRowView {
                        key: "{row.key}",
                        line: row.line.clone(),
                        palette: pal_shared.clone(),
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

            if show_cmd_bar() {
              div { class: "flex items-center gap-2 border-t border-border bg-card p-2.5",
                Input {
                  size: InputSize::Sm,
                  class: "dsh-mono flex-1",
                  autocapitalize: "none",
                  autocorrect: "off",
                  "spellcheck": "false",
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
}

/// Native Desktop local PTY multi-tab workbench (`T3a`) inheriting the user's real Mac/Linux
/// `$SHELL` (`zsh`, `~/.zshrc`, Starship) and backed by global [`AppState`] persistence so
/// running shells survive navigation and tab switches.
#[component]
pub fn LocalTerminalPanel() -> Element {
  let state = use_context::<AppState>();
  let locale = try_use_context::<AppState>()
    .map(|s| (s.locale)())
    .unwrap_or(Locale::ZhCn);
  let appearance = state.terminal_appearance.read().clone();
  let shared_palette = use_memo(move || {
    SharedPalette(Arc::new(state.terminal_appearance.read().effective_palette()))
  });

  let local_shells = use_signal::<Vec<LocalShellProfile>>(detect_local_shells);
  let mut selected_shell = use_signal(move || {
    local_shells
      .peek()
      .first()
      .map(|s| s.path.clone())
      .unwrap_or_default()
  });
  let mut cwd_input = use_signal(move || {
    let active_term_cwd = state
      .active_local_terminal_id
      .peek()
      .as_deref()
      .and_then(|id| {
        state
          .local_terminals
          .peek()
          .iter()
          .find(|s| s.id == id)
          .map(|s| s.cwd.clone())
      });
    active_term_cwd
      .or_else(|| state.active_local_project.peek().clone())
      .unwrap_or_else(default_local_cwd)
  });
  let sessions = state.local_terminals;
  let mut active_id = state.active_local_terminal_id;
  let term_dims = state.local_terminal_dims;
  let output_tick = state.local_terminal_tick;
  let mut error_msg = state.local_terminal_error;
  let mut term_viewport = use_signal(|| None::<Rc<MountedData>>);
  let mut term_bottom_sentinel = use_signal(|| None::<Rc<MountedData>>);
  let mut term_pinned_bottom = use_signal(|| true);
  let mut cmd_input = use_signal(String::new);
  let mut show_extra_keys = use_signal(|| false);
  let mut show_cmd_bar = use_signal(|| false);

  let mut spawn_local_session = move |target_cwd: Option<String>, reuse_running_same_cwd: bool| {
    let shell_path = {
      let s = selected_shell.peek().trim().to_string();
      (!s.is_empty()).then_some(s)
    };
    if let Ok(new_id) = state.spawn_local_terminal(shell_path, target_cwd, reuse_running_same_cwd) {
      if let Some(actual_cwd) = state
        .local_terminals
        .peek()
        .iter()
        .find(|s| s.id == new_id)
        .map(|s| s.cwd.clone())
      {
        cwd_input.set(actual_cwd);
      }
      term_pinned_bottom.set(true);
    }
  };

  // Consume one-shot directory handoff requests from Files / Preview / Sidebar ("Terminal Here").
  use_effect(move || {
    let pending = (state.pending_local_terminal_cwd)();
    if let Some(dir) = pending {
      let mut sig = state.pending_local_terminal_cwd;
      sig.set(None);
      cwd_input.set(dir.clone());
      if !cfg!(test) {
        spawn_local_session(Some(dir), true);
      }
    }
  });

  let send_local_bytes = move |data: String| {
    state.send_local_terminal_bytes(&data);
  };

  let resize_active_local = move |cols: u16, rows: u16| {
    state.resize_local_terminal(cols, rows);
  };

  let mut fit_gen = use_signal(|| 0u64);

  let fit_local_to_viewport = move || {
    if let Some(el) = term_viewport.peek().clone() {
      spawn(async move {
        if let Ok(rect) = el.get_client_rect().await {
          let app = state.terminal_appearance.peek().clone();
          let (cols, rows) =
            compute_fit_terminal_dims_for(rect.size.width, rect.size.height, &app);
          resize_active_local(cols, rows);
        }
      });
    }
  };

  let mut schedule_local_fit = move || {
    let next = fit_gen.peek().wrapping_add(1);
    fit_gen.set(next);
    spawn(async move {
      dsh_client_rs::transport::sleep(Duration::from_millis(60)).await;
      if *fit_gen.peek() != next {
        return;
      }
      fit_local_to_viewport();
    });
  };

  let local_fit_deps = (
    active_id.read().clone(),
    appearance.font_size_px,
    appearance.line_height_pct,
  );
  use_effect(use_reactive(&local_fit_deps, move |(cur_id, _, _)| {
    if cur_id.is_some() {
      schedule_local_fit();
    }
  }));

  let paste_local_clipboard = move || {
    spawn(async move {
      match clipboard::read_text().await {
        Ok(raw) => {
          let bracketed = state.active_local_terminal_bracketed_paste();
          let payload = format_terminal_paste(&raw, bracketed);
          if !payload.is_empty() {
            send_local_bytes(payload);
          }
        }
        Err(err) => {
          let loc = *state.locale.peek();
          state.notify(
            BannerKind::Error,
            format!("{}{err}", loc.pick("粘贴失败：", "Paste failed: ")),
          );
        }
      }
    });
  };

  let submit_local_command = move || {
    let mut cmd_sig = cmd_input;
    let line = cmd_sig.read().clone();
    cmd_sig.set(String::new());
    send_local_bytes(format!("{line}\r"));
  };

  // Auto-scroll active local terminal to bottom when pinned.
  use_effect(move || {
    let _tick = output_tick();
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

  let _render_tick = output_tick();
  let selected_id = active_id.read().clone();
  let canvas_css = appearance.canvas_style_css();
  let header_css = appearance.header_style_css();
  let ext_btn_label = external_terminal_button_label(appearance.external_terminal, locale);

  let (active_meta, active_is_empty, active_alt, active_title, active_cols, active_rows, active_lines) = {
    let list = sessions.read();
    if let Some(sess) = selected_id
      .as_deref()
      .and_then(|id| list.iter().find(|s| s.id == id))
    {
      let running = sess.exited.is_none();
      let screen_snap = sess.screen.try_borrow().ok().map(|scr| {
        (
          scr.is_empty(),
          scr.in_alt_screen(),
          scr.title().map(str::to_string),
          scr.cols(),
          scr.rows(),
          scr.rendered_lines_keyed(running),
        )
      });
      let (is_empty, in_alt, title, cols, rows, lines): (
        bool,
        bool,
        Option<String>,
        u16,
        u16,
        Vec<KeyedRenderedLine>,
      ) = screen_snap.unwrap_or((true, false, None, sess.cols, sess.rows, Vec::new()));
      (
        Some((
          sess.id.clone(),
          sess.title.clone(),
          sess.cwd.clone(),
          sess.exited,
        )),
        is_empty,
        in_alt,
        title,
        cols,
        rows,
        lines,
      )
    } else {
      (
        None,
        true,
        false,
        None,
        DEFAULT_TERM_COLS,
        DEFAULT_TERM_ROWS,
        Vec::new(),
      )
    }
  };
  let active_running = active_meta.as_ref().is_some_and(|m| m.3.is_none());

  let session_summaries: Vec<(String, String, String, u16, u16, bool)> = sessions
    .read()
    .iter()
    .map(|s| {
      (
        s.id.clone(),
        s.title.clone(),
        s.cwd.clone(),
        s.cols,
        s.rows,
        s.exited.is_none(),
      )
    })
    .collect();
  let saved_local_projects = state.local_projects.read().clone();
  let supports_local_files = state.capabilities().local_workspace_tools;
  let theme_meta_label = format!("{} · {}px", appearance.active_theme_label(), appearance.font_size_px);

  rsx! {
    div { class: "grid gap-4 lg:grid-cols-12",
      // Left local shell launcher & session list
      div { class: "lg:col-span-3 space-y-3",
        Card { class: "shadow-none",
          CardHeader { class: "p-4 pb-2",
            CardTitle { class: "text-sm",
              "{locale.pick(\"本机终端\", \"Local Terminals\")} ({session_summaries.len()})"
            }
            CardDescription { class: "text-xs",
              {locale.pick(
                "直接运行当前电脑的登录 Shell（完整继承本地 ~/.zshrc 与 Starship 配置）。",
                "Runs your local login shell directly (inherits local ~/.zshrc and Starship config).",
              )}
            }
          }
          CardContent { class: "p-4 pt-2 space-y-3",
            div { class: "space-y-2",
              if !local_shells.read().is_empty() {
                NativeSelect {
                  size: NativeSelectSize::Sm,
                  "aria-label": locale.pick("选择本机 Shell", "Select local shell"),
                  on_value_change: move |p: String| selected_shell.set(p),
                  for sh in local_shells.read().iter() {
                    NativeSelectOption {
                      key: "{sh.path}",
                      value: sh.path.clone(),
                      selected: selected_shell() == sh.path,
                      "{sh.name} ({sh.path})"
                    }
                  }
                }
              }
              div { class: "flex items-center gap-1.5",
                Input {
                  size: InputSize::Sm,
                  class: "dsh-mono text-xs flex-1 min-w-0",
                  placeholder: locale.pick("本机启动目录（默认 $HOME）", "Local working directory (default $HOME)"),
                  value: cwd_input(),
                  on_value_change: move |v: String| cwd_input.set(v),
                }
                if can_pick_local_folder() {
                  Button {
                    variant: ButtonVariant::Outline,
                    size: ButtonSize::Xs,
                    class: "whitespace-nowrap shrink-0",
                    title: locale.pick("选择本地项目目录", "Choose local project folder"),
                    onclick: move |_| {
                      let default_dir = cwd_input.peek().clone();
                      let prompt = locale
                        .pick("选择本机终端启动目录", "Choose Local Terminal Working Directory")
                        .to_string();
                      spawn(async move {
                        let res = {
                          #[cfg(not(target_arch = "wasm32"))]
                          {
                            let (tx, rx) = tokio::sync::oneshot::channel();
                            let _ = std::thread::Builder::new()
                              .name("dsh-pick-term-cwd".to_string())
                              .spawn(move || {
                                let _ = tx.send(pick_local_folder(&prompt, Some(&default_dir)));
                              });
                            rx.await
                              .unwrap_or_else(|_| Err("Folder chooser cancelled".to_string()))
                          }
                          #[cfg(target_arch = "wasm32")]
                          {
                            pick_local_folder(&prompt, Some(&default_dir))
                          }
                        };
                        match res {
                          Ok(Some(folder)) => {
                            let clean = state
                              .add_or_select_local_project(&folder)
                              .unwrap_or(folder);
                            cwd_input.set(clean.clone());
                            spawn_local_session(Some(clean), false);
                          }
                          Ok(None) => {}
                          Err(err) => error_msg.set(Some(err)),
                        }
                      });
                    },
                    {locale.pick("选目录…", "Browse…")}
                  }
                }
              }
              div { class: "flex flex-wrap items-center gap-2",
                Button {
                  variant: ButtonVariant::Primary,
                  size: ButtonSize::Sm,
                  class: "flex-1 whitespace-nowrap",
                  onclick: move |_| {
                    let cwd = {
                      let c = cwd_input.read().trim().to_string();
                      (!c.is_empty()).then_some(c)
                    };
                    if let Some(ref c) = cwd {
                      let _ = state.add_or_select_local_project(c);
                    }
                    spawn_local_session(cwd, false);
                  },
                  {locale.pick("+ 新建本机终端", "+ New Local Terminal")}
                }
                if can_open_external_terminal() {
                  Button {
                    variant: ButtonVariant::Outline,
                    size: ButtonSize::Sm,
                    class: "whitespace-nowrap shrink-0",
                    onclick: move |_| {
                      let cwd = cwd_input.read().clone();
                      let pref = state.terminal_appearance.peek().external_terminal;
                      match build_local_terminal_command(&cwd) {
                        Ok(cmd) => launch_external_terminal_async(state, pref, cmd),
                        Err(err) => error_msg.set(Some(err)),
                      }
                    },
                    "{ext_btn_label}"
                  }
                }
              }
            }

            if !saved_local_projects.is_empty() {
              div { class: "space-y-1 border-t border-border pt-2.5",
                div { class: "text-[11px] font-medium text-muted-foreground",
                  {locale.pick("本地项目快捷启动", "Local Projects Quick Launch")}
                }
                div { class: "space-y-1 max-h-36 overflow-y-auto",
                  for proj in saved_local_projects.iter().take(8) {
                    {
                      let p_term = proj.clone();
                      let p_files = proj.clone();
                      let pname = local_project_name(proj);
                      rsx! {
                        div {
                          key: "lp-{proj}",
                          class: "flex items-center justify-between gap-1 rounded border border-border/70 bg-muted/20 px-2 py-1 text-xs",
                          button {
                            r#type: "button",
                            class: "min-w-0 flex-1 truncate text-left hover:text-primary transition-colors",
                            title: "{proj}",
                            onclick: move |_| {
                              let _ = state.add_or_select_local_project(&p_term);
                              spawn_local_session(Some(p_term.clone()), true);
                            },
                            div { class: "truncate font-medium text-foreground", "📁 {pname}" }
                            div { class: "truncate dsh-mono text-[10px] text-muted-foreground", "{proj}" }
                          }
                          if supports_local_files {
                            Button {
                              variant: ButtonVariant::Ghost,
                              size: ButtonSize::Xs,
                              class: "px-1.5 whitespace-nowrap shrink-0",
                              title: locale.pick("浏览本地文件", "Browse local files"),
                              onclick: move |_| state.open_local_files_at(p_files.clone()),
                              {locale.pick("文件", "Files")}
                            }
                          }
                        }
                      }
                    }
                  }
                }
              }
            }

            if session_summaries.is_empty() {
              div { class: "rounded-md border border-dashed border-border p-4 text-center text-xs text-muted-foreground",
                {locale.pick(
                  "点击「+ 新建本机终端」即可在应用内启动本机 Zsh / Starship；也可直接点右侧按钮在外部 iTerm2 / Terminal 打开。",
                  "Click \"+ New Local Terminal\" to launch your local Zsh / Starship inside the app, or open externally in iTerm2 / Terminal.",
                )}
              }
            } else {
              div { class: "space-y-1.5",
                for (id, title, cwd, cols, rows, running) in session_summaries.iter() {
                  {
                    let tid = id.clone();
                    let is_sel = selected_id.as_deref() == Some(id.as_str());
                    let cls = if is_sel {
                      "flex w-full items-center justify-between gap-2 rounded-md border border-primary/50 bg-accent px-2.5 py-2 text-left text-xs"
                    } else {
                      "flex w-full items-center justify-between gap-2 rounded-md border border-border bg-card px-2.5 py-2 text-left text-xs hover:bg-accent/50 transition-colors"
                    };
                    rsx! {
                      button {
                        key: "{id}",
                        r#type: "button",
                        class: "{cls}",
                        onclick: move |_| active_id.set(Some(tid.clone())),
                        div { class: "min-w-0 space-y-0.5",
                          div { class: "truncate font-medium text-foreground", "{title}" }
                          div { class: "truncate dsh-mono text-[10px] text-muted-foreground",
                            "{cwd} · {cols}x{rows}"
                          }
                        }
                        Badge {
                          variant: if *running { BadgeVariant::Success } else { BadgeVariant::Secondary },
                          style: BadgeStyle::Soft,
                          size: BadgeSize::Xs,
                          if *running { "running" } else { "exited" }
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

      // Right local PTY viewport
      div { class: "lg:col-span-9 space-y-3",
        if let Some(err) = error_msg.read().clone() {
          Alert { variant: AlertVariant::Destructive, style: AlertStyle::Soft, class: "p-3",
            AlertDescription { class: "text-xs", "{err}" }
          }
        }

        Card { class: "shadow-none overflow-hidden",
          CardHeader { class: "px-3 py-2.5 border-b border-border",
            div { class: "flex flex-wrap items-center justify-between gap-2",
              div { class: "min-w-0 flex items-center gap-2",
                if let Some((_id, title, cwd, exited)) = &active_meta {
                  span { class: "truncate text-sm font-semibold text-foreground", "{title}" }
                  Badge {
                    variant: if exited.is_none() { BadgeVariant::Success } else { BadgeVariant::Secondary },
                    style: BadgeStyle::Soft,
                    size: BadgeSize::Xs,
                    if let Some(code) = exited {
                      if let Some(c) = code {
                        "exited ({c})"
                      } else {
                        "exited"
                      }
                    } else {
                      "local"
                    }
                  }
                  span { class: "hidden sm:inline truncate dsh-mono text-[11px] text-muted-foreground max-w-52",
                    "{cwd}"
                  }
                } else {
                  span { class: "text-sm font-semibold text-muted-foreground",
                    {locale.pick("未打开本机终端", "No local terminal open")}
                  }
                }
              }

              if let Some((cur_id, _title, cur_cwd, _exited)) = active_meta.clone() {
                {
                  let close_id = cur_id.clone();
                  let clear_id = cur_id.clone();
                  let copy_id = cur_id.clone();
                  let files_cwd = cur_cwd.clone();
                  let finder_cwd = cur_cwd.clone();
                  rsx! {
                    div { class: "flex flex-wrap items-center gap-1.5",
                      if supports_local_files {
                        Button {
                          variant: ButtonVariant::Secondary,
                          size: ButtonSize::Xs,
                          class: "whitespace-nowrap shrink-0",
                          onclick: move |_| state.open_local_files_at(files_cwd.clone()),
                          {locale.pick("浏览文件", "Browse Files")}
                        }
                        Button {
                          variant: ButtonVariant::Outline,
                          size: ButtonSize::Xs,
                          class: "whitespace-nowrap shrink-0",
                          onclick: move |_| {
                            let _ = reveal_in_finder(&finder_cwd);
                          },
                          "Finder"
                        }
                      }
                      if can_open_external_terminal() {
                        Button {
                          variant: ButtonVariant::Outline,
                          size: ButtonSize::Xs,
                          class: "whitespace-nowrap shrink-0",
                          onclick: move |_| {
                            let pref = state.terminal_appearance.peek().external_terminal;
                            match build_local_terminal_command(&cur_cwd) {
                              Ok(cmd) => launch_external_terminal_async(state, pref, cmd),
                              Err(err) => error_msg.set(Some(err)),
                            }
                          },
                          "{ext_btn_label}"
                        }
                      }
                      Button {
                        variant: ButtonVariant::Outline,
                        size: ButtonSize::Xs,
                        class: "whitespace-nowrap shrink-0",
                        disabled: !active_running,
                        onclick: move |_| fit_local_to_viewport(),
                        {locale.pick("适配窗口", "Fit")}
                      }
                      Button {
                        variant: ButtonVariant::Outline,
                        size: ButtonSize::Xs,
                        class: "whitespace-nowrap shrink-0",
                        disabled: !active_running,
                        onclick: move |_| paste_local_clipboard(),
                        {locale.pick("粘贴", "Paste")}
                      }
                      Button {
                        variant: ButtonVariant::Outline,
                        size: ButtonSize::Xs,
                        class: "whitespace-nowrap shrink-0",
                        disabled: !active_running,
                        onclick: move |_| send_local_bytes("\x03".to_string()),
                        "Ctrl+C"
                      }
                      Button {
                        variant: ButtonVariant::Ghost,
                        size: ButtonSize::Xs,
                        class: "whitespace-nowrap shrink-0",
                        onclick: move |_| {
                          let text = sessions
                            .peek()
                            .iter()
                            .find(|s| s.id == copy_id)
                            .and_then(|s| s.screen.try_borrow().ok().map(|scr| scr.plain_text()))
                            .unwrap_or_default();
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
                        onclick: move |_| {
                          state.clear_local_terminal(&clear_id);
                        },
                        {locale.pick("清屏", "Clear")}
                      }
                      Button {
                        variant: if show_extra_keys() { ButtonVariant::Secondary } else { ButtonVariant::Ghost },
                        size: ButtonSize::Xs,
                        class: "whitespace-nowrap shrink-0",
                        onclick: move |_| {
                          let cur = *show_extra_keys.peek();
                          show_extra_keys.set(!cur);
                        },
                        {locale.pick("按键/尺寸", "Keys/Size")}
                      }
                      Button {
                        variant: ButtonVariant::Destructive,
                        size: ButtonSize::Xs,
                        class: "whitespace-nowrap shrink-0",
                        onclick: move |_| {
                          state.close_local_terminal(&close_id);
                        },
                        {locale.pick("关闭", "Close")}
                      }
                    }
                  }
                }
              }
            }

            if show_extra_keys() && active_meta.is_some() {
              {
                let (cur_cols, cur_rows) = term_dims();
                let size_key = format!("{cur_cols}x{cur_rows}");
                rsx! {
                  div { class: "mt-2 flex flex-wrap items-center gap-1.5 border-t border-border/60 pt-2",
                    div { class: "w-24",
                      NativeSelect {
                        size: NativeSelectSize::Sm,
                        "aria-label": locale.pick("终端尺寸", "Terminal size"),
                        on_value_change: move |val: String| {
                          if let Some((c_s, r_s)) = val.split_once('x')
                            && let (Ok(c), Ok(r)) = (c_s.parse::<u16>(), r_s.parse::<u16>())
                          {
                            resize_active_local(c, r);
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
                      disabled: !active_running,
                      onclick: move |_| send_local_bytes("\x04".to_string()),
                      "Ctrl+D"
                    }
                    Button {
                      variant: ButtonVariant::Outline,
                      size: ButtonSize::Xs,
                      disabled: !active_running,
                      onclick: move |_| send_local_bytes("\t".to_string()),
                      "Tab"
                    }
                    Button {
                      variant: ButtonVariant::Outline,
                      size: ButtonSize::Xs,
                      disabled: !active_running,
                      onclick: move |_| send_local_bytes("\x1b[A".to_string()),
                      "↑"
                    }
                    Button {
                      variant: ButtonVariant::Outline,
                      size: ButtonSize::Xs,
                      disabled: !active_running,
                      onclick: move |_| send_local_bytes("\x1b[B".to_string()),
                      "↓"
                    }
                    Button {
                      variant: if show_cmd_bar() { ButtonVariant::Secondary } else { ButtonVariant::Outline },
                      size: ButtonSize::Xs,
                      class: "whitespace-nowrap shrink-0",
                      onclick: move |_| {
                        let cur = *show_cmd_bar.peek();
                        show_cmd_bar.set(!cur);
                      },
                      if show_cmd_bar() {
                        {locale.pick("隐藏命令输入栏", "Hide Command Bar")}
                      } else {
                        {locale.pick("显示命令输入栏", "Show Command Bar")}
                      }
                    }
                  }
                }
              }
            }
          }

          CardContent { class: "p-0",
            div {
              class: "flex items-center justify-between border-b border-white/10 px-4 py-1 text-[11px] opacity-80",
              style: "{header_css}",
              span { class: "truncate",
                if let Some(t) = active_title {
                  "{t}"
                } else {
                  {locale.pick(
                    "本机登录 Shell · 点击画布直接键入（完整继承 ~/.zshrc 与 Starship）",
                    "Local login shell · Click canvas to type live (inherits ~/.zshrc & Starship)",
                  )}
                }
              }
              div { class: "flex shrink-0 items-center gap-2 dsh-mono text-[10px]",
                if active_alt {
                  span { class: "rounded bg-sky-500/20 px-1.5 py-0.5 text-sky-300", "ALT-SCREEN" }
                }
                span { class: "hidden sm:inline opacity-75", "{theme_meta_label}" }
                span { "{active_cols}×{active_rows}" }
              }
            }

            div {
              tabindex: "0",
              role: "textbox",
              "aria-label": locale.pick("交互式本机 PTY 终端", "Interactive local PTY terminal"),
              class: "h-[30rem] sm:h-[36rem] xl:h-[42rem] overflow-auto p-4 outline-none focus:ring-1 focus:ring-primary/50 focus:ring-inset select-text",
              style: "{canvas_css}",
              onmounted: move |evt: MountedEvent| {
                term_viewport.set(Some(evt.data()));
                if active_running {
                  schedule_local_fit();
                }
              },
              onresize: move |_: ResizeEvent| {
                if active_running {
                  schedule_local_fit();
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
                if !active_running {
                  return;
                }
                evt.prevent_default();
                paste_local_clipboard();
              },
              onkeydown: move |evt: KeyboardEvent| {
                if !active_running {
                  return;
                }
                let is_paste = matches!(&evt.key(), Key::Character(c) if c.eq_ignore_ascii_case("v"))
                  && (evt.modifiers().meta()
                    || (evt.modifiers().ctrl() && evt.modifiers().shift()));
                if is_paste {
                  evt.prevent_default();
                  paste_local_clipboard();
                  return;
                }
                if let Some(seq) = encode_terminal_key(&evt.key(), evt.modifiers()) {
                  evt.prevent_default();
                  send_local_bytes(seq);
                }
              },
              if active_is_empty {
                div { class: "opacity-65",
                  if active_running {
                    {locale.pick(
                      "(本机 PTY 正在初始化 Shell 与 Starship...)",
                      "(Initializing local shell and Starship prompt...)",
                    )}
                  } else {
                    {locale.pick(
                      "(请在左侧点击「+ 新建本机终端」启动本机 Zsh / Bash)",
                      "(Click \"+ New Local Terminal\" on the left to start your local Zsh / Bash)",
                    )}
                  }
                }
              } else {
                {
                  let pal_shared = shared_palette();
                  rsx! {
                    for row in active_lines.iter() {
                      TerminalRowView {
                        key: "local-{row.key}",
                        line: row.line.clone(),
                        palette: pal_shared.clone(),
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

            if show_cmd_bar() {
              div { class: "flex items-center gap-2 border-t border-border bg-card p-2.5",
                Input {
                  size: InputSize::Sm,
                  class: "dsh-mono flex-1",
                  placeholder: locale.pick(
                    "输入本机 Shell 命令并按 Enter 执行...",
                    "Enter a local shell command and press Enter...",
                  ),
                  disabled: !active_running,
                  value: cmd_input(),
                  on_value_change: move |v: String| cmd_input.set(v),
                  onkeydown: move |evt: KeyboardEvent| {
                    if evt.key() == Key::Enter {
                      evt.prevent_default();
                      submit_local_command();
                    }
                  },
                }
                Button {
                  variant: ButtonVariant::Primary,
                  size: ButtonSize::Sm,
                  class: "whitespace-nowrap shrink-0",
                  disabled: !active_running,
                  onclick: move |_| submit_local_command(),
                  {locale.pick("执行", "Run")}
                }
              }
            }
          }
        }
      }
    }
  }
}

/// Preset pixel heights for the collapsible bottom Quick Local Terminal drawer.
pub const QUICK_TERMINAL_HEIGHTS: [u16; 3] = [220, 280, 420];

/// Cycle to the next preset height for the collapsible bottom Quick Local Terminal drawer.
pub fn next_quick_terminal_height(current: u16) -> u16 {
  match QUICK_TERMINAL_HEIGHTS.iter().position(|&h| h == current) {
    Some(idx) => QUICK_TERMINAL_HEIGHTS[(idx + 1) % QUICK_TERMINAL_HEIGHTS.len()],
    None => QUICK_TERMINAL_HEIGHTS[1],
  }
}

/// IDE-style collapsible bottom Quick Local Terminal drawer (`Ctrl+\``) sharing the exact
/// same root-scoped [`AppState::local_terminals`] sessions as [`LocalTerminalPanel`].
#[component]
pub fn QuickLocalTerminalDrawer() -> Element {
  let state = use_context::<AppState>();
  let locale = (state.locale)();
  let appearance = state.terminal_appearance.read().clone();
  let shared_palette = use_memo(move || {
    SharedPalette(Arc::new(state.terminal_appearance.read().effective_palette()))
  });

  let sessions = state.local_terminals;
  let mut active_id = state.active_local_terminal_id;
  let output_tick = state.local_terminal_tick;
  let mut drawer_height = state.quick_terminal_height_px;
  let mut term_viewport = use_signal(|| None::<Rc<MountedData>>);
  let mut term_bottom_sentinel = use_signal(|| None::<Rc<MountedData>>);
  let mut term_pinned_bottom = use_signal(|| true);
  let mut fit_gen = use_signal(|| 0u64);

  let fit_drawer_to_viewport = move || {
    if let Some(el) = term_viewport.peek().clone() {
      spawn(async move {
        if let Ok(rect) = el.get_client_rect().await {
          let app = state.terminal_appearance.peek().clone();
          let (cols, rows) =
            compute_fit_terminal_dims_for(rect.size.width, rect.size.height, &app);
          state.resize_local_terminal(cols, rows);
        }
      });
    }
  };

  let mut schedule_drawer_fit = move || {
    let next = fit_gen.peek().wrapping_add(1);
    fit_gen.set(next);
    spawn(async move {
      dsh_client_rs::transport::sleep(Duration::from_millis(60)).await;
      if *fit_gen.peek() != next {
        return;
      }
      fit_drawer_to_viewport();
    });
  };

  let fit_deps = (
    active_id.read().clone(),
    drawer_height(),
    appearance.font_size_px,
    appearance.line_height_pct,
  );
  use_effect(use_reactive(&fit_deps, move |(cur_id, _, _, _)| {
    if cur_id.is_some() {
      schedule_drawer_fit();
    }
  }));

  let paste_drawer_clipboard = move || {
    spawn(async move {
      match clipboard::read_text().await {
        Ok(raw) => {
          let bracketed = state.active_local_terminal_bracketed_paste();
          let payload = format_terminal_paste(&raw, bracketed);
          if !payload.is_empty() {
            state.send_local_terminal_bytes(&payload);
          }
        }
        Err(err) => {
          let loc = *state.locale.peek();
          state.notify(
            BannerKind::Error,
            format!("{}{err}", loc.pick("粘贴失败：", "Paste failed: ")),
          );
        }
      }
    });
  };

  // Keep pinned bottom scroll synced with live PTY output.
  use_effect(move || {
    let _tick = output_tick();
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

  let _render_tick = output_tick();
  let selected_id = active_id.read().clone();
  let height_px = drawer_height();
  let canvas_css = appearance.canvas_style_css();
  let ext_btn_label = external_terminal_button_label(appearance.external_terminal, locale);

  let (active_meta, active_is_empty, active_cols, active_rows, active_lines) = {
    let list = sessions.read();
    let target = selected_id
      .as_deref()
      .and_then(|id| list.iter().find(|s| s.id == id))
      .or_else(|| list.first());
    if let Some(sess) = target {
      let running = sess.exited.is_none();
      let screen_snap = sess.screen.try_borrow().ok().map(|scr| {
        (
          scr.is_empty(),
          scr.cols(),
          scr.rows(),
          scr.rendered_lines_keyed(running),
        )
      });
      let (is_empty, cols, rows, lines) =
        screen_snap.unwrap_or((true, sess.cols, sess.rows, Vec::new()));
      (
        Some((sess.id.clone(), sess.title.clone(), sess.cwd.clone(), sess.exited)),
        is_empty,
        cols,
        rows,
        lines,
      )
    } else {
      (None, true, DEFAULT_TERM_COLS, DEFAULT_TERM_ROWS, Vec::new())
    }
  };
  let active_running = active_meta.as_ref().is_some_and(|m| m.3.is_none());
  let session_tabs: Vec<(String, String, String, bool)> = sessions
    .read()
    .iter()
    .map(|s| {
      (
        s.id.clone(),
        s.title.clone(),
        s.cwd.clone(),
        s.exited.is_none(),
      )
    })
    .collect();
  let pal_shared = shared_palette();

  rsx! {
    section {
      "aria-label": locale.pick("底部快捷本机终端", "Bottom Quick Local Terminal"),
      class: "flex shrink-0 flex-col border-t border-border bg-card shadow-sm",
      // Compact drawer header bar
      div { class: "flex h-9 shrink-0 items-center justify-between gap-2 border-b border-border bg-muted/30 px-2.5",
        div { class: "flex min-w-0 flex-1 items-center gap-1 overflow-x-auto",
          span { class: "shrink-0 dsh-mono text-[11px] font-semibold text-muted-foreground pr-1",
            ">_"
          }
          for (id, title, cwd, running) in session_tabs.iter() {
            {
              let tid_sel = id.clone();
              let tid_close = id.clone();
              let is_sel = active_meta.as_ref().is_some_and(|m| m.0 == *id);
              let short_dir = local_project_name(cwd);
              let tab_cls = if is_sel {
                "inline-flex shrink-0 items-center gap-1.5 rounded border border-primary/40 bg-background px-2 py-0.5 text-[11px] font-medium text-foreground"
              } else {
                "inline-flex shrink-0 items-center gap-1.5 rounded border border-transparent px-2 py-0.5 text-[11px] text-muted-foreground hover:bg-background/60 hover:text-foreground"
              };
              let dot_cls = if *running {
                "h-1.5 w-1.5 rounded-full bg-emerald-500"
              } else {
                "h-1.5 w-1.5 rounded-full bg-muted-foreground/50"
              };
              rsx! {
                div { key: "qtab-{id}", class: "{tab_cls}",
                  button {
                    r#type: "button",
                    class: "inline-flex items-center gap-1.5 max-w-44 truncate",
                    title: "{cwd}",
                    onclick: move |_| active_id.set(Some(tid_sel.clone())),
                    span { class: "{dot_cls}" }
                    span { class: "truncate", "{title} · {short_dir}" }
                  }
                  button {
                    r#type: "button",
                    class: "rounded px-0.5 text-[10px] text-muted-foreground hover:bg-destructive/15 hover:text-destructive",
                    title: locale.pick("关闭此终端", "Close terminal"),
                    onclick: move |_| state.close_local_terminal(&tid_close),
                    "×"
                  }
                }
              }
            }
          }
          Button {
            variant: ButtonVariant::Ghost,
            size: ButtonSize::Xs,
            class: "h-6 px-1.5 text-xs shrink-0 whitespace-nowrap",
            title: locale.pick("新建本机终端（当前项目目录）", "New local terminal in active project directory"),
            onclick: move |_| {
              let cwd = state
                .active_local_project
                .peek()
                .clone()
                .unwrap_or_else(default_local_cwd);
              let _ = state.spawn_local_terminal(None, Some(cwd), false);
              term_pinned_bottom.set(true);
            },
            "+"
          }
        }

        div { class: "flex shrink-0 items-center gap-1",
          if let Some((cur_id, _title, cur_cwd, _exited)) = active_meta.clone() {
            {
              let clear_id = cur_id.clone();
              let ext_cwd = cur_cwd.clone();
              rsx! {
                span {
                  class: "hidden xl:inline truncate dsh-mono text-[10px] text-muted-foreground max-w-48 pr-1",
                  title: "{cur_cwd}",
                  "{cur_cwd} · {active_cols}×{active_rows}"
                }
                Button {
                  variant: ButtonVariant::Ghost,
                  size: ButtonSize::Xs,
                  class: "h-6 px-1.5 text-[11px] whitespace-nowrap",
                  disabled: !active_running,
                  onclick: move |_| paste_drawer_clipboard(),
                  {locale.pick("粘贴", "Paste")}
                }
                Button {
                  variant: ButtonVariant::Ghost,
                  size: ButtonSize::Xs,
                  class: "h-6 px-1.5 text-[11px] whitespace-nowrap",
                  disabled: !active_running,
                  onclick: move |_| state.send_local_terminal_bytes("\x03"),
                  "Ctrl+C"
                }
                Button {
                  variant: ButtonVariant::Ghost,
                  size: ButtonSize::Xs,
                  class: "h-6 px-1.5 text-[11px] whitespace-nowrap",
                  onclick: move |_| state.clear_local_terminal(&clear_id),
                  {locale.pick("清屏", "Clear")}
                }
                if can_open_external_terminal() {
                  Button {
                    variant: ButtonVariant::Ghost,
                    size: ButtonSize::Xs,
                    class: "hidden md:inline-flex h-6 px-1.5 text-[11px] whitespace-nowrap",
                    onclick: move |_| {
                      let pref = state.terminal_appearance.peek().external_terminal;
                      if let Ok(cmd) = build_local_terminal_command(&ext_cwd) {
                        launch_external_terminal_async(state, pref, cmd);
                      }
                    },
                    "{ext_btn_label}"
                  }
                }
              }
            }
          }
          Button {
            variant: ButtonVariant::Ghost,
            size: ButtonSize::Xs,
            class: "h-6 px-1.5 text-[11px] whitespace-nowrap",
            title: locale.pick("切换抽屉高度", "Cycle drawer height"),
            onclick: move |_| {
              let next = next_quick_terminal_height(*drawer_height.peek());
              drawer_height.set(next);
            },
            "{height_px}px"
          }
          Button {
            variant: ButtonVariant::Ghost,
            size: ButtonSize::Xs,
            class: "h-6 px-1.5 text-[11px] whitespace-nowrap",
            title: locale.pick("在完整终端页打开", "Expand to full Terminal view"),
            onclick: move |_| {
              let mut open_sig = state.quick_terminal_open;
              open_sig.set(false);
              let mut tab_sig = state.preferred_runtime_tab;
              tab_sig.set("local".to_string());
              let mut nav_sig = state.nav;
              nav_sig.set(NavSection::Runtime);
            },
            {locale.pick("全屏页", "Expand")}
          }
          Button {
            variant: ButtonVariant::Ghost,
            size: ButtonSize::Xs,
            class: "h-6 px-1.5 text-[11px] whitespace-nowrap",
            title: locale.pick("隐藏抽屉（终端保持后台运行，⌃` 重新打开）", "Hide drawer (keeps PTY running, press ⌃` to reopen)"),
            onclick: move |_| {
              let mut open_sig = state.quick_terminal_open;
              open_sig.set(false);
            },
            "✕"
          }
        }
      }

      // Live interactive PTY canvas
      div {
        tabindex: "0",
        role: "textbox",
        "aria-label": locale.pick("底部快捷本机 PTY 终端", "Bottom quick local PTY terminal"),
        class: "overflow-auto px-3 py-2 outline-none focus:ring-1 focus:ring-primary/50 focus:ring-inset select-text",
        style: "height:{height_px}px;{canvas_css}",
        onmounted: move |evt: MountedEvent| {
          term_viewport.set(Some(evt.data()));
          if active_running {
            schedule_drawer_fit();
          }
        },
        onresize: move |_: ResizeEvent| {
          if active_running {
            schedule_drawer_fit();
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
          if !active_running {
            return;
          }
          evt.prevent_default();
          paste_drawer_clipboard();
        },
        onkeydown: move |evt: KeyboardEvent| {
          if !active_running {
            return;
          }
          let is_paste = matches!(&evt.key(), Key::Character(c) if c.eq_ignore_ascii_case("v"))
            && (evt.modifiers().meta()
              || (evt.modifiers().ctrl() && evt.modifiers().shift()));
          if is_paste {
            evt.prevent_default();
            paste_drawer_clipboard();
            return;
          }
          if let Some(seq) = encode_terminal_key(&evt.key(), evt.modifiers()) {
            evt.prevent_default();
            state.send_local_terminal_bytes(&seq);
          }
        },
        if active_is_empty {
          div { class: "opacity-65 text-xs",
            if active_running {
              {locale.pick(
                "(本机快捷终端正在启动 Shell 与 Starship...)",
                "(Starting local quick terminal shell and Starship...)",
              )}
            } else {
              {locale.pick(
                "(点击左上角 + 在当前项目目录新建本机终端，按 ⌃` 可随时折叠/展开)",
                "(Click + above to start a local shell in the active project, or press ⌃` to toggle)",
              )}
            }
          }
        } else {
          for row in active_lines.iter() {
            TerminalRowView {
              key: "qdraw-{row.key}",
              line: row.line.clone(),
              palette: pal_shared.clone(),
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
}

#[component]
pub fn JobsPanel(session_id: String) -> Element {
  let state = use_context::<AppState>();
  let locale = try_use_context::<AppState>()
    .map(|s| (s.locale)())
    .unwrap_or(Locale::ZhCn);
  let conn_seq = (state.connection_seq)();
  let appearance = state.terminal_appearance.read().clone();
  let job_canvas_css = appearance.canvas_style_css();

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
            pre {
              class: "h-80 sm:h-96 overflow-auto p-3.5 whitespace-pre-wrap break-words",
              style: "{job_canvas_css}",
              if job_chunks.read().is_empty() {
                {locale.pick("(暂无输出日志)", "(No output logs yet)")}
              } else {
                for (i, ch) in job_chunks.read().iter().enumerate() {
                  {
                    let cls = match ch.channel.as_deref() {
                      Some("stderr") => "text-[#FCA5A5]",
                      Some("log") => "text-[#93C5FD]",
                      _ => "",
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
    assert!((90..=140).contains(&c));
    assert!((20..=32).contains(&r));

    let large_font = TerminalAppearance {
      font_size_px: 18,
      line_height_pct: 140,
      ..TerminalAppearance::default()
    };
    let (c_big, r_big) = compute_fit_terminal_dims_for(900.0, 440.0, &large_font);
    assert!(c_big < c);
    assert!(r_big < r);

    assert_eq!(
      normalize_terminal_paste("echo hi\r\necho bye\n\0ok"),
      "echo hi\recho bye\rok"
    );
    assert_eq!(
      format_terminal_paste("line1\nline2", false),
      "line1\rline2"
    );
    assert_eq!(
      format_terminal_paste("line1\r\nline2", true),
      "\x1b[200~line1\rline2\x1b[201~"
    );
    // Embedded bracketed-paste end markers are stripped to prevent paste-escape injection.
    assert_eq!(
      format_terminal_paste("safe\x1b[201~evil\x1b[200~", true),
      "\x1b[200~safeevil\x1b[201~"
    );

    assert_eq!(next_quick_terminal_height(220), 280);
    assert_eq!(next_quick_terminal_height(280), 420);
    assert_eq!(next_quick_terminal_height(420), 220);
    assert_eq!(next_quick_terminal_height(999), 280);
  }
}
