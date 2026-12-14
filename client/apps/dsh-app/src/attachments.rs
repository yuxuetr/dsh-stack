//! Multi-file / image attachment upload queue state machine with validation,
//! bounded RFC 2397 image thumbnail generation, retry retention, and zero `eval`.

use std::collections::HashSet;

/// Single-file safety ceiling (20 MiB) to protect WebView / WASM memory.
pub const MAX_ATTACHMENT_BYTES: usize = 20 * 1024 * 1024;

/// Maximum image size eligible for inline base64 thumbnail preview (2 MiB).
pub const MAX_THUMBNAIL_BYTES: usize = 2 * 1024 * 1024;

/// Maximum concurrent queued/uploaded attachments per composer message.
pub const MAX_PENDING_ATTACHMENTS: usize = 12;

/// Normalized attachment classification for upload endpoint routing and preview.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachmentKind {
  Image { mime: &'static str },
  File,
}

/// Lifecycle state of one attachment in the composer queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttachmentStatus {
  Queued,
  Uploading,
  Uploaded { receipt_id: String },
  Failed { error: String },
}

/// One staged attachment bound to the active composer draft.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentItem {
  pub local_id: String,
  pub name: String,
  pub size_bytes: usize,
  pub kind: AttachmentKind,
  pub preview_data_uri: Option<String>,
  /// Retained only until upload succeeds so failed items can be retried without re-selecting.
  pub bytes: Option<Vec<u8>>,
  pub status: AttachmentStatus,
}

impl AttachmentItem {
  pub fn receipt_id(&self) -> Option<&str> {
    match &self.status {
      AttachmentStatus::Uploaded { receipt_id } => Some(receipt_id.as_str()),
      _ => None,
    }
  }

  pub fn is_in_flight(&self) -> bool {
    matches!(
      self.status,
      AttachmentStatus::Queued | AttachmentStatus::Uploading
    )
  }

  pub fn is_failed(&self) -> bool {
    matches!(self.status, AttachmentStatus::Failed { .. })
  }
}

/// Detect safe raster image MIME types from filename or browser MIME hint.
/// SVG is intentionally treated as a plain file to avoid embedded script vectors.
pub fn detect_attachment_kind(name: &str, mime_hint: Option<&str>) -> AttachmentKind {
  if let Some(mime) = mime_hint.map(|m| m.trim().to_ascii_lowercase()) {
    match mime.as_str() {
      "image/png" => return AttachmentKind::Image { mime: "image/png" },
      "image/jpeg" | "image/jpg" => return AttachmentKind::Image { mime: "image/jpeg" },
      "image/webp" => return AttachmentKind::Image { mime: "image/webp" },
      "image/gif" => return AttachmentKind::Image { mime: "image/gif" },
      _ => {}
    }
  }
  let lower = name.trim().to_ascii_lowercase();
  if lower.ends_with(".png") {
    AttachmentKind::Image { mime: "image/png" }
  } else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
    AttachmentKind::Image { mime: "image/jpeg" }
  } else if lower.ends_with(".webp") {
    AttachmentKind::Image { mime: "image/webp" }
  } else if lower.ends_with(".gif") {
    AttachmentKind::Image { mime: "image/gif" }
  } else {
    AttachmentKind::File
  }
}

/// Strip directory prefixes, NUL bytes, and control characters from a user-supplied filename.
pub fn sanitize_attachment_name(raw: &str, fallback_ext: Option<&str>) -> String {
  let base = raw
    .rsplit(['/', '\\'])
    .next()
    .unwrap_or(raw)
    .chars()
    .filter(|ch| !ch.is_control() && *ch != '\0')
    .collect::<String>();
  let trimmed = base.trim();
  if !trimmed.is_empty() && trimmed != "." && trimmed != ".." {
    return trimmed.to_string();
  }
  match fallback_ext {
    Some(ext) if !ext.is_empty() => format!("attachment.{ext}"),
    _ => "attachment.bin".to_string(),
  }
}

