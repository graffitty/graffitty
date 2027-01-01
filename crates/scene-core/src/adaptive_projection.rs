//! One eased final frame, relative to manual navigation. Lens coordinates are
//! interpolated at the sheet's focus depth, not independently of the dolly:
//! interpolating lens width and eye depth separately can overshoot their product.
use crate::{camera_motion::Frame, pose::Pose, typing_camera::decay_step};
use glam::{Quat, Vec2, Vec3};

fn local_focus(frame: Frame, focus: Vec3) -> Vec3 {
    frame.transform.rotation.inverse() * (focus - frame.transform.translation)
}

fn depth(local_focus: Vec3) -> f32 {
    (-local_focus.z).max(0.00001)
}

#[derive(Default)]
pub struct AdaptiveProjection {
    current: Correction,
    target: Correction,
    interrupted: bool,
}

#[derive(Clone, Copy)]
struct Correction {
    // Camera-space shift of the focus, in units of reference focus depth.
    // A held overview dolly must get smaller as manual navigation moves closer.
    focus_shift: Vec3,
    rotation: Quat,
    rect: [f32; 4],
}
impl Default for Correction {
    fn default() -> Self {
        Self {
            focus_shift: Vec3::ZERO,
            rotation: Quat::IDENTITY,
            rect: [0.0, 0.0, 1.0, 1.0],
        }
    }
}
const SETTLE_EPSILON: f32 = 0.000001;
/// The farthest a component may still be from its target when f32 can no
/// longer step toward it. A slow ease (the default 10 s zoom-in) stalls
/// above SETTLE_EPSILON, then moves an ulp whenever the frame time varies.
const STALL_EPSILON: f32 = 0.0001;

/// The angle between two rotations, exact for small angles. glam's
/// `angle_between` is 2·acos(|dot|), and in f32 the dot rounds to 1 below
/// about 5e-4 rad, so a settle check on it snapped a lean's last 0.03°: a
/// visible jump of the sheet (0.29 px after a 0.17 px step at 60 Hz).
fn rotation_angle(a: Quat, b: Quat) -> f32 {
    let d = a.conjugate() * b;
    2.0 * Vec3::new(d.x, d.y, d.z).length().atan2(d.w.abs())
}

/// Whether one eased component, stepped from `previous` to `next` with
/// `weight`, is done: below visual precision, or stopped short by f32
/// rounding while close.
fn component_settled(previous: f32, next: f32, target: f32, weight: f32) -> bool {
    let scale = target.abs().max(1.0);
    let remaining = (target - next).abs();
    remaining <= SETTLE_EPSILON * scale
        || (weight > 0.0 && next == previous && remaining <= STALL_EPSILON * scale)
}

/// Displayed 2D canvas zoom/offset and 3D wall lean extracted from a flat
/// [`AdaptiveProjection`] frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FlatCanvasPose {
    pub zoom: f32,
    pub offset: Vec2,
    pub tilt: Vec2,
}

impl Default for FlatCanvasPose {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            offset: Vec2::ZERO,
            tilt: Vec2::ZERO,
        }
    }
}

/// Resting reference frame for normalized flat canvas projection.
pub fn flat_reference_frame() -> Frame {
    Frame {
        transform: Pose::from_xyz(0.0, 0.0, 1.0),
        rect: [-0.5, -0.5, 1.0, 1.0],
    }
}

/// Flat 3D adaptive destination on the un-navigated sheet (`fit_projection`
/// coordinates).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Flat3dTarget<'a> {
    /// Destination center in sheet logical pixels.
    pub center: Vec2,
    /// Destination magnification relative to the un-navigated sheet.
    pub zoom: f32,
    /// Desired camera lean `(yaw, pitch)` in radians before containment.
    pub tilt: Vec2,
    /// Optional 3D world-space content samples (`wall_point` / bent surface)
    /// to keep inside `visible` via [`crate::typing_camera::contain_adaptive_sheet`].
    pub content_points: &'a [Vec3],
    /// Normalized visible rect `[x, y, width, height]` (top-left origin).
    pub visible: [f32; 4],
    /// Near-plane distance (`0.05`, as in `flat_world`).
    pub near: f32,
}

/// Fit in the user's current viewport, then express the goal on the original
/// sheet. The minimum typing zoom of 1 refers to the navigated view.
pub fn navigated_typing_fit(
    size: Vec2,
    visible: [f32; 4],
    content: [f32; 4],
    cell: Vec2,
    max_zoom: f32,
    sensitivity: f32,
    navigation: (f32, Vec2),
) -> (Vec2, f32) {
    let (scale, offset) = navigation;
    let scale = scale.max(0.01);
    let [x, y, w, h] = content;
    let origin = Vec2::new(x, y) * scale + offset;
    let (center, zoom) = crate::typing_camera::adaptive_fit(
        size,
        visible,
        [origin.x, origin.y, w * scale, h * scale],
        cell * scale,
        max_zoom / scale,
    );
    let absolute_zoom = scale * (1.0 + (zoom - 1.0) * sensitivity);
    ((center - offset) / scale, absolute_zoom.max(0.01))
}

/// The frame [`FlatAdaptiveProjection::project_3d`] eases toward for `goal`,
/// on the un-navigated sheet: `goal`'s framing, contained to its content
/// points when it has some.
pub fn flat_goal_frame(size: Vec2, dock_shift: Vec2, goal: &Flat3dTarget<'_>) -> Frame {
    let size = size.max(Vec2::ONE);
    let base = crate::sheet_projection::flat_base_frame(size, dock_shift);
    let sheet = crate::sheet_projection::Sheet::flat(size);
    let pan = (goal.center / size - Vec2::splat(0.5)) * 2.0;
    let zoom = goal.zoom.max(0.01);
    if goal.content_points.is_empty() {
        return crate::typing_camera::frame_sheet(base, zoom, pan, goal.tilt, Vec3::ZERO, sheet.u, sheet.v);
    }
    crate::typing_camera::contain_adaptive_sheet(
        base,
        zoom,
        pan,
        goal.tilt,
        Vec3::ZERO,
        sheet.u,
        sheet.v,
        goal.content_points,
        goal.visible,
        goal.near.max(0.001),
    )
    .frame
}

/// A wall frame on the un-navigated sheet after navigation went from `from`
/// to `to` (scale, offset) with the view on screen unchanged (a dock change
/// rebased it). The content moved on the canvas by `c -> k c + shift`
/// (`c1 = (s0 c0 + o0 - o1) / s1`), on the wall `X -> k X + t`; the eye
/// moves with it, keeping its rotation and lens, so the frame shows the same
/// content at the same place, lean included. Re-aiming with the same framing
/// inputs would not: the lean pivots on the canvas centre, which the content
/// left.
pub fn flat_navigation_rebased(frame: Frame, size: Vec2, from: (f32, Vec2), to: (f32, Vec2)) -> Frame {
    Frame {
        transform: Pose {
            translation: flat_navigation_rebased_point(frame.transform.translation, size, from, to),
            rotation: frame.transform.rotation,
        },
        rect: frame.rect,
    }
}

/// [`flat_navigation_rebased`]'s map of a wall-space point: `X -> k X + t`.
fn flat_navigation_rebased_point(point: Vec3, size: Vec2, from: (f32, Vec2), to: (f32, Vec2)) -> Vec3 {
    let size = size.max(Vec2::ONE);
    let (from_scale, to_scale) = (from.0.max(0.01), to.0.max(0.01));
    let k = from_scale / to_scale;
    let shift = (from.1 - to.1) / to_scale;
    let t = crate::sheet_projection::wall_point(size, shift) - crate::sheet_projection::wall_point(size, Vec2::ZERO) * k;
    point * k + t
}

/// Build the resting 3D camera frame for manual 2D navigation `(scale, offset)`
/// applied on top of `base = flat_base_frame(size, dock_shift)`.
pub fn flat_navigation_frame(base: Frame, size: Vec2, scale: f32, offset: Vec2) -> Frame {
    if (scale - 1.0).abs() <= 1e-6 && offset.length_squared() <= 1e-12 {
        return base;
    }
    let size = size.max(Vec2::ONE);
    let scale = scale.max(0.01);
    let center = (size * 0.5 - offset) / scale;
    let pan = (center / size - Vec2::splat(0.5)) * 2.0;
    let sheet = crate::sheet_projection::Sheet::flat(size);
    crate::typing_camera::frame_sheet(base, scale, pan, Vec2::ZERO, Vec3::ZERO, sheet.u, sheet.v)
}

/// Rasterize a fitted page at its original pixel density. Keep the fitted
/// rectangle for culling and input. Add less than one texel at the leading
/// edges so the offset of the unscaled workspace lands on whole texels.
pub fn native_page_region(page: Vec2, offset: Vec2, zoom: f32) -> Option<[f32; 4]> {
    if !(FLAT_CANVAS_MIN_RATIO..=1.).contains(&zoom) || !offset.is_finite() {
        return None;
    }
    let origin = offset / zoom;
    let pad = origin.ceil() - origin;
    let size = page / zoom;
    if !size.is_finite() || size.min_element() <= 0. || (size + pad).max_element() > 8192. {
        return None;
    }
    Some([pad.x, pad.y, size.x, size.y])
}

/// Residual 3D wall frame that displays a 2D-transformed canvas
/// (`p -> p * canvas_scale + canvas_offset`) identically to projecting `p`
/// through `displayed`.
///
/// World points on the flat wall transform affinely (`X' = s * X + t`), so
/// shifting the eye by the same affine transform (`eye' = s * eye + t`) with
/// unchanged rotation and frustum rect preserves exact perspective projection
/// while allowing GPUI to rasterize 2D text at crisp on-screen scale.
pub fn flat_residual_wall(
    displayed: Frame,
    size: Vec2,
    canvas_scale: f32,
    canvas_offset: Vec2,
) -> Frame {
    let size = size.max(Vec2::ONE);
    let s = canvas_scale.max(0.001);
    let origin = crate::sheet_projection::wall_point(size, Vec2::ZERO);
    let t = (crate::sheet_projection::wall_point(size, canvas_offset) - origin)
        + origin * (1.0 - s);
    Frame {
        transform: Pose {
            translation: displayed.transform.translation * s + t,
            rotation: displayed.transform.rotation,
        },
        rect: displayed.rect,
    }
}

/// Project a sheet logical-pixel point through a flat wall [`Frame`] into
/// window logical pixels.
pub fn flat_screen_point(frame: Frame, size: Vec2, sheet_point: Vec2, near: f32) -> Option<Vec2> {
    let size = size.max(Vec2::ONE);
    let q = frame.transform.rotation;
    let rel = crate::sheet_projection::wall_point(size, sheet_point) - frame.transform.translation;
    let camera = Vec3::new(rel.dot(q * Vec3::X), rel.dot(q * Vec3::Y), -rel.dot(q * Vec3::Z));
    crate::sheet_projection::window_fraction(frame.rect, camera, near).map(|f| f * size)
}

/// Unproject a window logical-pixel point through a flat wall [`Frame`] onto
/// the flat sheet in logical pixels. `None` when the ray misses the wall or
/// meets its plane behind the eye.
pub fn flat_canvas_point(frame: Frame, size: Vec2, window_point: Vec2) -> Option<Vec2> {
    let size = size.max(Vec2::ONE);
    let eye = frame.transform.translation;
    let ray = frame.transform.rotation
        * crate::sheet_projection::ray_offset(frame.rect, window_point / size).extend(-1.0);
    let point = crate::sheet_projection::Sheet::flat(size).intersect(eye, ray)? * size;
    ((crate::sheet_projection::wall_point(size, point) - eye).dot(ray) > 0.0).then_some(point)
}

/// Smallest canvas scale, relative to the midpoint scale, that
/// [`flat_covering_canvas`] may use. GPUI's canvas texture stays window-sized;
/// covering a lean costs at most 1.25x texel magnification, never extra memory.
pub const FLAT_CANVAS_MIN_RATIO: f32 = 0.8;

/// Fit the 2D canvas pose `p -> p * scale + offset` so the window-sized
/// canvas texture covers every sheet point visible through `displayed`.
///
/// A lean shows more sheet at its receding edge than the midpoint scale
/// rasterizes. Without this, that strip shows the backdrop. The result never
/// exceeds `scale`, never goes below `scale * min_ratio`, and keeps the
/// midpoint's sheet point at the same texture position when the bounds
pub fn flat_covering_canvas(
    displayed: Frame,
    size: Vec2,
    scale: f32,
    offset: Vec2,
    min_ratio: f32,
) -> (f32, Vec2) {
    // Coordinates are logical. Even half a point can expose an entire
    // device pixel on a high-density display. Ignore only projection noise.
    const SLACK: f32 = FLAT_CANVAS_ENTER_PX;
    let size = size.max(Vec2::ONE);
    // The viewport projects to a quad on an unbounded workspace. Its corners
    // may all lie beyond the original Main View after panning or zooming out.
    let mut low = Vec2::splat(f32::INFINITY);
    let mut high = Vec2::splat(f32::NEG_INFINITY);
    for corner in [Vec2::ZERO, size * Vec2::X, size * Vec2::Y, size] {
        let Some(p) = flat_canvas_point(displayed, size, corner).filter(|p| p.is_finite()) else {
            return (scale, offset);
        };
        low = low.min(p);
        high = high.max(p);
    }
    let covered = |s: f32, o: Vec2| {
        (low * s + o).cmpge(Vec2::splat(-SLACK)).all() && (high * s + o).cmple(size + SLACK).all()
    };
    if covered(scale, offset) {
        return (scale, offset);
    }
    let fit = (size / (high - low)).min_element();
    let fitted = scale
        .min(fit)
        .max(scale * min_ratio.clamp(0.0, 1.0))
        .max(0.001);
    let anchor = flat_canvas_point(displayed, size, size * 0.5).unwrap_or((low + high) * 0.5);
    let preferred = offset + anchor * (scale - fitted);
    // `low * s + o >= 0` and `high * s + o <= size`.
    let lo = -low * fitted;
    let hi = size - high * fitted;
    let axis = |preferred: f32, lo: f32, hi: f32| {
        if lo <= hi {
            preferred.clamp(lo, hi)
        } else {
            (lo + hi) * 0.5
        }
    };
    (
        fitted,
        Vec2::new(axis(preferred.x, lo.x, hi.x), axis(preferred.y, lo.y, hi.y)),
    )
}

