//! A stopped browser offers a restart; a crashed or stuck page a reload
//! (Godot's WorkspacePane chromium failure panel). A page open in its
//! native window shows grayed over its last picture.
use super::*;

/// What the panel shows for a chromium state, as WorkspacePane._refresh_chromium_content.
#[derive(Debug, PartialEq)]
pub(super) struct Failure {
    pub heading: &'static str,
    /// The owner's diagnostic, shown verbatim, or a catalog message.
    pub reason: String,
    pub verbatim: bool,
    pub restart: bool,
    pub reload: bool,
    pub close: bool,
}

pub(super) fn failure(state: &Value) -> Option<Failure> {
    let error = state["error"].as_str().unwrap_or_default();
    let stopped = !error.is_empty();
    let selected = state["chromiumId"].as_i64();
    let page = state["tabs"].as_array().into_iter().flatten().find(|page| page["id"].as_i64() == selected);
    let crashed = page.is_some_and(|page| page["crashed"] == true);
    let stuck = page.is_some_and(|page| page["notResponding"] == true) && !crashed;
    if !stopped && !crashed && !stuck {
        return None;
    }
    Some(Failure {
        heading: if stopped { "Chromium stopped unexpectedly" } else if stuck { "This page is not responding" } else { "This page crashed" },
        reason: if stopped { error.to_owned() } else if stuck {
            "It is stuck running a script. Reload starts it again.".into()
        } else {
            "Its renderer stopped. Reload starts a new one.".into()
        },
        verbatim: stopped,
        restart: stopped && state["restartable"] == true,
        reload: !stopped,
        close: stopped,
    })
}

impl Desktop {
    /// Godot's FrozenChromiumOverlay: gray over a page open in its native
    /// window, or whose stream is paused (off screen or too small to read).
    pub(super) fn browser_veil(&self, id: u64) -> Option<Div> {
        (self.metadata.get(&id)?["state"]["nativeVisible"] == true || self.browser_paused(id))
            .then(|| div().absolute().inset_0().bg(Rgba { r: 0.5, g: 0.5, b: 0.5, a: 0.45 }))
    }