/// Validate raw bytes, filename, and queue capacity before staging an attachment.
pub fn validate_attachment(
  raw_name: &str,
  mime_hint: Option<&str>,
  bytes: &[u8],
  existing_count: usize,
) -> Result<(String, AttachmentKind), String> {
  if existing_count >= MAX_PENDING_ATTACHMENTS {
    return Err(format!(
      "单条消息最多附加 {MAX_PENDING_ATTACHMENTS} 个文件，请先发送或移除部分附件"
    ));
  }
  if raw_name.contains('\0') {
    return Err("文件名包含非法空字符".to_string());
  }
  if bytes.is_empty() {
    return Err(format!("文件「{}」为空，已跳过上传", raw_name.trim()));
  }
  if bytes.len() > MAX_ATTACHMENT_BYTES {
    return Err(format!(
      "文件「{}」（{}）超过 {} 单文件上传上限",
      raw_name.trim(),
      format_byte_size(bytes.len()),
      format_byte_size(MAX_ATTACHMENT_BYTES),
    ));
  }

  let kind = detect_attachment_kind(raw_name, mime_hint);
  let fallback_ext = match kind {
    AttachmentKind::Image { mime: "image/png" } => Some("png"),
    AttachmentKind::Image { mime: "image/jpeg" } => Some("jpg"),
    AttachmentKind::Image { mime: "image/webp" } => Some("webp"),
    AttachmentKind::Image { mime: "image/gif" } => Some("gif"),
    _ => None,
  };
  let name = sanitize_attachment_name(raw_name, fallback_ext);
  Ok((name, kind))
}

/// Human-readable byte size formatter (`B` / `KB` / `MB`).
pub fn format_byte_size(bytes: usize) -> String {
  if bytes < 1024 {
    format!("{bytes} B")
  } else if bytes < 1024 * 1024 {
    format!("{:.1} KB", bytes as f64 / 1024.0)
  } else {
    format!("{:.2} MB", bytes as f64 / (1024.0 * 1024.0))
  }
}

/// Encode small raster images into a safe `data:<mime>;base64,...` URI for inline thumbnails.
pub fn build_thumbnail_data_uri(kind: AttachmentKind, bytes: &[u8]) -> Option<String> {
  let AttachmentKind::Image { mime } = kind else {
    return None;
  };
  if bytes.is_empty() || bytes.len() > MAX_THUMBNAIL_BYTES {
    return None;
  }
  Some(format!("data:{mime};base64,{}", encode_base64(bytes)))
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

/// Ordered multi-file attachment queue owned by the chat composer.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct AttachmentQueue {
  next_seq: u64,
  pub items: Vec<AttachmentItem>,
}

impl AttachmentQueue {
  /// Validate and stage one new file or pasted image. Returns the assigned `local_id`.
  pub fn enqueue(
    &mut self,
    raw_name: &str,
    mime_hint: Option<&str>,
    bytes: Vec<u8>,
  ) -> Result<String, String> {
    let (name, kind) = validate_attachment(raw_name, mime_hint, &bytes, self.items.len())?;
    self.next_seq = self.next_seq.saturating_add(1);
    let local_id = format!("att-{}", self.next_seq);
    let size_bytes = bytes.len();
    let preview_data_uri = build_thumbnail_data_uri(kind, &bytes);
    self.items.push(AttachmentItem {
      local_id: local_id.clone(),
      name,
      size_bytes,
      kind,
      preview_data_uri,
      bytes: Some(bytes),
      status: AttachmentStatus::Queued,
    });
    Ok(local_id)
  }

  /// Transition an item to `Uploading` and clone its payload bytes for the network transfer.
  pub fn begin_upload(&mut self, local_id: &str) -> Option<(String, AttachmentKind, Vec<u8>)> {
    let item = self.items.iter_mut().find(|i| i.local_id == local_id)?;
    let payload = item.bytes.clone()?;
    item.status = AttachmentStatus::Uploading;
    Some((item.name.clone(), item.kind, payload))
  }

  /// Mark an item uploaded and release its buffered raw bytes.
  pub fn mark_uploaded(&mut self, local_id: &str, receipt_id: String) -> bool {
    let Some(item) = self.items.iter_mut().find(|i| i.local_id == local_id) else {
      return false;
    };
    item.status = AttachmentStatus::Uploaded { receipt_id };
    item.bytes = None;
    true
  }

  /// Mark an item failed while retaining its raw bytes for one-click retry.
  pub fn mark_failed(&mut self, local_id: &str, error: String) -> bool {
    let Some(item) = self.items.iter_mut().find(|i| i.local_id == local_id) else {
      return false;
    };
    item.status = AttachmentStatus::Failed { error };
    true
  }

  /// Reset a failed item back to `Queued` if its buffered bytes are still present.
  pub fn prepare_retry(&mut self, local_id: &str) -> bool {
    let Some(item) = self.items.iter_mut().find(|i| i.local_id == local_id) else {
      return false;
    };
    if item.bytes.is_none() || !item.is_failed() {
      return false;
    }
    item.status = AttachmentStatus::Queued;
    true
  }

  /// Remove one item from the queue.
  pub fn remove(&mut self, local_id: &str) -> bool {
    let before = self.items.len();
    self.items.retain(|i| i.local_id != local_id);
    self.items.len() != before
  }

  /// Clear all items (e.g., on session switch).
  pub fn clear(&mut self) {
    self.items.clear();
  }

