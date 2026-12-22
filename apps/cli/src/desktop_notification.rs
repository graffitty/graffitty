//! One helper per app shows every native notification.
//!
//! Input, one JSON object per line: `{"show": Request}` or `{"close": native_id}`.
//! Output, one line per notification when it ends: `{"native_id", "clicked",
//! "button"}` or `{"native_id", "error"}`. End of input clears the helper's
//! notifications and exits it.
use crate::agent_bridge::Result;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    io::{BufRead, Write},
    sync::mpsc,
    time::{Duration, Instant},
};

#[derive(Deserialize, Default)]
#[serde(default)]
pub(super) struct Request {
    pub title: String,
    pub body: String,
    pub native_id: String,
    pub buttons: Vec<String>,
    pub sound: String,
    pub urgency: u8,
    pub timeout: i64,
    pub icon_path: String,
    pub icon_names: Vec<String>,
    pub app_name: String,
    pub types: Vec<String>,
}

pub(super) enum Command {
    Show(Request),
    Close(String),
}

#[cfg(not(target_os = "macos"))]
fn xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// Reports how one notification ended.
pub(super) fn emit(native_id: &str, result: Value) {
    let mut line = json!({"native_id": native_id});
    if let (Some(line), Value::Object(result)) = (line.as_object_mut(), result) {
        line.extend(result);
    }
    // The app may have quit; nobody is left to tell.
    let _ = writeln!(std::io::stdout().lock(), "{line}");
}

/// A command from one input line; a bad `show` is answered at once.
fn command(line: &str) -> Option<Command> {
    let value: Value = serde_json::from_str(line).ok()?;
    if let Some(id) = value["close"].as_str() {
        return Some(Command::Close(id.to_owned()));
    }
    let id = value["show"]["native_id"].as_str()?.to_owned();
    let request = (line.len() <= 1024 * 1024)
        .then(|| serde_json::from_value::<Request>(value["show"].clone()).ok())
        .flatten();
    match request {
        Some(request) if !request.title.is_empty() => Some(Command::Show(request)),
        Some(_) => { emit(&id, json!({"error": "Notification title is empty"})); None }
        None => { emit(&id, json!({"error": "Notification request is invalid or too large"})); None }
    }
}

pub fn run() -> Result<()> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            if let Some(command) = command(&line)
                && tx.send(command).is_err()
            {
                break;
            }
        }
    });
    platform::serve(rx)
}
/// Explicit native frontend request. Offscreen replay never launches this mode.
pub fn bell() -> Result<()> {
    #[cfg(target_os="macos")] {
        #[link(name="AppKit",kind="framework")]
        unsafe extern "C" {fn NSBeep();}
        unsafe {NSBeep();}
    }
    #[cfg(windows)] unsafe {
        windows_sys::Win32::System::Diagnostics::Debug::MessageBeep(0);
    }
    #[cfg(all(unix,not(target_os="macos")))] {
        let status=std::process::Command::new("canberra-gtk-play").args(["--id=bell","--description=Graffitty terminal bell"]).status()?;
        if !status.success(){return Err("System bell playback failed".into());}
    }
    Ok(())
}

/// Takes the commands that arrived; `false` once input has ended.
pub(super) fn receive(commands: &mpsc::Receiver<Command>, wait: Duration, mut each: impl FnMut(Command)) -> bool {
    match commands.recv_timeout(wait) {
        Ok(command) => each(command),
        Err(mpsc::RecvTimeoutError::Timeout) => return true,
        Err(mpsc::RecvTimeoutError::Disconnected) => return false,
    }
    loop {
        match commands.try_recv() {
            Ok(command) => each(command),
            Err(mpsc::TryRecvError::Empty) => return true,
            Err(mpsc::TryRecvError::Disconnected) => return false,
        }
    }
}

fn expired(start: Instant, timeout: i64) -> bool {
    timeout > 0 && start.elapsed().as_millis() >= timeout as u128
}

#[cfg(target_os = "macos")]
#[path = "desktop_notification_macos.rs"]
mod platform;
#[cfg(target_os = "windows")]
#[path = "desktop_notification_windows.rs"]
mod platform;

/// Linux notification identity: the installed desktop entry, when there is one.
#[cfg(any(test, all(unix, not(target_os = "macos"))))]
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
mod identity {
    use std::{ffi::OsString, path::{Path, PathBuf}};

