//! Ease a flat workspace toward the occupied cells while the user types.
use super::*;
use graffitty_client_config::config::{EffectGroupLimit, EffectZoomMode};
use graffitty_scene_core::{
    adaptive_projection::{Flat3dTarget, FlatAdaptiveProjection, FlatCanvasPose, flat_goal_frame, flat_navigation_rebased, navigated_typing_fit},
    camera_motion::Frame as WallFrame,
    effects::DOF_BLUR_TINT,
    glam::{Vec2, Vec3},
    typing_camera::{
        FramingSettle, TypingCamera, adaptive_fit, contain_canvas, decay_step, gap_fraction, group_fit,
        hold_typing_frame, typing_steps,
    },
};
use graffitty_terminal_core::visible_area::VisibleArea;
use std::time::Instant;

/// Bench only (`dock_toggle`'s `--typing-fixed-step`): while armed, the
/// typing camera advances by exactly one `STEP` on each frame the bench
/// grants, and holds still on every other frame GPUI draws on its own. Off,
/// the camera runs on the wall clock as always.
#[cfg(all(target_os = "macos", feature = "terminal-bench"))]
pub(crate) mod bench_clock {
    use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};

    /// The camera's largest frame step (`advance_typing`), seconds.
    pub(crate) const STEP: f64 = 0.05;
    const OFF: u8 = 0;
    const ARMED: u8 = 1;
    const GRANTED: u8 = 2;
    static STATE: AtomicU8 = AtomicU8::new(OFF);
    /// Frames held since arming: GPUI's own draws between the bench's.
    static HELD: AtomicU64 = AtomicU64::new(0);

    pub(crate) enum Step {
        Wall,
        Fixed(f64),
        Hold,
    }

    pub(crate) fn arm(on: bool) {
        STATE.store(if on { ARMED } else { OFF }, Ordering::Relaxed);
        HELD.store(0, Ordering::Relaxed);
    }

    /// One step for the next camera frame. No-op while off.
    pub(crate) fn grant() {
        let _ = STATE.compare_exchange(ARMED, GRANTED, Ordering::Relaxed, Ordering::Relaxed);
    }

    /// Withdraws a grant no frame took; true if one was left.
    pub(crate) fn withdraw() -> bool {
        STATE.compare_exchange(GRANTED, ARMED, Ordering::Relaxed, Ordering::Relaxed).is_ok()
    }

    pub(crate) fn held() -> u64 {
        HELD.load(Ordering::Relaxed)
    }

    /// Pane zoom runs immediately before the camera and affects its framing.
    /// Read the same grant without consuming the camera's step.
    pub(crate) fn pane_step() -> Option<f32> {
        match STATE.load(Ordering::Relaxed) {
            GRANTED => Some(STEP as f32),
            ARMED => Some(0.),
            _ => None,
        }
    }

    pub(super) fn take() -> Step {
        match STATE.compare_exchange(GRANTED, ARMED, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => Step::Fixed(STEP),
            Err(OFF) => Step::Wall,
            Err(_) => {
                HELD.fetch_add(1, Ordering::Relaxed);
                Step::Hold
            }
        }
    }
}

#[derive(Default)]
pub struct Camera {
    pane: Option<u64>,
    since_input: f64,
    last: Option<Instant>,
    typing_camera: TypingCamera,
    projection: FlatAdaptiveProjection,
    lens_weight: f32,
    extra_zoom: f32,
    offset: Vec2,
    observed: Option<(Rc<Frame>, [i32; 4])>,
    grid: [u16; 2],
    settle: FramingSettle,
    /// A key arrived since the last frame: shake once (Flat2DWorld._typed_2d).
    shake: bool,
    /// Flat 3D's displayed lean (yaw, pitch), radians, in both zoom modes.
    tilt: Vec2,
    /// Where the lens focuses: the cursor, window coordinates at rest.
    focus: Vec2,
    /// Pre-toggle dock insets held while zoomed out / navigated so toggling
    /// side panels never moves an active typing camera.
    held_docks: graffitty_scene_core::main_detent::DockHold,
    /// Keys and IME edits so far: the next one ends a typing frame hold.
    keys: u64,
    /// The typing camera's last live frame, and the one a dock toggle keeps.
    frame_hold: FrameHold,
}

/// What a typing frame was aimed for: its key, pane, tab, sheet size and
/// navigation (scale, offset). Any change ends a hold.
#[derive(Clone, Copy, Debug, PartialEq)]
struct FrameContext {
    key: u64,
    pane: u64,
    tab: u64,
    sheet: Vec2,
    navigation: (f32, Vec2),
}

/// Follow inputs of the typing zoom mode's `TypingCamera`: follow rect,
/// cursor, visible rect and cell, window pixels.
type Follow = (Option<[f32; 4]>, Vec2, [f32; 4], Vec2);
/// The flat camera's aim: Flat 3D's destination frame on the un-navigated
/// sheet (`flat_goal_frame`, its lean included), and Flat 2D's zoom and
/// offset relative to navigation.
type FlatAim = (Option<WallFrame>, f32, Vec2);

/// One typing frame's camera inputs, with the docks and context it had.
#[derive(Default)]
struct TypingFrame {
    context: Option<FrameContext>,
    docks: [f32; 4],
    follow: Follow,
    aim: FlatAim,
}

/// Showing or hiding the docks while typing leaves the typing camera alone,
/// in Main View and navigated. The toggle changes the visible area at once,
/// then slides the panes and reflows the grid; each would re-aim the camera
/// mid-ease. It keeps aiming with the last typing frame before the toggle
/// until the next key, the end of typing, another pane, tab, sheet or
/// navigation, or a landed cursor outside the camera's visible area. A dock
/// change that rebases navigation with the view unchanged is not a change of
/// navigation: the kept frames are rebased with it (`rebase_navigation`), so
/// they aim at the same view on screen. The decision is
/// `typing_camera::hold_typing_frame`'s; this keeps the frames. Only the
/// camera's aim is held: the projection keeps easing toward it, and the
/// cursor, lens and hit testing stay live.
#[derive(Default)]
struct FrameHold {
    last: TypingFrame,
    held: TypingFrame,
    holding: bool,
    /// A live Flat 3D frame's content points, reused frame to frame.
    points: Vec<Vec3>,
    /// The last frame's inputs to the decision, for the bench.
    #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
    seen: (Option<FrameContext>, bool),
}

impl FrameHold {
    /// Whether this frame aims with the kept frame. Otherwise this frame is
    /// kept for a later hold, while typing and no slide moves the panes.
    fn begin(&mut self, typing: bool, context: FrameContext, sliding: bool, docks: [f32; 4], cursor_hidden: bool) -> bool {
        #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
        {
            self.seen = (Some(context), cursor_hidden);
        }
        let was = self.holding;
        let source = if was { &self.held } else { &self.last };
        let same_context = source.context == Some(context);
        let docks_changed = self.last.context.is_some() && docks != self.last.docks;
        self.holding = hold_typing_frame(typing, same_context, was, sliding, docks_changed, cursor_hidden);
        if self.holding {
            if !was {
                std::mem::swap(&mut self.held, &mut self.last);
            }
            self.last.context = None;
        } else {
            self.held.context = None;
            self.last.context = (typing && !sliding).then_some(context);
            self.last.docks = docks;
        }
        self.holding
    }
    fn clear(&mut self) {
        self.last.context = None;
        self.held.context = None;
        self.holding = false;
    }
    /// Navigation became `to` with the view on screen unchanged (a dock
    /// change while navigated): the kept frames aim at the same view. Flat
    /// 2D's aim is relative to navigation already; Flat 3D's destination
    /// moves with the content on the sheet (`flat_navigation_rebased`). A
    /// user's pan or zoom changes navigation without this, which ends a hold.
    fn rebase_navigation(&mut self, to: (f32, Vec2)) {
        for frame in [&mut self.last, &mut self.held] {
            let Some(context) = frame.context.as_mut().filter(|context| context.navigation != to) else { continue };
            if let Some(goal) = frame.aim.0.as_mut() {
                *goal = flat_navigation_rebased(*goal, context.sheet, context.navigation, to);
            }
            context.navigation = to;
        }
    }
    /// The typing zoom mode's follow inputs this frame: held, or `live`.
    fn follow(&mut self, live: Follow) -> Follow {
        if self.holding {
            return self.held.follow;
        }
        self.last.follow = live;
        live
    }
    /// The flat camera's aim this frame: held, or `live`.
    fn aim(&mut self, live: FlatAim) -> FlatAim {
        if self.holding {
            return self.held.aim;
        }
        self.last.aim = live;
        live
    }
    /// Where a live frame writes its Flat 3D content points.
    fn live_points(&mut self) -> &mut Vec<Vec3> {
        &mut self.points
    }
}

/// A dock slide moves the panes this frame: the slide, or the workspace image
/// it shows until the final layout (`WorkspaceView.holds_area_claim`). This
/// window's own area edits (Fit to Main View's claim, a claim after another
/// owner leaves, the keyboard) are layout changes the camera follows.
fn docks_moving(docks: &dock::DockLayout) -> bool {
    docks.slide.is_some() || docks.freeze.is_some()
}

/// The cursor cell lies outside `visible` grown by half a pixel
/// (`TypingFrameHold._hidden`). No visible area hides nothing.
fn cursor_outside(cursor: Vec2, cell: Vec2, visible: [f32; 4]) -> bool {
    if visible[2] <= 0. || visible[3] <= 0. {
        return false;
    }
    let (low, high) = (cursor - cell * 0.5, cursor + cell * 0.5);
    low.x < visible[0] - 0.5
        || low.y < visible[1] - 0.5
        || high.x > visible[0] + visible[2] + 0.5
        || high.y > visible[1] + visible[3] + 0.5
}

/// The presets/flat.conf `[state.typing]` (Mild), the frame a client.toml
/// without these keys types with; shake comes from Effects.FRAME_DEFAULTS.
pub(super) const TYPING_ZOOM: f64 = 1.15;
const TYPING_TILT_DEG: f64 = 4.;
const TYPING_DRIFT_PX: f64 = 2.;
const TYPING_DRIFT_SPEED: f64 = 0.7;
const TYPING_SHAKE_PX: f64 = 0.;
const TYPING_SHAKE_SECONDS: f64 = 0.18;
/// The presets/flat.conf `[scene.camera]` / `[scene.lighting]` (Mild) defaults
/// used when the active `"world"` profile leaves optics keys unset.
const DOF_BLUR_TINT_STRENGTH: f64 = 0.85;
const LIGHTING_STRENGTH: f64 = 0.6;
const LIGHTING_MINIMUM: f64 = 0.0;
const LIGHTING_MAXIMUM: f64 = 1.4;
const LIGHTING_COLOR: u32 = 0xfff0dc;
/// Effects `[scene.camera]` defaults for decay and zoom sensitivity.
const CAMERA_DECAY: f64 = 0.8;
const CAMERA_ZOOM_SENSITIVITY: f64 = 0.15;

/// A collapsed window can report a zero width or leave no canvas below its tabs.
fn canvas_size(viewport: Vec2, top: f32) -> Option<Vec2> {
    let size = viewport - Vec2::Y * top;
    (size.is_finite() && size.min_element() > 0.).then_some(size)
}

/// Visible workspace rectangle in window coordinates (`full` is the
/// viewport), below `tab_bar` and above `chrome_height`.
fn adaptive_visible_rect(full: Vec2, tab_bar: f32, chrome_height: f32, insets: [f32; 4]) -> [f32; 4] {
    let workspace_height = (full.y - chrome_height).max(1.);
    let [left, right, top, bottom] = insets;
    [
        left,
        top + tab_bar,
        (full.x - left - right).max(1.),
        (workspace_height - top - bottom).max(1.),
    ]
}

/// Normalize an sRGB color into luminance-preserving linear RGB multipliers.
fn normalized_linear_tint(color: Rgba) -> [f32; 3] {
    let rgb_lin = [color.r, color.g, color.b].map(linear);
    let luminance = (rgb_lin[0] * 0.2126 + rgb_lin[1] * 0.7152 + rgb_lin[2] * 0.0722).max(0.0001);
    rgb_lin.map(|c| c / luminance)
}

/// Resolves `(strength, minimum, maximum)` for [`InkLens`]. Personal 3D landscapes
/// apply `[worlds.<id>.lighting]` over `[effects.lighting]`; when a personal
/// landscape leaves a channel at its default, an explicit `[effects.lighting]`
/// value applies.
fn resolve_lighting_params(
    personal_landscape: bool,
    landscape: &graffitty_world_core::scenery::Lighting,
    effects_lighting: Option<&graffitty_client_config::config::EffectLighting>,
) -> (f32, f32, f32) {
    let default = graffitty_world_core::scenery::Lighting::default();
    let pick = |world_val: f32, default_val: f32, cfg_val: Option<f64>| -> f32 {
        if personal_landscape && (world_val - default_val).abs() > 1e-6 {
            world_val
        } else {
            cfg_val.map_or(default_val, |v| v as f32)
        }
    };
    let strength = pick(
        landscape.strength,
        default.strength,
        effects_lighting.and_then(|l| l.strength),
    )
    .max(0.);
    let maximum = pick(
        landscape.maximum,
        default.maximum,
        effects_lighting.and_then(|l| l.maximum),
    )
    .max(0.);
    let minimum = pick(
        landscape.minimum,
        default.minimum,
        effects_lighting.and_then(|l| l.minimum),
    )
    .clamp(0., 1.)
    .min(maximum);
    (strength, minimum, maximum)
}

/// Resolve `[effects.camera] zoom_sensitivity` relative to the 0.15 baseline.
fn zoom_sensitivity_scale(camera: Option<&graffitty_client_config::config::EffectCamera>) -> f64 {
    let sensitivity = camera
        .and_then(|c| c.zoom_sensitivity)
        .unwrap_or(CAMERA_ZOOM_SENSITIVITY)
        .max(0.);
    sensitivity / CAMERA_ZOOM_SENSITIVITY
}

/// Lean limit in radians: zero at rest or when tilt is not `allowed`.
fn typing_tilt_limit(
    typing: bool,
    allowed: bool,
    camera: Option<&graffitty_client_config::config::EffectCamera>,
) -> f32 {
    // `TypingCamera` leans toward an off-center cursor even when idle, so rest needs a zero limit.
    if !typing || !allowed {
        return 0.;
    }
    (camera.and_then(|c| c.tilt_limit_deg).unwrap_or(TYPING_TILT_DEG)).to_radians() as f32
}

/// Resolve `[effects.camera] decay`, falling back to `fallback` when unset.
fn resolve_camera_decay(camera:Option<&graffitty_client_config::config::EffectCamera>, fallback: f64) -> f32 {
    camera
        .and_then(|c| c.decay)
        .filter(|&d| d > 0.)
        .unwrap_or(fallback)
        .max(0.001) as f32
}
impl Camera {
    pub fn typed(&mut self, id: u64) {
        self.retarget(id);
        self.shake = true;
        self.keys = self.keys.wrapping_add(1);
    }

    /// Give the survivor a full idle interval without synthesizing a key.
    pub(super) fn after_close(&mut self, id: u64) {
        self.retarget(id);
        self.shake = false;
        self.frame_hold.clear();
    }

    fn retarget(&mut self, id: u64) {
        if self.pane != Some(id) {
            // Retarget from the displayed camera. Only the old terminal's grid
            // measurements and cursor anchor belong to the previous pane.
            self.observed = None;
            self.grid = [0; 2];
            self.settle = Default::default();
            self.typing_camera.cursor_anchor_set = false;
            self.typing_camera.cursor_anchor_pending = true;
            self.typing_camera.framing_returning = false;
        }
        let now = Instant::now();
        self.projection.resume();
        self.pane = Some(id);
        self.since_input = 0.;
        self.held_docks.release_camera();
        self.last.get_or_insert(now);
    }
    /// Side panels toggled while zoomed out: keep the pre-toggle dock insets
    /// for the typing camera until the next keystroke, navigation, tab switch,
    /// or return to Main View.
    pub(super) fn hold_docks(&mut self, tab: u64, view: (f32, f32, f32), insets: [f32; 4]) {
        self.held_docks.hold(true, insets, view, Some(tab));
    }
    /// Effective dock insets for the typing camera this frame.
    pub(super) fn dock_insets(
        &mut self,
        current: [f32; 4],
        frames_main: bool,
        tab: u64,
        view: (f32, f32, f32),
    ) -> [f32; 4] {
        self.held_docks.camera_insets(current, false, !frames_main, view, Some(tab))
    }
    /// Bench only: the typing frame hold this frame. Whether it holds, the
    /// cursor it judged hidden (navigated never counts), and the context it
    /// compared (key, pane, tab, navigation) with the held frame's.
    #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
    pub(crate) fn frame_hold_diagnostic(&self) -> serde_json::Value {
        let hold = &self.frame_hold;
        let context = |context: Option<FrameContext>| {
            context.map(|c| {
                serde_json::json!({ "key": c.key, "pane": c.pane, "tab": c.tab, "sheet": [c.sheet.x, c.sheet.y],
                                    "navigation": [c.navigation.0, c.navigation.1.x, c.navigation.1.y] })
            })
        };
        serde_json::json!({ "holding": hold.holding, "cursor_hidden": hold.seen.1, "context": context(hold.seen.0),
                            "held": context(hold.held.context), "last": context(hold.last.context) })
    }
    /// End the typing trigger: the camera eases back to rest, as when idle.
    pub fn cancel_typing(&mut self) {
        self.since_input = 1e9;
    }
    /// Transfer the displayed adaptive framing to manual navigation and freeze
    /// adaptive projection until typing resumes (`TerminalWorld.take_over_adaptive_camera`).
    pub fn take_over_navigation(&mut self) -> bool {
        let took = self.projection.take_over_navigation();
        self.extra_zoom = 0.;
        self.offset = Vec2::ZERO;
        self.tilt = Vec2::ZERO;
        self.focus = Vec2::ZERO;
        self.lens_weight = 0.;
        self.typing_camera = Default::default();
        self.observed = None;
        self.grid = [0; 2];
        self.settle = Default::default();
        self.shake = false;
        self.held_docks.release_camera();
        self.frame_hold.clear();
        self.cancel_typing();
        self.last = None;
        took
    }
    /// TerminalWorld.fx_typing: typing eased in over enter_duration, out
    /// over leave_duration.
    pub(super) fn typing_weight(&self) -> f32 {
        self.lens_weight
    }
    pub(super) fn fitted_curvature(&self, requested: f32) -> f32 {
        self.projection.fitted_curvature(requested)
    }
    pub(super) fn zoom(&self) -> f32 {
        1. + self.extra_zoom
    }
    pub(super) fn offset(&self) -> Vec2 {
        self.offset
    }
    pub(super) fn tilt(&self) -> Vec2 {
        self.tilt
    }
    /// The camera clock since the last key, seconds: each frame adds its
    /// time, at most 50 ms (`advance_typing`).
    pub(super) fn since_input(&self) -> f64 {
        self.since_input
    }
    /// Nothing left to ease: the camera reset itself at rest (core
    /// `is_at_rest`, typing over, lens out) or handed off to navigation.
    pub(super) fn idle(&self) -> bool {
        self.last.is_none()
    }
    pub(super) fn wall_frame(
        &self,
        size: Vec2,
        dock_shift: Vec2,
    ) -> Option<graffitty_scene_core::camera_motion::Frame> {
        self.projection.wall_frame(size, dock_shift)
    }
    pub(super) fn takeover_navigation(&self, size: Vec2, dock_shift: Vec2) -> Option<(f32, Vec2)> {
        self.projection.takeover_navigation(size, dock_shift)
    }
    /// The typing zoom mode drives its own controller. Drop the adaptive
    /// projection so a residual wall from before a zoom-mode switch never
    /// stays painted under that controller's zoom, offset and lean.
    fn release_projection(&mut self) {
        self.projection = FlatAdaptiveProjection::default();
    }
    pub(super) fn focus(&self) -> Vec2 {
        self.focus
    }
    pub(super) fn lens_weight(&self) -> f32 {
        self.lens_weight
    }
    pub fn project(&self, scale: f32, x: f32, y: f32) -> (f32, f32, f32) {
        let zoom = 1. + self.extra_zoom;
        (
            scale * zoom,
            x * zoom + self.offset.x,
            y * zoom + self.offset.y,
        )
    }
    fn bounds(&mut self, frame: &Rc<Frame>, graphics: bool, logical_cursor: Option<[u16; 2]>, now: u64) -> [i32; 4] {
        let grid = [frame.columns, frame.rows];
        if grid != self.grid {
            self.settle = Default::default();
            self.grid = grid;
        }
        if !self
            .observed
            .as_ref()
            .is_some_and(|(old, _)| Rc::ptr_eq(frame, old))
        {
            let mut area = VisibleArea::new(frame.columns, frame.rows, logical_cursor.map(|[x, y]| (x, y)));
            area.graphics_present = graphics;
            for (row, line) in frame.lines.iter().enumerate() {
                for cell in line {
                    area.observe(
                        cell.0,
                        row as u16,
                        cell.1,
                        !cell.2.trim().is_empty() || cell.5 & 24 != 0,
                        cell.4 != frame.background,
                    );
                }
            }
            let bounds = area.framing_bounds().map_or([0, 0, 1, 1], |b| {
                [
                    b.left.into(),
                    b.top.into(),
                    (b.right - b.left).into(),
                    (b.bottom - b.top).into(),
                ]
            });
            self.observed = Some((frame.clone(), bounds));
        }
        self.settle.observe(self.observed.as_ref().unwrap().1, now)
    }
}
fn ink_lens_active(
    has_3d_wall: bool,
    tilt: Vec2,
    defocus_weight: f32,
    effect_weight: f32,
    transitioning: bool,
) -> bool {
    has_3d_wall
        && (transitioning || tilt.length_squared() >= 1e-10)
        && effect_weight > 0.
        && defocus_weight > 0.001
}

