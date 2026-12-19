use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use dsh_client_rs::{
  ApprovalOutcome, ConnectionConfig, ConnectionState, DshClient, DshError, ReconnectPolicy,
  RemoteEventDownlinkFrame, SessionListRequest, TerminalFrame, TerminalInput,
  WorkspaceByteReadOptions,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::Mutex;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};

const TEST_TOKEN: &str = "test-bearer-token-0123456789abcdef0123456789";

fn test_http_client() -> reqwest::Client {
  reqwest::Client::builder()
    .no_proxy()
    .build()
    .expect("test reqwest client")
}

/// Minimal HTTP/1.1 test server handling /healthz, /api/* unary JSON & multipart, and uploadFileBinary.
async fn spawn_mock_http_server(
  recorded_event_results: Arc<Mutex<Vec<Value>>>,
) -> (String, tokio::task::JoinHandle<()>) {
  let listener = TcpListener::bind("127.0.0.1:0")
    .await
    .expect("bind mock http listener");
  let addr = listener.local_addr().expect("local addr");
  let base_url = format!("http://{addr}");

  let handle = tokio::spawn(async move {
    loop {
      let Ok((mut socket, _)) = listener.accept().await else {
        break;
      };
      let recorded = Arc::clone(&recorded_event_results);
      tokio::spawn(async move {
        let mut buf = Vec::new();
        let mut tmp = [0u8; 4096];
        let header_end;
        loop {
          let n = match socket.read(&mut tmp).await {
            Ok(0) | Err(_) => return,
            Ok(n) => n,
          };
          buf.extend_from_slice(&tmp[..n]);
          if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            header_end = pos + 4;
            break;
          }
        }
        let header_text = String::from_utf8_lossy(&buf[..header_end]).to_string();
        let mut lines = header_text.lines();
        let request_line = lines.next().unwrap_or("");
        let mut parts = request_line.split_whitespace();
        let method = parts.next().unwrap_or("");
        let target = parts.next().unwrap_or("/");

        let mut content_length = 0usize;
        let mut auth_header = None;
        for line in lines {
          if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
              content_length = v.trim().parse().unwrap_or(0);
            } else if k.trim().eq_ignore_ascii_case("authorization") {
              auth_header = Some(v.trim().to_string());
            }
          }
        }
        while buf.len() < header_end + content_length {
          let n = match socket.read(&mut tmp).await {
            Ok(0) | Err(_) => return,
            Ok(n) => n,
          };
          buf.extend_from_slice(&tmp[..n]);
        }
        let body = &buf[header_end..header_end + content_length];

        let expected_auth = format!("Bearer {TEST_TOKEN}");

        if method == "GET" && target == "/healthz" {
          write_http_response(
            &mut socket,
            "200 OK",
            "application/json",
            br#"{"ok":true,"ready":true,"mode":"api-server"}"#,
          )
          .await;
          return;
        }

        if auth_header.as_deref() != Some(expected_auth.as_str()) {
          write_http_response(&mut socket, "401 Unauthorized", "text/plain", b"unauthorized").await;
          return;
        }

        if method == "POST" && target.starts_with("/api/session/uploadFileBinary?") {
          let resp = json!({
            "ok": true,
            "value": {
              "receiptId": format!("rcpt-len-{}", body.len()),
              "file": { "bytes": body.len() }
            }
          });
          write_http_response(
            &mut socket,
            "200 OK",
            "application/json; charset=utf-8",
            resp.to_string().as_bytes(),
          )
          .await;
          return;
        }

        if method == "POST" && target.starts_with("/api/") {
          let req_json: Value = match serde_json::from_slice(body) {
            Ok(v) => v,
            Err(_) => {
              write_http_response(&mut socket, "400 Bad Request", "text/plain", b"bad json").await;
              return;
            }
          };
          let rpc_id = req_json["rpcId"].as_str().unwrap_or("").to_string();
          let rpc_method = req_json["method"].as_str().unwrap_or("");
          let args = &req_json["payload"]["args"];

          match rpc_method {
            "session/list" => {
              assert!(
                args.get("_request").is_some(),
                "session/list must send _request key"
              );
              let resp = json!({
                "type": "server-response",
                "rpcId": rpc_id,
                "result": {
                  "ok": true,
                  "value": { "items": [] }
                }
              });
              write_http_response(
                &mut socket,
                "200 OK",
                "application/json",
                resp.to_string().as_bytes(),
              )
              .await;
            }
            "workspaceFiles/readBytes" => {
              assert_eq!(args["workspaceFileScopeId"], "sess-1");
              let boundary = "dshMockBoundary99";
              let meta = json!({
                "type": "server-response",
                "rpcId": rpc_id,
                "result": {
                  "ok": true,
                  "value": {
                    "absolutePath": "/workspaces/demo/bin.dat",
                    "version": "ver-42",
                    "bytes": 6,
                    "offset": 0,
                    "data": null,
                    "eof": true
                  }
                },
                "attachments": [
                  { "path": ["data"], "codec": "bytes", "part": "bytes-0" }
                ]
              });
              let mut mp = Vec::new();
              mp.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
              mp.extend_from_slice(b"Content-Disposition: form-data; name=\"metadata\"\r\n\r\n");
              mp.extend_from_slice(meta.to_string().as_bytes());
              mp.extend_from_slice(format!("\r\n--{boundary}\r\n").as_bytes());
              mp.extend_from_slice(
                b"Content-Disposition: form-data; name=\"bytes-0\"\r\nContent-Type: application/octet-stream\r\n\r\n",
              );
              mp.extend_from_slice(b"\x00\x01\r\n\xfe\xff");
              mp.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
              let ct = format!("multipart/form-data; boundary={boundary}");
              write_http_response(&mut socket, "200 OK", &ct, &mp).await;
            }
            "$events/result" => {
              recorded.lock().await.push(args.clone());
              let resp = json!({
                "type": "server-response",
                "rpcId": rpc_id,
                "result": { "ok": true }
              });
              write_http_response(
                &mut socket,
                "200 OK",
                "application/json",
                resp.to_string().as_bytes(),
              )
              .await;
            }
            "test/fail" => {
              let resp = json!({
                "type": "server-response",
                "rpcId": rpc_id,
                "result": {
                  "ok": false,
                  "error": {
                    "code": "session/not-found",
                    "message": "no such session",
                    "details": { "sessionId": "missing" }
                  }
                }
              });
              write_http_response(
                &mut socket,
                "200 OK",
                "application/json",
                resp.to_string().as_bytes(),
              )
              .await;
            }
            _ => {
              write_http_response(&mut socket, "404 Not Found", "text/plain", b"not found").await;
            }
          }
          return;
        }

        write_http_response(&mut socket, "404 Not Found", "text/plain", b"not found").await;
      });
    }
  });

  (base_url, handle)
}

