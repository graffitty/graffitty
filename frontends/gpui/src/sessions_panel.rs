//! The Sessions panel across servers: every GPUI window's connection plus the
//! saved servers (client-core `sessions_list`), and the panel's actions routed
//! to the window that holds each server.
use super::*;
use graffitty_client_core::sessions_list::{self, Attachment, Saved};
use graffitty_client_core::transport::{self, Authentication, SavedConnection};
use std::sync::Mutex;

/// Saved servers, re-read at most once a second.
static SAVED: Mutex<Option<(std::time::Instant, Vec<SavedConnection>)>> = Mutex::new(None);

pub(super) fn saved_servers() -> Vec<SavedConnection> {
    let mut cache = SAVED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, list)) = cache.as_ref()
        && at.elapsed() < std::time::Duration::from_secs(1)
    {
        return list.clone();
    }
    let list = servers::connections_path().and_then(|path| transport::load_connections(&path)).unwrap_or_default();
    *cache = Some((std::time::Instant::now(), list.clone()));
    list
}

fn forget_saved() {
    *SAVED.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// The platform name the server list uses for this computer.
fn local_platform() -> &'static str {
    std::env::consts::OS
}

/// ModService.SESSION_SWITCH_TIMEOUT_MS: a Sessions-row switch fails when
/// the server has not switched within 10 s.
const SESSION_SWITCH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// What a Sessions-panel connect does once the remote server is signed in.
#[derive(Clone)]
pub(crate) enum PendingAction {
    /// Switch to this specific session ID after connecting.
    Open(String),
    OpenOnDisplay { session: String, display: DisplayId, source: WeakEntity<Desktop>, generation: u64, plan: placement::RemoteWindow },
    /// Create a new session (`session_new`) after connecting.
    NewSession,
}

impl PendingAction {
    pub(super) fn placement(&self) -> Option<placement::Saved> {
        match self {
            Self::OpenOnDisplay { plan, .. } => plan.placement(),
            _ => None,
        }
    }

    pub(super) fn display(&self, cx: &App) -> Result<Option<DisplayId>> {
        if let Self::OpenOnDisplay { display, session, source, generation, plan } = self {
            let source = source.upgrade().ok_or_else(|| anyhow::anyhow!("Source window closed"))?;
            let ui = source.read(cx);
            anyhow::ensure!(ui.connection_generation == *generation && ui.workspace == *session && plan.current(), "Source session or arrangement changed");
            return Ok(Some(*display));
        }
        Ok(None)
    }
}

/// Applies a queued Sessions-panel action (`Open` or `NewSession`) or the
/// saved profile's initial session onto a freshly connected remote `Desktop`.
pub(crate) fn apply_pending_action(
    desktop: &mut Desktop,
    profile: &SavedConnection,
    pending: Option<PendingAction>,
    cx: &mut Context<Desktop>,
) -> Result<()> {
    match pending {
        Some(PendingAction::NewSession) => {
            desktop.remote_initial_session = None;
            desktop.request(json!({"type": "session_new"}))?;
        }
        Some(PendingAction::OpenOnDisplay { session, source, generation, plan, .. }) => {
            if let Some(source) = source.upgrade() {
                crate::remote_launch::inherit_lease(&source, &cx.entity(), cx);
            }
            desktop.attach_remote_sibling(session, plan, source, generation, cx);
        }
        Some(PendingAction::Open(session)) => {
            desktop.remote_initial_session = Some(session);
        }
        None => {
            desktop.remote_initial_session =
                Some(super::view_state::initial_session(&profile.initial_session, &profile.url));
        }
    }
    Ok(())
}

/// Builds a synthetic connected `This computer` attachment from parked
/// `Desktop.local_return` targets when no live local window is open.
fn parked_local_attachment<'a>(
    attachments: &[Attachment],
    parked_workspaces: impl IntoIterator<Item = &'a str>,
    platform: &str,
) -> Option<Attachment> {
    if attachments.iter().any(|a| a.group == sessions_list::LOCAL) {
        return None;
    }
    let mut seen: Vec<&'a str> = Vec::new();
    for ws in parked_workspaces {
        if !ws.is_empty() && !seen.contains(&ws) {
            seen.push(ws);
        }
    }
    if seen.is_empty() {
        return None;
    }
    let sessions = seen.into_iter().map(|id| json!({"id": id})).collect();
    Some(Attachment {
        group: sessions_list::LOCAL.to_owned(),
        hostname: String::new(),
        platform: platform.to_owned(),
        connected: true,
        workspace: String::new(),
        sessions: Value::Array(sessions),
        viewer: None,
        system_usage: Value::Null,
    })
}

/// Chooses the remote window that holds the parked local session `requested`
/// (exact workspace match first; falls back to the first parked window when
/// `requested` is omitted or empty).
fn select_parked_local_owner<T: Copy>(
    owners: &[(T, &str)],
    requested: Option<&str>,
) -> Option<T> {
    if let Some(target) = requested.filter(|s| !s.is_empty())
        && let Some((owner, _)) = owners.iter().find(|(_, ws)| *ws == target)
    {
        return Some(*owner);
    }
    owners.first().map(|(owner, _)| *owner)
}

/// The latest panel or menu selection, awaiting its own reply. A switch to the
/// server's current session succeeds without a session_switched event.
pub(super) struct Switching {
    pub session: String,
    ticket: u64,
    timeout: Option<Task<()>>,
}

impl Switching {
    pub(super) fn menu(session: &str, ticket: u64) -> Self {
        Self { session: session.to_owned(), ticket, timeout: None }
    }

    pub(super) fn selected<'a>(pending: &'a Option<Self>, workspace: &'a str) -> &'a str {
        pending.as_ref().map_or(workspace, |s| s.session.as_str())
    }

    /// Whether `target` is already the effective session selection.
    /// While `session_new` or a detached-window switch is leaving `workspace`
    /// (`leaving_workspace == true`), re-selecting `workspace` is allowed.
    pub(super) fn is_current(
        pending: &Option<Self>,
        workspace: &str,
        target: &str,
        leaving_workspace: bool,
    ) -> bool {
        match pending.as_ref() {
            Some(switching) => switching.session == target,
            None => !leaving_workspace && workspace == target,
        }
    }

