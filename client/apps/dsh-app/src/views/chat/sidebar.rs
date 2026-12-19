//! Chat left session rail, workspace session list rows, and turn outline / stats drawer.

use dioxus::prelude::*;
use dioxus_shadcn::{
  Badge, BadgeSize, BadgeStyle, BadgeVariant, Button, ButtonSize, ButtonVariant, InputSize,
  Separator, Spinner, SpinnerSize, Status, StatusSize, StatusVariant,
};
use crate::ime_input::Input;
use dsh_client_rs::{
  SessionSearchValue, SessionStatsProjection, SessionSummary, TurnOutlineEntry,
};

use super::find_session;
use crate::i18n::{CopyKey, Locale};
use crate::state::{AppState, BannerKind};
use crate::transcript::{
  format_decode_tps, format_duration_ms, session_display_title, session_worktree_badge,
};

#[component]
pub(super) fn SessionRailContent(
  show_archived: Signal<bool>,
  session_search: Signal<String>,
  search_hits: Signal<Option<SessionSearchValue>>,
  on_open_ws_picker: EventHandler<()>,
  on_create_session: EventHandler<Option<String>>,
  on_select_session: EventHandler<String>,
  on_refresh: EventHandler<()>,
  on_rename_workspace: EventHandler<(String, String)>,
  on_delete_workspace: EventHandler<(String, String, String)>,
) -> Element {
  let state = use_context::<AppState>();
  let locale = (state.locale)();
  let mut searching = use_signal(|| false);
  let snap = state.snapshot.read().clone();
  let active_sid = snap.active_session_id.clone();

  let mut assigned_ids: Vec<String> = Vec::new();
  for ws in &snap.workspaces {
    assigned_ids.extend(ws.session_ids.iter().cloned());
  }

  let current_hits = search_hits.read().clone();
  let snippet_for = |sid: &str| -> Option<String> {
    current_hits.as_ref().and_then(|val| {
      val
        .items
        .iter()
        .find(|item| item.session_id == sid)
        .map(|item| item.snippet.clone())
    })
  };

  let matches_filter = |sid: &str| -> bool {
    let archived = snap.archived_session_ids.iter().any(|a| a == sid);
    if archived && !show_archived() {
      return false;
    }
    if let Some(hits) = current_hits.as_ref() {
      return hits.items.iter().any(|h| h.session_id == sid);
    }
    true
  };

  let mut run_search = move || {
    let q = session_search.read().trim().to_string();
    if q.is_empty() {
      search_hits.set(None);
      return;
    }
    searching.set(true);
    spawn(async move {
      if let Some(client) = state.client.peek().clone() {
        match client.search_sessions(q).await {
          Ok(res) => search_hits.set(Some(res)),
          Err(err) => state.notify(
            BannerKind::Error,
            format!(
              "{}{err}",
              locale.pick("跨会话搜索失败：", "Cross-session search failed: ")
            ),
          ),
        }
      }
      searching.set(false);
    });
  };

  rsx! {
    div { class: "flex flex-col gap-2 border-b border-border p-3 shrink-0",
      div { class: "flex items-center justify-between gap-1.5 min-w-0",
        span { class: "min-w-0 truncate text-xs font-semibold text-foreground",
          if locale == Locale::EnUs { "Workspaces" } else { "工作区与会话" }
        }
        div { class: "flex shrink-0 items-center gap-1",
          Button {
            variant: ButtonVariant::Ghost,
            size: ButtonSize::Xs,
            class: "px-1.5",
            title: locale.t(CopyKey::CommonRefresh),
            "aria-label": locale.t(CopyKey::CommonRefresh),
            onclick: move |_| on_refresh.call(()),
            "↻"
          }
          Button {
            variant: ButtonVariant::Soft,
            size: ButtonSize::Xs,
            class: "px-2 whitespace-nowrap",
            onclick: move |_| on_open_ws_picker.call(()),
            "{locale.t(CopyKey::ChatAddWorkspace)}"
          }
        }
      }

      div {
        class: "flex items-center gap-1 min-w-0",
        onkeydown: move |evt: KeyboardEvent| {
          if evt.key() == Key::Enter {
            evt.prevent_default();
            run_search();
          } else if evt.key() == Key::Escape {
            session_search.set(String::new());
            search_hits.set(None);
          }
        },
        Input {
          size: InputSize::Sm,
          class: "min-w-0 flex-1",
          placeholder: locale.t(CopyKey::ChatSearchPlaceholder),
          value: session_search(),
          on_value_change: move |v: String| {
            if v.trim().is_empty() {
              search_hits.set(None);
            }
            session_search.set(v);
          },
        }
        if current_hits.is_some() {
          Button {
            variant: ButtonVariant::Ghost,
            size: ButtonSize::Xs,
            class: "px-1.5 shrink-0",
            onclick: move |_| {
              session_search.set(String::new());
              search_hits.set(None);
            },
            if locale == Locale::EnUs { "Clear" } else { "清除" }
          }
        }
        Button {
          variant: ButtonVariant::Outline,
          size: ButtonSize::Xs,
          class: "px-2 shrink-0",
          loading: searching(),
          onclick: move |_| run_search(),
          "{locale.t(CopyKey::CommonSearch)}"
        }
      }

      if let Some(hits) = current_hits.as_ref() {
        div { class: "flex items-center justify-between rounded bg-primary/10 px-2 py-1 text-[11px] text-primary",
          span {
            if hits.has_more {
              if locale == Locale::EnUs {
                "Matched {hits.items.len()}+ sessions"
              } else {
                "全文命中 {hits.items.len()}+ 个会话"
              }
            } else if locale == Locale::EnUs {
              "Matched {hits.items.len()} sessions"
            } else {
              "全文命中 {hits.items.len()} 个会话"
            }
          }
        }
      }

      div { class: "flex items-center justify-between gap-2 min-w-0 text-[11px] text-muted-foreground",
        span { class: "min-w-0 truncate",
          if locale == Locale::EnUs {
            "{snap.workspaces.len()} workspaces · {snap.sessions.len()} sessions"
          } else {
            "{snap.workspaces.len()} 工作区 · {snap.sessions.len()} 会话"
          }
        }
        button {
          r#type: "button",
          class: "shrink-0 whitespace-nowrap underline-offset-2 hover:underline text-foreground",
          onclick: move |_| {
            let next = !show_archived();
            show_archived.set(next);
          },
          if show_archived() {
            if locale == Locale::EnUs { "Hide archived" } else { "隐藏归档" }
          } else if locale == Locale::EnUs {
            "Archived ({snap.archived_session_ids.len()})"
          } else {
            "显示归档 ({snap.archived_session_ids.len()})"
          }
        }
      }
    }

    div { class: "flex-1 overflow-y-auto p-2 space-y-3",
      for ws in snap.workspaces.iter() {
        {
          let ws_id = ws.workspace_id.clone();
          let ws_id_rename = ws.workspace_id.clone();
          let ws_title_rename = ws.title.clone();
          let ws_id_del = ws.workspace_id.clone();
          let ws_title_del = ws.title.clone();
          let ws_path_del = ws.path.clone();
          let mut ws_sessions: Vec<SessionSummary> = ws
            .session_ids
            .iter()
            .filter(|id| matches_filter(id))
            .filter_map(|id| find_session(&snap.sessions, id).cloned())
            .collect();
          ws_sessions.sort_by(|a, b| {
            let a_pin = snap.pinned_session_ids.iter().any(|p| p == &a.session_id);
            let b_pin = snap.pinned_session_ids.iter().any(|p| p == &b.session_id);
            b_pin.cmp(&a_pin).then_with(|| b.updated_at.cmp(&a.updated_at))
          });

          rsx! {
            div { key: "{ws.workspace_id}", class: "space-y-1",
              div { class: "group/ws flex items-center justify-between gap-1 px-1.5",
                div { class: "min-w-0",
                  div { class: "truncate text-xs font-semibold text-foreground", "{ws.title}" }
                  div { class: "truncate text-[10px] text-muted-foreground dsh-mono", "{ws.path}" }
                }
                div { class: "flex shrink-0 items-center gap-0.5",
                  button {
                    r#type: "button",
                    title: locale.pick("重命名工作区", "Rename workspace"),
                    "aria-label": locale.pick("重命名工作区", "Rename workspace"),
                    class: "rounded px-1 py-0.5 text-[10px] text-muted-foreground opacity-60 hover:bg-accent hover:text-foreground group-hover/ws:opacity-100",
                    onclick: move |_| {
                      on_rename_workspace.call((ws_id_rename.clone(), ws_title_rename.clone()));
                    },
                    "✎"
                  }
                  button {
                    r#type: "button",
                    title: locale.pick("移除工作区", "Remove workspace"),
                    "aria-label": locale.pick("移除工作区", "Remove workspace"),
                    class: "rounded px-1 py-0.5 text-[10px] text-muted-foreground opacity-60 hover:bg-destructive/15 hover:text-destructive group-hover/ws:opacity-100",
                    onclick: move |_| {
                      on_delete_workspace.call((
                        ws_id_del.clone(),
                        ws_title_del.clone(),
                        ws_path_del.clone(),
                      ));
                    },
                    "✕"
                  }
                  Button {
                    variant: ButtonVariant::Ghost,
                    size: ButtonSize::Xs,
                    class: "whitespace-nowrap shrink-0",
                    onclick: move |_| on_create_session.call(Some(ws_id.clone())),
                    if locale == Locale::EnUs { "+ Session" } else { "+ 会话" }
                  }
                }
              }

              if ws_sessions.is_empty() {
                div { class: "px-2 py-1 text-[11px] text-muted-foreground",
                  if locale == Locale::EnUs { "No active sessions" } else { "暂无活跃会话" }
                }
              } else {
                for s in ws_sessions {
                  {
                    let is_active = active_sid.as_deref() == Some(s.session_id.as_str());
                    let is_pinned = snap.pinned_session_ids.iter().any(|p| p == &s.session_id);
                    let is_archived = snap.archived_session_ids.iter().any(|a| a == &s.session_id);
                    let hit_snippet = snippet_for(&s.session_id);
                    rsx! {
                      SessionListRow {
                        key: "{s.session_id}",
                        session: s,
                        active: is_active,
                        pinned: is_pinned,
                        archived: is_archived,
                        search_snippet: hit_snippet,
                        on_select: on_select_session,
                      }
                    }
                  }
                }
              }
            }
          }
        }
      }

      // Ungrouped sessions not attached to any workspace
      {
        let ungrouped: Vec<SessionSummary> = snap
          .sessions
          .iter()
          .filter(|s| !assigned_ids.iter().any(|a| a == &s.session_id))
          .filter(|s| matches_filter(&s.session_id))
          .cloned()
          .collect();
        if !ungrouped.is_empty() {
          rsx! {
            Separator {}
            div { class: "space-y-1",
              div { class: "flex items-center justify-between px-1.5",
                span { class: "text-xs font-semibold text-muted-foreground",
                  if locale == Locale::EnUs { "Other Sessions" } else { "其他会话" }
                }
                Button {
                  variant: ButtonVariant::Ghost,
                  size: ButtonSize::Xs,
                  class: "whitespace-nowrap shrink-0",
                  onclick: move |_| on_create_session.call(None),
                  if locale == Locale::EnUs { "+ New" } else { "+ 新建" }
                }
              }
              for s in ungrouped {
                {
                  let is_active = active_sid.as_deref() == Some(s.session_id.as_str());
                  let is_pinned = snap.pinned_session_ids.iter().any(|p| p == &s.session_id);
                  let is_archived = snap.archived_session_ids.iter().any(|a| a == &s.session_id);
                  let hit_snippet = snippet_for(&s.session_id);
                  rsx! {
                    SessionListRow {
                      key: "{s.session_id}",
                      session: s,
                      active: is_active,
                      pinned: is_pinned,
                      archived: is_archived,
                      search_snippet: hit_snippet,
                      on_select: on_select_session,
                    }
                  }
                }
              }
            }
          }
        } else {
          rsx! {}
        }
      }
    }
  }
}

