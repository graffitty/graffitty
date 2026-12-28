//! Floating panes keep settling their overlaps after every layout refresh,
//! not only during a header drag: the pane being typed in and a held content
//! click stay put while the rest yield. The pane placed last (the physics
//! anchor) yields only to tiles, so nothing stays on top of them.
use super::*;
use graffitty_scene_core::pane_physics::{self, Movable, PanePhysics, Placement, Rectangles};
use graffitty_workspace_core::tiling::TabLayout;
use std::time::{Duration, Instant};

/// The physics tick.
const TICK: Duration = Duration::from_nanos(16_666_667);
/// WorkspaceView._typing_timer: typing pins its pane until 0.8 s of quiet.
const TYPING_QUIET: Duration = Duration::from_millis(800);

#[derive(Default)]
pub(super) struct Settle {
    physics: PanePhysics,
    #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
    pub(super) steps: u64,
    /// Where panes settled, for every tab shown so far. A tab ID is unique
    /// only within its session.
    positions: BTreeMap<(String, u64), graffitty_workspace_core::tiling::SettledPositions>,
    /// The tab the physics state belongs to (WorkspaceView.physics_tab).
    tab: Option<u64>,
    awake: bool,
    clock: Option<Instant>,
    /// The typing pane and when its typing ends (physics_typing).
    typing: Option<(u64, u64, Instant)>,
    /// The panes pinned last frame: a press or release wakes the rest.
    pinned: Vec<String>,
}

/// The panes that may move: floating ones outside Main's tiles, not pinned.
fn movable(layout: &TabLayout, shown: &BTreeMap<String, [f32; 4]>, pinned: &[String]) -> Movable {
    layout
        .windows
        .iter()
        .filter(|w| shown.contains_key(&w.key) && !pinned.contains(&w.key))
        .filter(|w| w.stashed || w.graph_floating || !layout.enabled)
        .map(|w| (w.key.clone(), if w.stashed { Placement::Stashed } else { Placement::Free }))
        .collect()
}

impl Settle {
    /// Keep contacts awake while the docks move Main View. A panel-only
    /// slide after a navigation takeover no longer owns the workspace.
    fn held_by_docks(&mut self, slide: Option<&dock::Slide>) -> bool {
        if slide.is_some_and(|s| s.moves_workspace() || s.hold() != dock::SlideHold::Off) {
            self.clock = None;
            return true;
        }
        false
    }

    fn ticks(&mut self, now: Instant) -> u32 {
        let clock = *self.clock.get_or_insert(now - TICK);
        let ticks = ((now - clock).as_nanos() / TICK.as_nanos()).min(120) as u32;
        self.clock = Some(clock + TICK * ticks);
        ticks
    }


    /// Put panes back where they settled in a new topology of `session`.
    /// Other sessions keep their positions for when they show again.
    pub(super) fn reconcile(&mut self, session: &str, state: &mut Snapshot) {
        self.positions.retain(|(owner, tab), positions| {
            if owner != session { return true; }
            let Some(layout) = state.layout.tabs.get_mut(tab) else { return false };
            positions.reconcile(layout);
            true
        });
        if self.tab.is_some_and(|tab| !state.layout.tabs.contains_key(&tab)) {
            self.leave_tab();
        }
    }

    /// Stop settling the shown tab. Settled positions stay.
    pub(super) fn leave_tab(&mut self) {
        *self = Self { positions: std::mem::take(&mut self.positions), ..Self::default() };
    }

    pub(super) fn forget_session(&mut self, session: &str) {
        self.positions.retain(|(owner, _), _| owner != session);
    }

    /// WorkspaceView.wake_pane_physics.
    pub(super) fn wake(&mut self) {
        self.awake = true;
    }

    /// WorkspaceView._typing_started: the typed pane stays put until typing pauses.
    pub(super) fn typed(&mut self, tab: Option<u64>, id: u64) {
        if let Some(tab) = tab {
            self.typing = Some((tab, id, Instant::now() + TYPING_QUIET));
        }
    }
}

