//! Cross-platform clipboard helpers for Desktop (macOS `pbcopy`/`osascript`),
//! Web (Clipboard API / `ClipboardEvent` via pure `web-sys`, zero `eval`),
//! and Mobile/other WebView targets.

/// Image payload extracted from the system or browser clipboard.
#[derive(Debug, Clone)]
pub struct ClipboardImage {
  pub name: String,
  pub mime: &'static str,
  pub bytes: Vec<u8>,
}

/// Copy UTF-8 `text` to the system clipboard.
pub async fn copy_text(text: String) -> Result<(), String> {
  #[cfg(target_os = "macos")]
  {
    copy_macos_pbcopy(text).await
  }

  #[cfg(target_arch = "wasm32")]
  {
    copy_web_clipboard(text)
  }

  #[cfg(all(not(target_os = "macos"), not(target_arch = "wasm32")))]
  {
    copy_webview_eval(text).await
  }
}

/// Read UTF-8 text from the system or browser clipboard (bounded to 1 MiB).
pub async fn read_text() -> Result<String, String> {
  #[cfg(target_os = "macos")]
  {
    read_macos_pbpaste().await
  }

  #[cfg(target_arch = "wasm32")]
  {
    read_web_clipboard_text().await
  }

  #[cfg(all(not(target_os = "macos"), not(target_arch = "wasm32")))]
  {
    Err("当前平台暂不支持剪贴板文本读取".to_string())
  }
}

/// Read an image from the system or browser clipboard if one is present.
/// Returns `Ok(None)` when the clipboard currently holds non-image data (such as plain text).
pub async fn read_clipboard_image() -> Result<Option<ClipboardImage>, String> {
  #[cfg(target_os = "macos")]
  {
    read_macos_clipboard_image().await
  }

  #[cfg(target_arch = "wasm32")]
  {
    read_web_clipboard_image().await
  }

  #[cfg(all(not(target_os = "macos"), not(target_arch = "wasm32")))]
  {
    Ok(None)
  }
}

#[cfg(target_os = "macos")]
async fn copy_macos_pbcopy(text: String) -> Result<(), String> {
  use std::io::Write;
  use std::process::{Command, Stdio};

  let (tx, rx) = tokio::sync::oneshot::channel();
  std::thread::spawn(move || {
    let result = (|| -> Result<(), String> {
      let mut child = Command::new("/usr/bin/pbcopy")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|err| format!("启动 pbcopy 失败：{err}"))?;
      if let Some(mut stdin) = child.stdin.take() {
        stdin
          .write_all(text.as_bytes())
          .map_err(|err| format!("写入剪贴板失败：{err}"))?;
      }
      let status = child
        .wait()
        .map_err(|err| format!("等待 pbcopy 结束失败：{err}"))?;
      if status.success() {
        Ok(())
      } else {
        Err(format!("pbcopy 返回异常退出码：{status}"))
      }
    })();
    let _ = tx.send(result);
  });

  rx.await
    .map_err(|_| "剪贴板任务意外中断".to_string())?
}

#[cfg(target_os = "macos")]
async fn read_macos_pbpaste() -> Result<String, String> {
  use std::process::{Command, Stdio};

  const MAX_CLIPBOARD_BYTES: usize = 1024 * 1024;
  let (tx, rx) = tokio::sync::oneshot::channel();
  std::thread::spawn(move || {
    let result = (|| -> Result<String, String> {
      let output = Command::new("/usr/bin/pbpaste")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|err| format!("读取剪贴板失败：{err}"))?;
      if !output.status.success() {
        return Err(format!("pbpaste 返回异常退出码：{}", output.status));
      }
      let slice = if output.stdout.len() > MAX_CLIPBOARD_BYTES {
        &output.stdout[..MAX_CLIPBOARD_BYTES]
      } else {
        &output.stdout[..]
      };
      Ok(String::from_utf8_lossy(slice).into_owned())
    })();
    let _ = tx.send(result);
  });

  rx.await
    .map_err(|_| "读取剪贴板文本任务意外中断".to_string())?
}

