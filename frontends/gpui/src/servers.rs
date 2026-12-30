//! The Servers window, `ServerCard` and `ServerEditor`: a logo header, the
//! connected count with Connect all, one card per saved server with a ⋯
//! actions menu, "+ Add server", Done; an Add/Edit form; a removal
//! confirmation; and the Telegram 2FA code dialog.
use super::*;
use crate::address_field::Field;
use crate::text_box::{self, Hit, Limits, TextBox, TextHost};
use graffitty_client_config::bindings::{Action, Shortcut};
use graffitty_client_core::server_directory;
use graffitty_client_core::sessions_list;
use graffitty_client_core::ssh_tunnel::{self, SshTunnel};
use graffitty_client_core::transport::{self, Authentication, PendingCode, SavedConnection, StreamQuality};
use crate::server_reorder::{self as reorder, Phase, Reorder};
use std::{cell::Cell, collections::BTreeMap, rc::Rc};

gpui::actions!(sessions, [ShowServers]);
gpui::actions!(sessions, [InstallWorlds]);

/// Each workspace window's root, by window (phones and tablets). GPUI lends
/// a window out while it draws, so `WindowHandle::read` fails inside it:
/// the server list drawn beneath a page slide finds its workspace here.
#[derive(Default)]
struct Workspaces(std::collections::HashMap<gpui::WindowId, WeakEntity<Desktop>>);

impl Global for Workspaces {}

/// The workspace in `handle`, also while that window draws, without
/// double-leasing its `Desktop` entity if it is currently being updated.
fn workspace(handle: WindowHandle<Desktop>, cx: &App) -> Option<&Desktop> {
    handle.try_read(cx).or_else(|| {
        let entity = cx.try_global::<Workspaces>()?.0.get(&handle.window_id())?.upgrade()?;
        entity.try_read(cx)
    })
}

// The phone and tablet home screen is this server list.
#[cfg(any(target_os = "ios", target_os = "android"))]
pub(super) mod home;
#[path = "servers/home/worlds.rs"]
mod worlds;
#[cfg(any(target_os = "ios", target_os = "android", test))]
mod launch_cover;
#[cfg(any(target_os = "android", target_os = "ios"))]
mod restore_spinner;
pub(crate) mod key_form;
mod empty_session;
mod link;
mod reorder_touch;
pub(crate) use empty_session::{EmptySession, FirstSession};
pub(crate) use link::{Status, incompatible};

/// ConnectionPage.BACKGROUND, the button fill, and UIAccent colours.
const BACKGROUND: u32 = 0x101720;
const BUTTON: u32 = 0x293847;
const PRIMARY: u32 = 0x7544a1;
const ACCENT: u32 = 0xc6a0f6;
const DANGER: u32 = 0xff625c;
/// The default font colour.
const TEXT: u32 = 0xdfdfdf;

/// ServerEditor's stream options: (setting, caption, values).
const STREAM: [(&str, &str, &[u32]); 3] = [
    ("max_height", "Chromium stream resolution", &[0, 360, 540, 720, 1080, 1440, 2160]),
    ("fps", "Chromium stream frame rate", &[0, 15, 30, 60]),
    ("bitrate_kbps", "Chromium stream bitrate", &[0, 2000, 5000, 10000, 20000, 40000, 80000]),
];

/// ServerEditor's fields: (caption, placeholder).
const FIELDS: [(&str, &str); 4] = [
    ("Server name (optional)", "Use server hostname"),
    ("Server alias (CLI, optional)", "Automatic from hostname"),
    ("Server address", "your-server.local (default port 7183)"),
    ("Password", "Graffitty server's password (not SSH password)"),
];

/// ServerEditor.ssh_enabled: only DesktopServers offers ssh:// servers.
const SSH_ENABLED: bool = !cfg!(any(target_os = "ios", target_os = "android"));

/// A connection attempt's card state (ServerCard.update_state).
#[derive(Clone, Copy, PartialEq, Debug)]
enum Attempt {
    Connecting,
    Authenticating,
    Verification,
    VerificationFailed,
    Error,
    /// No remembered password for an automatic sign-in; tapping the card asks.
    Password,
    /// The phone home screen's explicit Disconnect.
    #[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
    Disconnected,
}

impl Attempt {
    fn pending(self) -> bool {
        matches!(self, Self::Connecting | Self::Authenticating | Self::Verification)
    }
}

/// The card states the phone's Disconnect ends: all but a server at rest.
fn ends_on_phone(state: &str) -> bool {
    !matches!(state, "disconnected" | "error")
}

/// ServerCard.update_state: the action's text and the status colour.
fn card_state(state: &str) -> (&'static str, u32) {
    let color = match state {
        "connected" => 0x70d194,
        "offline" | "password" | "verification" | "error" => 0xf3a35b,
        _ => 0xa7a9b5,
    };
    let action = match state {
        "connected" => "Connected",
        "offline" | "error" => "Retry now",
        "password" => "Enter current password",
        "connecting" => "Connecting…",
        "authenticating" => "Signing in…",
        "verification" => "Try sign-in again",
        _ => "Connect",
    };
    (action, color)
}

/// RemoteManager._authentication_failed and _connection_failed: what a
/// failed sign-in tells the phone user to do next.
fn sign_in_failure(error: &anyhow::Error) -> (Attempt, Status) {
    if link::incompatible(error).is_some() {
        return (Attempt::Error, Status::failure(error));
    }
    failure_guidance(transport::rejected_login(error), transport::interrupted_login(error), error.to_string())
}

fn failure_guidance(rejected: bool, interrupted: bool, message: String) -> (Attempt, Status) {
    if rejected && message.contains("Telegram") {
        (Attempt::VerificationFailed, Status::with("Verification failed · %s\nTry signing in again to request a new code.", [message]))
    } else if rejected {
        (Attempt::Password, Status::with("Sign-in failed · %s\nThe temporary password may have changed. Enter the current password shown on the computer.", [message]))
    } else if interrupted {
        (Attempt::Error, Status::offline(&message))
    } else {
        (Attempt::Error, Status::with("Connection error · %s", [message]))
    }
}

/// A home sign-in failure after which nothing retries (code verification):
/// the same guidance, but an interrupted one never promises a retry.
fn failure_without_retry(error: &anyhow::Error) -> (Attempt, Status) {
    if link::incompatible(error).is_some() {
        return (Attempt::Error, Status::failure(error));
    }
    failure_guidance(transport::rejected_login(error), false, error.to_string())
}

/// A home sign-in failure that will be retried (UI-12): Connecting until an
/// automatic retry has failed (`retried`), then Offline. Rejected and
/// incompatible sign-ins stay explicit.
fn retried_failure(error: &anyhow::Error, retried: bool) -> (Attempt, Status) {
    if retries_sign_in(error) && !retried {
        (Attempt::Connecting, Status::redial(None))
    } else {
        sign_in_failure(error)
    }
}

/// A lost link's card (ServerCard.update_state): Connecting while its
/// window redials and no redial has failed (UI-12), then Offline. A stopped
/// redial reads Offline on the phone home screen, else as an error.
fn lost_state(redialing: bool, home: bool, status: &Status) -> &'static str {
    if redialing && status.connecting() {
        "connecting"
    } else if redialing || home {
        "offline"
    } else {
        "error"
    }
}

/// What a phone sign-in that opened no window does to the launch's
/// automatic open.
#[derive(Clone, Copy, Debug, PartialEq)]
enum LaunchAfter {
    /// RemoteManager._connection_failed: the launch moves on.
    End,
    /// RemoteConnection retries in place and `open_when_ready` waits, still
    /// under the "Connecting…" cover.
    Keep,
    /// As `Keep`, but the card reads Offline, which lifts the cover
    /// (`_update_restore_cover`); the server still opens once it connects.
    Uncover,
}

/// UI-12: a network failure the home retries keeps the launch's open and
/// its place among the restore candidates; `connecting` is the card's
/// state until its first retry fails.
#[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
fn launch_after_failure(retry: bool, connecting: bool) -> LaunchAfter {
    match (retry, connecting) {
        (false, _) => LaunchAfter::End,
        (true, true) => LaunchAfter::Keep,
        (true, false) => LaunchAfter::Uncover,
    }
}

/// RemoteConnection retries a sign-in the network interrupted, so the home
/// card's Offline text ([`failure_guidance`]) promises it. Rejected
/// credentials and protocol mismatches wait for the user.
fn retries_sign_in(error: &anyhow::Error) -> bool {
    link::incompatible(error).is_none() && !transport::rejected_login(error) && transport::interrupted_login(error)
}

/// Home sign-ins the network interrupted, by URL: failures so far and the
/// generation of the one pending retry (RemoteConnection's `_failed_dials`
/// and `retry_at`). A newer failure, a success or another outcome replaces it.
#[derive(Default)]
struct SignInRetries(BTreeMap<String, (u32, u64)>);

impl Global for SignInRetries {}

impl SignInRetries {
    /// Schedules the next retry for `url`: its backoff and generation.
    fn fail(&mut self, url: &str) -> (std::time::Duration, u64) {
        let (failures, generation) = self.0.entry(url.to_owned()).or_default();
        let delay = transport::reconnect_delay(*failures);
        *failures += 1;
        *generation += 1;
        (delay, *generation)
    }

    /// Whether retry `generation` for `url` is still the pending one.
    fn due(&self, url: &str, generation: u64) -> bool {
        self.0.get(url).is_some_and(|&(_, pending)| pending == generation)
    }

    /// Whether an automatic retry for `url` has run since the user last acted.
    fn retried(&self, url: &str) -> bool {
        self.0.get(url).is_some_and(|&(failures, _)| failures > 0)
    }
}

/// Sign-ins the Sessions panel started (ModService ConnectServer), by URL.
#[derive(Default)]
pub(crate) struct Signing(pub(crate) BTreeMap<String, Option<crate::sessions_panel::PendingAction>>);

impl Global for Signing {}

impl Signing {
    /// One network attempt per server. A later explicit row selection wins.
    pub(crate) fn start(&mut self, url: &str, action: Option<crate::sessions_panel::PendingAction>) -> bool {
        if let Some(waiting) = self.0.get_mut(url) {
            if action.is_some() { *waiting = action; }
            return false;
        }
        self.0.insert(url.to_owned(), action);
        true
    }
}

/// Persisted SSH connection logs and post-connect SSH status across
/// Servers-window open/close cycles.
#[derive(Default)]
struct SshHistory {
    logs: BTreeMap<String, String>,
    status: BTreeMap<String, Status>,
}

impl Global for SshHistory {}

/// Active SSH sign-in stage in a Servers `Chooser`, covering the window after
/// `ssh_ready` removes the tunnel from `chooser.ssh` into `sign_ins` or `codes`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChooserSshState {
    Idle,
    Tunnel,
    SigningIn,
    Verifying,
}

fn chooser_ssh_state(
    has_ssh: bool,
    signing_in: bool,
    has_code: bool,
    attempt: Option<Attempt>,
) -> ChooserSshState {
    if has_ssh {
        ChooserSshState::Tunnel
    } else if has_code || matches!(attempt, Some(Attempt::Verification)) {
        ChooserSshState::Verifying
    } else if signing_in || matches!(attempt, Some(Attempt::Connecting | Attempt::Authenticating)) {
        ChooserSshState::SigningIn
    } else {
        ChooserSshState::Idle
    }
}

/// Active SSH connections started from the Sessions panel without opening the
/// Servers window (`DesktopServers.connect_server`). Hands off to `Chooser`
/// only when OpenSSH asks a prompt or authentication needs a 2FA code / form.
struct BackgroundSshEntry {
    generation: u64,
    status: Status,
    pending: Option<crate::sessions_panel::PendingAction>,
}

#[derive(Default)]
struct BackgroundSsh {
    next_generation: u64,
    active: BTreeMap<String, BackgroundSshEntry>,
}

impl Global for BackgroundSsh {}

impl BackgroundSsh {
    /// Registers a new background SSH attempt, or updates `pending` on an
    /// already running attempt and returns `None`.
    fn start(&mut self, url: &str, pending: Option<crate::sessions_panel::PendingAction>) -> Option<u64> {
        if let Some(entry) = self.active.get_mut(url) {
            if pending.is_some() {
                entry.pending = pending;
            }
            return None;
        }
        self.next_generation = self.next_generation.wrapping_add(1).max(1);
        let generation = self.next_generation;
        self.active.insert(
            url.to_owned(),
            BackgroundSshEntry {
                generation,
                status: "Checking SSH connection…".into(),
                pending,
            },
        );
        Some(generation)
    }

    fn contains(&self, url: &str) -> bool {
        self.active.contains_key(url)
    }

    fn is_current(&self, url: &str, generation: u64) -> bool {
        self.active.get(url).is_some_and(|entry| entry.generation == generation)
    }

    fn status(&self, url: &str) -> Option<&Status> {
        self.active.get(url).map(|entry| &entry.status)
    }

    fn set_status(&mut self, url: &str, generation: u64, status: Status) {
        if let Some(entry) = self.active.get_mut(url).filter(|e| e.generation == generation) {
            entry.status = status;
        }
    }

    fn take_matching(&mut self, url: &str, generation: u64) -> Option<Option<crate::sessions_panel::PendingAction>> {
        if self.is_current(url, generation) {
            self.active.remove(url).map(|entry| entry.pending)
        } else {
            None
        }
    }

    fn remove(&mut self, url: &str) {
        self.active.remove(url);
    }
}

#[derive(Debug, PartialEq)]
enum BackgroundSshAction {
    Continue,
    Prompt(String),
    Ready(Value),
    Ended(Option<i32>),
}

#[derive(Debug, PartialEq)]
struct BackgroundSshBatch {
    logs: Vec<String>,
    status: Option<String>,
    action: BackgroundSshAction,
}

/// Reduces one `SshTunnel::poll` batch for a background SSH launch: preserves
/// all status/diagnostic lines in order and determines whether polling
/// continues, hands off to a prompt, proceeds to sign in, or ended.
fn reduce_background_ssh_events(events: Vec<ssh_tunnel::Event>, translate: impl Fn(&str) -> String) -> BackgroundSshBatch {
    let mut logs = Vec::new();
    let mut status = None;
    let mut prompt: Option<String> = None;
    let mut ready: Option<Value> = None;
    let mut ended: Option<Option<i32>> = None;
    for event in events {
        match event {
            ssh_tunnel::Event::Status(message) => {
                logs.push(translate(&message));
                status = Some(message);
            }
            ssh_tunnel::Event::Diagnostic(line) => logs.push(line),
            ssh_tunnel::Event::Prompt(text) => {
                prompt = (!text.is_empty()).then_some(text);
            }
            ssh_tunnel::Event::Ready(settings) => ready = Some(settings),
            ssh_tunnel::Event::Ended(code) => ended = Some(code),
        }
    }
    let action = if let Some(code) = ended {
        BackgroundSshAction::Ended(code)
    } else if let Some(settings) = ready {
        BackgroundSshAction::Ready(settings)
    } else if let Some(prompt) = prompt {
        BackgroundSshAction::Prompt(prompt)
    } else {
        BackgroundSshAction::Continue
    };
    BackgroundSshBatch { logs, status, action }
}

/// Only the Servers list window (or mobile Home) can host SSH prompts/forms;
/// a desktop Install Worlds dialog is also a `Chooser`, so skip it.
fn is_servers_chooser(worlds_open: bool, is_home: bool) -> bool {
    !worlds_open || is_home
}

/// Opens or activates the Servers window for a background SSH launch that now
/// requires user input (OpenSSH prompt, 2FA code, password form, or failure).
fn ensure_servers_window(source: &WeakEntity<Desktop>, cx: &mut App) -> Option<WindowHandle<Chooser>> {
    if let Some(desktop) = source.upgrade() {
        let handle = desktop.update(cx, |ui, cx| {
            let _ = ui.show_servers(cx);
            ui.servers
        });
        if let Some(handle) = handle {
            return Some(handle);
        }
    }
    if let Some(handle) = cx
        .windows()
        .into_iter()
        .filter_map(|w| w.downcast::<Chooser>())
        .find(|handle| {
            handle
                .read(cx)
                .is_ok_and(|chooser| is_servers_chooser(chooser.worlds.is_some(), chooser.is_home()))
        })
    {
        let _ = handle.update(cx, |_, window, _| window.activate_window());
        return Some(handle);
    }
    let fallback = cx.windows().into_iter().filter_map(|w| w.downcast::<Desktop>()).next()?;
    fallback
        .update(cx, |ui, _, cx| {
            let _ = ui.show_servers(cx);
            ui.servers
        })
        .ok()
        .flatten()
}

/// Records and immediately shows an SSH failure toast in the source (or any
/// open) desktop window, deduplicating repeated identical notices via
/// `Desktop::deliver_notice`, and optionally reveals the Servers window.
fn notify_ssh_failure(source: &WeakEntity<Desktop>, message: String, open_servers: bool, cx: &mut App) {
    let id = cx.default_global::<notifications::History>().post("Servers", message);
    let delivered = source
        .upgrade()
        .map(|desktop| {
            desktop.update(cx, |ui, cx| {
                ui.deliver_notice(id, cx);
                cx.notify();
            });
        })
        .is_some();
    if !delivered
        && let Some(fallback) = cx.windows().into_iter().filter_map(|w| w.downcast::<Desktop>()).next()
    {
        let _ = fallback.update(cx, |ui, _, cx| {
            ui.deliver_notice(id, cx);
            cx.notify();
        });
    }
    if open_servers {
        let _ = ensure_servers_window(source, cx);
    }
}

/// Keep the source Desktop unleased while replacing its root or placing a sibling.
pub(super) fn open_verified_server(
    target: Option<WindowHandle<Desktop>>,
    settings: graffitty_client_config::config::Resolved,
    profile: &SavedConnection,
    password: String,
    transport: transport::ClientTransport,
    tunnel: Option<SshTunnel>,
    pending: Option<crate::sessions_panel::PendingAction>,
    cx: &mut App,
) -> Result<WindowHandle<Desktop>> {
    // Leave the new connection as the only one to this server.
    crate::background_servers::forget(&profile.url, cx);
    let display = pending.as_ref().map(|action| action.display(cx)).transpose()?.flatten();
    let connection = crate::commands::remote_connection(transport, &profile.url)?;
    let (handle, local_return) = match target.filter(|_| display.is_none()) {
        Some(window) => {
            let local = window.read(cx)?.return_point();
            (swap_for_connection(window, connection, settings, cx)?, local)
        }
        None => {
            let saved = pending.as_ref().and_then(crate::sessions_panel::PendingAction::placement);
            let peer = matches!(&pending, Some(crate::sessions_panel::PendingAction::OpenOnDisplay {
                plan: crate::placement::RemoteWindow::Monitor(_), ..
            }));
            let window = if peer {
                crate::open_monitor_peer(connection, settings, display, cx)?
            } else {
                open_desktop(connection, settings, display, saved, false, cx)?
            };
            (window, None)
        }
    };
    handle.update(cx, |desktop, _, cx| -> Result<()> {
        desktop.local_return = local_return;
        desktop.signed_in(profile, password, tunnel, cx);
        crate::sessions_panel::apply_pending_action(desktop, profile, pending, cx)
    })??;
    Ok(handle)
}

/// [`open_verified_server`] behind `window`, which keeps showing its server.
fn connect_behind(
    window: WindowHandle<Desktop>,
    settings: graffitty_client_config::config::Resolved,
    profile: &SavedConnection,
    password: String,
    transport: transport::ClientTransport,
    tunnel: Option<SshTunnel>,
    cx: &mut App,
) -> Result<()> {
    crate::background_servers::forget(&profile.url, cx);
    let connection = crate::commands::remote_connection(transport, &profile.url)?;
    let desktop = crate::background_desktop(window, connection, settings, cx)?;
    desktop.update(cx, |desktop, cx| desktop.signed_in(profile, password, tunnel, cx));
    cx.refresh_windows();
    Ok(())
}

/// Appends a line to the global SSH log for `url` and mirrors it into every
/// open Servers window without re-entering any currently leased `Chooser`.
fn record_ssh_log(url: &str, line: &str, cx: &mut App) {
    let history = cx.default_global::<SshHistory>();
    let entry = history.logs.entry(url.to_owned()).or_default();
    ssh_tunnel::append_log(entry, line);
    let url = url.to_owned();
    let line = line.to_owned();
    cx.defer(move |cx| {
        for handle in cx.windows().into_iter().filter_map(|w| w.downcast::<Chooser>()) {
            let _ = handle.update(cx, |ui, _, cx| ui.ssh_log_local(&url, &line, cx));
        }
    });
}

/// Records a post-connect SSH tunnel drop for `url` in `SshHistory`, appends
/// the failure message to every open Servers window's log, marks its card as
/// failed, and refreshes cards.
fn record_ssh_failed(url: &str, message: &str, cx: &mut App) {
    let history = cx.default_global::<SshHistory>();
    let entry = history.logs.entry(url.to_owned()).or_default();
    ssh_tunnel::append_log(entry, message);
    history.status.insert(url.to_owned(), "SSH connection failed.".into());
    let url = url.to_owned();
    let message = message.to_owned();
    cx.defer(move |cx| {
        for handle in cx.windows().into_iter().filter_map(|w| w.downcast::<Chooser>()) {
            let _ = handle.update(cx, |ui, _, cx| {
                ui.ssh_log_local(&url, &message, cx);
                ui.attempts.insert(url.clone(), (Attempt::Error, "SSH connection failed.".into()));
                cx.notify();
            });
        }
    });
}

/// Continuation invoked when the Servers window's inline Telegram 2FA dialog
/// verifies a code started outside `Chooser::connect` (e.g. `--remote-connection`
/// launch or the Sessions panel's `ConnectServer`).
enum CodeContinuation {
    /// Another flow waits for this link. `cancel` hears the dialog's Cancel,
    /// so that flow can tell the user's choice from a refused or closed dialog.
    PendingLink {
        reply: async_channel::Sender<transport::ClientTransport>,
        cancel: Option<async_channel::Sender<()>>,
    },
    RemoteLaunch {
        entry: crate::remote_launch::Entry,
        target: crate::remote_launch::LaunchTarget,
    },
    SessionPanel {
        profile: SavedConnection,
        action: Option<crate::sessions_panel::PendingAction>,
        settings: graffitty_client_config::config::Resolved,
        /// The password was just read from the vault, so it is already saved.
        from_vault: bool,
    },
}

/// Opens the Servers window's inline Telegram 2FA dialog for a
/// `--remote-connection(s)=` launch entry and finishes presenting it via
/// [`crate::remote_launch::finish_verified`] once verified.
#[allow(dead_code)]
pub(crate) fn prompt_code_required(
    entry: crate::remote_launch::Entry,
    pending: PendingCode,
    target: crate::remote_launch::LaunchTarget,
    cx: &mut App,
) {
    let source = target.source;
    let profile = entry.saved_connection();
    let password = entry.password.clone();
    #[cfg(any(target_os = "ios", target_os = "android"))]
    let list = home::home_window(cx).or_else(|| {
        source
            .update(cx, |ui, _, cx| {
                let _ = ui.show_servers(cx);
                ui.servers
            })
            .ok()
            .flatten()
    });
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    let list = source
        .update(cx, |ui, _, cx| {
            let _ = ui.show_servers(cx);
            ui.servers
        })
        .ok()
        .flatten();
    let Some(list) = list else { return };
    let continuation = CodeContinuation::RemoteLaunch { entry, target };
    let _ = list.update(cx, |chooser, window, cx| {
        window.activate_window();
        chooser.ask_code_with_continuation(profile, password, pending, continuation, cx);
    });
}

/// DesktopServers.progress (TerminalApplication.server_progress): what a
/// connection to `url` is doing while it starts ("Preparing remote
/// server…"), translated; empty when it is not starting. The Sessions panel
/// shows it in place of Connect.
pub(crate) fn server_progress(url: &str, cx: &App) -> String {
    let locale = graffitty_client_core::localization::effective(None, &cx.global::<language::Preference>().0);
    let connecting = || graffitty_client_core::localization::text(locale, "Connecting…").into_owned();
    for handle in cx.windows().into_iter().filter_map(|w| w.downcast::<Chooser>()) {
        let Some(chooser) = handle.try_read(cx) else { continue };
        let attempt = chooser.attempts.get(url);
        if chooser.ssh.contains_key(url) {
            return attempt.map_or_else(connecting, |(_, status)| status.text(locale));
        }
        if matches!(attempt, Some((Attempt::Connecting | Attempt::Authenticating, _))) {
            return connecting();
        }
    }
    if let Some(status) = cx.try_global::<BackgroundSsh>().and_then(|bg| bg.status(url)) {
        return status.text(locale);
    }
    let redialing = cx.windows().into_iter().filter_map(|w| w.downcast::<Desktop>()).filter_map(|h| workspace(h, cx)).any(|d| {
        d.remote_url.as_deref() == Some(url) && d.messages.server_lost() && d.reconnecting
    });
    if redialing {
        return connecting();
    }
    if cx.try_global::<Signing>().is_some_and(|signing| signing.0.contains_key(url)) {
        return connecting();
    }
    String::new()
}

/// Redraws the server cards (font progress changed).
pub(crate) fn refresh_cards(cx: &mut App) {
    for handle in cx.windows().into_iter().filter_map(|w| w.downcast::<Chooser>()) {
        let _ = handle.update(cx, |_, _, cx| cx.notify());
    }
}

/// Live reconnect stopped because the server rejected the saved password:
/// mark its card as `Attempt::Password` so tapping opens the password editor.
pub(crate) fn password_rejected(url: &str, status: Status, cx: &mut App) {
    crate::vault::invalidate(url);
    for handle in cx.windows().into_iter().filter_map(|w| w.downcast::<Chooser>()) {
        let _ = handle.update(cx, |ui, _, cx| {
            ui.passwords.remove(url);
            ui.attempts.insert(url.to_owned(), (Attempt::Password, status.clone()));
            cx.notify();
        });
    }
}

/// RemoteManager._connection_failed for a server whose fonts could not
/// load: its window closes and the card reads "Connection error · …".
#[cfg(any(target_os = "ios", target_os = "android"))]
pub(crate) fn fonts_failed(url: &str, message: String, cx: &mut App) {
    if let Some(home) = home::home_window(cx) {
        let url = url.to_owned();
        let _ = home.update(cx, |ui, window, cx| {
            ui.start_failed(&url);
            ui.restore_failed(&url, window, cx);
            ui.attempts.insert(url.clone(), (Attempt::Error, Status::with("Connection error · %s", [message])));
            cx.notify();
        });
    }
    let Some(handle) = Chooser::connected(url, cx) else { return };
    cx.defer(move |cx| {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
    });
}

/// ConnectionName.address: host and port (80 or 443 when absent) and any
/// path, without the scheme.
fn display_address(url: &str) -> String {
    if url.starts_with("ssh://") {
        return url.to_owned();
    }
    let text = url.strip_prefix("ws://").or_else(|| url.strip_prefix("wss://")).unwrap_or(url);
    let authority = text.split('/').next().unwrap_or_default();
    let suffix = &text[authority.len()..];
    let mut authority = authority.to_owned();
    if authority.ends_with(']') || !authority.contains(':') {
        authority += if url.starts_with("wss://") { ":443" } else { ":80" };
    }
    authority + if suffix == "/" { "" } else { suffix }
}

/// ServerEditor's option titles.
fn stream_title(key: &str, value: u32) -> String {
    match (key, value) {
        ("max_height", 0) => "Auto".into(),
        (_, 0) => "Auto".into(),
        ("max_height", v) => format!("{v}p"),
        ("fps", v) => format!("{v} FPS"),
        (_, v) => format!("{} Mbps", v / 1000),
    }
}

pub(super) fn unsaved_profile(url: String) -> SavedConnection {
    SavedConnection {
        name: String::new(), alias: String::new(), url, initial_session: String::new(),
        hostname: String::new(), platform: String::new(), username: String::new(),
        remember: false, chromium_stream: StreamQuality::default(),
    }
}

/// The saved Chromium stream limits for `url`, defaulting to Auto.
pub(crate) fn saved_stream(url: &str) -> StreamQuality {
    let saved = connections_path().and_then(|path| transport::load_connections(&path)).unwrap_or_default();
    saved.into_iter().find(|entry| entry.url == url).map(|entry| entry.chromium_stream).unwrap_or_default()
}

/// RemoteConnection's auth_start: `chromium_stream` carries the limits
/// (zero is Auto) for every sign-in.
pub(crate) fn sign_in_streaming(url: &str, password: &str, stream: StreamQuality) -> Result<Authentication> {
    let mut capabilities = sign_in_capabilities();
    // Let portrait panes request 2160 lines within the normal pixel
    // budget. Automatic landscape demand stays capped in the client.
    let mut negotiated = stream;
    if negotiated.max_height == 0 {
        negotiated.max_height = 2160;
    }
    capabilities.insert("chromium_stream".into(), json!(negotiated));
    let result = transport::authenticate_with_capabilities(url, password, None, &capabilities);
    if let Err(error) = &result && transport::rejected_login(error) {
        crate::vault::invalidate(url);
    }
    result
}

/// The server an alias stands for. `gft remote connect` names an SSH server
/// `ssh:host`, so both routes to it count as the same one.
#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn alias_identity(url: &str) -> String {
    url.strip_prefix("ssh://").map_or_else(|| url.to_owned(), |host| format!("ssh:{host}"))
}

/// Publishes an edited alias on every connection to `url`.
#[cfg(not(any(target_os = "ios", target_os = "android")))]
fn publish_edited_alias(url: &str, cx: &mut App) {
    let shown = cx.windows().into_iter().filter_map(|w| w.downcast::<Desktop>()).filter_map(|w| w.entity(cx).ok()).collect::<Vec<_>>();
    for desktop in shown.into_iter().chain(crate::background_servers::entities(cx)) {
        if desktop.read(cx).remote_url.as_deref() == Some(url) {
            desktop.update(cx, |ui, _| ui.publish_alias());
        }
    }
}

pub(super) fn connections_path() -> Result<PathBuf> {
    Ok(crate::commands::state_directory()
        .ok_or_else(|| anyhow::anyhow!("Missing user state directory"))?
        .join("remote-connections.json"))
}

/// What a network sign-in tells the server: display features only. A remote
/// client never names or creates a session at sign-in; it reattaches the
/// remembered or last session afterwards.
fn sign_in_capabilities() -> serde_json::Map<String, Value> {
    let mut options = AttachOptions::default();
    video::configure(&mut options);
    options.capabilities.insert("features".into(), json!(crate::osc_clipboard::FEATURES));
    options.capabilities
}

/// RemoteViewState's `remote-views.json`, beside the saved servers.
pub(super) fn views_path() -> Result<PathBuf> {
    Ok(connections_path()?.with_file_name("remote-views.json"))
}

