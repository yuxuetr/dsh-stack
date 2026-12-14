use std::collections::HashMap;
use std::marker::PhantomData;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use futures_channel::mpsc;
use futures_core::Stream;
use futures_util::{FutureExt, StreamExt, select_biased};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::{oneshot, watch};
use uuid::Uuid;

use crate::config::ConnectionConfig;
use crate::error::{DshError, Result};
use crate::protocol::{
  MuxClientMessage, MuxServerMessage, REMOTE_EVENT_STREAM_ENDPOINT, RemotePayload,
  validate_endpoint,
};
use crate::transport::{WsInbound, WsReceiver, WsSender, connect_ws, sleep, spawn_task};

/// Observable lifecycle state of the shared `/api/remote.mux` WebSocket connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionState {
  Disconnected,
  Connecting,
  Connected { generation: u64 },
  Reconnecting { attempt: u32, last_error: String },
  Failed { error: String },
  Closed,
}

enum ActorCommand {
  Start,
  OpenStream {
    stream_id: String,
    endpoint: String,
    payload: RemotePayload,
    tx: mpsc::UnboundedSender<Result<Value>>,
    reply: oneshot::Sender<Result<()>>,
  },
  SendUplink {
    stream_id: String,
    value: Option<Value>,
  },
  EndUplink {
    stream_id: String,
  },
  CancelStream {
    stream_id: String,
  },
  ReconnectNow,
  Close,
}

/// Sender half for bidirectional streams (such as `terminal/attach`).
#[derive(Debug, Clone)]
pub struct UplinkSender {
  stream_id: String,
  cmd_tx: mpsc::UnboundedSender<ActorCommand>,
}

impl UplinkSender {
  /// Push one JSON-serializable uplink item on this logical stream.
  pub fn send<T: serde::Serialize>(&self, item: &T) -> Result<()> {
    let value = serde_json::to_value(item)?;
    self
      .cmd_tx
      .unbounded_send(ActorCommand::SendUplink {
        stream_id: self.stream_id.clone(),
        value: Some(value),
      })
      .map_err(|_| DshError::Closed("mux actor is closed".to_string()))
  }

  /// Signal uplink half-close (`{ type: "end", streamId }`).
  pub fn end(&self) -> Result<()> {
    self
      .cmd_tx
      .unbounded_send(ActorCommand::EndUplink {
        stream_id: self.stream_id.clone(),
      })
      .map_err(|_| DshError::Closed("mux actor is closed".to_string()))
  }
}

/// Typed logical stream multiplexed over `/api/remote.mux`.
/// Automatically sends `{ type: "cancel", streamId }` when dropped before terminal `end`/`error`.
pub struct LogicalStream<T> {
  stream_id: String,
  rx: mpsc::UnboundedReceiver<Result<Value>>,
  cmd_tx: mpsc::UnboundedSender<ActorCommand>,
  terminal: bool,
  _marker: PhantomData<fn() -> T>,
}

impl<T> LogicalStream<T> {
  pub fn stream_id(&self) -> &str {
    &self.stream_id
  }

  /// Explicitly cancel this logical stream immediately.
  pub fn cancel(mut self) {
    if !self.terminal {
      self.terminal = true;
      let _ = self.cmd_tx.unbounded_send(ActorCommand::CancelStream {
        stream_id: self.stream_id.clone(),
      });
    }
  }
}

impl<T: DeserializeOwned> LogicalStream<T> {
  /// Await the next decoded frame (`None` on clean stream end).
  pub async fn next_item(&mut self) -> Option<Result<T>> {
    self.next().await
  }
}

impl<T: DeserializeOwned> Stream for LogicalStream<T> {
  type Item = Result<T>;

  fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
    match Pin::new(&mut self.rx).poll_next(cx) {
      Poll::Pending => Poll::Pending,
      Poll::Ready(None) => {
        self.terminal = true;
        Poll::Ready(None)
      }
      Poll::Ready(Some(Ok(val))) => match serde_json::from_value::<T>(val) {
        Ok(decoded) => Poll::Ready(Some(Ok(decoded))),
        Err(err) => Poll::Ready(Some(Err(DshError::Json(err)))),
      },
      Poll::Ready(Some(Err(err))) => {
        self.terminal = true;
        Poll::Ready(Some(Err(err)))
      }
    }
  }
}

