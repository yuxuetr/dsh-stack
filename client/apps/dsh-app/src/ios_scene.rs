//! iOS 27+ `UISceneDelegate` compatibility bridge and cross-platform foreground-resume notifier.
//!
//! iOS 27 enforces `UIApplicationSceneManifest` on binaries linked against the iOS 27 SDK.
//! `tao 0.34` creates its `TaoUIWindow` (holding the Dioxus `WKWebView`) inside `AppDelegate`
//! without a `UISceneDelegate`; this lightweight delegate adopts the scene lifecycle, binds
//! `TaoUIWindow` onto the active `UIWindowScene`, and broadcasts foreground resume signals so
//! `dsh-client-rs` can immediately probe `/healthz` and reconnect `/api/remote.mux`.

use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use tokio::sync::watch;

static FOREGROUND_SEQ: AtomicU64 = AtomicU64::new(0);
static FOREGROUND_TX: OnceLock<watch::Sender<u64>> = OnceLock::new();
static DEEP_LINK_SEQ: AtomicU64 = AtomicU64::new(0);
static DEEP_LINK_TX: OnceLock<watch::Sender<u64>> = OnceLock::new();
static PENDING_DEEP_LINKS: OnceLock<Mutex<VecDeque<String>>> = OnceLock::new();

fn foreground_sender() -> &'static watch::Sender<u64> {
  FOREGROUND_TX.get_or_init(|| {
    let (tx, _rx) = watch::channel(0u64);
    tx
  })
}

fn deep_link_sender() -> &'static watch::Sender<u64> {
  DEEP_LINK_TX.get_or_init(|| {
    let (tx, _rx) = watch::channel(0u64);
    tx
  })
}

fn deep_link_queue() -> &'static Mutex<VecDeque<String>> {
  PENDING_DEEP_LINKS.get_or_init(|| Mutex::new(VecDeque::new()))
}

/// Enqueue one incoming custom-scheme URL (e.g. `dsh://pair?...`) and wake subscribers.
pub fn push_incoming_deep_link(url: String) {
  let clean = url.trim().to_string();
  if clean.is_empty() {
    return;
  }
  if let Ok(mut queue) = deep_link_queue().lock() {
    while queue.len() >= 8 {
      let _ = queue.pop_front();
    }
    queue.push_back(clean);
  }
  let next = DEEP_LINK_SEQ.fetch_add(1, AtomicOrdering::Relaxed).wrapping_add(1);
  let _ = deep_link_sender().send(next);
}

/// Pop the next buffered incoming custom-scheme URL, if any.
pub fn take_pending_deep_link() -> Option<String> {
  deep_link_queue().lock().ok()?.pop_front()
}

/// Subscribe to incoming custom-scheme deep-link notifications across targets.
pub fn subscribe_deep_links() -> watch::Receiver<u64> {
  deep_link_sender().subscribe()
}

/// Signal that the app returned to foreground (iOS `sceneDidBecomeActive:`, Desktop wake/focus,
/// or Android/Web visibility restore) so active connections can fast-probe and reconnect.
pub fn notify_foreground_resume() {
  let next = FOREGROUND_SEQ.fetch_add(1, AtomicOrdering::Relaxed).wrapping_add(1);
  let _ = foreground_sender().send(next);
}

/// Subscribe to foreground-resume ticks across Mobile, Desktop, and Web targets.
pub fn subscribe_foreground_resume() -> watch::Receiver<u64> {
  foreground_sender().subscribe()
}