/// RemoteViewState._init: `recent_connections` of a version 1 document,
/// most recently watched first. It names saved servers only; never a
/// password.
#[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
fn recent_connections(document: &str) -> Vec<String> {
    let Ok(value) = serde_json::from_str::<Value>(document) else { return Vec::new() };
    if value["version"].as_f64() != Some(1.) || !value["connections"].is_object() {
        return Vec::new();
    }
    let raw: Vec<String> = value["recent_connections"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    server_directory::normalize_recent_connections(&raw)
}

/// RemoteViewState._save with new `recent_connections`; the views and
/// sessions another client saved stay as they were.
#[cfg(test)]
fn with_recent_connections(document: Option<&str>, recent: &[String]) -> String {
    let previous = document
        .and_then(|text| serde_json::from_str::<Value>(text).ok())
        .filter(|value| value["version"].as_f64() == Some(1.) && value["connections"].is_object());
    let kept = |key: &str| previous.as_ref().map(|value| value[key].clone()).filter(Value::is_object).unwrap_or_else(|| json!({}));
    json!({"version": 1, "connections": kept("connections"), "sessions": kept("sessions"), "recent_connections": recent}).to_string()
}

/// Clears a saved server's vault entry before removing its profile; missing
/// entries succeed, while store-open or delete errors abort removal.
fn forget_credential<E>(
    open: impl FnOnce() -> Result<E, crate::vault::Error>,
    delete: impl FnOnce(E) -> Result<(), crate::vault::Error>,
) -> Result<(), crate::vault::Error> {
    match open().and_then(delete) {
        Ok(()) | Err(crate::vault::Error::NoEntry) => Ok(()),
        Err(error) => Err(error),
    }
}

/// Resolves the password for a sign-in attempt: explicit input wins, otherwise
/// a remembered server reads from the device vault (`NoEntry` -> empty string,
/// storage errors propagate so `Chooser::finish` surfaces the fault).
fn resolve_connect_password(
    explicit: Option<String>,
    remember: bool,
    ssh: bool,
    profile_url: &str,
    url: &str,
    load_ssh: impl FnOnce(&str) -> Result<Option<String>, crate::vault::Error>,
    load_ws: impl FnOnce(&str) -> Result<Option<String>, crate::vault::Error>,
) -> Result<String, crate::vault::Error> {
    match explicit {
        Some(password) => Ok(password),
        None if remember && ssh => Ok(load_ssh(profile_url)?.unwrap_or_default()),
        None if remember => Ok(load_ws(url)?.unwrap_or_default()),
        None => Ok(String::new()),
    }
}

/// Removes vault entries for previous addresses after a server move.
/// Remaining addresses stay queued so the user can retry once the vault
/// is accessible again.
fn cleanup_moved_credentials<E>(
    pending: &mut Vec<String>,
    current_url: &str,
    mut open: impl FnMut(&str) -> Result<E, crate::vault::Error>,
    mut delete: impl FnMut(E) -> Result<(), crate::vault::Error>,
) -> Result<(), crate::vault::Error> {
    pending.retain(|url| url != current_url);
    while let Some(old) = pending.first().cloned() {
        forget_credential(|| open(&old), &mut delete)?;
        pending.remove(0);
    }
    Ok(())
}

/// The saved servers opened most recently, newest first.
#[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
fn recent_servers() -> Vec<String> {
    views_path().ok().and_then(|path| std::fs::read_to_string(path).ok()).map_or_else(Vec::new, |text| recent_connections(&text))
}

/// Resolves settings for a new mobile server window: prefers a fresh
/// `commands::configuration()` read (picking up remembered transitions,
/// effects, touch scrolling, and world settings), falls back to `base` on
/// error, and keeps the live language preference.
#[cfg_attr(not(any(target_os = "ios", target_os = "android", test)), allow(dead_code))]
fn resolve_home_settings(
    base: &graffitty_client_config::config::Resolved,
    fresh: Result<graffitty_client_config::config::Resolved>,
    live_language: Option<&str>,
) -> graffitty_client_config::config::Resolved {
    let mut resolved = match fresh {
        Ok(resolved) => resolved,
        Err(_) => base.clone(),
    };
    if let Some(language) = live_language {
        resolved.settings.language = Some(language.to_owned());
    }
    resolved
}

/// RemoteViewState.remember_connection (`remember`) or forget_connection.
#[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
fn update_recent_servers(url: &str, remember: bool, cx: &mut App) {
    crate::view_state::save(cx, |pending| pending.recent(url, remember));
}

pub(super) fn show_save_failure(error: anyhow::Error, cx: &mut App) {
    cx.defer(move |cx| {
        let windows = cx.windows();
        if let Some(window) = windows.iter().find_map(|w| w.downcast::<Desktop>())
            && window.update(cx, |ui, _, cx| ui.view_save_failed(&error, cx)).is_ok()
        {
            return;
        }
        // Mobile can be on the landing page with no workspace yet.
        if let Some(chooser) = windows.iter().find_map(|w| w.downcast::<Chooser>()) {
            let _ = chooser.update(cx, |ui, _, cx| {
                ui.error = Some(ui.label("Could not save the workspace view on this device: %s", cx)
                    .replacen("%s", &error.to_string(), 1));
                cx.notify();
            });
        }
    });
}

/// RemoteManager._restore_recent_connections (UI-09, UI-12): the saved
/// servers a phone signs in to at launch, in order, and the ones it may
/// open, in order.
///
/// - Every saved WebSocket server is tried, with its remembered password
///   only; one without needs the card tapped.
/// - An SSH server waits for a tap: it needs a password typed each time.
/// - The recent servers go first. The newest opens in front; if it is slow
///   or fails, the next recent one that connects does. A removed server
///   opens nothing.
#[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
fn launch_plan(saved: &[SavedConnection], recent: &[String]) -> (Vec<String>, Vec<String>) {
    let saved_urls: Vec<String> = saved.iter().map(|e| e.url.clone()).collect();
    let plan = server_directory::launch_connect_plan(&saved_urls, recent, &[]);
    (plan.connect, plan.candidates)
}

/// Merges saved connections with an optional active unsaved connection URL
/// using `graffitty_client_core::server_directory::merge_saved_order`.
fn merge_saved_entries(loaded: Vec<SavedConnection>, current: Option<String>) -> Vec<SavedConnection> {
    let mut by_url: std::collections::HashMap<String, SavedConnection> =
        std::collections::HashMap::with_capacity(loaded.len());
    let mut saved_urls = Vec::with_capacity(loaded.len());
    for entry in loaded {
        saved_urls.push(entry.url.clone());
        by_url.entry(entry.url.clone()).or_insert(entry);
    }
    let extras: Vec<String> = current.into_iter().collect();
    server_directory::merge_saved_order(&saved_urls, &extras)
        .into_iter()
        .map(|url| by_url.remove(&url).unwrap_or_else(|| unsaved_profile(url)))
        .collect()
}

/// What a server signing in from the phone's list opens.
#[derive(Debug, PartialEq)]
#[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
enum Entry {
    /// Nothing: it stays behind the page in front.
    Stay,
    /// Its own workspace.
    This,
    /// The first connected server in list order.
    FirstConnected,
}

/// RemoteManager._try_auto_open and _connected_transition: `url` opens when
/// it is the awaited `start`, or Connect all awaits any server; else, with
/// nothing awaited, the last saved server to connect opens the first one,
/// but only over the list.
#[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
fn entry_on_connect(url: &str, start: Option<&str>, open_any: bool, all_connected: bool, list_in_front: bool) -> Entry {
    match start {
        Some(start) if start == url => Entry::This,
        Some(_) => Entry::Stay,
        None if open_any => Entry::This,
        None if all_connected && list_in_front => Entry::FirstConnected,
        None => Entry::Stay,
    }
}

/// Whether the exact password for this chooser entry is already in the vault.
/// A replacement gets its own flag so a pending write cannot mark it saved.
#[derive(Clone)]
struct ServerPassword {
    text: String,
    stored: Rc<Cell<bool>>,
}

impl ServerPassword {
    fn new(text: String, stored: bool) -> Self {
        Self { text, stored: Rc::new(Cell::new(stored)) }
    }

    fn submitted(previous: Option<&Self>, text: String, remember: bool) -> Self {
        if remember && let Some(previous) = previous.filter(|p| p.text == text) {
            return previous.clone();
        }
        Self::new(text, false)
    }

    /// The password a code verification signed in with. One just read from
    /// the vault is saved already; any other keeps what is known about it.
    fn verified(previous: Option<&Self>, text: String, remember: bool, from_vault: bool) -> Self {
        if remember && from_vault {
            return Self::new(text, true);
        }
        Self::submitted(previous, text, remember)
    }
}

#[derive(Default)]
struct Editor {
    was_saved: bool,
    editing: Option<SavedConnection>,
    session_action: Option<crate::sessions_panel::PendingAction>,
    /// Name, alias, address and password.
    fields: [TextBox; 4],
    /// The password's eye is open.
    revealed: bool,
    focus: Option<usize>,
    /// The control under the keyboard, when it is not a field.
    control: Option<Control>,
    /// Where that control is, for [`follow_focus`].
    control_box: Rc<Cell<Bounds<Pixels>>>,
    /// Where the open stream list is.
    options_box: Rc<Cell<Bounds<Pixels>>>,
    remember: bool,
    stream: [u32; 3],
    /// The open stream option list.
    choosing: Option<usize>,
    status: String,
    scroll: [Rc<Cell<f32>>; 4],
    bounds: [Rc<Cell<Bounds<Pixels>>>; 4],
    /// The password as the vault has it for the address in `editing`.
    prefilled: Option<ServerPassword>,
    /// Drop a pending vault read when this editor closes.
    prefill_request: Rc<()>,
    /// Each field's box, for [`follow_focus`].
    boxes: [Rc<Cell<Bounds<Pixels>>>; 4],
    /// Previous server addresses whose vault credentials still need cleanup
    /// after an address change was committed to disk.
    orphaned_credentials: Vec<String>,
    /// The field and form height last scrolled into view ([`follow_focus`]).
    followed: Rc<Cell<Option<(usize, Pixels)>>>,
}

/// What Tab reaches in the form after its four fields, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Control {
    Remember,
    Stream(usize),
    OpenNew,
    Save,
    Back,
}

impl Control {
    const ALL: [Self; 7] = [Self::Remember, Self::Stream(0), Self::Stream(1), Self::Stream(2), Self::OpenNew, Self::Save, Self::Back];
}

/// [`Chooser::card_focus`] for the button below the cards. No server has an empty address.
const ADD_SERVER: &str = "";

impl Editor {
    /// Tab and Shift+Tab: the fields, then every control, then around.
    fn step(&mut self, back: bool, open_new: bool) {
        let controls: Vec<_> = Control::ALL.into_iter().filter(|c| open_new || *c != Control::OpenNew).collect();
        let stops: Vec<usize> = (0..self.fields.len() + controls.len()).collect();
        let current = self.focus.or_else(|| {
            controls.iter().position(|c| Some(*c) == self.control).map(|i| self.fields.len() + i)
        });
        let next = cycle_focus(&stops, current.as_ref(), back).unwrap_or(0);
        self.focus = (next < self.fields.len()).then_some(next);
        self.control = next.checked_sub(self.fields.len()).map(|i| controls[i]);
        // As a tap on a field: the stream list closes.
        self.choosing = None;
    }

    /// The arrows on a stream choice, as in a native pop-up button.
    fn step_stream(&mut self, index: usize, back: bool) {
        let values = STREAM[index].2;
        let at = values.iter().position(|v| *v == self.stream[index]).unwrap_or(0);
        self.stream[index] = values[if back { at.saturating_sub(1) } else { (at + 1).min(values.len() - 1) }];
    }

    /// The password stays in the form when the address changes: the same
    /// computer often gets a new one. The vault holds it only for the old
    /// address, so it counts as unsaved for `url`.
    fn moved_to(&mut self, url: &str) {
        if self.editing.as_ref().is_none_or(|e| e.url != url) {
            self.prefilled = None;
        }
    }

    /// The remembered password arrives, unless one was typed meanwhile.
    fn prefill(&mut self, password: String) {
        if self.fields[3].text.is_empty() {
            self.fields[3] = TextBox::new(password.clone());
            self.prefilled = Some(ServerPassword::new(password, true));
        }
    }
}

struct Code {
    continuation: Option<CodeContinuation>,
    profile: SavedConnection,
    in_new_window: bool,
    password: String,
    pending: PendingCode,
    field: TextBox,
    scroll: Rc<Cell<f32>>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    tunnel: Option<SshTunnel>,
    /// A dropped window's redial asked for the code: that window takes the link.
    redial: Option<WeakEntity<Desktop>>,
}

/// An asynchronous sign-in can cover a settings draft at any time.
/// Keep native input, hardware keys and deferred menus in the same order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChooserLayer {
    Verification,
    Removal,
    Editor,
    Page,
}

impl ChooserLayer {
    fn front(verifying: bool, removing: bool, editing: bool) -> Self {
        if verifying {
            Self::Verification
        } else if removing {
            Self::Removal
        } else if editing {
            Self::Editor
        } else {
            Self::Page
        }
    }
}

impl Chooser {
    fn front_layer(&self) -> ChooserLayer {
        ChooserLayer::front(!self.codes.is_empty(), self.removing.is_some(), self.editor.is_some())
    }
}

/// ClientAuthentication: at most six characters.
const CODE: Limits = Limits { characters: Some(6), digits: false, lines: false };

/// A field in the Servers window / phone home screen that takes IME input.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Typing {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    DictationKey,
    /// Install Worlds' Import URL form: its one link field.
    WorldUrl,
    WorldPassword,
    Code(String),
    /// The server form's field: name, alias, address, password.
    Server(usize),
    SshAnswer(String),
}

impl Typing {
    /// Secrets open the keyboard's password editor.
    fn kind(&self) -> gpui::TextInputKind {
        match self {
            #[cfg(any(target_os = "ios", target_os = "android"))]
            Typing::DictationKey => gpui::TextInputKind::Password,
            Typing::WorldUrl => gpui::TextInputKind::Address,
            Typing::WorldPassword => gpui::TextInputKind::Password,
            Typing::Server(3) | Typing::SshAnswer(_) => gpui::TextInputKind::Password,
            Typing::Server(2) => gpui::TextInputKind::Address,
            Typing::Code(_) => gpui::TextInputKind::Number,
            Typing::Server(_) => gpui::TextInputKind::Text,
        }
    }

    /// An SSH answer sits in the server list. A card or log menu, Settings,
    /// or a dialog or cover over that list hides its native editor, so a tap
    /// outside the menu reaches GPUI and closes it. The form, code and
    /// dictation key fields are their own front layers (the key form covers
    /// itself under its model list).
    #[cfg(any(target_os = "ios", target_os = "android", test))]
    fn covered(&self, menu_open: bool, list_obscured: bool) -> bool {
        matches!(self, Typing::SshAnswer(_)) && (menu_open || list_obscured)
    }
}

/// An SSH window's live sign-in: its tunnel's loopback WebSocket endpoint
/// and the token that signed in there. Memory only: never saved, logged or
/// shown (no `Debug`), and dropped with the tunnel, the launch lease's window
/// or the window itself.
#[derive(Clone)]
pub(crate) struct SshSignIn {
    pub(crate) endpoint: String,
    pub(crate) token: String,
}

/// Where a remote checkpoint restore signs in.
pub(crate) struct RestoreTarget {
    /// The saved server URL (`ssh://<dest>` for SSH): its limits, its
    /// connection's state and its Telegram prompt.
    pub(crate) profile: String,
    /// The WebSocket address to sign in at.
    pub(crate) endpoint: String,
    /// `None` reads the vault for a network server's saved password.
    pub(crate) password: Option<String>,
}

/// An SSH server signs in again at its live tunnel with the token its window
/// used; `ssh://` is not a WebSocket address and the vault holds no tunnel
/// token. A closed tunnel fails here, before the server prepares anything.
pub(crate) fn restore_target(
    profile: Option<&str>,
    password: Option<&str>,
    ssh: Option<&SshSignIn>,
) -> Result<RestoreTarget> {
    let profile = profile.filter(|url| !url.is_empty()).ok_or_else(|| anyhow::anyhow!("Missing remote server address"))?;
    if profile.starts_with("ssh://") {
        let ssh = ssh.ok_or_else(|| anyhow::anyhow!("SSH connection closed"))?;
        anyhow::ensure!(
            ssh.endpoint.starts_with("ws://") || ssh.endpoint.starts_with("wss://"),
            "SSH tunnel has no WebSocket endpoint"
        );
        return Ok(RestoreTarget {
            profile: profile.to_owned(),
            endpoint: ssh.endpoint.clone(),
            password: Some(ssh.token.clone()),
        });
    }
    Ok(RestoreTarget { profile: profile.to_owned(), endpoint: profile.to_owned(), password: password.map(str::to_owned) })
}

/// Endpoint and credentials for automatic remote reconnect and redial 2FA:
/// network servers redial their saved URL with `remote_password`, while SSH
/// servers redial their live tunnel's loopback WebSocket with its token.
pub(crate) struct RedialTarget {
    /// Saved server URL (`ssh://<dest>` for SSH): stream limits, connection
    /// identity, card status and Telegram 2FA prompt.
    pub(crate) profile: String,
    /// WebSocket address to sign in at (loopback endpoint for SSH).
    pub(crate) endpoint: String,
    /// Password or tunnel token to sign in with.
    pub(crate) password: String,
    /// True when dialing an SSH tunnel loopback endpoint.
    pub(crate) ssh: bool,
}

pub(crate) fn redial_target(
    profile: Option<&str>,
    password: Option<&str>,
    ssh: Option<&SshSignIn>,
) -> Option<RedialTarget> {
    let profile = profile.filter(|url| !url.is_empty())?;
    if profile.starts_with("ssh://") {
        let ssh = ssh?;
        if !(ssh.endpoint.starts_with("ws://") || ssh.endpoint.starts_with("wss://")) || ssh.token.is_empty() {
            return None;
        }
        return Some(RedialTarget {
            profile: profile.to_owned(),
            endpoint: ssh.endpoint.clone(),
            password: ssh.token.clone(),
            ssh: true,
        });
    }
    Some(RedialTarget {
        profile: profile.to_owned(),
        endpoint: profile.to_owned(),
        password: password?.to_owned(),
        ssh: false,
    })
}

/// Whether an in-flight remote redial still belongs to an active recovery loop.
/// Stops SSH redials immediately once `keep_ssh_tunnel` clears `ssh_sign_in`.
pub(crate) fn redial_still_active(reconnecting: bool, ssh: bool, has_ssh_sign_in: bool) -> bool {
    reconnecting && (!ssh || has_ssh_sign_in)
}

#[cfg(test)]
mod restore_target_tests {
    use super::{SshSignIn, redial_still_active, redial_target, restore_target};

    fn tunnel() -> SshSignIn {
        SshSignIn { endpoint: "ws://127.0.0.1:41234".into(), token: "tunnel-token".into() }
    }

    #[test]
    fn an_ssh_server_restores_through_its_live_tunnel() {
        let target = restore_target(Some("ssh://me@box"), None, Some(&tunnel())).unwrap();
        assert_eq!(target.profile, "ssh://me@box", "limits, state and prompts stay the profile's");
        assert_eq!(target.endpoint, "ws://127.0.0.1:41234");
        assert_eq!(target.password.as_deref(), Some("tunnel-token"), "never a vault lookup for the tunnel");
    }

    #[test]
    fn an_ssh_server_without_a_tunnel_fails_before_signing_in() {
        let error = restore_target(Some("ssh://me@box"), Some("stale"), None).err().unwrap();
        assert_eq!(error.to_string(), "SSH connection closed");
        let odd = SshSignIn { endpoint: "ssh://me@box".into(), token: "t".into() };
        assert!(restore_target(Some("ssh://me@box"), None, Some(&odd)).is_err());
    }

    #[test]
    fn a_network_server_restores_at_its_own_address() {
        let saved = restore_target(Some("wss://studio:7183"), Some("pw"), None).unwrap();
        assert_eq!((saved.endpoint.as_str(), saved.password.as_deref()), ("wss://studio:7183", Some("pw")));
        // No kept password reads the vault; a stray tunnel sign-in is ignored.
        let vault = restore_target(Some("ws://lab:7183"), None, Some(&tunnel())).unwrap();
        assert_eq!((vault.endpoint.as_str(), vault.password), ("ws://lab:7183", None));
    }

    #[test]
    fn a_window_without_a_server_address_cannot_restore() {
        assert!(restore_target(None, Some("pw"), Some(&tunnel())).is_err());
        assert!(restore_target(Some(""), Some("pw"), None).is_err());
    }

    #[test]
    fn an_ssh_window_redials_through_its_live_tunnel_and_stops_when_closed() {
        let target = redial_target(Some("ssh://me@box"), None, Some(&tunnel())).unwrap();
        assert_eq!(target.profile, "ssh://me@box");
        assert_eq!(target.endpoint, "ws://127.0.0.1:41234");
        assert_eq!(target.password, "tunnel-token");
        assert!(target.ssh);

        assert!(redial_target(Some("ssh://me@box"), Some("stale"), None).is_none());
        assert!(
            redial_target(
                Some("ssh://me@box"),
                None,
                Some(&SshSignIn { endpoint: "ws://127.0.0.1:41234".into(), token: String::new() }),
            )
            .is_none()
        );
        assert!(
            redial_target(
                Some("ssh://me@box"),
                None,
                Some(&SshSignIn { endpoint: "ssh://me@box".into(), token: "t".into() }),
            )
            .is_none()
        );

        let network = redial_target(Some("wss://studio:7183"), Some("pw"), None).unwrap();
        assert_eq!((network.profile.as_str(), network.endpoint.as_str(), network.password.as_str(), network.ssh), ("wss://studio:7183", "wss://studio:7183", "pw", false));
        assert!(redial_target(Some("wss://studio:7183"), None, Some(&tunnel())).is_none());

        assert!(redial_still_active(true, true, true));
        assert!(!redial_still_active(true, true, false), "closed SSH tunnel aborts in-flight redial");
        assert!(!redial_still_active(false, true, true));
        assert!(redial_still_active(true, false, false));
        assert!(!redial_still_active(false, false, false));
    }
}

/// DesktopServers._connect_ssh: one SSH server signing in through its tunnel.
struct Ssh {
    profile: SavedConnection,
    tunnel: SshTunnel,
    in_new_window: bool,
    /// OpenSSH's open prompt, verbatim; empty when none.
    prompt: String,
    answer: TextBox,
    /// The answer's eye is open.
    revealed: bool,
    scroll: Rc<Cell<f32>>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
}

/// SshConnectionLog: hidden until a line arrives, folded until opened.
#[derive(Default)]
struct SshLog {
    drag_at: Option<Point<Pixels>>,
    text: String,
    open: bool,
    scroll: crate::elastic::ElasticList,
    selectable: crate::selectable::Selectable,
    focused: bool,
    menu: Option<Point<Pixels>>,
}

pub(super) struct Chooser {
    lists: crate::elastic::Lists,
    owner: WeakEntity<Desktop>,
    parent: AnyWindowHandle,
    focus: FocusHandle,
    entries: Vec<SavedConnection>,
    /// Which entries are saved; an unsaved current connection cannot be removed.
    saved: Vec<String>,
    error: Option<String>,
    attempts: BTreeMap<String, (Attempt, Status)>,
    sign_ins: BTreeMap<String, std::rc::Rc<()>>,
    /// Connect all's servers still signing in.
    batch: std::collections::BTreeSet<String>,
    /// The window already shows one of them, or did when it started: the
    /// others connect behind it.
    batch_shown: bool,
    session_actions: BTreeMap<String, crate::sessions_panel::PendingAction>,
    /// DesktopServers._attempted_passwords.
    passwords: BTreeMap<String, ServerPassword>,
    menu: Option<usize>,
    card_focus: Option<(String, bool)>,
    card_followed: Rc<Cell<Option<(usize, Pixels)>>>,
    menu_focus: Option<&'static str>,
    more: Vec<Rc<Cell<Bounds<Pixels>>>>,
    editor: Option<Editor>,
    removing: Option<SavedConnection>,
    remove_selected: bool,
    codes: std::collections::VecDeque<Code>,
    /// Each card's last drawn bounds, for lifting it.
    cards: Vec<Rc<Cell<Bounds<Pixels>>>>,
    rows: ScrollHandle,
    reorder: Option<Reorder>,
    /// Fingers down (ServerReorder.touches).
    touches: std::collections::BTreeSet<u64>,
    /// Neighbours still gliding to their new place, by URL.
    glide: BTreeMap<String, f32>,
    tick: std::time::Instant,
    /// SSH sign-ins under way, by profile URL.
    ssh: BTreeMap<String, Ssh>,
    ssh_logs: BTreeMap<String, SshLog>,
    /// The SSH prompt whose answer field has the keyboard.
    ssh_focus: Option<String>,
    /// The SSH answer and list height last scrolled into view ([`reveal_focus`]).
    ssh_followed: Rc<Cell<Option<(usize, Pixels)>>>,
    ssh_polling: bool,
    /// The starting connections the Sessions panels last saw ([`server_progress`]).
    progress_seen: Vec<(String, Status)>,
    /// Last focused IME target, so switching fields clears stale composition.
    typed: Option<Typing>,
    worlds: Option<worlds::Worlds>,
    /// The phone and tablet home screen: no window of its own to return to.
    #[cfg(any(target_os = "ios", target_os = "android"))]
    home: Option<home::Home>,
}

/// A sign-in can replace the owner while its chooser still has another
/// challenge. Move that chooser to the new root before the old root retires.
pub(super) fn swap_for_connection(
    window: WindowHandle<Desktop>,
    connection: Connection,
    settings: graffitty_client_config::config::Resolved,
    cx: &mut App,
) -> Result<WindowHandle<Desktop>> {
    let chooser = window.update(cx, |ui, _, cx| {
        ui.servers.take_if(|handle| handle.try_read(cx).is_none_or(|list|
            list.editor.is_some() || !list.codes.is_empty() || !list.sign_ins.is_empty() || !list.ssh.is_empty()))
    })?;
    let result = swap_desktop(window, connection, settings, cx);
    if let Some(chooser) = chooser {
        let owner = window.update(cx, |ui, _, cx| {
            ui.servers = Some(chooser);
            cx.weak_entity()
        })?;
        cx.defer(move |cx| {
            let _ = chooser.update(cx, |ui, _, _| ui.owner = owner);
        });
    }
    result
}

impl Desktop {
    /// Which saved server this new desktop shows, and how to sign in again.
    fn signed_in(&mut self, profile: &SavedConnection, password: String, tunnel: Option<SshTunnel>, cx: &mut Context<Self>) {
        self.remote_url = Some(profile.url.clone());
        if let Some(tunnel) = tunnel {
            self.ssh_sign_in = tunnel.endpoint().map(|endpoint| SshSignIn {
                endpoint: endpoint.to_owned(),
                token: password,
            });
            self.keep_ssh_tunnel(tunnel, cx);
        } else {
            self.remote_password = Some(password);
        }
    }

    #[cfg(any(target_os = "ios", target_os = "android"))]
    pub(super) fn install_worlds(&mut self, cx: &mut Context<Self>) {
        if let Some(window) = home::home_window(cx)
            && window.update(cx, |chooser, _, cx| chooser.open_worlds(cx)).is_ok()
        {
            home::leave(self, cx);
        }
    }

    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    pub(super) fn install_worlds(&mut self, cx: &mut Context<Self>) {
        for handle in cx.windows().into_iter().filter_map(|w| w.downcast::<Chooser>()) {
            if handle.read(cx).is_ok_and(|chooser| chooser.worlds.is_some()) {
                let _ = handle.update(cx, |_, window, _| window.activate_window());
                return;
            }
        }
        if let Err(error) = self.open_chooser(true, cx) {
            eprintln!("Could not open world installer: {error}");
        }
    }

    pub(super) fn show_servers(&mut self, cx: &mut Context<Self>) -> Result<()> {
        // The phone's workspace slides back to its home screen.
        #[cfg(any(target_os = "ios", target_os = "android"))]
        if home::leave(self, cx) {
            return Ok(());
        }
        if let Some(handle) = self.servers
            && handle.update(cx, |_, window, _| window.activate_window()).is_ok()
        {
            return Ok(());
        }
        self.open_chooser(false, cx)
    }

