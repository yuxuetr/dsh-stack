//! Local filesystem browser, bounded file reader, and hardened read-only Git inspector
//! for Desktop native local projects (zero extra crates, zero JS `eval`, zero panics).

use std::path::{Component, Path, PathBuf};

use dsh_client_rs::{
  GitBranchesResponse, GitCommitDetailResponse, GitCommitRefBadge, GitDiffFile, GitDiffHunk,
  GitDiffQuery, GitDiffResponse, GitGraphQuery, GitGraphResponse, GitStatusEntry,
  GitStatusResponse, WorkspaceDirectoryEntry, WorkspaceDirectoryListing, WorkspaceFileBytes,
  WorkspaceFileSearchMatch, WorkspaceFileText,
};

const MAX_DIR_ENTRIES: usize = 500;
const MAX_SEARCH_VISITED: usize = 15_000;
const DEFAULT_TEXT_PAGE_LINES: u64 = 250;
const MAX_TEXT_PAGE_LINES: u64 = 2_000;
const MAX_TEXT_FILE_SCAN_BYTES: u64 = 16 * 1024 * 1024;
/// Maximum file size eligible for lightweight in-app local text editing (1 MiB).
pub const MAX_LOCAL_EDIT_BYTES: usize = 1024 * 1024;
const MAX_DIFF_PARSE_BYTES: usize = 1_500_000;
const MAX_STATUS_ENTRIES: usize = 500;

const SEARCH_SKIP_DIRS: &[&str] = &[
  ".git",
  ".hg",
  ".svn",
  "node_modules",
  "target",
  ".target",
  "dist",
  "build",
  ".next",
  ".nuxt",
  ".venv",
  "venv",
  "__pycache__",
  ".cache",
];

/// Whether direct local filesystem & local Git inspection is supported on this build target.
pub const fn is_local_fs_supported() -> bool {
  cfg!(all(
    feature = "desktop",
    unix,
    not(target_os = "ios"),
    not(target_os = "android")
  ))
}

/// Extract a short display title for a local project directory path.
pub fn local_project_name(path: &str) -> String {
  let trimmed = path.trim().trim_end_matches('/');
  if trimmed.is_empty() {
    return "/".to_string();
  }
  Path::new(trimmed)
    .file_name()
    .and_then(|n| n.to_str())
    .filter(|n| !n.is_empty())
    .map(str::to_string)
    .unwrap_or_else(|| trimmed.to_string())
}

/// Validate a Git object ID (4..=64 ASCII hex characters).
pub fn validate_git_sha(raw: &str) -> Option<&str> {
  let trimmed = raw.trim();
  if (4..=64).contains(&trimmed.len()) && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
    Some(trimmed)
  } else {
    None
  }
}

/// Validate a Git ref filter (non-empty, safe ASCII ref characters, no leading `-`).
pub fn validate_git_ref(raw: &str) -> Option<&str> {
  let trimmed = raw.trim();
  if trimmed.is_empty() || trimmed.len() > 256 || trimmed.starts_with('-') {
    return None;
  }
  if trimmed
    .bytes()
    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'/' | b'@' | b'^' | b'~' | b'-'))
    && !trimmed.contains("..")
  {
    Some(trimmed)
  } else {
    None
  }
}

/// Resolve `rel_path` strictly inside canonicalized `root`, blocking traversal & symlink escapes.
pub fn resolve_contained_path(root: &str, rel_path: &str) -> Result<(PathBuf, PathBuf, String), String> {
  let root_trimmed = root.trim();
  if root_trimmed.is_empty() || root_trimmed.contains('\0') {
    return Err("Local project root path is empty or invalid".to_string());
  }
  let root_real = std::fs::canonicalize(root_trimmed)
    .map_err(|err| format!("Cannot open local directory \"{root_trimmed}\": {err}"))?;
  if !root_real.is_dir() {
    return Err(format!("Path is not a directory: {root_trimmed}"));
  }

  let rel_trimmed = rel_path.trim().replace('\\', "/");
  if rel_trimmed.contains('\0') {
    return Err("Path contains NUL byte".to_string());
  }

  let mut clean_parts: Vec<String> = Vec::new();
  if !rel_trimmed.is_empty() && rel_trimmed != "." && rel_trimmed != "/" {
    let stripped = rel_trimmed.trim_start_matches("./").trim_matches('/');
    for comp in Path::new(stripped).components() {
      match comp {
        Component::Normal(seg) => {
          clean_parts.push(seg.to_string_lossy().to_string());
        }
        Component::CurDir => {}
        Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
          return Err(format!("Relative path escapes project root: {rel_path}"));
        }
      }
    }
  }

  let mut candidate = root_real.clone();
  for seg in &clean_parts {
    candidate.push(seg);
  }
  let target_real = std::fs::canonicalize(&candidate)
    .map_err(|err| format!("Cannot access \"{}\": {err}", candidate.display()))?;
  if target_real != root_real && !target_real.starts_with(&root_real) {
    return Err("Target path resolves outside the selected local project root".to_string());
  }

  let normalized_rel = if clean_parts.is_empty() {
    ".".to_string()
  } else {
    clean_parts.join("/")
  };
  Ok((root_real, target_real, normalized_rel))
}

/// Resolve a concrete absolute directory path for `(root, rel_dir)` (falling back to `root`).
pub fn resolve_local_dir_string(root: &str, rel_dir: &str) -> String {
  resolve_contained_path(root, rel_dir)
    .map(|(_, target, _)| {
      if target.is_dir() {
        target.to_string_lossy().to_string()
      } else {
        target
          .parent()
          .map(|p| p.to_string_lossy().to_string())
          .unwrap_or_else(|| root.to_string())
      }
    })
    .unwrap_or_else(|_| root.to_string())
}

/// Compute a lightweight version token from file metadata (`size:mtime_secs:mtime_nanos`).
fn metadata_version_token(meta: &std::fs::Metadata) -> String {
  let len = meta.len();
  let (secs, nanos) = meta
    .modified()
    .ok()
    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
    .map(|d| (d.as_secs(), d.subsec_nanos()))
    .unwrap_or((0, 0));
  format!("{len}:{secs}:{nanos}")
}

/// Validate a repo-relative file path passed to local Git index commands (rejects option injection and traversal).
pub fn validate_git_rel_path(raw: &str) -> Result<&str, String> {
  let trimmed = raw.trim();
  if trimmed.is_empty()
    || trimmed.len() > 1024
    || trimmed.starts_with('/')
    || trimmed.starts_with('-')
    || trimmed.contains('\0')
    || trimmed.chars().any(char::is_control)
  {
    return Err(format!("Invalid repository file path: {raw}"));
  }
  for comp in Path::new(trimmed).components() {
    if matches!(
      comp,
      Component::ParentDir | Component::RootDir | Component::Prefix(_)
    ) {
      return Err(format!("Repository file path escapes repo root: {raw}"));
    }
  }
  Ok(trimmed)
}

/// Inspect the current disk version token (`size:mtime_secs:mtime_nanos`) for a local file.
/// Returns `Ok(None)` when the file has been deleted or moved.
pub fn stat_local_file_version(root: &str, rel_path: &str) -> Result<Option<String>, String> {
  let Ok((_root_real, file_real, _)) = resolve_contained_path(root, rel_path) else {
    return Ok(None);
  };
  match std::fs::metadata(&file_real) {
    Ok(meta) if meta.is_file() => Ok(Some(metadata_version_token(&meta))),
    Ok(_) => Ok(None),
    Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
    Err(err) => Err(format!("Failed to stat file \"{}\": {err}", file_real.display())),
  }
}