/// Compute the manual 2D navigation `(scale, offset)` (relative to the
/// un-navigated sheet) that matches `displayed`'s on-screen scale and midpoint
/// anchor (`WorkspaceView._take_over_adaptive_navigation`).
pub fn flat_takeover_navigation(
    displayed: Frame,
    size: Vec2,
    dock_shift: Vec2,
    near: f32,
) -> Option<(f32, Vec2)> {
    let size = size.max(Vec2::ONE);
    let mid = size * 0.5;
    let span = Vec2::new(0.0, 32.0);
    let anchor = flat_canvas_point(displayed, size, mid)?;
    let before = flat_screen_point(displayed, size, anchor + span, near)?
        .distance(flat_screen_point(displayed, size, anchor - span, near)?);
    let base = crate::sheet_projection::flat_base_frame(size, dock_shift);
    let ref_extent = flat_screen_point(base, size, anchor + span, near)?
        .distance(flat_screen_point(base, size, anchor - span, near)?);
    if !before.is_finite() || !ref_extent.is_finite() || before <= 0.0 || ref_extent <= 0.0 {
        return None;
    }
    let zoom = (before / ref_extent).max(0.01);
    let offset0 = size * 0.5 - mid * zoom;
    let ref_frame = flat_navigation_frame(base, size, zoom, offset0);
    let center = mid + anchor - flat_canvas_point(ref_frame, size, mid)?;
    let offset = size * 0.5 - center * zoom;
    (zoom.is_finite() && offset.is_finite()).then_some((zoom, offset))
}

/// The crisp 2D canvas replaces the residual wall once the wall's corners
/// are within this of the fronto-parallel frame, in window pixels.
pub const FLAT_CANVAS_ENTER_PX: f32 = 1e-3;
/// The crisp canvas stays until the corners are this far apart. The gap is
/// measured from f32 screen points that jitter by about 1e-4 px, and with
/// its own `camera.decay` a lean can finish before the lens, so the gap may
/// grow a little after entering. Without the band the drawing flickered
/// between wall and canvas (five switches in ten frames with a docked view).
/// 1/64 px stays far below what text rasterization can show.
pub const FLAT_CANVAS_EXIT_PX: f32 = 1.0 / 64.0;

/// The largest distance, in window pixels, between where frames `a` and `b`
/// put the sheet's corners; infinite if either misses a corner. The corners
/// carry any turn between the frames, so no separate angle test is needed.
fn flat_wall_gap(a: Frame, b: Frame, size: Vec2, near: f32) -> f32 {
    let mut gap = 0.0_f32;
    for uv in [Vec2::ZERO, Vec2::X, Vec2::Y, Vec2::ONE] {
        let sheet = uv * size;
        let (Some(pa), Some(pb)) = (
            flat_screen_point(a, size, sheet, near),
            flat_screen_point(b, size, sheet, near),
        ) else {
            return f32::INFINITY;
        };
        gap = gap.max(pa.distance(pb));
    }
    gap
}

fn tilt_to_quat(tilt: Vec2) -> Quat {
    Quat::from_rotation_y(-tilt.x) * Quat::from_rotation_x(-tilt.y)
}

fn quat_to_tilt(q: Quat) -> Vec2 {
    let forward = q * -Vec3::Z;
    let yaw = if forward.x == 0.0 {
        0.0
    } else {
        forward.x.atan2(-forward.z)
    };
    let pitch = if forward.y == 0.0 {
        0.0
    } else {
        (-forward.y).clamp(-1.0, 1.0).asin()
    };
    Vec2::new(yaw, pitch)
}

/// Encode a flat canvas `(zoom, offset, tilt)` destination as a [`Frame`]
/// relative to [`flat_reference_frame`] (with focus at [`Vec3::ZERO`]).
///
/// Expresses zoom in lens width (`1 / zoom`) at unit depth, normalizes pan by
/// `size` so window resizes preserve screen framing without jumps, and rotates
/// the eye around the focus so lean stays decoupled from lens scale.
pub fn flat_target_frame(size: Vec2, zoom: f32, offset: Vec2, tilt: Vec2) -> Frame {
    let size = size.max(Vec2::ONE);
    let zoom = zoom.max(0.01);
    let center = (size * 0.5 - offset) / zoom;
    let pan = center / size - Vec2::splat(0.5);
    let rotation = tilt_to_quat(tilt);
    let inv_zoom = 1.0 / zoom;
    Frame {
        transform: Pose {
            translation: rotation * Vec3::new(pan.x, pan.y, 1.0),
            rotation,
        },
        rect: [-0.5 * inv_zoom, -0.5 * inv_zoom, inv_zoom, inv_zoom],
    }
}

/// Decode a flat [`Frame`] produced by [`AdaptiveProjection::apply`] with
/// [`flat_reference_frame`] back into canvas `(zoom, offset)` and wall `tilt`.
pub fn flat_frame_to_canvas(size: Vec2, frame: Frame) -> FlatCanvasPose {
    let size = size.max(Vec2::ONE);
    let zoom = (1.0 / frame.rect[2].max(1e-6)).max(0.01);
    let local = frame.transform.rotation.inverse() * frame.transform.translation;
    let pan = Vec2::new(local.x, local.y);
    let center = (Vec2::splat(0.5) + pan) * size;
    let offset = size * 0.5 - center * zoom;
    let tilt = quat_to_tilt(frame.transform.rotation);
    FlatCanvasPose { zoom, offset, tilt }
}

impl AdaptiveProjection {
    /// Manual navigation takes over at the displayed correction, without
    /// snapping to either the automatic destination or the resting frame.
    pub fn interrupt(&mut self) {
        self.interrupted = true;
    }

    /// The caller transfers the displayed framing to manual navigation.
    /// Subsequent gesture samples already use that reference.
    pub fn take_over_navigation(&mut self) -> bool {
        if self.interrupted {
            return false;
        }
        self.current = Correction::default();
        self.interrupt();
        true
    }

    pub fn resume(&mut self) {
        self.interrupted = false;
    }

    pub fn is_interrupted(&self) -> bool {
        self.interrupted
    }

    /// Whether `current` has reached `target` (or is frozen by manual takeover).
    pub fn is_settled(&self) -> bool {
        self.interrupted
            || (self.current.focus_shift == self.target.focus_shift
                && rotation_angle(self.current.rotation, self.target.rotation) <= SETTLE_EPSILON
                && self.current.rect == self.target.rect)
    }

    /// Whether the displayed correction is the identity (resting camera).
    pub fn is_at_rest(&self) -> bool {
        let rest = Correction::default();
        self.current.focus_shift == rest.focus_shift
            && rotation_angle(self.current.rotation, rest.rotation) <= SETTLE_EPSILON
            && self.current.rect == rest.rect
    }

    /// Whether the current target widens the frustum (`zoom_out` timing)
    /// relative to the currently displayed correction.
    pub fn is_expanding(&self) -> bool {
        self.target.rect[2] > self.current.rect[2] || self.target.rect[3] > self.current.rect[3]
    }

    pub fn target(&mut self, base: Frame, fitted: Frame, focus: Vec3) {
        let reference_focus = local_focus(base, focus);
        let target_focus = local_focus(fitted, focus);
        let reference_depth = depth(reference_focus);
        let ratio = depth(target_focus) / reference_depth;
        self.target = Correction {
            focus_shift: (target_focus - reference_focus) / reference_depth,
            rotation: base.transform.rotation.inverse() * fitted.transform.rotation,
            rect: [
                (fitted.rect[0] * ratio - base.rect[0]) / base.rect[2],
                (fitted.rect[1] * ratio - base.rect[1]) / base.rect[3],
                fitted.rect[2] * ratio / base.rect[2],
                fitted.rect[3] * ratio / base.rect[3],
            ],
        };
    }

    pub fn advance(&mut self, dt: f32, zoom_in: f32, zoom_out: f32) {
        self.advance_with_rotation_decay(dt, zoom_in, zoom_out, None);
    }

    /// Advance the projection correction toward `target`. When `rotation_decay`
    /// is `Some(seconds)`, rotation uses that decay time (honoring
    /// `[effects.camera] decay`) while focus shift and lens rect keep
    /// `zoom_in` / `zoom_out`.
    pub fn advance_with_rotation_decay(
        &mut self,
        dt: f32,
        zoom_in: f32,
        zoom_out: f32,
        rotation_decay: Option<f32>,
    ) {
        if self.interrupted {
            return;
        }
        let dt = dt.clamp(0.0, 0.25);
        let expanding = self.is_expanding();
        let weight = decay_step(
            0.0,
            1.0,
            dt,
            if expanding { zoom_out } else { zoom_in },
        );
        let rot_weight = rotation_decay.map_or(weight, |decay| decay_step(0.0, 1.0, dt, decay));
        let previous = self.current;
        self.current.focus_shift = self.current.focus_shift.lerp(self.target.focus_shift, weight);
        self.current.rotation = self
            .current
            .rotation
            .slerp(self.target.rotation, rot_weight)
            .normalize();
        for (current, target) in self.current.rect.iter_mut().zip(self.target.rect) {
            *current += (target - *current) * weight;
        }
        // Finish below visual precision. An asymptotic pose keeps changing
        // depth-plane uniforms after the eye can no longer see any motion,
        // preventing render-on-demand clients from returning to sleep.
        //
        // Focus shift and rect snap together, so the flat 2D canvas pose they
        // encode stays consistent. A component f32 has stalled counts as done:
        // otherwise a stalled rect kept the snap from firing while the focus
        // shift crept toward zero for seconds after typing.
        let focus_settled = [
            (previous.focus_shift.x, self.current.focus_shift.x, self.target.focus_shift.x),
            (previous.focus_shift.y, self.current.focus_shift.y, self.target.focus_shift.y),
            (previous.focus_shift.z, self.current.focus_shift.z, self.target.focus_shift.z),
        ]
        .into_iter()
        .all(|(prev, curr, target)| component_settled(prev, curr, target, weight));
        if focus_settled
            && (0..4).all(|i| {
                component_settled(
                    previous.rect[i],
                    self.current.rect[i],
                    self.target.rect[i],
                    weight,
                )
            })
        {
            self.current.focus_shift = self.target.focus_shift;
            self.current.rect = self.target.rect;
        }
        // The same rule for the rotation, measured exactly: done below visual
        // precision, or once rounding leaves it under half the step the ease
        // asked for while close.
        let turn_remaining = rotation_angle(self.current.rotation, self.target.rotation);
        let turn_asked = rotation_angle(previous.rotation, self.target.rotation) * rot_weight;
        let turn_stalled = rot_weight > 0.0
            && rotation_angle(previous.rotation, self.current.rotation) < 0.5 * turn_asked
            && turn_remaining <= STALL_EPSILON;
        if turn_remaining <= SETTLE_EPSILON || turn_stalled {
            self.current.rotation = self.target.rotation;
        }
    }

    /// Re-express the displayed correction against a new `base`, so that it
    /// displays `displayed` (the exact inverse of [`Self::apply`]). The target
    /// waits for the next retarget.
    pub fn rebase(&mut self, base: Frame, displayed: Frame, focus: Vec3) {
        let target = self.target;
        self.target(base, displayed, focus);
        self.current = std::mem::replace(&mut self.target, target);
    }

    pub fn apply(&self, base: Frame, focus: Vec3) -> Frame {
        let c = self.current;
        let reference_focus = local_focus(base, focus);
        let reference_depth = depth(reference_focus);
        let corrected_focus = reference_focus + c.focus_shift * reference_depth;
        // Recover the eye that sees the focus at these camera-space coordinates.
        // Express the move relative to the base eye so identity is an exact no-op.
        let mut result = Frame {
            transform: Pose {
                translation: base.transform.translation
                    + base.transform.rotation * (reference_focus - c.rotation * corrected_focus),
                rotation: base.transform.rotation * c.rotation,
            },
            rect: [
                base.rect[0] + c.rect[0] * base.rect[2],
                base.rect[1] + c.rect[1] * base.rect[3],
                base.rect[2] * c.rect[2],
                base.rect[3] * c.rect[3],
            ],
        };
        let ratio = reference_depth / depth(corrected_focus);
        for coordinate in &mut result.rect {
            *coordinate *= ratio;
        }
        result
    }

    /// Target, advance, and sample a flat canvas destination in one
    /// step::project` order (retarget -> advance -> apply).
    #[allow(clippy::too_many_arguments)]
    pub fn project_flat(
        &mut self,
        size: Vec2,
        zoom: f32,
        offset: Vec2,
        tilt: Vec2,
        dt: f32,
        zoom_in: f32,
        zoom_out: f32,
        tilt_decay: Option<f32>,
    ) -> FlatCanvasPose {
        let size = size.max(Vec2::ONE);
        let zoom = zoom.max(0.01);
        let center = (size * 0.5 - offset) / zoom;
        let pan = center / size - Vec2::splat(0.5);
        let inv_zoom = 1.0 / zoom;
        // Exact equivalent of `self.target(flat_reference_frame(), flat_target_frame(...), Vec3::ZERO)`
        // without quaternion round-trip ULP drift on `rect[2..4]`.
        self.target = Correction {
            focus_shift: Vec3::new(-pan.x, -pan.y, 0.0),
            rotation: tilt_to_quat(tilt),
            rect: [
                0.5 * (1.0 - inv_zoom),
                0.5 * (1.0 - inv_zoom),
                inv_zoom,
                inv_zoom,
            ],
        };
        self.advance_with_rotation_decay(dt, zoom_in, zoom_out, tilt_decay);
        flat_frame_to_canvas(size, self.apply(flat_reference_frame(), Vec3::ZERO))
    }
}

