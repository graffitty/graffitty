use super::*;
use std::{cell::Cell, time::Instant};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Mode {
    None,
    PushPull,
}

impl Mode {
    /// TabSwitchSettings.effect names.
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::PushPull => "push_pull",
        }
    }
}

/// TabDepthMotion.DURATION: Push/Pull's one clock.
pub(super) const DURATION: f32 = 0.42;

/// The system-trace section name for building Push/Pull tab layers.
/// A constant: no tab, pane or session data reaches the trace.
pub(super) const TRACE_LABEL: &std::ffi::CStr = c"Graffitty.TabTransition";

/// A system-trace backend: Android's ATrace, or nothing.
pub(super) trait SystemTrace {
    fn enabled() -> bool;
    fn begin(label: &std::ffi::CStr);
    fn end();
}

/// Android's NDK tracing (API 23; GPUI's minSdk is 28). libandroid is
/// already linked through ndk-sys.
#[cfg(target_os = "android")]
pub(super) struct ATrace;

#[cfg(target_os = "android")]
#[link(name = "android")]
unsafe extern "C" {
    fn ATrace_isEnabled() -> bool;
    fn ATrace_beginSection(section_name: *const std::ffi::c_char);
    fn ATrace_endSection();
}

#[cfg(target_os = "android")]
impl SystemTrace for ATrace {
    fn enabled() -> bool {
        // SAFETY: takes no arguments and only reads the process's trace state.
        unsafe { ATrace_isEnabled() }
    }
    fn begin(label: &std::ffi::CStr) {
        // SAFETY: `label` is NUL-terminated and outlives the call, which copies it.
        unsafe { ATrace_beginSection(label.as_ptr()) }
    }
    fn end() {
        // SAFETY: called only by a TraceScope that began a section on this thread.
        unsafe { ATrace_endSection() }
    }
}

/// No system trace off Android: a scope never opens.
#[cfg(not(target_os = "android"))]
pub(super) struct NoTrace;

#[cfg(not(target_os = "android"))]
impl SystemTrace for NoTrace {
    fn enabled() -> bool {
        false
    }
    fn begin(_: &std::ffi::CStr) {}
    fn end() {}
}

#[cfg(target_os = "android")]
pub(super) type PlatformTrace = ATrace;
#[cfg(not(target_os = "android"))]
pub(super) type PlatformTrace = NoTrace;

/// One `Graffitty.TabTransition` section per frame around the element
/// construction of all of that frame's Push/Pull layers in `Desktop::render`:
/// retired (interrupted), departing and arriving, the whole per-tab layer
/// loop. main.rs opens it just before that loop and drops it just after; an
/// unwind also ends it. It opens only during a tab transition while Perfetto
/// or systrace records this app; off Android it never opens. Begin and end
/// stay on the render thread (the guard is not Send). Without a trace it costs
/// one branch, or one `ATrace_isEnabled` call per frame during a transition.
/// It never allocates or logs.
#[must_use]
pub(super) struct TraceScope<T: SystemTrace = PlatformTrace> {
    open: bool,
    _thread: std::marker::PhantomData<(T, *const ())>,
}

impl TraceScope {
    pub(super) fn frame_layers(transitioning: bool) -> Self {
        Self::open(transitioning)
    }
}

impl<T: SystemTrace> TraceScope<T> {
    fn open(transitioning: bool) -> Self {
        let open = transitioning && T::enabled();
        if open {
            T::begin(TRACE_LABEL);
        }
        Self { open, _thread: std::marker::PhantomData }
    }
}

impl<T: SystemTrace> Drop for TraceScope<T> {
    fn drop(&mut self) {
        // Only the section this scope began; a trace stopped meanwhile still pairs.
        if self.open {
            T::end();
        }
    }
}

/// One Push/Pull: the departing tab, drawn live. It keeps only what places
/// that tab on screen as it left (identity, sheet area and projection, the
/// deliberate zoom, the status strips' layout and the routed graph); its
/// panes, frames, graphics, browsers, status content and GPU surfaces are
/// the live ones, kept subscribed while a layer shows the tab (`live_tabs`).
/// Nothing is captured or cached: both tabs zoom and fade every frame
/// (TabTransition2D). Only session Fly keeps snapshots (session_transition).
pub(super) struct Departure {
    pub tab: u64,
    pub area: [f32; 4],
    pub projection: (f32, f32, f32),
    /// The departing tab's deliberate zoom before the switch, so headers scale
    /// proportionally with the dolly instead of cancelling it (TabTransition2D).
    pub navigation_zoom: f32,
    /// Its status strips' layout as it left, `(name, rect, height)` in the
    /// order drawn: the layout stays put while each strip's content is live.
    pub strip_layout: Vec<(String, [f32; 4], f32)>,
    pub strip_fade: f32,
    /// The routed wires as it left (stroke geometry, shared): the graph stays
    /// put while its markers refresh live.
    pub graph: graph::diagram::TransitionSnapshot,
    /// The pane focused when it left: its header and cursor keep the focused
    /// look until it is gone.
    pub focused: Option<u64>,
    /// Its Main View and selection outlines were drawn when it left
    /// (TerminalWorld._workspace_border_captures).
    pub indicators: bool,
    #[cfg(all(feature = "world-preview", wgpu_renderer))]
    switch_id: usize,
    requested: Instant,
    /// None while the arriving panes have yet to draw.
    started: Cell<Option<Instant>>,
    direction: f32,
    /// False after an interrupted switch: The sheet is hidden then, so
    /// only the arrival zooms in (Flat2DWorld._start_transition_2d).
    pub outgoing: bool,
}

