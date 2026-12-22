//! Presentation transform for the terminal that received typing input.
use graffitty_client_config::config::Settings;
use graffitty_scene_core::pane_zoom::PaneZoom;
use std::time::Instant;

pub fn amount(settings: &Settings) -> f32 {
    settings
        .effects
        .as_ref()
        .and_then(|t| t.terminal.as_ref()?.typing_pane_zoom.as_ref()?.scale)
        .unwrap_or(1.1)
        .clamp(1., 2.) as f32
}

#[derive(Default)]
pub struct Animation {
    zoom: PaneZoom<u64>,
    tab: Option<u64>,
    last: Option<Instant>,
}

impl Animation {
    pub fn pulse(&mut self, tab: Option<u64>, id: u64, settings: &Settings) {
        let effects = settings.effects.as_ref();
        if amount(settings) <= 1.
            || effects.is_some_and(|fx| {
                fx.profile.as_deref() == Some("off")
                    || fx
                        .disabled
                        .as_ref()
                        .is_some_and(|list| list.iter().any(|s| s == "pane_zoom"))
            })
        {
            return;
        }
        if self.tab != tab {
            *self = Self::default();
        }
        self.tab = tab;
        let idle_after = effects
            .and_then(|fx| fx.behavior.as_ref()?.idle_after)
            .unwrap_or(1.5) as f32;
        self.zoom.pulse(id, idle_after);
        self.last.get_or_insert_with(Instant::now);
    }

    /// End the typing trigger; displayed weights ease back as when idle.
    pub fn cancel(&mut self) {
        self.zoom.cancel();
    }

    pub fn advance(
        &mut self,
        tab: Option<u64>,
        focused: Option<u64>,
        settings: &Settings,
        now: Instant,
    ) -> bool {
        let Some(last) = self.last else { return false };
        if tab != self.tab {
            *self = Self::default();
            return false;
        }
        let dt = now.saturating_duration_since(last).as_secs_f32();
        #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
        let dt = crate::adaptive::bench_clock::pane_step().unwrap_or(dt);
        self.last = Some(now);
        let behavior = settings.effects.as_ref().and_then(|e| e.behavior.as_ref());
        let rise = behavior.and_then(|b| b.enter_duration).unwrap_or(0.8) as f32;
        let fall = behavior.and_then(|b| b.leave_duration).unwrap_or(2.5) as f32;
        self.zoom.advance(dt, focused.as_ref(), rise, fall, |_| {});
        if self.zoom.is_empty() {
            self.last = None;
        }
        self.last.is_some()
    }

    pub fn animating(&self, id: u64) -> bool {
        self.zoom.weight(&id).is_some()
    }

    pub fn raised(&self) -> Option<u64> {
        self.zoom.raised().copied()
    }

    pub fn depth(&self) -> f32 {
        self.zoom.raised().and_then(|id| self.zoom.weight(id)).unwrap_or_default()
    }

    pub fn visual(
        &self,
        id: u64,
        rect: [f32; 4],
        bounds: Option<[f32; 4]>,
        amount: f32,
    ) -> ([f32; 4], f32) {
        let pose = self.zoom.visual(&id, rect, bounds, amount);
        (pose.rect, pose.scale)
    }

