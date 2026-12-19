//! Pure-Rust lightweight syntax highlighter, RFC 4180 CSV/TSV table parser,
//! HTML sandbox sanitizer, and bounded PDF preview validator with zero
//! `innerHTML`/`eval` and minimal WASM footprint.

/// Hard PDF preview size ceiling (10 MiB) to protect WebView / browser WASM memory.
pub const MAX_PDF_PREVIEW_BYTES: usize = 10 * 1024 * 1024;

/// Hard HTML preview size ceiling (2 MiB) to protect sandboxed iframe `srcdoc` rendering.
pub const MAX_HTML_PREVIEW_BYTES: usize = 2 * 1024 * 1024;

/// Hard spreadsheet preview size ceiling (10 MiB) to protect desktop WebView and browser WASM memory.
pub const MAX_SPREADSHEET_PREVIEW_BYTES: usize = 10 * 1024 * 1024;
/// Maximum rows rendered per spreadsheet sheet to keep DOM rendering responsive.
pub const MAX_SPREADSHEET_PREVIEW_ROWS: usize = 300;
/// Maximum columns rendered per spreadsheet sheet to keep horizontal scrolling manageable.
pub const MAX_SPREADSHEET_PREVIEW_COLS: usize = 64;

/// Maximum highlighted lines before gracefully falling back to plain text per line.
const MAX_HIGHLIGHT_LINES: usize = 4000;
/// Maximum line length (bytes) to tokenize before falling back to plain text.
const MAX_HIGHLIGHT_LINE_BYTES: usize = 4096;

/// Supported syntax highlighting languages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyntaxLang {
  Rust,
  JsTs,
  Python,
  Go,
  Cpp,
  Java,
  Html,
  Css,
  Markdown,
  Json,
  Yaml,
  Toml,
  Bash,
  Diff,
  Sql,
  Plain,
}

impl SyntaxLang {
  /// Normalize a Markdown fence language tag or file extension.
  pub fn parse(raw: &str) -> Self {
    match raw.trim().to_ascii_lowercase().as_str() {
      "rs" | "rust" => Self::Rust,
      "ts" | "tsx" | "mts" | "cts" | "typescript" | "js" | "jsx" | "mjs" | "cjs" | "javascript" => {
        Self::JsTs
      }
      "py" | "python" | "pyi" => Self::Python,
      "go" | "golang" => Self::Go,
      "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hh" | "hxx" | "c++" => Self::Cpp,
      "java" | "kt" | "kts" | "kotlin" => Self::Java,
      "html" | "htm" | "xml" | "svg" => Self::Html,
      "css" | "scss" | "less" => Self::Css,
      "md" | "markdown" | "mdx" | "mkd" => Self::Markdown,
      "json" | "jsonc" | "webmanifest" => Self::Json,
      "yml" | "yaml" => Self::Yaml,
      "toml" => Self::Toml,
      "sh" | "bash" | "zsh" | "shell" | "fish" => Self::Bash,
      "diff" | "patch" => Self::Diff,
      "sql" | "psql" | "sqlite" => Self::Sql,
      _ => Self::Plain,
    }
  }

  /// Infer a syntax language from a workspace file path.
  pub fn from_path(path: &str) -> Self {
    if is_markdown_path(path) {
      return Self::Markdown;
    }
    let file_name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let lower_name = file_name.to_ascii_lowercase();
    if lower_name == "dockerfile" || lower_name == "makefile" || lower_name.ends_with(".env") {
      return Self::Bash;
    }
    match lower_name.rsplit_once('.') {
      Some((_, ext)) => Self::parse(ext),
      None => Self::Plain,
    }
  }

  pub const fn label(self) -> &'static str {
    match self {
      Self::Rust => "rust",
      Self::JsTs => "ts/js",
      Self::Python => "python",
      Self::Go => "go",
      Self::Cpp => "c/c++",
      Self::Java => "java",
      Self::Html => "html/xml",
      Self::Css => "css",
      Self::Markdown => "markdown",
      Self::Json => "json",
      Self::Yaml => "yaml",
      Self::Toml => "toml",
      Self::Bash => "bash",
      Self::Diff => "diff",
      Self::Sql => "sql",
      Self::Plain => "text",
    }
  }
}

/// Semantic token category mapped to dual-theme Tailwind text classes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
  Plain,
  Keyword,
  TypeName,
  String,
  Number,
  Comment,
  Key,
  Attribute,
  Variable,
  DiffAdd,
  DiffDel,
  DiffHunk,
}

impl TokenKind {
  /// Dual-theme Tailwind classes (light & dark) with accessible contrast.
  pub const fn css_class(self) -> &'static str {
    match self {
      Self::Plain => "",
      Self::Keyword => "text-purple-600 dark:text-purple-400 font-medium",
      Self::TypeName => "text-sky-600 dark:text-sky-400",
      Self::String => "text-emerald-600 dark:text-emerald-400",
      Self::Number => "text-amber-600 dark:text-amber-300",
      Self::Comment => "text-muted-foreground italic",
      Self::Key => "text-blue-600 dark:text-blue-400",
      Self::Attribute => "text-amber-600 dark:text-amber-400",
      Self::Variable => "text-cyan-600 dark:text-cyan-400",
      Self::DiffAdd => "text-emerald-600 dark:text-emerald-400",
      Self::DiffDel => "text-rose-600 dark:text-rose-400",
      Self::DiffHunk => "text-sky-600 dark:text-sky-400 font-semibold",
    }
  }
}

/// One colored slice within a highlighted line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HighlightSpan {
  pub kind: TokenKind,
  pub text: String,
}

fn push_span(out: &mut Vec<HighlightSpan>, kind: TokenKind, text: &str) {
  if text.is_empty() {
    return;
  }
  if let Some(last) = out.last_mut()
    && last.kind == kind
  {
    last.text.push_str(text);
    return;
  }
  out.push(HighlightSpan {
    kind,
    text: text.to_string(),
  });
}

/// Highlight `code` into one vector of token spans per physical line.
pub fn highlight_code(lang: SyntaxLang, code: &str) -> Vec<Vec<HighlightSpan>> {
  let mut lines = Vec::new();
  let mut in_block_comment = false;

  for (idx, line) in code.split('\n').enumerate() {
    if lang == SyntaxLang::Plain
      || idx >= MAX_HIGHLIGHT_LINES
      || line.len() > MAX_HIGHLIGHT_LINE_BYTES
    {
      lines.push(vec![HighlightSpan {
        kind: TokenKind::Plain,
        text: line.to_string(),
      }]);
      continue;
    }
    let spans = match lang {
      SyntaxLang::Diff => highlight_diff_line(line),
      SyntaxLang::Json => highlight_json_line(line),
      SyntaxLang::Yaml => highlight_yaml_line(line),
      SyntaxLang::Toml => highlight_toml_line(line),
      SyntaxLang::Bash => highlight_bash_line(line),
      SyntaxLang::Sql => highlight_sql_line(line, &mut in_block_comment),
      SyntaxLang::Html => highlight_html_line(line, &mut in_block_comment),
      SyntaxLang::Css => highlight_css_line(line, &mut in_block_comment),
      SyntaxLang::Markdown => highlight_markdown_line(line),
      SyntaxLang::Rust
      | SyntaxLang::JsTs
      | SyntaxLang::Python
      | SyntaxLang::Go
      | SyntaxLang::Cpp
      | SyntaxLang::Java => highlight_c_like_line(lang, line, &mut in_block_comment),
      SyntaxLang::Plain => vec![HighlightSpan {
        kind: TokenKind::Plain,
        text: line.to_string(),
      }],
    };
    lines.push(spans);
  }
  lines
}

fn highlight_diff_line(line: &str) -> Vec<HighlightSpan> {
  let kind = if line.starts_with("@@") {
    TokenKind::DiffHunk
  } else if line.starts_with("+++") || line.starts_with("---") || line.starts_with("diff ") {
    TokenKind::Keyword
  } else if line.starts_with('+') {
    TokenKind::DiffAdd
  } else if line.starts_with('-') {
    TokenKind::DiffDel
  } else {
    TokenKind::Plain
  };
  vec![HighlightSpan {
    kind,
    text: line.to_string(),
  }]
}

fn highlight_json_line(line: &str) -> Vec<HighlightSpan> {
  let mut out = Vec::new();
  let bytes = line.as_bytes();
  let mut i = 0;

  while i < bytes.len() {
    let b = bytes[i];
    if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
      push_span(&mut out, TokenKind::Comment, &line[i..]);
      break;
    }
    if b == b'"' {
      let start = i;
      i += 1;
      while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
          i += 2;
        } else if bytes[i] == b'"' {
          i += 1;
          break;
        } else {
          i += 1;
        }
      }
      // Look ahead past spaces to see if followed by `:` (JSON object key).
      let mut j = i;
      while j < bytes.len() && bytes[j].is_ascii_whitespace() {
        j += 1;
      }
      let kind = if j < bytes.len() && bytes[j] == b':' {
        TokenKind::Key
      } else {
        TokenKind::String
      };
      push_span(&mut out, kind, &line[start..i]);
      continue;
    }
    if b.is_ascii_digit() || (b == b'-' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit()) {
      let start = i;
      i += 1;
      while i < bytes.len()
        && (bytes[i].is_ascii_digit()
          || matches!(bytes[i], b'.' | b'e' | b'E' | b'+' | b'-'))
      {
        i += 1;
      }
      push_span(&mut out, TokenKind::Number, &line[start..i]);
      continue;
    }
    if b.is_ascii_alphabetic() {
      let start = i;
      while i < bytes.len() && bytes[i].is_ascii_alphanumeric() {
        i += 1;
      }
      let word = &line[start..i];
      let kind = if matches!(word, "true" | "false" | "null") {
        TokenKind::Keyword
      } else {
        TokenKind::Plain
      };
      push_span(&mut out, kind, word);
      continue;
    }
    let ch_len = line[i..].chars().next().map_or(1, char::len_utf8);
    push_span(&mut out, TokenKind::Plain, &line[i..i + ch_len]);
    i += ch_len;
  }
  out
}

