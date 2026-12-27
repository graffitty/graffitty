//! Floating-pane contact response. No scene objects or engine callbacks are retained.
use glam::{IVec2, Vec2};
use indexmap::{IndexMap, IndexSet};
use std::collections::BTreeSet;
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub position: Vec2,
    pub size: Vec2,
}
impl Rect {
    pub fn center(self) -> Vec2 {
        self.position + self.size * 0.5
    }
    pub fn end(self) -> Vec2 {
        self.position + self.size
    }
}
pub type Rectangles = IndexMap<String, Rect>;
/// A movable pane is either free or stashed outside the main area.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    Free,
    Stashed,
}
pub type Movable = IndexMap<String, Placement>;
const CELL: f32 = 512.;
const GAP: f32 = 72.;
#[derive(Default)]
pub struct PanePhysics {
    velocities: IndexMap<String, Vec2>,
    active: IndexSet<String>,
    indexed: Rectangles,
    cells: IndexMap<(i32, i32), IndexSet<String>>,
    memberships: IndexMap<String, Vec<(i32, i32)>>,
    last_movable: Movable,
    last_area: Rect,
    pair_checks: usize,
    idle_age: f32,
    /// The pane placed last: see [`Self::hold`].
    held: Option<String>,
}
impl PanePhysics {
    /// `key` was placed last. Other movable panes give way to it; it gives
    /// way only to fixed ones, such as the tiles it covers.
    pub fn hold(&mut self, key: Option<&str>) {
        if self.held.as_deref() != key {
            self.active.extend(self.held.take());
            self.held = key.map(Into::into);
            self.active.extend(self.held.clone());
        }
    }
    pub fn indexed(&self) -> &Rectangles {
        &self.indexed
    }
    pub fn sleep(&mut self) {
        self.active.clear();
        self.velocities.clear();
    }
    pub fn reset(&mut self) {
        *self = Self::default();
    }
    pub fn sleeping(&self) -> bool {
        self.active.is_empty()
    }
    pub fn pair_checks(&self) -> usize {
        self.pair_checks
    }
    pub fn velocities(&self) -> &IndexMap<String, Vec2> {
        &self.velocities
    }
    fn remove(&mut self, key: &str) {
        for cell in self.memberships.shift_remove(key).unwrap_or_default() {
            if let Some(keys) = self.cells.get_mut(&cell) {
                keys.shift_remove(key);
                if keys.is_empty() {
                    self.cells.shift_remove(&cell);
                }
            }
        }
        self.indexed.shift_remove(key);
    }
    fn index(&mut self, key: &str, rect: Rect) {
        self.remove(key);
        self.indexed.insert(key.into(), rect);
        let first: IVec2 = ((rect.position - Vec2::splat(GAP * 0.5)) / CELL)
            .floor()
            .as_ivec2();
        let last: IVec2 = ((rect.end() + Vec2::splat(GAP * 0.5)) / CELL)
            .floor()
            .as_ivec2();
        let mut occupied = vec![];
        for x in first.x..=last.x {
            for y in first.y..=last.y {
                self.cells.entry((x, y)).or_default().insert(key.into());
                occupied.push((x, y));
            }
        }
        self.memberships.insert(key.into(), occupied);
    }
    fn neighbours(&self, key: &str) -> IndexSet<String> {
        self.memberships
            .get(key)
            .into_iter()
            .flatten()
            .flat_map(|cell| self.cells.get(cell).into_iter().flatten().cloned())
            .collect()
    }
    /// The optional projection/reachability policy belongs to the frontend.
    /// Only free panes invoke it; all state and contact integration stay here.
    pub fn step(
        &mut self,
        rectangles: &Rectangles,
        movable: &Movable,
        area: Rect,
        dt: f32,
        mut constrain: impl FnMut(&str, Rect) -> Rect,
    ) -> Rectangles {
        self.pair_checks = 0;
        let mut changed = false;
        let removed: Vec<_> = self
            .indexed
            .keys()
            .filter(|key| !rectangles.contains_key(*key))
            .cloned()
            .collect();
        for key in removed {
            self.active.extend(self.neighbours(&key));
            changed = true;
            self.remove(&key);
            self.active.shift_remove(&key);
            self.velocities.shift_remove(&key);
        }
        for (key, &rect) in rectangles {
            if self.indexed.get(key) != Some(&rect) {
                changed = true;
                self.index(key, rect);
                self.active.insert(key.clone());
            }
            if movable.get(key) != self.last_movable.get(key) || area != self.last_area {
                changed = true;
                self.active.insert(key.clone());
            }
            if !movable.contains_key(key) {
                self.velocities.shift_remove(key);
            }
        }
        self.last_movable = movable.clone();
        self.last_area = area;
        if movable.is_empty() {
            self.active.clear();
        }
        if self.active.is_empty() {
            return rectangles.clone();
        }
        let dt = dt.clamp(0., 1. / 30.);
        self.idle_age = if changed { 0. } else { self.idle_age + dt };
        let warmth = (-(self.idle_age - 2.).max(0.) * 0.6).exp();
        let mut queue: Vec<_> = self.active.iter().cloned().collect();
        let mut visited = self.active.clone();
        let mut pairs = BTreeSet::new();
        // Keep a single aligned contact separate from the full chain response.
        let mut forces: IndexMap<String, (Vec2, Option<Vec2>)> = IndexMap::new();
        let mut cursor = 0;
        while cursor < queue.len() {
            let key = queue[cursor].clone();
            cursor += 1;
            for other in self.neighbours(&key) {
                if key == other || (!movable.contains_key(&key) && !movable.contains_key(&other)) {
                    continue;
                }
                let pair = if key < other {
                    (key.clone(), other.clone())
                } else {
                    (other.clone(), key.clone())
                };
                if !pairs.insert(pair) {
                    continue;
                }
                self.pair_checks += 1;
                let (Some(&a), Some(&b)) = (rectangles.get(&key), rectangles.get(&other)) else {
                    continue;
                };
                let delta = b.center() - a.center();
                let overlap = (a.size + b.size) * 0.5 + Vec2::splat(GAP) - delta.abs();
                if overlap.x <= 0. || overlap.y <= 0. {
                    continue;
                }
                let x_weight = 1. / (1. + ((overlap.x - overlap.y) / 24.).clamp(-20., 20.).exp());
                let signed = Vec2::new(
                    if delta.x >= 0. { 1. } else { -1. },
                    if delta.y >= 0. { 1. } else { -1. },
                ) * overlap;
                let push = signed * Vec2::new(x_weight, 1. - x_weight) * 28.;
                // Keep a lone side-by-side neighbor on its row or column. A deep
                // overlap or a second contact needs both axes to escape a pile.
                let aligned = if movable.contains_key(&key) && movable.contains_key(&other) {
                    // Apply equal and opposite forces across the entire free chain.
                    None
                } else if delta.y == 0. && delta.x != 0. && overlap.x < overlap.y {
                    Some(Vec2::X * signed.x * 28.)
                } else if delta.x == 0. && delta.y != 0. && overlap.y < overlap.x {
                    Some(Vec2::Y * signed.y * 28.)
                } else {
                    None
                };
                for (id, against, direction) in [(&key, &other, -1.), (&other, &key, 1.)] {
                    let holds = self.held.as_ref() == Some(id) && movable.contains_key(against);
                    if movable.contains_key(id) && !holds {
                        forces.entry(id.clone()).and_modify(|(sum, single)| {
                            *sum += push * direction;
                            *single = None;
                        }).or_insert((push * direction, aligned.map(|v| v * direction)));
                    }
                }
                if movable.contains_key(&other) && visited.insert(other.clone()) {
                    queue.push(other);
                }
            }
        }
        let mut result = rectangles.clone();
        self.active.clear();
        for key in visited {
            let (Some(&placement), Some(&rect)) = (movable.get(&key), rectangles.get(&key)) else {
                continue;
            };
            let (sum, single) = forces.get(&key).copied().unwrap_or_default();
            let force = single.unwrap_or(sum) * warmth;
            let velocity = self.velocities.get(&key).copied().unwrap_or_default();
            if force == Vec2::ZERO && velocity.length() < 0.5 {
                self.velocities.shift_remove(&key);
                continue;
            }
            let mut advance = |force: Vec2| {
                let velocity = ((velocity + force * dt) * (-8. * dt).exp()).clamp_length_max(500.);
                let mut next = rect;
                next.position += velocity * dt;
                if placement == Placement::Stashed {
                    let center = rect.center();
                    if center.x >= area.end().x {
                        next.position.x = next.position.x.max(area.end().x - rect.size.x * 0.5);
                    } else if center.x <= area.position.x {
                        next.position.x = next.position.x.min(area.position.x - rect.size.x * 0.5);
                    } else if center.y >= area.end().y {
                        next.position.y = next.position.y.max(area.end().y - rect.size.y * 0.5);
                    } else {
                        next.position.y = next.position.y.min(area.position.y - rect.size.y * 0.5);
                    }
                } else {
                    next = constrain(&key, next);
                }
                next
            };
            let mut next = advance(force);
            // A screen or stash boundary can block the aligned axis entirely.
            // Use the other component before putting an overlapping pane to sleep.
            if single.is_some() && next.position == rect.position {
                next = advance(sum * warmth);
            }
            let actual = (next.position - rect.position) / dt.max(0.00001);
            if actual.length() > 0.5 || (force.length() > 2. && actual.length() > 0.001) {
                self.active.insert(key.clone());
                self.velocities.insert(key.clone(), actual);
            } else {
                self.velocities.shift_remove(&key);
            }
            result.insert(key.clone(), next);
            if next != rect {
                self.index(&key, next);
            }
        }
        result
    }
}

