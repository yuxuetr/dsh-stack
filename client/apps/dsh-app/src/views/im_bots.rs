//! Unified two-way IM Bots management panel backed by the Host-only `imConnector/*` Remote:
//! - Live `imConnector/watch` stream of registered platforms (Feishu/Lark, QQ) and bots
//! - Pure-Rust SVG QR-code streaming provisioning (`imConnector/provision`, zero JS `eval`)
//! - Credentials creation (`imConnector/create`, write-only secret stays on Host)
//! - Allowlist (`users`/`chats`/`writable`) & Agent Preset / Model / cwd dispatcher editing
//! - One-click readiness inspection (`imConnector/check`), secret rotation, enable/disable, and removal

use std::collections::BTreeMap;

use dioxus::prelude::*;
use dioxus_shadcn::{
  Alert, AlertDescription, AlertStyle, AlertVariant, Badge, BadgeSize, BadgeStyle, BadgeVariant,
  Button, ButtonSize, ButtonVariant, Card, CardContent, CardDescription, CardHeader, CardTitle,
  InputSize, Label, NativeSelect, NativeSelectOption, NativeSelectSize, Switch, SwitchSize,
};
use crate::ime_input::Input;
use dsh_client_rs::{
  DshError, ImBotAccessView, ImBotCreateRequest, ImBotDispatchView, ImBotOptionValue,
  ImBotOptions, ImBotReadinessView, ImBotStateView, ImBotUpdateRequest, ImConnectorErrorCode,
  ImConnectorSnapshot, ImProvisionFrame, ImProvisionStart,
};
use qrcode::QrCode;

use crate::desktop;
use crate::i18n::{CopyKey, Locale};
use crate::state::{AppState, BannerKind};

/// Deterministic test seed for SSR verification of `ImBotsPanel`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ImBotsSeed {
  pub snapshot: Option<ImConnectorSnapshot>,
  pub provision_notice: Option<ProvisionNoticeState>,
  pub readiness_by_bot: BTreeMap<String, ImBotReadinessView>,
}

/// Active QR/link notice frame streamed by `imConnector/provision`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProvisionNoticeState {
  pub message: String,
  pub url: Option<String>,
  pub code: Option<String>,
}

/// Generate a pure-Rust SVG `<path>` string and viewBox width for a QR code (zero `innerHTML`, zero JS).
pub fn qr_svg_geometry(data: &str) -> Option<(usize, String)> {
  let trimmed = data.trim();
  if trimmed.is_empty() {
    return None;
  }
  let code = QrCode::new(trimmed.as_bytes()).ok()?;
  let width = code.width();
  let quiet = 2usize;
  let total = width + quiet * 2;
  let colors = code.to_colors();
  let mut path = String::with_capacity(colors.len() * 8);
  for y in 0..width {
    for x in 0..width {
      if matches!(colors.get(y * width + x), Some(qrcode::Color::Dark)) {
        let px = x + quiet;
        let py = y + quiet;
        path.push_str(&format!("M{px} {py}h1v1h-1z"));
      }
    }
  }
  Some((total, path))
}

/// Split a comma/newline/whitespace separated allowlist input into deduplicated non-empty ids.
pub fn parse_allowlist_input(raw: &str) -> Vec<String> {
  let mut out = Vec::new();
  for token in raw.split([',', '\n', '\r', ';', ' ', '\t']) {
    let clean = token.trim();
    if !clean.is_empty() && !out.iter().any(|existing| existing == clean) {
      out.push(clean.to_string());
    }
  }
  out
}

/// Localized display label for an IM connector platform id.
pub fn platform_label(platform: &str, locale: Locale) -> String {
  match (platform, locale) {
    ("lark", Locale::ZhCn) => "飞书 / Lark".to_string(),
    ("lark", Locale::EnUs) => "Feishu / Lark".to_string(),
    ("qq", Locale::ZhCn) => "QQ 官方机器人".to_string(),
    ("qq", Locale::EnUs) => "QQ Official Bot".to_string(),
    (other, _) => other.to_string(),
  }
}

/// Localize typed `imConnector/*` RPC failures for user-facing alerts.
pub fn format_im_error(err: &DshError, locale: Locale) -> String {
  match ImConnectorErrorCode::from_dsh_error(err) {
    Some(ImConnectorErrorCode::Configuration) => format!(
      "{}{err}",
      locale.pick("配置参数校验未通过：", "Invalid bot configuration: ")
    ),
    Some(ImConnectorErrorCode::Conflict) => locale
      .pick(
        "该平台应用（App ID）已存在对应机器人，无法重复添加。",
        "A bot for this platform application (App ID) already exists.",
      )
      .to_string(),
    Some(ImConnectorErrorCode::NotFound) => locale
      .pick("未找到目标机器人，可能已被删除。", "Target bot not found (it may have been removed).")
      .to_string(),
    Some(ImConnectorErrorCode::Unavailable) => locale
      .pick(
        "目标平台当前不可用或服务端未启用该 IM 适配器。",
        "Platform is currently unavailable or not enabled on the server.",
      )
      .to_string(),
    Some(ImConnectorErrorCode::ProvisionFailed { reason }) => match reason.as_deref() {
      Some("expired") => locale
        .pick("扫码二维码已过期，请重新发起扫码创建。", "QR code expired. Start provisioning again.")
        .to_string(),
      Some("denied") => locale
        .pick("授权已在移动端被取消或拒绝。", "Authorization was denied or cancelled on the platform.")
        .to_string(),
      Some(other) => format!(
        "{}({other}) {err}",
        locale.pick("扫码创建机器人失败：", "Bot provisioning failed: ")
      ),
      None => format!(
        "{}{err}",
        locale.pick("扫码创建机器人失败：", "Bot provisioning failed: ")
      ),
    },
    None => err.to_string(),
  }
}

