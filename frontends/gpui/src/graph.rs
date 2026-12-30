//! Connect the ports advertised by the server. Its snapshot remains authoritative.
use crate::elastic::Elastic;
use super::*;
pub(crate) mod diagram;
mod stroke;

#[cfg(all(wgpu_renderer, not(any(target_os = "android", target_os = "ios"))))]
pub(crate) use stroke::sweep_targets;
// Compact bundle ribbons on the GPU: retained geometry and the wgpu pass,
// painted by `diagram::ribbon_layer`. Other renderers paint them on the CPU,
// and draw no mesh.
#[cfg_attr(not(wgpu_renderer), allow(dead_code))]
mod ribbon_mesh;
#[cfg(wgpu_renderer)]
mod ribbon_pass;

#[cfg(any(target_os = "android", target_os = "ios"))]
pub(crate) fn clear_wgpu_targets() {
    ribbon_pass::clear_targets();
}

#[cfg(target_os = "android")]
pub(crate) fn clear_wgpu_cache() {
    ribbon_pass::clear_cache();
}
pub(crate) const STROKE_GROUP: &str = "graph-strokes";
mod history;
mod queue_window;
mod topology;
mod undo;
mod wire_menu;
mod visual_edit;
pub(crate) use diagram::Drag;

#[derive(Default)]
pub struct Editor {
    pub open: bool,
    pub(crate) resize_regions: Vec<[f32; 4]>,
    pub(crate) hit: Rc<std::cell::Cell<Option<gpui::HitboxId>>>,
    pub(crate) input_tab: Option<u64>,
    inspector: bool,
    pub(super) wire_press: Option<(String, Point<Pixels>)>,
    pub(super) wire_menu: Option<(String, Point<Pixels>)>,
    /// The reroute menu's position; it acts on the selected reroutes.
    pub(super) reroute_menu: Option<Point<Pixels>>,
    /// A drop on a compact node waits for its port menu.
    pub(super) port_choice: Option<wire_menu::PortChoice>,
    history: history::History,
    pub(super) undo: undo::History,
    auto_routes: std::cell::RefCell<std::collections::BTreeMap<String, diagram::CachedRoute>>,
    /// Return-wire lane plans per tab, kept across frames.
    return_lanes: std::cell::RefCell<std::collections::BTreeMap<u64, graffitty_scene_core::return_lanes::ReturnLanePlan>>,
    /// Queue-indicator plans per tab, kept while its wire routes are unchanged.
    /// Compact nodes per tab on the last presented frame, so a zoom that
    /// jitters at a node's fit threshold does not flip it every frame.
    compact_nodes: std::cell::RefCell<std::collections::BTreeMap<u64, std::collections::BTreeSet<String>>>,
    marker_plans: std::cell::RefCell<std::collections::BTreeMap<u64, diagram::MarkerPlans>>,
    diagram_origin: Rc<std::cell::Cell<Point<Pixels>>>,
    pub(crate) drag: Option<Drag>,
    /// Selected reroutes and graph-node panes, with their tab.
    pub(crate) selected_reroutes: Option<(u64, std::collections::BTreeSet<String>)>,
    /// A right-drag across wires: cut, pause or insert reroutes.
    pub(crate) cut: Option<diagram::CutGesture>,
    pub source: Option<(String, String)>,
    /// The wire under the pointer and when it got there; its hint shows
    /// after 0.5 s.
    hovered: Option<(String, Point<Pixels>, std::time::Instant)>,
    /// Request IDs of in-flight optimistic graph edits so an RPC rejection
    /// rolls back the local preview (AgentGraph._remote_edit).
    pub(crate) pending_edits: Vec<u64>,
    pub(crate) visual_edits: BTreeMap<u64, visual_edit::VisualEdit>,
    pub(crate) live: Live,
    /// Routes of the panes a drag shows away from this window.
    carried: Option<Box<Editor>>,
}

type PulseRoutes = BTreeMap<(String, u64), (u64, Vec<[f32; 2]>)>;