    fn finish(pending: &mut Option<Self>, ticket: u64) -> bool {
        pending.take_if(|s| s.ticket == ticket).is_some()
    }
}

/// Cancels an in-flight session selection (and any pending restore when
/// `cancel_restore` is true), returning tickets whose late errors must be
/// silently drained.
fn supersede_selection(
    pending: &mut Option<Switching>,
    remote_initial: &mut Option<String>,
    restoring: &mut Option<(u64, String)>,
    status: &mut String,
    cancel_restore: bool,
) -> [Option<u64>; 2] {
    let first = pending.take().map(|old| old.ticket);
    let second = if cancel_restore {
        *remote_initial = None;
        restoring.take().map(|(ticket, _)| ticket)
    } else {
        None
    };
    status.clear();
    [first, second]
}

fn finish_selection(
    pending: &mut Option<Switching>,
    ticket: u64,
    failed: bool,
) -> (bool, bool) {
    let panel = pending.as_ref().is_some_and(|s| s.timeout.is_some());
    let finished = Switching::finish(pending, ticket);
    (finished, finished && failed && panel)
}

fn timeout_selection(
    pending: &mut Option<Switching>,
    ticket: u64,
    close_state: &mut close::State,
) -> (bool, bool) {
    let (finished, show_status) = finish_selection(pending, ticket, true);
    if finished {
        close_state.supersede_switch(ticket);
    }
    (finished, show_status)
}

/// Whether a `session_closed` fallback switch should still run after `closed`
/// ended. Skip when an explicit switch to another session, a `session_new`, or
/// a detached-window switch is already in flight.
pub(super) fn should_fallback_on_session_close(
    closed: Option<&str>,
    switching: Option<&Switching>,
    creating_session: bool,
    detaching_switch: bool,
) -> bool {
    if creating_session || detaching_switch {
        return false;
    }
    !switching.is_some_and(|pending| Some(pending.session.as_str()) != closed)
}

impl Desktop {
    /// ModService._select_session: highlight the row and ask the server;
    /// only its own refusal or the timeout reports "Could not switch session".
    fn start_session_switch(&mut self, session: String, cx: &mut Context<Self>) -> Result<()> {
        self.session_status.clear();
        let ticket = self.send_workspace_request(json!({"type":"session_switch","name":session}))?;
        self.requests.push((ticket, None));
        let timeout = cx.spawn(async move |ui, cx| {
            cx.background_executor().timer(SESSION_SWITCH_TIMEOUT).await;
            let _ = ui.update(cx, |ui, cx| {
                if ui.timeout_session_selection(ticket) {
                    cx.notify();
                }
            });
        });
        self.session_switching = Some(Switching { session, ticket, timeout: Some(timeout) });
        Ok(())
    }

    pub(super) fn selection_is_current(&self, target: &str) -> bool {
        Switching::is_current(
            &self.session_switching,
            &self.workspace,
            target,
            self.close_state.creating_session()
                || matches!(self.detach_transfer, Some(DetachRequest::Switch(_))),
        )
    }

    pub(super) fn should_fallback_on_session_close(&self, closed: Option<&str>) -> bool {
        should_fallback_on_session_close(
            closed,
            self.session_switching.as_ref(),
            self.close_state.creating_session(),
            matches!(self.detach_transfer, Some(DetachRequest::Switch(_))),
        )
    }

    pub(super) fn supersede_session_selection(&mut self, cancel_restore: bool) {
        for ticket in supersede_selection(
            &mut self.session_switching,
            &mut self.remote_initial_session,
            &mut self.restoring_session,
            &mut self.session_status,
            cancel_restore,
        )
        .into_iter()
        .flatten()
        {
            self.close_state.supersede_switch(ticket);
        }
    }

    pub(super) fn finish_session_selection(&mut self, ticket: u64, failed: bool) {
        let (_, show_status) = finish_selection(&mut self.session_switching, ticket, failed);
        if show_status {
            self.session_status = self.label("Could not switch session");
        }
    }

    fn timeout_session_selection(&mut self, ticket: u64) -> bool {
        let (finished, show_status) =
            timeout_selection(&mut self.session_switching, ticket, &mut self.close_state);
        if show_status {
            self.session_status = self.label("Could not switch session");
        }
        finished
    }

    /// This window's connection as a Sessions group member.
    fn attachment(&self) -> Attachment {
        Attachment {
            group: self.session_group().to_owned(),
            hostname: self.resource_server.clone(),
            platform: if self.connection.client.is_remote() { self.server_platform.clone() } else { local_platform().into() },
            connected: !self.messages.server_lost(),
            workspace: self.workspace.clone(),
            sessions: self.sessions.clone(),
            viewer: (!self.background_server).then(|| self.host_window.window_id().as_u64()),
            system_usage: self.system_usage.clone(),
        }
    }

    /// Agents.refresh_body's `remote`: the server's display name
    /// (ConnectionName.display), empty for this computer.
    pub(super) fn remote_label(&self) -> String {
        let Some(url) = self.remote_url.as_deref() else { return String::new() };
        let name = saved_servers().into_iter().find(|s| s.url == url).map(|s| s.name).unwrap_or_default();
        sessions_list::display_name(&name, &self.resource_server, url)
    }

    /// Other GPUI windows, as (handle, group, connected).
    fn other_windows(&self, cx: &App) -> Vec<(WindowHandle<Desktop>, Attachment)> {
        self.other_desktops(cx).into_iter().map(|(handle, other)| (handle, other.attachment())).collect()
    }

