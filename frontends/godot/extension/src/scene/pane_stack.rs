//! Keep native handles in the adapter. Only sheet coordinates reach scene-core.
use super::*;
use godot::classes::Control;
use graffitty_scene_core::{
    glam::Affine2,
    pane_frame::{PaneFrame, PaneSample},
};

#[derive(GodotClass)]
#[class(init, base=RefCounted)]
struct ScenePaneStack {
    panes: Vec<(GString, Gd<Control>)>,
    frame: PaneFrame<usize>,
    membership_changed: bool,
    revision: i64,
    bounds: VarDictionary,
    headers: Option<(f32, VarDictionary)>,
}

#[godot_api]
impl ScenePaneStack {
    #[func]
    fn set_members(&mut self, panes: Array<Gd<Control>>) {
        let members: Vec<_> = panes
            .iter_shared()
            .map(|p| (p.get("key").to::<GString>(), p))
            .collect();
        // A removed Control can already be freed when the next capture runs.
        if members.len() != self.panes.len()
            || members
                .iter()
                .zip(&self.panes)
                .any(|((key, pane), (old_key, old))| {
                    key != old_key || pane.instance_id_unchecked() != old.instance_id_unchecked()
                })
        {
            self.panes = members;
            self.membership_changed = true;
        }
    }

    /// Check live controls even within a frame. A drag or a depth change can
    /// occur between two input events without a render in between.
    #[func]
    fn capture(&mut self, snap: bool) -> i64 {
        let samples = self
            .panes
            .iter()
            .enumerate()
            .filter_map(|(key, (_, pane))| {
                if !pane.is_instance_valid() || !pane.is_visible() {
                    return None;
                }
                let t = pane.get_transform();
                let mut origin = v2(t.origin);
                if snap && pane.get_rotation().abs() < 0.00001 {
                    origin = (origin + Vec2::splat(0.5)).floor();
                }
                Some(PaneSample {
                    key,
                    z: pane.get_z_index(),
                    size: v2(pane.get_size()),
                    transform: Affine2::from_cols(v2(t.a), v2(t.b), origin),
                })
            });
        if self.frame.update(samples) || self.membership_changed {
            self.membership_changed = false;
            self.revision += 1;
            self.headers = None;
            let mut bounds = VarDictionary::new();
            for sample in self.frame.samples() {
                let [x, y, w, h] = sample.bounds();
                bounds.set(
                    &self.panes[sample.key].0,
                    Rect2::new(Vector2::new(x, y), Vector2::new(w, h)),
                );
            }
            self.bounds = bounds;
        }
        self.revision
    }

    #[func]
    fn rectangles(&self) -> VarDictionary {
        self.bounds.clone()
    }

    #[func]
    fn exposed_headers(&mut self, height: f32) -> VarDictionary {
        if let Some((h, keys)) = &self.headers
            && *h == height
        {
            return keys.clone();
        }
        let mut keys = VarDictionary::new();
        for &index in self.frame.stack().exposed_headers(height) {
            keys.set(&self.panes[index].0, true);
        }
        self.headers = Some((height, keys.clone()));
        keys
    }

    #[func]
    fn pick(&self, point: Vector2) -> GString {
        self.frame
            .stack()
            .pick(v2(point))
            .map(|&i| self.panes[i].0.clone())
            .unwrap_or_default()
    }
}
