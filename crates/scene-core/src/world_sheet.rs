//! A session's sheet held in world space while the camera flies past it.
//!
//! Godot's 3D worlds keep each session's `TerminalSurface3D` at its authored
//! place and fly the camera between them (`SpatialTerminalWorld`). A frontend
//! that draws the sheet as a screen layer reproduces that here:
//! - [`Wall::resting`]: the wall a camera at rest sees filling its view.
//! - [`sheet_to_screen`]: the true projective map (homography) from the
//!   sheet's `uv` (0..1, `v` down) to window pixels through the current camera.
//! - [`screen_to_sheet`] and [`sheet_at`]: the per-pixel inverse a renderer
//!   samples with; pixels whose ray meets the wall behind the near plane draw
//!   nothing, so a corner crossing the eye cuts the sheet instead of hiding it.
//! - [`visible_outline`]: the wall clipped to the view frustum, in pixels.
//! - [`canvas_sheet_to_screen`]: the same map for a flat canvas camera.
//! - [`window_warp`] and [`window_outline`]: the same in window pixels, for a
//!   world drawn into an area of the window rather than all of it.
//! - [`Rebind`]: moves points a frontend built in a screen-fixed reference
//!   camera (session flight pieces) into the camera now, through the wall.
//!
//! Cameras use [`Frame`]: local -Z forward, +Y up, and `rect` the tangent
//! frustum at unit depth. Its width spans the viewport; its height follows the
//! viewport aspect about the rect's centre, as the 3D world draws it. An area
//! is `[x, y, w, h]` in window pixels: where the world's image is drawn.
use crate::camera_motion::Frame;
use glam::{Mat3, Vec3};

/// A flat rectangle in world space: its centre and half-extent vectors.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wall {
    pub centre: Vec3,
    /// Centre to the right edge.
    pub right: Vec3,
    /// Centre to the top edge.
    pub up: Vec3,
}

impl Wall {
    /// The wall `rest` sees filling its viewport (`aspect` = width / height)
    /// at `distance` in front of the eye.
    pub fn resting(rest: Frame, distance: f32, aspect: f32) -> Self {
        let rotation = rest.transform.rotation;
        let [right, up, forward] = [rotation * Vec3::X, rotation * Vec3::Y, rotation * Vec3::NEG_Z];
        let [left, bottom, width, height] = rest.rect;
        let half_x = width * 0.5;
        let half_y = width * 0.5 / aspect.max(1e-6);
        let centre_x = left + half_x;
        let centre_y = bottom + height * 0.5;
        Self {
            centre: rest.transform.translation + distance * (forward + right * centre_x + up * centre_y),
            right: right * (distance * half_x),
            up: up * (distance * half_y),
        }
    }

    /// Top-left, top-right, bottom-right, bottom-left.
    pub fn corners(&self) -> [Vec3; 4] {
        let (c, r, u) = (self.centre, self.right, self.up);
        [c - r + u, c + r + u, c + r - u, c - r - u]
    }

    /// The point at sheet `uv` (0..1 from the top-left, `v` down).
    pub fn point(&self, [u, v]: [f32; 2]) -> Vec3 {
        self.centre + self.right * (2. * u - 1.) + self.up * (1. - 2. * v)
    }
}

/// Tangent coordinates at unit depth -> window pixels, for `viewport` [w, h].
fn tangent_to_pixels(camera: Frame, [w, h]: [f32; 2]) -> Mat3 {
    let [left, bottom, width, height] = camera.rect;
    let k = w / width.max(1e-6);
    let centre_y = bottom + height * 0.5;
    // Columns: x' = k x - k left;  y' = -k y + h/2 + k centre_y;  w' = z.
    Mat3::from_cols(
        Vec3::new(k, 0., 0.),
        Vec3::new(0., -k, 0.),
        Vec3::new(-k * left, h * 0.5 + k * centre_y, 1.),
    )
}

/// World point -> camera space with depth positive in front: (x, y, depth).
fn view_space(camera: Frame, point: Vec3) -> Vec3 {
    let local = camera.transform.rotation.inverse() * (point - camera.transform.translation);
    Vec3::new(local.x, local.y, -local.z)
}

/// The homography taking sheet `[u, v, 1]` to homogeneous window pixels
/// through `camera`. The third component of the result is the point's depth.
/// None when the eye lies in the wall's plane (it shows edge-on).
pub fn sheet_to_screen(wall: Wall, camera: Frame, viewport: [f32; 2]) -> Option<Mat3> {
    let rotation = camera.transform.rotation.inverse();
    let flip = |v: Vec3| Vec3::new(v.x, v.y, -v.z);
    let [top_left, ..] = wall.corners();
    let along_u = flip(rotation * (2. * wall.right));
    let along_v = flip(rotation * (-2. * wall.up));
    let origin = view_space(camera, top_left);
    let sheet = Mat3::from_cols(along_u, along_v, origin);
    // In view space, relative to the columns' lengths: the eye's distance
    // from the plane over its distance from the wall's corner, about. Pixel
    // space would scale the test with the viewport's resolution.
    let volume = sheet.x_axis.length() * sheet.y_axis.length() * sheet.z_axis.length();
    let map = tangent_to_pixels(camera, viewport) * sheet;
    (volume.is_finite() && sheet.determinant().abs() > 1e-5 * volume && map.is_finite()).then_some(map)
}

