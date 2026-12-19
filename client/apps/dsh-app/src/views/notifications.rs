//! Server-side Webhook (Feishu / Telegram / Bark / Generic HMAC) and Browser Web Push
//! (RFC 8291 / VAPID) notification configuration panel mounted inside `SettingsView`.

use dioxus::prelude::*;
use dioxus_shadcn::{
  Alert, AlertDescription, AlertStyle, AlertVariant, Badge, BadgeSize, BadgeStyle, BadgeVariant,
  Button, ButtonSize, ButtonVariant, Card, CardContent, CardDescription, CardHeader, CardTitle,
  InputSize, Label, NativeSelect, NativeSelectOption, NativeSelectSize, Separator, Switch,
  SwitchSize,
};
use crate::ime_input::Input;
use dsh_client_rs::{
  NotificationConfigUpdate, NotificationDeliveryOutcome, NotificationEventsConfig,
  NotificationsStateResponse, WebPushUnsubscribeRequest, WebhookChannelInput, WebhookChannelView,
};

use crate::i18n::Locale;
use crate::state::{AppState, BannerKind};
use crate::views::im_bots::{ImBotsPanel, ImBotsSeed};
use crate::web_push;

fn kind_label(kind: &str, locale: Locale) -> &'static str {
  match (kind, locale) {
    ("feishu", Locale::EnUs) => "Feishu / Lark Bot",
    ("feishu", Locale::ZhCn) => "飞书机器人",
    ("telegram", Locale::EnUs) => "Telegram Bot",
    ("telegram", Locale::ZhCn) => "Telegram 机器人",
    ("bark", Locale::EnUs) => "Bark (iOS)",
    ("bark", Locale::ZhCn) => "Bark (iOS 推送)",
    (_, Locale::EnUs) => "Generic Webhook (HMAC)",
    (_, Locale::ZhCn) => "通用 Webhook (HMAC)",
  }
}

fn to_webhook_input(view: &WebhookChannelView) -> WebhookChannelInput {
  WebhookChannelInput {
    id: view.id.clone(),
    name: view.name.clone(),
    kind: view.kind.clone(),
    enabled: view.enabled,
    url: view.url.clone(),
    chat_id: view.chat_id.clone(),
    secret: String::new(),
    clear_secret: false,
  }
}

