//! Pure-Rust VT100/ANSI virtual terminal screen grid with 16/256/24-bit TrueColor,
//! Unicode wide/combining character alignment, DSR/OSC color query replies,
//! cursor positioning, erase/scroll regions, DEC alternate screen buffer, and
//! bounded scrollback — zero JS `eval`, Desktop/Web/Mobile safe.

use std::collections::VecDeque;
use std::sync::Arc;

use dioxus::prelude::{Key, Modifiers};
use unicode_width::UnicodeWidthChar;

use crate::terminal_theme::TerminalPalette;

pub const DEFAULT_TERM_COLS: u16 = 100;
pub const DEFAULT_TERM_ROWS: u16 = 30;
const MIN_COLS: u16 = 20;
const MAX_COLS: u16 = 240;
const MIN_ROWS: u16 = 6;
const MAX_ROWS: u16 = 80;
const MAX_SCROLLBACK_LINES: usize = 600;
const MAX_CSI_PARAMS: usize = 32;
const MAX_OSC_LEN: usize = 512;
const MAX_PENDING_REPLIES: usize = 32;
const MAX_COMBINING_BYTES: usize = 16;

/// Terminal color representation supporting default, 16/256 indexed palette, and 24-bit RGB.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TermColor {
  #[default]
  Default,
  Indexed(u8),
  Rgb(u8, u8, u8),
}

impl TermColor {
  /// Resolve to a CSS hex color string using the default GitHub-Dark palette.
  pub fn to_css_hex(self) -> Option<String> {
    self.to_css_hex_with_palette(&TerminalPalette::github_dark())
  }

  /// Resolve to a CSS hex color string using `palette` for ANSI 0..=15.
  pub fn to_css_hex_with_palette(self, palette: &TerminalPalette) -> Option<String> {
    match self {
      Self::Default => None,
      Self::Indexed(idx) => Some(indexed_color_hex_with_palette(idx, palette)),
      Self::Rgb(r, g, b) => Some(format!("#{r:02x}{g:02x}{b:02x}")),
    }
  }
}

/// Standard GitHub-Dark-inspired 16-color ANSI palette + xterm 256-color cube & grayscale ramp.
pub fn indexed_color_hex(idx: u8) -> String {
  indexed_color_hex_with_palette(idx, &TerminalPalette::github_dark())
}

/// Resolve an xterm 256-color index using `palette` for indices `0..=15`.
pub fn indexed_color_hex_with_palette(idx: u8, palette: &TerminalPalette) -> String {
  if idx < 16 {
    return palette.ansi16(idx).to_string();
  }
  if idx < 232 {
    const LEVELS: [u8; 6] = [0x00, 0x5f, 0x87, 0xaf, 0xd7, 0xff];
    let n = idx - 16;
    let r = LEVELS[(n / 36) as usize];
    let g = LEVELS[((n % 36) / 6) as usize];
    let b = LEVELS[(n % 6) as usize];
    return format!("#{r:02x}{g:02x}{b:02x}");
  }
  let gray = 8u8.saturating_add((idx - 232).saturating_mul(10));
  format!("#{gray:02x}{gray:02x}{gray:02x}")
}

/// Visual SGR attributes attached to a single terminal cell.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CellStyle {
  pub fg: TermColor,
  pub bg: TermColor,
  pub bold: bool,
  pub dim: bool,
  pub italic: bool,
  pub underline: bool,
  pub inverse: bool,
  pub strike: bool,
}

impl CellStyle {
  /// Build a compact inline CSS string using the default GitHub-Dark palette.
  pub fn to_inline_css(self, cursor_cell: bool) -> String {
    self.to_inline_css_with_palette(cursor_cell, &TerminalPalette::github_dark())
  }

  /// Build a complete inline CSS string using `palette` (safe static tokens + hex values only).
  ///
  /// Always emits all 6 managed properties (`color`, `background-color`, `font-weight`,
  /// `opacity`, `font-style`, `text-decoration`) so Dioxus's `style` attribute patching never
  /// retains stale cursor/background/attribute properties when reusing keyed `<span>` nodes.
  pub fn to_inline_css_with_palette(self, cursor_cell: bool, palette: &TerminalPalette) -> String {
    let mut fg = self.fg;
    let bg = self.bg;

    let (fg_css, bg_css) = if cursor_cell && !self.inverse {
      (palette.cursor_text.clone(), palette.cursor.clone())
    } else if self.inverse ^ cursor_cell {
      let fg_hex = bg
        .to_css_hex_with_palette(palette)
        .unwrap_or_else(|| palette.bg.clone());
      let bg_hex = fg
        .to_css_hex_with_palette(palette)
        .unwrap_or_else(|| palette.fg.clone());
      (fg_hex, bg_hex)
    } else {
      if self.bold && let TermColor::Indexed(i) = fg && i < 8 {
        fg = TermColor::Indexed(i + 8);
      }
      let fg_hex = fg
        .to_css_hex_with_palette(palette)
        .unwrap_or_else(|| "inherit".to_string());
      let bg_hex = bg
        .to_css_hex_with_palette(palette)
        .unwrap_or_else(|| "transparent".to_string());
      (fg_hex, bg_hex)
    };

    let weight = if self.bold { "700" } else { "400" };
    let opacity = if self.dim { "0.72" } else { "1" };
    let font_style = if self.italic { "italic" } else { "normal" };
    let decoration = match (self.underline, self.strike) {
      (true, true) => "underline line-through",
      (true, false) => "underline",
      (false, true) => "line-through",
      (false, false) => "none",
    };

    format!(
      "color:{fg_css};background-color:{bg_css};font-weight:{weight};opacity:{opacity};font-style:{font_style};text-decoration:{decoration};"
    )
  }
}

/// One cell in the terminal grid (supports combining marks and 2-column wide continuations).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TermCell {
  pub ch: char,
  pub combining: Option<Box<str>>,
  pub continuation: bool,
  pub style: CellStyle,
}

impl Default for TermCell {
  fn default() -> Self {
    Self {
      ch: ' ',
      combining: None,
      continuation: false,
      style: CellStyle::default(),
    }
  }
}

impl TermCell {
  fn push_rendered(&self, out: &mut String) {
    if self.continuation {
      return;
    }
    out.push(self.ch);
    if let Some(extra) = &self.combining {
      out.push_str(extra);
    }
  }

  fn push_combining(&mut self, ch: char) {
    let mut buf = self
      .combining
      .as_deref()
      .map(str::to_string)
      .unwrap_or_default();
    if buf.len() + ch.len_utf8() <= MAX_COMBINING_BYTES {
      buf.push(ch);
      self.combining = Some(buf.into_boxed_str());
    }
  }
}

/// Coalesced styled text segment inside one rendered terminal line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StyledRun {
  pub text: String,
  pub style: CellStyle,
  pub is_cursor: bool,
}

/// One rendered terminal row (coalesced styled runs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderedLine {
  pub runs: Vec<StyledRun>,
}

/// Cheaply cloneable, pointer-equality short-circuiting handle to a cached [`RenderedLine`].
/// Allows Dioxus row components to skip diffing unchanged scrollback rows in O(1).
#[derive(Debug, Clone)]
pub struct SharedRenderedLine(pub Arc<RenderedLine>);

