//! Pure-Rust safe Markdown AST builder and Dioxus 0.7 renderer built on `pulldown-cmark`.
//!
//! Renders native Dioxus elements with zero `dangerous_inner_html` so strict CSP and
//! XSS invariants hold across Desktop, Mobile, and Web targets.

use std::collections::HashMap;

use dioxus::prelude::*;
use dsh_client_rs::{WorkspaceByteRange, WorkspaceByteReadOptions};
use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

use crate::clipboard;
use crate::i18n::Locale;
use crate::state::AppState;
use crate::syntax::{SyntaxLang, TokenKind, highlight_code};
use crate::views::file_preview::{
  MAX_IMAGE_PREVIEW_BYTES, encode_image_data_uri_for, image_mime_for_path,
};

/// Allowed link URL check rejecting `javascript:`, `data:`, `vbscript:`, etc.
pub fn is_safe_url(raw: &str) -> bool {
  let trimmed = raw.trim();
  if trimmed.is_empty() {
    return false;
  }
  if trimmed.starts_with('#') || trimmed.starts_with('/') {
    return !trimmed.starts_with("//");
  }
  let lower = trimmed.to_ascii_lowercase();
  lower.starts_with("https://")
    || lower.starts_with("http://")
    || lower.starts_with("mailto:")
}

/// Safe workspace-relative link check (blocks schemes like `javascript:`/`data:` and protocol-relative `//`).
pub fn is_safe_relative_doc_link(raw: &str) -> bool {
  let trimmed = raw.trim();
  if trimmed.is_empty()
    || trimmed.starts_with('#')
    || trimmed.starts_with("//")
    || trimmed.contains(['\0', '\r', '\n'])
  {
    return false;
  }
  let prefix_end = trimmed.find(['/', '?', '#']).unwrap_or(trimmed.len());
  let head = &trimmed[..prefix_end];
  !head.contains(':')
}

/// Strip `#fragment` and `?query` suffixes from a relative link or image reference.
fn strip_url_suffix(raw: &str) -> &str {
  let no_hash = raw.split('#').next().unwrap_or(raw);
  no_hash.split('?').next().unwrap_or(no_hash)
}

/// Resolve a relative Markdown target against `base_file`, rejecting any `..` traversal above workspace root.
pub fn resolve_workspace_relative_path(base_file: &str, rel_target: &str) -> Option<String> {
  let trimmed = rel_target.trim();
  if !is_safe_relative_doc_link(trimmed) {
    return None;
  }
  let clean_target = strip_url_suffix(trimmed).trim();
  if clean_target.is_empty() || clean_target.contains('\\') {
    return None;
  }

  let mut segments: Vec<&str> = Vec::new();
  if !clean_target.starts_with('/') {
    let base_clean = base_file.trim().trim_matches('/');
    if let Some((parent, _)) = base_clean.rsplit_once('/') {
      for seg in parent.split('/') {
        if !seg.is_empty() && seg != "." && seg != ".." {
          segments.push(seg);
        }
      }
    }
  }

  for seg in clean_target.split('/') {
    match seg {
      "" | "." => {}
      ".." => {
        segments.pop()?;
      }
      other => segments.push(other),
    }
  }

  if segments.is_empty() {
    None
  } else {
    Some(segments.join("/"))
  }
}

/// Classification of a Markdown image `src` attribute after security validation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageSrcKind {
  External(String),
  WorkspaceRelative(String),
  Unsafe,
}

/// Validate a Markdown image source URL (allows `https://`/`http://` and safe raster workspace paths; blocks SVG/JS/data).
pub fn classify_image_src(raw: &str) -> ImageSrcKind {
  let trimmed = raw.trim();
  if trimmed.is_empty() || trimmed.contains(['\0', '\r', '\n']) {
    return ImageSrcKind::Unsafe;
  }
  let lower = trimmed.to_ascii_lowercase();
  if lower.starts_with("https://") || lower.starts_with("http://") {
    return ImageSrcKind::External(trimmed.to_string());
  }
  if is_safe_relative_doc_link(trimmed) {
    let path_only = strip_url_suffix(trimmed);
    if image_mime_for_path(path_only).is_some() {
      return ImageSrcKind::WorkspaceRelative(trimmed.to_string());
    }
  }
  ImageSrcKind::Unsafe
}

/// One table-of-contents heading entry extracted from a parsed Markdown document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MdTocItem {
  pub id: String,
  pub level: u8,
  pub text: String,
}

/// Inline rich-text segment inside a block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MdInline {
  Text(String),
  Code(String),
  InlineMath(String),
  DisplayMath(String),
  SoftBreak,
  HardBreak,
  Strong(Vec<MdInline>),
  Emphasis(Vec<MdInline>),
  Strikethrough(Vec<MdInline>),
  Link {
    href: String,
    children: Vec<MdInline>,
  },
  Image {
    src: String,
    alt: String,
    title: String,
  },
}

/// One list item (optionally a GFM task item).
#[derive(Debug, Clone, PartialEq)]
pub struct MdListItem {
  pub checked: Option<bool>,
  pub blocks: Vec<MdBlock>,
}

/// Structured GFM table.
#[derive(Debug, Clone, PartialEq)]
pub struct MdTable {
  pub alignments: Vec<Alignment>,
  pub headers: Vec<Vec<MdInline>>,
  pub rows: Vec<Vec<Vec<MdInline>>>,
}

/// Top-level or nested Markdown block element.
#[derive(Debug, Clone, PartialEq)]
pub enum MdBlock {
  Heading {
    level: u8,
    inlines: Vec<MdInline>,
  },
  Paragraph(Vec<MdInline>),
  BlockQuote(Vec<MdBlock>),
  CodeBlock {
    lang: Option<String>,
    code: String,
  },
  List {
    ordered_start: Option<u64>,
    items: Vec<MdListItem>,
  },
  Table(MdTable),
  Rule,
}

enum Container {
  Document(Vec<MdBlock>),
  Heading {
    level: u8,
    inlines: Vec<MdInline>,
  },
  Paragraph(Vec<MdInline>),
  BlockQuote(Vec<MdBlock>),
  CodeBlock {
    lang: Option<String>,
    code: String,
  },
  List {
    ordered_start: Option<u64>,
    items: Vec<MdListItem>,
  },
  ListItem {
    checked: Option<bool>,
    blocks: Vec<MdBlock>,
    pending_inlines: Vec<MdInline>,
  },
  Table {
    alignments: Vec<Alignment>,
    headers: Vec<Vec<MdInline>>,
    rows: Vec<Vec<Vec<MdInline>>>,
    in_head: bool,
  },
  TableRow {
    cells: Vec<Vec<MdInline>>,
  },
  TableCell(Vec<MdInline>),
  Strong(Vec<MdInline>),
  Emphasis(Vec<MdInline>),
  Strikethrough(Vec<MdInline>),
  Link {
    href: String,
    children: Vec<MdInline>,
  },
  Image {
    src: String,
    title: String,
    alt_parts: Vec<String>,
  },
}

fn heading_number(level: HeadingLevel) -> u8 {
  match level {
    HeadingLevel::H1 => 1,
    HeadingLevel::H2 => 2,
    HeadingLevel::H3 => 3,
    HeadingLevel::H4 => 4,
    HeadingLevel::H5 => 5,
    HeadingLevel::H6 => 6,
  }
}

fn push_inline(stack: &mut [Container], item: MdInline) {
  for frame in stack.iter_mut().rev() {
    match frame {
      Container::Heading { inlines, .. }
      | Container::Paragraph(inlines)
      | Container::TableCell(inlines)
      | Container::Strong(inlines)
      | Container::Emphasis(inlines)
      | Container::Strikethrough(inlines)
      | Container::Link {
        children: inlines, ..
      } => {
        inlines.push(item);
        return;
      }
      Container::ListItem {
        pending_inlines, ..
      } => {
        pending_inlines.push(item);
        return;
      }
      Container::Image { alt_parts, .. } => {
        match item {
          MdInline::Text(t) | MdInline::Code(t) => alt_parts.push(t),
          MdInline::SoftBreak | MdInline::HardBreak => alt_parts.push(" ".to_string()),
          _ => {}
        }
        return;
      }
      Container::CodeBlock { code, .. } => {
        match item {
          MdInline::Text(t) | MdInline::Code(t) => code.push_str(&t),
          MdInline::SoftBreak | MdInline::HardBreak => code.push('\n'),
          _ => {}
        }
        return;
      }
      _ => {}
    }
  }
}

fn push_block(stack: &mut [Container], block: MdBlock) {
  for frame in stack.iter_mut().rev() {
    match frame {
      Container::Document(blocks) | Container::BlockQuote(blocks) => {
        blocks.push(block);
        return;
      }
      Container::ListItem {
        blocks,
        pending_inlines,
        ..
      } => {
        if !pending_inlines.is_empty() {
          let taken = std::mem::take(pending_inlines);
          blocks.push(MdBlock::Paragraph(taken));
        }
        blocks.push(block);
        return;
      }
      _ => {}
    }
  }
}

