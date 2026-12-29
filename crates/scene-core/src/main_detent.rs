//! Main View detent ("magnet"), wheel-zoom accumulator, zoom-about-anchor math,
//! and pan-only typing-return predicate.
use glam::Vec2;

/// Multiplicative step per mouse-wheel notch (`WorkspaceView.WHEEL_ZOOM_STEP`).
pub const WHEEL_ZOOM_STEP: f32 = 1.15;
/// Exponential ease time constant in seconds (~95% lands within 3 time constants).
pub const WHEEL_ZOOM_TIME: f32 = 0.05;
/// Pending natural-log zoom clamp (`exp(±3)` ≈ 20x cap).
pub const WHEEL_ZOOM_LOG_LIMIT: f32 = 3.0;
/// Residual natural-log zoom snap threshold (`abs(pending - step) < 0.0005`).
pub const WHEEL_ZOOM_SETTLE_EPS: f32 = 0.0005;
/// Wheel destination snap distance to Main View's zoom.
pub const WHEEL_MAIN_SNAP_ZOOM: f32 = 0.05;
/// First-frame tick applied immediately when a wheel notch arrives.
pub const WHEEL_INITIAL_DT: f32 = 1.0 / 60.0;

/// Main View detent zoom hysteresis bands: `[entering, held]`.
pub const DETENT_ZOOM_BAND: [f32; 2] = [0.05, 0.08];
/// Main View detent position hysteresis bands as a share of `min(w, h)`: `[entering, held]`.
pub const DETENT_POSITION_BAND: [f32; 2] = [0.035, 0.055];
/// Idle gap (ms) after which a new gesture starts from the displayed view rather than behind the detent.
pub const DETENT_IDLE_MS: u64 = 300;

/// Interactive workspace zoom bounds.
pub const MIN_ZOOM: f32 = 0.05;
pub const MAX_ZOOM: f32 = 6.0;

/// Clamp an interactive workspace zoom to `[MIN_ZOOM, MAX_ZOOM]`.
pub fn clamp_zoom(zoom: f32) -> f32 {
    zoom.clamp(MIN_ZOOM, MAX_ZOOM)
}

/// Focus can move the sheet any distance. Only the magnet's entry zoom
/// matters when the target pane fits inside Main View.
pub fn near_main_zoom(zoom: f32, main_zoom: f32) -> bool {
    (zoom - main_zoom).abs() <= DETENT_ZOOM_BAND[0]
}

/// Magnetic detent around Main View (`WorkspaceView._magnetize_navigation`).
///
/// A pan, pinch, or landing wheel notch near Main View snaps onto Main while
/// keeping the raw gesture state behind the detent so continued pulling leaves
/// it cleanly using wider exit bands.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MainDetent {
    held: bool,
    raw_center: Vec2,
    raw_zoom: f32,
    last_input_ms: Option<u64>,
}

impl MainDetent {
    /// Start or continue a gesture at `now_ms`.
    ///
    /// Resets `held` if more than [`DETENT_IDLE_MS`] elapsed since the previous
    /// gesture event. When still held, returns `Some((raw_center, raw_zoom))` so
    /// the caller can resume accumulating motion behind the detent.
    pub fn begin(&mut self, now_ms: u64) -> Option<(Vec2, f32)> {
        if self
            .last_input_ms
            .is_none_or(|prev| now_ms.saturating_sub(prev) > DETENT_IDLE_MS)
        {
            self.held = false;
        }
        self.last_input_ms = Some(now_ms);
        self.held.then_some((self.raw_center, self.raw_zoom))
    }

    /// Test whether `(center, zoom)` falls inside Main View's detent band.
    ///
    /// Uses the wider exit band when currently held. On entry/hold, saves
    /// `(center, zoom)` as the raw gesture pose and returns `true` (caller snaps
    /// to Main View). Outside the band, clears `held` and returns `false`.
    pub fn evaluate(
        &mut self,
        center: Vec2,
        zoom: f32,
        main_center: Vec2,
        main_zoom: f32,
        viewport: Vec2,
    ) -> bool {
        let band = usize::from(self.held);
        let zoom_matches = if self.held {
            (zoom - main_zoom).abs() <= DETENT_ZOOM_BAND[1]
        } else {
            near_main_zoom(zoom, main_zoom)
        };
        let position_range = viewport.min_element().max(0.0) * DETENT_POSITION_BAND[band];
        if !zoom_matches || center.distance(main_center) > position_range {
            self.held = false;
            return false;
        }
        self.raw_center = center;
        self.raw_zoom = zoom;
        self.held = true;
        true
    }

    pub fn release(&mut self) {
        self.held = false;
    }

    pub fn is_held(&self) -> bool {
        self.held
    }
}