/// Read the complete UTF-8 contents of a bounded local file (<= 1 MiB) together with its version token.
pub fn read_local_file_full_text(root: &str, rel_path: &str) -> Result<(String, String), String> {
  let (_root_real, file_real, _) = resolve_contained_path(root, rel_path)?;
  let meta = std::fs::metadata(&file_real)
    .map_err(|err| format!("Failed to stat file \"{}\": {err}", file_real.display()))?;
  if !meta.is_file() {
    return Err(format!("Not a regular file: {}", file_real.display()));
  }
  if meta.len() > MAX_LOCAL_EDIT_BYTES as u64 {
    return Err(format!(
      "File size ({} bytes) exceeds 1 MiB inline edit limit",
      meta.len()
    ));
  }
  let bytes = std::fs::read(&file_real)
    .map_err(|err| format!("Failed to read file \"{}\": {err}", file_real.display()))?;
  let text = String::from_utf8(bytes)
    .map_err(|_| "File is not valid UTF-8 and cannot be edited inline".to_string())?;
  Ok((text, metadata_version_token(&meta)))
}

/// Atomically save UTF-8 text back to a contained local file with optional optimistic version check.
pub fn write_local_file_text(
  root: &str,
  rel_path: &str,
  content: &str,
  expected_version: Option<&str>,
) -> Result<String, String> {
  use std::io::Write;

  if content.len() > MAX_LOCAL_EDIT_BYTES {
    return Err(format!(
      "Edited content ({} bytes) exceeds 1 MiB inline edit limit",
      content.len()
    ));
  }
  let (_root_real, file_real, _) = resolve_contained_path(root, rel_path)?;
  let meta = std::fs::metadata(&file_real)
    .map_err(|err| format!("Failed to stat file \"{}\": {err}", file_real.display()))?;
  if !meta.is_file() {
    return Err(format!("Not a regular file: {}", file_real.display()));
  }
  if let Some(exp) = expected_version {
    let actual = metadata_version_token(&meta);
    if actual != exp {
      return Err(
        "VERSION_CONFLICT: File was modified on disk since you opened it. Reload to avoid overwriting external changes."
          .to_string(),
      );
    }
  }

  let parent = file_real
    .parent()
    .ok_or_else(|| format!("Cannot resolve parent directory for {}", file_real.display()))?;
  let fname = file_real
    .file_name()
    .and_then(|n| n.to_str())
    .unwrap_or("file");
  let stamp = std::time::SystemTime::now()
    .duration_since(std::time::UNIX_EPOCH)
    .map(|d| d.as_nanos())
    .unwrap_or(0);
  let tmp_path = parent.join(format!(".{fname}.dsh-edit-{}-{stamp}", std::process::id()));

  let write_res: Result<(), String> = (|| {
    let mut f = std::fs::File::create(&tmp_path)
      .map_err(|err| format!("Failed to create temporary file: {err}"))?;
    f.write_all(content.as_bytes())
      .map_err(|err| format!("Failed to write file contents: {err}"))?;
    f.sync_all()
      .map_err(|err| format!("Failed to sync file to disk: {err}"))?;
    let _ = std::fs::set_permissions(&tmp_path, meta.permissions());
    std::fs::rename(&tmp_path, &file_real)
      .map_err(|err| format!("Failed to replace target file atomically: {err}"))?;
    Ok(())
  })();

  if let Err(err) = write_res {
    let _ = std::fs::remove_file(&tmp_path);
    return Err(err);
  }

  let updated_meta = std::fs::metadata(&file_real)
    .map_err(|err| format!("Saved file, but failed to re-stat version: {err}"))?;
  Ok(metadata_version_token(&updated_meta))
}

/// List one directory inside `root`, bounded to [`MAX_DIR_ENTRIES`].
pub fn list_local_directory(root: &str, rel_path: &str) -> Result<WorkspaceDirectoryListing, String> {
  let (_root_real, dir_real, norm_rel) = resolve_contained_path(root, rel_path)?;
  if !dir_real.is_dir() {
    return Err(format!("Not a directory: {}", dir_real.display()));
  }

  let read_dir = std::fs::read_dir(&dir_real)
    .map_err(|err| format!("Failed to read directory \"{}\": {err}", dir_real.display()))?;

  let mut entries = Vec::new();
  let mut truncated = false;
  for item in read_dir {
    let Ok(entry) = item else {
      continue;
    };
    if entries.len() >= MAX_DIR_ENTRIES {
      truncated = true;
      break;
    }
    let name = entry.file_name().to_string_lossy().to_string();
    let file_type = entry.file_type().ok();
    let meta = std::fs::metadata(entry.path()).ok();
    let is_dir = meta
      .as_ref()
      .map(|m| m.is_dir())
      .or_else(|| file_type.as_ref().map(|ft| ft.is_dir()))
      .unwrap_or(false);
    let entry_type = if is_dir {
      "directory".to_string()
    } else if file_type.as_ref().is_some_and(|ft| ft.is_symlink()) {
      "symlink".to_string()
    } else {
      "file".to_string()
    };
    let size = if is_dir {
      None
    } else {
      meta.as_ref().map(|m| m.len())
    };
    entries.push(WorkspaceDirectoryEntry {
      name,
      entry_type,
      size,
    });
  }

  Ok(WorkspaceDirectoryListing {
    path: norm_rel,
    entries,
    truncated,
  })
}

/// Search filenames recursively inside `root` with bounded traversal and directory exclusions.
pub fn search_local_files(
  root: &str,
  query: &str,
  limit: usize,
) -> Result<Vec<WorkspaceFileSearchMatch>, String> {
  let needle = query.trim().to_ascii_lowercase();
  if needle.is_empty() {
    return Ok(Vec::new());
  }
  let max_matches = limit.clamp(1, 200);
  let (root_real, _, _) = resolve_contained_path(root, ".")?;

  let mut matches = Vec::new();
  let mut stack: Vec<(PathBuf, String)> = vec![(root_real, String::new())];
  let mut visited = 0usize;

  while let Some((dir_path, rel_prefix)) = stack.pop() {
    if matches.len() >= max_matches || visited >= MAX_SEARCH_VISITED {
      break;
    }
    let Ok(rd) = std::fs::read_dir(&dir_path) else {
      continue;
    };
    let mut subdirs: Vec<(PathBuf, String)> = Vec::new();
    for item in rd {
      if matches.len() >= max_matches || visited >= MAX_SEARCH_VISITED {
        break;
      }
      let Ok(entry) = item else {
        continue;
      };
      visited += 1;
      let name = entry.file_name().to_string_lossy().to_string();
      let Ok(ft) = entry.file_type() else {
        continue;
      };
      if ft.is_symlink() {
        continue;
      }
      let is_dir = ft.is_dir();
      if is_dir && SEARCH_SKIP_DIRS.contains(&name.as_str()) {
        continue;
      }
      let rel = if rel_prefix.is_empty() {
        name.clone()
      } else {
        format!("{rel_prefix}/{name}")
      };
      if rel.to_ascii_lowercase().contains(&needle) {
        matches.push(WorkspaceFileSearchMatch {
          path: rel.clone(),
          entry_type: if is_dir {
            "directory".to_string()
          } else {
            "file".to_string()
          },
        });
      }
      if is_dir {
        subdirs.push((entry.path(), rel));
      }
    }
    // Push in reverse alphabetical order so pops visit shallower entries predictably.
    subdirs.sort_by(|a, b| b.1.cmp(&a.1));
    stack.extend(subdirs);
  }

  matches.sort_by(|a, b| a.path.len().cmp(&b.path.len()).then_with(|| a.path.cmp(&b.path)));
  Ok(matches)
}

