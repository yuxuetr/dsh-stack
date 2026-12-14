use dsh_client_rs::{
  ConnectionConfig, DshClient, RemoteEventDownlinkFrame, SessionAddress, SessionFollowFrame,
  SessionFollowRequest, SessionListRequest, WorkspaceByteReadOptions, WorkspaceFileRange,
  WorkspaceFollowFrame,
};

fn build_live_client() -> DshClient {
  let base_url =
    std::env::var("DSH_TEST_URL").unwrap_or_else(|_| "https://dsh.example.com".to_string());
  let token = std::env::var("DSH_TEST_TOKEN")
    .expect("set DSH_TEST_TOKEN to run ignored live integration tests");
  let config = ConnectionConfig::new(&base_url, Some(token)).expect("valid ConnectionConfig");
  let bypass_proxy = config.is_loopback();
  DshClient::new_with_options(config, bypass_proxy).expect("dsh client")
}

#[tokio::test]
#[ignore = "requires live DSH API server (DSH_TEST_URL + DSH_TEST_TOKEN)"]
async fn live_cu_full_read_and_stream_verification() {
  let client = build_live_client();

  // 1. /healthz
  let health = client.healthz().await.expect("healthz");
  assert!(health.ok && health.ready);
  assert_eq!(health.mode.as_deref(), Some("api-server"));

  // 2. Core unary metadata endpoints
  let sessions = client
    .list_sessions(SessionListRequest::default())
    .await
    .expect("session/list");
  let catalog = client.models_catalog().await.expect("models/catalog");
  assert!(!catalog.groups.is_empty(), "models/catalog should have provider groups");

  let settings = client
    .describe_settings()
    .await
    .expect("settings/describe");
  assert!(!settings.namespaces.is_empty());

  let presets = client
    .list_agent_presets()
    .await
    .expect("agentPresets/list");
  assert!(
    presets.presets.iter().any(|p| p.id == "standard" && p.is_default),
    "standard preset must be default"
  );

  let inventory = client
    .list_plugin_inventory()
    .await
    .expect("pluginInventory/list");
  assert!(!inventory.entries.is_empty());

  let bundles = client
    .list_bundles(None)
    .await
    .expect("pluginManager/listBundles");
  assert!(!bundles.is_empty());

  let dirs = client
    .list_directories(Some("/workspaces"))
    .await
    .expect("directoryPicker/list");
  assert_eq!(dirs.path, "/workspaces");

  // 3. Multiplexed WebSocket streams ($events, workspace/follow, session/control, mcpManager/watch)
  let generation = client.connect().await.expect("connect /api/remote.mux");
  assert_eq!(generation, 1);

  let mut events = client.open_events().await.expect("open $events");
  let ready = events
    .next_item()
    .await
    .expect("ready item")
    .expect("ok ready");
  assert!(matches!(ready, RemoteEventDownlinkFrame::Ready { .. }));

  let mut ws_follow = client
    .follow_workspaces()
    .await
    .expect("workspace/follow");
  let ws_first = ws_follow
    .next_item()
    .await
    .expect("workspace baseline")
    .expect("ok baseline");
  assert!(matches!(ws_first, WorkspaceFollowFrame::Baseline { .. }));

  let mut mcp_watch = client.watch_mcp().await.expect("mcpManager/watch");
  let _mcp_first = mcp_watch
    .next_item()
    .await
    .expect("mcp initial snapshot")
    .expect("ok mcp snapshot");

  // 4. If a session exists (e.g. from Phase 1 smoke test), verify session/follow + workspaceFiles/list/read/readBytes!
  if let Some(first_session) = sessions.items.first() {
    let sid = &first_session.session_id;

    let mut s_follow = client
      .follow_session(SessionFollowRequest {
        address: SessionAddress::session(sid.clone()),
        max_messages: Some(20),
        turn_window: None,
        activate: Some(false),
        assistant_stream: Some(true),
      })
      .await
      .expect("session/follow");
    let snap = s_follow
      .next_item()
      .await
      .expect("session snapshot")
      .expect("ok snapshot");
    assert!(matches!(snap, SessionFollowFrame::Snapshot { .. }));

    let skills = client.list_skills(sid.clone()).await.expect("skills/list");
    let _ = skills.skills.len();

    let listing = client
      .list_workspace_files(sid.clone(), ".")
      .await
      .expect("workspaceFiles/list");
    assert_eq!(listing.path, "");
    if let Some(first_file) = listing.entries.iter().find(|e| e.entry_type == "file") {
      let text = client
        .read_workspace_file(sid.clone(), &first_file.name, WorkspaceFileRange::default())
        .await
        .expect("workspaceFiles/read");
      let bin = client
        .read_workspace_file_bytes(
          sid.clone(),
          &first_file.name,
          WorkspaceByteReadOptions::default(),
        )
        .await
        .expect("workspaceFiles/readBytes multipart");
      let bin_str = String::from_utf8(bin.data.clone()).expect("utf8 file");
      assert_eq!(bin_str.trim_end_matches('\n'), text.text);
    }
  }

  client.close();
}
