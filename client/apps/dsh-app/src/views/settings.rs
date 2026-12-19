//! Remote Server Settings Workbench:
//! 1. Visual LLM Providers & Model Discovery (`llm/{listProviders,listConfigurableProviders,discoverModels}` + `settings/mutate`)
//! 2. Encrypted Credentials Manager (`credentials/{describe,set,unset}` — write-only, never displays raw secrets)
//! 3. Advanced Namespace JSON Editor (`settings/{describe,update,replace}` with `expectedRevision` optimistic lock)

use std::collections::{BTreeMap, BTreeSet};

use dioxus::prelude::*;
use dioxus_shadcn::{
  Alert, AlertDescription, AlertStyle, AlertVariant, Badge, BadgeSize, BadgeStyle, BadgeVariant,
  Button, ButtonSize, ButtonVariant, Card, CardContent, CardDescription, CardHeader, CardTitle,
  Collapsible, CollapsibleContent, CollapsibleTrigger, Empty, EmptyActions, EmptyDescription,
  EmptyHeader, EmptyTitle, InputSize, Label, NativeSelect, NativeSelectOption,
  NativeSelectSize, Separator, Switch, SwitchSize, Tabs, TabsContent, TabsList, TabsTrigger,
  TabsVariant, TextareaSize, Theme,
};
use crate::ime_input::{Input, Textarea};
use dsh_client_rs::{
  CredentialInfo, LlmConfigurableProvider, LlmDiscoveredModel, LlmModelDiscoveryRequest,
  LlmProviderInfo, SettingsDescribeValue, SettingsNamespaceView, SettingsPathOp,
};
use serde_json::{Map, Value, json};

use crate::hosts::ComposerSendMode;
use crate::i18n::{CopyKey, Locale};
use crate::state::{AppState, BannerKind, NavSection};
use crate::views::notifications::NotificationsTab;

const CREDENTIAL_DESCRIBE_BATCH: usize = 64;

const COMMON_CREDENTIAL_REFS: &[&str] = &[
  "DEEPSEEK_API_KEY",
  "OPENAI_API_KEY",
  "ANTHROPIC_API_KEY",
  "GEMINI_API_KEY",
  "OPENROUTER_API_KEY",
];

/// Validate a POSIX-style credential reference name (`^[A-Za-z_][A-Za-z0-9_]*$`).
pub fn is_valid_credential_ref(raw: &str) -> bool {
  let mut bytes = raw.bytes();
  let Some(first) = bytes.next() else {
    return false;
  };
  if !(first.is_ascii_alphabetic() || first == b'_') {
    return false;
  }
  bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Derive the conventional credential reference for a provider route key (e.g. `openrouter` -> `OPENROUTER_API_KEY`).
pub fn derive_key_ref(provider: &str) -> String {
  let mut out = String::new();
  for ch in provider.chars() {
    if ch.is_ascii_alphanumeric() {
      out.push(ch.to_ascii_uppercase());
    } else if !out.ends_with('_') {
      out.push('_');
    }
  }
  let trimmed = out.trim_matches('_');
  if trimmed.is_empty() {
    "CUSTOM_API_KEY".to_string()
  } else if trimmed.ends_with("_API_KEY") {
    trimmed.to_string()
  } else {
    format!("{trimmed}_API_KEY")
  }
}

/// Read a JSON value located at `path` inside a root JSON object.
pub fn value_at_path<'a>(root: &'a Value, path: &[String]) -> Option<&'a Value> {
  let mut current = root;
  for seg in path {
    current = current.get(seg.as_str())?;
  }
  Some(current)
}

/// Collect a sorted deduplicated set of credential refs from configurable providers and settings namespaces.
pub fn collect_credential_refs(
  providers: &[LlmConfigurableProvider],
  described: Option<&SettingsDescribeValue>,
  extra_refs: &[String],
) -> Vec<String> {
  let mut refs = BTreeSet::new();
  for r in COMMON_CREDENTIAL_REFS {
    refs.insert((*r).to_string());
  }
  for r in extra_refs {
    if is_valid_credential_ref(r) {
      refs.insert(r.clone());
    }
  }
  for p in providers {
    let derived = derive_key_ref(&p.provider);
    if is_valid_credential_ref(&derived) {
      refs.insert(derived);
    }
    if let Some(native) = &p.native_auth {
      for env_name in &native.env {
        if is_valid_credential_ref(env_name) {
          refs.insert(env_name.clone());
        }
      }
    }
    if let Some(desc) = described
      && let Some(ns) = desc.namespaces.iter().find(|n| n.ns == p.settings_ns)
      && let Some(profile) = value_at_path(&ns.value, &p.settings_path)
      && let Some(env_ref) = profile.get("apiKeyEnv").and_then(Value::as_str)
      && is_valid_credential_ref(env_ref)
    {
      refs.insert(env_ref.to_string());
    }
  }
  refs.into_iter().collect()
}

/// Build atomic `settings/mutate` path ops for updating one LLM provider profile's `baseURL`,
/// `apiKeyEnv`, and optional `api` protocol.
pub fn build_provider_mutation_ops(
  base_path: &[String],
  base_url: &str,
  api_key_env: &str,
  api_protocol: &str,
  models: Option<&[String]>,
) -> Vec<SettingsPathOp> {
  let mut ops = Vec::new();
  let child_path = |field: &str| {
    let mut p = base_path.to_vec();
    p.push(field.to_string());
    p
  };

  let trimmed_url = base_url.trim();
  if trimmed_url.is_empty() {
    ops.push(SettingsPathOp::Unset {
      path: child_path("baseURL"),
    });
  } else {
    ops.push(SettingsPathOp::Set {
      path: child_path("baseURL"),
      value: Value::String(trimmed_url.to_string()),
    });
  }

  let trimmed_key_env = api_key_env.trim();
  if trimmed_key_env.is_empty() {
    ops.push(SettingsPathOp::Unset {
      path: child_path("apiKeyEnv"),
    });
  } else {
    ops.push(SettingsPathOp::Set {
      path: child_path("apiKeyEnv"),
      value: Value::String(trimmed_key_env.to_string()),
    });
  }

  let trimmed_api = api_protocol.trim();
  if !trimmed_api.is_empty() {
    ops.push(SettingsPathOp::Set {
      path: child_path("api"),
      value: Value::String(trimmed_api.to_string()),
    });
  }

  if let Some(model_ids) = models {
    let entries: Vec<Value> = model_ids
      .iter()
      .map(|id| id.trim())
      .filter(|id| !id.is_empty())
      .map(|id| json!({ "id": id, "name": id }))
      .collect();
    if !entries.is_empty() {
      ops.push(SettingsPathOp::Set {
        path: child_path("models"),
        value: Value::Array(entries),
      });
    }
  }

  ops
}

/// Parse an optional integer field in `[min, max]`; blank string produces `Ok(None)` (`Unset`).
pub fn parse_optional_u64(
  raw: &str,
  label: &str,
  min: u64,
  max: u64,
) -> Result<Option<u64>, String> {
  parse_optional_u64_for(raw, label, min, max, Locale::ZhCn)
}

fn parse_optional_u64_for(
  raw: &str,
  label: &str,
  min: u64,
  max: u64,
  locale: Locale,
) -> Result<Option<u64>, String> {
  let trimmed = raw.trim();
  if trimmed.is_empty() {
    return Ok(None);
  }
  let val = trimmed.parse::<u64>().map_err(|_| {
    if locale == Locale::EnUs {
      format!("{label} must be a non-negative integer")
    } else {
      format!("{label} 必须为非负整数")
    }
  })?;
  if val < min || val > max {
    return Err(if locale == Locale::EnUs {
      format!("{label} is out of range ({min} ~ {max})")
    } else {
      format!("{label} 超出有效范围（{min} ~ {max}）")
    });
  }
  Ok(Some(val))
}

fn push_optional_u64_op(ops: &mut Vec<SettingsPathOp>, field: &str, value: Option<u64>) {
  match value {
    Some(v) => ops.push(SettingsPathOp::Set {
      path: vec![field.to_string()],
      value: Value::from(v),
    }),
    None => ops.push(SettingsPathOp::Unset {
      path: vec![field.to_string()],
    }),
  }
}

fn push_optional_string_op(ops: &mut Vec<SettingsPathOp>, field: &str, raw: &str) {
  let trimmed = raw.trim();
  if trimmed.is_empty() {
    ops.push(SettingsPathOp::Unset {
      path: vec![field.to_string()],
    });
  } else {
    ops.push(SettingsPathOp::Set {
      path: vec![field.to_string()],
      value: Value::String(trimmed.to_string()),
    });
  }
}

/// Build validated `settings/mutate` ops for Shell sandbox (`bash-sandbox` / `pwsh-sandbox`).
pub fn build_shell_settings_ops(
  timeout_ms: &str,
  max_output_bytes: &str,
) -> Result<Vec<SettingsPathOp>, String> {
  build_shell_settings_ops_for(timeout_ms, max_output_bytes, Locale::ZhCn)
}

fn build_shell_settings_ops_for(
  timeout_ms: &str,
  max_output_bytes: &str,
  locale: Locale,
) -> Result<Vec<SettingsPathOp>, String> {
  let timeout = parse_optional_u64_for(
    timeout_ms,
    locale.pick("命令超时 (timeoutMs)", "Command timeout (timeoutMs)"),
    1_000,
    3_600_000,
    locale,
  )?;
  let cap = parse_optional_u64_for(
    max_output_bytes,
    locale.pick("输出上限 (maxOutputBytes)", "Max output bytes (maxOutputBytes)"),
    1_024,
    104_857_600,
    locale,
  )?;
  let mut ops = Vec::new();
  push_optional_u64_op(&mut ops, "timeoutMs", timeout);
  push_optional_u64_op(&mut ops, "maxOutputBytes", cap);
  Ok(ops)
}

/// Build validated `settings/mutate` ops for Agent Loop (`agent-loop`).
pub fn build_agent_loop_ops(max_parallel_tool_calls: &str) -> Result<Vec<SettingsPathOp>, String> {
  build_agent_loop_ops_for(max_parallel_tool_calls, Locale::ZhCn)
}

fn build_agent_loop_ops_for(
  max_parallel_tool_calls: &str,
  locale: Locale,
) -> Result<Vec<SettingsPathOp>, String> {
  let max_par = parse_optional_u64_for(
    max_parallel_tool_calls,
    locale.pick(
      "最大并发安全工具数 (maxParallelToolCalls)",
      "Max parallel tool calls (maxParallelToolCalls)",
    ),
    1,
    64,
    locale,
  )?;
  let mut ops = Vec::new();
  push_optional_u64_op(&mut ops, "maxParallelToolCalls", max_par);
  Ok(ops)
}

/// Build `settings/mutate` ops for Web provider routing (`web`).
pub fn build_web_provider_ops(search_provider: &str, fetch_provider: &str) -> Vec<SettingsPathOp> {
  let mut ops = Vec::new();
  push_optional_string_op(&mut ops, "searchProvider", search_provider);
  push_optional_string_op(&mut ops, "fetchProvider", fetch_provider);
  ops
}

/// Build validated `settings/mutate` ops for DeepSeek Web API (`web-deepseek-api`).
pub fn build_web_api_ops(
  count: &str,
  search_billing: &str,
  fetch_billing: &str,
) -> Result<Vec<SettingsPathOp>, String> {
  build_web_api_ops_for(count, search_billing, fetch_billing, Locale::ZhCn)
}

fn build_web_api_ops_for(
  count: &str,
  search_billing: &str,
  fetch_billing: &str,
  locale: Locale,
) -> Result<Vec<SettingsPathOp>, String> {
  let count_val = parse_optional_u64_for(
    count,
    locale.pick("单次搜索条数 (count)", "Search result count (count)"),
    1,
    20,
    locale,
  )?;
  let mut ops = Vec::new();
  push_optional_u64_op(&mut ops, "count", count_val);
  fn norm_billing(raw: &str) -> &str {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "auto" {
      ""
    } else {
      trimmed
    }
  }
  push_optional_string_op(&mut ops, "searchBilling", norm_billing(search_billing));
  push_optional_string_op(&mut ops, "fetchBilling", norm_billing(fetch_billing));
  Ok(ops)
}

