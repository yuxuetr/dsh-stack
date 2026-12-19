//! Native desktop window configuration, standard macOS AppKit menu bar (`muda`),
//! and cross-target launcher bridge.

use crate::i18n::Locale;
use crate::terminal_theme::ExternalTerminalApp;

/// Whether the current build uses the unified transparent macOS desktop titlebar.
pub const fn has_macos_unified_titlebar() -> bool {
  cfg!(all(feature = "desktop", target_os = "macos"))
}

/// Logical actions triggered from the native desktop menu bar / tray (and mirrored by shortcuts).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopMenuAction {
  ShowMainWindow,
  QuitApp,
  NewSession,
  OpenLocalFolder,
  CommandPalette,
  ShowShortcuts,
  RefreshSnapshot,
  Reconnect,
  NavChat,
  NavFiles,
  NavRuntime,
  NavSchedule,
  NavExtensions,
  NavSettings,
  NavHosts,
  CycleTheme,
  ToggleLocale,
  ToggleQuickTerminal,
}

pub const MENU_TRAY_SHOW_WINDOW: &str = "dsh.tray.show-window";
pub const MENU_TRAY_QUIT: &str = "dsh.tray.quit";
pub const MENU_NEW_SESSION: &str = "dsh.file.new-session";
pub const MENU_OPEN_LOCAL_FOLDER: &str = "dsh.file.open-local-folder";
pub const MENU_COMMAND_PALETTE: &str = "dsh.file.command-palette";
pub const MENU_SHOW_SHORTCUTS: &str = "dsh.help.shortcuts";
pub const MENU_REFRESH: &str = "dsh.file.refresh";
pub const MENU_RECONNECT: &str = "dsh.file.reconnect";
pub const MENU_NAV_CHAT: &str = "dsh.nav.chat";
pub const MENU_NAV_FILES: &str = "dsh.nav.files";
pub const MENU_NAV_RUNTIME: &str = "dsh.nav.runtime";
pub const MENU_NAV_SCHEDULE: &str = "dsh.nav.schedule";
pub const MENU_NAV_EXTENSIONS: &str = "dsh.nav.extensions";
pub const MENU_NAV_SETTINGS: &str = "dsh.nav.settings";
pub const MENU_NAV_HOSTS: &str = "dsh.nav.hosts";
pub const MENU_CYCLE_THEME: &str = "dsh.view.cycle-theme";
pub const MENU_TOGGLE_LOCALE: &str = "dsh.view.toggle-locale";
pub const MENU_TOGGLE_QUICK_TERMINAL: &str = "dsh.view.toggle-quick-terminal";

/// Map a `muda::MenuId` string to a typed `DesktopMenuAction`.
pub fn parse_menu_action(id: &str) -> Option<DesktopMenuAction> {
  match id {
    MENU_TRAY_SHOW_WINDOW => Some(DesktopMenuAction::ShowMainWindow),
    MENU_TRAY_QUIT => Some(DesktopMenuAction::QuitApp),
    MENU_NEW_SESSION => Some(DesktopMenuAction::NewSession),
    MENU_OPEN_LOCAL_FOLDER => Some(DesktopMenuAction::OpenLocalFolder),
    MENU_COMMAND_PALETTE => Some(DesktopMenuAction::CommandPalette),
    MENU_SHOW_SHORTCUTS => Some(DesktopMenuAction::ShowShortcuts),
    MENU_REFRESH => Some(DesktopMenuAction::RefreshSnapshot),
    MENU_RECONNECT => Some(DesktopMenuAction::Reconnect),
    MENU_NAV_CHAT => Some(DesktopMenuAction::NavChat),
    MENU_NAV_FILES => Some(DesktopMenuAction::NavFiles),
    MENU_NAV_RUNTIME => Some(DesktopMenuAction::NavRuntime),
    MENU_NAV_SCHEDULE => Some(DesktopMenuAction::NavSchedule),
    MENU_NAV_EXTENSIONS => Some(DesktopMenuAction::NavExtensions),
    MENU_NAV_SETTINGS => Some(DesktopMenuAction::NavSettings),
    MENU_NAV_HOSTS => Some(DesktopMenuAction::NavHosts),
    MENU_CYCLE_THEME => Some(DesktopMenuAction::CycleTheme),
    MENU_TOGGLE_LOCALE => Some(DesktopMenuAction::ToggleLocale),
    MENU_TOGGLE_QUICK_TERMINAL => Some(DesktopMenuAction::ToggleQuickTerminal),
    _ => None,
  }
}

/// Validate that an external URL uses an explicit safe browser scheme (`http://`, `https://`, `mailto:`)
/// with no control characters or whitespace injection.
pub fn is_safe_external_url(raw: &str) -> bool {
  let trimmed = raw.trim();
  if trimmed.is_empty()
    || trimmed.len() > 4096
    || trimmed
      .chars()
      .any(|c| c.is_control() || c.is_whitespace())
  {
    return false;
  }
  let lower = trimmed.to_ascii_lowercase();
  lower.starts_with("https://")
    || lower.starts_with("http://")
    || lower.starts_with("mailto:")
}

/// Check whether a non-Dioxus in-WebView navigation URL should be allowed (e.g. inline PDF/image previews).
pub fn is_allowed_webview_navigation(url: &str) -> bool {
  url == "about:blank"
    || url.starts_with("blob:")
    || url.starts_with("data:application/pdf;")
    || url.starts_with("data:image/")
}

/// Validate that a local filesystem path is non-empty and free of control characters before passing to Finder.
pub fn is_safe_local_reveal_path(path: &str) -> bool {
  let trimmed = path.trim();
  !trimmed.is_empty() && !trimmed.chars().any(char::is_control)
}

/// Strictly quote a string for POSIX sh/zsh/bash single-quoted argument safety.
pub fn shell_single_quote(raw: &str) -> String {
  let mut out = String::with_capacity(raw.len() + 2);
  out.push('\'');
  for ch in raw.chars() {
    if ch == '\'' {
      out.push_str("'\\''");
    } else {
      out.push(ch);
    }
  }
  out.push('\'');
  out
}

/// Validate an SSH host alias / `user@host` target (prevents OpenSSH option & shell injection).
pub fn validate_ssh_target(raw: &str) -> Result<&str, String> {
  let trimmed = raw.trim();
  if trimmed.is_empty() || trimmed.len() > 128 {
    return Err("SSH host target must be 1..=128 characters".to_string());
  }
  if trimmed.starts_with('-') {
    return Err("SSH host target must not start with '-'".to_string());
  }
  if !trimmed
    .bytes()
    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'@' | b':'))
  {
    return Err("SSH host target contains disallowed characters".to_string());
  }
  Ok(trimmed)
}

