//! Sheet geometry for drawing and hit testing. Window fractions start at the top left.
use crate::{Pose, camera_motion::Frame, typing_camera::frame_sheet};
use glam::{Mat3, Vec2, Vec3};

/// The flat wall is ten units high. Keep the eye two long sides away.
pub fn wall_extent(size: Vec2) -> (Vec2, f32) {
    let extent = Vec2::new(10. * size.x / size.y.max(1.), 10.);
    (extent, 2. * extent.max_element())
}

/// World-space sheet with its origin at the top left and axes spanning the full surface.
#[derive(Clone, Copy)]
pub struct Sheet {
    pub origin: Vec3,
    pub u: Vec3,
    pub v: Vec3,
}

impl Sheet {
    pub fn flat(size: Vec2) -> Self {
        let (extent, _) = wall_extent(size);
        let u = Vec3::X * extent.x;
        let v = -Vec3::Y * extent.y;
        Self {
            origin: -0.5 * (u + v),
            u,
            v,
        }
    }

    /// Shift the eye for parallax and recenter the frustum to keep the page anchored.
    /// The rendered viewport can include chrome outside the sheet.
    pub fn camera(self, eye: Vec3, forward: Vec3, aspect: f32, shift: Vec2) -> Option<Frame> {
        let mut face = self.u.cross(self.v).try_normalize()?;
        if face.dot(forward) < 0. {
            face = -face;
        }
        let up = -self.v.normalize();
        let right = face.cross(up).normalize();
        let depth = (self.origin - eye).dot(face);
        if depth <= 0.0001 || aspect <= 0. {
            return None;
        }
        let width = self.u.length() / depth;
        let height = width / aspect;
        let eye = eye + (right * width * shift.x + up * height * shift.y) * depth * 0.5;
        let top = (self.origin - eye).dot(up) / depth;
        Some(Frame {
            transform: Pose::from_translation(eye).looking_to(face, up),
            rect: [
                (self.origin - eye).dot(right) / depth,
                top - self.v.length() / depth * 0.5 - height * 0.5,
                width,
                height,
            ],
        })
    }

    /// Return unclipped sheet coordinates so callers can continue drags past the edge.
    pub fn intersect(self, eye: Vec3, ray: Vec3) -> Option<Vec2> {
        let normal = self.u.cross(self.v).try_normalize()?;
        let denom = ray.dot(normal);
        if denom.abs() < 0.00001 {
            return None;
        }
        let hit = eye + ray * ((self.origin - eye).dot(normal) / denom) - self.origin;
        Some((Mat3::from_cols(self.u, self.v, normal).inverse() * hit).truncate())
    }
}

/// Resting camera frame for the flat wall with optional dock-slide parallax shift.
pub fn flat_base_frame(size: Vec2, dock_shift: Vec2) -> Frame {
    let size = size.max(Vec2::ONE);
    let sheet = Sheet::flat(size);
    let (_, distance) = wall_extent(size);
    sheet
        .camera(Vec3::Z * distance, -Vec3::Z, size.x / size.y, dock_shift)
        .expect("a positive flat viewport faces its camera")
}

pub fn lean_frame_shifted(size: Vec2, tilt: Vec2, dock_shift: Vec2) -> Frame {
    let size = size.max(Vec2::ONE);
    let sheet = Sheet::flat(size);
    let base = flat_base_frame(size, dock_shift);
    frame_sheet(base, 1., Vec2::ZERO, tilt, Vec3::ZERO, sheet.u, sheet.v)
}

pub fn wall_point(size: Vec2, canvas: Vec2) -> Vec3 {
    let (extent, _) = wall_extent(size);
    let uv = canvas / size.max(Vec2::ONE);
    Vec3::new((uv.x - 0.5) * extent.x, (0.5 - uv.y) * extent.y, 0.)
}

/// Project camera-space (right, up, forward) distances into the rendered frustum.
pub fn window_fraction([left, bottom, w, h]: [f32; 4], point: Vec3, near: f32) -> Option<Vec2> {
    if point.z <= near {
        return None;
    }
    Some(Vec2::new(
        (point.x / point.z - left) / w.max(1e-6),
        1. - (point.y / point.z - bottom) / h.max(1e-6),
    ))
}

