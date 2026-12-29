//! Chromium can withhold a page's last change from the capturer, most often at
//! the end of a scroll. A still page then shows an old picture until something
//! else changes. Drawing the page again once it stops brings the last picture.

use std::time::{Duration, Instant};

/// A page that just answered input, or was moving, has stopped.
const STOPPED: Duration = Duration::from_millis(150);
/// Any other change: longer than a text cursor blinks, so blinking alone never
/// draws again. Doubles while such changes go on without input.
const STILL: Duration = Duration::from_millis(1500);
const STILL_DOUBLINGS: u32 = 6;
/// How long a request waits for its frame.
const ANSWER: Duration = Duration::from_millis(150);
const TRIES: u32 = 6;
/// A request draws a nudged and an exact frame. They are no new change, however
/// late they come within this time.
const OWN_FRAMES: u32 = 2;
const OWN_TIME: Duration = Duration::from_secs(1);

#[derive(Default)]
pub struct LastPicture {
    /// Newest frame or input since the newest request.
    changed: Option<Instant>,
    /// Newest frames, oldest first.
    frames: [Option<Instant>; 3],
    /// Draw again soon after the change, not only once the page is long still.
    prompt: bool,
    /// The pointer moved since the newest request, so its frames may as well be
    /// the page's answer; `unsure` once the newest change is such a frame.
    moved: bool,
    unsure: bool,
    /// Requests in a row that no input or motion led to.
    unprompted: u32,
    /// The newest request, which try it was, and whether a frame came since.
    requested: Option<(Instant, u32)>,
    answered: bool,
    /// Frames of the requests still to come, and when the newest was made.
    own: Option<(Instant, u32)>,
}

impl LastPicture {
    pub fn frame(&mut self, now: Instant) {
        self.answered = true;
        if let Some((made, left)) = self.own && left > 0 && now - made < OWN_TIME {
            self.own = Some((made, left - 1));
            if self.moved { (self.changed, self.unsure) = (Some(now), true); }
            return;
        }
        self.unsure = false;
        self.frames.rotate_left(1);
        self.frames[2] = Some(now);
        if self.frames[0].is_some_and(|first| now - first <= STOPPED) {
            (self.prompt, self.unprompted) = (true, 0);
        }
        self.changed = Some(now);
    }

    /// Moving the pointer only matters when the page draws something for it.
    pub fn input(&mut self, now: Instant, pointer_moved: bool) {
        self.prompt = true;
        if pointer_moved {
            self.moved = true;
        } else {
            // From here on any frame can be the page's answer.
            (self.changed, self.unprompted, self.own, self.unsure) = (Some(now), 0, None, false);
        }
    }

    fn quiet(&self) -> Duration {
        if self.prompt && !self.unsure { STOPPED } else { STILL * (1 << self.unprompted.min(STILL_DOUBLINGS)) }
    }

    #[cfg(target_os = "macos")]
    pub fn deadline(&self) -> Option<Instant> {
        self.changed.map(|at| at + self.quiet())
            .or_else(|| self.requested.map(|(at, _)| at + ANSWER))
    }

    /// Whether to draw the page again now; the number tells the tries apart.
    pub fn due(&mut self, now: Instant) -> Option<u32> {
        let tries = if let Some(changed) = self.changed {
            let prompt = self.prompt && !self.unsure;
            if now - changed < self.quiet() { return None; }
            if !prompt { self.unprompted += 1; }
            0
        } else {
            let (made, tries) = self.requested?;
            if now - made < ANSWER { return None; }
            if self.answered || tries >= TRIES {
                self.requested = None;
                return None;
            }
            tries
        };
        let owed = self.own.filter(|(made, _)| now - *made < OWN_TIME).map_or(0, |(_, left)| left);
        *self = Self {
            unprompted: self.unprompted,
            requested: Some((now, tries + 1)),
            own: Some((now, owed + OWN_FRAMES)),
            ..Self::default()
        };
        Some(tries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(start: Instant, ms: u64) -> Instant { start + Duration::from_millis(ms) }

    /// Requests made over `until` ms, with frames and inputs at the given times.
    fn requests(frames: &[u64], inputs: &[(u64, bool)], answers: &[u64], until: u64) -> Vec<u64> {
        let (start, mut picture, mut made) = (Instant::now(), LastPicture::default(), Vec::new());
        for ms in 0..until {
            if frames.contains(&ms) { picture.frame(at(start, ms)); }
            for (_, moved) in inputs.iter().filter(|(when, _)| *when == ms) { picture.input(at(start, ms), *moved); }
            if made.iter().any(|made| answers.iter().any(|late| ms == made + late)) { picture.frame(at(start, ms)); }
            if picture.due(at(start, ms)).is_some() { made.push(ms); }
        }
        made
    }

    #[test]
    fn a_stopped_scroll_is_drawn_again_once() {
        let frames: Vec<_> = (0..20).map(|n| 10 + n * 16).collect();
        assert_eq!(requests(&frames, &[(0, false)], &[20, 40], 9000), [314 + 150]);
        assert_eq!(requests(&frames, &[], &[20, 40], 9000), [314 + 150]);
    }

    #[test]
    fn an_unanswered_request_is_repeated_a_few_times() {
        assert_eq!(requests(&[], &[(0, false)], &[], 9000), [150, 300, 450, 600, 750, 900]);
    }

    #[test]
    fn a_lone_change_waits_and_a_blinking_cursor_is_left_alone() {
        assert_eq!(requests(&[5], &[], &[20, 40], 9000), [1505]);
        let blinks: Vec<_> = (0..18).map(|n| n * 500).collect();
        assert!(requests(&blinks, &[], &[20, 40], 9000).is_empty());
    }

    #[test]
    fn an_untouched_page_and_a_moving_one_are_left_alone() {
        assert!(requests(&[], &[(10, true)], &[20, 40], 9000).is_empty());
        let video: Vec<_> = (0..225).map(|n| n * 40).collect();
        assert!(requests(&video, &[(10, false)], &[20, 40], 9000).is_empty());
    }

    #[test]
    fn input_during_a_request_starts_over() {
        assert_eq!(requests(&[], &[(0, false), (160, false)], &[], 500), [150, 310, 460]);
    }

    #[test]
    fn late_frames_of_a_request_do_not_ask_for_another() {
        assert_eq!(requests(&[], &[(0, false)], &[20, 180], 60000), [150]);
        assert_eq!(requests(&[5], &[], &[100, 900], 60000), [1505]);
        // Later than the next tries: those stop, and nothing starts over.
        assert_eq!(requests(&[], &[(0, false)], &[350, 370], 60000), [150, 300, 450]);
    }

    #[test]
    fn a_drag_during_a_request_is_a_new_change() {
        let frames: Vec<_> = (0..8).map(|n| 170 + n * 16).collect();
        assert_eq!(requests(&frames, &[(0, false), (160, true)], &[], 440), [150, 282 + 150]);
        // A single frame may be the request's own: wait longer.
        assert_eq!(requests(&[200], &[(0, false), (160, true)], &[], 1800), [150, 1700]);
        // A pointer that keeps moving does not make requests lead to requests.
        let moves: Vec<_> = (0..500).map(|n| (n * 10, n > 0)).collect();
        assert_eq!(requests(&[], &moves, &[20, 40], 5000).len(), 3);
    }

    #[test]
    fn a_slowly_updating_page_is_soon_left_alone() {
        let clock: Vec<_> = (0..300).map(|n| n * 2000).collect();
        assert_eq!(requests(&clock, &[], &[20, 40], 600_000).len(), 1);
    }
}
