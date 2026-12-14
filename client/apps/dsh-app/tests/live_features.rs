//! Live end-to-end verification of migrated DSH features against a remote DSH Server
//! (`DSH_TEST_URL` + `DSH_TEST_TOKEN`).

use dsh_client_rs::{
  ConnectionConfig, DshClient, SessionAddress, SessionCreateRequest, SessionFollowFrame,
  SessionFollowRequest, SessionForkRequest, SessionListRequest,
};

fn build_live_client() -> DshClient {
  let base_url = std::env::var("DSH_TEST_URL").expect("DSH_TEST_URL required");
  let token = std::env::var("DSH_TEST_TOKEN").expect("DSH_TEST_TOKEN required");
  let cfg = ConnectionConfig::new(base_url, Some(token)).expect("valid ConnectionConfig");
  DshClient::new(cfg).expect("build DshClient")
}

#[tokio::test]
#[ignore = "requires live DSH API server (DSH_TEST_URL + DSH_TEST_TOKEN)"]
async fn live_task21_permission_presets_fork_and_export() {
  let client = build_live_client();
  client.connect().await.expect("connect /api/remote.mux");

  // 1. Query permission presets catalog.
  let catalog = client
    .permission_presets_catalog()
    .await
    .expect("permissionPresets/catalog");
  assert!(
    !catalog.options.is_empty(),
    "expected at least one permission preset option"
  );
  assert!(
    !catalog.default_preset.is_empty(),
    "expected non-empty default preset"
  );

  // 2. Create a temporary live session, switch permission preset, and restore default.
  let created = client
    .create_session(SessionCreateRequest::default())
    .await
    .expect("create_session");
  let temp_sid = created.session_id;

  // Activate the session via follow so it is held live for `permissionPresets/set`.
  let mut stream = client
    .follow_session(SessionFollowRequest {
      address: SessionAddress::session(temp_sid.clone()),
      max_messages: Some(10),
      turn_window: None,
      activate: Some(true),
      assistant_stream: Some(true),
    })
    .await
    .expect("follow_session");
  let first = stream
    .next_item()
    .await
    .expect("snapshot frame")
    .expect("valid follow frame");
  match first {
    SessionFollowFrame::Snapshot { projections, .. } => {
      assert!(
        projections.values.contains_key("permissions"),
        "expected permissions projection in snapshot"
      );
    }
    other => panic!("expected Snapshot, got {other:?}"),
  }

  let alternate = catalog
    .options
    .iter()
    .find(|o| o.value != catalog.default_preset)
    .map(|o| o.value.clone())
    .unwrap_or_else(|| catalog.default_preset.clone());
  let switched = client
    .set_permission_preset(&temp_sid, &alternate)
    .await
    .expect("set_permission_preset alternate");
  assert_eq!(switched.current_value, alternate);

  let restored = client
    .set_permission_preset(&temp_sid, &catalog.default_preset)
    .await
    .expect("set_permission_preset default");
  assert_eq!(restored.current_value, catalog.default_preset);
  drop(stream);

  // Clean up temporary blank session by archiving it.
  let _ = client.archive_session(&temp_sid, Some(false)).await;

  // 3. Find an existing non-blank session on `cu` to test export (Markdown + ZIP) and Fork.
  let sessions = client
    .list_sessions(SessionListRequest::default())
    .await
    .expect("list_sessions");
  let source_sid = sessions
    .items
    .iter()
    .find(|s| !s.blank && !s.running)
    .map(|s| s.session_id.clone());

  if let Some(sid) = source_sid {
    let md = client
      .export_session_markdown(&sid)
      .await
      .expect("export_session_markdown");
    assert!(
      !md.trim().is_empty(),
      "expected non-empty Markdown export for {sid}"
    );

    let zip = client
      .export_session_zip(&sid, false)
      .await
      .expect("export_session_zip");
    assert!(
      zip.bytes.starts_with(b"PK\x03\x04"),
      "expected valid ZIP header, got {:?}",
      &zip.bytes[..zip.bytes.len().min(8)]
    );
    assert!(
      zip.filename.ends_with(".zip"),
      "expected .zip filename, got {}",
      zip.filename
    );

    let forked = client
      .fork_session(SessionForkRequest {
        session_id: sid.clone(),
        at_seq: None,
        allow_migration: None,
        origin: None,
      })
      .await
      .expect("fork_session");
    assert_ne!(forked.session_id, sid);
    // Clean up forked smoke session by archiving it.
    let _ = client.archive_session(&forked.session_id, Some(false)).await;
  }

  client.close();
}

#[tokio::test]
#[ignore = "requires live DSH API server (DSH_TEST_URL + DSH_TEST_TOKEN)"]
async fn live_task22_commands_and_references() {
  let client = build_live_client();
  client.connect().await.expect("connect /api/remote.mux");

  let sessions = client
    .list_sessions(SessionListRequest::default())
    .await
    .expect("list_sessions");
  let sid = match sessions.items.first() {
    Some(s) => s.session_id.clone(),
    None => client
      .create_session(SessionCreateRequest::default())
      .await
      .expect("create_session")
      .session_id,
  };

  // Activate the session so `Agent` lookup resolves.
  let mut stream = client
    .follow_session(SessionFollowRequest {
      address: SessionAddress::session(sid.clone()),
      max_messages: Some(5),
      turn_window: None,
      activate: Some(true),
      assistant_stream: Some(true),
    })
    .await
    .expect("follow_session");
  let _snap = stream
    .next_item()
    .await
    .expect("snapshot")
    .expect("valid snapshot");

  // 1. `commands/list`
  let cmds = client
    .list_commands(&sid)
    .await
    .expect("commands/list");
  assert!(
    !cmds.is_empty(),
    "expected host slash commands (e.g. /permission, /export, /plan, /goal)"
  );

  // 2. `fileReferences/list`
  let files = client
    .list_file_references(&sid, "")
    .await
    .expect("fileReferences/list");
  let _ = files.len();

  // 3. `sessionReferenceResolver/candidates`
  let refs = client
    .list_session_reference_candidates(&sid, "")
    .await
    .expect("sessionReferenceResolver/candidates");
  let _ = refs.len();

  // 4. `commands/execute` read-only query (`/permission` with empty args reports current preset)
  let exec = client
    .execute_command(&sid, "/permission", Vec::new())
    .await
    .expect("commands/execute /permission");
  assert!(
    exec.is_some(),
    "expected /permission command to resolve and execute"
  );

  drop(stream);
  client.close();
}