/// Validate a Docker container name (`^[A-Za-z0-9][A-Za-z0-9_.-]{0,127}$`).
pub fn validate_container_name(raw: &str) -> Result<&str, String> {
  let trimmed = raw.trim();
  let mut bytes = trimmed.bytes();
  let Some(first) = bytes.next() else {
    return Err("Docker container name cannot be empty".to_string());
  };
  if trimmed.len() > 128
    || !first.is_ascii_alphanumeric()
    || !bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
  {
    return Err("Docker container name contains disallowed characters".to_string());
  }
  Ok(trimmed)
}

/// Validate a terminal working directory path (non-empty, bounded, no control chars).
pub fn validate_shell_cwd(raw: &str) -> Result<&str, String> {
  let trimmed = raw.trim();
  if trimmed.is_empty() || trimmed.len() > 1024 || trimmed.chars().any(char::is_control) {
    return Err("Working directory path is empty or contains control characters".to_string());
  }
  Ok(trimmed)
}

/// Build a POSIX shell command to enter a local directory cleanly in an external terminal.
pub fn build_local_terminal_command(cwd: &str) -> Result<String, String> {
  let valid = validate_shell_cwd(cwd)?;
  Ok(format!("cd {} && clear", shell_single_quote(valid)))
}

/// Build an injection-safe `ssh -t` command to open a remote session directory in an external terminal.
/// When `docker_container` is `Some(non_empty)`, attaches into the container preferring `zsh -i` then `bash -i`.
pub fn build_remote_terminal_command(
  ssh_target: &str,
  docker_container: Option<&str>,
  remote_cwd: &str,
) -> Result<String, String> {
  let target = validate_ssh_target(ssh_target)?;
  let cwd = validate_shell_cwd(remote_cwd)?;
  let container_opt = docker_container.map(str::trim).filter(|s| !s.is_empty());

  let remote_inner = if let Some(container_raw) = container_opt {
    let container = validate_container_name(container_raw)?;
    format!(
      "docker exec -it -w {} {} sh -c 'if command -v zsh >/dev/null 2>&1; then exec zsh -i; else exec bash -i; fi'",
      shell_single_quote(cwd),
      shell_single_quote(container),
    )
  } else {
    format!(
      "cd {} && exec \"${{SHELL:-/bin/sh}}\" -l",
      shell_single_quote(cwd)
    )
  };

  Ok(format!(
    "ssh -t -- {} {}",
    shell_single_quote(target),
    shell_single_quote(&remote_inner),
  ))
}

/// Whether the native OS folder chooser dialog is supported on this build target.
pub const fn can_pick_local_folder() -> bool {
  cfg!(all(feature = "desktop", target_os = "macos"))
}

/// Open a native macOS folder chooser dialog via AppleScript `on run argv`
/// (zero string interpolation into script source). Returns `Ok(None)` if user cancels.
#[cfg(all(feature = "desktop", target_os = "macos"))]
pub fn pick_local_folder(
  prompt: &str,
  default_dir: Option<&str>,
) -> Result<Option<String>, String> {
  if cfg!(test) {
    return Ok(None);
  }
  let clean_prompt = prompt.trim().replace(['\0', '\r', '\n'], " ");
  let prompt_arg = if clean_prompt.is_empty() {
    "Select local project folder".to_string()
  } else {
    clean_prompt
  };
  let default_arg = default_dir
    .map(str::trim)
    .filter(|d| !d.is_empty() && !d.chars().any(char::is_control) && std::path::Path::new(d).is_dir())
    .unwrap_or("")
    .to_string();

  let script = "\
on run argv
  set p to item 1 of argv
  set d to item 2 of argv
  if d is not \"\" then
    set chosen to choose folder with prompt p default location (POSIX file d)
  else
    set chosen to choose folder with prompt p
  end if
  return POSIX path of chosen
end run";

  let output = std::process::Command::new("/usr/bin/osascript")
    .args(["-e", script, "--", &prompt_arg, &default_arg])
    .stdin(std::process::Stdio::null())
    .output()
    .map_err(|err| format!("Failed to invoke macOS folder chooser: {err}"))?;

  if !output.status.success() {
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    // macOS AppleScript error -128 indicates user pressed Cancel.
    if stderr.contains("-128") || stderr.to_ascii_lowercase().contains("cancel") {
      return Ok(None);
    }
    return Err(if stderr.is_empty() {
      format!("Folder chooser exited with {}", output.status)
    } else {
      stderr
    });
  }

  let raw = String::from_utf8_lossy(&output.stdout).trim().to_string();
  if raw.is_empty() {
    return Ok(None);
  }
  let normalized = if raw.len() > 1 {
    raw.trim_end_matches('/').to_string()
  } else {
    raw
  };
  Ok(Some(normalized))
}

#[cfg(not(all(feature = "desktop", target_os = "macos")))]
pub fn pick_local_folder(
  _prompt: &str,
  _default_dir: Option<&str>,
) -> Result<Option<String>, String> {
  Ok(None)
}

/// Whether external native macOS terminal launch (iTerm2 / Terminal.app) is supported on this build.
pub const fn can_open_external_terminal() -> bool {
  cfg!(all(feature = "desktop", target_os = "macos"))
}

/// Detect whether iTerm2 is installed in `/Applications` or `~/Applications` on macOS.
#[cfg(all(feature = "desktop", target_os = "macos"))]
pub fn is_iterm2_installed() -> bool {
  use std::path::Path;
  if Path::new("/Applications/iTerm.app").is_dir() {
    return true;
  }
  if let Some(home) = std::env::var_os("HOME") {
    let user_app = std::path::PathBuf::from(home).join("Applications/iTerm.app");
    if user_app.is_dir() {
      return true;
    }
  }
  false
}

#[cfg(not(all(feature = "desktop", target_os = "macos")))]
pub fn is_iterm2_installed() -> bool {
  false
}

/// Resolve `ExternalTerminalApp::Auto` to iTerm2 (when installed) or macOS Terminal.app.
pub fn resolve_external_terminal(pref: ExternalTerminalApp) -> ExternalTerminalApp {
  match pref {
    ExternalTerminalApp::Auto => {
      if is_iterm2_installed() {
        ExternalTerminalApp::ITerm2
      } else {
        ExternalTerminalApp::AppleTerminal
      }
    }
    other => other,
  }
}

