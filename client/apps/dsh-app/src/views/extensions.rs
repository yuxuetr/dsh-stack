//! Remote Extensions Hub: server-side Plugin/Bundle management (`pluginManager/*`,
//! `pluginInventory/list`), Skills catalog & triggering (`skills/list`), and live
//! MCP server monitoring/probing/restarting (`mcpManager/*`).

use std::collections::{BTreeMap, HashMap};

use dioxus::prelude::*;
use dioxus_shadcn::{
  Alert, AlertDescription, AlertStyle, AlertTitle, AlertVariant, Badge, BadgeSize, BadgeStyle,
  BadgeVariant, Button, ButtonSize, ButtonVariant, Card, CardContent, CardDescription, CardHeader,
  CardTitle, Collapsible, CollapsibleContent, CollapsibleTrigger, Dialog, DialogClose,
  DialogContent, DialogDescription, DialogOverlay, DialogTitle, Empty, EmptyActions,
  EmptyDescription, EmptyHeader, EmptyTitle, InputSize, Label, NativeSelect,
  NativeSelectOption, NativeSelectSize, Separator, Status, StatusSize, StatusVariant, Switch,
  SwitchSize, Tabs, TabsContent, TabsList, TabsTrigger, TabsVariant, TextareaSize,
};
use crate::ime_input::{Input, Textarea};
use dsh_client_rs::{
  ChangeResult, InstallBundleOptions, MarketIndexSummary, MarketListingEntry, MarketQuery,
  MarketSearchResult, MarketSort, McpManagedServerView, PluginDetail, PluginEntryInfo,
  PromptContentPart, PromptMode, SessionPromptRequest, SettingsPathOp, SkillEntry,
};
use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::markdown::MarkdownView;
use crate::i18n::{CopyKey, Locale};
use crate::state::{AppState, BannerKind, NavSection, refresh_snapshot};
use crate::transcript::session_display_title;

#[derive(Clone, Copy, PartialEq, Eq)]
enum BundleFilter {
  All,
  Enabled,
  Installed,
  Official,
}

fn format_change_result(res: &ChangeResult, locale: Locale) -> String {
  let mut parts = vec![format!(
    "{} (stage: {}, application: {})",
    res.target, res.stage, res.application
  )];
  if let Some(reason) = &res.restart_reason {
    parts.push(format!(
      "{}{reason}",
      locale.pick("需重启：", "Restart required: ")
    ));
  }
  if let Some(warnings) = &res.warnings
    && !warnings.is_empty()
  {
    parts.push(format!(
      "{}{}",
      locale.pick("警告：", "Warnings: "),
      warnings.join("; ")
    ));
  }
  if let Some(err) = &res.error
    && !err.is_null()
  {
    parts.push(format!("{}{err}", locale.pick("错误：", "Error: ")));
  }
  parts.join(" · ")
}

fn parse_mcp_status(status: &Value) -> (String, StatusVariant, BadgeVariant, Option<String>) {
  let state_str = status
    .as_str()
    .or_else(|| status.get("state").and_then(Value::as_str))
    .or_else(|| status.get("status").and_then(Value::as_str))
    .or_else(|| status.get("kind").and_then(Value::as_str))
    .unwrap_or("unknown")
    .to_string();

  let detail = status
    .get("error")
    .or_else(|| status.get("message"))
    .map(|v| {
      v.as_str()
        .map(String::from)
        .unwrap_or_else(|| v.to_string())
    })
    .filter(|s| !s.trim().is_empty());

  let lower = state_str.to_ascii_lowercase();
  let (dot, badge) = if matches!(
    lower.as_str(),
    "connected" | "ready" | "running" | "active" | "online" | "ok"
  ) {
    (StatusVariant::Success, BadgeVariant::Success)
  } else if matches!(
    lower.as_str(),
    "connecting" | "starting" | "restarting" | "pending" | "initializing"
  ) {
    (StatusVariant::Warning, BadgeVariant::Warning)
  } else if matches!(lower.as_str(), "error" | "failed" | "crashed" | "unhealthy") {
    (StatusVariant::Destructive, BadgeVariant::Destructive)
  } else {
    (StatusVariant::Neutral, BadgeVariant::Secondary)
  };

  (state_str, dot, badge, detail)
}