#[component]
pub(super) fn SessionListRow(
  session: SessionSummary,
  active: bool,
  pinned: bool,
  archived: bool,
  #[props(default)] search_snippet: Option<String>,
  on_select: EventHandler<String>,
) -> Element {
  let state = use_context::<AppState>();
  let locale = (state.locale)();
  let sid = session.session_id.clone();
  let has_active_schedule = state.snapshot.read().schedules.iter().any(|sch| {
    sch.status == "active"
      && (sch.involved_session_ids.iter().any(|id| id == &sid)
        || sch.target.get("sessionId").and_then(|v| v.as_str()) == Some(sid.as_str()))
  });
  let sid_pin = sid.clone();
  let sid_arch = sid.clone();
  let title = session_display_title(&session);
  let wt_badge = session_worktree_badge(&session);
  let row_cls = if active {
    "group flex flex-col gap-1 rounded-md bg-accent px-2 py-1.5 text-xs text-accent-foreground"
  } else {
    "group flex flex-col gap-1 rounded-md px-2 py-1.5 text-xs text-foreground hover:bg-accent/60 transition-colors"
  };

  rsx! {
    div { class: "{row_cls}",
      div { class: "flex items-center justify-between gap-1",
        button {
          r#type: "button",
          class: "flex min-w-0 flex-1 items-center gap-1.5 text-left",
          onclick: move |_| on_select.call(sid.clone()),
          if session.running {
            Status {
              variant: StatusVariant::Primary,
              size: StatusSize::Sm,
              label: locale.pick("运行中", "Running").to_string(),
            }
          } else if pinned {
            span { class: "text-[11px]", "📌" }
          }
          if has_active_schedule {
            span {
              title: locale.pick("存在活跃的定时任务", "Has active scheduled automation"),
              class: "text-[11px]",
              "⏰"
            }
          }
          span { class: "truncate", "{title}" }
        }
        div { class: "flex shrink-0 items-center gap-0.5 opacity-70 group-hover:opacity-100",
          button {
            r#type: "button",
            title: if pinned {
              locale.pick("取消置顶", "Unpin session")
            } else {
              locale.pick("置顶会话", "Pin session")
            },
            "aria-label": if pinned {
              locale.pick("取消置顶", "Unpin session")
            } else {
              locale.pick("置顶会话", "Pin session")
            },
            class: "rounded px-1 py-0.5 text-[10px] hover:bg-background",
            onclick: move |_| {
              let id = sid_pin.clone();
              spawn(async move {
                if let Some(client) = state.client.peek().clone() {
                  let res = if pinned {
                    client.unpin_session(id).await
                  } else {
                    client.pin_session(id).await
                  };
                  if let Err(err) = res {
                    state.notify(
                      BannerKind::Error,
                      format!("{}{err}", locale.pick("置顶操作失败：", "Pin action failed: ")),
                    );
                  }
                }
              });
            },
            if pinned { "★" } else { "☆" }
          }
          button {
            r#type: "button",
            title: if archived {
              locale.pick("取消归档", "Unarchive session")
            } else {
              locale.pick("归档会话", "Archive session")
            },
            "aria-label": if archived {
              locale.pick("取消归档", "Unarchive session")
            } else {
              locale.pick("归档会话", "Archive session")
            },
            class: "rounded px-1 py-0.5 text-[10px] hover:bg-background",
            onclick: move |_| {
              let id = sid_arch.clone();
              spawn(async move {
                if let Some(client) = state.client.peek().clone() {
                  let res = if archived {
                    client.unarchive_session(id).await
                  } else {
                    client.archive_session(id, Some(false)).await
                  };
                  if let Err(err) = res {
                    state.notify(
                      BannerKind::Error,
                      format!("{}{err}", locale.pick("归档操作失败：", "Archive action failed: ")),
                    );
                  }
                }
              });
            },
            if archived { "↩" } else { "⌫" }
          }
        }
      }
      if let Some(badge) = wt_badge {
        div { class: "flex items-center gap-1 pl-0.5", title: "{badge.path}",
          Badge {
            variant: if badge.active_inside {
              BadgeVariant::Success
            } else {
              BadgeVariant::Secondary
            },
            style: BadgeStyle::Soft,
            size: BadgeSize::Xs,
            class: "max-w-full truncate dsh-mono",
            if badge.active_inside {
              if locale == Locale::EnUs {
                "⎇ {badge.branch} · Isolated"
              } else {
                "⎇ {badge.branch} · 隔离"
              }
            } else {
              "⎇ {badge.branch}"
            }
          }
        }
      }
      if let Some(snippet) = search_snippet.as_deref()
        && !snippet.trim().is_empty()
      {
        div { class: "line-clamp-2 rounded bg-background/60 px-1.5 py-0.5 text-[10px] leading-snug text-muted-foreground",
          "{snippet}"
        }
      }
    }
  }
}


