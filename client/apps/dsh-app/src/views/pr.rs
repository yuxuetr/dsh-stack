//! Forge PR / MR Review Center (`forgePanel/*`): GitHub, GHES, GitLab.com, and self-managed GitLab.

use std::collections::BTreeMap;

use dioxus::prelude::*;
use dioxus_shadcn::{
  Alert, AlertDescription, AlertStyle, AlertVariant, Badge, BadgeSize, BadgeStyle, BadgeVariant,
  Button, ButtonSize, ButtonVariant, InputSize, NativeSelect, NativeSelectOption,
  NativeSelectSize, Spinner, SpinnerSize, TextareaSize,
};
use crate::ime_input::{Input, Textarea};
use dsh_client_rs::{
  AutoMergeRequest, ChangeRequestActivity, ChangeRequestDescription, ChangeRequestSnapshot,
  ChangeRequestSummary, ForgeChangeRequestDiff, ForgeCommitList, ForgeDiffFile,
  ForgeProviderHosts, ForgeReadiness, ForgeReviewChangeRequest, ForgeReviewData, ForgeReviewFrame,
  ForgeReviewQuery, ForgeReviewRequest, ForgeReviewRequestAction, ForgeReviewWrite,
  ForgeReviewWriteAction, GitDiffFile, GitDiffHunk, SettingsPathOp,
};
use serde_json::{Value, json};

use crate::clipboard;
use crate::desktop;
use crate::i18n::Locale;
#[cfg(not(target_arch = "wasm32"))]
use crate::local_forge::list_local_change_requests;
use crate::local_forge::{
  LocalForgeKind, LocalForgeProbe, LocalPrDetail, LocalPrSummary, format_local_pr_chat_citation,
  get_local_change_request_detail, get_local_change_request_diff, probe_local_forge,
};
use crate::markdown::MarkdownView;
use crate::state::{AppState, BannerKind, NavSection};
use crate::views::git::format_file_diff_chat_citation;
use crate::views::git_graph::UnifiedSplitDiffView;

/// Sub-tab inside the right-hand PR / MR detail pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrDetailTab {
  Overview,
  Changes,
  Checks,
  Commits,
}

/// Optional deterministic seed state for offline bilingual SSR tests.
#[derive(Debug, Clone, PartialEq)]
pub struct PrReviewSeed {
  pub providers: Vec<ForgeProviderHosts>,
  pub readiness: BTreeMap<String, ForgeReadiness>,
  pub review_frame: ForgeReviewFrame,
  pub selected_url: Option<String>,
  pub change_request: Option<ForgeReviewChangeRequest>,
  pub description: Option<ChangeRequestDescription>,
  pub activity: Option<ChangeRequestActivity>,
  pub diff: Option<ForgeChangeRequestDiff>,
  pub commits: Option<ForgeCommitList>,
  pub threads: Option<ForgeReviewData>,
  pub show_host_manager: bool,
  pub active_detail_tab: PrDetailTab,
}

/// Normalize and validate a Forge hostname (optionally pasted as an `https://` URL, with optional `:port`).
pub fn normalize_forge_host(raw: &str) -> Option<String> {
  let trimmed = raw.trim();
  if trimmed.is_empty() {
    return None;
  }
  let without_scheme = if let Some(rest) = trimmed
    .strip_prefix("https://")
    .or_else(|| trimmed.strip_prefix("http://"))
  {
    rest
      .split(&['/', '?', '#'][..])
      .next()
      .unwrap_or("")
  } else {
    trimmed
  };
  let host_port = without_scheme.trim().to_ascii_lowercase();
  if host_port.is_empty()
    || host_port.contains('@')
    || host_port.contains('/')
    || host_port.chars().any(char::is_whitespace)
  {
    return None;
  }
  let (host, port_opt) = match host_port.split_once(':') {
    Some((h, p)) => (h, Some(p)),
    None => (host_port.as_str(), None),
  };
  if let Some(p) = port_opt {
    if p.is_empty() || !p.chars().all(|c| c.is_ascii_digit()) {
      return None;
    }
    let parsed: u16 = p.parse().ok()?;
    if parsed == 0 {
      return None;
    }
  }
  if host.is_empty() || host.starts_with('.') || host.ends_with('.') {
    return None;
  }
  for label in host.split('.') {
    if label.is_empty()
      || label.starts_with('-')
      || label.ends_with('-')
      || !label
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
      return None;
    }
  }
  Some(host_port)
}

/// Convert upstream `ForgeDiffFile` entries into `GitDiffFile` so `UnifiedSplitDiffView` renders them directly.
pub fn forge_diff_to_git_diff_files(files: &[ForgeDiffFile]) -> Vec<GitDiffFile> {
  files
    .iter()
    .map(|f| {
      let status = match f.status.as_str() {
        "added" => "A",
        "deleted" => "D",
        "renamed" => "R",
        _ => "M",
      }
      .to_string();
      let hunks = f
        .hunks
        .iter()
        .map(|h| GitDiffHunk {
          header: format!(
            "@@ -{},{} +{},{} @@",
            h.old_start, h.old_lines, h.new_start, h.new_lines
          ),
          old_start: h.old_start,
          old_lines: h.old_lines,
          new_start: h.new_start,
          new_lines: h.new_lines,
          lines: h.lines.clone(),
        })
        .collect();
      GitDiffFile {
        path: f.path.clone(),
        old_path: f.previous_path.clone(),
        status,
        binary: f.binary,
        additions: f.additions,
        deletions: f.deletions,
        hunks,
      }
    })
    .collect()
}

/// Format an ISO-8601 timestamp into a compact display string.
pub fn format_iso_short(iso: &str) -> String {
  let clean = iso.trim();
  if clean.len() >= 16 && clean.as_bytes().get(10) == Some(&b'T') {
    format!("{} {}", &clean[..10], &clean[11..16])
  } else if clean.is_empty() {
    "-".to_string()
  } else {
    clean.to_string()
  }
}

/// Detect whether an RPC failure indicates that the optional Forge plugin overlay is not enabled on the server.
pub fn is_forge_unmounted_error(err_msg: &str) -> bool {
  let lower = err_msg.to_ascii_lowercase();
  lower.contains("forgepanel")
    && (lower.contains("not found")
      || lower.contains("unknown")
      || lower.contains("404")
      || lower.contains("not registered")
      || lower.contains("unmounted"))
}

/// Build a structured PR / MR Markdown citation block for the active Agent chat composer.
pub fn format_pr_chat_citation(
  url: &str,
  snapshot: Option<&ChangeRequestSnapshot>,
  summary: Option<&ChangeRequestSummary>,
  locale: Locale,
) -> String {
  if let Some(snap) = snapshot {
    let repo = format!(
      "{}/{}/{}",
      snap.cr_ref.repository.host, snap.cr_ref.repository.owner, snap.cr_ref.repository.name
    );
    let noun = if snap.cr_ref.repository.forge == "gitlab" {
      "MR"
    } else {
      "PR"
    };
    if locale == Locale::EnUs {
      format!(
        "Please review {noun} #{} in `{repo}`: {}\n- URL: {url}\n- Branch: `{}` -> `{}` (+{}/-{})\n- State: {} | Checks: {} | Review: {} | Unresolved threads: {}\n",
        snap.cr_ref.number,
        snap.title,
        snap.head_branch,
        snap.base_branch,
        snap.additions,
        snap.deletions,
        snap.state,
        snap.checks_rollup,
        snap.review_decision,
        snap.unresolved_threads,
      )
    } else {
      format!(
        "请帮我审查 `{repo}` 的 {noun} #{}：{}\n- 链接：{url}\n- 分支：`{}` -> `{}` (+{}/-{})\n- 状态：{} | CI 检查：{} | 评审结论：{} | 未解决讨论：{}\n",
        snap.cr_ref.number,
        snap.title,
        snap.head_branch,
        snap.base_branch,
        snap.additions,
        snap.deletions,
        snap.state,
        snap.checks_rollup,
        snap.review_decision,
        snap.unresolved_threads,
      )
    }
  } else if let Some(sum) = summary {
    let repo = format!(
      "{}/{}/{}",
      sum.cr_ref.repository.host, sum.cr_ref.repository.owner, sum.cr_ref.repository.name
    );
    let noun = if sum.cr_ref.repository.forge == "gitlab" {
      "MR"
    } else {
      "PR"
    };
    if locale == Locale::EnUs {
      format!(
        "Please review {noun} #{} in `{repo}`: {}\n- URL: {url}\n",
        sum.cr_ref.number, sum.title
      )
    } else {
      format!(
        "请帮我审查 `{repo}` 的 {noun} #{}：{}\n- 链接：{url}\n",
        sum.cr_ref.number, sum.title
      )
    }
  } else if locale == Locale::EnUs {
    format!("Please review this change request:\n- URL: {url}\n")
  } else {
    format!("请帮我审查该合并请求：\n- 链接：{url}\n")
  }
}

/// Flatten and filter change requests across hosts in the latest `ForgeReviewFrame`.
pub fn collect_filtered_items(
  frame: &ForgeReviewFrame,
  bucket: &str,
  host_filter: &str,
  search: &str,
) -> Vec<(String, ChangeRequestSummary)> {
  let needle = search.trim().to_ascii_lowercase();
  let mut rows: Vec<(String, ChangeRequestSummary)> = Vec::new();
  for host in &frame.hosts {
    if !host_filter.is_empty() && host.host != host_filter {
      continue;
    }
    if let Some(list) = host.lists.get(bucket)
      && let Some(items) = &list.items
    {
      for item in items {
        if !needle.is_empty() {
          let hay = format!(
            "{} {}/{} #{} {}",
            item.title,
            item.cr_ref.repository.owner,
            item.cr_ref.repository.name,
            item.cr_ref.number,
            item
              .author
              .as_ref()
              .map(|a| a.login.as_str())
              .unwrap_or("")
          )
          .to_ascii_lowercase();
          if !hay.contains(&needle) {
            continue;
          }
        }
        rows.push((host.forge.clone(), item.clone()));
      }
    }
  }
  rows.sort_by(|a, b| b.1.updated_at.cmp(&a.1.updated_at));
  rows
}

fn check_state_badge(state: &str, locale: Locale) -> (BadgeVariant, &'static str) {
  match state {
    "success" => (BadgeVariant::Success, locale.pick("通过", "Passed")),
    "failure" => (BadgeVariant::Destructive, locale.pick("失败", "Failed")),
    "pending" => (BadgeVariant::Warning, locale.pick("运行中", "Pending")),
    "cancelled" => (BadgeVariant::Secondary, locale.pick("已取消", "Cancelled")),
    "skipped" => (BadgeVariant::Secondary, locale.pick("已跳过", "Skipped")),
    "neutral" => (BadgeVariant::Secondary, locale.pick("中性", "Neutral")),
    _ => (BadgeVariant::Secondary, locale.pick("无检查", "None")),
  }
}

fn review_decision_badge(decision: &str, locale: Locale) -> Option<(BadgeVariant, &'static str)> {
  match decision {
    "approved" => Some((BadgeVariant::Success, locale.pick("已批准", "Approved"))),
    "changes-requested" => Some((
      BadgeVariant::Destructive,
      locale.pick("需修改", "Changes requested"),
    )),
    "review-required" => Some((BadgeVariant::Warning, locale.pick("待评审", "Review needed"))),
    _ => None,
  }
}

fn readiness_badge(state: &str, locale: Locale) -> (BadgeVariant, &'static str) {
  match state {
    "ready" => (BadgeVariant::Success, locale.pick("已登录", "Ready")),
    "unauthenticated" => (
      BadgeVariant::Warning,
      locale.pick("需登录 CLI", "Sign-in required"),
    ),
    "tool-missing" => (
      BadgeVariant::Destructive,
      locale.pick("缺少 CLI", "CLI missing"),
    ),
    _ => (BadgeVariant::Secondary, locale.pick("不可达", "Unavailable")),
  }
}

fn extract_hosts_from_settings_value(val: &Value) -> Vec<String> {
  val
    .get("hosts")
    .and_then(Value::as_array)
    .map(|arr| {
      arr
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect()
    })
    .unwrap_or_default()
}

fn default_sign_in_command(forge: &str, host: &str) -> String {
  if forge == "gitlab" {
    format!("glab auth login --hostname {host}")
  } else {
    format!("gh auth login --hostname {host}")
  }
}

