//! Flat 3D: the laid-out workspace on a wall the camera leans toward the
//! cursor, bent into a saddle + typing ripple/splash wave, with dock-slide
//! camera parallax, switch lens blending, and a 4-level separable Gaussian DoF
//! pyramid.
use super::*;
use graffitty_client_config::config::EffectShape;
use graffitty_scene_core::{
    sheet_projection::{
        Sheet, edge_margin_uv, ray_offset, saddle_coefficient, saddle_fit, saddle_unproject,
        saddle_unproject_clamped, sheet_inset_project, sheet_inset_unproject,
        sheet_inset_unproject_unclamped, window_fraction,
    },
    camera_motion::Frame,
    glam::{Vec2, Vec3},
};
use std::{cell::Cell, rc::Rc, time::Instant};

#[cfg(not(native_metal))]
#[path = "flat_world_wgpu.rs"]
mod wgpu_pass;

#[cfg(all(wgpu_renderer, not(any(target_os = "android", target_os = "ios"))))]
pub(crate) use wgpu_pass::sweep_targets;

#[cfg(any(target_os = "android", target_os = "ios"))]
pub(crate) fn clear_wgpu_targets() {
    wgpu_pass::clear_targets();
}

#[cfg(not(native_metal))]
pub(crate) fn clear_wgpu_cache() {
    wgpu_pass::clear_cache();
}

/// The Camera3D near plane.
pub(super) const NEAR: f32 = 0.05;
/// TerminalWorld._update_terminal_lens: terminal_effects.blur_limit.
const BLUR_LIMIT: f32 = 24.;
/// TerminalEffects.update_lens's floor for the sheet's depth range.
const MIN_DEPTH_RANGE: f32 = 0.0263;
/// Default switch lens blend duration (`max(FLY_TIME=1.6, TAB_FX_LEAVE=1.5)`).
pub(super) const SWITCH_LENS_DURATION: f32 = 1.6;

/// Resolved Flat 3D optics shared between `Wall` (DoF pyramid) and `ink_lens`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ResolvedLens {
    pub focus_depth: f32,
    pub blur_radius: f32,
    pub depth_range: f32,
    pub defocus_weight: f32,
    pub lens_zoom: f32,
}

impl Default for ResolvedLens {
    fn default() -> Self {
        Self {
            focus_depth: 1.,
            blur_radius: 0.,
            depth_range: MIN_DEPTH_RANGE,
            defocus_weight: 0.,
            lens_zoom: 1.,
        }
    }
}

/// What the camera does to the wall this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Wall {
    /// Unit-scale Main View, including graphs and stashed panes. Only where
    /// terminals keep their own ink texture: direct glyphs would be stretched.
    pub native_main: bool,
    /// The camera's lean (yaw, pitch), radians: TypingCamera.tilt.
    pub tilt: Vec2,
    /// Off-axis dock-slide camera parallax shift (`WorkspaceView.dock_camera_shift`).
    pub dock_shift: Vec2,
    /// Optional eased 3D contained camera frame from `FlatAdaptiveProjection`.
    pub frame: Option<Frame>,
    /// The saddle bend, radians (`sheet.curvature_deg`).
    pub curvature: f32,
    /// The canvas shows the sheet at `sheet * zoom + offset` (logical px).
    pub zoom: f32,
    pub offset: Vec2,
    /// Where the lens focuses, canvas logical px.
    pub focus: Vec2,
    /// Depth-of-field radius (device px) at the sheet's depth-range edge.
    pub blur: f32,
    /// Optional pre-blended lens optics from `LensState` (switch lens blend).
    pub resolved_lens: Option<ResolvedLens>,
    /// Typing ripple & splash wave in canvas-local logical px.
    pub wave: Option<effects::FlatWave>,
    /// Content gloss strength (`effects.sheet.content_gloss * sheet.gloss weight`).
    pub(super) content_gloss: f32,
    /// Scenery rounded sheet corner radius in source pixels (0 on flat worlds).
    pub(super) corner_radius: f32,
    /// Strength and width in source pixels.
    pub(super) edge_shadow: [f32; 2],
    /// Symmetric transparent outer page border in logical pixels (`effects.sheet.edge_margin / scale`).
    pub(super) edge_margin: f32,
}

impl Default for Wall {
    fn default() -> Self {
        Self {
            native_main: true,
            tilt: Vec2::ZERO,
            dock_shift: Vec2::ZERO,
            frame: None,
            curvature: 0.,
            zoom: 1.,
            offset: Vec2::ZERO,
            focus: Vec2::ZERO,
            blur: 0.,
            resolved_lens: None,
            wave: None,
            content_gloss: 0.,
            corner_radius: 0.,
            edge_shadow: [0., 48.],
            edge_margin: 0.,
        }
    }
}

pub(super) use graffitty_scene_core::sheet_projection::{
    lean_frame_shifted, saddle_project, wall_extent, wall_point,
};

#[cfg(test)]
fn lean_frame(size: Vec2, tilt: Vec2) -> Frame {
    lean_frame_shifted(size, tilt, Vec2::ZERO)
}

fn axes(frame: &Frame) -> [Vec3; 3] {
    let q = frame.transform.rotation;
    [q * Vec3::X, q * Vec3::Y, -(q * Vec3::Z)]
}

fn depth(frame: &Frame, point: Vec3) -> f32 {
    (point - frame.transform.translation).dot(axes(frame)[2])
}

/// Maps a content-space logical point (`[0, size]`) onto the 3D wall plane,
/// applying Flat 3D wgpu's symmetric `edge_margin` inset when active so DoF
/// focus depth and corner depth range match the fragments rendered by
/// `flat_world.wgsl`.
fn wall_surface_point(size: Vec2, point: Vec2, edge_margin: f32) -> Vec3 {
    let size = size.max(Vec2::ONE);
    let surface = if cfg!(not(native_metal)) && edge_margin.is_finite() && edge_margin > 0. {
        sheet_inset_project(point / size, size, edge_margin).map_or(point, |uv| uv * size)
    } else {
        point
    };
    wall_point(size, surface)
}

/// TerminalWorld._contain_adaptive_camera_frame: delegate containment and tilt
/// attenuation to `graffitty_scene_core::typing_camera::contain_adaptive_sheet`.
#[cfg(test)]
fn contain_adaptive_tilt(
    size: Vec2,
    visible: [f32; 4],
    points: &[Vec2],
    tilt: Vec2,
    dock_shift: Vec2,
) -> graffitty_scene_core::typing_camera::AdaptiveContainment {
    let size = size.max(Vec2::ONE);
    let sheet = Sheet::flat(size);
    let base = graffitty_scene_core::sheet_projection::flat_base_frame(size, dock_shift);
    let points: Vec<Vec3> = points.iter().map(|p| wall_point(size, *p)).collect();
    graffitty_scene_core::typing_camera::contain_adaptive_sheet(
        base,
        1.,
        Vec2::ZERO,
        tilt,
        Vec3::ZERO,
        sheet.u,
        sheet.v,
        &points,
        visible,
        NEAR,
    )
}

/// The pass's uniforms, shared by flat_world.metal and flat_world.wgsl.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Uniforms {
    /// Source texels under the canvas: x, y, width, height.
    viewport: [f32; 4],
    /// The leaned frustum at unit depth: left, bottom, width, height.
    rect: [f32; 4],
    eye: [f32; 4],
    right: [f32; 4],
    up: [f32; 4],
    forward: [f32; 4],
    /// Wall width, height (world units); output width, height (device px).
    extent: [f32; 4],
    /// Canvas zoom, offset / canvas size (x, y), saddle coefficient.
    sheet: [f32; 4],
    /// Canvas size (logical px), saddle fit, saddle on (1) or off (0).
    saddle: [f32; 4],
    /// Focus depth, blur radius per unit of |1 − focus/depth|, blur limit, pyramid_ready.
    lens: [f32; 4],
    /// Wave center (xy), cursor (zw) in canvas logical px.
    wave_points: [f32; 4],
    /// Amplitude, phase, wavelength, falloff.
    wave_params: [f32; 4],
    /// Up to 8 splash rings: x, y, radius, scaled amplitude.
    wave_rings: [[f32; 4]; 8],
    /// ring_count, linear_light (0 = premul sRGB, 1 = sRGB-encoded premul linear), native page, 0.
    wave_meta: [u32; 4],
    /// Content gloss & rounded-shadow radius: [strength, tilt_x (rad), tilt_y (rad), corner_radius_px].
    pub(super) content_gloss: [f32; 4],
    /// Edge shadow & transparent inset margin: [shadow_strength, shadow_width_px, margin_u, margin_v].
    edge_shadow: [f32; 4],
}

impl Wall {
    /// The wall and its nested light pass share one texel grid. Keep the
    /// original camera, including the extra coverage for the saddle.
    pub(super) fn page_raster(&self, frame: gpu_canvas::Frame) -> Option<(LayerRaster, [f32; 4])> {
        if !self.native_main || (self.tilt == Vec2::ZERO && self.curvature.abs() < 1e-6) {
            return None;
        }
        let [x, y, width, height] = frame.region();
        let region = graffitty_scene_core::adaptive_projection::native_page_region(
            Vec2::new(width, height), self.offset * frame.backing, self.zoom,
        )?;
        let [left, top, w, h] = region;
        let scale = self.zoom.recip();
        let raster = LayerRaster {
            extent: [(left + w).ceil() as u64, (top + h).ceil() as u64],
            scale,
            offset: point(ScaledPixels(left - x * scale), ScaledPixels(top - y * scale)),
        };
        Some((raster, region))
    }

    fn has_edge_margin(&self) -> bool {
        cfg!(not(native_metal)) && self.edge_margin.is_finite() && self.edge_margin > 0.
    }

    pub(super) fn camera_frame(&self, size: Vec2) -> Frame {
        self.frame
            .unwrap_or_else(|| lean_frame_shifted(size, self.tilt, self.dock_shift))
    }

    pub(super) fn warps_pointer(&self) -> bool {
        self.frame.is_some()
            || self.tilt != Vec2::ZERO
            || self.dock_shift != Vec2::ZERO
            || self.curvature.abs() >= 1e-6
            || self.has_edge_margin()
    }

    pub(super) fn at_rest(&self) -> bool {
        let blur = self.resolved_lens.map_or(self.blur, |l| l.blur_radius);
        let has_wave = self.wave.is_some_and(|w| w.amplitude != 0. || w.count > 0);
        let has_gloss = cfg!(not(native_metal)) && self.content_gloss.is_finite() && self.content_gloss > 0.;
        self.frame.is_none()
            && self.tilt == Vec2::ZERO
            && self.dock_shift == Vec2::ZERO
            && self.curvature.abs() < 1e-6
            && blur <= 0.
            && !has_wave
            && !has_gloss
            && !self.has_edge_margin()
            && (cfg!(native_metal) || self.edge_shadow[0] <= 0.)
    }

    /// Unprojects a window-space pointer position through this wall's lean,
    /// transparent edge margin inset, and saddle distortion back into canvas
    /// coordinates (`TerminalWorld._window_to_terminal`).
    pub(super) fn unproject(&self, bounds: Bounds<Pixels>, pos: Point<Pixels>) -> Option<Point<Pixels>> {
        if !self.warps_pointer() {
            return Some(pos);
        }
        let size = Vec2::new(f32::from(bounds.size.width), f32::from(bounds.size.height)).max(Vec2::ONE);
        let s = Vec2::new(
            (f32::from(pos.x) - f32::from(bounds.origin.x)) / size.x,
            (f32::from(pos.y) - f32::from(bounds.origin.y)) / size.y,
        );
        let frame = self.camera_frame(size);
        let [right, up, forward] = axes(&frame);
        let eye = frame.transform.translation;
        let t = ray_offset(frame.rect, s);
        let ray = forward + right * t.x + up * t.y;
        if ray.z >= -1e-6 {
            return None;
        }
        let wall_uv = Sheet::flat(size).intersect(eye, ray)?;
        if !(0. ..=1.).contains(&wall_uv.x) || !(0. ..=1.).contains(&wall_uv.y) {
            return None;
        }
        let mut uv = if self.has_edge_margin() {
            sheet_inset_unproject(wall_uv, size, self.edge_margin)?
        } else {
            wall_uv
        };
        if self.curvature.abs() >= 1e-6 {
            let zoom = self.zoom.max(0.001);
            let offset_uv = self.offset / size;
            let sheet_px = ((uv - offset_uv) / zoom) * size;
            let unproj_px = saddle_unproject(sheet_px, size, self.curvature)?;
            uv = (unproj_px / size) * zoom + offset_uv;
            if !(0. ..=1.).contains(&uv.x) || !(0. ..=1.).contains(&uv.y) {
                return None;
            }
        }
        Some(point(
            bounds.origin.x + px(uv.x * size.x),
            bounds.origin.y + px(uv.y * size.y),
        ))
    }

    /// Continuous inverse of [`Self::project`] that extrapolates past the page
    /// border and saddle silhouette instead of returning `None` in `edge_margin`.
    /// Used for active drags, pan deltas, and wheel/pinch zoom anchors so
    /// coordinates never snap back to raw window pixels across the page edge.
    pub(super) fn unproject_continuous(&self, bounds: Bounds<Pixels>, pos: Point<Pixels>) -> Option<Point<Pixels>> {
        if !self.warps_pointer() {
            return Some(pos);
        }
        let size = Vec2::new(f32::from(bounds.size.width), f32::from(bounds.size.height)).max(Vec2::ONE);
        let s = Vec2::new(
            (f32::from(pos.x) - f32::from(bounds.origin.x)) / size.x,
            (f32::from(pos.y) - f32::from(bounds.origin.y)) / size.y,
        );
        let frame = self.camera_frame(size);
        let [right, up, forward] = axes(&frame);
        let eye = frame.transform.translation;
        let t = ray_offset(frame.rect, s);
        let ray = forward + right * t.x + up * t.y;
        if ray.z >= -1e-6 {
            return None;
        }
        let wall_uv = Sheet::flat(size).intersect(eye, ray)?;
        let mut uv = if self.has_edge_margin() {
            sheet_inset_unproject_unclamped(wall_uv, size, self.edge_margin)?
        } else {
            wall_uv
        };
        if self.curvature.abs() >= 1e-6 {
            let zoom = self.zoom.max(0.001);
            let offset_uv = self.offset / size;
            let sheet_px = ((uv - offset_uv) / zoom) * size;
            let unproj_px = saddle_unproject_clamped(sheet_px, size, self.curvature);
            uv = (unproj_px / size) * zoom + offset_uv;
        }
        Some(point(
            bounds.origin.x + px(uv.x * size.x),
            bounds.origin.y + px(uv.y * size.y),
        ))
    }

    /// Forward-projects a canvas point through saddle, edge margin inset, and
    /// lean into window space (`TerminalWorld.sheet_window_fraction`), symmetric
    /// with `unproject`.
    pub(super) fn project(&self, bounds: Bounds<Pixels>, pos: Point<Pixels>) -> Option<Point<Pixels>> {
        if !self.warps_pointer() {
            return Some(pos);
        }
        let size = Vec2::new(f32::from(bounds.size.width), f32::from(bounds.size.height)).max(Vec2::ONE);
        let mut uv = Vec2::new(
            (f32::from(pos.x) - f32::from(bounds.origin.x)) / size.x,
            (f32::from(pos.y) - f32::from(bounds.origin.y)) / size.y,
        );
        if self.curvature.abs() >= 1e-6 {
            let zoom = self.zoom.max(0.001);
            let offset_uv = self.offset / size;
            let sheet_px = ((uv - offset_uv) / zoom) * size;
            let proj_px = saddle_project(sheet_px, size, self.curvature);
            uv = (proj_px / size) * zoom + offset_uv;
        }
        if self.has_edge_margin() {
            uv = sheet_inset_project(uv, size, self.edge_margin)?;
        }
        let frame = self.camera_frame(size);
        let [right, up, forward] = axes(&frame);
        let rel = wall_point(size, uv * size) - frame.transform.translation;
        let camera = Vec3::new(rel.dot(right), rel.dot(up), rel.dot(forward));
        let fraction = window_fraction(frame.rect, camera, NEAR)?;
        Some(point(
            bounds.origin.x + px(fraction.x * size.x),
            bounds.origin.y + px(fraction.y * size.y),
        ))
    }

