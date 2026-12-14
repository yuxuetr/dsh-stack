//! Live verification of `dsh-app` multi-Host config, `probe_host`, and switching against a remote DSH Server.

use dsh_app::hosts::{HostProfile, HostsStore, probe_host};

#[tokio::test]
#[ignore = "requires live DSH API server (DSH_TEST_URL + DSH_TEST_TOKEN)"]
async fn live_cu_multi_host_probe_and_switch_verification() {
  let base_url = std::env::var("DSH_TEST_URL").expect("DSH_TEST_URL required");
  let token = std::env::var("DSH_TEST_TOKEN").expect("DSH_TEST_TOKEN required");

  let mut store = HostsStore::default();
  store.apply_env_overrides(Some(base_url.clone()), Some(token), Some("remote-live".into()));
  let active = store.active_host().expect("active host").clone();
  assert!(active.has_token());

  // 1. Valid credentials -> health ready + auth OK + models/presets populated.
  let ok_probe = probe_host(&active).await.expect("probe cu host");
  assert!(ok_probe.health.ok && ok_probe.health.ready);
  assert!(ok_probe.auth_ok, "expected auth_ok=true, got: {ok_probe}");
  assert!(ok_probe.model_count >= 1);
  assert!(ok_probe.preset_count >= 1);

  // 2. Add second profile pointing to same URL with invalid token -> health OK, auth rejected cleanly.
  let bad = HostProfile::new("remote-bad-token", base_url, "invalid-token-for-probe");
  let bad_id = bad.id.clone();
  store.upsert(bad);
  assert!(store.set_active(&bad_id));
  let bad_probe = probe_host(store.active_host().unwrap())
    .await
    .expect("probe with bad token should still report health");
  assert!(bad_probe.health.ok);
  assert!(!bad_probe.auth_ok);
  assert!(bad_probe.auth_error.is_some());

  // 3. Switch back to cu host cleanly.
  assert!(store.set_active(&active.id));
  assert_eq!(store.active_host().unwrap().id, active.id);
}
