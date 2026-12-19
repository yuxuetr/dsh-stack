//! Scheduled Automation Center (`schedule/{catalog,list,view,create,edit,run,history,deleteInactive,deliveryLimits}`).

use dioxus::prelude::*;
use dioxus_shadcn::{
  Alert, AlertDescription, AlertStyle, AlertVariant, Badge, BadgeSize, BadgeStyle, BadgeVariant,
  Button, ButtonSize, ButtonVariant, Card, CardContent, Dialog, DialogClose, DialogContent,
  DialogDescription, DialogOverlay, DialogTitle, Empty, EmptyActions, EmptyDescription,
  EmptyHeader, EmptyTitle, InputSize, Label, NativeSelect, NativeSelectOption,
  NativeSelectSize, Spinner, SpinnerSize, Tabs, TabsContent, TabsList, TabsTrigger, TextareaSize,
};
use crate::ime_input::{Input, Textarea};
use dsh_client_rs::{
  ScheduleCatalogEntry, ScheduleCreateRequest, ScheduleCronInput, ScheduleDailyInput,
  ScheduleDeliveryHistoryPage, ScheduleDeliveryHistoryRequest, ScheduleEditRequest,
  SchedulePatch, ScheduleTargetRequest, ScheduleTiming, ScheduleWeeklyInput,
};

use crate::i18n::{CopyKey, Locale};
use crate::state::{AppState, BannerKind, NavSection};
use crate::transcript::session_display_title;
use crate::views::runtime::SessionJobsSection;

/// Pure validated form draft used by Create / Edit Schedule dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScheduleFormDraft {
  pub title: String,
  pub prompt: String,
  /// `"cron" | "daily" | "weekly" | "every" | "after" | "at"`
  pub kind: String,
  pub cron_expr: String,
  pub time_hhmmss: String,
  pub time_zone: String,
  pub weekdays_csv: String,
  pub interval_minutes: String,
  pub delay_seconds: String,
  pub at_iso: String,
  /// `"new_once" | "new" | "session"`
  pub target_kind: String,
  pub target_session_id: String,
}

impl Default for ScheduleFormDraft {
  fn default() -> Self {
    Self {
      title: String::new(),
      prompt: String::new(),
      kind: "cron".to_string(),
      cron_expr: "0 9 * * 1-5".to_string(),
      time_hhmmss: "09:00:00".to_string(),
      time_zone: "Asia/Shanghai".to_string(),
      weekdays_csv: "1,2,3,4,5".to_string(),
      interval_minutes: "60".to_string(),
      delay_seconds: "300".to_string(),
      at_iso: String::new(),
      target_kind: "new_once".to_string(),
      target_session_id: String::new(),
    }
  }
}

impl ScheduleFormDraft {
  pub fn from_entry(entry: &ScheduleCatalogEntry) -> Self {
    let mut draft = Self {
      title: entry.title.clone(),
      prompt: entry.prompt.clone(),
      kind: entry.kind.clone(),
      ..Self::default()
    };
    if let Some(expr) = &entry.expression {
      draft.cron_expr = expr.clone();
    }
    if let Some(t) = &entry.time {
      draft.time_hhmmss = t.split('.').next().unwrap_or(t).to_string();
    }
    if let Some(tz) = &entry.time_zone {
      draft.time_zone = tz.clone();
    }
    if let Some(days) = &entry.weekdays {
      draft.weekdays_csv = days
        .iter()
        .map(u8::to_string)
        .collect::<Vec<_>>()
        .join(",");
    }
    if let Some(sec) = entry.every_seconds {
      draft.interval_minutes = (sec / 60).max(1).to_string();
    }
    if let Some(sec) = entry.after_seconds {
      draft.delay_seconds = sec.to_string();
    }
    if entry.kind == "at" {
      draft.at_iso = entry.scheduled_at.clone();
    }
    if let Some(tk) = entry.target.get("kind").and_then(|v| v.as_str()) {
      draft.target_kind = tk.to_string();
      if tk == "session"
        && let Some(sid) = entry.target.get("sessionId").and_then(|v| v.as_str())
      {
        draft.target_session_id = sid.to_string();
      }
    }
    draft
  }

  /// Validate fields and convert into `(title, prompt, ScheduleTiming, Option<ScheduleTargetRequest>)`.
  pub fn build_request(
    &self,
  ) -> Result<(String, String, ScheduleTiming, Option<ScheduleTargetRequest>), String> {
    self.build_request_for(Locale::ZhCn)
  }

