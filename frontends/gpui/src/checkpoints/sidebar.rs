//! The divider between the checkpoint dialog's lists and its preview, and the
//! lists' width, which the app remembers.
use super::*;
use graffitty_client_config::remembered;
use gpui::{Role, TouchEvent, TouchId, TouchPhase};

/// The lists' width until someone drags the divider. All sizes here are at
/// full scale.
pub(super) const DEFAULT: f32 = 300.;
/// The narrowest the lists and the preview get.
const LISTS: f32 = 190.;
const PREVIEW: f32 = 280.;
/// Between the lists and the preview.
pub(super) const GAP: f32 = 14.;
/// How far the divider reaches over its neighbours, for a finger.
const REACH: f32 = 12.;
/// A finger moves this far before the divider follows it.
const SLOP: f32 = 8.;

/// `wanted` as far as a dialog `room` wide allows.
pub(super) fn fitted(wanted: f32, room: f32) -> f32 {
    wanted.clamp(LISTS, (room - GAP - PREVIEW).max(LISTS))
}

#[derive(Default)]
pub(super) struct Sidebar {
    /// What someone chose. A small dialog shows less of it.
    chosen: Option<f32>,
    drag: Option<Drag>,
}

/// A press on the divider.
#[derive(Clone, Copy)]
struct Drag {
    contact: Option<TouchId>,
    from: Pixels,
    before: f32,
    moved: bool,
}

impl Sidebar {
    pub(super) fn load(cx: &App) -> Self {
        let chosen = placement::layout_path(cx).and_then(remembered::checkpoint_sidebar);
        Self { chosen, drag: None }
    }

    pub(super) fn wanted(&self) -> f32 {
        self.chosen.unwrap_or(DEFAULT)
    }

    /// Whether the divider follows the pointer now at `x`.
    fn drag_to(&mut self, x: Pixels, room: f32, scale: f32) -> bool {
        let Some(drag) = &mut self.drag else { return false };
        let travel = f32::from(x - drag.from);
        drag.moved |= travel.abs() >= if drag.contact.is_some() { SLOP } else { 1. };
        if drag.moved {
            self.chosen = Some(fitted(drag.before + travel / scale, room));
        }
        drag.moved
    }
}

impl Desktop {
    fn save_checkpoint_sidebar(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = placement::layout_path(cx) {
            let saved = remembered::save_checkpoint_sidebar(path, self.checkpoints.sidebar.chosen);
            self.result(saved.map_err(Into::into), cx);
        }
        cx.notify();
    }

    fn end_checkpoint_divider(&mut self, cx: &mut Context<Self>) -> bool {
        let moved = self.checkpoints.sidebar.drag.take().is_some_and(|drag| drag.moved);
        if moved {
            self.save_checkpoint_sidebar(cx);
        }
        moved
    }

    fn step_checkpoint_divider(&mut self, by: f32, room: f32, cx: &mut Context<Self>) {
        let sidebar = &mut self.checkpoints.sidebar;
        sidebar.chosen = Some(fitted(fitted(sidebar.wanted(), room) + by, room));
        self.save_checkpoint_sidebar(cx);
    }

    /// Follows a finger from the divider. Whether it owns the finger.
    fn touch_checkpoint_divider(&mut self, e: &TouchEvent, over: bool, room: f32, scale: f32, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let sidebar = &mut self.checkpoints.sidebar;
        if e.phase == TouchPhase::Started {
            if over && sidebar.drag.is_none() {
                let before = fitted(sidebar.wanted(), room);
                sidebar.drag = Some(Drag { contact: Some(e.id), from: e.position.x, before, moved: false });
            }
            // A tap stays a click: two of them restore the width.
            return false;
        }
        let Some(drag) = sidebar.drag.filter(|drag| drag.contact == Some(e.id)) else { return false };
        if e.phase != TouchPhase::Moved {
            return self.end_checkpoint_divider(cx);
        }
        let follows = sidebar.drag_to(e.position.x, room, scale);
        if follows && !drag.moved {
            window.cancel_touch(e.id);
        }
        cx.notify();
        follows
    }

