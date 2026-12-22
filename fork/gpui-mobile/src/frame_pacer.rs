//! Frame demand gated to a vsync source, for hosts that run their own loop
//! (the Android loops in `android::jni` and `android::host`).
//!
//! [`frame_demand::FrameDemand`](crate::frame_demand::FrameDemand) is the
//! shape for a host whose frame source ticks by itself (a `CADisplayLink`):
//! demand resumes the source, the source ticks until a tick finds no demand.
//! A loop that polls an `ALooper` has no source of its own; it wants to know
//! *when* to draw. `FramePacer` answers that: demand posts one vsync callback
//! (`AChoreographer` on Android), the callback marks a frame as due, and the
//! loop draws exactly one frame per marked vsync. Demand raised while a
//! callback is posted or a frame is already due is folded into it, so a
//! window that is notified fifty times between two vsyncs still draws once.
//!
//! Waiting for a vsync only makes sense while the loop keeps up with them.
//! Once the previous frame took a whole interval or longer, the vsync it
//! would wait for has already passed, and waiting for the next one only
//! delays the frame (and the input batched behind it — GPUI stamps touches
//! when they are dispatched, and a gap over 40 ms between samples kills a
//! fling). Such demand is served at once; a loop that is behind draws
//! back-to-back, exactly as it did before pacing, and returns to vsync
//! pacing as soon as a frame fits the interval again. The first frame after
//! an idle period is served at once for the same reason.
//!
//! Without a vsync source (no looper on the thread, tests) the pacer falls
//! back to a wall clock: demand becomes due one frame interval after the
//! previous frame, and [`poll_timeout`](Self::poll_timeout) tells the loop
//! how long it may sleep before then.
//!
//! Main thread only, like everything in GPUI.

use std::{
    cell::Cell,
    time::{Duration, Instant},
};

/// Consume a renderer deadline once, leaving future wakes for the looper.
/// A successful draw or surface detach replaces the deadline with None.
pub(crate) fn take_due_retry(deadline: &mut Option<Instant>, now: impl FnOnce() -> Instant) -> bool {
    deadline.take_if(|at| *at <= now()).is_some()
}

/// An empty scene cannot replace the last visible frame. Keep an existing
/// retry alive at the renderer's slowest cadence if its wake was consumed.
pub(crate) fn retry_after_empty_scene(
    pending: Option<Instant>,
    renderer_deadline: Option<Instant>,
    now: impl FnOnce() -> Instant,
) -> Option<Instant> {
    pending.or_else(|| renderer_deadline.map(|at| at.max(now() + Duration::from_secs(1))))
}

/// Backoff before retrying a failed Android surface attach/recovery while the
/// `ANativeWindow` is still alive. Matches iOS `RECOVERY_RETRY_DELAY` and
/// `WgpuRenderer`'s device-recovery cadence.
pub(crate) const SURFACE_INIT_RETRY_DELAY: Duration = Duration::from_secs(1);

/// Tracks a pending retry after `AndroidWindow::init_window` or `open_window`
/// fails while a native surface is still live.
#[derive(Debug, Default)]
pub(crate) struct SurfaceInitRetry {
    due: Option<Instant>,
}

impl SurfaceInitRetry {
    pub(crate) const fn new() -> Self {
        Self { due: None }
    }

    /// Arm a retry after a failed surface attach, or cancel it if the native
    /// window has already gone away.
    pub(crate) fn on_failed(&mut self, has_native_window: bool, now: Instant) {
        self.due = has_native_window.then_some(now + SURFACE_INIT_RETRY_DELAY);
    }

    /// Clear any armed retry on success, a fresh `InitWindow`, or surface loss.
    pub(crate) fn clear(&mut self) {
        self.due = None;
    }

    /// Next wake time for the looper, if a retry is armed.
    pub(crate) fn due(&self) -> Option<Instant> {
        self.due
    }

    /// Consume the retry once its backoff has elapsed.
    pub(crate) fn take_due(&mut self, now: Instant) -> bool {
        take_due_retry(&mut self.due, || now)
    }
}

