//! Direct local `gh` (GitHub / GHES) and `glab` (GitLab / self-managed HTTPS GitLab) CLI
//! adapter for Desktop Local-First mode.
//!
//! Uses direct `std::process::Command::arg` execution with zero shell interpolation and
//! explicit Homebrew / user-bin binary discovery so Finder-launched macOS `.app` bundles
//! locate `gh` and `glab` reliably.

use dsh_client_rs::GitDiffFile;
use serde_json::Value;

use crate::i18n::Locale;

/// Supported local Forge CLI backends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalForgeKind {
  GitHub,
  GitLab,
}

impl LocalForgeKind {
  pub const fn cli_name(self) -> &'static str {
    match self {
      Self::GitHub => "gh",
      Self::GitLab => "glab",
    }
  }

  pub const fn noun(self) -> &'static str {
    match self {
      Self::GitHub => "PR",
      Self::GitLab => "MR",
    }
  }

  pub const fn label(self) -> &'static str {
    match self {
      Self::GitHub => "GitHub",
      Self::GitLab => "GitLab",
    }
  }

  pub fn login_command(self, host: &str) -> String {
    let clean_host = host.trim();
    match self {
      Self::GitHub => {
        if clean_host.is_empty() || clean_host.eq_ignore_ascii_case("github.com") {
          "gh auth login".to_string()
        } else {
          format!("gh auth login --hostname {clean_host}")
        }
      }
      Self::GitLab => {
        if clean_host.is_empty() || clean_host.eq_ignore_ascii_case("gitlab.com") {
          "glab auth login".to_string()
        } else {
          format!("glab auth login --hostname {clean_host}")
        }
      }
    }
  }
}

/// Forge repository identity parsed from a local Git remote URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalForgeRepo {
  pub kind: LocalForgeKind,
  pub host: String,
  pub owner_repo: String,
  pub remote_url: String,
}

/// Probe result describing local Git remote, CLI presence, and authentication readiness.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalForgeProbe {
  pub is_git_repo: bool,
  pub repo: Option<LocalForgeRepo>,
  pub cli_path: Option<String>,
  pub authenticated: bool,
  pub auth_summary: String,
}

/// Summary row for one local Pull Request or Merge Request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalPrSummary {
  pub number: u64,
  pub title: String,
  pub state: String,
  pub is_draft: bool,
  pub author: String,
  pub head_branch: String,
  pub base_branch: String,
  pub updated_at: String,
  pub url: String,
  pub labels: Vec<String>,
}

/// CI check / pipeline status entry for a PR / MR.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalPrCheck {
  pub name: String,
  pub status: String,
  pub conclusion: String,
  pub details_url: Option<String>,
}

/// One issue / review comment attached to a PR / MR.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalPrComment {
  pub author: String,
  pub body: String,
  pub created_at: String,
}

/// Detailed view of a selected PR / MR fetched via local `gh` / `glab`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalPrDetail {
  pub summary: LocalPrSummary,
  pub body: String,
  pub additions: u64,
  pub deletions: u64,
  pub changed_files: u64,
  pub review_decision: String,
  pub mergeable: String,
  pub checks: Vec<LocalPrCheck>,
  pub comments: Vec<LocalPrComment>,
}

