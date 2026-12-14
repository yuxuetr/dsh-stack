//! Composer autocomplete trigger detection (`/` slash commands & skills, `@` file & session
//! references), canonical mention formatting, and client-side sent-message secret masking
//! aligned with official `ui-file-reference` and `ui-secret-mask`.

use dsh_client_rs::FileReferenceCandidate;

/// Active completion trigger detected at the end of a composer draft.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComposerTrigger {
  /// Leading slash command or skill invocation (e.g. `/comp`, `/skill`).
  Slash {
    /// Byte offset where the `/` token starts (always 0 after optional leading spaces).
    start: usize,
    /// Query text after `/`.
    query: String,
  },
  /// Trailing `@path` or `@"path with spaces` mention token.
  At {
    /// Byte offset where `@` starts.
    start: usize,
    /// Path or session search query following `@` or `@"`.
    query: String,
    /// Whether the user opened a quoted `@"` mention.
    quoted: bool,
  },
}

/// Detect an active `/` or `@` autocomplete trigger at the end of `draft`.
///
/// - Leading `/<query>` triggers slash completion only while the first token has no whitespace or
///   newline (so typing `/permission workspace-write` closes the popup once arguments begin).
/// - `@<query>` or `@"<query>` triggers reference completion only when `@` begins at index 0 or
///   immediately after whitespace (ignoring email addresses like `user@example.com`).
pub fn detect_composer_trigger(draft: &str) -> Option<ComposerTrigger> {
  if draft.is_empty() {
    return None;
  }

  // 1. Check trailing `@"..."` quoted mention first.
  if let Some(at_pos) = find_trailing_quoted_at(draft) {
    let query = &draft[at_pos + 2..];
    return Some(ComposerTrigger::At {
      start: at_pos,
      query: query.to_string(),
      quoted: true,
    });
  }

  // 2. Check trailing unquoted `@token` preceded by start-of-string or whitespace.
  if let Some(at_pos) = find_trailing_plain_at(draft) {
    let query = &draft[at_pos + 1..];
    return Some(ComposerTrigger::At {
      start: at_pos,
      query: query.to_string(),
      quoted: false,
    });
  }

  // 3. Check leading `/command` token with no whitespace after `/`.
  let leading_ws = draft.len() - draft.trim_start_matches([' ', '\t']).len();
  let rest = &draft[leading_ws..];
  if let Some(after_slash) = rest.strip_prefix('/')
    && !after_slash.contains(char::is_whitespace)
  {
    return Some(ComposerTrigger::Slash {
      start: leading_ws,
      query: after_slash.to_string(),
    });
  }

  None
}

fn find_trailing_quoted_at(draft: &str) -> Option<usize> {
  let bytes = draft.as_bytes();
  let mut idx = bytes.len();
  while idx >= 2 {
    idx -= 1;
    if bytes[idx] == b'"' {
      if bytes[idx - 1] == b'@' {
        let start = idx - 1;
        let preceded_by_boundary = start == 0
          || draft[..start]
            .chars()
            .next_back()
            .is_some_and(char::is_whitespace);
        if preceded_by_boundary {
          return Some(start);
        }
      }
      // Closing quote encountered before any opening `@"`.
      return None;
    }
    if bytes[idx] == b'\n' || bytes[idx] == b'\r' {
      return None;
    }
  }
  None
}

fn find_trailing_plain_at(draft: &str) -> Option<usize> {
  let last_ws_end = draft
    .char_indices()
    .rev()
    .find(|(_, ch)| ch.is_whitespace())
    .map(|(i, ch)| i + ch.len_utf8())
    .unwrap_or(0);
  let token = &draft[last_ws_end..];
  if token.starts_with('@') && !token.starts_with("@\"") {
    Some(last_ws_end)
  } else {
    None
  }
}

/// Format a selected file or directory candidate as canonical prompt text
/// (`packages/context/file-reference/src/grammar.ts`).
pub fn format_file_mention(
  candidate: &FileReferenceCandidate,
  preserve_quote: bool,
) -> Option<String> {
  let path = if candidate.kind == "directory" {
    format!("{}/", candidate.path)
  } else {
    candidate.path.clone()
  };
  if path
    .chars()
    .any(|ch| ch == '"' || ch.is_control())
  {
    return None;
  }
  let quoted = preserve_quote || path.chars().any(char::is_whitespace);
  if !quoted {
    Some(format!("@{path}"))
  } else if candidate.kind == "directory" {
    // Keep the quote open so completion can descend into the directory.
    Some(format!("@\"{path}"))
  } else {
    Some(format!("@\"{path}\""))
  }
}