/// Launch iTerm2 or macOS Terminal.app with `command` passed safely through AppleScript `on run argv`
/// (zero string interpolation into AppleScript source).
#[cfg(all(feature = "desktop", target_os = "macos"))]
pub fn open_in_external_terminal(
  pref: ExternalTerminalApp,
  command: &str,
) -> Result<ExternalTerminalApp, String> {
  let trimmed = command.trim();
  if trimmed.is_empty() || trimmed.chars().any(|c| c == '\0' || c == '\r' || c == '\n') {
    return Err("External terminal command is empty or contains invalid line breaks".to_string());
  }
  let target = resolve_external_terminal(pref);
  if cfg!(test) {
    return Ok(target);
  }

  let script = match target {
    ExternalTerminalApp::ITerm2 => {
      "on run argv\n\
         set cmd to item 1 of argv\n\
         tell application id \"com.googlecode.iterm2\"\n\
           activate\n\
           set newWin to (create window with default profile)\n\
           tell current session of newWin\n\
             write text cmd\n\
           end tell\n\
         end tell\n\
       end run"
    }
    ExternalTerminalApp::AppleTerminal | ExternalTerminalApp::Auto => {
      "on run argv\n\
         set cmd to item 1 of argv\n\
         tell application id \"com.apple.Terminal\"\n\
           activate\n\
           do script cmd\n\
         end tell\n\
       end run"
    }
  };

  let cmd_owned = trimmed.to_string();
  let output = std::process::Command::new("/usr/bin/osascript")
    .args(["-e", script, "--", &cmd_owned])
    .stdin(std::process::Stdio::null())
    .output()
    .map_err(|err| format!("Failed to invoke osascript: {err}"))?;

  if !output.status.success() {
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    return Err(if stderr.is_empty() {
      format!("External terminal launch exited with {}", output.status)
    } else {
      stderr
    });
  }
  Ok(target)
}

#[cfg(not(all(feature = "desktop", target_os = "macos")))]
pub fn open_in_external_terminal(
  _pref: ExternalTerminalApp,
  _command: &str,
) -> Result<ExternalTerminalApp, String> {
  Err("External terminal launch is only supported on macOS Desktop".to_string())
}

/// Format an AppleScript `display notification` snippet with strict string escaping.
pub fn format_osascript_notification(title: &str, subtitle: &str, body: &str) -> String {
  let esc = |s: &str| {
    s.replace('\\', "\\\\")
      .replace('"', "\\\"")
      .replace(['\r', '\n'], " ")
      .chars()
      .take(200)
      .collect::<String>()
  };
  format!(
    "display notification \"{}\" with title \"{}\" subtitle \"{}\"",
    esc(body),
    esc(title),
    esc(subtitle)
  )
}

/// Localized labels for the desktop menu bar tray items.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrayMenuCopy {
  pub init_status: &'static str,
  pub show_window: &'static str,
  pub new_session: &'static str,
  pub command_palette: &'static str,
  pub reconnect: &'static str,
  pub quit: &'static str,
}

/// Return localized menu bar tray labels for `locale`.
pub const fn tray_menu_copy(locale: Locale) -> TrayMenuCopy {
  match locale {
    Locale::ZhCn => TrayMenuCopy {
      init_status: "状态：初始化中…",
      show_window: "显示主窗口",
      new_session: "新建会话",
      command_palette: "快速命令面板…",
      reconnect: "重新连接服务器",
      quit: "退出 DSH Desktop",
    },
    Locale::EnUs => TrayMenuCopy {
      init_status: "Status: Initializing…",
      show_window: "Show Main Window",
      new_session: "New Session",
      command_palette: "Command Palette…",
      reconnect: "Reconnect Server",
      quit: "Quit DSH Desktop",
    },
  }
}

/// Format the localized menu bar tray status row and optional compact badge title.
pub fn format_tray_status_summary_for(
  locale: Locale,
  conn_label: &str,
  running_sessions: usize,
  pending_interactions: usize,
) -> (String, Option<String>) {
  let summary = match locale {
    Locale::ZhCn => format!(
      "状态：{conn_label} · 运行中 {running_sessions} · 待审批 {pending_interactions}"
    ),
    Locale::EnUs => format!(
      "Status: {conn_label} · Active {running_sessions} · Pending {pending_interactions}"
    ),
  };
  let badge = if pending_interactions > 0 {
    Some(format!("⚠ {pending_interactions}"))
  } else if running_sessions > 0 {
    Some(format!("● {running_sessions}"))
  } else {
    None
  };
  (summary, badge)
}

/// Format the menu bar tray status row and optional compact badge title in Chinese (default).
pub fn format_tray_status_summary(
  conn_label: &str,
  running_sessions: usize,
  pending_interactions: usize,
) -> (String, Option<String>) {
  format_tray_status_summary_for(
    Locale::ZhCn,
    conn_label,
    running_sessions,
    pending_interactions,
  )
}

/// Build an 18×18 RGBA monochrome template icon (rounded frame + `>_` prompt glyph)
/// so macOS automatically tints it for light/dark menu bars with zero external image crates.
pub fn build_tray_template_rgba() -> (Vec<u8>, u32, u32) {
  const SIZE: usize = 18;
  let mut rgba = vec![0u8; SIZE * SIZE * 4];
  let mut set_px = |x: usize, y: usize| {
    if x < SIZE && y < SIZE {
      let idx = (y * SIZE + x) * 4;
      rgba[idx] = 0;
      rgba[idx + 1] = 0;
      rgba[idx + 2] = 0;
      rgba[idx + 3] = 255;
    }
  };
  // Outer rounded square frame (2..16)
  for x in 3..15 {
    set_px(x, 2);
    set_px(x, 15);
  }
  for y in 3..15 {
    set_px(2, y);
    set_px(15, y);
  }
  // `>` chevron inside left half
  set_px(5, 6);
  set_px(6, 7);
  set_px(7, 8);
  set_px(8, 9);
  set_px(7, 10);
  set_px(6, 11);
  set_px(5, 12);
  // `_` cursor bar inside right half
  for x in 10..14 {
    set_px(x, 12);
  }
  (rgba, SIZE as u32, SIZE as u32)
}

#[cfg(all(
  feature = "desktop",
  not(target_os = "ios"),
  not(target_os = "android")
))]
mod native {
  use std::cell::RefCell;
  use std::sync::Mutex;
  use std::sync::atomic::{AtomicBool, Ordering};
  use std::time::{Duration, Instant};

  use dioxus::desktop::muda::accelerator::{Accelerator, Code, Modifiers};
  use dioxus::desktop::muda::{AboutMetadata, Menu, MenuItem, PredefinedMenuItem, Submenu};
  use dioxus::desktop::tao::event::{Event, WindowEvent};
  #[cfg(target_os = "macos")]
  use dioxus::desktop::tao::platform::macos::{WindowBuilderExtMacOS, WindowExtMacOS};
  use dioxus::desktop::tao::window::UserAttentionType;
  use dioxus::desktop::trayicon::{Icon as TrayIconImage, TrayIcon, TrayIconBuilder};
  use dioxus::desktop::{
    Config, DesktopContext, LogicalPosition, LogicalSize, WindowBuilder, WindowCloseBehaviour,
    use_muda_event_handler, use_wry_event_handler,
  };
  use dioxus::prelude::{
    Element, ReadableExt, Signal, WritableExt, try_consume_context, use_hook, use_signal,
  };
  use dioxus_shadcn::{THEME_STORAGE_KEY, theme_init_script};