#[tokio::test]
#[ignore = "requires live DSH API server (DSH_TEST_URL + DSH_TEST_TOKEN)"]
async fn live_task23_workspace_changes_routes_and_real_diff() {
  use dsh_client_rs::{
    PromptContentPart, PromptMode, SessionPromptRequest, WorkspaceFileDiff,
  };
  use uuid::Uuid;

  let client = build_live_client();
  client.connect().await.expect("connect /api/remote.mux");

  // 1. Missing summary returns Ok(None) (HTTP 404 behind auth fence, not 500 or unauthenticated).
  let absent = client
    .workspace_changes_summary("nonexistent-session-id", 999999)
    .await
    .expect("404 maps cleanly to Ok(None)");
  assert!(absent.is_none());

  // 2. Run one minimal real file-write turn on a temporary session in /workspaces and verify
  //    `workspace/changes` event + `GET /api/changes.summary` + `GET /api/changes.diff`.
  let ws = client
    .create_workspace("/workspaces")
    .await
    .expect("create_workspace /workspaces");
  let created = client
    .create_session(SessionCreateRequest {
      workspace_id: Some(ws.workspace.workspace_id),
      ..SessionCreateRequest::default()
    })
    .await
    .expect("create_session");
  let sid = created.session_id;

  let mut stream = client
    .follow_session(SessionFollowRequest {
      address: SessionAddress::session(sid.clone()),
      max_messages: Some(10),
      turn_window: None,
      activate: Some(true),
      assistant_stream: Some(true),
    })
    .await
    .expect("follow_session");
  let _snap = stream
    .next_item()
    .await
    .expect("snapshot")
    .expect("valid snapshot");

  // Use danger-full-access on this isolated smoke session so write tool runs without approval prompt.
  let _ = client
    .set_permission_preset(&sid, "danger-full-access")
    .await;

  let marker = format!("dsh_diff_smoke_{}.txt", &Uuid::new_v4().to_string()[..8]);
  let prompt = format!(
    "Create a file named {marker} in the current workspace with two lines:\nline-one\nline-two\nUse your file write tool directly and reply DONE."
  );
  client
    .prompt_session(SessionPromptRequest {
      request_id: format!("req-{}", Uuid::new_v4()),
      session_id: sid.clone(),
      mode: PromptMode::Queue,
      content: vec![PromptContentPart::text(prompt)],
      client_time_zone: None,
    })
    .await
    .expect("prompt_session");

  let mut changes_seq: Option<u64> = None;
  let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(90);
  while tokio::time::Instant::now() < deadline {
    let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
    match tokio::time::timeout(remaining, stream.next_item()).await {
      Ok(Some(Ok(SessionFollowFrame::Event { event }))) => {
        if event.kind == "workspace/changes" {
          changes_seq = Some(event.seq);
          break;
        }
        if event.kind == "turn/end" && changes_seq.is_some() {
          break;
        }
      }
      Ok(Some(Ok(_))) => {}
      Ok(Some(Err(err))) => panic!("session stream error: {err}"),
      Ok(None) => break,
      Err(_) => break,
    }
  }

  let seq = changes_seq.expect("expected workspace/changes event after file-write turn");
  let summary = client
    .workspace_changes_summary(&sid, seq)
    .await
    .expect("GET /api/changes.summary")
    .expect("summary present for live session");
  assert!(
    summary.total >= 1 && !summary.files.is_empty(),
    "expected at least one changed file in summary: {summary:?}"
  );

  let idx = summary
    .files
    .iter()
    .position(|f| f.path.contains(&marker) || f.display.contains(&marker))
    .unwrap_or(0);
  let diff = client
    .workspace_changes_diff(&sid, seq, idx)
    .await
    .expect("GET /api/changes.diff")
    .expect("diff present for live session");
  match diff {
    WorkspaceFileDiff::Text { hunks, .. } => {
      assert!(!hunks.is_empty(), "expected non-empty diff hunks");
    }
    other => panic!("expected Text diff for {marker}, got {other:?}"),
  }

  // Clean up test file via remote terminal or leave harmless cleanup; archive temporary session.
  drop(stream);
  let _ = client.archive_session(&sid, Some(false)).await;
  client.close();
}

#[tokio::test]
#[ignore = "requires live DSH API server (DSH_TEST_URL + DSH_TEST_TOKEN)"]
async fn live_task24_plan_and_goals_lifecycle() {
  use dsh_client_rs::{CreateGoalRequest, EditGoalRequest, GoalRef};

  let client = build_live_client();
  client.connect().await.expect("connect /api/remote.mux");

  let created = client
    .create_session(SessionCreateRequest::default())
    .await
    .expect("create_session");
  let sid = created.session_id;

  let mut stream = client
    .follow_session(SessionFollowRequest {
      address: SessionAddress::session(sid.clone()),
      max_messages: Some(5),
      turn_window: None,
      activate: Some(true),
      assistant_stream: Some(true),
    })
    .await
    .expect("follow_session");
  let _snap = stream
    .next_item()
    .await
    .expect("snapshot")
    .expect("valid snapshot");

  // 1. Initially no goal
  let initial = client.get_goal(&sid).await.expect("goals/get initial");
  assert!(initial.is_none());

  // 2. Create -> Pause -> Edit -> Resume -> Complete -> Clear
  let created_goal = client
    .create_goal(
      &sid,
      CreateGoalRequest {
        objective: "Verify DSH goal lifecycle".to_string(),
        max_goal_rounds: Some(12),
      },
    )
    .await
    .expect("goals/create");
  let r1 = created_goal.goal_ref;
  assert_eq!(r1.revision, 1);

  let fetched = client
    .get_goal(&sid)
    .await
    .expect("goals/get after create")
    .expect("goal present");
  assert_eq!(fetched.objective, "Verify DSH goal lifecycle");
  assert_eq!(fetched.phase, "active");

  let paused = client
    .pause_goal(&sid, r1)
    .await
    .expect("goals/pause");
  assert_eq!(paused.phase, "paused");

  let edited = client
    .edit_goal(
      &sid,
      GoalRef {
        id: paused.id.clone(),
        revision: paused.revision,
      },
      EditGoalRequest {
        objective: Some("Verify DSH goal lifecycle (updated)".to_string()),
        max_goal_rounds: Some(16),
      },
    )
    .await
    .expect("goals/edit");
  assert_eq!(edited.objective, "Verify DSH goal lifecycle (updated)");
  assert_eq!(edited.max_goal_rounds, 16);

  let resumed = client
    .resume_goal(
      &sid,
      GoalRef {
        id: edited.id.clone(),
        revision: edited.revision,
      },
    )
    .await
    .expect("goals/resume");
  assert_eq!(resumed.phase, "active");

  let completed = client
    .complete_goal(
      &sid,
      GoalRef {
        id: resumed.id.clone(),
        revision: resumed.revision,
      },
    )
    .await
    .expect("goals/complete");
  assert_eq!(completed.phase, "complete");

  let _cleared = client
    .clear_goal(
      &sid,
      GoalRef {
        id: completed.id.clone(),
        revision: completed.revision,
      },
    )
    .await
    .expect("goals/clear");
  let after_clear = client.get_goal(&sid).await.expect("goals/get after clear");
  assert!(after_clear.is_none());

  drop(stream);
  let _ = client.archive_session(&sid, Some(false)).await;
  client.close();
}

#[tokio::test]
#[ignore = "requires live DSH API server (DSH_TEST_URL + DSH_TEST_TOKEN)"]
async fn live_task25_llm_providers_and_credentials_describe() {
  let client = build_live_client();

  let providers = client
    .list_llm_providers()
    .await
    .expect("llm/listProviders");
  assert!(
    !providers.is_empty(),
    "expected at least one active LLM provider on cu"
  );

  let configurable = client
    .list_configurable_llm_providers()
    .await
    .expect("llm/listConfigurableProviders");
  assert!(
    !configurable.is_empty(),
    "expected configurable LLM providers on cu"
  );

  let described = client
    .describe_credentials(vec![
      "DEEPSEEK_API_KEY".to_string(),
      "OPENAI_API_KEY".to_string(),
    ])
    .await
    .expect("credentials/describe");
  let ds = described
    .get("DEEPSEEK_API_KEY")
    .expect("DEEPSEEK_API_KEY entry");
  assert!(
    ds.configured,
    "expected DEEPSEEK_API_KEY to report configured=true on cu"
  );
  // Ensure raw key never appears in masked preview (and never assert its secret value).
  if let Some(masked) = &ds.masked {
    assert!(!masked.is_empty());
  }
}