  /// Validate fields with localized error messages and convert into request parts.
  pub fn build_request_for(
    &self,
    locale: Locale,
  ) -> Result<(String, String, ScheduleTiming, Option<ScheduleTargetRequest>), String> {
    let title = self.title.trim().to_string();
    if title.is_empty() || title.chars().count() > 120 {
      return Err(
        locale
          .pick(
            "任务名称不能为空且不超过 120 字符",
            "Schedule title is required and must be at most 120 characters",
          )
          .to_string(),
      );
    }
    let prompt = self.prompt.trim().to_string();
    if prompt.is_empty() {
      return Err(
        locale
          .pick("任务执行指令不能为空", "Prompt cannot be empty")
          .to_string(),
      );
    }

    let tz = self.time_zone.trim().to_string();
    let timing = match self.kind.as_str() {
      "cron" => {
        let expr = self.cron_expr.trim().to_string();
        if expr.split_whitespace().count() != 5 {
          return Err(
            locale
              .pick(
                "Cron 表达式必须为标准 5 段格式（分 时 日 月 周）",
                "Cron expression must have 5 space-separated fields (min hour day month weekday)",
              )
              .to_string(),
          );
        }
        if tz.is_empty() {
          return Err(
            locale
              .pick(
                "时区不能为空（如 Asia/Shanghai 或 UTC）",
                "Time zone cannot be empty (e.g. Asia/Shanghai or UTC)",
              )
              .to_string(),
          );
        }
        ScheduleTiming::Cron {
          cron: ScheduleCronInput {
            expression: expr,
            time_zone: tz,
          },
        }
      }
      "daily" => {
        let time = normalize_hhmmss_for(&self.time_hhmmss, locale)?;
        if tz.is_empty() {
          return Err(locale.pick("时区不能为空", "Time zone cannot be empty").to_string());
        }
        ScheduleTiming::Daily {
          daily: ScheduleDailyInput {
            time,
            time_zone: tz,
          },
        }
      }
      "weekly" => {
        let time = normalize_hhmmss_for(&self.time_hhmmss, locale)?;
        if tz.is_empty() {
          return Err(locale.pick("时区不能为空", "Time zone cannot be empty").to_string());
        }
        let mut days = Vec::new();
        for tok in self.weekdays_csv.split([',', ' ']) {
          let t = tok.trim();
          if t.is_empty() {
            continue;
          }
          let d = t.parse::<u8>().map_err(|_| {
            if locale == Locale::EnUs {
              format!("Invalid weekday value: {t} (must be 1–7, where 1 = Monday)")
            } else {
              format!("无效的星期值：{t}（需 1–7，周一为 1）")
            }
          })?;
          if !(1..=7).contains(&d) {
            return Err(
              locale
                .pick(
                  "星期必须在 1（周一）至 7（周日）之间",
                  "Weekday must be between 1 (Monday) and 7 (Sunday)",
                )
                .to_string(),
            );
          }
          if !days.contains(&d) {
            days.push(d);
          }
        }
        if days.is_empty() {
          return Err(
            locale
              .pick(
                "每周任务至少需要选择一个星期（1–7）",
                "Weekly schedules require at least one weekday (1–7)",
              )
              .to_string(),
          );
        }
        days.sort_unstable();
        ScheduleTiming::Weekly {
          weekly: ScheduleWeeklyInput {
            time,
            time_zone: tz,
            weekdays: days,
          },
        }
      }
      "every" => {
        let mins = self
          .interval_minutes
          .trim()
          .parse::<u64>()
          .map_err(|_| {
            locale
              .pick(
                "固定间隔分钟数必须为正整数",
                "Interval minutes must be a positive integer",
              )
              .to_string()
          })?;
        if mins < 1 {
          return Err(
            locale
              .pick("固定间隔不能小于 1 分钟", "Interval must be at least 1 minute")
              .to_string(),
          );
        }
        ScheduleTiming::Every {
          every_seconds: mins.saturating_mul(60),
        }
      }
      "after" => {
        let secs = self
          .delay_seconds
          .trim()
          .parse::<u64>()
          .map_err(|_| {
            locale
              .pick("延迟秒数必须为正整数", "Delay seconds must be a positive integer")
              .to_string()
          })?;
        if secs < 1 {
          return Err(
            locale
              .pick("延迟秒数必须大于 0", "Delay seconds must be greater than 0")
              .to_string(),
          );
        }
        ScheduleTiming::After {
          after_seconds: secs,
        }
      }
      "at" => {
        let iso = self.at_iso.trim().to_string();
        if iso.len() < 16 {
          return Err(
            locale
              .pick(
                "一次性触发时间需为 RFC 3339 格式（如 2026-12-31T09:00:00Z）",
                "One-shot trigger time must be in RFC 3339 format (e.g. 2026-12-31T09:00:00Z)",
              )
              .to_string(),
          );
        }
        ScheduleTiming::At { at: iso }
      }
      other => {
        return Err(format!(
          "{}{other}",
          locale.pick("不支持的定时规则类型：", "Unsupported schedule kind: ")
        ));
      }
    };

    let target = match self.target_kind.as_str() {
      "session" => {
        let sid = self.target_session_id.trim().to_string();
        if sid.is_empty() {
          return Err(
            locale
              .pick(
                "投递到已有会话时必须选择目标会话",
                "Please select a target session when delivering to an existing session",
              )
              .to_string(),
          );
        }
        Some(ScheduleTargetRequest::Session { session_id: sid })
      }
      "new" => Some(ScheduleTargetRequest::New { create: None }),
      _ => Some(ScheduleTargetRequest::NewOnce { create: None }),
    };

    Ok((title, prompt, timing, target))
  }
}

fn normalize_hhmmss_for(raw: &str, locale: Locale) -> Result<String, String> {
  let trimmed = raw.trim();
  let parts: Vec<&str> = trimmed.split(':').collect();
  let normalized = match parts.as_slice() {
    [h, m] => format!("{h}:{m}:00"),
    [h, m, s] => format!("{h}:{m}:{s}"),
    _ => {
      return Err(
        locale
          .pick(
            "时间格式应为 HH:mm 或 HH:mm:ss（例如 09:30:00）",
            "Time must be in HH:mm or HH:mm:ss format (e.g. 09:30:00)",
          )
          .to_string(),
      );
    }
  };
  Ok(normalized)
}

/// Format a human-readable summary of one `ScheduleCatalogEntry`'s recurrence/timing rule.
pub fn format_schedule_rule(entry: &ScheduleCatalogEntry) -> String {
  format_schedule_rule_for(entry, Locale::ZhCn)
}

