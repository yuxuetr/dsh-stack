//! Root responsive Dioxus 0.7 shell built on `dioxus-shadcn`.

use dioxus::prelude::*;
use dioxus_shadcn::{
  Alert, AlertDescription, AlertStyle, AlertVariant, Badge, BadgeSize, BadgeStyle, BadgeVariant,
  Button, ButtonSize, ButtonVariant, Kbd, KbdSize, NativeSelect, NativeSelectOption,
  NativeSelectSize, Separator, Sidebar, SidebarContent, SidebarFooter, SidebarGroup,
  SidebarGroupLabel, SidebarHeader, SidebarItem, SidebarProvider, SidebarTrigger, Status,
  StatusSize, StatusVariant, Theme, ThemeController,
};
use dsh_client_rs::{ConnectionState, SessionHandoffRecord};

use crate::desktop::{
  DesktopMenuAction, can_pick_local_folder, has_macos_unified_titlebar, quit_desktop_app,
  request_dock_attention, set_dock_badge, show_main_window, start_window_drag,
  sync_native_menu_locale, toggle_window_maximized, use_desktop_menu_listener, use_desktop_tray,
  use_desktop_window_events,
};
use crate::i18n::{CopyKey, Locale};
use crate::local_fs::local_project_name;
use crate::state::{
  AppState, BannerAction, BannerKind, NavSection, apply_pairing_deep_link, connect_bridge_node,
  connect_host, connection_state_label_for, create_quick_session, disconnect_bridge_node,
  dismiss_active_handoff, refresh_active_handoffs, refresh_snapshot, take_over_handoff,
};
use crate::views::chat::ChatView;
use crate::views::command_palette::CommandPalette;
use crate::views::extensions::ExtensionsView;
use crate::views::files::{FilesView, pick_and_open_local_project};
use crate::views::hosts::HostsView;
use crate::views::modals::InteractionModals;
use crate::views::runtime::{QuickLocalTerminalDrawer, RuntimeView};
use crate::views::schedule::ScheduleView;
use crate::views::settings::SettingsView;
use crate::views::shortcuts::ShortcutsDialog;

const APP_CSS: Asset = asset!("/assets/app.generated.css");
const APP_ICON_SVG: Asset = asset!("/assets/icons/dsh-desktop.svg");
const FAVICON_ICO: Asset = asset!("/assets/icons/favicon.ico");
const APPLE_TOUCH_ICON: Asset = asset!("/assets/icons/apple-touch-icon.png");

fn connection_status_variant(conn: &ConnectionState) -> StatusVariant {
  match conn {
    ConnectionState::Connected { .. } => StatusVariant::Success,
    ConnectionState::Connecting | ConnectionState::Reconnecting { .. } => StatusVariant::Warning,
    ConnectionState::Failed { .. } => StatusVariant::Destructive,
    ConnectionState::Disconnected | ConnectionState::Closed => StatusVariant::Neutral,
  }
}

fn connection_badge_variant(conn: &ConnectionState) -> BadgeVariant {
  match conn {
    ConnectionState::Connected { .. } => BadgeVariant::Success,
    ConnectionState::Connecting | ConnectionState::Reconnecting { .. } => BadgeVariant::Warning,
    ConnectionState::Failed { .. } => BadgeVariant::Destructive,
    ConnectionState::Disconnected | ConnectionState::Closed => BadgeVariant::Secondary,
  }
}

fn next_theme(current: &Theme) -> Theme {
  match current {
    Theme::System => Theme::Light,
    Theme::Light => Theme::Dark,
    Theme::Dark | Theme::Preset(_) => Theme::System,
  }
}

fn theme_label(current: &Theme, locale: Locale) -> &'static str {
  let key = match current {
    Theme::System => CopyKey::ThemeSystem,
    Theme::Light => CopyKey::ThemeLight,
    Theme::Dark => CopyKey::ThemeDark,
    Theme::Preset(_) => CopyKey::ThemeCustom,
  };
  locale.t(key)
}

fn theme_short_icon(current: &Theme) -> &'static str {
  match current {
    Theme::System => "◐",
    Theme::Light => "☀",
    Theme::Dark => "☾",
    Theme::Preset(_) => "◈",
  }
}

fn theme_short_label(current: &Theme, locale: Locale) -> &'static str {
  match (locale, current) {
    (Locale::ZhCn, Theme::System) => "跟随系统",
    (Locale::EnUs, Theme::System) => "System",
    (Locale::ZhCn, Theme::Light) => "浅色",
    (Locale::EnUs, Theme::Light) => "Light",
    (Locale::ZhCn, Theme::Dark) => "深色",
    (Locale::EnUs, Theme::Dark) => "Dark",
    (Locale::ZhCn, Theme::Preset(_)) => "自定义",
    (Locale::EnUs, Theme::Preset(_)) => "Custom",
  }
}