    /// `com.graffitty.app.desktop`, written by `packaging/install.sh`.
    pub(super) const DESKTOP_ID: &str = "com.graffitty.app";

    /// What the notification server needs to tie a notification to the app.
    #[derive(Debug, PartialEq)]
    pub(super) struct Identity {
        pub desktop_entry: String,
        /// The entry's own `Icon=`, for servers that ignore `desktop-entry`.
        pub icon: Option<String>,
    }

    /// The XDG `applications` folders, most important first. Relative
    /// entries are invalid per the base directory spec and skipped.
    pub(super) fn application_dirs(data_home: Option<OsString>, home: Option<OsString>, data_dirs: Option<OsString>) -> Vec<PathBuf> {
        let absolute = |path: PathBuf| path.is_absolute().then_some(path);
        let home_dir = data_home
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .and_then(absolute)
            .or_else(|| home.filter(|value| !value.is_empty()).map(|home| PathBuf::from(home).join(".local/share")).and_then(absolute));
        let system = data_dirs.filter(|value| !value.is_empty()).unwrap_or_else(|| "/usr/local/share:/usr/share".into());
        home_dir
            .into_iter()
            .chain(std::env::split_paths(&system).filter(|path| path.is_absolute()))
            .map(|dir| dir.join("applications"))
            .collect()
    }

    /// `Icon=` of the `[Desktop Entry]` group; `None` when the text is not
    /// a desktop entry.
    pub(super) fn entry_icon(text: &str) -> Option<Option<String>> {
        let mut group = None;
        let mut icon = None;
        for line in text.lines().map(str::trim) {
            if line.starts_with('[') {
                group = Some(line);
            } else if group == Some("[Desktop Entry]")
                && let Some((key, value)) = line.split_once('=')
                && key.trim() == "Icon"
                && !value.trim().is_empty()
            {
                icon = Some(value.trim().to_owned());
            }
        }
        text.lines().any(|line| line.trim() == "[Desktop Entry]").then_some(icon)
    }

    /// The first readable `com.graffitty.app.desktop` in `dirs`. Without one,
    /// no notification claims the identity.
    pub(super) fn find(dirs: &[PathBuf]) -> Option<Identity> {
        dirs.iter().find_map(|dir| {
            let text = std::fs::read_to_string(Path::new(dir).join(format!("{DESKTOP_ID}.desktop"))).ok()?;
            let icon = entry_icon(&text)?;
            Some(Identity { desktop_entry: DESKTOP_ID.to_owned(), icon })
        })
    }