impl<T> Drop for LogicalStream<T> {
  fn drop(&mut self) {
    if !self.terminal {
      let _ = self.cmd_tx.unbounded_send(ActorCommand::CancelStream {
        stream_id: self.stream_id.clone(),
      });
    }
  }
}

/// Shared handle to one background `/api/remote.mux` WebSocket multiplexer.
#[derive(Clone)]
pub struct MuxClient {
  config: Arc<ConnectionConfig>,
  cmd_tx: mpsc::UnboundedSender<ActorCommand>,
  state_rx: watch::Receiver<ConnectionState>,
}

impl MuxClient {
  /// Create a new mux client and spawn its background supervisor task.
  /// Call [`Self::connect`] or [`Self::open_stream`] to initiate the physical socket.
  pub fn new(config: Arc<ConnectionConfig>) -> Self {
    let (cmd_tx, cmd_rx) = mpsc::unbounded();
    let (state_tx, state_rx) = watch::channel(ConnectionState::Disconnected);
    let actor = MuxActor {
      config: Arc::clone(&config),
      cmd_rx,
      state_tx,
      generation: 0,
    };
    spawn_task(actor.run());
    Self {
      config,
      cmd_tx,
      state_rx,
    }
  }

  /// Current connection state snapshot.
  pub fn state(&self) -> ConnectionState {
    self.state_rx.borrow().clone()
  }

  /// Subscribe to connection state transitions (ideal for Dioxus UI status indicators).
  pub fn subscribe_state(&self) -> watch::Receiver<ConnectionState> {
    self.state_rx.clone()
  }

  /// Start connecting and wait until the WebSocket reaches `Connected` (or fails/times out).
  pub async fn connect(&self) -> Result<u64> {
    let _ = self.cmd_tx.unbounded_send(ActorCommand::Start);
    self.wait_until_connected().await
  }

  /// Drop any current socket or backoff timer and reconnect immediately.
  pub fn reconnect_now(&self) {
    let _ = self.cmd_tx.unbounded_send(ActorCommand::ReconnectNow);
  }

  /// Permanently close the mux socket and stop automatic reconnection.
  pub fn close(&self) {
    let _ = self.cmd_tx.unbounded_send(ActorCommand::Close);
  }

  /// Open one typed logical stream on `/api/remote.mux`.
  pub async fn open_stream<T: DeserializeOwned>(
    &self,
    endpoint: &str,
    args: Value,
  ) -> Result<(LogicalStream<T>, UplinkSender)> {
    if endpoint != REMOTE_EVENT_STREAM_ENDPOINT {
      validate_endpoint(endpoint)?;
    }
    let payload = RemotePayload::from_args(args)?;
    let _ = self.cmd_tx.unbounded_send(ActorCommand::Start);
    self.wait_until_connected().await?;

    let stream_id = Uuid::new_v4().to_string();
    let (tx, rx) = mpsc::unbounded();
    let (reply_tx, reply_rx) = oneshot::channel();
    self
      .cmd_tx
      .unbounded_send(ActorCommand::OpenStream {
        stream_id: stream_id.clone(),
        endpoint: endpoint.to_string(),
        payload,
        tx,
        reply: reply_tx,
      })
      .map_err(|_| DshError::Closed("mux actor is closed".to_string()))?;

    reply_rx
      .await
      .map_err(|_| DshError::Closed("mux actor dropped open reply".to_string()))??;

    let stream = LogicalStream {
      stream_id: stream_id.clone(),
      rx,
      cmd_tx: self.cmd_tx.clone(),
      terminal: false,
      _marker: PhantomData,
    };
    let uplink = UplinkSender {
      stream_id,
      cmd_tx: self.cmd_tx.clone(),
    };
    Ok((stream, uplink))
  }