impl PartialEq for SharedRenderedLine {
  fn eq(&self, other: &Self) -> bool {
    Arc::ptr_eq(&self.0, &other.0) || *self.0 == *other.0
  }
}

impl Eq for SharedRenderedLine {}

/// One rendered terminal row paired with a stable monotonic key (`scrollback` keys stay fixed
/// as new lines arrive; active viewport rows use the high key range `ACTIVE_ROW_KEY_BASE..`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyedRenderedLine {
  pub key: u64,
  pub line: SharedRenderedLine,
}

/// Key namespace offset separating active viewport rows from monotonic scrollback rows.
pub const ACTIVE_ROW_KEY_BASE: u64 = 1u64 << 62;

#[derive(Debug, Clone)]
struct ScrollbackRow {
  seq: u64,
  cells: Vec<TermCell>,
  rendered: SharedRenderedLine,
}

#[derive(Debug, Clone)]
struct SavedMainScreen {
  grid: Vec<Vec<TermCell>>,
  cursor_row: usize,
  cursor_col: usize,
  style: CellStyle,
  scroll_top: usize,
  scroll_bottom: usize,
  wrap_next: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ParseState {
  Normal,
  Esc,
  EscCharset,
  Csi { buf: String },
  Osc { buf: String },
  OscEsc { buf: String },
}

/// Pure-Rust VT100/ANSI screen emulator with scrollback and alternate screen support.
#[derive(Debug, Clone)]
pub struct VtScreen {
  cols: usize,
  rows: usize,
  grid: Vec<Vec<TermCell>>,
  scrollback: VecDeque<ScrollbackRow>,
  next_scrollback_seq: u64,
  cursor_row: usize,
  cursor_col: usize,
  saved_cursor: (usize, usize),
  cursor_visible: bool,
  wrap_next: bool,
  style: CellStyle,
  scroll_top: usize,
  scroll_bottom: usize,
  alt_screen: Option<SavedMainScreen>,
  title: Option<String>,
  cwd: Option<String>,
  bracketed_paste: bool,
  state: ParseState,
  pending_replies: Vec<String>,
}

impl Default for VtScreen {
  fn default() -> Self {
    Self::new(DEFAULT_TERM_COLS, DEFAULT_TERM_ROWS)
  }
}

impl VtScreen {
  /// Create an empty virtual terminal with bounded `cols × rows`.
  pub fn new(cols: u16, rows: u16) -> Self {
    let c = usize::from(cols.clamp(MIN_COLS, MAX_COLS));
    let r = usize::from(rows.clamp(MIN_ROWS, MAX_ROWS));
    Self {
      cols: c,
      rows: r,
      grid: vec![vec![TermCell::default(); c]; r],
      scrollback: VecDeque::new(),
      next_scrollback_seq: 1,
      cursor_row: 0,
      cursor_col: 0,
      saved_cursor: (0, 0),
      cursor_visible: true,
      wrap_next: false,
      style: CellStyle::default(),
      scroll_top: 0,
      scroll_bottom: r.saturating_sub(1),
      alt_screen: None,
      title: None,
      cwd: None,
      bracketed_paste: false,
      state: ParseState::Normal,
      pending_replies: Vec::new(),
    }
  }

  pub fn cols(&self) -> u16 {
    u16::try_from(self.cols).unwrap_or(DEFAULT_TERM_COLS)
  }

  pub fn rows(&self) -> u16 {
    u16::try_from(self.rows).unwrap_or(DEFAULT_TERM_ROWS)
  }

  pub fn cursor(&self) -> (usize, usize) {
    (self.cursor_row, self.cursor_col)
  }

  pub fn cursor_visible(&self) -> bool {
    self.cursor_visible
  }

  pub fn title(&self) -> Option<&str> {
    self.title.as_deref()
  }

  /// Latest working directory reported by the shell via `OSC 7;file://...`.
  pub fn cwd(&self) -> Option<&str> {
    self.cwd.as_deref()
  }

  /// Whether DEC private mode `?2004` (Bracketed Paste Mode) is currently active.
  pub fn bracketed_paste(&self) -> bool {
    self.bracketed_paste
  }

  pub fn in_alt_screen(&self) -> bool {
    self.alt_screen.is_some()
  }

  pub fn scrollback_len(&self) -> usize {
    self.scrollback.len()
  }

  /// Reset grid, scrollback, style, and protocol modes, then feed an initial snapshot string.
  pub fn reset_with(&mut self, raw: &str) {
    self.clear();
    self.title = None;
    self.cwd = None;
    self.bracketed_paste = false;
    self.push_chunk(raw);
  }

  /// Clear screen and scrollback locally while keeping current `cols × rows`.
  pub fn clear(&mut self) {
    self.grid = vec![vec![TermCell::default(); self.cols]; self.rows];
    self.scrollback.clear();
    self.cursor_row = 0;
    self.cursor_col = 0;
    self.saved_cursor = (0, 0);
    self.cursor_visible = true;
    self.wrap_next = false;
    self.style = CellStyle::default();
    self.scroll_top = 0;
    self.scroll_bottom = self.rows.saturating_sub(1);
    self.alt_screen = None;
    self.state = ParseState::Normal;
    self.pending_replies.clear();
  }

  /// Drain any queued VT protocol replies (`CSI 6n` cursor position, `CSI 5n`, `OSC 10/11` colors)
  /// so the caller can write them back to PTY stdin.
  pub fn take_replies(&mut self) -> Vec<String> {
    std::mem::take(&mut self.pending_replies)
  }

  fn queue_reply(&mut self, reply: String) {
    if self.pending_replies.len() < MAX_PENDING_REPLIES {
      self.pending_replies.push(reply);
    }
  }

  /// Resize the active grid cleanly while preserving visible rows and clamping the cursor.
  pub fn resize(&mut self, cols: u16, rows: u16) {
    let new_cols = usize::from(cols.clamp(MIN_COLS, MAX_COLS));
    let new_rows = usize::from(rows.clamp(MIN_ROWS, MAX_ROWS));
    if new_cols == self.cols && new_rows == self.rows {
      return;
    }

    for row in &mut self.grid {
      row.resize(new_cols, TermCell::default());
    }
    if new_rows > self.rows {
      for _ in self.rows..new_rows {
        self.grid.push(vec![TermCell::default(); new_cols]);
      }
    } else if new_rows < self.rows {
      let drop_count = self.rows - new_rows;
      let move_to_scrollback = drop_count.min(self.cursor_row.saturating_sub(new_rows.saturating_sub(1)));
      if move_to_scrollback > 0 && self.alt_screen.is_none() {
        for _ in 0..move_to_scrollback {
          if !self.grid.is_empty() {
            let line = self.grid.remove(0);
            self.push_scrollback(line);
          }
        }
        self.cursor_row = self.cursor_row.saturating_sub(move_to_scrollback);
      }
      self.grid.truncate(new_rows);
    }

    self.cols = new_cols;
    self.rows = new_rows;
    self.cursor_row = self.cursor_row.min(self.rows.saturating_sub(1));
    self.cursor_col = self.cursor_col.min(self.cols.saturating_sub(1));
    self.saved_cursor.0 = self.saved_cursor.0.min(self.rows.saturating_sub(1));
    self.saved_cursor.1 = self.saved_cursor.1.min(self.cols.saturating_sub(1));
    self.scroll_top = 0;
    self.scroll_bottom = self.rows.saturating_sub(1);
    self.wrap_next = false;
  }

