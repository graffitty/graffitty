use godot::classes::{IRefCounted, RefCounted};
use godot::prelude::*;
use graffitty_scene_core::workspace_outline as outline;

/// The Main View outline and selection glow spec (scene-core
/// `workspace_outline`). Scripts read it once when they build their
/// StyleBoxFlats, not per draw.
#[derive(GodotClass)]
#[class(base = RefCounted)]
struct SceneWorkspaceOutline {
    base: Base<RefCounted>,
}

#[godot_api]
impl IRefCounted for SceneWorkspaceOutline {
    fn init(base: Base<RefCounted>) -> Self {
        Self { base }
    }
}

#[godot_api]
impl SceneWorkspaceOutline {
    #[func]
    fn outlined_panes(&self, selected: VarDictionary, focus: Variant) -> VarArray {
        let focus = (!focus.is_nil()).then_some(focus);
        match outline::outline_focus(focus, selected.len()) {
            Some(key) => std::iter::once(key).collect(),
            None => selected.keys_array(),
        }
    }

    /// `tint` (Color), `main_view_width`, `glow_width` and `glow_alpha`.
    #[func]
    fn spec(&self) -> VarDictionary {
        let [r, g, b] = outline::tint_bytes();
        let mut spec = VarDictionary::new();
        spec.set("tint", Color::from_rgba8(r, g, b, 255));
        spec.set("main_view_width", outline::MAIN_VIEW_WIDTH);
        spec.set("glow_width", outline::GLOW_WIDTH);
        spec.set("glow_alpha", outline::GLOW_ALPHA);
        spec
    }
}
