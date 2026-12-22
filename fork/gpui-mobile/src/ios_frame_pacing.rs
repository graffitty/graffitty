//! iOS `CADisplayLink` frame-rate policy and jitter-tolerant software pacing.
//!
//! Kept platform-neutral so the pacing rules can be unit-tested on any host:
//! - Clamps configured `max_fps` / `inactive_max_fps` to the screen's hardware
//!   refresh cap (`UIScreen.maximumFramesPerSecond`) when known.
//! - Preserves user limits strictly slower than hardware refresh, using
//!   phase-locked deadlines with jitter tolerance so minor run-loop delivery
//!   jitter does not halve frame rates (e.g. 60 Hz dropping to 30 Hz).
//! - Skips software deferral when the effective cap is at or above hardware
//!   refresh, since `CADisplayLink` cannot tick faster than hardware vsync.

use std::{
    cell::Cell,
    time::{Duration, Instant},
};

const MIN_FPS: f64 = 1.0;
const MAX_FPS: f64 = 240.0;
const MIN_RANGE_FLOOR_FPS: f32 = 30.0;
/// Absorbs float-to-nanosecond rounding between `1 / hz` and configured
/// intervals (e.g. `8_333_333 ns` vs `8_333_334 ns` at 120 Hz, or `16_667 µs`
/// vs `16_666_667 ns` at 60 Hz) without conflating adjacent integer FPS caps.
const HARDWARE_INTERVAL_EPSILON: Duration = Duration::from_micros(1);
/// Matches `gpui::Window`'s `FRAME_INTERVAL_TOLERANCE`, bounded to `interval / 4`.
const MAX_JITTER_TOLERANCE: Duration = Duration::from_millis(1);

/// Platform-neutral mirror of QuartzCore's `CAFrameRateRange`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct FrameRateRange {
    pub(crate) minimum: f32,
    pub(crate) maximum: f32,
    pub(crate) preferred: f32,
}

impl FrameRateRange {
    pub(crate) const DEFAULT: Self = Self {
        minimum: 0.0,
        maximum: 0.0,
        preferred: 0.0,
    };
}

/// Filters invalid or non-positive hardware refresh rates.
pub(crate) fn sanitize_hardware_max_hz(hz: Option<f32>) -> Option<f32> {
    hz.filter(|hz| hz.is_finite() && *hz > 0.0)
}

/// Effective minimum frame interval for the current active/inactive state.
/// When inactive, the rate never exceeds the active `max_fps` cap.
pub(crate) fn effective_frame_interval(
    active: bool,
    active_interval: Option<Duration>,
    inactive_interval: Option<Duration>,
) -> Option<Duration> {
    let active_interval = active_interval.filter(|d| !d.is_zero());
    if active {
        active_interval
    } else {
        let inactive_interval = inactive_interval.filter(|d| !d.is_zero());
        match (active_interval, inactive_interval) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        }
    }
}

/// Target `CADisplayLink` frame rate in Hz, bounded by `hardware_max_hz`.
///
/// Returns `0.0` only when both `effective_interval` and `hardware_max_hz`
/// are unknown (selecting `CAFrameRateRangeDefault`).
pub(crate) fn preferred_fps(
    effective_interval: Option<Duration>,
    hardware_max_hz: Option<f32>,
) -> f32 {
    let hw = sanitize_hardware_max_hz(hardware_max_hz);
    let user_hz = effective_interval
        .filter(|d| !d.is_zero())
        .map(|d| (1.0 / d.as_secs_f64()).clamp(MIN_FPS, MAX_FPS) as f32);

    match (user_hz, hw) {
        (Some(user), Some(hw)) => user.min(hw),
        (Some(user), None) => user,
        (None, Some(hw)) => hw,
        (None, None) => 0.0,
    }
}

/// `CAFrameRateRange` values for `CADisplayLink.preferredFrameRateRange`.
pub(crate) fn frame_rate_range(
    effective_interval: Option<Duration>,
    hardware_max_hz: Option<f32>,
) -> FrameRateRange {
    let fps = preferred_fps(effective_interval, hardware_max_hz);
    if fps > 0.0 {
        FrameRateRange {
            minimum: fps.min(MIN_RANGE_FLOOR_FPS),
            maximum: fps,
            preferred: fps,
        }
    } else {
        FrameRateRange::DEFAULT
    }
}