impl Desktop {
    /// One frame of settling; true while panes still move.
    pub(super) fn advance_pane_settle(&mut self) -> bool {
        let now = Instant::now();
        // _typing_finished: the pane is free again, and its tab change ends it too.
        if self.settle.typing.is_some_and(|(tab, _, until)| until <= now || self.tab != Some(tab)) {
            self.settle.typing = None;
            self.settle.awake = true;
        }
        let Some(tab) = self.tab else { return false };
        if self.settle.tab != Some(tab) {
            self.settle.tab = Some(tab);
            self.settle.physics.reset();
            self.settle.awake = true;
        }
        let Some(layout) = self.state.layout.tabs.get(&tab) else { return false };
        let mut pinned: Vec<String> = Vec::new();
        if let Some((_, id, _)) = self.settle.typing {
            pinned.push(pane_id::address(id));
        }
        if let Some((id, _, _)) = self.local_mouse {
            pinned.push(pane_id::address(id));
        }
        let anchor = layout.physics_anchor.clone().filter(|a| self.pane_rects.contains_key(a));
        // Tiles never move, so a pane placed over them has to.
        if let Some(anchor) = anchor.clone().filter(|_| !layout.enabled) {
            pinned.push(anchor);
        }
        if pinned != self.settle.pinned {
            self.settle.pinned = pinned.clone();
            self.settle.awake = true;
        }
        if !layout.physics {
            self.settle.physics.reset();
            self.settle.clock = None;
            return false;
        }
        if !self.settle.awake {
            self.settle.clock = None;
            return false;
        }
        if self.settle.held_by_docks(self.docks.slide.as_ref()) {
            // The slide can retire later in this paint. Keep the next tick
            // scheduled even if no other animation needs another frame.
            return true;
        }
        // Drags, transfers and switch flights own the whole layout meanwhile.
        if self.geometry.is_some() || self.pending_drop.is_some() || self.drop_motion.is_some()
            || self.fit_motion.as_ref().is_some_and(|motion| motion.is_held())
            || self.session_flight.is_some()
            || self.departure.is_some() || self.arriving.is_some()
        {
            // Still awake: the next frame after they finish carries on.
            self.settle.clock = None;
            return false;
        }
        let movable = movable(layout, &self.pane_rects, &pinned);
        let area = self.state.tabs.get(&tab).map(|t| t.area).unwrap_or_default();
        let ticks = self.settle.ticks(now);
        if ticks == 0 {
            return true;
        }
        let overview = self.overview_shown();
        let to_rect = |[x, y, w, h]: [f32; 4]| pane_physics::Rect { position: [x, y].into(), size: [w, h].into() };
        let area = to_rect(area);
        let mut world: Rectangles = self.pane_rects.iter().map(|(k, r)| (k.clone(), to_rect(*r))).collect();
        self.settle.physics.hold(anchor.as_deref());
        for _ in 0..ticks {
            #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
            { self.settle.steps += 1; }
            world = self.settle.physics.step(&world, &movable, area, 1. / 60., |_, r| {
                pane_physics::constrain_floating(r, area, overview, pane_physics::DEFAULT_CONTROLS)
            });
            if self.settle.physics.sleeping() {
                break;
            }
        }
        // Remember the server placement before applying local physics.
        let layout = self.state.layout.tabs.get_mut(&tab).expect("shown tab");
        let positions = self.settle.positions.entry((self.workspace.clone(), tab)).or_default();
        for key in movable.keys() {
            let r = world[key.as_str()];
            let rect = [r.position.x, r.position.y, r.size.x, r.size.y];
            if self.pane_rects.get(key) != Some(&rect) {
                self.pane_rects.insert(key.clone(), rect);
                if let Some(window) = layout.windows.iter_mut().find(|w| w.key == *key) {
                    positions.move_to(window, rect);
                }
            }
        }
        if self.settle.physics.sleeping() {
            self.settle.awake = false;
            self.settle.clock = None;
        }
        self.settle.awake
    }
}