/// Graph state that outlives the editor: messages keep animating on the
/// wires while the editor is closed.
#[derive(Default)]
pub(crate) struct Live {
    pub(crate) flow: graffitty_client_core::graph_flow::Flow,
    #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
    pub(crate) bench_receipt: Option<graffitty_client_core::graph_flow::Waiting>,
    clock: Option<std::time::Instant>,
    /// The latest raw snapshot, for hints the shared inspector formats.
    pub(crate) raw: Value,
    /// Last painted path of each wire in workspace coordinates: a message
    /// cancelled by a disconnect still shows its failure on that path.
    routes: Rc<std::cell::RefCell<PulseRoutes>>,
}

impl Editor {
    /// Keep return-lane plans, marker plans and compact history only for tabs `keep` accepts. Call on topology
    /// updates, never per frame: a plan is rebuilt on a tab's next draw.
    pub(crate) fn retain_lane_tabs(&self, mut keep: impl FnMut(u64) -> bool) {
        self.return_lanes.borrow_mut().retain(|tab, _| keep(*tab));
        self.marker_plans.borrow_mut().retain(|tab, _| keep(*tab));
        self.compact_nodes.borrow_mut().retain(|tab, _| keep(*tab));
    }

    /// Close the editor; message animation continues.
    pub(crate) fn close(&mut self) {
        let live = std::mem::take(&mut self.live);
        let undo = std::mem::take(&mut self.undo);
        let pending_edits = std::mem::take(&mut self.pending_edits);
        let visual_edits = std::mem::take(&mut self.visual_edits);
        *self = Self { live, undo, pending_edits, visual_edits, ..Default::default() };
    }
}

/// `graph.connect` parameters that set every field of `edge`: an omitted
/// stop time would keep the current one, and revisions are the server's.
pub(crate) fn connect_params(edge: &graffitty_protocol::graph::Edge) -> Value {
    let mut params = serde_json::to_value(edge).expect("graph edge serializes");
    if let Some(map) = params.as_object_mut() {
        map.remove("revision");
        map.remove("created_revision");
    }
    params["stop_at"] = json!(edge.stop_at.unwrap_or_default());
    params
}

impl Desktop {
    pub fn graph_port(&mut self, node: &str, port: &str, output: bool) -> Result<()> {
        if output {
            self.graph.source = Some((node.to_owned(), port.to_owned()));
        } else if let Some((from, from_port)) = &self.graph.source {
            if from == node {
                return Ok(());
            }
            let params = json!({
                "from":from, "from_port":from_port, "to":node, "to_port":port
            });
            self.begin_graph_edit();
            let result = self.graph_edit("graph.connect", params);
            self.seal_graph_edit();
            result?;
            self.graph.source = None;
        }
        Ok(())
    }

    pub fn graph_edit(&mut self, method: &str, edge: Value) -> Result<()> {
        let id = edge["from"]
            .as_str()
            .and_then(pane_id::parse)
            .ok_or_else(|| anyhow::anyhow!("Graph server is not connected"))?;
        match method {
            "graph.connect" => {
                if let Err(reason) = self.connection.client.preview_connect(&edge) {
                    self.messages.warn(self.label(&reason));
                    return Ok(());
                }
            }
            "graph.disconnect" => {
                self.connection.client.preview_disconnect(
                    edge["from"].as_str().unwrap_or_default(),
                    edge["to"].as_str().unwrap_or_default(),
                    edge["from_port"].as_str().unwrap_or_default(),
                    edge["to_port"].as_str().unwrap_or_default(),
                );
            }
            _ => {}
        }
        match self
            .connection
            .client
            .request_async(json!({"type":"rpc","session":id,"method":method,"params":edge}))
        {
            Ok(ticket) => {
                self.requests.push((ticket, None));
                self.graph.pending_edits.push(ticket);
                Ok(())
            }
            Err(error) => {
                self.connection.client.rollback_graph();
                Err(error)
            }
        }
    }

