//! Kitty graphics image plane homography.
//!
//! Projects a lifted, extra-tilted image plane back onto a terminal pane's 2D
//! sheet so retained image/text z-ordering and clipping stay intact.

use glam::{Mat3, Vec2, Vec3};

/// Compute the 3x3 column-major homography projecting a lifted and extra-tilted
/// Kitty image plane back onto its terminal pane sheet.
///
/// Returns `None` when the plane is at rest (identity) or when the geometry is
/// degenerate (zero/collinear basis, non-finite inputs, or eye on either plane).
#[allow(clippy::too_many_arguments)]
pub fn plane_projection(
    origin: Vec3,
    pixel_u: Vec3,
    pixel_v: Vec3,
    size: Vec2,
    eye: Vec3,
    tilt: Vec2,
    lift: f32,
    lean_scale: f32,
    zoom: f32,
) -> Option<Mat3> {
    if !origin.is_finite()
        || !pixel_u.is_finite()
        || !pixel_v.is_finite()
        || !size.is_finite()
        || !eye.is_finite()
        || !tilt.is_finite()
        || !lift.is_finite()
        || !lean_scale.is_finite()
        || !zoom.is_finite()
    {
        return None;
    }
    let fade = (tilt.length().to_degrees() / 6.0)
        .min(1.0)
        .max((zoom - 1.0).clamp(0.0, 1.0));
    let extra_tilt = tilt * (lean_scale - 1.0);
    if fade <= 1e-6 || (lift.abs() < 1e-6 && extra_tilt.length_squared() < 1e-12) {
        return None;
    }
    let mut normal = pixel_u.cross(pixel_v).try_normalize()?;
    let axis_u = pixel_u.try_normalize()?;
    let axis_v = pixel_v.try_normalize()?;
    if normal.dot(eye - origin) < 0.0 {
        normal = -normal;
    }
    let basis = Mat3::from_cols(pixel_u, pixel_v, normal);
    if basis.determinant().abs() < 1e-12 {
        return None;
    }
    let inverse = basis.inverse();
    let camera = inverse * (eye - origin);
    if camera.z.abs() <= 0.001 {
        return None;
    }
    let height = lift * fade * (pixel_u.length() * size.x).max(pixel_v.length() * size.y);
    let rotate = Mat3::from_axis_angle(axis_v, extra_tilt.x)
        * Mat3::from_axis_angle(axis_u, extra_tilt.y);
    let centre = origin + pixel_u * (size.x * 0.5) + pixel_v * (size.y * 0.5);
    let lifted_centre = centre + normal * height;
    if (eye - lifted_centre).dot(rotate * normal).abs() <= 0.001 {
        return None;
    }
    let a = inverse * (rotate * pixel_u);
    let b = inverse * (rotate * pixel_v);
    let c = inverse * (lifted_centre + rotate * (origin - centre) - eye);
    if c.z.abs() <= 0.001 {
        return None;
    }
    let col = |ray: Vec3| {
        Vec3::new(
            camera.x * ray.z - camera.z * ray.x,
            camera.y * ray.z - camera.z * ray.y,
            ray.z,
        ) / c.z
    };
    let result = Mat3::from_cols(col(a), col(b), col(c));
    if !result.is_finite() || result.determinant().abs() <= 1e-8 {
        return None;
    }
    Some(result)
}

/// Express a pane-local homography in the raster grid's coordinates.
///
/// `density` scales pane coordinates to raster coordinates and `scroll_y` moves
/// the grid origin down by `scroll_y` raster units relative to the pane.
pub fn raster_projection(matrix: Mat3, density: f32, scroll_y: f32) -> Mat3 {
    if !density.is_finite()
        || density <= 0.0
        || !scroll_y.is_finite()
        || (density == 1.0 && scroll_y == 0.0)
    {
        return matrix;
    }
    let to_raster =
        Mat3::from_scale_angle_translation(Vec2::splat(density), 0.0, Vec2::new(0.0, -scroll_y));
    to_raster * matrix * to_raster.inverse()
}

