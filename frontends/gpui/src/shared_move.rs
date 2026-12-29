//! Panes and graph reroute bends another client or the server moved ease in
//! from their old place over 0.15 s (cubic ease-out); wires and links
//! follow them.
use super::*;
use graffitty_scene_core::pane_zoom::PanePose;
use graffitty_workspace_core::tiling::TabLayout;
use std::time::Instant;
use graffitty_scene_core::{glam::{Affine2, Vec2}, pane_frame::{PaneFrame, PaneSample}};

#[derive(Default)]
pub(super) struct LiveScene {
    pub tab: Option<u64>,
    pub area: [f32; 4],
    pub frame: PaneFrame<u64>,
    pub headers: std::cell::OnceCell<std::collections::BTreeSet<String>>,
    /// Covered Main View tiles as shown. They take no pointer, so they stay
    /// out of `frame`, but a moved Expand starts their sheets from here.
    pub covered: BTreeMap<u64, [f32; 4]>,
}

impl LiveScene {
    /// Where pane `id` was shown in this capture, covered or not.
    pub fn shown(&self, id: u64) -> Option<[f32; 4]> {
        self.frame.sample(id).map(PaneSample::bounds).or_else(|| self.covered.get(&id).copied())
    }
}

const DURATION: f32 = 0.15;

/// The shown tab's pane offsets, old minus new position, fading to zero.
pub(super) struct SharedMove {
    tab: u64,
    offsets: BTreeMap<String, [f32; 2]>,
    /// Each moved reroute's offset (GraphWorkspaceTools.remote_offsets).
    bends: BTreeMap<String, [f32; 2]>,
    started: Instant,
    weight: f32,
}

/// Each reroute in both `old` and `new` whose bend moved, by how much.
fn bends(old: &TabLayout, new: &TabLayout) -> BTreeMap<String, [f32; 2]> {
    old.graph_visual.reroutes.iter()
        .filter_map(|(id, before)| {
            let after = new.graph_visual.reroutes.get(id)?;
            let delta = [before.position[0] - after.position[0], before.position[1] - after.position[1]];
            (delta != [0., 0.]).then(|| (id.clone(), delta))
        })
        .collect()
}

/// Each `shown` pane whose window moved between `old` and `new`, by how much.
fn offsets<'a>(old: &TabLayout, new: &TabLayout, shown: impl IntoIterator<Item = &'a String>) -> BTreeMap<String, [f32; 2]> {
    shown
        .into_iter()
        .filter_map(|key| {
            let (from, to) = (old.window(key)?.rect, new.window(key)?.rect);
            let delta = [from[0] - to[0], from[1] - to[1]];
            (delta[0] * delta[0] + delta[1] * delta[1] > 0.01).then(|| (key.clone(), delta))
        })
        .collect()
}

/// The tween's 1 → 0 weight `elapsed` seconds in; None once it ends.
fn weight(elapsed: f32) -> Option<f32> {
    let t = elapsed / DURATION;
    (t < 1.).then(|| (1. - t).powi(3))
}

/// The frame's tile map (`Desktop::tile_slide`) when it is for `tab`
/// showing `area`: another tab with the same Main area (after a switch,
/// before the next frame computes its own) shows its rects as laid out.
fn tile_slide_for(
    stored: Option<&(u64, [f32; 4], graffitty_workspace_core::tile_slide::TileSlide)>,
    tab: Option<u64>,
    area: [f32; 4],
) -> Option<&graffitty_workspace_core::tile_slide::TileSlide> {
    stored.filter(|(for_tab, at, _)| Some(*for_tab) == tab && *at == area).map(|(_, _, slide)| slide)
}

impl Desktop {
    /// The shown tab's layout before a topology, unless this client is
    /// moving or dropping a pane itself.
    pub(super) fn shared_move_origin(&self) -> Option<(u64, TabLayout)> {
        if self.geometry.is_some() || self.pending_drop.is_some() || self.drop_motion.is_some() || !self.workspace_topology_ready {
            return None;
        }
        let tab = self.tab?;
        Some((tab, self.state.layout.tabs.get(&tab)?.clone()))
    }