    pub fn toggle_edge_mute(&mut self, edge: &graffitty_protocol::graph::Edge) -> Result<()> {
        self.graph_edit(
            "graph.connect",
            json!({
                "from":edge.from, "to":edge.to, "from_port":edge.from_port,
                "to_port":edge.to_port, "muted":!edge.muted, "contains":edge.contains,
                "outcome":edge.outcome, "stop_at":edge.stop_at.unwrap_or_default()
            }),
        )
    }

    pub(crate) fn observe_graph(&mut self, graph: &Value) {
        let now = std::time::UNIX_EPOCH.elapsed().unwrap_or_default().as_secs_f64();
        self.graph.live.flow.update(graph, 0., now);
        // Topology replaces the queue even between benchmark draws. Keep the
        // private trial's synthetic receipt present through those updates.
        #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
        if let Some(receipt) = &self.graph.live.bench_receipt
            && self.graph.live.flow.waiting.is_empty()
        {
            self.graph.live.flow.waiting.push(receipt.clone());
        }
        self.graph.live.raw = graph.clone();
        self.attention.graph_revision += 1;
    }

    #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
    pub(crate) fn stage_graph_tick(&mut self, elapsed: std::time::Duration) {
        self.graph.live.clock = std::time::Instant::now().checked_sub(elapsed);
    }

    /// Advance message animation by the time since the last frame, and keep
    /// frames coming while anything moves or blinks.
    pub(crate) fn tick_graph_flow(&mut self, win: &mut Window) {
        let live = &mut self.graph.live;
        if !live.flow.active() {
            live.clock = None;
            return;
        }
        let now = std::time::Instant::now();
        let dt = live.clock.map_or(0., |t| (now - t).as_secs_f32().min(0.1));
        live.clock = Some(now);
        live.flow.advance(dt);
        live.flow.pulses.retain(|pulse| pulse.keep_after_paint());
        win.request_animation_frame();
    }

    pub fn label(&self, source: &str) -> String {
        let locale = graffitty_client_core::localization::effective(
            None,
            self.settings.settings.language.as_deref().unwrap_or("auto"),
        );
        graffitty_client_core::localization::text(locale, source).into_owned()
    }

