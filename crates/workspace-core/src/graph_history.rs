//! Graph edit undo/redo shared by GPUI and Godot: one step per edit, covering
//! wires, reroutes and pane geometry of the tab it was made in.
//!
//! The server stays the authority. A restore plan only lists the wire
//! requests and the layout edit to send, and it refuses to overwrite anything
//! changed elsewhere since the step was recorded.
use crate::tiling::{GraphVisual, Node as Tiles, TabLayout, Window};
use graffitty_protocol::graph::{Edge, Node as GraphNode};
use std::collections::{BTreeMap, BTreeSet};

/// Steps kept for undo.
pub const LIMIT: usize = 64;

/// What one step compares and restores. Frontends choose how a pane item
/// (`I`) and the tab's tile tree (`L`) are stored; only equality matters.
#[derive(Clone, Debug, PartialEq)]
pub struct Snap<I, L> {
    pub tab: u64,
    /// Wires without server revisions: recreating a wire assigns new ones.
    pub edges: BTreeMap<String, Edge>,
    /// Routes of live wires only, as both frontends prune the rest.
    pub visual: GraphVisual,
    pub items: BTreeMap<String, I>,
    pub layout: L,
}

/// A tab's routes, kept only for wires that `has_edge`.
pub fn live_visual(visual: &GraphVisual, has_edge: impl Fn(&str) -> bool) -> GraphVisual {
    let mut visual = visual.clone();
    visual.prune(has_edge);
    visual
}

impl<I, L> Snap<I, L> {
    pub fn capture(
        tab: u64,
        edges: impl IntoIterator<Item = Edge>,
        visual: &GraphVisual,
        items: BTreeMap<String, I>,
        layout: L,
    ) -> Self {
        let edges: BTreeMap<String, Edge> = edges
            .into_iter()
            .map(|mut edge| {
                edge.revision = None;
                edge.created_revision = None;
                (edge.key(), edge)
            })
            .collect();
        let visual = live_visual(visual, |key| edges.contains_key(key));
        Self { tab, edges, visual, items, layout }
    }
}

/// GPUI's snapshot: workspace-state windows and tiles.
pub type TabSnap = Snap<Window, Option<Tiles>>;

impl TabSnap {
    pub fn of_tab(tab: u64, edges: &[Edge], layout: &TabLayout) -> Self {
        let items = layout.windows.iter().map(|w| (w.key.clone(), w.clone())).collect();
        Self::capture(tab, edges.iter().cloned(), &layout.graph_visual, items, layout.tiles.clone())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry<I, L> {
    pub before: Snap<I, L>,
    pub after: Snap<I, L>,
}

/// Why a step cannot be restored. Frontends localize [`Conflict::message`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Conflict {
    WrongTab,
    Visual,
    Layout,
    Connection,
    TerminalClosed,
    PortRemoved,
    Pane,
}

impl Conflict {
    pub fn message(self) -> &'static str {
        match self {
            Self::WrongTab => "Switch to the tab where this edit was made to undo it.",
            Self::Visual => "Visual graph changed elsewhere; undo would overwrite it.",
            Self::Layout => "Layout changed elsewhere; undo would overwrite it.",
            Self::Connection => "Connection changed elsewhere; undo would overwrite it.",
            Self::TerminalClosed => "A terminal was closed; this connection cannot be restored.",
            Self::PortRemoved => "A port was removed; this connection cannot be restored.",
            Self::Pane => "Pane changed elsewhere; undo would overwrite it.",
        }
    }
}

/// The requests that restore one side of an entry.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan<I, L> {
    pub connect: Vec<Edge>,
    pub disconnect: Vec<Edge>,
    /// Pane items to write back, by key.
    pub items: Vec<(String, I)>,
    /// The tile tree to write back.
    pub layout: Option<L>,
    pub visual: Option<GraphVisual>,
}

impl<I, L> Plan<I, L> {
    pub fn is_empty(&self) -> bool {
        self.connect.is_empty()
            && self.disconnect.is_empty()
            && self.items.is_empty()
            && self.layout.is_none()
            && self.visual.is_none()
    }
}

impl Plan<Window, Option<Tiles>> {
    /// The tab layout to publish, if it changes.
    pub fn apply(&self, layout: &TabLayout) -> Option<TabLayout> {
        let mut next = layout.clone();
        for (key, item) in &self.items {
            if let Some(window) = next.windows.iter_mut().find(|w| w.key == *key) {
                *window = item.clone();
            }
        }
        if let Some(tiles) = &self.layout {
            next.tiles = tiles.clone();
        }
        if let Some(visual) = &self.visual {
            next.graph_visual = visual.clone();
        }
        (next != *layout).then_some(next)
    }
}