  /// Feed incremental PTY UTF-8 output chunks through the VT100/ANSI state machine.
  pub fn push_chunk(&mut self, raw: &str) {
    let default_palette = TerminalPalette::github_dark();
    self.push_chunk_with_palette(raw, &default_palette);
  }

  /// Feed incremental PTY UTF-8 output chunks, resolving `OSC 10/11` color queries against `palette`.
  pub fn push_chunk_with_palette(&mut self, raw: &str, palette: &TerminalPalette) {
    for ch in raw.chars() {
      let current = std::mem::replace(&mut self.state, ParseState::Normal);
      match current {
        ParseState::Normal => self.process_normal(ch),
        ParseState::Esc => self.process_esc(ch),
        ParseState::EscCharset => {
          // Consume the single charset designator byte and return to Normal.
          self.state = ParseState::Normal;
        }
        ParseState::Csi { mut buf } => {
          let code = ch as u32;
          if (0x40..=0x7E).contains(&code) {
            self.dispatch_csi(&buf, ch);
            self.state = ParseState::Normal;
          } else if buf.len() < 128 {
            buf.push(ch);
            self.state = ParseState::Csi { buf };
          } else {
            self.state = ParseState::Normal;
          }
        }
        ParseState::Osc { mut buf } => match ch {
          '\x07' => {
            self.dispatch_osc(&buf, palette);
            self.state = ParseState::Normal;
          }
          '\x1b' => {
            self.state = ParseState::OscEsc { buf };
          }
          c => {
            if buf.len() < MAX_OSC_LEN {
              buf.push(c);
            }
            self.state = ParseState::Osc { buf };
          }
        },
        ParseState::OscEsc { mut buf } => {
          if ch == '\\' {
            self.dispatch_osc(&buf, palette);
            self.state = ParseState::Normal;
          } else {
            if buf.len() < MAX_OSC_LEN {
              buf.push(ch);
            }
            self.state = ParseState::Osc { buf };
          }
        }
      }
    }
  }

  /// Whether the screen and scrollback contain any non-space characters.
  pub fn is_empty(&self) -> bool {
    if !self.scrollback.is_empty() {
      return false;
    }
    self
      .grid
      .iter()
      .all(|row| row.iter().all(|cell| cell.ch == ' ' && cell.style == CellStyle::default()))
  }

  /// Extract trimmed plain text lines (useful for clipboard copy and unit assertions).
  pub fn plain_text(&self) -> String {
    let mut lines: Vec<String> = Vec::new();
    if self.alt_screen.is_none() {
      for row in &self.scrollback {
        lines.push(row_to_trimmed_string(&row.cells));
      }
    }
    let last_non_empty = self
      .grid
      .iter()
      .rposition(|row| row.iter().any(|c| c.ch != ' '))
      .map(|idx| idx + 1)
      .unwrap_or(0);
    for row in self.grid.iter().take(last_non_empty) {
      lines.push(row_to_trimmed_string(row));
    }
    lines.join("\n")
  }

  /// Render all visible lines (scrollback + active viewport, or alternate screen only)
  /// with stable keys and O(1)-cached scrollback [`SharedRenderedLine`] handles.
  pub fn rendered_lines_keyed(&self, show_cursor: bool) -> Vec<KeyedRenderedLine> {
    let active_limit = if self.alt_screen.is_some() {
      self.rows
    } else {
      let last_content = self
        .grid
        .iter()
        .rposition(|row| {
          row
            .iter()
            .any(|c| c.ch != ' ' || c.style.bg != TermColor::Default || c.style.inverse)
        })
        .unwrap_or(0);
      (last_content.max(self.cursor_row) + 1).min(self.rows)
    };

    let sb_len = if self.alt_screen.is_none() {
      self.scrollback.len()
    } else {
      0
    };
    let mut out = Vec::with_capacity(sb_len + active_limit);

    if self.alt_screen.is_none() {
      for row in &self.scrollback {
        out.push(KeyedRenderedLine {
          key: row.seq,
          line: row.rendered.clone(),
        });
      }
    }

    for (r_idx, row) in self.grid.iter().take(active_limit).enumerate() {
      let cursor_col = if show_cursor && self.cursor_visible && r_idx == self.cursor_row {
        Some(self.cursor_col)
      } else {
        None
      };
      out.push(KeyedRenderedLine {
        key: ACTIVE_ROW_KEY_BASE + r_idx as u64,
        line: SharedRenderedLine(Arc::new(coalesce_row(row, cursor_col))),
      });
    }
    out
  }

  /// Render all visible lines (scrollback + active viewport, or alternate screen only)
  /// as coalesced styled runs ready for Dioxus `rsx!`.
  pub fn rendered_lines(&self, show_cursor: bool) -> Vec<RenderedLine> {
    self
      .rendered_lines_keyed(show_cursor)
      .into_iter()
      .map(|entry| (*entry.line.0).clone())
      .collect()
  }

  /// Read one cell directly (for deterministic assertions).
  pub fn cell(&self, row: usize, col: usize) -> Option<TermCell> {
    self.grid.get(row).and_then(|r| r.get(col)).cloned()
  }

  fn process_normal(&mut self, ch: char) {
    match ch {
      '\x1b' => self.state = ParseState::Esc,
      '\r' => {
        self.cursor_col = 0;
        self.wrap_next = false;
      }
      '\n' | '\x0b' | '\x0c' => {
        self.wrap_next = false;
        self.line_feed();
      }
      '\x08' => {
        self.wrap_next = false;
        self.cursor_col = self.cursor_col.saturating_sub(1);
      }
      '\t' => {
        self.wrap_next = false;
        let next_tab = ((self.cursor_col / 8) + 1) * 8;
        self.cursor_col = next_tab.min(self.cols.saturating_sub(1));
      }
      '\x07' => {} // BEL
      c if c.is_control() => {}
      c => self.put_char(c),
    }
  }

  fn process_esc(&mut self, ch: char) {
    match ch {
      '[' => self.state = ParseState::Csi { buf: String::new() },
      ']' => self.state = ParseState::Osc { buf: String::new() },
      '(' | ')' | '*' | '+' => self.state = ParseState::EscCharset,
      '7' => {
        self.saved_cursor = (self.cursor_row, self.cursor_col);
      }
      '8' => {
        self.cursor_row = self.saved_cursor.0.min(self.rows.saturating_sub(1));
        self.cursor_col = self.saved_cursor.1.min(self.cols.saturating_sub(1));
        self.wrap_next = false;
      }
      'D' => {
        self.wrap_next = false;
        self.line_feed();
      }
      'E' => {
        self.wrap_next = false;
        self.cursor_col = 0;
        self.line_feed();
      }
      'M' => {
        self.wrap_next = false;
        if self.cursor_row == self.scroll_top {
          self.scroll_region_down(1);
        } else {
          self.cursor_row = self.cursor_row.saturating_sub(1);
        }
      }
      'c' => {
        self.clear();
      }
      _ => {}
    }
  }

  fn clear_wide_conflict(row: &mut [TermCell], col: usize) {
    if col < row.len() && row[col].continuation && col > 0 {
      row[col - 1] = TermCell::default();
      row[col] = TermCell::default();
    }
    if col + 1 < row.len() && row[col + 1].continuation {
      row[col + 1] = TermCell::default();
    }
  }

