use super::*;
use std::collections::HashMap;
use windows::{
    Data::Xml::Dom::XmlDocument,
    Foundation::TypedEventHandler,
    UI::Notifications::{
        NotificationSetting, ToastActivatedEventArgs, ToastDismissalReason,
        ToastDismissedEventArgs, ToastNotification, ToastNotificationManager,
    },
    core::HSTRING,
};
const APP: &str = "dev.graffitty.terminal";
const GROUP: &str = "graffitty";
/// The toast for one request; its handlers report to `outcomes`.
fn toast(r: &Request, outcomes: &mpsc::Sender<(String, Value)>) -> Result<(ToastNotification, String)> {
    let buttons: String = r
        .buttons
        .iter()
        .take(5)
        .enumerate()
        .map(|(i, b)| format!("<action content=\"{}\" arguments=\"{}\"/>", xml(b), i + 1))
        .collect();
    let sound = if r.sound == "silent" {
        "<audio silent=\"true\"/>".into()
    } else {
        let name = match r.sound.as_str() {
            "error" | "warn" | "warning" => "IM",
            "question" => "Reminder",
            _ => "Default",
        };
        format!("<audio src=\"ms-winsoundevent:Notification.{name}\"/>")
    };
    let icon = if r.icon_path.is_empty() {
        String::new()
    } else {
        format!(
            "<image placement=\"appLogoOverride\" src=\"file:///{}\"/>",
            xml(&r.icon_path.replace('\\', "/"))
        )
    };
    let xml_doc = XmlDocument::new()?;
    xml_doc.LoadXml(&HSTRING::from(format!("<toast duration=\"long\" scenario=\"{}\"><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{}</text>{icon}</binding></visual><actions>{buttons}</actions>{sound}</toast>",if r.urgency==2 {"reminder"} else {"default"},xml(&r.title),xml(&r.body))))?;
    let toast = ToastNotification::CreateToastNotification(&xml_doc)?;
    let tag: String = r.native_id.chars().rev().take(16).collect();
    toast.SetTag(&HSTRING::from(&tag))?;
    toast.SetGroup(&HSTRING::from(GROUP))?;
    let activated = outcomes.clone();
    let id = r.native_id.clone();
    toast.Activated(&TypedEventHandler::new(
        move |_, args: windows::core::Ref<windows::core::IInspectable>| {
            use windows::core::Interface;
            let button = args
                .as_ref()
                .and_then(|a| a.cast::<ToastActivatedEventArgs>().ok())
                .and_then(|a| a.Arguments().ok())
                .and_then(|s| s.to_string().parse::<u32>().ok())
                .unwrap_or(0);
            let _ = activated.send((id.clone(), json!({"clicked":true,"button":button})));
            Ok(())
        },
    ))?;
    let dismissed = outcomes.clone();
    let id = r.native_id.clone();
    toast.Dismissed(&TypedEventHandler::new(
        move |_, args: windows::core::Ref<ToastDismissedEventArgs>| {
            if args.as_ref().is_some_and(|a| {
                a.Reason()
                    .is_ok_and(|reason| reason != ToastDismissalReason::TimedOut)
            }) {
                let _ = dismissed.send((id.clone(), json!({"clicked":false})));
            }
            Ok(())
        },
    ))?;
    let failed = outcomes.clone();
    let id = r.native_id.clone();
    toast.Failed(&TypedEventHandler::new(move |_, _| {
        let _ = failed.send((id.clone(), json!({"error":"Windows could not display the notification"})));
        Ok(())
    }))?;
    Ok((toast, tag))
}

struct Shown {
    toast: ToastNotification,
    tag: String,
    start: Instant,
    timeout: i64,
    seen: bool,
}

pub fn serve(commands: mpsc::Receiver<Command>) -> Result<()> {
    let status = std::process::Command::new("reg.exe")
        .args([
            "add",
            r"HKCU\Software\Classes\AppUserModelId\dev.graffitty.terminal",
            "/v",
            "DisplayName",
            "/t",
            "REG_SZ",
            "/d",
            "Graffitty",
            "/f",
        ])
        .stdout(std::process::Stdio::null())
        .status()?;
    if !status.success() {
        return Err("Cannot register Graffitty notification identity".into());
    }
    let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(APP))
        .map_err(|e| format!("Create Windows toast notifier: {e}"))?;
    let history = ToastNotificationManager::History().map_err(|e| format!("Open Windows toast history: {e}"))?;
    let remove = |tag: &str| {
        history
            .RemoveGroupedTagWithId(&HSTRING::from(tag), &HSTRING::from(GROUP), &HSTRING::from(APP))
            .map_err(|e| format!("Remove Windows toast: {e}"))
    };
    let (outcomes, finished) = mpsc::channel();
    let mut shown: HashMap<String, Shown> = HashMap::new();
    let mut checked = Instant::now();
    loop {
        let wait = if shown.is_empty() { Duration::MAX } else { Duration::from_millis(100) };
        let open = receive(&commands, wait, |command| match command {
            Command::Show(r) => {
                let shown_toast = toast(&r, &outcomes).and_then(|(toast, tag)| {
                    // Windows creates the per-app notification record on the first Show.
                    // Reading Setting immediately after registering a new unpackaged identity
                    // can fail with E_ELEMENTNOTFOUND. Show still honors the OS notification policy.
                    notifier.Show(&toast).map_err(|e| format!("Show Windows toast: {e}"))?;
                    if notifier.Setting().map_err(|e| format!("Read Windows notification setting: {e}"))? != NotificationSetting::Enabled {
                        return Err("Windows notifications are disabled for Graffitty".into());
                    }
                    Ok((toast, tag))
                });
                match shown_toast {
                    Ok((toast, tag)) => {
                        shown.insert(r.native_id, Shown { toast, tag, start: Instant::now(), timeout: r.timeout, seen: false });
                    }
                    Err(e) => emit(&r.native_id, json!({"error":e.to_string()})),
                }
            }
            Command::Close(native_id) => {
                if let Some(n) = shown.remove(&native_id) {
                    let hidden = notifier.Hide(&n.toast).map_err(|e| format!("Hide Windows toast: {e}")).and_then(|_| remove(&n.tag));
                    emit(&native_id, hidden.map_or_else(|e| json!({"error":e}), |_| json!({"clicked":false})));
                }
            }
        });
        // A toast already closed here has been reported.
        while let Ok((native_id, result)) = finished.try_recv() {
            if let Some(n) = shown.remove(&native_id) {
                let _ = remove(&n.tag);
                emit(&native_id, result);
            }
        }
        let mut ended: Vec<String> = Vec::new();
        if !shown.is_empty() && checked.elapsed() >= Duration::from_millis(250) {
            checked = Instant::now();
            let tags: Vec<String> = history
                .GetHistoryWithId(&HSTRING::from(APP))
                .map(|list| list.into_iter().filter_map(|n| n.Tag().ok().map(|t| t.to_string())).collect())
                .unwrap_or_default();
            for (native_id, n) in shown.iter_mut() {
                let visible = tags.contains(&n.tag);
                if n.seen && !visible {
                    ended.push(native_id.clone());
                }
                n.seen |= visible;
            }
        }
        ended.extend(shown.iter().filter(|(_, n)| !open || expired(n.start, n.timeout)).map(|(id, _)| id.clone()));
        for native_id in ended {
            if let Some(n) = shown.remove(&native_id) {
                let _ = notifier.Hide(&n.toast);
                let _ = remove(&n.tag);
                emit(&native_id, json!({"clicked":false}));
            }
        }
        if !open {
            return Ok(());
        }
    }
}