#[cfg(target_os = "macos")]
async fn read_macos_clipboard_image() -> Result<Option<ClipboardImage>, String> {
  let (tx, rx) = tokio::sync::oneshot::channel();
  std::thread::spawn(move || {
    let result = read_macos_clipboard_image_blocking();
    let _ = tx.send(result);
  });

  rx.await
    .map_err(|_| "读取系统剪贴板图片任务意外中断".to_string())?
}

#[cfg(target_os = "macos")]
fn read_macos_clipboard_image_blocking() -> Result<Option<ClipboardImage>, String> {
  use std::process::Command;

  let info = Command::new("/usr/bin/osascript")
    .args(["-e", "clipboard info"])
    .output()
    .map_err(|err| format!("检测 macOS 剪贴板类型失败：{err}"))?;
  if !info.status.success() {
    return Ok(None);
  }
  let info_text = String::from_utf8_lossy(&info.stdout);

  let (class_expr, ext, mime, needs_sips_png) = if info_text.contains("«class PNGf»") {
    ("«class PNGf»", "png", "image/png", false)
  } else if info_text.contains("JPEG picture") || info_text.contains("«class JPEG»") {
    ("JPEG picture", "jpg", "image/jpeg", false)
  } else if info_text.contains("TIFF picture") {
    ("TIFF picture", "tiff", "image/png", true)
  } else {
    return Ok(None);
  };

  let id = uuid::Uuid::new_v4();
  let raw_path = std::env::temp_dir().join(format!("dsh-clipboard-{id}.{ext}"));
  let png_path = std::env::temp_dir().join(format!("dsh-clipboard-{id}.png"));

  let script = format!(
    "on run argv\n\
     set targetPath to POSIX file (item 1 of argv)\n\
     set imgData to the clipboard as {class_expr}\n\
     set refNum to open for access targetPath with write permission\n\
     try\n\
       set eof of refNum to 0\n\
       write imgData to refNum\n\
     on error errMsg\n\
       close access refNum\n\
       error errMsg\n\
     end try\n\
     close access refNum\n\
     end run"
  );

  let write_out = Command::new("/usr/bin/osascript")
    .args(["-e", &script, "--"])
    .arg(&raw_path)
    .output()
    .map_err(|err| format!("导出剪贴板图片失败：{err}"))?;

  if !write_out.status.success() {
    let _ = std::fs::remove_file(&raw_path);
    return Ok(None);
  }

  let final_path = if needs_sips_png {
    let convert = Command::new("/usr/bin/sips")
      .args(["-s", "format", "png"])
      .arg(&raw_path)
      .arg("--out")
      .arg(&png_path)
      .output();
    let _ = std::fs::remove_file(&raw_path);
    match convert {
      Ok(out) if out.status.success() => png_path.clone(),
      Ok(_) => {
        let _ = std::fs::remove_file(&png_path);
        return Err("转换剪贴板 TIFF 截图为 PNG 失败".to_string());
      }
      Err(err) => {
        let _ = std::fs::remove_file(&png_path);
        return Err(format!("调用 sips 转换剪贴板截图失败：{err}"));
      }
    }
  } else {
    raw_path.clone()
  };

  let bytes = std::fs::read(&final_path).map_err(|err| format!("读取剪贴板图片临时文件失败：{err}"));
  let _ = std::fs::remove_file(&final_path);
  let bytes = bytes?;
  if bytes.is_empty() {
    return Ok(None);
  }
  let name = if mime == "image/jpeg" {
    "pasted-image.jpg".to_string()
  } else {
    "pasted-image.png".to_string()
  };
  Ok(Some(ClipboardImage { name, mime, bytes }))
}

#[cfg(target_arch = "wasm32")]
fn copy_web_clipboard(text: String) -> Result<(), String> {
  let window = web_sys::window().ok_or_else(|| "浏览器 window 不可用".to_string())?;
  let clipboard = window.navigator().clipboard();
  let _ = clipboard.write_text(&text);
  Ok(())
}

#[cfg(target_arch = "wasm32")]
fn supported_image_mime(raw: &str) -> Option<(&'static str, &'static str)> {
  match raw.trim().to_ascii_lowercase().as_str() {
    "image/png" => Some(("image/png", "png")),
    "image/jpeg" | "image/jpg" => Some(("image/jpeg", "jpg")),
    "image/webp" => Some(("image/webp", "webp")),
    "image/gif" => Some(("image/gif", "gif")),
    _ => None,
  }
}

