//! Pending local layout edits as per-field operations, replayed on the
//! owner's current layout with three-way conflict detection.
//!
//! Result: a client's gesture survives the owner's unrelated changes, and a
//! gesture that would overwrite a newer change by someone else is dropped and
//! reported instead of silently reverting it.
//!
//! - [`diff`] records each change between the layout the user saw and the
//!   one they made, as `(field, base, value)`: what the user saw and what they
//!   chose. Fields come from the serialized [`TabLayout`] and [`Window`], so a
//!   field added to those types is diffed without changes here.
//! - [`replay`] applies operations in order to the owner's current layout. An
//!   operation applies when the field still holds its base, already holds
//!   its value, or holds a value this client already sent for it (the owner
//!   applied an in-flight edit before its acknowledgement arrived). Otherwise
//!   someone else changed that field, even to a value this client only
//!   queued: the operation is dropped and reported. Operations on panes the
//!   owner closed are dropped and reported too.
//! - Focus is presence, not shared geometry: the latest input wins, as for
//!   the Main View area.
//! - [`coalesce`] keeps one operation per field: the latest value, with the
//!   base of the earliest, so a long run of commits replays one step.
//! - Every applied operation must leave a layout the owner accepts
//!   ([`TabLayout::validate`]); one that would not (a route through a reroute
//!   the owner deleted) is dropped and reported alone. Graph counts are
//!   checked once at the end: past a limit, this client's newest operations
//!   are dropped, each reported. Replay never fails as a whole on this
//!   client's account.
//! - Every operation is either carried out ([`Replay::applied`]) or
//!   reported, never both.
//!
//! [`Window`]: crate::tiling::Window
use crate::tiling::TabLayout;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};

/// Fields with their own structure; every other top-level field is one value.
const WINDOWS: &str = "windows";
const GRAPH: &str = "graph_visual";
/// Presence fields: the latest input wins, without a conflict check.
const PRESENCE: [&str; 1] = ["focused"];

/// One pending change. `base` is what the user saw (`null`: absent); `value`
/// is what they chose (`null`: remove the graph entry).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LayoutOp {
    Tab { field: String, base: Value, value: Value },
    Window { pane: String, field: String, base: Value, value: Value },
    Graph { map: String, key: String, base: Value, value: Value },
    /// Stacking order of the panes the user saw.
    Order { base: Vec<String>, value: Vec<String> },
}

impl LayoutOp {
    /// Keep this operation's base and take `later`'s value (same target).
    fn set_value(&mut self, later: &LayoutOp) {
        match (self, later) {
            (LayoutOp::Tab { value, .. }, LayoutOp::Tab { value: next, .. })
            | (LayoutOp::Window { value, .. }, LayoutOp::Window { value: next, .. })
            | (LayoutOp::Graph { value, .. }, LayoutOp::Graph { value: next, .. }) => *value = next.clone(),
            (LayoutOp::Order { value, .. }, LayoutOp::Order { value: next, .. }) => *value = next.clone(),
            _ => {}
        }
    }

    /// What the operation changes, for reports and chain bookkeeping.
    pub fn target(&self) -> String {
        match self {
            LayoutOp::Tab { field, .. } => field.clone(),
            LayoutOp::Window { pane, field, .. } => format!("{pane} {field}"),
            LayoutOp::Graph { map, key, .. } => format!("{map} {key}"),
            LayoutOp::Order { .. } => "window order".into(),
        }
    }
}

/// The outcome of [`replay`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Replay {
    pub layout: TabLayout,
    /// Whether `layout` differs from the owner's.
    pub changed: bool,
    /// Operations dropped because someone else changed their field, or
    /// because applying them would leave an invalid layout.
    pub conflicts: Vec<String>,
    /// The operations `layout` carries out (one per target): what this
    /// client sends when it sends `layout`. Pass them as `sent` while the
    /// request is in flight.
    pub applied: Vec<LayoutOp>,
}

