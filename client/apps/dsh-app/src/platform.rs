//! Client form-factor and capability model shared across Desktop, Mobile, and Web targets.
//!
//! Centralizes platform feature decisions (interactive PTY visibility, local workspace tools,
//! loopback Local Agent management, desktop drag/split workbench, navigation layout, and
//! advanced settings disclosure) so UI components branch on semantic capabilities instead of
//! ad-hoc `#[cfg]` checks and SSR tests can exercise every form factor deterministically.

/// Product form factor for the running DSH client build.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientFormFactor {
  Desktop,
  Mobile,
  Web,
}

impl ClientFormFactor {
  /// Compile-time default form factor for the current target binary.
  pub const fn current() -> Self {
    if cfg!(any(
      feature = "mobile",
      target_os = "ios",
      target_os = "android"
    )) {
      Self::Mobile
    } else if cfg!(any(feature = "web", target_arch = "wasm32")) {
      Self::Web
    } else {
      Self::Desktop
    }
  }

  /// Whether this form factor is a native Desktop workstation (`macOS` / `Linux` / `Windows`).
  pub const fn is_desktop(self) -> bool {
    matches!(self, Self::Desktop)
  }

  /// Whether this form factor is a native Mobile companion app (`iOS` / `Android`).
  pub const fn is_mobile(self) -> bool {
    matches!(self, Self::Mobile)
  }

  /// Whether this form factor is the Web / PWA target (`wasm32`).
  pub const fn is_web(self) -> bool {
    matches!(self, Self::Web)
  }

  /// Stable lowercase identifier exposed on the root DOM `data-form-factor` attribute.
  pub const fn code(self) -> &'static str {
    match self {
      Self::Desktop => "desktop",
      Self::Mobile => "mobile",
      Self::Web => "web",
    }
  }
}

/// Primary top-level navigation presentation mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrimaryNavMode {
  /// Full 7-item workstation sidebar (`Chat`, `Files`, `Terminal & Jobs`, `Schedule`,
  /// `Extensions`, `Settings`, `Hosts`).
  DesktopSidebar,
  /// Mobile 5-tab companion cockpit (`Chat`, `Files`, `Tasks`, `Nodes`, `Settings`), merging
  /// scheduled automations and read-only background jobs into `Tasks` and hiding Docker PTY.
  MobileCompanionTabs,
}

/// Whether the current compile target is a Unix desktop host (`macOS` / `Linux`) capable of
/// direct local filesystem inspection, in-process local PTYs, and loopback Local Agent hosting.
pub const fn is_unix_desktop_target() -> bool {
  cfg!(all(
    feature = "desktop",
    unix,
    not(target_os = "ios"),
    not(target_os = "android")
  ))
}

/// Semantic UI and host capabilities derived from [`ClientFormFactor`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientCapabilities {
  pub form_factor: ClientFormFactor,
  /// Whether the interactive remote Docker PTY terminal UI is exposed.
  pub interactive_remote_pty: bool,
  /// Whether in-process local shell PTYs and the bottom Quick Local Terminal drawer are enabled.
  pub local_pty: bool,
  /// Whether local project filesystem browsing, local Git/Forge inspection, and local file editing
  /// are enabled.
  pub local_workspace_tools: bool,
  /// Whether the loopback-only Local Agent (`127.0.0.1`) & Desktop Bridge host panel is enabled.
  pub local_agent_host: bool,
  /// Whether desktop-style workbench tab drag-reorder, split-compare, and file-to-chat drag
  /// interactions are enabled.
  pub desktop_drag_and_split: bool,
  /// Whether side-by-side Split Diff toggle is offered (Mobile focuses on single-column Unified
  /// Diff).
  pub split_diff_view: bool,
  /// Whether low-level provider parameters and raw JSON namespace editors collapse behind an
  /// Advanced disclosure by default.
  pub collapse_advanced_settings: bool,
  /// Primary navigation layout and section grouping.
  pub primary_nav: PrimaryNavMode,
}

impl ClientCapabilities {
  /// Resolve the capability matrix for a specific [`ClientFormFactor`].
  ///
  /// Unix desktop host capabilities (`local_pty`, `local_workspace_tools`, `local_agent_host`)
  /// are only enabled when both `form_factor` is [`ClientFormFactor::Desktop`] and the build
  /// target supports Unix desktop host APIs ([`is_unix_desktop_target`]).
  pub const fn for_form_factor(form_factor: ClientFormFactor) -> Self {
    Self::for_form_factor_with_unix_host(form_factor, is_unix_desktop_target())
  }

  /// Deterministic constructor taking an explicit `unix_host` flag for cross-target testing.
  pub const fn for_form_factor_with_unix_host(
    form_factor: ClientFormFactor,
    unix_host: bool,
  ) -> Self {
    match form_factor {
      ClientFormFactor::Desktop => Self {
        form_factor,
        interactive_remote_pty: true,
        local_pty: unix_host,
        local_workspace_tools: unix_host,
        local_agent_host: unix_host,
        desktop_drag_and_split: true,
        split_diff_view: true,
        collapse_advanced_settings: false,
        primary_nav: PrimaryNavMode::DesktopSidebar,
      },
      ClientFormFactor::Web => Self {
        form_factor,
        interactive_remote_pty: true,
        local_pty: false,
        local_workspace_tools: false,
        local_agent_host: false,
        desktop_drag_and_split: true,
        split_diff_view: true,
        collapse_advanced_settings: false,
        primary_nav: PrimaryNavMode::DesktopSidebar,
      },
      ClientFormFactor::Mobile => Self {
        form_factor,
        interactive_remote_pty: false,
        local_pty: false,
        local_workspace_tools: false,
        local_agent_host: false,
        desktop_drag_and_split: false,
        split_diff_view: false,
        collapse_advanced_settings: true,
        primary_nav: PrimaryNavMode::MobileCompanionTabs,
      },
    }
  }

