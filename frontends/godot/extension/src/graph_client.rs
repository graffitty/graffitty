//! Godot values/signals only. Graph decoding, state and schema live in shared Rust.
use godot::{
    classes::{IRefCounted, RefCounted},
    prelude::*,
};
use graffitty_client_core::graph_state::GraphState;
use graffitty_protocol::graph::Edge;
use graffitty_workspace_core::graph_history;
use graffitty_workspace_core::graph_visual::{Cut, Segment, new_reroute_id};
use graffitty_workspace_core::tiling::{GraphVisual, Reroute};
use serde_json::{Value, json};
use std::rc::Rc;

pub(crate) fn from_variant(value: &Variant) -> Result<Value, String> {
    Ok(match value.get_type() {
        VariantType::NIL => Value::Null,
        VariantType::BOOL => json!(value.to::<bool>()),
        VariantType::INT => json!(value.to::<i64>()),
        VariantType::FLOAT => {
            let n = value.to::<f64>();
            if !n.is_finite() {
                return Err("Expected a finite number".into());
            }
            // Godot JSON parsing represents numbers as floats. Never round
            // fractions or accept an integer outside exact float range.
            if n.fract() == 0. && n.abs() <= 9_007_199_254_740_991. {
                json!(n as i64)
            } else {
                json!(n)
            }
        }
        VariantType::STRING => json!(value.to::<GString>().to_string()),
        VariantType::STRING_NAME => json!(value.to::<StringName>().to_string()),
        VariantType::ARRAY => Value::Array(
            value
                .to::<godot::builtin::AnyArray>()
                .iter_shared()
                .map(|v| from_variant(&v))
                .collect::<Result<_, _>>()?,
        ),
        VariantType::DICTIONARY => {
            let mut object = serde_json::Map::new();
            for (key, value) in value.to::<godot::builtin::AnyDictionary>().iter_shared() {
                // GDScript dot assignment creates StringName keys, including
                // Chromium input fields added after the initial dictionary.
                let key = match key.get_type() {
                    VariantType::STRING => key.to::<GString>().to_string(),
                    VariantType::STRING_NAME => key.to::<StringName>().to_string(),
                    _ => return Err("Expected string dictionary key".into()),
                };
                object.insert(key, from_variant(&value)?);
            }
            Value::Object(object)
        }
        _ => return Err("Expected a JSON-compatible value".into()),
    })
}
pub(crate) fn to_variant(value: &Value) -> Variant {
    match value {
        Value::Null => Variant::nil(),
        Value::Bool(v) => v.to_variant(),
        Value::Number(n) => {
            if let Some(v) = n.as_i64() {
                v.to_variant()
            } else if let Some(v) = n.as_u64() {
                // Server IDs/counters are restricted to signed 64-bit range.
                // An opaque future u64 still stays exact as decimal text.
                v.to_string().to_variant()
            } else {
                n.as_f64().unwrap().to_variant()
            }
        }
        Value::String(s) => s.to_variant(),
        Value::Array(items) => items
            .iter()
            .map(to_variant)
            .collect::<VarArray>()
            .to_variant(),
        Value::Object(object) => {
            let mut d = VarDictionary::new();
            for (key, value) in object {
                d.set(key.as_str(), &to_variant(value));
            }
            d.to_variant()
        }
    }
}
fn reply(result: Result<Value, String>) -> VarDictionary {
    to_variant(&result.unwrap_or_else(|error| json!({"error":error}))).to()
}