fn highlight_yaml_line(line: &str) -> Vec<HighlightSpan> {
  let trimmed = line.trim_start();
  if trimmed.starts_with('#') {
    return vec![HighlightSpan {
      kind: TokenKind::Comment,
      text: line.to_string(),
    }];
  }
  let mut out = Vec::new();
  if let Some(colon_pos) = find_unquoted_colon(line) {
    let (left, right) = line.split_at(colon_pos);
    let indent_len = left.len() - left.trim_start_matches([' ', '-', '\t']).len();
    push_span(&mut out, TokenKind::Plain, &left[..indent_len]);
    push_span(&mut out, TokenKind::Key, &left[indent_len..]);
    push_span(&mut out, TokenKind::Plain, ":");
    highlight_yaml_value(&right[1..], &mut out);
  } else {
    highlight_yaml_value(line, &mut out);
  }
  out
}

fn find_unquoted_colon(line: &str) -> Option<usize> {
  let bytes = line.as_bytes();
  let mut quote: Option<u8> = None;
  for (i, &b) in bytes.iter().enumerate() {
    match quote {
      Some(q) => {
        if b == q {
          quote = None;
        }
      }
      None => {
        if b == b'"' || b == b'\'' {
          quote = Some(b);
        } else if b == b'#' {
          return None;
        } else if b == b':' && (i + 1 == bytes.len() || bytes[i + 1].is_ascii_whitespace()) {
          return Some(i);
        }
      }
    }
  }
  None
}

fn highlight_yaml_value(val: &str, out: &mut Vec<HighlightSpan>) {
  let (body, comment) = split_hash_comment(val);
  let trimmed = body.trim();
  if trimmed.is_empty() {
    push_span(out, TokenKind::Plain, body);
  } else if (trimmed.starts_with('"') && trimmed.ends_with('"'))
    || (trimmed.starts_with('\'') && trimmed.ends_with('\''))
  {
    let lead = body.len() - body.trim_start().len();
    push_span(out, TokenKind::Plain, &body[..lead]);
    push_span(out, TokenKind::String, &body[lead..]);
  } else if matches!(trimmed, "true" | "false" | "null" | "~" | "yes" | "no") {
    let lead = body.len() - body.trim_start().len();
    push_span(out, TokenKind::Plain, &body[..lead]);
    push_span(out, TokenKind::Keyword, &body[lead..]);
  } else if trimmed.parse::<f64>().is_ok() {
    let lead = body.len() - body.trim_start().len();
    push_span(out, TokenKind::Plain, &body[..lead]);
    push_span(out, TokenKind::Number, &body[lead..]);
  } else {
    push_span(out, TokenKind::Plain, body);
  }
  if let Some(c) = comment {
    push_span(out, TokenKind::Comment, c);
  }
}

fn highlight_toml_line(line: &str) -> Vec<HighlightSpan> {
  let trimmed = line.trim_start();
  if trimmed.starts_with('#') {
    return vec![HighlightSpan {
      kind: TokenKind::Comment,
      text: line.to_string(),
    }];
  }
  if trimmed.starts_with('[') {
    let (body, comment) = split_hash_comment(line);
    let mut out = vec![HighlightSpan {
      kind: TokenKind::Attribute,
      text: body.to_string(),
    }];
    if let Some(c) = comment {
      push_span(&mut out, TokenKind::Comment, c);
    }
    return out;
  }
  if let Some(eq) = line.find('=') {
    let (left, right) = line.split_at(eq);
    let mut out = Vec::new();
    push_span(&mut out, TokenKind::Key, left);
    push_span(&mut out, TokenKind::Plain, "=");
    highlight_yaml_value(&right[1..], &mut out);
    return out;
  }
  vec![HighlightSpan {
    kind: TokenKind::Plain,
    text: line.to_string(),
  }]
}

fn split_hash_comment(s: &str) -> (&str, Option<&str>) {
  let bytes = s.as_bytes();
  let mut quote: Option<u8> = None;
  let mut i = 0;
  while i < bytes.len() {
    let b = bytes[i];
    if let Some(q) = quote {
      if b == b'\\' && q == b'"' && i + 1 < bytes.len() {
        i += 2;
        continue;
      }
      if b == q {
        quote = None;
      }
    } else if b == b'"' || b == b'\'' {
      quote = Some(b);
    } else if b == b'#' && (i == 0 || bytes[i - 1].is_ascii_whitespace()) {
      return (&s[..i], Some(&s[i..]));
    }
    i += 1;
  }
  (s, None)
}

fn highlight_bash_line(line: &str) -> Vec<HighlightSpan> {
  const BASH_KEYWORDS: &[&str] = &[
    "if", "then", "else", "elif", "fi", "for", "in", "do", "done", "while", "until", "case",
    "esac", "function", "return", "exit", "export", "local", "readonly", "set", "unset", "echo",
    "printf", "cd", "sudo", "curl", "git", "docker", "cargo", "pnpm", "npm", "node", "ssh",
    "rsync",
  ];
  let mut out = Vec::new();
  let bytes = line.as_bytes();
  let mut i = 0;

  while i < bytes.len() {
    let b = bytes[i];
    if b == b'#' && (i == 0 || bytes[i - 1].is_ascii_whitespace()) {
      push_span(&mut out, TokenKind::Comment, &line[i..]);
      break;
    }
    if b == b'"' || b == b'\'' {
      let start = i;
      let q = b;
      i += 1;
      while i < bytes.len() {
        if q == b'"' && bytes[i] == b'\\' && i + 1 < bytes.len() {
          i += 2;
        } else if bytes[i] == q {
          i += 1;
          break;
        } else {
          i += 1;
        }
      }
      push_span(&mut out, TokenKind::String, &line[start..i]);
      continue;
    }
    if b == b'$' {
      let start = i;
      i += 1;
      if i < bytes.len() && bytes[i] == b'{' {
        while i < bytes.len() && bytes[i] != b'}' {
          i += 1;
        }
        if i < bytes.len() {
          i += 1;
        }
      } else {
        while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
          i += 1;
        }
      }
      push_span(&mut out, TokenKind::Variable, &line[start..i]);
      continue;
    }
    if b.is_ascii_alphabetic() || b == b'_' {
      let start = i;
      while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'_' | b'-')) {
        i += 1;
      }
      let word = &line[start..i];
      let kind = if BASH_KEYWORDS.contains(&word) {
        TokenKind::Keyword
      } else {
        TokenKind::Plain
      };
      push_span(&mut out, kind, word);
      continue;
    }
    let ch_len = line[i..].chars().next().map_or(1, char::len_utf8);
    push_span(&mut out, TokenKind::Plain, &line[i..i + ch_len]);
    i += ch_len;
  }
  out
}

fn highlight_sql_line(line: &str, in_block_comment: &mut bool) -> Vec<HighlightSpan> {
  const SQL_KEYWORDS: &[&str] = &[
    "SELECT", "FROM", "WHERE", "INSERT", "INTO", "VALUES", "UPDATE", "SET", "DELETE", "CREATE",
    "TABLE", "INDEX", "VIEW", "DROP", "ALTER", "ADD", "JOIN", "LEFT", "RIGHT", "INNER", "OUTER",
    "ON", "GROUP", "BY", "ORDER", "ASC", "DESC", "LIMIT", "OFFSET", "AS", "AND", "OR", "NOT",
    "NULL", "IS", "IN", "EXISTS", "DISTINCT", "UNION", "ALL", "CASE", "WHEN", "THEN", "ELSE",
    "END", "PRIMARY", "KEY", "FOREIGN", "REFERENCES", "DEFAULT", "PRAGMA", "BEGIN", "COMMIT",
    "ROLLBACK", "WITH",
  ];
  let mut out = Vec::new();
  let bytes = line.as_bytes();
  let mut i = 0;

  while i < bytes.len() {
    if *in_block_comment {
      if let Some(end_rel) = line[i..].find("*/") {
        let end = i + end_rel + 2;
        push_span(&mut out, TokenKind::Comment, &line[i..end]);
        *in_block_comment = false;
        i = end;
        continue;
      }
      push_span(&mut out, TokenKind::Comment, &line[i..]);
      break;
    }
    if bytes[i] == b'-' && i + 1 < bytes.len() && bytes[i + 1] == b'-' {
      push_span(&mut out, TokenKind::Comment, &line[i..]);
      break;
    }
    if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
      *in_block_comment = true;
      push_span(&mut out, TokenKind::Comment, "/*");
      i += 2;
      continue;
    }
    if bytes[i] == b'\'' || bytes[i] == b'"' {
      let q = bytes[i];
      let start = i;
      i += 1;
      while i < bytes.len() {
        if bytes[i] == q {
          i += 1;
          if i < bytes.len() && bytes[i] == q {
            i += 1;
            continue;
          }
          break;
        }
        i += 1;
      }
      push_span(&mut out, TokenKind::String, &line[start..i]);
      continue;
    }
    if bytes[i].is_ascii_digit() {
      let start = i;
      while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
        i += 1;
      }
      push_span(&mut out, TokenKind::Number, &line[start..i]);
      continue;
    }
    if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
      let start = i;
      while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
      }
      let word = &line[start..i];
      let upper = word.to_ascii_uppercase();
      let kind = if SQL_KEYWORDS.contains(&upper.as_str()) {
        TokenKind::Keyword
      } else {
        TokenKind::Plain
      };
      push_span(&mut out, kind, word);
      continue;
    }
    let ch_len = line[i..].chars().next().map_or(1, char::len_utf8);
    push_span(&mut out, TokenKind::Plain, &line[i..i + ch_len]);
    i += ch_len;
  }
  out
}