/// Format a localized summary of one `ScheduleCatalogEntry`'s recurrence/timing rule.
pub fn format_schedule_rule_for(entry: &ScheduleCatalogEntry, locale: Locale) -> String {
  match entry.kind.as_str() {
    "cron" => format!(
      "Cron: {} ({})",
      entry.expression.as_deref().unwrap_or("?"),
      entry.time_zone.as_deref().unwrap_or("UTC")
    ),
    "daily" => format!(
      "{} {} ({})",
      locale.pick("每日", "Daily"),
      entry.time.as_deref().unwrap_or("?"),
      entry.time_zone.as_deref().unwrap_or("UTC")
    ),
    "weekly" => {
      let days = entry
        .weekdays
        .as_ref()
        .map(|d| d.iter().map(u8::to_string).collect::<Vec<_>>().join(","))
        .unwrap_or_default();
      format!(
        "{} [{days}] {} ({})",
        locale.pick("每周", "Weekly"),
        entry.time.as_deref().unwrap_or("?"),
        entry.time_zone.as_deref().unwrap_or("UTC")
      )
    }
    "every" => {
      let secs = entry.every_seconds.unwrap_or(60);
      if secs.is_multiple_of(3600) {
        let hours = secs / 3600;
        if locale == Locale::EnUs {
          if hours == 1 {
            "Every 1 hour".to_string()
          } else {
            format!("Every {hours} hours")
          }
        } else {
          format!("每 {hours} 小时")
        }
      } else if secs.is_multiple_of(60) {
        let mins = secs / 60;
        if locale == Locale::EnUs {
          if mins == 1 {
            "Every 1 min".to_string()
          } else {
            format!("Every {mins} mins")
          }
        } else {
          format!("每 {mins} 分钟")
        }
      } else if locale == Locale::EnUs {
        format!("Every {secs}s")
      } else {
        format!("每 {secs} 秒")
      }
    }
    "after" => {
      let secs = entry.after_seconds.unwrap_or(0);
      if locale == Locale::EnUs {
        format!("One-shot after {secs}s")
      } else {
        format!("一次性延迟 {secs} 秒")
      }
    }
    "at" => locale.pick("一次性定时", "One-shot").to_string(),
    "rrule" => format!("RRULE: {}", entry.rrule.as_deref().unwrap_or("")),
    other => other.to_string(),
  }
}