  async fn wait_until_connected(&self) -> Result<u64> {
    let mut rx = self.state_rx.clone();
    match &*rx.borrow() {
      ConnectionState::Connected { generation } => return Ok(*generation),
      ConnectionState::Closed => {
        return Err(DshError::Closed("mux client is closed".to_string()));
      }
      ConnectionState::Failed { error } => {
        return Err(DshError::CarrierLost(error.clone()));
      }
      _ => {}
    }

    let timeout = sleep(self.config.reconnect_policy().open_wait_timeout).fuse();
    futures_util::pin_mut!(timeout);

    loop {
      let step = {
        let changed = rx.changed().fuse();
        futures_util::pin_mut!(changed);
        select_biased! {
          res = changed => Some(res),
          _ = timeout => None,
        }
      };
      match step {
        Some(Ok(())) => match &*rx.borrow() {
          ConnectionState::Connected { generation } => return Ok(*generation),
          ConnectionState::Closed => {
            return Err(DshError::Closed("mux client is closed".to_string()));
          }
          ConnectionState::Failed { error } => {
            return Err(DshError::CarrierLost(error.clone()));
          }
          _ => {}
        },
        Some(Err(_)) => {
          return Err(DshError::Closed("mux state channel closed".to_string()));
        }
        None => {
          return Err(DshError::CarrierLost(format!(
            "timed out waiting for /api/remote.mux connection (state: {:?})",
            *rx.borrow()
          )));
        }
      }
    }
  }
}

enum ConnectedExit {
  Lost(String),
  ReconnectNow,
  Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BackoffExit {
  Elapsed,
  ReconnectNow,
  Closed,
}

struct MuxActor {
  config: Arc<ConnectionConfig>,
  cmd_rx: mpsc::UnboundedReceiver<ActorCommand>,
  state_tx: watch::Sender<ConnectionState>,
  generation: u64,
}

impl MuxActor {
  async fn run(mut self) {
    // Wait lazily for the first `Start` or `ReconnectNow` command before dialing.
    let mut started = false;
    while !started {
      match self.cmd_rx.next().await {
        Some(ActorCommand::Start | ActorCommand::ReconnectNow) => started = true,
        Some(ActorCommand::OpenStream { reply, .. }) => {
          let _ = reply.send(Err(DshError::CarrierLost(
            "mux socket is not connected yet".to_string(),
          )));
          started = true;
        }
        Some(ActorCommand::Close) | None => {
          let _ = self.state_tx.send(ConnectionState::Closed);
          return;
        }
        Some(_) => {}
      }
    }

    let mut attempt: u32 = 0;

    loop {
      if attempt == 0 {
        let _ = self.state_tx.send(ConnectionState::Connecting);
      }

      match connect_ws(&self.config).await {
        Ok((ws_tx, ws_rx)) => {
          self.generation = self.generation.saturating_add(1);
          let _ = self.state_tx.send(ConnectionState::Connected {
            generation: self.generation,
          });
          match self.run_connected(ws_tx, ws_rx).await {
            ConnectedExit::Closed => {
              let _ = self.state_tx.send(ConnectionState::Closed);
              return;
            }
            ConnectedExit::ReconnectNow => {
              attempt = 0;
              continue;
            }
            ConnectedExit::Lost(reason) => {
              let policy = self.config.reconnect_policy();
              if !policy.enabled {
                let _ = self.state_tx.send(ConnectionState::Failed { error: reason });
                if !self.wait_for_manual_restart().await {
                  let _ = self.state_tx.send(ConnectionState::Closed);
                  return;
                }
                attempt = 0;
                continue;
              }
              attempt = 1;
              let _ = self.state_tx.send(ConnectionState::Reconnecting {
                attempt,
                last_error: reason,
              });
              match self.wait_backoff(policy.delay_for_attempt(attempt)).await {
                BackoffExit::Closed => {
                  let _ = self.state_tx.send(ConnectionState::Closed);
                  return;
                }
                BackoffExit::ReconnectNow => {
                  attempt = 0;
                }
                BackoffExit::Elapsed => {}
              }
            }
          }
        }
        Err(err) => {
          let message = err.to_string();
          let policy = self.config.reconnect_policy();
          // Non-retryable auth/origin rejection (HTTP 401/403) must fail fast instead of spinning.
          if !policy.enabled || err.is_auth_rejected() {
            let _ = self.state_tx.send(ConnectionState::Failed { error: message });
            if !self.wait_for_manual_restart().await {
              let _ = self.state_tx.send(ConnectionState::Closed);
              return;
            }
            attempt = 0;
            continue;
          }
          attempt = attempt.saturating_add(1);
          let _ = self.state_tx.send(ConnectionState::Reconnecting {
            attempt,
            last_error: message,
          });
          match self.wait_backoff(policy.delay_for_attempt(attempt)).await {
            BackoffExit::Closed => {
              let _ = self.state_tx.send(ConnectionState::Closed);
              return;
            }
            BackoffExit::ReconnectNow => {
              attempt = 0;
            }
            BackoffExit::Elapsed => {}
          }
        }
      }
    }
  }

