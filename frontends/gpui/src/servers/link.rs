//! A network window's link status, as `RemoteConnection` reports it
//! (`status_source` / `status_args`): "Offline — … Retrying automatically…"
//! while it redials. The Servers card shows it; on a computer the Servers
//! window comes up (RemoteClient._show_remote_unavailable).
use super::*;

/// RemoteConnection._network_failed's state.
const OFFLINE: &str = "Offline — %s. Check the server and network/VPN. Retrying automatically…";

/// A catalog message and its `%s` arguments, translated when shown.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Status {
    source: String,
    args: Vec<String>,
}

impl Status {
    pub(crate) fn with(source: &str, args: impl IntoIterator<Item = String>) -> Self {
        Self { source: source.into(), args: args.into_iter().collect() }
    }

    pub(crate) fn redial(failure: Option<&str>) -> Self {
        failure.map_or_else(|| "Connecting…".into(), Self::offline)
    }

    /// A link just lost, whatever broke it: Connecting while this window
    /// `redials` (UI-12: until a redial fails), else Offline at once.
    pub(crate) fn lost(redials: bool, error: &str) -> Self {
        if redials { Self::redial(None) } else { Self::offline(error) }
    }

    /// No redial has failed yet ([`Self::redial`] without a failure).
    pub(crate) fn connecting(&self) -> bool {
        *self == Self::redial(None)
    }

    /// The link dropped and is redialing; no reason reads "Server unreachable"
    /// (RemoteConnection.last_error).
    pub(crate) fn offline(reason: &str) -> Self {
        Self::with(OFFLINE, [reason.trim().to_owned()])
    }

    /// Why a sign-in failed: a protocol mismatch in the catalog's words
    /// (RemoteConnection's ready check), else the error's own text.
    pub(crate) fn failure(error: &anyhow::Error) -> Self {
        match incompatible(error) {
            Some(mismatch) => Self::with(
                "Server protocol %s is incompatible with app protocol %s. Update Graffitty on both devices.",
                [mismatch.server.clone(), mismatch.app.to_string()],
            ),
            None => error.to_string().into(),
        }
    }

    /// The catalog text in `locale`, its `%s` / `%d` filled in order and
    /// `%%` read as `%` (script's `%` formatting; only with arguments).
    pub(crate) fn text(&self, locale: &str) -> String {
        let text = graffitty_client_core::localization::text(locale, &self.source);
        if self.args.is_empty() {
            return text.into_owned();
        }
        let mut args = self.args.iter();
        let mut out = String::with_capacity(text.len());
        let mut chars = text.chars().peekable();
        while let Some(ch) = chars.next() {
            match (ch, chars.peek()) {
                ('%', Some('s' | 'd')) => {
                    chars.next();
                    let arg = args.next().map_or("", String::as_str);
                    if arg.is_empty() && self.source == OFFLINE {
                        out += &graffitty_client_core::localization::text(locale, "Server unreachable");
                    } else {
                        out += arg;
                    }
                }
                ('%', Some('%')) => {
                    chars.next();
                    out.push('%');
                }
                _ => out.push(ch),
            }
        }
        out
    }
}

/// The server speaks another protocol: redialing cannot help.
pub(crate) fn incompatible(error: &anyhow::Error) -> Option<&transport::IncompatibleProtocol> {
    error.chain().find_map(|cause| cause.downcast_ref::<transport::IncompatibleProtocol>())
}

impl From<&str> for Status {
    fn from(source: &str) -> Self {
        Self::with(source, [])
    }
}

impl From<String> for Status {
    fn from(source: String) -> Self {
        Self { source, args: Vec::new() }
    }
}

impl Desktop {
    /// Sets the status every Servers card reads, and redraws them.
    pub(crate) fn set_remote_status(&mut self, status: Option<Status>, cx: &mut Context<Self>) {
        if self.remote_status != status {
            self.remote_status = status;
            cx.defer(|cx| cx.refresh_windows());
        }
    }

    /// Report the loss in place. Opening Servers remains a user action.
    pub(crate) fn go_offline(&mut self, error: &anyhow::Error, cx: &mut Context<Self>) {
        if !self.connection.client.is_remote() {
            return;
        }
        self.set_remote_status(Some(Status::offline(&error.to_string())), cx);
    }
}