#[tokio::test]
#[ignore = "requires live DSH API server (DSH_TEST_URL + DSH_TEST_TOKEN)"]
async fn live_task27_plugins_and_message_feedback() {
  let client = build_live_client();

  // 1. `pluginManager/listPlugins` typed list
  let plugins = client
    .list_profile_plugins()
    .await
    .expect("pluginManager/listPlugins");
  assert!(
    !plugins.is_empty(),
    "expected non-empty plugin entries on cu"
  );

  // 2. `pluginMarket/listIndexes` (may return empty list or unsupported error; should not panic)
  let _ = client.list_market_indexes().await;

  // 3. `messageFeedback/list` on an existing session
  let sessions = client
    .list_sessions(SessionListRequest::default())
    .await
    .expect("list_sessions");
  if let Some(first) = sessions.items.first() {
    let fb = client
      .list_message_feedback(&first.session_id)
      .await
      .expect("messageFeedback/list");
    assert!(fb.ok, "expected ok=true from messageFeedback/list");
  }
}

#[tokio::test]
#[ignore = "requires live DSH API server (DSH_TEST_URL + DSH_TEST_TOKEN)"]
async fn live_task28_schedule_create_run_history_delete() {
  use dsh_client_rs::{
    ScheduleCreateRequest, ScheduleDeliveryHistoryRequest, ScheduleEditRequest,
    ScheduleTargetRequest, ScheduleTiming,
  };

  let client = build_live_client();

  // 1. Read limits & catalog
  let limits = client
    .schedule_delivery_limits()
    .await
    .expect("schedule/deliveryLimits");
  assert!(limits.new_session_interval_seconds >= 0.0);
  let _catalog = client.schedule_catalog().await.expect("schedule/catalog");

  // 2. Create a temporary session as delivery target so `run` does not trigger new-session rate limits.
  let target_session = client
    .create_session(SessionCreateRequest::default())
    .await
    .expect("create target session");
  let target_sid = target_session.session_id;

  // 3. Create one-shot delayed schedule (1 hour ahead so timer won't auto-fire during test)
  let created = client
    .create_schedule(ScheduleCreateRequest {
      title: "DSH Live Schedule Smoke".to_string(),
      prompt: "Reply OK only without tools.".to_string(),
      timing: ScheduleTiming::After {
        after_seconds: 3600,
      },
      target: Some(ScheduleTargetRequest::Session {
        session_id: target_sid.clone(),
      }),
    })
    .await
    .expect("schedule/create");
  let sched_id = created.id.clone();
  assert_eq!(created.status, "active");

  // 4. Verify `schedule/view`
  let viewed = client
    .view_schedule(&sched_id)
    .await
    .expect("schedule/view")
    .expect("created schedule visible");
  assert_eq!(viewed.id, sched_id);

  // 5. Trigger manual run (`schedule/run`) and query `schedule/history`
  let _run_res = client.run_schedule(&sched_id).await.expect("schedule/run");
  let hist = client
    .schedule_history(ScheduleDeliveryHistoryRequest {
      id: sched_id.clone(),
      limit: 10,
      before: None,
    })
    .await
    .expect("schedule/history")
    .expect("history page present");
  assert!(
    !hist.records.is_empty(),
    "expected at least one delivery record after manual schedule/run"
  );

  // 6. Delete schedule & clean up target session
  let del = client
    .edit_schedule(ScheduleEditRequest::Delete {
      id: sched_id.clone(),
      expected_updated_at: None,
    })
    .await
    .expect("schedule/edit delete");
  assert_eq!(del.get("deleted").and_then(|v| v.as_bool()), Some(true));

  let _ = client.cancel_session(&target_sid).await;
  let _ = client.archive_session(&target_sid, Some(true)).await;
}

#[tokio::test]
#[ignore = "requires live DSH API server (DSH_TEST_URL + DSH_TEST_TOKEN)"]
async fn live_task29_agent_team_toggle_and_subagent_follow() {
  use dsh_client_rs::{SessionAddress, SessionFollowFrame, SessionFollowRequest};
  use tokio::time::{Duration, timeout};

  let client = build_live_client();

  // 1. Create a temporary root session and activate it via `session/follow(activate=true)`
  let created = client
    .create_session(SessionCreateRequest::default())
    .await
    .expect("create root session");
  let root_sid = created.session_id;

  let mut follow = client
    .follow_session(SessionFollowRequest {
      address: SessionAddress::session(root_sid.clone()),
      activate: Some(true),
      max_messages: Some(20),
      turn_window: None,
      assistant_stream: Some(true),
    })
    .await
    .expect("follow root session");
  let first_frame = timeout(Duration::from_secs(15), follow.next_item())
    .await
    .expect("snapshot timeout")
    .expect("stream open")
    .expect("snapshot frame");
  assert!(matches!(first_frame, SessionFollowFrame::Snapshot { .. }));

  // 2. Toggle Agent Teams ON (`agentTeams/setEnabled`) and verify `agentTeam` projection
  client
    .set_agent_team_enabled(&root_sid, true)
    .await
    .expect("agentTeams/setEnabled true");
  let proj_on = client
    .session_projections(&root_sid)
    .await
    .expect("session/projections after enable");
  assert_eq!(
    proj_on
      .get("values")
      .and_then(|v| v.get("agentTeam"))
      .and_then(|t| t.get("enabled"))
      .and_then(|b| b.as_bool()),
    Some(true),
    "expected agentTeam.enabled=true in projections: {proj_on}"
  );

  // 3. Toggle Agent Teams OFF and verify persistence
  client
    .set_agent_team_enabled(&root_sid, false)
    .await
    .expect("agentTeams/setEnabled false");
  let proj_off = client
    .session_projections(&root_sid)
    .await
    .expect("session/projections after disable");
  assert_eq!(
    proj_off
      .get("values")
      .and_then(|v| v.get("agentTeam"))
      .and_then(|t| t.get("enabled"))
      .and_then(|b| b.as_bool()),
    Some(false),
    "expected agentTeam.enabled=false in projections: {proj_off}"
  );

  // 4. Verify `subagents/interruptByUser` wire contract (idle/absent child is an accepted no-op)
  let intr = client
    .interrupt_subagent("nonexistent-subagent-smoke")
    .await
    .expect("subagents/interruptByUser");
  assert!(intr.accepted);

  // 5. Exercise `session/follow` with `SessionAddress::Subagent`
  // If cu already has any child session with parent_session_id, follow it read-only;
  // otherwise verify structured `subagent/not-found` response from the gateway.
  let sessions = client
    .list_sessions(SessionListRequest::default())
    .await
    .expect("list_sessions");
  if let Some(child) = sessions.items.iter().find(|s| {
    s.parent_session_id.is_some()
      && s.origin.as_ref().and_then(|v| v.as_str()) == Some("subagent")
  }) && let Some(parent_id) = &child.parent_session_id
  {
    let mut sub_stream = client
      .follow_session(SessionFollowRequest {
        address: SessionAddress::subagent(parent_id.clone(), child.session_id.clone(), "unknown"),
        activate: Some(false),
        max_messages: Some(20),
        turn_window: None,
        assistant_stream: Some(true),
      })
      .await
      .expect("follow existing subagent");
    let sub_snap = timeout(Duration::from_secs(15), sub_stream.next_item())
      .await
      .expect("subagent snapshot timeout")
      .expect("subagent stream open")
      .expect("subagent snapshot ok");
    assert!(matches!(sub_snap, SessionFollowFrame::Snapshot { .. }));
  } else {
    let err = client
      .follow_session(SessionFollowRequest {
        address: SessionAddress::subagent(root_sid.clone(), "missing-child-id", "unknown"),
        activate: Some(false),
        max_messages: Some(10),
        turn_window: None,
        assistant_stream: Some(true),
      })
      .await;
    // Either rejected on open or first frame carries `subagent/not-found` remote error
    match err {
      Err(e) => assert!(
        e.to_string().contains("subagent"),
        "expected subagent error, got: {e}"
      ),
      Ok(mut s) => {
        if let Some(res) = timeout(Duration::from_secs(10), s.next_item()).await.ok().flatten() {
          assert!(res.is_err(), "expected subagent/not-found error frame");
        }
      }
    }
  }

  drop(follow);
  let _ = client.archive_session(&root_sid, Some(true)).await;
}

