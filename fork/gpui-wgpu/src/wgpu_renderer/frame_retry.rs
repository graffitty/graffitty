//! Graffitty: when to force another frame after a transient skip.
//!
//! A frame skipped by a reconfigured, timed-out or failed acquire, or by a
//! failed pass, leaves the view stale until something else dirties it. The
//! first skips retry on the next tick. A persistent error backs off to one
//! forced frame a second, and each skip arms at most one retry.
//!
//! A failed surface configure backs off the same way, however often the app
//! draws, so a surface that keeps failing is tried at most once a second.

use std::time::{Duration, Instant};

/// Consecutive skips retried on the next tick before backing off.
const IMMEDIATE_RETRIES: u32 = 2;
/// The first backed-off delay. It doubles with each further skip.
const FIRST_DELAY: Duration = Duration::from_millis(50);
/// A persistent error forces at most one frame per this interval.
const MAX_DELAY: Duration = Duration::from_secs(1);

#[derive(Debug, Default)]
pub(super) struct SkippedFrameRetry {
    streak: u32,
    due_at: Option<Instant>,
}

impl SkippedFrameRetry {
    /// Records one draw. `transient` marks a skip worth retrying. A presented
    /// frame, or a skip that waits for its own event (occluded, unconfigured,
    /// device lost), clears the streak.
    pub(super) fn record(
        &mut self,
        presented: bool,
        transient: bool,
        now: impl FnOnce() -> Instant,
    ) {
        if presented || !transient {
            *self = Self::default();
            return;
        }
        self.streak = self.streak.saturating_add(1);
        self.due_at = Some(now() + delay(self.streak));
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        self.due_at
    }

    /// Whether to force a frame now. It fires once per recorded skip, so a
    /// forced frame that never reaches the renderer forces nothing more.
    pub(super) fn take_due(&mut self, now: impl FnOnce() -> Instant) -> bool {
        let due = self.due_at.is_some_and(|at| now() >= at);
        if due {
            self.due_at = None;
        }
        due
    }
}

/// When `draw` may configure a surface again after a failed configure or an
/// invalid acquire. Only a presented frame clears the failures: a configure
/// that succeeds but leaves acquire failing still backs off.
#[derive(Debug, Default)]
pub(super) struct ConfigureRetry {
    failures: u32,
    retry_at: Option<Instant>,
}

impl ConfigureRetry {
    /// Whether a pending configure may run now. Reads the clock only while
    /// backing off.
    pub(super) fn due(&self, now: impl FnOnce() -> Instant) -> bool {
        self.retry_at.is_none_or(|at| now() >= at)
    }

    pub(super) fn failed(&mut self, now: Instant) {
        self.failures = self.failures.saturating_add(1);
        self.retry_at = Some(now + delay(self.failures));
    }

    pub(super) fn presented(&mut self) {
        *self = Self::default();
    }

    #[cfg(feature = "test-support")]
    pub(super) fn failures(&self) -> u32 {
        self.failures
    }
}

fn delay(streak: u32) -> Duration {
    if streak <= IMMEDIATE_RETRIES {
        return Duration::ZERO;
    }
    let doublings = (streak - IMMEDIATE_RETRIES - 1).min(5);
    (FIRST_DELAY * 2u32.pow(doublings)).min(MAX_DELAY)
}

#[cfg(test)]
mod tests {
    use super::{ConfigureRetry, MAX_DELAY, SkippedFrameRetry};
    use std::time::{Duration, Instant};

    const VSYNC: Duration = Duration::from_micros(16_667);

    #[test]
    fn demand_driven_wakes_follow_backoff_and_cancel_on_present() {
        let start = Instant::now();
        let mut retry = SkippedFrameRetry::default();
        assert_eq!(retry.deadline(), None);
        for delay in [0, 0, 50, 100] {
            retry.record(false, true, || start);
            assert_eq!(retry.deadline(), Some(start + Duration::from_millis(delay)));
        }
        retry.record(true, false, || start);
        assert_eq!(retry.deadline(), None);
        retry.record(false, true, || start);
        assert_eq!(retry.deadline(), Some(start));
        assert!(retry.take_due(|| start));
        assert_eq!(retry.deadline(), None);
    }

