//! Touches to GPUI pointer events.
//!
//! - Tap: a left click where the finger lifted (double taps count up).
//! - Drag past the slop with one or more fingers: precise scrolling with
//!   `Started`/`Moved`/`Ended` phases, then momentum phases after a fling
//!   ([`fling::ScrollMotion`], the terminals' model).
//! - A touch on a glide stops it and is not a tap (GE-09); held still it is
//!   a long press, dragged it scrolls.
//! - Hold still for [`LONG_PRESS`], then move: a left-button drag (selection,
//!   dividers, tab drags). Hold and lift without moving: a right click.
//! - A window may take a contact first (`Window::cancel_touch`): it ends with
//!   no click, drag or right click. Selectable text takes a finger held just
//!   under [`LONG_PRESS`] to select a word at once (GE-13).

#![cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]

mod fling;

use gpui::{
    Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, PlatformInput,
    Point, ScrollDelta, ScrollEvent, ScrollSource, TouchPhase, point, px,
};
use fling::ScrollMotion;
use std::time::{Duration, Instant};

/// Movement, in logical pixels, that turns a press into a scroll.
pub(crate) const SLOP: f32 = 10.;
/// A still press this long becomes a drag or a right click.
pub(crate) const LONG_PRESS: Duration = Duration::from_millis(450);
/// A second tap within this time and distance counts as a double click.
const MULTI_TAP_TIME: Duration = Duration::from_millis(350);
const MULTI_TAP_DISTANCE: f32 = 24.;

