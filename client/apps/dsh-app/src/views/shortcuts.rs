//! Keyboard shortcuts cheatsheet modal (`Cmd+/` / `Ctrl+/`, aligned with `ui-shortcuts`).

use dioxus::prelude::*;
use dioxus_shadcn::{
  Dialog, DialogClose, DialogContent, DialogDescription, DialogOverlay, DialogTitle, Kbd, KbdSize,
};

use crate::i18n::{CopyKey, Locale};
use crate::state::AppState;

/// One keyboard shortcut entry displayed in `ShortcutsDialog`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShortcutEntry {
  pub keys: &'static [&'static str],
  pub description: &'static str,
}

/// Logical grouping of keyboard shortcuts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShortcutGroup {
  pub title: &'static str,
  pub entries: &'static [ShortcutEntry],
}

/// Complete catalog of shortcuts supported across DSH Desktop and Web.
pub const SHORTCUT_GROUPS: &[ShortcutGroup] = &[
  ShortcutGroup {
    title: "全局与窗口",
    entries: &[
      ShortcutEntry {
        keys: &["⌘", "K"],
        description: "打开 / 关闭快速命令面板",
      },
      ShortcutEntry {
        keys: &["⌘", "/"],
        description: "打开 / 关闭快捷键速查表",
      },
      ShortcutEntry {
        keys: &["⌘", "N"],
        description: "在当前工作区新建会话",
      },
      ShortcutEntry {
        keys: &["⇧", "⌘", "T"],
        description: "循环切换主题（跟随系统 / 浅色 / 深色）",
      },
      ShortcutEntry {
        keys: &["⌘", "R"],
        description: "刷新远端服务器快照",
      },
      ShortcutEntry {
        keys: &["⌘", "B"],
        description: "折叠 / 展开左侧边栏",
      },
      ShortcutEntry {
        keys: &["⌃", "`"],
        description: "打开 / 隐藏底部快捷本机终端抽屉",
      },
      ShortcutEntry {
        keys: &["⌘", ","],
        description: "打开服务端与模型设置",
      },
    ],
  },
  ShortcutGroup {
    title: "工作台导航",
    entries: &[
      ShortcutEntry {
        keys: &["⌘", "1"],
        description: "切换到「会话」",
      },
      ShortcutEntry {
        keys: &["⌘", "2"],
        description: "切换到「文件」",
      },
      ShortcutEntry {
        keys: &["⌘", "3"],
        description: "切换到「终端与任务」",
      },
      ShortcutEntry {
        keys: &["⌘", "4"],
        description: "切换到「自动化任务」",
      },
      ShortcutEntry {
        keys: &["⌘", "5"],
        description: "切换到「扩展中心」",
      },
      ShortcutEntry {
        keys: &["⌘", "6"],
        description: "切换到「设置」",
      },
      ShortcutEntry {
        keys: &["⌘", "7"],
        description: "切换到「服务器」",
      },
    ],
  },
  ShortcutGroup {
    title: "会话输入与补全",
    entries: &[
      ShortcutEntry {
        keys: &["⌘", "↵"],
        description: "发送消息（可在输入框底部切换为 Enter 发送）",
      },
      ShortcutEntry {
        keys: &["Esc"],
        description: "运行中快速中止当前回合（补全浮层关闭时生效）",
      },
      ShortcutEntry {
        keys: &["/"],
        description: "唤起斜杠命令与 Skill 补全浮层",
      },
      ShortcutEntry {
        keys: &["@"],
        description: "引用工作区文件或关联历史会话",
      },
      ShortcutEntry {
        keys: &["↑", "↓"],
        description: "在补全候选项之间切换（Tab / Enter 确认，Esc 关闭）",
      },
    ],
  },
  ShortcutGroup {
    title: "交互式 ANSI 终端",
    entries: &[
      ShortcutEntry {
        keys: &["Ctrl", "C"],
        description: "向远端 PTY 发送 SIGINT 中断信号",
      },
      ShortcutEntry {
        keys: &["Ctrl", "D"],
        description: "向远端 PTY 发送 EOF",
      },
      ShortcutEntry {
        keys: &["Tab"],
        description: "转发 Shell 补全按键（点击终端画布直接键入）",
      },
      ShortcutEntry {
        keys: &["⌘", "V"],
        description: "在终端画布中直接粘贴剪贴板文本至远端 PTY",
      },
      ShortcutEntry {
        keys: &["↑", "↓"],
        description: "浏览远端 Shell 历史命令",
      },
    ],
  },
];

