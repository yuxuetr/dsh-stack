//! Pure-Rust Git DAG topological lane-layout engine, native Dioxus inline `<svg>`
//! branch graph cell renderer, and reusable Unified / Split Diff viewer.
//!
//! Zero JS dependencies, zero `innerHTML`/`eval`, pixel-consistent across Desktop,
//! Web (WASM), iOS, and Android in both light and dark themes.

use dioxus::prelude::*;
use dioxus_shadcn::{
  Badge, BadgeSize, BadgeStyle, BadgeVariant, Button, ButtonSize, ButtonVariant,
};
use dsh_client_rs::{GitDiffFile, GitDiffHunk, GitGraphCommit};

use crate::i18n::Locale;
use crate::state::AppState;

/// Accessible 8-color swimlane palette with crisp contrast on both light and dark surfaces.
pub const LANE_PALETTE: &[&str] = &[
  "#3b82f6", // blue
  "#10b981", // emerald
  "#a855f7", // purple
  "#f59e0b", // amber
  "#ec4899", // pink
  "#06b6d4", // cyan
  "#ef4444", // red
  "#84cc16", // lime
];

pub const LANE_WIDTH: f32 = 16.0;
pub const ROW_HEIGHT: f32 = 36.0;

#[inline]
fn lane_color(color_idx: usize) -> &'static str {
  LANE_PALETTE[color_idx % LANE_PALETTE.len()]
}

#[inline]
fn lane_x(col: usize) -> f32 {
  (col as f32) * LANE_WIDTH + (LANE_WIDTH * 0.5)
}

/// One SVG line or cubic Bézier segment drawn inside a single commit row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GraphSegment {
  /// Vertical rail from top (`y=0`) to bottom (`y=ROW_HEIGHT`) on column `col`.
  FullPass { col: usize, color_idx: usize },
  /// Vertical rail entering the commit node from above (`y=0 -> mid`).
  TopHalf { col: usize, color_idx: usize },
  /// Vertical rail leaving the commit node downward (`mid -> y=ROW_HEIGHT`).
  BottomHalf { col: usize, color_idx: usize },
  /// Smooth curve from another active lane at top (`from_col, 0`) into the commit node (`to_col, mid`).
  MergeIn {
    from_col: usize,
    to_col: usize,
    color_idx: usize,
  },
  /// Smooth curve leaving the commit node (`from_col, mid`) into a parent lane at bottom (`to_col, ROW_HEIGHT`).
  BranchOut {
    from_col: usize,
    to_col: usize,
    color_idx: usize,
  },
}

/// Precomputed SVG drawing specification for one row in the commit graph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphRowLayout {
  pub col: usize,
  pub color_idx: usize,
  pub max_cols: usize,
  pub is_merge: bool,
  pub is_head: bool,
  pub segments: Vec<GraphSegment>,
}

#[derive(Debug, Clone)]
struct ActiveLane {
  expected_oid: String,
  color_idx: usize,
}