/// Read a paginated slice of UTF-8 text lines from a local file inside `root`.
pub fn read_local_file_text(
  root: &str,
  rel_path: &str,
  offset: Option<u64>,
  limit: Option<u64>,
) -> Result<WorkspaceFileText, String> {
  use std::io::Read;

  let (_root_real, file_real, _) = resolve_contained_path(root, rel_path)?;
  let meta = std::fs::metadata(&file_real)
    .map_err(|err| format!("Failed to stat file \"{}\": {err}", file_real.display()))?;
  if !meta.is_file() {
    return Err(format!("Not a regular file: {}", file_real.display()));
  }
  if meta.len() > MAX_TEXT_FILE_SCAN_BYTES {
    return Err(format!(
      "File size ({} bytes) exceeds 16 MiB text preview limit",
      meta.len()
    ));
  }

  let mut file = std::fs::File::open(&file_real)
    .map_err(|err| format!("Failed to open file \"{}\": {err}", file_real.display()))?;
  let mut bytes = Vec::with_capacity(meta.len().min(65_536) as usize);
  file
    .read_to_end(&mut bytes)
    .map_err(|err| format!("Failed to read file \"{}\": {err}", file_real.display()))?;

  let probe_len = bytes.len().min(8192);
  if bytes[..probe_len].contains(&0u8) {
    return Err("Binary file cannot be rendered as UTF-8 text".to_string());
  }

  let content = String::from_utf8_lossy(&bytes);
  let start_line = offset.unwrap_or(1).max(1);
  let page_limit = limit
    .unwrap_or(DEFAULT_TEXT_PAGE_LINES)
    .clamp(1, MAX_TEXT_PAGE_LINES);

  let mut out_lines: Vec<&str> = Vec::new();
  let mut line_no = 0u64;
  let mut has_more = false;
  for line in content.lines() {
    line_no += 1;
    if line_no < start_line {
      continue;
    }
    if (out_lines.len() as u64) < page_limit {
      out_lines.push(line);
    } else {
      has_more = true;
      break;
    }
  }

  let lines_read = out_lines.len() as u64;
  Ok(WorkspaceFileText {
    absolute_path: file_real.to_string_lossy().to_string(),
    version: metadata_version_token(&meta),
    bytes: Some(meta.len()),
    offset: start_line,
    text: out_lines.join("\n"),
    lines: lines_read,
    eof: !has_more,
  })
}

/// Read up to `max_bytes + 1` bytes from a local file inside `root` for bounded image/PDF preview.
pub fn read_local_file_bytes(
  root: &str,
  rel_path: &str,
  max_bytes: usize,
) -> Result<WorkspaceFileBytes, String> {
  use std::io::Read;

  let (_root_real, file_real, _) = resolve_contained_path(root, rel_path)?;
  let meta = std::fs::metadata(&file_real)
    .map_err(|err| format!("Failed to stat file \"{}\": {err}", file_real.display()))?;
  if !meta.is_file() {
    return Err(format!("Not a regular file: {}", file_real.display()));
  }

  let read_cap = max_bytes.saturating_add(1);
  let file = std::fs::File::open(&file_real)
    .map_err(|err| format!("Failed to open file \"{}\": {err}", file_real.display()))?;
  let mut data = Vec::with_capacity(meta.len().min(read_cap as u64) as usize);
  file
    .take(read_cap as u64)
    .read_to_end(&mut data)
    .map_err(|err| format!("Failed to read file bytes: {err}"))?;

  let eof = data.len() <= max_bytes && (data.len() as u64) >= meta.len();
  Ok(WorkspaceFileBytes {
    absolute_path: file_real.to_string_lossy().to_string(),
    version: metadata_version_token(&meta),
    bytes: Some(meta.len()),
    offset: 0,
    data,
    eof,
  })
}

// ---------------------------------------------------------------------------
// Hardened Read-Only Local Git Inspection (mirrors server git.mjs invariants)
// ---------------------------------------------------------------------------

/// Parse `git show`/`git log` `%D` decoration list into typed [`GitCommitRefBadge`] badges.
pub fn parse_git_decorations(raw: &str) -> Vec<GitCommitRefBadge> {
  let mut badges = Vec::new();
  for part in raw.split(',') {
    let token = part.trim();
    if token.is_empty() {
      continue;
    }
    if let Some(target) = token.strip_prefix("HEAD -> ") {
      let name = target
        .strip_prefix("refs/heads/")
        .unwrap_or(target)
        .to_string();
      badges.push(GitCommitRefBadge {
        kind: "local".to_string(),
        name,
        is_head: true,
      });
    } else if token == "HEAD" {
      badges.push(GitCommitRefBadge {
        kind: "head".to_string(),
        name: "HEAD".to_string(),
        is_head: true,
      });
    } else if let Some(tag) = token.strip_prefix("tag: ") {
      let name = tag.strip_prefix("refs/tags/").unwrap_or(tag).to_string();
      badges.push(GitCommitRefBadge {
        kind: "tag".to_string(),
        name,
        is_head: false,
      });
    } else if let Some(local) = token.strip_prefix("refs/heads/") {
      badges.push(GitCommitRefBadge {
        kind: "local".to_string(),
        name: local.to_string(),
        is_head: false,
      });
    } else if let Some(remote) = token.strip_prefix("refs/remotes/") {
      if remote.ends_with("/HEAD") {
        continue;
      }
      badges.push(GitCommitRefBadge {
        kind: "remote".to_string(),
        name: remote.to_string(),
        is_head: false,
      });
    } else if let Some(tag) = token.strip_prefix("refs/tags/") {
      badges.push(GitCommitRefBadge {
        kind: "tag".to_string(),
        name: tag.to_string(),
        is_head: false,
      });
    }
  }
  badges
}

/// Parse `git status --porcelain=v2 --branch -z` stdout into [`GitStatusResponse`].
pub fn parse_git_status_v2(raw: &str, repo_root: String) -> GitStatusResponse {
  let mut resp = GitStatusResponse {
    is_git_repo: true,
    repo_root: Some(repo_root),
    ..Default::default()
  };

  let mut tokens = raw.split('\0').peekable();
  let mut total_entries = 0usize;

  while let Some(rec) = tokens.next() {
    if rec.is_empty() {
      continue;
    }
    if let Some(rest) = rec.strip_prefix("# branch.oid ") {
      let trimmed = rest.trim();
      if trimmed != "(initial)" && !trimmed.is_empty() {
        resp.oid = Some(trimmed.to_string());
      }
      continue;
    }
    if let Some(rest) = rec.strip_prefix("# branch.head ") {
      let trimmed = rest.trim();
      if trimmed == "(detached)" {
        resp.detached = true;
      } else if !trimmed.is_empty() {
        resp.branch = Some(trimmed.to_string());
      }
      continue;
    }
    if let Some(rest) = rec.strip_prefix("# branch.upstream ") {
      let trimmed = rest.trim();
      if !trimmed.is_empty() {
        resp.upstream = Some(trimmed.to_string());
      }
      continue;
    }
    if let Some(rest) = rec.strip_prefix("# branch.ab ") {
      for part in rest.split_whitespace() {
        if let Some(a) = part.strip_prefix('+') {
          resp.ahead = a.parse::<u32>().unwrap_or(0);
        } else if let Some(b) = part.strip_prefix('-') {
          resp.behind = b.parse::<u32>().unwrap_or(0);
        }
      }
      continue;
    }
    if rec.starts_with("# ") {
      continue;
    }

    if total_entries >= MAX_STATUS_ENTRIES {
      resp.truncated = true;
      if rec.starts_with("2 ") {
        let _ = tokens.next();
      }
      continue;
    }

    if let Some(path) = rec.strip_prefix("? ") {
      resp.untracked.push(path.to_string());
      total_entries += 1;
    } else if rec.starts_with("1 ") {
      let mut parts = rec.splitn(9, ' ');
      let _tag = parts.next();
      let xy = parts.next().unwrap_or("..");
      for _ in 0..6 {
        let _ = parts.next();
      }
      if let Some(path) = parts.next() {
        let mut chars = xy.chars();
        let x = chars.next().unwrap_or('.');
        let y = chars.next().unwrap_or('.');
        if x != '.' {
          resp.staged.push(GitStatusEntry {
            path: path.to_string(),
            orig_path: None,
            status: x.to_string(),
          });
          total_entries += 1;
        }
        if y != '.' {
          resp.unstaged.push(GitStatusEntry {
            path: path.to_string(),
            orig_path: None,
            status: y.to_string(),
          });
          total_entries += 1;
        }
      }
    } else if rec.starts_with("2 ") {
      let orig = tokens.next().map(str::to_string);
      let mut parts = rec.splitn(10, ' ');
      let _tag = parts.next();
      let xy = parts.next().unwrap_or("..");
      for _ in 0..7 {
        let _ = parts.next();
      }
      if let Some(path) = parts.next() {
        let mut chars = xy.chars();
        let x = chars.next().unwrap_or('.');
        let y = chars.next().unwrap_or('.');
        if x != '.' {
          resp.staged.push(GitStatusEntry {
            path: path.to_string(),
            orig_path: orig.clone(),
            status: x.to_string(),
          });
          total_entries += 1;
        }
        if y != '.' {
          resp.unstaged.push(GitStatusEntry {
            path: path.to_string(),
            orig_path: orig,
            status: y.to_string(),
          });
          total_entries += 1;
        }
      }
    } else if rec.starts_with("u ") {
      let mut parts = rec.splitn(11, ' ');
      for _ in 0..10 {
        let _ = parts.next();
      }
      if let Some(path) = parts.next() {
        resp.unstaged.push(GitStatusEntry {
          path: path.to_string(),
          orig_path: None,
          status: "U".to_string(),
        });
        total_entries += 1;
      }
    }
  }

  resp.clean = resp.staged.is_empty() && resp.unstaged.is_empty() && resp.untracked.is_empty();
  resp
}

