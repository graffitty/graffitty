//! Edge pan while a pane is dragged: holding the pointer in a band at the edge
//! of the visible workspace pans the view toward that edge.
//!
//! - A 24 px band; pressure rises smoothly from its inner boundary to the edge.
//! - A quarter-second dwell, then a 0.8 s ease up to 800 px/s.
//! - Travel integrates the speed ramp, so frame rate never changes distance.
//!
//! Distances are screen pixels; times are seconds. Adapters own the canvas
//! shift and its layout limit.
use glam::Vec2;

/// Width of the band at each visible edge.
pub const BAND: f32 = 24.;
/// Rest in the band this long before the view moves.
pub const DELAY: f32 = 0.25;
/// Ease from rest to [`MAX_SPEED`] over this long after the dwell.
pub const RAMP: f32 = 0.8;
/// Full speed at full pressure, in screen pixels per second.
pub const MAX_SPEED: f32 = 800.;
/// Longest frame counted: a stall never catches up with a jump.
pub const MAX_STEP: f32 = 0.05;

/// GLSL/Godot `smoothstep`.
fn smoothstep(from: f32, to: f32, x: f32) -> f32 {
    let t = ((x - from) / (to - from)).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

/// Push toward the nearer edges, -1..1 per axis, at most 1 overall.
///
/// Zero unless `cursor` lies inside the half-open visible rectangle
/// `[min, max)` and within [`BAND`] of an edge. The left/top edges push
/// negative, the right/bottom edges positive.
pub fn pressure(cursor: Vec2, min: Vec2, max: Vec2) -> Vec2 {
    if !(min.x..max.x).contains(&cursor.x) || !(min.y..max.y).contains(&cursor.y) {
        return Vec2::ZERO;
    }
    let push = |before: f32, after: f32| smoothstep(0., BAND, before) - smoothstep(0., BAND, after);
    Vec2::new(push(cursor.x - min.x, max.x - cursor.x), push(cursor.y - min.y, max.y - cursor.y))
        .clamp_length_max(1.)
}

/// Screen pixels travelled after resting `held` seconds at full pressure:
/// the integral of a smoothstep speed ramp that starts after [`DELAY`].
pub fn travel(held: f32) -> f32 {
    let elapsed = (held - DELAY).max(0.);
    let t = (elapsed / RAMP).min(1.);
    MAX_SPEED * (RAMP * (t * t * t - 0.5 * t * t * t * t) + (elapsed - RAMP).max(0.))
}

/// Dwell clock for one drag.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EdgePan {
    held: f32,
}

impl EdgePan {
    /// Advances one frame of `dt` seconds with the pointer at `cursor`.
    ///
    /// - `None`: the pointer is outside the band; the dwell restarts.
    /// - `Some(pixels)`: screen pixels to pan this frame. Zero during the dwell.
    pub fn advance(&mut self, cursor: Vec2, min: Vec2, max: Vec2, dt: f32) -> Option<Vec2> {
        let push = pressure(cursor, min, max);
        if push == Vec2::ZERO {
            self.held = 0.;
            return None;
        }
        let previous = self.held;
        self.held += dt.clamp(0., MAX_STEP);
        Some(push * (travel(self.held) - travel(previous)))
    }

    /// Restarts the dwell, e.g. when the drag starts or ends.
    pub fn reset(&mut self) {
        self.held = 0.;
    }

