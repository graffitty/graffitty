//! Closes the keyboard after the app returns, as Graffitty's Graffitty
//! client (`AndroidKeyboardInsets`): Android delivers the resume before
//! window focus, and a hide issued between them can detach the editor
//! without dismissing the IME's old surface. Once both the resume and the
//! focus have arrived, the keyboard is hidden up to three times, 250 ms
//! apart.
use std::time::{Duration, Instant};

/// AndroidKeyboardInsets' retry timer.
const RETRY: Duration = Duration::from_millis(250);
const ATTEMPTS: u8 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Lifecycle {
    Pause,
    Resume,
    LostFocus,
    GainedFocus,
}

#[derive(Debug)]
pub(crate) struct Recovery {
    paused: bool,
    focused: bool,
    recovering: bool,
    attempts: u8,
    /// The next hide; `None` while waiting for the resume and the focus.
    due: Option<Instant>,
}

impl Default for Recovery {
    fn default() -> Self {
        Self { paused: false, focused: true, recovering: false, attempts: 0, due: None }
    }
}

impl Recovery {
    /// A lifecycle event at `now`.
    pub(crate) fn event(&mut self, event: Lifecycle, now: Instant) {
        match event {
            // NOTIFICATION_APPLICATION_PAUSED: prepare_keyboard_close.
            Lifecycle::Pause => {
                self.paused = true;
                self.focused = false;
                self.recovering = true;
                self.attempts = 0;
                self.due = None;
            }
            Lifecycle::Resume => self.paused = false,
            Lifecycle::LostFocus => {
                self.focused = false;
                self.due = None;
            }
            Lifecycle::GainedFocus => self.focused = true,
        }
        // _resume_recovery: both arrived, and no retry is waiting.
        if self.recovering && !self.paused && self.focused && self.due.is_none() && self.attempts < ATTEMPTS {
            self.due = Some(now);
        }
    }

    /// prepare_keyboard_open: an explicit open wins over recovery.
    pub(crate) fn opened(&mut self) {
        self.recovering = false;
        self.attempts = 0;
        self.due = None;
    }

    /// AndroidKeyboardInsets._height_changed: a confirmed hide after returning
    /// ends recovery so a later form keyboard is not dismissed. Background or
    /// unfocused hides are ignored because another activity may own the IME.
    pub(crate) fn hidden(&mut self) {
        if self.recovering && !self.paused && self.focused && self.attempts > 0 {
            self.recovering = false;
            self.attempts = 0;
            self.due = None;
        }
    }

    /// When the next hide is due.
    pub(crate) fn due(&self) -> Option<Instant> {
        self.due
    }