fn parse_hunk_header(header: &str) -> Option<(u32, u32, u32, u32)> {
  // Format: `@@ -old_start[,old_lines] +new_start[,new_lines] @@ ...`
  let rest = header.strip_prefix("@@ ")?;
  let end = rest.find(" @@")?;
  let range_str = &rest[..end];
  let mut parts = range_str.split_whitespace();
  let old_part = parts.next()?.strip_prefix('-')?;
  let new_part = parts.next()?.strip_prefix('+')?;

  let parse_pair = |s: &str| -> Option<(u32, u32)> {
    if let Some((a, b)) = s.split_once(',') {
      Some((a.parse().ok()?, b.parse().ok()?))
    } else {
      Some((s.parse().ok()?, 1))
    }
  };
  let (os, ol) = parse_pair(old_part)?;
  let (ns, nl) = parse_pair(new_part)?;
  Some((os, ol, ns, nl))
}

/// Parse standard Git unified diff text into bounded [`GitDiffFile`] entries with hunks.
pub fn parse_unified_diff(raw: &str) -> (Vec<GitDiffFile>, bool) {
  let truncated = raw.len() > MAX_DIFF_PARSE_BYTES;
  let slice = if truncated {
    let mut end = MAX_DIFF_PARSE_BYTES;
    while end > 0 && !raw.is_char_boundary(end) {
      end -= 1;
    }
    &raw[..end]
  } else {
    raw
  };

  let mut files: Vec<GitDiffFile> = Vec::new();
  let mut current_file: Option<GitDiffFile> = None;
  let mut current_hunk: Option<GitDiffHunk> = None;

  let flush_hunk = |file: &mut Option<GitDiffFile>, hunk: &mut Option<GitDiffHunk>| {
    if let (Some(f), Some(h)) = (file.as_mut(), hunk.take()) {
      f.hunks.push(h);
    }
  };

  for line in slice.lines() {
    if let Some(rest) = line.strip_prefix("diff --git ") {
      flush_hunk(&mut current_file, &mut current_hunk);
      if let Some(prev) = current_file.take() {
        files.push(prev);
      }
      let (old_guess, new_guess) = if let Some((a, b)) = rest.split_once(" b/") {
        (
          a.strip_prefix("a/").unwrap_or(a).to_string(),
          b.to_string(),
        )
      } else {
        (String::new(), rest.to_string())
      };
      current_file = Some(GitDiffFile {
        path: new_guess,
        old_path: if old_guess.is_empty() {
          None
        } else {
          Some(old_guess)
        },
        status: "M".to_string(),
        binary: false,
        additions: 0,
        deletions: 0,
        hunks: Vec::new(),
      });
      continue;
    }

    let Some(file) = current_file.as_mut() else {
      continue;
    };

    if line.starts_with("new file mode ") {
      file.status = "A".to_string();
      file.old_path = None;
    } else if line.starts_with("deleted file mode ") {
      file.status = "D".to_string();
    } else if let Some(from) = line.strip_prefix("rename from ") {
      file.status = "R".to_string();
      file.old_path = Some(from.to_string());
    } else if let Some(to) = line.strip_prefix("rename to ") {
      file.status = "R".to_string();
      file.path = to.to_string();
    } else if let Some(from) = line.strip_prefix("copy from ") {
      file.status = "C".to_string();
      file.old_path = Some(from.to_string());
    } else if let Some(to) = line.strip_prefix("copy to ") {
      file.status = "C".to_string();
      file.path = to.to_string();
    } else if line.starts_with("Binary files ") || line == "GIT binary patch" {
      file.binary = true;
    } else if let Some(p) = line.strip_prefix("--- ") {
      if p != "/dev/null" {
        let clean = p.strip_prefix("a/").unwrap_or(p).to_string();
        if file.old_path.is_none() || file.status == "D" {
          file.old_path = Some(clean.clone());
          if file.status == "D" {
            file.path = clean;
          }
        }
      }
    } else if let Some(p) = line.strip_prefix("+++ ") {
      if p != "/dev/null" {
        file.path = p.strip_prefix("b/").unwrap_or(p).to_string();
      }
    } else if line.starts_with("@@ ") {
      flush_hunk(&mut current_file, &mut current_hunk);
      if let Some((os, ol, ns, nl)) = parse_hunk_header(line) {
        current_hunk = Some(GitDiffHunk {
          header: line.to_string(),
          old_start: os,
          old_lines: ol,
          new_start: ns,
          new_lines: nl,
          lines: Vec::new(),
        });
      }
    } else if let Some(hunk) = current_hunk.as_mut() {
      if line.starts_with('+') {
        file.additions = file.additions.saturating_add(1);
        hunk.lines.push(line.to_string());
      } else if line.starts_with('-') {
        file.deletions = file.deletions.saturating_add(1);
        hunk.lines.push(line.to_string());
      } else if line.starts_with(' ') || line.starts_with('\\') {
        hunk.lines.push(line.to_string());
      }
    }
  }

  flush_hunk(&mut current_file, &mut current_hunk);
  if let Some(last) = current_file.take() {
    files.push(last);
  }
  // Drop redundant `old_path` when unchanged.
  for f in &mut files {
    if f.old_path.as_deref() == Some(f.path.as_str()) {
      f.old_path = None;
    }
  }
  (files, truncated)
}

#[cfg(all(
  feature = "desktop",
  unix,
  not(target_os = "ios"),
  not(target_os = "android")
))]
mod local_git_impl {
  use std::collections::HashMap;
  use std::process::{Command, Stdio};

  use dsh_client_rs::{
    GitCommitFileStat, GitCommitMetadata, GitDiffScope, GitGraphCommit, GitLocalBranch,
    GitRefEntry,
  };

  use super::*;