/// Compute deterministic swimlane columns and SVG path segments for a topological commit list.
pub fn compute_graph_layout(
  commits: &[GitGraphCommit],
  head_oid: Option<&str>,
) -> Vec<GraphRowLayout> {
  let mut lanes: Vec<Option<ActiveLane>> = Vec::new();
  let mut next_color: usize = 0;
  let mut rows: Vec<GraphRowLayout> = Vec::with_capacity(commits.len());

  for commit in commits {
    let matching_cols: Vec<usize> = lanes
      .iter()
      .enumerate()
      .filter_map(|(idx, slot)| {
        slot
          .as_ref()
          .filter(|l| l.expected_oid == commit.oid)
          .map(|_| idx)
      })
      .collect();

    let (node_col, node_color, had_incoming_top) = if let Some(&first_col) = matching_cols.first() {
      let color = lanes[first_col]
        .as_ref()
        .map(|l| l.color_idx)
        .unwrap_or(first_col);
      (first_col, color, true)
    } else {
      let col = match lanes.iter().position(Option::is_none) {
        Some(empty_idx) => empty_idx,
        None => {
          lanes.push(None);
          lanes.len().saturating_sub(1)
        }
      };
      let color = next_color;
      next_color = next_color.wrapping_add(1);
      (col, color, false)
    };

    let mut segments: Vec<GraphSegment> = Vec::new();

    // 1. Incoming vertical rail on the node's own column.
    if had_incoming_top {
      segments.push(GraphSegment::TopHalf {
        col: node_col,
        color_idx: node_color,
      });
    }

    // 2. Converging lanes also expecting this commit curve into `node_col` and release their slots.
    for &extra_col in matching_cols.iter().skip(1) {
      let color = lanes
        .get(extra_col)
        .and_then(|s| s.as_ref())
        .map(|l| l.color_idx)
        .unwrap_or(extra_col);
      segments.push(GraphSegment::MergeIn {
        from_col: extra_col,
        to_col: node_col,
        color_idx: color,
      });
      if let Some(slot) = lanes.get_mut(extra_col) {
        *slot = None;
      }
    }

    // 3. Pass-through rails for unrelated active lanes.
    for (col_idx, slot) in lanes.iter().enumerate() {
      if col_idx == node_col {
        continue;
      }
      if let Some(active) = slot {
        segments.push(GraphSegment::FullPass {
          col: col_idx,
          color_idx: active.color_idx,
        });
      }
    }

    // 4. Advance lanes along this commit's parent edges.
    if let Some(first_parent) = commit.parents.first() {
      // Check whether another lane is already waiting for `first_parent`.
      let existing_parent_col = lanes.iter().enumerate().find_map(|(idx, slot)| {
        if idx != node_col
          && slot
            .as_ref()
            .is_some_and(|l| l.expected_oid == *first_parent)
        {
          Some(idx)
        } else {
          None
        }
      });

      if let Some(target_col) = existing_parent_col {
        segments.push(GraphSegment::BranchOut {
          from_col: node_col,
          to_col: target_col,
          color_idx: node_color,
        });
        if let Some(slot) = lanes.get_mut(node_col) {
          *slot = None;
        }
      } else {
        segments.push(GraphSegment::BottomHalf {
          col: node_col,
          color_idx: node_color,
        });
        if let Some(slot) = lanes.get_mut(node_col) {
          *slot = Some(ActiveLane {
            expected_oid: first_parent.clone(),
            color_idx: node_color,
          });
        }
      }

      // Secondary parents (merge commits) branch out to an existing or newly allocated lane.
      for parent_oid in commit.parents.iter().skip(1) {
        let existing_col = lanes.iter().enumerate().find_map(|(idx, slot)| {
          slot
            .as_ref()
            .filter(|l| l.expected_oid == *parent_oid)
            .map(|l| (idx, l.color_idx))
        });

        if let Some((target_col, target_color)) = existing_col {
          segments.push(GraphSegment::BranchOut {
            from_col: node_col,
            to_col: target_col,
            color_idx: target_color,
          });
        } else {
          let new_color = next_color;
          next_color = next_color.wrapping_add(1);
          let new_col = match lanes.iter().position(Option::is_none) {
            Some(free_idx) => {
              lanes[free_idx] = Some(ActiveLane {
                expected_oid: parent_oid.clone(),
                color_idx: new_color,
              });
              free_idx
            }
            None => {
              lanes.push(Some(ActiveLane {
                expected_oid: parent_oid.clone(),
                color_idx: new_color,
              }));
              lanes.len().saturating_sub(1)
            }
          };
          segments.push(GraphSegment::BranchOut {
            from_col: node_col,
            to_col: new_col,
            color_idx: new_color,
          });
        }
      }
    } else if let Some(slot) = lanes.get_mut(node_col) {
      // Root commit terminates this swimlane.
      *slot = None;
    }

    let row_max_col = segments
      .iter()
      .fold(node_col, |acc, seg| match seg {
        GraphSegment::FullPass { col, .. }
        | GraphSegment::TopHalf { col, .. }
        | GraphSegment::BottomHalf { col, .. } => acc.max(*col),
        GraphSegment::MergeIn {
          from_col, to_col, ..
        }
        | GraphSegment::BranchOut {
          from_col, to_col, ..
        } => acc.max(*from_col).max(*to_col),
      })
      .max(lanes.len().saturating_sub(1));

    // Collapse trailing empty slots after recording this row's width.
    while matches!(lanes.last(), Some(None)) {
      let _ = lanes.pop();
    }

    let is_head = head_oid.is_some_and(|h| h == commit.oid)
      || commit.refs.iter().any(|r| r.is_head);

    rows.push(GraphRowLayout {
      col: node_col,
      color_idx: node_color,
      max_cols: row_max_col + 1,
      is_merge: commit.parents.len() > 1,
      is_head,
      segments,
    });
  }

  let global_cols = rows
    .iter()
    .map(|r| r.max_cols)
    .max()
    .unwrap_or(1)
    .clamp(1, 10);
  for row in &mut rows {
    row.max_cols = row.max_cols.max(global_cols);
  }
  rows
}