/// Parse a Markdown string into structured `MdBlock` elements.
pub fn parse_markdown(input: &str) -> Vec<MdBlock> {
  let options = Options::ENABLE_TABLES
    | Options::ENABLE_STRIKETHROUGH
    | Options::ENABLE_TASKLISTS
    | Options::ENABLE_MATH;
  let parser = Parser::new_ext(input, options);
  let mut stack = vec![Container::Document(Vec::new())];

  for event in parser {
    match event {
      Event::Start(tag) => match tag {
        Tag::Heading { level, .. } => {
          stack.push(Container::Heading {
            level: heading_number(level),
            inlines: Vec::new(),
          });
        }
        Tag::Paragraph => stack.push(Container::Paragraph(Vec::new())),
        Tag::BlockQuote(_) => stack.push(Container::BlockQuote(Vec::new())),
        Tag::CodeBlock(kind) => {
          let lang = match kind {
            CodeBlockKind::Fenced(info) => {
              let first = info.split_whitespace().next().unwrap_or("").trim();
              if first.is_empty() {
                None
              } else {
                Some(first.to_string())
              }
            }
            CodeBlockKind::Indented => None,
          };
          stack.push(Container::CodeBlock {
            lang,
            code: String::new(),
          });
        }
        Tag::List(start) => stack.push(Container::List {
          ordered_start: start,
          items: Vec::new(),
        }),
        Tag::Item => stack.push(Container::ListItem {
          checked: None,
          blocks: Vec::new(),
          pending_inlines: Vec::new(),
        }),
        Tag::Table(alignments) => stack.push(Container::Table {
          alignments,
          headers: Vec::new(),
          rows: Vec::new(),
          in_head: false,
        }),
        Tag::TableHead => {
          if let Some(Container::Table { in_head, .. }) = stack.last_mut() {
            *in_head = true;
          }
          stack.push(Container::TableRow { cells: Vec::new() });
        }
        Tag::TableRow => stack.push(Container::TableRow { cells: Vec::new() }),
        Tag::TableCell => stack.push(Container::TableCell(Vec::new())),
        Tag::Strong => stack.push(Container::Strong(Vec::new())),
        Tag::Emphasis => stack.push(Container::Emphasis(Vec::new())),
        Tag::Strikethrough => stack.push(Container::Strikethrough(Vec::new())),
        Tag::Link { dest_url, .. } => stack.push(Container::Link {
          href: dest_url.to_string(),
          children: Vec::new(),
        }),
        Tag::Image {
          dest_url, title, ..
        } => stack.push(Container::Image {
          src: dest_url.to_string(),
          title: title.to_string(),
          alt_parts: Vec::new(),
        }),
        _ => {}
      },
      Event::End(tag_end) => match tag_end {
        TagEnd::Heading(_) => {
          if let Some(Container::Heading { level, inlines }) = stack.pop() {
            push_block(&mut stack, MdBlock::Heading { level, inlines });
          }
        }
        TagEnd::Paragraph => {
          if let Some(Container::Paragraph(inlines)) = stack.pop() {
            push_block(&mut stack, MdBlock::Paragraph(inlines));
          }
        }
        TagEnd::BlockQuote(_) => {
          if let Some(Container::BlockQuote(blocks)) = stack.pop() {
            push_block(&mut stack, MdBlock::BlockQuote(blocks));
          }
        }
        TagEnd::CodeBlock => {
          if let Some(Container::CodeBlock { lang, code }) = stack.pop() {
            let trimmed = code.trim_end_matches('\n').to_string();
            push_block(&mut stack, MdBlock::CodeBlock { lang, code: trimmed });
          }
        }
        TagEnd::List(_) => {
          if let Some(Container::List {
            ordered_start,
            items,
          }) = stack.pop()
          {
            push_block(
              &mut stack,
              MdBlock::List {
                ordered_start,
                items,
              },
            );
          }
        }
        TagEnd::Item => {
          if let Some(Container::ListItem {
            checked,
            mut blocks,
            pending_inlines,
          }) = stack.pop()
          {
            if !pending_inlines.is_empty() {
              blocks.push(MdBlock::Paragraph(pending_inlines));
            }
            if let Some(Container::List { items, .. }) = stack.last_mut() {
              items.push(MdListItem { checked, blocks });
            }
          }
        }
        TagEnd::TableHead => {
          if let Some(Container::TableRow { cells }) = stack.pop()
            && let Some(Container::Table {
              headers, in_head, ..
            }) = stack.last_mut()
          {
            *headers = cells;
            *in_head = false;
          }
        }
        TagEnd::TableRow => {
          if let Some(Container::TableRow { cells }) = stack.pop()
            && let Some(Container::Table { rows, .. }) = stack.last_mut()
          {
            rows.push(cells);
          }
        }
        TagEnd::TableCell => {
          if let Some(Container::TableCell(inlines)) = stack.pop()
            && let Some(Container::TableRow { cells }) = stack.last_mut()
          {
            cells.push(inlines);
          }
        }
        TagEnd::Table => {
          if let Some(Container::Table {
            alignments,
            headers,
            rows,
            ..
          }) = stack.pop()
          {
            push_block(
              &mut stack,
              MdBlock::Table(MdTable {
                alignments,
                headers,
                rows,
              }),
            );
          }
        }
        TagEnd::Strong => {
          if let Some(Container::Strong(children)) = stack.pop() {
            push_inline(&mut stack, MdInline::Strong(children));
          }
        }
        TagEnd::Emphasis => {
          if let Some(Container::Emphasis(children)) = stack.pop() {
            push_inline(&mut stack, MdInline::Emphasis(children));
          }
        }
        TagEnd::Strikethrough => {
          if let Some(Container::Strikethrough(children)) = stack.pop() {
            push_inline(&mut stack, MdInline::Strikethrough(children));
          }
        }
        TagEnd::Link => {
          if let Some(Container::Link { href, children }) = stack.pop() {
            if is_safe_url(&href) || is_safe_relative_doc_link(&href) {
              push_inline(&mut stack, MdInline::Link { href, children });
            } else {
              for child in children {
                push_inline(&mut stack, child);
              }
            }
          }
        }
        TagEnd::Image => {
          if let Some(Container::Image {
            src,
            title,
            alt_parts,
          }) = stack.pop()
          {
            let alt = alt_parts.concat();
            push_inline(&mut stack, MdInline::Image { src, alt, title });
          }
        }
        _ => {}
      },
      Event::Text(text) => {
        if let Some(Container::CodeBlock { code, .. }) = stack.last_mut() {
          code.push_str(&text);
        } else {
          push_inline(&mut stack, MdInline::Text(text.to_string()));
        }
      }
      Event::Code(code) => {
        push_inline(&mut stack, MdInline::Code(code.to_string()));
      }
      Event::InlineMath(tex) => {
        push_inline(&mut stack, MdInline::InlineMath(tex.to_string()));
      }
      Event::DisplayMath(tex) => {
        push_inline(&mut stack, MdInline::DisplayMath(tex.to_string()));
      }
      Event::SoftBreak => push_inline(&mut stack, MdInline::SoftBreak),
      Event::HardBreak => push_inline(&mut stack, MdInline::HardBreak),
      Event::Rule => push_block(&mut stack, MdBlock::Rule),
      Event::TaskListMarker(is_checked) => {
        for frame in stack.iter_mut().rev() {
          if let Container::ListItem { checked, .. } = frame {
            *checked = Some(is_checked);
            break;
          }
        }
      }
      Event::Html(html) | Event::InlineHtml(html) => {
        // Render raw HTML literally as escaped text rather than injecting innerHTML.
        push_inline(&mut stack, MdInline::Text(html.to_string()));
      }
      _ => {}
    }
  }

  // Close any unclosed streaming block gracefully (e.g., an in-progress fenced code block).
  while stack.len() > 1 {
    if let Some(frame) = stack.pop() {
      match frame {
        Container::Paragraph(inlines) => push_block(&mut stack, MdBlock::Paragraph(inlines)),
        Container::Heading { level, inlines } => {
          push_block(&mut stack, MdBlock::Heading { level, inlines });
        }
        Container::CodeBlock { lang, code } => {
          push_block(&mut stack, MdBlock::CodeBlock { lang, code });
        }
        Container::BlockQuote(blocks) => push_block(&mut stack, MdBlock::BlockQuote(blocks)),
        Container::List {
          ordered_start,
          items,
        } => {
          push_block(
            &mut stack,
            MdBlock::List {
              ordered_start,
              items,
            },
          );
        }
        Container::ListItem {
          checked,
          mut blocks,
          pending_inlines,
        } => {
          if !pending_inlines.is_empty() {
            blocks.push(MdBlock::Paragraph(pending_inlines));
          }
          if let Some(Container::List { items, .. }) = stack.last_mut() {
            items.push(MdListItem { checked, blocks });
          }
        }
        _ => {}
      }
    }
  }

  match stack.pop() {
    Some(Container::Document(blocks)) => blocks,
    _ => Vec::new(),
  }
}

/// Flatten inline segments to plain text (used for heading TOC labels and anchor slugs).
pub fn inlines_plain_text(inlines: &[MdInline]) -> String {
  let mut out = String::new();
  for item in inlines {
    match item {
      MdInline::Text(t)
      | MdInline::Code(t)
      | MdInline::InlineMath(t)
      | MdInline::DisplayMath(t) => out.push_str(t),
      MdInline::SoftBreak | MdInline::HardBreak => out.push(' '),
      MdInline::Strong(c)
      | MdInline::Emphasis(c)
      | MdInline::Strikethrough(c)
      | MdInline::Link { children: c, .. } => out.push_str(&inlines_plain_text(c)),
      MdInline::Image { alt, .. } => out.push_str(alt),
    }
  }
  out.trim().to_string()
}