    /// Seconds the pointer has rested in the band, stalls capped per frame.
    pub fn held(&self) -> f32 {
        self.held
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: Vec2 = Vec2::new(0., 40.);
    const MAX: Vec2 = Vec2::new(800., 640.);

    fn push(x: f32, y: f32) -> Vec2 {
        pressure(Vec2::new(x, y), MIN, MAX)
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() <= 1e-4 * b.abs().max(1.)
    }

    fn speed(held: f32) -> f32 {
        // Wide enough that f32 rounding stays well under 0.5 px/s.
        let epsilon = 4e-3;
        (travel(held + epsilon) - travel(held - epsilon)) / (2. * epsilon)
    }

    #[test]
    fn only_a_cursor_inside_the_edge_band_requests_scrolling() {
        for (x, y) in [(400., 340.), (400., 39.), (-1., 300.), (801., 300.), (400., 641.), (800., 300.), (400., 640.)] {
            assert_eq!(push(x, y), Vec2::ZERO, "interior, chrome and outside cursors never scroll: {x},{y}");
        }
        for ((x, y), outward) in [
            ((1., 300.), Vec2::NEG_X),
            ((799., 300.), Vec2::X),
            ((400., 41.), Vec2::NEG_Y),
            ((400., 639.), Vec2::Y),
        ] {
            let pressure = push(x, y);
            assert!(pressure.normalize().abs_diff_eq(outward, 1e-6), "each edge scrolls outward");
            assert!(pressure.length() > 0.99, "the very edge reaches full speed");
        }
        assert_eq!(push(0., 300.), Vec2::NEG_X, "the first visible pixel is inside");
    }

    #[test]
    fn pressure_rises_smoothly_with_cursor_proximity() {
        let mut previous = 0.;
        for step in 0..25 {
            let pressure = push(BAND * (1. - step as f32 / 24.), 300.).length();
            assert!(pressure >= previous && pressure <= 1., "closer cursors push harder, never past full");
            previous = pressure;
        }
        assert_eq!(push(BAND, 300.), Vec2::ZERO, "no jump at the band's inner boundary");
        assert!(push(BAND - 0.1, 300.).length() < 0.001, "entering the band starts almost at rest");
        assert!(close(push(BAND * 0.5, 300.).length(), 0.5), "halfway in gives half speed");
        let corner = push(1., 41.);
        assert!(corner.x < 0. && corner.y < 0. && close(corner.length(), 1.), "diagonals share the speed cap");
    }

    #[test]
    fn dwell_then_gentle_acceleration_to_a_moderate_cap() {
        assert_eq!(travel(0.), 0.);
        assert_eq!(travel(DELAY), 0., "no movement during the dwell");
        let first_frame = travel(DELAY + 1. / 60.);
        assert!(first_frame > 0. && first_frame < 0.05, "the first scrolling frame eases in");
        let mut previous = 0.;
        for step in 1..=80 {
            let held = DELAY + RAMP * step as f32 / 80.;
            let speed = speed(held);
            assert!(speed >= previous - 0.5 && speed <= MAX_SPEED + 0.5, "accelerates monotonically without overshoot");
            previous = speed;
        }
        assert!((speed(DELAY + RAMP * 0.5) - MAX_SPEED * 0.5).abs() < 0.5, "the ramp midpoint has half speed");
        assert!((speed(5.) - MAX_SPEED).abs() < 0.5, "long holds stay capped");
        assert!(speed(DELAY + 0.01) < 1., "acceleration begins gently");
        assert!(MAX_SPEED - speed(DELAY + RAMP - 0.01) < 1., "acceleration settles gently at the cap");
    }

    #[test]
    fn integrated_travel_is_identical_at_different_frame_rates() {
        let duration = 2.;
        let expected = f64::from(MAX_SPEED * (duration - DELAY - RAMP * 0.5));
        let edge = Vec2::new(0., 300.);
        for fps in [30., 60., 120., 144.] {
            let mut pan = EdgePan::default();
            let mut distance = 0f64;
            let frames = (duration * fps).round() as usize;
            for _ in 0..frames {
                let step = pan.advance(edge, MIN, MAX, 1. / fps).expect("the edge stays pressed");
                assert!(step.x <= 0. && step.y == 0., "the left edge pans left");
                assert!(-step.x <= MAX_SPEED / fps + 1e-3, "every frame respects the speed cap");
                distance -= f64::from(step.x);
            }
            assert!((distance - expected).abs() < 0.1, "{fps} fps travelled {distance}, expected {expected}");
        }
    }

    #[test]
    fn leaving_the_band_restarts_the_dwell_and_stalls_never_jump() {
        let edge = Vec2::new(0., 300.);
        let mut pan = EdgePan::default();
        assert_eq!(pan.advance(edge, MIN, MAX, 0.2), Some(Vec2::ZERO), "dwelling");
        assert_eq!(pan.advance(Vec2::new(400., 300.), MIN, MAX, 0.016), None, "leaving the band");
        assert_eq!(pan.held(), 0., "the dwell restarts");
        for _ in 0..40 {
            pan.advance(edge, MIN, MAX, 0.05);
        }
        let stalled = pan.advance(edge, MIN, MAX, 3.).unwrap();
        assert!(close(-stalled.x, MAX_SPEED * MAX_STEP), "a 3 s stall moves one capped frame: {stalled}");
        assert_eq!(pan.advance(edge, MIN, MAX, -1.), Some(Vec2::ZERO), "a clock going backwards never pans");
        pan.reset();
        assert_eq!(pan.held(), 0.);
    }
}