  use super::*;
  use crate::hosts::{WindowGeometry, load_hosts_store, update_window_geometry_on_disk};
  use crate::i18n::Locale;

  static WINDOW_FOCUSED: AtomicBool = AtomicBool::new(true);
  static LAST_GEOMETRY_SAVE: Mutex<Option<Instant>> = Mutex::new(None);

  thread_local! {
    static ACTIVE_APP_MENU: RefCell<Option<Menu>> = const { RefCell::new(None) };
  }

  pub fn is_window_focused() -> bool {
    WINDOW_FOCUSED.load(Ordering::Relaxed)
  }

  fn cmd_mod() -> Modifiers {
    #[cfg(target_os = "macos")]
    {
      Modifiers::SUPER
    }
    #[cfg(not(target_os = "macos"))]
    {
      Modifiers::CONTROL
    }
  }

  fn build_native_menu(locale: Locale) -> Menu {
    let menu = Menu::new();
    let primary = cmd_mod();
    let en = locale == Locale::EnUs;

    let new_session = MenuItem::with_id(
      MENU_NEW_SESSION,
      if en { "New Session" } else { "新建会话" },
      true,
      Some(Accelerator::new(Some(primary), Code::KeyN)),
    );
    let open_local_folder = MenuItem::with_id(
      MENU_OPEN_LOCAL_FOLDER,
      if en { "Open Local Project Folder…" } else { "打开本地项目文件夹…" },
      true,
      Some(Accelerator::new(Some(primary), Code::KeyO)),
    );
    let command_palette = MenuItem::with_id(
      MENU_COMMAND_PALETTE,
      if en { "Command Palette…" } else { "快速命令面板…" },
      true,
      Some(Accelerator::new(Some(primary), Code::KeyK)),
    );
    let refresh = MenuItem::with_id(
      MENU_REFRESH,
      if en { "Refresh Remote State" } else { "刷新远端状态" },
      true,
      Some(Accelerator::new(Some(primary), Code::KeyR)),
    );
    let reconnect = MenuItem::with_id(
      MENU_RECONNECT,
      if en { "Reconnect Server" } else { "重新连接服务器" },
      true,
      None,
    );

    let nav_chat = MenuItem::with_id(
      MENU_NAV_CHAT,
      if en { "Sessions" } else { "会话" },
      true,
      Some(Accelerator::new(Some(primary), Code::Digit1)),
    );
    let nav_files = MenuItem::with_id(
      MENU_NAV_FILES,
      if en { "Files" } else { "文件" },
      true,
      Some(Accelerator::new(Some(primary), Code::Digit2)),
    );
    let nav_runtime = MenuItem::with_id(
      MENU_NAV_RUNTIME,
      if en { "Terminal & Jobs" } else { "终端与任务" },
      true,
      Some(Accelerator::new(Some(primary), Code::Digit3)),
    );
    let nav_schedule = MenuItem::with_id(
      MENU_NAV_SCHEDULE,
      if en { "Schedules" } else { "自动化任务" },
      true,
      Some(Accelerator::new(Some(primary), Code::Digit4)),
    );
    let nav_extensions = MenuItem::with_id(
      MENU_NAV_EXTENSIONS,
      if en { "Extensions" } else { "扩展中心" },
      true,
      Some(Accelerator::new(Some(primary), Code::Digit5)),
    );
    let nav_settings_view = MenuItem::with_id(
      MENU_NAV_SETTINGS,
      if en { "Settings" } else { "设置" },
      true,
      Some(Accelerator::new(Some(primary), Code::Digit6)),
    );
    let nav_hosts = MenuItem::with_id(
      MENU_NAV_HOSTS,
      if en { "Servers" } else { "服务器" },
      true,
      Some(Accelerator::new(Some(primary), Code::Digit7)),
    );
    let toggle_quick_terminal = MenuItem::with_id(
      MENU_TOGGLE_QUICK_TERMINAL,
      if en {
        "Toggle Quick Local Terminal"
      } else {
        "打开 / 隐藏底部快捷终端"
      },
      true,
      Some(Accelerator::new(Some(Modifiers::CONTROL), Code::Backquote)),
    );
    let cycle_theme = MenuItem::with_id(
      MENU_CYCLE_THEME,
      if en { "Cycle Light / Dark Theme" } else { "切换浅色 / 深色主题" },
      true,
      Some(Accelerator::new(Some(primary | Modifiers::SHIFT), Code::KeyT)),
    );
    let toggle_locale = MenuItem::with_id(
      MENU_TOGGLE_LOCALE,
      if en {
        "Switch Language (English / 简体中文)"
      } else {
        "切换语言：中文 / English"
      },
      true,
      None,
    );
    let show_shortcuts = MenuItem::with_id(
      MENU_SHOW_SHORTCUTS,
      if en { "Keyboard Shortcuts…" } else { "键盘快捷键速查…" },
      true,
      Some(Accelerator::new(Some(primary), Code::Slash)),
    );

    #[cfg(target_os = "macos")]
    {
      let prefs = MenuItem::with_id(
        MENU_NAV_SETTINGS,
        if en { "Settings…" } else { "设置…" },
        true,
        Some(Accelerator::new(Some(Modifiers::SUPER), Code::Comma)),
      );
      let about = PredefinedMenuItem::about(
        Some(if en { "About DSH Desktop" } else { "关于 DSH Desktop" }),
        Some(AboutMetadata {
          name: Some("DSH Desktop".to_string()),
          version: Some(env!("CARGO_PKG_VERSION").to_string()),
          copyright: Some("Copyright © 2026 DSH Stack Contributors".to_string()),
          ..Default::default()
        }),
      );
      let app_menu = Submenu::new("DSH Desktop", true);
      let _ = app_menu.append_items(&[
        &about,
        &PredefinedMenuItem::separator(),
        &prefs,
        &PredefinedMenuItem::separator(),
        &PredefinedMenuItem::services(None),
        &PredefinedMenuItem::separator(),
        &PredefinedMenuItem::hide(None),
        &PredefinedMenuItem::hide_others(None),
        &PredefinedMenuItem::show_all(None),
        &PredefinedMenuItem::separator(),
        &PredefinedMenuItem::quit(None),
      ]);
      let _ = menu.append(&app_menu);
    }

    let file_menu = Submenu::new(if en { "File" } else { "文件" }, true);
    let _ = file_menu.append_items(&[
      &new_session,
      &open_local_folder,
      &command_palette,
      &PredefinedMenuItem::separator(),
      &refresh,
      &reconnect,
      &PredefinedMenuItem::separator(),
      &PredefinedMenuItem::close_window(None),
    ]);

    let edit_menu = Submenu::new(if en { "Edit" } else { "编辑" }, true);
    let _ = edit_menu.append_items(&[
      &PredefinedMenuItem::undo(None),
      &PredefinedMenuItem::redo(None),
      &PredefinedMenuItem::separator(),
      &PredefinedMenuItem::cut(None),
      &PredefinedMenuItem::copy(None),
      &PredefinedMenuItem::paste(None),
      &PredefinedMenuItem::separator(),
      &PredefinedMenuItem::select_all(None),
    ]);

    let view_menu = Submenu::new(if en { "View" } else { "视图" }, true);
    let _ = view_menu.append_items(&[
      &nav_chat,
      &nav_files,
      &nav_runtime,
      &nav_schedule,
      &nav_extensions,
      &nav_settings_view,
      &nav_hosts,
      &PredefinedMenuItem::separator(),
      &toggle_quick_terminal,
      &cycle_theme,
      &toggle_locale,
      &show_shortcuts,
      &PredefinedMenuItem::separator(),
      &PredefinedMenuItem::fullscreen(None),
    ]);

    let window_menu = Submenu::new(if en { "Window" } else { "窗口" }, true);
    let _ = window_menu.append_items(&[
      &PredefinedMenuItem::minimize(None),
      &PredefinedMenuItem::maximize(None),
      &PredefinedMenuItem::separator(),
      &PredefinedMenuItem::bring_all_to_front(None),
    ]);

    let _ = menu.append_items(&[&file_menu, &edit_menu, &view_menu, &window_menu]);

    if cfg!(debug_assertions) {
      let dev_menu = Submenu::new(if en { "Develop" } else { "开发" }, true);
      let _ = dev_menu.append(&MenuItem::with_id(
        "dioxus-toggle-dev-tools",
        if en { "Toggle Developer Tools" } else { "切换开发者工具" },
        true,
        None,
      ));
      let _ = menu.append(&dev_menu);
      #[cfg(target_os = "macos")]
      dev_menu.set_as_help_menu_for_nsapp();
    }

    #[cfg(target_os = "macos")]
    window_menu.set_as_windows_menu_for_nsapp();

    menu
  }