    /// `SessionsList.rows` as this window sees it.
    pub(super) fn session_list_rows(&self, cx: &App) -> Value {
        let mut attachments = vec![self.attachment()];
        attachments.extend(self.other_windows(cx).into_iter().map(|(_, attachment)| attachment));
        let include_local = !cfg!(any(target_os = "android", target_os = "ios"));
        if include_local {
            let mut parked_workspaces = Vec::new();
            if self.can_return_home()
                && let Some((_, workspace)) = self.local_return.as_ref()
            {
                parked_workspaces.push(workspace.as_str());
            }
            let other_parked: Vec<String> = self
                .other_desktops(cx)
                .into_iter()
                .filter_map(|(_, other)| {
                    (!other.background_server && other.can_return_home()).then(|| other.local_return.as_ref().map(|(_, ws)| ws.clone()))?
                })
                .collect();
            parked_workspaces.extend(other_parked.iter().map(String::as_str));
            if let Some(parked) = parked_local_attachment(&attachments, parked_workspaces, local_platform()) {
                attachments.push(parked);
            }
        }
        let saved: Vec<Saved> = saved_servers()
            .into_iter()
            .map(|s| Saved { url: s.url, name: s.name, hostname: s.hostname, platform: s.platform })
            .collect();
        let mut groups = sessions_list::collect(&attachments, &saved, include_local, local_platform());
        // ModService._publish_sessions: a starting server shows its progress.
        for group in groups.iter_mut().filter(|g| !g.connected && !g.local) {
            // Read this window's own reconnect state directly from `&self`:
            // `session_list_rows` runs during `Desktop::render`, when this
            // `Desktop` entity is leased and cannot be re-borrowed via `cx`.
            if self.remote_url.as_deref() == Some(group.id.as_str())
                && self.messages.server_lost()
                && self.reconnecting
            {
                let locale = graffitty_client_core::localization::effective(None, &cx.global::<language::Preference>().0);
                group.progress = graffitty_client_core::localization::text(locale, "Connecting…").into_owned();
            } else {
                group.progress = crate::servers::server_progress(&group.id, cx);
            }
        }
        sessions_list::rows(&groups, &saved, Some(self.host_window.window_id().as_u64()))
    }

    /// The connected window holding `group`, other than this one.
    fn window_for_group(&self, group: &str, cx: &App) -> Option<WindowHandle<Desktop>> {
        self.other_windows(cx).into_iter()
            .find(|(_, a)| a.group == group && a.connected && a.viewer.is_some())
            .map(|(h, _)| h)
    }

    /// Shows the server `group` again if it is kept behind a window, then
    /// runs `then` on it. False when it is not.
    fn show_background_server(
        &self,
        group: &str,
        then: impl FnOnce(&mut Desktop, &mut Window, &mut Context<Desktop>) -> Result<()> + 'static,
        cx: &mut Context<Self>,
    ) -> bool {
        let own = crate::background_servers::find_behind(self.host_window, group, cx);
        let Some(desktop) = own.or_else(|| crate::background_servers::find(group, cx)) else { return false };
        cx.defer(move |cx| crate::background_servers::present(desktop, then, cx));
        true
    }