/// Shared flat-camera easing for Flat 2D and Flat 3D over [`AdaptiveProjection`].
///
/// - **Flat 2D (`project_2d`)**: eases 2D canvas `(zoom, offset)` in lens space.
/// - **Flat 3D (`project_3d`)**: drives a single authoritative 3D
///   [`AdaptiveProjection`] relative to the live dock-shifted manual navigation
///   frame, extracts a crisp 2D canvas `(zoom, offset)` for text rasterization,
///   and returns the exact residual 3D wall [`Frame`] via
///   [`flat_residual_wall`].
pub struct FlatAdaptiveProjection {
    canvas: AdaptiveProjection,
    wall: AdaptiveProjection,
    nav_scale: f32,
    nav_offset: Vec2,
    canvas_scale: f32,
    canvas_offset: Vec2,
    flat_3d: bool,
    saddle_limit: f32,
    near: f32,
    /// Whether the last `project_3d` drew the crisp canvas: the gap that
    /// keeps it is FLAT_CANVAS_EXIT_PX, the gap that starts it ENTER.
    crisp: bool,
    /// The wall point the 3D correction pivots on: the canvas centre, moved
    /// with the content by each navigation rebase. A fixed pivot would ease
    /// a rebased lean along another path than the same view without the
    /// dock change.
    focus: Vec3,
}

impl Default for FlatAdaptiveProjection {
    fn default() -> Self {
        Self {
            canvas: AdaptiveProjection::default(),
            wall: AdaptiveProjection::default(),
            nav_scale: 1.0,
            nav_offset: Vec2::ZERO,
            canvas_scale: 1.0,
            canvas_offset: Vec2::ZERO,
            flat_3d: false,
            saddle_limit: f32::INFINITY,
            near: 0.05,
            crisp: false,
            focus: Vec3::ZERO,
        }
    }
}

impl FlatAdaptiveProjection {
    pub fn interrupt(&mut self) {
        self.canvas.interrupt();
        self.wall.interrupt();
    }

    pub fn take_over_navigation(&mut self) -> bool {
        let canvas = self.canvas.take_over_navigation();
        let wall = self.wall.take_over_navigation();
        self.flat_3d = false;
        self.crisp = false;
        self.nav_scale = 1.0;
        self.nav_offset = Vec2::ZERO;
        self.canvas_scale = 1.0;
        self.canvas_offset = Vec2::ZERO;
        self.focus = Vec3::ZERO;
        canvas || wall
    }

    pub fn resume(&mut self) {
        self.canvas.resume();
        self.wall.resume();
    }

    pub fn is_interrupted(&self) -> bool {
        self.canvas.is_interrupted() || self.wall.is_interrupted()
    }

    pub fn is_at_rest(&self) -> bool {
        self.canvas.is_at_rest() && self.wall.is_at_rest()
    }

    /// Retarget, advance, and sample the Flat 2D canvas pose in one step.
    #[allow(clippy::too_many_arguments)]
    pub fn project_2d(
        &mut self,
        size: Vec2,
        zoom: f32,
        offset: Vec2,
        dt: f32,
        zoom_in: f32,
        zoom_out: f32,
    ) -> FlatCanvasPose {
        self.wall.current = Correction::default();
        self.wall.target = Correction::default();
        self.flat_3d = false;
        self.crisp = false;
        self.nav_scale = 1.0;
        self.nav_offset = Vec2::ZERO;
        self.canvas_scale = 1.0;
        self.canvas_offset = Vec2::ZERO;
        self.focus = Vec3::ZERO;
        self.canvas
            .project_flat(size, zoom, offset, Vec2::ZERO, dt, zoom_in, zoom_out, None)
    }

    /// Retarget, advance, and sample Flat 3D using a single authoritative 3D
    /// [`AdaptiveProjection`] (`TerminalWorld._camera_fx_frame`) split into a
    /// crisp 2D canvas pose (`zoom`, `offset` relative to `(nav_scale, nav_offset)`)
    /// plus a residual 3D wall frame retrieved via [`Self::wall_frame`].
    /// The pose starts at the midpoint scale and shrinks only as far as
    /// [`flat_covering_canvas`] needs to cover a lean's receding edge.
    #[allow(clippy::too_many_arguments)]
    pub fn project_3d(
        &mut self,
        size: Vec2,
        dock_shift: Vec2,
        nav_scale: f32,
        nav_offset: Vec2,
        target: Option<Flat3dTarget<'_>>,
        dt: f32,
        zoom_in: f32,
        zoom_out: f32,
        tilt_decay: Option<f32>,
    ) -> FlatCanvasPose {
        let goal = target.map(|goal| (flat_goal_frame(size, dock_shift, &goal), goal.near));
        self.project_3d_frame(size, dock_shift, nav_scale, nav_offset, goal, dt, zoom_in, zoom_out, tilt_decay)
    }

    /// [`Self::project_3d`] toward a destination frame already made
    /// ([`flat_goal_frame`]) with its near plane: a frame kept across a
    /// navigation rebase ([`flat_navigation_rebased`]).
    #[allow(clippy::too_many_arguments)]
    pub fn project_3d_frame(
        &mut self,
        size: Vec2,
        dock_shift: Vec2,
        nav_scale: f32,
        nav_offset: Vec2,
        goal: Option<(Frame, f32)>,
        dt: f32,
        zoom_in: f32,
        zoom_out: f32,
        tilt_decay: Option<f32>,
    ) -> FlatCanvasPose {
        let size = size.max(Vec2::ONE);
        let nav_scale = nav_scale.max(0.01);
        let near = goal.map_or(self.near.max(0.001), |(_, near)| near.max(0.001));
        let base = crate::sheet_projection::flat_base_frame(size, dock_shift);
        let reference = flat_navigation_frame(base, size, nav_scale, nav_offset);
        let fitted = goal.map_or(reference, |(frame, _)| frame);

        self.wall.target(reference, fitted, self.focus);
        self.wall
            .advance_with_rotation_decay(dt, zoom_in, zoom_out, tilt_decay);
        self.canvas.current = Correction::default();
        self.canvas.target = Correction::default();
        self.flat_3d = true;
        self.nav_scale = nav_scale;
        self.nav_offset = nav_offset;
        self.near = near;

        if self.wall.is_at_rest() {
            self.canvas_scale = nav_scale;
            self.canvas_offset = nav_offset;
            self.crisp = false;
            return FlatCanvasPose::default();
        }

        let displayed = self.wall.apply(reference, self.focus);
        let (canvas_scale, canvas_offset) =
            flat_takeover_navigation(displayed, size, dock_shift, near)
                .unwrap_or((nav_scale, nav_offset));
        self.fit_canvas(displayed, size, dock_shift, canvas_scale, canvas_offset)
    }

    /// Split the typing controller's already eased pose into a canvas and
    /// residual wall without running the adaptive clock a second time.
    pub fn set_3d_pose(
        &mut self,
        size: Vec2,
        dock_shift: Vec2,
        nav_scale: f32,
        nav_offset: Vec2,
        pose: FlatCanvasPose,
        near: f32,
    ) -> FlatCanvasPose {
        let size = size.max(Vec2::ONE);
        let scale = (nav_scale * pose.zoom).max(0.001);
        let offset = nav_offset * pose.zoom + pose.offset;
        let base = crate::sheet_projection::flat_base_frame(size, dock_shift);
        let reference = flat_navigation_frame(base, size, nav_scale, nav_offset);
        let lean = crate::sheet_projection::lean_frame_shifted(size, pose.tilt, dock_shift);
        // Invert the canvas transform to recover the same camera in workspace coordinates.
        let displayed = flat_residual_wall(lean, size, scale.recip(), -offset / scale);
        *self = Self {
            nav_scale,
            nav_offset,
            flat_3d: true,
            near,
            ..Self::default()
        };
        self.wall.rebase(reference, displayed, self.focus);
        self.wall.target = self.wall.current;
        self.fit_canvas(displayed, size, dock_shift, scale, offset)
    }

    fn fit_canvas(
        &mut self, displayed: Frame, size: Vec2, dock_shift: Vec2, canvas_scale: f32, canvas_offset: Vec2,
    ) -> FlatCanvasPose {
        let nav_scale = self.nav_scale;
        let nav_offset = self.nav_offset;
        let (canvas_scale, canvas_offset) = flat_covering_canvas(
            displayed,
            size,
            canvas_scale,
            canvas_offset,
            FLAT_CANVAS_MIN_RATIO,
        );
        self.canvas_scale = canvas_scale;
        self.canvas_offset = canvas_offset;
        // Measured afresh every frame on this frame's size, docks and
        // navigation; only the band depends on the previous frame.
        let residual = flat_residual_wall(displayed, size, canvas_scale, canvas_offset);
        self.crisp = self.crisp_gap(residual, size, dock_shift) <= self.crisp_band();

        let rel_zoom = (canvas_scale / nav_scale).max(0.01);
        let rel_offset = canvas_offset - nav_offset * rel_zoom;
        // The crisp canvas is drawn unleaned: frontends fall back to a lean of
        // this tilt when `wall_frame` is None, and the leftover lean would put
        // the canvas on a third frame, neither the wall nor the base.
        let tilt = if self.crisp {
            Vec2::ZERO
        } else {
            quat_to_tilt(displayed.transform.rotation)
        };
        FlatCanvasPose {
            zoom: rel_zoom,
            offset: rel_offset,
            tilt,
        }
    }

    /// Use the same bend for drawing and hit testing as for the texture fit.
    pub fn fitted_curvature(&self, requested: f32) -> f32 {
        requested.clamp(-self.saddle_limit, self.saddle_limit)
    }

    /// Reserve texture space for the saddle after the planar camera fit.
    /// Call once after projecting a Flat 3D frame. The shader undoes the
    /// relative canvas transform before bending and reapplies it afterwards.
    pub fn cover_saddle(&mut self, size: Vec2, pose: FlatCanvasPose, curvature: f32) -> FlatCanvasPose {
        self.saddle_limit = f32::INFINITY;
        if !self.flat_3d || curvature.abs() < 1e-6 {
            return pose;
        }
        let size = size.max(Vec2::ONE);
        let center = size * 0.5;
        // On each side of the silhouette the inverse saddle is monotone
        // along each axis. Check the four corners of the planar texture.
        let coverage = |bend| {
            let mut extent = center;
            for corner in [Vec2::ZERO, size * Vec2::X, size * Vec2::Y, size] {
                let sheet = (corner - pose.offset) / pose.zoom;
                let source = crate::sheet_projection::saddle_unproject(sheet, size, bend)?;
                extent = extent.max((source * pose.zoom + pose.offset - center).abs());
            }
            let ratio = (center / extent).min_element();
            (ratio >= FLAT_CANVAS_MIN_RATIO).then_some(ratio)
        };
        let ratio = coverage(curvature).unwrap_or_else(|| {
            // Far from the saddle center a ray can miss the sheet entirely.
            // Keep the strongest bend that still fits the texture budget.
            let (mut low, mut high, mut fit) = (0., curvature, 1.);
            for _ in 0..16 {
                let mid = (low + high) * 0.5;
                if let Some(ratio) = coverage(mid) {
                    low = mid;
                    fit = ratio;
                } else {
                    high = mid;
                }
            }
            self.saddle_limit = low.abs();
            fit
        });
        self.canvas_scale *= ratio;
        self.canvas_offset = center + (self.canvas_offset - center) * ratio;
        FlatCanvasPose {
            zoom: pose.zoom * ratio,
            offset: center + (pose.offset - center) * ratio,
            ..pose
        }
    }

    /// Navigation changed while the view on screen stayed: a dock change
    /// rebased it, so the content moved on the canvas by the inverse of that
    /// change (`c1 = (s0 c0 + o0 - o1) / s1`). The displayed camera moves with
    /// the content and its correction is re-expressed against the new
    /// navigation frame. The correction alone would keep its lean pivoting on
    /// the canvas centre, which the content left: the leaning sheet would
    /// jump by about r·θ·d/D for one frame before easing on. The pivot moves
    /// with the content as well, so a goal rebased the same way
    /// ([`flat_navigation_rebased`]) eases on along the path the view would
    /// have taken without the dock change.
    pub fn rebase_navigation(&mut self, size: Vec2, dock_shift: Vec2, nav_scale: f32, nav_offset: Vec2) {
        let nav_scale = nav_scale.max(0.01);
        if !self.flat_3d || (nav_scale == self.nav_scale && nav_offset == self.nav_offset) {
            return;
        }
        let size = size.max(Vec2::ONE);
        let (from, to) = ((self.nav_scale, self.nav_offset), (nav_scale, nav_offset));
        let focus = flat_navigation_rebased_point(self.focus, size, from, to);
        if !self.wall.is_at_rest() {
            let base = crate::sheet_projection::flat_base_frame(size, dock_shift);
            let displayed = self.wall.apply(flat_navigation_frame(base, size, from.0, from.1), self.focus);
            let moved = flat_navigation_rebased(displayed, size, from, to);
            self.wall.rebase(flat_navigation_frame(base, size, nav_scale, nav_offset), moved, focus);
        }
        self.focus = focus;
        self.nav_scale = nav_scale;
        self.nav_offset = nav_offset;
    }

    /// Authoritative displayed 3D camera [`Frame`] on the un-navigated sheet
    /// (`G`) applied onto the live `dock_shift`, or `None` when inactive/at rest.
    pub fn displayed_frame(&self, size: Vec2, dock_shift: Vec2) -> Option<Frame> {
        if !self.flat_3d || self.wall.is_at_rest() {
            return None;
        }
        let size = size.max(Vec2::ONE);
        let base = crate::sheet_projection::flat_base_frame(size, dock_shift);
        let reference = flat_navigation_frame(base, size, self.nav_scale, self.nav_offset);
        Some(self.wall.apply(reference, self.focus))
    }