/// One spent frame of queued wheel zoom.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WheelZoomStep {
    /// Natural-log zoom delta to apply this frame.
    pub log_delta: f32,
    /// Multiplicative zoom factor (`log_delta.exp()`).
    pub factor: f32,
    /// Anchor position in viewport coordinates where the wheel turned.
    pub anchor: Vec2,
    /// True when the queue reached zero on this step (detent applies once here).
    pub settled: bool,
}

/// Exponential wheel-zoom accumulator anchored at the pointer (`WorkspaceView.wheel_zoom`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WheelZoomAccumulator {
    pending: f32,
    anchor: Vec2,
}

impl WheelZoomAccumulator {
    /// Queue `notches` at `anchor`, clamping pending log-zoom to `±WHEEL_ZOOM_LOG_LIMIT`
    /// and snapping the landing zoom to `main_zoom` when within `WHEEL_MAIN_SNAP_ZOOM`.
    pub fn queue(
        &mut self,
        notches: f32,
        anchor: Vec2,
        current_zoom: f32,
        main_zoom: Option<f32>,
    ) {
        if !notches.is_finite() {
            return;
        }
        self.pending = (self.pending + notches * WHEEL_ZOOM_STEP.ln())
            .clamp(-WHEEL_ZOOM_LOG_LIMIT, WHEEL_ZOOM_LOG_LIMIT);
        self.anchor = anchor;
        if let Some(main) = main_zoom
            && current_zoom > 0.0
            && main > 0.0
            && (current_zoom * self.pending.exp() - main).abs() <= WHEEL_MAIN_SNAP_ZOOM
        {
            self.pending = (main / current_zoom).ln();
        }
    }

    /// Queue `notches` and immediately spend the first 60 Hz frame (`WHEEL_INITIAL_DT`).
    pub fn add(
        &mut self,
        notches: f32,
        anchor: Vec2,
        current_zoom: f32,
        main_zoom: Option<f32>,
    ) -> WheelZoomStep {
        self.queue(notches, anchor, current_zoom, main_zoom);
        self.advance(WHEEL_INITIAL_DT)
    }

    /// Spend `dt` seconds of pending wheel zoom exponentially.
    pub fn advance(&mut self, dt: f32) -> WheelZoomStep {
        if self.pending == 0.0 {
            return WheelZoomStep {
                log_delta: 0.0,
                factor: 1.0,
                anchor: self.anchor,
                settled: true,
            };
        }
        let mut step = self.pending * (1.0 - (-dt.max(0.0) / WHEEL_ZOOM_TIME).exp());
        if (self.pending - step).abs() < WHEEL_ZOOM_SETTLE_EPS {
            step = self.pending;
        }
        self.pending -= step;
        WheelZoomStep {
            log_delta: step,
            factor: step.exp(),
            anchor: self.anchor,
            settled: self.pending == 0.0,
        }
    }

    pub fn cancel(&mut self) {
        self.pending = 0.0;
    }

    pub fn active(&self) -> bool {
        self.pending != 0.0
    }

    pub fn pending(&self) -> f32 {
        self.pending
    }

    pub fn anchor(&self) -> Vec2 {
        self.anchor
    }
}

/// Canvas point under viewport position `anchor` for a centered `(center, zoom)` view.
pub fn canvas_point_at(center: Vec2, zoom: f32, anchor: Vec2, viewport: Vec2) -> Vec2 {
    center + (anchor - viewport * 0.5) / zoom.max(1e-6)
}

/// Zoom a centered `(center, zoom)` view by `factor` about viewport position `anchor`,
/// clamping zoom to `[MIN_ZOOM, MAX_ZOOM]` and keeping `canvas_point_at(anchor)` fixed.
pub fn zoom_center_about(
    center: Vec2,
    zoom: f32,
    factor: f32,
    anchor: Vec2,
    viewport: Vec2,
) -> (Vec2, f32) {
    if !factor.is_finite() || factor <= 0.0 || zoom <= 0.0 {
        return (center, zoom);
    }
    let anchor_canvas = canvas_point_at(center, zoom, anchor, viewport);
    let new_zoom = clamp_zoom(zoom * factor);
    let new_center = anchor_canvas - (anchor - viewport * 0.5) / new_zoom;
    (new_center, new_zoom)
}

/// Zoom an offset `(scale, offset)` screen projection by `factor` about canvas-local
/// `anchor` with an optional pan `delta`, clamping scale to `[MIN_ZOOM, MAX_ZOOM]`
/// and keeping `(anchor - offset) / scale` fixed when `delta == Vec2::ZERO`.
pub fn zoom_offset_about(
    scale: f32,
    offset: Vec2,
    factor: f32,
    anchor: Vec2,
    delta: Vec2,
) -> (f32, Vec2) {
    if !factor.is_finite() || factor <= 0.0 || scale <= 0.0 {
        return (scale, offset);
    }
    let new_scale = clamp_zoom(scale * factor);
    let ratio = new_scale / scale;
    let new_offset = delta + anchor + (offset - anchor) * ratio;
    (new_scale, new_offset)
}