/// Unified "Messages & Bots" tab inside `SettingsView`:
/// - Outbound event notifications (Webhooks + Web Push)
/// - Two-way IM Bots (`imConnector/*`: Feishu/Lark & QQ QR provisioning + CRUD)
#[component]
pub fn NotificationsTab(
  #[props(default)] initial_data: Option<NotificationsStateResponse>,
  #[props(default)] initial_subtab: Option<String>,
  #[props(default)] initial_im_seed: Option<ImBotsSeed>,
) -> Element {
  let state = use_context::<AppState>();
  let locale = (state.locale)();
  let is_en = locale == Locale::EnUs;

  let mut active_subtab = use_signal(move || {
    initial_subtab.unwrap_or_else(|| "push".to_string())
  });
  let mut loading = use_signal(|| false);
  let mut saving = use_signal(|| false);
  let mut testing = use_signal(|| false);
  let mut push_busy = use_signal(|| false);
  let init_min_turn = initial_data
    .as_ref()
    .map(|d| d.config.min_turn_seconds.to_string())
    .unwrap_or_else(|| "8".to_string());
  let mut remote = use_signal(|| initial_data);
  let mut error_msg = use_signal(|| Option::<String>::None);
  let mut last_outcomes = use_signal(Vec::<NotificationDeliveryOutcome>::new);

  // Add-webhook draft fields
  let mut new_name = use_signal(String::new);
  let mut new_kind = use_signal(|| "feishu".to_string());
  let mut new_url = use_signal(String::new);
  let mut new_chat_id = use_signal(String::new);
  let mut new_secret = use_signal(String::new);
  let mut push_device_label = use_signal(|| "My Browser PWA".to_string());
  let mut min_turn_input = use_signal(|| init_min_turn);

  let mut load_state = move || {
    loading.set(true);
    error_msg.set(None);
    spawn(async move {
      let Some(client) = state.client.peek().clone() else {
        loading.set(false);
        return;
      };
      match client.notifications_config().await {
        Ok(data) => {
          min_turn_input.set(data.config.min_turn_seconds.to_string());
          remote.set(Some(data));
        }
        Err(err) => {
          let loc = *state.locale.peek();
          let msg = if loc == Locale::EnUs {
            format!("Failed to load notification settings: {err}")
          } else {
            format!("读取通知配置失败：{err}")
          };
          error_msg.set(Some(msg));
        }
      }
      loading.set(false);
    });
  };

  let conn_seq = (state.connection_seq)();
  use_effect(use_reactive(&conn_seq, move |_| {
    load_state();
  }));

  let mut save_update = move |update: NotificationConfigUpdate, success_zh: &'static str, success_en: &'static str| {
    saving.set(true);
    error_msg.set(None);
    spawn(async move {
      let Some(client) = state.client.peek().clone() else {
        saving.set(false);
        return;
      };
      let loc = *state.locale.peek();
      match client.update_notifications_config(update).await {
        Ok(updated) => {
          min_turn_input.set(updated.config.min_turn_seconds.to_string());
          remote.set(Some(updated));
          state.notify(BannerKind::Success, loc.pick(success_zh, success_en));
        }
        Err(err) => {
          let msg = if loc == Locale::EnUs {
            format!("Failed to save notification settings: {err}")
          } else {
            format!("保存通知配置失败：{err}")
          };
          error_msg.set(Some(msg));
        }
      }
      saving.set(false);
    });
  };

  let current_opt = remote.read().clone();

  rsx! {
    div { class: "space-y-4",
      // Unified sub-navigation: Outbound Notifications (Webhook/Push) vs Two-Way IM Bots
      div { class: "flex flex-wrap items-center justify-between gap-2 rounded-lg border border-border bg-muted/30 px-3 py-2",
        div { class: "inline-flex flex-wrap items-center gap-1 rounded-md border border-border bg-background p-0.5",
          Button {
            variant: if active_subtab() == "push" { ButtonVariant::Primary } else { ButtonVariant::Ghost },
            size: ButtonSize::Xs,
            class: "whitespace-nowrap shrink-0",
            onclick: move |_| active_subtab.set("push".to_string()),
            {locale.pick("单向事件通知 (Webhook / Push)", "Outbound Notifications (Webhook / Push)")}
          }
          Button {
            variant: if active_subtab() == "bots" { ButtonVariant::Primary } else { ButtonVariant::Ghost },
            size: ButtonSize::Xs,
            class: "whitespace-nowrap shrink-0",
            onclick: move |_| active_subtab.set("bots".to_string()),
            {locale.pick("双向对话机器人 (飞书 / QQ)", "Two-Way IM Bots (Feishu / QQ)")}
          }
        }
        span { class: "text-[11px] text-muted-foreground",
          if active_subtab() == "bots" {
            {locale.pick("由服务端 imConnector/* 统一托管密钥与长连接", "Managed by server imConnector/* (secrets stay on Host)")}
          } else {
            {locale.pick("由服务端 notification-relay 负责单向事件推送", "Outbound event relay via server notification-relay")}
          }
        }
      }

      if active_subtab() == "bots" {
        ImBotsPanel {
          initial_seed: initial_im_seed,
        }
      } else {
      if let Some(err) = error_msg.read().clone() {
        Alert { variant: AlertVariant::Destructive, style: AlertStyle::Soft, class: "p-3",
          AlertDescription { class: "text-xs break-all", "{err}" }
        }
      }

      if let Some(data) = current_opt {
        {
          let cfg = data.config.clone();
          let push_info = data.web_push.clone();
          let cfg_toggle_enabled = cfg.clone();
          let cfg_ev_approval = cfg.clone();
          let cfg_ev_questions = cfg.clone();
          let cfg_ev_turn = cfg.clone();
          let cfg_ev_sched = cfg.clone();
          let cfg_min_turn = cfg.clone();
          let cfg_add_hook = cfg.clone();
          let vapid_pub_for_sub = push_info.public_key.clone();

          rsx! {
            // Card 1: Master switches & Event Triggers
            Card { class: "shadow-none",
              CardHeader { class: "p-4 pb-2 sm:p-5 sm:pb-2",
                div { class: "flex flex-wrap items-center justify-between gap-2",
                  div { class: "space-y-0.5",
                    CardTitle { class: "text-base",
                      {locale.pick("后台事件通知开关", "Background Notification Triggers")}
                    }
                    CardDescription { class: "text-xs",
                      {locale.pick(
                        "服务端在工具审批、Agent 提问、长回合与定时任务完成时，自动通过 Webhook 与浏览器 Web Push 推送脱敏摘要。",
                        "Server relays redacted summaries for approvals, questions, long turns, and schedules over Webhooks and Web Push.",
                      )}
                    }
                  }
                  div { class: "flex items-center gap-2 shrink-0",
                    Button {
                      variant: ButtonVariant::Outline,
                      size: ButtonSize::Xs,
                      loading: testing(),
                      onclick: move |_| {
                        testing.set(true);
                        error_msg.set(None);
                        spawn(async move {
                          if let Some(client) = state.client.peek().clone() {
                            let loc = *state.locale.peek();
                            match client.test_notifications(None, true).await {
                              Ok(res) => {
                                let mut all = res.webhooks;
                                all.extend(res.web_push);
                                let ok_cnt = all.iter().filter(|o| o.ok).count();
                                let total = all.len();
                                last_outcomes.set(all);
                                let msg = if loc == Locale::EnUs {
                                  format!("Test notification sent ({ok_cnt}/{total} succeeded)")
                                } else {
                                  format!("已发送测试推送（成功 {ok_cnt}/{total}）")
                                };
                                state.notify(BannerKind::Info, msg);
                              }
                              Err(err) => {
                                error_msg.set(Some(err.to_string()));
                              }
                            }
                          }
                          testing.set(false);
                        });
                      },
                      {locale.pick("发送全部测试推送", "Send Test to All")}
                    }
                    Switch {
                      size: SwitchSize::Sm,
                      checked: cfg.enabled,
                      on_checked_change: move |next: bool| {
                        save_update(
                          NotificationConfigUpdate {
                            enabled: next,
                            min_turn_seconds: cfg_toggle_enabled.min_turn_seconds,
                            events: cfg_toggle_enabled.events.clone(),
                            webhooks: cfg_toggle_enabled.webhooks.iter().map(to_webhook_input).collect(),
                          },
                          "已更新通知总开关",
                          "Updated master notification toggle",
                        );
                      },
                    }
                  }
                }
              }
              CardContent { class: "p-4 pt-2 sm:p-5 sm:pt-2 space-y-3",
                div { class: "grid gap-2.5 sm:grid-cols-2 lg:grid-cols-4",
                  div { class: "flex items-center justify-between rounded-md border border-border bg-muted/25 px-3 py-2",
                    span { class: "text-xs font-medium text-foreground",
                      {locale.pick("工具执行审批", "Tool Approvals")}
                    }
                    Switch {
                      size: SwitchSize::Sm,
                      checked: cfg.events.approval,
                      on_checked_change: move |next: bool| {
                        let mut events = cfg_ev_approval.events.clone();
                        events.approval = next;
                        save_update(
                          NotificationConfigUpdate {
                            enabled: cfg_ev_approval.enabled,
                            min_turn_seconds: cfg_ev_approval.min_turn_seconds,
                            events,
                            webhooks: cfg_ev_approval.webhooks.iter().map(to_webhook_input).collect(),
                          },
                          "已更新事件通知配置",
                          "Updated notification event rules",
                        );
                      },
                    }
                  }
                  div { class: "flex items-center justify-between rounded-md border border-border bg-muted/25 px-3 py-2",
                    span { class: "text-xs font-medium text-foreground",
                      {locale.pick("Agent 交互提问", "Agent Questions")}
                    }
                    Switch {
                      size: SwitchSize::Sm,
                      checked: cfg.events.questions,
                      on_checked_change: move |next: bool| {
                        let mut events = cfg_ev_questions.events.clone();
                        events.questions = next;
                        save_update(
                          NotificationConfigUpdate {
                            enabled: cfg_ev_questions.enabled,
                            min_turn_seconds: cfg_ev_questions.min_turn_seconds,
                            events,
                            webhooks: cfg_ev_questions.webhooks.iter().map(to_webhook_input).collect(),
                          },
                          "已更新事件通知配置",
                          "Updated notification event rules",
                        );
                      },
                    }
                  }
                  div { class: "flex items-center justify-between rounded-md border border-border bg-muted/25 px-3 py-2",
                    span { class: "text-xs font-medium text-foreground",
                      {locale.pick("长回合任务完成", "Long Turn Done")}
                    }
                    Switch {
                      size: SwitchSize::Sm,
                      checked: cfg.events.long_turn,
                      on_checked_change: move |next: bool| {
                        let mut events = cfg_ev_turn.events.clone();
                        events.long_turn = next;
                        save_update(
                          NotificationConfigUpdate {
                            enabled: cfg_ev_turn.enabled,
                            min_turn_seconds: cfg_ev_turn.min_turn_seconds,
                            events,
                            webhooks: cfg_ev_turn.webhooks.iter().map(to_webhook_input).collect(),
                          },
                          "已更新事件通知配置",
                          "Updated notification event rules",
                        );
                      },
                    }
                  }
                  div { class: "flex items-center justify-between rounded-md border border-border bg-muted/25 px-3 py-2",
                    span { class: "text-xs font-medium text-foreground",
                      {locale.pick("定时任务结果", "Schedule Updates")}
                    }
                    Switch {
                      size: SwitchSize::Sm,
                      checked: cfg.events.schedule,
                      on_checked_change: move |next: bool| {
                        let mut events = cfg_ev_sched.events.clone();
                        events.schedule = next;
                        save_update(
                          NotificationConfigUpdate {
                            enabled: cfg_ev_sched.enabled,
                            min_turn_seconds: cfg_ev_sched.min_turn_seconds,
                            events,
                            webhooks: cfg_ev_sched.webhooks.iter().map(to_webhook_input).collect(),
                          },
                          "已更新事件通知配置",
                          "Updated notification event rules",
                        );
                      },
                    }
                  }
                }

                div { class: "flex flex-wrap items-center gap-2 pt-1",
                  Label { class: "text-xs text-muted-foreground",
                    {locale.pick("长回合通知阈值（秒）：", "Long-turn threshold (sec):")}
                  }
                  div { class: "w-24",
                    Input {
                      size: InputSize::Sm,
                      class: "dsh-mono",
                      value: min_turn_input(),
                      on_value_change: move |v: String| min_turn_input.set(v),
                    }
                  }
                  Button {
                    variant: ButtonVariant::Outline,
                    size: ButtonSize::Xs,
                    loading: saving(),
                    onclick: move |_| {
                      let parsed = min_turn_input.read().trim().parse::<u32>().unwrap_or(8).min(3600);
                      save_update(
                        NotificationConfigUpdate {
                          enabled: cfg_min_turn.enabled,
                          min_turn_seconds: parsed,
                          events: cfg_min_turn.events.clone(),
                          webhooks: cfg_min_turn.webhooks.iter().map(to_webhook_input).collect(),
                        },
                        "已保存长回合阈值",
                        "Saved long-turn threshold",
                      );
                    },
                    {locale.pick("保存阈值", "Save Threshold")}
                  }
                }
              }
            }

            // Card 2: Multi-channel Webhooks (Feishu / Telegram / Bark / Generic HMAC)
            Card { class: "shadow-none",
              CardHeader { class: "p-4 pb-2 sm:p-5 sm:pb-2",
                CardTitle { class: "text-base",
                  if is_en {
                    "Webhook Channels ({cfg.webhooks.len()})"
                  } else {
                    "Webhook 推送通道 ({cfg.webhooks.len()})"
                  }
                }
                CardDescription { class: "text-xs",
                  {locale.pick(
                    "支持飞书自定义机器人（可选加签）、Telegram Bot API、iOS Bark 与通用 HMAC-SHA256 Webhook；密钥只写不回显，仅允许公网 HTTPS。",
                    "Supports Feishu/Lark bots, Telegram Bot API, iOS Bark, and generic HMAC-SHA256 HTTPS webhooks. Secrets are write-only.",
                  )}
                }
              }
              CardContent { class: "p-4 pt-2 sm:p-5 sm:pt-2 space-y-4",
                if !cfg.webhooks.is_empty() {
                  div { class: "space-y-2",
                    for wh in cfg.webhooks.iter() {
                      {
                        let wh_id_toggle = wh.id.clone();
                        let wh_id_test = wh.id.clone();
                        let wh_id_del = wh.id.clone();
                        let cfg_for_toggle = cfg.clone();
                        let cfg_for_del = cfg.clone();
                        rsx! {
                          div {
                            key: "{wh.id}",
                            class: "flex flex-col gap-2 rounded-md border border-border bg-card p-3 sm:flex-row sm:items-center sm:justify-between",
                            div { class: "min-w-0 space-y-1",
                              div { class: "flex flex-wrap items-center gap-1.5",
                                span { class: "text-sm font-medium text-foreground", "{wh.name}" }
                                Badge { variant: BadgeVariant::Secondary, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                                  "{kind_label(&wh.kind, locale)}"
                                }
                                if wh.secret_set {
                                  Badge { variant: BadgeVariant::Success, style: BadgeStyle::Outline, size: BadgeSize::Xs,
                                    {locale.pick("已配置密钥", "Secret set")}
                                  }
                                }
                              }
                              div { class: "truncate text-xs text-muted-foreground dsh-mono", "{wh.url}" }
                              if !wh.chat_id.is_empty() {
                                div { class: "text-[11px] text-muted-foreground dsh-mono", "chat_id: {wh.chat_id}" }
                              }
                            }
                            div { class: "flex shrink-0 items-center gap-1.5",
                              Switch {
                                size: SwitchSize::Sm,
                                checked: wh.enabled,
                                on_checked_change: move |next: bool| {
                                  let webhooks = cfg_for_toggle
                                    .webhooks
                                    .iter()
                                    .map(|item| {
                                      let mut inp = to_webhook_input(item);
                                      if inp.id == wh_id_toggle {
                                        inp.enabled = next;
                                      }
                                      inp
                                    })
                                    .collect();
                                  save_update(
                                    NotificationConfigUpdate {
                                      enabled: cfg_for_toggle.enabled,
                                      min_turn_seconds: cfg_for_toggle.min_turn_seconds,
                                      events: cfg_for_toggle.events.clone(),
                                      webhooks,
                                    },
                                    "已切换 Webhook 状态",
                                    "Updated webhook state",
                                  );
                                },
                              }
                              Button {
                                variant: ButtonVariant::Outline,
                                size: ButtonSize::Xs,
                                loading: testing(),
                                onclick: move |_| {
                                  let wid = wh_id_test.clone();
                                  testing.set(true);
                                  spawn(async move {
                                    if let Some(client) = state.client.peek().clone() {
                                      let loc = *state.locale.peek();
                                      match client.test_notifications(Some(wid), false).await {
                                        Ok(res) => {
                                          let ok = res.webhooks.first().is_some_and(|r| r.ok);
                                          last_outcomes.set(res.webhooks);
                                          state.notify(
                                            if ok { BannerKind::Success } else { BannerKind::Error },
                                            if ok {
                                              loc.pick("测试 Webhook 发送成功", "Test webhook delivered")
                                            } else {
                                              loc.pick("测试 Webhook 发送失败，请检查下方详情", "Test webhook failed; check details below")
                                            },
                                          );
                                        }
                                        Err(err) => error_msg.set(Some(err.to_string())),
                                      }
                                    }
                                    testing.set(false);
                                  });
                                },
                                {locale.pick("测试", "Test")}
                              }
                              Button {
                                variant: ButtonVariant::Ghost,
                                size: ButtonSize::Xs,
                                class: "text-destructive hover:text-destructive",
                                onclick: move |_| {
                                  let webhooks = cfg_for_del
                                    .webhooks
                                    .iter()
                                    .filter(|item| item.id != wh_id_del)
                                    .map(to_webhook_input)
                                    .collect();
                                  save_update(
                                    NotificationConfigUpdate {
                                      enabled: cfg_for_del.enabled,
                                      min_turn_seconds: cfg_for_del.min_turn_seconds,
                                      events: cfg_for_del.events.clone(),
                                      webhooks,
                                    },
                                    "已删除 Webhook 通道",
                                    "Removed webhook channel",
                                  );
                                },
                                {locale.pick("删除", "Delete")}
                              }
                            }
                          }
                        }
                      }
                    }
                  }
                }

                Separator {}

                // Add new webhook form
                div { class: "space-y-3",
                  div { class: "text-xs font-semibold text-foreground",
                    {locale.pick("新增 Webhook 通道", "Add Webhook Channel")}
                  }
                  div { class: "grid gap-2.5 sm:grid-cols-2",
                    div { class: "space-y-1",
                      Label { class: "text-xs", {locale.pick("通道类型", "Channel Type")} }
                      NativeSelect {
                        size: NativeSelectSize::Sm,
                        value: new_kind(),
                        on_value_change: move |v: String| new_kind.set(v),
                        NativeSelectOption { value: "feishu", {kind_label("feishu", locale)} }
                        NativeSelectOption { value: "telegram", {kind_label("telegram", locale)} }
                        NativeSelectOption { value: "bark", {kind_label("bark", locale)} }
                        NativeSelectOption { value: "generic", {kind_label("generic", locale)} }
                      }
                    }
                    div { class: "space-y-1",
                      Label { class: "text-xs", {locale.pick("显示名称", "Display Name")} }
                      Input {
                        size: InputSize::Sm,
                        placeholder: locale.pick("例如：我的飞书告警群", "e.g. Ops Feishu Bot"),
                        value: new_name(),
                        on_value_change: move |v: String| new_name.set(v),
                      }
                    }
                  }
                  div { class: "grid gap-2.5 sm:grid-cols-2",
                    div { class: "space-y-1",
                      Label { class: "text-xs",
                        if new_kind() == "telegram" {
                          {locale.pick("Telegram API 地址（默认官方）", "Telegram API Base (optional)")}
                        } else {
                          {locale.pick("HTTPS Webhook 地址", "HTTPS Webhook URL")}
                        }
                      }
                      Input {
                        size: InputSize::Sm,
                        class: "dsh-mono",
                        placeholder: match new_kind().as_str() {
                          "feishu" => "https://open.feishu.cn/open-apis/bot/v2/hook/...",
                          "telegram" => "https://api.telegram.org",
                          "bark" => "https://api.day.app/<device_key>",
                          _ => "https://hooks.example.com/dsh",
                        },
                        value: new_url(),
                        on_value_change: move |v: String| new_url.set(v),
                      }
                    }
                    div { class: "space-y-1",
                      Label { class: "text-xs",
                        if new_kind() == "telegram" {
                          {locale.pick("Bot Token（只写加密保存）", "Bot Token (write-only)")}
                        } else {
                          {locale.pick("签名密钥（可选，只写）", "Signing Secret (optional)")}
                        }
                      }
                      Input {
                        size: InputSize::Sm,
                        class: "dsh-mono",
                        r#type: "password",
                        placeholder: locale.pick("留空则不签名", "Leave blank if unused"),
                        value: new_secret(),
                        on_value_change: move |v: String| new_secret.set(v),
                      }
                    }
                  }
                  if new_kind() == "telegram" {
                    div { class: "space-y-1 sm:max-w-xs",
                      Label { class: "text-xs", "Telegram Chat ID" }
                      Input {
                        size: InputSize::Sm,
                        class: "dsh-mono",
                        placeholder: "e.g. 123456789",
                        value: new_chat_id(),
                        on_value_change: move |v: String| new_chat_id.set(v),
                      }
                    }
                  }
                  div { class: "flex justify-end",
                    Button {
                      variant: ButtonVariant::Primary,
                      size: ButtonSize::Sm,
                      loading: saving(),
                      onclick: move |_| {
                        let mut webhooks: Vec<WebhookChannelInput> =
                          cfg_add_hook.webhooks.iter().map(to_webhook_input).collect();
                        let kind = new_kind.read().clone();
                        let name = new_name.read().trim().to_string();
                        let url = new_url.read().trim().to_string();
                        let secret = new_secret.read().trim().to_string();
                        let chat_id = new_chat_id.read().trim().to_string();
                        webhooks.push(WebhookChannelInput {
                          id: format!("wh-{}", webhooks.len() + 1),
                          name,
                          kind,
                          enabled: true,
                          url,
                          chat_id,
                          secret,
                          clear_secret: false,
                        });
                        new_name.set(String::new());
                        new_url.set(String::new());
                        new_secret.set(String::new());
                        new_chat_id.set(String::new());
                        save_update(
                          NotificationConfigUpdate {
                            enabled: cfg_add_hook.enabled,
                            min_turn_seconds: cfg_add_hook.min_turn_seconds,
                            events: cfg_add_hook.events.clone(),
                            webhooks,
                          },
                          "已添加 Webhook 通道",
                          "Added webhook channel",
                        );
                      },
                      {locale.pick("+ 添加 Webhook", "+ Add Webhook")}
                    }
                  }
                }
              }
            }

            // Card 3: Browser Web Push (RFC 8291 / VAPID)
            Card { class: "shadow-none",
              CardHeader { class: "p-4 pb-2 sm:p-5 sm:pb-2",
                div { class: "flex flex-wrap items-center justify-between gap-2",
                  div { class: "space-y-0.5",
                    CardTitle { class: "text-base",
                      if is_en {
                        "Browser Web Push ({push_info.subscriptions.len()})"
                      } else {
                        "浏览器 Web Push 推送 ({push_info.subscriptions.len()})"
                      }
                    }
                    CardDescription { class: "text-xs",
                      {locale.pick(
                        "支持 iOS 16.4+ 主屏 PWA 与桌面/Android 浏览器关闭页面后接收系统通知（纯 RFC 8291 端到端加密）。",
                        "Deliver OS notifications to installed iOS 16.4+ Home Screen PWAs and desktop/Android browsers even when closed.",
                      )}
                    }
                  }
                  if !push_info.subscriptions.is_empty() {
                    Button {
                      variant: ButtonVariant::Outline,
                      size: ButtonSize::Xs,
                      loading: push_busy(),
                      onclick: move |_| {
                        push_busy.set(true);
                        spawn(async move {
                          if let Some(client) = state.client.peek().clone() {
                            let loc = *state.locale.peek();
                            match client.test_web_push(None).await {
                              Ok(res) => {
                                let ok_cnt = res.results.iter().filter(|r| r.ok).count();
                                let total = res.results.len();
                                last_outcomes.set(res.results);
                                let msg = if loc == Locale::EnUs {
                                  format!("Web Push test finished ({ok_cnt}/{total} delivered)")
                                } else {
                                  format!("Web Push 测试推送完成（成功 {ok_cnt}/{total}）")
                                };
                                state.notify(BannerKind::Info, msg);
                              }
                              Err(err) => error_msg.set(Some(err.to_string())),
                            }
                          }
                          push_busy.set(false);
                        });
                      },
                      {locale.pick("测试浏览器推送", "Test Web Push")}
                    }
                  }
                }
              }
              CardContent { class: "p-4 pt-2 sm:p-5 sm:pt-2 space-y-3",
                div { class: "rounded-md border border-border bg-muted/25 px-3 py-2 text-[11px] text-muted-foreground dsh-mono break-all",
                  "VAPID Public Key: {push_info.public_key}"
                }

                if web_push::is_browser_push_target() {
                  div { class: "flex flex-col gap-2 sm:flex-row sm:items-center",
                    Input {
                      size: InputSize::Sm,
                      class: "sm:max-w-xs",
                      placeholder: locale.pick("设备备注（如 iPhone PWA）", "Device label (e.g. iPhone PWA)"),
                      value: push_device_label(),
                      on_value_change: move |v: String| push_device_label.set(v),
                    }
                    Button {
                      variant: ButtonVariant::Primary,
                      size: ButtonSize::Sm,
                      loading: push_busy(),
                      onclick: move |_| {
                        let key = vapid_pub_for_sub.clone();
                        let label = push_device_label.read().trim().to_string();
                        push_busy.set(true);
                        error_msg.set(None);
                        spawn(async move {
                          let loc = *state.locale.peek();
                          match web_push::subscribe_browser_push(&key, label).await {
                            Ok(req) => {
                              if let Some(client) = state.client.peek().clone() {
                                match client.subscribe_web_push(req).await {
                                  Ok(resp) => {
                                    if let Some(r) = remote.write().as_mut() {
                                      r.web_push.subscriptions = resp.subscriptions;
                                    }
                                    state.notify(
                                      BannerKind::Success,
                                      loc.pick("已开启当前浏览器后台推送", "Enabled Web Push for this browser"),
                                    );
                                  }
                                  Err(err) => error_msg.set(Some(err.to_string())),
                                }
                              }
                            }
                            Err(err) => error_msg.set(Some(err)),
                          }
                          push_busy.set(false);
                        });
                      },
                      {locale.pick("开启本机 Web Push", "Enable Browser Push")}
                    }
                    Button {
                      variant: ButtonVariant::Outline,
                      size: ButtonSize::Sm,
                      loading: push_busy(),
                      onclick: move |_| {
                        push_busy.set(true);
                        spawn(async move {
                          let loc = *state.locale.peek();
                          if let Ok(Some(ep)) = web_push::unsubscribe_browser_push().await
                            && let Some(client) = state.client.peek().clone()
                            && let Ok(resp) = client
                              .unsubscribe_web_push(WebPushUnsubscribeRequest {
                                id: None,
                                endpoint: Some(ep),
                              })
                              .await
                          {
                            if let Some(r) = remote.write().as_mut() {
                              r.web_push.subscriptions = resp.subscriptions;
                            }
                            state.notify(
                              BannerKind::Info,
                              loc.pick("已取消当前浏览器推送订阅", "Disabled Web Push for this browser"),
                            );
                          }
                          push_busy.set(false);
                        });
                      },
                      {locale.pick("关闭本机订阅", "Disable Local Push")}
                    }
                  }
                } else {
                  div { class: "rounded-md border border-dashed border-border px-3 py-2 text-xs text-muted-foreground",
                    {locale.pick(
                      "提示：macOS 桌面端使用原生系统通知（可在「服务器」页开启）。如需手机或浏览器后台推送，请在主屏 PWA 或浏览器打开你的 DSH Server HTTPS 站点进入本页一键订阅。",
                      "Tip: macOS Desktop uses native OS notifications (see Servers page). Open your DSH Server HTTPS URL in a mobile PWA or browser to subscribe this page to Web Push.",
                    )}
                  }
                }

                if !push_info.subscriptions.is_empty() {
                  div { class: "space-y-1.5",
                    for sub in push_info.subscriptions.iter() {
                      {
                        let sub_id_del = sub.id.clone();
                        rsx! {
                          div {
                            key: "{sub.id}",
                            class: "flex flex-wrap items-center justify-between gap-2 rounded-md border border-border bg-card px-3 py-2 text-xs",
                            div { class: "min-w-0 space-y-0.5",
                              div { class: "font-medium text-foreground", "{sub.label}" }
                              div { class: "text-[11px] text-muted-foreground dsh-mono", "{sub.endpoint_host}" }
                              if let Some(err) = &sub.last_error {
                                div { class: "text-[11px] text-destructive", "{err}" }
                              }
                            }
                            Button {
                              variant: ButtonVariant::Ghost,
                              size: ButtonSize::Xs,
                              class: "text-destructive hover:text-destructive",
                              onclick: move |_| {
                                let id = sub_id_del.clone();
                                push_busy.set(true);
                                spawn(async move {
                                  if let Some(client) = state.client.peek().clone()
                                    && let Ok(resp) = client
                                      .unsubscribe_web_push(WebPushUnsubscribeRequest {
                                        id: Some(id),
                                        endpoint: None,
                                      })
                                      .await
                                    && let Some(r) = remote.write().as_mut()
                                  {
                                    r.web_push.subscriptions = resp.subscriptions;
                                  }
                                  push_busy.set(false);
                                });
                              },
                              {locale.pick("移除", "Remove")}
                            }
                          }
                        }
                      }
                    }
                  }
                }
              }
            }

            if !last_outcomes.read().is_empty() {
              Card { class: "shadow-none",
                CardHeader { class: "p-4 pb-2",
                  CardTitle { class: "text-sm",
                    {locale.pick("最近一次测试投递结果", "Latest Test Delivery Results")}
                  }
                }
                CardContent { class: "p-4 pt-1 space-y-1.5",
                  for outcome in last_outcomes.read().iter() {
                    div {
                      key: "{outcome.id}",
                      class: "flex flex-wrap items-center justify-between gap-2 rounded border border-border px-2.5 py-1.5 text-xs",
                      div { class: "flex items-center gap-2",
                        Badge {
                          variant: if outcome.ok { BadgeVariant::Success } else { BadgeVariant::Destructive },
                          style: BadgeStyle::Soft,
                          size: BadgeSize::Xs,
                          if outcome.ok { "OK" } else { "ERR" }
                        }
                        span { class: "font-medium",
                          "{outcome.name.as_deref().or(outcome.label.as_deref()).unwrap_or(&outcome.id)}"
                        }
                      }
                      span { class: "text-[11px] text-muted-foreground dsh-mono",
                        if let Some(err) = &outcome.error {
                          "{err}"
                        } else {
                          "HTTP {outcome.status}"
                        }
                      }
                    }
                  }
                }
              }
            }
          }
        }
      } else {
        div { class: "rounded-md border border-dashed border-border p-6 text-center text-xs text-muted-foreground",
          if loading() {
            {locale.pick("正在加载服务端通知与 Web Push 配置...", "Loading server notification & Web Push configuration...")}
          } else {
            {locale.pick("暂未获取到通知配置（请确保服务端已部署 notification-relay 插件）", "Notification settings unavailable (ensure server includes notification-relay plugin)")}
          }
        }
      }
      }
    }
  }
}

/// Pure helper used by SSR tests to assert notifications config defaults.
pub fn default_events_config() -> NotificationEventsConfig {
  NotificationEventsConfig {
    approval: true,
    questions: true,
    long_turn: true,
    schedule: true,
  }
}
