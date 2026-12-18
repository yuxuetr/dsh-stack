//! Terminal color themes, Nerd Font stacks, appearance persistence, and
//! macOS iTerm2 (`.itermcolors` / `com.googlecode.iterm2.plist`) + Terminal.app
//! (`com.apple.Terminal.plist`) profile importers.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::i18n::Locale;

pub const DEFAULT_TERMINAL_THEME_ID: &str = "github-dark";
pub const CUSTOM_TERMINAL_THEME_ID: &str = "custom";
pub const DEFAULT_TERMINAL_FONT_SIZE_PX: u8 = 13;
pub const MIN_TERMINAL_FONT_SIZE_PX: u8 = 10;
pub const MAX_TERMINAL_FONT_SIZE_PX: u8 = 24;
pub const DEFAULT_TERMINAL_LINE_HEIGHT_PCT: u8 = 120;
pub const MIN_TERMINAL_LINE_HEIGHT_PCT: u8 = 100;
pub const MAX_TERMINAL_LINE_HEIGHT_PCT: u8 = 160;

/// Nerd-Font-first monospace fallback stack so Starship Powerline glyphs and dev icons render cleanly.
pub const NERD_FONT_FALLBACK_STACK: &str = "\"Monaco Nerd Font\", \"Monaco Nerd Font Mono\", \"JetBrainsMono Nerd Font\", \"JetBrainsMono Nerd Font Mono\", \"MesloLGS NF\", \"FiraCode Nerd Font\", \"Hack Nerd Font\", \"Symbols Nerd Font Mono\", \"JetBrains Mono\", \"SF Mono\", ui-monospace, Menlo, Monaco, Consolas, monospace";

/// Curated quick-select font presets for the terminal appearance panel.
pub const TERMINAL_FONT_PRESETS: [(&str, &str); 7] = [
  ("Auto (Nerd Font)", ""),
  ("Monaco Nerd Font", "Monaco Nerd Font"),
  ("JetBrainsMono Nerd Font", "JetBrainsMono Nerd Font"),
  ("MesloLGS NF", "MesloLGS NF"),
  ("FiraCode Nerd Font", "FiraCode Nerd Font"),
  ("Hack Nerd Font", "Hack Nerd Font"),
  ("SF Mono / Menlo", "SF Mono"),
];

/// Preferred external native terminal emulator on macOS Desktop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ExternalTerminalApp {
  #[default]
  Auto,
  ITerm2,
  AppleTerminal,
}

impl ExternalTerminalApp {
  pub const fn as_str(self) -> &'static str {
    match self {
      Self::Auto => "auto",
      Self::ITerm2 => "iterm2",
      Self::AppleTerminal => "apple-terminal",
    }
  }

  pub fn parse(raw: &str) -> Self {
    match raw.trim().to_ascii_lowercase().as_str() {
      "iterm2" | "iterm" => Self::ITerm2,
      "apple-terminal" | "terminal" => Self::AppleTerminal,
      _ => Self::Auto,
    }
  }

  pub const fn label(self, locale: Locale) -> &'static str {
    match self {
      Self::Auto => locale.pick("自动（优先 iTerm2）", "Auto (Prefer iTerm2)"),
      Self::ITerm2 => "iTerm2",
      Self::AppleTerminal => locale.pick("系统 Terminal", "macOS Terminal"),
    }
  }
}

/// Complete 16-color ANSI + surface/cursor terminal palette (strict `#rrggbb` hex values).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalPalette {
  pub bg: String,
  pub fg: String,
  pub cursor: String,
  pub cursor_text: String,
  pub selection: String,
  pub ansi: [String; 16],
}

impl Default for TerminalPalette {
  fn default() -> Self {
    Self::github_dark()
  }
}

impl TerminalPalette {
  /// Default GitHub-Dark-inspired palette (matches previous built-in colors).
  pub fn github_dark() -> Self {
    Self::from_static(
      "#0b0f17",
      "#e6edf3",
      "#58a6ff",
      "#0b0f17",
      "#264f78",
      [
        "#484f58", "#ff7b72", "#3fb950", "#d29922", "#58a6ff", "#bc8cff", "#39c5cf", "#b1bac4",
        "#6e7681", "#ffa198", "#56d364", "#e3b341", "#79c0ff", "#d2a8ff", "#56d4dd", "#f0f6fc",
      ],
    )
  }

  pub fn catppuccin_mocha() -> Self {
    Self::from_static(
      "#1e1e2e",
      "#cdd6f4",
      "#f5e0dc",
      "#1e1e2e",
      "#585b70",
      [
        "#45475a", "#f38ba8", "#a6e3a1", "#f9e2af", "#89b4fa", "#f5c2e7", "#94e2d5", "#bac2de",
        "#585b70", "#f38ba8", "#a6e3a1", "#f9e2af", "#89b4fa", "#f5c2e7", "#94e2d5", "#a6adc8",
      ],
    )
  }

  pub fn catppuccin_latte() -> Self {
    Self::from_static(
      "#eff1f5",
      "#4c4f69",
      "#dc8a78",
      "#eff1f5",
      "#acb0be",
      [
        "#5c5f77", "#d20f39", "#40a02b", "#df8e1d", "#1e66f5", "#ea76cb", "#179299", "#acb0be",
        "#6c6f85", "#d20f39", "#40a02b", "#df8e1d", "#1e66f5", "#ea76cb", "#179299", "#bcc0cc",
      ],
    )
  }

  pub fn tokyo_night() -> Self {
    Self::from_static(
      "#1a1b26",
      "#c0caf5",
      "#c0caf5",
      "#1a1b26",
      "#33467c",
      [
        "#15161e", "#f7768e", "#9ece6a", "#e0af68", "#7aa2f7", "#bb9af7", "#7dcfff", "#a9b1d6",
        "#414868", "#f7768e", "#9ece6a", "#e0af68", "#7aa2f7", "#bb9af7", "#7dcfff", "#c0caf5",
      ],
    )
  }

  pub fn dracula() -> Self {
    Self::from_static(
      "#282a36",
      "#f8f8f2",
      "#f8f8f2",
      "#282a36",
      "#44475a",
      [
        "#21222c", "#ff5555", "#50fa7b", "#f1fa8c", "#bd93f9", "#ff79c6", "#8be9fd", "#f8f8f2",
        "#6272a4", "#ff6e6e", "#69ff94", "#ffffa5", "#d6acff", "#ff92df", "#a4ffff", "#ffffff",
      ],
    )
  }

  pub fn gruvbox_dark() -> Self {
    Self::from_static(
      "#282828",
      "#ebdbb2",
      "#ebdbb2",
      "#282828",
      "#504945",
      [
        "#282828", "#cc241d", "#98971a", "#d79921", "#458588", "#b16286", "#689d6a", "#a89984",
        "#928374", "#fb4934", "#b8bb26", "#fabd2f", "#83a598", "#d3869b", "#8ec07c", "#ebdbb2",
      ],
    )
  }

  pub fn nord() -> Self {
    Self::from_static(
      "#2e3440",
      "#d8dee9",
      "#d8dee9",
      "#2e3440",
      "#434c5e",
      [
        "#3b4252", "#bf616a", "#a3be8c", "#ebcb8b", "#81a1c1", "#b48ead", "#88c0d0", "#e5e9f0",
        "#4c566a", "#bf616a", "#a3be8c", "#ebcb8b", "#81a1c1", "#b48ead", "#8fbcbb", "#eceff4",
      ],
    )
  }

