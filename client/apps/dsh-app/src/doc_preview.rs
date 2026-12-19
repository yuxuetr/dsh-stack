//! Lightweight pure-Rust in-memory preview parsers for `.docx`, `.pptx`, `.epub`,
//! and PDF metadata inspection (zero temp-file extraction, Desktop + WASM compatible).
//!
//! Uses bounded ZIP decompression (`zip` + `roxmltree`) and reuses
//! [`crate::syntax::sanitize_html_for_safe_preview`] for EPUB chapter XHTML safety.

use std::collections::HashMap;
use std::io::{Cursor, Read};

use roxmltree::{Document, Node};
use zip::ZipArchive;

use crate::syntax::sanitize_html_for_safe_preview;

/// Hard binary ceiling (15 MiB) for `.docx`/`.pptx`/`.epub` inline preview.
pub const MAX_RICH_DOC_PREVIEW_BYTES: usize = 15 * 1024 * 1024;
/// Maximum uncompressed size read from any single XML/XHTML entry inside an archive (zip-bomb guard).
const MAX_ARCHIVE_ENTRY_BYTES: u64 = 4 * 1024 * 1024;
const MAX_DOCX_BLOCKS: usize = 1200;
const MAX_PPTX_SLIDES: usize = 200;
const MAX_EPUB_CHAPTERS: usize = 120;

/// Supported lightweight rich document formats parsed by this module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RichDocKind {
  Docx,
  Pptx,
  Epub,
}

impl RichDocKind {
  pub const fn badge_label(self) -> &'static str {
    match self {
      Self::Docx => "DOCX",
      Self::Pptx => "PPTX",
      Self::Epub => "EPUB",
    }
  }

  pub const fn mime_type(self) -> &'static str {
    match self {
      Self::Docx => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
      Self::Pptx => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
      Self::Epub => "application/epub+zip",
    }
  }
}

/// Detect whether `path` is a `.docx`, `.pptx`, or `.epub` file.
pub fn rich_doc_kind_for_path(path: &str) -> Option<RichDocKind> {
  let lower = path.trim().to_ascii_lowercase();
  if lower.ends_with(".docx") {
    Some(RichDocKind::Docx)
  } else if lower.ends_with(".pptx") {
    Some(RichDocKind::Pptx)
  } else if lower.ends_with(".epub") {
    Some(RichDocKind::Epub)
  } else {
    None
  }
}

/// One structural block inside a `.docx` reading view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DocxBlock {
  Heading { level: u8, text: String },
  Paragraph(String),
  ListItem { level: u8, text: String },
  Table { rows: Vec<Vec<String>> },
}

/// Parsed `.docx` document summary and ordered reading blocks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedDocx {
  pub title: Option<String>,
  pub author: Option<String>,
  pub blocks: Vec<DocxBlock>,
  pub truncated: bool,
}

/// One slide card extracted from a `.pptx` deck.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PptxSlide {
  pub number: usize,
  pub title: Option<String>,
  pub paragraphs: Vec<String>,
  pub notes: Option<String>,
}

/// Parsed `.pptx` presentation deck.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedPptx {
  pub title: Option<String>,
  pub author: Option<String>,
  pub slides: Vec<PptxSlide>,
  pub truncated: bool,
}

/// One spine chapter extracted from an EPUB 2/3 archive with sanitized HTML body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpubChapter {
  pub id: String,
  pub title: String,
  pub href: String,
  pub sanitized_html: String,
  pub plain_excerpt: String,
}

/// Parsed EPUB 2/3 book with metadata and chapter navigation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedEpub {
  pub title: String,
  pub author: Option<String>,
  pub language: Option<String>,
  pub chapters: Vec<EpubChapter>,
  pub truncated: bool,
}

/// Unified parsed output for `.docx`, `.pptx`, and `.epub` documents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParsedRichDoc {
  Docx(ParsedDocx),
  Pptx(ParsedPptx),
  Epub(ParsedEpub),
}

impl ParsedRichDoc {
  pub const fn kind(&self) -> RichDocKind {
    match self {
      Self::Docx(_) => RichDocKind::Docx,
      Self::Pptx(_) => RichDocKind::Pptx,
      Self::Epub(_) => RichDocKind::Epub,
    }
  }
}

/// Lightweight PDF header/page inspection derived purely from raw PDF bytes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PdfMetaInfo {
  pub version: Option<String>,
  pub page_count_hint: Option<usize>,
}

