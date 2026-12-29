//! Typing changes the displayed pane, leaving layout and collision bounds intact.
use crate::typing_camera::decay_step;
use std::collections::BTreeMap;

type Rect = [f32; 4];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PanePose {
    pub rect: Rect,
    pub scale: f32,
    /// Pane-local pivot for adapters that scale controls in place.
    pub pivot: [f32; 2],
}

impl PanePose {
    /// Map pane-local cells or padding into the workspace before camera projection.
    pub fn content(&self, [x, y, w, h]: Rect) -> Rect {
        [self.rect[0] + x * self.scale, self.rect[1] + y * self.scale, w * self.scale, h * self.scale]
    }


    pub fn new(rest: Rect, bounds: Option<Rect>, zoom: f32) -> Self {
        let bounds = bounds.filter(|b| b[2] > 0. && b[3] > 0.);
        let mut scale = zoom.max(1.);
        if rest[2] <= 0. || rest[3] <= 0. {
            scale = 1.;
        } else if let Some(b) = bounds {
            // Full-height tiles can still grow sideways and vice versa.
            scale = scale.min((b[2] / rest[2]).max(b[3] / rest[3]).max(1.));
        }
        let mut rect = rest;
        let mut pivot = [0.; 2];
        if scale > 1. {
            for i in 0..2 {
                let extent = rest[i + 2] * scale;
                let mut start = rest[i] + (rest[i + 2] - extent) * 0.5;
                if let Some(b) = bounds
                    && extent <= b[i + 2]
                {
                    start = start.clamp(b[i], b[i] + (b[i + 2] - extent));
                }
                rect[i] = start;
                rect[i + 2] = extent;
                pivot[i] = (rest[i] - start) / (scale - 1.);
            }
        }
        Self { rect, scale, pivot }
    }
}

/// One animation per workspace view. The adapter owns the clock and tab lifetime.
#[derive(Default)]
pub struct PaneZoom<K> {
    weights: BTreeMap<K, f32>,
    active: Option<K>,
    remaining: f32,
}

impl<K: Ord + Clone> PaneZoom<K> {
    pub fn pulse(&mut self, key: K, idle_after: f32) {
        self.weights.entry(key.clone()).or_default();
        self.active = Some(key);
        self.remaining = idle_after;
    }

    pub fn cancel(&mut self) {
        self.remaining = 0.;
    }

    /// Focus changes end the trigger. Keep the sheet in front until it lands.
    pub fn raised(&self) -> Option<&K> {
        self.active
            .as_ref()
            .filter(|key| self.weights.contains_key(*key))
    }

    pub fn remaining(&self) -> f32 {
        self.remaining
    }
    pub fn keys(&self) -> impl Iterator<Item = &K> {
        self.weights.keys()
    }
    pub fn is_empty(&self) -> bool {
        self.weights.is_empty()
    }
    pub fn weight(&self, key: &K) -> Option<f32> {
        self.weights.get(key).copied()
    }

    pub fn target(&self, key: &K, focused: Option<&K>) -> f32 {
        if self.active.as_ref() == Some(key) && focused == Some(key) && self.remaining > 0. {
            1.
        } else {
            0.
        }
    }

    /// Notify the adapter of the last identity sample before retiring a pane.
    pub fn advance(
        &mut self,
        dt: f32,
        focused: Option<&K>,
        enter: f32,
        leave: f32,
        mut changed: impl FnMut(&K),
    ) {
        if self.active.as_ref() != focused {
            self.cancel();
        }
        let dt = dt.max(0.);
        self.remaining = (self.remaining - dt).max(0.);
        let active = self.active.as_ref().filter(|_| self.remaining > 0.);
        self.weights.retain(|key, weight| {
            let target = if Some(key) == active { 1. } else { 0. };
            let previous = *weight;
            let duration = if target > previous { enter } else { leave };
            *weight = decay_step(previous, target, dt, duration.max(0.001));
            if (*weight - target).abs() < 0.0001 {
                *weight = target;
            }
            if *weight != previous {
                changed(key);
            }
            *weight > 0. || target > 0.
        });
        if self.raised().is_none() {
            self.active = None;
        }
    }

    pub fn visual(&self, key: &K, rect: Rect, bounds: Option<Rect>, amount: f32) -> PanePose {
        let weight = self.weight(key).unwrap_or_default();
        PanePose::new(rect, bounds, 1. + weight * (amount - 1.))
    }