fn state_badge_info(state: &ImBotStateView, locale: Locale) -> (BadgeVariant, String) {
  match state {
    ImBotStateView::Running { status, .. } => {
      let variant = match status.as_str() {
        "online" => BadgeVariant::Success,
        "connect" | "reconnect" => BadgeVariant::Info,
        "offline" | "disconnect" => BadgeVariant::Warning,
        _ => BadgeVariant::Secondary,
      };
      let label = match (status.as_str(), locale) {
        ("online", Locale::ZhCn) => "在线运行".to_string(),
        ("online", Locale::EnUs) => "Online".to_string(),
        ("connect", Locale::ZhCn) => "正在连接".to_string(),
        ("connect", Locale::EnUs) => "Connecting".to_string(),
        ("reconnect", Locale::ZhCn) => "正在重连".to_string(),
        ("reconnect", Locale::EnUs) => "Reconnecting".to_string(),
        ("offline" | "disconnect", Locale::ZhCn) => "已离线".to_string(),
        ("offline" | "disconnect", Locale::EnUs) => "Offline".to_string(),
        (_, Locale::ZhCn) => "运行中".to_string(),
        (_, Locale::EnUs) => "Running".to_string(),
      };
      (variant, label)
    }
    ImBotStateView::Starting => (
      BadgeVariant::Info,
      locale.pick("启动中", "Starting").to_string(),
    ),
    ImBotStateView::Stopped => (
      BadgeVariant::Secondary,
      locale.pick("已停用", "Stopped").to_string(),
    ),
    ImBotStateView::Unavailable => (
      BadgeVariant::Warning,
      locale.pick("平台未挂载", "Unavailable").to_string(),
    ),
    ImBotStateView::Conflict => (
      BadgeVariant::Destructive,
      locale.pick("ID 冲突", "Conflict").to_string(),
    ),
    ImBotStateView::Failed { .. } => (
      BadgeVariant::Destructive,
      locale.pick("启动失败", "Failed").to_string(),
    ),
  }
}

fn build_access_view(
  users_raw: &str,
  chats_raw: &str,
  writable: bool,
  enable_dispatch: bool,
  preset: &str,
  model_pair: &str,
  cwd: &str,
) -> ImBotAccessView {
  let dispatch = if enable_dispatch {
    let (provider, model) = model_pair
      .split_once('/')
      .map(|(p, m)| (p.trim().to_string(), m.trim().to_string()))
      .unwrap_or_default();
    if !preset.trim().is_empty()
      && !provider.is_empty()
      && !model.is_empty()
      && !cwd.trim().is_empty()
    {
      Some(ImBotDispatchView {
        agent_preset: preset.trim().to_string(),
        provider,
        model,
        cwd: cwd.trim().to_string(),
      })
    } else {
      None
    }
  } else {
    None
  };
  ImBotAccessView {
    chats: parse_allowlist_input(chats_raw),
    users: parse_allowlist_input(users_raw),
    writable,
    dispatch,
  }
}

fn build_platform_options(platform: &str, lark_domain: &str) -> Option<ImBotOptions> {
  if platform == "lark" && !lark_domain.trim().is_empty() {
    let mut map = ImBotOptions::new();
    map.insert(
      "domain".to_string(),
      ImBotOptionValue::String(lark_domain.trim().to_string()),
    );
    Some(map)
  } else {
    None
  }
}

