//! DSH Desktop cross-platform Dioxus 0.7 client application library.

pub mod app;
pub mod attachments;
pub mod clipboard;
pub mod composer;
pub mod desktop;
pub mod doc_preview;
pub mod download;
pub mod hosts;
pub mod i18n;
pub mod ime_input;
pub mod ios_scene;
pub mod local_agent;
pub mod local_forge;
pub mod local_fs;
pub mod local_pty;
pub mod markdown;
pub mod platform;
pub mod state;
pub mod syntax;
pub mod terminal_theme;
pub mod transcript;
pub mod views;
pub mod vt_screen;
pub mod web_push;

pub use app::App;

#[cfg(test)]
mod tests {
  use dioxus::prelude::*;
  use dsh_client_rs::{
    ApprovalRequestPayload, AskUserQuestionItem, AskUserQuestionOption,
    AskUserQuestionRequestPayload,
  };

  use crate::App;
  use crate::markdown::MarkdownView;
  use crate::state::{AppState, NavSection, PendingApproval, PendingQuestions};
  use crate::views::chat::ChatView;
  use crate::views::command_palette::CommandPalette;
  use crate::views::extensions::ExtensionsView;
  use crate::views::files::FilesView;
  use crate::views::modals::InteractionModals;
  use crate::views::runtime::RuntimeView;
  use crate::views::settings::SettingsView;

  #[test]
  fn ssr_renders_dsh_desktop_shell_and_hosts_view() {
    let mut dom = VirtualDom::new(App);
    dom.rebuild_in_place();
    let html = dioxus_ssr::render(&dom);

    assert!(html.contains("DSH Desktop"), "missing app title in shell");
    assert!(html.contains("服务器与连接"), "missing hosts view heading");
    assert!(html.contains("远端云主机"), "missing default remote host entry");
    assert!(html.contains("新建服务器"), "missing add host CTA");
  }

  #[test]
  fn ssr_renders_chat_files_and_interaction_modals() {
    fn chat_and_approval_app() -> Element {
      let mut state = AppState::init();
      state.nav.set(NavSection::Chat);
      state.snapshot.write().pending_approvals.push(PendingApproval {
        client_id: "c1".into(),
        event_id: "e1".into(),
        agent_id: "s1".into(),
        payload: ApprovalRequestPayload {
          tool_name: "shell_exec".into(),
          call_id: Some("call-1".into()),
          reason: Some("Run cargo test".into()),
          display_reason: None,
        },
      });
      use_context_provider(|| state);
      rsx! {
        ChatView {}
        FilesView {}
        InteractionModals {}
      }
    }

    let mut dom = VirtualDom::new(chat_and_approval_app);
    dom.rebuild_in_place();
    let html = dioxus_ssr::render(&dom);
    assert!(html.contains("工具执行审批"), "missing approval modal");
    assert!(html.contains("shell_exec"), "missing approval tool name");
    assert!(html.contains("允许本次"), "missing allow once CTA");

    fn questions_app() -> Element {
      let mut state = AppState::init();
      state.snapshot.write().pending_questions.push(PendingQuestions {
        client_id: "c1".into(),
        event_id: "e2".into(),
        agent_id: "s1".into(),
        payload: AskUserQuestionRequestPayload {
          questions: vec![AskUserQuestionItem {
            id: "q1".into(),
            question: "选择部署方式".into(),
            detail: None,
            header: Some("部署".into()),
            options: Some(vec![AskUserQuestionOption {
              label: "Docker".into(),
              description: Some("推荐".into()),
            }]),
            multi_select: Some(false),
            intent: None,
          }],
          wait: None,
        },
      });
      use_context_provider(|| state);
      rsx! { InteractionModals {} }
    }

    let mut dom2 = VirtualDom::new(questions_app);
    dom2.rebuild_in_place();
    let html2 = dioxus_ssr::render(&dom2);
    assert!(html2.contains("Agent 需要你的输入"), "missing questions modal");
    assert!(html2.contains("选择部署方式"), "missing question prompt");
    assert!(html2.contains("Docker"), "missing option label");
  }

  #[test]
  fn ssr_renders_extensions_hub() {
    fn ext_app() -> Element {
      let mut state = AppState::init();
      state.nav.set(NavSection::Extensions);
      use_context_provider(|| state);
      rsx! { ExtensionsView {} }
    }
    let mut dom = VirtualDom::new(ext_app);
    dom.rebuild_in_place();
    let html = dioxus_ssr::render(&dom);
    assert!(html.contains("未连接到服务器"), "expected disconnected empty state");
  }

  #[test]
  fn ssr_renders_markdown_runtime_and_settings_views() {
    fn md_and_workbench_app() -> Element {
      let state = AppState::init();
      use_context_provider(|| state);
      rsx! {
        MarkdownView {
          content: "## 方案\n\n- [x] **Markdown**\n\n| A | B |\n|---|---|\n| 1 | 2 |\n\n```rs\nlet x = 1;\n```".to_string(),
        }
        RuntimeView {}
        SettingsView {}
      }
    }
    let mut dom = VirtualDom::new(md_and_workbench_app);
    dom.rebuild_in_place();
    let html = dioxus_ssr::render(&dom);
    assert!(html.contains("<h2"), "expected rendered h2 heading");
    assert!(html.contains("<table"), "expected rendered GFM table");
    assert!(
      html.contains("text-purple-600") && html.contains(">let</span>") && html.contains(">1</span>"),
      "expected syntax-highlighted fenced Rust code block"
    );
    assert!(html.contains("复制"), "expected code block copy button");
    assert!(html.contains("尚未连接到 DSH Server"), "expected disconnected workbench state");
  }

  #[test]
  fn ssr_renders_command_palette_with_actions_and_hosts() {
    fn palette_app() -> Element {
      let state = AppState::init();
      use_context_provider(|| state);
      let open = use_signal(|| true);
      rsx! {
        CommandPalette {
          open,
          on_action: move |_| {},
        }
      }
    }
    let mut dom = VirtualDom::new(palette_app);
    dom.rebuild_in_place();
    let html = dioxus_ssr::render(&dom);
    assert!(html.contains("新建会话"), "missing new-session command");
    assert!(html.contains("切换主题"), "missing theme command");
    assert!(html.contains("远端云主机"), "missing host switcher entry");
  }

  #[test]
  fn ssr_renders_queue_dock_panel_with_controls() {
    use crate::transcript::QueuedMessageView;
    use crate::views::chat::QueueDockPanel;

    fn queue_app() -> Element {
      let state = AppState::init();
      use_context_provider(|| state);
      rsx! {
        QueueDockPanel {
          session_id: "sess-1".to_string(),
          running: true,
          next_turn: vec![QueuedMessageView {
            id: "q1".to_string(),
            text: "请先跑完单测再总结".to_string(),
            attachments: vec![],
            editable: true,
            user_visible: true,
          }],
          next_step: vec![QueuedMessageView {
            id: "q2".to_string(),
            text: "顺便检查 clippy".to_string(),
            attachments: vec![],
            editable: true,
            user_visible: true,
          }],
        }
      }
    }
    let mut dom = VirtualDom::new(queue_app);
    dom.rebuild_in_place();
    let html = dioxus_ssr::render(&dom);
    assert!(html.contains("待发送队列 (2)"), "missing queue count");
    assert!(html.contains("请先跑完单测再总结"), "missing next-turn item");
    assert!(html.contains("立即插队"), "missing steer action");
    assert!(html.contains("编辑"), "missing edit action");
    assert!(html.contains("取消"), "missing cancel action");
  }

  #[test]
  fn ssr_renders_masked_user_message_bubble() {
    use crate::views::chat::UserMessageBubble;

    fn secret_bubble_app() -> Element {
      rsx! {
        UserMessageBubble {
          text: "token sk-proj-1234567890abcdefABCDEF9999".to_string(),
          attachments: vec![],
          can_rewind: true,
          on_rewind: Some(EventHandler::new(|()| {})),
        }
      }
    }
    let mut dom = VirtualDom::new(secret_bubble_app);
    dom.rebuild_in_place();
    let html = dioxus_ssr::render(&dom);
    assert!(html.contains("已遮挡 1 处敏感凭证"), "missing secret mask notice");
    assert!(!html.contains("ABCDEF9999"), "secret suffix must be masked by default");
    assert!(html.contains("sk-proj-****"), "expected visible prefix with masks");
    assert!(html.contains("从此回退"), "expected rewind action button when can_rewind is true");
  }

  #[test]
  fn ssr_renders_deliverables_and_unified_diff_hunks() {
    use dsh_client_rs::{PresentedFile, WorkspaceDiffHunk, WorkspaceFileDiff};

    use crate::views::chat::{DeliverablesCard, DiffHunksView};

    fn diff_and_deliv_app() -> Element {
      rsx! {
        DeliverablesCard {
          turn: 2,
          files: vec![PresentedFile {
            path: "docs/report.md".to_string(),
            description: Some("Summary artifact".to_string()),
          }],
          on_open_file: move |_| {},
        }
        DiffHunksView {
          diff: WorkspaceFileDiff::Text {
            path: "src/app.rs".to_string(),
            display: "src/app.rs".to_string(),
            before: true,
            after: true,
            hunks: vec![WorkspaceDiffHunk {
              old_start: 10,
              old_lines: 2,
              new_start: 10,
              new_lines: 2,
              lines: vec![
                " let a = 1;".to_string(),
                "-let b = 2;".to_string(),
                "+let b = 3;".to_string(),
              ],
            }],
            coarse: false,
          },
        }
      }
    }

    let mut dom = VirtualDom::new(diff_and_deliv_app);
    dom.rebuild_in_place();
    let html = dioxus_ssr::render(&dom);
    assert!(html.contains("交付物 (1)"), "missing deliverables header");
    assert!(html.contains("docs/report.md"), "missing deliverable file");
    assert!(html.contains("@@ -10,2 +10,2 @@"), "missing hunk header");
    assert!(html.contains("+let b = 3;"), "missing added diff line");
    assert!(html.contains("-let b = 2;"), "missing deleted diff line");
  }

  #[test]
  fn ssr_renders_plan_mode_banner_and_goal_status_bar() {
    use dsh_client_rs::{GoalProjection, GoalSnapshot, PlanModeProjection};

    use crate::views::chat::{ArchivedSessionBanner, GoalStatusBar, PlanModeBanner};

    fn plan_and_goal_app() -> Element {
      let state = AppState::init();
      use_context_provider(|| state);
      rsx! {
        ArchivedSessionBanner {
          session_id: "sess-1".to_string(),
        }
        PlanModeBanner {
          session_id: "sess-1".to_string(),
          plan: PlanModeProjection {
            active: true,
            pending: false,
          },
        }
        GoalStatusBar {
          session_id: "sess-1".to_string(),
          goal: GoalProjection {
            goal: GoalSnapshot {
              id: "g-1".to_string(),
              revision: 2,
              objective: "完成全端功能迁移并通过回归".to_string(),
              phase: "paused".to_string(),
              blocked_reason: None,
              max_goal_rounds: 20,
            },
            rounds_started: 3,
            created_at: 100,
            updated_at: 200,
          },
          on_request_edit: move |_| {},
        }
      }
    }
    let mut dom = VirtualDom::new(plan_and_goal_app);
    dom.rebuild_in_place();
    let html = dioxus_ssr::render(&dom);
    assert!(html.contains("此会话已归档"), "missing archived session banner");
    assert!(html.contains("取消归档并恢复"), "missing unarchive button");
    assert!(html.contains("Plan Mode 已启用"), "missing plan mode banner");
    assert!(html.contains("/plan off"), "missing exit plan mode button");
    assert!(html.contains("目标已暂停"), "missing goal phase badge");
    assert!(html.contains("轮次 3/20"), "missing goal round progress");
    assert!(html.contains("完成全端功能迁移并通过回归"), "missing goal objective");
    assert!(html.contains("恢复"), "missing goal resume button");
  }

  #[test]
  fn ssr_renders_right_multi_tab_workbench() {
    use crate::views::workbench::{RightWorkbenchPanel, WorkbenchState};

    fn wb_app() -> Element {
      let state = AppState::init();
      use_context_provider(|| state);
      let workbench = use_signal(|| {
        let mut wb = WorkbenchState::default();
        wb.open_browser();
        wb.open_file("src/main.rs".to_string());
        wb.open_diff(9, 0, "Cargo.toml".to_string());
        wb
      });
      rsx! {
        RightWorkbenchPanel {
          session_id: "sess-1".to_string(),
          workbench,
          show_width_toggle: true,
        }
      }
    }
    let mut dom = VirtualDom::new(wb_app);
    dom.rebuild_in_place();
    let html = dioxus_ssr::render(&dom);
    assert!(html.contains("文件树"), "missing files browser tab");
    assert!(html.contains("main.rs"), "missing file preview tab");
    assert!(html.contains("Diff · Cargo.toml"), "missing diff tab");
    assert!(html.contains("宽:中"), "missing width toggle button");
  }

  #[test]
  fn ssr_renders_schedule_center_view() {
    use crate::views::schedule::ScheduleView;

    fn sched_app() -> Element {
      let mut state = AppState::init();
      state.nav.set(NavSection::Schedule);
      use_context_provider(|| state);
      rsx! { ScheduleView {} }
    }
    let mut dom = VirtualDom::new(sched_app);
    dom.rebuild_in_place();
    let html = dioxus_ssr::render(&dom);
    assert!(
      html.contains("尚未连接到 DSH Server"),
      "expected disconnected schedule center empty state"
    );
    assert!(
      html.contains("自动化任务"),
      "expected schedule center description"
    );
  }

  #[test]
  fn ssr_renders_subagent_tree_agent_team_and_workflow_run_card() {
    use dsh_client_rs::{SubagentCatalogEntry, TeamProjection, TeamTaskView};

    use crate::transcript::{WorkflowRunMemberView, WorkflowRunView};
    use crate::views::subagents::{AgentTeamPanel, SubagentTreeBar, WorkflowRunCard};

    fn multi_agent_app() -> Element {
      let state = AppState::init();
      use_context_provider(|| state);
      rsx! {
        SubagentTreeBar {
          parent_session_id: "root-1".to_string(),
          entries: vec![SubagentCatalogEntry {
            id: "child-1".to_string(),
            created_at: 100,
            mode: "continuable".to_string(),
            label: Some("Explorer".to_string()),
            name: Some("explorer".to_string()),
          }],
          on_open: move |_| {},
        }
        AgentTeamPanel {
          team: TeamProjection {
            enabled: true,
            tasks: vec![TeamTaskView {
              id: "task-1".to_string(),
              revision: 1,
              subject: "核对子代理线协议".to_string(),
              description: "确认 RPC 与投影字段".to_string(),
              status: "in_progress".to_string(),
              blocked_by: vec![],
              write_scopes: vec!["src/types.rs".to_string()],
              owner_id: Some("child-1".to_string()),
              owner_name: Some("explorer".to_string()),
              ready: false,
              write_scope_warnings: vec![],
            }],
            failure: None,
          },
        }
        WorkflowRunCard {
          run: WorkflowRunView {
            run_id: "wf-1".to_string(),
            name: "release-check".to_string(),
            status: "running".to_string(),
            members: vec![WorkflowRunMemberView {
              seq: 1,
              label: "Rust Clippy".to_string(),
              phase: Some("Lint".to_string()),
              child_id: "child-1".to_string(),
              status: "completed".to_string(),
            }],
          },
          on_open_child: move |_| {},
        }
      }
    }
    let mut dom = VirtualDom::new(multi_agent_app);
    dom.rebuild_in_place();
    let html = dioxus_ssr::render(&dom);
    assert!(html.contains("子代理 (1)"), "missing subagent tree header");
    assert!(html.contains("explorer"), "missing subagent entry");
    assert!(html.contains("智能体团队协作"), "missing agent team panel");
    assert!(html.contains("核对子代理线协议"), "missing team task");
    assert!(html.contains("工作流 · release-check"), "missing workflow run card");
    assert!(html.contains("Rust Clippy"), "missing workflow member");
  }