#[cfg(target_os = "ios")]
mod imp {
  use std::ffi::c_void;
  use std::ptr;
  use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};

  use objc2::encode::{Encode, Encoding};
  use objc2::runtime::{AnyClass, AnyObject, AnyProtocol, ClassBuilder, Sel};
  use objc2::{class, msg_send, sel};

  #[repr(C)]
  #[derive(Clone, Copy)]
  struct CGPoint {
    x: f64,
    y: f64,
  }

  #[repr(C)]
  #[derive(Clone, Copy)]
  struct CGSize {
    width: f64,
    height: f64,
  }

  #[repr(C)]
  #[derive(Clone, Copy)]
  struct CGRect {
    origin: CGPoint,
    size: CGSize,
  }

  unsafe impl Encode for CGPoint {
    const ENCODING: Encoding = Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
  }

  unsafe impl Encode for CGSize {
    const ENCODING: Encoding = Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]);
  }

  unsafe impl Encode for CGRect {
    const ENCODING: Encoding = Encoding::Struct("CGRect", &[CGPoint::ENCODING, CGSize::ENCODING]);
  }

  // `UIViewAutoresizingFlexibleWidth (1 << 1) | UIViewAutoresizingFlexibleHeight (1 << 4)`.
  const AUTORESIZE_FULL: usize = (1 << 1) | (1 << 4);

  static ACTIVE_SCENE: AtomicPtr<AnyObject> = AtomicPtr::new(ptr::null_mut());
  static ACTIVE_WINDOW: AtomicPtr<AnyObject> = AtomicPtr::new(ptr::null_mut());
  static ATTACHING: AtomicBool = AtomicBool::new(false);

  /// Only touch `tao`'s own `TaoUIWindow`; never hijack UIKit system windows such as
  /// `UITextEffectsWindow` or `UIRemoteKeyboardWindow` (doing so corrupts `scene.delegate.window`
  /// and triggers infinite recursion inside `UIInputWindowController.loadView` when the software
  /// keyboard opens).
  unsafe fn is_tao_window(win: *mut AnyObject) -> bool {
    if win.is_null() {
      return false;
    }
    let Some(tao_cls) = AnyClass::get(c"TaoUIWindow") else {
      return false;
    };
    unsafe { msg_send![win, isKindOfClass: tao_cls] }
  }

  fn rect_matches(a: CGRect, b: CGRect) -> bool {
    (a.origin.x - b.origin.x).abs() < 0.5
      && (a.origin.y - b.origin.y).abs() < 0.5
      && (a.size.width - b.size.width).abs() < 0.5
      && (a.size.height - b.size.height).abs() < 0.5
  }

  unsafe fn attach_window_to_scene(window: *mut AnyObject, scene: *mut AnyObject) {
    if scene.is_null() || !unsafe { is_tao_window(window) } {
      return;
    }
    if ATTACHING
      .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
      .is_err()
    {
      return;
    }

    let current_scene: *mut AnyObject = unsafe { msg_send![window, windowScene] };
    let scene_changed = current_scene != scene;
    if scene_changed {
      let () = unsafe { msg_send![window, setWindowScene: scene] };
    }
    let coord: *mut AnyObject = unsafe { msg_send![scene, coordinateSpace] };
    if !coord.is_null() {
      let bounds: CGRect = unsafe { msg_send![coord, bounds] };
      if bounds.size.width > 0.0 && bounds.size.height > 0.0 {
        let current_frame: CGRect = unsafe { msg_send![window, frame] };
        let frame_changed = !rect_matches(current_frame, bounds);
        if frame_changed || scene_changed {
          let () = unsafe { msg_send![window, setFrame: bounds] };
        }
        let root_vc: *mut AnyObject = unsafe { msg_send![window, rootViewController] };
        if !root_vc.is_null() {
          let root_view: *mut AnyObject = unsafe { msg_send![root_vc, view] };
          if !root_view.is_null() {
            let local = CGRect {
              origin: CGPoint { x: 0.0, y: 0.0 },
              size: bounds.size,
            };
            let rv_frame: CGRect = unsafe { msg_send![root_view, frame] };
            let mut needs_layout = scene_changed || frame_changed || !rect_matches(rv_frame, local);
            if needs_layout {
              let () = unsafe { msg_send![root_view, setFrame: local] };
              let () = unsafe { msg_send![root_view, setAutoresizingMask: AUTORESIZE_FULL] };
            }
            let subviews: *mut AnyObject = unsafe { msg_send![root_view, subviews] };
            if !subviews.is_null() {
              let count: usize = unsafe { msg_send![subviews, count] };
              for i in 0..count {
                let sub: *mut AnyObject = unsafe { msg_send![subviews, objectAtIndex: i] };
                if !sub.is_null() {
                  let sub_frame: CGRect = unsafe { msg_send![sub, frame] };
                  if scene_changed || frame_changed || !rect_matches(sub_frame, local) {
                    let () = unsafe { msg_send![sub, setFrame: local] };
                    let () = unsafe { msg_send![sub, setAutoresizingMask: AUTORESIZE_FULL] };
                    needs_layout = true;
                  }
                }
              }
            }
            if needs_layout {
              let () = unsafe { msg_send![root_view, setNeedsLayout] };
              let () = unsafe { msg_send![root_view, layoutIfNeeded] };
            }
          }
        }
      }
    }
    ACTIVE_WINDOW.store(window, Ordering::Release);
    let is_hidden: bool = unsafe { msg_send![window, isHidden] };
    if scene_changed || is_hidden {
      let () = unsafe { msg_send![window, makeKeyAndVisible] };
    }
    ATTACHING.store(false, Ordering::Release);
  }

  unsafe fn try_bind_existing_windows(scene: *mut AnyObject) -> bool {
    if scene.is_null() {
      return false;
    }
    let pending = ACTIVE_WINDOW.load(Ordering::Acquire);
    if unsafe { is_tao_window(pending) } {
      unsafe { attach_window_to_scene(pending, scene) };
      return true;
    }

    let app: *mut AnyObject = unsafe { msg_send![class!(UIApplication), sharedApplication] };
    if app.is_null() {
      return false;
    }
    let windows: *mut AnyObject = unsafe { msg_send![app, windows] };
    if windows.is_null() {
      return false;
    }
    let count: usize = unsafe { msg_send![windows, count] };
    let mut attached = false;
    for i in 0..count {
      let win: *mut AnyObject = unsafe { msg_send![windows, objectAtIndex: i] };
      if unsafe { is_tao_window(win) } {
        unsafe { attach_window_to_scene(win, scene) };
        attached = true;
      }
    }
    attached
  }

  unsafe fn enqueue_url_contexts(url_contexts: *mut AnyObject) {
    if url_contexts.is_null() {
      return;
    }
    let all_objects: *mut AnyObject = unsafe { msg_send![url_contexts, allObjects] };
    if all_objects.is_null() {
      return;
    }
    let count: usize = unsafe { msg_send![all_objects, count] };
    for i in 0..count {
      let ctx_obj: *mut AnyObject = unsafe { msg_send![all_objects, objectAtIndex: i] };
      if ctx_obj.is_null() {
        continue;
      }
      let ns_url: *mut AnyObject = unsafe { msg_send![ctx_obj, URL] };
      if ns_url.is_null() {
        continue;
      }
      let ns_str: *mut AnyObject = unsafe { msg_send![ns_url, absoluteString] };
      if ns_str.is_null() {
        continue;
      }
      let c_ptr: *const std::ffi::c_char = unsafe { msg_send![ns_str, UTF8String] };
      if !c_ptr.is_null() {
        if let Ok(url_str) = unsafe { std::ffi::CStr::from_ptr(c_ptr) }.to_str() {
          super::push_incoming_deep_link(url_str.to_string());
        }
      }
    }
  }

  unsafe extern "C" fn scene_will_connect(
    this: *mut AnyObject,
    _cmd: Sel,
    scene: *mut AnyObject,
    _session: *mut AnyObject,
    options: *mut AnyObject,
  ) {
    if !options.is_null() {
      let url_contexts: *mut AnyObject = unsafe { msg_send![options, URLContexts] };
      unsafe { enqueue_url_contexts(url_contexts) };
    }
    if scene.is_null() {
      return;
    }
    let is_window_scene: bool =
      unsafe { msg_send![scene, isKindOfClass: class!(UIWindowScene)] };
    if !is_window_scene {
      return;
    }
    ACTIVE_SCENE.store(scene, Ordering::Release);

    if !unsafe { try_bind_existing_windows(scene) } {
      // Retry shortly on the main run loop in case `tao` creates its `TaoUIWindow` on the next tick.
      let () = unsafe {
        msg_send![
          this,
          performSelector: sel!(dshBindPendingWindow),
          withObject: ptr::null_mut::<AnyObject>(),
          afterDelay: 0.05_f64
        ]
      };
    } else {
      // Re-sync subview bounds once `wry` finishes attaching its `WKWebView`.
      let () = unsafe {
        msg_send![
          this,
          performSelector: sel!(dshSyncLayout),
          withObject: ptr::null_mut::<AnyObject>(),
          afterDelay: 0.25_f64
        ]
      };
    }
  }

  unsafe extern "C" fn sync_layout(_this: *mut AnyObject, _cmd: Sel) {
    let scene = ACTIVE_SCENE.load(Ordering::Acquire);
    if !scene.is_null() {
      let _ = unsafe { try_bind_existing_windows(scene) };
    }
  }

  unsafe extern "C" fn scene_did_become_active(
    _this: *mut AnyObject,
    _cmd: Sel,
    scene: *mut AnyObject,
  ) {
    if !scene.is_null() {
      let _ = unsafe { try_bind_existing_windows(scene) };
    }
    super::notify_foreground_resume();
  }

  unsafe extern "C" fn scene_open_url_contexts(
    _this: *mut AnyObject,
    _cmd: Sel,
    scene: *mut AnyObject,
    url_contexts: *mut AnyObject,
  ) {
    if !scene.is_null() {
      let _ = unsafe { try_bind_existing_windows(scene) };
    }
    unsafe { enqueue_url_contexts(url_contexts) };
    super::notify_foreground_resume();
  }

  unsafe extern "C" fn bind_pending_window(this: *mut AnyObject, _cmd: Sel) {
    let scene = ACTIVE_SCENE.load(Ordering::Acquire);
    if !scene.is_null() && !unsafe { try_bind_existing_windows(scene) } {
      let () = unsafe {
        msg_send![
          this,
          performSelector: sel!(dshBindPendingWindow),
          withObject: ptr::null_mut::<AnyObject>(),
          afterDelay: 0.1_f64
        ]
      };
    }
  }

  unsafe extern "C" fn window_getter(_this: *mut AnyObject, _cmd: Sel) -> *mut AnyObject {
    ACTIVE_WINDOW.load(Ordering::Acquire)
  }

  unsafe extern "C" fn window_setter(_this: *mut AnyObject, _cmd: Sel, win: *mut AnyObject) {
    if win.is_null() || unsafe { is_tao_window(win) } {
      ACTIVE_WINDOW.store(win, Ordering::Release);
    }
  }

  unsafe extern "C" fn on_window_notification(
    _this: *mut AnyObject,
    _cmd: Sel,
    notification: *mut AnyObject,
  ) {
    if notification.is_null() {
      return;
    }
    let win: *mut AnyObject = unsafe { msg_send![notification, object] };
    // Ignore UIKit internal windows (UITextEffectsWindow, UIRemoteKeyboardWindow, etc.).
    if !unsafe { is_tao_window(win) } {
      return;
    }
    ACTIVE_WINDOW.store(win, Ordering::Release);
    let scene = ACTIVE_SCENE.load(Ordering::Acquire);
    if !scene.is_null() {
      let current_scene: *mut AnyObject = unsafe { msg_send![win, windowScene] };
      if current_scene != scene {
        unsafe { attach_window_to_scene(win, scene) };
      }
    }
  }

  /// Register `DshSceneDelegate` and window visibility observers before `UIApplicationMain`.
  pub fn register_scene_delegate() {
    if AnyClass::get(c"DshSceneDelegate").is_some() {
      return;
    }
    let Some(mut builder) = ClassBuilder::new(c"DshSceneDelegate", class!(UIResponder)) else {
      return;
    };
    if let Some(proto) = AnyProtocol::get(c"UISceneDelegate") {
      builder.add_protocol(proto);
    }
    if let Some(proto) = AnyProtocol::get(c"UIWindowSceneDelegate") {
      builder.add_protocol(proto);
    }
    unsafe {
      builder.add_method(
        sel!(scene:willConnectToSession:options:),
        scene_will_connect
          as unsafe extern "C" fn(
            *mut AnyObject,
            Sel,
            *mut AnyObject,
            *mut AnyObject,
            *mut AnyObject,
          ),
      );
      builder.add_method(
        sel!(dshBindPendingWindow),
        bind_pending_window as unsafe extern "C" fn(*mut AnyObject, Sel),
      );
      builder.add_method(
        sel!(dshSyncLayout),
        sync_layout as unsafe extern "C" fn(*mut AnyObject, Sel),
      );
      builder.add_method(
        sel!(sceneDidBecomeActive:),
        scene_did_become_active as unsafe extern "C" fn(*mut AnyObject, Sel, *mut AnyObject),
      );
      builder.add_method(
        sel!(scene:openURLContexts:),
        scene_open_url_contexts
          as unsafe extern "C" fn(*mut AnyObject, Sel, *mut AnyObject, *mut AnyObject),
      );
      builder.add_method(
        sel!(window),
        window_getter as unsafe extern "C" fn(*mut AnyObject, Sel) -> *mut AnyObject,
      );
      builder.add_method(
        sel!(setWindow:),
        window_setter as unsafe extern "C" fn(*mut AnyObject, Sel, *mut AnyObject),
      );
      builder.add_method(
        sel!(dshHandleWindowNotice:),
        on_window_notification as unsafe extern "C" fn(*mut AnyObject, Sel, *mut AnyObject),
      );
      let cls = builder.register();

      // Keep one long-lived observer instance listening for `TaoUIWindow` becoming visible/key.
      let observer: *mut AnyObject = msg_send![cls, new];
      let center: *mut AnyObject = msg_send![class!(NSNotificationCenter), defaultCenter];
      if !observer.is_null() && !center.is_null() {
        for name_bytes in [
          c"UIWindowDidBecomeVisibleNotification",
          c"UIWindowDidBecomeKeyNotification",
        ] {
          let ns_name: *mut AnyObject =
            msg_send![class!(NSString), stringWithUTF8String: name_bytes.as_ptr()];
          if !ns_name.is_null() {
            let () = msg_send![
              center,
              addObserver: observer,
              selector: sel!(dshHandleWindowNotice:),
              name: ns_name,
              object: ptr::null_mut::<c_void>()
            ];
          }
        }
      }
    }
  }
}

#[cfg(target_os = "ios")]
pub use imp::register_scene_delegate;

#[cfg(not(target_os = "ios"))]
pub fn register_scene_delegate() {}
