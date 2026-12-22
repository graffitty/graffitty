//! RemoteClient's first session on an empty server: a network window asks
//! the server for one (the server names it); a refusal shows "Could not
//! create session" with Retry and Cancel (RemoteClient._create_remote_session).
//!
//! On a phone the home screen owns its servers, as Godot's federated views:
//! signing in to an empty server creates nothing. Only Touch to start or
//! Connect all asks for the first session (RemoteManager._open_workspace).
use super::*;

/// The phone's home screen manages every server window.
const HOME_SCREEN: bool = cfg!(any(target_os = "ios", target_os = "android"));

/// Whether a connection's first empty session list asks for a session by
/// itself: only a computer's network window, once per connection.
fn asks_on_connect(home_screen: bool, remote: bool, requested: bool) -> bool {
    !home_screen && remote && !requested
}

/// An explicit start's first session on an empty server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
pub(crate) enum FirstSession {
    /// Nothing asked yet.
    Ask,
    /// `session_new` is in flight.
    Creating,
    /// Refused: the workspace shows Retry and Cancel.
    Failed,
}

/// What the home screen's waiting start does next with its server window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
pub(crate) enum StartStep {
    Wait,
    /// Ask the empty server for its first session, then wait.
    Create,
    Enter,
    /// Stop waiting and stay on the list.
    Stop,
}

/// RemoteManager._open_workspace: `ready` is laid out with its fonts,
/// `listed` has its session list, `empty` lists no session, `explicit` is
/// Touch to start or Connect all (`_start_empty_when_ready`). Only an
/// explicit start creates the first session, and only once the list says
/// there is none: an unknown inventory is not an empty one. A sign-in or
/// launch restore of an empty server stays on the list.
#[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
pub(crate) fn start_step(ready: bool, listed: bool, empty: bool, force: bool, explicit: bool, first: FirstSession) -> StartStep {
    if explicit && !listed {
        return StartStep::Wait;
    }
    if empty && explicit {
        return match first {
            FirstSession::Ask => StartStep::Create,
            FirstSession::Creating => StartStep::Wait,
            FirstSession::Failed => StartStep::Enter,
        };
    }
    if !ready && !empty && !force {
        return StartStep::Wait;
    }
    if ready || !empty { StartStep::Enter } else { StartStep::Stop }
}

/// A connected server as Touch to start and Connect all see it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
pub(crate) enum StartCandidate {
    /// Its session is laid out with tabs: it opens as it is.
    Ready,
    /// It listed no session and none is being created: a start creates one.
    Empty,
}

/// RemoteManager._start_target's test for one connected server. A session
/// still laying out, an unknown inventory, a restore choosing a listed
/// session, and a first session in flight are no target: the last keeps a
/// second start from asking again.
#[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
fn classify_start(workspace_empty: bool, laid_out: bool, sessions: Option<usize>, first: FirstSession) -> Option<StartCandidate> {
    if !workspace_empty {
        return laid_out.then_some(StartCandidate::Ready);
    }
    (sessions == Some(0) && first != FirstSession::Creating).then_some(StartCandidate::Empty)
}