  /// Resolve the capability matrix for the current build target.
  pub const fn current() -> Self {
    Self::for_form_factor(ClientFormFactor::current())
  }

  /// Whether the dedicated Terminal & Jobs navigation item should be shown as its own section.
  pub const fn shows_runtime_nav(self) -> bool {
    self.interactive_remote_pty || self.local_pty
  }

  /// Default sub-tab key when entering `RuntimeView`.
  pub const fn default_runtime_tab(self) -> &'static str {
    if self.local_pty {
      "local"
    } else if self.interactive_remote_pty {
      "terminals"
    } else {
      "jobs"
    }
  }

  /// Default scope key (`"local"` vs `"remote"`) when entering `FilesView`.
  pub const fn default_files_scope(self) -> &'static str {
    if self.local_workspace_tools {
      "local"
    } else {
      "remote"
    }
  }
}

#[cfg(test)]
mod tests {
  use super::{
    ClientCapabilities, ClientFormFactor, PrimaryNavMode, is_unix_desktop_target,
  };
  use crate::local_agent::is_local_agent_supported;
  use crate::local_fs::is_local_fs_supported;
  use crate::local_pty::is_local_pty_supported;

  #[test]
  fn desktop_unix_capabilities_enable_full_workstation_surface() {
    let caps = ClientCapabilities::for_form_factor_with_unix_host(ClientFormFactor::Desktop, true);
    assert_eq!(caps.form_factor, ClientFormFactor::Desktop);
    assert!(caps.form_factor.is_desktop());
    assert!(!caps.form_factor.is_mobile());
    assert!(!caps.form_factor.is_web());
    assert_eq!(caps.form_factor.code(), "desktop");
    assert!(caps.interactive_remote_pty);
    assert!(caps.local_pty);
    assert!(caps.local_workspace_tools);
    assert!(caps.local_agent_host);
    assert!(caps.desktop_drag_and_split);
    assert!(caps.split_diff_view);
    assert!(!caps.collapse_advanced_settings);
    assert_eq!(caps.primary_nav, PrimaryNavMode::DesktopSidebar);
    assert!(caps.shows_runtime_nav());
    assert_eq!(caps.default_runtime_tab(), "local");
    assert_eq!(caps.default_files_scope(), "local");
  }

  #[test]
  fn desktop_non_unix_capabilities_disable_unix_local_tools_only() {
    let caps = ClientCapabilities::for_form_factor_with_unix_host(ClientFormFactor::Desktop, false);
    assert!(caps.interactive_remote_pty);
    assert!(!caps.local_pty);
    assert!(!caps.local_workspace_tools);
    assert!(!caps.local_agent_host);
    assert!(caps.desktop_drag_and_split);
    assert!(caps.split_diff_view);
    assert!(!caps.collapse_advanced_settings);
    assert!(caps.shows_runtime_nav());
    assert_eq!(caps.default_runtime_tab(), "terminals");
    assert_eq!(caps.default_files_scope(), "remote");
  }

  #[test]
  fn web_capabilities_keep_remote_pty_and_split_workbench_without_local_host_tools() {
    let caps = ClientCapabilities::for_form_factor_with_unix_host(ClientFormFactor::Web, true);
    assert!(caps.form_factor.is_web());
    assert_eq!(caps.form_factor.code(), "web");
    assert!(caps.interactive_remote_pty);
    assert!(!caps.local_pty);
    assert!(!caps.local_workspace_tools);
    assert!(!caps.local_agent_host);
    assert!(caps.desktop_drag_and_split);
    assert!(caps.split_diff_view);
    assert!(!caps.collapse_advanced_settings);
    assert_eq!(caps.primary_nav, PrimaryNavMode::DesktopSidebar);
    assert!(caps.shows_runtime_nav());
    assert_eq!(caps.default_runtime_tab(), "terminals");
    assert_eq!(caps.default_files_scope(), "remote");
  }

  #[test]
  fn mobile_capabilities_hide_interactive_pty_and_desktop_chrome() {
    let caps = ClientCapabilities::for_form_factor_with_unix_host(ClientFormFactor::Mobile, true);
    assert!(caps.form_factor.is_mobile());
    assert_eq!(caps.form_factor.code(), "mobile");
    assert!(!caps.interactive_remote_pty);
    assert!(!caps.local_pty);
    assert!(!caps.local_workspace_tools);
    assert!(!caps.local_agent_host);
    assert!(!caps.desktop_drag_and_split);
    assert!(!caps.split_diff_view);
    assert!(caps.collapse_advanced_settings);
    assert_eq!(caps.primary_nav, PrimaryNavMode::MobileCompanionTabs);
    assert!(!caps.shows_runtime_nav());
    assert_eq!(caps.default_runtime_tab(), "jobs");
    assert_eq!(caps.default_files_scope(), "remote");
  }

  #[test]
  fn local_module_support_helpers_stay_aligned_with_current_capabilities() {
    let current = ClientCapabilities::current();
    assert_eq!(is_local_fs_supported(), current.local_workspace_tools);
    assert_eq!(is_local_pty_supported(), current.local_pty);
    assert_eq!(is_local_agent_supported(), current.local_agent_host);
    if current.form_factor.is_desktop() {
      assert_eq!(current.local_pty, is_unix_desktop_target());
    }
  }
}