/// Cached owner snapshots are shared across messages. Freeze every container,
/// including nested arrays, so presentation code must explicitly copy to edit.
pub(crate) fn to_read_only_variant(value: &Value) -> Variant {
    match value {
        Value::Array(items) => items.iter().map(to_read_only_variant)
            .collect::<VarArray>().into_read_only().to_variant(),
        Value::Object(object) => {
            let mut dictionary = VarDictionary::new();
            for (key, value) in object {
                dictionary.set(key.as_str(), &to_read_only_variant(value));
            }
            dictionary.into_read_only().to_variant()
        }
        _ => to_variant(value),
    }
}
/// Text of a Godot value; nil (an omitted port) is empty.
fn text(value: Option<Variant>) -> String {
    value.filter(|v| !v.is_nil()).map(|v| v.to_string()).unwrap_or_default()
}
fn dictionary(value: Option<Variant>) -> VarDictionary {
    value.and_then(|v| v.try_to::<VarDictionary>().ok()).unwrap_or_default()
}
fn strings(value: Option<Variant>) -> Vec<String> {
    value
        .and_then(|v| v.try_to::<VarArray>().ok())
        .map(|items| items.iter_shared().map(|id| id.to_string()).collect())
        .unwrap_or_default()
}
/// GDScript keeps `graph_visual` reroute positions as Vector2.
fn graph_visual(d: &VarDictionary) -> GraphVisual {
    let mut visual = GraphVisual::default();
    for (key, route) in dictionary(d.get("routes")).iter_shared() {
        visual.routes.insert(key.to_string(), strings(Some(route)));
    }
    for (id, point) in dictionary(d.get("reroutes")).iter_shared() {
        if let Some(p) = dictionary(Some(point)).get("position").and_then(|p| p.try_to::<Vector2>().ok()) {
            visual.reroutes.insert(id.to_string(), Reroute { position: [p.x, p.y] });
        }
    }
    visual
}
fn gd_graph_visual(visual: &GraphVisual) -> VarDictionary {
    let mut routes = VarDictionary::new();
    for (key, route) in &visual.routes {
        routes.set(key.as_str(), &route.iter().map(|id| id.to_variant()).collect::<VarArray>());
    }
    let mut reroutes = VarDictionary::new();
    for (id, reroute) in &visual.reroutes {
        let mut point = VarDictionary::new();
        point.set("position", Vector2::new(reroute.position[0], reroute.position[1]));
        reroutes.set(id.as_str(), &point);
    }
    let mut d = VarDictionary::new();
    d.set("routes", &routes);
    d.set("reroutes", &reroutes);
    d
}
/// AgentGraph's `edges` dictionary: wiring and pause state only.
fn wires(edges: &VarDictionary) -> Vec<Edge> {
    edges
        .iter_shared()
        .map(|(_, edge)| {
            let edge = dictionary(Some(edge));
            Edge {
                from: text(edge.get("from")),
                to: text(edge.get("to")),
                from_port: text(edge.get("from_port")),
                to_port: text(edge.get("to_port")),
                muted: edge.get("muted").and_then(|v| v.try_to::<bool>().ok()).unwrap_or(false),
                ..Default::default()
            }
        })
        .collect()
}
fn segment(d: &VarDictionary) -> Segment {
    Segment {
        from: text(d.get("from")),
        to: text(d.get("to")),
        edges: strings(d.get("edges")),
        muted: d.get("muted").and_then(|v| v.try_to::<bool>().ok()).unwrap_or(false),
    }
}
fn gd_segment(segment: &Segment) -> VarDictionary {
    let mut d = VarDictionary::new();
    d.set("from", segment.from.as_str());
    d.set("to", segment.to.as_str());
    d.set("edges", &segment.edges.iter().map(|key| key.to_variant()).collect::<VarArray>());
    d.set("muted", segment.muted);
    d
}
#[derive(GodotClass)]
#[class(base=RefCounted)]
struct GraphClientCore {
    base: Base<RefCounted>,
    state: GraphState,
}
#[godot_api]
impl IRefCounted for GraphClientCore {
    fn init(base: Base<RefCounted>) -> Self {
        Self {
            base,
            state: GraphState::default(),
        }
    }
}
#[godot_api]
impl GraphClientCore {
    #[func]
    fn receive(&mut self, owner: i64, snapshot: VarDictionary) -> VarDictionary {
        reply((|| {
            let changes = self
                .state
                .receive(owner as u64, from_variant(&snapshot.to_variant())?)?;
            if !changes.changed {
                return Ok(json!({"changes": changes, "view": null, "snapshot": null}));
            }
            Ok(
                json!({"changes":changes,"view":self.state.view(),"snapshot":self.state.snapshots.get(&(owner as u64))}),
            )
        })())
    }
    #[func]
    fn view(&self) -> VarDictionary {
        to_variant(&self.state.view()).to()
    }
    #[func]
    fn preview_connect(&mut self, owner: i64, params: VarDictionary) -> VarDictionary {
        reply((|| {
            let edge = self
                .state
                .preview_connect(owner as u64, &from_variant(&params.to_variant())?)?;
            Ok(json!({"result":edge}))
        })())
    }
    #[func]
    fn rollback(&mut self, owner: i64) -> VarDictionary {
        self.state.rollback(owner as u64);
        self.view()
    }
    #[func]
    fn preview_disconnect(
        &mut self,
        owner: i64,
        source: GString,
        target: GString,
        from_port: GString,
        to_port: GString,
    ) -> VarDictionary {
        self.state.preview_disconnect(
            owner as u64,
            &source.to_string(),
            &target.to_string(),
            &from_port.to_string(),
            &to_port.to_string(),
        );
        self.view()
    }
    #[func]
    fn import_journal(&mut self, owner: i64, snapshot: VarDictionary) -> VarDictionary {
        reply((|| {
            let value = from_variant(&snapshot.to_variant())?;
            let snapshot = if snapshot.is_empty() {
                None
            } else {
                Some(serde_json::from_value(value).map_err(|e| e.to_string())?)
            };
            let changed = self.state.journal.receive(owner as u64, snapshot);
            Ok(json!({"changed":changed,"entries":self.state.journal.entries}))
        })())
    }
    #[func]
    fn journal_snapshot(&self, edge: GString, created_revision: i64) -> VarDictionary {
        to_variant(&serde_json::to_value(self.state.journal.scoped_snapshot(&edge.to_string(), u64::try_from(created_revision).ok())).unwrap())
            .to()
    }
    #[func]
    fn pulse_duration(&self, initial_length: f32) -> f32 {
        graffitty_client_core::graph_flow::pulse_duration(initial_length)
    }

