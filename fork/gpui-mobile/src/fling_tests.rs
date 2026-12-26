//! A touch that lands on coasting content.

use gpui::{point, px, Pixels, TouchEvent, TouchId, TouchPhase};

fn touch(id: u64, phase: TouchPhase, x: f32, y: f32) -> TouchEvent {
    TouchEvent {
        id: TouchId(id),
        phase,
        position: point(px(x), px(y)),
        predicted_position: None,
        force: None,
        modifiers: Default::default(),
        braking: false,
    }
}

/// A control that claims drags (a scrollbar thumb) can be grabbed while its
/// content coasts.
#[gpui::test]
fn a_contact_that_lands_on_a_fling_is_still_offered_as_a_drag(cx: &mut gpui::TestAppContext) {
    use gpui::{
        canvas, div, Context, IntoElement, ParentElement, Render, Styled, TouchDragEvent, Window,
    };
    use std::{cell::Cell, rc::Rc};

    /// Claims drags that begin in a strip along the right edge, the way
    /// a scrollbar thumb does; the rest of the window pans.
    struct DragClaimer {
        claimed: Rc<Cell<usize>>,
    }

    const THUMB_LEFT: Pixels = px(90.);

    impl Render for DragClaimer {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let claimed = self.claimed.clone();
            div().size_full().child(
                canvas(
                    |_, _, _| (),
                    move |_, _, window, _| {
                        let claimed = claimed.clone();
                        window.on_mouse_event(move |event: &TouchDragEvent, phase, window, cx| {
                            if phase.bubble()
                                && event.phase == TouchPhase::Started
                                && event.start_position.x >= THUMB_LEFT
                            {
                                claimed.set(claimed.get() + 1);
                                window.prevent_default();
                                cx.stop_propagation();
                            }
                        });
                    },
                )
                .size_full(),
            )
        }
    }

    let claimed = Rc::new(Cell::new(0));
    let (_, cx) = cx.add_window_view({
        let claimed = claimed.clone();
        move |_, _| DragClaimer { claimed }
    });
    cx.update(|window, cx| window.draw(cx).clear(cx));

    // A fast upward swipe, released with velocity: the content now coasts.
    cx.simulate_event(touch(1, TouchPhase::Started, 50., 400.));
    for step in 1..=6 {
        cx.simulate_event(touch(1, TouchPhase::Moved, 50., 400. - 40. * step as f32));
    }
    cx.simulate_event(touch(1, TouchPhase::Ended, 50., 160.));
    assert_eq!(claimed.get(), 0, "a swipe is a pan, not a drag");

    // A contact that lands while it coasts.
    cx.simulate_event(touch(2, TouchPhase::Started, 95., 20.));
    cx.simulate_event(touch(2, TouchPhase::Ended, 95., 20.));
    assert_eq!(claimed.get(), 1, "the contact is offered as a drag once");
}
