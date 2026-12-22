#![allow(deprecated)]
use super::*;
use objc2::{
    AnyThread, DefinedClass, define_class, msg_send,
    rc::Retained,
    runtime::{AnyClass, AnyObject, ProtocolObject},
};
use objc2_foundation::{
    NSArray, NSBundle, NSDate, NSObject, NSObjectProtocol, NSRunLoop, NSString, NSUserNotification,
    NSUserNotificationAction, NSUserNotificationCenter, NSUserNotificationCenterDelegate,
};
use std::{cell::RefCell, collections::{HashMap, HashSet}};

#[link(name = "AppKit", kind = "framework")]
unsafe extern "C" {}
#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGSessionCopyCurrentDictionary() -> *mut AnyObject;
}

/// Whether the login session's screen is locked.
fn screen_locked() -> bool {
    // The CFDictionary is toll-free bridged to NSDictionary; Retained releases it.
    let Some(session) = (unsafe { Retained::from_raw(CGSessionCopyCurrentDictionary()) }) else {
        return false;
    };
    let value: Option<Retained<AnyObject>> = unsafe {
        msg_send![&*session, objectForKey: &*NSString::from_str("CGSSessionScreenIsLocked")]
    };
    value.is_some_and(|v| unsafe { msg_send![&*v, boolValue] })
}
/// How often the helper looks for its notifications in the system's list.
const VISIBLE_CHECK: Duration = Duration::from_secs(1);
#[derive(Default)]
struct State {
    /// Clicks by notification identifier, taken by the serve loop.
    results: RefCell<Vec<(String, Value)>>,
}
define_class!(
    #[unsafe(super(NSObject))]
    #[name = "GraffittyNotificationDelegate"]
    #[ivars = State]
    struct Delegate;
    unsafe impl NSObjectProtocol for Delegate {}
    unsafe impl NSUserNotificationCenterDelegate for Delegate {
        #[unsafe(method(userNotificationCenter:shouldPresentNotification:))]
        fn present(
            &self,
            _center: &NSUserNotificationCenter,
            _notification: &NSUserNotification,
        ) -> bool {
            true
        }
        #[unsafe(method(userNotificationCenter:didActivateNotification:))]
        fn activate(&self, _center: &NSUserNotificationCenter, notification: &NSUserNotification) {
            let button = notification
                .additionalActivationAction()
                .and_then(|a| a.identifier())
                .and_then(|s| s.to_string().parse::<u32>().ok())
                .unwrap_or(0);
            let id = notification.identifier().map(|id| id.to_string()).unwrap_or_default();
            self.ivars().results.borrow_mut().push((id, json!({"clicked":true,"button":button})));
        }
    }
);
fn notification(r: &Request) -> Retained<NSUserNotification> {
    let notification = NSUserNotification::new();
    notification.setIdentifier(Some(&NSString::from_str(&r.native_id)));
    notification.setTitle(Some(&NSString::from_str(&r.title)));
    notification.setInformativeText(Some(&NSString::from_str(&r.body)));
    if r.sound.is_empty() || r.sound == "system" {
        unsafe {
            notification.setSoundName(Some(objc2_foundation::NSUserNotificationDefaultSoundName));
        }
    } else if r.sound != "silent" {
        let sound = match r.sound.as_str() {
            "error" => "Basso",
            "warn" | "warning" => "Sosumi",
            "question" => "Ping",
            "info" => "Glass",
            name => name,
        };
        notification.setSoundName(Some(&NSString::from_str(sound)));
    }
    if !r.buttons.is_empty() {
        let actions: Vec<_> = r
            .buttons
            .iter()
            .enumerate()
            .map(|(i, label)| {
                NSUserNotificationAction::actionWithIdentifier_title(
                    Some(&NSString::from_str(&(i + 1).to_string())),
                    Some(&NSString::from_str(label)),
                )
            })
            .collect();
        notification.setAdditionalActions(Some(&NSArray::from_retained_slice(&actions)));
        notification.setHasActionButton(true);
        notification.setActionButtonTitle(&NSString::from_str("Actions"));
    }
    let mut named_image: Option<Retained<AnyObject>> = None;
    let candidates = if r.icon_names.is_empty() {
        vec![r.app_name.as_str()]
    } else {
        r.icon_names.iter().map(String::as_str).collect()
    };
    if let Some(class) = AnyClass::get(c"NSWorkspace") {
        unsafe {
            let workspace: *mut AnyObject = msg_send![class, sharedWorkspace];
            for name in candidates {
                if [
                    "error",
                    "warn",
                    "warning",
                    "info",
                    "question",
                    "help",
                    "file-manager",
                    "system-monitor",
                    "text-editor",
                ]
                .contains(&name)
                {
                    break;
                }
                if name.is_empty() {
                    continue;
                }
                let url: Option<Retained<AnyObject>> = msg_send![workspace, URLForApplicationWithBundleIdentifier: &*NSString::from_str(name)];
                if let Some(url) = url {
                    let path: Retained<NSString> = msg_send![&*url, path];
                    named_image = msg_send![workspace, iconForFile: &*path];
                    if named_image.is_some() {
                        break;
                    }
                }
            }
        }
    }
    if let Some(image) = named_image {
        unsafe {
            let _: () = msg_send![&*notification, setContentImage: &*image];
        }
    } else if !r.icon_path.is_empty() {
        if let Some(class) = AnyClass::get(c"NSImage") {
            unsafe {
                let image: *mut AnyObject = msg_send![class, alloc];
                let image: *mut AnyObject =
                    msg_send![image, initWithContentsOfFile: &*NSString::from_str(&r.icon_path)];
                if let Some(image) = Retained::from_raw(image) {
                    let _: () = msg_send![&*notification, setContentImage: &*image];
                }
            }
        }
    }
    notification
}

