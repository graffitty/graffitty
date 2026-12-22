use super::*;
use graffitty_protocol::graph::Edge;

impl Desktop {
    pub(super) fn remove_wire(&mut self, edge: &Edge) -> Result<()> {
        self.remove_wires(std::slice::from_ref(edge))
    }

    /// Disconnect wires and drop their reroute routes, as Godot erases a
    /// removed wire's route and prunes reroutes no route uses.
    pub(super) fn remove_wires(&mut self, edges: &[Edge]) -> Result<()> {
        self.disconnect_wires(edges)?;
        let Some(tab) = self.tab else { return Ok(()) };
        let Some(mut layout) = self.state.layout.tabs.get(&tab).cloned() else { return Ok(()) };
        let removed: std::collections::BTreeSet<String> = edges.iter().map(Edge::key).collect();
        if !layout.graph_visual.prune(|key| !removed.contains(key)) {
            return Ok(());
        }
        self.request_graph_visual(tab, layout.graph_visual)
    }

    pub(super) fn disconnect_wires(&mut self, edges: &[Edge]) -> Result<()> {
        for edge in edges {
            self.graph_edit(
                "graph.disconnect",
                json!({
                    "from":edge.from, "from_port":edge.from_port, "to":edge.to, "to_port":edge.to_port
                }),
            )?;
        }
        Ok(())
    }

    /// GraphWorkspaceTools.open_wire_menu: an in-app PopupChrome menu
    /// (`prefer_native_menu = false`) with the destructive Remove last.
    pub(crate) fn wire_overlay(&self, _win: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let (key, at) = self.graph.wire_menu.as_ref()?;
        let edge = self.connection.client.graph()?.edges.iter().find(|e| e.key() == *key)?;
        let pause = if edge.muted { "Resume connection" } else { "Pause connection" };
        let items = vec![
            Some(context_menu::Item::new(self.label("Queue Inspector"), "Queue Inspector")),
            Some(context_menu::Item::new(self.label(pause), pause)),
            None,
            Some(context_menu::Item::new(self.label("Remove connection"), "Remove connection")
                .icon(context_menu::Icon::Asset("trash-2.svg")).danger()),
        ];
        let list = context_menu::popup(self, "wire-menu", *at, items, cx, |ui, label, _, cx| {
            if let Some((key, _)) = ui.graph.wire_menu.take()
                && let Some(edge) = ui.connection.client.graph().and_then(|g| g.edges.iter().find(|e| e.key() == key)).cloned()
            {
                let result = match label {
                    "Queue Inspector" => {
                        ui.inspect_wire(key);
                        Ok(())
                    }
                    // One undo step, as in Godot.
                    "Remove connection" => ui.graph_step(cx, |ui| ui.remove_wire(&edge)),
                    _ if (label == "Pause connection") != edge.muted => ui.graph_step(cx, |ui| ui.toggle_edge_mute(&edge)),
                    _ => Ok(()),
                };
                ui.result(result, cx);
            }
        });
        Some(context_menu::overlay(self, list, |ui| ui.graph.wire_menu = None, cx))
    }
}

impl Desktop {
    /// How many selected reroutes the reroute menu acts on.
    fn reroute_count(&self) -> usize {
        let Some(tab) = self.tab else { return 0 };
        let Some(layout) = self.state.layout.tabs.get(&tab) else { return 0 };
        match &self.graph.selected_reroutes {
            Some((t, ids)) if *t == tab => ids.iter().filter(|id| layout.graph_visual.reroutes.contains_key(*id)).count(),
            _ => 0,
        }
    }

    /// GraphWorkspaceTools.open_reroute_menu (`prefer_native_menu`): one
    /// item that removes the selected reroutes and keeps their wires
    /// connected, as one undo step. Native where the platform has menus.
    pub(crate) fn open_reroute_menu(&mut self, at: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        let count = self.reroute_count();
        if count == 0 {
            return;
        }
        let item = context_menu::action(0, self.label(remove_label(count)), true);
        let native = context_menu::native(at, vec![item], window, cx, |ui, _, cx| {
            let result = ui.graph_step(cx, |ui| ui.delete_selected_reroutes());
            ui.result(result, cx);
        });
        if !native {
            self.graph.reroute_menu = Some(at);
        }
    }

    pub(crate) fn reroute_overlay(&self, _win: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let at = self.graph.reroute_menu?;
        let count = self.reroute_count();
        if count == 0 {
            return None;
        }
        let items = vec![Some(context_menu::Item::new(self.label(remove_label(count)), ()))];
        let list = context_menu::popup(self, "reroute-menu", at, items, cx, |ui, _, _, cx| {
            ui.graph.reroute_menu = None;
            let result = ui.graph_step(cx, |ui| ui.delete_selected_reroutes());
            ui.result(result, cx);
        });
        Some(context_menu::overlay(self, list, |ui| ui.graph.reroute_menu = None, cx))
    }
}