  #[test]
  fn ssr_renders_shortcuts_cheatsheet_dialog() {
    use crate::views::shortcuts::ShortcutsDialog;

    fn shortcuts_app() -> Element {
      let open = use_signal(|| true);
      rsx! { ShortcutsDialog { open } }
    }
    let mut dom = VirtualDom::new(shortcuts_app);
    dom.rebuild_in_place();
    let html = dioxus_ssr::render(&dom);
    assert!(html.contains("键盘快捷键速查"), "missing shortcuts title");
    assert!(html.contains("快速命令面板"), "missing palette shortcut");
    assert!(html.contains("交互式 ANSI 终端"), "missing terminal shortcuts section");
  }

  #[test]
  fn ssr_renders_attachment_dock_with_thumbnail_progress_and_retry() {
    use crate::attachments::{AttachmentItem, AttachmentKind, AttachmentStatus};
    use crate::views::chat::AttachmentDock;

    fn dock_app() -> Element {
      rsx! {
        AttachmentDock {
          items: vec![
            AttachmentItem {
              local_id: "att-1".to_string(),
              name: "shot.png".to_string(),
              size_bytes: 2048,
              kind: AttachmentKind::Image { mime: "image/png" },
              preview_data_uri: Some("data:image/png;base64,iVBORw==".to_string()),
              bytes: None,
              status: AttachmentStatus::Uploaded {
                receipt_id: "r-1".to_string(),
              },
            },
            AttachmentItem {
              local_id: "att-2".to_string(),
              name: "spec.md".to_string(),
              size_bytes: 512,
              kind: AttachmentKind::File,
              preview_data_uri: None,
              bytes: Some(b"hello".to_vec()),
              status: AttachmentStatus::Failed {
                error: "network reset".to_string(),
              },
            },
          ],
          on_remove: move |_| {},
          on_retry: move |_| {},
        }
      }
    }
    let mut dom = VirtualDom::new(dock_app);
    dom.rebuild_in_place();
    let html = dioxus_ssr::render(&dom);
    assert!(html.contains("shot.png"), "missing uploaded image name");
    assert!(html.contains("data:image/png;base64,"), "missing thumbnail preview");
    assert!(html.contains("已就绪"), "missing uploaded badge");
    assert!(html.contains("spec.md"), "missing failed file name");
    assert!(html.contains("network reset"), "missing error detail");
    assert!(html.contains("重试"), "missing retry button");
  }

  #[test]
  fn ssr_renders_syntax_highlighting_and_structured_document_previews() {
    use crate::markdown::HighlightedCodeView;
    use crate::syntax::SyntaxLang;
    use crate::views::workbench::{CsvTablePreview, JsonTreePreview};

    fn preview_app() -> Element {
      let json_val = serde_json::json!({
        "service": "dsh-server",
        "ready": true,
        "ports": [23080, 443]
      });
      rsx! {
        HighlightedCodeView {
          lang: SyntaxLang::Rust,
          code: "pub fn run() -> bool { true } // ok".to_string(),
          show_line_numbers: true,
        }
        CsvTablePreview {
          content: "host,port,status\ncu,23080,healthy\n".to_string(),
          delimiter: ',',
          kind_label: "CSV".to_string(),
        }
        JsonTreePreview { value: json_val }
      }
    }
    let mut dom = VirtualDom::new(preview_app);
    dom.rebuild_in_place();
    let html = dioxus_ssr::render(&dom);
    assert!(html.contains("text-purple-600"), "missing rust keyword highlight class");
    assert!(html.contains("dsh-server"), "missing json string value");
    assert!(html.contains("23080"), "missing json/csv port");
    assert!(html.contains("healthy"), "missing csv cell");
    assert!(html.contains("<table"), "missing csv table element");
  }

  #[test]
  fn ssr_renders_session_outline_and_stats_panel() {
    use dsh_client_rs::{SessionStatsProjection, TurnOutlineEntry};
    use crate::views::chat::SessionOutlineStatsPanel;

    fn outline_app() -> Element {
      rsx! {
        SessionOutlineStatsPanel {
          stats: Some(SessionStatsProjection {
            turns: 2,
            steps: 5,
            llm_ms: 3500,
            tool_ms: 800,
            ttft_ms: 900,
            ttft_steps: 2,
            decode_ms: 2000,
            decode_tokens: 100,
          }),
          outline: vec![TurnOutlineEntry {
            turn: 1,
            seq: 4,
            prompt: "分析服务端架构".to_string(),
            response: "已给出分层结构".to_string(),
          }],
          loaded_tokens: (1200, 450, 300),
          highlighted_seq: Some(4),
          jumping: false,
          on_close: move |_| {},
          on_jump_seq: move |_| {},
        }
      }
    }
    let mut dom = VirtualDom::new(outline_app);
    dom.rebuild_in_place();
    let html = dioxus_ssr::render(&dom);
    assert!(html.contains("回合大纲与会话统计"), "missing outline panel title");
    assert!(html.contains("2 轮 · 5 步"), "missing turns/steps count");
    assert!(html.contains("50.0 tok/s"), "missing decode tps");
    assert!(html.contains("分析服务端架构"), "missing outline prompt");
    assert!(html.contains("seq 4"), "missing turn seq badge");
  }

  #[test]
  fn ssr_renders_shell_and_dialogs_in_both_zh_cn_and_en_us() {
    use crate::i18n::Locale;
    use crate::views::hosts::HostsView;
    use crate::views::shortcuts::ShortcutsDialog;

    fn render_for(target_locale: Locale) -> String {
      let mut dom = VirtualDom::new_with_props(
        |loc: Locale| {
          let mut state = AppState::init();
          state.locale.set(loc);
          state.snapshot.write().pending_approvals.push(PendingApproval {
            client_id: "c1".into(),
            event_id: "e-loc".into(),
            agent_id: "s1".into(),
            payload: ApprovalRequestPayload {
              tool_name: "bash".into(),
              call_id: None,
              reason: None,
              display_reason: Some(std::collections::BTreeMap::from([
                ("zh-CN".to_string(), "中文审批原因".to_string()),
                ("en".to_string(), "English approval reason".to_string()),
              ])),
            },
          });
          use_context_provider(|| state);
          let palette_open = use_signal(|| true);
          let shortcuts_open = use_signal(|| true);
          rsx! {
            HostsView {}
            SettingsView {}
            CommandPalette {
              open: palette_open,
              on_action: move |_| {},
            }
            ShortcutsDialog { open: shortcuts_open }
            InteractionModals {}
          }
        },
        target_locale,
      );
      dom.rebuild_in_place();
      dioxus_ssr::render(&dom)
    }

    let en_html = render_for(Locale::EnUs);
    assert!(
      en_html.contains("Servers &#38; Connections")
        || en_html.contains("Servers &amp; Connections")
        || en_html.contains("Servers & Connections"),
      "missing en-US hosts heading"
    );
    assert!(en_html.contains("+ Add Server"), "missing en-US add server CTA");
    assert!(en_html.contains("Quick Command Palette"), "missing en-US palette title");
    assert!(en_html.contains("Switch Language (English / 简体中文)"), "missing en-US toggle locale action");
    assert!(en_html.contains("Keyboard Shortcuts"), "missing en-US shortcuts title");
    assert!(en_html.contains("Tool Execution Approval"), "missing en-US approval title");
    assert!(en_html.contains("English approval reason"), "expected en-US approval reason preference");
    assert!(en_html.contains("Display Language"), "missing language switcher card in SettingsView");

    let zh_html = render_for(Locale::ZhCn);
    assert!(zh_html.contains("服务器与连接"), "missing zh-CN hosts heading");
    assert!(zh_html.contains("快速命令面板"), "missing zh-CN palette title");
    assert!(zh_html.contains("键盘快捷键速查"), "missing zh-CN shortcuts title");
    assert!(zh_html.contains("工具执行审批"), "missing zh-CN approval title");
    assert!(zh_html.contains("中文审批原因"), "expected zh-CN approval reason preference");
  }

  #[test]
  fn ssr_renders_secondary_views_and_workbench_in_en_us() {
    use crate::i18n::Locale;
    use crate::views::chat::UserMessageBubble;
    use crate::views::extensions::ExtensionsView;
    use crate::views::runtime::RuntimeView;
    use crate::views::schedule::ScheduleView;
    use crate::views::subagents::AgentTeamPanel;
    use crate::views::workbench::{RightWorkbenchPanel, WorkbenchState};
    use dsh_client_rs::TeamProjection;

    let mut dom = VirtualDom::new(|| {
      let mut state = AppState::init();
      state.locale.set(Locale::EnUs);
      use_context_provider(|| state);
      let wb = use_signal(WorkbenchState::default);
      rsx! {
        ExtensionsView {}
        RuntimeView {}
        ScheduleView {}
        AgentTeamPanel {
          team: TeamProjection {
            enabled: true,
            tasks: vec![],
            failure: None,
          },
        }
        RightWorkbenchPanel {
          session_id: "sess-i18n".to_string(),
          workbench: wb,
          show_width_toggle: false,
        }
        UserMessageBubble {
          text: "hello".to_string(),
          attachments: vec![],
          can_rewind: true,
          on_rewind: Some(EventHandler::new(|()| {})),
        }
      }
    });
    dom.rebuild_in_place();
    let html = dioxus_ssr::render(&dom);
    assert!(html.contains("Not connected to server"), "missing en-US not connected copy");
    assert!(html.contains("Open Servers"), "missing en-US open servers CTA");
    assert!(html.contains("Agent Team Tasks"), "missing en-US team board title");
    assert!(html.contains("+ Sidechat"), "missing en-US workbench sidechat button");
    assert!(html.contains("Collapse"), "missing en-US workbench collapse button");
    assert!(html.contains("Rewind Here"), "missing en-US rewind button");
  }

  #[test]
  fn ssr_renders_latex_math_mermaid_and_segmented_window_bounds() {
    use crate::markdown::MarkdownView;
    use crate::views::chat::compute_visible_window_start;

    assert_eq!(compute_visible_window_start(20, 80), 0);
    assert_eq!(compute_visible_window_start(200, 80), 120);
    assert_eq!(compute_visible_window_start(5, 0), 4);

    let sample = "\
公式：$E = mc^2$

$$\\frac{\\alpha + \\beta}{\\sqrt{2}}$$

```mermaid
flowchart LR
  A[\"Client\"] -->|HTTPS| B[\"Server\"]
```
";
    let mut dom = VirtualDom::new_with_props(
      |md: String| rsx! { MarkdownView { content: md } },
      sample.to_string(),
    );
    dom.rebuild_in_place();
    let html = dioxus_ssr::render(&dom);
    assert!(html.contains("role=\"math\""), "missing safe math role element");
    assert!(html.contains("α"), "missing greek alpha symbol");
    assert!(html.contains("√"), "missing sqrt symbol");
    assert!(html.contains("flowchart"), "missing mermaid diagram kind badge");
    assert!(html.contains("Client"), "missing mermaid parsed node label");
    assert!(html.contains("HTTPS"), "missing mermaid edge label");
    assert!(html.contains("查看源码"), "missing mermaid source toggle button");
  }

  #[test]
  fn ssr_renders_readonly_ops_status_card_body() {
    use crate::i18n::Locale;
    use crate::views::hosts::OpsStatusCardBody;
    use dsh_client_rs::{
      OpsAuditItem, OpsAuditStatus, OpsBackupStatus, OpsBackupSummary, OpsDiskStats,
      OpsServerRuntime, OpsStatusResponse, OpsTokenItem, OpsTokensStatus,
    };

    let sample = OpsStatusResponse {
      generated_at: "2026-12-14T06:00:00Z".into(),
      read_only: true,
      server: OpsServerRuntime {
        uptime_seconds: 7320,
        node_version: "v24.14.0".into(),
        platform: "linux".into(),
        arch: "x64".into(),
        memory_rss_bytes: 256 * 1024 * 1024,
      },
      data_disk: Some(OpsDiskStats {
        path: "/var/lib/dsh".into(),
        total_bytes: 100 * 1024 * 1024 * 1024,
        free_bytes: 60 * 1024 * 1024 * 1024,
        available_bytes: 58 * 1024 * 1024 * 1024,
        used_bytes: 40 * 1024 * 1024 * 1024,
      }),
      workspaces_disk: Some(OpsDiskStats {
        path: "/workspaces".into(),
        total_bytes: 100 * 1024 * 1024 * 1024,
        free_bytes: 60 * 1024 * 1024 * 1024,
        available_bytes: 58 * 1024 * 1024 * 1024,
        used_bytes: 40 * 1024 * 1024 * 1024,
      }),
      backups: OpsBackupStatus {
        count: 3,
        latest: Some(OpsBackupSummary {
          filename: "dsh-backup-20261214-041601.tar.gz".into(),
          size_bytes: 1_200_000,
          mtime_ms: 1_765_685_761_000,
          has_sha256: true,
        }),
      },
      tokens: OpsTokensStatus {
        total: 2,
        active: 1,
        revoked: 1,
        items: vec![
          OpsTokenItem {
            id: "primary".into(),
            label: "DSH_API_TOKEN (env)".into(),
            status: "active".into(),
            built_in: true,
            created_at: None,
            revoked_at: None,
          },
          OpsTokenItem {
            id: "iphone-old".into(),
            label: "Old iPhone".into(),
            status: "revoked".into(),
            built_in: false,
            created_at: Some("2026-12-01T00:00:00Z".into()),
            revoked_at: Some("2026-12-10T00:00:00Z".into()),
          },
        ],
      },
      audit: OpsAuditStatus {
        recent_count: 1,
        recent: vec![OpsAuditItem {
          ts: "2026-12-14T05:59:59Z".into(),
          event: "auth.bearer".into(),
          outcome: "allow".into(),
          token_id: Some("primary".into()),
          method: Some("GET".into()),
          path: Some("/api/ops/status".into()),
        }],
      },
      capabilities: Some(dsh_client_rs::OpsCapabilitiesStatus {
        lsp: dsh_client_rs::OpsLspCapabilities {
          enabled: true,
          rust_analyzer: true,
          typescript: true,
          pyright: true,
        },
        browser_use: dsh_client_rs::OpsBrowserCapabilities {
          enabled: false,
          chromium_available: true,
        },
        im_connector: dsh_client_rs::OpsImCapabilities {
          overlay_enabled: false,
          telegram_configured: false,
          qq_enabled: false,
        },
        toolchains: dsh_client_rs::OpsToolchainCapabilities {
          rustc: true,
          cargo: true,
          python3: true,
          ruff: true,
          typescript: true,
        },
      }),
    };

    let mut dom = VirtualDom::new_with_props(
      |payload: OpsStatusResponse| {
        rsx! { OpsStatusCardBody { status: payload, locale: Locale::ZhCn } }
      },
      sample,
    );
    dom.rebuild_in_place();
    let html = dioxus_ssr::render(&dom);
    assert!(html.contains("dsh-backup-20261214-041601.tar.gz"), "missing latest backup name");
    assert!(html.contains("SHA-256 ✓"), "missing backup sha256 badge");
    assert!(html.contains("primary"), "missing primary token id");
    assert!(html.contains("manage-tokens.sh"), "missing SSH-only write notice");
    assert!(html.contains("auth.bearer"), "missing recent audit event");
  }

