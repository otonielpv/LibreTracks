// Copyright 2021-2025 Tauri Programme within The Commons Conservancy
// SPDX-License-Identifier: Apache-2.0

//! LIBRETRACKS PATCH: the UIScene lifecycle, which the iOS 27 SDK makes
//! mandatory (UIKit traps at launch without it). A single-scene backport of
//! what tao 0.35+ does; see LIBRETRACKS_PATCH.md.

use std::{
  ffi::{c_char, CStr},
  ptr,
  sync::atomic::{AtomicBool, AtomicPtr, Ordering},
};

use objc2::runtime::{
  AnyClass as Class, AnyObject as Object, AnyProtocol, ClassBuilder as ClassDecl, Sel,
};

use crate::{
  event::Event,
  platform_impl::platform::{
    app_state,
    event_loop::EventWrapper,
    ffi::{id, nil, CGRect, NSStringRust, NSUInteger},
  },
};

#[link(name = "UIKit", kind = "framework")]
extern "C" {
  pub static UISceneWillConnectNotification: id;
  static UIWindowSceneSessionRoleApplication: id;
}

#[link(name = "Foundation", kind = "framework")]
extern "C" {
  static NSUserActivityTypeBrowsingWeb: id;
}

/// The connected scene that shows the app. Not retained: UIKit owns it and
/// `sceneDidDisconnect:` clears it. Main thread only.
static APP_SCENE: AtomicPtr<Object> = AtomicPtr::new(ptr::null_mut());
static DID_CONNECT: AtomicBool = AtomicBool::new(false);

unsafe fn ns_string(text: &str) -> id {
  let string: id = NSStringRust::alloc(nil).init_str(text);
  msg_send![string, autorelease]
}

/// Whether Info.plist adopts scenes. Such an app is set up when its scene
/// connects, not in `didFinishLaunching`, so the first window is created with
/// a scene to live in.
pub unsafe fn scene_lifecycle_enabled() -> bool {
  let bundle: id = msg_send![class!(NSBundle), mainBundle];
  let manifest: id = msg_send![
    bundle,
    objectForInfoDictionaryKey: ns_string("UIApplicationSceneManifest")
  ];
  !manifest.is_null()
}

pub unsafe fn did_connect() -> bool {
  DID_CONNECT.load(Ordering::Relaxed)
}

/// Puts a window in the app's scene; without one it is never displayed.
pub unsafe fn attach_window(window: id, fill_scene: bool) {
  let scene = APP_SCENE.load(Ordering::Relaxed);
  if scene.is_null() {
    return;
  }
  let current: id = msg_send![window, windowScene];
  if current != scene {
    let () = msg_send![window, setWindowScene: scene];
  }
  if fill_scene {
    let space: id = msg_send![scene, coordinateSpace];
    let bounds: CGRect = msg_send![space, bounds];
    let () = msg_send![window, setFrame: bounds];
  }
}

// External displays connect scenes too, with their own role and delegate.
unsafe fn is_app_scene(scene: id) -> bool {
  let session: id = msg_send![scene, session];
  if session.is_null() {
    return false;
  }
  let role: id = msg_send![session, role];
  if role.is_null() {
    return false;
  }
  msg_send![role, isEqualToString: UIWindowSceneSessionRoleApplication]
}

unsafe fn connect_scene(scene: id) {
  APP_SCENE.store(scene, Ordering::Relaxed);
  let first = !DID_CONNECT.swap(true, Ordering::Relaxed);
  if first {
    app_state::on_app_ready();
  }
  // Windows created before the scene, or left behind by a scene the system
  // discarded in the background: this one shows them.
  app_state::attach_windows_to_scene();
}

/// Takes over a scene that iOS restored with another delegate (or none): it
/// keeps the session of the previous app version across updates, and that
/// version had no scenes. See tauri-apps/tao#1491.
pub unsafe fn adopt_restored_scene(scene: id) {
  if scene.is_null() || !is_app_scene(scene) {
    return;
  }
  let delegate: id = msg_send![scene, delegate];
  if !delegate.is_null() {
    let ours: bool = msg_send![delegate, isKindOfClass: delegate_class()];
    if ours {
      return;
    }
  }
  log::warn!("the scene connected without TaoSceneDelegate, taking it over");
  let delegate: id = msg_send![delegate_class(), new];
  // the scene retains its delegate
  let () = msg_send![scene, setDelegate: delegate];
  let () = msg_send![delegate, release];
  connect_scene(scene);
}

/// `NSURL` to `Url`; `None` (logged) instead of a panic for one that does not parse.
pub unsafe fn parse_url(url: id) -> Option<url::Url> {
  if url.is_null() {
    return None;
  }
  let absolute: id = msg_send![url, absoluteString];
  if absolute.is_null() {
    return None;
  }
  let bytes: *const c_char = msg_send![absolute, UTF8String];
  if bytes.is_null() {
    return None;
  }
  match url::Url::parse(&CStr::from_ptr(bytes).to_string_lossy()) {
    Ok(url) => Some(url),
    Err(error) => {
      log::error!("ignoring a URL that does not parse: {error}");
      None
    }
  }
}

