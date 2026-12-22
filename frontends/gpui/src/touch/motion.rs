//! FloatingButtons' motion: a released button settles home with one small
//! overshoot, and layout changes ease buttons toward their new spots.
//!
//! - Press: 0.92 (`_begin`); pick-up: 1.12 (`_process`). The `⋯` bar keeps
//!   its size (`scale_feedback = false`).
//! - Release (`_settle`): 0.20 s cubic-out to 12 % of the travel past home
//!   (at most 8 pt, kept in the free area) while the scale returns (sine
//!   out), then 0.14 s sine in-out home.
//! - Layout (`_process_body`): exp(-18·dt) toward the target; the `⋯` bar
//!   snaps (MobileMenu sets `animate_layout = false`).
use super::layout::Rect;
use std::{collections::BTreeMap, time::Instant};

/// FloatingButtons._begin: a pressed button shrinks to this.
pub(super) const PRESS_SCALE: f32 = 0.92;
const OVERSHOOT: f32 = 0.12;
const OVERSHOOT_MAX: f32 = 8.;
const OUT: f32 = 0.20;
const BACK: f32 = 0.14;
const LAYOUT_RATE: f32 = 18.;

struct Settle {
    from: [f32; 2],
    scale: f32,
    start: Instant,
}

/// Each button's drawn spot and its release, kept across frames.
#[derive(Default)]
pub(super) struct Motion {
    drawn: BTreeMap<usize, ([f32; 2], Instant)>,
    settles: BTreeMap<usize, Settle>,
}

impl Motion {
    /// A new profile (rotation, fold) snaps every button (FloatingButtons.layout).
    pub(super) fn clear(&mut self) {
        self.drawn.clear();
        self.settles.clear();
    }

    /// A pressed or dragged button is drawn at `at` this frame.
    pub(super) fn hold(&mut self, button: usize, at: [f32; 2], now: Instant) {
        self.settles.remove(&button);
        self.drawn.insert(button, (at, now));
    }

    /// The button let go at `scale`: it settles from where it was drawn.
    pub(super) fn release(&mut self, button: usize, scale: f32, now: Instant) {
        if let Some(&(from, _)) = self.drawn.get(&button) {
            self.settles.insert(button, Settle { from, scale, start: now });
        }
    }

    /// The scale a settling button is drawn at, if it is settling.
    pub(super) fn scale(&self, button: usize, now: Instant) -> Option<f32> {
        let settle = self.settles.get(&button)?;
        let t = now.saturating_duration_since(settle.start).as_secs_f32();
        Some(settle_scale(settle.scale, t))
    }

    /// Where a free button is drawn on its way to `target`, `size` big in
    /// `free`, and whether it still moves. `eases`: layout changes glide.
    pub(super) fn follow(&mut self, button: usize, target: [f32; 2], size: [f32; 2], free: Rect, eases: bool, now: Instant) -> ([f32; 2], bool) {
        // Some(None): the settle just landed.
        let settled = self.settles.get(&button).map(|settle| {
            let t = now.saturating_duration_since(settle.start).as_secs_f32();
            settle_at(settle.from, target, size, free, t)
        });
        if settled == Some(None) {
            self.settles.remove(&button);
        }
        let (at, moving) = match (settled, self.drawn.get(&button)) {
            (Some(Some(at)), _) => (at, true),
            (Some(None), _) => (target, false),
            (None, Some(&(from, then))) if eases => {
                let dt = now.saturating_duration_since(then).as_secs_f32();
                let at = ease(from, target, dt);
                (at, at != target)
            }
            _ => (target, false),
        };
        self.drawn.insert(button, (at, now));
        (at, moving)
    }
}

fn cubic_out(t: f32) -> f32 {
    1. - (1. - t).powi(3)
}

fn sine_out(t: f32) -> f32 {
    (t * std::f32::consts::FRAC_PI_2).sin()
}

fn sine_in_out(t: f32) -> f32 {
    0.5 - 0.5 * (t * std::f32::consts::PI).cos()
}

fn lerp(from: [f32; 2], to: [f32; 2], k: f32) -> [f32; 2] {
    [from[0] + (to[0] - from[0]) * k, from[1] + (to[1] - from[1]) * k]
}