async fn write_http_response(
  socket: &mut tokio::net::TcpStream,
  status: &str,
  content_type: &str,
  body: &[u8],
) {
  let headers = format!(
    "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
    body.len()
  );
  let _ = socket.write_all(headers.as_bytes()).await;
  let _ = socket.write_all(body).await;
  let _ = socket.shutdown().await;
}

#[tokio::test]
async fn http_unary_auth_multipart_and_upload_roundtrip() {
  let recorded = Arc::new(Mutex::new(Vec::new()));
  let (base_url, server_handle) = spawn_mock_http_server(Arc::clone(&recorded)).await;

  // Unauthenticated client gets 401 on /api/* but 200 on /healthz.
  let unauth_cfg = ConnectionConfig::new(&base_url, None).expect("config");
  let unauth = DshClient::with_http_client(unauth_cfg, test_http_client());
  let health = unauth.healthz().await.expect("healthz");
  assert!(health.ok && health.ready);
  assert_eq!(health.mode.as_deref(), Some("api-server"));

  let err = unauth
    .list_sessions(SessionListRequest::default())
    .await
    .expect_err("must reject without token");
  assert!(matches!(err, DshError::HttpStatus { status: 401, .. }));

  // Authenticated client tests unary JSON, RPC failure, multipart bytes, upload, and $events/result.
  let cfg = ConnectionConfig::new(&base_url, Some(TEST_TOKEN.to_string())).expect("config");
  let client = DshClient::with_http_client(cfg, test_http_client());

  let list = client
    .list_sessions(SessionListRequest::default())
    .await
    .expect("session/list");
  assert!(list.items.is_empty());

  let rpc_err = client
    .call_raw::<Value>("test/fail", json!({}))
    .await
    .expect_err("must return RPC error");
  assert_eq!(rpc_err.rpc_code(), Some("session/not-found"));

  let file_bytes = client
    .read_workspace_file_bytes("sess-1", "bin.dat", WorkspaceByteReadOptions::default())
    .await
    .expect("readBytes multipart");
  assert_eq!(file_bytes.version, "ver-42");
  assert_eq!(file_bytes.data, b"\x00\x01\r\n\xfe\xff");

  let receipt = client
    .upload_file("sess-1", b"hello-attachment".to_vec(), Some("note.txt"))
    .await
    .expect("upload_file");
  assert_eq!(receipt.receipt_id, "rcpt-len-16");

  client
    .answer_approval("client-1", "event-9", ApprovalOutcome::AllowedOnce)
    .await
    .expect("answer_approval");
  let results = recorded.lock().await;
  assert_eq!(results.len(), 1);
  assert_eq!(
    results[0],
    json!({
      "clientId": "client-1",
      "eventId": "event-9",
      "outcome": { "kind": "result", "value": "allowed-once" }
    })
  );

  client.close();
  unauth.close();
  server_handle.abort();
}