  #[test]
  fn ssr_renders_worktree_isolation_badge_states() {
    use crate::transcript::WorktreeBadgeInfo;
    use crate::views::chat::WorktreeStatusBadge;

    let mut dom = VirtualDom::new(|| {
      rsx! {
        WorktreeStatusBadge {
          badge: WorktreeBadgeInfo {
            branch: "dsh-fix-login".into(),
            path: "/workspaces/repo/.agents/worktrees/dsh-fix-login".into(),
            repository_root: "/workspaces/repo".into(),
            active_inside: true,
            owned: true,
          },
        }
        WorktreeStatusBadge {
          badge: WorktreeBadgeInfo {
            branch: "dsh-old-branch".into(),
            path: "/workspaces/repo/.agents/worktrees/dsh-old-branch".into(),
            repository_root: "/workspaces/repo".into(),
            active_inside: false,
            owned: false,
          },
        }
      }
    });
    dom.rebuild_in_place();
    let html = dioxus_ssr::render(&dom);
    assert!(
      html.contains("dsh-fix-login") && html.contains("Worktree 隔离中"),
      "missing active worktree isolation badge"
    );
    assert!(
      html.contains("dsh-old-branch") && html.contains("已返回主仓"),
      "missing exited worktree badge"
    );
  }

  #[test]
  fn ssr_sidebar_uses_collapsible_width_and_nav_icons() {
    let mut dom = VirtualDom::new(App);
    dom.rebuild_in_place();
    let html = dioxus_ssr::render(&dom);
    assert!(!html.contains("w-68"), "fixed w-68 must not override Sidebar collapsed width");
    assert!(html.contains("w-64"), "expected expanded sidebar width w-64");
    assert!(html.contains("<svg"), "expected inline SVG nav icons in sidebar");
    assert!(html.contains("dsh-app-root"), "expected root layout guard class");
    assert!(
      !html.contains("w-screen"),
      "root shell must use w-full instead of w-screen to prevent right-edge clipping"
    );
    assert!(
      html.contains("grid-cols-2"),
      "expected symmetric 2-column sidebar footer utility grid"
    );
  }