struct Shown {
    notification: Retained<NSUserNotification>,
    start: Instant,
    timeout: i64,
    seen: bool,
    visible: bool,
    // macOS keeps a notification out of the delivered list while the screen
    // is locked, so only unlocked time counts toward the delivery check.
    unlocked_since: Option<Instant>,
    was_locked: bool,
}

impl Shown {
    /// How it ends now, if it does: cleared from the list, expired, or never delivered.
    fn outcome(&self) -> Option<Value> {
        if expired(self.start, self.timeout) || (self.seen && !self.visible) {
            return Some(json!({"clicked":false}));
        }
        let missing = !self.seen && self.unlocked_since.is_some_and(|at| at.elapsed() > Duration::from_secs(10));
        // A notification posted on the lock screen may never enter the list;
        // that is not a permission problem.
        match (missing, self.was_locked) {
            (true, true) => Some(json!({"clicked":false})),
            (true, false) => Some(json!({"error":"macOS did not deliver the notification; check Graffitty notification permission"})),
            _ => None,
        }
    }
}

pub fn serve(commands: mpsc::Receiver<Command>) -> Result<()> {
    let main = NSBundle::mainBundle().bundleIdentifier().map(|id| id.to_string());
    let packaged = std::env::current_exe().ok().and_then(|exe| enclosing_identity(&exe));
    if let Some(identity) = notification_override(main.as_deref(), packaged.as_deref()) {
        notify_rust::set_application(identity)?;
    }
    let delegate: Retained<Delegate> =
        unsafe { msg_send![super(Delegate::alloc().set_ivars(State::default())), init] };
    let center = NSUserNotificationCenter::defaultUserNotificationCenter();
    unsafe {
        center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    }
    let mut shown: HashMap<String, Shown> = HashMap::new();
    let mut checked: Option<Instant> = None;
    loop {
        // Each pass frees what AppKit handed out; the helper can run for hours.
        let open = objc2::rc::autoreleasepool(|_| {
            // Nothing shown: sleep until the app asks for something.
            let wait = if shown.is_empty() {
                Duration::MAX
            } else {
                NSRunLoop::currentRunLoop().runUntilDate(&NSDate::dateWithTimeIntervalSinceNow(0.1));
                Duration::ZERO
            };
            let open = receive(&commands, wait, |command| match command {
                Command::Show(r) => {
                    let notification = notification(&r);
                    center.deliverNotification(&notification);
                    shown.insert(r.native_id, Shown {
                        notification, start: Instant::now(), timeout: r.timeout,
                        seen: false, visible: false, unlocked_since: None, was_locked: false,
                    });
                }
                Command::Close(native_id) => {
                    if let Some(n) = shown.remove(&native_id) {
                        center.removeDeliveredNotification(&n.notification);
                        emit(&native_id, json!({"clicked":false}));
                    }
                }
            });
            for (native_id, result) in delegate.ivars().results.take() {
                if let Some(n) = shown.remove(&native_id) {
                    center.removeDeliveredNotification(&n.notification);
                    emit(&native_id, result);
                }
            }
            // Listing delivered notifications asks the notification service;
            // once a second notices a cleared notification soon enough.
            if !shown.is_empty() && checked.is_none_or(|at| at.elapsed() >= VISIBLE_CHECK) {
                checked = Some(Instant::now());
                let delivered: HashSet<String> = center
                    .deliveredNotifications()
                    .iter()
                    .filter_map(|n| n.identifier().map(|id| id.to_string()))
                    .collect();
                let locked = screen_locked();
                for (native_id, n) in shown.iter_mut() {
                    n.visible = delivered.contains(native_id);
                    n.seen |= n.visible;
                    if locked {
                        n.was_locked = true;
                        n.unlocked_since = None;
                    } else if n.unlocked_since.is_none() {
                        n.unlocked_since = Some(Instant::now());
                    }
                }
            }
            let ended: Vec<(String, Value)> = shown
                .iter()
                .filter_map(|(id, n)| if open { n.outcome() } else { Some(json!({"clicked":false})) }.map(|v| (id.clone(), v)))
                .collect();
            for (native_id, result) in ended {
                if let Some(n) = shown.remove(&native_id) {
                    // An undelivered one is not in the list to remove.
                    if result.get("error").is_none() {
                        center.removeDeliveredNotification(&n.notification);
                    }
                    emit(&native_id, result);
                }
            }
            open
        });
        if !open {
            return Ok(());
        }
    }
}

