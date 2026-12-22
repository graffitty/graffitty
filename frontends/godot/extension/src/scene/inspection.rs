use godot::classes::{IRefCounted, RefCounted};
use godot::prelude::*;
use graffitty_scene_core::inspection::{self, View};

/// `WorkspaceView._animate_inspection`'s camera and fades (scene-core `inspection`).
#[derive(GodotClass)]
#[class(base = RefCounted)]
struct SceneInspection {
    base: Base<RefCounted>,
}

#[godot_api]
impl IRefCounted for SceneInspection {
    fn init(base: Base<RefCounted>) -> Self {
        Self { base }
    }
}

#[godot_api]
impl SceneInspection {
    /// The tween length in seconds.
    #[func]
    fn seconds(&self) -> f32 {
        inspection::SECONDS
    }

    /// The eased weight `progress` through a fit (TRANS_CUBIC, EASE_IN_OUT).
    #[func]
    fn weight(&self, progress: f32) -> f32 {
        inspection::ease(progress)
    }

    /// `navigation_center` (x, y) and `navigation_zoom` (z) `progress`
    /// through a fit.
    #[func]
    fn sample(
        &self,
        start_center: Vector2,
        start_zoom: f32,
        target_center: Vector2,
        target_zoom: f32,
        progress: f32,
    ) -> Vector3 {
        let view = |center: Vector2, zoom: f32| View {
            center: [center.x, center.y],
            zoom,
        };
        let View {
            center: [x, y],
            zoom,
        } = inspection::sample(
            view(start_center, start_zoom),
            view(target_center, target_zoom),
            progress,
        );
        Vector3::new(x, y, zoom)
    }

    /// The Main View outline and port opacity, linear in time.
    #[func]
    fn fade(&self, from: f32, to: f32, progress: f32) -> f32 {
        inspection::fade(from, to, progress)
    }
}