#[cfg(test)]
mod tests {
    use super::movable;
    use graffitty_scene_core::pane_physics::Placement;
    use graffitty_workspace_core::tiling::{TabLayout, Window};
    use std::collections::BTreeMap;

    #[test]
    fn dock_motion_pauses_contacts_without_accumulating_catch_up_ticks() {
        use super::{Settle, Instant, TICK, dock::{Slide, SlideStart, SlideHold}};
        let mut settle = Settle::default();
        settle.wake();
        let now = Instant::now();
        assert_eq!(settle.ticks(now), 1);
        let mut slide = Slide::new(true, SlideStart::Shown, SlideHold::Capture, true);
        assert!(settle.held_by_docks(Some(&slide)));
        slide.set_hold(SlideHold::Off);
        assert!(settle.held_by_docks(Some(&slide)));
        assert!(settle.awake);
        assert!(!settle.held_by_docks(None));
        assert_eq!(settle.ticks(now + TICK * 30), 1);
        slide.set_hold(SlideHold::Wait);
        slide.release_workspace();
        assert!(settle.held_by_docks(Some(&slide)));
        slide.set_hold(SlideHold::Off);
        assert!(!settle.held_by_docks(Some(&slide)));
        assert_eq!(settle.ticks(now + TICK * 32), 1);
    }

    #[test]
    fn settled_panes_stay_put_across_tabs_and_sessions() {
        use super::{Settle, Snapshot};
        use graffitty_scene_core::pane_physics::{self, PanePhysics, Rect, Rectangles};
        let area = Rect { position: [0., 0.].into(), size: [4000., 3000.].into() };
        let server = |tabs: &[u64]| {
            let mut state = Snapshot::default();
            for tab in tabs {
                state.layout.tabs.insert(*tab, TabLayout {
                    enabled: false,
                    physics: true,
                    windows: vec![Window::new("t1", [200., 200., 360., 240.]), Window::new("t2", [300., 400., 360., 240.])],
                    ..Default::default()
                });
            }
            state
        };
        let shown = |state: &Snapshot| -> BTreeMap<String, [f32; 4]> {
            state.layout.tabs[&1].windows.iter().map(|w| (w.key.clone(), w.rect)).collect()
        };
        let settled = |state: &Snapshot| -> BTreeMap<String, [f32; 4]> {
            let start = shown(state);
            let free = movable(&state.layout.tabs[&1], &start, &[]);
            let mut world: Rectangles = start.iter()
                .map(|(k, [x, y, w, h])| (k.clone(), Rect { position: [*x, *y].into(), size: [*w, *h].into() })).collect();
            let mut physics = PanePhysics::default();
            for _ in 0..600 {
                world = physics.step(&world, &free, area, 1. / 60., |_, r| {
                    pane_physics::constrain_floating(r, area, true, pane_physics::DEFAULT_CONTROLS)
                });
                if physics.sleeping() { break; }
            }
            assert!(physics.sleeping());
            world.into_iter().map(|(k, r)| (k, [r.position.x, r.position.y, r.size.x, r.size.y])).collect()
        };

        let mut settle = Settle { tab: Some(1), ..Default::default() };
        let mut state = server(&[1, 2]);
        let placed = shown(&state);
        let rests = settled(&state);
        assert_ne!(rests, placed);
        let positions = settle.positions.entry(("work".into(), 1)).or_default();
        for window in &mut state.layout.tabs.get_mut(&1).unwrap().windows {
            positions.move_to(window, rests[&window.key]);
        }

        // Another tab, then another session whose tab has the same ID.
        settle.tab = Some(2);
        let mut state = server(&[1, 2]);
        settle.reconcile("work", &mut state);
        assert_eq!(shown(&state), rests);
        settle.leave_tab();
        let mut other = server(&[1]);
        settle.reconcile("home", &mut other);
        assert_eq!(shown(&other), placed);

        // Back again: nothing moves, and physics has nothing left to push.
        settle.leave_tab();
        let mut state = server(&[1, 2]);
        settle.reconcile("work", &mut state);
        assert_eq!(shown(&state), rests);
        assert_eq!(settled(&state), rests);

        // A pane somebody moved meanwhile takes its new place.
        let mut state = server(&[1]);
        state.layout.tabs.get_mut(&1).unwrap().windows[1].rect[0] = 900.;
        settle.reconcile("work", &mut state);
        assert_eq!(shown(&state)["t2"][0], 900.);

        // Closed tabs and sessions leave nothing behind.
        settle.reconcile("work", &mut server(&[2]));
        assert!(settle.positions.is_empty());
        settle.positions.entry(("work".into(), 1)).or_default();
        settle.forget_session("work");
        assert!(settle.positions.is_empty());
    }