/// The operations that turn `seen` into `after`.
pub fn diff(seen: &TabLayout, after: &TabLayout) -> Result<Vec<LayoutOp>> {
    let seen = object(seen)?;
    let after = object(after)?;
    let mut ops = vec![];
    for (field, value) in &after {
        if field == WINDOWS || field == GRAPH { continue; }
        let base = seen.get(field).cloned().unwrap_or(Value::Null);
        if !same(&base, value) {
            ops.push(LayoutOp::Tab { field: field.clone(), base, value: value.clone() });
        }
    }
    let seen_windows = windows(&seen);
    for window in after.get(WINDOWS).and_then(Value::as_array).into_iter().flatten() {
        let Some(pane) = window.get("key").and_then(Value::as_str) else { continue };
        let before = seen_windows.get(pane);
        for (field, value) in window.as_object().into_iter().flatten() {
            if field == "key" { continue; }
            let base = before.and_then(|w| w.get(field)).cloned().unwrap_or(Value::Null);
            if !same(&base, value) {
                ops.push(LayoutOp::Window { pane: pane.into(), field: field.clone(), base, value: value.clone() });
            }
        }
    }
    let seen_order = order(&seen);
    let after_order: Vec<_> = order(&after).into_iter().filter(|key| seen_order.contains(key)).collect();
    let shared: Vec<_> = seen_order.iter().filter(|key| after_order.contains(key)).cloned().collect();
    if shared != after_order {
        ops.push(LayoutOp::Order { base: shared, value: after_order });
    }
    // Reroutes are defined before routes use them and removed after.
    let empty = Map::new();
    let seen_graph = seen.get(GRAPH).and_then(Value::as_object).unwrap_or(&empty);
    let after_graph = after.get(GRAPH).and_then(Value::as_object).unwrap_or(&empty);
    let maps: BTreeSet<&String> = seen_graph.keys().chain(after_graph.keys()).collect();
    let mut graph = vec![];
    for map in maps {
        let before = seen_graph.get(map).and_then(Value::as_object).unwrap_or(&empty);
        let now = after_graph.get(map).and_then(Value::as_object).unwrap_or(&empty);
        for key in before.keys().chain(now.keys()).collect::<BTreeSet<_>>() {
            let base = before.get(key).cloned().unwrap_or(Value::Null);
            let value = now.get(key).cloned().unwrap_or(Value::Null);
            if same(&base, &value) { continue; }
            let rank = match (map.as_str(), value.is_null()) { ("routes", _) => 1, (_, false) => 0, (_, true) => 2 };
            graph.push((rank, LayoutOp::Graph { map: map.clone(), key: key.clone(), base, value }));
        }
    }
    graph.sort_by_key(|(rank, _)| *rank);
    ops.extend(graph.into_iter().map(|(_, op)| op));
    Ok(ops)
}

/// `ops` with one operation per target, at the earliest position. A change
/// that continues this client's own (its base is the earlier value) keeps the
/// earliest base and takes the latest value. One made from something else
/// (the earlier change lost to another client's) replaces it.
pub fn coalesce(ops: &[LayoutOp]) -> Vec<LayoutOp> {
    let mut result: Vec<LayoutOp> = vec![];
    for op in ops {
        match result.iter_mut().find(|kept| kept.target() == op.target()) {
            Some(kept) if same(&op_value(kept), &op_base(op)) => kept.set_value(op),
            Some(kept) => *kept = op.clone(),
            None => result.push(op.clone()),
        }
    }
    result
}

/// This client's operations applied in order to the owner's `current`
/// layout (see the module documentation for the rule). `sent` is the
/// [`Replay::applied`] of the request in flight: the values the owner was
/// actually sent. `queued` were not sent.
///
/// A layout the owner would refuse as a whole (over a limit, such as the
/// route count, once both sides' additions meet) loses this client's newest
/// applied operations one at a time, each reported, until it validates.
pub fn replay(current: &TabLayout, sent: &[LayoutOp], queued: &[LayoutOp]) -> Result<Replay> {
    let ops = coalesce(&[sent, queued].concat());
    let sent = coalesce(sent);
    let mut dropped: BTreeSet<usize> = BTreeSet::new();
    let mut refused = vec![];
    loop {
        let (layout, mut conflicts, applied) = replay_once(current, &ops, &sent, &dropped)?;
        match layout.validate() {
            Ok(()) => {
                conflicts.extend(refused);
                let changed = layout != *current;
                let applied = applied.into_iter().map(|index| ops[index].clone()).collect();
                return Ok(Replay { layout, changed, conflicts, applied });
            }
            Err(error) => {
                // The owner's own layout is the floor: with nothing of this
                // client's left, its error is not this client's to resolve.
                let Some(newest) = applied.last().copied() else { return Err(error.context("Replayed layout")) };
                refused.push(format!("{} no longer fits the current layout ({error:#}); not applied", ops[newest].target()));
                dropped.insert(newest);
            }
        }
    }
}