  async fn run_connected(
    &mut self,
    mut ws_tx: WsSender,
    mut ws_rx: WsReceiver,
  ) -> ConnectedExit {
    let mut active_streams: HashMap<String, mpsc::UnboundedSender<Result<Value>>> = HashMap::new();

    let exit = loop {
      let inbound = ws_rx.recv().fuse();
      let cmd = self.cmd_rx.next().fuse();
      futures_util::pin_mut!(inbound, cmd);

      select_biased! {
        ws_msg = inbound => {
          match ws_msg {
            Ok(WsInbound::Ping(payload)) => {
              if let Err(err) = ws_tx.send_pong(payload).await {
                break ConnectedExit::Lost(err.to_string());
              }
            }
            Ok(WsInbound::Text(text)) => {
              match serde_json::from_str::<MuxServerMessage>(&text) {
                Ok(MuxServerMessage::Item { stream_id, value }) => {
                  let dropped = match active_streams.get(&stream_id) {
                    Some(tx) => tx.unbounded_send(Ok(value)).is_err(),
                    None => false,
                  };
                  if dropped {
                    active_streams.remove(&stream_id);
                    if let Ok(cancel_json) =
                      serde_json::to_string(&MuxClientMessage::Cancel { stream_id })
                      && let Err(err) = ws_tx.send_text(cancel_json).await
                    {
                      break ConnectedExit::Lost(err.to_string());
                    }
                  }
                }
                Ok(MuxServerMessage::End { stream_id }) => {
                  active_streams.remove(&stream_id);
                }
                Ok(MuxServerMessage::Error { stream_id, error }) => {
                  if let Some(tx) = active_streams.remove(&stream_id) {
                    let _ = tx.unbounded_send(Err(error.into_error()));
                  }
                }
                Err(err) => {
                  break ConnectedExit::Lost(format!("invalid server mux frame: {err}"));
                }
              }
            }
            Ok(WsInbound::Closed(reason)) => {
              let detail = reason.unwrap_or_else(|| "websocket closed by server".to_string());
              break ConnectedExit::Lost(detail);
            }
            Err(err) => {
              break ConnectedExit::Lost(err.to_string());
            }
          }
        }
        next_cmd = cmd => {
          match next_cmd {
            Some(ActorCommand::Start) => {}
            Some(ActorCommand::OpenStream { stream_id, endpoint, payload, tx, reply }) => {
              let msg = MuxClientMessage::Open {
                stream_id: stream_id.clone(),
                endpoint,
                payload,
              };
              match serde_json::to_string(&msg) {
                Ok(json) => {
                  active_streams.insert(stream_id.clone(), tx);
                  if let Err(err) = ws_tx.send_text(json).await {
                    active_streams.remove(&stream_id);
                    let reason = err.to_string();
                    let _ = reply.send(Err(err));
                    break ConnectedExit::Lost(reason);
                  }
                  let _ = reply.send(Ok(()));
                }
                Err(err) => {
                  let _ = reply.send(Err(DshError::Json(err)));
                }
              }
            }
            Some(ActorCommand::SendUplink { stream_id, value }) => {
              if active_streams.contains_key(&stream_id)
                && let Ok(json) = serde_json::to_string(&MuxClientMessage::Item { stream_id, value })
                && let Err(err) = ws_tx.send_text(json).await
              {
                break ConnectedExit::Lost(err.to_string());
              }
            }
            Some(ActorCommand::EndUplink { stream_id }) => {
              if active_streams.contains_key(&stream_id)
                && let Ok(json) = serde_json::to_string(&MuxClientMessage::End { stream_id })
                && let Err(err) = ws_tx.send_text(json).await
              {
                break ConnectedExit::Lost(err.to_string());
              }
            }
            Some(ActorCommand::CancelStream { stream_id }) => {
              if active_streams.remove(&stream_id).is_some()
                && let Ok(json) = serde_json::to_string(&MuxClientMessage::Cancel { stream_id })
                && let Err(err) = ws_tx.send_text(json).await
              {
                break ConnectedExit::Lost(err.to_string());
              }
            }
            Some(ActorCommand::ReconnectNow) => {
              break ConnectedExit::ReconnectNow;
            }
            Some(ActorCommand::Close) | None => {
              break ConnectedExit::Closed;
            }
          }
        }
      }
    };

    // Notify every open logical stream on this physical generation before tearing down.
    let fail_reason = match &exit {
      ConnectedExit::Lost(reason) => Some(DshError::CarrierLost(reason.clone())),
      ConnectedExit::ReconnectNow => Some(DshError::CarrierLost("reconnect requested".to_string())),
      ConnectedExit::Closed => Some(DshError::Closed("mux client closed".to_string())),
    };
    if let Some(template) = fail_reason {
      for (_, tx) in active_streams.drain() {
        let err = match &template {
          DshError::CarrierLost(msg) => DshError::CarrierLost(msg.clone()),
          DshError::Closed(msg) => DshError::Closed(msg.clone()),
          _ => DshError::CarrierLost(template.to_string()),
        };
        let _ = tx.unbounded_send(Err(err));
      }
    }
    ws_tx.close().await;
    exit
  }

