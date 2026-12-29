//! Translate physical Control-left events after native drag replay.
use gpui::{MouseButton, PlatformInput};

#[derive(Default)]
pub(crate) struct ControlClick {
    left_held: bool,
    pub(crate) mapped_press: bool,
}

/// Keep context clicks unmodified. A drag retains its logical button even
/// if Control changes. A zero click count still identifies a lost release.
pub(crate) fn map_control_click(state: &mut ControlClick, event: &mut PlatformInput) {
    // A hardware right press can arrive while the left button is still held.
    state.mapped_press = false;
    match event {
        PlatformInput::MouseDown(down) if down.button == MouseButton::Left => {
            state.left_held = down.modifiers.control;
            if state.left_held {
                state.mapped_press = true;
                down.button = MouseButton::Right;
                down.modifiers.control = false;
                down.click_count = 1;
            }
        }
        PlatformInput::MouseMove(motion)
            if state.left_held && motion.pressed_button == Some(MouseButton::Left) =>
        {
            motion.pressed_button = Some(MouseButton::Right);
            motion.modifiers.control = false;
        }
        PlatformInput::MouseUp(up)
            if up.button == MouseButton::Left && std::mem::take(&mut state.left_held) =>
        {
            up.button = MouseButton::Right;
            up.modifiers.control = false;
            up.click_count = up.click_count.min(1);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Modifiers, MouseDownEvent, MouseMoveEvent, MouseUpEvent};

    #[test]
    fn control_click_tracks_the_press_through_drag_and_release() {
        for (control, held, count) in [
            (true, false, 1),
            (true, true, 1),
            (true, false, 0),
            (false, true, 1),
        ] {
            let mut active = ControlClick::default();
            let modifiers = Modifiers {
                control,
                alt: true,
                ..Default::default()
            };
            let mut down = PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left,
                modifiers,
                click_count: 2,
                ..Default::default()
            });
            map_control_click(&mut active, &mut down);
            let PlatformInput::MouseDown(down) = down else {
                panic!()
            };
            let expected = if control {
                MouseButton::Right
            } else {
                MouseButton::Left
            };
            assert_eq!(active.mapped_press, control);
            assert_eq!(down.button, expected);
            assert!(down.modifiers.alt && !down.modifiers.control);
            let modifiers = Modifiers {
                control: held,
                ..modifiers
            };
            let mut motion = PlatformInput::MouseMove(MouseMoveEvent {
                pressed_button: Some(MouseButton::Left),
                modifiers,
                ..Default::default()
            });
            map_control_click(&mut active, &mut motion);
            let PlatformInput::MouseMove(motion) = motion else {
                panic!()
            };
            assert_eq!(motion.pressed_button, Some(expected));
            let mut up = PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left,
                modifiers,
                click_count: count,
                ..Default::default()
            });
            map_control_click(&mut active, &mut up);
            let PlatformInput::MouseUp(up) = up else {
                panic!()
            };
            assert_eq!(
                (up.button, up.click_count, active.left_held),
                (expected, count, false)
            );
        }
    }

    #[test]
    fn control_click_does_not_claim_a_hardware_right_press() {
        let mut state = ControlClick {
            left_held: true,
            mapped_press: true,
        };
        let mut right = PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Right,
            modifiers: Modifiers {
                control: true,
                ..Default::default()
            },
            ..Default::default()
        });
        map_control_click(&mut state, &mut right);
        let PlatformInput::MouseDown(right) = right else {
            panic!()
        };
        assert!(!state.mapped_press && state.left_held);
        assert!(right.modifiers.control);
    }
}