fn highlight_c_like_line(
  lang: SyntaxLang,
  line: &str,
  in_block_comment: &mut bool,
) -> Vec<HighlightSpan> {
  const RUST_KEYWORDS: &[&str] = &[
    "fn", "let", "mut", "pub", "struct", "enum", "impl", "trait", "for", "in", "while", "loop",
    "if", "else", "match", "return", "break", "continue", "use", "mod", "crate", "super", "self",
    "Self", "async", "await", "move", "ref", "const", "static", "type", "where", "as", "unsafe",
    "extern", "true", "false", "dyn",
  ];
  const JS_KEYWORDS: &[&str] = &[
    "function", "const", "let", "var", "return", "if", "else", "for", "while", "do", "switch",
    "case", "default", "break", "continue", "try", "catch", "finally", "throw", "new", "class",
    "extends", "implements", "interface", "type", "enum", "import", "export", "from", "as",
    "async", "await", "typeof", "instanceof", "void", "null", "undefined", "true", "false",
    "this", "super", "readonly", "public", "private", "protected",
  ];
  const PY_KEYWORDS: &[&str] = &[
    "def", "class", "return", "if", "elif", "else", "for", "in", "while", "break", "continue",
    "pass", "try", "except", "finally", "raise", "with", "as", "import", "from", "lambda",
    "yield", "async", "await", "and", "or", "not", "is", "None", "True", "False", "global",
    "nonlocal", "assert", "del",
  ];
  const GO_KEYWORDS: &[&str] = &[
    "package", "import", "func", "type", "struct", "interface", "map", "chan", "go", "defer",
    "select", "case", "default", "switch", "if", "else", "for", "range", "return", "break",
    "continue", "var", "const", "nil", "true", "false", "iota", "fallthrough", "goto", "make",
    "new", "len", "cap", "append", "error",
  ];
  const CPP_KEYWORDS: &[&str] = &[
    "int", "void", "char", "bool", "float", "double", "long", "short", "unsigned", "signed",
    "auto", "const", "constexpr", "static", "extern", "struct", "class", "enum", "union",
    "namespace", "using", "template", "typename", "public", "private", "protected", "virtual",
    "override", "final", "return", "if", "else", "for", "while", "do", "switch", "case",
    "default", "break", "continue", "new", "delete", "nullptr", "NULL", "true", "false",
    "sizeof", "typedef", "inline", "noexcept", "try", "catch", "throw", "this",
  ];
  const JAVA_KEYWORDS: &[&str] = &[
    "package", "import", "public", "private", "protected", "class", "interface", "enum", "record",
    "extends", "implements", "static", "final", "abstract", "synchronized", "volatile",
    "transient", "void", "boolean", "int", "long", "double", "float", "char", "byte", "short",
    "var", "val", "fun", "object", "data", "sealed", "return", "if", "else", "for", "while",
    "do", "switch", "case", "default", "break", "continue", "try", "catch", "finally", "throw",
    "throws", "new", "this", "super", "null", "true", "false", "instanceof",
  ];

  let mut out = Vec::new();
  let bytes = line.as_bytes();
  let mut i = 0;

  // C/C++ preprocessor directives (`#include`, `#define`, `#pragma`, ...)
  if lang == SyntaxLang::Cpp && !*in_block_comment && line.trim_start().starts_with('#') {
    return vec![HighlightSpan {
      kind: TokenKind::Attribute,
      text: line.to_string(),
    }];
  }

  while i < bytes.len() {
    if *in_block_comment && lang != SyntaxLang::Python {
      if let Some(end_rel) = line[i..].find("*/") {
        let end = i + end_rel + 2;
        push_span(&mut out, TokenKind::Comment, &line[i..end]);
        *in_block_comment = false;
        i = end;
        continue;
      }
      push_span(&mut out, TokenKind::Comment, &line[i..]);
      break;
    }

    let b = bytes[i];
    if lang == SyntaxLang::Python && b == b'#' {
      push_span(&mut out, TokenKind::Comment, &line[i..]);
      break;
    }
    if lang != SyntaxLang::Python && b == b'/' && i + 1 < bytes.len() {
      if bytes[i + 1] == b'/' {
        push_span(&mut out, TokenKind::Comment, &line[i..]);
        break;
      }
      if bytes[i + 1] == b'*' {
        *in_block_comment = true;
        push_span(&mut out, TokenKind::Comment, "/*");
        i += 2;
        continue;
      }
    }

    // Rust attributes `#[...]` / `#![...]` or Python/TS decorators `@name`
    if lang == SyntaxLang::Rust
      && b == b'#'
      && ((i + 1 < bytes.len() && bytes[i + 1] == b'[')
        || (i + 2 < bytes.len() && bytes[i + 1] == b'!' && bytes[i + 2] == b'['))
    {
      push_span(&mut out, TokenKind::Attribute, &line[i..]);
      break;
    }
    if matches!(lang, SyntaxLang::Python | SyntaxLang::JsTs | SyntaxLang::Java) && b == b'@' {
      let start = i;
      i += 1;
      while i < bytes.len()
        && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'_' | b'.'))
      {
        i += 1;
      }
      push_span(&mut out, TokenKind::Attribute, &line[start..i]);
      continue;
    }

    // Strings (`"`, `'`, `` ` ``). For Rust skip single-quote lifetimes like `'a`.
    if b == b'"'
      || (b == b'`' && matches!(lang, SyntaxLang::JsTs | SyntaxLang::Go))
      || (b == b'\'' && lang != SyntaxLang::Rust)
    {
      let q = b;
      let start = i;
      i += 1;
      while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
          i += 2;
        } else if bytes[i] == q {
          i += 1;
          break;
        } else {
          i += 1;
        }
      }
      push_span(&mut out, TokenKind::String, &line[start..i]);
      continue;
    }

    if b.is_ascii_digit() {
      let start = i;
      while i < bytes.len()
        && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'_' | b'.'))
      {
        i += 1;
      }
      push_span(&mut out, TokenKind::Number, &line[start..i]);
      continue;
    }

    if b.is_ascii_alphabetic() || b == b'_' {
      let start = i;
      while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
        i += 1;
      }
      let word = &line[start..i];
      let is_kw = match lang {
        SyntaxLang::Rust => RUST_KEYWORDS.contains(&word),
        SyntaxLang::JsTs => JS_KEYWORDS.contains(&word),
        SyntaxLang::Python => PY_KEYWORDS.contains(&word),
        SyntaxLang::Go => GO_KEYWORDS.contains(&word),
        SyntaxLang::Cpp => CPP_KEYWORDS.contains(&word),
        SyntaxLang::Java => JAVA_KEYWORDS.contains(&word),
        _ => false,
      };
      let kind = if is_kw {
        TokenKind::Keyword
      } else if word.starts_with(|c: char| c.is_ascii_uppercase())
        && word.chars().any(|c| c.is_ascii_lowercase())
      {
        TokenKind::TypeName
      } else {
        TokenKind::Plain
      };
      push_span(&mut out, kind, word);
      continue;
    }

    let ch_len = line[i..].chars().next().map_or(1, char::len_utf8);
    push_span(&mut out, TokenKind::Plain, &line[i..i + ch_len]);
    i += ch_len;
  }
  out
}

fn highlight_html_line(line: &str, in_comment: &mut bool) -> Vec<HighlightSpan> {
  let mut out = Vec::new();
  let bytes = line.as_bytes();
  let mut i = 0;

  while i < bytes.len() {
    if *in_comment {
      if let Some(end_rel) = line[i..].find("-->") {
        let end = i + end_rel + 3;
        push_span(&mut out, TokenKind::Comment, &line[i..end]);
        *in_comment = false;
        i = end;
        continue;
      }
      push_span(&mut out, TokenKind::Comment, &line[i..]);
      break;
    }
    if line[i..].starts_with("<!--") {
      *in_comment = true;
      push_span(&mut out, TokenKind::Comment, "<!--");
      i += 4;
      continue;
    }
    if bytes[i] == b'<' {
      let start = i;
      i += 1;
      if i < bytes.len() && matches!(bytes[i], b'/' | b'!' | b'?') {
        i += 1;
      }
      while i < bytes.len()
        && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'-' | b'_' | b':'))
      {
        i += 1;
      }
      push_span(&mut out, TokenKind::Keyword, &line[start..i]);
      // Highlight attributes until closing `>`
      while i < bytes.len() {
        let b = bytes[i];
        if b == b'>' {
          push_span(&mut out, TokenKind::Keyword, ">");
          i += 1;
          break;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'>' {
          push_span(&mut out, TokenKind::Keyword, "/>");
          i += 2;
          break;
        }
        if b == b'"' || b == b'\'' {
          let q = b;
          let s = i;
          i += 1;
          while i < bytes.len() && bytes[i] != q {
            i += 1;
          }
          if i < bytes.len() {
            i += 1;
          }
          push_span(&mut out, TokenKind::String, &line[s..i]);
          continue;
        }
        if b.is_ascii_alphabetic() || b == b'_' || b == b'@' || b == b':' {
          let s = i;
          while i < bytes.len()
            && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'-' | b'_' | b':' | b'@' | b'.'))
          {
            i += 1;
          }
          push_span(&mut out, TokenKind::Attribute, &line[s..i]);
          continue;
        }
        let ch_len = line[i..].chars().next().map_or(1, char::len_utf8);
        push_span(&mut out, TokenKind::Plain, &line[i..i + ch_len]);
        i += ch_len;
      }
      continue;
    }
    let ch_len = line[i..].chars().next().map_or(1, char::len_utf8);
    push_span(&mut out, TokenKind::Plain, &line[i..i + ch_len]);
    i += ch_len;
  }
  out
}