#[component]
fn NavIcon(section: NavSection) -> Element {
  match section {
    NavSection::Chat => rsx! {
      svg {
        xmlns: "http://www.w3.org/2000/svg",
        view_box: "0 0 24 24",
        fill: "none",
        stroke: "currentColor",
        stroke_width: "1.8",
        stroke_linecap: "round",
        stroke_linejoin: "round",
        class: "h-4 w-4 shrink-0",
        "aria-hidden": "true",
        path { d: "M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z" }
      }
    },
    NavSection::Files => rsx! {
      svg {
        xmlns: "http://www.w3.org/2000/svg",
        view_box: "0 0 24 24",
        fill: "none",
        stroke: "currentColor",
        stroke_width: "1.8",
        stroke_linecap: "round",
        stroke_linejoin: "round",
        class: "h-4 w-4 shrink-0",
        "aria-hidden": "true",
        path { d: "M4 20h16a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.93a2 2 0 0 1-1.66-.9l-.82-1.2A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13c0 1.1.9 2 2 2Z" }
      }
    },
    NavSection::Runtime => rsx! {
      svg {
        xmlns: "http://www.w3.org/2000/svg",
        view_box: "0 0 24 24",
        fill: "none",
        stroke: "currentColor",
        stroke_width: "1.8",
        stroke_linecap: "round",
        stroke_linejoin: "round",
        class: "h-4 w-4 shrink-0",
        "aria-hidden": "true",
        polyline { points: "4 17 10 11 4 5" }
        line { x1: "12", y1: "19", x2: "20", y2: "19" }
      }
    },
    NavSection::Schedule => rsx! {
      svg {
        xmlns: "http://www.w3.org/2000/svg",
        view_box: "0 0 24 24",
        fill: "none",
        stroke: "currentColor",
        stroke_width: "1.8",
        stroke_linecap: "round",
        stroke_linejoin: "round",
        class: "h-4 w-4 shrink-0",
        "aria-hidden": "true",
        circle { cx: "12", cy: "12", r: "9" }
        polyline { points: "12 7 12 12 15 15" }
      }
    },
    NavSection::Extensions => rsx! {
      svg {
        xmlns: "http://www.w3.org/2000/svg",
        view_box: "0 0 24 24",
        fill: "none",
        stroke: "currentColor",
        stroke_width: "1.8",
        stroke_linecap: "round",
        stroke_linejoin: "round",
        class: "h-4 w-4 shrink-0",
        "aria-hidden": "true",
        rect { x: "3", y: "3", width: "7", height: "7", rx: "1" }
        rect { x: "14", y: "3", width: "7", height: "7", rx: "1" }
        rect { x: "14", y: "14", width: "7", height: "7", rx: "1" }
        rect { x: "3", y: "14", width: "7", height: "7", rx: "1" }
      }
    },
    NavSection::Settings => rsx! {
      svg {
        xmlns: "http://www.w3.org/2000/svg",
        view_box: "0 0 24 24",
        fill: "none",
        stroke: "currentColor",
        stroke_width: "1.8",
        stroke_linecap: "round",
        stroke_linejoin: "round",
        class: "h-4 w-4 shrink-0",
        "aria-hidden": "true",
        line { x1: "4", y1: "6", x2: "20", y2: "6" }
        circle { cx: "9", cy: "6", r: "2" }
        line { x1: "4", y1: "12", x2: "20", y2: "12" }
        circle { cx: "15", cy: "12", r: "2" }
        line { x1: "4", y1: "18", x2: "20", y2: "18" }
        circle { cx: "11", cy: "18", r: "2" }
      }
    },
    NavSection::Hosts => rsx! {
      svg {
        xmlns: "http://www.w3.org/2000/svg",
        view_box: "0 0 24 24",
        fill: "none",
        stroke: "currentColor",
        stroke_width: "1.8",
        stroke_linecap: "round",
        stroke_linejoin: "round",
        class: "h-4 w-4 shrink-0",
        "aria-hidden": "true",
        rect { x: "3", y: "4", width: "18", height: "6", rx: "2" }
        rect { x: "3", y: "14", width: "18", height: "6", rx: "2" }
        line { x1: "7", y1: "7", x2: "7.01", y2: "7" }
        line { x1: "7", y1: "17", x2: "7.01", y2: "17" }
      }
    },
  }
}

