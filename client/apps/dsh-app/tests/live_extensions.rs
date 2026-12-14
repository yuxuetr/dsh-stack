//! Live verification: remote server plugins/bundles, skills catalog,
//! and live MCP server watch against a remote DSH Server.

use std::time::Duration;

use dsh_app::hosts::HostsStore;
use dsh_client_rs::SessionCreateRequest;

#[tokio::test]
#[ignore = "requires live DSH API server (DSH_TEST_URL + DSH_TEST_TOKEN)"]
async fn live_cu_plugins_skills_and_mcp_verification() {
  let base_url = std::env::var("DSH_TEST_URL").expect("DSH_TEST_URL required");
  let token = std::env::var("DSH_TEST_TOKEN").expect("DSH_TEST_TOKEN required");

  let mut store = HostsStore::default();
  store.apply_env_overrides(Some(base_url), Some(token), Some("remote-ext".into()));
  let client = store
    .active_host()
    .expect("active host")
    .build_client()
    .expect("build client");

  let _gen = client.connect().await.expect("mux connect");

  // 1. Server plugins / bundles + active Host inventory
  let bundles = client
    .list_bundles(None)
    .await
    .expect("pluginManager/listBundles");
  assert!(
    bundles.len() >= 10,
    "expected shipped bundles from cu, got {}",
    bundles.len()
  );

  let inventory = client
    .list_plugin_inventory()
    .await
    .expect("pluginInventory/list");
  assert!(!inventory.entries.is_empty());
  const ALLOWED_HOST_ONLY_CONTROLLERS: &[&str] = &[
    "@deepseek-ai/dsh-client-ui-rewind",
    "@deepseek-ai/dsh-client-ui-sidechat",
  ];
  assert!(
    inventory.entries.iter().all(|e| {
      !e.module_name.contains("web-runtime")
        && !e.module_name.contains("frontend-static")
        && !e.module_name.contains("client-modules")
        && (!e.module_name.contains("client-ui-")
          || ALLOWED_HOST_ONLY_CONTROLLERS.contains(&e.module_name.as_str()))
    }),
    "API server must remain clientless (only allowlisted Host-only RPC controllers permitted)"
  );

  // 2. Skills discovery scoped to workspace session
  let ws = client
    .create_workspace("/workspaces/smoke-demo")
    .await
    .expect("workspace/create");
  let session = client
    .create_session(SessionCreateRequest {
      workspace_id: Some(ws.workspace.workspace_id),
      ..SessionCreateRequest::default()
    })
    .await
    .expect("session/create");
  let skills = client
    .list_skills(&session.session_id)
    .await
    .expect("skills/list");
  assert!(
    skills.skills.iter().any(|s| s.name == "smoke-check"),
    "expected smoke-check skill in workspace"
  );
  let _ = client.archive_session(&session.session_id, Some(false)).await;

  // 3. Live MCP stream (`mcpManager/watch`)
  let mut mcp_stream = client.watch_mcp().await.expect("mcpManager/watch");
  let initial_mcp = tokio::time::timeout(Duration::from_secs(10), mcp_stream.next_item())
    .await
    .expect("mcp watch timeout")
    .expect("mcp watch ended")
    .expect("mcp watch frame ok");
  // Even with 0 configured MCP servers, the stream delivers a valid initial Vec snapshot.
  let _ = initial_mcp.len();

  mcp_stream.cancel();
  client.close();
}
