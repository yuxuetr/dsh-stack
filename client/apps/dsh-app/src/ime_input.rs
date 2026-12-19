//! IME-safe and async-IPC-safe `Input` and `Textarea` wrappers styled via `dioxus-shadcn`.
//!
//! In Dioxus 0.7, `<input value>` and `<textarea value>` are `volatile` attributes: every
//! component re-render re-sends `set_attribute("value", ...)` across the async `WKWebView` IPC
//! bridge, even when the string did not change. When an iOS/macOS CJK IME composition is active
//! (or while typing rapidly over async IPC), that write-back hits `node.value = ...` and causes
//! `WKWebView` to abort composition, discard keystrokes, and drop the caret.
//!
//! These drop-in components reuse `dioxus-shadcn` styling, variants, sizes, and touch density
//! verbatim while using non-volatile `initial_value` (`node.defaultValue`) for local edits,
//! buffering CJK IME composition until `compositionend`/`blur`, and cleanly remounting via a
//! keyed single-item iterator only when an external programmatic prop change arrives.

use std::cell::RefCell;
use std::rc::Rc;

use dioxus::prelude::*;
pub use dioxus_shadcn::{InputSize, InputVariant, TextareaSize, TextareaVariant};
use dioxus_shadcn::{
  density_control_class, input_class, input_styled_class, textarea_class, textarea_styled_class,
  use_density,
};

/// Pure IME + async-IPC synchronization state for controlled `<input>` / `<textarea>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ImeSyncState {
  last_synced: String,
  rendered_dom_value: String,
  remount_key: u64,
  composing: bool,
  pending_composed: Option<String>,
  focused: bool,
  restore_focus_next_mount: bool,
}

impl ImeSyncState {
  pub(crate) fn new(initial: String) -> Self {
    Self {
      last_synced: initial.clone(),
      rendered_dom_value: initial,
      remount_key: 0,
      composing: false,
      pending_composed: None,
      focused: false,
      restore_focus_next_mount: false,
    }
  }

  /// Reconcile an incoming parent `value` prop with local DOM state.
  ///
  /// Local user edits match `last_synced` and emit zero DOM mutations (`initial_value` is
  /// non-volatile and `remount_key` stays unchanged). Any external programmatic change (such as
  /// clearing a composer after submit, switching sessions, or loading another record into an edit
  /// dialog) bumps `remount_key` so a clean element mounts with `initial_value = incoming`.
  pub(crate) fn reconcile_prop(&mut self, incoming: &str) -> (String, u64) {
    if incoming != self.last_synced {
      self.last_synced.clear();
      self.last_synced.push_str(incoming);
      self.rendered_dom_value.clear();
      self.rendered_dom_value.push_str(incoming);
      self.pending_composed = None;
      self.composing = false;
      self.remount_key = self.remount_key.wrapping_add(1);
      self.restore_focus_next_mount = self.focused;
    }
    (self.rendered_dom_value.clone(), self.remount_key)
  }

  pub(crate) fn on_composition_start(&mut self) {
    self.composing = true;
  }

  pub(crate) fn on_input(&mut self, next_value: String) -> Option<String> {
    if self.composing {
      self.pending_composed = Some(next_value);
      return None;
    }
    self.pending_composed = None;
    self.last_synced = next_value.clone();
    Some(next_value)
  }

  pub(crate) fn on_composition_end(&mut self) -> Option<String> {
    self.composing = false;
    self.flush_pending()
  }

  pub(crate) fn on_focus(&mut self) {
    self.focused = true;
  }

  pub(crate) fn on_blur(&mut self) -> Option<String> {
    self.focused = false;
    self.composing = false;
    self.flush_pending()
  }

  pub(crate) fn take_restore_focus(&mut self) -> bool {
    let restore = self.restore_focus_next_mount;
    self.restore_focus_next_mount = false;
    restore
  }

  fn flush_pending(&mut self) -> Option<String> {
    let val = self.pending_composed.take()?;
    if val == self.last_synced {
      return None;
    }
    self.last_synced = val.clone();
    Some(val)
  }
}