    /// Restores a parked local session (`Desktop.local_return`) on this window
    /// or the remote window that parked it. Returns `false` when none is parked.
    fn return_parked_local(&mut self, requested: Option<&str>, cx: &mut Context<Self>) -> bool {
        let mut owners: Vec<(Option<WindowHandle<Desktop>>, String)> = Vec::new();
        if self.can_return_home()
            && let Some((_, workspace)) = self.local_return.as_ref()
        {
            owners.push((None, workspace.clone()));
        }
        for handle in cx
            .windows()
            .into_iter()
            .filter_map(|w| w.downcast::<Desktop>())
            .filter(|handle| handle.window_id() != self.host_window.window_id())
        {
            if let Some(other) = handle.try_read(cx)
                && other.can_return_home()
                && let Some((_, workspace)) = other.local_return.as_ref()
            {
                owners.push((Some(handle), workspace.clone()));
            }
        }
        let refs: Vec<(Option<WindowHandle<Desktop>>, &str)> = owners
            .iter()
            .map(|(handle, ws)| (*handle, ws.as_str()))
            .collect();
        match select_parked_local_owner(&refs, requested) {
            Some(None) => {
                self.return_to_this_computer(cx);
                true
            }
            Some(Some(handle)) => {
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |ui, window, cx| {
                        if ui.can_return_home() {
                            window.activate_window();
                            ui.return_to_this_computer(cx);
                        }
                    });
                });
                true
            }
            None => false,
        }
    }

    /// Whether stepping by `delta` from this window's active session reaches
    /// another session across all connected servers (including parked local).
    pub(super) fn can_step_session(&self, delta: isize, cx: &App) -> bool {
        if self.messages.server_lost() {
            return false;
        }
        let rows = self.session_list_rows(cx);
        can_step_connected_session(
            &rows,
            self.session_group(),
            Switching::selected(&self.session_switching, &self.workspace),
            delta,
        )
    }

    /// Next/Previous session in Sessions-panel order across all connected servers,
    /// respecting the Sessions mod's `sessions.order` preference.
    pub(super) fn step_session(&mut self, delta: isize, cx: &mut Context<Self>) -> Result<()> {
        let rows = self.session_list_rows(cx);
        let order = self.mod_panels.borrow().shared_value("sessions.order");
        let flat = ordered_connected_sessions(&rows, order.as_ref());
        let Some((target_server, target_session)) = step_ordered_session(&flat, self.session_group(), Switching::selected(&self.session_switching, &self.workspace), delta) else {
            return Ok(());
        };
        if target_server == self.session_group() {
            return self.start_session_switch(target_session, cx);
        }
        if let Some(handle) = self.window_for_group(&target_server, cx) {
            let arrive = self.hand_over();
            return handle
                .update(cx, |ui, window, cx| {
                    arrive(ui, window, cx);
                    window.activate_window();
                    if !ui.selection_is_current(&target_session) {
                        ui.start_session_switch(target_session, cx)
                    } else {
                        Ok(())
                    }
                })
                .unwrap_or(Ok(()));
        }
        let session = target_session.clone();
        if self.show_background_server(&target_server, move |ui, _, cx| {
            if ui.selection_is_current(&session) { Ok(()) } else { ui.start_session_switch(session, cx) }
        }, cx) {
            return Ok(());
        }
        if target_server == sessions_list::LOCAL {
            self.return_parked_local(Some(&target_session), cx);
        }
        Ok(())
    }

    /// ModService's session actions; `None` for other actions.
    pub(super) fn session_action(&mut self, name: &str, args: &Value, win: &Window, cx: &mut Context<Self>) -> Option<Result<()>> {
        if !matches!(name, "SelectSession" | "NewSession" | "RenameSession" | "SessionContextMenu" | "ConnectServer" | "MoveServer") {
            return None;
        }
        let server = args["server"].as_str().unwrap_or(self.session_group()).to_owned();
        let session = args["session"].as_str().unwrap_or_default().to_owned();
        if name == "ConnectServer" {
            if server == self.session_group() && !self.messages.server_lost() {
                return Some(Ok(()));
            }
            if server == sessions_list::LOCAL {
                if let Some(handle) = self.window_for_group(&server, cx) {
                    let arrive = self.hand_over();
                    return Some(handle.update(cx, |ui, window, cx| {
                        arrive(ui, window, cx);
                        window.activate_window();
                    }));
                }
                if self.show_background_server(&server, |_, _, _| Ok(()), cx) || self.return_parked_local(None, cx) {
                    return Some(Ok(()));
                }
                return Some(self.open_local_session(LocalOpen::Connect, cx));
            }
            return Some(self.connect_server(server, None, cx));
        }
        if name == "MoveServer" {
            let target = args["target"].as_str().unwrap_or_default();
            let result = servers::connections_path()
                .and_then(|path| transport::reorder_connections(&path, &server, target, args["before"] != false));
            forget_saved();
            if let Err(error) = &result {
                eprintln!("Could not reorder servers: {error:#}");
            }
            let error = result.err().map(|_| self.label("Could not reorder servers."));
            self.publish_sessions_error(error);
            cx.notify();
            return Some(Ok(()));
        }
        let at = win.mouse_position();
        let requested = session.clone();
        let row = mod_panel::session_row_key(&server, &session);
        if name == "SessionContextMenu" {
            let Some(id) = session.strip_prefix('$').and_then(|s| s.parse().ok()) else { return Some(Ok(())) };
            let peer = if server == self.session_group() {
                None
            } else {
                let Some(target) = crate::background_servers::find_behind(self.host_window, &server, cx)
                    .or_else(|| crate::background_servers::find(&server, cx))
                    .or_else(|| self.window_for_group(&server, cx).and_then(|h| h.entity(cx).ok())) else { return Some(Ok(())) };
                Some(RowPeer::capture(target, server, cx))
            };
            self.title_context = Some((WorkspaceTarget::Session(id), at));
            self.session_row_menu(id, row, peer, cx);
            cx.notify();
            return Some(Ok(()));
        }
        let action = name.to_owned();
        let run = move |ui: &mut Desktop, cx: &mut Context<Desktop>| -> Result<()> {
            match action.as_str() {
                "SelectSession" => {
                    if ui.selection_is_current(&session) {
                        return Ok(());
                    }
                    // Like herdr's Spaces sidebar, the highlighted row is the only feedback.
                    ui.start_session_switch(session.clone(), cx)
                }
                "NewSession" => ui.request(json!({"type":"session_new"})),
                "RenameSession" => {
                    if let Some(id) = session.strip_prefix('$').and_then(|s| s.parse().ok()) {
                        ui.start_rename(WorkspaceTarget::Session(id));
                        cx.notify();
                    }
                    Ok(())
                }
                _ => unreachable!(),
            }
        };
        if server == self.session_group() {
            return Some(run(self, cx));
        }
        if let Some(handle) = self.window_for_group(&server, cx) {
            // Graffitty presents the window that holds the server, then acts
            // there.
            let arrive = self.hand_over();
            let result = handle.update(cx, |ui, window, cx| {
                arrive(ui, window, cx);
                window.activate_window();
                run(ui, cx)
            });
            return Some(result.and_then(|r| r));
        }
        if crate::background_servers::find(&server, cx).is_some() {
            self.show_background_server(&server, move |ui, _, cx| run(ui, cx), cx);
            return Some(Ok(()));
        }
        Some(match name {
            "NewSession" if server == sessions_list::LOCAL => self.open_local_session(LocalOpen::NewSession, cx),
            // A parked local session returns in place instead of opening the remote Servers window.
            "SelectSession" if server == sessions_list::LOCAL => {
                if self.return_parked_local(Some(&requested), cx) {
                    Ok(())
                } else {
                    self.open_local_session(LocalOpen::Select(requested), cx)
                }
            }
            // A saved server that is not open: connect, then open the chosen session or create a new one.
            "SelectSession" => {
                let pending = (!requested.is_empty()).then_some(PendingAction::Open(requested));
                self.connect_server(server, pending, cx)
            }
            "NewSession" => self.connect_server(server, Some(PendingAction::NewSession), cx),
            _ => Ok(()),
        })
    }

    /// Mobile keeps separate workspaces for swiping between servers.
    pub(super) fn session_target(&self) -> Option<WindowHandle<Desktop>> {
        self.host_window.downcast::<Desktop>().filter(|_| !cfg!(any(target_os = "ios", target_os = "android")))
    }

    /// Connect to the local server (started if needed) using `target`'s
    /// `auth_local` attach options so the server opens or creates one session atomically.
    fn open_local_session(&mut self, target: LocalOpen, cx: &mut Context<Self>) -> Result<()> {
        let descriptor = self.return_point().map(|(path, _)| path);
        let task = cx.background_spawn(async move {
            let descriptor = descriptor.map(Ok).unwrap_or_else(local_descriptor)?;
            let options = local_attach_options(&target);
            Connection::connect_or_start(&descriptor, &local_launch()?, &options)
        });
        let settings = self.window_settings();
        cx.spawn(async move |ui, cx| {
            let connection = task.await;
            cx.update(|cx| {
                let Some(source) = ui.upgrade() else { return };
                let target = source.read(cx).session_target();
                let opened = connection.and_then(|connection| match target {
                    Some(window) => servers::swap_for_connection(window, connection, settings, cx),
                    None => open_desktop(connection, settings, None, None, false, cx),
                });
                if let Err(error) = opened {
                    source.update(cx, |ui, cx| ui.result(Err(error), cx));
                }
            });
        })
        .detach();
        Ok(())
    }

    /// ModService "ConnectServer": connect with the saved password; the
    /// Servers window opens only when the server needs more or the attempt fails.
    pub(super) fn connect_server(&mut self, url: String, pending: Option<PendingAction>, cx: &mut Context<Self>) -> Result<()> {
        if let Some(handle) = self.window_for_group(&url, cx) {
            let arrive = self.hand_over();
            return handle.update(cx, |ui, window, cx| {
                arrive(ui, window, cx);
                window.activate_window();
            });
        }
        // One that is redialing dials at once when it is shown.
        let action = pending.clone();
        if !matches!(action, Some(PendingAction::OpenOnDisplay { .. })) && self.show_background_server(&url, move |ui, _, cx| {
            if ui.messages.server_lost() { ui.resume_reconnect.set(true); }
            match action {
                Some(PendingAction::NewSession) => ui.request(json!({"type":"session_new"})),
                Some(PendingAction::Open(session)) if !ui.selection_is_current(&session) => ui.start_session_switch(session, cx),
                _ => Ok(()),
            }
        }, cx) {
            return Ok(());
        }
        if url.starts_with("ssh://") {
            return self.connect_ssh_server(url, pending, cx);
        }
        let Some(profile) = saved_servers().into_iter().find(|p| p.url == url) else {
            return self.show_servers(cx);
        };
        if !profile.remember {
            return if pending.is_some() { self.prompt_session_password(profile, pending, cx) } else { self.show_servers(cx) };
        }
        self.connect_saved(profile, pending, |url| Ok(crate::vault::entry(url)?.get_password()?), cx)
    }

    pub(super) fn connect_saved(
        &mut self,
        profile: SavedConnection,
        pending: Option<PendingAction>,
        password_for: impl FnOnce(&str) -> Result<String> + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let url = profile.url.clone();
        if !cx.default_global::<crate::servers::Signing>().start(&url, pending) {
            return Ok(());
        }
        let stream = profile.chromium_stream;
        let task = cx.background_spawn({
            let url = url.clone();
            async move {
                let password = password_for(&url)?;
                Ok((crate::servers::sign_in_streaming(&url, &password, stream)?, password))
            }
        });
        let settings = self.window_settings();
        cx.refresh_windows();
        cx.spawn(async move |ui, cx| {
            let result: Result<_> = task.await;
            cx.update(|cx| {
                let pending = cx.default_global::<crate::servers::Signing>().0.remove(&url).flatten();
                cx.refresh_windows();
                let Some(source) = ui.upgrade() else { return };
                // Replacing the root needs exclusive access to the source Desktop.
                match result {
                    Ok((Authentication::Connected(transport), password)) => {
                        let target = source.read(cx).session_target();
                        if let Err(error) = servers::open_verified_server(target, settings, &profile, password, transport, None, pending, cx) {
                            // A remote failure must not disconnect the local session.
                            source.update(cx, |ui, cx| {
                                ui.messages.record(error.to_string());
                                cx.notify();
                            });
                        }
                    }
                    Ok((Authentication::CodeRequired(code), password)) => source.update(cx, |ui, cx| {
                        let prompt = ui.prompt_session_code_required(profile, password, code, pending, cx);
                        ui.result(prompt, cx);
                    }),
                    Err(error) => source.update(cx, |ui, cx| {
                        eprintln!("Connect to {} failed: {error:#}", profile.url);
                        let result = if pending.is_some() { ui.prompt_session_password(profile, pending, cx) } else { ui.show_servers(cx) };
                        ui.result(result, cx);
                    }),
                }
            });
        })
        .detach();
        Ok(())
    }
}