#[tokio::test]
async fn mux_streams_ping_pong_bidirectional_cancel_and_auto_reconnect() {
  let listener = TcpListener::bind("127.0.0.1:0")
    .await
    .expect("bind mock ws listener");
  let addr = listener.local_addr().expect("ws local addr");
  let base_url = format!("http://{addr}");

  let connection_count = Arc::new(AtomicUsize::new(0));
  let pong_received = Arc::new(AtomicUsize::new(0));
  let cancel_received = Arc::new(AtomicUsize::new(0));

  let conn_counter = Arc::clone(&connection_count);
  let pong_counter = Arc::clone(&pong_received);
  let cancel_counter = Arc::clone(&cancel_received);

  let server = tokio::spawn(async move {
    loop {
      let Ok((stream, _)) = listener.accept().await else {
        break;
      };
      let conn_num = conn_counter.fetch_add(1, Ordering::SeqCst) + 1;
      let pong_counter = Arc::clone(&pong_counter);
      let cancel_counter = Arc::clone(&cancel_counter);

      tokio::spawn(async move {
        let ws = tokio_tungstenite::accept_hdr_async(
          stream,
          |req: &Request, resp: Response| -> std::result::Result<Response, ErrorResponse> {
            assert_eq!(req.uri().path(), "/api/remote.mux");
            let auth = req
              .headers()
              .get("authorization")
              .and_then(|v| v.to_str().ok());
            assert_eq!(auth, Some(format!("Bearer {TEST_TOKEN}").as_str()));
            Ok(resp)
          },
        )
        .await
        .expect("ws handshake");

        let (mut sink, mut rx) = ws.split();
        // Send a server Ping immediately to verify client Pong handling.
        sink
          .send(Message::Ping(b"hb".to_vec().into()))
          .await
          .expect("send ping");

        while let Some(Ok(msg)) = rx.next().await {
          match msg {
            Message::Pong(_) => {
              pong_counter.fetch_add(1, Ordering::SeqCst);
            }
            Message::Text(text) => {
              let frame: Value = serde_json::from_str(&text).expect("valid client mux json");
              let ftype = frame["type"].as_str().unwrap_or("");
              let stream_id = frame["streamId"].as_str().unwrap_or("").to_string();

              match ftype {
                "open" => {
                  let endpoint = frame["endpoint"].as_str().unwrap_or("");
                  if endpoint == "$events" {
                    let ready = json!({
                      "type": "item",
                      "streamId": stream_id,
                      "value": {
                        "type": "ready",
                        "clientId": format!("gen-{conn_num}"),
                        "host": { "home": "/root" }
                      }
                    });
                    sink
                      .send(Message::Text(ready.to_string().into()))
                      .await
                      .expect("send ready");

                    if conn_num == 1 {
                      let wf = json!({
                        "type": "item",
                        "streamId": stream_id,
                        "value": {
                          "type": "waterfall",
                          "event": "approval/request",
                          "eventId": "ev-42",
                          "agentId": "sess-1",
                          "request": { "toolName": "shell_exec", "reason": "run ls" }
                        }
                      });
                      sink
                        .send(Message::Text(wf.to_string().into()))
                        .await
                        .expect("send waterfall");
                    }
                  } else if endpoint == "terminal/attach" {
                    let out = json!({
                      "type": "item",
                      "streamId": stream_id,
                      "value": { "type": "output", "sequence": 1, "data": "welcome\n" }
                    });
                    sink
                      .send(Message::Text(out.to_string().into()))
                      .await
                      .expect("send terminal output");
                  } else if endpoint == "test/drop" {
                    // Simulate unexpected physical connection drop.
                    let _ = sink.send(Message::Close(None)).await;
                    break;
                  }
                }
                "item" => {
                  let data = frame["value"]["data"].as_str().unwrap_or("");
                  let echo = json!({
                    "type": "item",
                    "streamId": stream_id,
                    "value": { "type": "output", "sequence": 2, "data": format!("echo:{data}") }
                  });
                  sink
                    .send(Message::Text(echo.to_string().into()))
                    .await
                    .expect("send echo");
                }
                "cancel" => {
                  cancel_counter.fetch_add(1, Ordering::SeqCst);
                }
                _ => {}
              }
            }
            Message::Close(_) => break,
            _ => {}
          }
        }
      });
    }
  });

  let cfg = ConnectionConfig::new(&base_url, Some(TEST_TOKEN.to_string()))
    .expect("config")
    .with_reconnect_policy(ReconnectPolicy {
      enabled: true,
      initial_delay: Duration::from_millis(50),
      max_delay: Duration::from_millis(200),
      open_wait_timeout: Duration::from_secs(5),
    });
  let client = DshClient::with_http_client(cfg, test_http_client());

  let gen1 = client.connect().await.expect("connect gen 1");
  assert_eq!(gen1, 1);

  // Open $events and receive ready + approval waterfall.
  let mut events = client.open_events().await.expect("open $events");
  let first = events.next_item().await.expect("ready").expect("ok ready");
  match first {
    RemoteEventDownlinkFrame::Ready { client_id, host } => {
      assert_eq!(client_id, "gen-1");
      assert_eq!(host.home, "/root");
    }
    other => panic!("unexpected frame: {other:?}"),
  }
  let second = events
    .next_item()
    .await
    .expect("waterfall")
    .expect("ok waterfall");
  match second {
    RemoteEventDownlinkFrame::Waterfall {
      event,
      event_id,
      agent_id,
      request,
    } => {
      assert_eq!(event, "approval/request");
      assert_eq!(event_id, "ev-42");
      assert_eq!(agent_id, "sess-1");
      assert_eq!(request["toolName"], "shell_exec");
    }
    other => panic!("unexpected frame: {other:?}"),
  }

  // Bidirectional terminal/attach + drop-triggered cancel.
  {
    let (mut term_rx, term_tx) = client
      .attach_terminal("sess-1", "term-1")
      .await
      .expect("attach terminal");
    let frame1 = term_rx.next_item().await.expect("frame1").expect("ok");
    assert!(matches!(frame1, TerminalFrame::Output { data, .. } if data == "welcome\n"));

    term_tx
      .send(&TerminalInput::Write {
        sequence: 1,
        data: "ls\n".into(),
        typed: Some(true),
      })
      .expect("send uplink");
    let frame2 = term_rx.next_item().await.expect("frame2").expect("ok");
    assert!(matches!(frame2, TerminalFrame::Output { data, .. } if data == "echo:ls\n"));
    // Dropping term_rx here sends { type: "cancel", streamId }.
  }

  // Wait briefly for server to observe Pong and Cancel.
  tokio::time::sleep(Duration::from_millis(80)).await;
  assert!(pong_received.load(Ordering::SeqCst) >= 1, "client must answer Ping with Pong");
  assert!(cancel_received.load(Ordering::SeqCst) >= 1, "dropping LogicalStream must send cancel");

  // Trigger a physical socket drop and verify automatic reconnect to generation 2!
  let mut state_rx = client.subscribe_connection_state();
  let (_drop_rx, _) = client
    .open_raw_stream::<Value>("test/drop", json!({}))
    .await
    .expect("open drop stream");

  // Existing $events stream must observe CarrierLost.
  let lost = events
    .next_item()
    .await
    .expect("carrier lost item")
    .expect_err("must be CarrierLost");
  assert!(lost.is_carrier_lost(), "expected CarrierLost, got {lost:?}");

  // Wait for automatic reconnect to generation 2.
  let reconnected = tokio::time::timeout(Duration::from_secs(3), async {
    loop {
      if matches!(*state_rx.borrow(), ConnectionState::Connected { generation: 2 }) {
        return true;
      }
      if state_rx.changed().await.is_err() {
        return false;
      }
    }
  })
  .await
  .expect("reconnect timeout");
  assert!(reconnected, "client must automatically reconnect to generation 2");

  // Re-open $events on generation 2.
  let mut events2 = client.open_events().await.expect("open $events on gen 2");
  let ready2 = events2
    .next_item()
    .await
    .expect("ready2")
    .expect("ok ready2");
  assert!(matches!(
    ready2,
    RemoteEventDownlinkFrame::Ready { client_id, .. } if client_id == "gen-2"
  ));

  client.close();
  server.abort();
}