    /// `size`: the canvas (logical px); `viewport`: its source texels;
    /// `output`: the pass's target (device px).
    pub(super) fn uniforms(&self, size: Vec2, viewport: [f32; 4], output: [f32; 2]) -> Uniforms {
        let size = size.max(Vec2::ONE);
        let frame = self.camera_frame(size);
        let [right, up, forward] = axes(&frame);
        let (extent, _) = wall_extent(size);
        let eye = frame.transform.translation;
        let v4 = |v: Vec3| [v.x, v.y, v.z, 0.];
        let curved = self.curvature.abs() >= 1e-6;
        let coefficient = if curved { saddle_coefficient(size, self.curvature) } else { 0. };
        let lens = if let Some(resolved) = self.resolved_lens {
            if resolved.blur_radius > 0. {
                [resolved.focus_depth.max(0.051), resolved.blur_radius / resolved.depth_range.max(MIN_DEPTH_RANGE), BLUR_LIMIT, 0.]
            } else {
                [resolved.focus_depth.max(0.051), 0., BLUR_LIMIT, 0.]
            }
        } else if self.blur > 0. {
            // TerminalEffects.update_lens: focus on the cursor; normalize to
            // the sheet's own depth range, its four corners.
            let focus = depth(&frame, wall_surface_point(size, self.focus, self.edge_margin)).max(0.051);
            let range = [Vec2::ZERO, Vec2::X, Vec2::Y, Vec2::ONE]
                .map(|c| {
                    depth(
                        &frame,
                        wall_surface_point(size, self.offset + c * size * self.zoom, self.edge_margin),
                    )
                    .max(0.051)
                })
                .into_iter()
                .fold(MIN_DEPTH_RANGE, |range, d| range.max((1. - focus / d).abs()));
            [focus, self.blur / range, BLUR_LIMIT, 0.]
        } else {
            [1., 0., BLUR_LIMIT, 0.]
        };
        let wave = self.wave.unwrap_or_default();
        let gloss = if self.content_gloss.is_finite() { self.content_gloss.max(0.) } else { 0. };
        let corner_radius = if self.corner_radius.is_finite() { self.corner_radius.max(0.) } else { 0. };
        let margin = if self.has_edge_margin() {
            edge_margin_uv(size, self.edge_margin)
        } else {
            Vec2::ZERO
        };
        Uniforms {
            viewport,
            rect: frame.rect,
            eye: v4(eye),
            right: v4(right),
            up: v4(up),
            forward: v4(forward),
            extent: [extent.x, extent.y, output[0], output[1]],
            sheet: [self.zoom.max(0.001), self.offset.x / size.x, self.offset.y / size.y, coefficient],
            saddle: [size.x, size.y, if curved { saddle_fit(size, self.curvature) } else { 1. }, curved as u8 as f32],
            lens,
            wave_points: [wave.center[0], wave.center[1], wave.cursor[0], wave.cursor[1]],
            wave_params: [wave.amplitude, wave.phase, wave.wavelength.max(0.001), wave.falloff.max(1.)],
            wave_rings: wave.rings,
            wave_meta: [wave.count.min(8), 0, 0, 0],
            content_gloss: [gloss, self.tilt.x, self.tilt.y, corner_radius],
            edge_shadow: [self.edge_shadow[0].clamp(0., 1.), self.edge_shadow[1].max(1.), margin.x, margin.y],
        }
    }
}

/// TerminalWorld._step_terminal_dof: the lens blur fades out over 0.35 s
/// while the camera flies (tab or session switch) and back over 0.25 s.
#[derive(Clone, Copy, Debug)]
pub(super) struct LensFade {
    from: f32,
    moving: bool,
    since: Option<Instant>,
}

impl Default for LensFade {
    fn default() -> Self {
        Self { from: 1., moving: false, since: None }
    }
}

impl LensFade {
    fn weight_at(&self, now: Instant) -> f32 {
        let target = if self.moving { 0. } else { 1. };
        let Some(since) = self.since else { return target };
        let duration = if self.moving { 0.35 } else { 0.25 };
        let t = (now.saturating_duration_since(since).as_secs_f32() / duration).clamp(0., 1.);
        let weight = t * t * t * (t * (t * 6. - 15.) + 10.);
        self.from + (target - self.from) * weight
    }

    /// Steer toward `moving`; returns the weight now.
    pub(super) fn step(&mut self, moving: bool, now: Instant) -> f32 {
        if moving != self.moving {
            self.from = self.weight_at(now);
            self.moving = moving;
            self.since = Some(now);
        }
        self.weight_at(now)
    }

    fn active(&self, now: Instant) -> bool {
        let Some(since) = self.since else { return false };
        let duration = if self.moving { 0.35 } else { 0.25 };
        now.saturating_duration_since(since).as_secs_f32() < duration
    }
}

/// TerminalEffects.transition_focus_depth: holds `from` during the first half
/// of a switch, then quintic-smoothsteps to `target` over the second half.
pub(super) fn transition_focus_depth(from: f32, target: f32, progress: f32) -> f32 {
    let u = ((progress.clamp(0., 1.) - 0.5) * 2.).clamp(0., 1.);
    let w = u * u * u * (u * (u * 6. - 15.) + 10.);
    from + (target - from) * w
}

/// TerminalEffects.blend_lens: blends `(blur_radius, depth_range, defocus_weight)`
/// with harmonic `depth_range` and linear `blur_radius` / `defocus_weight`.
pub(super) fn blend_lens(prev: [f32; 3], cur: [f32; 3], progress: f32) -> [f32; 3] {
    let w = progress.clamp(0., 1.);
    let blur = prev[0] + (cur[0] - prev[0]) * w;
    let inv_prev = 1. / prev[1].max(0.001);
    let inv_cur = 1. / cur[1].max(0.001);
    // Keep the smaller reciprocal intact when the last frame lands far away.
    let inv_range = inv_prev * (1. - w) + inv_cur * w;
    let range = (1. / inv_range.max(1e-6)).max(MIN_DEPTH_RANGE);
    let defocus = prev[2] + (cur[2] - prev[2]) * w;
    [blur, range, defocus]
}

#[derive(Clone, Copy, Debug)]
struct LensTransition {
    started: Instant,
    duration: f32,
    from_focus: f32,
    from_zoom: f32,
    from_optics: [f32; 3],
    /// The wall pose eases too (`PoseCarry`): focus and zoom are measured on
    /// it each frame instead of held from the departing one.
    follows_pose: bool,
}

/// A tab switch keeps the wall pose on screen, the typing lean included, and
/// eases it to the arriving tab's over the camera glide's clock.
#[derive(Clone, Copy, Debug)]
struct PoseCarry {
    from: WallPose,
    elapsed: f32,
    duration: f32,
    last: Instant,
}

impl PoseCarry {
    fn blend(&self, to: WallPose, lean: impl Fn(Vec2) -> Frame) -> WallPose {
        let from = self.from;
        if self.elapsed <= 0. {
            return from;
        }
        let w = graffitty_scene_core::transition_fade::phase_f32((self.elapsed / self.duration).clamp(0., 1.));
        let mix = |a: f32, b: f32| a + (b - a) * w;
        let tilt = from.tilt.lerp(to.tilt, w);
        let frame = (from.frame.is_some() || to.frame.is_some()).then(|| {
            let a = from.frame.unwrap_or_else(|| lean(from.tilt));
            let b = to.frame.unwrap_or_else(|| lean(to.tilt));
            Frame {
                transform: graffitty_scene_core::Pose {
                    translation: a.transform.translation.lerp(b.transform.translation, w),
                    rotation: a.transform.rotation.slerp(b.transform.rotation, w),
                },
                rect: std::array::from_fn(|i| mix(a.rect[i], b.rect[i])),
            }
        });
        WallPose {
            tilt,
            frame,
            curvature: mix(from.curvature, to.curvature),
            zoom: mix(from.zoom, to.zoom),
            offset: from.offset.lerp(to.offset, w),
            focus: from.focus.lerp(to.focus, w),
        }
    }
}

/// Flat 3D wall pose frozen alongside optics during a session switch bind wait.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct WallPose {
    pub tilt: Vec2,
    pub frame: Option<Frame>,
    pub curvature: f32,
    pub zoom: f32,
    pub offset: Vec2,
    pub focus: Vec2,
}

impl Default for WallPose {
    fn default() -> Self {
        Self {
            tilt: Vec2::ZERO,
            frame: None,
            curvature: 0.,
            zoom: 1.,
            offset: Vec2::ZERO,
            focus: Vec2::ZERO,
        }
    }
}

/// Full Flat 3D lens state.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct LensState {
    fade: LensFade,
    resolved: ResolvedLens,
    pose: WallPose,
    transition: Option<LensTransition>,
    frozen_bind: Option<ResolvedLens>,
    frozen_pose: Option<WallPose>,
    carry: Option<PoseCarry>,
}

impl LensState {
    /// Leave from the wall pose on screen, for `duration` seconds.
    pub(super) fn carry_pose(&mut self, now: Instant, duration: f32) {
        self.carry = Some(PoseCarry { from: self.pose, elapsed: 0., duration: duration.max(0.05), last: now });
        if let Some(transition) = &mut self.transition {
            transition.follows_pose = true;
        }
    }

    pub(super) fn drop_carry(&mut self) {
        self.carry = None;
    }

    /// One frame of the carried pose; `held` while the switch waits for the
    /// arriving panes. False once it has landed.
    pub(super) fn advance_carry(&mut self, now: Instant, held: bool) -> bool {
        let Some(carry) = &mut self.carry else { return false };
        if !held {
            carry.elapsed += now.saturating_duration_since(carry.last).as_secs_f32();
        }
        carry.last = now;
        if carry.elapsed >= carry.duration {
            self.carry = None;
        }
        self.carry.is_some()
    }

    /// The lean drawn when the camera's own is `live`.
    pub(super) fn carried_tilt(&self, live: Vec2) -> Vec2 {
        self.carried(WallPose { tilt: live, ..Default::default() }, |tilt| lean_frame_shifted(Vec2::ONE, tilt, Vec2::ZERO)).tilt
    }

    /// The pose drawn when the camera's own is `live`.
    fn carried(&self, live: WallPose, lean: impl Fn(Vec2) -> Frame) -> WallPose {
        self.carry.map_or(live, |carry| carry.blend(live, lean))
    }

    pub(super) fn resolved(&self) -> ResolvedLens {
        self.resolved
    }

    pub(super) fn active(&self, now: Instant) -> bool {
        self.transition.is_some() || self.fade.active(now)
    }

    /// True only while a switch lens transition is blending `focus_depth` and
    /// `depth_range` (unlike `active`, which also covers `LensFade`).
    pub(super) fn transitioning(&self) -> bool {
        self.transition.is_some()
    }

    /// The blend measures focus on the pose drawn, not on the departing one.
    pub(super) fn follows_pose(&self) -> bool {
        self.transition.is_some_and(|transition| transition.follows_pose)
    }

    /// Preview the lens optics after `finish_session_bind` has run for `elapsed`
    /// seconds of session flight (e.g. a `FlyAwayAndIn` landing handoff),
    /// without mutating live bind or transition state.
    pub(super) fn preview_session_flight(
        &self,
        start: Instant,
        blend_duration: f32,
        elapsed: f32,
        live_focus_depth: f32,
        live_depth_range: f32,
        live_zoom: f32,
    ) -> (ResolvedLens, bool) {
        let mut preview = *self;
        preview.finish_session_bind(start, blend_duration);
        let at = start + std::time::Duration::from_secs_f32(elapsed.max(0.));
        let resolved = preview.advance(
            at,
            true,
            true,
            live_focus_depth,
            live_depth_range,
            0.,
            0.,
            live_zoom,
        );
        (resolved, preview.transitioning())
    }

    /// Snapshot current optics on a non-instant tab switch.
    pub(super) fn begin_tab_switch(&mut self, now: Instant, duration: f32) {
        if self.resolved.blur_radius <= 1e-4 && self.resolved.defocus_weight <= 1e-4 {
            return;
        }
        self.transition = Some(LensTransition {
            started: now,
            duration: duration.max(0.05),
            from_focus: self.resolved.focus_depth,
            from_zoom: self.resolved.lens_zoom,
            from_optics: [self.resolved.blur_radius, self.resolved.depth_range, self.resolved.defocus_weight],
            follows_pose: false,
        });
    }

    /// Snapshot & freeze live lens and 3D wall pose while waiting for a session
    /// switch bind.
    pub(super) fn begin_session_bind(&mut self) {
        self.frozen_bind = Some(self.resolved);
        self.frozen_pose = Some(self.pose);
        self.transition = None;
        self.carry = None;
    }

    /// Release bind freeze and start arriving switch lens blend.
    pub(super) fn finish_session_bind(&mut self, now: Instant, duration: f32) {
        self.frozen_pose = None;
        let Some(captured) = self.frozen_bind.take() else {
            return;
        };
        if captured.blur_radius <= 1e-4 && captured.defocus_weight <= 1e-4 {
            return;
        }
        // Session switch clears blur immediately on the arriving sheet while
        // smoothly blending depth_range & defocus_weight out.
        self.transition = Some(LensTransition {
            started: now,
            duration: duration.max(0.05),
            from_focus: captured.focus_depth,
            from_zoom: captured.lens_zoom,
            from_optics: [0., captured.depth_range, captured.defocus_weight],
            follows_pose: false,
        });
    }

    pub(super) fn cancel_session_bind(&mut self) {
        self.frozen_bind = None;
        self.frozen_pose = None;
    }

    /// Resolve this frame's 3D wall pose, keeping the departing pose while
    /// waiting for a session switch bind even after `adaptive` resets.
    pub(super) fn resolve_pose(&mut self, live: WallPose, session_flight_active: bool) -> WallPose {
        if !session_flight_active {
            self.frozen_bind = None;
            self.frozen_pose = None;
        } else if let Some(frozen) = self.frozen_pose {
            self.pose = frozen;
            return frozen;
        }
        self.pose = live;
        live
    }

    /// Advance the lens one frame, computing `ResolvedLens` from live optics +
    /// active switch blend + `LensFade`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn advance(
        &mut self,
        now: Instant,
        moving: bool,
        session_flight_active: bool,
        live_focus_depth: f32,
        live_depth_range: f32,
        live_blur: f32,
        live_defocus_weight: f32,
        live_zoom: f32,
    ) -> ResolvedLens {
        if !session_flight_active {
            self.frozen_bind = None;
            self.frozen_pose = None;
        } else if let Some(frozen) = self.frozen_bind {
            self.resolved = frozen;
            return frozen;
        }
        let fade = self.fade.step(moving, now);
        // TerminalWorld: suppress live aperture during session flight.
        let cur_blur = if session_flight_active { 0. } else { live_blur * fade };
        let cur_defocus = if session_flight_active { 0. } else { live_defocus_weight * fade };
        let cur_optics = [cur_blur, live_depth_range.max(MIN_DEPTH_RANGE), cur_defocus];

        let resolved = if let Some(tr) = self.transition {
            let p = (now.saturating_duration_since(tr.started).as_secs_f32() / tr.duration).clamp(0., 1.);
            let smooth = p * p * (3. - 2. * p);
            let (focus_depth, lens_zoom) = if tr.follows_pose {
                (live_focus_depth, live_zoom)
            } else {
                (transition_focus_depth(tr.from_focus, live_focus_depth, p), tr.from_zoom + (live_zoom - tr.from_zoom) * smooth)
            };
            let [blur_radius, depth_range, defocus_weight] = blend_lens(tr.from_optics, cur_optics, smooth);
            if p >= 1. {
                self.transition = None;
            }
            ResolvedLens { focus_depth, blur_radius, depth_range, defocus_weight, lens_zoom }
        } else {
            ResolvedLens {
                focus_depth: live_focus_depth,
                blur_radius: cur_blur,
                depth_range: cur_optics[1],
                defocus_weight: cur_defocus,
                lens_zoom: live_zoom,
            }
        };
        self.resolved = resolved;
        resolved
    }
}

