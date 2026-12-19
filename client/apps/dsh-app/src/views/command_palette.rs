//! Global Command Palette (`Cmd/Ctrl + K`) built on `dioxus-shadcn` `Command` + `Dialog`.
//!
//! Enables instant keyboard navigation across workspaces/sessions, views, hosts, and app actions.

use dioxus::prelude::*;
use dioxus_shadcn::{
  Command, CommandEmpty, CommandGroup, CommandInput, CommandItem, CommandLabel, CommandList,
  CommandSeparator, CommandShortcut, Dialog, DialogContent, DialogOverlay, DialogTitle, Spinner,
  SpinnerSize, command_matches,
};
use dsh_client_rs::SessionSearchItem;

use crate::desktop::{DesktopMenuAction, can_pick_local_folder};
use crate::i18n::{CopyKey, Locale};
use crate::local_fs::local_project_name;
use crate::state::{AppState, NavSection, connect_host};
use crate::transcript::session_display_title;

/// Modal command palette controlled by `open` signal.
#[component]
pub fn CommandPalette(
  open: Signal<bool>,
  on_action: EventHandler<DesktopMenuAction>,
) -> Element {
  let state = use_context::<AppState>();
  let mut query = use_signal(String::new);
  let mut remote_hits = use_signal(Vec::<SessionSearchItem>::new);
  let mut remote_has_more = use_signal(|| false);
  let mut remote_searching = use_signal(|| false);
  let mut search_seq = use_signal(|| 0u64);

  let q = query.read().clone();
  let is_open = open();
  let snap = state.snapshot.read().clone();
  let store = state.hosts.read().clone();
  let connected = state.client.read().is_some();
  let locale = (state.locale)();

  // Trigger live cross-session content search (`session/search`) when >= 2 chars are entered.
  use_effect(use_reactive((&q, &is_open, &connected), move |(raw_q, opened, online)| {
    let seq = search_seq.peek().wrapping_add(1);
    search_seq.set(seq);
    let trimmed = raw_q.trim().to_string();
    if !opened || !online || trimmed.chars().count() < 2 {
      remote_hits.set(Vec::new());
      remote_has_more.set(false);
      remote_searching.set(false);
      return;
    }
    remote_searching.set(true);
    spawn(async move {
      let Some(client) = state.client.peek().clone() else {
        remote_searching.set(false);
        return;
      };
      if let Ok(res) = client.search_sessions(trimmed).await
        && *search_seq.peek() == seq
      {
        remote_has_more.set(res.has_more);
        remote_hits.set(res.items);
      }
      if *search_seq.peek() == seq {
        remote_searching.set(false);
      }
    });
  }));

  let caps = state.capabilities();
  let quick_actions: Vec<(&str, &str, &str, DesktopMenuAction)> = vec![
    (
      "action:new-session",
      locale.t(CopyKey::ActionNewSession),
      "⌘N",
      DesktopMenuAction::NewSession,
    ),
    (
      "action:open-local-folder",
      locale.pick("打开本地项目文件夹…", "Open Local Project Folder…"),
      "⌘O",
      DesktopMenuAction::OpenLocalFolder,
    ),
    (
      "action:toggle-quick-terminal",
      locale.pick("打开 / 隐藏底部快捷终端", "Toggle Quick Local Terminal"),
      "⌃`",
      DesktopMenuAction::ToggleQuickTerminal,
    ),
    (
      "action:shortcuts",
      locale.t(CopyKey::ActionShortcuts),
      "⌘/",
      DesktopMenuAction::ShowShortcuts,
    ),
    (
      "action:cycle-theme",
      locale.t(CopyKey::ActionCycleTheme),
      "⇧⌘T",
      DesktopMenuAction::CycleTheme,
    ),
    (
      "action:toggle-locale",
      locale.t(CopyKey::ActionToggleLocale),
      "",
      DesktopMenuAction::ToggleLocale,
    ),
    (
      "action:refresh",
      locale.t(CopyKey::ActionRefresh),
      "⌘R",
      DesktopMenuAction::RefreshSnapshot,
    ),
    (
      "action:reconnect",
      locale.t(CopyKey::ActionReconnect),
      "",
      DesktopMenuAction::Reconnect,
    ),
  ]
  .into_iter()
  .filter(|(_, label, _, action)| {
    let available = match action {
      DesktopMenuAction::RefreshSnapshot | DesktopMenuAction::Reconnect => connected,
      DesktopMenuAction::OpenLocalFolder => caps.local_workspace_tools || can_pick_local_folder(),
      DesktopMenuAction::ToggleQuickTerminal => caps.local_pty,
      _ => true,
    };
    available && command_matches(label, &q)
  })
  .collect();

  let nav_prefix = match locale {
    Locale::ZhCn => "跳转到：",
    Locale::EnUs => "Go to: ",
  };
  let nav_entries: Vec<(&str, String, &str, DesktopMenuAction)> = [
    (
      true,
      "nav:chat",
      format!("{nav_prefix}{}", NavSection::Chat.label_for_caps(locale, caps)),
      "⌘1",
      DesktopMenuAction::NavChat,
    ),
    (
      true,
      "nav:files",
      format!("{nav_prefix}{}", NavSection::Files.label_for_caps(locale, caps)),
      "⌘2",
      DesktopMenuAction::NavFiles,
    ),
    (
      caps.shows_runtime_nav(),
      "nav:runtime",
      format!("{nav_prefix}{}", NavSection::Runtime.label_for_caps(locale, caps)),
      "⌘3",
      DesktopMenuAction::NavRuntime,
    ),
    (
      true,
      "nav:schedule",
      format!("{nav_prefix}{}", NavSection::Schedule.label_for_caps(locale, caps)),
      "⌘4",
      DesktopMenuAction::NavSchedule,
    ),
    (
      true,
      "nav:extensions",
      format!("{nav_prefix}{}", NavSection::Extensions.label_for_caps(locale, caps)),
      "⌘5",
      DesktopMenuAction::NavExtensions,
    ),
    (
      true,
      "nav:settings",
      format!("{nav_prefix}{}", NavSection::Settings.label_for_caps(locale, caps)),
      "⌘6 / ⌘,",
      DesktopMenuAction::NavSettings,
    ),
    (
      true,
      "nav:hosts",
      format!("{nav_prefix}{}", NavSection::Hosts.label_for_caps(locale, caps)),
      "⌘7",
      DesktopMenuAction::NavHosts,
    ),
  ]
  .into_iter()
  .filter_map(|(enabled, id, label, shortcut, action)| {
    if enabled && command_matches(&label, &q) {
      Some((id, label, shortcut, action))
    } else {
      None
    }
  })
  .collect();

  let matching_sessions: Vec<(String, String)> = snap
    .sessions
    .iter()
    .filter_map(|s| {
      let title = session_display_title(s);
      let hay = format!("{title} {}", s.session_id);
      if command_matches(&hay, &q) {
        Some((s.session_id.clone(), title))
      } else {
        None
      }
    })
    .take(12)
    .collect();

  let matching_local_projects: Vec<(String, String)> = if caps.local_workspace_tools {
    state
      .local_projects
      .read()
      .iter()
      .filter_map(|path| {
        let name = local_project_name(path);
        let hay = format!("{name} {path}");
        if command_matches(&hay, &q) {
          Some((path.clone(), name))
        } else {
          None
        }
      })
      .take(10)
      .collect()
  } else {
    Vec::new()
  };

  let matching_hosts: Vec<(String, String, String)> = store
    .hosts
    .iter()
    .filter_map(|h| {
      let hay = format!("{} {}", h.name, h.base_url);
      if command_matches(&hay, &q) {
        Some((h.id.clone(), h.name.clone(), h.base_url.clone()))
      } else {
        None
      }
    })
    .collect();

  let remote_content_hits = remote_hits.read().clone();

  let has_any = !quick_actions.is_empty()
    || !nav_entries.is_empty()
    || !matching_local_projects.is_empty()
    || !matching_sessions.is_empty()
    || !remote_content_hits.is_empty()
    || !matching_hosts.is_empty()
    || remote_searching();

  let mut handle_select = move |selected: String| {
    open.set(false);
    query.set(String::new());

    if let Some(dir) = selected.strip_prefix("local:") {
      state.open_local_files_at(dir.to_string());
      return;
    }
    if let Some(sid) = selected.strip_prefix("session:") {
      let mut snap_sig = state.snapshot;
      snap_sig.write().active_session_id = Some(sid.to_string());
      let mut nav_sig = state.nav;
      nav_sig.set(NavSection::Chat);
      return;
    }
    if let Some(host_id) = selected.strip_prefix("host:") {
      let hid = host_id.to_string();
      spawn(async move {
        connect_host(state, hid).await;
      });
      return;
    }

    let action = match selected.as_str() {
      "action:new-session" => Some(DesktopMenuAction::NewSession),
      "action:open-local-folder" => Some(DesktopMenuAction::OpenLocalFolder),
      "action:toggle-quick-terminal" => Some(DesktopMenuAction::ToggleQuickTerminal),
      "action:shortcuts" => Some(DesktopMenuAction::ShowShortcuts),
      "action:cycle-theme" => Some(DesktopMenuAction::CycleTheme),
      "action:toggle-locale" => Some(DesktopMenuAction::ToggleLocale),
      "action:refresh" => Some(DesktopMenuAction::RefreshSnapshot),
      "action:reconnect" => Some(DesktopMenuAction::Reconnect),
      "nav:chat" => Some(DesktopMenuAction::NavChat),
      "nav:files" => Some(DesktopMenuAction::NavFiles),
      "nav:runtime" => Some(DesktopMenuAction::NavRuntime),
      "nav:schedule" => Some(DesktopMenuAction::NavSchedule),
      "nav:extensions" => Some(DesktopMenuAction::NavExtensions),
      "nav:settings" => Some(DesktopMenuAction::NavSettings),
      "nav:hosts" => Some(DesktopMenuAction::NavHosts),
      _ => None,
    };
    if let Some(act) = action {
      on_action.call(act);
    }
  };

  rsx! {
    Dialog {
      open: Some(open()),
      on_open_change: move |next| {
        open.set(next);
        if !next {
          query.set(String::new());
        }
      },
      DialogOverlay {}
      DialogContent { class: "max-w-xl p-0 overflow-hidden",
        DialogTitle { class: "sr-only", "{locale.t(CopyKey::PaletteTitle)}" }
        Command {
          on_select: move |val: String| handle_select(val),
          div { class: "border-b border-border px-2",
            CommandInput {
              value: q.clone(),
              placeholder: locale.t(CopyKey::PalettePlaceholder),
              oninput: move |evt: FormEvent| query.set(evt.value()),
            }
          }
          CommandList { class: "max-h-96 p-1.5",
            if !has_any {
              CommandEmpty { "{locale.t(CopyKey::PaletteEmpty)}" }
            }

            if !quick_actions.is_empty() {
              CommandGroup {
                CommandLabel { "{locale.t(CopyKey::PaletteQuickActions)}" }
                for (id, label, shortcut, _) in quick_actions {
                  CommandItem {
                    key: "{id}",
                    id: id.to_string(),
                    value: Some(id.to_string()),
                    span { "{label}" }
                    if !shortcut.is_empty() {
                      CommandShortcut { "{shortcut}" }
                    }
                  }
                }
              }
            }

            if !matching_local_projects.is_empty() {
              CommandSeparator {}
              CommandGroup {
                CommandLabel { {locale.pick("本机项目 (Local)", "Local Projects")} }
                for (path, name) in matching_local_projects {
                  {
                    let val = format!("local:{path}");
                    rsx! {
                      CommandItem {
                        key: "{val}",
                        id: val.clone(),
                        value: Some(val),
                        span { class: "truncate", "📁 {name}" }
                        CommandShortcut { class: "max-w-52 truncate dsh-mono", "{path}" }
                      }
                    }
                  }
                }
              }
            }

            if !matching_sessions.is_empty() {
              CommandSeparator {}
              CommandGroup {
                CommandLabel { "{locale.t(CopyKey::PaletteSwitchSession)}" }
                for (sid, title) in matching_sessions {
                  {
                    let val = format!("session:{sid}");
                    let short_id: String = sid.chars().take(8).collect();
                    rsx! {
                      CommandItem {
                        key: "{val}",
                        id: val.clone(),
                        value: Some(val),
                        span { class: "truncate", "{title}" }
                        CommandShortcut { class: "dsh-mono", "{short_id}" }
                      }
                    }
                  }
                }
              }
            }

            if remote_searching() || !remote_content_hits.is_empty() {
              CommandSeparator {}
              CommandGroup {
                CommandLabel {
                  div { class: "flex items-center gap-1.5",
                    span {
                      if remote_has_more() {
                        if locale == Locale::EnUs {
                          "Cross-session matches (showing top {remote_content_hits.len()})"
                        } else {
                          "跨会话全文命中（已截断，显示前 {remote_content_hits.len()} 条）"
                        }
                      } else if locale == Locale::EnUs {
                        "Cross-session matches ({remote_content_hits.len()})"
                      } else {
                        "跨会话全文命中 ({remote_content_hits.len()})"
                      }
                    }
                    if remote_searching() {
                      Spinner { size: SpinnerSize::Sm }
                    }
                  }
                }
                for hit in remote_content_hits.into_iter().take(10) {
                  {
                    let val = format!("session:{}", hit.session_id);
                    let title = snap
                      .sessions
                      .iter()
                      .find(|s| s.session_id == hit.session_id)
                      .map(session_display_title)
                      .unwrap_or_else(|| hit.session_id.chars().take(12).collect());
                    rsx! {
                      CommandItem {
                        key: "search:{hit.session_id}",
                        id: format!("search:{}", hit.session_id),
                        value: Some(val),
                        div { class: "min-w-0 flex-1 space-y-0.5",
                          div { class: "truncate text-xs font-medium text-foreground", "{title}" }
                          div { class: "truncate text-[11px] text-muted-foreground", "{hit.snippet}" }
                        }
                      }
                    }
                  }
                }
              }
            }

            if !nav_entries.is_empty() {
              CommandSeparator {}
              CommandGroup {
                CommandLabel { "{locale.t(CopyKey::PaletteNavPages)}" }
                for (id, label, shortcut, _) in nav_entries {
                  CommandItem {
                    key: "{id}",
                    id: id.to_string(),
                    value: Some(id.to_string()),
                    span { "{label}" }
                    CommandShortcut { "{shortcut}" }
                  }
                }
              }
            }

            if !matching_hosts.is_empty() {
              CommandSeparator {}
              CommandGroup {
                CommandLabel { "{locale.t(CopyKey::PaletteSwitchHost)}" }
                for (hid, name, url) in matching_hosts {
                  {
                    let val = format!("host:{hid}");
                    rsx! {
                      CommandItem {
                        key: "{val}",
                        id: val.clone(),
                        value: Some(val),
                        span { class: "truncate", "{name}" }
                        CommandShortcut { class: "dsh-mono max-w-48 truncate", "{url}" }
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