#[cfg(target_arch = "wasm32")]
async fn read_blob_bytes(blob: &web_sys::Blob) -> Result<Vec<u8>, String> {
  use wasm_bindgen_futures::JsFuture;

  let ab_val = JsFuture::from(blob.array_buffer())
    .await
    .map_err(|err| format!("读取浏览器剪贴板图片二进制失败：{err:?}"))?;
  let arr = js_sys::Uint8Array::new(&ab_val);
  Ok(arr.to_vec())
}

#[cfg(target_arch = "wasm32")]
async fn read_web_clipboard_text() -> Result<String, String> {
  use wasm_bindgen_futures::JsFuture;

  let window = web_sys::window().ok_or_else(|| "浏览器 window 不可用".to_string())?;
  let clipboard = window.navigator().clipboard();
  let val = JsFuture::from(clipboard.read_text())
    .await
    .map_err(|err| format!("读取浏览器剪贴板文本失败：{err:?}"))?;
  Ok(val.as_string().unwrap_or_default())
}

#[cfg(target_arch = "wasm32")]
async fn read_web_clipboard_image() -> Result<Option<ClipboardImage>, String> {
  use wasm_bindgen::JsCast;
  use wasm_bindgen_futures::JsFuture;

  let window = web_sys::window().ok_or_else(|| "浏览器 window 不可用".to_string())?;
  let clipboard = window.navigator().clipboard();
  let read_fn_val = js_sys::Reflect::get(&clipboard, &wasm_bindgen::JsValue::from_str("read"))
    .map_err(|_| "当前浏览器不支持 Clipboard.read()，请直接按 Ctrl/⌘+V 粘贴截图".to_string())?;
  let read_fn: js_sys::Function = read_fn_val
    .dyn_into()
    .map_err(|_| "当前浏览器不支持读取剪贴板图片，请直接按 Ctrl/⌘+V 粘贴截图".to_string())?;
  let promise_val = read_fn
    .call0(&clipboard)
    .map_err(|err| format!("请求剪贴板权限失败：{err:?}"))?;
  let promise: js_sys::Promise = promise_val
    .dyn_into()
    .map_err(|_| "浏览器 Clipboard.read() 返回值异常".to_string())?;
  let items_val = JsFuture::from(promise)
    .await
    .map_err(|err| format!("无法读取浏览器剪贴板（请确认已授予剪贴板权限）：{err:?}"))?;
  let items = js_sys::Array::from(&items_val);

  for idx in 0..items.length() {
    let item = items.get(idx);
    let types_val = match js_sys::Reflect::get(&item, &wasm_bindgen::JsValue::from_str("types")) {
      Ok(v) => v,
      Err(_) => continue,
    };
    let types = js_sys::Array::from(&types_val);
    let get_type_val =
      match js_sys::Reflect::get(&item, &wasm_bindgen::JsValue::from_str("getType")) {
        Ok(v) => v,
        Err(_) => continue,
      };
    let Ok(get_type_fn) = get_type_val.dyn_into::<js_sys::Function>() else {
      continue;
    };
    for t_idx in 0..types.length() {
      let Some(type_str) = types.get(t_idx).as_string() else {
        continue;
      };
      let Some((mime, ext)) = supported_image_mime(&type_str) else {
        continue;
      };
      let Ok(blob_promise_val) = get_type_fn.call1(&item, &wasm_bindgen::JsValue::from_str(mime))
      else {
        continue;
      };
      let Ok(blob_promise) = blob_promise_val.dyn_into::<js_sys::Promise>() else {
        continue;
      };
      let blob_val = JsFuture::from(blob_promise)
        .await
        .map_err(|err| format!("读取剪贴板图片 Blob 失败：{err:?}"))?;
      let Ok(blob) = blob_val.dyn_into::<web_sys::Blob>() else {
        continue;
      };
      let bytes = read_blob_bytes(&blob).await?;
      if !bytes.is_empty() {
        return Ok(Some(ClipboardImage {
          name: format!("pasted-image.{ext}"),
          mime,
          bytes,
        }));
      }
    }
  }
  Ok(None)
}