/// Scheduled Automation Center mounted at `NavSection::Schedule`.
#[component]
pub fn ScheduleView() -> Element {
  let state = use_context::<AppState>();
  let locale = (state.locale)();
  let caps = state.capabilities();
  let unified_tasks_hub = !caps.interactive_remote_pty;
  let connected = state.client.read().is_some();
  let conn_seq = (state.connection_seq)();
  let snap = state.snapshot.read().clone();
  let schedule_tick = snap.schedule_tick;

  let mut tasks_tab = use_signal(|| "schedules".to_string());
  let mut filter_status = use_signal(|| "all".to_string());
  let mut loading = use_signal(|| false);
  let mut busy_id = use_signal(|| None::<String>);
  let mut cleaning = use_signal(|| false);
  let mut min_new_session_secs = use_signal(|| None::<f64>);

  let mut editor_open = use_signal(|| false);
  let mut editing_entry = use_signal(|| None::<(String, Option<String>)>);
  let mut draft = use_signal(ScheduleFormDraft::default);
  let mut form_error = use_signal(|| None::<String>);
  let mut submitting = use_signal(|| false);

  let mut history_open = use_signal(|| false);
  let mut history_title = use_signal(String::new);
  let mut history_page = use_signal(|| None::<ScheduleDeliveryHistoryPage>);
  let mut history_loading = use_signal(|| false);

  let mut load_schedules = move || {
    loading.set(true);
    spawn(async move {
      if let Some(client) = state.client.peek().clone() {
        if let Ok(items) = client.schedule_catalog().await {
          let mut s = state.snapshot;
          s.write().schedules = items;
        }
        if let Ok(limits) = client.schedule_delivery_limits().await {
          min_new_session_secs.set(Some(limits.new_session_interval_seconds));
        }
      }
      loading.set(false);
    });
  };

  use_effect(use_reactive((&conn_seq, &schedule_tick), move |(_, _)| {
    if state.client.peek().is_some() {
      load_schedules();
    }
  }));

  if !connected && !unified_tasks_hub {
    return rsx! {
      div { class: "mx-auto max-w-2xl p-6",
        Empty {
          EmptyHeader {
            EmptyTitle { {locale.pick("尚未连接到 DSH Server", "Not connected to DSH Server")} }
            EmptyDescription {
              {locale.pick(
                "连接远端服务器后，即可创建、触发并管理服务端 Cron 与一次性定时自动化任务。",
                "Connect to a remote server to create, trigger, and manage server-side Cron and one-shot scheduled automations.",
              )}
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

  let all_tasks = snap.schedules.clone();
  let active_cnt = all_tasks.iter().filter(|t| t.status == "active").count();
  let paused_cnt = all_tasks.iter().filter(|t| t.status == "paused").count();
  let ended_cnt = all_tasks.iter().filter(|t| t.status == "ended").count();

  let status_filter = filter_status();
  let visible_tasks: Vec<ScheduleCatalogEntry> = all_tasks
    .into_iter()
    .filter(|t| status_filter == "all" || t.status == status_filter)
    .collect();

  let active_tasks_tab = if unified_tasks_hub {
    tasks_tab()
  } else {
    "schedules".to_string()
  };

  rsx! {
    div { class: "mx-auto flex w-full max-w-5xl flex-col gap-5 p-4 sm:p-6",
      // Header
      div { class: "flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between",
        div { class: "space-y-1",
          h1 { class: "text-xl font-semibold tracking-tight text-foreground",
            if unified_tasks_hub {
              {locale.pick("任务", "Tasks")}
            } else {
              "{locale.t(CopyKey::ScheduleHeading)}"
            }
          }
          p { class: "text-sm text-muted-foreground",
            if unified_tasks_hub {
              {locale.pick(
                "管理定时自动化任务并实时监控只读后台任务状态与日志。",
                "Manage scheduled automations and monitor read-only background jobs and logs.",
              )}
            } else {
              "{locale.t(CopyKey::ScheduleSubtitle)}"
            }
          }
        }
        div { class: "flex flex-wrap items-center gap-2",
          if !unified_tasks_hub {
            Button {
              variant: ButtonVariant::Outline,
              size: ButtonSize::Sm,
              class: "md:hidden whitespace-nowrap shrink-0",
              onclick: move |_| {
                let mut tab = state.preferred_runtime_tab;
                tab.set("jobs".to_string());
                let mut nav = state.nav;
                nav.set(NavSection::Runtime);
              },
              {locale.pick("后台任务", "Background Jobs")}
            }
          }
          if connected && active_tasks_tab == "schedules" {
            if ended_cnt > 0 {
              Button {
                variant: ButtonVariant::Outline,
                size: ButtonSize::Sm,
                class: "whitespace-nowrap shrink-0",
                loading: cleaning(),
                onclick: move |_| {
                  cleaning.set(true);
                  spawn(async move {
                    if let Some(client) = state.client.peek().clone() {
                      let loc = *state.locale.peek();
                      match client.delete_inactive_schedules().await {
                        Ok(res) => {
                          let msg = if loc == Locale::EnUs {
                            format!("Cleaned up {} ended schedules", res.deleted)
                          } else {
                            format!("已清理 {} 条已结束任务", res.deleted)
                          };
                          state.notify(BannerKind::Info, msg);
                          load_schedules();
                        }
                        Err(err) => state.notify(
                          BannerKind::Error,
                          format!("{}{err}", loc.pick("清理失活任务失败：", "Failed to clean up inactive schedules: ")),
                        ),
                      }
                    }
                    cleaning.set(false);
                  });
                },
                "{locale.pick(\"清理已结束\", \"Clean Ended\")} ({ended_cnt})"
              }
            }
            Button {
              variant: ButtonVariant::Outline,
              size: ButtonSize::Sm,
              class: "whitespace-nowrap shrink-0",
              loading: loading(),
              onclick: move |_| load_schedules(),
              "{locale.t(CopyKey::CommonRefresh)}"
            }
            Button {
              variant: ButtonVariant::Primary,
              size: ButtonSize::Sm,
              class: "whitespace-nowrap shrink-0",
              onclick: move |_| {
                editing_entry.set(None);
                let mut initial = ScheduleFormDraft::default();
                if let Some(sid) = state.snapshot.peek().active_session_id.clone() {
                  initial.target_session_id = sid;
                }
                draft.set(initial);
                form_error.set(None);
                editor_open.set(true);
              },
              "{locale.t(CopyKey::ScheduleNewTask)}"
            }
          }
        }
      }

      if unified_tasks_hub {
        Tabs {
          value: active_tasks_tab.clone(),
          on_value_change: move |v| tasks_tab.set(v),
          div { class: "w-full dsh-tabs-scroll pb-0.5",
            TabsList { class: "inline-flex w-max min-w-full sm:min-w-0",
              TabsTrigger { value: "schedules",
                span { class: "whitespace-nowrap",
                  if active_cnt > 0 {
                    "{locale.pick(\"定时任务\", \"Schedules\")} ({active_cnt})"
                  } else {
                    {locale.pick("定时任务", "Schedules")}
                  }
                }
              }
              TabsTrigger { value: "jobs",
                span { class: "whitespace-nowrap",
                  {locale.pick("后台任务", "Background Jobs")}
                }
              }
            }
          }
          TabsContent { value: "jobs", class: "pt-3",
            SessionJobsSection {}
          }
          TabsContent { value: "schedules", class: "pt-3",
            if !connected {
              div { class: "mx-auto max-w-2xl py-4",
                Empty {
                  EmptyHeader {
                    EmptyTitle { {locale.pick("尚未连接到 DSH Server", "Not connected to DSH Server")} }
                    EmptyDescription {
                      {locale.pick(
                        "连接远端服务器后，即可创建、触发并管理服务端 Cron 与一次性定时自动化任务。",
                        "Connect to a remote server to create, trigger, and manage server-side Cron and one-shot scheduled automations.",
                      )}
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
            }
          }
        }
      }

      if connected && active_tasks_tab == "schedules" {
      // Status filter chips
      div { class: "flex flex-wrap items-center justify-between gap-2",
        div { class: "flex flex-wrap items-center gap-1.5",
          for (key, label) in [
            ("all", format!("{} ({})", locale.pick("全部", "All"), active_cnt + paused_cnt + ended_cnt)),
            ("active", format!("{} ({active_cnt})", locale.pick("运行中", "Active"))),
            ("paused", format!("{} ({paused_cnt})", locale.pick("已暂停", "Paused"))),
            ("ended", format!("{} ({ended_cnt})", locale.pick("已结束", "Ended"))),
          ] {
            {
              let k = key.to_string();
              let selected = status_filter == key;
              rsx! {
                Button {
                  key: "{key}",
                  variant: if selected { ButtonVariant::Soft } else { ButtonVariant::Outline },
                  size: ButtonSize::Xs,
                  class: "whitespace-nowrap shrink-0",
                  onclick: move |_| filter_status.set(k.clone()),
                  "{label}"
                }
              }
            }
          }
        }
        if let Some(min_sec) = min_new_session_secs() {
          span { class: "text-[11px] text-muted-foreground",
            if locale == Locale::EnUs {
              "Min interval between new sessions: {min_sec:.0}s"
            } else {
              "每次新建会话最小间隔限制：{min_sec:.0} 秒"
            }
          }
        }
      }

      // Task list
      if visible_tasks.is_empty() {
        Empty {
          EmptyHeader {
            EmptyTitle { "{locale.t(CopyKey::ScheduleEmpty)}" }
            EmptyDescription {
              {locale.pick(
                "点击右上角「+ 新建定时任务」，即可让远端 Agent 按 Cron 或固定周期自动执行巡检、汇总或提醒。",
                "Click \"+ New Schedule\" above to run automated checks, summaries, or reminders on a Cron or fixed interval.",
              )}
            }
          }
        }
      } else {
        div { class: "space-y-3",
          for task in visible_tasks.iter() {
            {
              let tid_run = task.id.clone();
              let tid_toggle = task.id.clone();
              let tid_hist = task.id.clone();
              let tid_del = task.id.clone();
              let title_hist = task.title.clone();
              let updated_toggle = task.updated_at.clone();
              let updated_del = task.updated_at.clone();
              let entry_for_edit = task.clone();
              let is_active = task.status == "active";
              let is_ended = task.status == "ended";
              let is_busy = busy_id.read().as_deref() == Some(task.id.as_str());
              let target_sid = task
                .target
                .get("sessionId")
                .and_then(|v| v.as_str())
                .map(String::from);
              let rule_text = format_schedule_rule_for(task, locale);

              rsx! {
                Card { key: "{task.id}", class: "shadow-none",
                  CardContent { class: "p-4 space-y-2.5",
                    div { class: "flex flex-col gap-2 sm:flex-row sm:items-start sm:justify-between",
                      div { class: "min-w-0 space-y-1",
                        div { class: "flex flex-wrap items-center gap-2",
                          span { class: "text-sm font-semibold text-foreground", "{task.title}" }
                          Badge {
                            variant: match task.status.as_str() {
                              "active" => BadgeVariant::Success,
                              "paused" => BadgeVariant::Warning,
                              _ => BadgeVariant::Secondary,
                            },
                            style: BadgeStyle::Soft,
                            size: BadgeSize::Xs,
                            {match task.status.as_str() {
                              "active" => locale.pick("运行中", "Active"),
                              "paused" => locale.pick("已暂停", "Paused"),
                              "ended" => locale.pick("已结束", "Ended"),
                              other => other,
                            }}
                          }
                          if task.execution_active.unwrap_or(false) {
                            Badge { variant: BadgeVariant::Info, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                              {locale.pick("执行中", "Running")}
                            }
                          }
                          Badge { variant: BadgeVariant::Outline, style: BadgeStyle::Outline, size: BadgeSize::Xs, class: "dsh-mono",
                            "{rule_text}"
                          }
                        }
                        div { class: "text-xs text-foreground/90 whitespace-pre-wrap break-words", "{task.prompt}" }
                        div { class: "flex flex-wrap items-center gap-3 text-[11px] text-muted-foreground dsh-mono",
                          span { {locale.pick("下次计划：", "Next run: ")} "{task.scheduled_at}" }
                          if let Some(last) = &task.last_delivery {
                            span { {locale.pick("最近投递：", "Last delivery: ")} "{last.delivered_at}" }
                          }
                        }
                      }

                      div { class: "flex shrink-0 flex-wrap items-center gap-1.5",
                        if let Some(sid_jump) = target_sid {
                          Button {
                            variant: ButtonVariant::Ghost,
                            size: ButtonSize::Xs,
                            class: "whitespace-nowrap shrink-0",
                            onclick: move |_| {
                              let mut s = state.snapshot;
                              s.write().active_session_id = Some(sid_jump.clone());
                              let mut nav = state.nav;
                              nav.set(NavSection::Chat);
                            },
                            {locale.pick("打开会话", "Open Session")}
                          }
                        }
                        Button {
                          variant: ButtonVariant::Soft,
                          size: ButtonSize::Xs,
                          class: "whitespace-nowrap shrink-0",
                          loading: is_busy,
                          onclick: move |_| {
                            let id = tid_run.clone();
                            busy_id.set(Some(id.clone()));
                            spawn(async move {
                              if let Some(client) = state.client.peek().clone() {
                                let loc = *state.locale.peek();
                                match client.run_schedule(id).await {
                                  Ok(val) => {
                                    if let Some(code) = val.get("code").and_then(|v| v.as_str()) {
                                      state.notify(
                                        BannerKind::Info,
                                        format!("{}{code}", loc.pick("触发未执行：", "Trigger skipped: ")),
                                      );
                                    } else {
                                      state.notify(
                                        BannerKind::Success,
                                        loc.pick("已立即触发任务投递", "Triggered schedule delivery"),
                                      );
                                      load_schedules();
                                    }
                                  }
                                  Err(err) => state.notify(
                                    BannerKind::Error,
                                    format!("{}{err}", loc.pick("立即运行失败：", "Failed to run schedule: ")),
                                  ),
                                }
                              }
                              busy_id.set(None);
                            });
                          },
                          "{locale.t(CopyKey::ScheduleRunNow)}"
                        }
                        if !is_ended {
                          Button {
                            variant: ButtonVariant::Outline,
                            size: ButtonSize::Xs,
                            class: "whitespace-nowrap shrink-0",
                            disabled: is_busy,
                            onclick: move |_| {
                              let id = tid_toggle.clone();
                              let next_active = !is_active;
                              let expected = updated_toggle.clone();
                              busy_id.set(Some(id.clone()));
                              spawn(async move {
                                if let Some(client) = state.client.peek().clone() {
                                  let loc = *state.locale.peek();
                                  let req = ScheduleEditRequest::Update {
                                    id,
                                    patch: SchedulePatch {
                                      active: Some(next_active),
                                      ..SchedulePatch::default()
                                    },
                                    expected_updated_at: expected,
                                  };
                                  match client.edit_schedule(req).await {
                                    Ok(_) => {
                                      state.notify(
                                        BannerKind::Success,
                                        if next_active {
                                          loc.pick("已恢复定时任务", "Resumed schedule")
                                        } else {
                                          loc.pick("已暂停定时任务", "Paused schedule")
                                        },
                                      );
                                      load_schedules();
                                    }
                                    Err(err) => state.notify(
                                      BannerKind::Error,
                                      format!("{}{err}", loc.pick("切换状态失败：", "Failed to update schedule state: ")),
                                    ),
                                  }
                                }
                                busy_id.set(None);
                              });
                            },
                            {if is_active {
                              locale.pick("暂停", "Pause")
                            } else {
                              locale.pick("恢复", "Resume")
                            }}
                          }
                        }
                        Button {
                          variant: ButtonVariant::Outline,
                          size: ButtonSize::Xs,
                          class: "whitespace-nowrap shrink-0",
                          disabled: is_busy,
                          onclick: move |_| {
                            editing_entry.set(Some((
                              entry_for_edit.id.clone(),
                              entry_for_edit.updated_at.clone(),
                            )));
                            draft.set(ScheduleFormDraft::from_entry(&entry_for_edit));
                            form_error.set(None);
                            editor_open.set(true);
                          },
                          "{locale.t(CopyKey::CommonEdit)}"
                        }
                        Button {
                          variant: ButtonVariant::Outline,
                          size: ButtonSize::Xs,
                          class: "whitespace-nowrap shrink-0",
                          onclick: move |_| {
                            let id = tid_hist.clone();
                            history_title.set(title_hist.clone());
                            history_page.set(None);
                            history_loading.set(true);
                            history_open.set(true);
                            spawn(async move {
                              if let Some(client) = state.client.peek().clone() {
                                let loc = *state.locale.peek();
                                let req = ScheduleDeliveryHistoryRequest {
                                  id,
                                  limit: 30,
                                  before: None,
                                };
                                match client.schedule_history(req).await {
                                  Ok(page) => history_page.set(page),
                                  Err(err) => {
                                    state.notify(
                                      BannerKind::Error,
                                      format!("{}{err}", loc.pick("查询执行历史失败：", "Failed to load delivery history: ")),
                                    );
                                  }
                                }
                              }
                              history_loading.set(false);
                            });
                          },
                          {locale.pick("历史", "History")}
                        }
                        Button {
                          variant: ButtonVariant::Ghost,
                          size: ButtonSize::Xs,
                          class: "whitespace-nowrap shrink-0 text-destructive hover:text-destructive",
                          disabled: is_busy,
                          onclick: move |_| {
                            let id = tid_del.clone();
                            let expected = updated_del.clone();
                            busy_id.set(Some(id.clone()));
                            spawn(async move {
                              if let Some(client) = state.client.peek().clone() {
                                let loc = *state.locale.peek();
                                let req = ScheduleEditRequest::Delete {
                                  id,
                                  expected_updated_at: expected,
                                };
                                match client.edit_schedule(req).await {
                                  Ok(_) => {
                                    state.notify(
                                      BannerKind::Info,
                                      loc.pick("已删除定时任务", "Deleted schedule"),
                                    );
                                    load_schedules();
                                  }
                                  Err(err) => state.notify(
                                    BannerKind::Error,
                                    format!("{}{err}", loc.pick("删除任务失败：", "Failed to delete schedule: ")),
                                  ),
                                }
                              }
                              busy_id.set(None);
                            });
                          },
                          "{locale.t(CopyKey::CommonDelete)}"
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

      // Create / Edit Schedule Dialog
      Dialog {
        open: Some(editor_open()),
        on_open_change: move |open: bool| editor_open.set(open),
        DialogOverlay {}
        DialogContent { class: "max-w-lg max-h-[85vh] overflow-y-auto space-y-3",
          DialogClose { "✕" }
          DialogTitle {
            {if editing_entry.read().is_some() {
              locale.pick("编辑定时任务", "Edit Schedule")
            } else {
              locale.pick("新建定时任务", "New Schedule")
            }}
          }
          DialogDescription {
            {locale.pick(
              "配置触发规则、指令内容与投递目标会话（服务端持久化调度）。",
              "Configure trigger timing, prompt content, and target session (persisted on server).",
            )}
          }

          {
            let d = draft.read().clone();
            rsx! {
              div { class: "space-y-3 py-1",
                div { class: "space-y-1",
                  Label { r#for: "sched-title", {locale.pick("任务名称", "Title")} }
                  Input {
                    id: "sched-title",
                    size: InputSize::Sm,
                    placeholder: locale.pick("例如：工作日晨报巡检", "e.g. Weekday Morning Check"),
                    value: d.title.clone(),
                    on_value_change: move |v: String| draft.write().title = v,
                  }
                }
                div { class: "space-y-1",
                  Label { r#for: "sched-prompt", {locale.pick("执行指令 (Prompt)", "Prompt")} }
                  Textarea {
                    id: "sched-prompt",
                    size: TextareaSize::Sm,
                    class: "min-h-20",
                    placeholder: locale.pick(
                      "检查最新提交并生成简明状态报告...",
                      "Check recent commits and generate a concise status report...",
                    ),
                    value: d.prompt.clone(),
                    on_value_change: move |v: String| draft.write().prompt = v,
                  }
                }
                div { class: "grid gap-3 sm:grid-cols-2",
                  div { class: "space-y-1",
                    Label { {locale.pick("定时规则类型", "Schedule Type")} }
                    NativeSelect {
                      size: NativeSelectSize::Sm,
                      on_value_change: move |v: String| draft.write().kind = v,
                      NativeSelectOption { value: "cron".to_string(), selected: d.kind == "cron",
                        {locale.pick("Cron 表达式 (5段)", "Cron Expression (5 fields)")}
                      }
                      NativeSelectOption { value: "daily".to_string(), selected: d.kind == "daily",
                        {locale.pick("每日固定时刻", "Daily at Fixed Time")}
                      }
                      NativeSelectOption { value: "weekly".to_string(), selected: d.kind == "weekly",
                        {locale.pick("每周固定日", "Weekly on Selected Days")}
                      }
                      NativeSelectOption { value: "every".to_string(), selected: d.kind == "every",
                        {locale.pick("固定间隔（分钟）", "Fixed Interval (minutes)")}
                      }
                      NativeSelectOption { value: "after".to_string(), selected: d.kind == "after",
                        {locale.pick("一次性延迟（秒）", "One-shot Delay (seconds)")}
                      }
                      NativeSelectOption { value: "at".to_string(), selected: d.kind == "at",
                        {locale.pick("一次性指定时刻 (ISO)", "One-shot Timestamp (ISO)")}
                      }
                    }
                  }
                  if matches!(d.kind.as_str(), "cron" | "daily" | "weekly") {
                    div { class: "space-y-1",
                      Label { r#for: "sched-tz", {locale.pick("IANA 时区", "IANA Time Zone")} }
                      Input {
                        id: "sched-tz",
                        size: InputSize::Sm,
                        class: "dsh-mono",
                        value: d.time_zone.clone(),
                        on_value_change: move |v: String| draft.write().time_zone = v,
                      }
                    }
                  }
                }

                match d.kind.as_str() {
                  "cron" => rsx! {
                    div { class: "space-y-1",
                      Label { r#for: "sched-cron",
                        {locale.pick("5 段式 Cron 表达式（分 时 日 月 周）", "5-field Cron Expression (min hour day month weekday)")}
                      }
                      Input {
                        id: "sched-cron",
                        size: InputSize::Sm,
                        class: "dsh-mono",
                        placeholder: "0 9 * * 1-5",
                        value: d.cron_expr.clone(),
                        on_value_change: move |v: String| draft.write().cron_expr = v,
                      }
                    }
                  },
                  "daily" => rsx! {
                    div { class: "space-y-1",
                      Label { r#for: "sched-time", {locale.pick("本地时刻 (HH:mm:ss)", "Local Time (HH:mm:ss)")} }
                      Input {
                        id: "sched-time",
                        size: InputSize::Sm,
                        class: "dsh-mono",
                        value: d.time_hhmmss.clone(),
                        on_value_change: move |v: String| draft.write().time_hhmmss = v,
                      }
                    }
                  },
                  "weekly" => rsx! {
                    div { class: "grid gap-3 sm:grid-cols-2",
                      div { class: "space-y-1",
                        Label { r#for: "sched-wtime", {locale.pick("本地时刻 (HH:mm:ss)", "Local Time (HH:mm:ss)")} }
                        Input {
                          id: "sched-wtime",
                          size: InputSize::Sm,
                          class: "dsh-mono",
                          value: d.time_hhmmss.clone(),
                          on_value_change: move |v: String| draft.write().time_hhmmss = v,
                        }
                      }
                      div { class: "space-y-1",
                        Label { r#for: "sched-wdays", {locale.pick("星期（1–7 逗号分隔）", "Weekdays (1–7, comma-separated)")} }
                        Input {
                          id: "sched-wdays",
                          size: InputSize::Sm,
                          class: "dsh-mono",
                          placeholder: "1,3,5",
                          value: d.weekdays_csv.clone(),
                          on_value_change: move |v: String| draft.write().weekdays_csv = v,
                        }
                      }
                    }
                  },
                  "every" => rsx! {
                    div { class: "space-y-1",
                      Label { r#for: "sched-every", {locale.pick("固定间隔（分钟，≥1）", "Interval (minutes, ≥1)")} }
                      Input {
                        id: "sched-every",
                        size: InputSize::Sm,
                        class: "dsh-mono",
                        value: d.interval_minutes.clone(),
                        on_value_change: move |v: String| draft.write().interval_minutes = v,
                      }
                    }
                  },
                  "after" => rsx! {
                    div { class: "space-y-1",
                      Label { r#for: "sched-after", {locale.pick("延迟触发（秒）", "Delay (seconds)")} }
                      Input {
                        id: "sched-after",
                        size: InputSize::Sm,
                        class: "dsh-mono",
                        value: d.delay_seconds.clone(),
                        on_value_change: move |v: String| draft.write().delay_seconds = v,
                      }
                    }
                  },
                  _ => rsx! {
                    div { class: "space-y-1",
                      Label { r#for: "sched-at", {locale.pick("触发时刻 (RFC 3339 UTC)", "Trigger Time (RFC 3339 UTC)")} }
                      Input {
                        id: "sched-at",
                        size: InputSize::Sm,
                        class: "dsh-mono",
                        placeholder: "2026-12-31T09:00:00Z",
                        value: d.at_iso.clone(),
                        on_value_change: move |v: String| draft.write().at_iso = v,
                      }
                    }
                  },
                }

                div { class: "grid gap-3 sm:grid-cols-2",
                  div { class: "space-y-1",
                    Label { {locale.pick("投递目标模式", "Delivery Target")} }
                    NativeSelect {
                      size: NativeSelectSize::Sm,
                      on_value_change: move |v: String| draft.write().target_kind = v,
                      NativeSelectOption { value: "new_once".to_string(), selected: d.target_kind == "new_once",
                        {locale.pick("新建并复用同一会话", "Create and reuse one session")}
                      }
                      NativeSelectOption { value: "new".to_string(), selected: d.target_kind == "new",
                        {locale.pick("每次触发新建独立会话", "New session on each run")}
                      }
                      NativeSelectOption { value: "session".to_string(), selected: d.target_kind == "session",
                        {locale.pick("投递到指定已有会话", "Deliver to an existing session")}
                      }
                    }
                  }
                  if d.target_kind == "session" {
                    div { class: "space-y-1",
                      Label { {locale.pick("选择目标会话", "Target Session")} }
                      NativeSelect {
                        size: NativeSelectSize::Sm,
                        on_value_change: move |v: String| draft.write().target_session_id = v,
                        NativeSelectOption { value: String::new(), selected: d.target_session_id.is_empty(),
                          {locale.pick("请选择会话...", "Select a session...")}
                        }
                        for s in snap.sessions.iter() {
                          NativeSelectOption {
                            key: "{s.session_id}",
                            value: s.session_id.clone(),
                            selected: d.target_session_id == s.session_id,
                            "{session_display_title(s)}"
                          }
                        }
                      }
                    }
                  }
                }
              }
            }
          }

          if let Some(err) = form_error.read().clone() {
            Alert { variant: AlertVariant::Destructive, style: AlertStyle::Soft, class: "p-2.5",
              AlertDescription { class: "text-xs", "{err}" }
            }
          }

          div { class: "flex justify-end gap-2 pt-2",
            Button {
              variant: ButtonVariant::Outline,
              size: ButtonSize::Sm,
              onclick: move |_| editor_open.set(false),
              "{locale.t(CopyKey::CommonCancel)}"
            }
            Button {
              variant: ButtonVariant::Primary,
              size: ButtonSize::Sm,
              loading: submitting(),
              onclick: move |_| {
                let loc = *state.locale.peek();
                let built = match draft.read().build_request_for(loc) {
                  Ok(v) => v,
                  Err(err) => {
                    form_error.set(Some(err));
                    return;
                  }
                };
                let (title, prompt, timing, target) = built;
                let existing = editing_entry.read().clone();
                form_error.set(None);
                submitting.set(true);
                spawn(async move {
                  if let Some(client) = state.client.peek().clone() {
                    let res = match existing {
                      Some((id, expected_updated_at)) => client
                        .edit_schedule(ScheduleEditRequest::Update {
                          id,
                          patch: SchedulePatch {
                            title: Some(title),
                            prompt: Some(prompt),
                            timing: Some(timing),
                            target,
                            active: None,
                          },
                          expected_updated_at,
                        })
                        .await
                        .map(|_| loc.pick("已更新定时任务", "Schedule updated")),
                      None => client
                        .create_schedule(ScheduleCreateRequest {
                          title,
                          prompt,
                          timing,
                          target,
                        })
                        .await
                        .map(|_| loc.pick("已创建定时任务", "Schedule created")),
                    };
                    match res {
                      Ok(msg) => {
                        editor_open.set(false);
                        state.notify(BannerKind::Success, msg);
                        load_schedules();
                      }
                      Err(err) => {
                        form_error.set(Some(format!(
                          "{}{err}",
                          loc.pick("保存定时任务失败：", "Failed to save schedule: ")
                        )));
                      }
                    }
                  }
                  submitting.set(false);
                });
              },
              {if editing_entry.read().is_some() {
                locale.pick("保存修改", "Save Changes")
              } else {
                locale.pick("创建任务", "Create Schedule")
              }}
            }
          }
        }
      }

      // Delivery History Dialog (`schedule/history`)
      Dialog {
        open: Some(history_open()),
        on_open_change: move |open: bool| history_open.set(open),
        DialogOverlay {}
        DialogContent { class: "max-w-2xl max-h-[82vh] flex flex-col gap-3 overflow-hidden",
          DialogClose { "✕" }
          DialogTitle { "{locale.pick(\"执行与投递历史\", \"Delivery History\")} · {history_title()}" }
          DialogDescription {
            {locale.pick(
              "展示服务端持久化保存的定时任务投递回执（按时间倒序）。",
              "Server-persisted schedule delivery receipts (newest first).",
            )}
          }
          div { class: "min-h-40 flex-1 overflow-y-auto space-y-2",
            if history_loading() {
              div { class: "flex items-center justify-center gap-2 py-10 text-xs text-muted-foreground",
                Spinner { size: SpinnerSize::Sm }
                span { {locale.pick("正在读取历史记录...", "Loading delivery history...")} }
              }
            } else if let Some(page) = history_page.read().clone() {
              if page.records.is_empty() {
                div { class: "py-10 text-center text-xs text-muted-foreground",
                  {locale.pick("该任务尚未产生执行投递记录。", "No delivery records yet for this schedule.")}
                }
              } else {
                for rec in page.records.iter() {
                  {
                    let sid_open = rec.target_session_id.clone();
                    rsx! {
                      div {
                        key: "{rec.message_id}",
                        class: "rounded-md border border-border bg-card p-3 text-xs space-y-1",
                        div { class: "flex flex-wrap items-center justify-between gap-2",
                          span { class: "dsh-mono font-medium text-foreground",
                            "{locale.pick(\"投递于 \", \"Delivered at \")}{rec.delivered_at}"
                          }
                          Button {
                            variant: ButtonVariant::Ghost,
                            size: ButtonSize::Xs,
                            class: "whitespace-nowrap shrink-0",
                            onclick: move |_| {
                              history_open.set(false);
                              let mut s = state.snapshot;
                              s.write().active_session_id = Some(sid_open.clone());
                              let mut nav = state.nav;
                              nav.set(NavSection::Chat);
                            },
                            {locale.pick("查看目标会话", "Open Target Session")}
                          }
                        }
                        div { class: "dsh-mono text-[11px] text-muted-foreground",
                          if locale == Locale::EnUs {
                            "Scheduled: {rec.scheduled_at} · Session: {rec.target_session_id}"
                          } else {
                            "计划：{rec.scheduled_at} · 会话：{rec.target_session_id}"
                          }
                        }
                        if let Some(p) = &rec.prompt {
                          div { class: "rounded bg-muted/40 p-2 text-foreground/90 whitespace-pre-wrap", "{p}" }
                        }
                      }
                    }
                  }
                }
              }
            } else {
              div { class: "py-10 text-center text-xs text-muted-foreground",
                {locale.pick("未找到该任务的历史记录。", "No history found for this schedule.")}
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
  fn validates_and_serializes_cron_and_after_schedule_drafts() {
    let mut draft = ScheduleFormDraft {
      title: "Morning check".to_string(),
      prompt: "Summarize git status".to_string(),
      kind: "cron".to_string(),
      cron_expr: "0 9 * * 1-5".to_string(),
      time_zone: "Asia/Shanghai".to_string(),
      ..ScheduleFormDraft::default()
    };
    let (title, _, timing, target) = draft.build_request().unwrap();
    assert_eq!(title, "Morning check");
    assert!(matches!(timing, ScheduleTiming::Cron { .. }));
    assert!(matches!(target, Some(ScheduleTargetRequest::NewOnce { .. })));

    // Invalid cron with 4 fields must be rejected
    draft.cron_expr = "0 9 * *".to_string();
    assert!(draft.build_request().is_err());

    // Weekly validation rejects out-of-range weekday
    draft.kind = "weekly".to_string();
    draft.weekdays_csv = "0,8".to_string();
    assert!(draft.build_request().is_err());

    // Valid after one-shot
    draft.kind = "after".to_string();
    draft.delay_seconds = "120".to_string();
    let (_, _, timing2, _) = draft.build_request().unwrap();
    assert_eq!(timing2, ScheduleTiming::After { after_seconds: 120 });
  }
}