/// RemoteManager._start_target(true): `preferred` (the waiting start) is
/// tried first, then the list order. Any laid-out server wins over an
/// empty one; the first empty one is the fallback.
#[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
pub(crate) fn pick_start<'a>(
    servers: &[(&'a str, Option<StartCandidate>)],
    preferred: Option<&str>,
) -> Option<(&'a str, StartCandidate)> {
    let first = servers.iter().filter(|(url, _)| Some(*url) == preferred);
    let rest = servers.iter().filter(|(url, _)| Some(*url) != preferred);
    let mut empty = None;
    for &(url, candidate) in first.chain(rest) {
        match candidate {
            Some(StartCandidate::Ready) => return Some((url, StartCandidate::Ready)),
            Some(StartCandidate::Empty) if empty.is_none() => empty = Some((url, StartCandidate::Empty)),
            _ => {}
        }
    }
    empty
}

#[derive(Default)]
pub(crate) struct EmptySession {
    /// This connection asked already (once per connection).
    requested: bool,
    /// The `session_new` in flight.
    ticket: Option<u64>,
    /// Drain a cancelled retry without reopening its dialog.
    dismissed: bool,
    /// The request failed: the dialog is up.
    failed: bool,
}

impl EmptySession {
    /// An explicit New Session already covers the initial empty list, even
    /// if its reply arrives before the list or the server refuses it.
    pub(crate) fn note_creation_request(&mut self) {
        self.requested = true;
        self.failed = false;
    }

    /// Offer Retry and Cancel when a panel request was the only way in.
    pub(crate) fn panel_creation_refused(&mut self, unattached: bool, listed_empty: bool) -> bool {
        if unattached && listed_empty {
            self.failed = true;
            return true;
        }
        false
    }

    fn dismiss(&mut self) {
        self.failed = false;
        self.dismissed = self.ticket.is_some();
    }

    fn retry_ready(&self) -> bool {
        self.ticket.is_none()
    }

    /// The `session_new` reply arrived. True: the window redraws, and a
    /// home-screen start waiting on it runs again (Retry, or its session).
    fn settle(&mut self, refused: bool, workspace_empty: bool) -> bool {
        self.ticket = None;
        self.failed = refused && workspace_empty && !self.dismissed;
        self.dismissed = false;
        true
    }

    #[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
    pub(crate) fn is_failed(&self) -> bool {
        self.failed
    }
}

impl Desktop {
    /// RemoteClient._remote_sessions_changed: an empty network server gets
    /// one request per connection; any session closes the dialog.
    pub(crate) fn sessions_changed_for_empty(&mut self) -> Result<()> {
        let empty = self.workspace.is_empty() && self.sessions.as_array().is_some_and(Vec::is_empty);
        if !empty {
            self.empty_session.failed = false;
            return Ok(());
        }
        if asks_on_connect(HOME_SCREEN, self.connection.client.is_remote(), self.empty_session.requested) {
            self.empty_session.requested = true;
            self.create_empty_session()?;
        }
        Ok(())
    }

    /// Touch to start or Connect all on an empty server: its first session.
    /// False when there is nothing to ask. A request that cannot be sent
    /// shows Retry and Cancel, as a refusal does.
    #[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
    pub(crate) fn start_empty_session(&mut self) -> bool {
        let empty = self.workspace.is_empty() && self.sessions.as_array().is_some_and(Vec::is_empty);
        if !empty || !self.connection.client.is_remote() || self.close_state.creating_session() {
            return false;
        }
        self.empty_session.requested = true;
        self.empty_session.dismissed = false;
        self.empty_session.failed = false;
        if let Err(error) = self.create_empty_session() {
            eprintln!("Could not create session: {error:#}");
            self.empty_session.failed = true;
        }
        true
    }

    /// What Touch to start and Connect all could do with this server.
    #[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
    pub(crate) fn start_candidate(&self) -> Option<StartCandidate> {
        classify_start(
            self.workspace.is_empty(),
            self.workspace_topology_ready && !self.state.tabs.is_empty(),
            self.sessions.as_array().map(Vec::len),
            self.first_session(),
        )
    }

    /// The server has sent this connection's session list
    /// (`adopt_connection` forgets the last one).
    #[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
    pub(crate) fn sessions_listed(&self) -> bool {
        self.sessions.as_array().is_some()
    }

    /// The Sessions panel owns its creation request until the reply arrives.
    /// An earlier list update must not trigger a second request from Home.
    #[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
    pub(crate) fn first_session(&self) -> FirstSession {
        if self.empty_session.ticket.is_some() || self.close_state.creating_session() {
            FirstSession::Creating
        } else if self.empty_session.failed {
            FirstSession::Failed
        } else {
            FirstSession::Ask
        }
    }

    pub(crate) fn retry_empty_session(&mut self, cx: &mut Context<Self>) {
        if self.empty_session.failed && self.empty_session.retry_ready() {
            let result = self.create_empty_session();
            self.result(result, cx);
            cx.notify();
        }
    }

    fn create_empty_session(&mut self) -> Result<()> {
        if self.empty_session.ticket.is_some() {
            return Ok(());
        }
        let ticket = self.send_workspace_request(json!({"type":"session_new", "if_empty": true}))?;
        self.empty_session.ticket = Some(ticket);
        Ok(())
    }

    /// The `session_new` reply: a refusal brings up the dialog.
    /// True when the reply arrived: `poll_live` must notify, or the
    /// dialog and a waiting home-screen start never see it.
    pub(crate) fn poll_empty_session(&mut self) -> bool {
        let Some(ticket) = self.empty_session.ticket else { return false };
        let Some(reply) = self.connection.client.take_reply(ticket) else { return false };
        self.workspace_requests.remove(&ticket);
        if let Err(error) = &reply {
            eprintln!("Could not create session: {error:#}");
        }
        let still_empty = self.workspace.is_empty() && self.sessions.as_array().is_some_and(Vec::is_empty);
        self.empty_session.settle(reply.is_err(), still_empty)
    }

    /// RemoteClient._cancel_empty_session: the dialog closes and the
    /// servers offer another one: the Servers window on a computer, the
    /// home screen's list on a phone (the empty workspace has nothing).
    pub(crate) fn cancel_empty_session(&mut self, cx: &mut Context<Self>) {
        self.empty_session.dismiss();
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        {
            let result = self.show_servers(cx);
            self.result(result, cx);
        }
        #[cfg(any(target_os = "ios", target_os = "android"))]
        super::home::leave(self, cx);
        cx.notify();
    }

    /// "Could not create session." with Retry (disabled while it asks) and Cancel,
    /// scaled on the first frame from `window`'s viewport size.
    pub(crate) fn empty_session_dialog_in(&self, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        if !self.empty_session.failed {
            return None;
        }
        use crate::rename::chrome;
        let scale = chrome::fit_scale(window.viewport_size(), [460., 220.]);
        Some(self.empty_session_panel(scale, cx))
    }

    fn empty_session_panel(&self, scale: f32, cx: &mut Context<Self>) -> Div {
        use crate::rename::chrome;
        let ready = self.empty_session.retry_ready();
        chrome::backdrop().bg(rgba(0x00000060)).occlude().child(
            chrome::panel_scaled(scale)
                .id("empty-session-dialog")
                .w(px(460. * scale))
                .max_w_full()
                .max_h_full()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(12. * scale))
                .child(chrome::title(self.label("Could not create session")))
                .child(div().whitespace_normal().child(self.label("Could not create session.")))
                .child(
                    chrome::actions()
                        .when(cx.has_global::<crate::smoke::RefusalButtons>(), |row| {
                            row.on_children_prepainted(|children, _, cx| {
                                if let ([cancel, retry], Some(probe)) =
                                    (children.as_slice(), cx.try_global::<crate::smoke::RefusalButtons>())
                                {
                                    probe.actions.set(Some([retry.center(), cancel.center()]));
                                }
                            })
                        })
                        .child(
                            chrome::button_scaled("empty-session-cancel", self.label("Cancel"), true, false, scale)
                                .on_click(cx.listener(|ui, _, _, cx| ui.cancel_empty_session(cx))),
                        )
                        .child(
                            chrome::button_scaled("empty-session-retry", self.label("Retry"), ready, ready, scale)
                                .when(ready, |b| {
                                    b.on_click(cx.listener(|ui, _, _, cx| ui.retry_empty_session(cx)))
                                }),
                        ),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{EmptySession, FirstSession, StartCandidate, StartStep, asks_on_connect, classify_start, pick_start, start_step};
    use FirstSession::{Ask, Creating, Failed};
    use StartCandidate::{Empty, Ready};

    #[test]
    fn an_explicit_creation_suppresses_automatic_creation_until_reconnect() {
        let mut session = EmptySession::default();
        session.note_creation_request();
        assert!(!asks_on_connect(false, true, session.requested));
        assert!(asks_on_connect(false, true, EmptySession::default().requested));
    }

    #[test]
    fn only_an_unattached_empty_server_offers_retry_after_panel_creation_fails() {
        let mut state = EmptySession::default();
        assert!(!state.panel_creation_refused(false, true));
        assert!(!state.panel_creation_refused(true, false));
        assert!(!state.failed);
        assert!(state.panel_creation_refused(true, true));
        assert!(state.failed);
        state.note_creation_request();
        assert!(!state.failed);
    }

    #[test]
    fn only_a_computer_asks_an_empty_server_for_a_session_on_connect() {
        assert!(asks_on_connect(false, true, false));
        assert!(!asks_on_connect(false, true, true), "once per connection");
        assert!(!asks_on_connect(false, false, false), "a local window never asks");
        assert!(!asks_on_connect(true, true, false), "the phone waits for Touch to start");
    }

    #[test]
    fn a_sign_in_or_restore_of_an_empty_server_stays_on_the_list() {
        for force in [false, true] {
            assert_eq!(start_step(false, true, true, force, false, Ask), StartStep::Stop);
        }
        // Unchanged for a server with sessions, or none listed yet.
        assert_eq!(start_step(false, true, false, false, false, Ask), StartStep::Wait);
        assert_eq!(start_step(false, true, false, true, false, Ask), StartStep::Enter);
        assert_eq!(start_step(false, false, false, true, false, Ask), StartStep::Enter);
        assert_eq!(start_step(true, true, false, false, true, Ask), StartStep::Enter);
    }

    #[test]
    fn an_explicit_start_creates_the_first_session_then_shows_retry_on_refusal() {
        assert_eq!(start_step(false, true, true, false, true, Ask), StartStep::Create);
        // The READY_WAIT timeout does not abandon a request in flight.
        for force in [false, true] {
            assert_eq!(start_step(false, true, true, force, true, Creating), StartStep::Wait);
        }
        // The workspace holds the Retry / Cancel dialog.
        assert_eq!(start_step(false, true, true, false, true, Failed), StartStep::Enter);
        // Once the session is listed, it opens when laid out.
        assert_eq!(start_step(false, true, false, false, true, Ask), StartStep::Wait);
        assert_eq!(start_step(true, true, false, false, true, Ask), StartStep::Enter);
    }

    /// r90: before the session list arrives an explicit start neither
    /// creates nor opens a blank workspace, even at the READY_WAIT timeout.
    #[test]
    fn an_unknown_inventory_is_not_an_empty_one() {
        for force in [false, true] {
            assert_eq!(start_step(false, false, false, force, true, Ask), StartStep::Wait);
        }
        assert_eq!(classify_start(true, false, None, Ask), None);
    }

    #[test]
    fn only_laid_out_or_known_empty_servers_can_start() {
        assert_eq!(classify_start(false, true, Some(2), Ask), Some(Ready));
        assert_eq!(classify_start(false, false, Some(2), Ask), None, "still laying out");
        assert_eq!(classify_start(true, false, Some(1), Ask), None, "restoring a listed session");
        assert_eq!(classify_start(true, false, Some(0), Ask), Some(Empty));
        assert_eq!(classify_start(true, false, Some(0), Failed), Some(Empty), "Retry is offered there");
        assert_eq!(classify_start(true, false, Some(0), Creating), None, "no second request");
    }

    /// RemoteManager._start_target(true): ready beats empty, even the
    /// preferred one; the preferred server wins among equals.
    #[test]
    fn a_ready_server_opens_before_an_empty_one_gets_a_session() {
        let servers = [("ws://a", Some(Empty)), ("ws://b", None), ("ws://c", Some(Ready)), ("ws://d", Some(Ready))];
        assert_eq!(pick_start(&servers, None), Some(("ws://c", Ready)));
        assert_eq!(pick_start(&servers, Some("ws://a")), Some(("ws://c", Ready)));
        assert_eq!(pick_start(&servers, Some("ws://d")), Some(("ws://d", Ready)));
        let empty = [("ws://a", Some(Empty)), ("ws://b", Some(Empty)), ("ws://c", None)];
        assert_eq!(pick_start(&empty, None), Some(("ws://a", Empty)));
        assert_eq!(pick_start(&empty, Some("ws://b")), Some(("ws://b", Empty)));
        assert_eq!(pick_start(&[("ws://a", None)], Some("ws://a")), None, "nothing to start yet");
    }

    #[test]
    fn cancelling_a_retry_drains_the_reply_without_reopening_the_dialog() {
        let mut state = EmptySession { ticket: Some(7), failed: true, ..Default::default() };
        state.dismiss();
        assert!(!state.failed && !state.retry_ready());
        assert!(state.settle(true, true));
        assert!(!state.failed && state.retry_ready());
        state.ticket = Some(8);
        assert!(state.settle(true, true));
        assert!(state.failed);
    }

    #[test]
    fn a_first_session_reply_settles_and_reports_a_change() {
        let mut state = EmptySession { ticket: Some(7), ..Default::default() };
        assert!(state.settle(true, true));
        assert!(state.failed && state.ticket.is_none() && state.retry_ready(), "Retry is offered");
        let mut state = EmptySession { ticket: Some(7), ..Default::default() };
        assert!(state.settle(false, true));
        assert!(!state.failed && state.ticket.is_none());
        // A refusal after another session appeared shows no dialog.
        let mut state = EmptySession { ticket: Some(7), ..Default::default() };
        assert!(state.settle(true, false));
        assert!(!state.failed);
    }

}