/// Inspect raw PDF bytes for header version (`%PDF-1.7`) and approximate page count.
pub fn inspect_pdf_metadata(bytes: &[u8]) -> PdfMetaInfo {
  let version = if bytes.starts_with(b"%PDF-") {
    let end = bytes[5..bytes.len().min(16)]
      .iter()
      .position(|&b| b == b'\r' || b == b'\n' || b == b' ')
      .map_or(bytes.len().min(16), |rel| 5 + rel);
    std::str::from_utf8(&bytes[5..end])
      .ok()
      .map(str::trim)
      .filter(|v| !v.is_empty())
      .map(ToOwned::to_owned)
  } else {
    None
  };

  // Count `/Type /Page` entries (excluding `/Type /Pages`) in ASCII bytes.
  let mut pages = 0usize;
  let needle = b"/Type";
  let mut i = 0usize;
  while i + needle.len() < bytes.len() {
    if &bytes[i..i + needle.len()] == needle {
      let mut j = i + needle.len();
      while j < bytes.len() && bytes[j].is_ascii_whitespace() {
        j += 1;
      }
      if bytes[j..].starts_with(b"/Page") {
        let after = j + 5;
        let next_is_letter = bytes
          .get(after)
          .is_some_and(|b| b.is_ascii_alphanumeric());
        if !next_is_letter {
          pages += 1;
        }
        i = after;
        continue;
      }
    }
    i += 1;
  }

  PdfMetaInfo {
    version,
    page_count_hint: (pages > 0).then_some(pages),
  }
}

/// Parse `.docx`, `.pptx`, or `.epub` bytes with strict size limits and localized errors.
pub fn parse_rich_doc_bytes_for(
  path: &str,
  bytes: &[u8],
  is_en: bool,
) -> Result<ParsedRichDoc, String> {
  let kind = rich_doc_kind_for_path(path).ok_or_else(|| {
    if is_en {
      "Unsupported document preview format".to_string()
    } else {
      "不支持的文档预览格式".to_string()
    }
  })?;
  if bytes.is_empty() {
    return Err(if is_en {
      format!("{} file is empty", kind.badge_label())
    } else {
      format!("{} 文件为空", kind.badge_label())
    });
  }
  if bytes.len() > MAX_RICH_DOC_PREVIEW_BYTES {
    return Err(if is_en {
      format!(
        "{} size ({} bytes) exceeds the 15 MiB safe preview limit",
        kind.badge_label(),
        bytes.len()
      )
    } else {
      format!(
        "{} 大小（{} 字节）超过 15 MiB 安全预览上限",
        kind.badge_label(),
        bytes.len()
      )
    });
  }

  let mut archive = ZipArchive::new(Cursor::new(bytes)).map_err(|err| {
    if is_en {
      format!("Failed to open {} archive: {err}", kind.badge_label())
    } else {
      format!("打开 {} 压缩容器失败：{err}", kind.badge_label())
    }
  })?;

  match kind {
    RichDocKind::Docx => parse_docx(&mut archive, is_en).map(ParsedRichDoc::Docx),
    RichDocKind::Pptx => parse_pptx(&mut archive, is_en).map(ParsedRichDoc::Pptx),
    RichDocKind::Epub => parse_epub(&mut archive, is_en).map(ParsedRichDoc::Epub),
  }
}

fn read_zip_utf8<R: Read + std::io::Seek>(
  archive: &mut ZipArchive<R>,
  name: &str,
) -> Option<String> {
  let file = archive.by_name(name).ok()?;
  let mut buf = Vec::new();
  let mut limited = file.take(MAX_ARCHIVE_ENTRY_BYTES + 1);
  if limited.read_to_end(&mut buf).is_err() || buf.len() as u64 > MAX_ARCHIVE_ENTRY_BYTES {
    return None;
  }
  Some(String::from_utf8_lossy(&buf).into_owned())
}

fn parse_core_props<R: Read + std::io::Seek>(
  archive: &mut ZipArchive<R>,
) -> (Option<String>, Option<String>) {
  let Some(xml) = read_zip_utf8(archive, "docProps/core.xml") else {
    return (None, None);
  };
  let Ok(doc) = Document::parse(&xml) else {
    return (None, None);
  };
  let mut title = None;
  let mut author = None;
  for node in doc.descendants().filter(Node::is_element) {
    match node.tag_name().name() {
      "title" if title.is_none() => {
        if let Some(t) = node.text().map(str::trim).filter(|s| !s.is_empty()) {
          title = Some(t.to_string());
        }
      }
      "creator" if author.is_none() => {
        if let Some(a) = node.text().map(str::trim).filter(|s| !s.is_empty()) {
          author = Some(a.to_string());
        }
      }
      _ => {}
    }
  }
  (title, author)
}