    #[test]
    fn tiles_and_pinned_panes_stay_put() {
        let mut stashed = Window::new("t2", [900., 0., 300., 200.]);
        stashed.stashed = true;
        let layout = TabLayout {
            enabled: true,
            windows: vec![Window::new("t1", [0., 0., 300., 200.]), stashed, Window::new("t3", [0., 0., 300., 200.])],
            ..Default::default()
        };
        let shown: BTreeMap<String, [f32; 4]> = ["t1", "t2", "t3"].map(|k| (k.to_owned(), [0.; 4])).into();
        let free = movable(&layout, &shown, &[]);
        assert_eq!(free.keys().collect::<Vec<_>>(), ["t2"]);
        assert_eq!(free["t2"], Placement::Stashed);
        assert!(movable(&layout, &shown, &["t2".to_owned()]).is_empty());
        // Without tiling every shown pane floats.
        let floating = TabLayout { enabled: false, ..layout };
        assert_eq!(movable(&floating, &shown, &["t1".to_owned()]).len(), 2);
    }

    #[test]
    fn a_new_lower_neighbor_separates_vertically_without_moving_the_source() {
        use graffitty_scene_core::pane_physics::{self, PanePhysics, Rect, Rectangles};
        use graffitty_workspace_core::tiling::Axis;
        let area = [0., 0., 4000., 3000.];
        let source = [200., 200., 360., 240.];
        let mut layout = TabLayout {
            enabled: false,
            physics: true,
            focused: "t1".into(),
            windows: vec![Window::new("t1", source)],
            ..Default::default()
        };
        layout.add_neighbor("t1", "t2", Axis::Vertical, false, area).unwrap();
        assert_eq!(layout.physics_anchor.as_deref(), Some("t1"));
        let shown: BTreeMap<_, _> = layout.windows.iter().map(|w| (w.key.clone(), w.rect)).collect();
        assert_eq!(shown["t2"], [200., 400., 360., 240.]);
        let free = movable(&layout, &shown, &[layout.physics_anchor.clone().unwrap()]);
        let rect = |[x, y, w, h]: [f32; 4]| Rect { position: [x, y].into(), size: [w, h].into() };
        let mut world: Rectangles = shown.iter().map(|(key, r)| (key.clone(), rect(*r))).collect();
        let mut physics = PanePhysics::default();
        for frame in 1..=180 {
            world = physics.step(&world, &free, rect(area), 1. / 60., |_, r| {
                pane_physics::constrain_floating(r, rect(area), true, pane_physics::DEFAULT_CONTROLS)
            });
            assert_eq!(world["t1"], rect(source));
            if frame == 48 || frame == 180 {
                assert!(world["t2"].position.y >= world["t1"].end().y);
                assert!((world["t2"].position.x - source[0]).abs() < 1.);
            }
        }
    }