/// Interactive Forge PR / MR Review Center mounted in the Workspace Code Hub (`CodeHubTab::Pr`).
#[component]
pub fn PrReviewPanel(
  session_id: String,
  #[props(default)] initial_seed: Option<PrReviewSeed>,
) -> Element {
  let state = use_context::<AppState>();
  let locale = (state.locale)();
  let is_en = locale == Locale::EnUs;

  let has_seed = initial_seed.is_some();
  let seed_providers = initial_seed
    .as_ref()
    .map(|s| s.providers.clone())
    .unwrap_or_default();
  let seed_readiness = initial_seed
    .as_ref()
    .map(|s| s.readiness.clone())
    .unwrap_or_default();
  let seed_frame = initial_seed
    .as_ref()
    .map(|s| s.review_frame.clone())
    .unwrap_or_default();
  let seed_url = initial_seed.as_ref().and_then(|s| s.selected_url.clone());
  let seed_cr = initial_seed.as_ref().and_then(|s| s.change_request.clone());
  let seed_desc = initial_seed.as_ref().and_then(|s| s.description.clone());
  let seed_act = initial_seed.as_ref().and_then(|s| s.activity.clone());
  let seed_diff = initial_seed.as_ref().and_then(|s| s.diff.clone());
  let seed_commits = initial_seed.as_ref().and_then(|s| s.commits.clone());
  let seed_threads = initial_seed.as_ref().and_then(|s| s.threads.clone());
  let seed_show_hosts = initial_seed
    .as_ref()
    .map(|s| s.show_host_manager)
    .unwrap_or(false);
  let seed_tab = initial_seed
    .as_ref()
    .map(|s| s.active_detail_tab)
    .unwrap_or(PrDetailTab::Overview);

  let mut providers = use_signal(move || seed_providers);
  let readiness_map = use_signal(move || seed_readiness);
  let mut review_frame = use_signal(move || seed_frame);
  let mut forge_unmounted = use_signal(|| false);
  let mut list_error = use_signal(|| Option::<String>::None);

  let mut active_bucket = use_signal(|| "review-requested".to_string());
  let mut state_filter = use_signal(|| "open".to_string());
  let mut host_filter = use_signal(String::new);
  let mut search_text = use_signal(String::new);
  let mut direct_url_input = use_signal(String::new);

  let mut selected_url = use_signal(move || seed_url);
  let mut active_detail_tab = use_signal(move || seed_tab);
  let mut change_request = use_signal(move || seed_cr);
  let mut description = use_signal(move || seed_desc);
  let mut activity = use_signal(move || seed_act);
  let mut diff_data = use_signal(move || seed_diff);
  let mut commits_data = use_signal(move || seed_commits);
  let mut threads_data = use_signal(move || seed_threads);
  let mut detail_loading = use_signal(|| false);
  let mut detail_error = use_signal(|| Option::<String>::None);

  // Live host settings manager (`forge-github` / `forge-gitlab` via `settings/mutate`).
  let mut show_host_manager = use_signal(move || seed_show_hosts);
  let mut settings_writable = use_signal(|| true);
  let mut gh_saved_hosts = use_signal(|| vec!["github.com".to_string()]);
  let mut gh_rev = use_signal(|| Option::<u64>::None);
  let mut gl_saved_hosts = use_signal(|| vec!["gitlab.com".to_string()]);
  let mut gl_rev = use_signal(|| Option::<u64>::None);
  let mut new_host_forge = use_signal(|| "gitlab".to_string());
  let mut new_host_input = use_signal(String::new);
  let saving_hosts = use_signal(|| false);
  let probing_host = use_signal(|| Option::<String>::None);

  // Write interaction state.
  let mut comment_draft = use_signal(String::new);
  let mut reply_drafts = use_signal(BTreeMap::<String, String>::new);
  let mut review_event = use_signal(|| "comment".to_string());
  let mut review_body_draft = use_signal(String::new);
  let mut merge_method = use_signal(|| "squash".to_string());
  let mut merge_armed = use_signal(|| false);
  let mut action_busy = use_signal(|| false);
  let mut detail_reload_tick = use_signal(|| 0u64);

  // 1. Stream `forgePanel/providerHosts` & read `forge-github` / `forge-gitlab` settings once.
  use_effect(move || {
    if has_seed {
      return;
    }
    let Some(client) = state.client.read().clone() else {
      return;
    };
    let client_settings = client.clone();
    spawn(async move {
      if let Ok(desc) = client_settings.describe_settings().await {
        settings_writable.set(desc.writable);
        for ns in desc.namespaces {
          if ns.ns == "forge-github" {
            let hosts = extract_hosts_from_settings_value(&ns.value);
            if !hosts.is_empty() {
              gh_saved_hosts.set(hosts);
            }
            gh_rev.set(Some(ns.revision));
          } else if ns.ns == "forge-gitlab" {
            let hosts = extract_hosts_from_settings_value(&ns.value);
            if !hosts.is_empty() {
              gl_saved_hosts.set(hosts);
            }
            gl_rev.set(Some(ns.revision));
          }
        }
      }
    });

    spawn(async move {
      match client.forge_provider_hosts().await {
        Ok(mut stream) => {
          forge_unmounted.set(false);
          while let Some(item) = stream.next_item().await {
            match item {
              Ok(frame) => {
                providers.set(frame.providers);
              }
              Err(err) => {
                let msg = err.to_string();
                if is_forge_unmounted_error(&msg) {
                  forge_unmounted.set(true);
                }
                break;
              }
            }
          }
        }
        Err(err) => {
          let msg = err.to_string();
          if is_forge_unmounted_error(&msg) {
            forge_unmounted.set(true);
          } else {
            list_error.set(Some(msg));
          }
        }
      }
    });
  });

  // 2. Stream `forgePanel/reviewLists` whenever `state_filter` changes.
  use_effect(move || {
    let st = state_filter();
    if has_seed {
      return;
    }
    let Some(client) = state.client.read().clone() else {
      return;
    };
    let query = ForgeReviewQuery {
      repository: None,
      states: vec![st],
      order: "updated".to_string(),
      author: None,
    };
    spawn(async move {
      list_error.set(None);
      match client.forge_review_lists(query).await {
        Ok(mut stream) => {
          forge_unmounted.set(false);
          while let Some(item) = stream.next_item().await {
            match item {
              Ok(frame) => {
                review_frame.set(frame);
              }
              Err(err) => {
                let msg = err.to_string();
                if is_forge_unmounted_error(&msg) {
                  forge_unmounted.set(true);
                } else {
                  list_error.set(Some(msg));
                }
                break;
              }
            }
          }
        }
        Err(err) => {
          let msg = err.to_string();
          if is_forge_unmounted_error(&msg) {
            forge_unmounted.set(true);
          } else {
            list_error.set(Some(msg));
          }
        }
      }
    });
  });

  // 3. Stream & load details whenever `selected_url` or `detail_reload_tick` changes.
  use_effect(move || {
    let target_url = selected_url();
    let _tick = detail_reload_tick();
    if has_seed {
      return;
    }
    let Some(url) = target_url else {
      change_request.set(None);
      description.set(None);
      activity.set(None);
      diff_data.set(None);
      commits_data.set(None);
      threads_data.set(None);
      return;
    };
    let Some(client) = state.client.read().clone() else {
      return;
    };
    merge_armed.set(false);
    detail_loading.set(true);
    detail_error.set(None);

    let url_stream = url.clone();
    let client_stream = client.clone();
    spawn(async move {
      let mut last_head = String::new();
      let mut last_rev = u64::MAX;
      match client_stream.forge_review_change_request(url_stream.clone()).await {
        Ok(mut stream) => {
          while let Some(item) = stream.next_item().await {
            match item {
              Ok(frame) => {
                let next_head = frame
                  .snapshot
                  .as_ref()
                  .map(|s| s.head_sha.clone())
                  .unwrap_or_default();
                let next_rev = frame.review_revision;
                if let Some(first_method) = frame
                  .snapshot
                  .as_ref()
                  .and_then(|s| s.merge_methods.first())
                {
                  merge_method.set(first_method.clone());
                }
                change_request.set(Some(frame));
                if !next_head.is_empty() && (next_head != last_head || next_rev != last_rev) {
                  last_head = next_head.clone();
                  last_rev = next_rev;
                  let c_thr = client_stream.clone();
                  let u_thr = url_stream.clone();
                  spawn(async move {
                    if let Ok(td) = c_thr.forge_review_threads(u_thr, next_head, false).await {
                      threads_data.set(Some(td));
                    }
                  });
                }
              }
              Err(err) => {
                detail_error.set(Some(err.to_string()));
                break;
              }
            }
          }
        }
        Err(err) => {
          detail_error.set(Some(err.to_string()));
        }
      }
    });

    spawn(async move {
      let desc_res = client.forge_review_description(url.clone()).await;
      let act_res = client.forge_review_activity(url.clone()).await;
      let diff_res = client.forge_review_diff(url.clone(), None).await;
      let commits_res = client.forge_review_commits(url.clone()).await;

      match desc_res {
        Ok(d) => description.set(Some(d)),
        Err(err) => detail_error.set(Some(err.to_string())),
      }
      if let Ok(a) = act_res {
        activity.set(a);
      }
      if let Ok(df) = diff_res {
        diff_data.set(Some(df));
      }
      if let Ok(cm) = commits_res {
        commits_data.set(cm);
      }
      detail_loading.set(false);
    });
  });

  // Helper: probe host readiness via `forgePanel/hostReadiness`.
  let probe_host = move |forge: String, host: String| {
    let mut probing_host = probing_host;
    let mut readiness_map = readiness_map;
    let key = format!("{forge}:{host}");
    probing_host.set(Some(key.clone()));
    spawn(async move {
      if let Some(client) = state.client.peek().clone() {
        match client.forge_host_readiness(forge, host).await {
          Ok(res) => {
            readiness_map.write().insert(key, res);
          }
          Err(err) => {
            readiness_map.write().insert(
              key,
              ForgeReadiness {
                state: "unavailable".to_string(),
                message: Some(err.to_string()),
                sign_in: None,
              },
            );
          }
        }
      }
      probing_host.set(None);
    });
  };

  // Helper: persist live host list to `forge-github` or `forge-gitlab` via `settings/mutate`.
  let save_provider_hosts = move |forge: String, next_hosts: Vec<String>| {
    if next_hosts.is_empty() {
      return;
    }
    let mut saving_hosts = saving_hosts;
    let mut gl_saved_hosts = gl_saved_hosts;
    let mut gl_rev = gl_rev;
    let mut gh_saved_hosts = gh_saved_hosts;
    let mut gh_rev = gh_rev;
    saving_hosts.set(true);
    let ns = if forge == "gitlab" {
      "forge-gitlab"
    } else {
      "forge-github"
    };
    let rev = if forge == "gitlab" {
      gl_rev()
    } else {
      gh_rev()
    };
    spawn(async move {
      if let Some(client) = state.client.peek().clone() {
        let loc = *state.locale.peek();
        let ops = vec![SettingsPathOp::Set {
          path: vec!["hosts".to_string()],
          value: json!(next_hosts),
        }];
        match client.mutate_settings(ns, ops, rev).await {
          Ok(updated) => {
            let stored = extract_hosts_from_settings_value(&updated.value);
            if forge == "gitlab" {
              gl_saved_hosts.set(stored);
              gl_rev.set(Some(updated.revision));
            } else {
              gh_saved_hosts.set(stored);
              gh_rev.set(Some(updated.revision));
            }
            let _ = client.forge_review_refresh().await;
            state.notify(
              BannerKind::Success,
              loc.pick(
                "Forge 宿主机列表已热更新（无需重启服务端）。",
                "Forge host list saved live (no server restart needed).",
              ),
            );
          }
          Err(err) => {
            state.notify(BannerKind::Error, err.to_string());
          }
        }
      }
      saving_hosts.set(false);
    });
  };

  // Helper: cite text into active session chat draft and jump to Chat.
  let session_for_cite_pr = session_id.clone();
  let session_for_cite_diff = session_id.clone();
  let cite_to_chat = move |sid: &str, snippet: String| {
    let existing = state.draft_for_session(Some(sid));
    let next = if existing.trim().is_empty() {
      snippet
    } else {
      format!("{existing}\n\n{snippet}")
    };
    state.set_draft_for_session(Some(sid), next);
    let mut nav = state.nav;
    nav.set(NavSection::Chat);
    state.notify(
      BannerKind::Success,
      locale.pick("已插入到当前会话输入框", "Inserted into active chat draft"),
    );
  };

  let copy_with_toast = move |text: String, zh_ok: &'static str, en_ok: &'static str| {
    spawn(async move {
      let loc = *state.locale.peek();
      match clipboard::copy_text(text).await {
        Ok(()) => state.notify(BannerKind::Success, loc.pick(zh_ok, en_ok)),
        Err(err) => state.notify(BannerKind::Error, err),
      }
    });
  };

  if forge_unmounted() {
    let setup_env = "DSH_ENABLE_FORGE=1\nDSH_FORGE_GITLAB_HOSTS=gitlab.com,gitlab.internal.example\n# Optional enterprise CA: place .crt files in $DSH_HOME/certs/";
    return rsx! {
      div { class: "flex h-full items-center justify-center overflow-y-auto p-6",
        div { class: "w-full max-w-2xl space-y-4 rounded-lg border border-border bg-card p-6",
          div { class: "space-y-1",
            h2 { class: "text-base font-semibold text-foreground",
              {locale.pick("服务端尚未启用 Forge PR / MR 插件栈", "Forge PR / MR plugin stack is not enabled on the server")}
            }
            p { class: "text-xs text-muted-foreground",
              {locale.pick(
                "DSH 服务端默认保持轻量无侵入；启用 DSH_ENABLE_FORGE=1 后即可挂载上游纯 Host Forge 栈，统一审查 GitHub、GitHub Enterprise、GitLab.com 与企业私有 HTTPS 自托管 GitLab。",
                "The DSH server keeps Forge opt-in by default. Set DSH_ENABLE_FORGE=1 to mount the upstream Host-only Forge stack for GitHub, GitHub Enterprise, GitLab.com, and self-managed HTTPS GitLab.",
              )}
            }
          }
          pre { class: "overflow-x-auto rounded-md border border-border bg-muted/40 p-3 dsh-mono text-xs text-foreground",
            "{setup_env}"
          }
          div { class: "space-y-1.5 text-xs text-muted-foreground",
            div { class: "font-medium text-foreground",
              {locale.pick("启用后在服务端容器内完成一次 CLI 登录（凭证持久化于 $DSH_HOME/gh 与 $DSH_HOME/glab）：", "After enabling, sign in once inside the server container (credentials persist under $DSH_HOME/gh and $DSH_HOME/glab):")}
            }
            div { class: "dsh-mono rounded bg-muted/40 px-2.5 py-1.5 text-[11px] text-foreground",
              "gh auth login   # GitHub / GHES"
            }
            div { class: "dsh-mono rounded bg-muted/40 px-2.5 py-1.5 text-[11px] text-foreground",
              "glab auth login --hostname gitlab.internal.example   # GitLab / self-managed HTTPS"
            }
          }
          div { class: "flex flex-wrap items-center gap-2",
            Button {
              size: ButtonSize::Sm,
              variant: ButtonVariant::Soft,
              onclick: move |_| {
                copy_with_toast(
                  setup_env.to_string(),
                  "已复制配置片段",
                  "Copied configuration snippet",
                );
              },
              {locale.pick("复制环境变量片段", "Copy env snippet")}
            }
            Button {
              size: ButtonSize::Sm,
              variant: ButtonVariant::Ghost,
              onclick: move |_| {
                forge_unmounted.set(false);
                let cur = state_filter();
                state_filter.set(cur);
              },
              {locale.pick("重新检测", "Retry")}
            }
          }
        }
      }
    };
  }

  let frame_now = review_frame();
  let providers_now = providers();
  let filtered_items = collect_filtered_items(&frame_now, &active_bucket(), &host_filter(), &search_text());

  // Collect all distinct hosts from both live providerHosts stream and review frame.
  let mut all_host_entries: Vec<(String, String)> = Vec::new();
  for p in &providers_now {
    for h in &p.hosts {
      if !all_host_entries.iter().any(|(f, eh)| f == &p.forge && eh == h) {
        all_host_entries.push((p.forge.clone(), h.clone()));
      }
    }
  }
  for h in &frame_now.hosts {
    if !all_host_entries.iter().any(|(f, eh)| f == &h.forge && eh == &h.host) {
      all_host_entries.push((h.forge.clone(), h.host.clone()));
    }
  }

  // Bucket totals across visible hosts.
  let bucket_total = |bucket: &str| -> u64 {
    frame_now
      .hosts
      .iter()
      .filter(|h| host_filter().is_empty() || h.host == host_filter())
      .filter_map(|h| h.lists.get(bucket))
      .map(|l| l.total)
      .sum()
  };

  let cur_cr = change_request();
  let cur_snap = cur_cr.as_ref().and_then(|c| c.snapshot.clone());
  let cur_selected_summary = selected_url().and_then(|u| {
    filtered_items
      .iter()
      .find(|(_, item)| item.url == u)
      .map(|(_, item)| item.clone())
  });

  rsx! {
    div { class: "flex h-full flex-col gap-3 overflow-hidden",
      // Top filter & direct URL bar
      div { class: "flex flex-wrap items-center justify-between gap-2 rounded-md border border-border bg-card px-3 py-2 shrink-0",
        div { class: "flex flex-wrap items-center gap-1.5",
          for (bucket_key, zh_label, en_label) in [
            ("review-requested", "待我审查", "Review Requested"),
            ("authored", "我发起的", "Authored"),
            ("involved", "我参与的", "Involved"),
          ] {
            {
              let cnt = bucket_total(bucket_key);
              let active = active_bucket() == bucket_key;
              let label = if cnt > 0 {
                format!("{} ({cnt})", locale.pick(zh_label, en_label))
              } else {
                locale.pick(zh_label, en_label).to_string()
              };
              rsx! {
                Button {
                  key: "b-{bucket_key}",
                  variant: if active { ButtonVariant::Soft } else { ButtonVariant::Ghost },
                  size: ButtonSize::Xs,
                  class: "whitespace-nowrap shrink-0",
                  onclick: move |_| active_bucket.set(bucket_key.to_string()),
                  "{label}"
                }
              }
            }
          }
          div { class: "w-28",
            NativeSelect {
              size: NativeSelectSize::Sm,
              "aria-label": locale.pick("PR 状态筛选", "PR state filter"),
              on_value_change: move |v: String| state_filter.set(v),
              NativeSelectOption { value: "open", selected: state_filter() == "open", {locale.pick("进行中", "Open")} }
              NativeSelectOption { value: "merged", selected: state_filter() == "merged", {locale.pick("已合并", "Merged")} }
              NativeSelectOption { value: "closed", selected: state_filter() == "closed", {locale.pick("已关闭", "Closed")} }
            }
          }
          if !all_host_entries.is_empty() {
            div { class: "w-44",
              NativeSelect {
                size: NativeSelectSize::Sm,
                "aria-label": locale.pick("宿主机筛选", "Host filter"),
                on_value_change: move |v: String| host_filter.set(v),
                NativeSelectOption {
                  value: "",
                  selected: host_filter().is_empty(),
                  {locale.pick("全部宿主机", "All hosts")}
                }
                for (forge, host) in all_host_entries.iter() {
                  {
                    let tag = if forge == "gitlab" { "GitLab" } else { "GitHub" };
                    let opt_label = format!("[{tag}] {host}");
                    rsx! {
                      NativeSelectOption {
                        key: "hf-{forge}-{host}",
                        value: host.clone(),
                        selected: host_filter() == *host,
                        "{opt_label}"
                      }
                    }
                  }
                }
              }
            }
          }
        }

        div { class: "flex flex-wrap items-center gap-1.5",
          div { class: "w-56",
            Input {
              size: InputSize::Sm,
              value: direct_url_input(),
              placeholder: locale.pick("粘贴 PR / MR 链接直接打开...", "Paste PR / MR URL to open..."),
              on_value_change: move |v: String| direct_url_input.set(v),
            }
          }
          Button {
            size: ButtonSize::Xs,
            variant: ButtonVariant::Soft,
            class: "whitespace-nowrap shrink-0",
            disabled: direct_url_input().trim().is_empty(),
            onclick: move |_| {
              let raw = direct_url_input().trim().to_string();
              if raw.starts_with("https://") || raw.starts_with("http://") {
                selected_url.set(Some(raw));
                active_detail_tab.set(PrDetailTab::Overview);
              } else {
                state.notify(
                  BannerKind::Error,
                  locale.pick("请输入完整的 https:// PR 或 MR 链接", "Enter a full https:// PR or MR URL"),
                );
              }
            },
            {locale.pick("打开链接", "Open URL")}
          }
          Button {
            size: ButtonSize::Xs,
            variant: if show_host_manager() { ButtonVariant::Soft } else { ButtonVariant::Ghost },
            class: "whitespace-nowrap shrink-0",
            onclick: move |_| {
              let next = !show_host_manager();
              show_host_manager.set(next);
            },
            {locale.pick("宿主机与登录", "Hosts & Auth")}
          }
          Button {
            size: ButtonSize::Xs,
            variant: ButtonVariant::Ghost,
            class: "whitespace-nowrap shrink-0",
            onclick: move |_| {
              spawn(async move {
                if let Some(client) = state.client.peek().clone() {
                  let _ = client.forge_review_refresh().await;
                }
              });
            },
            if frame_now.reading {
              Spinner { size: SpinnerSize::Sm }
            }
            {locale.pick("刷新", "Refresh")}
          }
        }
      }

      if let Some(err) = list_error() {
        Alert { variant: AlertVariant::Destructive, style: AlertStyle::Soft,
          AlertDescription { "{err}" }
        }
      }

      // Collapsible Multi-Host & Self-Managed Enterprise GitLab Manager
      if show_host_manager() {
        div { class: "rounded-md border border-border bg-card p-3 space-y-3 shrink-0",
          div { class: "flex flex-wrap items-center justify-between gap-2",
            div { class: "space-y-0.5",
              div { class: "text-xs font-semibold text-foreground",
                {locale.pick("多平台宿主机与企业自托管 HTTPS 配置", "Forge Hosts & Self-Managed Enterprise HTTPS")}
              }
              div { class: "text-[11px] text-muted-foreground",
                {locale.pick(
                  "支持 GitHub.com、GitHub Enterprise、GitLab.com 与企业私有 HTTPS GitLab（含自定义端口与嵌套子组）；修改立即热生效，私有自签 CA 证书放置于服务端 $DSH_HOME/certs/*.crt。",
                  "Supports GitHub.com, GitHub Enterprise, GitLab.com, and self-managed HTTPS GitLab (custom ports & nested subgroups). Edits apply live without restart; place custom CA roots under $DSH_HOME/certs/*.crt.",
                )}
              }
            }
          }

          div { class: "grid grid-cols-1 gap-3 md:grid-cols-2",
            for (forge_id, title_zh, title_en, saved_sig) in [
              ("github", "GitHub / GHES (gh CLI)", "GitHub / GHES (gh CLI)", gh_saved_hosts),
              ("gitlab", "GitLab / 企业私有自托管 (glab CLI)", "GitLab / Self-Managed (glab CLI)", gl_saved_hosts),
            ] {
              {
                let saved_list = saved_sig();
                let live_list: Vec<String> = providers_now
                  .iter()
                  .find(|p| p.forge == forge_id)
                  .map(|p| p.hosts.clone())
                  .unwrap_or_else(|| saved_list.clone());
                let mut combined = saved_list.clone();
                for h in &live_list {
                  if !combined.contains(h) {
                    combined.push(h.clone());
                  }
                }
                let r_map = readiness_map();
                rsx! {
                  div { key: "hm-{forge_id}", class: "rounded border border-border/70 bg-muted/20 p-2.5 space-y-2",
                    div { class: "text-xs font-medium text-foreground",
                      {locale.pick(title_zh, title_en)}
                    }
                    div { class: "space-y-1.5",
                      for host in combined.iter() {
                        {
                          let r_key = format!("{forge_id}:{host}");
                          let readiness = r_map.get(&r_key).cloned();
                          let is_saved = saved_list.contains(host);
                          let can_remove = settings_writable() && is_saved && saved_list.len() > 1;
                          let h_probe = host.clone();
                          let f_probe = forge_id.to_string();
                          let h_rm = host.clone();
                          let f_rm = forge_id.to_string();
                          let saved_for_rm = saved_list.clone();
                          let cmd = readiness
                            .as_ref()
                            .and_then(|r| r.sign_in.as_ref().map(|s| s.command.clone()))
                            .unwrap_or_else(|| default_sign_in_command(forge_id, host));
                          let cmd_copy = cmd.clone();
                          rsx! {
                            div { key: "hrow-{r_key}", class: "rounded border border-border/50 bg-background px-2.5 py-1.5 space-y-1",
                              div { class: "flex flex-wrap items-center justify-between gap-2 text-xs",
                                div { class: "flex min-w-0 items-center gap-1.5",
                                  span { class: "truncate dsh-mono font-medium text-foreground", "{host}" }
                                  if !is_saved {
                                    Badge { variant: BadgeVariant::Secondary, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                                      {locale.pick("CLI 已登录", "CLI signed in")}
                                    }
                                  }
                                  if let Some(r) = &readiness {
                                    {
                                      let (bv, bl) = readiness_badge(&r.state, locale);
                                      rsx! {
                                        Badge { variant: bv, style: BadgeStyle::Soft, size: BadgeSize::Xs, "{bl}" }
                                      }
                                    }
                                  }
                                }
                                div { class: "flex items-center gap-1",
                                  Button {
                                    size: ButtonSize::Xs,
                                    variant: ButtonVariant::Ghost,
                                    disabled: probing_host().as_deref() == Some(r_key.as_str()),
                                    onclick: move |_| probe_host(f_probe.clone(), h_probe.clone()),
                                    {locale.pick("检测", "Probe")}
                                  }
                                  Button {
                                    size: ButtonSize::Xs,
                                    variant: ButtonVariant::Ghost,
                                    onclick: move |_| {
                                      copy_with_toast(
                                        cmd_copy.clone(),
                                        "已复制登录命令",
                                        "Copied sign-in command",
                                      );
                                    },
                                    {locale.pick("复制登录命令", "Copy login cmd")}
                                  }
                                  if can_remove {
                                    Button {
                                      size: ButtonSize::Xs,
                                      variant: ButtonVariant::Ghost,
                                      disabled: saving_hosts(),
                                      onclick: move |_| {
                                        let next: Vec<String> = saved_for_rm
                                          .iter()
                                          .filter(|item| *item != &h_rm)
                                          .cloned()
                                          .collect();
                                        save_provider_hosts(f_rm.clone(), next);
                                      },
                                      {locale.pick("移除", "Remove")}
                                    }
                                  }
                                }
                              }
                              if let Some(r) = &readiness {
                                if let Some(msg) = &r.message {
                                  if !msg.is_empty() && r.state != "ready" {
                                    div { class: "text-[11px] text-muted-foreground break-all", "{msg}" }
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

          if settings_writable() {
            div { class: "flex flex-wrap items-center gap-2 border-t border-border/60 pt-2",
              div { class: "w-36",
                NativeSelect {
                  size: NativeSelectSize::Sm,
                  "aria-label": locale.pick("选择平台类型", "Select forge platform"),
                  on_value_change: move |v: String| new_host_forge.set(v),
                  NativeSelectOption { value: "gitlab", selected: new_host_forge() == "gitlab", "GitLab" }
                  NativeSelectOption { value: "github", selected: new_host_forge() == "github", "GitHub / GHES" }
                }
              }
              div { class: "min-w-[220px] flex-1",
                Input {
                  size: InputSize::Sm,
                  value: new_host_input(),
                  placeholder: locale.pick(
                    "输入域名或 HTTPS 链接，如 gitlab.corp.example 或 https://git.corp:8443",
                    "Enter host or HTTPS URL, e.g. gitlab.corp.example or https://git.corp:8443",
                  ),
                  on_value_change: move |v: String| new_host_input.set(v),
                }
              }
              Button {
                size: ButtonSize::Sm,
                variant: ButtonVariant::Soft,
                disabled: saving_hosts() || new_host_input().trim().is_empty(),
                onclick: move |_| {
                  let Some(host) = normalize_forge_host(&new_host_input()) else {
                    state.notify(
                      BannerKind::Error,
                      locale.pick(
                        "宿主机格式无效，请输入域名或带端口主机名（如 gitlab.corp.example:8443）",
                        "Invalid host name. Enter a domain or host:port (e.g. gitlab.corp.example:8443).",
                      ),
                    );
                    return;
                  };
                  let target_forge = new_host_forge();
                  let other_hosts = if target_forge == "gitlab" {
                    gh_saved_hosts()
                  } else {
                    gl_saved_hosts()
                  };
                  if other_hosts.iter().any(|h| h.eq_ignore_ascii_case(&host)) {
                    state.notify(
                      BannerKind::Error,
                      locale.pick(
                        "该宿主机已被另一个 Forge 平台占用。",
                        "This host is already assigned to the other forge provider.",
                      ),
                    );
                    return;
                  }
                  let mut next = if target_forge == "gitlab" {
                    gl_saved_hosts()
                  } else {
                    gh_saved_hosts()
                  };
                  if next.iter().any(|h| h.eq_ignore_ascii_case(&host)) {
                    state.notify(
                      BannerKind::Info,
                      locale.pick("该宿主机已在列表中。", "Host is already configured."),
                    );
                    return;
                  }
                  next.push(host);
                  new_host_input.set(String::new());
                  save_provider_hosts(target_forge, next);
                },
                {locale.pick("添加并热生效", "Add Host Live")}
              }
            }
          }
        }
      }

      // Main Master-Detail Split Layout
      div { class: "grid min-h-0 flex-1 grid-cols-1 gap-3 overflow-hidden lg:grid-cols-12",
        // Left: PR / MR List Column
        div { class: "flex min-h-0 flex-col rounded-md border border-border bg-card lg:col-span-4 overflow-hidden",
          div { class: "border-b border-border p-2.5 shrink-0",
            Input {
              size: InputSize::Sm,
              value: search_text(),
              placeholder: locale.pick("过滤标题、仓库、编号或作者...", "Filter by title, repo, #number, or author..."),
              on_value_change: move |v: String| search_text.set(v),
            }
          }

          // Per-host auth / error hints
          for h in frame_now.hosts.iter() {
            if let Some(sign_in_cmd) = &h.sign_in {
              {
                let cmd_for_copy = sign_in_cmd.clone();
                let banner_title = if is_en {
                  format!("{} needs CLI sign-in", h.host)
                } else {
                  format!("{} 尚未登录 CLI", h.host)
                };
                rsx! {
                  div { key: "si-{h.forge}-{h.host}", class: "border-b border-border bg-amber-500/10 px-3 py-2 text-[11px] space-y-1 shrink-0",
                    div { class: "flex items-center justify-between gap-2",
                      span { class: "font-medium text-foreground", "{banner_title}" }
                      Button {
                        size: ButtonSize::Xs,
                        variant: ButtonVariant::Ghost,
                        onclick: move |_| {
                          copy_with_toast(
                            cmd_for_copy.clone(),
                            "已复制登录命令",
                            "Copied sign-in command",
                          );
                        },
                        {locale.pick("复制命令", "Copy cmd")}
                      }
                    }
                    div { class: "dsh-mono truncate text-muted-foreground", "{sign_in_cmd}" }
                  }
                }
              }
            }
          }

          div { class: "min-h-0 flex-1 overflow-y-auto divide-y divide-border/60",
            if filtered_items.is_empty() {
              div { class: "p-6 text-center text-xs text-muted-foreground space-y-1",
                div {
                  if frame_now.reading {
                    {locale.pick("正在拉取各宿主机 PR / MR 列表...", "Loading PR / MR lists from configured hosts...")}
                  } else {
                    {locale.pick("当前筛选条件下暂无 PR / MR。", "No PRs / MRs match the current filters.")}
                  }
                }
                div { class: "text-[11px]",
                  {locale.pick(
                    "也可在上方直接粘贴私有 GitLab MR 或 GitHub PR 链接打开审阅。",
                    "You can also paste any GitHub PR or self-managed GitLab MR URL above to open it directly.",
                  )}
                }
              }
            } else {
              for (forge, item) in filtered_items.iter() {
                {
                  let is_selected = selected_url().as_deref() == Some(item.url.as_str());
                  let row_cls = if is_selected {
                    "w-full text-left px-3 py-2.5 bg-primary/10 transition-colors"
                  } else {
                    "w-full text-left px-3 py-2.5 hover:bg-muted/50 transition-colors"
                  };
                  let url_click = item.url.clone();
                  let repo_label = format!(
                    "{}/{} #{}",
                    item.cr_ref.repository.owner, item.cr_ref.repository.name, item.cr_ref.number
                  );
                  let forge_tag = if forge == "gitlab" { "GL" } else { "GH" };
                  let (chk_var, chk_lbl) = check_state_badge(&item.checks_rollup, locale);
                  let updated_fmt = format_iso_short(&item.updated_at);
                  rsx! {
                    button {
                      key: "pr-{item.url}",
                      r#type: "button",
                      class: "{row_cls}",
                      onclick: move |_| {
                        selected_url.set(Some(url_click.clone()));
                      },
                      div { class: "flex items-center justify-between gap-1.5 text-[11px] text-muted-foreground",
                        div { class: "flex min-w-0 items-center gap-1.5",
                          Badge { variant: BadgeVariant::Secondary, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                            "{forge_tag}"
                          }
                          span { class: "truncate dsh-mono", "{repo_label}" }
                        }
                        span { class: "shrink-0 text-[10px]", "{updated_fmt}" }
                      }
                      div { class: "mt-1 line-clamp-2 text-xs font-medium text-foreground",
                        "{item.title}"
                      }
                      div { class: "mt-1.5 flex flex-wrap items-center gap-1.5 text-[10px]",
                        if item.draft {
                          Badge { variant: BadgeVariant::Secondary, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                            {locale.pick("草稿", "Draft")}
                          }
                        }
                        if item.checks_rollup != "none" && !item.checks_rollup.is_empty() {
                          Badge { variant: chk_var, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                            "CI: {chk_lbl}"
                          }
                        }
                        if let Some((rv_var, rv_lbl)) = review_decision_badge(&item.review_decision, locale) {
                          Badge { variant: rv_var, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                            "{rv_lbl}"
                          }
                        }
                        if let Some(author) = &item.author {
                          span { class: "text-muted-foreground", "@{author.login}" }
                        }
                        span { class: "ml-auto truncate text-muted-foreground/80", "{item.cr_ref.repository.host}" }
                      }
                    }
                  }
                }
              }
            }
          }
        }

        // Right: Selected PR / MR Detail Workbench
        div { class: "flex min-h-0 flex-col rounded-md border border-border bg-card lg:col-span-8 overflow-hidden",
          if let Some(active_url) = selected_url() {
            {
              let title_text = cur_snap
                .as_ref()
                .map(|s| s.title.clone())
                .or_else(|| cur_selected_summary.as_ref().map(|s| s.title.clone()))
                .unwrap_or_else(|| active_url.clone());
              let repo_meta = cur_snap
                .as_ref()
                .map(|s| {
                  format!(
                    "{}/{}/{} #{}",
                    s.cr_ref.repository.host,
                    s.cr_ref.repository.owner,
                    s.cr_ref.repository.name,
                    s.cr_ref.number
                  )
                })
                .or_else(|| {
                  cur_selected_summary.as_ref().map(|s| {
                    format!(
                      "{}/{}/{} #{}",
                      s.cr_ref.repository.host,
                      s.cr_ref.repository.owner,
                      s.cr_ref.repository.name,
                      s.cr_ref.number
                    )
                  })
                })
                .unwrap_or_default();
              let branch_meta = cur_snap
                .as_ref()
                .map(|s| format!("{} -> {}", s.head_branch, s.base_branch))
                .unwrap_or_default();
              let url_poll = active_url.clone();
              let url_copy = active_url.clone();
              let url_cite = active_url.clone();
              let snap_for_cite = cur_snap.clone();
              let sum_for_cite = cur_selected_summary.clone();
              let diff_files_count = diff_data().as_ref().map(|d| d.files.len()).unwrap_or(0);
              let checks_count = cur_snap.as_ref().map(|s| s.checks.len()).unwrap_or(0);
              let commits_count = commits_data().as_ref().map(|c| c.commits.len()).unwrap_or(0);
              rsx! {
                // Header card
                div { class: "border-b border-border bg-muted/20 p-3 space-y-2 shrink-0",
                  div { class: "flex flex-wrap items-start justify-between gap-2",
                    div { class: "min-w-0 space-y-1",
                      if !repo_meta.is_empty() {
                        div { class: "dsh-mono text-[11px] text-muted-foreground", "{repo_meta}" }
                      }
                      h2 { class: "text-sm font-semibold text-foreground break-words", "{title_text}" }
                      if let Some(snap) = &cur_snap {
                        div { class: "flex flex-wrap items-center gap-1.5 text-[11px]",
                          Badge {
                            variant: match snap.state.as_str() {
                              "merged" => BadgeVariant::Default,
                              "closed" => BadgeVariant::Destructive,
                              _ => BadgeVariant::Success,
                            },
                            style: BadgeStyle::Soft,
                            size: BadgeSize::Xs,
                            "{snap.state}"
                          }
                          if snap.draft {
                            Badge { variant: BadgeVariant::Secondary, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                              {locale.pick("草稿", "Draft")}
                            }
                          }
                          span { class: "dsh-mono text-muted-foreground", "{branch_meta}" }
                          span { class: "dsh-mono text-emerald-600 dark:text-emerald-400", "+{snap.additions}" }
                          span { class: "dsh-mono text-destructive", "-{snap.deletions}" }
                          if snap.mergeability == "conflicting" {
                            Badge { variant: BadgeVariant::Destructive, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                              {locale.pick("存在冲突", "Conflicts")}
                            }
                          }
                          if snap.unresolved_threads > 0 {
                            Badge { variant: BadgeVariant::Warning, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                              if is_en {
                                "{snap.unresolved_threads} unresolved"
                              } else {
                                "{snap.unresolved_threads} 处未解决"
                              }
                            }
                          }
                        }
                      }
                    }

                    div { class: "flex flex-wrap items-center gap-1.5 shrink-0",
                      Button {
                        size: ButtonSize::Xs,
                        variant: ButtonVariant::Soft,
                        class: "whitespace-nowrap shrink-0",
                        onclick: move |_| {
                          let snippet = format_pr_chat_citation(
                            &url_cite,
                            snap_for_cite.as_ref(),
                            sum_for_cite.as_ref(),
                            locale,
                          );
                          cite_to_chat(&session_for_cite_pr, snippet);
                        },
                        {locale.pick("引用 PR/MR 到会话", "Cite PR/MR to Chat")}
                      }
                      Button {
                        size: ButtonSize::Xs,
                        variant: ButtonVariant::Ghost,
                        class: "whitespace-nowrap shrink-0",
                        onclick: move |_| {
                          copy_with_toast(url_copy.clone(), "已复制链接", "Copied URL");
                        },
                        {locale.pick("复制链接", "Copy URL")}
                      }
                      Button {
                        size: ButtonSize::Xs,
                        variant: ButtonVariant::Ghost,
                        class: "whitespace-nowrap shrink-0",
                        onclick: move |_| {
                          let u = url_poll.clone();
                          detail_reload_tick.set(detail_reload_tick().saturating_add(1));
                          spawn(async move {
                            if let Some(client) = state.client.peek().clone() {
                              let _ = client.forge_review_poll(u).await;
                            }
                          });
                        },
                        {locale.pick("刷新", "Poll")}
                      }
                    }
                  }

                  // State / Auto-Merge / Merge Action Bar
                  if let Some(snap) = &cur_snap {
                    if snap.state != "merged" {
                      div { class: "flex flex-wrap items-center gap-1.5 border-t border-border/50 pt-2",
                        if let Some(changes) = &snap.state_changes {
                          for ch in changes.iter() {
                            {
                              let ch_val = ch.clone();
                              let u_act = active_url.clone();
                              let ch_lbl = match ch.as_str() {
                                "ready" => locale.pick("标记就绪", "Mark Ready"),
                                "draft" => locale.pick("转为草稿", "Convert to Draft"),
                                "close" => locale.pick("关闭", "Close"),
                                "reopen" => locale.pick("重新打开", "Reopen"),
                                _ => ch.as_str(),
                              };
                              rsx! {
                                Button {
                                  key: "sc-{ch}",
                                  size: ButtonSize::Xs,
                                  variant: ButtonVariant::Ghost,
                                  disabled: action_busy(),
                                  onclick: move |_| {
                                    let u = u_act.clone();
                                    let c = ch_val.clone();
                                    action_busy.set(true);
                                    spawn(async move {
                                      if let Some(client) = state.client.peek().clone() {
                                        let loc = *state.locale.peek();
                                        match client.forge_review_change_state(u.clone(), c).await {
                                          Ok(()) => {
                                            let _ = client.forge_review_poll(u).await;
                                            state.notify(BannerKind::Success, loc.pick("状态已更新", "State updated"));
                                          }
                                          Err(err) => state.notify(BannerKind::Error, err.to_string()),
                                        }
                                      }
                                      action_busy.set(false);
                                    });
                                  },
                                  "{ch_lbl}"
                                }
                              }
                            }
                          }
                        }

                        if !snap.branch_updates.is_empty() {
                          {
                            let update_m = snap.branch_updates[0].clone();
                            let u_upd = active_url.clone();
                            let head_upd = snap.head_sha.clone();
                            rsx! {
                              Button {
                                size: ButtonSize::Xs,
                                variant: ButtonVariant::Ghost,
                                disabled: action_busy(),
                                onclick: move |_| {
                                  let u = u_upd.clone();
                                  let m = update_m.clone();
                                  let sha = head_upd.clone();
                                  action_busy.set(true);
                                  spawn(async move {
                                    if let Some(client) = state.client.peek().clone() {
                                      let loc = *state.locale.peek();
                                      match client.forge_review_update_branch(u.clone(), m, sha).await {
                                        Ok(()) => {
                                          let _ = client.forge_review_poll(u).await;
                                          state.notify(BannerKind::Success, loc.pick("已触发分支同步", "Branch update requested"));
                                        }
                                        Err(err) => state.notify(BannerKind::Error, err.to_string()),
                                      }
                                    }
                                    action_busy.set(false);
                                  });
                                },
                                {locale.pick("同步基础分支", "Update Branch")}
                              }
                            }
                          }
                        }

                        if let Some(am) = &snap.auto_merge {
                          if am.can_enable || am.can_disable {
                            {
                              let enabling = !am.enabled && am.can_enable;
                              let u_am = active_url.clone();
                              let head_am = snap.head_sha.clone();
                              rsx! {
                                Button {
                                  size: ButtonSize::Xs,
                                  variant: ButtonVariant::Ghost,
                                  disabled: action_busy(),
                                  onclick: move |_| {
                                    let u = u_am.clone();
                                    let sha = head_am.clone();
                                    let req = if enabling {
                                      AutoMergeRequest::enable(merge_method(), sha)
                                    } else {
                                      AutoMergeRequest::disable()
                                    };
                                    action_busy.set(true);
                                    spawn(async move {
                                      if let Some(client) = state.client.peek().clone() {
                                        let loc = *state.locale.peek();
                                        match client.forge_review_set_auto_merge(u.clone(), req).await {
                                          Ok(()) => {
                                            let _ = client.forge_review_poll(u).await;
                                            state.notify(
                                              BannerKind::Success,
                                              if enabling {
                                                loc.pick("已开启自动合并", "Auto-merge enabled")
                                              } else {
                                                loc.pick("已关闭自动合并", "Auto-merge disabled")
                                              },
                                            );
                                          }
                                          Err(err) => state.notify(BannerKind::Error, err.to_string()),
                                        }
                                      }
                                      action_busy.set(false);
                                    });
                                  },
                                  if enabling {
                                    {locale.pick("开启自动合并", "Enable Auto-Merge")}
                                  } else {
                                    {locale.pick("取消自动合并", "Disable Auto-Merge")}
                                  }
                                }
                              }
                            }
                          }
                        }

                        if snap.state == "open" && !snap.merge_methods.is_empty() {
                          div { class: "ml-auto flex items-center gap-1.5",
                            div { class: "w-28",
                              NativeSelect {
                                size: NativeSelectSize::Sm,
                                "aria-label": locale.pick("合并策略", "Merge method"),
                                on_value_change: move |v: String| {
                                  merge_method.set(v);
                                  merge_armed.set(false);
                                },
                                for m in snap.merge_methods.iter() {
                                  NativeSelectOption {
                                    key: "mm-{m}",
                                    value: m.clone(),
                                    selected: merge_method() == *m,
                                    "{m}"
                                  }
                                }
                              }
                            }
                            {
                              let u_merge = active_url.clone();
                              let head_merge = snap.head_sha.clone();
                              rsx! {
                                Button {
                                  size: ButtonSize::Xs,
                                  variant: if merge_armed() { ButtonVariant::Destructive } else { ButtonVariant::Soft },
                                  disabled: action_busy() || !snap.merge_ready,
                                  onclick: move |_| {
                                    if !merge_armed() {
                                      merge_armed.set(true);
                                      return;
                                    }
                                    merge_armed.set(false);
                                    let u = u_merge.clone();
                                    let m = merge_method();
                                    let sha = head_merge.clone();
                                    action_busy.set(true);
                                    spawn(async move {
                                      if let Some(client) = state.client.peek().clone() {
                                        let loc = *state.locale.peek();
                                        match client.forge_review_merge(u.clone(), m, sha).await {
                                          Ok(()) => {
                                            let _ = client.forge_review_poll(u).await;
                                            let _ = client.forge_review_refresh().await;
                                            state.notify(BannerKind::Success, loc.pick("已合并该合并请求", "Merged change request"));
                                          }
                                          Err(err) => state.notify(BannerKind::Error, err.to_string()),
                                        }
                                      }
                                      action_busy.set(false);
                                    });
                                  },
                                  if merge_armed() {
                                    {locale.pick("再次点击确认合并", "Confirm Merge")}
                                  } else {
                                    {locale.pick("合并", "Merge")}
                                  }
                                }
                              }
                            }
                          }
                        }
                      }
                    }
                  }

                  // Sub-tabs navigation
                  div { class: "flex flex-wrap items-center gap-1 pt-1",
                    Button {
                      size: ButtonSize::Xs,
                      variant: if active_detail_tab() == PrDetailTab::Overview { ButtonVariant::Soft } else { ButtonVariant::Ghost },
                      onclick: move |_| active_detail_tab.set(PrDetailTab::Overview),
                      {locale.pick("概览与讨论", "Overview")}
                    }
                    Button {
                      size: ButtonSize::Xs,
                      variant: if active_detail_tab() == PrDetailTab::Changes { ButtonVariant::Soft } else { ButtonVariant::Ghost },
                      onclick: move |_| active_detail_tab.set(PrDetailTab::Changes),
                      if diff_files_count > 0 {
                        if is_en { "Changes ({diff_files_count})" } else { "代码变更 ({diff_files_count})" }
                      } else {
                        {locale.pick("代码变更", "Changes")}
                      }
                    }
                    Button {
                      size: ButtonSize::Xs,
                      variant: if active_detail_tab() == PrDetailTab::Checks { ButtonVariant::Soft } else { ButtonVariant::Ghost },
                      onclick: move |_| active_detail_tab.set(PrDetailTab::Checks),
                      if checks_count > 0 {
                        if is_en { "Checks ({checks_count})" } else { "CI 检查 ({checks_count})" }
                      } else {
                        {locale.pick("CI 检查", "Checks")}
                      }
                    }
                    Button {
                      size: ButtonSize::Xs,
                      variant: if active_detail_tab() == PrDetailTab::Commits { ButtonVariant::Soft } else { ButtonVariant::Ghost },
                      onclick: move |_| active_detail_tab.set(PrDetailTab::Commits),
                      if commits_count > 0 {
                        if is_en { "Commits ({commits_count})" } else { "提交 ({commits_count})" }
                      } else {
                        {locale.pick("提交", "Commits")}
                      }
                    }
                    if detail_loading() {
                      Spinner { size: SpinnerSize::Sm }
                    }
                  }
                }

                // Detail Tab Body
                div { class: "min-h-0 flex-1 overflow-y-auto p-3 space-y-4",
                  if let Some(err) = detail_error() {
                    Alert { variant: AlertVariant::Destructive, style: AlertStyle::Soft,
                      AlertDescription { "{err}" }
                    }
                  }

                  match active_detail_tab() {
                    PrDetailTab::Overview => rsx! {
                      // Labels & Reviewers Summary
                      if let Some(desc) = description() {
                        if !desc.labels.is_empty() {
                          div { class: "flex flex-wrap items-center gap-1.5",
                            for lbl in desc.labels.iter() {
                              Badge { key: "lbl-{lbl.name}", variant: BadgeVariant::Secondary, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                                "{lbl.name}"
                              }
                            }
                          }
                        }
                        div { class: "rounded-md border border-border p-3",
                          div { class: "mb-2 text-xs font-semibold text-foreground",
                            {locale.pick("描述", "Description")}
                          }
                          if desc.body.trim().is_empty() {
                            div { class: "text-xs text-muted-foreground",
                              {locale.pick("作者未填写描述。", "No description provided.")}
                            }
                          } else {
                            MarkdownView { content: desc.body.clone() }
                          }
                        }
                      }

                      if let Some(snap) = &cur_snap {
                        if !snap.reviewers.is_empty() {
                          div { class: "rounded-md border border-border p-3 space-y-2",
                            div { class: "text-xs font-semibold text-foreground",
                              {locale.pick("评审人", "Reviewers")}
                            }
                            div { class: "flex flex-wrap gap-2",
                              for r in snap.reviewers.iter() {
                                div { key: "rev-{r.login}", class: "flex items-center gap-1.5 rounded border border-border/60 bg-muted/30 px-2 py-1 text-xs",
                                  span { class: "font-medium", "@{r.login}" }
                                  if let Some(v) = &r.verdict {
                                    Badge {
                                      variant: match v.as_str() {
                                        "approved" => BadgeVariant::Success,
                                        "changes-requested" => BadgeVariant::Destructive,
                                        _ => BadgeVariant::Secondary,
                                      },
                                      style: BadgeStyle::Soft,
                                      size: BadgeSize::Xs,
                                      "{v}"
                                    }
                                  } else if r.requested {
                                    Badge { variant: BadgeVariant::Warning, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                                      {locale.pick("待评审", "Requested")}
                                    }
                                  }
                                }
                              }
                            }
                          }
                        }
                      }

                      // Activity Timeline
                      if let Some(act) = activity() {
                        div { class: "space-y-2",
                          div { class: "text-xs font-semibold text-foreground",
                            {locale.pick("讨论与活动记录", "Activity & Comments")}
                          }
                          if act.items.is_empty() {
                            div { class: "rounded-md border border-dashed border-border p-4 text-xs text-muted-foreground",
                              {locale.pick("暂无活动记录。", "No activity yet.")}
                            }
                          } else {
                            for (idx, ev) in act.items.iter().enumerate() {
                              {
                                let actor_name = ev
                                  .actor
                                  .as_ref()
                                  .map(|a| format!("@{}", a.login))
                                  .unwrap_or_else(|| locale.pick("系统", "system").to_string());
                                let at_fmt = format_iso_short(&ev.at);
                                rsx! {
                                  div { key: "act-{idx}", class: "rounded-md border border-border/70 bg-muted/15 p-2.5 space-y-1.5 text-xs",
                                    div { class: "flex items-center justify-between gap-2 text-[11px] text-muted-foreground",
                                      div { class: "flex items-center gap-1.5",
                                        span { class: "font-medium text-foreground", "{actor_name}" }
                                        Badge { variant: BadgeVariant::Secondary, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                                          "{ev.kind}"
                                        }
                                        if let Some(v) = &ev.verdict {
                                          Badge { variant: BadgeVariant::Default, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                                            "{v}"
                                          }
                                        }
                                      }
                                      span { "{at_fmt}" }
                                    }
                                    if let Some(body) = &ev.body {
                                      if !body.trim().is_empty() {
                                        MarkdownView { content: body.clone() }
                                      }
                                    } else if let Some(title) = &ev.title {
                                      div { class: "dsh-mono text-[11px] text-foreground",
                                        if let Some(sha) = &ev.sha {
                                          "{sha} — {title}"
                                        } else {
                                          "{title}"
                                        }
                                      }
                                    } else if let Some(txt) = &ev.text {
                                      div { class: "text-foreground/90", "{txt}" }
                                    }
                                  }
                                }
                              }
                            }
                          }

                          if act.viewer_can_comment {
                            div { class: "rounded-md border border-border p-3 space-y-2",
                              div { class: "text-xs font-medium text-foreground",
                                {locale.pick("发表评论", "Add a comment")}
                              }
                              Textarea {
                                size: TextareaSize::Sm,
                                value: comment_draft(),
                                placeholder: locale.pick("支持 Markdown 格式评论...", "Write a Markdown comment..."),
                                on_value_change: move |v: String| comment_draft.set(v),
                              }
                              div { class: "flex justify-end",
                                {
                                  let u_cmt = active_url.clone();
                                  rsx! {
                                    Button {
                                      size: ButtonSize::Sm,
                                      variant: ButtonVariant::Soft,
                                      disabled: action_busy() || comment_draft().trim().is_empty(),
                                      onclick: move |_| {
                                        let u = u_cmt.clone();
                                        let body = comment_draft().trim().to_string();
                                        if body.is_empty() {
                                          return;
                                        }
                                        action_busy.set(true);
                                        spawn(async move {
                                          if let Some(client) = state.client.peek().clone() {
                                            let loc = *state.locale.peek();
                                            match client.forge_review_comment(u.clone(), body).await {
                                              Ok(()) => {
                                                comment_draft.set(String::new());
                                                if let Ok(a) = client.forge_review_activity(u).await {
                                                  activity.set(a);
                                                }
                                                state.notify(BannerKind::Success, loc.pick("评论已发表", "Comment posted"));
                                              }
                                              Err(err) => state.notify(BannerKind::Error, err.to_string()),
                                            }
                                          }
                                          action_busy.set(false);
                                        });
                                      },
                                      {locale.pick("发送评论", "Post Comment")}
                                    }
                                  }
                                }
                              }
                            }
                          }
                        }
                      }
                    },

                    PrDetailTab::Changes => rsx! {
                      if let Some(df) = diff_data() {
                        UnifiedSplitDiffView {
                          files: forge_diff_to_git_diff_files(&df.files),
                          truncated: false,
                          on_insert_file_diff: move |file: GitDiffFile| {
                            cite_to_chat(
                              &session_for_cite_diff,
                              format_file_diff_chat_citation(&file, locale),
                            );
                          },
                        }
                      } else {
                        div { class: "rounded-md border border-dashed border-border p-6 text-center text-xs text-muted-foreground",
                          {locale.pick("暂无可展示的 Diff 内容。", "No diff loaded for this change request.")}
                        }
                      }

                      // Review Threads & Submit Review Panel
                      if let Some(rd) = threads_data() {
                        div { class: "space-y-3 border-t border-border pt-3",
                          div { class: "flex items-center justify-between gap-2",
                            div { class: "text-xs font-semibold text-foreground",
                              if is_en {
                                "Review Threads ({rd.threads.len()})"
                              } else {
                                "行级评审讨论 ({rd.threads.len()})"
                              }
                            }
                          }

                          for thr in rd.threads.iter() {
                            {
                              let tid = thr.id.clone();
                              let head_for_thr = rd.head_sha.clone();
                              let loc_info = if let Some(cur) = &thr.current {
                                format!("{}:{}-{} ({})", thr.path, cur.start_line, cur.end_line, thr.side)
                              } else if let Some(orig) = &thr.original {
                                format!("{}:{}-{} ({})", thr.path, orig.start_line, orig.end_line, thr.side)
                              } else {
                                thr.path.clone()
                              };
                              let draft_val = reply_drafts().get(&tid).cloned().unwrap_or_default();
                              let tid_input = tid.clone();
                              let tid_reply = tid.clone();
                              let tid_resolve = tid.clone();
                              let head_reply = head_for_thr.clone();
                              let head_resolve = head_for_thr.clone();
                              let u_reply = active_url.clone();
                              let u_resolve = active_url.clone();
                              let next_resolved = !thr.resolved;
                              rsx! {
                                div { key: "thr-{thr.id}", class: "rounded-md border border-border bg-muted/15 p-3 space-y-2 text-xs",
                                  div { class: "flex flex-wrap items-center justify-between gap-2",
                                    div { class: "flex items-center gap-1.5 min-w-0",
                                      span { class: "dsh-mono truncate font-medium text-foreground", "{loc_info}" }
                                      if thr.resolved {
                                        Badge { variant: BadgeVariant::Success, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                                          {locale.pick("已解决", "Resolved")}
                                        }
                                      } else {
                                        Badge { variant: BadgeVariant::Warning, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                                          {locale.pick("待处理", "Open")}
                                        }
                                      }
                                    }
                                    if thr.viewer_can_resolve {
                                      Button {
                                        size: ButtonSize::Xs,
                                        variant: ButtonVariant::Ghost,
                                        disabled: action_busy(),
                                        onclick: move |_| {
                                          let u = u_resolve.clone();
                                          let head = head_resolve.clone();
                                          let id = tid_resolve.clone();
                                          action_busy.set(true);
                                          spawn(async move {
                                            if let Some(client) = state.client.peek().clone() {
                                              let loc = *state.locale.peek();
                                              let w = ForgeReviewWrite {
                                                head_sha: head.clone(),
                                                action: ForgeReviewWriteAction::Resolve {
                                                  thread: id,
                                                  resolved: next_resolved,
                                                },
                                              };
                                              match client.forge_review_thread_write(u.clone(), w).await {
                                                Ok(res) if res.ok => {
                                                  if let Ok(fresh) = client.forge_review_threads(u, head, true).await {
                                                    threads_data.set(Some(fresh));
                                                  }
                                                  state.notify(BannerKind::Success, loc.pick("线程状态已更新", "Thread updated"));
                                                }
                                                Ok(res) => state.notify(BannerKind::Error, res.message.unwrap_or_else(|| "write rejected".to_string())),
                                                Err(err) => state.notify(BannerKind::Error, err.to_string()),
                                              }
                                            }
                                            action_busy.set(false);
                                          });
                                        },
                                        if thr.resolved {
                                          {locale.pick("重新打开", "Unresolve")}
                                        } else {
                                          {locale.pick("标记已解决", "Resolve")}
                                        }
                                      }
                                    }
                                  }

                                  div { class: "space-y-2",
                                    for c in thr.comments.iter() {
                                      {
                                        let c_author = c
                                          .author
                                          .as_ref()
                                          .map(|a| format!("@{}", a.login))
                                          .unwrap_or_else(|| "unknown".to_string());
                                        let c_at = format_iso_short(&c.created_at);
                                        rsx! {
                                          div { key: "tc-{c.id}", class: "rounded border border-border/60 bg-background p-2 space-y-1",
                                            div { class: "flex items-center justify-between text-[11px] text-muted-foreground",
                                              span { class: "font-medium text-foreground", "{c_author}" }
                                              span { "{c_at}" }
                                            }
                                            MarkdownView { content: c.body.clone() }
                                          }
                                        }
                                      }
                                    }
                                  }

                                  if thr.viewer_can_reply {
                                    div { class: "flex items-center gap-2 pt-1",
                                      div { class: "flex-1",
                                        Input {
                                          size: InputSize::Sm,
                                          value: draft_val.clone(),
                                          placeholder: locale.pick("回复该评审线程...", "Reply to this thread..."),
                                          on_value_change: move |v: String| {
                                            reply_drafts.write().insert(tid_input.clone(), v);
                                          },
                                        }
                                      }
                                      Button {
                                        size: ButtonSize::Xs,
                                        variant: ButtonVariant::Soft,
                                        disabled: action_busy() || draft_val.trim().is_empty(),
                                        onclick: move |_| {
                                          let body = reply_drafts()
                                            .get(&tid_reply)
                                            .cloned()
                                            .unwrap_or_default()
                                            .trim()
                                            .to_string();
                                          if body.is_empty() {
                                            return;
                                          }
                                          let u = u_reply.clone();
                                          let head = head_reply.clone();
                                          let id = tid_reply.clone();
                                          action_busy.set(true);
                                          spawn(async move {
                                            if let Some(client) = state.client.peek().clone() {
                                              let loc = *state.locale.peek();
                                              let w = ForgeReviewWrite {
                                                head_sha: head.clone(),
                                                action: ForgeReviewWriteAction::Reply {
                                                  thread: id.clone(),
                                                  body,
                                                  pending: false,
                                                },
                                              };
                                              match client.forge_review_thread_write(u.clone(), w).await {
                                                Ok(res) if res.ok => {
                                                  reply_drafts.write().remove(&id);
                                                  if let Ok(fresh) = client.forge_review_threads(u, head, true).await {
                                                    threads_data.set(Some(fresh));
                                                  }
                                                  state.notify(BannerKind::Success, loc.pick("已回复评审线程", "Reply posted"));
                                                }
                                                Ok(res) => state.notify(BannerKind::Error, res.message.unwrap_or_else(|| "reply rejected".to_string())),
                                                Err(err) => state.notify(BannerKind::Error, err.to_string()),
                                              }
                                            }
                                            action_busy.set(false);
                                          });
                                        },
                                        {locale.pick("回复", "Reply")}
                                      }
                                    }
                                  }
                                }
                              }
                            }
                          }

                          if rd.viewer_can_review && !rd.review_events.is_empty() {
                            div { class: "rounded-md border border-border p-3 space-y-2",
                              div { class: "flex flex-wrap items-center justify-between gap-2",
                                div { class: "text-xs font-semibold text-foreground",
                                  {locale.pick("提交整体评审结论", "Submit Review")}
                                }
                                div { class: "w-44",
                                  NativeSelect {
                                    size: NativeSelectSize::Sm,
                                    "aria-label": locale.pick("评审结论", "Review verdict"),
                                    on_value_change: move |v: String| review_event.set(v),
                                    for ev in rd.review_events.iter() {
                                      NativeSelectOption {
                                        key: "rev-ev-{ev}",
                                        value: ev.clone(),
                                        selected: review_event() == *ev,
                                        match ev.as_str() {
                                          "approve" => locale.pick("批准 (Approve)", "Approve"),
                                          "request-changes" => locale.pick("要求修改 (Request Changes)", "Request Changes"),
                                          _ => locale.pick("仅评论 (Comment)", "Comment"),
                                        }
                                      }
                                    }
                                  }
                                }
                              }
                              Textarea {
                                size: TextareaSize::Sm,
                                value: review_body_draft(),
                                placeholder: locale.pick("输入评审总结（Approve 可留空）...", "Review summary (optional for Approve)..."),
                                on_value_change: move |v: String| review_body_draft.set(v),
                              }
                              div { class: "flex justify-end",
                                {
                                  let u_sub = active_url.clone();
                                  let head_sub = rd.head_sha.clone();
                                  rsx! {
                                    Button {
                                      size: ButtonSize::Sm,
                                      variant: ButtonVariant::Soft,
                                      disabled: action_busy(),
                                      onclick: move |_| {
                                        let u = u_sub.clone();
                                        let head = head_sub.clone();
                                        let ev = review_event();
                                        let body = review_body_draft().trim().to_string();
                                        action_busy.set(true);
                                        spawn(async move {
                                          if let Some(client) = state.client.peek().clone() {
                                            let loc = *state.locale.peek();
                                            let req = ForgeReviewRequest {
                                              head_sha: head.clone(),
                                              action: ForgeReviewRequestAction::Review {
                                                event: ev,
                                                body,
                                                comments: vec![],
                                              },
                                            };
                                            match client.forge_review_submit(u.clone(), req).await {
                                              Ok(res) if res.ok => {
                                                review_body_draft.set(String::new());
                                                let _ = client.forge_review_poll(u.clone()).await;
                                                if let Ok(fresh) = client.forge_review_threads(u, head, true).await {
                                                  threads_data.set(Some(fresh));
                                                }
                                                state.notify(BannerKind::Success, loc.pick("评审已提交", "Review submitted"));
                                              }
                                              Ok(res) => state.notify(BannerKind::Error, res.message.unwrap_or_else(|| "review rejected".to_string())),
                                              Err(err) => state.notify(BannerKind::Error, err.to_string()),
                                            }
                                          }
                                          action_busy.set(false);
                                        });
                                      },
                                      {locale.pick("提交评审", "Submit Review")}
                                    }
                                  }
                                }
                              }
                            }
                          }
                        }
                      }
                    },

                    PrDetailTab::Checks => rsx! {
                      if let Some(snap) = &cur_snap {
                        div { class: "space-y-3",
                          div { class: "flex flex-wrap items-center justify-between gap-2",
                            div { class: "flex items-center gap-2 text-xs",
                              {
                                let (bv, bl) = check_state_badge(&snap.checks_rollup, locale);
                                rsx! {
                                  span { class: "font-medium text-foreground", {locale.pick("汇总状态：", "Rollup:")} }
                                  Badge { variant: bv, style: BadgeStyle::Soft, size: BadgeSize::Xs, "{bl}" }
                                }
                              }
                            }
                            div { class: "flex items-center gap-1.5",
                              if snap.checks_truncated {
                                {
                                  let u_chk = active_url.clone();
                                  let h_chk = snap.head_sha.clone();
                                  rsx! {
                                    Button {
                                      size: ButtonSize::Xs,
                                      variant: ButtonVariant::Ghost,
                                      onclick: move |_| {
                                        let u = u_chk.clone();
                                        let h = h_chk.clone();
                                        spawn(async move {
                                          if let Some(client) = state.client.peek().clone()
                                            && let Ok(full_snap) = client.forge_review_checks(u, h).await
                                          {
                                            let existing = change_request.peek().clone();
                                            if let Some(mut cr) = existing {
                                              cr.snapshot = Some(full_snap);
                                              change_request.set(Some(cr));
                                            }
                                          }
                                        });
                                      },
                                      {locale.pick("加载全部检查", "Load All Checks")}
                                    }
                                  }
                                }
                              }
                              if snap.can_rerun_checks {
                                {
                                  let u_rr = active_url.clone();
                                  let h_rr = snap.head_sha.clone();
                                  rsx! {
                                    Button {
                                      size: ButtonSize::Xs,
                                      variant: ButtonVariant::Soft,
                                      disabled: action_busy(),
                                      onclick: move |_| {
                                        let u = u_rr.clone();
                                        let h = h_rr.clone();
                                        action_busy.set(true);
                                        spawn(async move {
                                          if let Some(client) = state.client.peek().clone() {
                                            let loc = *state.locale.peek();
                                            match client.forge_review_rerun_checks(u.clone(), h).await {
                                              Ok(()) => {
                                                let _ = client.forge_review_poll(u).await;
                                                state.notify(BannerKind::Success, loc.pick("已重跑失败检查", "Rerunning failed checks"));
                                              }
                                              Err(err) => state.notify(BannerKind::Error, err.to_string()),
                                            }
                                          }
                                          action_busy.set(false);
                                        });
                                      },
                                      {locale.pick("重跑失败检查", "Rerun Failed Checks")}
                                    }
                                  }
                                }
                              }
                            }
                          }

                          if snap.checks.is_empty() {
                            div { class: "rounded-md border border-dashed border-border p-6 text-center text-xs text-muted-foreground",
                              {locale.pick("该提交暂无 CI Checks / Pipeline 记录。", "No CI checks or pipeline jobs reported.")}
                            }
                          } else {
                            div { class: "divide-y divide-border/60 rounded-md border border-border",
                              for (idx, chk) in snap.checks.iter().enumerate() {
                                {
                                  let (bv, bl) = check_state_badge(&chk.state, locale);
                                  let chk_url = chk.url.clone();
                                  rsx! {
                                    div { key: "chk-{idx}", class: "flex flex-wrap items-center justify-between gap-2 px-3 py-2 text-xs",
                                      div { class: "min-w-0 space-y-0.5",
                                        div { class: "flex items-center gap-2",
                                          Badge { variant: bv, style: BadgeStyle::Soft, size: BadgeSize::Xs, "{bl}" }
                                          span { class: "font-medium text-foreground break-all", "{chk.name}" }
                                        }
                                        if let Some(wf) = &chk.workflow {
                                          div { class: "text-[11px] text-muted-foreground", "{wf}" }
                                        }
                                      }
                                      if let Some(u) = chk_url {
                                        Button {
                                          size: ButtonSize::Xs,
                                          variant: ButtonVariant::Ghost,
                                          onclick: move |_| {
                                            copy_with_toast(
                                              u.clone(),
                                              "已复制检查链接",
                                              "Copied check URL",
                                            );
                                          },
                                          {locale.pick("复制链接", "Copy URL")}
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
                    },

                    PrDetailTab::Commits => rsx! {
                      if let Some(cl) = commits_data() {
                        if cl.commits.is_empty() {
                          div { class: "rounded-md border border-dashed border-border p-6 text-center text-xs text-muted-foreground",
                            {locale.pick("暂无提交记录。", "No commits reported.")}
                          }
                        } else {
                          div { class: "divide-y divide-border/60 rounded-md border border-border",
                            for c in cl.commits.iter() {
                              {
                                let short_sha = if c.sha.len() >= 8 { &c.sha[..8] } else { c.sha.as_str() };
                                let author_txt = c.author.as_deref().unwrap_or("-");
                                let at_txt = format_iso_short(&c.authored_at);
                                rsx! {
                                  div { key: "cm-{c.sha}", class: "flex flex-wrap items-center justify-between gap-2 px-3 py-2 text-xs",
                                    div { class: "flex min-w-0 items-center gap-2",
                                      span { class: "dsh-mono shrink-0 rounded bg-muted px-1.5 py-0.5 text-[11px] text-foreground",
                                        "{short_sha}"
                                      }
                                      span { class: "truncate font-medium text-foreground", "{c.title}" }
                                    }
                                    div { class: "flex shrink-0 items-center gap-2 text-[11px] text-muted-foreground",
                                      span { "{author_txt}" }
                                      span { "{at_txt}" }
                                    }
                                  }
                                }
                              }
                            }
                          }
                        }
                      } else {
                        div { class: "rounded-md border border-dashed border-border p-6 text-center text-xs text-muted-foreground",
                          {locale.pick("当前宿主机未返回提交列表。", "Commit list unavailable for this change request.")}
                        }
                      }
                    },
                  }
                }
              }
            }
          } else {
            div { class: "flex h-full items-center justify-center p-8 text-center text-xs text-muted-foreground",
              {locale.pick(
                "在左侧选择一个 PR / MR，或在上方粘贴完整 PR / MR 链接查看详情、Diff 与评审线程。",
                "Select a PR / MR on the left, or paste any PR / MR URL above to inspect details, diffs, and review threads.",
              )}
            }
          }
        }
      }
    }
  }
}

/// Optional deterministic seed state for offline bilingual SSR tests of [`LocalPrPanel`].
#[derive(Debug, Clone, PartialEq)]
pub struct LocalPrSeed {
  pub probe: LocalForgeProbe,
  pub items: Vec<LocalPrSummary>,
  pub selected_number: Option<u64>,
  pub detail: Option<LocalPrDetail>,
  pub diff_files: Vec<GitDiffFile>,
  pub active_tab: PrDetailTab,
}

/// Direct Desktop Local-First PR / MR review panel invoking local `gh` / `glab` CLIs
/// (inherits your Mac's corporate VPN, proxy, custom CA certs, and existing CLI sessions).
#[component]
pub fn LocalPrPanel(
  repo_path: String,
  #[props(default)] initial_seed: Option<LocalPrSeed>,
) -> Element {
  let state = try_use_context::<AppState>();
  let locale = state.map(|s| (s.locale)()).unwrap_or(Locale::ZhCn);
  let is_en = locale == Locale::EnUs;

  let has_seed = initial_seed.is_some();
  let seed_probe = initial_seed.as_ref().map(|s| s.probe.clone());
  let seed_items = initial_seed
    .as_ref()
    .map(|s| s.items.clone())
    .unwrap_or_default();
  let seed_sel = initial_seed.as_ref().and_then(|s| s.selected_number);
  let seed_detail = initial_seed.as_ref().and_then(|s| s.detail.clone());
  let seed_diff = initial_seed
    .as_ref()
    .map(|s| s.diff_files.clone())
    .unwrap_or_default();
  let seed_tab = initial_seed
    .as_ref()
    .map(|s| s.active_tab)
    .unwrap_or(PrDetailTab::Overview);

  let mut probe = use_signal(move || seed_probe);
  let mut items = use_signal(move || seed_items);
  let mut selected_number = use_signal(move || seed_sel);
  let mut detail = use_signal(move || seed_detail);
  let mut diff_files = use_signal(move || seed_diff);
  let mut diff_truncated = use_signal(|| false);
  let mut active_tab = use_signal(move || seed_tab);
  let mut state_filter = use_signal(|| "open".to_string());
  let mut search_query = use_signal(String::new);
  let mut kind_override = use_signal(|| None::<LocalForgeKind>);
  let mut reload_tick = use_signal(|| 0u64);
  let mut loading = use_signal(move || !has_seed);
  let mut loading_detail = use_signal(|| false);
  let mut error_msg = use_signal(|| None::<String>);

  let path_for_list = repo_path.clone();
  use_effect(use_reactive(
    (&path_for_list, &state_filter, &kind_override, &reload_tick),
    move |(path, filter_sig, override_sig, tick_sig)| {
      let filter_val = filter_sig();
      let ov = override_sig();
      let tick = tick_sig();
      if has_seed && tick == 0 && filter_val == "open" && ov.is_none() {
        loading.set(false);
        return;
      }
      loading.set(true);
      error_msg.set(None);
      spawn(async move {
        let res: Result<(LocalForgeProbe, Vec<LocalPrSummary>, Option<String>), String> = {
          #[cfg(not(target_arch = "wasm32"))]
          {
            let (tx, rx) = tokio::sync::oneshot::channel();
            let p_c = path.clone();
            let f_c = filter_val.clone();
            let _ = std::thread::Builder::new()
              .name("dsh-local-forge-list".to_string())
              .spawn(move || {
                let outcome = match probe_local_forge(&p_c, ov) {
                  Ok(pr) => {
                    if pr.authenticated
                      && let Some(ref repo) = pr.repo
                    {
                      match list_local_change_requests(&p_c, repo, &f_c) {
                        Ok(list) => Ok((pr, list, None)),
                        Err(err) => Ok((pr, Vec::new(), Some(err))),
                      }
                    } else {
                      Ok((pr, Vec::new(), None))
                    }
                  }
                  Err(err) => Err(err),
                };
                let _ = tx.send(outcome);
              });
            rx.await.unwrap_or_else(|_| Err("Local Forge worker cancelled".to_string()))
          }
          #[cfg(target_arch = "wasm32")]
          {
            probe_local_forge(&path, ov).map(|pr| (pr, Vec::new(), None))
          }
        };

        match res {
          Ok((pr, list, list_err)) => {
            let keep_sel = selected_number
              .peek()
              .filter(|n| list.iter().any(|item| item.number == *n));
            let next_sel = keep_sel.or_else(|| list.first().map(|i| i.number));
            probe.set(Some(pr));
            items.set(list);
            selected_number.set(next_sel);
            if next_sel.is_none() {
              detail.set(None);
              diff_files.set(Vec::new());
            }
            error_msg.set(list_err);
          }
          Err(err) => {
            error_msg.set(Some(err));
          }
        }
        loading.set(false);
      });
    },
  ));

  let path_for_detail = repo_path.clone();
  use_effect(use_reactive(
    (&path_for_detail, &selected_number, &reload_tick),
    move |(path, sel_sig, tick_sig)| {
      let Some(num) = sel_sig() else {
        detail.set(None);
        diff_files.set(Vec::new());
        return;
      };
      let tick = tick_sig();
      if has_seed && tick == 0 && detail.peek().as_ref().is_some_and(|d| d.summary.number == num) {
        loading_detail.set(false);
        return;
      }
      let Some(repo) = probe.peek().as_ref().and_then(|p| p.repo.clone()) else {
        return;
      };
      if !probe.peek().as_ref().is_some_and(|p| p.authenticated) {
        return;
      }
      loading_detail.set(true);
      spawn(async move {
        let res = {
          #[cfg(not(target_arch = "wasm32"))]
          {
            let (tx, rx) = tokio::sync::oneshot::channel();
            let p_c = path.clone();
            let r_c = repo.clone();
            let _ = std::thread::Builder::new()
              .name("dsh-local-forge-detail".to_string())
              .spawn(move || {
                let d_res = get_local_change_request_detail(&p_c, &r_c, num);
                let diff_res = get_local_change_request_diff(&p_c, &r_c, num);
                let _ = tx.send((d_res, diff_res));
              });
            rx.await.unwrap_or_else(|_| {
              let msg = "Local Forge detail worker cancelled".to_string();
              (Err(msg.clone()), Err(msg))
            })
          }
          #[cfg(target_arch = "wasm32")]
          {
            (
              get_local_change_request_detail(&path, &repo, num),
              get_local_change_request_diff(&path, &repo, num),
            )
          }
        };

        if *selected_number.peek() == Some(num) {
          match res.0 {
            Ok(d) => detail.set(Some(d)),
            Err(err) => error_msg.set(Some(err)),
          }
          match res.1 {
            Ok((files, trunc)) => {
              diff_files.set(files);
              diff_truncated.set(trunc);
            }
            Err(_) => {
              diff_files.set(Vec::new());
              diff_truncated.set(false);
            }
          }
          loading_detail.set(false);
        }
      });
    },
  ));

  let probe_val = probe.read().clone();
  let repo_opt = probe_val.as_ref().and_then(|p| p.repo.clone());
  let needle = search_query.read().trim().to_ascii_lowercase();
  let filtered_items: Vec<LocalPrSummary> = items
    .read()
    .iter()
    .filter(|item| {
      if needle.is_empty() {
        return true;
      }
      item.title.to_ascii_lowercase().contains(&needle)
        || item.author.to_ascii_lowercase().contains(&needle)
        || item.head_branch.to_ascii_lowercase().contains(&needle)
        || format!("#{}", item.number).contains(&needle)
    })
    .cloned()
    .collect();
  let cur_sel = selected_number();
  let cur_detail = detail.read().clone();
  let cur_diff = diff_files.read().clone();
  let cur_tab = active_tab();

  let send_text_to_chat = move |snippet: String| {
    let Some(st) = state else {
      return;
    };
    let active_sid = st.snapshot.peek().active_session_id.clone();
    let existing = st.peek_draft_for_session(active_sid.as_deref());
    let combined = if existing.trim().is_empty() {
      snippet
    } else {
      format!("{existing}\n\n{snippet}")
    };
    st.set_draft_for_session(active_sid.as_deref(), combined);
    let mut nav = st.nav;
    nav.set(NavSection::Chat);
    let loc = *st.locale.peek();
    st.notify(
      BannerKind::Success,
      loc.pick("已插入到会话输入框", "Inserted into chat composer"),
    );
  };

  rsx! {
    div { class: "flex h-full flex-col gap-3 overflow-hidden",
      // Top local forge bar
      div { class: "flex flex-wrap items-center justify-between gap-2 rounded-lg border border-border bg-card px-3 py-2 shrink-0",
        div { class: "flex flex-wrap items-center gap-2 min-w-0",
          if let Some(ref repo) = repo_opt {
            Badge {
              variant: BadgeVariant::Info,
              style: BadgeStyle::Soft,
              size: BadgeSize::Xs,
              "{repo.kind.label()} ({repo.kind.cli_name()})"
            }
            span { class: "truncate dsh-mono text-xs font-medium text-foreground max-w-72",
              "{repo.host}/{repo.owner_repo}"
            }
          } else {
            span { class: "text-xs text-muted-foreground",
              {locale.pick("正在检测本机 Git 远端仓库…", "Detecting local Git remote repository…")}
            }
          }
          if let Some(ref p) = probe_val
            && p.repo.is_some()
          {
            Badge {
              variant: if p.authenticated { BadgeVariant::Success } else { BadgeVariant::Warning },
              style: BadgeStyle::Soft,
              size: BadgeSize::Xs,
              if p.authenticated {
                {locale.pick("本机 CLI 已认证", "Local CLI Ready")}
              } else {
                {locale.pick("未登录 / 需安装 CLI", "CLI Setup Needed")}
              }
            }
          }
        }

        div { class: "flex flex-wrap items-center gap-1.5",
          if repo_opt.is_some() {
            div { class: "w-28",
              NativeSelect {
                size: NativeSelectSize::Sm,
                "aria-label": locale.pick("切换本地 CLI 后端", "Switch local CLI backend"),
                on_value_change: move |v: String| {
                  let next = match v.as_str() {
                    "gh" => Some(LocalForgeKind::GitHub),
                    "glab" => Some(LocalForgeKind::GitLab),
                    _ => None,
                  };
                  kind_override.set(next);
                },
                NativeSelectOption {
                  value: "auto".to_string(),
                  selected: kind_override().is_none(),
                  {locale.pick("自动识别", "Auto CLI")}
                }
                NativeSelectOption {
                  value: "gh".to_string(),
                  selected: kind_override() == Some(LocalForgeKind::GitHub),
                  "GitHub (gh)"
                }
                NativeSelectOption {
                  value: "glab".to_string(),
                  selected: kind_override() == Some(LocalForgeKind::GitLab),
                  "GitLab (glab)"
                }
              }
            }
            div { class: "w-28",
              NativeSelect {
                size: NativeSelectSize::Sm,
                "aria-label": locale.pick("筛选 PR / MR 状态", "Filter PR / MR state"),
                on_value_change: move |v: String| state_filter.set(v),
                NativeSelectOption { value: "open".to_string(), selected: state_filter() == "open", {locale.pick("开放中", "Open")} }
                NativeSelectOption { value: "merged".to_string(), selected: state_filter() == "merged", {locale.pick("已合并", "Merged")} }
                NativeSelectOption { value: "closed".to_string(), selected: state_filter() == "closed", {locale.pick("已关闭", "Closed")} }
                NativeSelectOption { value: "all".to_string(), selected: state_filter() == "all", {locale.pick("全部", "All")} }
              }
            }
          }
          Button {
            variant: ButtonVariant::Outline,
            size: ButtonSize::Xs,
            class: "whitespace-nowrap shrink-0",
            disabled: loading(),
            onclick: move |_| {
              let next = reload_tick.peek().wrapping_add(1);
              reload_tick.set(next);
            },
            {locale.pick("刷新", "Refresh")}
          }
        }
      }

      if let Some(err) = error_msg.read().clone() {
        Alert { variant: AlertVariant::Destructive, style: AlertStyle::Soft, class: "p-2.5 shrink-0",
          AlertDescription { class: "text-xs break-all", "{err}" }
        }
      }

      if loading() && probe_val.is_none() {
        div { class: "flex flex-1 items-center justify-center gap-2 text-xs text-muted-foreground",
          Spinner { size: SpinnerSize::Sm }
          span { {locale.pick("正在检查本机 gh / glab CLI 与远端 PR / MR…", "Checking local gh / glab CLI and pull/merge requests…")} }
        }
      } else if let Some(ref pr) = probe_val && !pr.is_git_repo {
        div { class: "flex flex-1 items-center justify-center rounded-lg border border-dashed border-border p-8 text-center text-xs text-muted-foreground",
          {locale.pick("当前本地目录不是 Git 仓库，无法读取 PR / MR。", "Selected local folder is not a Git repository.")}
        }
      } else if let Some(ref pr) = probe_val && pr.repo.is_none() {
        div { class: "flex flex-1 items-center justify-center rounded-lg border border-dashed border-border p-8 text-center text-xs text-muted-foreground",
          {locale.pick("未检测到 GitHub / GitLab 远端 origin 地址。", "No GitHub or GitLab Git remote URL was detected in this repository.")}
        }
      } else if let Some(ref pr) = probe_val && !pr.authenticated {
        {
          let repo = pr.repo.clone();
          let login_cmd = repo
            .as_ref()
            .map(|r| r.kind.login_command(&r.host))
            .unwrap_or_else(|| "gh auth login".to_string());
          let cli_name = repo.as_ref().map(|r| r.kind.cli_name()).unwrap_or("gh");
          let cmd_copy = login_cmd.clone();
          let term_dir = repo_path.clone();
          rsx! {
            div { class: "mx-auto flex max-w-xl flex-1 flex-col items-center justify-center gap-3 rounded-lg border border-border bg-card p-6 text-center",
              div { class: "text-sm font-semibold text-foreground",
                if pr.cli_path.is_none() {
                  if is_en {
                    "Install local {cli_name} CLI to review PR / MR directly"
                  } else {
                    "安装本机 {cli_name} CLI 后即可直接审查本地仓库 PR / MR"
                  }
                } else if is_en {
                  "Sign in with local {cli_name} CLI (inherits your Mac VPN & CA certs)"
                } else {
                  "请先在本机登录 {cli_name} CLI（自动继承你电脑的 VPN、代理与企业证书）"
                }
              }
              if !pr.auth_summary.is_empty() {
                div { class: "dsh-mono text-[11px] text-muted-foreground break-all",
                  "{pr.auth_summary}"
                }
              }
              div { class: "w-full rounded-md border border-border bg-muted/40 px-3 py-2 dsh-mono text-xs text-foreground select-all",
                if pr.cli_path.is_none() {
                  "brew install {cli_name} && {login_cmd}"
                } else {
                  "{login_cmd}"
                }
              }
              div { class: "flex flex-wrap items-center justify-center gap-2",
                Button {
                  variant: ButtonVariant::Outline,
                  size: ButtonSize::Xs,
                  onclick: move |_| {
                    let text = cmd_copy.clone();
                    spawn(async move {
                      let _ = clipboard::copy_text(text).await;
                    });
                  },
                  {locale.pick("复制命令", "Copy Command")}
                }
                if let Some(st) = state {
                  Button {
                    variant: ButtonVariant::Primary,
                    size: ButtonSize::Xs,
                    onclick: move |_| st.open_quick_terminal_at(term_dir.clone()),
                    {locale.pick("在底部终端登录", "Open Quick Terminal to Sign In")}
                  }
                }
              }
            }
          }
        }
      } else {
        // Two-pane list + detail layout
        div { class: "grid min-h-0 flex-1 gap-3 lg:grid-cols-12 overflow-hidden",
          // Left list
          div { class: "flex min-h-0 flex-col rounded-lg border border-border bg-card lg:col-span-4 overflow-hidden",
            div { class: "border-b border-border p-2.5 shrink-0",
              Input {
                size: InputSize::Sm,
                placeholder: locale.pick("搜索标题、作者、分支或 #编号…", "Filter by title, author, branch, or #number…"),
                value: search_query(),
                on_value_change: move |v| search_query.set(v),
              }
            }
            div { class: "min-h-0 flex-1 overflow-y-auto p-2 space-y-1.5",
              if loading() {
                div { class: "flex items-center justify-center gap-2 py-8 text-xs text-muted-foreground",
                  Spinner { size: SpinnerSize::Sm }
                  span { {locale.pick("加载列表中…", "Loading list…")} }
                }
              } else if filtered_items.is_empty() {
                div { class: "rounded-md border border-dashed border-border p-6 text-center text-xs text-muted-foreground",
                  {locale.pick("当前筛选条件下暂无 PR / MR。", "No pull/merge requests match the current filter.")}
                }
              } else {
                for item in filtered_items.iter() {
                  {
                    let num = item.number;
                    let is_sel = cur_sel == Some(num);
                    let cls = if is_sel {
                      "w-full rounded-md border border-primary/50 bg-accent p-2.5 text-left text-xs space-y-1"
                    } else {
                      "w-full rounded-md border border-border bg-background p-2.5 text-left text-xs space-y-1 hover:bg-accent/40 transition-colors"
                    };
                    let state_variant = match item.state.as_str() {
                      "open" => BadgeVariant::Success,
                      "merged" => BadgeVariant::Info,
                      _ => BadgeVariant::Secondary,
                    };
                    rsx! {
                      button {
                        key: "lpr-{num}",
                        r#type: "button",
                        class: "{cls}",
                        onclick: move |_| selected_number.set(Some(num)),
                        div { class: "flex items-center justify-between gap-1.5",
                          span { class: "dsh-mono text-[11px] font-semibold text-primary", "#{item.number}" }
                          div { class: "flex items-center gap-1",
                            if item.is_draft {
                              Badge { variant: BadgeVariant::Outline, style: BadgeStyle::Outline, size: BadgeSize::Xs, "draft" }
                            }
                            Badge { variant: state_variant, style: BadgeStyle::Soft, size: BadgeSize::Xs, "{item.state}" }
                          }
                        }
                        div { class: "line-clamp-2 font-medium text-foreground", "{item.title}" }
                        div { class: "flex items-center justify-between gap-2 text-[10px] text-muted-foreground",
                          span { class: "truncate dsh-mono", "{item.head_branch} -> {item.base_branch}" }
                          span { class: "shrink-0", "@{item.author}" }
                        }
                      }
                    }
                  }
                }
              }
            }
          }

          // Right detail pane
          div { class: "flex min-h-0 flex-col rounded-lg border border-border bg-card lg:col-span-8 overflow-hidden",
            if loading_detail() && cur_detail.is_none() {
              div { class: "flex flex-1 items-center justify-center gap-2 text-xs text-muted-foreground",
                Spinner { size: SpinnerSize::Sm }
                span { {locale.pick("正在加载详情与 Diff…", "Loading detail and diff…")} }
              }
            } else if let Some(d) = cur_detail {
              {
                let d_cite = d.clone();
                let repo_cite = repo_opt.clone();
                let open_url = d.summary.url.clone();
                let noun = repo_opt.as_ref().map(|r| r.kind.noun()).unwrap_or("PR");
                rsx! {
                  div { class: "border-b border-border px-3.5 py-2.5 space-y-2 shrink-0",
                    div { class: "flex flex-wrap items-start justify-between gap-2",
                      div { class: "min-w-0 space-y-0.5",
                        div { class: "flex flex-wrap items-center gap-1.5",
                          Badge { variant: BadgeVariant::Default, style: BadgeStyle::Soft, size: BadgeSize::Xs, "{noun} #{d.summary.number}" }
                          span { class: "text-sm font-semibold text-foreground break-words", "{d.summary.title}" }
                        }
                        div { class: "flex flex-wrap items-center gap-2 text-[11px] text-muted-foreground dsh-mono",
                          span { "@{d.summary.author}" }
                          span { "{d.summary.head_branch} -> {d.summary.base_branch}" }
                          if d.additions > 0 || d.deletions > 0 {
                            span { class: "text-emerald-600 dark:text-emerald-400", "+{d.additions}" }
                            span { class: "text-destructive", "-{d.deletions}" }
                          }
                          if d.changed_files > 0 {
                            span { "{d.changed_files} files" }
                          }
                          span { "{format_iso_short(&d.summary.updated_at)}" }
                        }
                      }
                      div { class: "flex shrink-0 items-center gap-1.5",
                        if desktop::is_safe_external_url(&open_url) {
                          Button {
                            variant: ButtonVariant::Outline,
                            size: ButtonSize::Xs,
                            class: "whitespace-nowrap shrink-0",
                            onclick: move |_| {
                              let _ = desktop::open_external_url(&open_url);
                            },
                            {locale.pick("在浏览器打开", "Open in Browser")}
                          }
                        }
                        if state.is_some() {
                          Button {
                            variant: ButtonVariant::Secondary,
                            size: ButtonSize::Xs,
                            class: "whitespace-nowrap shrink-0",
                            onclick: move |_| {
                              if let Some(ref repo) = repo_cite {
                                send_text_to_chat(format_local_pr_chat_citation(repo, &d_cite, locale));
                              }
                            },
                            {locale.pick("发到会话审阅", "Cite to Chat")}
                          }
                        }
                      }
                    }

                    div { class: "flex items-center gap-1",
                      Button {
                        variant: if cur_tab == PrDetailTab::Overview { ButtonVariant::Soft } else { ButtonVariant::Ghost },
                        size: ButtonSize::Xs,
                        onclick: move |_| active_tab.set(PrDetailTab::Overview),
                        {locale.pick("概览与讨论", "Overview")}
                      }
                      Button {
                        variant: if cur_tab == PrDetailTab::Changes { ButtonVariant::Soft } else { ButtonVariant::Ghost },
                        size: ButtonSize::Xs,
                        onclick: move |_| active_tab.set(PrDetailTab::Changes),
                        "{locale.pick(\"变更 Diff\", \"Changes\")} ({cur_diff.len()})"
                      }
                      Button {
                        variant: if cur_tab == PrDetailTab::Checks { ButtonVariant::Soft } else { ButtonVariant::Ghost },
                        size: ButtonSize::Xs,
                        onclick: move |_| active_tab.set(PrDetailTab::Checks),
                        "{locale.pick(\"CI 检查\", \"Checks\")} ({d.checks.len()})"
                      }
                    }
                  }

                  div { class: "min-h-0 flex-1 overflow-y-auto p-3.5 space-y-4",
                    match cur_tab {
                      PrDetailTab::Overview => rsx! {
                        div { class: "space-y-4",
                          if d.body.trim().is_empty() {
                            div { class: "text-xs italic text-muted-foreground",
                              {locale.pick("（无描述正文）", "(No description provided)")}
                            }
                          } else {
                            MarkdownView { content: d.body.clone() }
                          }

                          if !d.comments.is_empty() {
                            div { class: "space-y-2 border-t border-border pt-3",
                              div { class: "text-xs font-semibold text-foreground",
                                "{locale.pick(\"讨论评论\", \"Comments\")} ({d.comments.len()})"
                              }
                              for (idx, c) in d.comments.iter().enumerate() {
                                div {
                                  key: "lc-{idx}",
                                  class: "rounded-md border border-border bg-muted/20 p-3 space-y-1.5",
                                  div { class: "flex items-center justify-between text-[11px] text-muted-foreground",
                                    span { class: "font-medium text-foreground", "@{c.author}" }
                                    span { class: "dsh-mono", "{format_iso_short(&c.created_at)}" }
                                  }
                                  MarkdownView { content: c.body.clone() }
                                }
                              }
                            }
                          }
                        }
                      },
                      PrDetailTab::Changes => rsx! {
                        div { class: "space-y-3",
                          if diff_truncated() {
                            Alert { variant: AlertVariant::Info, style: AlertStyle::Soft, class: "p-2",
                              AlertDescription { class: "text-xs",
                                {locale.pick("Diff 体积较大，已按安全上限截断展示。", "Diff exceeded safe preview ceiling and was truncated.")}
                              }
                            }
                          }
                          if cur_diff.is_empty() {
                            div { class: "rounded-md border border-dashed border-border p-6 text-center text-xs text-muted-foreground",
                              {locale.pick("未获取到文本变更 Diff。", "No text diff available for this change request.")}
                            }
                          } else {
                            UnifiedSplitDiffView {
                              files: cur_diff.clone(),
                              truncated: diff_truncated(),
                              on_insert_file_diff: move |file: GitDiffFile| {
                                send_text_to_chat(format_file_diff_chat_citation(&file, locale));
                              },
                            }
                          }
                        }
                      },
                      PrDetailTab::Checks | PrDetailTab::Commits => rsx! {
                        if d.checks.is_empty() {
                          div { class: "rounded-md border border-dashed border-border p-6 text-center text-xs text-muted-foreground",
                            {locale.pick("暂无 CI 检查或流水线记录。", "No CI checks or pipeline runs reported.")}
                          }
                        } else {
                          div { class: "space-y-1.5",
                            for (idx, chk) in d.checks.iter().enumerate() {
                              {
                                let badge_var = match chk.conclusion.as_str() {
                                  "success" | "passed" => BadgeVariant::Success,
                                  "failure" | "failed" | "timed_out" => BadgeVariant::Destructive,
                                  "in_progress" | "running" | "pending" | "queued" => BadgeVariant::Warning,
                                  _ => BadgeVariant::Secondary,
                                };
                                let url_opt = chk
                                  .details_url
                                  .clone()
                                  .filter(|u| desktop::is_safe_external_url(u));
                                rsx! {
                                  div {
                                    key: "lchk-{idx}",
                                    class: "flex items-center justify-between gap-2 rounded-md border border-border bg-background px-3 py-2 text-xs",
                                    div { class: "min-w-0 flex items-center gap-2",
                                      Badge { variant: badge_var, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                                        if !chk.conclusion.is_empty() { "{chk.conclusion}" } else { "{chk.status}" }
                                      }
                                      span { class: "truncate font-medium text-foreground", "{chk.name}" }
                                    }
                                    if let Some(u) = url_opt {
                                      Button {
                                        variant: ButtonVariant::Ghost,
                                        size: ButtonSize::Xs,
                                        onclick: move |_| {
                                          let _ = desktop::open_external_url(&u);
                                        },
                                        {locale.pick("详情", "Details")}
                                      }
                                    }
                                  }
                                }
                              }
                            }
                          }
                        }
                      },
                    }
                  }
                }
              }
            } else {
              div { class: "flex flex-1 items-center justify-center p-8 text-center text-xs text-muted-foreground",
                {locale.pick("在左侧选择一个 PR / MR 查看描述、Diff 与 CI 检查。", "Select a PR / MR on the left to inspect its overview, diff, and CI checks.")}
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
  use dsh_client_rs::{ForgeDiffHunk, ForgeRepository};

  #[test]
  fn normalize_forge_host_accepts_domains_ports_and_https_urls_and_rejects_bad_inputs() {
    assert_eq!(
      normalize_forge_host("GitLab.Internal.Example"),
      Some("gitlab.internal.example".to_string())
    );
    assert_eq!(
      normalize_forge_host("https://git.corp.example:8443/team/service/-/merge_requests/9"),
      Some("git.corp.example:8443".to_string())
    );
    assert_eq!(normalize_forge_host("  "), None);
    assert_eq!(normalize_forge_host("user:pass@gitlab.example"), None);
    assert_eq!(normalize_forge_host("gitlab.example:0"), None);
    assert_eq!(normalize_forge_host("-bad.example"), None);
    assert_eq!(normalize_forge_host("bad host.example"), None);
  }

  #[test]
  fn forge_diff_converts_cleanly_to_git_diff_files() {
    let converted = forge_diff_to_git_diff_files(&[ForgeDiffFile {
      path: "src/pr.rs".to_string(),
      previous_path: None,
      status: "added".to_string(),
      binary: false,
      oversized: false,
      untracked: false,
      submodule: false,
      additions: 2,
      deletions: 0,
      hunks: vec![ForgeDiffHunk {
        old_start: 0,
        old_lines: 0,
        new_start: 1,
        new_lines: 2,
        lines: vec!["+pub fn a() {}".to_string(), "+pub fn b() {}".to_string()],
      }],
      layer: "implementation".to_string(),
      digest: "d1".to_string(),
    }]);
    assert_eq!(converted.len(), 1);
    assert_eq!(converted[0].status, "A");
    assert_eq!(converted[0].hunks[0].header, "@@ -0,0 +1,2 @@");
  }

  #[test]
  fn format_pr_chat_citation_distinguishes_mr_vs_pr_and_locales() {
    let snap = ChangeRequestSnapshot {
      cr_ref: dsh_client_rs::ChangeRequestRef {
        repository: ForgeRepository {
          forge: "gitlab".to_string(),
          host: "gitlab.internal.example".to_string(),
          owner: "platform/core".to_string(),
          name: "gateway".to_string(),
        },
        number: 18,
      },
      url: "https://gitlab.internal.example/platform/core/gateway/-/merge_requests/18".to_string(),
      title: "feat: enforce TLS 1.3".to_string(),
      state: "open".to_string(),
      head_branch: "feat/tls".to_string(),
      base_branch: "main".to_string(),
      additions: 40,
      deletions: 5,
      checks_rollup: "success".to_string(),
      review_decision: "approved".to_string(),
      unresolved_threads: 1,
      ..Default::default()
    };
    let zh = format_pr_chat_citation(&snap.url, Some(&snap), None, Locale::ZhCn);
    assert!(zh.contains("MR #18"));
    assert!(zh.contains("gitlab.internal.example/platform/core/gateway"));
    let en = format_pr_chat_citation(&snap.url, Some(&snap), None, Locale::EnUs);
    assert!(en.contains("Please review MR #18"));
    assert!(en.contains("feat/tls"));
  }
}
