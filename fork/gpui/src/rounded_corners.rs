//! Graffitty: Godot StyleBoxFlat's rounded-panel coverage in logical points.
//!
//! The CPU span painter (graffitty-gpui `dock::rounded_surface`) and wgpu's
//! single-quad `fs_backdrop` (`backdrop_corner_distance` in `shaders.wgsl`)
//! both follow this module, so their pixels agree exactly.

/// Outward normals of Godot's eight-segment quarter circle, divided by
/// `cos(π/32)` so each chord's midpoint lies on the circle: the nearest f32 to
/// `(cos θ, sin θ) / cos(π/32)` for `θ = (i + ½)·π/16`.
///
/// Fixed bits keep every platform's `sin`/`cos` out of the result.
/// `shaders.wgsl` repeats these bits; the wgpu tests compare them.
pub const CORNER_NORMALS: [[f32; 2]; 8] = [
    [f32::from_bits(0x3f800000), f32::from_bits(0x3dc9b5dc)],
    [f32::from_bits(0x3f76297d), f32::from_bits(0x3e95584b)],
    [f32::from_bits(0x3f62dd40), f32::from_bits(0x3ef285e0)],
    [f32::from_bits(0x3f46d923), f32::from_bits(0x3f2330c4)],
    [f32::from_bits(0x3f2330c4), f32::from_bits(0x3f46d923)],
    [f32::from_bits(0x3ef285e0), f32::from_bits(0x3f62dd40)],
    [f32::from_bits(0x3e95584b), f32::from_bits(0x3f76297d)],
    [f32::from_bits(0x3dc9b5dc), f32::from_bits(0x3f800000)],
];

/// Distance from the corner center along the nearest normal of the
/// eight-segment quarter circle. Off the corner (`dx` or `dy` not positive)
/// it is the straight edge's distance.
pub fn corner_distance(dx: f32, dy: f32) -> f32 {
    if dx <= 0. || dy <= 0. {
        return dx.max(dy);
    }
    CORNER_NORMALS
        .iter()
        .map(|[nx, ny]| dx * nx + dy * ny)
        .fold(0., f32::max)
}

/// Split points between `min` and `max`: one-point spans within `margin` of
/// each edge, so flat spans between need just one sample and one paint.
pub fn edge_spans(edges: [f32; 4], margin: f32, min: f32, max: f32) -> Vec<i32> {
    let mut points = vec![min.floor() as i32, max.ceil() as i32];
    for edge in edges {
        let low = (edge - margin).floor().max(min.floor()) as i32;
        let high = (edge + margin).ceil().min(max.ceil()) as i32;
        points.extend(low..=high);
    }
    points.sort_unstable();
    points.dedup();
    points
}

/// Covers a `width` × `height` rounded rectangle with `paint([x, y, w, h],
/// coverage)` rects, relative to its top-left, skipping uncovered ones.
///
/// Rows start at `first_row` (`-1.` adds the straight top fringe above the
/// edge). With `step` (one physical pixel in points) below 1, corner points
/// are antialiased per physical pixel as Godot's StyleBoxFlat draws them: half
/// a point less radius, feathered over half a point.
pub fn rounded_spans(
    width: f32,
    height: f32,
    radius: f32,
    first_row: f32,
    step: f32,
    mut paint: impl FnMut([f32; 4], f32),
) {
    let radius = radius.min(width * 0.5).min(height * 0.5);
    let fine = |x: f32, y: f32| {
        let r = radius - 0.5;
        let mut sum = 0.;
        for (i, j) in [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)] {
            let (px, py) = (x + i * step, y + j * step);
            let (qx, qy) = (px.min(width - px), py.min(height - py));
            let d = if qx < r && qy < r { r - (r - qx).hypot(r - qy) } else { qx.min(qy) };
            sum += ((d + 0.25) / 0.5).clamp(0., 1.);
        }
        sum / 4.
    };
    let coverage = |x: i32, y: i32| {
        let x = x as f32 + 0.5;
        let y = y as f32 + 0.5;
        let d = corner_distance(radius - x.min(width - x), radius - y.min(height - y));
        (radius + 0.5 - d).clamp(0., 1.)
    };
    let xs = edge_spans([0., width, 0., width], radius + 1., 0., width);
    let ys = edge_spans([0., height, 0., height], radius + 1., first_row, height);
    for row in ys.windows(2) {
        for col in xs.windows(2) {
            let (x, y) = (col[0], row[0]);
            let (fx, fy) = (x as f32, y as f32);
            let corner = step < 1.
                && y >= 0
                && col[1] - x == 1
                && row[1] - y == 1
                && (fx < radius + 1. || fx >= width - radius - 1.)
                && (fy < radius + 1. || fy >= height - radius - 1.);
            if corner {
                let n = (1. / step).ceil() as i32;
                for sy in 0..n {
                    for sx in 0..n {
                        let (px_x, px_y) = (fx + sx as f32 * step, fy + sy as f32 * step);
                        let alpha = fine(px_x, px_y);
                        if alpha > 0. {
                            let w = step.min(1. - sx as f32 * step);
                            let h = step.min(1. - sy as f32 * step);
                            paint([px_x, px_y, w, h], alpha);
                        }
                    }
                }
                continue;
            }
            // Retain the painted straight top fringe up to each corner tangent.
            let alpha = if y == -1 && fx >= radius && fx < width - radius {
                1.
            } else {
                coverage(x, y)
            };
            if alpha == 0. {
                continue;
            }
            paint([fx, fy, (col[1] - x) as f32, (row[1] - y) as f32], alpha);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normals_are_the_nearest_f32_of_the_eight_segment_circle() {
        let half_chord = (std::f64::consts::PI / 32.).cos();
        for (i, normal) in CORNER_NORMALS.iter().enumerate() {
            let (sin, cos) = ((i as f64 + 0.5) * std::f64::consts::PI / 16.).sin_cos();
            assert_eq!(*normal, [(cos / half_chord) as f32, (sin / half_chord) as f32], "normal {i}");
            assert_eq!(*normal, [CORNER_NORMALS[7 - i][1], CORNER_NORMALS[7 - i][0]], "normal {i} mirrors");
        }
    }

    #[test]
    fn corner_distance_touches_the_circle_at_each_chord_midpoint() {
        assert_eq!(corner_distance(-2., 3.), 3., "off the corner: the straight edge");
        let half_chord = (std::f32::consts::PI / 32.).cos();
        for i in 0..8 {
            let (sin, cos) = ((i as f32 + 0.5) * std::f32::consts::PI / 16.).sin_cos();
            let d = corner_distance(8. * cos * half_chord, 8. * sin * half_chord);
            assert!((d - 8.).abs() < 1e-5, "chord {i}: {d}");
        }
    }

    #[test]
    fn spans_cover_the_panel_once() {
        for (width, height, radius, step) in [(40., 36., 8., 0.5), (36.5, 32.25, 8., 0.5), (12., 12., 8., 1. / 3.), (44., 20., 6., 1.)] {
            let mut area = 0.;
            rounded_spans(width, height, radius, 0., step, |[_, _, w, h], _| area += w * h);
            let full = f32::ceil(width) * f32::ceil(height);
            assert!(area <= full + 1e-3 && area > full * 0.7, "{width}x{height} step {step}: {area} of {full}");
        }
    }
}