    /// After the topology is shown: ease the panes that moved on the same tab.
    pub(super) fn begin_shared_move(&mut self, origin: Option<(u64, TabLayout)>) {
        let Some((tab, old)) = origin.filter(|(tab, _)| self.tab == Some(*tab) && self.workspace_topology_ready) else {
            return;
        };
        let Some(new) = self.state.layout.tabs.get(&tab) else { return };
        let offsets = offsets(&old, new, self.pane_rects.keys());
        let bends = bends(&old, new);
        if !offsets.is_empty() || !bends.is_empty() {
            self.shared_move = Some(SharedMove { tab, offsets, bends, started: Instant::now(), weight: 1. });
        }
    }

    /// Where `key` is drawn this frame.
    pub(super) fn shared_move_at(&self, key: &str, at: [f32; 2]) -> [f32; 2] {
        self.shared_offset(at, |m| m.offsets.get(key))
    }

    /// Pane `key`'s rectangle as drawn this frame.
    pub(crate) fn shared_move_rect(&self, key: &str, [x, y, w, h]: [f32; 4]) -> [f32; 4] {
        let [x, y] = self.shared_move_at(key, [x, y]);
        [x, y, w, h]
    }

    /// Sample animated pane geometry once, after layout and before graph and pane paint.
    pub(super) fn capture_pane_scene(&mut self, area: Option<[f32; 4]>) {
        let Some(area) = area else {
            self.pane_scene = LiveScene::default();
            return;
        };
        let mut scene = std::mem::take(&mut self.pane_scene);
        scene.tab = self.tab;
        scene.area = area;
        scene.covered.clear();
        let covered = &mut scene.covered;
        if scene.frame.update(self.displayed_pane_order().filter_map(|SessionId(id)| {
            let key = pane_id::address(id);
            let rest = *self.pane_rects.get(&key)?;
            let PanePose { rect: shown, scale, .. } = self.sample_pane(id, &key, rest, area);
            if self.covered_tile(&key) {
                covered.insert(id, [shown[0], shown[1], rest[2] * scale, rest[3] * scale]);
                return None;
            }
            Some(PaneSample {
                key: id, z: 0,
                size: Vec2::new(rest[2], rest[3]),
                transform: Affine2::from_cols(Vec2::X * scale, Vec2::Y * scale, Vec2::new(shown[0], shown[1])),
            })
        })) {
            scene.headers.take();
        }
        self.pane_scene = scene;
    }

    pub(super) fn sample_pane(&self, id: u64, key: &str, rect: [f32; 4], area: [f32; 4]) -> PanePose {
        // A held pane follows the pointer alone, at its own size.
        if self.geometry.as_ref().is_some_and(|drag| drag.has_moved() && drag.moving_pane() == Some(id)) { return PanePose::new(rect, None, 1.); }
        let rect = self.shared_move_rect(key, rect);
        if self.expansion.raised() == Some(id) || !self.typing_pane.animating(id) { return PanePose::new(rect, None, 1.); }
        let bounds = self.tab.and_then(|tab| self.state.layout.tabs.get(&tab))
            .filter(|layout| layout.enabled && layout.window(key).is_some_and(|w| w.in_main()))
            .map(|layout| layout.inner_area(area));
        self.typing_pane.visual(id, rect, bounds, typing_pane::amount(&self.settings.settings))
    }

    /// A pane's rect as drawn this frame and its content's magnification.
    /// During a dock slide in Main View the rect is the tile as
    /// [`Self::tile_slide`] shows it; content stays at its laid-out size,
    /// anchored at the rect's top-left.
    pub(super) fn displayed_pose(&self, key: &str, rect: [f32; 4], area: [f32; 4]) -> ([f32; 4], f32) {
        let (shown, factor) = self.posed(key, rect, area);
        let Some(slide) = self.tile_slide(area) else { return (shown, factor) };
        let tiled = self.tab.and_then(|tab| self.state.layout.tabs.get(&tab))
            .is_some_and(|layout| layout.enabled && layout.window(key).is_some_and(|w| w.in_main()));
        (if tiled { slide.tile(shown) } else { slide.floating(shown) }, factor)
    }