    fn open_chooser(&mut self, worlds: bool, cx: &mut Context<Self>) -> Result<()> {
        let title = self.label(if worlds { "Install Worlds" } else { "Servers" });
        let owner = cx.weak_entity();
        let parent = self.host_window.into();
        let current = self.remote_url.clone().filter(|_| self.connection.client.is_remote());
        // At least 320 x 280.
        let bounds = Bounds::centered(None, size(px(if worlds { 640. } else { 840. }), px(620.)), cx);
        let handle = cx.open_window(
            WindowOptions {
                #[cfg(target_os = "linux")]
                app_id: Some(crate::DESKTOP_APP_ID.into()),
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(320.), px(280.))),
                titlebar: Some(TitlebarOptions { title: Some(title.into()), ..Default::default() }),
                ..Default::default()
            },
            move |window, cx| {
                cx.new(|cx| {
                    let focus = cx.focus_handle();
                    focus.focus(window, cx);
                    let lists = crate::elastic::Lists::default();
                    crate::dock::keep_dialog_size(window);
                    let mut chooser = Chooser {
                        owner,
                        parent,
                        focus,
                        entries: Vec::new(),
                        saved: Vec::new(),
                        error: None,
                        attempts: BTreeMap::new(),
                        sign_ins: BTreeMap::new(),
                        batch: Default::default(),
                        batch_shown: false,
                        session_actions: BTreeMap::new(),
                        passwords: BTreeMap::new(),
                        menu: None,
                        card_focus: None, card_followed: Default::default(), menu_focus: None,
                        more: Vec::new(),
                        editor: None,
                        removing: None,
                        remove_selected: false,
                        codes: Default::default(),
                        cards: Vec::new(),
                        rows: {
                            let list = lists.get("server-rows", false);
                            list.set_pull_unscrollable(false);
                            list.handle().clone()
                        },
                        lists,
                        reorder: None,
                        touches: Default::default(),
                        glide: BTreeMap::new(),
                        tick: std::time::Instant::now(),
                        ssh: BTreeMap::new(),
                        ssh_logs: BTreeMap::new(),
                        ssh_focus: None,
                        ssh_followed: Default::default(),
                        ssh_polling: false,
                        progress_seen: Vec::new(),
                        typed: None,
                        worlds: None,
                        #[cfg(any(target_os = "ios", target_os = "android"))]
                        home: None,
                    };
                    if worlds {
                        chooser.open_worlds(cx);
                    } else {
                        chooser.reload(current);
                        chooser.hydrate_ssh_history(cx);
                    }
                    chooser
                })
            },
        )?;
        if !worlds {
            self.servers = Some(handle);
        }
        Ok(())
    }

    /// ClientAuthentication.bind: an authenticated server's hostname,
    /// platform and username are saved with its profile.
    pub(super) fn learn_server_identity(&self, ready: &Value, cx: &mut Context<Self>) {
        let Some(url) = self.remote_url.as_deref().filter(|_| self.connection.client.is_remote()) else { return };
        let Ok(path) = connections_path() else { return };
        let [hostname, platform, username] = ["hostname", "platform", "username"]
            .map(|key| ready[key].as_str().unwrap_or_default().trim());
        if let Err(error) = transport::update_server_identity(&path, url, hostname, platform, username) {
            eprintln!("Could not save server details: {error}");
        }
        // An open list has read the profile already: its card would keep the icon of an unknown computer.
        let (url, [hostname, platform, username]) = (url.to_owned(), [hostname, platform, username].map(str::to_owned));
        cx.defer(move |cx| {
            for list in cx.windows().into_iter().filter_map(|window| window.downcast::<Chooser>()) {
                let _ = list.update(cx, |list, _, cx| {
                    if let Some(entry) = list.entries.iter_mut().find(|entry| entry.url == url) {
                        entry.hostname.clone_from(&hostname);
                        entry.platform.clone_from(&platform);
                        entry.username.clone_from(&username);
                        cx.notify();
                    }
                });
            }
        });
    }

    /// Lets `gft -t <alias>/…` reach this server through the app while it is
    /// connected. Every new connection publishes again.
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    pub(super) fn publish_alias(&mut self) {
        let Some(url) = self.remote_url.clone().filter(|_| self.connection.client.is_remote()) else { return };
        let published = connections_path()
            .and_then(|path| transport::load_connections(&path))
            .and_then(|saved| {
                let alias = saved.into_iter().find(|entry| entry.url == url).map(|entry| entry.alias).unwrap_or_default();
                self.connection.client.publish_controller(&alias, &alias_identity(&url))
            });
        if let Err(error) = published {
            eprintln!("Could not publish the server alias: {error:#}");
        }
    }

    /// ClientAuthentication.bind for an SSH server: the session it shows
    /// (on sign-in and every switch) is the one it reopens next time.
    pub(super) fn remember_ssh_session(&self) {
        let Some(url) = self.remote_url.as_deref().filter(|url| url.starts_with("ssh://")) else { return };
        if self.workspace.is_empty() {
            return;
        }
        let saved = connections_path().and_then(|path| transport::update_saved_session(&path, url, &self.workspace));
        if let Err(error) = saved {
            eprintln!("Could not save the last session for {url}: {error:#}");
        }
    }

    pub(super) fn open_remote_sibling(&mut self, display: DisplayId, plan: placement::RemoteWindow, cx: &mut Context<Self>) -> Result<()> {
        let url = self.remote_url.clone().ok_or_else(|| anyhow::anyhow!("Missing remote server address"))?;
        anyhow::ensure!(!self.workspace.is_empty(), "Waiting for the current remote session");
        let action = crate::sessions_panel::PendingAction::OpenOnDisplay { session: self.workspace.clone(), display, source: cx.weak_entity(), generation: self.connection_generation, plan };
        if url.starts_with("ssh://") {
            return self.connect_ssh_server(url, Some(action), cx);
        }
        let profile = crate::sessions_panel::saved_servers().into_iter().find(|entry| entry.url == url)
            .unwrap_or_else(|| unsaved_profile(url.clone()));
        let Some(password) = self.remote_password.clone() else {
            return self.prompt_session_password(profile, Some(action), cx);
        };
        let generation = self.connection_generation;
        let session = self.workspace.clone();
        let stream = profile.chromium_stream;
        let task = cx.background_spawn(async move {
            let auth = sign_in_streaming(&url, &password, stream)?;
            anyhow::Ok((auth, password))
        });
        cx.spawn(async move |source, cx| {
            let result = task.await;
            cx.update(|cx| {
                let Some(source) = source.upgrade() else { return };
                let ui = source.read(cx);
                if ui.connection_generation != generation || ui.workspace != session || action.display(cx).is_err() { return; }
                let result = match result {
                    Ok((Authentication::Connected(transport), password)) => {
                        let settings = ui.window_settings();
                        open_verified_server(None, settings, &profile, password, transport, None, Some(action), cx).map(|_| ())
                    }
                    // This window's password may have been typed and never saved.
                    Ok((Authentication::CodeRequired(code), password)) => source.update(cx, |ui, cx| {
                        ui.prompt_session_code(profile, password, false, code, Some(action), cx)
                    }),
                    Err(error) => Err(error),
                };
                if let Err(error) = result { source.update(cx, |ui, cx| ui.result(Err(error), cx)); }
            });
        }).detach();
        Ok(())
    }

    /// Keep the requested session attached to this password form. Dismissing
    /// the form or submitting a different address discards the request.
    pub(super) fn prompt_session_password(
        &mut self, profile: SavedConnection, action: Option<crate::sessions_panel::PendingAction>,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.show_servers(cx)?;
        #[cfg(any(target_os = "ios", target_os = "android"))]
        let list = home::home_window(cx).or(self.servers);
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        let list = self.servers;
        if let Some(list) = list {
            cx.defer(move |cx| {
                let _ = list.update(cx, |chooser, _, cx| {
                    chooser.edit_for_session(profile, action, cx);
                });
            });
        }
        Ok(())
    }

    /// DesktopServers.connect_server for an SSH server: start the tunnel in the
    /// background without opening the Servers window; only reveal Servers if
    /// the server is unknown, OpenSSH prompts, 2FA/password is required, or
    /// the attempt fails.
    pub(super) fn connect_ssh_server(
        &mut self,
        url: String,
        mut pending: Option<crate::sessions_panel::PendingAction>,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        for handle in cx.windows().into_iter().filter_map(|w| w.downcast::<Chooser>()) {
            let state = handle
                .read(cx)
                .ok()
                .filter(|chooser| is_servers_chooser(chooser.worlds.is_some(), chooser.is_home()))
                .map(|chooser| {
                    chooser_ssh_state(
                        chooser.ssh.contains_key(&url),
                        chooser.sign_ins.contains_key(&url),
                        chooser.codes.iter().any(|code| code.profile.url == url),
                        chooser.attempts.get(&url).map(|(attempt, _)| *attempt),
                    )
                });
            match state {
                Some(ChooserSshState::Tunnel) => {
                    let _ = handle.update(cx, |chooser, window, cx| {
                        if let Some(ssh) = chooser.ssh.get_mut(&url) {
                            if let Some(action) = pending.take() {
                                chooser.session_actions.insert(url.clone(), action);
                            }
                            if !ssh.prompt.is_empty() {
                                chooser.card_focus = None;
                                chooser.ssh_focus = Some(url.clone());
                                window.activate_window();
                            }
                            cx.notify();
                        }
                    });
                    return Ok(());
                }
                Some(ChooserSshState::Verifying) => {
                    let _ = handle.update(cx, |chooser, window, cx| {
                        let is_redial = chooser.codes.iter().any(|code| code.profile.url == url && code.redial.is_some());
                        if !is_redial && let Some(action) = pending.take() {
                            chooser.session_actions.insert(url.clone(), action);
                        }
                        window.activate_window();
                        cx.notify();
                    });
                    return Ok(());
                }
                Some(ChooserSshState::SigningIn) => {
                    let _ = handle.update(cx, |chooser, _, cx| {
                        if let Some(action) = pending.take() {
                            chooser.session_actions.insert(url.clone(), action);
                        }
                        cx.notify();
                    });
                    return Ok(());
                }
                Some(ChooserSshState::Idle) | None => {}
            }
        }
        let saved = connections_path()
            .and_then(|path| transport::load_connections(&path))
            .unwrap_or_default();
        let profile = saved
            .into_iter()
            .find(|entry| entry.url == url)
            .or_else(|| (self.remote_url.as_deref() == Some(url.as_str())).then(|| unsaved_profile(url.clone())));
        let Some(profile) = profile else {
            return self.show_servers(cx);
        };
        let Some(generation) = cx.default_global::<BackgroundSsh>().start(&url, pending) else {
            return Ok(());
        };
        let started = crate::cli_binary().and_then(|cli| Ok(SshTunnel::start(&cli, &profile)?));
        let mut tunnel = match started {
            Ok(tunnel) => tunnel,
            Err(error) => {
                let _ = cx.default_global::<BackgroundSsh>().take_matching(&url, generation);
                record_ssh_log(&url, &error.to_string(), cx);
                let message = self.label("SSH connection failed.");
                record_ssh_failed(&url, &message, cx);
                let id = cx.default_global::<notifications::History>().post("Servers", message);
                self.deliver_notice(id, cx);
                cx.notify();
                return self.show_servers(cx);
            }
        };
        cx.default_global::<SshHistory>().status.remove(&url);
        let settings = self.window_settings();
        cx.refresh_windows();
        cx.spawn(async move |source, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(50)).await;
                let events = tunnel.poll();
                let action = cx.update(|cx| {
                    if !cx.try_global::<BackgroundSsh>().is_some_and(|bg| bg.is_current(&url, generation)) {
                        return BackgroundSshAction::Ended(Some(-2));
                    }
                    let locale = graffitty_client_core::localization::effective(None, &cx.global::<language::Preference>().0);
                    let batch = reduce_background_ssh_events(events, |s| {
                        graffitty_client_core::localization::text(locale, s).into_owned()
                    });
                    for line in batch.logs {
                        record_ssh_log(&url, &line, cx);
                    }
                    if let Some(status) = batch.status {
                        cx.default_global::<BackgroundSsh>().set_status(&url, generation, status.into());
                        cx.refresh_windows();
                    }
                    batch.action
                });
                match action {
                    BackgroundSshAction::Continue => {}
                    BackgroundSshAction::Prompt(prompt) => {
                        cx.update(|cx| {
                            let Some(pending) = cx.default_global::<BackgroundSsh>().take_matching(&url, generation) else {
                                return;
                            };
                            cx.refresh_windows();
                            if let Some(chooser) = ensure_servers_window(&source, cx) {
                                let _ = chooser.update(cx, |ui, window, cx| {
                                    window.activate_window();
                                    ui.adopt_ssh_prompt(profile, tunnel, prompt, pending, window, cx);
                                });
                            }
                        });
                        return;
                    }
                    BackgroundSshAction::Ended(code) => {
                        cx.update(|cx| {
                            if cx.default_global::<BackgroundSsh>().take_matching(&url, generation).is_none() {
                                return;
                            }
                            let key = if code == Some(-2) { "SSH connection canceled." } else { "SSH connection failed." };
                            let locale = graffitty_client_core::localization::effective(None, &cx.global::<language::Preference>().0);
                            let message = graffitty_client_core::localization::text(locale, key).into_owned();
                            if code == Some(-2) {
                                record_ssh_log(&url, &message, cx);
                                cx.default_global::<SshHistory>().status.insert(url.clone(), key.into());
                            } else {
                                record_ssh_failed(&url, &message, cx);
                                notify_ssh_failure(&source, message, true, cx);
                            }
                            cx.refresh_windows();
                        });
                        return;
                    }
                    BackgroundSshAction::Ready(ready) => {
                        let endpoint = ready["url"].as_str().unwrap_or_default().to_owned();
                        if ssh_tunnel::profile_url(&ready).as_deref() != Some(url.as_str()) || endpoint.is_empty() {
                            cx.update(|cx| {
                                if cx.default_global::<BackgroundSsh>().take_matching(&url, generation).is_none() {
                                    return;
                                }
                                let locale = graffitty_client_core::localization::effective(None, &cx.global::<language::Preference>().0);
                                let message = graffitty_client_core::localization::text(locale, "SSH connection failed.").into_owned();
                                record_ssh_failed(&url, &message, cx);
                                notify_ssh_failure(&source, message, true, cx);
                                cx.refresh_windows();
                            });
                            return;
                        }
                        cx.update(|cx| {
                            cx.default_global::<BackgroundSsh>().set_status(&url, generation, "Signing in…".into());
                            cx.refresh_windows();
                        });
                        let token = ready["token"].as_str().filter(|t| !t.is_empty()).map(str::to_owned);
                        let remember = profile.remember;
                        let stream = profile.chromium_stream;
                        let profile_url = url.clone();
                        let signed = cx
                            .background_spawn(async move {
                                let token = match token {
                                    Some(token) => token,
                                    None if remember => crate::vault::load_ssh_password(&profile_url)?.unwrap_or_default(),
                                    None => String::new(),
                                };
                                if token.is_empty() {
                                    return Ok((token, None));
                                }
                                let auth = sign_in_streaming(&endpoint, &token, stream).inspect_err(|error| {
                                    if transport::rejected_login(error) { crate::vault::invalidate(&profile_url); }
                                })?;
                                anyhow::Ok((token, Some(auth)))
                            })
                            .await;
                        cx.update(|cx| {
                            let Some(pending) = cx.default_global::<BackgroundSsh>().take_matching(&url, generation) else {
                                return;
                            };
                            cx.refresh_windows();
                            match signed {
                                Ok((token, Some(Authentication::Connected(transport)))) => {
                                    let Some(owner) = source.upgrade() else { return };
                                    if let Err(error) = open_verified_server(
                                        owner.read(cx).session_target(),
                                        settings,
                                        &profile,
                                        token,
                                        transport,
                                        Some(tunnel),
                                        pending,
                                        cx,
                                    ) {
                                        eprintln!("Could not open SSH workspace {url}: {error:#}");
                                        let message = error.to_string();
                                        record_ssh_failed(&url, &message, cx);
                                        notify_ssh_failure(&source, message, true, cx);
                                    }
                                    cx.refresh_windows();
                                }
                                Ok((token, Some(Authentication::CodeRequired(code)))) => {
                                    if let Some(chooser) = ensure_servers_window(&source, cx) {
                                        let _ = chooser.update(cx, |ui, window, cx| {
                                            window.activate_window();
                                            ui.ask_ssh_code(profile, token, code, tunnel, pending, cx);
                                        });
                                    }
                                }
                                Ok((_, None)) => {
                                    drop(tunnel);
                                    if let Some(chooser) = ensure_servers_window(&source, cx) {
                                        let _ = chooser.update(cx, |ui, window, cx| {
                                            window.activate_window();
                                            ui.edit_for_session(profile, pending, cx);
                                        });
                                    }
                                }
                                Err(error) => {
                                    drop(tunnel);
                                    eprintln!("Could not sign in to {url}: {error:#}");
                                    let message = error.to_string();
                                    record_ssh_failed(&url, &message, cx);
                                    notify_ssh_failure(&source, message, true, cx);
                                }
                            }
                        });
                        return;
                    }
                }
            }
        })
        .detach();
        Ok(())
    }

    pub(super) fn verify_pending_link(
        &mut self,
        url: String,
        pending: PendingCode,
        reply: async_channel::Sender<transport::ClientTransport>,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.verify_link(url, pending, CodeContinuation::PendingLink { reply, cancel: None }, cx)
    }

    /// [`Self::verify_pending_link`] for a checkpoint restore: the dialog's
    /// Cancel also sends on `cancel`. Only that is the user's cancellation.
    pub(super) fn verify_restore_link(
        &mut self,
        url: String,
        pending: PendingCode,
        reply: async_channel::Sender<transport::ClientTransport>,
        cancel: async_channel::Sender<()>,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.verify_link(url, pending, CodeContinuation::PendingLink { reply, cancel: Some(cancel) }, cx)
    }

    fn verify_link(&mut self, url: String, pending: PendingCode, continuation: CodeContinuation, cx: &mut Context<Self>) -> Result<()> {
        self.show_servers(cx)?;
        #[cfg(any(target_os = "ios", target_os = "android"))]
        let list = home::home_window(cx).or(self.servers);
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        let list = self.servers;
        if let Some(list) = list {
            cx.defer(move |cx| {
                let _ = list.update(cx, |chooser, window, cx| {
                    window.activate_window();
                    chooser.ask_code_with_continuation(
                        unsaved_profile(url), String::new(), pending, continuation, cx,
                    );
                });
            });
        }
        Ok(())
    }

    /// Opens the Servers window's Telegram 2FA dialog for a Sessions-panel
    /// `ConnectServer` / `SelectSession` / `NewSession` sign-in and finishes
    /// opening the remote window once verified. `password` is the remembered
    /// one the panel just read from the vault, so it is not written again.
    pub(crate) fn prompt_session_code_required(
        &mut self,
        profile: SavedConnection,
        password: String,
        pending: PendingCode,
        action: Option<crate::sessions_panel::PendingAction>,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.prompt_session_code(profile, password, true, pending, action, cx)
    }

    fn prompt_session_code(
        &mut self,
        profile: SavedConnection,
        password: String,
        from_vault: bool,
        pending: PendingCode,
        action: Option<crate::sessions_panel::PendingAction>,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.show_servers(cx)?;
        #[cfg(any(target_os = "ios", target_os = "android"))]
        let list = home::home_window(cx).or(self.servers);
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        let list = self.servers;
        let Some(list) = list else { return Ok(()) };
        let settings = self.settings.clone();
        let continuation = CodeContinuation::SessionPanel {
            profile: profile.clone(),
            action,
            settings,
            from_vault,
        };
        cx.defer(move |cx| {
            let _ = list.update(cx, |chooser, window, cx| {
                window.activate_window();
                chooser.ask_code_with_continuation(profile, password, pending, continuation, cx);
            });
        });
        Ok(())
    }

    /// RemoteClient.ssh_tunnel: the window keeps its server's tunnel, mirrors
    /// its post-connect diagnostics into the Servers SSH log, and disconnects
    /// cleanly when the tunnel closes under it (DesktopServers._connect_ssh).
    fn keep_ssh_tunnel(&mut self, tunnel: SshTunnel, cx: &mut Context<Self>) {
        self.ssh_tunnel = Some(tunnel);
        let url = self.remote_url.clone().unwrap_or_default();
        if !url.is_empty() {
            let connected = self.label("Connected");
            record_ssh_log(&url, &connected, cx);
            cx.default_global::<SshHistory>().status.remove(&url);
        }
        cx.spawn(async move |ui, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
                let Ok(open) = ui.update(cx, |ui, cx| {
                    let Some(tunnel) = ui.ssh_tunnel.as_mut() else { return false };
                    let url = ui.remote_url.clone().unwrap_or_default();
                    for event in tunnel.poll() {
                        match event {
                            ssh_tunnel::Event::Diagnostic(line) => {
                                eprintln!("ssh: {}", ssh_tunnel::log_line(&line));
                                if !url.is_empty() {
                                    record_ssh_log(&url, &line, cx);
                                }
                            }
                            ssh_tunnel::Event::Ended(_) => {
                                ui.ssh_tunnel = None;
                                // Its endpoint is gone; the token must not outlive it.
                                ui.ssh_sign_in = None;
                                // Match DesktopServers._connect_ssh: drop the dead
                                // transport, mark server_lost, record SSH failure
                                // status and log, and refresh Servers cards.
                                ui.discard_connection_requests(cx);
                                ui.fail_uploads_for_workspace(cx);
                                ui.osc_clipboard.clear();
                                ui.close_request = None;
                                ui.lose_dictation_connection();
                                ui.sessions = json!([]);
                                ui.messages.lose_server(None);
                                ui.storage_disconnected(cx);
                                ui.toasts.clear_disconnect();
                                ui.reconnecting = false;
                                ui.resume_reconnect.set(true);
                                ui.set_remote_status(Some("SSH connection failed.".into()), cx);
                                let message = ui.label("SSH connection failed.");
                                if !url.is_empty() {
                                    record_ssh_failed(&url, &message, cx);
                                }
                                let id = cx.default_global::<notifications::History>().post("Servers", message);
                                ui.deliver_notice(id, cx);
                                cx.notify();
                                return false;
                            }
                            _ => {}
                        }
                    }
                    true
                }) else { return };
                if !open {
                    return;
                }
            }
        })
        .detach();
    }
}

impl Chooser {
    /// DesktopServers._refresh_list: saved servers, plus the unsaved
    /// connection this window's owner holds.
    fn reload(&mut self, current: Option<String>) {
        let loaded = connections_path().and_then(|path| transport::load_connections(&path));
        self.error = loaded.as_ref().err().map(ToString::to_string);
        let loaded = loaded.unwrap_or_default();
        self.saved = loaded.iter().map(|e| e.url.clone()).collect();
        self.entries = merge_saved_entries(loaded, current);
        self.more = self.entries.iter().map(|_| Rc::default()).collect();
        self.cards = self.entries.iter().map(|_| Rc::default()).collect();
        self.menu = None;
        // A rebuilt list leaves nothing floating behind.
        self.reorder = None;
        self.touches.clear();
    }

    /// Restores persisted SSH logs and post-connect failure status into a newly
    /// opened Servers window so logs remain visible across close/reopen.
    fn hydrate_ssh_history(&mut self, cx: &App) {
        let Some(history) = cx.try_global::<SshHistory>() else { return };
        for (url, text) in &history.logs {
            if !text.is_empty() {
                let log = self.ssh_logs.entry(url.clone()).or_default();
                log.text = text.clone();
            }
        }
        for (url, status) in &history.status {
            if !Self::is_connected(url, cx) && !self.attempts.contains_key(url) {
                self.attempts.insert(url.clone(), (Attempt::Error, status.clone()));
            }
        }
    }

    fn ask_code_with_continuation(
        &mut self,
        profile: SavedConnection,
        password: String,
        pending: PendingCode,
        continuation: CodeContinuation,
        cx: &mut Context<Self>,
    ) {
        let url = profile.url.clone();
        self.editor = None;
        self.menu = None;
        self.close_ssh_log_menus();
        self.attempts.insert(url, (Attempt::Verification, "Enter the Telegram code".into()));
        self.codes.push_back(Code {
            continuation: Some(continuation),
            profile,
            in_new_window: false,
            password,
            pending,
            field: TextBox::limited(CODE),
            scroll: Default::default(),
            bounds: Default::default(),
            tunnel: None,
            redial: None,
        });
        cx.notify();
    }

    fn close_ssh_log_menus(&mut self) -> bool {
        let mut closed = false;
        for log in self.ssh_logs.values_mut() {
            if log.menu.take().is_some() {
                closed = true;
            }
        }
        closed
    }

    fn ssh_log_menu_choice(&mut self, url: &str, copy: bool, text: &str, cx: &mut Context<Self>) {
        if copy {
            let copied = self
                .ssh_logs
                .get(url)
                .map_or_else(|| text.to_owned(), |log| log.selectable.copy_text(text));
            cx.write_to_clipboard(ClipboardItem::new_string(copied));
        } else if let Some(log) = self.ssh_logs.get_mut(url) {
            log.selectable.select_all(text);
        }
    }

    fn label(&self, text: &str, cx: &App) -> String {
        let locale = graffitty_client_core::localization::effective(None, &cx.global::<language::Preference>().0);
        graffitty_client_core::localization::text(locale, text).into_owned()
    }

    /// The window connected to `url`, if any.
    fn connected(url: &str, cx: &App) -> Option<WindowHandle<Desktop>> {
        cx.windows().into_iter().filter_map(|w| w.downcast::<Desktop>()).find(|handle| {
            workspace(*handle, cx).is_some_and(|d| d.remote_url.as_deref() == Some(url) && !d.messages.server_lost())
        })
    }

    /// Whether `url` is connected, in a window or behind one.
    fn is_connected(url: &str, cx: &App) -> bool {
        Self::connected(url, cx).is_some() || crate::background_servers::connected(url, cx)
    }

    fn current(&self, url: &str, cx: &App) -> bool {
        if self.is_home() {
            return Self::connected(url, cx).is_some();
        }
        self.parent.downcast::<Desktop>().and_then(|h| h.try_read(cx)).is_some_and(|d| d.remote_url.as_deref() == Some(url))
    }

    /// DesktopServers._refresh_status's per-card state and status text.
    fn state(&self, entry: &SavedConnection, cx: &App) -> (&'static str, String) {
        if Self::is_connected(&entry.url, cx) {
            // RemoteConnection's state while its fonts load (ServerFonts._report).
            let fonts = crate::server_fonts::progress(&entry.url, cx).status();
            return ("connected", fonts.map_or_else(|| self.label("Connected", cx), |status| self.status_text(&status, cx)));
        }
        if let Some(status) = cx.try_global::<BackgroundSsh>().and_then(|bg| bg.status(&entry.url)) {
            return ("connecting", self.status_text(status, cx));
        }
        let attempt = self.attempts.get(&entry.url);
        let starting = attempt.is_some_and(|(a, _)| matches!(a, Attempt::Connecting | Attempt::Authenticating | Attempt::Verification | Attempt::Password));
        // A background retry leaves the offline card available for Retry now.
        if !starting && let Some((redialing, status)) = self.lost(&entry.url, cx) {
            return (lost_state(redialing, self.is_home(), &status), self.status_text(&status, cx));
        }
        match attempt {
            Some((attempt, message)) => (
                match attempt {
                    Attempt::Connecting => "connecting",
                    Attempt::Authenticating => "authenticating",
                    Attempt::Verification | Attempt::VerificationFailed => "verification",
                    Attempt::Error => "error",
                    Attempt::Password => "password",
                    Attempt::Disconnected => "disconnected",
                },
                self.status_text(message, cx),
            ),
            None => ("disconnected", self.label("Ready to connect", cx)),
        }
    }

    fn close(window: &mut Window) {
        window.remove_window();
    }

    fn record_owner_close_key(&self, key: &str, cx: &mut Context<Self>) {
        if let Some(owner) = self.owner.upgrade() {
            owner.update(cx, |ui, _| {
                crate::palette::track_palette_close_key(&mut ui.held, key, false);
            });
        }
    }

    /// The phone and tablet home screen's settings for the servers it opens.
    fn home_settings(&self, cx: &App) -> Option<graffitty_client_config::config::Resolved> {
        #[cfg(any(target_os = "ios", target_os = "android"))]
        return self.home.as_ref().map(|home| {
            let fresh = crate::commands::configuration().map(|(resolved, _, _)| resolved);
            let live_language = cx
                .try_global::<crate::language::Preference>()
                .map(|pref| pref.0.as_str());
            resolve_home_settings(&home.settings, fresh, live_language)
        });
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        {
            let _ = cx;
            None
        }
    }

    /// Whether the phone started `url`'s sign-in for the user (launch,
    /// Connect all); asked once per attempt.
    fn take_automatic(&mut self, url: &str) -> bool {
        #[cfg(any(target_os = "ios", target_os = "android"))]
        return self.home.as_mut().is_some_and(|home| home.take_automatic(url));
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        {
            let _ = url;
            false
        }
    }

    /// The phone and tablet home screen stays under the servers it opens.
    fn is_home(&self) -> bool {
        #[cfg(any(target_os = "ios", target_os = "android"))]
        return self.home.is_some();
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        false
    }

    fn can_close_after_connect(&self) -> bool {
        !self.is_home() && self.editor.is_none() && self.codes.is_empty() && self.sign_ins.is_empty() && self.ssh.is_empty()
    }

    /// DesktopServers._open: raise a connected server's window, else connect
    /// with the remembered or last tried password, else ask for one. An
    /// open while no sign-in is busy starts the automatic retries over (UI-12).
    fn open(&mut self, index: usize, in_new_window: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(url) = self.entries.get(index).map(|e| e.url.clone())
            && !self.attempts.get(&url).is_some_and(|(a, _)| a.pending())
        {
            cx.default_global::<SignInRetries>().0.remove(&url);
            // Chosen by itself, it takes the window.
            self.batch.remove(&url);
        }
        self.dial(index, in_new_window, window, cx);
    }

    /// [`Self::open`] without restarting the retries: the retry's own dial.
    fn dial(&mut self, index: usize, in_new_window: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(profile) = self.entries.get(index).cloned() else { return };
        self.menu = None;
        if self.attempts.get(&profile.url).is_some_and(|(a, _)| a.pending())
            || cx.try_global::<BackgroundSsh>().is_some_and(|bg| bg.contains(&profile.url))
        {
            return;
        }
        self.session_actions.remove(&profile.url);
        if let Some(handle) = Self::connected(&profile.url, cx).filter(|_| !in_new_window) {
            // RemoteManager._activate: on phones a connected card stays put;
            // only Touch to start opens the server.
            if self.is_home() {
                return;
            }
            let _ = handle.update(cx, |desktop, window, cx| {
                window.activate_window();
                if desktop.start_empty_session() {
                    cx.notify();
                }
            });
            Self::close(window);
            return;
        }
        if !in_new_window && let Some(desktop) = crate::background_servers::find(&profile.url, cx) {
            // A server behind a window comes back to it; a lost one dials now.
            cx.defer(move |cx| crate::background_servers::present(desktop, |ui, _, _| {
                if ui.messages.server_lost() { ui.resume_reconnect.set(true); }
                Ok(())
            }, cx));
            Self::close(window);
            return;
        }
        // RemoteManager._activate: a rejected password ("Enter current
        // password") opens the editor instead of immediately resending the old
        // wrong password.
        if matches!(self.attempts.get(&profile.url), Some((Attempt::Password, _))) {
            self.edit(Some(profile), false, cx);
            return;
        }
        // An Offline card's Retry now: its redialing window dials at once.
        if !in_new_window {
            let redialing = cx.windows().into_iter().filter_map(|w| w.downcast::<Desktop>()).filter_map(|h| workspace(h, cx)).find(|d| {
                d.remote_url.as_deref() == Some(profile.url.as_str()) && d.messages.server_lost() && d.reconnecting
            });
            if let Some(desktop) = redialing {
                desktop.resume_reconnect.set(true);
                return;
            }
        }
        if profile.url.starts_with("ssh://") {
            self.start_ssh(profile, in_new_window, window, cx);
            return;
        }
        let password = self.passwords.get(&profile.url).map(|p| p.text.clone());
        let endpoint = profile.url.clone();
        self.connect(profile, endpoint, password, None, in_new_window, window, cx);
    }

    /// DesktopServers._connect_ssh: start the CLI's tunnel; its progress,
    /// prompts and log show on the card until it is ready.
    fn start_ssh(&mut self, profile: SavedConnection, in_new_window: bool, window: &mut Window, cx: &mut Context<Self>) {
        let url = profile.url.clone();
        if self.ssh.contains_key(&url) || cx.try_global::<BackgroundSsh>().is_some_and(|bg| bg.contains(&url)) {
            return;
        }
        let started = crate::cli_binary().and_then(|cli| Ok(SshTunnel::start(&cli, &profile)?));
        let tunnel = match started {
            Ok(tunnel) => tunnel,
            Err(error) => {
                self.ssh_log(&url, &error.to_string(), cx);
                self.ssh_ended(&url, Some(-1), cx);
                return;
            }
        };
        self.attempts.insert(url.clone(), (Attempt::Connecting, "Checking SSH connection…".into()));
        cx.default_global::<SshHistory>().status.remove(&url);
        self.ssh.insert(url, Ssh {
            profile,
            tunnel,
            in_new_window,
            prompt: String::new(),
            answer: TextBox::default(),
            revealed: false,
            scroll: Rc::default(),
            bounds: Rc::default(),
        });
        self.ensure_ssh_polling(window, cx);
        cx.notify();
    }

    fn ensure_ssh_polling(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ssh_polling {
            self.ssh_polling = true;
            cx.spawn_in(window, async move |this, cx| {
                loop {
                    cx.background_executor().timer(std::time::Duration::from_millis(50)).await;
                    let Ok(more) = this.update_in(cx, |ui, window, cx| ui.poll_ssh(window, cx)) else { return };
                    if !more {
                        return;
                    }
                }
            })
            .detach();
        }
    }

    /// Takes ownership of a background SSH tunnel once OpenSSH asks a prompt,
    /// preserving its connection log and focusing the answer field.
    fn adopt_ssh_prompt(
        &mut self,
        profile: SavedConnection,
        tunnel: SshTunnel,
        prompt: String,
        pending: Option<crate::sessions_panel::PendingAction>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let url = profile.url.clone();
        let current = self.parent.downcast::<Desktop>().and_then(|h| h.try_read(cx)).and_then(|d| d.remote_url.clone());
        self.reload(current);
        self.hydrate_ssh_history(cx);
        if !self.entries.iter().any(|e| e.url == url) {
            self.entries.push(profile.clone());
            self.more.push(Rc::default());
            self.cards.push(Rc::default());
        }
        if let Some(action) = pending {
            self.session_actions.insert(url.clone(), action);
        }
        self.ssh.insert(url.clone(), Ssh {
            profile,
            tunnel,
            in_new_window: cfg!(any(target_os = "ios", target_os = "android")),
            prompt: String::new(),
            answer: TextBox::default(),
            revealed: false,
            scroll: Rc::default(),
            bounds: Rc::default(),
        });
        self.ssh_prompt(&url, prompt, cx);
        self.ensure_ssh_polling(window, cx);
    }

    /// Shows the Telegram 2FA dialog for a background SSH launch while keeping
    /// its open tunnel alive until verification finishes.
    fn ask_ssh_code(
        &mut self,
        profile: SavedConnection,
        password: String,
        pending_code: PendingCode,
        tunnel: SshTunnel,
        pending_action: Option<crate::sessions_panel::PendingAction>,
        cx: &mut Context<Self>,
    ) {
        let url = profile.url.clone();
        self.editor = None;
        self.menu = None;
        self.close_ssh_log_menus();
        if let Some(action) = pending_action {
            self.session_actions.insert(url.clone(), action);
        }
        self.attempts.insert(url, (Attempt::Verification, "Signing in…".into()));
        self.codes.push_back(Code {
            continuation: None,
            profile,
            in_new_window: cfg!(any(target_os = "ios", target_os = "android")),
            password,
            pending: pending_code,
            field: TextBox::limited(CODE),
            scroll: Default::default(),
            bounds: Default::default(),
            tunnel: Some(tunnel),
            redial: None,
        });
        cx.notify();
    }

    /// SshTunnel's signals, as DesktopServers handles them.
    fn poll_ssh(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let urls: Vec<String> = self.ssh.keys().cloned().collect();
        for url in urls {
            let Some(events) = self.ssh.get_mut(&url).map(|ssh| ssh.tunnel.poll()) else { continue };
            self.ssh_events(&url, events, window, cx);
        }
        self.ssh_polling = !self.ssh.is_empty();
        self.ssh_polling
    }

    fn ssh_events(&mut self, url: &str, events: Vec<ssh_tunnel::Event>, window: &mut Window, cx: &mut Context<Self>) {
        for event in events {
            match event {
                ssh_tunnel::Event::Status(message) => {
                    let text = self.label(&message, cx);
                    self.ssh_log(url, &text, cx);
                    self.attempts.insert(url.to_owned(), (Attempt::Connecting, message.into()));
                }
                ssh_tunnel::Event::Diagnostic(line) => self.ssh_log(url, &line, cx),
                ssh_tunnel::Event::Prompt(prompt) => self.ssh_prompt(url, prompt, cx),
                ssh_tunnel::Event::Ready(settings) => self.ssh_ready(url, settings, window, cx),
                ssh_tunnel::Event::Ended(code) => {
                    self.ssh.remove(url);
                    self.ssh_ended(url, code, cx);
                }
            }
        }
    }

    /// DesktopServers._ssh_prompt_changed: the card asks OpenSSH's question,
    /// over the form if it was open.
    fn ssh_prompt(&mut self, url: &str, prompt: String, cx: &mut Context<Self>) {
        let Some(ssh) = self.ssh.get_mut(url) else { return };
        ssh.answer = TextBox::default();
        ssh.revealed = false;
        let asking = !prompt.is_empty();
        ssh.prompt = prompt;
        if asking {
            self.editor = None;
            self.menu = None;
            self.card_focus = None;
            self.ssh_focus = Some(url.to_owned());
            self.attempts.insert(url.to_owned(), (Attempt::Connecting, "Signing in…".into()));
            if let Some(index) = self.entries.iter().position(|e| e.url == url) {
                self.rows.scroll_to_item(index);
            }
        } else {
            if self.ssh_focus.as_deref() == Some(url) {
                self.ssh_focus = None;
            }
            self.attempts.insert(url.to_owned(), (Attempt::Connecting, "Connecting…".into()));
        }
        cx.notify();
    }

