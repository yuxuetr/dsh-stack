//! Shared pure-Rust rich workspace file preview pane reused across the standalone
//! Workspace Files page and the dockable right-side Chat Workbench.
//!
//! Supports Markdown (Preview / Split / Source), HTML dual-mode sandboxed preview,
//! pure-Rust spreadsheets (.xlsx/.xls/.xlsb/.ods), lightweight DOCX/PPTX/EPUB
//! readers, interactive JSON tree, RFC 4180 CSV/TSV tables, bounded raster images
//! (up to 5 MiB, excluding SVG) with lightbox, bounded read-only PDF preview
//! (up to 10 MiB) with metadata inspection, syntax-highlighted source with line
//! pagination, and live `watch_workspace_file` remote change notifications.

use std::time::Duration;

use dioxus::prelude::*;
use dioxus_shadcn::{
  Alert, AlertDescription, AlertStyle, AlertVariant, Badge, BadgeSize, BadgeStyle, BadgeVariant,
  Button, ButtonSize, ButtonVariant, Dialog, DialogClose, DialogContent, DialogOverlay,
  DialogTitle, Separator, Spinner, SpinnerSize,
};
use dsh_client_rs::{
  WorkspaceByteRange, WorkspaceByteReadOptions, WorkspaceFileChange, WorkspaceFileRange,
  WorkspaceFileText, WorkspaceFileWatchFrame,
};

use crate::clipboard;
use crate::desktop;
use crate::doc_preview::{
  DocxBlock, MAX_RICH_DOC_PREVIEW_BYTES, ParsedDocx, ParsedEpub, ParsedPptx, ParsedRichDoc,
  inspect_pdf_metadata, parse_rich_doc_bytes_for, rich_doc_kind_for_path,
};
use crate::download;
use crate::i18n::{CopyKey, Locale};
use crate::local_fs::{
  MAX_LOCAL_EDIT_BYTES, read_local_file_bytes, read_local_file_full_text, read_local_file_text,
  resolve_local_dir_string, stat_local_file_version, write_local_file_text,
};
use crate::markdown::{
  HighlightedCodeView, MarkdownView, extract_markdown_toc, parse_markdown,
};
use crate::state::{AppState, BannerKind, InternalDraggedFile, NavSection};
use crate::syntax::{
  MAX_HTML_PREVIEW_BYTES, MAX_PDF_PREVIEW_BYTES, MAX_SPREADSHEET_PREVIEW_BYTES, ParsedSpreadsheet,
  SyntaxLang, delimited_table_kind, encode_pdf_data_uri_for, html_iframe_sandbox_attr,
  is_html_path, is_json_path, is_markdown_path, is_pdf_path, is_spreadsheet_path,
  parse_delimited_table, parse_spreadsheet_bytes_for, sanitize_html_for_safe_preview,
};
use crate::views::files::format_file_at_mention;

/// Hard binary preview ceiling (5 MiB) to protect desktop WebView and browser WASM memory.
pub const MAX_IMAGE_PREVIEW_BYTES: usize = 5 * 1024 * 1024;

const FILE_PAGE_LINES: u64 = 250;
const HTML_INITIAL_LINES: u64 = 2000;

/// Supported safe raster image MIME types (SVG intentionally excluded to avoid embedded script risks).
pub fn image_mime_for_path(path: &str) -> Option<&'static str> {
  let lower = path.trim().to_ascii_lowercase();
  if lower.ends_with(".png") {
    Some("image/png")
  } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
    Some("image/jpeg")
  } else if lower.ends_with(".webp") {
    Some("image/webp")
  } else if lower.ends_with(".gif") {
    Some("image/gif")
  } else {
    None
  }
}

/// Encode image bytes into a bounded RFC 2397 data URI without invoking JS `eval`.
pub fn encode_image_data_uri(mime: &str, bytes: &[u8]) -> Result<String, String> {
  encode_image_data_uri_for(mime, bytes, Locale::ZhCn)
}

/// Encode image bytes into a bounded RFC 2397 data URI with localized validation errors.
pub fn encode_image_data_uri_for(
  mime: &str,
  bytes: &[u8],
  locale: Locale,
) -> Result<String, String> {
  if !matches!(
    mime,
    "image/png" | "image/jpeg" | "image/webp" | "image/gif"
  ) {
    return Err(format!(
      "{}{mime}",
      locale.pick("不支持的图片预览 MIME 类型：", "Unsupported image preview MIME type: ")
    ));
  }
  if bytes.is_empty() {
    return Err(locale.pick("图片文件为空", "Image file is empty").to_string());
  }
  if bytes.len() > MAX_IMAGE_PREVIEW_BYTES {
    let msg = if locale == Locale::EnUs {
      format!(
        "Image size ({} bytes) exceeds the 5 MiB safe preview limit",
        bytes.len()
      )
    } else {
      format!(
        "图片大小（{} 字节）超过 5 MiB 安全预览上限",
        bytes.len()
      )
    };
    return Err(msg);
  }
  let encoded = base64_encode(bytes);
  Ok(format!("data:{mime};base64,{encoded}"))
}

fn base64_encode(input: &[u8]) -> String {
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

fn format_bytes(bytes: u64) -> String {
  if bytes < 1024 {
    format!("{bytes} B")
  } else if bytes < 1024 * 1024 {
    format!("{:.1} KB", bytes as f64 / 1024.0)
  } else {
    format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
  }
}

fn file_basename(path: &str) -> String {
  let trimmed = path.trim_end_matches('/');
  match trimmed.rsplit_once('/') {
    Some((_, name)) if !name.is_empty() => name.to_string(),
    _ if !trimmed.is_empty() => trimmed.to_string(),
    _ => "workspace-file.txt".to_string(),
  }
}

/// Loaded content payload rendered by [`FilePreviewPane`].
#[derive(Debug, Clone)]
pub enum FilePreviewPayload {
  Text(WorkspaceFileText),
  Image {
    data_uri: String,
    mime: &'static str,
    bytes: usize,
    version: String,
  },
  Pdf {
    data_uri: String,
    bytes: usize,
    version: String,
    raw_bytes: Vec<u8>,
  },
  Spreadsheet {
    parsed: ParsedSpreadsheet,
    bytes: usize,
    version: String,
    raw_bytes: Vec<u8>,
  },
  RichDoc {
    parsed: ParsedRichDoc,
    bytes: usize,
    version: String,
    raw_bytes: Vec<u8>,
  },
}

impl PartialEq for FilePreviewPayload {
  fn eq(&self, other: &Self) -> bool {
    match (self, other) {
      (Self::Text(a), Self::Text(b)) => {
        a.absolute_path == b.absolute_path
          && a.version == b.version
          && a.offset == b.offset
          && a.lines == b.lines
          && a.eof == b.eof
          && a.text == b.text
      }
      (
        Self::Image {
          data_uri: a_uri,
          mime: a_mime,
          bytes: a_bytes,
          version: a_ver,
        },
        Self::Image {
          data_uri: b_uri,
          mime: b_mime,
          bytes: b_bytes,
          version: b_ver,
        },
      ) => a_uri == b_uri && a_mime == b_mime && a_bytes == b_bytes && a_ver == b_ver,
      (
        Self::Pdf {
          data_uri: a_uri,
          bytes: a_bytes,
          version: a_ver,
          ..
        },
        Self::Pdf {
          data_uri: b_uri,
          bytes: b_bytes,
          version: b_ver,
          ..
        },
      ) => a_uri == b_uri && a_bytes == b_bytes && a_ver == b_ver,
      (
        Self::Spreadsheet {
          parsed: a_parsed,
          bytes: a_bytes,
          version: a_ver,
          ..
        },
        Self::Spreadsheet {
          parsed: b_parsed,
          bytes: b_bytes,
          version: b_ver,
          ..
        },
      ) => a_parsed == b_parsed && a_bytes == b_bytes && a_ver == b_ver,
      (
        Self::RichDoc {
          parsed: a_parsed,
          bytes: a_bytes,
          version: a_ver,
          ..
        },
        Self::RichDoc {
          parsed: b_parsed,
          bytes: b_bytes,
          version: b_ver,
          ..
        },
      ) => a_parsed == b_parsed && a_bytes == b_bytes && a_ver == b_ver,
      _ => false,
    }
  }
}

/// Active view mode for text files that support structured/rendered preview.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextPreviewMode {
  Structured,
  Split,
  Source,
}

/// Format a bounded Markdown code snippet from a local file for sending to the active AI session.
pub fn format_local_file_chat_snippet(rel_path: &str, text: &str, locale: Locale) -> String {
  const MAX_SNIPPET_CHARS: usize = 4000;
  let lang = SyntaxLang::from_path(rel_path).label().to_ascii_lowercase();
  let fence_lang = if lang == "text" { "" } else { lang.as_str() };
  let mut body = String::new();
  let mut truncated = false;
  for ch in text.chars() {
    if body.len() + ch.len_utf8() > MAX_SNIPPET_CHARS {
      truncated = true;
      break;
    }
    body.push(ch);
  }
  if truncated {
    body.push_str("\n... (truncated)");
  }
  let intro = if locale == Locale::EnUs {
    format!("Please review local file `{rel_path}`:\n")
  } else {
    format!("请帮我分析本地文件 `{rel_path}`：\n")
  };
  format!("{intro}```{fence_lang}\n{body}\n```\n")
}