/// Convert a heading title into a deterministic HTML anchor id (`md-h-...`).
pub fn slugify_heading(text: &str) -> String {
  let mut slug = String::new();
  let mut prev_dash = false;
  for ch in text.trim().chars() {
    if ch.is_alphanumeric() {
      for low in ch.to_lowercase() {
        slug.push(low);
      }
      prev_dash = false;
    } else if (ch.is_whitespace() || matches!(ch, '-' | '_' | '/' | '.')) && !prev_dash && !slug.is_empty() {
      slug.push('-');
      prev_dash = true;
    }
  }
  let trimmed = slug.trim_matches('-');
  if trimmed.is_empty() {
    "md-h-section".to_string()
  } else {
    format!("md-h-{trimmed}")
  }
}

fn next_unique_heading_id(counts: &mut HashMap<String, usize>, inlines: &[MdInline]) -> String {
  let base = slugify_heading(&inlines_plain_text(inlines));
  let entry = counts.entry(base.clone()).or_insert(0);
  *entry += 1;
  if *entry == 1 {
    base
  } else {
    format!("{base}-{}", *entry)
  }
}

/// Extract ordered Table of Contents entries from parsed Markdown blocks.
pub fn extract_markdown_toc(blocks: &[MdBlock]) -> Vec<MdTocItem> {
  let mut out = Vec::new();
  let mut counts = HashMap::new();
  collect_toc_blocks(blocks, &mut counts, &mut out);
  out
}

fn collect_toc_blocks(
  blocks: &[MdBlock],
  counts: &mut HashMap<String, usize>,
  out: &mut Vec<MdTocItem>,
) {
  for block in blocks {
    match block {
      MdBlock::Heading { level, inlines } => {
        let text = inlines_plain_text(inlines);
        let id = next_unique_heading_id(counts, inlines);
        if !text.is_empty() {
          out.push(MdTocItem {
            id,
            level: *level,
            text,
          });
        }
      }
      MdBlock::BlockQuote(children) => collect_toc_blocks(children, counts, out),
      MdBlock::List { items, .. } => {
        for item in items {
          collect_toc_blocks(&item.blocks, counts, out);
        }
      }
      _ => {}
    }
  }
}

#[derive(Clone, Default)]
struct MarkdownRenderCtx {
  session_id: Option<String>,
  base_path: Option<String>,
  on_navigate_relative: Option<EventHandler<String>>,
  on_quote_code: Option<EventHandler<(Option<String>, String)>>,
}

fn alignment_class(alignment: Alignment) -> &'static str {
  match alignment {
    Alignment::Center => "text-center",
    Alignment::Right => "text-right",
    Alignment::Left | Alignment::None => "text-left",
  }
}

#[component]
fn WorkspaceMarkdownImage(
  session_id: String,
  resolved_path: String,
  alt: String,
  title: String,
) -> Element {
  let state = try_use_context::<AppState>();
  let locale = state.map(|s| (s.locale)()).unwrap_or(Locale::ZhCn);
  let mut data_uri = use_signal(|| None::<String>);
  let mut failed = use_signal(|| None::<String>);
  let mut loading = use_signal(|| true);

  let sid_eff = session_id.clone();
  let path_eff = resolved_path.clone();
  use_effect(use_reactive((&sid_eff, &path_eff), move |(sid, path)| {
    loading.set(true);
    failed.set(None);
    data_uri.set(None);
    spawn(async move {
      let Some(client) = state.and_then(|s| s.client.peek().clone()) else {
        loading.set(false);
        return;
      };
      let loc = state.map(|s| *s.locale.peek()).unwrap_or(Locale::ZhCn);
      let Some(mime) = image_mime_for_path(&path) else {
        failed.set(Some(
          loc
            .pick("不支持内联渲染此图片格式", "Unsupported inline image format")
            .to_string(),
        ));
        loading.set(false);
        return;
      };
      let opts = WorkspaceByteReadOptions {
        range: Some(WorkspaceByteRange {
          offset: Some(0),
          length: Some((MAX_IMAGE_PREVIEW_BYTES + 1) as u64),
        }),
        base_file: None,
      };
      match client.read_workspace_file_bytes(sid, path, opts).await {
        Ok(bin) => {
          if !bin.eof || bin.data.len() > MAX_IMAGE_PREVIEW_BYTES {
            failed.set(Some(
              loc
                .pick("图片超过 5 MiB 预览上限", "Image exceeds 5 MiB preview limit")
                .to_string(),
            ));
          } else {
            match encode_image_data_uri_for(mime, &bin.data, loc) {
              Ok(uri) => data_uri.set(Some(uri)),
              Err(err) => failed.set(Some(err)),
            }
          }
        }
        Err(_) => {
          failed.set(Some(
            loc
              .pick("无法加载工作区图片", "Unable to load workspace image")
              .to_string(),
          ));
        }
      }
      loading.set(false);
    });
  }));

  if let Some(uri) = data_uri.read().clone() {
    let caption = if alt.is_empty() {
      resolved_path.clone()
    } else {
      alt.clone()
    };
    rsx! {
      img {
        src: "{uri}",
        alt: "{caption}",
        title: "{title}",
        loading: "lazy",
        class: "my-1.5 max-h-[420px] max-w-full rounded-md border border-border object-contain bg-background",
      }
    }
  } else if let Some(err) = failed.read().clone() {
    let label = if alt.is_empty() {
      resolved_path.clone()
    } else {
      alt.clone()
    };
    rsx! {
      span { class: "inline-flex items-center gap-1 rounded border border-border bg-muted/60 px-2 py-0.5 text-xs text-muted-foreground",
        "🖼 {label} ({err})"
      }
    }
  } else if loading() {
    rsx! {
      span { class: "inline-flex items-center gap-1 rounded border border-border/70 bg-muted/40 px-2 py-0.5 text-xs text-muted-foreground",
        "🖼 {resolved_path}..."
      }
    }
  } else {
    let label = if alt.is_empty() { resolved_path } else { alt };
    rsx! {
      span { class: "inline-flex items-center gap-1 rounded border border-border bg-muted/50 px-2 py-0.5 text-xs text-muted-foreground",
        "🖼 {label} · {locale.pick(\"需连接工作区加载\", \"Connect workspace to load\")}"
      }
    }
  }
}

fn render_inlines(inlines: &[MdInline], ctx: &MarkdownRenderCtx) -> Element {
  rsx! {
    for (idx, item) in inlines.iter().enumerate() {
      match item {
        MdInline::Text(t) => rsx! { span { key: "{idx}", "{t}" } },
        MdInline::Code(c) => rsx! {
          code {
            key: "{idx}",
            class: "rounded bg-muted px-1.5 py-0.5 text-[0.85em] font-medium text-foreground dsh-mono break-words",
            "{c}"
          }
        },
        MdInline::InlineMath(tex) => rsx! {
          MathFormulaView { key: "{idx}", tex: tex.clone(), display: false }
        },
        MdInline::DisplayMath(tex) => rsx! {
          MathFormulaView { key: "{idx}", tex: tex.clone(), display: true }
        },
        MdInline::SoftBreak => rsx! { "\n" },
        MdInline::HardBreak => rsx! { br { key: "{idx}" } },
        MdInline::Strong(children) => rsx! {
          strong { key: "{idx}", class: "font-semibold text-foreground", {render_inlines(children, ctx)} }
        },
        MdInline::Emphasis(children) => rsx! {
          em { key: "{idx}", class: "italic", {render_inlines(children, ctx)} }
        },
        MdInline::Strikethrough(children) => rsx! {
          del { key: "{idx}", class: "line-through opacity-75", {render_inlines(children, ctx)} }
        },
        MdInline::Image { src, alt, title } => match classify_image_src(src) {
          ImageSrcKind::External(url) => rsx! {
            img {
              key: "{idx}",
              src: "{url}",
              alt: "{alt}",
              title: "{title}",
              loading: "lazy",
              referrerpolicy: "no-referrer",
              class: "my-1.5 max-h-[420px] max-w-full rounded-md border border-border object-contain bg-background",
            }
          },
          ImageSrcKind::WorkspaceRelative(rel) => {
            if let (Some(sid), Some(base)) = (&ctx.session_id, &ctx.base_path)
              && let Some(resolved) = resolve_workspace_relative_path(base, &rel)
            {
              rsx! {
                WorkspaceMarkdownImage {
                  key: "{idx}:{resolved}",
                  session_id: sid.clone(),
                  resolved_path: resolved,
                  alt: alt.clone(),
                  title: title.clone(),
                }
              }
            } else {
              let label = if alt.is_empty() { rel } else { alt.clone() };
              rsx! {
                span {
                  key: "{idx}",
                  class: "inline-flex items-center gap-1 rounded border border-border bg-muted/50 px-2 py-0.5 text-xs text-muted-foreground",
                  "🖼 {label}"
                }
              }
            }
          }
          ImageSrcKind::Unsafe => {
            let label = if alt.is_empty() {
              "image".to_string()
            } else {
              alt.clone()
            };
            rsx! {
              span {
                key: "{idx}",
                class: "inline-flex items-center rounded border border-border/70 bg-muted/40 px-1.5 py-0.5 text-xs text-muted-foreground",
                "[{label}]"
              }
            }
          }
        },
        MdInline::Link { href, children } => {
          if href.starts_with('#') {
            rsx! {
              a {
                key: "{idx}",
                href: "{href}",
                class: "text-primary underline decoration-primary/40 underline-offset-2 hover:decoration-primary break-all",
                {render_inlines(children, ctx)}
              }
            }
          } else if is_safe_relative_doc_link(href)
            && let Some(base) = &ctx.base_path
            && let Some(handler) = ctx.on_navigate_relative
            && let Some(resolved) = resolve_workspace_relative_path(base, href)
          {
            rsx! {
              button {
                key: "{idx}",
                r#type: "button",
                title: "{resolved}",
                class: "inline text-left text-primary underline decoration-primary/40 underline-offset-2 hover:decoration-primary break-all cursor-pointer",
                onclick: move |_| handler.call(resolved.clone()),
                {render_inlines(children, ctx)}
              }
            }
          } else if is_safe_url(href) {
            let href_click = href.clone();
            rsx! {
              a {
                key: "{idx}",
                href: "{href}",
                target: "_blank",
                rel: "noopener noreferrer",
                class: "text-primary underline decoration-primary/40 underline-offset-2 hover:decoration-primary break-all",
                onclick: move |evt: MouseEvent| {
                  if cfg!(all(
                    feature = "desktop",
                    not(target_os = "ios"),
                    not(target_os = "android")
                  )) {
                    evt.prevent_default();
                    crate::desktop::open_external_url(&href_click);
                  }
                },
                {render_inlines(children, ctx)}
              }
            }
          } else {
            rsx! {
              span {
                key: "{idx}",
                class: "text-primary/80 underline decoration-dotted underline-offset-2 break-all",
                title: "{href}",
                {render_inlines(children, ctx)}
              }
            }
          }
        }
      }
    }
  }
}

