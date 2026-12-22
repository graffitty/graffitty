//! iOS wgpu surface lifecycle, background suspension, and recovery backoff.
//!
//! Kept platform-neutral so state transitions can be unit-tested on any host:
//! - Suspends drawing on background entry and scene disconnect: intermediate
//!   textures are released and background GPU submissions are blocked. The
//!   surface stays configured; its `CAMetalLayer` survives both transitions.
//! - Foreground resume and scene reconnect only repaint. The surface is
//!   reattached or recovered only when it is missing, on device loss, or when
//!   the renderer reports it unconfigured (`WgpuRenderer::is_configured`).
//!   Transient misses follow the renderer deadline. Occlusion gets one retry.
//! - Coordinates a single deferred retry timer when recovery fails so a paused
//!   `CADisplayLink` wakes once the backoff expires.

use std::{
    cell::Cell,
    time::{Duration, Instant},
};

/// Delay before waking an idle/paused display link to retry a failed GPU recovery.
pub(crate) const RECOVERY_RETRY_DELAY: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SurfaceState {
    /// Surface is configured and ready for presentation.
    Ready,
    /// Window is foreground/active, but the surface must be (re)attached or
    /// recovered before drawing.
    NeedsSurface,
    /// Window is backgrounded or disconnected from its `UIWindowScene`; Metal
    /// commands and surface configuration are forbidden until resumed.
    Suspended,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ResumeAction {
    /// The surface is ready or a pending retry already owns recovery.
    Nothing,
    /// The kept surface is ready: apply any size change made while suspended
    /// and repaint.
    Repaint,
    /// The surface is missing or failed before: attach or recover it.
    Restore,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DrawAction {
    /// Surface is suspended: skip all Metal work.
    Skip,
    /// Surface is ready: invoke `WgpuRenderer::draw`.
    Draw,
    /// Surface needs `replace_surface` / `recover_with_config` before drawing.
    RestoreAndDraw,
    /// Recovery recently failed and backoff has not expired yet.
    BackoffWait,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PostDrawAction {
    /// Frame presented cleanly (or a dropped frame was already retried once).
    Done,
    /// Request one forced repaint on the next display-link tick (e.g. atlas
    /// reset or one dropped occluded/`Suboptimal`/`Outdated` frame).
    Repaint,
    /// Schedule a main-queue wake while the display link can be paused.
    RetryAfter(Duration),
    /// Device was lost or the renderer left its surface unconfigured:
    /// restore the surface/device immediately.
    RestoreNow,
}

/// Pure-CPU surface lifecycle tracker for an `IosWindow` (main thread only).
pub(crate) struct IosSurfaceLifecycle {
    state: Cell<SurfaceState>,
    /// The state to return to when a suspension ends.
    resume_state: Cell<SurfaceState>,
    retry_after: Cell<Option<Instant>>,
    retry_scheduled: Cell<bool>,
    /// A frame was dropped and retried since the last present.
    missed: Cell<bool>,
    frame_deadline: Cell<Option<Instant>>,
    timer_at: Cell<Option<Instant>>,
}

impl IosSurfaceLifecycle {
    pub(crate) fn new(has_renderer: bool) -> Self {
        Self {
            state: Cell::new(if has_renderer {
                SurfaceState::Ready
            } else {
                SurfaceState::NeedsSurface
            }),
            resume_state: Cell::new(SurfaceState::NeedsSurface),
            retry_after: Cell::new(None),
            retry_scheduled: Cell::new(false),
            missed: Cell::new(false),
            frame_deadline: Cell::new(None),
            timer_at: Cell::new(None),
        }
    }

    pub(crate) fn is_suspended(&self) -> bool {
        self.state.get() == SurfaceState::Suspended
    }

    /// Whether `handle_layout_change` may reconfigure the live Metal surface.
    pub(crate) fn can_configure_in_layout(&self) -> bool {
        self.state.get() == SurfaceState::Ready
    }

    /// App entered background or scene disconnected. Returns `true` when the
    /// caller should release transient GPU caches (`WgpuRenderer::clear_caches`).
    pub(crate) fn on_background(&self) -> bool {
        let prev = self.state.replace(SurfaceState::Suspended);
        self.retry_after.set(None);
        self.retry_scheduled.set(false);
        self.frame_deadline.set(None);
        self.missed.set(false);
        if prev == SurfaceState::Suspended {
            return false;
        }
        self.resume_state.set(prev);
        true
    }

    /// App returned to foreground or became active.
    pub(crate) fn on_foreground(&self) -> ResumeAction {
        // A real suspension clears the timer in on_background. A second
        // activation callback must leave a pending foreground retry alone.
        if self.retry_scheduled.get() {
            return ResumeAction::Nothing;
        }
        self.missed.set(false);
        match self.state.get() {
            SurfaceState::Suspended => {
                let resumed = self.resume_state.get();
                self.state.set(resumed);
                if resumed == SurfaceState::Ready {
                    ResumeAction::Repaint
                } else {
                    ResumeAction::Restore
                }
            }
            SurfaceState::NeedsSurface => ResumeAction::Restore,
            SurfaceState::Ready => ResumeAction::Nothing,
        }
    }

    /// Window moved into a newly connected `UIWindowScene`. The view and its
    /// `CAMetalLayer` are unchanged and layout applies any new size, so the
    /// surface is kept. A suspended window stays suspended until foreground.
    /// Returns `true` when the caller should repaint.
    pub(crate) fn on_scene_reconnected(&self) -> bool {
        if self.is_suspended() {
            return false;
        }
        self.missed.set(false);
        true
    }

    /// Decide what `PlatformWindow::draw` should do at `now`. `unusable` is
    /// true when the device is lost or the renderer has no configured surface.
    pub(crate) fn before_draw(&self, now: Instant, unusable: bool) -> DrawAction {
        if self.state.get() == SurfaceState::Suspended {
            return DrawAction::Skip;
        }
        if unusable {
            self.state.set(SurfaceState::NeedsSurface);
        }
        if self.state.get() == SurfaceState::NeedsSurface {
            if self.retry_after.get().is_some_and(|deadline| now < deadline) {
                return DrawAction::BackoffWait;
            }
            return DrawAction::RestoreAndDraw;
        }
        DrawAction::Draw
    }

    /// Surface was attached/recovered and is ready to present.
    pub(crate) fn on_surface_restored(&self) {
        self.frame_deadline.set(None);
        self.state.set(SurfaceState::Ready);
        self.retry_after.set(None);
        self.retry_scheduled.set(false);
        self.missed.set(false);
    }

    /// Surface attachment or device recovery failed at `now`. Returns `true`
    /// when the caller should schedule a `RECOVERY_RETRY_DELAY` main-queue wake.
    pub(crate) fn on_restore_failed(&self, now: Instant) -> bool {
        if self.state.get() == SurfaceState::Suspended {
            return false;
        }
        self.state.set(SurfaceState::NeedsSurface);
        self.frame_deadline.set(None);
        self.retry_after.set(Some(now + RECOVERY_RETRY_DELAY));
        !self.retry_scheduled.replace(true)
    }

    /// Deferred retry timer fired on the main queue. Returns `true` when the
    /// window still needs recovery and should wake the host display link.
    pub(crate) fn on_retry_timer_fired(&self) -> bool {
        self.retry_scheduled.set(false);
        if self.state.get() != SurfaceState::NeedsSurface {
            return false;
        }
        self.retry_after.set(None);
        true
    }

    /// A queued timer can outlive a successful draw or a suspension. Only
    /// the latest pending deadline may wake the display link.
    pub(crate) fn frame_timer(&self, now: Instant) -> PostDrawAction {
        if self.timer_at.get().is_some_and(|at| at <= now) {
            self.timer_at.set(None);
        }
        let Some(at) = self.frame_deadline.get() else { return PostDrawAction::Done };
        if self.state.get() != SurfaceState::Ready {
            return PostDrawAction::Done;
        }
        if at <= now {
            self.frame_deadline.set(None);
            return PostDrawAction::Repaint;
        }
        if self.timer_at.get().is_some_and(|armed| armed <= at) {
            return PostDrawAction::Done;
        }
        self.timer_at.set(Some(at));
        PostDrawAction::RetryAfter(at - now)
    }

    /// Record the outcome of `WgpuRenderer::draw_with_retry(scene)`. `unusable` is true
    /// when the device was lost or the renderer unconfigured its surface.
    pub(crate) fn on_draw_result(
        &self,
        presented: bool,
        unusable: bool,
        needs_redraw: bool,
        retry: Option<Instant>,
    ) -> PostDrawAction {
        self.frame_deadline.set(None);
        if presented {
            self.missed.set(false);
            self.retry_after.set(None);
            return if needs_redraw {
                PostDrawAction::Repaint
            } else {
                PostDrawAction::Done
            };
        }
        if self.state.get() == SurfaceState::Suspended {
            return PostDrawAction::Done;
        }
        if unusable {
            self.state.set(SurfaceState::NeedsSurface);
            self.missed.set(false);
            return PostDrawAction::RestoreNow;
        }
        if needs_redraw {
            self.missed.set(false);
            return PostDrawAction::Repaint;
        }
        if let Some(at) = retry {
            self.frame_deadline.set(Some(at));
            return self.frame_timer(Instant::now());
        }
        // An occluded surface gets one retry, then waits for new demand.
        if self.missed.replace(true) {
            PostDrawAction::Done
        } else {
            PostDrawAction::Repaint
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transient_skips_keep_retrying_until_present_or_background() {
        let life = IosSurfaceLifecycle::new(true);
        let now = Instant::now();
        for _ in 0..2 {
            assert_eq!(life.on_draw_result(false, false, false, Some(now)), PostDrawAction::Repaint);
        }
        let at = now + Duration::from_secs(5);
        assert!(matches!(life.on_draw_result(false, false, false, Some(at)), PostDrawAction::RetryAfter(_)));
        let later = at + RECOVERY_RETRY_DELAY;
        assert_eq!(life.on_draw_result(false, false, false, Some(later)), PostDrawAction::Done);
        assert_eq!(life.frame_timer(at), PostDrawAction::RetryAfter(RECOVERY_RETRY_DELAY));
        assert_eq!(life.frame_timer(later), PostDrawAction::Repaint);
        assert_eq!(life.frame_timer(later), PostDrawAction::Done);
        life.on_draw_result(false, false, false, Some(at));
        life.on_draw_result(true, false, false, None);
        assert_eq!(life.frame_timer(at), PostDrawAction::Done);
        life.on_draw_result(false, false, false, Some(later));
        life.on_background();
        assert_eq!(life.frame_timer(later), PostDrawAction::Done);
    }

    #[test]
    fn stale_frame_timer_cannot_interrupt_device_recovery_or_resume() {
        let life = IosSurfaceLifecycle::new(true);
        let at = Instant::now() + Duration::from_secs(5);
        assert!(matches!(life.on_draw_result(false, false, false, Some(at)), PostDrawAction::RetryAfter(_)));
        assert_eq!(life.on_draw_result(false, true, false, Some(at)), PostDrawAction::RestoreNow);
        assert!(life.on_restore_failed(at));
        assert_eq!(life.frame_timer(at), PostDrawAction::Done);
        assert_eq!(life.before_draw(at, true), DrawAction::BackoffWait);
        life.on_surface_restored();
        assert!(matches!(life.on_draw_result(false, false, false, Some(at)), PostDrawAction::RetryAfter(_)));
        life.on_background();
        assert_eq!(life.on_foreground(), ResumeAction::Repaint);
        assert_eq!(life.frame_timer(at), PostDrawAction::Done);
    }

    #[test]
    fn background_suspends_metal_and_foreground_repaints_without_restore() {
        let life = IosSurfaceLifecycle::new(true);
        let t0 = Instant::now();

        assert!(!life.is_suspended());
        assert!(life.can_configure_in_layout());
        assert_eq!(life.before_draw(t0, false), DrawAction::Draw);

        // Background suspends surface; repeated disconnect is idempotent.
        assert!(life.on_background());
        assert!(!life.on_background());
        assert!(life.is_suspended());
        assert!(!life.can_configure_in_layout());
        assert_eq!(life.before_draw(t0, false), DrawAction::Skip);
        assert_eq!(life.before_draw(t0, true), DrawAction::Skip);

        // Foreground keeps the surface: repaint, no restore; a second call is a no-op.
        assert_eq!(life.on_foreground(), ResumeAction::Repaint);
        assert!(!life.is_suspended());
        assert!(life.can_configure_in_layout());
        assert_eq!(life.before_draw(t0, false), DrawAction::Draw);
        assert_eq!(life.on_foreground(), ResumeAction::Nothing);
    }

    #[test]
    fn repeated_resumes_rearm_a_missed_frame_without_replacing_the_surface() {
        let life = IosSurfaceLifecycle::new(true);
        let start = Instant::now();
        for cycle in 0..20 {
            let now = start + Duration::from_secs(cycle);
            // Leave the single retry spent when the app goes into the background.
            assert_eq!(life.on_draw_result(false, false, false, None), PostDrawAction::Repaint);
            assert_eq!(life.on_draw_result(false, false, false, None), PostDrawAction::Done);
            assert!(life.on_background());
            if cycle % 2 == 0 {
                assert!(!life.on_scene_reconnected());
            }
            assert_eq!(life.before_draw(now, false), DrawAction::Skip);
            assert_eq!(life.on_foreground(), ResumeAction::Repaint);
            assert_eq!(life.on_foreground(), ResumeAction::Nothing);
            assert_eq!(life.before_draw(now, false), DrawAction::Draw);
        }
    }

    #[test]
    fn suspension_preserves_missing_surface_and_device_loss() {
        let t0 = Instant::now();

        // A window without a surface still restores after a background trip.
        let life = IosSurfaceLifecycle::new(false);
        assert!(life.on_background());
        assert_eq!(life.on_foreground(), ResumeAction::Restore);
        assert_eq!(life.before_draw(t0, false), DrawAction::RestoreAndDraw);

        // A device lost while suspended is recovered on the first foreground draw.
        let life = IosSurfaceLifecycle::new(true);
        assert!(life.on_background());
        assert_eq!(life.before_draw(t0, true), DrawAction::Skip);
        assert_eq!(life.on_foreground(), ResumeAction::Repaint);
        assert_eq!(life.before_draw(t0, true), DrawAction::RestoreAndDraw);
    }

    #[test]
    fn resign_active_without_background_keeps_surface_ready() {
        let life = IosSurfaceLifecycle::new(true);
        // Notification Center / Control Center dismiss: never backgrounded.
        assert_eq!(life.on_foreground(), ResumeAction::Nothing);
        assert!(life.can_configure_in_layout());
    }

    #[test]
    fn scene_reconnect_keeps_the_live_surface() {
        let life = IosSurfaceLifecycle::new(true);
        let t0 = Instant::now();

        assert!(life.on_scene_reconnected());
        assert!(life.can_configure_in_layout());
        assert_eq!(life.before_draw(t0, false), DrawAction::Draw);
    }

    #[test]
    fn scene_reconnect_while_suspended_stays_suspended() {
        let life = IosSurfaceLifecycle::new(true);
        let t0 = Instant::now();

        // didEnterBackground, sceneDidDisconnect, then a background reconnect:
        // no surface work and no draws until the scene enters the foreground.
        assert!(life.on_background());
        assert!(!life.on_background());
        assert!(!life.on_scene_reconnected());
        assert!(life.is_suspended());
        assert!(!life.can_configure_in_layout());
        assert_eq!(life.before_draw(t0, false), DrawAction::Skip);

        assert_eq!(life.on_foreground(), ResumeAction::Repaint);
        assert_eq!(life.before_draw(t0, false), DrawAction::Draw);
    }

    #[test]
    fn becoming_active_preserves_a_failed_foreground_restore_backoff() {
        let life = IosSurfaceLifecycle::new(false);
        let now = Instant::now();
        assert!(life.on_background());
        assert_eq!(life.on_foreground(), ResumeAction::Restore);
        assert!(life.on_restore_failed(now));

        // didBecomeActive follows willEnterForeground on the same resume.
        assert_eq!(life.on_foreground(), ResumeAction::Nothing);
        assert_eq!(life.before_draw(now, true), DrawAction::BackoffWait);
        assert!(life.on_retry_timer_fired());
        assert_eq!(life.before_draw(now + RECOVERY_RETRY_DELAY, true), DrawAction::RestoreAndDraw);
    }

    #[test]
    fn failed_recovery_backs_off_and_schedules_single_retry_timer() {
        let life = IosSurfaceLifecycle::new(false);
        let t0 = Instant::now();

        assert_eq!(life.before_draw(t0, false), DrawAction::RestoreAndDraw);
        assert!(life.on_restore_failed(t0));
        // Duplicate failure before timer fires does not schedule a second timer.
        assert!(!life.on_restore_failed(t0 + Duration::from_millis(10)));

        // Within backoff window, draw waits instead of thrashing Metal.
        assert_eq!(
            life.before_draw(t0 + Duration::from_millis(500), true),
            DrawAction::BackoffWait
        );

        // Retry timer clears backoff and wakes the paused display link.
        assert!(life.on_retry_timer_fired());
        assert_eq!(
            life.before_draw(t0 + Duration::from_millis(500), true),
            DrawAction::RestoreAndDraw
        );

        // If the app enters background before a scheduled timer fires, the timer is ignored.
        assert!(life.on_restore_failed(t0 + Duration::from_secs(1)));
        assert!(life.on_background());
        assert!(!life.on_retry_timer_fired());
    }

    #[test]
    fn dropped_frames_retry_once_and_never_rebuild_a_configured_surface() {
        let life = IosSurfaceLifecycle::new(true);
        let t0 = Instant::now();

        // Occluded/timed-out frames on a configured surface: one retry, then
        // wait for new demand. No restore however long it lasts.
        assert_eq!(life.on_draw_result(false, false, false, None), PostDrawAction::Repaint);
        assert_eq!(life.on_draw_result(false, false, false, None), PostDrawAction::Done);
        assert_eq!(life.on_draw_result(false, false, false, None), PostDrawAction::Done);
        assert_eq!(life.before_draw(t0, false), DrawAction::Draw);

        // A present re-arms the single retry.
        assert_eq!(life.on_draw_result(true, false, false, None), PostDrawAction::Done);
        assert_eq!(life.on_draw_result(false, false, false, None), PostDrawAction::Repaint);
    }

    #[test]
    fn unconfigured_surface_restores_immediately() {
        let life = IosSurfaceLifecycle::new(true);
        let t0 = Instant::now();

        // The renderer unconfigured its surface during the draw.
        assert_eq!(life.on_draw_result(false, true, false, None), PostDrawAction::RestoreNow);
        assert!(!life.can_configure_in_layout());
        life.on_surface_restored();

        // Found unconfigured before drawing (no draw result in between).
        assert_eq!(life.before_draw(t0, true), DrawAction::RestoreAndDraw);
        life.on_surface_restored();
        assert_eq!(life.before_draw(t0, false), DrawAction::Draw);

        // Background reconnect keeps the no-draw guard even if unconfigured.
        assert!(life.on_background());
        assert!(!life.on_scene_reconnected());
        assert_eq!(life.before_draw(t0, true), DrawAction::Skip);
    }

    #[test]
    fn device_lost_and_atlas_reset_request_expected_actions() {
        let life = IosSurfaceLifecycle::new(true);
        let t0 = Instant::now();

        assert_eq!(life.on_draw_result(false, false, true, None), PostDrawAction::Repaint);
        assert_eq!(life.on_draw_result(true, false, true, None), PostDrawAction::Repaint);
        assert_eq!(life.on_draw_result(false, true, false, None), PostDrawAction::RestoreNow);
        assert_eq!(life.before_draw(t0, true), DrawAction::RestoreAndDraw);
    }
}