/// Camera-space ray at unit forward depth.
pub fn ray_offset([left, bottom, w, h]: [f32; 4], fraction: Vec2) -> Vec2 {
    Vec2::new(left + fraction.x * w, bottom + (1. - fraction.y) * h)
}

/// All bend operations use pane-local pixels from the top left and radians.
pub fn saddle_coefficient(size: Vec2, curvature: f32) -> f32 {
    curvature.tan() * 2.5 / size.max_element().powi(2).max(0.001)
}

pub fn saddle_fit(size: Vec2, curvature: f32) -> f32 {
    let corner = saddle_coefficient(size, curvature) * size.x * size.y * 0.25;
    1. / (1. - corner.abs()).max(0.05)
}

/// Bend in the navigated viewport, then return to the sheet coordinates
/// used for camera containment.
pub fn navigated_saddle_project(
    point: Vec2,
    size: Vec2,
    curvature: f32,
    scale: f32,
    offset: Vec2,
) -> Vec2 {
    if curvature.abs() < 1e-6 {
        return point;
    }
    let scale = scale.max(0.01);
    (saddle_project(point * scale + offset, size, curvature) - offset) / scale
}

pub fn saddle_project(p: Vec2, size: Vec2, curvature: f32) -> Vec2 {
    if curvature == 0. {
        return p;
    }
    let q = p - size * 0.5;
    // The depth field uses Y up, whereas pixels run down the page.
    let divisor =
        (1. - saddle_coefficient(size, curvature) * q.x * q.y) * saddle_fit(size, curvature);
    size * 0.5 + q / divisor.max(0.001)
}

/// At the silhouette the two roots meet. Continue at that limit for off-sheet drags.
pub fn saddle_unproject_clamped(p: Vec2, size: Vec2, curvature: f32) -> Vec2 {
    saddle_inverse(p, size, curvature).0
}

/// Pointer hit tests reject rays outside the curved silhouette.
pub fn saddle_unproject(p: Vec2, size: Vec2, curvature: f32) -> Option<Vec2> {
    let (point, valid) = saddle_inverse(p, size, curvature);
    valid.then_some(point)
}

fn saddle_inverse(p: Vec2, size: Vec2, curvature: f32) -> (Vec2, bool) {
    if curvature == 0. {
        return (p, true);
    }
    let q = (p - size * 0.5) * saddle_fit(size, curvature);
    let disc = 1. + 4. * saddle_coefficient(size, curvature) * q.x * q.y;
    let t = 2. / (1. + disc.max(0.).sqrt());
    (size * 0.5 + q * t, disc >= 0.)
}

/// Symmetric normalized edge margin (`margin / size`), clamped to `[0, 0.5]`.
///
/// Mirrors `terminal_sheet_common.gdshaderinc` (`margin = vec2(edge_margin) / tex_size`).
/// `size` and `margin` may be in either logical pixels or framebuffer pixels as
/// long as both use the same unit.
pub fn edge_margin_uv(size: Vec2, margin: f32) -> Vec2 {
    if !margin.is_finite() || margin <= 0. {
        return Vec2::ZERO;
    }
    let size = size.max(Vec2::ONE);
    (Vec2::splat(margin) / size).min(Vec2::splat(0.5))
}

/// Forward inset mapping from content UV (`[0, 1]^2`) to wall UV inside the
/// symmetric `edge_margin` frame. Returns `None` when the margin collapses the page.
pub fn sheet_inset_project(uv: Vec2, size: Vec2, margin: f32) -> Option<Vec2> {
    let m = edge_margin_uv(size, margin);
    let span = Vec2::ONE - m * 2.;
    if span.x <= 1e-4 || span.y <= 1e-4 {
        return None;
    }
    Some(m + uv * span)
}

/// Continuous inverse inset mapping from wall UV back to content UV, extending
/// past `[0, 1]^2` into the outer margin strip so drags, pan deltas, and zoom
/// anchors never snap across the page edge. Returns `None` only when the margin
/// collapses the page.
pub fn sheet_inset_unproject_unclamped(wall_uv: Vec2, size: Vec2, margin: f32) -> Option<Vec2> {
    let m = edge_margin_uv(size, margin);
    let span = Vec2::ONE - m * 2.;
    if span.x <= 1e-4 || span.y <= 1e-4 {
        return None;
    }
    Some((wall_uv - m) / span)
}