/// Render one inline `<svg>` cell for a single commit row in the branch graph.
#[component]
pub fn CommitGraphCell(layout: GraphRowLayout) -> Element {
  let width = (layout.max_cols as f32 * LANE_WIDTH).max(LANE_WIDTH * 1.5);
  let mid_y = ROW_HEIGHT * 0.5;
  let cx = lane_x(layout.col);
  let node_fill = lane_color(layout.color_idx);

  rsx! {
    svg {
      xmlns: "http://www.w3.org/2000/svg",
      width: "{width}",
      height: "{ROW_HEIGHT}",
      view_box: "0 0 {width} {ROW_HEIGHT}",
      class: "shrink-0 select-none overflow-visible",
      "aria-hidden": "true",
      for (i, seg) in layout.segments.iter().enumerate() {
        match seg {
          GraphSegment::FullPass { col, color_idx } => {
            let x = lane_x(*col);
            let stroke = lane_color(*color_idx);
            rsx! {
              line {
                key: "p-{i}",
                x1: "{x}",
                y1: "0",
                x2: "{x}",
                y2: "{ROW_HEIGHT}",
                stroke: "{stroke}",
                stroke_width: "2",
                stroke_linecap: "round",
              }
            }
          }
          GraphSegment::TopHalf { col, color_idx } => {
            let x = lane_x(*col);
            let stroke = lane_color(*color_idx);
            rsx! {
              line {
                key: "t-{i}",
                x1: "{x}",
                y1: "0",
                x2: "{x}",
                y2: "{mid_y}",
                stroke: "{stroke}",
                stroke_width: "2",
                stroke_linecap: "round",
              }
            }
          }
          GraphSegment::BottomHalf { col, color_idx } => {
            let x = lane_x(*col);
            let stroke = lane_color(*color_idx);
            rsx! {
              line {
                key: "b-{i}",
                x1: "{x}",
                y1: "{mid_y}",
                x2: "{x}",
                y2: "{ROW_HEIGHT}",
                stroke: "{stroke}",
                stroke_width: "2",
                stroke_linecap: "round",
              }
            }
          }
          GraphSegment::MergeIn {
            from_col,
            to_col,
            color_idx,
          } => {
            let x1 = lane_x(*from_col);
            let x2 = lane_x(*to_col);
            let stroke = lane_color(*color_idx);
            let c1y = mid_y * 0.55;
            let d = format!("M {x1} 0 C {x1} {c1y}, {x2} {c1y}, {x2} {mid_y}");
            rsx! {
              path {
                key: "mi-{i}",
                d: "{d}",
                fill: "none",
                stroke: "{stroke}",
                stroke_width: "2",
                stroke_linecap: "round",
              }
            }
          }
          GraphSegment::BranchOut {
            from_col,
            to_col,
            color_idx,
          } => {
            let x1 = lane_x(*from_col);
            let x2 = lane_x(*to_col);
            let stroke = lane_color(*color_idx);
            let c1y = mid_y + (ROW_HEIGHT - mid_y) * 0.55;
            let d = format!("M {x1} {mid_y} C {x1} {c1y}, {x2} {c1y}, {x2} {ROW_HEIGHT}");
            rsx! {
              path {
                key: "bo-{i}",
                d: "{d}",
                fill: "none",
                stroke: "{stroke}",
                stroke_width: "2",
                stroke_linecap: "round",
              }
            }
          }
        }
      }
      // Commit dot (HEAD uses ringed halo, merge commits use hollow core)
      if layout.is_head {
        circle {
          cx: "{cx}",
          cy: "{mid_y}",
          r: "6.5",
          fill: "none",
          stroke: "{node_fill}",
          stroke_width: "1.5",
          opacity: "0.45",
        }
      }
      if layout.is_merge {
        circle {
          cx: "{cx}",
          cy: "{mid_y}",
          r: "4.5",
          fill: "var(--color-background, #ffffff)",
          stroke: "{node_fill}",
          stroke_width: "2.2",
        }
      } else {
        circle {
          cx: "{cx}",
          cy: "{mid_y}",
          r: "4",
          fill: "{node_fill}",
          stroke: "var(--color-background, #ffffff)",
          stroke_width: "1.4",
        }
      }
    }
  }
}