  /// Rebuild and apply the native macOS application menu bar when the UI locale switches.
  pub fn sync_native_menu_locale(locale: Locale) {
    #[cfg(target_os = "macos")]
    {
      if cfg!(test) || try_consume_context::<DesktopContext>().is_none() {
        return;
      }
      let next_menu = build_native_menu(locale);
      next_menu.init_for_nsapp();
      ACTIVE_APP_MENU.with(|slot| {
        *slot.borrow_mut() = Some(next_menu);
      });
    }
    #[cfg(not(target_os = "macos"))]
    {
      let _ = locale;
    }
  }

  /// Build the desktop `dioxus::desktop::Config` with restored window geometry, unified macOS titlebar,
  /// live-switchable tray close policy, and localized native menu bar.
  pub fn build_desktop_config() -> Config {
    let store = load_hosts_store();
    let minimize_to_tray = store.minimize_to_tray;
    let initial_locale = Locale::parse(store.locale_code());
    let bg_color = if store.theme_name().eq_ignore_ascii_case("light") {
      (247, 248, 250, 255)
    } else {
      (14, 17, 22, 255)
    };
    let saved_geom = store.window_geometry.map(WindowGeometry::sanitized);
    let (width, height) = match saved_geom {
      Some(g) => (f64::from(g.width), f64::from(g.height)),
      None => (
        f64::from(WindowGeometry::DEFAULT_WIDTH),
        f64::from(WindowGeometry::DEFAULT_HEIGHT),
      ),
    };

    let mut window = WindowBuilder::new()
      .with_title("DSH Desktop")
      .with_inner_size(LogicalSize::new(width, height))
      .with_min_inner_size(LogicalSize::new(
        f64::from(WindowGeometry::MIN_WIDTH),
        f64::from(WindowGeometry::MIN_HEIGHT),
      ))
      .with_always_on_top(false);

    #[cfg(target_os = "macos")]
    {
      window = window
        .with_titlebar_transparent(true)
        .with_title_hidden(true)
        .with_fullsize_content_view(true)
        .with_traffic_light_inset(LogicalPosition::new(14.0, 14.0));
    }

    if let Some(g) = saved_geom
      && let (Some(x), Some(y)) = (g.x, g.y)
    {
      window = window.with_position(LogicalPosition::new(f64::from(x), f64::from(y)));
    }

    let init_script = format!("<script>{}</script>", theme_init_script(THEME_STORAGE_KEY));
    let close_behaviour = if minimize_to_tray {
      WindowCloseBehaviour::WindowHides
    } else {
      WindowCloseBehaviour::WindowCloses
    };

    Config::new()
      .with_window(window)
      .with_background_color(bg_color)
      .with_disable_context_menu(false)
      .with_menu(build_native_menu(initial_locale))
      .with_custom_head(init_script)
      .with_close_behaviour(close_behaviour)
      .with_exits_when_last_window_closes(true)
      .with_navigation_handler(is_allowed_webview_navigation)
  }

  fn snapshot_and_save_geometry(desktop: &DesktopContext, force: bool) {
    if !force
      && let Ok(guard) = LAST_GEOMETRY_SAVE.lock()
      && guard.is_some_and(|t| t.elapsed() < Duration::from_millis(800))
    {
      return;
    }
    let scale = desktop.window.scale_factor().max(0.5);
    let inner = desktop.window.inner_size().to_logical::<f64>(scale);
    let pos = desktop
      .window
      .outer_position()
      .ok()
      .map(|p| p.to_logical::<f64>(scale));
    let geom = WindowGeometry {
      width: inner.width.round().max(0.0) as u32,
      height: inner.height.round().max(0.0) as u32,
      x: pos.map(|p| p.x.round() as i32),
      y: pos.map(|p| p.y.round() as i32),
    }
    .sanitized();
    if let Ok(mut guard) = LAST_GEOMETRY_SAVE.lock() {
      *guard = Some(Instant::now());
    }
    update_window_geometry_on_disk(geom);
  }

  /// Launch the DSH Desktop application with native window and menu configuration.
  pub fn launch_app(app: fn() -> Element) {
    dioxus::LaunchBuilder::desktop()
      .with_cfg(build_desktop_config())
      .launch(app);
  }

  /// Subscribe to native menu bar events when running inside a real Desktop WebView
  /// (safe no-op during SSR tests where `DesktopContext` is absent).
  pub fn use_desktop_menu_listener(mut on_action: impl FnMut(DesktopMenuAction) + 'static) {
    if try_consume_context::<DesktopContext>().is_some() {
      use_muda_event_handler(move |event| {
        if let Some(action) = parse_menu_action(event.id().as_ref()) {
          on_action(action);
        }
      });
    }
  }