/// The inverse of [`sheet_to_screen`]: window `[x, y, 1]` to `[u, v, 1] / depth`.
pub fn screen_to_sheet(wall: Wall, camera: Frame, viewport: [f32; 2]) -> Option<Mat3> {
    sheet_to_screen(wall, camera, viewport).map(|map| map.inverse())
}

/// Window pixels of sheet `uv`, or None when that point is nearer than `near`.
pub fn sheet_point(map: Mat3, uv: [f32; 2], near: f32) -> Option<[f32; 2]> {
    let p = map * Vec3::new(uv[0], uv[1], 1.);
    (p.z >= near).then(|| [p.x / p.z, p.y / p.z])
}

/// The sheet `uv` a window pixel shows, given [`screen_to_sheet`]'s `inverse`:
/// None when its ray meets the wall behind `near` or outside the sheet.
pub fn sheet_at(inverse: Mat3, [x, y]: [f32; 2], near: f32) -> Option<[f32; 2]> {
    let q = inverse * Vec3::new(x, y, 1.);
    // q.z = 1 / depth: behind the eye is negative, nearer than `near` larger.
    if !(q.z > 0. && q.z * near <= 1.) {
        return None;
    }
    let uv = [q.x / q.z, q.y / q.z];
    uv.iter().all(|c| (0. ..=1.).contains(c)).then_some(uv)
}

/// The wall clipped to `camera`'s frustum (near plane and the viewport's four
/// sides), in window pixels, in order. Empty when nothing is in view.
pub fn visible_outline(wall: Wall, camera: Frame, viewport: [f32; 2], near: f32) -> Vec<[f32; 2]> {
    let [left, bottom, width, height] = camera.rect;
    let half_y = width * 0.5 * viewport[1] / viewport[0].max(1e-6);
    let centre_y = bottom + height * 0.5;
    let (right, top, low) = (left + width, centre_y + half_y, centre_y - half_y);
    // Each plane keeps the points where its value is non-negative.
    let planes: [&dyn Fn(Vec3) -> f32; 5] = [
        &|p: Vec3| p.z - near,
        &|p: Vec3| p.x - left * p.z,
        &|p: Vec3| right * p.z - p.x,
        &|p: Vec3| p.y - low * p.z,
        &|p: Vec3| top * p.z - p.y,
    ];
    let mut polygon: Vec<Vec3> = wall.corners().iter().map(|&p| view_space(camera, p)).collect();
    for plane in planes {
        let mut kept = Vec::with_capacity(polygon.len() + 1);
        for (i, &a) in polygon.iter().enumerate() {
            let b = polygon[(i + 1) % polygon.len()];
            let (da, db) = (plane(a), plane(b));
            if da >= 0. {
                kept.push(a);
            }
            if (da >= 0.) != (db >= 0.) {
                kept.push(a + (b - a) * (da / (da - db)));
            }
        }
        polygon = kept;
        if polygon.is_empty() {
            return Vec::new();
        }
    }
    let pixels = tangent_to_pixels(camera, viewport);
    polygon
        .into_iter()
        .map(|p| {
            let q = pixels * p;
            [q.x / q.z, q.y / q.z]
        })
        .collect()
}

/// `(x, y, z) -> (x + dx·z, y + dy·z, z)`: a window offset of homogeneous pixels.
fn shift([dx, dy]: [f32; 2]) -> Mat3 {
    Mat3::from_cols(Vec3::X, Vec3::Y, Vec3::new(dx, dy, 1.))
}

/// The wall's window pixels as they were captured, with the wall filling the
/// world's `captured` area, to homogeneous window pixels through `camera`
/// drawn into `area` now. The third component is depth, as
/// [`sheet_to_screen`]. Pixels outside the captured area extend the wall's
/// plane. None when the wall shows edge-on.
pub fn window_warp(wall: Wall, camera: Frame, captured: [f32; 4], area: [f32; 4]) -> Option<Mat3> {
    let map = sheet_to_screen(wall, camera, [area[2], area[3]])?;
    let to_uv = Mat3::from_diagonal(Vec3::new(1. / captured[2].max(1e-6), 1. / captured[3].max(1e-6), 1.))
        * shift([-captured[0], -captured[1]]);
    Some(shift([area[0], area[1]]) * map * to_uv)
}

/// [`visible_outline`] for a world drawn into `area`, in window pixels.
pub fn window_outline(wall: Wall, camera: Frame, area: [f32; 4], near: f32) -> Vec<[f32; 2]> {
    let mut outline = visible_outline(wall, camera, [area[2], area[3]], near);
    for p in &mut outline {
        *p = [p[0] + area[0], p[1] + area[1]];
    }
    outline
}

/// A flat canvas sheet captured under projection `captured` `(scale, x, y)`
/// and seen now under `current` (both of the same area): sheet `uv` of the
/// captured `viewport` -> window pixels now. Affine; depth 1.
pub fn canvas_sheet_to_screen(captured: (f32, f32, f32), current: (f32, f32, f32), [w, h]: [f32; 2]) -> Mat3 {
    let ratio = current.0 / captured.0.max(1e-6);
    // x' = current.x + (u w - captured.x) ratio
    Mat3::from_cols(
        Vec3::new(w * ratio, 0., 0.),
        Vec3::new(0., h * ratio, 0.),
        Vec3::new(current.1 - captured.1 * ratio, current.2 - captured.2 * ratio, 1.),
    )
}