fn travel(delta: Point<Pixels>) -> Point<f32> {
    point(f32::from(delta.x), f32::from(delta.y))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TouchStage {
    Began,
    Moved,
    Ended,
    Cancelled,
}

#[derive(Debug)]
enum Mode {
    Idle,
    /// A finger is down and has not moved past the slop.
    Pressed { start: Point<Pixels>, at: Instant },
    /// Scrolling anchored at `anchor` (where the gesture began) so narrow
    /// scrollers do not lose scroll capture if the finger drifts outside them.
    Scrolling { anchor: Point<Pixels>, last: Point<Pixels> },
    Dragging { owner: u64 },
}

/// Touch state for one surface.
#[derive(Debug)]
pub(crate) struct Gestures {
    touches: Vec<(u64, Point<Pixels>)>,
    mode: Mode,
    motion: ScrollMotion,
    /// Where the running momentum scrolls; `None` once it ended.
    momentum: Option<Point<Pixels>>,
    /// This press landed on a glide: it braked, so lifting is not a tap.
    braked: bool,
    last_tap: Option<(Instant, Point<Pixels>, usize)>,
    /// Zero of the millisecond clock [`ScrollMotion`] runs on.
    epoch: Instant,
}

impl Default for Gestures {
    fn default() -> Self {
        Self {
            touches: Vec::new(),
            mode: Mode::Idle,
            motion: ScrollMotion::default(),
            momentum: None,
            braked: false,
            last_tap: None,
            epoch: Instant::now(),
        }
    }
}

impl Gestures {
    /// Whether momentum still needs frames.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn animating(&self) -> bool {
        self.momentum.is_some()
    }

    /// A finger landing now brakes a glide: it stops the content and is
    /// not a tap.
    pub(crate) fn brakes(&self) -> bool {
        matches!(self.mode, Mode::Idle) && self.motion.velocity() != point(0., 0.)
    }

    fn ms(&self, now: Instant) -> i64 {
        now.saturating_duration_since(self.epoch).as_millis() as i64
    }

    /// The content under the glide moved nothing (it hit an end): the glide
    /// stops there, so the next tap is a tap, not a brake. Its
    /// `MomentumEnded` follows on the next [`Self::tick`].
    pub(crate) fn stop_momentum(&mut self) {
        if self.momentum.is_some() {
            self.motion.stop();
        }
    }

    fn centroid(&self) -> Point<Pixels> {
        let count = self.touches.len().max(1) as f32;
        let (x, y) = self
            .touches
            .iter()
            .fold((0., 0.), |(x, y), (_, p)| (x + f32::from(p.x), y + f32::from(p.y)));
        point(px(x / count), px(y / count))
    }

    fn scroll(position: Point<Pixels>, delta: Point<Pixels>, phase: TouchPhase, modifiers: Modifiers) -> PlatformInput {
        PlatformInput::Scroll(ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(delta),
            modifiers,
            touch_phase: phase,
            source: ScrollSource::Touch,
        })
    }

    /// Feeds one touch; returns the pointer events it produces.
    pub(crate) fn touch(
        &mut self,
        id: u64,
        stage: TouchStage,
        position: Point<Pixels>,
        now: Instant,
        modifiers: Modifiers,
    ) -> Vec<PlatformInput> {
        if matches!(self.mode, Mode::Dragging { owner } if owner != id) {
            return Vec::new();
        }
        let mut out = Vec::new();
        let ms = self.ms(now);
        match stage {
            TouchStage::Began => {
                if let Some(anchor) = self.momentum.take() {
                    out.push(Self::scroll(anchor, point(px(0.), px(0.)), TouchPhase::MomentumEnded, modifiers));
                }
                self.touches.retain(|(t, _)| *t != id);
                self.touches.push((id, position));
                match self.mode {
                    Mode::Idle => {
                        // Touching moving content brakes it; it must not
                        // also click that content (scene-core's touch.rs).
                        self.braked = self.brakes();
                        self.motion.begin(ms);
                        out.push(PlatformInput::TouchMouseMove(MouseMoveEvent { position, pressed_button: None, modifiers }));
                        self.mode = Mode::Pressed { start: position, at: now };
                    }
                    // A second finger scrolls from the fingers' centre.
                    Mode::Pressed { .. } => {
                        let centre = self.centroid();
                        out.push(Self::scroll(centre, point(px(0.), px(0.)), TouchPhase::Started, modifiers));
                        self.mode = Mode::Scrolling { anchor: centre, last: centre };
                        self.motion.reset_samples(ms);
                    }
                    Mode::Scrolling { anchor, .. } => {
                        let centre = self.centroid();
                        self.mode = Mode::Scrolling { anchor, last: centre };
                        self.motion.reset_samples(ms);
                    }
                    Mode::Dragging { .. } => {}
                }
            }
            TouchStage::Moved => {
                let Some(entry) = self.touches.iter_mut().find(|(t, _)| *t == id) else {
                    return out;
                };
                entry.1 = position;
                match self.mode {
                    Mode::Idle => {}
                    Mode::Pressed { start, at } => {
                        // The fling measures the drag from its first move.
                        self.motion.sample(travel(position - start), ms);
                        let distance = (position - start).magnitude() as f32;
                        if now.duration_since(at) >= LONG_PRESS && distance > 1. {
                            out.push(PlatformInput::MouseDown(MouseDownEvent {
                                button: MouseButton::Left,
                                position: start,
                                modifiers,
                                click_count: 1,
                                first_mouse: false,
                            }));
                            out.push(PlatformInput::TouchMouseMove(MouseMoveEvent {
                                position,
                                pressed_button: Some(MouseButton::Left),
                                modifiers,
                            }));
                            self.mode = Mode::Dragging { owner: id };
                        } else if distance > SLOP {
                            out.push(Self::scroll(start, position - start, TouchPhase::Started, modifiers));
                            self.mode = Mode::Scrolling { anchor: start, last: position };
                            self.motion.track(travel(position - start), ms);
                        }
                    }
                    Mode::Scrolling { anchor, last } => {
                        let centre = self.centroid();
                        if centre != last {
                            out.push(Self::scroll(anchor, centre - last, TouchPhase::Moved, modifiers));
                            self.mode = Mode::Scrolling { anchor, last: centre };
                            self.motion.track(travel(centre - last), ms);
                        }
                    }
                    Mode::Dragging { .. } => out.push(PlatformInput::TouchMouseMove(MouseMoveEvent {
                        position,
                        pressed_button: Some(MouseButton::Left),
                        modifiers,
                    })),
                }
            }
            TouchStage::Ended | TouchStage::Cancelled => {
                if !self.touches.iter().any(|(t, _)| *t == id) {
                    return out;
                }
                self.touches.retain(|(t, _)| *t != id);
                let cancelled = stage == TouchStage::Cancelled;
                match self.mode {
                    Mode::Idle => {}
                    Mode::Pressed { start, at } => {
                        self.mode = Mode::Idle;
                        if cancelled {
                            return out;
                        }
                        if now.duration_since(at) >= LONG_PRESS {
                            for button_up in [false, true] {
                                let event = if button_up {
                                    PlatformInput::MouseUp(MouseUpEvent { button: MouseButton::Right, position: start, modifiers, click_count: 1 })
                                } else {
                                    PlatformInput::MouseDown(MouseDownEvent { button: MouseButton::Right, position: start, modifiers, click_count: 1, first_mouse: false })
                                };
                                out.push(event);
                            }
                            self.last_tap = None;
                            return out;
                        }
                        if self.braked {
                            self.last_tap = None;
                            return out;
                        }
                        let click_count = match self.last_tap {
                            Some((time, place, count))
                                if now.duration_since(time) <= MULTI_TAP_TIME
                                    && ((place - start).magnitude() as f32) <= MULTI_TAP_DISTANCE =>
                            {
                                count + 1
                            }
                            _ => 1,
                        };
                        self.last_tap = Some((now, start, click_count));
                        out.push(PlatformInput::MouseDown(MouseDownEvent {
                            button: MouseButton::Left,
                            position: start,
                            modifiers,
                            click_count,
                            first_mouse: false,
                        }));
                        out.push(PlatformInput::MouseUp(MouseUpEvent {
                            button: MouseButton::Left,
                            position: start,
                            modifiers,
                            click_count,
                        }));
                    }
                    Mode::Scrolling { anchor, last } => {
                        if !self.touches.is_empty() {
                            // Remaining fingers continue from their own centre.
                            let centre = self.centroid();
                            self.mode = Mode::Scrolling { anchor, last: centre };
                            self.motion.reset_samples(ms);
                            return out;
                        }
                        if !cancelled && position != last {
                            let delta = position - last;
                            self.motion.track(travel(delta), ms);
                            out.push(Self::scroll(anchor, delta, TouchPhase::Moved, modifiers));
                        }
                        self.mode = Mode::Idle;
                        out.push(Self::scroll(anchor, point(px(0.), px(0.)), TouchPhase::Ended, modifiers));
                        if cancelled {
                            self.motion.stop();
                        } else {
                            self.motion.release(ms);
                        }
                        if self.motion.velocity() != point(0., 0.) {
                            out.push(Self::scroll(anchor, point(px(0.), px(0.)), TouchPhase::MomentumStarted, modifiers));
                            self.momentum = Some(anchor);
                        }
                    }
                    Mode::Dragging { .. } => {
                        if self.touches.is_empty() {
                            self.mode = Mode::Idle;
                            // A canceled drag lets go off the screen, so
                            // nothing under the finger takes it as a drop.
                            let position = if cancelled { point(px(-100_000.), px(-100_000.)) } else { position };
                            out.push(PlatformInput::MouseUp(MouseUpEvent {
                                button: MouseButton::Left,
                                position,
                                modifiers,
                                click_count: 1,
                            }));
                        }
                    }
                }
            }
        }
        out
    }

    /// Advances momentum to `now`; returns its next scroll event. The glide's
    /// last step is a move; the tick after it ends the momentum.
    pub(crate) fn tick(&mut self, now: Instant, modifiers: Modifiers) -> Option<PlatformInput> {
        let anchor = self.momentum?;
        let ms = self.ms(now);
        let delta = self.motion.advance(ms);
        if delta != point(0., 0.) {
            return Some(Self::scroll(anchor, point(px(delta.x), px(delta.y)), TouchPhase::MomentumMoved, modifiers));
        }
        if self.motion.velocity() != point(0., 0.) {
            return None;
        }
        self.momentum = None;
        Some(Self::scroll(anchor, point(px(0.), px(0.)), TouchPhase::MomentumEnded, modifiers))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(start: Instant, ms: u64) -> Instant {
        start + Duration::from_millis(ms)
    }

    fn delta(event: &ScrollEvent) -> Point<Pixels> {
        match event.delta {
            ScrollDelta::Pixels(delta) => delta,
            ScrollDelta::Lines(_) => unreachable!(),
        }
    }

    fn kinds(events: &[PlatformInput]) -> Vec<String> {
        events
            .iter()
            .map(|event| match event {
                PlatformInput::MouseDown(e) => format!("down:{:?}:{}", e.button, e.click_count),
                PlatformInput::MouseUp(e) => format!("up:{:?}", e.button),
                PlatformInput::TouchMouseMove(e) => format!("move:{:?}", e.pressed_button),
                PlatformInput::Scroll(e) => format!("scroll:{:?}", e.touch_phase),
                _ => "other".into(),
            })
            .collect()
    }

    #[test]
    fn tap_clicks_and_double_tap_counts() {
        let mut g = Gestures::default();
        let t = Instant::now();
        let m = Modifiers::default();
        let p = point(px(50.), px(60.));
        assert_eq!(kinds(&g.touch(1, TouchStage::Began, p, t, m)), ["move:None"]);
        assert_eq!(kinds(&g.touch(1, TouchStage::Ended, p, at(t, 80), m)), ["down:Left:1", "up:Left"]);
        g.touch(2, TouchStage::Began, p, at(t, 200), m);
        assert_eq!(kinds(&g.touch(2, TouchStage::Ended, p, at(t, 260), m)), ["down:Left:2", "up:Left"]);
    }

    #[test]
    fn small_jitter_is_still_a_tap() {
        let mut g = Gestures::default();
        let t = Instant::now();
        let m = Modifiers::default();
        g.touch(1, TouchStage::Began, point(px(10.), px(10.)), t, m);
        assert!(g.touch(1, TouchStage::Moved, point(px(14.), px(13.)), at(t, 30), m).is_empty());
        assert_eq!(kinds(&g.touch(1, TouchStage::Ended, point(px(14.), px(13.)), at(t, 60), m)), ["down:Left:1", "up:Left"]);
    }

    #[test]
    fn drag_scrolls_by_finger_movement() {
        let mut g = Gestures::default();
        let t = Instant::now();
        let m = Modifiers::default();
        g.touch(1, TouchStage::Began, point(px(100.), px(100.)), t, m);
        let started = g.touch(1, TouchStage::Moved, point(px(100.), px(130.)), at(t, 20), m);
        assert_eq!(kinds(&started), ["scroll:Started"]);
        let PlatformInput::Scroll(e) = &started[0] else { unreachable!() };
        assert_eq!(delta(e), point(px(0.), px(30.)));
        let moved = g.touch(1, TouchStage::Moved, point(px(100.), px(120.)), at(t, 40), m);
        let PlatformInput::Scroll(e) = &moved[0] else { unreachable!() };
        assert!(matches!(e.touch_phase, TouchPhase::Moved));
        assert_eq!(delta(e), point(px(0.), px(-10.)));
        // A slow release ends without momentum.
        let ended = g.touch(1, TouchStage::Ended, point(px(100.), px(120.)), at(t, 400), m);
        assert_eq!(kinds(&ended), ["scroll:Ended"]);
        assert!(!g.animating());
    }

    #[test]
    fn scroll_stays_anchored_to_start_when_finger_drifts() {
        let mut g = Gestures::default();
        let t = Instant::now();
        let m = Modifiers::default();
        let start = point(px(100.), px(780.));
        g.touch(1, TouchStage::Began, start, t, m);
        let started = g.touch(1, TouchStage::Moved, point(px(130.), px(740.)), at(t, 16), m);
        let PlatformInput::Scroll(e) = &started[0] else { unreachable!() };
        assert_eq!(e.position, start);
        let moved = g.touch(1, TouchStage::Moved, point(px(180.), px(700.)), at(t, 32), m);
        let PlatformInput::Scroll(e) = &moved[0] else { unreachable!() };
        assert_eq!(e.position, start);
        let ended = g.touch(1, TouchStage::Ended, point(px(220.), px(680.)), at(t, 48), m);
        let PlatformInput::Scroll(e) = &ended[0] else { unreachable!() };
        assert_eq!(e.position, start);
        if let Some(PlatformInput::Scroll(tick)) = g.tick(at(t, 64), m) {
            assert_eq!(tick.position, start);
        }
    }

    #[test]
    fn fling_runs_momentum_until_it_stops() {
        let mut g = Gestures::default();
        let t = Instant::now();
        let m = Modifiers::default();
        g.touch(1, TouchStage::Began, point(px(100.), px(400.)), t, m);
        for (i, y) in [380., 340., 300., 260.].into_iter().enumerate() {
            g.touch(1, TouchStage::Moved, point(px(100.), px(y)), at(t, 16 * (i as u64 + 1)), m);
        }
        let ended = g.touch(1, TouchStage::Ended, point(px(100.), px(260.)), at(t, 70), m);
        assert_eq!(kinds(&ended), ["scroll:Ended", "scroll:MomentumStarted"]);
        assert!(g.animating());
        let PlatformInput::Scroll(first) = g.tick(at(t, 86), m).unwrap() else { unreachable!() };
        assert!(matches!(first.touch_phase, TouchPhase::MomentumMoved));
        assert!(delta(&first).y < px(0.), "momentum keeps the fling's direction");
        let mut ms = 86;
        let mut last = None;
        while g.animating() && ms < 20_000 {
            ms += 16;
            last = g.tick(at(t, ms), m);
        }
        let Some(PlatformInput::Scroll(e)) = last else { unreachable!() };
        assert!(matches!(e.touch_phase, TouchPhase::MomentumEnded));
    }

    #[test]
    fn new_touch_stops_momentum() {
        let mut g = Gestures::default();
        let t = Instant::now();
        let m = Modifiers::default();
        g.touch(1, TouchStage::Began, point(px(0.), px(400.)), t, m);
        g.touch(1, TouchStage::Moved, point(px(0.), px(300.)), at(t, 16), m);
        g.touch(1, TouchStage::Moved, point(px(0.), px(200.)), at(t, 32), m);
        g.touch(1, TouchStage::Ended, point(px(0.), px(200.)), at(t, 40), m);
        assert!(g.animating());
        let events = g.touch(2, TouchStage::Began, point(px(0.), px(200.)), at(t, 60), m);
        assert_eq!(kinds(&events), ["scroll:MomentumEnded", "move:None"]);
        assert!(!g.animating());
    }

    /// A one-finger flick up a list, lifted at 40 ms.
    fn flick(g: &mut Gestures, t: Instant, m: Modifiers) {
        g.touch(1, TouchStage::Began, point(px(0.), px(400.)), t, m);
        g.touch(1, TouchStage::Moved, point(px(0.), px(300.)), at(t, 16), m);
        g.touch(1, TouchStage::Moved, point(px(0.), px(200.)), at(t, 32), m);
        g.touch(1, TouchStage::Ended, point(px(0.), px(200.)), at(t, 40), m);
    }

    /// GE-09: a tap on a gliding list stops it and does not click the row.
    #[test]
    fn a_tap_on_a_glide_brakes_without_clicking() {
        let mut g = Gestures::default();
        let t = Instant::now();
        let m = Modifiers::default();
        flick(&mut g, t, m);
        g.tick(at(t, 56), m);
        let p = point(px(0.), px(200.));
        assert_eq!(kinds(&g.touch(2, TouchStage::Began, p, at(t, 80), m)), ["scroll:MomentumEnded", "move:None"]);
        assert!(g.touch(2, TouchStage::Ended, p, at(t, 140), m).is_empty());
        assert!(g.tick(at(t, 160), m).is_none(), "the glide stays stopped");
        // The list rests now: the next tap clicks, as a first tap.
        g.touch(3, TouchStage::Began, p, at(t, 200), m);
        assert_eq!(kinds(&g.touch(3, TouchStage::Ended, p, at(t, 240), m)), ["down:Left:1", "up:Left"]);
    }

    /// GE-09: a raw contact can tell, before the recognizer sees it, that
    /// it only brakes; a glide stopped at an end no longer brakes.
    #[test]
    fn a_landing_finger_knows_it_only_brakes() {
        let t = Instant::now();
        let m = Modifiers::default();
        let p = point(px(0.), px(200.));
        let mut g = Gestures::default();
        assert!(!g.brakes(), "nothing glides");
        flick(&mut g, t, m);
        assert!(g.brakes());
        g.touch(2, TouchStage::Began, p, at(t, 60), m);
        assert!(!g.brakes(), "a finger is down");
        g.touch(2, TouchStage::Ended, p, at(t, 100), m);
        assert!(!g.brakes(), "the braked glide is over");
        flick(&mut g, at(t, 200), m);
        g.stop_momentum();
        assert!(!g.brakes(), "stopped at an end");
    }

    /// GE-09: a braking finger held still is a long press; dragged, it scrolls.
    #[test]
    fn a_braking_finger_can_still_long_press_or_scroll() {
        let t = Instant::now();
        let m = Modifiers::default();
        let p = point(px(0.), px(200.));
        let mut g = Gestures::default();
        flick(&mut g, t, m);
        g.touch(2, TouchStage::Began, p, at(t, 60), m);
        assert_eq!(kinds(&g.touch(2, TouchStage::Ended, p, at(t, 600), m)), ["down:Right:1", "up:Right"]);
        let mut g = Gestures::default();
        flick(&mut g, t, m);
        g.touch(2, TouchStage::Began, p, at(t, 60), m);
        let events = g.touch(2, TouchStage::Moved, point(px(0.), px(240.)), at(t, 80), m);
        assert_eq!(kinds(&events), ["scroll:Started"]);
    }

    /// GE-10/12: a glide whose content stopped moving ends, and the next
    /// tap clicks instead of braking.
    #[test]
    fn a_glide_stopped_at_an_end_lets_the_next_tap_click() {
        let mut g = Gestures::default();
        let t = Instant::now();
        let m = Modifiers::default();
        flick(&mut g, t, m);
        g.tick(at(t, 56), m);
        g.stop_momentum();
        let Some(PlatformInput::Scroll(e)) = g.tick(at(t, 72), m) else { panic!("no end") };
        assert!(matches!(e.touch_phase, TouchPhase::MomentumEnded));
        assert!(!g.animating());
        let p = point(px(0.), px(200.));
        assert_eq!(kinds(&g.touch(2, TouchStage::Began, p, at(t, 80), m)), ["move:None"]);
        assert_eq!(kinds(&g.touch(2, TouchStage::Ended, p, at(t, 120), m)), ["down:Left:1", "up:Left"]);
    }

    #[test]
    fn lift_applies_the_final_movement_before_launching_momentum() {
        let mut g = Gestures::default();
        let t = Instant::now();
        let m = Modifiers::default();
        g.touch(1, TouchStage::Began, point(px(0.), px(400.)), t, m);
        g.touch(1, TouchStage::Moved, point(px(0.), px(375.)), at(t, 20), m);
        let up = g.touch(1, TouchStage::Ended, point(px(0.), px(350.)), at(t, 40), m);
        assert_eq!(kinds(&up), ["scroll:Moved", "scroll:Ended", "scroll:MomentumStarted"]);
        assert!(g.tick(at(t, 56), m).is_some());
    }

    /// GE-09: holding still 80 ms before lifting does not glide.
    #[test]
    fn a_rest_before_lifting_does_not_glide() {
        let mut g = Gestures::default();
        let t = Instant::now();
        let m = Modifiers::default();
        g.touch(1, TouchStage::Began, point(px(0.), px(400.)), t, m);
        g.touch(1, TouchStage::Moved, point(px(0.), px(300.)), at(t, 16), m);
        g.touch(1, TouchStage::Moved, point(px(0.), px(200.)), at(t, 32), m);
        assert_eq!(kinds(&g.touch(1, TouchStage::Ended, point(px(0.), px(200.)), at(t, 112), m)), ["scroll:Ended"]);
        assert!(!g.animating());
    }

    #[test]
    fn long_press_then_move_drags_with_left_button() {
        let mut g = Gestures::default();
        let t = Instant::now();
        let m = Modifiers::default();
        g.touch(1, TouchStage::Began, point(px(10.), px(10.)), t, m);
        let events = g.touch(1, TouchStage::Moved, point(px(12.), px(10.)), at(t, 500), m);
        assert_eq!(kinds(&events), ["down:Left:1", "move:Some(Left)"]);
        let events = g.touch(1, TouchStage::Moved, point(px(80.), px(10.)), at(t, 520), m);
        assert_eq!(kinds(&events), ["move:Some(Left)"]);
        assert_eq!(kinds(&g.touch(1, TouchStage::Ended, point(px(80.), px(10.)), at(t, 540), m)), ["up:Left"]);
    }

    #[test]
    fn long_press_without_moving_is_a_right_click() {
        let mut g = Gestures::default();
        let t = Instant::now();
        let m = Modifiers::default();
        g.touch(1, TouchStage::Began, point(px(10.), px(10.)), t, m);
        let events = g.touch(1, TouchStage::Ended, point(px(10.), px(10.)), at(t, 600), m);
        assert_eq!(kinds(&events), ["down:Right:1", "up:Right"]);
    }

    /// GE-13: selectable text takes a still finger just before the long
    /// press; the recognizer then neither clicks, drags nor right-clicks.
    #[test]
    fn a_held_contact_the_window_takes_ends_silently() {
        let mut g = Gestures::default();
        let t = Instant::now();
        let m = Modifiers::default();
        let p = point(px(10.), px(10.));
        g.touch(1, TouchStage::Began, p, t, m);
        assert!(g.touch(1, TouchStage::Moved, point(px(14.), px(10.)), at(t, 440), m).is_empty());
        assert!(g.touch(1, TouchStage::Cancelled, p, at(t, 441), m).is_empty());
        // The text owns the rest of the contact.
        assert!(g.touch(1, TouchStage::Moved, point(px(90.), px(10.)), at(t, 600), m).is_empty());
        assert!(g.touch(1, TouchStage::Ended, point(px(90.), px(10.)), at(t, 700), m).is_empty());
        // The next touch is a fresh tap.
        g.touch(2, TouchStage::Began, p, at(t, 800), m);
        assert_eq!(kinds(&g.touch(2, TouchStage::Ended, p, at(t, 850), m)), ["down:Left:1", "up:Left"]);
    }

    /// GE-13: a still finger short of the long press stays a press, so the
    /// text's hold (just under it) decides first; lifted, it is a tap.
    #[test]
    fn a_still_finger_before_the_long_press_stays_a_press() {
        let mut g = Gestures::default();
        let t = Instant::now();
        let m = Modifiers::default();
        let p = point(px(10.), px(10.));
        g.touch(1, TouchStage::Began, p, t, m);
        let before = LONG_PRESS.as_millis() as u64 - 1;
        assert!(g.touch(1, TouchStage::Moved, point(px(10. + SLOP), px(10.)), at(t, before), m).is_empty());
        assert_eq!(kinds(&g.touch(1, TouchStage::Ended, p, at(t, before), m)), ["down:Left:1", "up:Left"]);
    }

    /// GE-13: a double tap reaches selectable text as a second click.
    #[test]
    fn a_double_tap_after_a_slow_first_tap_counts_two() {
        let mut g = Gestures::default();
        let t = Instant::now();
        let m = Modifiers::default();
        let p = point(px(50.), px(60.));
        g.touch(1, TouchStage::Began, p, t, m);
        assert_eq!(kinds(&g.touch(1, TouchStage::Ended, p, at(t, 300), m)), ["down:Left:1", "up:Left"]);
        g.touch(2, TouchStage::Began, point(px(58.), px(64.)), at(t, 450), m);
        let events = g.touch(2, TouchStage::Ended, point(px(58.), px(64.)), at(t, 500), m);
        let [PlatformInput::MouseDown(down), PlatformInput::MouseUp(up)] = events.as_slice() else { panic!("{:?}", kinds(&events)) };
        assert_eq!((down.click_count, up.click_count), (2, 2));
        assert_eq!(down.position, point(px(58.), px(64.)), "the second click lands under the second tap");
    }

    #[test]
    fn two_fingers_scroll_from_their_centre() {
        let mut g = Gestures::default();
        let t = Instant::now();
        let m = Modifiers::default();
        g.touch(1, TouchStage::Began, point(px(0.), px(0.)), t, m);
        let events = g.touch(2, TouchStage::Began, point(px(100.), px(0.)), at(t, 10), m);
        assert_eq!(kinds(&events), ["scroll:Started"]);
        let events = g.touch(2, TouchStage::Moved, point(px(100.), px(40.)), at(t, 20), m);
        let PlatformInput::Scroll(e) = &events[0] else { unreachable!() };
        assert_eq!(delta(e), point(px(0.), px(20.)));
        // Lifting one finger keeps scrolling without a jump or a click.
        assert!(g.touch(1, TouchStage::Ended, point(px(0.), px(0.)), at(t, 30), m).is_empty());
        assert_eq!(kinds(&g.touch(2, TouchStage::Ended, point(px(100.), px(40.)), at(t, 400), m)), ["scroll:Ended"]);
    }

    #[test]
    fn cancelled_press_does_not_click() {
        let mut g = Gestures::default();
        let t = Instant::now();
        let m = Modifiers::default();
        g.touch(1, TouchStage::Began, point(px(10.), px(10.)), t, m);
        assert!(g.touch(1, TouchStage::Cancelled, point(px(10.), px(10.)), at(t, 30), m).is_empty());
        // The window owns the rest of the contact; stray phases do nothing.
        assert!(g.touch(1, TouchStage::Moved, point(px(90.), px(10.)), at(t, 40), m).is_empty());
        assert!(g.touch(1, TouchStage::Ended, point(px(90.), px(10.)), at(t, 50), m).is_empty());
        assert!(!g.animating());
    }

    /// GE-08: a resting sidebar finger that joins a pinch leaves the list
    /// without a click, and a scroll it shared ends without momentum.
    #[test]
    fn a_taken_finger_ends_its_scroll_without_momentum() {
        let mut g = Gestures::default();
        let t = Instant::now();
        let m = Modifiers::default();
        g.touch(1, TouchStage::Began, point(px(0.), px(0.)), t, m);
        g.touch(2, TouchStage::Began, point(px(50.), px(0.)), at(t, 10), m);
        // The other finger lifts; the resting one is left in the scroll.
        assert!(g.touch(1, TouchStage::Ended, point(px(0.), px(0.)), at(t, 20), m).is_empty());
        let events = g.touch(2, TouchStage::Cancelled, point(px(50.), px(0.)), at(t, 30), m);
        assert_eq!(kinds(&events), ["scroll:Ended"]);
        assert!(!g.animating());
    }

    #[test]
    fn a_second_finger_cannot_move_or_finish_a_long_press_drag() {
        let mut gestures = Gestures::default();
        let start = Instant::now();
        let modifiers = Modifiers::default();
        let press = point(px(10.), px(10.));
        let drag = point(px(18.), px(10.));
        let other = point(px(300.), px(300.));
        gestures.touch(1, TouchStage::Began, press, start, modifiers);
        let now = start + LONG_PRESS;
        gestures.touch(1, TouchStage::Moved, drag, now, modifiers);
        assert!(gestures.touch(2, TouchStage::Began, other, now, modifiers).is_empty());
        assert!(gestures.touch(2, TouchStage::Moved, other, now, modifiers).is_empty());
        assert!(matches!(gestures.touch(1, TouchStage::Ended, drag, now, modifiers).as_slice(),
            [PlatformInput::MouseUp(event)] if event.position == drag));
        assert!(gestures.touch(2, TouchStage::Ended, other, now, modifiers).is_empty());
    }

    #[test]
    fn a_cancelled_drag_lets_go_off_screen() {
        let mut g = Gestures::default();
        let t = Instant::now();
        let m = Modifiers::default();
        g.touch(1, TouchStage::Began, point(px(10.), px(10.)), t, m);
        g.touch(1, TouchStage::Moved, point(px(20.), px(10.)), at(t, 500), m);
        let events = g.touch(1, TouchStage::Cancelled, point(px(20.), px(10.)), at(t, 520), m);
        let [PlatformInput::MouseUp(up)] = events.as_slice() else { panic!("{:?}", kinds(&events)) };
        assert!(up.position.x < px(0.));
    }
}