/// Build validated `settings/mutate` ops for Subagent delegation limits (`subagent`).
pub fn build_subagent_limit_ops(
  max_depth: &str,
  max_active_subagents: &str,
) -> Result<Vec<SettingsPathOp>, String> {
  build_subagent_limit_ops_for(max_depth, max_active_subagents, Locale::ZhCn)
}

fn build_subagent_limit_ops_for(
  max_depth: &str,
  max_active_subagents: &str,
  locale: Locale,
) -> Result<Vec<SettingsPathOp>, String> {
  let depth = parse_optional_u64_for(
    max_depth,
    locale.pick("最大委托深度 (maxDepth)", "Max delegation depth (maxDepth)"),
    0,
    8,
    locale,
  )?;
  let active = parse_optional_u64_for(
    max_active_subagents,
    locale.pick(
      "最大并发子代理数 (maxActiveSubagents)",
      "Max active subagents (maxActiveSubagents)",
    ),
    1,
    32,
    locale,
  )?;
  let mut ops = Vec::new();
  push_optional_u64_op(&mut ops, "maxDepth", depth);
  push_optional_u64_op(&mut ops, "maxActiveSubagents", active);
  Ok(ops)
}

/// Build `settings/mutate` op for Session Log upload preference (`session-log-deepseek`).
pub fn build_session_log_ops(enabled: bool) -> Vec<SettingsPathOp> {
  vec![SettingsPathOp::Set {
    path: vec!["enabled".to_string()],
    value: Value::Bool(enabled),
  }]
}

/// Detect optimistic-lock revision conflicts returned by `settings/mutate`.
pub fn is_settings_revision_conflict(err_text: &str) -> bool {
  let lower = err_text.to_ascii_lowercase();
  lower.contains("revision") || lower.contains("conflict") || lower.contains("stale")
}

fn ns_u64_string(desc: Option<&SettingsDescribeValue>, ns_name: &str, field: &str) -> String {
  desc
    .and_then(|d| d.namespaces.iter().find(|n| n.ns == ns_name))
    .and_then(|n| n.value.get(field))
    .and_then(Value::as_u64)
    .map(|v| v.to_string())
    .unwrap_or_default()
}

fn ns_str(desc: Option<&SettingsDescribeValue>, ns_name: &str, field: &str) -> String {
  desc
    .and_then(|d| d.namespaces.iter().find(|n| n.ns == ns_name))
    .and_then(|n| n.value.get(field))
    .and_then(Value::as_str)
    .unwrap_or("")
    .to_string()
}

fn ns_bool(desc: Option<&SettingsDescribeValue>, ns_name: &str, field: &str) -> bool {
  desc
    .and_then(|d| d.namespaces.iter().find(|n| n.ns == ns_name))
    .and_then(|n| n.value.get(field))
    .and_then(Value::as_bool)
    .unwrap_or(false)
}

fn resolve_shell_ns(desc: Option<&SettingsDescribeValue>) -> &'static str {
  if desc.is_some_and(|d| d.namespaces.iter().any(|n| n.ns == "bash-sandbox")) {
    "bash-sandbox"
  } else if desc.is_some_and(|d| d.namespaces.iter().any(|n| n.ns == "pwsh-sandbox")) {
    "pwsh-sandbox"
  } else {
    "bash-sandbox"
  }
}

fn pretty_json(value: &Value) -> String {
  serde_json::to_string_pretty(value).unwrap_or_else(|_| "{}".to_string())
}

fn is_secret_top_key(ns: &SettingsNamespaceView, key: &str) -> bool {
  ns.secrets
    .iter()
    .any(|s| s.path.first().map(String::as_str) == Some(key))
}

fn initial_user_json(ns: &SettingsNamespaceView) -> String {
  match &ns.user {
    Some(val) if val.is_object() => pretty_json(val),
    _ => "{}".to_string(),
  }
}