fn compose_user_class(density_cls: &str, class: &str) -> String {
  if density_cls.is_empty() {
    class.to_string()
  } else if class.is_empty() {
    density_cls.to_string()
  } else {
    format!("{density_cls} {class}")
  }
}

/// Drop-in IME-safe controlled single-line input styled with `dioxus-shadcn`.
#[component]
pub fn Input(
  #[props(default)] value: String,
  #[props(default)] placeholder: String,
  #[props(default)] size: InputSize,
  #[props(default)] variant: InputVariant,
  #[props(default)] class: String,
  #[props(default)] disabled: bool,
  #[props(default)] invalid: bool,
  #[props(default)] on_value_change: Option<EventHandler<String>>,
  #[props(default)] onkeydown: Option<EventHandler<KeyboardEvent>>,
  #[props(default)] onkeyup: Option<EventHandler<KeyboardEvent>>,
  #[props(default)] onfocus: Option<EventHandler<FocusEvent>>,
  #[props(default)] onblur: Option<EventHandler<FocusEvent>>,
  #[props(default)] oncompositionstart: Option<EventHandler<CompositionEvent>>,
  #[props(default)] oncompositionend: Option<EventHandler<CompositionEvent>>,
  #[props(extends = GlobalAttributes, extends = input)] attributes: Vec<Attribute>,
) -> Element {
  let sync = use_hook(|| Rc::new(RefCell::new(ImeSyncState::new(value.clone()))));
  let (dom_value, remount_key) = sync.borrow_mut().reconcile_prop(&value);

  let merged_user = compose_user_class(density_control_class(use_density()), &class);
  let class = if size == InputSize::Md && variant == InputVariant::Default {
    input_class(invalid, &merged_user)
  } else {
    input_styled_class(size, variant, invalid, &merged_user)
  };

  rsx! {
    for mount_gen in [remount_key] {
      {
        let sync_mount = Rc::clone(&sync);
        let sync_input = Rc::clone(&sync);
        let sync_focus = Rc::clone(&sync);
        let sync_blur = Rc::clone(&sync);
        let sync_comp_start = Rc::clone(&sync);
        let sync_comp_end = Rc::clone(&sync);
        rsx! {
          input {
            key: "{mount_gen}",
            class: "{class}",
            initial_value: "{dom_value}",
            placeholder: "{placeholder}",
            disabled,
            "aria-invalid": invalid.to_string(),
            onmounted: move |evt: MountedEvent| {
              if sync_mount.borrow_mut().take_restore_focus() {
                let data = evt.data();
                spawn(async move {
                  let _ = data.set_focus(true).await;
                });
              }
            },
            oninput: move |event: FormEvent| {
              let emitted = sync_input.borrow_mut().on_input(event.value());
              if let (Some(val), Some(handler)) = (emitted, on_value_change) {
                handler.call(val);
              }
            },
            onkeydown: move |event: KeyboardEvent| {
              if let Some(handler) = onkeydown {
                handler.call(event);
              }
            },
            onkeyup: move |event: KeyboardEvent| {
              if let Some(handler) = onkeyup {
                handler.call(event);
              }
            },
            onfocus: move |event: FocusEvent| {
              sync_focus.borrow_mut().on_focus();
              if let Some(handler) = onfocus {
                handler.call(event);
              }
            },
            onblur: move |event: FocusEvent| {
              let flushed = sync_blur.borrow_mut().on_blur();
              if let (Some(val), Some(handler)) = (flushed, on_value_change) {
                handler.call(val);
              }
              if let Some(handler) = onblur {
                handler.call(event);
              }
            },
            oncompositionstart: move |event: CompositionEvent| {
              sync_comp_start.borrow_mut().on_composition_start();
              if let Some(handler) = oncompositionstart {
                handler.call(event);
              }
            },
            oncompositionend: move |event: CompositionEvent| {
              let flushed = sync_comp_end.borrow_mut().on_composition_end();
              if let (Some(val), Some(handler)) = (flushed, on_value_change) {
                handler.call(val);
              }
              if let Some(handler) = oncompositionend {
                handler.call(event);
              }
            },
            ..attributes.clone(),
          }
        }
      }
    }
  }
}