  const MAX_GIT_STDOUT_BYTES: usize = 4 * 1024 * 1024;
  const MAX_COMMIT_FILES: usize = 500;
  const MAX_BRANCH_ENTRIES: usize = 200;
  const MAX_TAG_ENTRIES: usize = 100;
  const MAX_GRAPH_LIMIT: u32 = 200;
  const DEFAULT_GRAPH_LIMIT: u32 = 80;
  const MAX_GRAPH_SKIP: u32 = 10_000;

  fn run_git(cwd: &str, args: &[&str]) -> Result<String, String> {
    let mut cmd = Command::new("git");
    cmd
      .arg("-C")
      .arg(cwd)
      .args([
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "protocol.ext.allow=never",
        "-c",
        "protocol.file.allow=never",
        "-c",
        "core.quotepath=false",
      ])
      .args(args)
      .env("GIT_TERMINAL_PROMPT", "0")
      .env("GIT_OPTIONAL_LOCKS", "0")
      .stdin(Stdio::null());

    let output = cmd
      .output()
      .map_err(|err| format!("Failed to invoke local git: {err}"))?;
    if !output.status.success() {
      let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
      return Err(if stderr.is_empty() {
        format!("git exited with {}", output.status)
      } else {
        stderr
      });
    }
    let slice = if output.stdout.len() > MAX_GIT_STDOUT_BYTES {
      &output.stdout[..MAX_GIT_STDOUT_BYTES]
    } else {
      &output.stdout
    };
    Ok(String::from_utf8_lossy(slice).to_string())
  }

  fn resolve_git_toplevel(repo_path: &str) -> Result<Option<String>, String> {
    let trimmed = repo_path.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
      return Ok(None);
    }
    let real = std::fs::canonicalize(trimmed)
      .map_err(|err| format!("Local directory does not exist: {err}"))?;
    let dir_str = if real.is_dir() {
      real.to_string_lossy().to_string()
    } else {
      real
        .parent()
        .map(|p| p.to_string_lossy().to_string())
        .ok_or_else(|| "Invalid local repository path".to_string())?
    };