/// The window rectangle `[x, y, w, h]` a sheet region `[u, v, du, dv]` covers
/// through `map`: the bounds of its projected corners. None when a corner is
/// nearer than `near`. For axis-aligned frontend images only; it drops the
/// region's keystone.
pub fn project_rect(map: Mat3, [u, v, du, dv]: [f32; 4], near: f32) -> Option<[f32; 4]> {
    let corners = [[u, v], [u + du, v], [u + du, v + dv], [u, v + dv]].map(|uv| sheet_point(map, uv, near));
    let mut bounds = [f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY];
    for [x, y] in corners.into_iter().collect::<Option<Vec<_>>>()? {
        bounds = [bounds[0].min(x), bounds[1].min(y), bounds[2].max(x), bounds[3].max(y)];
    }
    Some([bounds[0], bounds[1], bounds[2] - bounds[0], bounds[3] - bounds[1]])
}

/// A screen-fixed pinhole camera a frontend builds flight pieces in: -Z
/// forward, +Y up, centred on the window `viewport`, `focal` window pixels
/// per unit tangent, its sheet at `distance` filling the window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PieceCamera {
    pub focal: f32,
    pub distance: f32,
    pub viewport: [f32; 2],
}

impl PieceCamera {
    /// Piece coordinates -> `camera`'s local coordinates (world units, -Z
    /// forward) with the piece sheet scaled by `sigma` onto the wall, so each
    /// piece shows at the same window pixel through `camera` drawn into
    /// `area` as through this camera. A world area off the window centre
    /// shears depth into the side axes. None for a degenerate lens.
    fn into_camera(self, camera: Frame, [x, y, w, h]: [f32; 4], sigma: f32) -> Option<Mat3> {
        let [left, bottom, width, height] = camera.rect;
        let k = w / width;
        if !(k.is_finite() && k > 0. && h > 0. && self.focal > 0.) {
            return None;
        }
        // The tangent the window centre shows, and tangents per piece unit.
        let side = (self.viewport[0] * 0.5 - x) / k + left;
        let rise = bottom + height * 0.5 + (y + h * 0.5 - self.viewport[1] * 0.5) / k;
        let lens = self.focal / k;
        // local = σ (lens·px - side·pz, lens·py - rise·pz, pz)
        Some(Mat3::from_cols(
            Vec3::new(sigma * lens, 0., 0.),
            Vec3::new(0., sigma * lens, 0.),
            Vec3::new(-sigma * side, -sigma * rise, sigma),
        ))
    }
}

/// Map the resting sheet into the moving eye before applying scatter.
/// Project the displaced points through the current lens afterwards.
#[derive(Clone, Copy, Debug)]
pub struct FlightView {
    sheet_to_eye: Rebind,
    eye_to_pass: Mat3,
}

impl FlightView {
    pub fn new(
        pieces: PieceCamera,
        reference: Frame,
        reference_area: [f32; 4],
        current: Frame,
        current_area: [f32; 4],
        distance: f32,
    ) -> Option<Self> {
        let finite = |f: &Frame| f.rect.iter().all(|v| v.is_finite()) && f.transform.translation.is_finite() && f.transform.rotation.is_finite();
        let areas = reference_area.iter().chain(&current_area).all(|v| v.is_finite());
        if !(finite(&reference) && finite(&current) && areas && distance.is_finite() && distance > 0. && pieces.distance.is_finite()
            && pieces.distance > 0. && pieces.focal.is_finite() && pieces.viewport.iter().all(|v| v.is_finite() && *v > 0.)) {
            return None;
        }
        // Piece units -> world units at the sheet; each lens maps tangents.
        let sigma = distance / pieces.distance;
        let to_world = pieces.into_camera(reference, reference_area, sigma)?;
        let eye_to_pass = pieces.into_camera(current, current_area, 1.)?.inverse();
        let back = Mat3::from_quat(current.transform.rotation.inverse());
        let turn = back * Mat3::from_quat(reference.transform.rotation);
        let sheet_to_eye = Rebind {
            linear: turn * to_world,
            translation: back * (reference.transform.translation - current.transform.translation),
        };
        (sheet_to_eye.linear.is_finite() && sheet_to_eye.translation.is_finite() && eye_to_pass.is_finite())
            .then_some(Self { sheet_to_eye, eye_to_pass })
    }

    pub fn eye(&self, point: [f32; 3]) -> [f32; 3] {
        self.sheet_to_eye.point(point)
    }

    pub fn project(&self, point: [f32; 3]) -> [f32; 3] {
        (self.eye_to_pass * Vec3::from(point)).to_array()
    }
}

/// Points in a [`PieceCamera`] placed at the `reference` world camera, seen
/// now from `current`: `point' = linear · point + translation`, again in
/// piece-camera units, so the frontend's own projection and near clip apply.
/// The reference sheet is the [`Wall::resting`] wall `distance` in front of
/// `reference`. Not rigid: the two cameras' lenses may differ.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rebind {
    pub linear: Mat3,
    pub translation: Vec3,
}

