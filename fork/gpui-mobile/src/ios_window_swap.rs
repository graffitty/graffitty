//! iOS window swap without a black frame (returning to the server list).
//!
//! Keep the outgoing window over the first Metal presentation. A successful
//! draw queues the drawable. UIKit can still hide the old window before that
//! drawable is visible, even with presentsWithTransaction enabled. Remove
//! the cover after one full refresh interval following the next display tick.
//! That tick can arrive before Core Animation has latched the drawable.
//!
//! A destination that cannot present (a failed drawable, a suspended or
//! recovering surface) must not leave the inert cover up for good: after
//! [`COVER_TIMEOUT`] the cover goes anyway. A late frame may then show the
//! destination's background, but the app never appears frozen.
//!
//! A scene that is not foreground-active (Control Center, a system alert, an
//! unfocused iPad window) pauses the host's display link, so the destination
//! cannot draw. Its still visible window keeps the cover with no timer
//! running, and display ticks there uncover nothing ([`Swap::pause`]).
//! Activation starts a fresh [`COVER_TIMEOUT`] and resumes the uncover ticks
//! where they stopped: a frame presented before the resign is not drawn again.
//!
//! Platform-neutral so the order of these changes is unit-tested on any host.

use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

/// Longest a cover waits for the destination's first presented frame. Also
/// bounds a blocked `nextDrawable`, which times out after one second.
pub(crate) const COVER_TIMEOUT: Duration = Duration::from_secs(1);

/// The window changes one swap makes.
pub(crate) trait SwapWindow {
    /// Hide (or show) the window.
    fn set_presented(&self, presented: bool);
    /// Keep the window above the destination, without input.
    fn hold_drawable(&self, hold: bool);
    /// Present drawables with the Core Animation transaction.
    fn present_with_transaction(&self, synchronized: bool);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Waiting,
    Queued,
    Refreshing,
}

/// What bounds a cover whose destination never presents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Clock {
    /// No swap.
    Idle,
    /// The scene is not foreground-active: no fallback runs until
    /// [`Swap::activate`].
    Paused,
    /// The fallback counts from here: the cover went up, or the scene
    /// became active again.
    Since(Instant),
}

/// The outgoing window covering a destination that has not drawn yet.
pub(crate) struct Swap<W> {
    cover: Weak<W>,
    destination: Weak<W>,
    clock: Clock,
    phase: Phase,
}

impl<W> Default for Swap<W> {
    fn default() -> Self {
        Self {
            cover: Weak::new(),
            destination: Weak::new(),
            clock: Clock::Idle,
            phase: Phase::Waiting,
        }
    }
}

impl<W: SwapWindow> Swap<W> {
    /// `cover` stays visible over `destination` until [`Swap::release`].
    /// Schedule [`Swap::expire`] after [`COVER_TIMEOUT`].
    pub(crate) fn begin(cover: &Rc<W>, destination: &Rc<W>, now: Instant) -> Self {
        Self::start(cover, destination, Clock::Since(now))
    }

    /// [`Swap::begin`] in a scene that is not foreground-active: schedule
    /// nothing; [`Swap::activate`] starts the fallback.
    pub(crate) fn begin_paused(cover: &Rc<W>, destination: &Rc<W>) -> Self {
        Self::start(cover, destination, Clock::Paused)
    }

    fn start(cover: &Rc<W>, destination: &Rc<W>, clock: Clock) -> Self {
        cover.hold_drawable(true);
        destination.present_with_transaction(true);
        Self {
            cover: Rc::downgrade(cover),
            destination: Rc::downgrade(destination),
            clock,
            phase: Phase::Waiting,
        }
    }

    /// The scene resigned active while the cover waits. Its fallback and the
    /// uncover ticks wait for [`Swap::activate`]; a presentation still counts.
    /// Timers already scheduled change nothing ([`Swap::expire`]).
    pub(crate) fn pause(&mut self) {
        if self.clock != Clock::Idle {
            self.clock = Clock::Paused;
        }
    }

    /// The scene became foreground-active. A paused cover starts a fresh
    /// fallback: true when the caller must schedule [`Swap::expire`] after
    /// [`COVER_TIMEOUT`]. A running one keeps its own timer.
    pub(crate) fn activate(&mut self, now: Instant) -> bool {
        if self.clock != Clock::Paused {
            return false;
        }
        self.clock = Clock::Since(now);
        true
    }