fn render_blocks(
  blocks: &[MdBlock],
  ctx: &MarkdownRenderCtx,
  heading_counts: &mut HashMap<String, usize>,
) -> Element {
  rsx! {
    for (idx, block) in blocks.iter().enumerate() {
      match block {
        MdBlock::Heading { level, inlines } => {
          let heading_id = next_unique_heading_id(heading_counts, inlines);
          match level {
            1 => rsx! {
              h1 { key: "{idx}", id: "{heading_id}", class: "scroll-mt-3 text-base font-bold tracking-tight text-foreground pt-1",
                {render_inlines(inlines, ctx)}
              }
            },
            2 => rsx! {
              h2 { key: "{idx}", id: "{heading_id}", class: "scroll-mt-3 text-[15px] font-semibold tracking-tight text-foreground pt-1",
                {render_inlines(inlines, ctx)}
              }
            },
            3 => rsx! {
              h3 { key: "{idx}", id: "{heading_id}", class: "scroll-mt-3 text-sm font-semibold text-foreground pt-0.5",
                {render_inlines(inlines, ctx)}
              }
            },
            _ => rsx! {
              h4 { key: "{idx}", id: "{heading_id}", class: "scroll-mt-3 text-xs font-semibold uppercase tracking-wide text-muted-foreground pt-0.5",
                {render_inlines(inlines, ctx)}
              }
            },
          }
        }
        MdBlock::Paragraph(inlines) => rsx! {
          p { key: "{idx}", class: "leading-relaxed whitespace-pre-wrap break-words",
            {render_inlines(inlines, ctx)}
          }
        },
        MdBlock::BlockQuote(children) => rsx! {
          blockquote {
            key: "{idx}",
            class: "border-l-2 border-primary/50 bg-muted/35 pl-3 pr-2 py-1.5 rounded-r-md text-muted-foreground space-y-1.5",
            {render_blocks(children, ctx, heading_counts)}
          }
        },
        MdBlock::CodeBlock { lang, code } => {
          if lang
            .as_deref()
            .is_some_and(|l| l.eq_ignore_ascii_case("mermaid"))
          {
            rsx! {
              MermaidBlockCard { key: "{idx}", code: code.clone() }
            }
          } else {
            rsx! {
              CodeBlockCard {
                key: "{idx}",
                lang: lang.clone(),
                code: code.clone(),
                on_quote_code: ctx.on_quote_code,
              }
            }
          }
        }
        MdBlock::List {
          ordered_start,
          items,
        } => {
          if let Some(start) = ordered_start {
            rsx! {
              ol {
                key: "{idx}",
                start: "{start}",
                class: "list-decimal pl-5 space-y-1",
                for (i, item) in items.iter().enumerate() {
                  li { key: "{i}", class: "space-y-1",
                    {render_blocks(&item.blocks, ctx, heading_counts)}
                  }
                }
              }
            }
          } else {
            let has_tasks = items.iter().any(|item| item.checked.is_some());
            let ul_cls = if has_tasks {
              "space-y-1.5 pl-1"
            } else {
              "list-disc pl-5 space-y-1"
            };
            rsx! {
              ul { key: "{idx}", class: "{ul_cls}",
                for (i, item) in items.iter().enumerate() {
                  li { key: "{i}", class: "space-y-1",
                    if let Some(done) = item.checked {
                      div { class: "flex items-start gap-2",
                        span {
                          class: if done {
                            "mt-0.5 inline-flex h-4 w-4 shrink-0 items-center justify-center rounded border border-success bg-success/15 text-[10px] text-success font-bold"
                          } else {
                            "mt-0.5 inline-flex h-4 w-4 shrink-0 items-center justify-center rounded border border-border bg-background text-[10px] text-muted-foreground"
                          },
                          if done { "✓" } else { "" }
                        }
                        div { class: "min-w-0 flex-1 space-y-1", {render_blocks(&item.blocks, ctx, heading_counts)} }
                      }
                    } else {
                      {render_blocks(&item.blocks, ctx, heading_counts)}
                    }
                  }
                }
              }
            }
          }
        }
        MdBlock::Table(table) => rsx! {
          div { key: "{idx}", class: "max-w-full overflow-x-auto rounded-md border border-border",
            table { class: "w-full min-w-max border-collapse text-xs",
              if !table.headers.is_empty() {
                thead { class: "bg-muted/60 text-foreground",
                  tr {
                    for (ci, cell) in table.headers.iter().enumerate() {
                      {
                        let align = table.alignments.get(ci).copied().unwrap_or(Alignment::None);
                        let cls = format!(
                          "border-b border-border px-2.5 py-1.5 font-semibold {}",
                          alignment_class(align)
                        );
                        rsx! {
                          th { key: "{ci}", class: "{cls}", {render_inlines(cell, ctx)} }
                        }
                      }
                    }
                  }
                }
              }
              tbody {
                for (ri, row) in table.rows.iter().enumerate() {
                  tr { key: "{ri}", class: "border-t border-border/70 even:bg-muted/20",
                    for (ci, cell) in row.iter().enumerate() {
                      {
                        let align = table.alignments.get(ci).copied().unwrap_or(Alignment::None);
                        let cls = format!("px-2.5 py-1.5 align-top {}", alignment_class(align));
                        rsx! {
                          td { key: "{ci}", class: "{cls}", {render_inlines(cell, ctx)} }
                        }
                      }
                    }
                  }
                }
              }
            }
          }
        },
        MdBlock::Rule => rsx! {
          hr { key: "{idx}", class: "border-border my-2" }
        },
      }
    }
  }
}

#[component]
fn CodeBlockCard(
  lang: Option<String>,
  code: String,
  #[props(default)] on_quote_code: Option<EventHandler<(Option<String>, String)>>,
) -> Element {
  let locale = try_use_context::<crate::state::AppState>()
    .map(|s| (s.locale)())
    .unwrap_or(crate::i18n::Locale::ZhCn);
  let mut copied = use_signal(|| false);
  let mut copy_error = use_signal(|| false);
  let line_count = code.lines().count();
  let code_for_copy = code.clone();
  let lang_for_quote = lang.clone();
  let code_for_quote = code.clone();

  rsx! {
    div {
      class: "min-w-0 max-w-full overflow-hidden rounded-md border border-border bg-muted/50",
      onmouseleave: move |_| {
        if *copied.peek() || *copy_error.peek() {
          copied.set(false);
          copy_error.set(false);
        }
      },
      div { class: "flex items-center justify-between gap-2 border-b border-border bg-muted/80 px-3 py-1 text-[11px] text-muted-foreground dsh-mono",
        span { "{lang.as_deref().unwrap_or(\"text\")}" }
        div { class: "flex items-center gap-2",
          span {
            if locale == crate::i18n::Locale::EnUs {
              "{line_count} lines"
            } else {
              "{line_count} 行"
            }
          }
          if let Some(quote_handler) = on_quote_code {
            button {
              r#type: "button",
              title: locale.pick("引用此代码块回复", "Quote this code block"),
              class: "rounded border border-border/80 bg-background/70 px-1.5 py-0.5 text-[10px] font-sans text-foreground hover:bg-accent transition-colors whitespace-nowrap",
              onclick: move |_| {
                quote_handler.call((lang_for_quote.clone(), code_for_quote.clone()));
              },
              "{locale.pick(\"引用\", \"Quote\")}"
            }
          }
          button {
            r#type: "button",
            class: "rounded border border-border/80 bg-background/70 px-1.5 py-0.5 text-[10px] font-sans text-foreground hover:bg-accent transition-colors whitespace-nowrap",
            onclick: move |_| {
              let payload = code_for_copy.clone();
              spawn(async move {
                match clipboard::copy_text(payload).await {
                  Ok(()) => {
                    copy_error.set(false);
                    copied.set(true);
                  }
                  Err(_) => {
                    copied.set(false);
                    copy_error.set(true);
                  }
                }
              });
            },
            if copied() {
              "{locale.pick(\"✓ 已复制\", \"✓ Copied\")}"
            } else if copy_error() {
              "{locale.pick(\"复制失败\", \"Copy failed\")}"
            } else {
              "{locale.pick(\"复制\", \"Copy\")}"
            }
          }
        }
      }
      pre { class: "overflow-x-auto p-3 text-xs leading-relaxed text-foreground dsh-mono",
        HighlightedCodeView {
          lang: lang.as_deref().map(SyntaxLang::parse).unwrap_or(SyntaxLang::Plain),
          code: code.clone(),
          show_line_numbers: false,
        }
      }
    }
  }
}