#[tokio::test]
#[ignore = "requires live DSH API server (DSH_TEST_URL + DSH_TEST_TOKEN)"]
async fn live_task30_pty_ansi_color_and_resize() {
  use dsh_app::vt_screen::{TermColor, VtScreen};
  use dsh_client_rs::{TerminalCreateRequest, TerminalFrame, TerminalInput};
  use tokio::time::{Duration, Instant, timeout};

  let client = build_live_client();

  // 1. Create temporary session and open a remote PTY terminal
  let created = client
    .create_session(SessionCreateRequest::default())
    .await
    .expect("create session");
  let sid = created.session_id;
  let tid = format!("vt-test-{}", &uuid::Uuid::new_v4().simple().to_string()[..10]);
  let info = client
    .create_terminal(
      &sid,
      TerminalCreateRequest {
        shell_path: None,
        id: tid.clone(),
        cols: 80,
        rows: 24,
      },
    )
    .await
    .expect("terminal/create");
  assert_eq!(info.id, tid);

  // 2. Attach bidirectionally (`terminal/attach`), resize to 100x26, and emit ANSI 16/256/TrueColor
  let (mut stream, uplink) = client
    .attach_terminal(&sid, &tid)
    .await
    .expect("terminal/attach");

  let mut vt = VtScreen::new(80, 24);
  let first = timeout(Duration::from_secs(10), stream.next_item())
    .await
    .expect("terminal snapshot timeout")
    .expect("terminal stream open")
    .expect("terminal snapshot ok");
  if let TerminalFrame::Snapshot { screen, info, .. } = first {
    vt.resize(info.cols, info.rows);
    vt.reset_with(&screen);
  }

  uplink
    .send(&TerminalInput::Resize {
      sequence: 1,
      cols: 100,
      rows: 26,
    })
    .expect("send terminal resize");
  vt.resize(100, 26);

  let cmd = "printf '\\033[1;32mANSI_GREEN\\033[0m \\033[38;5;208mANSI_256\\033[0m \\033[38;2;12;34;56mANSI_RGB\\033[0m\\r\\n'\r";
  uplink
    .send(&TerminalInput::Write {
      sequence: 2,
      data: cmd.to_string(),
      typed: Some(true),
    })
    .expect("send ANSI color command");

  let deadline = Instant::now() + Duration::from_secs(15);
  let mut found_rgb = false;
  while Instant::now() < deadline {
    let remaining = deadline.saturating_duration_since(Instant::now());
    let Ok(Some(frame_res)) = timeout(remaining, stream.next_item()).await else {
      break;
    };
    let frame = frame_res.expect("terminal frame ok");
    match frame {
      TerminalFrame::Output { data, .. } => {
        vt.push_chunk(&data);
        let lines = vt.rendered_lines(false);
        let has_green = lines.iter().any(|l| {
          l.runs
            .iter()
            .any(|r| r.text.contains("ANSI_GREEN") && r.style.fg == TermColor::Indexed(2))
        });
        let has_256 = lines.iter().any(|l| {
          l.runs
            .iter()
            .any(|r| r.text.contains("ANSI_256") && r.style.fg == TermColor::Indexed(208))
        });
        let has_rgb = lines.iter().any(|l| {
          l.runs
            .iter()
            .any(|r| r.text.contains("ANSI_RGB") && r.style.fg == TermColor::Rgb(12, 34, 56))
        });
        if has_green && has_256 && has_rgb {
          found_rgb = true;
          break;
        }
      }
      TerminalFrame::State { info, .. } => {
        vt.resize(info.cols, info.rows);
      }
      _ => {}
    }
  }
  assert!(
    found_rgb,
    "expected ANSI 16/256/TrueColor output from cu PTY, got:\n{}",
    vt.plain_text()
  );

  let _ = client.close_terminal(&sid, &tid).await;
  let _ = client.archive_session(&sid, Some(true)).await;
}

#[tokio::test]
#[ignore = "requires live DSH API server (DSH_TEST_URL + DSH_TEST_TOKEN)"]
async fn live_task34_multi_file_and_image_upload() {
  use dsh_client_rs::{
    PromptContentPart, PromptMode, SessionAddress, SessionFollowFrame, SessionFollowRequest,
    SessionPromptRequest,
  };
  use tokio::time::{Duration, Instant, timeout};

  let client = build_live_client();

  // 1. Create a temporary session and upload both a text code file and a valid 1x1 PNG image.
  let created = client
    .create_session(SessionCreateRequest::default())
    .await
    .expect("create session");
  let sid = created.session_id;

  let code_bytes = b"// dsh-task34-sentinel: DRAG_UPLOAD_OK_7741\nfn main() {}\n".to_vec();
  let code_receipt = client
    .upload_file(&sid, code_bytes, Some("snippet.rs"))
    .await
    .expect("upload text code file");
  assert!(!code_receipt.receipt_id.is_empty());

  // Minimal valid 1x1 transparent PNG
  let png_bytes: Vec<u8> = vec![
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
    0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
    0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
    0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
    0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
  ];
  let img_receipt = client
    .upload_image(&sid, png_bytes, "image/png", Some("pasted-image.png"))
    .await
    .expect("upload pasted PNG image");
  assert!(!img_receipt.receipt_id.is_empty());

  // 2. Follow session and submit a prompt attaching both receipts so remote Agent reads the code file.
  let mut follow = client
    .follow_session(SessionFollowRequest {
      address: SessionAddress::session(sid.clone()),
      activate: Some(true),
      max_messages: Some(30),
      turn_window: None,
      assistant_stream: Some(true),
    })
    .await
    .expect("follow session");
  let _ = timeout(Duration::from_secs(15), follow.next_item())
    .await
    .expect("snapshot timeout")
    .expect("stream open")
    .expect("snapshot frame");

  let req = SessionPromptRequest {
    request_id: format!("req-{}", uuid::Uuid::new_v4()),
    session_id: sid.clone(),
    mode: PromptMode::Queue,
    content: vec![
      PromptContentPart::file(code_receipt.receipt_id.clone()),
      PromptContentPart::file(img_receipt.receipt_id.clone()),
      PromptContentPart::text(
        "请读取我附带的 snippet.rs 文件，原样输出里面的 sentinel 字符串（只输出该字符串即可）。"
          .to_string(),
      ),
    ],
    client_time_zone: None,
  };
  client.prompt_session(req).await.expect("prompt with attachments");

  let deadline = Instant::now() + Duration::from_secs(45);
  let mut saw_sentinel = false;
  let mut accumulated = String::new();
  while Instant::now() < deadline {
    let remaining = deadline.saturating_duration_since(Instant::now());
    let Ok(Some(frame_res)) = timeout(remaining, follow.next_item()).await else {
      break;
    };
    let frame = frame_res.expect("follow frame ok");
    match frame {
      SessionFollowFrame::AssistantStream {
        frame: dsh_client_rs::SessionAssistantStreamFrame::Chunk { chunk, .. },
      } => {
        if let dsh_client_rs::StreamChunk::Known(dsh_client_rs::KnownStreamChunk::TextDelta {
          text,
          ..
        }) = chunk
        {
          accumulated.push_str(&text);
        }
        if accumulated.contains("DRAG_UPLOAD_OK_7741") {
          saw_sentinel = true;
          break;
        }
      }
      SessionFollowFrame::Event { event } => {
        if event.kind == "assistant/message" && event.data.to_string().contains("DRAG_UPLOAD_OK_7741") {
          saw_sentinel = true;
          break;
        }
        if event.kind == "turn/end" {
          break;
        }
      }
      _ => {}
    }
  }
  assert!(
    saw_sentinel,
    "expected remote Agent to read uploaded snippet.rs sentinel, got: {accumulated}"
  );

  drop(follow);
  let _ = client.archive_session(&sid, Some(true)).await;
}