    /// Keep the display link awake for the uncover tick even on a static
    /// page; a paused cover lets it sleep until activation.
    pub(crate) fn did_present(&mut self, window: &Rc<W>) -> bool {
        if self.destination.ptr_eq(&Rc::downgrade(window)) {
            if self.phase == Phase::Waiting {
                self.phase = Phase::Queued;
            }
            return self.needs_tick();
        }
        false
    }

    /// Advance once per destination display tick. Repeated draws must not
    /// restart the wait, and a static page must still get its final tick.
    /// While paused nothing advances: an inactive tick never uncovers.
    pub(crate) fn display_tick(&mut self, window: &Rc<W>) -> bool {
        if self.clock == Clock::Paused || !self.destination.ptr_eq(&Rc::downgrade(window)) {
            return false;
        }
        match self.phase {
            Phase::Waiting => false,
            Phase::Queued => {
                self.phase = Phase::Refreshing;
                false
            }
            Phase::Refreshing => true,
        }
    }

    pub(crate) fn needs_tick(&self) -> bool {
        self.phase != Phase::Waiting && self.clock != Clock::Paused
    }

    /// The timeout check: past [`COVER_TIMEOUT`] in an `active` scene the
    /// swap is released and `None` returned; otherwise it is handed back. A
    /// timer left from an earlier swap or clock therefore cannot end a newer
    /// one early, and a paused cover ignores every timer. Expiring while the
    /// scene is not active pauses the cover instead of showing the
    /// destination's stale frame; nothing is rescheduled until activation.
    pub(crate) fn expire(mut self, now: Instant, active: bool) -> Option<Self> {
        match self.clock {
            Clock::Since(started) if now.saturating_duration_since(started) >= COVER_TIMEOUT => {
                if active {
                    self.release();
                    return None;
                }
                self.clock = Clock::Paused;
                Some(self)
            }
            Clock::Since(_) | Clock::Paused => Some(self),
            Clock::Idle => None,
        }
    }