    #[test]
    fn a_transient_skip_retries_on_the_next_tick_once() {
        let start = Instant::now();
        let mut retry = SkippedFrameRetry::default();
        retry.record(false, true, || start);
        assert!(retry.take_due(|| start + VSYNC));
        // A forced frame that never drew does not force another.
        assert!(!retry.take_due(|| start + 2 * VSYNC));
        assert!(!retry.take_due(|| start + Duration::from_secs(60)));
    }

    #[test]
    fn presented_and_waiting_skips_never_force_a_frame() {
        let start = Instant::now();
        let mut retry = SkippedFrameRetry::default();
        retry.record(true, false, || start);
        assert!(!retry.take_due(|| start + VSYNC));
        // Occluded, unconfigured or lost: the platform event redraws.
        retry.record(false, false, || start);
        assert!(!retry.take_due(|| start + Duration::from_secs(60)));
        // A presented frame cancels a pending retry and the streak.
        retry.record(false, true, || start);
        retry.record(true, true, || start);
        assert!(!retry.take_due(|| start + VSYNC));
        assert_eq!(retry.streak, 0);
    }

    #[test]
    fn normal_frames_and_idle_ticks_skip_clock_reads() {
        let mut retry = SkippedFrameRetry::default();
        retry.record(true, false, || panic!("successful draw"));
        retry.record(false, false, || panic!("waiting for an event"));
        assert!(!retry.take_due(|| panic!("idle tick")));
    }

    /// A persistent error never forces a frame every tick. After the
    /// immediate retries it backs off to one a second.
    #[test]
    fn a_persistent_error_backs_off_to_one_frame_a_second() {
        let start = Instant::now();
        let mut retry = SkippedFrameRetry::default();
        retry.record(false, true, || start);
        let mut forced = Vec::new();
        let mut now = start;
        while now < start + Duration::from_secs(10) {
            now += VSYNC;
            if retry.take_due(|| now) {
                forced.push(now);
                retry.record(false, true, || now);
            }
        }
        // Two retries on consecutive ticks, then 50, 100, 200, 400, 800 ms
        // and 1 s apart.
        assert!(forced.len() <= 16, "{} forced frames in 10 s", forced.len());
        let gaps: Vec<_> = forced.windows(2).map(|pair| pair[1] - pair[0]).collect();
        assert!(gaps[0] <= VSYNC);
        assert!(gaps[1..].iter().all(|gap| *gap > 2 * VSYNC));
        assert!(gaps.windows(2).all(|pair| pair[1] + VSYNC >= pair[0]));
        let last = *gaps.last().unwrap();
        assert!(last >= MAX_DELAY && last <= MAX_DELAY + VSYNC, "{last:?}");
    }

    #[test]
    fn a_long_streak_does_not_overflow() {
        let start = Instant::now();
        let mut retry = SkippedFrameRetry {
            streak: u32::MAX,
            due_at: None,
        };
        retry.record(false, true, || start);
        assert!(retry.take_due(|| start + MAX_DELAY));
    }

    /// An app drawing every vsync against a surface that never configures:
    /// two immediate tries, then backing off to one a second.
    #[test]
    fn a_failing_configure_backs_off_however_often_the_app_draws() {
        let start = Instant::now();
        let mut retry = ConfigureRetry::default();
        let mut attempts = Vec::new();
        let mut now = start;
        while now < start + Duration::from_secs(10) {
            if retry.due(|| now) {
                attempts.push(now);
                retry.failed(now);
            }
            now += VSYNC;
        }
        assert!(
            attempts.len() <= 16,
            "{} configures in 10 s",
            attempts.len()
        );
        assert_eq!(attempts[1] - attempts[0], VSYNC);
        let gaps: Vec<_> = attempts.windows(2).map(|pair| pair[1] - pair[0]).collect();
        let last = *gaps.last().unwrap();
        assert!(last >= MAX_DELAY && last <= MAX_DELAY + VSYNC, "{last:?}");
    }

    #[test]
    fn a_presented_frame_clears_configure_failures() {
        let start = Instant::now();
        let mut retry = ConfigureRetry::default();
        for _ in 0..4 {
            retry.failed(start);
        }
        assert!(!retry.due(|| start + VSYNC));
        retry.presented();
        assert!(retry.due(|| panic!("no backoff, no clock read")));
        // A configure that succeeds while acquire keeps failing does not
        // reset the backoff: only `presented` does.
        retry.failed(start);
        retry.failed(start);
        retry.failed(start);
        assert!(!retry.due(|| start));
    }
}