fn highlight_css_line(line: &str, in_block_comment: &mut bool) -> Vec<HighlightSpan> {
  let mut out = Vec::new();
  let bytes = line.as_bytes();
  let mut i = 0;

  while i < bytes.len() {
    if *in_block_comment {
      if let Some(end_rel) = line[i..].find("*/") {
        let end = i + end_rel + 2;
        push_span(&mut out, TokenKind::Comment, &line[i..end]);
        *in_block_comment = false;
        i = end;
        continue;
      }
      push_span(&mut out, TokenKind::Comment, &line[i..]);
      break;
    }
    let b = bytes[i];
    if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
      *in_block_comment = true;
      push_span(&mut out, TokenKind::Comment, "/*");
      i += 2;
      continue;
    }
    if b == b'@' {
      let s = i;
      i += 1;
      while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'-') {
        i += 1;
      }
      push_span(&mut out, TokenKind::Attribute, &line[s..i]);
      continue;
    }
    if b == b'"' || b == b'\'' {
      let q = b;
      let s = i;
      i += 1;
      while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() {
          i += 2;
        } else if bytes[i] == q {
          i += 1;
          break;
        } else {
          i += 1;
        }
      }
      push_span(&mut out, TokenKind::String, &line[s..i]);
      continue;
    }
    if b == b'#' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_hexdigit() {
      let s = i;
      i += 1;
      while i < bytes.len() && bytes[i].is_ascii_hexdigit() {
        i += 1;
      }
      push_span(&mut out, TokenKind::Number, &line[s..i]);
      continue;
    }
    if b.is_ascii_digit() {
      let s = i;
      while i < bytes.len()
        && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'.' | b'%'))
      {
        i += 1;
      }
      push_span(&mut out, TokenKind::Number, &line[s..i]);
      continue;
    }
    if b.is_ascii_alphabetic() || b == b'-' || b == b'_' {
      let s = i;
      while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'-' | b'_')) {
        i += 1;
      }
      let word = &line[s..i];
      let mut j = i;
      while j < bytes.len() && bytes[j].is_ascii_whitespace() {
        j += 1;
      }
      let kind = if word.starts_with("--") {
        TokenKind::Variable
      } else if j < bytes.len() && bytes[j] == b':' && (j + 1 >= bytes.len() || bytes[j + 1] != b':') {
        TokenKind::Key
      } else {
        TokenKind::Plain
      };
      push_span(&mut out, kind, word);
      continue;
    }
    let ch_len = line[i..].chars().next().map_or(1, char::len_utf8);
    push_span(&mut out, TokenKind::Plain, &line[i..i + ch_len]);
    i += ch_len;
  }
  out
}

fn highlight_markdown_line(line: &str) -> Vec<HighlightSpan> {
  let trimmed = line.trim_start();
  if trimmed.starts_with('#') {
    return vec![HighlightSpan {
      kind: TokenKind::Keyword,
      text: line.to_string(),
    }];
  }
  if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
    return vec![HighlightSpan {
      kind: TokenKind::Attribute,
      text: line.to_string(),
    }];
  }
  if trimmed.starts_with('>') {
    return vec![HighlightSpan {
      kind: TokenKind::Comment,
      text: line.to_string(),
    }];
  }

  let mut out = Vec::new();
  let bytes = line.as_bytes();
  let mut i = 0;

  while i < bytes.len() {
    if bytes[i] == b'`' {
      let s = i;
      i += 1;
      while i < bytes.len() && bytes[i] != b'`' {
        i += 1;
      }
      if i < bytes.len() {
        i += 1;
      }
      push_span(&mut out, TokenKind::String, &line[s..i]);
      continue;
    }
    if bytes[i] == b'['
      && let Some(close_rel) = line[i + 1..].find("](")
    {
      let close_bracket = i + 1 + close_rel;
      if let Some(paren_rel) = line[close_bracket + 2..].find(')') {
        let end = close_bracket + 2 + paren_rel + 1;
        push_span(&mut out, TokenKind::TypeName, &line[i..=close_bracket]);
        push_span(&mut out, TokenKind::Key, &line[close_bracket + 1..end]);
        i = end;
        continue;
      }
    }
    let ch_len = line[i..].chars().next().map_or(1, char::len_utf8);
    push_span(&mut out, TokenKind::Plain, &line[i..i + ch_len]);
    i += ch_len;
  }
  out
}

/// Parsed CSV or TSV table ready for structured preview rendering.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DelimitedTable {
  pub headers: Vec<String>,
  pub rows: Vec<Vec<String>>,
  pub total_rows: usize,
  pub truncated: bool,
}

/// Detect whether `path` is a CSV or TSV file and return its delimiter character.
pub fn delimited_table_kind(path: &str) -> Option<(char, &'static str)> {
  let lower = path.trim().to_ascii_lowercase();
  if lower.ends_with(".csv") {
    Some((',', "CSV"))
  } else if lower.ends_with(".tsv") {
    Some(('\t', "TSV"))
  } else {
    None
  }
}

/// Detect whether `path` is a Markdown document (including extensionless `README`, `CHANGELOG`, `LICENSE`, etc.).
pub fn is_markdown_path(path: &str) -> bool {
  let trimmed = path.trim();
  if trimmed.is_empty() {
    return false;
  }
  let file_name = trimmed
    .rsplit(['/', '\\'])
    .next()
    .unwrap_or(trimmed)
    .to_ascii_lowercase();
  if file_name.ends_with(".md")
    || file_name.ends_with(".markdown")
    || file_name.ends_with(".mdx")
    || file_name.ends_with(".mkd")
  {
    return true;
  }
  matches!(
    file_name.as_str(),
    "readme"
      | "changelog"
      | "changes"
      | "contributing"
      | "security"
      | "license"
      | "notice"
      | "authors"
      | "code_of_conduct"
  )
}

/// Detect whether `path` is a JSON file suitable for collapsible tree preview.
pub fn is_json_path(path: &str) -> bool {
  let lower = path.trim().to_ascii_lowercase();
  lower.ends_with(".json") || lower.ends_with(".webmanifest")
}

/// Detect whether `path` is a PDF document.
pub fn is_pdf_path(path: &str) -> bool {
  path.trim().to_ascii_lowercase().ends_with(".pdf")
}

/// Detect whether `path` is an HTML document suitable for sandboxed preview.
pub fn is_html_path(path: &str) -> bool {
  let lower = path.trim().to_ascii_lowercase();
  lower.ends_with(".html") || lower.ends_with(".htm") || lower.ends_with(".xhtml")
}

/// Detect whether `path` is a binary spreadsheet supported by `calamine` (`.xlsx`/`.xlsm`/`.xls`/`.xlsb`/`.ods`).
pub fn spreadsheet_kind_for_path(path: &str) -> Option<&'static str> {
  let lower = path.trim().to_ascii_lowercase();
  if lower.ends_with(".xlsx") {
    Some("XLSX")
  } else if lower.ends_with(".xlsm") {
    Some("XLSM")
  } else if lower.ends_with(".xls") {
    Some("XLS")
  } else if lower.ends_with(".xlsb") {
    Some("XLSB")
  } else if lower.ends_with(".ods") {
    Some("ODS")
  } else {
    None
  }
}

/// Return true when `path` can be previewed as a multi-sheet spreadsheet.
pub fn is_spreadsheet_path(path: &str) -> bool {
  spreadsheet_kind_for_path(path).is_some()
}

/// One cell rendered in a parsed spreadsheet sheet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpreadsheetCell {
  pub text: String,
  pub is_merged: bool,
}

/// One bounded worksheet extracted from an `.xlsx`/`.xls`/`.xlsb`/`.ods` workbook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpreadsheetSheet {
  pub name: String,
  pub col_headers: Vec<String>,
  pub rows: Vec<Vec<SpreadsheetCell>>,
  pub total_rows: usize,
  pub total_cols: usize,
  pub rows_truncated: bool,
  pub cols_truncated: bool,
  pub merged_count: usize,
}

/// Multi-sheet workbook parsed purely in Rust (Desktop + WASM compatible).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedSpreadsheet {
  pub kind_label: String,
  pub sheets: Vec<SpreadsheetSheet>,
}

/// Convert a 0-based spreadsheet column index into an Excel column header (`A`, `B`, ..., `Z`, `AA`, ...).
pub fn excel_col_name(mut index: usize) -> String {
  let mut chars = Vec::new();
  loop {
    let rem = index % 26;
    chars.push((b'A' + rem as u8) as char);
    if index < 26 {
      break;
    }
    index = index / 26 - 1;
  }
  chars.into_iter().rev().collect()
}

fn format_calamine_cell(cell: &calamine::Data) -> String {
  match cell {
    calamine::Data::Empty => String::new(),
    calamine::Data::String(s) => s.clone(),
    calamine::Data::Int(v) => v.to_string(),
    calamine::Data::Float(v) => {
      if v.is_finite() && v.fract() == 0.0 && v.abs() < 1e15 {
        format!("{v:.0}")
      } else {
        format!("{v}")
      }
    }
    calamine::Data::Bool(b) => if *b { "TRUE" } else { "FALSE" }.to_string(),
    calamine::Data::DateTime(dt) => dt.to_string(),
    calamine::Data::DateTimeIso(s) | calamine::Data::DurationIso(s) => s.clone(),
    calamine::Data::Error(err) => format!("#ERR({err})"),
  }
}