    /// The failure panel over the page area, or None while the page runs.
    pub(super) fn browser_failure(&self, id: u64, scale: f32, cx: &mut Context<Self>) -> Option<Div> {
        let state = &self.metadata.get(&id)?["state"];
        let failure = failure(state)?;
        let restarting = self.browser_restarts.contains_key(&id);
        let button = |name: &'static str, label: &str| {
            div().id((name, id as usize)).cursor_pointer().px(px(16. * scale)).py(px(6. * scale)).rounded(px(6. * scale))
                .bg(rgb(0x343b46)).border_1().border_color(rgb(0x515c6c)).child(self.label(label))
        };
        let mut actions = div().flex().flex_wrap().justify_center().gap(px(12. * scale));
        if failure.restart {
            let restart = button("chromium-restart", "Restart Chromium");
            actions = actions.child(if restarting { restart.opacity(0.5) } else {
                restart.on_click(cx.listener(move |ui, _, _, cx| {
                    let r = ui.restart_chromium(id, cx);
                    ui.result(r, cx);
                    cx.notify();
                }))
            });
        }
        if failure.reload {
            actions = actions.child(button("chromium-reload", "Reload page").on_click(cx.listener(move |ui, _, _, cx| {
                let page = ui.metadata.get(&id).and_then(|m| m["state"]["chromiumId"].as_i64()).unwrap_or(-1);
                let r = ui.browser_command(id, "tab-reload", json!({"chromium_id": page}), cx);
                ui.result(r, cx);
            })));
        }
        if failure.close {
            actions = actions.child(button("chromium-close", "Close").on_click(cx.listener(move |ui, _, _, cx| {
                // A stopped browser has no page state to lose: close without
                // asking, unless that ends the session.
                let ends_session = ui.metadata.iter().all(|(&pane, meta)| pane == id || meta["owner"].as_u64() == Some(id));
                ui.prompt_close(WorkspaceTarget::Pane(id));
                if !ends_session {
                    let r = ui.finish_close(close::Target::Workspace(WorkspaceTarget::Pane(id)), cx);
                    ui.result(r, cx);
                }
                cx.notify();
            })));
        }
        let reason = if failure.verbatim { failure.reason } else { self.label(&failure.reason) };
        // Godot drops the page's picture: the panel sits on the pane's own fill.
        Some(div().absolute().inset_0().occlude().flex().flex_col().items_center().justify_center().gap(px(12. * scale))
            .p(px(16. * scale)).bg(self.pane_fill).text_size(px(16. * scale)).text_color(rgb(0xdfdfdf)).font_family(pane_header::TITLE_FONT)
            .child(div().text_center().text_size(px(22. * scale)).child(self.label(failure.heading)))
            .child(div().text_center().opacity(0.75).child(reason))
            .child(actions))
    }

    /// RemoteChromiumSession.restart: relaunch the stopped browser with its pages.
    fn restart_chromium(&mut self, id: u64, cx: &mut Context<Self>) -> Result<()> {
        if self.browser_restarts.contains_key(&id) { return Ok(()); }
        let owner = self.metadata.get(&id).and_then(|m| m["owner"].as_u64())
            .ok_or_else(|| anyhow::anyhow!("Missing Chromium owner"))?;
        let ticket = self.connection.client.request_async(json!({"type":"rpc","session":owner,
            "method":"chromium.restart","params":{"chromium":pane_id::address(id)}}))?;
        let task = cx.spawn(async move |ui, cx| {
            let started = std::time::Instant::now();
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(50)).await;
                let done = ui.update(cx, |ui, cx| {
                    let reply = ui.connection.client.take_reply_message(ticket);
                    let timed_out = reply.is_none() && started.elapsed() > std::time::Duration::from_secs(60);
                    let Some(reply) = reply.or_else(|| timed_out.then(|| json!({"type": "error"}))) else { return false };
                    // Another viewer relaunched it first: it is recovering.
                    let failed = (reply["type"] == "error" && reply["error"]["code"] != "chromium_running")
                        .then(|| reply["message"].as_str().unwrap_or("Chromium restart failed").to_owned());
                    if timed_out { ui.connection.client.cancel_request(ticket); }
                    ui.browser_restarts.remove(&id);
                    if let Some(message) = failed {
                        ui.chromium_restart_failed(&message, cx);
                    }
                    cx.notify();
                    true
                });
                if !matches!(done, Ok(false)) {
                    break;
                }
            }
        });
        self.browser_restarts.insert(id, task);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::failure;
    use serde_json::json;

    #[test]
    fn the_panel_names_a_stopped_browser_a_crash_or_a_stuck_page() {
        assert_eq!(failure(&json!({"chromiumId": 3, "tabs": [{"id": 3}]})), None);
        let stopped = failure(&json!({"error": "exit 9", "restartable": true})).unwrap();
        assert_eq!((stopped.heading, stopped.reason.as_str(), stopped.restart, stopped.reload, stopped.close),
            ("Chromium stopped unexpectedly", "exit 9", true, false, true));
        let crashed = failure(&json!({"chromiumId": 3, "tabs": [{"id": 3, "crashed": true, "notResponding": true}]})).unwrap();
        assert_eq!((crashed.heading, crashed.reload, crashed.close), ("This page crashed", true, false));
        let stuck = failure(&json!({"chromiumId": 3, "tabs": [{"id": 2, "crashed": true}, {"id": 3, "notResponding": true}]})).unwrap();
        assert_eq!(stuck.heading, "This page is not responding");
    }

    #[test]
    fn failure_precedence_and_non_restartable_stopped_browser() {
        // Non-restartable stopped host omits Restart while keeping Close and verbatim reason.
        let stopped = failure(&json!({
            "error": "host exited with code 137",
            "restartable": false,
            "chromiumId": 3,
            "tabs": [{"id": 3, "crashed": true, "notResponding": true}]
        }))
        .unwrap();
        assert_eq!(
            (stopped.heading, stopped.reason.as_str(), stopped.verbatim, stopped.restart, stopped.reload, stopped.close),
            ("Chromium stopped unexpectedly", "host exited with code 137", true, false, false, true)
        );
        // An inactive tab crashing or hanging must not show an overlay on a healthy active tab.
        assert_eq!(
            failure(&json!({
                "chromiumId": 4,
                "tabs": [{"id": 3, "crashed": true}, {"id": 4, "notResponding": false}, {"id": 5, "notResponding": true}]
            })),
            None
        );
    }
}