  /// Remove only uploaded items whose receipt IDs were just sent with a prompt,
  /// preserving any items that failed or are still uploading.
  pub fn retain_unsent(&mut self, sent_receipt_ids: &[String]) {
    let sent: HashSet<&str> = sent_receipt_ids.iter().map(String::as_str).collect();
    self.items.retain(|item| match item.receipt_id() {
      Some(rid) => !sent.contains(rid),
      None => true,
    });
  }

  pub fn has_in_flight(&self) -> bool {
    self.items.iter().any(AttachmentItem::is_in_flight)
  }

  pub fn ready_receipt_ids(&self) -> Vec<String> {
    self
      .items
      .iter()
      .filter_map(|item| item.receipt_id().map(ToString::to_string))
      .collect()
  }

  pub fn ready_count(&self) -> usize {
    self
      .items
      .iter()
      .filter(|i| i.receipt_id().is_some())
      .count()
  }

  pub fn failed_count(&self) -> usize {
    self.items.iter().filter(|i| i.is_failed()).count()
  }

  pub fn is_empty(&self) -> bool {
    self.items.is_empty()
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn queue_lifecycle_upload_retry_and_send_retention() {
    let mut q = AttachmentQueue::default();
    let id1 = q
      .enqueue("notes/readme.md", None, b"# hello".to_vec())
      .expect("enqueue text");
    let id2 = q
      .enqueue("screenshot.png", Some("image/png"), vec![0x89, 0x50, 0x4E, 0x47])
      .expect("enqueue png");

    assert_eq!(q.items.len(), 2);
    assert_eq!(q.items[0].name, "readme.md");
    assert_eq!(q.items[0].kind, AttachmentKind::File);
    assert!(q.items[0].preview_data_uri.is_none());
    assert_eq!(
      q.items[1].kind,
      AttachmentKind::Image { mime: "image/png" }
    );
    assert!(
      q.items[1]
        .preview_data_uri
        .as_deref()
        .is_some_and(|u| u.starts_with("data:image/png;base64,"))
    );
    assert!(q.has_in_flight());

    let (name1, kind1, bytes1) = q.begin_upload(&id1).expect("begin upload 1");
    assert_eq!(name1, "readme.md");
    assert_eq!(kind1, AttachmentKind::File);
    assert_eq!(bytes1, b"# hello");
    assert!(q.mark_uploaded(&id1, "rcpt-1".to_string()));
    assert!(q.items[0].bytes.is_none(), "uploaded bytes should be freed");

    let _ = q.begin_upload(&id2).expect("begin upload 2");
    assert!(q.mark_failed(&id2, "timeout".to_string()));
    assert_eq!(q.failed_count(), 1);
    assert!(q.items[1].bytes.is_some(), "failed bytes retained for retry");
    assert_eq!(q.ready_receipt_ids(), vec!["rcpt-1".to_string()]);

    // Sending ready attachments keeps failed ones in the dock.
    q.retain_unsent(&["rcpt-1".to_string()]);
    assert_eq!(q.items.len(), 1);
    assert_eq!(q.items[0].local_id, id2);

    // Retry path re-transitions Failed -> Queued -> Uploading -> Uploaded.
    assert!(q.prepare_retry(&id2));
    assert!(q.begin_upload(&id2).is_some());
    assert!(q.mark_uploaded(&id2, "rcpt-2".to_string()));
    assert_eq!(q.ready_count(), 1);
    assert!(!q.has_in_flight());
  }

  #[test]
  fn validation_rejects_empty_oversized_nul_and_capacity_overflow() {
    let mut q = AttachmentQueue::default();

    assert!(q.enqueue("empty.txt", None, Vec::new()).is_err());
    assert!(q.enqueue("bad\0name.txt", None, vec![1, 2, 3]).is_err());
    assert!(
      q.enqueue("huge.bin", None, vec![0u8; MAX_ATTACHMENT_BYTES + 1])
        .is_err()
    );

    // SVG must be classified as File (never inline-rendered as trusted image).
    let svg_id = q
      .enqueue("diagram.svg", Some("image/svg+xml"), b"<svg/>".to_vec())
      .expect("svg allowed as file");
    let svg_item = q.items.iter().find(|i| i.local_id == svg_id).expect("item");
    assert_eq!(svg_item.kind, AttachmentKind::File);
    assert!(svg_item.preview_data_uri.is_none());

    for idx in 1..MAX_PENDING_ATTACHMENTS {
      assert!(
        q.enqueue(&format!("f{idx}.txt"), None, vec![b'a']).is_ok(),
        "item {idx} should fit within capacity"
      );
    }
    assert!(
      q.enqueue("overflow.txt", None, vec![b'a']).is_err(),
      "13th attachment must be rejected"
    );
  }
}