    fn ssh_answer(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ssh) = self.ssh.get_mut(url) else { return };
        let value = ssh.answer.swap(String::new());
        let events = ssh.tunnel.answer(&value);
        self.ssh_events(url, events, window, cx);
    }

    fn ssh_cancel(&mut self, url: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ssh) = self.ssh.get_mut(url) else { return };
        let events = ssh.tunnel.cancel();
        self.ssh_events(url, events, window, cx);
    }

    /// The tunnel is up: sign in to its local endpoint with the server's own
    /// password, else the one typed for this server.
    fn ssh_ready(&mut self, url: &str, settings: Value, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ssh) = self.ssh.remove(url) else { return };
        let endpoint = settings["url"].as_str().unwrap_or_default().to_owned();
        if ssh_tunnel::profile_url(&settings).as_deref() != Some(url) || endpoint.is_empty() {
            self.ssh_ended(url, Some(-1), cx);
            return;
        }
        let token = settings["token"].as_str().filter(|t| !t.is_empty()).map(str::to_owned).or_else(|| self.passwords.get(url).map(|p| p.text.clone()));
        self.connect(ssh.profile, endpoint, token, Some(ssh.tunnel), ssh.in_new_window, window, cx);
    }

    fn ssh_ended(&mut self, url: &str, code: Option<i32>, cx: &mut Context<Self>) {
        if self.ssh_focus.as_deref() == Some(url) {
            self.ssh_focus = None;
        }
        self.session_actions.remove(url);
        let message = if code == Some(-2) { "SSH connection canceled." } else { "SSH connection failed." };
        let text = self.label(message, cx);
        self.ssh_log(url, &text, cx);
        cx.default_global::<SshHistory>()
            .status
            .insert(url.to_owned(), message.into());
        self.attempts.insert(url.to_owned(), (Attempt::Error, message.into()));
        cx.notify();
    }

    fn ssh_log(&mut self, url: &str, line: &str, cx: &mut Context<Self>) {
        let history = cx.default_global::<SshHistory>();
        ssh_tunnel::append_log(history.logs.entry(url.to_owned()).or_default(), line);
        self.ssh_log_local(url, line, cx);
    }

    fn ssh_log_local(&mut self, url: &str, line: &str, cx: &mut Context<Self>) {
        let log = self.ssh_logs.entry(url.to_owned()).or_default();
        // SshConnectionLog.follow_end: a reader scrolled back stays put.
        let follow = -f32::from(log.scroll.handle().offset().y) >= f32::from(log.scroll.handle().max_offset().y) - 1.;
        ssh_tunnel::append_log(&mut log.text, line);
        if follow {
            log.scroll.handle().scroll_to_bottom();
        }
        cx.notify();
    }

    /// RemoteConnection's retry of a home sign-in the network interrupted:
    /// after the backoff, sign in again unless the card moved on (connected,
    /// another sign-in, Disconnect, removed, or a newer failure's retry).
    fn retry_sign_in(&mut self, url: String, window: &mut Window, cx: &mut Context<Self>) {
        let (delay, generation) = cx.default_global::<SignInRetries>().fail(&url);
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update_in(cx, |ui, window, cx| {
                // The Connecting card that waits for the first retry (UI-12).
                let placeholder = matches!(ui.attempts.get(&url), Some((Attempt::Connecting, status)) if status.connecting())
                    && !ui.sign_ins.contains_key(&url);
                let waiting = (placeholder || matches!(ui.attempts.get(&url), Some((Attempt::Error, _))))
                    && !ui.sign_ins.contains_key(&url)
                    && !Chooser::is_connected(&url, cx);
                let due = cx.global::<SignInRetries>().due(&url, generation);
                if placeholder && due {
                    // Never leave a spinner for a retry that does not run.
                    ui.attempts.remove(&url);
                    cx.notify();
                }
                if !waiting || !due {
                    return;
                }
                if let Some(index) = ui.entries.iter().position(|e| e.url == url) {
                    ui.dial(index, false, window, cx);
                }
            });
        })
        .detach();
    }

    fn begin_sign_in(&mut self, url: &str) -> std::rc::Weak<()> {
        let token = std::rc::Rc::new(());
        let pending = std::rc::Rc::downgrade(&token);
        self.sign_ins.insert(url.to_owned(), token);
        pending
    }

    /// Sign in to `endpoint`: the server's address, or an SSH server's
    /// tunnel, which the opened window then keeps.
    #[allow(clippy::too_many_arguments)]
    fn connect(
        &mut self,
        profile: SavedConnection,
        endpoint: String,
        password: Option<String>,
        tunnel: Option<SshTunnel>,
        in_new_window: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // RemoteManager.open_connection names the server on the phone card;
        // DesktopServers says "Connecting…".
        let dialing = if cfg!(any(target_os = "ios", target_os = "android")) { "Connecting to server…" } else { "Connecting…" };
        self.attempts.insert(profile.url.clone(), (Attempt::Connecting, dialing.into()));
        let ssh = tunnel.is_some();
        let remember = profile.remember;
        let from_vault = remember && password.is_none();
        let profile_url = profile.url.clone();
        let url = endpoint;
        // An SSH server signs in at its tunnel, under its profile's limits.
        let stream = profile.chromium_stream;
        let pending = self.begin_sign_in(&profile.url);
        let task = cx.background_spawn(async move {
            let password = resolve_connect_password(
                password,
                remember,
                ssh,
                &profile_url,
                &url,
                crate::vault::load_ssh_password,
                crate::vault::load_password,
            )?;
            if password.is_empty() {
                return Ok((password, None));
            }
            let result = sign_in_streaming(&url, &password, stream).inspect_err(|error| {
                if transport::rejected_login(error) { crate::vault::invalidate(&profile_url); }
            })?;
            anyhow::Ok((password, Some(result)))
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |ui, window, cx| {
                if pending.upgrade().is_none() { return; }
                ui.sign_ins.remove(&profile.url);
                // Preserve provenance across the optional verification step.
                if from_vault && let Ok((password, Some(_))) = &result {
                    ui.passwords.insert(profile.url.clone(), ServerPassword::new(password.clone(), true));
                }
                ui.finish(profile, in_new_window, result, tunnel, window, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn finish(
        &mut self,
        profile: SavedConnection,
        in_new_window: bool,
        result: Result<(String, Option<Authentication>)>,
        tunnel: Option<SshTunnel>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let url = profile.url.clone();
        let retrying = matches!(&result, Err(error) if self.is_home() && retries_sign_in(error));
        // Any other outcome ends the network retries' backoff.
        if !retrying {
            cx.default_global::<SignInRetries>().0.remove(&url);
        }
        // The phone's own sign-ins; verification and later retries are
        // ordinary sign-ins.
        let automatic = self.take_automatic(&url);
        // A sign-in that does not open a window ends its automatic open,
        // unless the network interrupted it and the retries keep it.
        #[cfg(any(target_os = "ios", target_os = "android"))]
        if !matches!(result, Ok((_, Some(_)))) && !retrying {
            self.start_failed(&url);
            self.restore_failed(&url, window, cx);
        }
        match result {
            // RemoteManager.open_connection: an automatic start without a
            // remembered password leaves the card asking for one.
            Ok((_, None)) if automatic => {
                let needed = "Password needed · Enter the current password from Remote Access on the computer.";
                self.attempts.insert(url, (Attempt::Password, needed.into()));
            }
            // No usable password: the form asks for one (DesktopServers._open).
            Ok((_, None)) => {
                self.attempts.remove(&url);
                self.edit(Some(profile), false, cx);
            }
            Ok((password, Some(Authentication::CodeRequired(pending)))) => {
                #[cfg(any(target_os = "ios", target_os = "android"))]
                self.uncover_start(&url);
                self.attempts.insert(url, (Attempt::Verification, "Signing in…".into()));
                self.codes.push_back(Code {
                    continuation: None,
                    profile,
                    in_new_window,
                    password,
                    pending,
                    field: TextBox::limited(CODE),
                    scroll: Default::default(),
                    bounds: Default::default(),
                    tunnel,
                    redial: None,
                });
            }
            Ok((password, Some(Authentication::Connected(transport)))) => {
                let submitted = ServerPassword::submitted(self.passwords.get(&url), password, profile.remember);
                self.passwords.insert(url.clone(), submitted.clone());
                // The phone's page in front, which the new window must not cover.
                #[cfg(any(target_os = "ios", target_os = "android"))]
                let front = cx.window_stack().and_then(|stack| stack.first().copied());
                match self.open_desktop(&profile, &submitted, transport, tunnel, in_new_window, cx) {
                    Ok(()) => {
                        self.attempts.remove(&url);
                        // DesktopServers.open_when_ready: the window closes once connected.
                        if self.can_close_after_connect() {
                            Self::close(window);
                        }
                        #[cfg(any(target_os = "ios", target_os = "android"))]
                        self.opened_from_home(&url, front, window, cx);
                    }
                    Err(error) => {
                        #[cfg(any(target_os = "ios", target_os = "android"))]
                        {
                            self.start_failed(&url);
                            self.restore_failed(&url, window, cx);
                        }
                        self.attempts.insert(url, (Attempt::Error, error.to_string().into()));
                    }
                }
            }
            Err(error) => {
                if let Some(action) = self.session_actions.remove(&url) {
                    self.edit_for_session(profile, Some(action), cx);
                    if let Some(editor) = &mut self.editor { editor.status = error.to_string(); }
                }
                // The card shows it; the log keeps the whole chain.
                eprintln!("Could not sign in: {error:#}");
                let retried = cx.default_global::<SignInRetries>().retried(&url);
                let failure = if self.is_home() { retried_failure(&error, retried) } else { (Attempt::Error, Status::failure(&error)) };
                let retry = self.is_home() && retries_sign_in(&error);
                #[cfg(any(target_os = "ios", target_os = "android"))]
                if launch_after_failure(retry, failure.0 == Attempt::Connecting) == LaunchAfter::Uncover {
                    self.uncover_start(&url);
                }
                self.attempts.insert(url.clone(), failure);
                if retry {
                    self.retry_sign_in(url, window, cx);
                }
            }
        }
    }

    /// TerminalApplication.open_remote_server: this window swaps to the
    /// server, or a new window opens for it.
    fn open_desktop(
        &mut self,
        profile: &SavedConnection,
        password: &ServerPassword,
        transport: transport::ClientTransport,
        tunnel: Option<SshTunnel>,
        in_new_window: bool,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let settings = match self.owner.upgrade() {
            Some(owner) => owner.read(cx).window_settings(),
            None => self.home_settings(cx).ok_or_else(|| anyhow::anyhow!("Missing window"))?,
        };
        let pending = self.session_actions.remove(&profile.url);
        let target = self.parent.downcast::<Desktop>().filter(|_| !opens_in_new_window(in_new_window, pending.as_ref()));
        let ssh = tunnel.is_some();
        let batch = self.batch.remove(&profile.url);
        match target.filter(|_| batch && self.batch_shown && pending.is_none()) {
            Some(window) => connect_behind(window, settings, profile, password.text.clone(), transport, tunnel, cx)?,
            None => {
                let _handle = open_verified_server(target, settings, profile, password.text.clone(), transport, tunnel, pending, cx)?;
                self.batch_shown |= batch;
                #[cfg(any(target_os = "ios", target_os = "android"))]
                if self.is_home() {
                    Self::close_home_workspaces(&profile.url, Some(_handle), cx);
                }
            }
        }
        // ClientAuthentication.remember: keep the password for next time (under
        // `"ssh:<dest>"` for SSH profiles); with Remember unchecked, a password
        // kept before is cleared (RemoteManager / RemoteClient on authenticated).
        let url = profile.url.clone();
        if profile.remember && self.saved.contains(&profile.url) {
            let stored = password.stored.clone();
            if stored.get() {
                return Ok(());
            }
            let password = password.text.clone();
            let write = cx.background_spawn(async move {
                let saved = if ssh {
                    crate::vault::store_ssh_password(&url, &password)
                } else {
                    crate::vault::entry(&url).and_then(|e| e.set_password(&password))
                };
                if let Err(error) = saved {
                    eprintln!("Could not remember the password for {url}: {error}");
                    return false;
                }
                true
            });
            cx.spawn(async move |_, _| stored.set(write.await)).detach();
        } else if !profile.remember {
            cx.background_spawn(async move {
                let cleared = if ssh {
                    crate::vault::delete_ssh_password(&url)
                } else {
                    match crate::vault::entry(&url).and_then(|e| e.delete_credential()) {
                        Ok(()) | Err(crate::vault::Error::NoEntry) => Ok(()),
                        Err(error) => Err(error),
                    }
                };
                if let Err(error) = cleared {
                    eprintln!("Could not clear the password for {url}: {error}");
                }
            })
            .detach();
        }
        Ok(())
    }

    fn submit_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(code) = self.codes.pop_front() else { return };
        let Code { profile, in_new_window, password, pending, field, tunnel, redial, continuation, .. } = code;
        let url = profile.url.clone();
        let sign_in = self.begin_sign_in(&url);
        self.attempts.insert(url, (Attempt::Authenticating, "Signing in…".into()));
        let text = field.text.clone();
        let task = cx.background_spawn(async move { pending.submit(&text).map(|t| (password, Some(Authentication::Connected(t)))) });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |ui, window, cx| {
                if sign_in.upgrade().is_none() { return; }
                ui.sign_ins.remove(&profile.url);
                match (redial, continuation) {
                    (Some(desktop), _) => ui.finish_redial(&profile.url, result, desktop, cx),
                    (None, Some(CodeContinuation::PendingLink { reply, .. })) => {
                        ui.attempts.remove(&profile.url);
                        match result {
                            Ok((_, Some(Authentication::Connected(link)))) => {
                                let _ = reply.try_send(link);
                                if ui.can_close_after_connect() {
                                    Self::close(window);
                                }
                            }
                            Err(error) => {
                                ui.attempts.insert(profile.url, (Attempt::Error, Status::failure(&error)));
                            }
                            Ok(_) => {}
                        }
                    }
                    (None, Some(CodeContinuation::RemoteLaunch { entry, target })) => {
                        let source = target.source;
                        let url = entry.profile_url();
                        match result {
                            Ok((password, Some(Authentication::Connected(transport)))) => {
                                ui.passwords.insert(url.clone(), ServerPassword::new(password, false));
                                match crate::remote_launch::finish_verified(&target, entry, transport, cx) {
                                    Ok(_) => {
                                        ui.attempts.remove(&url);
                                        if ui.can_close_after_connect() {
                                            Self::close(window);
                                        }
                                    }
                                    Err(error) => {
                                        eprintln!("Could not open the remote workspace: {error:#}");
                                        let _ = source.update(cx, |desktop, _, cx| {
                                            desktop.messages.record(error.to_string());
                                            cx.notify();
                                        });
                                        ui.attempts.insert(url, (Attempt::Error, error.to_string().into()));
                                    }
                                }
                            }
                            Ok(_) => {
                                ui.attempts.insert(url, (Attempt::Error, "Server did not verify the code".into()));
                            }
                            Err(error) => {
                                eprintln!("Could not verify {url}: {error:#}");
                                let failure = if ui.is_home() { failure_without_retry(&error) } else { (Attempt::Error, Status::failure(&error)) };
                                ui.attempts.insert(url, failure);
                            }
                        }
                    }
                    (None, Some(CodeContinuation::SessionPanel { profile, action, settings, from_vault })) => {
                        let url = profile.url.clone();
                        match result {
                            Ok((password, Some(Authentication::Connected(transport)))) => {
                                let verified = ServerPassword::verified(ui.passwords.get(&url), password.clone(), profile.remember, from_vault);
                                ui.passwords.insert(url.clone(), verified);
                                let target = ui.parent.downcast::<Desktop>().filter(|_| !cfg!(any(target_os = "ios", target_os = "android")));
                                match open_verified_server(target, settings, &profile, password, transport, None, action, cx) {
                                    Ok(_) => {
                                        ui.attempts.remove(&url);
                                        if ui.can_close_after_connect() {
                                            Self::close(window);
                                        }
                                    }
                                    Err(error) => {
                                        eprintln!("Connect to {url} failed: {error:#}");
                                        ui.attempts.insert(url, (Attempt::Error, error.to_string().into()));
                                    }
                                }
                            }
                            Ok(_) => {
                                ui.edit_for_session(profile, action, cx);
                                ui.attempts.insert(url, (Attempt::Error, "Server did not verify the code".into()));
                            }
                            Err(error) => {
                                ui.edit_for_session(profile, action, cx);
                                eprintln!("Could not verify {url}: {error:#}");
                                let failure = if ui.is_home() { failure_without_retry(&error) } else { (Attempt::Error, Status::failure(&error)) };
                                ui.attempts.insert(url, failure);
                            }
                        }
                    }
                    (None, None) => ui.finish(profile, in_new_window, result, tunnel, window, cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn edit_for_session(&mut self, profile: SavedConnection, action: Option<crate::sessions_panel::PendingAction>, cx: &mut Context<Self>) {
        if self.editor.as_ref().and_then(|e| e.editing.as_ref()).is_none_or(|e| e.url != profile.url) {
            self.edit(Some(profile), false, cx);
        }
        if let Some(editor) = &mut self.editor {
            editor.session_action = action;
            // Only the password is missing: typing must not land in the address.
            editor.focus = Some(3);
            editor.status = "Enter the current password to reconnect. Your server address is already filled in.".into();
        }
        cx.notify();
    }

    /// DesktopServers._edit: the form, prefilled for an existing server.
    fn edit(&mut self, entry: Option<SavedConnection>, prefill: bool, cx: &mut Context<Self>) {
        // RemoteManager._edit_connection: the editor cancels an automatic open.
        #[cfg(any(target_os = "ios", target_os = "android"))]
        if let Some(home) = self.home.as_mut() {
            home.cancel_start(None);
        }
        let stream = entry.as_ref().map(|e| [e.chromium_stream.max_height, e.chromium_stream.fps, e.chromium_stream.bitrate_kbps]).unwrap_or_default();
        // A fallback form follows a failed or missing password. Only an
        // explicit Edit should read the vault or fill a previous attempt.
        let prefilled = entry.as_ref().filter(|_| prefill).and_then(|e| self.passwords.get(&e.url)).cloned();
        let password = prefilled.as_ref().map(|p| p.text.clone()).unwrap_or_default();
        // RemoteManager._edit_connection: the phone form says why it opened.
        let status = if entry.is_some() && !SSH_ENABLED {
            "Enter the current password to reconnect. Your server address is already filled in.".into()
        } else {
            String::new()
        };
        let text = |f: fn(&SavedConnection) -> &String| entry.as_ref().map(|e| f(e).clone()).unwrap_or_default();
        self.editor = Some(Editor {
            fields: [text(|e| &e.name), text(|e| &e.alias), text(|e| &e.url), password].map(TextBox::new),
            // The form opens on the address (DesktopServers._edit).
            focus: Some(2),
            remember: entry.as_ref().is_none_or(|e| e.remember),
            stream,
            status,
            prefilled,
            was_saved: entry.as_ref().is_some_and(|e| self.saved.contains(&e.url)),
            editing: entry,
            ..Default::default()
        });
        if prefill && let Some(editor) = &self.editor
            && editor.prefilled.is_none()
            && let Some(entry) = editor.editing.as_ref().filter(|e| e.remember)
        {
            self.prefill_remembered(entry.url.clone(), Rc::downgrade(&editor.prefill_request), cx);
        }
        self.menu = None;
        cx.notify();
    }

    /// Reads `url`'s remembered password off the UI thread and fills the
    /// open form's empty password with it (ServerEditor.prefill_password).
    fn prefill_remembered(&mut self, url: String, form: std::rc::Weak<()>, cx: &mut Context<Self>) {
        let account = url.clone();
        let read = cx.background_spawn(async move { crate::vault::entry(&account).and_then(|e| e.get_password()) });
        cx.spawn(async move |ui, cx| {
            let result = read.await;
            let _ = ui.update(cx, |ui, cx| {
                let Some(editor) = ui.editor.as_mut() else { return };
                if form.upgrade().is_none() || editor.editing.as_ref().is_none_or(|e| e.url != url) {
                    return;
                }
                match result {
                    Ok(password) => editor.prefill(password),
                    Err(crate::vault::Error::NoEntry) => {}
                    Err(error) => editor.status = error.to_string(),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// DesktopServers._save: validate, save, then connect.
    fn save(&mut self, in_new_window: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_mut() else { return };
        let address = editor.fields[2].text.trim().to_owned();
        // ServerEditor._normalized_endpoint: an ssh:// address stays as typed.
        let ssh = SSH_ENABLED && address.starts_with("ssh://");
        let normalized = if ssh {
            transport::validate_ssh_destination(&address["ssh://".len()..]).map(|()| address.clone())
        } else {
            transport::normalize_server_url(&address)
        };
        let url = match normalized {
            Ok(url) => url,
            Err(error) => {
                editor.status = error.to_string();
                cx.notify();
                return;
            }
        };
        editor.moved_to(&url);
        let password = editor.fields[3].text.clone();
        if password.is_empty() && !ssh {
            editor.status = "Enter the current password shown on the computer.".into();
            cx.notify();
            return;
        }
        let original = editor.editing.as_ref().map(|e| e.url.clone());
        let mode = match original.as_deref() {
            Some(old) if editor.was_saved => transport::ConnectionWrite::Edit(old),
            Some(_) => transport::ConnectionWrite::Insert,
            _ => transport::ConnectionWrite::Upsert,
        };
        let mut entry = editor.editing.clone().filter(|e| e.url == url).unwrap_or(SavedConnection {
            name: String::new(), alias: String::new(), url: url.clone(), initial_session: String::new(),
            hostname: String::new(), platform: String::new(), username: String::new(),
            remember: false, chromium_stream: StreamQuality::default(),
        });
        entry.name = editor.fields[0].text.trim().to_owned();
        entry.alias = editor.fields[1].text.trim().to_owned();
        entry.url = url.clone();
        entry.remember = editor.remember;
        entry.chromium_stream = StreamQuality { max_height: editor.stream[0], fps: editor.stream[1], bitrate_kbps: editor.stream[2] };
        let saved = connections_path().and_then(|path| transport::write_connection(&path, entry, mode));
        let entry = match saved {
            Ok(entry) => entry,
            Err(error) => {
                editor.status = error.to_string();
                cx.notify();
                return;
            }
        };
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        {
            let url = url.clone();
            cx.defer(move |cx| publish_edited_alias(&url, cx));
        }
        let address_moved = original.as_deref().is_some_and(|old| old != url);
        if let Some(old) = original.as_deref().filter(|old| *old != url) {
            self.passwords.remove(old);
            if !editor.orphaned_credentials.iter().any(|pending| pending == old) {
                editor.orphaned_credentials.push(old.to_owned());
            }
        }
        if !editor.orphaned_credentials.is_empty() {
            // The move is already committed on disk; reflect the new profile
            // so retrying credential cleanup edits the moved entry in place.
            if address_moved {
                editor.editing = Some(entry.clone());
                editor.was_saved = true;
                editor.session_action = None;
            }
            // Keep the password at the new address before the old one forgets
            // it: the first sign-in there may fail.
            let kept = if entry.remember && !ssh && !password.is_empty() {
                crate::vault::entry(&url).and_then(|credential| credential.set_password(&password))
            } else {
                Ok(())
            };
            if let Err(error) = kept.and_then(|()| cleanup_moved_credentials(
                &mut editor.orphaned_credentials,
                &url,
                crate::vault::entry,
                |credential| credential.delete_credential(),
            )) {
                editor.status = error.to_string();
                let current = self.parent.downcast::<Desktop>().and_then(|h| h.read(cx).ok()).and_then(|d| d.remote_url.clone());
                self.reload(current);
                cx.notify();
                return;
            }
        }
        let submitted = ServerPassword::submitted(editor.prefilled.as_ref(), password.clone(), entry.remember);
        let action = editor.session_action.take().filter(|_| editor.editing.as_ref().is_some_and(|original| original.url == url));
        let in_new_window = opens_in_new_window(in_new_window, action.as_ref());
        if let Some(action) = action {
            self.session_actions.insert(url.clone(), action);
        }
        // Connected from its form, it takes the window.
        self.batch.remove(&url);
        self.editor = None;
        let current = self.parent.downcast::<Desktop>().and_then(|h| h.read(cx).ok()).and_then(|d| d.remote_url.clone());
        self.reload(current);
        #[cfg(any(target_os = "ios", target_os = "android"))]
        self.open_after_save(&url);
        if ssh {
            if password.is_empty() {
                self.passwords.remove(&url);
            } else {
                self.passwords.insert(url, submitted);
            }
            self.start_ssh(entry, in_new_window, window, cx);
            return;
        }
        self.passwords.insert(url.clone(), submitted);
        self.connect(entry, url, Some(password), None, in_new_window, window, cx);
    }

    /// What a click on this control of the form does.
    fn press_control(&mut self, control: Control, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_mut() else { return };
        match control {
            Control::Remember => editor.remember = !editor.remember,
            Control::Stream(index) => {
                editor.choosing = (editor.choosing != Some(index)).then_some(index);
                editor.focus = None;
                editor.control = Some(control);
            }
            Control::OpenNew => self.save(true, window, cx),
            Control::Save => self.save(false, window, cx),
            Control::Back => self.editor = None,
        }
        cx.notify();
    }

    /// DesktopServers._forget: the password, then the saved entry.
    fn forget(&mut self, cx: &mut Context<Self>) {
        let Some(entry) = self.removing.take() else { return };
        if let Err(error) = forget_credential(|| crate::vault::entry(&entry.url), |c| c.delete_credential()) {
            self.error = Some(error.to_string());
            cx.notify();
            return;
        }
        if let Err(error) = connections_path().and_then(|path| transport::remove_connection(&path, &entry.url)) {
            self.error = Some(error.to_string());
        } else {
            self.passwords.remove(&entry.url);
            self.sign_ins.remove(&entry.url);
            cx.default_global::<SignInRetries>().0.remove(&entry.url);
            self.codes.retain(|code| code.profile.url != entry.url);
            self.ssh.remove(&entry.url);
            if cx.has_global::<BackgroundSsh>() {
                cx.global_mut::<BackgroundSsh>().remove(&entry.url);
            }
            self.ssh_logs.remove(&entry.url);
            self.ssh_focus.take_if(|url| url == &entry.url);
            self.attempts.remove(&entry.url);
            self.session_actions.remove(&entry.url);
            // RemoteManager._remove_server: never reopen a removed server.
            #[cfg(any(target_os = "ios", target_os = "android"))]
            if let Some(home) = self.home.as_mut() {
                home.cancel_start(Some(&entry.url));
                update_recent_servers(&entry.url, false, cx);
                // RemoteManager._remove_server: its workspaces close too.
                Self::close_home_workspaces(&entry.url, None, cx);
            }
            let current = self.parent.downcast::<Desktop>().and_then(|h| h.read(cx).ok()).and_then(|d| d.remote_url.clone());
            self.reload(current);
        }
        cx.notify();
    }

    /// DesktopServers._disconnect: a swapped-in window returns to the local
    /// session it came from; any other remote window closes.
    fn disconnect(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(any(target_os = "ios", target_os = "android"))]
        if self.home.is_some() {
            self.disconnect_home(cx);
            return;
        }
        self.menu = None;
        // One kept behind a window just ends. This list stays open.
        if let Some(url) = self.entries.get(index).map(|e| e.url.clone())
            && crate::background_servers::find(&url, cx).is_some()
        {
            cx.defer(move |cx| crate::background_servers::forget(&url, cx));
            cx.notify();
            return;
        }
        let parent = self.parent;
        if let Some(handle) = parent.downcast::<Desktop>() {
            let _ = handle.update(cx, |ui, _, _| ui.disconnecting = true);
        }
        let back = parent
            .downcast::<Desktop>()
            .and_then(|handle| handle.read(cx).ok().and_then(|d| Some((handle, d.local_return.clone()?, d.window_settings()))));
        match back {
            Some((handle, home, settings)) => return_home(handle, home, settings, cx),
            None => cx.defer(move |cx| {
                crate::view_state::flush(parent, cx);
                let _ = parent.update(cx, |_, window, _| window.remove_window());
            }),
        }
        Self::close(window);
    }

    /// Every server in this one window: the first to sign in takes it, unless
    /// it already shows a server, and the others connect behind it.
    fn connect_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        #[cfg(any(target_os = "ios", target_os = "android"))]
        if self.home.is_some() {
            self.connect_all_home(window, cx);
            return;
        }
        let Some(owner) = self.owner.upgrade() else { return };
        let current = owner.read(cx);
        self.batch_shown = current.connection.client.is_remote() && !current.messages.server_lost();
        let ordered: Vec<String> = self.entries.iter().map(|e| e.url.clone()).collect();
        let connected: Vec<String> = self
            .entries
            .iter()
            .filter(|e| Self::is_connected(&e.url, cx))
            .map(|e| e.url.clone())
            .collect();
        let urls = server_directory::connect_order(&ordered, &connected);
        if urls.is_empty() {
            Self::close(window);
            return;
        }
        for url in urls {
            // A lost server behind a window dials again there.
            if let Some(desktop) = crate::background_servers::find(&url, cx) {
                desktop.read(cx).resume_reconnect.set(true);
            } else if let Some(index) = self.entries.iter().position(|entry| entry.url == url) {
                self.open(index, false, window, cx);
                if self.sign_ins.contains_key(&url) || self.ssh.contains_key(&url) || self.codes.iter().any(|code| code.profile.url == url) {
                    self.batch.insert(url);
                }
            }
        }
    }

    /// DesktopServers._input: Escape cancels a reorder, leaves a dialog,
    /// then the form. False when none was open.
    fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.cancel_code(window, cx) || self.removing.take().is_some() {
            return true;
        }
        if self.cancel_reorder() || self.menu.take().is_some() || self.close_ssh_log_menus() {
            return true;
        }
        if let Some(editor) = self.editor.as_mut().filter(|e| e.choosing.is_some()) {
            editor.choosing = None;
            return true;
        }
        self.editor.take().is_some()
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = &event.keystroke;
        if k.key == gpui::MOBILE_BACK_KEY {
            if !chooser_mobile_back_allows(event.is_held) {
                cx.stop_propagation();
                return;
            }
            // Android Back closes what Escape would; otherwise the home
            // screen slides the workspace behind it back in.
            #[cfg(any(target_os = "ios", target_os = "android"))]
            let home = self.front_layer() == ChooserLayer::Page && (self.close_worlds() || self.home.as_mut().is_some_and(|home| home.back()));
            #[cfg(not(any(target_os = "ios", target_os = "android")))]
            let home = false;
            let handled = home || self.dismiss(window, cx);
            #[cfg(any(target_os = "ios", target_os = "android"))]
            let handled = handled || self.back_to_workspace(cx);
            if handled {
                cx.stop_propagation();
                cx.notify();
            }
            return;
        }
        if self.typing_target().and_then(|target| self.field(&target)).is_some_and(TextBox::close_menu) {
            cx.stop_propagation();
            cx.notify();
            return;
        }
        let command = if cfg!(target_os = "macos") { k.modifiers.platform } else { k.modifiers.control };
        let action = if event.is_held {
            graffitty_client_core::input::KeyAction::Repeat
        } else {
            graffitty_client_core::input::KeyAction::Press
        };
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        if self.worlds_key(k, action, cx) {
            if self.worlds.is_none() {
                self.record_owner_close_key(&k.key, cx);
                Self::close(window);
            }
            return;
        }
        #[cfg(any(target_os = "ios", target_os = "android"))]
        if self.front_layer() == ChooserLayer::Page
            && self.home_key(k, action, command, cx)
        {
            return;
        }
        let composing = self.typing_target().and_then(|target| self.typed_field(&target))
            .is_some_and(|field| field.marked.is_some());
        match chooser_escape_op(&k.key, event.is_held, composing) {
            ChooserEscapeOp::Compose => return,
            ChooserEscapeOp::NotEscape => {}
            ChooserEscapeOp::IgnoreRepeat => {
                cx.stop_propagation();
                return;
            }
            ChooserEscapeOp::DismissOrClose => {
                // Then it hides the window.
                if !self.dismiss(window, cx) {
                    self.record_owner_close_key(&k.key, cx);
                    Self::close(window);
                    return;
                }
                cx.stop_propagation();
                cx.notify();
                return;
            }
        }
        if let Some(code) = self.codes.front_mut() {
            cx.stop_propagation();
            if k.key == "enter" {
                if chooser_modal_allows_action(ChooserModalKind::FieldSubmit, &k.key, action) {
                    self.submit_code(window, cx);
                }
            } else {
                code.field.key(k, false, cx);
            }
            cx.notify();
            return;
        }
        if self.removing.is_some() {
            if chooser_modal_allows_action(ChooserModalKind::Removing, &k.key, action) {
                match k.key.as_str() {
                    "left" | "right" | "tab" => self.remove_selected = !self.remove_selected,
                    "enter" | "space" if self.remove_selected => self.forget(cx),
                    "enter" | "space" => self.removing = None,
                    _ => {}
                }
                cx.notify();
            }
            cx.stop_propagation();
            return;
        }
        if (self.menu.is_some() || (k.key == "tab" && self.list_shown() && !composing))
            && self.card_key(k, event.is_held, window, cx)
        {
            return;
        }
        if self.list_shown()
            && let Some(url) = self.ssh_focus.clone()
            && let Some(ssh) = self.ssh.get_mut(&url).filter(|s| !s.prompt.is_empty())
        {
            cx.stop_propagation();
            if k.key == "enter" {
                if chooser_modal_allows_action(ChooserModalKind::FieldSubmit, &k.key, action) {
                    self.ssh_answer(&url, window, cx);
                }
            } else {
                ssh.answer.key(k, !ssh.revealed, cx);
            }
            cx.notify();
            return;
        }
        let open_new = !self.is_home();
        if let Some(editor) = self.editor.as_mut() {
            cx.stop_propagation();
            match k.key.as_str() {
                "enter" | "space" if editor.control.is_some() => {
                    // A held key must not save, close or flip twice.
                    if !event.is_held && let Some(control) = editor.control {
                        self.press_control(control, window, cx);
                    }
                }
                "up" | "down" if let Some(Control::Stream(index)) = editor.control => {
                    editor.step_stream(index, k.key == "up");
                }
                "enter" => {
                    if editor.focus.is_some()
                        && chooser_modal_allows_action(ChooserModalKind::FieldSubmit, &k.key, action)
                    {
                        self.save(false, window, cx);
                    }
                }
                "tab" => editor.step(k.modifiers.shift, open_new),
                _ => {
                    if let Some(index) = editor.focus {
                        editor.fields[index].key(k, index == 3 && !editor.revealed, cx);
                    }
                }
            }
            cx.notify();
            return;
        }
        if command
            && !k.modifiers.alt
            && let Some((url, text)) = self
                .ssh_logs
                .iter()
                .find(|(_, log)| log.open && log.focused)
                .map(|(url, log)| (url.clone(), log.text.clone()))
        {
            match k.key.as_str() {
                "c" => {
                    if !event.is_held {
                        self.ssh_log_menu_choice(&url, true, &text, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                "a" => {
                    self.ssh_log_menu_choice(&url, false, &text, cx);
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                _ => {}
            }
        }
        if self.list_shown() && self.card_key(k, event.is_held, window, cx) {
            return;
        }
        let shortcut = Shortcut { prefix: false, chord: commands::key_chord(k) };
        if let Some(owner) = self.owner.upgrade()
            && owner.read(cx).settings.bindings.action_for(&shortcut) == Some(Action::Servers)
        {
            cx.stop_propagation();
            cx.defer(move |cx| {
                owner.update(cx, |ui, cx| {
                    let result = ui.perform(Action::Servers, cx);
                    ui.result(result, cx);
                })
            });
        }
    }
}

fn dropdown_button(id: impl Into<ElementId>, label: String) -> Stateful<Div> {
    selection_button(id, label)
        .child(svg().path("chevron-down.svg").size(px(18.)).flex_none().text_color(rgb(TEXT)))
}

fn selection_button(id: impl Into<ElementId>, label: String) -> Stateful<Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label.clone())
        .h(px(48.))
        .flex_none()
        .px(px(8.))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .rounded(px(3.))
        .bg(rgba(0x1a1a1a99))
        .cursor_pointer()
        .hover(|s| s.bg(rgba(0x2a2a2a99)))
        .active(|s| s.bg(rgba(0xffffff48)))
        .child(div().min_w_0().truncate().child(label))
}

/// ConnectionPage.style_button: radius 8, 12 pt sides, 48 tall; lighter on
/// hover, darker pressed; the primary action in UIAccent.PRIMARY.
fn page_button(id: impl Into<ElementId>, label: String, primary: bool, disabled: bool) -> Stateful<Div> {
    page_button_frame(id, label.clone(), primary, disabled).child(label)
}

fn page_button_frame(id: impl Into<ElementId>, label: String, primary: bool, disabled: bool) -> Stateful<Div> {
    let fill = if primary && !disabled { PRIMARY } else { BUTTON };
    let base = Hsla::from(rgb(fill));
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .min_h(px(48.))
        .px(px(12.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .bg(base)
        .when(disabled, |d| d.text_color(Hsla::from(rgb(TEXT)).opacity(0.5)))
        .when(!disabled, |d| {
            d.cursor_pointer()
                .hover(move |s| s.bg(lighten(base, 0.12)))
                .active(move |s| s.bg(darken(base, 0.15)))
        })
}

/// The Graffitty logo from the app's assets (a bare file name would parse
/// as a URL and go to the HTTP client).
fn logo() -> Img {
    img(ImageSource::Resource(Resource::Embedded("graffitty-logo.webp".into())))
}

/// Color.lightened / darkened.
fn lighten(color: Hsla, amount: f32) -> Hsla {
    let rgb = color.to_rgb();
    Hsla::from(Rgba { r: rgb.r + (1. - rgb.r) * amount, g: rgb.g + (1. - rgb.g) * amount, b: rgb.b + (1. - rgb.b) * amount, a: rgb.a })
}
fn darken(color: Hsla, amount: f32) -> Hsla {
    let rgb = color.to_rgb();
    Hsla::from(Rgba { r: rgb.r * (1. - amount), g: rgb.g * (1. - amount), b: rgb.b * (1. - amount), a: rgb.a })
}

/// ServerCard._style_action: distinct hover and press feedback for the card and its menu rows.
fn card_action(id: impl Into<ElementId>, disabled: bool) -> Stateful<Div> {
    card_action_tinted(id, disabled, 0xffffff18)
}

fn card_action_tinted(id: impl Into<ElementId>, disabled: bool, hover: u32) -> Stateful<Div> {
    div()
        .id(id)
        .rounded(px(6.))
        .when(!disabled, |d| d.cursor_pointer().hover(|s| s.bg(rgba(hover))).active(|s| s.bg(rgba(0xffffff48))))
}

/// The outline of the control under the keyboard. It lies over the control, so nothing moves.
fn ring(control: Stateful<Div>, editor: &Editor, id: Control) -> Stateful<Div> {
    if editor.control != Some(id) {
        return control;
    }
    let place = editor.control_box.clone();
    control.relative().child(
        div().absolute().inset_0().rounded(px(8.)).border_2().border_color(rgb(0xc6a0f6))
            .child(canvas(move |b, _, _| place.set(b), |_, _, _, _| {}).absolute().inset_0()),
    )
}

/// ScrollContainer follow_focus: a field that takes focus, or the form
/// shrinking under the on-screen keyboard, scrolls the focused field into
/// view. Only on those changes, so the user can still scroll it away.
fn follow_focus(editor: &Editor, lists: &crate::elastic::Lists) -> impl IntoElement {
    // Save and Back stay below the scrolled part.
    let control = Control::ALL.iter().position(|c| Some(*c) == editor.control && !matches!(c, Control::Save | Control::Back));
    let list = editor.choosing.map(|index| (editor.fields.len() + Control::ALL.len() + index, editor.options_box.clone()));
    let focus = list.or_else(|| editor.focus.map(|index| (index, editor.boxes[index].clone())))
        .or_else(|| control.map(|i| (editor.fields.len() + i, editor.control_box.clone())));
    reveal_focus(lists.get("server-form", false).handle().clone(), focus, editor.followed.clone())
}

/// ConnectionPage.reveal_focus inside `handle`'s list: `focus` (a field's
/// index and box) scrolls into view when it takes focus or the list's
/// height changes (the keyboard); `followed` remembers the last of those.
fn reveal_focus(handle: ScrollHandle, focus: Option<(usize, Rc<Cell<Bounds<Pixels>>>)>, followed: Rc<Cell<Option<(usize, Pixels)>>>) -> impl IntoElement {
    canvas(
        move |_, window, _| {
            let Some((index, field)) = focus else {
                followed.set(None);
                return;
            };
            let view = handle.bounds();
            let field = field.get();
            if view.size.height <= px(0.) || field.size.height <= px(0.) || followed.get() == Some((index, view.size.height)) {
                return;
            }
            followed.set(Some((index, view.size.height)));
            let margin = px(12.);
            let offset = handle.offset();
            let shift = if field.bottom() + margin > view.bottom() {
                field.bottom() + margin - view.bottom()
            } else if field.top() - margin < view.top() {
                field.top() - margin - view.top()
            } else {
                return;
            };
            let y = (offset.y - shift).min(px(0.)).max(-handle.max_offset().y);
            if y != offset.y {
                handle.set_offset(point(offset.x, y));
                // A refresh now would end with this frame, drawn already.
                window.on_next_frame(|window, _| window.refresh());
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_0()
}

/// The default LineEdit: a dark fill, radius 3, 48 tall here, with a 2 pt
/// accent ring while focused. SecretInput's eye, inside the field at its
/// right edge: "Show password" masks, "Hide password" shows. The caller
/// toggles on press and stops the press there, so the field's focus and
/// caret stay put.
pub(crate) fn eye(id: impl Into<ElementId>, revealed: bool, tip: String) -> Stateful<Div> {
    div()
        .id(id)
        .w(px(32.))
        .h_full()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .child(svg().path(if revealed { "eye-off.svg" } else { "eye.svg" }).size(px(20.)).text_color(gpui::white()))
        .tooltip(move |_, cx| cx.new(|_| TooltipText(tip.clone().into())).into())
}

/// The eye's tooltip for a field `revealed` or not.
fn eye_tip(revealed: bool) -> &'static str {
    if revealed { "Hide password" } else { "Show password" }
}

/// A line edit's text size and line box, in points. The line box leaves room
/// for descenders and taller fallback glyphs (Korean, accented French) in the
/// typed text, a mask and the placeholder, focused or not.
const FIELD_TEXT_SIZE: f32 = 16.;
const FIELD_LINE_HEIGHT: f32 = 26.;
/// A line edit's height and its focus border.
const FIELD_HEIGHT: f32 = 48.;
const FIELD_BORDER: f32 = 2.;

/// The byte of `text` under a point in a [`line_edit`].
pub(crate) fn line_hit(text: &str, secret: bool, scroll: &Rc<Cell<f32>>, bounds: &Rc<Cell<Bounds<Pixels>>>) -> Hit {
    let (text, scroll, bounds) = (text.to_owned(), scroll.clone(), bounds.clone());
    Rc::new(move |at, window| {
        let x = at.x - bounds.get().left() + px(scroll.get());
        let shown = if secret { "•".repeat(text.chars().count()) } else { text.clone() };
        let byte = browser::field_line(&shown, Default::default(), px(FIELD_TEXT_SIZE), true, window).closest_index_for_x(x);
        if secret { text.char_indices().nth(byte / '•'.len_utf8()).map_or(text.len(), |(i, _)| i) } else { byte }
    })
}

pub(crate) fn line_edit(
    id: impl Into<ElementId>,
    field: &Field,
    placeholder: String,
    secret: bool,
    focused: bool,
    scroll: &Rc<Cell<f32>>,
    bounds: &Rc<Cell<Bounds<Pixels>>>,
    window: &Window,
) -> Stateful<Div> {
    let shown = if secret {
        // SecretInput: one bullet per character, the caret in step.
        let mask = |at: usize| field.text[..at].chars().count() * '•'.len_utf8();
        Field { text: "•".repeat(field.text.chars().count()), anchor: mask(field.anchor), caret: mask(field.caret), marked: None }
    } else {
        field.clone()
    };
    // Reserve the same space for descenders and fallback fonts on every focus change.
    let size = px(FIELD_TEXT_SIZE);
    let line_height = px(FIELD_LINE_HEIGHT);
    let text = if focused {
        // Keep the caret and IME bounds even when the placeholder is visible.
        browser::field_text(&shown, scroll, bounds, size, true, window)
    } else {
        // The next click needs to know where this text is.
        let (bounds, scroll) = (bounds.clone(), scroll.clone());
        div().relative().flex_1().min_w_0().overflow_hidden()
            .child(div().absolute().top_0().left_0().whitespace_nowrap().child(shown.text))
            .child(canvas(move |b, _, _| { bounds.set(b); scroll.set(0.); }, |_, _, _, _| {}).absolute().inset_0())
    }
    .h(line_height)
    .line_height(line_height)
    .text_size(size)
    .font_family(crate::pane_header::TITLE_FONT)
    .font_weight(FontWeight::SEMIBOLD)
    .when(field.text.is_empty(), |line| {
        line.child(div().absolute().top_0().left(px(2.)).whitespace_nowrap()
            .text_color(Hsla::from(rgb(TEXT)).opacity(0.6)).child(placeholder))
    });
    #[cfg(any(target_os = "ios", target_os = "android"))]
    let text = {
        let rect = bounds.clone();
        div().relative().flex_1().min_w_0().h_full().overflow_hidden().flex().items_center().child(text)
            .child(canvas(move |b, w, _| rect.set(b.intersect(&w.content_mask().bounds)), |_, _, _, _| {}).absolute().inset_0())
    };
    div()
        .id(id)
        .h(px(FIELD_HEIGHT))
        .px(px(8.))
        .flex()
        .items_center()
        .rounded(px(3.))
        .bg(rgba(0x1a1a1a99))
        .border(px(FIELD_BORDER))
        .border_color(if focused { Hsla::from(rgb(ACCENT)) } else { gpui::transparent_black() })
        .cursor_text()
        .child(text)
}

impl Chooser {
    fn card(&self, index: usize, entry: &SavedConnection, floating: bool, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let (state, status) = self.state(entry, cx);
        let (_, color) = card_state(state);
        let busy = matches!(state, "connecting" | "authenticating");
        // ServerCard.update_identity: the name, else user@host.
        let mut heading = sessions_list::display_name(&entry.name, &entry.hostname, &entry.url);
        if entry.name.trim().is_empty() && !entry.username.is_empty() {
            heading = format!("{}@{heading}", entry.username);
        }
        let platform = if matches!(entry.platform.as_str(), "macos" | "windows" | "linux") {
            format!("os-{}.svg", entry.platform)
        } else {
            "monitor.svg".into()
        };
        let marker = if busy {
            static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
            let turn = START.get_or_init(std::time::Instant::now).elapsed().as_secs_f32() % 2. / 2.;
            svg()
                .path("loader-circle.svg")
                .size(px(14.))
                .text_color(rgb(color))
                .with_transformation(gpui::Transformation::rotate(gpui::radians(turn * std::f32::consts::TAU)))
                .into_any_element()
        } else {
            div().size(px(8.)).rounded(px(4.)).bg(rgb(color)).into_any_element()
        };
        // ServerCard.select's accessible name: name, address and status.
        let address = display_address(&entry.url);
        #[cfg(all(any(target_os = "macos", target_os = "ios", target_os = "android", windows), feature = "e2e"))]
        let address = crate::e2e::staged_address(&entry.url).unwrap_or(address);
        let name = format!("{heading}\n{address}\n{status}");
        let more = self.more[index].clone();
        let bounds = self.cards[index].clone();
        let menu_open = !floating && self.menu == Some(index);
        let row = div()
            .w_full()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                card_action(("server-select", index), busy)
                    .when(!floating && self.focused_card(&entry.url, false), |d| d.border_2().border_color(rgb(0xc6a0f6)))
                    .role(Role::Button)
                    .aria_label(name)
                    .flex_1()
                    .min_w_0()
                    .min_h(px(76.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div()
                            .size(px(56.))
                            .flex_none()
                            .p(px(8.))
                            .rounded(px(8.))
                            .bg(rgb(0x513375))
                            .child(svg().path(platform).size_full().text_color(gpui::white())),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(div().text_size(px(20.)).truncate().child(heading))
                            // ServerCard: a long status or error wraps inside the card.
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(div().flex_none().child(marker))
                                    .child(div().flex_1().min_w_0().text_size(px(14.)).text_color(rgb(color)).child(status)),
                            )
                            .child(div().text_size(px(16.)).text_color(rgb(0xc4c5cc)).child(address)),
                    )
                    .when(!floating, |d| {
                        d.on_mouse_down(MouseButton::Left, cx.listener(move |ui, e: &MouseDownEvent, _, cx| ui.arm(index, e.position, cx)))
                            .when(!busy, |d| {
                                // Releasing after a drag must not open the server; a
                                // press that never lifted the card is a tap.
                                d.on_click(cx.listener(move |ui, _, window, cx| {
                                    if ui.reorder.as_ref().is_none_or(|r| r.phase == Phase::Armed) {
                                        ui.reorder = None;
                                        ui.open(index, false, window, cx);
                                    }
                                }))
                            })
                    }),
            )
            .child(
                card_action_tinted(("server-more", index), false, if menu_open { 0xc6a0f661 } else { 0xffffff18 })
                    .when(!floating && self.focused_card(&entry.url, true), |d| d.border_2().border_color(rgb(0xc6a0f6)))
                    .when(menu_open, |button| button.bg(rgba(0xc6a0f64d)))
                    .role(Role::Button)
                    .aria_label(self.label("Server actions", cx))
                    .w(px(44.))
                    .h(px(48.))
                    .flex_none()
                    .relative()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(!floating, |d| {
                        d.child(canvas(move |b, _, _| more.set(b), |_, _, _, _| {}).absolute().inset_0())
                    })
                    .child(svg().path("ellipsis-vertical.svg").size(px(20.)).text_color(rgb(TEXT)))
                    .tooltip({
                        let text = self.label("Server actions", cx);
                        move |_, cx| cx.new(|_| TooltipText(text.clone().into())).into()
                    })
                    .when(!floating, |d| {
                        d.on_click(cx.listener(move |ui, _, _, cx| {
                            ui.toggle_actions(index, cx);
                            cx.notify();
                        }))
                    }),
            );
        // ServerCard.content: the row, then any SSH prompt and connection log.
        div()
            .id(("server-card", index))
            .relative()
            .when(!floating, |d| {
                d.child(canvas(move |b, _, _| bounds.set(b), |_, _, _, _| {}).absolute().inset_0())
            })
            .w_full()
            .p(px(12.))
            .rounded(px(8.))
            .bg(rgb(0x24252b))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(row)
            .children(self.ssh_prompt_box(index, &entry.url, window, cx))
            .children(self.ssh_log_view(index, &entry.url, cx))
    }

    /// The focused SSH answer's card index and field box.
    fn ssh_answer_box(&self) -> Option<(usize, Rc<Cell<Bounds<Pixels>>>)> {
        let url = self.ssh_focus.as_deref().filter(|_| self.editor.is_none())?;
        let ssh = self.ssh.get(url).filter(|s| !s.prompt.is_empty())?;
        let index = self.entries.iter().position(|entry| entry.url == url)?;
        Some((index, ssh.bounds.clone()))
    }

    /// DesktopServers._ssh_prompt_changed's box: SshPromptLabel, a secret
    /// answer, Cancel and Continue.
    fn ssh_prompt_box(&self, index: usize, url: &str, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ssh = self.ssh.get(url).filter(|s| !s.prompt.is_empty())?;
        let locale = graffitty_client_core::localization::effective(None, &cx.global::<language::Preference>().0);
        let question = ssh_tunnel::prompt_text(&ssh.prompt, locale);
        let focused = self.ssh_focus.as_deref() == Some(url) && self.editor.is_none();
        let square = |id: (&'static str, usize), icon: &'static str, fill: u32, tip: String| {
            let base = Hsla::from(rgb(fill));
            div()
                .id(id)
                .role(Role::Button)
                .aria_label(tip.clone())
                .w(px(44.))
                .h(px(42.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                .bg(base)
                .cursor_pointer()
                .hover(move |s| s.bg(lighten(base, 0.12)))
                .active(move |s| s.bg(darken(base, 0.15)))
                .child(svg().path(icon).size(px(20.)).text_color(gpui::white()))
                .tooltip(move |_, cx| cx.new(|_| TooltipText(tip.clone().into())).into())
        };
        let field_url = url.to_owned();
        let eye_url = url.to_owned();
        let cancel_url = url.to_owned();
        let submit_url = url.to_owned();
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(div().w_full().child(question.clone()))
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(
                            text_box::mouse(
                                line_edit(("server-ssh-answer", index), &ssh.answer, String::new(), !ssh.revealed, focused, &ssh.scroll, &ssh.bounds, window),
                                Typing::SshAnswer(url.to_owned()),
                                Some(&ssh.answer),
                                !ssh.revealed,
                                line_hit(&ssh.answer.text, !ssh.revealed, &ssh.scroll, &ssh.bounds),
                                cx,
                            )
                                .h(px(42.))
                                .flex_1()
                                // SshPromptLabel: the field is named by its question.
                                .role(if ssh.revealed { Role::TextInput } else { Role::PasswordInput })
                                .aria_label(question.clone())
                                .on_mouse_down(MouseButton::Left, cx.listener(move |ui, _, _, cx| {
                                    ui.card_focus = None;
                                    ui.ssh_focus = Some(field_url.clone());
                                    cx.notify();
                                }))
                                .child(eye(("server-ssh-eye", index), ssh.revealed, self.label(eye_tip(ssh.revealed), cx)).on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |ui, _, _, cx| {
                                        cx.stop_propagation();
                                        if let Some(ssh) = ui.ssh.get_mut(&eye_url) {
                                            ssh.revealed = !ssh.revealed;
                                        }
                                        cx.notify();
                                    }),
                                )),
                        )
                        .child(
                            square(("server-ssh-cancel", index), "x.svg", DANGER, self.label("Cancel", cx))
                                .on_click(cx.listener(move |ui, _, window, cx| ui.ssh_cancel(&cancel_url, window, cx))),
                        )
                        .child(
                            square(("server-ssh-submit", index), "enter.svg", PRIMARY, self.label("Continue", cx))
                                .on_click(cx.listener(move |ui, _, window, cx| ui.ssh_answer(&submit_url, window, cx))),
                        ),
                )
                .into_any_element(),
        )
    }

    /// SshConnectionLog: a folded "Connection log" that opens on the CLI's
    /// lines in a selectable monospace view, at most 180 tall, following the end.
    fn ssh_log_view(&self, index: usize, url: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let log = self.ssh_logs.get(url).filter(|l| !l.text.is_empty())?;
        let open = log.open;
        let toggle_url = url.to_owned();
        let header = div()
            .id(("server-ssh-log", index))
            .h(px(34.))
            .px(px(7.))
            .flex()
            .items_center()
            .gap(px(6.))
            .rounded(px(6.))
            .when(open, |d| d.rounded_b_none())
            .bg(rgb(0x2e2c34))
            .hover(|s| s.bg(rgb(0x37333f)))
            .cursor_pointer()
            .text_size(px(14.))
            .child(
                svg()
                    .path("chevron-up.svg")
                    .size(px(14.))
                    .text_color(rgb(TEXT))
                    .with_transformation(gpui::Transformation::rotate(gpui::radians(if open { std::f32::consts::PI } else { std::f32::consts::FRAC_PI_2 }))),
            )
            .child(self.label("Connection log", cx))
            .on_click(cx.listener(move |ui, _, _, cx| {
                if let Some(log) = ui.ssh_logs.get_mut(&toggle_url) {
                    log.open = !log.open;
                    if !log.open {
                        log.menu = None;
                        log.focused = false;
                        log.drag_at = None;
                        log.selectable.release();
                    }
                    log.scroll.handle().scroll_to_bottom();
                }
                cx.notify();
            }));
        let body = open.then(|| {
            #[cfg(target_os = "android")]
            if self.menu.is_none() && self.editor.is_none() && self.removing.is_none()
                && self.codes.is_empty() && self.reorder.is_none()
                && !self.home.as_ref().is_some_and(home::Home::list_obscured)
            {
                return div().id(("server-ssh-log-body", index))
                    .h(px(180.)).p(px(10.)).rounded_b(px(6.)).bg(rgb(0x19191e))
                    .child(crate::selectable::android::reader("ssh", log.text.clone(), true));
            }
            let mut styled = StyledText::new(log.text.clone());
            if let Some(range) = log.selectable.selected(&log.text) {
                styled = styled.with_highlights([(
                    range,
                    HighlightStyle { background_color: Some(rgb(0x68408d).into()), ..Default::default() },
                )]);
            }
            let layout = styled.layout().clone();
            let index_for: Rc<dyn Fn(Point<Pixels>) -> usize> =
                Rc::new(move |at: Point<Pixels>| layout.index_for_position(at).unwrap_or_else(|i| i));
            let text: Rc<str> = log.text.as_str().into();
            let (down_text, moved_text, outside_text, right_text) = (text.clone(), text.clone(), text.clone(), text);
            let (index_down, index_moved, index_outside) = (index_for.clone(), index_for.clone(), index_for);
            let (down_url, moved_url, up_url, up_out_url, outside_url, right_url) = (
                url.to_owned(),
                url.to_owned(),
                url.to_owned(),
                url.to_owned(),
                url.to_owned(),
                url.to_owned(),
            );
            let owner = cx.weak_entity();
            let drag_at = log.drag_at;
            let drag_outside = canvas(
                |_, _, _| (),
                move |_, _, window, _| {
                    if let Some(at) = drag_at {
                        let owner = owner.clone();
                        let url = outside_url.clone();
                        let index = index_outside.clone();
                        window.on_next_frame(move |window, cx| {
                            let _ = owner.update(cx, |ui, cx| {
                                let visible = window.is_window_active() && ui.list_shown();
                                let Some(log) = ui.ssh_logs.get_mut(&url).filter(|l| l.drag_at == Some(at)) else { return };
                                if !visible || !log.open || !log.focused {
                                    log.selectable.release();
                                    log.drag_at = None;
                                    return;
                                }
                                if !log.selectable.drag_frame(log.scroll.handle(), at, &log.text, index(at)) {
                                    log.drag_at = None;
                                }
                                cx.notify();
                            });
                        });
                    }
                    let dragger = owner.clone();
                    let url = outside_url.clone();
                    let text = outside_text.clone();
                    let index_for = index_outside.clone();
                    window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                        if phase != DispatchPhase::Bubble || e.pressed_button != Some(MouseButton::Left) {
                            return;
                        }
                        let _ = dragger.update(cx, |ui, cx| {
                            if ui
                                .ssh_logs
                                .get_mut(&url)
                                .is_some_and(|log| {
                                        let dragging = log.selectable.drag(&text, index_for(e.position));
                                        log.drag_at = dragging.then_some(e.position);
                                        dragging
                                    })
                            {
                                cx.notify();
                            }
                        });
                    });
                },
            )
            .absolute()
            .inset_0();
            div()
                .id(("server-ssh-log-body", index))
                .max_h(px(180.))
                .overflow_y_scroll()
                .track_scroll(log.scroll.handle())
                .p(px(10.))
                .rounded_b(px(6.))
                .bg(rgb(0x19191e))
                .font_family(if cfg!(target_os = "macos") { "Menlo" } else if cfg!(windows) { "Consolas" } else { "DejaVu Sans Mono" })
                .text_size(px(13.))
                .line_height(px(19.))
                .text_color(rgb(0xdad6e2))
                .child(
                    div()
                        .id(("server-ssh-log-text", index))
                        .relative()
                        .w_full()
                        .cursor(CursorStyle::IBeam)
                        .whitespace_normal()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |ui, e: &MouseDownEvent, _, cx| {
                                for other in ui.ssh_logs.values_mut() {
                                    other.focused = false;
                                    other.menu = None;
                                }
                                ui.ssh_focus = None;
                                if let Some(log) = ui.ssh_logs.get_mut(&down_url) {
                                    log.focused = true;
                                    log.selectable.mouse_press(&down_text, index_down(e.position), e);
                                }
                                cx.stop_propagation();
                                cx.notify();
                            }),
                        )
                        .on_mouse_move(cx.listener(move |ui, e: &MouseMoveEvent, _, cx| {
                            if e.pressed_button == Some(MouseButton::Left)
                                && ui
                                    .ssh_logs
                                    .get_mut(&moved_url)
                                    .is_some_and(|log| {
                                        let dragging = log.selectable.drag(&moved_text, index_moved(e.position));
                                        log.drag_at = dragging.then_some(e.position);
                                        dragging
                                    })
                            {
                                cx.stop_propagation();
                                cx.notify();
                            }
                        }))
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(move |ui, _, _, cx| {
                                if let Some(log) = ui.ssh_logs.get_mut(&up_url) {
                                    log.selectable.release();
                                    log.drag_at = None;
                                }
                                cx.stop_propagation();
                            }),
                        )
                        .on_mouse_up_out(
                            MouseButton::Left,
                            cx.listener(move |ui, _, _, _| {
                                if let Some(log) = ui.ssh_logs.get_mut(&up_out_url) {
                                    log.selectable.release();
                                    log.drag_at = None;
                                }
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |ui, e: &MouseDownEvent, window, cx| {
                                for other in ui.ssh_logs.values_mut() {
                                    other.focused = false;
                                    other.menu = None;
                                }
                                if let Some(log) = ui.ssh_logs.get_mut(&right_url) {
                                    log.focused = true;
                                }
                                let items = vec![
                                    context_menu::action(0, ui.label("Copy", cx), !right_text.is_empty()),
                                    context_menu::action(1, ui.label("Select All", cx), true),
                                ];
                                let native = (!cx.has_global::<context_menu::InAppMenus>())
                                    .then(|| window.popup_native_menu(e.position, items))
                                    .flatten();
                                if let Some(chosen) = native {
                                    let url = right_url.clone();
                                    let text = right_text.clone();
                                    cx.spawn(async move |this, cx| {
                                        if let Some(tag) = chosen.await.ok().flatten() {
                                            let _ = this.update(cx, |ui, cx| {
                                                ui.ssh_log_menu_choice(&url, tag == 0, &text, cx);
                                                cx.notify();
                                            });
                                        }
                                    })
                                    .detach();
                                } else if let Some(log) = ui.ssh_logs.get_mut(&right_url) {
                                    log.menu = Some(e.position);
                                }
                                cx.stop_propagation();
                                cx.notify();
                            }),
                        )
                        .child(styled)
                        .child(drag_outside),
                )
                .child(crate::elastic::bar(log.scroll.clone()))
        });
        Some(div().flex().flex_col().child(header).children(body).into_any_element())
    }

    /// Fallback Copy / Select All menu for an SSH connection log when native
    /// popup menus are unavailable.
    fn ssh_log_menu_view(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (url, at, text) = self
            .ssh_logs
            .iter()
            .find_map(|(url, log)| log.open.then_some(log.menu).flatten().map(|at| (url.clone(), at, log.text.clone())))?;
        let viewport = window.viewport_size();
        let x = f32::from(at.x).clamp(8., (f32::from(viewport.width) - 168.).max(8.));
        let y = f32::from(at.y).clamp(8., (f32::from(viewport.height) - 92.).max(8.));
        let copy_disabled = text.is_empty();
        let copy_url = url.clone();
        let copy_text = text.clone();
        let select_url = url;
        let select_text = text;
        Some(
            div()
                .id("server-ssh-log-menu-backdrop")
                .absolute()
                .inset_0()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|ui, _, _, cx| {
                        ui.close_ssh_log_menus();
                        cx.stop_propagation();
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|ui, _, _, cx| {
                        ui.close_ssh_log_menus();
                        cx.stop_propagation();
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .id("server-ssh-log-menu")
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .min_w(px(150.))
                        .p(px(4.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(rgb(0x414853))
                        .bg(rgb(0x242830))
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .id("server-ssh-log-menu-copy")
                                .px(px(10.))
                                .py(px(6.))
                                .rounded(px(6.))
                                .text_size(px(14.))
                                .text_color(if copy_disabled { rgb(0x838c99) } else { rgb(0xeef2f8) })
                                .when(!copy_disabled, |d| {
                                    d.cursor_pointer()
                                        .hover(|s| s.bg(rgb(0x343b46)))
                                        .on_click(cx.listener(move |ui, _, _, cx| {
                                            ui.close_ssh_log_menus();
                                            ui.ssh_log_menu_choice(&copy_url, true, &copy_text, cx);
                                            cx.notify();
                                        }))
                                })
                                .child(self.label("Copy", cx)),
                        )
                        .child(
                            div()
                                .id("server-ssh-log-menu-select-all")
                                .px(px(10.))
                                .py(px(6.))
                                .rounded(px(6.))
                                .text_size(px(14.))
                                .text_color(rgb(0xeef2f8))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgb(0x343b46)))
                                .on_click(cx.listener(move |ui, _, _, cx| {
                                    ui.close_ssh_log_menus();
                                    ui.ssh_log_menu_choice(&select_url, false, &select_text, cx);
                                    cx.notify();
                                }))
                                .child(self.label("Select All", cx)),
                        ),
                )
                .into_any_element(),
        )
    }

    /// Whether Disconnect has something to end. The phone's list can also give
    /// up on a server that is offline, still connecting or asking to sign in.
    fn can_disconnect(&self, url: &str, state: &str, cx: &App) -> bool {
        self.current(url, cx) || crate::background_servers::find(url, cx).is_some() || self.is_home() && ends_on_phone(state)
    }

    fn focused_card(&self, url: &str, more: bool) -> bool {
        self.menu.is_none() && self.card_focus.as_ref().is_some_and(|(u, m)| u == url && *m == more)
    }

    fn enabled_actions(&self, index: usize, cx: &App) -> Vec<&'static str> {
        let Some(entry) = self.entries.get(index) else { return vec![] };
        let (state, _) = self.state(entry, cx);
        let mut actions = Vec::new();
        if !matches!(state, "connecting" | "authenticating") {
            actions.push("server-action");
            if !self.is_home() { actions.push("server-new-window"); }
        }
        actions.push("server-edit");
        if self.can_disconnect(&entry.url, state, cx) { actions.push("server-disconnect"); }
        if self.saved.contains(&entry.url) { actions.push("server-remove"); }
        actions
    }

    fn toggle_actions(&mut self, index: usize, cx: &App) {
        self.menu = (self.menu != Some(index)).then_some(index);
        self.ssh_focus = None;
        self.card_focus = self.entries.get(index).map(|e| (e.url.clone(), true));
        self.menu_focus = self.enabled_actions(index, cx).first().copied();
    }

    fn card_key(&mut self, k: &Keystroke, held: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if k.modifiers.control || k.modifiers.platform || k.modifiers.alt { return false; }
        let key = k.key.as_str();
        let activate = matches!(key, "enter" | "space");
        let back = key == "up" || (key == "tab" && k.modifiers.shift);
        if let Some(index) = self.menu {
            let actions = self.enabled_actions(index, cx);
            let selected = self.menu_focus.filter(|id| actions.contains(id));
            if matches!(key, "up" | "down" | "tab") {
                self.menu_focus = cycle_focus(&actions, selected.as_ref(), back);
            } else if activate && !held {
                match selected {
                    Some("server-action") => self.open(index, false, window, cx),
                    Some("server-new-window") => self.open(index, true, window, cx),
                    Some("server-edit") => self.edit(self.entries.get(index).cloned(), true, cx),
                    Some("server-disconnect") => self.disconnect(index, window, cx),
                    Some("server-remove") => {
                        self.menu = None;
                        self.removing = self.entries.get(index).cloned();
                        self.remove_selected = false;
                    }
                    _ => {}
                }
            }
        } else if key == "tab" {
            #[derive(Clone, PartialEq)]
            enum Stop { Card(String, bool), Answer(String) }
            let mut stops = vec![];
            for entry in &self.entries {
                if !matches!(self.state(entry, cx).0, "connecting" | "authenticating") {
                    stops.push(Stop::Card(entry.url.clone(), false));
                }
                if self.ssh.get(&entry.url).is_some_and(|ssh| !ssh.prompt.is_empty()) {
                    stops.push(Stop::Answer(entry.url.clone()));
                }
                stops.push(Stop::Card(entry.url.clone(), true));
            }
            stops.push(Stop::Card(ADD_SERVER.into(), false));
            let current = self.ssh_focus.take().map(Stop::Answer)
                .or_else(|| self.card_focus.take().map(|(url, more)| Stop::Card(url, more)));
            self.card_focus = None;
            match cycle_focus(&stops, current.as_ref(), back) {
                Some(Stop::Answer(url)) => self.ssh_focus = Some(url),
                Some(Stop::Card(url, more)) => self.card_focus = Some((url, more)),
                None => {}
            }
        } else if activate && self.focused_card(ADD_SERVER, false) {
            if !held { self.edit(None, true, cx); }
        } else if activate && let Some((url, more)) = &self.card_focus
            && let Some(index) = self.entries.iter().position(|e| e.url == *url) {
            if !held {
                if *more { self.toggle_actions(index, cx); } else { self.open(index, false, window, cx); }
            }
        } else { return false; }
        cx.stop_propagation();
        cx.notify();
        true
    }

    /// ServerCard.show_actions: the popup under the More button.
    fn actions(&self, index: usize, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let entry = self.entries.get(index)?;
        let (state, _) = self.state(entry, cx);
        let (action, _) = card_state(state);
        let busy = matches!(state, "connecting" | "authenticating");
        let width = (f32::from(window.viewport_size().width) - 24.).min(300.);
        let anchor = self.more[index].get();
        let at = point(anchor.right() - px(width), anchor.bottom());
        let current = self.can_disconnect(&entry.url, state, cx);
        let removable = self.saved.contains(&entry.url);
        let row = |id: &'static str, label: String, disabled: bool| {
            card_action(id, disabled)
                .when(!disabled && self.menu_focus == Some(id), |d| d.border_2().border_color(rgb(0xc6a0f6)))
                .h(px(48.))
                .px(px(10.))
                .flex()
                .items_center()
                .overflow_hidden()
                .whitespace_nowrap()
                .when(disabled, |d| d.text_color(Hsla::from(rgb(TEXT)).opacity(0.5)))
                .child(label)
        };
        let menu = div()
            .id("server-actions")
            .occlude()
            .w(px(width))
            .p(px(6.))
            .rounded(px(10.))
            .bg(rgb(0x292a30))
            .flex()
            .flex_col()
            .gap(px(2.))
            .text_color(rgb(TEXT))
            .child(row("server-action", self.label(action, cx), busy).when(!busy, |d| {
                d.on_click(cx.listener(move |ui, _, window, cx| ui.open(index, false, window, cx)))
            }))
            .when(!self.is_home(), |d| {
                d.child(row("server-new-window", self.label("Open in new window", cx), busy).when(!busy, |d| {
                    d.on_click(cx.listener(move |ui, _, window, cx| ui.open(index, true, window, cx)))
                }))
            })
            .child(row("server-edit", self.label("Edit", cx), false).on_click(cx.listener(move |ui, _, _, cx| {
                let entry = ui.entries.get(index).cloned();
                ui.edit(entry, true, cx);
            })))
            .child(row("server-disconnect", self.label("Disconnect", cx), !current).when(current, |d| {
                d.on_click(cx.listener(move |ui, _, window, cx| ui.disconnect(index, window, cx)))
            }))
            .child(
                row("server-remove", self.label("Remove", cx), !removable)
                    .when(removable, |d| d.text_color(rgb(DANGER)))
                    .justify_between()
                    .child(svg().path("trash-2.svg").size(px(16.)).text_color(if removable { rgb(DANGER).into() } else { Hsla::from(rgb(TEXT)).opacity(0.5) }))
                    .when(removable, |d| {
                        d.on_click(cx.listener(move |ui, _, _, cx| {
                            ui.menu = None;
                            ui.removing = ui.entries.get(index).cloned();
                            ui.remove_selected = false;
                            cx.notify();
                        }))
                    }),
            )
            .on_mouse_down_out(cx.listener(move |ui, event: &MouseDownEvent, _, cx| {
                // The opener handles this click on release.
                if event.button == MouseButton::Left && anchor.contains(&event.position) {
                    return;
                }
                ui.menu = None;
                cx.notify();
            }));
        Some(deferred(anchored().position(at).snap_to_window_with_margin(px(8.)).child(menu)).into_any_element())
    }

    /// ServerReorder._press: a mouse press on the card arms a drag. A press
    /// replaces an armed one whose release went elsewhere, so the slop counts
    /// from this press: taps in a row never lift the card.
    fn arm(&mut self, index: usize, at: Point<Pixels>, cx: &mut Context<Self>) {
        let idle = self.reorder.as_ref().is_none_or(|r| r.phase == Phase::Armed && r.contact.is_none());
        // With touch controls a finger arms instead ([`Self::reorder_touch`]).
        if idle && index < self.saved.len() && self.editor.is_none() && !crate::touch::touch_controls() {
            self.reorder = Some(Reorder::armed(index, (f32::from(at.x), f32::from(at.y))));
            // The window-wide motion and release handlers come with the next frame.
            cx.notify();
        }
    }

    /// ServerReorder._lift: the card leaves the list and a gap takes its place.
    fn lift(&mut self) {
        let Some(r) = self.reorder.as_mut() else { return };
        let bounds = self.cards.get(r.index).map(|b| b.get()).filter(|b| b.size.height > px(0.));
        let first = self.cards.first().map(|b| b.get());
        let (Some(bounds), Some(first)) = (bounds, first) else {
            self.reorder = None;
            return;
        };
        self.lists.get("server-rows", false).reset_elastic();
        r.phase = Phase::Dragging;
        r.home = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
        r.size = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        r.grab = (r.pointer.0 - r.home.0, r.pointer.1 - r.home.1);
        r.others = (0..self.entries.len()).filter(|i| *i != r.index).collect();
        r.heights = r.others.iter().map(|i| f32::from(self.cards[*i].get().size.height)).collect();
        r.slot = r.index;
        r.from_slot = r.index;
        let view = self.rows.bounds();
        r.content = if view.size.height > px(0.) {
            f32::from(view.origin.y)
        } else {
            f32::from(first.origin.y) - f32::from(self.rows.offset().y)
        };
        let now = std::time::Instant::now();
        r.started = now;
        self.tick = now;
        self.menu = None;
    }

    /// ServerReorder._moved.
    fn drag_move(&mut self, at: Point<Pixels>, held: bool, window: &Window, cx: &mut Context<Self>) {
        // A finger's drag follows its own contact.
        let Some(r) = self.reorder.as_mut().filter(|r| r.contact.is_none()) else { return };
        r.pointer = (f32::from(at.x), f32::from(at.y));
        if r.phase == Phase::Armed && !held {
            // Its release went elsewhere: only a held press lifts the card.
            self.reorder = None;
            cx.notify();
            return;
        }
        if r.phase == Phase::Armed {
            let (dx, dy) = (r.pointer.0 - r.origin.0, r.pointer.1 - r.origin.1);
            if dx.hypot(dy) > reorder::MOUSE_SLOP {
                self.lift();
                // ServerReorder._lift: the card lifts with a buzz.
                if self.reorder.as_ref().is_some_and(|r| r.phase == Phase::Dragging) {
                    window.haptic(gpui::Haptic::LongPress);
                }
            }
        }
        if self.reorder.as_ref().is_some_and(|r| r.phase == Phase::Dragging) {
            self.retarget();
            cx.notify();
        }
    }

    /// Neighbours keep their drawn place and glide to the new one.
    fn glide_from(&mut self, before: Vec<f32>, after: Vec<f32>) {
        let Some(r) = self.reorder.as_ref() else { return };
        for ((i, old), new) in r.others.iter().zip(before).zip(after) {
            *self.glide.entry(self.entries[*i].url.clone()).or_default() += old - new;
        }
    }

    fn retarget(&mut self) {
        let view = self.rows.bounds();
        let scroll = f32::from(self.rows.offset().y);
        let moved = self.reorder.as_mut().and_then(|r| {
            if view.size.height > px(0.) {
                r.content = f32::from(view.origin.y);
            }
            r.retarget(scroll, self.saved.len())
        });
        if let Some((before, after)) = moved {
            self.glide_from(before, after);
        }
    }

    /// ServerReorder._release: a lifted card settles; an armed press stays a click.
    fn drag_release(&mut self, cx: &mut Context<Self>) {
        match self.reorder.as_ref().filter(|r| r.contact.is_none()).map(|r| r.phase) {
            Some(Phase::Dragging) => self.settle(true),
            Some(Phase::Armed) => self.reorder = None,
            _ => {}
        }
        cx.notify();
    }

    /// ServerReorder._cancel: Escape or losing focus puts the card back.
    fn cancel_reorder(&mut self) -> bool {
        match self.reorder.as_ref().map(|r| r.phase) {
            Some(Phase::Armed) => self.reorder = None,
            Some(Phase::Dragging) => {
                let moved = self.reorder.as_mut().map(|r| {
                    let (before, _) = reorder::tops(&r.heights, r.size.1, r.slot);
                    r.slot = r.from_slot;
                    (before, reorder::tops(&r.heights, r.size.1, r.slot).0)
                });
                if let Some((before, after)) = moved {
                    self.glide_from(before, after);
                }
                self.settle(false);
            }
            _ => return false,
        }
        true
    }

    fn settle(&mut self, commit: bool) {
        let view = self.rows.bounds();
        let scroll = f32::from(self.rows.offset().y);
        let now = std::time::Instant::now();
        if let Some(r) = self.reorder.as_mut() {
            if view.size.height > px(0.) {
                r.content = f32::from(view.origin.y);
            }
            r.settle_from = r.drawn(scroll, now);
            r.contact = None;
            r.phase = Phase::Settling { commit };
            r.started = now;
        }
    }

    /// ServerReorder._land and _commit: save the order against the nearest
    /// neighbour; a failure leaves the list as it was.
    fn land(&mut self, cx: &mut Context<Self>) {
        let Some(r) = self.reorder.take() else { return };
        if r.phase != (Phase::Settling { commit: true }) || r.slot == r.from_slot {
            return;
        }
        let order = r.order();
        let urls: Vec<&str> = order.iter().take(self.saved.len()).map(|i| self.entries[*i].url.as_str()).collect();
        let endpoint = self.entries[r.index].url.clone();
        let Some((target, before)) = reorder::neighbour(&urls, r.slot, &endpoint) else { return };
        let target = target.to_string();
        match connections_path().and_then(|path| transport::reorder_connections(&path, &endpoint, &target, before)) {
            Ok(()) => {
                let current = self.parent.downcast::<Desktop>().and_then(|h| h.read(cx).ok()).and_then(|d| d.remote_url.clone());
                self.reload(current);
            }
            Err(_) => self.error = Some(self.label("Could not reorder servers.", cx)),
        }
    }

    /// ServerReorder._process: autoscroll, glide neighbours, finish a settle.
    fn reorder_tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = std::time::Instant::now();
        let dt = now.duration_since(self.tick).as_secs_f32().min(0.1);
        self.tick = now;
        if !window.is_window_active() {
            self.touches.clear();
            self.cancel_reorder();
        } else if !self.list_shown() {
            self.cancel_reorder();
        }
        let view = self.rows.bounds();
        if let Some(r) = self.reorder.as_mut()
            && view.size.height > px(0.)
        {
            r.content = f32::from(view.origin.y);
        }
        if let Some(r) = self.reorder.as_mut().filter(|r| r.phase == Phase::Dragging) {
            let (whole, carry) = reorder::autoscroll(
                r.pointer.1,
                f32::from(view.origin.y),
                f32::from(view.origin.y + view.size.height),
                r.scroll_carry,
                dt,
            );
            r.scroll_carry = carry;
            if whole != 0 {
                let mut offset = self.rows.offset();
                let max = self.rows.max_offset().y;
                offset.y = (offset.y - px(whole as f32)).clamp(-max, px(0.));
                self.rows.set_offset(offset);
            }
            self.retarget();
        }
        self.glide.retain(|_, offset| {
            *offset = reorder::decay(*offset, dt);
            *offset != 0.
        });
        if let Some(r) = self.reorder.as_ref()
            && matches!(r.phase, Phase::Settling { .. })
            && now.duration_since(r.started).as_secs_f32() >= reorder::SETTLE_TIME
        {
            self.land(cx);
        }
        if self.reorder.as_ref().is_some_and(|r| r.phase != Phase::Armed) || !self.glide.is_empty() {
            window.request_animation_frame();
        }
    }

    /// The lifted card, raised: lighter, accent edge, deep shadow.
    fn lifted(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.list_shown() {
            return None;
        }
        let r = self.reorder.as_ref().filter(|r| r.phase != Phase::Armed)?;
        let entry = self.entries.get(r.index)?;
        let ((x, y), scale) = r.drawn(f32::from(self.rows.offset().y), std::time::Instant::now());
        // Scaled about the grab point, as the card's pivot is.
        let (x, y) = (x + r.grab.0 * (1. - scale), y + r.grab.1 * (1. - scale));
        let card = self
            .card(r.index, entry, true, window, cx)
            .w(px(r.size.0 * scale))
            .h(px(r.size.1 * scale))
            .bg(lighten(rgb(0x24252b).into(), 0.06))
            .border_1()
            .border_color(rgb(ACCENT))
            .shadow(vec![BoxShadow {
                color: gpui::black().opacity(0.5),
                offset: point(px(0.), px(6.)),
                blur_radius: px(18.),
                spread_radius: px(0.),
                inset: false,
            }]);
        Some(div().absolute().left(px(x)).top(px(y)).child(card).into_any_element())
    }

    /// Pointer motion and release anywhere in the window drive the drag.
    fn reorder_capture(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.reorder.as_ref().filter(|r| r.contact.is_none())?;
        let ui = cx.entity().downgrade();
        Some(
            canvas(|_, _, _| (), move |_, _, window, _| {
                let motion = ui.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        let held = e.pressed_button == Some(MouseButton::Left);
                        let _ = motion.update(cx, |ui, cx| ui.drag_move(e.position, held, window, cx));
                    }
                });
                let release = ui.clone();
                window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && e.button == MouseButton::Left {
                        let _ = release.update(cx, |ui, cx| ui.drag_release(cx));
                    }
                });
            })
            .absolute()
            .size_full()
            .into_any_element(),
        )
    }

    fn list_page(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let connected = self.entries.iter().filter(|e| Self::is_connected(&e.url, cx)).count();
        let status = self.error.clone().unwrap_or_else(|| {
            // RemoteManager._update_landing_status.
            if self.is_home() && self.entries.is_empty() {
                return self.label("Connect to a computer running Graffitty.", cx);
            }
            self.label("%d of %d servers connected", cx).replacen("%d", &connected.to_string(), 1).replacen("%d", &self.entries.len().to_string(), 1)
        });
        let safe = if self.is_home() { home_safe_area(window.insets()) } else { gpui::Edges::default() };
        // ServerBrowserPage._fit_spacing: tight spacing in a short window.
        let compact = f32::from(safe_viewport_size(window.viewport_size(), &safe).height) <= 360.;
        let mut cards = div().w_full().flex().flex_col().gap(px(reorder::GAP));
        // While a card is lifted, a gap of its height travels to where it will land.
        let lifted = self.reorder.as_ref().filter(|r| r.phase != Phase::Armed);
        let order: Vec<Option<usize>> = match lifted {
            Some(r) => {
                let mut order: Vec<_> = r.others.iter().copied().map(Some).collect();
                order.insert(r.slot.min(order.len()), None);
                order
            }
            None => (0..self.entries.len()).map(Some).collect(),
        };
        for index in order {
            cards = match index {
                Some(index) => {
                    let entry = &self.entries[index];
                    let glide = self.glide.get(&entry.url).copied().unwrap_or(0.);
                    cards.child(self.card(index, entry, false, window, cx).relative().top(px(glide)))
                }
                None => cards.child(div().flex_none().h(px(lifted.map_or(0., |r| r.size.1)))),
            };
        }
        #[cfg(any(target_os = "ios", target_os = "android"))]
        if let Some(home) = self.home.as_ref() {
            let list = self.list_body(status, compact, cards, cx);
            return self.home_page(home, list, compact, &safe, window, cx);
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("server-brand")
                    .role(Role::Image)
                    .aria_label("Graffitty")
                    .h(px(76.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(logo().w(px(144.)).h(px(58.)).object_fit(ObjectFit::Contain)),
            )
            .child(self.list_body(status, compact, cards, cx))
            .child(
                div()
                    .p(px(if compact { 2. } else { 12. }))
                    .px(px(12.))
                    .flex()
                    .justify_end()
                    .child(page_button("done", self.label("Done", cx), false, false).on_click(|_, window, _| window.remove_window())),
            )
    }

    /// ServerBrowserPage's list: the status row with Connect all, the cards
    /// and "+ Add server".
    fn list_body(&self, status: String, compact: bool, cards: Div, cx: &mut Context<Self>) -> Div {
        div().flex_1().min_h_0().px(px(20.)).flex().justify_center().child(
            div()
                .w_full()
                .max_w(px(1000.))
                .flex()
                .flex_col()
                .gap(px(if compact { 2. } else { 14. }))
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        // Long status text wraps; Connect all keeps its width.
                        .child(div().flex_1().min_w_0().child(status))
                        .child(
                            // ConnectionPage.style_button: the label wraps inside
                            // the 112 pt button, which grows taller ("Tout connecter").
                            page_button("connect-all", String::new(), false, self.entries.is_empty())
                                .w(px(112.))
                                .py(px(4.))
                                .child(div().w_full().text_center().child(self.label("Connect all", cx)))
                                .when(!self.entries.is_empty(), |d| {
                                    d.on_click(cx.listener(|ui, _, window, cx| ui.connect_all(window, cx)))
                                }),
                        ),
                )
                .child(
                    div()
                        .id("server-rows")
                        .w_full()
                        .track_scroll(&self.rows)
                        .restrict_scroll_to_axis()
                        .flex_shrink(1.)
                        .min_h_0()
                        .overflow_y_scroll()
                        .when(self.entries.is_empty(), |d| d.child(self.label("No saved servers yet.", cx)))
                        .child(cards)
                        // After the cards, so it sees where the SSH answer is this frame.
                        .child(reveal_focus(self.rows.clone(), self.card_focus.as_ref().and_then(|(url, _)|
                            self.entries.iter().position(|e| &e.url == url).map(|i| (i, self.more[i].clone()))), self.card_followed.clone()))
                        .child(reveal_focus(self.rows.clone(), self.ssh_answer_box(), self.ssh_followed.clone()))
                        .child(crate::elastic::bar(self.lists.get("server-rows", false))),
                )
                .child(
                    page_button("add-server", format!("+ {}", self.label("Add server", cx)), false, false)
                        .flex_none()
                        .w_full()
                        .when(self.focused_card(ADD_SERVER, false), |d| d.border_2().border_color(rgb(0xc6a0f6)))
                        .on_click(cx.listener(|ui, _, _, cx| ui.edit(None, true, cx))),
                ),
        )
    }

    fn form_page(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let editor = self.editor.as_ref()?;
        let mut body = div().flex().flex_col().gap(px(14.));
        // ServerEditor._ready: phones explain where the address and password come from.
        if !SSH_ENABLED {
            body = body.child(self.label("Enable sharing on the computer under Sessions → Remote Access Settings. Enter its network address and password here.", cx));
        }
        for (index, (caption, placeholder)) in FIELDS.into_iter().enumerate() {
            let placeholder = if index == 2 && SSH_ENABLED { "ws://host:7183 or ssh://user@host" } else { placeholder };
            let secret = index == 3 && !editor.revealed;
            let hit = line_hit(&editor.fields[index].text, secret, &editor.scroll[index], &editor.bounds[index]);
            body = body.child(self.label(caption, cx)).child(
                text_box::mouse(line_edit(
                    ("server-field", index),
                    &editor.fields[index],
                    self.label(placeholder, cx),
                    secret,
                    editor.focus == Some(index),
                    &editor.scroll[index],
                    &editor.bounds[index],
                    window,
                ), Typing::Server(index), Some(&editor.fields[index]), secret, hit, cx)
                .when(index == 3, |field| {
                    field.child(eye("server-password-eye", editor.revealed, self.label(eye_tip(editor.revealed), cx)).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|ui, _, _, cx| {
                            cx.stop_propagation();
                            if let Some(editor) = ui.editor.as_mut() {
                                editor.revealed = !editor.revealed;
                            }
                            cx.notify();
                        }),
                    ))
                })
                .relative()
                .child({
                    let field = editor.boxes[index].clone();
                    canvas(move |b, _, _| field.set(b), |_, _, _, _| {}).absolute().inset_0()
                })
                .on_mouse_down(MouseButton::Left, cx.listener(move |ui, _, window, cx| {
                    ui.focus_text(&Typing::Server(index), window, cx);
                    cx.notify();
                })),
            );
        }
        // CheckBox: a box that fills with a check.
        body = body.child(
            div()
                .id("server-remember")
                .min_h(px(48.))
                .flex()
                .items_center()
                .gap(px(8.))
                .cursor_pointer()
                .child(
                    div()
                        .size(px(16.))
                        .flex_none()
                        .rounded(px(3.))
                        .border_1()
                        .border_color(rgb(TEXT))
                        .when(editor.remember, |d| d.bg(rgb(ACCENT)).border_color(rgb(ACCENT)))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(12.))
                        .text_color(rgb(BACKGROUND))
                        .when(editor.remember, |d| d.child("✓")),
                )
                .child(self.label("Remember password on this device", cx))
                .on_click(cx.listener(|ui, _, window, cx| ui.press_control(Control::Remember, window, cx)))
                .map(|d| ring(d, editor, Control::Remember)),
        );
        for (index, (key, caption, values)) in STREAM.into_iter().enumerate() {
            let value = editor.stream[index];
            let shown = if values.contains(&value) { value } else { 0 };
            body = body.child(self.label(caption, cx)).child(
                dropdown_button(("server-stream", index), self.label(&stream_title(key, shown), cx))
                    .on_click(cx.listener(move |ui, _, window, cx| ui.press_control(Control::Stream(index), window, cx)))
                    .map(|d| ring(d, editor, Control::Stream(index))),
            );
            if editor.choosing == Some(index) {
                let place = editor.options_box.clone();
                let mut list = context_menu::panel(div().id(("server-stream-options", index)).relative().flex().flex_col())
                    .child(canvas(move |b, _, _| place.set(b), |_, _, _, _| {}).absolute().inset_0());
                for &option in values {
                    list = list.child(
                        div()
                            .id(("server-stream-option", option as usize))
                            .h(px(context_menu::ROW))
                            .px(px(8.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .hover(|s| s.bg(context_menu::hover()))
                            .child(div().w(px(14.)).child(if option == shown { "●" } else { "" }))
                            .child(self.label(&stream_title(key, option), cx))
                            .on_click(cx.listener(move |ui, _, _, cx| {
                                if let Some(editor) = ui.editor.as_mut() {
                                    editor.stream[index] = option;
                                    editor.choosing = None;
                                }
                                cx.notify();
                            })),
                    );
                }
                body = body.child(list);
            }
        }
        body = body.when(!self.is_home(), |d| {
                d.child(page_button("server-open-new", self.label("Open in new window", cx), false, false).on_click(cx.listener(
                    |ui, _, window, cx| ui.press_control(Control::OpenNew, window, cx),
                )).map(|d| ring(d, editor, Control::OpenNew)))
        });
        let title = if editor.editing.is_some() { "Edit server" } else { "Add server" };
        let safe = if self.is_home() { home_safe_area(window.insets()) } else { gpui::Edges::default() };
        Some(
            div()
                .size_full()
                .pt(safe.top)
                .pr(safe.right)
                .pb(safe.bottom)
                .pl(safe.left)
                .flex()
                .flex_col()
                .child(
                    div().id("server-form").flex_1().min_h_0().overflow_y_scroll().elastic_y(&self.lists.get("server-form", false)).flex().justify_center()
                        // Its own height, not the view's: taller content scrolls.
                        .items_start()
                        .child(
                        div()
                            .w_full()
                            .max_w(px(600.))
                            .p(px(20.))
                            .flex()
                            .flex_col()
                            .gap(px(18.))
                            .child(div().text_size(px(28.)).child(self.label(title, cx)))
                            .child(body),
                    )
                    // After the fields, so it sees where they are this frame.
                    .child(follow_focus(editor, &self.lists)),
                )
                // Below the scrolled part: an answer to Save is always in sight.
                .when(!editor.status.is_empty(), |d| {
                    d.child(div().id("server-status").px(px(12.)).pt(px(8.)).text_color(rgb(0xffc285)).child(self.label(&editor.status, cx)))
                })
                .child(
                    div()
                        .p(px(12.))
                        .flex()
                        .gap(px(12.))
                        .child(
                            page_button("server-save", self.label("Save and connect", cx), true, false)
                                .flex_1()
                                .on_click(cx.listener(|ui, _, window, cx| ui.press_control(Control::Save, window, cx)))
                                .map(|d| ring(d, editor, Control::Save)),
                        )
                        .child(page_button("server-back", self.label("Back", cx), false, false).on_click(cx.listener(
                            |ui, _, window, cx| ui.press_control(Control::Back, window, cx),
                        )).map(|d| ring(d, editor, Control::Back))),
                ),
        )
    }

    /// ConfirmationDialog over the page, in DialogTheme's responsive chrome.
    #[allow(clippy::too_many_arguments)]
    fn dialog(
        &self,
        title: String,
        body: AnyElement,
        ok: (String, bool),
        cancel: String,
        ok_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cancel_click: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        use crate::rename::chrome;
        let scale = chrome::fit_scale(window.viewport_size(), [460., 240.]);
        let (label, danger) = ok;
        let confirm_selected = self.removing.is_none() || self.remove_selected;
        chrome::backdrop().occlude().bg(rgba(0x00000080)).child(
            chrome::panel_scaled(scale)
                .id("server-dialog")
                .w(px(460. * scale))
                .max_w_full()
                .max_h_full()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(14. * scale))
                .child(chrome::title(title))
                .child(div().whitespace_normal().child(body))
                .child(
                    chrome::actions()
                        .child(chrome::button_scaled("dialog-cancel", cancel, true, !confirm_selected, scale).on_click(cx.listener(move |ui, _, window, cx| {
                            cancel_click(ui, window, cx);
                            cx.notify();
                        })))
                        .child(
                            chrome::button_scaled("dialog-ok", label, true, confirm_selected, scale)
                                .when(danger, |d| d.bg(rgb(DANGER)).text_color(gpui::white()))
                                .on_click(cx.listener(move |ui, _, window, cx| {
                                    ok_click(ui, window, cx);
                                    cx.notify();
                                })),
                        ),
                ),
        )
    }

}

/// Non-negative safe-area padding for the mobile home screen.
///
/// Both phone platforms already keep GPUI's viewport clear of system bars:
/// iOS lays its view out inside the UIKit safe area and Android shifts the
/// scene via `content_origin`, so both report zero `safe_area`. An embedded
/// iOS view laid out edge to edge by its host reports its `safeAreaInsets`
/// here (bottom already excludes the docked keyboard).
fn home_safe_area(insets: gpui::WindowInsets) -> gpui::Edges<Pixels> {
    gpui::Edges {
        top: insets.safe_area.top.max(Pixels::ZERO),
        right: insets.safe_area.right.max(Pixels::ZERO),
        bottom: insets.safe_area.bottom.max(Pixels::ZERO),
        left: insets.safe_area.left.max(Pixels::ZERO),
    }
}

/// Logical viewport size remaining inside `safe` for responsive layout.
fn safe_viewport_size(viewport: Size<Pixels>, safe: &gpui::Edges<Pixels>) -> Size<Pixels> {
    size(
        (viewport.width - safe.left - safe.right).max(Pixels::ZERO),
        (viewport.height - safe.top - safe.bottom).max(Pixels::ZERO),
    )
}

impl Render for Chooser {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.list_shown() || self.worlds.is_some() || self.ssh_logs.values().any(|log| log.menu.is_some()) {
            for prompt in self.ssh.values_mut() {
                prompt.revealed = false;
            }
        }
        if !self.list_shown() || !window.is_window_active() {
            for log in self.ssh_logs.values_mut() {
                log.drag_at = None;
                log.selectable.release();
            }
        }
        // The Sessions panels redraw as starting connections change.
        let progress: Vec<(String, Status)> = self.attempts.iter()
            .filter(|(url, (attempt, _))| self.ssh.contains_key(*url) || matches!(attempt, Attempt::Connecting | Attempt::Authenticating))
            .map(|(url, (_, status))| (url.clone(), status.clone()))
            .collect();
        if progress != self.progress_seen {
            self.progress_seen = progress;
            cx.defer(|cx| cx.refresh_windows());
        }
        if self.attempts.values().any(|(a, _)| matches!(a, Attempt::Connecting | Attempt::Authenticating)) {
            window.request_animation_frame();
        }
        self.reorder_tick(window, cx);
        let lifted = self.lifted(window, cx);
        let capture = self.reorder_capture(cx);
        let touch = self.reorder_touch(cx);
        let dragging = self.reorder.as_ref().is_some_and(|r| r.phase == Phase::Dragging);
        let page = if self.worlds.is_some() && !self.is_home() {
            self.worlds_layer(window, cx).unwrap_or_else(div)
        } else { match self.form_page(window, cx) {
            Some(form) => form,
            None => self.list_page(window, cx),
        }};
        let page_active = self.front_layer() == ChooserLayer::Page;
        let menu = self.menu.filter(|_| page_active).and_then(|index| self.actions(index, window, cx));
        let ssh_log_menu = page_active.then(|| self.ssh_log_menu_view(window, cx)).flatten();
        let removing = self.removing.as_ref().map(|_| {
            self.dialog(
                self.label("Please Confirm...", cx),
                div().child(self.label("Remove this saved server and its remembered password? The computer's terminals will keep running.", cx)).into_any_element(),
                (self.label("Remove saved server", cx), true),
                self.label("Keep server", cx),
                |ui, _, cx| ui.forget(cx),
                |ui, _, _| ui.removing = None,
                window,
                cx,
            )
        });
        let code = self.codes.front().map(|code| {
            let scale = crate::rename::chrome::fit_scale(window.viewport_size(), [460., 240.]);
            let field = line_edit("server-code", &code.field, self.label("6-digit code from Telegram", cx), false, true, &code.scroll, &code.bounds, window);
            let hit = line_hit(&code.field.text, false, &code.scroll, &code.bounds);
            let field = text_box::mouse(field, Typing::Code(code.profile.url.clone()), Some(&code.field), false, hit, cx)
                .w(px(300. * scale))
                .max_w_full();
            self.dialog(
                self.label("Telegram two-factor authentication (2FA)", cx),
                div().flex().flex_col().gap(px(6. * scale))
                    .child(sessions_list::display_name(&code.profile.name, &code.profile.hostname, &code.profile.url))
                    .child(field).into_any_element(),
                (self.label("Verify", cx), false),
                self.label("Cancel", cx),
                |ui, window, cx| ui.submit_code(window, cx),
                |ui, window, cx| {
                    ui.cancel_code(window, cx);
                },
                window,
                cx,
            )
        });
        let input = self.chooser_input(cx);
        #[cfg(any(target_os = "ios", target_os = "android"))]
        self.launch_cover(window);
        div()
            .size_full()
            .relative()
            .bg(rgb(BACKGROUND))
            .text_color(rgb(TEXT))
            .text_size(px(16.))
            .font_family(pane_header::TITLE_FONT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|_, _: &ShowServers, window, _| window.activate_window()))
            .on_key_down(cx.listener(|ui, event: &KeyDownEvent, window, cx| ui.key(event, window, cx)))
            .when(dragging, |d| d.cursor(CursorStyle::ClosedHand))
            .child(page)
            .children(capture)
            .children(touch)
            .children(lifted)
            .children(menu)
            .children(ssh_log_menu)
            .children(removing)
            .children(code)
            .children(input)
    }
}