  pub fn one_dark() -> Self {
    Self::from_static(
      "#282c34",
      "#abb2bf",
      "#528bff",
      "#282c34",
      "#3e4451",
      [
        "#282c34", "#e06c75", "#98c379", "#e5c07b", "#61afef", "#c678dd", "#56b6c2", "#dcdfe4",
        "#5c6370", "#e06c75", "#98c379", "#e5c07b", "#61afef", "#c678dd", "#56b6c2", "#ffffff",
      ],
    )
  }

  pub fn solarized_dark() -> Self {
    Self::from_static(
      "#002b36",
      "#839496",
      "#93a1a1",
      "#002b36",
      "#073642",
      [
        "#073642", "#dc322f", "#859900", "#b58900", "#268bd2", "#d33682", "#2aa198", "#eee8d5",
        "#002b36", "#cb4b16", "#586e75", "#657b83", "#839496", "#6c71c4", "#93a1a1", "#fdf6e3",
      ],
    )
  }

  fn from_static(
    bg: &str,
    fg: &str,
    cursor: &str,
    cursor_text: &str,
    selection: &str,
    ansi: [&str; 16],
  ) -> Self {
    Self {
      bg: bg.to_string(),
      fg: fg.to_string(),
      cursor: cursor.to_string(),
      cursor_text: cursor_text.to_string(),
      selection: selection.to_string(),
      ansi: ansi.map(str::to_string),
    }
  }

  /// Return a strictly sanitized copy where every field is a valid `#rrggbb` color.
  pub fn sanitized(&self) -> Self {
    let base = Self::github_dark();
    let ansi = std::array::from_fn(|i| sanitize_hex_color(&self.ansi[i], &base.ansi[i]));
    Self {
      bg: sanitize_hex_color(&self.bg, &base.bg),
      fg: sanitize_hex_color(&self.fg, &base.fg),
      cursor: sanitize_hex_color(&self.cursor, &base.cursor),
      cursor_text: sanitize_hex_color(&self.cursor_text, &base.cursor_text),
      selection: sanitize_hex_color(&self.selection, &base.selection),
      ansi,
    }
  }

  /// Look up ANSI color `0..=15` from this palette.
  pub fn ansi16(&self, idx: u8) -> &str {
    self
      .ansi
      .get(usize::from(idx))
      .map(String::as_str)
      .unwrap_or("#e6edf3")
  }

  /// Format a `#rrggbb` color into xterm OSC 10/11 response form (`rgb:rrrr/gggg/bbbb`).
  pub fn osc_rgb_spec(hex: &str) -> String {
    let clean = sanitize_hex_color(hex, "#0b0f17");
    let bytes = clean.as_bytes();
    if bytes.len() == 7 {
      let r = &clean[1..3];
      let g = &clean[3..5];
      let b = &clean[5..7];
      format!("rgb:{r}{r}/{g}{g}/{b}{b}")
    } else {
      "rgb:0b0b/0f0f/1717".to_string()
    }
  }

  /// Compute a slightly shifted header bar color matching the canvas background.
  pub fn header_bg_hex(&self) -> String {
    let clean = sanitize_hex_color(&self.bg, "#0b0f17");
    if let Some((r, g, b)) = parse_hex_rgb(&clean) {
      let luma = (u16::from(r) * 299 + u16::from(g) * 587 + u16::from(b) * 114) / 1000;
      let delta: i16 = if luma > 140 { -12 } else { 10 };
      let adj = |v: u8| (i16::from(v) + delta).clamp(0, 255) as u8;
      format!("#{:02x}{:02x}{:02x}", adj(r), adj(g), adj(b))
    } else {
      "#0d1117".to_string()
    }
  }
}

/// Metadata entry for built-in terminal presets.
pub struct BuiltinThemeInfo {
  pub id: &'static str,
  pub label: &'static str,
}

pub const BUILTIN_TERMINAL_THEMES: [BuiltinThemeInfo; 9] = [
  BuiltinThemeInfo {
    id: "github-dark",
    label: "GitHub Dark",
  },
  BuiltinThemeInfo {
    id: "catppuccin-mocha",
    label: "Catppuccin Mocha",
  },
  BuiltinThemeInfo {
    id: "catppuccin-latte",
    label: "Catppuccin Latte (Light)",
  },
  BuiltinThemeInfo {
    id: "tokyo-night",
    label: "Tokyo Night",
  },
  BuiltinThemeInfo {
    id: "dracula",
    label: "Dracula",
  },
  BuiltinThemeInfo {
    id: "gruvbox-dark",
    label: "Gruvbox Dark",
  },
  BuiltinThemeInfo {
    id: "nord",
    label: "Nord",
  },
  BuiltinThemeInfo {
    id: "one-dark",
    label: "One Dark Pro",
  },
  BuiltinThemeInfo {
    id: "solarized-dark",
    label: "Solarized Dark",
  },
];

/// Resolve a built-in palette by preset id.
pub fn builtin_palette(id: &str) -> Option<TerminalPalette> {
  match id.trim().to_ascii_lowercase().as_str() {
    "github-dark" => Some(TerminalPalette::github_dark()),
    "catppuccin-mocha" => Some(TerminalPalette::catppuccin_mocha()),
    "catppuccin-latte" => Some(TerminalPalette::catppuccin_latte()),
    "tokyo-night" => Some(TerminalPalette::tokyo_night()),
    "dracula" => Some(TerminalPalette::dracula()),
    "gruvbox-dark" => Some(TerminalPalette::gruvbox_dark()),
    "nord" => Some(TerminalPalette::nord()),
    "one-dark" => Some(TerminalPalette::one_dark()),
    "solarized-dark" => Some(TerminalPalette::solarized_dark()),
    _ => None,
  }
}

/// Imported theme + optional font preference detected from iTerm2, Terminal.app, or `.itermcolors`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportedTerminalTheme {
  pub source: String,
  pub name: String,
  pub is_default: bool,
  pub palette: TerminalPalette,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub font_family: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub font_size_px: Option<u8>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub line_height_pct: Option<u8>,
}

fn is_false(v: &bool) -> bool {
  !*v
}

/// Persisted client terminal appearance preferences (stored inside `HostsStore`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalAppearance {
  #[serde(default = "default_theme_id")]
  pub theme_id: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub custom_name: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub custom_palette: Option<TerminalPalette>,
  #[serde(default)]
  pub font_family: String,
  #[serde(default = "default_font_size")]
  pub font_size_px: u8,
  #[serde(default = "default_line_height_pct")]
  pub line_height_pct: u8,
  #[serde(default)]
  pub external_terminal: ExternalTerminalApp,
  #[serde(default, skip_serializing_if = "is_false")]
  pub user_configured: bool,
}

fn default_theme_id() -> String {
  DEFAULT_TERMINAL_THEME_ID.to_string()
}

fn default_font_size() -> u8 {
  DEFAULT_TERMINAL_FONT_SIZE_PX
}

fn default_line_height_pct() -> u8 {
  DEFAULT_TERMINAL_LINE_HEIGHT_PCT
}

impl Default for TerminalAppearance {
  fn default() -> Self {
    Self {
      theme_id: default_theme_id(),
      custom_name: None,
      custom_palette: None,
      font_family: String::new(),
      font_size_px: DEFAULT_TERMINAL_FONT_SIZE_PX,
      line_height_pct: DEFAULT_TERMINAL_LINE_HEIGHT_PCT,
      external_terminal: ExternalTerminalApp::Auto,
      user_configured: false,
    }
  }
}

