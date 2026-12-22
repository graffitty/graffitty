//! The inspection camera: Fit to Pane, Fit to Main View and the overview fit.
//!
//! Spec: Godot `WorkspaceView._animate_inspection` (WorkspaceView.gd). A fit
//! runs [`SECONDS`]. Each sample eases the elapsed fraction with Godot's
//! `Tween.TRANS_CUBIC` + `EASE_IN_OUT` ([`ease`]). The sheet point under the
//! view centre then moves linearly while the zoom moves in log space
//! ([`sample`]). The Main View outline and the graph ports fade linearly in
//! time, not eased, from the opacity shown when the fit began ([`fade`]).
//!
//! A [`View`] is Godot's `navigation_center` and `navigation_zoom`:
//! screen = (sheet - center) * zoom + viewport centre. Frontends that keep a
//! `(scale, x, y)` projection (screen = scale * sheet + (x, y)) convert with
//! [`View::from_projection`] and [`View::projection`].

/// `_animate_inspection`'s tween length in seconds.
pub const SECONDS: f32 = 0.3;

/// Godot's `Tween.interpolate_value(0, 1, t, 1, TRANS_CUBIC, EASE_IN_OUT)`.
/// `t` is clamped to 0..=1.
pub fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        4.0 * t * t * t
    } else {
        1.0 - (2.0 - 2.0 * t).powi(3) * 0.5
    }
}

/// The elapsed fraction of a fit `seconds` after it began.
pub fn progress(seconds: f32) -> f32 {
    (seconds / SECONDS).clamp(0.0, 1.0)
}

/// Godot's `navigation_center` (the sheet point at the viewport centre) and
/// `navigation_zoom`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub center: [f32; 2],
    pub zoom: f32,
}

impl View {
    /// The view that `(scale, x, y)` shows, with `screen_center` the viewport
    /// centre in the same screen coordinates.
    pub fn from_projection((scale, x, y): (f32, f32, f32), screen_center: [f32; 2]) -> Self {
        Self {
            center: [
                (screen_center[0] - x) / scale,
                (screen_center[1] - y) / scale,
            ],
            zoom: scale,
        }
    }

    /// This view as `(scale, x, y)` for a viewport centred on `screen_center`.
    pub fn projection(self, screen_center: [f32; 2]) -> (f32, f32, f32) {
        (
            self.zoom,
            screen_center[0] - self.center[0] * self.zoom,
            screen_center[1] - self.center[1] * self.zoom,
        )
    }
}

/// The camera `progress` (elapsed fraction) through a fit from `start` to
/// `target`. It is exactly `start` at 0 and exactly `target` at 1.
pub fn sample(start: View, target: View, progress: f32) -> View {
    let weight = ease(progress);
    if weight <= 0.0 {
        return start;
    }
    if weight >= 1.0 {
        return target;
    }
    let lerp = |a: f32, b: f32| a + (b - a) * weight;
    View {
        center: [
            lerp(start.center[0], target.center[0]),
            lerp(start.center[1], target.center[1]),
        ],
        zoom: lerp(start.zoom.ln(), target.zoom.ln()).exp(),
    }
}

