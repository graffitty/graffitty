//! A mouse or trackpad on a phone or tablet: button states and positions as
//! the system reports them become GPUI's mouse events.
use gpui::{
    Modifiers, MouseButton, MouseDownEvent, MouseExitEvent, MouseMoveEvent, MouseUpEvent, NavigationDirection, Pixels, PlatformInput, Point,
    ScrollDelta, ScrollEvent, Size, TouchPhase, point, px,
};
use std::time::{Duration, Instant};

/// Bits of a button state. Android and UIKit number the first two alike.
pub(crate) const LEFT: u32 = 1;
const BUTTONS: [(u32, MouseButton); 5] = [
    (LEFT, MouseButton::Left),
    (2, MouseButton::Right),
    (4, MouseButton::Middle),
    (8, MouseButton::Navigate(NavigationDirection::Back)),
    (16, MouseButton::Navigate(NavigationDirection::Forward)),
];

/// A second press this soon and this near is a double click.
const DOUBLE_CLICK: Duration = Duration::from_millis(500);
const DOUBLE_CLICK_REACH: f32 = 6.;
/// A pointer that stops being reported this near an edge left the window.
/// Elsewhere it only pressed a button.
const EDGE: f32 = 2.;

struct Press {
    button: MouseButton,
    at: Point<Pixels>,
    time: Instant,
    count: usize,
}

#[derive(Default)]
pub(crate) struct Mouse {
    held: u32,
    /// Buttons still down from a press that [`Self::abandon`] ended.
    stale: u32,
    position: Option<Point<Pixels>>,
    press: Option<Press>,
}

impl Mouse {
    /// The pointer is at `position` with the `buttons` down.
    pub fn update(&mut self, position: Point<Pixels>, buttons: u32, modifiers: Modifiers, now: Instant) -> Vec<PlatformInput> {
        let mut events = Vec::new();
        self.stale &= buttons;
        let buttons = buttons & !self.stale;
        if self.position.replace(position) != Some(position) {
            let pressed_button = BUTTONS.iter().find(|(bit, _)| self.held & bit != 0).map(|(_, button)| *button);
            events.push(PlatformInput::MouseMove(MouseMoveEvent { position, pressed_button, modifiers }));
        }
        let before = std::mem::replace(&mut self.held, buttons);
        for (bit, button) in BUTTONS {
            if before & bit != 0 && buttons & bit == 0 {
                let click_count = self.press.as_ref().filter(|press| press.button == button).map_or(1, |press| press.count);
                events.push(PlatformInput::MouseUp(MouseUpEvent { button, position, modifiers, click_count }));
            }
        }
        for (bit, button) in BUTTONS {
            if before & bit == 0 && buttons & bit != 0 {
                let near = |press: &&Press| {
                    press.button == button
                        && now.saturating_duration_since(press.time) <= DOUBLE_CLICK
                        && (press.at.x - position.x).abs() <= px(DOUBLE_CLICK_REACH)
                        && (press.at.y - position.y).abs() <= px(DOUBLE_CLICK_REACH)
                };
                let click_count = self.press.as_ref().filter(near).map_or(1, |press| press.count + 1);
                self.press = Some(Press { button, at: position, time: now, count: click_count });
                events.push(PlatformInput::MouseDown(MouseDownEvent { button, position, modifiers, click_count, first_mouse: false }));
            }
        }
        events
    }

    /// The system took the pointer away: a held button lets go outside the
    /// window, where it clicks nothing.
    pub fn cancel(&mut self, modifiers: Modifiers, now: Instant) -> Vec<PlatformInput> {
        if self.held == 0 {
            return Vec::new();
        }
        self.press = None;
        self.update(point(px(-1.), px(-1.)), 0, modifiers, now)
    }

    /// Another window came to the front. The press ends here, and what is
    /// left of it does nothing there.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub fn abandon(&mut self, modifiers: Modifiers, now: Instant) -> Vec<PlatformInput> {
        let held = self.held;
        let events = self.cancel(modifiers, now);
        self.stale |= held;
        events
    }

    /// A new press begins, so no button is left from an abandoned one.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub fn press_begins(&mut self) {
        self.stale = 0;
    }

    #[cfg_attr(not(target_os = "ios"), allow(dead_code))]
    pub fn pressed(&self) -> bool {
        self.held != 0
    }

    /// The pointer is no longer reported, last at `position` in a window of
    /// `size`.
    pub fn leave(&mut self, position: Point<Pixels>, size: Size<Pixels>, modifiers: Modifiers) -> Option<PlatformInput> {
        let edge = px(EDGE);
        let inside = position.x > edge && position.y > edge && position.x < size.width - edge && position.y < size.height - edge;
        if inside || self.held != 0 {
            return None;
        }
        self.position = None;
        Some(PlatformInput::MouseExited(MouseExitEvent { position, pressed_button: None, modifiers }))
    }
}

