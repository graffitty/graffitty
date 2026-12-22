//! Server-card reorder by finger, as Godot's `ServerReorder.gd` on touch:
//! a finger arms the card, and only a 0.35 s hold lifts it. Moving more
//! than 12 pt first is a swipe that scrolls the list (disarm), and a second
//! finger cancels. Mouse presses keep [`Chooser::arm`]'s 8 pt slop.
use super::*;
use crate::server_reorder::{HOLD, TOUCH_SLOP};

impl Chooser {
    /// The list's window-wide touch listener: counts fingers and drives a
    /// card held by one.
    pub(super) fn reorder_touch(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        crate::touch::touch_controls().then_some(())?;
        let ui = cx.entity().downgrade();
        Some(
            canvas(|_, _, _| (), move |_, _, window, _| {
                let ui = ui.clone();
                window.on_mouse_event(move |e: &TouchEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        let claimed = ui.update(cx, |ui, cx| ui.reorder_contact(e, window, cx)).unwrap_or(false);
                        if claimed {
                            cx.stop_propagation();
                        }
                    }
                });
            })
            .absolute()
            .size_0()
            .into_any_element(),
        )
    }

    /// ServerReorder._press/_input/_moved for touches. True when the lifted
    /// card owns the contact.
    fn reorder_contact(&mut self, e: &TouchEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let id = e.id.0;
        let at = (f32::from(e.position.x), f32::from(e.position.y));
        let ours = self.reorder.as_ref().is_some_and(|r| r.contact == Some(id));
        match e.phase {
            TouchPhase::Started => {
                self.touches.insert(id);
                if self.touches.len() > 1 {
                    // A second finger is a different gesture.
                    if self.reorder.as_ref().is_some_and(|r| r.contact.is_some()) {
                        self.cancel_reorder();
                        cx.notify();
                    }
                    return false;
                }
                let in_view = self.rows.bounds().contains(&e.position);
                let card = in_view
                    .then(|| self.cards.iter().position(|b| b.get().contains(&e.position)))
                    .flatten();
                let on_more = |i: usize| self.more.get(i).is_some_and(|b| b.get().contains(&e.position));
                let idle = self.reorder.is_none() && self.list_shown();
                if let Some(index) = card.filter(|i| idle && *i < self.saved.len() && !on_more(*i)) {
                    let mut armed = Reorder::armed(index, at);
                    armed.contact = Some(id);
                    let began = armed.started;
                    self.reorder = Some(armed);
                    cx.spawn_in(window, async move |ui, cx| {
                        cx.background_executor().timer(HOLD).await;
                        let _ = ui.update_in(cx, |ui, window, cx| ui.reorder_hold(id, began, window, cx));
                    })
                    .detach();
                }
                false
            }
            TouchPhase::Moved if ours => {
                let Some(r) = self.reorder.as_mut() else { return false };
                r.pointer = at;
                match r.phase {
                    Phase::Armed => {
                        if (at.0 - r.origin.0).hypot(at.1 - r.origin.1) > TOUCH_SLOP {
                            // A swipe scrolls.
                            self.reorder = None;
                        }
                        false
                    }
                    Phase::Dragging => {
                        self.retarget();
                        cx.notify();
                        true
                    }
                    Phase::Settling { .. } => true,
                }
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                self.touches.remove(&id);
                if !ours {
                    return false;
                }
                let dragging = self.reorder.as_ref().is_some_and(|r| r.phase == Phase::Dragging);
                match (dragging, e.phase) {
                    (true, TouchPhase::Ended) => self.settle(true),
                    (true, _) => {
                        self.cancel_reorder();
                    }
                    // The release stays a tap for the card.
                    (false, _) => self.reorder.take_if(|r| r.phase == Phase::Armed).map_or((), drop),
                }
                cx.notify();
                dragging
            }
            _ => false,
        }
    }

    /// The cards are the page in front (not the editor, modals, or phone Settings/covers).
    pub(super) fn list_shown(&self) -> bool {
        if self.editor.is_some() || self.menu.is_some() || self.removing.is_some() || !self.codes.is_empty() {
            return false;
        }
        #[cfg(any(target_os = "ios", target_os = "android"))]
        if self.home.as_ref().is_some_and(home::Home::list_obscured) {
            return false;
        }
        true
    }

    /// ServerReorder's hold timer: a finger still on its card lifts it, and
    /// the platform recognizer lets go of the contact (no tap, no scroll).
    fn reorder_hold(&mut self, id: u64, began: std::time::Instant, window: &mut Window, cx: &mut Context<Self>) {
        let armed = self.reorder.as_ref().is_some_and(|r| r.contact == Some(id) && r.started == began && r.phase == Phase::Armed);
        if !armed || !window.is_window_active() || !self.list_shown() || self.lists.get("server-rows", false).active() {
            if armed {
                self.reorder = None;
                cx.notify();
            }
            return;
        }
        self.lift();
        if self.reorder.as_ref().is_some_and(|r| r.phase == Phase::Dragging) {
            window.cancel_touch(gpui::TouchId(id));
            window.haptic(gpui::Haptic::LongPress);
        }
        cx.notify();
    }
}