impl Desktop {
    /// ClientAuthentication's code_required on a redial: the server now
    /// wants a Telegram code, so the Servers window (the phone's home
    /// screen) asks for it, and this window takes the verified link.
    pub(crate) fn ask_redial_code(&mut self, pending: PendingCode, cx: &mut Context<Self>) {
        self.set_remote_status(Some("Enter the Telegram code".into()), cx);
        let Some(target) = redial_target(
            self.remote_url.as_deref(),
            self.remote_password.as_deref(),
            self.ssh_sign_in.as_ref(),
        ) else { return };
        let (url, password) = (target.profile, target.password);
        let desktop = cx.weak_entity();
        let shown = self.show_servers(cx);
        self.result(shown, cx);
        #[cfg(any(target_os = "ios", target_os = "android"))]
        let list = home::home_window(cx).or(self.servers);
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        let list = self.servers;
        if let Some(list) = list {
            let _ = list.update(cx, |chooser, window, cx| {
                window.activate_window();
                chooser.ask_redial_code(url, password, pending, desktop, cx);
            });
        }
    }
}

/// Tells a waiting flow that the user pressed Cancel, before the dropped
/// reply wakes it. A refused code or a closed window sends nothing.
fn announce_cancel(continuation: Option<&CodeContinuation>) {
    if let Some(CodeContinuation::PendingLink { cancel: Some(cancel), .. }) = continuation {
        let _ = cancel.try_send(());
    }
}

impl Chooser {
    fn ask_redial_code(&mut self, url: String, password: String, pending: PendingCode, desktop: WeakEntity<Desktop>, cx: &mut Context<Self>) {
        let profile = self.entries.iter().find(|e| e.url == url).cloned().unwrap_or_else(|| SavedConnection {
            name: String::new(), alias: String::new(), url: url.clone(), initial_session: String::new(),
            hostname: String::new(), platform: String::new(), username: String::new(),
            remember: false, chromium_stream: StreamQuality::default(),
        });
        self.editor = None;
        self.menu = None;
        self.attempts.insert(url, (Attempt::Verification, "Enter the Telegram code".into()));
        self.codes.push_back(Code {
            continuation: None,
            profile,
            in_new_window: false,
            password,
            pending,
            field: TextBox::limited(CODE),
            scroll: Default::default(),
            bounds: Default::default(),
            tunnel: None,
            redial: Some(desktop),
        });
        cx.notify();
    }

    /// The code dialog's Cancel (ClientAuthentication: disconnect_remote):
    /// a redial stays disconnected; a sign-in the phone was going to open
    /// no longer does, and the launch's restore moves to the next recent
    /// server. False when none was open.
    pub(super) fn cancel_code(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(code) = self.codes.pop_front() else { return false };
        announce_cancel(code.continuation.as_ref());
        let url = code.profile.url.clone();
        self.session_actions.remove(&url);
        self.attempts.remove(&url);
        match code.redial.and_then(|d| d.upgrade()) {
            Some(desktop) => desktop.update(cx, |ui, cx| {
                ui.sessions = json!([]);
                ui.toasts.clear_disconnect();
                ui.set_remote_status(Some("Disconnected".into()), cx);
            }),
            None => {
                #[cfg(any(target_os = "ios", target_os = "android"))]
                self.verification_cancelled(&url, window, cx);
            }
        }
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        let _ = window;
        true
    }

    /// The redial's code checked out: its window takes the new link; a
    /// refusal shows on the card, whose Retry now signs in again.
    pub(super) fn finish_redial(&mut self, url: &str, result: Result<(String, Option<Authentication>)>, desktop: WeakEntity<Desktop>, cx: &mut Context<Self>) {
        self.attempts.remove(url);
        let adopted = result.and_then(|(_, link)| match link {
            Some(Authentication::Connected(transport)) => crate::commands::remote_connection(transport, url),
            _ => Err(anyhow::anyhow!("Server did not verify the code")),
        });
        let _ = desktop.update(cx, |ui, cx| {
            if url.starts_with("ssh://") && ui.ssh_sign_in.is_none() {
                return;
            }
            let adopted = adopted.and_then(|connection| ui.adopt_connection(connection, cx));
            if let Err(error) = adopted {
                eprintln!("Could not verify {url}: {error:#}");
                ui.recovery_stopped(&error, cx);
                ui.set_remote_status(Some(Status::failure(&error)), cx);
            }
            cx.notify();
        });
    }

    /// This window's lost link to `url` (on phones, any window's): whether
    /// it is redialing, and its status.
    pub(super) fn lost(&self, url: &str, cx: &App) -> Option<(bool, Status)> {
        let lost = |d: &Desktop| {
            (d.remote_url.as_deref() == Some(url) && d.messages.server_lost())
                .then(|| (d.reconnecting, d.remote_status.clone().unwrap_or_else(|| Status::redial(None))))
        };
        if self.is_home() {
            return cx.windows().into_iter().filter_map(|w| w.downcast::<Desktop>()).find_map(|h| workspace(h, cx).and_then(lost));
        }
        self.parent.downcast::<Desktop>().and_then(|h| workspace(h, cx)).and_then(lost)
            .or_else(|| crate::background_servers::all(cx).find_map(lost))
    }

