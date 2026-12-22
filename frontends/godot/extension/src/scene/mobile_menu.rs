//! Godot bindings for the floating `⋯` menu's geometry (`graffitty_scene_core::mobile_menu`).
use super::*;
use graffitty_scene_core::mobile_menu;

#[derive(GodotClass)]
#[class(base=RefCounted, no_init)]
struct MobileMenuLayout {
    base: Base<RefCounted>,
}

#[godot_api]
impl MobileMenuLayout {
    /// MobileMenu.reflow for `groups` icons on a viewport `available` wide at
    /// `progress` (0 collapsed, 1 expanded): `full`, `width`, `row`, `height`.
    #[func]
    fn reflow(groups: i64, available: f32, progress: f32) -> VarDictionary {
        let fitted = mobile_menu::reflow(groups.max(0) as usize, available, progress);
        let mut out = VarDictionary::new();
        out.set("full", fitted.full);
        out.set("width", fitted.width);
        out.set("row", fitted.row);
        out.set("height", mobile_menu::HEIGHT);
        out
    }

    /// The expand/collapse tween's length in seconds.
    #[func]
    fn expand_seconds() -> f32 {
        mobile_menu::EXPAND.as_secs_f32()
    }
}