/// Inverse inset mapping from wall UV (`[0, 1]^2`) back to content UV (`[0, 1]^2`).
/// Returns `None` when the margin collapses the page or `wall_uv` lies inside the
/// transparent outer margin strip.
pub fn sheet_inset_unproject(wall_uv: Vec2, size: Vec2, margin: f32) -> Option<Vec2> {
    let page = sheet_inset_unproject_unclamped(wall_uv, size, margin)?;
    ((0. ..=1.).contains(&page.x) && (0. ..=1.).contains(&page.y)).then_some(page)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tilted_wall_round_trips_with_dock_shift() {
        for size in [Vec2::new(1600., 900.), Vec2::new(650., 1100.)] {
            let wall = Sheet::flat(size);
            let frame = lean_frame_shifted(size, Vec2::new(0.08, -0.04), Vec2::new(0.18, -0.21));
            let eye = frame.transform.translation;
            let q = frame.transform.rotation;
            for uv in [Vec2::ZERO, Vec2::new(0.23, 0.85), Vec2::ONE] {
                let local = q.inverse() * (wall_point(size, size * uv) - eye);
                let screen =
                    window_fraction(frame.rect, local * Vec3::new(1., 1., -1.), 0.05).unwrap();
                let ray = q * ray_offset(frame.rect, screen).extend(-1.);
                assert!(wall.intersect(eye, ray).unwrap().abs_diff_eq(uv, 1e-5));
            }
        }
    }

    #[test]
    fn authored_sheet_keeps_its_center_with_viewport_chrome() {
        let sheet = Sheet {
            origin: Vec3::new(3., 4., 2.),
            u: -Vec3::Z * 4.,
            v: -Vec3::Y * 2.,
        };
        let camera = sheet
            .camera(Vec3::new(8., 3., 0.), -Vec3::X, 1.6, Vec2::new(0.5, 0.))
            .unwrap();
        let eye = camera.transform.translation;
        let ray = camera.transform.rotation * ray_offset(camera.rect, Vec2::splat(0.5)).extend(-1.);
        assert!(
            sheet
                .intersect(eye, ray)
                .unwrap()
                .abs_diff_eq(Vec2::splat(0.5), 1e-5)
        );
        assert!(sheet.intersect(eye, Vec3::Y).is_none());
        assert!(window_fraction(camera.rect, Vec3::ZERO, 0.05).is_none());
    }

    #[test]
    fn panned_saddle_containment_matches_pointer_hits_on_a_remote_pane() {
        let size = Vec2::new(1280., 720.);
        let center = Vec2::new(5500., 4250.);
        for scale in [0.25, 1., 2.] {
            let offset = 0.5 * size - center * scale;
            for bend in [-1.5_f32.to_radians(), 1.5_f32.to_radians()] {
                for delta in [Vec2::ZERO, Vec2::new(-500., -250.), Vec2::new(500., 250.)] {
                    let point = center + delta;
                    let projected = navigated_saddle_project(point, size, bend, scale, offset);
                    let hit = saddle_unproject(projected * scale + offset, size, bend).unwrap();
                    assert!(((hit - offset) / scale).distance(point) < 0.005);
                    if delta == Vec2::ZERO {
                        assert_eq!(projected, center);
                    }
                }
            }
        }
    }

    #[test]
    fn hit_tests_reject_unreachable_points_while_drags_clamp() {
        let size = Vec2::splat(100.);
        let p = Vec2::new(200., -100.);
        assert!(saddle_unproject(p, size, 0.5).is_none());
        assert!(saddle_unproject_clamped(p, size, 0.5).is_finite());
        for bend in [-0.5, 0., 0.5] {
            let point = Vec2::new(10., 80.);
            let shown = saddle_project(point, size, bend);
            assert!(
                saddle_unproject(shown, size, bend)
                    .unwrap()
                    .abs_diff_eq(point, 1e-4)
            );
        }
    }

    #[test]
    fn edge_margin_inset_round_trips_and_rejects_outer_border() {
        let size = Vec2::new(1600., 900.);
        // Zero / non-positive / non-finite margins are identity.
        for margin in [0., -10., f32::NAN, f32::INFINITY] {
            assert_eq!(edge_margin_uv(size, margin), Vec2::ZERO);
            let uv = Vec2::new(0.25, 0.75);
            assert_eq!(sheet_inset_project(uv, size, margin), Some(uv));
            assert_eq!(sheet_inset_unproject(uv, size, margin), Some(uv));
        }

        let margin = 40.;
        let m = edge_margin_uv(size, margin);
        assert!(m.abs_diff_eq(Vec2::new(40. / 1600., 40. / 900.), 1e-6));

        // Center is a fixed point; corners map to `[m, 1 - m]`.
        assert!(
            sheet_inset_project(Vec2::splat(0.5), size, margin)
                .unwrap()
                .abs_diff_eq(Vec2::splat(0.5), 1e-6)
        );
        assert!(
            sheet_inset_project(Vec2::ZERO, size, margin)
                .unwrap()
                .abs_diff_eq(m, 1e-6)
        );
        assert!(
            sheet_inset_project(Vec2::ONE, size, margin)
                .unwrap()
                .abs_diff_eq(Vec2::ONE - m, 1e-6)
        );

        // Points inside the transparent outer border are rejected by strict unproject
        // and continuously extrapolated by unclamped unproject without snapping.
        for outer in [
            Vec2::new(0.01, 0.5),
            Vec2::new(0.99, 0.5),
            Vec2::new(0.5, 0.02),
            Vec2::new(0.5, 0.98),
        ] {
            assert!(sheet_inset_unproject(outer, size, margin).is_none(), "{outer:?}");
            let extrap = sheet_inset_unproject_unclamped(outer, size, margin).unwrap();
            assert!(
                extrap.x < 0. || extrap.x > 1. || extrap.y < 0. || extrap.y > 1.,
                "{outer:?} -> {extrap:?}"
            );
            assert!(
                sheet_inset_project(extrap, size, margin)
                    .unwrap()
                    .abs_diff_eq(outer, 1e-6),
                "{outer:?} -> {extrap:?}"
            );
        }

        // Unclamped unproject matches strict inside the page and fails on collapsed margin.
        let inside = Vec2::new(0.25, 0.7);
        assert_eq!(
            sheet_inset_unproject_unclamped(inside, size, margin),
            sheet_inset_unproject(inside, size, margin)
        );
        assert!(sheet_inset_unproject_unclamped(Vec2::splat(0.5), size, 450.).is_none());

        // Combined tilted wall + dock shift + saddle + edge_margin round-trip.
        let wall = Sheet::flat(size);
        let frame = lean_frame_shifted(size, Vec2::new(0.08, -0.05), Vec2::new(0.12, -0.09));
        let eye = frame.transform.translation;
        let q = frame.transform.rotation;
        let bend = 0.25;
        for uv in [Vec2::new(0.05, 0.1), Vec2::new(0.5, 0.5), Vec2::new(0.92, 0.87)] {
            let curved = saddle_project(uv * size, size, bend) / size;
            let wall_uv = sheet_inset_project(curved, size, margin).unwrap();
            let local = q.inverse() * (wall_point(size, wall_uv * size) - eye);
            let screen =
                window_fraction(frame.rect, local * Vec3::new(1., 1., -1.), 0.05).unwrap();
            let ray = q * ray_offset(frame.rect, screen).extend(-1.);
            let hit = wall.intersect(eye, ray).unwrap();
            let page = sheet_inset_unproject(hit, size, margin).unwrap();
            let back = saddle_unproject(page * size, size, bend).unwrap() / size;
            assert!(back.abs_diff_eq(uv, 1e-4), "{uv:?} -> {back:?}");
        }

        // Collapsed margin (half of shorter edge or larger) has no valid page.
        assert!(sheet_inset_project(Vec2::splat(0.5), size, 450.).is_none());
        assert!(sheet_inset_unproject(Vec2::splat(0.5), size, 450.).is_none());
        assert!(sheet_inset_project(Vec2::splat(0.5), size, 600.).is_none());
    }
}