// The helper can live under MacOS or Resources. Its main bundle need not
// identify the enclosing app that owns the user's notification permission.
fn enclosing_identity(exe: &std::path::Path) -> Option<String> {
    let contents = exe.ancestors().find(|dir| {
        dir.ends_with("Contents")
            && dir.parent().and_then(|app| app.extension()).is_some_and(|ext| ext == "app")
    })?;
    let app = NSBundle::bundleWithPath(&NSString::from_str(contents.parent()?.to_str()?))?;
    app.bundleIdentifier().map(|id| id.to_string()).filter(|id| !id.is_empty())
}

// Skip Launch Services entirely when the helper already has the app identity.
fn notification_override<'a>(main: Option<&str>, packaged: Option<&'a str>) -> Option<&'a str> {
    match packaged {
        Some(id) => (main != Some(id)).then_some(id),
        None if matches!(main, Some("com.graffitty.app" | "com.graffitty.app.godot")) => None,
        None => Some("com.graffitty.app"),
    }
}

#[test]
fn notification_helper_uses_the_enclosing_apps_identity() {
    let tmp = tempfile::tempdir().unwrap();
    let contents = tmp.path().join("Test App.app/Contents");
    std::fs::create_dir_all(contents.join("MacOS")).unwrap();
    std::fs::write(contents.join("Info.plist"), r#"<plist version="1.0"><dict>
        <key>CFBundlePackageType</key><string>APPL</string>
        <key>CFBundleIdentifier</key><string>org.example.fixture</string>
    </dict></plist>"#).unwrap();
    for path in ["MacOS/gft", "Resources/bin/gft"] {
        let id = enclosing_identity(&contents.join(path));
        assert_eq!(id.as_deref(), Some("org.example.fixture"));
        assert_eq!(notification_override(id.as_deref(), id.as_deref()), None);
        assert_eq!(notification_override(None, id.as_deref()), id.as_deref());
        assert_eq!(notification_override(Some("other.app"), id.as_deref()), id.as_deref());
    }
    assert_eq!(enclosing_identity(&tmp.path().join("Contents/MacOS/gft")), None);
}

#[test]
fn notification_helper_preserves_unbundled_fallback() {
    assert_eq!(notification_override(Some("com.graffitty.app"), None), None);
    assert_eq!(notification_override(Some("com.graffitty.app.godot"), None), None);
    assert_eq!(notification_override(None, None), Some("com.graffitty.app"));
    assert_eq!(notification_override(Some("other.app"), None), Some("com.graffitty.app"));
}