  /// Track native window focus, fullscreen state, macOS Dock reopen events, and persist resized/moved geometry cleanly.
  pub fn use_desktop_window_events() -> Signal<bool> {
    let mut is_fullscreen = use_signal(|| {
      try_consume_context::<DesktopContext>()
        .is_some_and(|d| d.window.fullscreen().is_some())
    });
    if let Some(desktop) = try_consume_context::<DesktopContext>() {
      use_wry_event_handler(move |event, _| match event {
        Event::WindowEvent { event, .. } => match event {
          WindowEvent::Focused(focused) => {
            let was_focused = WINDOW_FOCUSED.swap(*focused, Ordering::Relaxed);
            if *focused {
              desktop.window.request_user_attention(None);
              if !was_focused {
                crate::ios_scene::notify_foreground_resume();
              }
            }
          }
          WindowEvent::Resized(_) => {
            let fs = desktop.window.fullscreen().is_some();
            if *is_fullscreen.peek() != fs {
              is_fullscreen.set(fs);
            }
            snapshot_and_save_geometry(&desktop, false);
          }
          WindowEvent::Moved(_) => {
            snapshot_and_save_geometry(&desktop, false);
          }
          WindowEvent::CloseRequested => {
            snapshot_and_save_geometry(&desktop, true);
          }
          _ => {}
        },
        Event::Reopen { .. } => {
          desktop.window.set_visible(true);
          desktop.window.set_minimized(false);
          desktop.window.set_focus();
          desktop.window.request_user_attention(None);
          WINDOW_FOCUSED.store(true, Ordering::Relaxed);
          crate::ios_scene::notify_foreground_resume();
        }
        _ => {}
      });
    }
    is_fullscreen
  }

  /// Apply the close-to-tray preference immediately without requiring an app restart.
  pub fn set_minimize_to_tray_live(enabled: bool) {
    if let Some(desktop) = try_consume_context::<DesktopContext>() {
      desktop.set_close_behavior(if enabled {
        WindowCloseBehaviour::WindowHides
      } else {
        WindowCloseBehaviour::WindowCloses
      });
    }
  }

  /// Begin dragging the native desktop window (intended for unified titlebar drag regions).
  pub fn start_window_drag() {
    if let Some(desktop) = try_consume_context::<DesktopContext>() {
      desktop.drag();
    }
  }

  /// Toggle maximized/zoomed state when double-clicking the titlebar drag region.
  pub fn toggle_window_maximized() {
    if let Some(desktop) = try_consume_context::<DesktopContext>() {
      desktop.toggle_maximized();
    }
  }

  /// Update the native macOS Dock badge label with the pending approval/question count.
  pub fn set_dock_badge(count: usize) {
    if cfg!(test) {
      return;
    }
    #[cfg(target_os = "macos")]
    if let Some(desktop) = try_consume_context::<DesktopContext>() {
      let label = (count > 0).then(|| count.to_string());
      desktop.window.set_badge_label(label);
    }
    #[cfg(not(target_os = "macos"))]
    {
      let _ = count;
    }
  }

  /// Request Dock icon attention (bounce) when an approval/question arrives while unfocused.
  pub fn request_dock_attention(critical: bool) {
    if cfg!(test) || is_window_focused() {
      return;
    }
    if let Some(desktop) = try_consume_context::<DesktopContext>() {
      let kind = if critical {
        UserAttentionType::Critical
      } else {
        UserAttentionType::Informational
      };
      desktop.window.request_user_attention(Some(kind));
    }
  }

  struct TrayHandle {
    tray: TrayIcon,
    status_item: MenuItem,
    show_item: MenuItem,
    new_session_item: MenuItem,
    palette_item: MenuItem,
    reconnect_item: MenuItem,
    quit_item: MenuItem,
  }

  /// Create and keep the native menu bar tray icon alive, updating localized labels and badge counts reactively.
  pub fn use_desktop_tray(
    locale: Locale,
    conn_label: String,
    running_sessions: usize,
    pending_interactions: usize,
  ) {
    let handle = use_hook(|| -> Option<std::rc::Rc<TrayHandle>> {
      if cfg!(test) || try_consume_context::<DesktopContext>().is_none() {
        return None;
      }
      let copy = tray_menu_copy(locale);
      let menu = Menu::new();
      let status_item = MenuItem::new(copy.init_status, false, None);
      let show_item = MenuItem::with_id(MENU_TRAY_SHOW_WINDOW, copy.show_window, true, None);
      let new_session_item = MenuItem::with_id(MENU_NEW_SESSION, copy.new_session, true, None);
      let palette_item = MenuItem::with_id(MENU_COMMAND_PALETTE, copy.command_palette, true, None);
      let reconnect_item = MenuItem::with_id(MENU_RECONNECT, copy.reconnect, true, None);
      let quit_item = MenuItem::with_id(MENU_TRAY_QUIT, copy.quit, true, None);
      let _ = menu.append_items(&[
        &status_item,
        &PredefinedMenuItem::separator(),
        &show_item,
        &new_session_item,
        &palette_item,
        &reconnect_item,
        &PredefinedMenuItem::separator(),
        &quit_item,
      ]);

      let (rgba, w, h) = build_tray_template_rgba();
      let mut builder = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("DSH Desktop · DeepSeek Harness")
        .with_menu_on_left_click(true);
      if let Ok(icon) = TrayIconImage::from_rgba(rgba, w, h) {
        builder = builder.with_icon(icon);
        #[cfg(target_os = "macos")]
        {
          builder = builder.with_icon_as_template(true);
        }
      }
      let tray = builder.build().ok()?;
      Some(std::rc::Rc::new(TrayHandle {
        tray,
        status_item,
        show_item,
        new_session_item,
        palette_item,
        reconnect_item,
        quit_item,
      }))
    });

    if let Some(h) = handle.as_ref() {
      let copy = tray_menu_copy(locale);
      let (summary, badge) = format_tray_status_summary_for(
        locale,
        &conn_label,
        running_sessions,
        pending_interactions,
      );
      h.status_item.set_text(&summary);
      h.show_item.set_text(copy.show_window);
      h.new_session_item.set_text(copy.new_session);
      h.palette_item.set_text(copy.command_palette);
      h.reconnect_item.set_text(copy.reconnect);
      h.quit_item.set_text(copy.quit);
      let _ = h.tray.set_tooltip(Some(format!("DSH Desktop · {summary}")));
      #[cfg(target_os = "macos")]
      {
        h.tray.set_title(badge.as_deref());
      }
      #[cfg(not(target_os = "macos"))]
      {
        let _ = badge;
      }
    }
  }

  /// Restore the hidden main window and bring it to foreground focus.
  pub fn show_main_window() {
    if let Some(desktop) = try_consume_context::<DesktopContext>() {
      desktop.window.set_visible(true);
      desktop.window.set_minimized(false);
      desktop.window.set_focus();
      WINDOW_FOCUSED.store(true, Ordering::Relaxed);
    }
  }

  /// Persist geometry and cleanly terminate the desktop application without orphan processes.
  pub fn quit_desktop_app() {
    if let Some(desktop) = try_consume_context::<DesktopContext>() {
      snapshot_and_save_geometry(&desktop, true);
    }
    std::process::exit(0);
  }