impl Chooser {
    fn typing_target(&self) -> Option<Typing> {
        match self.front_layer() {
            ChooserLayer::Verification => return Some(Typing::Code(self.codes.front()?.profile.url.clone())),
            ChooserLayer::Removal => return None,
            ChooserLayer::Editor => return self.editor.as_ref()?.focus.map(Typing::Server),
            ChooserLayer::Page => {}
        }
        #[cfg(any(target_os = "ios", target_os = "android"))]
        if self.home.as_ref().is_some_and(|h| h.dictation.is_some()) {
            return Some(Typing::DictationKey);
        }
        if self.world_url_open() {
            return Some(if self.world_password_open() { Typing::WorldPassword } else { Typing::WorldUrl });
        }
        if !self.list_shown() || self.ssh_logs.values().any(|log| log.menu.is_some()) { return None; }
        let url = self.ssh_focus.clone()?;
        self.ssh
            .get(&url)
            .filter(|s| !s.prompt.is_empty())
            .map(|_| Typing::SshAnswer(url))
    }

    fn field(&mut self, target: &Typing) -> Option<&mut TextBox> {
        match target {
            #[cfg(any(target_os = "ios", target_os = "android"))]
            Typing::DictationKey => self.home.as_mut()?.dictation.as_mut().map(|form| &mut form.key),
            Typing::WorldUrl | Typing::WorldPassword => self.world_url_field(),
            Typing::Code(url) => self.codes.front_mut().filter(|c| c.profile.url == *url).map(|code| &mut code.field),
            Typing::Server(index) => self.editor.as_mut()?.fields.get_mut(*index),
            Typing::SshAnswer(url) => self.ssh.get_mut(url).map(|s| &mut s.answer),
        }
    }