/// Server configuration editor mounted at `NavSection::Settings`.
#[component]
pub fn SettingsView() -> Element {
  let state = use_context::<AppState>();
  let caps = state.capabilities();
  let collapse_advanced = caps.collapse_advanced_settings;
  let connected = state.client.read().is_some();
  let conn_seq = (state.connection_seq)();
  let settings_tick = state.snapshot.read().settings_revision_tick;

  let mut active_tab = use_signal(|| "providers".to_string());
  let mut advanced_open = use_signal(|| false);

  let mut described = use_signal(|| None::<SettingsDescribeValue>);
  let mut active_providers = use_signal(Vec::<LlmProviderInfo>::new);
  let mut configurable_providers = use_signal(Vec::<LlmConfigurableProvider>::new);
  let mut credentials_map = use_signal(BTreeMap::<String, CredentialInfo>::new);
  let mut custom_cred_refs = use_signal(Vec::<String>::new);
  let mut credentials_error = use_signal(|| None::<String>);

  let mut selected_provider_id = use_signal(|| None::<String>);
  let mut prov_base_url = use_signal(String::new);
  let mut prov_api_key_env = use_signal(String::new);
  let mut prov_api_proto = use_signal(String::new);
  let mut prov_models_text = use_signal(String::new);
  let mut prov_probe_key = use_signal(String::new);
  let mut discovered_models = use_signal(Vec::<LlmDiscoveredModel>::new);
  let mut discovering = use_signal(|| false);
  let mut saving_provider = use_signal(|| false);

  let mut new_cred_ref_input = use_signal(String::new);
  let mut cred_draft_values = use_signal(BTreeMap::<String, String>::new);
  let mut cred_busy_ref = use_signal(|| None::<String>);

  let mut selected_ns = use_signal(|| None::<String>);
  let mut filter_text = use_signal(String::new);
  let mut editor_json = use_signal(|| "{}".to_string());
  let mut loading = use_signal(|| false);
  let mut saving = use_signal(|| false);
  let mut error_msg = use_signal(|| None::<String>);

  // Structured runtime settings form signals (`bash-sandbox`, `agent-loop`, `web*`, `subagent`, `session-log-deepseek`)
  let mut rt_shell_timeout = use_signal(String::new);
  let mut rt_shell_max_bytes = use_signal(String::new);
  let mut rt_agent_parallel = use_signal(String::new);
  let mut rt_web_search_prov = use_signal(String::new);
  let mut rt_web_fetch_prov = use_signal(String::new);
  let mut rt_web_count = use_signal(String::new);
  let mut rt_web_search_billing = use_signal(|| "auto".to_string());
  let mut rt_web_fetch_billing = use_signal(|| "auto".to_string());
  let mut rt_subagent_depth = use_signal(String::new);
  let mut rt_subagent_active = use_signal(String::new);
  let mut rt_session_log_enabled = use_signal(|| false);
  let mut rt_saving_ns = use_signal(|| None::<String>);

  let mut populate_runtime_forms = move |desc: Option<&SettingsDescribeValue>| {
    let shell_ns = resolve_shell_ns(desc);
    rt_shell_timeout.set(ns_u64_string(desc, shell_ns, "timeoutMs"));
    rt_shell_max_bytes.set(ns_u64_string(desc, shell_ns, "maxOutputBytes"));
    rt_agent_parallel.set(ns_u64_string(desc, "agent-loop", "maxParallelToolCalls"));
    rt_web_search_prov.set(ns_str(desc, "web", "searchProvider"));
    rt_web_fetch_prov.set(ns_str(desc, "web", "fetchProvider"));
    rt_web_count.set(ns_u64_string(desc, "web-deepseek-api", "count"));
    let sb = ns_str(desc, "web-deepseek-api", "searchBilling");
    rt_web_search_billing.set(if sb.is_empty() { "auto".to_string() } else { sb });
    let fb = ns_str(desc, "web-deepseek-api", "fetchBilling");
    rt_web_fetch_billing.set(if fb.is_empty() { "auto".to_string() } else { fb });
    rt_subagent_depth.set(ns_u64_string(desc, "subagent", "maxDepth"));
    rt_subagent_active.set(ns_u64_string(desc, "subagent", "maxActiveSubagents"));
    rt_session_log_enabled.set(ns_bool(desc, "session-log-deepseek", "enabled"));
  };

  let mut populate_provider_form = move |prov: &LlmConfigurableProvider,
                                         desc: Option<&SettingsDescribeValue>| {
    selected_provider_id.set(Some(prov.provider.clone()));
    discovered_models.set(Vec::new());
    prov_probe_key.set(String::new());
    let profile = desc
      .and_then(|d| d.namespaces.iter().find(|n| n.ns == prov.settings_ns))
      .and_then(|ns| value_at_path(&ns.value, &prov.settings_path));
    let base_url = profile
      .and_then(|p| p.get("baseURL"))
      .and_then(Value::as_str)
      .unwrap_or("")
      .to_string();
    let api_key_env = profile
      .and_then(|p| p.get("apiKeyEnv"))
      .and_then(Value::as_str)
      .map(String::from)
      .unwrap_or_else(|| {
        prov
          .native_auth
          .as_ref()
          .and_then(|n| n.env.first().cloned())
          .unwrap_or_else(|| derive_key_ref(&prov.provider))
      });
    let api_proto = profile
      .and_then(|p| p.get("api"))
      .and_then(Value::as_str)
      .unwrap_or("")
      .to_string();
    let models_lines = profile
      .and_then(|p| p.get("models"))
      .and_then(Value::as_array)
      .map(|arr| {
        arr
          .iter()
          .filter_map(|item| {
            item
              .as_str()
              .or_else(|| item.get("id").and_then(Value::as_str))
          })
          .collect::<Vec<_>>()
          .join("\n")
      })
      .unwrap_or_default();
    prov_base_url.set(base_url);
    prov_api_key_env.set(api_key_env);
    prov_api_proto.set(api_proto);
    prov_models_text.set(models_lines);
  };

  let mut load_all = move || {
    loading.set(true);
    error_msg.set(None);
    credentials_error.set(None);
    spawn(async move {
      let Some(client) = state.client.peek().clone() else {
        loading.set(false);
        return;
      };

      let mut latest_desc: Option<SettingsDescribeValue> = None;
      match client.describe_settings().await {
        Ok(desc) => {
          let current = selected_ns.peek().clone();
          let chosen = current
            .as_deref()
            .and_then(|name| desc.namespaces.iter().find(|n| n.ns == name))
            .or_else(|| desc.namespaces.first());
          if let Some(ns_view) = chosen {
            selected_ns.set(Some(ns_view.ns.clone()));
            editor_json.set(initial_user_json(ns_view));
          }
          latest_desc = Some(desc.clone());
          populate_runtime_forms(latest_desc.as_ref());
          described.set(Some(desc));
        }
        Err(err) => {
          let loc = *state.locale.peek();
          let msg = if loc == Locale::EnUs {
            format!("Failed to load server settings: {err}")
          } else {
            format!("读取服务端配置失败：{err}")
          };
          error_msg.set(Some(msg));
        }
      }

      if let Ok(live_provs) = client.list_llm_providers().await {
        active_providers.set(live_provs);
      }

      let mut cfg_provs = Vec::new();
      if let Ok(list) = client.list_configurable_llm_providers().await {
        cfg_provs = list;
        let current_prov = selected_provider_id.peek().clone();
        let chosen_prov = current_prov
          .as_deref()
          .and_then(|id| cfg_provs.iter().find(|p| p.provider == id))
          .or_else(|| cfg_provs.first())
          .cloned();
        if let Some(p) = &chosen_prov {
          populate_provider_form(p, latest_desc.as_ref());
        }
        configurable_providers.set(cfg_provs.clone());
      }

      let extras = custom_cred_refs.peek().clone();
      let refs = collect_credential_refs(&cfg_provs, latest_desc.as_ref(), &extras);
      let mut merged = BTreeMap::new();
      for chunk in refs.chunks(CREDENTIAL_DESCRIBE_BATCH) {
        match client.describe_credentials(chunk.to_vec()).await {
          Ok(batch) => merged.extend(batch),
          Err(err) => {
            let loc = *state.locale.peek();
            let msg = if loc == Locale::EnUs {
              format!("Failed to load credential status: {err}")
            } else {
              format!("读取凭证状态失败：{err}")
            };
            credentials_error.set(Some(msg));
            break;
          }
        }
      }
      credentials_map.set(merged);

      loading.set(false);
    });
  };

  use_effect(use_reactive((&conn_seq, &settings_tick), move |(_, _)| {
    if state.client.peek().is_some() {
      load_all();
    } else {
      described.set(None);
      selected_ns.set(None);
      active_providers.set(Vec::new());
      configurable_providers.set(Vec::new());
      credentials_map.set(BTreeMap::new());
    }
  }));

  let locale = (state.locale)();
  let is_en = locale == Locale::EnUs;

  if !connected {
    return rsx! {
      div { class: "mx-auto max-w-2xl space-y-4 p-6",
        ClientLanguageCard {}
        Empty {
          EmptyHeader {
            EmptyTitle {
              if is_en { "Not connected to DSH Server" } else { "尚未连接到 DSH Server" }
            }
            EmptyDescription {
              if is_en {
                "Connect to a remote server to visually configure LLM providers, encrypted API key credentials, and server settings namespaces."
              } else {
                "连接远端服务器后，即可可视化管理模型供应商、加密 API Key 凭证与服务端配置命名空间。"
              }
            }
          }
          EmptyActions {
            Button {
              size: ButtonSize::Sm,
              onclick: move |_| {
                let mut nav = state.nav;
                nav.set(NavSection::Hosts);
              },
              "{locale.t(CopyKey::CommonGoToHosts)}"
            }
          }
        }
      }
    };
  }

  let desc_opt = described.read().clone();
  let writable = desc_opt.as_ref().is_some_and(|d| d.writable);
  let active_ns_name = selected_ns.read().clone();
  let filter_lower = filter_text.read().trim().to_ascii_lowercase();

  let filtered_namespaces: Vec<SettingsNamespaceView> = desc_opt
    .as_ref()
    .map(|d| {
      d.namespaces
        .iter()
        .filter(|n| {
          filter_lower.is_empty() || n.ns.to_ascii_lowercase().contains(&filter_lower)
        })
        .cloned()
        .collect()
    })
    .unwrap_or_default();

  let active_ns: Option<SettingsNamespaceView> = desc_opt.as_ref().and_then(|d| {
    active_ns_name
      .as_deref()
      .and_then(|name| d.namespaces.iter().find(|n| n.ns == name))
      .cloned()
  });

  let parsed_editor: Result<Map<String, Value>, String> =
    match serde_json::from_str::<Value>(&editor_json.read()) {
      Ok(Value::Object(map)) => Ok(map),
      Ok(_) => Err(
        locale
          .pick(
            "Patch 必须是 JSON 对象（例如 {\"key\": value}）",
            "Patch must be a JSON object (e.g. {\"key\": value})",
          )
          .to_string(),
      ),
      Err(err) => Err(if is_en {
        format!("Invalid JSON syntax: {err}")
      } else {
        format!("JSON 语法错误：{err}")
      }),
    };

  let prov_list = configurable_providers.read().clone();
  let live_prov_ids: BTreeSet<String> = active_providers
    .read()
    .iter()
    .map(|p| p.id.clone())
    .collect();
  let selected_prov = selected_provider_id
    .read()
    .as_deref()
    .and_then(|id| prov_list.iter().find(|p| p.provider == id))
    .cloned();
  let creds_snapshot = credentials_map.read().clone();

  rsx! {
    div { class: "mx-auto flex w-full max-w-6xl flex-col gap-5 p-4 sm:p-6",
      // Top header
      div { class: "flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between",
        div { class: "space-y-1",
          h1 { class: "text-xl font-semibold tracking-tight text-foreground",
            "{locale.t(CopyKey::SettingsHeading)}"
          }
          p { class: "text-sm text-muted-foreground",
            "{locale.t(CopyKey::SettingsSubtitle)}"
          }
        }
        div { class: "flex items-center gap-2",
          if let Some(d) = &desc_opt {
            Badge {
              variant: if d.writable { BadgeVariant::Success } else { BadgeVariant::Secondary },
              style: BadgeStyle::Soft,
              size: BadgeSize::Sm,
              if d.writable {
                if is_en { "Writable (live)" } else { "可写入 (live)" }
              } else if is_en {
                "Read-only"
              } else {
                "只读模式"
              }
            }
          }
          Button {
            variant: ButtonVariant::Outline,
            size: ButtonSize::Sm,
            loading: loading(),
            onclick: move |_| load_all(),
            "{locale.t(CopyKey::SettingsRefresh)}"
          }
        }
      }

      ClientLanguageCard {}

      if let Some(err) = error_msg.read().clone() {
        Alert { variant: AlertVariant::Destructive, style: AlertStyle::Soft, class: "p-3",
          AlertDescription { class: "text-xs break-all", "{err}" }
        }
      }

      if collapse_advanced {
        div { class: "space-y-2",
          div { class: "space-y-0.5",
            h2 { class: "text-base font-semibold text-foreground",
              {locale.pick("通知与机器人", "Notifications & Bots")}
            }
            p { class: "text-xs text-muted-foreground",
              {locale.pick(
                "管理移动端推送通道与飞书 / QQ 双向对话机器人。",
                "Manage push notification channels and Feishu / QQ chat bots.",
              )}
            }
          }
          NotificationsTab {}
        }

        Card { class: "border-dashed border-border shadow-none",
          CardContent { class: "flex flex-col gap-3 p-4 sm:flex-row sm:items-center sm:justify-between",
            div { class: "space-y-1",
              div { class: "flex flex-wrap items-center gap-2",
                span { class: "text-sm font-semibold text-foreground",
                  {locale.pick("高级设置（建议桌面端操作）", "Advanced Settings (Desktop Recommended)")}
                }
                Badge { variant: BadgeVariant::Secondary, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                  {locale.pick("服务端底层配置", "Server Internals")}
                }
              }
              p { class: "text-xs text-muted-foreground",
                {locale.pick(
                  "包含模型供应商底层参数（Base URL / 协议 / 模型清单）、常用运行时表单、加密凭证管理与原始 JSON 命名空间编辑器。",
                  "Includes low-level LLM provider parameters, runtime forms, encrypted credentials, and the raw JSON namespace editor.",
                )}
              }
            }
            Button {
              variant: ButtonVariant::Outline,
              size: ButtonSize::Sm,
              class: "whitespace-nowrap shrink-0",
              onclick: move |_| {
                let next = !*advanced_open.peek();
                advanced_open.set(next);
              },
              if advanced_open() {
                {locale.pick("收起高级设置", "Hide Advanced")}
              } else {
                {locale.pick("展开高级设置", "Show Advanced")}
              }
            }
          }
        }
      }

      if !collapse_advanced || advanced_open() {
      Tabs {
        value: Some(active_tab()),
        on_value_change: move |next: String| active_tab.set(next),
        variant: TabsVariant::Default,

        div { class: "w-full dsh-tabs-scroll pb-0.5",
          TabsList { class: "inline-flex w-max min-w-full sm:min-w-0",
            TabsTrigger { value: "providers".to_string(),
              if locale == Locale::EnUs {
                "LLM Providers ({prov_list.len()})"
              } else {
                "模型与供应商 ({prov_list.len()})"
              }
            }
            TabsTrigger { value: "runtime".to_string(),
              if locale == Locale::EnUs {
                "Runtime Forms (5)"
              } else {
                "常用运行时表单 (5)"
              }
            }
            TabsTrigger { value: "credentials".to_string(),
              if locale == Locale::EnUs {
                "Credentials ({creds_snapshot.len()})"
              } else {
                "凭证管理 ({creds_snapshot.len()})"
              }
            }
            TabsTrigger { value: "namespaces".to_string(),
              if locale == Locale::EnUs {
                "JSON Namespaces ({desc_opt.as_ref().map(|d| d.namespaces.len()).unwrap_or(0)})"
              } else {
                "高级 JSON 命名空间 ({desc_opt.as_ref().map(|d| d.namespaces.len()).unwrap_or(0)})"
              }
            }
            if !collapse_advanced {
              TabsTrigger { value: "notifications".to_string(),
                if locale == Locale::EnUs {
                  "Messages & Bots"
                } else {
                  "消息与机器人"
                }
              }
            }
          }
        }

        // -------------------------------------------------------------------
        // Tab 1: LLM Providers & Model Discovery
        // -------------------------------------------------------------------
        TabsContent { value: "providers".to_string(), class: "pt-4",
          div { class: "grid gap-4 lg:grid-cols-12",
            // Left provider list
            div { class: "lg:col-span-5 space-y-2",
              if prov_list.is_empty() {
                div { class: "rounded-md border border-dashed border-border p-6 text-center text-xs text-muted-foreground",
                  if loading() {
                    if is_en { "Loading server LLM providers..." } else { "正在读取服务端模型供应商..." }
                  } else if is_en {
                    "No configurable LLM providers found"
                  } else {
                    "未发现可配置的模型供应商"
                  }
                }
              } else {
                for prov in prov_list.iter() {
                  {
                    let p_clone = prov.clone();
                    let desc_for_click = desc_opt.clone();
                    let is_sel = selected_provider_id.read().as_deref() == Some(prov.provider.as_str());
                    let is_live = live_prov_ids.contains(&prov.provider);
                    let row_cls = if is_sel {
                      "flex w-full items-start justify-between gap-2 rounded-md border border-primary/50 bg-accent px-3 py-2.5 text-left text-xs"
                    } else {
                      "flex w-full items-start justify-between gap-2 rounded-md border border-border bg-card px-3 py-2.5 text-left text-xs hover:bg-accent/50 transition-colors"
                    };
                    rsx! {
                      button {
                        key: "{prov.provider}",
                        r#type: "button",
                        class: "{row_cls}",
                        onclick: move |_| {
                          populate_provider_form(&p_clone, desc_for_click.as_ref());
                        },
                        div { class: "min-w-0 space-y-0.5",
                          div { class: "flex items-center gap-1.5",
                            span { class: "truncate font-semibold text-foreground", "{prov.display_name}" }
                            span { class: "truncate dsh-mono text-[10px] text-muted-foreground", "({prov.provider})" }
                          }
                          div { class: "truncate dsh-mono text-[10px] text-muted-foreground",
                            "ns: {prov.settings_ns}"
                            if let Some(url) = &prov.default_base_url {
                              " · {url}"
                            }
                          }
                          if let Some(diag) = &prov.error {
                            div { class: "text-[11px] text-destructive", "{diag}" }
                          }
                        }
                        Badge {
                          variant: if is_live { BadgeVariant::Success } else { BadgeVariant::Secondary },
                          style: BadgeStyle::Soft,
                          size: BadgeSize::Xs,
                          if is_live {
                            if is_en { "Active" } else { "已激活" }
                          } else if is_en {
                            "Pending"
                          } else {
                            "待配置"
                          }
                        }
                      }
                    }
                  }
                }
              }
            }

            // Right provider editor & model discovery
            div { class: "lg:col-span-7 space-y-4",
              if let Some(prov) = selected_prov {
                {
                  let prov_id = prov.provider.clone();
                  let prov_ns = prov.settings_ns.clone();
                  let prov_path = prov.settings_path.clone();
                  let ns_rev = desc_opt
                    .as_ref()
                    .and_then(|d| d.namespaces.iter().find(|n| n.ns == prov.settings_ns))
                    .map(|n| n.revision);
                  let key_env_now = prov_api_key_env.read().trim().to_string();
                  let cred_status = creds_snapshot.get(&key_env_now).cloned();

                  let prov_ns_disc = prov_ns.clone();
                  let prov_id_disc = prov_id.clone();
                  let prov_ns_save = prov_ns.clone();
                  let prov_path_save = prov_path.clone();
                  let prov_id_save = prov_id.clone();
                  let prov_ns_del = prov_ns.clone();
                  let prov_path_del = prov_path.clone();
                  let can_delete_route = prov.declared.unwrap_or(false) && !prov.settings_path.is_empty();

                  rsx! {
                    Card { class: "shadow-none",
                      CardHeader { class: "p-4 pb-3",
                        div { class: "flex flex-wrap items-center justify-between gap-2",
                          div { class: "flex items-center gap-2",
                            CardTitle { class: "text-base", "{prov.display_name}" }
                            Badge { variant: BadgeVariant::Outline, style: BadgeStyle::Outline, size: BadgeSize::Xs, class: "dsh-mono",
                              "{prov.provider}"
                            }
                          }
                          if let Some(cinfo) = &cred_status {
                            Badge {
                              variant: if cinfo.configured { BadgeVariant::Success } else { BadgeVariant::Warning },
                              style: BadgeStyle::Soft,
                              size: BadgeSize::Xs,
                              if cinfo.configured {
                                if is_en {
                                  "Credential ready ({cinfo.source.as_deref().unwrap_or(\"configured\")})"
                                } else {
                                  "凭证已就绪 ({cinfo.source.as_deref().unwrap_or(\"configured\")})"
                                }
                              } else if is_en {
                                "Credential missing"
                              } else {
                                "凭证未配置"
                              }
                            }
                          }
                        }
                        CardDescription { class: "text-xs dsh-mono",
                          if is_en {
                            "Namespace: {prov.settings_ns} · Path: /{prov.settings_path.join(\"/\")}"
                          } else {
                            "命名空间：{prov.settings_ns} · 路径：/{prov.settings_path.join(\"/\")}"
                          }
                        }
                      }

                      CardContent { class: "p-4 pt-0 space-y-3",
                        div { class: "space-y-1.5",
                          Label { r#for: "prov-base-url",
                            if is_en {
                              "Base URL (baseURL, leave blank for default)"
                            } else {
                              "接口地址 (baseURL，留空沿用默认)"
                            }
                          }
                          Input {
                            id: "prov-base-url",
                            size: InputSize::Sm,
                            class: "dsh-mono",
                            disabled: !writable,
                            placeholder: prov.default_base_url.clone().unwrap_or_else(|| "https://api.example.com/v1".to_string()),
                            value: prov_base_url(),
                            on_value_change: move |v: String| prov_base_url.set(v),
                          }
                        }

                        div { class: "grid gap-3 sm:grid-cols-2",
                          div { class: "space-y-1.5",
                            Label { r#for: "prov-key-env",
                              if is_en { "Credential Reference (apiKeyEnv)" } else { "凭证引用名 (apiKeyEnv)" }
                            }
                            Input {
                              id: "prov-key-env",
                              size: InputSize::Sm,
                              class: "dsh-mono",
                              disabled: !writable,
                              placeholder: derive_key_ref(&prov.provider),
                              value: prov_api_key_env(),
                              on_value_change: move |v: String| prov_api_key_env.set(v),
                            }
                          }
                          div { class: "space-y-1.5",
                            Label { r#for: "prov-api-proto",
                              if is_en { "API Protocol (api, optional)" } else { "协议类型 (api，可选)" }
                            }
                            Input {
                              id: "prov-api-proto",
                              size: InputSize::Sm,
                              class: "dsh-mono",
                              disabled: !writable,
                              placeholder: "openai-completions / anthropic-messages",
                              value: prov_api_proto(),
                              on_value_change: move |v: String| prov_api_proto.set(v),
                            }
                          }
                        }

                        div { class: "space-y-1.5",
                          Label { r#for: "prov-models",
                            if is_en {
                              "Declared Model IDs (one per line; leave blank for built-in list)"
                            } else {
                              "声明的模型 ID（每行一个，留空保留适配器内置列表）"
                            }
                          }
                          Textarea {
                            id: "prov-models",
                            size: TextareaSize::Sm,
                            class: "min-h-20 dsh-mono text-xs",
                            disabled: !writable,
                            placeholder: "deepseek-chat\ndeepseek-reasoner",
                            value: prov_models_text(),
                            on_value_change: move |v: String| prov_models_text.set(v),
                          }
                        }

                        // Model discovery bar (`llm/discoverModels`)
                        div { class: "rounded-md border border-border bg-muted/30 p-3 space-y-2",
                          div { class: "flex flex-wrap items-center justify-between gap-2",
                            span { class: "text-xs font-medium text-foreground",
                              if is_en {
                                "Discover Available Models (llm/discoverModels)"
                              } else {
                                "在线探测可用模型（llm/discoverModels）"
                              }
                            }
                            Button {
                              variant: ButtonVariant::Secondary,
                              size: ButtonSize::Xs,
                              loading: discovering(),
                              onclick: move |_| {
                                let ns = prov_ns_disc.clone();
                                let pid = prov_id_disc.clone();
                                let url = prov_base_url.read().trim().to_string();
                                let proto = prov_api_proto.read().trim().to_string();
                                let key = prov_probe_key.read().trim().to_string();
                                discovering.set(true);
                                spawn(async move {
                                  if let Some(client) = state.client.peek().clone() {
                                    let req = LlmModelDiscoveryRequest {
                                      provider: Some(pid),
                                      base_url: (!url.is_empty()).then_some(url),
                                      api: (!proto.is_empty()).then_some(proto),
                                      api_key: (!key.is_empty()).then_some(key),
                                    };
                                    let loc = *state.locale.peek();
                                    match client.discover_llm_models(ns, req).await {
                                      Ok(list) => {
                                        let count = list.len();
                                        discovered_models.set(list);
                                        let msg = if loc == Locale::EnUs {
                                          format!("Discovered {count} available models")
                                        } else {
                                          format!("探测到 {count} 个可用模型")
                                        };
                                        state.notify(BannerKind::Success, msg);
                                      }
                                      Err(err) => {
                                        let msg = if loc == Locale::EnUs {
                                          format!("Failed to discover models: {err}")
                                        } else {
                                          format!("探测模型失败：{err}")
                                        };
                                        state.notify(BannerKind::Error, msg);
                                      }
                                    }
                                  }
                                  discovering.set(false);
                                });
                              },
                              if is_en { "Discover Models" } else { "探测模型列表" }
                            }
                          }
                          Input {
                            size: InputSize::Sm,
                            r#type: "password",
                            placeholder: locale.pick(
                              "可选：临时探测用 API Key（仅用于本次请求，不会被保存）",
                              "Optional: temporary API key for discovery only (never saved)",
                            ),
                            value: prov_probe_key(),
                            on_value_change: move |v: String| prov_probe_key.set(v),
                          }
                          if !discovered_models.read().is_empty() {
                            div { class: "flex flex-wrap gap-1.5 pt-1",
                              for m in discovered_models.read().iter().take(24) {
                                {
                                  let mid = m.id.clone();
                                  let ctx_hint = m
                                    .context_window
                                    .map(|c| format!(" · {}k", c / 1000))
                                    .unwrap_or_default();
                                  rsx! {
                                    button {
                                      key: "{m.id}",
                                      r#type: "button",
                                      title: locale.pick("点击添加到上方模型列表", "Click to add to the model list above"),
                                      class: "rounded-full border border-border bg-background px-2 py-0.5 text-[11px] dsh-mono text-foreground hover:bg-accent",
                                      onclick: move |_| {
                                        let mut cur = prov_models_text.read().clone();
                                        let already = cur.lines().any(|l| l.trim() == mid);
                                        if !already {
                                          if !cur.trim().is_empty() && !cur.ends_with('\n') {
                                            cur.push('\n');
                                          }
                                          cur.push_str(&mid);
                                          prov_models_text.set(cur);
                                        }
                                      },
                                      "+ {m.id}{ctx_hint}"
                                    }
                                  }
                                }
                              }
                            }
                          }
                        }

                        div { class: "flex flex-wrap items-center justify-between gap-2 pt-1",
                          if can_delete_route {
                            Button {
                              variant: ButtonVariant::Destructive,
                              size: ButtonSize::Sm,
                              disabled: !writable || saving_provider(),
                              onclick: move |_| {
                                let ns = prov_ns_del.clone();
                                let path = prov_path_del.clone();
                                saving_provider.set(true);
                                spawn(async move {
                                  if let Some(client) = state.client.peek().clone() {
                                    let loc = *state.locale.peek();
                                    match client
                                      .mutate_settings(
                                        ns,
                                        vec![SettingsPathOp::Unset { path }],
                                        ns_rev,
                                      )
                                      .await
                                    {
                                      Ok(_) => {
                                        state.notify(
                                          BannerKind::Info,
                                          loc.pick(
                                            "已移除该自定义供应商配置",
                                            "Removed custom provider configuration",
                                          ),
                                        );
                                        load_all();
                                      }
                                      Err(err) => {
                                        let msg = if loc == Locale::EnUs {
                                          format!("Failed to remove provider: {err}")
                                        } else {
                                          format!("删除供应商失败：{err}")
                                        };
                                        state.notify(BannerKind::Error, msg);
                                      }
                                    }
                                  }
                                  saving_provider.set(false);
                                });
                              },
                              if is_en { "Remove Custom Route" } else { "移除此自定义路由" }
                            }
                          } else {
                            span { class: "text-[11px] text-muted-foreground",
                              if is_en {
                                "Built-in providers activate once their key is saved in Credentials"
                              } else {
                                "内置供应商可通过凭证页写入密钥直接启用"
                              }
                            }
                          }

                          Button {
                            variant: ButtonVariant::Primary,
                            size: ButtonSize::Sm,
                            loading: saving_provider(),
                            disabled: !writable,
                            onclick: move |_| {
                              let key_env = prov_api_key_env.read().trim().to_string();
                              if !key_env.is_empty() && !is_valid_credential_ref(&key_env) {
                                let loc = *state.locale.peek();
                                state.notify(
                                  BannerKind::Error,
                                  loc.pick(
                                    "apiKeyEnv 必须是合法的 POSIX 变量名（如 DEEPSEEK_API_KEY）",
                                    "apiKeyEnv must be a valid POSIX identifier (e.g. DEEPSEEK_API_KEY)",
                                  ),
                                );
                                return;
                              }
                              let models_raw = prov_models_text.read().clone();
                              let models_vec: Vec<String> = models_raw
                                .lines()
                                .map(|l| l.trim().to_string())
                                .filter(|l| !l.is_empty())
                                .collect();
                              let ops = build_provider_mutation_ops(
                                &prov_path_save,
                                &prov_base_url.read(),
                                &key_env,
                                &prov_api_proto.read(),
                                (!models_vec.is_empty()).then_some(models_vec.as_slice()),
                              );
                              let ns = prov_ns_save.clone();
                              let pid = prov_id_save.clone();
                              saving_provider.set(true);
                              spawn(async move {
                                if let Some(client) = state.client.peek().clone() {
                                  let loc = *state.locale.peek();
                                  match client.mutate_settings(ns, ops, ns_rev).await {
                                    Ok(_) => {
                                      if let Ok(cat) = client.models_catalog().await {
                                        let mut s = state.snapshot;
                                        s.write().models = Some(cat);
                                      }
                                      let msg = if loc == Locale::EnUs {
                                        format!("Saved configuration for provider {pid}")
                                      } else {
                                        format!("已保存供应商 {pid} 配置")
                                      };
                                      state.notify(BannerKind::Success, msg);
                                      load_all();
                                    }
                                    Err(err) => {
                                      let msg = if loc == Locale::EnUs {
                                        format!("Failed to save provider configuration: {err}")
                                      } else {
                                        format!("保存供应商配置失败：{err}")
                                      };
                                      state.notify(BannerKind::Error, msg);
                                    }
                                  }
                                }
                                saving_provider.set(false);
                              });
                            },
                            if is_en { "Save Provider" } else { "保存供应商配置" }
                          }
                        }
                      }
                    }
                  }
                }
              } else {
                Empty {
                  EmptyHeader {
                    EmptyTitle {
                      if is_en { "Select an LLM Provider" } else { "选择一个模型供应商" }
                    }
                    EmptyDescription {
                      if is_en {
                        "Pick any provider on the left to configure its base URL, credential reference, and discover models."
                      } else {
                        "从左侧选择任意供应商即可配置接口地址、关联凭证引用并在线探测模型。"
                      }
                    }
                  }
                }
              }
            }
          }
        }

        // -------------------------------------------------------------------
        // Tab 2: Visual High-Frequency Runtime Settings Forms (5 namespaces)
        // -------------------------------------------------------------------
        TabsContent { value: "runtime".to_string(), class: "pt-4 space-y-4",
          {
            let desc_rt = desc_opt.clone();
            let shell_ns = resolve_shell_ns(desc_rt.as_ref());
            let has_ns = |name: &str| {
              desc_rt
                .as_ref()
                .is_some_and(|d| d.namespaces.iter().any(|n| n.ns == name))
            };
            let ns_rev = |name: &str| -> Option<u64> {
              desc_rt
                .as_ref()
                .and_then(|d| d.namespaces.iter().find(|n| n.ns == name))
                .map(|n| n.revision)
            };
            let mut save_runtime_ns = move |ns_name: &'static str, ops: Vec<SettingsPathOp>, label: &'static str, rev: Option<u64>| {
              rt_saving_ns.set(Some(ns_name.to_string()));
              spawn(async move {
                if let Some(client) = state.client.peek().clone() {
                  let loc = *state.locale.peek();
                  match client.mutate_settings(ns_name, ops, rev).await {
                    Ok(_) => {
                      let msg = if loc == Locale::EnUs {
                        format!("Saved \"{label}\" and synced with server settings")
                      } else {
                        format!("已保存「{label}」并同步至服务端配置")
                      };
                      state.notify(BannerKind::Success, msg);
                      load_all();
                    }
                    Err(err) => {
                      let msg = err.to_string();
                      if is_settings_revision_conflict(&msg) {
                        let conflict_msg = if loc == Locale::EnUs {
                          format!("Revision conflict while saving \"{label}\". Reloaded latest settings; please review and save again.")
                        } else {
                          format!("保存「{label}」发生版本乐观锁冲突，已自动重新拉取最新配置，请确认后再保存")
                        };
                        state.notify(BannerKind::Error, conflict_msg);
                        load_all();
                      } else {
                        let fail_msg = if loc == Locale::EnUs {
                          format!("Failed to save \"{label}\": {msg}")
                        } else {
                          format!("保存「{label}」失败：{msg}")
                        };
                        state.notify(BannerKind::Error, fail_msg);
                      }
                    }
                  }
                }
                rt_saving_ns.set(None);
              });
            };
            let busy_ns = rt_saving_ns.read().clone();
            let has_shell = has_ns(shell_ns);
            let rev_shell = ns_rev(shell_ns);
            let has_loop = has_ns("agent-loop");
            let rev_loop = ns_rev("agent-loop");
            let has_web = has_ns("web") || has_ns("web-deepseek-api");
            let rev_web = ns_rev("web");
            let rev_web_api = ns_rev("web-deepseek-api");
            let has_subagent = has_ns("subagent");
            let rev_subagent = ns_rev("subagent");
            let has_session_log = has_ns("session-log-deepseek");
            let rev_session_log = ns_rev("session-log-deepseek");

            rsx! {
              div { class: "grid gap-4 md:grid-cols-2",
                // 1. Shell Sandbox (`bash-sandbox` / `pwsh-sandbox`)
                Card { class: "shadow-none",
                  CardHeader { class: "p-4 pb-2",
                    div { class: "flex items-center justify-between gap-2",
                      CardTitle { class: "text-sm",
                        if is_en { "Shell Sandbox Limits" } else { "Shell 沙箱执行限制" }
                      }
                      Badge { variant: BadgeVariant::Secondary, style: BadgeStyle::Soft, size: BadgeSize::Xs, class: "dsh-mono",
                        "{shell_ns}"
                      }
                    }
                    CardDescription { class: "text-xs",
                      if is_en {
                        "Control remote command execution timeout and output buffer ceiling (leave blank to restore server defaults)."
                      } else {
                        "控制远端命令执行超时与输出缓冲上限（留空提交将恢复服务端默认值）。"
                      }
                    }
                  }
                  CardContent { class: "p-4 pt-2 space-y-3",
                    div { class: "grid gap-2 sm:grid-cols-2",
                      div { class: "space-y-1",
                        Label { class: "text-xs",
                          if is_en { "Command Timeout timeoutMs (ms)" } else { "命令超时 timeoutMs (ms)" }
                        }
                        Input {
                          size: InputSize::Sm,
                          placeholder: locale.pick("默认（如 120000）", "Default (e.g. 120000)"),
                          disabled: !writable || !has_shell,
                          value: rt_shell_timeout(),
                          on_value_change: move |v: String| rt_shell_timeout.set(v),
                        }
                      }
                      div { class: "space-y-1",
                        Label { class: "text-xs",
                          if is_en { "Output Limit maxOutputBytes" } else { "输出上限 maxOutputBytes" }
                        }
                        Input {
                          size: InputSize::Sm,
                          placeholder: locale.pick("默认（如 1048576）", "Default (e.g. 1048576)"),
                          disabled: !writable || !has_shell,
                          value: rt_shell_max_bytes(),
                          on_value_change: move |v: String| rt_shell_max_bytes.set(v),
                        }
                      }
                    }
                    div { class: "flex items-center justify-between",
                      span { class: "text-[11px] text-muted-foreground",
                        if has_shell {
                          if is_en {
                            "Protected by expectedRevision optimistic locking"
                          } else {
                            "受 expectedRevision 乐观锁保护"
                          }
                        } else if is_en {
                          "Shell sandbox namespace is not loaded on this server"
                        } else {
                          "当前服务端未加载 Shell 沙箱命名空间"
                        }
                      }
                      Button {
                        variant: ButtonVariant::Primary,
                        size: ButtonSize::Xs,
                        disabled: !writable || !has_shell,
                        loading: busy_ns.as_deref() == Some(shell_ns),
                        onclick: move |_| {
                          let loc = *state.locale.peek();
                          match build_shell_settings_ops_for(
                            &rt_shell_timeout.read(),
                            &rt_shell_max_bytes.read(),
                            loc,
                          ) {
                            Ok(ops) => save_runtime_ns(
                              shell_ns,
                              ops,
                              loc.pick("Shell 沙箱", "Shell Sandbox"),
                              rev_shell,
                            ),
                            Err(err) => state.notify(BannerKind::Error, err),
                          }
                        },
                        if is_en { "Save Shell Settings" } else { "保存 Shell 设置" }
                      }
                    }
                  }
                }

                // 2. Agent Loop (`agent-loop`)
                Card { class: "shadow-none",
                  CardHeader { class: "p-4 pb-2",
                    div { class: "flex items-center justify-between gap-2",
                      CardTitle { class: "text-sm",
                        if is_en { "Agent Loop Concurrency" } else { "Agent Loop 并发控制" }
                      }
                      Badge { variant: BadgeVariant::Secondary, style: BadgeStyle::Soft, size: BadgeSize::Xs, class: "dsh-mono",
                        "agent-loop"
                      }
                    }
                    CardDescription { class: "text-xs",
                      if is_en {
                        "Cap how many read-only / concurrency-safe tools can run in parallel per step (1 ~ 64)."
                      } else {
                        "限制单步内允许并行执行的只读/并发安全工具数量上限（1 ~ 64）。"
                      }
                    }
                  }
                  CardContent { class: "p-4 pt-2 space-y-3",
                    div { class: "space-y-1",
                      Label { class: "text-xs",
                        if is_en {
                          "Max Parallel Safe Tools (maxParallelToolCalls)"
                        } else {
                          "最大并发安全工具数 (maxParallelToolCalls)"
                        }
                      }
                      Input {
                        size: InputSize::Sm,
                        placeholder: locale.pick("留空使用服务端默认值", "Leave blank for server default"),
                        disabled: !writable || !has_loop,
                        value: rt_agent_parallel(),
                        on_value_change: move |v: String| rt_agent_parallel.set(v),
                      }
                    }
                    div { class: "flex items-center justify-between",
                      span { class: "text-[11px] text-muted-foreground",
                        if has_loop {
                          if is_en {
                            "Synced live with Advanced JSON Namespaces"
                          } else {
                            "与高级 JSON 命名空间实时同步"
                          }
                        } else if is_en {
                          "agent-loop namespace is not loaded on this server"
                        } else {
                          "当前服务端未加载 agent-loop 命名空间"
                        }
                      }
                      Button {
                        variant: ButtonVariant::Primary,
                        size: ButtonSize::Xs,
                        disabled: !writable || !has_loop,
                        loading: busy_ns.as_deref() == Some("agent-loop"),
                        onclick: move |_| {
                          let loc = *state.locale.peek();
                          match build_agent_loop_ops_for(&rt_agent_parallel.read(), loc) {
                            Ok(ops) => save_runtime_ns("agent-loop", ops, "Agent Loop", rev_loop),
                            Err(err) => state.notify(BannerKind::Error, err),
                          }
                        },
                        if is_en { "Save Loop Settings" } else { "保存 Loop 设置" }
                      }
                    }
                  }
                }

                // 3. Web Search & Fetch (`web` + `web-deepseek-api`)
                Card { class: "shadow-none",
                  CardHeader { class: "p-4 pb-2",
                    div { class: "flex items-center justify-between gap-2",
                      CardTitle { class: "text-sm",
                        if is_en { "Web Search & Page Fetch" } else { "Web Search 与网页抓取" }
                      }
                      Badge { variant: BadgeVariant::Secondary, style: BadgeStyle::Soft, size: BadgeSize::Xs, class: "dsh-mono",
                        "web / web-deepseek-api"
                      }
                    }
                    CardDescription { class: "text-xs",
                      if is_en {
                        "Configure remote Agent web search / fetch provider routing and per-search result limits."
                      } else {
                        "配置远端 Agent 的联网检索/抓取 Provider 路由与每次检索条数上限。"
                      }
                    }
                  }
                  CardContent { class: "p-4 pt-2 space-y-3",
                    div { class: "grid gap-2 sm:grid-cols-2",
                      div { class: "space-y-1",
                        Label { class: "text-xs",
                          if is_en { "Search Provider (web.searchProvider)" } else { "搜索 Provider (web.searchProvider)" }
                        }
                        NativeSelect {
                          size: NativeSelectSize::Sm,
                          disabled: !writable || !has_ns("web"),
                          on_value_change: move |v: String| rt_web_search_prov.set(v),
                          NativeSelectOption { value: "".to_string(), selected: rt_web_search_prov().is_empty(),
                            if is_en { "Auto (inherit server)" } else { "自动（继承服务端）" }
                          }
                          NativeSelectOption { value: "deepseek-search-api".to_string(), selected: rt_web_search_prov() == "deepseek-search-api", "deepseek-search-api" }
                          NativeSelectOption { value: "deepseek-official".to_string(), selected: rt_web_search_prov() == "deepseek-official", "deepseek-official (legacy)" }
                        }
                      }
                      div { class: "space-y-1",
                        Label { class: "text-xs",
                          if is_en { "Fetch Provider (web.fetchProvider)" } else { "抓取 Provider (web.fetchProvider)" }
                        }
                        NativeSelect {
                          size: NativeSelectSize::Sm,
                          disabled: !writable || !has_ns("web"),
                          on_value_change: move |v: String| rt_web_fetch_prov.set(v),
                          NativeSelectOption { value: "".to_string(), selected: rt_web_fetch_prov().is_empty(),
                            if is_en { "Auto (inherit server)" } else { "自动（继承服务端）" }
                          }
                          NativeSelectOption { value: "http".to_string(), selected: rt_web_fetch_prov() == "http",
                            if is_en { "http (direct fetch)" } else { "http (本地抓取)" }
                          }
                          NativeSelectOption { value: "deepseek-fetch-api".to_string(), selected: rt_web_fetch_prov() == "deepseek-fetch-api", "deepseek-fetch-api" }
                        }
                      }
                    }
                    div { class: "grid gap-2 sm:grid-cols-3",
                      div { class: "space-y-1",
                        Label { class: "text-xs",
                          if is_en { "Result Count (1~20)" } else { "检索条数 (1~20)" }
                        }
                        Input {
                          size: InputSize::Sm,
                          placeholder: locale.pick("默认", "Default"),
                          disabled: !writable || !has_ns("web-deepseek-api"),
                          value: rt_web_count(),
                          on_value_change: move |v: String| rt_web_count.set(v),
                        }
                      }
                      div { class: "space-y-1",
                        Label { class: "text-xs",
                          if is_en { "Search Billing" } else { "搜索计费凭证" }
                        }
                        NativeSelect {
                          size: NativeSelectSize::Sm,
                          disabled: !writable || !has_ns("web-deepseek-api"),
                          on_value_change: move |v: String| rt_web_search_billing.set(v),
                          NativeSelectOption { value: "auto".to_string(), selected: rt_web_search_billing() == "auto", "auto" }
                          NativeSelectOption { value: "api-key".to_string(), selected: rt_web_search_billing() == "api-key", "api-key" }
                          NativeSelectOption { value: "account".to_string(), selected: rt_web_search_billing() == "account", "account" }
                        }
                      }
                      div { class: "space-y-1",
                        Label { class: "text-xs",
                          if is_en { "Fetch Billing" } else { "抓取计费凭证" }
                        }
                        NativeSelect {
                          size: NativeSelectSize::Sm,
                          disabled: !writable || !has_ns("web-deepseek-api"),
                          on_value_change: move |v: String| rt_web_fetch_billing.set(v),
                          NativeSelectOption { value: "auto".to_string(), selected: rt_web_fetch_billing() == "auto", "auto" }
                          NativeSelectOption { value: "api-key".to_string(), selected: rt_web_fetch_billing() == "api-key", "api-key" }
                          NativeSelectOption { value: "account".to_string(), selected: rt_web_fetch_billing() == "account", "account" }
                        }
                      }
                    }
                    div { class: "flex flex-wrap items-center justify-end gap-2",
                      if has_ns("web") {
                        Button {
                          variant: ButtonVariant::Outline,
                          size: ButtonSize::Xs,
                          disabled: !writable,
                          loading: busy_ns.as_deref() == Some("web"),
                          onclick: move |_| {
                            let loc = *state.locale.peek();
                            let ops = build_web_provider_ops(&rt_web_search_prov.read(), &rt_web_fetch_prov.read());
                            save_runtime_ns(
                              "web",
                              ops,
                              loc.pick("Web Provider 路由", "Web Provider Routing"),
                              rev_web,
                            );
                          },
                          if is_en { "Save Routing" } else { "保存路由" }
                        }
                      }
                      if has_ns("web-deepseek-api") {
                        Button {
                          variant: ButtonVariant::Primary,
                          size: ButtonSize::Xs,
                          disabled: !writable,
                          loading: busy_ns.as_deref() == Some("web-deepseek-api"),
                          onclick: move |_| {
                            let loc = *state.locale.peek();
                            match build_web_api_ops_for(
                              &rt_web_count.read(),
                              &rt_web_search_billing.read(),
                              &rt_web_fetch_billing.read(),
                              loc,
                            ) {
                              Ok(ops) => save_runtime_ns("web-deepseek-api", ops, "Web Search API", rev_web_api),
                              Err(err) => state.notify(BannerKind::Error, err),
                            }
                          },
                          if is_en { "Save API Params" } else { "保存 API 参数" }
                        }
                      }
                      if !has_web {
                        span { class: "text-[11px] text-muted-foreground",
                          if is_en {
                            "Web search namespaces are not loaded on this server"
                          } else {
                            "当前服务端未加载 Web 搜索命名空间"
                          }
                        }
                      }
                    }
                  }
                }

                // 4. Subagent Delegation Limits (`subagent`)
                Card { class: "shadow-none",
                  CardHeader { class: "p-4 pb-2",
                    div { class: "flex items-center justify-between gap-2",
                      CardTitle { class: "text-sm",
                        if is_en { "Subagent Delegation Limits" } else { "Subagent 委托上限" }
                      }
                      Badge { variant: BadgeVariant::Secondary, style: BadgeStyle::Soft, size: BadgeSize::Xs, class: "dsh-mono",
                        "subagent"
                      }
                    }
                    CardDescription { class: "text-xs",
                      if is_en {
                        "Cap maximum recursive subagent depth (0 ~ 8) and concurrent active subagents (1 ~ 32)."
                      } else {
                        "控制子代理最大递归嵌套层级（0 ~ 8）与同时活跃的子代理数量（1 ~ 32）。"
                      }
                    }
                  }
                  CardContent { class: "p-4 pt-2 space-y-3",
                    div { class: "grid gap-2 sm:grid-cols-2",
                      div { class: "space-y-1",
                        Label { class: "text-xs",
                          if is_en { "Max Recursion Depth (maxDepth)" } else { "最大递归深度 (maxDepth)" }
                        }
                        Input {
                          size: InputSize::Sm,
                          placeholder: locale.pick("默认（如 2）", "Default (e.g. 2)"),
                          disabled: !writable || !has_subagent,
                          value: rt_subagent_depth(),
                          on_value_change: move |v: String| rt_subagent_depth.set(v),
                        }
                      }
                      div { class: "space-y-1",
                        Label { class: "text-xs",
                          if is_en {
                            "Max Active Subagents (maxActiveSubagents)"
                          } else {
                            "最大并发子代理 (maxActiveSubagents)"
                          }
                        }
                        Input {
                          size: InputSize::Sm,
                          placeholder: locale.pick("默认（如 4）", "Default (e.g. 4)"),
                          disabled: !writable || !has_subagent,
                          value: rt_subagent_active(),
                          on_value_change: move |v: String| rt_subagent_active.set(v),
                        }
                      }
                    }
                    div { class: "flex items-center justify-between",
                      span { class: "text-[11px] text-muted-foreground",
                        if has_subagent {
                          if is_en {
                            "Prevents runaway delegation or recursive agent storms"
                          } else {
                            "防止多代理失控或递归风暴"
                          }
                        } else if is_en {
                          "subagent namespace is not loaded on this server"
                        } else {
                          "当前服务端未加载 subagent 命名空间"
                        }
                      }
                      Button {
                        variant: ButtonVariant::Primary,
                        size: ButtonSize::Xs,
                        disabled: !writable || !has_subagent,
                        loading: busy_ns.as_deref() == Some("subagent"),
                        onclick: move |_| {
                          let loc = *state.locale.peek();
                          match build_subagent_limit_ops_for(
                            &rt_subagent_depth.read(),
                            &rt_subagent_active.read(),
                            loc,
                          ) {
                            Ok(ops) => save_runtime_ns(
                              "subagent",
                              ops,
                              loc.pick("Subagent 限制", "Subagent Limits"),
                              rev_subagent,
                            ),
                            Err(err) => state.notify(BannerKind::Error, err),
                          }
                        },
                        if is_en { "Save Subagent Settings" } else { "保存 Subagent 设置" }
                      }
                    }
                  }
                }

                // 5. Session Log Upload Preference (`session-log-deepseek`)
                Card { class: "shadow-none md:col-span-2",
                  CardHeader { class: "p-4 pb-2",
                    div { class: "flex items-center justify-between gap-2",
                      CardTitle { class: "text-sm",
                        if is_en { "Session Log Upload Preference" } else { "Session Log 日志上报偏好" }
                      }
                      Badge { variant: BadgeVariant::Secondary, style: BadgeStyle::Soft, size: BadgeSize::Xs, class: "dsh-mono",
                        "session-log-deepseek"
                      }
                    }
                    CardDescription { class: "text-xs",
                      if is_en {
                        "Control whether session logs are uploaded to remote diagnostics (disabled by default on self-hosted API servers)."
                      } else {
                        "控制是否向远端诊断接口上报会话日志（自托管纯 API Server 默认关闭或按需禁用）。"
                      }
                    }
                  }
                  CardContent { class: "p-4 pt-2 flex flex-wrap items-center justify-between gap-3",
                    div { class: "text-xs text-muted-foreground",
                      if has_session_log {
                        if is_en {
                          "Controlled by session-log-deepseek.enabled on the server; toggling commits immediately via optimistic lock."
                        } else {
                          "当前状态由服务端 session-log-deepseek.enabled 字段控制，切换后立即通过乐观锁提交。"
                        }
                      } else if is_en {
                        "The session-log-deepseek plugin is not loaded in this server profile (offline privacy preserved)."
                      } else {
                        "当前服务端 Profile 未加载 session-log-deepseek 插件（已保持离线隐私状态）。"
                      }
                    }
                    Switch {
                      size: SwitchSize::Sm,
                      disabled: !writable || !has_session_log || busy_ns.as_deref() == Some("session-log-deepseek"),
                      checked: rt_session_log_enabled(),
                      on_checked_change: move |next: bool| {
                        let loc = *state.locale.peek();
                        rt_session_log_enabled.set(next);
                        save_runtime_ns(
                          "session-log-deepseek",
                          build_session_log_ops(next),
                          loc.pick("Session Log 偏好", "Session Log Preference"),
                          rev_session_log,
                        );
                      },
                    }
                  }
                }
              }
            }
          }
        }

        // -------------------------------------------------------------------
        // Tab 3: Encrypted Credentials Manager (`credentials/{describe,set,unset}`)
        // -------------------------------------------------------------------
        TabsContent { value: "credentials".to_string(), class: "pt-4 space-y-4",
          if let Some(cerr) = credentials_error.read().clone() {
            Alert { variant: AlertVariant::Destructive, style: AlertStyle::Soft, class: "p-3",
              AlertDescription { class: "text-xs", "{cerr}" }
            }
          }

          Card { class: "shadow-none",
            CardHeader { class: "p-4 pb-3",
              CardTitle { class: "text-sm",
                if is_en { "Add or Inspect Custom Credential Reference" } else { "添加或查询自定义凭证引用" }
              }
              CardDescription { class: "text-xs",
                if is_en {
                  "Write-only security boundary: credentials are encrypted on the server and never echoed back in plaintext."
                } else {
                  "凭证遵循单向写入安全边界：写入后由服务端加密存储，界面仅展示脱敏状态与来源，永不明文回显。"
                }
              }
            }
            CardContent { class: "p-4 pt-0 flex flex-wrap items-center gap-2",
              div { class: "min-w-56 flex-1",
                Input {
                  size: InputSize::Sm,
                  class: "dsh-mono",
                  placeholder: locale.pick(
                    "输入 POSIX 凭证变量名（例如 MY_CUSTOM_API_KEY）",
                    "Enter POSIX credential name (e.g. MY_CUSTOM_API_KEY)",
                  ),
                  value: new_cred_ref_input(),
                  on_value_change: move |v: String| new_cred_ref_input.set(v),
                }
              }
              Button {
                variant: ButtonVariant::Outline,
                size: ButtonSize::Sm,
                onclick: move |_| {
                  let r = new_cred_ref_input.read().trim().to_string();
                  if !is_valid_credential_ref(&r) {
                    let loc = *state.locale.peek();
                    state.notify(
                      BannerKind::Error,
                      loc.pick(
                        "凭证名必须符合 ^[A-Za-z_][A-Za-z0-9_]*$",
                        "Credential name must match ^[A-Za-z_][A-Za-z0-9_]*$",
                      ),
                    );
                    return;
                  }
                  if !custom_cred_refs.peek().contains(&r) {
                    custom_cred_refs.write().push(r);
                  }
                  new_cred_ref_input.set(String::new());
                  load_all();
                },
                if is_en { "+ Add Ref" } else { "+ 添加引用" }
              }
            }
          }

          div { class: "grid gap-3 md:grid-cols-2",
            for (ref_name, info) in creds_snapshot.iter() {
              {
                let r_write = ref_name.clone();
                let r_unset = ref_name.clone();
                let r_input = ref_name.clone();
                let draft_val = cred_draft_values
                  .read()
                  .get(ref_name)
                  .cloned()
                  .unwrap_or_default();
                let is_busy = cred_busy_ref.read().as_deref() == Some(ref_name.as_str());
                rsx! {
                  Card { key: "{ref_name}", class: "shadow-none",
                    CardContent { class: "p-4 space-y-2.5",
                      div { class: "flex flex-wrap items-center justify-between gap-2",
                        span { class: "text-xs font-semibold dsh-mono text-foreground", "{ref_name}" }
                        div { class: "flex items-center gap-1.5",
                          if let Some(src) = &info.source {
                            Badge { variant: BadgeVariant::Outline, style: BadgeStyle::Outline, size: BadgeSize::Xs,
                              "{src}"
                            }
                          }
                          Badge {
                            variant: if info.configured { BadgeVariant::Success } else { BadgeVariant::Secondary },
                            style: BadgeStyle::Soft,
                            size: BadgeSize::Xs,
                            if info.configured {
                              if is_en { "Configured" } else { "已配置" }
                            } else if is_en {
                              "Not Set"
                            } else {
                              "未配置"
                            }
                          }
                        }
                      }

                      if let Some(masked) = &info.masked {
                        div { class: "rounded bg-muted/40 px-2.5 py-1 text-[11px] dsh-mono text-muted-foreground",
                          if is_en { "Masked: {masked}" } else { "脱敏摘要：{masked}" }
                        }
                      }

                      if info.writable {
                        div { class: "flex items-center gap-1.5",
                          div { class: "min-w-0 flex-1",
                            Input {
                              size: InputSize::Sm,
                              r#type: "password",
                              placeholder: locale.pick(
                                "输入新的密钥值（写入后自动清空）",
                                "Enter new secret value (cleared after write)",
                              ),
                              value: draft_val.clone(),
                              on_value_change: move |v: String| {
                                cred_draft_values.write().insert(r_input.clone(), v);
                              },
                            }
                          }
                          Button {
                            variant: ButtonVariant::Primary,
                            size: ButtonSize::Xs,
                            loading: is_busy,
                            disabled: draft_val.trim().is_empty(),
                            onclick: move |_| {
                              let val = cred_draft_values
                                .peek()
                                .get(&r_write)
                                .cloned()
                                .unwrap_or_default();
                              if val.trim().is_empty() {
                                return;
                              }
                              let rname = r_write.clone();
                              cred_busy_ref.set(Some(rname.clone()));
                              spawn(async move {
                                if let Some(client) = state.client.peek().clone() {
                                  let loc = *state.locale.peek();
                                  match client.set_credential(rname.clone(), val).await {
                                    Ok(()) => {
                                      cred_draft_values.write().remove(&rname);
                                      let msg = if loc == Locale::EnUs {
                                        format!("Securely saved credential {rname}")
                                      } else {
                                        format!("已安全写入凭证 {rname}")
                                      };
                                      state.notify(BannerKind::Success, msg);
                                      load_all();
                                    }
                                    Err(err) => {
                                      let msg = if loc == Locale::EnUs {
                                        format!("Failed to save credential: {err}")
                                      } else {
                                        format!("写入凭证失败：{err}")
                                      };
                                      state.notify(BannerKind::Error, msg);
                                    }
                                  }
                                }
                                cred_busy_ref.set(None);
                              });
                            },
                            if is_en { "Write" } else { "写入" }
                          }
                          if info.configured {
                            Button {
                              variant: ButtonVariant::Outline,
                              size: ButtonSize::Xs,
                              disabled: is_busy,
                              onclick: move |_| {
                                let rname = r_unset.clone();
                                cred_busy_ref.set(Some(rname.clone()));
                                spawn(async move {
                                  if let Some(client) = state.client.peek().clone() {
                                    let loc = *state.locale.peek();
                                    match client.unset_credential(rname.clone()).await {
                                      Ok(()) => {
                                        let msg = if loc == Locale::EnUs {
                                          format!("Cleared credential {rname}")
                                        } else {
                                          format!("已清除凭证 {rname}")
                                        };
                                        state.notify(BannerKind::Info, msg);
                                        load_all();
                                      }
                                      Err(err) => {
                                        let msg = if loc == Locale::EnUs {
                                          format!("Failed to clear credential: {err}")
                                        } else {
                                          format!("清除凭证失败：{err}")
                                        };
                                        state.notify(BannerKind::Error, msg);
                                      }
                                    }
                                  }
                                  cred_busy_ref.set(None);
                                });
                              },
                              if is_en { "Clear" } else { "清除" }
                            }
                          }
                        }
                      } else {
                        div { class: "text-[11px] text-muted-foreground",
                          if is_en {
                            "Provided by a read-only layer (e.g. server environment variables)."
                          } else {
                            "此凭证当前由只读层提供（例如服务端环境变量）。"
                          }
                        }
                      }
                    }
                  }
                }
              }
            }
          }
        }

        // -------------------------------------------------------------------
        // Tab 3: Advanced Namespace JSON Editor (preserved from Phase 5)
        // -------------------------------------------------------------------
        TabsContent { value: "namespaces".to_string(), class: "pt-4",
          div { class: "grid gap-4 lg:grid-cols-12",
            // Left namespace directory
            div { class: "lg:col-span-4 space-y-2.5",
              Input {
                size: InputSize::Sm,
                placeholder: locale.pick(
                  "筛选命名空间（如 llm / sandbox / shell）...",
                  "Filter namespaces (e.g. llm / sandbox / shell)...",
                ),
                value: filter_text(),
                on_value_change: move |v: String| filter_text.set(v),
              }

              div { class: "max-h-[65vh] space-y-1.5 overflow-y-auto pr-0.5",
                if filtered_namespaces.is_empty() {
                  div { class: "rounded-md border border-dashed border-border p-4 text-center text-xs text-muted-foreground",
                    if loading() {
                      if is_en { "Loading namespaces..." } else { "正在加载命名空间..." }
                    } else if is_en {
                      "No matching settings namespaces"
                    } else {
                      "未匹配到设置命名空间"
                    }
                  }
                } else {
                  for ns in filtered_namespaces.iter() {
                    {
                      let ns_clone = ns.clone();
                      let is_sel = active_ns_name.as_deref() == Some(ns.ns.as_str());
                      let has_user = ns
                        .user
                        .as_ref()
                        .and_then(Value::as_object)
                        .is_some_and(|m| !m.is_empty());
                      let row_cls = if is_sel {
                        "flex w-full items-center justify-between gap-2 rounded-md border border-primary/50 bg-accent px-3 py-2 text-left text-xs"
                      } else {
                        "flex w-full items-center justify-between gap-2 rounded-md border border-border bg-card px-3 py-2 text-left text-xs hover:bg-accent/50 transition-colors"
                      };
                      rsx! {
                        button {
                          key: "{ns.ns}",
                          r#type: "button",
                          class: "{row_cls}",
                          onclick: move |_| {
                            selected_ns.set(Some(ns_clone.ns.clone()));
                            editor_json.set(initial_user_json(&ns_clone));
                            error_msg.set(None);
                          },
                          div { class: "min-w-0",
                            div { class: "truncate font-medium dsh-mono text-foreground", "{ns.ns}" }
                            div { class: "text-[10px] text-muted-foreground",
                              "rev #{ns.revision}"
                              if !ns.secrets.is_empty() {
                                if is_en {
                                  " · {ns.secrets.len()} secret slots"
                                } else {
                                  " · {ns.secrets.len()} 密钥槽"
                                }
                              }
                            }
                          }
                          if has_user {
                            Badge { variant: BadgeVariant::Info, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                              if is_en { "Overridden" } else { "已覆盖" }
                            }
                          }
                        }
                      }
                    }
                  }
                }
              }
            }

            // Right namespace editor
            div { class: "lg:col-span-8 space-y-4",
              if let Some(ns) = active_ns {
                {
                  let ns_name = ns.ns.clone();
                  let ns_rev = ns.revision;
                  let bool_keys: Vec<(String, bool)> = ns
                    .value
                    .as_object()
                    .map(|obj| {
                      obj
                        .iter()
                        .filter(|(k, _)| !is_secret_top_key(&ns, k))
                        .filter_map(|(k, v)| v.as_bool().map(|b| (k.clone(), b)))
                        .collect()
                    })
                    .unwrap_or_default();

                  rsx! {
                    Card { class: "shadow-none",
                      CardHeader { class: "p-4 pb-3",
                        div { class: "flex flex-wrap items-center justify-between gap-2",
                          div { class: "flex flex-wrap items-center gap-2",
                            CardTitle { class: "text-base dsh-mono", "{ns.ns}" }
                            Badge { variant: BadgeVariant::Outline, style: BadgeStyle::Outline, size: BadgeSize::Xs,
                              "revision #{ns.revision}"
                            }
                            if let Some(applies) = &ns.applies {
                              Badge { variant: BadgeVariant::Secondary, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                                if is_en { "Applies: {applies}" } else { "生效：{applies}" }
                              }
                            }
                          }
                        }
                        CardDescription { class: "text-xs",
                          if is_en {
                            "Changes are submitted to settings/update with expectedRevision={ns.revision} to prevent concurrent overwrites."
                          } else {
                            "修改将携带 expectedRevision={ns.revision} 提交到远端 settings/update，避免并发覆盖。"
                          }
                        }
                      }

                      CardContent { class: "p-4 pt-0 space-y-4",
                        if !ns.secrets.is_empty() {
                          div { class: "rounded-md border border-border bg-muted/35 p-3 space-y-2",
                            div { class: "text-xs font-medium text-foreground",
                              if is_en {
                                "Redacted Secret Slots (values are never sent over RPC)"
                              } else {
                                "脱敏密钥槽位（值不经接口下发）"
                              }
                            }
                            div { class: "flex flex-wrap gap-1.5",
                              for secret in ns.secrets.iter() {
                                Badge {
                                  key: "{secret.path.join(\".\")}",
                                  variant: if secret.set { BadgeVariant::Success } else { BadgeVariant::Warning },
                                  style: BadgeStyle::Soft,
                                  size: BadgeSize::Xs,
                                  class: "dsh-mono",
                                  "{secret.path.join(\".\")}: "
                                  if secret.set {
                                    if is_en { "Configured" } else { "已配置" }
                                  } else if is_en {
                                    "Not Set"
                                  } else {
                                    "未配置"
                                  }
                                }
                              }
                            }
                          }
                        }

                        if !bool_keys.is_empty() {
                          div { class: "space-y-2",
                            div { class: "text-xs font-medium text-foreground",
                              if is_en {
                                "Quick Toggles (synced into JSON patch below)"
                              } else {
                                "快捷开关（同步写入下方 Patch）"
                              }
                            }
                            div { class: "grid gap-2 sm:grid-cols-2",
                              for (key, current_val) in bool_keys {
                                {
                                  let key_toggle = key.clone();
                                  let staged_val = parsed_editor
                                    .as_ref()
                                    .ok()
                                    .and_then(|m| m.get(&key))
                                    .and_then(Value::as_bool)
                                    .unwrap_or(current_val);
                                  rsx! {
                                    div {
                                      key: "{key}",
                                      class: "flex items-center justify-between gap-2 rounded-md border border-border bg-muted/25 px-3 py-2",
                                      span { class: "truncate text-xs dsh-mono text-foreground", "{key}" }
                                      Switch {
                                        size: SwitchSize::Sm,
                                        disabled: !writable,
                                        checked: staged_val,
                                        on_checked_change: move |next| {
                                          let mut map = serde_json::from_str::<Value>(&editor_json.read())
                                            .ok()
                                            .and_then(|v| v.as_object().cloned())
                                            .unwrap_or_default();
                                          map.insert(key_toggle.clone(), Value::Bool(next));
                                          editor_json.set(pretty_json(&Value::Object(map)));
                                        },
                                      }
                                    }
                                  }
                                }
                              }
                            }
                          }
                        }

                        div { class: "space-y-2",
                          div { class: "flex items-center justify-between gap-2",
                            span { class: "text-xs font-medium text-foreground",
                              if is_en {
                                "User Override JSON Patch (settings/update)"
                              } else {
                                "用户覆盖层 JSON Patch（settings/update）"
                              }
                            }
                            if let Err(parse_err) = &parsed_editor {
                              span { class: "text-[11px] text-destructive", "{parse_err}" }
                            } else {
                              span { class: "text-[11px] text-success",
                                if is_en { "Valid JSON" } else { "JSON 合法" }
                              }
                            }
                          }
                          Textarea {
                            size: TextareaSize::Sm,
                            class: "min-h-36 dsh-mono text-xs",
                            disabled: !writable,
                            value: editor_json(),
                            on_value_change: move |v: String| editor_json.set(v),
                          }
                          div { class: "flex flex-wrap items-center justify-end gap-2",
                            {
                              let ns_for_replace = ns_name.clone();
                              rsx! {
                                Button {
                                  variant: ButtonVariant::Outline,
                                  size: ButtonSize::Sm,
                                  disabled: !writable || saving(),
                                  onclick: move |_| {
                                    let target_ns = ns_for_replace.clone();
                                    saving.set(true);
                                    error_msg.set(None);
                                    spawn(async move {
                                      if let Some(client) = state.client.peek().clone() {
                                        let loc = *state.locale.peek();
                                        match client.replace_settings(target_ns.clone(), json!({}), Some(ns_rev)).await {
                                          Ok(updated) => {
                                            editor_json.set(initial_user_json(&updated));
                                            if let Some(desc) = described.write().as_mut()
                                              && let Some(slot) = desc.namespaces.iter_mut().find(|n| n.ns == updated.ns)
                                            {
                                              *slot = updated;
                                            }
                                            let msg = if loc == Locale::EnUs {
                                              format!("Cleared user overrides for {target_ns}")
                                            } else {
                                              format!("已重置 {target_ns} 的用户覆盖")
                                            };
                                            state.notify(BannerKind::Success, msg);
                                          }
                                          Err(err) => {
                                            let msg = if loc == Locale::EnUs {
                                              format!("Reset failed: {err}")
                                            } else {
                                              format!("重置失败：{err}")
                                            };
                                            error_msg.set(Some(msg));
                                          }
                                        }
                                      }
                                      saving.set(false);
                                    });
                                  },
                                  if is_en { "Clear Overrides" } else { "清空用户覆盖" }
                                }
                              }
                            }
                            {
                              let ns_for_save = ns_name.clone();
                              let can_save = writable && parsed_editor.is_ok() && !saving();
                              rsx! {
                                Button {
                                  variant: ButtonVariant::Primary,
                                  size: ButtonSize::Sm,
                                  loading: saving(),
                                  disabled: !can_save,
                                  onclick: move |_| {
                                    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&editor_json.read()) else {
                                      return;
                                    };
                                    let target_ns = ns_for_save.clone();
                                    saving.set(true);
                                    error_msg.set(None);
                                    spawn(async move {
                                      if let Some(client) = state.client.peek().clone() {
                                        let loc = *state.locale.peek();
                                        match client
                                          .update_settings(target_ns.clone(), Value::Object(map), Some(ns_rev))
                                          .await
                                        {
                                          Ok(updated) => {
                                            editor_json.set(initial_user_json(&updated));
                                            if let Some(desc) = described.write().as_mut()
                                              && let Some(slot) = desc.namespaces.iter_mut().find(|n| n.ns == updated.ns)
                                            {
                                              *slot = updated;
                                            }
                                            let msg = if loc == Locale::EnUs {
                                              format!("Saved settings for {target_ns}")
                                            } else {
                                              format!("已保存设置 {target_ns}")
                                            };
                                            state.notify(BannerKind::Success, msg);
                                          }
                                          Err(err) => {
                                            let msg = if loc == Locale::EnUs {
                                              format!("Failed to save settings (click Refresh if a revision conflict occurred): {err}")
                                            } else {
                                              format!("保存设置失败（若发生 revision 冲突请先点重新拉取）：{err}")
                                            };
                                            error_msg.set(Some(msg));
                                          }
                                        }
                                      }
                                      saving.set(false);
                                    });
                                  },
                                  if is_en { "Save Changes" } else { "保存更改" }
                                }
                              }
                            }
                          }
                        }

                        Separator {}

                        Collapsible { default_open: true, class: "rounded-md border border-border bg-muted/25 px-3 py-2",
                          CollapsibleTrigger { class: "w-full text-xs font-medium text-foreground",
                            span {
                              if is_en { "Effective Value (value · redacted)" } else { "当前生效值 (value · 脱敏后)" }
                            }
                            span { class: "text-[11px] text-muted-foreground",
                              if is_en { "Toggle" } else { "展开 / 收起" }
                            }
                          }
                          CollapsibleContent { class: "pt-2",
                            pre { class: "max-h-64 overflow-auto rounded bg-background/90 p-2.5 dsh-mono text-xs text-foreground whitespace-pre-wrap break-words",
                              "{pretty_json(&ns.value)}"
                            }
                          }
                        }

                        if let Some(base) = &ns.base {
                          Collapsible { default_open: false, class: "rounded-md border border-border bg-muted/25 px-3 py-2",
                            CollapsibleTrigger { class: "w-full text-xs font-medium text-foreground",
                              span {
                                if is_en { "Composed Baseline (base)" } else { "组合基线值 (base)" }
                              }
                              span { class: "text-[11px] text-muted-foreground",
                                if is_en { "Toggle" } else { "展开 / 收起" }
                              }
                            }
                            CollapsibleContent { class: "pt-2",
                              pre { class: "max-h-60 overflow-auto rounded bg-background/90 p-2.5 dsh-mono text-xs text-foreground whitespace-pre-wrap break-words",
                                "{pretty_json(base)}"
                              }
                            }
                          }
                        }
                      }
                    }
                  }
                }
              } else {
                Empty {
                  EmptyHeader {
                    EmptyTitle {
                      if is_en { "Select a Settings Namespace" } else { "选择一个设置命名空间" }
                    }
                    EmptyDescription {
                      if is_en {
                        "Choose a namespace on the left to inspect its effective configuration and submit safe updates."
                      } else {
                        "从左侧选择一个命名空间即可查看生效配置并提交安全更新。"
                      }
                    }
                  }
                }
              }
            }
          }
        }

        // -------------------------------------------------------------------
        // Tab 5: Notifications, Webhooks & Web Push (Desktop/Web; Mobile renders inline above)
        // -------------------------------------------------------------------
        if !collapse_advanced {
          TabsContent { value: "notifications".to_string(), class: "pt-4",
            NotificationsTab {}
          }
        }
      }
      }
    }
  }
}