    let output = Command::new("git")
      .arg("-C")
      .arg(&dir_str)
      .args(["-c", "core.hooksPath=/dev/null", "rev-parse", "--show-toplevel"])
      .env("GIT_TERMINAL_PROMPT", "0")
      .env("GIT_OPTIONAL_LOCKS", "0")
      .stdin(Stdio::null())
      .output()
      .map_err(|err| format!("Failed to invoke local git: {err}"))?;
    if !output.status.success() {
      return Ok(None);
    }
    let root = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if root.is_empty() {
      Ok(None)
    } else {
      Ok(Some(root))
    }
  }

  pub fn local_git_status(repo_path: &str) -> Result<GitStatusResponse, String> {
    let Some(root) = resolve_git_toplevel(repo_path)? else {
      return Ok(GitStatusResponse {
        is_git_repo: false,
        ..Default::default()
      });
    };
    let out = run_git(&root, &["status", "--porcelain=v2", "--branch", "-z"])?;
    Ok(parse_git_status_v2(&out, root))
  }

  pub fn local_git_branches(repo_path: &str) -> Result<GitBranchesResponse, String> {
    let Some(root) = resolve_git_toplevel(repo_path)? else {
      return Ok(GitBranchesResponse {
        is_git_repo: false,
        ..Default::default()
      });
    };
    let out = run_git(
      &root,
      &[
        "for-each-ref",
        "--sort=-committerdate",
        "--format=%(refname)%09%(HEAD)%09%(objectname)%09%(upstream:short)%09%(committerdate:unix)%09%(contents:subject)",
        "refs/heads",
        "refs/remotes",
        "refs/tags",
      ],
    )?;

    let mut resp = GitBranchesResponse {
      is_git_repo: true,
      repo_root: Some(root),
      ..Default::default()
    };

    for line in out.lines() {
      let mut cols = line.splitn(6, '\t');
      let refname = cols.next().unwrap_or("");
      let head_mark = cols.next().unwrap_or("");
      let oid = cols.next().unwrap_or("").to_string();
      let upstream_raw = cols.next().unwrap_or("").trim();
      let date = cols.next().and_then(|d| d.parse::<i64>().ok()).unwrap_or(0);
      let subject = cols.next().unwrap_or("").to_string();

      if let Some(name) = refname.strip_prefix("refs/heads/") {
        if resp.locals.len() >= MAX_BRANCH_ENTRIES {
          continue;
        }
        let is_current = head_mark == "*";
        if is_current {
          resp.current = Some(name.to_string());
        }
        resp.locals.push(GitLocalBranch {
          name: name.to_string(),
          oid,
          upstream: (!upstream_raw.is_empty()).then(|| upstream_raw.to_string()),
          subject,
          date,
          is_current,
        });
      } else if let Some(name) = refname.strip_prefix("refs/remotes/") {
        if name.ends_with("/HEAD") || resp.remotes.len() >= MAX_BRANCH_ENTRIES {
          continue;
        }
        resp.remotes.push(GitRefEntry {
          name: name.to_string(),
          oid,
          subject,
          date,
        });
      } else if let Some(name) = refname.strip_prefix("refs/tags/") {
        if resp.tags.len() >= MAX_TAG_ENTRIES {
          continue;
        }
        resp.tags.push(GitRefEntry {
          name: name.to_string(),
          oid,
          subject,
          date,
        });
      }
    }

    Ok(resp)
  }

  pub fn local_git_graph(query: &GitGraphQuery) -> Result<GitGraphResponse, String> {
    let Some(root) = resolve_git_toplevel(&query.path)? else {
      return Ok(GitGraphResponse {
        is_git_repo: false,
        ..Default::default()
      });
    };
    let head_oid = run_git(&root, &["rev-parse", "--verify", "HEAD"])
      .ok()
      .map(|s| s.trim().to_string())
      .filter(|s| !s.is_empty());

    let limit = query
      .limit
      .unwrap_or(DEFAULT_GRAPH_LIMIT)
      .clamp(1, MAX_GRAPH_LIMIT);
    let skip = query.skip.unwrap_or(0).min(MAX_GRAPH_SKIP);
    let fetch_count = limit.saturating_add(1).to_string();
    let skip_str = skip.to_string();

    let mut owned_args: Vec<String> = vec![
      "log".to_string(),
      "--topo-order".to_string(),
      "--decorate=full".to_string(),
      "--format=%x1e%H%x1f%h%x1f%P%x1f%an%x1f%ae%x1f%ct%x1f%s%x1f%D".to_string(),
      format!("--max-count={fetch_count}"),
      format!("--skip={skip_str}"),
    ];

    if let Some(search) = query.search.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
      owned_args.push("--regexp-ignore-case".to_string());
      owned_args.push("--fixed-strings".to_string());
      owned_args.push(format!("--grep={search}"));
    }

    if let Some(branch_raw) = query.branch.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
      let valid = validate_git_ref(branch_raw)
        .ok_or_else(|| format!("Invalid Git branch/ref filter: {branch_raw}"))?;
      owned_args.push(valid.to_string());
    } else {
      owned_args.push("--all".to_string());
    }

    let arg_refs: Vec<&str> = owned_args.iter().map(String::as_str).collect();
    let raw = match run_git(&root, &arg_refs) {
      Ok(s) => s,
      Err(err) if err.contains("does not have any commits yet") => {
        return Ok(GitGraphResponse {
          is_git_repo: true,
          repo_root: Some(root),
          head_oid: None,
          commits: Vec::new(),
          has_more: false,
        });
      }
      Err(err) => return Err(err),
    };

    let mut commits = Vec::new();
    for rec in raw.split('\x1e') {
      let trimmed = rec.trim_matches(['\r', '\n']);
      if trimmed.is_empty() {
        continue;
      }
      let mut fields = trimmed.split('\x1f');
      let oid = fields.next().unwrap_or("").to_string();
      if oid.is_empty() {
        continue;
      }
      let short_oid = fields.next().unwrap_or("").to_string();
      let parents: Vec<String> = fields
        .next()
        .unwrap_or("")
        .split_whitespace()
        .map(str::to_string)
        .collect();
      let author_name = fields.next().unwrap_or("").to_string();
      let author_email = fields.next().unwrap_or("").to_string();
      let timestamp = fields
        .next()
        .and_then(|t| t.parse::<i64>().ok())
        .unwrap_or(0);
      let subject = fields.next().unwrap_or("").to_string();
      let deco_raw = fields.next().unwrap_or("");
      let refs = parse_git_decorations(deco_raw);

      commits.push(GitGraphCommit {
        oid,
        short_oid,
        parents,
        author_name,
        author_email,
        timestamp,
        subject,
        refs,
      });
    }

    let has_more = commits.len() > limit as usize;
    if has_more {
      commits.truncate(limit as usize);
    }

    Ok(GitGraphResponse {
      is_git_repo: true,
      repo_root: Some(root),
      head_oid,
      commits,
      has_more,
    })
  }

  pub fn local_git_commit(repo_path: &str, sha: &str) -> Result<GitCommitDetailResponse, String> {
    let valid_sha = validate_git_sha(sha)
      .ok_or_else(|| format!("Invalid Git commit SHA: {sha}"))?;
    let root = resolve_git_toplevel(repo_path)?
      .ok_or_else(|| "Directory is not a Git repository".to_string())?;

    let meta_out = run_git(
      &root,
      &[
        "show",
        "--no-patch",
        "--decorate=full",
        "--format=%H%x1f%h%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%cn%x1f%ct%x1f%s%x1f%b%x1f%D",
        valid_sha,
        "--",
      ],
    )?;

    let mut fields = meta_out.split('\x1f');
    let commit = GitCommitMetadata {
      oid: fields.next().unwrap_or("").trim().to_string(),
      short_oid: fields.next().unwrap_or("").trim().to_string(),
      parents: fields
        .next()
        .unwrap_or("")
        .split_whitespace()
        .map(str::to_string)
        .collect(),
      author_name: fields.next().unwrap_or("").to_string(),
      author_email: fields.next().unwrap_or("").to_string(),
      timestamp: fields.next().and_then(|v| v.parse().ok()).unwrap_or(0),
      committer_name: fields.next().unwrap_or("").to_string(),
      committer_timestamp: fields.next().and_then(|v| v.parse().ok()).unwrap_or(0),
      subject: fields.next().unwrap_or("").to_string(),
      body: fields.next().unwrap_or("").trim_end().to_string(),
      refs: parse_git_decorations(fields.next().unwrap_or("").trim()),
    };

    let status_out = run_git(
      &root,
      &[
        "show",
        "--format=",
        "--name-status",
        "--find-renames",
        valid_sha,
        "--",
      ],
    )?;
    let numstat_out = run_git(
      &root,
      &[
        "show",
        "--format=",
        "--numstat",
        "--find-renames",
        valid_sha,
        "--",
      ],
    )?;

    let mut stats_map: HashMap<String, (u32, u32, bool)> = HashMap::new();
    for line in numstat_out.lines() {
      let mut cols = line.splitn(3, '\t');
      let Some(add_s) = cols.next() else { continue };
      let Some(del_s) = cols.next() else { continue };
      let Some(path_s) = cols.next() else { continue };
      let binary = add_s == "-" || del_s == "-";
      let additions = add_s.parse::<u32>().unwrap_or(0);
      let deletions = del_s.parse::<u32>().unwrap_or(0);
      stats_map.insert(path_s.to_string(), (additions, deletions, binary));
    }

    let mut files = Vec::new();
    let mut total_files = 0usize;
    let mut truncated = false;
    for line in status_out.lines() {
      if line.trim().is_empty() {
        continue;
      }
      let cols: Vec<&str> = line.split('\t').collect();
      if cols.len() < 2 {
        continue;
      }
      total_files += 1;
      if files.len() >= MAX_COMMIT_FILES {
        truncated = true;
        continue;
      }
      let raw_status = cols[0];
      let status_code = raw_status
        .chars()
        .next()
        .map(|c| c.to_string())
        .unwrap_or_else(|| "M".to_string());
      let (path, old_path) = if (status_code == "R" || status_code == "C") && cols.len() >= 3 {
        (cols[2].to_string(), Some(cols[1].to_string()))
      } else {
        (cols[1].to_string(), None)
      };
      let (additions, deletions, binary) = stats_map
        .get(&path)
        .copied()
        .unwrap_or((0, 0, false));
      files.push(GitCommitFileStat {
        path,
        old_path,
        status: status_code,
        additions,
        deletions,
        binary,
      });
    }

    Ok(GitCommitDetailResponse {
      repo_root: root,
      commit,
      files,
      total_files,
      truncated,
    })
  }

  pub fn local_git_diff(query: &GitDiffQuery) -> Result<GitDiffResponse, String> {
    let root = resolve_git_toplevel(&query.path)?
      .ok_or_else(|| "Directory is not a Git repository".to_string())?;
    let ctx = query.context.unwrap_or(3).min(20);
    let ctx_arg = format!("-U{ctx}");

    let mut owned_args: Vec<String> = match query.scope {
      GitDiffScope::Commit => {
        let sha_raw = query
          .sha
          .as_deref()
          .ok_or_else(|| "Commit SHA is required for commit diff".to_string())?;
        let valid_sha = validate_git_sha(sha_raw)
          .ok_or_else(|| format!("Invalid Git commit SHA: {sha_raw}"))?;
        vec![
          "show".to_string(),
          "--format=".to_string(),
          "--patch".to_string(),
          "--find-renames".to_string(),
          "--no-color".to_string(),
          ctx_arg,
          valid_sha.to_string(),
        ]
      }
      GitDiffScope::Staged => vec![
        "diff".to_string(),
        "--cached".to_string(),
        "--patch".to_string(),
        "--find-renames".to_string(),
        "--no-color".to_string(),
        ctx_arg,
      ],
      GitDiffScope::Unstaged => vec![
        "diff".to_string(),
        "--patch".to_string(),
        "--find-renames".to_string(),
        "--no-color".to_string(),
        ctx_arg,
      ],
    };

    owned_args.push("--".to_string());
    if let Some(file) = query.file.as_deref().map(str::trim).filter(|f| !f.is_empty()) {
      if file.contains('\0') {
        return Err("File filter contains NUL byte".to_string());
      }
      owned_args.push(file.to_string());
    }

    let arg_refs: Vec<&str> = owned_args.iter().map(String::as_str).collect();
    let raw = run_git(&root, &arg_refs)?;
    let (files, truncated) = parse_unified_diff(&raw);

    Ok(GitDiffResponse {
      repo_root: root,
      scope: query.scope.as_query_str().to_string(),
      sha: query.sha.clone(),
      truncated,
      files,
    })
  }

  pub fn local_git_stage_paths(repo_path: &str, paths: &[String]) -> Result<(), String> {
    if paths.is_empty() {
      return Ok(());
    }
    let root = resolve_git_toplevel(repo_path)?
      .ok_or_else(|| "Directory is not a Git repository".to_string())?;
    let mut owned_args = vec!["add".to_string(), "--".to_string()];
    for p in paths {
      owned_args.push(validate_git_rel_path(p)?.to_string());
    }
    let refs: Vec<&str> = owned_args.iter().map(String::as_str).collect();
    let _ = run_git(&root, &refs)?;
    Ok(())
  }

  pub fn local_git_stage_all(repo_path: &str) -> Result<(), String> {
    let root = resolve_git_toplevel(repo_path)?
      .ok_or_else(|| "Directory is not a Git repository".to_string())?;
    let _ = run_git(&root, &["add", "-A"])?;
    Ok(())
  }

  pub fn local_git_unstage_paths(repo_path: &str, paths: &[String]) -> Result<(), String> {
    if paths.is_empty() {
      return Ok(());
    }
    let root = resolve_git_toplevel(repo_path)?
      .ok_or_else(|| "Directory is not a Git repository".to_string())?;
    let mut owned_args = vec!["reset".to_string(), "HEAD".to_string(), "--".to_string()];
    for p in paths {
      owned_args.push(validate_git_rel_path(p)?.to_string());
    }
    let refs: Vec<&str> = owned_args.iter().map(String::as_str).collect();
    match run_git(&root, &refs) {
      Ok(_) => Ok(()),
      Err(err) if err.contains("ambiguous argument 'HEAD'") || err.contains("unborn") => {
        let mut fallback = vec!["rm".to_string(), "--cached".to_string(), "--".to_string()];
        for p in paths {
          fallback.push(validate_git_rel_path(p)?.to_string());
        }
        let fb_refs: Vec<&str> = fallback.iter().map(String::as_str).collect();
        let _ = run_git(&root, &fb_refs)?;
        Ok(())
      }
      Err(err) => Err(err),
    }
  }

  pub fn local_git_unstage_all(repo_path: &str) -> Result<(), String> {
    let root = resolve_git_toplevel(repo_path)?
      .ok_or_else(|| "Directory is not a Git repository".to_string())?;
    match run_git(&root, &["reset", "HEAD"]) {
      Ok(_) => Ok(()),
      Err(err) if err.contains("ambiguous argument 'HEAD'") || err.contains("unborn") => {
        let _ = run_git(&root, &["rm", "-r", "--cached", "."])?;
        Ok(())
      }
      Err(err) => Err(err),
    }
  }

  pub fn local_git_checkout_branch(repo_path: &str, branch: &str) -> Result<(), String> {
    let valid = validate_git_ref(branch)
      .ok_or_else(|| format!("Invalid local branch name: {branch}"))?;
    let root = resolve_git_toplevel(repo_path)?
      .ok_or_else(|| "Directory is not a Git repository".to_string())?;
    let ref_check = format!("refs/heads/{valid}");
    let _ = run_git(&root, &["show-ref", "--verify", "--quiet", &ref_check])
      .map_err(|_| format!("Local branch does not exist: {valid}"))?;
    match run_git(&root, &["switch", "--", valid]) {
      Ok(_) => Ok(()),
      Err(_) => {
        let _ = run_git(&root, &["checkout", valid, "--"])?;
        Ok(())
      }
    }
  }

  pub fn local_git_fetch(repo_path: &str) -> Result<String, String> {
    let root = resolve_git_toplevel(repo_path)?
      .ok_or_else(|| "Directory is not a Git repository".to_string())?;
    run_git(&root, &["fetch", "--prune"])
  }

  pub fn local_git_pull_ff_only(repo_path: &str) -> Result<String, String> {
    let root = resolve_git_toplevel(repo_path)?
      .ok_or_else(|| "Directory is not a Git repository".to_string())?;
    run_git(&root, &["pull", "--ff-only"])
  }
}

