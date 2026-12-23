//! `--remote-connection(s)=` launches (TerminalApplication._remote_launch_entries
//! and _present_remote_launch): the first server swaps into the window, the
//! rest open their own windows; each keeps the CLI's tunnel lease.
use super::*;
use graffitty_client_core::transport;
use std::collections::HashMap;
use std::path::Path;

/// RemoteLaunchLease: a shared lock on the connection file keeps `gft
/// remote`'s tunnel owner alive while a window shows the server.
struct Lease(#[allow(dead_code)] std::fs::File);

impl Lease {
    fn acquire(path: &str) -> Option<Self> {
        let file = std::fs::File::open(path).ok()?;
        file.try_lock_shared().ok()?;
        Some(Self(file))
    }
}

/// The lease each window's presentation holds, by its Desktop entity.
#[derive(Default)]
struct Leases(HashMap<gpui::EntityId, Rc<Lease>>);
impl Global for Leases {}

/// One server the launch opens, preserving full `ClientAuthentication` metadata.
pub(crate) struct Entry {
    pub url: String,
    pub password: String,
    pub initial_session: String,
    pub credential_id: String,
    pub transient: bool,
    pub alias: String,
    pub name: String,
    pub remember: bool,
    pub chromium_stream: transport::StreamQuality,
    lease: Rc<Lease>,
}

impl Entry {
    /// ClientAuthentication.profile_url: derive `ssh://<dest>` when `transient`
    /// and a `ssh:<dest>` `credential_id` are present; otherwise `url`.
    pub(crate) fn profile_url(&self) -> String {
        if self.transient
            && let Some(dest) = self.credential_id.strip_prefix("ssh:")
            && !dest.is_empty()
        {
            return format!("ssh://{dest}");
        }
        self.url.clone()
    }

    /// Whether this entry identifies an SSH-tunneled server profile.
    pub(crate) fn is_ssh_profile(&self) -> bool {
        self.profile_url().starts_with("ssh://")
    }

    /// An SSH server sends its sign-in token along, except when it has a
    /// password of its own.
    pub(crate) fn asks_for_password(&self) -> bool {
        self.password.is_empty() && self.is_ssh_profile()
    }

    /// Vault account key for this server (`ClientAuthentication.account`).
    #[allow(dead_code)]
    pub(crate) fn vault_account(&self) -> String {
        crate::vault::account_for(&self.url, &self.credential_id)
    }

    /// Build a `SavedConnection` profile carrying this launch entry's metadata.
    pub(crate) fn saved_connection(&self) -> transport::SavedConnection {
        transport::SavedConnection {
            name: self.name.clone(),
            alias: self.alias.clone(),
            url: self.profile_url(),
            initial_session: self.initial_session.clone(),
            hostname: String::new(),
            platform: String::new(),
            username: String::new(),
            remember: self.remember,
            chromium_stream: self.chromium_stream,
        }
    }

    /// Retain this entry's tunnel lease for the lifetime of `desktop`.
    pub(crate) fn attach_lease(self, desktop: &Entity<Desktop>, cx: &mut App) {
        hold_lease(desktop, self.lease, cx);
    }
}

fn hold_lease(desktop: &Entity<Desktop>, lease: Rc<Lease>, cx: &mut App) {
    let id = desktop.entity_id();
    cx.default_global::<Leases>().0.insert(id, lease);
    cx.observe_release(desktop, move |_, cx| {
        cx.default_global::<Leases>().0.remove(&id);
    }).detach();
}

pub(super) fn inherit_lease(source: &Entity<Desktop>, peer: &Entity<Desktop>, cx: &mut App) {
    if let Some(lease) = cx.try_global::<Leases>().and_then(|leases| leases.0.get(&source.entity_id())).cloned() {
        hold_lease(peer, lease, cx);
    }
}

/// Shared by the immediate sign-ins and outstanding code prompts in one launch.
#[derive(Clone)]
pub(crate) struct LaunchTarget {
    pub source: WindowHandle<Desktop>,
    available: std::rc::Rc<std::cell::Cell<bool>>,
}

/// Whether `args` asks to open servers.
pub(crate) fn requested(args: &[String]) -> bool {
    args.iter().any(|arg| arg.starts_with("--remote-connections=") || arg.starts_with("--remote-connection="))
}

/// ClientAuthentication.launch_connections for one argument's file:
/// `--remote-connections=` holds `{"connections": [...]}`, `--remote-connection=`
/// one server; entries without a string `url` are skipped.
fn launch_connections(multiple: bool, document: &str) -> Vec<Value> {
    let Ok(Value::Object(value)) = serde_json::from_str::<Value>(document) else { return vec![] };
    let connections = if multiple { value.get("connections").cloned().unwrap_or(json!([])) } else { Value::Object(value) };
    let list = match connections {
        Value::Array(list) => list,
        single @ Value::Object(_) if !multiple => vec![single],
        _ => return vec![],
    };
    list.into_iter().filter(|settings| settings["url"].is_string()).collect()
}

/// TerminalApplication._remote_launch_entries: every server of every
/// connection argument with its file's lease; `None` when a file can't be
/// leased or read. A `notify_owner` file is acknowledged with `<name>.opened`.
pub(crate) fn prepare(args: &[String]) -> Option<Vec<Entry>> {
    let mut prepared = vec![];
    for arg in args {
        let multiple = arg.starts_with("--remote-connections=");
        if !multiple && !arg.starts_with("--remote-connection=") {
            continue;
        }
        let path = &arg[arg.find('=')? + 1..];
        let lease = Rc::new(Lease::acquire(path)?);
        let document = std::fs::read_to_string(path).ok()?;
        let entries = launch_connections(multiple, &document);
        if entries.is_empty() {
            return None;
        }
        for settings in entries {
            let text = |key: &str| settings[key].as_str().unwrap_or_default().to_owned();
            let chromium_stream = settings
                .get("chromium_stream")
                .cloned()
                .and_then(|v| serde_json::from_value::<transport::StreamQuality>(v).ok())
                .unwrap_or_default();
            prepared.push(Entry {
                url: text("url"),
                password: text("token"),
                initial_session: text("initial_session"),
                credential_id: text("credential_id"),
                transient: settings["transient"].as_bool().unwrap_or(false),
                alias: text("alias"),
                name: text("name"),
                remember: settings["remember"].as_bool().unwrap_or(false),
                chromium_stream,
                lease: lease.clone(),
            });
        }
        if serde_json::from_str::<Value>(&document).is_ok_and(|packet| packet["notify_owner"] == true) {
            let opened = Path::new(path).with_extension("opened");
            match std::fs::create_dir(&opened) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(_) => return None,
            }
        }
    }
    Some(prepared)
}