#[component]
fn ClientLanguageCard() -> Element {
  let state = use_context::<AppState>();
  let locale = (state.locale)();
  let is_en = locale == Locale::EnUs;
  let caps = state.capabilities();
  let current_theme = state.theme.read().clone();
  let send_mode = (state.composer_send_mode)();

  rsx! {
    Card { class: "shadow-none",
      CardContent { class: "space-y-3 p-4",
        div { class: "flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between",
          div { class: "space-y-0.5",
            div { class: "text-sm font-medium text-foreground",
              if is_en { "Display Language" } else { "客户端界面语言" }
            }
            p { class: "text-xs text-muted-foreground",
              "{locale.t(CopyKey::SettingsLanguageHint)}"
            }
          }
          div { class: "flex shrink-0 items-center gap-1.5",
            Button {
              variant: if locale == Locale::ZhCn { ButtonVariant::Primary } else { ButtonVariant::Outline },
              size: ButtonSize::Xs,
              onclick: move |_| state.set_locale(Locale::ZhCn),
              "{Locale::ZhCn.display_name()}"
            }
            Button {
              variant: if locale == Locale::EnUs { ButtonVariant::Primary } else { ButtonVariant::Outline },
              size: ButtonSize::Xs,
              onclick: move |_| state.set_locale(Locale::EnUs),
              "{Locale::EnUs.display_name()}"
            }
          }
        }

        if caps.collapse_advanced_settings {
          Separator {}
          div { class: "flex flex-col gap-2 sm:flex-row sm:items-center sm:justify-between",
            div { class: "space-y-0.5",
              div { class: "text-sm font-medium text-foreground",
                {locale.pick("外观主题", "Appearance Theme")}
              }
              p { class: "text-xs text-muted-foreground",
                {locale.pick("选择浅色、深色或自动跟随系统主题。", "Choose light, dark, or match system appearance.")}
              }
            }
            div { class: "flex shrink-0 flex-wrap items-center gap-1.5",
              for (target_theme, zh_lbl, en_lbl) in [
                (Theme::System, "跟随系统", "System"),
                (Theme::Light, "浅色", "Light"),
                (Theme::Dark, "深色", "Dark"),
              ] {
                {
                  let active = current_theme == target_theme;
                  let t_clone = target_theme.clone();
                  rsx! {
                    Button {
                      key: "mob-theme-{en_lbl}",
                      variant: if active { ButtonVariant::Primary } else { ButtonVariant::Outline },
                      size: ButtonSize::Xs,
                      onclick: move |_| state.set_theme(t_clone.clone()),
                      {locale.pick(zh_lbl, en_lbl)}
                    }
                  }
                }
              }
            }
          }

          Separator {}
          div { class: "flex flex-col gap-2 sm:flex-row sm:items-center sm:justify-between",
            div { class: "space-y-0.5",
              div { class: "text-sm font-medium text-foreground",
                {locale.pick("消息发送方式", "Message Send Mode")}
              }
              p { class: "text-xs text-muted-foreground",
                {locale.pick("控制外接键盘回车键行为。", "Choose hardware keyboard Enter behavior.")}
              }
            }
            div { class: "flex shrink-0 flex-wrap items-center gap-1.5",
              Button {
                variant: if send_mode == ComposerSendMode::Enter { ButtonVariant::Primary } else { ButtonVariant::Outline },
                size: ButtonSize::Xs,
                onclick: move |_| state.set_composer_send_mode(ComposerSendMode::Enter),
                {locale.pick("Enter 发送", "Enter to Send")}
              }
              Button {
                variant: if send_mode == ComposerSendMode::CmdEnter { ButtonVariant::Primary } else { ButtonVariant::Outline },
                size: ButtonSize::Xs,
                onclick: move |_| state.set_composer_send_mode(ComposerSendMode::CmdEnter),
                {locale.pick("⌘/Ctrl+Enter 发送", "⌘/Ctrl+Enter")}
              }
            }
          }
        }
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn validates_credential_refs_and_derives_provider_keys() {
    assert!(is_valid_credential_ref("DEEPSEEK_API_KEY"));
    assert!(is_valid_credential_ref("_LOCAL_KEY_2"));
    assert!(!is_valid_credential_ref(""));
    assert!(!is_valid_credential_ref("123_KEY"));
    assert!(!is_valid_credential_ref("BAD-KEY"));
    assert_eq!(derive_key_ref("openrouter"), "OPENROUTER_API_KEY");
    assert_eq!(derive_key_ref("openai-compatible"), "OPENAI_COMPATIBLE_API_KEY");
  }

  #[test]
  fn builds_atomic_provider_mutation_ops() {
    let ops = build_provider_mutation_ops(
      &["providers".to_string(), "acme".to_string()],
      "https://api.acme.dev/v1",
      "ACME_API_KEY",
      "openai-completions",
      Some(&["acme-large".to_string()]),
    );
    assert_eq!(ops.len(), 4);
    assert_eq!(
      ops[0],
      SettingsPathOp::Set {
        path: vec![
          "providers".to_string(),
          "acme".to_string(),
          "baseURL".to_string(),
        ],
        value: Value::String("https://api.acme.dev/v1".to_string()),
      }
    );
    assert_eq!(
      ops[1],
      SettingsPathOp::Set {
        path: vec![
          "providers".to_string(),
          "acme".to_string(),
          "apiKeyEnv".to_string(),
        ],
        value: Value::String("ACME_API_KEY".to_string()),
      }
    );

    let unset_ops = build_provider_mutation_ops(&[], "", "", "", None);
    assert_eq!(
      unset_ops,
      vec![
        SettingsPathOp::Unset {
          path: vec!["baseURL".to_string()],
        },
        SettingsPathOp::Unset {
          path: vec!["apiKeyEnv".to_string()],
        },
      ]
    );
  }

  #[test]
  fn validates_runtime_form_ops_and_detects_revision_conflicts() {
    let shell_ops = build_shell_settings_ops("60000", "").expect("valid shell ops");
    assert_eq!(
      shell_ops,
      vec![
        SettingsPathOp::Set {
          path: vec!["timeoutMs".to_string()],
          value: Value::from(60_000u64),
        },
        SettingsPathOp::Unset {
          path: vec!["maxOutputBytes".to_string()],
        },
      ]
    );
    assert!(build_shell_settings_ops("50", "").is_err());

    let loop_ops = build_agent_loop_ops("8").expect("valid loop ops");
    assert_eq!(
      loop_ops,
      vec![SettingsPathOp::Set {
        path: vec!["maxParallelToolCalls".to_string()],
        value: Value::from(8u64),
      }]
    );
    assert!(build_agent_loop_ops("0").is_err());

    let web_ops = build_web_provider_ops("deepseek-search-api", "");
    assert_eq!(web_ops.len(), 2);
    let api_ops = build_web_api_ops("5", "api-key", "auto").expect("valid web api ops");
    assert_eq!(
      api_ops[2],
      SettingsPathOp::Unset {
        path: vec!["fetchBilling".to_string()],
      }
    );

    let sub_ops = build_subagent_limit_ops("2", "6").expect("valid subagent ops");
    assert_eq!(sub_ops.len(), 2);
    assert!(build_subagent_limit_ops("2", "0").is_err());

    let log_ops = build_session_log_ops(false);
    assert_eq!(
      log_ops,
      vec![SettingsPathOp::Set {
        path: vec!["enabled".to_string()],
        value: Value::Bool(false),
      }]
    );

    assert!(is_settings_revision_conflict("settings/revision-conflict: stale expectedRevision"));
    assert!(!is_settings_revision_conflict("network timeout"));
  }
}