/// Canvas point at the viewport's centre for an offset projection `(scale, offset)`
/// over tab `area` (`[x, y, w, h]`).
pub fn view_center(scale: f32, offset: Vec2, area_origin: Vec2, viewport: Vec2) -> Vec2 {
    area_origin + (viewport * 0.5 - offset) / scale.max(1e-6)
}

/// Inverse of [`view_center`]: recover `(scale, offset)` from `(center, zoom)`.
pub fn center_to_view(center: Vec2, zoom: f32, area_origin: Vec2, viewport: Vec2) -> (f32, Vec2) {
    (zoom, viewport * 0.5 - (center - area_origin) * zoom)
}

/// Keep canvas points fixed on screen when another window changes Main's origin.
pub fn rebase_origin(view: (f32, f32, f32), old: [f32; 4], new: [f32; 4]) -> (f32, f32, f32) {
    let (zoom, x, y) = view;
    (zoom, x + (new[0] - old[0]) * zoom, y + (new[1] - old[1]) * zoom)
}

/// Screen projection `(scale, ox, oy)` fitting `target` at `coverage` inside
/// `viewport` minus `[left, right, top, bottom]` dock `insets`, expressed
/// relative to the tab's Main `area` origin (`screen = (ox, oy) + (canvas - area.xy) * scale`).
pub fn fit_in_insets(
    viewport: [f32; 2],
    insets: [f32; 4],
    area: [f32; 4],
    target: [f32; 4],
    coverage: f32,
) -> (f32, f32, f32) {
    let [left, right, top, bottom] = insets;
    let width = (viewport[0].max(1.0) - left - right).max(1.0);
    let height = (viewport[1].max(1.0) - top - bottom).max(1.0);
    let scale = coverage * (width / target[2].max(1.0)).min(height / target[3].max(1.0));
    let ox = left + (width - target[2] * scale) * 0.5 + (area[0] - target[0]) * scale;
    let oy = top + (height - target[3] * scale) * 0.5 + (area[1] - target[1]) * scale;
    (scale, ox, oy)
}

/// Compose relative navigation `(nav_scale, nav_offset)` onto a `fit`
/// projection `(fit_scale, fit_ox, fit_oy)`.
pub fn compose_view(
    nav_scale: f32,
    nav_offset: [f32; 2],
    fit: (f32, f32, f32),
) -> (f32, f32, f32) {
    (
        nav_scale * fit.0,
        nav_scale * fit.1 + nav_offset[0],
        nav_scale * fit.2 + nav_offset[1],
    )
}

/// Relative navigation `(nav_scale, [nav_ox, nav_oy])` that reproduces the
/// exact screen projection `view` on top of `new_fit`, so changing dock insets
/// (hiding, showing, folding, or resizing side panels) keeps every canvas
/// point, zoom level, and off-center pan pinned to the exact same screen pixels.
pub fn preserve_view_across_fit(
    view: (f32, f32, f32),
    new_fit: (f32, f32, f32),
) -> (f32, [f32; 2]) {
    let scale = view.0 / new_fit.0.max(1e-6);
    (scale, [view.1 - new_fit.1 * scale, view.2 - new_fit.2 * scale])
}

/// Whether a dock visibility or sidebar-fold transition should move/refit the
/// workspace camera (`true` only when resting at Main View; `false` when zoomed
/// out, panned, or inspecting a non-Main frame, so only the panels move).
///
/// A held pane drag (title, divider or edge, `drag_held`) keeps the workspace
/// too: the drag holds its layout and press in the view on screen, so the
/// pane stays under the pointer and the drop aims there.
pub fn dock_transition_moves_workspace(frames_main: bool, drag_held: bool) -> bool {
    frames_main && !drag_held
}

/// Showing or hiding side panels changes the docks, not the camera or shared
/// Main View layout while navigated (zoomed out or off centre). Mirrors
/// `CameraDockHold`:
///
/// - The camera hold keeps pre-toggle dock insets until the next keystroke,
///   navigation change, tab change, or return to Main View.
/// - The shared layout hold keeps pre-toggle dock insets across typing,
///   panning, zooming, and toggle round-trips until returning to Main View or
///   switching tabs, so the server never reflows panes under a zoomed-out view.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DockHold {
    camera: Option<(u64, (f32, f32, f32), [f32; 4])>,
    layout: Option<(u64, [f32; 4])>,
}

impl DockHold {
    fn camera_matches(
        held_tab: u64,
        anchor: (f32, f32, f32),
        tab: Option<u64>,
        view: (f32, f32, f32),
    ) -> bool {
        tab == Some(held_tab)
            && (view.0 - anchor.0).abs() <= 1e-4
            && (view.1 - anchor.1).abs() <= 0.5
            && (view.2 - anchor.2).abs() <= 0.5
    }