    /// The divider of a dialog `room` wide, over the gap after lists of `width`.
    pub(super) fn checkpoint_divider(&self, width: f32, room: f32, scale: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        let reach = if cfg!(any(target_os = "ios", target_os = "android")) || self.touch.enabled { REACH } else { 0. };
        let held = self.checkpoints.sidebar.drag.is_some_and(|drag| drag.contact.is_none());
        let step = |by: f32| {
            let owner = cx.weak_entity();
            move |_: Option<&gpui::accesskit::ActionData>, _: &mut Window, cx: &mut App| {
                let _ = owner.update(cx, |ui, cx| ui.step_checkpoint_divider(by, room, cx));
            }
        };
        let (touched, dragged, released) = (cx.weak_entity(), cx.weak_entity(), cx.weak_entity());
        div()
            .id("checkpoint-divider")
            .role(Role::Splitter)
            .aria_label(SharedString::from(self.label("Resize sidebar")))
            .on_a11y_action(gpui::accesskit::Action::Increment, step(dock::SPLITTER_STEP))
            .on_a11y_action(gpui::accesskit::Action::Decrement, step(-dock::SPLITTER_STEP))
            .absolute()
            .top_0()
            .bottom_0()
            .left(px((width - reach) * scale))
            .w(px((GAP + 2. * reach) * scale))
            .occlude()
            .cursor_col_resize()
            .flex()
            .items_center()
            .justify_center()
            // Docks show only the pointer; a finger needs something to see.
            .child(div().w(px(3. * scale)).h(px(36. * scale)).rounded_full().bg(rgb(0x515c6c)))
            .on_mouse_down(MouseButton::Left, cx.listener(move |ui, e: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                let sidebar = &mut ui.checkpoints.sidebar;
                if e.click_count == 2 {
                    (sidebar.chosen, sidebar.drag) = (None, None);
                    return ui.save_checkpoint_sidebar(cx);
                }
                let before = fitted(sidebar.wanted(), room);
                sidebar.drag = Some(Drag { contact: None, from: e.position.x, before, moved: false });
                cx.notify();
            }))
            .child(
                canvas(
                    |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                    move |_, hitbox, window, _| {
                        window.on_mouse_event(move |e: &TouchEvent, phase, window, cx| {
                            if phase != DispatchPhase::Capture {
                                return;
                            }
                            let over = e.phase == TouchPhase::Started && hitbox.is_hovered(window);
                            let owned = touched.update(cx, |ui, cx| ui.touch_checkpoint_divider(e, over, room, scale, window, cx));
                            if owned.unwrap_or(false) {
                                cx.stop_propagation();
                            }
                        });
                        if !held {
                            return;
                        }
                        // A held divider follows the pointer anywhere in the window.
                        window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                            if phase == DispatchPhase::Capture {
                                let _ = dragged.update(cx, |ui, cx| {
                                    if e.pressed_button == Some(MouseButton::Left) {
                                        ui.checkpoints.sidebar.drag_to(e.position.x, room, scale);
                                        cx.notify();
                                    } else {
                                        // The release was outside the window.
                                        ui.end_checkpoint_divider(cx);
                                    }
                                });
                            }
                        });
                        window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                            if phase == DispatchPhase::Capture && e.button == MouseButton::Left {
                                let _ = released.update(cx, |ui, cx| ui.end_checkpoint_divider(cx));
                            }
                        });
                    },
                )
                .absolute()
                .inset_0(),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{DEFAULT, Drag, Sidebar, fitted};
    use gpui::px;

    #[test]
    fn both_sides_keep_a_usable_width() {
        assert_eq!(fitted(DEFAULT, 1190.), 300.);
        assert_eq!(fitted(50., 1190.), 190.);
        assert_eq!(fitted(5000., 1190.), 896.);
        assert_eq!(fitted(600., 620.), 326., "a small dialog shows less of a wide choice");
    }

    #[test]
    fn a_drag_starts_past_its_slop_and_counts_in_full_scale_points() {
        let mut sidebar = Sidebar::default();
        assert!(!sidebar.drag_to(px(500.), 1190., 0.8), "nothing is held");
        sidebar.drag = Some(Drag { contact: None, from: px(240.), before: 300., moved: false });
        assert!(!sidebar.drag_to(px(240.), 1190., 0.8));
        assert_eq!(sidebar.wanted(), DEFAULT);
        assert!(sidebar.drag_to(px(280.), 1190., 0.8));
        assert_eq!(sidebar.wanted(), 350.);
    }
}