impl Rebind {
    /// `reference_area` / `current_area`: where the world drew each camera's
    /// image in the window (`[0, 0, viewport]` for a full-window world).
    pub fn new(
        pieces: PieceCamera,
        reference: Frame,
        reference_area: [f32; 4],
        current: Frame,
        current_area: [f32; 4],
        distance: f32,
    ) -> Option<Self> {
        let view = FlightView::new(pieces, reference, reference_area, current, current_area, distance)?;
        let to_piece_units = view.eye_to_pass * (pieces.distance / distance);
        Some(Self {
            linear: to_piece_units * view.sheet_to_eye.linear,
            translation: to_piece_units * view.sheet_to_eye.translation,
        })
    }

    pub fn point(&self, p: [f32; 3]) -> [f32; 3] {
        (self.linear * Vec3::from(p) + self.translation).to_array()
    }

    pub fn vector(&self, v: [f32; 3]) -> [f32; 3] {
        (self.linear * Vec3::from(v)).to_array()
    }

    /// The same map with depth in world units (piece units × `distance /
    /// pieces.distance`, the `distance` given to [`Rebind::new`]). A piece
    /// pass clipping at `near` then cuts where the wall's warp
    /// ([`sheet_at`]) and the 3D world cut. Uniform about the eye: every
    /// pixel stays where it was, and depth order holds.
    pub fn in_world_units(self, pieces: PieceCamera, distance: f32) -> Self {
        let sigma = distance / pieces.distance;
        Self { linear: self.linear * sigma, translation: self.translation * sigma }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Pose, camera_motion::CameraMotion};

    const VIEW: [f32; 2] = [1600., 1000.];
    const ASPECT: f32 = 1.6;
    const NEAR: f32 = 0.05;
    const DISTANCE: f32 = 4.;
    const FULL: [f32; 4] = [0., 0., VIEW[0], VIEW[1]];

    /// A 60° horizontal view at `eye` looking along `direction`, as an authored view frames it.
    fn view(eye: Vec3, direction: Vec3) -> Frame {
        let half = (30f32).to_radians().tan();
        Frame {
            transform: Pose::from_translation(eye).looking_to(direction, Vec3::Y),
            rect: [-half, -half, 2. * half, 2. * half],
        }
    }

    fn rest() -> Frame {
        view(Vec3::ZERO, Vec3::NEG_Z)
    }

    fn wall() -> Wall {
        Wall::resting(rest(), DISTANCE, ASPECT)
    }

    fn corners(camera: Frame) -> [[f32; 2]; 4] {
        let map = sheet_to_screen(wall(), camera, VIEW).unwrap();
        [[0., 0.], [1., 0.], [1., 1.], [0., 1.]].map(|uv| sheet_point(map, uv, NEAR).unwrap())
    }

    fn close(a: [f32; 2], b: [f32; 2], eps: f32) -> bool {
        (a[0] - b[0]).abs() <= eps && (a[1] - b[1]).abs() <= eps
    }

    #[test]
    fn at_rest_the_wall_fills_the_view_exactly() {
        let expected = [[0., 0.], [VIEW[0], 0.], VIEW, [0., VIEW[1]]];
        for (got, want) in corners(rest()).into_iter().zip(expected) {
            assert!(close(got, want, 1e-2), "{got:?} != {want:?}");
        }
        let centre = sheet_point(sheet_to_screen(wall(), rest(), VIEW).unwrap(), [0.5, 0.5], NEAR).unwrap();
        assert!(close(centre, [800., 500.], 1e-2));
        let outline = visible_outline(wall(), rest(), VIEW, NEAR);
        assert_eq!(outline.len(), 4, "nothing clipped: {outline:?}");
    }

    #[test]
    fn a_camera_moving_right_passes_the_wall_to_the_left() {
        let at_rest = corners(rest());
        let step = 0.5;
        let moved = corners(view(Vec3::new(step, 0., 0.), Vec3::NEG_Z));
        // The wall is 2·d·tan30° wide over the viewport width.
        let shift = step / (2. * DISTANCE * (30f32).to_radians().tan()) * VIEW[0];
        for (a, b) in at_rest.into_iter().zip(moved) {
            assert!(close([a[0] - shift, a[1]], b, 1e-2), "{a:?} -> {b:?}, shift {shift}");
        }
        // Up: it passes downward.
        let raised = corners(view(Vec3::new(0., step, 0.), Vec3::NEG_Z));
        assert!(raised.iter().zip(at_rest).all(|(b, a)| b[1] > a[1] + 1.));
    }

    #[test]
    fn approaching_grows_it_about_the_centre_and_leaving_shrinks_it() {
        let near = corners(view(Vec3::new(0., 0., -2.), Vec3::NEG_Z));
        assert!(close(near[0], [800. - 1600., 500. - 1000.], 1e-1), "twice the size: {near:?}");
        let far = corners(view(Vec3::new(0., 0., 4.), Vec3::NEG_Z));
        assert!(close(far[2], [800. + 400., 500. + 250.], 1e-1), "half the size: {far:?}");
    }

    #[test]
    fn turning_keeps_the_true_perspective_quad() {
        // Yawing left brings the wall's right edge nearer: taller than its left.
        let turned = corners(view(Vec3::ZERO, Vec3::new(-0.3, 0., -1.)));
        let left_edge = turned[3][1] - turned[0][1];
        let right_edge = turned[2][1] - turned[1][1];
        assert!(right_edge > left_edge * 1.05, "keystone {left_edge} vs {right_edge}");
        // Not a similarity: a centroid + mean scale fit could not reproduce it.
        let top = turned[1][1] - turned[0][1];
        assert!(top.abs() > 1., "the top edge slopes: {top}");
    }

