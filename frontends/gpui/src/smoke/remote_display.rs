//! Verify live terminal ownership and tunnel lifetime across remote work windows,
//! and the first session of an empty network server (`--test-remote-empty`).
use super::*;
use anyhow::Context as _;

#[derive(Clone, Copy)]
enum Operation {
    Detach,
    Linked,
}

#[derive(Clone, Copy, Debug)]
enum Phase {
    Launch,
    Open,
    WaitForPeer,
    MonitorGroup,
    MonitorRollback,
    /// A monitor peer opens a tab in its own slot for the agent reveal.
    AgentTab,
    /// Move to another pane first so focus alone cannot pass the replay.
    AgentSplit,
    /// The peer reveals the agent and takes the keyboard focus.
    AgentRevealed,
    ReturnHome,
    ReadEcho,
    Released,
}

pub(super) struct Trial {
    operation: Operation,
    phase: Phase,
    start: Instant,
    tab: Option<u64>,
    pane: Option<u64>,
    browser: Option<u64>,
    peer: Option<WindowHandle<Desktop>>,
    retired: Vec<WindowHandle<Desktop>>,
    requested_extra: bool,
    /// An empty server's first session: `Some(true)` when the fixture shell
    /// is missing, so the server refuses it.
    empty: Option<bool>,
    sessions_connect: bool,
    batch: Vec<String>,
    local: Option<String>,
    /// When the refusal dialog was first seen.
    refused_at: Option<Instant>,
    click_buttons: bool,
    reselected: bool,
    /// The cross-monitor agent reveal after the rollback ([`AgentReveal`]).
    agent: Option<AgentReveal>,
}

/// Agents._monitor_target across live remote monitor windows: the
/// initiating window asks for an agent whose tab its peer shows.
struct AgentReveal {
    peer: WindowHandle<Desktop>,
    /// The peer's tab before it opened the agent's.
    before: Option<u64>,
    /// The agent's tab and pane, once the initiating window sees them.
    target: Option<(u64, u64)>,
    /// The initiating window's tab and pane, which the reveal must keep.
    home: (Option<u64>, Option<u64>),
}

impl Trial {
    pub(super) fn requested() -> Option<Self> {
        let args: Vec<_> = std::env::args().collect();
        let has = |flag| args.iter().any(|arg| arg == flag);
        if !has("--test-remote-display") {
            return None;
        }
        let operation = if has("--test-remote-linked") {
            Operation::Linked
        } else {
            Operation::Detach
        };
        Some(Self {
            operation,
            phase: Phase::Launch,
            start: Instant::now(),
            tab: None,
            pane: None,
            browser: None,
            peer: None,
            retired: Vec::new(),
            requested_extra: false,
            empty: has("--test-remote-empty").then(|| has("--test-remote-empty-refused")),
            batch: Vec::new(),
            sessions_connect: has("--test-sessions-connect"),
            local: None,
            refused_at: None,
            reselected: false,
            click_buttons: has("--test-remote-empty-click"),
            agent: None,
        })
    }