/// A finished gesture, made on `seen` and ending in `after`, carried onto the
/// owner's `current` layout. Unrelated changes made meanwhile (focus, another
/// pane's move) stay. `None` when any field the gesture changes was changed
/// elsewhere too, or a pane it moves was closed: the gesture is then dropped
/// whole rather than half applied.
pub fn rebase(seen: &TabLayout, after: &TabLayout, current: &TabLayout) -> Result<Option<TabLayout>> {
    let result = replay(current, &[], &diff(seen, after)?)?;
    Ok(result.conflicts.is_empty().then_some(result.layout))
}

/// One pass of [`replay`] without the `dropped` operations: the layout,
/// the conflicts, and the indices (in order) of the operations it carries
/// out. An operation is either carried out or reported, never both.
fn replay_once(current: &TabLayout, ops: &[LayoutOp], sent: &[LayoutOp], dropped: &BTreeSet<usize>) -> Result<(TabLayout, Vec<String>, Vec<usize>)> {
    let mut layout = object(current)?;
    let mut conflicts = vec![];
    let mut applied = vec![];
    for (index, op) in ops.iter().enumerate() {
        if dropped.contains(&index) { continue; }
        let target = op.target();
        // Only a sent value can be in the owner's layout because of this
        // client; a queued value the owner holds is someone else's write.
        let mine: Vec<Value> = sent.iter().filter(|s| s.target() == target).map(op_value).collect();
        let mut next = layout.clone();
        match apply(&mut next, op, &mine) {
            Step::Applied => {}
            Step::Gone => {
                conflicts.push(format!("{target}: the pane was closed elsewhere; its pending change is dropped"));
                continue;
            }
            Step::Conflict => {
                conflicts.push(format!("{target} was changed elsewhere; keeping that change"));
                continue;
            }
        }
        match settle(next) {
            Ok(settled) => {
                layout = settled;
                applied.push(index);
            }
            Err(error) => conflicts.push(format!("{target} no longer fits the current layout ({error:#}); not applied")),
        }
    }
    let mut layout: TabLayout = serde_json::from_value(Value::Object(layout)).context("Replayed layout")?;
    repair_routes(&mut layout, current, ops, &mut conflicts);
    // Route repair, or the owner's invariants (an anchor on a closed pane),
    // may have undone an applied operation: it is reported, not sent.
    let result = object(&layout)?;
    let (kept, undone): (Vec<usize>, Vec<usize>) = applied.into_iter().partition(|index| holds(&result, &ops[*index]));
    for index in undone {
        let target = ops[index].target();
        if !conflicts.iter().any(|c| reports(c, &target)) {
            conflicts.push(format!("{target} no longer applies to the current layout; not applied"));
        }
    }
    Ok((layout, conflicts, kept))
}

/// Routes are checked against reroutes once every operation has applied, so
/// one wire edit may add its points in any order. Each route is repaired at
/// most once, in one pass over a fixed list, so the repair always ends:
/// - this client's route naming a missing reroute goes back to the owner's
///   route, with any owner reroutes it uses that this client deleted put back;
///   with no usable owner route it is removed;
/// - an owner's route naming a reroute this client deleted gets that reroute
///   back; one missing on both sides removes the route.
/// Restoring reroutes and removing routes never breaks another route.
fn repair_routes(layout: &mut TabLayout, current: &TabLayout, ops: &[LayoutOp], conflicts: &mut Vec<String>) {
    let ours = |key: &str| ops.iter().any(|op| matches!(op, LayoutOp::Graph { map, key: k, .. } if map == "routes" && k == key));
    let edges: Vec<String> = layout.graph_visual.routes.keys().cloned().collect();
    for edge in edges {
        let Some(route) = layout.graph_visual.routes.get(&edge).cloned() else { continue };
        if route.iter().all(|id| layout.graph_visual.reroutes.contains_key(id)) { continue; }
        let candidate = if ours(&edge) { current.graph_visual.routes.get(&edge).cloned() } else { Some(route) };
        let usable = candidate.filter(|route| route.iter().all(|id| layout.graph_visual.reroutes.contains_key(id) || current.graph_visual.reroutes.contains_key(id)));
        match usable {
            Some(route) => {
                for id in &route {
                    if layout.graph_visual.reroutes.contains_key(id) { continue; }
                    layout.graph_visual.reroutes.insert(id.clone(), current.graph_visual.reroutes[id].clone());
                    conflicts.push(format!("reroutes {id} is still used by route {edge}; keeping it"));
                }
                if ours(&edge) { conflicts.push(format!("routes {edge} uses a reroute removed elsewhere; keeping the current route")); }
                layout.graph_visual.routes.insert(edge, route);
            }
            None => {
                layout.graph_visual.routes.remove(&edge);
                conflicts.push(format!("routes {edge} uses a reroute removed on both sides; removing the route"));
            }
        }
    }
}