/// Converts a positive, finite display refresh rate in Hz into a frame
/// interval, returning `None` for non-positive or non-finite values.
pub(crate) fn interval_from_hz(hz: f32) -> Option<Duration> {
    if !hz.is_finite() || hz <= 0.0 {
        return None;
    }
    Duration::try_from_secs_f64(1.0 / f64::from(hz))
        .ok()
        .filter(|d| !d.is_zero())
}

/// Posts one vsync callback that will call [`FramePacer::on_vsync`].
pub(crate) type PostVsync = Box<dyn Fn()>;

pub(crate) struct FramePacer {
    /// `None` paces by wall clock at `interval`.
    post_vsync: Option<PostVsync>,
    /// The display's refresh interval: how long a frame may take before the
    /// next one stops waiting for a vsync, and the spacing of the fallback
    /// clock.
    interval: Cell<Duration>,
    /// A vsync callback is posted and has not fired yet.
    posted: Cell<bool>,
    /// A vsync fired (or the fallback clock ran out) and the frame it owes has
    /// not been taken yet.
    due: Cell<bool>,
    /// Clock demand uses the live interval, including changes after scheduling.
    fallback_pending: Cell<bool>,
    /// When the previous frame was taken, for spacing and overrun detection.
    last_frame_at: Cell<Option<Instant>>,
}

impl FramePacer {
    /// A pacer driven by a vsync source: `post_vsync` posts one callback that
    /// must end in [`on_vsync`](Self::on_vsync). `interval` is the display's
    /// refresh interval.
    pub(crate) fn with_vsync(post_vsync: PostVsync, interval: Duration) -> Self {
        Self {
            post_vsync: Some(post_vsync),
            interval: Cell::new(interval),
            posted: Cell::new(false),
            due: Cell::new(false),
            fallback_pending: Cell::new(false),
            last_frame_at: Cell::new(None),
        }
    }

    /// A pacer without a vsync source, spacing frames `interval` apart.
    pub(crate) fn with_clock(interval: Duration) -> Self {
        Self {
            post_vsync: None,
            interval: Cell::new(interval),
            posted: Cell::new(false),
            due: Cell::new(false),
            fallback_pending: Cell::new(false),
            last_frame_at: Cell::new(None),
        }
    }

    /// Updates the display's refresh interval (e.g. when switching between
    /// 60 Hz, 90 Hz and 120 Hz modes or under Adaptive Refresh Rate).
    pub(crate) fn set_interval(&self, interval: Duration) {
        if !interval.is_zero() {
            self.interval.set(interval);
        }
    }

    /// Records demand for a frame. The first demand since the last frame
    /// posts a vsync callback; later ones ride on it. Demand that arrives an
    /// interval or more after the last frame began is due at once (see the
    /// module docs).
    pub(crate) fn schedule(&self, now: Instant) {
        if self.posted.get() || self.due.get() || self.fallback_pending.get() {
            return;
        }
        let interval = self.interval.get();
        let interval_elapsed = self
            .last_frame_at
            .get()
            .is_none_or(|last| now.duration_since(last) >= interval);
        match &self.post_vsync {
            Some(_) if interval_elapsed => self.due.set(true),
            Some(post) => {
                self.posted.set(true);
                post();
            }
            None => self.fallback_pending.set(true),
        }
    }

    /// The posted vsync callback fired: the frame it owes is now due.
    pub(crate) fn on_vsync(&self) {
        self.posted.set(false);
        self.due.set(true);
    }

    /// Takes the due frame, if any. The loop draws when this returns `true`
    /// and only then; a frame left untaken (window inactive) stays due.
    pub(crate) fn take_frame(&self, now: Instant) -> bool {
        if self.poll_timeout(now) != Some(Duration::ZERO) {
            return false;
        }
        self.due.set(false);
        self.fallback_pending.set(false);
        self.last_frame_at.set(Some(now));
        true
    }

    /// Whether a frame is wanted: posted, due, or waiting on the fallback
    /// clock.
    #[cfg(test)]
    fn has_demand(&self) -> bool {
        self.posted.get() || self.due.get() || self.fallback_pending.get()
    }

    /// Forgets a posted callback (the vsync source may have been paused
    /// while the app was in the background) and posts afresh so demand that
    /// piled up meanwhile is served. A stale callback that fires later marks
    /// one extra frame due, which GPUI answers with a no-op when nothing is
    /// dirty.
    pub(crate) fn resume(&self, now: Instant) {
        self.posted.set(false);
        self.schedule(now);
    }