    pub(super) fn step(
        &mut self,
        handle: WindowHandle<Desktop>,
        ui: &mut Desktop,
        win: &mut Window,
        cx: &mut Context<Desktop>,
    ) -> Result<bool> {
        if self.start.elapsed() >= Duration::from_secs(30) {
            let mut peers = Vec::new();
            for peer in cx.windows().into_iter().filter_map(|w| w.downcast::<Desktop>()).filter(|w| *w != handle) {
                peers.push(peer.update(cx, |other, window, cx| {
                    format!("workspace={:?} pane={:?} remote={} same_server={} cached={:?} live={:?} shell_ready={} topology={}",
                        other.workspace, other.pane, other.connection.client.is_remote(),
                        other.remote_url == ui.remote_url, window.display(cx).map(|d| d.id()),
                        placement::current_display(window, cx).map(|d| d.id()),
                        frame_contains(other, "@@READY@@"), other.workspace_topology_ready)
                })?);
            }
            anyhow::bail!(
                "Remote window replay stalled at {:?}, source={:?}/{:?}, extra={}, retired={}, peers={peers:?}, diagnostic {:?}",
                self.phase, ui.workspace, ui.pane,
                self.requested_extra, self.retired.len(), ui.messages.latest()
            );
        }
        if !self.batch.is_empty() {
            let views = cx.windows().into_iter().filter_map(|w| w.downcast::<Desktop>()).collect::<Vec<_>>();
            anyhow::ensure!(views.len() <= self.batch.len(), "Connect all left an extra desktop");
            return Ok(self.batch.iter().all(|url| views.iter().any(|view| {
                let desktop = if *view == handle { &*ui } else if let Ok(other) = view.read(cx) { other } else { return false };
                desktop.remote_url.as_ref() == Some(url) && frame_contains(desktop, "@@READY@@")
            })));
        }
        if self.sessions_connect {
            anyhow::ensure!(cx.windows().into_iter().filter_map(|w| w.downcast::<Desktop>()).count() == 1,
                "Sessions opened another desktop");
            if matches!(self.phase, Phase::ReturnHome) {
                return Ok(!ui.connection.client.is_remote() && ui.workspace_topology_ready
                    && Some(&ui.workspace) == self.local.as_ref());
            }
        }
        if let Some(refused) = self.empty
            && !matches!(self.phase, Phase::Launch)
        {
            return self.empty_step(refused, ui, win, cx);
        }
        match self.phase {
            Phase::Launch if ui.workspace_topology_ready => {
                let entries = remote_launch::prepare(&std::env::args().collect::<Vec<_>>())
                    .context("Missing remote fixture")?;
                if self.sessions_connect && entries.len() > 1 {
                    self.batch = entries.iter().map(|entry| entry.url.clone()).collect();
                    ui.show_servers(cx)?;
                    let chooser = ui.servers.context("Missing Servers window")?;
                    cx.defer(move |cx| {
                        let _ = chooser.update(cx, |list, window, cx| list.replay_connect_all(entries, window, cx));
                    });
                } else if self.sessions_connect {
                    self.local = Some(ui.workspace.clone());
                    let entry = entries.into_iter().next().context("Missing test server")?;
                    let profile = servers::unsaved_profile(entry.url);
                    ui.connect_saved(profile, None, move |_| Ok(entry.password), cx)?;
                } else {
                    remote_launch::present_with(handle, entries, servers::prompt_code_required, cx);
                }
                self.phase = Phase::Open;
            }
            Phase::Open if ui.connection.client.is_remote() && std::env::var_os("GFT_TEST_REMOTE_VIEW").is_some() => {
                if !ui.workspace_topology_ready || ui.workspace != std::env::var("GFT_TEST_DISPLAY_SESSION")?
                    || ui.session_switching.is_some() || ui.restoring_session.is_some() || ui.created_tab.is_some()
                    || ui.workspace_edit_pending() || ui.session_flight.is_some()
                {
                    return Ok(false);
                }
                let save = std::env::var("GFT_TEST_REMOTE_VIEW")? == "save";
                let (Some(tab), Some(pane)) = (ui.tab, ui.pane) else { return Ok(false) };
                if save && self.tab.is_none() {
                    anyhow::ensure!(ui.state.tabs.len() == 1, "Expected one initial remote tab");
                    self.tab = Some(tab);
                    ui.perform(Action::NewTab, cx)?;
                    return Ok(false);
                }
                if ui.state.tabs.len() != 2 || self.tab == Some(tab) { return Ok(false); }
                let Some(area) = ui.tab_area(tab) else { return Ok(false) };
                if !self.requested_extra {
                    self.requested_extra = true;
                    win.request_animation_frame();
                    return Ok(false);
                }
                let size = win.viewport_size();
                let mid = [f32::from(size.width) * 0.5, (f32::from(size.height) - ui.chrome_height()) * 0.5];
                if save {
                    ui.keep_view(win, area, (0.63, mid[0] - (-250. - area[0]) * 0.63, mid[1] - (1200. - area[1]) * 0.63));
                    ui.sync_saved_views(win, cx, true);
                } else {
                    // Inspect the live projection after the topology and render paths restored it.
                    let (zoom, x, y) = ui.base_projection(win, area);
                    let center = [area[0] + (mid[0] - x) / zoom, area[1] + (mid[1] - y) / zoom];
                    anyhow::ensure!((zoom - 0.63).abs() < 0.001 && (center[0] + 250.).hypot(center[1] - 1200.) < 0.1,
                        "Remote camera restored at {center:?}, zoom {zoom}");
                }
                println!("Remote view target tab={tab} pane={pane}");
                return Ok(true);
            }
            Phase::Open
                if ui.connection.client.is_remote()
                    && (self.tab.is_some() || frame_contains(ui, "@@READY@@")) =>
            {
                if ui.workspace != std::env::var("GFT_TEST_DISPLAY_SESSION")? {
                    return Ok(false);
                }
                if std::env::args().any(|arg| arg == "--test-remote-monitor") {
                    ui.open_monitor_dialog(win, cx)?;
                    ui.monitor_dialog.unwrap().update(cx, |d, w, cx| d.replay_apply_and_close(false, 3, w, cx))??;
                    self.phase = Phase::MonitorGroup;
                    return Ok(false);
                }
                if self.tab.is_none() {
                    self.tab = ui.tab;
                    self.pane = ui.pane;
                    match self.operation {
                        Operation::Linked => ui.create_chromium(Some("about:blank"), None)?,
                        _ => ui.perform(Action::NewTab, cx)?,
                    }
                    return Ok(false);
                }
                let tab = self.tab.context("Missing source tab")?;
                if matches!(self.operation, Operation::Linked) {
                    if self.browser.is_none() {
                        let Some((&browser, _)) = ui.metadata.iter().find(|(id, m)| {
                            pane_id::CHROMIUM_BASE < **id
                                && m["owner"].as_u64() == self.pane
                        }) else {
                            return Ok(false);
                        };
                        ui.request(json!({"type":"regroup","pane":pane_id::address(browser),"browser_only":true}))?;
                        self.browser = Some(browser);
                        return Ok(false);
                    }
                    if !ui.linked_chromium(tab) {
                        return Ok(false);
                    }
                }
                if ui.visible_tabs().len() < 2 {
                    return Ok(false);
                }
                ui.detach_tab(tab, None, win, cx);
                self.phase = Phase::WaitForPeer;
            }
            Phase::MonitorGroup => {
                let Some(group) = &ui.monitor else { return Ok(false); };
                let count = if self.requested_extra { 2 } else { 3 };
                if group.count() != count { return Ok(false); }
                anyhow::ensure!(ui.monitor_window_count == Some(count) && ui.monitor_peer.is_none(),
                    "Monitor preference published out of step with group");
                let members = group.handles();
                anyhow::ensure!(members[0] == handle && group.active_slots().len() == count,
                    "Remote monitor membership is incomplete");
                let source = placement::current_display(win, cx).context("Missing monitor source")?.id();
                let fixture = self.display(win, cx)?;
                anyhow::ensure!(cx.find_display(fixture).is_some(), "Fixture display disappeared");
                let expected = cx.displays().into_iter().map(|d| d.id())
                    .find(|id| *id != source).unwrap_or(source);
                if !members[1].update(cx, |_, w, cx| {
                    placement::current_display(w, cx).is_some_and(|d| d.id() == expected)
                })? {
                    return Ok(false);
                }
                for peer in &members[1..] {
                    anyhow::ensure!(peer.update(cx, |child, _, _| child.workspace == ui.workspace
                        && child.remote_url == ui.remote_url && child.connection.client.is_remote()
                        && !child.remote_peer_pending && child.monitor.as_ref().is_some_and(|m| m.handles() == members))?,
                        "Remote monitor peer has wrong session or group");
                }
                if self.requested_extra {
                    anyhow::ensure!(members == self.retired[..2] && self.retired[2].try_read(cx).is_none(),
                        "Shrinking the group replaced or retained the wrong peer");
                    self.retired = members;
                    // Close the second new peer during its session switch. The first
                    // peer has already acknowledged its session and is staged.
                    let opened = std::cell::Cell::new(0);
                    cx.observe_new(move |_: &mut Desktop, win, cx| {
                        opened.set(opened.get() + 1);
                        if opened.get() == 2 && let Some(win) = win {
                            let peer = win.window_handle();
                            cx.defer(move |cx| { let _ = peer.update(cx, |_, win, _| win.remove_window()); });
                        }
                    }).detach();
                    ui.open_monitor_dialog(win, cx)?;
                    ui.monitor_dialog.unwrap().update(cx, |d, w, cx| d.replay_apply_and_close(false, 4, w, cx))??;
                    self.phase = Phase::MonitorRollback;
                    return Ok(false);
                }
                self.retired = members;
                self.requested_extra = true;
                ui.open_monitor_dialog(win, cx)?;
                ui.monitor_dialog.unwrap().update(cx, |d, w, cx| d.replay_apply_and_close(false, 2, w, cx))??;
            }
            Phase::MonitorRollback => {
                if ui.monitor_apply.is_some() || ui.monitor_peer.is_some() || ui.messages.latest().is_none() {
                    return Ok(false);
                }
                anyhow::ensure!(ui.monitor.as_ref().is_some_and(|m| m.handles() == self.retired)
                    && ui.state.subtabs.as_ref().is_some_and(|s| s.positions.len() == 2)
                    && ui.monitor_window_count == Some(2)
                    && cx.windows().iter().filter(|h| h.downcast::<Desktop>().is_some()).count() == 2,
                    "Interrupted expansion changed the group or left a staged desktop");
                anyhow::ensure!(ui.messages.latest().is_some_and(|message| message.contains("Monitor window did not connect")),
                    "Missing interrupted expansion diagnostic: {:?}", ui.messages.latest());
                // The settled two-window group carries the agent reveal.
                let peer = self.retired[1];
                let before = peer.update(cx, |child, _, cx| -> Result<Option<u64>> {
                    let before = child.tab;
                    child.perform(Action::NewTab, cx)?;
                    Ok(before)
                })??;
                self.agent = Some(AgentReveal { peer, before, target: None, home: (None, None) });
                self.phase = Phase::AgentTab;
            }
            Phase::AgentTab => {
                let agent = self.agent.as_mut().context("Missing agent reveal")?;
                let (peer_tab, peer_pane, peer_slot) = agent.peer.update(cx, |child, _, _| {
                    (child.tab, child.pane, child.monitor.as_ref().map(|m| m.slot))
                })?;
                let (Some(tab), Some(pane), Some(peer_slot)) = (peer_tab, peer_pane, peer_slot) else { return Ok(false) };
                if Some(tab) == agent.before || ui.tab_of(&pane_id::address(pane)) != Some(tab) {
                    return Ok(false);
                }
                let mine = ui.monitor.as_ref().map(|m| m.slot);
                let slot = ui.state.subtabs.as_ref().and_then(|s| s.address(tab)).map(|(_, slot)| slot);
                if slot != Some(peer_slot) {
                    return Ok(false);
                }
                anyhow::ensure!(mine.is_some() && mine != slot, "The agent's tab is in the initiating window's own slot");
                agent.target = Some((tab, pane));
                agent.peer.update(cx, |child, _, cx| child.perform(Action::NewPaneRight, cx))??;
                self.phase = Phase::AgentSplit;
            }
            Phase::AgentSplit => {
                let agent = self.agent.as_mut().context("Missing agent split")?;
                let (tab, pane) = agent.target.context("Missing agent target")?;
                let moved = agent.peer.update(cx, |child, _, _| {
                    child.tab == Some(tab) && child.pane.is_some_and(|id| id != pane)
                        && child.tab_of(&pane_id::address(pane)) == Some(tab)
                        && !child.workspace_edit_pending() && child.pending_pane_focus.is_none()
                })?;
                if !moved { return Ok(false); }
                agent.home = (ui.tab, ui.pane);
                // Neither window holds the keyboard: only the reveal may give
                // it, and only to the peer.
                win.blur(cx);
                agent.peer.update(cx, |_, window, cx| window.blur(cx))?;
                // Dispatch the panel's row action with its server prefix and
                // pointer owner so local focus restoration also runs.
                let id = format!("{}{}{}/{}", ui.session_group(), mod_panel::SERVER_MARK, ui.workspace, pane_id::address(pane));
                ui.dispatch_mod_requests(
                    vec![graffitty_mods::Request::Run { copy: 0, name: "FocusAgent".into(), args: json!({"id": id}) }],
                    Some((0, None)),
                    win,
                    cx,
                );
                anyhow::ensure!(ui.mod_focus.is_none(), "The reveal stayed pending in the initiating window: {:?}", ui.messages.latest());
                anyhow::ensure!(!ui.focus.is_focused(win), "The initiating window took the keyboard focus");
                self.phase = Phase::AgentRevealed;
            }
            Phase::AgentRevealed => {
                let agent = self.agent.as_ref().context("Missing agent reveal")?;
                let (tab, pane) = agent.target.context("Missing agent target")?;
                let (shown, focused, active) = agent.peer.update(cx, |child, window, _| {
                    let committed = child.state.layout.tabs.get(&tab)
                        .is_some_and(|layout| layout.focused == pane_id::address(pane));
                    (child.tab == Some(tab) && child.pane == Some(pane) && committed
                        && child.pane_focus_ticket.is_none() && child.pending_pane_focus.is_none(),
                        child.focus.is_focused(window), window.is_window_active())
                })?;
                anyhow::ensure!((ui.tab, ui.pane) == agent.home, "The initiating window changed its tab or pane");
                anyhow::ensure!(!ui.focus.is_focused(win), "The initiating window took the keyboard focus back");
                anyhow::ensure!(ui.mod_focus.is_none(), "A reveal is pending again in the initiating window");
                if !(shown && focused) {
                    return Ok(false);
                }
                // Key-window state depends on the app being frontmost; record it only.
                trace_workspace(&ui.workspace, format_args!("agent reveal peer active={active}"));
                return Ok(true);
            }
            Phase::WaitForPeer => {
                let display = placement::current_display(win, cx).context("Missing source display")?.id();
                let mut matching = Vec::new();
                for peer in cx
                    .windows()
                    .into_iter()
                    .filter_map(|w| w.downcast::<Desktop>())
                    .filter(|w| *w != handle)
                {
                    let ready = peer.update(cx, |other, window, cx| {
                        let expected = match self.operation {
                            Operation::Detach => {
                                !other.workspace.is_empty()
                                    && other.workspace != ui.workspace
                                    && other.pane == self.pane
                                    && other.tab == self.tab
                                    && !ui.state.tabs.contains_key(&self.tab.unwrap())
                            }
                            Operation::Linked => {
                                other.workspace == ui.workspace
                                    && other.visible_tabs().as_ref() == [self.tab.unwrap()]
                                    && other.pane == self.pane
                                    && !ui.visible_tabs().contains(&self.tab.unwrap())
                                    && self.browser.is_some_and(|id| ui.browsers.contains_key(&id))
                            }
                        };
                        expected
                            && other.connection.client.is_remote()
                            && other.remote_url == ui.remote_url
                            && placement::current_display(window, cx).is_some_and(|d| d.id() == display)
                            && frame_contains(other, "@@READY@@")
                    })?;
                    if ready {
                        matching.push(peer);
                    }
                }
                if matching.len() == 1 {
                    self.peer = matching.pop();
                    ui.return_to_this_computer(cx);
                    self.phase = Phase::ReturnHome;
                }
            }
            Phase::ReturnHome if !ui.connection.client.is_remote() => {
                anyhow::ensure!(
                    matches!(
                        launch_file()?.try_lock(),
                        Err(std::fs::TryLockError::WouldBlock)
                    ),
                    "Returning home dropped the peer's launch lease"
                );
                let payload = std::env::var("GFT_TEST_DISPLAY_PAYLOAD")?;
                let marker = std::env::var("GFT_TEST_DISPLAY_MARKER")?;
                self.peer
                    .unwrap()
                    .update(cx, |child, _, _| -> Result<()> {
                        anyhow::ensure!(
                            !frame_contains(child, &marker),
                            "Terminal already displayed the new payload"
                        );
                        let pane = child.pane.context("Missing remote terminal")?;
                        child
                            .connection
                            .client
                            .input(SessionId(pane), format!("{payload}\n").as_bytes())
                    })??;
                self.phase = Phase::ReadEcho;
            }
            Phase::ReadEcho => {
                let marker = std::env::var("GFT_TEST_DISPLAY_MARKER")?;
                if self.peer.unwrap().update(cx, |ui, win, _| {
                    let received = frame_contains(ui, &marker);
                    if received {
                        win.remove_window();
                    }
                    received
                })? {
                    self.phase = Phase::Released;
                }
            }
            Phase::Released => {
                launch_file()?.try_lock()?;
                return Ok(true);
            }
            _ => {}
        }
        Ok(false)
    }