    #[test]
    fn the_inverse_samples_each_pixel_and_cuts_only_what_crossed_the_eye() {
        let camera = view(Vec3::new(1.5, 0., -3.2), Vec3::new(-1., 0., -0.2));
        let map = sheet_to_screen(wall(), camera, VIEW).unwrap();
        let inverse = screen_to_sheet(wall(), camera, VIEW).unwrap();
        // The wall's right part passed behind the eye; its left part is still ahead.
        assert!(sheet_point(map, [1., 0.5], NEAR).is_none(), "right edge behind the eye");
        let ahead = sheet_point(map, [0.05, 0.5], NEAR).expect("left edge still ahead");
        let uv = sheet_at(inverse, ahead, NEAR).unwrap();
        assert!(close(uv, [0.05, 0.5], 1e-3), "{uv:?}");
        let outline = visible_outline(wall(), camera, VIEW, NEAR);
        assert!(outline.len() >= 3, "the sheet stays drawn, clipped: {outline:?}");
        for p in &outline {
            assert!(p[0] >= -1e-2 && p[0] <= VIEW[0] + 1e-2 && p[1] >= -1e-2 && p[1] <= VIEW[1] + 1e-2, "{p:?}");
        }
        // A pixel whose ray meets the plane behind the eye shows nothing.
        let behind = view_space(camera, wall().point([0.95, 0.5]));
        assert!(behind.z < NEAR);
        assert!((0..16).all(|i| {
            let x = i as f32 * VIEW[0] / 16.;
            sheet_at(inverse, [x, 500.], NEAR).is_none_or(|uv| view_space(camera, wall().point(uv)).z >= NEAR - 1e-3)
        }));
    }

    #[test]
    fn a_wall_fully_passed_or_edge_on_draws_nothing() {
        let passed = view(Vec3::new(0., 0., -6.), Vec3::NEG_Z);
        assert!(visible_outline(wall(), passed, VIEW, NEAR).is_empty());
        let map = sheet_to_screen(wall(), passed, VIEW).unwrap();
        assert!(sheet_point(map, [0.5, 0.5], NEAR).is_none());
        let inverse = screen_to_sheet(wall(), passed, VIEW).unwrap();
        assert!(sheet_at(inverse, [800., 500.], NEAR).is_none());
        // The eye in the wall's plane: no map, nothing drawn.
        let edge_on = view(Vec3::new(0., 0., -DISTANCE), Vec3::NEG_X);
        assert!(sheet_to_screen(wall(), edge_on, VIEW).is_none());
    }

    #[test]
    fn a_grazing_wall_is_accepted_or_rejected_alike_at_every_resolution() {
        // 0.5° off the wall's plane: thin, but in view and not edge-on.
        let eye = Vec3::new(12., 0., -DISTANCE + 12. * (0.5f32).to_radians().tan());
        let grazing = view(eye, wall().centre - eye);
        let edge_on = view(Vec3::new(0., 0., -DISTANCE), Vec3::NEG_X);
        for viewport in [[800., 500.], VIEW, [2560., 1600.], [5120., 3200.]] {
            assert!(visible_outline(wall(), grazing, viewport, NEAR).len() >= 3, "{viewport:?}: in view");
            assert!(sheet_to_screen(wall(), grazing, viewport).is_some(), "{viewport:?}: a visible wall is drawn");
            assert!(sheet_to_screen(wall(), edge_on, viewport).is_none(), "{viewport:?}: edge-on draws nothing");
        }
    }

    #[test]
    fn an_interrupted_flight_moves_the_quad_continuously() {
        // A flight retargeted mid-way keeps its velocity: the wall never jumps.
        let to = view(Vec3::new(1.5, 0.3, 0.5), Vec3::new(-0.2, 0., -1.));
        let back = view(Vec3::new(-1., -0.2, 0.8), Vec3::NEG_Z);
        let mut motion = CameraMotion::new(rest());
        motion.retarget(to, 2., &[]);
        let mut last = corners(motion.frame());
        for frame in 0..150 {
            if frame == 50 {
                motion.retarget(back, 1.5, &[]);
            }
            let now = corners(motion.advance(1. / 60.));
            for (a, b) in last.iter().zip(&now) {
                assert!((a[0] - b[0]).hypot(a[1] - b[1]) < 60., "frame {frame}: jump {a:?} -> {b:?}");
            }
            last = now;
        }
    }

    #[test]
    fn the_flat_canvas_maps_its_capture_through_the_camera_now() {
        let captured = (0.5, 100., 40.);
        let same = canvas_sheet_to_screen(captured, captured, VIEW);
        assert!(close(sheet_point(same, [0.25, 0.5], NEAR).unwrap(), [400., 500.], 1e-3));
        // The canvas camera panned right and zoomed in 2x about the same area.
        let current = (1., -300., 40.);
        let map = canvas_sheet_to_screen(captured, current, VIEW);
        // A captured pixel p was canvas (p - 100) / 0.5; it is now at -300 + that · 1.
        let p = sheet_point(map, [0.25, 0.5], NEAR).unwrap();
        assert!(close(p, [-300. + (400. - 100.) * 2., 40. + (500. - 40.) * 2.], 1e-2), "{p:?}");
    }