#[cfg(not(all(
  feature = "desktop",
  unix,
  not(target_os = "ios"),
  not(target_os = "android")
)))]
mod local_git_impl {
  use super::*;

  pub fn local_git_status(_repo_path: &str) -> Result<GitStatusResponse, String> {
    Err("Local Git inspection is only supported on Desktop".to_string())
  }

  pub fn local_git_branches(_repo_path: &str) -> Result<GitBranchesResponse, String> {
    Err("Local Git inspection is only supported on Desktop".to_string())
  }

  pub fn local_git_graph(_query: &GitGraphQuery) -> Result<GitGraphResponse, String> {
    Err("Local Git inspection is only supported on Desktop".to_string())
  }

  pub fn local_git_commit(_repo_path: &str, _sha: &str) -> Result<GitCommitDetailResponse, String> {
    Err("Local Git inspection is only supported on Desktop".to_string())
  }

  pub fn local_git_diff(_query: &GitDiffQuery) -> Result<GitDiffResponse, String> {
    Err("Local Git inspection is only supported on Desktop".to_string())
  }

  pub fn local_git_stage_paths(_repo_path: &str, _paths: &[String]) -> Result<(), String> {
    Err("Local Git actions are only supported on Desktop".to_string())
  }

  pub fn local_git_stage_all(_repo_path: &str) -> Result<(), String> {
    Err("Local Git actions are only supported on Desktop".to_string())
  }

  pub fn local_git_unstage_paths(_repo_path: &str, _paths: &[String]) -> Result<(), String> {
    Err("Local Git actions are only supported on Desktop".to_string())
  }

  pub fn local_git_unstage_all(_repo_path: &str) -> Result<(), String> {
    Err("Local Git actions are only supported on Desktop".to_string())
  }

  pub fn local_git_checkout_branch(_repo_path: &str, _branch: &str) -> Result<(), String> {
    Err("Local Git actions are only supported on Desktop".to_string())
  }

  pub fn local_git_fetch(_repo_path: &str) -> Result<String, String> {
    Err("Local Git actions are only supported on Desktop".to_string())
  }

  pub fn local_git_pull_ff_only(_repo_path: &str) -> Result<String, String> {
    Err("Local Git actions are only supported on Desktop".to_string())
  }
}