/// A connection waiting for Godot's port menu on a compact node.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PortChoice {
    pub(crate) at: Point<Pixels>,
    pub(crate) source: (String, String),
    pub(crate) target: (String, String),
    /// Which end still needs choosing: Some(true) the source, Some(false)
    /// the target, None ready to connect.
    pub(crate) choosing: Option<bool>,
    choose_target: bool,
    reconnect: Option<Reconnect>,
}

#[derive(Clone, Debug, PartialEq)]
struct Reconnect {
    wires: Vec<Edge>,
    output: bool,
    tab: u64,
    revision: u64,
}

impl PortChoice {
    pub(super) fn new(source: (String, String), target: (String, String), compact: &std::collections::BTreeSet<String>, at: Point<Pixels>) -> Self {
        let choose_target = compact.contains(&target.0);
        let choosing = if compact.contains(&source.0) { Some(true) } else { choose_target.then_some(false) };
        Self { at, source, target, choosing, choose_target, reconnect: None }
    }

    pub(super) fn reconnect(
        wires: Vec<Edge>, output: bool, endpoint: (String, String), compact: bool,
        tab: u64, revision: u64, at: Point<Pixels>,
    ) -> Option<Self> {
        let first = wires.first()?;
        let (source, target) = if output {
            (endpoint, (first.to.clone(), first.to_port.clone()))
        } else {
            ((first.from.clone(), first.from_port.clone()), endpoint)
        };
        Some(Self {
            source, target, at, choosing: compact.then_some(output), choose_target: false,
            reconnect: Some(Reconnect { wires, output, tab, revision }),
        })
    }

    /// Take `port` for the end being chosen and move to the next.
    pub(crate) fn choose(&mut self, port: String) {
        let Some(output) = self.choosing else { return };
        if output {
            self.source.1 = port;
        } else {
            self.target.1 = port;
        }
        self.choosing = (output && self.choose_target).then_some(false);
    }
}

impl Desktop {
    /// Continue a compact connection: a side with one port needs no menu.
    pub(crate) fn connect_compact(&mut self, mut choice: PortChoice) {
        while let Some(output) = choice.choosing {
            let node = if output { &choice.source.0 } else { &choice.target.0 };
            let ports = self
                .connection
                .client
                .graph()
                .and_then(|g| g.nodes.iter().find(|n| n.node == *node))
                .map(|n| n.ports(output))
                .unwrap_or_default();
            match ports.len() {
                0 => return,
                1 => choice.choose(ports[0].id.clone()),
                _ => {
                    self.graph.port_choice = Some(choice);
                    return;
                }
            }
        }
        self.graph.port_choice = None;
        let (source, target) = (choice.source, choice.target);
        let result = if let Some(edit) = choice.reconnect {
            if self.tab != Some(edit.tab) { return; }
            let (node, port) = if edit.output { source } else { target };
            if edit.wires.iter().all(|wire| {
                if edit.output { wire.from == node && wire.from_port == port }
                else { wire.to == node && wire.to_port == port }
            }) { return; }
            // The server validates duplicates, self-links and stale wires as one batch.
            self.begin_graph_edit();
            self.request(json!({"type":"graph_reconnect","expected_revision":edit.revision,
                "tab":edit.tab,"output":edit.output,"node":node,"port":port,"wires":edit.wires}))
        } else {
            self.begin_graph_edit();
            self.graph_edit("graph.connect", json!({"from":source.0,"from_port":source.1,"to":target.0,"to_port":target.1}))
        };
        self.seal_graph_edit();
        if let Err(error) = result {
            self.messages.record(error.to_string());
        }
    }

    /// Godot's `_choose_port` menu: the compact node's ports by name.
    /// AgentGraphOverlay._choose_port: a PopupChrome menu of the ports.
    pub(crate) fn port_overlay(&self, _win: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let choice = self.graph.port_choice.as_ref()?;
        let output = choice.choosing?;
        let node_id = if output { &choice.source.0 } else { &choice.target.0 };
        let node = self.connection.client.graph()?.nodes.iter().find(|n| n.node == *node_id)?;
        let items = node.ports(output).into_iter().map(|port| {
            let name = if port.name.is_empty() { port.id.clone() } else { port.name.clone() };
            let label = if node.manifest.is_some() { name } else { self.label(&name) };
            Some(context_menu::Item::new(label, port.id.clone()))
        }).collect();
        let list = context_menu::popup(self, "port-menu", choice.at, items, cx, |ui, id, _, _| {
            if let Some(mut choice) = ui.graph.port_choice.take() {
                choice.choose(id);
                ui.connect_compact(choice);
            }
        });
        Some(context_menu::overlay(self, list, |ui| ui.graph.port_choice = None, cx))
    }
}

type Selection = (u64, std::collections::BTreeSet<String>);

/// Right-clicking a reroute outside the selection selects only it (Godot's
/// `open_reroute_menu`); inside it, the whole selection stays.
pub(super) fn menu_selection(current: Option<Selection>, tab: u64, id: &str) -> Selection {
    match current {
        Some((t, ids)) if t == tab && ids.contains(id) => (t, ids),
        _ => (tab, [id.to_owned()].into()),
    }
}

fn remove_label(count: usize) -> &'static str {
    if count > 1 { "Remove reroutes" } else { "Remove reroute" }
}