    /// A pane's rect as drawn this frame before any dock slide's tile map
    /// ([`Self::tile_slide`]): shared moves and typing zoom only. Graph routes
    /// plan on it; the drawn wires then map through the slide.
    pub(crate) fn laid_out_pane_rect(&self, key: &str, rect: [f32; 4], area: [f32; 4]) -> [f32; 4] {
        self.posed(key, rect, area).0
    }

    /// [`Self::laid_out_pane_rect`] with its content's magnification.
    pub(crate) fn laid_out_pane_pose(&self, key: &str, rect: [f32; 4], area: [f32; 4]) -> ([f32; 4], f32) {
        self.posed(key, rect, area)
    }

    fn posed(&self, key: &str, rect: [f32; 4], area: [f32; 4]) -> ([f32; 4], f32) {
        let Some(id) = pane_id::parse(key) else { return (self.shared_move_rect(key, rect), 1.) };
        if self.pane_scene.tab == self.tab && self.pane_scene.area == area
            && let Some(sample) = self.pane_scene.frame.sample(id)
            && sample.size == Vec2::new(rect[2], rect[3])
        {
            return (sample.bounds(), sample.transform.matrix2.x_axis.x);
        }
        let pose = self.sample_pane(id, key, rect, area);
        (pose.rect, pose.scale)
    }

    /// This frame's map of Main View's tiles while the docks slide, when it
    /// moves anything and `area` (canvas) is the live tab's: tiles via
    /// `tile`, floating windows via `floating`, points inside the tiles
    /// (graph bends, reroutes) via `point`. Panes and their ports from
    /// [`Self::displayed_pose`] / `displayed_pane_rect` are already mapped.
    pub(crate) fn tile_slide(&self, area: [f32; 4]) -> Option<&graffitty_workspace_core::tile_slide::TileSlide> {
        tile_slide_for(self.tile_slide.as_ref(), self.tab, area)
    }

    pub(crate) fn displayed_pane_rect(&self, key: &str, rect: [f32; 4], area: [f32; 4]) -> [f32; 4] {
        self.displayed_pose(key, rect, area).0
    }

    /// Reroute `id`'s bend as drawn this frame.
    pub(crate) fn shared_move_bend(&self, id: &str, at: [f32; 2]) -> [f32; 2] {
        self.shared_offset(at, |m| m.bends.get(id))
    }

    fn shared_offset(&self, [x, y]: [f32; 2], delta: impl Fn(&SharedMove) -> Option<&[f32; 2]>) -> [f32; 2] {
        let Some(motion) = self.shared_move.as_ref().filter(|m| self.tab == Some(m.tab)) else {
            return [x, y];
        };
        let Some(delta) = delta(motion) else {
            return [x, y];
        };
        [x + delta[0] * motion.weight, y + delta[1] * motion.weight]
    }

    /// True while the ease runs; it ends with the tween or a tab change.
    pub(super) fn advance_shared_move(&mut self) -> bool {
        let running = self.shared_move.as_mut().is_some_and(|m| {
            let Some(w) = weight(m.started.elapsed().as_secs_f32()) else { return false };
            m.weight = w;
            self.tab == Some(m.tab)
        });
        if !running {
            self.shared_move = None;
        }
        running
    }
}

#[cfg(test)]
mod tests {
    use super::{bends, offsets, tile_slide_for, weight};
    use graffitty_workspace_core::tiling::{TabLayout, Window};

    /// t286: the map stayed until the next frame after a tab switch, and
    /// tabs share Main's area, so the new tab's panes read the old map.
    #[test]
    fn a_tile_map_serves_only_its_tab_and_area() {
        use graffitty_workspace_core::tile_slide::TileSlide;
        let (area, wider) = ([308., 42., 973., 723.], [308., 42., 1239., 754.]);
        let slide = TileSlide::new(area, wider, [[316., 50., 957., 707.]]);
        assert!(!slide.is_identity());
        let stored = (1, area, slide);
        assert!(tile_slide_for(Some(&stored), Some(1), area).is_some());
        assert!(tile_slide_for(Some(&stored), Some(2), area).is_none(), "another tab, same area");
        assert!(tile_slide_for(Some(&stored), None, area).is_none());
        assert!(tile_slide_for(Some(&stored), Some(1), wider).is_none(), "another area");
        assert!(tile_slide_for(None, Some(1), area).is_none());
    }