enum Step { Applied, Gone, Conflict }

fn apply(layout: &mut Map<String, Value>, op: &LayoutOp, mine: &[Value]) -> Step {
    let fresh = |current: &Value, base: &Value, value: &Value| {
        same(current, base) || same(current, value) || mine.iter().any(|own| same(current, own))
    };
    match op {
        LayoutOp::Tab { field, base, value, .. } => {
            // Focus on a pane the owner closed: keep the owner's focus.
            if field == "focused" && value.as_str().is_some_and(|key| !key.is_empty() && !order(layout).iter().any(|k| k == key)) {
                return Step::Gone;
            }
            let current = layout.get(field).cloned().unwrap_or(Value::Null);
            if !PRESENCE.contains(&field.as_str()) && !fresh(&current, base, value) { return Step::Conflict; }
            layout.insert(field.clone(), value.clone());
            Step::Applied
        }
        LayoutOp::Window { pane, field, base, value, .. } => {
            let Some(window) = layout.get_mut(WINDOWS).and_then(Value::as_array_mut)
                .and_then(|list| list.iter_mut().find(|w| w.get("key").and_then(Value::as_str) == Some(pane)))
                .and_then(Value::as_object_mut) else { return Step::Gone };
            let current = window.get(field).cloned().unwrap_or(Value::Null);
            if !fresh(&current, base, value) { return Step::Conflict; }
            window.insert(field.clone(), value.clone());
            Step::Applied
        }
        LayoutOp::Graph { map, key, base, value, .. } => {
            let graph = layout.entry(GRAPH).or_insert_with(|| Value::Object(Map::new()));
            let Some(graph) = graph.as_object_mut() else { return Step::Conflict };
            let entries = graph.entry(map.clone()).or_insert_with(|| Value::Object(Map::new()));
            let Some(entries) = entries.as_object_mut() else { return Step::Conflict };
            let current = entries.get(key).cloned().unwrap_or(Value::Null);
            if !fresh(&current, base, value) { return Step::Conflict; }
            if value.is_null() { entries.remove(key); } else { entries.insert(key.clone(), value.clone()); }
            Step::Applied
        }
        LayoutOp::Order { base, value, .. } => {
            let current = order(layout);
            let shared: Vec<_> = current.iter().filter(|key| base.contains(key)).cloned().collect();
            let wanted: Vec<_> = value.iter().filter(|key| shared.contains(key)).cloned().collect();
            let earlier: Vec<Vec<String>> = mine.iter().filter_map(|v| serde_json::from_value(v.clone()).ok()).collect();
            let base_now: Vec<_> = base.iter().filter(|key| shared.contains(key)).cloned().collect();
            if shared != base_now && shared != wanted && !earlier.iter().any(|own| own.iter().filter(|k| shared.contains(k)).cloned().collect::<Vec<_>>() == shared) {
                return Step::Conflict;
            }
            // The user's order for the panes they saw, then the owner's new ones.
            let Some(list) = layout.get_mut(WINDOWS).and_then(Value::as_array_mut) else { return Step::Gone };
            let mut by_key: BTreeMap<String, Value> = list.drain(..).filter_map(|w| Some((w.get("key")?.as_str()?.to_string(), w))).collect();
            let mut ordered: Vec<Value> = wanted.iter().filter_map(|key| by_key.remove(key)).collect();
            ordered.extend(current.iter().filter_map(|key| by_key.remove(key)));
            *list = ordered;
            Step::Applied
        }
    }
}

