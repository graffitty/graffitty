use super::*;
use graffitty_protocol::graph::Edge;

#[derive(Default)]
pub(super) struct Trial {
    step: usize,
    changed: Option<Instant>,
    endpoints: [String; 2],
    other: Option<Edge>,
    offset: [f32; 2],
    aim: Option<(Point<Pixels>, Point<Pixels>)>,
}

impl Trial {
    pub fn step(
        &mut self,
        ui: &mut Desktop,
        win: &mut Window,
        cx: &mut Context<Desktop>,
    ) -> Result<bool> {
        anyhow::ensure!(
            self.changed.get_or_insert_with(Instant::now).elapsed() < Duration::from_secs(20),
            "wire menu step {} timed out, menu {:?}, inspected {:?}",
            self.step,
            ui.graph.wire_menu,
            ui.inspected_wire()
        );
        let Some(tab) = ui.tab else { return Ok(false) };
        let (_, x, y) = ui.navigation.project(1., 0., 0.);
        let offset = [x, y];
        let [from, to] = &self.endpoints;
        let port_pair = |port: &str| json!({"from":from,"to":to,"from_port":port,"to_port":"in"});
        let active = format!("{from}/send>{to}/in");
        let wires = ui
            .connection
            .client
            .graph()
            .map(|g| g.edges.as_slice())
            .unwrap_or(&[]);
        let selected = wires.iter().find(|e| e.key() == active);
        if let Some(other) = &self.other {
            anyhow::ensure!(
                wires.contains(other),
                "control wire changed at step {}",
                self.step
            );
        }
        let menu_click = |ui: &Desktop,
                          row: usize,
                          win: &mut Window,
                          cx: &mut Context<Desktop>|
         -> Result<bool> {
            let Some((key, at)) = &ui.graph.wire_menu else {
                return Ok(false);
            };
            anyhow::ensure!(key == &active, "wrong context menu target {key}");
            // This desktop menu contains a destructive item and uses compact rows.
            let (height, _, separator, _) = crate::context_menu::metrics(false, true);
            let y = 8. + height * (row as f32 + 0.5) + if row == 2 { separator } else { 0. };
            let pos = *at + point(px(48.), px(y));
            fixture_click(pos, MouseButton::Left, win, cx)?;
            Ok(true)
        };
        // The split and the gap edit both change the workspace revision.
        // Let startup sizing and the split settle before editing the layout.
        if matches!(self.step, 0 | 1 | 20 | 21) && (ui.workspace_edit_pending()
            || ui.pending_pane_focus.is_some() || ui.fit_motion.is_some()) {
            return Ok(false);
        }
        match self.step {
            0 if ui.frames.len() == 1 => ui.perform(Action::NewPaneRight, cx)?,
            1 if ui.frames.len() == 2 => {
                let mut ids: Vec<_> = ui.frames.keys().map(|id| pane_id::address(*id)).collect();
                ids.sort_by(|a, b| ui.pane_rects[a][0].total_cmp(&ui.pane_rects[b][0]));
                self.endpoints = ids.try_into().unwrap();
                let mut layout = ui.state.layout.tabs[&tab].clone();
                layout.gap = Some(100.);
                ui.request(json!({"type":"workspace_edit","expected_revision":ui.state.revision,"edit":{"op":"tab","tab":tab,"layout":layout,"settings":null}}))?;
                for node in &self.endpoints {
                    ui.request(json!({"type":"rpc","session":pane_id::parse(node),"method":"agent.event",
                        "params":{"provider":"codex","event":"SessionStart","session_id":format!("wire-{node}")}}))?;
                }
            }
            2 if ui.state.layout.tabs[&tab].gap == Some(100.)
                && ui.connection.client.graph().is_some_and(|g| {
                    g.nodes.iter().filter(|n| n.builtin()).count() == 2
                }) =>
            {
                for port in ["read", "send"] {
                    ui.graph_edit("graph.connect", port_pair(port))?;
                }
                ui.graph.open = true;
            }
            // The optimistic preview has no server-assigned creation revision.
            // Compare later steps against the acknowledged pair.
            3 if wires.len() == 2 && ui.graph.pending_edits.is_empty()
                && wires.iter().all(|edge| edge.created_revision.is_some()) => {
                self.other = Some(
                    wires
                        .iter()
                        .find(|e| e.from_port == "read")
                        .unwrap()
                        .clone(),
                );
                self.offset = offset;
            }
            4 | 6 | 9 | 12 | 15 => {
                let Some(start) = ui.graph_socket_position(win, from, "send", true) else {
                    return Ok(false);
                };
                let end = ui.graph_socket_position(win, to, "in", false).unwrap();
                let mid = start + (end - start) * 0.5;
                anyhow::ensure!(
                    ui.on_canvas(mid, win) && ui.pane_at(mid, win, cx).is_none(),
                    "wire midpoint is obscured: {mid:?}"
                );
                if self.step == 4 {
                    mouse_gesture(mid, mid + point(px(34.), px(18.)), 1, true, win, cx);
                } else {
                    fixture_click(mid, MouseButton::Right, win, cx)?;
                }
            }
            5 if offset != self.offset && ui.pan.is_none() => {
                anyhow::ensure!(ui.graph.wire_menu.is_none(), "right drag opened a menu");
                println!(
                    "Right drag on {active} panned by {:?} with no menu.",
                    offset
                );
            }
            7 | 10 | 13 | 16 => {
                let row = match self.step {
                    7 => 0,
                    16 => 2,
                    _ => 1,
                };
                if !menu_click(ui, row, win, cx)? {
                    return Ok(false);
                }
            }
            8 if ui.inspected_wire() == Some(&active) => {
                println!("Queue Inspector opened for {active}.");
                ui.close_history();
            }
            11 if selected.is_some_and(|e| e.muted) => println!("Only {active} paused."),
            14 if selected.is_some_and(|e| !e.muted) => println!("Only {active} resumed."),
            17 if wires.len() == 1 && selected.is_none() => {
                println!(
                    "Removed {active}. Control wire {} retained all settings.",
                    self.other.as_ref().unwrap().key()
                );
                ui.graph_undo(true)?;
            }
            18 if selected.is_some_and(|edge| !edge.muted)
                && self.changed.is_some_and(|at| at.elapsed() > Duration::from_millis(500)) =>
            {
                ui.graph_undo(false)?;
            }
            19 if wires.len() == 1 && selected.is_none() => {
                println!("Undo restored the removed wire and redo removed it again.");
                ui.graph_undo(true)?;
            }
            20 if selected.is_some() && wires.len() == 2 => {
                let mut layout = ui.state.layout.tabs[&tab].clone();
                layout.enabled = false;
                for pane in &mut layout.windows {
                    pane.rect = ui.pane_rects[&pane.key];
                    pane.rect[3] = 80.;
                }
                ui.request(json!({"type":"workspace_edit","expected_revision":ui.state.revision,
                    "edit":{"op":"tab","tab":tab,"layout":layout,"settings":null}}))?;
            }
            21 if !ui.state.layout.tabs[&tab].enabled => {
                let Some(aim) = ui.compact_output_drag(win, from, "send") else { return Ok(false) };
                if self.aim.replace(aim) != Some(aim) { return Ok(false); }
                let (start, center) = aim;
                let end = center + point(px(9.), px(0.));
                println!("Alt-drag compact Send from {start:?} to {end:?} at revision {}", ui.state.revision);
                modified_mouse_gesture(start, end, 1, false, true, win, cx);
            }
            22 if ui.graph.port_choice.is_some() => {
                let menu = ui.graph.port_choice.as_ref().unwrap();
                anyhow::ensure!(menu.choosing == Some(true), "expected output-port chooser");
                anyhow::ensure!(wires.len() == 2 && selected.is_some(), "reconnected before choosing a port");
                let (height, _, _, _) = crate::context_menu::metrics(false, false);
                fixture_click(menu.at + point(px(48.), px(8. + 2.5 * height)), MouseButton::Left, win, cx)?;
            }
            23 if wires.len() == 2 && selected.is_none()
                && wires.iter().any(|e| e.from == *from && e.from_port == "turn_completed" && e.to == *to) =>
            {
                println!("Dragged the second compact dot and chose the third output. Control wire stayed unchanged.");
                if !ui.requests.is_empty() { return Ok(false); }
                let mut layout = ui.state.layout.tabs[&tab].clone();
                let bend = "reroute:undo-replay".to_owned();
                layout.graph_visual.routes.insert(active.clone(), vec![bend.clone()]);
                layout.graph_visual.reroutes.insert(bend, graffitty_workspace_core::tiling::Reroute { position: [42., 71.] });
                ui.graph_step(cx, |ui| {
                    ui.graph_edit("graph.connect", port_pair("send"))?;
                    ui.request(json!({"type":"workspace_edit", "expected_revision":ui.state.revision,
                        "edit":{"op":"tab","tab":tab,"layout":layout,"settings":null}}))
                })?;
                anyhow::ensure!(ui.requests.len() == 2, "Expected the wire and layout requests to be in flight");
                ui.graph_undo(true)?;
            }
            24 if selected.is_some_and(|e| e.created_revision.is_some())
                && ui.state.layout.tabs[&tab].graph_visual.routes.contains_key(&active) => {}
            25 if selected.is_none() && ui.requests.is_empty()
                && !ui.state.layout.tabs[&tab].graph_visual.routes.contains_key(&active) => {
                anyhow::ensure!(!ui.state.layout.tabs[&tab].graph_visual.reroutes.contains_key("reroute:undo-replay"));
                ui.graph_undo(false)?;
            }
            26 if wires.len() == 3 && selected.is_some_and(|e| e.created_revision.is_some()) && ui.requests.is_empty() => {
                let visual = &ui.state.layout.tabs[&tab].graph_visual;
                anyhow::ensure!(visual.routes.get(&active).is_some_and(|ids| ids == &["reroute:undo-replay"]));
                anyhow::ensure!(visual.reroutes["reroute:undo-replay"].position == [42., 71.]);
                println!("Undo queued before either reply removed the wire and bend. Redo restored both.");
                return Ok(true);
            }
            _ => return Ok(false),
        }
        self.step += 1;
        self.changed = Some(Instant::now());
        cx.notify();
        Ok(false)
    }
}