#[tokio::test]
async fn mux_auth_rejection_fails_fast_without_retry() {
  let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
  let addr = listener.local_addr().expect("local addr");
  let base_url = format!("http://{addr}");
  let hits = Arc::new(AtomicUsize::new(0));
  let hits_srv = Arc::clone(&hits);

  let server = tokio::spawn(async move {
    while let Ok((mut socket, _)) = listener.accept().await {
      hits_srv.fetch_add(1, Ordering::SeqCst);
      tokio::spawn(async move {
        let mut buf = [0u8; 2048];
        let _ = socket.read(&mut buf).await;
        write_http_response(
          &mut socket,
          "401 Unauthorized",
          "text/plain",
          b"invalid bearer token",
        )
        .await;
      });
    }
  });

  let cfg = ConnectionConfig::new(&base_url, None)
    .expect("config")
    .with_reconnect_policy(ReconnectPolicy {
      enabled: true,
      initial_delay: Duration::from_millis(50),
      max_delay: Duration::from_millis(200),
      open_wait_timeout: Duration::from_secs(10),
    });
  let client = DshClient::with_http_client(cfg, test_http_client());

  let start = std::time::Instant::now();
  let err = client
    .connect()
    .await
    .expect_err("401 handshake must fail fast");
  assert!(
    start.elapsed() < Duration::from_secs(2),
    "401 must fail fast without waiting for open_wait_timeout"
  );
  assert!(err.to_string().contains("HTTP 401"), "unexpected err: {err}");
  assert!(matches!(
    client.connection_state(),
    ConnectionState::Failed { .. }
  ));
  assert_eq!(
    hits.load(Ordering::SeqCst),
    1,
    "401 rejection must not trigger automatic reconnect retries"
  );

  client.close();
  server.abort();
}