/// Replace the active trigger span at the end of `draft` with `replacement`.
pub fn apply_completion(
  draft: &str,
  trigger: &ComposerTrigger,
  replacement: &str,
  append_space: bool,
) -> String {
  let start = match trigger {
    ComposerTrigger::Slash { start, .. } | ComposerTrigger::At { start, .. } => *start,
  };
  let prefix = draft.get(..start).unwrap_or("");
  if append_space {
    format!("{prefix}{replacement} ")
  } else {
    format!("{prefix}{replacement}")
  }
}

/// Parse the leading `/name` from a submitted composer line (returning `name` without `/`).
pub fn parse_leading_slash_command(line: &str) -> Option<&str> {
  let trimmed = line.trim_start();
  let rest = trimmed.strip_prefix('/')?;
  let name = rest.split_whitespace().next()?;
  if name.is_empty() { None } else { Some(name) }
}

// ---------------------------------------------------------------------------
// Client-side Secret Masking (aligned with `packages/client/ui-secret-mask`)
// ---------------------------------------------------------------------------

/// Result of scanning user message text for sensitive credentials.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MaskedText {
  pub masked: String,
  pub redaction_count: usize,
}

#[derive(Clone, Copy)]
enum PrefixedShape {
  Run,
  Bounded,
  Sk,
  Google,
  Jwt,
}

#[derive(Clone, Copy)]
enum CharClass {
  Key,
  Alnum,
  Word,
  AlnumDash,
  UpperAlnum,
}

impl CharClass {
  fn matches(self, b: u8) -> bool {
    match self {
      Self::Key => b.is_ascii_alphanumeric() || b == b'_' || b == b'-',
      Self::Alnum => b.is_ascii_alphanumeric(),
      Self::Word => b.is_ascii_alphanumeric() || b == b'_',
      Self::AlnumDash => b.is_ascii_alphanumeric() || b == b'-',
      Self::UpperAlnum => b.is_ascii_uppercase() || b.is_ascii_digit(),
    }
  }
}

struct PrefixedRule {
  literal: &'static str,
  shape: PrefixedShape,
  class: CharClass,
  min: usize,
  max: usize,
}

const PREFIXED_RULES: &[PrefixedRule] = &[
  PrefixedRule { literal: "sk-", shape: PrefixedShape::Sk, class: CharClass::Key, min: 20, max: 0 },
  PrefixedRule { literal: "AIza", shape: PrefixedShape::Google, class: CharClass::Key, min: 35, max: 0 },
  PrefixedRule { literal: "ghp_", shape: PrefixedShape::Run, class: CharClass::Alnum, min: 36, max: 0 },
  PrefixedRule { literal: "gho_", shape: PrefixedShape::Run, class: CharClass::Alnum, min: 36, max: 0 },
  PrefixedRule { literal: "ghu_", shape: PrefixedShape::Run, class: CharClass::Alnum, min: 36, max: 0 },
  PrefixedRule { literal: "ghs_", shape: PrefixedShape::Run, class: CharClass::Alnum, min: 36, max: 0 },
  PrefixedRule { literal: "ghr_", shape: PrefixedShape::Run, class: CharClass::Alnum, min: 36, max: 0 },
  PrefixedRule { literal: "github_pat_", shape: PrefixedShape::Run, class: CharClass::Word, min: 22, max: 0 },
  PrefixedRule { literal: "glpat-", shape: PrefixedShape::Run, class: CharClass::Key, min: 20, max: 0 },
  PrefixedRule { literal: "npm_", shape: PrefixedShape::Run, class: CharClass::Alnum, min: 36, max: 0 },
  PrefixedRule { literal: "hf_", shape: PrefixedShape::Run, class: CharClass::Alnum, min: 30, max: 0 },
  PrefixedRule { literal: "AKIA", shape: PrefixedShape::Bounded, class: CharClass::UpperAlnum, min: 16, max: 16 },
  PrefixedRule { literal: "ASIA", shape: PrefixedShape::Bounded, class: CharClass::UpperAlnum, min: 16, max: 16 },
  PrefixedRule { literal: "LTAI", shape: PrefixedShape::Bounded, class: CharClass::Alnum, min: 12, max: 20 },
  PrefixedRule { literal: "AKID", shape: PrefixedShape::Bounded, class: CharClass::Alnum, min: 28, max: 36 },
  PrefixedRule { literal: "xoxa-", shape: PrefixedShape::Run, class: CharClass::AlnumDash, min: 10, max: 0 },
  PrefixedRule { literal: "xoxb-", shape: PrefixedShape::Run, class: CharClass::AlnumDash, min: 10, max: 0 },
  PrefixedRule { literal: "xoxp-", shape: PrefixedShape::Run, class: CharClass::AlnumDash, min: 10, max: 0 },
  PrefixedRule { literal: "xoxr-", shape: PrefixedShape::Run, class: CharClass::AlnumDash, min: 10, max: 0 },
  PrefixedRule { literal: "xoxs-", shape: PrefixedShape::Run, class: CharClass::AlnumDash, min: 10, max: 0 },
  PrefixedRule { literal: "sk_live_", shape: PrefixedShape::Run, class: CharClass::Alnum, min: 16, max: 0 },
  PrefixedRule { literal: "sk_test_", shape: PrefixedShape::Run, class: CharClass::Alnum, min: 16, max: 0 },
  PrefixedRule { literal: "rk_live_", shape: PrefixedShape::Run, class: CharClass::Alnum, min: 16, max: 0 },
  PrefixedRule { literal: "rk_test_", shape: PrefixedShape::Run, class: CharClass::Alnum, min: 16, max: 0 },
  PrefixedRule { literal: "whsec_", shape: PrefixedShape::Run, class: CharClass::Alnum, min: 24, max: 0 },
  PrefixedRule { literal: "eyJ", shape: PrefixedShape::Jwt, class: CharClass::Key, min: 8, max: 2048 },
];

