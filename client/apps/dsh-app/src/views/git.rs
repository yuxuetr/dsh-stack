//! Git Branch Graph, Commit Detail, and Working-Tree / Commit Diff Explorer (`/api/git/*`).

use dioxus::prelude::*;
use dioxus_shadcn::{
  Alert, AlertDescription, AlertStyle, AlertVariant, Badge, BadgeSize, BadgeStyle, BadgeVariant,
  Button, ButtonSize, ButtonVariant, InputSize, NativeSelect, NativeSelectOption,
  NativeSelectSize, Spinner, SpinnerSize,
};
use crate::ime_input::Input;
use dsh_client_rs::{
  GitBranchesResponse, GitCommitDetailResponse, GitCommitRefBadge, GitDiffFile, GitDiffQuery,
  GitDiffResponse, GitDiffScope, GitGraphQuery, GitGraphResponse, GitStatusResponse,
};

use crate::clipboard;
use crate::i18n::{CopyKey, Locale};
use crate::local_fs::{
  local_git_branches, local_git_checkout_branch, local_git_commit, local_git_diff, local_git_fetch,
  local_git_graph, local_git_pull_ff_only, local_git_stage_all, local_git_stage_paths,
  local_git_status, local_git_unstage_all, local_git_unstage_paths,
};
use crate::state::{AppState, BannerKind, NavSection};
use crate::views::git_graph::{CommitGraphCell, UnifiedSplitDiffView, compute_graph_layout};

const GRAPH_PAGE_SIZE: u32 = 60;
const MAX_CHAT_DIFF_CHARS: usize = 3600;

/// Selected inspection target in the right-hand detail pane of [`GitExplorerPanel`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitSelection {
  WorkingTree { scope: GitDiffScope },
  Commit { sha: String },
}

/// Optional deterministic seed state for offline SSR tests.
#[derive(Debug, Clone, PartialEq)]
pub struct GitExplorerSeed {
  pub status: GitStatusResponse,
  pub branches: GitBranchesResponse,
  pub graph: GitGraphResponse,
  pub commit_detail: Option<GitCommitDetailResponse>,
  pub diff: Option<GitDiffResponse>,
}

/// Format Unix epoch timestamp (seconds) into a compact UTC-ish ISO date string without external crates.
pub fn format_git_timestamp(secs: i64) -> String {
  if secs <= 0 {
    return "-".to_string();
  }
  let days = secs.div_euclid(86_400);
  let rem = secs.rem_euclid(86_400);
  let hour = rem / 3600;
  let minute = (rem % 3600) / 60;
  // Howard Hinnant civil-from-days algorithm (exact Gregorian calendar).
  let z = days + 719_468;
  let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
  let doe = z - era * 146_097;
  let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
  let y = yoe + era * 400;
  let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
  let mp = (5 * doy + 2) / 153;
  let d = doy - (153 * mp + 2) / 5 + 1;
  let m = if mp < 10 { mp + 3 } else { mp - 9 };
  let year = if m <= 2 { y + 1 } else { y };
  format!("{year:04}-{m:02}-{d:02} {hour:02}:{minute:02}")
}

/// Format a concise commit reference block for insertion into the active Agent chat draft.
pub fn format_commit_chat_citation(detail: &GitCommitDetailResponse, locale: Locale) -> String {
  let c = &detail.commit;
  let mut out = if locale == Locale::EnUs {
    format!(
      "Please inspect Git commit `{}` ({}) by {}:\n",
      c.short_oid, c.subject, c.author_name
    )
  } else {
    format!(
      "请查看 Git 提交 `{}`（{}，作者：{}）：\n",
      c.short_oid, c.subject, c.author_name
    )
  };
  if !detail.files.is_empty() {
    let header = locale.pick("变更文件：\n", "Changed files:\n");
    out.push_str(header);
    for f in detail.files.iter().take(20) {
      out.push_str(&format!(
        "- [{}] `{}` (+{}/-{})\n",
        f.status, f.path, f.additions, f.deletions
      ));
    }
    if detail.files.len() > 20 {
      out.push_str(&format!("... (+{} more)\n", detail.files.len() - 20));
    }
  }
  out
}

/// Format one file's unified diff hunks into a bounded Markdown diff fence for Agent review.
pub fn format_file_diff_chat_citation(file: &GitDiffFile, locale: Locale) -> String {
  let mut patch = String::new();
  for hunk in &file.hunks {
    patch.push_str(&hunk.header);
    patch.push('\n');
    for line in &hunk.lines {
      if patch.len() + line.len() + 2 > MAX_CHAT_DIFF_CHARS {
        patch.push_str("... (truncated)\n");
        break;
      }
      patch.push_str(line);
      patch.push('\n');
    }
    if patch.len() >= MAX_CHAT_DIFF_CHARS {
      break;
    }
  }
  let intro = if locale == Locale::EnUs {
    format!("Please review the diff for `{}`:\n", file.path)
  } else {
    format!("请帮我审阅 `{}` 的改动 Diff：\n", file.path)
  };
  format!("{intro}```diff\n{patch}```\n")
}

/// Build a bounded prompt asking the AI Agent to draft a Conventional Commit message
/// from the current local repository diff.
pub fn format_commit_message_prompt(
  branch: Option<&str>,
  files: &[GitDiffFile],
  locale: Locale,
) -> String {
  let mut patch = String::new();
  for file in files {
    let header = format!("--- {} ({}, +{}/-{})\n", file.path, file.status, file.additions, file.deletions);
    if patch.len() + header.len() > MAX_CHAT_DIFF_CHARS {
      patch.push_str("... (truncated)\n");
      break;
    }
    patch.push_str(&header);
    for hunk in &file.hunks {
      if patch.len() + hunk.header.len() + 2 > MAX_CHAT_DIFF_CHARS {
        patch.push_str("... (truncated)\n");
        break;
      }
      patch.push_str(&hunk.header);
      patch.push('\n');
      for line in &hunk.lines {
        if patch.len() + line.len() + 2 > MAX_CHAT_DIFF_CHARS {
          patch.push_str("... (truncated)\n");
          break;
        }
        patch.push_str(line);
        patch.push('\n');
      }
    }
  }
  let br_label = branch.unwrap_or("HEAD");
  if locale == Locale::EnUs {
    format!(
      "Based on the following Git diff on branch `{br_label}`, write a concise Conventional Commit message (English imperative subject <= 72 chars + bullet summary):\n```diff\n{patch}```\n"
    )
  } else {
    format!(
      "请根据当前分支 `{br_label}` 的以下 Git Diff，帮我生成规范的 Conventional Commit 提交信息（一行英文祈使句标题 <= 72 字符 + 空行 + 中文 `- ` 改动要点列表）：\n```diff\n{patch}```\n"
    )
  }
}