unsafe fn open_urls(urls: Vec<url::Url>) {
  if !urls.is_empty() {
    app_state::handle_nonuser_event(EventWrapper::StaticEvent(Event::Opened { urls }));
  }
}

unsafe fn for_each_in_set(set: id, mut f: impl FnMut(id)) {
  if set.is_null() {
    return;
  }
  let objects: id = msg_send![set, allObjects];
  let count: NSUInteger = msg_send![objects, count];
  for index in 0..count {
    let object: id = msg_send![objects, objectAtIndex: index];
    f(object);
  }
}

unsafe fn urls_from_contexts(contexts: id) -> Vec<url::Url> {
  let mut urls = Vec::new();
  for_each_in_set(contexts, |context| {
    let url: id = msg_send![context, URL];
    urls.extend(parse_url(url));
  });
  urls
}

// only universal links: other activities (Handoff) can carry a web page too
unsafe fn universal_link(activity: id) -> Option<url::Url> {
  let kind: id = msg_send![activity, activityType];
  if kind.is_null() {
    return None;
  }
  let browsing: bool =
    msg_send![kind, isEqualToString: NSUserActivityTypeBrowsingWeb];
  if !browsing {
    return None;
  }
  let url: id = msg_send![activity, webpageURL];
  parse_url(url)
}

/// `TaoSceneDelegate`, named in `UISceneConfigurations` of Info.plist.
pub unsafe fn delegate_class() -> &'static Class {
  extern "C" fn will_connect(_: &Object, _: Sel, scene: id, _session: id, options: id) {
    unsafe {
      if !is_app_scene(scene) {
        return;
      }
      connect_scene(scene);
      if options.is_null() {
        return;
      }
      // A link that launches the app only arrives here. UIKit leaves both sets
      // nil when there is none.
      let contexts: id = msg_send![options, URLContexts];
      let mut urls = urls_from_contexts(contexts);
      let activities: id = msg_send![options, userActivities];
      for_each_in_set(activities, |activity| urls.extend(universal_link(activity)));
      open_urls(urls);
    }
  }

  extern "C" fn did_disconnect(_: &Object, _: Sel, scene: id) {
    // The window outlives its scene: the next one to connect adopts it.
    let _ = APP_SCENE.compare_exchange(
      scene,
      ptr::null_mut(),
      Ordering::Relaxed,
      Ordering::Relaxed,
    );
  }

  // The application delegate stops getting these two with scenes.
  extern "C" fn did_become_active(_: &Object, _: Sel, _scene: id) {
    unsafe { app_state::handle_nonuser_event(EventWrapper::StaticEvent(Event::Resumed)) }
  }

  extern "C" fn will_resign_active(_: &Object, _: Sel, _scene: id) {
    unsafe { app_state::handle_nonuser_event(EventWrapper::StaticEvent(Event::Suspended)) }
  }

  extern "C" fn open_url_contexts(_: &Object, _: Sel, _scene: id, contexts: id) {
    unsafe { open_urls(urls_from_contexts(contexts)) }
  }

  extern "C" fn continue_activity(_: &Object, _: Sel, _scene: id, activity: id) {
    unsafe { open_urls(universal_link(activity).into_iter().collect()) }
  }

  // iPadOS 26+ draws window controls over the content; this is the discreet style.
  extern "C" fn windowing_control_style(_: &Object, _: Sel, _scene: id) -> id {
    match Class::get(c"UISceneWindowingControlStyle") {
      Some(class) => unsafe { msg_send![class, minimalStyle] },
      None => nil,
    }
  }

  static mut CLASS: Option<&'static Class> = None;
  if CLASS.is_none() {
    let mut decl = ClassDecl::new(c"TaoSceneDelegate", class!(UIResponder))
      .expect("Failed to declare class `TaoSceneDelegate`");
    if let Some(protocol) = AnyProtocol::get(c"UIWindowSceneDelegate") {
      decl.add_protocol(protocol);
    }
    decl.add_method(
      sel!(scene:willConnectToSession:options:),
      will_connect as extern "C" fn(_, _, _, _, _),
    );
    decl.add_method(
      sel!(sceneDidDisconnect:),
      did_disconnect as extern "C" fn(_, _, _),
    );
    decl.add_method(
      sel!(sceneDidBecomeActive:),
      did_become_active as extern "C" fn(_, _, _),
    );
    decl.add_method(
      sel!(sceneWillResignActive:),
      will_resign_active as extern "C" fn(_, _, _),
    );
    decl.add_method(
      sel!(scene:openURLContexts:),
      open_url_contexts as extern "C" fn(_, _, _, _),
    );
    decl.add_method(
      sel!(scene:continueUserActivity:),
      continue_activity as extern "C" fn(_, _, _, _),
    );
    decl.add_method(
      sel!(preferredWindowingControlStyleForScene:),
      windowing_control_style as extern "C" fn(_, _, _) -> _,
    );
    CLASS = Some(decl.register());
  }
  CLASS.unwrap()
}