fn ink_lens_focus_range(
    size: Vec2,
    depth0: f32,
    slope: Vec2,
    view_focus: Vec2,
    resolved: flat_world::ResolvedLens,
    transitioning: bool,
) -> (f32, f32) {
    if transitioning {
        return (resolved.focus_depth, resolved.depth_range);
    }
    let focus = depth0 + slope.dot(view_focus);
    let range = [Vec2::ZERO, Vec2::X * size.x, Vec2::Y * size.y, size]
        .into_iter()
        .map(|p| (1. - focus / (depth0 + slope.dot(p)).max(0.01)).abs())
        .fold(0.0263, f32::max);
    (focus, range)
}

impl Desktop {
    /// Configured `effects.camera.zoom_sensitivity`.
    #[allow(dead_code)]
    pub(super) fn camera_zoom_sensitivity(&self) -> f32 {
        self.settings
            .settings
            .effects
            .as_ref()
            .and_then(|e| e.camera.as_ref()?.zoom_sensitivity)
            .unwrap_or(CAMERA_ZOOM_SENSITIVITY)
            .max(0.) as f32
    }

    /// Configured `effects.camera.decay`.
    #[allow(dead_code)]
    pub(super) fn camera_decay(&self) -> f32 {
        self.settings
            .settings
            .effects
            .as_ref()
            .and_then(|e| e.camera.as_ref()?.decay)
            .filter(|&d| d > 0.)
            .unwrap_or(CAMERA_DECAY) as f32
    }

    pub(super) fn ink_lens(&self, window: &Window, dock_shift: Vec2) -> Option<InkLens> {
        self.ink_lens_for(
            window,
            dock_shift,
            self.flat_lens.resolved(),
            self.flat_lens.transitioning(),
        )
    }

    /// Destination ink lens for a `FlyAwayAndIn` arrival snapshot captured before
    /// `finish_session_bind`: matches the lens at landing handoff.
    pub(super) fn arrival_ink_lens(
        &self,
        window: &Window,
        dock_shift: Vec2,
        start: Instant,
        landing_seconds: f32,
    ) -> Option<InkLens> {
        let (resolved, transitioning) =
            self.preview_session_handoff_lens(window, dock_shift, start, landing_seconds);
        self.ink_lens_for(window, dock_shift, resolved, transitioning)
    }

    fn ink_lens_for(
        &self,
        window: &Window,
        dock_shift: Vec2,
        resolved: flat_world::ResolvedLens,
        transitioning: bool,
    ) -> Option<InkLens> {
        use graffitty_scene_core::{
            sheet_projection::{flat_base_frame, wall_extent},
            typing_camera::frame_sheet,
        };
        #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
        if self.terminal_world().has_3d_wall() && std::env::var_os("GRAFFITTY_TEST_FLIGHT_LENS").is_some() {
            return Some(InkLens::tilted_fixture());
        }
        let cfg = &self.settings.settings;
        let full = window.viewport_size();
        // The pose the wall draws this frame, not only the typing camera's.
        let view = self.wall_pose(
            Vec2::new(full.width.into(), (f32::from(full.height) - self.chrome_height()).max(1.)).max(Vec2::ONE),
            dock_shift,
        );
        // EffectControl.weight: the lens eases out and back in with its effects.
        let weight = self.effect_weight("camera.dof") * self.effect_weight("lighting");
        if !ink_lens_active(
            self.terminal_world().has_3d_wall(),
            view.tilt,
            resolved.defocus_weight,
            weight,
            transitioning,
        ) {
            return None;
        }
        let effects = cfg.effects.as_ref();
        let camera = effects.and_then(|e| e.camera.as_ref());
        let lighting = effects.and_then(|e| e.lighting.as_ref());
        let size = canvas_size(Vec2::new(full.width.into(), full.height.into()), 0.)?;
        let (extent, _) = wall_extent(size);
        let base = flat_base_frame(size, dock_shift);
        // The sheet point at the window's centre, from the canvas's 2D
        // zoom and offset (either zoom mode).
        let tab_bar = Vec2::Y * self.tab_bar_height();
        let zoom = resolved.lens_zoom.max(0.001);
        let pan = ((size * 0.5 - tab_bar - view.offset) / zoom + tab_bar) / size * 2. - Vec2::ONE;
        let pose = frame_sheet(
            base,
            zoom,
            pan,
            view.tilt,
            Vec3::ZERO,
            Vec3::X * extent.x,
            -Vec3::Y * extent.y,
        )
        .transform;
        let forward = pose.rotation * -Vec3::Z;
        let slope = Vec2::new(extent.x * forward.x, -extent.y * forward.y) / size;
        let depth0 = -pose.translation.dot(forward) - slope.dot(size * 0.5);
        let (focus, range) =
            // A leaning wall on its way to the next tab still has its focus point.
            ink_lens_focus_range(size, depth0, slope, (view.focus - view.offset) / view.zoom.max(0.001) + tab_bar, resolved,
                transitioning && !self.flat_lens.follows_pose());
        let tint = camera
            .and_then(|c| c.dof_blur_tint.as_ref())
            .and_then(|c| Rgba::try_from(c.as_str()).ok())
            .unwrap_or(rgb(DOF_BLUR_TINT));
        let light_color = lighting
            .and_then(|l| l.color.as_ref())
            .and_then(|c| Rgba::try_from(c.as_str()).ok())
            .unwrap_or(rgb(LIGHTING_COLOR));
        let (lighting_strength, minimum, maximum) = resolve_lighting_params(
            self.world.is_personal_landscape(),
            &self.world_settings.landscape.lighting,
            lighting,
        );
        Some(InkLens {
            depth0,
            slope,
            focus,
            range,
            tint: normalized_linear_tint(tint),
            light_tint: normalized_linear_tint(light_color),
            strength: resolved.defocus_weight * weight * lighting_strength,
            minimum,
            maximum,
            saturation: camera
                .and_then(|c| c.dof_blur_tint_strength)
                .unwrap_or(DOF_BLUR_TINT_STRENGTH)
                .clamp(0., 1.) as f32,
            zoom,
            offset: view.offset,
            tab_bar: self.tab_bar_height(),
        })
    }

    /// `anchor_navigation_on_resize` rebased navigation with the view on
    /// screen unchanged: a leaning Flat 3D camera moves with the content
    /// (`FlatAdaptiveProjection::rebase_navigation`).
    pub(super) fn rebase_adaptive_navigation(&mut self, window: &Window) {
        let viewport = window.viewport_size();
        let full = Vec2::new(viewport.width.into(), viewport.height.into());
        let Some(sheet_size) = canvas_size(full, self.chrome_height()) else { return };
        let (scale, offset) = (self.navigation.scale(), Vec2::from(self.navigation.offset()));
        // `advance_typing` projects with no dock shift.
        self.adaptive.projection.rebase_navigation(sheet_size, Vec2::ZERO, scale, offset);
        // As `advance_typing` reads navigation for the frame hold's context.
        self.adaptive.frame_hold.rebase_navigation((scale.max(0.01), offset));
    }

    pub(super) fn follow_close(&self) -> bool {
        // A manual takeover remains in charge until the next real input.
        !self.adaptive.projection.is_interrupted()
            && self.effect_allows("camera.zoom")
            && self.settings.settings.effects.as_ref().and_then(|e| e.camera.as_ref()?.zoom_mode)
                != Some(EffectZoomMode::Typing)
    }

    /// Keep a camera that still magnifies when a pane closes, even after a
    /// `SettleEffects` rule for the survivor's app: it eases out, never cuts.
    pub(super) fn keeps_camera_on_close(&self) -> bool {
        self.follow_close() || (self.adaptive.last.is_some() && !self.adaptive.projection.is_interrupted())
    }

    pub fn advance_typing(&mut self, window: &Window) -> bool {
        let Some(last) = self.adaptive.last else {
            return false;
        };
        let viewport = window.viewport_size();
        let full = Vec2::new(viewport.width.into(), viewport.height.into());
        if canvas_size(full, self.chrome_height()).is_none() {
            self.adaptive = Default::default();
            return false;
        }
        if self.graph.open || self.geometry.as_ref().is_some_and(|drag| drag.has_moved()) {
            self.adaptive = Default::default();
            return false;
        }
        let now = Instant::now();
        let effects = self.settings.settings.effects.as_ref();
        // Bench only: an armed clock steps the camera only on the bench's own draws.
        #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
        let bench_step = match bench_clock::take() {
            bench_clock::Step::Hold => return true,
            bench_clock::Step::Fixed(step) => Some(step),
            bench_clock::Step::Wall => None,
        };
        #[cfg(not(all(target_os = "macos", feature = "terminal-bench")))]
        let bench_step: Option<f64> = None;
        if self.pane != self.adaptive.pane {
            self.adaptive.cancel_typing();
            self.adaptive.shake = false;
        }
        let idle = effects
            .and_then(|s| s.behavior.as_ref()?.idle_after)
            .unwrap_or(1.5);
        // Graffitty advances both the camera and its idle timer by at most 50 ms per
        // frame.
        let elapsed = bench_step.unwrap_or_else(|| now.duration_since(last).as_secs_f64().min(0.05));
        self.adaptive.last = Some(now);
        // A step that crosses `idle_after` types until the crossing and idles
        // after it (`typing_steps`): the camera then eases the same at any
        // frame rate, not a whole late frame toward rest. A frame with no
        // time keeps typing, and its hold, until `idle_after`.
        let steps = typing_steps(self.adaptive.since_input, elapsed, idle);
        self.adaptive.since_input += elapsed;
        let mut moving = false;
        for (seconds, typing) in steps {
            moving = self.advance_typing_step(window, seconds, typing);
            if !moving {
                break;
            }
        }
        moving
    }