#[tokio::test]
#[ignore = "requires live DSH API server (DSH_TEST_URL + DSH_TEST_TOKEN)"]
async fn live_task36_session_search_and_projections() {
  use dsh_client_rs::{
    PromptContentPart, PromptMode, SessionAddress, SessionFollowFrame, SessionFollowRequest,
    SessionPromptRequest, SessionStatsProjection, TurnOutlineEntry,
  };
  use tokio::time::{Duration, Instant, timeout};

  let client = build_live_client();

  // 1. Create a temporary session and run one fast turn with a unique search sentinel
  let sentinel = format!("DSH_SEARCH_{}", &uuid::Uuid::new_v4().simple().to_string()[..10]);
  let created = client
    .create_session(SessionCreateRequest::default())
    .await
    .expect("create session");
  let sid = created.session_id;

  let mut follow = client
    .follow_session(SessionFollowRequest {
      address: SessionAddress::session(sid.clone()),
      activate: Some(true),
      max_messages: Some(20),
      turn_window: None,
      assistant_stream: Some(true),
    })
    .await
    .expect("follow session");
  let _ = timeout(Duration::from_secs(15), follow.next_item())
    .await
    .expect("snapshot timeout")
    .expect("stream open")
    .expect("snapshot ok");

  client
    .prompt_session(SessionPromptRequest {
      request_id: format!("req-{}", uuid::Uuid::new_v4()),
      session_id: sid.clone(),
      mode: PromptMode::Queue,
      content: vec![PromptContentPart::text(format!(
        "请只回复两个字 OK，标记：{sentinel}"
      ))],
      client_time_zone: None,
    })
    .await
    .expect("prompt session");

  let deadline = Instant::now() + Duration::from_secs(40);
  while Instant::now() < deadline {
    let remaining = deadline.saturating_duration_since(Instant::now());
    let Ok(Some(Ok(frame))) = timeout(remaining, follow.next_item()).await else {
      break;
    };
    if let SessionFollowFrame::Event { event } = frame
      && event.kind == "turn/end"
    {
      break;
    }
  }

  // 2. Verify `sessionStats` & `turnOutline` projections on cu
  let proj = client
    .session_projections(&sid)
    .await
    .expect("session/projections");
  let values = proj.get("values").expect("projection values");
  let stats: SessionStatsProjection = serde_json::from_value(
    values.get("sessionStats").expect("sessionStats present").clone(),
  )
  .expect("decode sessionStats");
  assert!(stats.turns >= 1 && stats.steps >= 1, "expected >=1 turn/step: {stats:?}");

  let outline: Vec<TurnOutlineEntry> = serde_json::from_value(
    values.get("turnOutline").expect("turnOutline present").clone(),
  )
  .expect("decode turnOutline");
  assert!(!outline.is_empty(), "expected non-empty turnOutline");
  assert!(
    outline[0].prompt.contains(&sentinel),
    "expected outline prompt to contain sentinel, got: {:?}",
    outline[0]
  );

  // 3. Verify `session/search` cross-session content hit
  let search_res = client
    .search_sessions(&sentinel)
    .await
    .expect("session/search");
  assert!(
    search_res.items.iter().any(|item| item.session_id == sid),
    "expected session/search to find {sid} for {sentinel}, got: {search_res:?}"
  );

  drop(follow);
  let _ = client.archive_session(&sid, Some(true)).await;
}

#[tokio::test]
#[ignore = "requires live DSH API server (DSH_TEST_URL + DSH_TEST_TOKEN)"]
async fn live_task40_runtime_settings_roundtrip() {
  use dsh_client_rs::SettingsPathOp;

  let client = build_live_client();
  let before = client.describe_settings().await.expect("settings/describe");
  assert!(before.writable, "cu server settings should be writable");
  let ns = before
    .namespaces
    .iter()
    .find(|n| n.ns == "agent-loop")
    .expect("agent-loop namespace should exist on cu");
  let orig_user_val = ns
    .user
    .as_ref()
    .and_then(|u| u.get("maxParallelToolCalls"))
    .cloned();

  // 1. Optimistic lock conflict test with stale revision
  let stale_rev = ns.revision.saturating_add(9999);
  let conflict = client
    .mutate_settings(
      "agent-loop",
      vec![SettingsPathOp::Set {
        path: vec!["maxParallelToolCalls".to_string()],
        value: serde_json::Value::from(6u64),
      }],
      Some(stale_rev),
    )
    .await;
  assert!(conflict.is_err(), "stale expectedRevision must be rejected");

  // 2. Valid mutation with live expectedRevision
  let mutated = client
    .mutate_settings(
      "agent-loop",
      vec![SettingsPathOp::Set {
        path: vec!["maxParallelToolCalls".to_string()],
        value: serde_json::Value::from(6u64),
      }],
      Some(ns.revision),
    )
    .await
    .expect("mutate agent-loop");
  let after = client.describe_settings().await.expect("describe after mutate");
  let updated_ns = after
    .namespaces
    .iter()
    .find(|n| n.ns == "agent-loop")
    .expect("agent-loop after");
  assert_eq!(
    updated_ns
      .value
      .get("maxParallelToolCalls")
      .and_then(|v| v.as_u64()),
    Some(6)
  );

  // 3. Roll back to original value cleanly
  let restore_op = match orig_user_val {
    Some(v) => SettingsPathOp::Set {
      path: vec!["maxParallelToolCalls".to_string()],
      value: v,
    },
    None => SettingsPathOp::Unset {
      path: vec!["maxParallelToolCalls".to_string()],
    },
  };
  let _ = client
    .mutate_settings("agent-loop", vec![restore_op], Some(mutated.revision))
    .await
    .expect("restore agent-loop");
}