fn parse_docx<R: Read + std::io::Seek>(
  archive: &mut ZipArchive<R>,
  is_en: bool,
) -> Result<ParsedDocx, String> {
  let (title, author) = parse_core_props(archive);
  let xml = read_zip_utf8(archive, "word/document.xml").ok_or_else(|| {
    if is_en {
      "Invalid DOCX file: missing word/document.xml".to_string()
    } else {
      "无效的 DOCX 文件：缺少 word/document.xml".to_string()
    }
  })?;
  let doc = Document::parse(&xml).map_err(|err| {
    if is_en {
      format!("Failed to parse DOCX XML: {err}")
    } else {
      format!("解析 DOCX XML 失败：{err}")
    }
  })?;

  let body = doc
    .descendants()
    .find(|n| n.is_element() && n.tag_name().name() == "body")
    .unwrap_or_else(|| doc.root_element());

  let mut blocks = Vec::new();
  let mut truncated = false;

  for child in body.children().filter(Node::is_element) {
    if blocks.len() >= MAX_DOCX_BLOCKS {
      truncated = true;
      break;
    }
    match child.tag_name().name() {
      "p" => {
        if let Some(block) = extract_docx_paragraph(child) {
          blocks.push(block);
        }
      }
      "tbl" => {
        let mut rows = Vec::new();
        for tr in child
          .children()
          .filter(|n| n.is_element() && n.tag_name().name() == "tr")
        {
          let mut row = Vec::new();
          for tc in tr
            .children()
            .filter(|n| n.is_element() && n.tag_name().name() == "tc")
          {
            let cell_parts: Vec<String> = tc
              .children()
              .filter(|n| n.is_element() && n.tag_name().name() == "p")
              .map(extract_docx_paragraph_text)
              .filter(|s| !s.is_empty())
              .collect();
            row.push(cell_parts.join("\n"));
          }
          if !row.is_empty() {
            rows.push(row);
          }
        }
        if !rows.is_empty() {
          blocks.push(DocxBlock::Table { rows });
        }
      }
      _ => {}
    }
  }

  Ok(ParsedDocx {
    title,
    author,
    blocks,
    truncated,
  })
}

fn extract_docx_paragraph_text(p: Node<'_, '_>) -> String {
  let mut out = String::new();
  for node in p.descendants().filter(Node::is_element) {
    match node.tag_name().name() {
      "t" | "delText" => {
        if let Some(t) = node.text() {
          out.push_str(t);
        }
      }
      "tab" => out.push('\t'),
      "br" | "cr" => out.push('\n'),
      _ => {}
    }
  }
  out.trim().to_string()
}

fn extract_docx_paragraph(p: Node<'_, '_>) -> Option<DocxBlock> {
  let text = extract_docx_paragraph_text(p);
  if text.is_empty() {
    return None;
  }

  let mut heading_level: Option<u8> = None;
  let mut list_level: Option<u8> = None;

  if let Some(ppr) = p
    .children()
    .find(|n| n.is_element() && n.tag_name().name() == "pPr")
  {
    for prop in ppr.children().filter(Node::is_element) {
      match prop.tag_name().name() {
        "pStyle" => {
          if let Some(val) = attr_by_local_name(prop, "val") {
            let lower = val.to_ascii_lowercase();
            if lower == "title" {
              heading_level = Some(1);
            } else if lower == "subtitle" {
              heading_level = Some(2);
            } else if let Some(rest) = lower
              .strip_prefix("heading")
              .or_else(|| lower.strip_prefix("heading "))
            {
              if let Ok(lvl) = rest.trim().parse::<u8>() {
                heading_level = Some(lvl.clamp(1, 6));
              }
            } else if lower.contains("list") {
              list_level = Some(0);
            }
          }
        }
        "outlineLvl" => {
          if let Some(val) = attr_by_local_name(prop, "val")
            && let Ok(lvl) = val.trim().parse::<u8>()
          {
            heading_level = Some((lvl.saturating_add(1)).clamp(1, 6));
          }
        }
        "numPr" => {
          let ilvl = prop
            .children()
            .find(|n| n.is_element() && n.tag_name().name() == "ilvl")
            .and_then(|n| attr_by_local_name(n, "val"))
            .and_then(|v| v.parse::<u8>().ok())
            .unwrap_or(0);
          list_level = Some(ilvl.min(5));
        }
        _ => {}
      }
    }
  }

  if let Some(level) = heading_level {
    Some(DocxBlock::Heading { level, text })
  } else if let Some(level) = list_level {
    Some(DocxBlock::ListItem { level, text })
  } else {
    Some(DocxBlock::Paragraph(text))
  }
}

fn attr_by_local_name<'a>(node: Node<'a, 'a>, local: &str) -> Option<&'a str> {
  node
    .attributes()
    .find(|a| a.name() == local)
    .map(|a| a.value())
}