/// The window a forwarded launch presents in: the focused workspace window,
/// else any (TerminalApplication.open_remote_launch).
pub(crate) fn source_window(cx: &App) -> Option<WindowHandle<Desktop>> {
    let desktops = || cx.windows().into_iter().filter_map(|w| w.downcast::<Desktop>());
    cx.active_window().and_then(|w| w.downcast::<Desktop>()).or_else(|| desktops().next())
}

/// Open the first remote workspace in the source window and each subsequent
/// workspace in a new window. The caller handles Telegram prompts and calls
/// [`finish_verified`] once the code is accepted.
pub(crate) fn present_with<F>(
    source: WindowHandle<Desktop>,
    prepared: Vec<Entry>,
    mut on_code_required: F,
    cx: &mut App,
) where
    F: FnMut(Entry, transport::PendingCode, LaunchTarget, &mut App) + 'static,
{
    cx.spawn(async move |cx| {
        let target = LaunchTarget { source, available: std::rc::Rc::new(std::cell::Cell::new(true)) };
        for entry in prepared {
            if entry.asks_for_password() {
                cx.update(|cx| ask_for_password(source, &entry, cx));
                continue;
            }
            let (url, password, stream) = (entry.url.clone(), entry.password.clone(), entry.chromium_stream);
            let signed = cx
                .background_spawn(async move { servers::sign_in_streaming(&url, &password, stream) })
                .await;
            let outcome = cx.update(|cx| {
                match signed? {
                    transport::Authentication::Connected(transport) => {
                        finish_verified(&target, entry, transport, cx).map(|_| ())
                    }
                    transport::Authentication::CodeRequired(pending) => {
                        on_code_required(entry, pending, target.clone(), cx);
                        Ok(())
                    }
                }
            });
            if let Err(error) = outcome {
                eprintln!("Could not open the remote workspace: {error:#}");
                let _ = source.update(cx, |ui, _, cx| {
                    ui.messages.record(error.to_string());
                    cx.notify();
                });
            }
        }
    })
    .detach();
}