  /// Open a validated external `http://`/`https://`/`mailto:` URL in the system default browser.
  pub fn open_external_url(url: &str) -> bool {
    let trimmed = url.trim();
    if !is_safe_external_url(trimmed) {
      return false;
    }
    if cfg!(test) {
      return true;
    }
    let target = trimmed.to_string();
    let _ = std::thread::Builder::new()
      .name("dsh-open-url".to_string())
      .spawn(move || {
        #[cfg(target_os = "macos")]
        let _ = std::process::Command::new("/usr/bin/open")
          .arg(&target)
          .stdin(std::process::Stdio::null())
          .stdout(std::process::Stdio::null())
          .stderr(std::process::Stdio::null())
          .status();
        #[cfg(target_os = "linux")]
        let _ = std::process::Command::new("xdg-open")
          .arg(&target)
          .stdin(std::process::Stdio::null())
          .stdout(std::process::Stdio::null())
          .stderr(std::process::Stdio::null())
          .status();
        #[cfg(target_os = "windows")]
        let _ = std::process::Command::new("cmd")
          .args(["/C", "start", "", &target])
          .stdin(std::process::Stdio::null())
          .stdout(std::process::Stdio::null())
          .stderr(std::process::Stdio::null())
          .status();
      });
    true
  }

  /// Open a local file or directory with the OS default application (`open` / `xdg-open`).
  pub fn open_local_path_default(path: &str) -> bool {
    let trimmed = path.trim();
    if !is_safe_local_reveal_path(trimmed) {
      return false;
    }
    if cfg!(test) {
      return true;
    }
    let target = trimmed.to_string();
    let _ = std::thread::Builder::new()
      .name("dsh-open-local".to_string())
      .spawn(move || {
        #[cfg(target_os = "macos")]
        let _ = std::process::Command::new("/usr/bin/open")
          .arg(&target)
          .stdin(std::process::Stdio::null())
          .stdout(std::process::Stdio::null())
          .stderr(std::process::Stdio::null())
          .status();
        #[cfg(target_os = "linux")]
        let _ = std::process::Command::new("xdg-open")
          .arg(&target)
          .stdin(std::process::Stdio::null())
          .stdout(std::process::Stdio::null())
          .stderr(std::process::Stdio::null())
          .status();
        #[cfg(target_os = "windows")]
        let _ = std::process::Command::new("cmd")
          .args(["/C", "start", "", &target])
          .stdin(std::process::Stdio::null())
          .stdout(std::process::Stdio::null())
          .stderr(std::process::Stdio::null())
          .status();
      });
    true
  }

  /// Reveal a saved local file in macOS Finder (`open -R`) or the platform file manager.
  pub fn reveal_in_finder(path: &str) -> bool {
    let trimmed = path.trim();
    if !is_safe_local_reveal_path(trimmed) {
      return false;
    }
    if cfg!(test) {
      return true;
    }
    let target = trimmed.to_string();
    let _ = std::thread::Builder::new()
      .name("dsh-reveal-finder".to_string())
      .spawn(move || {
        #[cfg(target_os = "macos")]
        let _ = std::process::Command::new("/usr/bin/open")
          .args(["-R", &target])
          .stdin(std::process::Stdio::null())
          .stdout(std::process::Stdio::null())
          .stderr(std::process::Stdio::null())
          .status();
        #[cfg(target_os = "linux")]
        {
          let dir = std::path::Path::new(&target)
            .parent()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|| target.clone());
          let _ = std::process::Command::new("xdg-open")
            .arg(&dir)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        }
        #[cfg(target_os = "windows")]
        let _ = std::process::Command::new("explorer")
          .arg(format!("/select,{target}"))
          .stdin(std::process::Stdio::null())
          .stdout(std::process::Stdio::null())
          .stderr(std::process::Stdio::null())
          .status();
      });
    true
  }

  /// Dispatch a native macOS notification when the app is unfocused (or when `force` is true).
  pub fn send_os_notification(title: &str, subtitle: &str, body: &str, force: bool) {
    if cfg!(test) {
      return;
    }
    if !force && is_window_focused() {
      return;
    }
    #[cfg(target_os = "macos")]
    {
      let script = format_osascript_notification(title, subtitle, body);
      let _ = std::thread::Builder::new()
        .name("dsh-macos-notify".to_string())
        .spawn(move || {
          let _ = std::process::Command::new("/usr/bin/osascript")
            .args(["-e", &script])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        });
    }
    #[cfg(not(target_os = "macos"))]
    {
      let _ = (title, subtitle, body);
    }
  }
}

#[cfg(not(all(
  feature = "desktop",
  not(target_os = "ios"),
  not(target_os = "android")
)))]
mod native {
  use dioxus::prelude::{Element, Signal, use_signal};

  use super::DesktopMenuAction;
  use crate::i18n::Locale;

  /// Launch on Mobile or Web targets using the standard Dioxus entrypoint.
  pub fn launch_app(app: fn() -> Element) {
    dioxus::launch(app);
  }

  /// No-op on non-desktop targets (Mobile / Web).
  pub fn use_desktop_menu_listener(_on_action: impl FnMut(DesktopMenuAction) + 'static) {}

  /// No-op on non-desktop targets (Mobile / Web).
  pub fn use_desktop_window_events() -> Signal<bool> {
    use_signal(|| false)
  }

  /// No-op on non-desktop targets (Mobile / Web).
  pub fn sync_native_menu_locale(_locale: Locale) {}

  /// No-op on non-desktop targets (Mobile / Web).
  pub fn set_minimize_to_tray_live(_enabled: bool) {}

  /// No-op on non-desktop targets (Mobile / Web).
  pub fn start_window_drag() {}

  /// No-op on non-desktop targets (Mobile / Web).
  pub fn toggle_window_maximized() {}

  /// No-op on non-desktop targets (Mobile / Web).
  pub fn set_dock_badge(_count: usize) {}

  /// No-op on non-desktop targets (Mobile / Web).
  pub fn request_dock_attention(_critical: bool) {}

  /// No-op on non-desktop targets (Mobile / Web).
  pub fn use_desktop_tray(
    _locale: Locale,
    _conn_label: String,
    _running_sessions: usize,
    _pending_interactions: usize,
  ) {
  }

  /// No-op on non-desktop targets (Mobile / Web).
  pub fn show_main_window() {}

  /// No-op on non-desktop targets (Mobile / Web).
  pub fn quit_desktop_app() {}

  /// No-op on non-desktop targets (Mobile / Web); browsers handle `<a target="_blank">` natively.
  pub fn open_external_url(_url: &str) -> bool {
    false
  }

  /// No-op on non-desktop targets (Mobile / Web).
  pub fn open_local_path_default(_path: &str) -> bool {
    false
  }

  /// No-op on non-desktop targets (Mobile / Web).
  pub fn reveal_in_finder(_path: &str) -> bool {
    false
  }

  /// No-op on non-desktop targets (Mobile / Web).
  pub fn send_os_notification(_title: &str, _subtitle: &str, _body: &str, _force: bool) {}
}

pub use native::{
  launch_app, open_external_url, open_local_path_default, quit_desktop_app,
  request_dock_attention, reveal_in_finder, send_os_notification, set_dock_badge,
  set_minimize_to_tray_live, show_main_window, start_window_drag, sync_native_menu_locale,
  toggle_window_maximized, use_desktop_menu_listener, use_desktop_tray,
  use_desktop_window_events,
};

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn maps_known_menu_ids_and_ignores_unknown() {
    assert_eq!(
      parse_menu_action(MENU_COMMAND_PALETTE),
      Some(DesktopMenuAction::CommandPalette)
    );
    assert_eq!(
      parse_menu_action(MENU_NEW_SESSION),
      Some(DesktopMenuAction::NewSession)
    );
    assert_eq!(
      parse_menu_action(MENU_NAV_SETTINGS),
      Some(DesktopMenuAction::NavSettings)
    );
    assert_eq!(
      parse_menu_action(MENU_SHOW_SHORTCUTS),
      Some(DesktopMenuAction::ShowShortcuts)
    );
    assert_eq!(
      parse_menu_action(MENU_CYCLE_THEME),
      Some(DesktopMenuAction::CycleTheme)
    );
    assert_eq!(
      parse_menu_action(MENU_TOGGLE_QUICK_TERMINAL),
      Some(DesktopMenuAction::ToggleQuickTerminal)
    );
    assert_eq!(parse_menu_action("unknown.id"), None);
  }