impl Desktop {
    /// EffectControl.weight with the config's own switch.
    fn flat_effect(&self, name: &str) -> f32 {
        if crate::effects::allowed(&self.settings.settings, name) { self.effect_weight(name) } else { 0. }
    }

    /// The saddle bend now, radians. Effects.frame: only the active state
    /// bends, and only a saddle (flat.conf's typing 1.5°); the floating
    /// world flattens it in overview.
    pub(super) fn flat_curvature(&self) -> f32 {
        if !self.terminal_world().has_3d_wall() || self.framing == framing::FrameMode::Overview {
            return 0.;
        }
        let sheet = self.settings.settings.effects.as_ref().and_then(|e| e.sheet.as_ref());
        if sheet.and_then(|s| s.typing_shape.clone()).unwrap_or(EffectShape::Saddle) != EffectShape::Saddle {
            return 0.;
        }
        (sheet.and_then(|s| s.curvature_deg).unwrap_or(1.5) as f32).to_radians()
            * self.adaptive.typing_weight()
            * self.flat_effect("sheet.curvature")
    }

    /// Advances the 3D wall lens state and builds this frame's `Wall`.
    pub(super) fn flat_wall(&mut self, window: &Window, dock_shift: Vec2, wave: Option<effects::FlatWave>) -> Wall {
        let (inputs, camera) = self.wall_inputs(window, dock_shift);
        let resolved = inputs.advance(&mut self.flat_lens);
        let Some(camera) = camera else {
            self.flat_lens.resolve_pose(WallPose::default(), inputs.session_active);
            return Wall::default();
        };
        let pose = self.flat_lens.resolve_pose(camera.pose, inputs.session_active);
        let effects_cfg = self.settings.settings.effects.as_ref();
        let sheet = effects_cfg.and_then(|e| e.sheet.as_ref());
        let has_wave = wave.is_some_and(|w| w.amplitude != 0. || w.count > 0);
        // External 3D worlds keep `Wall::at_rest()` true when idle so
        // `warp_scenery_canvas` owns rounded rest shading without a second
        // pass; once tilt, curvature, blur or wave activates the 3D wall, fold
        // scenery sheet shading into the single wall pass.
        let wall_active = !self.world.is_scenery()
            || pose.frame.is_some()
            || pose.tilt != Vec2::ZERO
            || dock_shift != Vec2::ZERO
            || pose.curvature.abs() >= 1e-6
            || resolved.blur_radius > 0.
            || has_wave;
        let (content_gloss, edge_shadow) = if wall_active {
            let gloss_base = sheet
                .and_then(|s| s.content_gloss)
                .map(|v| v as f32)
                .unwrap_or_else(|| {
                    if self.world.is_scenery() {
                        self.world_settings.scenery.sheet.content_gloss
                    } else {
                        0.
                    }
                })
                .max(0.);
            (
                gloss_base * self.effect_weight("sheet.gloss"),
                [
                    sheet.and_then(|s| s.edge_shadow).unwrap_or(0.) as f32 * self.effect_weight("sheet.shadow"),
                    sheet.and_then(|s| s.edge_shadow_width).unwrap_or(48.) as f32,
                ],
            )
        } else {
            (0., [0., 48.])
        };
        let corner_radius = if wall_active && self.world.is_scenery() {
            sheet
                .and_then(|s| s.corner_radius)
                .map(|v| v as f32)
                .unwrap_or(self.world_settings.scenery.sheet.corner_radius)
                .max(0.)
        } else {
            0.
        };
        Wall {
            native_main: cfg!(retained_ink) && self.framing == framing::FrameMode::Main && self.navigation.scale() == 1.,
            edge_shadow,
            edge_margin: camera.edge_margin,
            tilt: pose.tilt,
            dock_shift,
            frame: pose.frame,
            curvature: pose.curvature,
            zoom: pose.zoom,
            offset: pose.offset,
            focus: pose.focus,
            blur: resolved.blur_radius,
            resolved_lens: Some(resolved),
            wave,
            content_gloss,
            corner_radius,
        }
    }

    /// The lens `flat_wall` will resolve this frame, without advancing it.
    /// Sparks bake their depth of field while the panes draw, before
    /// `flat_wall` runs; this keeps them on the wall's optics instead of
    /// the previous frame's. Call it once the camera has advanced.
    pub(super) fn preview_flat_lens(&self, window: &Window, dock_shift: Vec2) -> ResolvedLens {
        let mut lens = self.flat_lens;
        self.wall_inputs(window, dock_shift).0.advance(&mut lens)
    }

    /// The lens `flat_wall` will resolve at the end of a `FlyAwayAndIn` flight
    /// (`elapsed` seconds after `finish_session_bind`), without mutating
    /// `self.flat_lens`. Keeps the arrival snapshot matched to handoff.
    pub(super) fn preview_session_handoff_lens(
        &self,
        window: &Window,
        dock_shift: Vec2,
        start: Instant,
        elapsed: f32,
    ) -> (ResolvedLens, bool) {
        let inputs = self.wall_inputs(window, dock_shift).0;
        self.flat_lens.preview_session_flight(
            start,
            SWITCH_LENS_DURATION,
            elapsed,
            inputs.focus_depth,
            inputs.depth_range,
            inputs.zoom,
        )
    }

    /// Where the 3D wall stands this frame: the typing camera's pose, or on
    /// its way there from the tab just left.
    pub(super) fn wall_pose(&self, size: Vec2, dock_shift: Vec2) -> WallPose {
        let camera = &self.adaptive;
        let (zoom, offset) = (camera.zoom(), camera.offset());
        self.flat_lens.carried(WallPose {
            tilt: camera.tilt(),
            frame: camera.wall_frame(size, dock_shift),
            curvature: camera.fitted_curvature(self.flat_curvature()),
            zoom,
            offset,
            focus: (camera.focus() - Vec2::Y * self.tab_bar_height()) * zoom + offset,
        }, |tilt| lean_frame_shifted(size, tilt, dock_shift))
    }

    /// This frame's live lens optics and, in 3D worlds, the wall camera.
    fn wall_inputs(&self, window: &Window, dock_shift: Vec2) -> (LensInputs, Option<WallCamera>) {
        let now = crate::session_transition::frame_instant();
        let session_active = self.session_flight.is_some();
        let moving = session_active || self.departure.is_some() || !self.retired_tabs.is_empty();
        if !self.terminal_world().has_3d_wall() {
            let inputs = LensInputs {
                now, moving, session_active,
                focus_depth: 1., depth_range: MIN_DEPTH_RANGE, blur: 0., defocus: 0., zoom: 1.,
            };
            return (inputs, None);
        }
        let vp = window.viewport_size();
        let size = Vec2::new(f32::from(vp.width), (f32::from(vp.height) - self.chrome_height()).max(1.)).max(Vec2::ONE);
        let effects_cfg = self.settings.settings.effects.as_ref();
        let sheet = effects_cfg.and_then(|e| e.sheet.as_ref());
        let edge_margin = if self.world.is_scenery() {
            0.
        } else {
            sheet.and_then(|s| s.edge_margin).unwrap_or(0.).max(0.) as f32
                / window.scale_factor().max(1.)
        };
        let camera = &self.adaptive;
        let pose = self.wall_pose(size, dock_shift);
        let WallPose { tilt, zoom, offset, focus, .. } = pose;
        let frame = pose.frame.unwrap_or_else(|| lean_frame_shifted(size, tilt, dock_shift));
        let live_focus_depth = depth(&frame, wall_surface_point(size, focus, edge_margin)).max(0.051);
        let live_depth_range = [Vec2::ZERO, Vec2::X, Vec2::Y, Vec2::ONE]
            .map(|c| depth(&frame, wall_surface_point(size, offset + c * size * zoom, edge_margin)).max(0.051))
            .into_iter()
            .fold(MIN_DEPTH_RANGE, |range, d| range.max((1. - live_focus_depth / d).abs()));
        // TerminalEffects.update_lens: 64 px per unit of dof_blur_amount.
        let amount = effects_cfg.and_then(|e| e.camera.as_ref()?.dof_blur_amount).unwrap_or(0.125) as f32;
        let live_blur = amount * 64. * zoom.max(1.) * camera.typing_weight() * self.flat_effect("camera.dof");
        let inputs = LensInputs {
            now,
            moving,
            session_active,
            focus_depth: live_focus_depth,
            depth_range: live_depth_range,
            blur: live_blur,
            defocus: camera.lens_weight(),
            zoom,
        };
        (inputs, Some(WallCamera { edge_margin, pose }))
    }
}

/// One frame's live lens optics (`LensState::advance` arguments).
struct LensInputs {
    now: Instant,
    moving: bool,
    session_active: bool,
    focus_depth: f32,
    depth_range: f32,
    blur: f32,
    defocus: f32,
    zoom: f32,
}

impl LensInputs {
    fn advance(&self, lens: &mut LensState) -> ResolvedLens {
        lens.advance(
            self.now,
            self.moving,
            self.session_active,
            self.focus_depth,
            self.depth_range,
            self.blur,
            self.defocus,
            self.zoom,
        )
    }
}

/// The Flat 3D wall camera `flat_wall` reads alongside the lens.
struct WallCamera {
    edge_margin: f32,
    pose: WallPose,
}

pub(super) type Snapshot = Rc<SurfaceState>;

#[derive(Default)]
pub(super) struct SurfaceState {
    scene: Cell<Option<gpui::FrameSnapshot>>,
    pending: Cell<Option<Rc<Cell<bool>>>>,
    rejected: Cell<bool>,
}

impl SurfaceState {
    pub(super) fn take(&self) -> Option<gpui::FrameSnapshot> {
        self.scene.take()
    }

    /// Another single-surface canvas pass (the shaded scenery sheet) keeps
    /// its pre-filter scene here for session departures, as the wall does.
    pub(super) fn keep(&self, scene: Option<gpui::FrameSnapshot>) {
        self.scene.set(scene);
    }
}

pub(super) struct Surface {
    pub snapshot: Snapshot,
    pub backdrop: Rgba,
    pub wall: Wall,
    pub record: Rc<Cell<Option<(Bounds<Pixels>, Wall)>>>,
}

impl Surface {
    fn hitbox_map(&self, bounds: Bounds<Pixels>) -> impl Fn(Point<Pixels>) -> Option<Point<Pixels>> + 'static + use<> {
        // GPUI tests hover before paint and keeps the previous frame's hitboxes
        // until swap. Predict from the last draw, then update only this frame.
        let projected = Rc::new(Cell::new(!self.snapshot.rejected.get()));
        self.snapshot.pending.set(Some(projected.clone()));
        let wall = self.wall;
        move |p| if projected.get() { wall.unproject(bounds, p) } else { Some(p) }
    }

    fn finish_projection(&self, bounds: Bounds<Pixels>, accepted: bool) {
        self.record.set(accepted.then_some((bounds, self.wall)));
        self.snapshot.rejected.set(!accepted);
        if let Some(projected) = self.snapshot.pending.take() {
            projected.set(accepted);
        }
    }
}

impl gpu_canvas::Pass for Surface {
    fn prepaint(&self, bounds: Bounds<Pixels>, child: &mut AnyElement, w: &mut Window, cx: &mut App) {
        if self.wall.warps_pointer() && !bounds.is_empty() {
            w.with_hitbox_unproject(
                bounds,
                self.hitbox_map(bounds),
                |w| child.prepaint(w, cx),
            );
        } else {
            child.prepaint(w, cx);
        }
    }
    fn paint(&self, frame: gpu_canvas::Frame, child: &mut AnyElement, w: &mut Window, cx: &mut App) {
        let bounds = frame.bounds;
        self.snapshot.take();
        if self.backdrop.a > 0. {
            w.paint_quad(fill(bounds, self.backdrop));
        }
        if bounds.is_empty() || self.wall.at_rest() {
            // Match the projected capture below. Replaying the backdrop inside
            // the fading sheet would tint it twice on the first switch frame.
            self.finish_projection(bounds, !bounds.is_empty());
            return w.paint_snapshot_source(|w| child.paint(w, cx));
        }
        let (raster, region) = match self.wall.page_raster(frame) {
            Some((raster, region)) => (Some(raster), region),
            None => (None, frame.region()),
        };
        let mut uniforms = self.wall.uniforms(
            Vec2::new(bounds.size.width.into(), bounds.size.height.into()),
            region,
            frame.extent().map(|n| n as f32),
        );
        uniforms.wave_meta[2] = u32::from(raster.is_some());
        let scene = w.paint_projected_layer(bounds, raster, |_, w| child.paint(w, cx), gpu_canvas::backend(|source, commands| {
            #[cfg(native_metal)]
            { metal_pass::render(source, commands, &uniforms).map(crate::objc2_bridge::layer) }
            #[cfg(not(native_metal))]
            { wgpu_pass::run(commands, source, &uniforms) }
        }));
        if self.wall.warps_pointer() && self.snapshot.rejected.get() != scene.is_none() {
            // Refresh the prepaint hover sample even if the pointer stays still.
            w.request_animation_frame();
        }
        self.finish_projection(bounds, scene.is_some());
        self.snapshot.scene.set(scene);
    }
}

#[cfg(native_metal)]
mod metal_pass {
    use super::Uniforms;
    use metal::{CommandBufferRef, MTLPixelFormat, RenderPipelineState, Texture, TextureRef};
    use std::{cell::RefCell, collections::BTreeMap};

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct BlurPass {
        region: [f32; 4],
        axis: [f32; 4],
        target: [f32; 4],
    }

    struct Pipelines {
        wall: RenderPipelineState,
        blur: RenderPipelineState,
    }

    struct PyramidPool {
        size: [u64; 2],
        temp_h: Vec<Texture>,
        blur_v: Vec<Texture>,
    }

    fn build_pipelines(device: &metal::DeviceRef, format: MTLPixelFormat) -> Result<Pipelines, String> {
        let library = device.new_library_with_source(include_str!("flat_world.metal"), &metal::CompileOptions::new())?;
        let vertex = library.get_function("wall_vertex", None)?;

        let wall_desc = metal::RenderPipelineDescriptor::new();
        wall_desc.set_vertex_function(Some(vertex.as_ref()));
        wall_desc.set_fragment_function(Some(library.get_function("wall_ink", None)?.as_ref()));
        wall_desc.color_attachments().object_at(0).unwrap().set_pixel_format(format);
        let wall = device.new_render_pipeline_state(&wall_desc)?;

        let blur_desc = metal::RenderPipelineDescriptor::new();
        blur_desc.set_vertex_function(Some(vertex.as_ref()));
        blur_desc.set_fragment_function(Some(library.get_function("blur_ink", None)?.as_ref()));
        blur_desc.color_attachments().object_at(0).unwrap().set_pixel_format(MTLPixelFormat::RGBA16Float);
        let blur = device.new_render_pipeline_state(&blur_desc)?;

        Ok(Pipelines { wall, blur })
    }

    fn alloc_tex(device: &metal::DeviceRef, format: MTLPixelFormat, w: u64, h: u64) -> Texture {
        let desc = metal::TextureDescriptor::new();
        desc.set_pixel_format(format);
        desc.set_width(w.max(1));
        desc.set_height(h.max(1));
        desc.set_storage_mode(metal::MTLStorageMode::Private);
        desc.set_usage(metal::MTLTextureUsage::RenderTarget | metal::MTLTextureUsage::ShaderRead);
        device.new_texture(&desc)
    }