  /// Wait for `delay` while staying responsive to `ReconnectNow`, `OpenStream`, and `Close`.
  async fn wait_backoff(&mut self, delay: std::time::Duration) -> BackoffExit {
    let timer = sleep(delay).fuse();
    futures_util::pin_mut!(timer);

    loop {
      let cmd = self.cmd_rx.next().fuse();
      futures_util::pin_mut!(cmd);
      select_biased! {
        _ = timer => return BackoffExit::Elapsed,
        next_cmd = cmd => {
          match next_cmd {
            Some(ActorCommand::ReconnectNow) => return BackoffExit::ReconnectNow,
            Some(ActorCommand::Close) | None => return BackoffExit::Closed,
            Some(ActorCommand::OpenStream { reply, .. }) => {
              let _ = reply.send(Err(DshError::CarrierLost(
                "mux socket is reconnecting".to_string(),
              )));
            }
            Some(_) => {}
          }
        }
      }
    }
  }

  /// When reconnect is disabled, wait until caller explicitly invokes `ReconnectNow` or `Close`.
  async fn wait_for_manual_restart(&mut self) -> bool {
    while let Some(cmd) = self.cmd_rx.next().await {
      match cmd {
        ActorCommand::ReconnectNow | ActorCommand::Start => return true,
        ActorCommand::Close => return false,
        ActorCommand::OpenStream { reply, .. } => {
          let _ = reply.send(Err(DshError::CarrierLost(
            "mux socket is disconnected".to_string(),
          )));
        }
        _ => {}
      }
    }
    false
  }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
  use super::*;
  use std::time::{Duration, Instant};

  #[tokio::test]
  async fn reconnect_now_interrupts_long_backoff_immediately_and_resets_attempt() {
    let (cmd_tx, cmd_rx) = mpsc::unbounded();
    let (state_tx, _state_rx) = watch::channel(ConnectionState::Disconnected);
    let cfg = Arc::new(ConnectionConfig::new("http://127.0.0.1:9", None).expect("config"));
    let mut actor = MuxActor {
      config: cfg,
      cmd_rx,
      state_tx,
      generation: 0,
    };

    let started = Instant::now();
    tokio::spawn(async move {
      tokio::time::sleep(Duration::from_millis(30)).await;
      let _ = cmd_tx.unbounded_send(ActorCommand::ReconnectNow);
    });

    let outcome = actor.wait_backoff(Duration::from_secs(30)).await;
    assert_eq!(outcome, BackoffExit::ReconnectNow);
    assert!(
      started.elapsed() < Duration::from_secs(1),
      "expected immediate wakeup on ReconnectNow, took {:?}",
      started.elapsed()
    );
  }
}
