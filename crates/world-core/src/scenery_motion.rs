//! When scenery renders at its motion scale (`TerminalWorld._update_scenery_scale`).
//!
//! - Motion starts after [`MOTION_FRAMES`] moving frames in a row. A single
//!   nudge, such as one keystroke, stays at the resting scale.
//! - Motion then holds for [`MOTION_HOLD_SECONDS`] after the last moving
//!   frame. Pauses between keystrokes or pointer events keep the motion scale.
//!
//! Without this, each nudge drops one frame to the motion scale and the next
//! frame restores it. That reallocates the render targets twice and flickers.
//! The host supplies the clock in seconds.

/// `TerminalWorld.SCENERY_MOTION_FRAMES`.
pub const MOTION_FRAMES: u32 = 3;
/// `TerminalWorld.SCENERY_MOTION_HOLD_MSEC` (200 ms).
pub const MOTION_HOLD_SECONDS: f64 = 0.2;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SceneryMotion {
    /// Consecutive frames whose camera moved.
    frames: u32,
    /// The last frame that kept or started the motion scale.
    moved_at: Option<f64>,
}

impl SceneryMotion {
    /// Advance one frame. Returns whether scenery uses the motion scale.
    /// `camera_moved`: the world camera changed this frame (flight, follow).
    pub fn step(&mut self, camera_moved: bool, now: f64) -> bool {
        self.frames = if camera_moved { self.frames.saturating_add(1) } else { 0 };
        let mut moving = self.held(now);
        if camera_moved && (moving || self.frames >= MOTION_FRAMES) {
            self.moved_at = Some(now);
            moving = true;
        }
        moving
    }

    /// When the host should restore full resolution if motion stops.
    pub fn hold_until(&self) -> Option<f64> {
        self.moved_at.map(|at| at + MOTION_HOLD_SECONDS)
    }

    /// The hold alone keeps the motion scale. The host must draw again
    /// after the hold ends so the resting scale returns.
    pub fn holding(&self, now: f64) -> bool {
        self.held(now)
    }

    fn held(&self, now: f64) -> bool {
        self.moved_at.is_some_and(|at| now - at < MOTION_HOLD_SECONDS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::landscape::render_scale;

    /// Scenery drops from scale 0.8 to 0.5 while it moves.
    #[test]
    fn matches_reference_scenery_scale_hysteresis() {
        let scale = |moving| render_scale(0.8, 0.5, moving);
        let mut motion = SceneryMotion::default();
        let frame = 1. / 60.;
        let mut now = 10.;
        assert_eq!(scale(motion.step(true, now)), 0.8, "an isolated camera nudge keeps full resolution");
        now += frame;
        assert_eq!(scale(motion.step(true, now)), 0.8);
        now += frame;
        assert_eq!(scale(motion.step(true, now)), 0.5, "sustained camera motion uses the motion scale");
        now += frame;
        assert_eq!(scale(motion.step(false, now)), 0.5, "a brief pause keeps the motion scale");
        assert!(motion.holding(now), "the host must draw again when the hold ends");
        now += frame;
        assert_eq!(scale(motion.step(true, now)), 0.5, "motion resumed within the hold keeps the motion scale");
        now += 10.;
        assert!(!motion.holding(now));
        assert_eq!(scale(motion.step(false, now)), 0.8, "the resting frame returns to full resolution");
    }

    #[test]
    fn typing_nudges_never_leave_the_resting_scale() {
        // One camera nudge per keystroke, every 120 ms, with still frames between.
        let mut motion = SceneryMotion::default();
        let mut now = 0.;
        for _ in 0..20 {
            assert!(!motion.step(true, now), "a keystroke nudge at {now}");
            for _ in 0..6 {
                now += 0.02;
                assert!(!motion.step(false, now));
                assert!(!motion.holding(now));
            }
        }
    }

    #[test]
    fn keystrokes_during_motion_hold_one_scale_without_reallocating() {
        let mut motion = SceneryMotion::default();
        let mut now = 0.;
        for _ in 0..MOTION_FRAMES {
            motion.step(true, now);
            now += 0.016;
        }
        // Keystroke nudges 160 ms apart, inside the 200 ms hold.
        for _ in 0..10 {
            for _ in 0..9 {
                assert!(motion.step(false, now), "pause at {now}");
                now += 0.016;
            }
            assert!(motion.step(true, now), "nudge at {now}");
            now += 0.016;
        }
        now += MOTION_HOLD_SECONDS;
        assert!(!motion.step(false, now));
    }

    #[test]
    fn a_long_pause_resets_the_frame_count() {
        let mut motion = SceneryMotion::default();
        motion.step(true, 0.);
        motion.step(true, 0.016);
        motion.step(false, 0.032);
        assert!(!motion.step(true, 0.048), "the count restarts after a still frame");
    }
}