    /// Manual 2D navigation `(scale, offset)` matching the displayed Flat 3D
    /// frame at the window midpoint (`WorkspaceView._take_over_adaptive_navigation`),
    /// or `None` when the canvas already matches manual navigation.
    pub fn takeover_navigation(&self, size: Vec2, dock_shift: Vec2) -> Option<(f32, Vec2)> {
        // Saddle padding changes texture scale even when the camera is still.
        if self.flat_3d && self.wall.is_at_rest() && self.canvas_scale != self.nav_scale {
            return Some((self.nav_scale, self.nav_offset));
        }
        let displayed = self.displayed_frame(size, dock_shift)?;
        flat_takeover_navigation(displayed, size, dock_shift, self.near.max(0.001))
    }

    /// Residual 3D wall [`Frame`] for the painted 2D canvas applied onto the
    /// live `dock_shift`, or `None` when at rest or indistinguishable from the
    /// fronto-parallel base frame.
    pub fn wall_frame(&self, size: Vec2, dock_shift: Vec2) -> Option<Frame> {
        let size = size.max(Vec2::ONE);
        // Curvature can outlast camera motion. Keep the residual scale
        // while the saddle still needs texture space around the viewport.
        let displayed = self.displayed_frame(size, dock_shift).or_else(|| {
            (self.flat_3d && self.canvas_scale != self.nav_scale).then(|| {
                let base = crate::sheet_projection::flat_base_frame(size, dock_shift);
                flat_navigation_frame(base, size, self.nav_scale, self.nav_offset)
            })
        })?;
        let residual = flat_residual_wall(displayed, size, self.canvas_scale, self.canvas_offset);
        (self.crisp_gap(residual, size, dock_shift) > self.crisp_band()).then_some(residual)
    }

    /// How far `residual` puts the sheet's corners from the fronto-parallel
    /// frame, in window pixels.
    fn crisp_gap(&self, residual: Frame, size: Vec2, dock_shift: Vec2) -> f32 {
        let base = crate::sheet_projection::flat_base_frame(size, dock_shift);
        flat_wall_gap(residual, base, size, self.near.max(0.001))
    }

    /// The gap the crisp canvas may show: wider once it is showing.
    fn crisp_band(&self) -> f32 {
        if self.crisp {
            FLAT_CANVAS_EXIT_PX
        } else {
            FLAT_CANVAS_ENTER_PX
        }
    }
}

#[cfg(test)]
mod flat_projection_tests {
    use super::*;

    const SIZE: Vec2 = Vec2::new(1600.0, 958.0);

    #[test]
    fn typing_after_zoom_out_leaves_room_for_lean_and_returns_to_navigation() {
        for scale in [0.5, 0.8, 1.5] {
            let offset = Vec2::new(130., -65.);
            let bounds = [0., 0., SIZE.x, SIZE.y];
            let extent = if scale > 1. { SIZE * 0.5 } else { SIZE };
            let points = [Vec2::ZERO, Vec2::X, Vec2::Y, Vec2::ONE]
                .map(|uv| crate::sheet_projection::wall_point(SIZE, uv * extent));
            let (center, zoom) = navigated_typing_fit(
                SIZE, bounds, [0., 0., extent.x, extent.y], Vec2::ZERO, 3., 1., (scale, offset),
            );
            assert!(center.distance(extent * 0.5) < 0.001);
            assert!((zoom * extent.x / SIZE.x - 0.9).abs() < 0.001);
            let mut follow = crate::typing_camera::TypingCamera::default();
            follow.configure(Vec2::splat(0.7), 1.);
            follow.unbounded_pan = true;
            follow.was_typing = true;
            follow.follow_rect = Some([offset.x, offset.y, extent.x * scale, extent.y * scale]);
            let cursor = offset + extent * scale * 0.75;
            let tilt = follow.framing_tilt(cursor, SIZE, zoom / scale, 0.15);
            assert_eq!(follow.framing_tilt(cursor, SIZE, zoom / scale, 0.), Vec2::ZERO);
            let mut projection = FlatAdaptiveProjection::default();
            let mut pose = FlatCanvasPose::default();
            for tick in 0..240 {
                let target = (tick < 90).then_some(Flat3dTarget {
                    center,
                    zoom,
                    tilt,
                    content_points: &points,
                    visible: [0., 0., 1., 1.],
                    near: 0.05,
                });
                pose = projection.project_3d(
                    SIZE, Vec2::ZERO, scale, offset, target, 1. / 60., 0.8, 0.5, None,
                );
                if tick == 89 {
                    assert!(pose.tilt.length() > 0.01, "{scale}: {:?}", pose.tilt);
                }
            }
            assert_eq!(pose.tilt, Vec2::ZERO);
            assert!((pose.zoom - 1.).abs() < 0.001);
            assert!(pose.offset.length() < 0.1);
        }
    }

    /// A navigated Flat 3D view leans while typing; Cmd+B rebases its
    /// navigation so the content stays on screen while it moves on the
    /// canvas. Rebased, the leaning camera shows every content point where it
    /// was. Without it the lean pivots on the canvas centre the content left.
    #[test]
    fn a_navigation_rebase_keeps_a_leaning_camera_on_the_content() {
        let (s0, o0) = (0.5, Vec2::new(180.0, 90.0));
        let lean = |projection: &mut FlatAdaptiveProjection| {
            let target = Flat3dTarget {
                center: (SIZE * 0.5 - o0) / s0 + Vec2::new(90.0, 40.0),
                zoom: s0 * 1.1,
                tilt: Vec2::new(0.06, -0.04),
                content_points: &[],
                visible: [0.0, 0.0, 1.0, 1.0],
                near: 0.05,
            };
            for _ in 0..90 {
                projection.project_3d(SIZE, Vec2::ZERO, s0, o0, Some(target), 1.0 / 60.0, 10.0, 1.5, Some(0.5));
            }
        };
        let content = [Vec2::new(300.0, 250.0), Vec2::new(1400.0, 180.0), Vec2::new(800.0, 820.0), Vec2::new(-200.0, 600.0)];
        // The docks hiding moves the content 308 px left on the canvas; a
        // zoom change rebases scale as well.
        for (s1, o1) in [(s0, o0 + Vec2::new(s0 * 308.0, 0.0)), (s0 * 1.2, Vec2::new(40.0, 120.0))] {
            let moved = |c: Vec2| (c * s0 + o0 - o1) / s1;
            let (mut rebased, mut stale) = (FlatAdaptiveProjection::default(), FlatAdaptiveProjection::default());
            lean(&mut rebased);
            lean(&mut stale);
            let before = rebased.displayed_frame(SIZE, Vec2::ZERO).expect("leaning");
            assert!(quat_to_tilt(before.transform.rotation).length() > 0.03, "the camera leans");
            let screen = |frame: Frame, c: Vec2| flat_screen_point(frame, SIZE, c, 0.05).expect("in front");

            rebased.rebase_navigation(SIZE, Vec2::ZERO, s1, o1);
            let after = rebased.displayed_frame(SIZE, Vec2::ZERO).expect("still leaning");
            // The navigation change alone: the next frame's retarget, no time.
            stale.project_3d(SIZE, Vec2::ZERO, s1, o1, None, 0.0, 10.0, 1.5, Some(0.5));
            let jumped = stale.displayed_frame(SIZE, Vec2::ZERO).expect("still leaning");
            let mut jump = 0.0f32;
            for c in content {
                let (was, now) = (screen(before, c), screen(after, moved(c)));
                assert!(was.distance(now) < 0.05, "{s1} {o1}: {c} moved from {was} to {now}");
                jump = jump.max(was.distance(screen(jumped, moved(c))));
            }
            assert!(jump > 1.0, "{s1} {o1}: without the rebase the content moves {jump} px");
            // The correction keeps easing from where it is.
            rebased.project_3d(SIZE, Vec2::ZERO, s1, o1, None, 1.0 / 60.0, 10.0, 1.5, Some(0.5));
            let eased = rebased.displayed_frame(SIZE, Vec2::ZERO).expect("easing back");
            assert_ne!(eased, after, "it eases on");
        }
    }

    /// Typing while navigated, Cmd+B rebases navigation mid-ease. With the
    /// kept goal frame rebased as well, each frame shows every content point
    /// where the same view without the dock change shows it, while the zoom
    /// and lean still ease. A goal kept unrebased strays.
    #[test]
    fn a_rebased_goal_eases_on_as_if_the_docks_never_moved() {
        let (s0, o0) = (0.5, Vec2::new(180.0, 90.0));
        let goal = flat_goal_frame(
            SIZE,
            Vec2::ZERO,
            &Flat3dTarget {
                center: (SIZE * 0.5 - o0) / s0 + Vec2::new(90.0, 40.0),
                zoom: s0 * 1.1,
                tilt: Vec2::new(0.06, -0.04),
                content_points: &[],
                visible: [0.0, 0.0, 1.0, 1.0],
                near: 0.05,
            },
        );
        let content = [Vec2::new(300.0, 250.0), Vec2::new(1400.0, 180.0), Vec2::new(800.0, 820.0), Vec2::new(-200.0, 600.0)];
        let screen = |frame: Frame, c: Vec2| flat_screen_point(frame, SIZE, c, 0.05).expect("in front");
        let step = |projection: &mut FlatAdaptiveProjection, nav: (f32, Vec2), goal: Frame| {
            projection.project_3d_frame(SIZE, Vec2::ZERO, nav.0, nav.1, Some((goal, 0.05)), 1.0 / 60.0, 10.0, 1.5, Some(0.5));
            projection.displayed_frame(SIZE, Vec2::ZERO).expect("easing")
        };
        for to in [(s0, o0 + Vec2::new(s0 * 308.0, 0.0)), (s0 * 1.2, Vec2::new(40.0, 120.0))] {
            let moved = |c: Vec2| (c * s0 + o0 - to.1) / to.0;
            let mut steady = FlatAdaptiveProjection::default();
            let (mut rebased, mut stale) = (FlatAdaptiveProjection::default(), FlatAdaptiveProjection::default());
            let (mut nav, mut kept) = ((s0, o0), goal);
            let (mut worst, mut strayed, mut eased) = (0.0f32, 0.0f32, 0.0f32);
            let mut first = None;
            for frame in 0..150 {
                if frame == 30 {
                    rebased.rebase_navigation(SIZE, Vec2::ZERO, to.0, to.1);
                    stale.rebase_navigation(SIZE, Vec2::ZERO, to.0, to.1);
                    kept = flat_navigation_rebased(goal, SIZE, nav, to);
                    nav = to;
                }
                let want = step(&mut steady, (s0, o0), goal);
                let got = step(&mut rebased, nav, kept);
                let off = step(&mut stale, nav, goal);
                let place = |c: Vec2| if frame >= 30 { moved(c) } else { c };
                for c in content {
                    worst = worst.max(screen(want, c).distance(screen(got, place(c))));
                    strayed = strayed.max(screen(want, c).distance(screen(off, place(c))));
                }
                let at = screen(want, content[0]);
                eased = eased.max(first.get_or_insert(at).distance(at));
            }
            assert!(worst < 0.05, "{to:?}: the rebased view strays {worst} px");
            assert!(strayed > 1.0, "{to:?}: an unrebased goal strays only {strayed} px");
            assert!(eased > 1.0, "{to:?}: the view eases ({eased} px)");
        }
    }

    /// The leaning goal both rebase tests aim at, for navigation `(s0, o0)`.
    fn leaning_goal(s0: f32, o0: Vec2) -> Frame {
        flat_goal_frame(
            SIZE,
            Vec2::ZERO,
            &Flat3dTarget {
                center: (SIZE * 0.5 - o0) / s0 + Vec2::new(90.0, 40.0),
                zoom: s0 * 1.1,
                tilt: Vec2::new(0.06, -0.04),
                content_points: &[],
                visible: [0.0, 0.0, 1.0, 1.0],
                near: 0.05,
            },
        )
    }

    /// A wall-space length: the sheet's diagonal.
    fn reach() -> f32 {
        crate::sheet_projection::wall_point(SIZE, SIZE).distance(crate::sheet_projection::wall_point(SIZE, Vec2::ZERO))
    }

    /// 100 Cmd+B toggles mid-ease, there and back, each rebasing navigation
    /// and the kept goal: every frame matches the run without them, and back
    /// at the first navigation the pivot and goal are where they began.
    #[test]
    fn a_hundred_rebases_there_and_back_leave_no_drift() {
        let (s0, o0) = (0.5, Vec2::new(180.0, 90.0));
        let there = (s0 * 1.05, o0 + Vec2::new(s0 * 308.0, s0 * 36.0));
        let goal = leaning_goal(s0, o0);
        let content = [Vec2::new(300.0, 250.0), Vec2::new(1400.0, 180.0), Vec2::new(800.0, 820.0), Vec2::new(-200.0, 600.0)];
        let screen = |frame: Frame, c: Vec2| flat_screen_point(frame, SIZE, c, 0.05).expect("in front");
        let (mut steady, mut toggled) = (FlatAdaptiveProjection::default(), FlatAdaptiveProjection::default());
        let (mut nav, mut kept) = ((s0, o0), goal);
        let mut worst = 0.0f32;
        for frame in 0..400 {
            if frame % 2 == 1 && frame < 200 {
                let to = if nav == (s0, o0) { there } else { (s0, o0) };
                toggled.rebase_navigation(SIZE, Vec2::ZERO, to.0, to.1);
                kept = flat_navigation_rebased(kept, SIZE, nav, to);
                nav = to;
            }
            steady.project_3d_frame(SIZE, Vec2::ZERO, s0, o0, Some((goal, 0.05)), 1.0 / 60.0, 10.0, 1.5, Some(0.5));
            toggled.project_3d_frame(SIZE, Vec2::ZERO, nav.0, nav.1, Some((kept, 0.05)), 1.0 / 60.0, 10.0, 1.5, Some(0.5));
            let want = steady.displayed_frame(SIZE, Vec2::ZERO).expect("easing");
            let got = toggled.displayed_frame(SIZE, Vec2::ZERO).expect("easing");
            let place = |c: Vec2| (c * s0 + o0 - nav.1) / nav.0;
            for c in content {
                worst = worst.max(screen(want, c).distance(screen(got, place(c))));
            }
        }
        assert_eq!(nav, (s0, o0), "100 toggles end where they began");
        // f32 rounding of 100 rebases; Rule 17 allows 1 px.
        assert!(worst < 0.1, "100 toggles stray {worst} px");
        let drift = toggled.focus.length().max(kept.transform.translation.distance(goal.transform.translation));
        assert!(drift < 1e-4 * reach(), "the pivot or goal drifted {drift}");
    }