fn ref_badge_variant(badge: &GitCommitRefBadge) -> BadgeVariant {
  if badge.is_head {
    BadgeVariant::Default
  } else {
    match badge.kind.as_str() {
      "local" => BadgeVariant::Info,
      "tag" => BadgeVariant::Warning,
      "remote" => BadgeVariant::Secondary,
      _ => BadgeVariant::Outline,
    }
  }
}

/// Complete Git branch graph, commit detail, and Unified/Split diff explorer.
/// Supports both remote server repositories (`/api/git/*`) and direct Desktop local repos (`local_mode`).
#[component]
pub fn GitExplorerPanel(
  session_id: String,
  repo_path: String,
  #[props(default)] local_mode: bool,
  #[props(default)] initial_seed: Option<GitExplorerSeed>,
) -> Element {
  let state = try_use_context::<AppState>();
  let locale = state.map(|s| (s.locale)()).unwrap_or(Locale::ZhCn);
  let is_en = locale == Locale::EnUs;

  let has_seed = initial_seed.is_some();
  let seed_status = initial_seed.as_ref().map(|s| s.status.clone());
  let seed_branches = initial_seed.as_ref().map(|s| s.branches.clone());
  let seed_commits = initial_seed
    .as_ref()
    .map(|s| s.graph.commits.clone())
    .unwrap_or_default();
  let seed_head_oid = initial_seed.as_ref().and_then(|s| s.graph.head_oid.clone());
  let seed_has_more = initial_seed.as_ref().is_some_and(|s| s.graph.has_more);
  let seed_is_repo = initial_seed
    .as_ref()
    .map(|s| s.graph.is_git_repo)
    .unwrap_or(true);
  let seed_detail = initial_seed.as_ref().and_then(|s| s.commit_detail.clone());
  let seed_diff = initial_seed.as_ref().and_then(|s| s.diff.clone());
  let seed_selection = seed_detail.as_ref().map(|d| GitSelection::Commit {
    sha: d.commit.oid.clone(),
  });

  let mut status = use_signal(move || seed_status);
  let mut branches = use_signal(move || seed_branches);
  let mut commits = use_signal(move || seed_commits);
  let mut head_oid = use_signal(move || seed_head_oid);
  let mut has_more = use_signal(move || seed_has_more);
  let mut is_git_repo = use_signal(move || seed_is_repo);

  let mut selected_branch = use_signal(String::new);
  let mut search_input = use_signal(String::new);
  let mut active_search = use_signal(String::new);
  let mut reload_tick = use_signal(|| 0u64);
  let mut loading = use_signal(move || !has_seed);
  let mut loading_more = use_signal(|| false);
  let mut error_msg = use_signal(|| None::<String>);

  let mut selection = use_signal(move || seed_selection);
  let mut selected_file_filter = use_signal(|| None::<String>);
  let mut commit_detail = use_signal(move || seed_detail);
  let mut diff_data = use_signal(move || seed_diff);
  let mut loading_detail = use_signal(|| false);
  let mut detail_error = use_signal(|| None::<String>);
  let git_action_busy = use_signal(|| false);

  // Fetch status, branches, and first page of commit graph whenever path/branch/search/tick changes.
  let path_for_load = repo_path.clone();
  use_effect(use_reactive(
    (&path_for_load, &local_mode, &selected_branch, &active_search, &reload_tick),
    move |(path, is_local, branch_sig, search_sig, tick_sig)| {
      let tick = tick_sig();
      let branch_val = branch_sig();
      let search_val = search_sig();
      if has_seed && tick == 0 && branch_val.is_empty() && search_val.is_empty() {
        loading.set(false);
        return;
      }
      loading.set(true);
      error_msg.set(None);
      spawn(async move {
        let loc = state.map(|s| *s.locale.peek()).unwrap_or(Locale::ZhCn);
        let graph_query = GitGraphQuery {
          path: path.clone(),
          branch: (!branch_val.is_empty()).then_some(branch_val),
          limit: Some(GRAPH_PAGE_SIZE),
          skip: Some(0),
          search: (!search_val.is_empty()).then_some(search_val),
        };

        let (st_res, br_res, gr_res) = if is_local {
          #[cfg(not(target_arch = "wasm32"))]
          {
            let (tx, rx) = tokio::sync::oneshot::channel();
            let p_c = path.clone();
            let gq_c = graph_query.clone();
            let _ = std::thread::Builder::new()
              .name("dsh-local-git-load".to_string())
              .spawn(move || {
                let st = local_git_status(&p_c);
                let br = local_git_branches(&p_c);
                let gr = local_git_graph(&gq_c);
                let _ = tx.send((st, br, gr));
              });
            rx.await.unwrap_or_else(|_| {
              let msg = "Local git worker cancelled".to_string();
              (Err(msg.clone()), Err(msg.clone()), Err(msg))
            })
          }
          #[cfg(target_arch = "wasm32")]
          {
            (
              local_git_status(&path),
              local_git_branches(&path),
              local_git_graph(&graph_query),
            )
          }
        } else {
          let Some(client) = state.and_then(|s| s.client.peek().clone()) else {
            loading.set(false);
            return;
          };
          (
            client.git_status(&path).await.map_err(|e| e.to_string()),
            client.git_branches(&path).await.map_err(|e| e.to_string()),
            client.git_graph(&graph_query).await.map_err(|e| e.to_string()),
          )
        };

        match st_res {
          Ok(st) => {
            is_git_repo.set(st.is_git_repo);
            status.set(Some(st));
          }
          Err(err) => {
            error_msg.set(Some(format!(
              "{}{err}",
              loc.pick("读取 Git 状态失败：", "Failed to load Git status: ")
            )));
          }
        }

        if let Ok(br) = br_res {
          branches.set(Some(br));
        }

        match gr_res {
          Ok(gr) => {
            is_git_repo.set(gr.is_git_repo);
            head_oid.set(gr.head_oid);
            has_more.set(gr.has_more);
            let first_oid = gr.commits.first().map(|c| c.oid.clone());
            commits.set(gr.commits);
            if selection.peek().is_none()
              && let Some(oid) = first_oid
            {
              selection.set(Some(GitSelection::Commit { sha: oid }));
            }
          }
          Err(err) => {
            error_msg.set(Some(format!(
              "{}{err}",
              loc.pick("读取 Git 提交图失败：", "Failed to load Git commit graph: ")
            )));
          }
        }
        loading.set(false);
      });
    },
  ));

  // Fetch commit metadata + diff whenever selection or file filter changes.
  let path_for_detail = repo_path.clone();
  use_effect(use_reactive(
    (&path_for_detail, &local_mode, &selection, &selected_file_filter, &reload_tick),
    move |(path, is_local, sel_sig, file_sig, tick_sig)| {
      let sel = sel_sig();
      let file_filter = file_sig();
      let tick = tick_sig();
      if has_seed && tick == 0 && file_filter.is_none() {
        return;
      }
      let Some(target) = sel else {
        commit_detail.set(None);
        diff_data.set(None);
        detail_error.set(None);
        return;
      };
      loading_detail.set(true);
      detail_error.set(None);
      spawn(async move {
        let loc = state.map(|s| *s.locale.peek()).unwrap_or(Locale::ZhCn);
        match target {
          GitSelection::Commit { sha } => {
            let diff_query = GitDiffQuery {
              path: path.clone(),
              scope: GitDiffScope::Commit,
              sha: Some(sha.clone()),
              file: file_filter,
              context: Some(3),
            };
            let (detail_res, diff_res) = if is_local {
              #[cfg(not(target_arch = "wasm32"))]
              {
                let (tx, rx) = tokio::sync::oneshot::channel();
                let p_c = path.clone();
                let sha_c = sha.clone();
                let dq_c = diff_query.clone();
                let _ = std::thread::Builder::new()
                  .name("dsh-local-git-commit".to_string())
                  .spawn(move || {
                    let det = local_git_commit(&p_c, &sha_c);
                    let df = local_git_diff(&dq_c);
                    let _ = tx.send((det, df));
                  });
                rx.await.unwrap_or_else(|_| {
                  let msg = "Local git detail worker cancelled".to_string();
                  (Err(msg.clone()), Err(msg))
                })
              }
              #[cfg(target_arch = "wasm32")]
              {
                (local_git_commit(&path, &sha), local_git_diff(&diff_query))
              }
            } else {
              let Some(client) = state.and_then(|s| s.client.peek().clone()) else {
                loading_detail.set(false);
                return;
              };
              (
                client.git_commit(&path, &sha).await.map_err(|e| e.to_string()),
                client.git_diff(&diff_query).await.map_err(|e| e.to_string()),
              )
            };
            match detail_res {
              Ok(d) => commit_detail.set(Some(d)),
              Err(err) => {
                commit_detail.set(None);
                detail_error.set(Some(format!(
                  "{}{err}",
                  loc.pick("读取提交详情失败：", "Failed to load commit details: ")
                )));
              }
            }
            match diff_res {
              Ok(df) => diff_data.set(Some(df)),
              Err(err) => {
                diff_data.set(None);
                detail_error.set(Some(format!(
                  "{}{err}",
                  loc.pick("读取提交 Diff 失败：", "Failed to load commit diff: ")
                )));
              }
            }
          }
          GitSelection::WorkingTree { scope } => {
            commit_detail.set(None);
            let diff_query = GitDiffQuery {
              path: path.clone(),
              scope,
              sha: None,
              file: file_filter,
              context: Some(3),
            };
            let diff_res = if is_local {
              #[cfg(not(target_arch = "wasm32"))]
              {
                let (tx, rx) = tokio::sync::oneshot::channel();
                let dq_c = diff_query.clone();
                let _ = std::thread::Builder::new()
                  .name("dsh-local-git-diff".to_string())
                  .spawn(move || {
                    let _ = tx.send(local_git_diff(&dq_c));
                  });
                rx.await
                  .unwrap_or_else(|_| Err("Local git diff worker cancelled".to_string()))
              }
              #[cfg(target_arch = "wasm32")]
              {
                local_git_diff(&diff_query)
              }
            } else {
              let Some(client) = state.and_then(|s| s.client.peek().clone()) else {
                loading_detail.set(false);
                return;
              };
              client.git_diff(&diff_query).await.map_err(|e| e.to_string())
            };
            match diff_res {
              Ok(df) => diff_data.set(Some(df)),
              Err(err) => {
                diff_data.set(None);
                detail_error.set(Some(format!(
                  "{}{err}",
                  loc.pick("读取工作区 Diff 失败：", "Failed to load working-tree diff: ")
                )));
              }
            }
          }
        }
        loading_detail.set(false);
      });
    },
  ));

  let status_now = status.read().clone();
  let branches_now = branches.read().clone();
  let commits_now = commits.read().clone();
  let head_now = head_oid.read().clone();
  let graph_rows = compute_graph_layout(&commits_now, head_now.as_deref());
  let dirty_total = status_now
    .as_ref()
    .map(|s| s.staged.len() + s.unstaged.len() + s.untracked.len())
    .unwrap_or(0);

  let insert_text_to_chat = move |sid: String, snippet: String, label_zh: &'static str, label_en: &'static str| {
    if let Some(state) = state {
      let loc = *state.locale.peek();
      let target_sid = if !sid.trim().is_empty() {
        Some(sid)
      } else {
        state.snapshot.peek().active_session_id.clone()
      };
      if state.client.peek().is_none() {
        let clip_text = snippet.clone();
        spawn(async move {
          if clipboard::copy_text(clip_text).await.is_ok() {
            state.notify(
              BannerKind::Info,
              loc.pick(
                "未连接远端 AI 会话，已复制 Git 摘要到剪贴板",
                "Not connected to remote AI session; copied Git snippet to clipboard",
              ),
            );
          }
        });
        return;
      }
      let existing = state.peek_draft_for_session(target_sid.as_deref());
      let next = if existing.trim().is_empty() {
        snippet
      } else {
        format!("{existing}\n\n{snippet}")
      };
      state.set_draft_for_session(target_sid.as_deref(), next);
      let mut nav = state.nav;
      nav.set(NavSection::Chat);
      state.notify(BannerKind::Info, loc.pick(label_zh, label_en));
    }
  };

  if !loading() && !is_git_repo() {
    return rsx! {
      div { class: "flex h-full flex-col items-center justify-center gap-3 rounded-md border border-dashed border-border bg-card p-8 text-center",
        div { class: "text-sm font-semibold text-foreground",
          {locale.pick("当前工作区目录不是 Git 仓库", "Current workspace directory is not a Git repository")}
        }
        div { class: "max-w-md text-xs text-muted-foreground dsh-mono break-all",
          "{repo_path}"
        }
        Button {
          variant: ButtonVariant::Outline,
          size: ButtonSize::Xs,
          onclick: move |_| {
            let next = reload_tick.peek().wrapping_add(1);
            reload_tick.set(next);
          },
          "{locale.t(CopyKey::CommonRefresh)}"
        }
      }
    };
  }

  let path_for_more = repo_path.clone();
  let path_for_checkout = repo_path.clone();
  let path_for_fetch = repo_path.clone();
  let path_for_pull = repo_path.clone();
  let path_for_wt_ops = repo_path.clone();
  let sid_commit_cite = session_id.clone();
  let sid_diff_cite = session_id.clone();

  let run_local_git_op = move |op_name_zh: &'static str,
                               op_name_en: &'static str,
                               work: Box<dyn FnOnce() -> Result<String, String> + Send>| {
    let mut busy_sig = git_action_busy;
    let mut err_sig = error_msg;
    let mut tick_sig = reload_tick;
    if *busy_sig.peek() {
      return;
    }
    busy_sig.set(true);
    err_sig.set(None);
    spawn(async move {
      let loc = state.map(|s| *s.locale.peek()).unwrap_or(Locale::ZhCn);
      let res = {
        #[cfg(not(target_arch = "wasm32"))]
        {
          let (tx, rx) = tokio::sync::oneshot::channel();
          let _ = std::thread::Builder::new()
            .name("dsh-local-git-op".to_string())
            .spawn(move || {
              let _ = tx.send(work());
            });
          rx.await
            .unwrap_or_else(|_| Err("Local Git action cancelled".to_string()))
        }
        #[cfg(target_arch = "wasm32")]
        {
          work()
        }
      };
      match res {
        Ok(detail_msg) => {
          let next = tick_sig.peek().wrapping_add(1);
          tick_sig.set(next);
          if let Some(st) = state {
            let base = loc.pick(op_name_zh, op_name_en);
            let trimmed = detail_msg.trim();
            let msg = if trimmed.is_empty() {
              base.to_string()
            } else {
              let first_line = trimmed.lines().next().unwrap_or(trimmed);
              format!("{base}: {first_line}")
            };
            st.notify(BannerKind::Success, msg);
          }
        }
        Err(err) => {
          err_sig.set(Some(err));
        }
      }
      busy_sig.set(false);
    });
  };

  rsx! {
    div { class: "flex h-full min-h-0 flex-col gap-3 overflow-hidden",
      // Top filter & repository status toolbar
      div { class: "flex flex-wrap items-center justify-between gap-2 rounded-md border border-border bg-card px-3 py-2 shrink-0",
        div { class: "flex flex-wrap items-center gap-2 text-xs",
          if let Some(st) = &status_now {
            Badge { variant: BadgeVariant::Default, style: BadgeStyle::Soft, size: BadgeSize::Xs,
              if st.detached {
                {locale.pick("游离 HEAD", "Detached HEAD")}
              } else {
                {st.branch.clone().unwrap_or_else(|| "HEAD".to_string())}
              }
            }
            if st.ahead > 0 || st.behind > 0 {
              Badge { variant: BadgeVariant::Outline, style: BadgeStyle::Outline, size: BadgeSize::Xs,
                "↑{st.ahead} ↓{st.behind}"
              }
            }
            if st.clean {
              Badge { variant: BadgeVariant::Success, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                {locale.pick("工作区干净", "Clean")}
              }
            } else {
              Badge { variant: BadgeVariant::Warning, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                if is_en { "{dirty_total} uncommitted" } else { "未提交 {dirty_total}" }
              }
            }
          }
          span { class: "hidden sm:inline truncate max-w-[260px] text-[11px] text-muted-foreground dsh-mono",
            "{repo_path}"
          }
        }

        div { class: "flex flex-wrap items-center gap-1.5",
          div { class: "w-44",
            NativeSelect {
              size: NativeSelectSize::Sm,
              "aria-label": locale.pick("按分支筛选提交图", "Filter commit graph by branch"),
              on_value_change: move |val: String| {
                selected_branch.set(val);
              },
              NativeSelectOption {
                value: "".to_string(),
                selected: selected_branch().is_empty(),
                {locale.pick("全部分支 (--all)", "All branches (--all)")}
              }
              if let Some(br) = &branches_now {
                for b in br.locals.iter() {
                  NativeSelectOption {
                    key: "loc-{b.name}",
                    value: b.name.clone(),
                    selected: selected_branch() == b.name,
                    if b.is_current { "* {b.name}" } else { "{b.name}" }
                  }
                }
                for r in br.remotes.iter() {
                  NativeSelectOption {
                    key: "rem-{r.name}",
                    value: r.name.clone(),
                    selected: selected_branch() == r.name,
                    "origin: {r.name}"
                  }
                }
                for t in br.tags.iter() {
                  NativeSelectOption {
                    key: "tag-{t.name}",
                    value: t.name.clone(),
                    selected: selected_branch() == t.name,
                    "tag: {t.name}"
                  }
                }
              }
            }
          }

          div { class: "flex items-center gap-1",
            Input {
              size: InputSize::Sm,
              class: "w-40 sm:w-48",
              placeholder: locale.pick("搜索提交信息...", "Search commits..."),
              value: search_input(),
              on_value_change: move |v: String| {
                if v.trim().is_empty() && !active_search.peek().is_empty() {
                  active_search.set(String::new());
                }
                search_input.set(v);
              },
            }
            Button {
              variant: ButtonVariant::Secondary,
              size: ButtonSize::Xs,
              onclick: move |_| {
                active_search.set(search_input.read().trim().to_string());
              },
              "{locale.t(CopyKey::CommonSearch)}"
            }
          }

          Button {
            variant: ButtonVariant::Outline,
            size: ButtonSize::Xs,
            loading: loading(),
            onclick: move |_| {
              let next = reload_tick.peek().wrapping_add(1);
              reload_tick.set(next);
            },
            "{locale.t(CopyKey::CommonRefresh)}"
          }
          if local_mode {
            if let Some(br) = &branches_now
              && br.locals.len() > 1
            {
              div { class: "w-36",
                NativeSelect {
                  size: NativeSelectSize::Sm,
                  disabled: git_action_busy(),
                  "aria-label": locale.pick("切换本地分支", "Switch local branch"),
                  on_value_change: move |target_branch: String| {
                    if target_branch.is_empty() {
                      return;
                    }
                    let rp = path_for_checkout.clone();
                    let tb = target_branch.clone();
                    run_local_git_op(
                      "已切换本地分支",
                      "Switched local branch",
                      Box::new(move || {
                        local_git_checkout_branch(&rp, &tb)?;
                        Ok(tb)
                      }),
                    );
                  },
                  for b in br.locals.iter() {
                    NativeSelectOption {
                      key: "sw-{b.name}",
                      value: b.name.clone(),
                      selected: b.is_current,
                      if b.is_current { "⎇ {b.name}" } else { "{b.name}" }
                    }
                  }
                }
              }
            }
            Button {
              variant: ButtonVariant::Outline,
              size: ButtonSize::Xs,
              class: "whitespace-nowrap shrink-0",
              disabled: git_action_busy(),
              onclick: move |_| {
                let rp = path_for_fetch.clone();
                run_local_git_op(
                  "Fetch 完成",
                  "Fetch complete",
                  Box::new(move || local_git_fetch(&rp)),
                );
              },
              "Fetch"
            }
            Button {
              variant: ButtonVariant::Outline,
              size: ButtonSize::Xs,
              class: "whitespace-nowrap shrink-0",
              disabled: git_action_busy(),
              title: locale.pick("仅快进拉取 (git pull --ff-only)", "Fast-forward pull (git pull --ff-only)"),
              onclick: move |_| {
                let rp = path_for_pull.clone();
                run_local_git_op(
                  "Pull (ff-only) 完成",
                  "Pull (ff-only) complete",
                  Box::new(move || local_git_pull_ff_only(&rp)),
                );
              },
              "Pull"
            }
          }
        }
      }

      if let Some(err) = error_msg.read().clone() {
        Alert { variant: AlertVariant::Destructive, style: AlertStyle::Soft, class: "p-2.5 shrink-0",
          AlertDescription { class: "text-xs break-all", "{err}" }
        }
      }

      // Main master-detail grid: Left = SVG Branch Graph + Commits, Right = Commit/Working Tree Detail & Diff
      div { class: "grid min-h-0 flex-1 grid-cols-1 gap-4 lg:grid-cols-12 overflow-hidden",
        // Left: Commit Graph List
        div { class: "flex min-h-0 flex-col overflow-hidden rounded-md border border-border bg-card lg:col-span-5",
          div { class: "flex items-center justify-between border-b border-border bg-muted/30 px-3 py-1.5 text-[11px] font-medium text-muted-foreground shrink-0",
            span { {locale.pick("分支拓扑与提交历史", "Branch Graph & Commits")} }
            span { class: "dsh-mono",
              if is_en { "{commits_now.len()} shown" } else { "已显示 {commits_now.len()} 条" }
            }
          }

          div { class: "min-h-0 flex-1 overflow-y-auto",
            // Working Tree entry pinned above HEAD when dirty
            if dirty_total > 0 {
              {
                let is_wt_selected = matches!(selection(), Some(GitSelection::WorkingTree { .. }));
                let wt_cls = if is_wt_selected {
                  "flex w-full items-center justify-between gap-2 border-b border-border bg-accent px-3 py-2 text-left text-xs text-accent-foreground"
                } else {
                  "flex w-full items-center justify-between gap-2 border-b border-border bg-amber-500/8 px-3 py-2 text-left text-xs hover:bg-accent/60 transition-colors"
                };
                let default_scope = if status_now.as_ref().is_some_and(|s| !s.unstaged.is_empty()) {
                  GitDiffScope::Unstaged
                } else {
                  GitDiffScope::Staged
                };
                rsx! {
                  button {
                    r#type: "button",
                    class: "{wt_cls}",
                    onclick: move |_| {
                      selected_file_filter.set(None);
                      selection.set(Some(GitSelection::WorkingTree { scope: default_scope }));
                    },
                    div { class: "flex min-w-0 items-center gap-2",
                      span { class: "inline-block h-2.5 w-2.5 shrink-0 rounded-full border-2 border-amber-500 bg-background" }
                      span { class: "truncate font-semibold text-foreground",
                        {locale.pick("工作区未提交变更", "Uncommitted Working Tree Changes")}
                      }
                    }
                    Badge { variant: BadgeVariant::Warning, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                      "{dirty_total}"
                    }
                  }
                }
              }
            }

            if loading() && commits_now.is_empty() {
              div { class: "flex items-center justify-center gap-2 py-12 text-xs text-muted-foreground",
                Spinner { size: SpinnerSize::Sm }
                span { {locale.pick("正在加载 Git 提交图...", "Loading Git commit graph...")} }
              }
            } else if commits_now.is_empty() {
              div { class: "p-8 text-center text-xs text-muted-foreground",
                {locale.pick("暂无匹配的提交记录。", "No matching commits found.")}
              }
            } else {
              for (commit, row_layout) in commits_now.iter().zip(graph_rows.into_iter()) {
                {
                  let oid = commit.oid.clone();
                  let is_selected = matches!(
                    selection(),
                    Some(GitSelection::Commit { ref sha }) if sha == &commit.oid
                  );
                  let row_cls = if is_selected {
                    "flex w-full items-center gap-2 border-b border-border/40 bg-accent px-2 text-left text-xs text-accent-foreground"
                  } else {
                    "flex w-full items-center gap-2 border-b border-border/40 px-2 text-left text-xs hover:bg-accent/50 transition-colors"
                  };
                  rsx! {
                    button {
                      key: "{commit.oid}",
                      r#type: "button",
                      class: "{row_cls}",
                      onclick: move |_| {
                        selected_file_filter.set(None);
                        selection.set(Some(GitSelection::Commit { sha: oid.clone() }));
                      },
                      CommitGraphCell { layout: row_layout }
                      div { class: "min-w-0 flex-1 py-1",
                        div { class: "flex items-center gap-1.5 overflow-hidden",
                          for r in commit.refs.iter().take(3) {
                            Badge {
                              key: "{r.kind}:{r.name}",
                              variant: ref_badge_variant(r),
                              style: BadgeStyle::Soft,
                              size: BadgeSize::Xs,
                              class: "shrink-0 max-w-[120px] truncate",
                              "{r.name}"
                            }
                          }
                          span { class: "truncate font-medium text-foreground",
                            "{commit.subject}"
                          }
                        }
                        div { class: "flex items-center gap-2 text-[10px] text-muted-foreground",
                          span { class: "dsh-mono text-primary/80", "{commit.short_oid}" }
                          span { class: "truncate", "{commit.author_name}" }
                          span { class: "ml-auto shrink-0 dsh-mono", "{format_git_timestamp(commit.timestamp)}" }
                        }
                      }
                    }
                  }
                }
              }

              if has_more() {
                div { class: "p-3 flex justify-center",
                  Button {
                    variant: ButtonVariant::Outline,
                    size: ButtonSize::Xs,
                    loading: loading_more(),
                    onclick: move |_| {
                      let p = path_for_more.clone();
                      let skip = commits.peek().len() as u32;
                      let br = selected_branch.peek().clone();
                      let sr = active_search.peek().clone();
                      loading_more.set(true);
                      spawn(async move {
                        let q = GitGraphQuery {
                          path: p,
                          branch: (!br.is_empty()).then_some(br),
                          limit: Some(GRAPH_PAGE_SIZE),
                          skip: Some(skip),
                          search: (!sr.is_empty()).then_some(sr),
                        };
                        let page_opt = if local_mode {
                          #[cfg(not(target_arch = "wasm32"))]
                          {
                            let (tx, rx) = tokio::sync::oneshot::channel();
                            let _ = std::thread::Builder::new()
                              .name("dsh-local-git-more".to_string())
                              .spawn(move || {
                                let _ = tx.send(local_git_graph(&q));
                              });
                            rx.await.ok().and_then(Result::ok)
                          }
                          #[cfg(target_arch = "wasm32")]
                          {
                            local_git_graph(&q).ok()
                          }
                        } else if let Some(client) = state.and_then(|s| s.client.peek().clone()) {
                          client.git_graph(&q).await.ok()
                        } else {
                          None
                        };
                        if let Some(page) = page_opt {
                          has_more.set(page.has_more);
                          commits.write().extend(page.commits);
                        }
                        loading_more.set(false);
                      });
                    },
                    {locale.pick("加载更多提交", "Load More Commits")}
                  }
                }
              }
            }
          }
        }

        // Right: Commit Detail / Working Tree & Unified/Split Diff
        div { class: "flex min-h-0 flex-col overflow-hidden rounded-md border border-border bg-card lg:col-span-7",
          if loading_detail() {
            div { class: "flex h-full items-center justify-center gap-2 p-6 text-xs text-muted-foreground",
              Spinner { size: SpinnerSize::Sm }
              span { {locale.pick("正在读取提交与差异详情...", "Loading commit & diff details...")} }
            }
          } else if let Some(err) = detail_error.read().clone() {
            div { class: "p-4",
              Alert { variant: AlertVariant::Destructive, style: AlertStyle::Soft, class: "p-3",
                AlertDescription { class: "text-xs break-all", "{err}" }
              }
            }
          } else {
            match selection() {
              Some(GitSelection::WorkingTree { scope }) => {
                let st_ref = status_now.clone();
                let current_diff = diff_data.read().clone();
                let sid_cite = sid_diff_cite.clone();
                rsx! {
                  div { class: "flex h-full min-h-0 flex-col overflow-hidden",
                    div { class: "flex flex-wrap items-center justify-between gap-2 border-b border-border bg-muted/30 px-3 py-2 text-xs shrink-0",
                      div { class: "flex items-center gap-2",
                        span { class: "font-semibold text-foreground",
                          {locale.pick("工作区变更对比", "Working Tree Diff")}
                        }
                        Button {
                          variant: if scope == GitDiffScope::Unstaged { ButtonVariant::Soft } else { ButtonVariant::Ghost },
                          size: ButtonSize::Xs,
                          onclick: move |_| {
                            selected_file_filter.set(None);
                            selection.set(Some(GitSelection::WorkingTree { scope: GitDiffScope::Unstaged }));
                          },
                          if is_en {
                            "Unstaged ({st_ref.as_ref().map(|s| s.unstaged.len()).unwrap_or(0)})"
                          } else {
                            "未暂存 ({st_ref.as_ref().map(|s| s.unstaged.len()).unwrap_or(0)})"
                          }
                        }
                        Button {
                          variant: if scope == GitDiffScope::Staged { ButtonVariant::Soft } else { ButtonVariant::Ghost },
                          size: ButtonSize::Xs,
                          onclick: move |_| {
                            selected_file_filter.set(None);
                            selection.set(Some(GitSelection::WorkingTree { scope: GitDiffScope::Staged }));
                          },
                          if is_en {
                            "Staged ({st_ref.as_ref().map(|s| s.staged.len()).unwrap_or(0)})"
                          } else {
                            "已暂存 ({st_ref.as_ref().map(|s| s.staged.len()).unwrap_or(0)})"
                          }
                        }
                      }
                      if local_mode {
                        {
                          let rp_stage_all = path_for_wt_ops.clone();
                          let rp_unstage_all = path_for_wt_ops.clone();
                          let has_unstaged = st_ref
                            .as_ref()
                            .is_some_and(|s| !s.unstaged.is_empty() || !s.untracked.is_empty());
                          let has_staged = st_ref.as_ref().is_some_and(|s| !s.staged.is_empty());
                          let branch_for_ai = st_ref.as_ref().and_then(|s| s.branch.clone());
                          let diff_for_ai = current_diff.clone();
                          let sid_ai = sid_cite.clone();
                          rsx! {
                            div { class: "flex flex-wrap items-center gap-1.5",
                              if has_unstaged {
                                Button {
                                  variant: ButtonVariant::Outline,
                                  size: ButtonSize::Xs,
                                  class: "whitespace-nowrap shrink-0",
                                  disabled: git_action_busy(),
                                  onclick: move |_| {
                                    let rp = rp_stage_all.clone();
                                    run_local_git_op(
                                      "已暂存全部改动",
                                      "Staged all changes",
                                      Box::new(move || {
                                        local_git_stage_all(&rp)?;
                                        Ok(String::new())
                                      }),
                                    );
                                  },
                                  {locale.pick("全部暂存", "Stage All")}
                                }
                              }
                              if has_staged {
                                Button {
                                  variant: ButtonVariant::Outline,
                                  size: ButtonSize::Xs,
                                  class: "whitespace-nowrap shrink-0",
                                  disabled: git_action_busy(),
                                  onclick: move |_| {
                                    let rp = rp_unstage_all.clone();
                                    run_local_git_op(
                                      "已取消全部暂存",
                                      "Unstaged all changes",
                                      Box::new(move || {
                                        local_git_unstage_all(&rp)?;
                                        Ok(String::new())
                                      }),
                                    );
                                  },
                                  {locale.pick("全部取消暂存", "Unstage All")}
                                }
                              }
                              if let Some(df_ai) = diff_for_ai
                                && !df_ai.files.is_empty()
                              {
                                Button {
                                  variant: ButtonVariant::Secondary,
                                  size: ButtonSize::Xs,
                                  class: "whitespace-nowrap shrink-0",
                                  onclick: move |_| {
                                    let prompt = format_commit_message_prompt(
                                      branch_for_ai.as_deref(),
                                      &df_ai.files,
                                      locale,
                                    );
                                    insert_text_to_chat(
                                      sid_ai.clone(),
                                      prompt,
                                      "已将当前 Diff 发至会话以生成 Commit Message",
                                      "Sent current diff to chat to draft a commit message",
                                    );
                                  },
                                  {locale.pick("AI 生成 Commit", "AI Commit Msg")}
                                }
                              }
                            }
                          }
                        }
                      }
                    }

                    div { class: "min-h-0 flex-1 overflow-y-auto p-3 space-y-3",
                      if local_mode
                        && let Some(st) = &status_now
                        && (!st.staged.is_empty() || !st.unstaged.is_empty())
                      {
                        {
                          let active_entries = if scope == GitDiffScope::Staged {
                            st.staged.clone()
                          } else {
                            st.unstaged.clone()
                          };
                          let is_staged_view = scope == GitDiffScope::Staged;
                          rsx! {
                            if !active_entries.is_empty() {
                              div { class: "rounded-md border border-border bg-muted/20 p-2.5 text-xs space-y-1.5",
                                div { class: "font-medium text-muted-foreground",
                                  if is_staged_view {
                                    {locale.pick("已暂存文件（点击取消暂存）", "Staged files (click to unstage)")}
                                  } else {
                                    {locale.pick("工作区修改文件（点击暂存）", "Modified files (click to stage)")}
                                  }
                                }
                                div { class: "flex flex-wrap gap-1.5",
                                  for entry in active_entries.iter().take(40) {
                                    {
                                      let file_path = entry.path.clone();
                                      let rp_item = path_for_wt_ops.clone();
                                      rsx! {
                                        div {
                                          key: "wt-{is_staged_view}-{entry.path}",
                                          class: "inline-flex items-center gap-1 rounded border border-border bg-background px-1.5 py-0.5 text-[11px]",
                                          span { class: "dsh-mono text-muted-foreground", "{entry.status}" }
                                          span { class: "dsh-mono text-foreground max-w-52 truncate", "{entry.path}" }
                                          button {
                                            r#type: "button",
                                            class: "rounded px-1 font-semibold text-primary hover:bg-accent",
                                            disabled: git_action_busy(),
                                            title: if is_staged_view {
                                              locale.pick("取消暂存此文件", "Unstage file")
                                            } else {
                                              locale.pick("暂存此文件", "Stage file")
                                            },
                                            onclick: move |_| {
                                              let rp = rp_item.clone();
                                              let fp = file_path.clone();
                                              if is_staged_view {
                                                run_local_git_op(
                                                  "已取消暂存",
                                                  "Unstaged file",
                                                  Box::new(move || {
                                                    local_git_unstage_paths(&rp, std::slice::from_ref(&fp))?;
                                                    Ok(fp)
                                                  }),
                                                );
                                              } else {
                                                run_local_git_op(
                                                  "已暂存文件",
                                                  "Staged file",
                                                  Box::new(move || {
                                                    local_git_stage_paths(&rp, std::slice::from_ref(&fp))?;
                                                    Ok(fp)
                                                  }),
                                                );
                                              }
                                            },
                                            if is_staged_view { "−" } else { "+" }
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
                      if let Some(st) = &status_now
                        && !st.untracked.is_empty()
                      {
                        div { class: "rounded-md border border-border bg-muted/20 p-2.5 text-xs",
                          div { class: "mb-1 font-medium text-muted-foreground",
                            if is_en {
                              "Untracked files ({st.untracked.len()})"
                            } else {
                              "未跟踪文件 ({st.untracked.len()})"
                            }
                          }
                          div { class: "flex flex-wrap gap-1.5",
                            for u in st.untracked.iter().take(20) {
                              if local_mode {
                                {
                                  let fp = u.clone();
                                  let rp_u = path_for_wt_ops.clone();
                                  rsx! {
                                    div {
                                      key: "u-{u}",
                                      class: "inline-flex items-center gap-1 rounded border border-border bg-background px-1.5 py-0.5 text-[11px]",
                                      span { class: "dsh-mono text-foreground", "{u}" }
                                      button {
                                        r#type: "button",
                                        class: "rounded px-1 font-semibold text-primary hover:bg-accent",
                                        disabled: git_action_busy(),
                                        title: locale.pick("暂存此未跟踪文件", "Stage untracked file"),
                                        onclick: move |_| {
                                          let rp = rp_u.clone();
                                          let file_p = fp.clone();
                                          run_local_git_op(
                                            "已暂存未跟踪文件",
                                            "Staged untracked file",
                                            Box::new(move || {
                                              local_git_stage_paths(&rp, std::slice::from_ref(&file_p))?;
                                              Ok(file_p)
                                            }),
                                          );
                                        },
                                        "+"
                                      }
                                    }
                                  }
                                }
                              } else {
                                Badge { key: "{u}", variant: BadgeVariant::Outline, style: BadgeStyle::Outline, size: BadgeSize::Xs,
                                  "{u}"
                                }
                              }
                            }
                          }
                        }
                      }

                      if let Some(df) = current_diff {
                        UnifiedSplitDiffView {
                          files: df.files,
                          truncated: df.truncated,
                          on_insert_file_diff: move |file: GitDiffFile| {
                            let snippet = format_file_diff_chat_citation(&file, locale);
                            insert_text_to_chat(
                              sid_cite.clone(),
                              snippet,
                              "已插入 Diff 至当前会话草稿",
                              "Inserted diff into active session draft",
                            );
                          },
                        }
                      }
                    }
                  }
                }
              }
              Some(GitSelection::Commit { .. }) => {
                if let Some(detail) = commit_detail.read().clone() {
                  let detail_for_cite = detail.clone();
                  let sha_copy = detail.commit.oid.clone();
                  let author_line = format!("{} <{}>", detail.commit.author_name, detail.commit.author_email);
                  let sid_c = sid_commit_cite.clone();
                  let sid_d = sid_diff_cite.clone();
                  let current_diff = diff_data.read().clone();
                  let active_file_filter = selected_file_filter.read().clone();
                  rsx! {
                    div { class: "flex h-full min-h-0 flex-col overflow-hidden",
                      // Commit header metadata
                      div { class: "border-b border-border bg-muted/25 p-3 space-y-2 shrink-0",
                        div { class: "flex flex-wrap items-start justify-between gap-2",
                          div { class: "min-w-0 flex-1 space-y-1",
                            div { class: "text-sm font-semibold text-foreground break-words",
                              "{detail.commit.subject}"
                            }
                            div { class: "flex flex-wrap items-center gap-2 text-[11px] text-muted-foreground",
                              span { class: "dsh-mono text-foreground", "{detail.commit.short_oid}" }
                              span { "{author_line}" }
                              span { class: "dsh-mono", "{format_git_timestamp(detail.commit.timestamp)}" }
                            }
                          }
                          div { class: "flex flex-wrap shrink-0 items-center gap-1.5",
                            Button {
                              variant: ButtonVariant::Ghost,
                              size: ButtonSize::Xs,
                              class: "whitespace-nowrap shrink-0",
                              onclick: move |_| {
                                let sha = sha_copy.clone();
                                spawn(async move {
                                  let loc = state.map(|s| *s.locale.peek()).unwrap_or(Locale::ZhCn);
                                  if clipboard::copy_text(sha.clone()).await.is_ok()
                                    && let Some(state) = state
                                  {
                                    state.notify(
                                      BannerKind::Success,
                                      format!("{}{sha}", loc.pick("已复制 SHA：", "Copied SHA: ")),
                                    );
                                  }
                                });
                              },
                              {locale.pick("复制 SHA", "Copy SHA")}
                            }
                            Button {
                              variant: ButtonVariant::Outline,
                              size: ButtonSize::Xs,
                              class: "whitespace-nowrap shrink-0",
                              onclick: move |_| {
                                let snippet = format_commit_chat_citation(&detail_for_cite, locale);
                                insert_text_to_chat(
                                  sid_c.clone(),
                                  snippet,
                                  "已插入提交信息至当前会话草稿",
                                  "Inserted commit summary into active session draft",
                                );
                              },
                              {locale.pick("引用到会话", "Cite to Chat")}
                            }
                          }
                        }

                        if !detail.commit.body.trim().is_empty() {
                          pre { class: "max-h-24 overflow-y-auto whitespace-pre-wrap rounded border border-border/60 bg-background/80 p-2 text-xs text-muted-foreground font-sans",
                            "{detail.commit.body}"
                          }
                        }

                        // Changed file filter pills
                        if !detail.files.is_empty() {
                          div { class: "flex flex-wrap items-center gap-1 pt-0.5",
                            Button {
                              variant: if active_file_filter.is_none() { ButtonVariant::Soft } else { ButtonVariant::Ghost },
                              size: ButtonSize::Xs,
                              onclick: move |_| selected_file_filter.set(None),
                              if is_en {
                                "All files ({detail.total_files})"
                              } else {
                                "全部文件 ({detail.total_files})"
                              }
                            }
                            for f in detail.files.iter().take(24) {
                              {
                                let fp = f.path.clone();
                                let is_cur = active_file_filter.as_deref() == Some(f.path.as_str());
                                rsx! {
                                  Button {
                                    key: "cf-{f.path}",
                                    variant: if is_cur { ButtonVariant::Soft } else { ButtonVariant::Outline },
                                    size: ButtonSize::Xs,
                                    class: "max-w-[220px] truncate dsh-mono",
                                    onclick: move |_| selected_file_filter.set(Some(fp.clone())),
                                    "[{f.status}] {f.path}"
                                  }
                                }
                              }
                            }
                          }
                        }
                      }

                      // Commit Unified / Split Diff
                      div { class: "min-h-0 flex-1 overflow-y-auto p-3",
                        if let Some(df) = current_diff {
                          UnifiedSplitDiffView {
                            files: df.files,
                            truncated: df.truncated,
                            on_insert_file_diff: move |file: GitDiffFile| {
                              let snippet = format_file_diff_chat_citation(&file, locale);
                              insert_text_to_chat(
                                sid_d.clone(),
                                snippet,
                                "已插入 Diff 至当前会话草稿",
                                "Inserted diff into active session draft",
                              );
                            },
                          }
                        }
                      }
                    }
                  }
                } else {
                  rsx! {
                    div { class: "flex h-full items-center justify-center p-6 text-xs text-muted-foreground",
                      {locale.pick("点击左侧任意提交查看详情与 Diff。", "Select any commit on the left to inspect its details and diff.")}
                    }
                  }
                }
              }
              None => rsx! {
                div { class: "flex h-full items-center justify-center p-6 text-xs text-muted-foreground",
                  {locale.pick("点击左侧任意提交查看详情与 Diff。", "Select any commit on the left to inspect its details and diff.")}
                }
              },
            }
          }
        }
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use dsh_client_rs::{GitCommitFileStat, GitCommitMetadata, GitDiffHunk};

  use super::*;

  #[test]
  fn formats_unix_timestamps_and_chat_citations_cleanly() {
    assert_eq!(format_git_timestamp(0), "-");
    assert_eq!(format_git_timestamp(1734500000), "2024-12-18 05:33");

    let detail = GitCommitDetailResponse {
      repo_root: "/workspaces/demo".to_string(),
      commit: GitCommitMetadata {
        oid: "abcdef1234567890".to_string(),
        short_oid: "abcdef1".to_string(),
        author_name: "Alice".to_string(),
        subject: "feat: svg graph".to_string(),
        ..Default::default()
      },
      files: vec![GitCommitFileStat {
        path: "src/git.rs".to_string(),
        old_path: None,
        status: "A".to_string(),
        additions: 120,
        deletions: 0,
        binary: false,
      }],
      total_files: 1,
      truncated: false,
    };
    let zh = format_commit_chat_citation(&detail, Locale::ZhCn);
    assert!(zh.contains("abcdef1") && zh.contains("src/git.rs"));
    let en = format_commit_chat_citation(&detail, Locale::EnUs);
    assert!(en.contains("Please inspect Git commit") && en.contains("Changed files:"));

    let file = GitDiffFile {
      path: "src/git.rs".to_string(),
      old_path: None,
      status: "M".to_string(),
      binary: false,
      additions: 1,
      deletions: 0,
      hunks: vec![GitDiffHunk {
        header: "@@ -1,1 +1,2 @@".to_string(),
        old_start: 1,
        old_lines: 1,
        new_start: 1,
        new_lines: 2,
        lines: vec![" fn a() {}".to_string(), "+fn b() {}".to_string()],
      }],
    };
    let diff_en = format_file_diff_chat_citation(&file, Locale::EnUs);
    assert!(diff_en.contains("```diff") && diff_en.contains("+fn b() {}"));

    let cm_en = format_commit_message_prompt(Some("feat/local"), std::slice::from_ref(&file), Locale::EnUs);
    assert!(cm_en.contains("feat/local") && cm_en.contains("Conventional Commit"));
    let cm_zh = format_commit_message_prompt(Some("feat/local"), std::slice::from_ref(&file), Locale::ZhCn);
    assert!(cm_zh.contains("feat/local") && cm_zh.contains("Conventional Commit"));
  }
}
