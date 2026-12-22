//! Expose the shared smear corner step to CursorTrail.gd and CursorTrail2D.gd.
use super::*;
use graffitty_scene_core::effects;

#[derive(GodotClass)]
#[class(init, base=RefCounted)]
struct SceneCursorTrail {}

#[godot_api]
impl SceneCursorTrail {
    /// One smear step in cell coordinates. Returns `{"corners", "active"}`.
    #[func]
    fn advance_corners(
        corners: PackedVector2Array,
        target: PackedVector2Array,
        dt: f32,
        decay: Vector2,
        cell_pixels: Vector2,
    ) -> VarDictionary {
        let mut result = VarDictionary::new();
        let (Ok(mut from), Ok(to)) = (<[Vec2; 4]>::try_from(points(corners)), <[Vec2; 4]>::try_from(points(target)))
        else {
            result.set("corners", &PackedVector2Array::new());
            result.set("active", false);
            return result;
        };
        let active = effects::advance_corners(&mut from, to, dt, [decay.x, decay.y], v2(cell_pixels));
        result.set("corners", &gdpoints(from));
        result.set("active", active);
        result
    }
}