    /// One `elapsed` second step of the adaptive camera, typing or easing
    /// to rest. False once it rests (or cannot frame).
    fn advance_typing_step(&mut self, window: &Window, elapsed: f64, typing: bool) -> bool {
        let tab_bar = self.tab_bar_height();
        let viewport = window.viewport_size();
        let full = Vec2::new(viewport.width.into(), viewport.height.into());
        let Some(sheet_size) = canvas_size(full, self.chrome_height()) else {
            self.adaptive = Default::default();
            return false;
        };
        let window_full = full;
        let effects = self.settings.settings.effects.as_ref();
        let camera = effects.and_then(|s| s.camera.as_ref());
        // EffectControl.frame: without camera.zoom the destination is at
        // rest, and the camera eases there instead of cutting.
        let zoom_on = self.effect_allows("camera.zoom");
        let dt = elapsed as f32;
        let seconds_in = camera
            .and_then(|c| c.adaptive_zoom_in_seconds)
            .unwrap_or(10.) as f32;
        let seconds_out = camera
            .and_then(|c| c.adaptive_zoom_out_seconds)
            .unwrap_or(1.5) as f32;
        // Keep following the departing cursor until the idle motion lands.
        // Typing in the newly focused pane retargets the camera immediately.
        let Some(id) = self.adaptive.pane else { return false };
        let Some(tab) = self.tab else { return false };
        let Some(area) = self.tab_area(tab) else { return false };
        let Some(layout) = self.state.layout.tabs.get(&tab) else { return false };
        let (fit_scale, fit_ox, fit_oy) = self.fit_projection(window, area, self.framing);
        let (scale, ox, oy) = self.navigation.project(fit_scale, fit_ox, fit_oy);
        let inset = self
            .metadata
            .get(&id)
            .and_then(|m| m["content_insets"].as_array());
        let pad = |i: usize, default: f32| {
            inset
                .and_then(|v| v.get(i)?.as_f64())
                .map_or(default, |p| p as f32)
        };
        let workspace_height = (full.y - self.chrome_height()).max(1.);
        let current_insets = self.docks.insets(full.x, workspace_height);
        let frames_main = self.frames_main();
        let [left, right, top, bottom] =
            self.adaptive.dock_insets(current_insets, frames_main, tab, (scale, ox, oy));
        let visible_rect = adaptive_visible_rect(full, tab_bar, self.chrome_height(), [left, right, top, bottom]);
        let sheet_origin = Vec2::new(ox, oy + tab_bar);
        // Individual cells follow the pane as drawn. Grouped Main instead
        // reserves the landing footprint so the group stays steady on entry.
        let key = pane_id::address(id);
        let pose = self.pane_rects.get(&key).map(|rect| self.sample_pane(id, &key, *rect, area));
        let pane_scale = pose.map_or(1., |p| p.scale);
        let grid = Vec2::from_array(self.cell(id));
        let cell = grid * (pane_scale * scale);
        let project = |x, y| sheet_origin + Vec2::new(x - area[0], y - area[1]) * scale;
        let pane = pose.map(|p| {
            let [x, y, w, h] = p.rect;
            let origin = project(x, y);
            [origin.x, origin.y, w * scale, h * scale]
        });
        let cursor = pose.and_then(|p| {
            let mirror = self.mirrors.get(&id)?;
            let [col, row] = mirror.logical_cursor.filter(|_| !mirror.exited)?;
            let [x, y, _, _] = p.content([
                pad(0, 12.) + (col as f32 + 0.5) * grid.x,
                pad(1, 38.) + (row as f32 + 0.5) * grid.y, 0., 0.,
            ]);
            Some(project(x, y))
        }).unwrap_or(full * 0.5);
        let nav_scale = self.navigation.scale().max(0.01);
        let nav_offset = Vec2::from(self.navigation.offset());
        // A dock toggle while typing keeps the camera's last typing frame
        // (`FrameHold`), judged on the live docks. In Main View a landed
        // cursor behind a dock releases it. Navigated, a dock toggle never
        // moves the view: the frame stays until the next key or idle, even
        // with the cursor behind the dock the user revealed.
        let sliding = docks_moving(&self.docks);
        // `cursor` and `visible_rect` both live in window sheet coordinates.
        let context = FrameContext {
            key: self.adaptive.keys,
            pane: id,
            tab,
            sheet: sheet_size,
            navigation: (nav_scale, nav_offset),
        };
        // Dragging a dock's edge is no toggle: the camera follows live, so the
        // cursor stays in view while the area shrinks.
        if self.docks.resizing() {
            self.adaptive.frame_hold.clear();
        }
        let held = self.adaptive.frame_hold.begin(
            typing,
            context,
            sliding,
            current_insets,
            frames_main && cursor_outside(cursor, cell, visible_rect),
        );
        let behavior = effects.and_then(|e| e.behavior.as_ref());
        let seconds = if typing {
            behavior.and_then(|b| b.enter_duration).unwrap_or(0.8)
        } else {
            behavior.and_then(|b| b.leave_duration).unwrap_or(2.5)
        };
        self.adaptive.lens_weight = decay_step(
            self.adaptive.lens_weight,
            if typing { 1. } else { 0. },
            dt,
            seconds.max(0.001) as f32,
        );
        self.adaptive.focus = cursor;
        // 3D worlds (Flat 3D and external 3D scenery) lean toward the cursor in both zoom modes.
        let tilt_limit = typing_tilt_limit(
            typing,
            self.terminal_world().has_3d_wall() && self.effect_allows("camera.tilt"),
            camera,
        );
        let follow_threshold = Vec2::new(
            camera
                .and_then(|c| c.left_preserving_cursor_follow_threshold)
                .unwrap_or(0.7) as f32,
            camera
                .and_then(|c| c.top_preserving_cursor_follow_threshold)
                .unwrap_or(0.7) as f32,
        );
        let overscroll = camera.and_then(|c| c.overscroll).unwrap_or(1.) as f32;
        let lens_settled = !self.terminal_world().has_3d_wall() || self.adaptive.lens_weight < 0.001;
        let zoom_scale = zoom_sensitivity_scale(camera);
        let transition_decay = resolve_camera_decay(camera, seconds);
        if camera.and_then(|c| c.zoom_mode) == Some(EffectZoomMode::Typing) {
            self.adaptive.release_projection();
            let target = if typing {
                (1. + self.typing_camera_intensity
                    * (camera.and_then(|c| c.zoom).unwrap_or(TYPING_ZOOM) - 1.)
                    * zoom_scale
                    * if zoom_on { 1. } else { 0. })
                    .max(0.25)
            } else {
                1.
            };
            // TerminalWorld: drift eases in while typing; each key shakes once.
            let drift = if self.effect_allows("camera.drift") {
                camera.and_then(|c| c.drift_px).unwrap_or(TYPING_DRIFT_PX) as f32
            } else {
                0.
            };
            let drift_speed = camera.and_then(|c| c.drift_speed).unwrap_or(TYPING_DRIFT_SPEED) as f32;
            let shake = std::mem::take(&mut self.adaptive.shake) && self.effect_allows("camera.shake");
            let (pane, cursor, visible_rect, cell) = self.adaptive.frame_hold.follow((pane, cursor, visible_rect, cell));
            let controller = &mut self.adaptive.typing_camera;
            if shake {
                controller.typed(
                    camera.and_then(|c| c.shake_px).unwrap_or(TYPING_SHAKE_PX) as f32,
                    camera.and_then(|c| c.shake_seconds).unwrap_or(TYPING_SHAKE_SECONDS) as f32,
                );
            }
            let keyboard = window.is_soft_keyboard_visible();
            controller.follow_owner(id, !frames_main);
            controller.configure(follow_threshold, overscroll);
            controller.follow_rect = pane;
            controller.follow_top_inset = 4.;
            controller.visible_rect = Some(visible_rect);
            controller.advance(
                dt,
                cursor,
                full,
                cell,
                target as f32,
                tilt_limit,
                drift,
                drift_speed,
                typing,
                transition_decay,
                frames_main || typing || keyboard,
            );
            self.adaptive.extra_zoom = controller.zoom - 1.;
            self.adaptive.offset = full * 0.5 - controller.render_pan * controller.zoom
                + Vec2::Y * tab_bar * self.adaptive.extra_zoom;
            self.adaptive.tilt = controller.tilt;
            self.adaptive.focus = controller.animated_cursor;
            if !typing && self.adaptive.extra_zoom.abs() < 0.0001
                && (frames_main || controller.resting_pan(full, keyboard))
                && controller.tilt.length_squared() < 1e-10 && lens_settled {
                if frames_main || !keyboard || controller.resting_pan(full, false) {
                    self.adaptive = Default::default();
                }
                return false;
            }
            if self.terminal_world().has_3d_wall() {
                let curvature = self.flat_curvature();
                let a = &mut self.adaptive;
                let pose = FlatCanvasPose { zoom: a.zoom(), offset: a.offset, tilt: a.tilt };
                let pose = a.projection.set_3d_pose(
                    sheet_size, Vec2::ZERO, nav_scale, nav_offset, pose, crate::flat_world::NEAR,
                );
                let pose = a.projection.cover_saddle(sheet_size, pose, curvature);
                a.extra_zoom = pose.zoom - 1.;
                a.offset = pose.offset;
                a.tilt = pose.tilt;
            }
            return true;
        }
        let flat_3d = self.terminal_world().has_3d_wall();
        let mut offset = Vec2::ZERO;
        let mut zoom = 1.;
        // Absolute destination on the un-navigated sheet (`fit_projection` space)
        // for Flat 3D's single-projection pipeline and `framing_tilt`.
        // Its content points go to `FrameHold::live_points`; both make
        // `flat_goal_frame`'s destination below.
        let mut fit_goal: Option<(Vec2, f32, [f32; 4])> = None;
        let mut tilt_zoom = nav_scale;
        if !held
            && typing
            && zoom_on
            && let (Some(pose), Some(frame)) = (pose, self.frames.get(&id))
        {
            let limits = camera.and_then(|c| c.adaptive_group.as_ref());
            let limit = |name: &str, default: f32| match limits.and_then(|l| l.get(name)) {
                Some(EffectGroupLimit::Enabled(on)) => {
                    if *on {
                        1.
                    } else {
                        -1.
                    }
                }
                Some(EffectGroupLimit::Gap(gap)) => *gap as f32,
                None => default,
            };
            let main = layout.enabled
                && limit("main_view", 1.) >= 0.
                && layout.windows.iter().any(|w| w.key == key && w.in_main());
            let mut cell = Vec2::ZERO;
            let mut content = if main {
                // _adaptive_main_rect: typing pane zoom draws a full-width or
                // full-height tile past Main's edges. Frame that drawn
                // footprint, at the size the animation lands on.
                let mut bounds = area;
                for win in layout.windows.iter().filter(|w| w.in_main()) {
                    if let (Some(pane), Some(rect)) = (pane_id::parse(&win.key), self.pane_rects.get(&win.key))
                        && let Some(drawn) = self.typing_pane.landing(pane, self.pane, *rect,
                            Some(layout.inner_area(area)), crate::typing_pane::amount(&self.settings.settings))
                    {
                        bounds = framing::union(bounds, drawn);
                    }
                }
                bounds
            } else {
                let b = self.adaptive.bounds(
                    frame,
                    self.graphics.layers.get(&id).is_some_and(|l| !l.is_empty()),
                    self.mirrors.get(&id).and_then(|mirror| mirror.logical_cursor),
                    self.started.elapsed().as_millis() as u64,
                );
                cell = grid * pose.scale;
                pose.content([
                    pad(0, 12.) + b[0] as f32 * grid.x,
                    pad(1, 38.) + b[1] as f32 * grid.y,
                    b[2] as f32 * grid.x,
                    b[3] as f32 * grid.y,
                ])
            };
            let cap = 3. / (fit_scale * if main { 1. } else { pose.scale }).max(0.001);
            let seed = |k: &str| {
                if main {
                    layout.windows.iter().any(|w| w.key == k && w.in_main())
                } else {
                    k == key
                }
            };
            let mut related = BTreeMap::<String, f32>::new();
            let mut companion = |a: &str, b: &str, gap: f32| {
                if gap < 0. {
                    return;
                }
                let other = if seed(a) && !seed(b) {
                    b
                } else if seed(b) && !seed(a) {
                    a
                } else {
                    return;
                };
                let entry = related.entry(other.to_owned()).or_insert(gap);
                *entry = entry.max(gap);
            };
            for (&other, m) in &self.metadata {
                for (owner, gap) in [
                    (
                        m["filetree"]["owner"]
                            .as_u64()
                            .or(m["filetree_owner"].as_u64()),
                        limit("filetree", 0.25),
                    ),
                    (m["spawned_by"].as_u64(), limit("spawned", -1.)),
                    (
                        m["owner"]
                            .as_u64()
                            .filter(|_| other >= pane_id::CHROMIUM_BASE),
                        limit("chromium", -1.),
                    ),
                ] {
                    if let Some(owner) = owner {
                        companion(&pane_id::address(owner), &pane_id::address(other), gap);
                    }
                }
            }
            if limit("graph", -1.) >= 0.
                && let Some(graph) = self.connection.client.graph()
            {
                let at = chrono::Utc::now().timestamp_millis() as f64 / 1000.;
                for e in &graph.edges {
                    if !e.muted && e.stop_at.is_none_or(|end| end > at) {
                        companion(&e.from, &e.to, limit("graph", -1.));
                    }
                }
            }
            let padding = cell * Vec2::new(2., 4.);
            let mut padded = [content[0] - padding.x, content[1] - padding.y,
                content[2] + 2. * padding.x, content[3] + 2. * padding.y];
            let mut companions: Vec<_> = related.into_iter()
                .filter_map(|(other, gap)| Some((*self.pane_rects.get(&other)?, gap))).collect();
            companions.sort_by(|(a, _), (b, _)| gap_fraction(padded, *a).total_cmp(&gap_fraction(padded, *b)));
            for (rect, gap) in companions {
                if let Some(union) = group_fit(padded, rect, gap) { padded = union; }
            }
            content = [padded[0] + padding.x, padded[1] + padding.y,
                padded[2] - 2. * padding.x, padded[3] - 2. * padding.y];
            let full = sheet_size;
            let screen = [
                fit_ox + (content[0] - area[0]) * fit_scale,
                fit_oy + (content[1] - area[1]) * fit_scale,
                content[2] * fit_scale,
                content[3] * fit_scale,
            ];
            let visible = [left, top, visible_rect[2], visible_rect[3]];
            let visible_frac = [
                visible[0] / full.x,
                visible[1] / full.y,
                visible[2] / full.x,
                visible[3] / full.y,
            ];
            if flat_3d {
                let (center, z) = navigated_typing_fit(
                    full,
                    visible,
                    screen,
                    cell * fit_scale,
                    cap,
                    zoom_scale as f32,
                    (nav_scale, nav_offset),
                );
                tilt_zoom = z;
                let curvature = self.flat_curvature();
                // _contain_adaptive_camera_frame samples the bent surface, not
                // just corners: saddle extrema can lie on edges.
                let points = self.adaptive.frame_hold.live_points();
                points.clear();
                points.extend(
                    (0..=8)
                        .flat_map(|y| (0..=8).map(move |x| Vec2::new(x as f32, y as f32) / 8.))
                        .map(|t| {
                            let p = Vec2::new(screen[0], screen[1]) + Vec2::new(screen[2], screen[3]) * t;
                            crate::flat_world::wall_point(
                                full,
                                graffitty_scene_core::sheet_projection::navigated_saddle_project(
                                    p, full, curvature, nav_scale, nav_offset,
                                ),
                            )
                        }),
                );
                fit_goal = Some((center, z, visible_frac));
            } else {
                let (center, z) = adaptive_frame(
                    full,
                    visible,
                    screen,
                    cell * fit_scale,
                    cap,
                    zoom_scale as f32,
                );
                let abs_off = full * 0.5 - center * z;
                zoom = (z / nav_scale).max(0.01);
                offset = abs_off - nav_offset * zoom;
            }
        }
        // TerminalCameraController.framing_tilt: lean from the destination
        // framing at its zoom, then keep only as much as still fits.
        let dock_shift = Vec2::ZERO;
        let mut tilt = Vec2::ZERO;
        if !held && typing && tilt_limit > 0. {
            // Cursor and pane already include manual navigation.
            let relative_zoom = tilt_zoom / nav_scale;
            let mut follow = TypingCamera::default();
            follow.configure(follow_threshold, overscroll);
            follow.follow_rect = pane;
            follow.follow_top_inset = 4.;
            follow.visible_rect = Some(visible_rect);
            follow.unbounded_pan = true;
            follow.was_typing = true;
            tilt = follow.framing_tilt(cursor, window_full, relative_zoom, tilt_limit);
        }
        // Flat 3D's destination frame from this frame's layout.
        let target = if !flat_3d || held {
            None
        } else if let Some((center, z, visible_frac)) = fit_goal {
            Some(Flat3dTarget {
                center,
                zoom: z,
                tilt,
                content_points: &self.adaptive.frame_hold.points,
                visible: visible_frac,
                near: crate::flat_world::NEAR,
            })
        } else if typing && tilt != Vec2::ZERO {
            Some(Flat3dTarget {
                center: (sheet_size * 0.5 - nav_offset) / nav_scale,
                zoom: nav_scale,
                tilt,
                content_points: &[],
                visible: [0., 0., 1., 1.],
                near: crate::flat_world::NEAR,
            })
        } else {
            None
        };
        let goal = target.map(|target| flat_goal_frame(sheet_size, dock_shift, &target));
        // Held, the camera keeps aiming as before the toggle; the projection
        // below keeps easing toward it.
        let (goal, zoom, offset) = self.adaptive.frame_hold.aim((goal, zoom, offset));
        // SceneAdaptiveProjection eases the lean with the zoom and pan (or `camera.decay` when set).
        let tilt_decay = camera.and_then(|c| c.decay).filter(|&d| d > 0.).map(|d| d as f32);
        let curvature = self.flat_curvature();
        let a = &mut self.adaptive;
        let pose = if flat_3d {
            let pose = a.projection.project_3d_frame(
                sheet_size,
                dock_shift,
                nav_scale,
                nav_offset,
                goal.map(|goal| (goal, crate::flat_world::NEAR)),
                dt,
                seconds_in,
                seconds_out,
                tilt_decay,
            );
            a.projection.cover_saddle(sheet_size, pose, curvature)
        } else {
            a.projection
                .project_2d(sheet_size, zoom, offset, dt, seconds_in, seconds_out)
        };
        a.extra_zoom = pose.zoom - 1.;
        a.offset = pose.offset;
        a.tilt = pose.tilt;
        if !typing && a.projection.is_at_rest() && lens_settled {
            self.adaptive = Default::default();
        } else {
            return true;
        }
        false
    }
}

/// The adaptive camera's destination: the typing fit, then Flat2DWorld's
/// final containment pass, which zooms out until all of `content`, a tile
/// magnified by typing pane zoom included, clears the docks.
fn adaptive_frame(full: Vec2, visible: [f32; 4], content: [f32; 4], cell: Vec2, max_zoom: f32, sensitivity: f32) -> (Vec2, f32) {
    let (center, zoom) = adaptive_fit(full, visible, content, cell, max_zoom);
    let fraction = [visible[0] / full.x, visible[1] / full.y, visible[2] / full.x, visible[3] / full.y];
    let zoom = 1. + (zoom - 1.) * sensitivity;
    contain_canvas(full, fraction, content, center, zoom)
}

#[derive(Clone, Copy)]
pub(super) struct InkLens {
    depth0: f32,
    slope: Vec2,
    focus: f32,
    range: f32,
    tint: [f32; 3],
    light_tint: [f32; 3],
    strength: f32,
    minimum: f32,
    maximum: f32,
    saturation: f32,
    zoom: f32,
    offset: Vec2,
    /// The tab bar's height: the workspace's top edge.
    tab_bar: f32,
}

fn linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

impl InkLens {
    #[cfg(any(test, all(target_os = "macos", feature = "terminal-bench")))]
    fn tilted_fixture() -> Self {
        Self {
            depth0: 10.,
            slope: Vec2::new(0.01, 0.),
            focus: 10.5,
            range: 0.05,
            tint: normalized_linear_tint(rgb(DOF_BLUR_TINT)),
            light_tint: normalized_linear_tint(rgb(LIGHTING_COLOR)),
            strength: LIGHTING_STRENGTH as f32,
            minimum: LIGHTING_MINIMUM as f32,
            maximum: LIGHTING_MAXIMUM as f32,
            saturation: DOF_BLUR_TINT_STRENGTH as f32,
            zoom: 1.,
            offset: Vec2::ZERO,
            tab_bar: 0.,
        }
    }

