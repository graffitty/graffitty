//! Only freeze incoming ink after two consecutive paints agree on its layout.
//! Terminal output can keep changing while the geometry settles.

use std::time::{Duration, Instant};

/// A fresh subscription can already have the final dimensions while
/// carrying the previous screen. A silent TUI must still be able to land.
const SNAPSHOT_GRACE: Duration = Duration::from_millis(150);

#[derive(Debug)]
pub struct Geometry {
    pub sampled_at: Instant,
    /// A live full-screen program may still be handling its resize.
    pub full_screen: bool,
    pub tab: u64,
    pub area: [f32; 4],
    pub panes: Vec<Pane>,
}

#[derive(Debug, PartialEq)]
pub struct Pane {
    pub id: u64,
    pub rect: [f32; 4],
    pub grid: [u16; 2],
    pub resizes: u64,
}

#[derive(Default)]
pub struct Arrival {
    previous: Option<Geometry>,
}

impl Arrival {
    /// Use the hidden departure interval for late TUI redraws. Consume the
    /// opportunity even on mismatch so visible pieces never change in flight.
    pub fn begin_ink(&mut self, current: impl FnOnce() -> Option<Geometry>) -> Vec<u64> {
        let Some(original) = self.previous.take().filter(|g| g.full_screen) else {
            return Vec::new();
        };
        let Some(now) = current().filter(|g| {
            g.full_screen && g.tab == original.tab && g.area == original.area
        }) else {
            return Vec::new();
        };
        // A sibling can resize while the letters are still hidden. Only
        // refresh panes that fit their frozen crops and original grid.
        now.panes.into_iter()
            .filter(|pane| original.panes.contains(pane))
            .map(|pane| pane.id)
            .collect()
    }

    fn same_layout(&self, current: Option<&Geometry>) -> bool {
        matches!((&self.previous, current), (Some(a), Some(b))
            if a.tab == b.tab && a.area == b.area && a.panes == b.panes && a.full_screen == b.full_screen)
    }

    pub fn settled_with(&self, current: Option<&Geometry>) -> bool {
        let (Some(first), Some(now)) = (&self.previous, current) else {
            return false;
        };
        // A status timer can write before the resize handler redraws. No
        // individual output packet proves that the rest of the grid is new.
        self.same_layout(current)
            && (!now.full_screen
                || now.sampled_at.saturating_duration_since(first.sampled_at) >= SNAPSHOT_GRACE)
    }

    /// Snapshot readback can block the event loop longer than the entire
    /// redraw grace. Start that clock only after the first rest paint.
    pub fn observe_paint(&mut self, current: Option<Geometry>, capturing: bool) -> bool {
        self.observe(current.filter(|g| !capturing || !g.full_screen))
    }

    pub fn observe(&mut self, current: Option<Geometry>) -> bool {
        if self.same_layout(current.as_ref()) {
            // Keep the deadline fixed even for continuously streaming panes.
            return self.settled_with(current.as_ref());
        }
        self.previous = current;
        false
    }
}