    /// x = trail distance, y = opacity, z = show receipt, w = finished.
    #[func]
    fn pulse_frame(&self, age: f32, duration: f32, length: f32, confirmed: bool) -> Vector4 {
        let frame = graffitty_client_core::graph_flow::pulse_frame(age, duration, length, confirmed);
        Vector4::new(
            frame.distance,
            frame.opacity,
            if frame.receipt { 1. } else { 0. },
            if frame.finished { 1. } else { 0. },
        )
    }

    /// Read only the fields used by the marker. Payloads stay in Godot.
    #[func]
    fn waiting_marker(&self, event: VarDictionary, revision: i64, paused: bool, journal: bool) -> VarDictionary {
        use graffitty_client_core::graph_flow::WaitingKind;
        let mut result = VarDictionary::new();
        let Ok(revision) = u64::try_from(revision) else { return result };
        let event_revision = event.get("edge_revision")
            .and_then(|v| v.try_to::<i64>().ok())
            .and_then(|n| u64::try_from(n).ok());
        let pending = journal.then(|| event.get("pending").and_then(|v| v.try_to::<bool>().ok()) == Some(true));
        let Some(kind) = WaitingKind::classify(
            &text(event.get("event_id")),
            revision,
            event_revision,
            paused,
            &text(event.get("status")),
            &text(dictionary(event.get("progress")).get("status")),
            pending,
        ) else { return result };
        let suffix = match kind {
            WaitingKind::Source => "",
            WaitingKind::Received => ":received",
            WaitingKind::Failed => ":failed",
        };
        result.set("suffix", suffix);
        result.set("received", kind.received());
        result.set("failed", kind == WaitingKind::Failed);
        result
    }
    /// Reroute topology, shared with GPUI through workspace-core. Each edit
    /// returns a new `graph_visual`; GDScript copies it into its own.
    #[func]
    fn visual_segments(&self, visual: VarDictionary, edges: VarDictionary) -> VarArray {
        graph_visual(&visual).segments(&wires(&edges)).iter().map(|s| gd_segment(s).to_variant()).collect()
    }
    /// `{"changed": bool, "visual": ...}` after dropping routes of removed
    /// wires and reroutes no route uses.
    #[func]
    fn visual_prune(&self, visual: VarDictionary, edges: VarDictionary) -> VarDictionary {
        let mut visual = graph_visual(&visual);
        let changed = visual.prune_to(&wires(&edges));
        let mut d = VarDictionary::new();
        d.set("changed", changed);
        d.set("visual", &gd_graph_visual(&visual));
        d
    }
    #[func]
    fn visual_remove_reroute(&self, visual: VarDictionary, id: GString) -> VarDictionary {
        let mut visual = graph_visual(&visual);
        visual.remove_reroute(&id.to_string());
        gd_graph_visual(&visual)
    }
    /// Cuts are `{"segment": {from, to, edges, muted}, "position": Vector2}`.
    /// Returns `{"visual": ..., "inserted": [reroute ids]}`.
    #[func]
    fn visual_insert_reroutes(&self, visual: VarDictionary, edges: VarDictionary, cuts: VarArray) -> VarDictionary {
        let mut visual = graph_visual(&visual);
        let cuts: Vec<Cut> = cuts
            .iter_shared()
            .map(|cut| dictionary(Some(cut)))
            .filter_map(|cut| {
                let position = cut.get("position").and_then(|p| p.try_to::<Vector2>().ok())?;
                Some(Cut { segment: segment(&dictionary(cut.get("segment"))), position: [position.x, position.y] })
            })
            .collect();
        let inserted = visual.insert_reroutes(&wires(&edges), &cuts);
        let mut d = VarDictionary::new();
        d.set("visual", &gd_graph_visual(&visual));
        d.set("inserted", &inserted.iter().map(|id| id.to_variant()).collect::<VarArray>());
        d
    }
    #[func]
    fn new_reroute_id(&self) -> GString {
        GString::from(new_reroute_id().as_str())
    }
    #[func]
    fn validate_manifest(&self, value: Variant) -> VarDictionary {
        reply(
            from_variant(&value)
                .and_then(|value| graffitty_protocol::graph::normalize_manifest(&value))
                .map(|manifest| json!({"manifest":manifest})),
        )
    }
    #[func]
    fn validate_icon(&self, value: Variant) -> VarDictionary {
        reply(
            from_variant(&value)
                .and_then(|value| graffitty_protocol::graph::normalize_icon(&value))
                .map(|icon| json!({"icon":icon})),
        )
    }
    #[func]
    fn wire_pattern(
        &self,
        edge: VarDictionary,
        style: GString,
        preview_mode: GString,
        stop_at: f64,
        now: f64,
    ) -> GString {
        use graffitty_protocol::graph::{LineStyle, PortMode};
        let flag = |key: &str| edge.get(key).and_then(|v| v.try_to::<bool>().ok()) == Some(true);
        let edge = Edge {
            muted: flag("muted"),
            stop_at: Some(stop_at),
            read: flag("read"),
            send: flag("send"),
            turn_completed: flag("turn_completed"),
            ..Default::default()
        };
        // Reuse the protocol's accepted spellings without decoding the full edge.
        fn hint<T: serde::de::DeserializeOwned>(value: GString) -> Option<T> {
            if value.is_empty() { return None; }
            serde_json::from_value(Value::String(value.to_string())).ok()
        }
        let style = hint::<LineStyle>(style);
        let preview = hint::<PortMode>(preview_mode);
        GString::from(match graffitty_client_core::graph_flow::wire_style(&edge, style, preview, now) {
            Some(LineStyle::Solid) => "solid",
            Some(LineStyle::Dashed) => "dashed",
            None => "dotted",
        })
    }

