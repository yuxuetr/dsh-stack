//! Cross-platform file export helper: saves directly into `~/Downloads` on Native
//! targets (with collision-safe naming) and triggers a zero-eval Blob download on Web WASM.

/// Sanitize a suggested filename into a single safe basename without path traversal.
pub fn sanitize_filename(raw: &str, fallback: &str) -> String {
  let trimmed = raw.trim();
  let candidate: String = trimmed
    .chars()
    .map(|ch| {
      if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
        ch
      } else {
        '_'
      }
    })
    .collect();
  let cleaned = candidate.trim_matches(|c| c == '.' || c == '_');
  if cleaned.is_empty() {
    fallback.to_string()
  } else {
    cleaned.to_string()
  }
}

/// Save raw `bytes` to a local download location and return a human-readable confirmation detail.
pub fn save_exported_bytes(filename: &str, mime_type: &str, bytes: &[u8]) -> Result<String, String> {
  let safe_name = sanitize_filename(filename, "dsh-export.bin");

  #[cfg(not(target_arch = "wasm32"))]
  {
    let _ = mime_type;
    save_native_download(&safe_name, bytes)
  }

  #[cfg(target_arch = "wasm32")]
  {
    trigger_web_download(&safe_name, mime_type, bytes)
  }
}

#[cfg(not(target_arch = "wasm32"))]
fn save_native_download(safe_name: &str, bytes: &[u8]) -> Result<String, String> {
  use std::fs;
  use std::path::PathBuf;

  let base_dir = std::env::var_os("HOME")
    .map(PathBuf::from)
    .map(|home| {
      let downloads = home.join("Downloads");
      if downloads.is_dir() { downloads } else { home }
    })
    .unwrap_or_else(std::env::temp_dir);

  fs::create_dir_all(&base_dir).map_err(|err| format!("创建下载目录失败：{err}"))?;
  let target = unique_target_path(&base_dir, safe_name);
  fs::write(&target, bytes).map_err(|err| format!("写入导出文件失败：{err}"))?;
  Ok(target.display().to_string())
}

#[cfg(not(target_arch = "wasm32"))]
fn unique_target_path(dir: &std::path::Path, filename: &str) -> std::path::PathBuf {
  let initial = dir.join(filename);
  if !initial.exists() {
    return initial;
  }
  let (stem, ext) = match filename.rsplit_once('.') {
    Some((s, e)) if !s.is_empty() && !e.is_empty() => (s, Some(e)),
    _ => (filename, None),
  };
  for idx in 1..1000u32 {
    let next_name = match ext {
      Some(e) => format!("{stem}-{idx}.{e}"),
      None => format!("{stem}-{idx}"),
    };
    let candidate = dir.join(next_name);
    if !candidate.exists() {
      return candidate;
    }
  }
  dir.join(format!("{filename}.new"))
}

#[cfg(target_arch = "wasm32")]
fn trigger_web_download(safe_name: &str, mime_type: &str, bytes: &[u8]) -> Result<String, String> {
  use wasm_bindgen::JsCast;

  let window = web_sys::window().ok_or_else(|| "浏览器 window 不可用".to_string())?;
  let document = window
    .document()
    .ok_or_else(|| "浏览器 document 不可用".to_string())?;
  let body = document
    .body()
    .ok_or_else(|| "浏览器 document.body 不可用".to_string())?;

  let uint8 = js_sys::Uint8Array::from(bytes);
  let parts = js_sys::Array::new();
  parts.push(&uint8.buffer());

  let bag = web_sys::BlobPropertyBag::new();
  bag.set_type(mime_type);
  let blob = web_sys::Blob::new_with_u8_array_sequence_and_options(&parts, &bag)
    .map_err(|err| format!("创建下载 Blob 失败：{err:?}"))?;
  let object_url = web_sys::Url::create_object_url_with_blob(&blob)
    .map_err(|err| format!("生成下载链接失败：{err:?}"))?;

  let el = document
    .create_element("a")
    .map_err(|err| format!("创建下载元素失败：{err:?}"))?;
  let anchor: web_sys::HtmlAnchorElement = el
    .dyn_into()
    .map_err(|_| "下载元素类型转换失败".to_string())?;
  anchor.set_href(&object_url);
  anchor.set_download(safe_name);
  let _ = body.append_child(&anchor);
  anchor.click();
  let _ = body.remove_child(&anchor);
  let _ = web_sys::Url::revoke_object_url(&object_url);

  Ok(safe_name.to_string())
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn sanitizes_traversal_and_unsafe_characters() {
    assert_eq!(
      sanitize_filename("../../etc/passwd", "fallback.zip"),
      "etc_passwd"
    );
    assert_eq!(
      sanitize_filename("session-123.zip", "fallback.zip"),
      "session-123.zip"
    );
    assert_eq!(sanitize_filename("...", "fallback.md"), "fallback.md");
  }
}