fn parse_pptx<R: Read + std::io::Seek>(
  archive: &mut ZipArchive<R>,
  is_en: bool,
) -> Result<ParsedPptx, String> {
  let (title, author) = parse_core_props(archive);

  // Resolve ordered slide paths from `ppt/presentation.xml` + rels, falling back to numeric sort.
  let mut slide_paths = resolve_pptx_slide_paths(archive);
  if slide_paths.is_empty() {
    let mut discovered: Vec<(usize, String)> = Vec::new();
    for idx in 0..archive.len() {
      if let Ok(entry) = archive.by_index(idx)
        && let Ok(name) = entry.name()
      {
        let owned = name.into_owned();
        if let Some(num) = parse_slide_number(&owned) {
          discovered.push((num, owned));
        }
      }
    }
    discovered.sort_by_key(|(num, _)| *num);
    slide_paths = discovered.into_iter().map(|(_, p)| p).collect();
  }

  if slide_paths.is_empty() {
    return Err(if is_en {
      "Invalid PPTX file: no slides found".to_string()
    } else {
      "无效的 PPTX 文件：未找到任何幻灯片".to_string()
    });
  }

  let truncated = slide_paths.len() > MAX_PPTX_SLIDES;
  let mut slides = Vec::new();
  for (idx, slide_path) in slide_paths.into_iter().take(MAX_PPTX_SLIDES).enumerate() {
    let Some(xml) = read_zip_utf8(archive, &slide_path) else {
      continue;
    };
    let Ok(doc) = Document::parse(&xml) else {
      continue;
    };

    let mut slide_title: Option<String> = None;
    let mut paragraphs: Vec<String> = Vec::new();

    for sp in doc
      .descendants()
      .filter(|n| n.is_element() && n.tag_name().name() == "sp")
    {
      let is_title_ph = sp
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "ph")
        .any(|ph| {
          matches!(
            attr_by_local_name(ph, "type"),
            Some("title" | "ctrTitle")
          )
        });

      let shape_lines = extract_drawingml_paragraphs(sp);
      if shape_lines.is_empty() {
        continue;
      }
      if is_title_ph && slide_title.is_none() {
        slide_title = Some(shape_lines.join(" "));
      } else {
        paragraphs.extend(shape_lines);
      }
    }

    // Also include table cells inside `<a:tbl>` shapes if present.
    for tbl in doc
      .descendants()
      .filter(|n| n.is_element() && n.tag_name().name() == "tbl")
    {
      for tr in tbl
        .children()
        .filter(|n| n.is_element() && n.tag_name().name() == "tr")
      {
        let cells: Vec<String> = tr
          .children()
          .filter(|n| n.is_element() && n.tag_name().name() == "tc")
          .map(|tc| extract_drawingml_paragraphs(tc).join(" "))
          .filter(|s| !s.is_empty())
          .collect();
        if !cells.is_empty() {
          paragraphs.push(cells.join(" | "));
        }
      }
    }

    if slide_title.is_none() && !paragraphs.is_empty() {
      slide_title = Some(paragraphs.remove(0));
    }

    // Optional speaker notes (`ppt/notesSlides/notesSlideN.xml`).
    let notes = parse_slide_number(&slide_path).and_then(|num| {
      let note_path = format!("ppt/notesSlides/notesSlide{num}.xml");
      let note_xml = read_zip_utf8(archive, &note_path)?;
      let note_doc = Document::parse(&note_xml).ok()?;
      let lines: Vec<String> = note_doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "sp")
        .flat_map(extract_drawingml_paragraphs)
        .filter(|line| line.parse::<usize>().is_err())
        .collect();
      if lines.is_empty() {
        None
      } else {
        Some(lines.join("\n"))
      }
    });

    slides.push(PptxSlide {
      number: idx + 1,
      title: slide_title,
      paragraphs,
      notes,
    });
  }

  Ok(ParsedPptx {
    title,
    author,
    slides,
    truncated,
  })
}

fn resolve_pptx_slide_paths<R: Read + std::io::Seek>(archive: &mut ZipArchive<R>) -> Vec<String> {
  let Some(pres_xml) = read_zip_utf8(archive, "ppt/presentation.xml") else {
    return Vec::new();
  };
  let Some(rels_xml) = read_zip_utf8(archive, "ppt/_rels/presentation.xml.rels") else {
    return Vec::new();
  };
  let Ok(pres_doc) = Document::parse(&pres_xml) else {
    return Vec::new();
  };
  let Ok(rels_doc) = Document::parse(&rels_xml) else {
    return Vec::new();
  };

  let mut rel_targets: HashMap<String, String> = HashMap::new();
  for rel in rels_doc
    .descendants()
    .filter(|n| n.is_element() && n.tag_name().name() == "Relationship")
  {
    if let (Some(id), Some(target)) = (
      attr_by_local_name(rel, "Id"),
      attr_by_local_name(rel, "Target"),
    ) {
      let clean = target.trim_start_matches('/');
      let full = if clean.starts_with("ppt/") {
        clean.to_string()
      } else {
        normalize_archive_path("ppt", clean)
      };
      rel_targets.insert(id.to_string(), full);
    }
  }

  let mut out = Vec::new();
  for sld_id in pres_doc
    .descendants()
    .filter(|n| n.is_element() && n.tag_name().name() == "sldId")
  {
    if let Some(rid) = attr_by_local_name(sld_id, "id")
      && let Some(target) = rel_targets.get(rid)
    {
      out.push(target.clone());
    }
  }
  out
}

fn parse_slide_number(path: &str) -> Option<usize> {
  let trimmed = path.trim_start_matches('/');
  let rest = trimmed.strip_prefix("ppt/slides/slide")?;
  let digits = rest.strip_suffix(".xml")?;
  digits.parse::<usize>().ok()
}

fn extract_drawingml_paragraphs(container: Node<'_, '_>) -> Vec<String> {
  let mut lines = Vec::new();
  for p in container
    .descendants()
    .filter(|n| n.is_element() && n.tag_name().name() == "p")
  {
    let mut text = String::new();
    for node in p.descendants().filter(Node::is_element) {
      match node.tag_name().name() {
        "t" => {
          if let Some(s) = node.text() {
            text.push_str(s);
          }
        }
        "br" => text.push('\n'),
        _ => {}
      }
    }
    let trimmed = text.trim();
    if !trimmed.is_empty() {
      lines.push(trimmed.to_string());
    }
  }
  lines
}