    fn typed_field(&self, target: &Typing) -> Option<&TextBox> {
        match target {
            #[cfg(any(target_os = "ios", target_os = "android"))]
            Typing::DictationKey => self.home.as_ref()?.dictation.as_ref().map(|form| &form.key),
            Typing::WorldUrl | Typing::WorldPassword => self.world_url_typed(),
            Typing::Code(url) => self.codes.front().filter(|c| c.profile.url == *url).map(|code| &code.field),
            Typing::Server(index) => self.editor.as_ref()?.fields.get(*index),
            Typing::SshAnswer(url) => self.ssh.get(url).map(|s| &s.answer),
        }
    }

    fn typing_bounds(&self, target: &Typing) -> Option<Bounds<Pixels>> {
        let rect = match target {
            #[cfg(any(target_os = "ios", target_os = "android"))]
            Typing::DictationKey => self.home.as_ref()?.dictation.as_ref()?.key_bounds(),
            Typing::WorldUrl | Typing::WorldPassword => self.world_url_bounds()?,
            Typing::Code(url) => self.codes.front().filter(|c| c.profile.url == *url)?.bounds.get(),
            Typing::Server(index) => self.editor.as_ref()?.bounds.get(*index)?.get(),
            Typing::SshAnswer(url) => self.ssh.get(url)?.bounds.get(),
        };
        (!rect.is_empty()).then_some(rect)
    }