/// English catalog of shortcuts supported across DSH Desktop and Web.
pub const SHORTCUT_GROUPS_EN: &[ShortcutGroup] = &[
  ShortcutGroup {
    title: "Global & Window",
    entries: &[
      ShortcutEntry {
        keys: &["⌘", "K"],
        description: "Toggle Quick Command Palette",
      },
      ShortcutEntry {
        keys: &["⌘", "/"],
        description: "Toggle Keyboard Shortcuts Cheatsheet",
      },
      ShortcutEntry {
        keys: &["⌘", "N"],
        description: "Create a new session in current workspace",
      },
      ShortcutEntry {
        keys: &["⇧", "⌘", "T"],
        description: "Cycle theme (System / Light / Dark)",
      },
      ShortcutEntry {
        keys: &["⌘", "R"],
        description: "Refresh remote server snapshot",
      },
      ShortcutEntry {
        keys: &["⌘", "B"],
        description: "Toggle left navigation sidebar",
      },
      ShortcutEntry {
        keys: &["⌃", "`"],
        description: "Toggle collapsible bottom Quick Local Terminal drawer",
      },
      ShortcutEntry {
        keys: &["⌘", ","],
        description: "Open server and model settings",
      },
    ],
  },
  ShortcutGroup {
    title: "Navigation",
    entries: &[
      ShortcutEntry {
        keys: &["⌘", "1"],
        description: "Switch to Sessions",
      },
      ShortcutEntry {
        keys: &["⌘", "2"],
        description: "Switch to Files",
      },
      ShortcutEntry {
        keys: &["⌘", "3"],
        description: "Switch to Terminal & Jobs",
      },
      ShortcutEntry {
        keys: &["⌘", "4"],
        description: "Switch to Schedules",
      },
      ShortcutEntry {
        keys: &["⌘", "5"],
        description: "Switch to Extensions",
      },
      ShortcutEntry {
        keys: &["⌘", "6"],
        description: "Switch to Settings",
      },
      ShortcutEntry {
        keys: &["⌘", "7"],
        description: "Switch to Servers",
      },
    ],
  },
  ShortcutGroup {
    title: "Composer & Completion",
    entries: &[
      ShortcutEntry {
        keys: &["⌘", "↵"],
        description: "Send message (configurable to Enter in composer footer)",
      },
      ShortcutEntry {
        keys: &["Esc"],
        description: "Abort running turn (when autocomplete is closed)",
      },
      ShortcutEntry {
        keys: &["/"],
        description: "Open slash command and Skill completion",
      },
      ShortcutEntry {
        keys: &["@"],
        description: "Mention workspace files or sessions",
      },
      ShortcutEntry {
        keys: &["↑", "↓"],
        description: "Navigate suggestions (Tab / Enter to confirm, Esc to close)",
      },
    ],
  },
  ShortcutGroup {
    title: "Interactive ANSI Terminal",
    entries: &[
      ShortcutEntry {
        keys: &["Ctrl", "C"],
        description: "Send SIGINT to remote PTY",
      },
      ShortcutEntry {
        keys: &["Ctrl", "D"],
        description: "Send EOF to remote PTY",
      },
      ShortcutEntry {
        keys: &["Tab"],
        description: "Forward shell completion key",
      },
      ShortcutEntry {
        keys: &["⌘", "V"],
        description: "Paste clipboard text directly into remote PTY",
      },
      ShortcutEntry {
        keys: &["↑", "↓"],
        description: "Browse remote shell command history",
      },
    ],
  },
];

/// Return localized shortcut groups for the requested locale.
pub const fn shortcut_groups_for(locale: Locale) -> &'static [ShortcutGroup] {
  match locale {
    Locale::ZhCn => SHORTCUT_GROUPS,
    Locale::EnUs => SHORTCUT_GROUPS_EN,
  }
}

/// Modal keyboard shortcuts reference dialog (`Cmd+/` / `Ctrl+/`).
#[component]
pub fn ShortcutsDialog(open: Signal<bool>) -> Element {
  let locale = try_use_context::<AppState>()
    .map(|s| (s.locale)())
    .unwrap_or(Locale::ZhCn);
  let groups = shortcut_groups_for(locale);

  rsx! {
    Dialog {
      open: Some(open()),
      on_open_change: move |next: bool| open.set(next),
      DialogOverlay {}
      DialogContent { class: "max-h-[84vh] w-[min(92vw,720px)] max-w-2xl overflow-y-auto p-5",
        DialogClose { "✕" }
        DialogTitle { "{locale.t(CopyKey::ShortcutsTitle)}" }
        DialogDescription { "{locale.t(CopyKey::ShortcutsDescription)}" }

        div { class: "mt-3 grid gap-4 sm:grid-cols-2",
          for group in groups.iter() {
            div {
              key: "{group.title}",
              class: "flex flex-col gap-2 rounded-lg border border-border bg-card/60 p-3",
              div { class: "text-xs font-semibold text-foreground", "{group.title}" }
              div { class: "flex flex-col gap-1.5",
                for entry in group.entries.iter() {
                  div {
                    key: "{entry.description}",
                    class: "flex items-center justify-between gap-2 text-xs",
                    span { class: "text-muted-foreground", "{entry.description}" }
                    div { class: "flex shrink-0 items-center gap-1",
                      for (idx, key_label) in entry.keys.iter().enumerate() {
                        Kbd { key: "{idx}", size: KbdSize::Sm, "{key_label}" }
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
  fn shortcut_groups_cover_navigation_palette_and_cheatsheet() {
    assert!(SHORTCUT_GROUPS.len() >= 4);
    let all_descriptions: Vec<&str> = SHORTCUT_GROUPS
      .iter()
      .flat_map(|g| g.entries.iter().map(|e| e.description))
      .collect();
    assert!(all_descriptions.iter().any(|d| d.contains("命令面板")));
    assert!(all_descriptions.iter().any(|d| d.contains("快捷键速查")));
    assert!(all_descriptions.iter().any(|d| d.contains("自动化任务")));
  }
}