// The camera remembers the previous switch after its Rc is released.
// Rapid reversals can reuse that address before another frame is drawn.
#[cfg(all(feature = "world-preview", wgpu_renderer))]
fn next_switch_id() -> usize {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl Departure {
    /// The tab painted last, leaving: None unless `tab` is the one painted.
    pub fn capture(ui: &Desktop, tab: u64, direction: f32, outgoing: bool) -> Option<Rc<Self>> {
        let (painted, projection) = ui.painted_tab?;
        if painted != tab {
            return None;
        }
        Some(Rc::new(Self {
            tab,
            area: ui.painted_area,
            projection,
            navigation_zoom: ui.painted_navigation_zoom.max(0.01),
            strip_layout: ui.painted_strips.iter().map(|(name, _, rect, height)| (name.clone(), *rect, *height)).collect(),
            strip_fade: ui.painted_strip_fade,
            graph: ui.painted_graph.clone(),
            focused: ui.pane,
            indicators: ui.painted_indicators,
            requested: session_transition::frame_instant(),
            #[cfg(all(feature = "world-preview", wgpu_renderer))]
            switch_id: next_switch_id(),
            started: Cell::new(None),
            direction,
            outgoing,
        }))
    }

    /// An interrupted switch before the previous arrival painted: there is no
    /// outgoing sheet to draw, but the new arrival still zooms in from `direction`.
    pub fn arrival_only(tab: u64, area: [f32; 4], direction: f32) -> Rc<Self> {
        Rc::new(Self::arriving(tab, area, direction, session_transition::frame_instant()))
    }

    fn arriving(tab: u64, area: [f32; 4], direction: f32, requested: Instant) -> Self {
        Self {
            tab,
            area,
            projection: (1., 0., 0.),
            navigation_zoom: 1.,
            strip_layout: Vec::new(),
            strip_fade: 0.,
            graph: Default::default(),
            focused: None,
            indicators: false,
            requested,
            #[cfg(all(feature = "world-preview", wgpu_renderer))]
            switch_id: next_switch_id(),
            started: Cell::new(None),
            direction,
            outgoing: false,
        }
    }

    #[cfg(all(feature = "world-preview", wgpu_renderer))]
    pub fn camera_switch(&self, now: Instant) -> (usize, f32, f32) {
        // SwitchDolly already eases the zoom. Feeding it the pane phase
        // concentrates the movement into the middle of the switch.
        (self.switch_id, self.fraction_at(now), self.direction())
    }

    pub fn waiting(&self) -> bool {
        self.started.get().is_none()
    }

    fn fraction_at(&self, now: Instant) -> f32 {
        self.started.get().map_or(0., |start| {
            (now.saturating_duration_since(start).as_secs_f32() / DURATION).min(1.)
        })
    }

    // Both sheets follow the same eased clock in logarithmic zoom space.
    pub fn phase_at(&self, now: Instant) -> f32 {
        smooth(self.fraction_at(now))
    }

    pub fn phase(&self) -> f32 {
        self.phase_at(session_transition::frame_instant())
    }

    /// Hold the outgoing view until the subscription has data. At the
    /// deadline start the same zoom with whatever is live, even if one
    /// terminal is still missing. A late frame must not restart the clock.
    pub fn prepare(&self, ready: bool, now: Instant) {
        if self.waiting() && (ready || now.saturating_duration_since(self.requested) >= TRANSITION_WAIT) {
            self.started.set(Some(now));
        }
    }

    pub fn scale(&self, phase: f32, outgoing: bool) -> f32 {
        2_f32.powf(self.direction * if outgoing { phase } else { phase - 1. })
    }

    /// +1 moves deeper (departing zooms in front, arriving zooms in from behind);
    /// -1 pulls back (arriving zooms in front, departing recedes behind).
    pub fn direction(&self) -> f32 {
        self.direction
    }
}

pub(super) fn zoom(
    (scale, x, y): (f32, f32, f32),
    center: [f32; 2],
    ratio: f32,
) -> (f32, f32, f32) {
    (
        scale * ratio,
        center[0] + (x - center[0]) * ratio,
        center[1] + (y - center[1]) * ratio,
    )
}

/// Parameters for a single sharp Push/Pull tab-transition graph pass painted
/// above the tab's live panes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct TabGraphPass {
    pub ratio: f32,
    pub opacity: f32,
    pub connected: f32,
}

/// Returns the single sharp vector graph pass for a Push/Pull tab layer, or
/// `None` while it is hidden.
pub(super) fn graph_pass(zoom_ratio: f32, opacity: Option<f32>) -> Option<TabGraphPass> {
    let alpha = opacity.unwrap_or(1.).clamp(0., 1.);
    (alpha > 0.).then_some(TabGraphPass {
        ratio: zoom_ratio,
        opacity: alpha,
        connected: alpha,
    })
}

/// TerminalWorld.TRANSITION_WAIT_SECONDS.
const TRANSITION_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// TabDepthMotion.RETIRE_DURATION.
pub(super) const RETIRE_DURATION: f32 = 0.18;

pub(super) use graffitty_scene_core::transition_fade::phase_f32 as smooth;

/// A Push/Pull layer a second switch interrupted (TabTransition2D.retire):
/// it keeps its zoom, opacity and blur and fades out over RETIRE_DURATION.
pub(super) struct Retired {
    pub layer: Rc<Departure>,
    pub ratio: f32,
    opacity: f32,
    pub blur: f32,
    started: Instant,
}

impl Retired {
    /// The layer's opacity now; None once it has faded.
    pub fn opacity(&self, now: Instant) -> Option<f32> {
        let t = now.saturating_duration_since(self.started).as_secs_f32() / RETIRE_DURATION;
        (self.opacity > 0. && t < 1.).then(|| self.opacity * (1. - smooth(t)))
    }
}

/// Flat2DWorld._retire_displayed_layers: an interrupted Push/Pull retires the
/// departing layer and the arriving one in their rendered back-to-front order,
/// keeping at most two, and returns the layers displaced. `arriving` is the
/// arriving tab as it was drawn; both keep drawing live.
pub(super) fn retire(
    stale: &mut Vec<Retired>,
    departure: Rc<Departure>,
    arriving: Option<Rc<Departure>>,
    now: Instant,
) -> Vec<Retired> {
    let phase = departure.phase_at(now);
    let blur = |outgoing: bool| 6. * if outgoing { phase } else { 1. - phase };
    let arriving = arriving.filter(|_| phase > 0.).map(|layer| Retired {
        layer,
        ratio: departure.scale(phase, false),
        opacity: phase,
        blur: blur(false),
        started: now,
    });
    // Preserve the exact back-to-front draw order used while active:
    // forward (+1): arriving behind outgoing; backward (-1): outgoing behind arriving.
    let outgoing = (departure.outgoing && phase < 1.).then(|| Retired {
        ratio: departure.scale(phase, true),
        opacity: 1. - phase,
        blur: blur(true),
        started: now,
        layer: departure.clone(),
    });
    if departure.direction() > 0. {
        stale.extend(arriving);
        stale.extend(outgoing);
    } else {
        stale.extend(outgoing);
        stale.extend(arriving);
    }
    let excess = stale.len().saturating_sub(2);
    stale.drain(..excess).collect()
}