    fn chooser_input(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let target = self.typing_target();
        let previous = std::mem::replace(&mut self.typed, target.clone());
        if previous != target {
            if let Some(field) = previous.and_then(|previous| self.field(&previous)) {
                field.marked = None;
            }
            #[cfg(target_os = "android")]
            gpui_mobile::android::graffitty::reset_android_keyboard(false);
        }
        let kind = target?.kind();
        let focus = self.focus.clone();
        let entity = cx.entity();
        Some(
            canvas(|_, _, _| (), move |bounds, _, window, cx| {
                window.handle_input(&focus, ElementInputHandler::new(bounds, entity).kind(kind), cx)
            })
            .absolute()
            .size_full()
            .into_any_element(),
        )
    }
}

impl TextHost for Chooser {
    type Text = Typing;

    fn text_box(&mut self, text: &Typing) -> Option<&mut TextBox> {
        self.field(text)
    }

    fn focus_text(&mut self, text: &Typing, _: &mut Window, _: &mut Context<Self>) -> bool {
        match text {
            Typing::Server(index) => {
                let Some(editor) = self.editor.as_mut() else { return false };
                editor.focus = Some(*index);
                editor.control = None;
                editor.choosing = None;
            }
            Typing::SshAnswer(url) => {
                self.card_focus = None;
                self.ssh_focus = Some(url.clone());
            }
            _ => {}
        }
        true
    }
}

/// IME and on-screen keyboard input for the Servers chooser (desktop & mobile).
impl EntityInputHandler for Chooser {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    fn native_text_field(&self, _: Bounds<Pixels>, _: &Window, cx: &App) -> Option<gpui::NativeTextField> {
        let target = self.typing_target()?;
        // iOS keeps a field that scrolled out of view, with its keyboard.
        #[cfg(target_os = "ios")]
        let bounds = self.typing_bounds(&target).unwrap_or_default();
        #[cfg(target_os = "android")]
        let bounds = self.typing_bounds(&target)?;
        let (masked, hint) = match &target {
            Typing::Server(i) => (*i == 3 && !self.editor.as_ref()?.revealed, FIELDS[*i].1),
            Typing::SshAnswer(url) => (!self.ssh.get(url)?.revealed, ""),
            Typing::Code(_) => (false, "6-digit code from Telegram"),
            Typing::DictationKey => {
                let form = self.home.as_ref()?.dictation.as_ref()?;
                return Some(form.native_key(format!("server-{target:?}"), self.label("API key", cx)));
            }
            Typing::WorldUrl => (false, Self::WORLD_URL_HINT),
            Typing::WorldPassword => (true, "Password"),
        };
        let mut field = self.typed_field(&target)?.native(format!("server-{target:?}"), bounds, target.kind(), masked, self.label(hint, cx));
        let menu_open = self.menu.is_some() || self.ssh_logs.values().any(|log| log.open && log.menu.is_some());
        field.covered = target.covered(menu_open, self.home.as_ref().is_some_and(home::Home::list_obscured));
        Some(field)
    }

    #[cfg(any(target_os = "ios", target_os = "android"))]
    fn set_selected_text_range(&mut self, range: std::ops::Range<usize>, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(field) = self.typing_target().and_then(|t| self.field(&t)) { field.select_units(range); cx.notify(); }
    }

    fn text_for_range(
        &mut self,
        range: std::ops::Range<usize>,
        adjusted: &mut Option<std::ops::Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let target = self.typing_target()?;
        Some(crate::mobile_form::text_for_range(self.typed_field(&target)?, range, adjusted))
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let target = self.typing_target()?;
        Some(crate::mobile_form::selection(self.typed_field(&target)?))
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<std::ops::Range<usize>> {
        let field = self.typed_field(&self.typing_target()?)?;
        field.utf16_marked()
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(target) = self.typing_target()
            && let Some(field) = self.field(&target)
        {
            field.marked = None;
            cx.notify();
        }
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<std::ops::Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self.typing_target() else {
            return;
        };
        let Some(field) = self.field(&target) else {
            return;
        };
        field.commit(range, text);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<std::ops::Range<usize>>,
        text: &str,
        selected: Option<std::ops::Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self.typing_target() else {
            return;
        };
        let Some(field) = self.field(&target) else {
            return;
        };
        field.mark(range, text, selected);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _: std::ops::Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        self.typing_target()
            .and_then(|target| self.typing_bounds(&target))
            .or(Some(bounds))
    }

    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

/// A plain tooltip view.
pub(crate) struct TooltipText(pub(crate) SharedString);
impl Render for TooltipText {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().px(px(8.)).py(px(4.)).rounded(px(4.)).bg(rgb(0x292a30)).text_color(rgb(TEXT)).text_size(px(14.)).child(self.0.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Attempt, Entry, LaunchAfter, SignInRetries, Status, launch_after_failure, card_state, display_address, entry_on_connect, failure_guidance,
        failure_without_retry, home_safe_area, launch_plan, lost_state, merge_saved_entries, recent_connections,
        retried_failure, retries_sign_in,
        safe_viewport_size, server_directory, sign_in_failure, stream_title, with_recent_connections,
    };
    use gpui::{Edges, WindowInsets, px, size};
    use graffitty_client_core::transport::{SavedConnection, StreamQuality};

    fn server(url: &str, remember: bool) -> SavedConnection {
        SavedConnection {
            name: String::new(), alias: String::new(), url: url.into(), initial_session: String::new(),
            hostname: String::new(), platform: String::new(), username: String::new(),
            remember, chromium_stream: StreamQuality::default(),
        }
    }

    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    #[test]
    fn an_ssh_alias_means_the_server_that_gft_remote_connect_publishes() {
        assert_eq!(super::alias_identity("ssh://build"), "ssh:build");
        assert_eq!(super::alias_identity("wss://build.example"), "wss://build.example");
    }

    #[test]
    fn reloading_servers_preserves_the_literal_name_and_per_server_stream_choices() {
        let saved: Vec<SavedConnection> = serde_json::from_value(serde_json::json!([
            {"name": "Settings", "url": "wss://example.invalid",
             "chromium_stream": {"max_height": 720, "fps": 30, "bitrate_kbps": 5000}},
            {"name": "Default", "url": "wss://other.invalid"}
        ])).unwrap();
        let entries = merge_saved_entries(saved, Some("wss://example.invalid".into()));
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].name, "Settings");
        let chosen = entries[0].chromium_stream;
        assert_eq!(chosen, StreamQuality { max_height: 720, fps: 30, bitrate_kbps: 5000 });
        assert_eq!(stream_title("max_height", chosen.max_height), "720p");
        assert_eq!(stream_title("fps", chosen.fps), "30 FPS");
        assert_eq!(stream_title("bitrate_kbps", chosen.bitrate_kbps), "5 Mbps");
        let auto = entries[1].chromium_stream;
        assert_eq!(stream_title("max_height", auto.max_height), "Auto");
        assert_eq!(stream_title("fps", auto.fps), "Auto");
        assert_eq!(stream_title("bitrate_kbps", auto.bitrate_kbps), "Auto");
    }

    #[test]
    fn a_late_verification_owns_input_before_any_underlying_form() {
        use super::ChooserLayer::{self, Editor, Page, Removal, Verification};
        for editing in [false, true] {
            for removing in [false, true] {
                assert_eq!(ChooserLayer::front(true, removing, editing), Verification);
            }
            assert_eq!(ChooserLayer::front(false, true, editing), Removal);
        }
        assert_eq!(ChooserLayer::front(false, false, true), Editor);
        assert_eq!(ChooserLayer::front(false, false, false), Page);
    }

    #[test]
    fn server_fields_request_the_keyboard_for_their_contents() {
        use super::Typing;
        use gpui::TextInputKind::{Address, Number, Password, Text};
        assert_eq!(Typing::Code(String::new()).kind(), Number);
        assert_eq!(Typing::Server(0).kind(), Text);
        assert_eq!(Typing::Server(1).kind(), Text);
        assert_eq!(Typing::Server(2).kind(), Address);
        assert_eq!(Typing::Server(3).kind(), Password);
        assert_eq!(Typing::SshAnswer(String::new()).kind(), Password);
        #[cfg(any(target_os = "ios", target_os = "android"))]
        assert_eq!(Typing::DictationKey.kind(), Password);
    }

    #[test]
    fn a_menu_or_cover_over_the_server_list_hides_only_its_ssh_answer_editor() {
        use super::Typing;
        let ssh = Typing::SshAnswer("ssh://me@box".into());
        assert!(!ssh.covered(false, false), "a bare list leaves the answer editor live");
        assert!(ssh.covered(true, false), "a card or log menu hides it so outside taps close the menu");
        assert!(ssh.covered(false, true), "Settings, a dialog or a cover hides it");
        for front in [Typing::Server(2), Typing::Server(3), Typing::Code(String::new())] {
            assert!(!front.covered(true, true), "{front:?} is its own front layer");
        }
    }

    #[test]
    fn line_edits_leave_room_below_the_baseline() {
        use super::{FIELD_BORDER, FIELD_HEIGHT, FIELD_LINE_HEIGHT, FIELD_TEXT_SIZE};
        // 1.4 em was the focused editor's own line box, which clipped descenders
        // of the typed text and placeholders; Korean and French fallback glyphs
        // reach lower still.
        assert!(FIELD_LINE_HEIGHT >= FIELD_TEXT_SIZE * 1.6, "line box leaves room for descenders");
        assert!(FIELD_LINE_HEIGHT <= FIELD_HEIGHT - 2. * FIELD_BORDER, "line box fits inside the focus border");
    }

    #[test]
    fn unchanged_vault_password_skips_write_and_explicit_changes_require_one() {
        use super::ServerPassword;
        let saved = ServerPassword::new("first".into(), true);
        let same = ServerPassword::submitted(Some(&saved), "first".into(), true);
        assert!(same.stored.get());
        let changed = ServerPassword::submitted(Some(&saved), "second".into(), true);
        assert!(!changed.stored.get());
        let retry = ServerPassword::submitted(Some(&changed), "second".into(), true);
        assert!(!retry.stored.get());
        let replacement = ServerPassword::submitted(Some(&retry), "third".into(), true);
        changed.stored.set(true);
        assert!(retry.stored.get());
        assert!(!replacement.stored.get());
        let unchecked = ServerPassword::submitted(Some(&saved), "first".into(), false);
        assert!(!unchecked.stored.get());
        assert!(!ServerPassword::submitted(Some(&unchecked), "first".into(), true).stored.get());
    }

    #[test]
    fn a_verified_vault_password_is_not_written_again_but_a_new_one_is() {
        use super::ServerPassword;
        // The Sessions panel read it from the vault before the code was asked.
        let vault = ServerPassword::verified(None, "first".into(), true, true);
        assert!(vault.stored.get());
        // The next Servers sign-in reuses it unchanged: still no write.
        assert!(ServerPassword::submitted(Some(&vault), "first".into(), true).stored.get());
        // A window's password of unknown origin is written once.
        let unknown = ServerPassword::verified(None, "first".into(), true, false);
        assert!(!unknown.stored.get());
        // A known saved password keeps its flag; a different one still needs a write.
        assert!(ServerPassword::verified(Some(&vault), "first".into(), true, false).stored.get());
        assert!(!ServerPassword::verified(Some(&vault), "second".into(), true, false).stored.get());
        // Remember unchecked never counts as saved.
        assert!(!ServerPassword::verified(None, "first".into(), false, true).stored.get());
        assert!(!ServerPassword::verified(Some(&vault), "first".into(), false, false).stored.get());
    }

    #[test]
    fn changing_the_address_keeps_the_password_and_saves_it_again() {
        use super::{Editor, ServerPassword, TextBox};
        let mut editor = Editor::default();
        editor.editing = Some(serde_json::from_value(serde_json::json!({"name":"","url":"wss://one.example","remember":true})).unwrap());
        // The remembered password may arrive after the address was edited.
        editor.fields[2] = TextBox::new("wss://two.example".into());
        editor.prefill("first".into());
        assert_eq!(editor.fields[3].text, "first");
        editor.moved_to("wss://one.example");
        assert!(ServerPassword::submitted(editor.prefilled.as_ref(), "first".into(), true).stored.get());
        editor.moved_to("wss://two.example");
        assert_eq!(editor.fields[3].text, "first");
        assert!(!ServerPassword::submitted(editor.prefilled.as_ref(), "first".into(), true).stored.get());
        // A late one never replaces what was typed.
        editor.fields[3] = TextBox::new("typed".into());
        editor.prefill("first".into());
        assert_eq!(editor.fields[3].text, "typed");
    }

    #[test]
    fn remote_sign_in_never_names_or_creates_a_session() {
        let capabilities = super::sign_in_capabilities();
        for key in ["workspace", "new_session", "workspace_fallback", "require_workspace", "spawn", "saved"] {
            assert!(!capabilities.contains_key(key), "remote sign-in sent {key}");
        }
        let features = capabilities["features"].as_array().unwrap();
        assert!(crate::osc_clipboard::FEATURES.iter().all(|feature| features.contains(&serde_json::json!(feature))));
        assert!(features.contains(&serde_json::json!("scene-flow-v1")), "Terminal output waits for a remote client");
    }

    #[test]
    fn launch_signs_in_every_websocket_server_recent_ones_first() {
        let saved = [server("ws://a:7183", true), server("ssh://me@b", true), server("ws://c:7183", false), server("wss://d", true)];
        let recent = |urls: &[&str]| urls.iter().map(|url| url.to_string()).collect::<Vec<_>>();
        // SSH waits for a tap; a server without a remembered password is
        // still tried, so its card asks for one.
        let (urls, candidates) = launch_plan(&saved, &recent(&["wss://d", "ws://gone:7183", "ssh://me@b", "ws://c:7183"]));
        assert_eq!(urls, ["wss://d", "ws://c:7183", "ws://a:7183"]);
        assert_eq!(candidates, ["wss://d", "ws://c:7183"], "newest first; removed and SSH servers never open");
        let (urls, candidates) = launch_plan(&saved, &[]);
        assert_eq!(urls, ["ws://a:7183", "ws://c:7183", "wss://d"]);
        assert!(candidates.is_empty(), "nothing remembered opens nothing");
        assert_eq!(launch_plan(&[], &recent(&["ws://a:7183"])), (vec![], vec![]));
        // Reordered saved list dials the recent server first, then the rest in saved order.
        let reordered = [server("ws://c:7183", true), server("ws://a:7183", true), server("ws://b:7183", true)];
        let (urls, candidates) = launch_plan(&reordered, &recent(&["ws://b:7183"]));
        assert_eq!(urls, ["ws://b:7183", "ws://c:7183", "ws://a:7183"]);
        assert_eq!(candidates, ["ws://b:7183"]);
    }

    #[test]
    fn a_signed_in_server_opens_only_when_asked_for() {
        // The launch's last server opens; the others stay behind it.
        assert_eq!(entry_on_connect("ws://a", Some("ws://a"), false, false, true), Entry::This);
        assert_eq!(entry_on_connect("ws://b", Some("ws://a"), false, true, true), Entry::Stay);
        // Connect all: the first to sign in.
        assert_eq!(entry_on_connect("ws://b", None, true, false, false), Entry::This);
        // One of two connects: the list stays; the second opens the first.
        assert_eq!(entry_on_connect("ws://a", None, false, false, true), Entry::Stay);
        assert_eq!(entry_on_connect("ws://b", None, false, true, true), Entry::FirstConnected);
        // Never from behind another workspace.
        assert_eq!(entry_on_connect("ws://b", None, false, true, false), Entry::Stay);
    }

    #[test]
    fn addresses_show_host_and_port_like_connection_name() {
        assert_eq!(display_address("ws://mac.local"), "mac.local:80");
        assert_eq!(display_address("wss://mac.local/"), "mac.local:443");
        assert_eq!(display_address("ws://mac.local:7183/path"), "mac.local:7183/path");
        assert_eq!(display_address("ws://[::1]"), "[::1]:80");
        assert_eq!(display_address("ws://example.test:7183"), "example.test:7183");
        assert_eq!(display_address("wss://example.test:8443/ws?mode=1"), "example.test:8443/ws?mode=1");
        assert_eq!(display_address("ws://[2001:db8::1]:7183/"), "[2001:db8::1]:7183");
        assert_eq!(display_address("wss://[2001:db8::1]/ws"), "[2001:db8::1]:443/ws");
        assert_eq!(display_address("ws://example.test/"), "example.test:80");
        assert_eq!(display_address("ssh://me@example.test"), "ssh://me@example.test");
    }

    /// UI-12: a lost link's card shows Connecting (spinner, no Retry now)
    /// until a redial fails, on the phone and on a computer; then Offline.
    #[test]
    fn a_lost_link_card_shows_connecting_until_a_redial_fails() {
        let connecting = Status::redial(None);
        let failed = Status::redial(Some("timeout"));
        for home in [true, false] {
            assert_eq!(lost_state(true, home, &connecting), "connecting");
            assert_eq!(card_state(lost_state(true, home, &connecting)).0, "Connecting…");
            assert_eq!(lost_state(true, home, &failed), "offline");
            assert_eq!(card_state(lost_state(true, home, &failed)).0, "Retry now");
        }
        // A redial that stopped: Offline on the phone, an error on a computer.
        assert_eq!(lost_state(false, true, &failed), "offline");
        assert_eq!(lost_state(false, false, &failed), "error");
        assert_eq!(lost_state(false, true, &connecting), "offline", "nothing is dialing");
    }

    /// The home card's Offline text says "Retrying automatically…": exactly
    /// the failures it shows for are retried, with the backoff, and only the
    /// newest failure's retry runs.
    #[test]
    fn interrupted_home_sign_ins_retry_with_backoff() {
        let refused = anyhow::Error::new(std::io::Error::from(std::io::ErrorKind::ConnectionRefused));
        let mismatch = anyhow::Error::new(graffitty_client_core::transport::IncompatibleProtocol { server: "7".into(), app: 1 });
        for (error, retried) in [(&refused, true), (&anyhow::anyhow!("Bad reply"), false), (&mismatch, false)] {
            assert_eq!(retries_sign_in(error), retried, "{error}");
            let offline = sign_in_failure(error).1.text("en-US").starts_with("Offline — ");
            assert_eq!(offline, retried, "Offline promises a retry: {error}");
        }

        let mut retries = SignInRetries::default();
        let delays: Vec<_> = (0..3).map(|_| retries.fail("ws://a").0).collect();
        assert_eq!(delays, (0..3).map(graffitty_client_core::transport::reconnect_delay).collect::<Vec<_>>());
        let (_, newest) = retries.fail("ws://a");
        assert!(retries.due("ws://a", newest));
        assert!(!retries.due("ws://a", newest - 1), "an older failure's retry is dropped");
        assert!(!retries.due("ws://b", newest));
        retries.0.remove("ws://a");
        assert!(!retries.due("ws://a", newest), "a success or other outcome cancels it");
        assert_eq!(retries.fail("ws://a").0, graffitty_client_core::transport::reconnect_delay(0), "backoff restarts");
    }

    /// UI-12 cold launch with the VPN off: the interrupted sign-in keeps the
    /// launch's open and restore place through every retry, so it opens
    /// without a tap once the VPN returns, even with another saved server
    /// offline. The cover lifts when the card turns Offline. Failures
    /// nothing retries still end the launch.
    #[test]
    fn a_retried_cold_sign_in_keeps_the_launch_open() {
        let refused = anyhow::Error::new(std::io::Error::from(std::io::ErrorKind::ConnectionRefused));
        let mut retries = SignInRetries::default();
        let connecting = |retries: &SignInRetries| retried_failure(&refused, retries.retried("ws://a")).0 == Attempt::Connecting;
        assert_eq!(launch_after_failure(retries_sign_in(&refused), connecting(&retries)), LaunchAfter::Keep);
        retries.fail("ws://a");
        assert_eq!(launch_after_failure(retries_sign_in(&refused), connecting(&retries)), LaunchAfter::Uncover);
        retries.fail("ws://a");
        assert_eq!(launch_after_failure(retries_sign_in(&refused), connecting(&retries)), LaunchAfter::Uncover, "later retries too");

        let mismatch = anyhow::Error::new(graffitty_client_core::transport::IncompatibleProtocol { server: "7".into(), app: 1 });
        let bad = anyhow::anyhow!("Bad reply");
        for error in [&mismatch, &bad] {
            assert_eq!(launch_after_failure(retries_sign_in(error), false), LaunchAfter::End, "{error}");
        }

        // The VPN returns: the kept start opens its server although another
        // saved one is still offline. Without it the card stayed behind.
        assert!(matches!(entry_on_connect("ws://a", Some("ws://a"), false, false, true), Entry::This));
        assert!(matches!(entry_on_connect("ws://a", None, false, false, true), Entry::Stay));
    }

    /// UI-12: a cold home sign-in the network interrupted reads Connecting
    /// (spinner, no Retry now) while its first retry waits, and Offline only
    /// once an automatic retry failed. Nothing else claims a retry.
    #[test]
    fn a_cold_home_sign_in_reads_connecting_until_its_first_retry_fails() {
        let refused = anyhow::Error::new(std::io::Error::from(std::io::ErrorKind::ConnectionRefused));
        let mut retries = SignInRetries::default();
        let (attempt, status) = retried_failure(&refused, retries.retried("ws://a"));
        assert_eq!(attempt, Attempt::Connecting);
        assert!(status.connecting());
        assert_eq!(card_state("connecting").0, "Connecting…");
        assert!(!status.text("en-US").contains("Retrying automatically"), "no retry has run");
        // The first retry is scheduled, then fails: now the card is Offline.
        retries.fail("ws://a");
        let (attempt, status) = retried_failure(&refused, retries.retried("ws://a"));
        assert_eq!(attempt, Attempt::Error);
        assert!(status.text("en-US").starts_with("Offline — "));
        // A user's open, Remove, a success or another outcome starts over.
        retries.0.remove("ws://a");
        assert_eq!(retried_failure(&refused, retries.retried("ws://a")).0, Attempt::Connecting);
        assert!(!retries.retried("ws://b"));

        // Failures the app does not retry never wait as Connecting.
        let mismatch = anyhow::Error::new(graffitty_client_core::transport::IncompatibleProtocol { server: "7".into(), app: 1 });
        let bad = anyhow::anyhow!("Bad reply");
        for error in [&mismatch, &bad] {
            for retried in [false, true] {
                let (attempt, status) = retried_failure(error, retried);
                assert_eq!(attempt, Attempt::Error, "{error}");
                assert!(!status.connecting() && !status.text("en-US").starts_with("Offline — "), "{error}");
            }
        }
        // Code verification schedules no retry, so it never promises one.
        let (attempt, status) = failure_without_retry(&refused);
        assert_eq!(attempt, Attempt::Error);
        assert_eq!(status.text("en-US"), format!("Connection error · {refused}"));
        assert_eq!(failure_without_retry(&mismatch), (Attempt::Error, Status::failure(&mismatch)));
        assert_eq!(failure_without_retry(&bad).1.text("en-US"), "Connection error · Bad reply");
    }

    #[test]
    fn phone_sign_in_failures_say_what_to_do() {
        let (attempt, status) = failure_guidance(true, false, "Authentication failed".into());
        assert_eq!(attempt, Attempt::Password);
        assert!(status.text("en-US").starts_with("Sign-in failed · Authentication failed\nThe temporary password may have changed."));
        let failed = failure_guidance(true, false, "Invalid Telegram code".into()).0;
        assert_eq!(failed, Attempt::VerificationFailed);
        assert!(!failed.pending());
        assert!(Attempt::Verification.pending());
        let refused = anyhow::Error::new(std::io::Error::from(std::io::ErrorKind::ConnectionRefused));
        assert!(sign_in_failure(&refused).1.text("en-US").starts_with("Offline — "));
        assert_eq!(sign_in_failure(&anyhow::anyhow!("Bad reply")).1.text("en-US"), "Connection error · Bad reply");
    }

    #[test]
    fn card_states_follow_server_card() {
        assert_eq!(card_state("connected"), ("Connected", 0x70d194));
        assert_eq!(card_state("error"), ("Retry now", 0xf3a35b));
        assert_eq!(card_state("connecting"), ("Connecting…", 0xa7a9b5));
        assert_eq!(card_state("disconnected"), ("Connect", 0xa7a9b5));
        assert_eq!(stream_title("max_height", 0), "Auto");
        assert_eq!(stream_title("bitrate_kbps", 20000), "20 Mbps");
    }

    #[test]
    fn the_phone_can_disconnect_every_server_that_is_not_at_rest() {
        for state in ["connected", "offline", "connecting", "authenticating", "verification", "password"] {
            assert!(super::ends_on_phone(state), "{state}");
        }
        for state in ["disconnected", "error"] {
            assert!(!super::ends_on_phone(state), "{state}");
        }
    }

