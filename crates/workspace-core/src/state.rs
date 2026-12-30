//! Authoritative workspace state, independent of a presentation engine or PTY owner.
//!
//! A frontend may preview edits locally, but commits against a revision. Membership
//! is supplied by the session owner and cannot be changed by a layout replacement.
use crate::tiling::{GraphVisual, RECT_LIMIT, Rect, TabLayout, Window, Workspace};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub const SCHEMA_VERSION: u32 = 1;
const HISTORY_LIMIT: usize = 64;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TabSettings {
    pub area: Rect,
}
impl Default for TabSettings {
    fn default() -> Self {
        Self { area: [0., 34., 1280., 766.] }
    }
}

/// Canvas coordinates from the receiving view at pointer release.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DropPlacement {
    pub restore_main: bool,
    pub area: Rect,
    pub point: [f32; 2],
    pub rectangles: BTreeMap<String, Rect>,
}

/// A slot is a logical monitor. Each occupied family/slot pair names one live tab.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Subtabs {
    pub positions: Vec<[i32; 4]>,
    pub families: Vec<Vec<Option<u64>>>,
}
impl Subtabs {
    /// Resolve a family across independently delivered snapshots using any surviving tab.
    pub fn family_from(&self, previous: &Self, family: usize) -> Option<usize> {
        previous.families.get(family)?.iter().flatten()
            .find_map(|&id| self.address(id).map(|(index, _)| index))
    }