/// The Main View outline and port opacity `progress` through a fit, from the
/// opacity shown when it began. This is linear in time, as Godot's
/// `lerpf(from_alpha, to_alpha, progress)`.
pub fn fade(from: f32, to: f32, progress: f32) -> f32 {
    let progress = progress.clamp(0.0, 1.0);
    from + (to - from) * progress
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ease_matches_godot_cubic_in_out() {
        // Tween.interpolate_value(0, 1, t, 1, TRANS_CUBIC, EASE_IN_OUT).
        for (t, w) in [
            (0.0, 0.0),
            (0.1, 0.004),
            (0.25, 0.0625),
            (0.5, 0.5),
            (0.75, 0.9375),
            (0.9, 0.996),
            (1.0, 1.0),
        ] {
            assert!((ease(t) - w).abs() < 1e-6, "ease({t}) = {}", ease(t));
        }
        assert_eq!(ease(-1.0), 0.0);
        assert_eq!(ease(2.0), 1.0);
        for i in 0..100 {
            let t = i as f32 / 100.0;
            assert!(ease(t) <= ease(t + 0.01));
            // Symmetric about the midpoint.
            assert!((ease(t) + ease(1.0 - t) - 1.0).abs() < 1e-6);
        }
    }

    #[test]
    fn progress_runs_three_tenths_of_a_second() {
        assert_eq!(progress(0.0), 0.0);
        assert_eq!(progress(0.15), 0.5);
        assert_eq!(progress(SECONDS), 1.0);
        assert_eq!(progress(5.0), 1.0);
        assert_eq!(progress(-1.0), 0.0);
    }

    #[test]
    fn the_centre_moves_linearly_and_the_zoom_geometrically() {
        let start = View {
            center: [200.0, 100.0],
            zoom: 1.0,
        };
        let target = View {
            center: [125.0, 50.0],
            zoom: 4.0,
        };
        let mid = sample(start, target, 0.5);
        assert_eq!(mid.center, [162.5, 75.0]);
        assert!((mid.zoom - 2.0).abs() < 1e-6);
        // At a quarter of the time the weight is 1/16: zoom 4^(1/16).
        let quarter = sample(start, target, 0.25);
        assert!((quarter.zoom - 4.0_f32.powf(0.0625)).abs() < 1e-6);
        assert!((quarter.center[0] - (200.0 - 75.0 * 0.0625)).abs() < 1e-4);
        assert_eq!(sample(start, target, 0.0), start);
        assert_eq!(sample(start, target, 1.0), target);
        assert_eq!(sample(start, target, 3.0), target);
    }

    #[test]
    fn projections_round_trip_through_the_view() {
        let projection = (0.5_f32, -40.0_f32, 30.0_f32);
        let centre = [640.0, 400.0];
        let view = View::from_projection(projection, centre);
        assert_eq!(
            view,
            View {
                center: [1360.0, 740.0],
                zoom: 0.5
            }
        );
        assert_eq!(view.projection(centre), projection);
        // The sheet point under the viewport centre stays under it.
        let (s, x, y) = view.projection(centre);
        assert_eq!([s * view.center[0] + x, s * view.center[1] + y], centre);
    }

    /// GPUI's former `framing::fit_sample` case: a 1x view at the origin to a
    /// 4x view, sampled halfway in projection terms.
    #[test]
    fn projection_samples_match_the_former_gpui_fit() {
        let (start, target, centre) = ((1.0, 0.0, 0.0), (4.0, -300.0, -100.0), [200.0, 100.0]);
        let view = |p| View::from_projection(p, centre);
        let (zoom, x, y) = sample(view(start), view(target), 0.5).projection(centre);
        assert!((zoom - 2.0).abs() < 1e-5);
        let sheet = [(centre[0] - x) / zoom, (centre[1] - y) / zoom];
        assert!((sheet[0] - 162.5).abs() < 1e-3 && (sheet[1] - 75.0).abs() < 1e-3);
        assert_eq!(
            sample(view(start), view(target), 1.0).projection(centre),
            target
        );
    }

    #[test]
    fn fades_are_linear_in_time_and_reverse_from_the_shown_opacity() {
        assert_eq!(fade(0.0, 1.0, 0.25), 0.25);
        assert_eq!(fade(0.0, 1.0, 0.5), 0.5);
        // A reversed fit starts from the opacity on screen, not from 1.
        assert_eq!(fade(0.5, 0.0, 0.0), 0.5);
        assert_eq!(fade(0.5, 0.0, 0.5), 0.25);
        assert_eq!(fade(0.5, 0.0, 1.0), 0.0);
        assert_eq!(fade(0.0, 1.0, 7.0), 1.0);
    }
}