/// Interactive two-way IM Bots management panel (`imConnector/*`).
#[component]
pub fn ImBotsPanel(#[props(default)] initial_seed: Option<ImBotsSeed>) -> Element {
  let state = use_context::<AppState>();
  let locale = (state.locale)();
  let is_en = locale == Locale::EnUs;
  let snap_app = state.snapshot.read().clone();

  let has_seed = initial_seed.is_some();
  let seed_snap = initial_seed.as_ref().and_then(|s| s.snapshot.clone());
  let seed_notice = initial_seed
    .as_ref()
    .and_then(|s| s.provision_notice.clone());
  let seed_readiness = initial_seed
    .as_ref()
    .map(|s| s.readiness_by_bot.clone())
    .unwrap_or_default();

  let mut im_snapshot = use_signal(move || seed_snap);
  let mut loading = use_signal(move || !has_seed);
  let mut feature_disabled = use_signal(|| false);
  let mut error_msg = use_signal(|| None::<String>);
  let mut watch_seq = use_signal(|| 0u64);

  // Creation form state (supports QR provisioning & Credentials mode)
  let mut create_mode = use_signal(|| "qr".to_string());
  let mut form_platform = use_signal(|| "lark".to_string());
  let mut form_lark_domain = use_signal(|| "feishu".to_string());
  let mut form_label = use_signal(String::new);
  let mut form_app_id = use_signal(String::new);
  let mut form_secret = use_signal(String::new);
  let mut form_admit_owner = use_signal(|| true);
  let mut form_writable = use_signal(|| true);
  let mut form_users = use_signal(String::new);
  let mut form_chats = use_signal(String::new);
  let mut form_enable_dispatch = use_signal(|| true);
  let default_preset = snap_app
    .presets
    .iter()
    .find(|p| p.is_default)
    .or_else(|| snap_app.presets.first())
    .map(|p| p.id.clone())
    .unwrap_or_else(|| "standard".to_string());
  let default_model = snap_app
    .default_model_label()
    .unwrap_or_else(|| "deepseek/deepseek-chat".to_string());
  let default_cwd = snap_app
    .workspaces
    .first()
    .map(|w| w.path.clone())
    .unwrap_or_else(|| "/workspaces".to_string());
  let mut form_preset = use_signal(move || default_preset);
  let mut form_model = use_signal(move || default_model);
  let mut form_cwd = use_signal(move || default_cwd);

  let mut submitting = use_signal(|| false);
  let mut provisioning = use_signal(|| false);
  let mut provision_seq = use_signal(|| 0u64);
  let mut provision_notice = use_signal(move || seed_notice);

  // Per-bot interactive state (readiness checks, inline edit, secret rotation, delete confirm)
  let mut readiness_map = use_signal(move || seed_readiness);
  let mut checking_bot_id = use_signal(|| None::<String>);
  let mut busy_bot_id = use_signal(|| None::<String>);
  let mut editing_bot_id = use_signal(|| None::<String>);
  let mut edit_label = use_signal(String::new);
  let mut edit_users = use_signal(String::new);
  let mut edit_chats = use_signal(String::new);
  let mut edit_writable = use_signal(|| true);
  let mut edit_enable_dispatch = use_signal(|| true);
  let mut edit_preset = use_signal(String::new);
  let mut edit_model = use_signal(String::new);
  let mut edit_cwd = use_signal(String::new);
  let mut rotating_secret_bot_id = use_signal(|| None::<String>);
  let mut rotating_secret_input = use_signal(String::new);
  let mut confirm_remove_bot_id = use_signal(|| None::<String>);

  let conn_seq = (state.connection_seq)();
  use_effect(use_reactive(&conn_seq, move |_| {
    if has_seed {
      return;
    }
    let my_seq = watch_seq.peek().wrapping_add(1);
    watch_seq.set(my_seq);
    loading.set(true);
    feature_disabled.set(false);
    error_msg.set(None);
    spawn(async move {
      let Some(client) = state.client.peek().clone() else {
        loading.set(false);
        return;
      };
      match client.watch_im_connector().await {
        Ok(mut stream) => {
          loading.set(false);
          while let Some(item) = stream.next_item().await {
            if *watch_seq.peek() != my_seq {
              return;
            }
            match item {
              Ok(snapshot) => {
                if !snapshot.platforms.is_empty()
                  && !snapshot
                    .platforms
                    .iter()
                    .any(|p| p == form_platform.peek().as_str())
                  && let Some(first) = snapshot.platforms.first()
                {
                  form_platform.set(first.clone());
                }
                im_snapshot.set(Some(snapshot));
                feature_disabled.set(false);
              }
              Err(err) => {
                let code = err.rpc_code().unwrap_or("");
                if code.contains("not-found")
                  || code.contains("unavailable")
                  || err.to_string().contains("imConnector")
                {
                  feature_disabled.set(true);
                } else {
                  let loc = *state.locale.peek();
                  error_msg.set(Some(format_im_error(&err, loc)));
                }
                break;
              }
            }
          }
        }
        Err(err) => {
          loading.set(false);
          let raw = err.to_string();
          if err.rpc_code().is_some_and(|c| {
            c.contains("not-found") || c.contains("unavailable") || c == "method-not-found"
          }) || raw.contains("imConnector/watch")
          {
            feature_disabled.set(true);
          } else {
            let loc = *state.locale.peek();
            error_msg.set(Some(format_im_error(&err, loc)));
          }
        }
      }
    });
  }));

  // Collect available model options from server catalog for dispatcher selectors.
  let mut model_choices: Vec<String> = Vec::new();
  if let Some(catalog) = snap_app.models.as_ref() {
    for group in &catalog.groups {
      for m in &group.models {
        model_choices.push(format!("{}/{}", group.id, m.id));
      }
    }
  }
  if model_choices.is_empty() {
    model_choices.push(form_model());
  }

  let current_snap = im_snapshot.read().clone();
  let platforms = current_snap
    .as_ref()
    .map(|s| s.platforms.clone())
    .unwrap_or_default();
  let bots = current_snap
    .as_ref()
    .map(|s| s.bots.clone())
    .unwrap_or_default();

  rsx! {
    div { class: "space-y-4",
      if loading() {
        div { class: "rounded-md border border-border bg-card p-6 text-center text-xs text-muted-foreground",
          {locale.pick("正在连接服务端 IM 机器人控制器 (imConnector/watch)...", "Connecting to server IM Bot controller (imConnector/watch)...")}
        }
      } else if feature_disabled() {
        Card { class: "shadow-none",
          CardHeader { class: "p-4 sm:p-5",
            CardTitle { class: "text-base",
              {locale.pick("服务端尚未启用双向 IM 机器人模块", "Two-Way IM Bot Connector Is Disabled on Server")}
            }
            CardDescription { class: "text-xs leading-relaxed",
              {locale.pick(
                "双向对话机器人由服务端原生 pure-Host 插件按需提供（零浏览器前端负担）。在服务端 `.env` 中设置 `DSH_ENABLE_IM=1`（如需 QQ 机器人再设 `DSH_IM_ENABLE_QQ=1`）并重启容器后，即可在此通过纯 Rust 二维码一键扫码创建飞书/Lark 或 QQ 机器人。",
                "Two-way IM bots run through the server's opt-in pure-Host overlay (zero browser UI weight). Enable `DSH_ENABLE_IM=1` (plus optional `DSH_IM_ENABLE_QQ=1`) in your server `.env` and restart the container to provision Feishu/Lark or QQ bots here via QR code or app credentials.",
              )}
            }
          }
          CardContent { class: "p-4 pt-0 sm:p-5 sm:pt-0",
            div { class: "rounded-md border border-border bg-muted/40 p-3 dsh-mono text-xs text-foreground space-y-1",
              div { "DSH_ENABLE_IM=1" }
              div { "# Optional: enable QQ official bot platform" }
              div { "DSH_IM_ENABLE_QQ=1" }
            }
          }
        }
      } else {
        if let Some(err) = error_msg.read().clone() {
          Alert { variant: AlertVariant::Destructive, style: AlertStyle::Soft, class: "p-3",
            AlertDescription { class: "text-xs break-all", "{err}" }
          }
        }

        // Card 1: Provision (QR Code) or Create (Credentials) a Bot
        Card { class: "shadow-none",
          CardHeader { class: "p-4 pb-2 sm:p-5 sm:pb-2",
            div { class: "flex flex-wrap items-center justify-between gap-2",
              div { class: "space-y-0.5",
                CardTitle { class: "text-base",
                  {locale.pick("新增双向对话机器人", "Add Two-Way IM Bot")}
                }
                CardDescription { class: "text-xs",
                  {locale.pick(
                    "支持纯 Rust SVG 扫码一键创建（飞书 / Lark / QQ）或粘贴已有 App ID / Secret（密钥仅写服务端凭据库，绝不回传前端）。",
                    "Provision Feishu / Lark / QQ bots via pure-Rust SVG QR scan or existing App ID / Secret (secrets stay strictly in the Host credential store).",
                  )}
                }
              }
              div { class: "inline-flex items-center gap-1 rounded-md border border-border bg-muted/40 p-0.5",
                Button {
                  variant: if create_mode() == "qr" { ButtonVariant::Primary } else { ButtonVariant::Ghost },
                  size: ButtonSize::Xs,
                  class: "whitespace-nowrap shrink-0",
                  onclick: move |_| create_mode.set("qr".to_string()),
                  {locale.pick("扫码创建 (QR)", "QR Provisioning")}
                }
                Button {
                  variant: if create_mode() == "credentials" { ButtonVariant::Primary } else { ButtonVariant::Ghost },
                  size: ButtonSize::Xs,
                  class: "whitespace-nowrap shrink-0",
                  onclick: move |_| create_mode.set("credentials".to_string()),
                  {locale.pick("凭证模式", "App Credentials")}
                }
              }
            }
          }
          CardContent { class: "p-4 pt-2 sm:p-5 sm:pt-2 space-y-3",
            if platforms.is_empty() {
              div { class: "rounded-md border border-dashed border-border p-4 text-xs text-muted-foreground",
                {locale.pick("服务端未注册任何可用 IM 平台适配器。", "No IM platform adapters are registered on the server.")}
              }
            } else {
              div { class: "grid gap-3 sm:grid-cols-2 lg:grid-cols-3",
                div { class: "space-y-1",
                  Label { r#for: "im-bot-platform", {locale.pick("平台", "Platform")} }
                  NativeSelect {
                    id: "im-bot-platform",
                    size: NativeSelectSize::Sm,
                    value: form_platform(),
                    on_value_change: move |v: String| form_platform.set(v),
                    for p in platforms.iter() {
                      NativeSelectOption {
                        key: "{p}",
                        value: p.clone(),
                        selected: form_platform() == *p,
                        "{platform_label(p, locale)}"
                      }
                    }
                  }
                }
                if form_platform() == "lark" {
                  div { class: "space-y-1",
                    Label { r#for: "im-bot-lark-domain", {locale.pick("服务区域", "Region")} }
                    NativeSelect {
                      id: "im-bot-lark-domain",
                      size: NativeSelectSize::Sm,
                      value: form_lark_domain(),
                      on_value_change: move |v: String| form_lark_domain.set(v),
                      NativeSelectOption {
                        value: "feishu".to_string(),
                        selected: form_lark_domain() == "feishu",
                        {locale.pick("飞书中国 (feishu)", "Feishu China (feishu)")}
                      }
                      NativeSelectOption {
                        value: "lark".to_string(),
                        selected: form_lark_domain() == "lark",
                        {locale.pick("Lark 国际版 (lark)", "Lark Global (lark)")}
                      }
                    }
                  }
                }
                div { class: "space-y-1",
                  Label { r#for: "im-bot-label", {locale.pick("机器人名称", "Bot Label")} }
                  Input {
                    id: "im-bot-label",
                    size: InputSize::Sm,
                    placeholder: locale.pick("例如：研发值班助手", "e.g., Dev Ops Assistant"),
                    value: form_label(),
                    on_value_change: move |v: String| form_label.set(v),
                  }
                }
              }

              if create_mode() == "credentials" {
                div { class: "grid gap-3 sm:grid-cols-2",
                  div { class: "space-y-1",
                    Label { r#for: "im-bot-appid", "App ID" }
                    Input {
                      id: "im-bot-appid",
                      size: InputSize::Sm,
                      class: "dsh-mono",
                      placeholder: "cli_xxxxxxxxxxxx",
                      value: form_app_id(),
                      on_value_change: move |v: String| form_app_id.set(v),
                    }
                  }
                  div { class: "space-y-1",
                    Label { r#for: "im-bot-secret", {locale.pick("App Secret（仅写入服务端）", "App Secret (Host write-only)")} }
                    Input {
                      id: "im-bot-secret",
                      size: InputSize::Sm,
                      r#type: "password",
                      class: "dsh-mono",
                      placeholder: "••••••••••••••••",
                      value: form_secret(),
                      on_value_change: move |v: String| form_secret.set(v),
                    }
                  }
                }
              }

              // Allowlist & Admission rules
              div { class: "grid gap-3 sm:grid-cols-2",
                div { class: "space-y-1",
                  Label { r#for: "im-bot-users", {locale.pick("白名单用户 ID（逗号分隔，空=允许所有）", "Admitted User IDs (comma-separated, empty = all)")} }
                  Input {
                    id: "im-bot-users",
                    size: InputSize::Sm,
                    class: "dsh-mono",
                    placeholder: "ou_xxx, ou_yyy",
                    value: form_users(),
                    on_value_change: move |v: String| form_users.set(v),
                  }
                }
                div { class: "space-y-1",
                  Label { r#for: "im-bot-chats", {locale.pick("白名单群聊 ID（逗号分隔，空=允许所有）", "Admitted Chat IDs (comma-separated, empty = all)")} }
                  Input {
                    id: "im-bot-chats",
                    size: InputSize::Sm,
                    class: "dsh-mono",
                    placeholder: "oc_xxx, oc_yyy",
                    value: form_chats(),
                    on_value_change: move |v: String| form_chats.set(v),
                  }
                }
              }

              div { class: "flex flex-wrap items-center gap-4 text-xs",
                if create_mode() == "qr" {
                  label { class: "inline-flex items-center gap-2 cursor-pointer",
                    Switch {
                      size: SwitchSize::Sm,
                      checked: form_admit_owner(),
                      on_checked_change: move |v: bool| form_admit_owner.set(v),
                    }
                    span { {locale.pick("仅允许扫码者本人对话（自动写入用户白名单）", "Auto-admit QR scanner to user allowlist")} }
                  }
                }
                label { class: "inline-flex items-center gap-2 cursor-pointer",
                  Switch {
                    size: SwitchSize::Sm,
                    checked: form_writable(),
                    on_checked_change: move |v: bool| form_writable.set(v),
                  }
                  span { {locale.pick("允许托管会话主动发消息到白名单群", "Allow hosted sessions to send into admitted chats")} }
                }
                label { class: "inline-flex items-center gap-2 cursor-pointer",
                  Switch {
                    size: SwitchSize::Sm,
                    checked: form_enable_dispatch(),
                    on_checked_change: move |v: bool| form_enable_dispatch.set(v),
                  }
                  span { {locale.pick("自动绑定默认 Agent 调度器", "Bind default Agent dispatcher")} }
                }
              }

              if form_enable_dispatch() {
                div { class: "grid gap-3 rounded-md border border-border bg-muted/25 p-3 sm:grid-cols-3",
                  div { class: "space-y-1",
                    Label { r#for: "im-dispatch-preset", {locale.pick("默认 Agent Preset", "Default Agent Preset")} }
                    NativeSelect {
                      id: "im-dispatch-preset",
                      size: NativeSelectSize::Sm,
                      value: form_preset(),
                      on_value_change: move |v: String| form_preset.set(v),
                      if snap_app.presets.is_empty() {
                        NativeSelectOption { value: "standard".to_string(), selected: true, "standard" }
                      } else {
                        for p in snap_app.presets.iter() {
                          NativeSelectOption {
                            key: "{p.id}",
                            value: p.id.clone(),
                            selected: form_preset() == p.id,
                            "{p.name.as_deref().unwrap_or(&p.id)}"
                          }
                        }
                      }
                    }
                  }
                  div { class: "space-y-1",
                    Label { r#for: "im-dispatch-model", {locale.pick("默认模型 (provider/model)", "Default Model")} }
                    NativeSelect {
                      id: "im-dispatch-model",
                      size: NativeSelectSize::Sm,
                      value: form_model(),
                      on_value_change: move |v: String| form_model.set(v),
                      for m in model_choices.iter() {
                        NativeSelectOption {
                          key: "{m}",
                          value: m.clone(),
                          selected: form_model() == *m,
                          "{m}"
                        }
                      }
                    }
                  }
                  div { class: "space-y-1",
                    Label { r#for: "im-dispatch-cwd", {locale.pick("工作目录（绝对路径）", "Working Directory (Absolute)")} }
                    Input {
                      id: "im-dispatch-cwd",
                      size: InputSize::Sm,
                      class: "dsh-mono",
                      placeholder: "/workspaces",
                      value: form_cwd(),
                      on_value_change: move |v: String| form_cwd.set(v),
                    }
                  }
                }
              }

              // Action CTA
              div { class: "flex flex-wrap items-center justify-end gap-2",
                if create_mode() == "qr" {
                  if provisioning() {
                    Button {
                      variant: ButtonVariant::Outline,
                      size: ButtonSize::Sm,
                      onclick: move |_| {
                        let next = provision_seq.peek().wrapping_add(1);
                        provision_seq.set(next);
                        provisioning.set(false);
                        provision_notice.set(None);
                      },
                      {locale.pick("取消扫码", "Cancel QR Provisioning")}
                    }
                  }
                  Button {
                    variant: ButtonVariant::Primary,
                    size: ButtonSize::Sm,
                    loading: provisioning(),
                    disabled: form_label.read().trim().is_empty() || provisioning(),
                    onclick: move |_| {
                      let label = form_label.read().trim().to_string();
                      if label.is_empty() {
                        return;
                      }
                      let platform = form_platform.read().clone();
                      let lark_dom = form_lark_domain.read().clone();
                      let access = build_access_view(
                        &form_users.read(),
                        &form_chats.read(),
                        *form_writable.peek(),
                        *form_enable_dispatch.peek(),
                        &form_preset.read(),
                        &form_model.read(),
                        &form_cwd.read(),
                      );
                      let req = ImProvisionStart {
                        platform: platform.clone(),
                        label,
                        options: build_platform_options(&platform, &lark_dom),
                        enabled: Some(true),
                        access,
                        admit_owner: *form_admit_owner.peek(),
                      };
                      let my_pseq = provision_seq.peek().wrapping_add(1);
                      provision_seq.set(my_pseq);
                      provisioning.set(true);
                      provision_notice.set(None);
                      error_msg.set(None);
                      spawn(async move {
                        let Some(client) = state.client.peek().clone() else {
                          provisioning.set(false);
                          return;
                        };
                        let loc = *state.locale.peek();
                        match client.provision_im_bot(req).await {
                          Ok(mut stream) => {
                            while let Some(frame) = stream.next_item().await {
                              if *provision_seq.peek() != my_pseq {
                                return;
                              }
                              match frame {
                                Ok(ImProvisionFrame::Notice { message, url, code }) => {
                                  provision_notice.set(Some(ProvisionNoticeState {
                                    message,
                                    url,
                                    code,
                                  }));
                                }
                                Ok(ImProvisionFrame::Created { bot }) => {
                                  provision_notice.set(None);
                                  provisioning.set(false);
                                  form_label.set(String::new());
                                  let msg = if loc == Locale::EnUs {
                                    format!("Provisioned IM bot \"{}\"", bot.label)
                                  } else {
                                    format!("已成功扫码创建机器人「{}」", bot.label)
                                  };
                                  state.notify(BannerKind::Success, msg);
                                  return;
                                }
                                Err(err) => {
                                  error_msg.set(Some(format_im_error(&err, loc)));
                                  break;
                                }
                              }
                            }
                          }
                          Err(err) => {
                            error_msg.set(Some(format_im_error(&err, loc)));
                          }
                        }
                        if *provision_seq.peek() == my_pseq {
                          provisioning.set(false);
                        }
                      });
                    },
                    {locale.pick("生成扫码二维码", "Start QR Provisioning")}
                  }
                } else {
                  Button {
                    variant: ButtonVariant::Primary,
                    size: ButtonSize::Sm,
                    loading: submitting(),
                    disabled: form_label.read().trim().is_empty()
                      || form_app_id.read().trim().is_empty()
                      || form_secret.read().trim().is_empty()
                      || submitting(),
                    onclick: move |_| {
                      let platform = form_platform.read().clone();
                      let lark_dom = form_lark_domain.read().clone();
                      let req = ImBotCreateRequest {
                        platform: platform.clone(),
                        label: form_label.read().trim().to_string(),
                        app_id: form_app_id.read().trim().to_string(),
                        secret: form_secret.read().trim().to_string(),
                        options: build_platform_options(&platform, &lark_dom),
                        enabled: Some(true),
                        access: build_access_view(
                          &form_users.read(),
                          &form_chats.read(),
                          *form_writable.peek(),
                          *form_enable_dispatch.peek(),
                          &form_preset.read(),
                          &form_model.read(),
                          &form_cwd.read(),
                        ),
                      };
                      submitting.set(true);
                      error_msg.set(None);
                      spawn(async move {
                        let loc = *state.locale.peek();
                        if let Some(client) = state.client.peek().clone() {
                          match client.create_im_bot(req).await {
                            Ok(bot) => {
                              form_label.set(String::new());
                              form_app_id.set(String::new());
                              form_secret.set(String::new());
                              let msg = if loc == Locale::EnUs {
                                format!("Created IM bot \"{}\"", bot.label)
                              } else {
                                format!("已创建并启动机器人「{}」", bot.label)
                              };
                              state.notify(BannerKind::Success, msg);
                            }
                            Err(err) => error_msg.set(Some(format_im_error(&err, loc))),
                          }
                        }
                        submitting.set(false);
                      });
                    },
                    {locale.pick("保存并启动机器人", "Create & Start Bot")}
                  }
                }
              }

              // Live pure-Rust SVG QR code provisioning panel
              if let Some(notice) = provision_notice.read().clone() {
                {
                  let qr_data = notice
                    .url
                    .as_deref()
                    .or(notice.code.as_deref())
                    .and_then(qr_svg_geometry);
                  let open_url = notice.url.clone();
                  rsx! {
                    div { class: "flex flex-col items-center gap-3 rounded-lg border border-primary/35 bg-primary/5 p-4 text-center sm:flex-row sm:text-left",
                      if let Some((view_w, path_d)) = qr_data {
                        div { class: "shrink-0 rounded-lg border border-border bg-white p-2 shadow-xs",
                          svg {
                            width: "168",
                            height: "168",
                            view_box: "0 0 {view_w} {view_w}",
                            "shape-rendering": "crispEdges",
                            rect { x: "0", y: "0", width: "{view_w}", height: "{view_w}", fill: "#ffffff" }
                            path { d: "{path_d}", fill: "#111827" }
                          }
                        }
                      }
                      div { class: "min-w-0 flex-1 space-y-2",
                        div { class: "text-sm font-semibold text-foreground",
                          {locale.pick("请使用手机端扫码完成应用授权", "Scan the QR Code to Authorize Bot Creation")}
                        }
                        p { class: "text-xs text-muted-foreground leading-relaxed", "{notice.message}" }
                        if let Some(code_str) = notice.code.as_deref() {
                          div { class: "inline-flex items-center gap-2 rounded bg-background px-2.5 py-1 border border-border",
                            span { class: "text-[11px] text-muted-foreground",
                              {locale.pick("验证码：", "Verification Code:")}
                            }
                            span { class: "dsh-mono text-sm font-bold tracking-wider text-foreground", "{code_str}" }
                          }
                        }
                        if let Some(url_str) = open_url {
                          div { class: "pt-1",
                            Button {
                              variant: ButtonVariant::Outline,
                              size: ButtonSize::Xs,
                              onclick: move |_| {
                                desktop::open_external_url(&url_str);
                              },
                              {locale.pick("在浏览器打开授权页", "Open Authorization Page")}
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
        }

        // Card 2: Stored IM Bots & Lifecycle Controls
        Card { class: "shadow-none",
          CardHeader { class: "p-4 pb-2 sm:p-5 sm:pb-2",
            div { class: "flex items-center justify-between gap-2",
              CardTitle { class: "text-base",
                if is_en {
                  "Configured IM Bots ({bots.len()})"
                } else {
                  "已配置对话机器人 ({bots.len()})"
                }
              }
              Badge { variant: BadgeVariant::Outline, style: BadgeStyle::Outline, size: BadgeSize::Xs,
                {locale.pick("实时流同步", "Live Stream")}
              }
            }
          }
          CardContent { class: "p-4 pt-2 sm:p-5 sm:pt-2 space-y-3",
            if bots.is_empty() {
              div { class: "rounded-md border border-dashed border-border p-6 text-center text-xs text-muted-foreground",
                {locale.pick(
                  "尚未创建双向 IM 机器人。可在上方通过扫码或应用凭证接入飞书/Lark 或 QQ 官方机器人。",
                  "No two-way IM bots configured yet. Provision a Feishu/Lark or QQ bot above via QR code or app credentials.",
                )}
              }
            } else {
              for bot in bots {
                {
                  let bid = bot.id.clone();
                  let bid_toggle = bot.id.clone();
                  let bid_check = bot.id.clone();
                  let bid_edit_open = bot.id.clone();
                  let bid_edit_save = bot.id.clone();
                  let bid_secret_open = bot.id.clone();
                  let bid_secret_save = bot.id.clone();
                  let bid_rm_ask = bot.id.clone();
                  let bid_rm_ok = bot.id.clone();
                  let bot_for_edit = bot.clone();
                  let (state_variant, state_label) = state_badge_info(&bot.state, locale);
                  let state_err = match &bot.state {
                    ImBotStateView::Failed { error } if !error.is_empty() => Some(error.clone()),
                    _ => None,
                  };
                  let readiness = readiness_map.read().get(&bid).cloned();
                  let is_checking = checking_bot_id.read().as_deref() == Some(bid.as_str());
                  let is_busy = busy_bot_id.read().as_deref() == Some(bid.as_str());
                  let is_editing = editing_bot_id.read().as_deref() == Some(bid.as_str());
                  let is_rotating = rotating_secret_bot_id.read().as_deref() == Some(bid.as_str());
                  let is_confirm_rm = confirm_remove_bot_id.read().as_deref() == Some(bid.as_str());

                  rsx! {
                    div {
                      key: "{bot.id}",
                      class: "rounded-lg border border-border bg-background p-3.5 space-y-2.5",
                      div { class: "flex flex-wrap items-start justify-between gap-2",
                        div { class: "min-w-0 space-y-1",
                          div { class: "flex flex-wrap items-center gap-1.5",
                            span { class: "font-semibold text-sm text-foreground", "{bot.label}" }
                            Badge { variant: BadgeVariant::Secondary, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                              "{platform_label(&bot.platform, locale)}"
                            }
                            Badge { variant: state_variant, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                              "{state_label}"
                            }
                          }
                          div { class: "flex flex-wrap items-center gap-2 text-[11px] text-muted-foreground dsh-mono",
                            span { "AppID: {bot.app_id}" }
                            if let Some(owner) = bot.owner.as_deref() {
                              span { "· Owner: {owner}" }
                            }
                          }
                          div { class: "flex flex-wrap items-center gap-2 text-[11px] text-muted-foreground",
                            span {
                              if is_en {
                                "Users allowlist: {bot.access.users.len()} · Chats allowlist: {bot.access.chats.len()}"
                              } else {
                                "用户白名单：{bot.access.users.len()} · 群聊白名单：{bot.access.chats.len()}"
                              }
                            }
                            if let Some(d) = bot.access.dispatch.as_ref() {
                              span { class: "dsh-mono",
                                "· {d.agent_preset} ({d.provider}/{d.model} @ {d.cwd})"
                              }
                            } else {
                              Badge { variant: BadgeVariant::Warning, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                                {locale.pick("未绑定调度器（消息将被忽略）", "No dispatcher (messages ignored)")}
                              }
                            }
                          }
                        }

                        div { class: "flex flex-wrap items-center gap-1.5 shrink-0",
                          Switch {
                            size: SwitchSize::Sm,
                            checked: bot.enabled,
                            disabled: is_busy,
                            on_checked_change: move |next: bool| {
                              let id = bid_toggle.clone();
                              busy_bot_id.set(Some(id.clone()));
                              spawn(async move {
                                let loc = *state.locale.peek();
                                if let Some(client) = state.client.peek().clone()
                                  && let Err(err) = client
                                    .update_im_bot(
                                      id,
                                      ImBotUpdateRequest {
                                        enabled: Some(next),
                                        ..Default::default()
                                      },
                                    )
                                    .await
                                {
                                  state.notify(BannerKind::Error, format_im_error(&err, loc));
                                }
                                busy_bot_id.set(None);
                              });
                            },
                          }
                          Button {
                            variant: ButtonVariant::Outline,
                            size: ButtonSize::Xs,
                            class: "whitespace-nowrap shrink-0",
                            loading: is_checking,
                            onclick: move |_| {
                              let id = bid_check.clone();
                              checking_bot_id.set(Some(id.clone()));
                              spawn(async move {
                                let loc = *state.locale.peek();
                                if let Some(client) = state.client.peek().clone() {
                                  match client.check_im_bot(id.clone()).await {
                                    Ok(res) => {
                                      readiness_map.write().insert(id, res);
                                    }
                                    Err(err) => {
                                      state.notify(BannerKind::Error, format_im_error(&err, loc));
                                    }
                                  }
                                }
                                checking_bot_id.set(None);
                              });
                            },
                            {locale.pick("就绪体检", "Check Readiness")}
                          }
                          Button {
                            variant: ButtonVariant::Ghost,
                            size: ButtonSize::Xs,
                            class: "whitespace-nowrap shrink-0",
                            onclick: move |_| {
                              if is_editing {
                                editing_bot_id.set(None);
                              } else {
                                edit_label.set(bot_for_edit.label.clone());
                                edit_users.set(bot_for_edit.access.users.join(", "));
                                edit_chats.set(bot_for_edit.access.chats.join(", "));
                                edit_writable.set(bot_for_edit.access.writable);
                                if let Some(d) = bot_for_edit.access.dispatch.as_ref() {
                                  edit_enable_dispatch.set(true);
                                  edit_preset.set(d.agent_preset.clone());
                                  edit_model.set(format!("{}/{}", d.provider, d.model));
                                  edit_cwd.set(d.cwd.clone());
                                } else {
                                  edit_enable_dispatch.set(false);
                                  edit_preset.set(form_preset.peek().clone());
                                  edit_model.set(form_model.peek().clone());
                                  edit_cwd.set(form_cwd.peek().clone());
                                }
                                editing_bot_id.set(Some(bid_edit_open.clone()));
                              }
                            },
                            "{locale.t(CopyKey::CommonEdit)}"
                          }
                          Button {
                            variant: ButtonVariant::Ghost,
                            size: ButtonSize::Xs,
                            class: "whitespace-nowrap shrink-0",
                            onclick: move |_| {
                              if is_rotating {
                                rotating_secret_bot_id.set(None);
                              } else {
                                rotating_secret_input.set(String::new());
                                rotating_secret_bot_id.set(Some(bid_secret_open.clone()));
                              }
                            },
                            {locale.pick("更新密钥", "Rotate Secret")}
                          }
                          if is_confirm_rm {
                            Button {
                              variant: ButtonVariant::Destructive,
                              size: ButtonSize::Xs,
                              class: "whitespace-nowrap shrink-0",
                              loading: is_busy,
                              onclick: move |_| {
                                let id = bid_rm_ok.clone();
                                busy_bot_id.set(Some(id.clone()));
                                spawn(async move {
                                  let loc = *state.locale.peek();
                                  if let Some(client) = state.client.peek().clone() {
                                    match client.remove_im_bot(id).await {
                                      Ok(()) => {
                                        confirm_remove_bot_id.set(None);
                                        state.notify(
                                          BannerKind::Success,
                                          loc.pick("已删除 IM 机器人与密钥", "Removed IM bot and its secret"),
                                        );
                                      }
                                      Err(err) => state.notify(BannerKind::Error, format_im_error(&err, loc)),
                                    }
                                  }
                                  busy_bot_id.set(None);
                                });
                              },
                              {locale.pick("确认删除", "Confirm Remove")}
                            }
                            Button {
                              variant: ButtonVariant::Ghost,
                              size: ButtonSize::Xs,
                              onclick: move |_| confirm_remove_bot_id.set(None),
                              "{locale.t(CopyKey::CommonCancel)}"
                            }
                          } else {
                            Button {
                              variant: ButtonVariant::Ghost,
                              size: ButtonSize::Xs,
                              class: "whitespace-nowrap shrink-0 text-destructive",
                              onclick: move |_| confirm_remove_bot_id.set(Some(bid_rm_ask.clone())),
                              "{locale.t(CopyKey::CommonDelete)}"
                            }
                          }
                        }
                      }

                      if let Some(err_text) = state_err {
                        Alert { variant: AlertVariant::Destructive, style: AlertStyle::Soft, class: "p-2.5",
                          AlertDescription { class: "text-xs dsh-mono break-all", "{err_text}" }
                        }
                      }

                      // Readiness report
                      if let Some(report) = readiness {
                        match report {
                          ImBotReadinessView::Ready => rsx! {
                            div { class: "rounded-md border border-emerald-500/30 bg-emerald-500/10 px-3 py-2 text-xs text-emerald-700 dark:text-emerald-300",
                              {locale.pick("✓ 权限与发布状态体检通过，机器人已就绪。", "✓ Platform permissions & publish check passed. Bot is ready.")}
                            }
                          },
                          ImBotReadinessView::Incomplete { issues } => rsx! {
                            div { class: "rounded-md border border-amber-500/35 bg-amber-500/10 p-3 space-y-2 text-xs",
                              div { class: "font-semibold text-amber-800 dark:text-amber-300",
                                if is_en {
                                  "Readiness check found {issues.len()} issue(s):"
                                } else {
                                  "就绪体检发现 {issues.len()} 项待修复配置："
                                }
                              }
                              for (ii, issue) in issues.iter().enumerate() {
                                {
                                  let fix_url = issue.url.clone();
                                  rsx! {
                                    div { key: "{ii}-{issue.code}", class: "flex flex-wrap items-start justify-between gap-2 rounded bg-background/80 px-2.5 py-1.5",
                                      div { class: "space-y-0.5 min-w-0",
                                        div { class: "font-medium text-foreground",
                                          span { class: "dsh-mono text-[11px] text-muted-foreground mr-1.5", "[{issue.code}]" }
                                          "{issue.message}"
                                        }
                                        if let Some(items) = issue.items.as_ref()
                                          && !items.is_empty()
                                        {
                                          div { class: "dsh-mono text-[11px] text-muted-foreground break-all",
                                            {items.join(", ")}
                                          }
                                        }
                                      }
                                      if let Some(u) = fix_url {
                                        Button {
                                          variant: ButtonVariant::Outline,
                                          size: ButtonSize::Xs,
                                          class: "whitespace-nowrap shrink-0",
                                          onclick: move |_| {
                                            desktop::open_external_url(&u);
                                          },
                                          {locale.pick("前往修复", "Open Fix Page")}
                                        }
                                      }
                                    }
                                  }
                                }
                              }
                            }
                          },
                          ImBotReadinessView::Unknown { error } => rsx! {
                            div { class: "rounded-md border border-border bg-muted/40 px-3 py-2 text-xs text-muted-foreground",
                              if is_en { "Unable to verify readiness: {error}" } else { "无法完成就绪体检：{error}" }
                            }
                          },
                        }
                      }

                      // Inline secret rotation form
                      if is_rotating {
                        div { class: "flex flex-wrap items-center gap-2 rounded-md border border-border bg-muted/30 p-2.5",
                          Input {
                            size: InputSize::Sm,
                            r#type: "password",
                            class: "dsh-mono flex-1 min-w-44",
                            placeholder: locale.pick("输入新的 App Secret（保存后自动重启适配器）...", "Enter new App Secret (restarts adapter)..."),
                            value: rotating_secret_input(),
                            on_value_change: move |v: String| rotating_secret_input.set(v),
                          }
                          Button {
                            variant: ButtonVariant::Primary,
                            size: ButtonSize::Xs,
                            loading: is_busy,
                            disabled: rotating_secret_input.read().trim().is_empty() || is_busy,
                            onclick: move |_| {
                              let id = bid_secret_save.clone();
                              let secret = rotating_secret_input.read().trim().to_string();
                              busy_bot_id.set(Some(id.clone()));
                              spawn(async move {
                                let loc = *state.locale.peek();
                                if let Some(client) = state.client.peek().clone() {
                                  match client.set_im_bot_secret(id, secret).await {
                                    Ok(()) => {
                                      rotating_secret_bot_id.set(None);
                                      rotating_secret_input.set(String::new());
                                      state.notify(
                                        BannerKind::Success,
                                        loc.pick("已更新机器人密钥并重启适配器", "Rotated bot secret and restarted adapter"),
                                      );
                                    }
                                    Err(err) => state.notify(BannerKind::Error, format_im_error(&err, loc)),
                                  }
                                }
                                busy_bot_id.set(None);
                              });
                            },
                            "{locale.t(CopyKey::CommonSave)}"
                          }
                        }
                      }

                      // Inline access & dispatcher editor
                      if is_editing {
                        div { class: "space-y-2.5 rounded-md border border-border bg-muted/25 p-3",
                          div { class: "grid gap-2.5 sm:grid-cols-3",
                            div { class: "space-y-1",
                              Label { r#for: "edit-im-label", {locale.pick("名称", "Label")} }
                              Input {
                                id: "edit-im-label",
                                size: InputSize::Sm,
                                value: edit_label(),
                                on_value_change: move |v: String| edit_label.set(v),
                              }
                            }
                            div { class: "space-y-1",
                              Label { r#for: "edit-im-users", {locale.pick("用户白名单", "Admitted Users")} }
                              Input {
                                id: "edit-im-users",
                                size: InputSize::Sm,
                                class: "dsh-mono",
                                value: edit_users(),
                                on_value_change: move |v: String| edit_users.set(v),
                              }
                            }
                            div { class: "space-y-1",
                              Label { r#for: "edit-im-chats", {locale.pick("群聊白名单", "Admitted Chats")} }
                              Input {
                                id: "edit-im-chats",
                                size: InputSize::Sm,
                                class: "dsh-mono",
                                value: edit_chats(),
                                on_value_change: move |v: String| edit_chats.set(v),
                              }
                            }
                          }
                          div { class: "flex flex-wrap items-center gap-4 text-xs",
                            label { class: "inline-flex items-center gap-2 cursor-pointer",
                              Switch {
                                size: SwitchSize::Sm,
                                checked: edit_writable(),
                                on_checked_change: move |v: bool| edit_writable.set(v),
                              }
                              span { {locale.pick("允许写入白名单群", "Writable to admitted chats")} }
                            }
                            label { class: "inline-flex items-center gap-2 cursor-pointer",
                              Switch {
                                size: SwitchSize::Sm,
                                checked: edit_enable_dispatch(),
                                on_checked_change: move |v: bool| edit_enable_dispatch.set(v),
                              }
                              span { {locale.pick("启用默认 Agent 调度", "Enable Agent dispatcher")} }
                            }
                          }
                          if edit_enable_dispatch() {
                            div { class: "grid gap-2.5 sm:grid-cols-3",
                              Input {
                                size: InputSize::Sm,
                                class: "dsh-mono",
                                placeholder: "standard",
                                value: edit_preset(),
                                on_value_change: move |v: String| edit_preset.set(v),
                              }
                              Input {
                                size: InputSize::Sm,
                                class: "dsh-mono",
                                placeholder: "deepseek/deepseek-chat",
                                value: edit_model(),
                                on_value_change: move |v: String| edit_model.set(v),
                              }
                              Input {
                                size: InputSize::Sm,
                                class: "dsh-mono",
                                placeholder: "/workspaces",
                                value: edit_cwd(),
                                on_value_change: move |v: String| edit_cwd.set(v),
                              }
                            }
                          }
                          div { class: "flex justify-end gap-2",
                            Button {
                              variant: ButtonVariant::Ghost,
                              size: ButtonSize::Xs,
                              onclick: move |_| editing_bot_id.set(None),
                              "{locale.t(CopyKey::CommonCancel)}"
                            }
                            Button {
                              variant: ButtonVariant::Primary,
                              size: ButtonSize::Xs,
                              loading: is_busy,
                              onclick: move |_| {
                                let id = bid_edit_save.clone();
                                let patch = ImBotUpdateRequest {
                                  label: Some(edit_label.read().trim().to_string()),
                                  options: None,
                                  enabled: None,
                                  access: Some(build_access_view(
                                    &edit_users.read(),
                                    &edit_chats.read(),
                                    *edit_writable.peek(),
                                    *edit_enable_dispatch.peek(),
                                    &edit_preset.read(),
                                    &edit_model.read(),
                                    &edit_cwd.read(),
                                  )),
                                };
                                busy_bot_id.set(Some(id.clone()));
                                spawn(async move {
                                  let loc = *state.locale.peek();
                                  if let Some(client) = state.client.peek().clone() {
                                    match client.update_im_bot(id, patch).await {
                                      Ok(_) => {
                                        editing_bot_id.set(None);
                                        state.notify(
                                          BannerKind::Success,
                                          loc.pick("已保存机器人配置", "Saved IM bot settings"),
                                        );
                                      }
                                      Err(err) => state.notify(BannerKind::Error, format_im_error(&err, loc)),
                                    }
                                  }
                                  busy_bot_id.set(None);
                                });
                              },
                              "{locale.t(CopyKey::CommonSave)}"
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
        }
      }
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn generates_pure_rust_svg_qr_geometry_and_parses_allowlists() {
    let (width, path) = qr_svg_geometry("https://open.feishu.cn/qr/demo").expect("valid QR");
    assert!(width >= 25);
    assert!(path.starts_with('M'));
    assert!(path.contains("h1v1h-1z"));
    assert!(qr_svg_geometry("   ").is_none());

    assert_eq!(
      parse_allowlist_input("ou_1, ou_2\nou_1;  ou_3 "),
      vec!["ou_1", "ou_2", "ou_3"]
    );
  }
}