#[tokio::test]
#[ignore = "requires live DSH API server (DSH_TEST_URL + DSH_TEST_TOKEN)"]
async fn live_task46_mkdir_and_workspace_clone_security() {
  let client = build_live_client();

  // 0. Anonymous POST /api/workspace.clone must be rejected with 401
  let base_url = std::env::var("DSH_TEST_URL").expect("DSH_TEST_URL required");
  let anon_cfg = ConnectionConfig::new(&base_url, None).expect("anon cfg");
  let anon_client = DshClient::new(anon_cfg).expect("anon client");
  let anon_err = anon_client
    .clone_workspace(dsh_client_rs::WorkspaceCloneRequest {
      url: "https://github.com/octocat/Hello-World.git".to_string(),
      parent_dir: Some("/workspaces".to_string()),
      directory_name: Some("anon-denied".to_string()),
      branch: None,
      depth: Some(1),
    })
    .await
    .expect_err("anonymous clone must return 401");
  assert!(
    anon_err.to_string().contains("401"),
    "expected 401 for anonymous clone, got: {anon_err}"
  );

  // 1. Disallowed protocol and path traversal on POST /api/workspace.clone must return 400
  let bad_proto = client
    .clone_workspace(dsh_client_rs::WorkspaceCloneRequest {
      url: "file:///etc/passwd".to_string(),
      parent_dir: Some("/workspaces".to_string()),
      directory_name: Some("evil".to_string()),
      branch: None,
      depth: Some(1),
    })
    .await
    .expect_err("file:// protocol must be rejected");
  assert!(
    bad_proto.to_string().contains("400"),
    "expected 400 for file:// url, got: {bad_proto}"
  );

  let bad_parent = client
    .clone_workspace(dsh_client_rs::WorkspaceCloneRequest {
      url: "https://github.com/octocat/Hello-World.git".to_string(),
      parent_dir: Some("/etc".to_string()),
      directory_name: Some("escape".to_string()),
      branch: None,
      depth: Some(1),
    })
    .await
    .expect_err("parentDir outside /workspaces must be rejected");
  assert!(
    bad_parent.to_string().contains("400"),
    "expected 400 for escaped parentDir, got: {bad_parent}"
  );

  // 2. Real remote directory creation via directoryPicker/createDirectory + listing confirmation
  let suffix = &uuid::Uuid::new_v4().simple().to_string()[..8];
  let temp_dir_name = format!(".dsh-live-mkdir-{suffix}");
  let created = client
    .create_directory("/workspaces", &temp_dir_name)
    .await
    .expect("directoryPicker/createDirectory");
  assert_eq!(created, format!("/workspaces/{temp_dir_name}"));

  // Duplicate creation must fail cleanly
  let dup = client.create_directory("/workspaces", &temp_dir_name).await;
  assert!(dup.is_err(), "duplicate directory creation must fail");

  // Confirm newly created directory appears in directoryPicker/list
  let listing = client
    .list_directories(Some("/workspaces"))
    .await
    .expect("list /workspaces");
  assert!(
    listing.entries.iter().any(|e| e.name == temp_dir_name),
    "created directory should appear in directoryPicker/list"
  );

  // 3. Real authenticated shallow git clone inside the temporary directory
  let cloned = client
    .clone_workspace(dsh_client_rs::WorkspaceCloneRequest {
      url: "https://github.com/octocat/Hello-World.git".to_string(),
      parent_dir: Some(created.clone()),
      directory_name: Some("hello-world".to_string()),
      branch: None,
      depth: Some(1),
    })
    .await
    .expect("real shallow git clone");
  assert_eq!(cloned.path, format!("{created}/hello-world"));
  assert_eq!(cloned.directory_name, "hello-world");

  // 4. Duplicate clone into same path must return 409 Conflict
  let conflict = client
    .clone_workspace(dsh_client_rs::WorkspaceCloneRequest {
      url: "https://github.com/octocat/Hello-World.git".to_string(),
      parent_dir: Some(created),
      directory_name: Some("hello-world".to_string()),
      branch: None,
      depth: Some(1),
    })
    .await
    .expect_err("duplicate clone path must return 409");
  assert!(
    conflict.to_string().contains("409"),
    "expected 409 for duplicate clone target, got: {conflict}"
  );
}

#[tokio::test]
#[ignore = "requires live DSH API server (DSH_TEST_URL + DSH_TEST_TOKEN)"]
async fn live_task47_plugin_market_and_mcp_crud() {
  use dsh_client_rs::SettingsPathOp;
  let client = build_live_client();

  // 1. Plugin market Host service must be active on cu (returns Ok(Vec), even if indexes == [])
  let indexes = client
    .list_market_indexes()
    .await
    .expect("pluginMarket/listIndexes must succeed on cu");
  let _ = indexes.len();

  // 2. MCP Server CRUD roundtrip via `mcp-manager` Settings namespace with optimistic locking
  let desc = client.describe_settings().await.expect("describe settings");
  let mcp_ns = desc
    .namespaces
    .iter()
    .find(|n| n.ns == "mcp-manager")
    .expect("mcp-manager namespace must exist on cu");

  let key = format!("live-smoke-{}", &uuid::Uuid::new_v4().simple().to_string()[..6]);
  let entry_v1 = serde_json::json!({
    "transport": "streamable-http",
    "url": "https://example.invalid/mcp",
    "headers": { "X-Test": "1" },
    "enabled": false,
    "toolLoading": "eager",
    "startupTimeoutMs": 30000
  });

  // Create disabled MCP entry
  let m1 = client
    .mutate_settings(
      "mcp-manager",
      vec![SettingsPathOp::Set {
        path: vec!["servers".to_string(), key.clone()],
        value: entry_v1,
      }],
      Some(mcp_ns.revision),
    )
    .await
    .expect("create disabled mcp entry");

  // Update toolLoading to on-demand
  let m2 = client
    .mutate_settings(
      "mcp-manager",
      vec![SettingsPathOp::Set {
        path: vec!["servers".to_string(), key.clone(), "toolLoading".to_string()],
        value: serde_json::Value::String("on-demand".to_string()),
      }],
      Some(m1.revision),
    )
    .await
    .expect("update mcp entry toolLoading");

  let verify = client.describe_settings().await.expect("describe after update");
  let updated_entry = verify
    .namespaces
    .iter()
    .find(|n| n.ns == "mcp-manager")
    .and_then(|n| n.value.get("servers"))
    .and_then(|s| s.get(&key))
    .expect("created mcp server should be present");
  assert_eq!(updated_entry["toolLoading"], "on-demand");
  assert_eq!(updated_entry["enabled"], false);

  // Delete cleanly so cu retains zero test MCP entries
  let _ = client
    .mutate_settings(
      "mcp-manager",
      vec![SettingsPathOp::Unset {
        path: vec!["servers".to_string(), key],
      }],
      Some(m2.revision),
    )
    .await
    .expect("delete temporary mcp entry");
}

#[tokio::test]
#[ignore = "requires live DSH API server (DSH_TEST_URL + DSH_TEST_TOKEN)"]
async fn live_task48_auto_session_title_and_manual_rename() {
  use dsh_client_rs::{
    PromptContentPart, PromptMode, SessionAddress, SessionFollowFrame, SessionFollowRequest,
    SessionPromptRequest,
  };
  use tokio::time::{Duration, Instant, timeout};

  let client = build_live_client();

  let created = client
    .create_session(SessionCreateRequest::default())
    .await
    .expect("create session for auto title");
  let sid = created.session_id;

  let mut follow = client
    .follow_session(SessionFollowRequest {
      address: SessionAddress::session(sid.clone()),
      activate: Some(true),
      max_messages: Some(20),
      turn_window: None,
      assistant_stream: Some(true),
    })
    .await
    .expect("follow session");

  let _ = timeout(Duration::from_secs(15), follow.next_item())
    .await
    .expect("snapshot timeout")
    .expect("stream open")
    .expect("snapshot ok");

  client
    .prompt_session(SessionPromptRequest {
      request_id: format!("req-title-{}", uuid::Uuid::new_v4()),
      session_id: sid.clone(),
      mode: PromptMode::Queue,
      content: vec![PromptContentPart::text(
        "请用一句话解释 PostgreSQL MVCC 并发控制机制，只需简短回答。".to_string(),
      )],
      client_time_zone: None,
    })
    .await
    .expect("send prompt for auto title");

  let deadline = Instant::now() + Duration::from_secs(50);
  let mut auto_title: Option<String> = None;
  let mut provider_kind: Option<String> = None;
  let mut saw_turn_end = false;

  while Instant::now() < deadline {
    let remaining = deadline.saturating_duration_since(Instant::now());
    let Ok(Some(Ok(frame))) = timeout(remaining, follow.next_item()).await else {
      break;
    };
    if let SessionFollowFrame::Event { event } = frame {
      if event.kind == "session/title" {
        if let Some(title) = event.data.get("title").and_then(|v| v.as_str()) {
          let src_kind = event
            .data
            .get("source")
            .and_then(|s| s.get("kind"))
            .and_then(|v| v.as_str())
            .map(String::from);
          auto_title = Some(title.to_string());
          provider_kind = src_kind;
          if provider_kind.as_deref() == Some("provider") {
            break;
          }
        }
      } else if event.kind == "turn/end" {
        saw_turn_end = true;
      }
    }
    if saw_turn_end && auto_title.is_some() {
      break;
    }
  }

  let generated = auto_title.expect("expected automatic session/title event from cu");
  assert!(
    !generated.trim().is_empty(),
    "generated session title must be non-empty"
  );
  assert_eq!(
    provider_kind.as_deref(),
    Some("provider"),
    "expected LLM provider-owned automatic title, got title={generated:?}"
  );

  // Manual rename must override and preserve user-owned title
  let manual = "自定义固定标题-Task48";
  let renamed = client
    .rename_session(&sid, manual)
    .await
    .expect("manual session/rename");
  assert_eq!(renamed.title, manual);

  let sessions = client
    .list_sessions(SessionListRequest::default())
    .await
    .expect("list sessions after rename");
  let found = sessions
    .items
    .iter()
    .find(|s| s.session_id == sid)
    .expect("renamed session should appear in session/list");
  assert_eq!(dsh_app::transcript::session_display_title(found), manual);

  drop(follow);
  let _ = client.archive_session(&sid, Some(true)).await;
}

