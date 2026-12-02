//! Authoritative workspace state, independent of a presentation engine or PTY owner.
//!
//! A frontend may preview edits locally, but commits against a revision. Membership
//! is supplied by the session owner and cannot be changed by a layout replacement.
use crate::tiling::{Rect, TabLayout, Window, Workspace};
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
}
impl Authority {
    pub fn from_snapshot(state: Snapshot) -> Result<Self> {
        state.validate()?;
        Ok(Self { state, ..Self::default() })
    }
    pub fn snapshot(&self) -> &Snapshot { &self.state }

    /// Session creation, close and regroup are the only way to change membership.
    pub fn reconcile(&mut self, live: &[(u64, Window)]) -> Result<bool> {
        let mut next = self.state.clone();
        next.reconcile(live);
        next.validate()?;
        if next == self.state { return Ok(false); }
        next.revision = self.next_revision()?;
        self.state = next;
        Ok(true)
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
        let enabled = next.layout.default_enabled;
        let to = next.layout.tabs.entry(destination).or_insert_with(|| TabLayout { enabled, ..Default::default() });
        if let Some((drop, anchor)) = drop {
            ensure!(drop.rectangles.keys().eq(keys.iter()) && keys.contains(anchor), "Dragged pane group changed");
            let valid = |r: &Rect| r.iter().all(|v| v.is_finite()) && r[2] > 0. && r[3] > 0.;
            ensure!(valid(&drop.area) && drop.rectangles.values().all(valid) && drop.point.iter().all(|v| v.is_finite()), "Invalid drop coordinates");
            next.tabs.entry(destination).or_insert(TabSettings { area: drop.area });
            *to = to.preview_pane_drop(destination, anchor, moved, drop.area, drop.point,
                &drop.rectangles, drop.restore_main)?.layout;
            to.physics_anchor = Some(anchor.to_owned());
        } else {
            to.windows.extend(moved);
            if preserve { to.physics_anchor = keys.first().cloned(); }
        }
        let live: Vec<_> = next.layout.tabs.iter().flat_map(|(id, tab)| tab.windows.iter().cloned().map(move |w| (*id, w))).collect();
        next.reconcile(&live);
        next.validate()?;
        next.revision = self.next_revision()?;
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
            subtabs.families.sort_by_key(|row| {
                next.order.iter().position(|tab| row.contains(&Some(*tab))).unwrap_or(usize::MAX)
            });
        }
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

    fn next_revision(&self) -> Result<u64> {
        self.state.revision.checked_add(1).ok_or_else(|| anyhow::anyhow!("Workspace revision exhausted"))
    }
}
fn push_history(history: &mut VecDeque<Snapshot>, state: Snapshot) {
    if history.len() == HISTORY_LIMIT { history.pop_front(); }
    history.push_back(state);
}

#[cfg(test)]
mod tests {
    use super::*;
    fn live(ids: &[u64]) -> Vec<(u64, Window)> {
        ids.iter().map(|id| (1, Window::new(format!("t{id}"), [24., 60., 800., 500.]))).collect()
    }
    fn move_pane(owner: &mut Authority, x: f32) {
        let mut state = owner.snapshot().clone();
        state.layout.tabs.get_mut(&1).unwrap().windows[0].rect[0] = x;
        owner.apply(state.revision, Edit::Replace { state }).unwrap();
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
}