/// Pure-Rust syntax-highlighted code renderer (zero `innerHTML`, zero `eval`).
#[component]
pub fn HighlightedCodeView(
  lang: SyntaxLang,
  code: String,
  #[props(default = false)] show_line_numbers: bool,
) -> Element {
  let lines = highlight_code(lang, &code);
  rsx! {
    code { class: "block dsh-mono text-xs leading-relaxed",
      for (line_idx, spans) in lines.into_iter().enumerate() {
        div { key: "{line_idx}", class: "flex min-w-max",
          if show_line_numbers {
            span { class: "mr-3 inline-block w-9 shrink-0 select-none text-right text-[11px] text-muted-foreground/70",
              "{line_idx + 1}"
            }
          }
          span { class: "whitespace-pre",
            if spans.is_empty() || (spans.len() == 1 && spans[0].text.is_empty()) {
              " "
            } else {
              for (si, span_item) in spans.into_iter().enumerate() {
                if span_item.kind == TokenKind::Plain {
                  span { key: "{si}", "{span_item.text}" }
                } else {
                  span { key: "{si}", class: "{span_item.kind.css_class()}", "{span_item.text}" }
                }
              }
            }
          }
        }
      }
    }
  }
}

// ---------------------------------------------------------------------------
// Pure-Rust Safe LaTeX -> Math AST / MathML Renderer (zero innerHTML / eval)
// ---------------------------------------------------------------------------

const MAX_MATH_DEPTH: usize = 24;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MathNode {
  Ident(String),
  Number(String),
  Op(String),
  Text(String),
  Frac {
    num: Vec<MathNode>,
    den: Vec<MathNode>,
  },
  Sqrt {
    index: Option<Vec<MathNode>>,
    rad: Vec<MathNode>,
  },
  Sup {
    base: Box<MathNode>,
    sup: Vec<MathNode>,
  },
  Sub {
    base: Box<MathNode>,
    sub: Vec<MathNode>,
  },
  SubSup {
    base: Box<MathNode>,
    sub: Vec<MathNode>,
    sup: Vec<MathNode>,
  },
  Group(Vec<MathNode>),
}

fn map_latex_symbol(cmd: &str) -> Option<&'static str> {
  match cmd {
    "alpha" => Some("α"),
    "beta" => Some("β"),
    "gamma" => Some("γ"),
    "delta" => Some("δ"),
    "epsilon" | "varepsilon" => Some("ε"),
    "zeta" => Some("ζ"),
    "eta" => Some("η"),
    "theta" | "vartheta" => Some("θ"),
    "iota" => Some("ι"),
    "kappa" => Some("κ"),
    "lambda" => Some("λ"),
    "mu" => Some("μ"),
    "nu" => Some("ν"),
    "xi" => Some("ξ"),
    "pi" => Some("π"),
    "rho" => Some("ρ"),
    "sigma" => Some("σ"),
    "tau" => Some("τ"),
    "upsilon" => Some("υ"),
    "phi" | "varphi" => Some("φ"),
    "chi" => Some("χ"),
    "psi" => Some("ψ"),
    "omega" => Some("ω"),
    "Gamma" => Some("Γ"),
    "Delta" => Some("Δ"),
    "Theta" => Some("Θ"),
    "Lambda" => Some("Λ"),
    "Xi" => Some("Ξ"),
    "Pi" => Some("Π"),
    "Sigma" => Some("Σ"),
    "Phi" => Some("Φ"),
    "Psi" => Some("Ψ"),
    "Omega" => Some("Ω"),
    "infty" => Some("∞"),
    "sum" => Some("∑"),
    "prod" => Some("∏"),
    "int" => Some("∫"),
    "oint" => Some("∮"),
    "partial" => Some("∂"),
    "nabla" => Some("∇"),
    "pm" => Some("±"),
    "mp" => Some("∓"),
    "times" => Some("×"),
    "cdot" => Some("·"),
    "div" => Some("÷"),
    "le" | "leq" => Some("≤"),
    "ge" | "geq" => Some("≥"),
    "ne" | "neq" => Some("≠"),
    "approx" => Some("≈"),
    "equiv" => Some("≡"),
    "sim" => Some("∼"),
    "propto" => Some("∝"),
    "in" => Some("∈"),
    "notin" => Some("∉"),
    "subset" => Some("⊂"),
    "subseteq" => Some("⊆"),
    "supset" => Some("⊃"),
    "supseteq" => Some("⊇"),
    "cup" => Some("∪"),
    "cap" => Some("∩"),
    "emptyset" | "varnothing" => Some("∅"),
    "forall" => Some("∀"),
    "exists" => Some("∃"),
    "neg" | "lnot" => Some("¬"),
    "land" => Some("∧"),
    "lor" => Some("∨"),
    "to" | "rightarrow" => Some("→"),
    "leftarrow" => Some("←"),
    "leftrightarrow" => Some("↔"),
    "Rightarrow" => Some("⇒"),
    "Leftarrow" => Some("⇐"),
    "Leftrightarrow" | "iff" => Some("⇔"),
    "mapsto" => Some("↦"),
    "dots" | "ldots" => Some("…"),
    "cdots" => Some("⋯"),
    "vdots" => Some("⋮"),
    "degree" | "circ" => Some("°"),
    "langle" => Some("⟨"),
    "rangle" => Some("⟩"),
    "lfloor" => Some("⌊"),
    "rfloor" => Some("⌋"),
    "lceil" => Some("⌈"),
    "rceil" => Some("⌉"),
    "quad" => Some("\u{2001}"),
    "qquad" => Some("\u{2001}\u{2001}"),
    "," | ";" | ":" => Some("\u{2009}"),
    "%" => Some("%"),
    "{" => Some("{"),
    "}" => Some("}"),
    "_" => Some("_"),
    "&" => Some("&"),
    "#" => Some("#"),
    "$" => Some("$"),
    "\\" => Some(" "),
    _ => None,
  }
}

struct LatexParser<'a> {
  chars: Vec<char>,
  pos: usize,
  _marker: std::marker::PhantomData<&'a str>,
}

impl<'a> LatexParser<'a> {
  fn new(src: &'a str) -> Self {
    Self {
      chars: src.chars().collect(),
      pos: 0,
      _marker: std::marker::PhantomData,
    }
  }

  fn peek(&self) -> Option<char> {
    self.chars.get(self.pos).copied()
  }

  fn next_char(&mut self) -> Option<char> {
    let ch = self.chars.get(self.pos).copied()?;
    self.pos += 1;
    Some(ch)
  }

  fn skip_ws(&mut self) {
    while self.peek().is_some_and(|c| c.is_whitespace()) {
      self.pos += 1;
    }
  }

  fn parse_seq(&mut self, stop: Option<char>, depth: usize) -> Vec<MathNode> {
    if depth >= MAX_MATH_DEPTH {
      return Vec::new();
    }
    let mut out = Vec::new();
    loop {
      self.skip_ws();
      let Some(ch) = self.peek() else {
        break;
      };
      if stop == Some(ch) {
        self.pos += 1;
        break;
      }
      let atom = match self.parse_atom(depth) {
        Some(node) => node,
        None => break,
      };
      let attached = self.attach_scripts(atom, depth);
      out.push(attached);
    }
    out
  }

  fn parse_group_or_atom(&mut self, depth: usize) -> Vec<MathNode> {
    if depth >= MAX_MATH_DEPTH {
      return Vec::new();
    }
    self.skip_ws();
    if self.peek() == Some('{') {
      self.pos += 1;
      self.parse_seq(Some('}'), depth + 1)
    } else if let Some(atom) = self.parse_atom(depth + 1) {
      vec![atom]
    } else {
      Vec::new()
    }
  }

  fn parse_bracket_arg(&mut self, depth: usize) -> Option<Vec<MathNode>> {
    self.skip_ws();
    if self.peek() == Some('[') {
      self.pos += 1;
      Some(self.parse_seq(Some(']'), depth + 1))
    } else {
      None
    }
  }

  fn parse_raw_braced_text(&mut self) -> String {
    self.skip_ws();
    if self.peek() != Some('{') {
      return self.next_char().map(|c| c.to_string()).unwrap_or_default();
    }
    self.pos += 1;
    let mut out = String::new();
    let mut balance = 1usize;
    while let Some(ch) = self.next_char() {
      match ch {
        '{' => {
          balance += 1;
          out.push(ch);
        }
        '}' => {
          balance -= 1;
          if balance == 0 {
            break;
          }
          out.push(ch);
        }
        _ => out.push(ch),
      }
    }
    out
  }

  fn attach_scripts(&mut self, base: MathNode, depth: usize) -> MathNode {
    let mut sub: Option<Vec<MathNode>> = None;
    let mut sup: Option<Vec<MathNode>> = None;
    for _ in 0..2 {
      self.skip_ws();
      match self.peek() {
        Some('_') if sub.is_none() => {
          self.pos += 1;
          sub = Some(self.parse_group_or_atom(depth + 1));
        }
        Some('^') if sup.is_none() => {
          self.pos += 1;
          sup = Some(self.parse_group_or_atom(depth + 1));
        }
        _ => break,
      }
    }
    match (sub, sup) {
      (Some(b), Some(p)) => MathNode::SubSup {
        base: Box::new(base),
        sub: b,
        sup: p,
      },
      (Some(b), None) => MathNode::Sub {
        base: Box::new(base),
        sub: b,
      },
      (None, Some(p)) => MathNode::Sup {
        base: Box::new(base),
        sup: p,
      },
      (None, None) => base,
    }
  }