const VISIBLE_PREFIX_CHARS: usize = 8;

#[derive(Clone, Copy, PartialEq, Eq)]
enum MatchKind {
  KeyBlock,
  AddressPassword,
  Prefixed,
}

#[derive(Clone, Copy)]
struct SecretSpan {
  start: usize,
  end: usize,
  kind: MatchKind,
}

/// Mask API keys, cloud tokens, JWTs, URL credentials, and PEM private key blocks for display.
pub fn mask_secrets(text: &str) -> MaskedText {
  let mut spans = collect_secret_spans(text);
  if spans.is_empty() {
    return MaskedText {
      masked: text.to_string(),
      redaction_count: 0,
    };
  }
  spans.sort_by_key(|s| (s.start, std::cmp::Reverse(s.end)));

  // Filter overlapping spans, keeping earliest / widest match.
  let mut merged: Vec<SecretSpan> = Vec::with_capacity(spans.len());
  for span in spans {
    if let Some(last) = merged.last()
      && span.start < last.end
    {
      continue;
    }
    merged.push(span);
  }

  let mut out = String::with_capacity(text.len());
  let mut cursor = 0usize;
  for span in &merged {
    if let Some(plain) = text.get(cursor..span.start) {
      out.push_str(plain);
    }
    if let Some(secret) = text.get(span.start..span.end) {
      match span.kind {
        MatchKind::KeyBlock => out.push_str(&mask_key_block(secret)),
        MatchKind::AddressPassword => out.push_str(&mask_preserving_newlines(secret)),
        MatchKind::Prefixed => {
          let visible_len = secret
            .char_indices()
            .nth(VISIBLE_PREFIX_CHARS)
            .map(|(i, _)| i)
            .unwrap_or(secret.len());
          out.push_str(&secret[..visible_len]);
          let hidden_chars = secret[visible_len..].chars().count();
          for _ in 0..hidden_chars {
            out.push('*');
          }
        }
      }
    }
    cursor = span.end;
  }
  if let Some(tail) = text.get(cursor..) {
    out.push_str(tail);
  }

  MaskedText {
    masked: out,
    redaction_count: merged.len(),
  }
}

fn collect_secret_spans(text: &str) -> Vec<SecretSpan> {
  let mut spans = Vec::new();
  collect_key_block_spans(text, &mut spans);
  collect_url_password_spans(text, &mut spans);
  collect_prefixed_spans(text, &mut spans);
  spans
}

fn collect_key_block_spans(text: &str, out: &mut Vec<SecretSpan>) {
  let mut offset = 0usize;
  while let Some(rel) = text[offset..].find("-----BEGIN ") {
    let start = offset + rel;
    let after_begin = &text[start + "-----BEGIN ".len()..];
    if let Some(header_end_rel) = after_begin.find("-----") {
      let label = &after_begin[..header_end_rel];
      if label.contains("PRIVATE KEY") && !label.contains('\n') {
        let search_from = start + "-----BEGIN ".len() + header_end_rel + 5;
        let end = if let Some(end_marker) = text[search_from..].find("-----END ") {
          let end_start = search_from + end_marker;
          let end_line_len = text[end_start..]
            .find('\n')
            .unwrap_or(text.len() - end_start);
          end_start + end_line_len
        } else {
          text.len()
        };
        out.push(SecretSpan {
          start,
          end,
          kind: MatchKind::KeyBlock,
        });
        offset = end;
        continue;
      }
    }
    offset = start + "-----BEGIN ".len();
  }
}