    /// A 60° vertical piece camera at 4 units, as a frontend's flight pass uses.
    fn pieces() -> PieceCamera {
        PieceCamera { focal: VIEW[1] * 0.5 / (30f32).to_radians().tan(), distance: 4., viewport: VIEW }
    }

    #[test]
    fn a_degenerate_lens_cannot_put_nonfinite_vertices_in_the_flight() {
        for camera in [
            PieceCamera { focal: f32::INFINITY, ..pieces() },
            PieceCamera { distance: f32::INFINITY, ..pieces() },
            PieceCamera { viewport: [0., 600.], ..pieces() },
            PieceCamera { viewport: [800., f32::NAN], ..pieces() },
        ] {
            assert!(FlightView::new(camera, rest(), FULL, rest(), FULL, DISTANCE).is_none());
        }
    }

    #[test]
    fn scatter_moves_toward_the_current_eye_even_on_a_sideways_route() {
        let now = view(Vec3::new(1., 0., 0.5), Vec3::new(-0.35, 0., -1.));
        let flight = FlightView::new(pieces(), rest(), FULL, now, FULL, DISTANCE).unwrap();
        let point = piece_eye(pieces(), [730., 381.]);
        let start = Vec3::from(flight.eye(point));
        let old_eye = Vec3::from(flight.eye([0.; 3]));
        assert!(old_eye.length() > 1.);
        let pixel = |p: Vec3| piece_project(pieces(), flight.project(p.to_array())).unwrap();
        assert!(close(pixel(start), pixel(start * 0.4), 0.001));
        assert!(!close(pixel(start), pixel(start.lerp(old_eye, 0.6)), 1.));
        let old = Rebind::new(pieces(), rest(), FULL, now, FULL, DISTANCE).unwrap();
        assert!(close(pixel(start), piece_project(pieces(), old.point(point)).unwrap(), 0.001));
    }

    fn piece_eye(camera: PieceCamera, [x, y]: [f32; 2]) -> [f32; 3] {
        let unit = camera.distance / camera.focal;
        [(x - VIEW[0] * 0.5) * unit, (VIEW[1] * 0.5 - y) * unit, -camera.distance]
    }

    fn piece_project(camera: PieceCamera, [x, y, z]: [f32; 3]) -> Option<[f32; 2]> {
        (-z > NEAR).then(|| [VIEW[0] * 0.5 + x / -z * camera.focal, VIEW[1] * 0.5 - y / -z * camera.focal])
    }

    #[test]
    fn rebound_pieces_land_where_the_wall_projects() {
        let camera = pieces();
        assert!(Rebind::new(camera, rest(), FULL, rest(), FULL, DISTANCE).is_some_and(|r| {
            (r.linear - Mat3::IDENTITY).abs_diff_eq(Mat3::ZERO, 1e-5) && r.translation.length() < 1e-5
        }), "at rest nothing moves");
        for current in [
            view(Vec3::new(0.5, 0., 0.), Vec3::NEG_Z),
            view(Vec3::new(0.2, -0.3, -1.5), Vec3::new(-0.3, 0.1, -1.)),
        ] {
            let rebind = Rebind::new(camera, rest(), FULL, current, FULL, DISTANCE).unwrap();
            let map = sheet_to_screen(wall(), current, VIEW).unwrap();
            for pixel in [[0., 0.], [400., 250.], [1600., 1000.], [1200., 100.]] {
                let uv = [pixel[0] / VIEW[0], pixel[1] / VIEW[1]];
                let got = piece_project(camera, rebind.point(piece_eye(camera, pixel))).unwrap();
                let want = sheet_point(map, uv, NEAR).unwrap();
                assert!(close(got, want, 0.05), "{pixel:?}: {got:?} vs {want:?}");
            }
        }
        // Moving right: a rebound piece shows left of where it was captured.
        let right = Rebind::new(camera, rest(), FULL, view(Vec3::new(0.5, 0., 0.), Vec3::NEG_Z), FULL, DISTANCE).unwrap();
        let shown = piece_project(camera, right.point(piece_eye(camera, [800., 500.]))).unwrap();
        assert!(shown[0] < 800. - 100., "{shown:?}");
        // A camera past the wall puts the pieces behind the eye for the GPU to clip.
        let past = Rebind::new(camera, rest(), FULL, view(Vec3::new(0., 0., -6.), Vec3::NEG_Z), FULL, DISTANCE).unwrap();
        assert!(past.point(piece_eye(camera, [800., 500.]))[2] > 0.);
        assert!(Rebind::new(camera, rest(), FULL, rest(), FULL, f32::NAN).is_none());
    }