/// The tabs a Push/Pull layer still draws, back to front: each retired
/// layer's, then the departing one's unless only its arrival zooms in. Each
/// once. Their panes stay subscribed and stream live until no layer shows
/// them (main.rs `sync_transition_subscriptions`).
pub(super) fn live_tabs(departure: Option<&Departure>, retired: &[Retired]) -> Vec<u64> {
    let mut tabs = Vec::new();
    let layers = retired.iter().map(|r| &*r.layer).chain(departure.filter(|d| d.outgoing));
    for layer in layers {
        if !tabs.contains(&layer.tab) {
            tabs.push(layer.tab);
        }
    }
    tabs
}

/// Main View's outline strength on every layer of a frame. A tab switch hides
/// it from the request, through the wait for the arriving panes, until the
/// last interrupted layer has faded; then it shows at `alpha` again. The
/// selection glow keeps `alpha` throughout.
pub(super) fn main_view_alpha(departure: Option<&Departure>, retired: &[Retired], alpha: f32) -> f32 {
    if departure.is_some() || !retired.is_empty() { 0. } else { alpha }
}

impl Desktop {
    /// Clear `self.departure`. Mirrors `Flat2DWorld._finish_transition_2d`: landing
    /// a Push/Pull transition resets any unfinished camera glide so handoff stays
    /// on the exact unglided target projection without a jump.
    pub(crate) fn clear_departure(&mut self) {
        if self.departure.take().is_some() {
            self.glide = None;
        }
    }

    /// Interrupt and retire `departure` with the arriving tab as drawn.
    pub(crate) fn retire_tab_transition(
        &mut self,
        departure: Rc<Departure>,
        arriving: Option<Rc<Departure>>,
        now: Instant,
    ) {
        retire(&mut self.retired_tabs, departure, arriving, now);
    }

    /// Keep the retired Push/Pull layers still fading whose tab is open, or
    /// closed while it was leaving.
    pub(crate) fn prune_retired_tabs(&mut self, now: Instant) {
        let (tabs, kept) = (&self.state.tabs, &self.transition_tabs);
        self.retired_tabs.retain(|layer| layer.opacity(now).is_some()
            && (tabs.contains_key(&layer.layer.tab) || kept.get(&layer.layer.tab).is_some_and(|tab| tab.closed.is_some())));
    }

    /// Clear all retired Push/Pull layers.
    pub(crate) fn clear_retired_tabs(&mut self) {
        self.retired_tabs.clear();
    }
}

/// Push/Pull direction from displayed left-to-right strip/family order
/// (`+1` moving right, `-1` moving left), falling back to `visible` order.
pub(super) fn switch_direction(
    strip_order: &[u64],
    visible: &[u64],
    subtabs: Option<&graffitty_workspace_core::state::Subtabs>,
    from_tab: u64,
    to_tab: u64,
) -> Option<f32> {
    if let (Some(from), Some(to)) = (
        strip_order.iter().position(|&t| t == from_tab),
        strip_order.iter().position(|&t| t == to_tab),
    ) {
        return Some(if to >= from { 1. } else { -1. });
    }
    if let Some(layout) = subtabs
        && let (Some((from_family, from_slot)), Some((to_family, to_slot))) =
            (layout.address(from_tab), layout.address(to_tab))
    {
        return Some(if to_family != from_family {
            if to_family > from_family { 1. } else { -1. }
        } else if to_slot >= from_slot {
            1.
        } else {
            -1.
        });
    }
    let from = visible.iter().position(|&t| t == from_tab)?;
    let to = visible.iter().position(|&t| t == to_tab)?;
    Some(if to >= from { 1. } else { -1. })
}

#[cfg(test)]
mod tests {
    use super::{DURATION, Departure, RETIRE_DURATION, graph_pass, live_tabs, main_view_alpha, smooth, switch_direction, zoom};
    use graffitty_workspace_core::state::Subtabs;
    use std::time::{Duration, Instant};

    fn departure(requested: Instant) -> Departure {
        Departure { outgoing: true, ..Departure::arriving(1, [0., 0., 800., 600.], 1., requested) }
    }

    fn on_tab(tab: u64, outgoing: bool, direction: f32, requested: Instant) -> Departure {
        Departure { outgoing, ..Departure::arriving(tab, [0., 0., 800., 600.], direction, requested) }
    }

    #[test]
    fn the_clock_waits_for_the_arriving_panes_up_to_two_seconds() {
        let now = Instant::now();
        let held = departure(now);
        held.prepare(false, now + Duration::from_millis(1900));
        assert!(held.waiting());
        assert_eq!(held.phase_at(now + Duration::from_millis(1900)), 0.);
        let started = now + Duration::from_millis(1950);
        held.prepare(true, started);
        assert_eq!(held.phase_at(started), 0.);
        assert!((held.phase_at(started + Duration::from_secs_f32(DURATION * 0.5)) - smooth(0.5)).abs() < 1e-6);
        assert_eq!(held.phase_at(started + Duration::from_millis(420)), 1.);
        held.prepare(false, now + Duration::from_secs(5));
        assert_eq!(held.phase_at(now + Duration::from_secs(5)), 1.);
    }

    #[test]
    fn a_late_terminal_releases_the_hold_without_cutting_the_camera() {
        let now = Instant::now();
        for direction in [1., -1.] {
            let old = on_tab(1, true, direction, now);
            let start = now + Duration::from_millis(2100);
            old.prepare(false, start);
            assert!(!old.waiting(), "a delayed frame must start the transition");
            assert_eq!(old.phase_at(start), 0.);
            assert_eq!(old.scale(old.phase_at(start), true), 1.);
            let mid = start + Duration::from_millis(210);
            old.prepare(true, mid);
            assert!((old.phase_at(mid) - 0.5).abs() < 1e-5);
            assert_eq!(old.phase_at(start + Duration::from_millis(420)), 1.);
        }
    }

    #[cfg(all(feature = "world-preview", wgpu_renderer))]
    #[test]
    fn a_timed_out_tab_and_a_ready_tab_draw_the_same_camera_path() {
        let start = Instant::now() + Duration::from_secs(2);
        for direction in [1., -1.] {
            let late = on_tab(1, true, direction, start - Duration::from_secs(2));
            let ready = on_tab(1, true, direction, start);
            let mut cameras: [graffitty_scene_core::world_follow::SwitchDolly; 2] = Default::default();
            for step in 0..=42 {
                let now = start + Duration::from_millis(step * 10);
                late.prepare(false, now);
                ready.prepare(true, now);
                let t = (now - start).as_secs_f64();
                let zoom = cameras[0].sample(Some(late.camera_switch(now)), false, t);
                assert_eq!(zoom, cameras[1].sample(Some(ready.camera_switch(now)), false, t));
                if step == 21 {
                    assert!((zoom - 1.) * direction > 0.05);
                }
            }
        }
    }