  fn put_char(&mut self, ch: char) {
    let width = UnicodeWidthChar::width(ch).unwrap_or(0);

    // Zero-width combining marks & variation selectors (e.g. U+FE0F in `⚡️`) attach to prior glyph.
    if width == 0 {
      if let Some(row) = self.grid.get_mut(self.cursor_row) {
        let target_col = if self.wrap_next {
          self.cursor_col
        } else {
          self.cursor_col.saturating_sub(1)
        };
        let lead_col = if target_col < row.len() && row[target_col].continuation && target_col > 0 {
          target_col - 1
        } else {
          target_col
        };
        if let Some(cell) = row.get_mut(lead_col)
          && !cell.continuation
        {
          cell.push_combining(ch);
        }
      }
      return;
    }

    if width >= 2 && self.cols >= 2 {
      if self.wrap_next || self.cursor_col + 2 > self.cols {
        if !self.wrap_next && self.cursor_col < self.cols
          && let Some(row) = self.grid.get_mut(self.cursor_row)
        {
          Self::clear_wide_conflict(row, self.cursor_col);
          row[self.cursor_col] = TermCell::default();
        }
        self.wrap_next = false;
        self.cursor_col = 0;
        self.line_feed();
      }
      if let Some(row) = self.grid.get_mut(self.cursor_row)
        && self.cursor_col + 1 < row.len()
      {
        Self::clear_wide_conflict(row, self.cursor_col);
        Self::clear_wide_conflict(row, self.cursor_col + 1);
        row[self.cursor_col] = TermCell {
          ch,
          combining: None,
          continuation: false,
          style: self.style,
        };
        row[self.cursor_col + 1] = TermCell {
          ch: ' ',
          combining: None,
          continuation: true,
          style: self.style,
        };
      }
      if self.cursor_col + 2 >= self.cols {
        self.cursor_col = self.cols.saturating_sub(1);
        self.wrap_next = true;
      } else {
        self.cursor_col += 2;
      }
      return;
    }

    if self.wrap_next {
      self.wrap_next = false;
      self.cursor_col = 0;
      self.line_feed();
    }
    if let Some(row) = self.grid.get_mut(self.cursor_row)
      && self.cursor_col < row.len()
    {
      Self::clear_wide_conflict(row, self.cursor_col);
      row[self.cursor_col] = TermCell {
        ch,
        combining: None,
        continuation: false,
        style: self.style,
      };
    }
    if self.cursor_col + 1 >= self.cols {
      self.wrap_next = true;
    } else {
      self.cursor_col += 1;
    }
  }

  fn line_feed(&mut self) {
    if self.cursor_row == self.scroll_bottom {
      self.scroll_region_up(1);
    } else if self.cursor_row + 1 < self.rows {
      self.cursor_row += 1;
    }
  }

  fn push_scrollback(&mut self, cells: Vec<TermCell>) {
    let seq = self.next_scrollback_seq;
    self.next_scrollback_seq = self.next_scrollback_seq.wrapping_add(1).max(1);
    let rendered = SharedRenderedLine(Arc::new(coalesce_row(&cells, None)));
    self.scrollback.push_back(ScrollbackRow {
      seq,
      cells,
      rendered,
    });
    while self.scrollback.len() > MAX_SCROLLBACK_LINES {
      let _ = self.scrollback.pop_front();
    }
  }

  fn scroll_region_up(&mut self, count: usize) {
    let top = self.scroll_top.min(self.rows.saturating_sub(1));
    let bottom = self.scroll_bottom.min(self.rows.saturating_sub(1));
    if top > bottom {
      return;
    }
    let height = bottom - top + 1;
    let steps = count.min(height);
    let record_scrollback = self.alt_screen.is_none() && top == 0 && bottom + 1 == self.rows;
    for _ in 0..steps {
      let removed = self.grid.remove(top);
      if record_scrollback {
        self.push_scrollback(removed);
      }
      self
        .grid
        .insert(bottom, vec![TermCell::default(); self.cols]);
    }
  }

  fn scroll_region_down(&mut self, count: usize) {
    let top = self.scroll_top.min(self.rows.saturating_sub(1));
    let bottom = self.scroll_bottom.min(self.rows.saturating_sub(1));
    if top > bottom {
      return;
    }
    let height = bottom - top + 1;
    let steps = count.min(height);
    for _ in 0..steps {
      let _ = self.grid.remove(bottom);
      self
        .grid
        .insert(top, vec![TermCell::default(); self.cols]);
    }
  }

  fn enter_alt_screen(&mut self) {
    if self.alt_screen.is_some() {
      return;
    }
    let saved = SavedMainScreen {
      grid: std::mem::replace(
        &mut self.grid,
        vec![vec![TermCell::default(); self.cols]; self.rows],
      ),
      cursor_row: self.cursor_row,
      cursor_col: self.cursor_col,
      style: self.style,
      scroll_top: self.scroll_top,
      scroll_bottom: self.scroll_bottom,
      wrap_next: self.wrap_next,
    };
    self.alt_screen = Some(saved);
    self.cursor_row = 0;
    self.cursor_col = 0;
    self.scroll_top = 0;
    self.scroll_bottom = self.rows.saturating_sub(1);
    self.wrap_next = false;
  }

  fn leave_alt_screen(&mut self) {
    if let Some(saved) = self.alt_screen.take() {
      self.grid = saved.grid;
      self.cursor_row = saved.cursor_row.min(self.rows.saturating_sub(1));
      self.cursor_col = saved.cursor_col.min(self.cols.saturating_sub(1));
      self.style = saved.style;
      self.scroll_top = saved.scroll_top.min(self.rows.saturating_sub(1));
      self.scroll_bottom = saved.scroll_bottom.min(self.rows.saturating_sub(1));
      self.wrap_next = saved.wrap_next;
      for row in &mut self.grid {
        row.resize(self.cols, TermCell::default());
      }
      self
        .grid
        .resize_with(self.rows, || vec![TermCell::default(); self.cols]);
    }
  }

  fn dispatch_osc(&mut self, buf: &str, palette: &TerminalPalette) {
    if let Some((code, rest)) = buf.split_once(';') {
      match code {
        "0" | "2" => {
          let trimmed = rest.trim();
          if !trimmed.is_empty() {
            self.title = Some(trimmed.to_string());
          }
        }
        "7" => {
          if let Some(dir) = parse_osc7_cwd(rest) {
            self.cwd = Some(dir);
          }
        }
        "10" if rest.trim() == "?" => {
          self.queue_reply(format!(
            "\x1b]10;{}\x1b\\",
            TerminalPalette::osc_rgb_spec(&palette.fg)
          ));
        }
        "11" if rest.trim() == "?" => {
          self.queue_reply(format!(
            "\x1b]11;{}\x1b\\",
            TerminalPalette::osc_rgb_spec(&palette.bg)
          ));
        }
        _ => {}
      }
    }
  }