/// Drop-in IME-safe controlled multi-line textarea styled with `dioxus-shadcn`.
#[component]
pub fn Textarea(
  #[props(default)] value: String,
  #[props(default)] placeholder: String,
  #[props(default)] size: TextareaSize,
  #[props(default)] variant: TextareaVariant,
  #[props(default)] class: String,
  #[props(default)] disabled: bool,
  #[props(default)] invalid: bool,
  #[props(default)] on_value_change: Option<EventHandler<String>>,
  #[props(default)] onkeydown: Option<EventHandler<KeyboardEvent>>,
  #[props(default)] onkeyup: Option<EventHandler<KeyboardEvent>>,
  #[props(default)] onfocus: Option<EventHandler<FocusEvent>>,
  #[props(default)] onblur: Option<EventHandler<FocusEvent>>,
  #[props(default)] oncompositionstart: Option<EventHandler<CompositionEvent>>,
  #[props(default)] oncompositionend: Option<EventHandler<CompositionEvent>>,
  #[props(extends = GlobalAttributes, extends = textarea)] attributes: Vec<Attribute>,
) -> Element {
  let sync = use_hook(|| Rc::new(RefCell::new(ImeSyncState::new(value.clone()))));
  let (dom_value, remount_key) = sync.borrow_mut().reconcile_prop(&value);

  let merged_user = compose_user_class(density_control_class(use_density()), &class);
  let class = if size == TextareaSize::Md && variant == TextareaVariant::Default {
    textarea_class(invalid, &merged_user)
  } else {
    textarea_styled_class(size, variant, invalid, &merged_user)
  };

  rsx! {
    for mount_gen in [remount_key] {
      {
        let sync_mount = Rc::clone(&sync);
        let sync_input = Rc::clone(&sync);
        let sync_focus = Rc::clone(&sync);
        let sync_blur = Rc::clone(&sync);
        let sync_comp_start = Rc::clone(&sync);
        let sync_comp_end = Rc::clone(&sync);
        rsx! {
          textarea {
            key: "{mount_gen}",
            class: "{class}",
            initial_value: "{dom_value}",
            placeholder: "{placeholder}",
            disabled,
            "aria-invalid": invalid.to_string(),
            onmounted: move |evt: MountedEvent| {
              if sync_mount.borrow_mut().take_restore_focus() {
                let data = evt.data();
                spawn(async move {
                  let _ = data.set_focus(true).await;
                });
              }
            },
            oninput: move |event: FormEvent| {
              let emitted = sync_input.borrow_mut().on_input(event.value());
              if let (Some(val), Some(handler)) = (emitted, on_value_change) {
                handler.call(val);
              }
            },
            onkeydown: move |event: KeyboardEvent| {
              if let Some(handler) = onkeydown {
                handler.call(event);
              }
            },
            onkeyup: move |event: KeyboardEvent| {
              if let Some(handler) = onkeyup {
                handler.call(event);
              }
            },
            onfocus: move |event: FocusEvent| {
              sync_focus.borrow_mut().on_focus();
              if let Some(handler) = onfocus {
                handler.call(event);
              }
            },
            onblur: move |event: FocusEvent| {
              let flushed = sync_blur.borrow_mut().on_blur();
              if let (Some(val), Some(handler)) = (flushed, on_value_change) {
                handler.call(val);
              }
              if let Some(handler) = onblur {
                handler.call(event);
              }
            },
            oncompositionstart: move |event: CompositionEvent| {
              sync_comp_start.borrow_mut().on_composition_start();
              if let Some(handler) = oncompositionstart {
                handler.call(event);
              }
            },
            oncompositionend: move |event: CompositionEvent| {
              let flushed = sync_comp_end.borrow_mut().on_composition_end();
              if let (Some(val), Some(handler)) = (flushed, on_value_change) {
                handler.call(val);
              }
              if let Some(handler) = oncompositionend {
                handler.call(event);
              }
            },
            ..attributes.clone(),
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
  fn chinese_ime_buffers_until_composition_end_without_dom_echo() {
    let mut state = ImeSyncState::new(String::new());
    assert_eq!(state.reconcile_prop(""), ("".to_string(), 0));

    state.on_composition_start();
    assert_eq!(state.on_input("y".to_string()), None);
    assert_eq!(state.on_input("y\u{2006}e".to_string()), None);
    // Unrelated parent re-render during composition emits no DOM mutation or remount.
    assert_eq!(state.reconcile_prop(""), ("".to_string(), 0));

    // WebKit fires final committed `input` right before `compositionend`.
    assert_eq!(state.on_input("夜影".to_string()), None);
    assert_eq!(state.on_composition_end(), Some("夜影".to_string()));

    // Parent passes committed value back -> zero DOM write-back, same key.
    assert_eq!(state.reconcile_prop("夜影"), ("".to_string(), 0));
  }

  #[test]
  fn rapid_non_ime_edits_avoid_dom_echo_and_external_updates_remount_cleanly() {
    let mut state = ImeSyncState::new("https://".to_string());
    state.on_focus();
    assert_eq!(state.reconcile_prop("https://"), ("https://".to_string(), 0));

    assert_eq!(
      state.on_input("https://dsh.example.com".to_string()),
      Some("https://dsh.example.com".to_string())
    );
    // Local edit reflected by parent -> no DOM overwrite, no remount.
    assert_eq!(
      state.reconcile_prop("https://dsh.example.com"),
      ("https://".to_string(), 0)
    );

    // Programmatic update to a different value remounts with fresh defaultValue & restores focus.
    assert_eq!(
      state.reconcile_prop("http://127.0.0.1:23080"),
      ("http://127.0.0.1:23080".to_string(), 1)
    );
    assert!(state.take_restore_focus());
    assert!(!state.take_restore_focus());

    // User types again, then parent resets back to exact previous value -> remounts cleanly.
    assert_eq!(
      state.on_input("http://127.0.0.1:23080/x".to_string()),
      Some("http://127.0.0.1:23080/x".to_string())
    );
    assert_eq!(
      state.reconcile_prop("http://127.0.0.1:23080"),
      ("http://127.0.0.1:23080".to_string(), 2)
    );
    assert!(state.take_restore_focus());
  }

  #[test]
  fn blur_flushes_uncommitted_composition_and_external_reset_does_not_steal_focus() {
    let mut state = ImeSyncState::new(String::new());
    state.on_focus();
    state.on_composition_start();
    assert_eq!(state.on_input("dsh".to_string()), None);
    assert_eq!(state.on_blur(), Some("dsh".to_string()));
    assert_eq!(state.reconcile_prop("dsh"), ("".to_string(), 0));

    // External reset after blur remounts cleanly without stealing focus back.
    assert_eq!(state.reconcile_prop(""), ("".to_string(), 1));
    assert!(!state.take_restore_focus());
  }

  #[test]
  fn ssr_renders_input_and_textarea_with_shadcn_classes_and_attributes() {
    fn app() -> Element {
      rsx! {
        Input {
          id: "host-url",
          size: InputSize::Sm,
          r#type: "url",
          inputmode: "url",
          autocapitalize: "none",
          value: "https://",
        }
        Textarea {
          id: "composer",
          size: TextareaSize::Sm,
          value: "hello",
        }
      }
    }
    let mut dom = VirtualDom::new(app);
    dom.rebuild_in_place();
    let html = dioxus_ssr::render(&dom);
    assert!(html.contains(r#"id="host-url""#), "{html}");
    assert!(html.contains(r#"type="url""#), "{html}");
    assert!(html.contains(r#"inputmode="url""#), "{html}");
    assert!(html.contains(r#"autocapitalize="none""#), "{html}");
    assert!(html.contains(r#"id="composer""#), "{html}");
  }
}