/// Sign in to an SSH server that has its own password, as its row in Servers
/// does: with the saved password, or by asking for it. It opens a tunnel of its
/// own, so `gft remote connect` ends once `entry` is dropped.
fn ask_for_password(source: WindowHandle<Desktop>, entry: &Entry, cx: &mut App) {
    let saved = servers::connections_path().and_then(|path| persist_launch_profile(&path, entry));
    let _ = source.update(cx, |ui, _, cx| {
        let url = entry.profile_url();
        if let Err(error) = saved.and_then(|_| ui.connect_ssh_server(url, None, cx)) {
            ui.messages.record(error.to_string());
            cx.notify();
        }
    });
}

/// Persist a verified launch profile to `remote-connections.json`. Explicitly ephemeral non-SSH
/// launches (`transient: true` without an `ssh://` profile) are never saved.
pub(crate) fn persist_launch_profile(
    path: &Path,
    entry: &Entry,
) -> Result<Option<transport::SavedConnection>> {
    let ssh = entry.is_ssh_profile();
    if entry.transient && !ssh {
        return Ok(None);
    }
    let mut profile = entry.saved_connection();
    if !ssh {
        profile.initial_session.clear();
        profile.url = transport::normalize_server_url(&profile.url)?;
    }
    if let Some(existing) = transport::load_connections(path)?
        .into_iter()
        .find(|saved| saved.url == profile.url)
    {
        profile.name = existing.name;
        profile.chromium_stream = existing.chromium_stream;
        profile.remember = existing.remember;
        profile.hostname = existing.hostname;
        profile.platform = existing.platform;
        profile.username = existing.username;
        if profile.alias.is_empty() {
            profile.alias = existing.alias;
        }
        if ssh && profile.initial_session.is_empty() {
            profile.initial_session = existing.initial_session;
        }
    }
    let saved = transport::write_connection(path, profile, transport::ConnectionWrite::Upsert)?;
    Ok(Some(saved))
}

/// Finish presenting an authenticated remote launch entry (directly or after
/// verifying a Telegram code).
pub(crate) fn finish_verified(
    target: &LaunchTarget,
    entry: Entry,
    transport: transport::ClientTransport,
    cx: &mut App,
) -> Result<WindowHandle<Desktop>> {
    let ssh = entry.is_ssh_profile();
    let (profile_url, persist_error) = match servers::connections_path()
        .and_then(|path| persist_launch_profile(&path, &entry))
    {
        Ok(Some(saved)) => (saved.url, None),
        Ok(None) => (entry.profile_url(), None),
        Err(error) => {
            eprintln!("Could not save remote connection profile: {error:#}");
            (entry.profile_url(), Some(error.to_string()))
        }
    };
    let source = target.source;
    let (settings, local_return) = source.read(cx).map(|d| (d.window_settings(), d.return_point()))?;
    let connection = crate::commands::remote_connection(transport, &profile_url)?;
    crate::background_servers::forget(&profile_url, cx);
    let swapped = target.available.get();
    let handle = if swapped {
        let handle = servers::swap_for_connection(source, connection, settings, cx)?;
        target.available.set(false);
        handle
    } else {
        open_desktop(connection, settings, None, None, false, cx)?
    };
    let desktop = handle.update(cx, |desktop, _, cx| {
        desktop.remote_url = Some(profile_url.clone());
        desktop.remote_password = Some(entry.password.clone()).filter(|_| !ssh);
        // `gft remote`'s tunnel stays up while this window holds the lease:
        // its endpoint and token are where a checkpoint restore signs in.
        desktop.ssh_sign_in = ssh.then(|| servers::SshSignIn { endpoint: entry.url.clone(), token: entry.password.clone() });
        desktop.remote_initial_session = Some(view_state::initial_session(&entry.initial_session, &profile_url));
        desktop.local_return = if swapped { local_return } else { None };
        if let Some(error) = persist_error {
            desktop.messages.record(error);
        }
        cx.entity()
    })?;
    // The lease ends with this presentation: a swap home or a closed window.
    entry.attach_lease(&desktop, cx);
    Ok(handle)
}

#[cfg(test)]
mod tests {
    use super::{launch_connections, persist_launch_profile, prepare, requested, transport::{self, SavedConnection, StreamQuality}};

