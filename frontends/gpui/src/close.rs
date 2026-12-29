//! Close exactly the pane or tab that opened the confirmation dialog.
use super::*;

/// TerminalHost.request_close_terminal: a pane's close title, text and button.
/// A Filetree names itself even when its file viewer (a chromium it owns) is
/// open: the viewer detaches instead of closing.
fn pane_close_text(id: u64, metadata: &BTreeMap<u64, Value>) -> (&'static str, &'static str, &'static str) {
    if id >= pane_id::CHROMIUM_BASE {
        return (
            "Close chromium?",
            "Closing this chromium window discards unsaved page state in its tabs.",
            "Close chromium",
        );
    }
    if metadata.get(&id).is_some_and(|m| m["filetree"].is_object()) {
        return ("Close Filetree?", "The process running in this Filetree pane will stop.", "Close Pane");
    }
    let owns_chromium = metadata.iter().any(|(&key, m)| key >= pane_id::CHROMIUM_BASE && m["owner"].as_u64() == Some(id));
    (
        "Close terminal pane?",
        if owns_chromium {
            "Close this terminal pane and its attached chromiums? Running processes and unsaved chromium state will be lost."
        } else {
            "Running processes in this terminal pane will stop."
        },
        "Close Pane",
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Target {
    Workspace(WorkspaceTarget),
    Window,
    Application,
}

impl Target {
    pub(super) fn survives_switch(&self) -> bool {
        matches!(self, Self::Window | Self::Application)
    }
}

/// Requests a close dialog waits on, and the failure dialogs they leave.
#[derive(Default)]
pub(super) struct State {
    /// KillSessionDialog: `session_kill` in flight; both buttons disabled.
    kill_pending: bool,
    /// KillSessionDialog from a Sessions panel row menu shows only the row's
    /// name (or id when unnamed), not `"name  $id"`.
    kill_name_only: bool,
    peer: Option<sessions_panel::RowPeer>,
    /// The peer impact displayed by the most recent session confirmation.
    peer_stop_shown: std::cell::Cell<Option<bool>>,
    /// KillSessionDialog's inline error.
    kill_error: Option<&'static str>,
    /// Kill Server in flight (RemoteClient.closing_window).
    closing_server: bool,
    /// Quitting drops an isolated server owned by one of the workspace windows.
    quit_owns_server: bool,
    #[cfg(target_os = "macos")]
    detach_sheet_open: bool,
    /// Close Window's keyboard selection is Kill Server.
    pub(super) server_selected: bool,
    /// An AcceptDialog: title (may be empty) and text.
    pub failure: Option<(String, String)>,
    /// `session_switch` / `session_new` tickets and the dialog a failure shows.
    session_commands: BTreeMap<u64, SessionCommand>,
    /// Last measured window viewport for responsive modal scaling.
    viewport: Rc<std::cell::Cell<Option<Size<Pixels>>>>,
}

#[derive(Clone, Copy)]
enum SessionCommand {
    Switch,
    Superseded,
    Create,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SessionReplyOutcome {
    Unhandled,
    Consumed,
    Failure(&'static str, &'static str),
}

impl State {
    pub(super) fn creating_session(&self) -> bool {
        self.session_commands.values().any(|command| matches!(command, SessionCommand::Create))
    }

    pub(super) fn supersede_switch(&mut self, ticket: u64) {
        // Drain the old reply without turning its error into a modal or a notice.
        self.session_commands.insert(ticket, SessionCommand::Superseded);
    }

    pub(super) fn clear_session_commands(&mut self) {
        self.session_commands.clear();
    }

    pub(super) fn handle_session_reply(
        &mut self,
        ticket: u64,
        failed: bool,
        empty_session: &mut servers::EmptySession,
        unattached: bool,
        listed_empty: bool,
    ) -> SessionReplyOutcome {
        let Some(command) = self.session_commands.remove(&ticket) else {
            return SessionReplyOutcome::Unhandled;
        };
        if !failed {
            return SessionReplyOutcome::Unhandled;
        }
        if matches!(command, SessionCommand::Create)
            && empty_session.panel_creation_refused(unattached, listed_empty)
        {
            return SessionReplyOutcome::Consumed;
        }
        match command {
            SessionCommand::Superseded => SessionReplyOutcome::Consumed,
            SessionCommand::Switch => SessionReplyOutcome::Failure(
                "Could not switch session",
                "The session owner did not respond.",
            ),
            SessionCommand::Create => SessionReplyOutcome::Failure("", "Could not create session"),
        }
    }
}

/// RemoteConnection.request_action's default wait.
const REPLY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// Detach's DialogActionStyle colour.
const DETACH: u32 = 0x287346;
/// UIAccent.DANGER.
const DANGER: u32 = 0xff625c;

/// RemoteClient: every window's close button routes through
/// `request_close_window`.
pub(super) fn watch_close(window: &mut Window, cx: &mut Context<Desktop>) {
    let desktop = cx.weak_entity();
    window.on_window_should_close(cx, move |_, cx| {
        desktop
            .update(cx, |ui, cx| {
                ui.request_close_window(cx);
                false
            })
            .unwrap_or(true)
    });
}

impl Desktop {
    pub(super) fn detach_window(&mut self, cx: &mut Context<Self>) {
        if self.background_server {
            self.leave_background(cx);
            return;
        }
        self.disconnecting = true;
        self.prepare_monitor_close(cx);
        // RemoteClient.detach: a swapped-in remote window shows its local session again.
        if self.connection.client.is_remote()
            && let (Some(handle), Some(home)) = (self.host_window.downcast::<Desktop>(), self.local_return.clone())
        {
            let settings = self.window_settings();
            cx.defer(move |cx| servers::return_home(handle, home, settings, cx));
            return;
        }
        let handle = self.host_window;
        cx.defer(move |cx| {
            view_state::flush(handle, cx);
            let _ = handle.update(cx, |_, win, _| win.remove_window());
        });
    }

    /// Whether the quit question is open, or its Kill Server is running.
    #[cfg(target_os = "macos")]
    pub(super) fn asks_to_quit(&self) -> bool {
        self.pending_close == Some(Target::Application) || self.close_state.closing_server
    }

    #[cfg(target_os = "macos")]
    pub(super) fn prompt_application_quit(&mut self, owns_server: bool, cx: &mut Context<Self>) {
        self.close_state.quit_owns_server = owns_server;
        self.pending_close = Some(Target::Application);
        self.confirm_selected = !owns_server;
        self.close_state.server_selected = false;
        cx.notify();
    }

    pub(super) fn request_close_window(&mut self, cx: &mut Context<Self>) {
        // A second close must still work when the window's last frame is frozen.
        #[cfg(target_os = "macos")]
        if let Some(target @ (Target::Window | Target::Application)) = self.pending_close
            && !self.closes_owned_server(target)
            && let Some(handle) = self.host_window.downcast::<Desktop>()
        {
            cx.defer(move |cx| {
                let _ = handle.update(cx, |ui, window, cx| ui.offer_native_detach(target, window, cx));
            });
            return;
        }
        // RemoteClient.request_close_window: an offline server cannot be
        // stopped, but must not trap this window.
        if self.pending_close == Some(Target::Application) { return; }
        if self.messages.server_lost() && !self.connection.owns_server() {
            self.detach_window(cx);
            return;
        }
        if self.close_state.closing_server {
            return;
        }
        if cx
            .windows()
            .into_iter()
            .filter(|&w| w != self.host_window)
            .filter_map(|w| w.downcast::<Desktop>())
            .any(|w| !self.connection.owns_server() || w.read(cx).is_ok_and(|ui| ui.connection.descriptor == self.connection.descriptor))
        {
            self.detach_window(cx);
        } else {
            self.pending_close = Some(Target::Window);
            self.confirm_selected = !self.connection.owns_server();
            self.close_state.server_selected = false;
            cx.notify();
        }
    }

    /// AppKit can show this sheet independently of the workspace renderer.
    #[cfg(target_os = "macos")]
    fn offer_native_detach(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_state.detach_sheet_open || self.pending_close != Some(target) || self.closes_owned_server(target) {
            return;
        }
        self.close_state.detach_sheet_open = true;
        let (title, message, button, _) = self.close_labels(target, false, cx);
        let answer = window.prompt(
            gpui::PromptLevel::Info,
            &title,
            Some(&message),
            &[gpui::PromptButton::ok(self.label(button)), gpui::PromptButton::cancel(self.label("Cancel"))],
            cx,
        );
        cx.spawn(async move |ui, cx| {
            let detach = matches!(answer.await, Ok(0));
            let _ = ui.update(cx, |ui, cx| {
                ui.close_state.detach_sheet_open = false;
                // Quit can replace a window close while the sheet is open.
                if ui.pending_close != Some(target) || ui.closes_owned_server(target) {
                    return;
                }
                if detach {
                    let result = ui.finish_close(target, cx);
                    ui.result(result, cx);
                } else {
                    ui.pending_close = None;
                }
                cx.notify();
            });
        }).detach();
    }

    pub(super) fn request_conditional_close(&mut self, target: WorkspaceTarget) -> Result<()> {
        if self.pending_close.is_some() || self.close_request.is_some() {
            return Ok(());
        }
        let request = match target {
            WorkspaceTarget::Tab(tab) => json!({"type":"close_status","tabs":[tab],"panes":[]}),
            WorkspaceTarget::Pane(id) if id < pane_id::CHROMIUM_BASE => json!({"type":"close_status","tabs":[],"panes":[id]}),
            _ => {
                self.prompt_close(target);
                return Ok(());
            }
        };
        let ticket = self.connection.client.request_async(request)?;
        self.close_request = Some((ticket, target));
        self.requests.push((ticket, None));
        Ok(())
    }

    /// Whether closing `target` closes every remaining pane in this session.
    pub(super) fn affects_all_panes(&self, target: WorkspaceTarget) -> bool {
        closes_every_pane(&self.metadata, target)
    }

    pub fn prompt_close(&mut self, target: WorkspaceTarget) {
        self.pending_close = Some(Target::Workspace(target));
        self.confirm_selected = true;
        self.close_state.server_selected = false;
        self.close_state.kill_pending = false;
        self.close_state.kill_name_only = false;
        self.close_state.peer = None;
        self.close_state.peer_stop_shown.set(None);
        self.close_state.kill_error = None;
    }

    /// KillSessionDialog opened from a Sessions panel row's context menu
    /// (SessionContextMenu passes row.name, not SessionLabel.display).
    pub fn prompt_close_session_row(&mut self, id: u64, peer: Option<sessions_panel::RowPeer>) {
        self.prompt_close(WorkspaceTarget::Session(id));
        self.close_state.kill_name_only = true;
        self.close_state.peer = peer;
    }

    fn closes_owned_server(&self, target: Target) -> bool {
        match target {
            Target::Application => self.close_state.quit_owns_server,
            Target::Window => self.connection.owns_server(),
            Target::Workspace(_) => false,
        }
    }

    fn offers_kill_server(&self, target: Target) -> bool {
        matches!(target, Target::Window | Target::Application) && !self.closes_owned_server(target) && self.can_close_local_server()
    }

    /// Only a local window may stop its whole server.
    pub(super) fn can_close_local_server(&self) -> bool {
        !self.connection.client.is_remote() && !self.messages.server_lost()
    }

    /// Waits for `ticket`'s reply, as RemoteConnection.request_action:
    /// `None` when the server timed out or went away.
    fn await_reply(
        &mut self,
        ticket: u64,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Option<Result<Value>>, &mut Context<Self>) + 'static,
    ) {
        let generation = self.connection_generation;
        let mut done = Some(done);
        cx.spawn(async move |ui, cx| {
            let started = std::time::Instant::now();
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(16)).await;
                let finished = ui.update(cx, |ui, cx| {
                    if ui.connection_generation != generation { return true; }
                    let reply = match ui.connection.client.take_reply(ticket) {
                        Some(reply) => Some(reply),
                        None if started.elapsed() > REPLY_TIMEOUT || ui.messages.server_lost() => {
                            ui.connection.client.cancel_request(ticket);
                            None
                        }
                        None => return false,
                    };
                    if let Some(done) = done.take() {
                        done(ui, reply, cx);
                    }
                    cx.notify();
                    true
                });
                if !matches!(finished, Ok(false)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// KillSessionDialog._kill: the dialog stays, buttons disabled, until
    /// the reply; a failure shows inline.
    fn kill_session(&mut self, id: u64, cx: &mut Context<Self>) -> Result<()> {
        if self.close_state.kill_pending {
            return Ok(());
        }
        if let Some(peer) = &self.close_state.peer {
            let Some(owner) = peer.read(cx) else {
                self.close_state.kill_error = Some("Server is not connected");
                return Ok(());
            };
            let key = format!("${id}");
            let live = session_stops_server(&owner.sessions, &key, owner.stops_when_empty);
            if !peer_kill_allowed(self.close_state.peer_stop_shown.get(), live) {
                // Keep the question open until the new impact has been shown.
                self.close_state.kill_error = live.is_none().then_some("Could not kill session");
                cx.notify();
                return Ok(());
            }
            let request = json!({"type":"session_kill","name":key});
            let target = Target::Workspace(WorkspaceTarget::Session(id));
            self.close_state.kill_error = None;
            self.close_state.kill_pending = peer.request(request, cx, move |ui, source, ok| {
                if ui.pending_close != Some(target) || !source.same_menu(ui.close_state.peer.as_ref()) { return; }
                ui.close_state.kill_pending = false;
                if ok { ui.pending_close = None; } else { ui.close_state.kill_error = Some("Could not kill session"); }
            }).is_some();
            if !self.close_state.kill_pending { self.close_state.kill_error = Some("Server is not connected"); }
            return Ok(());
        }
        if self.messages.server_lost() {
            self.close_state.kill_error = Some("Server is not connected");
            return Ok(());
        }
        let ticket = self.connection.client.request_async(json!({"type":"session_kill","name":format!("${id}")}))?;
        self.close_state.kill_pending = true;
        self.close_state.kill_error = None;
        let target = Target::Workspace(WorkspaceTarget::Session(id));
        self.await_reply(ticket, cx, move |ui, reply, _| {
            ui.close_state.kill_pending = false;
            if ui.pending_close != Some(target) {
                return;
            }
            match reply {
                Some(Ok(_)) => ui.pending_close = None,
                _ => ui.close_state.kill_error = Some("Could not kill session"),
            }
        });
        Ok(())
    }

    /// RemoteClient._close_local_server: `close_server`, then detach; a
    /// refusal shows "Could not kill server".
    fn close_local_server(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let application = self.pending_close.take() == Some(Target::Application);
        if self.close_state.closing_server || !self.can_close_local_server() {
            return Ok(());
        }
        let ticket = self.connection.client.request_async(json!({"type":"close_server"}))?;
        self.close_state.closing_server = true;
        self.await_reply(ticket, cx, move |ui, reply, cx| match reply {
            Some(Err(error)) => {
                ui.close_state.closing_server = false;
                let message = error.to_string();
                let message = if message.is_empty() { ui.label("The session owner did not respond.") } else { message };
                ui.close_state.failure = Some((ui.label("Could not kill server"), message));
            }
            // A server that went away while closing has closed.
            _ if application => cx.quit(),
            _ => ui.detach_window(cx),
        });
        Ok(())
    }

    /// LiveSessionMenu.switch_to / create: remember which session request
    /// shows a failure dialog.
    pub(super) fn expect_session_reply(&mut self, ticket: u64, value: &Value) {
        let command = match value["type"].as_str() {
            Some("session_switch") => {
                if let Some(name) = value["name"].as_str() {
                    self.session_switching = Some(super::sessions_panel::Switching::menu(name, ticket));
                }
                SessionCommand::Switch
            }
            Some("session_new") => {
                if self.workspace.is_empty() && self.connection.client.is_remote() {
                    self.remote_initial_session.get_or_insert_with(String::new);
                }
                self.empty_session.note_creation_request();
                SessionCommand::Create
            }
            _ => return,
        };
        self.close_state.session_commands.insert(ticket, command);
    }

    /// Return true when the error has been handled or superseded.
    pub(super) fn session_reply(&mut self, ticket: u64, failed: bool) -> bool {
        match self.close_state.handle_session_reply(
            ticket,
            failed,
            &mut self.empty_session,
            self.workspace.is_empty(),
            self.sessions.as_array().is_some_and(Vec::is_empty),
        ) {
            SessionReplyOutcome::Unhandled => false,
            SessionReplyOutcome::Consumed => true,
            SessionReplyOutcome::Failure(title, text) => {
                let title = if title.is_empty() { String::new() } else { self.label(title) };
                self.close_state.failure = Some((title, self.label(text)));
                true
            }
        }
    }

    /// Keys while a close or failure dialog is open. True when one took it.
    pub(super) fn close_dialog_key(&mut self, k: &Keystroke, action: input::KeyAction, cx: &mut Context<Self>) -> Result<bool> {
        if self.close_state.failure.is_some() {
            if dismiss_failure_dialog(&mut self.close_state.failure, &mut self.held, &k.key, action) {
                cx.notify();
            }
            return Ok(true);
        }
        let Some(target) = self.pending_close else { return Ok(false) };
        if action == input::KeyAction::Release {
            self.held.remove(&k.key);
        }
        if action == input::KeyAction::Press {
            // The dialog owns the release even if this press closes it and its focused pane.
            self.held.insert(k.key.clone());
            let server = self.offers_kill_server(target);
            match k.key.as_str() {
                _ if self.close_state.kill_pending => {}
                "escape" => self.pending_close = None,
                // Cancel, optional Kill Server, then the primary action.
                "tab" | "right" | "left" => {
                    let confirm = if server { 2 } else { 1 };
                    let at = if self.confirm_selected { confirm } else { usize::from(self.close_state.server_selected) };
                    let backwards = k.key == "left" || (k.key == "tab" && k.modifiers.shift);
                    let next = (at + if backwards { confirm } else { 1 }) % (confirm + 1);
                    self.close_state.server_selected = server && next == 1;
                    self.confirm_selected = next == confirm;
                }
                "enter" | "space" if server && self.close_state.server_selected => self.close_local_server(cx)?,
                "enter" | "space" if self.confirm_selected => self.finish_close(target, cx)?,
                "enter" | "space" => self.pending_close = None,
                _ => {}
            }
            cx.notify();
        }
        Ok(true)
    }
    pub fn finish_close(&mut self, target: Target, cx: &mut Context<Self>) -> Result<()> {
        if self.pending_close.take() != Some(target) {
            return Ok(());
        }
        if target == Target::Application {
            cx.quit();
            return Ok(());
        }
        let Target::Workspace(target) = target else {
            self.detach_window(cx);
            return Ok(());
        };
        match target {
            WorkspaceTarget::Session(id) => {
                self.pending_close = Some(Target::Workspace(target));
                self.kill_session(id, cx)
            }
            WorkspaceTarget::Tab(id) if self.state.tabs.contains_key(&id) => {
                self.request(json!({"type":"close_group","session":id,"tab":id}))
            }
            WorkspaceTarget::Pane(id) if self.metadata.contains_key(&id) => {
                if id < pane_id::CHROMIUM_BASE {
                    self.request(json!({"type":"close","session":id}))
                } else if let Some(owner) = self.metadata[&id]["owner"].as_u64() {
                    self.request(json!({"type":"rpc","session":owner,"method":"chromium.close","params":{"chromium":pane_id::address(id)}}))
                } else {
                    Ok(())
                }
            }
            _ => Ok(()),
        }
    }
    /// The close and kill confirmations: title, text, confirm button and the
    /// confirm button's DialogActionStyle colour (and trash icon).
    fn close_labels(&self, target: Target, offer_kill_server: bool, cx: &App) -> (String, String, &'static str, Option<(u32, bool)>) {
        let (title, message, button) = match target {
            Target::Application if self.close_state.quit_owns_server => (
                "Quit Graffitty?",
                "Quit Graffitty? Running processes and unsaved chromium state will be lost.",
                "Quit",
            ),
            Target::Application => (
                "Quit Graffitty?",
                if offer_kill_server {
                    "Detach and Quit keeps every session running for later. Kill Server ends every session on this computer, including detached sessions."
                } else {
                    "Detach and Quit keeps every session running for later."
                },
                "Detach and Quit",
            ),
            Target::Window if self.connection.owns_server() => (
                "Close window?",
                "Close all workspaces in this window? Running processes and unsaved chromium state will be lost.",
                "Close Window",
            ),
            Target::Window if offer_kill_server => (
                "Close window?",
                "Detach keeps every session running for later. Kill Server ends every session on this computer, including detached sessions.",
                "Detach",
            ),
            Target::Window => (
                "Close window?",
                "Detach keeps the session running for later.",
                "Detach",
            ),
            Target::Workspace(WorkspaceTarget::Session(_)) => (
                "Kill session %s?",
                "End all panes and running programs in this session? This cannot be undone.",
                "Kill Session",
            ),
            Target::Workspace(WorkspaceTarget::Tab(_)) => (
                "Close tab?",
                "Close all terminals and chromiums in this tab? Running processes and unsaved chromium state will be lost.",
                "Close Tab",
            ),
            Target::Workspace(WorkspaceTarget::Pane(id)) => pane_close_text(id, &self.metadata),
        };
        let affects_all = match target {
            Target::Window | Target::Application => false,
            Target::Workspace(target) => self.affects_all_panes(target),
        };
        let mut message = self.label(message);
        // Terminals this one started close too, in any tab: say how many in all.
        if let Target::Workspace(target) = target {
            let count = closing_terminals(&self.metadata, target).len();
            if count > 1 {
                message.push_str("\n\n");
                message.push_str(&self.label("Terminals that will close: %d").replace("%d", &count.to_string()));
            }
        }
        // UIAccent.DANGER with a trash icon, Close Tab, Close Window and Close
        // Session alike.
        let danger = Some((DANGER, true));
        if self.closes_owned_server(target) {
            return (self.label(title), message, button, danger);
        }
        if matches!(target, Target::Window | Target::Application) {
            // RemoteClient.request_close_window: a green Detach.
            return (self.label(title), message, button, Some((DETACH, false)));
        }
        if let Target::Workspace(WorkspaceTarget::Session(id)) = target {
            // KillSessionDialog: the session in the title, the server's fate
            // below, and the largest thing it ends on the button.
            let key = format!("${id}");
            let owner = match &self.close_state.peer {
                Some(peer) => peer.read(cx),
                None => Some(self),
            };
            let sessions = owner.and_then(|ui| ui.sessions.as_array());
            let name = sessions.and_then(|sessions| {
                let row = sessions.iter().find(|row| row["id"] == key)?;
                ["name", "automatic_name"].iter()
                    .find_map(|field| row[*field].as_str().filter(|s| !s.is_empty()))
            });
            let label = if self.close_state.kill_name_only {
                let row_name = sessions.and_then(|sessions| {
                    let row = sessions.iter().find(|row| row["id"] == key)?;
                    row["name"].as_str().filter(|s| !s.is_empty())
                });
                row_name.unwrap_or(&key).to_owned()
            } else {
                // SessionLabel.display joins name and id with two spaces.
                name.map_or_else(|| key.clone(), |name| format!("{name}  {key}"))
            };
            let stops = owner.and_then(|ui| session_stops_server(&ui.sessions, &key, ui.stops_when_empty));
            if self.close_state.peer.is_some() {
                self.close_state.peer_stop_shown.set(stops);
            }
            if let Some(stops) = stops {
                message.push_str("\n\n");
                message.push_str(&self.label(if stops {
                    "This is the server’s last session. Closing it will also stop the server."
                } else {
                    "The server will stay running."
                }));
            }
            if stops == Some(true) {
                return (self.label("Stop server?"), message, "Stop Server", danger);
            }
            return (self.label(title).replace("%s", &label), message, button, danger);
        }
        if affects_all {
            let warning =
                self.label("This closes the remaining panes in session “%s” and ends the session.");
            message.push_str("\n\n");
            message.push_str(&warning.replace("%s", &self.workspace));
        }
        // TerminalHost._name_largest_close names the session or server for
        // tabs and panes alike.
        if affects_all && matches!(target, Target::Workspace(WorkspaceTarget::Pane(_) | WorkspaceTarget::Tab(_))) {
            if let Some(sessions) = self.sessions.as_array()
                && sessions.iter().any(|s| s["id"] == self.workspace)
            {
                let stopping = self.stops_when_empty && sessions.len() == 1;
                let warning = if stopping {
                    "This is the server’s last session. Closing it will also stop the server."
                } else {
                    "The server will stay running."
                };
                message.push_str("\n\n");
                message.push_str(&self.label(warning));
                if stopping {
                    return (self.label("Stop server?"), message, "Stop Server", danger);
                }
            }
            return (self.label("Close session?"), message, "Close Session", danger);
        }
        (self.label(title), message, button, danger)
    }

    /// Drawn above every deferred popup ([`super::context_menu::MODAL_LAYER`]):
    /// a menu left open under a native close request cannot take a click.
    pub fn close_dialog(&self, target: Target, cx: &mut Context<Self>) -> AnyElement {
        let server = self.offers_kill_server(target);
        let (title, message, button, danger) = self.close_labels(target, server, cx);
        let pending = self.close_state.kill_pending;
        // Close Window is 640 pt with Kill Server, else 420; Close Tab is 480
        // (TerminalHost.request_close_tab); pane and session are 460.
        let width = match target {
            Target::Window | Target::Application if server => 640.,
            Target::Window | Target::Application => 420.,
            Target::Workspace(WorkspaceTarget::Tab(_)) => 480.,
            Target::Workspace(_) => 460.,
        };
        let measure = self.close_state.viewport.clone();
        let viewport = self
            .close_state
            .viewport
            .get()
            .or_else(|| self.resize_anchor.map(|([w, h], ..)| size(px(w), px(h))));
        let scale = viewport.map_or(1., |v| crate::rename::chrome::fit_scale(v, [width, 220.]));
        // DialogTheme buttons; the keyboard-selected one has the focus ring.
        let key_button = |id: &'static str, label: String, selected: bool, style: Option<(u32, bool)>| {
            let face = crate::rename::chrome::button_face_scaled(id, !pending, selected, scale, style.map(|(color, _)| color));
            face.aria_label(label.clone())
                .when(style.is_some_and(|(_, trash)| trash), |button| button.gap(px(6. * scale)).child(
                    svg().path("trash-2.svg").size(px(14. * scale)).flex_none().text_color(gpui::white()),
                ))
                .child(label)
        };
        let kill_server = server.then(|| {
            key_button("kill-server", self.label("Kill Server"), self.close_state.server_selected, Some((DANGER, true)))
            .track_focus(&self.kill_server_focus)
            .on_click(cx.listener(|ui, _, window, cx| {
                let r = ui.close_local_server(cx);
                ui.result(r, cx);
                cx.notify();
                Self::request_redraw(window);
            }))
        });
        gpui::deferred(crate::rename::chrome::backdrop()
            .bg(rgba(0x00000060))
            .occlude()
            .child(
                canvas(
                    move |_, w, _| {
                        let vp = w.viewport_size();
                        if measure.replace(Some(vp)) != Some(vp) {
                            w.request_animation_frame();
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .child(
                // ResponsiveDialogs: at most the room left on a phone; the
                // message wraps and the dialog scrolls past that.
                crate::rename::chrome::panel_scaled(scale)
                    .id("close-dialog")
                    .w(px(width * scale))
                    .max_w_full()
                    .max_h_full()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(12. * scale))
                    .child(crate::rename::chrome::title(title))
                    .child(div().whitespace_normal().child(message))
                    .children(self.close_state.kill_error.map(|error| div().whitespace_normal().child(self.label(error))))
                    .child(
                        crate::rename::chrome::actions()
                            .child(
                                key_button(
                                    "cancel-close",
                                    self.label("Cancel"),
                                    !self.confirm_selected && !self.close_state.server_selected,
                                    None,
                                )
                                .track_focus(&self.cancel_close_focus)
                                .on_click(cx.listener(
                                    |ui, _, window, cx| {
                                        if ui.close_state.kill_pending {
                                            return;
                                        }
                                        ui.pending_close = None;
                                        cx.notify();
                                        Self::request_redraw(window);
                                    },
                                )),
                            )
                            .children(kill_server)
                            .child(
                                key_button(
                                    "confirm-close",
                                    self.label(button),
                                    self.confirm_selected,
                                    danger,
                                )
                                .track_focus(&self.confirm_close_focus)
                                .on_click(cx.listener(
                                    move |ui, _, window, cx| {
                                        if ui.close_state.kill_pending {
                                            return;
                                        }
                                        let r = ui.finish_close(target, cx);
                                        ui.result(r, cx);
                                        cx.notify();
                                        Self::request_redraw(window);
                                    },
                                )),
                            ),
                    ),
            ))
        .with_priority(super::context_menu::MODAL_LAYER)
        .into_any_element()
    }

    /// AcceptDialog for a failed session command or Kill Server.
    pub fn failure_dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (title, text) = self.close_state.failure.clone()?;
        let measure = self.close_state.viewport.clone();
        let viewport = self
            .close_state
            .viewport
            .get()
            .or_else(|| self.resize_anchor.map(|([w, h], ..)| size(px(w), px(h))));
        let scale = viewport.map_or(1., |v| crate::rename::chrome::fit_scale(v, [420., 180.]));
        Some(gpui::deferred(
            crate::rename::chrome::backdrop()
                .bg(rgba(0x00000060))
                .occlude()
                .child(
                    canvas(
                        move |_, w, _| {
                            let vp = w.viewport_size();
                            if measure.replace(Some(vp)) != Some(vp) {
                                w.request_animation_frame();
                            }
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                )
                .child(
                    crate::rename::chrome::panel_scaled(scale)
                        .id("failure-dialog")
                        .w(px(420. * scale))
                        .max_w_full()
                        .max_h_full()
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap(px(12. * scale))
                        .when(!title.is_empty(), |panel| panel.child(crate::rename::chrome::title(title)))
                        .child(div().whitespace_normal().child(text))
                        .child(
                            crate::rename::chrome::actions().child(
                                crate::rename::chrome::button_scaled("failure-ok", self.label("OK"), true, true, scale)
                                    .on_click(cx.listener(|ui, _, _, cx| {
                                        ui.close_state.failure = None;
                                        cx.notify();
                                    })),
                            ),
                        ),
                ),
        ).with_priority(super::context_menu::MODAL_LAYER).into_any_element())
    }
}

fn session_stops_server(sessions: &Value, key: &str, stops_when_empty: bool) -> Option<bool> {
    let rows = sessions.as_array()?;
    rows.iter().any(|row| row["id"] == key).then_some(stops_when_empty && rows.len() == 1)
}

fn peer_kill_allowed(shown: Option<bool>, live: Option<bool>) -> bool {
    matches!((shown, live), (Some(_), Some(false)) | (Some(true), Some(true)))
}

/// RemoteSessionBackend.session_close_impact: every pane closes, counting
/// a chromium whose owner terminal closes, in any tab. The server's
/// `close_group` closes the tab's terminals, and each retires the chromiums
/// it owns (`Server::close`).
fn closes_every_pane(metadata: &BTreeMap<u64, Value>, target: WorkspaceTarget) -> bool {
    let terminals = closing_terminals(metadata, target);
    let closing = |id: u64, meta: &Value| terminals.contains(&id) || match target {
        WorkspaceTarget::Session(_) => false,
        WorkspaceTarget::Tab(tab) => meta["tab"].as_u64() == Some(tab),
        WorkspaceTarget::Pane(pane) => id == pane,
    };
    !metadata.is_empty()
        && metadata.iter().all(|(&id, meta)| {
            closing(id, meta)
                || meta["owner"].as_u64().is_some_and(|owner| metadata.get(&owner).is_some_and(|m| closing(owner, m)))
        })
}

/// Every terminal closing `target` ends, with those they started (the
/// server's `Server::close`). Empty for a session: it may be another one.
fn closing_terminals(metadata: &BTreeMap<u64, Value>, target: WorkspaceTarget) -> std::collections::BTreeSet<u64> {
    let terminals = || metadata.iter().filter(|(id, _)| **id < pane_id::CHROMIUM_BASE);
    let links: Vec<_> = terminals().filter(|(_, m)| m["dies_with_parent"] == true)
        .filter_map(|(&id, m)| Some((id, m["spawned_by"].as_u64()?))).collect();
    let roots = terminals().filter(|(id, m)| match target {
        WorkspaceTarget::Session(_) => false,
        WorkspaceTarget::Tab(tab) => m["tab"].as_u64() == Some(tab),
        WorkspaceTarget::Pane(pane) => **id == pane,
    }).map(|(&id, _)| id);
    graffitty_workspace_core::closing::closing_with(roots, &links)
}

#[cfg(test)]
mod session_request_tests {
    use super::{SessionCommand, SessionReplyOutcome, State, servers};

    #[test]
    fn disconnect_drops_old_session_waiters_without_consuming_the_new_owners_reply() {
        let mut state = State::default();
        let mut empty = servers::EmptySession::default();
        state.session_commands.insert(1, SessionCommand::Switch);
        state.session_commands.insert(2, SessionCommand::Create);
        state.supersede_switch(3);
        state.clear_session_commands();
        state.session_commands.insert(4, SessionCommand::Create);
        for ticket in [1, 2, 3] {
            assert_eq!(
                state.handle_session_reply(ticket, true, &mut empty, false, false),
                SessionReplyOutcome::Unhandled
            );
            assert!(state.creating_session());
        }
        assert_eq!(state.handle_session_reply(4, false, &mut empty, false, false), SessionReplyOutcome::Unhandled);
        assert!(!state.creating_session());
        assert!(state.session_commands.is_empty());
    }

    #[test]
    fn creation_waits_for_its_own_reply_and_ends_on_disconnect() {
        let mut state = State::default();
        state.session_commands.insert(1, SessionCommand::Switch);
        assert!(!state.creating_session());
        state.session_commands.insert(2, SessionCommand::Create);
        state.supersede_switch(1);
        assert!(matches!(state.session_commands.remove(&1), Some(SessionCommand::Superseded)));
        assert!(state.creating_session());
        state.session_commands.remove(&2);
        assert!(!state.creating_session());
        state.session_commands.insert(3, SessionCommand::Create);
        state.clear_session_commands();
        assert!(!state.creating_session());
    }

    #[test]
    fn superseded_late_replies_are_consumed_on_error_and_drained_on_success() {
        let mut state = State::default();
        let mut empty = servers::EmptySession::default();
        // A late failure for a superseded or timed-out switch is consumed silently.
        state.supersede_switch(11);
        assert_eq!(
            state.handle_session_reply(11, true, &mut empty, false, false),
            SessionReplyOutcome::Consumed
        );
        // Once drained, a duplicate lookup is unhandled.
        assert_eq!(
            state.handle_session_reply(11, true, &mut empty, false, false),
            SessionReplyOutcome::Unhandled
        );
        // A late success also removes the superseded entry without leaking it.
        state.supersede_switch(12);
        assert_eq!(
            state.handle_session_reply(12, false, &mut empty, false, false),
            SessionReplyOutcome::Unhandled
        );
        assert_eq!(
            state.handle_session_reply(12, true, &mut empty, false, false),
            SessionReplyOutcome::Unhandled
        );
        // An active switch failure still reports a modal failure.
        state.session_commands.insert(13, SessionCommand::Switch);
        assert_eq!(
            state.handle_session_reply(13, true, &mut empty, false, false),
            SessionReplyOutcome::Failure("Could not switch session", "The session owner did not respond.")
        );
    }
}

#[cfg(test)]
mod close_impact_tests {
    use super::{Target, closes_every_pane, pane_id, BTreeMap, WorkspaceTarget, json};

    #[test]
    fn peer_kill_requires_a_new_warning_when_the_other_session_ends() {
        use super::{peer_kill_allowed, session_stops_server};
        let mut rows = json!([{"id":"$1"}, {"id":"$2"}]);
        let shown = session_stops_server(&rows, "$1", true);
        assert_eq!(shown, Some(false));
        assert!(peer_kill_allowed(shown, shown));
        rows.as_array_mut().unwrap().pop();
        let live = session_stops_server(&rows, "$1", true);
        assert_eq!(live, Some(true));
        assert!(!peer_kill_allowed(shown, live));
        assert!(peer_kill_allowed(live, live));
        assert!(peer_kill_allowed(shown, session_stops_server(&rows, "$1", false)));
        assert!(!peer_kill_allowed(shown, session_stops_server(&rows, "$2", true)));
    }

    #[test]
    fn a_session_switch_only_invalidates_workspace_close_requests() {
        assert!(Target::Window.survives_switch());
        assert!(Target::Application.survives_switch());
        assert!(!Target::Workspace(WorkspaceTarget::Tab(1)).survives_switch());
    }

    /// A tab's terminal owns a chromium in another tab. Closing the
    /// tab retires that chromium too and ends the session, so the
    /// dialog warns (and names the server's fate).
    #[test]
    fn closing_a_tab_counts_the_chromiums_its_terminals_own_elsewhere() {
        let page = pane_id::CHROMIUM_BASE + 1;
        let metadata = BTreeMap::from([(1, json!({"tab": 1})), (page, json!({"tab": 2, "owner": 1}))]);
        assert!(closes_every_pane(&metadata, WorkspaceTarget::Tab(1)), "the owned chromium closes with t1");
        assert!(!closes_every_pane(&metadata, WorkspaceTarget::Tab(2)), "closing the chromium's tab leaves t1");
        // Another terminal elsewhere keeps the session.
        let mut kept = metadata.clone();
        kept.insert(3, json!({"tab": 3}));
        assert!(!closes_every_pane(&kept, WorkspaceTarget::Tab(1)));
        // A chromium owned by a terminal outside the tab stays.
        let other = BTreeMap::from([(1, json!({"tab": 1})), (3, json!({"tab": 3})), (page, json!({"tab": 1, "owner": 3}))]);
        assert!(!closes_every_pane(&other, WorkspaceTarget::Tab(1)));
        assert!(!closes_every_pane(&other, WorkspaceTarget::Tab(3)), "t1 stays");
    }

    #[test]
    fn closing_counts_the_terminals_that_were_started_from_it() {
        let child = |tab: u64, parent: u64, dies: bool| json!({"tab": tab, "spawned_by": parent, "dies_with_parent": dies});
        let metadata = BTreeMap::from([(1, json!({"tab": 1})), (2, child(2, 1, true)), (3, child(2, 2, true)), (4, child(1, 1, false))]);
        assert_eq!(super::closing_terminals(&metadata, WorkspaceTarget::Pane(1)), [1, 2, 3].into());
        assert_eq!(super::closing_terminals(&metadata, WorkspaceTarget::Pane(4)), [4].into());
        assert_eq!(super::closing_terminals(&metadata, WorkspaceTarget::Tab(1)).len(), 4);
        assert!(closes_every_pane(&metadata, WorkspaceTarget::Tab(1)), "the other tab's terminals close too");
        assert!(!closes_every_pane(&metadata, WorkspaceTarget::Pane(1)), "t4 outlives its parent");
        assert_ne!(graffitty_client_core::localization::text("ko", "Terminals that will close: %d"), "Terminals that will close: %d");
    }

    #[test]
    fn closing_a_pane_counts_its_own_chromiums_only() {
        let page = pane_id::CHROMIUM_BASE + 1;
        let metadata = BTreeMap::from([(1, json!({"tab": 1})), (page, json!({"tab": 2, "owner": 1}))]);
        assert!(closes_every_pane(&metadata, WorkspaceTarget::Pane(1)));
        assert!(!closes_every_pane(&metadata, WorkspaceTarget::Pane(page)), "t1 stays");
        assert!(!closes_every_pane(&BTreeMap::new(), WorkspaceTarget::Tab(1)), "no panes listed");
        assert!(!closes_every_pane(&metadata, WorkspaceTarget::Session(1)));
    }

    /// Closing the last remaining pane (or the
    /// sole tab holding all panes) triggers the session/server-stop impact
    /// path, Detach keeps its green style distinct from destructive red
    /// actions, and server-stop warning strings are localized.
    #[test]
    fn final_pane_close_impact_and_server_stop_labels_match_close_policy() {
        use super::{DANGER, DETACH};

        // Final single terminal pane closes every pane (triggers "Stop server?" when sole session).
        let solo_terminal = BTreeMap::from([(1, json!({"tab": 1}))]);
        assert!(closes_every_pane(&solo_terminal, WorkspaceTarget::Pane(1)));
        assert!(closes_every_pane(&solo_terminal, WorkspaceTarget::Tab(1)));

        // Final detached browser viewer alone also ends the session.
        let solo_chromium_id = pane_id::CHROMIUM_BASE + 1;
        let solo_chromium = BTreeMap::from([(solo_chromium_id, json!({"tab": 1}))]);
        assert!(closes_every_pane(&solo_chromium, WorkspaceTarget::Pane(solo_chromium_id)));
        assert!(closes_every_pane(&solo_chromium, WorkspaceTarget::Tab(1)));

        // Two terminals in one tab: closing one pane keeps the session, closing the tab ends it.
        let two_in_one_tab = BTreeMap::from([(1, json!({"tab": 1})), (2, json!({"tab": 1}))]);
        assert!(!closes_every_pane(&two_in_one_tab, WorkspaceTarget::Pane(1)));
        assert!(!closes_every_pane(&two_in_one_tab, WorkspaceTarget::Pane(2)));
        assert!(closes_every_pane(&two_in_one_tab, WorkspaceTarget::Tab(1)));

        assert_eq!(DETACH, 0x287346);
        assert_eq!(DANGER, 0xff625c);
        assert_ne!(DETACH, DANGER);

        for source in [
            "Stop server?",
            "Stop Server",
            "Close session?",
            "This is the server’s last session. Closing it will also stop the server.",
            "The server will stay running.",
        ] {
            assert_ne!(
                graffitty_client_core::localization::text("ko", source),
                source,
                "{source} must have a Korean translation"
            );
        }
    }
}

#[cfg(test)]
mod pane_label_tests {
    use super::{pane_close_text, pane_id, BTreeMap, json};

    /// close_pane_label_test: a Filetree with an open viewer is not a browser.
    #[test]
    fn filetree_close_names_the_filetree_even_with_its_viewer_open() {
        let viewer = pane_id::CHROMIUM_BASE + 2;
        let metadata = BTreeMap::from([
            (1, json!({"filetree":{"owner":7,"root":"/a"}})),
            (3, json!({})),
            (4, json!({})),
            (viewer, json!({"owner":1})),
            (viewer + 1, json!({"owner":3})),
        ]);
        assert_eq!(pane_close_text(1, &metadata),
            ("Close Filetree?", "The process running in this Filetree pane will stop.", "Close Pane"));
        assert_eq!(pane_close_text(3, &metadata),
            ("Close terminal pane?",
             "Close this terminal pane and its attached chromiums? Running processes and unsaved chromium state will be lost.",
             "Close Pane"));
        assert_eq!(pane_close_text(4, &metadata),
            ("Close terminal pane?", "Running processes in this terminal pane will stop.", "Close Pane"));
        assert_eq!(pane_close_text(viewer, &metadata).0, "Close chromium?");
        // The dialog passes every label through `label`; each one is translated.
        for (title, text, button) in [pane_close_text(1, &metadata), pane_close_text(3, &metadata), pane_close_text(4, &metadata)] {
            for source in [title, text, button] {
                assert_ne!(graffitty_client_core::localization::text("ko", source), source, "{source} is not localized");
            }
        }
    }

    #[test]
    fn failure_dialog_dismiss_records_held_key_and_ignores_repeats() {
        use super::dismiss_failure_dialog;
        use super::input::KeyAction;
        use std::collections::HashSet;

        for key in ["escape", "enter", "space"] {
            let mut failure = Some(("Title".to_owned(), "Body".to_owned()));
            let mut held = HashSet::new();

            assert!(!dismiss_failure_dialog(&mut failure, &mut held, key, KeyAction::Repeat));
            assert!(!dismiss_failure_dialog(&mut failure, &mut held, key, KeyAction::Release));
            assert!(!dismiss_failure_dialog(&mut failure, &mut held, "a", KeyAction::Press));
            assert!(failure.is_some());
            assert!(held.is_empty());

            assert!(dismiss_failure_dialog(&mut failure, &mut held, key, KeyAction::Press));
            assert!(failure.is_none());
            assert!(held.contains(key));
            assert!(!crate::palette::modal_handles_key(&held, key, KeyAction::Repeat));
            assert!(!crate::palette::modal_handles_key(&held, key, KeyAction::Release));
        }
    }
}

fn dismiss_failure_dialog(
    failure: &mut Option<(String, String)>,
    held: &mut std::collections::HashSet<String>,
    key: &str,
    action: input::KeyAction,
) -> bool {
    if failure.is_some()
        && action == input::KeyAction::Press
        && matches!(key, "escape" | "enter" | "space")
    {
        *failure = None;
        held.insert(key.to_owned());
        true
    } else {
        false
    }
}