/// Default space occupied by pane controls when a header has no measured layout.
pub const DEFAULT_CONTROLS: f32 = 180.;
pub const HEADER_HEIGHT: f32 = 30.;

/// Keep up to 80 pixels of the draggable handle in view, excluding its controls.
pub fn reachable_x(x: f32, width: f32, controls: f32, left: f32, right: f32) -> f32 {
    let handle = (width - controls).max(1.);
    let grab = handle.min(80.);
    let low = left + grab - handle;
    x.clamp(low, low.max(right - grab))
}

/// A held pane's x: the point the pointer grabbed stays under it, up to the
/// visible edges. No header controls are reserved, so a narrow pane follows
/// all the way too.
pub fn held_x(x: f32, pointer: f32, left: f32, right: f32) -> f32 {
    x + pointer.clamp(left, right.max(left)) - pointer
}

/// The corner of a pane held `grab` from it, with the pointer at `pointer`.
pub fn held_corner(pointer: [f32; 2], grab: [f32; 2]) -> [f32; 2] {
    [pointer[0] - grab[0], pointer[1] - grab[1]]
}

/// Where a pane was grabbed, when a press at `press` found it drawn at
/// `shown`, magnified by `factor` (typing zoom): the offset from the
/// pane's corner once it is back at its own size.
pub fn grab_offset(shown: [f32; 2], factor: f32, press: [f32; 2]) -> [f32; 2] {
    [0, 1].map(|i| (press[i] - shown[i]) / factor.max(f32::EPSILON))
}