#[tokio::test]
async fn clone_workspace_posts_json_with_bearer_and_maps_errors() {
  let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
  let addr = listener.local_addr().expect("local addr");
  let base_url = format!("http://{addr}");

  let server = tokio::spawn(async move {
    for _ in 0..2 {
      let (mut socket, _) = listener.accept().await.expect("accept");
      let mut buf = vec![0u8; 8192];
      let n = socket.read(&mut buf).await.expect("read");
      let raw = String::from_utf8_lossy(&buf[..n]).to_string();
      assert!(raw.starts_with("POST /api/workspace.clone HTTP/1.1"), "unexpected request: {raw}");
      assert!(raw.contains("authorization: Bearer clone-tok") || raw.contains("Authorization: Bearer clone-tok"));
      if raw.contains("\"good-repo\"") {
        let body = serde_json::json!({
          "path": "/workspaces/good-repo",
          "directoryName": "good-repo",
          "url": "https://github.com/org/good-repo.git",
          "branch": "main",
          "output": "Cloning into '/workspaces/good-repo'..."
        })
        .to_string();
        write_http_response(&mut socket, "200 OK", "application/json", body.as_bytes()).await;
      } else {
        let body = serde_json::json!({
          "error": "Target directory already exists: /workspaces/dup"
        })
        .to_string();
        write_http_response(&mut socket, "409 Conflict", "application/json", body.as_bytes()).await;
      }
    }
  });

  let cfg = ConnectionConfig::new(&base_url, Some("clone-tok".to_string())).expect("cfg");
  let client = DshClient::with_http_client(cfg, test_http_client());

  let ok = client
    .clone_workspace(dsh_client_rs::WorkspaceCloneRequest {
      url: "https://github.com/org/good-repo.git".to_string(),
      parent_dir: Some("/workspaces".to_string()),
      directory_name: Some("good-repo".to_string()),
      branch: Some("main".to_string()),
      depth: Some(1),
    })
    .await
    .expect("clone ok");
  assert_eq!(ok.path, "/workspaces/good-repo");
  assert_eq!(ok.directory_name, "good-repo");
  assert_eq!(ok.branch.as_deref(), Some("main"));

  let err = client
    .clone_workspace(dsh_client_rs::WorkspaceCloneRequest {
      url: "https://github.com/org/dup.git".to_string(),
      parent_dir: None,
      directory_name: Some("dup".to_string()),
      branch: None,
      depth: None,
    })
    .await
    .expect_err("409 expected");
  assert!(err.to_string().contains("Target directory already exists"), "unexpected err: {err}");

  client.close();
  server.abort();
}

#[tokio::test]
async fn git_read_endpoints_roundtrip_status_branches_graph_commit_and_diff() {
  let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
  let addr = listener.local_addr().expect("local addr");
  let base_url = format!("http://{addr}");

  let server = tokio::spawn(async move {
    for _ in 0..5 {
      let (mut socket, _) = listener.accept().await.expect("accept");
      let mut buf = vec![0u8; 8192];
      let n = socket.read(&mut buf).await.expect("read");
      let raw = String::from_utf8_lossy(&buf[..n]).to_string();
      let req_line = raw.lines().next().unwrap_or("");
      assert!(raw.to_ascii_lowercase().contains("authorization: bearer git-tok"));

      let body = if req_line.starts_with("GET /api/git/status?") {
        json!({
          "isGitRepo": true,
          "repoRoot": "/workspaces/demo",
          "branch": "main",
          "oid": "abcdef1234567890",
          "upstream": "origin/main",
          "ahead": 1,
          "behind": 0,
          "detached": false,
          "clean": false,
          "staged": [{ "path": "src/a.rs", "origPath": null, "status": "M" }],
          "unstaged": [],
          "untracked": ["notes.md"],
          "truncated": false
        })
      } else if req_line.starts_with("GET /api/git/branches?") {
        json!({
          "isGitRepo": true,
          "repoRoot": "/workspaces/demo",
          "current": "main",
          "locals": [{ "name": "main", "oid": "abcdef1234567890", "upstream": "origin/main", "subject": "init", "date": 1734500000, "isCurrent": true }],
          "remotes": [{ "name": "origin/main", "oid": "abcdef1234567890", "subject": "init", "date": 1734500000 }],
          "tags": [{ "name": "v0.1.0", "oid": "abcdef1234567890", "subject": "release", "date": 1734500000 }]
        })
      } else if req_line.starts_with("GET /api/git/graph?") {
        assert!(req_line.contains("branch=main"));
        assert!(req_line.contains("limit=50"));
        json!({
          "isGitRepo": true,
          "repoRoot": "/workspaces/demo",
          "headOid": "abcdef1234567890",
          "commits": [{
            "oid": "abcdef1234567890",
            "shortOid": "abcdef1",
            "parents": ["1111111111111111", "2222222222222222"],
            "authorName": "Alice",
            "authorEmail": "alice@example.com",
            "timestamp": 1734500000,
            "subject": "Merge branch feat into main",
            "refs": [{ "kind": "local", "name": "main", "isHead": true }]
          }],
          "hasMore": false
        })
      } else if req_line.starts_with("GET /api/git/commit?") {
        assert!(req_line.contains("sha=abcdef1234567890"));
        json!({
          "repoRoot": "/workspaces/demo",
          "commit": {
            "oid": "abcdef1234567890",
            "shortOid": "abcdef1",
            "parents": ["1111111111111111"],
            "authorName": "Alice",
            "authorEmail": "alice@example.com",
            "timestamp": 1734500000,
            "committerName": "Alice",
            "committerTimestamp": 1734500000,
            "subject": "feat: add graph",
            "body": "Body details",
            "refs": []
          },
          "files": [{ "path": "src/graph.rs", "oldPath": null, "status": "A", "additions": 42, "deletions": 0, "binary": false }],
          "totalFiles": 1,
          "truncated": false
        })
      } else if req_line.starts_with("GET /api/git/diff?") {
        assert!(req_line.contains("scope=commit"));
        assert!(req_line.contains("sha=abcdef1234567890"));
        json!({
          "repoRoot": "/workspaces/demo",
          "scope": "commit",
          "sha": "abcdef1234567890",
          "truncated": false,
          "files": [{
            "path": "src/graph.rs",
            "oldPath": null,
            "status": "A",
            "binary": false,
            "additions": 1,
            "deletions": 0,
            "hunks": [{
              "header": "@@ -0,0 +1,1 @@",
              "oldStart": 0,
              "oldLines": 0,
              "newStart": 1,
              "newLines": 1,
              "lines": ["+pub fn layout() {}"]
            }]
          }]
        })
      } else {
        panic!("unexpected request line: {req_line}");
      };

      write_http_response(
        &mut socket,
        "200 OK",
        "application/json",
        body.to_string().as_bytes(),
      )
      .await;
    }
  });

  let cfg = ConnectionConfig::new(&base_url, Some("git-tok".to_string())).expect("cfg");
  let client = DshClient::with_http_client(cfg, test_http_client());

  let status = client.git_status("/workspaces/demo").await.expect("status");
  assert!(status.is_git_repo);
  assert_eq!(status.branch.as_deref(), Some("main"));
  assert_eq!(status.staged.len(), 1);
  assert_eq!(status.untracked, vec!["notes.md".to_string()]);

  let branches = client.git_branches("/workspaces/demo").await.expect("branches");
  assert_eq!(branches.current.as_deref(), Some("main"));
  assert_eq!(branches.tags.len(), 1);

  let graph = client
    .git_graph(&dsh_client_rs::GitGraphQuery {
      path: "/workspaces/demo".to_string(),
      branch: Some("main".to_string()),
      limit: Some(50),
      skip: Some(0),
      search: None,
    })
    .await
    .expect("graph");
  assert_eq!(graph.commits.len(), 1);
  assert_eq!(graph.commits[0].parents.len(), 2);

  let commit = client
    .git_commit("/workspaces/demo", "abcdef1234567890")
    .await
    .expect("commit");
  assert_eq!(commit.files.len(), 1);
  assert_eq!(commit.files[0].additions, 42);

  let diff = client
    .git_diff(&dsh_client_rs::GitDiffQuery {
      path: "/workspaces/demo".to_string(),
      scope: dsh_client_rs::GitDiffScope::Commit,
      sha: Some("abcdef1234567890".to_string()),
      file: Some("src/graph.rs".to_string()),
      context: Some(3),
    })
    .await
    .expect("diff");
  assert_eq!(diff.files.len(), 1);
  assert_eq!(diff.files[0].hunks[0].lines, vec!["+pub fn layout() {}".to_string()]);

  client.close();
  server.abort();
}