  fn parse_atom(&mut self, depth: usize) -> Option<MathNode> {
    if depth >= MAX_MATH_DEPTH {
      return None;
    }
    let ch = self.next_char()?;
    match ch {
      '{' => Some(MathNode::Group(self.parse_seq(Some('}'), depth + 1))),
      '}' => None,
      '\\' => {
        let mut cmd = String::new();
        if let Some(first) = self.peek() {
          if first.is_ascii_alphabetic() {
            while let Some(c) = self.peek() {
              if c.is_ascii_alphabetic() {
                cmd.push(c);
                self.pos += 1;
              } else {
                break;
              }
            }
          } else {
            cmd.push(first);
            self.pos += 1;
          }
        }
        match cmd.as_str() {
          "frac" | "dfrac" | "tfrac" => {
            let num = self.parse_group_or_atom(depth + 1);
            let den = self.parse_group_or_atom(depth + 1);
            Some(MathNode::Frac { num, den })
          }
          "sqrt" => {
            let index = self.parse_bracket_arg(depth + 1);
            let rad = self.parse_group_or_atom(depth + 1);
            Some(MathNode::Sqrt { index, rad })
          }
          "text" | "mathrm" | "mathbf" | "mathit" | "mathcal" | "mathbb" | "operatorname" => {
            Some(MathNode::Text(self.parse_raw_braced_text()))
          }
          "left" | "right" => {
            self.skip_ws();
            if self.peek() == Some('.') {
              self.pos += 1;
              Some(MathNode::Text(String::new()))
            } else {
              self.parse_atom(depth + 1)
            }
          }
          "sin" | "cos" | "tan" | "log" | "ln" | "exp" | "lim" | "max" | "min" | "sup" | "inf"
          | "det" | "arg" | "gcd" => Some(MathNode::Text(cmd)),
          _ => {
            if let Some(sym) = map_latex_symbol(&cmd) {
              Some(MathNode::Op(sym.to_string()))
            } else if cmd.is_empty() {
              Some(MathNode::Text(String::new()))
            } else {
              Some(MathNode::Text(format!("\\{cmd}")))
            }
          }
        }
      }
      c if c.is_ascii_digit() => {
        let mut num = String::from(c);
        while let Some(next) = self.peek() {
          if next.is_ascii_digit() || next == '.' {
            num.push(next);
            self.pos += 1;
          } else {
            break;
          }
        }
        Some(MathNode::Number(num))
      }
      c if c.is_ascii_alphabetic() => Some(MathNode::Ident(c.to_string())),
      '-' => Some(MathNode::Op("−".to_string())),
      c => Some(MathNode::Op(c.to_string())),
    }
  }
}

/// Parse a LaTeX math expression into a safe, depth-bounded AST.
pub fn parse_latex_math(tex: &str) -> Vec<MathNode> {
  let mut parser = LatexParser::new(tex.trim());
  parser.parse_seq(None, 0)
}

fn escape_xml(raw: &str) -> String {
  let mut out = String::with_capacity(raw.len());
  for ch in raw.chars() {
    match ch {
      '&' => out.push_str("&amp;"),
      '<' => out.push_str("&lt;"),
      '>' => out.push_str("&gt;"),
      '"' => out.push_str("&quot;"),
      _ => out.push(ch),
    }
  }
  out
}

fn nodes_to_mathml(nodes: &[MathNode], out: &mut String) {
  for node in nodes {
    match node {
      MathNode::Ident(s) => {
        out.push_str("<mi>");
        out.push_str(&escape_xml(s));
        out.push_str("</mi>");
      }
      MathNode::Number(n) => {
        out.push_str("<mn>");
        out.push_str(&escape_xml(n));
        out.push_str("</mn>");
      }
      MathNode::Op(o) => {
        out.push_str("<mo>");
        out.push_str(&escape_xml(o));
        out.push_str("</mo>");
      }
      MathNode::Text(t) => {
        out.push_str("<mtext>");
        out.push_str(&escape_xml(t));
        out.push_str("</mtext>");
      }
      MathNode::Group(inner) => {
        out.push_str("<mrow>");
        nodes_to_mathml(inner, out);
        out.push_str("</mrow>");
      }
      MathNode::Frac { num, den } => {
        out.push_str("<mfrac><mrow>");
        nodes_to_mathml(num, out);
        out.push_str("</mrow><mrow>");
        nodes_to_mathml(den, out);
        out.push_str("</mrow></mfrac>");
      }
      MathNode::Sqrt { index: None, rad } => {
        out.push_str("<msqrt>");
        nodes_to_mathml(rad, out);
        out.push_str("</msqrt>");
      }
      MathNode::Sqrt {
        index: Some(idx),
        rad,
      } => {
        out.push_str("<mroot><mrow>");
        nodes_to_mathml(rad, out);
        out.push_str("</mrow><mrow>");
        nodes_to_mathml(idx, out);
        out.push_str("</mrow></mroot>");
      }
      MathNode::Sup { base, sup } => {
        out.push_str("<msup>");
        nodes_to_mathml(std::slice::from_ref(base.as_ref()), out);
        out.push_str("<mrow>");
        nodes_to_mathml(sup, out);
        out.push_str("</mrow></msup>");
      }
      MathNode::Sub { base, sub } => {
        out.push_str("<msub>");
        nodes_to_mathml(std::slice::from_ref(base.as_ref()), out);
        out.push_str("<mrow>");
        nodes_to_mathml(sub, out);
        out.push_str("</mrow></msub>");
      }
      MathNode::SubSup { base, sub, sup } => {
        out.push_str("<msubsup>");
        nodes_to_mathml(std::slice::from_ref(base.as_ref()), out);
        out.push_str("<mrow>");
        nodes_to_mathml(sub, out);
        out.push_str("</mrow><mrow>");
        nodes_to_mathml(sup, out);
        out.push_str("</mrow></msubsup>");
      }
    }
  }
}

/// Convert a LaTeX math expression into standards-compliant escaped MathML markup.
pub fn latex_to_mathml(tex: &str, display: bool) -> String {
  let nodes = parse_latex_math(tex);
  let disp = if display { "block" } else { "inline" };
  let mut out = format!(
    "<math xmlns=\"http://www.w3.org/1998/Math/MathML\" display=\"{disp}\"><mrow>"
  );
  nodes_to_mathml(&nodes, &mut out);
  out.push_str("</mrow></math>");
  out
}

fn render_math_nodes(nodes: &[MathNode]) -> Element {
  rsx! {
    for (idx, node) in nodes.iter().enumerate() {
      match node {
        MathNode::Ident(s) => rsx! {
          span { key: "{idx}", class: "italic font-serif px-[0.5px]", "{s}" }
        },
        MathNode::Number(n) => rsx! {
          span { key: "{idx}", class: "font-serif tabular-nums", "{n}" }
        },
        MathNode::Op(o) => {
          let spaced = matches!(
            o.as_str(),
            "=" | "+" | "−" | "×" | "÷" | "≤" | "≥" | "≠" | "≈" | "≡" | "→" | "⇒" | "⇔" | "∈" | "∉"
          );
          let cls = if spaced {
            "font-serif px-1"
          } else {
            "font-serif"
          };
          rsx! { span { key: "{idx}", class: "{cls}", "{o}" } }
        }
        MathNode::Text(t) => rsx! {
          span { key: "{idx}", class: "font-sans not-italic px-0.5 text-[0.92em]", "{t}" }
        },
        MathNode::Group(inner) => rsx! {
          span { key: "{idx}", class: "inline-flex items-baseline", {render_math_nodes(inner)} }
        },
        MathNode::Frac { num, den } => rsx! {
          span { key: "{idx}", class: "mx-0.5 inline-flex flex-col items-center align-middle leading-tight text-[0.88em]",
            span { class: "border-b border-current px-1 pb-0.5", {render_math_nodes(num)} }
            span { class: "px-1 pt-0.5", {render_math_nodes(den)} }
          }
        },
        MathNode::Sqrt { index, rad } => rsx! {
          span { key: "{idx}", class: "inline-flex items-baseline",
            if let Some(root_idx) = index {
              sup { class: "text-[0.65em] pr-0.5", {render_math_nodes(root_idx)} }
            }
            span { class: "font-serif select-none", "√" }
            span { class: "border-t border-current px-0.5", {render_math_nodes(rad)} }
          }
        },
        MathNode::Sup { base, sup } => rsx! {
          span { key: "{idx}", class: "inline-flex items-baseline",
            {render_math_nodes(std::slice::from_ref(base.as_ref()))}
            sup { class: "text-[0.72em] leading-none pl-[1px]", {render_math_nodes(sup)} }
          }
        },
        MathNode::Sub { base, sub } => rsx! {
          span { key: "{idx}", class: "inline-flex items-baseline",
            {render_math_nodes(std::slice::from_ref(base.as_ref()))}
            sub { class: "text-[0.72em] leading-none pl-[1px]", {render_math_nodes(sub)} }
          }
        },
        MathNode::SubSup { base, sub, sup } => rsx! {
          span { key: "{idx}", class: "inline-flex items-center",
            {render_math_nodes(std::slice::from_ref(base.as_ref()))}
            span { class: "inline-flex flex-col items-start text-[0.68em] leading-none pl-0.5",
              span { {render_math_nodes(sup)} }
              span { {render_math_nodes(sub)} }
            }
          }
        },
      }
    }
  }
}