fn collect_url_password_spans(text: &str, out: &mut Vec<SecretSpan>) {
  let bytes = text.as_bytes();
  let mut offset = 0usize;
  while let Some(rel) = text[offset..].find("://") {
    let sep = offset + rel;
    // Verify scheme before `://`.
    let mut scheme_start = sep;
    while scheme_start > 0 {
      let b = bytes[scheme_start - 1];
      if b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'+' | b'.' | b'-') {
        scheme_start -= 1;
      } else {
        break;
      }
    }
    let has_scheme = scheme_start < sep && bytes[scheme_start].is_ascii_lowercase();
    let authority_start = sep + 3;
    if has_scheme && authority_start < bytes.len() {
      let mut idx = authority_start;
      let mut colon_pos = None;
      let mut at_pos = None;
      while idx < bytes.len() {
        let b = bytes[idx];
        if b.is_ascii_whitespace() || matches!(b, b'/' | b'?' | b'#') {
          break;
        }
        if b == b':' && colon_pos.is_none() {
          colon_pos = Some(idx);
        } else if b == b'@' {
          at_pos = Some(idx);
          break;
        }
        idx += 1;
      }
      if let (Some(c), Some(a)) = (colon_pos, at_pos)
        && c > authority_start
        && a > c + 1
      {
        out.push(SecretSpan {
          start: c + 1,
          end: a,
          kind: MatchKind::AddressPassword,
        });
      }
    }
    offset = sep + 3;
  }
}

fn collect_prefixed_spans(text: &str, out: &mut Vec<SecretSpan>) {
  let bytes = text.as_bytes();
  for rule in PREFIXED_RULES {
    let mut search = 0usize;
    while let Some(rel) = text[search..].find(rule.literal) {
      let start = search + rel;
      // Avoid matching in the middle of an alphanumeric/word identifier.
      if start > 0 && is_word_byte(bytes[start - 1]) {
        search = start + 1;
        continue;
      }
      let after = start + rule.literal.len();
      if let Some(end) = match_prefixed_tail(bytes, after, rule) {
        out.push(SecretSpan {
          start,
          end,
          kind: MatchKind::Prefixed,
        });
        search = end;
      } else {
        search = start + 1;
      }
    }
  }
}

fn match_prefixed_tail(bytes: &[u8], after: usize, rule: &PrefixedRule) -> Option<usize> {
  match rule.shape {
    PrefixedShape::Jwt => match_jwt_tail(bytes, after, rule.min, rule.max),
    PrefixedShape::Run | PrefixedShape::Sk | PrefixedShape::Google | PrefixedShape::Bounded => {
      let mut end = after;
      while end < bytes.len() && rule.class.matches(bytes[end]) {
        end += 1;
      }
      let run_len = end - after;
      match rule.shape {
        PrefixedShape::Run => (run_len >= rule.min).then_some(end),
        PrefixedShape::Google => {
          (run_len == rule.min && !next_is_word(bytes, end)).then_some(end)
        }
        PrefixedShape::Bounded => {
          (run_len >= rule.min && run_len <= rule.max && !next_is_word(bytes, end)).then_some(end)
        }
        PrefixedShape::Sk => {
          if run_len < rule.min {
            return None;
          }
          let probe_end = end.min(after + 256);
          let has_digit = bytes[after..probe_end]
            .iter()
            .any(u8::is_ascii_digit);
          has_digit.then_some(end)
        }
        PrefixedShape::Jwt => None,
      }
    }
  }
}

fn match_jwt_tail(bytes: &[u8], after: usize, min: usize, max: usize) -> Option<usize> {
  let mut idx = after;
  while idx < bytes.len() && CharClass::Key.matches(bytes[idx]) {
    idx += 1;
  }
  let seg1 = idx - after;
  if seg1 < min || seg1 > max {
    return None;
  }
  if !bytes.get(idx..idx + 4).is_some_and(|s| s == b".eyJ") {
    return None;
  }
  let seg2_start = idx + 1;
  idx += 4;
  while idx < bytes.len() && CharClass::Key.matches(bytes[idx]) {
    idx += 1;
  }
  let seg2 = idx - seg2_start;
  if seg2 < min || seg2 > max {
    return None;
  }
  if bytes.get(idx).copied() != Some(b'.') {
    return None;
  }
  let seg3_start = idx + 1;
  idx += 1;
  while idx < bytes.len() && CharClass::Key.matches(bytes[idx]) {
    idx += 1;
  }
  let seg3 = idx - seg3_start;
  if seg3 < min || seg3 > max {
    return None;
  }
  Some(idx)
}