/// Apply a pane homography to a 2D point, matching the graphics plane shaders.
pub fn project_point(matrix: Mat3, at: Vec2) -> Vec2 {
    let r = matrix * Vec3::new(at.x, at.y, 1.0);
    Vec2::new(r.x, r.y) / r.z.max(0.001)
}

/// Project an axis-aligned rectangle `(origin, size)` through a homography and
/// return its enclosing axis-aligned bounds `(origin, size)`.
pub fn project_bounds(matrix: Mat3, origin: Vec2, size: Vec2) -> (Vec2, Vec2) {
    let end = origin + size;
    let corners = [
        project_point(matrix, origin),
        project_point(matrix, Vec2::new(end.x, origin.y)),
        project_point(matrix, end),
        project_point(matrix, Vec2::new(origin.x, end.y)),
    ];
    let mut min = corners[0];
    let mut max = corners[0];
    for corner in &corners[1..] {
        min = min.min(*corner);
        max = max.max(*corner);
    }
    (min, max - min)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Independent 3D ray-plane intersection ground truth for any sheet point.
    #[allow(clippy::too_many_arguments)]
    fn ray_plane_truth(
        origin: Vec3,
        pixel_u: Vec3,
        pixel_v: Vec3,
        size: Vec2,
        eye: Vec3,
        tilt: Vec2,
        lift: f32,
        lean_scale: f32,
        zoom: f32,
        at: Vec2,
    ) -> Vec2 {
        let fade = (tilt.length().to_degrees() / 6.0)
            .min(1.0)
            .max((zoom - 1.0).clamp(0.0, 1.0));
        let mut normal = pixel_u.cross(pixel_v).normalize();
        if normal.dot(eye - origin) < 0.0 {
            normal = -normal;
        }
        let inv = Mat3::from_cols(pixel_u, pixel_v, normal).inverse();
        let height = lift * fade * (pixel_u.length() * size.x).max(pixel_v.length() * size.y);
        let rotate = Mat3::from_axis_angle(pixel_v.normalize(), tilt.x * (lean_scale - 1.0))
            * Mat3::from_axis_angle(pixel_u.normalize(), tilt.y * (lean_scale - 1.0));
        let centre = origin + pixel_u * (size.x * 0.5) + pixel_v * (size.y * 0.5);
        let on_sheet = origin + pixel_u * at.x + pixel_v * at.y;
        let lifted = centre + rotate * (on_sheet - centre) + normal * height;
        let ray = lifted - eye;
        let t = (origin - eye).dot(normal) / ray.dot(normal);
        let hit = eye + ray * t;
        (inv * (hit - origin)).truncate()
    }

    #[test]
    fn rest_states_return_none_and_active_modes_produce_homography() {
        let origin = Vec3::new(-4.0, 2.5, 0.0);
        let pixel_u = Vec3::X * 0.01;
        let pixel_v = -Vec3::Y * 0.01;
        let size = Vec2::new(800.0, 500.0);
        let eye = Vec3::new(0.0, 0.0, 20.0);

        // No tilt and zoom <= 1 is at rest.
        assert!(plane_projection(origin, pixel_u, pixel_v, size, eye, Vec2::ZERO, 0.2, 2.0, 1.0).is_none());
        assert!(plane_projection(origin, pixel_u, pixel_v, size, eye, Vec2::ZERO, 0.2, 2.0, 0.7).is_none());
        // Sub-threshold tilt is treated as rest.
        assert!(plane_projection(origin, pixel_u, pixel_v, size, eye, Vec2::new(1e-8, 0.0), 0.2, 2.0, 1.0).is_none());
        // Zero lift with unit lean_scale moves nothing even under tilt and zoom.
        assert!(plane_projection(origin, pixel_u, pixel_v, size, eye, Vec2::new(0.12, 0.08), 0.0, 1.0, 2.0).is_none());
        // Zero lift and zero tilt moves nothing even when zoomed with lean_scale != 1.
        assert!(plane_projection(origin, pixel_u, pixel_v, size, eye, Vec2::ZERO, 0.0, 2.0, 2.0).is_none());

        // Zoom alone lifts without tilt.
        assert!(plane_projection(origin, pixel_u, pixel_v, size, eye, Vec2::ZERO, 0.08, 1.15, 2.0).is_some());
        // Extra tilt alone projects without lift.
        assert!(plane_projection(origin, pixel_u, pixel_v, size, eye, Vec2::new(0.12, -0.05), 0.0, 2.0, 1.0).is_some());
    }

    #[test]
    fn nontrivial_tilted_lifted_fixture_preserves_columns_and_matches_ray_intersection() {
        let origin = Vec3::new(-4.0, 2.5, 0.0);
        let pixel_u = Vec3::new(0.01, 0.0, 0.0);
        let pixel_v = Vec3::new(0.0, -0.01, 0.0);
        let size = Vec2::new(800.0, 500.0);
        let eye = Vec3::new(2.0, -1.5, 18.0);
        let tilt = Vec2::new(0.12, -0.08);
        let lift = 0.15;
        let lean_scale = 2.0;
        let zoom = 1.25;

        let h = plane_projection(origin, pixel_u, pixel_v, size, eye, tilt, lift, lean_scale, zoom)
            .expect("nontrivial homography");

        // Column-major orientation and unit origin denominator.
        assert!(h.x_axis.abs_diff_eq(Vec3::new(0.9814091, -0.0273985, -0.0000685), 1e-5), "x_axis: {:?}", h.x_axis);
        assert!(h.y_axis.abs_diff_eq(Vec3::new(-0.0370907, 1.0084609, -0.0000454), 1e-5), "y_axis: {:?}", h.y_axis);
        assert!(h.z_axis.abs_diff_eq(Vec3::new(-12.52217, -11.14184, 1.0), 1e-4), "z_axis: {:?}", h.z_axis);
        assert!((h.z_axis.z - 1.0).abs() < 1e-6);

        // Matches independent 3D ray-plane intersection and round-trips through inverse.
        for p in [
            Vec2::ZERO,
            Vec2::new(800.0, 0.0),
            Vec2::new(400.0, 250.0),
            Vec2::new(150.0, 380.0),
        ] {
            let projected = project_point(h, p);
            let truth = ray_plane_truth(origin, pixel_u, pixel_v, size, eye, tilt, lift, lean_scale, zoom, p);
            assert!(projected.abs_diff_eq(truth, 1e-3), "{p:?}: {projected:?} vs {truth:?}");
            let back = project_point(h.inverse(), projected);
            assert!(back.abs_diff_eq(p, 1e-2), "round-trip {p:?} -> {projected:?} -> {back:?}");
        }

        // Bounds tightly enclose all four projected corners.
        let rect_pos = Vec2::new(40.0, 60.0);
        let rect_size = Vec2::new(200.0, 120.0);
        let (b_pos, b_size) = project_bounds(h, rect_pos, rect_size);
        let b_end = b_pos + b_size;
        for corner in [
            rect_pos,
            rect_pos + Vec2::new(rect_size.x, 0.0),
            rect_pos + rect_size,
            rect_pos + Vec2::new(0.0, rect_size.y),
        ] {
            let p = project_point(h, corner);
            assert!(p.x >= b_pos.x - 1e-4 && p.x <= b_end.x + 1e-4);
            assert!(p.y >= b_pos.y - 1e-4 && p.y <= b_end.y + 1e-4);
        }
    }

    #[test]
    fn oblique_non_orthogonal_sheet_fixture_matches_ray_intersection() {
        let origin = Vec3::new(1.5, -0.5, 2.0);
        let pixel_u = Vec3::new(0.008, 0.002, -0.005);
        let pixel_v = Vec3::new(0.001, -0.009, -0.003);
        let size = Vec2::new(500.0, 300.0);
        let eye = Vec3::new(5.0, 1.0, 14.0);
        let tilt = Vec2::new(-0.09, 0.06);
        let lift = 0.12;
        let lean_scale = 1.75;
        let zoom = 1.1;

        let h = plane_projection(origin, pixel_u, pixel_v, size, eye, tilt, lift, lean_scale, zoom)
            .expect("oblique homography");

        assert!(h.x_axis.abs_diff_eq(Vec3::new(1.0565959, -0.0301778, 0.0000619), 1e-5), "x_axis: {:?}", h.x_axis);
        assert!(h.y_axis.abs_diff_eq(Vec3::new(-0.0148040, 1.0558493, 0.0000407), 1e-5), "y_axis: {:?}", h.y_axis);
        assert!(h.z_axis.abs_diff_eq(Vec3::new(22.99098, 37.67937, 1.0), 1e-3), "z_axis: {:?}", h.z_axis);

        for p in [
            Vec2::ZERO,
            Vec2::new(500.0, 300.0),
            Vec2::new(250.0, 150.0),
            Vec2::new(80.0, 220.0),
        ] {
            let projected = project_point(h, p);
            let truth = ray_plane_truth(origin, pixel_u, pixel_v, size, eye, tilt, lift, lean_scale, zoom, p);
            assert!(projected.abs_diff_eq(truth, 1e-3), "{p:?}: {projected:?} vs {truth:?}");
        }
    }

    #[test]
    fn eye_flip_lifts_toward_camera_from_either_side_and_matches_alignment_fixture() {
        let size = Vec2::new(600.0, 400.0);
        let origin = Vec3::new(-3.0, 2.0, 0.0);
        let u = Vec3::new(0.01, 0.0, 0.0);
        let v = Vec3::new(0.0, -0.01, 0.0);

        // Mirrors tests/workspace_layer_alignment.gd.
        let eye_front = Vec3::new(0.0, 0.0, 12.0);
        let zoomed = plane_projection(origin, u, v, size, eye_front, Vec2::ZERO, 0.08, 1.15, 2.0)
            .expect("zoomed lift");
        let expected_scale = 12.0 / (12.0 - 0.48);
        assert!(zoomed.x_axis.abs_diff_eq(Vec3::new(expected_scale, 0.0, 0.0), 1e-5));
        assert!(zoomed.y_axis.abs_diff_eq(Vec3::new(0.0, expected_scale, 0.0), 1e-5));
        assert!(zoomed.z_axis.abs_diff_eq(Vec3::new(-12.5, -25.0 / 3.0, 1.0), 1e-4));

        let leaning = plane_projection(origin, u, v, size, eye_front, Vec2::new(0.12, 0.08), 0.04, 1.0, 1.0)
            .expect("leaning lift");
        assert!(project_point(leaning, size * 0.5).abs_diff_eq(size * 0.5, 1e-3));
        let (_, lifted_size) = project_bounds(leaning, Vec2::new(40.0, 60.0), Vec2::new(200.0, 120.0));
        assert!(lifted_size.x > 200.0);

        // Eye on opposite (-Z) side flips normal so pure lift stays identical and expands toward eye.
        let eye_back = Vec3::new(2.0, -1.0, -12.0);
        let eye_front_off = Vec3::new(2.0, -1.0, 12.0);
        let h_front = plane_projection(origin, u, v, size, eye_front_off, Vec2::ZERO, 0.08, 1.0, 2.0).unwrap();
        let h_back = plane_projection(origin, u, v, size, eye_back, Vec2::ZERO, 0.08, 1.0, 2.0).unwrap();
        assert!(h_front.x_axis.abs_diff_eq(h_back.x_axis, 1e-5));
        assert!(h_front.y_axis.abs_diff_eq(h_back.y_axis, 1e-5));
        assert!(h_front.z_axis.abs_diff_eq(h_back.z_axis, 1e-4));
        // Eye to the right shifts lifted centre left from either side.
        assert!(project_point(h_back, size * 0.5).x < size.x * 0.5 - 1.0);
    }

    #[test]
    fn raster_projection_preserves_scale_and_scroll() {
        let plane = Mat3::from_cols(
            Vec3::new(1.0, 0.1, 0.002),
            Vec3::new(0.0, 0.9, 0.003),
            Vec3::new(9.0, 7.0, 1.0),
        );
        assert_eq!(raster_projection(plane, 1.0, 0.0), plane);
        assert_eq!(raster_projection(plane, 0.0, 4.0), plane);
        assert_eq!(raster_projection(plane, -1.0, 4.0), plane);
        assert_eq!(raster_projection(plane, f32::NAN, 4.0), plane);
        assert_eq!(raster_projection(plane, 2.0, f32::INFINITY), plane);

        for density in [0.5, 1.0, 2.0] {
            for scroll_y in [-12.0, 0.0, 8.0] {
                let to_raster = |p: Vec2| p * density - Vec2::new(0.0, scroll_y);
                let p = Vec2::new(30.0, 24.0);
                let result = project_point(raster_projection(plane, density, scroll_y), to_raster(p));
                assert!(result.abs_diff_eq(to_raster(project_point(plane, p)), 1e-4));
            }
        }
    }

    #[test]
    fn degenerate_and_non_finite_inputs_return_none() {
        let origin = Vec3::new(-4.0, 2.5, 0.0);
        let u = Vec3::X * 0.01;
        let v = -Vec3::Y * 0.01;
        let size = Vec2::new(800.0, 500.0);
        let eye = Vec3::new(2.0, -1.5, 18.0);
        let tilt = Vec2::new(0.12, -0.08);

        // Zero or collinear sheet axes.
        assert!(plane_projection(origin, Vec3::ZERO, v, size, eye, tilt, 0.15, 2.0, 1.2).is_none());
        assert!(plane_projection(origin, u, Vec3::ZERO, size, eye, tilt, 0.15, 2.0, 1.2).is_none());
        assert!(plane_projection(origin, u, u * 2.0, size, eye, tilt, 0.15, 2.0, 1.2).is_none());
        // Near-singular basis determinant.
        assert!(plane_projection(origin, Vec3::X * 1e-7, -Vec3::Y * 1e-7, size, eye, tilt, 0.15, 2.0, 1.2).is_none());
        // Eye lying on the sheet plane.
        assert!(plane_projection(origin, u, v, size, Vec3::new(1.0, 1.0, 0.0), tilt, 0.15, 2.0, 1.2).is_none());
        // Eye lying on the unrotated lifted plane (c.z == 0): height = 0.2 * 1.0 * 8.0 = 1.6.
        assert!(plane_projection(origin, u, v, size, Vec3::new(0.0, 0.0, 1.6), Vec2::ZERO, 0.2, 1.0, 2.0).is_none());
        // Eye lying on a tilted lifted plane where c.z != 0.
        let rotate = Mat3::from_axis_angle(v.normalize(), tilt.x) * Mat3::from_axis_angle(u.normalize(), tilt.y);
        let eye_on_tilted = (rotate * u) * 2000.0 + Vec3::Z * (0.15 * 8.0);
        assert!(plane_projection(origin, u, v, size, eye_on_tilted, tilt, 0.15, 2.0, 1.25).is_none());
        // Non-finite inputs.
        assert!(plane_projection(Vec3::NAN, u, v, size, eye, tilt, 0.15, 2.0, 1.2).is_none());
        assert!(plane_projection(origin, u, v, size, eye, tilt, f32::INFINITY, 2.0, 1.2).is_none());
        assert!(plane_projection(origin, u, v, size, eye, tilt, 0.15, 2.0, f32::NAN).is_none());

        // Denominator clamp keeps project_point finite when homogeneous w <= 0.
        let flipped_w = Mat3::from_cols(Vec3::X, Vec3::Y, Vec3::new(10.0, 20.0, -5.0));
        let clamped = project_point(flipped_w, Vec2::new(1.0, 2.0));
        assert!(clamped.is_finite());
        assert!(clamped.abs_diff_eq(Vec2::new(11.0, 22.0) / 0.001, 1e-2));
    }
}