impl TerminalAppearance {
  /// Returns `true` when the appearance is still the untouched initial default,
  /// allowing macOS Desktop to auto-sync the user's default iTerm2 / Terminal.app profile once.
  pub fn needs_macos_auto_sync(&self) -> bool {
    !self.user_configured
      && self.theme_id == DEFAULT_TERMINAL_THEME_ID
      && self.custom_palette.is_none()
      && self.font_family.is_empty()
      && self.font_size_px == DEFAULT_TERMINAL_FONT_SIZE_PX
      && self.line_height_pct == DEFAULT_TERMINAL_LINE_HEIGHT_PCT
  }
  /// Clamp numeric knobs and scrub unsafe CSS characters.
  pub fn sanitized(mut self) -> Self {
    let tid = self.theme_id.trim().to_ascii_lowercase();
    if tid == CUSTOM_TERMINAL_THEME_ID && self.custom_palette.is_some() {
      self.theme_id = CUSTOM_TERMINAL_THEME_ID.to_string();
    } else if builtin_palette(&tid).is_some() {
      self.theme_id = tid;
    } else {
      self.theme_id = DEFAULT_TERMINAL_THEME_ID.to_string();
    }
    self.custom_palette = self.custom_palette.map(|p| p.sanitized());
    self.custom_name = self
      .custom_name
      .map(|n| n.trim().chars().take(64).collect::<String>())
      .filter(|n| !n.is_empty());
    self.font_family = sanitize_font_name(&self.font_family);
    self.font_size_px = self
      .font_size_px
      .clamp(MIN_TERMINAL_FONT_SIZE_PX, MAX_TERMINAL_FONT_SIZE_PX);
    self.line_height_pct = self
      .line_height_pct
      .clamp(MIN_TERMINAL_LINE_HEIGHT_PCT, MAX_TERMINAL_LINE_HEIGHT_PCT);
    self
  }

  /// Resolve the active palette (custom imported palette or built-in preset).
  pub fn effective_palette(&self) -> TerminalPalette {
    if self.theme_id == CUSTOM_TERMINAL_THEME_ID
      && let Some(custom) = &self.custom_palette
    {
      return custom.sanitized();
    }
    builtin_palette(&self.theme_id).unwrap_or_else(TerminalPalette::github_dark)
  }

  /// Display name of the currently active terminal theme.
  pub fn active_theme_label(&self) -> String {
    if self.theme_id == CUSTOM_TERMINAL_THEME_ID {
      return self
        .custom_name
        .clone()
        .unwrap_or_else(|| "Custom".to_string());
    }
    BUILTIN_TERMINAL_THEMES
      .iter()
      .find(|t| t.id == self.theme_id)
      .map(|t| t.label.to_string())
      .unwrap_or_else(|| "GitHub Dark".to_string())
  }

  /// Effective CSS `font-family` prioritizing the user's configured font followed by Nerd Font fallbacks.
  pub fn effective_font_family_css(&self) -> String {
    let primary = sanitize_font_name(&self.font_family);
    if primary.is_empty() {
      NERD_FONT_FALLBACK_STACK.to_string()
    } else if primary.contains(',') {
      format!("{primary}, {NERD_FONT_FALLBACK_STACK}")
    } else {
      format!("\"{primary}\", {NERD_FONT_FALLBACK_STACK}")
    }
  }

  /// Inline CSS for the terminal canvas container (palette, Nerd Font stack, crisp macOS antialiasing).
  pub fn canvas_style_css(&self) -> String {
    let pal = self.effective_palette();
    let font = self.effective_font_family_css();
    let size = self
      .font_size_px
      .clamp(MIN_TERMINAL_FONT_SIZE_PX, MAX_TERMINAL_FONT_SIZE_PX);
    let lh = f64::from(
      self
        .line_height_pct
        .clamp(MIN_TERMINAL_LINE_HEIGHT_PCT, MAX_TERMINAL_LINE_HEIGHT_PCT),
    ) / 100.0;
    format!(
      "background-color:{};color:{};font-family:{};font-size:{}px;line-height:{:.2};-webkit-font-smoothing:antialiased;-moz-osx-font-smoothing:grayscale;font-variant-ligatures:contextual;font-feature-settings:\"liga\" 1,\"calt\" 1;font-kerning:none;tab-size:8;",
      pal.bg, pal.fg, font, size, lh
    )
  }

  /// Inline CSS for the slim status header directly above the terminal canvas.
  pub fn header_style_css(&self) -> String {
    let pal = self.effective_palette();
    format!("background-color:{};color:{};", pal.header_bg_hex(), pal.fg)
  }

  /// Apply an imported iTerm2 / Terminal.app / `.itermcolors` theme (including font & line height if detected).
  pub fn apply_imported(&mut self, imported: &ImportedTerminalTheme) {
    self.theme_id = CUSTOM_TERMINAL_THEME_ID.to_string();
    self.custom_name = Some(format!("{} · {}", imported.source, imported.name));
    self.custom_palette = Some(imported.palette.sanitized());
    if let Some(font) = &imported.font_family {
      let clean = sanitize_font_name(font);
      if !clean.is_empty() {
        self.font_family = clean;
      }
    }
    if let Some(size) = imported.font_size_px {
      self.font_size_px = size.clamp(MIN_TERMINAL_FONT_SIZE_PX, MAX_TERMINAL_FONT_SIZE_PX);
    }
    if let Some(lh) = imported.line_height_pct {
      self.line_height_pct = lh.clamp(MIN_TERMINAL_LINE_HEIGHT_PCT, MAX_TERMINAL_LINE_HEIGHT_PCT);
    }
    self.user_configured = true;
  }

  /// Estimate character cell dimensions `(char_width_px, line_height_px)` for auto-fit PTY resizing.
  pub fn estimated_cell_px(&self) -> (f64, f64) {
    let size = f64::from(
      self
        .font_size_px
        .clamp(MIN_TERMINAL_FONT_SIZE_PX, MAX_TERMINAL_FONT_SIZE_PX),
    );
    let lh = f64::from(
      self
        .line_height_pct
        .clamp(MIN_TERMINAL_LINE_HEIGHT_PCT, MAX_TERMINAL_LINE_HEIGHT_PCT),
    ) / 100.0;
    let char_w = (size * 0.605).max(5.5);
    let line_h = (size * lh).max(11.0);
    (char_w, line_h)
  }
}

/// Sanitize a hex color string (`#RGB` or `#RRGGBB`) to canonical lowercase `#rrggbb`.
pub fn sanitize_hex_color(raw: &str, fallback: &str) -> String {
  let trimmed = raw.trim();
  let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
  if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
    return format!("#{}", hex.to_ascii_lowercase());
  }
  if hex.len() == 3 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
    let mut expanded = String::with_capacity(7);
    expanded.push('#');
    for ch in hex.chars() {
      let low = ch.to_ascii_lowercase();
      expanded.push(low);
      expanded.push(low);
    }
    return expanded;
  }
  fallback.to_string()
}