    /// RemoteClient._remote_sessions_changed on a computer: signing in to a
    /// server with no session asks for one by itself, once per connection.
    /// Refused, Retry and Cancel stay up and nothing asks again. Accepted,
    /// the window attaches to that one session and its shell takes input.
    fn empty_step(&mut self, refused: bool, ui: &mut Desktop, win: &mut Window, cx: &mut Context<Desktop>) -> Result<bool> {
        if !ui.connection.client.is_remote() {
            return Ok(false);
        }
        let Some(sessions) = ui.sessions.as_array().cloned() else { return Ok(false) };
        if refused {
            anyhow::ensure!(ui.workspace.is_empty() && sessions.is_empty(),
                "A refused first session attached {:?}, sessions {sessions:?}", ui.workspace);
            if self.reselected {
                if !ui.empty_session.is_failed() { return Ok(false); }
                anyhow::ensure!(ui.workspace_requests.is_empty(), "Reselect sent a duplicate request");
                println!("Selecting the connected server again produced one new refusal.");
                return Ok(true);
            }
            if matches!(self.phase, Phase::Released) {
                if ui.first_session() == crate::servers::FirstSession::Creating {
                    return Ok(false);
                }
                anyhow::ensure!(!ui.empty_session.is_failed() && ui.workspace_requests.is_empty(),
                    "A late refusal reopened the cancelled dialog");
                anyhow::ensure!(ui.servers.is_some(), "Cancel did not open Servers");
                if self.click_buttons {
                    let url = ui.remote_url.as_deref().context("Empty server URL missing")?;
                    let chooser = ui.servers.context("Missing Servers window")?;
                    let Some(position) = chooser.read(cx)?.replay_card_center(url) else { return Ok(false) };
                    let probe = cx.remove_global::<RefusalButtons>();
                    anyhow::ensure!(!probe.clicked_through.get(), "New Tab was clickable behind the refusal dialog");
                    cx.defer(move |cx| {
                        let _ = chooser.update(cx, |_, win, cx| {
                            win.defer(cx, move |win, cx| click_at(position, win, cx));
                        });
                    });
                    self.reselected = true;
                }
                println!("Cancelled Retry drained its refusal and returned to Servers.");
                return Ok(!self.reselected);
            }
            if !ui.empty_session.is_failed() {
                anyhow::ensure!(self.refused_at.is_none(), "The refusal dialog closed without Cancel");
                return Ok(false);
            }
            // A second request would hold a ticket until its reply.
            anyhow::ensure!(ui.first_session() == crate::servers::FirstSession::Failed && ui.workspace_requests.is_empty(),
                "A refused first session asked again: {:?}", ui.first_session());
            if self.click_buttons && !cx.has_global::<RefusalButtons>() {
                cx.set_global(RefusalButtons::default());
                cx.notify();
            }
            let since = *self.refused_at.get_or_insert_with(Instant::now);
            if since.elapsed() < Duration::from_millis(1500) {
                return Ok(false);
            }
            let new_tab = commands::ShellCommand(graffitty_client_config::bindings::Action::NewTab);
            anyhow::ensure!(!win.is_action_available(&new_tab, cx)
                && !win.is_action_available(&servers::ShowServers, cx),
                "Native menu actions were available behind the refusal dialog");
            println!("Empty server refusal: Retry and Cancel stayed up and GPUI did not ask again.");
            // Dispatch before the next poll can consume the server's reply.
            if self.click_buttons {
                let probe = cx.global::<RefusalButtons>();
                let [retry, cancel] = probe.actions.get().context("Missing Retry and Cancel bounds")?;
                let buttons = [probe.new_tab.get().context("Missing New Tab bounds")?, retry, cancel];
                win.defer(cx, move |win, cx| {
                    for position in buttons {
                        click_at(position, win, cx);
                    }
                    println!("Dispatched mouse clicks on Retry and Cancel.");
                });
            } else {
                win.defer(cx, |win, cx| {
                    for key in ["enter", "enter", "escape"] {
                        win.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
                    }
                });
            }
            self.phase = Phase::Released;
            return Ok(false);
        }
        anyhow::ensure!(!ui.empty_session.is_failed(), "The first session was refused: {:?}", ui.messages.latest());
        anyhow::ensure!(sessions.len() <= 1, "The empty server got {} sessions: {sessions:?}", sessions.len());
        match self.phase {
            Phase::Open => {
                let Some(pane) = ui.pane else { return Ok(false) };
                let attached = sessions.first().is_some_and(|s| s["id"] == ui.workspace.as_str());
                if !attached || !frame_contains(ui, "@@READY@@") || !ui.can_target_pane(pane) {
                    return Ok(false);
                }
                // The fixture shell prints the file each input line names.
                let payload = std::env::var("GFT_TEST_DISPLAY_PAYLOAD")?;
                ui.connection.client.input(SessionId(pane), format!("{payload}\n").as_bytes())?;
                self.pane = Some(pane);
                self.phase = Phase::ReadEcho;
            }
            Phase::ReadEcho => {
                let marker = std::env::var("GFT_TEST_DISPLAY_MARKER")?;
                anyhow::ensure!(ui.pane == self.pane && sessions.len() == 1, "The attached terminal changed");
                if frame_contains(ui, &marker) {
                    println!("Empty server: one session {} attached and its shell echoed {marker}.", ui.workspace);
                    if self.sessions_connect {
                        anyhow::ensure!(ui.local_return.as_ref().map(|(_, id)| id) == self.local.as_ref(),
                            "Missing original local session");
                        ui.session_action("ConnectServer", &json!({"server": graffitty_client_core::sessions_list::LOCAL}), win, cx)
                            .context("Missing local connect action")??;
                        self.phase = Phase::ReturnHome;
                        return Ok(false);
                    }
                    return Ok(true);
                }
            }
            _ => {}
        }
        Ok(false)
    }

    fn display(&self, win: &Window, cx: &App) -> Result<DisplayId> {
        let source = placement::current_display(win, cx).context("Missing source display")?.id();
        if let Ok(raw) = std::env::var("GFT_TEST_SECOND_DISPLAY") {
            let target = DisplayId::new(raw.parse()?);
            anyhow::ensure!(source != target, "Source already on fixture display");
            return Ok(target);
        }
        Ok(source)
    }
}

fn launch_file() -> Result<std::fs::File> {
    let path = std::env::args()
        .find_map(|arg| arg.strip_prefix("--remote-connection=").map(String::from))
        .context("Missing launch file")?;
    Ok(std::fs::File::open(path)?)
}


fn click_at(position: Point<Pixels>, win: &mut Window, cx: &mut App) {
    win.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent { position, ..Default::default() }), cx);
    win.dispatch_event(PlatformInput::MouseDown(MouseDownEvent {
        position, button: MouseButton::Left, click_count: 1, ..Default::default()
    }), cx);
    win.dispatch_event(PlatformInput::MouseUp(MouseUpEvent {
        position, button: MouseButton::Left, click_count: 1, ..Default::default()
    }), cx);
}