  fn dispatch_csi(&mut self, raw_params: &str, final_ch: char) {
    let (is_private, body) = match raw_params.strip_prefix('?') {
      Some(rest) => (true, rest),
      None => (false, raw_params),
    };

    if is_private {
      let params = parse_csi_numbers(body);
      match final_ch {
        'h' => {
          for p in params {
            match p {
              25 => self.cursor_visible = true,
              47 | 1047 | 1049 => self.enter_alt_screen(),
              2004 => self.bracketed_paste = true,
              _ => {}
            }
          }
        }
        'l' => {
          for p in params {
            match p {
              25 => self.cursor_visible = false,
              47 | 1047 | 1049 => self.leave_alt_screen(),
              2004 => self.bracketed_paste = false,
              _ => {}
            }
          }
        }
        _ => {}
      }
      return;
    }

    if final_ch == 'm' {
      self.apply_sgr(body);
      return;
    }

    let params = parse_csi_numbers(body);
    let p0 = params.first().copied().unwrap_or(0);
    let p1 = params.get(1).copied().unwrap_or(0);
    let count1 = |v: usize| if v == 0 { 1 } else { v };

    match final_ch {
      'A' => {
        self.wrap_next = false;
        self.cursor_row = self.cursor_row.saturating_sub(count1(p0));
      }
      'B' => {
        self.wrap_next = false;
        self.cursor_row = (self.cursor_row + count1(p0)).min(self.rows.saturating_sub(1));
      }
      'C' => {
        self.wrap_next = false;
        self.cursor_col = (self.cursor_col + count1(p0)).min(self.cols.saturating_sub(1));
      }
      'D' => {
        self.wrap_next = false;
        self.cursor_col = self.cursor_col.saturating_sub(count1(p0));
      }
      'E' => {
        self.wrap_next = false;
        self.cursor_row = (self.cursor_row + count1(p0)).min(self.rows.saturating_sub(1));
        self.cursor_col = 0;
      }
      'F' => {
        self.wrap_next = false;
        self.cursor_row = self.cursor_row.saturating_sub(count1(p0));
        self.cursor_col = 0;
      }
      'G' => {
        self.wrap_next = false;
        self.cursor_col = count1(p0).saturating_sub(1).min(self.cols.saturating_sub(1));
      }
      'd' => {
        self.wrap_next = false;
        self.cursor_row = count1(p0).saturating_sub(1).min(self.rows.saturating_sub(1));
      }
      'H' | 'f' => {
        self.wrap_next = false;
        let row = count1(p0).saturating_sub(1).min(self.rows.saturating_sub(1));
        let col = count1(p1).saturating_sub(1).min(self.cols.saturating_sub(1));
        self.cursor_row = row;
        self.cursor_col = col;
      }
      's' => {
        self.saved_cursor = (self.cursor_row, self.cursor_col);
      }
      'u' => {
        self.cursor_row = self.saved_cursor.0.min(self.rows.saturating_sub(1));
        self.cursor_col = self.saved_cursor.1.min(self.cols.saturating_sub(1));
        self.wrap_next = false;
      }
      'J' => {
        let blank = self.blank_cell();
        match p0 {
          0 => {
            if let Some(row) = self.grid.get_mut(self.cursor_row) {
              for cell in row.iter_mut().skip(self.cursor_col) {
                *cell = blank.clone();
              }
            }
            for row in self.grid.iter_mut().skip(self.cursor_row + 1) {
              row.fill(blank.clone());
            }
          }
          1 => {
            for row in self.grid.iter_mut().take(self.cursor_row) {
              row.fill(blank.clone());
            }
            if let Some(row) = self.grid.get_mut(self.cursor_row) {
              for cell in row.iter_mut().take(self.cursor_col + 1) {
                *cell = blank.clone();
              }
            }
          }
          2 => {
            for row in &mut self.grid {
              row.fill(blank.clone());
            }
          }
          3 => {
            self.scrollback.clear();
            for row in &mut self.grid {
              row.fill(blank.clone());
            }
          }
          _ => {}
        }
      }
      'K' => {
        let blank = self.blank_cell();
        if let Some(row) = self.grid.get_mut(self.cursor_row) {
          match p0 {
            0 => {
              for cell in row.iter_mut().skip(self.cursor_col) {
                *cell = blank.clone();
              }
            }
            1 => {
              for cell in row.iter_mut().take(self.cursor_col + 1) {
                *cell = blank.clone();
              }
            }
            2 => row.fill(blank.clone()),
            _ => {}
          }
        }
      }
      'X' => {
        let blank = self.blank_cell();
        let n = count1(p0);
        if let Some(row) = self.grid.get_mut(self.cursor_row) {
          for cell in row.iter_mut().skip(self.cursor_col).take(n) {
            *cell = blank.clone();
          }
        }
      }
      'P' => {
        let blank = self.blank_cell();
        let n = count1(p0);
        if let Some(row) = self.grid.get_mut(self.cursor_row)
          && self.cursor_col < row.len()
        {
          let end = (self.cursor_col + n).min(row.len());
          row.drain(self.cursor_col..end);
          row.resize(self.cols, blank);
        }
      }
      '@' => {
        let blank = self.blank_cell();
        let n = count1(p0).min(self.cols.saturating_sub(self.cursor_col));
        if let Some(row) = self.grid.get_mut(self.cursor_row) {
          for _ in 0..n {
            row.insert(self.cursor_col, blank.clone());
          }
          row.truncate(self.cols);
        }
      }
      'L' => {
        let n = count1(p0);
        if self.cursor_row >= self.scroll_top && self.cursor_row <= self.scroll_bottom {
          let steps = n.min(self.scroll_bottom - self.cursor_row + 1);
          for _ in 0..steps {
            let _ = self.grid.remove(self.scroll_bottom);
            self
              .grid
              .insert(self.cursor_row, vec![TermCell::default(); self.cols]);
          }
        }
      }
      'M' => {
        let n = count1(p0);
        if self.cursor_row >= self.scroll_top && self.cursor_row <= self.scroll_bottom {
          let steps = n.min(self.scroll_bottom - self.cursor_row + 1);
          for _ in 0..steps {
            let _ = self.grid.remove(self.cursor_row);
            self
              .grid
              .insert(self.scroll_bottom, vec![TermCell::default(); self.cols]);
          }
        }
      }
      'S' => self.scroll_region_up(count1(p0)),
      'T' => self.scroll_region_down(count1(p0)),
      'n' => match p0 {
        5 => self.queue_reply("\x1b[0n".to_string()),
        6 => self.queue_reply(format!("\x1b[{};{}R", self.cursor_row + 1, self.cursor_col + 1)),
        _ => {}
      },
      'r' => {
        let top = if p0 == 0 { 0 } else { p0 - 1 };
        let bottom = if p1 == 0 {
          self.rows.saturating_sub(1)
        } else {
          (p1 - 1).min(self.rows.saturating_sub(1))
        };
        if top < bottom {
          self.scroll_top = top;
          self.scroll_bottom = bottom;
        } else {
          self.scroll_top = 0;
          self.scroll_bottom = self.rows.saturating_sub(1);
        }
        self.cursor_row = 0;
        self.cursor_col = 0;
        self.wrap_next = false;
      }
      _ => {}
    }
  }

  fn blank_cell(&self) -> TermCell {
    TermCell {
      ch: ' ',
      combining: None,
      continuation: false,
      style: CellStyle {
        bg: self.style.bg,
        ..CellStyle::default()
      },
    }
  }