/// Parse an HTTPS, `ssh://`, or SCP-style Git remote URL into a [`LocalForgeRepo`].
pub fn parse_remote_forge_url(raw_url: &str) -> Option<LocalForgeRepo> {
  let trimmed = raw_url.trim();
  if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
    return None;
  }

  let (raw_host, raw_path) = if let Some(rest) = trimmed
    .strip_prefix("https://")
    .or_else(|| trimmed.strip_prefix("http://"))
    .or_else(|| trimmed.strip_prefix("ssh://"))
  {
    let (authority, path) = rest.split_once('/')?;
    let host_part = authority
      .rsplit_once('@')
      .map(|(_, h)| h)
      .unwrap_or(authority);
    (host_part, path)
  } else if let Some((left, path)) = trimmed.split_once(':') {
    // SCP syntax: `git@host.example.com:group/repo.git`
    if left.contains('/') {
      return None;
    }
    let host_part = left.rsplit_once('@').map(|(_, h)| h).unwrap_or(left);
    (host_part, path)
  } else {
    return None;
  };

  let host = raw_host
    .trim()
    .trim_matches(['[', ']'])
    .to_ascii_lowercase();
  if host.is_empty() || host.chars().any(char::is_whitespace) {
    return None;
  }

  let path_clean = raw_path
    .trim()
    .trim_start_matches('/')
    .trim_end_matches('/');
  let owner_repo = path_clean
    .strip_suffix(".git")
    .unwrap_or(path_clean)
    .trim_matches('/')
    .to_string();
  if !owner_repo.contains('/') || owner_repo.contains("..") {
    return None;
  }

  let host_no_port = host.split(':').next().unwrap_or(&host);
  let segment_count = owner_repo.split('/').count();
  let kind = if host_no_port == "github.com" || host_no_port.contains("github") {
    LocalForgeKind::GitHub
  } else if host_no_port == "gitlab.com"
    || host_no_port.contains("gitlab")
    || segment_count > 2
  {
    LocalForgeKind::GitLab
  } else {
    LocalForgeKind::GitHub
  };

  Some(LocalForgeRepo {
    kind,
    host,
    owner_repo,
    remote_url: trimmed.to_string(),
  })
}

fn json_str(v: &Value, key: &str) -> String {
  v.get(key)
    .and_then(Value::as_str)
    .unwrap_or("")
    .trim()
    .to_string()
}

fn json_u64(v: &Value, key: &str) -> u64 {
  v.get(key)
    .and_then(|val| {
      val
        .as_u64()
        .or_else(|| val.as_str().and_then(|s| s.trim().parse::<u64>().ok()))
    })
    .unwrap_or(0)
}

fn parse_gh_summary(item: &Value) -> Option<LocalPrSummary> {
  let number = json_u64(item, "number");
  if number == 0 {
    return None;
  }
  let author = item
    .get("author")
    .and_then(|a| a.get("login").or_else(|| a.get("name")))
    .and_then(Value::as_str)
    .unwrap_or("unknown")
    .to_string();
  let labels = item
    .get("labels")
    .and_then(Value::as_array)
    .map(|arr| {
      arr
        .iter()
        .filter_map(|l| {
          l.get("name")
            .and_then(Value::as_str)
            .or_else(|| l.as_str())
            .map(str::to_string)
        })
        .collect()
    })
    .unwrap_or_default();

  Some(LocalPrSummary {
    number,
    title: json_str(item, "title"),
    state: json_str(item, "state").to_ascii_lowercase(),
    is_draft: item.get("isDraft").and_then(Value::as_bool).unwrap_or(false),
    author,
    head_branch: json_str(item, "headRefName"),
    base_branch: json_str(item, "baseRefName"),
    updated_at: json_str(item, "updatedAt"),
    url: json_str(item, "url"),
    labels,
  })
}

/// Parse JSON output from `gh pr list --json ...`.
pub fn parse_gh_pr_list_json(raw: &str) -> Result<Vec<LocalPrSummary>, String> {
  let parsed: Value =
    serde_json::from_str(raw).map_err(|err| format!("Invalid gh pr list JSON: {err}"))?;
  let arr = parsed
    .as_array()
    .ok_or_else(|| "Expected JSON array from gh pr list".to_string())?;
  Ok(arr.iter().filter_map(parse_gh_summary).collect())
}

