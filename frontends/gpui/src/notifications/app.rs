//! App notices Graffitty posts outside the history's own events: remote access
//! that could not start, and Chromium stops, page crashes and failed restarts.
use super::*;

pub(crate) fn window_closed(id: EntityId, descriptor: &std::path::Path, cx: &mut App) {
    if cx.has_global::<super::system::System>() {
        cx.global_mut::<super::system::System>().prune_closed_panes(id, &Default::default());
    }
    super::resolve_storage_if_unconnected(descriptor, Some(id), cx);
}


/// RemoteAccessControl.unavailable_text: why the configured remote access is off.
fn unavailable_body(failure: &Value) -> NoticeBody {
    let address = failure["address"].as_str().unwrap_or_default().into();
    let pid = failure["pid"].as_i64().unwrap_or(0).to_string().into();
    match failure["holder"].as_str().unwrap_or_default() {
        "graffitty" => NoticeBody::Template("%s is in use by another Graffitty server (process %d).", vec![address, pid]),
        "program" => NoticeBody::Template("%s is in use by %s (process %d).",
            vec![address, failure["name"].as_str().unwrap_or_default().into(), pid]),
        "unknown" => NoticeBody::Template("%s is in use by another program.", vec![address]),
        _ => failure["message"].as_str().unwrap_or_default().into(),
    }
}

#[cfg(test)]
fn unavailable_text(failure: &Value, label: impl Fn(&str) -> String) -> String {
    unavailable_body(failure).render(label)
}

/// A Chromium pane's name in its notices: the shown page's title, or "Chromium".
fn chromium_name(state: &Value) -> Option<String> {
    let selected = state["chromiumId"].as_i64()?;
    let page = state["tabs"].as_array()?.iter().find(|page| page["id"].as_i64() == Some(selected))?;
    page["title"].as_str().filter(|t| !t.is_empty()).map(str::to_owned)
}

/// ChromiumSession._accept: the shown page's renderer died.
fn page_crashed(state: &Value) -> bool {
    let selected = state["chromiumId"].as_i64().unwrap_or(-1);
    state["tabs"].as_array().into_iter().flatten().any(|page| page["id"].as_i64() == Some(selected) && page["crashed"] == true)
}

/// RemoteChromiumSession.apply_state's notices for one state change:
/// (stopped, page crashed).
fn chromium_changes(before: &Value, after: &Value) -> (bool, bool) {
    let failure = |state: &Value| state["error"].as_str().is_some_and(|e| !e.is_empty());
    let stopped = !failure(before) && failure(after) && after["crashed"] == true;
    let crashed = !failure(after) && page_crashed(after) && !page_crashed(before);
    (stopped, crashed)
}

/// RemoteViewState._save_failed: the notice's (title, body) for a failed
/// workspace-view save; storage faults say to free space.
fn view_save_body(error: &anyhow::Error) -> (&'static str, NoticeBody) {
    use graffitty_protocol::storage::StorageFault;
    let free = || NoticeBody::key("Free space on this device so Graffitty can save your workspace view.");
    match StorageFault::from_error(error.as_ref()) {
        Some(StorageFault::Full) => ("Storage full", free()),
        Some(StorageFault::Quota) => ("Storage quota exceeded", free()),
        None => (
            "Workspace layout",
            NoticeBody::Template("Could not save the workspace view on this device: %s", vec![error.to_string().into()]),
        ),
    }
}

#[cfg(test)]
fn view_save_text(error: &anyhow::Error, label: impl Fn(&str) -> String) -> (&'static str, String) {
    let (title, body) = view_save_body(error);
    (title, body.render(label))
}

impl Desktop {
    /// RemoteViewState._save_failed: an 8 s warning in the focused open
    /// window (else any other one), since this closing window cannot show it.
    pub fn view_save_failed(&mut self, error: &anyhow::Error, cx: &mut App) {
        let (title, body) = view_save_body(error);
        let windows: Vec<_> = cx.windows().iter().filter_map(|w| w.downcast::<Desktop>()).collect();
        let owner = windows
            .iter()
            .find(|w| w.update(cx, |_, win, _| win.is_window_active()).unwrap_or(false))
            .or(windows.first())
            .copied();
        let posted = owner.is_some_and(|owner| {
            owner
                .update(cx, |other, _, cx| {
                    other.post_notice(Level::Warning, title, body.clone(), 8., None, cx);
                    cx.notify();
                })
                .is_ok()
        });
        if !posted {
            self.post_notice(Level::Warning, title, body, 8., None, cx);
        }
    }

    /// TerminalApplication._sync_remote_access: on the local server, ask
    /// whether the configured remote access is listening.
    pub fn check_remote_access(&mut self) {
        self.remote_check_ticket = if self.connection.client.is_remote() {
            None
        } else {
            self.connection.client.request_async(json!({"type": "auth_settings"})).ok()
        };
    }

    /// Report a startup error only on the connection that requested the check.
    pub fn poll_notices(&mut self, cx: &mut Context<Self>) {
        let Some(ticket) = self.remote_check_ticket else { return };
        let Some(reply) = self.connection.client.take_reply(ticket) else { return };
        self.remote_check_ticket = None;
        let Ok(reply) = reply else { return };
        let failure = &reply["result"]["remote_error"];
        if !failure.is_object() {
            return;
        }
        let reason = unavailable_body(failure);
        if !reason.render(str::to_owned).is_empty() {
            self.post_notice(Level::Warning, "Remote access is off", reason, 20., Some("remote-access-off"), cx);
        }
    }