/// Plan undo (`backwards`) or redo of `entry` against the `current` state.
///
/// `resume` retries a restore whose requests partly failed: changes that
/// already match the wanted side are skipped instead of refused. `raw_visual`
/// is the tab's unpruned `graph_visual`; a retry inspects routes of every wire
/// on either side, even one a finished disconnect already removed.
pub fn plan<I: Clone + PartialEq, L: Clone + PartialEq>(
    entry: &Entry<I, L>,
    backwards: bool,
    resume: bool,
    current: &Snap<I, L>,
    raw_visual: &GraphVisual,
    nodes: &[GraphNode],
) -> Result<Plan<I, L>, Conflict> {
    let (wanted, expected) = if backwards {
        (&entry.before, &entry.after)
    } else {
        (&entry.after, &entry.before)
    };
    if wanted.tab != current.tab {
        return Err(Conflict::WrongTab);
    }
    let retry_visual = resume.then(|| {
        live_visual(raw_visual, |key| {
            current.edges.contains_key(key) || expected.edges.contains_key(key) || wanted.edges.contains_key(key)
        })
    });
    let visual = retry_visual.as_ref().unwrap_or(&current.visual);
    if visual != &expected.visual && !(resume && visual == &wanted.visual) {
        return Err(Conflict::Visual);
    }
    if wanted.layout != expected.layout
        && current.layout != expected.layout
        && !(resume && current.layout == wanted.layout)
    {
        return Err(Conflict::Layout);
    }
    let keys: BTreeSet<&String> = wanted.edges.keys().chain(expected.edges.keys()).collect();
    let changed: Vec<&String> = keys
        .into_iter()
        .filter(|key| {
            wanted.edges.get(*key) != expected.edges.get(*key)
                && !(resume && current.edges.get(*key) == wanted.edges.get(*key))
        })
        .collect();
    let node = |id: &str| nodes.iter().find(|n| n.node == id);
    for key in &changed {
        if current.edges.get(*key) != expected.edges.get(*key) {
            return Err(Conflict::Connection);
        }
        if let Some(edge) = wanted.edges.get(*key) {
            let (Some(from), Some(to)) = (node(&edge.from), node(&edge.to)) else {
                return Err(Conflict::TerminalClosed);
            };
            if !from.ports(true).iter().any(|p| p.id == edge.from_port)
                || !to.ports(false).iter().any(|p| p.id == edge.to_port)
            {
                return Err(Conflict::PortRemoved);
            }
        }
    }
    for (key, item) in &wanted.items {
        if expected.items.get(key) == Some(item) || (resume && current.items.get(key) == Some(item)) {
            continue;
        }
        if current.items.get(key).is_none() || current.items.get(key) != expected.items.get(key) {
            return Err(Conflict::Pane);
        }
    }
    let mut connect = Vec::new();
    let mut disconnect = Vec::new();
    for key in changed {
        if let Some(edge) = wanted.edges.get(key) {
            let mut edge = edge.clone();
            // A saved snapshot is complete; an omitted stop time would keep
            // the current one.
            edge.stop_at.get_or_insert(0.);
            connect.push(edge);
        } else if let Some(edge) = current.edges.get(key) {
            disconnect.push(edge.clone());
        }
    }
    Ok(Plan {
        connect,
        disconnect,
        items: wanted
            .items
            .iter()
            .filter(|(key, item)| expected.items.get(*key) != Some(*item))
            .map(|(key, item)| (key.clone(), item.clone()))
            .collect(),
        layout: (wanted.layout != expected.layout).then(|| wanted.layout.clone()),
        visual: (&wanted.visual != visual).then(|| wanted.visual.clone()),
    })
}

/// Undo and redo stacks of entries (`T` may share them, e.g. `Rc<Entry>`).
#[derive(Clone, Debug)]
pub struct History<T> {
    undo: Vec<T>,
    redo: Vec<T>,
}

impl<T> Default for History<T> {
    fn default() -> Self {
        Self { undo: Vec::new(), redo: Vec::new() }
    }
}

impl<T> History<T> {
    /// Record one edit. An edit that changed nothing is not a step. A new
    /// step starts a new branch, so redo is cleared.
    pub fn record<I: PartialEq, L: PartialEq>(&mut self, before: Snap<I, L>, after: Snap<I, L>) -> bool
    where
        T: From<Entry<I, L>>,
    {
        if before == after {
            return false;
        }
        self.undo.push(Entry { before, after }.into());
        if self.undo.len() > LIMIT {
            self.undo.remove(0);
        }
        self.redo.clear();
        true
    }

    /// The entry undo (`backwards`) or redo would restore next.
    pub fn next(&self, backwards: bool) -> Option<&T> {
        if backwards { self.undo.last() } else { self.redo.last() }
    }