    #[test]
    fn add_neighbor_floating_and_stashed_settle_right_and_survive_reconcile() {
        use graffitty_scene_core::pane_physics::{self, PanePhysics, Rect, Rectangles};
        use graffitty_workspace_core::tiling::{Axis, SettledPositions};

        let area = [0., 0., 1200., 800.];
        let to_rect = |[x, y, w, h]: [f32; 4]| Rect { position: [x, y].into(), size: [w, h].into() };
        let area_rect = to_rect(area);

        // Floating tab in Overview: add_neighbor overlaps on the right, physics separates,
        // and SettledPositions::reconcile keeps the settled placement across a repeated snapshot.
        let before = [100., 100., 360., 240.];
        let mut layout = TabLayout {
            enabled: false,
            physics: true,
            focused: "t1".into(),
            windows: vec![Window::new("t1", before)],
            ..Default::default()
        };
        layout.add_neighbor("t1", "t2", Axis::Horizontal, false, area).unwrap();
        assert_eq!(layout.physics_anchor.as_deref(), Some("t1"));
        let start = layout.window("t2").unwrap().rect;
        assert!(start[0] > before[0] && start[0] < before[0] + before[2]);
        let server_snapshot = layout.clone();

        let shown: BTreeMap<String, [f32; 4]> = layout.windows.iter().map(|w| (w.key.clone(), w.rect)).collect();
        let pinned = vec![layout.physics_anchor.clone().unwrap()];
        let free = movable(&layout, &shown, &pinned);
        assert_eq!(free.keys().collect::<Vec<_>>(), ["t2"]);
        assert_eq!(free["t2"], Placement::Free);

        let mut world: Rectangles = shown.iter().map(|(k, r)| (k.clone(), to_rect(*r))).collect();
        let mut physics = PanePhysics::default();
        for _ in 0..180 {
            world = physics.step(&world, &free, area_rect, 1. / 60., |_, r| {
                pane_physics::constrain_floating(r, area_rect, true, pane_physics::DEFAULT_CONTROLS)
            });
        }
        let settled_rect = {
            let r = world["t2"];
            [r.position.x, r.position.y, r.size.x, r.size.y]
        };
        assert_eq!(world["t1"], to_rect(before));
        assert!(settled_rect[0] >= before[0] + before[2]);
        assert!((settled_rect[1] - start[1]).abs() < 1.0);

        let mut settled = SettledPositions::default();
        settled.move_to(layout.window_mut("t2").unwrap(), settled_rect);
        let mut repeated = server_snapshot;
        settled.reconcile(&mut repeated);
        assert_eq!(repeated.window("t1").unwrap().rect, before);
        assert_eq!(repeated.window("t2").unwrap().rect, settled_rect);

        // Tiled tab with a stashed source outside Main right edge.
        let stashed_before = [area[0] + area[2] + 100., 100., 360., 240.];
        let mut source = Window::new("t1", stashed_before);
        source.stashed = true;
        let mut tiled = TabLayout {
            enabled: true,
            physics: true,
            focused: "t1".into(),
            windows: vec![source],
            ..Default::default()
        };
        tiled.add_neighbor("t1", "t2", Axis::Horizontal, false, area).unwrap();
        assert!(tiled.window("t2").unwrap().stashed);
        assert_eq!(tiled.physics_anchor.as_deref(), Some("t1"));
        let stashed_start = tiled.window("t2").unwrap().rect;
        let stashed_snapshot = tiled.clone();

        let shown: BTreeMap<String, [f32; 4]> = tiled.windows.iter().map(|w| (w.key.clone(), w.rect)).collect();
        let pinned = vec![tiled.physics_anchor.clone().unwrap()];
        let free = movable(&tiled, &shown, &pinned);
        assert_eq!(free.keys().collect::<Vec<_>>(), ["t2"]);
        assert_eq!(free["t2"], Placement::Stashed);

        let mut world: Rectangles = shown.iter().map(|(k, r)| (k.clone(), to_rect(*r))).collect();
        let mut stashed_physics = PanePhysics::default();
        for _ in 0..48 {
            world = stashed_physics.step(&world, &free, area_rect, 1. / 60., |_, r| r);
        }
        let moved = {
            let r = world["t2"];
            [r.position.x, r.position.y, r.size.x, r.size.y]
        };
        assert_eq!(world["t1"], to_rect(stashed_before));
        assert!(moved[0] > stashed_start[0]);
        assert!((moved[1] - stashed_start[1]).abs() < 1.0);

        let mut stashed_settled = SettledPositions::default();
        stashed_settled.move_to(tiled.window_mut("t2").unwrap(), moved);
        let mut repeated = stashed_snapshot;
        stashed_settled.reconcile(&mut repeated);
        assert_eq!(repeated.window("t1").unwrap().rect, stashed_before);
        assert_eq!(repeated.window("t2").unwrap().rect, moved);
    }