  #[test]
  fn formats_osascript_notification_with_safe_escaping() {
    let script = format_osascript_notification(
      "DSH Desktop",
      "工具审批 \"shell\"",
      "执行 `cargo test`\npath\\to\\file",
    );
    assert!(script.contains("with title \"DSH Desktop\""));
    assert!(script.contains("subtitle \"工具审批 \\\"shell\\\"\""));
    assert!(script.contains("display notification \"执行 `cargo test` path\\\\to\\\\file\""));
    assert!(!script.contains('\n'));
  }

  #[test]
  fn formats_tray_status_summary_and_generates_valid_template_icon() {
    assert_eq!(
      parse_menu_action(MENU_TRAY_SHOW_WINDOW),
      Some(DesktopMenuAction::ShowMainWindow)
    );
    assert_eq!(
      parse_menu_action(MENU_TRAY_QUIT),
      Some(DesktopMenuAction::QuitApp)
    );

    let (summary_idle, badge_idle) = format_tray_status_summary("已连接", 0, 0);
    assert!(summary_idle.contains("已连接"));
    assert!(badge_idle.is_none());

    let (_, badge_run) = format_tray_status_summary("已连接", 2, 0);
    assert_eq!(badge_run.as_deref(), Some("● 2"));

    let (_, badge_warn) = format_tray_status_summary("已连接", 1, 3);
    assert_eq!(badge_warn.as_deref(), Some("⚠ 3"));

    let (en_summary, en_badge) = format_tray_status_summary_for(Locale::EnUs, "Connected", 2, 1);
    assert!(en_summary.contains("Status: Connected"));
    assert!(en_summary.contains("Active 2"));
    assert!(en_summary.contains("Pending 1"));
    assert_eq!(en_badge.as_deref(), Some("⚠ 1"));
    assert_eq!(tray_menu_copy(Locale::EnUs).quit, "Quit DSH Desktop");
    assert_eq!(tray_menu_copy(Locale::ZhCn).quit, "退出 DSH Desktop");

    let (rgba, w, h) = build_tray_template_rgba();
    assert_eq!((w, h), (18, 18));
    assert_eq!(rgba.len(), 18 * 18 * 4);
    assert!(rgba.iter().skip(3).step_by(4).any(|&a| a == 255));
  }

  #[test]
  fn validates_external_urls_and_webview_navigation_allowlist() {
    assert!(is_safe_external_url("https://dsh.example.com/docs"));
    assert!(is_safe_external_url("http://127.0.0.1:23080/healthz"));
    assert!(is_safe_external_url("mailto:support@example.com"));
    assert!(!is_safe_external_url("javascript:alert(1)"));
    assert!(!is_safe_external_url("file:///etc/passwd"));
    assert!(!is_safe_external_url("https://example.com\n--evil"));
    assert!(!is_safe_external_url("https://example.com/a b"));
    assert!(!is_safe_external_url(""));

    assert!(is_allowed_webview_navigation("about:blank"));
    assert!(is_allowed_webview_navigation("data:application/pdf;base64,JVBERi0="));
    assert!(is_allowed_webview_navigation("data:image/png;base64,iVBORw=="));
    assert!(is_allowed_webview_navigation("blob:https://dsh.example.com/abc"));
    assert!(!is_allowed_webview_navigation("file:///etc/passwd"));
    assert!(!is_allowed_webview_navigation("javascript:void(0)"));
    assert!(is_safe_local_reveal_path("/Users/alice/Downloads/session.md"));
    assert!(!is_safe_local_reveal_path(""));
    assert!(!is_safe_local_reveal_path("/tmp/bad\npath"));
  }

  #[test]
  fn builds_injection_safe_external_terminal_commands() {
    assert_eq!(shell_single_quote("/tmp/a'b"), "'/tmp/a'\\''b'");
    assert_eq!(
      build_local_terminal_command("/Users/alice/my project").expect("local cmd"),
      "cd '/Users/alice/my project' && clear"
    );
    assert!(build_local_terminal_command("/tmp/bad\nrm -rf /").is_err());

    assert!(validate_ssh_target("-oProxyCommand=id").is_err());
    assert!(validate_ssh_target("host;id").is_err());
    assert!(validate_ssh_target("user@box.example.com").is_ok());

    assert!(validate_container_name("dsh-server").is_ok());
    assert!(validate_container_name("-bad").is_err());
    assert!(validate_container_name("bad;id").is_err());

    let remote_docker = build_remote_terminal_command(
      "dev-box",
      Some("dsh-server"),
      "/workspaces/app's dir",
    )
    .expect("remote docker cmd");
    assert!(remote_docker.starts_with("ssh -t -- 'dev-box' "));
    assert!(remote_docker.contains("docker exec -it -w"));
    assert!(remote_docker.contains("dsh-server"));
    assert!(remote_docker.contains("exec zsh -i"));

    let remote_direct =
      build_remote_terminal_command("dev-box", None, "/srv/app").expect("remote direct cmd");
    assert!(remote_direct.starts_with("ssh -t -- 'dev-box' "));
    assert!(!remote_direct.contains("docker exec"));
    assert!(remote_direct.contains("cd '\\''/srv/app'\\''"));
  }
}