  #[test]
  fn ssr_en_us_full_surface_contains_zero_leaked_cjk() {
    use crate::attachments::{AttachmentItem, AttachmentKind, AttachmentStatus};
    use crate::hosts::{HostProfile, HostsStore};
    use crate::i18n::Locale;
    use crate::markdown::MarkdownView;
    use crate::transcript::{
      QueuedMessageView, TranscriptEntry, WorkflowRunMemberView, WorkflowRunView, WorktreeBadgeInfo,
    };
    use crate::views::chat::{
      ArchivedSessionBanner, AttachmentDock, DeliverablesCard, DiffHunksView, GoalStatusBar,
      PlanModeBanner, QueueDockPanel, SessionOutlineStatsPanel, TranscriptEntryRow,
      UserMessageBubble, WorktreeStatusBadge,
    };
    use crate::views::extensions::ExtensionsView;
    use crate::views::hosts::{HostsView, OpsStatusCardBody};
    use crate::views::runtime::{
      LocalTerminalPanel, QuickLocalTerminalDrawer, RuntimeView, TerminalAppearancePanel,
    };
    use crate::views::schedule::ScheduleView;
    use crate::views::shortcuts::ShortcutsDialog;
    use crate::views::subagents::{AgentTeamPanel, WorkflowRunCard};
    use crate::views::workbench::{RightWorkbenchPanel, WorkbenchState};
    use dsh_client_rs::{
      AskUserQuestionItem, AskUserQuestionOption, AskUserQuestionRequestPayload, GoalProjection,
      GoalSnapshot, OpsAuditStatus, OpsBackupStatus, OpsServerRuntime, OpsStatusResponse,
      OpsTokensStatus, PlanModeProjection, PresentedFile, SessionStatsProjection, TeamProjection,
      TurnOutlineEntry, WorkspaceDiffHunk, WorkspaceFileDiff,
    };

    let mut dom = VirtualDom::new(|| {
      let mut state = AppState::init();
      state.locale.set(Locale::EnUs);
      let test_host = HostProfile {
        id: "test-en".into(),
        name: "Test Server".into(),
        base_url: "https://dsh.example.dev".into(),
        bearer_token: String::new(),
        bypass_proxy: false,
        auto_connect: false,
        notes: "Primary test node".into(),
        ssh_target: String::new(),
        docker_container: String::new(),
      };
      state.hosts.set(HostsStore {
        version: 1,
        active_host_id: Some(test_host.id.clone()),
        hosts: vec![test_host],
        theme: "system".into(),
        locale: "en-US".into(),
        use_macos_keychain: false,
        desktop_notifications: true,
        minimize_to_tray: false,
        sidebar_collapsed: false,
        session_rail_pct: Some(22),
        workbench_pct: Some(32),
        workbench_inner_split_pct: Some(50),
        composer_send_mode: "cmd-enter".into(),
        window_geometry: None,
        terminal_appearance: crate::terminal_theme::TerminalAppearance::default(),
        local_projects: Vec::new(),
        active_local_project: None,
      });
      state.snapshot.write().pending_approvals.push(PendingApproval {
        client_id: "c1".into(),
        event_id: "ev-ap".into(),
        agent_id: "sess-1".into(),
        payload: ApprovalRequestPayload {
          tool_name: "bash".into(),
          call_id: Some("call-1".into()),
          reason: Some("Run unit tests".into()),
          display_reason: None,
        },
      });
      state.snapshot.write().pending_questions.push(PendingQuestions {
        client_id: "c1".into(),
        event_id: "ev-q".into(),
        agent_id: "sess-1".into(),
        payload: AskUserQuestionRequestPayload {
          wait: None,
          questions: vec![AskUserQuestionItem {
            id: "q1".into(),
            header: Some("Mode".into()),
            question: "Which target?".into(),
            detail: None,
            intent: None,
            multi_select: Some(true),
            options: Some(vec![AskUserQuestionOption {
              label: "Desktop".into(),
              description: Some("macOS app".into()),
            }]),
          }],
        },
      });
      use_context_provider(|| state);
      let palette_open = use_signal(|| true);
      let shortcuts_open = use_signal(|| true);
      let wb = use_signal(WorkbenchState::default);
      let ops = OpsStatusResponse {
        generated_at: "2026-12-14T06:00:00Z".into(),
        read_only: true,
        server: OpsServerRuntime {
          uptime_seconds: 3660,
          node_version: "v24.14.0".into(),
          platform: "linux".into(),
          arch: "x64".into(),
          memory_rss_bytes: 128 * 1024 * 1024,
        },
        data_disk: None,
        workspaces_disk: None,
        backups: OpsBackupStatus {
          count: 2,
          latest: None,
        },
        tokens: OpsTokensStatus {
          total: 1,
          active: 1,
          revoked: 0,
          items: vec![],
        },
        audit: OpsAuditStatus {
          recent_count: 0,
          recent: vec![],
        },
        capabilities: Some(dsh_client_rs::OpsCapabilitiesStatus {
          lsp: dsh_client_rs::OpsLspCapabilities {
            enabled: true,
            rust_analyzer: true,
            typescript: true,
            pyright: true,
          },
          browser_use: dsh_client_rs::OpsBrowserCapabilities {
            enabled: false,
            chromium_available: true,
          },
          im_connector: dsh_client_rs::OpsImCapabilities {
            overlay_enabled: false,
            telegram_configured: false,
            qq_enabled: false,
          },
          toolchains: dsh_client_rs::OpsToolchainCapabilities {
            rustc: true,
            cargo: true,
            python3: true,
            ruff: true,
            typescript: true,
          },
        }),
      };
      rsx! {
        HostsView {}
        ChatView {}
        FilesView {}
        RuntimeView {}
        TerminalAppearancePanel {}
        LocalTerminalPanel {}
        QuickLocalTerminalDrawer {}
        ScheduleView {}
        ExtensionsView {}
        SettingsView {}
        CommandPalette { open: palette_open, on_action: move |_| {} }
        ShortcutsDialog { open: shortcuts_open }
        InteractionModals {}
        OpsStatusCardBody { status: ops, locale: Locale::EnUs }
        RightWorkbenchPanel { session_id: "sess-1".to_string(), workbench: wb, show_width_toggle: true }
        ArchivedSessionBanner { session_id: "sess-1".to_string() }
        TranscriptEntryRow {
          session_id: "sess-1".to_string(),
          entry: TranscriptEntry::ContextInjection {
            seq: 9,
            source_kind: "latest-reminder".to_string(),
            label: Some("dsh-doc".to_string()),
            text: "Current working directory: /workspaces".to_string(),
          },
          on_open_file: move |_| {},
          on_open_diff: move |_| {},
          on_open_subagent: move |_| {},
          on_rate_message: move |_| {},
          on_edit_feedback_note: move |_| {},
        }
        TranscriptEntryRow {
          session_id: "sess-1".to_string(),
          entry: TranscriptEntry::SystemNote {
            seq: 10,
            label: "turn/blocked".to_string(),
            detail: String::new(),
          },
          on_open_file: move |_| {},
          on_open_diff: move |_| {},
          on_open_subagent: move |_| {},
          on_rate_message: move |_| {},
          on_edit_feedback_note: move |_| {},
        }
        QueueDockPanel {
          session_id: "sess-1".to_string(),
          running: true,
          next_turn: vec![QueuedMessageView {
            id: "q1".into(),
            text: "follow up".into(),
            attachments: vec!["notes.md".into()],
            editable: true,
            user_visible: true,
          }],
          next_step: vec![],
        }
        AttachmentDock {
          items: vec![AttachmentItem {
            local_id: "a1".into(),
            name: "shot.png".into(),
            size_bytes: 2048,
            kind: AttachmentKind::Image { mime: "image/png" },
            preview_data_uri: None,
            bytes: None,
            status: AttachmentStatus::Uploaded { receipt_id: "r1".into() },
          }],
          on_remove: move |_| {},
          on_retry: move |_| {},
        }
        SessionOutlineStatsPanel {
          stats: Some(SessionStatsProjection {
            turns: 2,
            steps: 5,
            llm_ms: 3500,
            tool_ms: 800,
            ttft_ms: 900,
            ttft_steps: 2,
            decode_ms: 2000,
            decode_tokens: 100,
          }),
          outline: vec![TurnOutlineEntry {
            turn: 1,
            seq: 4,
            prompt: "Inspect layout".into(),
            response: "Layout verified".into(),
          }],
          loaded_tokens: (1200, 450, 300),
          highlighted_seq: Some(4),
          jumping: false,
          on_close: move |_| {},
          on_jump_seq: move |_| {},
        }
        DeliverablesCard {
          turn: 1,
          files: vec![PresentedFile {
            path: "README.md".into(),
            description: Some("Updated".into()),
          }],
          on_open_file: move |_| {},
        }
        DiffHunksView {
          diff: WorkspaceFileDiff::Text {
            path: "src/main.rs".into(),
            display: "src/main.rs".into(),
            before: true,
            after: true,
            hunks: vec![WorkspaceDiffHunk {
              old_start: 1,
              old_lines: 1,
              new_start: 1,
              new_lines: 2,
              lines: vec!["-old".into(), "+new".into()],
            }],
            coarse: false,
          },
        }
        PlanModeBanner {
          session_id: "sess-1".to_string(),
          plan: PlanModeProjection { active: true, pending: false },
        }
        GoalStatusBar {
          session_id: "sess-1".to_string(),
          goal: GoalProjection {
            goal: GoalSnapshot {
              id: "g1".into(),
              revision: 1,
              objective: "Ship bilingual UI".into(),
              phase: "active".into(),
              blocked_reason: None,
              max_goal_rounds: 8,
            },
            rounds_started: 1,
            created_at: 100,
            updated_at: 200,
          },
          on_request_edit: move |_| {},
        }
        UserMessageBubble {
          text: "hello".to_string(),
          attachments: vec![],
          can_rewind: true,
          on_rewind: Some(EventHandler::new(|()| {})),
        }
        WorktreeStatusBadge {
          badge: WorktreeBadgeInfo {
            branch: "feat/ui".into(),
            path: "/workspaces/app/.agents/worktrees/feat-ui".into(),
            repository_root: "/workspaces/app".into(),
            active_inside: true,
            owned: true,
          },
        }
        AgentTeamPanel {
          team: TeamProjection { enabled: true, tasks: vec![], failure: None },
        }
        WorkflowRunCard {
          run: WorkflowRunView {
            run_id: "wf-1".into(),
            name: "audit".into(),
            status: "running".into(),
            members: vec![WorkflowRunMemberView {
              seq: 1,
              label: "worker".into(),
              phase: Some("Lint".into()),
              child_id: "child-1".into(),
              status: "running".into(),
            }],
          },
          on_open_child: move |_| {},
        }
        MarkdownView {
          content: "# Intro\n\n## Details\n\n![Badge](https://example.com/badge.png) [Guide](./docs/guide.md)\n\n```rust\nfn main() {}\n```\n\n$$x^2$$\n\n```mermaid\nflowchart LR\n  A --> B\n```".to_string(),
          session_id: Some("sess-1".to_string()),
          base_path: Some("README".to_string()),
          on_navigate_relative: Some(EventHandler::new(|_: String| {})),
        }
        crate::views::file_preview::FilePreviewPane {
          session_id: "sess-1".to_string(),
          path: "README".to_string(),
          show_mention_and_download: true,
          on_navigate_file: Some(EventHandler::new(|_: String| {})),
          initial_payload: Some(crate::views::file_preview::FilePreviewPayload::Text(
            dsh_client_rs::WorkspaceFileText {
              absolute_path: "/workspaces/demo/README".to_string(),
              version: "v1".to_string(),
              offset: 1,
              lines: 6,
              eof: true,
              bytes: Some(128),
              text: "# Demo\n\n## Install\n\nSee [Guide](docs/guide.md) and ![Logo](https://example.com/logo.png).\n".to_string(),
            },
          )),
        }
        crate::views::git::GitExplorerPanel {
          session_id: "sess-1".to_string(),
          repo_path: "/workspaces/demo".to_string(),
          initial_seed: Some(sample_git_seed()),
        }
        crate::views::pr::PrReviewPanel {
          session_id: "sess-1".to_string(),
          initial_seed: Some(sample_pr_seed(crate::views::pr::PrDetailTab::Overview, true)),
        }
        crate::views::pr::PrReviewPanel {
          session_id: "sess-1".to_string(),
          initial_seed: Some(sample_pr_seed(crate::views::pr::PrDetailTab::Changes, false)),
        }
        crate::views::pr::PrReviewPanel {
          session_id: "sess-1".to_string(),
          initial_seed: Some(sample_pr_seed(crate::views::pr::PrDetailTab::Checks, false)),
        }
        crate::views::pr::PrReviewPanel {
          session_id: "sess-1".to_string(),
          initial_seed: Some(sample_pr_seed(crate::views::pr::PrDetailTab::Commits, false)),
        }
        crate::views::notifications::NotificationsTab {
          initial_data: Some(dsh_client_rs::NotificationsStateResponse {
            config: dsh_client_rs::NotificationConfigView {
              version: 1,
              enabled: true,
              min_turn_seconds: 8,
              events: crate::views::notifications::default_events_config(),
              webhooks: vec![dsh_client_rs::WebhookChannelView {
                id: "wh-1".to_string(),
                name: "Feishu Ops".to_string(),
                kind: "feishu".to_string(),
                enabled: true,
                url: "https://open.feishu.cn/open-apis/bot/v2/hook/abc".to_string(),
                chat_id: String::new(),
                secret_set: true,
              }],
            },
            web_push: dsh_client_rs::WebPushStateView {
              public_key: "BEl62iUYgUivxIkv69yViEuiBIa-Ib9-SkvMeAtA3LFgDzkrxZJjSgSnfckjBJuBkr3qBUYIHBQFLXYp5Nksh8U".to_string(),
              subject: "mailto:ops@dsh.local".to_string(),
              subscriptions: vec![dsh_client_rs::WebPushSubscriptionSummary {
                id: "sub-1".to_string(),
                label: "iPhone Safari PWA".to_string(),
                endpoint_host: "web.push.apple.com".to_string(),
                created_at: None,
                last_success_at: None,
                last_error: None,
              }],
            },
          }),
        }
      }
    });
    dom.rebuild_in_place();
    let html = dioxus_ssr::render(&dom);

    // Strip the ONLY intentional Chinese language-selector labels before asserting 0 leaked CJK.
    let scrubbed = html
      .replace("简体中文", "")
      .replace("EN / 中", "")
      .replace("中 / EN", "");

    let leaked: Vec<String> = scrubbed
      .split('<')
      .filter_map(|chunk| {
        let text = chunk.split_once('>').map(|(_, t)| t).unwrap_or(chunk).trim();
        if text.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)) {
          Some(text.to_string())
        } else {
          None
        }
      })
      .collect();

    assert!(
      leaked.is_empty(),
      "Found leaked Chinese text in Locale::EnUs render:\n{}",
      leaked.join("\n")
    );
  }

  #[test]
  fn ssr_renders_notifications_tab_in_both_locales() {
    use crate::i18n::Locale;
    use crate::views::notifications::{NotificationsTab, default_events_config};

    fn render_with(loc: Locale) -> String {
      let mut dom = VirtualDom::new_with_props(
        |target: Locale| {
          let mut state = AppState::init();
          state.locale.set(target);
          provide_context(state);
          rsx! {
            NotificationsTab {
              initial_data: Some(dsh_client_rs::NotificationsStateResponse {
                config: dsh_client_rs::NotificationConfigView {
                  version: 1,
                  enabled: true,
                  min_turn_seconds: 8,
                  events: default_events_config(),
                  webhooks: vec![dsh_client_rs::WebhookChannelView {
                    id: "wh-1".to_string(),
                    name: "Ops Bot".to_string(),
                    kind: "feishu".to_string(),
                    enabled: true,
                    url: "https://open.feishu.cn/open-apis/bot/v2/hook/abc".to_string(),
                    chat_id: String::new(),
                    secret_set: true,
                  }],
                },
                web_push: dsh_client_rs::WebPushStateView {
                  public_key: "BEl62iUYgUivxIkv69yViEuiBIa-Ib9-SkvMeAtA3LFgDzkrxZJjSgSnfckjBJuBkr3qBUYIHBQFLXYp5Nksh8U".to_string(),
                  subject: "mailto:ops@dsh.local".to_string(),
                  subscriptions: vec![dsh_client_rs::WebPushSubscriptionSummary {
                    id: "sub-1".to_string(),
                    label: "Safari PWA".to_string(),
                    endpoint_host: "web.push.apple.com".to_string(),
                    created_at: None,
                    last_success_at: None,
                    last_error: None,
                  }],
                },
              }),
            }
          }
        },
        loc,
      );
      dom.rebuild_in_place();
      dioxus_ssr::render(&dom)
    }

    let zh = render_with(Locale::ZhCn);
    assert!(zh.contains("后台事件通知开关"), "missing zh notifications heading");
    assert!(zh.contains("飞书机器人"), "missing zh feishu channel");
    assert!(zh.contains("web.push.apple.com"), "missing web push host");

    let en = render_with(Locale::EnUs);
    assert!(en.contains("Background Notification Triggers"), "missing en notifications heading");
    assert!(en.contains("Feishu / Lark Bot"), "missing en feishu channel");
    assert!(en.contains("web.push.apple.com"), "missing web push host");
  }

  #[test]
  fn ssr_renders_mobile_bottom_tab_bar_and_touch_friendly_modals() {
    use crate::app::App;
    use crate::i18n::Locale;

    let mut dom = VirtualDom::new(App);
    dom.rebuild_in_place();
    let html = dioxus_ssr::render(&dom);
    assert!(html.contains("grid-cols-5"), "missing 5-column mobile bottom bar");
    assert!(html.contains("md:hidden"), "mobile bottom bar must hide on desktop");
    assert!(html.contains("min-h-[52px]"), "mobile bottom bar items must meet touch target height");

    // Verify en-US mobile bottom bar label too
    let mut dom_en = VirtualDom::new_with_props(
      |loc: Locale| {
        let mut state = AppState::init();
        state.locale.set(loc);
        state.snapshot.write().pending_approvals.push(PendingApproval {
          client_id: "c1".into(),
          event_id: "e-mob".into(),
          agent_id: "s1".into(),
          payload: ApprovalRequestPayload {
            tool_name: "bash".into(),
            call_id: None,
            reason: Some("Run unit tests".into()),
            display_reason: None,
          },
        });
        provide_context(state);
        rsx! { crate::views::modals::InteractionModals {} }
      },
      Locale::EnUs,
    );
    dom_en.rebuild_in_place();
    let modal_html = dioxus_ssr::render(&dom_en);
    assert!(
      modal_html.contains("min-h-[44px]"),
      "approval modal buttons must preserve 44px mobile touch targets"
    );
    assert!(
      modal_html.contains("flex-col-reverse"),
      "approval modal actions must stack cleanly on mobile"
    );
  }

  #[test]
  fn ssr_renders_unified_file_preview_pane_with_markdown_toc_images_and_modes() {
    use crate::i18n::Locale;
    use crate::views::file_preview::{FilePreviewPane, FilePreviewPayload};

    fn render_preview(loc: Locale) -> String {
      let mut dom = VirtualDom::new_with_props(
        |target: Locale| {
          let mut state = AppState::init();
          state.locale.set(target);
          provide_context(state);
          rsx! {
            FilePreviewPane {
              session_id: "sess-1".to_string(),
              path: "repo/README".to_string(),
              show_mention_and_download: true,
              on_navigate_file: Some(EventHandler::new(|_: String| {})),
              initial_payload: Some(FilePreviewPayload::Text(
                dsh_client_rs::WorkspaceFileText {
                  absolute_path: "/workspaces/repo/README".to_string(),
                  version: "v1".to_string(),
                  offset: 1,
                  lines: 8,
                  eof: true,
                  bytes: Some(256),
                  text: "# Overview\n\n## Setup\n\n![Banner](https://example.com/banner.png) ![BadSvg](bad.svg) [Next](./docs/next.md)\n\n```go\nfunc main() {}\n```\n".to_string(),
                },
              )),
            }
          }
        },
        loc,
      );
      dom.rebuild_in_place();
      dioxus_ssr::render(&dom)
    }

    let zh = render_preview(Locale::ZhCn);
    assert!(zh.contains("Markdown 预览"), "missing zh Markdown preview mode");
    assert!(zh.contains("分屏"), "missing zh split mode");
    assert!(zh.contains("高亮源码"), "missing zh source mode");
    assert!(zh.contains("文档大纲"), "missing zh TOC panel");
    assert!(zh.contains("md-h-overview"), "missing heading anchor id");
    assert!(zh.contains("https://example.com/banner.png"), "missing safe external image");
    assert!(!zh.contains("src=\"bad.svg\""), "unsafe svg must never emit img src");
    assert!(zh.contains("repo/docs/next.md"), "missing resolved relative doc navigation target");

    let en = render_preview(Locale::EnUs);
    assert!(en.contains("Markdown Preview"), "missing en Markdown preview mode");
    assert!(en.contains("Split"), "missing en split mode");
    assert!(en.contains("Source"), "missing en source mode");
    assert!(en.contains("Table of Contents"), "missing en TOC panel");
    assert!(en.contains("TOC (2)"), "missing en TOC button count");
  }

  fn sample_git_seed() -> crate::views::git::GitExplorerSeed {
    crate::views::git::GitExplorerSeed {
      status: dsh_client_rs::GitStatusResponse {
        is_git_repo: true,
        repo_root: Some("/workspaces/demo".to_string()),
        branch: Some("main".to_string()),
        oid: Some("aaaa111122223333".to_string()),
        upstream: Some("origin/main".to_string()),
        ahead: 1,
        behind: 0,
        detached: false,
        clean: false,
        staged: vec![],
        unstaged: vec![dsh_client_rs::GitStatusEntry {
          path: "src/app.rs".to_string(),
          orig_path: None,
          status: "M".to_string(),
        }],
        untracked: vec!["notes.md".to_string()],
        truncated: false,
      },
      branches: dsh_client_rs::GitBranchesResponse {
        is_git_repo: true,
        repo_root: Some("/workspaces/demo".to_string()),
        current: Some("main".to_string()),
        locals: vec![dsh_client_rs::GitLocalBranch {
          name: "main".to_string(),
          oid: "aaaa111122223333".to_string(),
          upstream: Some("origin/main".to_string()),
          subject: "Merge branch feat/svg".to_string(),
          date: 1734500000,
          is_current: true,
        }],
        remotes: vec![],
        tags: vec![dsh_client_rs::GitRefEntry {
          name: "v0.1.0".to_string(),
          oid: "aaaa111122223333".to_string(),
          subject: "Release".to_string(),
          date: 1734500000,
        }],
      },
      graph: dsh_client_rs::GitGraphResponse {
        is_git_repo: true,
        repo_root: Some("/workspaces/demo".to_string()),
        head_oid: Some("aaaa111122223333".to_string()),
        commits: vec![
          dsh_client_rs::GitGraphCommit {
            oid: "aaaa111122223333".to_string(),
            short_oid: "aaaa111".to_string(),
            parents: vec![
              "bbbb111122223333".to_string(),
              "cccc111122223333".to_string(),
            ],
            author_name: "Alice".to_string(),
            author_email: "alice@example.com".to_string(),
            timestamp: 1734500000,
            subject: "Merge branch feat/svg".to_string(),
            refs: vec![dsh_client_rs::GitCommitRefBadge {
              kind: "local".to_string(),
              name: "main".to_string(),
              is_head: true,
            }],
          },
          dsh_client_rs::GitGraphCommit {
            oid: "bbbb111122223333".to_string(),
            short_oid: "bbbb111".to_string(),
            parents: vec![],
            author_name: "Bob".to_string(),
            author_email: "bob@example.com".to_string(),
            timestamp: 1734490000,
            subject: "Initial commit".to_string(),
            refs: vec![],
          },
        ],
        has_more: false,
      },
      commit_detail: Some(dsh_client_rs::GitCommitDetailResponse {
        repo_root: "/workspaces/demo".to_string(),
        commit: dsh_client_rs::GitCommitMetadata {
          oid: "aaaa111122223333".to_string(),
          short_oid: "aaaa111".to_string(),
          parents: vec![
            "bbbb111122223333".to_string(),
            "cccc111122223333".to_string(),
          ],
          author_name: "Alice".to_string(),
          author_email: "alice@example.com".to_string(),
          timestamp: 1734500000,
          committer_name: "Alice".to_string(),
          committer_timestamp: 1734500000,
          subject: "Merge branch feat/svg".to_string(),
          body: "Adds pure-Rust SVG graph.".to_string(),
          refs: vec![],
        },
        files: vec![dsh_client_rs::GitCommitFileStat {
          path: "src/git_graph.rs".to_string(),
          old_path: None,
          status: "A".to_string(),
          additions: 15,
          deletions: 0,
          binary: false,
        }],
        total_files: 1,
        truncated: false,
      }),
      diff: Some(dsh_client_rs::GitDiffResponse {
        repo_root: "/workspaces/demo".to_string(),
        scope: "commit".to_string(),
        sha: Some("aaaa111122223333".to_string()),
        truncated: false,
        files: vec![dsh_client_rs::GitDiffFile {
          path: "src/git_graph.rs".to_string(),
          old_path: None,
          status: "A".to_string(),
          binary: false,
          additions: 1,
          deletions: 0,
          hunks: vec![dsh_client_rs::GitDiffHunk {
            header: "@@ -0,0 +1,1 @@".to_string(),
            old_start: 0,
            old_lines: 0,
            new_start: 1,
            new_lines: 1,
            lines: vec!["+pub fn compute_graph_layout() {}".to_string()],
          }],
        }],
      }),
    }
  }

  #[test]
  fn ssr_renders_git_explorer_svg_graph_and_diff_in_both_locales() {
    use crate::i18n::Locale;
    use crate::views::git::GitExplorerPanel;

    fn render_git(loc: Locale) -> String {
      let mut dom = VirtualDom::new_with_props(
        |target: Locale| {
          let mut state = AppState::init();
          state.locale.set(target);
          provide_context(state);
          rsx! {
            GitExplorerPanel {
              session_id: "sess-1".to_string(),
              repo_path: "/workspaces/demo".to_string(),
              initial_seed: Some(sample_git_seed()),
            }
          }
        },
        loc,
      );
      dom.rebuild_in_place();
      dioxus_ssr::render(&dom)
    }

    let zh = render_git(Locale::ZhCn);
    assert!(zh.contains("<svg"), "expected native inline SVG commit graph");
    assert!(zh.contains("<path"), "expected cubic bezier branch-out curve for merge commit");
    assert!(zh.contains("工作区未提交变更"), "missing zh dirty working-tree entry");
    assert!(zh.contains("双栏对比"), "missing zh split diff button");
    assert!(zh.contains("引用到会话"), "missing zh cite commit action");
    assert!(zh.contains("+pub fn compute_graph_layout() {}"), "missing diff hunk line");

    let en = render_git(Locale::EnUs);
    assert!(en.contains("Uncommitted Working Tree Changes"), "missing en dirty working-tree entry");
    assert!(en.contains("Branch Graph") && en.contains("Commits"), "missing en branch graph header");
    assert!(en.contains("Unified"), "missing en unified diff mode");
    assert!(en.contains("Split"), "missing en split diff mode");
    assert!(en.contains("Cite to Chat"), "missing en cite commit action");
  }

  fn sample_pr_seed(
    tab: crate::views::pr::PrDetailTab,
    show_host_manager: bool,
  ) -> crate::views::pr::PrReviewSeed {
    use std::collections::BTreeMap;

    let repo = dsh_client_rs::ForgeRepository {
      forge: "gitlab".to_string(),
      host: "gitlab.internal.example".to_string(),
      owner: "platform/core".to_string(),
      name: "gateway".to_string(),
    };
    let cr_ref = dsh_client_rs::ChangeRequestRef {
      repository: repo.clone(),
      number: 42,
    };
    let url = "https://gitlab.internal.example/platform/core/gateway/-/merge_requests/42".to_string();

    let summary = dsh_client_rs::ChangeRequestSummary {
      cr_ref: cr_ref.clone(),
      state: "open".to_string(),
      url: url.clone(),
      title: "feat: support enterprise HTTPS GitLab".to_string(),
      draft: false,
      author: Some(dsh_client_rs::ForgeCommentAuthor {
        login: "alice".to_string(),
        avatar_url: None,
        bot: false,
      }),
      head_sha: "deadbeef01234567".to_string(),
      checks_rollup: "success".to_string(),
      review_decision: "review-required".to_string(),
      viewer_review: None,
      viewer_request: Some(dsh_client_rs::ChangeRequestViewerRequest { team: None }),
      updated_at: "2026-12-18T05:30:00Z".to_string(),
      created_at: "2026-12-17T08:00:00Z".to_string(),
    };

    let snapshot = dsh_client_rs::ChangeRequestSnapshot {
      cr_ref: cr_ref.clone(),
      url: url.clone(),
      title: summary.title.clone(),
      state: "open".to_string(),
      draft: false,
      state_changes: Some(vec!["draft".to_string(), "close".to_string()]),
      author: Some("alice".to_string()),
      head_branch: "feat/private-gitlab".to_string(),
      head_sha: "deadbeef01234567".to_string(),
      base_branch: "main".to_string(),
      base_sha: Some("1111222233334444".to_string()),
      additions: 24,
      deletions: 3,
      mergeability: "mergeable".to_string(),
      merge_ready: true,
      merge_methods: vec!["squash".to_string(), "merge".to_string()],
      auto_merge: Some(dsh_client_rs::ChangeRequestAutoMerge {
        enabled: false,
        method: None,
        enabled_by: None,
        can_enable: true,
        can_disable: false,
      }),
      branch_updates: vec!["rebase".to_string()],
      review_decision: "review-required".to_string(),
      reviewers: vec![dsh_client_rs::ChangeRequestReviewer {
        kind: "user".to_string(),
        login: "bob".to_string(),
        avatar_url: None,
        requested: true,
        code_owner: false,
        verdict: None,
        reviewed_sha: None,
      }],
      reviewers_truncated: false,
      can_request_reviews: true,
      checks: vec![dsh_client_rs::ChangeRequestCheck {
        name: "rust-ci / test".to_string(),
        state: "success".to_string(),
        url: Some("https://gitlab.internal.example/platform/core/gateway/-/jobs/99".to_string()),
        workflow: Some("CI Pipeline".to_string()),
        started_at: Some("2026-12-18T05:00:00Z".to_string()),
        completed_at: Some("2026-12-18T05:05:00Z".to_string()),
        rerun: None,
      }],
      checks_rollup: "success".to_string(),
      checks_truncated: false,
      can_rerun_checks: true,
      unresolved_threads: 1,
      threads_truncated: false,
      closing_issues: vec![],
      closing_issues_truncated: false,
      updated_at: "2026-12-18T05:30:00Z".to_string(),
      closed_at: None,
    };

    let mut lists = BTreeMap::new();
    lists.insert(
      "review-requested".to_string(),
      dsh_client_rs::ForgeReviewList {
        items: Some(vec![summary]),
        total: 1,
        fetched_at: Some(1_734_500_000_000),
        failure: None,
      },
    );

    let mut readiness = BTreeMap::new();
    readiness.insert(
      "gitlab:gitlab.internal.example".to_string(),
      dsh_client_rs::ForgeReadiness {
        state: "ready".to_string(),
        message: None,
        sign_in: None,
      },
    );

    crate::views::pr::PrReviewSeed {
      providers: vec![
        dsh_client_rs::ForgeProviderHosts {
          forge: "github".to_string(),
          hosts: vec!["github.com".to_string()],
        },
        dsh_client_rs::ForgeProviderHosts {
          forge: "gitlab".to_string(),
          hosts: vec!["gitlab.com".to_string(), "gitlab.internal.example".to_string()],
        },
      ],
      readiness,
      review_frame: dsh_client_rs::ForgeReviewFrame {
        hosts: vec![dsh_client_rs::ForgeReviewHost {
          forge: "gitlab".to_string(),
          host: "gitlab.internal.example".to_string(),
          viewer: Some("bob".to_string()),
          sign_in: None,
          lists,
        }],
        reading: false,
      },
      selected_url: Some(url.clone()),
      change_request: Some(dsh_client_rs::ForgeReviewChangeRequest {
        url,
        cr_ref,
        forge: Some(dsh_client_rs::ForgeDescription {
          forge: "gitlab".to_string(),
          label: "GitLab".to_string(),
          change_request_noun: "merge-request".to_string(),
        }),
        update: None,
        snapshot: Some(snapshot),
        review_revision: 1,
      }),
      description: Some(dsh_client_rs::ChangeRequestDescription {
        body: "## Enterprise GitLab\n\nAdds custom CA bundle support.".to_string(),
        labels: vec![dsh_client_rs::ChangeRequestLabel {
          name: "forge".to_string(),
          color: Some("2563eb".to_string()),
        }],
        labels_truncated: false,
        images: BTreeMap::new(),
        images_expire_at: None,
        created_at: "2026-12-17T08:00:00Z".to_string(),
      }),
      activity: Some(dsh_client_rs::ChangeRequestActivity {
        items: vec![dsh_client_rs::ChangeRequestActivityItem {
          kind: "comment".to_string(),
          at: "2026-12-18T05:10:00Z".to_string(),
          actor: Some(dsh_client_rs::ForgeCommentAuthor {
            login: "bob".to_string(),
            avatar_url: None,
            bot: false,
          }),
          body: Some("Verified with internal CA root.".to_string()),
          ..Default::default()
        }],
        truncated: false,
        viewer_can_comment: true,
      }),
      diff: Some(dsh_client_rs::ForgeChangeRequestDiff {
        head_sha: "deadbeef01234567".to_string(),
        files: vec![dsh_client_rs::ForgeDiffFile {
          path: "server/entrypoint.sh".to_string(),
          previous_path: None,
          status: "modified".to_string(),
          binary: false,
          oversized: false,
          untracked: false,
          submodule: false,
          additions: 1,
          deletions: 0,
          hunks: vec![dsh_client_rs::ForgeDiffHunk {
            old_start: 10,
            old_lines: 1,
            new_start: 10,
            new_lines: 2,
            lines: vec![
              " export GLAB_CONFIG_DIR".to_string(),
              "+export SSL_CERT_FILE=\"${COMBINED_CA_BUNDLE}\"".to_string(),
            ],
          }],
          layer: "implementation".to_string(),
          digest: "d1".to_string(),
        }],
        local_ahead: None,
        file_urls: BTreeMap::new(),
      }),
      commits: Some(dsh_client_rs::ForgeCommitList {
        head_sha: "deadbeef01234567".to_string(),
        commits: vec![dsh_client_rs::ForgeCommit {
          sha: "deadbeef01234567".to_string(),
          parent: Some("1111222233334444".to_string()),
          title: "feat: combine enterprise CA roots".to_string(),
          author: Some("alice".to_string()),
          authored_at: "2026-12-18T04:50:00Z".to_string(),
        }],
        truncated: false,
      }),
      threads: Some(dsh_client_rs::ForgeReviewData {
        head_sha: "deadbeef01234567".to_string(),
        viewer: Some("bob".to_string()),
        threads: vec![dsh_client_rs::ForgeReviewThread {
          id: "thr-1".to_string(),
          path: "server/entrypoint.sh".to_string(),
          side: "R".to_string(),
          subject: "line".to_string(),
          current: Some(dsh_client_rs::ForgeAnchor {
            commit: "deadbeef01234567".to_string(),
            start_line: 11,
            end_line: 11,
          }),
          original: None,
          diff_hunk: None,
          resolved: false,
          viewer_can_reply: true,
          viewer_can_resolve: true,
          comments: vec![dsh_client_rs::ForgeReviewComment {
            id: "tc-1".to_string(),
            author: Some(dsh_client_rs::ForgeCommentAuthor {
              login: "bob".to_string(),
              avatar_url: None,
              bot: false,
            }),
            body: "Nice CA bundle handling.".to_string(),
            created_at: "2026-12-18T05:15:00Z".to_string(),
            pending: false,
            url: None,
            viewer_can_edit: false,
            viewer_can_delete: false,
          }],
        }],
        truncated: false,
        pending_review: None,
        viewer_can_review: true,
        review_events: vec![
          "comment".to_string(),
          "approve".to_string(),
          "request-changes".to_string(),
        ],
      }),
      show_host_manager,
      active_detail_tab: tab,
    }
  }

  #[test]
  fn ssr_renders_pr_review_panel_with_self_managed_gitlab_diff_and_threads() {
    use crate::i18n::Locale;
    use crate::views::pr::{PrDetailTab, PrReviewPanel};

    fn render_pr(loc: Locale, tab: PrDetailTab, show_hosts: bool) -> String {
      let mut dom = VirtualDom::new_with_props(
        |(target, detail_tab, hosts_open): (Locale, PrDetailTab, bool)| {
          let mut state = AppState::init();
          state.locale.set(target);
          provide_context(state);
          rsx! {
            PrReviewPanel {
              session_id: "sess-1".to_string(),
              initial_seed: Some(sample_pr_seed(detail_tab, hosts_open)),
            }
          }
        },
        (loc, tab, show_hosts),
      );
      dom.rebuild_in_place();
      dioxus_ssr::render(&dom)
    }

    let zh_overview = render_pr(Locale::ZhCn, PrDetailTab::Overview, true);
    assert!(zh_overview.contains("gitlab.internal.example"), "missing self-managed gitlab host");
    assert!(zh_overview.contains("多平台宿主机与企业自托管 HTTPS 配置"), "missing zh host manager heading");
    assert!(zh_overview.contains("引用 PR/MR 到会话"), "missing zh cite PR action");
    assert!(zh_overview.contains("Verified with internal CA root."), "missing activity comment");

    let zh_changes = render_pr(Locale::ZhCn, PrDetailTab::Changes, false);
    assert!(zh_changes.contains("双栏对比"), "missing reused split diff mode");
    assert!(zh_changes.contains("行级评审讨论"), "missing zh review threads heading");
    assert!(zh_changes.contains("标记已解决"), "missing zh resolve thread button");
    assert!(zh_changes.contains("提交整体评审结论"), "missing zh submit review card");

    let en_changes = render_pr(Locale::EnUs, PrDetailTab::Changes, false);
    assert!(en_changes.contains("Review Threads"), "missing en review threads heading");
    assert!(en_changes.contains("Submit Review"), "missing en submit review button");
    assert!(en_changes.contains("Cite PR/MR to Chat"), "missing en cite PR action");
  }

  #[test]
  fn ssr_renders_terminal_themes_local_pty_and_external_terminal_controls() {
    use crate::i18n::Locale;
    use crate::views::runtime::{
      LocalTerminalPanel, QuickLocalTerminalDrawer, RuntimeView, TerminalAppearancePanel,
    };

    fn render_runtime_surface(loc: Locale) -> String {
      let mut dom = VirtualDom::new_with_props(
        |target: Locale| {
          let mut state = AppState::init();
          state.locale.set(target);
          provide_context(state);
          rsx! {
            RuntimeView {}
            TerminalAppearancePanel {}
            LocalTerminalPanel {}
        QuickLocalTerminalDrawer {}
          }
        },
        loc,
      );
      dom.rebuild_in_place();
      dioxus_ssr::render(&dom)
    }

    let zh = render_runtime_surface(Locale::ZhCn);
    assert!(zh.contains("外观与主题"), "missing zh appearance toggle");
    assert!(zh.contains("Catppuccin Mocha"), "missing built-in terminal theme");
    assert!(zh.contains("JetBrainsMono Nerd Font"), "missing Nerd Font preset");
    assert!(zh.contains("本机终端"), "missing zh local terminal heading");
    assert!(zh.contains("新建本机终端"), "missing zh new local terminal CTA");
    assert!(zh.contains(".itermcolors"), "missing itermcolors import CTA");

    let en = render_runtime_surface(Locale::EnUs);
    assert!(
      en.contains("Theme &#38; Font") || en.contains("Theme &amp; Font"),
      "missing en appearance toggle"
    );
    assert!(en.contains("Terminal Theme"), "missing en appearance card title");
    assert!(en.contains("Tokyo Night"), "missing en theme preset");
    assert!(en.contains("Local Terminals"), "missing en local terminal heading");
    assert!(en.contains("+ New Local Terminal"), "missing en new local terminal CTA");
  }

  #[test]
  fn local_projects_store_deduplicates_caps_and_falls_back_on_remove() {
    use crate::hosts::HostsStore;

    let mut store = HostsStore::default();
    assert_eq!(store.add_local_project("  "), None);
    assert_eq!(
      store.add_local_project("/tmp/proj-a/"),
      Some("/tmp/proj-a".to_string())
    );
    assert_eq!(
      store.add_local_project("/tmp/proj-b"),
      Some("/tmp/proj-b".to_string())
    );
    // Re-adding moves existing project to front cleanly.
    assert_eq!(
      store.add_local_project("/tmp/proj-a"),
      Some("/tmp/proj-a".to_string())
    );
    assert_eq!(store.local_projects, vec!["/tmp/proj-a", "/tmp/proj-b"]);
    assert_eq!(store.active_local_project.as_deref(), Some("/tmp/proj-a"));

    assert!(store.remove_local_project("/tmp/proj-a"));
    assert_eq!(store.active_local_project.as_deref(), Some("/tmp/proj-b"));
  }

  #[test]
  fn ssr_renders_local_first_files_and_local_terminal_defaults() {
    use crate::i18n::Locale;
    use crate::views::files::FilesView;
    use crate::views::runtime::RuntimeView;

    fn render_local_surfaces(loc: Locale) -> String {
      let mut dom = VirtualDom::new_with_props(
        |target: Locale| {
          let mut state = AppState::init();
          state.locale.set(target);
          state.local_projects.set(vec!["/tmp/example-project".to_string()]);
          state
            .active_local_project
            .set(Some("/tmp/example-project".to_string()));
          provide_context(state);
          rsx! {
            FilesView {}
            RuntimeView {}
          }
        },
        loc,
      );
      dom.rebuild_in_place();
      dioxus_ssr::render(&dom)
    }

    let zh = render_local_surfaces(Locale::ZhCn);
    assert!(zh.contains("本机项目 (Local)"), "missing zh local project toggle");
    assert!(zh.contains("远端工作区 (Server)"), "missing zh remote server toggle");
    assert!(zh.contains("example-project"), "missing local project name");
    assert!(zh.contains("本地项目快捷启动"), "missing local projects quick launch in terminal");

    let en = render_local_surfaces(Locale::EnUs);
    assert!(en.contains("Local Project"), "missing en local project toggle");
    assert!(en.contains("Remote Server"), "missing en remote server toggle");
    assert!(en.contains("Local Projects Quick Launch"), "missing en local projects quick launch");
    assert!(en.contains("PR / MR"), "missing local PR/MR tab");
    assert!(
      !en.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)),
      "en-US local project surfaces leaked CJK characters"
    );
  }

  #[test]
  fn ssr_renders_local_pr_panel_in_both_locales_with_zero_en_cjk_leak() {
    use crate::i18n::Locale;
    use crate::local_forge::{
      LocalForgeKind, LocalForgeProbe, LocalForgeRepo, LocalPrCheck, LocalPrComment, LocalPrDetail,
      LocalPrSummary,
    };
    use crate::views::pr::{LocalPrPanel, LocalPrSeed, PrDetailTab};

    let seed = LocalPrSeed {
      probe: LocalForgeProbe {
        is_git_repo: true,
        repo: Some(LocalForgeRepo {
          kind: LocalForgeKind::GitLab,
          host: "gitlab.corp.example".to_string(),
          owner_repo: "platform/core".to_string(),
          remote_url: "https://gitlab.corp.example/platform/core.git".to_string(),
        }),
        cli_path: Some("/opt/homebrew/bin/glab".to_string()),
        authenticated: true,
        auth_summary: "Logged in".to_string(),
      },
      items: vec![LocalPrSummary {
        number: 21,
        title: "Enable self-managed CA bundle".to_string(),
        state: "open".to_string(),
        is_draft: false,
        author: "alice".to_string(),
        head_branch: "feat/ca".to_string(),
        base_branch: "main".to_string(),
        updated_at: "2026-12-19T05:00:00Z".to_string(),
        url: "https://gitlab.corp.example/platform/core/-/merge_requests/21".to_string(),
        labels: vec!["security".to_string()],
      }],
      selected_number: Some(21),
      detail: Some(LocalPrDetail {
        summary: LocalPrSummary {
          number: 21,
          title: "Enable self-managed CA bundle".to_string(),
          state: "open".to_string(),
          is_draft: false,
          author: "alice".to_string(),
          head_branch: "feat/ca".to_string(),
          base_branch: "main".to_string(),
          updated_at: "2026-12-19T05:00:00Z".to_string(),
          url: "https://gitlab.corp.example/platform/core/-/merge_requests/21".to_string(),
          labels: vec!["security".to_string()],
        },
        body: "Adds enterprise CA support.".to_string(),
        additions: 12,
        deletions: 3,
        changed_files: 1,
        review_decision: String::new(),
        mergeable: "mergeable".to_string(),
        checks: vec![LocalPrCheck {
          name: "Pipeline #88".to_string(),
          status: "success".to_string(),
          conclusion: "success".to_string(),
          details_url: Some(
            "https://gitlab.corp.example/platform/core/-/pipelines/88".to_string(),
          ),
        }],
        comments: vec![LocalPrComment {
          author: "bob".to_string(),
          body: "Looks good!".to_string(),
          created_at: "2026-12-19T05:10:00Z".to_string(),
        }],
      }),
      diff_files: Vec::new(),
      active_tab: PrDetailTab::Overview,
    };

    fn render_for(loc: Locale, seed: LocalPrSeed) -> String {
      let mut dom = VirtualDom::new_with_props(
        |(target, s): (Locale, LocalPrSeed)| {
          let mut state = AppState::init();
          state.locale.set(target);
          provide_context(state);
          rsx! {
            LocalPrPanel {
              repo_path: "/tmp/example-repo".to_string(),
              initial_seed: Some(s),
            }
          }
        },
        (loc, seed),
      );
      dom.rebuild_in_place();
      dioxus_ssr::render(&dom)
    }

    let zh = render_for(Locale::ZhCn, seed.clone());
    assert!(zh.contains("本机 CLI 已认证"));
    assert!(zh.contains("发到会话审阅"));
    assert!(zh.contains("gitlab.corp.example/platform/core"));

    let en = render_for(Locale::EnUs, seed);
    assert!(en.contains("Local CLI Ready"));
    assert!(en.contains("Cite to Chat"));
    assert!(
      !en.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)),
      "leaked CJK in en-US LocalPrPanel"
    );
  }

  #[test]
  fn ssr_renders_html_sandbox_preview_dual_modes_and_zero_en_cjk_leak() {
    use crate::i18n::Locale;
    use crate::views::file_preview::{FilePreviewPane, FilePreviewPayload, HtmlSandboxPreview};

    let sample_html = "<!DOCTYPE html><html><body><h1 onclick=\"evil()\">Report</h1><script>alert(1)</script><a href=\"javascript:void(0)\">bad</a></body></html>";

    fn render_pane(loc: Locale, html_body: &str) -> String {
      let owned = html_body.to_string();
      let mut dom = VirtualDom::new_with_props(
        |(target, content): (Locale, String)| {
          let mut state = AppState::init();
          state.locale.set(target);
          provide_context(state);
          rsx! {
            FilePreviewPane {
              session_id: "sess-1".to_string(),
              path: "reports/index.html".to_string(),
              initial_payload: Some(FilePreviewPayload::Text(
                dsh_client_rs::WorkspaceFileText {
                  absolute_path: "/workspaces/reports/index.html".to_string(),
                  version: "v1".to_string(),
                  offset: 1,
                  lines: 1,
                  eof: true,
                  bytes: Some(content.len() as u64),
                  text: content,
                },
              )),
            }
          }
        },
        (loc, owned),
      );
      dom.rebuild_in_place();
      dioxus_ssr::render(&dom)
    }

    let zh_safe = render_pane(Locale::ZhCn, sample_html);
    assert!(zh_safe.contains("HTML 预览"), "missing zh HTML preview button");
    assert!(zh_safe.contains("安全静态沙箱"), "missing zh safe static badge");
    assert!(zh_safe.contains("交互预览"), "missing zh interactive toggle");
    assert!(zh_safe.contains("下载 HTML"), "missing zh download html button");
    assert!(zh_safe.contains("sandbox=\"\""), "default HTML preview must use empty sandbox");
    assert!(!zh_safe.contains("allow-same-origin"), "HTML preview must never grant allow-same-origin");
    assert!(!zh_safe.contains("alert(1)"), "safe static mode must strip script bodies");

    let en_safe = render_pane(Locale::EnUs, sample_html);
    assert!(en_safe.contains("HTML Preview"), "missing en HTML preview button");
    assert!(en_safe.contains("Safe static sandbox"), "missing en safe static badge");
    assert!(en_safe.contains("Interactive Preview"), "missing en interactive toggle");
    assert!(en_safe.contains("Download HTML"), "missing en download html button");
    assert!(
      !en_safe.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)),
      "leaked CJK in en-US HTML safe preview"
    );

    // Interactive mode uses allow-scripts only (strictly no allow-same-origin) in both locales.
    let mut dom_interactive = VirtualDom::new_with_props(
      |content: String| {
        let mut state = AppState::init();
        state.locale.set(Locale::EnUs);
        provide_context(state);
        rsx! {
          HtmlSandboxPreview {
            path: "reports/index.html".to_string(),
            content,
            interactive: true,
            on_toggle_interactive: Some(EventHandler::new(|_: bool| {})),
          }
        }
      },
      sample_html.to_string(),
    );
    dom_interactive.rebuild_in_place();
    let en_interactive = dioxus_ssr::render(&dom_interactive);
    assert!(en_interactive.contains("sandbox=\"allow-scripts\""));
    assert!(!en_interactive.contains("allow-same-origin"));
    assert!(en_interactive.contains("Back to Safe Static"));
    assert!(
      !en_interactive.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)),
      "leaked CJK in en-US HTML interactive preview"
    );
  }

  #[test]
  fn ssr_renders_spreadsheet_preview_multi_sheet_in_both_locales() {
    use crate::i18n::Locale;
    use crate::syntax::{ParsedSpreadsheet, SpreadsheetCell, SpreadsheetSheet};
    use crate::views::file_preview::{FilePreviewPane, FilePreviewPayload};

    let sample = ParsedSpreadsheet {
      kind_label: "XLSX".to_string(),
      sheets: vec![
        SpreadsheetSheet {
          name: "Overview".to_string(),
          col_headers: vec!["A".to_string(), "B".to_string()],
          rows: vec![vec![
            SpreadsheetCell {
              text: "Metric".to_string(),
              is_merged: true,
            },
            SpreadsheetCell {
              text: "42".to_string(),
              is_merged: false,
            },
          ]],
          total_rows: 400,
          total_cols: 2,
          rows_truncated: true,
          cols_truncated: false,
          merged_count: 1,
        },
        SpreadsheetSheet {
          name: "Raw".to_string(),
          col_headers: vec!["A".to_string()],
          rows: vec![],
          total_rows: 0,
          total_cols: 0,
          rows_truncated: false,
          cols_truncated: false,
          merged_count: 0,
        },
      ],
    };

    fn render_sheet(loc: Locale, parsed: ParsedSpreadsheet) -> String {
      let mut dom = VirtualDom::new_with_props(
        |(target, sheet): (Locale, ParsedSpreadsheet)| {
          let mut state = AppState::init();
          state.locale.set(target);
          provide_context(state);
          rsx! {
            FilePreviewPane {
              session_id: "sess-1".to_string(),
              path: "data/metrics.xlsx".to_string(),
              initial_payload: Some(FilePreviewPayload::Spreadsheet {
                parsed: sheet,
                bytes: 4096,
                version: "v1".to_string(),
                raw_bytes: vec![1, 2, 3],
              }),
            }
          }
        },
        (loc, parsed),
      );
      dom.rebuild_in_place();
      dioxus_ssr::render(&dom)
    }

    let zh = render_sheet(Locale::ZhCn, sample.clone());
    assert!(zh.contains("XLSX"));
    assert!(zh.contains("Overview"));
    assert!(zh.contains("Raw"));
    assert!(zh.contains("2 个工作表"));
    assert!(zh.contains("1 处合并"));
    assert!(zh.contains("下载表格"));
    assert!(zh.contains("工作表较大已按边界截断展示"));

    let en = render_sheet(Locale::EnUs, sample);
    assert!(en.contains("2 sheet(s)"));
    assert!(en.contains("1 merged"));
    assert!(en.contains("Download Spreadsheet"));
    assert!(en.contains("Large worksheet truncated"));
    assert!(
      !en.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)),
      "leaked CJK in en-US spreadsheet preview"
    );
  }

  #[test]
  fn ssr_renders_docx_pptx_epub_and_pdf_metadata_in_both_locales() {
    use crate::doc_preview::{
      DocxBlock, EpubChapter, ParsedDocx, ParsedEpub, ParsedPptx, ParsedRichDoc, PptxSlide,
    };
    use crate::i18n::Locale;
    use crate::views::file_preview::{FilePreviewPane, FilePreviewPayload};

    fn render_payload(loc: Locale, path: &str, payload: FilePreviewPayload) -> String {
      let owned_path = path.to_string();
      let mut dom = VirtualDom::new_with_props(
        |(target, p, pl): (Locale, String, FilePreviewPayload)| {
          let mut state = AppState::init();
          state.locale.set(target);
          provide_context(state);
          rsx! {
            FilePreviewPane {
              session_id: "sess-1".to_string(),
              path: p,
              initial_payload: Some(pl),
            }
          }
        },
        (loc, owned_path, payload),
      );
      dom.rebuild_in_place();
      dioxus_ssr::render(&dom)
    }

    let docx_payload = FilePreviewPayload::RichDoc {
      parsed: ParsedRichDoc::Docx(ParsedDocx {
        title: Some("Design Doc".to_string()),
        author: Some("Alice".to_string()),
        blocks: vec![
          DocxBlock::Heading {
            level: 1,
            text: "Summary".to_string(),
          },
          DocxBlock::Paragraph("Body paragraph".to_string()),
          DocxBlock::ListItem {
            level: 0,
            text: "Bullet item".to_string(),
          },
          DocxBlock::Table {
            rows: vec![vec!["ColA".to_string(), "ColB".to_string()]],
          },
        ],
        truncated: false,
      }),
      bytes: 2048,
      version: "v1".to_string(),
      raw_bytes: vec![1, 2],
    };
    let zh_docx = render_payload(Locale::ZhCn, "docs/design.docx", docx_payload.clone());
    assert!(zh_docx.contains("DOCX"));
    assert!(zh_docx.contains("Design Doc"));
    assert!(zh_docx.contains("下载原文件"));
    let en_docx = render_payload(Locale::EnUs, "docs/design.docx", docx_payload);
    assert!(en_docx.contains("Download Original"));
    assert!(!en_docx.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)));

    let pptx_payload = FilePreviewPayload::RichDoc {
      parsed: ParsedRichDoc::Pptx(ParsedPptx {
        title: Some("Roadmap".to_string()),
        author: None,
        slides: vec![PptxSlide {
          number: 1,
          title: Some("Slide One".to_string()),
          paragraphs: vec!["Key takeaway".to_string()],
          notes: Some("Speaker reminder".to_string()),
        }],
        truncated: false,
      }),
      bytes: 4096,
      version: "v1".to_string(),
      raw_bytes: vec![1, 2],
    };
    let zh_pptx = render_payload(Locale::ZhCn, "deck.pptx", pptx_payload.clone());
    assert!(zh_pptx.contains("PPTX"));
    assert!(zh_pptx.contains("演讲者备注"));
    let en_pptx = render_payload(Locale::EnUs, "deck.pptx", pptx_payload);
    assert!(en_pptx.contains("Speaker Notes"));
    assert!(!en_pptx.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)));

    let epub_payload = FilePreviewPayload::RichDoc {
      parsed: ParsedRichDoc::Epub(ParsedEpub {
        title: "Rust Guide".to_string(),
        author: Some("Bob".to_string()),
        language: Some("en".to_string()),
        chapters: vec![EpubChapter {
          id: "ch1".to_string(),
          title: "Chapter 1".to_string(),
          href: "ch1.xhtml".to_string(),
          sanitized_html: "<p>Hello</p>".to_string(),
          plain_excerpt: "Hello".to_string(),
        }],
        truncated: false,
      }),
      bytes: 8192,
      version: "v1".to_string(),
      raw_bytes: vec![1, 2],
    };
    let zh_epub = render_payload(Locale::ZhCn, "guide.epub", epub_payload.clone());
    assert!(zh_epub.contains("EPUB"));
    assert!(zh_epub.contains("章节目录"));
    assert!(zh_epub.contains("sandbox=\"\""));
    let en_epub = render_payload(Locale::EnUs, "guide.epub", epub_payload);
    assert!(en_epub.contains("Chapters"));
    assert!(en_epub.contains("sandbox=\"\""));
    assert!(!en_epub.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)));

    let pdf_raw = b"%PDF-1.7\n1 0 obj << /Type /Page >> endobj\n2 0 obj << /Type /Page >> endobj\n".to_vec();
    let pdf_payload = FilePreviewPayload::Pdf {
      data_uri: "data:application/pdf;base64,JVBERi0=".to_string(),
      bytes: pdf_raw.len(),
      version: "v1".to_string(),
      raw_bytes: pdf_raw,
    };
    let en_pdf = render_payload(Locale::EnUs, "paper.pdf", pdf_payload);
    assert!(en_pdf.contains("PDF 1.7"));
    assert!(en_pdf.contains("~2 pages"));
    assert!(!en_pdf.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)));
  }

  #[test]
  fn internal_file_drag_helpers_and_draggable_headers_work_without_eval() {
    use crate::i18n::Locale;
    use crate::state::append_mention_to_draft;
    use crate::views::file_preview::{FilePreviewPane, FilePreviewPayload};

    assert_eq!(append_mention_to_draft("", "@src/main.rs"), "@src/main.rs ");
    assert_eq!(
      append_mention_to_draft("check", "@src/main.rs"),
      "check @src/main.rs "
    );
    assert_eq!(
      append_mention_to_draft("check ", "@\"docs/my spec.md\""),
      "check @\"docs/my spec.md\" "
    );

    let mut dom = VirtualDom::new_with_props(
      |target: Locale| {
        let mut state = AppState::init();
        state.locale.set(target);
        provide_context(state);
        rsx! {
          FilePreviewPane {
            session_id: "sess-1".to_string(),
            path: "src/lib.rs".to_string(),
            initial_payload: Some(FilePreviewPayload::Text(
              dsh_client_rs::WorkspaceFileText {
                absolute_path: "/workspaces/src/lib.rs".to_string(),
                version: "v1".to_string(),
                offset: 1,
                lines: 1,
                eof: true,
                bytes: Some(12),
                text: "fn main() {}".to_string(),
              },
            )),
          }
        }
      },
      Locale::EnUs,
    );
    dom.rebuild_in_place();
    let html = dioxus_ssr::render(&dom);
    assert!(html.contains("draggable=\"true\""));
    assert!(!html.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)));
  }

  #[test]
  fn ssr_renders_split_right_workbench_with_draggable_tabs_in_both_locales() {
    use crate::i18n::Locale;
    use crate::views::workbench::{RightWorkbenchPanel, WorkbenchState};

    fn render_wb(loc: Locale) -> String {
      let mut dom = VirtualDom::new_with_props(
        |target: Locale| {
          let mut state = AppState::init();
          state.locale.set(target);
          provide_context(state);
          let mut wb = WorkbenchState::default();
          wb.open_file("src/a.rs".to_string());
          wb.open_file("docs/README.md".to_string());
          wb.toggle_split();
          let wb_sig = use_signal(move || wb);
          rsx! {
            RightWorkbenchPanel {
              session_id: "sess-1".to_string(),
              workbench: wb_sig,
              allow_split: true,
            }
          }
        },
        loc,
      );
      dom.rebuild_in_place();
      dioxus_ssr::render(&dom)
    }

    let zh = render_wb(Locale::ZhCn);
    assert!(zh.contains("取消分栏"));
    assert!(zh.contains("主栏"));
    assert!(zh.contains("对照栏"));
    assert!(zh.contains("draggable=\"true\""));

    let en = render_wb(Locale::EnUs);
    assert!(en.contains("Unsplit"));
    assert!(en.contains("Primary"));
    assert!(en.contains("Compare"));
    assert!(en.contains("draggable=\"true\""));
    assert!(
      !en.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)),
      "leaked CJK in en-US split workbench"
    );
  }

  #[test]
  fn ssr_renders_quote_reply_buttons_and_removable_capsules_in_both_locales() {
    use crate::i18n::Locale;
    use crate::views::chat::{
      QuoteSourceKind, QuotedSnippet, QuotedSnippetsDock, UserMessageBubble,
    };

    fn render_quotes(loc: Locale) -> String {
      let mut dom = VirtualDom::new_with_props(
        |target: Locale| {
          let mut state = AppState::init();
          state.locale.set(target);
          provide_context(state);
          let quotes = vec![
            QuotedSnippet {
              id: "q1".to_string(),
              kind: QuoteSourceKind::AssistantMessage,
              lang: None,
              content: "Use pure Rust sanitization.".to_string(),
            },
            QuotedSnippet {
              id: "q2".to_string(),
              kind: QuoteSourceKind::CodeBlock,
              lang: Some("rust".to_string()),
              content: "let x = 42;".to_string(),
            },
          ];
          rsx! {
            UserMessageBubble {
              text: "Can we refactor this?".to_string(),
              attachments: vec![],
              on_quote: Some(EventHandler::new(|()| {})),
            }
            MarkdownView {
              content: "```rust\nfn main() {}\n```".to_string(),
              on_quote_code: Some(EventHandler::new(|(_, _): (Option<String>, String)| {})),
            }
            QuotedSnippetsDock {
              quotes,
              on_remove: move |_: String| {},
              on_clear: move |()| {},
            }
          }
        },
        loc,
      );
      dom.rebuild_in_place();
      dioxus_ssr::render(&dom)
    }

    let zh = render_quotes(Locale::ZhCn);
    assert!(zh.contains("引用回复"));
    assert!(zh.contains("引用回复上下文 (2)"));
    assert!(zh.contains("清空引用"));
    assert!(zh.contains("引用代码 · rust"));

    let en = render_quotes(Locale::EnUs);
    assert!(en.contains("Quote"));
    assert!(en.contains("Quoted context (2)"));
    assert!(en.contains("Clear Quotes"));
    assert!(en.contains("Code · rust"));
    assert!(
      !en.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)),
      "leaked CJK in en-US quote reply UI"
    );
  }

  #[test]
  fn ssr_renders_unified_messages_and_im_bots_with_svg_qr_and_zero_en_cjk_leak() {
    use std::collections::BTreeMap;

    use crate::i18n::Locale;
    use crate::views::im_bots::{ImBotsSeed, ProvisionNoticeState};
    use crate::views::notifications::NotificationsTab;

    let mut readiness_by_bot = BTreeMap::new();
    readiness_by_bot.insert(
      "bot-feishu-1".to_string(),
      dsh_client_rs::ImBotReadinessView::Incomplete {
        issues: vec![dsh_client_rs::ImBotIssueView {
          code: "missing-scopes".to_string(),
          message: "Missing im:message scope".to_string(),
          items: Some(vec!["im:message".to_string()]),
          url: Some("https://open.feishu.cn/app/cli_demo/auth".to_string()),
        }],
      },
    );

    let seed = ImBotsSeed {
      snapshot: Some(dsh_client_rs::ImConnectorSnapshot {
        platforms: vec!["lark".to_string(), "qq".to_string()],
        bots: vec![dsh_client_rs::ImBotView {
          id: "bot-feishu-1".to_string(),
          platform: "lark".to_string(),
          label: "Ops Bot".to_string(),
          app_id: "cli_demo".to_string(),
          owner: Some("ou_owner".to_string()),
          owner_avatar: None,
          enabled: true,
          options: BTreeMap::new(),
          access: dsh_client_rs::ImBotAccessView {
            chats: vec!["oc_1".to_string()],
            users: vec!["ou_owner".to_string()],
            writable: true,
            dispatch: Some(dsh_client_rs::ImBotDispatchView {
              agent_preset: "standard".to_string(),
              provider: "deepseek".to_string(),
              model: "deepseek-chat".to_string(),
              cwd: "/workspaces".to_string(),
            }),
          },
          state: dsh_client_rs::ImBotStateView::Running {
            status: "online".to_string(),
            avatar: None,
          },
          created_at: 1_734_500_000_000,
          updated_at: 1_734_500_000_000,
        }],
      }),
      provision_notice: Some(ProvisionNoticeState {
        message: "Scan with Feishu mobile app".to_string(),
        url: Some("https://open.feishu.cn/qr/demo".to_string()),
        code: Some("PAIR-8848".to_string()),
      }),
      readiness_by_bot,
    };

    fn render_bots(loc: Locale, seed: ImBotsSeed) -> String {
      let mut dom = VirtualDom::new_with_props(
        |(target, s): (Locale, ImBotsSeed)| {
          let mut state = AppState::init();
          state.locale.set(target);
          provide_context(state);
          rsx! {
            NotificationsTab {
              initial_subtab: Some("bots".to_string()),
              initial_im_seed: Some(s),
            }
          }
        },
        (loc, seed),
      );
      dom.rebuild_in_place();
      dioxus_ssr::render(&dom)
    }

    let zh = render_bots(Locale::ZhCn, seed.clone());
    assert!(zh.contains("双向对话机器人"));
    assert!(zh.contains("扫码创建 (QR)"));
    assert!(zh.contains("<svg"), "expected pure-Rust SVG QR code");
    assert!(zh.contains("PAIR-8848"));
    assert!(zh.contains("就绪体检"));
    assert!(zh.contains("missing-scopes"));

    let en = render_bots(Locale::EnUs, seed);
    assert!(en.contains("Two-Way IM Bots"));
    assert!(en.contains("QR Provisioning"));
    assert!(en.contains("<svg"), "expected pure-Rust SVG QR code in en-US");
    assert!(en.contains("Check Readiness"));
    assert!(en.contains("Open Fix Page"));
    assert!(
      !en.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)),
      "leaked CJK in en-US IM bots panel"
    );
  }

  #[test]
  fn ssr_renders_auto_resume_banner_and_cot_translation_with_zero_en_cjk_leak() {
    use crate::i18n::Locale;
    use crate::views::chat::{ReasoningCollapsible, SessionAutoResumeBanner};

    let auto_resume = dsh_client_rs::SessionAutoResumeView {
      previous_run: dsh_client_rs::SessionAutoResumePreviousRun::Unsettled,
      selection_limit: 5,
      items: vec![
        dsh_client_rs::SessionAutoResumeItem {
          session_id: "sess-a".to_string(),
          title: Some("Deploy service".to_string()),
          status: dsh_client_rs::SessionAutoResumeStatus::AwaitingDecision,
          error: None,
          error_code: None,
        },
        dsh_client_rs::SessionAutoResumeItem {
          session_id: "sess-b".to_string(),
          title: Some("Lint workspace".to_string()),
          status: dsh_client_rs::SessionAutoResumeStatus::Failed,
          error: Some("session/writer-held".to_string()),
          error_code: Some("session/writer-held".to_string()),
        },
      ],
      earlier_runs: vec![dsh_client_rs::SessionAutoResumeEarlierRun {
        run_id: "run-01".to_string(),
        started_at: 1_734_500_000_000,
        items: vec![dsh_client_rs::SessionAutoResumeReportItem {
          session_id: "sess-old".to_string(),
          title: Some("Older session".to_string()),
          status: "resumed".to_string(),
          error: None,
          error_code: None,
        }],
      }],
    };
    let cot_limits = dsh_client_rs::CotTranslationSnapshot {
      max_text_chars: 4000,
      preferences: dsh_client_rs::CotTranslationPreferences {
        provider: "bing".to_string(),
        target_language: "auto".to_string(),
      },
      available_providers: vec!["bing".to_string(), "google".to_string()],
    };

    fn render_exp(
      loc: Locale,
      view: dsh_client_rs::SessionAutoResumeView,
      limits: Option<dsh_client_rs::CotTranslationSnapshot>,
    ) -> String {
      let mut dom = VirtualDom::new_with_props(
        |(target, v, l): (
          Locale,
          dsh_client_rs::SessionAutoResumeView,
          Option<dsh_client_rs::CotTranslationSnapshot>,
        )| {
          let mut state = AppState::init();
          state.locale.set(target);
          provide_context(state);
          rsx! {
            SessionAutoResumeBanner {
              view: v,
              on_select_session: move |_: String| {},
            }
            ReasoningCollapsible {
              session_id: "sess-a".to_string(),
              reasoning: "Step 1: analyze plan.".to_string(),
              default_open: true,
              cot_limits_override: l,
            }
          }
        },
        (loc, view, limits),
      );
      dom.rebuild_in_place();
      dioxus_ssr::render(&dom)
    }

    let zh = render_exp(Locale::ZhCn, auto_resume.clone(), Some(cot_limits.clone()));
    assert!(zh.contains("会话崩溃恢复"));
    assert!(zh.contains("上次服务未稳定退出"));
    assert!(zh.contains("全部恢复"));
    assert!(zh.contains("全部忽略"));
    assert!(zh.contains("翻译思考过程"));

    let en = render_exp(Locale::EnUs, auto_resume.clone(), Some(cot_limits));
    assert!(en.contains("Session Recovery"));
    assert!(en.contains("Previous run exited early"));
    assert!(en.contains("Resume All"));
    assert!(en.contains("Dismiss All"));
    assert!(en.contains("Translate Reasoning"));
    assert!(
      !en.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)),
      "leaked CJK in en-US auto-resume / CoT translation UI"
    );

    // When CoT translation is disabled on the server, the translate button must stay hidden.
    let en_no_cot = render_exp(Locale::EnUs, auto_resume, None);
    assert!(!en_no_cot.contains("Translate Reasoning"));
  }

  #[test]
  fn ssr_renders_ssh_exec_host_picker_dialog_with_zero_en_cjk_leak() {
    use crate::i18n::Locale;
    use crate::views::chat::{ExecHostPickerDialog, ExecHostPickerSeed};

    let seed = ExecHostPickerSeed {
      state: dsh_client_rs::ExecHostOptionState {
        hosts: vec![dsh_client_rs::ExecHostOptionHost {
          handle: "ssh-gpu-box".to_string(),
          display_name: "gpu-box".to_string(),
        }],
        selection: Some(dsh_client_rs::ExecHostOptionSelection {
          host: "ssh-gpu-box".to_string(),
          cwd: "/srv/ml".to_string(),
        }),
      },
      selected_handle: Some("ssh-gpu-box".to_string()),
      listing: Some(dsh_client_rs::ExecHostOptionListing {
        path: "/srv/ml".to_string(),
        root: "/".to_string(),
        home: "/home/dev".to_string(),
        crumbs: vec![
          dsh_client_rs::ExecHostOptionDirectory {
            name: "/".to_string(),
            path: "/".to_string(),
            hidden: false,
          },
          dsh_client_rs::ExecHostOptionDirectory {
            name: "srv".to_string(),
            path: "/srv".to_string(),
            hidden: false,
          },
          dsh_client_rs::ExecHostOptionDirectory {
            name: "ml".to_string(),
            path: "/srv/ml".to_string(),
            hidden: false,
          },
        ],
        directories: vec![dsh_client_rs::ExecHostOptionDirectory {
          name: "datasets".to_string(),
          path: "/srv/ml/datasets".to_string(),
          hidden: false,
        }],
        truncated: false,
      }),
    };

    fn render_dialog(loc: Locale, seed: ExecHostPickerSeed) -> String {
      let mut dom = VirtualDom::new_with_props(
        |(target, s): (Locale, ExecHostPickerSeed)| {
          let mut state = AppState::init();
          state.locale.set(target);
          provide_context(state);
          let open = use_signal(|| true);
          rsx! {
            ExecHostPickerDialog {
              open,
              session_id: "sess-1".to_string(),
              state_data: None,
              on_updated: move |_| {},
              initial_seed: Some(s),
            }
          }
        },
        (loc, seed),
      );
      dom.rebuild_in_place();
      dioxus_ssr::render(&dom)
    }

    let zh = render_dialog(Locale::ZhCn, seed.clone());
    assert!(zh.contains("SSH 远程执行主机"));
    assert!(zh.contains("gpu-box"));
    assert!(zh.contains("datasets"));
    assert!(zh.contains("绑定此 SSH 主机"));

    let en = render_dialog(Locale::EnUs, seed);
    assert!(en.contains("Remote SSH Execution Host"));
    assert!(en.contains("gpu-box"));
    assert!(en.contains("datasets"));
    assert!(en.contains("Use SSH Host"));
    assert!(
      !en.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)),
      "leaked CJK in en-US SSH exec host picker dialog"
    );
  }

  #[test]
  fn ssr_renders_timeline_task_tree_and_event_inspector_with_zero_en_cjk_leak() {
    use crate::i18n::Locale;
    use crate::transcript::{
      RawSessionEventRecord, TimelineIntervalReport, TimelineProjectionView, TimelineReportSummary,
      TimelineTaskView, TimelineTreeView,
    };
    use crate::views::chat::TimelineTaskTreeCard;
    use crate::views::workbench::EventInspectorPanel;
    use serde_json::json;

    let timeline = TimelineProjectionView {
      trees: vec![TimelineTreeView {
        id: "tree-1".to_string(),
        title: "Ship Release".to_string(),
        description: "Verify and build".to_string(),
        tasks: vec![
          TimelineTaskView {
            id: "t1".to_string(),
            parent: None,
            title: "Compile release".to_string(),
            description: String::new(),
            status: "done".to_string(),
            done: [2.0, 2.0],
            priority: Some("P0".to_string()),
            note: "All checks green".to_string(),
          },
          TimelineTaskView {
            id: "t2".to_string(),
            parent: Some("t1".to_string()),
            title: "Verify bundle".to_string(),
            description: String::new(),
            status: "active".to_string(),
            done: [1.0, 2.0],
            priority: Some("P1".to_string()),
            note: "Running codesign".to_string(),
          },
        ],
      }],
      active_tree_id: Some("tree-1".to_string()),
      reports: vec![TimelineIntervalReport {
        id: "rep-1".to_string(),
        level: 0,
        start: 1000,
        end: 2000,
        tool_count: 4,
        covered: 4,
        summary: TimelineReportSummary {
          progress: vec!["Completed build".to_string()],
          uncertainties: vec![],
          user_actions: vec!["Review release notes".to_string()],
        },
      }],
      error: None,
    };

    let events = vec![
      RawSessionEventRecord {
        seq: 1,
        time: 1000,
        kind: "turn/start".to_string(),
        summary: "turn 1".to_string(),
        data: json!({ "turn": 1 }),
      },
      RawSessionEventRecord {
        seq: 2,
        time: 1005,
        kind: "tool/call".to_string(),
        summary: "bash".to_string(),
        data: json!({ "name": "bash", "arguments": { "cmd": "cargo test" } }),
      },
    ];

    fn render_tl_and_events(
      loc: Locale,
      tl: TimelineProjectionView,
      evs: Vec<RawSessionEventRecord>,
    ) -> String {
      let mut dom = VirtualDom::new_with_props(
        |(target, timeline_v, raw_evs): (
          Locale,
          TimelineProjectionView,
          Vec<RawSessionEventRecord>,
        )| {
          let mut state = AppState::init();
          state.locale.set(target);
          provide_context(state);
          rsx! {
            TimelineTaskTreeCard { timeline: timeline_v, default_open: true }
            EventInspectorPanel { session_id: "sess-1".to_string(), events: raw_evs }
          }
        },
        (loc, tl, evs),
      );
      dom.rebuild_in_place();
      dioxus_ssr::render(&dom)
    }

    let zh = render_tl_and_events(Locale::ZhCn, timeline.clone(), events.clone());
    assert!(zh.contains("任务时间线"));
    assert!(zh.contains("Ship Release"));
    assert!(zh.contains("1/2 (50%)"));
    assert!(zh.contains("阶段进展报告"));
    assert!(zh.contains("原始事件检查器"));
    assert!(zh.contains("tool/call"));
    assert!(zh.contains("复制 JSON"));

    let en = render_tl_and_events(Locale::EnUs, timeline, events);
    assert!(en.contains("Task Timeline"));
    assert!(en.contains("Stage Reports"));
    assert!(en.contains("Raw Event Inspector"));
    assert!(en.contains("Copy JSON"));
    assert!(
      !en.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)),
      "leaked CJK in en-US timeline / raw event inspector"
    );
  }

  #[test]
  fn ssr_mobile_nav_and_tasks_hub_hide_docker_pty_and_preserve_desktop_pty() {
    use crate::i18n::Locale;
    use crate::platform::ClientFormFactor;
    use crate::views::schedule::ScheduleView;

    // 1) Root App shell bottom nav uses the new 5-tab layout: Chat | Files | Tasks | Nodes | Settings
    let mut app_dom = VirtualDom::new(App);
    app_dom.rebuild_in_place();
    let app_html = dioxus_ssr::render(&app_dom);
    assert!(app_html.contains("data-form-factor=\"desktop\""));
    assert!(app_html.contains(">任务<"), "missing Tasks bottom nav tab");
    assert!(app_html.contains(">节点<"), "missing Nodes bottom nav tab");
    assert!(!app_html.contains("mob-Term"), "legacy mobile Term tab must be removed");

    // 2) Mobile form factor renders unified Tasks hub (Schedules + Background Jobs) and hides Docker PTY
    fn render_mobile_surface(loc: Locale) -> String {
      let mut dom = VirtualDom::new_with_props(
        |target: Locale| {
          let mut state = AppState::init_with_form_factor(ClientFormFactor::Mobile);
          state.locale.set(target);
          if target == Locale::EnUs {
            let mut store = state.hosts.peek().clone();
            for h in &mut store.hosts {
              h.name = "Test Server".to_string();
              h.notes = "Primary node".to_string();
            }
            state.hosts.set(store);
          }
          provide_context(state);
          let open = use_signal(|| true);
          rsx! {
            ScheduleView {}
            RuntimeView {}
            CommandPalette {
              open,
              on_action: move |_| {},
            }
          }
        },
        loc,
      );
      dom.rebuild_in_place();
      dioxus_ssr::render(&dom)
    }

    let mob_zh = render_mobile_surface(Locale::ZhCn);
    assert!(mob_zh.contains("定时任务"), "Mobile Tasks must expose Schedules tab");
    assert!(mob_zh.contains("后台任务"), "Mobile Tasks must expose Background Jobs tab");
    assert!(!mob_zh.contains("外观与主题"), "Mobile Jobs-only view must hide terminal theme bar");
    assert!(!mob_zh.contains("终端与任务"), "Mobile palette must hide interactive Terminal nav");

    let mob_en = render_mobile_surface(Locale::EnUs);
    assert!(mob_en.contains("Tasks"), "Mobile Tasks heading missing in en-US");
    assert!(mob_en.contains("Schedules"), "Mobile Schedules tab missing in en-US");
    assert!(mob_en.contains("Background Jobs"), "Mobile Background Jobs tab missing in en-US");
    assert!(!mob_en.contains("Theme &amp; Font"), "Mobile must hide terminal theme bar in en-US");
    let scrubbed = mob_en
      .replace("简体中文", "")
      .replace("EN / 中", "")
      .replace("中 / EN", "");
    assert!(
      !scrubbed.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)),
      "leaked CJK in en-US Mobile Tasks / Runtime / CommandPalette"
    );

    // 3) Desktop & Web form factors preserve interactive PTY terminals tab
    for ff in [ClientFormFactor::Desktop, ClientFormFactor::Web] {
      let mut dom = VirtualDom::new_with_props(
        |form_factor: ClientFormFactor| {
          let state = AppState::init_with_form_factor(form_factor);
          provide_context(state);
          rsx! { RuntimeView {} }
        },
        ff,
      );
      dom.rebuild_in_place();
      let html = dioxus_ssr::render(&dom);
      assert!(
        html.contains("外观与主题"),
        "{ff:?} RuntimeView must keep interactive terminal theme controls"
      );
    }
  }

  #[tokio::test]
  async fn ssr_mobile_files_diff_workbench_and_settings_slimming() {
    use crate::i18n::Locale;
    use crate::platform::ClientFormFactor;
    use crate::views::git_graph::UnifiedSplitDiffView;
    use crate::views::workbench::{RightWorkbenchPanel, WorkbenchState};
    use dsh_client_rs::{ConnectionConfig, DshClient, GitDiffFile, GitDiffHunk};

    fn sample_diff_files() -> Vec<GitDiffFile> {
      vec![GitDiffFile {
        path: "src/main.rs".to_string(),
        old_path: None,
        status: "M".to_string(),
        additions: 1,
        deletions: 1,
        binary: false,
        hunks: vec![GitDiffHunk {
          header: "@@ -1,2 +1,2 @@".to_string(),
          old_start: 1,
          old_lines: 2,
          new_start: 1,
          new_lines: 2,
          lines: vec!["-let old = 1;".to_string(), "+let next = 2;".to_string()],
        }],
      }]
    }

    fn render_slim_surface(ff: ClientFormFactor, loc: Locale) -> String {
      let cfg = ConnectionConfig::new("http://127.0.0.1:1", Some("test-token".to_string()))
        .expect("valid test connection config");
      let client = DshClient::new(cfg).expect("create test client");
      let client_for_close = client.clone();
      let mut dom = VirtualDom::new_with_props(
        |(form_factor, target, cli): (ClientFormFactor, Locale, DshClient)| {
          let mut state = AppState::init_with_form_factor(form_factor);
          state.locale.set(target);
          state.client.set(Some(cli));
          provide_context(state);
          let mut wb_state = WorkbenchState::default();
          wb_state.open_file("src/a.rs".to_string());
          wb_state.open_file("src/b.rs".to_string());
          let wb = use_signal(|| wb_state);
          rsx! {
            UnifiedSplitDiffView { files: sample_diff_files() }
            RightWorkbenchPanel {
              session_id: "sess-1".to_string(),
              workbench: wb,
              allow_split: true,
            }
            SettingsView {}
          }
        },
        (ff, loc, client),
      );
      dom.rebuild_in_place();
      let html = dioxus_ssr::render(&dom);
      client_for_close.close();
      html
    }

    // Mobile zh-CN: single-column unified diff only, no split diff / split workbench, advanced settings collapsed
    let mob_zh = render_slim_surface(ClientFormFactor::Mobile, Locale::ZhCn);
    assert!(!mob_zh.contains("双栏对比"), "Mobile diff must hide Split Diff toggle");
    assert!(!mob_zh.contains("双分栏"), "Mobile workbench must hide Split Pane toggle");
    assert!(!mob_zh.contains("拖拽可调整标签顺序"), "Mobile workbench must disable tab drag");
    assert!(mob_zh.contains("外观主题"), "Mobile settings must expose Appearance Theme up front");
    assert!(mob_zh.contains("消息发送方式"), "Mobile settings must expose Send Mode up front");
    assert!(mob_zh.contains("通知与机器人"), "Mobile settings must surface Notifications & Bots");
    assert!(
      mob_zh.contains("高级设置（建议桌面端操作）"),
      "Mobile settings must collapse server internals under Advanced Settings"
    );
    assert!(
      !mob_zh.contains("高级 JSON 命名空间"),
      "Mobile settings must keep raw JSON namespace editor collapsed by default"
    );

    // Mobile en-US: zero leaked CJK
    let mob_en = render_slim_surface(ClientFormFactor::Mobile, Locale::EnUs);
    assert!(!mob_en.contains(">Split<"), "Mobile en-US must hide Split Diff / Split Workbench");
    assert!(mob_en.contains("Appearance Theme"));
    assert!(mob_en.contains("Message Send Mode"));
    assert!(
      mob_en.contains("Notifications") && mob_en.contains("Bots"),
      "Mobile en-US must surface Notifications & Bots"
    );
    assert!(mob_en.contains("Advanced Settings (Desktop Recommended)"));
    assert!(!mob_en.contains("JSON Namespaces"));
    let scrubbed = mob_en
      .replace("简体中文", "")
      .replace("EN / 中", "")
      .replace("中 / EN", "");
    assert!(
      !scrubbed.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)),
      "leaked CJK in en-US Mobile Files/Diff/Workbench/Settings"
    );

    // Desktop retains full Split Diff, Split Workbench, and expanded Settings tabs
    let desk_zh = render_slim_surface(ClientFormFactor::Desktop, Locale::ZhCn);
    assert!(desk_zh.contains("双栏对比"), "Desktop diff must preserve Split Diff toggle");
    assert!(desk_zh.contains("双分栏"), "Desktop workbench must preserve Split Pane toggle");
    assert!(desk_zh.contains("高级 JSON 命名空间"), "Desktop settings must show full tabs");
  }

  #[test]
  fn ssr_renders_handoff_banner_qr_dialog_quick_pair_and_deep_link_queue() {
    use crate::app::HandoffTakeoverBanner;
    use crate::i18n::Locale;
    use crate::ios_scene::{push_incoming_deep_link, take_pending_deep_link};
    use crate::views::chat::{HandoffDialogSeed, SessionHandoffDialog};
    use crate::views::hosts::HostsView;
    use dsh_client_rs::{SessionHandoffRecord, build_pairing_deep_link};

    // 1) Deep-link queue preserves FIFO delivery
    push_incoming_deep_link("dsh://pair?server=https://dsh.example.dev&code=pairCode0123456789abcdef".to_string());
    assert_eq!(
      take_pending_deep_link().as_deref(),
      Some("dsh://pair?server=https://dsh.example.dev&code=pairCode0123456789abcdef")
    );

    let handoff = SessionHandoffRecord {
      id: "ho_0123456789abcdef".to_string(),
      session_id: "sess-handoff-42".to_string(),
      title: "Refactor Auth Flow".to_string(),
      node_id: Some("mac-pro".to_string()),
      node_name: Some("My Mac".to_string()),
      source_device: "DSH Desktop".to_string(),
      workspace_path: Some("/workspaces/app".to_string()),
      created_at: "2026-12-19T12:00:00Z".to_string(),
      expires_at: "2026-12-19T12:15:00Z".to_string(),
    };
    let pair_url = build_pairing_deep_link(
      "https://dsh.example.dev",
      "pairCode0123456789abcdef",
      Some(&handoff.id),
    )
    .expect("build pairing url");
    let seed = HandoffDialogSeed {
      handoff: handoff.clone(),
      pairing_url: pair_url.clone(),
      expires_at: "2026-12-19T12:01:00Z".to_string(),
    };

    fn render_handoff_surface(
      loc: Locale,
      ho: SessionHandoffRecord,
      dlg_seed: HandoffDialogSeed,
    ) -> String {
      let mut dom = VirtualDom::new_with_props(
        |(target, h, s): (Locale, SessionHandoffRecord, HandoffDialogSeed)| {
          let mut state = AppState::init();
          state.locale.set(target);
          if target == Locale::EnUs {
            let mut store = state.hosts.peek().clone();
            for host in &mut store.hosts {
              host.name = "Test Server".to_string();
              host.notes = "Primary node".to_string();
            }
            state.hosts.set(store);
          }
          provide_context(state);
          let open = use_signal(|| true);
          rsx! {
            HandoffTakeoverBanner {
              handoff: h.clone(),
              on_take_over: move |_| {},
              on_dismiss: move |_| {},
            }
            SessionHandoffDialog {
              open,
              session_id: h.session_id.clone(),
              session_title: h.title.clone(),
              seed: Some(s),
            }
            HostsView {}
          }
        },
        (loc, ho, dlg_seed),
      );
      dom.rebuild_in_place();
      dioxus_ssr::render(&dom)
    }

    let zh = render_handoff_surface(Locale::ZhCn, handoff.clone(), seed.clone());
    assert!(zh.contains("一键接管"), "missing zh-CN handoff banner CTA");
    assert!(zh.contains("Refactor Auth Flow"), "missing session title in handoff banner");
    assert!(zh.contains("<svg"), "missing pure-Rust SVG QR code");
    assert!(zh.contains("不含永久密钥"), "missing zero-token security badge");
    assert!(zh.contains("配对链接快速接入"), "missing Hosts quick-pair card");

    let en = render_handoff_surface(Locale::EnUs, handoff, seed);
    assert!(en.contains("Take Over"), "missing en-US handoff banner CTA");
    assert!(en.contains("Continue on Mobile"), "missing en-US handoff dialog heading");
    assert!(en.contains("Copy Pairing Link"), "missing en-US copy pairing link button");
    assert!(en.contains("Quick Pair via Link"), "missing en-US Hosts quick-pair card");
    let scrubbed = en
      .replace("简体中文", "")
      .replace("EN / 中", "")
      .replace("中 / EN", "");
    assert!(
      !scrubbed.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)),
      "leaked CJK in en-US Handoff / Pairing UI"
    );
  }

  #[test]
  fn ssr_renders_online_bridge_nodes_and_desktop_rc_controls_in_both_locales() {
    use crate::i18n::Locale;
    use crate::platform::ClientFormFactor;
    use crate::views::hosts::{HostsView, OnlineBridgeNodesCard};
    use dsh_client_rs::BridgeNodeInfo;

    let sample_nodes = vec![BridgeNodeInfo {
      node_id: "mac-studio".to_string(),
      name: "Work Mac".to_string(),
      platform: "darwin".to_string(),
      workspace: Some("/Users/dev/project".to_string()),
      connected_at: "2026-12-19T10:00:00Z".to_string(),
      last_seen_at: "2026-12-19T10:05:00Z".to_string(),
      expires_at: Some("2026-12-19T14:00:00Z".to_string()),
      active_streams: 1,
    }];

    fn render_bridge_surface(
      ff: ClientFormFactor,
      loc: Locale,
      nodes: Vec<BridgeNodeInfo>,
    ) -> String {
      let mut dom = VirtualDom::new_with_props(
        |(form_factor, target, ns): (ClientFormFactor, Locale, Vec<BridgeNodeInfo>)| {
          let mut state = AppState::init_with_form_factor(form_factor);
          state.locale.set(target);
          if target == Locale::EnUs {
            let mut store = state.hosts.peek().clone();
            for host in &mut store.hosts {
              host.name = "Cloud Relay".to_string();
              host.notes = "Primary node".to_string();
            }
            state.hosts.set(store);
          }
          state.snapshot.write().bridge_nodes = ns.clone();
          provide_context(state);
          rsx! {
            OnlineBridgeNodesCard {
              nodes: ns,
              active_bridge: Some(("mac-studio".to_string(), "Work Mac".to_string())),
              on_connect_node: move |_| {},
              on_return_cloud: move |_| {},
            }
            HostsView {}
          }
        },
        (ff, loc, nodes),
      );
      dom.rebuild_in_place();
      dioxus_ssr::render(&dom)
    }

    let desk_zh = render_bridge_surface(ClientFormFactor::Desktop, Locale::ZhCn, sample_nodes.clone());
    assert!(desk_zh.contains("手机远程接管桥接 (/rc)"), "Desktop Hosts must expose /rc bridge controls");
    assert!(desk_zh.contains("开启远程控制"), "Desktop Hosts must show Enable Remote Control CTA");
    assert!(desk_zh.contains("在线远程桌面节点"), "Hosts must list online bridged desktop nodes");
    assert!(desk_zh.contains("Work Mac"), "Missing bridged node name");

    let mob_en = render_bridge_surface(ClientFormFactor::Mobile, Locale::EnUs, sample_nodes);
    assert!(mob_en.contains("Online Bridged Desktop Nodes"));
    assert!(mob_en.contains("Return to Cloud Server"));
    assert!(!mob_en.contains("Local Agent Node"), "Mobile must hide Desktop Local Agent host card");
    let scrubbed = mob_en
      .replace("简体中文", "")
      .replace("EN / 中", "")
      .replace("中 / EN", "");
    assert!(
      !scrubbed.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)),
      "leaked CJK in en-US Mobile Bridge Nodes / Hosts UI"
    );
  }
}