fn normalize_archive_path(base_dir: &str, rel: &str) -> String {
  let no_frag = rel.split('#').next().unwrap_or(rel);
  let no_query = no_frag.split('?').next().unwrap_or(no_frag);
  let mut segs: Vec<&str> = Vec::new();
  if !no_query.starts_with('/') {
    for seg in base_dir.split('/') {
      if !seg.is_empty() && seg != "." {
        segs.push(seg);
      }
    }
  }
  for seg in no_query.split('/') {
    match seg {
      "" | "." => {}
      ".." => {
        let _ = segs.pop();
      }
      other => segs.push(other),
    }
  }
  segs.join("/")
}

fn dirname_archive(path: &str) -> &str {
  match path.rsplit_once('/') {
    Some((dir, _)) => dir,
    None => "",
  }
}

fn parse_epub<R: Read + std::io::Seek>(
  archive: &mut ZipArchive<R>,
  is_en: bool,
) -> Result<ParsedEpub, String> {
  let container_xml = read_zip_utf8(archive, "META-INF/container.xml").ok_or_else(|| {
    if is_en {
      "Invalid EPUB file: missing META-INF/container.xml".to_string()
    } else {
      "无效的 EPUB 文件：缺少 META-INF/container.xml".to_string()
    }
  })?;
  let container_doc = Document::parse(&container_xml).map_err(|err| {
    if is_en {
      format!("Failed to parse EPUB container.xml: {err}")
    } else {
      format!("解析 EPUB container.xml 失败：{err}")
    }
  })?;

  let opf_path = container_doc
    .descendants()
    .find(|n| n.is_element() && n.tag_name().name() == "rootfile")
    .and_then(|n| attr_by_local_name(n, "full-path"))
    .map(ToOwned::to_owned)
    .ok_or_else(|| {
      if is_en {
        "Invalid EPUB file: missing OPF rootfile path".to_string()
      } else {
        "无效的 EPUB 文件：未声明 OPF 路径".to_string()
      }
    })?;

  let opf_xml = read_zip_utf8(archive, &opf_path).ok_or_else(|| {
    if is_en {
      format!("Invalid EPUB file: missing OPF manifest {opf_path}")
    } else {
      format!("无效的 EPUB 文件：缺少 OPF 清单 {opf_path}")
    }
  })?;
  let opf_doc = Document::parse(&opf_xml).map_err(|err| {
    if is_en {
      format!("Failed to parse EPUB OPF: {err}")
    } else {
      format!("解析 EPUB OPF 失败：{err}")
    }
  })?;

  let opf_dir = dirname_archive(&opf_path);
  let mut book_title: Option<String> = None;
  let mut author: Option<String> = None;
  let mut language: Option<String> = None;
  if let Some(meta) = opf_doc
    .descendants()
    .find(|n| n.is_element() && n.tag_name().name() == "metadata")
  {
    for node in meta.descendants().filter(Node::is_element) {
      match node.tag_name().name() {
        "title" if book_title.is_none() => {
          book_title = node
            .text()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        }
        "creator" if author.is_none() => {
          author = node
            .text()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        }
        "language" if language.is_none() => {
          language = node
            .text()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);
        }
        _ => {}
      }
    }
  }

  // Manifest: id -> (resolved_href, properties, media_type)
  let mut manifest: HashMap<String, (String, String, String)> = HashMap::new();
  let mut nav_href: Option<String> = None;
  let mut ncx_href: Option<String> = None;
  for item in opf_doc
    .descendants()
    .filter(|n| n.is_element() && n.tag_name().name() == "item")
  {
    let Some(id) = attr_by_local_name(item, "id") else {
      continue;
    };
    let Some(href) = attr_by_local_name(item, "href") else {
      continue;
    };
    let props = attr_by_local_name(item, "properties").unwrap_or("");
    let media = attr_by_local_name(item, "media-type").unwrap_or("");
    let resolved = normalize_archive_path(opf_dir, href);
    if props.split_whitespace().any(|p| p == "nav") && nav_href.is_none() {
      nav_href = Some(resolved.clone());
    }
    if media == "application/x-dtbncx+xml" && ncx_href.is_none() {
      ncx_href = Some(resolved.clone());
    }
    manifest.insert(id.to_string(), (resolved, props.to_string(), media.to_string()));
  }

  // Build href -> title map from EPUB 3 nav or EPUB 2 NCX TOC.
  let mut toc_titles: HashMap<String, String> = HashMap::new();
  if let Some(nav_path) = nav_href.as_deref()
    && let Some(nav_xml) = read_zip_utf8(archive, nav_path)
  {
    collect_epub3_nav_titles(&nav_xml, dirname_archive(nav_path), &mut toc_titles);
  }
  if toc_titles.is_empty()
    && let Some(ncx_path) = ncx_href.as_deref()
    && let Some(ncx_xml) = read_zip_utf8(archive, ncx_path)
  {
    collect_epub2_ncx_titles(&ncx_xml, dirname_archive(ncx_path), &mut toc_titles);
  }

  let spine_ids: Vec<String> = opf_doc
    .descendants()
    .filter(|n| n.is_element() && n.tag_name().name() == "itemref")
    .filter_map(|n| attr_by_local_name(n, "idref").map(ToOwned::to_owned))
    .collect();

  let truncated = spine_ids.len() > MAX_EPUB_CHAPTERS;
  let mut chapters = Vec::new();

  for (idx, idref) in spine_ids.into_iter().take(MAX_EPUB_CHAPTERS).enumerate() {
    let Some((href, _, _)) = manifest.get(&idref) else {
      continue;
    };
    let Some(raw_xhtml) = read_zip_utf8(archive, href) else {
      continue;
    };
    let sanitized = sanitize_html_for_safe_preview(&raw_xhtml);
    let fallback_heading = extract_xhtml_heading(&raw_xhtml);
    let chapter_title = toc_titles
      .get(href)
      .cloned()
      .or(fallback_heading)
      .unwrap_or_else(|| {
        if is_en {
          format!("Chapter {}", idx + 1)
        } else {
          format!("第 {} 章", idx + 1)
        }
      });
    let plain_excerpt = extract_plain_excerpt(&sanitized.html, 180);
    let wrapped_html = wrap_epub_chapter_html(&sanitized.html);

    chapters.push(EpubChapter {
      id: idref,
      title: chapter_title,
      href: href.clone(),
      sanitized_html: wrapped_html,
      plain_excerpt,
    });
  }

  if chapters.is_empty() {
    return Err(if is_en {
      "EPUB archive contains no readable spine chapters".to_string()
    } else {
      "EPUB 电子书不包含可阅读的章节内容".to_string()
    });
  }

  Ok(ParsedEpub {
    title: book_title.unwrap_or_else(|| {
      if is_en {
        "Untitled EPUB".to_string()
      } else {
        "未命名电子书".to_string()
      }
    }),
    author,
    language,
    chapters,
    truncated,
  })
}