/// Unified Extensions Hub mounted at `NavSection::Extensions`.
#[component]
pub fn ExtensionsView() -> Element {
  let state = use_context::<AppState>();
  let locale = (state.locale)();
  let connected = state.client.read().is_some();
  let snap = state.snapshot.read().clone();
  let mut active_tab = use_signal(|| "plugins".to_string());
  let mut refreshing = use_signal(|| false);

  if !connected {
    return rsx! {
      div { class: "mx-auto max-w-2xl p-6",
        Empty {
          EmptyHeader {
            EmptyTitle { "{locale.t(CopyKey::CommonNotConnected)}" }
            EmptyDescription {
              {locale.pick(
                "插件、Skill 与 MCP 均托管在远端 DSH Server 上。请先在「服务器」页建立连接。",
                "Plugins, Skills, and MCP servers run on the remote DSH Server. Connect to a server in the Servers page first.",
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

  let enabled_bundles = snap.bundles.iter().filter(|b| b.enabled).count();
  let installed_bundles = snap.bundles.iter().filter(|b| b.installed).count();
  let mcp_count = snap.mcp_servers.len();

  rsx! {
    div { class: "mx-auto flex w-full max-w-5xl flex-col gap-5 p-4 sm:p-6",
      div { class: "flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between",
        div { class: "space-y-1",
          h1 { class: "text-xl font-semibold tracking-tight text-foreground",
            "{locale.t(CopyKey::ExtensionsHeading)}"
          }
          p { class: "text-sm text-muted-foreground",
            if locale == Locale::EnUs {
              "Manage remote server plugin bundles ({enabled_bundles} enabled / {installed_bundles} installed), trigger workspace Skills, and monitor MCP servers."
            } else {
              "管理远端服务端插件包（已启用 {enabled_bundles} / 已安装 {installed_bundles}）、触发工作区 Skill 与监控 MCP 服务。"
            }
          }
        }
        Button {
          variant: ButtonVariant::Outline,
          size: ButtonSize::Sm,
          loading: refreshing(),
          onclick: move |_| {
            let seq = *state.connection_seq.peek();
            refreshing.set(true);
            spawn(async move {
              refresh_snapshot(state, seq).await;
              refreshing.set(false);
            });
          },
          "{locale.t(CopyKey::ExtRefreshAll)}"
        }
      }

      Tabs {
        value: Some(active_tab()),
        on_value_change: move |next: String| active_tab.set(next),
        variant: TabsVariant::Underline,
        div { class: "w-full dsh-tabs-scroll",
          TabsList { class: "inline-flex w-max min-w-full sm:min-w-0",
            TabsTrigger { value: "plugins",
              span { class: "whitespace-nowrap", "{locale.t(CopyKey::ExtTabPlugins)} ({snap.bundles.len()})" }
            }
            TabsTrigger { value: "market",
              span { class: "whitespace-nowrap", "{locale.t(CopyKey::ExtTabMarket)}" }
            }
            TabsTrigger { value: "skills",
              span { class: "whitespace-nowrap", "{locale.t(CopyKey::ExtTabSkills)}" }
            }
            TabsTrigger { value: "mcp",
              span { class: "whitespace-nowrap", "{locale.t(CopyKey::ExtTabMcp)} ({mcp_count})" }
            }
          }
        }

        TabsContent { value: "plugins", class: "pt-4",
          PluginsTab {}
        }
        TabsContent { value: "market", class: "pt-4",
          MarketTab {}
        }
        TabsContent { value: "skills", class: "pt-4",
          SkillsTab {}
        }
        TabsContent { value: "mcp", class: "pt-4",
          McpTab {}
        }
      }
    }
  }
}

#[component]
fn PluginsTab() -> Element {
  let state = use_context::<AppState>();
  let locale = try_use_context::<AppState>()
    .map(|s| (s.locale)())
    .unwrap_or(Locale::ZhCn);
  let snap = state.snapshot.read().clone();

  let mut spec_input = use_signal(String::new);
  let mut inspecting = use_signal(|| false);
  let mut installing = use_signal(|| false);
  let mut inspect_result = use_signal(|| None::<String>);
  let mut last_change = use_signal(|| None::<String>);
  let mut action_error = use_signal(|| None::<String>);
  let mut busy_bundle = use_signal(|| None::<String>);

  let mut search_text = use_signal(String::new);
  let mut filter = use_signal(|| BundleFilter::All);

  let reload_plugins = move || {
    let seq = *state.connection_seq.peek();
    spawn(async move {
      refresh_snapshot(state, seq).await;
    });
  };

  let query = search_text.read().trim().to_ascii_lowercase();
  let filtered_bundles: Vec<_> = snap
    .bundles
    .iter()
    .filter(|b| match filter() {
      BundleFilter::All => true,
      BundleFilter::Enabled => b.enabled,
      BundleFilter::Installed => b.installed,
      BundleFilter::Official => b.official,
    })
    .filter(|b| {
      if query.is_empty() {
        return true;
      }
      b.name.to_ascii_lowercase().contains(&query)
        || b
          .description
          .as_deref()
          .is_some_and(|d| d.to_ascii_lowercase().contains(&query))
    })
    .cloned()
    .collect();

  rsx! {
    div { class: "space-y-5",
      // Remote Install Card
      Card { class: "shadow-none",
        CardHeader { class: "p-4 pb-2",
          CardTitle { class: "text-sm",
            {locale.pick("安装新插件包到远端服务端", "Install Plugin Bundle on Remote Server")}
          }
          CardDescription { class: "text-xs",
            {locale.pick(
              "输入 npm 包名（例如 @scope/dsh-plugin）、带版本 spec 或服务端可访问路径；安装与依赖均运行在远端 DSH Server。",
              "Enter an npm package name (e.g. @scope/dsh-plugin), versioned spec, or server-accessible path. Installation and dependencies run on the remote DSH Server.",
            )}
          }
        }
        CardContent { class: "p-4 pt-2 space-y-3",
          div { class: "flex flex-col gap-2 sm:flex-row",
            Input {
              size: InputSize::Sm,
              class: "dsh-mono flex-1",
              placeholder: locale.pick(
                "例如：@deepseek-ai/dsh-xxx 或 npm 包 spec...",
                "e.g. @deepseek-ai/dsh-xxx or npm package spec...",
              ),
              value: spec_input(),
              on_value_change: move |v: String| {
                spec_input.set(v);
                action_error.set(None);
              },
            }
            div { class: "flex items-center gap-2 shrink-0",
              Button {
                variant: ButtonVariant::Outline,
                size: ButtonSize::Sm,
                class: "whitespace-nowrap shrink-0",
                loading: inspecting(),
                disabled: spec_input.read().trim().is_empty() || installing(),
                onclick: move |_| {
                  let spec = spec_input.read().trim().to_string();
                  if spec.is_empty() {
                    return;
                  }
                  inspecting.set(true);
                  action_error.set(None);
                  inspect_result.set(None);
                  spawn(async move {
                    if let Some(client) = state.client.peek().clone() {
                      let loc = *state.locale.peek();
                      match client.inspect_plugin(spec).await {
                        Ok(val) => {
                          let pretty = serde_json::to_string_pretty(&val)
                            .unwrap_or_else(|_| val.to_string());
                          inspect_result.set(Some(pretty));
                        }
                        Err(err) => {
                          action_error.set(Some(format!(
                            "{}{err}",
                            loc.pick("预检插件失败：", "Plugin inspection failed: ")
                          )));
                        }
                      }
                    }
                    inspecting.set(false);
                  });
                },
                {locale.pick("预检 (Inspect)", "Inspect")}
              }
              Button {
                variant: ButtonVariant::Primary,
                size: ButtonSize::Sm,
                class: "whitespace-nowrap shrink-0",
                loading: installing(),
                disabled: spec_input.read().trim().is_empty() || inspecting(),
                onclick: move |_| {
                  let spec = spec_input.read().trim().to_string();
                  if spec.is_empty() {
                    return;
                  }
                  installing.set(true);
                  action_error.set(None);
                  last_change.set(None);
                  spawn(async move {
                    if let Some(client) = state.client.peek().clone() {
                      let loc = *state.locale.peek();
                      let opts = InstallBundleOptions {
                        enabled: Some(true),
                        request_id: Some(format!("install-{}", Uuid::new_v4())),
                        ..InstallBundleOptions::default()
                      };
                      match client.install_bundle(spec, Some(opts)).await {
                        Ok(res) => {
                          let summary = format_change_result(&res, loc);
                          last_change.set(Some(summary.clone()));
                          spec_input.set(String::new());
                          state.notify(
                            BannerKind::Success,
                            format!("{}{summary}", loc.pick("安装完成：", "Installed: ")),
                          );
                          reload_plugins();
                        }
                        Err(err) => {
                          action_error.set(Some(format!(
                            "{}{err}",
                            loc.pick("安装插件失败：", "Failed to install plugin: ")
                          )));
                        }
                      }
                    }
                    installing.set(false);
                  });
                },
                {locale.pick("安装到服务端", "Install on Server")}
              }
            }
          }

          if let Some(err) = action_error.read().clone() {
            Alert { variant: AlertVariant::Destructive, style: AlertStyle::Soft, class: "p-3",
              AlertDescription { class: "text-xs break-all", "{err}" }
            }
          }
          if let Some(msg) = last_change.read().clone() {
            Alert { variant: AlertVariant::Success, style: AlertStyle::Soft, class: "p-3",
              AlertDescription { class: "text-xs break-all", "{msg}" }
            }
          }
          if let Some(inspected) = inspect_result.read().clone() {
            div { class: "space-y-1.5",
              div { class: "flex items-center justify-between text-xs text-muted-foreground",
                span { {locale.pick("插件预检结果", "Inspection Result")} }
                Button {
                  variant: ButtonVariant::Link,
                  size: ButtonSize::Xs,
                  onclick: move |_| inspect_result.set(None),
                  "{locale.t(CopyKey::WbCollapse)}"
                }
              }
              pre { class: "max-h-56 overflow-auto rounded-md border border-border bg-muted/40 p-3 dsh-mono text-xs text-foreground whitespace-pre-wrap break-words",
                "{inspected}"
              }
            }
          }
        }
      }

      // Live install/manager event logs streamed via `$events`
      if !snap.plugin_logs.is_empty() {
        Collapsible { default_open: true, class: "rounded-md border border-border bg-card p-3",
          CollapsibleTrigger { class: "w-full text-xs",
            span { class: "font-semibold",
              "{locale.pick(\"服务端插件事件日志\", \"Server Plugin Event Log\")} ({snap.plugin_logs.len()})"
            }
            span { class: "text-muted-foreground", {locale.pick("展开 / 收起", "Toggle")} }
          }
          CollapsibleContent { class: "pt-2 space-y-2",
            pre { class: "max-h-48 overflow-auto rounded bg-muted/40 p-2.5 dsh-mono text-[11px] text-foreground whitespace-pre-wrap break-all",
              "{snap.plugin_logs.join(\"\\n\")}"
            }
            div { class: "flex justify-end",
              Button {
                variant: ButtonVariant::Ghost,
                size: ButtonSize::Xs,
                onclick: move |_| {
                  let mut s = state.snapshot;
                  s.write().plugin_logs.clear();
                },
                {locale.pick("清空日志", "Clear Logs")}
              }
            }
          }
        }
      }

      // Filter & Search bar for Bundles
      div { class: "flex flex-col gap-2 sm:flex-row sm:items-center sm:justify-between",
        div { class: "flex flex-wrap items-center gap-1.5",
          for (mode, label) in [
            (BundleFilter::All, locale.pick("全部", "All")),
            (BundleFilter::Enabled, locale.pick("已启用", "Enabled")),
            (BundleFilter::Installed, locale.pick("已安装", "Installed")),
            (BundleFilter::Official, locale.pick("官方内置", "Official")),
          ] {
            Button {
              variant: if filter() == mode { ButtonVariant::Primary } else { ButtonVariant::Outline },
              size: ButtonSize::Xs,
              class: "whitespace-nowrap shrink-0",
              onclick: move |_| filter.set(mode),
              "{label}"
            }
          }
        }
        div { class: "w-full sm:w-64",
          Input {
            size: InputSize::Sm,
            placeholder: locale.pick("筛选插件包名称或说明...", "Filter bundles by name or description..."),
            value: search_text(),
            on_value_change: move |v: String| search_text.set(v),
          }
        }
      }

      // Bundles Grid
      if filtered_bundles.is_empty() {
        Empty {
          EmptyHeader {
            EmptyTitle { {locale.pick("没有匹配的插件包", "No matching plugin bundles")} }
            EmptyDescription {
              {locale.pick("尝试切换筛选条件或输入其他关键词。", "Try switching filters or entering a different keyword.")}
            }
          }
        }
      } else {
        div { class: "grid gap-3",
          for bundle in filtered_bundles {
            {
              let b_name_toggle = bundle.name.clone();
              let b_name_remove = bundle.name.clone();
              let is_busy = busy_bundle.read().as_deref() == Some(bundle.name.as_str());
              let can_toggle = bundle.optional && bundle.read_only_reason.is_none() && !is_busy;
              rsx! {
                Card { key: "{bundle.name}", class: "shadow-none",
                  CardContent { class: "p-4 space-y-2.5",
                    div { class: "flex flex-col gap-3 sm:flex-row sm:items-start sm:justify-between",
                      div { class: "min-w-0 space-y-1",
                        div { class: "flex flex-wrap items-center gap-2",
                          span { class: "font-semibold text-sm text-foreground dsh-mono", "{bundle.name}" }
                          if let Some(ver) = &bundle.version {
                            Badge { variant: BadgeVariant::Outline, style: BadgeStyle::Outline, size: BadgeSize::Xs, "v{ver}" }
                          }
                          if bundle.official {
                            Badge { variant: BadgeVariant::Info, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                              {locale.pick("官方", "Official")}
                            }
                          }
                          if bundle.installed {
                            Badge { variant: BadgeVariant::Success, style: BadgeStyle::Soft, size: BadgeSize::Xs,
                              {locale.pick("已安装", "Installed")}
                            }
                          } else {
                            Badge { variant: BadgeVariant::Secondary, style: BadgeStyle::Soft, size: BadgeSize::Xs, "{bundle.availability}" }
                          }
                          if !bundle.optional {
                            Badge { variant: BadgeVariant::Secondary, style: BadgeStyle::Outline, size: BadgeSize::Xs,
                              {locale.pick("核心必选", "Required")}
                            }
                          }
                        }
                        if let Some(desc) = &bundle.description
                          && !desc.trim().is_empty()
                        {
                          p { class: "text-xs text-muted-foreground", "{desc}" }
                        }
                        if let Some(ro) = &bundle.read_only_reason {
                          p { class: "text-[11px] text-muted-foreground",
                            {locale.pick("只读原因：", "Read-only reason: ")}
                            "{ro}"
                          }
                        }
                      }

                      div { class: "flex items-center gap-2.5 shrink-0",
                        if bundle.removable {
                          Button {
                            variant: ButtonVariant::Ghost,
                            size: ButtonSize::Xs,
                            class: "whitespace-nowrap shrink-0 text-destructive hover:text-destructive",
                            disabled: is_busy,
                            onclick: move |_| {
                              let target = b_name_remove.clone();
                              busy_bundle.set(Some(target.clone()));
                              action_error.set(None);
                              spawn(async move {
                                if let Some(client) = state.client.peek().clone() {
                                  let loc = *state.locale.peek();
                                  match client.remove_bundle(target).await {
                                    Ok(res) => {
                                      state.notify(
                                        BannerKind::Success,
                                        format!(
                                          "{}{}",
                                          loc.pick("已移除：", "Removed: "),
                                          format_change_result(&res, loc)
                                        ),
                                      );
                                      reload_plugins();
                                    }
                                    Err(err) => {
                                      action_error.set(Some(format!(
                                        "{}{err}",
                                        loc.pick("移除插件失败：", "Failed to remove plugin: ")
                                      )));
                                    }
                                  }
                                }
                                busy_bundle.set(None);
                              });
                            },
                            {locale.pick("卸载", "Uninstall")}
                          }
                        }
                        div { class: "flex items-center gap-1.5",
                          span { class: "text-xs text-muted-foreground whitespace-nowrap",
                            {if bundle.enabled { locale.pick("启用", "Enabled") } else { locale.pick("停用", "Disabled") }}
                          }
                          Switch {
                            size: SwitchSize::Sm,
                            checked: bundle.enabled,
                            disabled: !can_toggle,
                            on_checked_change: move |next: bool| {
                              let target = b_name_toggle.clone();
                              busy_bundle.set(Some(target.clone()));
                              action_error.set(None);
                              spawn(async move {
                                if let Some(client) = state.client.peek().clone() {
                                  let loc = *state.locale.peek();
                                  match client.set_bundle_enabled(target, next).await {
                                    Ok(res) => {
                                      state.notify(
                                        BannerKind::Success,
                                        format_change_result(&res, loc),
                                      );
                                      reload_plugins();
                                    }
                                    Err(err) => {
                                      action_error.set(Some(format!(
                                        "{}{err}",
                                        loc.pick("切换插件状态失败：", "Failed to toggle plugin state: ")
                                      )));
                                    }
                                  }
                                }
                                busy_bundle.set(None);
                              });
                            },
                          }
                        }
                      }
                    }

                    if !bundle.rows.is_empty() {
                      Collapsible { default_open: false,
                        CollapsibleTrigger { class: "text-xs text-muted-foreground",
                          span {
                            if locale == Locale::EnUs {
                              if bundle.rows.len() == 1 {
                                "Contains 1 Cordis plugin module"
                              } else {
                                "Contains {bundle.rows.len()} Cordis plugin modules"
                              }
                            } else {
                              "包含 {bundle.rows.len()} 个 Cordis 插件模块"
                            }
                          }
                        }
                        CollapsibleContent { class: "pt-1.5",
                          div { class: "flex flex-wrap gap-1.5",
                            for row in bundle.rows.iter() {
                              Badge {
                                key: "{row.row_id}",
                                variant: BadgeVariant::Secondary,
                                style: BadgeStyle::Soft,
                                size: BadgeSize::Xs,
                                class: "dsh-mono",
                                "{row.module_name}"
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

      // Runtime Host Plugin Inventory summary (`pluginInventory/list`)
      if let Some(inv) = &snap.plugin_inventory {
        {
          let total = inv.entries.len();
          let active_cnt = inv
            .entries
            .iter()
            .filter(|e| e.fiber_phase.as_deref() == Some("active"))
            .count();
          let diag_entries: Vec<_> = inv
            .entries
            .iter()
            .filter(|e| e.diagnostic.is_some())
            .cloned()
            .collect();
          rsx! {
            Separator {}
            Collapsible { default_open: !diag_entries.is_empty(), class: "rounded-md border border-border bg-muted/30 p-3",
              CollapsibleTrigger { class: "w-full text-xs",
                span { class: "font-medium text-foreground",
                  if locale == Locale::EnUs {
                    "Live server plugin inventory: {active_cnt}/{total} active (diagnostics: {diag_entries.len()})"
                  } else {
                    "服务端实时插件清单：{active_cnt}/{total} active（异常诊断：{diag_entries.len()}）"
                  }
                }
                span { class: "text-muted-foreground", {locale.pick("展开", "Expand")} }
              }
              CollapsibleContent { class: "pt-2 space-y-2",
                if !diag_entries.is_empty() {
                  for d in diag_entries {
                    Alert {
                      key: "{d.entry_id}",
                      variant: AlertVariant::Warning,
                      style: AlertStyle::Soft,
                      class: "p-2.5",
                      AlertTitle { class: "text-xs dsh-mono", "{d.entry_id} ({d.module_name})" }
                      AlertDescription { class: "text-xs", "{d.diagnostic.as_deref().unwrap_or_default()}" }
                    }
                  }
                }
                div { class: "max-h-48 overflow-y-auto grid grid-cols-1 gap-1 sm:grid-cols-2",
                  for entry in inv.entries.iter() {
                    div {
                      key: "{entry.entry_id}",
                      class: "flex items-center justify-between gap-2 rounded bg-background/80 px-2 py-1 text-[11px]",
                      span { class: "truncate dsh-mono text-foreground", "{entry.entry_id}" }
                      Badge {
                        variant: if entry.fiber_phase.as_deref() == Some("active") {
                          BadgeVariant::Success
                        } else {
                          BadgeVariant::Secondary
                        },
                        style: BadgeStyle::Soft,
                        size: BadgeSize::Xs,
                        "{entry.fiber_phase.as_deref().unwrap_or(\"disabled\")}"
                      }
                    }
                  }
                }
              }
            }
          }
        }
      }

      // Per-plugin entry toggle list (`pluginManager/listPlugins` + `setPluginEnabled`)
      PerPluginTogglesSection {}
    }
  }
}

#[component]
fn PerPluginTogglesSection() -> Element {
  let state = use_context::<AppState>();
  let locale = try_use_context::<AppState>()
    .map(|s| (s.locale)())
    .unwrap_or(Locale::ZhCn);
  let conn_seq = (state.connection_seq)();
  let mut plugins = use_signal(Vec::<PluginEntryInfo>::new);
  let mut filter = use_signal(String::new);
  let mut loading = use_signal(|| false);
  let mut busy_id = use_signal(|| None::<String>);

  let mut load_entries = move || {
    loading.set(true);
    spawn(async move {
      if let Some(client) = state.client.peek().clone()
        && let Ok(list) = client.list_profile_plugins().await
      {
        plugins.set(list);
      }
      loading.set(false);
    });
  };

  use_effect(use_reactive(&conn_seq, move |_| {
    load_entries();
  }));

  let q = filter.read().trim().to_ascii_lowercase();
  let filtered: Vec<PluginEntryInfo> = plugins
    .read()
    .iter()
    .filter(|p| {
      q.is_empty()
        || p.entry_id.to_ascii_lowercase().contains(&q)
        || p
          .module_name
          .as_deref()
          .is_some_and(|m| m.to_ascii_lowercase().contains(&q))
    })
    .cloned()
    .collect();

  rsx! {
    Collapsible { default_open: false, class: "rounded-md border border-border bg-muted/20 p-3",
      CollapsibleTrigger { class: "w-full text-xs",
        span { class: "font-medium text-foreground",
          if locale == Locale::EnUs {
            "Per-plugin toggles (pluginManager/listPlugins · {plugins.read().len()} total)"
          } else {
            "单插件精细开关（pluginManager/listPlugins · 共 {plugins.read().len()} 项）"
          }
        }
        span { class: "text-muted-foreground", {locale.pick("展开 / 收起", "Toggle")} }
      }
      CollapsibleContent { class: "pt-3 space-y-2.5",
        div { class: "flex items-center gap-2",
          div { class: "flex-1",
            Input {
              size: InputSize::Sm,
              placeholder: locale.pick("筛选单插件 ID 或模块名...", "Filter by plugin ID or module name..."),
              value: filter(),
              on_value_change: move |v: String| filter.set(v),
            }
          }
          Button {
            variant: ButtonVariant::Outline,
            size: ButtonSize::Xs,
            class: "whitespace-nowrap shrink-0",
            loading: loading(),
            onclick: move |_| load_entries(),
            "{locale.t(CopyKey::CommonRefresh)}"
          }
        }

        div { class: "max-h-72 space-y-1 overflow-y-auto pr-1",
          for entry in filtered.iter() {
            {
              let pid = entry.entry_id.clone();
              let is_busy = busy_id.read().as_deref() == Some(entry.entry_id.as_str());
              let can_toggle = entry.read_only_reason.is_none() && !is_busy;
              let display_mod = entry
                .module_name
                .as_deref()
                .unwrap_or(&entry.entry_id);
              rsx! {
                div {
                  key: "{entry.entry_id}",
                  class: "flex items-center justify-between gap-2 rounded border border-border/70 bg-background px-2.5 py-1.5 text-xs",
                  div { class: "min-w-0",
                    div { class: "truncate dsh-mono font-medium text-foreground", "{display_mod}" }
                    div { class: "truncate dsh-mono text-[10px] text-muted-foreground",
                      "id: {entry.entry_id}"
                      if let Some(phase) = &entry.fiber_phase {
                        " · {phase}"
                      }
                      if let Some(ro) = &entry.read_only_reason {
                        {locale.pick(" · 只读: ", " · read-only: ")}
                        "{ro}"
                      }
                    }
                  }
                  Switch {
                    size: SwitchSize::Sm,
                    checked: entry.enabled,
                    disabled: !can_toggle,
                    on_checked_change: move |next: bool| {
                      let target = pid.clone();
                      busy_id.set(Some(target.clone()));
                      spawn(async move {
                        if let Some(client) = state.client.peek().clone() {
                          let loc = *state.locale.peek();
                          match client.set_plugin_enabled(target.clone(), next).await {
                            Ok(res) => {
                              state.notify(
                                BannerKind::Success,
                                format_change_result(&res, loc),
                              );
                              load_entries();
                            }
                            Err(err) => {
                              let msg = if loc == Locale::EnUs {
                                format!("Failed to toggle plugin {target}: {err}")
                              } else {
                                format!("切换插件 {target} 失败：{err}")
                              };
                              state.notify(BannerKind::Error, msg);
                            }
                          }
                        }
                        busy_id.set(None);
                      });
                    },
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

#[component]
fn SkillsTab() -> Element {
  let state = use_context::<AppState>();
  let locale = try_use_context::<AppState>()
    .map(|s| (s.locale)())
    .unwrap_or(Locale::ZhCn);
  let snap = state.snapshot.read().clone();
  let mut selected_sid = use_signal(|| {
    snap
      .active_session_id
      .clone()
      .or_else(|| snap.sessions.first().map(|s| s.session_id.clone()))
      .unwrap_or_default()
  });
  let mut skills = use_signal(Vec::<SkillEntry>::new);
  let mut loading = use_signal(|| false);
  let mut error_msg = use_signal(|| None::<String>);
  let mut search = use_signal(String::new);

  let mut load_skills = move |sid: String| {
    if sid.is_empty() {
      skills.set(Vec::new());
      return;
    }
    loading.set(true);
    error_msg.set(None);
    spawn(async move {
      if let Some(client) = state.client.peek().clone() {
        let loc = *state.locale.peek();
        match client.list_skills(sid).await {
          Ok(res) => skills.set(res.skills),
          Err(err) => error_msg.set(Some(format!(
            "{}{err}",
            loc.pick("读取 Skill 目录失败：", "Failed to load Skills catalog: ")
          ))),
        }
      }
      loading.set(false);
    });
  };

  let sid_now = selected_sid();
  use_effect(use_reactive((&sid_now,), move |(sid,)| {
    load_skills(sid);
  }));

  if snap.sessions.is_empty() {
    return rsx! {
      Empty {
        EmptyHeader {
          EmptyTitle { {locale.pick("暂无会话作用域", "No active session scope")} }
          EmptyDescription {
            {locale.pick(
              "Skills 按会话所在远端工作区动态发现（例如 .dsh/skills/*/SKILL.md）。请先创建一个会话。",
              "Skills are discovered dynamically from the session's remote workspace (e.g. .dsh/skills/*/SKILL.md). Create a session first.",
            )}
          }
        }
        EmptyActions {
          Button {
            size: ButtonSize::Sm,
            onclick: move |_| {
              let mut nav = state.nav;
              nav.set(NavSection::Chat);
            },
            {locale.pick("前往会话页创建", "Go to Sessions")}
          }
        }
      }
    };
  }

  let q = search.read().trim().to_ascii_lowercase();
  let filtered: Vec<_> = skills
    .read()
    .iter()
    .filter(|s| {
      if q.is_empty() {
        return true;
      }
      s.name.to_ascii_lowercase().contains(&q)
        || s.description.to_ascii_lowercase().contains(&q)
        || s
          .when_to_use
          .as_deref()
          .is_some_and(|w| w.to_ascii_lowercase().contains(&q))
    })
    .cloned()
    .collect();

  rsx! {
    div { class: "space-y-4",
      div { class: "flex flex-col gap-2 sm:flex-row sm:items-center sm:justify-between",
        div { class: "flex items-center gap-2 sm:w-80",
          NativeSelect {
            size: NativeSelectSize::Sm,
            "aria-label": locale.pick("选择会话以发现 Skills", "Select session to discover Skills"),
            on_value_change: move |sid: String| selected_sid.set(sid),
            for s in snap.sessions.iter() {
              NativeSelectOption {
                key: "{s.session_id}",
                value: s.session_id.clone(),
                selected: sid_now == s.session_id,
                "{session_display_title(s)}"
              }
            }
          }
          Button {
            variant: ButtonVariant::Outline,
            size: ButtonSize::Xs,
            class: "whitespace-nowrap shrink-0",
            loading: loading(),
            onclick: move |_| load_skills(selected_sid()),
            "{locale.t(CopyKey::CommonRefresh)}"
          }
        }
        div { class: "w-full sm:w-64",
          Input {
            size: InputSize::Sm,
            placeholder: locale.pick("筛选 Skill 名称或用途...", "Filter Skills by name or usage..."),
            value: search(),
            on_value_change: move |v: String| search.set(v),
          }
        }
      }

      if let Some(err) = error_msg.read().clone() {
        Alert { variant: AlertVariant::Destructive, style: AlertStyle::Soft, class: "p-3",
          AlertDescription { class: "text-xs", "{err}" }
        }
      }

      if filtered.is_empty() && !loading() {
        Empty {
          EmptyHeader {
            EmptyTitle { {locale.pick("当前会话未发现匹配 Skill", "No matching Skills found for this session")} }
            EmptyDescription {
              {locale.pick(
                "可在远端工作区 .dsh/skills/<name>/SKILL.md 或服务端全局技能目录添加 Skill。",
                "Add Skills under .dsh/skills/<name>/SKILL.md in the remote workspace or in the server's global skills directory.",
              )}
            }
          }
        }
      } else {
        div { class: "grid gap-3",
          for skill in filtered {
            {
              let name_insert = skill.name.clone();
              let name_run = skill.name.clone();
              let sid_insert = selected_sid();
              let sid_run = selected_sid();
              rsx! {
                Card { key: "{skill.name}", class: "shadow-none",
                  CardContent { class: "p-4 flex flex-col gap-3 sm:flex-row sm:items-start sm:justify-between",
                    div { class: "min-w-0 space-y-1.5",
                      div { class: "flex flex-wrap items-center gap-2",
                        span { class: "font-semibold text-sm text-foreground dsh-mono", "/{skill.name}" }
                        Badge {
                          variant: if skill.model_invocable { BadgeVariant::Success } else { BadgeVariant::Secondary },
                          style: BadgeStyle::Soft,
                          size: BadgeSize::Xs,
                          {if skill.model_invocable {
                            locale.pick("模型可自动调用", "Model-invocable")
                          } else {
                            locale.pick("仅手动触发", "Manual only")
                          }}
                        }
                      }
                      p { class: "text-xs text-foreground", "{skill.description}" }
                      if let Some(when) = &skill.when_to_use
                        && !when.trim().is_empty()
                      {
                        p { class: "text-xs text-muted-foreground",
                          {locale.pick("适用场景：", "When to use: ")}
                          "{when}"
                        }
                      }
                      if let Some(path) = &skill.path {
                        div { class: "text-[11px] text-muted-foreground dsh-mono break-all", "{path}" }
                      }
                    }

                    div { class: "flex flex-wrap items-center gap-1.5 shrink-0",
                      Button {
                        variant: ButtonVariant::Outline,
                        size: ButtonSize::Xs,
                        class: "whitespace-nowrap shrink-0",
                        onclick: move |_| {
                          let loc = *state.locale.peek();
                          let mut s = state.snapshot;
                          s.write().active_session_id = Some(sid_insert.clone());
                          state.set_draft_for_session(Some(&sid_insert), format!("/{name_insert} "));
                          let mut nav = state.nav;
                          nav.set(NavSection::Chat);
                          let msg = if loc == Locale::EnUs {
                            format!("Inserted /{name_insert} into the session composer; add arguments and send.")
                          } else {
                            format!("已将 /{name_insert} 填入会话输入框，可补充参数后发送")
                          };
                          state.notify(BannerKind::Info, msg);
                        },
                        {locale.pick("填入输入框", "Insert into Composer")}
                      }
                      Button {
                        variant: ButtonVariant::Primary,
                        size: ButtonSize::Xs,
                        class: "whitespace-nowrap shrink-0",
                        onclick: move |_| {
                          let sid = sid_run.clone();
                          let skill_cmd = format!("/{name_run}");
                          let mut s = state.snapshot;
                          s.write().active_session_id = Some(sid.clone());
                          let mut nav = state.nav;
                          nav.set(NavSection::Chat);
                          spawn(async move {
                            if let Some(client) = state.client.peek().clone() {
                              let loc = *state.locale.peek();
                              let req = SessionPromptRequest {
                                request_id: format!("skill-{}", Uuid::new_v4()),
                                session_id: sid,
                                mode: PromptMode::Queue,
                                content: vec![PromptContentPart::text(skill_cmd.clone())],
                                client_time_zone: None,
                              };
                              match client.prompt_session(req).await {
                                Ok(_) => {
                                  let msg = if loc == Locale::EnUs {
                                    format!("Triggered {skill_cmd} in the current session")
                                  } else {
                                    format!("已向当前会话触发 {skill_cmd}")
                                  };
                                  state.notify(BannerKind::Success, msg);
                                }
                                Err(err) => {
                                  let msg = if loc == Locale::EnUs {
                                    format!("Failed to trigger {skill_cmd}: {err}")
                                  } else {
                                    format!("触发 {skill_cmd} 失败：{err}")
                                  };
                                  state.notify(BannerKind::Error, msg);
                                }
                              }
                            }
                          });
                        },
                        {locale.pick("直接触发", "Run Now")}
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

#[derive(Debug, Clone, PartialEq, Eq)]
struct McpServerFormDraft {
  editing_existing: bool,
  name: String,
  transport: String,
  command: String,
  args_text: String,
  cwd: String,
  env_text: String,
  url: String,
  headers_text: String,
  enabled: bool,
  tool_loading: String,
  startup_timeout_ms: String,
  tool_call_timeout_ms: String,
}

impl Default for McpServerFormDraft {
  fn default() -> Self {
    Self {
      editing_existing: false,
      name: String::new(),
      transport: "stdio".to_string(),
      command: String::new(),
      args_text: String::new(),
      cwd: String::new(),
      env_text: String::new(),
      url: String::new(),
      headers_text: String::new(),
      enabled: true,
      tool_loading: "eager".to_string(),
      startup_timeout_ms: "30000".to_string(),
      tool_call_timeout_ms: String::new(),
    }
  }
}

impl McpServerFormDraft {
  fn from_settings_value(name: &str, value: &Value) -> Self {
    let transport = value
      .get("transport")
      .and_then(Value::as_str)
      .unwrap_or("stdio")
      .to_string();
    let command = value
      .get("command")
      .and_then(Value::as_str)
      .unwrap_or("")
      .to_string();
    let args_text = value
      .get("args")
      .and_then(Value::as_array)
      .map(|arr| {
        arr
          .iter()
          .filter_map(Value::as_str)
          .collect::<Vec<_>>()
          .join("\n")
      })
      .unwrap_or_default();
    let cwd = value
      .get("cwd")
      .and_then(Value::as_str)
      .unwrap_or("")
      .to_string();
    let env_text = format_kv_map(value.get("env"), "=");
    let url = value
      .get("url")
      .and_then(Value::as_str)
      .unwrap_or("")
      .to_string();
    let headers_text = format_kv_map(value.get("headers"), ": ");
    let enabled = value
      .get("enabled")
      .and_then(Value::as_bool)
      .unwrap_or(true);
    let tool_loading = value
      .get("toolLoading")
      .and_then(Value::as_str)
      .unwrap_or("eager")
      .to_string();
    let startup_timeout_ms = value
      .get("startupTimeoutMs")
      .and_then(Value::as_u64)
      .unwrap_or(30_000)
      .to_string();
    let tool_call_timeout_ms = value
      .get("toolCallTimeoutMs")
      .and_then(Value::as_u64)
      .map(|v| v.to_string())
      .unwrap_or_default();

    Self {
      editing_existing: true,
      name: name.to_string(),
      transport,
      command,
      args_text,
      cwd,
      env_text,
      url,
      headers_text,
      enabled,
      tool_loading,
      startup_timeout_ms,
      tool_call_timeout_ms,
    }
  }

  #[cfg(test)]
  fn to_entry_json(&self) -> Result<(String, Value), String> {
    self.to_entry_json_for(Locale::ZhCn)
  }

  fn to_entry_json_for(&self, locale: Locale) -> Result<(String, Value), String> {
    let name = self.name.trim();
    if name.is_empty() {
      return Err(locale.pick("服务名称不能为空", "Server name cannot be empty").to_string());
    }
    if name.chars().any(|ch| ch.is_whitespace() || ch == '/' || ch == '\\' || ch == '\0') {
      return Err(
        locale
          .pick(
            "服务名称不能包含空白或路径分隔符",
            "Server name cannot contain whitespace or path separators",
          )
          .to_string(),
      );
    }

    let startup_ms: u64 = self
      .startup_timeout_ms
      .trim()
      .parse()
      .map_err(|_| {
        locale
          .pick(
            "启动超时必须是正整数（毫秒）",
            "Startup timeout must be a positive integer (ms)",
          )
          .to_string()
      })?;
    if startup_ms == 0 || startup_ms > 2_147_483_647 {
      return Err(
        locale
          .pick(
            "启动超时需在 1 ~ 2147483647 毫秒之间",
            "Startup timeout must be between 1 and 2,147,483,647 ms",
          )
          .to_string(),
      );
    }

    let tool_call_ms = if self.tool_call_timeout_ms.trim().is_empty() {
      None
    } else {
      let parsed: u64 = self
        .tool_call_timeout_ms
        .trim()
        .parse()
        .map_err(|_| {
          locale
            .pick(
              "单次工具超时必须是正整数（毫秒）",
              "Tool call timeout must be a positive integer (ms)",
            )
            .to_string()
        })?;
      if parsed == 0 || parsed > 2_147_483_647 {
        return Err(
          locale
            .pick(
              "单次工具超时需在 1 ~ 2147483647 毫秒之间",
              "Tool call timeout must be between 1 and 2,147,483,647 ms",
            )
            .to_string(),
        );
      }
      Some(parsed)
    };

    let tool_loading = if self.tool_loading == "on-demand" {
      "on-demand"
    } else {
      "eager"
    };

    let mut obj = Map::new();
    obj.insert("enabled".to_string(), Value::Bool(self.enabled));
    obj.insert(
      "toolLoading".to_string(),
      Value::String(tool_loading.to_string()),
    );
    obj.insert(
      "startupTimeoutMs".to_string(),
      Value::Number(startup_ms.into()),
    );
    if let Some(ms) = tool_call_ms {
      obj.insert("toolCallTimeoutMs".to_string(), Value::Number(ms.into()));
    }

    match self.transport.as_str() {
      "stdio" => {
        let command = self.command.trim();
        if command.is_empty() {
          return Err(
            locale
              .pick(
                "stdio 传输必须填写启动命令（command）",
                "Command is required for stdio transport",
              )
              .to_string(),
          );
        }
        let args: Vec<Value> = self
          .args_text
          .lines()
          .map(str::trim)
          .filter(|line| !line.is_empty())
          .map(|line| Value::String(line.to_string()))
          .collect();
        let env_map = parse_kv_lines_for(&self.env_text, false, locale)?;
        obj.insert("transport".to_string(), Value::String("stdio".to_string()));
        obj.insert("command".to_string(), Value::String(command.to_string()));
        obj.insert("args".to_string(), Value::Array(args));
        obj.insert("env".to_string(), Value::Object(env_map));
        obj.insert(
          "cwd".to_string(),
          Value::String(self.cwd.trim().to_string()),
        );
      }
      "streamable-http" => {
        let url = self.url.trim();
        if url.is_empty()
          || (!url.starts_with("http://") && !url.starts_with("https://"))
        {
          return Err(
            locale
              .pick(
                "streamable-http 传输必须填写合法的 http:// 或 https:// URL",
                "A valid http:// or https:// URL is required for streamable-http transport",
              )
              .to_string(),
          );
        }
        let headers_map = parse_kv_lines_for(&self.headers_text, true, locale)?;
        obj.insert(
          "transport".to_string(),
          Value::String("streamable-http".to_string()),
        );
        obj.insert("url".to_string(), Value::String(url.to_string()));
        obj.insert("headers".to_string(), Value::Object(headers_map));
      }
      other => {
        return Err(format!(
          "{}{other}",
          locale.pick("不支持的 MCP 传输类型：", "Unsupported MCP transport: ")
        ));
      }
    }

    Ok((name.to_string(), Value::Object(obj)))
  }
}

fn format_kv_map(val: Option<&Value>, sep: &str) -> String {
  let Some(map) = val.and_then(Value::as_object) else {
    return String::new();
  };
  let mut keys: Vec<&String> = map.keys().collect();
  keys.sort();
  keys
    .into_iter()
    .filter_map(|k| map.get(k).and_then(Value::as_str).map(|v| format!("{k}{sep}{v}")))
    .collect::<Vec<_>>()
    .join("\n")
}

fn parse_kv_lines_for(
  raw: &str,
  allow_colon: bool,
  locale: Locale,
) -> Result<Map<String, Value>, String> {
  let mut out = Map::new();
  for (idx, line) in raw.lines().enumerate() {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
      continue;
    }
    let split = if allow_colon {
      let colon = trimmed.find(':');
      let eq = trimmed.find('=');
      match (colon, eq) {
        (Some(c), Some(e)) => {
          if c < e {
            Some((&trimmed[..c], &trimmed[c + 1..]))
          } else {
            Some((&trimmed[..e], &trimmed[e + 1..]))
          }
        }
        (Some(c), None) => Some((&trimmed[..c], &trimmed[c + 1..])),
        (None, Some(e)) => Some((&trimmed[..e], &trimmed[e + 1..])),
        (None, None) => None,
      }
    } else {
      trimmed.split_once('=')
    };
    let Some((raw_k, raw_v)) = split else {
      let hint = if allow_colon {
        locale.pick("Header-Name: Value 或 KEY=VALUE", "Header-Name: Value or KEY=VALUE")
      } else {
        "KEY=VALUE"
      };
      let msg = if locale == Locale::EnUs {
        format!("Invalid format on line {}, expected {hint}", idx + 1)
      } else {
        format!("第 {} 行格式无效，需使用 {hint}", idx + 1)
      };
      return Err(msg);
    };
    let key = raw_k.trim();
    if key.is_empty() {
      let msg = if locale == Locale::EnUs {
        format!("Key cannot be empty on line {}", idx + 1)
      } else {
        format!("第 {} 行键名不能为空", idx + 1)
      };
      return Err(msg);
    }
    out.insert(key.to_string(), Value::String(raw_v.trim().to_string()));
  }
  Ok(out)
}

#[derive(Debug, Clone, Default)]
struct McpSettingsState {
  revision: Option<u64>,
  servers: BTreeMap<String, Value>,
}

fn extract_mcp_settings(resp: &dsh_client_rs::SettingsDescribeValue) -> McpSettingsState {
  let Some(ns) = resp.namespaces.iter().find(|n| n.ns == "mcp-manager") else {
    return McpSettingsState::default();
  };
  let mut servers = BTreeMap::new();
  if let Some(map) = ns.value.get("servers").and_then(Value::as_object) {
    for (k, v) in map {
      servers.insert(k.clone(), v.clone());
    }
  }
  McpSettingsState {
    revision: Some(ns.revision),
    servers,
  }
}

#[component]
fn McpTab() -> Element {
  let state = use_context::<AppState>();
  let locale = try_use_context::<AppState>()
    .map(|s| (s.locale)())
    .unwrap_or(Locale::ZhCn);
  let conn_seq = (state.connection_seq)();
  let snap = state.snapshot.read().clone();
  let probe_results = use_signal(HashMap::<String, String>::new);
  let busy_name = use_signal(|| None::<String>);
  let mut settings_state = use_signal(McpSettingsState::default);
  let mut loading_settings = use_signal(|| false);
  let mut editor_open = use_signal(|| false);
  let mut editor_draft = use_signal(McpServerFormDraft::default);
  let mut delete_target = use_signal(|| None::<String>);
  let mut saving = use_signal(|| false);
  let mut form_error = use_signal(|| None::<String>);

  let mut reload_mcp_settings = move || {
    loading_settings.set(true);
    spawn(async move {
      if let Some(client) = state.client.peek().clone() {
        let loc = *state.locale.peek();
        match client.describe_settings().await {
          Ok(desc) => settings_state.set(extract_mcp_settings(&desc)),
          Err(err) => state.notify(
            BannerKind::Error,
            format!("{}{err}", loc.pick("读取 MCP 配置失败：", "Failed to load MCP configuration: ")),
          ),
        }
      }
      loading_settings.set(false);
    });
  };

  use_effect(use_reactive(&conn_seq, move |_| {
    reload_mcp_settings();
  }));

  let cfg_state = settings_state.read().clone();
  let online_count = snap
    .mcp_servers
    .iter()
    .filter(|m| parse_mcp_status(&m.status).1 == StatusVariant::Success)
    .count();

  // Merge live views from `mcpManager/watch` with any configured entries from Settings.
  let mut live_by_name: HashMap<String, McpManagedServerView> = HashMap::new();
  for view in snap.mcp_servers.iter() {
    live_by_name.insert(view.name.clone(), view.clone());
  }
  let mut all_names: Vec<String> = snap.mcp_servers.iter().map(|s| s.name.clone()).collect();
  for cfg_name in cfg_state.servers.keys() {
    if !live_by_name.contains_key(cfg_name) {
      all_names.push(cfg_name.clone());
    }
  }

  rsx! {
    div { class: "space-y-4",
      div { class: "flex flex-wrap items-center justify-between gap-2",
        div { class: "flex flex-wrap items-center gap-2 text-xs text-muted-foreground",
          span {
            if locale == Locale::EnUs {
              "Synced live via mcpManager/watch: {all_names.len()} MCP servers, {online_count} online."
            } else {
              "已通过 mcpManager/watch 实时同步：共 {all_names.len()} 个 MCP 服务，{online_count} 个在线。"
            }
          }
          Badge { variant: BadgeVariant::Info, style: BadgeStyle::Soft, size: BadgeSize::Xs, pill: true,
            {locale.pick("实时流", "Live")}
          }
          if let Some(rev) = cfg_state.revision {
            Badge { variant: BadgeVariant::Secondary, style: BadgeStyle::Soft, size: BadgeSize::Xs, "rev {rev}" }
          }
        }
        div { class: "flex items-center gap-2",
          Button {
            variant: ButtonVariant::Outline,
            size: ButtonSize::Xs,
            class: "whitespace-nowrap shrink-0",
            loading: loading_settings(),
            onclick: move |_| reload_mcp_settings(),
            {locale.pick("刷新配置", "Refresh Config")}
          }
          Button {
            variant: ButtonVariant::Primary,
            size: ButtonSize::Xs,
            class: "whitespace-nowrap shrink-0",
            onclick: move |_| {
              form_error.set(None);
              editor_draft.set(McpServerFormDraft::default());
              editor_open.set(true);
            },
            "{locale.t(CopyKey::ExtAddMcp)}"
          }
        }
      }

      if all_names.is_empty() {
        Empty {
          EmptyHeader {
            EmptyTitle { {locale.pick("远端尚未配置 MCP 服务", "No MCP servers configured on server")} }
            EmptyDescription {
              {locale.pick(
                "点击右上角「+ 新增 MCP 服务」直接通过可视化表单配置 stdio 或 streamable-http MCP 服务，支持 ${credential:...} 凭证模板与实时探测重启。",
                "Click \"+ Add MCP Server\" above to configure stdio or streamable-http MCP servers visually, with ${credential:...} secret templates, live probing, and restarts.",
              )}
            }
          }
          EmptyActions {
            Button {
              variant: ButtonVariant::Primary,
              size: ButtonSize::Sm,
              onclick: move |_| {
                form_error.set(None);
                editor_draft.set(McpServerFormDraft::default());
                editor_open.set(true);
              },
              {locale.pick("+ 新增第一个 MCP 服务", "+ Add First MCP Server")}
            }
          }
        }
      } else {
        div { class: "grid gap-3",
          for name in all_names {
            {
              let live = live_by_name.get(&name).cloned().unwrap_or(McpManagedServerView {
                name: name.clone(),
                configured: true,
                status: json!({ "state": "disabled" }),
                authorization: None,
              });
              let cfg_entry = cfg_state.servers.get(&name).cloned();
              let rev_now = cfg_state.revision;
              let name_for_edit = name.clone();
              let name_for_del = name.clone();
              let cfg_for_edit = cfg_entry.clone();
              rsx! {
                McpServerCard {
                  key: "{name}",
                  server: live,
                  configured_entry: cfg_entry,
                  probe_results,
                  busy_name,
                  on_toggle_enabled: move |next_enabled: bool| {
                    let target = name.clone();
                    spawn(async move {
                      if let Some(client) = state.client.peek().clone() {
                        let loc = *state.locale.peek();
                        let ops = vec![SettingsPathOp::Set {
                          path: vec!["servers".to_string(), target.clone(), "enabled".to_string()],
                          value: Value::Bool(next_enabled),
                        }];
                        match client.mutate_settings("mcp-manager", ops, rev_now).await {
                          Ok(_) => {
                            let msg = if loc == Locale::EnUs {
                              format!(
                                "{} MCP server \"{target}\"",
                                if next_enabled { "Enabled" } else { "Disabled" }
                              )
                            } else {
                              format!(
                                "已{} MCP 服务「{target}」",
                                if next_enabled { "启用" } else { "停用" }
                              )
                            };
                            state.notify(BannerKind::Success, msg);
                            reload_mcp_settings();
                          }
                          Err(err) => {
                            state.notify(
                              BannerKind::Error,
                              format!("{}{err}", loc.pick("切换 MCP 启停状态失败：", "Failed to toggle MCP server state: ")),
                            );
                            reload_mcp_settings();
                          }
                        }
                      }
                    });
                  },
                  on_edit: move |_| {
                    if let Some(ref val) = cfg_for_edit {
                      form_error.set(None);
                      editor_draft.set(McpServerFormDraft::from_settings_value(&name_for_edit, val));
                      editor_open.set(true);
                    }
                  },
                  on_delete: move |_| {
                    delete_target.set(Some(name_for_del.clone()));
                  },
                }
              }
            }
          }
        }
      }

      // Add / Edit MCP Server Dialog
      Dialog {
        open: Some(editor_open()),
        on_open_change: move |next| editor_open.set(next),
        DialogOverlay {}
        DialogContent { class: "max-w-xl max-h-[88vh] flex flex-col gap-3 overflow-y-auto",
          DialogClose { "✕" }
          DialogTitle {
            {if editor_draft.read().editing_existing {
              locale.pick("编辑 MCP 服务", "Edit MCP Server")
            } else {
              locale.pick("新增 MCP 服务", "Add MCP Server")
            }}
          }
          DialogDescription {
            {locale.pick(
              "写入远端 mcp-manager Settings（expectedRevision 乐观锁），服务端自动热生效并同步状态。",
              "Writes to remote mcp-manager settings with optimistic concurrency (expectedRevision); changes apply live.",
            )}
          }

          div { class: "grid grid-cols-1 gap-3 sm:grid-cols-2",
            div { class: "space-y-1",
              Label { class: "text-xs", {locale.pick("服务名称（工具命名空间）", "Server Name (Tool Namespace)")} }
              Input {
                size: InputSize::Sm,
                class: "dsh-mono",
                disabled: editor_draft.read().editing_existing,
                placeholder: locale.pick("例如：github、postgres、fetch", "e.g. github, postgres, fetch"),
                value: editor_draft.read().name.clone(),
                on_value_change: move |v: String| {
                  form_error.set(None);
                  editor_draft.write().name = v;
                },
              }
            }
            div { class: "space-y-1",
              Label { class: "text-xs", {locale.pick("传输方式（transport）", "Transport")} }
              NativeSelect {
                size: NativeSelectSize::Sm,
                on_value_change: move |v: String| {
                  form_error.set(None);
                  editor_draft.write().transport = v;
                },
                NativeSelectOption {
                  value: "stdio",
                  selected: editor_draft.read().transport == "stdio",
                  {locale.pick("stdio（本地子进程）", "stdio (local subprocess)")}
                }
                NativeSelectOption {
                  value: "streamable-http",
                  selected: editor_draft.read().transport == "streamable-http",
                  {locale.pick("streamable-http（远端 HTTP 端点）", "streamable-http (remote HTTP endpoint)")}
                }
              }
            }
          }

          if editor_draft.read().transport == "stdio" {
            div { class: "grid grid-cols-1 gap-3 sm:grid-cols-2",
              div { class: "space-y-1",
                Label { class: "text-xs", {locale.pick("启动命令（command）*", "Command *")} }
                Input {
                  size: InputSize::Sm,
                  class: "dsh-mono",
                  placeholder: "npx / uvx / python3 / node",
                  value: editor_draft.read().command.clone(),
                  on_value_change: move |v: String| editor_draft.write().command = v,
                }
              }
              div { class: "space-y-1",
                Label { class: "text-xs", {locale.pick("工作目录（cwd，可选）", "Working Directory (cwd, optional)")} }
                Input {
                  size: InputSize::Sm,
                  class: "dsh-mono",
                  placeholder: "/workspaces",
                  value: editor_draft.read().cwd.clone(),
                  on_value_change: move |v: String| editor_draft.write().cwd = v,
                }
              }
            }
            div { class: "space-y-1",
              Label { class: "text-xs", {locale.pick("启动参数（args，每行一个参数）", "Arguments (one per line)")} }
              Textarea {
                size: TextareaSize::Sm,
                class: "dsh-mono min-h-20",
                placeholder: "-y\n@modelcontextprotocol/server-filesystem\n/workspaces",
                value: editor_draft.read().args_text.clone(),
                on_value_change: move |v: String| editor_draft.write().args_text = v,
              }
            }
            div { class: "space-y-1",
              div { class: "flex items-center justify-between gap-2",
                Label { class: "text-xs", {locale.pick("环境变量（env，每行 KEY=VALUE）", "Environment Variables (KEY=VALUE per line)")} }
                button {
                  r#type: "button",
                  class: "text-[11px] text-primary hover:underline dsh-mono",
                  onclick: move |_| {
                    let mut d = editor_draft.write();
                    if !d.env_text.is_empty() && !d.env_text.ends_with('\n') {
                      d.env_text.push('\n');
                    }
                    d.env_text.push_str("API_TOKEN=${credential:my-mcp-token}");
                  },
                  {locale.pick("+ 插入 ${credential:...} 模板", "+ Insert ${credential:...} template")}
                }
              }
              Textarea {
                size: TextareaSize::Sm,
                class: "dsh-mono min-h-20",
                placeholder: "GITHUB_TOKEN=${{credential:github-token}}",
                value: editor_draft.read().env_text.clone(),
                on_value_change: move |v: String| editor_draft.write().env_text = v,
              }
            }
          } else {
            div { class: "space-y-1",
              Label { class: "text-xs", {locale.pick("MCP HTTP 端点（url）*", "MCP HTTP Endpoint (URL) *")} }
              Input {
                size: InputSize::Sm,
                class: "dsh-mono",
                placeholder: "https://mcp.example.com/mcp",
                value: editor_draft.read().url.clone(),
                on_value_change: move |v: String| editor_draft.write().url = v,
              }
            }
            div { class: "space-y-1",
              div { class: "flex items-center justify-between gap-2",
                Label { class: "text-xs", {locale.pick("请求头（headers，每行 Header: Value）", "Headers (Header: Value per line)")} }
                button {
                  r#type: "button",
                  class: "text-[11px] text-primary hover:underline dsh-mono",
                  onclick: move |_| {
                    let mut d = editor_draft.write();
                    if !d.headers_text.is_empty() && !d.headers_text.ends_with('\n') {
                      d.headers_text.push('\n');
                    }
                    d.headers_text.push_str("Authorization: Bearer ${credential:my-mcp-token}");
                  },
                  {locale.pick("+ 插入 ${credential:...} 模板", "+ Insert ${credential:...} template")}
                }
              }
              Textarea {
                size: TextareaSize::Sm,
                class: "dsh-mono min-h-20",
                placeholder: "Authorization: Bearer ${{credential:mcp-api-key}}",
                value: editor_draft.read().headers_text.clone(),
                on_value_change: move |v: String| editor_draft.write().headers_text = v,
              }
            }
          }

          div { class: "grid grid-cols-1 gap-3 sm:grid-cols-3",
            div { class: "space-y-1",
              Label { class: "text-xs", {locale.pick("工具加载策略", "Tool Loading")} }
              NativeSelect {
                size: NativeSelectSize::Sm,
                on_value_change: move |v: String| editor_draft.write().tool_loading = v,
                NativeSelectOption {
                  value: "eager",
                  selected: editor_draft.read().tool_loading == "eager",
                  {locale.pick("eager（默认全加载）", "eager (load all upfront)")}
                }
                NativeSelectOption {
                  value: "on-demand",
                  selected: editor_draft.read().tool_loading == "on-demand",
                  {locale.pick("on-demand（按需加载）", "on-demand (load lazily)")}
                }
              }
            }
            div { class: "space-y-1",
              Label { class: "text-xs", {locale.pick("启动超时 (ms)", "Startup Timeout (ms)")} }
              Input {
                size: InputSize::Sm,
                class: "dsh-mono",
                value: editor_draft.read().startup_timeout_ms.clone(),
                on_value_change: move |v: String| editor_draft.write().startup_timeout_ms = v,
              }
            }
            div { class: "space-y-1",
              Label { class: "text-xs", {locale.pick("调用超时 (ms, 可选)", "Call Timeout (ms, optional)")} }
              Input {
                size: InputSize::Sm,
                class: "dsh-mono",
                placeholder: locale.pick("默认", "Default"),
                value: editor_draft.read().tool_call_timeout_ms.clone(),
                on_value_change: move |v: String| editor_draft.write().tool_call_timeout_ms = v,
              }
            }
          }

          div { class: "flex items-center justify-between rounded-md border border-border px-3 py-2",
            div { class: "space-y-0.5",
              div { class: "text-xs font-medium text-foreground",
                {locale.pick("保存后立即启用此 MCP 服务", "Enable this MCP server immediately after saving")}
              }
              div { class: "text-[11px] text-muted-foreground",
                {locale.pick("停用时仅保存配置，不启动远端连接。", "When disabled, only the configuration is saved without starting a connection.")}
              }
            }
            Switch {
              size: SwitchSize::Sm,
              checked: editor_draft.read().enabled,
              on_checked_change: move |checked: bool| editor_draft.write().enabled = checked,
            }
          }

          if let Some(err) = form_error.read().clone() {
            Alert { variant: AlertVariant::Destructive, style: AlertStyle::Soft, class: "p-2.5",
              AlertDescription { class: "text-xs break-all", "{err}" }
            }
          }

          div { class: "flex justify-end gap-2 pt-1",
            Button {
              variant: ButtonVariant::Outline,
              size: ButtonSize::Sm,
              disabled: saving(),
              onclick: move |_| editor_open.set(false),
              "{locale.t(CopyKey::CommonCancel)}"
            }
            Button {
              variant: ButtonVariant::Primary,
              size: ButtonSize::Sm,
              loading: saving(),
              onclick: move |_| {
                let loc = *state.locale.peek();
                let draft = editor_draft.read().clone();
                let (server_name, entry_val) = match draft.to_entry_json_for(loc) {
                  Ok(pair) => pair,
                  Err(msg) => {
                    form_error.set(Some(msg));
                    return;
                  }
                };
                if !draft.editing_existing && settings_state.read().servers.contains_key(&server_name) {
                  let dup_msg = if loc == Locale::EnUs {
                    format!("An MCP server named \"{server_name}\" already exists. Choose a different name or edit the existing entry.")
                  } else {
                    format!("已存在同名 MCP 服务「{server_name}」，请换名或直接编辑原条目")
                  };
                  form_error.set(Some(dup_msg));
                  return;
                }
                let expected_rev = settings_state.read().revision;
                saving.set(true);
                form_error.set(None);
                spawn(async move {
                  if let Some(client) = state.client.peek().clone() {
                    let ops = vec![SettingsPathOp::Set {
                      path: vec!["servers".to_string(), server_name.clone()],
                      value: entry_val,
                    }];
                    match client.mutate_settings("mcp-manager", ops, expected_rev).await {
                      Ok(_) => {
                        editor_open.set(false);
                        let msg = if loc == Locale::EnUs {
                          format!("Saved MCP server \"{server_name}\"")
                        } else {
                          format!("已保存 MCP 服务「{server_name}」")
                        };
                        state.notify(BannerKind::Success, msg);
                        reload_mcp_settings();
                      }
                      Err(err) => {
                        form_error.set(Some(format!(
                          "{}{err}",
                          loc.pick("保存 MCP 配置失败：", "Failed to save MCP configuration: ")
                        )));
                        reload_mcp_settings();
                      }
                    }
                  }
                  saving.set(false);
                });
              },
              {locale.pick("保存配置", "Save Config")}
            }
          }
        }
      }

      // Confirm Delete MCP Server Dialog
      {
        let pending_del = delete_target.read().clone();
        rsx! {
          Dialog {
            open: Some(pending_del.is_some()),
            on_open_change: move |open: bool| {
              if !open {
                delete_target.set(None);
              }
            },
            DialogOverlay {}
            DialogContent { class: "max-w-md space-y-3",
              DialogClose { "✕" }
              DialogTitle { {locale.pick("确认删除 MCP 服务", "Delete MCP Server")} }
              if let Some(target_name) = pending_del {
                DialogDescription {
                  if locale == Locale::EnUs {
                    "Permanently remove \"{target_name}\" from remote mcp-manager settings and unload its running instance and tools immediately."
                  } else {
                    "将从服务端 mcp-manager 配置中永久移除「{target_name}」并卸载其运行实例与工具，操作即时生效。"
                  }
                }
                div { class: "flex justify-end gap-2 pt-2",
                  Button {
                    variant: ButtonVariant::Outline,
                    size: ButtonSize::Sm,
                    disabled: saving(),
                    onclick: move |_| delete_target.set(None),
                    "{locale.t(CopyKey::CommonCancel)}"
                  }
                  Button {
                    variant: ButtonVariant::Destructive,
                    size: ButtonSize::Sm,
                    loading: saving(),
                    onclick: move |_| {
                      let del_name = target_name.clone();
                      let expected_rev = settings_state.read().revision;
                      saving.set(true);
                      spawn(async move {
                        if let Some(client) = state.client.peek().clone() {
                          let loc = *state.locale.peek();
                          let ops = vec![SettingsPathOp::Unset {
                            path: vec!["servers".to_string(), del_name.clone()],
                          }];
                          match client.mutate_settings("mcp-manager", ops, expected_rev).await {
                            Ok(_) => {
                              delete_target.set(None);
                              let msg = if loc == Locale::EnUs {
                                format!("Deleted MCP server \"{del_name}\"")
                              } else {
                                format!("已删除 MCP 服务「{del_name}」")
                              };
                              state.notify(BannerKind::Success, msg);
                              reload_mcp_settings();
                            }
                            Err(err) => {
                              state.notify(
                                BannerKind::Error,
                                format!("{}{err}", loc.pick("删除 MCP 服务失败：", "Failed to delete MCP server: ")),
                              );
                              reload_mcp_settings();
                            }
                          }
                        }
                        saving.set(false);
                      });
                    },
                    {locale.pick("确认删除", "Confirm Delete")}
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

#[component]
fn McpServerCard(
  server: McpManagedServerView,
  configured_entry: Option<Value>,
  mut probe_results: Signal<HashMap<String, String>>,
  mut busy_name: Signal<Option<String>>,
  on_toggle_enabled: EventHandler<bool>,
  on_edit: EventHandler<()>,
  on_delete: EventHandler<()>,
) -> Element {
  let state = use_context::<AppState>();
  let locale = try_use_context::<AppState>()
    .map(|s| (s.locale)())
    .unwrap_or(Locale::ZhCn);
  let (state_text, dot_variant, badge_variant, status_detail) = parse_mcp_status(&server.status);
  let is_busy = busy_name.read().as_deref() == Some(server.name.as_str());
  let name_probe = server.name.clone();
  let name_restart = server.name.clone();
  let last_probe = probe_results.read().get(&server.name).cloned();

  let transport = configured_entry
    .as_ref()
    .and_then(|v| v.get("transport"))
    .and_then(Value::as_str)
    .map(String::from);
  let tool_loading = configured_entry
    .as_ref()
    .and_then(|v| v.get("toolLoading"))
    .and_then(Value::as_str)
    .map(String::from);
  let enabled_flag = configured_entry
    .as_ref()
    .and_then(|v| v.get("enabled"))
    .and_then(Value::as_bool)
    .unwrap_or(true);
  let endpoint_summary = configured_entry.as_ref().and_then(|v| {
    if v.get("transport").and_then(Value::as_str) == Some("streamable-http") {
      v.get("url").and_then(Value::as_str).map(String::from)
    } else {
      let cmd = v.get("command").and_then(Value::as_str).unwrap_or("");
      if cmd.is_empty() {
        None
      } else {
        let args = v
          .get("args")
          .and_then(Value::as_array)
          .map(|a| {
            a.iter()
              .filter_map(Value::as_str)
              .collect::<Vec<_>>()
              .join(" ")
          })
          .unwrap_or_default();
        Some(if args.is_empty() {
          cmd.to_string()
        } else {
          format!("{cmd} {args}")
        })
      }
    }
  });
  let is_editable = configured_entry.is_some();

  rsx! {
    Card { class: "shadow-none",
      CardContent { class: "p-4 space-y-2.5",
        div { class: "flex flex-col gap-3 sm:flex-row sm:items-center sm:justify-between",
          div { class: "min-w-0 space-y-1",
            div { class: "flex flex-wrap items-center gap-2",
              Status { variant: dot_variant, size: StatusSize::Md, label: state_text.clone() }
              span { class: "font-semibold text-sm text-foreground dsh-mono", "{server.name}" }
              Badge { variant: badge_variant, style: BadgeStyle::Soft, size: BadgeSize::Xs, pill: true,
                "{state_text}"
              }
              if let Some(t) = transport {
                Badge { variant: BadgeVariant::Outline, style: BadgeStyle::Outline, size: BadgeSize::Xs, "{t}" }
              }
              if let Some(tl) = tool_loading {
                Badge { variant: BadgeVariant::Secondary, style: BadgeStyle::Soft, size: BadgeSize::Xs, "{tl}" }
              }
            }
            if let Some(ep) = endpoint_summary {
              div { class: "text-[11px] text-muted-foreground dsh-mono truncate", "{ep}" }
            }
            if let Some(detail) = status_detail {
              p { class: "text-xs text-muted-foreground break-all", "{detail}" }
            }
          }

          div { class: "flex flex-wrap items-center gap-1.5 shrink-0",
            if is_editable {
              Switch {
                size: SwitchSize::Sm,
                checked: enabled_flag,
                on_checked_change: move |next: bool| on_toggle_enabled.call(next),
              }
              Button {
                variant: ButtonVariant::Outline,
                size: ButtonSize::Xs,
                class: "whitespace-nowrap shrink-0",
                onclick: move |_| on_edit.call(()),
                "{locale.t(CopyKey::CommonEdit)}"
              }
              Button {
                variant: ButtonVariant::Ghost,
                size: ButtonSize::Xs,
                class: "whitespace-nowrap shrink-0 text-destructive hover:text-destructive",
                onclick: move |_| on_delete.call(()),
                "{locale.t(CopyKey::CommonDelete)}"
              }
            }
            Button {
              variant: ButtonVariant::Outline,
              size: ButtonSize::Xs,
              class: "whitespace-nowrap shrink-0",
              loading: is_busy,
              onclick: move |_| {
                let target = name_probe.clone();
                busy_name.set(Some(target.clone()));
                spawn(async move {
                  if let Some(client) = state.client.peek().clone() {
                    let loc = *state.locale.peek();
                    let text = match client.probe_mcp(target.clone()).await {
                      Ok(val) => {
                        serde_json::to_string_pretty(&val).unwrap_or_else(|_| val.to_string())
                      }
                      Err(err) => format!("{}{err}", loc.pick("探测失败：", "Probe failed: ")),
                    };
                    probe_results.write().insert(target, text);
                  }
                  busy_name.set(None);
                });
              },
              "{locale.t(CopyKey::ExtProbe)}"
            }
            Button {
              variant: ButtonVariant::Secondary,
              size: ButtonSize::Xs,
              class: "whitespace-nowrap shrink-0",
              disabled: is_busy,
              onclick: move |_| {
                let target = name_restart.clone();
                busy_name.set(Some(target.clone()));
                spawn(async move {
                  if let Some(client) = state.client.peek().clone() {
                    let loc = *state.locale.peek();
                    match client.restart_mcp(target.clone()).await {
                      Ok(()) => {
                        let msg = if loc == Locale::EnUs {
                          format!("Requested restart for MCP server \"{target}\"")
                        } else {
                          format!("已请求重启 MCP 服务「{target}」")
                        };
                        state.notify(BannerKind::Success, msg);
                      }
                      Err(err) => state.notify(
                        BannerKind::Error,
                        format!("{}{err}", loc.pick("重启 MCP 服务失败：", "Failed to restart MCP server: ")),
                      ),
                    }
                  }
                  busy_name.set(None);
                });
              },
              "{locale.t(CopyKey::ExtRestart)}"
            }
          }
        }

        if let Some(output) = last_probe {
          pre { class: "max-h-48 overflow-auto rounded bg-muted/40 p-2.5 dsh-mono text-xs text-foreground whitespace-pre-wrap break-words",
            "{output}"
          }
        }
      }
    }
  }
}

fn localized_text(val: Option<&Value>, locale: Locale) -> String {
  let Some(v) = val else {
    return String::new();
  };
  if let Some(s) = v.as_str() {
    return s.to_string();
  }
  if let Some(obj) = v.as_object() {
    let keys: [&str; 4] = if locale == Locale::EnUs {
      ["en", "en-US", "zh", "zh-CN"]
    } else {
      ["zh", "zh-CN", "en", "en-US"]
    };
    for key in keys {
      if let Some(s) = obj.get(key).and_then(Value::as_str)
        && !s.trim().is_empty()
      {
        return s.to_string();
      }
    }
    if let Some(first) = obj.values().find_map(Value::as_str) {
      return first.to_string();
    }
  }
  String::new()
}

fn extract_install_spec(entry: &MarketListingEntry) -> Option<(String, String)> {
  let preferred = entry
    .default_version
    .as_deref()
    .and_then(|v| entry.versions.iter().find(|ver| ver.version == v))
    .or_else(|| entry.versions.first())?;
  let spec = preferred
    .install
    .get("spec")
    .and_then(Value::as_str)
    .map(String::from)
    .unwrap_or_else(|| format!("{}@{}", entry.name, preferred.version));
  Some((preferred.version.clone(), spec))
}

#[component]
fn MarketTab() -> Element {
  let state = use_context::<AppState>();
  let locale = try_use_context::<AppState>()
    .map(|s| (s.locale)())
    .unwrap_or(Locale::ZhCn);
  let conn_seq = (state.connection_seq)();
  let mut indexes = use_signal(Vec::<MarketIndexSummary>::new);
  let mut selected_url = use_signal(String::new);
  let mut query_text = use_signal(String::new);
  let mut search_result = use_signal(|| None::<MarketSearchResult>);
  let mut unavailable_msg = use_signal(|| None::<String>);
  let mut loading = use_signal(|| false);
  let mut installing_name = use_signal(|| None::<String>);
  let mut detail_modal = use_signal(|| None::<(String, String)>);

  let mut run_search = move |url: String, text: String, refresh: bool| {
    if url.trim().is_empty() {
      return;
    }
    loading.set(true);
    spawn(async move {
      if let Some(client) = state.client.peek().clone() {
        let loc = *state.locale.peek();
        let trimmed = text.trim().to_string();
        let req = MarketQuery {
          text: (!trimmed.is_empty()).then_some(trimmed.clone()),
          category: None,
          sort: if trimmed.is_empty() {
            MarketSort::Index
          } else {
            MarketSort::Relevance
          },
          offset: 0,
          limit: 30,
          refresh: refresh.then_some(true),
        };
        match client.search_market(url, req).await {
          Ok(res) => search_result.set(Some(res)),
          Err(err) => {
            state.notify(
              BannerKind::Error,
              format!("{}{err}", loc.pick("检索插件市场失败：", "Market search failed: ")),
            );
          }
        }
      }
      loading.set(false);
    });
  };

  use_effect(use_reactive(&conn_seq, move |_| {
    loading.set(true);
    unavailable_msg.set(None);
    spawn(async move {
      if let Some(client) = state.client.peek().clone() {
        let loc = *state.locale.peek();
        match client.list_market_indexes().await {
          Ok(list) => {
            let first_url = list.first().map(|i| i.url.clone()).unwrap_or_default();
            indexes.set(list);
            if !first_url.is_empty() {
              selected_url.set(first_url.clone());
              run_search(first_url, String::new(), false);
              return;
            }
          }
          Err(err) => {
            unavailable_msg.set(Some(format!(
              "{}{err}",
              loc.pick(
                "当前服务端未启用 pluginMarket 插件或暂无可用索引源（可直接在「服务端插件」页使用包名/Git 地址安装）：",
                "The server does not have pluginMarket enabled or has no configured index sources (you can still install directly by package name or Git URL in the Server Plugins tab): ",
              )
            )));
          }
        }
      }
      loading.set(false);
    });
  }));

  if let Some(msg) = unavailable_msg.read().clone() {
    return rsx! {
      Empty {
        EmptyHeader {
          EmptyTitle { {locale.pick("插件市场暂不可用", "Plugin Market Unavailable")} }
          EmptyDescription { "{msg}" }
        }
      }
    };
  }

  let idx_list = indexes.read().clone();
  let cur_url = selected_url();

  rsx! {
    div { class: "space-y-4",
      if idx_list.is_empty() {
        Empty {
          EmptyHeader {
            EmptyTitle { {locale.pick("尚未配置插件市场索引源", "No Market Index Sources Configured")} }
            EmptyDescription {
              {locale.pick(
                "当前服务端 pluginMarket 未配置远程索引 URL；可在「设置」中为 plugin-market 配置 indexes，或直接在「服务端插件」页通过包名安装。",
                "No remote index URLs are configured for pluginMarket. Configure indexes under plugin-market in Settings, or install directly by package name in Server Plugins.",
              )}
            }
          }
        }
      } else {
        div { class: "flex flex-wrap items-center gap-2",
          div { class: "w-64",
            NativeSelect {
              size: NativeSelectSize::Sm,
              "aria-label": locale.pick("选择插件市场索引源", "Select plugin market index source"),
              on_value_change: move |next_url: String| {
                selected_url.set(next_url.clone());
                run_search(next_url, query_text.read().clone(), false);
              },
              for idx in idx_list.iter() {
                {
                  let label = localized_text(idx.title.as_ref(), locale);
                  let shown = if label.is_empty() {
                    idx.url.clone()
                  } else {
                    label
                  };
                  rsx! {
                    NativeSelectOption {
                      key: "{idx.url}",
                      value: idx.url.clone(),
                      selected: cur_url == idx.url,
                      "{shown}"
                    }
                  }
                }
              }
            }
          }
          div { class: "min-w-48 flex-1",
            Input {
              size: InputSize::Sm,
              placeholder: locale.pick(
                "搜索市场插件名称、描述或关键词...",
                "Search market plugins by name, description, or keywords...",
              ),
              value: query_text(),
              on_value_change: move |v: String| query_text.set(v),
            }
          }
          Button {
            variant: ButtonVariant::Primary,
            size: ButtonSize::Sm,
            class: "whitespace-nowrap shrink-0",
            loading: loading(),
            onclick: move |_| run_search(selected_url(), query_text(), false),
            "{locale.t(CopyKey::CommonSearch)}"
          }
          Button {
            variant: ButtonVariant::Outline,
            size: ButtonSize::Sm,
            class: "whitespace-nowrap shrink-0",
            disabled: loading(),
            onclick: move |_| run_search(selected_url(), query_text(), true),
            {locale.pick("强制刷新索引", "Force Refresh Index")}
          }
        }

        if let Some(res) = search_result.read().clone() {
          div { class: "text-xs text-muted-foreground",
            if locale == Locale::EnUs {
              "Matched {res.total} plugins (showing {res.entries.len()})"
            } else {
              "共匹配 {res.total} 个插件（当前展示 {res.entries.len()} 个）"
            }
          }
          div { class: "grid gap-3 md:grid-cols-2",
            for entry in res.entries.iter() {
              {
                let title = localized_text(entry.title.as_ref(), locale);
                let display_title = if title.is_empty() {
                  entry.name.clone()
                } else {
                  title
                };
                let desc = localized_text(entry.description.as_ref(), locale);
                let install_info = extract_install_spec(entry);
                let is_installing = installing_name.read().as_deref() == Some(entry.name.as_str());
                let entry_name_det = entry.name.clone();
                let url_det = res.url.clone();
                let ver_det = install_info.as_ref().map(|(v, _)| v.clone());
                let entry_name_inst = entry.name.clone();
                let spec_inst = install_info.as_ref().map(|(_, s)| s.clone());
                let status_str = entry.installation.status.clone();

                rsx! {
                  Card { key: "{entry.name}", class: "shadow-none",
                    CardContent { class: "p-4 space-y-2.5",
                      div { class: "flex items-start justify-between gap-2",
                        div { class: "min-w-0 space-y-0.5",
                          div { class: "truncate text-sm font-semibold text-foreground", "{display_title}" }
                          div { class: "truncate dsh-mono text-[11px] text-muted-foreground", "{entry.name}" }
                        }
                        Badge {
                          variant: match status_str.as_str() {
                            "installed" | "provided" => BadgeVariant::Success,
                            "update-available" => BadgeVariant::Info,
                            _ => BadgeVariant::Secondary,
                          },
                          style: BadgeStyle::Soft,
                          size: BadgeSize::Xs,
                          "{status_str}"
                        }
                      }
                      if !desc.is_empty() {
                        p { class: "text-xs text-muted-foreground line-clamp-2", "{desc}" }
                      }
                      div { class: "flex items-center justify-end gap-1.5 pt-1",
                        if let Some(ver) = ver_det {
                          Button {
                            variant: ButtonVariant::Outline,
                            size: ButtonSize::Xs,
                            class: "whitespace-nowrap shrink-0",
                            onclick: move |_| {
                              let u = url_det.clone();
                              let n = entry_name_det.clone();
                              let v = ver.clone();
                              spawn(async move {
                                if let Some(client) = state.client.peek().clone() {
                                  let loc = *state.locale.peek();
                                  let detail_lang = if loc == Locale::EnUs { "en" } else { "zh" };
                                  match client.read_market_entry_detail(u, n.clone(), v, detail_lang).await {
                                    Ok(PluginDetail::Found { markdown, .. }) => {
                                      detail_modal.set(Some((n, markdown)));
                                    }
                                    Ok(PluginDetail::None) => {
                                      detail_modal.set(Some((
                                        n,
                                        loc
                                          .pick(
                                            "该插件暂无附带详情文档。",
                                            "No detail documentation is available for this plugin.",
                                          )
                                          .to_string(),
                                      )));
                                    }
                                    Err(err) => {
                                      state.notify(
                                        BannerKind::Error,
                                        format!("{}{err}", loc.pick("读取插件详情失败：", "Failed to load plugin details: ")),
                                      );
                                    }
                                  }
                                }
                              });
                            },
                            "{locale.t(CopyKey::ExtDetail)}"
                          }
                        }
                        if let Some(spec) = spec_inst
                          && !matches!(status_str.as_str(), "installed" | "provided")
                        {
                          Button {
                            variant: ButtonVariant::Primary,
                            size: ButtonSize::Xs,
                            class: "whitespace-nowrap shrink-0",
                            loading: is_installing,
                            onclick: move |_| {
                              let n = entry_name_inst.clone();
                              let s = spec.clone();
                              installing_name.set(Some(n.clone()));
                              spawn(async move {
                                if let Some(client) = state.client.peek().clone() {
                                  let loc = *state.locale.peek();
                                  match client
                                    .install_bundle(s, Some(InstallBundleOptions::default()))
                                    .await
                                  {
                                    Ok(res) => {
                                      let summary = format_change_result(&res, loc);
                                      let msg = if loc == Locale::EnUs {
                                        format!("Installed {n}: {summary}")
                                      } else {
                                        format!("已安装 {n}：{summary}")
                                      };
                                      state.notify(BannerKind::Success, msg);
                                      let seq = *state.connection_seq.peek();
                                      refresh_snapshot(state, seq).await;
                                    }
                                    Err(err) => {
                                      state.notify(
                                        BannerKind::Error,
                                        format!("{}{err}", loc.pick("安装插件失败：", "Failed to install plugin: ")),
                                      );
                                    }
                                  }
                                }
                                installing_name.set(None);
                              });
                            },
                            "{locale.t(CopyKey::ExtOneClickInstall)}"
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

      // Market Plugin Detail Dialog
      {
        let current_detail = detail_modal.read().clone();
        rsx! {
          Dialog {
            open: Some(current_detail.is_some()),
            on_open_change: move |open: bool| {
              if !open {
                detail_modal.set(None);
              }
            },
            DialogOverlay {}
            DialogContent { class: "max-w-2xl max-h-[82vh] flex flex-col gap-3 overflow-hidden",
              DialogClose { "✕" }
              if let Some((name, md)) = current_detail {
                DialogTitle { class: "dsh-mono text-sm", "{name}" }
                DialogDescription { {locale.pick("插件市场详情文档", "Plugin Market Documentation")} }
                div { class: "min-h-40 flex-1 overflow-y-auto rounded-md border border-border bg-card p-4 text-sm",
                  MarkdownView { content: md }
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
  fn mcp_form_draft_validates_stdio_and_roundtrips_from_settings() {
    let draft = McpServerFormDraft {
      editing_existing: false,
      name: "demo-fs".to_string(),
      transport: "stdio".to_string(),
      command: "npx".to_string(),
      args_text: "-y\n@modelcontextprotocol/server-filesystem\n/workspaces".to_string(),
      cwd: "/workspaces".to_string(),
      env_text: "API_TOKEN=${credential:fs-tok}\n# comment\nDEBUG=1".to_string(),
      url: "https://ignored.example.com".to_string(),
      headers_text: "Authorization: Bearer x".to_string(),
      enabled: false,
      tool_loading: "on-demand".to_string(),
      startup_timeout_ms: "45000".to_string(),
      tool_call_timeout_ms: "120000".to_string(),
    };

    let (name, val) = draft.to_entry_json().expect("valid stdio entry");
    assert_eq!(name, "demo-fs");
    assert_eq!(val["transport"], "stdio");
    assert_eq!(val["command"], "npx");
    assert_eq!(val["args"].as_array().map(Vec::len), Some(3));
    assert_eq!(val["env"]["API_TOKEN"], "${credential:fs-tok}");
    assert_eq!(val["toolLoading"], "on-demand");
    assert_eq!(val["enabled"], false);
    assert!(val.get("url").is_none(), "stdio entry must omit url");
    assert!(val.get("headers").is_none(), "stdio entry must omit headers");

    let parsed = McpServerFormDraft::from_settings_value(&name, &val);
    assert!(parsed.editing_existing);
    assert_eq!(parsed.command, "npx");
    assert_eq!(parsed.tool_loading, "on-demand");
    assert!(!parsed.enabled);
    assert_eq!(parsed.startup_timeout_ms, "45000");
    assert_eq!(parsed.tool_call_timeout_ms, "120000");
  }

  #[test]
  fn mcp_form_draft_validates_streamable_http_and_rejects_bad_inputs() {
    let http_draft = McpServerFormDraft {
      name: "remote-mcp".to_string(),
      transport: "streamable-http".to_string(),
      url: "https://mcp.example.com/v1".to_string(),
      headers_text: "Authorization: Bearer ${credential:mcp-key}\nX-Org=acme".to_string(),
      ..McpServerFormDraft::default()
    };
    let (name, val) = http_draft.to_entry_json().expect("valid http entry");
    assert_eq!(name, "remote-mcp");
    assert_eq!(val["transport"], "streamable-http");
    assert_eq!(val["headers"]["Authorization"], "Bearer ${credential:mcp-key}");
    assert_eq!(val["headers"]["X-Org"], "acme");
    assert!(val.get("command").is_none(), "http entry must omit command");

    // Missing command for stdio fails
    let mut bad_stdio = McpServerFormDraft::default();
    bad_stdio.name = "bad".to_string();
    assert!(bad_stdio.to_entry_json().is_err());

    // Invalid URL scheme for streamable-http fails
    let mut bad_http = McpServerFormDraft::default();
    bad_http.name = "bad-http".to_string();
    bad_http.transport = "streamable-http".to_string();
    bad_http.url = "ftp://example.com".to_string();
    assert!(bad_http.to_entry_json().is_err());
  }
}