/// How `Desktop::open_local_session` attaches to the local server.
#[derive(Clone, Debug, PartialEq, Eq)]
enum LocalOpen {
    /// Reconnect to the last-viewed/oldest local session, or create one if none exists.
    Connect,
    /// Create a single new local session during `auth_local`.
    NewSession,
    /// Attach to a specific local session ID (falls back to `Connect` when empty).
    Select(String),
}

fn local_attach_options(target: &LocalOpen) -> AttachOptions {
    let mut options = AttachOptions::default();
    video::configure(&mut options);
    options.capabilities.insert("features".into(), json!(crate::osc_clipboard::FEATURES));
    match target {
        LocalOpen::NewSession => {
            options.workspace.clear();
            options.capabilities.insert("new_session".into(), json!(true));
        }
        LocalOpen::Select(session) if !session.is_empty() => {
            options.workspace = session.clone();
        }
        LocalOpen::Connect | LocalOpen::Select(_) => {
            options.workspace.clear();
            options.capabilities.insert("workspace_fallback".into(), json!(true));
        }
    }
    options
}

/// Flattens every connected server group's sessions in Sessions-panel order,
/// applying the `sessions.order` shared preference map per server group.
fn ordered_connected_sessions(rows: &Value, order: Option<&Value>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for group in rows.as_array().into_iter().flatten() {
        if group["connected"].as_bool() != Some(true) {
            continue;
        }
        let Some(server) = group["id"].as_str() else { continue };
        let mut sessions: Vec<String> = group["sessions"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| s["id"].as_str().map(str::to_owned))
            .collect();
        if let Some(custom) = order.and_then(|o| o.get(server)).and_then(Value::as_array) {
            let ids: Vec<&str> = custom.iter().filter_map(Value::as_str).collect();
            sessions.sort_by_key(|id| ids.iter().position(|&c| c == id.as_str()).unwrap_or(ids.len()));
        }
        for session in sessions {
            out.push((server.to_owned(), session));
        }
    }
    out
}

/// Steps by `delta` (wrapping) from `(server, session)` in `flat`.
fn step_ordered_session(
    flat: &[(String, String)],
    server: &str,
    session: &str,
    delta: isize,
) -> Option<(String, String)> {
    if flat.len() < 2 || delta == 0 {
        return None;
    }
    let current = flat.iter().position(|(g, s)| g == server && s == session)?;
    let next = (current as isize + delta).rem_euclid(flat.len() as isize) as usize;
    (next != current).then(|| flat[next].clone())
}

/// Whether `step_ordered_session` can move from `(server, session)` by `delta`
/// across connected server groups (`sessions.order` only permutes within groups).
fn can_step_connected_session(rows: &Value, server: &str, session: &str, delta: isize) -> bool {
    let flat = ordered_connected_sessions(rows, None);
    step_ordered_session(&flat, server, session, delta).is_some()
}

#[cfg(test)]
mod step_session_tests {
    use super::{PendingAction, ordered_connected_sessions, step_ordered_session};
    use serde_json::json;

