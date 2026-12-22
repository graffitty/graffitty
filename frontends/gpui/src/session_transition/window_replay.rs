use super::*;

#[derive(Default)]
pub(crate) struct Trial {
    second: Option<WindowHandle<Desktop>>,
    /// The interrupted flights passed and a second real tab was requested.
    tab_requested: bool,
    /// Both windows began the session flights the tab switch interrupts.
    flights_begun: bool,
    /// The tab switch freed this window's flight; the reverse case runs next.
    tab_switched: bool,
    /// A session switch began over a Push/Pull painted mid-way.
    reversed: bool,
}

impl Trial {
    pub(crate) fn step(
        &mut self,
        ui: &mut Desktop,
        window: &Window,
        cx: &mut Context<Desktop>,
    ) -> Result<bool> {
        let Some(second) = self.second else {
            if ui.workspace_topology_ready {
                self.second = Some(ui.new_window(None, cx)?);
            }
            return Ok(false);
        };
        if !self.tab_requested {
            let passed = second.update(cx, |peer, sibling, cx| interrupted_windows(ui, window, peer, sibling, cx))??;
            if passed {
                ui.perform(Action::NewTab, cx)?;
                self.tab_requested = true;
            }
            return Ok(false);
        }
        let tabs = ui.visible_tabs().into_owned();
        let Some(target) = tabs.iter().copied().find(|tab| Some(*tab) != ui.tab) else {
            return Ok(false);
        };
        if !self.flights_begun {
            // The new tab may have arrived with its own Push/Pull: wait it out,
            // so the switch below departs from a settled, painted tab. An
            // awaited created tab would select itself and end the flight early.
            // The flights interrupted above must also have finished: a session
            // switch over a flight still arriving captures no departure
            // (`retire_into`'s `capture_sheet`, Godot's hidden sheet).
            if ui.created_tab.is_some() || ui.tab.is_none() || ui.painted_tab.is_none() || ui.frames.is_empty()
                || ui.departure.is_some() || !ui.retired_tabs.is_empty() || ui.session_flight.is_some()
            {
                return Ok(false);
            }
            let begun = second.update(cx, |peer, _, cx| -> bool {
                if !peer.workspace_topology_ready || peer.painted_tab.is_none() || peer.frames.is_empty()
                    || peer.session_flight.is_some()
                {
                    return false;
                }
                for desktop in [&mut *ui, &mut *peer] {
                    desktop.session_effect = Mode::FlyAway;
                    desktop.begin_session_flight("tab-switch", false);
                }
                cx.notify();
                true
            })?;
            if begun {
                // Each window's next render captures its departure and starts the clock.
                self.flights_begun = true;
                cx.notify();
            }
            return Ok(false);
        }
        if !self.tab_switched {
            self.tab_switched = second.update(cx, |peer, sibling, _| tab_switch_during_flights(ui, peer, sibling, target))??;
            return Ok(false);
        }
        self.session_switch_during_push_pull(ui, target)
    }

    /// The reverse interruption: a session switch while Push/Pull is drawn
    /// mid-way. Godot 2D hides its sheet for Push/Pull, so the session
    /// captures no departure (`Flat2DWorld.begin_session_transition`), and
    /// GPUI's last painted frame is the cross-faded, zoomed pair of tabs.
    fn session_switch_during_push_pull(&mut self, ui: &mut Desktop, target: u64) -> Result<bool> {
        if self.reversed {
            let flight = ui.session_flight.as_ref()
                .ok_or_else(|| anyhow::anyhow!("The session switch over Push/Pull started no flight"))?;
            if flight.capture || flight.started.is_none() {
                return Ok(false);
            }
            anyhow::ensure!(ui.departure.is_none() && ui.retired_tabs.is_empty(), "Push/Pull layers survived the session switch");
            anyhow::ensure!(flight.retiring.is_empty(), "The session switch over Push/Pull retired session layers");
            anyhow::ensure!(
                flight.departure.is_none(),
                "A session switch during Push/Pull captured a departure from the mid-switch frame"
            );
            return Ok(true);
        }
        let Some(departure) = ui.departure.clone() else {
            // The last Push/Pull ended before it was caught mid-way: start another from a settled tab.
            if ui.session_flight.is_some() || ui.created_tab.is_some() || ui.painted_tab.is_none()
                || !ui.retired_tabs.is_empty()
            {
                return Ok(false);
            }
            ui.tab_effect = tab_transition::Mode::PushPull;
            ui.select(Some(target))?;
            anyhow::ensure!(
                ui.departure.as_ref().is_some_and(|departure| departure.outgoing),
                "Push/Pull did not start from the live outgoing tab"
            );
            return Ok(false);
        };
        // A render has drawn both tabs once the arriving panes started the clock.
        // Late in the switch the capture frame could already be at rest.
        let phase = departure.phase_at(frame_instant());
        let painted = ui.painted_tab.is_some_and(|(tab, _)| Some(tab) == ui.tab);
        if departure.waiting() || !painted || phase <= 0. || phase >= 0.8 {
            return Ok(false);
        }
        anyhow::ensure!(ui.session_flight.is_none(), "A session flight outlived the tab switch");
        ui.begin_session_flight("push-pull", false);
        anyhow::ensure!(ui.session_flight.is_some(), "Session switch effects are disabled");
        self.reversed = true;
        Ok(false)
    }
}