    /// Side panels are about to show or hide. Toggling back keeps the first hold.
    pub fn hold(
        &mut self,
        navigated: bool,
        insets: [f32; 4],
        view: (f32, f32, f32),
        tab: Option<u64>,
    ) {
        if !navigated {
            return;
        }
        let Some(tab) = tab else {
            return;
        };
        if !matches!(self.layout, Some((held_tab, _)) if held_tab == tab) {
            self.layout = Some((tab, insets));
        }
        if !matches!(
            self.camera,
            Some((held_tab, anchor, _)) if Self::camera_matches(held_tab, anchor, Some(tab), view)
        ) {
            self.camera = Some((tab, view, insets));
        }
    }

    /// Hold only the shared layout's pre-toggle dock insets while navigated.
    pub fn hold_layout(&mut self, navigated: bool, insets: [f32; 4], tab: Option<u64>) {
        if !navigated {
            return;
        }
        if let Some(tab) = tab
            && !matches!(self.layout, Some((held_tab, _)) if held_tab == tab)
        {
            self.layout = Some((tab, insets));
        }
    }

    /// Effective dock insets for the camera this frame.
    pub fn camera_insets(
        &mut self,
        current: [f32; 4],
        typing: bool,
        navigated: bool,
        view: (f32, f32, f32),
        tab: Option<u64>,
    ) -> [f32; 4] {
        let Some((held_tab, anchor, insets)) = self.camera else {
            return current;
        };
        let unchanged = !typing && navigated && Self::camera_matches(held_tab, anchor, tab, view);
        if unchanged {
            insets
        } else {
            self.camera = None;
            current
        }
    }

    pub fn camera_held(&self) -> bool {
        self.camera.is_some()
    }

    /// Effective dock insets for the shared layout's Main View area without mutating.
    pub fn peek_layout_insets(
        &self,
        current: [f32; 4],
        navigated: bool,
        tab: Option<u64>,
    ) -> [f32; 4] {
        match self.layout {
            Some((held_tab, insets)) if navigated && tab == Some(held_tab) => insets,
            _ => current,
        }
    }

    /// Effective dock insets for the shared layout's Main View area. Returning
    /// to Main View or switching tabs releases the hold.
    pub fn layout_insets(
        &mut self,
        current: [f32; 4],
        navigated: bool,
        tab: Option<u64>,
    ) -> [f32; 4] {
        match self.layout {
            Some((held_tab, insets)) if navigated && tab == Some(held_tab) => insets,
            _ => {
                self.layout = None;
                current
            }
        }
    }

    /// Returning to Main View takes the docks' current area.
    pub fn release_layout(&mut self) {
        self.layout = None;
    }

    pub fn release_camera(&mut self) {
        self.camera = None;
    }
}

/// A transient zoom-out also exposes the canvas beyond Main.
pub fn zoomed_out(zoom: f32, main_zoom: f32) -> bool {
    zoom < 0.95 * main_zoom
}

/// Preserve a pan-only excursion through a camera rebase. A deliberate zoom
/// or fit keeps its chosen framing even after another pan at Main's scale.
pub fn pan_departure(at_main: bool, zoom: f32, departure: Option<f32>, rebased_zoom: f32) -> Option<f32> {
    (at_main || is_pan_only_excursion(true, zoom, departure)).then_some(rebased_zoom)
}

/// Pinch gestures can also be pure translations.
pub fn changes_zoom(factor: f32) -> bool {
    (factor - 1.).abs() >= 1e-5
}

/// Whether a navigated view is a pan-only excursion away from Main View
/// (`departure_zoom` is `None` after any wheel zoom, pinch, or explicit fit).
pub fn is_pan_only_excursion(left_main: bool, zoom: f32, departure_zoom: Option<f32>) -> bool {
    left_main
        && departure_zoom
            .is_some_and(|dep| dep.is_finite() && (zoom - dep).abs() <= 1e-4 * dep.abs().max(1.0))
}