/// Minimum interval that still requires software deferral in
/// `gpui_ios_request_frame`.
///
/// Returns `None` when the cap is uncapped or at/above the display's hardware
/// refresh rate: `CADisplayLink` cannot fire faster than hardware vsync, so
/// software gating there would only drop legitimate vsync frames on jitter.
pub(crate) fn software_pacing_interval(
    effective_interval: Option<Duration>,
    hardware_max_hz: Option<f32>,
) -> Option<Duration> {
    let interval = effective_interval.filter(|d| !d.is_zero())?;
    if let Some(hw_hz) = sanitize_hardware_max_hz(hardware_max_hz) {
        let hw_interval = Duration::from_secs_f64(1.0 / f64::from(hw_hz));
        if interval <= hw_interval.saturating_add(HARDWARE_INTERVAL_EPSILON) {
            return None;
        }
    }
    Some(interval)
}

/// Phase-locked frame pacer for `CADisplayLink` callbacks.
///
/// Main thread only, like everything in GPUI.
#[derive(Default)]
pub(crate) struct IosFramePacer {
    last_frame_at: Cell<Option<Instant>>,
}

impl IosFramePacer {
    /// Whether a tick with pending demand at `now` should be deferred to honor
    /// a cap slower than the display's hardware refresh rate.
    pub(crate) fn should_defer(
        &self,
        now: Instant,
        effective_interval: Option<Duration>,
        hardware_max_hz: Option<f32>,
    ) -> bool {
        let Some(interval) = software_pacing_interval(effective_interval, hardware_max_hz) else {
            return false;
        };
        let Some(last) = self.last_frame_at.get() else {
            return false;
        };
        let tolerance = (interval / 4).min(MAX_JITTER_TOLERANCE);
        let deadline = last + interval;
        deadline.saturating_duration_since(now) > tolerance
    }