    pub(super) fn installed() -> Option<Identity> {
        find(&application_dirs(std::env::var_os("XDG_DATA_HOME"), std::env::var_os("HOME"), std::env::var_os("XDG_DATA_DIRS")))
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod platform {
    use super::*;
    use super::identity::Identity;
    use notify_rust::{Hint, Notification, NotificationHandle, NotificationResponse, Timeout, Urgency};
    use std::collections::HashMap;

    fn notification(r: &Request, identity: Option<&Identity>) -> Notification {
        let mut n = Notification::new();
        n.appname(if r.app_name.is_empty() {
            "Graffitty"
        } else {
            &r.app_name
        })
        .summary(&r.title)
        .body(&xml(&r.body))
        .action("default", "Show pane")
        .urgency(match r.urgency {
            0 => Urgency::Low,
            2 => Urgency::Critical,
            _ => Urgency::Normal,
        })
        .timeout(if r.timeout == 0 {
            Timeout::Never
        } else {
            Timeout::Default
        });
        for (i, label) in r.buttons.iter().enumerate() {
            n.action(&(i + 1).to_string(), label);
        }
        if let Some(identity) = identity {
            n.hint(Hint::DesktopEntry(identity.desktop_entry.clone()));
        }
        if !r.icon_path.is_empty() {
            n.icon(&r.icon_path);
        } else if let Some(icon) = identity.and_then(|identity| identity.icon.as_deref()) {
            n.icon(icon);
        }
        if let Some(category) = r.types.first() {
            n.hint(Hint::Category(category.clone()));
        }
        if r.sound == "silent" {
            n.hint(Hint::SuppressSound(true));
        } else if !r.sound.is_empty() && r.sound != "system" {
            let sound = match r.sound.as_str() {
                "error" => "dialog-error",
                "warn" | "warning" => "dialog-warning",
                "info" => "dialog-information",
                "question" => "dialog-question",
                other => other,
            };
            n.hint(Hint::SoundName(sound.to_owned()));
        }
        n
    }

    /// Waits for the click or dismissal on its own thread.
    fn watch(native_id: String, handle: NotificationHandle, outcomes: mpsc::Sender<(String, Value)>) {
        std::thread::spawn(move || {
            let reply = outcomes.clone();
            let id = native_id.clone();
            let result = handle.wait_for_response(move |response: &NotificationResponse| {
                let value = match response {
                    NotificationResponse::Default => json!({"clicked":true,"button":0}),
                    NotificationResponse::Action(key) => {
                        json!({"clicked":true,"button":key.parse::<u32>().unwrap_or(0)})
                    }
                    _ => json!({"clicked":false}),
                };
                let _ = reply.send((id.clone(), value));
            });
            if let Err(e) = result {
                let _ = outcomes.send((native_id, json!({"error":e.to_string()})));
            }
        });
    }

    struct Shown {
        id: u32,
        start: Instant,
        timeout: i64,
    }

    fn close(id: u32) -> Result<()> {
        let connection = zbus::blocking::Connection::session()?;
        let proxy = zbus::blocking::Proxy::new(
            &connection,
            "org.freedesktop.Notifications",
            "/org/freedesktop/Notifications",
            "org.freedesktop.Notifications",
        )?;
        let _: () = proxy.call("CloseNotification", &(id,))?;
        Ok(())
    }

    pub fn serve(commands: mpsc::Receiver<Command>) -> Result<()> {
        let (outcomes, finished) = mpsc::channel();
        let mut shown: HashMap<String, Shown> = HashMap::new();
        // Looked up once: an install or removal also restarts the app and its helper.
        let identity = super::identity::installed();
        loop {
            let open = receive(&commands, Duration::from_millis(100), |command| match command {
                Command::Show(r) => match notification(&r, identity.as_ref()).show() {
                    Ok(handle) => {
                        shown.insert(r.native_id.clone(), Shown { id: handle.id(), start: Instant::now(), timeout: r.timeout });
                        watch(r.native_id, handle, outcomes.clone());
                    }
                    Err(e) => emit(&r.native_id, json!({"error":e.to_string()})),
                },
                Command::Close(native_id) => {
                    if let Some(n) = shown.remove(&native_id) {
                        let result = close(n.id).map_or_else(|e| json!({"error":e.to_string()}), |_| json!({"clicked":false}));
                        emit(&native_id, result);
                    }
                }
            });
            // A notification already closed here has been reported.
            while let Ok((native_id, value)) = finished.try_recv() {
                if shown.remove(&native_id).is_some() {
                    emit(&native_id, value);
                }
            }
            let ended: Vec<String> = shown.iter().filter(|(_, n)| !open || expired(n.start, n.timeout)).map(|(id, _)| id.clone()).collect();
            for native_id in ended {
                if let Some(n) = shown.remove(&native_id) {
                    let _ = close(n.id);
                    emit(&native_id, json!({"clicked":false}));
                }
            }
            if !open {
                return Ok(());
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn request(icon_path: &str, sound: &str) -> Request {
            Request { title: "Done".into(), icon_path: icon_path.into(), sound: sound.into(), ..Default::default() }
        }

        #[test]
        fn an_installed_entry_names_the_app_and_lends_its_icon() {
            let identity = Identity { desktop_entry: "com.graffitty.app".into(), icon: Some("graffitty".into()) };
            let n = notification(&request("", "warn"), Some(&identity));
            assert!(n.hints.contains(&Hint::DesktopEntry("com.graffitty.app".into())));
            assert_eq!(n.icon, "graffitty");
            assert!(n.hints.contains(&Hint::SoundName("dialog-warning".into())));
            // The request's own icon still wins.
            let n = notification(&request("/tmp/agent.png", "silent"), Some(&identity));
            assert_eq!(n.icon, "/tmp/agent.png");
            assert!(n.hints.contains(&Hint::SuppressSound(true)));
        }

        #[test]
        fn without_an_installed_entry_nothing_changes() {
            let n = notification(&request("", "info"), None);
            assert!(!n.hints.iter().any(|hint| matches!(hint, Hint::DesktopEntry(_))));
            assert!(n.icon.is_empty());
            assert!(n.hints.contains(&Hint::SoundName("dialog-information".into())));
            let n = notification(&request("", "system"), Some(&Identity { desktop_entry: "com.graffitty.app".into(), icon: None }));
            assert!(n.icon.is_empty());
            assert!(!n.hints.iter().any(|hint| matches!(hint, Hint::SoundName(_) | Hint::SuppressSound(_))));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_name_the_notification_they_act_on() {
        assert!(matches!(command(r#"{"close":"n1"}"#), Some(Command::Close(id)) if id == "n1"));
        let show = command(r#"{"show":{"native_id":"n2","title":"Done","buttons":["Open"]}}"#);
        assert!(matches!(show, Some(Command::Show(r)) if r.native_id == "n2" && r.buttons == ["Open"]));
        // Answered at once with an error instead of being shown.
        assert!(command(r#"{"show":{"native_id":"n3","title":""}}"#).is_none());
        assert!(command(r#"{"title":"no envelope"}"#).is_none());
    }

    #[test]
    fn receive_takes_every_waiting_command_and_notices_the_end_of_input() {
        let (tx, rx) = mpsc::channel();
        tx.send(Command::Close("a".into())).unwrap();
        tx.send(Command::Close("b".into())).unwrap();
        let mut seen = Vec::new();
        assert!(receive(&rx, Duration::ZERO, |c| if let Command::Close(id) = c { seen.push(id) }));
        assert_eq!(seen, ["a", "b"]);
        drop(tx);
        assert!(!receive(&rx, Duration::MAX, |_| {}));
    }

    #[test]
    fn xdg_application_dirs_follow_the_spec_order_and_skip_relative_paths() {
        use std::path::PathBuf;
        let dirs = identity::application_dirs(Some("/data".into()), Some("/home/u".into()), Some("/opt/share:rel:/usr/share".into()));
        assert_eq!(dirs, [PathBuf::from("/data/applications"), "/opt/share/applications".into(), "/usr/share/applications".into()]);
        let dirs = identity::application_dirs(Some("".into()), Some("/home/u".into()), None);
        assert_eq!(dirs, [PathBuf::from("/home/u/.local/share/applications"), "/usr/local/share/applications".into(), "/usr/share/applications".into()]);
        let dirs = identity::application_dirs(Some("relative".into()), None, Some("".into()));
        assert_eq!(dirs, [PathBuf::from("/usr/local/share/applications"), "/usr/share/applications".into()]);
    }

    #[test]
    fn the_entry_icon_comes_from_the_desktop_entry_group_only() {
        let entry = "[Desktop Entry]\nType=Application\nIcon[fr]=autre\nIcon = graffitty\n[Desktop Action new]\nIcon=other\n";
        assert_eq!(identity::entry_icon(entry), Some(Some("graffitty".into())));
        assert_eq!(identity::entry_icon("[Desktop Entry]\nName=Graffitty\n"), Some(None));
        assert_eq!(identity::entry_icon("Icon=graffitty\n"), None);
    }

    #[test]
    fn only_an_installed_entry_claims_the_identity() {
        let root = std::env::temp_dir().join(format!("gft-notify-identity-{}", std::process::id()));
        let (first, second) = (root.join("home/applications"), root.join("system/applications"));
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        let dirs = [first.clone(), second.clone()];
        assert_eq!(identity::find(&dirs), None);
        std::fs::write(second.join("com.graffitty.app.desktop"), "[Desktop Entry]\nIcon=system-icon\n").unwrap();
        assert_eq!(identity::find(&dirs).and_then(|found| found.icon), Some("system-icon".into()));
        // The user's own entry comes first; a file that is not an entry is skipped.
        std::fs::write(first.join("com.graffitty.app.desktop"), "not an entry").unwrap();
        assert_eq!(identity::find(&dirs).and_then(|found| found.icon), Some("system-icon".into()));
        std::fs::write(first.join("com.graffitty.app.desktop"), "[Desktop Entry]\nIcon=graffitty\n").unwrap();
        let found = identity::find(&dirs).unwrap();
        assert_eq!((found.desktop_entry.as_str(), found.icon.as_deref()), (identity::DESKTOP_ID, Some("graffitty")));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