    pub(super) fn color(self, ink: Rgba, x: f32, y: f32) -> Rgba {
        let p =
            (Vec2::new(x, y - self.tab_bar) - self.offset) / self.zoom + Vec2::Y * self.tab_bar;
        let depth = (self.depth0 + self.slope.dot(p)).max(0.01);
        let diff = 1. - self.focus / depth;
        let amount = 1. - (-diff.abs() * self.strength / self.range).exp();
        let (level, tints, tint_weight) = if diff >= 0. {
            (1. + (self.minimum - 1.) * amount, self.tint, amount * self.saturation)
        } else {
            (1. + (self.maximum - 1.) * amount, self.light_tint, amount)
        };
        let channel = |c, tint: f32| {
            let v = (linear(c) * level * (1. + (tint - 1.) * tint_weight)).max(0.);
            if v <= 0.0031308 {
                (v * 12.92).min(1.)
            } else {
                (1.055 * v.powf(1. / 2.4) - 0.055).min(1.)
            }
        };
        Rgba {
            r: channel(ink.r, tints[0]),
            g: channel(ink.g, tints[1]),
            b: channel(ink.b, tints[2]),
            ..ink
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CAMERA_DECAY, CAMERA_ZOOM_SENSITIVITY, DOF_BLUR_TINT, DOF_BLUR_TINT_STRENGTH,
        InkLens, LIGHTING_COLOR, LIGHTING_MAXIMUM, LIGHTING_MINIMUM, LIGHTING_STRENGTH,
        Rgba, Vec2, adaptive_frame, normalized_linear_tint, resolve_camera_decay, rgb,
        zoom_sensitivity_scale,
    };
    use graffitty_client_config::config::EffectCamera;

    #[test]
    fn tilt_uses_its_own_limit_and_effect_switches() {
        let camera = serde_json::from_value(serde_json::json!({"tilt_limit_deg": 6.})).unwrap();
        assert_eq!(super::typing_tilt_limit(true, true, Some(&camera)), 6f32.to_radians());
        assert_eq!(super::typing_tilt_limit(true, false, Some(&camera)), 0.);
        assert_eq!(super::typing_tilt_limit(false, true, Some(&camera)), 0.);
    }

    #[test]
    fn typing_in_another_pane_retargets_without_resetting_the_camera() {
        let mut camera = super::Camera::default();
        camera.typed(1);
        camera.extra_zoom = 0.15;
        camera.offset = Vec2::new(20., 40.);
        camera.tilt = Vec2::new(0.03, 0.02);
        camera.lens_weight = 0.8;
        camera.typing_camera.zoom = 1.15;
        camera.typing_camera.cursor_anchor_set = true;
        camera.grid = [80, 24];
        camera.cancel_typing();
        camera.typed(2);
        assert_eq!(camera.pane, Some(2));
        assert_eq!(camera.grid, [0; 2]);
        assert!(!camera.typing_camera.cursor_anchor_set);
        assert_eq!(camera.zoom(), 1.15);
        assert_eq!(camera.typing_camera.zoom, 1.15);
        assert_eq!(camera.offset(), Vec2::new(20., 40.));
        assert_eq!(camera.tilt(), Vec2::new(0.03, 0.02));
        assert_eq!(camera.typing_weight(), 0.8);
    }

    #[test]
    fn close_retargets_from_rest_and_both_directions_without_a_key_or_a_cut() {
        let size = Vec2::new(1280., 800.);
        let step = |camera: &mut super::Camera, zoom, offset| {
            let pose = camera.projection.project_2d(size, zoom, offset, 1. / 120., 1., 1.);
            camera.extra_zoom = pose.zoom - 1.;
            camera.offset = pose.offset;
            camera.project(1., 0., 0.)
        };
        for (enter, leave) in [(0, 0), (24, 0), (120, 24)] {
            let mut camera = super::Camera::default();
            if enter > 0 { camera.typed(1); }
            for _ in 0..enter {
                step(&mut camera, 2., Vec2::new(-840., -400.));
            }
            for _ in 0..leave {
                step(&mut camera, 1., Vec2::ZERO);
            }
            camera.grid = [100, 48];
            camera.typing_camera.cursor_anchor_set = true;
            camera.cancel_typing();
            let keys = camera.keys;
            let mut prev = camera.project(1., 0., 0.);
            if enter > 0 { assert!(prev.0 > 1.1); }
            camera.after_close(2);
            assert_eq!(camera.project(1., 0., 0.), prev);
            assert_eq!(camera.pane, Some(2));
            assert_eq!(camera.grid, [0; 2]);
            assert!(!camera.typing_camera.cursor_anchor_set && camera.typing_camera.cursor_anchor_pending);
            assert!(!camera.shake && camera.keys == keys);
            assert_eq!(camera.since_input(), 0.);
            for _ in 0..600 {
                let view = step(&mut camera, 1.5, Vec2::new(-180., -120.));
                assert!((view.0 - prev.0).abs() < 0.05, "{prev:?} -> {view:?}");
                assert!((view.1 - prev.1).hypot(view.2 - prev.2) < 50., "{prev:?} -> {view:?}");
                prev = view;
            }
            assert!((prev.0 - 1.5).abs() < 0.001);
            assert!((prev.1 + 180.).hypot(prev.2 + 120.) < 1.);
        }
    }

    #[test]
    fn projection_requires_a_drawable_canvas() {
        for size in [Vec2::ZERO, Vec2::new(0., 800.), Vec2::new(900., 42.), Vec2::new(900., 35.)] {
            assert!(super::canvas_size(size, 42.).is_none());
        }
        assert_eq!(super::canvas_size(Vec2::new(1., 43.), 42.), Some(Vec2::ONE));
    }

    #[test]
    fn a_magnified_full_width_tile_is_framed_clear_of_the_docks_like_reference() {
        // The 1600 × 958 sheet with a 48 px left dock and a 36 px status bar,
        // typing in the lower of two stacked full-width tiles. Main plus that
        // tile's landing footprint, as _adaptive_main_rect merges them.
        let full = Vec2::new(1600., 958.);
        let visible = [48., 0., 1552., 922.];
        let content = [-20.8, 0., 1689.6, 922.];
        let (center, zoom) = adaptive_frame(full, visible, content, Vec2::new(9., 18.), 3., 1.);
        // The capture drew the 1536 px upper tile 1412 px wide.
        assert!((zoom - 1552. / 1689.6).abs() < 0.0005, "{zoom}");
        let offset = full * 0.5 - center * zoom;
        let left = content[0] * zoom + offset.x;
        let right = (content[0] + content[2]) * zoom + offset.x;
        assert!((left - 48.).abs() < 0.5 && (right - 1600.).abs() < 0.5, "{left}..{right}");
        let top = content[1] * zoom + offset.y;
        let bottom = (content[1] + content[3]) * zoom + offset.y;
        assert!(top >= -0.5 && bottom <= 922.5, "{top}..{bottom}");
        // Content that already fits keeps the plain typing fit.
        let main = [48., 0., 1552., 922.];
        assert_eq!(adaptive_frame(full, visible, main, Vec2::new(9., 18.), 3., 1.).1, 1.);
    }

    #[test]
    fn last_prompt_row_clears_bottom_chrome_at_high_sensitivity() {
        let full = Vec2::new(800., 600.);
        let visible = [0., 0., 800., 520.];
        let content = [100., 270., 400., 250.];
        let (center, zoom) = adaptive_frame(full, visible, content, Vec2::ZERO, 3., 4.);
        let bottom = (content[1] + content[3] - center.y) * zoom + full.y * 0.5;
        assert!(bottom <= 520.001, "bottom row ends at {bottom}");
    }

    #[test]
    fn mild_optics_defaults_and_lighting_max_color_apply_directionally() {
        let lens = InkLens::tilted_fixture();
        let neutral = Rgba { r: 0.6, g: 0.6, b: 0.6, a: 1. };
        // At focus (x = 50 -> depth = 10.5), ink is unchanged.
        let at_focus = lens.color(neutral, 50., 0.);
        assert!((at_focus.r - neutral.r).abs() < 1e-4 && (at_focus.g - neutral.g).abs() < 1e-4);
        // Behind focus (x = 150 -> depth = 11.5), ink darkens and shifts toward purple `#6f5fa8`.
        let behind = lens.color(neutral, 150., 0.);
        assert!(behind.g < neutral.g && behind.b > behind.g);
        // In front of focus (x = 0 -> depth = 10.0), ink brightens toward `maximum = 1.4` and warms toward `#fff0dc`.
        let in_front = lens.color(neutral, 0., 0.);
        assert!(in_front.r > neutral.r && in_front.r > in_front.b);
    }

    #[test]
    fn camera_decay_and_zoom_sensitivity_read_from_config_with_effects_defaults() {
        assert_eq!(zoom_sensitivity_scale(None), 1.);
        assert!((resolve_camera_decay(None, CAMERA_DECAY) - 0.8).abs() < 1e-6);
        let custom = EffectCamera {
            decay: Some(0.4),
            zoom_sensitivity: Some(CAMERA_ZOOM_SENSITIVITY * 2.),
            ..Default::default()
        };
        assert!((zoom_sensitivity_scale(Some(&custom)) - 2.).abs() < 1e-6);
        assert!((resolve_camera_decay(Some(&custom), 2.5) - 0.4).abs() < 1e-6);
    }

    #[test]
    fn manual_takeover_freezes_projection_and_resumes_without_jump() {
        let size = Vec2::new(1600., 958.);
        let dock_shift = Vec2::new(0.06, -0.03);
        let tilt = Vec2::new(0.05, -0.02);
        let target = super::Flat3dTarget {
            center: Vec2::new(550., 314.5),
            zoom: 2.0,
            tilt,
            content_points: &[],
            visible: [0., 0., 1., 1.],
            near: crate::flat_world::NEAR,
        };
        let mut camera = super::Camera::default();
        camera.typed(1);
        let pose = camera.projection.project_3d(
            size,
            dock_shift,
            1.0,
            Vec2::ZERO,
            Some(target),
            0.2,
            2.0,
            1.5,
            None,
        );
        camera.extra_zoom = pose.zoom - 1.;
        camera.offset = pose.offset;
        camera.tilt = pose.tilt;
        assert!(camera.wall_frame(size, dock_shift).is_some());

        // Caller absorbs displayed view via midpoint takeover handoff into manual navigation.
        // The painted canvas may be smaller than the handoff so its texture
        // covers the lean's receding edge (`flat_covering_canvas`).
        let (nav_scale, nav_offset) = camera
            .takeover_navigation(size, dock_shift)
            .expect("active Flat 3D takeover navigation");
        assert!(pose.zoom <= nav_scale + 1e-4);
        let floor = graffitty_scene_core::adaptive_projection::FLAT_CANVAS_MIN_RATIO;
        assert!(pose.zoom >= nav_scale * floor - 1e-4);
        assert!(nav_offset.is_finite());
        assert!(camera.take_over_navigation());
        assert!(!camera.take_over_navigation());
        assert!(camera.projection.is_interrupted());
        assert!(camera.wall_frame(size, dock_shift).is_none());
        assert_eq!(camera.zoom(), 1.0);
        assert_eq!(camera.offset(), Vec2::ZERO);
        assert_eq!(camera.tilt(), Vec2::ZERO);

        // Resuming via typing eases from the adopted manual reference with no jump.
        camera.typed(1);
        assert!(!camera.projection.is_interrupted());
        let resumed = camera.projection.project_3d(
            size,
            dock_shift,
            nav_scale,
            nav_offset,
            Some(target),
            1.0 / 60.0,
            10.0,
            1.5,
            None,
        );
        assert!(resumed.zoom > 0.99 && resumed.zoom < 1.05);
        assert!(resumed.offset.length() < 40.0);
        assert!(camera.wall_frame(size, dock_shift).is_some());
    }

    #[test]
    fn typing_zoom_mode_drops_a_residual_wall_from_adaptive_mode() {
        let size = Vec2::new(1600., 958.);
        let dock_shift = Vec2::new(0.06, -0.03);
        let target = super::Flat3dTarget {
            center: Vec2::new(550., 314.5),
            zoom: 2.0,
            tilt: Vec2::new(0.05, -0.02),
            content_points: &[],
            visible: [0., 0., 1., 1.],
            near: crate::flat_world::NEAR,
        };
        let mut camera = super::Camera::default();
        camera.typed(1);
        camera
            .projection
            .project_3d(size, dock_shift, 1.0, Vec2::ZERO, Some(target), 0.2, 2.0, 1.5, None);
        assert!(camera.wall_frame(size, dock_shift).is_some());

        // Switching `zoom_mode` to typing mid-ease: the typing controller owns
        // zoom, offset and lean from this frame on.
        camera.release_projection();
        assert!(camera.wall_frame(size, dock_shift).is_none());
        assert!(camera.takeover_navigation(size, dock_shift).is_none());
        assert!(!camera.projection.is_interrupted());
    }

    #[test]
    fn held_docks_keep_typing_camera_pinned_across_zoomed_out_panel_toggle() {
        let viewport = Vec2::new(1280., 800.);
        let tab_bar = 40.;
        let shown = [300., 0., 0., 0.];
        let hidden = [0.; 4];
        let view = (0.4, 220., -80.);

        // Hold preserves the pre-toggle insets across toggle and round-trip,
        // then releases on typing, pan/zoom, tab switch, or return to Main View.
        let mut cam = super::Camera::default();
        cam.hold_docks(1, view, hidden);
        assert_eq!(cam.dock_insets(shown, false, 1, view), hidden);
        cam.hold_docks(1, view, shown);
        assert_eq!(cam.dock_insets(hidden, false, 1, view), hidden, "second toggle keeps first hold");
        cam.typed(1);
        assert_eq!(cam.dock_insets(shown, false, 1, view), shown, "typing releases hold");

        for (label, frames_main, tab, next_view) in [
            ("pan", false, 1, (view.0, view.1 + 5., view.2)),
            ("zoom", false, 1, (view.0 * 1.1, view.1, view.2)),
            ("tab", false, 2, view),
            ("main", true, 1, view),
        ] {
            let mut c = super::Camera::default();
            c.hold_docks(1, view, shown);
            assert_eq!(c.dock_insets(hidden, frames_main, tab, next_view), hidden, "{label} releases hold");
            assert_eq!(c.dock_insets(hidden, false, 1, view), hidden, "{label} clears hold");
        }

        // Showing a sidebar over the cursor leaves TypingCamera pan, zoom and tilt
        // bit-for-bit identical to a steady run with no toggle.
        let visible_of = |[l, r, t, b]: [f32; 4]| {
            [l, t + tab_bar, (viewport.x - l - r).max(1.), (viewport.y - tab_bar - t - b).max(1.)]
        };
        let mut steady = graffitty_scene_core::typing_camera::TypingCamera::default();
        let mut toggled = graffitty_scene_core::typing_camera::TypingCamera::default();
        for c in [&mut steady, &mut toggled] {
            c.unbounded_pan = true;
            c.follow_rect = Some([0., 0., viewport.x, viewport.y]);
            c.visible_rect = Some(visible_of(hidden));
            c.reset(viewport);
        }
        let mut hold = super::Camera::default();
        let cursor = Vec2::new(120., 400.);
        for frame in 0..240 {
            if frame == 60 {
                hold.hold_docks(1, view, hidden);
            }
            let current = if frame >= 60 { shown } else { hidden };
            toggled.visible_rect = Some(visible_of(hold.dock_insets(current, false, 1, view)));
            for c in [&mut steady, &mut toggled] {
                c.advance(1. / 60., cursor, viewport, Vec2::new(10., 20.), 1., 0., 0., 0., false, 0.8, true);
            }
            assert_eq!(toggled.render_pan, steady.render_pan, "frame {frame}: pan shifted");
            assert_eq!(toggled.zoom, steady.zoom, "frame {frame}: zoom shifted");
            assert_eq!(toggled.tilt, steady.tilt, "frame {frame}: tilt shifted");
        }
    }

    fn hold_context(key: u64) -> super::FrameContext {
        super::FrameContext { key, pane: 1, tab: 1, sheet: Vec2::new(1280., 760.), navigation: (1., Vec2::ZERO) }
    }

    /// A Flat 3D destination frame: its eye at `x`.
    fn goal_at(x: f32) -> super::WallFrame {
        use graffitty_scene_core::{Pose, glam::{Quat, Vec3}};
        super::WallFrame {
            transform: Pose { translation: Vec3::new(x, 0., 1.), rotation: Quat::from_rotation_y(0.03) },
            rect: [-0.5, -0.5, 1., 1.],
        }
    }

    /// A live flat aim: `zoom` and offset, its content points written first.
    fn live_aim(hold: &mut super::FrameHold, zoom: f32, x: f32) -> super::FlatAim {
        let points = hold.live_points();
        points.clear();
        points.extend((0..81).map(|i| graffitty_scene_core::glam::Vec3::new(x + i as f32, 0., 0.)));
        (Some(goal_at(x)), zoom, Vec2::new(x, 0.))
    }

    #[test]
    fn a_dock_toggle_while_typing_keeps_the_typing_frame_until_the_next_key() {
        let (shown, hidden) = ([308., 0., 0., 36.], [0.; 4]);
        let mut hold = super::FrameHold::default();
        assert!(!hold.begin(true, hold_context(1), false, shown, false));
        let before = live_aim(&mut hold, 1.05, -20.);
        assert_eq!(hold.aim(before), before);
        // Cmd+B: the docks change at once, then the slide, its landing and a
        // toggle back all aim as before it, its content points included.
        for (docks, sliding) in [(hidden, false), (hidden, true), (hidden, false), (shown, true), (shown, false)] {
            assert!(hold.begin(true, hold_context(1), sliding, docks, false), "{docks:?} {sliding}");
            let live = live_aim(&mut hold, 0.97, 60.);
            assert_eq!(hold.aim(live), before);
        }
        // The next key aims with the live layout.
        assert!(!hold.begin(true, hold_context(2), false, shown, false));
        let after = live_aim(&mut hold, 1.02, -5.);
        assert_eq!(hold.aim(after), after);
    }

    /// Every frame of an edge drag clears the hold first.
    #[test]
    fn dragging_a_dock_edge_while_typing_aims_live() {
        let mut hold = super::FrameHold::default();
        assert!(!hold.begin(true, hold_context(1), false, [0., 0., 120., 0.], false));
        for top in [130., 145., 160.] {
            hold.clear();
            assert!(!hold.begin(true, hold_context(1), false, [0., 0., top, 0.], false));
            let live = live_aim(&mut hold, 1.05, top);
            assert_eq!(hold.aim(live), live);
        }
        assert!(!hold.begin(true, hold_context(1), false, [0., 0., 160., 0.], false), "nor after it is let go");
    }

    /// Typing while navigated, Cmd+B rebases navigation with the view on
    /// screen unchanged (`anchor_navigation_on_resize`) before the frame's
    /// typing step. The hold survives it and aims at the same view: Flat 3D's
    /// destination moves with the content, Flat 2D's relative aim stays. A
    /// pan or zoom of the user's changes navigation without a rebase and ends it.
    #[test]
    fn a_navigation_rebase_keeps_the_hold_aiming_at_the_same_view() {
        use graffitty_scene_core::adaptive_projection::flat_navigation_rebased;
        let (shown, hidden) = ([308., 0., 0., 36.], [0.; 4]);
        let from = (0.87, Vec2::new(-12., 40.));
        let navigated = |navigation| super::FrameContext { navigation, ..hold_context(1) };
        let mut hold = super::FrameHold::default();
        assert!(!hold.begin(true, navigated(from), false, shown, false));
        let before = live_aim(&mut hold, 1.05, -20.);
        hold.aim(before);
        let mut nav = from;
        let mut goal = before.0.unwrap();
        for (step, docks, sliding) in [(0., hidden, true), (154., hidden, true), (308., hidden, false)] {
            // Each slide frame rebases navigation, then the typing step runs.
            let to = (0.87, from.1 - Vec2::new(0.87 * step + 1., 0.));
            hold.rebase_navigation(to);
            goal = flat_navigation_rebased(goal, hold_context(1).sheet, nav, to);
            nav = to;
            assert!(hold.begin(true, navigated(nav), sliding, docks, false), "rebased by {step} px");
            let live = live_aim(&mut hold, 0.97, 60.);
            let held = hold.aim(live);
            assert_eq!(held, (Some(goal), before.1, before.2), "rebased by {step} px");
            assert_ne!(held.0, before.0, "the 3D destination moved with the content");
        }
        // A zoom changes the scale with no rebase: live.
        let zoomed = (nav.0 * 1.1, nav.1);
        assert!(!hold.begin(true, navigated(zoomed), false, hidden, false), "a user zoom ends the hold");
        let live = live_aim(&mut hold, 0.97, 60.);
        assert_eq!(hold.aim(live), live);
        // A rebase leaves frames of other navigation and an empty hold alone.
        let mut empty = super::FrameHold::default();
        empty.rebase_navigation(from);
        assert!(empty.last.context.is_none() && empty.held.context.is_none());
    }

    #[test]
    fn typing_without_a_dock_change_aims_live() {
        let mut hold = super::FrameHold::default();
        for x in [0., 4., 9.] {
            assert!(!hold.begin(true, hold_context(1), false, [0.; 4], false));
            let live = live_aim(&mut hold, 1.05, x);
            assert_eq!(hold.aim(live), live);
        }
        // A slide with no kept frame (it began before typing) holds nothing.
        let mut hold = super::FrameHold::default();
        assert!(!hold.begin(true, hold_context(1), true, [0.; 4], false));
        assert!(!hold.begin(true, hold_context(1), false, [308., 0., 0., 0.], false));
    }

    #[test]
    fn the_typing_frame_hold_ends_with_typing_its_context_or_a_hidden_cursor() {
        let shown = [308., 0., 0., 36.];
        let navigated = super::FrameContext { navigation: (0.5, Vec2::new(30., 0.)), ..hold_context(1) };
        let resized = super::FrameContext { sheet: Vec2::new(1000., 760.), ..hold_context(1) };
        let other_pane = super::FrameContext { pane: 2, ..hold_context(1) };
        let other_tab = super::FrameContext { tab: 2, ..hold_context(1) };
        for (label, typing, context, hidden_cursor) in [
            ("end of typing", false, hold_context(1), false),
            ("navigation", true, navigated, false),
            ("sheet", true, resized, false),
            ("pane", true, other_pane, false),
            ("tab", true, other_tab, false),
            ("cursor behind a dock", true, hold_context(1), true),
        ] {
            let mut hold = super::FrameHold::default();
            hold.begin(true, hold_context(1), false, shown, false);
            let before = live_aim(&mut hold, 1.05, -20.);
            hold.aim(before);
            assert!(hold.begin(true, hold_context(1), true, [0.; 4], true), "{label}: a slide keeps a hidden cursor's hold");
            assert!(!hold.begin(typing, context, false, [0.; 4], hidden_cursor), "{label} ends the hold");
            let live = live_aim(&mut hold, 0.97, 60.);
            assert_eq!(hold.aim(live), live, "{label}: live aim");
        }
    }

    #[test]
    fn the_projection_keeps_easing_toward_the_held_frame() {
        // Steady: the same aim every frame. Toggled: Cmd+B at frame 60 sends a
        // re-aimed layout mid-slide, then the landed one. Held, the 2D pose
        // matches the steady run bit for bit while still easing.
        use graffitty_scene_core::adaptive_projection::FlatAdaptiveProjection;
        let size = Vec2::new(1280., 760.);
        let (mut steady, mut toggled) = (FlatAdaptiveProjection::default(), FlatAdaptiveProjection::default());
        let mut hold = super::FrameHold::default();
        let mut poses = Vec::new();
        for frame in 0..180 {
            let (docks, sliding, live) = match frame {
                0..60 => ([308., 0., 0., 36.], false, (1.05, Vec2::new(-20., 5.))),
                60..80 => ([0.; 4], true, (0.97, Vec2::new(60., 9.))),
                _ => ([0.; 4], false, (1.02, Vec2::new(-5., 0.))),
            };
            hold.begin(true, hold_context(1), sliding, docks, false);
            let (_, zoom, offset) = hold.aim((None, live.0, live.1));
            let pose = toggled.project_2d(size, zoom, offset, 1. / 60., 10., 1.5);
            assert_eq!(pose, steady.project_2d(size, 1.05, Vec2::new(-20., 5.), 1. / 60., 10., 1.5), "frame {frame}");
            poses.push(pose);
        }
        assert_ne!(poses[61], poses[120], "the held pose still eases");
        assert_ne!(poses[120], poses[179], "the held pose still eases");
        // The next key re-aims at the landed layout.
        hold.begin(true, hold_context(2), false, [0.; 4], false);
        assert_eq!(hold.aim((None, 1.02, Vec2::new(-5., 0.))).1, 1.02);
    }

    /// 100 navigated Cmd+B toggles, each a three-frame slide rebasing
    /// navigation every frame: one held frame throughout, rebased exactly
    /// once per toggle, back where it began after an even count. The end of
    /// typing leaves nothing to resume or rebase; a fresh key aims live.
    #[test]
    fn a_hundred_navigated_toggles_hold_one_frame_until_typing_ends() {
        use graffitty_scene_core::adaptive_projection::flat_navigation_rebased;
        let (shown, hidden) = ([308., 0., 0., 36.], [0.; 4]);
        let (from, there) = ((0.87, Vec2::new(-12., 40.)), (0.9, Vec2::new(-280., 40.)));
        let sheet = hold_context(1).sheet;
        let navigated = |key: u64, navigation: (f32, Vec2)| super::FrameContext { key, navigation, ..hold_context(1) };
        let mut hold = super::FrameHold::default();
        assert!(!hold.begin(true, navigated(1, from), false, shown, false));
        let before = live_aim(&mut hold, 1.05, -20.);
        hold.aim(before);
        let (mut nav, mut goal) = (from, before.0.unwrap());
        for toggle in 0..100 {
            let (to, docks) = if toggle % 2 == 0 { (there, hidden) } else { (from, shown) };
            goal = flat_navigation_rebased(goal, sheet, nav, to);
            nav = to;
            for sliding in [true, true, false] {
                hold.rebase_navigation(to);
                assert!(hold.begin(true, navigated(1, to), sliding, docks, false), "toggle {toggle}");
                let live = live_aim(&mut hold, 0.97, 60.);
                assert_eq!(hold.aim(live), (Some(goal), before.1, before.2), "toggle {toggle}");
            }
        }
        assert_eq!(nav, from);
        let reach = graffitty_scene_core::sheet_projection::wall_point(sheet, sheet)
            .distance(graffitty_scene_core::sheet_projection::wall_point(sheet, Vec2::ZERO));
        let drift = goal.transform.translation.distance(before.0.unwrap().transform.translation);
        assert!(drift < 1e-4 * reach, "the held goal drifted {drift}");
        assert_eq!(goal.transform.rotation, before.0.unwrap().transform.rotation, "the lean is never rebased");
        // Typing ends: nothing is kept, so a later rebase or toggle holds nothing.
        assert!(!hold.begin(false, navigated(1, from), false, shown, false));
        assert!(hold.last.context.is_none() && hold.held.context.is_none());
        hold.rebase_navigation(there);
        assert!(hold.last.context.is_none() && hold.held.context.is_none());
        assert!(!hold.begin(false, navigated(1, there), true, hidden, false));
        // A fresh key aims with the live layout, then keeps that frame.
        assert!(!hold.begin(true, navigated(2, there), false, hidden, false));
        let fresh = live_aim(&mut hold, 0.98, 30.);
        assert_eq!(hold.aim(fresh), fresh);
        hold.rebase_navigation(from);
        assert!(hold.begin(true, navigated(2, from), true, shown, false), "the fresh key's frame holds");
        let live = live_aim(&mut hold, 0.97, 60.);
        assert_eq!(hold.aim(live).0, Some(flat_navigation_rebased(fresh.0.unwrap(), sheet, there, from)));
    }

    #[test]
    fn typing_frames_reuse_their_point_buffer() {
        // Live frames fill one buffer; a hold keeps only its destination frame.
        let mut hold = super::FrameHold::default();
        hold.begin(true, hold_context(1), false, [308., 0., 0., 36.], false);
        live_aim(&mut hold, 1.05, 0.);
        let buffer = hold.live_points().as_ptr();
        for (x, docks, sliding) in [(1., [308., 0., 0., 36.], false), (2., [308., 0., 0., 36.], false), (3., [0.; 4], true), (4., [0.; 4], true)] {
            hold.begin(true, hold_context(1), sliding, docks, false);
            let live = live_aim(&mut hold, 1.05, x);
            hold.aim(live);
            assert_eq!(hold.live_points().as_ptr(), buffer, "frame {x} reallocated the points");
        }
    }

    #[test]
    fn a_key_or_navigation_takeover_resets_the_typing_frame_hold() {
        let mut camera = super::Camera::default();
        camera.typed(1);
        let context = |camera: &super::Camera| super::FrameContext { key: camera.keys, ..hold_context(1) };
        let typed = context(&camera);
        camera.frame_hold.begin(true, typed, false, [308., 0., 0., 36.], false);
        assert!(camera.frame_hold.begin(true, typed, true, [0.; 4], false));
        camera.typed(1);
        let next = context(&camera);
        assert_ne!(next, typed);
        assert!(!camera.frame_hold.begin(true, next, false, [0.; 4], false), "a key ends the hold");

        camera.frame_hold.begin(true, next, false, [308., 0., 0., 36.], false);
        assert!(camera.frame_hold.begin(true, next, true, [0.; 4], false));
        camera.take_over_navigation();
        assert!(!camera.frame_hold.holding);
        assert!(camera.frame_hold.last.context.is_none() && camera.frame_hold.held.context.is_none());
        assert!(!camera.frame_hold.begin(true, next, true, [0.; 4], false), "nothing kept to hold");
    }

    #[test]
    fn only_a_dock_slide_moves_the_docks() {
        use graffitty_client_config::{bindings::Platform, config::resolve_documents};
        let config = resolve_documents(Vec::new(), Platform::Macos).unwrap();
        let mut docks = crate::dock::DockLayout::new(&config, false);
        assert!(!super::docks_moving(&docks), "no slide");
        docks.slide =
            Some(crate::dock::Slide::new(true, crate::dock::SlideStart::Shown, crate::dock::SlideHold::Capture, true));
        assert!(super::docks_moving(&docks), "Cmd+B's slide");
    }

    #[test]
    fn an_area_edit_without_dock_motion_aims_live() {
        // Fit to Main View's claim, a claim once another owner leaves, the
        // keyboard: this window's area edit lands while typing. No dock moves
        // (`docks_moving` is false), so the camera follows the new layout.
        let docks = [308., 0., 0., 36.];
        let mut hold = super::FrameHold::default();
        assert!(!hold.begin(true, hold_context(1), false, docks, false));
        let before = live_aim(&mut hold, 1.05, -20.);
        hold.aim(before);
        for x in [40., 80., 80.] {
            assert!(!hold.begin(true, hold_context(1), false, docks, false), "the reflow at {x} holds nothing");
            let live = live_aim(&mut hold, 0.98, x);
            assert_eq!(hold.aim(live), live);
        }
    }

    #[test]
    fn a_cursor_cell_outside_the_visible_area_is_hidden() {
        let visible = [308., 40., 973., 723.];
        let cell = Vec2::new(8., 16.);
        assert!(!super::cursor_outside(Vec2::new(600., 400.), cell, visible));
        assert!(!super::cursor_outside(Vec2::new(308.4 + 4., 400.), cell, visible), "half a pixel of slack");
        assert!(super::cursor_outside(Vec2::new(150., 400.), cell, visible), "behind the left dock");
        assert!(super::cursor_outside(Vec2::new(600., 770.), cell, visible), "below the bottom dock");
        assert!(!super::cursor_outside(Vec2::new(150., 400.), cell, [0., 0., 0., 0.]), "no visible area");
    }

    #[test]
    fn visible_rect_and_cursor_visibility_use_the_window_canvas() {
        // One 1600x900 window: the canvas is its own viewport.
        let size = Vec2::new(1600., 900.);
        let tab_bar = 42.;
        let shown = [308., 0., 0., 36.];
        let visible = super::adaptive_visible_rect(size, tab_bar, tab_bar, shown);
        assert_eq!(visible, [308., 42., 1292., 822.]);

        let cell = Vec2::new(8., 16.);
        assert!(!super::cursor_outside(Vec2::new(500., 400.), cell, visible), "beside the dock");
        assert!(!super::cursor_outside(Vec2::new(1500., 400.), cell, visible), "near the right edge");
        // Cursors behind the left or bottom dock register as hidden.
        assert!(super::cursor_outside(Vec2::new(150., 400.), cell, visible), "behind left dock");
        assert!(super::cursor_outside(Vec2::new(1200., 880.), cell, visible), "behind bottom dock");
        // Past the window's own edge is outside, too.
        assert!(super::cursor_outside(Vec2::new(2200., 400.), cell, visible), "beyond the window");

        // FrameHold stays intact across a dock toggle in the same window.
        let sheet = super::canvas_size(size, tab_bar).unwrap();
        let ctx = super::FrameContext { sheet, ..hold_context(1) };
        let mut hold = super::FrameHold::default();
        assert!(!hold.begin(true, ctx, false, shown, false));
        let before = live_aim(&mut hold, 1.05, -20.);
        hold.aim(before);
        let hidden = super::cursor_outside(Vec2::new(1200., 400.), cell, visible);
        assert!(hold.begin(true, ctx, false, [0.; 4], hidden));
        let after = live_aim(&mut hold, 0.97, 60.);
        assert_eq!(hold.aim(after), before);
    }

    #[test]
    fn typing_camera_frames_a_pane_in_the_window_canvas() {
        let size = Vec2::new(1600., 900.);
        let tab_bar = 42.;
        let visible = super::adaptive_visible_rect(size, tab_bar, tab_bar, [0.; 4]);
        let pane = [900., 120., 600., 500.];
        let cursor = Vec2::new(1200., 360.);
        let mut controller = graffitty_scene_core::typing_camera::TypingCamera::default();
        controller.follow_rect = Some(pane);
        controller.follow_top_inset = 4.;
        controller.visible_rect = Some(visible);
        controller.advance(1. / 60., cursor, size, Vec2::new(9., 18.), 1.15, 0., 0., 0., true, 0.8, true);

        let extra_zoom = controller.zoom - 1.;
        let offset = size * 0.5 - controller.render_pan * controller.zoom + Vec2::Y * tab_bar * extra_zoom;
        // Projecting render_pan through adaptive.project lands on the window centre.
        let projected_x = controller.render_pan.x * controller.zoom + offset.x;
        let projected_y = (controller.render_pan.y - tab_bar) * controller.zoom + offset.y + tab_bar;
        assert!((projected_x - size.x * 0.5).abs() < 1e-3, "x={projected_x}");
        assert!((projected_y - size.y * 0.5).abs() < 1e-3, "y={projected_y}");
        // The cursor stays inside the visible rect after projection.
        let cur_x = cursor.x * controller.zoom + offset.x;
        let cur_y = (cursor.y - tab_bar) * controller.zoom + offset.y + tab_bar;
        assert!(cur_x >= visible[0] && cur_x <= visible[0] + visible[2], "cursor x={cur_x}");
        assert!(cur_y >= visible[1] && cur_y <= visible[1] + visible[3], "cursor y={cur_y}");
    }

    #[test]
    fn ink_lens_focuses_where_the_adaptive_camera_draws_the_focus() {
        let zoom = 1.25;
        let tab_bar = 42.;
        let adaptive_offset = Vec2::new(-180., -40.);
        let focus_sheet = Vec2::new(900., 340.);
        let slope = Vec2::new(0.01, 0.002);
        let depth0 = 10.;
        let focus_depth = depth0 + slope.dot(focus_sheet);
        let lens = InkLens {
            depth0,
            slope,
            focus: focus_depth,
            range: 0.05,
            tint: normalized_linear_tint(rgb(DOF_BLUR_TINT)),
            light_tint: normalized_linear_tint(rgb(LIGHTING_COLOR)),
            strength: LIGHTING_STRENGTH as f32,
            minimum: LIGHTING_MINIMUM as f32,
            maximum: LIGHTING_MAXIMUM as f32,
            saturation: DOF_BLUR_TINT_STRENGTH as f32,
            zoom,
            offset: adaptive_offset,
            tab_bar,
        };
        let neutral = Rgba { r: 0.6, g: 0.6, b: 0.6, a: 1. };
        // Project focus_sheet as unglided_projection + sheet_projection.
        let local_x = focus_sheet.x * zoom + adaptive_offset.x;
        let local_y = (focus_sheet.y - tab_bar) * zoom + adaptive_offset.y + tab_bar;
        let at_focus = lens.color(neutral, local_x, local_y);
        assert!((at_focus.r - neutral.r).abs() < 1e-4 && (at_focus.g - neutral.g).abs() < 1e-4);
        let behind = lens.color(neutral, local_x + 125., local_y);
        assert!(behind.g < neutral.g && behind.b > behind.g);
        let in_front = lens.color(neutral, local_x - 125., local_y);
        assert!(in_front.r > neutral.r && in_front.r > in_front.b);
    }

    #[test]
    fn ink_lens_uses_resolved_focus_only_during_transition_and_drops_zero_defocus() {
        let tilt = Vec2::new(0.05, -0.02);
        // Zero resolved defocus_weight suppresses tint even if typing tilted the camera.
        assert!(!super::ink_lens_active(true, tilt, 0., 1., false));
        // Upright wall outside a lens transition has no tint even with stale defocus_weight.
        assert!(!super::ink_lens_active(true, Vec2::ZERO, 1., 1., false));
        // Live FlyAway / tab switch blend keeps tint on upright wall while transitioning.
        assert!(super::ink_lens_active(true, Vec2::ZERO, 0.5, 1., true));
        // Active typing on a tilted 3D wall applies tint.
        assert!(super::ink_lens_active(true, tilt, 0.5, 1., false));
        assert!(!super::ink_lens_active(false, tilt, 1., 1., true));

        let resolved = super::flat_world::ResolvedLens {
            focus_depth: 24.5,
            blur_radius: 0.,
            depth_range: 0.12,
            defocus_weight: 0.8,
            lens_zoom: 1.15,
        };
        let size = Vec2::new(1600., 960.);
        assert_eq!(
            super::ink_lens_focus_range(size, 30., Vec2::ZERO, Vec2::new(400., 300.), resolved, true),
            (24.5, 0.12),
        );
        assert_eq!(
            super::ink_lens_focus_range(size, 30., Vec2::ZERO, Vec2::new(400., 300.), resolved, false),
            (30., 0.0263),
        );
    }

    #[test]
    fn personal_landscape_lighting_controls_ink_strength_and_brightness_bounds() {
        use graffitty_client_config::config::EffectLighting;
        use graffitty_world_core::scenery::Lighting;

        let world_light = Lighting { strength: 1.8, minimum: 0.35, maximum: 1.75 };
        let cfg_light = EffectLighting {
            strength: Some(0.9),
            minimum: Some(0.1),
            maximum: Some(1.2),
            color: None,
        };
        // Personal landscapes honor `[worlds.<id>.lighting]` overrides.
        assert_eq!(super::resolve_lighting_params(true, &world_light, Some(&cfg_light)), (1.8, 0.35, 1.75));
        // Non-personal worlds (Flat 3D / Bistro) keep `[effects.lighting]`.
        assert_eq!(super::resolve_lighting_params(false, &world_light, Some(&cfg_light)), (0.9, 0.1, 1.2));
        // Default personal landscape lighting falls back to `[effects.lighting]`.
        assert_eq!(super::resolve_lighting_params(true, &Lighting::default(), Some(&cfg_light)), (0.9, 0.1, 1.2));
        // Minimum never exceeds maximum or 1.0.
        let low_max = Lighting { strength: 1.5, minimum: 0.7, maximum: 0.5 };
        assert_eq!(super::resolve_lighting_params(true, &low_max, None), (1.5, 0.5, 0.5));

        // At the same tilted viewpoint, changing world lighting bounds moves brightness within [min, max].
        let base = InkLens::tilted_fixture();
        let neutral = Rgba { r: 0.5, g: 0.5, b: 0.5, a: 1. };
        let neutral_lin = super::linear(0.5);
        let strong_dark = InkLens { strength: 4.0, minimum: 0.25, maximum: 1.8, saturation: 0., light_tint: [1.; 3], tint: [1.; 3], ..base };
        let gentle_floor = InkLens { strength: 4.0, minimum: 0.75, maximum: 1.15, saturation: 0., light_tint: [1.; 3], tint: [1.; 3], ..base };
        let off = InkLens { strength: 0.0, ..strong_dark };

        let dark_behind = super::linear(strong_dark.color(neutral, 250., 0.).r);
        let floor_behind = super::linear(gentle_floor.color(neutral, 250., 0.).r);
        assert!(dark_behind >= neutral_lin * 0.25 - 1e-3 && dark_behind < floor_behind);
        assert!(floor_behind >= neutral_lin * 0.75 - 1e-3 && floor_behind <= neutral_lin + 1e-3);

        let bright_front = super::linear(strong_dark.color(neutral, -150., 0.).r);
        let mild_front = super::linear(gentle_floor.color(neutral, -150., 0.).r);
        assert!(bright_front > mild_front && bright_front <= neutral_lin * 1.8 + 1e-3);
        assert!(mild_front <= neutral_lin * 1.15 + 1e-3);

        let unchanged = off.color(neutral, 250., 0.);
        assert!((unchanged.r - neutral.r).abs() < 1e-4 && (unchanged.g - neutral.g).abs() < 1e-4);
    }

    #[test]
    fn ink_lens_tracks_pane_inset_reposition_strength_and_effect_toggle() {
        let tilt = Vec2::new(0.05, -0.02);
        // Disabling effects (effect_weight == 0) clears terminal tint even during transitions;
        // re-enabling restores it.
        assert!(!super::ink_lens_active(true, tilt, 0.4, 0., true));
        assert!(!super::ink_lens_active(true, tilt, 0.4, 0., false));
        assert!(super::ink_lens_active(true, tilt, 0.4, 1., false));

        // Pane at (100, 50) with header/padding inset (8, 40), tab bar height 36,
        // and non-identity zoom/offset so `InkLens::color` exercises tab_bar unprojection.
        let size = Vec2::new(1000., 500.);
        let tab_bar = 36.;
        let zoom = 1.25_f32;
        let offset = Vec2::new(-50., -20.);
        let inset = Vec2::new(8., 40.);
        let cell_center = Vec2::new(15., 10.);
        let pane_origin = Vec2::new(100., 50.);
        let focus_point = pane_origin + inset + cell_center;
        let slope = Vec2::new(0.01, 0.004);
        let depth0 = 2.0;
        let resolved = super::flat_world::ResolvedLens {
            focus_depth: 99.,
            blur_radius: 0.,
            depth_range: 0.5,
            defocus_weight: 0.6,
            lens_zoom: zoom,
        };
        let project = |p: Vec2| {
            Vec2::new(
                p.x * zoom + offset.x,
                (p.y - tab_bar) * zoom + offset.y + tab_bar,
            )
        };

        let make_lens = |focus_pos: Vec2, weight: f32| {
            let (focus, range) =
                super::ink_lens_focus_range(size, depth0, slope, focus_pos, resolved, false);
            InkLens {
                depth0,
                slope,
                focus,
                range,
                tint: normalized_linear_tint(rgb(DOF_BLUR_TINT)),
                light_tint: normalized_linear_tint(rgb(LIGHTING_COLOR)),
                strength: weight * LIGHTING_STRENGTH as f32,
                minimum: LIGHTING_MINIMUM as f32,
                maximum: LIGHTING_MAXIMUM as f32,
                saturation: DOF_BLUR_TINT_STRENGTH as f32,
                zoom,
                offset,
                tab_bar,
            }
        };

        let neutral = Rgba { r: 0.7, g: 0.7, b: 0.7, a: 1. };
        let aa_edge = Rgba { r: 0.7, g: 0.7, b: 0.7, a: 0.5 };
        let lens_strong = make_lens(focus_point, 0.6);
        let lens_mild = make_lens(focus_point, 0.4);
        let lens_off = make_lens(focus_point, 0.0);
        assert!(
            lens_strong.range > 0.0263,
            "non-zero slope must compute corner-normalized depth range above the 0.0263 floor",
        );

        // At the screen-projected pane inset cell center, glyph color stays neutral;
        // dropping tab_bar under non-identity zoom shifts the unprojected Y off focus.
        let focus_screen = project(focus_point);
        let at_focus = lens_strong.color(neutral, focus_screen.x, focus_screen.y);
        assert!((at_focus.r - neutral.r).abs() < 1e-4 && (at_focus.g - neutral.g).abs() < 1e-4 && (at_focus.b - neutral.b).abs() < 1e-4);
        let wrong_tab_bar = InkLens { tab_bar: 0., ..lens_strong }
            .color(neutral, focus_screen.x, focus_screen.y);
        assert!(
            (wrong_tab_bar.r - neutral.r).abs() > 1e-4 || (wrong_tab_bar.b - neutral.b).abs() > 1e-4,
            "non-identity zoom must make tab_bar unprojection observable",
        );

        // Moving the pane by +50 in X shifts the cell off focus and applies tint continuously
        // with weight (0.6 > 0.4 > 0.0), preserving antialiased alpha coverage.
        let moved_point = pane_origin + Vec2::new(50., 0.) + inset + cell_center;
        let moved_screen = project(moved_point);
        let moved_strong = lens_strong.color(neutral, moved_screen.x, moved_screen.y);
        let moved_mild = lens_mild.color(neutral, moved_screen.x, moved_screen.y);
        let moved_off = lens_off.color(neutral, moved_screen.x, moved_screen.y);
        assert!(moved_strong.g < moved_mild.g && moved_mild.g < neutral.g);
        assert!((moved_off.r - neutral.r).abs() < 1e-4 && (moved_off.g - neutral.g).abs() < 1e-4);

        let moved_aa = lens_mild.color(aa_edge, moved_screen.x, moved_screen.y);
        assert!((moved_aa.a - aa_edge.a).abs() < 1e-6, "antialiased coverage alpha is preserved");
        assert!(moved_aa.g < aa_edge.g, "antialiased glyph coverage receives tint");

        // Re-evaluating focus after the pane reposition updates focus depth and restores neutral ink.
        let refocused_lens = make_lens(moved_point, 0.4);
        assert!(
            refocused_lens.range > 0.0263 && (refocused_lens.focus - lens_strong.focus).abs() > 1e-3,
            "pane reposition must update production ink_lens_focus_range focus depth",
        );
        let refocused = refocused_lens.color(neutral, moved_screen.x, moved_screen.y);
        assert!((refocused.r - neutral.r).abs() < 1e-4 && (refocused.g - neutral.g).abs() < 1e-4);
    }

    #[test]
    fn adaptive_three_phase_focus_filetree_idle_converges_without_reversals_or_snap() {
        // (focus -> filetree -> idle).
        let sheet = Vec2::new(1280., 760.);
        let visible = [0., 0., sheet.x, sheet.y];
        let nav_scale = 2.0_f32;
        let nav_offset = sheet * 0.5 * (1.0 - nav_scale);
        let cell = Vec2::new(9., 18.);
        let mut projection = super::FlatAdaptiveProjection::default();

        let target_for = |content: [f32; 4]| {
            let (center, z) = adaptive_frame(sheet, visible, content, cell, 3., 1.);
            let abs_off = sheet * 0.5 - center * z;
            let rel_zoom = (z / nav_scale).max(0.01);
            let rel_off = abs_off - nav_offset * rel_zoom;
            (rel_zoom, rel_off)
        };
        let phases = [
            ("focus", target_for([sheet.x * 0.25, sheet.y * 0.25, sheet.x * 0.25, sheet.y * 0.25])),
            ("filetree", target_for([0., 0., sheet.x, sheet.y])),
            ("idle", (1.0, Vec2::ZERO)),
        ];

        let encode = |pose: graffitty_scene_core::adaptive_projection::FlatCanvasPose| {
            [pose.offset.x / sheet.x, pose.offset.y / sheet.y, pose.zoom]
        };
        let dist = |a: [f32; 3], b: [f32; 3]| {
            ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
        };

        let mut previous = encode(Default::default());
        for (phase, (rel_zoom, rel_off)) in phases {
            let mut samples = vec![previous];
            for _ in 0..1800 {
                let pose = projection.project_2d(sheet, rel_zoom, rel_off, 1. / 60., 10., 1.5);
                let repeated = projection.project_2d(sheet, rel_zoom, rel_off, 0., 10., 1.5);
                assert_eq!(repeated, pose, "{phase}: repeated projection query must not advance time");
                previous = encode(pose);
                samples.push(previous);
            }
            let mut reversals = 0usize;
            for axis in 0..3 {
                let delta = samples.last().unwrap()[axis] - samples.first().unwrap()[axis];
                let direction = if delta > 0. { 1. } else if delta < 0. { -1. } else { 0. };
                for pair in samples.windows(2) {
                    if (pair[1][axis] - pair[0][axis]) * direction < -1e-4 {
                        reversals += 1;
                    }
                }
            }
            assert_eq!(reversals, 0, "{phase}: displayed pan/zoom reversed {reversals} times");
            let end = *samples.last().unwrap();
            let settled_ref = samples[samples.len() - 30];
            assert!(dist(end, settled_ref) < 0.001, "{phase}: did not settle");
            let total = dist(end, samples[0]);
            let first_step = dist(samples[1], samples[0]);
            assert!(
                first_step < total * 0.15 + 0.001,
                "{phase}: first-frame snap {first_step} vs total {total}"
            );
        }
        assert!(projection.is_at_rest(), "idle must return to exact saved navigation");
        assert!((previous[2] - 1.0).abs() < 1e-6 && previous[0].abs() < 1e-6 && previous[1].abs() < 1e-6);
    }

    #[test]
    fn manual_takeover_holds_flat_2d_and_flat_3d_through_idle_until_typing_resumes() {
        // Across Flat 2D & Flat 3D, Main & Overview, and pan / zoom / pinch
        // actions.
        use graffitty_scene_core::adaptive_projection::{flat_canvas_point, flat_screen_point};

        let sheet = Vec2::new(1280., 760.);
        let fractions = [Vec2::new(0.2, 0.2), Vec2::new(0.5, 0.5), Vec2::new(0.8, 0.7)];
        let project_2d_points = |scale: f32, offset: Vec2| -> [Vec2; 3] {
            fractions.map(|f| f * sheet * scale + offset)
        };
        let max_dist = |a: [Vec2; 3], b: [Vec2; 3]| -> f32 {
            a.iter().zip(b).map(|(p, q)| p.distance(q)).fold(0.0, f32::max)
        };
        let target_2d = |center: Vec2, z: f32, nav_scale: f32, nav_offset: Vec2| {
            let abs_off = sheet * 0.5 - center * z;
            let rel_zoom = (z / nav_scale).max(0.01);
            (rel_zoom, abs_off - nav_offset * rel_zoom)
        };

        for (flat_3d, tilt) in [
            (false, Vec2::ZERO),
            (true, Vec2::ZERO),
            (true, Vec2::new(0.04, -0.02)),
        ] {
            for overview in [false, true] {
                for action in ["pan", "zoom", "pinch"] {
                    let mut nav_scale = if overview { 0.7_f32 } else { 1.0_f32 };
                    let mut nav_offset = sheet * 0.5 * (1.0 - nav_scale);
                    let mut camera = super::Camera::default();
                    camera.typed(1);

                    let goal_a = super::Flat3dTarget {
                        center: sheet * 0.4,
                        zoom: 2.5,
                        tilt,
                        content_points: &[],
                        visible: [0., 0., 1., 1.],
                        near: crate::flat_world::NEAR,
                    };
                    for _ in 0..30 {
                        let pose = if flat_3d {
                            camera.projection.project_3d(
                                sheet, Vec2::ZERO, nav_scale, nav_offset, Some(goal_a), 1. / 60., 10., 1.5, None,
                            )
                        } else {
                            let (rz, ro) = target_2d(sheet * 0.4, 2.5, nav_scale, nav_offset);
                            camera.projection.project_2d(sheet, rz, ro, 1. / 60., 10., 1.5)
                        };
                        camera.extra_zoom = pose.zoom - 1.;
                        camera.offset = pose.offset;
                        camera.tilt = pose.tilt;
                    }

                    let (mid_anchor, before_mid, before_pts) = if flat_3d {
                        let frame = camera.projection.displayed_frame(sheet, Vec2::ZERO).expect("active 3D frame");
                        let anchor = flat_canvas_point(frame, sheet, sheet * 0.5).expect("midpoint hits wall");
                        let shown = flat_screen_point(frame, sheet, anchor, crate::flat_world::NEAR).unwrap();
                        let pts = fractions.map(|f| {
                            flat_screen_point(frame, sheet, f * sheet, crate::flat_world::NEAR)
                                .expect("3D wall projects fraction")
                        });
                        (anchor, shown, pts)
                    } else {
                        let (s, ox, oy) = camera.project(nav_scale, nav_offset.x, nav_offset.y);
                        (
                            sheet * 0.5,
                            sheet * 0.5 * s + Vec2::new(ox, oy),
                            project_2d_points(s, Vec2::new(ox, oy)),
                        )
                    };

                    // Adopt displayed view into manual navigation and freeze adaptive projection.
                    if flat_3d {
                        let (s, o) = camera.takeover_navigation(sheet, Vec2::ZERO).expect("3D takeover");
                        nav_scale = s;
                        nav_offset = o;
                    } else {
                        let (s, ox, oy) = camera.project(nav_scale, nav_offset.x, nav_offset.y);
                        nav_scale = s;
                        nav_offset = Vec2::new(ox, oy);
                    }
                    assert!(camera.take_over_navigation());
                    assert!(camera.projection.is_interrupted());
                    assert!(camera.idle());
                    assert_eq!((camera.zoom(), camera.offset(), camera.tilt()), (1., Vec2::ZERO, Vec2::ZERO));

                    let after_mid = mid_anchor * nav_scale + nav_offset;
                    assert!(
                        after_mid.distance(before_mid) < 1e-2,
                        "flat_3d={flat_3d} tilt={tilt:?} overview={overview} {action}: takeover midpoint snapped"
                    );
                    if !flat_3d || tilt == Vec2::ZERO {
                        assert!(
                            max_dist(before_pts, project_2d_points(nav_scale, nav_offset)) < 1e-2,
                            "flat_3d={flat_3d} tilt={tilt:?} overview={overview} {action}: takeover snapped 3-point check"
                        );
                    }

                    // Apply manual navigation action immediately.
                    let anchor = sheet * 0.5;
                    match action {
                        "pan" => nav_offset += Vec2::new(100., 60.),
                        "zoom" => {
                            let f = 0.7_f32;
                            nav_scale *= f;
                            nav_offset = anchor + (nav_offset - anchor) * f;
                        }
                        "pinch" => {
                            let f = 0.7_f32;
                            nav_scale *= f;
                            nav_offset = anchor + Vec2::new(60., 40.) + (nav_offset - anchor) * f;
                        }
                        _ => unreachable!(),
                    }
                    let manual_pts = project_2d_points(nav_scale, nav_offset);
                    assert!(
                        max_dist(before_pts, manual_pts) > 1.0,
                        "flat_3d={flat_3d} {action}: manual action must respond immediately"
                    );

                    // 150 frames of new adaptive content + 150 idle frames must leave manual view untouched.
                    let goal_b = super::Flat3dTarget {
                        center: sheet * 0.6,
                        zoom: 1.2,
                        tilt: Vec2::new(-0.03, 0.02),
                        ..goal_a
                    };
                    for i in 0..300 {
                        let p = if flat_3d {
                            let target = (i < 150).then_some(goal_b);
                            camera.projection.project_3d(
                                sheet, Vec2::ZERO, nav_scale, nav_offset, target, 1. / 60., 10., 1.5, None,
                            )
                        } else {
                            let (rz, ro) = if i < 150 {
                                target_2d(sheet * 0.6, 1.2, nav_scale, nav_offset)
                            } else {
                                (1.0, Vec2::ZERO)
                            };
                            camera.projection.project_2d(sheet, rz, ro, 1. / 60., 10., 1.5)
                        };
                        assert_eq!(
                            (p.zoom, p.offset, p.tilt),
                            (1.0, Vec2::ZERO, Vec2::ZERO),
                            "flat_3d={flat_3d} overview={overview} {action} frame {i}: interrupted projection moved manual view"
                        );
                    }

                    // Fresh typing resumes adaptive framing smoothly from the manual view.
                    camera.typed(1);
                    assert!(!camera.projection.is_interrupted());
                    let mut resumed_pose = Default::default();
                    for _ in 0..30 {
                        resumed_pose = if flat_3d {
                            camera.projection.project_3d(
                                sheet, Vec2::ZERO, nav_scale, nav_offset, Some(goal_a), 1. / 60., 10., 1.5, None,
                            )
                        } else {
                            let (rz, ro) = target_2d(sheet * 0.4, 2.5, nav_scale, nav_offset);
                            camera.projection.project_2d(sheet, rz, ro, 1. / 60., 10., 1.5)
                        };
                    }
                    let resumed_pts = if flat_3d {
                        let frame = camera.projection.displayed_frame(sheet, Vec2::ZERO).expect("resumed 3D frame");
                        fractions.map(|f| {
                            flat_screen_point(frame, sheet, f * sheet, crate::flat_world::NEAR)
                                .expect("resumed 3D wall projects fraction")
                        })
                    } else {
                        project_2d_points(
                            nav_scale * resumed_pose.zoom,
                            nav_offset * resumed_pose.zoom + resumed_pose.offset,
                        )
                    };
                    assert!(
                        max_dist(manual_pts, resumed_pts) > 1.0,
                        "flat_3d={flat_3d} {action}: fresh typing must resume adaptive framing"
                    );
                }
            }
        }
    }

    #[test]
    fn settle_effects_gate_and_cancel_typing_return_smoothly_in_typing_and_adaptive_modes() {
        // For both `typing` and `adaptive` zoom modes across Flat 2D and Flat 3D.
        use crate::effects::control::{Expire, Gate, resolve};

        let viewport = Vec2::new(1280., 800.);
        let fractions = [Vec2::new(0.2, 0.2), Vec2::new(0.5, 0.5), Vec2::new(0.8, 0.7)];
        let project_points = |zoom: f32, offset: Vec2| -> [Vec2; 3] {
            fractions.map(|f| f * viewport * zoom + offset)
        };
        let points_distance = |a: [Vec2; 3], b: [Vec2; 3]| -> f32 {
            a.iter().zip(b).map(|(p, q)| p.distance(q)).fold(0.0, f32::max)
        };
        let check_smooth_return = |label: &str, samples: &[[Vec2; 3]]| {
            let travel = points_distance(*samples.first().unwrap(), *samples.last().unwrap());
            let largest = samples
                .windows(2)
                .map(|pair| points_distance(pair[0], pair[1]))
                .fold(0.0_f32, f32::max);
            let tail = points_distance(*samples.last().unwrap(), samples[samples.len() - 10]);
            assert!(travel > 5.0, "{label}: expected visible return travel, got {travel}");
            assert!(
                largest < travel * 0.25 + 0.5,
                "{label}: jump cut detected (largest {largest:.2}, travel {travel:.2} px)"
            );
            assert!(tail < 1.0, "{label}: return did not converge (tail {tail:.2} px)");
        };

        // 1. Typing zoom mode (Flat 2D & Flat 3D): SettleEffects + cancel_typing switch
        //    `typing_steps` to idle and block `camera.zoom` without a synchronous snap on
        //    the first stepped frame, then ease smoothly over 3.5 s to exact zoom == 1.0 & tilt == 0.
        for flat_3d in [false, true] {
            let tilt_limit = if flat_3d { 4.0_f32.to_radians() } else { 0. };
            let mut gate = Gate::default();
            let mut camera = super::Camera::default();
            camera.typed(1);
            let cursor = Vec2::new(420., 260.);
            camera.typing_camera.reset(viewport);
            camera.typing_camera.visible_rect = Some([0., 0., viewport.x, viewport.y]);
            camera.typing_camera.follow_rect = Some([0., 0., viewport.x, viewport.y]);
            for _ in 0..120 {
                camera.typing_camera.advance(
                    1. / 60., cursor, viewport, Vec2::new(10., 20.), 2.5, tilt_limit, 0., 0., true, 0.8, true,
                );
            }
            if flat_3d {
                assert!(camera.typing_camera.tilt.length() > 1e-3, "typing flat_3d must lean before settle");
            }
            camera.extra_zoom = camera.typing_camera.zoom - 1.;
            camera.offset = viewport * 0.5 - camera.typing_camera.render_pan * camera.typing_camera.zoom;
            let before = project_points(camera.zoom(), camera.offset());

            let before_steps: Vec<_> = super::typing_steps(camera.since_input(), 1. / 60., 1.5).collect();
            assert_eq!(before_steps.len(), 1);
            assert!(before_steps[0].1, "active typing stays in typing phase before settle");

            let mut expire = Expire::default();
            gate.settle(&resolve(Some(&["typing".into()]), None), &mut expire);
            camera.cancel_typing();
            assert_eq!(expire, Expire { pane_zoom: true, typing: true });
            assert!(!gate.allows("camera.zoom"), "SettleEffects must block camera.zoom before advancing");
            assert!(!gate.allows("camera.tilt"), "SettleEffects must block camera.tilt before advancing");
            let settle_steps: Vec<_> = super::typing_steps(camera.since_input(), 1. / 60., 1.5).collect();
            assert_eq!(settle_steps.len(), 1);
            assert!(!settle_steps[0].1, "cancel_typing must switch typing_steps to idle immediately");

            let mut samples = vec![before];
            for frame in 0..210 {
                for (seconds, typing) in super::typing_steps(camera.since_input(), 1. / 60., 1.5) {
                    let zoom_on = gate.allows("camera.zoom");
                    let target = if typing && zoom_on { 2.5 } else { 1.0 };
                    let effective_tilt = if gate.allows("camera.tilt") { tilt_limit } else { 0. };
                    camera.typing_camera.advance(
                        seconds as f32, cursor, viewport, Vec2::new(10., 20.), target, effective_tilt, 0., 0., typing, 1.5, true,
                    );
                }
                let off = viewport * 0.5 - camera.typing_camera.render_pan * camera.typing_camera.zoom;
                if frame == 0 {
                    assert!(
                        camera.typing_camera.zoom > 1.1,
                        "typing flat_3d={flat_3d} must ease on frame 1 rather than snapping to rest, got {}",
                        camera.typing_camera.zoom
                    );
                }
                samples.push(project_points(camera.typing_camera.zoom, off));
            }
            check_smooth_return(if flat_3d { "typing-3d" } else { "typing-2d" }, &samples);
            assert_eq!(camera.typing_camera.zoom, 1.0, "typing settle must finish at exact rest zoom");
            assert!(camera.typing_camera.tilt.length() < 1e-5, "typing settle must finish at rest tilt");
            gate.pulse();
            assert!(gate.allows("camera.zoom"), "next keystroke re-allows camera.zoom");
            assert!(gate.allows("camera.tilt"), "next keystroke re-allows camera.tilt");
        }

        // 2. Adaptive zoom mode (Flat 2D & Flat 3D): SettleEffects + cancel_typing ease
        //    back smoothly from frame 1 without snapping synchronously, reaching exact rest.
        for flat_3d in [false, true] {
            let mut gate = Gate::default();
            let mut camera = super::Camera::default();
            camera.typed(1);
            let goal = super::Flat3dTarget {
                center: viewport * 0.4,
                zoom: 2.5,
                tilt: Vec2::ZERO,
                content_points: &[],
                visible: [0., 0., 1., 1.],
                near: crate::flat_world::NEAR,
            };
            let rel_off = viewport * 0.5 - viewport * 0.4 * 2.5;
            for _ in 0..60 {
                let pose = if flat_3d {
                    camera.projection.project_3d(
                        viewport, Vec2::ZERO, 1.0, Vec2::ZERO, Some(goal), 1. / 60., 1.0, 1.5, None,
                    )
                } else {
                    camera.projection.project_2d(viewport, 2.5, rel_off, 1. / 60., 1.0, 1.5)
                };
                camera.extra_zoom = pose.zoom - 1.;
                camera.offset = pose.offset;
            }
            let before = project_points(camera.zoom(), camera.offset());
            let mut expire = Expire::default();
            gate.settle(&resolve(Some(&["typing".into()]), None), &mut expire);
            camera.cancel_typing();
            assert!(!gate.allows("camera.zoom"));

            let mut samples = vec![before];
            for frame in 0..210 {
                let mut pose = Default::default();
                for (seconds, typing) in super::typing_steps(camera.since_input(), 1. / 60., 1.5) {
                    let active = typing && gate.allows("camera.zoom");
                    pose = if flat_3d {
                        camera.projection.project_3d(
                            viewport, Vec2::ZERO, 1.0, Vec2::ZERO, active.then_some(goal), seconds as f32, 1.0, 1.5, None,
                        )
                    } else {
                        let (rz, ro) = if active { (2.5, rel_off) } else { (1.0, Vec2::ZERO) };
                        camera.projection.project_2d(viewport, rz, ro, seconds as f32, 1.0, 1.5)
                    };
                }
                if frame == 0 {
                    assert!(
                        pose.zoom > 1.1,
                        "adaptive flat_3d={flat_3d} must ease on frame 1 rather than snapping to rest, got {}",
                        pose.zoom
                    );
                }
                samples.push(project_points(pose.zoom, pose.offset));
            }
            check_smooth_return(if flat_3d { "adaptive-3d" } else { "adaptive-2d" }, &samples);
            assert!(camera.projection.is_at_rest(), "adaptive flat_3d={flat_3d} must reach rest");
        }
    }

    /// Crossing `idle_after` with `camera.tilt` still allowed returns an
    /// off-center cursor's lean to exact rest, so the camera can stop.
    #[test]
    fn typing_zoom_mode_idle_returns_tilt_to_rest_without_settling_effects() {
        let viewport = Vec2::new(1280., 800.);
        let cursor = Vec2::new(420., 260.);
        let mut camera = super::Camera::default();
        camera.typed(1);
        camera.typing_camera.reset(viewport);
        camera.typing_camera.visible_rect = Some([0., 0., viewport.x, viewport.y]);
        camera.typing_camera.follow_rect = Some([0., 0., viewport.x, viewport.y]);
        let step = |camera: &mut super::Camera| {
            for (seconds, typing) in super::typing_steps(camera.since_input, 1. / 60., 1.5) {
                let limit = super::typing_tilt_limit(typing, true, None);
                camera.typing_camera.advance(
                    seconds as f32, cursor, viewport, Vec2::new(10., 20.),
                    if typing { 1.15 } else { 1. }, limit, 0., 0., typing, 0.8, true,
                );
            }
            camera.since_input += 1. / 60.;
        };
        for _ in 0..60 {
            step(&mut camera);
        }
        assert!(camera.typing_camera.tilt.length() > 1e-3, "typing must lean first");
        for _ in 0..300 {
            step(&mut camera);
        }
        assert_eq!(camera.typing_camera.tilt, Vec2::ZERO, "idle must end the lean");
        assert_eq!(camera.typing_camera.zoom, 1.);
    }

    /// L55–79: Flat 2D key input advances typing state (`keys`), switching to
    /// `EffectZoomMode::Typing` + manual pinch zoom (`1.5x`) reaches scale `>
    /// 1.4` without a residual 3D wall, pan enters navigation and
    /// `Navigation::default()` restores Main View, and returning to adaptive zoom
    /// mode eases back to rest cleanly.
    #[test]
    fn flat_2d_typing_zoom_mode_pinch_zoom_and_adaptive_restore() {
        use crate::framing::{FrameMode, Navigation};
        use graffitty_scene_core::main_detent::zoom_offset_about;

        let sheet = Vec2::new(1280., 760.);
        let mut camera = super::Camera::default();
        let before_keys = camera.keys;
        camera.typed(1);
        assert!(camera.keys > before_keys, "typing drives 2D effect key counter");

        // Start in adaptive 2D mode, ease partway in, then switch to Typing mode.
        let pose = camera.projection.project_2d(sheet, 1.3, Vec2::new(-80., -40.), 0.1, 1.0, 1.5);
        assert!(pose.zoom > 1.01);
        camera.release_projection();
        assert!(camera.wall_frame(sheet, Vec2::ZERO).is_none(), "Flat 2D has no 3D wall");

        // Manual pinch 1.5x in typing zoom mode keeps fixed zoom > 1.4 and
        // applies a non-unit typing zoom target without a residual 3D wall.
        let anchor = sheet * 0.5;
        let (pinch_scale, pinch_offset) = zoom_offset_about(1.0, Vec2::ZERO, 1.5, anchor, Vec2::ZERO);
        let nav = Navigation::default().transformed(
            FrameMode::Main,
            1.5,
            pinch_scale,
            [pinch_offset.x, pinch_offset.y],
        );
        let (nav_scale, nav_ox, nav_oy) = nav.project(1.0, 0.0, 0.0);
        camera.typing_camera.reset(sheet);
        camera.typing_camera.visible_rect = Some([0., 0., sheet.x, sheet.y]);
        camera.typing_camera.follow_rect = Some([0., 0., sheet.x, sheet.y]);
        let typing_target = super::TYPING_ZOOM as f32;
        assert!(typing_target > 1.0, "EffectZoomMode::Typing target must exceed 1.0");
        for _ in 0..12 {
            camera.typing_camera.advance(
                1. / 60.,
                anchor,
                sheet,
                Vec2::new(9., 18.),
                typing_target,
                0.,
                0.,
                0.,
                true,
                0.8,
                true,
            );
        }
        assert!(
            camera.typing_camera.zoom > 1.01,
            "typing zoom mode must advance toward non-unit target, got {}",
            camera.typing_camera.zoom
        );
        camera.extra_zoom = camera.typing_camera.zoom - 1.;
        camera.offset = sheet * 0.5 - camera.typing_camera.render_pan * camera.typing_camera.zoom;
        assert!(camera.wall_frame(sheet, Vec2::ZERO).is_none(), "Flat 2D typing zoom has no 3D wall");
        let (shown_scale, _, _) = camera.project(nav_scale, nav_ox, nav_oy);
        assert!(
            shown_scale > nav_scale && shown_scale > 1.4,
            "typing zoom mode pinch zoom must exceed both pinch {nav_scale} and 1.4x, got {shown_scale}"
        );

        // Pan enters navigation; show_main (`Navigation::default()`) restores Main View.
        let panned = Navigation::default().panned(FrameMode::Main, 1.0, [100., 50.]);
        assert_ne!(panned, Navigation::default(), "pan leaves Main View");
        assert!(panned.is_pan_only());
        assert_eq!(panned.project(1.0, 0.0, 0.0), (1.0, 100.0, 50.0));
        let restored = Navigation::default();
        assert!(!restored.is_pan_only());
        assert_eq!(restored.project(1.0, 0.0, 0.0), (1.0, 0.0, 0.0));

        // Returning to adaptive mode from an active 2D zoom eases back cleanly to exact rest.
        let active = camera.projection.project_2d(sheet, 1.3, Vec2::new(-80., -40.), 0.1, 1.0, 1.5);
        camera.extra_zoom = active.zoom - 1.;
        camera.offset = active.offset;
        assert!(
            !camera.projection.is_at_rest(),
            "adaptive 2D projection must be displaced before easing back to rest"
        );
        assert!(camera.zoom() > 1.01 && camera.offset() != Vec2::ZERO);
        for _ in 0..240 {
            let p = camera.projection.project_2d(sheet, 1.0, Vec2::ZERO, 1. / 60., 1.0, 1.5);
            camera.extra_zoom = p.zoom - 1.;
            camera.offset = p.offset;
        }
        assert!(camera.projection.is_at_rest());
        assert_eq!((camera.zoom(), camera.offset()), (1.0, Vec2::ZERO));
    }

    /// (`judge_release` + `return_to_main`): after Cmd+B during zoomed-out
    /// typing, the next key releases BOTH `held_docks` and `frame_hold` so the
    /// typing camera frames the live docks' visible rect, while `MainSize`
    /// keeps the pre-toggle held layout area (no early reflow) across
    /// subsequent zoomed-out Cmd+B toggles until `FitToMainView` releases the
    /// layout hold and claims the live area.
    #[test]
    fn navigated_typing_next_key_releases_camera_hold_while_keeping_layout_until_fit_to_main() {
        use crate::framing::{FrameMode, MainSize, Navigation, rebase_navigation_for_frame};
        use graffitty_scene_core::inspection;
        use graffitty_scene_core::main_detent::fit_in_insets;

        const TAB: u64 = 1;
        const TAB_BAR: f32 = 42.;
        let full = Vec2::new(1280., 800.);
        let body = [full.x, full.y - TAB_BAR];
        let shown = [308., 0., 0., 36.];
        let hidden = [0.; 4];
        let area_for = |[l, r, t, b]: [f32; 4]| [l, t + TAB_BAR, body[0] - l - r, body[1] - t - b];
        let pre_area = area_for(shown);
        let live_area = area_for(hidden);

        let fit_shown = fit_in_insets(body, shown, pre_area, pre_area, 1.);
        let fit_hidden = fit_in_insets(body, hidden, pre_area, pre_area, 1.);
        let start_view = (0.6_f32, 320., 140.);
        let mut nav = Navigation::default().rebased(FrameMode::All, start_view, fit_shown);

        let mut camera = super::Camera::default();
        let mut main_size = MainSize::default();
        camera.typed(1);
        let ctx = |key: u64, n: Navigation| super::FrameContext {
            key,
            pane: 1,
            tab: TAB,
            sheet: Vec2::new(body[0], body[1]),
            navigation: (n.scale(), Vec2::from(n.offset())),
        };
        assert!(!camera.frame_hold.begin(true, ctx(camera.keys, nav), false, shown, false));
        let before_aim = live_aim(&mut camera.frame_hold, 1.05, -20.);
        camera.frame_hold.aim(before_aim);

        // 1. Zoomed-out typing Cmd+B (hide): rebase keeps view on screen,
        //    both camera holds and MainSize layout hold engage.
        let rebased = rebase_navigation_for_frame(
            FrameMode::All,
            nav,
            false,
            body,
            body,
            TAB_BAR,
            TAB_BAR,
            pre_area,
            pre_area,
            start_view,
            shown,
            hidden,
            fit_hidden,
        )
        .expect("zoomed-out Cmd+B rebases navigation");
        let after_hide_view = rebased.project(fit_hidden.0, fit_hidden.1, fit_hidden.2);
        assert!(
            (after_hide_view.0 - start_view.0).abs() < 1e-4
                && (after_hide_view.1 - start_view.1).abs() < 0.01
                && (after_hide_view.2 - start_view.2).abs() < 0.01,
            "zoomed-out Cmd+B moved view: {after_hide_view:?} vs {start_view:?}"
        );
        nav = rebased;
        camera.hold_docks(TAB, after_hide_view, shown);
        camera.frame_hold.rebase_navigation((nav.scale(), Vec2::from(nav.offset())));
        main_size.hold_layout(true, shown, Some(TAB));

        assert_eq!(camera.dock_insets(hidden, false, TAB, after_hide_view), shown);
        assert!(camera.frame_hold.begin(true, ctx(camera.keys, nav), true, hidden, false));
        assert_eq!(main_size.peek_layout_insets(hidden, true, Some(TAB)), shown);

        // 2. Next key (`judge_release`): releases camera dock hold and typing frame hold
        //    so typing camera frames live hidden docks, while MainSize STILL holds pre-toggle area.
        camera.typed(1);
        let live_docks = camera.dock_insets(hidden, false, TAB, after_hide_view);
        assert_eq!(live_docks, hidden, "next key releases camera dock hold");
        assert!(
            !camera.frame_hold.begin(true, ctx(camera.keys, nav), false, hidden, false),
            "next key releases typing frame hold"
        );
        let framed = super::adaptive_visible_rect(full, TAB_BAR, TAB_BAR, live_docks);
        let expected_live = super::adaptive_visible_rect(full, TAB_BAR, TAB_BAR, hidden);
        assert_eq!(framed, expected_live, "typing camera frames live docks' visible rect");

        let held_layout = main_size.layout_insets(hidden, true, Some(TAB));
        assert_eq!(held_layout, shown, "next key must keep MainSize layout held until Main View");
        assert_eq!(area_for(held_layout), pre_area, "pre-toggle Main area stays intact");
        assert_ne!(area_for(held_layout), live_area);

        // 3. `navigated-toggle`: another Cmd+B while zoomed out moves nothing and keeps held area.
        let toggled_back = rebase_navigation_for_frame(
            FrameMode::All,
            nav,
            false,
            body,
            body,
            TAB_BAR,
            TAB_BAR,
            pre_area,
            pre_area,
            after_hide_view,
            hidden,
            shown,
            fit_shown,
        )
        .expect("navigated-toggle rebases back");
        let after_show_view = toggled_back.project(fit_shown.0, fit_shown.1, fit_shown.2);
        assert!(
            (after_show_view.0 - start_view.0).abs() < 1e-4
                && (after_show_view.1 - start_view.1).abs() < 0.01
                && (after_show_view.2 - start_view.2).abs() < 0.01
        );
        // Toggle back to hidden again before FitToMainView so live docks differ from held area.
        let toggled_hidden = rebase_navigation_for_frame(
            FrameMode::All,
            toggled_back,
            false,
            body,
            body,
            TAB_BAR,
            TAB_BAR,
            pre_area,
            pre_area,
            after_show_view,
            shown,
            hidden,
            fit_hidden,
        )
        .expect("navigated-toggle hide rebases");
        let before_fit_view = toggled_hidden.project(fit_hidden.0, fit_hidden.1, fit_hidden.2);
        assert_eq!(main_size.peek_layout_insets(hidden, true, Some(TAB)), shown);

        // 4. `navigated-main`: FitToMainView releases layout hold, adopts live docks' area,
        //    and eases smoothly without frame jump onto Main View.
        main_size.release_layout();
        main_size.request_claim(Some(TAB));
        assert_eq!(main_size.layout_insets(hidden, false, Some(TAB)), hidden);
        assert_eq!(area_for(main_size.layout_insets(hidden, false, Some(TAB))), live_area);

        let target_main = fit_in_insets(body, hidden, live_area, live_area, 1.);
        let centre = [body[0] * 0.5, body[1] * 0.5];
        let fit_motion = crate::framing::FitMotion::new(before_fit_view);
        assert_eq!(
            fit_motion.project(target_main, centre),
            before_fit_view,
            "FitMotion must preserve exact start projection on frame 0"
        );
        let start_ins = inspection::View::from_projection(before_fit_view, centre);
        let end_ins = inspection::View::from_projection(target_main, centre);
        let start_sampled = inspection::sample(start_ins, end_ins, 0.0).projection(centre);
        assert!(
            (start_sampled.0 - before_fit_view.0).abs() < 1e-5
                && (start_sampled.1 - before_fit_view.1).abs() < 1e-2
                && (start_sampled.2 - before_fit_view.2).abs() < 1e-2,
            "navigated-main start sampled {start_sampled:?}, expected {before_fit_view:?}"
        );
        let landed = inspection::sample(start_ins, end_ins, 1.0).projection(centre);
        assert!(
            (landed.0 - target_main.0).abs() < 1e-5
                && (landed.1 - target_main.1).abs() < 1e-2
                && (landed.2 - target_main.2).abs() < 1e-2,
            "navigated-main landed at {landed:?}, expected {target_main:?}"
        );
    }

    /// A second client claims a portrait phone Main area (`480x860`), this
    /// desktop window stays in `FollowServer` mode so typing never reclaims it,
    /// and continuous typing (every 30 ms for 600 ms before `Cmd+B` and 500 ms
    /// through the dock slide) engages `FrameHold` on `Cmd+B`, releases it on
    /// the next keystroke mid-slide, and keeps the typing camera's lean, corner
    /// and 100 px scale free of resets (`tilt` kept >= 50%) and single-frame
    /// jumps (`< 24 px`) across the toggle frame and through settle.
    #[test]
    fn follow_server_phone_letterbox_continuous_typing_across_dock_slide_keeps_smooth_tilt_and_scale() {
        use graffitty_scene_core::main_detent::fit_in_insets;
        use graffitty_scene_core::main_follow::{Follow, SizeOwner};
        use graffitty_scene_core::typing_camera::TypingCamera;

        const TAB_BAR: f32 = 34.;
        const PHONE: [f32; 4] = [0., TAB_BAR, 480., 860.];
        const DT: f32 = 1. / 60.;
        const TYPING_MOVED: f32 = 0.005;
        const TILT_KEPT_AFTER_RESET: f32 = 0.5;
        const JUMP_PX: f32 = 24.;

        let full = Vec2::new(1280., 800.);
        let body = [full.x, full.y - TAB_BAR];
        let shown = [308., 0., 0., 36.];
        let hidden = [0.; 4];

        // 1. Follow Server (`fit = false`): another client owns the phone area;
        //    even after an explicit claim request, Follow Server clears it and
        //    never offers this desktop's area, while `fit = true` would reclaim.
        let desktop_area = [shown[0], TAB_BAR, body[0] - shown[0], body[1] - shown[3]];
        let mut follow = Follow::default();
        follow.request(1);
        assert!(
            !follow.observe(Some(1), SizeOwner::Other, desktop_area, Some(PHONE), false, false),
            "Follow Server must not offer desktop area over another client's phone area",
        );
        assert!(!follow.requested(1), "Follow Server clears explicit claim request");
        follow.request(1);
        assert!(
            follow.observe(Some(1), SizeOwner::Other, desktop_area, Some(PHONE), true, false),
            "Fit to This Window control must offer desktop area on explicit request",
        );

        let fit_shown = fit_in_insets(body, shown, PHONE, PHONE, 1.);
        let fit_hidden = fit_in_insets(body, hidden, PHONE, PHONE, 1.);
        assert!(fit_shown.0 > 0. && fit_shown.0 < 1., "phone area letterboxes with docks shown: {fit_shown:?}");
        assert!(fit_hidden.0 > 0. && fit_hidden.0 < 1., "phone area letterboxes with docks hidden: {fit_hidden:?}");

        // 2. Continuous typing (600 ms = 36 frames) before Cmd+B, then 500 ms (30 frames)
        //    through the 200 ms (12 frames) dock slide and settle (30 frames).
        let mut cam = TypingCamera::default();
        cam.configure(Vec2::new(0.7, 0.7), 1.0);
        cam.follow_top_inset = 4.;
        cam.reset(full);
        let mut hold = super::FrameHold::default();
        let decay = super::resolve_camera_decay(None, 0.8);
        let tilt_limit = (super::TYPING_TILT_DEG as f32).to_radians();
        let cell = Vec2::new(9., 18.);

        let mut key_serial = 1_u64;
        let mut prev_tilt = Vec2::ZERO;
        let mut prev_corner = Vec2::ZERO;
        let mut prev_scale_100 = 0.0_f32;
        let mut checked_post_toggle_frames = 0_usize;

        for frame in 0..96 {
            let typing = frame < 66;
            // New key every 2 frames (~33 ms, matching KEY_MS = 30 ms), on odd
            // frames so Cmd+B at frame 36 engages FrameHold and frame 37
            // releases it mid-slide.
            if typing && frame % 2 == 1 {
                key_serial += 1;
            }
            let sliding = (36..48).contains(&frame);
            let target_docks = if frame >= 36 { hidden } else { shown };
            let visual_docks = if frame < 36 {
                shown
            } else if frame >= 48 {
                hidden
            } else {
                let s = (frame - 36) as f32 / 12.0;
                let e = s * s * (3.0 - 2.0 * s);
                [
                    shown[0] + (hidden[0] - shown[0]) * e,
                    shown[1] + (hidden[1] - shown[1]) * e,
                    shown[2] + (hidden[2] - shown[2]) * e,
                    shown[3] + (hidden[3] - shown[3]) * e,
                ]
            };

            let fit = fit_in_insets(body, visual_docks, PHONE, PHONE, 1.);
            let pane_rect = [fit.1, TAB_BAR + fit.2, PHONE[2] * fit.0, PHONE[3] * fit.0];
            let cursor = Vec2::new(
                pane_rect[0] + 24. + ((frame % 20) as f32) * 4. * fit.0,
                pane_rect[1] + 40. * fit.0,
            );
            let visible = super::adaptive_visible_rect(full, TAB_BAR, TAB_BAR, target_docks);
            let ctx = super::FrameContext {
                key: key_serial,
                pane: 1,
                tab: 1,
                sheet: Vec2::new(body[0], body[1]),
                navigation: (1., Vec2::ZERO),
            };
            let holding = hold.begin(typing, ctx, sliding, target_docks, false);
            if frame == 36 {
                assert!(holding, "Cmd+B must engage FrameHold on toggle frame 36");
            } else if frame == 37 {
                assert!(!holding, "next keystroke must release FrameHold mid-slide on frame 37");
            }
            let (held_pane, held_cursor, held_visible, held_cell) =
                hold.follow((Some(pane_rect), cursor, visible, cell * fit.0));

            cam.follow_rect = held_pane;
            cam.visible_rect = Some(held_visible);
            cam.advance(
                DT,
                held_cursor,
                full,
                held_cell,
                if typing { super::TYPING_ZOOM as f32 } else { 1.0 },
                tilt_limit,
                0.,
                0.,
                typing,
                decay,
                true,
            );

            let extra_zoom = cam.zoom - 1.0;
            let offset = full * 0.5 - cam.render_pan * cam.zoom + Vec2::Y * TAB_BAR * extra_zoom;
            let corner = Vec2::new(fit.1 * cam.zoom + offset.x, fit.2 * cam.zoom + offset.y);
            let scale_100 = fit.0 * cam.zoom * 100.0;
            assert!(
                corner.is_finite() && scale_100.is_finite() && cam.tilt.is_finite(),
                "frame {frame}: non-finite camera state",
            );

            if frame == 35 {
                let pose = (cam.zoom - 1.0)
                    .abs()
                    .max((cam.target_zoom - 1.0).abs())
                    .max(cam.tilt.length());
                assert!(pose > TYPING_MOVED, "typing must move camera before Cmd+B: pose={pose}");
                assert!(cam.tilt.length() > TYPING_MOVED, "typing must build tilt before Cmd+B: {:?}", cam.tilt);
                prev_tilt = cam.tilt;
                prev_corner = corner;
                prev_scale_100 = scale_100;
            } else if frame >= 36 {
                let before_len = prev_tilt.length();
                let after_len = cam.tilt.length();
                assert!(
                    !(before_len > TYPING_MOVED && after_len < before_len * TILT_KEPT_AFTER_RESET),
                    "frame {frame}: typing tilt reset from {before_len:.4} to {after_len:.4}",
                );
                let corner_step = corner.distance(prev_corner);
                assert!(
                    corner_step < JUMP_PX,
                    "frame {frame}: pane corner jumped {corner_step:.2} px",
                );
                let scale_step = (scale_100 - prev_scale_100).abs();
                assert!(
                    scale_step < JUMP_PX,
                    "frame {frame}: 100 px scale jumped {scale_step:.2} px",
                );
                prev_tilt = cam.tilt;
                prev_corner = corner;
                prev_scale_100 = scale_100;
                checked_post_toggle_frames += 1;
            }
        }
        assert_eq!(checked_post_toggle_frames, 60);
    }

    /// L44-75 across `adaptive::Camera` (`EffectZoomMode::Typing`, `camera.zoom
    /// = 1.25`, `idle_after = 10.0`, `enter = 0.2`, `leave = 0.8`) and
    /// `typing_pane::Animation` (`1.1x`): losing focus cancels activity without
    /// a synchronous snap, returning to the original pane well before
    /// `idle_after` decays monotonically to exact rest without reactivating,
    /// and new typing explicitly reactivates both.
    #[test]
    fn focus_loss_cancels_without_snapping_returns_monotonically_and_new_typing_reactivates() {
        use crate::typing_pane::{Animation, amount};
        use graffitty_client_config::config::Settings;
        use std::time::{Duration, Instant};

        let mut settings = Settings::default();
        settings.effects = serde_json::from_value(serde_json::json!({
            "terminal": {"typing_pane_zoom": {"scale": 1.1}},
            "behavior": {"idle_after": 10.0, "enter_duration": 0.2, "leave_duration": 0.8}
        }))
        .unwrap();

        let viewport = Vec2::new(1280., 800.);
        let area = [0., 0., 1280., 800.];
        let second = [644., 0., 636., 800.];
        let cursor = Vec2::new(720., 200.);
        let cell = Vec2::new(10., 20.);
        let zoom_amount = amount(&settings);
        let dt = 1.0_f64 / 60.0;
        let frame_dur = Duration::from_secs_f64(dt);

        let mut camera = super::Camera::default();
        camera.typing_camera.reset(viewport);
        camera.typing_camera.visible_rect = Some([0., 0., viewport.x, viewport.y]);
        camera.typing_camera.follow_rect = Some(second);
        let mut pane_zoom = Animation::default();

        let step = |camera: &mut super::Camera,
                    pane_zoom: &mut Animation,
                    now: &mut Instant,
                    focused: Option<u64>,
                    elapsed: f64| {
            if focused != camera.pane {
                camera.cancel_typing();
                camera.shake = false;
            }
            for (seconds, typing) in super::typing_steps(camera.since_input(), elapsed, 10.0) {
                let dur = if typing { 0.2 } else { 0.8 };
                camera.lens_weight = super::decay_step(
                    camera.lens_weight,
                    if typing { 1. } else { 0. },
                    seconds as f32,
                    dur as f32,
                );
                let target = if typing { 1.25_f32 } else { 1.0_f32 };
                let decay = super::resolve_camera_decay(None, dur);
                camera.typing_camera.advance(
                    seconds as f32,
                    cursor,
                    viewport,
                    cell,
                    target,
                    0.,
                    0.,
                    0.,
                    typing,
                    decay,
                    true,
                );
            }
            camera.since_input += elapsed;
            *now += Duration::from_secs_f64(elapsed);
            pane_zoom.advance(Some(1), focused, &settings, *now);
        };

        // 1. Typing in pane 2 activates both pane zoom and typing camera/weight.
        camera.typed(2);
        pane_zoom.pulse(Some(1), 2, &settings);
        let mut now = Instant::now();
        pane_zoom.advance(Some(1), Some(2), &settings, now);
        for _ in 0..24 {
            step(&mut camera, &mut pane_zoom, &mut now, Some(2), dt);
        }
        let before_scale = pane_zoom.visual(2, second, Some(area), zoom_amount).scale;
        let before_typing = camera.typing_weight();
        let before_camera = camera.typing_camera.zoom;
        assert!(
            before_scale > 1.05 && before_typing > 0.9 && before_camera > 1.05,
            "typing must activate effects: scale={before_scale}, typing={before_typing}, cam={before_camera}"
        );

        // 2. Focus moves to pane 1: cancelling produces zero synchronous snap.
        camera.cancel_typing();
        pane_zoom.cancel();
        assert_eq!(pane_zoom.visual(2, second, Some(area), zoom_amount).scale, before_scale);
        assert_eq!(camera.typing_weight(), before_typing);
        assert_eq!(camera.typing_camera.zoom, before_camera);

        // 3. Hold 0.12 s on pane 1 (far below idle_after = 10 s), then return focus to pane 2.
        for _ in 0..7 {
            step(&mut camera, &mut pane_zoom, &mut now, Some(1), dt);
        }
        assert!(pane_zoom.raised() == Some(2) && pane_zoom.depth() > 0.);
        assert!(camera.typing_weight() > 0. && camera.typing_weight() < before_typing);

        // 4. Returning to pane 2 without new typing decays strictly monotonically across 90 frames.
        let mut prev_scale = pane_zoom.visual(2, second, Some(area), zoom_amount).scale;
        let mut prev_typing = camera.typing_weight();
        let mut prev_camera = camera.typing_camera.zoom;
        for frame in 0..90 {
            step(&mut camera, &mut pane_zoom, &mut now, Some(2), dt);
            let cur_scale = pane_zoom.visual(2, second, Some(area), zoom_amount).scale;
            let cur_typing = camera.typing_weight();
            let cur_camera = camera.typing_camera.zoom;
            assert!(
                cur_scale <= prev_scale + 1e-5
                    && cur_typing <= prev_typing + 1e-5
                    && cur_camera <= prev_camera + 1e-5,
                "frame {frame}: cancelled effect reactivated on focus return \
                 (scale {prev_scale}->{cur_scale}, typing {prev_typing}->{cur_typing}, cam {prev_camera}->{cur_camera})"
            );
            prev_scale = cur_scale;
            prev_typing = cur_typing;
            prev_camera = cur_camera;
        }

        // 5. Additional 1.5 s settles completely to rest.
        for _ in 0..90 {
            step(&mut camera, &mut pane_zoom, &mut now, Some(2), dt);
        }
        assert_eq!(pane_zoom.visual(2, second, Some(area), zoom_amount).scale, 1.0);
        assert_eq!(pane_zoom.depth(), 0.0);
        assert!(camera.typing_weight() < 0.001, "typing weight settled: {}", camera.typing_weight());
        assert_eq!(camera.typing_camera.zoom, 1.0);

        // 6. Explicit new typing on pane 2 reactivates pane zoom and typing camera.
        camera.typed(2);
        pane_zoom.pulse(Some(1), 2, &settings);
        now = Instant::now();
        pane_zoom.advance(Some(1), Some(2), &settings, now);
        for _ in 0..18 {
            step(&mut camera, &mut pane_zoom, &mut now, Some(2), frame_dur.as_secs_f64());
        }
        assert!(pane_zoom.visual(2, second, Some(area), zoom_amount).scale > 1.05);
        assert!(camera.typing_weight() > 0.9);
        assert!(camera.typing_camera.zoom > 1.05);
    }

    /// L82-108: the first Hangul preedit `"ㅎ"` wakes sparks, pane zoom, and
    /// the typing camera together once; a duplicate `"ㅎ"` notification adds
    /// no further activity; and composing sends nothing to the terminal
    /// mirror.
    #[test]
    fn ime_preedit_starts_sparks_pane_zoom_and_typing_camera_once_without_pty_output() {
        use crate::effects::TerminalFx;
        use crate::ime::Composition;
        use crate::typing_pane::{Animation, amount};
        use graffitty_client_config::config::Settings;
        use graffitty_client_core::mirror::Mirror;
        use std::rc::Rc;
        use std::time::{Duration, Instant};

        let mut settings = Settings::default();
        settings.effects = serde_json::from_value(serde_json::json!({
            "terminal": {"typing_pane_zoom": {"scale": 1.1}},
            "behavior": {"idle_after": 10.0, "enter_duration": 0.2, "leave_duration": 0.8}
        }))
        .unwrap();

        let mut mirror = Mirror::new(80, 24, (10, 20), Default::default()).unwrap();
        mirror.vt.vt_write(b"prompt> ");
        let frame = Rc::new(mirror.frame(14).unwrap().0);
        let text_before = mirror.text(false).unwrap();

        let viewport = Vec2::new(1280., 800.);
        let area = [0., 0., 1280., 800.];
        let second = [644., 0., 636., 800.];
        let cell = [10., 20.];
        let sheet = [0., 0., 800., 480.];

        let mut composition = Composition::default();
        let mut fx = TerminalFx::default();
        let mut pane_zoom = Animation::default();
        let mut camera = super::Camera::default();
        camera.typing_camera.reset(viewport);
        camera.typing_camera.visible_rect = Some([0., 0., viewport.x, viewport.y]);
        camera.typing_camera.follow_rect = Some(second);

        // Resting baseline before any composition arrives.
        assert_eq!(pane_zoom.visual(2, second, Some(area), amount(&settings)).scale, 1.0);
        assert!(camera.typing_weight() < 0.001);
        assert!(fx.frame(2, &frame, cell, sheet, &settings, 1.).take_world_light(None).is_none());

        let mut spark_triggers = 0usize;
        let mut activity_triggers = 0usize;
        let apply_preedit = |composition: &mut Composition,
                             fx: &mut TerminalFx,
                             pane_zoom: &mut Animation,
                             camera: &mut super::Camera,
                             spark_triggers: &mut usize,
                             activity_triggers: &mut usize,
                             text: &str| {
            if let Some((ch, advance)) = composition.mark_typed(None, text, Some(1..1)) {
                fx.pulse_after(2, Some(&frame), cell, &settings, Some(ch), Some(&mirror), advance);
                *spark_triggers += 1;
                camera.typed(2);
                if fx.gate.allows("pane_zoom") {
                    pane_zoom.pulse(Some(1), 2, &settings);
                }
                *activity_triggers += 1;
            }
        };

        // First Hangul preedit "ㅎ" wakes sparks, pane zoom, and typing camera once.
        apply_preedit(
            &mut composition,
            &mut fx,
            &mut pane_zoom,
            &mut camera,
            &mut spark_triggers,
            &mut activity_triggers,
            "ㅎ",
        );
        assert_eq!((spark_triggers, activity_triggers, camera.keys), (1, 1, 1));
        assert_eq!(pane_zoom.raised(), Some(2));
        let painted = fx.frame(2, &frame, cell, sheet, &settings, 1.).take_world_light(None);
        assert!(painted.is_some(), "first Hangul preedit must emit sparks");

        let dt = 1.0_f64 / 60.0;
        let mut now = Instant::now();
        pane_zoom.advance(Some(1), Some(2), &settings, now);
        for _ in 0..18 {
            for (seconds, typing) in super::typing_steps(camera.since_input(), dt, 10.0) {
                camera.lens_weight = super::decay_step(
                    camera.lens_weight,
                    if typing { 1. } else { 0. },
                    seconds as f32,
                    0.2,
                );
                camera.typing_camera.advance(
                    seconds as f32,
                    Vec2::new(720., 200.),
                    viewport,
                    Vec2::from_array(cell),
                    1.25,
                    0.,
                    0.,
                    0.,
                    typing,
                    0.2,
                    true,
                );
            }
            camera.since_input += dt;
            now += Duration::from_secs_f64(dt);
            pane_zoom.advance(Some(1), Some(2), &settings, now);
        }
        assert!(pane_zoom.visual(2, second, Some(area), amount(&settings)).scale > 1.05);
        assert!(camera.typing_weight() > 0.9);
        assert!(camera.typing_camera.zoom > 1.05);

        // Repeated identical preedit notification adds no sparks or activity.
        apply_preedit(
            &mut composition,
            &mut fx,
            &mut pane_zoom,
            &mut camera,
            &mut spark_triggers,
            &mut activity_triggers,
            "ㅎ",
        );
        assert_eq!((spark_triggers, activity_triggers, camera.keys), (1, 1, 1));
        assert_eq!(
            mirror.text(false).unwrap(),
            text_before,
            "composing preedit must send nothing to the terminal"
        );

        // Cancelling preedit clears pending composition without writing to the terminal.
        assert_eq!(composition.mark_typed(None, "", None), None);
        assert!(composition.pending().is_none());
        assert_eq!(mirror.text(false).unwrap(), text_before);
    }
}