    pub(super) fn render(source: &TextureRef, commands: &CommandBufferRef, uniforms: &Uniforms) -> Option<Texture> {
        thread_local! {
            static PIPELINES: RefCell<BTreeMap<(u64, u64), Option<Pipelines>>> = RefCell::default();
            static PYRAMIDS: RefCell<BTreeMap<u64, PyramidPool>> = RefCell::default();
        }
        let device = source.device();
        let format = source.pixel_format();
        let dev_id = device.registry_id();
        let (wall_pl, blur_pl) = PIPELINES.with_borrow_mut(|cache| {
            let entry = cache
                .entry((dev_id, format as u64))
                .or_insert_with(|| build_pipelines(device, format).inspect_err(|e| eprintln!("Flat 3D pipeline: {e}")).ok());
            entry.as_ref().map(|p| (p.wall.clone(), p.blur.clone()))
        })?;
        let out_w = (uniforms.extent[2] as u64).max(1);
        let out_h = (uniforms.extent[3] as u64).max(1);
        let mut uniforms = *uniforms;
        let run_pyramid = uniforms.lens[1] > 0.0;
        uniforms.lens[3] = if run_pyramid { 1.0 } else { 0.0 };

        let blur_levels: Vec<Texture> = PYRAMIDS.with_borrow_mut(|pools| {
            let pool = pools.entry(dev_id).or_insert_with(|| PyramidPool {
                size: [0, 0],
                temp_h: Vec::new(),
                blur_v: Vec::new(),
            });
            if pool.size != [out_w, out_h] || pool.temp_h.len() != 4 || pool.blur_v.len() != 4 {
                pool.size = [out_w, out_h];
                pool.temp_h.clear();
                pool.blur_v.clear();
                for k in 0..4u32 {
                    let lw = (out_w >> (k + 1)).max(1);
                    let lh = (out_h >> (k + 1)).max(1);
                    pool.temp_h.push(alloc_tex(device, MTLPixelFormat::RGBA16Float, lw, lh));
                    pool.blur_v.push(alloc_tex(device, MTLPixelFormat::RGBA16Float, lw, lh));
                }
            }
            if run_pyramid {
                let mut prev_region = uniforms.viewport;
                for k in 0..4usize {
                    let lw = (out_w >> (k + 1)).max(1) as f32;
                    let lh = (out_h >> (k + 1)).max(1) as f32;
                    let h_u = BlurPass {
                        region: prev_region,
                        // TerminalBlur: horizontal axis steps in destination texels
                        // (`1 / lw` = `prev_region[2] / lw` source texels) so each 2×
                        // downsample blurs isotropically (σ = 3,6,12,24).
                        axis: [(prev_region[2] / lw).max(1.0), 0.0, 0.0, if k == 0 { 1.0 } else { 0.0 }],
                        target: [lw, lh, 0.0, 0.0],
                    };
                    let pass_h = metal::RenderPassDescriptor::new();
                    let col_h = pass_h.color_attachments().object_at(0).unwrap();
                    col_h.set_texture(Some(&pool.temp_h[k]));
                    col_h.set_load_action(metal::MTLLoadAction::Clear);
                    col_h.set_clear_color(metal::MTLClearColor::new(0., 0., 0., 0.));
                    col_h.set_store_action(metal::MTLStoreAction::Store);
                    let enc_h = commands.new_render_command_encoder(pass_h);
                    enc_h.set_label("Flat 3D DoF pyramid H");
                    enc_h.set_render_pipeline_state(&blur_pl);
                    enc_h.set_fragment_bytes(0, std::mem::size_of::<BlurPass>() as u64, (&h_u as *const BlurPass).cast());
                    let in_tex: &TextureRef = if k == 0 { source } else { &pool.blur_v[k - 1] };
                    enc_h.set_fragment_texture(0, Some(in_tex));
                    enc_h.draw_primitives(metal::MTLPrimitiveType::TriangleStrip, 0, 4);
                    enc_h.end_encoding();

                    let v_u = BlurPass {
                        region: [0.0, 0.0, lw, lh],
                        axis: [0.0, 1.0, 1.0, 0.0],
                        target: [lw, lh, 0.0, 0.0],
                    };
                    let pass_v = metal::RenderPassDescriptor::new();
                    let col_v = pass_v.color_attachments().object_at(0).unwrap();
                    col_v.set_texture(Some(&pool.blur_v[k]));
                    col_v.set_load_action(metal::MTLLoadAction::Clear);
                    col_v.set_clear_color(metal::MTLClearColor::new(0., 0., 0., 0.));
                    col_v.set_store_action(metal::MTLStoreAction::Store);
                    let enc_v = commands.new_render_command_encoder(pass_v);
                    enc_v.set_label("Flat 3D DoF pyramid V");
                    enc_v.set_render_pipeline_state(&blur_pl);
                    enc_v.set_fragment_bytes(0, std::mem::size_of::<BlurPass>() as u64, (&v_u as *const BlurPass).cast());
                    enc_v.set_fragment_texture(0, Some(&pool.temp_h[k]));
                    enc_v.draw_primitives(metal::MTLPrimitiveType::TriangleStrip, 0, 4);
                    enc_v.end_encoding();

                    prev_region = [0.0, 0.0, lw, lh];
                }
            }
            pool.blur_v.clone()
        });

        let texture = alloc_tex(device, format, out_w, out_h);
        let pass = metal::RenderPassDescriptor::new();
        let color = pass.color_attachments().object_at(0)?;
        color.set_texture(Some(&texture));
        color.set_load_action(metal::MTLLoadAction::Clear);
        color.set_clear_color(metal::MTLClearColor::new(0., 0., 0., 0.));
        color.set_store_action(metal::MTLStoreAction::Store);
        let encoder = commands.new_render_command_encoder(pass);
        encoder.set_label("Flat 3D workspace wall");
        encoder.set_render_pipeline_state(&wall_pl);
        encoder.set_fragment_bytes(0, std::mem::size_of::<Uniforms>() as u64, (&uniforms as *const Uniforms).cast());
        encoder.set_fragment_texture(0, Some(source));
        for (i, tex) in blur_levels.iter().enumerate() {
            encoder.set_fragment_texture((i + 1) as u64, Some(tex));
        }
        encoder.draw_primitives(metal::MTLPrimitiveType::TriangleStrip, 0, 4);
        encoder.end_encoding();
        Some(texture)
    }

    /// The pass over a test texture, for the render tests below.
    #[cfg(test)]
    pub(super) fn render_for_tests(source: &TextureRef, commands: &CommandBufferRef, uniforms: &Uniforms) -> Texture {
        render(source, commands, uniforms).expect("pipeline")
    }
}

#[cfg(test)]
mod tests {
    use super::{
        LensFade, LensState, MIN_DEPTH_RANGE, NEAR, SWITCH_LENS_DURATION, Vec2, Vec3, Wall,
        WallPose, axes, blend_lens, contain_adaptive_tilt, depth, lean_frame, lean_frame_shifted,
        saddle_project, saddle_unproject, transition_focus_depth, wall_point,
    };
    use graffitty_scene_core::typing_camera::contain_projected;
    #[cfg(native_metal)]
    use super::metal_pass;
    use gpui::{Bounds, point, px, size};
    use std::time::{Duration, Instant};

    const SIZE: Vec2 = Vec2::new(1600., 958.);

    #[test]
    fn rejected_projection_keeps_pointer_and_hitboxes_flat_for_only_that_frame() {
        let bounds = Bounds::new(point(px(0.), px(40.)), size(px(SIZE.x), px(SIZE.y)));
        let surface = super::Surface {
            wall: Wall { tilt: Vec2::new(0.18, -0.1), ..Wall::default() },
            backdrop: Default::default(), snapshot: Default::default(), record: Default::default(),
        };
        let p = point(px(400.), px(300.));
        let warped = surface.wall.unproject(bounds, p).unwrap();
        assert_ne!(warped, p);
        let pointer = || surface.record.get().and_then(|(b, wall)| wall.unproject(b, p)).unwrap_or(p);
        let first = surface.hitbox_map(bounds);
        surface.finish_projection(bounds, true);
        let rejected = surface.hitbox_map(bounds);
        assert_eq!((first(p), pointer()), (Some(warped), warped));
        surface.finish_projection(bounds, false);
        assert_eq!((rejected(p), pointer()), (Some(p), p));
        assert_eq!(first(p), Some(warped));
        let recovered = surface.hitbox_map(bounds);
        assert_eq!(recovered(p), Some(p));
        surface.finish_projection(bounds, true);
        assert_eq!((recovered(p), pointer()), (Some(warped), warped));
        assert_eq!(rejected(p), Some(p));
    }

    #[test]
    fn an_upright_camera_sees_the_canvas_as_painted() {
        let frame = lean_frame(SIZE, Vec2::ZERO);
        let [right, up, forward] = axes(&frame);
        let eye = frame.transform.translation;
        for (s, canvas) in [(Vec2::ZERO, Vec2::ZERO), (Vec2::ONE, SIZE), (Vec2::new(0.25, 0.75), SIZE * Vec2::new(0.25, 0.75))] {
            let r = frame.rect;
            let t = Vec2::new(r[0] + s.x * r[2], r[1] + (1. - s.y) * r[3]);
            let ray = forward + right * t.x + up * t.y;
            let hit = eye + ray * (-eye.z / ray.z);
            let expected = wall_point(SIZE, canvas);
            assert!((hit - expected).length() < 1e-4, "{s:?}: {hit:?} vs {expected:?}");
        }
    }

    #[test]
    fn dock_parallax_shifts_eye_while_anchoring_flat_wall_corners() {
        let shift = Vec2::new(0.08, -0.04);
        let frame = lean_frame_shifted(SIZE, Vec2::ZERO, shift);
        assert!(frame.transform.translation.x.abs() > 0.1 && frame.transform.translation.y.abs() > 0.1);
        let [right, up, forward] = axes(&frame);
        let eye = frame.transform.translation;
        for (s, canvas) in [(Vec2::ZERO, Vec2::ZERO), (Vec2::ONE, SIZE)] {
            let r = frame.rect;
            let t = Vec2::new(r[0] + s.x * r[2], r[1] + (1. - s.y) * r[3]);
            let ray = forward + right * t.x + up * t.y;
            let hit = eye + ray * (-eye.z / ray.z);
            let expected = wall_point(SIZE, canvas);
            assert!((hit - expected).length() < 1e-3, "{s:?}: {hit:?} vs {expected:?}");
        }
    }

    #[test]
    fn a_lean_brings_the_cursor_side_closer() {
        let frame = lean_frame(SIZE, Vec2::new(-4f32.to_radians(), 0.));
        let left = depth(&frame, wall_point(SIZE, Vec2::new(0., SIZE.y * 0.5)));
        let right = depth(&frame, wall_point(SIZE, Vec2::new(SIZE.x, SIZE.y * 0.5)));
        assert!(right < left, "{right} vs {left}");
    }

    #[test]
    fn the_saddle_round_trips_and_keeps_the_centre() {
        let curvature = 24f32.to_radians();
        assert_eq!(saddle_project(SIZE * 0.5, SIZE, curvature), SIZE * 0.5);
        for p in [Vec2::new(100., 80.), Vec2::new(1400., 900.), Vec2::new(300., 700.)] {
            let shown = saddle_project(p, SIZE, curvature);
            assert!(shown != p);
            assert!((saddle_unproject(shown, SIZE, curvature).unwrap() - p).length() < 0.01, "{p:?}");
        }
        for corner in [Vec2::ZERO, SIZE, Vec2::new(SIZE.x, 0.), Vec2::new(0., SIZE.y)] {
            let shown = saddle_project(corner, SIZE, curvature);
            assert!(shown.x >= -0.01 && shown.y >= -0.01 && shown.x <= SIZE.x + 0.01 && shown.y <= SIZE.y + 0.01, "{shown:?}");
        }
    }

    #[test]
    fn wall_project_and_unproject_round_trip_with_lean_saddle_and_dock_shift() {
        let bounds = Bounds::new(point(px(0.), px(40.)), size(px(SIZE.x), px(SIZE.y)));
        let wall = Wall {
            tilt: Vec2::new(-6f32.to_radians(), 3f32.to_radians()),
            dock_shift: Vec2::new(0.05, -0.02),
            curvature: 8f32.to_radians(),
            zoom: 1.15,
            offset: Vec2::new(-60., -40.),
            ..Wall::default()
        };
        for p in [point(px(400.), px(300.)), point(px(1100.), px(620.)), point(px(800.), px(520.))] {
            let projected = wall.project(bounds, p).expect("projected");
            let back = wall.unproject(bounds, projected).expect("unprojected");
            assert!((f32::from(back.x) - f32::from(p.x)).abs() < 0.05, "{p:?} -> {projected:?} -> {back:?}");
            assert!((f32::from(back.y) - f32::from(p.y)).abs() < 0.05, "{p:?} -> {projected:?} -> {back:?}");
        }
    }

    /// Sweeping Flat 3D zoom across `[1.0, 2.0, 4.0, 6.0, 1.0]` on a 1600×1000 window
    /// preserves terminal pointer coordinates within `< 2.0 px` for both flat rest and
    /// tilted/curved walls.
    #[test]
    fn zoom_sweep_1x_to_6x_preserves_pointer_coordinates_within_two_pixels() {
        let canvas = Vec2::new(1600., 966.);
        let bounds = Bounds::new(point(px(0.), px(34.)), size(px(canvas.x), px(canvas.y)));
        let pane_origin = Vec2::new(120., 80.);
        let wanted_local = Vec2::new(19.5 * 9., 12.5 * 18.);
        let sheet_cursor = pane_origin + wanted_local;

        for (tilt, curvature) in [
            (Vec2::ZERO, 0.0_f32),
            (Vec2::new(-5f32.to_radians(), 2.5f32.to_radians()), 1.5f32.to_radians()),
        ] {
            for zoom in [1.0_f32, 2.0, 4.0, 6.0, 1.0] {
                let anchor = canvas * 0.35;
                let offset = anchor - sheet_cursor * zoom;
                let wall = Wall {
                    tilt,
                    curvature,
                    zoom,
                    offset,
                    focus: anchor,
                    ..Wall::default()
                };
                let uniforms = wall.uniforms(canvas, [0., 0., canvas.x, canvas.y], [canvas.x, canvas.y]);
                assert_eq!(uniforms.sheet[0], zoom);
                assert!(uniforms.sheet.iter().all(|v| v.is_finite()));
                assert!(uniforms.rect.iter().all(|v| v.is_finite()));

                let canvas_pt = point(
                    bounds.origin.x + px(offset.x + sheet_cursor.x * zoom),
                    bounds.origin.y + px(offset.y + sheet_cursor.y * zoom),
                );
                let screen_pt = wall
                    .project(bounds, canvas_pt)
                    .expect("cursor projects onto 1600x1000 wall");
                let back_canvas = wall
                    .unproject(bounds, screen_pt)
                    .expect("window click unprojects back onto canvas");
                let back_sheet = Vec2::new(
                    (f32::from(back_canvas.x) - f32::from(bounds.origin.x) - offset.x) / zoom,
                    (f32::from(back_canvas.y) - f32::from(bounds.origin.y) - offset.y) / zoom,
                );
                let actual_local = back_sheet - pane_origin;
                let err = actual_local.distance(wanted_local);
                assert!(
                    err < 2.0,
                    "{zoom}x zoom (tilt={tilt:?}, curv={curvature}): actual {actual_local:?} vs wanted {wanted_local:?} (err {err} px)"
                );
            }
        }
    }