/// FloatingButtons._settle at `t` seconds; `None` once home.
fn settle_at(from: [f32; 2], home: [f32; 2], size: [f32; 2], free: Rect, t: f32) -> Option<[f32; 2]> {
    if t >= OUT + BACK {
        return None;
    }
    let travel = [home[0] - from[0], home[1] - from[1]];
    let length = travel[0].hypot(travel[1]);
    let limit = if length * OVERSHOOT > OVERSHOOT_MAX { OVERSHOOT_MAX / length } else { OVERSHOOT };
    let overshoot = [0, 1].map(|axis| {
        let lo = [free.x, free.y][axis];
        let hi = (lo + [free.w, free.h][axis] - size[axis]).max(lo);
        (home[axis] + travel[axis] * limit).clamp(lo, hi)
    });
    Some(if t < OUT {
        lerp(from, overshoot, cubic_out(t / OUT))
    } else {
        lerp(overshoot, home, sine_in_out((t - OUT) / BACK))
    })
}

/// The scale a button released at `scale` has after `t` seconds.
fn settle_scale(scale: f32, t: f32) -> f32 {
    scale + (1. - scale) * sine_out((t / OUT).min(1.))
}

/// FloatingButtons._process_body: one frame of easing toward `target`,
/// snapping within 0.1 pt.
fn ease(from: [f32; 2], target: [f32; 2], dt: f32) -> [f32; 2] {
    let at = lerp(from, target, 1. - (-LAYOUT_RATE * dt).exp());
    if (at[0] - target[0]).hypot(at[1] - target[1]) <= 0.1 { target } else { at }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn free() -> Rect {
        Rect::new([8., 8.], [400., 800.])
    }

    #[test]
    fn a_release_overshoots_twelve_percent_capped_at_eight_then_lands() {
        let size = [52., 52.];
        // 40 pt of travel: 4.8 pt past home at the end of the first phase.
        let at = settle_at([100., 140.], [100., 100.], size, free(), OUT).unwrap();
        assert!((at[1] - 95.2).abs() < 1e-3, "{at:?}");
        // 200 pt of travel: capped at 8 pt.
        let at = settle_at([100., 300.], [100., 100.], size, free(), OUT).unwrap();
        assert!((at[1] - 92.).abs() < 1e-3, "{at:?}");
        assert_eq!(settle_at([100., 300.], [100., 100.], size, free(), 0.), Some([100., 300.]));
        assert_eq!(settle_at([100., 300.], [100., 100.], size, free(), OUT + BACK), None);
        let end = settle_at([100., 300.], [100., 100.], size, free(), OUT + BACK - 1e-4).unwrap();
        assert!((end[1] - 100.).abs() < 0.01);
    }

    #[test]
    fn the_overshoot_stays_inside_the_free_area() {
        let at = settle_at([100., 40.], [100., 8.], [52., 52.], free(), OUT).unwrap();
        assert_eq!(at[1], 8.);
    }

    #[test]
    fn the_scale_returns_over_the_first_phase() {
        assert_eq!(settle_scale(PRESS_SCALE, 0.), PRESS_SCALE);
        assert!((settle_scale(1.12, OUT) - 1.).abs() < 1e-6);
        assert_eq!(settle_scale(1., 0.1), 1.);
    }

    #[test]
    fn layout_changes_ease_and_the_bar_snaps() {
        let mut motion = Motion::default();
        let start = Instant::now();
        let later = start + std::time::Duration::from_millis(16);
        assert_eq!(motion.follow(0, [0., 0.], [52.; 2], free(), true, start), ([0., 0.], false));
        let (at, moving) = motion.follow(0, [100., 0.], [52.; 2], free(), true, later);
        assert!(moving && at[0] > 20. && at[0] < 30., "{at:?}");
        let (at, moving) = motion.follow(3, [100., 0.], [60., 44.], free(), false, later);
        assert_eq!((at, moving), ([100., 0.], false));
    }

    #[test]
    fn a_released_button_settles_from_where_it_was_held() {
        let mut motion = Motion::default();
        let start = Instant::now();
        motion.hold(2, [100., 300.], start);
        motion.release(2, PRESS_SCALE, start);
        assert_eq!(motion.scale(2, start), Some(PRESS_SCALE));
        let (at, moving) = motion.follow(2, [100., 100.], [52.; 2], free(), true, start);
        assert_eq!((at, moving), ([100., 300.], true));
        let done = start + std::time::Duration::from_millis(400);
        assert_eq!(motion.follow(2, [100., 100.], [52.; 2], free(), true, done), ([100., 100.], false));
        assert_eq!(motion.scale(2, done), None);
    }
}