/// Parse an `.xlsx`/`.xlsm`/`.xls`/`.xlsb`/`.ods` file from raw bytes with strict size, row, and column bounds.
pub fn parse_spreadsheet_bytes_for(
  path: &str,
  bytes: &[u8],
  is_en: bool,
) -> Result<ParsedSpreadsheet, String> {
  use calamine::{Dimensions, Reader, Sheets, open_workbook_auto_from_rs};
  use std::io::Cursor;

  if bytes.is_empty() {
    return Err(if is_en {
      "Spreadsheet file is empty".to_string()
    } else {
      "电子表格文件为空".to_string()
    });
  }
  if bytes.len() > MAX_SPREADSHEET_PREVIEW_BYTES {
    return Err(if is_en {
      format!(
        "Spreadsheet size ({} bytes) exceeds the 10 MiB safe preview limit",
        bytes.len()
      )
    } else {
      format!(
        "电子表格大小（{} 字节）超过 10 MiB 安全预览上限",
        bytes.len()
      )
    });
  }

  let kind_label = spreadsheet_kind_for_path(path)
    .unwrap_or("SHEET")
    .to_string();
  let mut workbook = open_workbook_auto_from_rs(Cursor::new(bytes)).map_err(|err| {
    if is_en {
      format!("Failed to parse spreadsheet ({kind_label}): {err}")
    } else {
      format!("解析电子表格（{kind_label}）失败：{err}")
    }
  })?;

  let sheet_names = workbook.sheet_names();
  let mut sheets = Vec::with_capacity(sheet_names.len());

  for name in sheet_names {
    let merged_regions: Vec<Dimensions> = match &mut workbook {
      Sheets::Xlsx(xlsx) => xlsx.merge_cells_by_sheet_name(&name).unwrap_or_default(),
      Sheets::Xls(xls) => xls.merge_cells_by_sheet_name(&name).unwrap_or_default(),
      Sheets::Xlsb(xlsb) => xlsb.merge_cells_by_sheet_name(&name).unwrap_or_default(),
      Sheets::Ods(_) => Vec::new(),
    };

    let range = match workbook.worksheet_range(&name) {
      Ok(r) => r,
      Err(_) => {
        sheets.push(SpreadsheetSheet {
          name,
          col_headers: Vec::new(),
          rows: Vec::new(),
          total_rows: 0,
          total_cols: 0,
          rows_truncated: false,
          cols_truncated: false,
          merged_count: merged_regions.len(),
        });
        continue;
      }
    };
    let formulas = workbook.worksheet_formula(&name).ok();

    let (total_rows, total_cols) = range.get_size();
    let (start_r, start_c) = range.start().unwrap_or((0, 0));
    let render_rows = total_rows.min(MAX_SPREADSHEET_PREVIEW_ROWS);
    let render_cols = total_cols.min(MAX_SPREADSHEET_PREVIEW_COLS);
    let col_headers = (0..render_cols)
      .map(|ci| excel_col_name(start_c as usize + ci))
      .collect();

    let mut rows = Vec::with_capacity(render_rows);
    for ri in 0..render_rows {
      let abs_r = start_r.saturating_add(ri as u32);
      let mut out_row = Vec::with_capacity(render_cols);
      for ci in 0..render_cols {
        let abs_c = start_c.saturating_add(ci as u32);
        let mut text = range
          .get((ri, ci))
          .map(format_calamine_cell)
          .unwrap_or_default();
        if text.is_empty()
          && let Some(formula_range) = formulas.as_ref()
          && let Some(formula) = formula_range.get_value((abs_r, abs_c))
          && !formula.trim().is_empty()
        {
          text = format!("={}", formula.trim());
        }
        let is_merged = merged_regions.iter().any(|dim| {
          abs_r >= dim.start.0
            && abs_r <= dim.end.0
            && abs_c >= dim.start.1
            && abs_c <= dim.end.1
        });
        out_row.push(SpreadsheetCell { text, is_merged });
      }
      rows.push(out_row);
    }

    sheets.push(SpreadsheetSheet {
      name,
      col_headers,
      rows,
      total_rows,
      total_cols,
      rows_truncated: total_rows > MAX_SPREADSHEET_PREVIEW_ROWS,
      cols_truncated: total_cols > MAX_SPREADSHEET_PREVIEW_COLS,
      merged_count: merged_regions.len(),
    });
  }

  Ok(ParsedSpreadsheet { kind_label, sheets })
}

/// Return the exact `<iframe sandbox="...">` attribute value for HTML preview.
///
/// Safe static mode uses an empty sandbox (`""`) which disables scripts, forms,
/// popups, top-level navigation, and same-origin access. Interactive mode enables
/// `allow-scripts` only and strictly omits `allow-same-origin` so the preview
/// always runs in an isolated opaque origin.
pub const fn html_iframe_sandbox_attr(interactive: bool) -> &'static str {
  if interactive {
    "allow-scripts"
  } else {
    ""
  }
}

/// Result of pure-Rust HTML sanitization for safe static sandbox preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SanitizedHtml {
  pub html: String,
  pub stripped_scripts: usize,
  pub stripped_events: usize,
  pub stripped_urls: usize,
}

impl SanitizedHtml {
  pub const fn total_stripped(&self) -> usize {
    self.stripped_scripts + self.stripped_events + self.stripped_urls
  }
}

/// Sanitize raw HTML for safe static `<iframe sandbox="" srcdoc>` preview.
///
/// Strips dangerous container tags (`<script>`, `<iframe>`, `<object>`,
/// `<applet>`, `<frameset>`) along with their body, drops dangerous standalone
/// tags (`<embed>`, `<frame>`, `<base>`, `<meta http-equiv=...>`), removes all
/// `on*` inline event handlers and `srcdoc` attributes, and strips dangerous URL
/// schemes (`javascript:`, `vbscript:`, `data:text/html`, `data:image/svg+xml`,
/// `file:`, etc.) including entity-obfuscated variants.
pub fn sanitize_html_for_safe_preview(raw: &str) -> SanitizedHtml {
  let mut out = String::with_capacity(raw.len());
  let bytes = raw.as_bytes();
  let mut i = 0usize;
  let mut stripped_scripts = 0usize;
  let mut stripped_events = 0usize;
  let mut stripped_urls = 0usize;

  while i < bytes.len() {
    if bytes[i] != b'<' {
      let next_lt = bytes[i..].iter().position(|&b| b == b'<');
      let end = match next_lt {
        Some(rel) => i + rel,
        None => bytes.len(),
      };
      out.push_str(&raw[i..end]);
      i = end;
      continue;
    }

    // HTML comment `<!-- ... -->`
    if raw[i..].starts_with("<!--") {
      if let Some(end_rel) = raw[i + 4..].find("-->") {
        let end = i + 4 + end_rel + 3;
        out.push_str(&raw[i..end]);
        i = end;
      } else {
        i = bytes.len();
      }
      continue;
    }

    // Doctype or processing instruction (`<!DOCTYPE ...>`, `<?xml ...?>`)
    if i + 1 < bytes.len() && matches!(bytes[i + 1], b'!' | b'?') {
      let end = find_tag_end(bytes, i + 2);
      out.push_str(&raw[i..end]);
      i = end;
      continue;
    }

    // Closing tag `</name ...>`
    if i + 1 < bytes.len() && bytes[i + 1] == b'/' {
      let name_start = skip_ascii_ws(bytes, i + 2);
      let name_end = scan_tag_name_end(bytes, name_start);
      let tag_end = find_tag_end(bytes, name_end);
      let tag_name = raw[name_start..name_end].to_ascii_lowercase();
      if !is_dropped_container_tag(&tag_name) && !is_dropped_void_tag(&tag_name) {
        out.push_str(&raw[i..tag_end]);
      }
      i = tag_end;
      continue;
    }

    // Start tag `<name ...>`
    let name_start = i + 1;
    let name_end = scan_tag_name_end(bytes, name_start);
    if name_end == name_start {
      // Bare `<` not starting a tag; escape defensively.
      out.push_str("&lt;");
      i += 1;
      continue;
    }

    let tag_name = &raw[name_start..name_end];
    let lower_tag = tag_name.to_ascii_lowercase();
    let tag_end = find_tag_end(bytes, name_end);
    let inner_end = if tag_end > name_end && bytes[tag_end - 1] == b'>' {
      tag_end - 1
    } else {
      tag_end
    };
    let raw_attrs = &raw[name_end..inner_end];
    let self_closing = raw_attrs.trim_end().ends_with('/');

    if is_dropped_container_tag(&lower_tag) {
      stripped_scripts += 1;
      if self_closing {
        i = tag_end;
      } else {
        i = skip_until_closing_tag(raw, tag_end, &lower_tag);
      }
      continue;
    }

    if is_dropped_void_tag(&lower_tag) {
      stripped_scripts += 1;
      i = tag_end;
      continue;
    }

    let attrs_slice = if self_closing {
      let trimmed = raw_attrs.trim_end();
      &trimmed[..trimmed.len().saturating_sub(1)]
    } else {
      raw_attrs
    };
    let parsed_attrs = parse_html_attributes(attrs_slice);

    if lower_tag == "meta"
      && parsed_attrs
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("http-equiv"))
    {
      stripped_scripts += 1;
      i = tag_end;
      continue;
    }

    out.push('<');
    out.push_str(tag_name);
    for (attr_name, attr_val) in parsed_attrs {
      let lower_attr = attr_name.to_ascii_lowercase();
      if lower_attr.starts_with("on") || lower_attr == "srcdoc" {
        stripped_events += 1;
        continue;
      }
      if is_url_attribute(&lower_attr)
        && let Some(val) = attr_val.as_deref()
        && !is_safe_html_url(val)
      {
        stripped_urls += 1;
        continue;
      }
      if lower_attr == "style"
        && let Some(val) = attr_val.as_deref()
        && is_dangerous_css_inline(val)
      {
        stripped_urls += 1;
        continue;
      }

      out.push(' ');
      out.push_str(&attr_name);
      if let Some(val) = attr_val {
        out.push_str("=\"");
        push_escaped_attr_value(&mut out, &val);
        out.push('"');
      }
    }
    if self_closing {
      out.push_str(" />");
    } else {
      out.push('>');
    }
    i = tag_end;

    // Neutralize dangerous constructs inside `<style>...</style>` without breaking normal CSS.
    if lower_tag == "style" && !self_closing {
      let body_start = i;
      let after_close = skip_until_closing_tag(raw, body_start, "style");
      let close_tag_start = find_closing_tag_start(raw, body_start, "style").unwrap_or(after_close);
      let css_body = &raw[body_start..close_tag_start];
      let (clean_css, css_hits) = sanitize_style_block(css_body);
      stripped_urls += css_hits;
      out.push_str(&clean_css);
      if close_tag_start < after_close {
        out.push_str("</style>");
      }
      i = after_close;
    }
  }

  SanitizedHtml {
    html: out,
    stripped_scripts,
    stripped_events,
    stripped_urls,
  }
}