  fn apply_sgr(&mut self, body: &str) {
    if body.is_empty() {
      self.style = CellStyle::default();
      return;
    }

    let tokens: Vec<&str> = body.split(';').take(MAX_CSI_PARAMS).collect();
    if tokens.is_empty() {
      self.style = CellStyle::default();
      return;
    }

    let mut i = 0;
    while i < tokens.len() {
      let tok = tokens[i];
      if tok.contains(':') {
        self.apply_colon_sgr(tok);
        i += 1;
        continue;
      }

      let code = parse_single_csi_number(tok);
      match code {
        0 => self.style = CellStyle::default(),
        1 => self.style.bold = true,
        2 => self.style.dim = true,
        3 => self.style.italic = true,
        4 => self.style.underline = true,
        7 => self.style.inverse = true,
        9 => self.style.strike = true,
        22 => {
          self.style.bold = false;
          self.style.dim = false;
        }
        23 => self.style.italic = false,
        24 => self.style.underline = false,
        27 => self.style.inverse = false,
        29 => self.style.strike = false,
        30..=37 => self.style.fg = TermColor::Indexed((code - 30) as u8),
        39 => self.style.fg = TermColor::Default,
        40..=47 => self.style.bg = TermColor::Indexed((code - 40) as u8),
        49 => self.style.bg = TermColor::Default,
        90..=97 => self.style.fg = TermColor::Indexed((code - 90 + 8) as u8),
        100..=107 => self.style.bg = TermColor::Indexed((code - 100 + 8) as u8),
        38 | 48 => {
          let is_fg = code == 38;
          if let Some(&mode_tok) = tokens.get(i + 1) {
            let mode = parse_single_csi_number(mode_tok);
            if mode == 5
              && let Some(&idx_tok) = tokens.get(i + 2)
            {
              let color = TermColor::Indexed(parse_single_csi_number(idx_tok).min(255) as u8);
              if is_fg {
                self.style.fg = color;
              } else {
                self.style.bg = color;
              }
              i += 2;
            } else if mode == 2
              && let (Some(&r_t), Some(&g_t), Some(&b_t)) =
                (tokens.get(i + 2), tokens.get(i + 3), tokens.get(i + 4))
            {
              let color = TermColor::Rgb(
                parse_single_csi_number(r_t).min(255) as u8,
                parse_single_csi_number(g_t).min(255) as u8,
                parse_single_csi_number(b_t).min(255) as u8,
              );
              if is_fg {
                self.style.fg = color;
              } else {
                self.style.bg = color;
              }
              i += 4;
            }
          }
        }
        _ => {}
      }
      i += 1;
    }
  }