fn parse_hex_rgb(hex: &str) -> Option<(u8, u8, u8)> {
  let raw = hex.strip_prefix('#')?;
  if raw.len() != 6 {
    return None;
  }
  let r = u8::from_str_radix(&raw[0..2], 16).ok()?;
  let g = u8::from_str_radix(&raw[2..4], 16).ok()?;
  let b = u8::from_str_radix(&raw[4..6], 16).ok()?;
  Some((r, g, b))
}

/// Scrub unsafe CSS delimiters from user-entered font family strings.
pub fn sanitize_font_name(raw: &str) -> String {
  raw
    .trim()
    .chars()
    .filter(|&c| !c.is_control() && !matches!(c, ';' | '{' | '}' | '<' | '>' | '\\' | '"'))
    .take(160)
    .collect::<String>()
    .trim()
    .to_string()
}

/// Split an iTerm2 font string (`"MonacoNF 18"`, `"JetBrainsMonoNFM-Regular 14"`)
/// into `(raw_postscript_name, font_size_px)`.
fn split_iterm_font_spec(raw: &str) -> (Option<&str>, Option<u8>) {
  let trimmed = raw.trim();
  if trimmed.is_empty() {
    return (None, None);
  }
  let (name_part, size_part) = match trimmed.rsplit_once(' ') {
    Some((head, tail)) => match tail.parse::<f64>() {
      Ok(sz) if sz.is_finite() && (6.0..=48.0).contains(&sz) => (
        head.trim(),
        Some(
          sz.round()
            .clamp(f64::from(MIN_TERMINAL_FONT_SIZE_PX), f64::from(MAX_TERMINAL_FONT_SIZE_PX))
            as u8,
        ),
      ),
      _ => (trimmed, None),
    },
    None => (trimmed, None),
  };
  let name = (!name_part.is_empty()).then_some(name_part);
  (name, size_part)
}

/// Parse an iTerm2 font string like `"JetBrainsMonoNFM-Regular 13"` or `"MonacoNF 18"`
/// into `(font_family, font_size_px)`.
pub fn parse_iterm_font_spec(raw: &str) -> (Option<String>, Option<u8>) {
  let (name_opt, size_part) = split_iterm_font_spec(raw);
  let family = name_opt
    .map(normalize_macos_postscript_font)
    .map(|n| sanitize_font_name(&n))
    .filter(|s| !s.is_empty());
  (family, size_part)
}

/// Map common macOS PostScript font names stored in iTerm2 plists to CSS-friendly font families.
fn normalize_macos_postscript_font(ps_name: &str) -> String {
  let stripped = ps_name
    .trim()
    .trim_end_matches("-Regular")
    .trim_end_matches("-Medium")
    .trim_end_matches("-Book")
    .trim_end_matches("-Roman");

  match stripped {
    "MonacoNFM" | "MonacoNerdFontMono" => "Monaco Nerd Font Mono".to_string(),
    "MonacoNF" | "MonacoNerdFont" => "Monaco Nerd Font".to_string(),
    "JetBrainsMonoNFM" | "JetBrainsMonoNerdFontMono" => "JetBrainsMono Nerd Font Mono".to_string(),
    "JetBrainsMonoNF" | "JetBrainsMonoNerdFont" => "JetBrainsMono Nerd Font".to_string(),
    "MesloLGS-NF" | "MesloLGSNF" | "MesloLGSNerdFont" => "MesloLGS NF".to_string(),
    "FiraCodeNFM" | "FiraCodeNerdFontMono" => "FiraCode Nerd Font Mono".to_string(),
    "FiraCodeNF" | "FiraCodeNerdFont" => "FiraCode Nerd Font".to_string(),
    "HackNFM" | "HackNerdFontMono" => "Hack Nerd Font Mono".to_string(),
    "HackNF" | "HackNerdFont" => "Hack Nerd Font".to_string(),
    "CaskaydiaCoveNFM" | "CaskaydiaCoveNerdFontMono" => "CaskaydiaCove Nerd Font Mono".to_string(),
    "CaskaydiaCoveNF" | "CaskaydiaCoveNerdFont" => "CaskaydiaCove Nerd Font".to_string(),
    "SFMono" => "SF Mono".to_string(),
    other => {
      if let Some(base) = other.strip_suffix("NFM")
        && !base.is_empty()
        && !base.ends_with(' ')
      {
        format!("{base} Nerd Font Mono")
      } else if let Some(base) = other.strip_suffix("NF")
        && !base.is_empty()
        && !base.ends_with(' ')
      {
        format!("{base} Nerd Font")
      } else {
        other
          .replace("NerdFontMono", " Nerd Font Mono")
          .replace("NerdFont", " Nerd Font")
      }
    }
  }
}

// ============================================================================
// Pure-Rust XML Plist Parser (for `.itermcolors` & `com.googlecode.iterm2.plist`)
// ============================================================================

#[derive(Debug, Clone)]
enum PlistValue {
  Dict(BTreeMap<String, PlistValue>),
  Array(Vec<PlistValue>),
  Str(String),
  Real(f64),
  Int(i64),
  Ignored,
}

impl PlistValue {
  fn as_dict(&self) -> Option<&BTreeMap<String, PlistValue>> {
    match self {
      Self::Dict(map) => Some(map),
      _ => None,
    }
  }

  fn as_array(&self) -> Option<&[PlistValue]> {
    match self {
      Self::Array(items) => Some(items),
      _ => None,
    }
  }

  fn as_str(&self) -> Option<&str> {
    match self {
      Self::Str(s) => Some(s.as_str()),
      _ => None,
    }
  }

  fn as_f64(&self) -> Option<f64> {
    match self {
      Self::Real(v) => Some(*v),
      Self::Int(v) => Some(*v as f64),
      Self::Str(s) => s.trim().parse::<f64>().ok(),
      _ => None,
    }
  }
}

struct XmlPlistParser<'a> {
  src: &'a str,
  pos: usize,
}

const MAX_PLIST_DEPTH: usize = 32;

impl<'a> XmlPlistParser<'a> {
  fn new(src: &'a str) -> Self {
    Self { src, pos: 0 }
  }