    #[test]
    fn overlapping_clicks_can_return_to_the_original_session_before_the_first_reply() {
        use super::{Switching, Task};
        let selection = |session: &str, ticket| Some(Switching {
            session: session.to_owned(),
            ticket,
            timeout: Some(Task::ready(())),
        });
        let mut pending = selection("$2", 7);
        assert_eq!(Switching::selected(&pending, "$1"), "$2");
        pending = Some(Switching::menu("$1", 8));
        assert!(!Switching::finish(&mut pending, 7));
        assert_eq!(Switching::selected(&pending, "$2"), "$1");
        assert!(Switching::finish(&mut pending, 8));
        assert!(pending.is_none());
        assert!(!Switching::finish(&mut pending, 8));
    }

    #[test]
    fn explicit_selection_cancels_pending_restore_and_supersedes_its_ticket() {
        use super::{Switching, close, servers, supersede_selection};
        use graffitty_client_core::remote_state::restore_switch;

        let mut pending = None;
        let mut remote_initial = Some("$2".to_owned());
        let mut restoring = Some((41, "$2".to_owned()));
        let mut status = "Could not switch session".to_owned();
        let mut close_state = close::State::default();
        let mut empty = servers::EmptySession::default();

        // The restore path itself keeps remote_initial_session for retry on refusal.
        let kept = supersede_selection(&mut pending, &mut remote_initial, &mut restoring, &mut status, false);
        assert_eq!(kept, [None, None]);
        assert_eq!(remote_initial.as_deref(), Some("$2"));
        assert_eq!(restoring.as_ref().map(|(t, _)| *t), Some(41));

        // An explicit switch cancels remote_initial_session and supersedes the restore ticket
        // even when workspace was empty (so session_switching was None).
        let superseded = supersede_selection(&mut pending, &mut remote_initial, &mut restoring, &mut status, true);
        assert_eq!(superseded, [None, Some(41)]);
        assert!(remote_initial.is_none());
        assert!(restoring.is_none());
        assert!(status.is_empty());
        for ticket in superseded.into_iter().flatten() {
            close_state.supersede_switch(ticket);
        }

        // A subsequent session_list cannot revive restore_switch over the user's choice.
        let sessions = json!([{"id": "$3"}, {"id": "$4"}]);
        assert_eq!(restore_switch(&sessions, &mut remote_initial, "", None), None);
        // The late failure of the superseded restore ticket is silently consumed.
        assert_eq!(
            close_state.handle_session_reply(41, true, &mut empty, true, false),
            close::SessionReplyOutcome::Consumed
        );

        // Superseding an active panel switch also records its ticket.
        let mut pending = Some(Switching::menu("$3", 52));
        let superseded = supersede_selection(&mut pending, &mut remote_initial, &mut restoring, &mut status, true);
        assert_eq!(superseded, [Some(52), None]);
    }

    #[test]
    fn panel_switch_timeout_supersedes_late_failure_and_ignores_stale_timers() {
        use super::{Switching, Task, close, finish_selection, servers, timeout_selection};

        let mut pending = Some(Switching {
            session: "$2".to_owned(),
            ticket: 71,
            timeout: Some(Task::ready(())),
        });
        let mut close_state = close::State::default();
        let mut empty = servers::EmptySession::default();

        // A stale timer for another ticket does nothing.
        assert_eq!(timeout_selection(&mut pending, 70, &mut close_state), (false, false));
        assert!(pending.is_some());

        // Timeout clears pending, requests panel error status, and marks ticket 71 superseded.
        assert_eq!(timeout_selection(&mut pending, 71, &mut close_state), (true, true));
        assert!(pending.is_none());

        // Late error reply for ticket 71 is consumed without surfacing to Messages or a modal.
        assert_eq!(finish_selection(&mut pending, 71, true), (false, false));
        assert_eq!(
            close_state.handle_session_reply(71, true, &mut empty, false, false),
            close::SessionReplyOutcome::Consumed
        );

        // Late success reply after timeout also drains the superseded entry cleanly.
        let mut pending = Some(Switching {
            session: "$3".to_owned(),
            ticket: 72,
            timeout: Some(Task::ready(())),
        });
        assert_eq!(timeout_selection(&mut pending, 72, &mut close_state), (true, true));
        assert_eq!(
            close_state.handle_session_reply(72, false, &mut empty, false, false),
            close::SessionReplyOutcome::Unhandled
        );
        assert_eq!(
            close_state.handle_session_reply(72, true, &mut empty, false, false),
            close::SessionReplyOutcome::Unhandled
        );
    }

    #[test]
    fn reselecting_current_session_is_allowed_while_creating_or_detaching() {
        use super::Switching;

        // Idle on $1: re-selecting $1 is a no-op, selecting $2 is allowed.
        assert!(Switching::is_current(&None, "$1", "$1", false));
        assert!(!Switching::is_current(&None, "$1", "$2", false));

        // While session_new or DetachRequest::Switch is leaving $1 (pending == None),
        // re-selecting $1 is allowed so the user can return to $1 before the reply lands.
        assert!(!Switching::is_current(&None, "$1", "$1", true));
        assert!(!Switching::is_current(&None, "$1", "$2", true));

        // Once the return switch to $1 is in flight, clicking $1 again is deduplicated.
        let back = Some(Switching::menu("$1", 90));
        assert!(Switching::is_current(&back, "$1", "$1", true));
        assert!(!Switching::is_current(&back, "$1", "$2", true));
    }

    #[test]
    fn session_closed_fallback_skips_when_another_selection_is_in_flight() {
        use super::{Switching, should_fallback_on_session_close};

        // Ordinary close with no selection in flight falls back.
        assert!(should_fallback_on_session_close(Some("$1"), None, false, false));

        // Explicit switch to another session ($3) skips fallback for closed $1.
        let to_other = Switching::menu("$3", 10);
        assert!(!should_fallback_on_session_close(Some("$1"), Some(&to_other), false, false));

        // Switch targeting the closed session itself still falls back so the window is not stranded.
        let to_closed = Switching::menu("$1", 11);
        assert!(should_fallback_on_session_close(Some("$1"), Some(&to_closed), false, false));

        // In-flight session_new or DetachRequest::Switch skips fallback.
        assert!(!should_fallback_on_session_close(Some("$1"), None, true, false));
        assert!(!should_fallback_on_session_close(Some("$1"), None, false, true));
    }