    /// Rebases at rest (typing ended, or a camera that never moved) leave it
    /// at rest. A fresh goal after an odd number of them, its pivot moved
    /// with the content, lands where a fresh camera's does.
    #[test]
    fn rebases_at_rest_leave_the_resting_camera_alone() {
        let (s0, o0) = (0.5, Vec2::new(180.0, 90.0));
        let there = (s0 * 1.05, o0 + Vec2::new(s0 * 308.0, s0 * 36.0));
        let mut rested = FlatAdaptiveProjection::default();
        rested.project_3d_frame(SIZE, Vec2::ZERO, s0, o0, None, 1.0 / 60.0, 10.0, 1.5, None);
        let mut nav = (s0, o0);
        for toggle in 0..101 {
            nav = if toggle % 2 == 0 { there } else { (s0, o0) };
            rested.rebase_navigation(SIZE, Vec2::ZERO, nav.0, nav.1);
            let pose = rested.project_3d_frame(SIZE, Vec2::ZERO, nav.0, nav.1, None, 1.0 / 60.0, 10.0, 1.5, None);
            assert_eq!(pose, FlatCanvasPose::default(), "toggle {toggle}");
            assert!(rested.is_at_rest() && rested.displayed_frame(SIZE, Vec2::ZERO).is_none(), "toggle {toggle}");
        }
        assert_eq!(nav, there);
        assert!(rested.focus.length() > 1e-3 * reach(), "the pivot moved with the content");
        let goal = leaning_goal(nav.0, nav.1);
        let mut fresh = FlatAdaptiveProjection::default();
        for _ in 0..600 {
            for projection in [&mut fresh, &mut rested] {
                projection.project_3d_frame(SIZE, Vec2::ZERO, nav.0, nav.1, Some((goal, 0.05)), 1.0 / 60.0, 0.2, 0.2, Some(0.1));
            }
        }
        let (a, b) = (fresh.displayed_frame(SIZE, Vec2::ZERO).expect("leaning"), rested.displayed_frame(SIZE, Vec2::ZERO).expect("leaning"));
        for c in [Vec2::new(300.0, 250.0), Vec2::new(1400.0, 180.0), Vec2::new(800.0, 820.0)] {
            let (p, q) = (flat_screen_point(a, SIZE, c, 0.05).unwrap(), flat_screen_point(b, SIZE, c, 0.05).unwrap());
            assert!(p.distance(q) < 0.05, "{c}: {p} vs {q}");
        }
    }

    #[test]
    fn a_navigation_rebase_at_rest_or_in_2d_changes_nothing() {
        let mut flat = FlatAdaptiveProjection::default();
        flat.project_2d(SIZE, 1.1, Vec2::new(20.0, 0.0), 1.0 / 60.0, 10.0, 1.5);
        flat.rebase_navigation(SIZE, Vec2::ZERO, 0.5, Vec2::new(30.0, 0.0));
        assert_eq!(flat.nav_scale, 1.0, "a 2D canvas pose is relative to navigation already");
        let mut rest = FlatAdaptiveProjection::default();
        rest.project_3d(SIZE, Vec2::ZERO, 0.5, Vec2::ZERO, None, 1.0 / 60.0, 10.0, 1.5, None);
        rest.rebase_navigation(SIZE, Vec2::ZERO, 0.6, Vec2::new(30.0, 0.0));
        assert!(rest.is_at_rest() && rest.displayed_frame(SIZE, Vec2::ZERO).is_none());
        assert_eq!((rest.nav_scale, rest.nav_offset), (0.6, Vec2::new(30.0, 0.0)));
    }

    #[test]
    fn eases_zoom_offset_and_optional_tilt_decay_through_core_projection() {
        let target_offset = Vec2::new(-100.0, -50.0);
        let target_tilt = Vec2::new(0.06, -0.03);
        let mut proj = AdaptiveProjection::default();
        let step = proj.project_flat(SIZE, 2.0, target_offset, target_tilt, 0.05, 10.0, 1.5, None);
        let w = 1.0 - (-10.0f32 * 0.05 / 10.0).exp2();
        let expected_zoom = 1.0 / (1.0 + (0.5 - 1.0) * w);
        assert!((step.zoom - expected_zoom).abs() < 1e-5);
        assert!((step.tilt - Vec2::ZERO.lerp(target_tilt, w)).length() < 1e-4);

        // `[effects.camera] decay` drives rotation only while zoom/pan keep `zoom_in`.
        let mut decayed = AdaptiveProjection::default();
        let d_step =
            decayed.project_flat(SIZE, 2.0, target_offset, target_tilt, 0.05, 10.0, 1.5, Some(0.2));
        let w_tilt = 1.0 - (-10.0f32 * 0.05 / 0.2).exp2();
        assert!((d_step.zoom - expected_zoom).abs() < 1e-5);
        assert!((d_step.tilt - Vec2::ZERO.lerp(target_tilt, w_tilt)).length() < 1e-4);

        // Zooming back out uses `zoom_out` (faster than `zoom_in`).
        let before_inv = 1.0 / d_step.zoom;
        let back = decayed.project_flat(SIZE, 1.0, Vec2::ZERO, Vec2::ZERO, 0.05, 10.0, 1.5, Some(0.2));
        let w_out = 1.0 - (-10.0f32 * 0.05 / 1.5).exp2();
        let expected_back = 1.0 / (before_inv + (1.0 - before_inv) * w_out);
        assert!((back.zoom - expected_back).abs() < 1e-5);
    }

    #[test]
    fn settled_flat_projection_snaps_cleanly_to_rest() {
        let mut proj = AdaptiveProjection::default();
        let _ = proj.project_flat(
            SIZE,
            1.4,
            Vec2::new(-120.0, -60.0),
            Vec2::new(0.05, -0.02),
            0.2,
            1.0,
            0.5,
            None,
        );
        assert!(!proj.is_at_rest());
        let mut last = FlatCanvasPose::default();
        for _ in 0..600 {
            last = proj.project_flat(SIZE, 1.0, Vec2::ZERO, Vec2::ZERO, 1.0 / 60.0, 10.0, 0.5, None);
        }
        assert!(proj.is_at_rest());
        assert!(proj.is_settled());
        assert_eq!(last.zoom, 1.0);
        assert!(last.offset.length() < 1e-4);
        assert_eq!(last.tilt, Vec2::ZERO);
    }

    /// D1 resolved: flat projection now eases in lens space (`1/zoom`) via
    /// `AdaptiveProjection`.
    #[test]
    fn flat_projection_matches_core_lens_space_zoom_curve() {
        let base = flat_reference_frame();
        let fitted = Frame {
            rect: [-0.25, -0.25, 0.5, 0.5],
            ..base
        };
        let mut core = AdaptiveProjection::default();
        core.target(base, fitted, Vec3::ZERO);
        core.advance(0.2, 2.0, 1.5);
        let core_zoom = 1.0 / core.apply(base, Vec3::ZERO).rect[2];

        let mut flat = AdaptiveProjection::default();
        let shown = flat.project_flat(SIZE, 2.0, -SIZE * 0.5, Vec2::ZERO, 0.2, 2.0, 1.5, None);
        assert!((core_zoom - 4.0 / 3.0).abs() < 1e-4);
        assert!((shown.zoom - core_zoom).abs() < 1e-5);
    }

    /// D1 resolved: simultaneous pan and zoom follow the exact same straight
    /// path as `AdaptiveProjection` (`0.15` at half weight).
    #[test]
    fn simultaneous_pan_and_zoom_match_core_centre_at_half_weight() {
        let base = flat_reference_frame();
        let fitted = Frame {
            transform: Pose::from_xyz(0.3, 0.0, 1.0),
            rect: [-0.25, -0.25, 0.5, 0.5],
        };
        let mut core = AdaptiveProjection::default();
        core.target(base, fitted, Vec3::ZERO);
        core.advance(0.2, 2.0, 1.5);
        let core_centre = core.apply(base, Vec3::ZERO).transform.translation.x;

        // Putting x = (0.5 + 0.3) * SIZE.x at screen centre at zoom 2:
        let target_offset = SIZE * 0.5 - Vec2::new(0.8 * SIZE.x, 0.5 * SIZE.y) * 2.0;
        let mut flat = AdaptiveProjection::default();
        let shown = flat.project_flat(SIZE, 2.0, target_offset, Vec2::ZERO, 0.2, 2.0, 1.5, None);
        let flat_centre = ((SIZE.x * 0.5 - shown.offset.x) / shown.zoom) / SIZE.x - 0.5;
        assert!((core_centre - 0.15).abs() < 1e-5);
        assert!((flat_centre - core_centre).abs() < 1e-5);
    }

    /// D4 resolved: after zooming out settles, a subsequent pan (even while
    /// tilted) uses `zoom_in` time rather than `zoom_out` time.
    #[test]
    fn a_pan_after_zooming_out_uses_zoom_in_time() {
        let (dt, zoom_in, zoom_out) = (0.2, 10.0, 1.5);
        let mut proj = AdaptiveProjection::default();
        // Zoom in then settle back out to zoom 1.0.
        let _ = proj.project_flat(SIZE, 2.0, -SIZE * 0.5, Vec2::ZERO, 0.2, 0.2, 0.2, None);
        for _ in 0..300 {
            let _ = proj.project_flat(SIZE, 1.0, Vec2::ZERO, Vec2::ZERO, 1.0 / 60.0, 10.0, 0.2, None);
        }
        assert!(proj.is_at_rest());

        // Pan by +40 px while tilted: `expanding` must remain false (`zoom_in`).
        let pan_offset = Vec2::new(40.0, 0.0);
        let shown = proj.project_flat(
            SIZE,
            1.0,
            pan_offset,
            Vec2::new(0.05, -0.02),
            dt,
            zoom_in,
            zoom_out,
            None,
        );
        let in_weight = 1.0 - (-10.0f32 * dt / zoom_in).exp2();
        let out_weight = 1.0 - (-10.0f32 * dt / zoom_out).exp2();
        assert!(
            (shown.offset.x - 40.0 * in_weight).abs() < 1e-3,
            "got {}, expected {} (zoom_out would be {})",
            shown.offset.x,
            40.0 * in_weight,
            40.0 * out_weight
        );
    }

    #[test]
    fn dock_offsets_disabled_settings_resize_and_retarget_never_jump() {
        // 1. Asymmetric dock offset (240 px left dock, 36 px bottom bar) round-trips accurately.
        let dock_center = Vec2::new(680.0, 461.0);
        let dock_zoom = 1.5;
        let dock_offset = SIZE * 0.5 - dock_center * dock_zoom;
        let mut proj = AdaptiveProjection::default();
        let mut prev = FlatCanvasPose::default();
        for _ in 0..400 {
            let next = proj.project_flat(
                SIZE,
                dock_zoom,
                dock_offset,
                Vec2::new(-0.04, 0.02),
                1.0 / 60.0,
                1.0,
                0.5,
                None,
            );
            assert!((next.zoom - prev.zoom).abs() < 0.15);
            assert!(next.offset.distance(prev.offset) < 80.0);
            prev = next;
        }
        assert!((prev.zoom - dock_zoom).abs() < 1e-4);
        assert!(prev.offset.distance(dock_offset) < 0.05);

        // 2. Retargeting mid-motion (or disabling zoom while keeping tilt) eases smoothly with no jump.
        let before_disable = prev;
        let step_disabled = proj.project_flat(
            SIZE,
            1.0,
            Vec2::ZERO,
            Vec2::new(0.03, -0.01),
            1.0 / 60.0,
            10.0,
            1.5,
            None,
        );
        assert!(
            (step_disabled.zoom - before_disable.zoom).abs() < 0.1,
            "zoom jumped: {} -> {}",
            before_disable.zoom,
            step_disabled.zoom
        );
        assert!(
            step_disabled.offset.distance(before_disable.offset) < 40.0,
            "offset jumped: {:?} -> {:?}",
            before_disable.offset,
            step_disabled.offset
        );

        // 3. Zero dt never advances or jumps.
        let zero_dt = proj.project_flat(
            SIZE,
            2.5,
            Vec2::new(-400.0, -200.0),
            Vec2::new(-0.1, 0.1),
            0.0,
            10.0,
            1.5,
            None,
        );
        assert!((zero_dt.zoom - step_disabled.zoom).abs() < 1e-5);
        assert!(zero_dt.offset.distance(step_disabled.offset) < 1e-3);
        assert!(zero_dt.tilt.distance(step_disabled.tilt) < 1e-5);

        // 4. Resizing the canvas mid-animation preserves normalized screen centre with no jump.
        let norm_before = ((SIZE * 0.5 - zero_dt.offset) / zero_dt.zoom) / SIZE;
        let resized = Vec2::new(2000.0, 1200.0);
        let after_resize = proj.project_flat(
            resized,
            2.5,
            Vec2::new(-400.0, -200.0),
            Vec2::new(-0.1, 0.1),
            0.0,
            10.0,
            1.5,
            None,
        );
        let norm_after = ((resized * 0.5 - after_resize.offset) / after_resize.zoom) / resized;
        assert!((norm_after - norm_before).length() < 1e-5);

        // 5. Manual takeover freezes projection at identity until resumed, with no jump on resume.
        assert!(proj.take_over_navigation());
        assert!(!proj.take_over_navigation());
        assert!(proj.is_interrupted());
        let held = proj.project_flat(SIZE, 2.0, dock_offset, Vec2::new(0.05, 0.0), 0.1, 1.0, 1.0, None);
        assert_eq!(held.zoom, 1.0);
        assert!(held.offset.length() < 1e-5);
        assert_eq!(held.tilt, Vec2::ZERO);
        proj.resume();
        assert!(!proj.is_interrupted());
        let first_resumed = proj.project_flat(SIZE, 2.0, dock_offset, Vec2::new(0.05, 0.0), 1.0 / 60.0, 10.0, 1.5, None);
        assert!(first_resumed.zoom > 1.0 && first_resumed.zoom < 1.05);
        assert!(first_resumed.offset.length() < 40.0);
    }

