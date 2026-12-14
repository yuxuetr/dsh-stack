//! Live end-to-end verification of `settings/describe`, `job/list`, and interactive
//! `terminal/{shells,watch,create,attach,close}` against a remote DSH Server.

use std::time::Duration;

use dsh_app::vt_screen::VtScreen;
use dsh_client_rs::{
  ConnectionConfig, DshClient, SessionCreateRequest, SessionListRequest, TerminalCreateRequest,
  TerminalFrame, TerminalInput,
};
use uuid::Uuid;

#[tokio::test]
#[ignore = "requires live DSH API server (DSH_TEST_URL + DSH_TEST_TOKEN)"]
async fn live_cu_terminal_jobs_and_settings_flow() {
  let base_url = std::env::var("DSH_TEST_URL").expect("DSH_TEST_URL required");
  let token = std::env::var("DSH_TEST_TOKEN").expect("DSH_TEST_TOKEN required");

  let cfg = ConnectionConfig::new(&base_url, Some(token)).expect("valid config");
  let bypass = cfg.is_loopback();
  let client = DshClient::new_with_options(cfg, bypass).expect("build client");
  client.connect().await.expect("connect mux");

  // 1. Settings describe (redacted typed namespaces)
  let settings = client
    .describe_settings()
    .await
    .expect("settings/describe should succeed");
  assert!(
    !settings.namespaces.is_empty(),
    "expected at least one settings namespace"
  );
  println!(
    "[live_runtime_settings] settings writable={} namespaces={}",
    settings.writable,
    settings.namespaces.len()
  );

  // 2. Pick an existing session or create one in /workspaces
  let sessions = client
    .list_sessions(SessionListRequest::default())
    .await
    .expect("session/list");
  let sid = if let Some(first) = sessions.items.first() {
    first.session_id.clone()
  } else {
    let ws = client
      .create_workspace("/workspaces")
      .await
      .expect("workspace/create");
    client
      .create_session(SessionCreateRequest {
        workspace_id: Some(ws.workspace.workspace_id),
        ..SessionCreateRequest::default()
      })
      .await
      .expect("session/create")
      .session_id
  };

  // 3. Open `job/list` stream and verify initial rows frame arrives
  let mut job_stream = client.list_jobs(&sid).await.expect("job/list stream");
  let job_frame = tokio::time::timeout(Duration::from_secs(10), job_stream.next_item())
    .await
    .expect("job/list timeout")
    .expect("job/list stream open")
    .expect("job/list frame ok");
  assert_eq!(job_frame.kind, "rows");
  println!(
    "[live_runtime_settings] job/list baseline rows={}",
    job_frame.jobs.len()
  );

  // 4. Discover shells, watch terminals, create + attach PTY, run echo, verify output, close cleanly
  let shells = client
    .terminal_shells(&sid)
    .await
    .expect("terminal/shells");
  assert!(!shells.is_empty(), "expected at least one shell on cu");
  println!(
    "[live_runtime_settings] shells={:?}",
    shells.iter().map(|s| &s.name).collect::<Vec<_>>()
  );

  let mut term_watch = client
    .watch_terminals(&sid)
    .await
    .expect("terminal/watch");
  let _initial_terms = tokio::time::timeout(Duration::from_secs(10), term_watch.next_item())
    .await
    .expect("terminal/watch baseline timeout")
    .expect("terminal/watch open")
    .expect("terminal/watch frame ok");

  let term_id = format!("live-term-{}", &Uuid::new_v4().simple().to_string()[..10]);
  let created = client
    .create_terminal(
      &sid,
      TerminalCreateRequest {
        shell_path: None,
        id: term_id.clone(),
        cols: 90,
        rows: 24,
      },
    )
    .await
    .expect("terminal/create");
  assert_eq!(created.id, term_id);
  assert_eq!(created.state, "running");

  let (mut stream, uplink) = client
    .attach_terminal(&sid, &term_id)
    .await
    .expect("terminal/attach");

  let marker = format!("DSH_LIVE_TERM_{}", &Uuid::new_v4().simple().to_string()[..8]);
  let mut screen = VtScreen::new(90, 24);
  let mut sent = false;
  let mut saw_marker = false;

  let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
  while tokio::time::Instant::now() < deadline {
    let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
    match tokio::time::timeout(remaining, stream.next_item()).await {
      Ok(Some(Ok(TerminalFrame::Snapshot { screen: s, .. }))) => {
        screen.reset_with(&s);
        if !sent {
          uplink
            .send(&TerminalInput::Write {
              sequence: 1,
              data: format!("echo {marker}\n"),
              typed: Some(true),
            })
            .expect("send terminal write");
          sent = true;
        }
      }
      Ok(Some(Ok(TerminalFrame::Output { data, .. }))) => {
        screen.push_chunk(&data);
      }
      Ok(Some(Ok(_))) => {}
      Ok(Some(Err(err))) => panic!("terminal/attach stream error: {err}"),
      Ok(None) => break,
      Err(_) => break,
    }
    if screen.plain_text().contains(&marker) {
      saw_marker = true;
      break;
    }
  }

  // Always close the test terminal on cu so we leave zero stray PTY processes
  client
    .close_terminal(&sid, &term_id)
    .await
    .expect("terminal/close");
  client.close();

  assert!(
    saw_marker,
    "expected terminal output to contain {marker}, got: {:?}",
    screen.plain_text()
  );
  println!("[live_runtime_settings] PTY roundtrip verified: {marker}");
}