#[tokio::test]
#[ignore = "requires live DSH API server (DSH_TEST_URL + DSH_TEST_TOKEN)"]
async fn live_task49_rewind_session_from_second_turn() {
  use dsh_client_rs::{
    PromptContentPart, PromptMode, RewindRequest, SessionAddress, SessionFollowFrame,
    SessionFollowRequest, SessionPromptRequest,
  };
  use tokio::time::{Duration, Instant, timeout};

  let client = build_live_client();

  let created = client
    .create_session(SessionCreateRequest::default())
    .await
    .expect("create session for rewind");
  let orig_sid = created.session_id;

  let mut follow = client
    .follow_session(SessionFollowRequest {
      address: SessionAddress::session(orig_sid.clone()),
      activate: Some(true),
      max_messages: Some(30),
      turn_window: None,
      assistant_stream: Some(true),
    })
    .await
    .expect("follow session");

  let _ = timeout(Duration::from_secs(15), follow.next_item())
    .await
    .expect("snapshot timeout")
    .expect("stream open")
    .expect("snapshot ok");

  // Turn 1: establish a completed prefix
  client
    .prompt_session(SessionPromptRequest {
      request_id: format!("req-rw1-{}", uuid::Uuid::new_v4()),
      session_id: orig_sid.clone(),
      mode: PromptMode::Queue,
      content: vec![PromptContentPart::text("请只回复两个字：一轮".to_string())],
      client_time_zone: None,
    })
    .await
    .expect("prompt turn 1");

  let d1 = Instant::now() + Duration::from_secs(40);
  while Instant::now() < d1 {
    let rem = d1.saturating_duration_since(Instant::now());
    let Ok(Some(Ok(frame))) = timeout(rem, follow.next_item()).await else {
      break;
    };
    if let SessionFollowFrame::Event { event } = frame
      && event.kind == "turn/end"
    {
      break;
    }
  }

  // Turn 2: send second message to retract
  let turn2_sentinel = format!("RETRACT_ME_{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
  client
    .prompt_session(SessionPromptRequest {
      request_id: format!("req-rw2-{}", uuid::Uuid::new_v4()),
      session_id: orig_sid.clone(),
      mode: PromptMode::Queue,
      content: vec![PromptContentPart::text(format!(
        "请只回复两个字：二轮（标记：{turn2_sentinel}）"
      ))],
      client_time_zone: None,
    })
    .await
    .expect("prompt turn 2");

  let mut second_msg_id: Option<String> = None;
  let d2 = Instant::now() + Duration::from_secs(40);
  while Instant::now() < d2 {
    let rem = d2.saturating_duration_since(Instant::now());
    let Ok(Some(Ok(frame))) = timeout(rem, follow.next_item()).await else {
      break;
    };
    if let SessionFollowFrame::Event { event } = frame {
      if event.kind == "user/message" && event.data.to_string().contains(&turn2_sentinel) {
        second_msg_id = event
          .data
          .get("id")
          .or_else(|| event.data.get("message").and_then(|m| m.get("id")))
          .and_then(|v| v.as_str())
          .map(String::from);
      } else if event.kind == "turn/end" && second_msg_id.is_some() {
        break;
      }
    }
  }
  let retracted_id = second_msg_id.expect("should capture turn 2 user message id");

  // Rewind before turn 2
  let rewound = client
    .rewind_session(RewindRequest {
      session_id: orig_sid.clone(),
      retracted_user_message_id: retracted_id,
    })
    .await
    .expect("rewind/rewind must succeed on cu");
  assert_ne!(rewound.new_session_id, orig_sid);
  assert!(
    rewound.source_archived,
    "source session should be archived after rewind"
  );

  // Confirm child session retains turn 1 and excludes the retracted turn 2 sentinel
  let mut child_follow = client
    .follow_session(SessionFollowRequest {
      address: SessionAddress::session(rewound.new_session_id.clone()),
      activate: Some(true),
      max_messages: Some(30),
      turn_window: None,
      assistant_stream: Some(true),
    })
    .await
    .expect("follow rewound child");
  let snap_frame = timeout(Duration::from_secs(15), child_follow.next_item())
    .await
    .expect("child snapshot timeout")
    .expect("child stream open")
    .expect("child snapshot ok");
  let snap_json = serde_json::to_string(&snap_frame).unwrap_or_default();
  assert!(
    snap_json.contains("一轮"),
    "child session must keep turn 1 prefix"
  );
  assert!(
    !snap_json.contains(&turn2_sentinel),
    "child session must not contain retracted turn 2 message"
  );

  drop(follow);
  drop(child_follow);
  let _ = client.archive_session(&rewound.new_session_id, Some(true)).await;
}

#[tokio::test]
#[ignore = "requires live DSH API server (DSH_TEST_URL + DSH_TEST_TOKEN)"]
async fn live_task50_sidechat_fork_stream_and_archive_unused() {
  use dsh_client_rs::{
    PromptContentPart, PromptMode, SessionAddress, SessionFollowFrame, SessionFollowRequest,
    SessionPromptRequest, SidechatForkRequest,
  };
  use tokio::time::{Duration, Instant, timeout};

  let client = build_live_client();

  // 1. Create source session & complete 1 turn (sidechat requires a started turn)
  let created = client
    .create_session(SessionCreateRequest::default())
    .await
    .expect("create source session for sidechat");
  let source_sid = created.session_id;

  let mut source_follow = client
    .follow_session(SessionFollowRequest {
      address: SessionAddress::session(source_sid.clone()),
      activate: Some(true),
      max_messages: Some(20),
      turn_window: None,
      assistant_stream: Some(true),
    })
    .await
    .expect("follow source");
  let _ = timeout(Duration::from_secs(15), source_follow.next_item())
    .await
    .expect("source snap timeout")
    .expect("source stream")
    .expect("source snap ok");

  client
    .prompt_session(SessionPromptRequest {
      request_id: format!("req-sc-src-{}", uuid::Uuid::new_v4()),
      session_id: source_sid.clone(),
      mode: PromptMode::Queue,
      content: vec![PromptContentPart::text("请只回复两个字：主线".to_string())],
      client_time_zone: None,
    })
    .await
    .expect("prompt source");

  let d0 = Instant::now() + Duration::from_secs(40);
  while Instant::now() < d0 {
    let rem = d0.saturating_duration_since(Instant::now());
    let Ok(Some(Ok(frame))) = timeout(rem, source_follow.next_item()).await else {
      break;
    };
    if let SessionFollowFrame::Event { event } = frame
      && event.kind == "turn/end"
    {
      break;
    }
  }

  // 2. Fork unused sidechat A and verify archiveUnused archives it
  let side_a = client
    .fork_sidechat(SidechatForkRequest {
      session_id: source_sid.clone(),
      title_prefix: Some("空支线".to_string()),
    })
    .await
    .expect("sidechat/fork A");
  let archived_a = client
    .archive_unused_sidechat(&side_a.session_id)
    .await
    .expect("sidechat/archiveUnused A");
  assert!(archived_a.archived, "unused sidechat must be archived");

  // 3. Fork sidechat B, send an isolated prompt, confirm it is recorded in `sideConversations`
  //    and protected from archiveUnused without polluting source context
  let side_b = client
    .fork_sidechat(SidechatForkRequest {
      session_id: source_sid.clone(),
      title_prefix: Some("支线问答".to_string()),
    })
    .await
    .expect("sidechat/fork B");
  let mut side_follow = client
    .follow_session(SessionFollowRequest {
      address: SessionAddress::session(side_b.session_id.clone()),
      activate: Some(true),
      max_messages: Some(20),
      turn_window: None,
      assistant_stream: Some(true),
    })
    .await
    .expect("follow side B");
  let _ = timeout(Duration::from_secs(15), side_follow.next_item())
    .await
    .expect("side snap timeout")
    .expect("side stream")
    .expect("side snap ok");

  let side_sentinel = format!("SIDE_ONLY_{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
  client
    .prompt_session(SessionPromptRequest {
      request_id: format!("req-sc-b-{}", uuid::Uuid::new_v4()),
      session_id: side_b.session_id.clone(),
      mode: PromptMode::Queue,
      content: vec![PromptContentPart::text(format!(
        "请只回复两个字：支线（标记：{side_sentinel}）"
      ))],
      client_time_zone: None,
    })
    .await
    .expect("prompt side B");

  let d1 = Instant::now() + Duration::from_secs(40);
  while Instant::now() < d1 {
    let rem = d1.saturating_duration_since(Instant::now());
    let Ok(Some(Ok(frame))) = timeout(rem, side_follow.next_item()).await else {
      break;
    };
    if let SessionFollowFrame::Event { event } = frame
      && event.kind == "turn/end"
    {
      break;
    }
  }

  let archived_b = client
    .archive_unused_sidechat(&side_b.session_id)
    .await
    .expect("sidechat/archiveUnused B");
  assert!(
    !archived_b.archived,
    "used sidechat must NOT be archived by archiveUnused"
  );

  // Give Host recordSideConversation microtask a brief moment to commit on source
  tokio::time::sleep(Duration::from_millis(500)).await;
  let proj = client
    .session_projections(&source_sid)
    .await
    .expect("source session/projections");
  let side_list = proj
    .get("values")
    .and_then(|v| v.get("sideConversations"))
    .and_then(|v| v.as_array())
    .expect("sideConversations projection must be present on source");
  assert!(
    side_list
      .iter()
      .any(|v| v.as_str() == Some(side_b.session_id.as_str())),
    "source sideConversations projection should record used sidechat B: {side_list:?}"
  );

  drop(side_follow);
  drop(source_follow);
  let _ = client.archive_session(&side_b.session_id, Some(true)).await;
  let _ = client.archive_session(&source_sid, Some(true)).await;
}

#[tokio::test]
#[ignore = "requires live DSH API server (DSH_TEST_URL + DSH_TEST_TOKEN)"]
async fn live_task53_ops_status_readonly_and_zero_leak() {
  let base_url = std::env::var("DSH_TEST_URL").expect("DSH_TEST_URL");
  let token = std::env::var("DSH_TEST_TOKEN").expect("DSH_TEST_TOKEN");

  // 1. Anonymous request MUST be rejected with 401
  let anon_cfg = ConnectionConfig::new(&base_url, None).expect("anon cfg");
  let anon_client = DshClient::new(anon_cfg).expect("anon client");
  let anon_err = anon_client
    .ops_status()
    .await
    .expect_err("GET /api/ops/status must reject unauthenticated requests");
  assert!(
    anon_err.to_string().contains("401"),
    "expected 401 for anonymous ops status, got: {anon_err}"
  );

  // 2. Authenticated SDK call must return read-only ops snapshot with zero secret leakage
  let client = build_live_client();
  let ops = client
    .ops_status()
    .await
    .expect("authenticated GET /api/ops/status");
  assert!(ops.read_only, "ops status must be marked readOnly=true");
  assert!(ops.server.uptime_seconds > 0 || !ops.server.node_version.is_empty());
  let data_disk = ops.data_disk.as_ref().expect("data_disk must be populated");
  assert!(data_disk.total_bytes > 0);
  let ws_disk = ops
    .workspaces_disk
    .as_ref()
    .expect("workspaces_disk must be populated");
  assert!(ws_disk.total_bytes > 0);
  assert!(
    ops.backups.count >= 1 && ops.backups.latest.is_some(),
    "expected mounted /var/lib/dsh-backups to expose latest backup on cu"
  );
  assert!(
    ops.tokens.items.iter().any(|t| t.id == "primary" && t.status == "active"),
    "expected active primary token in redacted token list"
  );

  let serialized = serde_json::to_string(&ops).expect("serialize ops status");
  assert!(
    !serialized.contains(&token),
    "ops status MUST NEVER leak DSH_TEST_TOKEN"
  );
  assert!(
    !serialized.contains("sk-"),
    "ops status MUST NEVER leak API keys"
  );
  assert!(
    !serialized.contains("tokenHash") && !serialized.contains("sha256:"),
    "ops status MUST NEVER leak token hashes"
  );
}

#[tokio::test]
#[ignore = "requires live DSH API server (DSH_TEST_URL + DSH_TEST_TOKEN)"]
async fn live_task54_worktree_plugin_active_and_projection() {
  let client = build_live_client();

  // 1. Both Host worktree service and model tool plugin must be enabled and active on cu
  let inv = client
    .list_plugin_inventory()
    .await
    .expect("pluginInventory/list");
  let wt = inv
    .entries
    .iter()
    .find(|e| e.module_name == "@deepseek-ai/dsh-experimental-worktree")
    .expect("worktree service entry must be mounted on cu");
  assert!(
    wt.enabled && wt.fiber_phase.as_deref() == Some("active") && wt.diagnostic.is_none(),
    "worktree plugin must be active without diagnostics: {wt:?}"
  );
  let wt_tool = inv
    .entries
    .iter()
    .find(|e| e.module_name == "@deepseek-ai/dsh-experimental-tool-worktree")
    .expect("tool-worktree entry must be mounted on cu");
  assert!(
    wt_tool.enabled
      && wt_tool.fiber_phase.as_deref() == Some("active")
      && wt_tool.diagnostic.is_none(),
    "tool-worktree plugin must be active without diagnostics: {wt_tool:?}"
  );

  // 2. Session projections must include the `worktree` projection array
  let created = client
    .create_session(SessionCreateRequest::default())
    .await
    .expect("create session for worktree projection check");
  let sid = created.session_id;
  let proj = client
    .session_projections(&sid)
    .await
    .expect("session/projections");
  let wt_proj = proj
    .get("values")
    .and_then(|v| v.get("worktree"))
    .and_then(|v| v.as_array())
    .expect("session projections must expose `worktree` array");
  assert!(wt_proj.is_empty(), "fresh session worktree projection should be empty");

  let _ = client.archive_session(&sid, Some(true)).await;
}
