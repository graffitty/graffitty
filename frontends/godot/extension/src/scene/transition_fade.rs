use godot::classes::{IRefCounted, RefCounted};
use godot::prelude::*;
use graffitty_scene_core::transition_fade;

/// `TabTransition2D`'s backing and graph fades (scene-core `transition_fade`).
#[derive(GodotClass)]
#[class(base = RefCounted)]
struct SceneTransitionFade {
    base: Base<RefCounted>,
}

#[godot_api]
impl IRefCounted for SceneTransitionFade {
    fn init(base: Base<RefCounted>) -> Self {
        Self { base }
    }
}

#[godot_api]
impl SceneTransitionFade {
    #[func]
    fn phase(progress: f64) -> f64 {
        transition_fade::phase(progress)
    }

    #[func]
    fn backing_flight(&self, progress: f32) -> f32 {
        transition_fade::backing_flight(progress)
    }

    #[func]
    fn backing_scale(&self, progress: f32) -> f32 {
        transition_fade::backing_scale(progress)
    }

    #[func]
    fn graph_alpha(&self, progress: f32) -> f32 {
        transition_fade::graph_alpha(progress)
    }
}
