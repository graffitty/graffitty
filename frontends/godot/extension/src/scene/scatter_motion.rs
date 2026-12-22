use godot::classes::{IRefCounted, RefCounted};
use godot::prelude::*;
use graffitty_scene_core::scatter_motion as motion;

#[derive(GodotClass)]
#[class(base = RefCounted)]
struct SceneScatterMotion {
    base: Base<RefCounted>,
}

#[godot_api]
impl IRefCounted for SceneScatterMotion {
    fn init(base: Base<RefCounted>) -> Self {
        Self { base }
    }
}

#[godot_api]
impl SceneScatterMotion {
    #[func]
    fn clock(&self, phase: f32, rank: f32, arriving: bool) -> f32 {
        if arriving {
            motion::arrival(phase, rank)
        } else {
            motion::clock(phase, rank)
        }
    }

    #[func]
    fn retire_pose(&self, position: f32, velocity: f32, elapsed: f32) -> f32 {
        motion::retire_pose(position, velocity, elapsed)
    }

    #[func]
    fn retire_progress(&self, phase: f32, elapsed: f32) -> f32 {
        motion::retire_progress(phase, elapsed)
    }

    #[func]
    fn retire_flight(&self, phase: f32, rank: f32, elapsed: f32) -> f32 {
        motion::retire_flight(phase, rank, elapsed)
    }

    #[func]
    fn wind(&self, uv: Vector2, jitter: Vector2) -> Vector2 {
        let [x, y] = motion::wind([uv.x, uv.y], [jitter.x, jitter.y]);
        Vector2::new(x, y)
    }

    #[func]
    fn drift(&self, uv: Vector2, jitter: Vector2, gust: Vector2) -> Vector2 {
        let [x, y] = motion::drift([uv.x, uv.y], [jitter.x, jitter.y], [gust.x, gust.y]);
        Vector2::new(x, y)
    }

    #[func]
    fn wind_distance(&self, flight: f32) -> f32 {
        motion::wind_distance(flight)
    }
}
