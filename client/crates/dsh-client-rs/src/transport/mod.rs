use std::future::Future;
use std::time::Duration;

#[cfg(not(target_arch = "wasm32"))]
mod native;
#[cfg(not(target_arch = "wasm32"))]
pub mod proxy;
#[cfg(target_arch = "wasm32")]
mod wasm;

#[cfg(not(target_arch = "wasm32"))]
pub use native::{WsReceiver, WsSender, connect_ws};
#[cfg(not(target_arch = "wasm32"))]
pub use proxy::resolve_http_proxy;
#[cfg(target_arch = "wasm32")]
pub use wasm::{WsReceiver, WsSender, connect_ws};

/// Normalized inbound WebSocket events produced by both Native and WASM transports.
#[derive(Debug)]
pub enum WsInbound {
  Text(String),
  Ping(Vec<u8>),
  Closed(Option<String>),
}

/// Spawn a background task on the active platform runtime.
#[cfg(not(target_arch = "wasm32"))]
pub fn spawn_task<F>(future: F)
where
  F: Future<Output = ()> + Send + 'static,
{
  tokio::spawn(future);
}

#[cfg(target_arch = "wasm32")]
pub fn spawn_task<F>(future: F)
where
  F: Future<Output = ()> + 'static,
{
  wasm_bindgen_futures::spawn_local(future);
}

/// Sleep asynchronously for `duration` on either Native or WASM.
#[cfg(not(target_arch = "wasm32"))]
pub async fn sleep(duration: Duration) {
  tokio::time::sleep(duration).await;
}

#[cfg(target_arch = "wasm32")]
pub async fn sleep(duration: Duration) {
  let millis = duration.as_millis().min(u128::from(u32::MAX)) as u32;
  gloo_timers::future::TimeoutFuture::new(millis).await;
}