    #[test]
    fn rebound_pieces_clip_at_the_near_plane_in_world_units() {
        // The piece camera's sheet stands 10 units away; this wall stands 4
        // (σ = 0.4), so one piece unit of depth is 0.4 world units.
        let camera = PieceCamera { distance: 10., ..pieces() };
        let pixel = [800., 500.];
        let eye = piece_eye(camera, pixel);
        // The wall's centre ends up 0.04 world units ahead: inside the 0.05 near plane.
        let close_by = view(Vec3::new(0., 0., -(DISTANCE - 0.04)), Vec3::NEG_Z);
        let piece_units = Rebind::new(camera, rest(), FULL, close_by, FULL, DISTANCE).unwrap();
        let world = piece_units.in_world_units(camera, DISTANCE);
        let [_, _, z] = piece_units.point(eye);
        assert!((-z - 0.1).abs() < 1e-3, "0.04 world units are 0.1 piece units: {z}");
        assert!(piece_project(camera, piece_units.point(eye)).is_some(), "in piece units it would still draw");
        let [_, _, z] = world.point(eye);
        assert!((-z - 0.04).abs() < 1e-3, "{z}");
        assert!(piece_project(camera, world.point(eye)).is_none(), "cut at 0.05 world units");
        let map = sheet_to_screen(wall(), close_by, VIEW).unwrap();
        assert!(sheet_point(map, [0.5, 0.5], NEAR).is_none(), "where the wall's warp cuts it");
        // Ahead of the near plane, the pixel is unchanged by the units.
        let ahead = view(Vec3::new(0.3, 0.1, -1.), Vec3::new(-0.2, 0., -1.));
        let a = Rebind::new(camera, rest(), FULL, ahead, FULL, DISTANCE).unwrap();
        let shown = |r: Rebind| piece_project(camera, r.point(eye)).unwrap();
        assert!(close(shown(a), shown(a.in_world_units(camera, DISTANCE)), 1e-2));
        let want = sheet_point(sheet_to_screen(wall(), ahead, VIEW).unwrap(), [0.5, 0.5], NEAR).unwrap();
        assert!(close(shown(a.in_world_units(camera, DISTANCE)), want, 0.05), "{want:?}");
    }

    /// A world drawn into part of the window, off its centre (beside a
    /// sidebar, under a tab bar), with another aspect than the window's.
    const AREA: [f32; 4] = [240., 90., 1200., 800.];

    /// Where `camera`, drawn into `area`, shows world point `p`, by hand.
    fn seen(camera: Frame, area: [f32; 4], p: Vec3) -> [f32; 2] {
        let local = camera.transform.rotation.inverse() * (p - camera.transform.translation);
        let (tx, ty) = (local.x / -local.z, local.y / -local.z);
        let [left, bottom, width, height] = camera.rect;
        let k = area[2] / width;
        [area[0] + k * (tx - left), area[1] + area[3] * 0.5 - k * (ty - (bottom + height * 0.5))]
    }

    fn warped(map: Mat3, [x, y]: [f32; 2]) -> [f32; 2] {
        let q = map * Vec3::new(x, y, 1.);
        [q.x / q.z, q.y / q.z]
    }

    #[test]
    fn a_world_drawn_into_part_of_the_window_keeps_its_sheet_and_pieces_together() {
        let wall = Wall::resting(rest(), DISTANCE, AREA[2] / AREA[3]);
        let at = |[u, v]: [f32; 2]| [AREA[0] + u * AREA[2], AREA[1] + v * AREA[3]];
        // At rest the capture stays exactly in place, in the area and beyond it.
        let still = window_warp(wall, rest(), AREA, AREA).unwrap();
        for p in [[0., 0.], [240., 90.], [840., 490.], [1600., 1000.]] {
            assert!(close(warped(still, p), p, 1e-2), "{p:?}");
        }
        let outline = window_outline(wall, rest(), AREA, NEAR);
        let corners = [at([0., 0.]), at([1., 0.]), at([1., 1.]), at([0., 1.])];
        assert!(outline.len() == 4 && outline.iter().zip(corners).all(|(&a, b)| close(a, b, 1e-2)), "{outline:?}");
        // Through a moved and turned camera, the sheet's pixels and the
        // rebound pieces both land where the world shows the wall.
        let camera = pieces();
        for current in [
            view(Vec3::new(0.5, 0., 0.), Vec3::NEG_Z),
            view(Vec3::new(0.2, -0.3, -1.5), Vec3::new(-0.3, 0.1, -1.)),
        ] {
            let map = window_warp(wall, current, AREA, AREA).unwrap();
            let rebind = Rebind::new(camera, rest(), AREA, current, AREA, DISTANCE).unwrap();
            for uv in [[0., 0.], [0.25, 0.75], [1., 1.], [0.9, 0.1]] {
                let want = seen(current, AREA, wall.point(uv));
                assert!(close(warped(map, at(uv)), want, 0.05), "sheet {uv:?}: {:?} vs {want:?}", warped(map, at(uv)));
                let piece = piece_project(camera, rebind.point(piece_eye(camera, at(uv)))).unwrap();
                assert!(close(piece, want, 0.05), "piece {uv:?}: {piece:?} vs {want:?}");
            }
        }
        // Moving right passes it left by the area's scale, not the window's.
        let map = window_warp(wall, view(Vec3::new(0.5, 0., 0.), Vec3::NEG_Z), AREA, AREA).unwrap();
        let shift = 0.5 / (2. * DISTANCE * (30f32).to_radians().tan()) * AREA[2];
        let centre = at([0.5, 0.5]);
        assert!(close(warped(map, centre), [centre[0] - shift, centre[1]], 1e-2));
        // The area itself moved (a dock folded): both follow their world.
        let moved = [AREA[0] - 200., AREA[1], AREA[2], AREA[3]];
        let map = window_warp(wall, rest(), AREA, moved).unwrap();
        assert!(close(warped(map, centre), [centre[0] - 200., centre[1]], 1e-2));
        let rebind = Rebind::new(camera, rest(), AREA, rest(), moved, DISTANCE).unwrap();
        let piece = piece_project(camera, rebind.point(piece_eye(camera, centre))).unwrap();
        assert!(close(piece, [centre[0] - 200., centre[1]], 1e-2), "{piece:?}");
    }