    #[func]
    fn ports(&self, node: VarDictionary, output: bool) -> VarArray {
        let result = from_variant(&node.to_variant()).and_then(|value| {
            serde_json::from_value::<graffitty_protocol::graph::Node>(value)
                .map_err(|e| e.to_string())
        });
        match result {
            Ok(node) => to_variant(&json!(node.ports(output))).to(),
            Err(_) => VarArray::new(),
        }
    }
}

type HistoryEntry = graph_history::Entry<Variant, Variant>;

/// GraphWorkspaceTools snapshot: `{"tab", "edges", "visual", "items", "layout"}`.
/// Pane items and the tile tree stay opaque Godot values compared by `==`.
fn history_snap(d: &VarDictionary) -> Result<graph_history::Snap<Variant, Variant>, String> {
    let tab = d.get("tab").and_then(|v| v.try_to::<i64>().ok()).ok_or("Missing tab")?;
    let edges = dictionary(d.get("edges"))
        .iter_shared()
        .map(|(_, edge)| serde_json::from_value::<Edge>(from_variant(&edge)?).map_err(|e| e.to_string()))
        .collect::<Result<Vec<_>, _>>()?;
    let items = dictionary(d.get("items")).iter_shared().map(|(key, item)| (key.to_string(), item)).collect();
    let layout = d.get("layout").unwrap_or_default();
    Ok(graph_history::Snap::capture(tab as u64, edges, &graph_visual(&dictionary(d.get("visual"))), items, layout))
}