    pub fn graph_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let overlay = div().absolute().inset_0();
        let controls = div()
            .absolute()
            .right(px(10.))
            .top(px(8.))
            .flex()
            .gap(px(8.))
            .bg(rgb(0x20242c))
            .px(px(8.))
            .occlude()
            .child(
                div()
                    .id("inspect-graph")
                    .cursor_pointer()
                    .child(self.label("Graph"))
                    .on_click(cx.listener(|ui, _, _, cx| {
                        ui.graph.inspector = !ui.graph.inspector;
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id("close-graph")
                    .cursor_pointer()
                    .child(self.label("Close"))
                    .on_click(cx.listener(|ui, _, _, cx| {
                        ui.graph.close();
                        cx.notify();
                    })),
            );
        let Some(graph) = self.connection.client.graph() else {
            return overlay.child(controls);
        };
        let Some(layout) = self.tab.and_then(|tab| self.state.layout.tabs.get(&tab)) else {
            return overlay.child(controls);
        };
        if !self.graph.inspector {
            return overlay.child(controls);
        }
        let mut panel = div()
            .id("graph-editor")
            .absolute()
            .right(px(8.))
            .top(px(40.))
            .bottom(px(8.))
            .w(px(320.))
            .occlude()
            .bg(rgb(0x20242c))
            .p(px(8.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .overflow_y_scroll()
            .elastic_y(&self.lists.get("graph-editor", false));
        let in_tab = |node: &str| layout.windows.iter().any(|window| window.key == node);
        for node in graph.nodes.iter().filter(|node| in_tab(&node.node)) {
            let mut row = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .bg(rgb(0x303640))
                .p(px(8.))
                .rounded_md()
                .child(node.node.clone());
            for output in [false, true] {
                for port in node.ports(output) {
                    let node_id = node.node.clone();
                    let port_id = port.id.clone();
                    let selected = self
                        .graph
                        .source
                        .as_ref()
                        .is_some_and(|(n, p)| n == &node_id && p == &port_id);
                    let enabled = output
                        || self
                            .graph
                            .source
                            .as_ref()
                            .is_some_and(|(n, _)| n != &node_id);
                    let label = if port.name.is_empty() {
                        port.id
                    } else if node.manifest.is_some() {
                        port.name
                    } else {
                        self.label(&port.name)
                    };
                    row = row.child(
                        div()
                            .id(SharedString::from(format!(
                                "graph-{node_id}-{output}-{port_id}"
                            )))
                            .px(px(8.))
                            .py(px(4.))
                            .rounded_md()
                            .bg(rgb(if selected { 0x536479 } else { 0x232830 }))
                            .when(!enabled, |d| d.opacity(0.55))
                            .child(if output {
                                format!("{label} →")
                            } else {
                                format!("→ {label}")
                            })
                            .when(enabled, |d| {
                                d.cursor_pointer()
                                    .on_click(cx.listener(move |ui, _, _, cx| {
                                        let result = ui.graph_port(&node_id, &port_id, output);
                                        ui.result(result, cx);
                                        cx.notify();
                                    }))
                            }),
                    );
                }
            }
            panel = panel.child(row);
        }
        let now = std::time::UNIX_EPOCH.elapsed().unwrap_or_default().as_secs_f64();
        for edge in graph
            .edges
            .iter()
            .filter(|edge| in_tab(&edge.from) && in_tab(&edge.to))
        {
            let remove = edge.clone();
            let port = graph
                .nodes
                .iter()
                .find(|n| n.node == edge.from)
                .and_then(|n| n.ports(true).into_iter().find(|p| p.id == edge.from_port));
            let (color, count, length) = diagram::panel_wire_sample(edge, port.as_ref(), now);
            let sample = div().flex().items_center().gap(px(3.)).children(
                (0..count).map(|_| div().w(px(length)).h(px(2.)).rounded_full().bg(color)),
            );
            let edit = edge.clone();
            panel = panel.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(format!("{}.{}", edge.from, edge.from_port))
                    .child(sample)
                    .child(format!("{}.{}", edge.to, edge.to_port))
                    .child(
                        div()
                            .id(SharedString::from(format!("mute-{}", edge.key())))
                            .cursor_pointer()
                            .child(self.label(if edge.muted {
                                "Unmute Link"
                            } else {
                                "Mute Link"
                            }))
                            .on_click(cx.listener(move |ui, _, _, cx| {
                                let result = ui.graph_step(cx, |ui| ui.toggle_edge_mute(&edit));
                                ui.result(result, cx);
                            })),
                    )
                    .child(
                        div()
                            .id(SharedString::from(edge.key()))
                            .cursor_pointer()
                            .px(px(8.))
                            .child(self.label("Disconnect"))
                            .on_click(cx.listener(move |ui, _, _, cx| {
                                let result = ui.graph_step(cx, |ui| ui.remove_wire(&remove));
                                ui.result(result, cx);
                            })),
                    ),
            );
        }
        overlay.child(panel).child(controls)
    }
}

#[cfg(test)]
mod lane_cache_tests {
    use super::Editor;

    #[test]
    fn closed_tabs_drop_their_return_lane_plans() {
        let editor = Editor::default();
        for tab in [1, 2, 3] {
            editor.return_lanes.borrow_mut().entry(tab).or_default();
        }
        editor.retain_lane_tabs(|tab| tab != 2);
        assert_eq!(editor.return_lanes.borrow().keys().copied().collect::<Vec<_>>(), [1, 3]);
        editor.retain_lane_tabs(|_| false);
        assert!(editor.return_lanes.borrow().is_empty(), "a replaced workspace keeps no plans");
    }
}