/// Root DSH Desktop application component shared across Desktop, Mobile, and Web targets.
#[component]
pub fn App() -> Element {
  let state = AppState::init();
  use_context_provider(|| state);

  let mut mobile_open = use_signal(|| false);
  let mut palette_open = use_signal(|| false);
  let mut shortcuts_open = use_signal(|| false);
  let mut auto_booted = use_signal(|| false);

  let mut dispatch_action = move |action: DesktopMenuAction| match action {
    DesktopMenuAction::ShowMainWindow => {
      show_main_window();
    }
    DesktopMenuAction::QuitApp => {
      state.close_all_local_terminals();
      if state.peek_capabilities().local_agent_host {
        let projects = state.local_projects.peek().clone();
        let _ = crate::local_agent::stop_desktop_bridge(&projects);
      }
      if let Some(client) = state.client.peek().clone() {
        client.close();
      }
      quit_desktop_app();
    }
    DesktopMenuAction::CommandPalette => {
      show_main_window();
      let next = !*palette_open.peek();
      palette_open.set(next);
    }
    DesktopMenuAction::ShowShortcuts => {
      show_main_window();
      let next = !*shortcuts_open.peek();
      shortcuts_open.set(next);
    }
    DesktopMenuAction::NewSession => {
      show_main_window();
      spawn(async move {
        create_quick_session(state).await;
      });
    }
    DesktopMenuAction::OpenLocalFolder => {
      show_main_window();
      if can_pick_local_folder() {
        pick_and_open_local_project(state, false);
      } else {
        let mut scope = state.preferred_files_scope;
        scope.set("local".to_string());
        let mut nav = state.nav;
        nav.set(NavSection::Files);
      }
    }
    DesktopMenuAction::RefreshSnapshot => {
      let seq = *state.connection_seq.peek();
      spawn(async move {
        refresh_snapshot(state, seq).await;
      });
    }
    DesktopMenuAction::Reconnect => {
      if let Some(client) = state.client.peek().clone() {
        client.reconnect_now();
      }
    }
    DesktopMenuAction::NavChat => {
      let mut nav = state.nav;
      nav.set(NavSection::Chat);
    }
    DesktopMenuAction::NavFiles => {
      let mut nav = state.nav;
      nav.set(NavSection::Files);
    }
    DesktopMenuAction::NavRuntime => {
      let mut nav = state.nav;
      if state.peek_capabilities().shows_runtime_nav() {
        nav.set(NavSection::Runtime);
      } else {
        nav.set(NavSection::Schedule);
      }
    }
    DesktopMenuAction::NavSchedule => {
      let mut nav = state.nav;
      nav.set(NavSection::Schedule);
    }
    DesktopMenuAction::NavExtensions => {
      let mut nav = state.nav;
      nav.set(NavSection::Extensions);
    }
    DesktopMenuAction::NavSettings => {
      let mut nav = state.nav;
      nav.set(NavSection::Settings);
    }
    DesktopMenuAction::NavHosts => {
      let mut nav = state.nav;
      nav.set(NavSection::Hosts);
    }
    DesktopMenuAction::CycleTheme => {
      let next = next_theme(&state.theme.read());
      state.set_theme(next);
    }
    DesktopMenuAction::ToggleLocale => {
      let next = (*state.locale.peek()).toggle();
      state.set_locale(next);
    }
    DesktopMenuAction::ToggleQuickTerminal => {
      show_main_window();
      state.toggle_quick_terminal();
    }
  };

  use_desktop_menu_listener(dispatch_action);
  let window_fullscreen = use_desktop_window_events();
  let mut last_menu_locale = use_signal(|| *state.locale.peek());
  let mut last_pending_count = use_signal(|| 0usize);

  // macOS Desktop first-run auto-sync: adopt the user's active iTerm2 / Terminal.app
  // color palette & Nerd Font once when `terminalAppearance` is still at untouched defaults.
  #[cfg(all(feature = "desktop", target_os = "macos", not(test)))]
  use_effect(move || {
    if !state.terminal_appearance.peek().needs_macos_auto_sync() {
      return;
    }
    spawn(async move {
      let (tx, rx) = tokio::sync::oneshot::channel();
      let _ = std::thread::Builder::new()
        .name("dsh-autosync-term-theme".to_string())
        .spawn(move || {
          let _ = tx.send(crate::terminal_theme::detect_macos_terminal_themes());
        });
      if let Ok(found) = rx.await
        && let Some(best) = found.first()
        && state.terminal_appearance.peek().needs_macos_auto_sync()
      {
        let mut next = state.terminal_appearance.peek().clone();
        next.apply_imported(best);
        state.set_terminal_appearance(next);
      }
    });
  });

  // Register the PWA Service Worker once on Web (WASM) over HTTPS / localhost.
  // Pure WebIDL binding via `web-sys`; zero inline JS / zero `eval`.
  #[cfg(target_arch = "wasm32")]
  use_effect(move || {
    if let Some(window) = web_sys::window() {
      let loc = window.location();
      let protocol = loc.protocol().unwrap_or_default();
      let hostname = loc.hostname().unwrap_or_default();
      let secure_origin =
        protocol == "https:" || hostname == "localhost" || hostname == "127.0.0.1";
      if secure_origin {
        let _promise = window.navigator().service_worker().register("/sw.js");
      }
    }
  });

  // Fast foreground-resume probe & reconnect (iOS sceneDidBecomeActive, Desktop focus wake, Web online/visibilitychange).
  use_effect(move || {
    spawn(async move {
      let mut rx = crate::ios_scene::subscribe_foreground_resume();
      while rx.changed().await.is_ok() {
        if let Some(client) = state.client.peek().clone() {
          let probe_connected = cfg!(any(
            target_os = "ios",
            target_os = "android",
            target_arch = "wasm32"
          ));
          let _ = client.resume_foreground(probe_connected).await;
        }
      }
    });
  });

  // Web / PWA: translate browser `visibilitychange` (visible) and `online` events into foreground-resume ticks.
  #[cfg(target_arch = "wasm32")]
  use_effect(move || {
    use wasm_bindgen::JsCast;
    use wasm_bindgen::closure::Closure;

    let Some(window) = web_sys::window() else {
      return;
    };
    let on_online = Closure::<dyn FnMut(web_sys::Event)>::new(move |_: web_sys::Event| {
      crate::ios_scene::notify_foreground_resume();
    });
    let _ = window.add_event_listener_with_callback("online", on_online.as_ref().unchecked_ref());
    on_online.forget();

    if let Some(doc) = window.document() {
      let doc_clone = doc.clone();
      let on_vis = Closure::<dyn FnMut(web_sys::Event)>::new(move |_: web_sys::Event| {
        if doc_clone.visibility_state() == web_sys::VisibilityState::Visible {
          crate::ios_scene::notify_foreground_resume();
        }
      });
      let _ =
        doc.add_event_listener_with_callback("visibilitychange", on_vis.as_ref().unchecked_ref());
      on_vis.forget();
    }
  });

  // Consume incoming `dsh://pair?...` deep links (from iOS `openURLContexts:` / cold launch)
  // and refresh active desktop-to-mobile handoff banners on foreground resume.
  use_effect(move || {
    if cfg!(test) {
      return;
    }
    spawn(async move {
      let mut deep_rx = crate::ios_scene::subscribe_deep_links();
      loop {
        while let Some(link) = crate::ios_scene::take_pending_deep_link() {
          match apply_pairing_deep_link(state, &link).await {
            Ok(msg) => state.notify(BannerKind::Success, msg),
            Err(err) => state.notify(BannerKind::Error, err),
          }
        }
        if deep_rx.changed().await.is_err() {
          break;
        }
      }
    });
    spawn(async move {
      let mut fg_rx = crate::ios_scene::subscribe_foreground_resume();
      while fg_rx.changed().await.is_ok() {
        let seq = *state.connection_seq.peek();
        refresh_active_handoffs(state, seq).await;
      }
    });
  });

  // Auto-connect to the active host on startup:
  // - Native (Desktop / Mobile): connects when `auto_connect` is true and a Bearer token is stored.
  // - Web (WASM): probes `/auth/status` first so an existing `HttpOnly` cookie resumes seamlessly.
  use_effect(move || {
    if *auto_booted.peek() {
      return;
    }
    auto_booted.set(true);
    let candidate = state.hosts.peek().active_host().cloned();
    if let Some(host) = candidate
      && host.auto_connect
    {
      if host.has_token() {
        let host_id = host.id.clone();
        spawn(async move {
          connect_host(state, host_id).await;
        });
      } else if cfg!(target_arch = "wasm32") {
        spawn(async move {
          if let Ok(probe_client) = host.build_client() {
            let authed = probe_client.auth_status().await.unwrap_or(false);
            probe_client.close();
            if authed {
              connect_host(state, host.id).await;
            }
          }
        });
      }
    }
  });

  let store = state.hosts.read().clone();
  let active_host = store.active_host().cloned();
  let conn_state = state.connection_state.read().clone();
  let snap = state.snapshot.read().clone();
  let current_nav = (state.nav)();
  let current_theme = state.theme.read().clone();
  let locale = (state.locale)();
  let sidebar_collapsed = (state.sidebar_collapsed)();
  let rail_collapsed = sidebar_collapsed && !mobile_open();
  let banner = state.banner.read().clone();

  let active_schedules = snap
    .schedules
    .iter()
    .filter(|s| s.status == "active")
    .count();
  let running_sessions_count = snap.sessions.iter().filter(|s| s.running).count();
  let pending_interactions_count =
    snap.pending_approvals.len() + snap.pending_questions.len();
  use_desktop_tray(
    locale,
    connection_state_label_for(&conn_state, locale).to_string(),
    running_sessions_count,
    pending_interactions_count,
  );
  use_effect(use_reactive(&locale, move |next_loc| {
    if *last_menu_locale.peek() != next_loc {
      last_menu_locale.set(next_loc);
      sync_native_menu_locale(next_loc);
    }
  }));
  use_effect(use_reactive(&pending_interactions_count, move |count| {
    let prev = *last_pending_count.peek();
    last_pending_count.set(count);
    set_dock_badge(count);
    if count > prev {
      request_dock_attention(true);
    }
  }));
  let caps = state.capabilities();
  let show_macos_titlebar_inset = has_macos_unified_titlebar() && !window_fullscreen();
  let local_projects = state.local_projects.read().clone();
  let active_local_project = state.active_local_project.read().clone();
  let files_badge_count = snap.workspaces.len()
    + if caps.local_workspace_tools {
      local_projects.len()
    } else {
      0
    };
  let running_local_terminals = (state.local_terminal_running_count)();
  let mut nav_sections: Vec<(NavSection, Option<usize>)> = vec![
    (NavSection::Chat, Some(snap.sessions.len())),
    (NavSection::Files, Some(files_badge_count)),
  ];
  if caps.shows_runtime_nav() {
    nav_sections.push((
      NavSection::Runtime,
      (running_local_terminals > 0).then_some(running_local_terminals),
    ));
  }
  nav_sections.extend([
    (NavSection::Schedule, (active_schedules > 0).then_some(active_schedules)),
    (NavSection::Extensions, Some(snap.bundles.len())),
    (NavSection::Settings, None),
    (NavSection::Hosts, Some(store.hosts.len())),
  ]);

  rsx! {
    document::Title { "DSH Desktop · DeepSeek Harness" }
    document::Link { rel: "manifest", href: "/manifest.webmanifest" }
    document::Link { rel: "icon", r#type: "image/x-icon", href: FAVICON_ICO }
    document::Link { rel: "icon", r#type: "image/svg+xml", href: APP_ICON_SVG }
    document::Link { rel: "apple-touch-icon", href: APPLE_TOUCH_ICON }
    document::Meta { name: "theme-color", content: "#09090b" }
    document::Meta { name: "apple-mobile-web-app-capable", content: "yes" }
    document::Meta { name: "mobile-web-app-capable", content: "yes" }
    document::Meta {
      name: "apple-mobile-web-app-status-bar-style",
      content: "black-translucent",
    }
    document::Meta { name: "apple-mobile-web-app-title", content: "DSH Desktop" }
    document::Meta {
      name: "viewport",
      content: "width=device-width, initial-scale=1, viewport-fit=cover",
    }
    document::Stylesheet { href: APP_CSS }
    ThemeController {
      theme: current_theme.clone(),
      on_theme_change: move |t| {
        let mut sig = state.theme;
        sig.set(t);
      },
    }

    SidebarProvider {
      collapsed: Some(sidebar_collapsed),
      on_collapsed_change: move |next| state.set_sidebar_collapsed(next),
      off_canvas: true,
      mobile_open: Some(mobile_open()),
      on_mobile_open_change: move |open| mobile_open.set(open),
      div {
        class: "flex h-[100dvh] w-full overflow-hidden bg-background text-foreground dsh-app-root dsh-safe-x outline-none",
        "data-locale": locale.code(),
        "data-form-factor": caps.form_factor.code(),
        onkeydown: move |evt: KeyboardEvent| {
          // macOS Desktop handles menu accelerators natively via AppKit (`muda`);
          // other targets (Web, Linux, Windows) handle the same shortcuts here.
          if cfg!(all(feature = "desktop", target_os = "macos")) {
            return;
          }
          let primary = evt.modifiers().meta() || evt.modifiers().ctrl();
          if !primary {
            return;
          }
          let matched = match evt.key() {
            Key::Character(ref ch) if ch.eq_ignore_ascii_case("k") => {
              Some(DesktopMenuAction::CommandPalette)
            }
            Key::Character(ref ch) if ch == "/" || ch == "?" => {
              Some(DesktopMenuAction::ShowShortcuts)
            }
            Key::Character(ref ch) if ch.eq_ignore_ascii_case("t") && evt.modifiers().shift() => {
              Some(DesktopMenuAction::CycleTheme)
            }
            Key::Character(ref ch) if ch == "`" && evt.modifiers().ctrl() => {
              Some(DesktopMenuAction::ToggleQuickTerminal)
            }
            Key::Character(ref ch) if ch == "," => Some(DesktopMenuAction::NavSettings),
            Key::Character(ref ch) if ch == "1" => Some(DesktopMenuAction::NavChat),
            Key::Character(ref ch) if ch == "2" => Some(DesktopMenuAction::NavFiles),
            Key::Character(ref ch) if ch == "3" => Some(DesktopMenuAction::NavRuntime),
            Key::Character(ref ch) if ch == "4" => Some(DesktopMenuAction::NavSchedule),
            Key::Character(ref ch) if ch == "5" => Some(DesktopMenuAction::NavExtensions),
            Key::Character(ref ch) if ch == "6" => Some(DesktopMenuAction::NavSettings),
            Key::Character(ref ch) if ch == "7" => Some(DesktopMenuAction::NavHosts),
            _ => None,
          };
          if let Some(action) = matched {
            evt.prevent_default();
            dispatch_action(action);
          }
        },
        Sidebar { shortcut: 'b', class: "shrink-0",
          SidebarHeader {
            class: if rail_collapsed {
              if show_macos_titlebar_inset {
                "relative flex-col items-center justify-center gap-2 px-1.5 pt-8 pb-3"
              } else {
                "relative flex-col items-center justify-center gap-2 px-1.5 py-3"
              }
            } else if show_macos_titlebar_inset {
              "relative flex-col items-stretch gap-2.5 pt-8 pb-3"
            } else {
              "relative flex-col items-stretch gap-2.5 py-3"
            },
            if show_macos_titlebar_inset {
              div {
                class: "absolute inset-x-0 top-0 h-7 select-none",
                "aria-hidden": "true",
                onmousedown: move |_| start_window_drag(),
                ondoubleclick: move |_| toggle_window_maximized(),
              }
            }
            if rail_collapsed {
              div {
                class: "relative flex items-center justify-center",
                title: "DSH Desktop · {connection_state_label_for(&conn_state, locale)}",
                img {
                  src: APP_ICON_SVG,
                  alt: "DSH Desktop",
                  class: "h-7 w-7 shrink-0 rounded-md",
                }
                span { class: "absolute -bottom-0.5 -right-0.5",
                  Status {
                    variant: connection_status_variant(&conn_state),
                    size: StatusSize::Sm,
                  }
                }
              }
            } else {
              div { class: "flex items-center justify-between gap-2",
                div { class: "flex items-center gap-2 min-w-0",
                  img {
                    src: APP_ICON_SVG,
                    alt: "DSH Desktop",
                    class: "h-7 w-7 shrink-0 rounded-md",
                  }
                  div { class: "min-w-0",
                    div { class: "truncate text-sm font-semibold leading-tight text-sidebar-foreground",
                      "DSH Desktop"
                    }
                    div { class: "truncate text-[11px] text-muted-foreground",
                      "Remote Agent Client"
                    }
                  }
                }
                Status {
                  variant: connection_status_variant(&conn_state),
                  size: StatusSize::Md,
                  label: connection_state_label_for(&conn_state, locale).to_string(),
                }
              }

              // Quick multi-Host switcher right in the sidebar header
              if !store.hosts.is_empty() {
                NativeSelect {
                  size: NativeSelectSize::Sm,
                  "aria-label": locale.t(CopyKey::SelectHostAria),
                  on_value_change: move |host_id: String| {
                    spawn(async move {
                      connect_host(state, host_id).await;
                    });
                  },
                  for host in store.hosts.iter() {
                    NativeSelectOption {
                      key: "{host.id}",
                      value: host.id.clone(),
                      selected: store.active_host_id.as_deref() == Some(host.id.as_str()),
                      "{host.name}"
                    }
                  }
                }
              }
            }
          }

          SidebarContent {
            class: if rail_collapsed { "space-y-1 px-1.5 py-2" } else { "space-y-3" },
            SidebarGroup { class: if rail_collapsed { "gap-1 py-1" } else { "" },
              if !rail_collapsed {
                SidebarGroupLabel { "{locale.t(CopyKey::SidebarGroupWorkspace)}" }
              }
              for (section, count) in nav_sections {
                {
                  let section_label = section.label_for_caps(locale, caps);
                  rsx! {
                    SidebarItem {
                      active: current_nav == section,
                      title: section_label,
                      "aria-label": section_label,
                      onclick: move |_| {
                        let mut nav = state.nav;
                        nav.set(section);
                        mobile_open.set(false);
                      },
                      class: if rail_collapsed {
                        "relative w-full justify-center px-0"
                      } else {
                        "w-full justify-between text-left"
                      },
                      if rail_collapsed {
                        NavIcon { section }
                        if let Some(n) = count
                          && n > 0
                        {
                          span { class: "absolute right-1 top-1 h-1.5 w-1.5 rounded-full bg-primary" }
                        }
                      } else {
                        div { class: "flex min-w-0 items-center gap-2",
                          NavIcon { section }
                          span { class: "truncate", "{section_label}" }
                        }
                        if let Some(n) = count {
                          Badge {
                            variant: if current_nav == section { BadgeVariant::Default } else { BadgeVariant::Secondary },
                            style: BadgeStyle::Soft,
                            size: BadgeSize::Xs,
                            pill: true,
                            "{n}"
                          }
                        }
                      }
                    }
                  }
                }
              }
            }

            if !rail_collapsed && caps.local_workspace_tools {
              Separator {}
              SidebarGroup {
                div { class: "flex items-center justify-between px-2 pb-0.5",
                  SidebarGroupLabel { class: "p-0",
                    if locale == Locale::EnUs {
                      "Local Projects ({local_projects.len()})"
                    } else {
                      "本机项目 ({local_projects.len()})"
                    }
                  }
                  if can_pick_local_folder() {
                    Button {
                      variant: ButtonVariant::Ghost,
                      size: ButtonSize::Xs,
                      class: "h-5 px-1.5 text-[11px]",
                      title: locale.pick("打开本地项目文件夹…", "Open local project folder…"),
                      onclick: move |_| pick_and_open_local_project(state, false),
                      "+"
                    }
                  }
                }
                if local_projects.is_empty() {
                  button {
                    r#type: "button",
                    class: "flex w-full items-center gap-1.5 rounded-md border border-dashed border-border px-2 py-1.5 text-left text-xs text-muted-foreground hover:border-primary/50 hover:text-foreground transition-colors",
                    onclick: move |_| {
                      if can_pick_local_folder() {
                        pick_and_open_local_project(state, false);
                      } else {
                        let mut scope = state.preferred_files_scope;
                        scope.set("local".to_string());
                        let mut nav = state.nav;
                        nav.set(NavSection::Files);
                      }
                    },
                    {locale.pick("+ 打开本地项目…", "+ Open local project…")}
                  }
                } else {
                  for proj in local_projects.iter().take(6) {
                    {
                      let p_files = proj.clone();
                      let p_term = proj.clone();
                      let pname = local_project_name(proj);
                      let is_active = active_local_project.as_deref() == Some(proj.as_str());
                      let row_cls = if is_active {
                        "group/lp flex items-center justify-between gap-1 rounded-md bg-sidebar-accent px-2 py-1.5 text-xs text-sidebar-accent-foreground"
                      } else {
                        "group/lp flex items-center justify-between gap-1 rounded-md px-2 py-1.5 text-xs text-muted-foreground hover:bg-sidebar-accent hover:text-sidebar-accent-foreground"
                      };
                      rsx! {
                        div { key: "sidebar-lp-{proj}", class: "{row_cls}",
                          button {
                            r#type: "button",
                            class: "min-w-0 flex-1 text-left",
                            title: "{proj}",
                            onclick: move |_| state.open_local_files_at(p_files.clone()),
                            div { class: "truncate font-medium text-sidebar-foreground", "{pname}" }
                            div { class: "truncate dsh-mono text-[10px]", "{proj}" }
                          }
                          button {
                            r#type: "button",
                            class: "shrink-0 rounded px-1 py-0.5 dsh-mono text-[10px] text-muted-foreground hover:bg-background hover:text-foreground",
                            title: locale.pick("在此目录打开本机终端", "Open Local Terminal here"),
                            onclick: move |_| state.open_local_terminal_at(p_term.clone()),
                            ">_"
                          }
                        }
                      }
                    }
                  }
                }
              }
            }

            if !rail_collapsed && (!snap.bridge_nodes.is_empty() || state.active_bridge_node.read().is_some()) {
              {
                let active_bridge = state.active_bridge_node.read().clone();
                rsx! {
                  Separator {}
                  SidebarGroup {
                    SidebarGroupLabel {
                      if locale == Locale::EnUs {
                        "Desktop Nodes ({snap.bridge_nodes.len()})"
                      } else {
                        "在线桌面节点 ({snap.bridge_nodes.len()})"
                      }
                    }
                    for bn in snap.bridge_nodes.iter().take(6) {
                      {
                        let nid = bn.node_id.clone();
                        let display = if bn.name.trim().is_empty() {
                          bn.node_id.clone()
                        } else {
                          bn.name.clone()
                        };
                        let is_active = active_bridge
                          .as_ref()
                          .is_some_and(|(cur, _)| cur == &bn.node_id);
                        let nid_click = nid.clone();
                        let name_click = display.clone();
                        let row_cls = if is_active {
                          "flex w-full items-center justify-between gap-1.5 rounded-md bg-primary/15 px-2 py-1.5 text-left text-xs font-medium text-primary"
                        } else {
                          "flex w-full items-center justify-between gap-1.5 rounded-md px-2 py-1.5 text-left text-xs text-muted-foreground hover:bg-sidebar-accent hover:text-sidebar-accent-foreground"
                        };
                        rsx! {
                          button {
                            key: "sidebar-bn-{nid}",
                            r#type: "button",
                            class: "{row_cls}",
                            onclick: move |_| {
                              mobile_open.set(false);
                              let id = nid_click.clone();
                              let nm = name_click.clone();
                              spawn(async move {
                                let _ = connect_bridge_node(state, id, nm).await;
                              });
                            },
                            div { class: "flex min-w-0 items-center gap-1.5",
                              Status { variant: StatusVariant::Success, size: StatusSize::Sm }
                              span { class: "truncate", "{display}" }
                            }
                            span { class: "shrink-0 text-[10px]",
                              if is_active {
                                {locale.pick("已接管", "Active")}
                              } else {
                                {locale.pick("在线", "Online")}
                              }
                            }
                          }
                        }
                      }
                    }
                    if active_bridge.is_some() {
                      button {
                        r#type: "button",
                        class: "mt-1 w-full rounded-md border border-border px-2 py-1 text-center text-[11px] text-muted-foreground hover:bg-sidebar-accent hover:text-foreground",
                        onclick: move |_| {
                          mobile_open.set(false);
                          spawn(async move {
                            disconnect_bridge_node(state).await;
                          });
                        },
                        {locale.pick("返回云端服务器", "Return to Cloud Server")}
                      }
                    }
                  }
                }
              }
            }

            if !rail_collapsed && !snap.workspaces.is_empty() {
              Separator {}
              SidebarGroup {
                SidebarGroupLabel {
                  if locale == Locale::EnUs {
                    "Remote Workspaces ({snap.workspaces.len()})"
                  } else {
                    "远端工作区 ({snap.workspaces.len()})"
                  }
                }
                for ws in snap.workspaces.iter().take(6) {
                  div {
                    key: "{ws.workspace_id}",
                    class: "rounded-md px-2 py-1.5 text-xs text-muted-foreground hover:bg-sidebar-accent hover:text-sidebar-accent-foreground",
                    div { class: "truncate font-medium text-sidebar-foreground", "{ws.title}" }
                    div { class: "truncate dsh-mono text-[11px]", "{ws.path}" }
                  }
                }
              }
            }
          }

          SidebarFooter {
            class: if rail_collapsed { "flex flex-col items-center gap-1 p-1.5" } else { "space-y-1.5" },
            if rail_collapsed {
              Button {
                variant: ButtonVariant::Ghost,
                size: ButtonSize::Xs,
                title: theme_label(&current_theme, locale),
                "aria-label": theme_label(&current_theme, locale),
                onclick: move |_| {
                  let next = next_theme(&state.theme.read());
                  state.set_theme(next);
                },
                "{theme_short_icon(&current_theme)}"
              }
              Button {
                variant: ButtonVariant::Ghost,
                size: ButtonSize::Xs,
                title: locale.t(CopyKey::LanguageSwitchTitle),
                "aria-label": locale.t(CopyKey::LanguageSwitchTitle),
                onclick: move |_| {
                  state.set_locale(locale.toggle());
                },
                "{locale.short_toggle_label()}"
              }
            } else {
              div { class: "grid grid-cols-2 gap-1",
                Button {
                  variant: ButtonVariant::Ghost,
                  size: ButtonSize::Xs,
                  class: "w-full min-w-0 justify-center gap-1 px-2 text-xs text-sidebar-foreground/90",
                  title: theme_label(&current_theme, locale),
                  "aria-label": theme_label(&current_theme, locale),
                  onclick: move |_| {
                    let next = next_theme(&state.theme.read());
                    state.set_theme(next);
                  },
                  span { class: "shrink-0", "{theme_short_icon(&current_theme)}" }
                  span { class: "truncate", "{theme_short_label(&current_theme, locale)}" }
                }
                Button {
                  variant: ButtonVariant::Ghost,
                  size: ButtonSize::Xs,
                  class: "w-full min-w-0 justify-center px-2 text-xs text-sidebar-foreground/90",
                  title: locale.t(CopyKey::LanguageSwitchTitle),
                  "aria-label": locale.t(CopyKey::LanguageSwitchTitle),
                  onclick: move |_| {
                    state.set_locale(locale.toggle());
                  },
                  "{locale.short_toggle_label()}"
                }
              }
              if let Some(host) = &active_host {
                div { class: "flex items-center justify-between gap-1.5 px-1.5 pb-0.5",
                  div { class: "min-w-0 flex-1 truncate text-[11px] text-muted-foreground dsh-mono",
                    title: "{host.base_url}",
                    "{host.base_url}"
                  }
                  if matches!(conn_state, ConnectionState::Connected { .. } | ConnectionState::Reconnecting { .. }) {
                    Button {
                      variant: ButtonVariant::Ghost,
                      size: ButtonSize::Xs,
                      class: "h-6 shrink-0 px-1.5 text-[11px] text-muted-foreground hover:text-foreground",
                      title: locale.t(CopyKey::Reconnect),
                      "aria-label": locale.t(CopyKey::Reconnect),
                      onclick: move |_| {
                        if let Some(client) = state.client.peek().clone() {
                          client.reconnect_now();
                        }
                      },
                      "{locale.t(CopyKey::Reconnect)}"
                    }
                  }
                }
              }
            }
          }
        }

        // Main viewport column
        div { class: "flex min-w-0 flex-1 flex-col overflow-hidden",
          header {
            class: "flex min-h-13 shrink-0 items-center justify-between gap-2 sm:gap-3 border-b border-border bg-card/80 px-3 sm:px-4 dsh-safe-top select-none overflow-hidden",
            onmousedown: move |_| {
              if has_macos_unified_titlebar() {
                start_window_drag();
              }
            },
            ondoubleclick: move |_| {
              if has_macos_unified_titlebar() {
                toggle_window_maximized();
              }
            },
            div { class: "flex min-w-0 flex-1 items-center gap-2.5 overflow-hidden",
              div {
                class: "shrink-0",
                onmousedown: move |evt: MouseEvent| evt.stop_propagation(),
                SidebarTrigger {
                  "aria-label": if locale == Locale::EnUs { "Toggle sidebar" } else { "切换侧边栏" },
                  span { class: "text-base leading-none", "☰" }
                }
              }
              div { class: "min-w-0 flex-1 overflow-hidden",
                div { class: "truncate text-sm font-semibold leading-tight text-foreground",
                  "{current_nav.label_for_caps(locale, caps)}"
                }
                div { class: "hidden truncate text-xs leading-tight text-muted-foreground sm:block",
                  "{current_nav.subtitle_for_caps(locale, caps)}"
                }
              }
            }

            div {
              class: "flex shrink-0 items-center gap-1.5 sm:gap-2",
              onmousedown: move |evt: MouseEvent| evt.stop_propagation(),
              if caps.local_pty && current_nav != NavSection::Runtime {
                {
                  let qopen = (state.quick_terminal_open)();
                  rsx! {
                    Button {
                      variant: if qopen { ButtonVariant::Secondary } else { ButtonVariant::Outline },
                      size: ButtonSize::Xs,
                      class: "hidden sm:inline-flex items-center gap-1.5 px-2 text-muted-foreground whitespace-nowrap",
                      title: locale.pick("打开 / 隐藏底部快捷终端 (⌃`)", "Toggle Quick Local Terminal (⌃`)"),
                      onclick: move |_| state.toggle_quick_terminal(),
                      span { class: "dsh-mono text-[11px]", ">_" }
                      if running_local_terminals > 0 {
                        span { class: "text-[11px] font-medium text-foreground", "{running_local_terminals}" }
                      }
                      Kbd { size: KbdSize::Sm, "⌃`" }
                    }
                  }
                }
              }
              Button {
                variant: ButtonVariant::Outline,
                size: ButtonSize::Xs,
                class: "hidden sm:inline-flex items-center gap-1.5 px-2 text-muted-foreground whitespace-nowrap",
                title: "{locale.t(CopyKey::CommandPalette)} (⌘K)",
                onclick: move |_| palette_open.set(true),
                span { class: "hidden lg:inline", "{locale.t(CopyKey::CommandPalette)}" }
                Kbd { size: KbdSize::Sm, "⌘K" }
              }
              Button {
                variant: ButtonVariant::Ghost,
                size: ButtonSize::Xs,
                class: "hidden xl:inline-flex items-center gap-1 px-2 text-muted-foreground whitespace-nowrap",
                title: "{locale.t(CopyKey::Shortcuts)} (⌘/)",
                onclick: move |_| shortcuts_open.set(true),
                span { "{locale.t(CopyKey::Shortcuts)}" }
                Kbd { size: KbdSize::Sm, "⌘/" }
              }
              if !snap.pending_approvals.is_empty() || !snap.pending_questions.is_empty() {
                Badge {
                  variant: BadgeVariant::Warning,
                  style: BadgeStyle::Solid,
                  size: BadgeSize::Sm,
                  pill: true,
                  class: "shrink-0 whitespace-nowrap",
                  "{locale.t(CopyKey::PendingInteractions)} ({snap.pending_approvals.len() + snap.pending_questions.len()})"
                }
              }
              if let Some((_, bridge_name)) = state.active_bridge_node.read().clone() {
                div { class: "inline-flex items-center gap-1 shrink-0",
                  Badge {
                    variant: BadgeVariant::Default,
                    style: BadgeStyle::Solid,
                    size: BadgeSize::Sm,
                    pill: true,
                    class: "max-w-32 truncate whitespace-nowrap",
                    "🖥 {bridge_name}"
                  }
                  Button {
                    variant: ButtonVariant::Ghost,
                    size: ButtonSize::Xs,
                    class: "h-6 px-1.5 text-[11px] whitespace-nowrap",
                    title: locale.pick("退出远程桌面接管并返回云端服务器", "Return to cloud server"),
                    onclick: move |_| {
                      spawn(async move {
                        disconnect_bridge_node(state).await;
                      });
                    },
                    {locale.pick("云端", "Cloud")}
                  }
                }
              }
              Badge {
                variant: connection_badge_variant(&conn_state),
                style: BadgeStyle::Soft,
                size: BadgeSize::Sm,
                pill: true,
                class: "gap-1.5 shrink-0 whitespace-nowrap",
                Status {
                  variant: connection_status_variant(&conn_state),
                  size: StatusSize::Sm,
                }
                span { "{connection_state_label_for(&conn_state, locale)}" }
              }
            }
          }

          // Optional dismissible notification banner
          if let Some(msg) = banner {
            div { class: "shrink-0 border-b border-border px-4 py-2 bg-background",
              Alert {
                variant: match msg.kind {
                  BannerKind::Success => AlertVariant::Success,
                  BannerKind::Error => AlertVariant::Destructive,
                  BannerKind::Info => AlertVariant::Info,
                },
                style: AlertStyle::Soft,
                class: "flex items-center justify-between gap-3 py-2 px-3",
                AlertDescription { class: "min-w-0 flex-1 break-all text-xs", "{msg.text}" }
                div { class: "flex shrink-0 items-center gap-1.5",
                  if let Some(BannerAction::RevealPath(path)) = msg.action.clone() {
                    Button {
                      variant: ButtonVariant::Outline,
                      size: ButtonSize::Xs,
                      onclick: move |_| {
                        crate::desktop::reveal_in_finder(&path);
                      },
                      if locale == Locale::EnUs { "Reveal in Finder" } else { "在访达中显示" }
                    }
                  }
                  Button {
                    variant: ButtonVariant::Ghost,
                    size: ButtonSize::Xs,
                    onclick: move |_| {
                      let mut b = state.banner;
                      b.set(None);
                    },
                    "{locale.t(CopyKey::Close)}"
                  }
                }
              }
            }
          }

          // Zero-scan incoming Desktop -> Mobile Session Handoff banner
          if let Some(incoming_handoff) = snap
            .active_handoffs
            .iter()
            .find(|h| !state.published_handoff_ids.read().iter().any(|id| id == &h.id))
            .cloned()
          {
            HandoffTakeoverBanner {
              handoff: incoming_handoff,
              on_take_over: move |h: SessionHandoffRecord| {
                spawn(async move {
                  take_over_handoff(state, h).await;
                });
              },
              on_dismiss: move |hid: String| {
                spawn(async move {
                  dismiss_active_handoff(state, hid).await;
                });
              },
            }
          }

          main { class: "min-w-0 flex-1 overflow-y-auto overflow-x-hidden dsh-safe-bottom-md",
            match current_nav {
              NavSection::Hosts => rsx! { HostsView {} },
              NavSection::Chat => rsx! { ChatView {} },
              NavSection::Files => rsx! { FilesView {} },
              NavSection::Runtime => rsx! { RuntimeView {} },
              NavSection::Schedule => rsx! { ScheduleView {} },
              NavSection::Extensions => rsx! { ExtensionsView {} },
              NavSection::Settings => rsx! { SettingsView {} },
            }
          }

          if caps.local_pty
            && (state.quick_terminal_open)()
            && current_nav != NavSection::Runtime
          {
            QuickLocalTerminalDrawer {}
          }

          // Mobile (< 768px) fixed safe-area bottom navigation bar with >= 48px touch targets.
          nav {
            "aria-label": locale.pick("移动端底部导航", "Mobile navigation"),
            class: "grid grid-cols-5 shrink-0 border-t border-border bg-card/95 backdrop-blur dsh-safe-bottom md:hidden",
            for (section, short_zh, short_en) in [
              (NavSection::Chat, "会话", "Chat"),
              (NavSection::Files, "文件", "Files"),
              (NavSection::Schedule, "任务", "Tasks"),
              (NavSection::Hosts, "节点", "Nodes"),
              (NavSection::Settings, "设置", "Settings"),
            ] {
              {
                let is_active = current_nav == section
                  || (section == NavSection::Schedule
                    && current_nav == NavSection::Runtime
                    && !caps.shows_runtime_nav());
                let show_pending = section == NavSection::Chat && pending_interactions_count > 0;
                let show_active_tasks = section == NavSection::Schedule && active_schedules > 0;
                let show_conn_dot = section == NavSection::Hosts;
                let btn_cls = if is_active {
                  "relative flex min-h-[52px] flex-col items-center justify-center gap-1 px-1 py-1.5 text-[10px] font-semibold leading-none text-primary transition-colors"
                } else {
                  "relative flex min-h-[52px] flex-col items-center justify-center gap-1 px-1 py-1.5 text-[10px] font-medium leading-none text-muted-foreground hover:text-foreground transition-colors"
                };
                rsx! {
                  button {
                    key: "mob-{short_en}",
                    r#type: "button",
                    class: "{btn_cls}",
                    "aria-current": if is_active { "page" } else { "false" },
                    onclick: move |_| {
                      let mut nav = state.nav;
                      nav.set(section);
                      mobile_open.set(false);
                    },
                    span { class: "relative inline-flex items-center justify-center",
                      NavIcon { section }
                      if show_pending {
                        span {
                          class: "absolute -right-2 -top-1 inline-flex min-w-[14px] h-[14px] items-center justify-center rounded-full bg-warning px-1 text-[9px] font-bold text-warning-foreground",
                          "{pending_interactions_count}"
                        }
                      } else if show_active_tasks {
                        span {
                          class: "absolute -right-2 -top-1 inline-flex min-w-[14px] h-[14px] items-center justify-center rounded-full bg-primary px-1 text-[9px] font-bold text-primary-foreground",
                          "{active_schedules}"
                        }
                      } else if show_conn_dot {
                        span { class: "absolute -right-1.5 -top-0.5",
                          Status {
                            variant: connection_status_variant(&conn_state),
                            size: StatusSize::Sm,
                          }
                        }
                      }
                    }
                    span { class: "max-w-full truncate",
                      {locale.pick(short_zh, short_en)}
                    }
                  }
                }
              }
            }
          }
        }
      }

      CommandPalette {
        open: palette_open,
        on_action: dispatch_action,
      }
      ShortcutsDialog { open: shortcuts_open }
      InteractionModals {}
    }
  }
}

/// Top banner notifying a signed-in client that another device published a session handoff.
#[component]
pub fn HandoffTakeoverBanner(
  handoff: SessionHandoffRecord,
  on_take_over: EventHandler<SessionHandoffRecord>,
  on_dismiss: EventHandler<String>,
) -> Element {
  let state = try_use_context::<AppState>();
  let locale = state.map(|s| (s.locale)()).unwrap_or(Locale::ZhCn);
  let title = if handoff.title.trim().is_empty() {
    handoff.session_id.clone()
  } else {
    handoff.title.clone()
  };
  let source = if handoff.source_device.trim().is_empty() {
    "DSH Desktop".to_string()
  } else {
    handoff.source_device.clone()
  };
  let node_badge = handoff.node_name.clone().or_else(|| handoff.node_id.clone());
  let h_take = handoff.clone();
  let h_id = handoff.id.clone();

  rsx! {
    div { class: "shrink-0 border-b border-primary/30 bg-primary/10 px-3 py-2 sm:px-4",
      div { class: "flex flex-wrap items-center justify-between gap-2 text-xs",
        div { class: "flex min-w-0 flex-1 flex-wrap items-center gap-1.5",
          Badge {
            variant: BadgeVariant::Default,
            style: BadgeStyle::Solid,
            size: BadgeSize::Xs,
            {locale.pick("会话接力", "Handoff")}
          }
          span { class: "truncate font-medium text-foreground",
            if locale == Locale::EnUs {
              "{source} sent session: {title}"
            } else {
              "{source} 发来会话：{title}"
            }
          }
          if let Some(node_lbl) = node_badge {
            Badge {
              variant: BadgeVariant::Outline,
              style: BadgeStyle::Outline,
              size: BadgeSize::Xs,
              class: "dsh-mono",
              "{node_lbl}"
            }
          }
        }
        div { class: "flex shrink-0 items-center gap-1.5",
          Button {
            variant: ButtonVariant::Primary,
            size: ButtonSize::Xs,
            class: "whitespace-nowrap shrink-0",
            onclick: move |_| on_take_over.call(h_take.clone()),
            {locale.pick("一键接管", "Take Over")}
          }
          Button {
            variant: ButtonVariant::Ghost,
            size: ButtonSize::Xs,
            class: "whitespace-nowrap shrink-0",
            onclick: move |_| on_dismiss.call(h_id.clone()),
            {locale.pick("忽略", "Dismiss")}
          }
        }
      }
    }
  }
}