/// Free panes can settle anywhere in Overview. Explicit drag bounds still
/// constrain the handle even when the view extends beyond Main.
pub fn constrain_floating(mut rect: Rect, area: Rect, overview: bool, controls: f32) -> Rect {
    if !overview {
        rect.position.x = reachable_x(
            rect.position.x,
            rect.size.x,
            controls,
            area.position.x,
            area.end().x,
        );
        let top = area.position.y;
        rect.position.y = rect
            .position
            .y
            .clamp(top, top.max(area.end().y - HEADER_HEIGHT));
    }
    rect
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sparse_contacts_sleep_and_fixed_panes_do_not_move() {
        let area = Rect {
            position: Vec2::ZERO,
            size: Vec2::new(1200., 800.),
        };
        let fixed = Rect {
            position: Vec2::new(100., 100.),
            size: Vec2::splat(200.),
        };
        let mut rects = IndexMap::from([("fixed".into(), fixed), ("free".into(), fixed)]);
        let movable = IndexMap::from([("free".into(), Placement::Free)]);
        let mut physics = PanePhysics::default();
        for _ in 0..1200 {
            rects = physics.step(&rects, &movable, area, 1. / 60., |_, r| {
                constrain_floating(r, area, false, DEFAULT_CONTROLS)
            });
        }
        assert_eq!(rects["fixed"], fixed);
        assert_ne!(rects["free"], fixed);
        assert!(physics.sleeping());
        let before = rects.clone();
        assert_eq!(
            physics.step(&rects, &movable, area, 1. / 60., |_, r| r),
            before
        );
        assert_eq!(physics.pair_checks(), 0);
        physics.reset();
        assert!(physics.velocities().is_empty());
    }
    #[test]
    fn the_pane_placed_last_yields_to_tiles_but_not_to_other_floating_panes() {
        let rect = |x, y, w, h| Rect { position: Vec2::new(x, y), size: Vec2::new(w, h) };
        let area = rect(170., 50., 1510., 1012.);
        let tile = rect(171., 50., 751., 1012.);
        // Placed outside Main View, over the corner of the first tile.
        let placed = rect(-111., 794., 498., 1012.);
        let other = rect(-500., 900., 400., 300.);
        let overlaps = |a: Rect, b: Rect| (a.end().min(b.end()) - a.position.max(b.position)).min_element() > 0.;
        let run = |start: Rectangles, held: &str| {
            let movable = start.keys().filter(|key| *key != "tile").map(|key| (key.clone(), Placement::Stashed)).collect();
            let (mut rects, mut physics) = (start, PanePhysics::default());
            for _ in 0..600 {
                physics.hold(Some(held));
                rects = physics.step(&rects, &movable, area, 1. / 60., |_, r| r);
            }
            assert!(physics.sleeping());
            rects
        };
        let rects = run(IndexMap::from([("tile".into(), tile), ("placed".into(), placed), ("other".into(), other)]), "placed");
        assert_eq!(rects["tile"], tile);
        assert!(!overlaps(rects["placed"], tile), "{:?}", rects["placed"]);
        assert!(!overlaps(rects["other"], rects["placed"]));
        // Clear of the tiles, it does not move at all.
        let clear = rect(-700., 100., 400., 300.);
        let near = rect(-600., 350., 400., 300.);
        let rects = run(IndexMap::from([("tile".into(), tile), ("placed".into(), clear), ("other".into(), near)]), "placed");
        assert_eq!(rects["placed"], clear);
        assert!(!overlaps(rects["other"], clear));
    }
    #[test]
    fn overview_collisions_do_not_pull_floating_panes_back_into_main() {
        let area = Rect {
            position: [0., 0.].into(),
            size: [1200., 800.].into(),
        };
        let anchor = Rect {
            position: [1600., 100.].into(),
            size: [320., 220.].into(),
        };
        let neighbour = Rect {
            position: [1820., 100.].into(),
            size: [320., 220.].into(),
        };
        let initial: Rectangles = [("t1".into(), anchor), ("t2".into(), neighbour)]
            .into_iter()
            .collect();
        let movable: Movable = [("t2".into(), Placement::Free)].into_iter().collect();

        // In Overview, colliding floating panes outside Main separate in place without
        // being clamped back inside Main's area (WorkspaceView.reachable_rect).
        let mut overview_physics = PanePhysics::default();
        let mut overview_world = initial.clone();
        for _ in 0..300 {
            overview_world =
                overview_physics.step(&overview_world, &movable, area, 1. / 60., |_, r| {
                    constrain_floating(r, area, true, DEFAULT_CONTROLS)
                });
            if overview_physics.sleeping() {
                break;
            }
        }
        assert!(
            overview_world["t2"].position.x >= anchor.end().x,
            "Overview collision should push t2 right of t1, got {:?}",
            overview_world["t2"]
        );

        // In Main View, free floating panes stay clamped so their header remains reachable.
        let mut main_physics = PanePhysics::default();
        let mut main_world = initial;
        for _ in 0..300 {
            main_world = main_physics.step(&main_world, &movable, area, 1. / 60., |_, r| {
                constrain_floating(r, area, false, DEFAULT_CONTROLS)
            });
            if main_physics.sleeping() {
                break;
            }
        }
        assert!(
            main_world["t2"].position.x <= area.end().x - 80. + 0.01,
            "Main View collision should keep t2 reachable inside Main, got {:?}",
            main_world["t2"]
        );
    }

    #[test]
    fn narrow_bounds_and_measured_controls_preserve_the_drag_handle() {
        let area = Rect {
            position: Vec2::new(50., 40.),
            size: Vec2::new(20., 10.),
        };
        let pane = Rect {
            position: Vec2::new(-900., 500.),
            size: Vec2::new(240., 200.),
        };
        assert_eq!(
            constrain_floating(pane, area, false, 200.).position,
            Vec2::new(50., 40.)
        );
        assert_eq!(constrain_floating(pane, area, true, 200.), pane);
        assert_eq!(reachable_x(-900., 600., 120., 20., 800.), -380.);
    }

    #[test]
    fn a_held_pane_stays_under_the_pointer_up_to_the_visible_edges() {
        // A 170-wide pane grabbed 68 in, on a phone 363 wide from 48.
        assert_eq!(held_x(62. - 68., 62., 48., 411.), -6.);
        // Past an edge the grabbed point waits on it.
        assert_eq!(held_x(20. - 68., 20., 48., 411.), 48. - 68.);
        assert_eq!(held_x(500. - 68., 500., 48., 411.), 411. - 68.);
    }

    #[test]
    fn a_grab_on_a_magnified_pane_is_measured_at_its_own_size() {
        assert_eq!(grab_offset([10., 20.], 1., [40., 30.]), [30., 10.]);
        assert_eq!(grab_offset([10., 20.], 2., [40., 30.]), [15., 5.]);
    }

    #[test]
    fn aligned_neighbor_escapes_a_blocked_horizontal_push() {
        let area = Rect { position: Vec2::ZERO, size: Vec2::new(1200., 800.) };
        let pane = |x| Rect { position: Vec2::new(x, 100.), size: Vec2::new(360., 150.) };
        for (fixed, moving, placement) in [
            (pane(890.), pane(1120.), Placement::Free),
            (pane(1250.), pane(1020.), Placement::Stashed),
        ] {
            let mut physics = PanePhysics::default();
            let mut rects = Rectangles::from([("fixed".into(), fixed), ("new".into(), moving)]);
            let movable = Movable::from([("new".into(), placement)]);
            for _ in 0..240 {
                rects = physics.step(&rects, &movable, area, 1. / 60., |_, r| {
                    constrain_floating(r, area, false, DEFAULT_CONTROLS)
                });
            }
            assert_eq!(rects["fixed"], fixed);
            assert!(rects["new"].position.y >= fixed.end().y, "{placement:?} {:?}", rects["new"]);
        }
    }

    #[test]
    fn three_free_contacts_preserve_center_before_speed_limiting() {
        let pane = |x| Rect { position: Vec2::new(x, 100.), size: Vec2::new(360., 150.) };
        let rects = Rectangles::from([("middle".into(), pane(330.)), ("left".into(), pane(100.)), ("right".into(), pane(560.))]);
        let movable = rects.keys().map(|key| (key.clone(), Placement::Free)).collect();
        let next = PanePhysics::default().step(&rects, &movable, Rect::default(), 1. / 60., |_, r| r);
        let total = rects.iter().map(|(key, r)| next[key].position - r.position).sum::<Vec2>();
        assert!(total.length() < 0.0001, "{total:?}");
    }

    #[test]
    fn aligned_column_separates_vertically_and_coincident_panes_still_move() {
        let area = Rect { position: Vec2::ZERO, size: Vec2::splat(1400.) };
        let anchor = Rect { position: Vec2::splat(400.), size: Vec2::new(150., 360.) };
        let movable: Movable = [("new".into(), Placement::Free)].into_iter().collect();
        for offset in [-320., 0., 320.] {
            let mut physics = PanePhysics::default();
            let start = Rect {
                position: anchor.position + Vec2::new(0., offset),
                ..anchor
            };
            let mut rects: Rectangles = [("fixed".into(), anchor), ("new".into(), start)]
                .into_iter()
                .collect();
            for _ in 0..48 {
                rects = physics.step(&rects, &movable, area, 1. / 60., |_, r| r);
            }
            assert_eq!(rects["fixed"], anchor);
            let change = rects["new"].position - start.position;
            if offset == 0. {
                assert!(change.length() > 1.);
            } else {
                assert_eq!(change.x, 0.);
                assert!(change.y * offset > 0.);
            }
        }
    }

    #[test]
    fn new_floating_neighbor_pushes_right_without_vertical_drift_and_clears_anchor() {
        for height in [240., 150.] {
            check_floating_neighbor(height);
        }
    }

    fn check_floating_neighbor(height: f32) {
        let area = Rect {
            position: Vec2::ZERO,
            size: Vec2::new(1200., 800.),
        };
        let before = Rect {
            position: Vec2::new(100., 100.),
            size: Vec2::new(360., height),
        };
        // Matches TabLayout::add_neighbor's 40 px horizontal overlap on the right.
        let start = Rect {
            position: Vec2::new(before.position.x + before.size.x - 40., before.position.y),
            size: before.size,
        };
        let mut rects: Rectangles = [("original".into(), before), ("added".into(), start)]
            .into_iter()
            .collect();
        let movable: Movable = [("added".into(), Placement::Free)].into_iter().collect();
        let mut physics = PanePhysics::default();

        // 0.8 s at 60 Hz: anchor stays fixed, new pane moves right with < 1 px vertical drift.
        for _ in 0..48 {
            rects = physics.step(&rects, &movable, area, 1. / 60., |_, r| {
                constrain_floating(r, area, true, DEFAULT_CONTROLS)
            });
        }
        assert_eq!(rects["original"], before);
        assert!(
            rects["added"].position.x > start.position.x,
            "new floating pane should be pushed right: {:?}",
            rects["added"]
        );
        assert!(
            (rects["added"].position.y - start.position.y).abs() < 1.0,
            "horizontal contact must not drift vertically: {:?}",
            rects["added"]
        );

        // Total 3.0 s: settles completely outside the original rectangle.
        for _ in 0..132 {
            rects = physics.step(&rects, &movable, area, 1. / 60., |_, r| {
                constrain_floating(r, area, true, DEFAULT_CONTROLS)
            });
        }
        assert_eq!(rects["original"], before);
        assert!(
            rects["added"].position.x >= before.end().x,
            "new floating pane should clear the anchor: {:?}",
            rects["added"]
        );
        assert!(
            (rects["added"].position.y - start.position.y).abs() < 1.0,
            "settled pane should keep vertical alignment: {:?}",
            rects["added"]
        );
    }

    #[test]
    fn new_stashed_neighbor_pushes_right_outside_main_around_fixed_anchor() {
        let area = Rect {
            position: Vec2::ZERO,
            size: Vec2::new(1200., 800.),
        };
        let before = Rect {
            position: Vec2::new(area.end().x + 100., 100.),
            size: Vec2::new(360., 240.),
        };
        let start = Rect {
            position: Vec2::new(before.position.x + before.size.x - 40., before.position.y),
            size: before.size,
        };
        let mut rects: Rectangles = [("original".into(), before), ("added".into(), start)]
            .into_iter()
            .collect();
        let movable: Movable = [("added".into(), Placement::Stashed)].into_iter().collect();
        let mut physics = PanePhysics::default();
        let mut constrain_calls = 0usize;

        for _ in 0..48 {
            rects = physics.step(&rects, &movable, area, 1. / 60., |_, r| {
                constrain_calls += 1;
                r
            });
        }
        assert_eq!(constrain_calls, 0, "stashed panes must not invoke free-pane constrain");
        assert_eq!(rects["original"], before);
        assert!(
            rects["added"].position.x > start.position.x,
            "new stashed pane should be pushed right: {:?}",
            rects["added"]
        );
        assert!(
            (rects["added"].position.y - start.position.y).abs() < 1.0,
            "stashed contact must not drift vertically: {:?}",
            rects["added"]
        );

        for _ in 0..132 {
            rects = physics.step(&rects, &movable, area, 1. / 60., |_, r| {
                constrain_calls += 1;
                r
            });
        }
        assert_eq!(constrain_calls, 0);
        assert_eq!(rects["original"], before);
        assert!(rects["added"].position.x >= before.end().x);
        assert!(rects["added"].center().x >= area.end().x);

        // Stashed boundary clamp: pushing a right-stashed pane left cannot pull its center into Main.
        let right_anchor = Rect {
            position: Vec2::new(area.end().x + 100., 100.),
            size: Vec2::new(360., 240.),
        };
        let left_stashed = Rect {
            position: Vec2::new(area.end().x - 100., 100.),
            size: Vec2::new(360., 240.),
        };
        let mut clamped: Rectangles = [("anchor".into(), right_anchor), ("stashed".into(), left_stashed)]
            .into_iter()
            .collect();
        let movable: Movable = [("stashed".into(), Placement::Stashed)].into_iter().collect();
        let mut boundary_physics = PanePhysics::default();
        for _ in 0..60 {
            clamped = boundary_physics.step(&clamped, &movable, area, 1. / 60., |_, r| r);
        }
        assert_eq!(clamped["anchor"], right_anchor);
        assert!(
            clamped["stashed"].position.x >= area.end().x - left_stashed.size.x * 0.5 - 1e-3,
            "stashed pane must stay outside Main boundary: {:?}",
            clamped["stashed"]
        );
    }

    #[test]
    fn floating_left_filetree_with_40px_overlap_separates_left_without_intersecting_source() {
        // Filetree: source centered in viewport, floating filetree placed
        // left of source with 40 px overlap; 1.5 s of 60 Hz physics separates them cleanly.
        let area = Rect {
            position: Vec2::ZERO,
            size: Vec2::new(1280., 760.),
        };
        let source = Rect {
            position: Vec2::new(540., 250.),
            size: Vec2::new(480., 300.),
        };
        let tree_start = Rect {
            position: Vec2::new(source.position.x - 280. + 40., source.position.y),
            size: Vec2::new(280., 300.),
        };
        assert!(tree_start.end().x > source.position.x, "initial rect overlaps by 40 px");
        let mut rects: Rectangles = [("source".into(), source), ("filetree".into(), tree_start)]
            .into_iter()
            .collect();
        let movable: Movable = [("filetree".into(), Placement::Free)].into_iter().collect();
        let mut physics = PanePhysics::default();

        for _ in 0..90 {
            rects = physics.step(&rects, &movable, area, 1. / 60., |_, r| {
                constrain_floating(r, area, true, DEFAULT_CONTROLS)
            });
        }
        assert_eq!(rects["source"], source, "anchored source pane must not move");
        assert!(
            rects["filetree"].position.x < source.position.x,
            "filetree must remain left of source: {:?}",
            rects["filetree"]
        );
        assert!(
            rects["filetree"].end().x <= source.position.x + 1e-3,
            "force animation must separate the 40 px overlap: {:?}",
            rects["filetree"]
        );
        assert!(
            (rects["filetree"].position.y - tree_start.position.y).abs() < 1.0,
            "horizontal separation must not drift vertically: {:?}",
            rects["filetree"]
        );
    }
}