#[cfg(test)]
mod tests {
    use super::{PortChoice, menu_selection, remove_label};
    use gpui::{point, px};

    #[test]
    fn compact_connections_choose_the_source_port_then_the_target_port() {
        let pair = |n: &str, p: &str| (n.to_owned(), p.to_owned());
        let at = point(px(0.), px(0.));
        let both: std::collections::BTreeSet<String> = ["t1".to_owned(), "t2".to_owned()].into();
        let mut choice = PortChoice::new(pair("t1", "read"), pair("t2", "in"), &both, at);
        assert_eq!(choice.choosing, Some(true));
        choice.choose("send".into());
        assert_eq!((choice.choosing, choice.source.1.as_str()), (Some(false), "send"));
        choice.choose("in".into());
        assert_eq!(choice.choosing, None);
        let target_only: std::collections::BTreeSet<String> = ["t2".to_owned()].into();
        assert_eq!(PortChoice::new(pair("t1", "read"), pair("t2", "in"), &target_only, at).choosing, Some(false));
        assert_eq!(PortChoice::new(pair("t1", "read"), pair("t2", "in"), &Default::default(), at).choosing, None);
    }

    #[test]
    fn reconnect_choices_keep_the_original_batch_and_choose_only_the_moving_end() {
        let edge = super::Edge { from: "a".into(), to: "b".into(), from_port: "old".into(), to_port: "in".into(), ..Default::default() };
        for output in [true, false] {
            let mut choice = PortChoice::reconnect(vec![edge.clone()], output, ("c".into(), "first".into()), true,
                3, 42, point(px(2.), px(4.))).unwrap();
            assert_eq!(choice.choosing, Some(output));
            choice.choose("second".into());
            assert_eq!(choice.choosing, None);
            let (moved, kept) = if output { (&choice.source, &choice.target) } else { (&choice.target, &choice.source) };
            assert_eq!(moved, &("c".into(), "second".into()));
            assert_eq!(kept, &if output { ("b".into(), "in".into()) } else { ("a".into(), "old".into()) });
            let batch = choice.reconnect.unwrap();
            assert_eq!((batch.output, batch.tab, batch.revision, batch.wires.as_slice()), (output, 3, 42, std::slice::from_ref(&edge)));
        }
    }

    #[test]
    fn the_reroute_menu_acts_on_the_selection_that_contains_it() {
        let both = (1, ["reroute:a".to_owned(), "reroute:b".to_owned()].into());
        assert_eq!(menu_selection(Some(both.clone()), 1, "reroute:a"), both);
        assert_eq!(menu_selection(Some(both.clone()), 1, "reroute:c"), (1, ["reroute:c".to_owned()].into()));
        assert_eq!(menu_selection(Some(both), 2, "reroute:a"), (2, ["reroute:a".to_owned()].into()));
        assert_eq!(menu_selection(None, 1, "reroute:a").1.len(), 1);
        assert_eq!((remove_label(1), remove_label(2)), ("Remove reroute", "Remove reroutes"));
    }

    #[test]
    fn compact_five_output_node_exposes_all_ports_and_connects_chosen_output_to_single_input() {
        let outputs: Vec<_> = (0..5)
            .map(|i| {
                serde_json::json!({
                    "id": format!("out{i}"),
                    "name": format!("Output {i}"),
                    "mode": "send",
                    "color": (["#ff0000", "#00ff00", "#0000ff", "#ffff00", "#ff00ff"][i]),
                    "line_style": if i % 2 == 1 { "solid" } else { "dashed" }
                })
            })
            .collect();
        let node = |id: &str| -> graffitty_protocol::graph::Node {
            serde_json::from_value(serde_json::json!({
                "node": id,
                "kind": "custom",
                "manifest": { "inputs": [{ "id": "in" }], "outputs": outputs }
            }))
            .unwrap()
        };
        let t1 = node("t1");
        let t3 = node("t3");
        let t1_outputs: Vec<String> = t1.ports(true).into_iter().map(|p| p.id).collect();
        assert_eq!(t1_outputs, ["out0", "out1", "out2", "out3", "out4"]);
        let t3_inputs: Vec<String> = t3.ports(false).into_iter().map(|p| p.id).collect();
        assert_eq!(t3_inputs, ["in"]);

        let compact: std::collections::BTreeSet<String> = ["t1".to_owned(), "t3".to_owned()].into();
        let mut choice = PortChoice::new(
            ("t1".into(), "out0".into()),
            ("t3".into(), "in".into()),
            &compact,
            point(px(0.), px(0.)),
        );
        assert_eq!(choice.choosing, Some(true));
        choice.choose(t1_outputs[3].clone());
        assert_eq!(choice.source, ("t1".into(), "out3".into()));
        assert_eq!(choice.choosing, Some(false));
        assert_eq!(t3_inputs.len(), 1);
        choice.choose(t3_inputs[0].clone());
        assert_eq!(choice.choosing, None);
        assert_eq!(choice.source, ("t1".into(), "out3".into()));
        assert_eq!(choice.target, ("t3".into(), "in".into()));
    }
}