    #[test]
    fn push_pull_runs_on_reference_clocks() {
        assert_eq!(DURATION, 0.42);
        assert_eq!(RETIRE_DURATION, 0.18);
        assert_eq!(smooth(0.), 0.);
        assert_eq!(smooth(1.), 1.);
        assert!((smooth(0.5) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn switch_direction_follows_displayed_strip_and_family_order() {
        // Order [1, 2, 3] with families [[1, 3], [2]]: strip displays [3, 2].
        // Moving right from 3 to 2 must be +1, not -1 from raw order.
        let subtabs = Subtabs {
            positions: vec![[0, 0, 10, 10], [10, 0, 10, 10]],
            families: vec![vec![Some(1), Some(3)], vec![Some(2)]],
        };
        assert_eq!(switch_direction(&[3, 2], &[1, 2, 3], Some(&subtabs), 3, 2), Some(1.));
        assert_eq!(switch_direction(&[3, 2], &[1, 2, 3], Some(&subtabs), 2, 3), Some(-1.));
        // Switching to a sibling in another family not currently in strip uses family order.
        assert_eq!(switch_direction(&[1, 2], &[1, 2, 3], Some(&subtabs), 3, 2), Some(1.));
        // Moving within a family uses slot order.
        assert_eq!(switch_direction(&[1, 2], &[1, 2, 3], Some(&subtabs), 1, 3), Some(1.));
        assert_eq!(switch_direction(&[3, 2], &[1, 2, 3], Some(&subtabs), 3, 1), Some(-1.));
    }

    #[test]
    fn incoming_tab_graph_tracks_single_projection_alpha_and_handoff_without_double_paint_or_stale_markers() {
        use crate::graph::diagram::TransitionSnapshot;
        use std::rc::Rc;

        let area = [100., 50., 1000., 700.];
        let resting_projection = (1.25_f32, 80., 30.);
        let center = [640., 360.];
        let origin = [area[0] - resting_projection.1 / resting_projection.0, area[1] - resting_projection.2 / resting_projection.0];
        let sheet_endpoints = [[240., 180.], [620., 310.]];
        let project_pane = |proj: (f32, f32, f32), p: [f32; 2]| [
            proj.1 + (p[0] - area[0]) * proj.0,
            proj.2 + (p[1] - area[1]) * proj.0,
        ];

        // 1. A hidden waiting frame before the phase advances emits no graph pass.
        assert_eq!(graph_pass(0.5, Some(0.)), None);

        // 2. Across both forward (+1) and backward (-1) Push/Pull switches, the
        //    incoming graph tracks one stable projection zoomed around `center`
        //    with monotonic alpha/connected and exact endpoint continuity at handoff.
        for direction in [1.0_f32, -1.0_f32] {
            let now = Instant::now();
            let mut dep = departure(now);
            dep.direction = direction;
            let base_snap = TransitionSnapshot::fixture_route(
                origin,
                resting_projection.0,
                sheet_endpoints,
                Some(true),
            );
            let mut prev_alpha = 0.0_f32;
            let mut prev_dist_to_landing = f32::INFINITY;
            let live_a = project_pane(resting_projection, sheet_endpoints[0]);
            let live_b = project_pane(resting_projection, sheet_endpoints[1]);

            for step in 1..=10 {
                let phase = smooth(step as f32 / 10.);
                let ratio = dep.scale(phase, false);
                let pass = graph_pass(ratio, Some(phase)).expect("visible incoming graph pass");
                assert!(pass.opacity >= prev_alpha && pass.opacity <= 1., "monotonic alpha without fade reset");
                assert_eq!(pass.connected, pass.opacity, "incoming wires draw output->input with alpha");
                prev_alpha = pass.opacity;

                let zoomed = base_snap.zoomed(center, pass.ratio);
                let (wire_a, wire_b) = zoomed.wire_endpoints().expect("wire endpoints");
                let stroke_a = zoomed.stroke_screen_point(sheet_endpoints[0]);
                let stroke_b = zoomed.stroke_screen_point(sheet_endpoints[1]);
                let pane_proj = zoom(resting_projection, center, ratio);
                let expected_a = project_pane(pane_proj, sheet_endpoints[0]);
                let expected_b = project_pane(pane_proj, sheet_endpoints[1]);

                for i in 0..2 {
                    assert!((wire_a[i] - expected_a[i]).abs() < 1e-3, "CPU wire start matches pane projection");
                    assert!((wire_b[i] - expected_b[i]).abs() < 1e-3, "CPU wire end matches pane projection");
                    assert!((stroke_a[i] - expected_a[i]).abs() < 1e-3, "GPU stroke start matches pane projection");
                    assert!((stroke_b[i] - expected_b[i]).abs() < 1e-3, "GPU stroke end matches pane projection");
                }
                let dist = (wire_a[0] - live_a[0]).hypot(wire_a[1] - live_a[1]);
                assert!(dist <= prev_dist_to_landing + 1e-3, "endpoints converge monotonically toward handoff");
                prev_dist_to_landing = dist;
            }
            // Exact handoff continuity: final frame (phase=1) matches resting live graph_wires.
            let handoff = graph_pass(dep.scale(1., false), Some(1.)).unwrap();
            assert_eq!(handoff.ratio, 1.);
            assert_eq!(handoff.opacity, 1.);
            assert_eq!(handoff.connected, 1.);
            let landed = base_snap.zoomed(center, handoff.ratio);
            let (landed_a, landed_b) = landed.wire_endpoints().unwrap();
            for i in 0..2 {
                assert!((landed_a[i] - live_a[i]).abs() < 1e-4, "zero jump at handoff start");
                assert!((landed_b[i] - live_b[i]).abs() < 1e-4, "zero jump at handoff end");
            }
            // Live tab while retired tabs still fade (`opacity: None`, `ratio: 1.`) matches live handoff.
            let steady = graph_pass(1., None).unwrap();
            assert_eq!(steady, handoff);
        }

        // 3. Stale queue markers cleared mid-transition do not survive to handoff,
        //    and refreshing dynamic markers preserves retained stroke geometry in place.
        let mut retained = TransitionSnapshot::fixture_route(
            origin,
            resting_projection.0,
            sheet_endpoints,
            Some(true),
        );
        let strokes_before = retained.strokes_ptr();
        assert_eq!(retained.visible_indicator_count(1.), 1);
        retained.refresh_waiting(&[], 0.4);
        assert_eq!(retained.strokes_ptr(), strokes_before, "marker refresh must not reallocate stroke geometry");
        assert_eq!(retained.visible_indicator_count(1.), 0, "cleared queue marker absent at handoff");

        // 4. Interrupted Push/Pull retires both layers at the exact injected
        //    interrupt instant (never re-reading wall-clock `Instant::now()`),
        //    preserving arriving/outgoing phase and ratio with monotonic fade-out.
        let started = Instant::now() + Duration::from_secs(60);
        let interrupt = started + Duration::from_secs_f32(DURATION * 0.5);
        let active = Rc::new(departure(started));
        active.prepare(true, started);
        let mid_phase = active.phase_at(interrupt);
        assert!(mid_phase > 0.3 && mid_phase < 0.7);
        let arriving = Rc::new(departure(interrupt));
        let mut stale = Vec::new();
        super::retire(&mut stale, active.clone(), Some(arriving), interrupt);
        let retired_arrival = &stale[0];
        let at_interrupt = graph_pass(retired_arrival.ratio, retired_arrival.opacity(interrupt)).unwrap();
        assert!((at_interrupt.opacity - mid_phase).abs() < 1e-5, "retire continues from exact arrival alpha");
        assert!((at_interrupt.ratio - active.scale(mid_phase, false)).abs() < 1e-5, "retire keeps arrival ratio");
        let retired_outgoing = &stale[1];
        let outgoing_at_interrupt = graph_pass(retired_outgoing.ratio, retired_outgoing.opacity(interrupt)).unwrap();
        assert!((outgoing_at_interrupt.opacity - (1. - mid_phase)).abs() < 1e-5, "retire continues from exact outgoing alpha");
        assert!((outgoing_at_interrupt.ratio - active.scale(mid_phase, true)).abs() < 1e-5, "retire keeps outgoing ratio");
        let later = graph_pass(
            retired_arrival.ratio,
            retired_arrival.opacity(interrupt + Duration::from_secs_f32(RETIRE_DURATION * 0.5)),
        )
        .unwrap();
        assert!(later.opacity < at_interrupt.opacity && later.opacity > 0., "retired graph fades monotonically");
        assert_eq!(retired_arrival.opacity(interrupt + Duration::from_secs_f32(RETIRE_DURATION + 1e-3)), None);
    }

    #[test]
    fn single_frame_clock_keeps_prepare_phase_and_retire_gate_consistent() {
        use std::rc::Rc;

        let t_req = Instant::now() + Duration::from_secs(60);
        let active = Rc::new(departure(t_req));
        let t_start = t_req + Duration::from_millis(50);
        active.prepare(true, t_start);
        // Sampling at the same frame timestamp as `prepare` starts at exact phase 0.
        assert_eq!(active.phase_at(t_start), 0.);

        let t_mid = t_start + Duration::from_secs_f32(DURATION * 0.5);
        let phase_mid = active.phase_at(t_mid);
        assert!(phase_mid < 1.);
        let arriving = Rc::new(departure(t_mid));
        let mut stale = Vec::new();
        super::retire(&mut stale, active.clone(), Some(arriving), t_mid);
        assert_eq!(stale[0].opacity(t_mid), Some(phase_mid));
        assert_eq!(stale[1].opacity(t_mid), Some(1. - phase_mid));

        let t_end = t_start + Duration::from_millis(420);
        assert_eq!(active.phase_at(t_end), 1., "gate and phase agree at completion");
    }

    #[test]
    fn live_tabs_stream_every_tab_a_layer_still_draws_once_back_to_front() {
        use std::rc::Rc;
        let now = Instant::now();
        assert!(live_tabs(None, &[]).is_empty());
        // A plain switch: the departing tab draws until it lands.
        let leaving = on_tab(1, true, 1., now);
        assert_eq!(live_tabs(Some(&leaving), &[]), [1]);
        // An interrupted switch with no outgoing sheet: only its arrival zooms in.
        let arrival_only = on_tab(1, false, 1., now);
        assert!(live_tabs(Some(&arrival_only), &[]).is_empty());
        // 1 -> 2 interrupted by 2 -> 3: both retire (forward: arrival 2 behind
        // departing 1); 3's departure is 2 leaving again.
        let first = Rc::new(on_tab(1, true, 1., now));
        first.prepare(true, now);
        let mid = now + Duration::from_secs_f32(DURATION * 0.5);
        let mut retired = Vec::new();
        super::retire(&mut retired, first, Some(Rc::new(on_tab(2, true, 1., mid))), mid);
        let second = on_tab(2, true, 1., mid);
        assert_eq!(live_tabs(Some(&second), &retired), [2, 1], "each tab once, retired first");
        // Reversed back to 1 from 2: tab 1 is retired and arriving at once,
        // drawn live in both layers.
        let back = on_tab(2, true, -1., mid);
        assert_eq!(live_tabs(Some(&back), &retired), [2, 1]);
        assert!(live_tabs(None, &retired).contains(&1));
    }

    #[test]
    fn a_tab_stays_live_until_the_last_of_two_transition_layers_finishes() {
        let now = Instant::now();
        let mut retired = Vec::new();
        let first = std::rc::Rc::new(on_tab(1, true, 1., now));
        first.prepare(true, now);
        let mid = now + Duration::from_secs_f32(DURATION * 0.5);
        super::retire(&mut retired, first, Some(std::rc::Rc::new(on_tab(2, true, 1., mid))), mid);
        let second = on_tab(2, true, 1., mid);
        second.prepare(true, mid);
        assert_eq!(live_tabs(Some(&second), &retired), [2, 1]);
        let later = mid + Duration::from_secs_f32(super::RETIRE_DURATION + 0.001);
        retired.retain(|layer| layer.opacity(later).is_some());
        assert!(retired.is_empty());
        assert!(second.phase_at(later) > 0. && second.phase_at(later) < 1.);
        assert_eq!(live_tabs(Some(&second), &retired), [2]);
        let landed = mid + Duration::from_secs_f32(DURATION);
        assert_eq!(second.phase_at(landed), 1.);
        assert!(live_tabs(None, &retired).is_empty());
    }

    #[test]
    fn main_view_hides_for_the_whole_tab_switch_and_returns_after() {
        use std::rc::Rc;
        let now = Instant::now();
        assert_eq!(main_view_alpha(None, &[], 0.7), 0.7, "no switch: the fade's own strength");
        // Requested and waiting for the arriving panes: already hidden.
        let waiting = departure(now);
        assert!(waiting.waiting());
        assert_eq!(main_view_alpha(Some(&waiting), &[], 1.), 0.);
        // In flight, for either direction and an arrival-only zoom.
        waiting.prepare(true, now);
        let mid = now + Duration::from_secs_f32(DURATION * 0.5);
        assert!(waiting.phase_at(mid) > 0. && waiting.phase_at(mid) < 1.);
        assert_eq!(main_view_alpha(Some(&waiting), &[], 1.), 0.);
        assert_eq!(main_view_alpha(Some(&on_tab(2, false, -1., mid)), &[], 1.), 0.);
        // Interrupted: the retired layers still fade, so it stays hidden.
        let mut retired = Vec::new();
        super::retire(&mut retired, Rc::new(waiting), Some(Rc::new(on_tab(2, true, 1., mid))), mid);
        assert!(!retired.is_empty());
        assert_eq!(main_view_alpha(None, &retired, 1.), 0.);
        // The last retired layer faded and was pruned: it shows again.
        let faded = mid + Duration::from_secs_f32(RETIRE_DURATION + 0.01);
        retired.retain(|layer| layer.opacity(faded).is_some());
        assert_eq!(main_view_alpha(None, &retired, 1.), 1.);
    }

    #[cfg(all(feature = "world-preview", wgpu_renderer))]
    #[test]
    fn tab_dolly_spreads_the_zoom_across_the_whole_switch() {
        use graffitty_scene_core::world_follow::SwitchDolly;

        let start = Instant::now();
        for direction in [-1., 1.] {
            let tab = on_tab(1, true, direction, start);
            tab.prepare(true, start);
            let mut camera = SwitchDolly::default();
            let mut previous = 0_f32;
            // The quartic dolly peaks at a slope of 16 / (3 sqrt(3)).
            // Sample sparse frames too, where double easing looks like a cut.
            for i in 0..=10 {
                let t = i as f32 * 0.1;
                let now = start + Duration::from_secs_f32(t * DURATION);
                let zoom = camera.sample(Some(tab.camera_switch(now)), false, t as f64).log2();
                let bound = graffitty_scene_core::world_follow::DOLLY_OCTAVES * 3.1 * 0.1;
                assert!((zoom - previous).abs() < bound, "step {i}: {previous} to {zoom}");
                assert!((tab.phase_at(now) - smooth(t)).abs() < 1e-5);
                previous = zoom;
            }
            assert_eq!(previous, 0.);
        }
    }

    #[cfg(all(feature = "world-preview", wgpu_renderer))]
    #[test]
    fn a_reused_departure_address_keeps_the_camera_continuous_on_reversal() {
        use graffitty_scene_core::world_follow::SwitchDolly;

        let now = Instant::now();
        let mid = now + Duration::from_secs_f32(DURATION * 0.5);
        let mut slot = Box::new(on_tab(1, true, 1., now));
        let mut camera = SwitchDolly::default();
        slot.prepare(true, now);
        let displayed = camera.sample(Some(slot.camera_switch(mid)), false, 0.21);
        assert!(displayed > 1.);

        // Reuse exactly the same storage without relying on allocator behaviour.
        *slot = on_tab(2, false, -1., mid);
        let waiting = camera.sample(Some(slot.camera_switch(mid)), false, 0.21);
        assert_eq!(waiting, displayed);
        slot.prepare(true, mid);
        let back = camera.sample(Some(slot.camera_switch(mid + (mid - now))), false, 0.42);
        assert!(back < 1.);
    }

    #[test]
    fn a_departure_keeps_only_the_layout_it_left() {
        // Identity, geometry, the strip layout and the routed graph: no frames,
        // pane content, status content, GPU surfaces or cached textures.
        let leaving = Departure {
            strip_layout: vec![("status".into(), [0., 590., 800., 10.], 10.)],
            ..departure(Instant::now())
        };
        let Departure { tab, area, projection, navigation_zoom, strip_layout, strip_fade, graph: _, focused,
                        #[cfg(all(feature = "world-preview", wgpu_renderer))]
                        switch_id: _,
                        indicators, requested: _, started: _, direction, outgoing } = leaving;
        assert_eq!((tab, area, projection, navigation_zoom), (1, [0., 0., 800., 600.], (1., 0., 0.), 1.));
        assert_eq!(strip_layout, [("status".to_string(), [0., 590., 800., 10.], 10.)]);
        assert_eq!((strip_fade, focused, indicators, direction, outgoing), (0., None, false, 1., true));
    }

    #[test]
    fn interrupted_waiting_transition_retires_only_visible_layers_and_keeps_backward_order_and_cap() {
        use std::rc::Rc;

        let now = Instant::now();
        let existing = Rc::new(on_tab(10, true, 1., now));
        existing.prepare(true, now);
        let t1 = now + Duration::from_secs_f32(DURATION * 0.5);
        let mut stale = Vec::new();
        super::retire(&mut stale, existing, None, t1);
        assert_eq!(stale.len(), 1);
        assert_eq!(stale[0].layer.tab, 10);

        // Interrupting before phase advances (waiting or on the start instant):
        // the arriving tab has opacity 0 and must not be retired, evict `existing`,
        // or stay subscribed in `live_tabs`.
        let waiting = Rc::new(on_tab(1, true, 1., t1));
        let unseen_arrival = Rc::new(on_tab(2, true, 1., t1));
        let displaced = super::retire(&mut stale, waiting, Some(unseen_arrival), t1);
        assert!(displaced.is_empty(), "invisible arrival must not evict an active retired layer");
        assert_eq!(stale.iter().map(|r| r.layer.tab).collect::<Vec<_>>(), [10, 1]);
        assert_eq!(live_tabs(None, &stale), [10, 1]);
        assert_eq!(stale[1].opacity(t1), Some(1.));

        // Backward (-1) mid-flight interruption preserves outgoing behind arriving
        // and enforces the 2-layer cap, displacing the older two layers.
        let backward = Rc::new(on_tab(3, true, -1., t1));
        backward.prepare(true, t1);
        let t2 = t1 + Duration::from_secs_f32(DURATION * 0.5);
        let backward_arrival = Rc::new(on_tab(4, true, -1., t2));
        let displaced = super::retire(&mut stale, backward, Some(backward_arrival), t2);
        assert_eq!(displaced.iter().map(|r| r.layer.tab).collect::<Vec<_>>(), [10, 1]);
        assert_eq!(stale.iter().map(|r| r.layer.tab).collect::<Vec<_>>(), [3, 4], "backward: outgoing behind arriving");
    }

    #[test]
    fn reversing_every_four_frames_replaces_both_layers_until_the_last_switch_settles() {
        use std::rc::Rc;
        let start = Instant::now();
        let mut selected = 2;
        let mut active: Option<Rc<Departure>> = None;
        let mut stale = Vec::new();
        for frame in 0..120 {
            let now = start + Duration::from_secs_f64(f64::from(frame) / 60.);
            if (3..=67).contains(&frame) && (frame - 3) % 4 == 0 {
                if let Some(previous) = active.take() {
                    let arrival = Rc::new(on_tab(selected, false, previous.direction(), now));
                    let displaced = super::retire(&mut stale, previous, Some(arrival), now);
                    assert_eq!(displaced.len(), if frame == 7 { 0 } else { 2 });
                    assert_eq!(stale.len(), 2);
                    let opacity: f32 = stale.iter().map(|r| r.opacity(now).unwrap()).sum();
                    assert!((opacity - 1.).abs() < 1e-6);
                    assert_eq!(live_tabs(None, &stale), [2, 1]);
                }
                let direction = if selected == 2 { -1. } else { 1. };
                let next = Rc::new(on_tab(selected, true, direction, now));
                next.prepare(true, now);
                active = Some(next);
                selected = 3 - selected;
            }
            if let Some(layer) = &active {
                let phase = layer.phase_at(now);
                assert!((0.0..=1.0).contains(&phase));
                if frame == 119 {
                    assert_eq!(selected, 1);
                    assert_eq!(phase, 1.);
                    assert_eq!(layer.scale(phase, false), 1.);
                    assert!(stale.iter().all(|r| r.opacity(now).is_none()));
                }
            }
        }
    }

    #[test]
    fn departing_graph_retracts_monotonically_with_alpha() {
        let now = Instant::now();
        for direction in [1.0_f32, -1.0_f32] {
            let dep = on_tab(1, true, direction, now);
            let mut prev_connected = f32::INFINITY;
            for step in 0..10 {
                let phase = smooth(step as f32 / 10.);
                let pass = graph_pass(dep.scale(phase, true), Some(1. - phase)).expect("visible departing pass");
                assert_eq!(pass.connected, pass.opacity);
                assert!(pass.connected <= prev_connected && pass.connected > 0.);
                prev_connected = pass.connected;
            }
            assert_eq!(graph_pass(dep.scale(1., true), Some(0.)), None);
        }
    }

    thread_local! {
        static TRACE: std::cell::Cell<(bool, u32, u32, u32)> = const { std::cell::Cell::new((false, 0, 0, 0)) };
    }

    /// A recorder standing in for ATrace: (enabled, asks, begins, ends).
    struct Recorder;

    impl super::SystemTrace for Recorder {
        fn enabled() -> bool {
            let (on, asks, begins, ends) = TRACE.get();
            TRACE.set((on, asks + 1, begins, ends));
            on
        }
        fn begin(label: &std::ffi::CStr) {
            assert_eq!(label, super::TRACE_LABEL);
            let (on, asks, begins, ends) = TRACE.get();
            TRACE.set((on, asks, begins + 1, ends));
        }
        fn end() {
            let (on, asks, begins, ends) = TRACE.get();
            TRACE.set((on, asks, begins, ends + 1));
        }
    }

    fn recording(on: bool) {
        TRACE.set((on, 0, 0, 0));
    }

    fn calls() -> (u32, u32, u32) {
        let (_, asks, begins, ends) = TRACE.get();
        (asks, begins, ends)
    }

    #[test]
    fn the_trace_label_is_one_constant_name() {
        assert_eq!(super::TRACE_LABEL.to_str(), Ok("Graffitty.TabTransition"));
    }

    /// Outside a transition nothing is asked; without a recording nothing begins.
    #[test]
    fn a_frame_layers_scope_opens_only_while_a_trace_records_a_transition() {
        type Scope = super::TraceScope<Recorder>;
        recording(true);
        drop(Scope::open(false));
        assert_eq!(calls(), (0, 0, 0), "a resting frame never asks the system");
        recording(false);
        drop(Scope::open(true));
        assert_eq!(calls(), (1, 0, 0));
        recording(true);
        let scope = Scope::open(true);
        assert_eq!(calls(), (1, 1, 0));
        drop(scope);
        assert_eq!(calls(), (1, 1, 1));
    }

    /// main.rs's shape: one section spans every layer of a frame, skipped
    /// ones included, and ends once; each frame adds one. A trace that starts
    /// or stops mid-frame never leaves an unpaired end.
    #[test]
    fn each_frame_traces_its_tab_layers_as_one_section() {
        type Scope = super::TraceScope<Recorder>;
        recording(true);
        for frame in 1..=2 {
            let layers_trace = Scope::open(true);
            for layer in 0..3 {
                if layer == 1 {
                    continue;
                }
                assert_eq!(calls(), (frame, frame, frame - 1), "inside this frame's one section");
            }
            drop(layers_trace);
            assert_eq!(calls(), (frame, frame, frame));
        }
        recording(false);
        let unopened = Scope::open(true);
        TRACE.set((true, 0, 0, 0));
        drop(unopened);
        assert_eq!(calls(), (0, 0, 0), "no end without a begin");
        let opened = Scope::open(true);
        TRACE.set((false, 0, 1, 0));
        drop(opened);
        assert_eq!(calls(), (0, 1, 1), "a begun section ends after tracing stops");
    }

    /// main.rs traces a frame's layers while `tab_transitioning`: `departure.is_some() ||
    /// !retired.is_empty()`, with `retired` the layers whose opacity is Some.
    /// An interrupted switch keeps that true until its retired layers fade,
    /// also when the new departure is only an arrival.
    #[test]
    fn an_interrupted_switch_keeps_its_layers_traced_until_they_fade() {
        use std::rc::Rc;
        let now = Instant::now();
        let first = Rc::new(on_tab(1, true, 1., now));
        first.prepare(true, now);
        let mid = now + Duration::from_secs_f32(DURATION * 0.5);
        let mut retired = Vec::new();
        super::retire(&mut retired, first, Some(Rc::new(on_tab(2, true, 1., mid))), mid);
        let traced = |departure: Option<&Departure>, at: Instant| {
            departure.is_some() || retired.iter().any(|layer| layer.opacity(at).is_some())
        };
        let arrival = Departure::arrival_only(3, [0., 0., 800., 600.], 1.);
        assert!(traced(Some(&*arrival), mid), "the arrival-only switch draws its layers");
        assert!(traced(None, mid + Duration::from_secs_f32(RETIRE_DURATION * 0.5)), "fading interrupted layers");
        assert!(!traced(None, mid + Duration::from_secs_f32(RETIRE_DURATION) + Duration::from_millis(1)), "nothing left to draw");
    }

    #[test]
    fn interrupted_push_pull_at_180ms_preserves_displayed_fade_and_restores_destination() {
        // 1) 14 -> 13 arrival midpoint has active fade in (0.1, 0.9) and settles at scale 1.0. 2)
        // 13 -> 14 interrupted after 180 ms by 14 -> 13 preserves exact displayed fade & scale
        //    on both retired layers, retires them after RETIRE_DURATION, and lands tab 13 live.
        use std::rc::Rc;

        let t0 = Instant::now();
        let first = on_tab(14, true, -1., t0);
        first.prepare(true, t0);
        let t_mid = t0 + Duration::from_millis(210);
        let mid_phase = first.phase_at(t_mid);
        assert!(mid_phase > 0.4 && mid_phase < 0.7, "sampled mid-arrival phase {mid_phase}");
        assert!(mid_phase > 0.1 && mid_phase < 0.9, "incoming fade active mid-arrival");
        assert!(1. - mid_phase > 0.1 && 1. - mid_phase < 0.9, "outgoing fade active mid-arrival");
        let t_settled = t0 + Duration::from_millis(420);
        assert_eq!(first.phase_at(t_settled), 1.);
        assert_eq!(first.scale(1., false), 1.);
        assert_eq!(zoom((1.25, 40., 20.), [640., 400.], first.scale(1., false)), (1.25, 40., 20.));

        // Interrupt 13 -> 14 at 180 ms and reverse back to 13.
        let t1 = t_settled + Duration::from_millis(300);
        let forward = Rc::new(on_tab(13, true, 1., t1));
        forward.prepare(true, t1);
        let t_interrupt = t1 + Duration::from_millis(180);
        let phase_at_interrupt = forward.phase_at(t_interrupt);
        assert!(
            phase_at_interrupt > 0.1 && phase_at_interrupt < 0.9,
            "180 ms interrupt must be mid-fade, got {phase_at_interrupt}"
        );
        let expected_in_scale = forward.scale(phase_at_interrupt, false);
        let expected_out_scale = forward.scale(phase_at_interrupt, true);

        let arriving_14 = Rc::new(on_tab(14, true, 1., t_interrupt));
        let mut stale = Vec::new();
        let displaced = super::retire(&mut stale, forward.clone(), Some(arriving_14), t_interrupt);
        assert!(displaced.is_empty());
        assert_eq!(stale.len(), 2);
        assert_eq!(stale[0].layer.tab, 14, "forward: arriving 14 behind outgoing 13");
        assert_eq!(stale[1].layer.tab, 13);
        assert!(
            (stale[0].opacity(t_interrupt).unwrap() - phase_at_interrupt).abs() < 1e-6,
            "interrupted arriving layer must keep its displayed fade"
        );
        assert!(
            (stale[1].opacity(t_interrupt).unwrap() - (1. - phase_at_interrupt)).abs() < 1e-6,
            "interrupted outgoing layer must keep its displayed fade"
        );
        assert_eq!(stale[0].ratio, expected_in_scale);
        assert_eq!(stale[1].ratio, expected_out_scale);

        let reverse = on_tab(14, true, -1., t_interrupt);
        reverse.prepare(true, t_interrupt);
        assert_eq!(main_view_alpha(Some(&reverse), &stale, 1.), 0.);
        assert_eq!(live_tabs(Some(&reverse), &stale), [14, 13]);

        // After RETIRE_DURATION, retired layers are completely gone; after DURATION, tab 13 lands live.
        let t_retired_done = t_interrupt + Duration::from_secs_f32(RETIRE_DURATION) + Duration::from_millis(1);
        assert_eq!(stale[0].opacity(t_retired_done), None);
        assert_eq!(stale[1].opacity(t_retired_done), None);
        stale.retain(|layer| layer.opacity(t_retired_done).is_some());
        assert!(stale.is_empty());

        let t_landed = t_interrupt + Duration::from_millis(420);
        assert_eq!(reverse.phase_at(t_landed), 1.);
        assert_eq!(reverse.scale(1., false), 1.);
        assert!(live_tabs(None, &stale).is_empty());
        assert_eq!(main_view_alpha(None, &stale, 1.), 1.);
    }

    #[test]
    fn push_pull_departure_and_retired_layers_retain_strip_layout_and_mode_names() {
        use super::Mode;
        use std::rc::Rc;

        assert_eq!(Mode::PushPull.name(), "push_pull");
        assert_eq!(Mode::None.name(), "none");

        let t0 = Instant::now();
        let strips = vec![("t1".to_owned(), [12., 24., 140., 18.], 18.)];
        let departing = Rc::new(Departure {
            strip_layout: strips.clone(),
            strip_fade: 1.0,
            focused: Some(1),
            indicators: true,
            ..on_tab(1, true, 1., t0)
        });
        departing.prepare(true, t0);
        assert_eq!(live_tabs(Some(&*departing), &[]), [1]);
        assert_eq!(departing.strip_layout, strips);
        assert_eq!(departing.strip_fade, 1.0);

        // Interruption at 180 ms keeps the departing tab's strip layout, fade,
        // and focused pane on the retired layer while the arrival zooms in.
        let t_interrupt = t0 + Duration::from_millis(180);
        let arriving_strips = vec![("t2".to_owned(), [40., 60., 130., 18.], 18.)];
        let arriving = Rc::new(Departure {
            strip_layout: arriving_strips.clone(),
            strip_fade: 1.0,
            focused: Some(2),
            ..on_tab(2, true, 1., t_interrupt)
        });
        let mut stale = Vec::new();
        super::retire(&mut stale, departing, Some(arriving), t_interrupt);
        assert_eq!(stale.len(), 2);
        assert_eq!(stale[0].layer.tab, 2);
        assert_eq!(stale[0].layer.strip_layout, arriving_strips);
        assert_eq!(stale[0].layer.strip_fade, 1.0);
        assert_eq!(stale[1].layer.tab, 1);
        assert_eq!(stale[1].layer.strip_layout, strips);
        assert_eq!(stale[1].layer.strip_fade, 1.0);
        assert_eq!(stale[1].layer.focused, Some(1));

        // An arrival-only switch has no outgoing sheet, no leaving strips, and
        // is not added to `live_tabs` as a departing layer.
        let arrival_only = Departure::arrival_only(3, [0., 0., 800., 600.], -1.);
        assert!(!arrival_only.outgoing);
        assert!(arrival_only.strip_layout.is_empty());
        assert_eq!(arrival_only.strip_fade, 0.0);
        assert_eq!(live_tabs(Some(&*arrival_only), &stale), [2, 1]);
    }
}