  fn rest(&self) -> &'a str {
    self.src.get(self.pos..).unwrap_or("")
  }

  fn skip_ws_and_prolog(&mut self) {
    loop {
      let rest = self.rest();
      let trimmed = rest.trim_start();
      self.pos = self.src.len() - trimmed.len();
      let r = self.rest();
      if r.starts_with("<?") {
        if let Some(end) = r.find("?>") {
          self.pos += end + 2;
          continue;
        }
        self.pos = self.src.len();
        return;
      }
      if r.starts_with("<!--") {
        if let Some(end) = r.find("-->") {
          self.pos += end + 3;
          continue;
        }
        self.pos = self.src.len();
        return;
      }
      if r.starts_with("<!") {
        if let Some(end) = r.find('>') {
          self.pos += end + 1;
          continue;
        }
        self.pos = self.src.len();
        return;
      }
      break;
    }
  }

  fn read_tag(&mut self) -> Option<(String, bool, bool)> {
    self.skip_ws_and_prolog();
    let r = self.rest();
    if !r.starts_with('<') {
      return None;
    }
    let close = r.find('>')?;
    let inside = r[1..close].trim();
    self.pos += close + 1;
    if let Some(name_part) = inside.strip_prefix('/') {
      let name = name_part.split_whitespace().next().unwrap_or("").to_string();
      return Some((name, true, false));
    }
    let self_closing = inside.ends_with('/');
    let trimmed = inside.trim_end_matches('/').trim();
    let name = trimmed.split_whitespace().next().unwrap_or("").to_string();
    Some((name, false, self_closing))
  }

  fn read_text_until_close(&mut self, tag_name: &str) -> Option<String> {
    let close_needle = format!("</{tag_name}>");
    let r = self.rest();
    let end = r.find(&close_needle)?;
    let raw = &r[..end];
    self.pos += end + close_needle.len();
    Some(decode_xml_entities(raw))
  }

  fn parse_root(&mut self) -> Result<PlistValue, String> {
    while let Some((name, is_close, self_closing)) = self.read_tag() {
      if is_close {
        continue;
      }
      if name == "plist" {
        if self_closing {
          return Err("Empty plist document".to_string());
        }
        return self.parse_next_value(0);
      }
      if name == "dict" {
        return self.parse_dict_body(self_closing, 0);
      }
    }
    Err("No <plist> or <dict> root found in XML".to_string())
  }

  fn parse_next_value(&mut self, depth: usize) -> Result<PlistValue, String> {
    if depth > MAX_PLIST_DEPTH {
      return Err("Plist nesting limit exceeded".to_string());
    }
    let (name, is_close, self_closing) = self
      .read_tag()
      .ok_or_else(|| "Unexpected end of plist".to_string())?;
    if is_close {
      return Err(format!("Unexpected closing tag </{name}>"));
    }
    self.parse_value_for_tag(&name, self_closing, depth)
  }

  fn parse_value_for_tag(
    &mut self,
    name: &str,
    self_closing: bool,
    depth: usize,
  ) -> Result<PlistValue, String> {
    match name {
      "dict" => self.parse_dict_body(self_closing, depth + 1),
      "array" => self.parse_array_body(self_closing, depth + 1),
      "string" => {
        if self_closing {
          Ok(PlistValue::Str(String::new()))
        } else {
          Ok(PlistValue::Str(
            self
              .read_text_until_close("string")
              .ok_or_else(|| "Unterminated <string>".to_string())?,
          ))
        }
      }
      "real" => {
        let text = if self_closing {
          String::new()
        } else {
          self
            .read_text_until_close("real")
            .ok_or_else(|| "Unterminated <real>".to_string())?
        };
        let v = text
          .trim()
          .parse::<f64>()
          .map_err(|_| format!("Invalid <real> value: {text}"))?;
        Ok(PlistValue::Real(v))
      }
      "integer" => {
        let text = if self_closing {
          String::new()
        } else {
          self
            .read_text_until_close("integer")
            .ok_or_else(|| "Unterminated <integer>".to_string())?
        };
        let v = text.trim().parse::<i64>().unwrap_or(0);
        Ok(PlistValue::Int(v))
      }
      "true" | "false" => Ok(PlistValue::Ignored),
      "data" | "date" => {
        if !self_closing {
          let _ = self.read_text_until_close(name);
        }
        Ok(PlistValue::Ignored)
      }
      other => {
        if !self_closing {
          let _ = self.read_text_until_close(other);
        }
        Ok(PlistValue::Ignored)
      }
    }
  }

  fn parse_dict_body(&mut self, self_closing: bool, depth: usize) -> Result<PlistValue, String> {
    if depth > MAX_PLIST_DEPTH {
      return Err("Plist dict nesting limit exceeded".to_string());
    }
    let mut map = BTreeMap::new();
    if self_closing {
      return Ok(PlistValue::Dict(map));
    }
    while let Some((name, is_close, sc)) = self.read_tag() {
      if is_close && name == "dict" {
        return Ok(PlistValue::Dict(map));
      }
      if !is_close && name == "key" {
        let key = if sc {
          String::new()
        } else {
          self
            .read_text_until_close("key")
            .ok_or_else(|| "Unterminated <key>".to_string())?
        };
        let val = self.parse_next_value(depth + 1)?;
        map.insert(key, val);
      }
    }
    Err("Unterminated <dict>".to_string())
  }

  fn parse_array_body(&mut self, self_closing: bool, depth: usize) -> Result<PlistValue, String> {
    if depth > MAX_PLIST_DEPTH {
      return Err("Plist array nesting limit exceeded".to_string());
    }
    let mut items = Vec::new();
    if self_closing {
      return Ok(PlistValue::Array(items));
    }
    while let Some((name, is_close, sc)) = self.read_tag() {
      if is_close && name == "array" {
        return Ok(PlistValue::Array(items));
      }
      if !is_close {
        items.push(self.parse_value_for_tag(&name, sc, depth + 1)?);
      }
    }
    Err("Unterminated <array>".to_string())
  }
}

fn decode_xml_entities(raw: &str) -> String {
  if !raw.contains('&') {
    return raw.to_string();
  }
  raw
    .replace("&amp;", "&")
    .replace("&lt;", "<")
    .replace("&gt;", ">")
    .replace("&quot;", "\"")
    .replace("&apos;", "'")
}

fn extract_iterm_color(dict: &BTreeMap<String, PlistValue>, key: &str) -> Option<String> {
  let color = dict.get(key)?.as_dict()?;
  let r = color.get("Red Component")?.as_f64()?;
  let g = color.get("Green Component")?.as_f64()?;
  let b = color.get("Blue Component")?.as_f64()?;
  if !r.is_finite() || !g.is_finite() || !b.is_finite() {
    return None;
  }
  let to_u8 = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
  Some(format!("#{:02x}{:02x}{:02x}", to_u8(r), to_u8(g), to_u8(b)))
}

fn palette_from_iterm_dict(dict: &BTreeMap<String, PlistValue>) -> Option<TerminalPalette> {
  let base = TerminalPalette::github_dark();
  let mut matched = 0usize;

  let mut pick = |key: &str, fallback: &str| {
    if let Some(hex) = extract_iterm_color(dict, key) {
      matched += 1;
      hex
    } else {
      fallback.to_string()
    }
  };

  let bg = pick("Background Color", &base.bg);
  let fg = pick("Foreground Color", &base.fg);
  let cursor = pick("Cursor Color", &base.cursor);
  let cursor_text = pick("Cursor Text Color", &bg);
  let selection = pick("Selection Color", &base.selection);

  let mut ansi = base.ansi.clone();
  for (i, slot) in ansi.iter_mut().enumerate() {
    let key = format!("Ansi {i} Color");
    if let Some(hex) = extract_iterm_color(dict, &key) {
      matched += 1;
      *slot = hex;
    }
  }

  // Require at least 2 color keys so arbitrary non-color plists are cleanly rejected.
  if matched < 2 {
    return None;
  }
  Some(
    TerminalPalette {
      bg,
      fg,
      cursor,
      cursor_text,
      selection,
      ansi,
    }
    .sanitized(),
  )
}

/// Parse a standalone `.itermcolors` XML plist into an `ImportedTerminalTheme`.
pub fn parse_itermcolors_xml(
  xml: &str,
  fallback_name: &str,
) -> Result<ImportedTerminalTheme, String> {
  let mut parser = XmlPlistParser::new(xml);
  let root = parser.parse_root()?;
  let dict = root
    .as_dict()
    .ok_or_else(|| "Expected root <dict> in .itermcolors XML".to_string())?;
  let palette = palette_from_iterm_dict(dict)
    .ok_or_else(|| "No valid iTerm2 color entries found in XML".to_string())?;
  let name = if fallback_name.trim().is_empty() {
    "Imported".to_string()
  } else {
    fallback_name.trim().to_string()
  };
  Ok(ImportedTerminalTheme {
    source: "iTerm2".to_string(),
    name,
    is_default: false,
    palette,
    font_family: None,
    font_size_px: None,
    line_height_pct: None,
  })
}