#[tokio::test]
async fn forge_panel_unary_rpc_wire_roundtrip() {
  let listener = TcpListener::bind("127.0.0.1:0")
    .await
    .expect("bind forge mock listener");
  let addr = listener.local_addr().expect("local addr");
  let base_url = format!("http://{addr}");

  let server = tokio::spawn(async move {
    loop {
      let Ok((mut socket, _)) = listener.accept().await else {
        break;
      };
      let mut buf = Vec::new();
      let mut tmp = [0u8; 4096];
      let header_end;
      loop {
        let n = socket.read(&mut tmp).await.expect("read req");
        if n == 0 {
          return;
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
          header_end = pos + 4;
          break;
        }
      }
      let header_text = String::from_utf8_lossy(&buf[..header_end]).to_string();
      let req_line = header_text.lines().next().unwrap_or("").to_string();
      let mut content_length = 0usize;
      for line in header_text.lines() {
        if let Some((k, v)) = line.split_once(':')
          && k.trim().eq_ignore_ascii_case("content-length")
        {
          content_length = v.trim().parse().unwrap_or(0);
        }
      }
      while buf.len() < header_end + content_length {
        let n = socket.read(&mut tmp).await.expect("read body");
        if n == 0 {
          break;
        }
        buf.extend_from_slice(&tmp[..n]);
      }
      let req_json: Value =
        serde_json::from_slice(&buf[header_end..header_end + content_length]).expect("json envelope");
      let rpc_id = req_json["rpcId"].as_str().unwrap_or("").to_string();
      let rpc_method = req_json["method"].as_str().unwrap_or("");
      let body = &req_json["payload"]["args"];

      let value = if req_line.starts_with("POST /api/forgePanel/hostReadiness ") {
        assert_eq!(rpc_method, "forgePanel/hostReadiness");
        assert_eq!(body["forge"], json!("gitlab"));
        assert_eq!(body["host"], json!("gitlab.internal.example"));
        json!({
          "state": "unauthenticated",
          "message": "not signed in",
          "signIn": { "command": "glab auth login --hostname gitlab.internal.example" }
        })
      } else if req_line.starts_with("POST /api/forgePanel/reviewDescription ") {
        assert_eq!(rpc_method, "forgePanel/reviewDescription");
        json!({
          "body": "## Summary\n\nAdds private GitLab review.",
          "labels": [{ "name": "backend", "color": "2563eb" }],
          "labelsTruncated": false,
          "images": {},
          "imagesExpireAt": null,
          "createdAt": "2026-12-18T00:00:00Z"
        })
      } else if req_line.starts_with("POST /api/forgePanel/reviewDiff ") {
        assert_eq!(rpc_method, "forgePanel/reviewDiff");
        assert!(body.get("commits").is_some_and(Value::is_null));
        json!({
          "headSha": "deadbeef",
          "files": [{
            "path": "src/lib.rs",
            "previousPath": null,
            "status": "modified",
            "binary": false,
            "oversized": false,
            "untracked": false,
            "submodule": false,
            "additions": 1,
            "deletions": 0,
            "hunks": [{
              "oldStart": 1,
              "oldLines": 1,
              "newStart": 1,
              "newLines": 2,
              "lines": [" fn a() {}", "+fn b() {}"]
            }],
            "layer": "implementation",
            "digest": "sha256:123"
          }],
          "localAhead": null,
          "fileUrls": {}
        })
      } else if req_line.starts_with("POST /api/forgePanel/reviewThreads ") {
        assert_eq!(rpc_method, "forgePanel/reviewThreads");
        assert_eq!(body["headSha"], json!("deadbeef"));
        assert_eq!(body["fresh"], json!(true));
        json!({
          "headSha": "deadbeef",
          "viewer": "alice",
          "threads": [{
            "id": "thr-1",
            "path": "src/lib.rs",
            "side": "R",
            "subject": "line",
            "current": { "commit": "deadbeef", "startLine": 2, "endLine": 2 },
            "original": { "commit": "deadbeef", "startLine": 2, "endLine": 2 },
            "diffHunk": null,
            "resolved": false,
            "viewerCanReply": true,
            "viewerCanResolve": true,
            "comments": [{
              "id": "c-1",
              "author": { "login": "bob", "avatarUrl": null, "bot": false },
              "body": "Please add a doc comment.",
              "createdAt": "2026-12-18T01:00:00Z",
              "pending": false,
              "url": null,
              "viewerCanEdit": false,
              "viewerCanDelete": false
            }]
          }],
          "truncated": false,
          "pendingReview": null,
          "viewerCanReview": true,
          "reviewEvents": ["comment", "approve"]
        })
      } else if req_line.starts_with("POST /api/forgePanel/reviewThreadWrite ") {
        assert_eq!(rpc_method, "forgePanel/reviewThreadWrite");
        assert_eq!(body["write"]["kind"], json!("resolve"));
        assert_eq!(body["write"]["headSha"], json!("deadbeef"));
        json!({ "ok": true })
      } else if req_line.starts_with("POST /api/forgePanel/reviewSubmit ") {
        assert_eq!(rpc_method, "forgePanel/reviewSubmit");
        assert_eq!(body["request"]["kind"], json!("review"));
        assert_eq!(body["request"]["event"], json!("approve"));
        json!({ "ok": true, "url": "https://gitlab.internal.example/org/app/-/merge_requests/9" })
      } else if req_line.starts_with("POST /api/forgePanel/reviewMerge ")
        || req_line.starts_with("POST /api/forgePanel/reviewComment ")
        || req_line.starts_with("POST /api/forgePanel/reviewSetAutoMerge ")
        || req_line.starts_with("POST /api/forgePanel/reviewChangeState ")
        || req_line.starts_with("POST /api/forgePanel/reviewRerunChecks ")
      {
        Value::Null
      } else {
        panic!("unexpected forge request line: {req_line}");
      };

      let response = json!({
        "type": "server-response",
        "rpcId": rpc_id,
        "result": {
          "ok": true,
          "value": value
        }
      });

      write_http_response(
        &mut socket,
        "200 OK",
        "application/json",
        response.to_string().as_bytes(),
      )
      .await;
    }
  });

  let cfg = ConnectionConfig::new(&base_url, Some("forge-tok".to_string())).expect("cfg");
  let client = DshClient::with_http_client(cfg, test_http_client());
  let mr_url = "https://gitlab.internal.example/org/app/-/merge_requests/9";

  let readiness = client
    .forge_host_readiness("gitlab", "gitlab.internal.example")
    .await
    .expect("readiness");
  assert_eq!(readiness.state, "unauthenticated");
  assert_eq!(
    readiness.sign_in.as_ref().map(|s| s.command.as_str()),
    Some("glab auth login --hostname gitlab.internal.example")
  );

  let desc = client.forge_review_description(mr_url).await.expect("desc");
  assert_eq!(desc.labels.len(), 1);
  assert_eq!(desc.labels[0].name, "backend");

  let diff = client.forge_review_diff(mr_url, None).await.expect("diff");
  assert_eq!(diff.files.len(), 1);
  assert_eq!(diff.files[0].path, "src/lib.rs");

  let threads = client
    .forge_review_threads(mr_url, "deadbeef", true)
    .await
    .expect("threads");
  assert_eq!(threads.threads.len(), 1);
  assert_eq!(threads.threads[0].comments[0].body, "Please add a doc comment.");

  let write_res = client
    .forge_review_thread_write(
      mr_url,
      dsh_client_rs::ForgeReviewWrite {
        head_sha: "deadbeef".to_string(),
        action: dsh_client_rs::ForgeReviewWriteAction::Resolve {
          thread: "thr-1".to_string(),
          resolved: true,
        },
      },
    )
    .await
    .expect("thread write");
  assert!(write_res.ok);

  let submit_res = client
    .forge_review_submit(
      mr_url,
      dsh_client_rs::ForgeReviewRequest {
        head_sha: "deadbeef".to_string(),
        action: dsh_client_rs::ForgeReviewRequestAction::Review {
          event: "approve".to_string(),
          body: "Ship it".to_string(),
          comments: vec![],
        },
      },
    )
    .await
    .expect("review submit");
  assert!(submit_res.ok);

  client
    .forge_review_comment(mr_url, "Thanks!")
    .await
    .expect("comment");
  client
    .forge_review_change_state(mr_url, "ready")
    .await
    .expect("change state");
  client
    .forge_review_set_auto_merge(
      mr_url,
      dsh_client_rs::AutoMergeRequest::enable("squash", "deadbeef"),
    )
    .await
    .expect("auto merge");
  client
    .forge_review_rerun_checks(mr_url, "deadbeef")
    .await
    .expect("rerun checks");
  client
    .forge_review_merge(mr_url, "squash", "deadbeef")
    .await
    .expect("merge");

  client.close();
  server.abort();
}