/// Parse JSON output from `gh pr view <N> --json ...`.
pub fn parse_gh_pr_detail_json(raw: &str) -> Result<LocalPrDetail, String> {
  let item: Value =
    serde_json::from_str(raw).map_err(|err| format!("Invalid gh pr view JSON: {err}"))?;
  let summary =
    parse_gh_summary(&item).ok_or_else(|| "Missing PR number in gh pr view response".to_string())?;

  let checks = item
    .get("statusCheckRollup")
    .and_then(Value::as_array)
    .map(|arr| {
      arr
        .iter()
        .map(|c| {
          let name = c
            .get("name")
            .or_else(|| c.get("context"))
            .and_then(Value::as_str)
            .unwrap_or("check")
            .to_string();
          let status = c
            .get("status")
            .or_else(|| c.get("state"))
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_ascii_lowercase();
          let conclusion = c
            .get("conclusion")
            .or_else(|| c.get("state"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_ascii_lowercase();
          let details_url = c
            .get("detailsUrl")
            .or_else(|| c.get("targetUrl"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
          LocalPrCheck {
            name,
            status,
            conclusion,
            details_url,
          }
        })
        .collect()
    })
    .unwrap_or_default();

  let comments = item
    .get("comments")
    .and_then(Value::as_array)
    .map(|arr| {
      arr
        .iter()
        .map(|c| LocalPrComment {
          author: c
            .get("author")
            .and_then(|a| a.get("login").or_else(|| a.get("name")))
            .and_then(Value::as_str)
            .unwrap_or("user")
            .to_string(),
          body: json_str(c, "body"),
          created_at: json_str(c, "createdAt"),
        })
        .filter(|c| !c.body.is_empty())
        .collect()
    })
    .unwrap_or_default();

  Ok(LocalPrDetail {
    summary,
    body: item
      .get("body")
      .and_then(Value::as_str)
      .unwrap_or("")
      .to_string(),
    additions: json_u64(&item, "additions"),
    deletions: json_u64(&item, "deletions"),
    changed_files: json_u64(&item, "changedFiles"),
    review_decision: json_str(&item, "reviewDecision"),
    mergeable: json_str(&item, "mergeable"),
    checks,
    comments,
  })
}

fn parse_glab_summary(item: &Value) -> Option<LocalPrSummary> {
  let number = json_u64(item, "iid");
  if number == 0 {
    return None;
  }
  let author = item
    .get("author")
    .and_then(|a| a.get("username").or_else(|| a.get("name")))
    .and_then(Value::as_str)
    .unwrap_or("unknown")
    .to_string();
  let labels = item
    .get("labels")
    .and_then(Value::as_array)
    .map(|arr| {
      arr
        .iter()
        .filter_map(|l| l.as_str().map(str::to_string))
        .collect()
    })
    .unwrap_or_default();
  let state_raw = json_str(item, "state").to_ascii_lowercase();
  let state = if state_raw == "opened" {
    "open".to_string()
  } else {
    state_raw
  };
  let is_draft = item.get("draft").and_then(Value::as_bool).unwrap_or(false)
    || item
      .get("work_in_progress")
      .and_then(Value::as_bool)
      .unwrap_or(false);

  Some(LocalPrSummary {
    number,
    title: json_str(item, "title"),
    state,
    is_draft,
    author,
    head_branch: json_str(item, "source_branch"),
    base_branch: json_str(item, "target_branch"),
    updated_at: json_str(item, "updated_at"),
    url: json_str(item, "web_url"),
    labels,
  })
}

/// Parse JSON output from `glab mr list --output json`.
pub fn parse_glab_mr_list_json(raw: &str) -> Result<Vec<LocalPrSummary>, String> {
  let parsed: Value =
    serde_json::from_str(raw).map_err(|err| format!("Invalid glab mr list JSON: {err}"))?;
  let arr = parsed
    .as_array()
    .ok_or_else(|| "Expected JSON array from glab mr list".to_string())?;
  Ok(arr.iter().filter_map(parse_glab_summary).collect())
}

/// Parse JSON output from `glab mr view <N> --output json --comments`.
pub fn parse_glab_mr_detail_json(raw: &str) -> Result<LocalPrDetail, String> {
  let item: Value =
    serde_json::from_str(raw).map_err(|err| format!("Invalid glab mr view JSON: {err}"))?;
  let summary = parse_glab_summary(&item)
    .ok_or_else(|| "Missing MR iid in glab mr view response".to_string())?;

  let mut checks = Vec::new();
  if let Some(pipe) = item.get("head_pipeline").or_else(|| item.get("pipeline"))
    && pipe.is_object()
  {
    let pipe_id = json_u64(pipe, "id");
    let status = json_str(pipe, "status").to_ascii_lowercase();
    let web_url = pipe
      .get("web_url")
      .and_then(Value::as_str)
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .map(str::to_string);
    if !status.is_empty() {
      checks.push(LocalPrCheck {
        name: if pipe_id > 0 {
          format!("Pipeline #{pipe_id}")
        } else {
          "Head Pipeline".to_string()
        },
        status: status.clone(),
        conclusion: status,
        details_url: web_url,
      });
    }
  }

  let comments = item
    .get("notes")
    .or_else(|| item.get("comments"))
    .and_then(Value::as_array)
    .map(|arr| {
      arr
        .iter()
        .filter(|n| !n.get("system").and_then(Value::as_bool).unwrap_or(false))
        .map(|n| LocalPrComment {
          author: n
            .get("author")
            .and_then(|a| a.get("username").or_else(|| a.get("name")))
            .and_then(Value::as_str)
            .unwrap_or("user")
            .to_string(),
          body: json_str(n, "body"),
          created_at: json_str(n, "created_at"),
        })
        .filter(|c| !c.body.is_empty())
        .collect()
    })
    .unwrap_or_default();

  let detailed_merge = json_str(&item, "detailed_merge_status");
  let mergeable = if detailed_merge.is_empty() {
    json_str(&item, "merge_status")
  } else {
    detailed_merge
  };

  Ok(LocalPrDetail {
    summary,
    body: item
      .get("description")
      .and_then(Value::as_str)
      .unwrap_or("")
      .to_string(),
    additions: 0,
    deletions: 0,
    changed_files: json_u64(&item, "changes_count"),
    review_decision: String::new(),
    mergeable,
    checks,
    comments,
  })
}

/// Format a local PR / MR summary & metadata block for insertion into the AI chat composer.
pub fn format_local_pr_chat_citation(
  repo: &LocalForgeRepo,
  detail: &LocalPrDetail,
  locale: Locale,
) -> String {
  let noun = repo.kind.noun();
  let s = &detail.summary;
  if locale == Locale::EnUs {
    format!(
      "Please review local {noun} #{} in `{}/{}`: {}\n- URL: {}\n- Branch: `{}` -> `{}`\n- State: {} | Author: {}\n",
      s.number,
      repo.host,
      repo.owner_repo,
      s.title,
      s.url,
      s.head_branch,
      s.base_branch,
      s.state,
      s.author,
    )
  } else {
    format!(
      "请帮我审查本机仓库 `{}/{}` 的 {noun} #{}：{}\n- 链接：{}\n- 分支：`{}` -> `{}`\n- 状态：{} | 作者：{}\n",
      repo.host,
      repo.owner_repo,
      s.number,
      s.title,
      s.url,
      s.head_branch,
      s.base_branch,
      s.state,
      s.author,
    )
  }
}

#[cfg(all(
  feature = "desktop",
  unix,
  not(target_os = "ios"),
  not(target_os = "android")
))]
mod native_forge {
  use std::os::unix::fs::PermissionsExt;
  use std::path::{Path, PathBuf};
  use std::process::{Command, Stdio};

  use super::*;
  use crate::local_fs::parse_unified_diff;

  fn is_exec(path: &Path) -> bool {
    path.is_file()
      && std::fs::metadata(path)
        .map(|m| (m.permissions().mode() & 0o111) != 0)
        .unwrap_or(false)
  }

  fn augmented_path_env() -> String {
    let mut dirs: Vec<String> = Vec::new();
    if let Ok(cur) = std::env::var("PATH") {
      for seg in cur.split(':') {
        let t = seg.trim();
        if !t.is_empty() && !dirs.iter().any(|d| d == t) {
          dirs.push(t.to_string());
        }
      }
    }
    for extra in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"] {
      if !dirs.iter().any(|d| d == extra) {
        dirs.push(extra.to_string());
      }
    }
    if let Ok(home) = std::env::var("HOME") {
      let local_bin = format!("{home}/.local/bin");
      if !dirs.iter().any(|d| d == &local_bin) {
        dirs.push(local_bin);
      }
    }
    dirs.join(":")
  }

  pub fn find_cli_binary(name: &str) -> Option<PathBuf> {
    for dir in augmented_path_env().split(':') {
      let cand = Path::new(dir).join(name);
      if is_exec(&cand) {
        return Some(cand);
      }
    }
    None
  }

  fn run_cmd(bin: &Path, cwd: &Path, args: &[&str]) -> Result<(bool, String, String), String> {
    let output = Command::new(bin)
      .current_dir(cwd)
      .env("PATH", augmented_path_env())
      .env("NO_COLOR", "1")
      .env("GLAB_NO_UPDATE_NOTIFIER", "1")
      .env("GH_NO_UPDATE_NOTIFIER", "1")
      .args(args)
      .stdin(Stdio::null())
      .output()
      .map_err(|err| format!("Failed to invoke {}: {err}", bin.display()))?;
    let stdout = String::from_utf8_lossy(&output.stdout).to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).to_string();
    Ok((output.status.success(), stdout, stderr))
  }

  fn resolve_repo_root_and_remote(repo_path: &str) -> Result<Option<(PathBuf, Option<String>)>, String> {
    let git_bin = find_cli_binary("git").ok_or_else(|| "git binary not found".to_string())?;
    let dir = Path::new(repo_path.trim());
    if !dir.is_dir() {
      return Err(format!("Local directory does not exist: {repo_path}"));
    }
    let (ok, top_out, _) = run_cmd(&git_bin, dir, &["rev-parse", "--show-toplevel"])?;
    if !ok {
      return Ok(None);
    }
    let root = PathBuf::from(top_out.trim());
    let (ok_origin, origin_url, _) = run_cmd(&git_bin, &root, &["remote", "get-url", "origin"])?;
    if ok_origin && !origin_url.trim().is_empty() {
      return Ok(Some((root, Some(origin_url.trim().to_string()))));
    }
    let (ok_list, remotes_out, _) = run_cmd(&git_bin, &root, &["remote"])?;
    if ok_list
      && let Some(first_remote) = remotes_out.lines().map(str::trim).find(|s| !s.is_empty())
    {
      let (ok_url, url_out, _) = run_cmd(&git_bin, &root, &["remote", "get-url", first_remote])?;
      if ok_url && !url_out.trim().is_empty() {
        return Ok(Some((root, Some(url_out.trim().to_string()))));
      }
    }
    Ok(Some((root, None)))
  }

  pub fn probe_local_forge(
    repo_path: &str,
    kind_override: Option<LocalForgeKind>,
  ) -> Result<LocalForgeProbe, String> {
    let Some((root, remote_opt)) = resolve_repo_root_and_remote(repo_path)? else {
      return Ok(LocalForgeProbe {
        is_git_repo: false,
        repo: None,
        cli_path: None,
        authenticated: false,
        auth_summary: String::new(),
      });
    };

    let mut repo = remote_opt.as_deref().and_then(parse_remote_forge_url);
    if let (Some(r), Some(override_kind)) = (repo.as_mut(), kind_override) {
      r.kind = override_kind;
    }

    let Some(repo) = repo else {
      return Ok(LocalForgeProbe {
        is_git_repo: true,
        repo: None,
        cli_path: None,
        authenticated: false,
        auth_summary: String::new(),
      });
    };

    let cli_name = repo.kind.cli_name();
    let Some(cli_bin) = find_cli_binary(cli_name) else {
      return Ok(LocalForgeProbe {
        is_git_repo: true,
        repo: Some(repo),
        cli_path: None,
        authenticated: false,
        auth_summary: format!("{cli_name} not found on PATH"),
      });
    };

    let host_no_port = repo.host.split(':').next().unwrap_or(&repo.host);
    let (auth_ok, out, err) = match repo.kind {
      LocalForgeKind::GitHub => run_cmd(&cli_bin, &root, &["auth", "status", "--hostname", host_no_port])?,
      LocalForgeKind::GitLab => run_cmd(&cli_bin, &root, &["auth", "status", "--hostname", host_no_port])?,
    };
    let summary_src = if !out.trim().is_empty() { &out } else { &err };
    let auth_summary = summary_src
      .lines()
      .map(str::trim)
      .filter(|l| !l.is_empty())
      .take(2)
      .collect::<Vec<_>>()
      .join(" · ");

    Ok(LocalForgeProbe {
      is_git_repo: true,
      repo: Some(repo),
      cli_path: Some(cli_bin.to_string_lossy().to_string()),
      authenticated: auth_ok,
      auth_summary,
    })
  }

  pub fn list_local_change_requests(
    repo_path: &str,
    repo: &LocalForgeRepo,
    state_filter: &str,
  ) -> Result<Vec<LocalPrSummary>, String> {
    let cli_name = repo.kind.cli_name();
    let cli_bin = find_cli_binary(cli_name)
      .ok_or_else(|| format!("{cli_name} CLI is not installed on this machine"))?;
    let cwd = Path::new(repo_path.trim());
    let normalized_state = match state_filter.trim().to_ascii_lowercase().as_str() {
      "merged" => "merged",
      "closed" => "closed",
      "all" => "all",
      _ => "open",
    };

    match repo.kind {
      LocalForgeKind::GitHub => {
        let fields = "number,title,state,isDraft,author,headRefName,baseRefName,updatedAt,url,labels";
        let (ok, stdout, stderr) = run_cmd(
          &cli_bin,
          cwd,
          &[
            "pr",
            "list",
            "--state",
            normalized_state,
            "--limit",
            "30",
            "--json",
            fields,
          ],
        )?;
        if !ok {
          let msg = stderr.trim();
          return Err(if msg.is_empty() {
            "gh pr list failed".to_string()
          } else {
            msg.to_string()
          });
        }
        parse_gh_pr_list_json(&stdout)
      }
      LocalForgeKind::GitLab => {
        let mut args = vec!["mr", "list", "--output", "json", "--per-page", "30"];
        match normalized_state {
          "merged" => args.push("--merged"),
          "closed" => args.push("--closed"),
          "all" => args.push("--all"),
          _ => {}
        }
        let (ok, stdout, stderr) = run_cmd(&cli_bin, cwd, &args)?;
        if !ok {
          let msg = stderr.trim();
          return Err(if msg.is_empty() {
            "glab mr list failed".to_string()
          } else {
            msg.to_string()
          });
        }
        parse_glab_mr_list_json(&stdout)
      }
    }
  }

  pub fn get_local_change_request_detail(
    repo_path: &str,
    repo: &LocalForgeRepo,
    number: u64,
  ) -> Result<LocalPrDetail, String> {
    if number == 0 {
      return Err("Invalid PR/MR number".to_string());
    }
    let cli_name = repo.kind.cli_name();
    let cli_bin = find_cli_binary(cli_name)
      .ok_or_else(|| format!("{cli_name} CLI is not installed on this machine"))?;
    let cwd = Path::new(repo_path.trim());
    let num_str = number.to_string();

    match repo.kind {
      LocalForgeKind::GitHub => {
        let fields = "number,title,state,isDraft,author,headRefName,baseRefName,updatedAt,url,labels,body,additions,deletions,changedFiles,reviewDecision,mergeable,statusCheckRollup,comments";
        let (ok, stdout, stderr) =
          run_cmd(&cli_bin, cwd, &["pr", "view", &num_str, "--json", fields])?;
        if !ok {
          let msg = stderr.trim();
          return Err(if msg.is_empty() {
            "gh pr view failed".to_string()
          } else {
            msg.to_string()
          });
        }
        parse_gh_pr_detail_json(&stdout)
      }
      LocalForgeKind::GitLab => {
        let (ok, stdout, stderr) = run_cmd(
          &cli_bin,
          cwd,
          &["mr", "view", &num_str, "--output", "json", "--comments"],
        )?;
        if !ok {
          let msg = stderr.trim();
          return Err(if msg.is_empty() {
            "glab mr view failed".to_string()
          } else {
            msg.to_string()
          });
        }
        parse_glab_mr_detail_json(&stdout)
      }
    }
  }

  pub fn get_local_change_request_diff(
    repo_path: &str,
    repo: &LocalForgeRepo,
    number: u64,
  ) -> Result<(Vec<GitDiffFile>, bool), String> {
    if number == 0 {
      return Err("Invalid PR/MR number".to_string());
    }
    let cli_name = repo.kind.cli_name();
    let cli_bin = find_cli_binary(cli_name)
      .ok_or_else(|| format!("{cli_name} CLI is not installed on this machine"))?;
    let cwd = Path::new(repo_path.trim());
    let num_str = number.to_string();

    let (ok, stdout, stderr) = match repo.kind {
      LocalForgeKind::GitHub => run_cmd(&cli_bin, cwd, &["pr", "diff", &num_str])?,
      LocalForgeKind::GitLab => run_cmd(&cli_bin, cwd, &["mr", "diff", &num_str])?,
    };
    if !ok {
      let msg = stderr.trim();
      return Err(if msg.is_empty() {
        format!("{cli_name} diff failed")
      } else {
        msg.to_string()
      });
    }
    Ok(parse_unified_diff(&stdout))
  }
}

