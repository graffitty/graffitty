//! Convert the shared pose into Godot control coordinates.
use godot::prelude::*;
use graffitty_scene_core::pane_zoom::{PanePose, PaneZoom};

fn rect(r: Rect2) -> [f32; 4] {
    [r.position.x, r.position.y, r.size.x, r.size.y]
}
fn gdrect([x, y, w, h]: [f32; 4]) -> Rect2 {
    Rect2::new(Vector2::new(x, y), Vector2::new(w, h))
}

#[derive(GodotClass)]
#[class(init, base=RefCounted)]
struct ScenePaneZoom {
    animation: PaneZoom<String>,
}

#[godot_api]
impl ScenePaneZoom {
    #[func]
    fn pulse(&mut self, pane: GString, idle_after: f32) {
        self.animation.pulse(pane.to_string(), idle_after);
    }
    #[func]
    fn cancel(&mut self) {
        self.animation.cancel();
    }
    #[func]
    fn raised(&self) -> GString {
        self.animation
            .raised()
            .map(|s| GString::from(s.as_str()))
            .unwrap_or_default()
    }
    #[func]
    fn remaining(&self) -> f32 {
        self.animation.remaining()
    }
    #[func]
    fn weight(&self, pane: GString) -> f32 {
        self.animation.weight(&pane.to_string()).unwrap_or_default()
    }
    #[func]
    fn target_weight(&self, pane: GString, focused: GString) -> f32 {
        self.animation
            .target(&pane.to_string(), Some(&focused.to_string()))
    }
    #[func]
    fn keys(&self) -> PackedStringArray {
        self.animation
            .keys()
            .map(|key| GString::from(key.as_str()))
            .collect()
    }
    #[func]
    fn is_empty(&self) -> bool {
        self.animation.is_empty()
    }
    #[func]
    fn advance(&mut self, dt: f32, focused: GString, enter: f32, leave: f32) -> PackedStringArray {
        let mut keys = PackedStringArray::new();
        self.animation
            .advance(dt, Some(&focused.to_string()), enter, leave, |k| {
                keys.push(&GString::from(k.as_str()));
            });
        keys
    }
    #[func]
    fn geometry(rest: Rect2, zoom: f32, bounds: Rect2) -> Rect2 {
        gdrect(PanePose::new(rect(rest), Some(rect(bounds)), zoom).rect)
    }
    #[func]
    fn control_pose(&self, pane: GString, rest: Rect2, amount: f32, bounds: Rect2) -> Vector3 {
        let pose = self
            .animation
            .visual(&pane.to_string(), rect(rest), Some(rect(bounds)), amount);
        Vector3::new(pose.pivot[0], pose.pivot[1], pose.scale)
    }
    #[func]
    fn landing(
        &self,
        pane: GString,
        focused: GString,
        rest: Rect2,
        amount: f32,
        bounds: Rect2,
    ) -> Rect2 {
        self.animation
            .landing(
                &pane.to_string(),
                Some(&focused.to_string()),
                rect(rest),
                Some(rect(bounds)),
                amount,
            )
            .map(gdrect)
            .unwrap_or_default()
    }
}