fn is_word_byte(b: u8) -> bool {
  b.is_ascii_alphanumeric() || b == b'_'
}

fn next_is_word(bytes: &[u8], idx: usize) -> bool {
  bytes.get(idx).copied().is_some_and(is_word_byte)
}

fn mask_key_block(block: &str) -> String {
  let lines: Vec<&str> = block.split('\n').collect();
  if lines.len() <= 1 {
    return mask_preserving_newlines(block);
  }
  let mut out = Vec::with_capacity(lines.len());
  for (idx, line) in lines.iter().enumerate() {
    let keep = idx == 0 || (idx + 1 == lines.len() && line.starts_with("-----END "));
    if keep {
      out.push((*line).to_string());
    } else {
      out.push(mask_preserving_newlines(line));
    }
  }
  out.join("\n")
}

fn mask_preserving_newlines(s: &str) -> String {
  s.chars()
    .map(|ch| if ch == '\n' || ch == '\r' { ch } else { '*' })
    .collect()
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn detects_slash_and_at_triggers_without_email_false_positives() {
    assert_eq!(
      detect_composer_trigger("/comp"),
      Some(ComposerTrigger::Slash {
        start: 0,
        query: "comp".to_string(),
      })
    );
    // Arguments after space end slash popup.
    assert_eq!(detect_composer_trigger("/permission workspace-write"), None);
    // Email address is NOT an `@` mention trigger.
    assert_eq!(detect_composer_trigger("contact dev@example.com"), None);
    // Standalone `@path` triggers at exact byte offset.
    assert_eq!(
      detect_composer_trigger("Inspect @src/main"),
      Some(ComposerTrigger::At {
        start: 8,
        query: "src/main".to_string(),
        quoted: false,
      })
    );
    // Quoted `@"my dir/file` supports spaces.
    assert_eq!(
      detect_composer_trigger("Open @\"docs/my plan"),
      Some(ComposerTrigger::At {
        start: 5,
        query: "docs/my plan".to_string(),
        quoted: true,
      })
    );
  }

  #[test]
  fn formats_file_mentions_and_applies_completion() {
    let file = FileReferenceCandidate {
      path: "src/lib.rs".to_string(),
      kind: "file".to_string(),
    };
    assert_eq!(
      format_file_mention(&file, false).as_deref(),
      Some("@src/lib.rs")
    );
    let spaced_dir = FileReferenceCandidate {
      path: "my docs".to_string(),
      kind: "directory".to_string(),
    };
    assert_eq!(
      format_file_mention(&spaced_dir, false).as_deref(),
      Some("@\"my docs/")
    );

    let trigger = ComposerTrigger::At {
      start: 5,
      query: "src/l".to_string(),
      quoted: false,
    };
    assert_eq!(
      apply_completion("read @src/l", &trigger, "@src/lib.rs", true),
      "read @src/lib.rs "
    );
  }

  #[test]
  fn masks_api_keys_jwts_url_passwords_and_pem_blocks() {
    let api_key = "sk-proj-1234567890abcdefABCDEF1234";
    let res = mask_secrets(&format!("Use key {api_key} please"));
    assert_eq!(res.redaction_count, 1);
    assert!(res.masked.contains("sk-proj-**************************"));
    assert!(!res.masked.contains("1234567890"));

    // Hyphenated identifier without digit should NOT match `sk-`.
    let benign = mask_secrets("package sk-alpha-beta-gamma-delta-epsilon");
    assert_eq!(benign.redaction_count, 0);

    // URL credentials mask only the password.
    let url = mask_secrets("postgres://admin:supersecret99@db.internal:5432/app");
    assert_eq!(url.redaction_count, 1);
    assert_eq!(
      url.masked,
      "postgres://admin:*************@db.internal:5432/app"
    );

    // JWT masks past first 8 characters.
    let jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.abcDEF1234567890";
    let jwt_res = mask_secrets(jwt);
    assert_eq!(jwt_res.redaction_count, 1);
    assert!(jwt_res.masked.starts_with("eyJhbGci****"));
    assert!(!jwt_res.masked.contains("abcDEF1234567890"));

    // PEM block keeps BEGIN/END lines and masks body lines.
    let pem = "-----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBgkqhkiG9w0\n-----END PRIVATE KEY-----";
    let pem_res = mask_secrets(pem);
    assert_eq!(pem_res.redaction_count, 1);
    assert_eq!(
      pem_res.masked,
      "-----BEGIN PRIVATE KEY-----\n***********************\n-----END PRIVATE KEY-----"
    );
  }
}