pub use local_git_impl::{
  local_git_branches, local_git_checkout_branch, local_git_commit, local_git_diff, local_git_fetch,
  local_git_graph, local_git_pull_ff_only, local_git_stage_all, local_git_stage_paths,
  local_git_status, local_git_unstage_all, local_git_unstage_paths,
};

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn validates_git_sha_and_ref_inputs_strictly() {
    assert_eq!(validate_git_sha("abcdef1234"), Some("abcdef1234"));
    assert_eq!(validate_git_sha("abc"), None);
    assert_eq!(validate_git_sha("--exec=evil"), None);
    assert_eq!(validate_git_sha("1234g567"), None);

    assert_eq!(validate_git_ref("main"), Some("main"));
    assert_eq!(validate_git_ref("feat/local-mode"), Some("feat/local-mode"));
    assert_eq!(validate_git_ref("-bad"), None);
    assert_eq!(validate_git_ref("a..b"), None);
    assert_eq!(validate_git_ref("bad ref"), None);
  }

  #[test]
  fn parses_git_decorations_and_status_v2_cleanly() {
    let badges = parse_git_decorations(
      "HEAD -> refs/heads/main, tag: refs/tags/v1.0.0, refs/remotes/origin/main, refs/remotes/origin/HEAD",
    );
    assert_eq!(badges.len(), 3);
    assert_eq!(badges[0].kind, "local");
    assert_eq!(badges[0].name, "main");
    assert!(badges[0].is_head);
    assert_eq!(badges[1].kind, "tag");
    assert_eq!(badges[1].name, "v1.0.0");
    assert_eq!(badges[2].kind, "remote");
    assert_eq!(badges[2].name, "origin/main");

    let status_raw = "# branch.oid 0123456789abcdef\0# branch.head main\0# branch.upstream origin/main\0# branch.ab +2 -1\01 M. N... 100644 100644 100644 aaa bbb src/app.rs\0? README.md\0";
    let status = parse_git_status_v2(status_raw, "/tmp/demo".to_string());
    assert!(status.is_git_repo);
    assert_eq!(status.branch.as_deref(), Some("main"));
    assert_eq!(status.ahead, 2);
    assert_eq!(status.behind, 1);
    assert!(!status.clean);
    assert_eq!(status.staged.len(), 1);
    assert_eq!(status.staged[0].path, "src/app.rs");
    assert_eq!(status.untracked, vec!["README.md"]);
  }

  #[test]
  fn parses_unified_diff_hunks_and_counts_additions_deletions() {
    let raw = "\
diff --git a/src/lib.rs b/src/lib.rs
index 1111111..2222222 100644
--- a/src/lib.rs
+++ b/src/lib.rs
@@ -1,3 +1,4 @@
 fn main() {
-  println!(\"old\");
+  println!(\"new\");
+  println!(\"extra\");
 }
";
    let (files, truncated) = parse_unified_diff(raw);
    assert!(!truncated);
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].path, "src/lib.rs");
    assert_eq!(files[0].status, "M");
    assert_eq!(files[0].additions, 2);
    assert_eq!(files[0].deletions, 1);
    assert_eq!(files[0].hunks.len(), 1);
    assert_eq!(files[0].hunks[0].old_start, 1);
    assert_eq!(files[0].hunks[0].new_lines, 4);
  }

  #[test]
  fn local_fs_lists_searches_reads_and_blocks_traversal() {
    let tmp = std::env::temp_dir().join(format!("dsh-local-fs-test-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(tmp.join("sub")).unwrap();
    std::fs::write(tmp.join("README.md"), "# Hello\nline 2\nline 3\n").unwrap();
    std::fs::write(tmp.join("sub/notes.txt"), "hello world").unwrap();
    let root = tmp.to_string_lossy().to_string();

    assert!(resolve_contained_path(&root, "../etc/passwd").is_err());

    let listing = list_local_directory(&root, ".").unwrap();
    assert!(!listing.truncated);
    assert!(listing.entries.iter().any(|e| e.name == "README.md" && e.entry_type == "file"));
    assert!(listing.entries.iter().any(|e| e.name == "sub" && e.entry_type == "directory"));

    let hits = search_local_files(&root, "notes", 20).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].path, "sub/notes.txt");

    let page = read_local_file_text(&root, "README.md", Some(1), Some(2)).unwrap();
    assert_eq!(page.lines, 2);
    assert!(!page.eof);
    assert_eq!(page.text, "# Hello\nline 2");

    let tail = read_local_file_text(&root, "README.md", Some(3), Some(10)).unwrap();
    assert_eq!(tail.lines, 1);
    assert!(tail.eof);
    assert_eq!(tail.text, "line 3");

    let _ = std::fs::remove_dir_all(&tmp);
  }

  #[cfg(all(
    feature = "desktop",
    unix,
    not(target_os = "ios"),
    not(target_os = "android")
  ))]
  #[test]
  fn local_git_inspects_real_ephemeral_repository() {
    use dsh_client_rs::GitDiffScope;
    use std::process::Command;

    let tmp = std::env::temp_dir().join(format!("dsh-local-git-test-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&tmp).unwrap();
    let root = tmp.to_string_lossy().to_string();

    let init = Command::new("git").args(["init", "-q", &root]).status();
    if !init.is_ok_and(|s| s.success()) {
      let _ = std::fs::remove_dir_all(&tmp);
      return;
    }
    let _ = Command::new("git")
      .args(["-C", &root, "config", "user.name", "Test User"])
      .status();
    let _ = Command::new("git")
      .args(["-C", &root, "config", "user.email", "test@example.com"])
      .status();
    std::fs::write(tmp.join("hello.txt"), "v1\n").unwrap();
    let _ = Command::new("git").args(["-C", &root, "add", "hello.txt"]).status();
    let _ = Command::new("git")
      .args(["-C", &root, "commit", "-q", "-m", "Initial commit"])
      .status();
    std::fs::write(tmp.join("hello.txt"), "v1\nv2\n").unwrap();

    let st = local_git_status(&root).unwrap();
    assert!(st.is_git_repo);
    assert!(!st.clean);
    assert_eq!(st.unstaged.len(), 1);
    assert_eq!(st.unstaged[0].path, "hello.txt");

    let br = local_git_branches(&root).unwrap();
    assert!(br.is_git_repo);
    assert!(!br.locals.is_empty());

    let gr = local_git_graph(&GitGraphQuery {
      path: root.clone(),
      branch: None,
      limit: Some(10),
      skip: Some(0),
      search: None,
    })
    .unwrap();
    assert!(gr.is_git_repo);
    assert_eq!(gr.commits.len(), 1);
    assert_eq!(gr.commits[0].subject, "Initial commit");

    let detail = local_git_commit(&root, &gr.commits[0].oid).unwrap();
    assert_eq!(detail.files.len(), 1);
    assert_eq!(detail.files[0].path, "hello.txt");

    let diff = local_git_diff(&GitDiffQuery {
      path: root.clone(),
      scope: GitDiffScope::Unstaged,
      sha: None,
      file: None,
      context: Some(3),
    })
    .unwrap();
    assert_eq!(diff.files.len(), 1);
    assert_eq!(diff.files[0].additions, 1);

    // Stage and unstage individual files + all files + local branch checkout
    assert!(validate_git_rel_path("-evil").is_err());
    assert!(validate_git_rel_path("../escape").is_err());
    assert!(validate_git_rel_path("hello.txt").is_ok());

    local_git_stage_paths(&root, &["hello.txt".to_string()]).unwrap();
    let st_staged = local_git_status(&root).unwrap();
    assert_eq!(st_staged.staged.len(), 1);
    assert!(st_staged.unstaged.is_empty());

    local_git_unstage_paths(&root, &["hello.txt".to_string()]).unwrap();
    let st_unstaged = local_git_status(&root).unwrap();
    assert!(st_unstaged.staged.is_empty());
    assert_eq!(st_unstaged.unstaged.len(), 1);

    local_git_stage_all(&root).unwrap();
    assert_eq!(local_git_status(&root).unwrap().staged.len(), 1);
    local_git_unstage_all(&root).unwrap();
    assert!(local_git_status(&root).unwrap().staged.is_empty());

    // Create a second branch and switch cleanly using local_git_checkout_branch
    let _ = std::process::Command::new("git")
      .args(["-C", &root, "branch", "feat/switch-test"])
      .status();
    local_git_checkout_branch(&root, "feat/switch-test").unwrap();
    assert_eq!(
      local_git_status(&root).unwrap().branch.as_deref(),
      Some("feat/switch-test")
    );
    assert!(local_git_checkout_branch(&root, "-bad").is_err());

    let _ = std::fs::remove_dir_all(&tmp);
  }

  #[test]
  fn local_fs_writes_atomically_enforces_version_lock_and_stats_changes() {
    let tmp = std::env::temp_dir().join(format!(
      "dsh-local-edit-test-{}",
      std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    std::fs::write(tmp.join("notes.md"), "hello v1\n").unwrap();
    let root = tmp.to_string_lossy().to_string();

    let (orig, ver1) = read_local_file_full_text(&root, "notes.md").unwrap();
    assert_eq!(orig, "hello v1\n");
    assert_eq!(
      stat_local_file_version(&root, "notes.md").unwrap().as_deref(),
      Some(ver1.as_str())
    );

    // Matching optimistic version saves cleanly and returns a new version token.
    let ver2 =
      write_local_file_text(&root, "notes.md", "hello v2 updated\n", Some(&ver1)).unwrap();
    assert_ne!(ver1, ver2);
    let (reloaded, _) = read_local_file_full_text(&root, "notes.md").unwrap();
    assert_eq!(reloaded, "hello v2 updated\n");

    // Stale expected version is rejected cleanly.
    let conflict = write_local_file_text(&root, "notes.md", "overwrite", Some(&ver1));
    assert!(conflict.is_err());
    assert!(conflict.unwrap_err().contains("VERSION_CONFLICT"));

    // Deleted file returns Ok(None) from stat_local_file_version.
    std::fs::remove_file(tmp.join("notes.md")).unwrap();
    assert_eq!(stat_local_file_version(&root, "notes.md").unwrap(), None);

    let _ = std::fs::remove_dir_all(&tmp);
  }
}