    /// How long the loop may block before it has something to do: zero while
    /// a frame is due, the time until the fallback frame otherwise, and
    /// `None` when only the vsync callback (delivered through the looper) or
    /// an unrelated wakeup can bring work.
    pub(crate) fn poll_timeout(&self, now: Instant) -> Option<Duration> {
        if self.due.get() {
            return Some(Duration::ZERO);
        }
        self.fallback_pending.get().then(|| {
            self.last_frame_at.get().map_or(Duration::ZERO, |last| {
                self.interval.get().saturating_sub(now.saturating_duration_since(last))
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, rc::Rc};

    const INTERVAL: Duration = Duration::from_millis(16);

    /// A vsync pacer that has just drawn a frame at `now`, so the next
    /// demand is inside the interval and waits for a vsync.
    fn vsync_pacer_after_frame(now: Instant) -> (FramePacer, Rc<Cell<u32>>) {
        let posts = Rc::new(Cell::new(0));
        let counter = Rc::clone(&posts);
        let pacer =
            FramePacer::with_vsync(Box::new(move || counter.set(counter.get() + 1)), INTERVAL);
        pacer.schedule(now);
        assert!(pacer.take_frame(now), "the first frame is served at once");
        (pacer, posts)
    }

    #[test]
    fn a_retry_wakes_once_and_coalesces_with_an_existing_frame() {
        let now = Instant::now();
        let (pacer, posts) = vsync_pacer_after_frame(now);
        let at = now + INTERVAL / 2;
        let mut retry = Some(at);
        assert!(!take_due_retry(&mut retry, || now));
        assert_eq!(retry, Some(at));
        pacer.schedule(now);
        if take_due_retry(&mut retry, || at) {
            pacer.schedule(at);
        }
        assert!(!take_due_retry(&mut retry, || panic!("idle clock read")));
        assert_eq!(posts.get(), 1);
        pacer.on_vsync();
        assert!(pacer.take_frame(now + INTERVAL));
        assert!(!pacer.has_demand());
    }

    #[test]
    fn empty_scenes_preserve_a_retry_without_starting_an_idle_loop() {
        let now = Instant::now();
        let later = now + INTERVAL;
        assert_eq!(retry_after_empty_scene(None, None, || panic!()), None);
        assert_eq!(retry_after_empty_scene(Some(later), Some(now), || panic!()), Some(later));
        let mut retry = retry_after_empty_scene(None, Some(now), || now);
        assert!(!take_due_retry(&mut retry, || later));
        assert!(take_due_retry(&mut retry, || now + Duration::from_secs(1)));
    }

    #[test]
    fn first_frame_does_not_wait_for_a_vsync() {
        let posts = Rc::new(Cell::new(0));
        let counter = Rc::clone(&posts);
        let pacer =
            FramePacer::with_vsync(Box::new(move || counter.set(counter.get() + 1)), INTERVAL);
        let now = Instant::now();

        pacer.schedule(now);

        assert_eq!(posts.get(), 0);
        assert_eq!(pacer.poll_timeout(now), Some(Duration::ZERO));
        assert!(pacer.take_frame(now));
    }

    #[test]
    fn demand_posts_one_callback_until_it_fires() {
        let now = Instant::now();
        let (pacer, posts) = vsync_pacer_after_frame(now);
        let now = now + Duration::from_millis(1);

        pacer.schedule(now);
        pacer.schedule(now);
        pacer.schedule(now);

        assert_eq!(posts.get(), 1);
        assert!(pacer.has_demand());
        assert!(!pacer.take_frame(now), "nothing is due before the vsync");
        assert_eq!(
            pacer.poll_timeout(now),
            None,
            "the looper delivers the vsync"
        );
    }

    #[test]
    fn vsync_makes_one_frame_due_and_the_next_demand_posts_again() {
        let now = Instant::now();
        let (pacer, posts) = vsync_pacer_after_frame(now);
        let now = now + Duration::from_millis(1);

        pacer.schedule(now);
        pacer.on_vsync();
        assert_eq!(pacer.poll_timeout(now), Some(Duration::ZERO));
        assert!(pacer.take_frame(now));
        assert!(!pacer.take_frame(now), "a vsync owes exactly one frame");
        assert!(!pacer.has_demand());

        pacer.schedule(now + Duration::from_millis(1));
        assert_eq!(posts.get(), 2);
    }

    #[test]
    fn demand_while_a_frame_is_due_does_not_post() {
        let now = Instant::now();
        let (pacer, posts) = vsync_pacer_after_frame(now);
        let now = now + Duration::from_millis(1);

        pacer.schedule(now);
        pacer.on_vsync();
        pacer.schedule(now);

        assert_eq!(posts.get(), 1);
        assert!(pacer.take_frame(now));
        assert!(!pacer.take_frame(now));
    }

    #[test]
    fn a_frame_that_overran_the_interval_is_served_at_once() {
        let now = Instant::now();
        let (pacer, posts) = vsync_pacer_after_frame(now);

        // The frame taken at `now` took 40 ms; the vsync it would wait for
        // has passed, so the demand it re-raised is due right away.
        let later = now + Duration::from_millis(40);
        pacer.schedule(later);

        assert_eq!(posts.get(), 0);
        assert_eq!(pacer.poll_timeout(later), Some(Duration::ZERO));
        assert!(pacer.take_frame(later));

        // Back within the interval: vsync pacing again.
        pacer.schedule(later + Duration::from_millis(5));
        assert_eq!(posts.get(), 1);
    }

    #[test]
    fn untaken_frame_stays_due_for_an_inactive_window() {
        let now = Instant::now();
        let (pacer, _posts) = vsync_pacer_after_frame(now);
        let now = now + Duration::from_millis(1);

        pacer.schedule(now);
        pacer.on_vsync();
        // The loop skips drawing while inactive …
        assert!(pacer.has_demand());
        // … and draws the owed frame once it is active again.
        assert!(pacer.take_frame(now + Duration::from_secs(5)));
    }

    #[test]
    fn resume_reposts_a_callback_that_may_never_fire() {
        let now = Instant::now();
        let (pacer, posts) = vsync_pacer_after_frame(now);
        let now = now + Duration::from_millis(1);

        pacer.schedule(now);
        assert_eq!(posts.get(), 1);

        pacer.resume(now);
        assert_eq!(posts.get(), 2);

        // The stale callback and the fresh one both fire: still one frame.
        pacer.on_vsync();
        pacer.on_vsync();
        assert!(pacer.take_frame(now));
        assert!(!pacer.take_frame(now));
    }

    #[test]
    fn clock_fallback_spaces_frames_by_the_interval() {
        let pacer = FramePacer::with_clock(INTERVAL);
        let t0 = Instant::now();

        pacer.schedule(t0);
        assert_eq!(pacer.poll_timeout(t0), Some(Duration::ZERO));
        assert!(pacer.take_frame(t0), "the first frame is due at once");

        pacer.schedule(t0 + Duration::from_millis(1));
        assert_eq!(
            pacer.poll_timeout(t0 + Duration::from_millis(1)),
            Some(Duration::from_millis(15))
        );
        assert!(!pacer.take_frame(t0 + Duration::from_millis(10)));
        assert!(pacer.take_frame(t0 + INTERVAL));
        assert!(!pacer.has_demand());
    }

    #[test]
    fn clock_fallback_folds_demand_into_the_pending_frame() {
        let pacer = FramePacer::with_clock(INTERVAL);
        let t0 = Instant::now();

        pacer.schedule(t0);
        pacer.schedule(t0 + Duration::from_millis(5));
        assert!(pacer.take_frame(t0 + Duration::from_millis(5)));
        assert!(!pacer.take_frame(t0 + Duration::from_millis(5)));
    }

    #[test]
    fn set_interval_adapts_overrun_threshold_and_ignores_zero() {
        let now = Instant::now();
        let (pacer, posts) = vsync_pacer_after_frame(now);

        // Switch from 16 ms (60 Hz) to 8 ms (120 Hz): a 9 ms frame now counts as an overrun.
        pacer.set_interval(Duration::from_millis(8));
        pacer.set_interval(Duration::ZERO);
        pacer.schedule(now + Duration::from_millis(9));
        assert_eq!(
            posts.get(),
            0,
            "overran the 8 ms interval so it is due immediately"
        );
        assert!(pacer.take_frame(now + Duration::from_millis(9)));

        // Switch back to 16 ms (60 Hz): a 9 ms frame now waits for the next vsync.
        pacer.set_interval(Duration::from_millis(16));
        pacer.schedule(now + Duration::from_millis(18));
        assert_eq!(
            posts.get(),
            1,
            "inside the 16 ms interval so it posts a vsync callback"
        );
    }

    #[test]
    fn set_interval_updates_clock_fallback_spacing() {
        let pacer = FramePacer::with_clock(Duration::from_millis(16));
        let t0 = Instant::now();

        pacer.schedule(t0);
        assert!(pacer.take_frame(t0));

        pacer.set_interval(Duration::from_millis(8));
        pacer.schedule(t0 + Duration::from_millis(2));
        assert_eq!(
            pacer.poll_timeout(t0 + Duration::from_millis(2)),
            Some(Duration::from_millis(6))
        );
        assert!(!pacer.take_frame(t0 + Duration::from_millis(7)));
        assert!(pacer.take_frame(t0 + Duration::from_millis(8)));
    }

    #[test]
    fn clock_update_retimes_a_frame_already_waiting() {
        let start = Instant::now();
        for (old_ms, new_ms) in [(1000, 8), (8, 1000)] {
            let old = Duration::from_millis(old_ms);
            let new = Duration::from_millis(new_ms);
            let pacer = FramePacer::with_clock(old);
            pacer.schedule(start);
            assert!(pacer.take_frame(start));
            let queued = start + Duration::from_millis(1);
            pacer.schedule(queued);
            pacer.set_interval(new);
            assert_eq!(pacer.poll_timeout(queued), Some(new - Duration::from_millis(1)));
            assert!(!pacer.take_frame(start + new - Duration::from_millis(1)));
            assert!(pacer.take_frame(start + new));
            assert!(!pacer.has_demand());
        }
    }

    #[test]
    fn interval_from_hz_converts_and_rejects_invalid_rates() {
        assert_eq!(interval_from_hz(1.0), Some(Duration::from_secs(1)));
        assert_eq!(interval_from_hz(10.0), Some(Duration::from_millis(100)));
        assert_eq!(
            interval_from_hz(59.94),
            Some(Duration::from_nanos(16_683_350))
        );
        assert_eq!(
            interval_from_hz(60.0),
            Some(Duration::from_nanos(16_666_667))
        );
        assert_eq!(
            interval_from_hz(90.0),
            Some(Duration::from_nanos(11_111_111))
        );
        assert_eq!(
            interval_from_hz(120.0),
            Some(Duration::from_nanos(8_333_333))
        );
        assert_eq!(
            interval_from_hz(144.0),
            Some(Duration::from_nanos(6_944_444))
        );
        assert_eq!(
            interval_from_hz(360.0),
            Some(Duration::from_nanos(2_777_778))
        );

        for invalid in [0.0, -60.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(interval_from_hz(invalid), None, "rejected {invalid}");
        }
    }

    #[test]
    fn surface_init_retry_arms_fires_once_and_clears_on_surface_loss() {
        let mut retry = SurfaceInitRetry::new();
        let t0 = Instant::now();

        // Failure with no live ANativeWindow does not arm a retry.
        retry.on_failed(false, t0);
        assert_eq!(retry.due(), None);
        assert!(!retry.take_due(t0 + SURFACE_INIT_RETRY_DELAY));

        // Failure with a live ANativeWindow schedules one retry after backoff.
        retry.on_failed(true, t0);
        assert_eq!(retry.due(), Some(t0 + SURFACE_INIT_RETRY_DELAY));
        assert!(!retry.take_due(t0 + SURFACE_INIT_RETRY_DELAY - Duration::from_millis(1)));
        assert!(retry.take_due(t0 + SURFACE_INIT_RETRY_DELAY));
        assert_eq!(retry.due(), None);
        assert!(!retry.take_due(t0 + SURFACE_INIT_RETRY_DELAY * 2));

        // TerminateWindow / fresh InitWindow / success cancels any pending retry.
        retry.on_failed(true, t0);
        assert!(retry.due().is_some());
        retry.clear();
        assert_eq!(retry.due(), None);
        assert!(!retry.take_due(t0 + SURFACE_INIT_RETRY_DELAY * 2));
    }
}