pub fn grid_ready(expected: [u16; 2], painted: [u16; 2], needs_repaint: bool, drawn: bool) -> bool {
    expected == painted && (!needs_repaint || drawn)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scene(width: f32, resizes: u64) -> Option<Geometry> {
        let area = [0., 0., width, 600.];
        Some(Geometry {
            sampled_at: Instant::now(),
            full_screen: false,
            tab: 2,
            area,
            panes: vec![Pane {
                id: 9,
                rect: area,
                grid: [100, 30],
                resizes,
            }],
        })
    }

    #[test]
    fn full_screen_ticks_cannot_end_or_extend_the_redraw_grace() {
        let mut arrival = Arrival::default();
        let start = Instant::now();
        let sample = |ms, resizes| {
            let mut g = scene(800., resizes).unwrap();
            g.sampled_at = start + Duration::from_millis(ms);
            g.full_screen = true;
            Some(g)
        };
        assert!(!arrival.observe_paint(sample(0, 0), true));
        assert!(!arrival.observe_paint(sample(350, 0), false));
        for ms in [366, 382, 430, 499] {
            assert!(!arrival.observe(sample(ms, 0)));
        }
        assert!(arrival.settled_with(sample(500, 0).as_ref()));
        assert!(arrival.observe(sample(500, 0)));
        assert!(!arrival.observe(sample(501, 1)));
        assert!(!arrival.observe(sample(650, 1)));
        assert!(arrival.observe(sample(651, 1)));
        assert!(!arrival.observe(None));
        assert!(!arrival.observe(scene(800., 1)));
        assert!(arrival.observe(scene(800., 1)));
    }

    #[test]
    fn ink_can_refresh_only_once_and_only_on_the_original_grid() {
        for width in [800., 900.] {
            let mut arrival = Arrival::default();
            let sample = |width| scene(width, 1).map(|g| Geometry { full_screen: true, ..g });
            arrival.observe(sample(800.));
            assert_eq!(arrival.begin_ink(|| sample(width)), if width == 800. { vec![9] } else { vec![] });
            assert!(arrival.begin_ink(|| panic!("already visible")).is_empty());
        }
        let mut shell = Arrival::default();
        shell.observe(scene(800., 1));
        assert!(shell.begin_ink(|| panic!("no full-screen PTY")).is_empty());
    }

    #[test]
    fn late_sibling_resize_does_not_block_an_unchanged_pane() {
        let pair = || {
            let mut g = scene(800., 1).unwrap();
            g.full_screen = true;
            g.panes[0].rect[2] = 400.;
            g.panes.push(Pane { id: 10, rect: [400., 0., 400., 600.], grid: [50, 30], resizes: 1 });
            g
        };
        for missing in [true, false] {
            let mut arrival = Arrival::default();
            arrival.observe(Some(pair()));
            let mut now = pair();
            if missing {
                now.panes.pop();
            } else {
                now.panes[1].resizes += 1;
            }
            assert_eq!(arrival.begin_ink(|| Some(now)), [9]);
            assert!(arrival.begin_ink(|| panic!("already visible")).is_empty());
        }
    }

    #[test]
    fn late_layout_or_resize_restarts_the_two_frame_check() {
        let mut arrival = Arrival::default();
        assert!(!arrival.observe(scene(800., 0)));
        assert!(!arrival.observe(None));
        assert!(!arrival.observe(scene(800., 0)));
        assert!(!arrival.observe(scene(810., 0)));
        assert!(!arrival.observe(scene(810., 2)));
        assert!(arrival.observe(scene(810., 2)));
    }

    #[test]
    fn settled_with_checks_match_without_advancing_state() {
        let mut arrival = Arrival::default();
        assert!(!arrival.settled_with(None));
        assert!(!arrival.settled_with(scene(800., 0).as_ref()));
        assert!(!arrival.settled_with(scene(800., 0).as_ref()));

        assert!(!arrival.observe(scene(800., 0)));
        assert!(!arrival.settled_with(None));
        assert!(!arrival.settled_with(scene(810., 0).as_ref()));
        assert!(!arrival.settled_with(scene(800., 1).as_ref()));
        assert!(arrival.settled_with(scene(800., 0).as_ref()));
        assert!(arrival.settled_with(scene(800., 0).as_ref()));

        assert!(!arrival.observe(None));
        assert!(!arrival.settled_with(scene(800., 0).as_ref()));
    }

    #[test]
    fn stale_grid_and_full_screen_resize_wait_for_new_pixels() {
        let target = [100, 30];
        assert!(!grid_ready(target, [80, 24], false, true));
        assert!(!grid_ready(target, [100, 24], true, true));
        assert!(!grid_ready(target, target, true, false));
        assert!(grid_ready(target, target, true, true));
        assert!(grid_ready(target, target, false, false));
    }
}