    #[test]
    fn containment_gives_up_tilt_before_zoom() {
        let tilt = Vec2::new(-18f32.to_radians(), 10f32.to_radians());
        let middle: Vec<Vec2> = [[600., 400.], [1000., 560.]].map(Vec2::from).to_vec();
        assert_eq!(
            contain_adaptive_tilt(SIZE, [0., 0., 1., 1.], &middle, tilt, Vec2::ZERO).tilt_weight,
            1.
        );
        let visible = [0., 0.1, 1., 0.9];
        let full: Vec<Vec2> = (0..=8)
            .flat_map(|y| (0..=8).map(move |x| SIZE * Vec2::new(x as f32 / 8., 0.1 + 0.9 * y as f32 / 8.)))
            .collect();
        let contained = contain_adaptive_tilt(SIZE, visible, &full, tilt, Vec2::ZERO);
        let weight = contained.tilt_weight;
        assert!(weight > 0. && weight < 1., "{weight}");
        let frame = lean_frame(SIZE, tilt * weight);
        let points: Vec<Vec3> = full.iter().map(|p| wall_point(SIZE, *p)).collect();
        assert!(contain_projected(frame, &points, visible, NEAR).rect[2] <= frame.rect[2] * 1.00001);
        assert_eq!(contained.frame, contain_projected(frame, &points, visible, NEAR));

        // Overflowing even at zero tilt yields tilt_weight 0 and a widened contained frame.
        let overflow = [Vec2::ZERO, SIZE];
        let flat_overflow =
            contain_adaptive_tilt(SIZE, [0.1, 0.1, 0.8, 0.8], &overflow, tilt, Vec2::ZERO);
        assert_eq!(flat_overflow.tilt_weight, 0.);
        assert!(flat_overflow.frame.rect[2] > lean_frame(SIZE, Vec2::ZERO).rect[2] * 1.00001);

        // Non-zero dock shift uses the shifted base frame.
        let shift = Vec2::new(0.08, -0.04);
        let shifted = contain_adaptive_tilt(SIZE, visible, &full, tilt, shift);
        let shifted_frame = lean_frame_shifted(SIZE, tilt * shifted.tilt_weight, shift);
        assert!(
            contain_projected(shifted_frame, &points, visible, NEAR).rect[2]
                <= shifted_frame.rect[2] * 1.00001
        );

        // Hit testing (`project` <-> `unproject`) and `uniforms` all follow the
        // contained `Frame` (including flat-overflow zoom-out with zero tilt).
        let bounds = Bounds::new(point(px(0.), px(40.)), size(px(SIZE.x), px(SIZE.y)));
        for (test_tilt, test_shift, test_frame) in [
            (tilt * shifted.tilt_weight, shift, shifted.frame),
            (Vec2::ZERO, Vec2::ZERO, flat_overflow.frame),
        ] {
            let wall = Wall {
                tilt: test_tilt,
                dock_shift: test_shift,
                frame: Some(test_frame),
                curvature: 6f32.to_radians(),
                zoom: 1.1,
                offset: Vec2::new(-30., -20.),
                ..Wall::default()
            };
            assert!(wall.warps_pointer());
            assert!(!wall.at_rest());
            let uniforms = wall.uniforms(SIZE, [0., 0., SIZE.x, SIZE.y], [SIZE.x, SIZE.y]);
            assert_eq!(uniforms.rect, test_frame.rect);
            for p in [point(px(400.), px(300.)), point(px(1100.), px(620.)), point(px(800.), px(520.))] {
                let projected = wall.project(bounds, p).expect("projected");
                let back = wall.unproject(bounds, projected).expect("unprojected");
                assert!(
                    (f32::from(back.x) - f32::from(p.x)).abs() < 0.05
                        && (f32::from(back.y) - f32::from(p.y)).abs() < 0.05,
                    "{p:?} -> {projected:?} -> {back:?}"
                );
            }
        }
    }

    #[test]
    fn the_lens_fade_eases_out_and_back() {
        let start = Instant::now();
        let mut fade = LensFade::default();
        assert_eq!(fade.step(false, start), 1.);
        assert_eq!(fade.step(true, start), 1.);
        let half = fade.step(true, start + Duration::from_millis(175));
        assert!((half - 0.5).abs() < 0.01, "{half}");
        assert_eq!(fade.step(true, start + Duration::from_millis(400)), 0.);
        let back = start + Duration::from_millis(400);
        assert_eq!(fade.step(false, back), 0.);
        assert_eq!(fade.step(false, back + Duration::from_millis(250)), 1.);
    }