pub(crate) fn scroll(position: Point<Pixels>, delta: ScrollDelta, touch_phase: TouchPhase, modifiers: Modifiers) -> PlatformInput {
    PlatformInput::Scroll(ScrollEvent { position, delta, modifiers, touch_phase, source: Default::default() })
}

#[cfg(test)]
mod tests {
    use super::{Mouse, PlatformInput, point, px};
    use gpui::{Modifiers, size};
    use std::time::{Duration, Instant};

    fn names(events: &[PlatformInput]) -> Vec<String> {
        events
            .iter()
            .map(|event| match event {
                PlatformInput::MouseMove(e) => format!("move {:?}", e.pressed_button),
                PlatformInput::MouseDown(e) => format!("down {:?} {}", e.button, e.click_count),
                PlatformInput::MouseUp(e) => format!("up {:?} {}", e.button, e.click_count),
                PlatformInput::MouseExited(_) => "exit".into(),
                _ => "?".into(),
            })
            .collect()
    }

    #[test]
    fn a_mouse_hovers_drags_and_clicks() {
        let (mut mouse, start, none) = (Mouse::default(), Instant::now(), Modifiers::default());
        let mut at = |x: f32, buttons, ms| names(&mouse.update(point(px(x), px(50.)), buttons, none, start + Duration::from_millis(ms)));
        assert_eq!(at(10., 0, 0), ["move None"]);
        assert_eq!(at(10., 1, 10), ["down Left 1"]);
        // Android reports one press twice.
        assert!(at(10., 1, 10).is_empty());
        assert_eq!(at(30., 1, 20), ["move Some(Left)"]);
        assert_eq!(at(10., 0, 30), ["move Some(Left)", "up Left 1"]);
        assert_eq!(at(11., 1, 200), ["move None", "down Left 2"]);
        assert_eq!(at(11., 0, 220), ["up Left 2"]);
        assert_eq!(at(11., 2, 240), ["down Right 1"]);
        assert_eq!(at(11., 0, 260), ["up Right 1"]);
        assert_eq!(at(11., 1, 2000), ["down Left 1"]);
    }

    #[test]
    fn a_pointer_leaves_only_at_an_edge_and_a_cancelled_press_clicks_nothing() {
        let (mut mouse, now, none) = (Mouse::default(), Instant::now(), Modifiers::default());
        let window = size(px(400.), px(300.));
        mouse.update(point(px(50.), px(50.)), 0, none, now);
        assert!(mouse.leave(point(px(50.), px(50.)), window, none).is_none());
        assert!(mouse.leave(point(px(399.), px(50.)), window, none).is_some());
        mouse.update(point(px(50.), px(50.)), 1, none, now);
        let events = mouse.cancel(none, now);
        assert_eq!(names(&events), ["move Some(Left)", "up Left 1"]);
        assert!(matches!(&events[1], PlatformInput::MouseUp(up) if up.position.x < px(0.)));
        assert!(mouse.cancel(none, now).is_empty());
    }

    #[test]
    fn a_press_abandoned_for_another_window_does_nothing_there() {
        let (mut mouse, now, none) = (Mouse::default(), Instant::now(), Modifiers::default());
        let at = |x: f32| point(px(x), px(50.));
        mouse.update(at(50.), 1, none, now);
        assert_eq!(names(&mouse.abandon(none, now)), ["move Some(Left)", "up Left 1"]);
        assert_eq!(names(&mouse.update(at(60.), 1, none, now)), ["move None"]);
        assert!(mouse.update(at(60.), 0, none, now).is_empty());
        assert_eq!(names(&mouse.update(at(60.), 1, none, now)), ["down Left 1"]);
        mouse.abandon(none, now);
        mouse.press_begins();
        assert_eq!(names(&mouse.update(at(60.), 1, none, now)), ["move None", "down Left 1"]);
    }
}