    /// Uncover after the first refresh, or when the swap is cancelled.
    /// A closed window is skipped; nothing is kept alive for the swap.
    pub(crate) fn release(self) {
        if let Some(cover) = self.cover.upgrade() {
            cover.set_presented(false);
            cover.hold_drawable(false);
        }
        if let Some(destination) = self.destination.upgrade() {
            destination.present_with_transaction(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    struct Window {
        name: &'static str,
        log: Rc<RefCell<Vec<String>>>,
    }

    impl SwapWindow for Window {
        fn set_presented(&self, presented: bool) {
            self.log
                .borrow_mut()
                .push(format!("{} presented {presented}", self.name));
        }
        fn hold_drawable(&self, hold: bool) {
            self.log
                .borrow_mut()
                .push(format!("{} hold {hold}", self.name));
        }
        fn present_with_transaction(&self, synchronized: bool) {
            self.log
                .borrow_mut()
                .push(format!("{} transaction {synchronized}", self.name));
        }
    }

    fn pair() -> (Rc<Window>, Rc<Window>, Rc<RefCell<Vec<String>>>) {
        let log = Rc::new(RefCell::new(Vec::new()));
        let cover = Rc::new(Window {
            name: "workspace",
            log: log.clone(),
        });
        let destination = Rc::new(Window {
            name: "list",
            log: log.clone(),
        });
        (cover, destination, log)
    }

    #[test]
    fn a_static_destination_needs_only_one_presentation() {
        let (cover, destination, _) = pair();
        let mut swap = Swap::begin(&cover, &destination, Instant::now());
        assert!(!swap.needs_tick());
        assert!(swap.did_present(&destination));
        assert!(swap.needs_tick());
        assert!(!swap.display_tick(&destination));
        assert!(swap.needs_tick());
        assert!(swap.display_tick(&destination));
        swap.release();
    }

    #[test]
    fn only_the_destination_can_uncover_after_a_full_refresh() {
        let (cover, destination, log) = pair();
        let mut swap = Swap::begin(&cover, &destination, Instant::now());
        assert!(!swap.display_tick(&destination));
        assert!(!swap.did_present(&cover));
        assert!(!swap.display_tick(&destination));
        assert!(swap.did_present(&destination));
        assert!(!swap.display_tick(&cover));
        assert!(!swap.display_tick(&destination));
        assert!(swap.needs_tick());
        assert!(swap.did_present(&destination));
        assert!(swap.display_tick(&destination));
        assert_eq!(
            *log.borrow(),
            ["workspace hold true", "list transaction true"]
        );
        log.borrow_mut().clear();
        swap.release();
        // The cover goes before the list returns to asynchronous presentation.
        assert_eq!(
            *log.borrow(),
            [
                "workspace presented false",
                "workspace hold false",
                "list transaction false"
            ]
        );
    }

    #[test]
    fn a_closed_window_is_skipped_and_not_kept_alive() {
        let (cover, destination, log) = pair();
        let swap = Swap::begin(&cover, &destination, Instant::now());
        let closed = Rc::downgrade(&cover);
        drop(cover);
        assert!(
            closed.upgrade().is_none(),
            "the swap must not own the cover"
        );
        log.borrow_mut().clear();
        swap.release();
        assert_eq!(*log.borrow(), ["list transaction false"]);
    }

    #[test]
    fn an_empty_swap_changes_nothing() {
        Swap::<Window>::default().release();
        assert!(Swap::<Window>::default().expire(Instant::now(), true).is_none());
        assert!(!Swap::<Window>::default().activate(Instant::now()), "no swap, no fallback");
    }

    #[test]
    fn a_destination_that_never_presents_is_uncovered_after_the_timeout() {
        // A failed drawable or suspended surface never reports a frame.
        let (cover, destination, log) = pair();
        let start = Instant::now();
        let swap = Swap::begin(&cover, &destination, start);
        log.borrow_mut().clear();
        let swap = swap
            .expire(start + COVER_TIMEOUT - Duration::from_millis(1), true)
            .expect("still waiting for the first frame");
        assert!(
            log.borrow().is_empty(),
            "nothing changes before the timeout"
        );
        assert!(swap.expire(start + COVER_TIMEOUT, true).is_none());
        assert_eq!(
            *log.borrow(),
            [
                "workspace presented false",
                "workspace hold false",
                "list transaction false"
            ]
        );
    }

    #[test]
    fn an_earlier_timer_cannot_end_a_newer_swap() {
        let (cover, destination, log) = pair();
        let first = Instant::now();
        // The first swap ended normally; a second began half a timeout later.
        Swap::begin(&cover, &destination, first).release();
        let newer = Swap::begin(&destination, &cover, first + COVER_TIMEOUT / 2);
        log.borrow_mut().clear();
        // The first swap's timer fires.
        let newer = newer
            .expire(first + COVER_TIMEOUT, true)
            .expect("the newer swap keeps its cover");
        assert!(log.borrow().is_empty());
        assert!(
            newer
                .expire(first + COVER_TIMEOUT / 2 + COVER_TIMEOUT, true)
                .is_none()
        );
    }

    const UNCOVER: [&str; 3] = ["workspace presented false", "workspace hold false", "list transaction false"];

    #[test]
    fn an_inactive_scene_keeps_the_cover_until_a_fresh_fallback_after_activation() {
        // Back ends under Control Center: the display link is paused and the
        // list still holds its frame from before the workspace opened.
        let (cover, destination, log) = pair();
        let start = Instant::now();
        let swap = Swap::begin_paused(&cover, &destination);
        assert_eq!(*log.borrow(), ["workspace hold true", "list transaction true"]);
        log.borrow_mut().clear();
        // Any timer, however late, is harmless while paused.
        let mut swap = swap.expire(start + COVER_TIMEOUT * 10, true).expect("paused");
        assert!(log.borrow().is_empty());
        let active = start + COVER_TIMEOUT * 20;
        assert!(swap.activate(active), "activation schedules one fallback");
        assert!(!swap.activate(active + COVER_TIMEOUT / 2), "a second activation adds none");
        let swap = swap
            .expire(active + COVER_TIMEOUT - Duration::from_millis(1), true)
            .expect("the fallback counts from activation");
        assert!(log.borrow().is_empty());
        assert!(swap.expire(active + COVER_TIMEOUT, true).is_none());
        assert_eq!(*log.borrow(), UNCOVER);
    }

    #[test]
    fn a_fallback_that_fires_while_inactive_pauses_without_rescheduling() {
        // Began active, then the scene resigned before the list drew.
        let (cover, destination, log) = pair();
        let start = Instant::now();
        let swap = Swap::begin(&cover, &destination, start);
        log.borrow_mut().clear();
        let mut swap = swap.expire(start + COVER_TIMEOUT, false).expect("kept while inactive");
        assert!(log.borrow().is_empty());
        assert!(swap.activate(start + COVER_TIMEOUT * 3), "activation re-arms it");
        // A timer from before activation cannot end the fresh fallback.
        let swap = swap.expire(start + COVER_TIMEOUT * 3, true).expect("fresh");
        assert!(swap.expire(start + COVER_TIMEOUT * 4, true).is_none());
        assert_eq!(*log.borrow(), UNCOVER);
    }

    #[test]
    fn a_cover_begun_inactive_uncovers_after_activation_and_a_presentation() {
        // A host that ticks while inactive draws the destination; the
        // uncover waits for activation, then needs no new presentation.
        let (cover, destination, log) = pair();
        let mut swap = Swap::begin_paused(&cover, &destination);
        assert!(!swap.did_present(&destination));
        assert!(!swap.display_tick(&destination));
        assert!(swap.activate(Instant::now()));
        assert!(!swap.display_tick(&destination));
        assert!(swap.display_tick(&destination));
        log.borrow_mut().clear();
        swap.release();
        assert_eq!(*log.borrow(), UNCOVER);
    }

    #[test]
    fn a_resign_during_a_pending_back_keeps_the_cover_and_rearms_on_activation() {
        let (cover, destination, log) = pair();
        let start = Instant::now();
        let mut swap = Swap::begin(&cover, &destination, start);
        log.borrow_mut().clear();
        // Control Center comes down before the list has drawn.
        swap.pause();
        // The begin timer fires, harmlessly, whatever the scene reports.
        let mut swap = swap.expire(start + COVER_TIMEOUT, true).expect("paused");
        assert!(log.borrow().is_empty());
        let active = start + COVER_TIMEOUT * 5;
        assert!(swap.activate(active), "one fresh fallback");
        let swap = swap.expire(active + COVER_TIMEOUT / 2, true).expect("the fresh fallback is still running");
        assert!(log.borrow().is_empty());
        assert!(swap.expire(active + COVER_TIMEOUT, true).is_none());
        assert_eq!(*log.borrow(), UNCOVER);
    }

    #[test]
    fn inactive_ticks_uncover_nothing_and_let_the_display_link_sleep() {
        let (cover, destination, log) = pair();
        let mut swap = Swap::begin(&cover, &destination, Instant::now());
        swap.pause();
        // A host still ticking while inactive: the list draws, nothing uncovers.
        assert!(!swap.did_present(&destination), "no tick is requested while paused");
        assert!(!swap.needs_tick());
        for _ in 0..3 {
            assert!(!swap.display_tick(&destination));
        }
        assert_eq!(*log.borrow(), ["workspace hold true", "list transaction true"]);
        // Activation resumes the full refresh after that presentation.
        assert!(swap.activate(Instant::now()));
        assert!(swap.needs_tick());
        assert!(!swap.display_tick(&destination));
        assert!(swap.display_tick(&destination));
    }

    #[test]
    fn a_static_page_presented_before_the_resign_uncovers_without_a_redraw() {
        let (cover, destination, _) = pair();
        let mut swap = Swap::begin(&cover, &destination, Instant::now());
        assert!(swap.did_present(&destination));
        assert!(!swap.display_tick(&destination), "the drawable is queued");
        swap.pause();
        assert!(!swap.display_tick(&destination), "the resign stops the uncover tick");
        assert!(swap.activate(Instant::now()));
        // The host unpauses its link on activation: the next tick uncovers,
        // with no new presentation.
        assert!(swap.needs_tick());
        assert!(swap.display_tick(&destination));
    }

    #[test]
    fn pausing_without_a_swap_arms_nothing() {
        let mut swap = Swap::<Window>::default();
        swap.pause();
        assert!(!swap.activate(Instant::now()));
        assert!(swap.expire(Instant::now(), true).is_none());
    }

    #[test]
    fn a_paused_swap_owns_neither_window() {
        let (cover, destination, log) = pair();
        let swap = Swap::begin_paused(&cover, &destination);
        let (closed_cover, closed_destination) = (Rc::downgrade(&cover), Rc::downgrade(&destination));
        drop((cover, destination));
        assert!(closed_cover.upgrade().is_none() && closed_destination.upgrade().is_none());
        log.borrow_mut().clear();
        swap.release();
        assert!(log.borrow().is_empty());
    }
}