/// Whole-session performance stats (`sessionStats`) & clickable turn outline (`turnOutline`) drawer.
#[component]
pub fn SessionOutlineStatsPanel(
  stats: Option<SessionStatsProjection>,
  outline: Vec<TurnOutlineEntry>,
  loaded_tokens: (u64, u64, u64),
  highlighted_seq: Option<u64>,
  jumping: bool,
  on_close: EventHandler<()>,
  on_jump_seq: EventHandler<u64>,
) -> Element {
  let locale = try_use_context::<AppState>()
    .map(|s| (s.locale)())
    .unwrap_or(Locale::ZhCn);
  let (in_tok, out_tok, cache_tok) = loaded_tokens;
  rsx! {
    div { class: "shrink-0 border-b border-border bg-card/85 px-3 py-2.5 sm:px-6",
      div { class: "mx-auto flex w-full max-w-3xl flex-col gap-2.5",
        div { class: "flex items-center justify-between gap-2",
          div { class: "flex items-center gap-2",
            span { class: "text-xs font-semibold text-foreground",
              if locale == Locale::EnUs { "Turn Outline & Session Stats" } else { "回合大纲与会话统计" }
            }
            if jumping {
              Spinner { size: SpinnerSize::Sm }
            }
          }
          Button {
            variant: ButtonVariant::Ghost,
            size: ButtonSize::Xs,
            class: "whitespace-nowrap shrink-0",
            onclick: move |_| on_close.call(()),
            "{locale.t(CopyKey::WbCollapse)}"
          }
        }

        // Whole-session timings & token metrics
        div { class: "grid grid-cols-2 gap-2 sm:grid-cols-4",
          if let Some(s) = stats.as_ref() {
            {
              let avg_ttft = s
                .ttft_ms
                .checked_div(s.ttft_steps)
                .map(format_duration_ms)
                .unwrap_or_else(|| "-".to_string());
              let tps = format_decode_tps(s.decode_tokens, s.decode_ms)
                .unwrap_or_else(|| "-".to_string());
              rsx! {
                div { class: "rounded-md border border-border bg-background/70 px-2.5 py-1.5",
                  div { class: "text-[10px] text-muted-foreground",
                    if locale == Locale::EnUs { "Turns / Steps" } else { "轮次 / 步骤" }
                  }
                  div { class: "text-xs font-semibold dsh-mono text-foreground",
                    if locale == Locale::EnUs {
                      "{s.turns} turns · {s.steps} steps"
                    } else {
                      "{s.turns} 轮 · {s.steps} 步"
                    }
                  }
                }
                div { class: "rounded-md border border-border bg-background/70 px-2.5 py-1.5",
                  div { class: "text-[10px] text-muted-foreground",
                    if locale == Locale::EnUs { "Model / Tool Time" } else { "模型 / 工具耗时" }
                  }
                  div { class: "text-xs font-semibold dsh-mono text-foreground",
                    "{format_duration_ms(s.llm_ms)} / {format_duration_ms(s.tool_ms)}"
                  }
                }
                div { class: "rounded-md border border-border bg-background/70 px-2.5 py-1.5",
                  div { class: "text-[10px] text-muted-foreground",
                    if locale == Locale::EnUs { "Avg TTFT / Speed" } else { "平均首字 / 生成速率" }
                  }
                  div { class: "text-xs font-semibold dsh-mono text-foreground", "{avg_ttft} · {tps}" }
                }
              }
            }
          } else {
            div { class: "col-span-2 rounded-md border border-border bg-background/70 px-2.5 py-1.5 text-[11px] text-muted-foreground sm:col-span-3",
              if locale == Locale::EnUs {
                "Server stats unavailable yet (updates after first turn)"
              } else {
                "服务端暂无全量统计（首轮完成后自动更新）"
              }
            }
          }
          div { class: "rounded-md border border-border bg-background/70 px-2.5 py-1.5",
            div { class: "text-[10px] text-muted-foreground",
              if locale == Locale::EnUs { "Loaded Tokens (In/Out/Cache)" } else { "已加载 Tokens (入/出/缓存)" }
            }
            div { class: "text-xs font-semibold dsh-mono text-foreground", "{in_tok} / {out_tok} / {cache_tok}" }
          }
        }

        // Clickable Turn Outline List
        if outline.is_empty() {
          div { class: "text-[11px] text-muted-foreground",
            if locale == Locale::EnUs { "No recorded turns in this session yet." } else { "当前会话暂无已记录回合。" }
          }
        } else {
          div { class: "max-h-40 space-y-1 overflow-y-auto pr-1",
            for entry in outline.iter() {
              {
                let seq = entry.seq;
                let active = highlighted_seq == Some(seq);
                let btn_cls = if active {
                  "flex w-full items-start justify-between gap-2 rounded-md border border-primary/50 bg-primary/10 px-2.5 py-1.5 text-left text-xs"
                } else {
                  "flex w-full items-start justify-between gap-2 rounded-md border border-border/70 bg-background/60 px-2.5 py-1.5 text-left text-xs hover:bg-accent/60 transition-colors"
                };
                let prompt_text = if entry.prompt.trim().is_empty() {
                  locale.pick("（无文本指令）", "(No text prompt)")
                } else {
                  entry.prompt.as_str()
                };
                rsx! {
                  button {
                    key: "{entry.turn}:{seq}",
                    r#type: "button",
                    class: "{btn_cls}",
                    onclick: move |_| on_jump_seq.call(seq),
                    div { class: "min-w-0 flex-1 space-y-0.5",
                      div { class: "flex items-center gap-1.5",
                        Badge { variant: BadgeVariant::Secondary, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                          "#{entry.turn}"
                        }
                        span { class: "truncate font-medium text-foreground", "{prompt_text}" }
                      }
                      if !entry.response.trim().is_empty() {
                        div { class: "truncate text-[11px] text-muted-foreground", "{entry.response}" }
                      }
                    }
                    span { class: "shrink-0 dsh-mono text-[10px] text-muted-foreground", "seq {seq}" }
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