    /// A restore of the entry `is` matches finished: move it to the other
    /// stack. If a later edit was recorded meanwhile, the entry only leaves.
    pub fn commit(&mut self, backwards: bool, is: impl Fn(&T) -> bool) {
        let (source, target) = if backwards {
            (&mut self.undo, &mut self.redo)
        } else {
            (&mut self.redo, &mut self.undo)
        };
        if let Some(i) = source.iter().position(is) {
            let entry = source.remove(i);
            if i == source.len() {
                target.push(entry);
            }
        }
    }

    pub fn depth(&self) -> (usize, usize) {
        (self.undo.len(), self.redo.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tiling::Reroute;

    type History = super::History<Entry<Window, Option<Tiles>>>;

    fn edge(from: &str, to: &str) -> Edge {
        Edge {
            from: from.into(),
            to: to.into(),
            from_port: "send".into(),
            to_port: "in".into(),
            send: true,
            revision: Some(3),
            created_revision: Some(2),
            ..Default::default()
        }
    }
    fn bare(e: Edge) -> Edge {
        Edge { revision: None, created_revision: None, ..e }
    }
    fn node(id: &str) -> GraphNode {
        serde_json::from_value(serde_json::json!({"node": id, "provider": "claude"})).unwrap()
    }
    fn nodes() -> [GraphNode; 2] {
        [node("t1"), node("t2")]
    }
    fn layout() -> TabLayout {
        TabLayout {
            windows: vec![Window::new("t1", [0., 0., 100., 100.]), Window::new("t2", [200., 0., 100., 100.])],
            ..Default::default()
        }
    }
    fn snap(tab: u64, edges: &[Edge], layout: &TabLayout) -> TabSnap {
        TabSnap::of_tab(tab, edges, layout)
    }
    fn routed(layout: &TabLayout, edges: &[Edge], position: [f32; 2]) -> TabLayout {
        let mut routed = layout.clone();
        for (index, edge) in edges.iter().enumerate() {
            let id = format!("reroute:{index}");
            routed.graph_visual.routes.insert(edge.key(), vec![id.clone()]);
            routed.graph_visual.reroutes.insert(id, Reroute { position });
        }
        routed
    }

    #[test]
    fn undo_restores_a_cut_wire_and_redo_cuts_it_again() {
        let layout = layout();
        let (before, after) = (snap(1, &[edge("t1", "t2")], &layout), snap(1, &[], &layout));
        let mut history = History::default();
        assert!(history.record(before.clone(), after.clone()));
        assert!(!history.record(after.clone(), after.clone()), "an edit that changed nothing");
        let entry = history.next(true).unwrap().clone();
        let undo = plan(&entry, true, false, &after, &layout.graph_visual, &nodes()).unwrap();
        assert_eq!(undo.connect, vec![Edge { stop_at: Some(0.), ..bare(edge("t1", "t2")) }]);
        assert!(undo.disconnect.is_empty() && undo.apply(&layout).is_none());
        history.commit(true, |e| *e == entry);
        assert_eq!(history.depth(), (0, 1));
        let redo = plan(history.next(false).unwrap(), false, false, &before, &layout.graph_visual, &nodes()).unwrap();
        assert_eq!(redo.disconnect, vec![bare(edge("t1", "t2"))]);
        assert!(redo.connect.is_empty() && redo.apply(&layout).is_none());
        history.commit(false, |e| *e == entry);
        assert_eq!(history.depth(), (1, 0));
    }

    #[test]
    fn undo_restores_reroutes_and_pane_geometry_in_one_layout_edit() {
        let before_layout = layout();
        let wires = [edge("t1", "t2")];
        let mut after_layout = routed(&before_layout, &wires, [150., 50.]);
        after_layout.windows[0].rect = [0., 0., 150., 120.];
        let entry = Entry { before: snap(1, &wires, &before_layout), after: snap(1, &wires, &after_layout) };
        let undo = plan(&entry, true, false, &entry.after, &after_layout.graph_visual, &nodes()).unwrap();
        assert!(undo.connect.is_empty() && undo.disconnect.is_empty());
        assert_eq!(undo.apply(&after_layout), Some(before_layout));
    }

    #[test]
    fn divergence_elsewhere_refuses_to_overwrite_it() {
        let layout = layout();
        let entry = Entry { before: snap(1, &[], &layout), after: snap(1, &[edge("t1", "t2")], &layout) };
        let raw = &layout.graph_visual;
        let undo = |current: &TabSnap, raw: &GraphVisual| plan(&entry, true, false, current, raw, &nodes());
        assert_eq!(undo(&snap(2, &[], &layout), raw), Err(Conflict::WrongTab));
        let muted = Edge { muted: true, ..edge("t1", "t2") };
        assert_eq!(undo(&snap(1, &[muted], &layout), raw), Err(Conflict::Connection));
        let rerouted = routed(&layout, &[edge("t1", "t2")], [1., 2.]);
        assert_eq!(undo(&snap(1, &[edge("t1", "t2")], &rerouted), &rerouted.graph_visual), Err(Conflict::Visual));
        let mut resized = layout.clone();
        resized.windows[0].rect = [0., 0., 10., 10.];
        let moved = Entry { before: snap(1, &[], &resized), after: snap(1, &[], &layout) };
        let mut again = layout.clone();
        again.windows[0].rect = [5., 5., 10., 10.];
        assert_eq!(plan(&moved, true, false, &snap(1, &[], &again), raw, &nodes()), Err(Conflict::Pane));
        let tiled = Entry {
            before: snap(1, &[], &layout),
            after: snap(1, &[], &TabLayout { tiles: Some(Tiles::leaf("t1")), ..layout.clone() }),
        };
        let retiled = TabLayout { tiles: Some(Tiles::leaf("t2")), ..layout.clone() };
        assert_eq!(plan(&tiled, true, false, &snap(1, &[], &retiled), raw, &nodes()), Err(Conflict::Layout));
        // Redo cannot reconnect a closed terminal or a removed port.
        assert_eq!(plan(&entry, false, false, &entry.before, raw, &[node("t1")]), Err(Conflict::TerminalClosed));
        let custom: GraphNode = serde_json::from_value(serde_json::json!({"node": "t2", "provider": "shell"})).unwrap();
        assert_eq!(plan(&entry, false, false, &entry.before, raw, &[node("t1"), custom]), Err(Conflict::PortRemoved));
    }

    #[test]
    fn a_retry_restores_only_what_a_partial_restore_missed() {
        let bare_layout = layout();
        let edges = [edge("t1", "t2"), edge("t2", "t1")];
        let routed_layout = routed(&bare_layout, &edges, [30., 40.]);
        let entry = Entry { before: snap(1, &[], &bare_layout), after: snap(1, &edges, &routed_layout) };
        // Undo: both disconnects succeeded but the layout edit was rejected.
        let disconnected = snap(1, &[], &routed_layout);
        assert_eq!(plan(&entry, true, false, &disconnected, &routed_layout.graph_visual, &nodes()), Err(Conflict::Visual));
        let retry = plan(&entry, true, true, &disconnected, &routed_layout.graph_visual, &nodes()).unwrap();
        assert!(retry.connect.is_empty() && retry.disconnect.is_empty());
        assert_eq!(retry.apply(&routed_layout), Some(bare_layout));
        // Redo wrote both routes but reconnected only the first wire.
        let partial = snap(1, &edges[..1], &routed_layout);
        let retry = plan(&entry, false, true, &partial, &routed_layout.graph_visual, &nodes()).unwrap();
        assert_eq!(retry.connect.iter().map(Edge::key).collect::<Vec<_>>(), vec![edges[1].key()]);
        assert!(retry.disconnect.is_empty() && retry.apply(&routed_layout).is_none());
        // A route moved elsewhere in the meantime is still refused.
        let mut other = routed_layout.clone();
        other.graph_visual.reroutes.get_mut("reroute:1").unwrap().position = [80., 90.];
        assert_eq!(plan(&entry, false, true, &snap(1, &edges[..1], &other), &other.graph_visual, &nodes()), Err(Conflict::Visual));
    }

    #[test]
    fn history_keeps_sixty_four_steps_and_a_new_edit_clears_redo() {
        let layout = layout();
        let mut history = History::default();
        for i in 0..70 {
            let mut changed = layout.clone();
            changed.windows[0].rect = [i as f32, 0., 100., 100.];
            history.record(snap(1, &[], &layout), snap(1, &[], &changed));
        }
        assert_eq!(history.depth(), (LIMIT, 0));
        let top = history.next(true).unwrap().clone();
        history.commit(true, |e| *e == top);
        assert_eq!(history.depth(), (LIMIT - 1, 1));
        history.record(snap(1, &[], &layout), snap(1, &[edge("t1", "t2")], &layout));
        assert_eq!(history.depth(), (LIMIT, 0));
    }

    #[test]
    fn a_restore_finishing_after_a_new_edit_does_not_cross_branches() {
        let layout = layout();
        let mut history = History::default();
        history.record(snap(1, &[], &layout), snap(1, &[edge("t1", "t2")], &layout));
        let first = history.next(true).unwrap().clone();
        // The user edits again while the undo's requests are in flight.
        history.record(snap(1, &[edge("t1", "t2")], &layout), snap(1, &[], &layout));
        history.commit(true, |e| *e == first);
        assert_eq!(history.depth(), (1, 0), "the stale step leaves without entering redo");
    }
}