    #[test]
    fn launch_connections_read_one_or_many_servers() {
        let many = r#"{"connections":[{"url":"ws://127.0.0.1:5000","token":"t"},{"name":"no url"}],"notify_owner":true}"#;
        let list = launch_connections(true, many);
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["token"], "t");
        assert_eq!(launch_connections(false, r#"{"url":"ws://a:7183"}"#).len(), 1);
        assert!(launch_connections(true, r#"{"url":"ws://a:7183"}"#).is_empty());
        assert!(launch_connections(false, "[1]").is_empty());
        assert!(requested(&["--remote-connections=/x".into()]));
        assert!(!requested(&["--remote-url=ws://a".into()]));
    }

    #[test]
    fn prepare_leases_the_file_and_acknowledges_the_owner() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("connections.json");
        std::fs::write(&path, r#"{"connections":[{"url":"ws://127.0.0.1:5000","token":"t","initial_session":"$ws"}],"notify_owner":true}"#).unwrap();
        let prepared = prepare(&[format!("--remote-connections={}", path.display())]).unwrap();
        assert_eq!(prepared.len(), 1);
        assert_eq!(prepared[0].initial_session, "$ws");
        assert_eq!(prepared[0].profile_url(), "ws://127.0.0.1:5000");
        assert!(!prepared[0].is_ssh_profile());
        assert!(directory.path().join("connections.opened").is_dir());
        // The CLI sees the shared lock and keeps its tunnel.
        let file = std::fs::File::open(&path).unwrap();
        assert!(file.try_lock().is_err());
        drop(prepared);
        assert!(file.try_lock().is_ok());
        assert!(prepare(&[format!("--remote-connection={}", directory.path().join("missing").display())]).is_none());
    }

    #[test]
    fn only_an_ssh_server_without_a_token_asks_for_its_password() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("connections.json");
        let ask = |entry: &str| {
            std::fs::write(&path, entry).unwrap();
            prepare(&[format!("--remote-connection={}", path.display())]).unwrap()[0].asks_for_password()
        };
        assert!(ask(r#"{"url":"ws://127.0.0.1:5000","token":"","credential_id":"ssh:box","transient":true}"#));
        assert!(!ask(r#"{"url":"ws://127.0.0.1:5000","token":"t","credential_id":"ssh:box","transient":true}"#));
        assert!(!ask(r#"{"url":"ws://127.0.0.1:5000","token":""}"#));
    }

    #[test]
    fn prepare_preserves_full_metadata_and_derives_ssh_profile_identity() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("ssh.json");
        std::fs::write(
            &path,
            r#"{
                "url": "ws://127.0.0.1:41234",
                "token": "secret",
                "initial_session": "dev",
                "credential_id": "ssh:me@box",
                "transient": true,
                "alias": "box",
                "name": "Dev Box",
                "remember": true,
                "chromium_stream": {"max_height": 1080, "fps": 60, "bitrate_kbps": 8000}
            }"#,
        )
        .unwrap();
        let prepared = prepare(&[format!("--remote-connection={}", path.display())]).unwrap();
        assert_eq!(prepared.len(), 1);
        let entry = &prepared[0];
        assert_eq!(entry.url, "ws://127.0.0.1:41234");
        assert_eq!(entry.credential_id, "ssh:me@box");
        assert!(entry.transient);
        assert_eq!(entry.alias, "box");
        assert_eq!(entry.name, "Dev Box");
        assert!(entry.remember);
        assert_eq!(
            entry.chromium_stream,
            StreamQuality { max_height: 1080, fps: 60, bitrate_kbps: 8000 }
        );
        assert_eq!(entry.profile_url(), "ssh://me@box");
        assert!(entry.is_ssh_profile());
        assert_eq!(entry.vault_account(), "ssh:me@box");
        let saved = entry.saved_connection();
        assert_eq!(saved.url, "ssh://me@box");
        assert_eq!(saved.alias, "box");
        assert_eq!(saved.name, "Dev Box");
        assert!(saved.remember);
        assert_eq!(saved.chromium_stream, entry.chromium_stream);
    }

    #[test]
    fn persist_launch_profile_saves_new_ssh_handoff_without_leaking_token() {
        let directory = tempfile::tempdir().unwrap();
        let launch_path = directory.path().join("connections.json");
        let saved_path = directory.path().join("remote-connections.json");
        std::fs::write(
            &launch_path,
            r#"{"connections":[{"name":"fixture","alias":"dev","credential_id":"ssh:fixture","transient":true,"url":"ws://127.0.0.1:41234","token":"ephemeral-secret","initial_session":"$3"}]}"#,
        )
        .unwrap();
        let prepared = prepare(&[format!("--remote-connections={}", launch_path.display())]).unwrap();
        let persisted = persist_launch_profile(&saved_path, &prepared[0]).unwrap().unwrap();
        assert_eq!(persisted.url, "ssh://fixture");
        assert_eq!(persisted.alias, "dev");
        assert_eq!(persisted.initial_session, "$3");

        let on_disk = transport::load_connections(&saved_path).unwrap();
        assert_eq!(on_disk.len(), 1);
        assert_eq!(on_disk[0].url, "ssh://fixture");
        assert_eq!(on_disk[0].name, "fixture");
        assert_eq!(on_disk[0].alias, "dev");
        assert_eq!(on_disk[0].initial_session, "$3");
        let raw = std::fs::read_to_string(&saved_path).unwrap();
        assert!(!raw.contains("ephemeral-secret"));
        assert!(!raw.contains("41234"));
    }

    #[test]
    fn persist_launch_profile_preserves_existing_ssh_metadata_and_skips_ephemeral_ws() {
        let directory = tempfile::tempdir().unwrap();
        let saved_path = directory.path().join("remote-connections.json");
        let custom_stream = StreamQuality { max_height: 1080, fps: 60, bitrate_kbps: 10_000 };
        transport::write_connection(
            &saved_path,
            SavedConnection {
                name: "Workstation".into(),
                alias: "work".into(),
                url: "ssh://fixture".into(),
                initial_session: "$1".into(),
                hostname: "fixture-host".into(),
                platform: "linux".into(),
                username: "dev".into(),
                remember: true,
                chromium_stream: custom_stream,
            },
            transport::ConnectionWrite::Upsert,
        )
        .unwrap();

        // Repeat CLI SSH handoff without --alias preserves saved metadata and updates workspace.
        let ssh_launch = directory.path().join("ssh-repeat.json");
        std::fs::write(
            &ssh_launch,
            r#"{"connections":[{"name":"fixture","alias":"","credential_id":"ssh:fixture","transient":true,"url":"ws://127.0.0.1:45555","token":"t","initial_session":"$3"}]}"#,
        )
        .unwrap();
        let prepared = prepare(&[format!("--remote-connections={}", ssh_launch.display())]).unwrap();
        persist_launch_profile(&saved_path, &prepared[0]).unwrap().unwrap();
        let on_disk = transport::load_connections(&saved_path).unwrap();
        assert_eq!(on_disk.len(), 1);
        assert_eq!(on_disk[0].name, "Workstation");
        assert_eq!(on_disk[0].alias, "work");
        assert!(on_disk[0].remember);
        assert_eq!(on_disk[0].chromium_stream, custom_stream);
        assert_eq!(on_disk[0].hostname, "fixture-host");
        assert_eq!(on_disk[0].platform, "linux");
        assert_eq!(on_disk[0].username, "dev");
        assert_eq!(on_disk[0].initial_session, "$3");

        // Repeat SSH handoff with empty initial_session and explicit alias keeps session and updates alias.
        let ssh_alias_launch = directory.path().join("ssh-alias.json");
        std::fs::write(
            &ssh_alias_launch,
            r#"{"connections":[{"name":"fixture","alias":"box","credential_id":"ssh:fixture","transient":true,"url":"ws://127.0.0.1:45556","token":"t","initial_session":""}]}"#,
        )
        .unwrap();
        let prepared = prepare(&[format!("--remote-connections={}", ssh_alias_launch.display())]).unwrap();
        persist_launch_profile(&saved_path, &prepared[0]).unwrap().unwrap();
        let on_disk = transport::load_connections(&saved_path).unwrap();
        assert_eq!(on_disk[0].alias, "box");
        assert_eq!(on_disk[0].initial_session, "$3");
        assert_eq!(on_disk[0].name, "Workstation");

        // Explicitly ephemeral non-SSH entry must not be persisted.
        let ephemeral_launch = directory.path().join("ephemeral.json");
        std::fs::write(
            &ephemeral_launch,
            r#"{"connections":[{"url":"ws://127.0.0.1:49999","token":"t","transient":true}]}"#,
        )
        .unwrap();
        let prepared = prepare(&[format!("--remote-connections={}", ephemeral_launch.display())]).unwrap();
        assert!(persist_launch_profile(&saved_path, &prepared[0]).unwrap().is_none());
        let on_disk = transport::load_connections(&saved_path).unwrap();
        assert_eq!(on_disk.len(), 1);
        assert_eq!(on_disk[0].url, "ssh://fixture");
    }
}