/// Parse an XML1-converted `com.googlecode.iterm2.plist`, returning all profiles (default first)
/// and any saved `Custom Color Presets`.
pub fn parse_iterm2_plist_xml(xml: &str) -> Result<Vec<ImportedTerminalTheme>, String> {
  parse_iterm2_plist_xml_with_fonts(xml, &BTreeMap::new())
}

fn parse_iterm2_plist_xml_with_fonts(
  xml: &str,
  coretext_families: &BTreeMap<String, String>,
) -> Result<Vec<ImportedTerminalTheme>, String> {
  let mut parser = XmlPlistParser::new(xml);
  let root = parser.parse_root()?;
  let dict = root
    .as_dict()
    .ok_or_else(|| "Expected root <dict> in iTerm2 plist".to_string())?;

  let default_guid = dict
    .get("Default Bookmark Guid")
    .and_then(PlistValue::as_str)
    .map(str::to_string);

  let mut out = Vec::new();
  if let Some(bookmarks) = dict.get("New Bookmarks").and_then(PlistValue::as_array) {
    for item in bookmarks {
      let Some(bm) = item.as_dict() else {
        continue;
      };
      let Some(palette) = palette_from_iterm_dict(bm) else {
        continue;
      };
      let name = bm
        .get("Name")
        .and_then(PlistValue::as_str)
        .unwrap_or("Default")
        .trim()
        .to_string();
      let guid = bm.get("Guid").and_then(PlistValue::as_str);
      let is_default = default_guid
        .as_deref()
        .is_some_and(|dg| guid == Some(dg));
      let (raw_ps, font_size_px) = bm
        .get("Normal Font")
        .and_then(PlistValue::as_str)
        .map(split_iterm_font_spec)
        .unwrap_or((None, None));
      let font_family = raw_ps.and_then(|ps| {
        let resolved = coretext_families
          .get(ps)
          .cloned()
          .unwrap_or_else(|| normalize_macos_postscript_font(ps));
        let clean = sanitize_font_name(&resolved);
        (!clean.is_empty()).then_some(clean)
      });
      let line_height_pct = bm
        .get("Vertical Spacing")
        .and_then(PlistValue::as_f64)
        .filter(|v| v.is_finite() && (0.7..=2.0).contains(v))
        .map(|vs| {
          (vs * 125.0).round().clamp(
            f64::from(MIN_TERMINAL_LINE_HEIGHT_PCT),
            f64::from(MAX_TERMINAL_LINE_HEIGHT_PCT),
          ) as u8
        });
      out.push(ImportedTerminalTheme {
        source: "iTerm2".to_string(),
        name: if name.is_empty() {
          "Default".to_string()
        } else {
          name
        },
        is_default,
        palette,
        font_family,
        font_size_px,
        line_height_pct,
      });
    }
  }

  if let Some(presets) = dict
    .get("Custom Color Presets")
    .and_then(PlistValue::as_dict)
  {
    for (preset_name, val) in presets {
      if let Some(pdict) = val.as_dict()
        && let Some(palette) = palette_from_iterm_dict(pdict)
      {
        out.push(ImportedTerminalTheme {
          source: "iTerm2 Preset".to_string(),
          name: preset_name.clone(),
          is_default: false,
          palette,
          font_family: None,
          font_size_px: None,
          line_height_pct: None,
        });
      }
    }
  }

  // Sort default bookmark first, preserving remaining order.
  out.sort_by_key(|t| (!t.is_default, t.source != "iTerm2"));
  Ok(out)
}

#[cfg(all(feature = "desktop", target_os = "macos"))]
fn collect_iterm2_postscript_fonts(xml: &str) -> Vec<String> {
  let mut parser = XmlPlistParser::new(xml);
  let Ok(root) = parser.parse_root() else {
    return Vec::new();
  };
  let Some(dict) = root.as_dict() else {
    return Vec::new();
  };
  let Some(bookmarks) = dict.get("New Bookmarks").and_then(PlistValue::as_array) else {
    return Vec::new();
  };
  let mut unique = Vec::new();
  for item in bookmarks {
    if let Some(bm) = item.as_dict()
      && let Some(spec) = bm.get("Normal Font").and_then(PlistValue::as_str)
      && let (Some(ps), _) = split_iterm_font_spec(spec)
      && !unique.iter().any(|existing: &String| existing == ps)
    {
      unique.push(ps.to_string());
    }
  }
  unique
}

