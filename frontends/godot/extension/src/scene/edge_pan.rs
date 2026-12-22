//! Convert the shared pane-drag edge pan to Godot control coordinates.
use super::*;
use graffitty_scene_core::edge_pan::{self, EdgePan};

fn bounds(visible: Rect2) -> (Vec2, Vec2) {
    (v2(visible.position), v2(visible.position + visible.size))
}

#[derive(GodotClass)]
#[class(init, base=RefCounted)]
struct SceneEdgePan {
    pan: EdgePan,
}

#[godot_api]
impl SceneEdgePan {
    /// Screen pixels to pan this frame; zero outside the band or while dwelling.
    #[func]
    fn advance(&mut self, cursor: Vector2, visible: Rect2, dt: f32) -> Vector2 {
        let (min, max) = bounds(visible);
        g2(self.pan.advance(v2(cursor), min, max, dt).unwrap_or(Vec2::ZERO))
    }
    #[func]
    fn reset(&mut self) {
        self.pan.reset();
    }
    #[func]
    fn held(&self) -> f32 {
        self.pan.held()
    }
    #[func]
    fn pressure(cursor: Vector2, visible: Rect2) -> Vector2 {
        let (min, max) = bounds(visible);
        g2(edge_pan::pressure(v2(cursor), min, max))
    }
    #[func]
    fn travel(held: f32) -> f32 {
        edge_pan::travel(held)
    }
    #[func]
    fn band() -> f32 {
        edge_pan::BAND
    }
    #[func]
    fn delay() -> f32 {
        edge_pan::DELAY
    }
    #[func]
    fn ramp() -> f32 {
        edge_pan::RAMP
    }
    #[func]
    fn max_speed() -> f32 {
        edge_pan::MAX_SPEED
    }
}