/// RAII guard unregistering the Web `window` paste listener when the ChatView unmounts.
#[cfg(target_arch = "wasm32")]
pub struct WebPasteGuard {
  target: web_sys::EventTarget,
  closure: wasm_bindgen::closure::Closure<dyn FnMut(web_sys::Event)>,
}

#[cfg(target_arch = "wasm32")]
impl Drop for WebPasteGuard {
  fn drop(&mut self) {
    use wasm_bindgen::JsCast;
    let _ = self.target.remove_event_listener_with_callback(
      "paste",
      self.closure.as_ref().unchecked_ref(),
    );
  }
}

/// Attach a pure `web-sys` `paste` listener on `window` that forwards pasted raster images
/// to `tx` without using `eval`. Plain-text pastes pass through untouched.
#[cfg(target_arch = "wasm32")]
pub fn attach_web_paste_listener(
  tx: tokio::sync::mpsc::UnboundedSender<ClipboardImage>,
) -> Option<WebPasteGuard> {
  use wasm_bindgen::JsCast;
  use wasm_bindgen::closure::Closure;

  let window = web_sys::window()?;
  let target: web_sys::EventTarget = window.into();

  let closure = Closure::<dyn FnMut(web_sys::Event)>::new(move |evt: web_sys::Event| {
    let Ok(clip_evt) = evt.dyn_into::<web_sys::ClipboardEvent>() else {
      return;
    };
    let Some(data) = clip_evt.clipboard_data() else {
      return;
    };

    let mut matched_files: Vec<(web_sys::File, String, &'static str)> = Vec::new();
    let items = data.items();
    for idx in 0..items.length() {
      let Some(item) = items.get(idx) else {
        continue;
      };
      if item.kind() != "file" {
        continue;
      }
      let item_type = item.type_();
      let Some((mime, ext)) = supported_image_mime(&item_type) else {
        continue;
      };
      if let Ok(Some(file)) = item.get_as_file() {
        let raw_name = file.name();
        let name = if raw_name.trim().is_empty() {
          format!("pasted-image.{ext}")
        } else {
          raw_name
        };
        matched_files.push((file, name, mime));
      }
    }

    if matched_files.is_empty()
      && let Some(files) = data.files()
    {
      for idx in 0..files.length() {
        let Some(file) = files.get(idx) else {
          continue;
        };
        let Some((mime, ext)) = supported_image_mime(&file.type_()) else {
          continue;
        };
        let raw_name = file.name();
        let name = if raw_name.trim().is_empty() {
          format!("pasted-image.{ext}")
        } else {
          raw_name
        };
        matched_files.push((file, name, mime));
      }
    }

    if matched_files.is_empty() {
      return;
    }

    clip_evt.prevent_default();
    for (file, name, mime) in matched_files {
      let tx_clone = tx.clone();
      wasm_bindgen_futures::spawn_local(async move {
        let blob: web_sys::Blob = file.into();
        if let Ok(bytes) = read_blob_bytes(&blob).await
          && !bytes.is_empty()
        {
          let _ = tx_clone.send(ClipboardImage { name, mime, bytes });
        }
      });
    }
  });

  target
    .add_event_listener_with_callback("paste", closure.as_ref().unchecked_ref())
    .ok()?;
  Some(WebPasteGuard { target, closure })
}

#[cfg(all(not(target_os = "macos"), not(target_arch = "wasm32")))]
async fn copy_webview_eval(text: String) -> Result<(), String> {
  let eval = dioxus::document::eval(
    r#"
    const payload = await dioxus.recv();
    if (navigator.clipboard && navigator.clipboard.writeText) {
      await navigator.clipboard.writeText(payload);
    } else {
      const el = document.createElement("textarea");
      el.value = payload;
      el.setAttribute("readonly", "");
      el.style.position = "fixed";
      el.style.opacity = "0";
      document.body.appendChild(el);
      el.select();
      document.execCommand("copy");
      document.body.removeChild(el);
    }
    "#,
  );
  eval
    .send(text)
    .map_err(|err| format!("写入剪贴板失败：{err}"))
}
