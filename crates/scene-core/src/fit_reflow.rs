//! A fit that changes the main area under the camera.
//!
//! The view on screen is kept as an image while the panes reflow. The camera
//! then starts with one point of the layout, the focused pane's top-left,
//! where the image shows it, at the same scale. The image follows that point
//! at one uniform scale and fades out. Nothing is stretched per axis.
//!
//! A projection is `(scale, x, y)`: screen = scale * point + (x, y), with the
//! point measured from the main area's top-left.

/// The animation's eased weight at which the image has faded out.
pub const FADE_WEIGHT: f32 = 0.4;

/// Where the camera draws `point`.
pub fn place((scale, x, y): (f32, f32, f32), point: [f32; 2]) -> [f32; 2] {
    [x + point[0] * scale, y + point[1] * scale]
}

/// The projection that draws `new` where `held` drew `old`, at its scale.
pub fn registered(held: (f32, f32, f32), old: [f32; 2], new: [f32; 2]) -> (f32, f32, f32) {
    let [x, y] = place(held, old);
    (held.0, x - new[0] * held.0, y - new[1] * held.0)
}

/// The part of the image shown over `frame` when the image's point `held` is
/// drawn at `live`, `ratio` times larger. All in window coordinates.
pub fn image_source(frame: [f32; 4], held: [f32; 2], live: [f32; 2], ratio: f32) -> [f32; 4] {
    [
        held[0] + (frame[0] - live[0]) / ratio,
        held[1] + (frame[1] - live[1]) / ratio,
        frame[2] / ratio,
        frame[3] / ratio,
    ]
}

/// The image's opacity at the fit's eased `weight`.
pub fn image_opacity(weight: f32) -> f32 {
    1. - crate::depth_blur::smoothstep(0., FADE_WEIGHT, weight)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_camera_starts_with_the_pane_where_the_image_shows_it() {
        let held = (0.5, 100., 80.);
        let (old, new) = ([400., 0.], [620., 32.]);
        let start = registered(held, old, new);
        assert_eq!(start.0, held.0, "same scale on both axes");
        assert_eq!(place(start, new), place(held, old));
        assert_eq!(registered(held, old, old), held);
    }

    #[test]
    fn the_image_follows_the_pane_at_one_scale() {
        let frame = [0., 32., 1000., 600.];
        assert_eq!(image_source(frame, [300., 112.], [300., 112.], 1.), frame);
        let source = image_source(frame, [300., 112.], [200., 72.], 2.);
        // The pane's corner on screen samples the pane's corner in the image.
        let sample = [0, 1].map(|i| source[i] + ([200., 72.][i] - frame[i]) / frame[i + 2] * source[i + 2]);
        assert_eq!(sample, [300., 112.]);
        assert_eq!(frame[2] / source[2], frame[3] / source[3]);
    }

    #[test]
    fn the_image_fades_out_early_and_stays_out() {
        assert_eq!(image_opacity(0.), 1.);
        assert!((image_opacity(FADE_WEIGHT / 2.) - 0.5).abs() < 1e-6);
        assert_eq!(image_opacity(FADE_WEIGHT), 0.);
        assert_eq!(image_opacity(1.), 0.);
    }
}