fn is_dropped_container_tag(lower: &str) -> bool {
  matches!(lower, "script" | "iframe" | "object" | "applet" | "frameset")
}

fn is_dropped_void_tag(lower: &str) -> bool {
  matches!(lower, "embed" | "frame" | "base")
}

fn is_url_attribute(lower: &str) -> bool {
  matches!(
    lower,
    "href"
      | "src"
      | "xlink:href"
      | "action"
      | "formaction"
      | "poster"
      | "data"
      | "cite"
      | "background"
      | "ping"
  )
}

fn skip_ascii_ws(bytes: &[u8], mut i: usize) -> usize {
  while i < bytes.len() && bytes[i].is_ascii_whitespace() {
    i += 1;
  }
  i
}

fn scan_tag_name_end(bytes: &[u8], mut i: usize) -> usize {
  if i < bytes.len() && bytes[i].is_ascii_alphabetic() {
    i += 1;
    while i < bytes.len()
      && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'-' | b'_' | b':'))
    {
      i += 1;
    }
  }
  i
}

fn find_tag_end(bytes: &[u8], mut i: usize) -> usize {
  let mut quote: Option<u8> = None;
  while i < bytes.len() {
    let b = bytes[i];
    if let Some(q) = quote {
      if b == q {
        quote = None;
      }
    } else if b == b'"' || b == b'\'' {
      quote = Some(b);
    } else if b == b'>' {
      return i + 1;
    }
    i += 1;
  }
  bytes.len()
}

fn find_closing_tag_start(raw: &str, start: usize, lower_tag: &str) -> Option<usize> {
  let bytes = raw.as_bytes();
  let mut i = start;
  while i + 2 < bytes.len() {
    if bytes[i] == b'<' && bytes[i + 1] == b'/' {
      let name_start = skip_ascii_ws(bytes, i + 2);
      let name_end = scan_tag_name_end(bytes, name_start);
      if raw[name_start..name_end].eq_ignore_ascii_case(lower_tag) {
        return Some(i);
      }
    }
    i += 1;
  }
  None
}

fn skip_until_closing_tag(raw: &str, start: usize, lower_tag: &str) -> usize {
  let Some(close_start) = find_closing_tag_start(raw, start, lower_tag) else {
    return raw.len();
  };
  find_tag_end(raw.as_bytes(), close_start + 2)
}

fn parse_html_attributes(attrs: &str) -> Vec<(String, Option<String>)> {
  let mut result = Vec::new();
  let bytes = attrs.as_bytes();
  let mut i = 0usize;

  while i < bytes.len() {
    i = skip_ascii_ws(bytes, i);
    if i >= bytes.len() {
      break;
    }
    let name_start = i;
    while i < bytes.len()
      && !bytes[i].is_ascii_whitespace()
      && !matches!(bytes[i], b'=' | b'/' | b'>')
    {
      i += 1;
    }
    if i == name_start {
      i += 1;
      continue;
    }
    let name = attrs[name_start..i].to_string();
    i = skip_ascii_ws(bytes, i);
    if i < bytes.len() && bytes[i] == b'=' {
      i = skip_ascii_ws(bytes, i + 1);
      if i >= bytes.len() {
        result.push((name, Some(String::new())));
        break;
      }
      if bytes[i] == b'"' || bytes[i] == b'\'' {
        let q = bytes[i];
        i += 1;
        let val_start = i;
        while i < bytes.len() && bytes[i] != q {
          i += 1;
        }
        let val = attrs[val_start..i].to_string();
        if i < bytes.len() {
          i += 1;
        }
        result.push((name, Some(val)));
      } else {
        let val_start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
          i += 1;
        }
        let val = attrs[val_start..i].to_string();
        result.push((name, Some(val)));
      }
    } else {
      result.push((name, None));
    }
  }
  result
}

fn decode_basic_html_entities(input: &str) -> String {
  let mut out = String::with_capacity(input.len());
  let bytes = input.as_bytes();
  let mut i = 0usize;
  while i < bytes.len() {
    if bytes[i] == b'&' {
      let rest = &input[i + 1..];
      if let Some(semi) = rest.find(';').filter(|&pos| pos <= 12) {
        let entity = &rest[..semi];
        if let Some(decoded) = decode_single_entity(entity) {
          out.push(decoded);
          i += semi + 2;
          continue;
        }
      }
    }
    let ch_len = input[i..].chars().next().map_or(1, char::len_utf8);
    out.push_str(&input[i..i + ch_len]);
    i += ch_len;
  }
  out
}

fn decode_single_entity(entity: &str) -> Option<char> {
  if let Some(hex) = entity
    .strip_prefix("#x")
    .or_else(|| entity.strip_prefix("#X"))
  {
    let code = u32::from_str_radix(hex, 16).ok()?;
    return char::from_u32(code);
  }
  if let Some(dec) = entity.strip_prefix('#') {
    let code = dec.parse::<u32>().ok()?;
    return char::from_u32(code);
  }
  match entity.to_ascii_lowercase().as_str() {
    "colon" => Some(':'),
    "tab" => Some('\t'),
    "newline" => Some('\n'),
    "amp" => Some('&'),
    "lt" => Some('<'),
    "gt" => Some('>'),
    "quot" => Some('"'),
    "apos" => Some('\''),
    _ => None,
  }
}

fn is_safe_html_url(raw_url: &str) -> bool {
  let decoded = decode_basic_html_entities(raw_url);
  // Strip ASCII whitespace and control characters that browsers ignore inside schemes.
  let compact: String = decoded
    .chars()
    .filter(|c| !c.is_ascii_control() && !c.is_ascii_whitespace())
    .collect();
  if compact.is_empty() || compact.starts_with('#') || compact.starts_with('/') {
    return true;
  }
  let lower = compact.to_ascii_lowercase();
  let colon_pos = lower.find(':');
  let slash_pos = lower.find(['/', '?', '#']);
  let has_scheme = match (colon_pos, slash_pos) {
    (Some(c), Some(s)) => c < s,
    (Some(_), None) => true,
    (None, _) => false,
  };
  if !has_scheme {
    return true;
  }
  if lower.starts_with("http:")
    || lower.starts_with("https:")
    || lower.starts_with("mailto:")
    || lower.starts_with("tel:")
  {
    return true;
  }
  // Allow only safe raster data URIs (explicitly excluding `data:image/svg+xml` and `data:text/html`).
  lower.starts_with("data:image/png;")
    || lower.starts_with("data:image/jpeg;")
    || lower.starts_with("data:image/jpg;")
    || lower.starts_with("data:image/gif;")
    || lower.starts_with("data:image/webp;")
}

fn is_dangerous_css_inline(css: &str) -> bool {
  let decoded = decode_basic_html_entities(css);
  let normalized: String = decoded
    .chars()
    .filter(|c| !c.is_ascii_control() && !c.is_ascii_whitespace())
    .map(|c| c.to_ascii_lowercase())
    .collect();
  normalized.contains("javascript:")
    || normalized.contains("vbscript:")
    || normalized.contains("expression(")
    || normalized.contains("@import")
}

fn sanitize_style_block(css: &str) -> (String, usize) {
  let mut hits = 0usize;
  let mut out = String::with_capacity(css.len());
  for line in css.split_inclusive('\n') {
    if is_dangerous_css_inline(line) {
      hits += 1;
      out.push_str("/* stripped unsafe css rule */\n");
    } else {
      out.push_str(line);
    }
  }
  (out, hits)
}

fn push_escaped_attr_value(out: &mut String, val: &str) {
  for ch in val.chars() {
    match ch {
      '"' => out.push_str("&quot;"),
      '<' => out.push_str("&lt;"),
      '>' => out.push_str("&gt;"),
      _ => out.push(ch),
    }
  }
}

/// Parse RFC 4180 CSV/TSV text with proper quoted-field and `""` escape handling.
pub fn parse_delimited_table(input: &str, delimiter: char, max_rows: usize) -> DelimitedTable {
  let mut records: Vec<Vec<String>> = Vec::new();
  let mut current_row: Vec<String> = Vec::new();
  let mut field = String::new();
  let mut in_quotes = false;
  let mut chars = input.chars().peekable();

  while let Some(ch) = chars.next() {
    if in_quotes {
      if ch == '"' {
        if chars.peek() == Some(&'"') {
          let _ = chars.next();
          field.push('"');
        } else {
          in_quotes = false;
        }
      } else {
        field.push(ch);
      }
      continue;
    }

    if ch == '"' && field.is_empty() {
      in_quotes = true;
    } else if ch == delimiter {
      current_row.push(std::mem::take(&mut field));
    } else if ch == '\r' {
      if chars.peek() == Some(&'\n') {
        let _ = chars.next();
      }
      current_row.push(std::mem::take(&mut field));
      if current_row.iter().any(|c| !c.is_empty()) {
        records.push(std::mem::take(&mut current_row));
      } else {
        current_row.clear();
      }
    } else if ch == '\n' {
      current_row.push(std::mem::take(&mut field));
      if current_row.iter().any(|c| !c.is_empty()) {
        records.push(std::mem::take(&mut current_row));
      } else {
        current_row.clear();
      }
    } else {
      field.push(ch);
    }
  }

  if !field.is_empty() || !current_row.is_empty() {
    current_row.push(field);
    if current_row.iter().any(|c| !c.is_empty()) {
      records.push(current_row);
    }
  }

  if records.is_empty() {
    return DelimitedTable {
      headers: Vec::new(),
      rows: Vec::new(),
      total_rows: 0,
      truncated: false,
    };
  }

  let headers = records.remove(0);
  let total_rows = records.len();
  let truncated = total_rows > max_rows;
  let rows = records.into_iter().take(max_rows).collect();
  DelimitedTable {
    headers,
    rows,
    total_rows,
    truncated,
  }
}