  /// Parse ITU T.416 colon-separated SGR sub-parameters (`38:2::R:G:B`, `38:2:R:G:B`, `38:5:N`, `4:3`).
  fn apply_colon_sgr(&mut self, tok: &str) {
    let parts: Vec<&str> = tok.split(':').take(8).collect();
    let Some(&first) = parts.first() else {
      return;
    };
    let code = parse_single_csi_number(first);
    match code {
      4 => {
        let sub = parts.get(1).copied().map(parse_single_csi_number).unwrap_or(1);
        self.style.underline = sub != 0;
      }
      38 | 48 => {
        let is_fg = code == 38;
        let mode = parts.get(1).copied().map(parse_single_csi_number).unwrap_or(0);
        let color = if mode == 5 {
          parts
            .get(2)
            .map(|s| TermColor::Indexed(parse_single_csi_number(s).min(255) as u8))
        } else if mode == 2 {
          if parts.len() >= 6 {
            Some(TermColor::Rgb(
              parse_single_csi_number(parts[3]).min(255) as u8,
              parse_single_csi_number(parts[4]).min(255) as u8,
              parse_single_csi_number(parts[5]).min(255) as u8,
            ))
          } else if parts.len() == 5 {
            Some(TermColor::Rgb(
              parse_single_csi_number(parts[2]).min(255) as u8,
              parse_single_csi_number(parts[3]).min(255) as u8,
              parse_single_csi_number(parts[4]).min(255) as u8,
            ))
          } else {
            None
          }
        } else {
          None
        };
        if let Some(c) = color {
          if is_fg {
            self.style.fg = c;
          } else {
            self.style.bg = c;
          }
        }
      }
      _ => {}
    }
  }
}

fn parse_single_csi_number(seg: &str) -> usize {
  let digits: String = seg.chars().filter(char::is_ascii_digit).collect();
  digits.parse::<usize>().unwrap_or(0)
}

fn parse_csi_numbers(body: &str) -> Vec<usize> {
  if body.is_empty() {
    return Vec::new();
  }
  body
    .split(';')
    .take(MAX_CSI_PARAMS)
    .map(parse_single_csi_number)
    .collect()
}

fn row_to_trimmed_string(row: &[TermCell]) -> String {
  let mut out = String::with_capacity(row.len());
  for c in row {
    c.push_rendered(&mut out);
  }
  out.trim_end_matches(' ').to_string()
}

fn coalesce_row(row: &[TermCell], cursor_col: Option<usize>) -> RenderedLine {
  let last_styled = row
    .iter()
    .rposition(|c| {
      !c.continuation
        && (c.ch != ' ' || c.combining.is_some() || c.style.bg != TermColor::Default || c.style.inverse)
    })
    .map(|i| {
      if i + 1 < row.len() && row[i + 1].continuation {
        i + 2
      } else {
        i + 1
      }
    })
    .unwrap_or(0);
  let limit = match cursor_col {
    Some(c) => last_styled.max(c + 1).min(row.len()),
    None => last_styled,
  };

  let mut runs: Vec<StyledRun> = Vec::new();
  for (col_idx, cell) in row.iter().take(limit).enumerate() {
    if cell.continuation {
      continue;
    }
    let is_cursor = cursor_col == Some(col_idx)
      || (col_idx + 1 < row.len()
        && row[col_idx + 1].continuation
        && cursor_col == Some(col_idx + 1));
    if let Some(last) = runs.last_mut()
      && last.style == cell.style
      && last.is_cursor == is_cursor
    {
      cell.push_rendered(&mut last.text);
    } else {
      let mut text = String::new();
      cell.push_rendered(&mut text);
      runs.push(StyledRun {
        text,
        style: cell.style,
        is_cursor,
      });
    }
  }
  RenderedLine { runs }
}

/// Translate a Dioxus keyboard event into VT100/xterm bytes for interactive PTY forwarding.
/// Returns `None` for OS shortcut combos (`Meta`/`Cmd`) or non-input modifier keys.
pub fn encode_terminal_key(key: &Key, mods: Modifiers) -> Option<String> {
  // Never hijack macOS Cmd shortcuts (Cmd+C, Cmd+V, Cmd+K, Cmd+Q, etc.).
  if mods.contains(Modifiers::META) {
    return None;
  }

  let ctrl = mods.contains(Modifiers::CONTROL);
  let alt = mods.contains(Modifiers::ALT);
  let shift = mods.contains(Modifiers::SHIFT);

  let arrow_seq = |code: char| -> String {
    if ctrl {
      format!("\x1b[1;5{code}")
    } else if alt {
      format!("\x1b[1;3{code}")
    } else if shift {
      format!("\x1b[1;2{code}")
    } else {
      format!("\x1b[{code}")
    }
  };

  match key {
    Key::Enter => Some("\r".to_string()),
    Key::Backspace => Some("\x7f".to_string()),
    Key::Tab => Some(if shift { "\x1b[Z" } else { "\t" }.to_string()),
    Key::Escape => Some("\x1b".to_string()),
    Key::ArrowUp => Some(arrow_seq('A')),
    Key::ArrowDown => Some(arrow_seq('B')),
    Key::ArrowRight => Some(arrow_seq('C')),
    Key::ArrowLeft => Some(arrow_seq('D')),
    Key::Home => Some("\x1b[H".to_string()),
    Key::End => Some("\x1b[F".to_string()),
    Key::PageUp => Some("\x1b[5~".to_string()),
    Key::PageDown => Some("\x1b[6~".to_string()),
    Key::Delete => Some("\x1b[3~".to_string()),
    Key::Insert => Some("\x1b[2~".to_string()),
    Key::Character(s) => {
      if ctrl {
        let ch = s.chars().next()?;
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_lowercase() {
          let ctrl_byte = (lower as u8) - b'a' + 1;
          return Some((ctrl_byte as char).to_string());
        }
        return match ch {
          '[' | '3' => Some("\x1b".to_string()),
          '\\' | '4' => Some("\x1c".to_string()),
          ']' | '5' => Some("\x1d".to_string()),
          '^' | '6' => Some("\x1e".to_string()),
          '_' | '7' => Some("\x1f".to_string()),
          ' ' | '@' | '2' => Some("\x00".to_string()),
          _ => None,
        };
      }
      if alt {
        Some(format!("\x1b{s}"))
      } else {
        Some(s.clone())
      }
    }
    _ => None,
  }
}

/// Parse an `OSC 7` current-working-directory URI (`file://<host>/<percent-encoded-path>`)
/// into a validated absolute POSIX path.
pub fn parse_osc7_cwd(raw: &str) -> Option<String> {
  let trimmed = raw.trim();
  if trimmed.len() < 8 || trimmed.len() > 2048 {
    return None;
  }
  let (scheme, after_scheme) = trimmed.split_at(7);
  if !scheme.eq_ignore_ascii_case("file://") {
    return None;
  }
  let slash_idx = after_scheme.find('/')?;
  let raw_path = &after_scheme[slash_idx..];

  let bytes = raw_path.as_bytes();
  let mut decoded: Vec<u8> = Vec::with_capacity(bytes.len());
  let mut i = 0;
  while i < bytes.len() {
    if bytes[i] == b'%' {
      if i + 2 >= bytes.len() {
        return None;
      }
      let hi = hex_nibble(bytes[i + 1])?;
      let lo = hex_nibble(bytes[i + 2])?;
      decoded.push((hi << 4) | lo);
      i += 3;
    } else {
      decoded.push(bytes[i]);
      i += 1;
    }
  }

  let path = String::from_utf8(decoded).ok()?;
  if !path.starts_with('/') || path.len() > 2048 || path.chars().any(char::is_control) {
    return None;
  }
  let normalized = if path.len() > 1 {
    path.trim_end_matches('/').to_string()
  } else {
    path
  };
  if normalized.is_empty() {
    Some("/".to_string())
  } else {
    Some(normalized)
  }
}

fn hex_nibble(b: u8) -> Option<u8> {
  match b {
    b'0'..=b'9' => Some(b - b'0'),
    b'a'..=b'f' => Some(b - b'a' + 10),
    b'A'..=b'F' => Some(b - b'A' + 10),
    _ => None,
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn renders_ansi_16_256_truecolor_and_text_attributes() {
    let mut vt = VtScreen::new(80, 10);
    vt.push_chunk(
      "\x1b[1;32mGREEN\x1b[0m \x1b[38;5;208mORANGE\x1b[0m \x1b[38;2;12;34;56;48;2;200;210;220;4mRGB\x1b[0m",
    );

    assert_eq!(vt.plain_text(), "GREEN ORANGE RGB");

    let g = vt.cell(0, 0).unwrap();
    assert_eq!(g.ch, 'G');
    assert!(g.style.bold);
    assert_eq!(g.style.fg, TermColor::Indexed(2));
    assert!(g.style.to_inline_css(false).contains("font-weight:700;"));

    let o = vt.cell(0, 6).unwrap();
    assert_eq!(o.ch, 'O');
    assert_eq!(o.style.fg, TermColor::Indexed(208));
    assert_eq!(o.style.fg.to_css_hex().as_deref(), Some("#ff8700"));

    let r = vt.cell(0, 13).unwrap();
    assert_eq!(r.ch, 'R');
    assert_eq!(r.style.fg, TermColor::Rgb(12, 34, 56));
    assert_eq!(r.style.bg, TermColor::Rgb(200, 210, 220));
    assert!(r.style.underline);
    let css = r.style.to_inline_css(false);
    assert!(css.contains("color:#0c2238;"));
    assert!(css.contains("background-color:#c8d2dc;"));
    assert!(css.contains("text-decoration:underline;"));
  }

  #[test]
  fn handles_cursor_positioning_carriage_return_overwrite_and_osc_title() {
    let mut vt = VtScreen::new(40, 6);
    vt.push_chunk("\x1b]0;build-task\x07progress 10%\rprogress 100%\r\nline2");
    assert_eq!(vt.title(), Some("build-task"));
    assert_eq!(vt.plain_text(), "progress 100%\nline2");

    // Move cursor to row 2, col 3 and overwrite, then erase to end of line
    vt.push_chunk("\x1b[2;3HXY\x1b[K");
    assert_eq!(vt.plain_text(), "progress 100%\nliXY");
  }

  #[test]
  fn supports_alternate_screen_buffer_and_restores_main_grid() {
    let mut vt = VtScreen::new(40, 6);
    vt.push_chunk("main shell prompt$");
    assert!(!vt.in_alt_screen());

    vt.push_chunk("\x1b[?1049h\x1b[1;1Hhtop header");
    assert!(vt.in_alt_screen());
    assert_eq!(vt.plain_text(), "htop header");

    vt.push_chunk("\x1b[?1049l");
    assert!(!vt.in_alt_screen());
    assert_eq!(vt.plain_text(), "main shell prompt$");
  }

  #[test]
  fn enforces_bounded_scrollback_and_resizes_safely() {
    let mut vt = VtScreen::new(40, 8);
    for i in 0..800 {
      vt.push_chunk(&format!("中文日志第 {i} 行\r\n"));
    }
    assert!(vt.scrollback_len() <= MAX_SCROLLBACK_LINES);
    assert!(vt.plain_text().contains("中文日志第 799 行"));

    vt.resize(120, 24);
    assert_eq!(vt.cols(), 120);
    assert_eq!(vt.rows(), 24);
    assert!(vt.cursor().0 < 24);
    assert!(vt.cursor().1 < 120);
  }

  #[test]
  fn encodes_interactive_terminal_keys_without_hijacking_cmd() {
    assert_eq!(
      encode_terminal_key(&Key::Character("c".into()), Modifiers::CONTROL).as_deref(),
      Some("\x03")
    );
    assert_eq!(
      encode_terminal_key(&Key::Character("c".into()), Modifiers::META),
      None
    );
    assert_eq!(
      encode_terminal_key(&Key::ArrowUp, Modifiers::empty()).as_deref(),
      Some("\x1b[A")
    );
    assert_eq!(
      encode_terminal_key(&Key::Tab, Modifiers::empty()).as_deref(),
      Some("\t")
    );
    assert_eq!(
      encode_terminal_key(&Key::Backspace, Modifiers::empty()).as_deref(),
      Some("\x7f")
    );
    assert_eq!(
      encode_terminal_key(&Key::ArrowRight, Modifiers::CONTROL).as_deref(),
      Some("\x1b[1;5C")
    );
    assert_eq!(
      encode_terminal_key(&Key::Tab, Modifiers::SHIFT).as_deref(),
      Some("\x1b[Z")
    );
  }

  #[test]
  fn handles_wide_cjk_emoji_combining_marks_and_starship_colon_truecolor() {
    let mut vt = VtScreen::new(40, 6);
    // Starship-style prompt: wide emoji + combining variation selector + CJK + ITU colon TrueColor
    vt.push_chunk("\x1b[38:2::243:139:168m🦀\x1b[0m ⚡\u{fe0f} 中文A");

    // 🦀 takes cols 0..2, space=2, ⚡️=3..5 (width 2 + combining U+FE0F), space=5, 中=6..8, 文=8..10, A=10
    assert_eq!(vt.plain_text(), "🦀 ⚡\u{fe0f} 中文A");
    assert_eq!(vt.cell(0, 0).unwrap().ch, '🦀');
    assert_eq!(vt.cell(0, 0).unwrap().style.fg, TermColor::Rgb(243, 139, 168));
    assert!(vt.cell(0, 1).unwrap().continuation);
    let col_a = vt.cursor().1 - 1;
    assert_eq!(vt.cell(0, col_a).unwrap().ch, 'A');
  }

  #[test]
  fn queues_dsr_cursor_position_and_osc_palette_color_replies() {
    let pal = TerminalPalette::tokyo_night();
    let mut vt = VtScreen::new(80, 24);
    vt.push_chunk_with_palette("hi\x1b[6n\x1b[5n\x1b]10;?\x07\x1b]11;?\x1b\\", &pal);

    let replies = vt.take_replies();
    assert_eq!(replies.len(), 4);
    assert_eq!(replies[0], "\x1b[1;3R");
    assert_eq!(replies[1], "\x1b[0n");
    assert_eq!(replies[2], "\x1b]10;rgb:c0c0/caca/f5f5\x1b\\");
    assert_eq!(replies[3], "\x1b]11;rgb:1a1a/1b1b/2626\x1b\\");
    assert!(vt.take_replies().is_empty());

    // Custom palette resolves ANSI 1 and cursor styling cleanly
    let style = CellStyle {
      fg: TermColor::Indexed(1),
      ..CellStyle::default()
    };
    let css = style.to_inline_css_with_palette(false, &pal);
    assert!(css.contains("color:#f7768e;"));
    assert!(css.contains("background-color:transparent;"));
    let cursor_css = style.to_inline_css_with_palette(true, &pal);
    assert!(cursor_css.contains("background-color:#c0caf5;"));
  }

  #[test]
  fn emits_explicit_reset_css_properties_to_prevent_dioxus_style_bleed() {
    let pal = TerminalPalette::github_dark();
    let plain = CellStyle::default().to_inline_css_with_palette(false, &pal);
    assert!(plain.contains("color:inherit;"));
    assert!(plain.contains("background-color:transparent;"));
    assert!(plain.contains("font-weight:400;"));
    assert!(plain.contains("opacity:1;"));
    assert!(plain.contains("font-style:normal;"));
    assert!(plain.contains("text-decoration:none;"));

    let green_cmd = CellStyle {
      fg: TermColor::Indexed(2),
      ..CellStyle::default()
    }
    .to_inline_css_with_palette(false, &pal);
    assert!(green_cmd.contains("color:#3fb950;"));
    assert!(green_cmd.contains("background-color:transparent;"));
    assert!(!green_cmd.contains(&pal.cursor));
  }

  #[test]
  fn parses_osc7_cwd_with_percent_encoding_and_rejects_invalid_uris() {
    assert_eq!(
      parse_osc7_cwd("file://my-mac.local/Users/dev/My%20Project/%E4%B8%AD%E6%96%87/").as_deref(),
      Some("/Users/dev/My Project/中文")
    );
    assert_eq!(parse_osc7_cwd("file:///tmp/demo").as_deref(), Some("/tmp/demo"));
    assert_eq!(parse_osc7_cwd("FILE:///").as_deref(), Some("/"));
    assert_eq!(parse_osc7_cwd("https://example.com/tmp"), None);
    assert_eq!(parse_osc7_cwd("file://host"), None);
    assert_eq!(parse_osc7_cwd("file:///bad%ZZpath"), None);
    assert_eq!(parse_osc7_cwd("file:///bad%00path"), None);

    let mut vt = VtScreen::new(80, 24);
    assert_eq!(vt.cwd(), None);
    vt.push_chunk("\x1b]7;file://devbox.local/var/tmp/work%20dir\x07");
    assert_eq!(vt.cwd(), Some("/var/tmp/work dir"));
    // ST terminator (`ESC \`) also works
    vt.push_chunk("\x1b]7;file:///opt/app/\x1b\\");
    assert_eq!(vt.cwd(), Some("/opt/app"));
  }

  #[test]
  fn tracks_dec_2004_bracketed_paste_mode_and_preserves_across_clear() {
    let mut vt = VtScreen::new(80, 24);
    assert!(!vt.bracketed_paste());
    vt.push_chunk("\x1b[?2004h\x1b]7;file:///tmp/proj\x07hello");
    assert!(vt.bracketed_paste());
    assert_eq!(vt.cwd(), Some("/tmp/proj"));

    // User-triggered clear preserves cwd & bracketed paste mode.
    vt.clear();
    assert!(vt.bracketed_paste());
    assert_eq!(vt.cwd(), Some("/tmp/proj"));

    vt.push_chunk("\x1b[?2004l");
    assert!(!vt.bracketed_paste());

    // Full snapshot reset clears both.
    vt.push_chunk("\x1b[?2004h");
    vt.reset_with("fresh");
    assert!(!vt.bracketed_paste());
    assert_eq!(vt.cwd(), None);
  }

  #[test]
  fn caches_scrollback_rows_with_stable_keys_and_pointer_identity() {
    let mut vt = VtScreen::new(40, 6);
    for i in 0..12 {
      vt.push_chunk(&format!("log-{i}\r\n"));
    }
    let snap1 = vt.rendered_lines_keyed(true);
    assert!(vt.scrollback_len() >= 6);
    let sb0_key = snap1[0].key;
    let sb0_arc = Arc::clone(&snap1[0].line.0);
    assert!(sb0_key < ACTIVE_ROW_KEY_BASE);

    // Mutating the active prompt does not re-coalesce or shift existing scrollback row keys.
    vt.push_chunk("prompt$ ");
    let snap2 = vt.rendered_lines_keyed(true);
    assert_eq!(snap2[0].key, sb0_key);
    assert!(Arc::ptr_eq(&snap2[0].line.0, &sb0_arc));
    assert!(snap2.last().unwrap().key >= ACTIVE_ROW_KEY_BASE);
  }
}