    /// RemoteChromiumSession._announce_failure / _announce_page_crash for a
    /// Chromium pane's new state.
    pub fn chromium_notices(&mut self, before: &Value, after: &Value, cx: &mut Context<Self>) {
        // A pane first seen (a new or switched session) has no change to announce.
        if before.is_null() {
            return;
        }
        let (stopped, crashed) = chromium_changes(before, after);
        if !stopped && !crashed {
            return;
        }
        let name = chromium_name(after).map(NoticeBody::from).unwrap_or_else(|| NoticeBody::key("Chromium"));
        if stopped {
            let reason = after["error"].as_str().unwrap_or_default();
            let body = NoticeBody::Template("%s stopped unexpectedly: %s", vec![name, reason.into()]);
            self.post_notice(Level::Error, "Chromium stopped", body, 20., None, cx);
        } else {
            let body = NoticeBody::Template("%s crashed. Reload the page to continue.", vec![name]);
            self.post_notice(Level::Error, "Page crashed", body, 12., None, cx);
        }
    }

    /// RemoteChromiumSession.restart: the server refused to relaunch it.
    pub fn chromium_restart_failed(&mut self, message: &str, cx: &mut App) {
        let message = if message.is_empty() { NoticeBody::key("Chromium restart failed") } else { message.into() };
        self.post_notice(Level::Error, "Chromium restart failed", message, 12., None, cx);
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn view_save_failures_name_storage_faults_like_reference() {
        let full = anyhow::Error::from(std::io::Error::from(std::io::ErrorKind::StorageFull));
        let (title, body) = super::view_save_text(&full, str::to_owned);
        assert_eq!((title, body.as_str()), ("Storage full", "Free space on this device so Graffitty can save your workspace view."));
        let quota = anyhow::Error::from(graffitty_protocol::storage::StorageFault::Quota.io_error());
        let (title, body) = super::view_save_text(&quota, str::to_owned);
        assert_eq!((title, body.as_str()), ("Storage quota exceeded", "Free space on this device so Graffitty can save your workspace view."));
        #[cfg(unix)]
        {
            let edquot = anyhow::Error::from(std::io::Error::from_raw_os_error(libc::EDQUOT));
            let (title, body) = super::view_save_text(&edquot, str::to_owned);
            assert_eq!((title, body.as_str()), ("Storage quota exceeded", "Free space on this device so Graffitty can save your workspace view."));
        }
        let other = anyhow::anyhow!("denied");
        let (title, body) = super::view_save_text(&other, str::to_owned);
        assert_eq!((title, body.as_str()), ("Workspace layout", "Could not save the workspace view on this device: denied"));
    }

    #[test]
    fn remote_access_failures_read_like_reference() {
        let label = |s: &str| s.to_owned();
        let taken = json!({"holder": "program", "address": "0.0.0.0:8443", "name": "nginx", "pid": 42});
        assert_eq!(super::unavailable_text(&taken, label), "0.0.0.0:8443 is in use by nginx (process 42).");
        let other = json!({"holder": "graffitty", "address": "a:1", "pid": 7});
        assert_eq!(super::unavailable_text(&other, label), "a:1 is in use by another Graffitty server (process 7).");
        let unknown = json!({"holder": "unknown", "address": "127.0.0.1:7183", "name": "", "pid": 0, "message": "m"});
        assert_eq!(super::unavailable_text(&unknown, label), "127.0.0.1:7183 is in use by another program.");
        assert_eq!(super::unavailable_text(&json!({"message": "denied"}), label), "denied");
        assert_eq!(super::unavailable_text(&json!({}), label), "");
        assert_eq!(super::unavailable_text(&json!(null), label), "");
    }

    #[test]
    fn chromium_stops_and_page_crashes_are_announced_once() {
        let ready = json!({"chromiumId": 3, "tabs": [{"id": 3, "title": "Docs"}]});
        let stopped = json!({"error": "killed", "crashed": true});
        assert_eq!(super::chromium_changes(&ready, &stopped), (true, false));
        assert_eq!(super::chromium_changes(&stopped, &stopped), (false, false));
        let quit = json!({"error": "exited", "crashed": false});
        assert_eq!(super::chromium_changes(&ready, &quit), (false, false));
        let crashed = json!({"chromiumId": 3, "tabs": [{"id": 3, "title": "Docs", "crashed": true}]});
        assert_eq!(super::chromium_changes(&ready, &crashed), (false, true));
        assert_eq!(super::chromium_changes(&crashed, &crashed), (false, false));
        assert_eq!(super::chromium_name(&crashed).as_deref(), Some("Docs"));
    }

    #[test]
    fn single_placeholder_notices_keep_literal_percent_markup_and_unicode() {
        let literal = "~/.config/nvim Ω %s [b]/init.lua";
        let err = anyhow::anyhow!("{literal}");
        let (title, body) = super::view_save_text(&err, str::to_owned);
        assert_eq!(title, "Workspace layout");
        assert_eq!(body, format!("Could not save the workspace view on this device: {literal}"));

        let unknown = json!({"holder": "unknown", "address": literal});
        assert_eq!(
            super::unavailable_text(&unknown, str::to_owned),
            format!("{literal} is in use by another program."),
        );
    }
}