fn collect_epub3_nav_titles(nav_xml: &str, nav_dir: &str, out: &mut HashMap<String, String>) {
  let Ok(doc) = Document::parse(nav_xml) else {
    return;
  };
  for a in doc
    .descendants()
    .filter(|n| n.is_element() && n.tag_name().name() == "a")
  {
    let Some(href) = attr_by_local_name(a, "href") else {
      continue;
    };
    let label: String = a
      .descendants()
      .filter(Node::is_text)
      .filter_map(|n| n.text())
      .collect::<String>()
      .split_whitespace()
      .collect::<Vec<_>>()
      .join(" ");
    if !label.is_empty() {
      let resolved = normalize_archive_path(nav_dir, href);
      out.entry(resolved).or_insert(label);
    }
  }
}

fn collect_epub2_ncx_titles(ncx_xml: &str, ncx_dir: &str, out: &mut HashMap<String, String>) {
  let Ok(doc) = Document::parse(ncx_xml) else {
    return;
  };
  for point in doc
    .descendants()
    .filter(|n| n.is_element() && n.tag_name().name() == "navPoint")
  {
    let label = point
      .children()
      .find(|n| n.is_element() && n.tag_name().name() == "navLabel")
      .and_then(|nl| {
        nl.descendants()
          .find(|n| n.is_element() && n.tag_name().name() == "text")
      })
      .and_then(|t| t.text())
      .map(str::trim)
      .filter(|s| !s.is_empty());
    let src = point
      .children()
      .find(|n| n.is_element() && n.tag_name().name() == "content")
      .and_then(|c| attr_by_local_name(c, "src"));
    if let (Some(label), Some(src)) = (label, src) {
      let resolved = normalize_archive_path(ncx_dir, src);
      out.entry(resolved).or_insert_with(|| label.to_string());
    }
  }
}

fn extract_xhtml_heading(raw: &str) -> Option<String> {
  let doc = Document::parse(raw).ok()?;
  for tag in ["h1", "h2", "title"] {
    if let Some(node) = doc
      .descendants()
      .find(|n| n.is_element() && n.tag_name().name().eq_ignore_ascii_case(tag))
    {
      let text: String = node
        .descendants()
        .filter(Node::is_text)
        .filter_map(|n| n.text())
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
      if !text.is_empty() {
        return Some(text);
      }
    }
  }
  None
}

fn extract_plain_excerpt(html: &str, max_chars: usize) -> String {
  let mut out = String::new();
  let mut in_tag = false;
  let mut prev_ws = true;
  for ch in html.chars() {
    if ch == '<' {
      in_tag = true;
      continue;
    }
    if ch == '>' {
      in_tag = false;
      if !prev_ws {
        out.push(' ');
        prev_ws = true;
      }
      continue;
    }
    if in_tag {
      continue;
    }
    if ch.is_whitespace() {
      if !prev_ws {
        out.push(' ');
        prev_ws = true;
      }
    } else {
      out.push(ch);
      prev_ws = false;
      if out.chars().count() >= max_chars {
        break;
      }
    }
  }
  out.trim().to_string()
}