#[cfg(not(all(
  feature = "desktop",
  unix,
  not(target_os = "ios"),
  not(target_os = "android")
)))]
mod native_forge {
  use super::*;

  pub fn probe_local_forge(
    _repo_path: &str,
    _kind_override: Option<LocalForgeKind>,
  ) -> Result<LocalForgeProbe, String> {
    Err("Local gh/glab integration is only supported on Desktop targets".to_string())
  }

  pub fn list_local_change_requests(
    _repo_path: &str,
    _repo: &LocalForgeRepo,
    _state_filter: &str,
  ) -> Result<Vec<LocalPrSummary>, String> {
    Err("Local gh/glab integration is only supported on Desktop targets".to_string())
  }

  pub fn get_local_change_request_detail(
    _repo_path: &str,
    _repo: &LocalForgeRepo,
    _number: u64,
  ) -> Result<LocalPrDetail, String> {
    Err("Local gh/glab integration is only supported on Desktop targets".to_string())
  }

  pub fn get_local_change_request_diff(
    _repo_path: &str,
    _repo: &LocalForgeRepo,
    _number: u64,
  ) -> Result<(Vec<GitDiffFile>, bool), String> {
    Err("Local gh/glab integration is only supported on Desktop targets".to_string())
  }
}

pub use native_forge::{
  get_local_change_request_detail, get_local_change_request_diff, list_local_change_requests,
  probe_local_forge,
};

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn parses_github_ghes_gitlab_and_self_managed_remote_urls() {
    let gh = parse_remote_forge_url("git@github.com:octocat/hello-world.git").unwrap();
    assert_eq!(gh.kind, LocalForgeKind::GitHub);
    assert_eq!(gh.host, "github.com");
    assert_eq!(gh.owner_repo, "octocat/hello-world");

    let gl_https =
      parse_remote_forge_url("https://gitlab.corp.example.com/platform/core/service.git").unwrap();
    assert_eq!(gl_https.kind, LocalForgeKind::GitLab);
    assert_eq!(gl_https.host, "gitlab.corp.example.com");
    assert_eq!(gl_https.owner_repo, "platform/core/service");
    assert_eq!(
      gl_https.kind.login_command(&gl_https.host),
      "glab auth login --hostname gitlab.corp.example.com"
    );

    let gl_ssh = parse_remote_forge_url("ssh://git@git.example.org:2222/team/sub/app.git").unwrap();
    assert_eq!(gl_ssh.kind, LocalForgeKind::GitLab);
    assert_eq!(gl_ssh.host, "git.example.org:2222");
    assert_eq!(gl_ssh.owner_repo, "team/sub/app");

    assert!(parse_remote_forge_url("not-a-remote").is_none());
    assert!(parse_remote_forge_url("https://github.com/a/../b").is_none());
  }

  #[test]
  fn parses_gh_pr_list_and_detail_json_cleanly() {
    let list_json = r#"[
      {
        "number": 42,
        "title": "Add bracketed paste",
        "state": "OPEN",
        "isDraft": false,
        "author": {"login": "alice"},
        "headRefName": "feat/paste",
        "baseRefName": "main",
        "updatedAt": "2026-12-18T10:20:00Z",
        "url": "https://github.com/org/repo/pull/42",
        "labels": [{"name": "terminal"}]
      }
    ]"#;
    let items = parse_gh_pr_list_json(list_json).unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].number, 42);
    assert_eq!(items[0].state, "open");
    assert_eq!(items[0].labels, vec!["terminal"]);

    let detail_json = r###"{
      "number": 42,
      "title": "Add bracketed paste",
      "state": "OPEN",
      "isDraft": false,
      "author": {"login": "alice"},
      "headRefName": "feat/paste",
      "baseRefName": "main",
      "updatedAt": "2026-12-18T10:20:00Z",
      "url": "https://github.com/org/repo/pull/42",
      "labels": [],
      "body": "## Summary\nSafe paste handling.",
      "additions": 40,
      "deletions": 5,
      "changedFiles": 2,
      "reviewDecision": "APPROVED",
      "mergeable": "MERGEABLE",
      "statusCheckRollup": [
        {"name": "cargo test", "status": "COMPLETED", "conclusion": "SUCCESS", "detailsUrl": "https://github.com/org/repo/actions/runs/1"}
      ],
      "comments": [
        {"author": {"login": "bob"}, "body": "LGTM!", "createdAt": "2026-12-18T11:00:00Z"}
      ]
    }"###;
    let detail = parse_gh_pr_detail_json(detail_json).unwrap();
    assert_eq!(detail.additions, 40);
    assert_eq!(detail.changed_files, 2);
    assert_eq!(detail.checks.len(), 1);
    assert_eq!(detail.checks[0].conclusion, "success");
    assert_eq!(detail.comments.len(), 1);
    assert_eq!(detail.comments[0].author, "bob");
  }

  #[test]
  fn parses_glab_mr_list_and_detail_json_cleanly() {
    let list_json = r#"[
      {
        "iid": 17,
        "title": "Self-managed TLS bundle",
        "state": "opened",
        "draft": true,
        "author": {"username": "chen"},
        "source_branch": "fix/tls",
        "target_branch": "main",
        "updated_at": "2026-12-18T09:15:00Z",
        "web_url": "https://gitlab.example.com/grp/app/-/merge_requests/17",
        "labels": ["security", "infra"]
      }
    ]"#;
    let items = parse_glab_mr_list_json(list_json).unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].number, 17);
    assert_eq!(items[0].state, "open");
    assert!(items[0].is_draft);

    let detail_json = r#"{
      "iid": 17,
      "title": "Self-managed TLS bundle",
      "state": "opened",
      "draft": false,
      "author": {"username": "chen"},
      "source_branch": "fix/tls",
      "target_branch": "main",
      "updated_at": "2026-12-18T09:15:00Z",
      "web_url": "https://gitlab.example.com/grp/app/-/merge_requests/17",
      "labels": ["security"],
      "description": "Adds custom CA merge.",
      "changes_count": "4",
      "detailed_merge_status": "mergeable",
      "head_pipeline": {"id": 901, "status": "success", "web_url": "https://gitlab.example.com/grp/app/-/pipelines/901"},
      "notes": [
        {"system": true, "author": {"username": "bot"}, "body": "assigned", "created_at": "2026-12-18T09:16:00Z"},
        {"system": false, "author": {"username": "lin"}, "body": "Verified on staging.", "created_at": "2026-12-18T09:20:00Z"}
      ]
    }"#;
    let detail = parse_glab_mr_detail_json(detail_json).unwrap();
    assert_eq!(detail.changed_files, 4);
    assert_eq!(detail.checks.len(), 1);
    assert_eq!(detail.checks[0].name, "Pipeline #901");
    assert_eq!(detail.comments.len(), 1);
    assert_eq!(detail.comments[0].author, "lin");

    let repo = parse_remote_forge_url("https://gitlab.example.com/grp/app.git").unwrap();
    let cite_en = format_local_pr_chat_citation(&repo, &detail, Locale::EnUs);
    assert!(cite_en.contains("MR #17"));
    let cite_zh = format_local_pr_chat_citation(&repo, &detail, Locale::ZhCn);
    assert!(cite_zh.contains("MR #17"));
  }
}
