//! Godot GDExtension adapter for the shared Chromium presentation mode policy.
use godot::{classes::RefCounted, prelude::*};
use graffitty_client_core::chromium_presentation::{
    self, PresentationState, Transition,
};

fn transition_dict(transition: Transition) -> VarDictionary {
    let mut dict = VarDictionary::new();
    dict.set("presentation_changed", transition.presentation_changed);
    dict.set("pill_changed", transition.pill_changed);
    dict.set("exited", transition.exited);
    dict.set("touch_revealed", transition.touch_revealed);
    dict
}

#[derive(GodotClass)]
#[class(init, base=RefCounted)]
struct ChromiumPresentationPolicy {
    #[init(val = PresentationState::new())]
    state: PresentationState,
}

#[godot_api]
impl ChromiumPresentationPolicy {
    #[func]
    fn is_active(&self) -> bool {
        self.state.is_active()
    }

    #[func]
    fn pill_frame(&mut self, now_ms: i64) -> Vector2 {
        let (progress, animating) = self.state.pill_frame(now_ms.max(0) as u64);
        Vector2::new(progress, if animating { 1. } else { 0. })
    }

    #[func]
    fn is_pill_visible(&self) -> bool {
        self.state.is_pill_visible()
    }

    #[func]
    fn is_esc_held(&self) -> bool {
        self.state.is_esc_held()
    }

    #[func]
    fn enter(&mut self) -> VarDictionary {
        transition_dict(self.state.enter())
    }

    #[func]
    fn exit(&mut self) -> VarDictionary {
        transition_dict(self.state.exit())
    }

    #[func]
    fn toggle(&mut self) -> VarDictionary {
        transition_dict(self.state.toggle())
    }

    #[func]
    fn pointer_moved(&mut self, local: Vector2, pane_size: Vector2, now_ms: i64) -> VarDictionary {
        transition_dict(self.state.pointer_moved(
            Some([local.x, local.y]),
            [pane_size.x, pane_size.y],
            now_ms.max(0) as u64,
        ))
    }

    #[func]
    fn pointer_left(&mut self, now_ms: i64) -> VarDictionary {
        transition_dict(self.state.pointer_left(now_ms.max(0) as u64))
    }

    #[func]
    fn touch_down(&mut self, touch_id: i32, local: Vector2, pane_size: Vector2) -> bool {
        self.state
            .touch_down(touch_id, [local.x, local.y], [pane_size.x, pane_size.y])
    }

    #[func]
    fn touch_move(&mut self, touch_id: i32, local: Vector2, now_ms: i64) -> VarDictionary {
        transition_dict(
            self.state
                .touch_move(touch_id, [local.x, local.y], now_ms.max(0) as u64),
        )
    }

    #[func]
    fn touch_up(&mut self, touch_id: i32) {
        self.state.touch_up_or_cancel(Some(touch_id));
    }

    #[func]
    fn touch_cancel_all(&mut self) {
        self.state.touch_up_or_cancel(None);
    }

    #[func]
    fn is_touch_tracking(&self, touch_id: i32) -> bool {
        self.state.is_touch_tracking(touch_id)
    }

    #[func]
    fn is_touch_consumed(&self, touch_id: i32) -> bool {
        self.state.is_touch_consumed(touch_id)
    }

    #[func]
    fn escape_down(&mut self, is_repeat: bool, has_modifiers: bool, now_ms: i64) -> VarDictionary {
        transition_dict(
            self.state
                .escape_down(is_repeat, has_modifiers, now_ms.max(0) as u64),
        )
    }

    #[func]
    fn escape_up(&mut self) {
        self.state.escape_up();
    }

    #[func]
    fn focus_lost(&mut self) {
        self.state.focus_lost();
    }

    #[func]
    fn tick(&mut self, now_ms: i64) -> VarDictionary {
        transition_dict(self.state.tick(now_ms.max(0) as u64))
    }

    #[func]
    fn next_deadline_ms(&self) -> i64 {
        self.state
            .next_deadline_ms()
            .and_then(|ms| i64::try_from(ms).ok())
            .unwrap_or(-1)
    }

    #[func]
    fn fullscreen_icon_svg() -> GString {
        GString::from(chromium_presentation::FULLSCREEN_ICON_SVG)
    }

    #[func]
    fn exit_fullscreen_icon_svg() -> GString {
        GString::from(chromium_presentation::EXIT_FULLSCREEN_ICON_SVG)
    }

    #[func]
    fn esc_hold_ms() -> i64 {
        chromium_presentation::ESC_HOLD_MS as i64
    }

    #[func]
    fn desktop_dwell_ms() -> i64 {
        chromium_presentation::DESKTOP_DWELL_MS as i64
    }

    #[func]
    fn pill_auto_hide_ms() -> i64 {
        chromium_presentation::PILL_AUTO_HIDE_MS as i64
    }

    /// Top band, in the given height's units, kept for the exit pull-down.
    #[func]
    fn touch_top_height(height: f32) -> f32 {
        chromium_presentation::touch_top_height(height)
    }
}