    pub fn address(&self, tab: u64) -> Option<(usize, usize)> {
        self.families.iter().enumerate().find_map(|(f, row)| {
            row.iter().position(|member| *member == Some(tab)).map(|slot| (f, slot))
        })
    }
    fn reconcile(&mut self, order: &[u64]) {
        let mut assigned = BTreeSet::new();
        for row in &mut self.families {
            for member in row.iter_mut() {
                if let Some(tab) = *member {
                    if order.contains(&tab) { assigned.insert(tab); } else { *member = None; }
                }
            }
        }
        self.families.retain(|row| row.iter().any(Option::is_some));
        for &tab in order {
            if !assigned.contains(&tab) { self.families.push(vec![Some(tab)]); }
        }
    }
    fn validate(&self, ids: &BTreeSet<u64>) -> Result<()> {
        ensure!((1..=64).contains(&self.positions.len()), "Choose between 1 and 64 subtabs");
        let mut origins = BTreeSet::new();
        for &[x, y, w, h] in &self.positions {
            ensure!(x.unsigned_abs() <= 1_000_000 && y.unsigned_abs() <= 1_000_000 &&
                (1..=100_000).contains(&w) && (1..=100_000).contains(&h) && origins.insert((x,y)), "Invalid subtab monitor position");
        }
        let mut found = BTreeSet::new();
        for row in &self.families {
            ensure!(row.iter().any(Option::is_some) && row.len() <= 64, "Invalid subtab family");
            for (i, tab) in row.iter().enumerate() {
                if let Some(tab) = tab {
                    ensure!(i < self.positions.len() && found.insert(*tab), "Move panes out of the subtab before removing it");
                }
            }
        }
        ensure!(&found == ids, "Subtab membership differs from live tabs");
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Snapshot {
    pub schema: u32,
    pub revision: u64,
    pub layout: Workspace,
    #[serde(deserialize_with = "crate::tiling::deserialize_tab_map")]
    pub tabs: BTreeMap<u64, TabSettings>,
    pub order: Vec<u64>,
    pub active: Option<u64>,
    pub subtabs: Option<Subtabs>,
}
impl Default for Snapshot {
    fn default() -> Self {
        Self {
            schema: SCHEMA_VERSION, revision: 0, layout: Workspace::default(),
            tabs: BTreeMap::new(), order: vec![], active: None, subtabs: None,
        }
    }
}
impl Snapshot {
    pub fn validate(&self) -> Result<()> {
        ensure!(self.schema == SCHEMA_VERSION, "Unsupported workspace schema");
        self.layout.validate()?;
        let ids: BTreeSet<_> = self.layout.tabs.keys().copied().collect();
        ensure!(self.tabs.keys().copied().collect::<BTreeSet<_>>() == ids, "Tab metadata differs from layout");
        ensure!(self.order.len() == ids.len() && self.order.iter().copied().collect::<BTreeSet<_>>() == ids, "Invalid tab order");
        ensure!(self.active.is_none_or(|id| ids.contains(&id)), "Unknown active tab");
        if let Some(subtabs) = &self.subtabs { subtabs.validate(&ids)?; }
        for settings in self.tabs.values() {
            ensure!(settings.area.iter().all(|n| n.is_finite() && n.abs() <= 1_000_000.)
                && settings.area[2] > 0. && settings.area[3] > 0., "Invalid workspace area");
        }
        Ok(())
    }

    fn membership(&self) -> BTreeMap<String, u64> {
        self.layout.tabs.iter().flat_map(|(id, tab)| tab.windows.iter().map(move |w| (w.key.clone(), *id))).collect()
    }

    fn reconcile(&mut self, live: &[(u64, Window)]) {
        let ids: BTreeSet<_> = live.iter().map(|(id, _)| *id).collect();
        // Choose in the previous visual order before removing dead tabs.
        let neighbor = self.active.and_then(|active| self.order.iter().position(|id| *id == active))
            .and_then(|index| self.order[..index].iter().rev()
                .chain(self.order[index + 1..].iter()).find(|id| ids.contains(*id)).copied());
        // Membership reconciliation must not overwrite server-owned floating
        // rectangles with an old PTY geometry or a reconnecting client's cache.
        let live: Vec<_> = live.iter().map(|(id, incoming)| {
            let saved = self.layout.tabs.values().find_map(|tab| tab.window(&incoming.key));
            (*id, saved.cloned().unwrap_or_else(|| incoming.clone()))
        }).collect();
        self.layout.reconcile(&live, &ids.iter().copied().collect::<Vec<_>>());
        self.tabs.retain(|id, _| ids.contains(id));
        self.order.retain(|id| ids.contains(id));
        for id in ids {
            self.tabs.entry(id).or_default();
            if !self.order.contains(&id) { self.order.push(id); }
        }
        if let Some(subtabs) = &mut self.subtabs { subtabs.reconcile(&self.order); }
        if self.active.is_none_or(|id| !self.tabs.contains_key(&id)) {
            self.active = neighbor.or_else(|| self.order.first().copied());
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Edit {
    Replace { state: Snapshot },
    Tab { tab: u64, layout: TabLayout, settings: Option<TabSettings> },
    Defaults { enabled: bool },
    SubtabPositions { previous: Vec<[i32; 4]>, positions: Vec<[i32; 4]> },
    Activate { tab: u64 },
    Reorder { tabs: Vec<u64> },
    Undo,
    Redo,
}

#[derive(Clone, Default)]
pub struct Authority {
    state: Snapshot,
    undo: VecDeque<Snapshot>,
    redo: VecDeque<Snapshot>,
    pruned: Option<Pruned>,
}

/// Route keys and reroute ids the owner removed over a run of prune-only
/// revisions from `base` to `head`. A frontend tab edit made during that run
/// still applies, with the removals replayed on it: a reconnect or undo sent
/// as wire changes plus a layout edit keeps its routes, and a removed wire's
/// route does not come back. Any other change ends the run.
#[derive(Clone, Debug)]
struct Pruned {
    base: u64,
    head: u64,
    routes: BTreeSet<String>,
    reroutes: BTreeSet<String>,
}
impl Authority {
    pub fn from_snapshot(state: Snapshot) -> Result<Self> {
        state.validate()?;
        Ok(Self { state, ..Self::default() })
    }
    pub fn snapshot(&self) -> &Snapshot { &self.state }

    /// Session creation, close and regroup are the only way to change membership.
    pub fn reconcile(&mut self, live: &[(u64, Window)]) -> Result<bool> {
        // Existing panes keep their saved geometry. Skip the copy only when
        // membership matches exactly and no tab needs normalization.
        if self.state.active.is_some() && self.state.layout.tabs.values().all(|tab|
            !tab.windows.is_empty() && tab.gap.is_some() && tab.expanded.is_none())
        {
            let mut members: std::collections::HashSet<_> = self.state.layout.tabs.iter()
                .flat_map(|(&id, tab)| tab.windows.iter().map(move |w| (id, w.key.as_str())))
                .collect();
            if members.len() == live.len() && live.iter().all(|(id, w)| members.remove(&(*id, w.key.as_str()))) {
                return Ok(false);
            }
        }
        let mut next = self.state.clone();
        next.reconcile(live);
        next.validate()?;
        if next == self.state { return Ok(false); }
        next.revision = self.next_revision()?;
        self.state = next;
        Ok(true)
    }

    /// A transfer brings its own geometry and routes. Earlier edits in the
    /// receiving session must never restore the empty staging tab. A returning
    /// pane's older copies go too, so its rectangle and bends stay together.
    pub fn receive_tab(&mut self, tab: u64, layout: TabLayout, settings: TabSettings) -> Result<()> {
        self.apply(self.state.revision, Edit::Tab { tab, layout, settings: Some(settings) })?;
        let incoming = &self.state.layout.tabs[&tab];
        let stays = |edge: &str| route_nodes(edge)
            .is_none_or(|(a, b)| incoming.window(a).is_none() && incoming.window(b).is_none());
        for saved in self.undo.iter_mut().chain(&mut self.redo) {
            for old in saved.layout.tabs.values_mut() {
                for window in &incoming.windows { old.remove(&window.key); }
                old.graph_visual.prune(stays);
            }
            saved.layout.tabs.insert(tab, incoming.clone());
            saved.tabs.insert(tab, self.state.tabs[&tab].clone());
        }
        Ok(())
    }

    /// Membership transaction: move a group with its arranged geometry intact.
    pub fn regroup(&mut self, keys: &BTreeSet<String>, source: u64, destination: u64, preserve: bool, slot: Option<(usize, usize)>, drop: Option<(&DropPlacement, &str)>) -> Result<()> {
        if source == destination { return Ok(()); }
        let mut next = self.state.clone();
        if let Some((family, slot)) = slot {
            let subtabs = next.subtabs.as_mut().ok_or_else(|| anyhow::anyhow!("Subtabs are not configured"))?;
            ensure!(slot < subtabs.positions.len(), "Unknown destination subtab");
            let row = subtabs.families.get_mut(family).ok_or_else(|| anyhow::anyhow!("Unknown destination family"))?;
            if row.len() <= slot { row.resize(slot + 1, None); }
            ensure!(row[slot].is_none_or(|id| id == destination), "Subtab destination changed");
            row[slot] = Some(destination);
        }
        let from = next.layout.tabs.get_mut(&source).ok_or_else(|| anyhow::anyhow!("Unknown source tab"))?;
        ensure!(keys.iter().all(|key| from.window(key).is_some()), "Moved group must belong to one tab");
        let rectangles = from.arrange(next.tabs[&source].area);
        let mut moved = Vec::new();
        for key in keys {
            let mut window = from.remove(key).unwrap();
            if preserve {
                if let Some(rect) = rectangles.get(key) { window.rect = *rect; }
                window.graph_floating = true;
                window.stashed = false;
            }
            moved.push(window);
        }
        let moved_visual = extract_routes(&mut from.graph_visual, keys);
        let to = next.layout.ensure_tab(destination);
        let reroute_offset = if let Some((drop, anchor)) = drop {
            // An anchor-only drop retains the connected panes' relative offsets.
            let mut placements = drop.rectangles.clone();
            if placements.len() == 1 {
                let placed = placements.get(anchor).ok_or_else(|| anyhow::anyhow!("Missing dragged pane"))?;
                let original = rectangles.get(anchor).ok_or_else(|| anyhow::anyhow!("Missing source rectangle"))?;
                let offset = [placed[0] - original[0], placed[1] - original[1]];
                for window in &moved {
                    let [x, y, w, h] = rectangles.get(&window.key).copied().unwrap_or(window.rect);
                    placements.entry(window.key.clone()).or_insert([x + offset[0], y + offset[1], w, h]);
                }
            }
            ensure!(placements.keys().eq(keys.iter()) && keys.contains(anchor), "Dragged pane group changed");
            let valid = |r: &Rect| r.iter().all(|v| v.is_finite()) && r[2] > 0. && r[3] > 0.;
            ensure!(valid(&drop.area) && placements.values().all(valid) && drop.point.iter().all(|v| v.is_finite()), "Invalid drop coordinates");
            next.tabs.entry(destination).or_insert(TabSettings { area: drop.area });
            if to.enabled { to.tiles = to.normalized_tiles(); }
            let anchor_original = rectangles.get(anchor).copied()
                .or_else(|| moved.iter().find(|w| w.key == anchor).map(|w| w.rect));
            let plan = to.preview_pane_drop(destination, anchor, moved, drop.area, drop.point,
                &placements, drop.restore_main)?;
            let landed = plan.rectangles.get(anchor).copied()
                .or_else(|| plan.layout.window(anchor).map(|w| w.rect));
            *to = plan.layout;
            if slot.is_none() {
                to.focused = anchor.to_owned();
                next.active = Some(destination);
            }
            to.physics_anchor = Some(anchor.to_owned());
            match (anchor_original, landed) {
                (Some(before), Some(after)) => [after[0] - before[0], after[1] - before[1]],
                _ => [0., 0.],
            }
        } else {
            to.windows.extend(moved);
            if preserve { to.physics_anchor = keys.first().cloned(); }
            [0., 0.]
        };
        let mut remap = BTreeMap::new();
        merge_routes(&mut to.graph_visual, moved_visual, reroute_offset, &mut remap);
        let live: Vec<_> = next.layout.tabs.iter().flat_map(|(id, tab)| tab.windows.iter().cloned().map(move |w| (*id, w))).collect();
        next.reconcile(&live);
        next.validate()?;
        next.revision = self.next_revision()?;
        // Regroup changes live membership outside undo history. Move each
        // revision's own bends before reconciliation can retire its source tab.
        // Saved windows keep their original coordinates, so their bends do too.
        // Stage both stacks before publishing any change. A full destination
        // in an older revision must not leave Undo or Redo unusable.
        let mut changes = Vec::new();
        for saved in self.undo.iter_mut().chain(&mut self.redo) {
            let Some(from) = saved.layout.tabs.get(&source) else { continue };
            if from.graph_visual.routes.is_empty() { continue; }
            let mut original = from.graph_visual.clone();
            let moved = extract_routes(&mut original, keys);
            if moved.routes.is_empty() { continue; }
            let mut target = saved.layout.tabs.get(&destination)
                .map(|tab| tab.graph_visual.clone()).unwrap_or_default();
            merge_routes(&mut target, moved, [0., 0.], &mut remap);
            target.validate()?;
            changes.push((saved, original, target));
        }
        for (saved, original, target) in changes {
            saved.layout.ensure_tab(source).graph_visual = original;
            saved.layout.ensure_tab(destination).graph_visual = target;
        }
        self.state = next;
        Ok(())
    }

    pub fn apply(&mut self, expected_revision: u64, edit: Edit) -> Result<&Snapshot> {
        if let Edit::SubtabPositions { previous, .. } = &edit {
            // A monitor arrangement compares exactly the field it edits. Pane
            // resizes and focus changes can advance the revision while the form is open.
            let current = self.state.subtabs.as_ref().map_or(&[][..], |s| s.positions.as_slice());
            ensure!(previous.as_slice() == current, "Monitor positions changed. Reopen the arrangement.");
        } else {
            ensure!(expected_revision == self.state.revision, "Workspace revision conflict: expected {}, current {}", expected_revision, self.state.revision);
        }
        let membership = self.state.membership();
        let live: Vec<_> = self.state.layout.tabs.iter().flat_map(|(id, tab)| tab.windows.iter().cloned().map(move |w| (*id, w))).collect();
        let history = matches!(edit, Edit::Undo | Edit::Redo);
        let mut next = match &edit {
            Edit::Replace { state } => {
                ensure!(state.subtabs == self.state.subtabs, "Use a subtab edit to change monitor slots");
                state.clone()
            },
            Edit::Undo => self.undo.back().cloned().ok_or_else(|| anyhow::anyhow!("Nothing to undo"))?,
            Edit::Redo => self.redo.back().cloned().ok_or_else(|| anyhow::anyhow!("Nothing to redo"))?,
            _ => self.state.clone(),
        };
        match &edit {
            Edit::SubtabPositions { positions, .. } => {
                let subtabs = next.subtabs.get_or_insert_with(Subtabs::default);
                subtabs.positions.clone_from(positions);
                subtabs.reconcile(&next.order);
            }
            Edit::Defaults { enabled } => { next.layout.default_enabled = *enabled; }
            Edit::Tab { tab, layout, settings } => {
                ensure!(next.layout.tabs.contains_key(tab), "Unknown workspace tab");
                next.layout.tabs.insert(*tab, layout.clone());
                if let Some(settings) = settings { next.tabs.insert(*tab, settings.clone()); }
            }
            Edit::Activate { tab } => { next.active = Some(*tab); }
            Edit::Reorder { tabs } => next.order.clone_from(tabs),
            _ => (),
        }
        if history {
            // Undo geometry without moving live panes between monitor slots.
            next.subtabs.clone_from(&self.state.subtabs);
            next.reconcile(&live);
        }
        if (matches!(edit, Edit::Reorder { .. }) || next.order != self.state.order)
            && let Some(subtabs) = &mut next.subtabs
        {
            let mut rank = std::collections::HashMap::with_capacity(next.order.len());
            for (index, &tab) in next.order.iter().enumerate() {
                rank.entry(tab).or_insert(index);
            }
            subtabs.families.sort_by_cached_key(|row| {
                row.iter().flatten().filter_map(|tab| rank.get(tab).copied()).min().unwrap_or(usize::MAX)
            });
        }
        for tab in next.layout.tabs.values_mut() { tab.reconcile_expansion(); }
        next.validate()?;
        ensure!(next.membership() == membership, "Layout edit cannot create, close or regroup a surface");
        next.revision = self.state.revision;
        if next == self.state {
            // Closing a pane can make a saved edit irrelevant. Consume those
            // history entries so they cannot permanently hide an older edit.
            match edit {
                Edit::Undo => {
                    self.undo.pop_back();
                    if !self.undo.is_empty() { return self.apply(expected_revision, Edit::Undo); }
                }
                Edit::Redo => {
                    self.redo.pop_back();
                    if !self.redo.is_empty() { return self.apply(expected_revision, Edit::Redo); }
                }
                _ => (),
            }
            return Ok(&self.state);
        }
        next.revision = self.next_revision()?;
        match edit {
            Edit::Undo => { self.undo.pop_back(); push_history(&mut self.redo, self.state.clone()); }
            Edit::Redo => { self.redo.pop_back(); push_history(&mut self.undo, self.state.clone()); }
            Edit::SubtabPositions { .. } => (),
            _ => { push_history(&mut self.undo, self.state.clone()); self.redo.clear(); }
        }
        self.state = next;
        Ok(&self.state)
    }

    /// The owner removed these wires (by key): drop their routes, then
    /// reroutes no route uses, in every tab and in undo history. Records no
    /// undo step. Returns whether the current layout changed.
    pub fn prune_wires(&mut self, removed: &BTreeSet<String>) -> Result<bool> {
        if removed.is_empty() { return Ok(false); }
        let live = |key: &str| !removed.contains(key);
        for snapshot in self.undo.iter_mut().chain(self.redo.iter_mut()) {
            for tab in snapshot.layout.tabs.values_mut() { tab.graph_visual.prune(live); }
        }
        let mut next = self.state.clone();
        let (mut routes, mut reroutes) = (BTreeSet::new(), BTreeSet::new());
        for tab in next.layout.tabs.values_mut() {
            let before = tab.graph_visual.clone();
            if !tab.graph_visual.prune(live) { continue; }
            let after = &tab.graph_visual;
            routes.extend(before.routes.into_keys().filter(|key| !after.routes.contains_key(key)));
            reroutes.extend(before.reroutes.into_keys().filter(|id| !after.reroutes.contains_key(id)));
        }
        if next == self.state { return Ok(false); }
        next.validate()?;
        let revision = self.next_revision()?;
        next.revision = revision;
        let mut record = self.pruned.take().filter(|p| p.head == self.state.revision).unwrap_or(Pruned {
            base: self.state.revision, head: revision, routes: BTreeSet::new(), reroutes: BTreeSet::new(),
        });
        record.head = revision;
        record.routes.extend(routes);
        record.reroutes.extend(reroutes);
        self.pruned = Some(record);
        self.state = next;
        Ok(true)
    }

    /// [`Self::apply`] for a frontend edit. A tab edit based on a revision
    /// before the owner's latest wire prunes, with nothing else changed
    /// since, applies with those prunes replayed on it. `live` tells whether
    /// a pruned wire exists again, so its route is kept.
    pub fn apply_live(&mut self, expected_revision: u64, mut edit: Edit, live: impl Fn(&str) -> bool) -> Result<&Snapshot> {
        let current = self.state.revision;
        if expected_revision != current
            && self.accepts(expected_revision)
            && let Some(pruned) = &self.pruned
            && let Edit::Tab { layout, .. } = &mut edit
        {
            let visual = &mut layout.graph_visual;
            visual.routes.retain(|key, _| !pruned.routes.contains(key) || live(key));
            let used: BTreeSet<&String> = visual.routes.values().flatten().collect();
            let unused: Vec<String> = visual.reroutes.keys()
                .filter(|id| pruned.reroutes.contains(*id) && !used.contains(id)).cloned().collect();
            for id in unused { visual.reroutes.remove(&id); }
            return self.apply(current, edit);
        }
        self.apply(expected_revision, edit)
    }

    /// Whether an edit made at `revision` still applies: it is current, or
    /// only the owner's wire prunes came after it.
    pub fn accepts(&self, revision: u64) -> bool {
        revision == self.state.revision
            || self.pruned.as_ref().is_some_and(|p| p.head == self.state.revision && (p.base..p.head).contains(&revision))
    }

    fn next_revision(&self) -> Result<u64> {
        self.state.revision.checked_add(1).ok_or_else(|| anyhow::anyhow!("Workspace revision exhausted"))
    }
}
fn route_nodes(edge: &str) -> Option<(&str, &str)> {
    fn node(socket: &str) -> &str {
        socket.split_once('/').map_or(socket, |(node, _)| node)
    }
    let (from, to) = edge.split_once('>')?;
    Some((node(from), node(to)))
}

fn extract_routes(visual: &mut GraphVisual, keys: &BTreeSet<String>) -> GraphVisual {
    let route_keys: Vec<String> = visual
        .routes
        .keys()
        .filter(|edge| route_nodes(edge.as_str()).is_some_and(|(a, b)| keys.contains(a) && keys.contains(b)))
        .cloned()
        .collect();
    if route_keys.is_empty() {
        return GraphVisual::default();
    }
    let mut extracted = GraphVisual::default();
    let mut moved_reroutes = BTreeSet::new();
    for edge in route_keys {
        if let Some(mut route) = visual.routes.remove(&edge) {
            route.retain(|id| visual.reroutes.contains_key(id));
            for id in &route {
                moved_reroutes.insert(id.clone());
            }
            extracted.routes.insert(edge, route);
        }
    }
    let still_used: BTreeSet<String> = visual.routes.values().flatten().cloned().collect();
    for id in moved_reroutes {
        if let Some(point) = visual.reroutes.get(&id).cloned() {
            extracted.reroutes.insert(id.clone(), point);
        }
        if !still_used.contains(&id) {
            visual.reroutes.remove(&id);
        }
    }
    extracted
}

fn merge_routes(
    target: &mut GraphVisual,
    moved: GraphVisual,
    offset: [f32; 2],
    remap: &mut BTreeMap<String, String>,
) {
    if moved.routes.is_empty() {
        return;
    }
    for (id, mut point) in moved.reroutes {
        if offset != [0., 0.] {
            point.position[0] = (point.position[0] + offset[0]).clamp(-RECT_LIMIT, RECT_LIMIT);
            point.position[1] = (point.position[1] + offset[1]).clamp(-RECT_LIMIT, RECT_LIMIT);
        }
        let key = remap.get(&id).unwrap_or(&id);
        let key = if target.reroutes.contains_key(key) {
            let mut fresh = crate::graph_visual::new_reroute_id();
            while target.reroutes.contains_key(&fresh) {
                fresh = crate::graph_visual::new_reroute_id();
            }
            remap.insert(id, fresh.clone());
            fresh
        } else {
            key.clone()
        };
        target.reroutes.insert(key, point);
    }
    for (edge, mut route) in moved.routes {
        if !remap.is_empty() {
            for id in &mut route {
                if let Some(fresh) = remap.get(id.as_str()) {
                    id.clone_from(fresh);
                }
            }
        }
        target.routes.insert(edge, route);
    }
}

fn push_history(history: &mut VecDeque<Snapshot>, state: Snapshot) {
    if history.len() == HISTORY_LIMIT { history.pop_front(); }
    history.push_back(state);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small repeatable generator: the same cases on every run.
    fn dice(seed: u64) -> impl FnMut(u64) -> u64 {
        let mut x = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
        move |n| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x % n
        }
    }

    /// The shortcut for unchanged panes must answer like the full comparison,
    /// whatever was opened, closed, moved, reordered or focused before.
    #[test]
    fn refresh_shortcut_always_agrees_with_the_full_comparison() {
        let (mut unchanged, mut changed) = (0, 0);
        for seed in 0..400 {
            let mut roll = dice(seed + 1);
            let mut owner = Authority::default();
            let mut live: Vec<(u64, Window)> = Vec::new();
            for step in 0..25 {
                match roll(6) {
                    0 | 1 => live.push((roll(6) + 1, Window::new(format!("t{}", seed * 100 + step + 1), [24., 60., 800., 500.]))),
                    2 if !live.is_empty() => { live.remove(roll(live.len() as u64) as usize); }
                    3 if !live.is_empty() => {
                        let at = roll(live.len() as u64) as usize;
                        live[at].0 = roll(6) + 1;
                    }
                    4 if !live.is_empty() => {
                        let at = roll(live.len() as u64) as usize;
                        live[at].1.rect[0] += 40.;
                    }
                    _ => {
                        let mut state = owner.snapshot().clone();
                        if state.order.len() > 1 { state.order.rotate_left(1); }
                        if let Some(&tab) = state.order.first() {
                            state.active = Some(tab);
                            let tab = state.layout.tabs.get_mut(&tab).unwrap();
                            tab.focused = tab.windows.last().unwrap().key.clone();
                            tab.expanded = (roll(2) == 0).then(|| tab.focused.clone());
                        }
                        let _ = owner.apply(state.revision, Edit::Replace { state });
                    }
                }
                let mut full = owner.snapshot().clone();
                full.reconcile(&live);
                let differs = full != *owner.snapshot();
                assert_eq!(owner.reconcile(&live).unwrap(), differs, "seed {seed}, step {step}");
                full.revision = owner.snapshot().revision;
                assert_eq!(full, *owner.snapshot(), "seed {seed}, step {step}");
                if differs { changed += 1 } else { unchanged += 1 }
            }
        }
        assert!(unchanged > 500 && changed > 500, "{unchanged} unchanged, {changed} changed");
    }

    /// A family stands where the first of its tabs stands in the tab order.
    #[test]
    fn reordered_families_follow_their_first_tab() {
        for seed in 0..200 {
            let mut roll = dice(seed + 1);
            let live: Vec<_> = (1..=12).map(|id| (id, Window::new(format!("t{id}"), [0., 0., 800., 500.]))).collect();
            let mut owner = Authority::default();
            owner.reconcile(&live).unwrap();
            let mut state = owner.snapshot().clone();
            let mut families: Vec<Vec<Option<u64>>> = Vec::new();
            for id in 1..=12 {
                match families.last_mut().filter(|row| row.len() < 3 && roll(2) == 0) {
                    Some(row) => row.push(Some(id)),
                    None => families.push(vec![Some(id)]),
                }
            }
            state.subtabs = Some(Subtabs { positions: vec![[0, 0, 100, 100], [100, 0, 100, 100], [200, 0, 100, 100]], families });
            state.validate().unwrap();
            owner.state = state;
            let mut tabs: Vec<u64> = (1..=12).collect();
            for i in (1..tabs.len()).rev() { tabs.swap(i, roll(i as u64 + 1) as usize); }
            owner.apply(owner.snapshot().revision, Edit::Reorder { tabs }).unwrap();
            let state = owner.snapshot();
            let first = |row: &Vec<Option<u64>>| state.order.iter().position(|tab| row.contains(&Some(*tab))).unwrap();
            assert!(state.subtabs.as_ref().unwrap().families.is_sorted_by_key(first), "seed {seed}");
        }
    }
    fn live(ids: &[u64]) -> Vec<(u64, Window)> {
        ids.iter().map(|id| (1, Window::new(format!("t{id}"), [24., 60., 800., 500.]))).collect()
    }
    fn move_pane(owner: &mut Authority, x: f32) {
        let mut state = owner.snapshot().clone();
        state.layout.tabs.get_mut(&1).unwrap().windows[0].rect[0] = x;
        owner.apply(state.revision, Edit::Replace { state }).unwrap();
    }
    /// Tab 1 holds t1 and t2; wire `a` bends through `bend` and `shared`,
    /// wire `b` through `shared`.
    fn routed() -> Authority {
        let mut owner = Authority::default();
        owner.reconcile(&live(&[1, 2])).unwrap();
        let mut state = owner.snapshot().clone();
        let visual = &mut state.layout.tabs.get_mut(&1).unwrap().graph_visual;
        for id in ["bend", "shared"] {
            visual.reroutes.insert(id.into(), crate::tiling::Reroute { position: [1., 2.] });
        }
        visual.routes.insert("a".into(), vec!["bend".into(), "shared".into()]);
        visual.routes.insert("b".into(), vec!["shared".into()]);
        owner.apply(state.revision, Edit::Replace { state }).unwrap();
        owner
    }
    fn wires(keys: &[&str]) -> BTreeSet<String> {
        keys.iter().map(|k| k.to_string()).collect()
    }
    #[test]
    fn removing_a_wire_prunes_its_route_without_an_undo_step() {
        let mut owner = routed();
        let (revision, history) = (owner.snapshot().revision, owner.undo.len());
        assert!(owner.prune_wires(&wires(&["a"])).unwrap());
        let visual = &owner.snapshot().layout.tabs[&1].graph_visual;
        assert_eq!(visual.routes.keys().collect::<Vec<_>>(), ["b"]);
        assert_eq!(visual.reroutes.keys().collect::<Vec<_>>(), ["shared"], "a reroute still in use stays");
        assert_eq!(owner.snapshot().revision, revision + 1);
        assert_eq!(owner.undo.len(), history);
        assert!(!owner.prune_wires(&wires(&["a", "unrouted"])).unwrap(), "nothing left to prune");
        assert_eq!(owner.snapshot().revision, revision + 1);
    }
    #[test]
    fn undo_history_never_restores_a_removed_wire_route() {
        let mut owner = routed();
        move_pane(&mut owner, 300.);
        owner.prune_wires(&wires(&["a"])).unwrap();
        owner.apply(owner.snapshot().revision, Edit::Undo).unwrap();
        let visual = &owner.snapshot().layout.tabs[&1].graph_visual;
        assert!(!visual.routes.contains_key("a") && !visual.reroutes.contains_key("bend"));
        assert_eq!(owner.snapshot().layout.tabs[&1].windows[0].rect[0], 24.);
    }
    #[test]
    fn a_reconnect_sent_before_the_prune_keeps_its_moved_route() {
        // A frontend reconnects `a` to `c`: wire changes, then a layout edit
        // moving the route, both based on the revision it saw.
        let mut owner = routed();
        let seen = owner.snapshot().clone();
        let mut layout = seen.layout.tabs[&1].clone();
        let route = layout.graph_visual.routes.remove("a").unwrap();
        layout.graph_visual.routes.insert("c".into(), route);
        assert!(owner.prune_wires(&wires(&["a"])).unwrap());
        assert!(!owner.snapshot().layout.tabs[&1].graph_visual.reroutes.contains_key("bend"));
        owner.apply_live(seen.revision, Edit::Tab { tab: 1, layout, settings: None }, |key| key != "a").unwrap();
        let visual = &owner.snapshot().layout.tabs[&1].graph_visual;
        assert_eq!(visual.routes["c"], ["bend", "shared"]);
        assert!(visual.reroutes.contains_key("bend"), "the moved route keeps its reroutes");
        assert!(visual.validate().is_ok());
    }
    #[test]
    fn a_stale_edit_from_another_client_does_not_restore_a_pruned_route() {
        let mut owner = routed();
        let seen = owner.snapshot().clone();
        let mut moved = seen.layout.tabs[&1].clone();
        moved.windows[0].rect[0] = 500.;
        owner.prune_wires(&wires(&["a"])).unwrap();
        owner.prune_wires(&wires(&["b"])).unwrap();
        owner.apply_live(seen.revision, Edit::Tab { tab: 1, layout: moved.clone(), settings: None }, |_| false).unwrap();
        let tab = &owner.snapshot().layout.tabs[&1];
        assert_eq!(tab.windows[0].rect[0], 500., "the client's pane move applies");
        assert!(tab.graph_visual.routes.is_empty() && tab.graph_visual.reroutes.is_empty());
        // The same edit, with the wire `a` connected again, keeps its route.
        let mut owner = routed();
        owner.prune_wires(&wires(&["a"])).unwrap();
        owner.apply_live(seen.revision, Edit::Tab { tab: 1, layout: moved, settings: None }, |key| key == "a").unwrap();
        let visual = &owner.snapshot().layout.tabs[&1].graph_visual;
        assert!(visual.routes.contains_key("a") && visual.reroutes.contains_key("bend"));
    }
    #[test]
    fn any_other_change_after_a_prune_restores_revision_checks() {
        let mut owner = routed();
        let seen = owner.snapshot().clone();
        let layout = seen.layout.tabs[&1].clone();
        owner.prune_wires(&wires(&["a"])).unwrap();
        assert!(owner.accepts(seen.revision) && owner.accepts(owner.snapshot().revision));
        let replace = owner.apply_live(seen.revision, Edit::Replace { state: seen.clone() }, |_| false);
        assert!(replace.is_err(), "only tab edits are replayed over a prune");
        move_pane(&mut owner, 300.);
        let stale = owner.apply_live(seen.revision, Edit::Tab { tab: 1, layout, settings: None }, |_| false);
        assert!(stale.is_err(), "another change since the edit's revision is a conflict");
        assert!(!owner.accepts(seen.revision));
    }
    #[test]
    fn regroup_preserves_group_geometry_into_tiled_tab_and_is_atomic() {
        let mut owner = Authority::default();
        owner.reconcile(&[(1, Window::new("t1", [50., 60., 400., 300.])),
            (1, Window::new("t2", [700., 200., 500., 400.])),
            (1, Window::new("t3", [10., 900., 400., 300.])),
            (2, Window::new("t4", [0., 0., 600., 500.]))]).unwrap();
        let mut state = owner.snapshot().clone();
        state.layout.tabs.get_mut(&2).unwrap().enabled = true;
        owner.apply(state.revision, Edit::Replace { state }).unwrap();
        let before = owner.snapshot().clone();
        let keys = BTreeSet::from(["t1".into(), "t2".into()]);
        owner.regroup(&keys, 1, 2, true, None, None).unwrap();
        let after = owner.snapshot();
        let rectangles = after.layout.tabs[&2].clone().arrange(after.tabs[&2].area);
        let originals = before.layout.tabs[&1].clone().arrange(before.tabs[&1].area);
        for key in &keys {
            assert_eq!(rectangles[key], originals[key]);
            assert!(after.layout.tabs[&2].window(key).unwrap().graph_floating);
        }
        assert_eq!(after.layout.tabs[&1].windows.len(), 1);
        let before = owner.snapshot().clone();
        assert!(owner.regroup(&BTreeSet::from(["t1".into(), "t3".into()]), 1, 3, true, None, None).is_err());
        assert_eq!(*owner.snapshot(), before);
        owner.regroup(&keys, 2, 3, true, None, None).unwrap();
        assert_eq!(owner.snapshot().layout.tabs[&3].clone().arrange(owner.snapshot().tabs[&3].area)["t1"], originals["t1"]);
    }

    #[test]
    fn floating_collision_and_tiled_stash_commit_the_grabbed_pane_at_its_preview() {
        let area = [0., 34., 1280., 766.];
        let incoming = Window::new("t2", [240., 140., 480., 320.]);
        for (tiled, physics, point) in [
            (false, false, [780., 460.]),
            (false, true, [400., 280.]),
            (true, false, [1380., 417.]),
        ] {
            let mut owner = Authority::default();
            owner.reconcile(&[
                (1, incoming.clone()),
                (3, Window::new("t3", [40., 80., 400., 300.])),
            ]).unwrap();
            let mut state = owner.snapshot().clone();
            state.layout.tabs.get_mut(&1).unwrap().enabled = false;
            let dest = state.layout.tabs.get_mut(&3).unwrap();
            dest.enabled = tiled;
            dest.physics = physics;
            dest.tiles = dest.normalized_tiles();
            owner.apply(state.revision, Edit::Replace { state }).unwrap();

            let held = [point[0] - 40., point[1] - 22., 480., 320.];
            if physics {
                let existing = owner.snapshot().layout.tabs[&3].window("t3").unwrap().rect;
                for axis in 0..2 {
                    assert!(held[axis] < existing[axis] + existing[axis + 2]);
                    assert!(existing[axis] < held[axis] + held[axis + 2]);
                }
            }
            let drop = DropPlacement {
                area, point, restore_main: false,
                rectangles: BTreeMap::from([("t2".into(), held)]),
            };
            let preview = owner.snapshot().layout.tabs[&3].preview_pane_drop(
                3, "t2", vec![incoming.clone()], area, point, &drop.rectangles, false,
            ).unwrap();
            assert_eq!(preview.rectangles["t2"], held);
            assert!(preview.rectangles.keys().map(String::as_str).eq(["t2", "t3"]));
            owner.regroup(&BTreeSet::from(["t2".into()]), 1, 3, true, None, Some((&drop, "t2"))).unwrap();
            let saved = owner.snapshot();
            assert_eq!(saved.active, Some(3));
            assert!(!saved.layout.tabs.contains_key(&1));
            let mut committed = saved.layout.tabs[&3].clone();
            assert_eq!((committed.enabled, committed.physics), (tiled, physics));
            assert_eq!(committed.physics_anchor.as_deref(), Some("t2"));
            assert_eq!(committed.window("t2").unwrap().stashed, tiled);
            assert!(committed.window("t3").is_some());
            assert_eq!(committed.arrange(area), preview.rectangles);
        }
    }

    #[test]
    fn dropping_into_existing_tab_splits_and_focuses_the_moved_pane() {
        let mut owner = Authority::default();
        let rect = [150., 120., 320., 200.];
        owner.reconcile(&[(1, Window::new("t1", rect)), (1, Window::new("t2", rect)),
            (3, Window::new("t3", rect))]).unwrap();
        let area = [52., 42., 808., 462.];
        let placement = DropPlacement {
            area, point: [590., 270.], restore_main: false,
            rectangles: BTreeMap::from([("t2".into(), rect)]),
        };
        let mut state = owner.snapshot().clone();
        let dest = state.layout.tabs.get_mut(&3).unwrap();
        dest.enabled = true;
        dest.tiles = None;
        owner.apply(state.revision, Edit::Replace { state }).unwrap();
        owner.regroup(&BTreeSet::from(["t2".into()]), 1, 3, true, None,
            Some((&placement, "t2"))).unwrap();
        let state = owner.snapshot();
        assert_eq!(state.active, Some(3));
        assert_eq!(state.layout.tabs[&1].windows.len(), 1);
        assert!(state.layout.tabs[&1].window("t1").is_some());
        let mut dest = state.layout.tabs[&3].clone();
        assert_eq!(dest.focused, "t2");
        let rects = dest.arrange(area);
        assert_eq!(rects["t3"][1], rects["t2"][1]);
        assert!(rects["t3"][0] + rects["t3"][2] <= rects["t2"][0]);
    }

    #[test]
    fn regroup_keeps_a_hidden_companions_stored_geometry() {
        let mut owner = Authority::default();
        let rect = [780., 160., 400., 300.];
        let mut hidden = Window::new("t2", rect);
        hidden.shown = false;
        owner.reconcile(&[(1, Window::new("t1", [30., 40., 600., 500.])), (1, hidden)]).unwrap();
        owner.regroup(&BTreeSet::from(["t1".into(), "t2".into()]), 1, 2, true, None, None).unwrap();
        let companion = owner.snapshot().layout.tabs[&2].window("t2").unwrap();
        assert!(!companion.shown);
        assert_eq!(companion.rect, rect);
    }

    #[test]
    fn drop_into_empty_slot_uses_receivers_area_and_canvas_position() {
        let mut owner = Authority::default();
        owner.reconcile(&live(&[1])).unwrap();
        let keys = BTreeSet::from(["t1".to_owned()]);
        let area = [10., 40., 480., 900.];
        let rect = [-1530., 1800., 400., 300.];
        let mut placement = DropPlacement {
            area, point: [-1500., 1812.], restore_main: false,
            rectangles: BTreeMap::from([("t1".into(), rect)]),
        };
        owner.regroup(&keys, 1, 2, true, None, Some((&placement, "t1"))).unwrap();
        assert_eq!(owner.snapshot().tabs[&2].area, area);
        let mut layout = owner.snapshot().layout.tabs[&2].clone();
        assert!(layout.window("t1").unwrap().stashed);
        assert_eq!(layout.arrange(area)["t1"], rect);
        placement.restore_main = true;
        placement.point = [75., 90.];
        placement.rectangles.insert("t1".into(), [45., 78., 400., 300.]);
        owner.regroup(&keys, 2, 3, true, None, Some((&placement, "t1"))).unwrap();
        let mut layout = owner.snapshot().layout.tabs[&3].clone();
        assert!(!layout.window("t1").unwrap().stashed);
        layout.arrange(area);
        assert_eq!(layout.tiles.unwrap().keys(), ["t1"]);
    }

    #[test]
    fn empty_primary_slot_survives_regroup_and_occupied_slots_cannot_be_removed() {
        let mut owner = Authority::default();
        owner.reconcile(&live(&[1, 2])).unwrap();
        let positions = vec![[0, 0, 800, 600], [800, 0, 800, 600]];
        owner.apply(owner.snapshot().revision, Edit::SubtabPositions { previous: vec![], positions: positions.clone() }).unwrap();
        owner.regroup(&BTreeSet::from(["t1".into()]), 1, 3, false, Some((0, 1)), None).unwrap();
        owner.regroup(&BTreeSet::from(["t2".into()]), 1, 3, false, Some((0, 1)), None).unwrap();
        let state = owner.snapshot().clone();
        assert_eq!(state.subtabs.as_ref().unwrap().families, [vec![None, Some(3)]]);
        assert!(owner.apply(state.revision, Edit::SubtabPositions { previous: positions.clone(), positions: positions[..1].to_vec() }).is_err());
        assert_eq!(owner.snapshot(), &state);
        let json = serde_json::to_vec(&state).unwrap();
        let mut restored = Authority::from_snapshot(serde_json::from_slice(&json).unwrap()).unwrap();
        restored.regroup(&BTreeSet::from(["t1".into(), "t2".into()]), 3, 4, true, Some((0, 0)), None).unwrap();
        restored.apply(restored.snapshot().revision, Edit::SubtabPositions { previous: positions.clone(), positions: positions[..1].to_vec() }).unwrap();
        assert_eq!(restored.snapshot().subtabs.as_ref().unwrap().address(4), Some((0, 0)));
    }

    #[test]
    fn moving_the_last_pane_to_another_familys_empty_slot_keeps_the_destination_family() {
        let mut owner = Authority::default();
        let windows = [(1, Window::new("t1", [24., 60., 800., 500.])),
                       (2, Window::new("t2", [24., 60., 800., 500.]))];
        owner.reconcile(&windows).unwrap();
        owner.apply(owner.snapshot().revision, Edit::SubtabPositions {
            previous: vec![], positions: vec![[0, 0, 1, 1], [1, 0, 1, 1]],
        }).unwrap();
        owner.regroup(&BTreeSet::from(["t1".into()]), 1, 3, false, Some((1, 1)), None).unwrap();
        assert_eq!(owner.snapshot().subtabs.as_ref().unwrap().families, [vec![Some(2), Some(3)]]);
    }

    #[test]
    fn undo_and_redo_reorder_tab_families_without_reverting_live_slots() {
        let mut owner = Authority::default();
        let mut panes = live(&[1, 2]);
        panes.push((2, Window::new("t3", [24., 60., 800., 500.])));
        owner.reconcile(&panes).unwrap();
        owner.apply(owner.snapshot().revision, Edit::SubtabPositions {
            previous: vec![], positions: vec![[0, 0, 800, 600], [800, 0, 800, 600]],
        }).unwrap();
        owner.apply(owner.snapshot().revision, Edit::Reorder { tabs: vec![2, 1] }).unwrap();
        owner.regroup(&BTreeSet::from(["t1".into()]), 1, 3, false, Some((1, 1)), None).unwrap();

        let undone = owner.apply(owner.snapshot().revision, Edit::Undo).unwrap();
        assert_eq!(undone.order, [1, 2, 3]);
        assert_eq!(undone.subtabs.as_ref().unwrap().families, [vec![Some(1), Some(3)], vec![Some(2)]]);
        let redone = owner.apply(owner.snapshot().revision, Edit::Redo).unwrap();
        assert_eq!(redone.order, [2, 1, 3]);
        assert_eq!(redone.subtabs.as_ref().unwrap().families, [vec![Some(2)], vec![Some(1), Some(3)]]);
    }

    #[test]
    fn closing_tabs_selects_a_surviving_neighbor_in_visual_order() {
        let tabs = |ids: &[u64]| ids.iter().map(|id|
            (*id, Window::new(format!("t{id}"), [24., 60., 800., 500.]))
        ).collect::<Vec<_>>();
        for (active, remaining, expected) in [
            (13, vec![8, 4, 2], Some(4)),
            (2, vec![8, 4, 13], Some(13)),
            (8, vec![4, 13, 2], Some(4)),
            (13, vec![8, 2], Some(8)),
            (13, vec![2], Some(2)),
            (13, vec![4, 13, 2], Some(13)),
            (13, vec![], None),
        ] {
            let mut owner = Authority::default();
            owner.reconcile(&tabs(&[8, 4, 13, 2])).unwrap();
            owner.apply(owner.snapshot().revision, Edit::Reorder { tabs: vec![8, 4, 13, 2] }).unwrap();
            owner.apply(owner.snapshot().revision, Edit::Activate { tab: active }).unwrap();
            owner.reconcile(&tabs(&remaining)).unwrap();
            assert_eq!(owner.snapshot().active, expected, "Closed {active}; remaining {remaining:?}");
            assert_eq!(owner.snapshot().order, remaining);
        }
    }

    #[test]
    fn concurrent_frontends_cannot_overwrite_newer_layout() {
        let mut owner = Authority::default();
        owner.reconcile(&live(&[1, 2])).unwrap();
        let old = owner.snapshot().clone();
        move_pane(&mut owner, 400.);
        assert!(owner.apply(old.revision, Edit::Replace { state: old }).is_err());
        assert_eq!(owner.snapshot().layout.tabs[&1].windows[0].rect[0], 400.);
    }

    #[test]
    fn tagged_wire_edits_roundtrip_numeric_tab_maps() {
        let mut owner = Authority::default();
        owner.reconcile(&live(&[1, 2])).unwrap();
        let mut state = owner.snapshot().clone();
        state.layout.tabs.get_mut(&1).unwrap().windows[0].rect[0] = 425.;
        let wire = serde_json::to_value(Edit::Replace { state }).unwrap();
        let edit: Edit = serde_json::from_value(wire).unwrap();
        owner.apply(owner.snapshot().revision, edit).unwrap();
        assert_eq!(owner.snapshot().layout.tabs[&1].windows[0].rect[0], 425.);
    }
    #[test]
    fn reconnect_and_roundtrip_preserve_floating_placement() {
        let mut owner = Authority::default();
        owner.reconcile(&live(&[1])).unwrap();
        let mut state = owner.snapshot().clone();
        state.layout.tabs.get_mut(&1).unwrap().enabled = false;
        owner.apply(state.revision, Edit::Replace { state }).unwrap();
        move_pane(&mut owner, 350.);
        let bytes = serde_json::to_vec(owner.snapshot()).unwrap();
        let mut restored = Authority::from_snapshot(serde_json::from_slice(&bytes).unwrap()).unwrap();
        assert!(!restored.reconcile(&live(&[1])).unwrap());
        assert_eq!(restored.snapshot(), owner.snapshot());
    }
    #[test]
    fn layout_cannot_import_another_workspaces_surface() {
        let mut owner = Authority::default();
        owner.reconcile(&live(&[1])).unwrap();
        let mut state = owner.snapshot().clone();
        state.layout.tabs.get_mut(&1).unwrap().windows.push(Window::new("t99", [0., 0., 80., 50.]));
        assert!(owner.apply(state.revision, Edit::Replace { state }).is_err());
        assert_eq!(owner.snapshot().layout.tabs[&1].windows.len(), 1);
    }
    #[test]
    fn undo_after_close_never_resurrects_a_session() {
        let mut owner = Authority::default();
        owner.reconcile(&live(&[1, 2])).unwrap();
        move_pane(&mut owner, 350.);
        owner.reconcile(&live(&[1])).unwrap();
        let revision = owner.snapshot().revision;
        owner.apply(revision, Edit::Undo).unwrap();
        assert_eq!(owner.snapshot().layout.tabs[&1].windows.len(), 1);
        assert_eq!(owner.snapshot().layout.tabs[&1].windows[0].rect[0], 24.);
        owner.apply(owner.snapshot().revision, Edit::Redo).unwrap();
        assert_eq!(owner.snapshot().layout.tabs[&1].windows[0].rect[0], 350.);
    }
    #[test]
    fn invalid_order_is_atomic_and_noop_does_not_consume_undo() {
        let mut owner = Authority::default();
        owner.reconcile(&live(&[1])).unwrap();
        let revision = owner.snapshot().revision;
        assert!(owner.apply(revision, Edit::Reorder { tabs: vec![1, 1] }).is_err());
        assert_eq!(owner.snapshot().revision, revision);
        owner.apply(revision, Edit::Activate { tab: 1 }).unwrap();
        assert_eq!(owner.snapshot().revision, revision);
        assert!(owner.apply(revision, Edit::Undo).is_err());
    }

    #[test]
    fn defaults_apply_only_to_future_tabs_and_can_be_undone() {
        let mut owner = Authority::default();
        owner.reconcile(&live(&[1])).unwrap();
        owner.apply(owner.snapshot().revision, Edit::Defaults { enabled: false }).unwrap();
        assert!(owner.snapshot().layout.tabs[&1].enabled);
        let mut panes = live(&[1]);
        panes.push((2, Window::new("t2", [24., 60., 800., 500.])));
        owner.reconcile(&panes).unwrap();
        assert!(!owner.snapshot().layout.tabs[&2].enabled);
        owner.apply(owner.snapshot().revision, Edit::Undo).unwrap();
        assert!(owner.snapshot().layout.default_enabled);
        assert!(owner.snapshot().layout.tabs.contains_key(&2));
    }

    #[test]
    fn undo_skips_edits_to_closed_panes() {
        let mut owner = Authority::default();
        owner.reconcile(&live(&[1, 2])).unwrap();
        move_pane(&mut owner, 350.);
        let mut state = owner.snapshot().clone();
        state.layout.tabs.get_mut(&1).unwrap().windows[1].rect[0] = 700.;
        owner.apply(state.revision, Edit::Replace { state }).unwrap();
        owner.reconcile(&live(&[1])).unwrap();
        owner.apply(owner.snapshot().revision, Edit::Undo).unwrap();
        assert_eq!(owner.snapshot().layout.tabs[&1].windows[0].rect[0], 24.);
    }

    /// The reported shape: physics on, t310 the sole Main tile, nine shown
    /// stashed panes beside it, and stashed t311 (the physics anchor) dropped
    /// off Main while a focus change landed. The drop keeps the focus change
    /// instead of rolling back; a drop onto a pane moved elsewhere still
    /// rolls back whole.
    #[test]
    fn an_off_main_drop_survives_a_focus_change_made_during_the_drag() {
        use crate::layout_ops::rebase;
        use crate::tiling::Node;
        let ids: Vec<u64> = (310..320).collect();
        let mut owner = Authority::default();
        owner.reconcile(&live(&ids)).unwrap();
        let area = owner.snapshot().tabs[&1].area;
        let mut state = owner.snapshot().clone();
        let layout = state.layout.tabs.get_mut(&1).unwrap();
        layout.enabled = true;
        layout.physics = true;
        layout.physics_anchor = Some("t311".into());
        layout.focused = "t310".into();
        layout.tiles = Some(Node::leaf("t310"));
        for (index, window) in layout.windows.iter_mut().enumerate() {
            if window.key == "t310" { continue; }
            window.stashed = true;
            window.rect = [area[0] + area[2] + 100. + 450. * index as f32, 40., 400., 300.];
        }
        owner.apply(state.revision, Edit::Replace { state }).unwrap();
        let seen = owner.snapshot().clone();
        let before = seen.layout.tabs[&1].clone();

        let held = [area[0] + area[2] + 200., area[1] + area[3] + 400., 400., 300.];
        let window = before.window("t311").unwrap().clone();
        let plan = before.preview_pane_drop(1, "t311", vec![window], area, [held[0] + 40., held[1] + 12.],
            &BTreeMap::from([("t311".to_owned(), held)]), false).unwrap();
        let dropped = plan.layout;
        assert_eq!(dropped.window("t311").unwrap().rect, held);
        assert!(dropped.window("t311").unwrap().stashed);

        // Meanwhile the focus moves to the held pane.
        let mut focused = before.clone();
        focused.focused = "t311".into();
        owner.apply(seen.revision, Edit::Tab { tab: 1, layout: focused, settings: None }).unwrap();
        let current = owner.snapshot().clone();
        assert_eq!(current.revision, seen.revision + 1);

        // Committed at the drag's revision, the drop is refused: the pane went back.
        let mut stale = owner.clone();
        let refused = stale.apply(seen.revision, Edit::Tab { tab: 1, layout: dropped.clone(), settings: None });
        assert!(refused.unwrap_err().to_string().contains("revision conflict"));

        let rebased = rebase(&before, &dropped, &current.layout.tabs[&1]).unwrap().expect("no conflicting change");
        owner.apply(current.revision, Edit::Tab { tab: 1, layout: rebased, settings: None }).unwrap();
        let landed = &owner.snapshot().layout.tabs[&1];
        assert_eq!(landed.window("t311").unwrap().rect, held);
        assert!(landed.window("t311").unwrap().stashed);
        assert_eq!(landed.focused, "t311", "the focus change stays");
        assert_eq!(landed.tiles, Some(Node::leaf("t310")));
        assert_eq!(landed.physics_anchor.as_deref(), Some("t311"));

        // Another client moved t311 meanwhile: its move stands and the drop is dropped.
        let mut moved = before.clone();
        moved.window_mut("t311").unwrap().rect[0] += 900.;
        assert!(rebase(&before, &dropped, &moved).unwrap().is_none());
    }

    /// Monitor subtabs cross-family hover-drop with a connected
    /// browser + terminal + hidden companion: the dragged anchor (`c2`) splits
    /// the destination Main tile in half, its floating companion (`t1`) moves
    /// preserving its relative offset from the anchor, and its hidden companion
    /// (`t3`, `shown = false`) accompanies the group while staying hidden with
    /// its stored geometry intact.
    #[test]
    fn cross_family_regroup_preserves_hidden_companion_and_floating_offset() {
        let mut owner = Authority::default();
        let area = [0., 34., 1000., 700.];
        let anchor_src = [60., 80., 400., 300.];
        let companion_src = [500., 140., 360., 260.];
        let hidden_src = [920., 420., 300., 200.];
        let mut hidden = Window::new("t3", hidden_src);
        hidden.shown = false;
        owner
            .reconcile(&[
                (1, Window::new("t1", companion_src)),
                (1, Window::new("c2", anchor_src)),
                (1, hidden),
                (2, Window::new("t4", area)),
            ])
            .unwrap();
        owner
            .apply(
                owner.snapshot().revision,
                Edit::SubtabPositions {
                    previous: vec![],
                    positions: vec![[0, 0, 1000, 700], [1000, 0, 1000, 700]],
                },
            )
            .unwrap();
        let mut state = owner.snapshot().clone();
        state.tabs.get_mut(&2).unwrap().area = area;
        let dest = state.layout.tabs.get_mut(&2).unwrap();
        dest.enabled = true;
        dest.tiles = None;
        owner.apply(state.revision, Edit::Replace { state }).unwrap();

        let anchor_held = [720., 240., 400., 300.];
        let dx = anchor_held[0] - anchor_src[0];
        let dy = anchor_held[1] - anchor_src[1];
        let companion_held = [
            companion_src[0] + dx,
            companion_src[1] + dy,
            companion_src[2],
            companion_src[3],
        ];
        let rel_offset = [
            companion_held[0] - anchor_held[0],
            companion_held[1] - anchor_held[1],
        ];
        let placement = DropPlacement {
            area,
            point: [820., 350.],
            restore_main: false,
            rectangles: BTreeMap::from([
                ("c2".into(), anchor_held),
                ("t1".into(), companion_held),
                ("t3".into(), hidden_src),
            ]),
        };
        let keys = BTreeSet::from(["c2".into(), "t1".into(), "t3".into()]);
        owner
            .regroup(&keys, 1, 2, true, None, Some((&placement, "c2")))
            .unwrap();

        let snap = owner.snapshot();
        assert!(!snap.layout.tabs.contains_key(&1), "emptied source tab retired");
        let mut dest = snap.layout.tabs[&2].clone();
        assert_eq!(dest.focused, "c2");
        let rects = dest.arrange(area);

        // Anchor `c2` splits `t4` horizontally in Main.
        let t4_rect = rects["t4"];
        let c2_rect = rects["c2"];
        assert!((t4_rect[1] - c2_rect[1]).abs() < 1e-2);
        assert!(t4_rect[0] + t4_rect[2] <= c2_rect[0]);

        // Floating companion `t1` keeps its exact relative offset from `c2`.
        let t1_rect = rects["t1"];
        assert!((t1_rect[0] - c2_rect[0] - rel_offset[0]).abs() < 1e-2);
        assert!((t1_rect[1] - c2_rect[1] - rel_offset[1]).abs() < 1e-2);

        // Hidden companion `t3` stays hidden and is never tiled into Main.
        let t3 = dest.window("t3").unwrap();
        assert!(!t3.shown);
        assert!(!dest.tiles.as_ref().unwrap().keys().contains(&"t3".to_owned()));
    }

    #[test]
    fn shared_session_disables_tiling_and_physics_and_persists_canonical_rect_across_reconnect() {
        let mut owner = Authority::default();
        owner.reconcile(&live(&[1])).unwrap();
        let stale = owner.snapshot().clone();
        let initial_revision = stale.revision;
        assert!(stale.layout.tabs[&1].enabled);

        let mut edited = stale.clone();
        let tab = edited.layout.tabs.get_mut(&1).unwrap();
        tab.enabled = false;
        tab.physics = false;
        tab.windows[0].rect = [123.0, 145.0, 640.0, 380.0];
        owner.apply(initial_revision, Edit::Replace { state: edited }).unwrap();
        assert!(owner.snapshot().revision > initial_revision);

        // Stale-revision write is rejected without overwriting the committed layout.
        assert!(owner.apply(initial_revision, Edit::Replace { state: stale }).is_err());

        let bytes = serde_json::to_vec(owner.snapshot()).unwrap();
        let mut reconnected = Authority::from_snapshot(serde_json::from_slice(&bytes).unwrap()).unwrap();
        assert!(!reconnected.reconcile(&live(&[1])).unwrap());
        let saved = &reconnected.snapshot().layout.tabs[&1];
        assert!(!saved.enabled);
        assert!(!saved.physics);
        assert_eq!(saved.windows[0].rect, [123.0, 145.0, 640.0, 380.0]);
    }

    /// World local workspace_state schema contract:
    /// server tab settings omit `world`/`plugin` metadata, and deserializing a
    /// legacy snapshot containing `tabs[*].world` preserves layout without
    /// re-emitting `world`.
    #[test]
    fn workspace_snapshot_omits_world_metadata_and_ignores_legacy_tab_world() {
        let mut owner = Authority::default();
        let panes: Vec<_> = (1..=4)
            .map(|id| (id, Window::new(format!("t{id}"), [24., 60., 800., 500.])))
            .collect();
        owner.reconcile(&panes).unwrap();

        let mut json = serde_json::to_value(owner.snapshot()).unwrap();
        let tabs = json["tabs"].as_object().unwrap();
        assert_eq!(tabs.len(), 4);
        for settings in tabs.values() {
            assert!(settings.get("world").is_none());
            assert!(settings.get("plugin").is_none());
        }

        for settings in json["tabs"].as_object_mut().unwrap().values_mut() {
            settings
                .as_object_mut()
                .unwrap()
                .insert("world".into(), serde_json::json!("flat-2d"));
        }
        let parsed: Snapshot = serde_json::from_value(json).unwrap();
        parsed.validate().unwrap();
        assert_eq!(&parsed, owner.snapshot());

        let roundtrip = serde_json::to_value(&parsed).unwrap();
        for settings in roundtrip["tabs"].as_object().unwrap().values() {
            assert!(settings.get("world").is_none());
            assert!(settings.get("plugin").is_none());
        }
    }

    #[test]
    fn monitor_drop_keeps_the_preview_gap_after_reconcile() {
        let mut owner = Authority::default();
        let area = crate::tiling::AREA;
        let pane = Window::new("t1", [50., 80., 400., 300.]);
        owner.reconcile(&[(1, pane.clone())]).unwrap();
        owner.state.layout.default_gap = Some(17.);
        owner.state.subtabs = Some(Subtabs {
            positions: vec![[0, 0, 1, 1], [1, 0, 1, 1]],
            families: vec![vec![Some(1)]],
        });
        let drop = DropPlacement {
            area, point: [100., 100.], restore_main: false,
            rectangles: BTreeMap::from([("t1".into(), pane.rect)]),
        };
        let preview = owner.snapshot().layout.new_tab_layout()
            .preview_pane_drop(1, "t1", vec![pane], area, drop.point, &drop.rectangles, false).unwrap();
        owner.regroup(&BTreeSet::from(["t1".into()]), 1, 2, false, Some((0, 1)), Some((&drop, "t1"))).unwrap();
        let mut landed = owner.snapshot().layout.tabs[&2].clone();
        assert_eq!(landed.gap, Some(17.));
        assert_eq!(preview.rectangles, landed.arrange(area));
    }

    /// A new tab takes the owner's tiling default; an existing tab keeps its own mode.
    #[test]
    fn regroup_to_new_tab_preserves_owner_tiling_default_and_existing_tab_mode() {
        for enabled in [true, false] {
            let mut owner = Authority::default();
            owner
                .reconcile(&[
                    (1, Window::new("t1", [0., 0., 400., 300.])),
                    (1, Window::new("t2", [420., 0., 400., 300.])),
                ])
                .unwrap();
            let rev = owner.snapshot().revision;
            owner.apply(rev, Edit::Defaults { enabled }).unwrap();
            let mut state = owner.snapshot().clone();
            state.layout.tabs.get_mut(&1).unwrap().enabled = !enabled;
            owner.apply(state.revision, Edit::Replace { state }).unwrap();

            owner
                .regroup(&BTreeSet::from(["t1".into()]), 1, 3, false, None, None)
                .unwrap();
            let after = owner.snapshot();
            assert_eq!(after.layout.tabs[&3].enabled, enabled);
            assert!(after.layout.tabs[&3].window("t1").is_some());
            assert!(after.layout.tabs[&1].window("t2").is_some());
            assert!(after.layout.tabs[&1].window("t1").is_none());
        }

        // A sole pane moving into an existing tiled tab retires its source tab and keeps the destination's layout mode.
        let mut owner = Authority::default();
        owner
            .reconcile(&[
                (1, Window::new("t1", [0., 0., 400., 300.])),
                (2, Window::new("t2", [0., 0., 400., 300.])),
            ])
            .unwrap();
        let mut state = owner.snapshot().clone();
        state.layout.tabs.get_mut(&1).unwrap().enabled = false;
        state.layout.tabs.get_mut(&2).unwrap().enabled = true;
        owner.apply(state.revision, Edit::Replace { state }).unwrap();
        owner
            .regroup(&BTreeSet::from(["t1".into()]), 1, 2, false, None, None)
            .unwrap();
        let after = owner.snapshot();
        assert!(!after.layout.tabs.contains_key(&1));
        assert!(after.layout.tabs[&2].enabled);
        assert!(after.layout.tabs[&2].window("t1").is_some());
        assert!(after.layout.tabs[&2].window("t2").is_some());
    }

    /// Connected group includes incoming muted and transitive edges
    /// (`_pane_group_drop_rectangles`): an anchor-only drop translates every pane in the
    /// moved group by one vector `(150, 310)` while preserving each pane's size and leaving
    /// unrelated panes in the source tab.
    #[test]
    fn regroup_anchor_only_drop_translates_connected_group_by_one_delta() {
        let mut owner = Authority::default();
        let orig = BTreeMap::from([
            ("t1".to_owned(), [-500., 70., 400., 300.]),
            ("t2".to_owned(), [50., 90., 500., 350.]),
            ("t3".to_owned(), [900., 800., 600., 450.]),
        ]);
        owner
            .reconcile(&[
                (1, Window::new("t1", orig["t1"])),
                (1, Window::new("t2", orig["t2"])),
                (1, Window::new("t3", orig["t3"])),
                (1, Window::new("t4", [1600., 0., 400., 300.])),
                (2, Window::new("t9", [0., 0., 400., 300.])),
            ])
            .unwrap();
        let mut state = owner.snapshot().clone();
        for tab in [1, 2] {
            let layout = state.layout.tabs.get_mut(&tab).unwrap();
            layout.enabled = false;
            layout.physics = false;
        }
        owner.apply(state.revision, Edit::Replace { state }).unwrap();

        let area = [0., 0., 1600., 1000.];
        let drop = DropPlacement {
            area,
            point: [250., 430.],
            restore_main: false,
            rectangles: BTreeMap::from([("t2".to_owned(), [200., 400., 500., 350.])]),
        };
        let keys = BTreeSet::from(["t1".into(), "t2".into(), "t3".into()]);
        owner
            .regroup(&keys, 1, 2, true, None, Some((&drop, "t2")))
            .unwrap();
        let after = owner.snapshot();
        assert_eq!(after.layout.tabs[&1].windows.len(), 1);
        assert!(after.layout.tabs[&1].window("t4").is_some());
        let placed = after.layout.tabs[&2].clone().arrange(area);
        for (key, before) in &orig {
            let landed = placed[key];
            assert!((landed[0] - before[0] - 150.).abs() < 1e-3, "{key} x: {landed:?}");
            assert!((landed[1] - before[1] - 310.).abs() < 1e-3, "{key} y: {landed:?}");
            assert_eq!([landed[2], landed[3]], [before[2], before[3]], "{key} size");
        }
    }

    /// Session resume focus:
    /// per-tab focused panes (including secondary tree order and Chromium `c1`)
    /// survive reconciliation, stale or closed active/focused targets fall back
    /// to live entries, empty sessions clear `active`, and `Snapshot::validate`
    /// rejects unknown active/focused references while allowing `active: None`.
    #[test]
    fn reconcile_preserves_active_tab_focused_terminal_or_chromium_and_falls_back_on_stale_state() {
        let pane = |tab: u64, key: &str| (tab, Window::new(key, [24., 60., 800., 500.]));
        let base_live = vec![
            pane(1, "t1"),
            pane(1, "t9"),
            pane(5, "t5"),
            pane(5, "t7"),
        ];
        let mut owner = Authority::default();
        owner.reconcile(&base_live).unwrap();

        let mut edited = owner.snapshot().clone();
        edited.active = Some(5);
        edited.layout.tabs.get_mut(&1).unwrap().focused = "t9".into();
        edited.layout.tabs.get_mut(&5).unwrap().focused = "t7".into();
        owner.apply(edited.revision, Edit::Replace { state: edited }).unwrap();

        // Reconciling with the same membership keeps tab 5 active and each tab's focused pane.
        assert!(!owner.reconcile(&base_live).unwrap());
        assert_eq!(owner.snapshot().active, Some(5));
        assert_eq!(owner.snapshot().layout.tabs[&5].focused, "t7");
        assert_eq!(owner.snapshot().layout.tabs[&1].focused, "t9");

        // Activating tab 1 keeps tab 1's own focused pane and tab 5's remembered focus.
        let rev = owner.snapshot().revision;
        owner.apply(rev, Edit::Activate { tab: 1 }).unwrap();
        assert_eq!(owner.snapshot().active, Some(1));
        assert_eq!(owner.snapshot().layout.tabs[&1].focused, "t9");
        assert_eq!(owner.snapshot().layout.tabs[&5].focused, "t7");

        // A Chromium pane `c1` focused in tab 5 stays focused across reconcile even while tab 1 is active.
        let mut with_browser = base_live.clone();
        with_browser.push(pane(5, "c1"));
        owner.reconcile(&with_browser).unwrap();
        let mut focus_browser = owner.snapshot().clone();
        focus_browser.layout.tabs.get_mut(&5).unwrap().focused = "c1".into();
        owner.apply(focus_browser.revision, Edit::Replace { state: focus_browser }).unwrap();
        assert!(!owner.reconcile(&with_browser).unwrap());
        assert_eq!(owner.snapshot().layout.tabs[&5].focused, "c1");
        assert_eq!(owner.snapshot().active, Some(1));

        // Closing the focused Chromium pane falls back to a live pane in tab 5.
        owner.reconcile(&base_live).unwrap();
        assert_eq!(owner.snapshot().layout.tabs[&5].focused, "t5");

        // Snapshot::validate rejects closed active tabs and empty or cross-tab focused panes,
        // while allowing `active: None` with non-empty tabs (which `reconcile` resolves to the first tab).
        let mut unknown_active = owner.snapshot().clone();
        unknown_active.active = Some(42);
        assert!(unknown_active.validate().is_err());

        let mut empty_focus = owner.snapshot().clone();
        empty_focus.layout.tabs.get_mut(&5).unwrap().focused.clear();
        assert!(empty_focus.validate().is_err());

        let mut foreign_focus = owner.snapshot().clone();
        foreign_focus.layout.tabs.get_mut(&5).unwrap().focused = "t9".into();
        assert!(foreign_focus.validate().is_err());

        let mut null_active = owner.snapshot().clone();
        null_active.active = None;
        null_active.validate().unwrap();
        let mut resumed = Authority::from_snapshot(null_active).unwrap();
        assert!(resumed.reconcile(&base_live).unwrap());
        assert_eq!(resumed.snapshot().active, Some(1));

        // Removing the active tab falls back to the remaining first tab; an empty session clears `active`.
        let rev = owner.snapshot().revision;
        owner.apply(rev, Edit::Activate { tab: 5 }).unwrap();
        owner.reconcile(&[pane(1, "t1"), pane(1, "t9")]).unwrap();
        assert_eq!(owner.snapshot().active, Some(1));
        owner.reconcile(&[]).unwrap();
        assert!(owner.snapshot().tabs.is_empty());
        assert_eq!(owner.snapshot().active, None);

        // Restored focus on a secondary pane (`t1` in `[t2, t1]`) wins over window order until closed.
        let mut secondary = Authority::default();
        let ordered = vec![pane(1, "t2"), pane(1, "t1")];
        secondary.reconcile(&ordered).unwrap();
        let mut keep_t1 = secondary.snapshot().clone();
        keep_t1.layout.tabs.get_mut(&1).unwrap().focused = "t1".into();
        secondary.apply(keep_t1.revision, Edit::Replace { state: keep_t1 }).unwrap();
        assert!(!secondary.reconcile(&ordered).unwrap());
        assert_eq!(secondary.snapshot().layout.tabs[&1].focused, "t1");
        secondary.reconcile(&[pane(1, "t2")]).unwrap();
        assert_eq!(secondary.snapshot().layout.tabs[&1].focused, "t2");
    }

    #[test]
    fn closing_tab_retires_terminal_and_chromium_panes_and_matches_subsequent_topology() {
        let pane = |tab: u64, key: &str, x: f32| (tab, Window::new(key, [x, 0., 400., 600.]));
        let mut owner = Authority::default();
        owner
            .reconcile(&[
                pane(1, "t11", 0.),
                pane(1, "c12", 400.),
                pane(2, "t21", 0.),
                pane(2, "c22", 400.),
            ])
            .unwrap();
        let initial = owner.snapshot().clone();
        assert_eq!(initial.order, vec![1, 2]);

        let surviving = [pane(1, "t11", 0.), pane(1, "c12", 400.)];
        assert!(owner.reconcile(&surviving).unwrap());
        let ack = owner.snapshot().clone();
        assert!(ack.revision > initial.revision);
        ack.validate().unwrap();
        assert_eq!(ack.order, vec![1]);
        assert!(!ack.tabs.contains_key(&2) && !ack.layout.tabs.contains_key(&2));
        let tab1 = &ack.layout.tabs[&1];
        assert!(!tab1.windows.is_empty());
        assert!(tab1.window("t11").is_some() && tab1.window("c12").is_some());
        assert!(tab1.window("t21").is_none() && tab1.window("c22").is_none());

        // Subsequent topology broadcast with the same live membership is a no-op with identical state.
        assert!(!owner.reconcile(&surviving).unwrap());
        assert_eq!(owner.snapshot(), &ack);
    }

    #[test]
    fn regroup_keeps_undo_and_redo_bends_with_live_panes() {
        for (destination, reposition) in [(2, false), (3, false), (2, true), (3, true)] {
            let mut owner = Authority::default();
            let mut panes = live(&[1, 2]);
            if destination == 2 {
                panes.push((1, Window::new("t3", [10., 20., 400., 300.])));
            }
            panes.push((2, Window::new("t4", [30., 40., 400., 300.])));
            owner.reconcile(&panes).unwrap();
            let edge = "t1/send>t2/in";
            for x in [100., 200., 300.] {
                let mut layout = owner.snapshot().layout.tabs[&1].clone();
                layout.graph_visual.routes.insert(edge.into(), vec!["bend".into()]);
                layout.graph_visual.reroutes.insert(
                    "bend".into(),
                    crate::tiling::Reroute { position: [x, 90.] },
                );
                owner.apply(owner.snapshot().revision, Edit::Tab { tab: 1, layout, settings: None }).unwrap();
            }
            // Both history stacks predate the regroup.
            owner.apply(owner.snapshot().revision, Edit::Undo).unwrap();
            let keys = BTreeSet::from(["t1".into(), "t2".into()]);
            let placement = DropPlacement {
                area: [0., 0., 1800., 1200.],
                point: [280., 410.],
                restore_main: false,
                rectangles: BTreeMap::from([("t1".into(), [224., 360., 800., 500.])]),
            };
            let drop = reposition.then_some((&placement, "t1"));
            if destination == 2 && reposition {
                let redo = owner.redo.clone();
                let undo = owner.undo.clone();
                let target = &mut owner.redo.back_mut().unwrap().layout.ensure_tab(2).graph_visual;
                for n in 0..4096 {
                    target.routes.insert(format!("t4/out{n}>t3/in"), vec![]);
                }
                let before = owner.snapshot().clone();
                assert!(owner.regroup(&keys, 1, destination, true, None, drop).is_err());
                assert_eq!(owner.snapshot(), &before);
                assert_eq!(owner.undo, undo);
                owner.redo = redo;
            }
            owner.regroup(&keys, 1, destination, true, None, drop).unwrap();
            let latest = owner.snapshot().layout.tabs[&destination].graph_visual.reroutes["bend"].position;
            for (edit, pos) in [(Edit::Redo, [300., 90.]), (Edit::Undo, latest), (Edit::Undo, [100., 90.])] {
                let state = owner.apply(owner.snapshot().revision, edit).unwrap();
                let tab = &state.layout.tabs[&destination];
                assert!(keys.iter().all(|key| tab.window(key).is_some()));
                assert_eq!(tab.graph_visual.routes[edge], ["bend"]);
                assert_eq!(tab.graph_visual.reroutes["bend"].position, pos);
                if destination == 2 {
                    assert_eq!(state.layout.tabs[&1].graph_visual, GraphVisual::default());
                } else {
                    assert!(!state.layout.tabs.contains_key(&1));
                }
            }
        }
    }

    #[test]
    fn returning_group_keeps_rectangles_and_bends_together_in_history() {
        let edge = "t1/send>t2/in";
        let routed = |mut layout: TabLayout, position| {
            layout.enabled = false;
            layout.physics = false;
            layout.graph_visual.routes.insert(edge.into(), vec!["bend".into()]);
            layout.graph_visual.reroutes.insert("bend".into(), crate::tiling::Reroute { position });
            layout
        };
        let t3 = (1, Window::new("t3", [10., 20., 400., 300.]));
        let mut owner = Authority::default();
        let mut panes = live(&[1, 2]);
        panes.push(t3.clone());
        owner.reconcile(&panes).unwrap();
        let layout = routed(owner.snapshot().layout.tabs[&1].clone(), [100., 90.]);
        owner.apply(owner.snapshot().revision, Edit::Tab { tab: 1, layout, settings: None }).unwrap();
        move_pane(&mut owner, 300.);

        // The group leaves for another session, then returns to tab 1 rearranged.
        let keys = BTreeSet::from(["t1".into(), "t2".into()]);
        owner.regroup(&keys, 1, 4, true, None, None).unwrap();
        owner.reconcile(std::slice::from_ref(&t3)).unwrap();
        let windows = vec![
            Window::new("t1", [700., 500., 400., 300.]),
            Window::new("t2", [1200., 500., 400., 300.]),
        ];
        let mut arriving = vec![t3];
        arriving.extend(windows.iter().cloned().map(|w| (5, w)));
        owner.reconcile(&arriving).unwrap();
        let layout = routed(TabLayout { windows, focused: "t1".into(), ..Default::default() }, [1150., 650.]);
        owner.receive_tab(5, layout, TabSettings::default()).unwrap();
        owner.regroup(&keys, 5, 1, true, None, None).unwrap();

        for saved in owner.undo.iter().chain(&owner.redo) {
            let count = saved.layout.tabs.values().map(|tab| tab.windows.len()).sum::<usize>();
            assert_eq!(count, saved.membership().len(), "one copy of each pane");
        }
        let check = |state: &Snapshot| {
            let tab = &state.layout.tabs[&1];
            assert_eq!(tab.window("t1").unwrap().rect, [700., 500., 400., 300.]);
            assert_eq!(tab.window("t2").unwrap().rect, [1200., 500., 400., 300.]);
            let bend = &tab.graph_visual.routes[edge][0];
            assert_eq!(tab.graph_visual.reroutes[bend].position, [1150., 650.]);
            assert_eq!(tab.graph_visual.reroutes.len(), 1);
        };
        check(owner.snapshot());
        assert!(!owner.undo.is_empty());
        while !owner.undo.is_empty() {
            check(owner.apply(owner.snapshot().revision, Edit::Undo).unwrap());
        }
        assert!(!owner.redo.is_empty());
        while !owner.redo.is_empty() {
            check(owner.apply(owner.snapshot().revision, Edit::Redo).unwrap());
        }
    }

    #[test]
    fn regroup_moves_group_routes_and_cleans_source_tab() {
        let mut owner = Authority::default();
        owner
            .reconcile(&[
                (1, Window::new("t1", [40., 60., 400., 300.])),
                (1, Window::new("t2", [500., 60., 400., 300.])),
                (1, Window::new("t3", [40., 420., 400., 300.])),
                (1, Window::new("t4", [500., 420., 400., 300.])),
                (2, Window::new("t5", [40., 60., 400., 300.])),
                (2, Window::new("t6", [500., 60., 400., 300.])),
            ])
            .unwrap();
        let mut state = owner.snapshot().clone();
        let tab1 = &mut state.layout.tabs.get_mut(&1).unwrap().graph_visual;
        tab1.reroutes.insert("r1".into(), crate::tiling::Reroute { position: [460., 180.] });
        tab1.reroutes.insert("r2".into(), crate::tiling::Reroute { position: [480., 210.] });
        tab1.reroutes.insert("r3".into(), crate::tiling::Reroute { position: [470., 540.] });
        tab1.routes.insert("t1/send>t2/in".into(), vec!["r1".into(), "r2".into()]);
        tab1.routes.insert("t3/send>t4/in".into(), vec!["r3".into()]);
        let tab2 = &mut state.layout.tabs.get_mut(&2).unwrap().graph_visual;
        tab2.reroutes.insert("r4".into(), crate::tiling::Reroute { position: [470., 190.] });
        tab2.routes.insert("t5/send>t6/in".into(), vec!["r4".into()]);
        owner.apply(state.revision, Edit::Replace { state }).unwrap();

        // Moving one connected group leaves only the remaining group's routes in tab 1.
        owner
            .regroup(&BTreeSet::from(["t1".into(), "t2".into()]), 1, 2, true, None, None)
            .unwrap();
        let after = owner.snapshot();
        let src = &after.layout.tabs[&1].graph_visual;
        assert_eq!(src.routes.keys().collect::<Vec<_>>(), ["t3/send>t4/in"]);
        assert_eq!(src.reroutes.keys().collect::<Vec<_>>(), ["r3"]);
        let dst = &after.layout.tabs[&2].graph_visual;
        assert_eq!(dst.routes["t1/send>t2/in"], ["r1", "r2"]);
        assert_eq!(dst.routes["t5/send>t6/in"], ["r4"]);
        assert_eq!(dst.reroutes["r1"].position, [460., 180.]);
        assert_eq!(dst.reroutes["r2"].position, [480., 210.]);
        assert_eq!(dst.reroutes["r4"].position, [470., 190.]);

        // Moving the last group into a new tab preserves its routes when tab 1 retires.
        owner
            .regroup(&BTreeSet::from(["t3".into(), "t4".into()]), 1, 3, true, None, None)
            .unwrap();
        let after = owner.snapshot();
        assert!(!after.layout.tabs.contains_key(&1));
        let fresh = &after.layout.tabs[&3].graph_visual;
        assert_eq!(fresh.routes["t3/send>t4/in"], ["r3"]);
        assert_eq!(fresh.reroutes["r3"].position, [470., 540.]);
    }

    #[test]
    fn regroup_drop_translates_clamps_and_remaps_colliding_reroutes() {
        let mut owner = Authority::default();
        let area = [0., 34., 1000., 700.];
        owner
            .reconcile(&[
                (1, Window::new("t1", [60., 80., 400., 300.])),
                (1, Window::new("t2", [500., 140., 360., 260.])),
                (2, Window::new("t4", [10., 10., 200., 200.])),
                (2, Window::new("t5", [250., 10., 200., 200.])),
                (3, Window::new("t6", area)),
            ])
            .unwrap();
        let mut state = owner.snapshot().clone();
        for tab in [1, 2] {
            let layout = state.layout.tabs.get_mut(&tab).unwrap();
            layout.enabled = false;
            layout.physics = false;
        }
        state.tabs.get_mut(&3).unwrap().area = area;
        let tab3 = state.layout.tabs.get_mut(&3).unwrap();
        tab3.enabled = true;
        tab3.tiles = None;
        let tab1 = &mut state.layout.tabs.get_mut(&1).unwrap().graph_visual;
        tab1.reroutes.insert("bend".into(), crate::tiling::Reroute { position: [480., 220.] });
        tab1.reroutes.insert("far".into(), crate::tiling::Reroute { position: [RECT_LIMIT - 10., 220.] });
        tab1.routes.insert("t1/send>t2/in".into(), vec!["bend".into(), "far".into()]);
        let tab2 = &mut state.layout.tabs.get_mut(&2).unwrap().graph_visual;
        tab2.reroutes.insert("bend".into(), crate::tiling::Reroute { position: [10., 20.] });
        tab2.routes.insert("t4/send>t5/in".into(), vec!["bend".into()]);
        owner.apply(state.revision, Edit::Replace { state }).unwrap();

        let keys = BTreeSet::from(["t1".into(), "t2".into()]);
        let drop_to_floating = DropPlacement {
            area: [0., 34., 1280., 766.],
            point: [300., 410.],
            restore_main: false,
            rectangles: BTreeMap::from([("t1".into(), [260., 380., 400., 300.])]),
        };
        owner
            .regroup(&keys, 1, 2, true, None, Some((&drop_to_floating, "t1")))
            .unwrap();
        let after = owner.snapshot();
        assert!(!after.layout.tabs.contains_key(&1));
        let visual = &after.layout.tabs[&2].graph_visual;
        assert_eq!(visual.routes["t4/send>t5/in"], ["bend"]);
        assert_eq!(visual.reroutes["bend"].position, [10., 20.]);
        let moved_route = &visual.routes["t1/send>t2/in"];
        assert_eq!(moved_route.len(), 2);
        let remapped = moved_route[0].clone();
        assert_ne!(remapped, "bend");
        assert_eq!(moved_route[1], "far");
        assert_eq!(visual.reroutes[&remapped].position, [680., 520.]);
        assert_eq!(visual.reroutes["far"].position, [RECT_LIMIT, 520.]);

        // Dropping into a tiled tab tracks the anchor's snapped landing position, not the raw pointer rect.
        let drop_to_tiled = DropPlacement {
            area,
            point: [820., 350.],
            restore_main: false,
            rectangles: BTreeMap::from([("t1".into(), [720., 240., 400., 300.])]),
        };
        owner
            .regroup(&keys, 2, 3, true, None, Some((&drop_to_tiled, "t1")))
            .unwrap();
        let after = owner.snapshot();
        let tab2_visual = &after.layout.tabs[&2].graph_visual;
        assert_eq!(tab2_visual.routes.keys().collect::<Vec<_>>(), ["t4/send>t5/in"]);
        assert_eq!(tab2_visual.reroutes.keys().collect::<Vec<_>>(), ["bend"]);
        let mut dest = after.layout.tabs[&3].clone();
        let landed_t1 = dest.arrange(area)["t1"];
        assert!((landed_t1[0] - 720.).abs() > 1., "anchor snapped into tiled Main");
        let snapped_bend = dest.graph_visual.reroutes[&remapped].position;
        assert!((snapped_bend[0] - landed_t1[0] - 420.).abs() < 1e-2);
        assert!((snapped_bend[1] - landed_t1[1] - 140.).abs() < 1e-2);
        assert_eq!(dest.graph_visual.routes["t1/send>t2/in"], [remapped.as_str(), "far"]);
    }
}