/// Unified rich file preview component for both standalone Files and right-side Workbench.
/// Supports both remote server sessions (`workspaceFiles/*`) and direct Desktop local projects (`local_root`).
#[component]
pub fn FilePreviewPane(
  session_id: String,
  path: String,
  #[props(default)] local_root: Option<String>,
  #[props(default = true)] show_mention_and_download: bool,
  #[props(default)] on_navigate_file: Option<EventHandler<String>>,
  #[props(default)] initial_payload: Option<FilePreviewPayload>,
) -> Element {
  let state = try_use_context::<AppState>();
  let locale = state.map(|s| (s.locale)()).unwrap_or(Locale::ZhCn);
  let is_en = locale == Locale::EnUs;

  let has_seed = initial_payload.is_some();
  let mut payload = use_signal(move || initial_payload);
  let mut loading = use_signal(move || !has_seed);
  let mut loading_more = use_signal(|| false);
  let mut error_msg = use_signal(|| None::<String>);
  let mut remote_notice = use_signal(|| None::<String>);
  let mut reload_tick = use_signal(|| 0u64);
  let mut watch_seq = use_signal(|| 0u64);
  let mut text_mode = use_signal(|| TextPreviewMode::Structured);
  let mut html_interactive = use_signal(|| false);
  let mut show_toc = use_signal(|| true);
  let mut lightbox_open = use_signal(|| false);
  let mut edit_mode = use_signal(|| false);
  let mut edit_draft = use_signal(String::new);
  let mut edit_base_version = use_signal(|| None::<String>);
  let mut edit_dirty = use_signal(|| false);
  let saving = use_signal(|| false);

  let sid_load = session_id.clone();
  let path_load = path.clone();
  let local_root_load = local_root.clone();
  use_effect(use_reactive(
    (&sid_load, &path_load, &local_root_load, &reload_tick),
    move |(sid, p, lroot, tick)| {
      if has_seed && tick() == 0 {
        loading.set(false);
        return;
      }
      loading.set(true);
      error_msg.set(None);
      remote_notice.set(None);
      edit_mode.set(false);
      edit_dirty.set(false);
      edit_base_version.set(None);
      text_mode.set(TextPreviewMode::Structured);
      html_interactive.set(false);
      spawn(async move {
        let loc = state.map(|s| *s.locale.peek()).unwrap_or(Locale::ZhCn);
        if let Some(root) = lroot {
          if let Some(mime) = image_mime_for_path(&p) {
            let res = {
              #[cfg(not(target_arch = "wasm32"))]
              {
                let (tx, rx) = tokio::sync::oneshot::channel();
                let r_c = root.clone();
                let p_c = p.clone();
                let _ = std::thread::Builder::new()
                  .name("dsh-local-img".to_string())
                  .spawn(move || {
                    let _ = tx.send(read_local_file_bytes(&r_c, &p_c, MAX_IMAGE_PREVIEW_BYTES));
                  });
                rx.await
                  .unwrap_or_else(|_| Err("Local image read cancelled".to_string()))
              }
              #[cfg(target_arch = "wasm32")]
              {
                read_local_file_bytes(&root, &p, MAX_IMAGE_PREVIEW_BYTES)
              }
            };
            match res {
              Ok(bin) => {
                if !bin.eof || bin.data.len() > MAX_IMAGE_PREVIEW_BYTES {
                  payload.set(None);
                  error_msg.set(Some(
                    loc
                      .pick(
                        "图片超过 5 MiB 安全预览上限，无法直接内联展示。",
                        "Image exceeds the 5 MiB safe preview limit and cannot be displayed inline.",
                      )
                      .to_string(),
                  ));
                } else {
                  match encode_image_data_uri_for(mime, &bin.data, loc) {
                    Ok(data_uri) => payload.set(Some(FilePreviewPayload::Image {
                      data_uri,
                      mime,
                      bytes: bin.data.len(),
                      version: bin.version,
                    })),
                    Err(err) => {
                      payload.set(None);
                      error_msg.set(Some(err));
                    }
                  }
                }
              }
              Err(err) => {
                payload.set(None);
                error_msg.set(Some(format!(
                  "{}{err}",
                  loc.pick("读取本地图片失败：", "Failed to read local image: ")
                )));
              }
            }
          } else if is_pdf_path(&p) {
            let res = {
              #[cfg(not(target_arch = "wasm32"))]
              {
                let (tx, rx) = tokio::sync::oneshot::channel();
                let r_c = root.clone();
                let p_c = p.clone();
                let _ = std::thread::Builder::new()
                  .name("dsh-local-pdf".to_string())
                  .spawn(move || {
                    let _ = tx.send(read_local_file_bytes(&r_c, &p_c, MAX_PDF_PREVIEW_BYTES));
                  });
                rx.await
                  .unwrap_or_else(|_| Err("Local PDF read cancelled".to_string()))
              }
              #[cfg(target_arch = "wasm32")]
              {
                read_local_file_bytes(&root, &p, MAX_PDF_PREVIEW_BYTES)
              }
            };
            match res {
              Ok(bin) => {
                if !bin.eof || bin.data.len() > MAX_PDF_PREVIEW_BYTES {
                  payload.set(None);
                  error_msg.set(Some(
                    loc
                      .pick(
                        "PDF 超过 10 MiB 安全预览上限，无法直接内联展示。",
                        "PDF exceeds the 10 MiB safe preview limit and cannot be displayed inline.",
                      )
                      .to_string(),
                  ));
                } else {
                  match encode_pdf_data_uri_for(&bin.data, loc == Locale::EnUs) {
                    Ok(data_uri) => payload.set(Some(FilePreviewPayload::Pdf {
                      data_uri,
                      bytes: bin.data.len(),
                      version: bin.version,
                      raw_bytes: bin.data,
                    })),
                    Err(err) => {
                      payload.set(None);
                      error_msg.set(Some(err));
                    }
                  }
                }
              }
              Err(err) => {
                payload.set(None);
                error_msg.set(Some(format!(
                  "{}{err}",
                  loc.pick("读取本地 PDF 失败：", "Failed to read local PDF: ")
                )));
              }
            }
          } else if is_spreadsheet_path(&p) {
            let res = {
              #[cfg(not(target_arch = "wasm32"))]
              {
                let (tx, rx) = tokio::sync::oneshot::channel();
                let r_c = root.clone();
                let p_c = p.clone();
                let _ = std::thread::Builder::new()
                  .name("dsh-local-sheet".to_string())
                  .spawn(move || {
                    let _ = tx.send(read_local_file_bytes(
                      &r_c,
                      &p_c,
                      MAX_SPREADSHEET_PREVIEW_BYTES,
                    ));
                  });
                rx.await
                  .unwrap_or_else(|_| Err("Local spreadsheet read cancelled".to_string()))
              }
              #[cfg(target_arch = "wasm32")]
              {
                read_local_file_bytes(&root, &p, MAX_SPREADSHEET_PREVIEW_BYTES)
              }
            };
            match res {
              Ok(bin) => {
                if !bin.eof || bin.data.len() > MAX_SPREADSHEET_PREVIEW_BYTES {
                  payload.set(None);
                  error_msg.set(Some(
                    loc
                      .pick(
                        "电子表格超过 10 MiB 安全预览上限，请使用外部应用打开。",
                        "Spreadsheet exceeds the 10 MiB safe preview limit. Open externally instead.",
                      )
                      .to_string(),
                  ));
                } else {
                  match parse_spreadsheet_bytes_for(&p, &bin.data, loc == Locale::EnUs) {
                    Ok(parsed) => payload.set(Some(FilePreviewPayload::Spreadsheet {
                      parsed,
                      bytes: bin.data.len(),
                      version: bin.version,
                      raw_bytes: bin.data,
                    })),
                    Err(err) => {
                      payload.set(None);
                      error_msg.set(Some(err));
                    }
                  }
                }
              }
              Err(err) => {
                payload.set(None);
                error_msg.set(Some(format!(
                  "{}{err}",
                  loc.pick("读取本地电子表格失败：", "Failed to read local spreadsheet: ")
                )));
              }
            }
          } else if rich_doc_kind_for_path(&p).is_some() {
            let res = {
              #[cfg(not(target_arch = "wasm32"))]
              {
                let (tx, rx) = tokio::sync::oneshot::channel();
                let r_c = root.clone();
                let p_c = p.clone();
                let _ = std::thread::Builder::new()
                  .name("dsh-local-doc".to_string())
                  .spawn(move || {
                    let _ = tx.send(read_local_file_bytes(
                      &r_c,
                      &p_c,
                      MAX_RICH_DOC_PREVIEW_BYTES,
                    ));
                  });
                rx.await
                  .unwrap_or_else(|_| Err("Local document read cancelled".to_string()))
              }
              #[cfg(target_arch = "wasm32")]
              {
                read_local_file_bytes(&root, &p, MAX_RICH_DOC_PREVIEW_BYTES)
              }
            };
            match res {
              Ok(bin) => {
                if !bin.eof || bin.data.len() > MAX_RICH_DOC_PREVIEW_BYTES {
                  payload.set(None);
                  error_msg.set(Some(
                    loc
                      .pick(
                        "文档超过 15 MiB 安全预览上限，请使用默认应用打开。",
                        "Document exceeds the 15 MiB safe preview limit. Open externally instead.",
                      )
                      .to_string(),
                  ));
                } else {
                  match parse_rich_doc_bytes_for(&p, &bin.data, loc == Locale::EnUs) {
                    Ok(parsed) => payload.set(Some(FilePreviewPayload::RichDoc {
                      parsed,
                      bytes: bin.data.len(),
                      version: bin.version,
                      raw_bytes: bin.data,
                    })),
                    Err(err) => {
                      payload.set(None);
                      error_msg.set(Some(err));
                    }
                  }
                }
              }
              Err(err) => {
                payload.set(None);
                error_msg.set(Some(format!(
                  "{}{err}",
                  loc.pick("读取本地文档失败：", "Failed to read local document: ")
                )));
              }
            }
          } else {
            let initial_limit = if is_html_path(&p) {
              HTML_INITIAL_LINES
            } else {
              FILE_PAGE_LINES
            };
            let res = {
              #[cfg(not(target_arch = "wasm32"))]
              {
                let (tx, rx) = tokio::sync::oneshot::channel();
                let r_c = root.clone();
                let p_c = p.clone();
                let _ = std::thread::Builder::new()
                  .name("dsh-local-text".to_string())
                  .spawn(move || {
                    let _ = tx.send(read_local_file_text(
                      &r_c,
                      &p_c,
                      None,
                      Some(initial_limit),
                    ));
                  });
                rx.await
                  .unwrap_or_else(|_| Err("Local text read cancelled".to_string()))
              }
              #[cfg(target_arch = "wasm32")]
              {
                read_local_file_text(&root, &p, None, Some(initial_limit))
              }
            };
            match res {
              Ok(page) => payload.set(Some(FilePreviewPayload::Text(page))),
              Err(err) => {
                payload.set(None);
                error_msg.set(Some(format!(
                  "{}{err}",
                  loc.pick("无法以文本方式读取该文件：", "Failed to read file as text: ")
                )));
              }
            }
          }
          loading.set(false);
          return;
        }

        let Some(client) = state.and_then(|s| s.client.peek().clone()) else {
          loading.set(false);
          return;
        };
        if let Some(mime) = image_mime_for_path(&p) {
          let opts = WorkspaceByteReadOptions {
            range: Some(WorkspaceByteRange {
              offset: Some(0),
              length: Some((MAX_IMAGE_PREVIEW_BYTES + 1) as u64),
            }),
            base_file: None,
          };
          match client.read_workspace_file_bytes(sid, p, opts).await {
            Ok(bin) => {
              if !bin.eof || bin.data.len() > MAX_IMAGE_PREVIEW_BYTES {
                payload.set(None);
                error_msg.set(Some(
                  loc
                    .pick(
                      "图片超过 5 MiB 安全预览上限，无法直接内联展示。",
                      "Image exceeds the 5 MiB safe preview limit and cannot be displayed inline.",
                    )
                    .to_string(),
                ));
              } else {
                match encode_image_data_uri_for(mime, &bin.data, loc) {
                  Ok(data_uri) => {
                    payload.set(Some(FilePreviewPayload::Image {
                      data_uri,
                      mime,
                      bytes: bin.data.len(),
                      version: bin.version,
                    }));
                  }
                  Err(err) => {
                    payload.set(None);
                    error_msg.set(Some(err));
                  }
                }
              }
            }
            Err(err) => {
              payload.set(None);
              error_msg.set(Some(format!(
                "{}{err}",
                loc.pick("读取远端图片失败：", "Failed to read remote image: ")
              )));
            }
          }
        } else if is_pdf_path(&p) {
          let opts = WorkspaceByteReadOptions {
            range: Some(WorkspaceByteRange {
              offset: Some(0),
              length: Some((MAX_PDF_PREVIEW_BYTES + 1) as u64),
            }),
            base_file: None,
          };
          match client.read_workspace_file_bytes(sid, p, opts).await {
            Ok(bin) => {
              if !bin.eof || bin.data.len() > MAX_PDF_PREVIEW_BYTES {
                payload.set(None);
                error_msg.set(Some(
                  loc
                    .pick(
                      "PDF 超过 10 MiB 安全预览上限，无法直接内联展示。",
                      "PDF exceeds the 10 MiB safe preview limit and cannot be displayed inline.",
                    )
                    .to_string(),
                ));
              } else {
                match encode_pdf_data_uri_for(&bin.data, loc == Locale::EnUs) {
                  Ok(data_uri) => {
                    payload.set(Some(FilePreviewPayload::Pdf {
                      data_uri,
                      bytes: bin.data.len(),
                      version: bin.version,
                      raw_bytes: bin.data,
                    }));
                  }
                  Err(err) => {
                    payload.set(None);
                    error_msg.set(Some(err));
                  }
                }
              }
            }
            Err(err) => {
              payload.set(None);
              error_msg.set(Some(format!(
                "{}{err}",
                loc.pick("读取远端 PDF 失败：", "Failed to read remote PDF: ")
              )));
            }
          }
        } else if is_spreadsheet_path(&p) {
          let opts = WorkspaceByteReadOptions {
            range: Some(WorkspaceByteRange {
              offset: Some(0),
              length: Some((MAX_SPREADSHEET_PREVIEW_BYTES + 1) as u64),
            }),
            base_file: None,
          };
          match client.read_workspace_file_bytes(sid, p.clone(), opts).await {
            Ok(bin) => {
              if !bin.eof || bin.data.len() > MAX_SPREADSHEET_PREVIEW_BYTES {
                payload.set(None);
                error_msg.set(Some(
                  loc
                    .pick(
                      "电子表格超过 10 MiB 安全预览上限，无法直接内联展示。",
                      "Spreadsheet exceeds the 10 MiB safe preview limit and cannot be displayed inline.",
                    )
                    .to_string(),
                ));
              } else {
                match parse_spreadsheet_bytes_for(&p, &bin.data, loc == Locale::EnUs) {
                  Ok(parsed) => {
                    payload.set(Some(FilePreviewPayload::Spreadsheet {
                      parsed,
                      bytes: bin.data.len(),
                      version: bin.version,
                      raw_bytes: bin.data,
                    }));
                  }
                  Err(err) => {
                    payload.set(None);
                    error_msg.set(Some(err));
                  }
                }
              }
            }
            Err(err) => {
              payload.set(None);
              error_msg.set(Some(format!(
                "{}{err}",
                loc.pick("读取远端电子表格失败：", "Failed to read remote spreadsheet: ")
              )));
            }
          }
        } else if rich_doc_kind_for_path(&p).is_some() {
          let opts = WorkspaceByteReadOptions {
            range: Some(WorkspaceByteRange {
              offset: Some(0),
              length: Some((MAX_RICH_DOC_PREVIEW_BYTES + 1) as u64),
            }),
            base_file: None,
          };
          match client.read_workspace_file_bytes(sid, p.clone(), opts).await {
            Ok(bin) => {
              if !bin.eof || bin.data.len() > MAX_RICH_DOC_PREVIEW_BYTES {
                payload.set(None);
                error_msg.set(Some(
                  loc
                    .pick(
                      "文档超过 15 MiB 安全预览上限，无法直接内联展示。",
                      "Document exceeds the 15 MiB safe preview limit and cannot be displayed inline.",
                    )
                    .to_string(),
                ));
              } else {
                match parse_rich_doc_bytes_for(&p, &bin.data, loc == Locale::EnUs) {
                  Ok(parsed) => payload.set(Some(FilePreviewPayload::RichDoc {
                    parsed,
                    bytes: bin.data.len(),
                    version: bin.version,
                    raw_bytes: bin.data,
                  })),
                  Err(err) => {
                    payload.set(None);
                    error_msg.set(Some(err));
                  }
                }
              }
            }
            Err(err) => {
              payload.set(None);
              error_msg.set(Some(format!(
                "{}{err}",
                loc.pick("读取远端文档失败：", "Failed to read remote document: ")
              )));
            }
          }
        } else {
          let initial_limit = if is_html_path(&p) {
            HTML_INITIAL_LINES
          } else {
            FILE_PAGE_LINES
          };
          let range = WorkspaceFileRange {
            offset: None,
            limit: Some(initial_limit),
          };
          match client.read_workspace_file(sid, p, range).await {
            Ok(page) => payload.set(Some(FilePreviewPayload::Text(page))),
            Err(err) => {
              payload.set(None);
              error_msg.set(Some(format!(
                "{}{err}",
                loc.pick("无法以文本方式读取该文件：", "Failed to read file as text: ")
              )));
            }
          }
        }
        loading.set(false);
      });
    },
  ));

  // Watch file changes: lightweight local mtime polling in Local mode, `watch_workspace_file` in Remote mode.
  let sid_watch = session_id.clone();
  let path_watch = path.clone();
  let local_root_watch = local_root.clone();
  use_effect(use_reactive(
    (&sid_watch, &path_watch, &local_root_watch),
    move |(sid, p, lroot)| {
      let my_wseq = watch_seq.peek().wrapping_add(1);
      watch_seq.set(my_wseq);
      if let Some(root) = lroot {
        if cfg!(test) {
          return;
        }
        spawn(async move {
          loop {
            dsh_client_rs::transport::sleep(Duration::from_secs(2)).await;
            if *watch_seq.peek() != my_wseq {
              return;
            }
            let current_ver = match payload.peek().as_ref() {
              Some(FilePreviewPayload::Text(t)) => Some(t.version.clone()),
              Some(FilePreviewPayload::Image { version, .. })
              | Some(FilePreviewPayload::Pdf { version, .. })
              | Some(FilePreviewPayload::Spreadsheet { version, .. })
              | Some(FilePreviewPayload::RichDoc { version, .. }) => Some(version.clone()),
              None => None,
            };
            let Some(loaded_ver) = current_ver else {
              continue;
            };
            let disk_res = {
              #[cfg(not(target_arch = "wasm32"))]
              {
                let (tx, rx) = tokio::sync::oneshot::channel();
                let r_c = root.clone();
                let p_c = p.clone();
                let _ = std::thread::Builder::new()
                  .name("dsh-local-stat".to_string())
                  .spawn(move || {
                    let _ = tx.send(stat_local_file_version(&r_c, &p_c));
                  });
                rx.await.unwrap_or_else(|_| Ok(Some(loaded_ver.clone())))
              }
              #[cfg(target_arch = "wasm32")]
              {
                stat_local_file_version(&root, &p)
              }
            };
            if *watch_seq.peek() != my_wseq {
              return;
            }
            let loc = state.map(|s| *s.locale.peek()).unwrap_or(Locale::ZhCn);
            match disk_res {
              Ok(Some(disk_ver)) if disk_ver != loaded_ver => {
                remote_notice.set(Some(
                  loc
                    .pick(
                      "本地文件已在磁盘发生变更，点击刷新加载最新内容。",
                      "Local file changed on disk. Click Refresh to load the latest content.",
                    )
                    .to_string(),
                ));
              }
              Ok(None) => {
                remote_notice.set(Some(
                  loc
                    .pick("本地文件已被删除或移动。", "Local file was deleted or moved.")
                    .to_string(),
                ));
              }
              _ => {}
            }
          }
        });
        return;
      }
    spawn(async move {
      let Some(client) = state.and_then(|s| s.client.peek().clone()) else {
        return;
      };
      let Ok(mut stream) = client.watch_workspace_file(sid, p).await else {
        return;
      };
      while let Some(item) = stream.next_item().await {
        if *watch_seq.peek() != my_wseq {
          return;
        }
        match item {
          Ok(WorkspaceFileWatchFrame::Ready) => {}
          Ok(WorkspaceFileWatchFrame::Change { change }) => {
            let loc = state.map(|s| *s.locale.peek()).unwrap_or(Locale::ZhCn);
            match change {
              WorkspaceFileChange::Present { version, .. } => {
                let current_ver = match payload.peek().as_ref() {
                  Some(FilePreviewPayload::Text(t)) => Some(t.version.clone()),
                  Some(FilePreviewPayload::Image { version, .. })
                  | Some(FilePreviewPayload::Pdf { version, .. })
                  | Some(FilePreviewPayload::Spreadsheet { version, .. })
                  | Some(FilePreviewPayload::RichDoc { version, .. }) => Some(version.clone()),
                  None => None,
                };
                if current_ver.as_deref() != Some(version.as_str()) {
                  remote_notice.set(Some(
                    loc
                      .pick(
                        "远端文件已发生变更，点击刷新查看最新内容。",
                        "Remote file changed. Click Refresh to load the latest content.",
                      )
                      .to_string(),
                  ));
                }
              }
              WorkspaceFileChange::Absent { .. } => {
                remote_notice.set(Some(
                  loc
                    .pick("远端文件已被删除或移动。", "Remote file was deleted or moved.")
                    .to_string(),
                ));
              }
            }
          }
          Err(_) => break,
        }
      }
    });
  }));

  let is_local = local_root.is_some();
  let current_payload = payload.read().clone();
  let abs_path = match current_payload.as_ref() {
    Some(FilePreviewPayload::Text(t)) if !t.absolute_path.is_empty() => Some(t.absolute_path.clone()),
    _ => local_root.as_ref().map(|root| {
      format!("{}/{}", root.trim_end_matches('/'), path.trim_start_matches('/'))
    }),
  };
  let size_bytes = match current_payload.as_ref() {
    Some(FilePreviewPayload::Text(t)) => t.bytes,
    Some(FilePreviewPayload::Image { bytes, .. })
    | Some(FilePreviewPayload::Pdf { bytes, .. })
    | Some(FilePreviewPayload::Spreadsheet { bytes, .. })
    | Some(FilePreviewPayload::RichDoc { bytes, .. }) => Some(*bytes as u64),
    None => None,
  };
  let line_count = match current_payload.as_ref() {
    Some(FilePreviewPayload::Text(t)) => Some(t.lines),
    _ => None,
  };
  let fallback_text_dl = match current_payload.as_ref() {
    Some(FilePreviewPayload::Text(t)) => Some(t.text.clone()),
    _ => None,
  };

  let path_copy = if is_local {
    abs_path.clone().unwrap_or_else(|| path.clone())
  } else {
    path.clone()
  };
  let path_cite = path.clone();
  let sid_cite = session_id.clone();
  let path_dl = path.clone();
  let sid_dl = session_id.clone();
  let sid_more = session_id.clone();
  let path_more = path.clone();
  let local_root_more1 = local_root.clone();
  let local_root_more2 = local_root.clone();
  let local_abs_finder = abs_path.clone();
  let local_abs_open = abs_path.clone();
  let local_abs_pdf_open = if is_local { abs_path.clone() } else { None };
  let local_term_dir = local_root
    .as_deref()
    .map(|root| resolve_local_dir_string(root, &path));
  let local_chat_text = fallback_text_dl.clone();
  let path_chat_local = path.clone();
  let can_edit_local_text = is_local
    && matches!(current_payload.as_ref(), Some(FilePreviewPayload::Text(_)))
    && size_bytes.unwrap_or(0) <= MAX_LOCAL_EDIT_BYTES as u64;
  let local_root_edit = local_root.clone();
  let path_edit = path.clone();
  let local_root_save_btn = local_root.clone();
  let path_save_btn = path.clone();
  let local_root_save_key = local_root.clone();
  let path_save_key = path.clone();
  let drag_header_path = path.clone();
  let drag_header_root = local_root.clone();

  let save_local_edit = move |root: String, rel: String| {
    let mut saving_sig = saving;
    let mut err_sig = error_msg;
    let mut base_ver_sig = edit_base_version;
    let mut dirty_sig = edit_dirty;
    let mut notice_sig = remote_notice;
    let mut payload_sig = payload;
    let content = edit_draft.peek().clone();
    let expected = base_ver_sig.peek().clone();
    saving_sig.set(true);
    err_sig.set(None);
    spawn(async move {
      let loc = state.map(|s| *s.locale.peek()).unwrap_or(Locale::ZhCn);
      let res = {
        #[cfg(not(target_arch = "wasm32"))]
        {
          let (tx, rx) = tokio::sync::oneshot::channel();
          let r_c = root.clone();
          let p_c = rel.clone();
          let c_c = content.clone();
          let e_c = expected.clone();
          let _ = std::thread::Builder::new()
            .name("dsh-local-save".to_string())
            .spawn(move || {
              let _ = tx.send(write_local_file_text(&r_c, &p_c, &c_c, e_c.as_deref()));
            });
          rx.await
            .unwrap_or_else(|_| Err("Local save worker cancelled".to_string()))
        }
        #[cfg(target_arch = "wasm32")]
        {
          write_local_file_text(&root, &rel, &content, expected.as_deref())
        }
      };

      match res {
        Ok(new_ver) => {
          base_ver_sig.set(Some(new_ver.clone()));
          dirty_sig.set(false);
          notice_sig.set(None);
          if let Some(FilePreviewPayload::Text(prev)) = payload_sig.write().as_mut() {
            prev.text = content.clone();
            prev.bytes = Some(content.len() as u64);
            prev.lines = content.lines().count() as u64;
            prev.eof = true;
            prev.version = new_ver;
          }
          if let Some(st) = state {
            st.notify(
              BannerKind::Success,
              loc.pick("已保存本地文件", "Saved local file"),
            );
          }
        }
        Err(err) => {
          err_sig.set(Some(err));
        }
      }
      saving_sig.set(false);
    });
  };

  let allow_drag_split = state
    .map(|s| s.capabilities().desktop_drag_and_split)
    .unwrap_or(true);
  let allow_local_edit = state
    .map(|s| s.capabilities().local_workspace_tools)
    .unwrap_or(true);

  rsx! {
    div { class: "flex h-full min-h-0 flex-col overflow-hidden",
      div { class: "flex flex-wrap items-center justify-between gap-2 border-b border-border bg-muted/30 px-3 py-2 text-xs shrink-0",
        div {
          class: if allow_drag_split {
            "min-w-0 flex-1 cursor-grab active:cursor-grabbing"
          } else {
            "min-w-0 flex-1"
          },
          draggable: if allow_drag_split { "true" } else { "false" },
          title: if allow_drag_split {
            locale.pick(
              "按住此处拖入对话区即可插入 @引用或图片附件",
              "Drag header into chat to insert @mention or attach image",
            )
          } else {
            ""
          },
          ondragstart: move |_| {
            if allow_drag_split && let Some(st) = state {
              let mut df = st.dragged_file;
              df.set(Some(InternalDraggedFile {
                path: drag_header_path.clone(),
                local_root: drag_header_root.clone(),
                is_dir: false,
              }));
            }
          },
          ondragend: move |_| {
            if let Some(st) = state {
              let mut df = st.dragged_file;
              df.set(None);
            }
          },
          div { class: "truncate font-semibold text-foreground dsh-mono", "{path}" }
          if let Some(abs) = abs_path {
            div { class: "truncate text-[11px] text-muted-foreground dsh-mono", "{abs}" }
          }
        }
        div { class: "flex flex-wrap shrink-0 items-center gap-1.5",
          if let Some(bytes) = size_bytes {
            Badge { variant: BadgeVariant::Secondary, style: BadgeStyle::Soft, size: BadgeSize::Xs,
              "{format_bytes(bytes)}"
            }
          }
          if let Some(lines) = line_count {
            Badge { variant: BadgeVariant::Outline, style: BadgeStyle::Outline, size: BadgeSize::Xs,
              if is_en { "{lines} lines" } else { "{lines} 行" }
            }
          }
          Button {
            variant: ButtonVariant::Ghost,
            size: ButtonSize::Xs,
            class: "whitespace-nowrap shrink-0",
            onclick: move |_| {
              let p = path_copy.clone();
              spawn(async move {
                let loc = state.map(|s| *s.locale.peek()).unwrap_or(Locale::ZhCn);
                match clipboard::copy_text(p.clone()).await {
                  Ok(()) => {
                    if let Some(state) = state {
                      let msg = if loc == Locale::EnUs {
                        format!("Copied path: {p}")
                      } else {
                        format!("已复制路径：{p}")
                      };
                      state.notify(BannerKind::Success, msg);
                    }
                  }
                  Err(err) => {
                    if let Some(state) = state {
                      let msg = if loc == Locale::EnUs {
                        format!("Failed to copy path: {err}")
                      } else {
                        format!("复制路径失败：{err}")
                      };
                      state.notify(BannerKind::Error, msg);
                    }
                  }
                }
              });
            },
            {locale.pick("复制路径", "Copy Path")}
          }
          if is_local && allow_local_edit {
            if can_edit_local_text {
              if edit_mode() {
                if edit_dirty() {
                  Badge { variant: BadgeVariant::Warning, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                    {locale.pick("未保存", "Unsaved")}
                  }
                }
                Button {
                  variant: ButtonVariant::Primary,
                  size: ButtonSize::Xs,
                  class: "whitespace-nowrap shrink-0",
                  loading: saving(),
                  disabled: !edit_dirty() || saving(),
                  onclick: move |_| {
                    if let Some(root) = local_root_save_btn.clone() {
                      save_local_edit(root, path_save_btn.clone());
                    }
                  },
                  {locale.pick("保存 (⌘S)", "Save (⌘S)")}
                }
                Button {
                  variant: ButtonVariant::Ghost,
                  size: ButtonSize::Xs,
                  class: "whitespace-nowrap shrink-0",
                  disabled: saving(),
                  onclick: move |_| {
                    edit_mode.set(false);
                    edit_dirty.set(false);
                  },
                  {locale.pick("退出编辑", "Done")}
                }
              } else {
                Button {
                  variant: ButtonVariant::Outline,
                  size: ButtonSize::Xs,
                  class: "whitespace-nowrap shrink-0",
                  onclick: move |_| {
                    let Some(root) = local_root_edit.clone() else {
                      return;
                    };
                    let rel = path_edit.clone();
                    error_msg.set(None);
                    spawn(async move {
                      let res = {
                        #[cfg(not(target_arch = "wasm32"))]
                        {
                          let (tx, rx) = tokio::sync::oneshot::channel();
                          let _ = std::thread::Builder::new()
                            .name("dsh-local-open-edit".to_string())
                            .spawn(move || {
                              let _ = tx.send(read_local_file_full_text(&root, &rel));
                            });
                          rx.await
                            .unwrap_or_else(|_| Err("Local file load cancelled".to_string()))
                        }
                        #[cfg(target_arch = "wasm32")]
                        {
                          read_local_file_full_text(&root, &rel)
                        }
                      };
                      match res {
                        Ok((full_text, ver)) => {
                          edit_draft.set(full_text);
                          edit_base_version.set(Some(ver));
                          edit_dirty.set(false);
                          edit_mode.set(true);
                        }
                        Err(err) => error_msg.set(Some(err)),
                      }
                    });
                  },
                  {locale.pick("编辑", "Edit")}
                }
              }
            }
            if let Some(term_dir) = local_term_dir.clone() {
              Button {
                variant: ButtonVariant::Secondary,
                size: ButtonSize::Xs,
                class: "whitespace-nowrap shrink-0",
                onclick: move |_| {
                  if let Some(state) = state {
                    state.open_quick_terminal_at(term_dir.clone());
                  }
                },
                {locale.pick("在此开终端", "Terminal Here")}
              }
            }
            if let Some(open_p) = local_abs_open.clone() {
              Button {
                variant: ButtonVariant::Outline,
                size: ButtonSize::Xs,
                class: "whitespace-nowrap shrink-0",
                onclick: move |_| {
                  let _ = desktop::open_local_path_default(&open_p);
                },
                {locale.pick("默认应用打开", "Open Externally")}
              }
            }
            if let Some(reveal_p) = local_abs_finder.clone() {
              Button {
                variant: ButtonVariant::Outline,
                size: ButtonSize::Xs,
                class: "whitespace-nowrap shrink-0",
                onclick: move |_| {
                  let _ = desktop::reveal_in_finder(&reveal_p);
                },
                "Finder"
              }
            }
            if let Some(snippet_src) = local_chat_text.clone()
              && state.is_some_and(|s| s.client.read().is_some())
            {
              Button {
                variant: ButtonVariant::Outline,
                size: ButtonSize::Xs,
                class: "whitespace-nowrap shrink-0",
                onclick: move |_| {
                  if let Some(state) = state {
                    let loc = *state.locale.peek();
                    let active_sid = state.snapshot.peek().active_session_id.clone();
                    let snippet = format_local_file_chat_snippet(&path_chat_local, &snippet_src, loc);
                    let existing = state.peek_draft_for_session(active_sid.as_deref());
                    let next = if existing.trim().is_empty() {
                      snippet
                    } else {
                      format!("{existing}\n\n{snippet}")
                    };
                    state.set_draft_for_session(active_sid.as_deref(), next);
                    let mut nav = state.nav;
                    nav.set(NavSection::Chat);
                    state.notify(
                      BannerKind::Info,
                      loc.pick(
                        "已将本地文件内容插入到当前 AI 会话输入框",
                        "Inserted local file snippet into active AI session composer",
                      ),
                    );
                  }
                },
                {locale.pick("发送到对话", "Send to Chat")}
              }
            }
          } else if show_mention_and_download {
            Button {
              variant: ButtonVariant::Outline,
              size: ButtonSize::Xs,
              class: "whitespace-nowrap shrink-0",
              onclick: move |_| {
                let mention = format_file_at_mention(&path_cite);
                if mention.is_empty() {
                  return;
                }
                if let Some(state) = state {
                  let existing = state.peek_draft_for_session(Some(&sid_cite));
                  let next = if existing.is_empty() {
                    format!("{mention} ")
                  } else if existing.ends_with(char::is_whitespace) {
                    format!("{existing}{mention} ")
                  } else {
                    format!("{existing} {mention} ")
                  };
                  state.set_draft_for_session(Some(&sid_cite), next);
                  let mut nav = state.nav;
                  nav.set(NavSection::Chat);
                  let loc = *state.locale.peek();
                  let msg = if loc == Locale::EnUs {
                    format!("Inserted mention {mention} into active session")
                  } else {
                    format!("已插入引用 {mention} 至当前会话")
                  };
                  state.notify(BannerKind::Info, msg);
                }
              },
              {locale.pick("插入 @引用", "Insert @Mention")}
            }
            Button {
              variant: ButtonVariant::Outline,
              size: ButtonSize::Xs,
              class: "whitespace-nowrap shrink-0",
              onclick: move |_| {
                let sid = sid_dl.clone();
                let rel = path_dl.clone();
                let fallback = fallback_text_dl.clone();
                spawn(async move {
                  let filename = file_basename(&rel);
                  let bytes = if let Some(client) = state.and_then(|s| s.client.peek().clone()) {
                    match client
                      .read_workspace_file_bytes(
                        sid,
                        rel.clone(),
                        WorkspaceByteReadOptions {
                          range: Some(WorkspaceByteRange {
                            offset: Some(0),
                            length: Some(20 * 1024 * 1024),
                          }),
                          base_file: None,
                        },
                      )
                      .await
                    {
                      Ok(raw) => raw.data,
                      Err(_) => fallback.unwrap_or_default().into_bytes(),
                    }
                  } else {
                    fallback.unwrap_or_default().into_bytes()
                  };
                  let loc = state.map(|s| *s.locale.peek()).unwrap_or(Locale::ZhCn);
                  match download::save_exported_bytes(
                    &filename,
                    "application/octet-stream",
                    &bytes,
                  ) {
                    Ok(saved) => {
                      if let Some(state) = state {
                        let msg = if loc == Locale::EnUs {
                          format!("Downloaded file: {saved}")
                        } else {
                          format!("已下载文件：{saved}")
                        };
                        state.notify_with_reveal(BannerKind::Success, msg, saved);
                      }
                    }
                    Err(err) => {
                      if let Some(state) = state {
                        state.notify(BannerKind::Error, err);
                      }
                    }
                  }
                });
              },
              {locale.pick("下载", "Download")}
            }
          }
          Button {
            variant: ButtonVariant::Outline,
            size: ButtonSize::Xs,
            class: "whitespace-nowrap shrink-0",
            loading: loading(),
            onclick: move |_| {
              let next = reload_tick.peek().wrapping_add(1);
              reload_tick.set(next);
            },
            "{locale.t(CopyKey::CommonRefresh)}"
          }
        }
      }

      if let Some(notice) = remote_notice.read().clone() {
        div { class: "flex items-center justify-between gap-2 border-b border-border bg-primary/10 px-3 py-1.5 text-xs shrink-0",
          span { class: "text-foreground", "🔔 {notice}" }
          Button {
            variant: ButtonVariant::Primary,
            size: ButtonSize::Xs,
            class: "whitespace-nowrap shrink-0",
            onclick: move |_| {
              let next = reload_tick.peek().wrapping_add(1);
              reload_tick.set(next);
            },
            {locale.pick("立即刷新", "Refresh Now")}
          }
        }
      }

      div { class: "min-h-0 flex-1 overflow-auto bg-muted/15 p-3",
        if loading() {
          div { class: "flex items-center justify-center gap-2 py-12 text-xs text-muted-foreground",
            Spinner { size: SpinnerSize::Sm }
            span { {locale.pick("正在读取远端文件...", "Loading remote file...")} }
          }
        } else if let Some(err) = error_msg.read().clone() {
          Alert { variant: AlertVariant::Destructive, style: AlertStyle::Soft, class: "p-3",
            AlertDescription { class: "text-xs break-all", "{err}" }
          }
        } else if let Some(data) = current_payload {
          match data {
            FilePreviewPayload::Image {
              data_uri,
              mime,
              bytes,
              ..
            } => rsx! {
              div { class: "flex flex-col items-center gap-3",
                div { class: "flex flex-wrap items-center gap-2 text-[11px] text-muted-foreground",
                  Badge { variant: BadgeVariant::Secondary, style: BadgeStyle::Soft, size: BadgeSize::Xs, "{mime}" }
                  span { "{bytes} {locale.pick(\"字节\", \"bytes\")}" }
                  Button {
                    variant: ButtonVariant::Outline,
                    size: ButtonSize::Xs,
                    class: "whitespace-nowrap shrink-0",
                    onclick: move |_| lightbox_open.set(true),
                    {locale.pick("🔍 放大预览", "🔍 Zoom In")}
                  }
                }
                button {
                  r#type: "button",
                  class: "cursor-zoom-in rounded-md focus:outline-none focus:ring-2 focus:ring-primary/50",
                  title: locale.pick("点击放大查看原图", "Click to view full-size image"),
                  onclick: move |_| lightbox_open.set(true),
                  img {
                    src: "{data_uri}",
                    alt: "{path}",
                    class: "max-h-[68vh] max-w-full rounded-md border border-border object-contain bg-background",
                  }
                }
                Dialog {
                  open: Some(lightbox_open()),
                  on_open_change: move |next: bool| lightbox_open.set(next),
                  DialogOverlay {}
                  DialogContent { class: "max-w-[92vw] max-h-[92vh] flex flex-col gap-3 overflow-hidden",
                    DialogClose { "✕" }
                    DialogTitle { class: "dsh-mono text-xs truncate pr-8",
                      "{path} ({mime}, {bytes} {locale.pick(\"字节\", \"bytes\")})"
                    }
                    div { class: "flex min-h-40 flex-1 items-center justify-center overflow-auto rounded-md bg-muted/30 p-2",
                      img {
                        src: "{data_uri}",
                        alt: "{path}",
                        class: "max-h-[78vh] max-w-full object-contain",
                      }
                    }
                  }
                }
              }
            },
            FilePreviewPayload::Pdf {
              data_uri,
              bytes,
              raw_bytes,
              ..
            } => {
              let download_name = file_basename(&path);
              let pdf_meta = inspect_pdf_metadata(&raw_bytes);
              let pdf_local_open = local_abs_pdf_open.clone();
              let pdf_raw_open = raw_bytes.clone();
              let pdf_name_open = download_name.clone();
              rsx! {
                div { class: "flex h-full min-h-[60vh] flex-col gap-2",
                  div { class: "flex flex-wrap items-center justify-between gap-2 rounded-md border border-border bg-card/70 px-2.5 py-1.5 text-[11px] text-muted-foreground",
                    div { class: "flex flex-wrap items-center gap-1.5",
                      Badge { variant: BadgeVariant::Secondary, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                        if let Some(ver) = pdf_meta.version.as_deref() {
                          "PDF {ver}"
                        } else {
                          {locale.pick("PDF · 只读预览", "PDF · Read-only")}
                        }
                      }
                      if let Some(pages) = pdf_meta.page_count_hint {
                        Badge { variant: BadgeVariant::Outline, style: BadgeStyle::Outline, size: BadgeSize::Xs,
                          if is_en { "~{pages} pages" } else { "约 {pages} 页" }
                        }
                      }
                      span { "{format_bytes(bytes as u64)}" }
                    }
                    div { class: "flex flex-wrap items-center gap-1.5",
                      if let Some(local_p) = pdf_local_open {
                        Button {
                          variant: ButtonVariant::Secondary,
                          size: ButtonSize::Xs,
                          class: "whitespace-nowrap shrink-0",
                          onclick: move |_| {
                            let _ = desktop::open_local_path_default(&local_p);
                          },
                          {locale.pick("外部 PDF 应用打开", "Open Externally")}
                        }
                      } else if cfg!(all(feature = "desktop", not(target_os = "ios"), not(target_os = "android"))) {
                        Button {
                          variant: ButtonVariant::Secondary,
                          size: ButtonSize::Xs,
                          class: "whitespace-nowrap shrink-0",
                          onclick: move |_| {
                            let data = pdf_raw_open.clone();
                            let name = pdf_name_open.clone();
                            spawn(async move {
                              let loc = state.map(|s| *s.locale.peek()).unwrap_or(Locale::ZhCn);
                              match download::save_exported_bytes(&name, "application/pdf", &data) {
                                Ok(saved) => {
                                  let _ = desktop::open_local_path_default(&saved);
                                  if let Some(st) = state {
                                    st.notify_with_reveal(
                                      BannerKind::Success,
                                      format!("{}{saved}", loc.pick("已保存并打开 PDF：", "Saved & opened PDF: ")),
                                      saved,
                                    );
                                  }
                                }
                                Err(err) => {
                                  if let Some(st) = state {
                                    st.notify(BannerKind::Error, err);
                                  }
                                }
                              }
                            });
                          },
                          {locale.pick("保存并外部打开", "Save & Open")}
                        }
                      }
                      Button {
                        variant: ButtonVariant::Outline,
                        size: ButtonSize::Xs,
                        class: "whitespace-nowrap shrink-0",
                        onclick: move |_| {
                          let data = raw_bytes.clone();
                          let name = download_name.clone();
                          spawn(async move {
                            let loc = state.map(|s| *s.locale.peek()).unwrap_or(Locale::ZhCn);
                            match download::save_exported_bytes(&name, "application/pdf", &data) {
                              Ok(saved) => {
                                if let Some(state) = state {
                                  state.notify_with_reveal(
                                    BannerKind::Success,
                                    format!("{}{saved}", loc.pick("已保存 PDF：", "Saved PDF: ")),
                                    saved,
                                  );
                                }
                              }
                              Err(err) => {
                                if let Some(state) = state {
                                  state.notify(BannerKind::Error, err);
                                }
                              }
                            }
                          });
                        },
                        {locale.pick("下载 PDF", "Download PDF")}
                      }
                    }
                  }
                  iframe {
                    src: "{data_uri}",
                    title: "{path}",
                    class: "min-h-[64vh] w-full flex-1 rounded-md border border-border bg-background",
                  }
                }
              }
            }
            FilePreviewPayload::Spreadsheet {
              parsed,
              bytes,
              raw_bytes,
              ..
            } => rsx! {
              SpreadsheetPreview {
                path: path.clone(),
                parsed,
                bytes,
                raw_bytes,
              }
            },
            FilePreviewPayload::RichDoc {
              parsed,
              bytes,
              raw_bytes,
              ..
            } => rsx! {
              RichDocPreview {
                path: path.clone(),
                parsed,
                bytes,
                raw_bytes,
              }
            },
            FilePreviewPayload::Text(file) => {
              if edit_mode() && is_local {
                rsx! {
                  div { class: "flex h-full min-h-[55vh] flex-col gap-2",
                    div { class: "flex items-center justify-between text-[11px] text-muted-foreground",
                      span {
                        {locale.pick(
                          "本地轻量编辑器（保存时使用乐观锁校验磁盘版本，按 ⌘S 立即原子写入）",
                          "Lightweight local editor (optimistic version lock + atomic save; press ⌘S to save)",
                        )}
                      }
                      span { class: "dsh-mono", "{edit_draft.read().len()} B" }
                    }
                    textarea {
                      class: "min-h-[52vh] w-full flex-1 resize-none rounded-md border border-border bg-background p-3 dsh-mono text-xs leading-relaxed text-foreground outline-none focus:ring-2 focus:ring-primary/40",
                      spellcheck: "false",
                      value: "{edit_draft}",
                      oninput: move |evt| {
                        edit_draft.set(evt.value());
                        edit_dirty.set(true);
                      },
                      onkeydown: move |evt: KeyboardEvent| {
                        let primary = evt.modifiers().meta() || evt.modifiers().ctrl();
                        if primary
                          && matches!(&evt.key(), Key::Character(c) if c.eq_ignore_ascii_case("s"))
                        {
                          evt.prevent_default();
                          if *edit_dirty.peek()
                            && !*saving.peek()
                            && let Some(root) = local_root_save_key.clone()
                          {
                            save_local_edit(root, path_save_key.clone());
                          }
                        }
                      },
                    }
                  }
                }
              } else {
              let next_offset = file.offset.saturating_add(file.lines);
              let syntax_lang = SyntaxLang::from_path(&path);
              let csv_meta = delimited_table_kind(&path);
              let is_markdown = is_markdown_path(&path);
              let is_html = is_html_path(&path);
              let parsed_json = if is_json_path(&path) {
                serde_json::from_str::<serde_json::Value>(&file.text).ok()
              } else {
                None
              };
              let has_structured_view =
                csv_meta.is_some() || parsed_json.is_some() || is_markdown || is_html;
              let supports_split = allow_drag_split && (is_markdown || is_html);
              let structured_label = if let Some((_, lbl)) = csv_meta {
                format!("{lbl} {}", locale.pick("表格", "Table"))
              } else if parsed_json.is_some() {
                locale.pick("JSON 树", "JSON Tree").to_string()
              } else if is_html {
                locale.pick("HTML 预览", "HTML Preview").to_string()
              } else {
                locale.pick("Markdown 预览", "Markdown Preview").to_string()
              };
              let active_mode = if !has_structured_view {
                TextPreviewMode::Source
              } else if !supports_split && text_mode() == TextPreviewMode::Split {
                TextPreviewMode::Structured
              } else {
                text_mode()
              };
              let lang_badge = if is_markdown && syntax_lang == SyntaxLang::Plain {
                "markdown"
              } else {
                syntax_lang.label()
              };
              let md_toc = if is_markdown {
                extract_markdown_toc(&parse_markdown(&file.text))
              } else {
                Vec::new()
              };
              let has_toc = md_toc.len() >= 2;

              rsx! {
                div { class: "space-y-2.5",
                  div { class: "flex flex-wrap items-center justify-between gap-2 text-[11px] text-muted-foreground",
                    div { class: "flex items-center gap-2",
                      Badge { variant: BadgeVariant::Secondary, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                        "{lang_badge}"
                      }
                      span {
                        if is_en {
                          "Loaded {file.lines} lines"
                        } else {
                          "已加载 {file.lines} 行"
                        }
                      }
                    }
                    div { class: "flex flex-wrap items-center gap-1.5",
                      if has_structured_view {
                        Button {
                          variant: if active_mode == TextPreviewMode::Structured { ButtonVariant::Soft } else { ButtonVariant::Ghost },
                          size: ButtonSize::Xs,
                          class: "whitespace-nowrap shrink-0",
                          onclick: move |_| text_mode.set(TextPreviewMode::Structured),
                          "{structured_label}"
                        }
                        if supports_split {
                          Button {
                            variant: if active_mode == TextPreviewMode::Split { ButtonVariant::Soft } else { ButtonVariant::Ghost },
                            size: ButtonSize::Xs,
                            class: "whitespace-nowrap shrink-0",
                            onclick: move |_| text_mode.set(TextPreviewMode::Split),
                            {locale.pick("分屏", "Split")}
                          }
                        }
                        Button {
                          variant: if active_mode == TextPreviewMode::Source { ButtonVariant::Soft } else { ButtonVariant::Ghost },
                          size: ButtonSize::Xs,
                          class: "whitespace-nowrap shrink-0",
                          onclick: move |_| text_mode.set(TextPreviewMode::Source),
                          {locale.pick("高亮源码", "Source")}
                        }
                      }
                      if has_toc && active_mode != TextPreviewMode::Source {
                        Button {
                          variant: if show_toc() { ButtonVariant::Soft } else { ButtonVariant::Ghost },
                          size: ButtonSize::Xs,
                          class: "whitespace-nowrap shrink-0",
                          onclick: move |_| show_toc.set(!show_toc()),
                          if is_en {
                            "TOC ({md_toc.len()})"
                          } else {
                            "目录 ({md_toc.len()})"
                          }
                        }
                      }
                      if !file.eof {
                        Button {
                          variant: ButtonVariant::Outline,
                          size: ButtonSize::Xs,
                          class: "whitespace-nowrap shrink-0",
                          loading: loading_more(),
                          onclick: move |_| {
                            let sid = sid_more.clone();
                            let p = path_more.clone();
                            let lroot = local_root_more1.clone();
                            loading_more.set(true);
                            spawn(async move {
                              let page_opt = if let Some(root) = lroot {
                                #[cfg(not(target_arch = "wasm32"))]
                                {
                                  let (tx, rx) = tokio::sync::oneshot::channel();
                                  let _ = std::thread::Builder::new()
                                    .name("dsh-local-more".to_string())
                                    .spawn(move || {
                                      let _ = tx.send(read_local_file_text(
                                        &root,
                                        &p,
                                        Some(next_offset),
                                        Some(FILE_PAGE_LINES),
                                      ));
                                    });
                                  rx.await.ok().and_then(Result::ok)
                                }
                                #[cfg(target_arch = "wasm32")]
                                {
                                  read_local_file_text(
                                    &root,
                                    &p,
                                    Some(next_offset),
                                    Some(FILE_PAGE_LINES),
                                  )
                                  .ok()
                                }
                              } else if let Some(client) = state.and_then(|s| s.client.peek().clone()) {
                                client
                                  .read_workspace_file(
                                    sid,
                                    p,
                                    WorkspaceFileRange {
                                      offset: Some(next_offset),
                                      limit: Some(FILE_PAGE_LINES),
                                    },
                                  )
                                  .await
                                  .ok()
                              } else {
                                None
                              };
                              if let Some(page) = page_opt
                                && let Some(FilePreviewPayload::Text(prev)) = payload.write().as_mut()
                              {
                                if !prev.text.is_empty() && !prev.text.ends_with('\n') && !page.text.is_empty() {
                                  prev.text.push('\n');
                                }
                                prev.text.push_str(&page.text);
                                prev.lines = prev.lines.saturating_add(page.lines);
                                prev.eof = page.eof;
                                prev.version = page.version;
                              }
                              loading_more.set(false);
                            });
                          },
                          {locale.pick("加载更多", "Load More")}
                        }
                      }
                    }
                  }

                  if has_toc && show_toc() && active_mode != TextPreviewMode::Source {
                    div { class: "rounded-md border border-border bg-card/80 px-3 py-2",
                      div { class: "mb-1.5 text-[11px] font-semibold text-muted-foreground",
                        {locale.pick("文档大纲", "Table of Contents")}
                      }
                      div { class: "flex flex-wrap gap-x-3 gap-y-1 text-xs",
                        for item in md_toc.iter() {
                          {
                            let level_cls = match item.level {
                              1 => "font-semibold text-foreground hover:text-primary",
                              2 => "text-foreground/90 hover:text-primary",
                              _ => "text-muted-foreground hover:text-primary text-[11px]",
                            };
                            let prefix = match item.level {
                              1 => "",
                              2 => "• ",
                              _ => "◦ ",
                            };
                            rsx! {
                              a {
                                key: "{item.id}",
                                href: "#{item.id}",
                                class: "truncate max-w-[260px] transition-colors {level_cls}",
                                "{prefix}{item.text}"
                              }
                            }
                          }
                        }
                      }
                    }
                  }

                  match active_mode {
                    TextPreviewMode::Structured => {
                      if let Some((delim, lbl)) = csv_meta {
                        rsx! {
                          CsvTablePreview {
                            content: file.text.clone(),
                            delimiter: delim,
                            kind_label: lbl.to_string(),
                          }
                        }
                      } else if let Some(val) = parsed_json {
                        rsx! { JsonTreePreview { value: val } }
                      } else if is_html {
                        rsx! {
                          HtmlSandboxPreview {
                            path: path.clone(),
                            content: file.text.clone(),
                            truncated_eof: !file.eof,
                            interactive: html_interactive(),
                            on_toggle_interactive: move |next: bool| html_interactive.set(next),
                          }
                        }
                      } else {
                        rsx! {
                          div { class: "rounded-md border border-border bg-background p-4",
                            MarkdownView {
                              content: file.text.clone(),
                              session_id: Some(session_id.clone()),
                              base_path: Some(path.clone()),
                              on_navigate_relative: on_navigate_file,
                            }
                          }
                        }
                      }
                    }
                    TextPreviewMode::Split => rsx! {
                      div { class: "grid grid-cols-1 gap-3 xl:grid-cols-2",
                        div { class: "min-w-0 overflow-x-auto rounded-md border border-border bg-background p-3",
                          HighlightedCodeView {
                            lang: syntax_lang,
                            code: file.text.clone(),
                            show_line_numbers: true,
                          }
                        }
                        if is_html {
                          div { class: "min-w-0",
                            HtmlSandboxPreview {
                              path: path.clone(),
                              content: file.text.clone(),
                              truncated_eof: !file.eof,
                              interactive: html_interactive(),
                              on_toggle_interactive: move |next: bool| html_interactive.set(next),
                            }
                          }
                        } else {
                          div { class: "min-w-0 rounded-md border border-border bg-background p-4",
                            MarkdownView {
                              content: file.text.clone(),
                              session_id: Some(session_id.clone()),
                              base_path: Some(path.clone()),
                              on_navigate_relative: on_navigate_file,
                            }
                          }
                        }
                      }
                    },
                    TextPreviewMode::Source => rsx! {
                      div { class: "overflow-x-auto rounded-md border border-border bg-background p-3",
                        HighlightedCodeView {
                          lang: syntax_lang,
                          code: file.text.clone(),
                          show_line_numbers: true,
                        }
                      }
                    },
                  }

                  if !file.eof {
                    div { class: "pt-1",
                      Separator {}
                      div { class: "pt-2.5 flex justify-center",
                        Button {
                          variant: ButtonVariant::Outline,
                          size: ButtonSize::Xs,
                          loading: loading_more(),
                          onclick: move |_| {
                            let sid = session_id.clone();
                            let p = path.clone();
                            let lroot = local_root_more2.clone();
                            loading_more.set(true);
                            spawn(async move {
                              let page_opt = if let Some(root) = lroot {
                                #[cfg(not(target_arch = "wasm32"))]
                                {
                                  let (tx, rx) = tokio::sync::oneshot::channel();
                                  let _ = std::thread::Builder::new()
                                    .name("dsh-local-more-code".to_string())
                                    .spawn(move || {
                                      let _ = tx.send(read_local_file_text(
                                        &root,
                                        &p,
                                        Some(next_offset),
                                        Some(FILE_PAGE_LINES),
                                      ));
                                    });
                                  rx.await.ok().and_then(Result::ok)
                                }
                                #[cfg(target_arch = "wasm32")]
                                {
                                  read_local_file_text(
                                    &root,
                                    &p,
                                    Some(next_offset),
                                    Some(FILE_PAGE_LINES),
                                  )
                                  .ok()
                                }
                              } else if let Some(client) = state.and_then(|s| s.client.peek().clone()) {
                                client
                                  .read_workspace_file(
                                    sid,
                                    p,
                                    WorkspaceFileRange {
                                      offset: Some(next_offset),
                                      limit: Some(FILE_PAGE_LINES),
                                    },
                                  )
                                  .await
                                  .ok()
                              } else {
                                None
                              };
                              if let Some(page) = page_opt
                                && let Some(FilePreviewPayload::Text(prev)) = payload.write().as_mut()
                              {
                                if !prev.text.is_empty() && !prev.text.ends_with('\n') && !page.text.is_empty() {
                                  prev.text.push('\n');
                                }
                                prev.text.push_str(&page.text);
                                prev.lines = prev.lines.saturating_add(page.lines);
                                prev.eof = page.eof;
                                prev.version = page.version;
                              }
                              loading_more.set(false);
                            });
                          },
                          if is_en {
                            "Load more lines (from line {next_offset})"
                          } else {
                            "加载更多行（从第 {next_offset} 行继续）"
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

/// Dual-mode sandboxed HTML preview: safe static sanitized mode (`sandbox=""`) by default,
/// with an explicit opt-in interactive toggle (`sandbox="allow-scripts"`, strictly omitting
/// `allow-same-origin`) plus original HTML file download.
#[component]
pub fn HtmlSandboxPreview(
  path: String,
  content: String,
  #[props(default = false)] truncated_eof: bool,
  #[props(default = false)] interactive: bool,
  #[props(default)] on_toggle_interactive: Option<EventHandler<bool>>,
) -> Element {
  let state = try_use_context::<AppState>();
  let locale = state.map(|s| (s.locale)()).unwrap_or(Locale::ZhCn);
  let is_en = locale == Locale::EnUs;

  if content.len() > MAX_HTML_PREVIEW_BYTES {
    return rsx! {
      Alert { variant: AlertVariant::Warning, style: AlertStyle::Soft, class: "p-3",
        AlertDescription { class: "text-xs",
          {locale.pick(
            "HTML 文件超过 2 MiB 安全沙箱渲染上限，请切换至高亮源码或下载原文件查看。",
            "HTML document exceeds the 2 MiB safe sandbox preview limit. Switch to Source view or download the file.",
          )}
        }
      }
    };
  }

  let sanitized = if interactive {
    None
  } else {
    Some(sanitize_html_for_safe_preview(&content))
  };
  let sandbox_attr = html_iframe_sandbox_attr(interactive);
  let srcdoc_html = match sanitized.as_ref() {
    Some(clean) => clean.html.clone(),
    None => content.clone(),
  };
  let stripped_summary = sanitized.as_ref().and_then(|s| {
    if s.total_stripped() == 0 {
      None
    } else if is_en {
      Some(format!(
        "Blocked {} script/embed · {} event · {} URL",
        s.stripped_scripts, s.stripped_events, s.stripped_urls
      ))
    } else {
      Some(format!(
        "已剥离 {} 脚本/嵌入 · {} 内联事件 · {} 危险链接",
        s.stripped_scripts, s.stripped_events, s.stripped_urls
      ))
    }
  });
  let dl_name = file_basename(&path);
  let raw_for_download = content.clone();

  rsx! {
    div { class: "flex flex-col gap-2",
      div { class: "flex flex-wrap items-center justify-between gap-2 rounded-md border border-border bg-card/70 px-2.5 py-1.5 text-[11px]",
        div { class: "flex flex-wrap items-center gap-1.5 min-w-0",
          if interactive {
            Badge { variant: BadgeVariant::Warning, style: BadgeStyle::Soft, size: BadgeSize::Xs,
              {locale.pick(
                "交互沙箱 (allow-scripts · 禁用同源)",
                "Interactive sandbox (allow-scripts · no same-origin)",
              )}
            }
          } else {
            Badge { variant: BadgeVariant::Secondary, style: BadgeStyle::Soft, size: BadgeSize::Xs,
              {locale.pick(
                "安全静态沙箱 (已剥离脚本与事件)",
                "Safe static sandbox (scripts & events stripped)",
              )}
            }
          }
          if let Some(summary) = stripped_summary {
            span { class: "text-muted-foreground", "{summary}" }
          }
          if truncated_eof {
            Badge { variant: BadgeVariant::Outline, style: BadgeStyle::Outline, size: BadgeSize::Xs,
              {locale.pick("仅展示已加载行", "Partial lines loaded")}
            }
          }
        }
        div { class: "flex flex-wrap items-center gap-1.5 shrink-0",
          if let Some(handler) = on_toggle_interactive {
            Button {
              variant: if interactive { ButtonVariant::Soft } else { ButtonVariant::Outline },
              size: ButtonSize::Xs,
              class: "whitespace-nowrap shrink-0",
              title: locale.pick(
                "交互模式仅允许脚本运行，且始终隔离宿主同源凭证",
                "Interactive mode allows scripts only while keeping host origin and credentials isolated",
              ),
              onclick: move |_| handler.call(!interactive),
              if interactive {
                {locale.pick("切回安全静态", "Back to Safe Static")}
              } else {
                {locale.pick("交互预览", "Interactive Preview")}
              }
            }
          }
          Button {
            variant: ButtonVariant::Outline,
            size: ButtonSize::Xs,
            class: "whitespace-nowrap shrink-0",
            onclick: move |_| {
              let data = raw_for_download.as_bytes().to_vec();
              let name = dl_name.clone();
              spawn(async move {
                let loc = state.map(|s| *s.locale.peek()).unwrap_or(Locale::ZhCn);
                match download::save_exported_bytes(&name, "text/html;charset=utf-8", &data) {
                  Ok(saved) => {
                    if let Some(st) = state {
                      st.notify_with_reveal(
                        BannerKind::Success,
                        format!("{}{saved}", loc.pick("已保存 HTML：", "Saved HTML: ")),
                        saved,
                      );
                    }
                  }
                  Err(err) => {
                    if let Some(st) = state {
                      st.notify(BannerKind::Error, err);
                    }
                  }
                }
              });
            },
            {locale.pick("下载 HTML", "Download HTML")}
          }
        }
      }
      iframe {
        "sandbox": "{sandbox_attr}",
        srcdoc: "{srcdoc_html}",
        "referrerpolicy": "no-referrer",
        title: "{path}",
        class: "min-h-[62vh] w-full rounded-md border border-border bg-white",
      }
    }
  }
}

/// Pure-Rust preview renderer for `.docx`, `.pptx`, and `.epub` documents.
#[component]
pub fn RichDocPreview(
  path: String,
  parsed: ParsedRichDoc,
  bytes: usize,
  raw_bytes: Vec<u8>,
) -> Element {
  let state = try_use_context::<AppState>();
  let locale = state.map(|s| (s.locale)()).unwrap_or(Locale::ZhCn);
  let is_en = locale == Locale::EnUs;
  let kind = parsed.kind();
  let dl_name = file_basename(&path);

  let download_btn = rsx! {
    Button {
      variant: ButtonVariant::Outline,
      size: ButtonSize::Xs,
      class: "whitespace-nowrap shrink-0",
      onclick: move |_| {
        let data = raw_bytes.clone();
        let name = dl_name.clone();
        let mime = kind.mime_type();
        spawn(async move {
          let loc = state.map(|s| *s.locale.peek()).unwrap_or(Locale::ZhCn);
          match download::save_exported_bytes(&name, mime, &data) {
            Ok(saved) => {
              if let Some(st) = state {
                st.notify_with_reveal(
                  BannerKind::Success,
                  format!("{}{saved}", loc.pick("已保存文件：", "Saved file: ")),
                  saved,
                );
              }
            }
            Err(err) => {
              if let Some(st) = state {
                st.notify(BannerKind::Error, err);
              }
            }
          }
        });
      },
      {locale.pick("下载原文件", "Download Original")}
    }
  };

  match parsed {
    ParsedRichDoc::Docx(docx) => rsx! {
      DocxReadingView { docx, bytes, is_en, locale, download_btn }
    },
    ParsedRichDoc::Pptx(pptx) => rsx! {
      PptxSlideDeckView { pptx, bytes, is_en, locale, download_btn }
    },
    ParsedRichDoc::Epub(epub) => rsx! {
      EpubReaderView { path, epub, bytes, is_en, locale, download_btn }
    },
  }
}

#[component]
fn DocxReadingView(
  docx: ParsedDocx,
  bytes: usize,
  is_en: bool,
  locale: Locale,
  download_btn: Element,
) -> Element {
  rsx! {
    div { class: "space-y-3",
      div { class: "flex flex-wrap items-center justify-between gap-2 rounded-md border border-border bg-card/70 px-3 py-1.5 text-[11px] text-muted-foreground",
        div { class: "flex flex-wrap items-center gap-1.5",
          Badge { variant: BadgeVariant::Secondary, style: BadgeStyle::Soft, size: BadgeSize::Xs, "DOCX" }
          if let Some(title) = docx.title.as_deref() {
            span { class: "font-medium text-foreground", "{title}" }
          }
          if let Some(author) = docx.author.as_deref() {
            span { "· {author}" }
          }
          span {
            if is_en {
              "· {docx.blocks.len()} blocks · {format_bytes(bytes as u64)}"
            } else {
              "· {docx.blocks.len()} 个内容块 · {format_bytes(bytes as u64)}"
            }
          }
        }
        {download_btn}
      }
      if docx.truncated {
        div { class: "rounded-md border border-amber-500/30 bg-amber-500/10 px-2.5 py-1.5 text-[11px] text-amber-700 dark:text-amber-300",
          {locale.pick("文档较长，已截断至前 1200 个内容块展示。", "Long document truncated to the first 1,200 blocks.")}
        }
      }
      div { class: "mx-auto max-w-4xl space-y-2.5 rounded-md border border-border bg-background p-5 text-sm leading-relaxed text-foreground",
        if docx.blocks.is_empty() {
          p { class: "text-xs text-muted-foreground",
            {locale.pick("该 Word 文档不包含可提取的文本内容。", "No extractable text blocks found in this DOCX file.")}
          }
        }
        for (idx, block) in docx.blocks.iter().enumerate() {
          match block {
            DocxBlock::Heading { level, text } => {
              let cls = match level {
                1 => "text-lg font-bold tracking-tight pt-2 border-b border-border/60 pb-1",
                2 => "text-base font-semibold tracking-tight pt-1.5",
                3 => "text-sm font-semibold pt-1",
                _ => "text-xs font-semibold uppercase tracking-wide text-muted-foreground pt-1",
              };
              rsx! { div { key: "{idx}", class: "{cls}", "{text}" } }
            }
            DocxBlock::Paragraph(text) => rsx! {
              p { key: "{idx}", class: "whitespace-pre-wrap break-words", "{text}" }
            },
            DocxBlock::ListItem { level, text } => {
              let pad = match level {
                0 => "pl-3",
                1 => "pl-6",
                2 => "pl-9",
                _ => "pl-12",
              };
              rsx! {
                div { key: "{idx}", class: "flex items-start gap-2 {pad}",
                  span { class: "text-muted-foreground select-none", "•" }
                  span { class: "whitespace-pre-wrap break-words", "{text}" }
                }
              }
            }
            DocxBlock::Table { rows } => rsx! {
              div { key: "{idx}", class: "my-2 overflow-x-auto rounded-md border border-border",
                table { class: "w-full border-collapse text-xs",
                  tbody {
                    for (ri, row) in rows.iter().enumerate() {
                      tr {
                        key: "{ri}",
                        class: if ri == 0 {
                          "bg-muted/60 font-semibold text-foreground"
                        } else {
                          "border-t border-border/60 even:bg-muted/20"
                        },
                        for (ci, cell) in row.iter().enumerate() {
                          td {
                            key: "{ci}",
                            class: "border-r last:border-r-0 border-border/60 px-2.5 py-1.5 align-top whitespace-pre-wrap break-words",
                            "{cell}"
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
  }
}

#[component]
fn PptxSlideDeckView(
  pptx: ParsedPptx,
  bytes: usize,
  is_en: bool,
  locale: Locale,
  download_btn: Element,
) -> Element {
  let mut show_notes = use_signal(|| true);
  rsx! {
    div { class: "space-y-3",
      div { class: "flex flex-wrap items-center justify-between gap-2 rounded-md border border-border bg-card/70 px-3 py-1.5 text-[11px] text-muted-foreground",
        div { class: "flex flex-wrap items-center gap-1.5",
          Badge { variant: BadgeVariant::Secondary, style: BadgeStyle::Soft, size: BadgeSize::Xs, "PPTX" }
          if let Some(title) = pptx.title.as_deref() {
            span { class: "font-medium text-foreground", "{title}" }
          }
          span {
            if is_en {
              "· {pptx.slides.len()} slide(s) · {format_bytes(bytes as u64)}"
            } else {
              "· 共 {pptx.slides.len()} 页幻灯片 · {format_bytes(bytes as u64)}"
            }
          }
        }
        div { class: "flex items-center gap-1.5",
          Button {
            variant: if show_notes() { ButtonVariant::Soft } else { ButtonVariant::Ghost },
            size: ButtonSize::Xs,
            class: "whitespace-nowrap shrink-0",
            onclick: move |_| show_notes.set(!show_notes()),
            {locale.pick("演讲者备注", "Speaker Notes")}
          }
          {download_btn}
        }
      }
      if pptx.truncated {
        div { class: "rounded-md border border-amber-500/30 bg-amber-500/10 px-2.5 py-1.5 text-[11px] text-amber-700 dark:text-amber-300",
          {locale.pick("幻灯片数量超过上限，仅展示前 200 页。", "Presentation truncated to the first 200 slides.")}
        }
      }
      div { class: "mx-auto max-w-4xl space-y-3",
        for slide in pptx.slides.iter() {
          div {
            key: "{slide.number}",
            class: "rounded-lg border border-border bg-background p-4 shadow-xs space-y-2.5",
            div { class: "flex items-center justify-between gap-2 border-b border-border/60 pb-2",
              div { class: "font-semibold text-sm text-foreground",
                if let Some(t) = slide.title.as_deref() {
                  "{t}"
                } else if is_en {
                  "Slide {slide.number}"
                } else {
                  "第 {slide.number} 页"
                }
              }
              Badge { variant: BadgeVariant::Outline, style: BadgeStyle::Outline, size: BadgeSize::Xs,
                "#{slide.number}"
              }
            }
            if slide.paragraphs.is_empty() {
              p { class: "text-xs italic text-muted-foreground",
                {locale.pick("（本页无额外正文文本）", "(No body text on this slide)")}
              }
            } else {
              ul { class: "space-y-1.5 pl-4 list-disc text-xs leading-relaxed text-foreground",
                for (pi, line) in slide.paragraphs.iter().enumerate() {
                  li { key: "{pi}", class: "whitespace-pre-wrap break-words", "{line}" }
                }
              }
            }
            if show_notes()
              && let Some(notes) = slide.notes.as_deref()
            {
              div { class: "rounded-md border border-border/70 bg-muted/35 px-3 py-2 text-[11px] text-muted-foreground space-y-1",
                div { class: "font-semibold text-foreground/80",
                  {locale.pick("演讲者备注", "Speaker Notes")}
                }
                p { class: "whitespace-pre-wrap break-words", "{notes}" }
              }
            }
          }
        }
      }
    }
  }
}

#[component]
fn EpubReaderView(
  path: String,
  epub: ParsedEpub,
  bytes: usize,
  is_en: bool,
  locale: Locale,
  download_btn: Element,
) -> Element {
  let mut active_chapter = use_signal(|| 0usize);
  let mut toc_open = use_signal(|| true);
  let path_reset = path.clone();
  use_effect(use_reactive(&path_reset, move |_| {
    active_chapter.set(0);
  }));

  let total = epub.chapters.len();
  let idx = active_chapter().min(total.saturating_sub(1));
  let chapter = epub.chapters.get(idx);

  rsx! {
    div { class: "flex h-full min-h-[62vh] flex-col gap-2.5",
      div { class: "flex flex-wrap items-center justify-between gap-2 rounded-md border border-border bg-card/70 px-3 py-1.5 text-[11px] text-muted-foreground",
        div { class: "flex flex-wrap items-center gap-1.5 min-w-0",
          Badge { variant: BadgeVariant::Secondary, style: BadgeStyle::Soft, size: BadgeSize::Xs, "EPUB" }
          span { class: "font-medium text-foreground truncate max-w-[260px]", "{epub.title}" }
          if let Some(author) = epub.author.as_deref() {
            span { "· {author}" }
          }
          if let Some(lang) = epub.language.as_deref() {
            Badge { variant: BadgeVariant::Outline, style: BadgeStyle::Outline, size: BadgeSize::Xs, "{lang}" }
          }
          span {
            if is_en {
              "· {total} chapter(s) · {format_bytes(bytes as u64)}"
            } else {
              "· {total} 章 · {format_bytes(bytes as u64)}"
            }
          }
        }
        div { class: "flex flex-wrap items-center gap-1.5 shrink-0",
          Button {
            variant: if toc_open() { ButtonVariant::Soft } else { ButtonVariant::Ghost },
            size: ButtonSize::Xs,
            class: "whitespace-nowrap shrink-0",
            onclick: move |_| toc_open.set(!toc_open()),
            {locale.pick("章节目录", "Chapters")}
          }
          Button {
            variant: ButtonVariant::Outline,
            size: ButtonSize::Xs,
            class: "whitespace-nowrap shrink-0",
            disabled: idx == 0,
            onclick: move |_| active_chapter.set(idx.saturating_sub(1)),
            {locale.pick("上一章", "Prev")}
          }
          Button {
            variant: ButtonVariant::Outline,
            size: ButtonSize::Xs,
            class: "whitespace-nowrap shrink-0",
            disabled: idx + 1 >= total,
            onclick: move |_| active_chapter.set((idx + 1).min(total.saturating_sub(1))),
            {locale.pick("下一章", "Next")}
          }
          {download_btn}
        }
      }

      if epub.truncated {
        div { class: "rounded-md border border-amber-500/30 bg-amber-500/10 px-2.5 py-1.5 text-[11px] text-amber-700 dark:text-amber-300",
          {locale.pick("电子书章节较多，已载入前 120 章。", "Book truncated to the first 120 spine chapters.")}
        }
      }

      div { class: "flex min-h-[58vh] flex-1 flex-col gap-2.5 md:flex-row",
        if toc_open() {
          div { class: "w-full md:w-56 shrink-0 max-h-[62vh] overflow-y-auto rounded-md border border-border bg-card/60 p-2 space-y-1",
            div { class: "px-1.5 py-1 text-[11px] font-semibold text-muted-foreground",
              {locale.pick("章节目录", "Chapters")}
            }
            for (ci, ch) in epub.chapters.iter().enumerate() {
              button {
                key: "{ci}-{ch.id}",
                r#type: "button",
                class: if ci == idx {
                  "block w-full truncate rounded bg-primary/15 px-2 py-1.5 text-left text-xs font-medium text-primary"
                } else {
                  "block w-full truncate rounded px-2 py-1.5 text-left text-xs text-foreground/85 hover:bg-accent"
                },
                title: "{ch.title}",
                onclick: move |_| active_chapter.set(ci),
                "{ci + 1}. {ch.title}"
              }
            }
          }
        }
        div { class: "flex min-w-0 flex-1 flex-col gap-1.5",
          if let Some(ch) = chapter {
            div { class: "flex items-center justify-between text-[11px] text-muted-foreground px-1",
              span { class: "font-medium text-foreground truncate", "{ch.title}" }
              span { class: "dsh-mono shrink-0", "{idx + 1} / {total}" }
            }
            iframe {
              "sandbox": "",
              srcdoc: "{ch.sanitized_html}",
              "referrerpolicy": "no-referrer",
              title: "{ch.title}",
              class: "min-h-[56vh] w-full flex-1 rounded-md border border-border bg-white",
            }
          }
        }
      }
    }
  }
}

/// Multi-sheet pure-Rust spreadsheet preview (`.xlsx`/`.xlsm`/`.xls`/`.xlsb`/`.ods`)
/// reusing the CSV/TSV table aesthetic with Sheet switcher tabs and bounded rows/columns.
#[component]
pub fn SpreadsheetPreview(
  path: String,
  parsed: ParsedSpreadsheet,
  bytes: usize,
  raw_bytes: Vec<u8>,
) -> Element {
  let state = try_use_context::<AppState>();
  let locale = state.map(|s| (s.locale)()).unwrap_or(Locale::ZhCn);
  let is_en = locale == Locale::EnUs;

  let mut active_sheet = use_signal(|| 0usize);
  let path_reset = path.clone();
  use_effect(use_reactive(&path_reset, move |_| {
    active_sheet.set(0);
  }));

  let sheet_count = parsed.sheets.len();
  let selected_idx = active_sheet().min(sheet_count.saturating_sub(1));
  let active = parsed.sheets.get(selected_idx);
  let dl_name = file_basename(&path);

  rsx! {
    div { class: "space-y-2.5",
      div { class: "flex flex-wrap items-center justify-between gap-2 text-[11px] text-muted-foreground",
        div { class: "flex flex-wrap items-center gap-1.5",
          Badge { variant: BadgeVariant::Secondary, style: BadgeStyle::Soft, size: BadgeSize::Xs,
            "{parsed.kind_label}"
          }
          span {
            if is_en {
              "{sheet_count} sheet(s) · {format_bytes(bytes as u64)}"
            } else {
              "{sheet_count} 个工作表 · {format_bytes(bytes as u64)}"
            }
          }
          if let Some(sheet) = active {
            span {
              if is_en {
                "· {sheet.total_cols} cols · {sheet.total_rows} rows"
              } else {
                "· {sheet.total_cols} 列 · {sheet.total_rows} 行"
              }
            }
            if sheet.merged_count > 0 {
              Badge { variant: BadgeVariant::Outline, style: BadgeStyle::Outline, size: BadgeSize::Xs,
                if is_en {
                  "{sheet.merged_count} merged"
                } else {
                  "{sheet.merged_count} 处合并"
                }
              }
            }
          }
        }
        Button {
          variant: ButtonVariant::Outline,
          size: ButtonSize::Xs,
          class: "whitespace-nowrap shrink-0",
          onclick: move |_| {
            let data = raw_bytes.clone();
            let name = dl_name.clone();
            spawn(async move {
              let loc = state.map(|s| *s.locale.peek()).unwrap_or(Locale::ZhCn);
              match download::save_exported_bytes(&name, "application/octet-stream", &data) {
                Ok(saved) => {
                  if let Some(st) = state {
                    st.notify_with_reveal(
                      BannerKind::Success,
                      format!("{}{saved}", loc.pick("已保存电子表格：", "Saved spreadsheet: ")),
                      saved,
                    );
                  }
                }
                Err(err) => {
                  if let Some(st) = state {
                    st.notify(BannerKind::Error, err);
                  }
                }
              }
            });
          },
          {locale.pick("下载表格", "Download Spreadsheet")}
        }
      }

      if sheet_count > 0 {
        div { class: "flex flex-wrap items-center gap-1 border-b border-border pb-1.5",
          for (idx, sheet) in parsed.sheets.iter().enumerate() {
            Button {
              key: "{idx}-{sheet.name}",
              variant: if idx == selected_idx { ButtonVariant::Soft } else { ButtonVariant::Ghost },
              size: ButtonSize::Xs,
              class: "whitespace-nowrap shrink-0",
              onclick: move |_| active_sheet.set(idx),
              "{sheet.name}"
            }
          }
        }
      }

      if let Some(sheet) = active {
        if sheet.rows_truncated || sheet.cols_truncated {
          div { class: "rounded-md border border-amber-500/30 bg-amber-500/10 px-2.5 py-1.5 text-[11px] text-amber-700 dark:text-amber-300",
            if is_en {
              "Large worksheet truncated for responsive preview (showing {sheet.rows.len()}/{sheet.total_rows} rows, {sheet.col_headers.len()}/{sheet.total_cols} cols)."
            } else {
              "工作表较大已按边界截断展示（当前渲染 {sheet.rows.len()}/{sheet.total_rows} 行，{sheet.col_headers.len()}/{sheet.total_cols} 列）。"
            }
          }
        }
        if sheet.rows.is_empty() || sheet.col_headers.is_empty() {
          div { class: "rounded-md border border-border bg-muted/20 p-4 text-xs text-muted-foreground",
            {locale.pick("当前工作表为空。", "This worksheet is empty.")}
          }
        } else {
          div { class: "overflow-x-auto rounded-md border border-border bg-background",
            table { class: "w-full border-collapse text-xs",
              thead { class: "sticky top-0 bg-muted/70 text-foreground",
                tr {
                  th { class: "w-10 border-b border-r border-border px-2 py-1.5 text-right font-mono text-[10px] text-muted-foreground",
                    "#"
                  }
                  for (ci, header) in sheet.col_headers.iter().enumerate() {
                    th {
                      key: "{ci}",
                      class: "border-b border-border px-2.5 py-1.5 text-left font-mono font-semibold whitespace-nowrap",
                      "{header}"
                    }
                  }
                }
              }
              tbody {
                for (ri, row) in sheet.rows.iter().enumerate() {
                  tr { key: "{ri}", class: "border-t border-border/60 even:bg-muted/20 hover:bg-accent/40",
                    td { class: "border-r border-border/60 px-2 py-1 text-right font-mono text-[10px] text-muted-foreground",
                      "{ri + 1}"
                    }
                    for (ci, cell) in row.iter().enumerate() {
                      {
                        let merged_cls = if cell.is_merged {
                          "bg-primary/5 border-r border-border/40"
                        } else {
                          ""
                        };
                        rsx! {
                          td {
                            key: "{ci}",
                            class: "px-2.5 py-1 align-top whitespace-pre-wrap break-words max-w-[260px] {merged_cls}",
                            "{cell.text}"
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
      } else {
        div { class: "rounded-md border border-border bg-muted/20 p-4 text-xs text-muted-foreground",
          {locale.pick("工作簿不包含任何工作表。", "Workbook contains no worksheets.")}
        }
      }
    }
  }
}

/// Structured CSV / TSV table preview with bounded row count.
#[component]
pub fn CsvTablePreview(content: String, delimiter: char, kind_label: String) -> Element {
  let locale = try_use_context::<AppState>()
    .map(|s| (s.locale)())
    .unwrap_or(Locale::ZhCn);
  let parsed = parse_delimited_table(&content, delimiter, 300);
  if parsed.headers.is_empty() && parsed.rows.is_empty() {
    return rsx! {
      div { class: "rounded-md border border-border bg-muted/20 p-4 text-xs text-muted-foreground",
        if locale == Locale::EnUs {
          "This {kind_label} file is empty or has no valid rows."
        } else {
          "该 {kind_label} 文件为空或不包含有效行。"
        }
      }
    };
  }
  rsx! {
    div { class: "space-y-2",
      div { class: "flex items-center justify-between text-[11px] text-muted-foreground",
        span {
          if locale == Locale::EnUs {
            "{kind_label} · {parsed.headers.len()} cols · {parsed.total_rows} rows"
          } else {
            "{kind_label} · {parsed.headers.len()} 列 · 共 {parsed.total_rows} 行数据"
          }
        }
        if parsed.truncated {
          span { class: "text-amber-600 dark:text-amber-400",
            if locale == Locale::EnUs {
              "Truncated, showing first {parsed.rows.len()} rows"
            } else {
              "已截断，仅渲染前 {parsed.rows.len()} 行"
            }
          }
        }
      }
      div { class: "overflow-x-auto rounded-md border border-border bg-background",
        table { class: "w-full border-collapse text-xs",
          thead { class: "sticky top-0 bg-muted/70 text-foreground",
            tr {
              th { class: "w-10 border-b border-r border-border px-2 py-1.5 text-right font-mono text-[10px] text-muted-foreground",
                "#"
              }
              for (ci, header) in parsed.headers.iter().enumerate() {
                th {
                  key: "{ci}",
                  class: "border-b border-border px-2.5 py-1.5 text-left font-semibold whitespace-nowrap",
                  "{header}"
                }
              }
            }
          }
          tbody {
            for (ri, row) in parsed.rows.iter().enumerate() {
              tr { key: "{ri}", class: "border-t border-border/60 even:bg-muted/20 hover:bg-accent/40",
                td { class: "border-r border-border/60 px-2 py-1 text-right font-mono text-[10px] text-muted-foreground",
                  "{ri + 1}"
                }
                for (ci, cell) in row.iter().enumerate() {
                  td { key: "{ci}", class: "px-2.5 py-1 align-top whitespace-pre-wrap break-words max-w-[260px]",
                    "{cell}"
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

/// Interactive collapsible JSON tree viewer (defaults to expanding the top 2 levels).
#[component]
pub fn JsonTreePreview(value: serde_json::Value) -> Element {
  let locale = try_use_context::<AppState>()
    .map(|s| (s.locale)())
    .unwrap_or(Locale::ZhCn);
  let mut copied = use_signal(|| false);
  let pretty = serde_json::to_string_pretty(&value).unwrap_or_default();
  rsx! {
    div { class: "space-y-2",
      div { class: "flex items-center justify-between text-[11px] text-muted-foreground",
        span {
          {locale.pick(
            "可折叠 JSON 结构视图（点击对象或数组节点展开/收起）",
            "Collapsible JSON tree (click object or array nodes to expand/collapse)",
          )}
        }
        Button {
          variant: ButtonVariant::Ghost,
          size: ButtonSize::Xs,
          class: "whitespace-nowrap shrink-0",
          onclick: move |_| {
            let text = pretty.clone();
            spawn(async move {
              if clipboard::copy_text(text).await.is_ok() {
                copied.set(true);
              }
            });
          },
          {if copied() {
            locale.pick("✓ 已复制格式化 JSON", "✓ Copied formatted JSON")
          } else {
            locale.pick("复制格式化 JSON", "Copy Formatted JSON")
          }}
        }
      }
      div { class: "overflow-x-auto rounded-md border border-border bg-background p-3 dsh-mono text-xs leading-relaxed",
        JsonTreeNode { key_name: None, value, depth: 0 }
      }
    }
  }
}

#[component]
fn JsonTreeNode(key_name: Option<String>, value: serde_json::Value, depth: usize) -> Element {
  let mut expanded = use_signal(move || depth < 2);
  let indent_cls = if depth > 0 { "pl-4 border-l border-border/60" } else { "" };

  match value {
    serde_json::Value::Object(map) => {
      let count = map.len();
      let is_open = expanded();
      rsx! {
        div { class: "{indent_cls}",
          button {
            r#type: "button",
            class: "inline-flex items-center gap-1 rounded px-1 py-0.5 text-left hover:bg-accent/60",
            onclick: move |_| expanded.set(!is_open),
            span { class: "w-3 text-[10px] text-muted-foreground",
              if is_open { "▾" } else { "▸" }
            }
            if let Some(k) = key_name.as_deref() {
              span { class: "text-blue-600 dark:text-blue-400", "\"{k}\"" }
              span { class: "text-muted-foreground", ":" }
            }
            span { class: "text-muted-foreground",
              if is_open { "{{" } else { "{{ {count} keys }}" }
            }
          }
          if is_open {
            div { class: "space-y-0.5",
              for (k, v) in map.into_iter() {
                JsonTreeNode { key: "{k}", key_name: Some(k), value: v, depth: depth + 1 }
              }
            }
            div { class: "pl-4 text-muted-foreground", "}}" }
          }
        }
      }
    }
    serde_json::Value::Array(items) => {
      let count = items.len();
      let is_open = expanded();
      rsx! {
        div { class: "{indent_cls}",
          button {
            r#type: "button",
            class: "inline-flex items-center gap-1 rounded px-1 py-0.5 text-left hover:bg-accent/60",
            onclick: move |_| expanded.set(!is_open),
            span { class: "w-3 text-[10px] text-muted-foreground",
              if is_open { "▾" } else { "▸" }
            }
            if let Some(k) = key_name.as_deref() {
              span { class: "text-blue-600 dark:text-blue-400", "\"{k}\"" }
              span { class: "text-muted-foreground", ":" }
            }
            span { class: "text-muted-foreground",
              if is_open { "[" } else { "[ {count} items ]" }
            }
          }
          if is_open {
            div { class: "space-y-0.5",
              for (idx, item) in items.into_iter().enumerate() {
                JsonTreeNode { key: "{idx}", key_name: None, value: item, depth: depth + 1 }
              }
            }
            div { class: "pl-4 text-muted-foreground", "]" }
          }
        }
      }
    }
    primitive => {
      let (val_cls, rendered) = match primitive {
        serde_json::Value::String(s) => (
          "text-emerald-600 dark:text-emerald-400",
          serde_json::to_string(&s).unwrap_or(s),
        ),
        serde_json::Value::Number(n) => ("text-amber-600 dark:text-amber-300", n.to_string()),
        serde_json::Value::Bool(b) => ("text-purple-600 dark:text-purple-400 font-medium", b.to_string()),
        serde_json::Value::Null => ("text-purple-600 dark:text-purple-400 italic", "null".to_string()),
        serde_json::Value::Object(_) | serde_json::Value::Array(_) => ("", String::new()),
      };
      rsx! {
        div { class: "flex items-start gap-1 py-0.5 {indent_cls}",
          span { class: "w-3 shrink-0" }
          if let Some(k) = key_name.as_deref() {
            span { class: "shrink-0 text-blue-600 dark:text-blue-400", "\"{k}\"" }
            span { class: "shrink-0 text-muted-foreground", ":" }
          }
          span { class: "break-all {val_cls}", "{rendered}" }
        }
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn detects_markdown_including_extensionless_docs() {
    assert!(is_markdown_path("README"));
    assert!(is_markdown_path("repo/README"));
    assert!(is_markdown_path("docs/CHANGELOG"));
    assert!(is_markdown_path("LICENSE"));
    assert!(is_markdown_path("docs/guide.md"));
    assert!(is_markdown_path("docs/spec.markdown"));
    assert!(is_markdown_path("pages/intro.mdx"));
    assert!(!is_markdown_path("src/main.rs"));
    assert!(!is_markdown_path("README.txt"));
  }
}