fn edge_variants(edges: &[Edge]) -> VarArray {
    edges.iter().map(|edge| to_variant(&serde_json::to_value(edge).unwrap())).collect()
}

/// Shared graph undo/redo (workspace-core graph_history) for GraphWorkspaceTools.
#[derive(GodotClass)]
#[class(init, base=RefCounted)]
struct GraphHistory {
    steps: graph_history::History<Rc<HistoryEntry>>,
}

#[godot_api]
impl GraphHistory {
    /// Record one edit. False when it changed nothing.
    #[func]
    fn record(&mut self, before: VarDictionary, after: VarDictionary) -> bool {
        match (history_snap(&before), history_snap(&after)) {
            (Ok(before), Ok(after)) => self.steps.record(before, after),
            (Err(error), _) | (_, Err(error)) => {
                godot_warn!("Graph edit not recorded: {error}");
                false
            }
        }
    }
    /// Plan undo (`backwards`) or redo of the next step against `current`.
    /// Returns `{}` without a step, `{"warning"}` on a conflict, otherwise
    /// `{"connect", "disconnect", "items", "base"}` plus optional `"layout"`
    /// and `"visual"`. `base` is the visual the restore replaces.
    #[func]
    fn plan(&self, backwards: bool, current: VarDictionary, nodes: VarDictionary) -> VarDictionary {
        let mut result = VarDictionary::new();
        let Some(entry) = self.steps.next(backwards) else { return result };
        let current = match history_snap(&current) {
            Ok(current) => current,
            Err(error) => {
                result.set("warning", error.as_str());
                return result;
            }
        };
        // AgentGraph keys nodes by id; their dictionaries omit `node`.
        let nodes: Vec<graffitty_protocol::graph::Node> = nodes
            .iter_shared()
            .filter_map(|(id, node)| {
                let mut node: graffitty_protocol::graph::Node =
                    serde_json::from_value(from_variant(&node).ok()?).ok()?;
                node.node = id.to_string();
                Some(node)
            })
            .collect();
        // Godot restores synchronously, so it never resumes a partial restore
        // and never reads the unpruned visual.
        match graph_history::plan(&**entry, backwards, false, &current, &current.visual, &nodes) {
            Err(conflict) => result.set("warning", conflict.message()),
            Ok(plan) => {
                let expected = if backwards { &entry.after } else { &entry.before };
                result.set("connect", &edge_variants(&plan.connect));
                result.set("disconnect", &edge_variants(&plan.disconnect));
                let mut items = VarDictionary::new();
                for (key, item) in &plan.items {
                    items.set(key.as_str(), item);
                }
                result.set("items", &items);
                if let Some(layout) = &plan.layout {
                    result.set("layout", layout);
                }
                if let Some(visual) = &plan.visual {
                    result.set("visual", &gd_graph_visual(visual));
                }
                result.set("base", &gd_graph_visual(&expected.visual));
            }
        }
        result
    }
    /// The step `plan` returned was restored: move it to the other stack.
    #[func]
    fn commit(&mut self, backwards: bool) {
        let Some(entry) = self.steps.next(backwards).cloned() else { return };
        self.steps.commit(backwards, |e| Rc::ptr_eq(e, &entry));
    }
    /// Undo and redo steps available.
    #[func]
    fn depth(&self) -> Vector2i {
        let (undo, redo) = self.steps.depth();
        Vector2i::new(undo as i32, redo as i32)
    }
}
