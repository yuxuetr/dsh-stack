//! Zero-`eval` browser Web Push (`PushManager`) subscription bridge built on `web-sys`.
//!
//! On Web (WASM) over HTTPS / localhost, negotiates `Notification.requestPermission()` and
//! `ServiceWorkerRegistration.pushManager.subscribe(...)` with the server's VAPID public key.
//! On Desktop / Mobile native targets, cleanly reports browser-only availability.

#[cfg(target_arch = "wasm32")]
use dsh_client_rs::WebPushKeysInput;
use dsh_client_rs::WebPushSubscribeRequest;

/// Decode an unpadded base64url VAPID public key string into raw bytes (expected 65 bytes).
pub fn decode_base64url(input: &str) -> Result<Vec<u8>, String> {
  fn val(b: u8) -> Option<u8> {
    match b {
      b'A'..=b'Z' => Some(b - b'A'),
      b'a'..=b'z' => Some(b - b'a' + 26),
      b'0'..=b'9' => Some(b - b'0' + 52),
      b'-' | b'+' => Some(62),
      b'_' | b'/' => Some(63),
      _ => None,
    }
  }

  let clean: Vec<u8> = input
    .bytes()
    .filter(|b| !b.is_ascii_whitespace() && *b != b'=')
    .collect();
  if clean.is_empty() || clean.len() % 4 == 1 {
    return Err("invalid base64url VAPID public key".to_string());
  }

  let mut out = Vec::with_capacity((clean.len() * 3) / 4);
  let mut idx = 0;
  while idx < clean.len() {
    let rem = clean.len() - idx;
    let a = val(clean[idx]).ok_or_else(|| "invalid base64url character".to_string())?;
    let b = val(clean[idx + 1]).ok_or_else(|| "invalid base64url character".to_string())?;
    out.push((a << 2) | (b >> 4));
    if rem >= 3 {
      let c = val(clean[idx + 2]).ok_or_else(|| "invalid base64url character".to_string())?;
      out.push((b << 4) | (c >> 2));
      if rem >= 4 {
        let d = val(clean[idx + 3]).ok_or_else(|| "invalid base64url character".to_string())?;
        out.push((c << 6) | d);
      }
    }
    idx += 4;
  }
  Ok(out)
}

/// Whether this build target can invoke the browser `PushManager` Web Push API.
pub const fn is_browser_push_target() -> bool {
  cfg!(target_arch = "wasm32")
}

/// Request browser notification permission and subscribe the active Service Worker to Web Push.
#[cfg(target_arch = "wasm32")]
pub async fn subscribe_browser_push(
  vapid_public_key: &str,
  label: String,
) -> Result<WebPushSubscribeRequest, String> {
  use wasm_bindgen::JsCast;
  use wasm_bindgen::JsValue;
  use wasm_bindgen_futures::JsFuture;

  let raw_key = decode_base64url(vapid_public_key)?;
  if raw_key.len() != 65 {
    return Err("invalid VAPID public key length (expected 65 bytes)".to_string());
  }

  let window = web_sys::window().ok_or_else(|| "window unavailable".to_string())?;
  let perm_promise = web_sys::Notification::request_permission()
    .map_err(|err| format!("Notification.requestPermission failed: {err:?}"))?;
  let perm_val = JsFuture::from(perm_promise)
    .await
    .map_err(|err| format!("Notification permission rejected: {err:?}"))?;
  if perm_val.as_string().as_deref() != Some("granted") {
    return Err("Browser notification permission was not granted".to_string());
  }

  let sw = window.navigator().service_worker();
  let ready_promise = sw
    .ready()
    .map_err(|err| format!("Service Worker ready promise unavailable: {err:?}"))?;
  let reg_val = JsFuture::from(ready_promise)
    .await
    .map_err(|err| format!("Service Worker not ready: {err:?}"))?;
  let reg: web_sys::ServiceWorkerRegistration = reg_val
    .dyn_into()
    .map_err(|_| "failed to cast ServiceWorkerRegistration".to_string())?;

  let push_mgr = reg
    .push_manager()
    .map_err(|err| format!("PushManager unavailable (on iOS, install to Home Screen first): {err:?}"))?;

  let opts = web_sys::PushSubscriptionOptionsInit::new();
  opts.set_user_visible_only(true);
  let key_arr = js_sys::Uint8Array::from(raw_key.as_slice());
  opts.set_application_server_key(&JsValue::from(key_arr));

  let sub_promise = push_mgr
    .subscribe_with_options(&opts)
    .map_err(|err| format!("PushManager.subscribe failed: {err:?}"))?;
  let sub_val = JsFuture::from(sub_promise)
    .await
    .map_err(|err| format!("Push subscription failed: {err:?}"))?;
  let sub: web_sys::PushSubscription = sub_val
    .dyn_into()
    .map_err(|_| "failed to cast PushSubscription".to_string())?;

  let json_val = sub
    .to_json()
    .map_err(|err| format!("PushSubscription.toJSON failed: {err:?}"))?;
  let endpoint = js_sys::Reflect::get(&json_val, &JsValue::from_str("endpoint"))
    .ok()
    .and_then(|v| v.as_string())
    .unwrap_or_else(|| sub.endpoint());
  let keys_obj = js_sys::Reflect::get(&json_val, &JsValue::from_str("keys"))
    .map_err(|_| "PushSubscription missing keys".to_string())?;
  let p256dh = js_sys::Reflect::get(&keys_obj, &JsValue::from_str("p256dh"))
    .ok()
    .and_then(|v| v.as_string())
    .ok_or_else(|| "PushSubscription missing keys.p256dh".to_string())?;
  let auth = js_sys::Reflect::get(&keys_obj, &JsValue::from_str("auth"))
    .ok()
    .and_then(|v| v.as_string())
    .ok_or_else(|| "PushSubscription missing keys.auth".to_string())?;

  Ok(WebPushSubscribeRequest {
    endpoint,
    keys: WebPushKeysInput { p256dh, auth },
    label,
  })
}