/// Active rendering layout for [`UnifiedSplitDiffView`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffViewMode {
  Unified,
  Split,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffSideKind {
  Context,
  Added,
  Deleted,
  Empty,
  Note,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplitDiffRow {
  pub old_line: Option<u32>,
  pub old_text: String,
  pub old_kind: DiffSideKind,
  pub new_line: Option<u32>,
  pub new_text: String,
  pub new_kind: DiffSideKind,
}

/// Pair hunk lines into aligned left/right rows for side-by-side Split Diff display.
pub fn pair_hunk_for_split(hunk: &GitDiffHunk) -> Vec<SplitDiffRow> {
  let mut rows = Vec::with_capacity(hunk.lines.len());
  let mut old_no = hunk.old_start;
  let mut new_no = hunk.new_start;
  let mut idx = 0usize;
  let lines = &hunk.lines;

  while idx < lines.len() {
    let line = &lines[idx];
    if line.starts_with('-') || line.starts_with('+') {
      let mut dels: Vec<(u32, String)> = Vec::new();
      let mut adds: Vec<(u32, String)> = Vec::new();
      while idx < lines.len() && lines[idx].starts_with('-') {
        let content = lines[idx].strip_prefix('-').unwrap_or(&lines[idx]).to_string();
        dels.push((old_no, content));
        old_no = old_no.saturating_add(1);
        idx += 1;
      }
      while idx < lines.len() && lines[idx].starts_with('+') {
        let content = lines[idx].strip_prefix('+').unwrap_or(&lines[idx]).to_string();
        adds.push((new_no, content));
        new_no = new_no.saturating_add(1);
        idx += 1;
      }
      let pair_len = dels.len().max(adds.len());
      for i in 0..pair_len {
        let (o_no, o_txt, o_kind) = match dels.get(i) {
          Some((n, t)) => (Some(*n), t.clone(), DiffSideKind::Deleted),
          None => (None, String::new(), DiffSideKind::Empty),
        };
        let (n_no, n_txt, n_kind) = match adds.get(i) {
          Some((n, t)) => (Some(*n), t.clone(), DiffSideKind::Added),
          None => (None, String::new(), DiffSideKind::Empty),
        };
        rows.push(SplitDiffRow {
          old_line: o_no,
          old_text: o_txt,
          old_kind: o_kind,
          new_line: n_no,
          new_text: n_txt,
          new_kind: n_kind,
        });
      }
    } else if line.starts_with('\\') {
      rows.push(SplitDiffRow {
        old_line: None,
        old_text: line.clone(),
        old_kind: DiffSideKind::Note,
        new_line: None,
        new_text: line.clone(),
        new_kind: DiffSideKind::Note,
      });
      idx += 1;
    } else {
      let content = line.strip_prefix(' ').unwrap_or(line).to_string();
      rows.push(SplitDiffRow {
        old_line: Some(old_no),
        old_text: content.clone(),
        old_kind: DiffSideKind::Context,
        new_line: Some(new_no),
        new_text: content,
        new_kind: DiffSideKind::Context,
      });
      old_no = old_no.saturating_add(1);
      new_no = new_no.saturating_add(1);
      idx += 1;
    }
  }

  rows
}

/// Parse a raw unified git patch string into structured [`GitDiffFile`] records (shared by Git & PR diff views).
pub fn parse_raw_unified_patch(patch: &str) -> Vec<GitDiffFile> {
  let mut files: Vec<GitDiffFile> = Vec::new();
  let mut current: Option<GitDiffFile> = None;
  let mut current_hunk: Option<GitDiffHunk> = None;

  let flush_hunk = |cur: &mut Option<GitDiffFile>, hunk: &mut Option<GitDiffHunk>| {
    if let (Some(f), Some(h)) = (cur.as_mut(), hunk.take()) {
      f.hunks.push(h);
    }
  };

  for line in patch.lines() {
    if let Some(rest) = line.strip_prefix("diff --git ") {
      flush_hunk(&mut current, &mut current_hunk);
      if let Some(f) = current.take() {
        files.push(f);
      }
      let (old_p, new_p) = parse_diff_git_header(rest);
      let old_path = if old_p != new_p && !old_p.is_empty() {
        Some(old_p.clone())
      } else {
        None
      };
      current = Some(GitDiffFile {
        path: if new_p.is_empty() { old_p } else { new_p },
        old_path,
        status: "M".to_string(),
        binary: false,
        additions: 0,
        deletions: 0,
        hunks: Vec::new(),
      });
      continue;
    }

    let Some(f) = current.as_mut() else {
      continue;
    };

    if line.starts_with("new file mode ") {
      f.status = "A".to_string();
    } else if line.starts_with("deleted file mode ") {
      f.status = "D".to_string();
    } else if let Some(from) = line.strip_prefix("rename from ") {
      f.status = "R".to_string();
      f.old_path = Some(from.to_string());
    } else if let Some(to) = line.strip_prefix("rename to ") {
      f.status = "R".to_string();
      f.path = to.to_string();
    } else if line.starts_with("Binary files ") || line == "GIT binary patch" {
      f.binary = true;
    } else if line.starts_with("@@ ") {
      flush_hunk(&mut current, &mut current_hunk);
      let (old_start, old_lines, new_start, new_lines) = parse_hunk_coords(line);
      current_hunk = Some(GitDiffHunk {
        header: line.to_string(),
        old_start,
        old_lines,
        new_start,
        new_lines,
        lines: Vec::new(),
      });
    } else if let Some(h) = current_hunk.as_mut() {
      if line.starts_with('+') && !line.starts_with("+++") {
        f.additions = f.additions.saturating_add(1);
        h.lines.push(line.to_string());
      } else if line.starts_with('-') && !line.starts_with("---") {
        f.deletions = f.deletions.saturating_add(1);
        h.lines.push(line.to_string());
      } else if line.starts_with(' ') || line.starts_with('\\') {
        h.lines.push(line.to_string());
      }
    }
  }

  flush_hunk(&mut current, &mut current_hunk);
  if let Some(f) = current.take() {
    files.push(f);
  }
  files
}

fn parse_diff_git_header(rest: &str) -> (String, String) {
  if let Some((a_part, b_part)) = rest.split_once(" b/") {
    let old_p = a_part.strip_prefix("a/").unwrap_or(a_part).to_string();
    (old_p, b_part.to_string())
  } else {
    (String::new(), rest.to_string())
  }
}

fn parse_hunk_coords(header: &str) -> (u32, u32, u32, u32) {
  // Format: `@@ -<old_start>[,<old_lines>] +<new_start>[,<new_lines>] @@`
  let Some(inner) = header.strip_prefix("@@ ") else {
    return (1, 0, 1, 0);
  };
  let mut parts = inner.split_whitespace();
  let old_tok = parts.next().unwrap_or("-1,0").trim_start_matches('-');
  let new_tok = parts.next().unwrap_or("+1,0").trim_start_matches('+');
  let parse_pair = |tok: &str| -> (u32, u32) {
    match tok.split_once(',') {
      Some((s, c)) => (s.parse().unwrap_or(1), c.parse().unwrap_or(0)),
      None => (tok.parse().unwrap_or(1), 1),
    }
  };
  let (os, ol) = parse_pair(old_tok);
  let (ns, nl) = parse_pair(new_tok);
  (os, ol, ns, nl)
}

fn status_badge_meta(status: &str) -> (BadgeVariant, &'static str) {
  match status {
    "A" => (BadgeVariant::Success, "A"),
    "D" => (BadgeVariant::Destructive, "D"),
    "R" => (BadgeVariant::Info, "R"),
    "C" => (BadgeVariant::Info, "C"),
    "U" => (BadgeVariant::Warning, "U"),
    _ => (BadgeVariant::Secondary, "M"),
  }
}

/// Reusable multi-file Unified & Split Diff renderer shared across Git commits, working tree, and PRs.
#[component]
pub fn UnifiedSplitDiffView(
  files: Vec<GitDiffFile>,
  #[props(default = false)] truncated: bool,
  #[props(default)] on_insert_file_diff: Option<EventHandler<GitDiffFile>>,
) -> Element {
  let state = try_use_context::<AppState>();
  let locale = state.map(|s| (s.locale)()).unwrap_or(Locale::ZhCn);
  let allow_split_diff = state.map(|s| s.capabilities().split_diff_view).unwrap_or(true);
  let is_en = locale == Locale::EnUs;
  let mut mode = use_signal(|| DiffViewMode::Unified);
  let effective_mode = if allow_split_diff {
    mode()
  } else {
    DiffViewMode::Unified
  };

  if files.is_empty() {
    return rsx! {
      div { class: "rounded-md border border-dashed border-border p-6 text-center text-xs text-muted-foreground",
        {locale.pick("当前选择范围无文本差异。", "No text diff available for this selection.")}
      }
    };
  }

  let total_add: u32 = files.iter().map(|f| f.additions).sum();
  let total_del: u32 = files.iter().map(|f| f.deletions).sum();

  rsx! {
    div { class: "space-y-3",
      div { class: "flex flex-wrap items-center justify-between gap-2 text-xs",
        div { class: "flex flex-wrap items-center gap-2 text-[11px] text-muted-foreground",
          span {
            if is_en {
              "{files.len()} file(s)"
            } else {
              "共 {files.len()} 个文件"
            }
          }
          span { class: "dsh-mono font-medium text-emerald-600 dark:text-emerald-400", "+{total_add}" }
          span { class: "dsh-mono font-medium text-destructive", "-{total_del}" }
          if truncated {
            Badge { variant: BadgeVariant::Warning, style: BadgeStyle::Soft, size: BadgeSize::Xs,
              {locale.pick("已截断大补丁", "Truncated large diff")}
            }
          }
        }
        if allow_split_diff {
          div { class: "flex items-center gap-1",
            Button {
              variant: if effective_mode == DiffViewMode::Unified { ButtonVariant::Soft } else { ButtonVariant::Ghost },
              size: ButtonSize::Xs,
              class: "whitespace-nowrap shrink-0",
              onclick: move |_| mode.set(DiffViewMode::Unified),
              {locale.pick("统一视图", "Unified")}
            }
            Button {
              variant: if effective_mode == DiffViewMode::Split { ButtonVariant::Soft } else { ButtonVariant::Ghost },
              size: ButtonSize::Xs,
              class: "whitespace-nowrap shrink-0",
              onclick: move |_| mode.set(DiffViewMode::Split),
              {locale.pick("双栏对比", "Split")}
            }
          }
        }
      }

      for (f_idx, file) in files.iter().enumerate() {
        {
          let (badge_var, badge_txt) = status_badge_meta(&file.status);
          let file_for_insert = file.clone();
          rsx! {
            div { key: "df-{f_idx}-{file.path}", class: "overflow-hidden rounded-md border border-border bg-card",
              div { class: "flex flex-wrap items-center justify-between gap-2 border-b border-border bg-muted/40 px-3 py-1.5 text-xs",
                div { class: "flex min-w-0 items-center gap-1.5",
                  Badge { variant: badge_var, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                    "{badge_txt}"
                  }
                  span { class: "truncate dsh-mono font-medium text-foreground",
                    if let Some(old) = &file.old_path {
                      "{old} → {file.path}"
                    } else {
                      "{file.path}"
                    }
                  }
                }
                div { class: "flex shrink-0 items-center gap-2 text-[11px]",
                  if file.binary {
                    Badge { variant: BadgeVariant::Secondary, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                      {locale.pick("二进制", "Binary")}
                    }
                  } else {
                    span { class: "dsh-mono text-emerald-600 dark:text-emerald-400", "+{file.additions}" }
                    span { class: "dsh-mono text-destructive", "-{file.deletions}" }
                  }
                  if let Some(handler) = on_insert_file_diff {
                    Button {
                      variant: ButtonVariant::Ghost,
                      size: ButtonSize::Xs,
                      class: "whitespace-nowrap shrink-0",
                      onclick: move |_| handler.call(file_for_insert.clone()),
                      {locale.pick("引用 Diff", "Cite Diff")}
                    }
                  }
                }
              }

              if file.binary {
                div { class: "p-4 text-xs text-muted-foreground",
                  {locale.pick("二进制文件变更，无行级文本补丁。", "Binary file changed; no line-level patch.")}
                }
              } else if file.hunks.is_empty() {
                div { class: "p-3 text-xs text-muted-foreground",
                  {locale.pick("文件模式或重命名变更，无行内容差异。", "File mode or rename change with no line diff.")}
                }
              } else if effective_mode == DiffViewMode::Unified {
                div { class: "overflow-x-auto dsh-mono text-xs leading-relaxed",
                  for (h_idx, hunk) in file.hunks.iter().enumerate() {
                    {
                      let mut old_no = hunk.old_start;
                      let mut new_no = hunk.new_start;
                      let numbered: Vec<(Option<u32>, Option<u32>, &str)> = hunk
                        .lines
                        .iter()
                        .map(|line| {
                          if line.starts_with('+') {
                            let cur = new_no;
                            new_no = new_no.saturating_add(1);
                            (None, Some(cur), line.as_str())
                          } else if line.starts_with('-') {
                            let cur = old_no;
                            old_no = old_no.saturating_add(1);
                            (Some(cur), None, line.as_str())
                          } else if line.starts_with('\\') {
                            (None, None, line.as_str())
                          } else {
                            let o = old_no;
                            let n = new_no;
                            old_no = old_no.saturating_add(1);
                            new_no = new_no.saturating_add(1);
                            (Some(o), Some(n), line.as_str())
                          }
                        })
                        .collect();
                      rsx! {
                        div { key: "uh-{h_idx}", class: "border-b border-border/50 last:border-b-0",
                          div { class: "bg-muted/50 px-3 py-1 text-[11px] text-sky-600 dark:text-sky-400",
                            "{hunk.header}"
                          }
                          for (l_idx, (o_no, n_no, line)) in numbered.into_iter().enumerate() {
                            {
                              let row_cls = if line.starts_with('+') {
                                "flex min-w-max bg-emerald-500/12 text-emerald-700 dark:text-emerald-300"
                              } else if line.starts_with('-') {
                                "flex min-w-max bg-destructive/12 text-destructive"
                              } else {
                                "flex min-w-max text-foreground/85"
                              };
                              rsx! {
                                div { key: "ul-{h_idx}-{l_idx}", class: "{row_cls}",
                                  span { class: "w-10 shrink-0 select-none border-r border-border/40 px-1.5 text-right text-[10px] text-muted-foreground/70",
                                    if let Some(n) = o_no { "{n}" } else { "" }
                                  }
                                  span { class: "w-10 shrink-0 select-none border-r border-border/40 px-1.5 text-right text-[10px] text-muted-foreground/70",
                                    if let Some(n) = n_no { "{n}" } else { "" }
                                  }
                                  span { class: "px-2.5 whitespace-pre", "{line}" }
                                }
                              }
                            }
                          }
                        }
                      }
                    }
                  }
                }
              } else {
                // Side-by-side Split Diff
                div { class: "overflow-x-auto dsh-mono text-xs leading-relaxed",
                  for (h_idx, hunk) in file.hunks.iter().enumerate() {
                    {
                      let split_rows = pair_hunk_for_split(hunk);
                      rsx! {
                        div { key: "sh-{h_idx}", class: "border-b border-border/50 last:border-b-0",
                          div { class: "bg-muted/50 px-3 py-1 text-[11px] text-sky-600 dark:text-sky-400",
                            "{hunk.header}"
                          }
                          div { class: "min-w-[640px]",
                            for (r_idx, row) in split_rows.into_iter().enumerate() {
                              {
                                let left_cls = match row.old_kind {
                                  DiffSideKind::Deleted => "bg-destructive/12 text-destructive",
                                  DiffSideKind::Empty => "bg-muted/25 text-muted-foreground/40",
                                  DiffSideKind::Note => "bg-muted/30 text-muted-foreground italic",
                                  _ => "text-foreground/85",
                                };
                                let right_cls = match row.new_kind {
                                  DiffSideKind::Added => "bg-emerald-500/12 text-emerald-700 dark:text-emerald-300",
                                  DiffSideKind::Empty => "bg-muted/25 text-muted-foreground/40",
                                  DiffSideKind::Note => "bg-muted/30 text-muted-foreground italic",
                                  _ => "text-foreground/85",
                                };
                                rsx! {
                                  div { key: "sr-{h_idx}-{r_idx}", class: "grid grid-cols-2 border-t border-border/25 first:border-t-0",
                                    div { class: "flex min-w-0 border-r border-border/50 {left_cls}",
                                      span { class: "w-10 shrink-0 select-none border-r border-border/40 px-1.5 text-right text-[10px] text-muted-foreground/70",
                                        if let Some(n) = row.old_line { "{n}" } else { "" }
                                      }
                                      span { class: "min-w-0 flex-1 px-2 whitespace-pre-wrap break-all",
                                        "{row.old_text}"
                                      }
                                    }
                                    div { class: "flex min-w-0 {right_cls}",
                                      span { class: "w-10 shrink-0 select-none border-r border-border/40 px-1.5 text-right text-[10px] text-muted-foreground/70",
                                        if let Some(n) = row.new_line { "{n}" } else { "" }
                                      }
                                      span { class: "min-w-0 flex-1 px-2 whitespace-pre-wrap break-all",
                                        "{row.new_text}"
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
            }
          }
        }
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use dsh_client_rs::GitCommitRefBadge;

  use super::*;

  fn make_commit(oid: &str, parents: &[&str], is_head: bool) -> GitGraphCommit {
    GitGraphCommit {
      oid: oid.to_string(),
      short_oid: oid.chars().take(7).collect(),
      parents: parents.iter().map(|p| (*p).to_string()).collect(),
      author_name: "Alice".to_string(),
      author_email: "alice@example.com".to_string(),
      timestamp: 1734500000,
      subject: format!("commit {oid}"),
      refs: if is_head {
        vec![GitCommitRefBadge {
          kind: "local".to_string(),
          name: "main".to_string(),
          is_head: true,
        }]
      } else {
        vec![]
      },
    }
  }

  #[test]
  fn computes_multi_branch_merge_dag_lanes_and_collapses_width() {
    // Topological order: merge -> main_p -> feat_p -> root
    let commits = vec![
      make_commit("merge00", &["main001", "feat001"], true),
      make_commit("main001", &["root000"], false),
      make_commit("feat001", &["root000"], false),
      make_commit("root000", &[], false),
    ];

    let rows = compute_graph_layout(&commits, Some("merge00"));
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0].col, 0);
    assert!(rows[0].is_merge);
    assert!(rows[0].is_head);
    // Merge commit must emit a BranchOut to column 1 for `feat001`.
    assert!(rows[0].segments.iter().any(|s| matches!(
      s,
      GraphSegment::BranchOut {
        from_col: 0,
        to_col: 1,
        ..
      }
    )));
    // `main001` continues in col 0 while col 1 passes straight through.
    assert_eq!(rows[1].col, 0);
    assert!(rows[1].segments.iter().any(|s| matches!(
      s,
      GraphSegment::FullPass { col: 1, .. }
    )));
    // `feat001` sits in col 1 and curves back to col 0 where `root000` is awaited.
    assert_eq!(rows[2].col, 1);
    assert!(rows[2].segments.iter().any(|s| matches!(
      s,
      GraphSegment::BranchOut {
        from_col: 1,
        to_col: 0,
        ..
      }
    )));
    // `root000` sits at col 0 with no outgoing bottom rail.
    assert_eq!(rows[3].col, 0);
    assert!(!rows[3].segments.iter().any(|s| matches!(s, GraphSegment::BottomHalf { .. })));
  }

  #[test]
  fn pairs_unified_hunks_for_split_view_and_parses_raw_patches() {
    let patch = "\
diff --git a/src/lib.rs b/src/lib.rs
@@ -10,3 +10,4 @@ fn demo()
 let a = 1;
-let b = 2;
+let b = 3;
+let c = 4;
 let d = 5;
";
    let files = parse_raw_unified_patch(patch);
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].path, "src/lib.rs");
    assert_eq!(files[0].additions, 2);
    assert_eq!(files[0].deletions, 1);

    let split = pair_hunk_for_split(&files[0].hunks[0]);
    assert_eq!(split.len(), 4);
    assert_eq!(split[0].old_kind, DiffSideKind::Context);
    assert_eq!(split[0].old_line, Some(10));
    assert_eq!(split[0].new_line, Some(10));
    // Deletion paired alongside first addition, second addition paired with empty left cell.
    assert_eq!(split[1].old_kind, DiffSideKind::Deleted);
    assert_eq!(split[1].new_kind, DiffSideKind::Added);
    assert_eq!(split[2].old_kind, DiffSideKind::Empty);
    assert_eq!(split[2].new_kind, DiffSideKind::Added);
    assert_eq!(split[3].old_kind, DiffSideKind::Context);
  }
}