    /// Frame the destination during entry and retain the visible footprint during exit.
    pub fn landing(
        &self,
        key: &K,
        focused: Option<&K>,
        rect: Rect,
        bounds: Option<Rect>,
        amount: f32,
    ) -> Option<Rect> {
        let weight = self.weight(key)?.max(self.target(key, focused));
        Some(PanePose::new(rect, bounds, 1. + weight * (amount - 1.)).rect)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn content_tracks_the_drawn_pane_during_growth_and_at_rest() {
        let mut zoom = PaneZoom::default();
        let rest = [0., 0., 600., 400.];
        zoom.pulse(1u64, 10.);
        zoom.advance(0.1, Some(&1), 1., 1., |_| {});
        let pose = zoom.visual(&1, rest, None, 2.);
        assert_eq!(pose.content([12., 38., 10., 20.]), [-132., -43., 15., 30.]);
        zoom.advance(2., Some(&1), 1., 1., |_| {});
        let pose = zoom.visual(&1, rest, None, 2.);
        assert_eq!(pose.content([12., 38., 10., 20.]), [-276., -124., 20., 40.]);
        assert_eq!(pose.content([17., 48., 0., 0.])[..2], [-266., -104.]);
    }

    #[test]
    fn typing_growth_pins_tile_edges_but_centers_floating_panes() {
        let area = [0., 0., 1200., 800.];
        let right = [600., 400., 600., 400.];
        let left = [0., 0., 600., 800.];
        assert_eq!(PanePose::new(right, Some(area), 1.1).rect, [540., 360., 660., 440.]);
        assert_eq!(PanePose::new(left, Some(area), 1.1).rect, [0., -40., 660., 880.]);
        assert_eq!(PanePose::new(right, None, 1.1).rect, [570., 380., 660., 440.]);
    }

    #[test]
    fn control_pivot_and_sheet_geometry_agree() {
        let area = [8., 44., 1200., 800.];
        for rest in [
            area,
            [8., 44., 400., 800.],
            [8., 444., 1200., 400.],
            [808., 544., 400., 300.],
        ] {
            for zoom in [1., 1.00001, 1.1, 2.] {
                let pose = PanePose::new(rest, Some(area), zoom);
                for i in 0..2 {
                    let start = rest[i] + pose.pivot[i] * (1. - pose.scale);
                    assert!((start - pose.rect[i]).abs() < 0.001);
                }
                if rest == area {
                    assert_eq!(pose.rect, area);
                }
            }
        }
    }

    #[test]
    fn focus_change_releases_the_sheet_without_dropping_it() {
        let mut zoom = PaneZoom::default();
        zoom.pulse(1, 5.);
        zoom.advance(0.4, Some(&1), 0.5, 1., |_| {});
        let before = zoom.weight(&1).unwrap();
        zoom.advance(0.016, Some(&2), 0.5, 1., |_| {});
        assert_eq!(zoom.raised(), Some(&1));
        assert_eq!(zoom.remaining(), 0.);
        assert!((0.0..before).contains(&zoom.weight(&1).unwrap()));
        zoom.advance(3., Some(&2), 0.5, 1., |_| {});
        assert_eq!(zoom.raised(), None);
    }

    #[test]
    fn focus_handoff_retires_both_poses_at_identity() {
        let mut zoom = PaneZoom::default();
        let mut retired = Vec::new();
        zoom.pulse(1, 5.);
        zoom.advance(0., Some(&1), 0.5, 1., |_| panic!());
        assert_eq!(zoom.weight(&1), Some(0.));
        zoom.advance(0.2, Some(&1), 0.5, 1., |_| {});
        let before = zoom.weight(&1).unwrap();
        zoom.pulse(2, 5.);
        zoom.advance(0.01, Some(&2), 0.5, 1., |_| {});
        assert!(zoom.weight(&1).unwrap() < before && zoom.weight(&2).unwrap() > 0.);
        zoom.advance(3., None, 0.5, 1., |k| retired.push(*k));
        assert_eq!(retired, [1, 2]);
        assert!(zoom.is_empty());
        assert_eq!(zoom.target(&2, Some(&2)), 0.);
    }

    #[test]
    fn tiled_corners_three_edge_spans_and_interior_panes_follow_bounds_rules() {
        let area = [8., 44., 1200., 800.];
        let close = |a: f32, b: f32| assert!((a - b).abs() < 1e-3, "{a} != {b}");

        for (cx, cy) in [(0., 0.), (1., 0.), (0., 1.), (1., 1.)] {
            let rect = [
                area[0] + (area[2] - 400.) * cx,
                area[1] + (area[3] - 300.) * cy,
                400.,
                300.,
            ];
            let pose = PanePose::new(rect, Some(area), 1.1);
            close(pose.rect[2], 440.);
            close(pose.rect[3], 330.);
            assert!(pose.rect[0] >= area[0] - 0.001 && pose.rect[1] >= area[1] - 0.001);
            assert!(
                pose.rect[0] + pose.rect[2] <= area[0] + area[2] + 0.001
                    && pose.rect[1] + pose.rect[3] <= area[1] + area[3] + 0.001
            );
            close(pose.rect[0] + pose.rect[2] * cx, rect[0] + rect[2] * cx);
            close(pose.rect[1] + pose.rect[3] * cy, rect[1] + rect[3] * cy);
        }
        assert_eq!(PanePose::new(area, Some(area), 1.1).rect, area);

        for (sx, sy) in [(-1., 0.), (1., 0.), (0., -1.), (0., 1.)] {
            let vertical = sx != 0.;
            let extent = if vertical { [600., 800.] } else { [1200., 400.] };
            let rect = [
                area[0] + (area[2] - extent[0]) * (sx + 1.) * 0.5,
                area[1] + (area[3] - extent[1]) * (sy + 1.) * 0.5,
                extent[0],
                extent[1],
            ];
            let pose = PanePose::new(rect, Some(area), 1.1);
            close(pose.scale, 1.1);
            close(pose.rect[2], rect[2] * 1.1);
            close(pose.rect[3], rect[3] * 1.1);
            if vertical {
                close(pose.rect[1] + pose.rect[3] * 0.5, rect[1] + rect[3] * 0.5);
                if sx < 0. {
                    close(pose.rect[0], area[0]);
                } else {
                    close(pose.rect[0] + pose.rect[2], area[0] + area[2]);
                }
            } else {
                close(pose.rect[0] + pose.rect[2] * 0.5, rect[0] + rect[2] * 0.5);
                if sy < 0. {
                    close(pose.rect[1], area[1]);
                } else {
                    close(pose.rect[1] + pose.rect[3], area[1] + area[3]);
                }
            }
            for i in 0..2 {
                let start = rect[i] + pose.pivot[i] * (1. - pose.scale);
                close(start, pose.rect[i]);
            }
        }

        let interior = [300., 250., 400., 300.];
        for bounds in [None, Some(area)] {
            let pose = PanePose::new(interior, bounds, 1.1);
            close(pose.rect[0] + pose.rect[2] * 0.5, interior[0] + interior[2] * 0.5);
            close(pose.rect[1] + pose.rect[3] * 0.5, interior[1] + interior[3] * 0.5);
            close(pose.rect[2], 440.);
            close(pose.rect[3], 330.);
        }
        let stashed = [1800., 1200., 400., 300.];
        let pose = PanePose::new(stashed, None, 1.1);
        close(pose.rect[0] + pose.rect[2] * 0.5, stashed[0] + stashed[2] * 0.5);
        close(pose.rect[1] + pose.rect[3] * 0.5, stashed[1] + stashed[3] * 0.5);
    }

    #[test]
    fn target_weight_handoff_and_cancelled_focus_return_shrink_monotonically() {
        let mut zoom = PaneZoom::default();
        zoom.pulse("a", 1.2);
        assert_eq!(zoom.target(&"a", Some(&"a")), 1.0);
        assert_eq!(zoom.target(&"a", Some(&"b")), 0.0);
        assert_eq!(zoom.target(&"b", Some(&"b")), 0.0);
        for _ in 0..90 {
            zoom.advance(1. / 60., Some(&"a"), 0.5, 1.5, |_| {});
        }
        assert_eq!(zoom.target(&"a", Some(&"a")), 0.0);

        let mut handoff = PaneZoom::default();
        handoff.pulse("a", 1.2);
        assert_eq!(handoff.weight(&"a"), Some(0.0));
        for _ in 0..30 {
            handoff.advance(1. / 60., Some(&"a"), 0.5, 1.5, |_| {});
        }
        let previous = handoff.weight(&"a").unwrap();
        assert!(previous > 0.99);
        handoff.pulse("b", 1.2);
        assert_eq!(handoff.weight(&"a"), Some(previous));
        assert_eq!(handoff.weight(&"b"), Some(0.0));
        handoff.advance(1. / 60., Some(&"b"), 0.5, 1.5, |_| {});
        assert!(handoff.weight(&"a").unwrap() < previous);
        assert!(handoff.weight(&"b").unwrap() > 0.0);
        for _ in 0..240 {
            handoff.advance(1. / 60., Some(&"b"), 0.5, 1.5, |_| {});
        }
        assert!(handoff.is_empty());

        let mut cancelled = PaneZoom::default();
        cancelled.pulse("a", 10.0);
        cancelled.advance(0.2, Some(&"a"), 0.2, 0.8, |_| {});
        let mut previous = cancelled.weight(&"a").unwrap();
        cancelled.cancel();
        assert_eq!(cancelled.weight(&"a"), Some(previous));
        // Returning focus to the same pane without new typing only shrinks monotonically.
        for _ in 0..120 {
            cancelled.advance(1. / 60., Some(&"a"), 0.2, 0.8, |_| {});
            let current = cancelled.weight(&"a").unwrap_or(0.0);
            assert!(current <= previous, "cancelled zoom grew from {previous} to {current}");
            previous = current;
        }
        assert!(cancelled.is_empty());

        cancelled.pulse("a", 10.0);
        cancelled.advance(0.2, Some(&"a"), 0.2, 0.8, |_| {});
        assert!(cancelled.weight(&"a").unwrap() > 0.9);
        cancelled.advance(0.01, Some(&"b"), 0.2, 0.8, |_| {});
        let after_leave = cancelled.weight(&"a").unwrap();
        cancelled.advance(0.01, Some(&"a"), 0.2, 0.8, |_| {});
        assert!(cancelled.weight(&"a").unwrap() < after_leave);
    }

    #[test]
    fn visual_overlap_picks_topmost_pane_without_mutating_layout_or_physics() {
        use crate::pane_frame::{PaneFrame, PaneSample};
        use crate::pane_physics::{Movable, PanePhysics, Rect as PhysicsRect, Rectangles};
        use glam::{Affine2, Vec2};

        let area = PhysicsRect { position: Vec2::new(8., 44.), size: Vec2::new(1200., 800.) };
        let a_rect = [100., 100., 400., 300.];
        let b_rect = [504., 100., 400., 300.];
        let pose_a = PanePose::new(a_rect, None, 1.1);
        let pose_b = PanePose::new(b_rect, None, 1.0);
        assert_eq!(pose_b.scale, 1.0);

        let sample = |key: &'static str, z: i32, rest: Rect, pose: PanePose| PaneSample {
            key,
            z,
            size: Vec2::new(rest[2], rest[3]),
            transform: Affine2::from_scale_angle_translation(
                Vec2::splat(pose.scale),
                0.,
                Vec2::new(pose.rect[0], pose.rect[1]),
            ),
        };
        let mut frame = PaneFrame::default();
        let expanded_a = sample("a", 0, a_rect, pose_a);
        let resting_b = sample("b", 0, b_rect, pose_b);
        // Raised typing pane "a" is drawn last and receives overlapping input first.
        assert!(frame.update([resting_b, expanded_a]));
        assert_eq!(frame.stack().pick(Vec2::new(510., 200.)), Some(&"a"));
        assert_eq!(frame.stack().pick(Vec2::new(525., 200.)), Some(&"b"));

        let mut rects = Rectangles::new();
        rects.insert("a".into(), PhysicsRect { position: Vec2::new(100., 100.), size: Vec2::new(400., 300.) });
        rects.insert("b".into(), PhysicsRect { position: Vec2::new(504., 100.), size: Vec2::new(400., 300.) });
        let movable = Movable::new();
        let mut simulation = PanePhysics::default();
        let mut baseline = PanePhysics::default();
        let mut next = rects.clone();
        let mut unzoomed = rects.clone();
        for _ in 0..120 {
            next = simulation.step(&next, &movable, area, 1. / 60., |_, r| r);
            unzoomed = baseline.step(&unzoomed, &movable, area, 1. / 60., |_, r| r);
        }
        assert_eq!(next, unzoomed);
        assert_eq!(next, rects);

        let restored = PanePose::new(a_rect, None, 1.0);
        assert_eq!(restored.scale, 1.0);
        assert_eq!(restored.pivot, [0., 0.]);
        assert_eq!(restored.rect, a_rect);
        let resting_a = sample("a", 0, a_rect, restored);
        assert!(frame.update([resting_b, resting_a]));
        assert_eq!(frame.stack().pick(Vec2::new(510., 200.)), Some(&"b"));

        let generation = frame.generation();
        for _ in 0..20 {
            assert!(!frame.update([resting_b, resting_a]));
            assert_eq!(frame.stack().pick(Vec2::new(510., 200.)), Some(&"b"));
        }
        assert_eq!(frame.generation(), generation);

        let stacked_b = PaneSample { z: 1, transform: resting_a.transform, ..resting_b };
        assert!(frame.update([stacked_b, resting_a]));
        assert_eq!(frame.stack().pick(Vec2::new(300., 110.)), Some(&"b"));
        assert_eq!(frame.stack().exposed_headers(30.).copied().collect::<Vec<_>>(), ["b"]);
        let flat_b = PaneSample { z: 0, ..stacked_b };
        assert!(frame.update([flat_b, resting_a]));
        assert_eq!(frame.stack().pick(Vec2::new(300., 110.)), Some(&"a"));
        assert!(frame.update([resting_a, flat_b]));
        assert_eq!(frame.stack().pick(Vec2::new(300., 110.)), Some(&"b"));
        assert!(frame.update([resting_a]));
        assert_eq!(frame.stack().pick(Vec2::new(300., 110.)), Some(&"a"));
    }
}