/// Validate PDF header magic and size limit, returning an RFC 2397 data URI for read-only preview.
pub fn encode_pdf_data_uri(bytes: &[u8]) -> Result<String, String> {
  encode_pdf_data_uri_for(bytes, false)
}

/// Localized variant of [`encode_pdf_data_uri`].
pub fn encode_pdf_data_uri_for(bytes: &[u8], is_en: bool) -> Result<String, String> {
  if bytes.is_empty() {
    return Err(if is_en {
      "PDF file is empty".to_string()
    } else {
      "PDF 文件为空".to_string()
    });
  }
  if bytes.len() > MAX_PDF_PREVIEW_BYTES {
    return Err(if is_en {
      format!(
        "PDF size ({} bytes) exceeds the 10 MiB safe preview limit",
        bytes.len()
      )
    } else {
      format!(
        "PDF 大小（{} 字节）超过 10 MiB 安全预览上限",
        bytes.len()
      )
    });
  }
  if !bytes.starts_with(b"%PDF-") {
    return Err(if is_en {
      "File content is not a valid PDF document (missing %PDF- header)".to_string()
    } else {
      "文件内容不是有效的 PDF 文档（缺少 %PDF- 文件头）".to_string()
    });
  }
  Ok(format!(
    "data:application/pdf;base64,{}",
    encode_base64(bytes)
  ))
}