    /// _retry_hide: whether to hide the keyboard now.
    pub(crate) fn tick(&mut self, now: Instant) -> bool {
        if !self.due.is_some_and(|due| now >= due) {
            return false;
        }
        if !self.recovering || self.paused || !self.focused || self.attempts >= ATTEMPTS {
            self.due = None;
            return false;
        }
        self.attempts += 1;
        if self.attempts < ATTEMPTS {
            self.due = Some(now + RETRY);
        } else {
            self.due = None;
            self.recovering = false;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{Lifecycle::*, Recovery, RETRY};
    use std::time::{Duration, Instant};

    fn hides(recovery: &mut Recovery, from: Instant, until: Duration) -> Vec<u128> {
        let mut at = Vec::new();
        let mut t = Duration::ZERO;
        while t <= until {
            if recovery.tick(from + t) {
                at.push(t.as_millis());
            }
            t += Duration::from_millis(10);
        }
        at
    }

    #[test]
    fn hides_three_times_once_resumed_and_focused() {
        let t = Instant::now();
        let mut recovery = Recovery::default();
        recovery.event(Pause, t);
        recovery.event(LostFocus, t);
        recovery.event(Resume, t);
        assert!(recovery.due().is_none(), "Resume precedes focus: no hide yet");
        recovery.event(GainedFocus, t);
        assert_eq!(hides(&mut recovery, t, Duration::from_secs(2)), [0, RETRY.as_millis(), 2 * RETRY.as_millis()]);
        assert!(recovery.due().is_none());
    }

    #[test]
    fn focus_before_resume_waits_for_the_resume() {
        let t = Instant::now();
        let mut recovery = Recovery::default();
        recovery.event(Pause, t);
        recovery.event(GainedFocus, t);
        assert!(recovery.due().is_none());
        recovery.event(Resume, t);
        assert_eq!(recovery.due(), Some(t));
    }

    #[test]
    fn an_explicit_open_or_lost_focus_stops_the_retries() {
        let t = Instant::now();
        let mut recovery = Recovery::default();
        recovery.event(Pause, t);
        recovery.event(Resume, t);
        recovery.event(GainedFocus, t);
        assert!(recovery.tick(t));
        recovery.opened();
        assert!(hides(&mut recovery, t, Duration::from_secs(1)).is_empty());
        recovery.event(Pause, t);
        recovery.event(Resume, t);
        recovery.event(GainedFocus, t);
        assert!(recovery.tick(t));
        recovery.event(LostFocus, t);
        assert!(hides(&mut recovery, t, Duration::from_secs(1)).is_empty());
        // Focus returns: the remaining attempts run.
        recovery.event(GainedFocus, t);
        assert_eq!(hides(&mut recovery, t, Duration::from_secs(1)), [0, RETRY.as_millis()]);
    }

    #[test]
    fn nothing_without_a_pause() {
        let t = Instant::now();
        let mut recovery = Recovery::default();
        recovery.event(Resume, t);
        recovery.event(GainedFocus, t);
        assert!(hides(&mut recovery, t, Duration::from_secs(1)).is_empty());
    }

    #[test]
    fn background_hidden_does_not_cancel_resume_dismissal() {
        let t = Instant::now();
        let mut recovery = Recovery::default();
        recovery.event(Pause, t);
        recovery.hidden();
        assert!(recovery.due().is_none(), "Background hide cannot trigger or cancel dismissal");
        recovery.event(Resume, t);
        recovery.hidden();
        assert!(recovery.due().is_none(), "Unfocused hide still waits for window focus");
        assert!(hides(&mut recovery, t, Duration::from_secs(1)).is_empty());
        recovery.event(GainedFocus, t);
        assert_eq!(recovery.due(), Some(t));
        assert!(recovery.tick(t), "Returning closes the old editor once resumed and focused");
    }

    #[test]
    fn confirmed_hidden_while_focused_finishes_recovery() {
        let t = Instant::now();
        let mut recovery = Recovery::default();
        recovery.event(Pause, t);
        recovery.event(Resume, t);
        recovery.event(GainedFocus, t);
        assert!(recovery.tick(t));
        assert!(recovery.due().is_some(), "Remaining retries stay armed until hide is confirmed");
        recovery.hidden();
        assert!(recovery.due().is_none(), "Confirmed dismissal while focused ends recovery");
        assert!(
            hides(&mut recovery, t, Duration::from_secs(1)).is_empty(),
            "No delayed retry fires after dismissal is confirmed"
        );
    }

    #[test]
    fn stale_hidden_before_first_post_resume_attempt_does_not_skip_dismissal() {
        let t = Instant::now();
        let mut recovery = Recovery::default();
        recovery.event(Pause, t);
        recovery.event(Resume, t);
        recovery.event(GainedFocus, t);
        // A background hide that drains on the resume/focus tick before attempt 1
        // must not skip the initial post-resume dismissal.
        recovery.hidden();
        assert_eq!(recovery.due(), Some(t));
        assert!(recovery.tick(t));
        assert!(recovery.due().is_some());
        recovery.hidden();
        assert!(recovery.due().is_none());
        assert!(hides(&mut recovery, t, Duration::from_secs(1)).is_empty());
    }
}