    #[test]
    fn graph_floating_companion_yields_to_destination_tile_while_anchor_stays_put() {
        use graffitty_scene_core::pane_physics::{self, PanePhysics, Rect, Rectangles};
        use graffitty_workspace_core::tiling::{Node, SettledPositions};

        let area = [0., 0., 1200., 800.];
        let to_rect = |[x, y, w, h]: [f32; 4]| Rect { position: [x, y].into(), size: [w, h].into() };
        let overlap_area = |a: [f32; 4], b: [f32; 4]| -> f32 {
            let w = (a[0] + a[2]).min(b[0] + b[2]) - a[0].max(b[0]);
            let h = (a[1] + a[3]).min(b[1] + b[3]) - a[1].max(b[1]);
            w.max(0.) * h.max(0.)
        };

        let anchor_rect = [400., 280., 400., 300.];
        let companion_start = [970., 420., 420., 320.];
        let mut anchor = Window::new("t1", anchor_rect);
        anchor.graph_floating = true;
        let mut companion = Window::new("t2", companion_start);
        companion.graph_floating = true;
        let dest_tile = Window::new("t3", area);

        let mut layout = TabLayout {
            enabled: true,
            physics: true,
            physics_anchor: Some("t1".into()),
            focused: "t1".into(),
            tiles: Some(Node::leaf("t3")),
            windows: vec![dest_tile, anchor, companion],
            ..Default::default()
        };
        let arranged = layout.arrange(area);
        let tile_rect = arranged["t3"];
        let initial_overlap = overlap_area(companion_start, tile_rect);
        assert!(initial_overlap > 0., "fixture companion must overlap the destination tile");

        let pinned = vec![layout.physics_anchor.clone().unwrap()];
        let free = movable(&layout, &arranged, &pinned);
        assert_eq!(free.keys().collect::<Vec<_>>(), ["t2"]);
        assert_eq!(free["t2"], Placement::Free);

        let area_rect = to_rect(area);
        let mut world: Rectangles = arranged.iter().map(|(k, r)| (k.clone(), to_rect(*r))).collect();
        let mut physics = PanePhysics::default();
        for _ in 0..180 {
            world = physics.step(&world, &free, area_rect, 1. / 60., |_, r| {
                pane_physics::constrain_floating(r, area_rect, true, pane_physics::DEFAULT_CONTROLS)
            });
        }
        let landed = {
            let r = world["t2"];
            [r.position.x, r.position.y, r.size.x, r.size.y]
        };
        assert_eq!(world["t1"], to_rect(anchor_rect), "dragged anchor stays at its preview rect");
        assert_eq!(world["t3"], to_rect(tile_rect), "destination tile stays fixed");
        assert!(
            (landed[2] - companion_start[2]).abs() < 1e-3 && (landed[3] - companion_start[3]).abs() < 1e-3,
            "physics preserves carried companion size: {landed:?}"
        );
        assert!(
            overlap_area(landed, tile_rect) < initial_overlap,
            "carried companion must reduce overlap with destination tile: {} vs {initial_overlap}",
            overlap_area(landed, tile_rect)
        );

        let snapshot = layout.clone();
        let mut settled = SettledPositions::default();
        settled.move_to(layout.window_mut("t2").unwrap(), landed);
        let mut repeated = snapshot;
        settled.reconcile(&mut repeated);
        assert_eq!(repeated.window("t1").unwrap().rect, anchor_rect);
        assert_eq!(repeated.window("t2").unwrap().rect, landed);
    }
}