    #[test]
    fn portrait_main_view_refits_the_desktop_capture_and_its_hit_region() {
        let desktop = [0., 0., 1280., 800.];
        let phone = [0., 0., 480., 860.];
        let (scale, x, y) = crate::main_detent::fit_in_insets([1280., 800.], [0.; 4], phone, phone, 1.);
        let region = [x, y, phone[2] * scale, phone[3] * scale];
        let left = (1280. - 480. * 800. / 860.) / 2.;
        let right = 1280. - left;
        let wall = Wall::resting(rest(), DISTANCE, phone[2] / phone[3]);
        let map = window_warp(wall, rest(), desktop, region).unwrap();
        let outline = window_outline(wall, rest(), region, NEAR);
        assert_eq!(outline.len(), 4);
        for (pixel, expected) in [[0., 0.], [1280., 0.], [1280., 800.], [0., 800.]]
            .into_iter().zip([[left, 0.], [right, 0.], [right, 800.], [left, 800.]])
        {
            assert!(close(warped(map, pixel), expected, 0.01));
            assert!(outline.iter().any(|&corner| close(corner, expected, 0.01)));
        }
        let inverse = screen_to_sheet(wall, rest(), [region[2], region[3]]).unwrap();
        let hit = |px, py| sheet_at(inverse, [px - x, py - y], NEAR);
        assert!(close(hit(640., 400.).unwrap(), [0.5, 0.5], 1e-5));
        for (pixel, uv) in [([320., 160.], [0.25, 0.2]), ([960., 600.], [0.75, 0.75])] {
            let [px, py] = warped(map, pixel);
            assert!(close(hit(px, py).unwrap(), uv, 1e-5), "desktop pixel {pixel:?}");
        }
        assert!(hit(left - 1., 400.).is_none());
        assert!(hit(right + 1., 400.).is_none());
    }

    #[test]
    fn a_region_maps_to_its_projected_bounds() {
        let map = sheet_to_screen(wall(), view(Vec3::new(0.5, 0., 0.), Vec3::NEG_Z), VIEW).unwrap();
        let shift = 0.5 / (2. * DISTANCE * (30f32).to_radians().tan()) * VIEW[0];
        let rect = project_rect(map, [0.25, 0.25, 0.5, 0.5], NEAR).unwrap();
        assert!(close([rect[0], rect[1]], [400. - shift, 250.], 1e-2) && close([rect[2], rect[3]], [800., 500.], 1e-2), "{rect:?}");
        let passed = sheet_to_screen(wall(), view(Vec3::new(0., 0., -6.), Vec3::NEG_Z), VIEW).unwrap();
        assert!(project_rect(passed, [0., 0., 1., 1.], NEAR).is_none());
    }

    #[test]
    fn flight_view_preserves_projection_and_wind_axes_across_destination_zooms() {
        let camera = pieces();
        let reference = Frame {
            transform: Pose::from_translation(Vec3::new(2., 1., 10.))
                .looking_to(Vec3::new(0.2, 0.1, -1.).normalize(), Vec3::Y),
            rect: [-0.5, -0.3, 1.0, 0.6],
        };
        let departing = Wall::resting(reference, DISTANCE, ASPECT);
        let samples = [[0.2, 0.25], [0.5, 0.5], [0.85, 0.75]];
        let mut baseline_eye: Option<Vec<[f32; 3]>> = None;

        for zoom in [0.3_f32, 0.6, 1.0, 2.0] {
            let current = Frame {
                transform: Pose::from_translation(Vec3::new(-1.2, 0.6, 8.5))
                    .looking_to(Vec3::new(0.35, 0.05, -1.).normalize(), Vec3::Y),
                rect: [-0.4 / zoom, -0.2 / zoom, 0.8 / zoom, 0.5 / zoom],
            };
            let flight = FlightView::new(camera, reference, FULL, current, FULL, DISTANCE).unwrap();
            let mut eyes = Vec::with_capacity(samples.len());
            for uv in samples {
                let pixel = [uv[0] * VIEW[0], uv[1] * VIEW[1]];
                let eye = flight.eye(piece_eye(camera, pixel));
                eyes.push(eye);
                let actual = piece_project(camera, flight.project(eye)).unwrap();
                let expected = seen(current, FULL, departing.point(uv));
                assert!(
                    close(actual, expected, 0.05),
                    "zoom={zoom} uv={uv:?}: actual {actual:?} vs expected {expected:?}"
                );
            }
            if let Some(first) = &baseline_eye {
                for (a, b) in first.iter().zip(&eyes) {
                    for axis in 0..3 {
                        assert!(
                            (a[axis] - b[axis]).abs() < 1e-5,
                            "destination zoom={zoom} distorted flight eye axes: {a:?} vs {b:?}"
                        );
                    }
                }
            } else {
                baseline_eye = Some(eyes);
            }
        }
    }
}