/// The flight is past capture and bind: its departing layers exist and fly.
fn departing_layers(desktop: &Desktop) -> Result<Option<(Instant, Instant)>> {
    let flight = desktop.session_flight.as_ref()
        .ok_or_else(|| anyhow::anyhow!("The session flight ended before the tab switch"))?;
    let Some(started) = flight.started else { return Ok(None) };
    let departure = flight.departure.as_ref()
        .ok_or_else(|| anyhow::anyhow!("The session flight started without a departing layer"))?;
    anyhow::ensure!(
        departure.started.is_some() && departure.chrome.is_some() && !departure.pane_rects.is_empty(),
        "The departing layer has no captured chrome or panes"
    );
    Ok(Some((flight.requested, started)))
}

/// Both windows interrupt their own session flight: each keeps the region it painted.
fn interrupted_windows(
    ui: &mut Desktop,
    window: &Window,
    peer: &mut Desktop,
    sibling: &mut Window,
    cx: &mut Context<Desktop>,
) -> Result<bool> {
    if !peer.workspace_topology_ready || ui.painted_tab.is_none() || peer.painted_tab.is_none() {
        return Ok(false);
    }
    let first = Bounds::new(point(px(11.), px(12.)), size(px(20.), px(30.)));
    let other = Bounds::new(point(px(71.), px(72.)), size(px(8.), px(9.)));
    for desktop in [&mut *ui, &mut *peer] {
        desktop.session_effect = Mode::FlyAway;
        desktop.begin_session_flight("next", false);
    }
    ui.session_flight_frame(window);
    peer.session_flight_frame(sibling);
    note_painted(window, first);
    note_painted(sibling, other);
    peer.begin_session_flight("interrupted", false);
    ui.begin_session_flight("interrupted", false);
    let b = peer
        .session_flight_frame(sibling)
        .ok_or_else(|| anyhow::anyhow!("missing sibling flight"))?;
    let a = ui
        .session_flight_frame(window)
        .ok_or_else(|| anyhow::anyhow!("missing original flight"))?;
    anyhow::ensure!(
        b.painted.as_slice() == [rect_of(other)] && a.painted.as_slice() == [rect_of(first)],
        "Interrupted windows captured the wrong painted regions"
    );
    // Two connection owners can use the same page IDs but display different tab orders.
    let pane = pane_id::CHROMIUM_BASE + 1;
    let pages = [1, 2, 3];
    let now = Instant::now();
    for (desktop, held) in [(&mut *ui, [3, 1, 2]), (&mut *peer, [2, 3, 1])] {
        desktop.metadata.insert(pane, json!({}));
        browser_tabs::with_strip(desktop.strip_owner, pane, |strip| strip.hold(held.to_vec(), now));
    }
    ui.sync_browser_input(window, cx);
    peer.sync_browser_input(sibling, cx);
    let order = |owner| browser_tabs::with_strip(owner, pane, |strip| strip.shown_order(&pages, now));
    anyhow::ensure!(order(ui.strip_owner) == [3, 1, 2] && order(peer.strip_owner) == [2, 3, 1]);
    peer.metadata.remove(&pane);
    peer.sync_browser_input(sibling, cx);
    anyhow::ensure!(order(ui.strip_owner) == [3, 1, 2] && order(peer.strip_owner) == pages);
    Ok(true)
}

/// UI-17: a tab switch frees this window's session flight, as Godot's
/// `_clear_switch_visuals` does, and Push/Pull leaves from the live tab
/// (`Flat2DWorld._start_transition_2d`). The other window's flight flies on.
fn tab_switch_during_flights(
    ui: &mut Desktop,
    peer: &mut Desktop,
    sibling: &mut Window,
    target: u64,
) -> Result<bool> {
    let (Some(_), Some(held)) = (departing_layers(ui)?, departing_layers(peer)?) else {
        return Ok(false);
    };
    anyhow::ensure!(ui.effect_allows("tab_switch"), "Tab switch effects are disabled");
    ui.tab_effect = tab_transition::Mode::PushPull;
    let (old, peer_tab) = (ui.tab, peer.tab);
    ui.select(Some(target))?;
    anyhow::ensure!(ui.tab == Some(target), "The tab switch did not reach tab {target}");
    anyhow::ensure!(ui.session_flight.is_none(), "The tab switch kept the interrupted session flight's layers");
    anyhow::ensure!(
        ui.departure.as_ref().is_some_and(|departure| Some(departure.tab) == old && departure.outgoing),
        "Push/Pull did not start from the live outgoing tab"
    );
    anyhow::ensure!(
        peer.tab == peer_tab && departing_layers(peer)? == Some(held),
        "Another window's tab switch changed this window's session flight"
    );
    anyhow::ensure!(
        peer.session_flight_frame(sibling).is_some(),
        "The other window's session flight stopped drawing"
    );
    Ok(true)
}