    #[test]
    fn concurrent_row_selections_share_one_sign_in_per_server() {
        let mut signing = crate::servers::Signing::default();
        assert!(signing.start("alpha", None));
        assert!(!signing.start("alpha", Some(PendingAction::Open("$3".into()))));
        assert!(!signing.start("alpha", None));
        assert!(signing.start("beta", Some(PendingAction::NewSession)));
        assert!(matches!(signing.0.remove("alpha").flatten(), Some(PendingAction::Open(s)) if s == "$3"));
        assert!(matches!(signing.0.remove("beta").flatten(), Some(PendingAction::NewSession)));
    }

    #[test]
    fn ordered_sessions_steps_across_connected_servers_using_custom_order() {
        let rows = json!([
            {"id": "local", "connected": true, "sessions": [{"id": "$1"}, {"id": "$2"}]},
            {"id": "offline", "connected": false, "sessions": [{"id": "$9"}]},
            {"id": "remote", "connected": true, "sessions": [{"id": "$3"}, {"id": "$4"}]}
        ]);
        let order = json!({"local": ["$2", "$1"]});
        let flat = ordered_connected_sessions(&rows, Some(&order));
        assert_eq!(
            flat,
            vec![
                ("local".into(), "$2".into()),
                ("local".into(), "$1".into()),
                ("remote".into(), "$3".into()),
                ("remote".into(), "$4".into()),
            ]
        );
        assert_eq!(
            step_ordered_session(&flat, "local", "$1", 1),
            Some(("remote".into(), "$3".into()))
        );
        assert_eq!(
            step_ordered_session(&flat, "local", "$2", -1),
            Some(("remote".into(), "$4".into()))
        );
    }

    #[test]
    fn single_or_empty_session_step_is_a_noop_in_both_directions() {
        use graffitty_client_core::remote_state::adjacent_session;

        let one = vec![("local".to_owned(), "$1".to_owned())];
        assert_eq!(step_ordered_session(&one, "local", "$1", -1), None);
        assert_eq!(step_ordered_session(&one, "local", "$1", 1), None);
        assert_eq!(step_ordered_session(&[], "local", "$1", -1), None);
        assert_eq!(step_ordered_session(&[], "local", "$1", 1), None);

        let one_row = json!([{"id": "$1"}]);
        assert_eq!(adjacent_session(&one_row, "$1", -1), None);
        assert_eq!(adjacent_session(&one_row, "$1", 1), None);
        assert_eq!(adjacent_session(&json!([]), "$1", -1), None);
        assert_eq!(adjacent_session(&json!([]), "$1", 1), None);
    }

    #[test]
    fn parked_local_attachment_exposes_deduplicated_sessions_only_without_live_local() {
        use super::{Attachment, parked_local_attachment, select_parked_local_owner, sessions_list};
        let remote = Attachment {
            group: "wss://remote.example".into(),
            hostname: "buildbox".into(),
            platform: "linux".into(),
            connected: true,
            workspace: "$1".into(),
            sessions: json!([{"id": "$1"}]),
            viewer: Some(1),
            system_usage: serde_json::Value::Null,
        };
        let parked = parked_local_attachment(&[remote], ["$0", "$0", "", "$2"], "macos")
            .expect("parked local sessions appear when no local window is live");
        assert_eq!(parked.group, sessions_list::LOCAL);
        assert!(parked.connected);
        assert!(parked.workspace.is_empty());
        assert!(parked.viewer.is_none());
        assert_eq!(parked.sessions, json!([{"id": "$0"}, {"id": "$2"}]));

        // Live local attachment suppresses synthetic parked rows.
        let live_local = Attachment {
            group: sessions_list::LOCAL.into(),
            hostname: String::new(),
            platform: "macos".into(),
            connected: true,
            workspace: "$0".into(),
            sessions: json!([{"id": "$0"}]),
            viewer: Some(2),
            system_usage: serde_json::Value::Null,
        };
        assert!(parked_local_attachment(&[live_local], ["$0"], "macos").is_none());
        assert!(parked_local_attachment(&[], [""], "macos").is_none());

        // Owner selection matches the clicked parked session first, else falls back.
        let owners = [(10_u64, "$0"), (20_u64, "$2")];
        assert_eq!(select_parked_local_owner(&owners, Some("$2")), Some(20));
        assert_eq!(select_parked_local_owner(&owners, Some("$0")), Some(10));
        assert_eq!(select_parked_local_owner(&owners, Some("$9")), Some(10));
        assert_eq!(select_parked_local_owner(&owners, None), Some(10));
        assert_eq!(select_parked_local_owner::<u64>(&[], Some("$0")), None);
    }

    #[test]
    fn panel_switch_feedback_highlights_pending_clears_on_supersede_and_reports_active_failure() {
        use super::{Switching, Task, finish_selection, supersede_selection};

        let panel_switch = |session: &str, ticket| {
            Some(Switching {
                session: session.to_owned(),
                ticket,
                timeout: Some(Task::ready(())),
            })
        };

        // Clicking $3 while on $2 highlights $3 immediately and completes quietly on ack.
        let mut pending = panel_switch("$3", 10);
        assert_eq!(Switching::selected(&pending, "$2"), "$3");
        assert_eq!(finish_selection(&mut pending, 10, false), (true, false));
        assert!(pending.is_none());

        // Superseding $3 with $2 ignores $3's late refusal and keeps $2 selected without an error.
        let mut pending = panel_switch("$3", 11);
        let mut remote_initial = None;
        let mut restoring = None;
        let mut status = "Could not switch session".to_owned();
        assert_eq!(
            supersede_selection(&mut pending, &mut remote_initial, &mut restoring, &mut status, false),
            [Some(11), None]
        );
        assert!(status.is_empty());
        pending = panel_switch("$2", 12);
        assert_eq!(finish_selection(&mut pending, 11, true), (false, false));
        assert_eq!(Switching::selected(&pending, "$4"), "$2");
        assert_eq!(finish_selection(&mut pending, 12, false), (true, false));
        assert!(pending.is_none());

        // Direct failure on an active panel switch restores the displayed row and requests error text.
        let mut pending = panel_switch("$3", 13);
        assert_eq!(finish_selection(&mut pending, 13, true), (true, true));
        assert_eq!(Switching::selected(&pending, "$2"), "$2");

        // A menu switch (without a panel timeout) clears on failure without showing panel status.
        let mut menu_pending = Some(Switching::menu("$3", 14));
        assert_eq!(finish_selection(&mut menu_pending, 14, true), (true, false));
        assert!(menu_pending.is_none());
    }