/// Whether typing in `focused_pane_rect` should glide back to Main View.
///
/// Only a pan-only excursion that left Main View (keeping Main's zoom) returns
/// when no navigation gesture is in progress and the focused pane lies inside
/// `main_rect` (grown by 1 px for rounding).
pub fn should_return_to_main_on_typing(
    pan_only_excursion: bool,
    navigation_in_progress: bool,
    main_rect: [f32; 4],
    focused_pane_rect: [f32; 4],
) -> bool {
    if !pan_only_excursion || navigation_in_progress {
        return false;
    }
    let grown = [
        main_rect[0] - 1.0,
        main_rect[1] - 1.0,
        main_rect[2] + 2.0,
        main_rect[3] + 2.0,
    ];
    (0..2).all(|axis| {
        focused_pane_rect[axis] >= grown[axis]
            && focused_pane_rect[axis] + focused_pane_rect[axis + 2]
                <= grown[axis] + grown[axis + 2]
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEWPORT: Vec2 = Vec2::new(1000.0, 800.0);
    const MAIN_CENTER: Vec2 = Vec2::new(500.0, 400.0);
    const MAIN_ZOOM: f32 = 1.0;

    #[test]
    fn pan_rebases_keep_intent_and_explicit_zoom_clears_it() {
        let departure = pan_departure(true, 1., None, 0.75);
        assert_eq!(departure, Some(0.75));
        assert_eq!(pan_departure(false, 0.75, departure, 1.25), Some(1.25));
        assert_eq!(pan_departure(false, 1., None, 1.), None);
        assert_eq!(pan_departure(false, 1., departure, 1.), None);
        assert!(!changes_zoom(1.0 + f32::EPSILON));
        assert!(changes_zoom(1.01));
        assert!(!zoomed_out(1.9, 2.));
        assert!(zoomed_out(1.899, 2.));
    }

    #[test]
    fn focus_uses_the_entry_band_even_for_non_unit_main_fits() {
        for main in [0.72, 1., 1.5] {
            for sign in [-1., 1.] {
                assert!(near_main_zoom(main + sign * 0.049, main));
                assert!(!near_main_zoom(main + sign * 0.051, main));
            }
        }
    }

    #[test]
    fn detent_zoom_and_position_hysteresis_bands_match_spec() {
        // Enter zoom band at Δzoom 0.049, stay out at 0.051.
        let mut detent = MainDetent::default();
        assert!(!detent.evaluate(MAIN_CENTER, 1.051, MAIN_CENTER, MAIN_ZOOM, VIEWPORT));
        assert!(!detent.is_held());
        assert!(detent.evaluate(MAIN_CENTER, 1.049, MAIN_CENTER, MAIN_ZOOM, VIEWPORT));
        assert!(detent.is_held());

        // Once held, stay held at Δzoom 0.079, release at 0.081.
        assert!(detent.evaluate(MAIN_CENTER, 1.079, MAIN_CENTER, MAIN_ZOOM, VIEWPORT));
        assert!(detent.is_held());
        assert!(!detent.evaluate(MAIN_CENTER, 1.081, MAIN_CENTER, MAIN_ZOOM, VIEWPORT));
        assert!(!detent.is_held());

        // Position band scales with min(w, h) = 800: enter 28 px (0.035), exit 44 px (0.055).
        let enter_limit = 800.0 * DETENT_POSITION_BAND[0];
        let exit_limit = 800.0 * DETENT_POSITION_BAND[1];
        assert!(!detent.evaluate(
            MAIN_CENTER + Vec2::X * (enter_limit + 0.5),
            MAIN_ZOOM,
            MAIN_CENTER,
            MAIN_ZOOM,
            VIEWPORT,
        ));
        assert!(detent.evaluate(
            MAIN_CENTER + Vec2::X * (enter_limit - 0.5),
            MAIN_ZOOM,
            MAIN_CENTER,
            MAIN_ZOOM,
            VIEWPORT,
        ));
        assert!(detent.evaluate(
            MAIN_CENTER + Vec2::X * (exit_limit - 0.5),
            MAIN_ZOOM,
            MAIN_CENTER,
            MAIN_ZOOM,
            VIEWPORT,
        ));
        assert!(!detent.evaluate(
            MAIN_CENTER + Vec2::X * (exit_limit + 0.5),
            MAIN_ZOOM,
            MAIN_CENTER,
            MAIN_ZOOM,
            VIEWPORT,
        ));
    }

    #[test]
    fn detent_idle_timeout_resets_held_after_300ms() {
        let mut detent = MainDetent::default();
        assert_eq!(detent.begin(100), None);
        let raw_center = MAIN_CENTER + Vec2::new(10.0, -5.0);
        let raw_zoom = 1.03;
        assert!(detent.evaluate(raw_center, raw_zoom, MAIN_CENTER, MAIN_ZOOM, VIEWPORT));

        // Within 300 ms: stays held and returns saved raw pose.
        assert_eq!(detent.begin(400), Some((raw_center, raw_zoom)));
        assert!(detent.is_held());

        // Strictly more than 300 ms later: resets held and starts from visible view.
        assert_eq!(detent.begin(701), None);
        assert!(!detent.is_held());
    }

    #[test]
    fn wheel_accumulator_clamps_eases_and_snaps_near_main() {
        let anchor = Vec2::new(640.0, 320.0);
        let mut wheel = WheelZoomAccumulator::default();
        let total = WHEEL_ZOOM_STEP.ln();
        let first = wheel.add(1.0, anchor, 1.0, None);
        assert_eq!(first.anchor, anchor);
        assert!(!first.settled);
        assert!((first.log_delta - total * (1.0 - (-WHEEL_INITIAL_DT / WHEEL_ZOOM_TIME).exp())).abs() < 1e-6);

        let mut spent = first.log_delta;
        let mut frames = 1;
        while wheel.active() {
            let step = wheel.advance(1.0 / 60.0);
            spent += step.log_delta;
            frames += 1;
            if frames == 10 {
                assert!(spent / total > 0.95);
            }
            if !wheel.active() {
                assert!(step.settled);
            }
        }
        assert!((spent - total).abs() < 1e-6);
        assert!(frames < 25, "frames={frames}");

        // Fast spinning caps at ±3.0 in natural-log units (~20x).
        let mut spin = WheelZoomAccumulator::default();
        spin.queue(100.0, anchor, 1.0, None);
        assert_eq!(spin.pending(), 3.0);
        spin.queue(-200.0, anchor, 1.0, None);
        assert_eq!(spin.pending(), -3.0);

        // Landing within 0.05 of Main View snaps the destination to Main exactly.
        let mut snap = WheelZoomAccumulator::default();
        let first = snap.add(1.0, anchor, 0.83, Some(1.0));
        assert!(((first.log_delta + snap.pending()).exp() * 0.83 - 1.0).abs() < 1e-5);

        // Outside 0.05 of Main View does not snap.
        let mut no_snap = WheelZoomAccumulator::default();
        no_snap.queue(1.0, anchor, 0.80, Some(1.0));
        assert!((no_snap.pending() - WHEEL_ZOOM_STEP.ln()).abs() < 1e-6);
    }

    #[test]
    fn zoom_about_anchor_keeps_canvas_point_fixed_and_matches_offset_dual() {
        let area_origin = Vec2::new(40.0, 20.0);
        let anchor = Vec2::new(730.0, 210.0);
        let center = Vec2::new(480.0, 390.0);
        let zoom = 1.2;

        let before = canvas_point_at(center, zoom, anchor, VIEWPORT);
        let (new_center, new_zoom) = zoom_center_about(center, zoom, 1.4, anchor, VIEWPORT);
        let after = canvas_point_at(new_center, new_zoom, anchor, VIEWPORT);
        assert!(before.distance(after) < 1e-4, "{before:?} vs {after:?}");

        // Exact dual with offset projection (`view_center` <-> `center_to_view`).
        let (scale, offset) = center_to_view(center, zoom, area_origin, VIEWPORT);
        let (new_scale, new_offset) = zoom_offset_about(scale, offset, 1.4, anchor, Vec2::ZERO);
        let dual_center = view_center(new_scale, new_offset, area_origin, VIEWPORT);
        assert!((new_scale - new_zoom).abs() < 1e-6);
        assert!(dual_center.distance(new_center) < 1e-4);

        // Clamps cleanly at [0.05, 6.0].
        assert_eq!(zoom_center_about(center, zoom, 100.0, anchor, VIEWPORT).1, MAX_ZOOM);
        assert_eq!(zoom_center_about(center, zoom, 0.001, anchor, VIEWPORT).1, MIN_ZOOM);
    }

    #[test]
    fn typing_return_allows_only_pan_only_excursion_inside_main() {
        let main = [0.0, 0.0, 1200.0, 800.0];
        let inside = [100.0, 100.0, 500.0, 400.0];
        let outside = [1300.0, 100.0, 500.0, 400.0];

        // Pan-only excursion (zoom == departure_zoom) returns when idle and inside Main.
        let pan_only = is_pan_only_excursion(true, 1.0, Some(1.0));
        assert!(should_return_to_main_on_typing(pan_only, false, main, inside));
        // Active gesture or focused pane outside Main blocks return.
        assert!(!should_return_to_main_on_typing(pan_only, true, main, inside));
        assert!(!should_return_to_main_on_typing(pan_only, false, main, outside));

        // Any wheel, pinch, or fit clears departure_zoom (None) or changes zoom, blocking return.
        assert!(!is_pan_only_excursion(true, 1.15, Some(1.0)));
        assert!(!is_pan_only_excursion(true, 1.0, None));
        assert!(!is_pan_only_excursion(false, 1.0, Some(1.0)));
    }

    #[test]
    fn hiding_and_showing_side_panels_preserves_zoomed_out_off_center_canvas_position() {
        assert!(dock_transition_moves_workspace(true, false));
        assert!(!dock_transition_moves_workspace(false, false));
        // A held pane drag keeps the workspace, in Main View or not.
        assert!(!dock_transition_moves_workspace(true, true));
        assert!(!dock_transition_moves_workspace(false, true));

        // Mobile portrait phone (390x760 below tab bar) and desktop (1440x900)
        // with off-origin Main area, non-unit zoom, and off-center pan.
        let cases = [
            (
                [390.0_f32, 760.0],
                [40.0, 42.0, 1280.0, 800.0],
                [
                    [200.0_f32, 0.0, 0.0, 36.0],
                    [0.0, 0.0, 0.0, 0.0],
                    [48.0, 0.0, 0.0, 36.0],
                    [0.0, 180.0, 0.0, 36.0],
                    [120.0, 140.0, 0.0, 36.0],
                    [0.0, 0.0, 0.0, 0.0],
                    [200.0, 0.0, 0.0, 36.0],
                ],
            ),
            (
                [1440.0_f32, 900.0],
                [260.0, 32.0, 1180.0, 868.0],
                [
                    [260.0_f32, 0.0, 0.0, 28.0],
                    [0.0, 0.0, 0.0, 0.0],
                    [260.0, 220.0, 0.0, 28.0],
                    [48.0, 220.0, 0.0, 28.0],
                    [0.0, 0.0, 0.0, 0.0],
                    [260.0, 0.0, 0.0, 28.0],
                    [260.0, 0.0, 0.0, 28.0],
                ],
            ),
        ];

        for (viewport, area, inset_steps) in cases {
            let vp = Vec2::from(viewport);
            let area_origin = Vec2::new(area[0], area[1]);
            // Test both Main target (coverage 1.0) and a non-Main pane target (coverage 0.9).
            let pane_target = [area[0] + 180.0, area[1] + 90.0, 420.0, 310.0];
            for (target, coverage) in [(area, 1.0_f32), (pane_target, 0.9_f32)] {
                for (zoom_mul, pan_off) in [
                    (0.35_f32, [145.0_f32, -88.0]),
                    (0.55, [-112.0, 64.0]),
                    (0.78, [73.0, 119.0]),
                    (1.85, [-210.0, -95.0]),
                ] {
                    let first_fit = fit_in_insets(viewport, inset_steps[0], area, target, coverage);
                    let mut nav_scale = zoom_mul;
                    let mut nav_offset = pan_off;
                    let initial_view = compose_view(nav_scale, nav_offset, first_fit);
                    let initial_center = view_center(
                        initial_view.0,
                        Vec2::new(initial_view.1, initial_view.2),
                        area_origin,
                        vp,
                    );
                    let probe_points = [
                        Vec2::new(area[0], area[1]),
                        Vec2::new(area[0] + area[2] * 0.5, area[1] + area[3] * 0.5),
                        Vec2::new(area[0] + area[2] * 0.83, area[1] + area[3] * 0.27),
                    ];
                    let screen_of = |view: (f32, f32, f32), p: Vec2| {
                        Vec2::new(
                            view.1 + (p.x - area[0]) * view.0,
                            view.2 + (p.y - area[1]) * view.0,
                        )
                    };
                    let expected_screens: Vec<Vec2> = probe_points
                        .iter()
                        .map(|&p| screen_of(initial_view, p))
                        .collect();

                    let mut displayed_view = initial_view;
                    for &next_insets in &inset_steps[1..] {
                        let current_fit = fit_in_insets(viewport, next_insets, area, target, coverage);
                        let (next_scale, next_offset) =
                            preserve_view_across_fit(displayed_view, current_fit);
                        nav_scale = next_scale;
                        nav_offset = next_offset;

                        let shown = compose_view(nav_scale, nav_offset, current_fit);
                        displayed_view = shown;
                        assert!(
                            (shown.0 - initial_view.0).abs() < 1e-5,
                            "zoom drifted: {} vs {}",
                            shown.0,
                            initial_view.0
                        );
                        assert!(
                            (shown.1 - initial_view.1).abs() < 1e-3
                                && (shown.2 - initial_view.2).abs() < 1e-3,
                            "offset drifted: {shown:?} vs {initial_view:?}"
                        );
                        let center_now =
                            view_center(shown.0, Vec2::new(shown.1, shown.2), area_origin, vp);
                        assert!(
                            center_now.distance(initial_center) < 1e-3,
                            "canvas center jumped: {center_now:?} vs {initial_center:?}"
                        );
                        for (&probe, &expected) in probe_points.iter().zip(&expected_screens) {
                            let actual = screen_of(shown, probe);
                            assert!(
                                actual.distance(expected) < 1e-3,
                                "screen point moved: {actual:?} vs {expected:?}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn dock_hold_keeps_camera_until_input_and_layout_area_until_main_view() {
        use crate::main_follow::{Follow, SizeOwner};
        let shown = [300.0_f32, 0.0, 0.0, 0.0];
        let hidden = [0.0_f32; 4];
        let view = (0.4_f32, 220.0, -80.0);

        // Camera hold keeps pre-toggle insets across toggle and round-trip,
        // and ends on typing, navigation, tab change, or return to Main View.
        for start in [shown, hidden] {
            let other = if start == shown { hidden } else { shown };
            let mut hold = DockHold::default();
            hold.hold(true, start, view, Some(1));
            assert!(hold.camera_held());
            assert_eq!(hold.camera_insets(other, false, true, view, Some(1)), start);
            hold.hold(true, other, view, Some(1));
            assert_eq!(hold.camera_insets(start, false, true, view, Some(1)), start);
            assert_eq!(hold.camera_insets(other, true, true, view, Some(1)), other);
            assert!(!hold.camera_held());
        }
        for (label, navigated, next_view, tab) in [
            ("pan", true, (view.0, view.1 + 5.0, view.2), Some(1)),
            ("zoom", true, (view.0 * 1.1, view.1, view.2), Some(1)),
            ("tab", true, view, Some(2)),
            ("main", false, view, Some(1)),
        ] {
            let mut hold = DockHold::default();
            hold.hold(true, shown, view, Some(1));
            assert_eq!(hold.camera_insets(hidden, false, navigated, next_view, tab), hidden, "{label}");
            assert!(!hold.camera_held(), "{label}");
        }

        // Shared layout area stays on the pre-toggle insets across typing,
        // panning, and round-trips, and ends on release_layout, Main View, or another tab.
        let mut hold = DockHold::default();
        hold.hold(true, shown, view, Some(1));
        let _ = hold.camera_insets(hidden, true, true, view, Some(1));
        assert_eq!(hold.layout_insets(hidden, true, Some(1)), shown);
        assert_eq!(hold.peek_layout_insets(hidden, true, Some(1)), shown);
        hold.hold(true, hidden, view, Some(1));
        assert_eq!(hold.layout_insets(shown, true, Some(1)), shown);
        hold.release_layout();
        assert_eq!(hold.layout_insets(hidden, true, Some(1)), hidden);

        for (navigated, tab) in [(false, Some(1)), (true, Some(2))] {
            let mut other = DockHold::default();
            other.hold(true, shown, view, Some(1));
            assert_eq!(other.layout_insets(hidden, navigated, tab), hidden);
        }

        // MainFollow integration: offering the held pre-toggle area never
        // reclaims the shared layout, while returning to Main View claims it.
        let area_for = |[l, r, t, b]: [f32; 4]| [l, t + 40.0, 1280.0 - l - r, 760.0 - t - b];
        let claimed = area_for(shown);
        let mut follow = Follow::default();
        assert!(follow.observe(Some(1), SizeOwner::None, claimed, Some(claimed), true, false));
        follow.claimed();
        assert!(!follow.observe(Some(1), SizeOwner::SelfOwned, claimed, Some(claimed), true, false));

        let mut layout_hold = DockHold::default();
        layout_hold.hold(true, shown, view, Some(1));
        let offered = area_for(layout_hold.layout_insets(hidden, true, Some(1)));
        assert_eq!(offered, claimed);
        assert!(!follow.observe(Some(1), SizeOwner::SelfOwned, offered, Some(claimed), true, false));
        // Returning to Main View releases the hold and offers the new area.
        let main_offered = area_for(layout_hold.layout_insets(hidden, false, Some(1)));
        assert_eq!(main_offered, area_for(hidden));
        assert!(follow.observe(Some(1), SizeOwner::SelfOwned, main_offered, Some(claimed), true, false));
    }

    #[test]
    fn dock_hold_replaces_stale_tab_or_camera_anchor() {
        let shown = [300.0_f32, 0.0, 0.0, 0.0];
        let hidden = [0.0_f32; 4];
        let view_a = (0.4_f32, 220.0, -80.0);
        let view_b = (0.6_f32, 40.0, 120.0);

        // Stale tab 1 hold is replaced if tab 2 toggles before tab 1 drains.
        let mut hold = DockHold::default();
        hold.hold(true, shown, view_a, Some(1));
        hold.hold(true, hidden, view_b, Some(2));
        assert_eq!(hold.camera_insets(shown, false, true, view_b, Some(2)), hidden);
        assert_eq!(hold.layout_insets(shown, true, Some(2)), hidden);

        // `hold_layout` replaces another tab's stale hold, but keeps same-tab round-trips.
        let mut layout_hold = DockHold::default();
        layout_hold.hold_layout(true, shown, Some(1));
        layout_hold.hold_layout(true, hidden, Some(2));
        assert_eq!(layout_hold.layout_insets(shown, true, Some(2)), hidden);
        layout_hold.hold_layout(true, shown, Some(2));
        assert_eq!(layout_hold.layout_insets(shown, true, Some(2)), hidden);

        // Same tab after moving the view replaces the stale camera anchor while
        // preserving the tab's layout hold.
        let mut moved = DockHold::default();
        moved.hold(true, shown, view_a, Some(1));
        moved.hold(true, hidden, view_b, Some(1));
        assert_eq!(moved.camera_insets(shown, false, true, view_b, Some(1)), hidden);
        assert_eq!(moved.layout_insets(shown, true, Some(1)), shown);
    }
}
