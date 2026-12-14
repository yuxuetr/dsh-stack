//! Live end-to-end verification: drives a real multi-turn tool-calling
//! conversation against a remote DSH Server through `dsh-app`'s `HostProfile`, `TranscriptState`,
//! `session/follow` streaming, `skills/list`, and `workspaceFiles/*`.

use std::time::Duration;

use dsh_app::hosts::HostsStore;
use dsh_app::transcript::{TranscriptEntry, TranscriptState};
use dsh_client_rs::{
  PromptContentPart, PromptMode, SessionAddress, SessionCreateRequest, SessionFollowFrame,
  SessionFollowRequest, SessionPromptRequest, WorkspaceFileRange, WorkspaceFileSearchRequest,
};
use uuid::Uuid;

async fn drain_until_idle(
  stream: &mut dsh_client_rs::LogicalStream<SessionFollowFrame>,
  transcript: &mut TranscriptState,
  timeout: Duration,
) -> (bool, usize) {
  let deadline = tokio::time::Instant::now() + timeout;
  let mut saw_stream_chunk = false;
  let mut frames = 0usize;
  let mut saw_turn_start = false;

  loop {
    let now = tokio::time::Instant::now();
    if now >= deadline {
      break;
    }
    let remaining = deadline - now;
    match tokio::time::timeout(remaining, stream.next_item()).await {
      Ok(Some(Ok(frame))) => {
        frames += 1;
        match &frame {
          SessionFollowFrame::AssistantStream { .. } => saw_stream_chunk = true,
          SessionFollowFrame::Event { event } if event.kind == "turn/start" => {
            saw_turn_start = true;
          }
          SessionFollowFrame::Event { event } if event.kind == "turn/end" => {
            transcript.apply_follow_frame(frame);
            if saw_turn_start {
              break;
            }
            continue;
          }
          _ => {}
        }
        transcript.apply_follow_frame(frame);
      }
      Ok(Some(Err(err))) => panic!("session/follow error: {err}"),
      Ok(None) => panic!("session/follow ended unexpectedly"),
      Err(_) => break,
    }
  }
  (saw_stream_chunk, frames)
}