#[tokio::test]
async fn bridged_node_client_routes_http_and_mux_through_bridge_endpoints() {
  let listener = TcpListener::bind("127.0.0.1:0")
    .await
    .expect("bind mock bridge relay");
  let addr = listener.local_addr().expect("local addr");
  let relay_url = format!("http://{addr}");

  let seen_http_path = Arc::new(Mutex::new(String::new()));
  let seen_mux_path = Arc::new(Mutex::new(String::new()));
  let http_path_srv = Arc::clone(&seen_http_path);
  let mux_path_srv = Arc::clone(&seen_mux_path);

  let server = tokio::spawn(async move {
    loop {
      let Ok((mut socket, _)) = listener.accept().await else {
        break;
      };
      let hp = Arc::clone(&http_path_srv);
      let mp = Arc::clone(&mux_path_srv);
      tokio::spawn(async move {
        let mut peek = [0u8; 512];
        let Ok(n) = socket.peek(&mut peek).await else {
          return;
        };
        let preview = String::from_utf8_lossy(&peek[..n]);
        if preview.contains("Upgrade: websocket") || preview.contains("upgrade: websocket") {
          let mut captured = String::new();
          let ws_res = tokio_tungstenite::accept_hdr_async(socket, |req: &Request, resp: Response| {
            captured = req.uri().to_string();
            Ok::<Response, ErrorResponse>(resp)
          })
          .await;
          *mp.lock().await = captured;
          if let Ok(mut ws) = ws_res {
            while let Some(Ok(Message::Text(txt))) = ws.next().await {
              if let Ok(val) = serde_json::from_str::<Value>(&txt)
                && val.get("type").and_then(Value::as_str) == Some("open")
                && let Some(sid) = val.get("streamId").and_then(Value::as_str)
              {
                let frame = json!({
                  "type": "item",
                  "streamId": sid,
                  "value": { "type": "ready", "clientId": "bridged-cli", "host": { "home": "/Users/dev" } }
                });
                let _ = ws.send(Message::Text(frame.to_string().into())).await;
              }
            }
          }
          return;
        }

        // Plain HTTP proxy check
        let mut buf = Vec::new();
        let mut tmp = [0u8; 4096];
        loop {
          let Ok(read_n) = socket.read(&mut tmp).await else {
            return;
          };
          if read_n == 0 {
            return;
          }
          buf.extend_from_slice(&tmp[..read_n]);
          if buf.windows(4).any(|w| w == b"\r\n\r\n") {
            break;
          }
        }
        let header_str = String::from_utf8_lossy(&buf);
        let target = header_str
          .lines()
          .next()
          .and_then(|l| l.split_whitespace().nth(1))
          .unwrap_or("/")
          .to_string();
        *hp.lock().await = target;
        let body = r#"{"ok":true,"ready":true,"mode":"api-server","web":false}"#;
        let resp = format!(
          "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
          body.len(),
          body
        );
        let _ = socket.write_all(resp.as_bytes()).await;
      });
    }
  });

  let cfg = ConnectionConfig::for_bridge_node(&relay_url, "mac-pro", Some(TEST_TOKEN.to_string()))
    .expect("bridge config");
  let client = DshClient::with_http_client(cfg, test_http_client());

  let health = client.healthz().await.expect("bridged healthz");
  assert!(health.ready);
  assert_eq!(
    *seen_http_path.lock().await,
    "/api/bridge/proxy/mac-pro/healthz"
  );

  let conn_gen = client.connect().await.expect("connect bridged mux");
  assert_eq!(conn_gen, 1);

  let mut events = client.open_events().await.expect("open bridged mux events");
  let first = tokio::time::timeout(Duration::from_secs(3), events.next_item())
    .await
    .expect("mux ready timeout")
    .expect("stream item")
    .expect("ready frame");
  assert!(matches!(first, RemoteEventDownlinkFrame::Ready { .. }));
  assert_eq!(*seen_mux_path.lock().await, "/api/bridge/mux?node=mac-pro");

  client.close();
  server.abort();
}