    #[test]
    fn local_attach_options_match_connect_new_and_select_modes() {
        use super::{LocalOpen, local_attach_options};

        let new_opts = local_attach_options(&LocalOpen::NewSession);
        assert!(new_opts.workspace.is_empty());
        assert_eq!(new_opts.capabilities.get("new_session"), Some(&json!(true)));
        assert_eq!(new_opts.capabilities.get("workspace_fallback"), None);
        assert_eq!(
            new_opts.capabilities.get("features"),
            Some(&json!(crate::osc_clipboard::FEATURES))
        );

        let connect_opts = local_attach_options(&LocalOpen::Connect);
        assert!(connect_opts.workspace.is_empty());
        assert_eq!(connect_opts.capabilities.get("new_session"), None);
        assert_eq!(connect_opts.capabilities.get("workspace_fallback"), Some(&json!(true)));

        let select_opts = local_attach_options(&LocalOpen::Select("$2".into()));
        assert_eq!(select_opts.workspace, "$2");
        assert_eq!(select_opts.capabilities.get("new_session"), None);
        assert_eq!(select_opts.capabilities.get("workspace_fallback"), None);

        let empty_select_opts = local_attach_options(&LocalOpen::Select(String::new()));
        assert!(empty_select_opts.workspace.is_empty());
        assert_eq!(empty_select_opts.capabilities.get("new_session"), None);
        assert_eq!(
            empty_select_opts.capabilities.get("workspace_fallback"),
            Some(&json!(true))
        );
    }

    #[test]
    fn can_step_connected_session_enables_cross_server_and_parked_local_stepping() {
        use super::{Attachment, can_step_connected_session, parked_local_attachment, sessions_list};

        // Single connected server with one session cannot step even if an offline server exists.
        let single = json!([
            {"id": "wss://a.example", "connected": true, "sessions": [{"id": "$1"}]},
            {"id": "wss://offline.example", "connected": false, "sessions": [{"id": "$9"}]}
        ]);
        assert!(!can_step_connected_session(&single, "wss://a.example", "$1", 1));
        assert!(!can_step_connected_session(&single, "wss://a.example", "$1", -1));

        // Single session on current server + another connected server enables stepping in both directions.
        let cross_server = json!([
            {"id": "wss://a.example", "connected": true, "sessions": [{"id": "$1"}]},
            {"id": "wss://b.example", "connected": true, "sessions": [{"id": "$2"}]}
        ]);
        assert!(can_step_connected_session(&cross_server, "wss://a.example", "$1", 1));
        assert!(can_step_connected_session(&cross_server, "wss://a.example", "$1", -1));

        // Single session on a remote server + a parked local session enables stepping.
        let remote = Attachment {
            group: "wss://remote.example".into(),
            hostname: "buildbox".into(),
            platform: "linux".into(),
            connected: true,
            workspace: "$1".into(),
            sessions: json!([{"id": "$1"}]),
            viewer: Some(1),
            system_usage: serde_json::Value::Null,
        };
        let parked = parked_local_attachment(std::slice::from_ref(&remote), ["$0"], "macos")
            .expect("parked local attachment");
        let groups = sessions_list::collect(&[remote, parked], &[], true, "macos");
        let rows = sessions_list::rows(&groups, &[], Some(1));
        assert!(can_step_connected_session(&rows, "wss://remote.example", "$1", 1));
        assert!(can_step_connected_session(&rows, "wss://remote.example", "$1", -1));
        // Unknown current session cannot step.
        assert!(!can_step_connected_session(&rows, "wss://remote.example", "$99", 1));
    }
}

/// A row on another server. Keep the popup and its editor in the source
/// window, but issue requests only on the connection that supplied the row.
#[derive(Clone)]
pub(super) struct RowPeer {
    desktop: WeakEntity<Desktop>,
    menu: std::rc::Rc<()>,
    generation: u64,
    server: String,
}

impl RowPeer {
    fn capture(desktop: Entity<Desktop>, server: String, cx: &App) -> Self {
        let ui = desktop.read(cx);
        Self {
            desktop: desktop.downgrade(), menu: std::rc::Rc::new(()), generation: ui.connection_generation, server,
        }
    }

    fn live(&self, cx: &App) -> Option<Entity<Desktop>> {
        let desktop = self.desktop.upgrade()?;
        let ui = desktop.try_read(cx)?;
        (ui.connection_generation == self.generation && ui.session_group() == self.server
            && !ui.messages.server_lost()).then_some(desktop)
    }

    pub fn available(&self, cx: &App) -> bool { self.live(cx).is_some() }

    /// The session list and stop policy can change while the menu or
    /// confirmation is open. Always read them from the original connection.
    pub fn read<'a>(&self, cx: &'a App) -> Option<&'a Desktop> {
        self.live(cx)?.try_read(cx)
    }

    pub fn same_menu(&self, other: Option<&Self>) -> bool {
        other.is_some_and(|p| std::rc::Rc::ptr_eq(&self.menu, &p.menu))
    }

    /// Poll on behalf of the source. The peer can disappear before replying.
    pub fn request(&self, request: Value, cx: &mut Context<Desktop>,
        done: impl FnOnce(&mut Desktop, &Self, bool) + 'static) -> Option<u64> {
        let peer = self.live(cx)?;
        let ticket = peer.update(cx, |ui, _| ui.connection.client.request_async(request)).ok()?;
        let target = self.clone();
        cx.spawn(async move |source, cx| {
            let started = std::time::Instant::now();
            let success = loop {
                cx.background_executor().timer(std::time::Duration::from_millis(16)).await;
                let result = cx.update(|cx| {
                    let Some(peer) = target.live(cx) else { return Some(false) };
                    peer.update(cx, |ui, _| {
                        if let Some(reply) = ui.connection.client.take_reply(ticket) { return Some(reply.is_ok()); }
                        if started.elapsed() > std::time::Duration::from_secs(10) {
                            ui.connection.client.cancel_request(ticket);
                            return Some(false);
                        }
                        None
                    })
                });
                if let Some(ok) = result { break ok; }
            };
            let _ = source.update(cx, |ui, cx| { done(ui, &target, success); cx.notify(); });
        }).detach();
        Some(ticket)
    }
}