    #[test]
    fn recent_servers_follow_remote_view_state() {
        // The document: views and sessions survive; only the list changes.
        let reference = r#"{"version":1.0,"connections":{"k":{"epoch":"e"}},"sessions":{"s":"main"},"recent_connections":["ws://a:7183","ws://b:7183","ws://a:7183","",3]}"#;
        assert_eq!(recent_connections(reference), ["ws://a:7183", "ws://b:7183"], "unique, non-empty addresses only");
        let urls = ["ws://c:7183".to_string(), "ws://a:7183".to_string()];
        let next: serde_json::Value = serde_json::from_str(&with_recent_connections(Some(reference), &urls)).unwrap();
        assert_eq!(next["connections"]["k"]["epoch"], "e");
        assert_eq!(next["sessions"]["s"], "main");
        assert_eq!(recent_connections(&next.to_string()), urls);
        // At most server_directory::RECENT_LIMIT (four), shared with
        // Graffitty.
        let many = r#"{"version":1,"connections":{},"recent_connections":["1","2","3","4","5"]}"#;
        assert_eq!(recent_connections(many).len(), server_directory::RECENT_LIMIT);
        assert_eq!(server_directory::RECENT_LIMIT, 4);
        // A missing file and other schema versions remember nothing.
        assert!(recent_connections("").is_empty());
        assert!(recent_connections(r#"{"version":2,"connections":{},"recent_connections":["ws://a"]}"#).is_empty());
        let replaced: serde_json::Value = serde_json::from_str(&with_recent_connections(Some("{\"version\":2}"), &urls[..1])).unwrap();
        assert_eq!(replaced, serde_json::json!({"version": 1, "connections": {}, "sessions": {}, "recent_connections": ["ws://c:7183"]}));
        // Only servers' addresses are stored, never a password.
        assert_eq!(next.as_object().unwrap().len(), 4);
        // Remember 5 -> keep newest 4 -> re-remember promotes -> forget removes, persisting views/sessions on disk.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("remote-views.json");
        let mut doc = reference.to_owned();
        let mut list = Vec::new();
        for url in ["ws://a:7183", "ws://b:7183", "ws://c:7183", "ws://d:7183", "ws://e:7183"] {
            list = server_directory::update_recent_connections(&list, url, true);
            doc = with_recent_connections(Some(&doc), &list);
        }
        graffitty_client_core::remote_state::save_view(&path, doc.as_bytes()).unwrap();
        let reloaded = std::fs::read_to_string(&path).unwrap();
        assert_eq!(recent_connections(&reloaded), ["ws://e:7183", "ws://d:7183", "ws://c:7183", "ws://b:7183"]);
        let promoted = server_directory::update_recent_connections(&recent_connections(&reloaded), "ws://c:7183", true);
        let doc = with_recent_connections(Some(&reloaded), &promoted);
        graffitty_client_core::remote_state::save_view(&path, doc.as_bytes()).unwrap();
        let reloaded = std::fs::read_to_string(&path).unwrap();
        assert_eq!(recent_connections(&reloaded), ["ws://c:7183", "ws://e:7183", "ws://d:7183", "ws://b:7183"]);
        let forgotten = server_directory::update_recent_connections(&recent_connections(&reloaded), "ws://e:7183", false);
        let doc = with_recent_connections(Some(&reloaded), &forgotten);
        graffitty_client_core::remote_state::save_view(&path, doc.as_bytes()).unwrap();
        let reloaded = std::fs::read_to_string(&path).unwrap();
        assert_eq!(recent_connections(&reloaded), ["ws://c:7183", "ws://d:7183", "ws://b:7183"]);
        let parsed: serde_json::Value = serde_json::from_str(&reloaded).unwrap();
        assert_eq!(parsed["connections"]["k"]["epoch"], "e");
        assert_eq!(parsed["sessions"]["s"], "main");
    }

    #[test]
    fn automatic_start_states_follow_server_card() {
        assert_eq!(card_state("password"), ("Enter current password", 0xf3a35b));
        assert_eq!(card_state("disconnected"), ("Connect", 0xa7a9b5));
    }

    #[test]
    fn waiting_and_settled_card_states_cover_all_server_card_labels_and_colors() {
        // Waiting states (spinner-bearing in ServerCard / Chooser::card).
        assert_eq!(card_state("connecting"), ("Connecting…", 0xa7a9b5));
        assert_eq!(card_state("authenticating"), ("Signing in…", 0xa7a9b5));
        // Settled / interactive states (status-dot-bearing in ServerCard / Chooser::card).
        assert_eq!(card_state("connected"), ("Connected", 0x70d194));
        assert_eq!(card_state("offline"), ("Retry now", 0xf3a35b));
        assert_eq!(card_state("password"), ("Enter current password", 0xf3a35b));
        assert_eq!(card_state("verification"), ("Try sign-in again", 0xf3a35b));
        assert_eq!(card_state("error"), ("Retry now", 0xf3a35b));
        assert_eq!(card_state("disconnected"), ("Connect", 0xa7a9b5));
    }

    #[test]
    fn a_recovered_remote_profile_reopens_as_one_card_and_can_be_forgotten() {
        use graffitty_client_core::transport::{load_connections, put_connection, remove_connection, upsert_connection};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("connections.json");
        let url = "wss://example.test/remote";
        let mut entry = upsert_connection(&path, server(url, false)).unwrap();
        assert!(!load_connections(&path).unwrap()[0].remember);
        entry.remember = true;
        put_connection(&path, entry, Some(url)).unwrap();
        let saved = load_connections(&path).unwrap();
        assert_eq!(saved.len(), 1);
        let cards = merge_saved_entries(saved, Some(url.into()));
        assert_eq!(cards.len(), 1);
        assert!(cards[0].remember);
        let secret = super::resolve_connect_password(
            None, cards[0].remember, false, &cards[0].url, url,
            |_| unreachable!(),
            |account| {
                assert_eq!(account, url);
                Ok(Some("replacement".into()))
            },
        ).unwrap();
        assert_eq!(secret, "replacement");
        let document = std::fs::read_to_string(&path).unwrap();
        let row = &serde_json::from_str::<serde_json::Value>(&document).unwrap()[0];
        assert!(row.get("token").is_none() && row.get("password").is_none());
        assert!(!document.contains(&secret));
        assert!(remove_connection(&path, url).unwrap());
        assert!(load_connections(&path).unwrap().is_empty());
    }

    #[test]
    fn saved_order_merge_and_connect_order_share_client_core_rules() {
        let saved = vec![server("wss://b", true), server("wss://a", false)];
        let with_saved_active = merge_saved_entries(saved.clone(), Some("wss://a".into()));
        assert_eq!(
            with_saved_active.iter().map(|e| e.url.as_str()).collect::<Vec<_>>(),
            ["wss://b", "wss://a"]
        );
        let with_unsaved_active = merge_saved_entries(saved, Some("ws://unsaved:7183".into()));
        let ordered: Vec<String> = with_unsaved_active.iter().map(|e| e.url.clone()).collect();
        assert_eq!(ordered, ["wss://b", "wss://a", "ws://unsaved:7183"]);
        assert_eq!(
            server_directory::connect_order(&ordered, &["wss://a".into()]),
            ["wss://b", "ws://unsaved:7183"]
        );
    }

    #[test]
    fn scrolling_a_held_server_to_the_last_gap_persists_its_new_neighbour() {
        use super::{Phase, Reorder, reorder, transport};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("connections.json");
        let saved = ["wss://z.test", "wss://a.test", "wss://m.test"].map(|url| server(url, true));
        transport::save_connections(&path, &saved).unwrap();
        let mut r = Reorder::armed(0, (40., 40.));
        r.phase = Phase::Dragging;
        r.others = vec![1, 2];
        r.heights = vec![80., 80.];
        r.size = (300., 80.);
        r.grab = r.origin;
        r.pointer = (40., 180.);
        r.retarget(0., saved.len()).unwrap();
        assert_eq!(r.order(), [1, 0, 2]);
        let (scroll, _) = reorder::autoscroll(r.pointer.1, 0., 180., 0., 0.1);
        let offset = -(scroll as f32).min(80.);
        r.retarget(offset, saved.len()).unwrap();
        assert_eq!(r.order(), [1, 2, 0]);
        assert_eq!(r.landing(offset), (0., 100.));
        assert_eq!(transport::load_connections(&path).unwrap(), saved);
        let urls: Vec<_> = r.order().into_iter().map(|i| saved[i].url.as_str()).collect();
        let source = &saved[r.index].url;
        let (target, before) = reorder::neighbour(&urls, r.slot, source).unwrap();
        transport::reorder_connections(&path, source, target, before).unwrap();
        let reloaded = merge_saved_entries(transport::load_connections(&path).unwrap(), None);
        assert_eq!(reloaded.iter().map(|s| s.url.as_str()).collect::<Vec<_>>(),
            ["wss://a.test", "wss://m.test", "wss://z.test"]);
    }

    #[test]
    fn home_safe_area_reserves_ios_safe_insets_without_double_insetting_android_or_ime() {
        let portrait = home_safe_area(WindowInsets {
            safe_area: Edges { top: px(59.), right: px(0.), bottom: px(34.), left: px(0.) },
            ..Default::default()
        });
        assert_eq!(safe_viewport_size(size(px(375.), px(812.)), &portrait), size(px(375.), px(719.)));
        // Android MobileWindow shifts the surface via content_origin and reports zero WindowInsets.
        let android = home_safe_area(WindowInsets::default());
        assert_eq!(android, Edges::default());
        assert_eq!(safe_viewport_size(size(px(412.), px(780.)), &android), size(px(412.), px(780.)));

        // Edge-to-edge embedded iOS view, iPhone 17 Pro portrait with keyboard shown: top clears Dynamic Island, bottom is 0
        // because IosWindow::content_size already excludes the docked keyboard. Any IME edge is
        // ignored so the keyboard is never subtracted twice.
        let ios_keyboard = home_safe_area(WindowInsets {
            safe_area: Edges { top: px(59.), right: px(0.), bottom: px(0.), left: px(0.) },
            ime: Edges { top: px(0.), right: px(0.), bottom: px(336.), left: px(0.) },
            ..Default::default()
        });
        assert_eq!(ios_keyboard, Edges { top: px(59.), right: px(0.), bottom: px(0.), left: px(0.) });
        assert_eq!(safe_viewport_size(size(px(402.), px(538.)), &ios_keyboard), size(px(402.), px(479.)));

        // iPhone 17 Pro landscape: horizontal safe areas clear Dynamic Island and reduce usable width.
        let ios_landscape = home_safe_area(WindowInsets {
            safe_area: Edges { top: px(0.), right: px(59.), bottom: px(21.), left: px(59.) },
            ..Default::default()
        });
        assert_eq!(safe_viewport_size(size(px(874.), px(402.)), &ios_landscape), size(px(756.), px(381.)));
        assert_eq!(safe_viewport_size(size(px(812.), px(375.)), &ios_landscape), size(px(694.), px(354.)));

        // Negative or oversized insets clamp cleanly to zero.
        let clamped = home_safe_area(WindowInsets {
            safe_area: Edges { top: px(-10.), right: px(500.), bottom: px(500.), left: px(0.) },
            ..Default::default()
        });
        assert_eq!(clamped, Edges { top: px(0.), right: px(500.), bottom: px(500.), left: px(0.) });
        assert_eq!(safe_viewport_size(size(px(400.), px(400.)), &clamped), size(px(0.), px(0.)));
    }

    #[test]
    fn resolve_home_settings_uses_fresh_remembered_config_and_falls_back_on_error() {
        use graffitty_client_config::{bindings::Platform, config::Dirs, remembered};

        let dir = tempfile::tempdir().unwrap();
        let dirs = Dirs {
            home: Some(dir.path().to_path_buf()),
            config: Some(dir.path().to_path_buf()),
            data: Some(dir.path().to_path_buf()),
            cache: Some(dir.path().to_path_buf()),
            state: Some(dir.path().to_path_buf()),
        };
        let client_path = dir.path().join("client.toml");
        let remembered_path = dir.path().join("remembered.toml");
        std::fs::write(&client_path, "[worlds.flat-2d.tab_switch]\neffect = \"none\"\n").unwrap();

        remembered::remember(
            &remembered_path,
            "[worlds.flat-2d.session_switch]\neffect = 'none'".parse().unwrap(),
        )
        .unwrap();
        remembered::remember_effects_profile(&remembered_path, "off").unwrap();
        let base = remembered::load(
            std::slice::from_ref(&client_path),
            Some(remembered_path.as_path()),
            Platform::Android,
            &dirs,
        )
        .unwrap();

        // Later session updates remembered transition and effects profile; client.toml still wins for tab_switch.
        remembered::remember(
            &remembered_path,
            "[worlds.flat-2d.session_switch]\neffect = 'fly_away'\n[worlds.flat-2d.tab_switch]\neffect = 'slide'"
                .parse()
                .unwrap(),
        )
        .unwrap();
        remembered::remember_effects_profile(&remembered_path, "world").unwrap();
        let fresh = remembered::load(
            std::slice::from_ref(&client_path),
            Some(remembered_path.as_path()),
            Platform::Android,
            &dirs,
        )
        .unwrap();

        let resolved = super::resolve_home_settings(&base, Ok(fresh), Some("ko-KR"));
        assert_eq!(resolved.settings.language.as_deref(), Some("ko-KR"));
        assert_eq!(resolved.settings.effects.as_ref().and_then(|fx| fx.profile.as_deref()), Some("world"));
        let flat = resolved.settings.worlds.as_ref().unwrap()["flat-2d"].as_table().unwrap();
        assert_eq!(flat["session_switch"]["effect"].as_str(), Some("fly_away"));
        assert_eq!(flat["tab_switch"]["effect"].as_str(), Some("none"));

        let fallback = super::resolve_home_settings(&base, Err(anyhow::anyhow!("reload failed")), Some("ja-JP"));
        assert_eq!(fallback.settings.language.as_deref(), Some("ja-JP"));
        assert_eq!(fallback.settings.effects.as_ref().and_then(|fx| fx.profile.as_deref()), Some("off"));
        assert_eq!(
            fallback.settings.worlds.as_ref().unwrap()["flat-2d"]["session_switch"]["effect"].as_str(),
            Some("none")
        );
    }

    #[test]
    fn background_ssh_coalesces_requests_and_respects_generation() {
        let mut bg = super::BackgroundSsh::default();
        let gen1 = bg.start("ssh://me@box", None).expect("first start registers");
        assert!(bg.contains("ssh://me@box") && bg.is_current("ssh://me@box", gen1));
        assert_eq!(bg.status("ssh://me@box"), Some(&super::Status::from("Checking SSH connection…")));
        assert_eq!(
            bg.start("ssh://me@box", Some(crate::sessions_panel::PendingAction::NewSession)),
            None,
            "duplicate start updates pending action without spawning another tunnel"
        );
        bg.set_status("ssh://me@box", gen1 + 1, "stale".into());
        assert_eq!(bg.status("ssh://me@box"), Some(&super::Status::from("Checking SSH connection…")));
        bg.set_status("ssh://me@box", gen1, "Opening SSH tunnel…".into());
        assert_eq!(bg.status("ssh://me@box"), Some(&super::Status::from("Opening SSH tunnel…")));
        assert!(bg.take_matching("ssh://me@box", gen1 + 1).is_none());
        let pending = bg.take_matching("ssh://me@box", gen1).expect("matching generation takes entry");
        assert!(matches!(pending, Some(crate::sessions_panel::PendingAction::NewSession)));
        assert!(!bg.contains("ssh://me@box"));

        // Removing a forgotten server invalidates the running generation.
        let gen2 = bg.start("ssh://me@box", None).unwrap();
        bg.remove("ssh://me@box");
        assert!(!bg.is_current("ssh://me@box", gen2));
        assert!(bg.take_matching("ssh://me@box", gen2).is_none());
    }

    #[test]
    fn background_ssh_event_reduction_preserves_logs_and_prioritizes_terminal_states() {
        use super::{BackgroundSshAction, reduce_background_ssh_events};
        use graffitty_client_core::ssh_tunnel::Event;
        use serde_json::json;

        let batch = reduce_background_ssh_events(
            vec![
                Event::Status("Opening SSH tunnel…".into()),
                Event::Diagnostic("debug1: connecting".into()),
                Event::Prompt("Password:".into()),
            ],
            |s| format!("[{s}]"),
        );
        assert_eq!(batch.logs, ["[Opening SSH tunnel…]", "debug1: connecting"]);
        assert_eq!(batch.status.as_deref(), Some("Opening SSH tunnel…"));
        assert_eq!(batch.action, BackgroundSshAction::Prompt("Password:".into()));

        // A ready endpoint skips prompting so key auth never opens Servers.
        let ready = json!({"url": "ws://127.0.0.1:9999", "token": "t"});
        let batch = reduce_background_ssh_events(
            vec![Event::Status("Preparing remote server…".into()), Event::Ready(ready.clone())],
            str::to_owned,
        );
        assert_eq!(batch.action, BackgroundSshAction::Ready(ready));

        // An ended tunnel supersedes a cleared or earlier prompt in the same poll.
        let batch = reduce_background_ssh_events(
            vec![Event::Prompt("Password:".into()), Event::Prompt(String::new()), Event::Ended(Some(255))],
            str::to_owned,
        );
        assert_eq!(batch.action, BackgroundSshAction::Ended(Some(255)));
    }

    #[test]
    fn forgetting_a_server_aborts_when_the_credential_store_cannot_open() {
        let mut deleted = false;
        let err = super::forget_credential(
            || Err::<(), _>(crate::vault::Error::NoStorageAccess("locked".into())),
            |_| {
                deleted = true;
                Ok(())
            },
        );
        assert!(err.is_err());
        assert!(!deleted);
        assert!(super::forget_credential(|| Ok(()), |_| Err(crate::vault::Error::NoEntry)).is_ok());
        assert!(super::forget_credential(|| Ok(()), |_| Ok(())).is_ok());
        assert!(super::forget_credential(|| Ok(()), |_| Err(crate::vault::Error::NoStorageAccess("busy".into()))).is_err());
    }

    #[test]
    fn connect_password_propagates_vault_errors_and_treats_no_entry_as_empty() {
        let missing = super::resolve_connect_password(
            None,
            true,
            false,
            "ws://example.com:7183",
            "ws://example.com:7183",
            |_| unreachable!("ws sign-in uses ws loader"),
            |_| Ok(None),
        )
        .unwrap();
        assert!(missing.is_empty());

        let locked = super::resolve_connect_password(
            None,
            true,
            false,
            "ws://example.com:7183",
            "ws://example.com:7183",
            |_| unreachable!("ws sign-in uses ws loader"),
            |_| Err(crate::vault::Error::NoStorageAccess("locked".into())),
        );
        assert!(matches!(locked, Err(crate::vault::Error::NoStorageAccess(_))));

        let ssh_locked = super::resolve_connect_password(
            None,
            true,
            true,
            "ssh://box",
            "ws://127.0.0.1:41234",
            |url| {
                assert_eq!(url, "ssh://box");
                Err(crate::vault::Error::NoStorageAccess("locked".into()))
            },
            |_| unreachable!("ssh sign-in uses ssh loader"),
        );
        assert!(matches!(ssh_locked, Err(crate::vault::Error::NoStorageAccess(_))));

        let explicit = super::resolve_connect_password(
            Some("typed".into()),
            true,
            false,
            "ws://example.com:7183",
            "ws://example.com:7183",
            |_| unreachable!(),
            |_| unreachable!(),
        )
        .unwrap();
        assert_eq!(explicit, "typed");
    }

    #[test]
    fn address_change_credential_cleanup_retains_orphans_on_vault_error_for_retry() {
        // Store failure retains the old URL in pending so Save can retry cleanup.
        let mut pending = vec!["ws://old:7183".to_owned()];
        let err = super::cleanup_moved_credentials(
            &mut pending,
            "ws://new:7183",
            |_| Err::<String, _>(crate::vault::Error::NoStorageAccess("locked".into())),
            |_| Ok(()),
        );
        assert!(matches!(err, Err(crate::vault::Error::NoStorageAccess(_))));
        assert_eq!(pending, vec!["ws://old:7183"]);

        // Delete failure also retains the old URL; NoEntry or Ok clears it on retry.
        let mut deleted = Vec::new();
        let err = super::cleanup_moved_credentials(
            &mut pending,
            "ws://new:7183",
            |url| Ok(url.to_owned()),
            |_| Err(crate::vault::Error::NoStorageAccess("busy".into())),
        );
        assert!(matches!(err, Err(crate::vault::Error::NoStorageAccess(_))));
        assert_eq!(pending, vec!["ws://old:7183"]);

        super::cleanup_moved_credentials(
            &mut pending,
            "ws://new:7183",
            |url| Ok(url.to_owned()),
            |url| {
                deleted.push(url);
                Err(crate::vault::Error::NoEntry)
            },
        )
        .unwrap();
        assert!(pending.is_empty());
        assert_eq!(deleted, vec!["ws://old:7183"]);

        // Moving back to an address skips deleting that active address's credential.
        let mut pending = vec!["ws://old:7183".to_owned(), "ws://new:7183".to_owned()];
        let mut deleted = Vec::new();
        super::cleanup_moved_credentials(
            &mut pending,
            "ws://old:7183",
            |url| Ok(url.to_owned()),
            |url| {
                deleted.push(url);
                Ok(())
            },
        )
        .unwrap();
        assert!(pending.is_empty());
        assert_eq!(deleted, vec!["ws://new:7183"]);
    }

    #[test]
    fn servers_chooser_filter_skips_desktop_install_worlds_window() {
        assert!(super::is_servers_chooser(false, false));
        assert!(!super::is_servers_chooser(true, false), "desktop Install Worlds dialog cannot host SSH prompts");
        assert!(super::is_servers_chooser(true, true), "mobile home window stays eligible");
    }

    #[test]
    fn chooser_ssh_state_detects_signing_in_and_2fa_after_tunnel_ready() {
        use super::{Attempt, ChooserSshState, chooser_ssh_state, opens_in_new_window};
        assert_eq!(chooser_ssh_state(false, false, false, None), ChooserSshState::Idle);
        assert_eq!(chooser_ssh_state(false, false, false, Some(Attempt::Error)), ChooserSshState::Idle);
        assert_eq!(chooser_ssh_state(true, false, false, None), ChooserSshState::Tunnel);
        assert_eq!(chooser_ssh_state(true, false, false, Some(Attempt::Connecting)), ChooserSshState::Tunnel);
        assert_eq!(chooser_ssh_state(false, true, false, Some(Attempt::Connecting)), ChooserSshState::SigningIn);
        assert_eq!(chooser_ssh_state(false, false, false, Some(Attempt::Authenticating)), ChooserSshState::SigningIn);
        assert_eq!(chooser_ssh_state(false, false, true, None), ChooserSshState::Verifying);
        assert_eq!(chooser_ssh_state(false, true, true, Some(Attempt::Authenticating)), ChooserSshState::Verifying);
        assert_eq!(chooser_ssh_state(false, false, false, Some(Attempt::Verification)), ChooserSshState::Verifying);
        assert!(!opens_in_new_window(false, None));
        assert!(opens_in_new_window(true, None));
    }

    #[test]
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    fn desktop_session_actions_reuse_the_window_unless_explicitly_detached() {
        use crate::sessions_panel::PendingAction;
        for action in [PendingAction::Open("$1".into()), PendingAction::NewSession] {
            assert!(!super::opens_in_new_window(false, Some(&action)));
            assert!(super::opens_in_new_window(true, Some(&action)));
        }
    }

    #[test]
    fn return_home_stays_on_original_descriptor_and_never_spawns_when_isolated() {
        use std::path::Path;
        let isolated = Path::new("/tmp/gr-client-1/server.json");
        let custom = Path::new("/custom/server.json");
        let mut started = false;
        let err = super::connect_return_home_with(
            isolated,
            "main",
            true,
            |_, _| Err(anyhow::anyhow!("missing workspace")),
            |path, _| {
                assert_eq!(path, isolated);
                Err(anyhow::anyhow!("isolated server gone"))
            },
            |_, _| {
                started = true;
                Ok("started")
            },
        )
        .unwrap_err();
        assert!(!started, "isolated return_home must never spawn or escape to another server");
        assert!(err.to_string().contains("isolated server gone"));

        let mut connected_to = None;
        let ok = super::connect_return_home_with(
            custom,
            "work",
            false,
            |_, _| Err(anyhow::anyhow!("workspace closed")),
            |_, _| unreachable!("non-isolated uses connect_or_start on its own descriptor"),
            |path, _| {
                connected_to = Some(path.to_path_buf());
                Ok("reconnected")
            },
        )
        .unwrap();
        assert_eq!(ok, "reconnected");
        assert_eq!(connected_to.as_deref(), Some(custom));
    }

    #[test]
    fn return_home_reattaches_exact_workspace_and_non_remembered_auth_failure_stays_terminal() {
        use super::{ServerPassword, opens_in_new_window};
        use std::path::Path;

        let descriptor = Path::new("/tmp/gr-local/server.json");
        for isolated in [false, true] {
            let mut attached = None;
            let ok = super::connect_return_home_with(
                descriptor,
                "$1",
                isolated,
                |path, workspace| {
                    attached = Some((path.to_path_buf(), workspace.to_owned()));
                    Ok("original-local")
                },
                |_, _| unreachable!("exact workspace attach must not fall back"),
                |_, _| unreachable!("exact workspace attach must not spawn"),
            )
            .unwrap();
            assert_eq!(ok, "original-local");
            assert_eq!(attached, Some((descriptor.to_path_buf(), "$1".to_owned())));
        }

        // Opening in a new window creates an independent remote window; remember=false
        // clears stored-vault state even when a matching stored password already exists;
        // auth rejection always routes to terminal password recovery (beating interruption).
        assert!(opens_in_new_window(true, None));
        assert!(!opens_in_new_window(false, None));
        let stored = ServerPassword::new("secret".into(), true);
        assert!(ServerPassword::submitted(Some(&stored), "secret".into(), true).stored.get());
        assert!(!ServerPassword::submitted(Some(&stored), "secret".into(), false).stored.get());
        for interrupted in [false, true] {
            let (attempt, status) = failure_guidance(true, interrupted, "Authentication failed".into());
            assert_eq!(attempt, Attempt::Password);
            let text = status.text("en-US");
            assert!(text.starts_with("Sign-in failed · Authentication failed"), "{text}");
            assert!(!text.starts_with("Offline — "), "{text}");
        }
    }

    #[test]
    fn chooser_escape_op_ignores_held_repeats_to_prevent_dismiss_and_close_cascade() {
        use super::{ChooserEscapeOp, chooser_escape_op};

        assert_eq!(chooser_escape_op("escape", false, true), ChooserEscapeOp::Compose);
        assert_eq!(chooser_escape_op("escape", false, false), ChooserEscapeOp::DismissOrClose);
        assert_eq!(chooser_escape_op("escape", true, false), ChooserEscapeOp::IgnoreRepeat);
        assert_eq!(chooser_escape_op("enter", false, false), ChooserEscapeOp::NotEscape);
        assert_eq!(chooser_escape_op("enter", true, false), ChooserEscapeOp::NotEscape);
    }

    #[test]
    fn chooser_mobile_back_and_modals_block_held_repeats() {
        use super::{ChooserModalKind, chooser_mobile_back_allows, chooser_modal_allows_action};
        use graffitty_client_core::input::KeyAction;

        assert!(chooser_mobile_back_allows(false));
        assert!(!chooser_mobile_back_allows(true));

        assert!(chooser_modal_allows_action(ChooserModalKind::FieldSubmit, "enter", KeyAction::Press));
        assert!(!chooser_modal_allows_action(ChooserModalKind::FieldSubmit, "enter", KeyAction::Repeat));
        assert!(!chooser_modal_allows_action(ChooserModalKind::FieldSubmit, "enter", KeyAction::Release));
        for key in ["backspace", "delete", "left", "a"] {
            assert!(chooser_modal_allows_action(ChooserModalKind::FieldSubmit, key, KeyAction::Press));
            assert!(chooser_modal_allows_action(ChooserModalKind::FieldSubmit, key, KeyAction::Repeat));
            assert!(!chooser_modal_allows_action(ChooserModalKind::FieldSubmit, key, KeyAction::Release));
        }

        for key in ["left", "right", "tab", "enter", "space"] {
            assert!(chooser_modal_allows_action(ChooserModalKind::Removing, key, KeyAction::Press));
            assert!(!chooser_modal_allows_action(ChooserModalKind::Removing, key, KeyAction::Repeat));
            assert!(!chooser_modal_allows_action(ChooserModalKind::Removing, key, KeyAction::Release));
        }
        assert!(!chooser_modal_allows_action(ChooserModalKind::Removing, "a", KeyAction::Press));
    }

    #[test]
    fn chooser_escape_close_tracks_held_key_for_parent_desktop() {
        use super::{ChooserEscapeOp, chooser_escape_op};
        use graffitty_client_core::input::KeyAction;
        use std::collections::HashSet;

        let mut owner_held = HashSet::new();
        assert_eq!(chooser_escape_op("escape", false, true), ChooserEscapeOp::Compose);
        assert_eq!(chooser_escape_op("escape", false, false), ChooserEscapeOp::DismissOrClose);
        assert!(crate::palette::track_palette_close_key(&mut owner_held, "escape", false));
        assert!(owner_held.contains("escape"));
        assert!(!crate::palette::modal_handles_key(&owner_held, "escape", KeyAction::Repeat));
        assert!(!crate::palette::modal_handles_key(&owner_held, "escape", KeyAction::Release));
    }

    #[test]
    fn ssh_card_log_defaults_collapsed_and_background_reduction_routes_prompt_ready_and_cancel() {
        use super::{
            Attempt, BackgroundSsh, BackgroundSshAction, SshLog, Status, Typing,
            card_state, reduce_background_ssh_events,
        };
        use gpui::TextInputKind;
        use graffitty_client_core::ssh_tunnel::Event;
        use serde_json::json;

        // SshLog starts collapsed and empty until diagnostics arrive and the user unfolds it.
        let log = SshLog::default();
        assert!(!log.open);
        assert!(log.text.is_empty());
        assert!(!log.focused);
        assert!(log.menu.is_none());

        // SSH prompt answers always request masked password input.
        assert_eq!(Typing::SshAnswer("ssh://fixture".into()).kind(), TextInputKind::Password);

        // Background SSH starts with the catalog progress message; canceled/failed cards settle to Error.
        let mut bg = BackgroundSsh::default();
        let generation = bg.start("ssh://fixture", None).expect("initial background SSH attempt");
        assert_eq!(bg.status("ssh://fixture").map(|s| s.text("en-US")), Some("Checking SSH connection…".into()));
        let canceled = Status::from("SSH connection canceled.");
        assert_eq!(canceled.text("en-US"), "SSH connection canceled.");
        assert!(!canceled.connecting());
        assert_eq!(card_state("error"), ("Retry now", 0xf3a35b));
        assert_ne!(Attempt::Error, Attempt::Connecting);
        assert!(bg.take_matching("ssh://fixture", generation).is_some());

        // Passwordless SSH moves directly to Ready without handing off to the Servers window.
        let ready_payload = json!({
            "url": "ws://127.0.0.1:41234",
            "token": "t",
            "credential_id": "ssh:fixture",
            "transient": true
        });
        let direct = reduce_background_ssh_events(
            vec![
                Event::Status("Checking SSH connection…".into()),
                Event::Diagnostic("Reusing Graffitty".into()),
                Event::Ready(ready_payload.clone()),
            ],
            str::to_owned,
        );
        assert_eq!(direct.action, BackgroundSshAction::Ready(ready_payload));
        assert_eq!(direct.logs, ["Checking SSH connection…", "Reusing Graffitty"]);

        // An interactive prompt hands off to the Servers window; canceling supersedes an earlier prompt.
        let prompted = reduce_background_ssh_events(
            vec![Event::Prompt("fixture's password:".into())],
            str::to_owned,
        );
        assert_eq!(prompted.action, BackgroundSshAction::Prompt("fixture's password:".into()));
        let canceled_batch = reduce_background_ssh_events(
            vec![Event::Prompt("fixture's password:".into()), Event::Ended(Some(-2))],
            str::to_owned,
        );
        assert_eq!(canceled_batch.action, BackgroundSshAction::Ended(Some(-2)));
    }

    #[test]
    fn newly_added_server_and_transient_entries_follow_launch_and_entry_rules() {
        // When Server A is already connected and the user adds Server B (`start = Some(B)`),
        // B becoming connected targets B (not FirstConnected A) even when all saved servers
        // are connected, and an event from A cannot hijack the pending target.
        assert_eq!(
            entry_on_connect("ws://127.0.0.1:2", Some("ws://127.0.0.1:2"), false, true, true),
            Entry::This
        );
        assert_eq!(
            entry_on_connect("ws://127.0.0.1:1", Some("ws://127.0.0.1:2"), false, true, true),
            Entry::Stay
        );

        // Activating a single disconnected card without `open_any` connects without auto-opening;
        // Connect all (`open_any = true`) opens the first server that becomes ready.
        assert_eq!(entry_on_connect("ws://127.0.0.1:1", None, false, false, true), Entry::Stay);
        assert_eq!(entry_on_connect("ws://127.0.0.1:1", None, true, false, true), Entry::This);

        // An unsaved/transient server can appear in the live list via `merge_saved_entries`,
        // but `launch_plan` excludes both transient and removed servers from auto-restore.
        let saved = [server("ws://127.0.0.1:1", true)];
        let visible = merge_saved_entries(saved.to_vec(), Some("ws://127.0.0.1:99".into()));
        assert_eq!(visible.len(), 2);
        let recent = vec!["ws://127.0.0.1:99".into(), "ws://removed:7183".into()];
        let (urls, candidates) = launch_plan(&saved, &recent);
        assert_eq!(urls, ["ws://127.0.0.1:1"]);
        assert!(candidates.is_empty());
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChooserModalKind {
    FieldSubmit,
    Removing,
}

fn chooser_mobile_back_allows(is_held: bool) -> bool {
    !is_held
}

fn chooser_modal_allows_action(
    kind: ChooserModalKind,
    key: &str,
    action: graffitty_client_core::input::KeyAction,
) -> bool {
    use graffitty_client_core::input::KeyAction;
    match kind {
        ChooserModalKind::FieldSubmit => match action {
            KeyAction::Repeat => key != "enter",
            KeyAction::Press => true,
            _ => false,
        },
        ChooserModalKind::Removing => {
            action == KeyAction::Press
                && matches!(key, "left" | "right" | "tab" | "enter" | "space")
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChooserEscapeOp {
    Compose,
    NotEscape,
    IgnoreRepeat,
    DismissOrClose,
}

fn chooser_escape_op(key: &str, is_held: bool, composing: bool) -> ChooserEscapeOp {
    if key != "escape" {
        ChooserEscapeOp::NotEscape
    } else if composing {
        ChooserEscapeOp::Compose
    } else if is_held {
        ChooserEscapeOp::IgnoreRepeat
    } else {
        ChooserEscapeOp::DismissOrClose
    }
}

fn opens_in_new_window(explicit: bool, pending: Option<&crate::sessions_panel::PendingAction>) -> bool {
    explicit || match pending {
        Some(crate::sessions_panel::PendingAction::OpenOnDisplay { .. }) => true,
        Some(_) => cfg!(any(target_os = "ios", target_os = "android")),
        None => false,
    }
}

fn connect_return_home_with<T>(
    descriptor: &std::path::Path,
    workspace: &str,
    isolated: bool,
    attach_workspace: impl FnOnce(&std::path::Path, &str) -> Result<T>,
    attach_fallback: impl FnOnce(&std::path::Path, &AttachOptions) -> Result<T>,
    connect_or_start: impl FnOnce(&std::path::Path, &AttachOptions) -> Result<T>,
) -> Result<T> {
    attach_workspace(descriptor, workspace).or_else(|_| {
        let mut options = AttachOptions::default();
        video::configure(&mut options);
        options.workspace.clear();
        options.capabilities.insert("workspace_fallback".into(), json!(true));
        options.capabilities.insert("features".into(), json!(crate::osc_clipboard::FEATURES));
        if isolated {
            attach_fallback(descriptor, &options)
        } else {
            connect_or_start(descriptor, &options)
        }
    })
}

/// Swaps a remote window back to the local session it came from (or that
/// server's default session), as RemoteClient.local_return.
pub(super) fn return_home(
    handle: WindowHandle<Desktop>,
    (descriptor, workspace): (std::path::PathBuf, String),
    settings: graffitty_client_config::config::Resolved,
    cx: &mut App,
) {
    if let Some(home) = background_servers::find_behind(handle.into(), graffitty_client_core::sessions_list::LOCAL, cx)
        && home.read(cx).connection.descriptor == descriptor
        && !home.read(cx).messages.server_lost()
    {
        background_servers::present(home, |_, _, _| Ok(()), cx);
        return;
    }
    let Ok(origin) = handle.read(cx) else { return };
    let owner = origin.strip_owner;
    let isolated = origin.owns_server_at(&descriptor);
    let task = cx.background_spawn(async move {
        connect_return_home_with(
            &descriptor,
            &workspace,
            isolated,
            |path, name| Desktop::attach_workspace(path, name.to_owned()),
            Connection::attach,
            |path, options| Connection::connect_or_start(path, &local_launch()?, options),
        )
    });
    cx.spawn(async move |cx| {
        let connection = task.await;
        let _ = cx.update(|cx| {
            // A different session may have replaced the desktop while attaching.
            if !handle.read(cx).is_ok_and(|ui| ui.strip_owner == owner) {
                return;
            }
            if let Err(error) = connection.and_then(|connection| swap_desktop(handle, connection, settings, cx)) {
                let id = cx.default_global::<notifications::History>().post("Servers", error.to_string());
                let _ = handle.update(cx, |ui, _, cx| {
                    ui.deliver_notice(id, cx);
                    cx.notify();
                });
            }
        });
    })
    .detach();
}

fn cycle_focus<T: Clone + PartialEq>(items: &[T], selected: Option<&T>, back: bool) -> Option<T> {
    let len = items.len();
    if len == 0 { return None; }
    let current = selected.and_then(|id| items.iter().position(|item| item == id));
    let next = match (current, back) {
        (None, false) => 0,
        (None, true) => len - 1,
        (Some(i), false) => (i + 1) % len,
        (Some(i), true) => (i + len - 1) % len,
    };
    Some(items[next].clone())
}

#[cfg(test)]
mod keyboard_tests {
    use super::{Control, Editor, STREAM, cycle_focus};

    #[test]
    fn tab_reaches_every_control_of_the_form_and_returns() {
        for open_new in [true, false] {
            let expected = 4 + Control::ALL.len() - usize::from(!open_new);
            for back in [false, true] {
                let mut form = Editor { focus: Some(2), ..Default::default() };
                let mut seen = vec![];
                for _ in 0..expected {
                    form.step(back, open_new);
                    assert!(form.focus.is_some() != form.control.is_some());
                    assert!(open_new || form.control != Some(Control::OpenNew));
                    assert!(!seen.contains(&(form.focus, form.control)));
                    seen.push((form.focus, form.control));
                }
                assert_eq!(form.focus, Some(2));
                form.step(back, open_new);
                form.step(!back, open_new);
                assert_eq!(form.focus, Some(2));
            }
        }
    }

    #[test]
    fn the_arrows_reach_every_stream_choice_and_stop_at_the_ends() {
        for (index, (_, _, values)) in STREAM.into_iter().enumerate() {
            let mut form = Editor::default();
            for want in values.iter().chain([values.last().unwrap()]).skip(1) {
                form.step_stream(index, false);
                assert_eq!(form.stream[index], *want);
            }
            for want in values.iter().rev().skip(1).chain([&values[0]]) {
                form.step_stream(index, true);
                assert_eq!(form.stream[index], *want);
            }
        }
    }

    #[test]
    fn server_keyboard_wraps_only_among_enabled_items() {
        let enabled = ["edit", "remove"];
        assert_eq!(cycle_focus(&enabled, None, false), Some("edit"));
        assert_eq!(cycle_focus(&enabled, Some(&"edit"), true), Some("remove"));
        assert_eq!(cycle_focus(&enabled, Some(&"remove"), false), Some("edit"));
    }
}