/// Whether the conflict report `conflict` is about `target`.
pub fn reports(conflict: &str, target: &str) -> bool {
    conflict.strip_prefix(target).is_some_and(|rest| rest.starts_with(' ') || rest.starts_with(':'))
}

/// Whether `layout` still holds `op`'s value after route repair (repair
/// never changes the stacking order).
fn holds(layout: &Map<String, Value>, op: &LayoutOp) -> bool {
    let actual = match op {
        LayoutOp::Tab { field, .. } => layout.get(field).cloned(),
        LayoutOp::Window { pane, field, .. } => windows(layout).get(pane).and_then(|w| w.get(field)).cloned(),
        LayoutOp::Graph { map, key, .. } => Some(layout.get(GRAPH).and_then(|g| g.get(map)).and_then(|m| m.get(key)).cloned().unwrap_or(Value::Null)),
        LayoutOp::Order { .. } => return true,
    };
    actual.is_some_and(|actual| same(&actual, &op_value(op)))
}

fn op_base(op: &LayoutOp) -> Value {
    match op {
        LayoutOp::Tab { base, .. } | LayoutOp::Window { base, .. } | LayoutOp::Graph { base, .. } => base.clone(),
        LayoutOp::Order { base, .. } => serde_json::to_value(base).unwrap_or(Value::Null),
    }
}

fn op_value(op: &LayoutOp) -> Value {
    match op {
        LayoutOp::Tab { value, .. } | LayoutOp::Window { value, .. } | LayoutOp::Graph { value, .. } => value.clone(),
        LayoutOp::Order { value, .. } => serde_json::to_value(value).unwrap_or(Value::Null),
    }
}

/// The owner's own invariants after a step: tiles name only present panes,
/// focus names a present pane, and the layout validates.
/// Route references to reroutes are checked after the whole replay
/// (`repair_routes`); everything else after each step.
fn settle(layout: Map<String, Value>) -> Result<Map<String, Value>> {
    let mut parsed: TabLayout = serde_json::from_value(Value::Object(layout))?;
    let keys: BTreeSet<String> = parsed.windows.iter().map(|w| w.key.clone()).collect();
    parsed.tiles = parsed.tiles.take().and_then(|tiles| tiles.prune(&keys));
    if parsed.physics_anchor.as_ref().is_some_and(|key| !keys.contains(key)) { parsed.physics_anchor = None; }
    // Only a layout whose own focus is already invalid gets one (focus
    // operations on closed panes are dropped before this).
    if !keys.contains(&parsed.focused) { parsed.focused = parsed.windows.first().map(|w| w.key.clone()).unwrap_or_default(); }
    // Each graph entry per step; the graph's counts and its references to
    // reroutes wait for the end, so one edit replacing an entry at the
    // limit (its insertion applied before its deletion) never overshoots.
    let mut checked = parsed.clone();
    let graph = std::mem::take(&mut checked.graph_visual);
    checked.validate()?;
    graph.validate_entries(false)?;
    object(&parsed)
}

fn object(layout: &TabLayout) -> Result<Map<String, Value>> {
    match serde_json::to_value(layout)? {
        Value::Object(map) => Ok(map),
        _ => anyhow::bail!("A tab layout serializes to an object"),
    }
}

fn windows(layout: &Map<String, Value>) -> BTreeMap<String, Value> {
    layout.get(WINDOWS).and_then(Value::as_array).into_iter().flatten()
        .filter_map(|w| Some((w.get("key")?.as_str()?.to_string(), w.clone()))).collect()
}

fn order(layout: &Map<String, Value>) -> Vec<String> {
    layout.get(WINDOWS).and_then(Value::as_array).into_iter().flatten()
        .filter_map(|w| Some(w.get("key")?.as_str()?.to_string())).collect()
}

/// JSON equality with numbers compared as f32, the precision layouts store.
fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => match (x.as_f64(), y.as_f64()) {
            (Some(x), Some(y)) => (x as f32) == (y as f32),
            _ => x == y,
        },
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(a, b)| same(a, b)),
        (Value::Object(x), Value::Object(y)) => x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same(v, w))),
        _ => a == b,
    }
}

#[cfg(test)]
#[path = "layout_ops_tests.rs"]
mod tests;