#[component]
fn MathFormulaView(tex: String, display: bool) -> Element {
  let nodes = parse_latex_math(&tex);
  let locale = try_use_context::<crate::state::AppState>()
    .map(|s| (s.locale)())
    .unwrap_or(crate::i18n::Locale::ZhCn);
  let mut copied = use_signal(|| false);
  let tex_copy = tex.clone();

  if display {
    rsx! {
      span {
        role: "math",
        "aria-label": "{tex}",
        class: "my-2 flex items-center justify-between gap-2 overflow-x-auto rounded-md border border-border/70 bg-muted/30 px-3 py-2 text-base",
        span { class: "mx-auto inline-flex flex-wrap items-center justify-center gap-0.5 font-serif text-foreground",
          {render_math_nodes(&nodes)}
        }
        button {
          r#type: "button",
          class: "shrink-0 rounded border border-border/70 bg-background/70 px-1.5 py-0.5 text-[10px] font-sans text-muted-foreground hover:bg-accent hover:text-foreground whitespace-nowrap",
          title: locale.pick("复制 LaTeX 源码", "Copy LaTeX source"),
          onclick: move |_| {
            let payload = tex_copy.clone();
            spawn(async move {
              if clipboard::copy_text(payload).await.is_ok() {
                copied.set(true);
              }
            });
          },
          if copied() { "✓ TeX" } else { "TeX" }
        }
      }
    }
  } else {
    rsx! {
      span {
        role: "math",
        "aria-label": "{tex}",
        class: "inline-flex items-baseline rounded bg-muted/40 px-1 py-0.5 font-serif text-[0.98em] text-foreground",
        {render_math_nodes(&nodes)}
      }
    }
  }
}

// ---------------------------------------------------------------------------
// Structured Mermaid Diagram Preview & Source Toggle (zero innerHTML / eval)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MermaidEdge {
  pub from: String,
  pub label: Option<String>,
  pub to: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MermaidDiagram {
  pub kind: String,
  pub direction: Option<String>,
  pub nodes: Vec<(String, String)>,
  pub edges: Vec<MermaidEdge>,
}

fn clean_mermaid_node(raw: &str) -> (String, String) {
  let trimmed = raw.trim().trim_end_matches(';').trim();
  for (open, close) in [
    ("[\"", "\"]"),
    ("([", "])"),
    ("((", "))"),
    ("{{", "}}"),
    ("[", "]"),
    ("(", ")"),
    ("{", "}"),
  ] {
    if let Some(idx) = trimmed.find(open)
      && let Some(end) = trimmed.rfind(close)
      && end > idx + open.len()
    {
      let id = trimmed[..idx].trim();
      let label = trimmed[idx + open.len()..end].trim().trim_matches('"');
      if !id.is_empty() && !label.is_empty() {
        return (id.to_string(), label.to_string());
      }
    }
  }
  (trimmed.to_string(), trimmed.to_string())
}

/// Extract diagram kind, nodes, and edges from common Mermaid blocks for safe structured preview.
pub fn parse_mermaid_diagram(code: &str) -> MermaidDiagram {
  let mut kind = "diagram".to_string();
  let mut direction: Option<String> = None;
  let mut nodes: Vec<(String, String)> = Vec::new();
  let mut edges: Vec<MermaidEdge> = Vec::new();

  let mut upsert_node = |id: String, label: String| {
    if id.is_empty() {
      return;
    }
    if let Some(existing) = nodes.iter_mut().find(|(eid, _)| eid == &id) {
      if existing.1 == existing.0 && label != id {
        existing.1 = label;
      }
    } else {
      nodes.push((id, label));
    }
  };

  for raw_line in code.lines() {
    let line = raw_line.trim();
    if line.is_empty() || line.starts_with("%%") {
      continue;
    }
    if kind == "diagram" {
      let mut parts = line.split_whitespace();
      if let Some(head) = parts.next() {
        let lower = head.to_ascii_lowercase();
        if matches!(
          lower.as_str(),
          "flowchart"
            | "graph"
            | "sequencediagram"
            | "statediagram"
            | "statediagram-v2"
            | "classdiagram"
            | "erdiagram"
            | "pie"
            | "gantt"
            | "xychart-beta"
        ) {
          kind = head.to_string();
          direction = parts.next().map(String::from);
          continue;
        }
      }
    }

    // Sequence diagram message: `A ->> B: label` / `A -->> B: label` / `A -> B: label`
    if let Some((lhs_rhs, msg)) = line.split_once(':')
      && let Some(arrow) = ["-->>", "->>", "-->", "->"].iter().find(|a| lhs_rhs.contains(**a))
      && let Some((a, b)) = lhs_rhs.split_once(arrow)
    {
      let (from_id, from_lbl) = clean_mermaid_node(a);
      let (to_id, to_lbl) = clean_mermaid_node(b);
      upsert_node(from_id.clone(), from_lbl.clone());
      upsert_node(to_id.clone(), to_lbl.clone());
      let label_str = msg.trim();
      edges.push(MermaidEdge {
        from: from_lbl,
        label: (!label_str.is_empty()).then(|| label_str.to_string()),
        to: to_lbl,
      });
      continue;
    }

    // Flowchart / state edge: `A -->|label| B` or `A --> B` or `A ==> B`
    if let Some(arrow) = ["-->", "==>", "-.->", "---", "->"].iter().find(|a| line.contains(**a))
      && let Some((left, right)) = line.split_once(arrow)
    {
      let (from_id, from_lbl) = clean_mermaid_node(left);
      let right_trimmed = right.trim();
      let (label, target_raw) = if let Some(rest) = right_trimmed.strip_prefix('|')
        && let Some((lbl, after)) = rest.split_once('|')
      {
        (Some(lbl.trim().to_string()), after.trim())
      } else {
        (None, right_trimmed)
      };
      let (to_id, to_lbl) = clean_mermaid_node(target_raw);
      upsert_node(from_id, from_lbl.clone());
      upsert_node(to_id, to_lbl.clone());
      if !from_lbl.is_empty() && !to_lbl.is_empty() {
        edges.push(MermaidEdge {
          from: from_lbl,
          label,
          to: to_lbl,
        });
      }
    }
  }

  MermaidDiagram {
    kind,
    direction,
    nodes,
    edges,
  }
}

#[component]
fn MermaidBlockCard(code: String) -> Element {
  let locale = try_use_context::<crate::state::AppState>()
    .map(|s| (s.locale)())
    .unwrap_or(crate::i18n::Locale::ZhCn);
  let diagram = parse_mermaid_diagram(&code);
  let has_structure = !diagram.edges.is_empty() || !diagram.nodes.is_empty();
  let mut show_source = use_signal(move || !has_structure);
  let mut copied = use_signal(|| false);
  let code_for_copy = code.clone();

  rsx! {
    div { class: "min-w-0 max-w-full overflow-hidden rounded-md border border-border bg-muted/40",
      div { class: "flex items-center justify-between gap-2 border-b border-border bg-muted/80 px-3 py-1 text-[11px] text-muted-foreground",
        div { class: "flex items-center gap-1.5 dsh-mono",
          span { class: "font-semibold text-foreground", "mermaid" }
          span { class: "rounded bg-background/80 px-1.5 py-0.5 text-[10px]", "{diagram.kind}" }
          if let Some(dir) = &diagram.direction {
            span { class: "rounded bg-background/80 px-1 py-0.5 text-[10px]", "{dir}" }
          }
          if !diagram.edges.is_empty() {
            span { class: "text-[10px]",
              if locale == crate::i18n::Locale::EnUs {
                "{diagram.nodes.len()} nodes · {diagram.edges.len()} edges"
              } else {
                "{diagram.nodes.len()} 节点 · {diagram.edges.len()} 连线"
              }
            }
          }
        }
        div { class: "flex items-center gap-1.5",
          button {
            r#type: "button",
            class: "rounded border border-border/80 bg-background/70 px-1.5 py-0.5 text-[10px] text-foreground hover:bg-accent whitespace-nowrap",
            onclick: move |_| show_source.set(!show_source()),
            if show_source() {
              "{locale.pick(\"结构预览\", \"Preview\")}"
            } else {
              "{locale.pick(\"查看源码\", \"Source\")}"
            }
          }
          button {
            r#type: "button",
            class: "rounded border border-border/80 bg-background/70 px-1.5 py-0.5 text-[10px] text-foreground hover:bg-accent whitespace-nowrap",
            onclick: move |_| {
              let payload = code_for_copy.clone();
              spawn(async move {
                if clipboard::copy_text(payload).await.is_ok() {
                  copied.set(true);
                }
              });
            },
            if copied() {
              "{locale.pick(\"✓ 已复制\", \"✓ Copied\")}"
            } else {
              "{locale.pick(\"复制\", \"Copy\")}"
            }
          }
        }
      }

      if show_source() || !has_structure {
        pre { class: "overflow-x-auto p-3 text-xs leading-relaxed text-foreground dsh-mono",
          code { "{code}" }
        }
      } else {
        div { class: "p-3 space-y-2.5",
          if !diagram.nodes.is_empty() {
            div { class: "flex flex-wrap gap-1.5",
              for (id, label) in diagram.nodes.iter() {
                span {
                  key: "mnode-{id}",
                  class: "inline-flex items-center gap-1 rounded-md border border-primary/30 bg-card px-2 py-0.5 text-xs text-foreground shadow-2xs",
                  span { class: "dsh-mono text-[10px] text-muted-foreground", "{id}" }
                  if label != id {
                    span { class: "font-medium", "{label}" }
                  }
                }
              }
            }
          }
          if !diagram.edges.is_empty() {
            div { class: "space-y-1",
              for (i, edge) in diagram.edges.iter().enumerate() {
                div {
                  key: "medge-{i}",
                  class: "flex flex-wrap items-center gap-1.5 rounded border border-border/60 bg-card/80 px-2.5 py-1.5 text-xs",
                  span { class: "rounded bg-primary/10 px-1.5 py-0.5 font-medium text-foreground", "{edge.from}" }
                  span { class: "text-muted-foreground", "──" }
                  if let Some(lbl) = &edge.label {
                    span { class: "rounded bg-muted px-1.5 py-0.5 text-[11px] text-muted-foreground", "{lbl}" }
                    span { class: "text-muted-foreground", "──▶" }
                  } else {
                    span { class: "text-muted-foreground", "▶" }
                  }
                  span { class: "rounded bg-accent px-1.5 py-0.5 font-medium text-accent-foreground", "{edge.to}" }
                }
              }
            }
          }
        }
      }
    }
  }
}