    pub(super) fn status_text(&self, status: &Status, cx: &App) -> String {
        status.text(graffitty_client_core::localization::effective(None, &cx.global::<language::Preference>().0))
    }
}

#[cfg(test)]
mod tests {
    use super::Status;

    /// The code dialog's Cancel tells a waiting restore it was the user's
    /// choice. A link nobody listens to for Cancel gets no signal.
    #[test]
    fn the_code_dialogs_cancel_signals_only_a_restore_that_listens() {
        use super::{CodeContinuation, announce_cancel};
        let (reply, _verified) = async_channel::bounded::<graffitty_client_core::transport::ClientTransport>(1);
        let (cancel, cancelled) = async_channel::bounded(1);
        let restore = CodeContinuation::PendingLink { reply: reply.clone(), cancel: Some(cancel) };
        announce_cancel(Some(&restore));
        assert!(cancelled.try_recv().is_ok());
        let window = CodeContinuation::PendingLink { reply, cancel: None };
        announce_cancel(Some(&window));
        announce_cancel(None);
        assert!(cancelled.try_recv().is_err());
    }

    #[test]
    fn a_lost_socket_does_not_mean_the_redial_failed() {
        assert_eq!(Status::redial(None).text("en-US"), "Connecting…");
        assert!(Status::redial(Some("timeout")).text("en-US").starts_with("Offline"));
    }

    /// UI-12: a lost link reads Connecting until a redial fails, also when
    /// the loss was not a socket error (a bad frame). Only a link nothing
    /// redials reads Offline at once.
    #[test]
    fn a_lost_link_reads_connecting_until_a_redial_fails() {
        assert_eq!(Status::lost(true, "Bad frame"), Status::redial(None));
        assert!(Status::lost(true, "Bad frame").connecting());
        assert_eq!(Status::lost(false, "Bad frame"), Status::offline("Bad frame"));
        assert!(!Status::lost(false, "Bad frame").connecting());
        assert!(!Status::redial(Some("timeout")).connecting());
        assert!(!Status::from("Disconnected").connecting());
    }

    #[test]
    fn offline_status_names_its_reason_like_remote_connection() {
        let status = Status::offline("Connection refused");
        assert_eq!(status.text("en-US"), "Offline — Connection refused. Check the server and network/VPN. Retrying automatically…");
        assert_eq!(Status::offline(" ").text("en-US"), Status::offline("Server unreachable").text("en-US"));
        // The catalog translates the message around the reason.
        let korean = status.text("ko");
        assert!(korean.contains("Connection refused") && !korean.starts_with("Offline —"), "{korean}");
    }

    #[test]
    fn a_protocol_mismatch_reads_in_the_users_language() {
        let mismatch = anyhow::Error::new(graffitty_client_core::transport::IncompatibleProtocol { server: "7".into(), app: 1 });
        assert_eq!(Status::failure(&mismatch).text("en-US"), mismatch.to_string());
        let korean = Status::failure(&mismatch).text("ko");
        assert!(korean.contains('7') && korean.contains('1') && !korean.starts_with("Server protocol"), "{korean}");
        assert_eq!(Status::failure(&anyhow::anyhow!("Bad reply")).text("ko"), "Bad reply");
    }

    #[test]
    fn arguments_fill_in_order() {
        let status = Status::with("Sign-in failed · %s\nThe temporary password may have changed. Enter the current password shown on the computer.", ["Wrong password".into()]);
        assert!(status.text("en-US").starts_with("Sign-in failed · Wrong password\n"));
        assert_eq!(Status::from("Connected").text("en-US"), "Connected");
        assert_eq!(Status::with("Loading server fonts… %d%%", ["42".into()]).text("en-US"), "Loading server fonts… 42%");
        assert_eq!(Status::with("Connection error · %s", ["100%s".into()]).text("en-US"), "Connection error · 100%s");
        assert_ne!(Status::offline("Connection timed out"), Status::from("Disconnected"));
        assert_eq!(Status::from("Disconnected").text("en-US"), "Disconnected");
        assert_eq!(
            Status::failure(&anyhow::anyhow!("Formatter hyperlink cell mismatch")).text("en-US"),
            "Formatter hyperlink cell mismatch"
        );
        assert_eq!(
            Status::failure(&anyhow::anyhow!("Session not found: $4")).text("en-US"),
            "Session not found: $4"
        );
    }
}