#[cfg(all(feature = "desktop", target_os = "macos"))]
fn resolve_macos_postscript_font_families(ps_names: &[String]) -> BTreeMap<String, String> {
  use std::process::Command;

  if ps_names.is_empty() {
    return BTreeMap::new();
  }
  const FONT_JXA: &str = r#"
ObjC.import("AppKit");
function run(argv) {
  var out = {};
  for (var i = 0; i < argv.length; i++) {
    var ps = argv[i];
    if (!ps) continue;
    var f = $.NSFont.fontWithNameSize(ps, 14);
    if (f && !f.isNil()) {
      var fam = ObjC.unwrap(f.familyName);
      if (fam) out[ps] = fam;
    }
  }
  return JSON.stringify(out);
}
"#;
  let Ok(output) = Command::new("/usr/bin/osascript")
    .args(["-l", "JavaScript", "-e", FONT_JXA, "--"])
    .args(ps_names)
    .output()
  else {
    return BTreeMap::new();
  };
  if !output.status.success() {
    return BTreeMap::new();
  }
  let Ok(json) = String::from_utf8(output.stdout) else {
    return BTreeMap::new();
  };
  serde_json::from_str::<BTreeMap<String, String>>(&json).unwrap_or_default()
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawTerminalAppProfile {
  name: String,
  #[serde(default)]
  is_default: bool,
  #[serde(default)]
  bg: Option<String>,
  #[serde(default)]
  fg: Option<String>,
  #[serde(default)]
  cursor: Option<String>,
  #[serde(default)]
  selection: Option<String>,
  #[serde(default)]
  ansi: Vec<Option<String>>,
  #[serde(default)]
  font_family: Option<String>,
  #[serde(default)]
  font_size: Option<f64>,
}

/// Parse the JSON payload emitted by the macOS Terminal.app `NSKeyedUnarchiver` JXA bridge.
pub fn parse_terminal_app_json(json: &str) -> Result<Vec<ImportedTerminalTheme>, String> {
  let raw_list: Vec<RawTerminalAppProfile> =
    serde_json::from_str(json).map_err(|err| format!("Invalid Terminal.app JSON: {err}"))?;
  let base = TerminalPalette::github_dark();
  let mut out = Vec::new();
  for item in raw_list {
    let has_any = item.bg.is_some()
      || item.fg.is_some()
      || item.ansi.iter().any(Option::is_some);
    if !has_any {
      continue;
    }
    let bg = item
      .bg
      .as_deref()
      .map(|s| sanitize_hex_color(s, &base.bg))
      .unwrap_or_else(|| base.bg.clone());
    let fg = item
      .fg
      .as_deref()
      .map(|s| sanitize_hex_color(s, &base.fg))
      .unwrap_or_else(|| base.fg.clone());
    let cursor = item
      .cursor
      .as_deref()
      .map(|s| sanitize_hex_color(s, &fg))
      .unwrap_or_else(|| fg.clone());
    let selection = item
      .selection
      .as_deref()
      .map(|s| sanitize_hex_color(s, &base.selection))
      .unwrap_or_else(|| base.selection.clone());
    let ansi = std::array::from_fn(|i| {
      item
        .ansi
        .get(i)
        .and_then(|opt| opt.as_deref())
        .map(|s| sanitize_hex_color(s, &base.ansi[i]))
        .unwrap_or_else(|| base.ansi[i].clone())
    });
    let font_family = item
      .font_family
      .as_deref()
      .map(sanitize_font_name)
      .filter(|s| !s.is_empty());
    let font_size_px = item
      .font_size
      .filter(|v| v.is_finite() && (6.0..=48.0).contains(v))
      .map(|v| {
        v.round().clamp(
          f64::from(MIN_TERMINAL_FONT_SIZE_PX),
          f64::from(MAX_TERMINAL_FONT_SIZE_PX),
        ) as u8
      });
    out.push(ImportedTerminalTheme {
      source: "Terminal.app".to_string(),
      name: item.name,
      is_default: item.is_default,
      palette: TerminalPalette {
        bg: bg.clone(),
        fg,
        cursor,
        cursor_text: bg,
        selection,
        ansi,
      }
      .sanitized(),
      font_family,
      font_size_px,
      line_height_pct: None,
    });
  }
  out.sort_by_key(|t| !t.is_default);
  Ok(out)
}

/// Whether live macOS local terminal profile detection (iTerm2 & Terminal.app) is available.
pub const fn can_detect_macos_terminal_themes() -> bool {
  cfg!(all(feature = "desktop", target_os = "macos"))
}

/// Read locally configured iTerm2 and macOS Terminal.app color themes & fonts on macOS Desktop.
#[cfg(all(feature = "desktop", target_os = "macos"))]
pub fn detect_macos_terminal_themes() -> Vec<ImportedTerminalTheme> {
  use std::path::PathBuf;
  use std::process::Command;

  let mut results = Vec::new();
  let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
    return results;
  };
  let prefs = home.join("Library/Preferences");

  // 1. iTerm2 (`com.googlecode.iterm2.plist`) converted to XML1 via Apple's built-in `plutil`,
  //    resolving PostScript font names (e.g. `MonacoNF`) via CoreText `NSFont.familyName`.
  let iterm_plist = prefs.join("com.googlecode.iterm2.plist");
  if iterm_plist.is_file()
    && let Ok(output) = Command::new("/usr/bin/plutil")
      .args(["-convert", "xml1", "-o", "-"])
      .arg(&iterm_plist)
      .output()
    && output.status.success()
    && let Ok(xml) = String::from_utf8(output.stdout)
  {
    let ps_fonts = collect_iterm2_postscript_fonts(&xml);
    let resolved = resolve_macos_postscript_font_families(&ps_fonts);
    if let Ok(mut parsed) = parse_iterm2_plist_xml_with_fonts(&xml, &resolved) {
      results.append(&mut parsed);
    }
  }

  // 2. macOS Terminal.app (`com.apple.Terminal.plist`) decoded via AppKit `NSKeyedUnarchiver`.
  let terminal_plist = prefs.join("com.apple.Terminal.plist");
  if terminal_plist.is_file() {
    const JXA_SCRIPT: &str = r##"
ObjC.import("Foundation");
ObjC.import("AppKit");
function run(argv) {
  var path = argv[0];
  var data = $.NSData.dataWithContentsOfFile(path);
  if (!data || data.isNil()) return "[]";
  var plist = $.NSPropertyListSerialization.propertyListWithDataOptionsFormatError(data, 0, null, null);
  if (!plist || plist.isNil()) return "[]";
  var defObj = plist.objectForKey("Default Window Settings");
  var defName = (defObj && !defObj.isNil()) ? ObjC.unwrap(defObj) : "";
  var settings = plist.objectForKey("Window Settings");
  if (!settings || settings.isNil()) return "[]";
  var keys = settings.allKeys;
  var ansiKeys = [
    "ANSIBlackColor", "ANSIRedColor", "ANSIGreenColor", "ANSIYellowColor",
    "ANSIBlueColor", "ANSIMagentaColor", "ANSICyanColor", "ANSIWhiteColor",
    "ANSIBrightBlackColor", "ANSIBrightRedColor", "ANSIBrightGreenColor", "ANSIBrightYellowColor",
    "ANSIBrightBlueColor", "ANSIBrightMagentaColor", "ANSIBrightCyanColor", "ANSIBrightWhiteColor"
  ];
  function hexByte(v) {
    var n = Math.max(0, Math.min(255, Math.round(v * 255)));
    return (n < 16 ? "0" : "") + n.toString(16);
  }
  function decodeColor(dict, key) {
    var raw = dict.objectForKey(key);
    if (!raw || raw.isNil()) return null;
    try {
      var obj = $.NSKeyedUnarchiver.unarchivedObjectOfClassFromDataError($.NSColor, raw, null);
      if (!obj || obj.isNil()) obj = $.NSKeyedUnarchiver.unarchiveObjectWithData(raw);
      if (!obj || obj.isNil()) return null;
      var srgb = obj.colorUsingColorSpace($.NSColorSpace.sRGBColorSpace);
      if (!srgb || srgb.isNil()) return null;
      return "#" + hexByte(srgb.redComponent) + hexByte(srgb.greenComponent) + hexByte(srgb.blueComponent);
    } catch (e) { return null; }
  }
  function decodeFont(dict) {
    var raw = dict.objectForKey("Font");
    if (!raw || raw.isNil()) return { family: null, size: null };
    try {
      var f = $.NSKeyedUnarchiver.unarchivedObjectOfClassFromDataError($.NSFont, raw, null);
      if (!f || f.isNil()) f = $.NSKeyedUnarchiver.unarchiveObjectWithData(raw);
      if (!f || f.isNil()) return { family: null, size: null };
      return { family: ObjC.unwrap(f.familyName), size: f.pointSize };
    } catch (e) { return { family: null, size: null }; }
  }
  var out = [];
  for (var i = 0; i < keys.count; i++) {
    var name = ObjC.unwrap(keys.objectAtIndex(i));
    var prof = settings.objectForKey(name);
    if (!prof || prof.isNil()) continue;
    var font = decodeFont(prof);
    var ansi = [];
    for (var j = 0; j < ansiKeys.length; j++) ansi.push(decodeColor(prof, ansiKeys[j]));
    out.push({
      name: name,
      isDefault: name === defName,
      bg: decodeColor(prof, "BackgroundColor"),
      fg: decodeColor(prof, "TextColor"),
      cursor: decodeColor(prof, "CursorColor"),
      selection: decodeColor(prof, "SelectionColor"),
      ansi: ansi,
      fontFamily: font.family,
      fontSize: font.size
    });
  }
  return JSON.stringify(out);
}
"##;
    if let Ok(output) = Command::new("/usr/bin/osascript")
      .args(["-l", "JavaScript", "-e", JXA_SCRIPT, "--"])
      .arg(&terminal_plist)
      .output()
      && output.status.success()
      && let Ok(json) = String::from_utf8(output.stdout)
      && let Ok(mut parsed) = parse_terminal_app_json(&json)
    {
      results.append(&mut parsed);
    }
  }

  // Keep active Default profiles (iTerm2 first, then Terminal.app) at the top.
  results.sort_by_key(|t| {
    let source_rank = match t.source.as_str() {
      "iTerm2" => 0,
      "Terminal.app" => 1,
      _ => 2,
    };
    (!t.is_default, source_rank)
  });
  results
}

