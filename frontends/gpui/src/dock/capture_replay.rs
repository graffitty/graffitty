//! Replay interleaved pointer events after a dock title has claimed a contact.
use super::*;
use gpui::PlatformInput;

#[derive(Default)]
pub(crate) struct Trial {
    stage: u8,
}

impl Trial {
    pub(crate) fn step(&mut self, ui: &mut Desktop, win: &Window, cx: &mut Context<Desktop>) -> anyhow::Result<bool> {
        let origin = point(px(12.), px(75.));
        let center = point(win.viewport_size().width / 2., win.viewport_size().height / 2.);
        let finger = TouchId(71);
        let touch = |phase| PlatformInput::Touch(TouchEvent {
            id: finger, phase, position: center, ..Default::default()
        });
        let mouse = || vec![
            PlatformInput::MouseMove(MouseMoveEvent {
                position: center, pressed_button: Some(MouseButton::Left), modifiers: Default::default(),
            }),
            PlatformInput::MouseUp(MouseUpEvent {
                position: center, button: MouseButton::Left, modifiers: Default::default(), click_count: 1,
            }),
        ];
        let handle = win.window_handle();
        let send = |events: Vec<PlatformInput>, cx: &mut Context<Desktop>| {
            cx.defer(move |cx| {
                handle.update(cx, |_, win, cx| {
                    for event in events { win.dispatch_event(event, cx); }
                }).unwrap();
            });
        };
        match self.stage {
            0 if ui.tab.is_some() => {
                anyhow::ensure!(ui.docks.touch, "Run the dock replay with --touch-controls");
                ui.docks.drag = Some(Drag::Panel(0, origin, false, Some(finger)));
                send(mouse(), cx);
            }
            1 => {
                anyhow::ensure!(matches!(ui.docks.drag, Some(Drag::Panel(0, _, _, Some(id))) if id == finger),
                    "Mouse took the panel drag");
                send(vec![touch(TouchPhase::Moved)], cx);
            }
            2 => {
                anyhow::ensure!(ui.docks.floating[0].is_some() && ui.docks.grab.is_some_and(|g| g.contact == Some(finger.0)),
                    "Moving off the dock lost the floating panel");
                ui.press_status_line(center, cx);
                anyhow::ensure!(ui.docks.drag.is_none(), "Mouse press started a status drag during a touch-owned floating grab");
                ui.docks.hidden = true;
                cx.notify();
            }
            3 => send(vec![touch(TouchPhase::Ended)], cx),
            4 => {
                anyhow::ensure!(ui.docks.grab.is_none() && ui.docks.drag.is_none(), "Hidden floating panel kept the released contact");
                ui.docks.hidden = false;
                ui.docks.drag = Some(Drag::Panel(1, origin, false, Some(finger)));
                send(vec![touch(TouchPhase::Ended)], cx);
            }
            5 => {
                anyhow::ensure!(ui.docks.floating[1].is_some() && ui.docks.drag.is_none() && ui.docks.grab.is_none(),
                    "Detaching on release left a pointer owner");
                ui.docks.drag = Some(Drag::Status(origin, ui.docks.status_top, Some((finger, false))));
                send(mouse(), cx);
            }
            6 => {
                anyhow::ensure!(matches!(ui.docks.drag, Some(Drag::Status(_, _, Some((id, false)))) if id == finger),
                    "Mouse took the pending status drag");
                send(vec![touch(TouchPhase::Moved)], cx);
            }
            7 => {
                anyhow::ensure!(matches!(ui.docks.drag, Some(Drag::Status(_, _, Some((id, true)))) if id == finger),
                    "Finger failed to move the status line");
                send(mouse(), cx);
            }
            8 => {
                anyhow::ensure!(matches!(ui.docks.drag, Some(Drag::Status(_, _, Some((id, true)))) if id == finger),
                    "Mouse took the moving status line");
                send(vec![touch(TouchPhase::Ended)], cx);
            }
            9 => {
                anyhow::ensure!(ui.docks.drag.is_none(), "Status line kept the released finger");
                return Ok(true);
            }
            _ => return Ok(false),
        }
        self.stage += 1;
        Ok(false)
    }
}