    #[test]
    fn the_ease_starts_at_the_old_place_and_lands_in_015_s() {
        assert_eq!(weight(0.), Some(1.));
        // Cubic ease-out: most of the way there by half time.
        assert!(weight(0.075).is_some_and(|w| (w - 0.125).abs() < 1e-6));
        assert_eq!(weight(0.15), None);
    }

    #[test]
    fn only_moved_panes_shown_on_both_sides_ease() {
        let layout = |a: [f32; 2]| TabLayout {
            windows: vec![Window::new("t1", [a[0], a[1], 400., 300.]), Window::new("t2", [500., 0., 400., 300.])],
            ..Default::default()
        };
        let shown = ["t1".to_owned(), "t2".to_owned(), "t3".to_owned()];
        let moved = offsets(&layout([0., 0.]), &layout([30., -40.]), &shown);
        assert_eq!(moved.len(), 1);
        assert_eq!(moved["t1"], [-30., 40.]);
    }

    #[test]
    fn moved_bends_ease_too() {
        let mut old = TabLayout::default();
        let reroute = |position: [f32; 2]| graffitty_workspace_core::tiling::Reroute { position };
        old.graph_visual.reroutes.insert("r1".into(), reroute([10., 10.]));
        old.graph_visual.reroutes.insert("r2".into(), reroute([0., 0.]));
        let mut new = old.clone();
        new.graph_visual.reroutes.insert("r1".into(), reroute([40., 0.]));
        new.graph_visual.reroutes.remove("r2");
        let moved = bends(&old, &new);
        assert_eq!(moved.len(), 1);
        assert_eq!(moved["r1"], [-30., 10.]);
    }

    #[test]
    fn remote_topology_move_starts_single_ease_static_skips_and_followup_edit_advances_next_frame() {
        let reroute = |position: [f32; 2]| graffitty_workspace_core::tiling::Reroute { position };
        let layout = |t1: [f32; 2], bend: [f32; 2]| {
            let mut tab = TabLayout {
                windows: vec![
                    Window::new("t1", [t1[0], t1[1], 400., 300.]),
                    Window::new("t2", [500., 0., 400., 300.]),
                ],
                ..Default::default()
            };
            tab.graph_visual.reroutes.insert("r1".into(), reroute(bend));
            tab
        };
        let shown = ["t1".to_owned(), "t2".to_owned()];

        // Static topology produces no shared-move offsets or bend deltas.
        let base = layout([0., 0.], [450., 120.]);
        assert!(offsets(&base, &base, &shown).is_empty());
        assert!(bends(&base, &base).is_empty());

        // Remote topology moves both pane t1 and bend r1: frame 0 starts at old coords, mid-ease moves toward new, end lands on new.
        let moved = layout([120., 40.], [510., 160.]);
        let pane_deltas = offsets(&base, &moved, &shown);
        let bend_deltas = bends(&base, &moved);
        assert_eq!(pane_deltas.len(), 1);
        assert_eq!(pane_deltas["t1"], [-120., -40.]);
        assert_eq!(bend_deltas["r1"], [-60., -40.]);

        let at = |target: [f32; 2], delta: [f32; 2], elapsed: f32| {
            let w = weight(elapsed).unwrap_or(0.);
            [target[0] + delta[0] * w, target[1] + delta[1] * w]
        };
        assert_eq!(at([120., 40.], pane_deltas["t1"], 0.0), [0., 0.]);
        assert_eq!(at([510., 160.], bend_deltas["r1"], 0.0), [450., 120.]);
        let mid_pane = at([120., 40.], pane_deltas["t1"], 0.075);
        assert!((mid_pane[0] - 105.).abs() < 1e-4 && (mid_pane[1] - 35.).abs() < 1e-4);
        assert_eq!(at([120., 40.], pane_deltas["t1"], 0.15), [120., 40.]);

        // Follow-up topology edit produces fresh deltas relative to the previous layout.
        let followup = layout([200., 90.], [550., 210.]);
        let next_panes = offsets(&moved, &followup, &shown);
        let next_bends = bends(&moved, &followup);
        assert_eq!(next_panes["t1"], [-80., -50.]);
        assert_eq!(next_bends["r1"], [-40., -50.]);
    }
}