    #[test]
    fn flat_adaptive_contained_wall_tracks_live_dock_shift_timing_hit_test_and_takeover() {
        use crate::sheet_projection::{Sheet, flat_base_frame, ray_offset, wall_point, window_fraction};
        use crate::typing_camera::contain_adaptive_sheet;

        let sheet = Sheet::flat(SIZE);
        let shift = Vec2::new(0.08, -0.04);
        let base = flat_base_frame(SIZE, shift);
        let tilt = Vec2::new(-18.0f32.to_radians(), 10.0f32.to_radians());
        let visible = [0.0, 0.1, 1.0, 0.9];
        let target_center = Vec2::new(720.0, 480.0);
        let target_zoom = 1.5;
        let pan = (target_center / SIZE - Vec2::splat(0.5)) * 2.0;
        let grid: Vec<Vec3> = (0..=8)
            .flat_map(|y| {
                (0..=8).map(move |x| {
                    let px = Vec2::new(420.0 + 600.0 * x as f32 / 8.0, 220.0 + 480.0 * y as f32 / 8.0);
                    wall_point(SIZE, px)
                })
            })
            .collect();
        let contained = contain_adaptive_sheet(
            base,
            target_zoom,
            pan,
            tilt,
            Vec3::ZERO,
            sheet.u,
            sheet.v,
            &grid,
            visible,
            0.05,
        );
        assert!(contained.tilt_weight > 0.0);

        let mut flat = FlatAdaptiveProjection::default();
        assert!(flat.wall_frame(SIZE, shift).is_none());

        // Zooming in + tilting must use `zoom_in` (10s), never invert to `zoom_out` (1.5s)
        // due to `lean()` widening `rect[2]`.
        let dt = 0.05;
        let target = Flat3dTarget {
            center: target_center,
            zoom: target_zoom,
            tilt,
            content_points: &grid,
            visible,
            near: 0.05,
        };
        let pose = flat.project_3d(
            SIZE,
            shift,
            1.0,
            Vec2::ZERO,
            Some(target),
            dt,
            10.0,
            1.5,
            None,
        );
        let wall = flat.wall_frame(SIZE, shift).expect("active tilted residual wall frame");
        let expected_in_w = 1.0 - (-10.0f32 * dt / 10.0).exp2();
        let expected_out_w = 1.0 - (-10.0f32 * dt / 1.5).exp2();
        let angle_full = base.transform.rotation.angle_between(contained.frame.transform.rotation);
        let angle_step = base.transform.rotation.angle_between(wall.transform.rotation);
        assert!(
            (angle_step / angle_full - expected_in_w).abs() < 0.01,
            "ratio={} vs in={} (out={})",
            angle_step / angle_full,
            expected_in_w,
            expected_out_w
        );
        assert!(pose.zoom > 1.0 && pose.zoom < 1.1);

        // Live dock shift changes apply immediately to `wall_frame` without lag,
        // and forward/inverse ray hit testing round-trips on the residual frame.
        let new_shift = Vec2::new(-0.05, 0.03);
        let shifted_wall = flat.wall_frame(SIZE, new_shift).expect("shifted wall");
        assert_ne!(shifted_wall.transform.translation, wall.transform.translation);
        let eye = shifted_wall.transform.translation;
        let q = shifted_wall.transform.rotation;
        for uv in [Vec2::new(0.2, 0.3), Vec2::new(0.75, 0.65)] {
            let local = q.inverse() * (wall_point(SIZE, SIZE * uv) - eye);
            let screen = window_fraction(shifted_wall.rect, local * Vec3::new(1.0, 1.0, -1.0), 0.05)
                .expect("in front of near");
            let ray = q * ray_offset(shifted_wall.rect, screen).extend(-1.0);
            let hit = sheet.intersect(eye, ray).expect("hits flat wall");
            assert!(hit.abs_diff_eq(uv, 1e-4), "{uv:?} -> {hit:?}");
        }

        // Manual takeover computes matched midpoint navigation and freezes projection.
        let (nav_scale, nav_offset) = flat
            .takeover_navigation(SIZE, shift)
            .expect("takeover navigation while active");
        // The painted canvas may be smaller than the midpoint handoff so its
        // texture covers the lean's receding edge, within the resampling bound.
        assert!(pose.zoom <= nav_scale + 1e-4);
        assert!(pose.zoom >= nav_scale * FLAT_CANVAS_MIN_RATIO - 1e-4);
        let displayed = flat
            .displayed_frame(SIZE, shift)
            .expect("displayed while active");
        let mid = flat_canvas_point(displayed, SIZE, SIZE * 0.5).expect("midpoint on the sheet");
        let base = crate::sheet_projection::flat_base_frame(SIZE, shift);
        let handoff = flat_navigation_frame(base, SIZE, nav_scale, nav_offset);
        let shown = flat_screen_point(handoff, SIZE, mid, 0.05).expect("midpoint in front");
        assert!(shown.distance(SIZE * 0.5) < 1e-2, "{shown:?}");
        assert!(flat.take_over_navigation());
        assert!(!flat.take_over_navigation());
        assert!(flat.is_interrupted());
        assert!(flat.wall_frame(SIZE, shift).is_none());
        let held = flat.project_3d(
            SIZE,
            shift,
            nav_scale,
            nav_offset,
            Some(target),
            0.1,
            1.0,
            1.0,
            None,
        );
        assert_eq!(held.zoom, 1.0);
        assert!(flat.wall_frame(SIZE, shift).is_none());

        // Resume eases smoothly back in without jumping; flat-overflow containment
        // drops tilt to 0 and pulls overflowing content clear of docks at `zoom_out`
        // timing while keeping crisp 2D canvas zoom and an identity wall.
        flat.resume();
        let overflow = [wall_point(SIZE, Vec2::ZERO), wall_point(SIZE, SIZE)];
        let flat_ov = contain_adaptive_sheet(
            flat_base_frame(SIZE, Vec2::ZERO),
            1.0,
            Vec2::ZERO,
            tilt,
            Vec3::ZERO,
            sheet.u,
            sheet.v,
            &overflow,
            [0.1, 0.1, 0.8, 0.8],
            0.05,
        );
        assert_eq!(flat_ov.tilt_weight, 0.0);
        let ov_target = Flat3dTarget {
            center: SIZE * 0.5,
            zoom: 1.0,
            tilt,
            content_points: &overflow,
            visible: [0.1, 0.1, 0.8, 0.8],
            near: 0.05,
        };
        let ov_pose = flat.project_3d(
            SIZE,
            Vec2::ZERO,
            1.0,
            Vec2::ZERO,
            Some(ov_target),
            dt,
            10.0,
            1.5,
            None,
        );
        // Untilted overflow is fully absorbed into crisp 2D canvas zoom -> identity wall (`None`).
        assert!(flat.wall_frame(SIZE, Vec2::ZERO).is_none());
        assert!(ov_pose.zoom < 1.0);
        let displayed = flat.displayed_frame(SIZE, Vec2::ZERO).expect("active overflow frame");
        let rest_w = flat_base_frame(SIZE, Vec2::ZERO).rect[2];
        let full_dw = flat_ov.frame.rect[2] - rest_w;
        let step_dw = displayed.rect[2] - rest_w;
        assert!(
            (step_dw / full_dw - expected_out_w).abs() < 0.01,
            "overflow ratio={} vs out={}",
            step_dw / full_dw,
            expected_out_w
        );
    }

    /// Window samples whose displayed sheet point lies on the sheet, mapped
    /// into the painted texture through the residual wall.
    fn texture_overshoot(displayed: Frame, wall: Frame) -> (usize, f32) {
        let (mut seen, mut worst) = (0, 0f32);
        for y in 0..=32 {
            for x in 0..=32 {
                let w = Vec2::new(x as f32, y as f32) / 32.0 * SIZE;
                let Some(sheet) = flat_canvas_point(displayed, SIZE, w) else {
                    continue;
                };
                if sheet.cmplt(Vec2::ZERO).any() || sheet.cmpgt(SIZE).any() {
                    continue;
                }
                seen += 1;
                let texel =
                    flat_canvas_point(wall, SIZE, w).expect("texture under an on-sheet sample");
                worst = worst.max((-texel).max(texel - SIZE).max_element());
            }
        }
        (seen, worst)
    }

    #[test]
    fn zoomed_out_typing_keeps_the_whole_viewport_in_the_canvas() {
        for nav_scale in [0.25, 0.5, 0.85] {
            for pan in [-0.7, 0.35, 0.9] {
                let offset = SIZE * Vec2::new(pan, 0.22);
                let target = Flat3dTarget {
                    center: (SIZE * 0.5 - offset) / nav_scale,
                    zoom: nav_scale,
                    tilt: Vec2::new(0.07, -0.035),
                    content_points: &[],
                    visible: [0., 0., 1., 1.],
                    near: 0.05,
                };
                for zoom_in in [1., 10.] {
                    let mut projection = FlatAdaptiveProjection::default();
                    let mut worst = 0f32;
                    for frame in 0..180 {
                        projection.project_3d(SIZE, Vec2::ZERO, nav_scale, offset, (frame < 90).then_some(target),
                            1. / 60., zoom_in, 1.5, None);
                        let Some(wall) = projection.wall_frame(SIZE, Vec2::ZERO) else { continue };
                        for corner in [Vec2::ZERO, SIZE, SIZE * Vec2::X, SIZE * Vec2::Y] {
                            let texel = flat_canvas_point(wall, SIZE, corner).unwrap();
                            let miss = (-texel).max(texel - SIZE).max_element();
                            worst = worst.max(miss);
                        }
                    }
                    assert!(worst <= 0.01, "zoom {nav_scale}, pan {pan} misses by {worst} px");
                }
            }
        }
    }

