//! Convert Godot button IDs, viewport geometry and display sizes for the
//! shared placement solver and layout profiles.
use godot::prelude::*;
use graffitty_scene_core::floating_buttons::{self, Rect};
use graffitty_scene_core::floating_profile;
use std::path::Path;

#[derive(GodotClass)]
#[class(base=RefCounted, no_init)]
struct FloatingButtonLayout {
    base: Base<RefCounted>,
}

fn rect(value: Rect2) -> Rect {
    Rect::new([value.position.x, value.position.y], [value.size.x, value.size.y])
}

/// The oriented display in pixels; zero (desktop) has no screen profile.
fn display_key(size: Vector2i) -> String {
    floating_profile::key(Some([size.x as f32, size.y as f32]))
}

fn path_string(path: &Path) -> GString {
    GString::from(path.to_string_lossy().as_ref())
}

#[godot_api]
impl FloatingButtonLayout {
    #[func]
    fn solve(homes: VarDictionary, reference: Vector2, canvas: Vector2, bounds: Rect2) -> VarDictionary {
        let homes: Vec<_> = homes.iter_shared().map(|(id, value)| (id, rect(value.to::<Rect2>()))).collect();
        let mut result = VarDictionary::new();
        for (id, [x, y]) in floating_buttons::solve(&homes, [reference.x, reference.y], [canvas.x, canvas.y], rect(bounds)) {
            result.set(&id, Vector2::new(x, y));
        }
        result
    }

    /// FloatingLayoutProfile.key: `"WxH"` for a display, `""` for desktop.
    #[func]
    fn profile_key(size: Vector2i) -> GString {
        GString::from(display_key(size).as_str())
    }

    /// FloatingLayoutProfile.path: the profile's file beside `base`.
    #[func]
    fn profile_path(base: GString, size: Vector2i) -> GString {
        path_string(&floating_profile::path(Path::new(&base.to_string()), &display_key(size)))
    }

    /// The file a new profile copies, or `""` when there is none.
    #[func]
    fn profile_seed(base: GString, size: Vector2i) -> GString {
        floating_profile::seed(Path::new(&base.to_string()), &display_key(size))
            .map_or_else(GString::new, |seed| path_string(&seed))
    }
}