    /// Records that a non-idle frame was dispatched at `now`, keeping cadence
    /// phase-locked across small early/late run-loop jitter without producing
    /// catch-up bursts after long stalls or idle periods.
    pub(crate) fn note_dispatched(
        &self,
        now: Instant,
        effective_interval: Option<Duration>,
        hardware_max_hz: Option<f32>,
    ) {
        let next_anchor = match (
            software_pacing_interval(effective_interval, hardware_max_hz),
            self.last_frame_at.get(),
        ) {
            (Some(interval), Some(last)) => {
                let deadline = last + interval;
                if now.saturating_duration_since(deadline) <= interval / 4 {
                    deadline
                } else {
                    now
                }
            }
            _ => now,
        };
        self.last_frame_at.set(Some(next_anchor));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hz(fps: u32) -> Duration {
        Duration::from_secs_f64(1.0 / f64::from(fps))
    }

    #[test]
    fn effective_interval_bounds_inactive_rate_by_active_cap() {
        assert_eq!(
            effective_frame_interval(true, Some(hz(120)), Some(hz(30))),
            Some(hz(120))
        );
        assert_eq!(
            effective_frame_interval(false, Some(hz(120)), Some(hz(30))),
            Some(hz(30))
        );
        // Inactive rate (60 FPS) must never exceed active cap (20 FPS).
        assert_eq!(
            effective_frame_interval(false, Some(hz(20)), Some(hz(60))),
            Some(hz(20))
        );
        assert_eq!(
            effective_frame_interval(true, Some(Duration::ZERO), Some(hz(30))),
            None
        );
        assert_eq!(
            effective_frame_interval(false, None, Some(hz(30))),
            Some(hz(30))
        );
    }

    #[test]
    fn preferred_fps_and_range_clamp_to_hardware_cap_and_preserve_user_limits() {
        // Default 120 FPS on 120 Hz ProMotion -> 120 Hz.
        assert_eq!(preferred_fps(Some(hz(120)), Some(120.0)), 120.0);
        assert_eq!(
            frame_rate_range(Some(hz(120)), Some(120.0)),
            FrameRateRange {
                minimum: 30.0,
                maximum: 120.0,
                preferred: 120.0,
            }
        );

        // Default 120 FPS (or 240 FPS) on 60 Hz display -> clamped to 60 Hz.
        assert_eq!(preferred_fps(Some(hz(120)), Some(60.0)), 60.0);
        assert_eq!(preferred_fps(Some(hz(240)), Some(60.0)), 60.0);
        assert_eq!(
            frame_rate_range(Some(hz(120)), Some(60.0)),
            FrameRateRange {
                minimum: 30.0,
                maximum: 60.0,
                preferred: 60.0,
            }
        );

        // 240 FPS cap on 120 Hz ProMotion -> clamped to 120 Hz.
        assert_eq!(preferred_fps(Some(hz(240)), Some(120.0)), 120.0);

        // Lower user limits (60, 30, 15 FPS) are preserved on 120 Hz ProMotion.
        assert_eq!(preferred_fps(Some(hz(60)), Some(120.0)), 60.0);
        assert_eq!(preferred_fps(Some(hz(30)), Some(120.0)), 30.0);
        assert_eq!(
            frame_rate_range(Some(hz(15)), Some(120.0)),
            FrameRateRange {
                minimum: 15.0,
                maximum: 15.0,
                preferred: 15.0,
            }
        );

        // Uncapped native rate explicitly targets hardware max when known.
        assert_eq!(preferred_fps(None, Some(120.0)), 120.0);
        assert_eq!(preferred_fps(None, Some(60.0)), 60.0);

        // Unknown / invalid hardware refresh falls back cleanly.
        assert_eq!(preferred_fps(None, None), 0.0);
        assert_eq!(frame_rate_range(None, Some(0.0)), FrameRateRange::DEFAULT);
        assert_eq!(
            frame_rate_range(None, Some(f32::NAN)),
            FrameRateRange::DEFAULT
        );
        assert_eq!(preferred_fps(Some(hz(60)), None), 60.0);
    }

    #[test]
    fn native_or_higher_cap_skips_software_deferral_even_with_jitter() {
        let pacer = IosFramePacer::default();
        let t0 = Instant::now();

        // 120 FPS cap on 120 Hz display: CADisplayLink already paces at 120 Hz.
        assert_eq!(software_pacing_interval(Some(hz(120)), Some(120.0)), None);
        assert!(!pacer.should_defer(t0, Some(hz(120)), Some(120.0)));
        pacer.note_dispatched(t0, Some(hz(120)), Some(120.0));
        // Even an early jittered 120 Hz tick (7.8 ms < 8.333 ms) is never dropped.
        assert!(!pacer.should_defer(
            t0 + Duration::from_micros(7_800),
            Some(hz(120)),
            Some(120.0)
        ));

        // 120 FPS cap on 60 Hz display, and 60 FPS cap on 60 Hz display.
        assert_eq!(software_pacing_interval(Some(hz(120)), Some(60.0)), None);
        assert_eq!(software_pacing_interval(Some(hz(60)), Some(60.0)), None);
        assert_eq!(
            software_pacing_interval(Some(Duration::from_micros(16_667)), Some(60.0)),
            None
        );

        // Strictly slower cap (e.g. 119 FPS on 120 Hz, 60 FPS on 120 Hz) still paces.
        assert_eq!(
            software_pacing_interval(Some(hz(119)), Some(120.0)),
            Some(hz(119))
        );
        assert_eq!(
            software_pacing_interval(Some(hz(60)), Some(120.0)),
            Some(hz(60))
        );
    }

    #[test]
    fn lower_user_cap_enforces_limit_without_dropping_jittered_ticks() {
        let pacer = IosFramePacer::default();
        let cap = Some(hz(60)); // 16.667 ms on a 120 Hz display
        let hw = Some(120.0);
        let t0 = Instant::now();

        // Tick 1 dispatches immediately.
        assert!(!pacer.should_defer(t0, cap, hw));
        pacer.note_dispatched(t0, cap, hw);

        // Intermediate 120 Hz tick at 8.33 ms is deferred.
        assert!(pacer.should_defer(t0 + hz(120), cap, hw));

        // Slightly early 60 Hz tick at 16.2 ms (within 1 ms tolerance) is accepted
        // and stays phase-locked to the 16.667 ms deadline.
        let t1 = t0 + Duration::from_micros(16_200);
        assert!(!pacer.should_defer(t1, cap, hw));
        pacer.note_dispatched(t1, cap, hw);

        // Next intermediate 120 Hz tick (~25 ms) is still deferred.
        assert!(pacer.should_defer(t0 + Duration::from_millis(25), cap, hw));

        // Next 60 Hz tick (~33.3 ms) is accepted.
        let t2 = t0 + Duration::from_micros(33_300);
        assert!(!pacer.should_defer(t2, cap, hw));
        pacer.note_dispatched(t2, cap, hw);
    }

    #[test]
    fn idle_gap_restarts_cadence_without_catchup_burst() {
        let pacer = IosFramePacer::default();
        let cap = Some(hz(30)); // 33.333 ms
        let hw = Some(120.0);
        let t0 = Instant::now();

        assert!(!pacer.should_defer(t0, cap, hw));
        pacer.note_dispatched(t0, cap, hw);

        // Wake after 5 seconds idle: serves immediately and resets cadence to wake time.
        let wake = t0 + Duration::from_secs(5);
        assert!(!pacer.should_defer(wake, cap, hw));
        pacer.note_dispatched(wake, cap, hw);

        // Half-interval tick after wake is deferred (no catch-up burst).
        assert!(pacer.should_defer(wake + Duration::from_millis(16), cap, hw));
        assert!(!pacer.should_defer(wake + Duration::from_millis(33), cap, hw));
    }
}