    #[test]
    fn typing_pose_keeps_projection_and_covers_the_saddle_after_lean_stops() {
        use crate::sheet_projection::{lean_frame_shifted, saddle_unproject};
        let mut camera = FlatAdaptiveProjection::default();
        let curvature = 1.5f32.to_radians();
        for size in [SIZE, Vec2::new(572., 793.)] {
            for nav in [0.25, 1., 1.5] {
                for shift in [Vec2::ZERO, Vec2::new(0.06, -0.03)] {
                    for original in [
                        FlatCanvasPose {
                            zoom: 1.15, offset: size * Vec2::new(-0.1, 0.04),
                            tilt: Vec2::new(0.07, -0.07),
                        },
                        FlatCanvasPose::default(),
                    ] {
                        let pose = camera.set_3d_pose(
                            size, shift, nav, Vec2::new(200., -400.), original, 0.05,
                        );
                        let pose = camera.cover_saddle(size, pose, curvature);
                        let wall = camera.wall_frame(size, shift).unwrap();
                        let lean = lean_frame_shifted(size, original.tilt, shift);
                        for screen in [Vec2::ZERO, size, size * Vec2::X, size * Vec2::Y, size * 0.5] {
                            let expected = (flat_canvas_point(lean, size, screen).unwrap()
                                - original.offset) / original.zoom;
                            let at = flat_canvas_point(wall, size, screen).unwrap();
                            let actual = (at - pose.offset) / pose.zoom;
                            assert!(actual.distance(expected) < 0.005, "{actual:?} vs {expected:?}");
                            let source = saddle_unproject(actual, size, curvature).unwrap()
                                * pose.zoom + pose.offset;
                            assert!((-source).max(source - size).max_element() < 0.005, "{source:?}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn typing_on_a_distant_panned_pane_keeps_its_center_in_view() {
        use crate::sheet_projection::{navigated_saddle_project, wall_point};

        let size = Vec2::new(1144., 720.);
        let center = Vec2::new(7495., -1100.);
        let bend = 1.5_f32.to_radians();
        for scale in [0.25, 0.55, 1.] {
            let offset = size * 0.5 - center * scale;
            let points = [Vec2::ZERO, Vec2::X, Vec2::Y, Vec2::ONE].map(|uv| {
                let p = center + (uv - Vec2::splat(0.5)) * Vec2::new(790., 550.);
                wall_point(size, navigated_saddle_project(p, size, bend, scale, offset))
            });
            let target = Flat3dTarget {
                center, zoom: 1.17, tilt: Vec2::new(0.15, 0.04), content_points: &points,
                visible: [0., 0., 1., 1.], near: 0.05,
            };
            let mut camera = FlatAdaptiveProjection::default();
            for _ in 0..60 {
                let pose = camera.project_3d(
                    size, Vec2::ZERO, scale, offset, Some(target), 0.05, 10., 1.5, Some(0.8),
                );
                camera.cover_saddle(size, pose, bend);
                let frame = camera.displayed_frame(size, Vec2::ZERO).unwrap();
                // The center lies at the saddle origin, so it has no bend displacement.
                let pixel = flat_screen_point(frame, size, center, 0.05).unwrap();
                assert!(pixel.distance(size * 0.5) < 50., "scale {scale}, center {pixel:?}");
            }
        }
    }

    #[test]
    fn far_pan_keeps_screen_rays_on_the_visible_side_of_the_saddle() {
        let size = Vec2::new(1280., 720.);
        for requested in [1.5f32.to_radians(), -1.5f32.to_radians()] {
            let mut camera = FlatAdaptiveProjection::default();
            let pose = FlatCanvasPose {
                zoom: 0.3,
                offset: Vec2::new(7., if requested > 0. { 486. } else { 18. }),
                tilt: Vec2::new(0.07, -0.035),
            };
            let canvas = camera.set_3d_pose(
                size, Vec2::ZERO, 3., Vec2::new(190., -1500.), pose, 0.05,
            );
            let covered = camera.cover_saddle(size, canvas, requested);
            let bend = camera.fitted_curvature(requested);
            assert!(bend * requested > 0. && bend.abs() < requested.abs(), "{bend} vs {requested}");
            assert!(covered.zoom >= canvas.zoom * FLAT_CANVAS_MIN_RATIO);
            let wall = camera.wall_frame(size, Vec2::ZERO).unwrap();
            for y in 0..=32 {
                for x in 0..=32 {
                    let p = Vec2::new(x as f32, y as f32) / 32. * size;
                    let texel = flat_canvas_point(wall, size, p).unwrap();
                    let sheet = (texel - covered.offset) / covered.zoom;
                    let source = crate::sheet_projection::saddle_unproject(sheet, size, bend).unwrap()
                        * covered.zoom + covered.offset;
                    assert!((-source).max(source - size).max_element() < 0.01, "{source:?}");
                }
            }
        }
    }

    #[test]
    fn pinch_at_rest_does_not_inherit_saddle_padding() {
        let mut projection = FlatAdaptiveProjection::default();
        let pose = projection.set_3d_pose(
            SIZE, Vec2::ZERO, 1., Vec2::ZERO, FlatCanvasPose::default(), 0.05,
        );
        assert!(projection.takeover_navigation(SIZE, Vec2::ZERO).is_none());
        let padded = projection.cover_saddle(SIZE, pose, 1.5_f32.to_radians());
        assert!(padded.zoom < 1.);
        assert_eq!(projection.takeover_navigation(SIZE, Vec2::ZERO), Some((1., Vec2::ZERO)));
    }

    #[test]
    fn saddle_texture_covers_panned_typing_without_moving_the_displayed_camera() {
        let offset = Vec2::new(200., -400.);
        let nav = 0.25;
        for zoom in [nav, 0.9] {
            let target = Flat3dTarget {
                center: (SIZE * 0.5 - offset) / nav,
                zoom,
                tilt: Vec2::new(-0.07, 0.035),
                content_points: &[],
                visible: [0., 0., 1., 1.],
                near: 0.05,
            };
            let mut projection = FlatAdaptiveProjection::default();
            for step in 0..180 {
                let pose = projection.project_3d(
                    SIZE, Vec2::ZERO, nav, offset, (step < 90).then_some(target),
                    1. / 60., 1., 1.5, None,
                );
                let before = projection.displayed_frame(SIZE, Vec2::ZERO);
                let bend = 1.5f32.to_radians();
                let pose = projection.cover_saddle(SIZE, pose, bend);
                assert_eq!(before, projection.displayed_frame(SIZE, Vec2::ZERO));
                let Some(wall) = projection.wall_frame(SIZE, Vec2::ZERO) else { continue };
                for corner in [Vec2::ZERO, SIZE, SIZE * Vec2::X, SIZE * Vec2::Y] {
                    let texel = flat_canvas_point(wall, SIZE, corner).unwrap();
                    let sheet = (texel - pose.offset) / pose.zoom;
                    let sample = crate::sheet_projection::saddle_unproject(sheet, SIZE, bend).unwrap()
                        * pose.zoom + pose.offset;
                    assert!((-sample).max(sample - SIZE).max_element() < 0.005,
                        "sample {sample:?} at step {step}, zoom {zoom}");
                }
            }
        }
    }

    #[test]
    fn leaning_canvas_texture_covers_every_visible_sheet_point() {
        let tilt = Vec2::new(4f32.to_radians(), -2f32.to_radians());
        for (shift, nav_scale, nav_offset, steps) in [
            (Vec2::ZERO, 1.0, Vec2::ZERO, 20),
            (Vec2::ZERO, 1.0, Vec2::ZERO, 600),
            (Vec2::new(0.08, 0.0), 1.5, Vec2::new(-300.0, -150.0), 600),
        ] {
            let mut flat = FlatAdaptiveProjection::default();
            let mut pose = FlatCanvasPose::default();
            let target = Flat3dTarget {
                center: Vec2::new(900.0, 500.0),
                zoom: 1.6 * nav_scale,
                tilt,
                content_points: &[],
                visible: [0.0, 0.0, 1.0, 1.0],
                near: 0.05,
            };
            for _ in 0..steps {
                pose = flat.project_3d(
                    SIZE,
                    shift,
                    nav_scale,
                    nav_offset,
                    Some(target),
                    1.0 / 60.0,
                    10.0,
                    1.5,
                    None,
                );
            }
            let displayed = flat.displayed_frame(SIZE, shift).expect("leaning");
            let wall = flat.wall_frame(SIZE, shift).expect("residual wall");
            let (seen, worst) = texture_overshoot(displayed, wall);
            assert!(seen > 1000);
            assert!(
                worst <= 0.6,
                "{steps} steps: texture misses {worst} px of visible sheet"
            );

            // Exact display: the painted canvas point projects where the sheet point does.
            let scale = nav_scale * pose.zoom;
            let offset = nav_offset * pose.zoom + pose.offset;
            for y in 0..=8 {
                for x in 0..=8 {
                    let p = Vec2::new(x as f32, y as f32) / 8.0 * SIZE;
                    if let (Some(a), Some(b)) = (
                        flat_screen_point(displayed, SIZE, p, 0.05),
                        flat_screen_point(wall, SIZE, p * scale + offset, 0.05),
                    ) {
                        assert!(a.distance(b) < 0.01, "{p:?}: {a:?} vs {b:?}");
                    }
                }
            }
            let (handoff, _) = flat.takeover_navigation(SIZE, shift).expect("active");
            assert!(
                scale < handoff,
                "the lean needs a smaller canvas than the midpoint scale"
            );
            assert!(scale >= handoff * FLAT_CANVAS_MIN_RATIO);
        }
    }

    #[test]
    fn vertical_coverage_correction_does_not_recenter_horizontal_pan() {
        let base = crate::sheet_projection::flat_base_frame(SIZE, Vec2::ZERO);
        // At half density, X has ample room. Only the top row is outside.
        let offset = Vec2::new(37., -10.);
        let (scale, adjusted) =
            flat_covering_canvas(base, SIZE, 0.5, offset, FLAT_CANVAS_MIN_RATIO);
        assert_eq!(scale, 0.5);
        assert_eq!(adjusted.x, offset.x);
        assert!(adjusted.y.abs() < 0.001, "{adjusted:?}");
    }

    #[test]
    fn covering_keeps_untilted_poses_and_bounds_steep_leans() {
        let base = crate::sheet_projection::flat_base_frame(SIZE, Vec2::new(0.06, -0.03));
        let offset = Vec2::new(-459.5, -290.7);
        let untilted = flat_navigation_frame(base, SIZE, 1.8, offset);
        assert_eq!(
            flat_covering_canvas(untilted, SIZE, 1.8, offset, FLAT_CANVAS_MIN_RATIO),
            (1.8, offset)
        );

        // A steep lean can expose more than one screen of workspace. Bound
        // magnification even when the entire plane cannot fit in the texture.
        let steep =
            crate::sheet_projection::lean_frame_shifted(SIZE, Vec2::new(0.5, 0.0), Vec2::ZERO);
        let (scale, _) = flat_covering_canvas(
            steep,
            SIZE,
            1.2,
            Vec2::new(-160.0, -95.8),
            FLAT_CANVAS_MIN_RATIO,
        );
        assert!((scale - 1.2 * FLAT_CANVAS_MIN_RATIO).abs() < 1e-5, "{scale}");
        let (scale, _) = flat_covering_canvas(
            steep,
            SIZE,
            2.0,
            Vec2::new(-800.0, -479.0),
            FLAT_CANVAS_MIN_RATIO,
        );
        assert!(
            (scale - 2.0 * FLAT_CANVAS_MIN_RATIO).abs() < 1e-5,
            "{scale}"
        );

        // A camera facing away meets the wall's plane only behind the eye.
        let away = Frame {
            transform: Pose {
                rotation: Quat::from_rotation_y(std::f32::consts::PI),
                ..base.transform
            },
            rect: base.rect,
        };
        assert_eq!(flat_canvas_point(away, SIZE, SIZE * 0.5), None);
        assert!(flat_canvas_point(base, SIZE, SIZE * 0.5).is_some());
        let (scale, offset) =
            flat_covering_canvas(away, SIZE, 1.0, Vec2::ZERO, FLAT_CANVAS_MIN_RATIO);
        assert!(scale >= FLAT_CANVAS_MIN_RATIO && scale <= 1.0 && offset.is_finite());
    }

    /// 6× 0.54 zoom-out about an off-center anchor `(0.82, 0.78)` to `MIN_ZOOM`
    /// (`0.05`), 10×40ms Flat 3D adaptive typing approach (`zoom_in = 0.22`)
    /// halving camera depth, manual `2.0x` zoom takeover, and pane-fit return
    /// (`zoom > 0.5`), verifying a valid finite 3D frustum and finite sheet corner
    /// projections on every frame.
    #[test]
    fn minimum_overview_zoom_typing_approach_manual_zoom_and_pane_fit_stay_finite() {
        use crate::{
            inspection,
            main_detent::{MIN_ZOOM, center_to_view, view_center, zoom_center_about},
            sheet_projection::{flat_base_frame, wall_point},
            typing_camera::TypingCamera,
        };

        const NEAR: f32 = 0.05;
        let corners = [Vec2::ZERO, Vec2::X * SIZE, Vec2::Y * SIZE, SIZE];
        let assert_valid_frustum = |frame: Frame, check_corners: bool, label: &str| {
            assert!(
                frame.transform.translation.is_finite()
                    && frame.transform.rotation.is_finite()
                    && frame.rect.iter().all(|v| v.is_finite()),
                "{label}: non-finite frame {frame:?}"
            );
            assert!(
                frame.rect[2] > 0.0 && frame.rect[3] > 0.0,
                "{label}: non-positive frustum rect {:?}",
                frame.rect
            );
            assert!(
                frame.transform.translation.z > NEAR,
                "{label}: camera crossed near plane z={}",
                frame.transform.translation.z
            );
            if check_corners {
                for corner in corners {
                    let pt = flat_screen_point(frame, SIZE, corner, NEAR)
                        .unwrap_or_else(|| panic!("{label}: corner {corner:?} failed to project"));
                    assert!(pt.is_finite(), "{label}: non-finite projected corner {pt:?}");
                }
            }
        };

        let base = flat_base_frame(SIZE, Vec2::ZERO);
        let anchor = SIZE * Vec2::new(0.82, 0.78);
        let mut center = SIZE * 0.5;
        let mut zoom = 0.8_f32;
        for step in 0..6 {
            (center, zoom) = zoom_center_about(center, zoom, 0.54, anchor, SIZE);
            let (s, o) = center_to_view(center, zoom, Vec2::ZERO, SIZE);
            let nav_frame = flat_navigation_frame(base, SIZE, s, o);
            assert_valid_frustum(nav_frame, true, &format!("zoom-out step {step}"));
        }
        assert!(
            (zoom - MIN_ZOOM).abs() < 1e-6,
            "expected minimum overview zoom {MIN_ZOOM}, got {zoom}"
        );

        let (nav_scale, nav_offset) = center_to_view(center, zoom, Vec2::ZERO, SIZE);
        let overview_depth = flat_navigation_frame(base, SIZE, nav_scale, nav_offset)
            .transform
            .translation
            .z;
        let bounds = [0.0, 0.0, SIZE.x, SIZE.y];
        let (target_center, target_zoom) = navigated_typing_fit(
            SIZE,
            bounds,
            bounds,
            Vec2::new(9.0, 18.0),
            3.0,
            1.0,
            (nav_scale, nav_offset),
        );
        let mut follow = TypingCamera::default();
        follow.configure(Vec2::splat(0.7), 1.0);
        follow.unbounded_pan = true;
        follow.was_typing = true;
        follow.follow_rect = Some([nav_offset.x, nav_offset.y, SIZE.x * nav_scale, SIZE.y * nav_scale]);
        let cursor = nav_offset + SIZE * nav_scale * 0.75;
        let tilt = follow.framing_tilt(cursor, SIZE, target_zoom / nav_scale, 4.0_f32.to_radians());
        let content_points = [Vec2::ZERO, Vec2::X, Vec2::Y, Vec2::ONE]
            .map(|uv| wall_point(SIZE, uv * SIZE));
        let target = Flat3dTarget {
            center: target_center,
            zoom: target_zoom,
            tilt,
            content_points: &content_points,
            visible: [0.0, 0.0, 1.0, 1.0],
            near: NEAR,
        };

        let mut projection = FlatAdaptiveProjection::default();
        // 10 keystrokes at 40 ms spacing = 400 ms (24 frames at 60 Hz).
        for tick in 0..24 {
            let pose = projection.project_3d(
                SIZE,
                Vec2::ZERO,
                nav_scale,
                nav_offset,
                Some(target),
                1.0 / 60.0,
                0.22,
                1.5,
                None,
            );
            assert!(
                pose.zoom.is_finite() && pose.zoom > 0.0 && pose.offset.is_finite() && pose.tilt.is_finite(),
                "typing tick {tick}: invalid pose {pose:?}"
            );
            let displayed = projection
                .displayed_frame(SIZE, Vec2::ZERO)
                .expect("active Flat 3D frame during typing approach");
            assert_valid_frustum(displayed, true, &format!("typing displayed tick {tick}"));
            if let Some(wall) = projection.wall_frame(SIZE, Vec2::ZERO) {
                assert_valid_frustum(wall, false, &format!("typing wall tick {tick}"));
                let mid = flat_screen_point(wall, SIZE, SIZE * 0.5, NEAR)
                    .expect("residual wall center projects");
                assert!(mid.is_finite());
            }
        }

        let approached = projection
            .displayed_frame(SIZE, Vec2::ZERO)
            .expect("approached Flat 3D frame");
        assert!(
            approached.transform.translation.z < overview_depth * 0.5,
            "typing must halve camera depth: {} vs overview {overview_depth}",
            approached.transform.translation.z
        );

        // Manual 2.0× zoom takeover at viewport center, followed by pane fit return.
        let (takeover_scale, takeover_offset) = projection
            .takeover_navigation(SIZE, Vec2::ZERO)
            .expect("takeover navigation at approached pose");
        assert!(projection.take_over_navigation());
        let takeover_center = view_center(takeover_scale, takeover_offset, Vec2::ZERO, SIZE);
        let (manual_center, manual_zoom) =
            zoom_center_about(takeover_center, takeover_scale, 2.0, SIZE * 0.5, SIZE);
        let (ms, mo) = center_to_view(manual_center, manual_zoom, Vec2::ZERO, SIZE);
        assert_valid_frustum(flat_navigation_frame(base, SIZE, ms, mo), true, "manual 2x zoom");

        let start_view = inspection::View {
            center: [manual_center.x, manual_center.y],
            zoom: manual_zoom,
        };
        let pane_fit = inspection::View {
            center: [SIZE.x * 0.5, SIZE.y * 0.5],
            zoom: 0.9,
        };
        let mut landed = start_view;
        for step in 0..=24 {
            landed = inspection::sample(start_view, pane_fit, step as f32 / 24.0);
            let (s, o) = center_to_view(Vec2::from_array(landed.center), landed.zoom, Vec2::ZERO, SIZE);
            assert_valid_frustum(
                flat_navigation_frame(base, SIZE, s, o),
                true,
                &format!("pane-fit return step {step}"),
            );
        }
        assert!(
            landed.zoom > 0.5,
            "pane fit must return zoom above 0.5, got {}",
            landed.zoom
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::{Quat, Vec3};
    #[test]
    fn settled_projection_stops_changing_and_can_move_again() {
        let base = Frame {
            transform: Pose::from_xyz(0.0, 0.0, 4.0),
            rect: [-0.5, -0.5, 1.0, 1.0],
        };
        let fitted = Frame {
            transform: Pose::from_xyz(0.4, 0.2, 3.0)
                .with_rotation(Quat::from_rotation_y(0.1)),
            rect: [-0.6, -0.6, 1.2, 1.2],
        };
        let mut filter = AdaptiveProjection::default();
        filter.target(base, fitted, Vec3::ZERO);
        for _ in 0..600 { filter.advance(1.0 / 60.0, 0.6, 0.3); }
        filter.target(base, base, Vec3::ZERO);
        for _ in 0..3600 { filter.advance(1.0 / 60.0, 10.0, 1.5); }
        for _ in 0..120 {
            assert_eq!(filter.apply(base, Vec3::ZERO), base);
            filter.advance(1.0 / 60.0, 10.0, 1.5);
        }
        filter.target(base, fitted, Vec3::ZERO);
        filter.advance(1.0 / 60.0, 10.0, 1.5);
        assert_ne!(filter.apply(base, Vec3::ZERO), base);
    }
    /// The default 10 s zoom-in timing stalled the lens rect in f32
    /// above SETTLE_EPSILON, so the joint snap never fired and the focus shift
    /// crept toward zero; the drawn camera changed every frame for seconds.
    #[test]
    fn a_slow_return_with_varying_frame_times_finishes_exactly() {
        let base = Frame {
            transform: Pose::from_xyz(0.0, 0.0, 4.0),
            rect: [-0.5, -0.5, 1.0, 1.0],
        };
        let fitted = Frame {
            transform: Pose::from_xyz(0.006, 0.04, 4.0).with_rotation(Quat::from_rotation_x(0.001)),
            rect: [-0.62, -0.58, 1.2, 1.15],
        };
        let mut filter = AdaptiveProjection::default();
        filter.target(base, fitted, Vec3::ZERO);
        for _ in 0..600 {
            filter.advance(1.0 / 60.0, 0.6, 0.3);
        }
        filter.target(base, base, Vec3::ZERO);
        let dts = [1.0 / 60.0, 1.0 / 57.0, 1.0 / 62.0, 1.0 / 120.0];
        let mut frames = 0;
        while filter.apply(base, Vec3::ZERO) != base && frames < 60 * 30 {
            filter.advance(dts[frames % dts.len()], 10.0, 1.5);
            frames += 1;
        }
        assert_eq!(
            filter.apply(base, Vec3::ZERO),
            base,
            "rests exactly within 30 s ({frames} frames)"
        );
        assert!(filter.is_settled());
        for frame in 0..240 {
            filter.advance(dts[frame % dts.len()], 10.0, 1.5);
            assert_eq!(
                filter.apply(base, Vec3::ZERO),
                base,
                "and stays at rest (frame {frame})"
            );
        }
    }
    #[test]
    fn a_stalled_component_counts_as_settled_only_when_close() {
        // Rounding stops a 4e-6 remainder on 1.0 at a 10 s decay; that is done.
        let weight = 1.0 - (-10.0f32 / 60.0 / 10.0).exp2();
        let stuck = 1.000_004f32;
        assert_eq!(stuck + (1.0 - stuck) * weight, stuck, "f32 stalls here");
        assert!(component_settled(stuck, stuck, 1.0, weight));
        // Still moving, or stuck far away, or no time: not done.
        assert!(!component_settled(1.2, 1.19, 1.0, weight));
        assert!(!component_settled(1.2, 1.2, 1.0, weight));
        assert!(!component_settled(stuck, stuck, 1.0, 0.0));
    }
    #[test]
    fn a_slow_zoom_with_mixed_zero_and_nonzero_focus_axes_settles() {
        let base = Frame {
            transform: Pose::from_xyz(0.0, 0.0, 4.0),
            rect: [-0.5, -0.5, 1.0, 1.0],
        };
        let start = Frame {
            transform: Pose::from_xyz(0.5, 0.0, 4.0),
            rect: [-0.5, -0.5, 1.0, 1.0],
        };
        let fitted = Frame {
            transform: Pose::from_xyz(0.0, 0.0, 1.0),
            rect: [-0.5, -0.5, 1.0, 1.0],
        };
        let mut filter = AdaptiveProjection::default();
        filter.rebase(base, start, Vec3::ZERO);
        filter.target(base, fitted, Vec3::ZERO);
        let mut frames = 0;
        while !filter.is_settled() && frames < 120 * 30 {
            filter.advance(1.0 / 120.0, 10.0, 1.5);
            frames += 1;
        }
        assert!(
            filter.is_settled(),
            "mixed zero/non-zero focus_shift settles within 30 s ({frames} frames)"
        );
        assert_eq!(filter.apply(base, Vec3::ZERO), fitted);
    }
    #[test]
    fn manual_navigation_holds_the_displayed_frame_until_resumed() {
        let base = Frame {
            transform: Pose::from_xyz(0.0, 0.0, 4.0),
            rect: [-0.5, -0.5, 1.0, 1.0],
        };
        let fitted = Frame {
            transform: Pose::from_xyz(0.4, 0.2, 1.0),
            rect: [-1.5, -1.5, 3.0, 3.0],
        };
        let mut filter = AdaptiveProjection::default();
        filter.target(base, fitted, Vec3::ZERO);
        filter.advance(0.1, 10.0, 1.5);
        let shown = filter.apply(base, Vec3::ZERO);
        assert_ne!(shown, base);
        assert_ne!(shown, fitted);
        filter.interrupt();
        // Content changes and the typing idle timeout cannot resume motion.
        for target in [base, fitted] {
            for _ in 0..600 {
                filter.target(base, target, Vec3::ZERO);
                filter.advance(1.0 / 60.0, 10.0, 1.5);
                assert_eq!(filter.apply(base, Vec3::ZERO), shown);
            }
        }
        // User pan/zoom remains immediate while the correction is frozen.
        let manual = Frame {
            transform: Pose::from_xyz(2.0, 3.0, 4.0),
            rect: [-0.25, -0.25, 0.5, 0.5],
        };
        let moved = filter.apply(manual, Vec3::ZERO);
        assert_eq!(moved.transform.translation - shown.transform.translation, Vec3::new(2.0, 3.0, 0.0));
        assert_eq!(moved.rect[2], shown.rect[2] * 0.5);
        filter.resume();
        assert_eq!(filter.apply(manual, Vec3::ZERO), moved);
        filter.target(manual, manual, Vec3::ZERO);
        filter.advance(1.0 / 60.0, 10.0, 1.5);
        assert_ne!(filter.apply(manual, Vec3::ZERO), moved);
    }

    #[test]
    fn takeover_applies_the_adopted_manual_frame_exactly_once() {
        let base = Frame {
            transform: Pose::from_xyz(0.0, 0.0, 4.0),
            rect: [-0.5, -0.5, 1.0, 1.0],
        };
        let fitted = Frame { transform: Pose::from_xyz(0.5, 0.2, 2.0), ..base };
        let mut filter = AdaptiveProjection::default();
        filter.target(base, fitted, Vec3::ZERO);
        filter.advance(0.1, 1.0, 1.0);
        let shown = filter.apply(base, Vec3::ZERO);
        assert_ne!(shown, base);
        assert!(filter.take_over_navigation());
        assert!(!filter.take_over_navigation());
        filter.target(shown, fitted, Vec3::ZERO);
        filter.advance(1.0, 1.0, 1.0);
        assert_eq!(filter.apply(shown, Vec3::ZERO), shown);
        filter.resume();
        filter.advance(0.1, 1.0, 1.0);
        assert_ne!(filter.apply(shown, Vec3::ZERO), shown);
    }

    #[test]
    fn held_overview_fit_preserves_relative_depth_when_zooming_toward_the_sheet() {
        let focus = Vec3::ZERO;
        let overview = Frame {
            transform: Pose::from_xyz(0.0, 0.0, 600.0),
            rect: [-0.25, -0.15, 0.5, 0.3],
        };
        let fitted = Frame {
            transform: Pose::from_xyz(4.0, 0.0, 30.0).with_rotation(Quat::from_rotation_y(0.1)),
            ..overview
        };
        let mut filter = AdaptiveProjection::default();
        filter.target(overview, fitted, focus);
        for _ in 0..120 { filter.advance(1.0 / 60.0, 0.1, 0.1); }
        filter.interrupt();

        let closer = Frame { transform: Pose::from_xyz(8.0, 0.0, 60.0), ..overview };
        let shown = filter.apply(closer, focus);
        let shown_depth = -local_focus(shown, focus).z;
        assert!((shown_depth - depth(local_focus(fitted, focus)) * 0.1).abs() < 0.0001);
        for (held, original) in shown.rect.into_iter().zip(fitted.rect) {
            assert!((held - original).abs() < 0.0001);
        }
    }

    #[test]
    fn dolly_and_lens_fit_have_one_monotonic_screen_scale() {
        let base = Frame {
            transform: Pose::from_xyz(0.0, 0.0, 4.0),
            rect: [-0.5, -0.5, 1.0, 1.0],
        };
        let fitted = Frame {
            transform: Pose::from_xyz(0.4, 0.2, 1.0),
            rect: [-1.5, -1.5, 3.0, 3.0],
        };
        let focus = Vec3::ZERO;
        let mut filter = AdaptiveProjection::default();
        let mut previous = 4.0;
        for target in [fitted, base] {
            let endpoint = depth(local_focus(target, focus)) * target.rect[2];
            let direction = (endpoint - previous).signum();
            for _ in 0..900 {
                filter.target(base, target, focus);
                filter.advance(1.0 / 60.0, 0.6, 0.3);
                let shown = filter.apply(base, focus);
                let size = depth(local_focus(shown, focus)) * shown.rect[2];
                assert!((size - previous) * direction >= -0.00001,
                    "screen scale reversed: {previous} -> {size}, goal {endpoint}");
                previous = size;
            }
            assert!((previous - endpoint).abs() < 0.0001);
        }
    }

    #[test]
    fn fit_and_release_never_jump_or_advance_on_queries() {
        let base = Frame {
            transform: Pose::IDENTITY,
            rect: [-0.5, -0.5, 1.0, 1.0],
        };
        let fitted = Frame {
            transform: Pose::from_xyz(2.0, 1.0, 0.0).with_rotation(Quat::from_rotation_y(0.2)),
            rect: [-1.0, -0.8, 2.0, 2.0],
        };
        let mut filter = AdaptiveProjection::default();
        let focus = Vec3::new(0.0, 0.0, -4.0);
        for _ in 0..20 {
            filter.target(base, fitted, focus);
            assert_eq!(filter.apply(base, focus), base);
        }
        filter.advance(1.0 / 60.0, 10.0, 1.5);
        let first = filter.apply(base, focus);
        assert!(first.rect[2] > 1.0 && first.rect[2] < 1.1);
        assert!(first.transform.translation.length() < 0.2);
        for _ in 0..600 {
            filter.advance(1.0 / 60.0, 10.0, 1.5);
        }
        let held = filter.apply(base, focus);
        assert!((held.rect[2] - 2.0).abs() < 0.001);
        filter.target(base, base, focus); // typing ends, or adaptive ownership goes away
        assert_eq!(filter.apply(base, focus), held);
        filter.advance(1.0 / 60.0, 10.0, 1.5);
        let released = filter.apply(base, focus);
        assert!(released.rect[2] < held.rect[2] && released.rect[2] > 1.95);
        assert!(
            released
                .transform
                .translation
                .distance(held.transform.translation)
                < 0.05
        );
        // Manual navigation stays live; it is not passed through a second camera spring.
        let moved = Frame {
            transform: Pose::from_translation(Vec3::new(20.0, 0.0, 0.0)),
            ..base
        };
        assert!(
            (filter.apply(moved, focus + Vec3::new(20.0, 0.0, 0.0)).transform.translation.x - released.transform.translation.x - 20.0)
                .abs()
                < 0.001
        );
    }
}