    #[test]
    fn the_previewed_lens_is_the_one_the_wall_resolves_this_frame() {
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);
        let inputs = |now, blur, focus| super::LensInputs {
            now,
            moving: false,
            session_active: false,
            focus_depth: focus,
            depth_range: 0.12,
            blur,
            defocus: 1.,
            zoom: 1.2,
        };
        let mut lens = LensState::default();
        inputs(at(0), 2., 20.).advance(&mut lens);
        lens.begin_tab_switch(at(0), 0.5);
        for (ms, blur, focus) in [(16, 4., 22.), (33, 6., 24.), (50, 8., 26.)] {
            let last = lens.resolved();
            // preview_flat_lens: a copy advanced with this frame's inputs.
            let mut copy = lens;
            let previewed = inputs(at(ms), blur, focus).advance(&mut copy);
            assert_eq!(lens.resolved(), last, "the preview leaves the lens alone");
            let drawn = inputs(at(ms), blur, focus).advance(&mut lens);
            assert_eq!(previewed, drawn, "sparks share the wall's optics at {ms} ms");
            assert_ne!(last, drawn, "the previous frame's lens lags at {ms} ms");
        }
    }

    #[test]
    fn session_bind_holds_the_captured_lens_until_flight_and_refocuses_on_fresh_input() {
        for typing in [false, true] {
            let mut lens = LensState::default();
            let start = Instant::now();
            let (radius, weight) = if typing { (8., 1.) } else { (0., 0.) };
            let captured = lens.advance(start, false, false, 25., 0.12, radius, weight, 1.2);
            lens.begin_session_bind();
            for ms in [16, 80, 400] {
                let preparing = lens.advance(start + Duration::from_millis(ms), true, true, 40., 0.4, 0., 0., 1.);
                assert_eq!(preparing, captured);
            }
            let began = start + Duration::from_millis(416);
            lens.finish_session_bind(began, 1.);
            let mut previous = weight;
            for frame in 0..=60 {
                let now = began + Duration::from_secs_f32(frame as f32 / 60.);
                let arriving = lens.advance(now, true, true, 40., 0.4, 8., 1., 1.);
                assert!(arriving.blur_radius.abs() < 0.001);
                assert!((0.0..=previous).contains(&arriving.defocus_weight));
                previous = arriving.defocus_weight;
                if typing && frame <= 30 {
                    assert_eq!(arriving.focus_depth, captured.focus_depth);
                }
                if typing && frame == 30 {
                    assert!((previous - 0.5).abs() < 0.001);
                }
                if frame == 60 {
                    assert_eq!(arriving.focus_depth, 40.);
                    assert_eq!(previous, 0.);
                }
            }
            let landed = began + Duration::from_secs(1);
            lens.advance(landed, false, false, 40., 0.4, 0., 0., 1.);
            let fresh = lens.advance(landed + Duration::from_millis(250), false, false, 42., 0.4, 8., 1., 1.);
            assert_eq!(fresh.focus_depth, 42.);
            assert_eq!(fresh.blur_radius, 8.);
        }
    }

    #[test]
    fn switch_lens_blends_smoothly_and_freezes_during_session_bind() {
        assert_eq!(transition_focus_depth(20., 30., 0.25), 20.);
        assert_eq!(transition_focus_depth(20., 30., 0.5), 20.);
        assert!((transition_focus_depth(20., 30., 0.75) - 25.).abs() < 1e-4);
        assert_eq!(transition_focus_depth(20., 30., 1.0), 30.);
        let mid = blend_lens([10., 0.1, 1.0], [0., 0.5, 0.0], 0.5);
        assert!((mid[0] - 5.).abs() < 1e-4);
        assert!((mid[1] - (1. / 6.)).abs() < 1e-4, "harmonic depth_range: {:?}", mid);
        assert!((mid[2] - 0.5).abs() < 1e-4);

        let t0 = Instant::now();
        let mut lens = LensState::default();
        let active = lens.advance(t0, false, false, 25., 0.12, 8., 1.0, 1.2);
        assert_eq!(active.blur_radius, 8.);
        // Mid-typing tab switch must not snap blur or defocus_weight to 0 on frame 1.
        lens.begin_tab_switch(t0, 1.0);
        let frame1 = lens.advance(t0 + Duration::from_millis(16), true, false, 30., MIN_DEPTH_RANGE, 0., 0., 1.0);
        assert!(frame1.blur_radius > 7.5 && frame1.defocus_weight > 0.9, "{frame1:?}");
        // Session bind freezes optics until started, then drops blur to 0 while easing defocus_weight.
        lens.begin_session_bind();
        let frozen = lens.advance(t0 + Duration::from_millis(100), true, true, 30., MIN_DEPTH_RANGE, 0., 0., 1.0);
        assert_eq!(frozen, frame1);
        lens.finish_session_bind(t0 + Duration::from_millis(100), 1.0);
        let arriving = lens.advance(t0 + Duration::from_millis(120), true, true, 30., MIN_DEPTH_RANGE, 8., 1.0, 1.0);
        assert_eq!(arriving.blur_radius, 0.);
        assert!(arriving.defocus_weight > 0.8, "{arriving:?}");
    }

    #[test]
    fn blend_lens_preserves_endpoints_and_first_frame_blur_for_distant_destination() {
        let departing = [8.0_f32, 0.0263, 1.0];
        let incoming = [0.0_f32, 100.0, 0.0];
        let start = blend_lens(departing, incoming, 0.0);
        let end = blend_lens(departing, incoming, 1.0);
        for i in 0..3 {
            assert!((start[i] - departing[i]).abs() < 1e-4, "start[{i}]: {start:?}");
            assert!((end[i] - incoming[i]).abs() < 1e-4, "end[{i}]: {end:?}");
        }
        let u = 1.0_f32 / 120.0;
        let w = u * u * (3.0 - 2.0 * u);
        let first = blend_lens(departing, incoming, w);
        assert!(
            first[0] / first[1] > (departing[0] / departing[1]) * 0.999,
            "distant destination must not drop first-frame departure blur: {first:?}"
        );
    }

    #[test]
    fn session_bind_freezes_departing_wall_pose_until_finished_or_cancelled() {
        let t0 = Instant::now();
        let mut lens = LensState::default();
        let tilt = Vec2::new(4f32.to_radians(), -3f32.to_radians());
        let departing = WallPose {
            tilt,
            frame: Some(lean_frame(SIZE, tilt)),
            curvature: 1.5f32.to_radians(),
            zoom: 1.2,
            offset: Vec2::new(-80., -30.),
            focus: Vec2::new(640., 360.),
        };
        let active = lens.advance(t0, false, false, 25., 0.12, 8., 1.0, 1.2);
        assert_eq!(lens.resolve_pose(departing, false), departing);

        // Bind wait after `select(None)` resets `adaptive` keeps both optics and 3D pose.
        lens.begin_session_bind();
        let wait_t = t0 + Duration::from_millis(32);
        assert_eq!(lens.advance(wait_t, true, true, 1., MIN_DEPTH_RANGE, 0., 0., 1.), active);
        assert_eq!(lens.resolve_pose(WallPose::default(), true), departing);

        // Starting the flight releases the frozen pose back to live neutral while blending optics.
        lens.finish_session_bind(wait_t, SWITCH_LENS_DURATION);
        let start_t = wait_t + Duration::from_millis(16);
        let arriving = lens.advance(start_t, true, true, 1., MIN_DEPTH_RANGE, 0., 0., 1.);
        assert_eq!(arriving.blur_radius, 0.);
        assert!(arriving.defocus_weight > 0.8, "{arriving:?}");
        assert_eq!(lens.resolve_pose(WallPose::default(), true), WallPose::default());
    }

    #[test]
    fn a_tab_switch_leaves_from_the_lean_on_screen_and_lands_flat() {
        let t0 = Instant::now();
        let mut lens = LensState::default();
        let tilt = Vec2::new(8f32.to_radians(), -4f32.to_radians());
        let departing = WallPose {
            tilt, frame: Some(lean_frame(SIZE, tilt)), curvature: 0.02,
            zoom: 1.8, offset: Vec2::new(-80., -30.), focus: Vec2::new(640., 360.),
        };
        let active = lens.advance(t0, false, false, 25., 0.12, 8., 1., 1.8);
        lens.resolve_pose(departing, false);
        lens.begin_tab_switch(t0, SWITCH_LENS_DURATION);
        lens.carry_pose(t0, 0.4);
        let flat = WallPose::default();
        let shown = |lens: &LensState| lens.carried(flat, |tilt| lean_frame(SIZE, tilt));

        // The wait for the arriving panes keeps the pose, focus and zoom on screen.
        let waited = t0 + Duration::from_millis(900);
        assert!(lens.advance_carry(waited, true));
        assert_eq!(shown(&lens), departing);
        let first = lens.advance(t0, true, false, 25., 0.12, 0., 0., 1.8);
        assert_eq!((first.focus_depth, first.lens_zoom), (active.focus_depth, 1.8));

        // Then it eases without a jump, focus measured on the pose drawn.
        let mut last = departing.tilt.length();
        for frame in 1..24 {
            assert!(lens.advance_carry(waited + Duration::from_millis(frame * 16), false));
            let now = shown(&lens).tilt.length();
            assert!(now <= last && last - now < departing.tilt.length() * 0.12, "{last} -> {now}");
            last = now;
        }
        assert!(!lens.advance_carry(waited + Duration::from_millis(400), false));
        assert_eq!(shown(&lens), flat);
        let moving = lens.advance(t0 + Duration::from_millis(200), true, false, 12., 0.12, 0., 0., 1.);
        assert_eq!((moving.focus_depth, moving.lens_zoom), (12., 1.));
    }

    #[test]
    fn preview_session_flight_resolves_destination_handoff_without_mutating_bind() {
        let t0 = Instant::now();
        let mut lens = LensState::default();
        let active = lens.advance(t0, false, false, 24.5, 0.12, 8., 1.0, 1.15);
        // First switch starts moving fade (active for 0.35s) and switch blend.
        lens.begin_session_bind();
        lens.finish_session_bind(t0, SWITCH_LENS_DURATION);
        let t1 = t0 + Duration::from_millis(100);
        let mid_first = lens.advance(t1, true, true, 30., MIN_DEPTH_RANGE, 0., 0., 1.0);
        assert!(mid_first.defocus_weight > 0.8 && lens.active(t1));

        // Interrupting switch freezes departing optics while fade is still active.
        lens.begin_session_bind();
        let start = t0 + Duration::from_millis(150);
        assert!(lens.active(start), "moving fade is still active during interrupt bind");
        assert!(!lens.transitioning(), "bind freeze has no active lens transition");

        // FlyAwayAndIn landing (2.1s > 1.6s) resolves clean destination optics.
        let (handoff, handoff_transitioning) =
            lens.preview_session_flight(start, SWITCH_LENS_DURATION, 2.1, 30., MIN_DEPTH_RANGE, 1.0);
        assert!(!handoff_transitioning);
        assert_eq!(handoff.defocus_weight, 0.);
        assert_eq!(handoff.blur_radius, 0.);
        assert_eq!(handoff.focus_depth, 30.);
        assert!((handoff.depth_range - MIN_DEPTH_RANGE).abs() <= f32::EPSILON);
        assert_eq!(handoff.lens_zoom, 1.0);

        // Previewing earlier than SWITCH_LENS_DURATION still reports blended transition state.
        let (early, early_transitioning) =
            lens.preview_session_flight(start, SWITCH_LENS_DURATION, 0.2, 30., MIN_DEPTH_RANGE, 1.0);
        assert!(early_transitioning);
        assert_eq!(early.blur_radius, 0.);
        assert!(early.defocus_weight > 0.5 && early.defocus_weight < mid_first.defocus_weight);

        // Live bind freeze remains untouched until `finish_session_bind`.
        assert_eq!(lens.advance(start, true, true, 30., MIN_DEPTH_RANGE, 0., 0., 1.0), mid_first);
        assert_ne!(active.focus_depth, 30.);
    }

    #[test]
    fn cancel_session_bind_and_cleared_flight_release_frozen_optics_and_pose() {
        let t0 = Instant::now();
        let mut lens = LensState::default();
        let tilt = Vec2::new(-3f32.to_radians(), 2f32.to_radians());
        let departing = WallPose {
            tilt,
            frame: Some(lean_frame(SIZE, tilt)),
            curvature: 1.5f32.to_radians(),
            zoom: 1.15,
            offset: Vec2::new(-40., -20.),
            focus: Vec2::new(500., 300.),
        };
        let active = lens.advance(t0, false, false, 22., 0.1, 6., 1.0, 1.15);
        assert_eq!(lens.resolve_pose(departing, false), departing);

        // Explicit cancellation (disabled switch effect / command mode change /
        // non-3D world) unfreezes immediately, even if a flight remains active.
        let mut cancelled_while_active = lens;
        cancelled_while_active.begin_session_bind();
        cancelled_while_active.cancel_session_bind();
        let t1 = t0 + Duration::from_millis(16);
        let live_while_active = cancelled_while_active.advance(t1, true, true, 10., MIN_DEPTH_RANGE, 0., 0., 1.0);
        assert_eq!(live_while_active.focus_depth, 10.);
        assert_eq!(live_while_active.blur_radius, 0.);
        assert_eq!(live_while_active.defocus_weight, 0.);
        assert_eq!(cancelled_while_active.resolve_pose(WallPose::default(), true), WallPose::default());

        lens.begin_session_bind();
        lens.cancel_session_bind();
        let live = lens.advance(t1, false, false, 10., MIN_DEPTH_RANGE, 0., 0., 1.0);
        assert_eq!(live.focus_depth, 10.);
        assert_eq!(live.blur_radius, 0.);
        assert_eq!(live.defocus_weight, 0.);
        assert_eq!(lens.resolve_pose(WallPose::default(), false), WallPose::default());

        // Clearing `session_flight` without `cancel_session_bind` (e.g. `session_closed`)
        // cannot leave `frozen_bind` or `frozen_pose` stuck on the next frame.
        let t2 = t1 + Duration::from_millis(16);
        assert_eq!(lens.advance(t2, false, false, 22., 0.1, 6., 1.0, 1.15), active);
        assert_eq!(lens.resolve_pose(departing, false), departing);
        lens.begin_session_bind();
        let t3 = t2 + Duration::from_millis(16);
        let recovered = lens.advance(t3, false, false, 12., MIN_DEPTH_RANGE, 0., 0., 1.0);
        assert_eq!(recovered.focus_depth, 12.);
        assert_eq!(recovered.blur_radius, 0.);
        assert_eq!(recovered.defocus_weight, 0.);
        assert_eq!(lens.resolve_pose(WallPose::default(), false), WallPose::default());
        // Stale freeze stays cleared even if a later frame has `session_flight_active == true`.
        let t4 = t3 + Duration::from_millis(16);
        let next = lens.advance(t4, true, true, 14., MIN_DEPTH_RANGE, 0., 0., 1.0);
        assert_eq!(next.focus_depth, 14.);
        assert_eq!(lens.resolve_pose(WallPose::default(), true), WallPose::default());
    }

    /// An idle window that resolves
    /// its pose before any ink/optics frame drops both frozen pose and frozen optics, and
    /// cancelling a bind before a tab switch leaves the tab switch blending cleanly without leaking
    /// the bind.
    #[test]
    fn stale_session_bind_releases_through_pose_before_advance_and_tab_switch_does_not_leak() {
        let t0 = Instant::now();
        let mut lens = LensState::default();
        let tilt = Vec2::new(-3f32.to_radians(), 2f32.to_radians());
        let departing = WallPose {
            tilt,
            frame: Some(lean_frame(SIZE, tilt)),
            curvature: 1.5f32.to_radians(),
            zoom: 1.15,
            offset: Vec2::new(-40., -20.),
            focus: Vec2::new(500., 300.),
        };
        let active = lens.advance(t0, false, false, 22., 0.1, 6., 1.0, 1.15);
        assert_eq!(lens.resolve_pose(departing, false), departing);

        lens.begin_session_bind();
        assert_eq!(lens.resolve_pose(WallPose::default(), true), departing);

        // Pose path runs first after the session flight clears, before any `advance`.
        assert_eq!(lens.resolve_pose(WallPose::default(), false), WallPose::default());
        let t1 = t0 + Duration::from_millis(16);
        let after_pose = lens.advance(t1, false, true, 12., MIN_DEPTH_RANGE, 0., 0., 1.0);
        assert_eq!(after_pose.focus_depth, 12.);
        assert_eq!(after_pose.blur_radius, 0.);
        assert_eq!(after_pose.defocus_weight, 0.);

        // Cancelling a pending bind into a tab switch hands off without leaking the frozen bind or pose.
        let mut tab_lens = LensState::default();
        let captured = tab_lens.advance(t0, false, false, 22., 0.1, 6., 1.0, 1.15);
        assert_eq!(captured, active);
        assert_eq!(tab_lens.resolve_pose(departing, false), departing);
        tab_lens.begin_session_bind();
        tab_lens.cancel_session_bind();
        let t_tab = t0 + Duration::from_millis(16);
        tab_lens.begin_tab_switch(t_tab, SWITCH_LENS_DURATION);
        assert!(tab_lens.transitioning());
        assert_eq!(tab_lens.resolve_pose(WallPose::default(), false), WallPose::default());

        let mid = tab_lens.advance(
            t_tab + Duration::from_secs_f32(SWITCH_LENS_DURATION * 0.75),
            true,
            false,
            10.,
            MIN_DEPTH_RANGE,
            0.,
            0.,
            1.0,
        );
        assert!(tab_lens.transitioning());
        assert!((mid.focus_depth - 16.).abs() < 1e-3, "mid focus_depth: {mid:?}");
        assert!(mid.blur_radius > 0. && mid.blur_radius < captured.blur_radius, "mid blur: {mid:?}");

        let done = tab_lens.advance(
            t_tab + Duration::from_secs_f32(SWITCH_LENS_DURATION),
            true,
            false,
            10.,
            MIN_DEPTH_RANGE,
            0.,
            0.,
            1.0,
        );
        assert!(!tab_lens.transitioning());
        assert_eq!(done.focus_depth, 10.);
        assert_eq!(done.blur_radius, 0.);
        assert_eq!(done.defocus_weight, 0.);
    }

    #[test]
    fn the_lens_focuses_on_the_cursor_and_blurs_the_far_edge_most() {
        let wall = Wall { tilt: Vec2::new(-4f32.to_radians(), 0.), focus: SIZE * Vec2::new(0.8, 0.5), blur: 8., ..Wall::default() };
        let uniforms = wall.uniforms(SIZE, [0., 0., SIZE.x, SIZE.y], [SIZE.x, SIZE.y]);
        let frame = lean_frame(SIZE, wall.tilt);
        let at = |x: f32| {
            let d = depth(&frame, wall_point(SIZE, Vec2::new(x, SIZE.y * 0.5)));
            ((1. - uniforms.lens[0] / d).abs() * uniforms.lens[1]).min(uniforms.lens[2])
        };
        assert!(at(SIZE.x * 0.8) < 0.01);
        assert!(at(0.) > at(SIZE.x), "the left edge is farthest from focus");
        assert!(at(0.) <= 8.01);
    }

    #[test]
    fn content_gloss_forces_wgpu_wall_pass_without_warping_pointer() {
        let wall = Wall { content_gloss: 0.5, ..Wall::default() };
        assert!(!wall.warps_pointer());
        assert_eq!(wall.at_rest(), cfg!(native_metal));

        let tilted = Wall { content_gloss: 0.5, tilt: Vec2::new(0.1, -0.2), ..Wall::default() };
        let uniforms = tilted.uniforms(SIZE, [0., 0., SIZE.x, SIZE.y], [SIZE.x, SIZE.y]);
        assert_eq!(uniforms.content_gloss, [0.5, 0.1, -0.2, 0.]);

        for invalid in [-0.25, f32::NAN, f32::INFINITY] {
            let w = Wall { content_gloss: invalid, ..Wall::default() };
            assert!(w.at_rest());
            assert_eq!(w.uniforms(SIZE, [0., 0., SIZE.x, SIZE.y], [SIZE.x, SIZE.y]).content_gloss[0], 0.);
        }
    }

    #[test]
    fn edge_margin_forces_wgpu_wall_pass_warps_pointer_and_round_trips() {
        let bounds = Bounds::new(point(px(0.), px(40.)), size(px(SIZE.x), px(SIZE.y)));

        for invalid in [0., -12., f32::NAN, f32::INFINITY] {
            let w = Wall { edge_margin: invalid, ..Wall::default() };
            assert!(w.at_rest());
            assert!(!w.warps_pointer());
            assert_eq!(w.uniforms(SIZE, [0., 0., SIZE.x, SIZE.y], [SIZE.x, SIZE.y]).edge_shadow[2..4], [0., 0.]);
        }

        let rest_margin = Wall { edge_margin: 40., ..Wall::default() };
        assert_eq!(rest_margin.at_rest(), cfg!(native_metal));
        assert_eq!(rest_margin.warps_pointer(), !cfg!(native_metal));
        let uniforms = rest_margin.uniforms(SIZE, [0., 0., SIZE.x * 2., SIZE.y * 2.], [SIZE.x * 2., SIZE.y * 2.]);
        if cfg!(not(native_metal)) {
            assert!((uniforms.edge_shadow[2] - 40. / SIZE.x).abs() < 1e-6);
            assert!((uniforms.edge_shadow[3] - 40. / SIZE.y).abs() < 1e-6);

            // Corners map inward by `edge_margin`; clicks inside the outer margin strip return None.
            let tl = rest_margin.project(bounds, point(px(0.), px(40.))).expect("top-left");
            assert!((f32::from(tl.x) - 40.).abs() < 1e-2 && (f32::from(tl.y) - 80.).abs() < 1e-2, "{tl:?}");
            let br = rest_margin.project(bounds, point(px(SIZE.x), px(40. + SIZE.y))).expect("bottom-right");
            assert!(
                (f32::from(br.x) - (SIZE.x - 40.)).abs() < 1e-2
                    && (f32::from(br.y) - (40. + SIZE.y - 40.)).abs() < 1e-2,
                "{br:?}"
            );
            assert!(rest_margin.unproject(bounds, point(px(20.), px(40. + SIZE.y * 0.5))).is_none());
            assert!(rest_margin.unproject(bounds, point(px(SIZE.x - 10.), px(40. + SIZE.y * 0.5))).is_none());
            assert!(rest_margin.unproject(bounds, point(px(SIZE.x * 0.5), px(55.))).is_none());
            assert!(rest_margin.unproject(bounds, point(px(SIZE.x * 0.5), px(40. + SIZE.y - 10.))).is_none());

            // Center stays fixed and arbitrary points round-trip under margin + tilt + dock + saddle.
            let combined = Wall {
                edge_margin: 40.,
                tilt: Vec2::new(6f32.to_radians(), -4f32.to_radians()),
                dock_shift: Vec2::new(0.15, -0.08),
                curvature: 12f32.to_radians(),
                zoom: 1.2,
                offset: Vec2::new(-60., -30.),
                ..Wall::default()
            };
            for wall in [rest_margin, combined] {
                for (fx, fy) in [(0.05, 0.08), (0.5, 0.5), (0.92, 0.85)] {
                    let p = point(px(SIZE.x * fx), px(40. + SIZE.y * fy));
                    let shown = wall.project(bounds, p).expect("projected");
                    let back = wall.unproject(bounds, shown).expect("unprojected");
                    assert!(
                        (f32::from(back.x) - f32::from(p.x)).abs() < 0.05
                            && (f32::from(back.y) - f32::from(p.y)).abs() < 0.05,
                        "{p:?} -> {shown:?} -> {back:?}"
                    );
                }
            }

            // Collapsed margin (half shorter edge) rejects projection and unprojection cleanly.
            let collapsed = Wall { edge_margin: SIZE.y * 0.5, ..Wall::default() };
            assert!(collapsed.project(bounds, point(px(SIZE.x * 0.5), px(40. + SIZE.y * 0.5))).is_none());
            assert!(collapsed.unproject(bounds, point(px(SIZE.x * 0.5), px(40. + SIZE.y * 0.5))).is_none());
            assert!(collapsed.unproject_continuous(bounds, point(px(SIZE.x * 0.5), px(40. + SIZE.y * 0.5))).is_none());

            // Continuous unproject extrapolates smoothly across the outer margin strip
            // instead of snapping back to raw window coordinates (e.g. during edge drags).
            let just_inside = rest_margin.unproject_continuous(bounds, point(px(41.), px(81.))).unwrap();
            let just_outside = rest_margin.unproject_continuous(bounds, point(px(39.), px(79.))).unwrap();
            assert!(f32::from(just_inside.x) > 0. && f32::from(just_outside.x) < 0., "{just_inside:?} vs {just_outside:?}");
            assert!(
                (f32::from(just_inside.x) - f32::from(just_outside.x) - 2. / (1. - 80. / SIZE.x)).abs() < 1e-2,
                "{just_inside:?} vs {just_outside:?}"
            );
            assert!(f32::from(just_inside.y) > 40. && f32::from(just_outside.y) < 40., "{just_inside:?} vs {just_outside:?}");
            let inside_pt = point(px(320.), px(40. + 240.));
            assert_eq!(rest_margin.unproject_continuous(bounds, inside_pt), rest_margin.unproject(bounds, inside_pt));
            assert_eq!(combined.unproject_continuous(bounds, inside_pt), combined.unproject(bounds, inside_pt));

            // Tilted DoF focus depth tracks the cursor's actual inset wall position.
            let focus_content = Vec2::new(120., 180.);
            let tilted_margin = Wall {
                edge_margin: 70.,
                tilt: Vec2::new(12f32.to_radians(), -8f32.to_radians()),
                focus: focus_content,
                blur: 16.,
                ..Wall::default()
            };
            let u = tilted_margin.uniforms(SIZE, [0., 0., SIZE.x, SIZE.y], [SIZE.x, SIZE.y]);
            let shown = tilted_margin
                .project(bounds, point(px(focus_content.x), px(40. + focus_content.y)))
                .expect("projected focus");
            let s = Vec2::new(
                f32::from(shown.x - bounds.origin.x) / SIZE.x,
                f32::from(shown.y - bounds.origin.y) / SIZE.y,
            );
            let frame = tilted_margin.camera_frame(SIZE);
            let [right, up, forward] = axes(&frame);
            let t = super::ray_offset(frame.rect, s);
            let ray = forward + right * t.x + up * t.y;
            let shader_depth = -frame.transform.translation.z / ray.z;
            assert!(
                (u.lens[0] - shader_depth).abs() < 1e-4,
                "focus depth {} must match cursor fragment depth {shader_depth}",
                u.lens[0]
            );
            let no_margin = Wall { edge_margin: 0., ..tilted_margin };
            let u_no_margin = no_margin.uniforms(SIZE, [0., 0., SIZE.x, SIZE.y], [SIZE.x, SIZE.y]);
            assert!((u.lens[0] - u_no_margin.lens[0]).abs() > 1e-3);
        }
    }

    #[test]
    fn scenery_wall_stays_at_rest_when_idle_and_roundtrips_projection_when_tilted() {
        let rest = Wall::default();
        assert!(rest.at_rest());
        assert!(!rest.warps_pointer());

        let bounds = Bounds::new(point(px(0.), px(40.)), size(px(SIZE.x), px(SIZE.y)));
        let active = Wall {
            tilt: Vec2::new(4f32.to_radians(), -3f32.to_radians()),
            curvature: 1.5f32.to_radians(),
            zoom: 1.15,
            offset: Vec2::new(-80., -40.),
            focus: Vec2::new(640., 360.),
            blur: 8.,
            edge_margin: 0.,
            corner_radius: 18.,
            ..Wall::default()
        };
        assert!(!active.at_rest());
        assert!(active.warps_pointer());

        let u = active.uniforms(SIZE, [0., 0., SIZE.x, SIZE.y], [SIZE.x, SIZE.y]);
        assert!(u.lens[1] > 0., "tilted scenery wall must compute non-zero DoF radius");
        assert_eq!(u.content_gloss[3], 18., "active scenery wall must carry corner_radius for rounded shadow");
        let rest_u = rest.uniforms(SIZE, [0., 0., SIZE.x, SIZE.y], [SIZE.x, SIZE.y]);
        assert_eq!(rest_u.content_gloss[3], 0., "default wall keeps rectangular shadow radius 0");
        for (fx, fy) in [(0.15, 0.2), (0.5, 0.5), (0.85, 0.8)] {
            let p = point(px(SIZE.x * fx), px(40. + SIZE.y * fy));
            let shown = active.project(bounds, p).expect("projected");
            let back = active.unproject(bounds, shown).expect("unprojected");
            assert!(
                (f32::from(back.x) - f32::from(p.x)).abs() < 0.05
                    && (f32::from(back.y) - f32::from(p.y)).abs() < 0.05,
                "{p:?} -> {shown:?} -> {back:?}"
            );
        }
    }

    /// At the GPUI `Wall` adapter: extreme `MIN_ZOOM` (`0.05`) off-center
    /// `(0.82, 0.78)` typing approach produces finite `Wall::camera_frame`,
    /// finite shader `Uniforms`, and reversible
    /// `Wall::project`/`Wall::unproject` without projection fallback.
    #[test]
    fn extreme_minimum_overview_zoom_wall_uniforms_and_projection_stay_finite() {
        use graffitty_scene_core::{
            adaptive_projection::{Flat3dTarget, FlatAdaptiveProjection, navigated_typing_fit},
            main_detent::{MIN_ZOOM, center_to_view, zoom_center_about},
            typing_camera::TypingCamera,
        };

        let bounds = Bounds::new(point(px(0.), px(40.)), size(px(SIZE.x), px(SIZE.y)));
        let anchor = SIZE * Vec2::new(0.82, 0.78);
        let mut center = SIZE * 0.5;
        let mut zoom = 0.8_f32;
        for _ in 0..6 {
            (center, zoom) = zoom_center_about(center, zoom, 0.54, anchor, SIZE);
        }
        assert!((zoom - MIN_ZOOM).abs() < 1e-6);

        let (nav_scale, nav_offset) = center_to_view(center, zoom, Vec2::ZERO, SIZE);
        let full = [0., 0., SIZE.x, SIZE.y];
        let (target_center, target_zoom) = navigated_typing_fit(
            SIZE, full, full, Vec2::new(9., 18.), 3., 1., (nav_scale, nav_offset),
        );
        let mut follow = TypingCamera::default();
        follow.configure(Vec2::splat(0.7), 1.);
        follow.unbounded_pan = true;
        follow.was_typing = true;
        follow.follow_rect = Some([nav_offset.x, nav_offset.y, SIZE.x * nav_scale, SIZE.y * nav_scale]);
        let cursor = nav_offset + SIZE * nav_scale * 0.75;
        let tilt = follow.framing_tilt(cursor, SIZE, target_zoom / nav_scale, 4f32.to_radians());
        let content_points = [Vec2::ZERO, Vec2::X, Vec2::Y, Vec2::ONE].map(|uv| wall_point(SIZE, uv * SIZE));
        let target = Flat3dTarget {
            center: target_center,
            zoom: target_zoom,
            tilt,
            content_points: &content_points,
            visible: [0., 0., 1., 1.],
            near: NEAR,
        };

        let mut projection = FlatAdaptiveProjection::default();
        for tick in 0..24 {
            let pose = projection.project_3d(
                SIZE, Vec2::ZERO, nav_scale, nav_offset, Some(target), 1. / 60., 0.22, 1.5, None,
            );
            let wall = Wall {
                frame: projection.wall_frame(SIZE, Vec2::ZERO),
                tilt: pose.tilt,
                zoom: pose.zoom,
                offset: pose.offset,
                focus: SIZE * 0.5,
                blur: 8.,
                ..Wall::default()
            };
            let frame = wall.camera_frame(SIZE);
            assert!(
                frame.transform.translation.is_finite()
                    && frame.transform.rotation.is_finite()
                    && frame.rect.iter().all(|v| v.is_finite())
                    && frame.rect[2] > 0.
                    && frame.rect[3] > 0.
                    && frame.transform.translation.z > NEAR,
                "tick {tick}: invalid wall camera_frame {frame:?}"
            );
            let u = wall.uniforms(SIZE, [0., 0., SIZE.x, SIZE.y], [SIZE.x, SIZE.y]);
            for values in [
                u.viewport, u.rect, u.eye, u.right, u.up, u.forward, u.extent, u.sheet, u.saddle, u.lens,
                u.content_gloss, u.edge_shadow,
            ] {
                assert!(values.iter().all(|v| v.is_finite()), "tick {tick}: non-finite uniforms {u:?}");
            }
            for (fx, fy) in [(0.2, 0.25), (0.5, 0.5), (0.8, 0.75)] {
                let p = point(px(SIZE.x * fx), px(40. + SIZE.y * fy));
                let shown = wall.project(bounds, p).expect("wall project stays valid");
                let back = wall.unproject(bounds, shown).expect("wall unproject stays valid");
                assert!(
                    (f32::from(back.x) - f32::from(p.x)).abs() < 0.1
                        && (f32::from(back.y) - f32::from(p.y)).abs() < 0.1,
                    "tick {tick} ({fx},{fy}): {p:?} -> {shown:?} -> {back:?}"
                );
            }
        }
    }

    /// Across a Flat 3D Main View dock slide (hide and show), a non-zero
    /// `dock_shift` control moves off-sheet 3D anchors (in front and behind)
    /// past 0.25 px while pinning upright sheet corners, proving the check
    /// catches camera parallax; during the actual slide
    /// (`sliding_main_projection` + `TileSlide`), `Wall` keeps `dock_shift ==
    /// Vec2::ZERO` (invariant uniforms and 3D anchors), the sliding pane tracks
    /// the dock edge without backward steps, and every frame's shown pane
    /// center round-trips back to the laid-out pane center within 0.5 px.
    #[test]
    fn flat_3d_dock_slide_keeps_off_sheet_3d_anchors_and_wall_uniforms_invariant() {
        use crate::dock_slide::{main_rect, resting_placement, sliding_main_projection};
        use graffitty_scene_core::{main_detent::fit_in_insets, sheet_projection::window_fraction};
        use graffitty_workspace_core::{
            motion::DockSlide,
            tile_slide::{TileSlide, sliding_area},
        };

        let bounds = Bounds::new(point(px(0.), px(40.)), size(px(SIZE.x), px(SIZE.y)));
        let walls = [
            Wall::default(),
            Wall {
                tilt: Vec2::new(3f32.to_radians(), -2f32.to_radians()),
                content_gloss: 0.35,
                edge_shadow: [0.25, 48.],
                focus: SIZE * 0.5,
                blur: 6.,
                ..Wall::default()
            },
        ];

        for wall in walls {
            assert_eq!(wall.dock_shift, Vec2::ZERO, "Flat 3D dock slide must not apply camera parallax");
            let frame0 = wall.camera_frame(SIZE);
            let baseline_uniforms = wall.uniforms(SIZE, [0., 0., SIZE.x, SIZE.y], [SIZE.x, SIZE.y]);

            // 7 fixed 3D anchors: 4
            // sheet corners + in front, behind, beside the sheet.
            let origin = wall_point(SIZE, Vec2::ZERO);
            let du = wall_point(SIZE, Vec2::new(SIZE.x, 0.)) - origin;
            let dv = wall_point(SIZE, Vec2::new(0., SIZE.y)) - origin;
            let centre = origin + (du + dv) * 0.5;
            let mut normal = du.cross(dv).normalize();
            if normal.dot(frame0.transform.translation - centre) < 0. {
                normal = -normal;
            }
            let span = du.length().max(dv.length());
            let eye_dist = (frame0.transform.translation - centre).dot(normal).max(0.001);
            let anchors = [
                origin,
                origin + du,
                origin + dv,
                origin + du + dv,
                centre + normal * (span * 0.25).min(eye_dist * 0.5),
                centre - normal * span * 0.5,
                origin + du * 1.25 + dv * 0.5,
            ];
            let project_3d = |w: &Wall, pt: Vec3| -> Vec2 {
                let f = w.camera_frame(SIZE);
                let [right, up, forward] = axes(&f);
                let rel = pt - f.transform.translation;
                let cam = Vec3::new(rel.dot(right), rel.dot(up), rel.dot(forward));
                window_fraction(f.rect, cam, NEAR).expect("3D anchor projects in front of near") * SIZE
            };
            let baseline_pts: Vec<Vec2> = anchors.iter().map(|&pt| project_3d(&wall, pt)).collect();

            // Positive control: a non-zero dock_shift changes wall uniforms and moves
            // off-plane 3D anchors (> 0.25 px) even while upright sheet corners stay fixed.
            let shifted = Wall { dock_shift: Vec2::new(0.15, 0.), ..wall };
            assert_ne!(
                shifted.uniforms(SIZE, [0., 0., SIZE.x, SIZE.y], [SIZE.x, SIZE.y]),
                baseline_uniforms,
                "control dock_shift must alter camera uniforms"
            );
            if wall.tilt == Vec2::ZERO {
                for idx in 0..4 {
                    let corner_drift = project_3d(&shifted, anchors[idx]).distance(baseline_pts[idx]);
                    assert!(
                        corner_drift <= 0.25,
                        "control upright sheet corner {idx} should stay fixed under dock_shift, drifted {corner_drift} px"
                    );
                }
            }
            for idx in [4, 5] {
                let parallax = project_3d(&shifted, anchors[idx]).distance(baseline_pts[idx]);
                assert!(
                    parallax > 0.25,
                    "control off-sheet 3D anchor {idx} must detect dock_shift parallax, got {parallax} px"
                );
            }

            // Drive both hide and show through production DockSlide + sliding_main_projection + TileSlide.
            let viewport = [SIZE.x, SIZE.y];
            let shown_insets = [308., 0., 0., 0.];
            let hidden_insets = [0.; 4];
            for (phase, start, target) in [
                ("hide", shown_insets, hidden_insets),
                ("show", hidden_insets, shown_insets),
            ] {
                let area = [
                    target[0],
                    40. + target[2],
                    SIZE.x - target[0] - target[1],
                    SIZE.y - target[2] - target[3],
                ];
                let pane = [area[0] + 8., area[1] + 8., area[2] - 16., area[3] - 16.];
                let laid_center = [pane[0] + pane[2] * 0.5, pane[1] + pane[3] * 0.5];
                let fit = fit_in_insets(viewport, target, area, area, 1.);
                let from = resting_placement(true, fit, area, viewport, [start, start], || fit);
                let path = DockSlide::new(start, target);
                let mut prev_left: Option<f32> = None;

                for step in 0..=24 {
                    let edges = path.sample(step as f32 / 60.);
                    let (projection, _) =
                        sliding_main_projection(fit, area, viewport, [start, target, edges], from);
                    assert!(
                        (projection.0 - 1.0).abs() < 1e-5,
                        "{phase} step {step}: local Main dock slide must stay at 1x, got {}",
                        projection.0
                    );

                    let on_screen = main_rect([0., 0., SIZE.x, SIZE.y], edges);
                    let current = sliding_area(area, projection, on_screen, area);
                    let slide = TileSlide::new(area, current, [pane]);
                    let shown_pane = slide.tile(pane);
                    let shown_left = projection.1 + (shown_pane[0] - area[0]) * projection.0;
                    let shown_right =
                        projection.1 + (shown_pane[0] + shown_pane[2] - area[0]) * projection.0;
                    assert!(
                        (shown_left - (edges[0] + 8.0)).abs() <= 0.5,
                        "{phase} step {step}: shown_left {shown_left} drifted from dock edge {}",
                        edges[0] + 8.0
                    );
                    assert!(
                        (shown_right - (SIZE.x - 8.0)).abs() <= 0.5,
                        "{phase} step {step}: shown_right {shown_right} drifted from {}",
                        SIZE.x - 8.0
                    );
                    if let Some(prev) = prev_left {
                        if target[0] < start[0] {
                            assert!(
                                shown_left <= prev + 1e-3,
                                "{phase} step {step}: backward step {prev} -> {shown_left}"
                            );
                        } else {
                            assert!(
                                shown_left >= prev - 1e-3,
                                "{phase} step {step}: backward step {prev} -> {shown_left}"
                            );
                        }
                    }
                    prev_left = Some(shown_left);

                    let shown_center = [
                        shown_pane[0] + shown_pane[2] * 0.5,
                        shown_pane[1] + shown_pane[3] * 0.5,
                    ];
                    if step == 3 {
                        assert!(
                            (shown_center[0] - laid_center[0]).abs() > 50.0,
                            "{phase} mid-slide must exercise non-identity TileSlide: {shown_center:?} vs {laid_center:?}"
                        );
                    }
                    if step == 24 {
                        assert!(slide.is_identity(), "{phase}: slide must finish at identity");
                        assert_eq!(shown_pane, pane, "{phase}: final pane must match laid-out pane");
                    }

                    // Pane center hit-test round-trip through Wall + TileSlide back to laid_center within 0.5 px.
                    let canvas_pt = point(
                        px(projection.1 + (shown_center[0] - area[0]) * projection.0),
                        px(40. + projection.2 + (shown_center[1] - area[1]) * projection.0),
                    );
                    let screen_pt = wall.project(bounds, canvas_pt).expect("pane center projects");
                    let back_canvas = wall.unproject(bounds, screen_pt).expect("pane center unprojects");
                    let back_sheet = [
                        area[0] + (f32::from(back_canvas.x) - projection.1) / projection.0,
                        area[1] + (f32::from(back_canvas.y) - 40. - projection.2) / projection.0,
                    ];
                    let laid = slide.laid_point(back_sheet);
                    let err =
                        ((laid[0] - laid_center[0]).powi(2) + (laid[1] - laid_center[1]).powi(2)).sqrt();
                    assert!(
                        err <= 0.5,
                        "{phase} step {step}: hit round-trip {laid:?} vs laid center {laid_center:?} (err {err} px)"
                    );
                    assert!(
                        laid[0] >= pane[0]
                            && laid[0] <= pane[0] + pane[2]
                            && laid[1] >= pane[1]
                            && laid[1] <= pane[1] + pane[3],
                        "{phase} step {step}: unprojected point {laid:?} left pane {pane:?}"
                    );
                }
            }
        }
    }

    /// Both
    /// wide (`1500×620`, 2× `750×310`) and tall (`900×1260`, 2× `450×630`)
    /// non-square viewports keep Flat 3D `Wall` camera uniforms and off-sheet 3D
    /// anchors invariant across hide/show dock slides while sliding pane edges
    /// monotonically and preserving `< 0.5 px` pointer hit-test round-trip.
    #[test]
    fn wide_and_tall_flat_3d_dock_slides_keep_3d_anchors_and_hit_testing_invariant() {
        use crate::dock_slide::{main_rect, resting_placement, sliding_main_projection};
        use graffitty_scene_core::{main_detent::fit_in_insets, sheet_projection::window_fraction};
        use graffitty_workspace_core::{
            motion::DockSlide,
            tile_slide::{TileSlide, sliding_area},
        };

        let shapes = [
            ("wide-1x", Vec2::new(1500., 580.), [260., 0., 0., 0.]),
            ("tall-1x", Vec2::new(900., 1220.), [260., 0., 0., 0.]),
            ("wide-2x-logical", Vec2::new(750., 270.), [120., 0., 0., 0.]),
            ("tall-2x-logical", Vec2::new(450., 590.), [120., 0., 0., 0.]),
        ];

        for (label, canvas, shown_insets) in shapes {
            let bounds = Bounds::new(point(px(0.), px(40.)), size(px(canvas.x), px(canvas.y)));
            let wall = Wall {
                tilt: Vec2::new(2.5f32.to_radians(), -1.5f32.to_radians()),
                focus: canvas * 0.5,
                blur: 4.,
                ..Wall::default()
            };
            assert_eq!(wall.dock_shift, Vec2::ZERO, "{label}: Flat 3D dock slide must not apply camera parallax");
            let baseline_uniforms = wall.uniforms(canvas, [0., 0., canvas.x, canvas.y], [canvas.x, canvas.y]);
            let frame0 = wall.camera_frame(canvas);
            let origin = wall_point(canvas, Vec2::ZERO);
            let du = wall_point(canvas, Vec2::new(canvas.x, 0.)) - origin;
            let dv = wall_point(canvas, Vec2::new(0., canvas.y)) - origin;
            let centre = origin + (du + dv) * 0.5;
            let mut normal = du.cross(dv).normalize();
            if normal.dot(frame0.transform.translation - centre) < 0. {
                normal = -normal;
            }
            let span = du.length().max(dv.length());
            let eye_dist = (frame0.transform.translation - centre).dot(normal).max(0.001);
            let off_sheet = [
                centre + normal * (span * 0.25).min(eye_dist * 0.5),
                centre - normal * span * 0.5,
            ];
            let project_3d = |w: &Wall, pt: Vec3| -> Vec2 {
                let f = w.camera_frame(canvas);
                let [right, up, forward] = axes(&f);
                let rel = pt - f.transform.translation;
                let cam = Vec3::new(rel.dot(right), rel.dot(up), rel.dot(forward));
                window_fraction(f.rect, cam, NEAR).expect("3D anchor projects") * canvas
            };
            let baseline_off = off_sheet.map(|pt| project_3d(&wall, pt));

            // Positive control: a non-zero dock_shift alters camera uniforms and moves
            // off-sheet 3D anchors past 0.25 px on every wide/tall viewport shape.
            let shifted = Wall { dock_shift: Vec2::new(0.15, 0.), ..wall };
            assert_ne!(
                shifted.uniforms(canvas, [0., 0., canvas.x, canvas.y], [canvas.x, canvas.y]),
                baseline_uniforms,
                "{label}: control dock_shift must alter camera uniforms"
            );
            for (idx, pt) in off_sheet.iter().enumerate() {
                let parallax = project_3d(&shifted, *pt).distance(baseline_off[idx]);
                assert!(
                    parallax > 0.25,
                    "{label}: control off-sheet 3D anchor {idx} must detect dock_shift parallax, got {parallax} px"
                );
            }

            let viewport = [canvas.x, canvas.y];
            let hidden_insets = [0.; 4];
            for (phase, start, target) in [
                ("hide", shown_insets, hidden_insets),
                ("show", hidden_insets, shown_insets),
            ] {
                let area = [
                    target[0],
                    40. + target[2],
                    canvas.x - target[0] - target[1],
                    canvas.y - target[2] - target[3],
                ];
                let pane = [area[0] + 8., area[1] + 8., area[2] - 16., area[3] - 16.];
                let laid_center = [pane[0] + pane[2] * 0.5, pane[1] + pane[3] * 0.5];
                let fit = fit_in_insets(viewport, target, area, area, 1.);
                let from = resting_placement(true, fit, area, viewport, [start, start], || fit);
                let path = DockSlide::new(start, target);
                let mut prev_left: Option<f32> = None;

                for step in 0..=24 {
                    let edges = path.sample(step as f32 / 60.);
                    let (projection, _) =
                        sliding_main_projection(fit, area, viewport, [start, target, edges], from);
                    assert!((projection.0 - 1.0).abs() < 1e-5, "{label} {phase} step {step}: 1x scale");

                    let on_screen = main_rect([0., 0., canvas.x, canvas.y], edges);
                    let current = sliding_area(area, projection, on_screen, area);
                    let slide = TileSlide::new(area, current, [pane]);
                    let shown_pane = slide.tile(pane);
                    let shown_left = projection.1 + (shown_pane[0] - area[0]) * projection.0;
                    let shown_right =
                        projection.1 + (shown_pane[0] + shown_pane[2] - area[0]) * projection.0;
                    assert!(
                        (shown_left - (edges[0] + 8.0)).abs() <= 0.5,
                        "{label} {phase} step {step}: shown_left {shown_left} vs {}",
                        edges[0] + 8.0
                    );
                    assert!(
                        (shown_right - (canvas.x - 8.0)).abs() <= 0.5,
                        "{label} {phase} step {step}: shown_right {shown_right} vs {}",
                        canvas.x - 8.0
                    );
                    if let Some(prev) = prev_left {
                        if target[0] < start[0] {
                            assert!(shown_left <= prev + 1e-3, "{label} {phase} step {step}: backward");
                        } else {
                            assert!(shown_left >= prev - 1e-3, "{label} {phase} step {step}: backward");
                        }
                    }
                    prev_left = Some(shown_left);

                    if step == 24 {
                        assert!(slide.is_identity(), "{label} {phase}: slide must finish at identity");
                        assert_eq!(shown_pane, pane, "{label} {phase}: final pane must match laid-out pane");
                    }

                    let shown_center = [
                        shown_pane[0] + shown_pane[2] * 0.5,
                        shown_pane[1] + shown_pane[3] * 0.5,
                    ];
                    let canvas_pt = point(
                        px(projection.1 + (shown_center[0] - area[0]) * projection.0),
                        px(40. + projection.2 + (shown_center[1] - area[1]) * projection.0),
                    );
                    let screen_pt = wall.project(bounds, canvas_pt).expect("projects");
                    let back_canvas = wall.unproject(bounds, screen_pt).expect("unprojects");
                    let back_sheet = [
                        area[0] + (f32::from(back_canvas.x) - projection.1) / projection.0,
                        area[1] + (f32::from(back_canvas.y) - 40. - projection.2) / projection.0,
                    ];
                    let laid = slide.laid_point(back_sheet);
                    let err = ((laid[0] - laid_center[0]).powi(2) + (laid[1] - laid_center[1]).powi(2)).sqrt();
                    assert!(err <= 0.5, "{label} {phase} step {step}: hit round-trip err {err} px");
                }
            }
        }
    }

    #[cfg(native_metal)]
    fn render(source: &[u8], size: [u64; 2], wall: Wall) -> Vec<u8> {
        let device = metal::Device::system_default().expect("Metal");
        let desc = metal::TextureDescriptor::new();
        desc.set_pixel_format(metal::MTLPixelFormat::BGRA8Unorm);
        desc.set_width(size[0]);
        desc.set_height(size[1]);
        desc.set_storage_mode(metal::MTLStorageMode::Shared);
        desc.set_usage(metal::MTLTextureUsage::ShaderRead);
        let texture = device.new_texture(&desc);
        texture.replace_region(metal::MTLRegion::new_2d(0, 0, size[0], size[1]), 0, source.as_ptr().cast(), size[0] * 4);
        let [w, h] = size.map(|v| v as f32);
        let uniforms = wall.uniforms(Vec2::new(w, h), [0., 0., w, h], [w, h]);
        let queue = device.new_command_queue();
        let commands = queue.new_command_buffer();
        let output = metal_pass::render_for_tests(&texture, commands, &uniforms);
        let read = device.new_texture(&desc);
        let origin = metal::MTLOrigin { x: 0, y: 0, z: 0 };
        let blit = commands.new_blit_command_encoder();
        blit.copy_from_texture(&output, 0, 0, origin, metal::MTLSize { width: size[0], height: size[1], depth: 1 }, &read, 0, 0, origin);
        blit.end_encoding();
        commands.commit();
        commands.wait_until_completed();
        let mut out = vec![0u8; (size[0] * size[1] * 4) as usize];
        read.get_bytes(out.as_mut_ptr().cast(), size[0] * 4, metal::MTLRegion::new_2d(0, 0, size[0], size[1]), 0);
        out
    }

    /// A horizontal ramp: red grows by 2 per column, opaque.
    #[cfg(native_metal)]
    fn ramp(size: [u64; 2]) -> Vec<u8> {
        (0..size[1]).flat_map(|_| (0..size[0]).flat_map(|x| [(x * 2) as u8, 0, 0, 255])).collect()
    }

    #[cfg(native_metal)]
    #[test]
    fn metal_wall_upright_is_the_canvas_and_a_lean_moves_it() {
        if metal::Device::system_default().is_none() {
            return;
        }
        let size = [96, 64];
        let source = ramp(size);
        let flat = render(&source, size, Wall { curvature: 1e-5, ..Wall::default() });
        for x in [0usize, 30, 95] {
            let row = 32 * 96 * 4;
            assert!((flat[row + x * 4] as i32 - (x * 2) as i32).abs() <= 1 && flat[row + x * 4 + 3] == 255, "x={x}");
        }
        let leaned = render(&source, size, Wall { tilt: Vec2::new(-18f32.to_radians(), 0.), ..Wall::default() });
        let corner_alpha = [leaned[3], leaned[(95 * 4 + 3) as usize], leaned[(63 * 96 * 4 + 3) as usize]];
        assert!(corner_alpha.iter().any(|a| *a < 255), "{corner_alpha:?}");
        let middle = &leaned[(32 * 96 + 48) * 4..(32 * 96 + 48) * 4 + 4];
        assert!(middle[3] == 255 && (middle[0] as i32 - 96).abs() < 24, "{middle:?}");
    }

    #[cfg(native_metal)]
    #[test]
    fn metal_wall_blurs_away_from_focus() {
        if metal::Device::system_default().is_none() {
            return;
        }
        let size = [96, 64];
        let source: Vec<u8> = (0..64).flat_map(|_| (0..96u32).flat_map(|x| if x / 8 % 2 == 0 { [255, 255, 255, 255] } else { [0, 0, 0, 255] })).collect();
        let wall = Wall { tilt: Vec2::new(-18f32.to_radians(), 0.), focus: Vec2::new(76., 32.), blur: 24., ..Wall::default() };
        let out = render(&source, size, wall);
        let sharpest = |from: usize| {
            let at = |x: usize| out[(32 * 96 + x) * 4] as i32;
            (from..from + 16).map(|x| (at(x) - at(x + 1)).abs()).max().unwrap()
        };
        let sharp = (0..95).map(|x| (source[x * 4] as i32 - source[x * 4 + 4] as i32).abs()).max().unwrap();
        assert!(sharpest(2) < sharpest(60) && sharpest(2) * 2 < sharp, "far side {} vs focus {}", sharpest(2), sharpest(60));
    }

    /// On Metal: clipping the wall viewport below the tab-bar band keeps
    /// upright and tilted+blurred pixels free of tab-bar bleed and leaves
    /// uncovered corners fully transparent.
    #[cfg(native_metal)]
    #[test]
    fn metal_wall_viewport_clip_keeps_body_free_of_tab_bar_bleed_and_preserves_transparent_outside() {
        let Some(device) = metal::Device::system_default() else {
            return;
        };
        const GREEN_BGRA: [u8; 4] = [0, 255, 0, 255];
        const MAGENTA_BGRA: [u8; 4] = [102, 38, 230, 255];
        let src_size = [96u64, 64];
        let bar_h = 16u64;
        let out_size = [96u64, 48];

        let mut source = Vec::with_capacity((src_size[0] * src_size[1] * 4) as usize);
        for y in 0..src_size[1] {
            let colour = if y < bar_h { GREEN_BGRA } else { MAGENTA_BGRA };
            for _ in 0..src_size[0] {
                source.extend_from_slice(&colour);
            }
        }
        let src_desc = metal::TextureDescriptor::new();
        src_desc.set_pixel_format(metal::MTLPixelFormat::BGRA8Unorm);
        src_desc.set_width(src_size[0]);
        src_desc.set_height(src_size[1]);
        src_desc.set_storage_mode(metal::MTLStorageMode::Shared);
        src_desc.set_usage(metal::MTLTextureUsage::ShaderRead);
        let texture = device.new_texture(&src_desc);
        texture.replace_region(
            metal::MTLRegion::new_2d(0, 0, src_size[0], src_size[1]),
            0,
            source.as_ptr().cast(),
            src_size[0] * 4,
        );

        let read_desc = metal::TextureDescriptor::new();
        read_desc.set_pixel_format(metal::MTLPixelFormat::BGRA8Unorm);
        read_desc.set_width(out_size[0]);
        read_desc.set_height(out_size[1]);
        read_desc.set_storage_mode(metal::MTLStorageMode::Shared);
        read_desc.set_usage(metal::MTLTextureUsage::ShaderRead);

        let run_clip = |wall: Wall| -> Vec<u8> {
            let [w, h] = out_size.map(|v| v as f32);
            let uniforms = wall.uniforms(Vec2::new(w, h), [0., bar_h as f32, w, h], [w, h]);
            let queue = device.new_command_queue();
            let commands = queue.new_command_buffer();
            let output = metal_pass::render_for_tests(&texture, commands, &uniforms);
            let read = device.new_texture(&read_desc);
            let origin = metal::MTLOrigin { x: 0, y: 0, z: 0 };
            let blit = commands.new_blit_command_encoder();
            blit.copy_from_texture(
                &output,
                0,
                0,
                origin,
                metal::MTLSize { width: out_size[0], height: out_size[1], depth: 1 },
                &read,
                0,
                0,
                origin,
            );
            blit.end_encoding();
            commands.commit();
            commands.wait_until_completed();
            let mut out = vec![0u8; (out_size[0] * out_size[1] * 4) as usize];
            read.get_bytes(
                out.as_mut_ptr().cast(),
                out_size[0] * 4,
                metal::MTLRegion::new_2d(0, 0, out_size[0], out_size[1]),
                0,
            );
            out
        };
        let at = |buf: &[u8], x: usize, y: usize| -> [u8; 4] {
            let idx = (y * out_size[0] as usize + x) * 4;
            buf[idx..idx + 4].try_into().unwrap()
        };

        let upright = run_clip(Wall { curvature: 0., ..Wall::default() });
        for y in 0..out_size[1] as usize {
            for x in 0..out_size[0] as usize {
                let px = at(&upright, x, y);
                assert_eq!(px[3], 255, "upright ({x},{y}) alpha");
                for c in 0..3 {
                    assert!(px[c].abs_diff(MAGENTA_BGRA[c]) <= 1, "upright ({x},{y}): {px:?}");
                }
            }
        }

        let tilted = run_clip(Wall {
            tilt: Vec2::new(-18f32.to_radians(), 0.),
            focus: Vec2::new(76., 24.),
            blur: 16.,
            ..Wall::default()
        });
        let center = at(&tilted, 48, 24);
        assert_eq!(center[3], 255, "tilted center opaque: {center:?}");
        assert!(center[2] > 200 && center[1] <= 44, "tilted center magenta: {center:?}");
        for y in 0..out_size[1] as usize {
            for x in 0..out_size[0] as usize {
                let px = at(&tilted, x, y);
                assert!(px[1] <= 44, "tilted ({x},{y}) leaked tab-bar green: {px:?}");
            }
        }
        let corners = [
            at(&tilted, 0, 0),
            at(&tilted, out_size[0] as usize - 1, 0),
            at(&tilted, 0, out_size[1] as usize - 1),
            at(&tilted, out_size[0] as usize - 1, out_size[1] as usize - 1),
        ];
        assert!(
            corners.contains(&[0, 0, 0, 0]),
            "tilted Metal wall must leave transparent backdrop gaps at outer corners: {corners:?}"
        );
    }
}