fn wrap_epub_chapter_html(sanitized_xhtml: &str) -> String {
  const READER_STYLE: &str = "<style>body{font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,'PingFang SC','Hiragino Sans GB',sans-serif;line-height:1.75;color:#1f2937;background:#ffffff;max-width:72ch;margin:0 auto;padding:20px 24px;word-break:break-word;}h1,h2,h3{line-height:1.35;margin-top:1.25em;color:#111827;}p{margin:0.8em 0;}img{max-width:100%;height:auto;}pre,code{font-family:ui-monospace,SFMono-Regular,Menlo,monospace;background:#f3f4f6;border-radius:4px;}pre{padding:10px 12px;overflow-x:auto;}blockquote{border-left:3px solid #cbd5e1;margin:1em 0;padding:0.25em 1em;color:#4b5563;}</style>";
  if let Some(pos) = sanitized_xhtml.to_ascii_lowercase().find("</head>") {
    let mut out = String::with_capacity(sanitized_xhtml.len() + READER_STYLE.len());
    out.push_str(&sanitized_xhtml[..pos]);
    out.push_str(READER_STYLE);
    out.push_str(&sanitized_xhtml[pos..]);
    out
  } else {
    format!("<!DOCTYPE html><html><head><meta charset=\"utf-8\">{READER_STYLE}</head><body>{sanitized_xhtml}</body></html>")
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::io::Write;

  fn build_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    {
      let mut writer = zip::ZipWriter::new(&mut cursor);
      let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored);
      for (name, data) in entries {
        writer.start_file(*name, opts).expect("start zip entry");
        writer.write_all(data).expect("write zip entry");
      }
      writer.finish().expect("finish zip");
    }
    cursor.into_inner()
  }

  #[test]
  fn detects_rich_doc_extensions_and_pdf_metadata() {
    assert_eq!(rich_doc_kind_for_path("spec.docx"), Some(RichDocKind::Docx));
    assert_eq!(rich_doc_kind_for_path("deck.PPTX"), Some(RichDocKind::Pptx));
    assert_eq!(rich_doc_kind_for_path("book.epub"), Some(RichDocKind::Epub));
    assert_eq!(rich_doc_kind_for_path("notes.md"), None);

    let pdf_sample = b"%PDF-1.7\n1 0 obj << /Type /Pages /Count 2 >> endobj\n2 0 obj << /Type /Page >> endobj\n3 0 obj << /Type /Page >> endobj\n%%EOF\n";
    let meta = inspect_pdf_metadata(pdf_sample);
    assert_eq!(meta.version.as_deref(), Some("1.7"));
    assert_eq!(meta.page_count_hint, Some(2));
  }

  #[test]
  fn parses_docx_headings_paragraphs_lists_and_tables() {
    let core = br#"<?xml version="1.0" encoding="UTF-8"?>
<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/">
  <dc:title>Architecture Spec</dc:title>
  <dc:creator>Alice</dc:creator>
</cp:coreProperties>"#;

    let document = br#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p>
      <w:pPr><w:pStyle w:val="Heading1"/></w:pPr>
      <w:r><w:t>Overview</w:t></w:r>
    </w:p>
    <w:p>
      <w:r><w:t>Pure Rust preview works offline.</w:t></w:r>
    </w:p>
    <w:p>
      <w:pPr><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr>
      <w:r><w:t>Fast zero-server parsing</w:t></w:r>
    </w:p>
    <w:tbl>
      <w:tr>
        <w:tc><w:p><w:r><w:t>Format</w:t></w:r></w:p></w:tc>
        <w:tc><w:p><w:r><w:t>Status</w:t></w:r></w:p></w:tc>
      </w:tr>
      <w:tr>
        <w:tc><w:p><w:r><w:t>DOCX</w:t></w:r></w:p></w:tc>
        <w:tc><w:p><w:r><w:t>Ready</w:t></w:r></w:p></w:tc>
      </w:tr>
    </w:tbl>
  </w:body>
</w:document>"#;

    let bytes = build_zip(&[
      ("docProps/core.xml", core),
      ("word/document.xml", document),
    ]);
    let parsed = parse_rich_doc_bytes_for("docs/spec.docx", &bytes, true).expect("parse docx");
    let ParsedRichDoc::Docx(docx) = parsed else {
      panic!("expected docx");
    };
    assert_eq!(docx.title.as_deref(), Some("Architecture Spec"));
    assert_eq!(docx.author.as_deref(), Some("Alice"));
    assert_eq!(docx.blocks.len(), 4);
    assert_eq!(
      docx.blocks[0],
      DocxBlock::Heading {
        level: 1,
        text: "Overview".to_string()
      }
    );
    assert_eq!(
      docx.blocks[1],
      DocxBlock::Paragraph("Pure Rust preview works offline.".to_string())
    );
    assert_eq!(
      docx.blocks[2],
      DocxBlock::ListItem {
        level: 0,
        text: "Fast zero-server parsing".to_string()
      }
    );
    assert_eq!(
      docx.blocks[3],
      DocxBlock::Table {
        rows: vec![
          vec!["Format".to_string(), "Status".to_string()],
          vec!["DOCX".to_string(), "Ready".to_string()],
        ]
      }
    );
  }

  #[test]
  fn parses_pptx_slide_order_and_speaker_notes() {
    let pres = br#"<?xml version="1.0" encoding="UTF-8"?>
<p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <p:sldIdLst>
    <p:sldId id="256" r:id="rId2"/>
    <p:sldId id="257" r:id="rId1"/>
  </p:sldIdLst>
</p:presentation>"#;

    let rels = br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Target="slides/slide2.xml"/>
  <Relationship Id="rId2" Target="slides/slide1.xml"/>
</Relationships>"#;

    let slide1 = br#"<?xml version="1.0" encoding="UTF-8"?>
<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld><p:spTree>
    <p:sp>
      <p:nvSpPr><p:nvPr><p:ph type="ctrTitle"/></p:nvPr></p:nvSpPr>
      <p:txBody><a:p><a:r><a:t>Kickoff Deck</a:t></a:r></a:p></p:txBody>
    </p:sp>
    <p:sp>
      <p:nvSpPr><p:nvPr/></p:nvSpPr>
      <p:txBody><a:p><a:r><a:t>Pure Rust preview</a:t></a:r></a:p></p:txBody>
    </p:sp>
  </p:spTree></p:cSld>
</p:sld>"#;

    let slide2 = br#"<?xml version="1.0" encoding="UTF-8"?>
<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld><p:spTree>
    <p:sp>
      <p:nvSpPr><p:nvPr><p:ph type="title"/></p:nvPr></p:nvSpPr>
      <p:txBody><a:p><a:r><a:t>Next Steps</a:t></a:r></a:p></p:txBody>
    </p:sp>
  </p:spTree></p:cSld>
</p:sld>"#;

    let notes1 = br#"<?xml version="1.0" encoding="UTF-8"?>
<p:notes xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main">
  <p:cSld><p:spTree>
    <p:sp><p:txBody><a:p><a:r><a:t>Mention WASM compatibility</a:t></a:r></a:p></p:txBody></p:sp>
  </p:spTree></p:cSld>
</p:notes>"#;

    let bytes = build_zip(&[
      ("ppt/presentation.xml", pres),
      ("ppt/_rels/presentation.xml.rels", rels),
      ("ppt/slides/slide1.xml", slide1),
      ("ppt/slides/slide2.xml", slide2),
      ("ppt/notesSlides/notesSlide1.xml", notes1),
    ]);

    let parsed = parse_rich_doc_bytes_for("deck.pptx", &bytes, true).expect("parse pptx");
    let ParsedRichDoc::Pptx(pptx) = parsed else {
      panic!("expected pptx");
    };
    assert_eq!(pptx.slides.len(), 2);
    assert_eq!(pptx.slides[0].title.as_deref(), Some("Kickoff Deck"));
    assert_eq!(pptx.slides[0].paragraphs, vec!["Pure Rust preview"]);
    assert_eq!(
      pptx.slides[0].notes.as_deref(),
      Some("Mention WASM compatibility")
    );
    assert_eq!(pptx.slides[1].title.as_deref(), Some("Next Steps"));
  }

  #[test]
  fn parses_epub3_toc_and_sanitizes_chapter_scripts() {
    let container = br#"<?xml version="1.0"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles>
</container>"#;

    let opf = br#"<?xml version="1.0" encoding="UTF-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:title>Rust Pocket Book</dc:title>
    <dc:creator>Bob</dc:creator>
    <dc:language>en</dc:language>
  </metadata>
  <manifest>
    <item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
    <item id="ch1" href="text/ch1.xhtml" media-type="application/xhtml+xml"/>
  </manifest>
  <spine><itemref idref="ch1"/></spine>
</package>"#;

    let nav = br#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml"><nav><ol>
  <li><a href="text/ch1.xhtml#start">Introduction</a></li>
</ol></nav></html>"#;

    let ch1 = br#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml"><head><title>Ch 1</title></head><body>
  <h1 onclick="evil()">Introduction</h1>
  <script>alert('xss')</script>
  <p>Welcome to pure Rust EPUB reading.</p>
</body></html>"#;

    let bytes = build_zip(&[
      ("META-INF/container.xml", container),
      ("OEBPS/content.opf", opf),
      ("OEBPS/nav.xhtml", nav),
      ("OEBPS/text/ch1.xhtml", ch1),
    ]);

    let parsed = parse_rich_doc_bytes_for("books/pocket.epub", &bytes, true).expect("parse epub");
    let ParsedRichDoc::Epub(epub) = parsed else {
      panic!("expected epub");
    };
    assert_eq!(epub.title, "Rust Pocket Book");
    assert_eq!(epub.author.as_deref(), Some("Bob"));
    assert_eq!(epub.language.as_deref(), Some("en"));
    assert_eq!(epub.chapters.len(), 1);
    assert_eq!(epub.chapters[0].title, "Introduction");
    assert!(!epub.chapters[0].sanitized_html.contains("<script"));
    assert!(!epub.chapters[0].sanitized_html.contains("onclick="));
    assert!(
      epub.chapters[0]
        .plain_excerpt
        .contains("Welcome to pure Rust EPUB reading.")
    );
  }
}