#[tokio::test]
#[ignore = "requires live DSH API server (DSH_TEST_URL + DSH_TEST_TOKEN)"]
async fn live_cu_multi_turn_tool_calling_and_workspace_files_verification() {
  let base_url = std::env::var("DSH_TEST_URL").expect("DSH_TEST_URL required");
  let token = std::env::var("DSH_TEST_TOKEN").expect("DSH_TEST_TOKEN required");

  let mut store = HostsStore::default();
  store.apply_env_overrides(Some(base_url), Some(token), Some("cu-task11".into()));
  let client = store
    .active_host()
    .expect("active host")
    .build_client()
    .expect("build client");

  let _gen = client.connect().await.expect("mux connect");

  // 1. Directory picker + Workspace create
  let dirs = client
    .list_directories(Some("/workspaces"))
    .await
    .expect("directoryPicker/list");
  assert_eq!(dirs.path, "/workspaces");

  let ws = client
    .create_workspace("/workspaces/smoke-demo")
    .await
    .expect("workspace/create");
  let workspace_id = ws.workspace.workspace_id;

  // 2. Create session + rename
  let created = client
    .create_session(SessionCreateRequest {
      workspace_id: Some(workspace_id),
      ..SessionCreateRequest::default()
    })
    .await
    .expect("session/create");
  let sid = created.session_id;

  let renamed = client
    .rename_session(&sid, "Task 11 Dioxus Multi-Turn Verification")
    .await
    .expect("session/rename");
  assert_eq!(renamed.title, "Task 11 Dioxus Multi-Turn Verification");

  // 3. Workspace files list + read + search + skills discovery
  let listing = client
    .list_workspace_files(&sid, ".")
    .await
    .expect("workspaceFiles/list root");
  assert!(
    listing.entries.iter().any(|e| e.name == "smoke-target.txt"),
    "expected smoke-target.txt in root listing"
  );

  let file_text = client
    .read_workspace_file(
      &sid,
      "smoke-target.txt",
      WorkspaceFileRange {
        offset: Some(1),
        limit: Some(50),
      },
    )
    .await
    .expect("workspaceFiles/read");
  assert!(file_text.text.contains("DSH_SMOKE_PAYLOAD_42"));

  let search = client
    .search_workspace_files(
      &sid,
      WorkspaceFileSearchRequest {
        query: "smoke-target".into(),
        excluded_paths: vec![".git".into()],
        include_hidden: false,
        respect_gitignore: true,
      },
    )
    .await
    .expect("workspaceFiles/search");
  assert!(search.matches.iter().any(|m| m.path.contains("smoke-target")));

  let skills = client.list_skills(&sid).await.expect("skills/list");
  assert!(skills.skills.iter().any(|s| s.name == "smoke-check"));

  // 4. Open `session/follow` with live assistant streaming and fold into `TranscriptState`
  let mut stream = client
    .follow_session(SessionFollowRequest {
      address: SessionAddress::session(&sid),
      max_messages: Some(60),
      turn_window: None,
      activate: Some(true),
      assistant_stream: Some(true),
    })
    .await
    .expect("session/follow");

  let mut transcript = TranscriptState::new(&sid);
  let snapshot_frame = tokio::time::timeout(Duration::from_secs(10), stream.next_item())
    .await
    .expect("snapshot timeout")
    .expect("stream ended")
    .expect("snapshot frame ok");
  assert!(matches!(snapshot_frame, SessionFollowFrame::Snapshot { .. }));
  transcript.apply_follow_frame(snapshot_frame);

  // 5. Turn 1: Drive a read-only tool call on remote workspace
  let marker1 = format!("T1_{}", &Uuid::new_v4().simple().to_string()[..8]);
  let accepted1 = client
    .prompt_session(SessionPromptRequest {
      request_id: format!("req-{}", Uuid::new_v4()),
      session_id: sid.clone(),
      mode: PromptMode::Queue,
      content: vec![PromptContentPart::text(format!(
        "Use the read tool to read \"smoke-target.txt\" in the workspace, then reply in one short line containing the exact file content and the token {marker1}. Do not run any shell commands."
      ))],
      client_time_zone: None,
    })
    .await
    .expect("turn 1 prompt");
  assert!(accepted1.accepted);

  let (saw_stream_1, _frames_1) =
    drain_until_idle(&mut stream, &mut transcript, Duration::from_secs(90)).await;
  assert!(saw_stream_1, "expected live AssistantStream chunks during Turn 1");
  assert!(!transcript.running, "expected Turn 1 to reach turn/end idle");

  let has_tool_result = transcript.entries.iter().any(|e| {
    matches!(
      e,
      TranscriptEntry::ToolResult {
        is_error: false,
        output,
        ..
      } if output.contains("DSH_SMOKE_PAYLOAD_42")
    )
  });
  assert!(
    has_tool_result,
    "expected ToolResult containing DSH_SMOKE_PAYLOAD_42, entries={:?}",
    transcript.entries
  );

  let has_turn1_reply = transcript.entries.iter().any(|e| {
    matches!(
      e,
      TranscriptEntry::Assistant { text, .. }
        if text.contains("DSH_SMOKE_PAYLOAD_42") && text.contains(&marker1)
    )
  });
  assert!(
    has_turn1_reply,
    "expected Turn 1 assistant reply with payload + {marker1}"
  );

  // 6. Turn 2: Multi-turn follow-up verifying conversational context + second turn completion
  let marker2 = format!("T2_{}", &Uuid::new_v4().simple().to_string()[..8]);
  let accepted2 = client
    .prompt_session(SessionPromptRequest {
      request_id: format!("req-{}", Uuid::new_v4()),
      session_id: sid.clone(),
      mode: PromptMode::Queue,
      content: vec![PromptContentPart::text(format!(
        "Without running tools, repeat the payload value you read in the previous turn together with the token {marker2} in one short line."
      ))],
      client_time_zone: None,
    })
    .await
    .expect("turn 2 prompt");
  assert!(accepted2.accepted);

  let (saw_stream_2, _frames_2) =
    drain_until_idle(&mut stream, &mut transcript, Duration::from_secs(90)).await;
  assert!(saw_stream_2, "expected live AssistantStream chunks during Turn 2");

  let has_turn2_reply = transcript.entries.iter().any(|e| {
    matches!(
      e,
      TranscriptEntry::Assistant { text, .. }
        if text.contains("DSH_SMOKE_PAYLOAD_42") && text.contains(&marker2)
    )
  });
  assert!(
    has_turn2_reply,
    "expected Turn 2 assistant reply with payload + {marker2}"
  );

  // Clean up test session by archiving it so the sidebar stays tidy.
  let _ = client.archive_session(&sid, Some(false)).await;
  stream.cancel();
  client.close();
}