    /// Godot's `typing_zoom_rect`: where `id` is drawn once its current
    /// animation lands; `None` while the pane is not magnified.
    ///
    /// Adaptive framing aims at this landing size rather than chasing the
    /// animation.
    pub fn landing(
        &self,
        id: u64,
        focused: Option<u64>,
        rect: [f32; 4],
        bounds: Option<[f32; 4]>,
        amount: f32,
    ) -> Option<[f32; 4]> {
        self.zoom.landing(&id, focused.as_ref(), rect, bounds, amount)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn depth_follows_the_sheet_through_focus_change() {
        let mut animation = Animation::default();
        animation.zoom.pulse(2, 1.);
        animation.zoom.advance(0.25, Some(&2), 0.5, 1., |_| {});
        assert!((0.0..1.0).contains(&animation.depth()));
        assert!(animation.depth() > 0.);
        animation.zoom.advance(0.016, Some(&1), 0.5, 1., |_| {});
        assert_eq!(animation.raised(), Some(2));
        assert!(animation.depth() > 0.);
        animation.cancel();
        animation.zoom.advance(2., Some(&2), 0.5, 1., |_| {});
        assert_eq!(animation.depth(), 0.);
    }

    #[test]
    fn status_strip_tracks_the_typing_edge_without_resizing() {
        let mut zoom = Animation::default();
        let strip = [LOWER[0], LOWER[1] - 47., 160., 44.];
        zoom.zoom.pulse(2, 1.);
        for dt in [0., 0.05, 0.8, 0.25, 3.] {
            zoom.zoom.advance(dt, Some(&2), 0.5, 1., |_| {});
            let visual = zoom.visual(2, LOWER, Some(BOUNDS), 1.1).0;
            let moved = graffitty_workspace_core::status_strip::carry(strip, LOWER, visual, [160., 44.]).unwrap();
            assert_eq!(moved, [visual[0], visual[1] - 47., 160., 44.]);
        }
    }

    // Two stacked full-width tiles of a 1536 × 906 Main area, the lower one typed in.
    const BOUNDS: [f32; 4] = [56., 8., 1536., 906.];
    const LOWER: [f32; 4] = [56., 465., 1536., 449.];

    #[test]
    fn a_full_width_tile_lands_past_mains_side_edges_like_godot() {
        let settings = Settings::default();
        let mut zoom = Animation::default();
        zoom.pulse(Some(1), 2, &settings);
        // The animation has not moved yet, but framing aims at where it lands.
        assert_eq!(zoom.visual(2, LOWER, Some(BOUNDS), amount(&settings)).0, LOWER);
        let [x, y, w, h] = zoom.landing(2, Some(2), LOWER, Some(BOUNDS), amount(&settings)).unwrap();
        assert!((w - 1689.6).abs() < 0.01 && (h - 493.9).abs() < 0.01);
        assert!((x - -20.8).abs() < 0.01, "spans both side edges, so grows past both: {x}");
        assert!((y + h - (BOUNDS[1] + BOUNDS[3])).abs() < 0.01, "anchored on its bottom edge: {y}");
        assert_eq!(zoom.landing(1, Some(2), [56., 8., 1536., 449.], Some(BOUNDS), 1.1), None);
        // Focus moved away: it lands back on its tile.
        assert_eq!(zoom.landing(2, Some(1), LOWER, Some(BOUNDS), 1.1), Some(LOWER));
    }

    /// Mirrors `expanded_depth_smoke.gd` typing zoom checks: pulsing the left
    /// tile creates only a partial overlap over its sibling, keeps the
    /// shrinking pane raised above its neighbour after focus changes while
    /// leaving the uncovered sibling clickable, and clears glass on cancel.
    #[test]
    fn typing_zoom_overlaps_neighbor_partially_and_preserves_background_hits() {
        use graffitty_protocol::SessionId;
        use graffitty_scene_core::{glam::Vec2, pane_stack::PaneStack};
        use graffitty_workspace_core::tiling::frosted_glass;

        let area = [0., 0., 1008., 800.];
        let left = [0., 0., 500., 800.];
        let right = [508., 0., 500., 800.];
        let mut animation = Animation::default();
        animation.zoom.pulse(1, 1.0);
        animation.zoom.advance(0.5, Some(&1), 0.5, 1.0, |_| {});

        let (shown_left, scale) = animation.visual(1, left, Some(area), 1.1);
        assert!(scale > 1.0);
        let overlap_left = shown_left[0].max(right[0]);
        let overlap_right = (shown_left[0] + shown_left[2]).min(right[0] + right[2]);
        let overlap_w = overlap_right - overlap_left;
        assert!(
            overlap_w > 0. && overlap_w < right[2],
            "typing zoom should overlap only part of the neighbour: {shown_left:?} vs {right:?}"
        );
        assert!(frosted_glass(animation.depth(), 1., false).radius > 0.);

        // Shifting focus to the neighbour keeps the shrinking pane raised above it,
        // while the neighbour's uncovered area still receives pointer hits.
        animation.zoom.advance(0.016, Some(&2), 0.5, 1.0, |_| {});
        assert_eq!(animation.raised(), Some(1));
        assert!(animation.depth() > 0.);
        let order: Vec<u64> = crate::framing::pane_layers(
            &[SessionId(1), SessionId(2)],
            animation.raised().into_iter().collect(),
            None,
        )
        .map(|p| p.0)
        .collect();
        assert_eq!(order, [2, 1], "shrinking typed pane stays painted above its neighbour");

        let (shrinking_left, _) = animation.visual(1, left, Some(area), 1.1);
        let stack = PaneStack::new(vec![
            crate::framing::pane_layer(2u64, 0, right, right).unwrap(),
            crate::framing::pane_layer(1u64, 1, left, shrinking_left).unwrap(),
        ]);
        assert_eq!(
            stack.pick(Vec2::new(right[0] + right[2] - 20., 400.)),
            Some(&2),
            "background sibling stays clickable outside the overlap"
        );

        animation.cancel();
        animation.zoom.advance(3.0, Some(&2), 0.5, 1.0, |_| {});
        assert_eq!(animation.depth(), 0.);
        assert_eq!(animation.raised(), None);
        let cleared = frosted_glass(animation.depth(), 1., false);
        assert_eq!((cleared.opacity, cleared.radius), (1., 0.));
    }

    #[test]
    fn preference_reaches_animation_identity_disables_and_never_enables_camera_zoom() {
        let mut settings = Settings::default();
        settings.effects = serde_json::from_value(serde_json::json!({
            "terminal": {"typing_pane_zoom": {"scale": 1.15}},
            "disabled": ["camera.zoom"]
        }))
        .unwrap();
        assert!((amount(&settings) - 1.15).abs() < 1e-6);

        let mut animation = Animation::default();
        animation.pulse(Some(1), 1, &settings);
        assert!(animation.animating(1));
        assert_eq!(animation.raised(), Some(1));
        let start = animation.last.unwrap();
        animation.advance(Some(1), Some(1), &settings, start + std::time::Duration::from_secs(1));
        let (_, scale) = animation.visual(1, [300., 200., 400., 300.], None, amount(&settings));
        assert!(scale > 1.14 && scale <= 1.1501, "expected 1.15x pane zoom, got {scale}");
        assert!(!crate::effects::allowed(&settings, "camera.zoom"), "pane zoom must not enable camera.zoom");
        assert_eq!(crate::adaptive::Camera::default().zoom(), 1.0);

        let mut disabled = Settings::default();
        disabled.effects = serde_json::from_value(serde_json::json!({
            "terminal": {"typing_pane_zoom": {"scale": 1.0}}
        }))
        .unwrap();
        assert_eq!(amount(&disabled), 1.0);
        let mut idle = Animation::default();
        idle.pulse(Some(1), 1, &disabled);
        assert!(!idle.animating(1));
        assert_eq!(idle.raised(), None);
    }
}