/// Safe GFM Markdown component for Assistant messages, streaming drafts, and workspace documents.
#[component]
pub fn MarkdownView(
  content: String,
  #[props(default = false)] streaming: bool,
  #[props(default)] session_id: Option<String>,
  #[props(default)] base_path: Option<String>,
  #[props(default)] on_navigate_relative: Option<EventHandler<String>>,
  #[props(default)] on_quote_code: Option<EventHandler<(Option<String>, String)>>,
) -> Element {
  let blocks = parse_markdown(&content);
  let ctx = MarkdownRenderCtx {
    session_id,
    base_path,
    on_navigate_relative,
    on_quote_code,
  };
  let mut heading_counts = HashMap::new();
  rsx! {
    div { class: "min-w-0 max-w-full space-y-2 text-sm text-foreground",
      {render_blocks(&blocks, &ctx, &mut heading_counts)}
      if streaming {
        span { class: "inline-block animate-pulse text-primary", "▍" }
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn parses_headings_code_blocks_tables_and_task_lists() {
    let md = "\
# 标题一

普通段落含 **加粗**、`inline_code` 与 [官网](https://dsh.example.com)。

```rust
fn main() {
  println!(\"hi\");
}
```

- [x] 已完成
- [ ] 待办

| 列A | 列B |
| :--- | ---: |
| 1 | 2 |
";
    let blocks = parse_markdown(md);
    assert!(matches!(blocks.first(), Some(MdBlock::Heading { level: 1, .. })));
    assert!(blocks.iter().any(|b| matches!(
      b,
      MdBlock::CodeBlock { lang: Some(l), code } if l == "rust" && code.contains("println!")
    )));
    assert!(blocks.iter().any(|b| matches!(
      b,
      MdBlock::List { ordered_start: None, items }
        if items.len() == 2 && items[0].checked == Some(true) && items[1].checked == Some(false)
    )));
    assert!(blocks.iter().any(|b| matches!(
      b,
      MdBlock::Table(t) if t.headers.len() == 2 && t.rows.len() == 1
    )));
  }

  #[test]
  fn neutralizes_unsafe_link_schemes_and_raw_html() {
    assert!(is_safe_url("https://dsh.example.com"));
    assert!(is_safe_url("mailto:ops@example.com"));
    assert!(!is_safe_url("javascript:alert(1)"));
    assert!(!is_safe_url("data:text/html,<script>alert(1)</script>"));
    assert!(!is_safe_url("//evil.example.com"));

    let blocks = parse_markdown("[click](javascript:alert(1)) <script>bad()</script>");
    let serialized = format!("{blocks:?}");
    assert!(!serialized.contains("Link {"), "unsafe scheme must not emit Link node");
    assert!(serialized.contains("click"));
  }

  #[test]
  fn parses_inline_and_display_latex_math_to_safe_mathml() {
    let md = "质能方程 $E = mc^2$ 与求和：\n\n$$\\sum_{i=1}^{n} \\frac{\\alpha_i}{\\sqrt{x + 1}}$$\n";
    let blocks = parse_markdown(md);
    let debug = format!("{blocks:?}");
    assert!(debug.contains("InlineMath"), "expected InlineMath node: {debug}");
    assert!(debug.contains("DisplayMath"), "expected DisplayMath node: {debug}");

    let inline_ml = latex_to_mathml("E = mc^2", false);
    assert!(inline_ml.contains("<msup>"));
    assert!(inline_ml.contains("<mi>E</mi>"));
    assert!(inline_ml.contains("<mn>2</mn>"));

    let display_ml = latex_to_mathml(r"\sum_{i=1}^{n} \frac{\alpha_i}{\sqrt{x + 1}}", true);
    assert!(display_ml.contains("<msubsup>"));
    assert!(display_ml.contains("<mfrac>"));
    assert!(display_ml.contains("<msqrt>"));
    assert!(display_ml.contains("α"));
    assert!(display_ml.contains("∑"));

    // Verify XML escaping prevents raw script injection inside \text{}
    let hostile = latex_to_mathml(r"\text{<script>alert(1)</script>}", false);
    assert!(!hostile.contains("<script>"));
    assert!(hostile.contains("&lt;script&gt;"));
  }

  #[test]
  fn parses_mermaid_flowchart_and_sequence_diagrams() {
    let flow = "flowchart LR\n  A[\"Client\"] -->|HTTPS| B[\"reverse-proxy\"]\n  B --> C[\"dsh-server\"]\n";
    let parsed = parse_mermaid_diagram(flow);
    assert_eq!(parsed.kind, "flowchart");
    assert_eq!(parsed.direction.as_deref(), Some("LR"));
    assert_eq!(parsed.nodes.len(), 3);
    assert_eq!(parsed.edges.len(), 2);
    assert_eq!(parsed.edges[0].from, "Client");
    assert_eq!(parsed.edges[0].label.as_deref(), Some("HTTPS"));
    assert_eq!(parsed.edges[0].to, "reverse-proxy");

    let seq = "sequenceDiagram\n  User ->> Agent: Prompt\n  Agent -->> User: Stream\n";
    let parsed_seq = parse_mermaid_diagram(seq);
    assert_eq!(parsed_seq.kind, "sequenceDiagram");
    assert_eq!(parsed_seq.edges.len(), 2);
    assert_eq!(parsed_seq.edges[0].label.as_deref(), Some("Prompt"));
  }

  #[test]
  fn parses_images_classifies_safety_and_resolves_relative_paths() {
    let md = "![Arch](https://example.com/arch.png \"System\") ![Local](./img/shot.webp) ![Svg](icon.svg) ![Evil](javascript:alert(1))";
    let blocks = parse_markdown(md);
    let debug = format!("{blocks:?}");
    assert!(debug.contains("Image { src: \"https://example.com/arch.png\""));
    assert!(debug.contains("alt: \"Arch\""));
    assert!(debug.contains("alt: \"Local\""));

    assert_eq!(
      classify_image_src("https://example.com/a.png"),
      ImageSrcKind::External("https://example.com/a.png".to_string())
    );
    assert_eq!(
      classify_image_src("./img/shot.webp"),
      ImageSrcKind::WorkspaceRelative("./img/shot.webp".to_string())
    );
    // SVG, javascript:, data:, and protocol-relative URLs are blocked.
    assert_eq!(classify_image_src("icon.svg"), ImageSrcKind::Unsafe);
    assert_eq!(classify_image_src("javascript:alert(1)"), ImageSrcKind::Unsafe);
    assert_eq!(
      classify_image_src("data:image/svg+xml,<svg/>"),
      ImageSrcKind::Unsafe
    );
    assert_eq!(classify_image_src("//evil.example.com/a.png"), ImageSrcKind::Unsafe);

    assert_eq!(
      resolve_workspace_relative_path("docs/guide/intro.md", "../img/pic.png"),
      Some("docs/img/pic.png".to_string())
    );
    assert_eq!(
      resolve_workspace_relative_path("docs/guide/intro.md", "./next.md#section"),
      Some("docs/guide/next.md".to_string())
    );
    assert_eq!(
      resolve_workspace_relative_path("README.md", "/docs/arch.md"),
      Some("docs/arch.md".to_string())
    );
    // Traversal above workspace root must be rejected.
    assert_eq!(
      resolve_workspace_relative_path("docs/intro.md", "../../etc/passwd"),
      None
    );
    assert_eq!(
      resolve_workspace_relative_path("README.md", "javascript:alert(1)"),
      None
    );
  }

  #[test]
  fn extracts_unique_toc_items_including_cjk_and_duplicate_headings() {
    let md = "# 项目架构\n\n## 快速开始\n\n### 配置项\n\n## 快速开始\n";
    let blocks = parse_markdown(md);
    let toc = extract_markdown_toc(&blocks);
    assert_eq!(toc.len(), 4);
    assert_eq!(toc[0].level, 1);
    assert_eq!(toc[0].text, "项目架构");
    assert_eq!(toc[0].id, "md-h-项目架构");
    assert_eq!(toc[1].id, "md-h-快速开始");
    assert_eq!(toc[2].level, 3);
    assert_eq!(toc[3].id, "md-h-快速开始-2");
  }
}