fn encode_base64(input: &[u8]) -> String {
  const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
  let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
  for chunk in input.chunks(3) {
    let b0 = chunk[0];
    let b1 = chunk.get(1).copied().unwrap_or(0);
    let b2 = chunk.get(2).copied().unwrap_or(0);
    out.push(TABLE[(b0 >> 2) as usize] as char);
    out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
    if chunk.len() > 1 {
      out.push(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
    } else {
      out.push('=');
    }
    if chunk.len() > 2 {
      out.push(TABLE[(b2 & 0x3f) as usize] as char);
    } else {
      out.push('=');
    }
  }
  out
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn highlights_rust_json_yaml_bash_sql_and_diff_tokens() {
    let rs = highlight_code(SyntaxLang::Rust, "pub fn answer() -> Option<u32> { Some(42) } // ok");
    assert_eq!(rs.len(), 1);
    assert!(rs[0].iter().any(|s| s.kind == TokenKind::Keyword && s.text == "pub"));
    assert!(rs[0].iter().any(|s| s.kind == TokenKind::TypeName && s.text == "Option"));
    assert!(rs[0].iter().any(|s| s.kind == TokenKind::Number && s.text == "42"));
    assert!(rs[0].iter().any(|s| s.kind == TokenKind::Comment && s.text.contains("// ok")));

    let json = highlight_code(SyntaxLang::Json, "{\"ready\": true, \"port\": 23080}");
    assert!(json[0].iter().any(|s| s.kind == TokenKind::Key && s.text == "\"ready\""));
    assert!(json[0].iter().any(|s| s.kind == TokenKind::Keyword && s.text == "true"));
    assert!(json[0].iter().any(|s| s.kind == TokenKind::Number && s.text == "23080"));

    let bash = highlight_code(SyntaxLang::Bash, "export TOKEN=\"$DSH_API_TOKEN\" # note");
    assert!(bash[0].iter().any(|s| s.kind == TokenKind::Keyword && s.text == "export"));
    assert!(bash[0].iter().any(|s| s.kind == TokenKind::String && s.text.contains("DSH_API_TOKEN")));
    assert!(bash[0].iter().any(|s| s.kind == TokenKind::Comment && s.text.contains("# note")));

    let sql = highlight_code(SyntaxLang::Sql, "SELECT id FROM sessions WHERE id = 'abc' -- tail");
    assert!(sql[0].iter().any(|s| s.kind == TokenKind::Keyword && s.text == "SELECT"));
    assert!(sql[0].iter().any(|s| s.kind == TokenKind::String && s.text == "'abc'"));
    assert!(sql[0].iter().any(|s| s.kind == TokenKind::Comment));

    let diff = highlight_code(SyntaxLang::Diff, "@@ -1,2 +1,2 @@\n-old\n+new");
    assert_eq!(diff[0][0].kind, TokenKind::DiffHunk);
    assert_eq!(diff[1][0].kind, TokenKind::DiffDel);
    assert_eq!(diff[2][0].kind, TokenKind::DiffAdd);
  }

  #[test]
  fn parses_rfc4180_csv_and_tsv_with_quotes_and_truncation() {
    let csv = "name,note,score\n\"Alice, Jr.\",\"says \"\"hi\"\"\",98\nBob,ok,85\nCarol,extra,77\n";
    let parsed = parse_delimited_table(csv, ',', 2);
    assert_eq!(parsed.headers, vec!["name", "note", "score"]);
    assert_eq!(parsed.total_rows, 3);
    assert!(parsed.truncated);
    assert_eq!(parsed.rows.len(), 2);
    assert_eq!(parsed.rows[0], vec!["Alice, Jr.", "says \"hi\"", "98"]);

    let tsv = "k\tv\na\t1\n";
    let tsv_parsed = parse_delimited_table(tsv, '\t', 10);
    assert_eq!(tsv_parsed.headers, vec!["k", "v"]);
    assert_eq!(tsv_parsed.rows, vec![vec!["a", "1"]]);
    assert!(!tsv_parsed.truncated);
  }

  #[test]
  fn validates_pdf_magic_and_size_bounds() {
    let ok_uri = encode_pdf_data_uri(b"%PDF-1.7\n%%EOF\n").expect("valid pdf");
    assert!(ok_uri.starts_with("data:application/pdf;base64,"));
    assert!(encode_pdf_data_uri(b"not a pdf").is_err());
    assert!(encode_pdf_data_uri(&[]).is_err());
    assert!(encode_pdf_data_uri(&vec![0u8; MAX_PDF_PREVIEW_BYTES + 1]).is_err());
  }

  #[test]
  fn highlights_go_cpp_java_html_css_and_markdown() {
    assert_eq!(SyntaxLang::from_path("main.go"), SyntaxLang::Go);
    assert_eq!(SyntaxLang::from_path("engine.cpp"), SyntaxLang::Cpp);
    assert_eq!(SyntaxLang::from_path("App.java"), SyntaxLang::Java);
    assert_eq!(SyntaxLang::from_path("index.html"), SyntaxLang::Html);
    assert_eq!(SyntaxLang::from_path("styles.css"), SyntaxLang::Css);
    assert_eq!(SyntaxLang::from_path("README"), SyntaxLang::Markdown);

    let go = highlight_code(SyntaxLang::Go, "func main() { defer close(ch) }");
    assert!(go[0].iter().any(|s| s.kind == TokenKind::Keyword && s.text == "func"));
    assert!(go[0].iter().any(|s| s.kind == TokenKind::Keyword && s.text == "defer"));

    let cpp = highlight_code(SyntaxLang::Cpp, "#include <vector>\nconstexpr int n = 42;");
    assert_eq!(cpp[0][0].kind, TokenKind::Attribute);
    assert!(cpp[1].iter().any(|s| s.kind == TokenKind::Keyword && s.text == "constexpr"));

    let java = highlight_code(SyntaxLang::Java, "@Override\npublic class Service {}");
    assert_eq!(java[0][0].kind, TokenKind::Attribute);
    assert!(java[1].iter().any(|s| s.kind == TokenKind::Keyword && s.text == "class"));

    let html = highlight_code(SyntaxLang::Html, "<div class=\"card\"><!-- ok --></div>");
    assert!(html[0].iter().any(|s| s.kind == TokenKind::Keyword && s.text == "<div"));
    assert!(html[0].iter().any(|s| s.kind == TokenKind::Attribute && s.text == "class"));
    assert!(html[0].iter().any(|s| s.kind == TokenKind::String && s.text == "\"card\""));
    assert!(html[0].iter().any(|s| s.kind == TokenKind::Comment));

    let css = highlight_code(SyntaxLang::Css, "@media screen { color: #ff00aa; --gap: 8px; }");
    assert!(css[0].iter().any(|s| s.kind == TokenKind::Attribute && s.text == "@media"));
    assert!(css[0].iter().any(|s| s.kind == TokenKind::Key && s.text == "color"));
    assert!(css[0].iter().any(|s| s.kind == TokenKind::Number && s.text == "#ff00aa"));
    assert!(css[0].iter().any(|s| s.kind == TokenKind::Variable && s.text == "--gap"));

    let md = highlight_code(SyntaxLang::Markdown, "## Title\nSee `code` and [Doc](docs/a.md)");
    assert_eq!(md[0][0].kind, TokenKind::Keyword);
    assert!(md[1].iter().any(|s| s.kind == TokenKind::String && s.text == "`code`"));
    assert!(md[1].iter().any(|s| s.kind == TokenKind::Key && s.text == "(docs/a.md)"));
  }

  #[test]
  fn detects_html_paths_and_enforces_iframe_sandbox_invariants() {
    assert!(is_html_path("index.html"));
    assert!(is_html_path("reports/summary.HTM"));
    assert!(is_html_path("docs/page.xhtml"));
    assert!(!is_html_path("README.md"));
    assert!(!is_html_path("app.tsx"));

    assert_eq!(html_iframe_sandbox_attr(false), "");
    assert_eq!(html_iframe_sandbox_attr(true), "allow-scripts");
    assert!(!html_iframe_sandbox_attr(true).contains("allow-same-origin"));
    assert!(!html_iframe_sandbox_attr(false).contains("allow-same-origin"));
  }

  #[test]
  fn sanitizes_html_scripts_inline_events_dangerous_urls_and_meta_refresh() {
    let dirty = concat!(
      "<!DOCTYPE html><html><head>",
      "<meta charset=\"utf-8\">",
      "<meta http-equiv=\"refresh\" content=\"0;url=https://evil.example\">",
      "<base href=\"https://evil.example/\">",
      "<style>body { color: #111; }\n@import url(https://evil.example/a.css);</style>",
      "<script>alert('xss')</script>",
      "</head><body onload=\"evil()\">",
      "<h1 onclick='boom()' data-ok=\"1\">Hello</h1>",
      "<a href=\"javascript:alert(1)\">bad1</a>",
      "<a href=\"&#106;avascript:alert(2)\">bad2</a>",
      "<a href=\"https://example.com/docs\">good</a>",
      "<img src=\"data:image/svg+xml,<svg onload=alert(1)>\" alt=\"svg\">",
      "<img src=\"data:image/png;base64,AAAA\" alt=\"png\">",
      "<iframe src=\"https://evil.example\">nested</iframe>",
      "<div style=\"background: url(javascript:alert(1))\">styled</div>",
      "</body></html>"
    );

    let clean = sanitize_html_for_safe_preview(dirty);
    assert!(clean.stripped_scripts >= 4, "expected script/meta-refresh/base/iframe stripped");
    assert_eq!(clean.stripped_events, 2, "expected onload & onclick stripped");
    assert_eq!(clean.stripped_urls, 5, "expected js/entity-js/svg-data/inline-css/@import stripped");
    assert!(!clean.html.contains("alert('xss')"));
    assert!(!clean.html.contains("<script"));
    assert!(!clean.html.contains("<iframe"));
    assert!(!clean.html.contains("http-equiv"));
    assert!(!clean.html.contains("<base"));
    assert!(!clean.html.contains("onload="));
    assert!(!clean.html.contains("onclick="));
    assert!(!clean.html.contains("javascript:"));
    assert!(!clean.html.contains("data:image/svg+xml"));
    assert!(clean.html.contains("charset=\"utf-8\""));
    assert!(clean.html.contains("data-ok=\"1\""));
    assert!(clean.html.contains("href=\"https://example.com/docs\""));
    assert!(clean.html.contains("src=\"data:image/png;base64,AAAA\""));
    assert!(clean.html.contains("body { color: #111; }"));
  }

  #[test]
  fn handles_unclosed_script_tag_without_leaking_payload() {
    let dirty = "<p>Safe</p><script>window.top.location='evil'";
    let clean = sanitize_html_for_safe_preview(dirty);
    assert_eq!(clean.stripped_scripts, 1);
    assert_eq!(clean.html, "<p>Safe</p>");
  }

  fn build_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    fn crc32(data: &[u8]) -> u32 {
      let mut crc = 0xffff_ffffu32;
      for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
          crc = if crc & 1 != 0 {
            (crc >> 1) ^ 0xedb8_8320
          } else {
            crc >> 1
          };
        }
      }
      !crc
    }

    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in entries {
      let offset = out.len() as u32;
      let crc = crc32(data);
      let len = data.len() as u32;
      let name_bytes = name.as_bytes();
      let name_len = name_bytes.len() as u16;

      // Local file header
      out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
      out.extend_from_slice(&20u16.to_le_bytes());
      out.extend_from_slice(&0u16.to_le_bytes());
      out.extend_from_slice(&0u16.to_le_bytes()); // stored
      out.extend_from_slice(&0u16.to_le_bytes());
      out.extend_from_slice(&0u16.to_le_bytes());
      out.extend_from_slice(&crc.to_le_bytes());
      out.extend_from_slice(&len.to_le_bytes());
      out.extend_from_slice(&len.to_le_bytes());
      out.extend_from_slice(&name_len.to_le_bytes());
      out.extend_from_slice(&0u16.to_le_bytes());
      out.extend_from_slice(name_bytes);
      out.extend_from_slice(data);

      // Central directory header
      central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
      central.extend_from_slice(&20u16.to_le_bytes());
      central.extend_from_slice(&20u16.to_le_bytes());
      central.extend_from_slice(&0u16.to_le_bytes());
      central.extend_from_slice(&0u16.to_le_bytes());
      central.extend_from_slice(&0u16.to_le_bytes());
      central.extend_from_slice(&0u16.to_le_bytes());
      central.extend_from_slice(&crc.to_le_bytes());
      central.extend_from_slice(&len.to_le_bytes());
      central.extend_from_slice(&len.to_le_bytes());
      central.extend_from_slice(&name_len.to_le_bytes());
      central.extend_from_slice(&0u16.to_le_bytes());
      central.extend_from_slice(&0u16.to_le_bytes());
      central.extend_from_slice(&0u16.to_le_bytes());
      central.extend_from_slice(&0u16.to_le_bytes());
      central.extend_from_slice(&0u32.to_le_bytes());
      central.extend_from_slice(&offset.to_le_bytes());
      central.extend_from_slice(name_bytes);
    }

    let cd_offset = out.len() as u32;
    let cd_size = central.len() as u32;
    out.extend_from_slice(&central);

    // End of central directory
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
  }

  #[test]
  fn detects_spreadsheets_and_formats_excel_column_headers() {
    assert_eq!(spreadsheet_kind_for_path("report.xlsx"), Some("XLSX"));
    assert_eq!(spreadsheet_kind_for_path("legacy.XLS"), Some("XLS"));
    assert_eq!(spreadsheet_kind_for_path("fast.xlsb"), Some("XLSB"));
    assert_eq!(spreadsheet_kind_for_path("calc.ods"), Some("ODS"));
    assert_eq!(spreadsheet_kind_for_path("notes.csv"), None);

    assert_eq!(excel_col_name(0), "A");
    assert_eq!(excel_col_name(25), "Z");
    assert_eq!(excel_col_name(26), "AA");
    assert_eq!(excel_col_name(27), "AB");
  }

  #[test]
  fn parses_multi_sheet_xlsx_with_cached_formulas_and_merged_cells() {
    let content_types = br#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
  <Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
  <Override PartName="/xl/worksheets/sheet2.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
</Types>"#;

    let root_rels = br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
</Relationships>"#;

    let workbook = br#"<?xml version="1.0" encoding="UTF-8"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets>
    <sheet name="Summary" sheetId="1" r:id="rId1"/>
    <sheet name="Metrics" sheetId="2" r:id="rId2"/>
  </sheets>
</workbook>"#;

    let wb_rels = br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/>
</Relationships>"#;

    let sheet1 = br#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1">
      <c r="A1" t="inlineStr"><is><t>Quarter</t></is></c>
      <c r="B1" t="inlineStr"><is><t>Total</t></is></c>
    </row>
    <row r="2">
      <c r="A2" t="inlineStr"><is><t>Q1</t></is></c>
      <c r="B2"><f>SUM(10,32)</f><v>42</v></c>
    </row>
    <row r="3">
      <c r="A3" t="b"><v>1</v></c>
      <c r="B3"><f>B2*2</f></c>
    </row>
  </sheetData>
  <mergeCells count="1"><mergeCell ref="A1:B1"/></mergeCells>
</worksheet>"#;

    let sheet2 = br#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1">
      <c r="A1" t="inlineStr"><is><t>Latency</t></is></c>
      <c r="B1"><v>12.5</v></c>
    </row>
  </sheetData>
</worksheet>"#;

    let xlsx_bytes = build_stored_zip(&[
      ("[Content_Types].xml", content_types),
      ("_rels/.rels", root_rels),
      ("xl/workbook.xml", workbook),
      ("xl/_rels/workbook.xml.rels", wb_rels),
      ("xl/worksheets/sheet1.xml", sheet1),
      ("xl/worksheets/sheet2.xml", sheet2),
    ]);

    let parsed = parse_spreadsheet_bytes_for("reports/q1.xlsx", &xlsx_bytes, true)
      .expect("valid xlsx parses cleanly");
    assert_eq!(parsed.kind_label, "XLSX");
    assert_eq!(parsed.sheets.len(), 2);

    let s1 = &parsed.sheets[0];
    assert_eq!(s1.name, "Summary");
    assert_eq!(s1.col_headers, vec!["A", "B"]);
    assert_eq!(s1.total_rows, 3);
    assert_eq!(s1.total_cols, 2);
    assert_eq!(s1.merged_count, 1);
    assert!(s1.rows[0][0].is_merged);
    assert!(s1.rows[0][1].is_merged);
    assert_eq!(s1.rows[0][0].text, "Quarter");
    assert_eq!(s1.rows[1][1].text, "42");
    assert_eq!(s1.rows[2][0].text, "TRUE");
    assert_eq!(s1.rows[2][1].text, "=B2*2");

    let s2 = &parsed.sheets[1];
    assert_eq!(s2.name, "Metrics");
    assert_eq!(s2.rows[0][0].text, "Latency");
    assert_eq!(s2.rows[0][1].text, "12.5");

    assert!(parse_spreadsheet_bytes_for("empty.xlsx", &[], true).is_err());
    assert!(parse_spreadsheet_bytes_for("bad.xlsx", b"not-a-zip", false).is_err());
  }
}