/// Unsubscribe the current browser's active Service Worker push subscription, returning its endpoint.
#[cfg(target_arch = "wasm32")]
pub async fn unsubscribe_browser_push() -> Result<Option<String>, String> {
  use wasm_bindgen::JsCast;
  use wasm_bindgen_futures::JsFuture;

  let Some(window) = web_sys::window() else {
    return Ok(None);
  };
  let Ok(ready_promise) = window.navigator().service_worker().ready() else {
    return Ok(None);
  };
  let Ok(reg_val) = JsFuture::from(ready_promise).await else {
    return Ok(None);
  };
  let Ok(reg) = reg_val.dyn_into::<web_sys::ServiceWorkerRegistration>() else {
    return Ok(None);
  };
  let Ok(push_mgr) = reg.push_manager() else {
    return Ok(None);
  };
  let Ok(get_promise) = push_mgr.get_subscription() else {
    return Ok(None);
  };
  let Ok(sub_val) = JsFuture::from(get_promise).await else {
    return Ok(None);
  };
  if sub_val.is_null() || sub_val.is_undefined() {
    return Ok(None);
  }
  let Ok(sub) = sub_val.dyn_into::<web_sys::PushSubscription>() else {
    return Ok(None);
  };
  let endpoint = sub.endpoint();
  if let Ok(unsub_promise) = sub.unsubscribe() {
    let _ = JsFuture::from(unsub_promise).await;
  }
  Ok(Some(endpoint))
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn subscribe_browser_push(
  _vapid_public_key: &str,
  _label: String,
) -> Result<WebPushSubscribeRequest, String> {
  Err("Web Push subscriptions are managed inside the Web / PWA browser client.".to_string())
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn unsubscribe_browser_push() -> Result<Option<String>, String> {
  Ok(None)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn decodes_base64url_vapid_keys_and_rejects_malformed_input() {
    let sample = "BEl62iUYgUivxIkv69yViEuiBIa-Ib9-SkvMeAtA3LFgDzkrxZJjSgSnfckjBJuBkr3qBUYIHBQFLXYp5Nksh8U";
    let decoded = decode_base64url(sample);
    assert!(decoded.is_ok());
    assert_eq!(decoded.as_ref().map(Vec::len), Ok(65));
    assert_eq!(decoded.as_ref().ok().and_then(|b| b.first().copied()), Some(0x04));
    assert!(decode_base64url("").is_err());
    assert!(decode_base64url("@@@").is_err());
  }
}