#[cfg(not(all(feature = "desktop", target_os = "macos")))]
pub fn detect_macos_terminal_themes() -> Vec<ImportedTerminalTheme> {
  Vec::new()
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn parses_itermcolors_xml_palette_accurately() {
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Background Color</key>
  <dict>
    <key>Blue Component</key><real>0.1803921569</real>
    <key>Green Component</key><real>0.1176470588</real>
    <key>Red Component</key><real>0.1176470588</real>
  </dict>
  <key>Foreground Color</key>
  <dict>
    <key>Red Component</key><real>0.8039215686</real>
    <key>Green Component</key><real>0.8392156863</real>
    <key>Blue Component</key><real>0.9568627451</real>
  </dict>
  <key>Ansi 1 Color</key>
  <dict>
    <key>Red Component</key><real>0.9529411765</real>
    <key>Green Component</key><real>0.5450980392</real>
    <key>Blue Component</key><real>0.6588235294</real>
  </dict>
</dict>
</plist>"#;

    let imported = parse_itermcolors_xml(xml, "Catppuccin Test").expect("parse itermcolors");
    assert_eq!(imported.source, "iTerm2");
    assert_eq!(imported.name, "Catppuccin Test");
    assert_eq!(imported.palette.bg, "#1e1e2e");
    assert_eq!(imported.palette.fg, "#cdd6f4");
    assert_eq!(imported.palette.ansi16(1), "#f38ba8");
  }

  #[test]
  fn parses_iterm2_plist_bookmarks_default_and_font() {
    let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
  <key>Default Bookmark Guid</key>
  <string>GUID-STARSHIP</string>
  <key>New Bookmarks</key>
  <array>
    <dict>
      <key>Guid</key><string>GUID-OTHER</string>
      <key>Name</key><string>Plain</string>
      <key>Background Color</key>
      <dict><key>Red Component</key><real>0.0</real><key>Green Component</key><real>0.0</real><key>Blue Component</key><real>0.0</real></dict>
      <key>Foreground Color</key>
      <dict><key>Red Component</key><real>1.0</real><key>Green Component</key><real>1.0</real><key>Blue Component</key><real>1.0</real></dict>
    </dict>
    <dict>
      <key>Guid</key><string>GUID-STARSHIP</string>
      <key>Name</key><string>Starship &amp; Zsh</string>
      <key>Normal Font</key><string>JetBrainsMonoNFM-Regular 14</string>
      <key>BinaryBlob</key><data>AAAA</data>
      <key>Background Color</key>
      <dict><key>Red Component</key><real>0.10196</real><key>Green Component</key><real>0.10588</real><key>Blue Component</key><real>0.14902</real></dict>
      <key>Foreground Color</key>
      <dict><key>Red Component</key><real>0.75294</real><key>Green Component</key><real>0.79216</real><key>Blue Component</key><real>0.96078</real></dict>
    </dict>
  </array>
</dict>
</plist>"#;

    let themes = parse_iterm2_plist_xml(xml).expect("parse iterm2 plist");
    assert_eq!(themes.len(), 2);
    assert!(themes[0].is_default);
    assert_eq!(themes[0].name, "Starship & Zsh");
    assert_eq!(themes[0].palette.bg, "#1a1b26");
    assert_eq!(themes[0].palette.fg, "#c0caf5");
    assert_eq!(
      themes[0].font_family.as_deref(),
      Some("JetBrainsMono Nerd Font Mono")
    );
    assert_eq!(themes[0].font_size_px, Some(14));
  }

  #[test]
  fn parses_macos_terminal_app_json_and_sorts_default_first() {
    let json = r##"[
      {"name":"Basic","isDefault":false,"bg":"#ffffff","fg":"#000000","ansi":["#000","#f00"]},
      {"name":"Pro","isDefault":true,"bg":"#000000","fg":"#f2f2f2","fontFamily":"MesloLGS NF","fontSize":13.0,"ansi":["#000000","#990000"]}
    ]"##;
    let parsed = parse_terminal_app_json(json).expect("parse terminal app json");
    assert_eq!(parsed.len(), 2);
    assert!(parsed[0].is_default);
    assert_eq!(parsed[0].name, "Pro");
    assert_eq!(parsed[0].palette.bg, "#000000");
    assert_eq!(parsed[0].palette.ansi16(1), "#990000");
    assert_eq!(parsed[0].font_family.as_deref(), Some("MesloLGS NF"));
    assert_eq!(parsed[0].font_size_px, Some(13));
    assert_eq!(parsed[1].palette.ansi16(1), "#ff0000");
  }

  #[test]
  fn sanitizes_appearance_and_builds_safe_css_and_osc_rgb() {
    let mut app = TerminalAppearance {
      theme_id: "tokyo-night".to_string(),
      font_family: "MesloLGS NF; background:url(evil)".to_string(),
      font_size_px: 99,
      line_height_pct: 50,
      ..TerminalAppearance::default()
    }
    .sanitized();

    assert_eq!(app.font_size_px, MAX_TERMINAL_FONT_SIZE_PX);
    assert_eq!(app.line_height_pct, MIN_TERMINAL_LINE_HEIGHT_PCT);
    assert!(!app.font_family.contains(';'));
    let css = app.canvas_style_css();
    assert!(css.contains("background-color:#1a1b26;"));
    assert!(css.contains("color:#c0caf5;"));
    assert!(css.contains("Monaco Nerd Font"));
    assert!(css.contains("JetBrainsMono Nerd Font"));
    assert!(css.contains("-webkit-font-smoothing:antialiased;"));
    assert_eq!(TerminalPalette::osc_rgb_spec("#1a1b26"), "rgb:1a1a/1b1b/2626");

    let custom = ImportedTerminalTheme {
      source: "iTerm2".to_string(),
      name: "MyTheme".to_string(),
      is_default: true,
      palette: TerminalPalette::dracula(),
      font_family: Some("FiraCode Nerd Font".to_string()),
      font_size_px: Some(18),
      line_height_pct: Some(125),
    };
    app.apply_imported(&custom);
    assert_eq!(app.theme_id, CUSTOM_TERMINAL_THEME_ID);
    assert_eq!(app.effective_palette().bg, "#282a36");
    assert_eq!(app.font_family, "FiraCode Nerd Font");
    assert_eq!(app.font_size_px, 18);
    assert_eq!(app.line_height_pct, 125);
    assert!(app.user_configured);
    assert!(!app.needs_macos_auto_sync());
  }

  #[test]
  fn maps_monaconf_and_generic_nf_postscript_fonts_and_auto_sync_gate() {
    assert_eq!(
      parse_iterm_font_spec("MonacoNF 18"),
      (Some("Monaco Nerd Font".to_string()), Some(18))
    );
    assert_eq!(
      parse_iterm_font_spec("IosevkaTermNFM-Regular 15"),
      (Some("IosevkaTerm Nerd Font Mono".to_string()), Some(15))
    );
    assert!(TerminalAppearance::default().needs_macos_auto_sync());
    let manual = TerminalAppearance {
      user_configured: true,
      ..TerminalAppearance::default()
    };
    assert!(!manual.needs_macos_auto_sync());
  }
}
