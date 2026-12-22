//! Large-graph Push/Pull tab-switch benchmark trial.
//!
//! Hidden window, no display link: exercises real `Desktop::select` Push/Pull
//! tab switches between a 12-pane agent-graph tab (10 / 100 / 300 edges) and a
//! companion tab using the release `terminal-bench` `Offscreen` path.
//!
//! Driven by `tests/gpui/graph_tab_push_bench.py` with env vars:
//! - `GRAFFITTY_TEST_GRAPH_TAB_PUSH=1`
//! - `GRAFFITTY_TEST_GRID_DIR=<evidence dir>`
//! - `GRAFFITTY_TEST_PANES=<panes on graph tab, default 12>`
//! - `GRAFFITTY_TEST_EDGES=<expected edges on graph tab>`
//! - `GRAFFITTY_TEST_ROUNDS=<push+pull round trips, default 3>`
//! - `GRAFFITTY_TEST_GRAPH_ZOOM=<sheet zoom>`: optional; replaces the grid fit
//!   (`fit_zoom`) so pane count and zoom can be varied separately.
//! - `GRAFFITTY_TEST_RECEIPT_MARKERS=1`: skip timing; capture synthetic
//!   received queues at 4.6x and 0.45x instead (`receipts.json` + PNGs).
//! - `GRAFFITTY_TEST_LIVE_PANES=<graph tab pane>,<other tab pane>`: panes
//!   printing a tick every 30 ms, so each switch shows both layers updating.
//! - `GRAFFITTY_TEST_DIRECT_TEXT=motion|static`: optional offline A/B; paint
//!   terminals on shipped Android's direct path with / without the motion
//!   glyph density (`terminal_bench::DirectText`). `trace.json` `direct_text`
//!   proves the path ran (`direct_evidence`).
//!
//! A scenery world (`--plugin=<world folder>`) finishes streaming and draws
//! before the graph tab settles (`scenery_ready`), so no capture or timed
//! frame shows it half built.
//!
//! Push/Pull zooms and fades the live panes and graph: every switch records
//! the snapshots it took (none allowed; only Fly session switches take them),
//! panes painted from anything but their live frame, each ticking pane's
//! frames in flight and the wires the graph's layer painted
//! (`terminal_bench::TransitionPaint`).
//!
//! Two latencies per switch:
//! - `time_to_first_animated_frame_ms`: ready latency, the first frame after
//!   whose draw the clock runs. That draw can still show phase 0 when the
//!   clock started inside it.
//! - `time_to_first_moving_frame_ms`: the first frame drawn at a phase above 0
//!   (`drawn_phase`, the clock read at the frame's start).
use super::{WorkspaceTrial, pin_resources, thread_cpu_ms};
#[cfg(feature = "macos-wgpu")]
use super::{
    PAINT_COUNTS, PAINT_PASSES, PAINT_PROFILE, pass_counts, profile_counts, render_counts,
};
use crate::tab_transition::{Departure, Mode};
use super::super::{
    CAPTURES, DirectText, PAINT_END, PATCHES, STAGES, TransitionPaint, direct_text, take_direct_paints,
    take_transition,
};
use gpui::*;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Frames to settle layout/zoom on the graph tab before timing switches.
const SETTLE_FRAMES: u32 = 15;
/// Resting frames between consecutive Push/Pull switches so glide/lens settle.
const REST_FRAMES: u32 = 10;
/// Frame pacing interval (120 Hz nominal) matching `workspace.rs`.
const FRAME_INTERVAL: Duration = Duration::from_millis(8);
/// Hard safety ceiling per run so a stalled fixture never hangs forever.
const TIMEOUT_SECS: u64 = 120;
/// Mid-transition phase window (~0.5) for unmeasured Push/Pull visual captures,
/// keeping both departing (`1 - phase`) and arriving (`phase`) graph layers visible.
const VISUAL_MID_MIN: f32 = 0.45;
const VISUAL_MID_MAX: f32 = 0.75;
/// One 120 Hz frame, for counting frames over budget (reported, not judged).
const FRAME_BUDGET_MS: f64 = 1000. / 120.;

/// The sheet zoom the graph tab settles at: `requested` when it is a positive
/// finite zoom, otherwise a grid fit that shrinks as `panes` outgrow a square
/// (16 panes: 0.45, 17: 0.36).
pub(super) fn fit_zoom(panes: usize, requested: Option<f32>) -> f32 {
    requested
        .filter(|zoom| zoom.is_finite() && *zoom > 0.)
        .unwrap_or_else(|| 1.8 / (panes as f32).sqrt().ceil())
}

fn should_capture_mid_visual(
    already_captured: bool,
    waiting: bool,
    phase: f32,
    graph_visible: bool,
) -> bool {
    !already_captured
        && !waiting
        && graph_visible
        && phase >= VISUAL_MID_MIN
        && phase < VISUAL_MID_MAX
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Direction {
    /// Leave graph tab (`graph_tab -> other_tab`).
    Push,
    /// Enter graph tab (`other_tab -> graph_tab`).
    Pull,
}

impl Direction {
    fn as_str(self) -> &'static str {
        match self {
            Self::Push => "push",
            Self::Pull => "pull",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VisualPhase {
    Push,
    Pull,
}

/// Layers of a Push/Pull, indexing `[outgoing, incoming]` pairs.
const OUTGOING: usize = 0;
const INCOMING: usize = 1;

/// One switch's live-component evidence, from what its layers painted.
#[derive(Default)]
struct LiveEvidence {
    /// Snapshots or captures the switch took, by kind: none allowed.
    snapshots: BTreeMap<&'static str, u32>,
    /// Pane paints from a frame other than the pane's live one.
    stale_panes: u32,
    /// Frames drawn between phase 0 and 1.
    flight_frames: u32,
    /// Pane paints in flight that reached a terminal paint, `[outgoing, incoming]`.
    painted_panes: [u32; 2],
    /// Distinct `tick N` values each layer's ticking pane painted in flight,
    /// read from the frames its terminal paint drew: live PTY output.
    ticker_ticks: [BTreeSet<u64>; 2],
    /// Wire counts the graph's layer painted in flight: one when stable.
    graph_wires: BTreeSet<usize>,
    /// Frames in flight whose graph layer painted no graph.
    graph_missing_frames: u32,
}

impl LiveEvidence {
    /// One drawn frame. `stale`: its pane paints that missed the live frame;
    /// `tickers`: each layer's ticking pane; `graph`: the layer holding the graph.
    fn observe(&mut self, paint: &TransitionPaint, stale: u32, in_flight: bool, tickers: [Option<u64>; 2], graph: usize) {
        for (&kind, &n) in &paint.snapshots {
            *self.snapshots.entry(kind).or_default() += n;
        }
        self.stale_panes += stale;
        if !in_flight {
            return;
        }
        self.flight_frames += 1;
        for (id, outgoing, frame) in paint.painted_panes() {
            let layer = if outgoing { OUTGOING } else { INCOMING };
            self.painted_panes[layer] += 1;
            if tickers[layer] == Some(id) {
                self.ticker_ticks[layer].extend(crate::terminal_bench::latest_tick(frame));
            }
        }
        let mut painted = false;
        for (outgoing, wires) in paint.painted_graphs() {
            if outgoing == (graph == OUTGOING) {
                self.graph_wires.insert(wires);
                painted = true;
            }
        }
        if !painted {
            self.graph_missing_frames += 1;
        }
    }

    fn json(&self) -> Value {
        json!({
            "snapshots": self.snapshots,
            "stale_panes": self.stale_panes,
            "flight_frames": self.flight_frames,
            "painted_panes": self.painted_panes,
            "ticker_frames": self.ticker_ticks.each_ref().map(BTreeSet::len),
            "ticker_ticks": self.ticker_ticks.each_ref().map(|t| [t.first().copied(), t.last().copied()]),
            "graph_wires": self.graph_wires,
            "graph_missing_frames": self.graph_missing_frames,
        })
    }
}

/// Pane paints this frame, waiting or in flight, from a frame other than
/// the pane's newest scene when its layer was laid out (a preview, copy or
/// snapshot). A layer laid out but not painted (opacity 0) shows nothing stale.
fn stale_panes(paint: &TransitionPaint) -> u32 {
    let painted = |identity| paint.painted.iter().any(|f| std::rc::Rc::as_ptr(f) as usize == identity);
    paint.panes.iter().filter(|&&(_, identity, _, live)| !live && painted(identity)).count() as u32
}

struct ActiveSwitch {
    round: u32,
    direction: Direction,
    requested_at: Instant,
    waiting_frames: u32,
    animated_frames: u32,
    first_animated_frame_ms: Option<f64>,
    first_moving_frame_ms: Option<f64>,
    frames_before_moving: u32,
    total_ink_captures: u32,
    total_ink_patches: u64,
    graph_visible_frames: u32,
    direct: DirectPaints,
    live: LiveEvidence,
    frames: Vec<Value>,
}

/// `GRAFFITTY_TEST_DIRECT_TEXT` evidence for one switch: terminal paints on
/// the direct path, those at the motion density, and in-flight frames with any.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct DirectPaints {
    paints: u32,
    motion: u32,
    flight_motion_frames: u32,
}

impl DirectPaints {
    fn observe(&mut self, (paints, motion): (u32, u32), in_flight: bool) {
        self.paints += paints;
        self.motion += motion;
        self.flight_motion_frames += u32::from(in_flight && motion > 0);
    }
}

/// Whether a run's switches show the requested terminal path actually ran.
/// `off` paints nothing directly; both direct modes retain no ink and paint
/// every switch directly; `motion` uses the motion density in flight, `static` never.
fn direct_evidence(mode: DirectText, switches: &[Value]) -> Value {
    let count = |s: &Value, key: &str| s[key].as_u64().unwrap_or(0);
    let mut failures = Vec::new();
    for (i, s) in switches.iter().enumerate() {
        let (paints, motion) = (count(s, "direct_paints"), count(s, "motion_paints"));
        let (captures, flight) = (count(s, "total_ink_captures"), count(s, "flight_motion_frames"));
        let mut fail = |why: &str| failures.push(format!("switch {i}: {why}"));
        match mode {
            DirectText::Off => if paints > 0 { fail("direct paints without GRAFFITTY_TEST_DIRECT_TEXT") },
            DirectText::Motion | DirectText::Static => {
                if captures > 0 { fail("retained ink captured on the direct path") }
                if paints == 0 { fail("no direct terminal paint") }
            }
        }
        match mode {
            DirectText::Motion if flight == 0 => fail("no in-flight frame used the motion density"),
            DirectText::Off | DirectText::Static if motion > 0 => fail("motion density used"),
            _ => {}
        }
    }
    if switches.is_empty() {
        failures.push("no switches".into());
    }
    json!({"mode": mode.as_str(), "ok": failures.is_empty(), "failures": failures})
}

impl ActiveSwitch {
    fn new(round: u32, direction: Direction, requested_at: Instant) -> Self {
        Self {
            round,
            direction,
            requested_at,
            waiting_frames: 0,
            animated_frames: 0,
            first_animated_frame_ms: None,
            first_moving_frame_ms: None,
            frames_before_moving: 0,
            total_ink_captures: 0,
            total_ink_patches: 0,
            graph_visible_frames: 0,
            direct: DirectPaints::default(),
            live: LiveEvidence::default(),
            frames: Vec::new(),
        }
    }

    /// The layer holding the graph: Push leaves it, Pull brings it in.
    fn graph_layer(&self) -> usize {
        match self.direction {
            Direction::Push => OUTGOING,
            Direction::Pull => INCOMING,
        }
    }

    /// Each layer's ticking pane, from `(graph tab pane, other tab pane)`.
    fn tickers(&self, live: Option<(u64, u64)>) -> [Option<u64>; 2] {
        let Some((graph, other)) = live else { return [None; 2] };
        match self.direction {
            Direction::Push => [Some(graph), Some(other)],
            Direction::Pull => [Some(other), Some(graph)],
        }
    }

    /// Count one drawn frame. `waiting` is read after the draw (ready
    /// latency); `drawn_phase` is the phase that draw used (motion latency).
    fn observe(&mut self, waiting: bool, drawn_phase: f32, graph_visible: bool) {
        let elapsed = self.requested_at.elapsed().as_secs_f64() * 1000.;
        if waiting {
            self.waiting_frames += 1;
        } else {
            self.first_animated_frame_ms.get_or_insert(elapsed);
            self.animated_frames += 1;
            if graph_visible {
                self.graph_visible_frames += 1;
            }
        }
        if self.first_moving_frame_ms.is_none() {
            if drawn_phase > 0. {
                self.first_moving_frame_ms = Some(elapsed);
            } else {
                self.frames_before_moving += 1;
            }
        }
    }

    fn finish(self) -> Value {
        let first_ms = self
            .first_animated_frame_ms
            .expect("Push/Pull switch finished without an animated frame");
        let over_budget = self
            .frames
            .iter()
            .filter(|f| f["draw_ms"].as_f64().is_some_and(|ms| ms > FRAME_BUDGET_MS))
            .count();
        json!({
            "round": self.round,
            "direction": self.direction.as_str(),
            "time_to_first_animated_frame_ms": first_ms,
            "time_to_first_moving_frame_ms": self.first_moving_frame_ms,
            "waiting_frames": self.waiting_frames,
            "frames_before_moving": self.frames_before_moving,
            "animated_frames": self.animated_frames,
            "total_ink_captures": self.total_ink_captures,
            "total_ink_patches": self.total_ink_patches,
            "snapshots": self.live.snapshots.values().sum::<u32>(),
            "over_budget_frames": over_budget,
            "graph_visible_frames": self.graph_visible_frames,
            "direct_paints": self.direct.paints,
            "motion_paints": self.direct.motion,
            "flight_motion_frames": self.direct.flight_motion_frames,
            "live": self.live.json(),
            "frames": self.frames,
        })
    }
}

/// Fixed zooms for the opt-in receipt-marker evidence.
const RECEIPT_ZOOMS: [(f32, &str); 2] = [(4.6, "receipts-4.6x"), (0.45, "receipts-0.45x")];

/// Opt-in receipt-marker evidence: every edge gets a synthetic received queue
/// (no graph service calls). Each fixed zoom first pans the markers' centroid
/// to the canvas center, then zooms about that center, and is captured only
/// once both still hold `REST_FRAMES` frames after the last gesture.
#[derive(Default)]
struct ReceiptMarkers {
    stage: usize,
    rest: u32,
    moves: u32,
    shots: Vec<Value>,
}

/// Gesture steps allowed per zoom before capturing whatever is shown.
const RECEIPT_MOVES: u32 = 60;

impl ReceiptMarkers {
    /// `Some(capture this frame)` while running, `None` once every zoom is captured.
    fn step(
        &mut self,
        ui: &mut crate::Desktop,
        win: &mut Window,
        cx: &mut Context<crate::Desktop>,
        area: [f32; 4],
        dir: &std::path::Path,
    ) -> Option<bool> {
        let &(zoom, name) = RECEIPT_ZOOMS.get(self.stage)?;
        // Server graph pushes rebuild the flow, so restate the queues each frame.
        // A blink near zero keeps the markers at full alpha.
        let edges = ui
            .connection
            .client
            .graph()
            .map(|g| g.edges.clone())
            .unwrap_or_default();
        let flow = &mut ui.graph.live.flow;
        flow.waiting = edges
            .iter()
            .filter_map(|edge| {
                Some(graffitty_client_core::graph_flow::Waiting {
                    edge: edge.key(),
                    edge_revision: edge.revision?,
                    received: true,
                    failed: false,
                    ids: std::collections::BTreeSet::from([format!("bench:{}", edge.key())]),
                })
            })
            .collect();
        flow.blink = 0.;
        let expected = flow.waiting.len();
        cx.notify();
        let (stroke_zoom, markers) = ui.painted_indicator_windows();
        if expected == 0 || markers.len() != expected {
            return Some(false);
        }
        // Gestures only start on the unobscured canvas, so aim at its center.
        let view = win.viewport_size();
        let (w, h) = (
            f32::from(view.width),
            f32::from(view.height) - ui.chrome_height(),
        );
        let [left, right, top, bottom] = ui.docks.insets(w, h);
        let canvas = [
            left,
            ui.tab_bar_height() + top,
            w - right,
            ui.tab_bar_height() + h - bottom,
        ];
        let center = [(canvas[0] + canvas[2]) / 2., (canvas[1] + canvas[3]) / 2.];
        let n = markers.len() as f32;
        let sum = markers
            .iter()
            .fold([0., 0.], |s, m| [s[0] + m.2[0], s[1] + m.2[1]]);
        let off = [center[0] - sum[0] / n, center[1] - sum[1] / n];
        let scale = ui.sheet_projection(win, area).0;
        let at = point(px(center[0]), px(center[1]));
        let centered = off[0].hypot(off[1]) <= 1.;
        let zoomed = (scale - zoom).abs() <= zoom * 0.001;
        // Let each gesture land (and any glide or refit show) before measuring again.
        if self.rest > 0 {
            self.rest -= 1;
            return Some(false);
        }
        if (!centered || !zoomed) && self.moves < RECEIPT_MOVES {
            // Pan first so the zoom anchor is the markers' centroid.
            let (factor, delta) = if centered {
                (zoom / scale, [0., 0.])
            } else {
                (1., off)
            };
            ui.transform_workspace_from(factor, at, delta, at, win, cx);
            self.moves += 1;
            self.rest = REST_FRAMES;
            return Some(false);
        }
        let markers: Vec<Value> = markers
            .into_iter()
            .map(|(edge, received, at)| json!({"edge": edge, "received": received, "at": at}))
            .collect();
        self.shots.push(json!({
            "name": name,
            "target_zoom": zoom,
            "sheet_zoom": scale,
            "stroke_zoom": stroke_zoom,
            "pixels_per_point": win.scale_factor(),
            "canvas": canvas,
            "centroid_offset": off,
            "moves": self.moves,
            "sidebar": ui.sidebar,
            "image": format!("{name}.png"),
            "markers": markers,
        }));
        cx.global_mut::<WorkspaceTrial>().capture = Some(dir.join(format!("{name}.png")));
        (self.stage, self.moves) = (self.stage + 1, 0);
        Some(true)
    }
}

/// Why a held Push/Pull has not started its clock, after this frame's paint:
/// arriving panes without a first scene, otherwise the clock itself. Live
/// layers need no capture, so "clock" frames are a wait the probe rejects.
fn wait_reason(waiting: bool, missing_panes: usize) -> &'static str {
    match (waiting, missing_panes) {
        (false, _) => "",
        (true, 1..) => "frames",
        (true, 0) => "clock",
    }
}

/// The phase a frame drew: the departure clock read at the frame's start,
/// after its draw. A clock that started inside that draw reads 0 here, as
/// the frame showed; an ended transition drew its landing (1).
fn drawn_phase(departure: Option<&Departure>, frame_start: Instant) -> f32 {
    departure.map_or(1., |d| d.phase_at(frame_start))
}

/// Subscribed terminal panes still waiting for their first scene, as
/// `arriving_drawn` in `Desktop::render` counts them.
fn missing_panes(ui: &crate::Desktop) -> usize {
    ui.subscribed
        .iter()
        .filter(|id| id.0 < graffitty_protocol::pane_id::CHROMIUM_BASE && !ui.frames.contains_key(&id.0))
        .count()
}

/// A scenery world has finished streaming
/// and drawn once, so no capture or timed frame shows it half built. Flat
/// worlds have none. A world that stopped loading ends the trial.
#[cfg(all(feature = "world-preview", wgpu_renderer))]
pub(super) fn scenery_ready(ui: &crate::Desktop) -> bool {
    match ui.preview.as_ref() {
        Some(preview) => preview.borrow().scenery_ready().unwrap_or_else(|error| panic!("world stopped: {error}")),
        None => matches!(ui.world, crate::framing::World::Flat2D | crate::framing::World::Flat3D),
    }
}

#[cfg(not(all(feature = "world-preview", wgpu_renderer)))]
pub(super) fn scenery_ready(_: &crate::Desktop) -> bool {
    true
}

pub(super) fn panes_ready(ui: &crate::Desktop, expected: usize) -> bool {
    ui.subscribed.len() == expected
        && ui.subscribed.iter().all(|id| ui.frames.contains_key(&id.0))
}

pub(super) fn export_pane_rects(ui: &crate::Desktop, win: &Window, area: [f32; 4]) -> Vec<[f32; 4]> {
    let (scale, ox, oy) = ui.sheet_projection(win, area);
    ui.pane_rects
        .values()
        .map(|r| {
            [
                ox + (r[0] - area[0]) * scale,
                ui.tab_bar_height() + oy + (r[1] - area[1]) * scale,
                r[2] * scale,
                r[3] * scale,
            ]
            .map(|p| p * win.scale_factor())
        })
        .collect()
}

pub(super) fn reset_frame_counters() {
    take_transition();
    STAGES.with_borrow_mut(Vec::clear);
    PAINT_END.set(None);
    CAPTURES.set(0);
    PATCHES.set((0, 0, 0));
    take_direct_paints();
    #[cfg(feature = "macos-wgpu")]
    {
        gpui_wgpu::take_render_counts();
        gpui_wgpu::take_pass_counts();
        gpui_wgpu::take_profile();
    }
}

fn build_frame_sample(
    index: usize,
    waiting: bool,
    (phase, drawn_phase): (f32, f32),
    start: Instant,
    cpu_start: f64,
    snapshots: u32,
    graph_visible: bool,
    (wait_reason, missing_panes): (&'static str, usize),
) -> (Value, u32, u64, (u32, u32)) {
    let draw_ms = start.elapsed().as_secs_f64() * 1000.;
    let cpu_ms = thread_cpu_ms() - cpu_start;
    let paint_ms = PAINT_END
        .get()
        .expect("workspace frame was not painted")
        .duration_since(start)
        .as_secs_f64()
        * 1000.;
    let stages = STAGES.with_borrow(|stages| {
        stages
            .iter()
            .map(|(name, at)| (*name, at.duration_since(start).as_secs_f64() * 1000.))
            .collect::<BTreeMap<_, _>>()
    });
    let ink_captures = CAPTURES.get();
    let ink_patches = PATCHES.get().0;
    let direct = take_direct_paints();
    let sample = json!({
        "frame": index,
        "waiting": waiting,
        "wait_reason": wait_reason,
        "missing_panes": missing_panes,
        "phase": phase,
        "drawn_phase": drawn_phase,
        "draw_ms": draw_ms,
        "cpu_ms": cpu_ms,
        "paint_ms": paint_ms,
        "submit_ms": draw_ms - paint_ms,
        "ink_captures": ink_captures,
        "ink_patches": ink_patches,
        "direct_paints": direct.0,
        "motion_paints": direct.1,
        "snapshots": snapshots,
        "graph_visible": graph_visible,
        "stages": stages,
    });
    #[cfg(feature = "macos-wgpu")]
    let sample = {
        let mut sample = sample;
        sample["wgpu_paint"] = render_counts(PAINT_COUNTS.get());
        sample["wgpu_passes_paint"] = pass_counts(PAINT_PASSES.get());
        sample["wgpu_passes_submit"] = pass_counts(gpui_wgpu::take_pass_counts());
        sample["wgpu_submit"] = render_counts(gpui_wgpu::take_render_counts());
        sample["wgpu_profile_paint"] = profile_counts(PAINT_PROFILE.get());
        sample["wgpu_profile_submit"] = profile_counts(gpui_wgpu::take_profile());
        sample
    };
    (sample, ink_captures, ink_patches, direct)
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct SummaryStats {
    median: f64,
    p95: f64,
}

fn summarize_values(values: &[f64]) -> Option<SummaryStats> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let mid = sorted.len() / 2;
    let median = if sorted.len() % 2 == 1 {
        sorted[mid]
    } else {
        (sorted[mid - 1] + sorted[mid]) * 0.5
    };
    let p95_idx = ((0.95 * sorted.len() as f64).ceil() as usize)
        .saturating_sub(1)
        .min(sorted.len() - 1);
    Some(SummaryStats {
        median,
        p95: sorted[p95_idx],
    })
}

fn summarize_switches(switches: &[Value], direction: Option<&str>) -> Value {
    let matching: Vec<&Value> = switches
        .iter()
        .filter(|s| direction.is_none_or(|d| s["direction"].as_str() == Some(d)))
        .collect();
    let first_frames: Vec<f64> = matching
        .iter()
        .filter_map(|s| s["time_to_first_animated_frame_ms"].as_f64())
        .collect();
    let moving_frames: Vec<f64> = matching
        .iter()
        .filter_map(|s| s["time_to_first_moving_frame_ms"].as_f64())
        .collect();
    let cpu_frames: Vec<f64> = matching
        .iter()
        .flat_map(|s| s["frames"].as_array().into_iter().flatten())
        .filter_map(|f| f["cpu_ms"].as_f64())
        .collect();
    let draw_frames: Vec<f64> = matching
        .iter()
        .flat_map(|s| s["frames"].as_array().into_iter().flatten())
        .filter_map(|f| f["draw_ms"].as_f64())
        .collect();
    let submit_frames: Vec<f64> = matching
        .iter()
        .flat_map(|s| s["frames"].as_array().into_iter().flatten())
        .filter_map(|f| f["submit_ms"].as_f64())
        .collect();
    let ink_captures: Vec<f64> = matching
        .iter()
        .filter_map(|s| s["total_ink_captures"].as_u64().map(|n| n as f64))
        .collect();
    let snapshots: Vec<f64> = matching
        .iter()
        .filter_map(|s| s["snapshots"].as_u64().map(|n| n as f64))
        .collect();
    let per_switch = |key: &str| -> Vec<f64> {
        matching.iter().filter_map(|s| s[key].as_u64().map(|n| n as f64)).collect()
    };
    let stats_json = |vals: &[f64]| {
        summarize_values(vals).map_or(Value::Null, |s| json!({"median": s.median, "p95": s.p95}))
    };
    json!({
        "switches": matching.len(),
        "frame_count": cpu_frames.len(),
        "time_to_first_animated_frame_ms": stats_json(&first_frames),
        "time_to_first_moving_frame_ms": stats_json(&moving_frames),
        "cpu_ms": stats_json(&cpu_frames),
        "draw_ms": stats_json(&draw_frames),
        "submit_ms": stats_json(&submit_frames),
        "ink_captures_per_switch": stats_json(&ink_captures),
        "snapshots_per_switch": stats_json(&snapshots),
        "direct_paints_per_switch": stats_json(&per_switch("direct_paints")),
        "motion_paints_per_switch": stats_json(&per_switch("motion_paints")),
    })
}

pub(crate) fn run_graph_tab_push(handle: WindowHandle<crate::Desktop>, cx: &mut App) {
    let dir = PathBuf::from(
        std::env::var_os("GRAFFITTY_TEST_GRID_DIR").expect("graph tab push evidence directory"),
    );
    let expected_panes: usize = std::env::var("GRAFFITTY_TEST_PANES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(12);
    let expected_edges: usize = std::env::var("GRAFFITTY_TEST_EDGES")
        .expect("GRAFFITTY_TEST_EDGES")
        .parse()
        .expect("numeric GRAFFITTY_TEST_EDGES");
    let rounds: u32 = std::env::var("GRAFFITTY_TEST_ROUNDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(3);
    let receipts = std::env::var_os("GRAFFITTY_TEST_RECEIPT_MARKERS").is_some();
    let tickers: Option<(u64, u64)> = std::env::var("GRAFFITTY_TEST_LIVE_PANES").ok().map(|v| {
        let ids: Vec<u64> = v.split(',').map(|id| id.parse().expect("numeric GRAFFITTY_TEST_LIVE_PANES")).collect();
        let [graph, other] = ids[..] else { panic!("GRAFFITTY_TEST_LIVE_PANES is <graph tab pane>,<other tab pane>") };
        (graph, other)
    });
    let zoom = fit_zoom(
        expected_panes,
        std::env::var("GRAFFITTY_TEST_GRAPH_ZOOM").ok().map(|v| {
            v.parse::<f32>()
                .ok()
                .filter(|zoom| zoom.is_finite() && *zoom > 0.)
                .expect("GRAFFITTY_TEST_GRAPH_ZOOM must be a positive zoom")
        }),
    );

    cx.spawn(async move |cx| {
        let started = Instant::now();
        let mut graph_tab: Option<u64> = None;
        let mut other_tab: Option<u64> = None;
        let mut settled: u32 = 0;
        let mut settled_captured = false;
        let mut round: u32 = 0;
        let mut next_direction = Direction::Push;
        let mut rest_remaining: u32 = 0;
        let mut active: Option<ActiveSwitch> = None;
        let mut switches: Vec<Value> = Vec::new();
        let mut departure_non_empty = false;
        let mut arrival_non_empty = false;
        let mut visual_phase: Option<VisualPhase> = None;
        let mut push_mid_phase: Option<f32> = None;
        let mut pull_mid_phase: Option<f32> = None;
        let mut visual_rest: u32 = 0;
        // Whether the last drawn frame's layers painted a graph, `[outgoing, incoming]`.
        let mut layer_graphs = [false; 2];
        let mut done = false;
        let mut receipt = receipts.then(ReceiptMarkers::default);
        // The world's scenery has streamed in and drawn (`scenery_ready`).
        let mut scenery = false;

        loop {
            cx.background_executor().timer(FRAME_INTERVAL).await;
            assert!(
                started.elapsed().as_secs() < TIMEOUT_SECS,
                "graph tab Push/Pull trial timed out (edges={expected_edges}, round={round}/{rounds}, settled={settled}, scenery ready={scenery})"
            );

            // Step 1: Prepare / settle / trigger next real tab switch before drawing.
            let mut capture_this_frame = false;
            let ready = handle
                .update(cx, |ui, win, cx| -> anyhow::Result<bool> {
                    let visible = ui.visible_tabs();
                    if visible.len() < 2 {
                        return Ok(false);
                    }
                    let gt = match graph_tab {
                        Some(id) => id,
                        None => {
                            let Some(&id) = visible.iter().find(|&&tab| {
                                ui.state
                                    .layout
                                    .tabs
                                    .get(&tab)
                                    .is_some_and(|l| l.windows.len() == expected_panes)
                            }) else {
                                return Ok(false);
                            };
                            *graph_tab.insert(id)
                        }
                    };
                    let ot = match other_tab {
                        Some(id) => id,
                        None => {
                            let Some(&id) = visible.iter().find(|&&tab| tab != gt) else {
                                return Ok(false);
                            };
                            *other_tab.insert(id)
                        }
                    };

                    // Before settling, land cleanly on the graph tab without an effect.
                    if !settled_captured {
                        if ui.tab != Some(gt) {
                            ui.tab_effect = Mode::None;
                            ui.select(Some(gt))?;
                            cx.notify();
                            return Ok(false);
                        }
                        let server_edges = ui
                            .connection
                            .client
                            .graph()
                            .map_or(0, |g| g.edges.len());
                        scenery = scenery || scenery_ready(ui);
                        if !panes_ready(ui, expected_panes)
                            || server_edges != expected_edges
                            || !ui.graph.pending_edits.is_empty()
                            || !scenery
                        {
                            // Each frame below still draws: the scenery streams one batch per paint.
                            return Ok(false);
                        }
                        if pin_resources(ui) {
                            cx.notify();
                        }
                        ui.tab_effect = Mode::PushPull;
                        assert!(
                            ui.effect_allows("tab_switch"),
                            "tab_switch effect must be enabled for Push/Pull benchmark"
                        );
                        if let Some(area) = ui.tab.and_then(|id| ui.state.tabs.get(&id)).map(|t| t.area) {
                            let scale = ui.sheet_projection(win, area).0;
                            let fit = zoom;
                            if (fit - scale).abs() > 0.0001 {
                                let center = point(
                                    win.viewport_size().width / 2.,
                                    win.viewport_size().height / 2.,
                                );
                                ui.zoom_workspace(fit / scale, center, win, cx);
                            }
                            if settled == SETTLE_FRAMES {
                                assert!(
                                    !ui.painted_graph.is_empty(),
                                    "graph must be visibly painted before switching tabs"
                                );
                                let rects = export_pane_rects(ui, win, area);
                                std::fs::write(
                                    dir.join("graph-settled.json"),
                                    serde_json::to_vec(&rects).unwrap(),
                                )
                                .unwrap();
                                cx.global_mut::<WorkspaceTrial>().capture =
                                    Some(dir.join("graph-settled.png"));
                                capture_this_frame = true;
                                settled_captured = true;
                                rest_remaining = 2;
                            }
                        }
                        settled += 1;
                        return Ok(true);
                    }

                    if !ui.subscribed.is_empty()
                        && ui.subscribed.iter().all(|id| ui.frames.contains_key(&id.0))
                        && pin_resources(ui)
                    {
                        cx.notify();
                    }

                    // Opt-in receipt-marker evidence replaces the timed switches.
                    if let Some(receipt) = receipt.as_mut() {
                        let area = ui.tab.and_then(|id| ui.state.tabs.get(&id)).map(|t| t.area);
                        match area.map(|area| receipt.step(ui, win, cx, area, &dir)) {
                            Some(Some(captured)) => capture_this_frame = captured,
                            Some(None) => done = true,
                            None => {}
                        }
                        return Ok(true);
                    }

                    // Measured Push/Pull round-trips (no PNG readback during timed switches).
                    if active.is_none() && round < rounds {
                        if rest_remaining > 0 {
                            rest_remaining -= 1;
                            return Ok(true);
                        }
                        let target = match next_direction {
                            Direction::Push => ot,
                            Direction::Pull => gt,
                        };
                        ui.tab_effect = Mode::PushPull;
                        let requested_at = Instant::now();
                        ui.select(Some(target))?;
                        cx.notify();
                        assert!(ui.departure.is_some(), "real tab switch must start a Push/Pull Departure");
                        active = Some(ActiveSwitch::new(round, next_direction, requested_at));
                        return Ok(true);
                    }

                    // Unmeasured visual-validation mid-transition captures after timed rounds.
                    if active.is_none() && round >= rounds {
                        if visual_rest > 0 {
                            visual_rest -= 1;
                            return Ok(true);
                        }
                        match visual_phase {
                            None => {
                                ui.tab_effect = Mode::PushPull;
                                ui.select(Some(ot))?;
                                cx.notify();
                                visual_phase = Some(VisualPhase::Push);
                            }
                            Some(VisualPhase::Push) => {
                                if let Some(dep) = ui.departure.as_ref() {
                                    let phase = dep.phase();
                                    if should_capture_mid_visual(
                                        push_mid_phase.is_some(),
                                        dep.waiting(),
                                        phase,
                                        layer_graphs[OUTGOING],
                                    ) {
                                        cx.global_mut::<WorkspaceTrial>().capture =
                                            Some(dir.join("push-mid.png"));
                                        capture_this_frame = true;
                                        push_mid_phase = Some(phase);
                                    }
                                } else if ui.retired_tabs.is_empty() {
                                    assert!(
                                        push_mid_phase.is_some(),
                                        "missed Push mid-transition capture in {VISUAL_MID_MIN}..{VISUAL_MID_MAX}"
                                    );
                                    visual_rest = REST_FRAMES;
                                    visual_phase = Some(VisualPhase::Pull);
                                }
                            }
                            Some(VisualPhase::Pull) => {
                                if ui.tab != Some(gt) {
                                    ui.tab_effect = Mode::PushPull;
                                    ui.select(Some(gt))?;
                                    cx.notify();
                                } else if let Some(dep) = ui.departure.as_ref() {
                                    let phase = dep.phase();
                                    if should_capture_mid_visual(
                                        pull_mid_phase.is_some(),
                                        dep.waiting(),
                                        phase,
                                        layer_graphs[INCOMING],
                                    ) {
                                        cx.global_mut::<WorkspaceTrial>().capture =
                                            Some(dir.join("pull-mid.png"));
                                        capture_this_frame = true;
                                        pull_mid_phase = Some(phase);
                                    }
                                } else if ui.retired_tabs.is_empty() {
                                    assert!(
                                        pull_mid_phase.is_some(),
                                        "missed Pull mid-transition capture in {VISUAL_MID_MIN}..{VISUAL_MID_MAX}"
                                    );
                                    done = true;
                                }
                            }
                        }
                    }
                    Ok(true)
                })
                .unwrap()
                .expect("graph tab push step");

            // Step 2: Measure CPU + wall frame draw and submission.
            reset_frame_counters();
            let cpu_start = thread_cpu_ms();
            let start = Instant::now();
            cx.update_window(handle.into(), |_, win, cx| {
                win.refresh();
                win.draw(cx).clear(cx);
            })
            .unwrap();
            let paint = take_transition();
            layer_graphs = [OUTGOING, INCOMING].map(|layer| paint.painted_graphs().any(|g| g.0 == (layer == OUTGOING)));

            if !ready || capture_this_frame {
                continue;
            }

            // Step 3: Record timed switch frame sample and detect transition completion.
            if let Some(sw) = active.as_mut() {
                let (waiting, phase, drawn, ended, stale, wait) = handle
                    .update(cx, |ui, _, _| {
                        let waiting = ui.departure.as_ref().is_some_and(|d| d.waiting());
                        let missing = if waiting { missing_panes(ui) } else { 0 };
                        let wait = (wait_reason(waiting, missing), missing);
                        let phase = ui.departure.as_ref().map_or(1., |d| d.phase());
                        let drawn = drawn_phase(ui.departure.as_deref(), start);
                        let ended = ui.departure.is_none() && ui.retired_tabs.is_empty();
                        (waiting, phase, drawn, ended, stale_panes(&paint), wait)
                    })
                    .unwrap();
                let graph_visible = layer_graphs[sw.graph_layer()];
                let frame_idx = sw.frames.len();
                let (sample, ink_captures, ink_patches, direct) = build_frame_sample(
                    frame_idx,
                    waiting,
                    (phase, drawn),
                    start,
                    cpu_start,
                    paint.snapshots.values().sum(),
                    graph_visible,
                    wait,
                );
                sw.total_ink_captures += ink_captures;
                sw.total_ink_patches += ink_patches;
                let in_flight = !waiting && drawn > 0. && drawn < 1.;
                sw.direct.observe(direct, in_flight);
                let (tickers, graph) = (sw.tickers(tickers), sw.graph_layer());
                sw.live.observe(&paint, stale, in_flight, tickers, graph);
                sw.observe(waiting, drawn, graph_visible);
                sw.frames.push(sample);

                if ended {
                    let finished = active.take().unwrap();
                    if finished.direction == Direction::Push && !finished.live.graph_wires.is_empty() {
                        departure_non_empty = true;
                    }
                    if finished.direction == Direction::Pull {
                        let arrived_visible = handle
                            .update(cx, |ui, _, _| !ui.painted_graph.is_empty())
                            .unwrap();
                        assert!(
                            arrived_visible,
                            "Pull arrival must leave the graph visibly painted"
                        );
                        arrival_non_empty = true;
                        round += 1;
                        next_direction = Direction::Push;
                    } else {
                        next_direction = Direction::Pull;
                    }
                    switches.push(finished.finish());
                    rest_remaining = REST_FRAMES;
                }
            }

            if done && let Some(receipt) = receipt.take() {
                std::fs::write(
                    dir.join("receipts.json"),
                    serde_json::to_vec_pretty(&json!({"shots": receipt.shots})).unwrap(),
                )
                .unwrap();
                cx.update(|cx| cx.quit());
                break;
            }
            if done {
                let renderer = if cfg!(feature = "macos-wgpu") {
                    "wgpu"
                } else {
                    "metal"
                };
                let trace = json!({
                    "renderer": renderer,
                    "panes": expected_panes,
                    "zoom": zoom,
                    "edges": expected_edges,
                    "rounds": rounds,
                    "direct_text": direct_evidence(direct_text(), &switches),
                    "graph_validated": {
                        "server_edges": expected_edges,
                        "settled_non_empty": settled_captured,
                        "departure_non_empty": departure_non_empty,
                        "arrival_non_empty": arrival_non_empty,
                        "push_mid_phase": push_mid_phase,
                        "pull_mid_phase": pull_mid_phase,
                    },
                    "summary": {
                        "all": summarize_switches(&switches, None),
                        "push": summarize_switches(&switches, Some("push")),
                        "pull": summarize_switches(&switches, Some("pull")),
                    },
                    "switches": switches,
                });
                std::fs::write(
                    dir.join("trace.json"),
                    serde_json::to_vec_pretty(&trace).unwrap(),
                )
                .unwrap();
                eprintln!(
                    "graph-tab-push edges={expected_edges} renderer={renderer} summary={}",
                    trace["summary"]["all"]
                );
                cx.update(|cx| cx.quit());
                break;
            }
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::{
        ActiveSwitch, Direction, DirectPaints, INCOMING, LiveEvidence, OUTGOING, SummaryStats, direct_evidence,
        drawn_phase, fit_zoom,
        should_capture_mid_visual, stale_panes, summarize_switches, summarize_values, wait_reason,
    };
    use crate::terminal_bench::TransitionPaint;
    use std::rc::Rc;
    use crate::tab_transition::Departure;
    use serde_json::json;
    use std::time::{Duration, Instant};

    #[test]
    fn a_clock_started_inside_a_draw_is_ready_but_not_yet_moving() {
        let requested = Instant::now();
        let departure = Departure::arrival_only(1, [0., 0., 800., 600.], 1.);
        let mut switch = ActiveSwitch::new(0, Direction::Push, requested);
        // A held frame: neither ready nor moving.
        let held = requested + Duration::from_micros(16_667);
        switch.observe(departure.waiting(), drawn_phase(Some(&*departure), held), true);
        // The arrival frame: its prepare starts the clock just after the
        // frame starts, so that draw is ready yet shows phase 0.
        let arrival = held + Duration::from_micros(16_667);
        departure.prepare(true, arrival + Duration::from_micros(200));
        let drawn = drawn_phase(Some(&*departure), arrival);
        assert!(!departure.waiting(), "ready latency counts the arrival frame");
        assert_eq!(drawn, 0., "that frame still drew phase 0");
        switch.observe(departure.waiting(), drawn, true);
        assert!(switch.first_animated_frame_ms.is_some());
        assert!(switch.first_moving_frame_ms.is_none(), "phase 0 is not motion");
        // The next frame draws past phase 0.
        let next = arrival + Duration::from_micros(16_667);
        let drawn = drawn_phase(Some(&*departure), next);
        assert!(drawn > 0.);
        switch.observe(departure.waiting(), drawn, true);
        assert!(switch.first_moving_frame_ms.is_some());
        assert_eq!((switch.waiting_frames, switch.animated_frames, switch.frames_before_moving), (1, 2, 2));
        let finished = switch.finish();
        assert!(finished["time_to_first_moving_frame_ms"].as_f64() >= finished["time_to_first_animated_frame_ms"].as_f64());
        assert_eq!(finished["frames_before_moving"], 2);
        assert_eq!(drawn_phase(None, next), 1., "an ended transition drew its landing");
    }

    #[test]
    fn wait_reason_names_the_first_unmet_arrival_condition() {
        assert_eq!(wait_reason(false, 3), "", "an animated frame has no reason");
        assert_eq!(wait_reason(true, 3), "frames");
        assert_eq!(wait_reason(true, 0), "clock", "all scenes drawn yet held");
    }

    /// A frame showing `tick N` on its last line.
    fn ticked(n: u64) -> Rc<graffitty_protocol::Frame> {
        let text = format!("tick {n}");
        let line = text.chars().enumerate()
            .map(|(i, c)| graffitty_protocol::Cell(i as u16, 1, c.to_string(), String::new(), String::new(), 0))
            .collect();
        Rc::new(graffitty_protocol::Frame {
            columns: 20, rows: 1, foreground: String::new(), background: String::new(), title: String::new(),
            exited: false, font_size: 12, cursor: vec![0, 0], cursor_color: None, cursor_style: 0,
            input_modes: Vec::new(), kitty_keys: 0, lines: vec![line],
        })
    }

    /// One drawn frame: panes 7 (outgoing) and 8 (incoming) laid out from
    /// `frames`, of which `painted` reached a terminal paint; the outgoing
    /// graph `graph` laid out and, when `wires`, painted.
    fn paint(frames: [&Rc<graffitty_protocol::Frame>; 2], painted: [bool; 2], wires: Option<usize>) -> TransitionPaint {
        let id = |f: &Rc<graffitty_protocol::Frame>| Rc::as_ptr(f) as usize;
        TransitionPaint {
            snapshots: Default::default(),
            panes: vec![(7, id(frames[0]), true, true), (8, id(frames[1]), false, true)],
            painted: frames.iter().zip(painted).filter(|(_, p)| *p).map(|(f, _)| Rc::clone(f)).collect(),
            graphs: vec![(true, 42)],
            painted_graphs: wires.map(|w| (42, w)).into_iter().collect(),
        }
    }

    /// Live layers: snapshots and stale panes are counted on every frame;
    /// ticks, pane paints and graph wires only in flight, and only what
    /// reached paint.
    #[test]
    fn live_evidence_counts_painted_ticks_and_the_graph_layer() {
        let mut live = LiveEvidence::default();
        let tickers = [Some(7), Some(8)];
        let (a, b) = (ticked(1), ticked(101));
        let mut held = paint([&a, &b], [true, true], Some(30));
        held.snapshots.insert("zoomed_layer", 1);
        held.panes[0].3 = false;
        live.observe(&held, stale_panes(&held), false, tickers, OUTGOING);
        assert_eq!((live.snapshots["zoomed_layer"], live.stale_panes, live.flight_frames), (1, 1, 0), "held frames still count snapshots");
        for n in 2..5 {
            let (a, b) = (ticked(n), ticked(100 + n));
            live.observe(&paint([&a, &b], [true, true], Some(30)), 0, true, tickers, OUTGOING);
        }
        // The same tick again adds no new one; a missing graph is counted.
        let (a, b) = (ticked(4), ticked(104));
        live.observe(&paint([&a, &b], [true, true], None), 0, true, tickers, OUTGOING);
        assert_eq!(live.flight_frames, 4);
        assert_eq!(live.painted_panes, [4, 4]);
        assert_eq!(live.ticker_ticks.each_ref().map(|t| t.len()), [3, 3], "each layer showed three ticks");
        assert_eq!(live.json()["ticker_ticks"], json!([[2, 4], [102, 104]]));
        assert_eq!(live.graph_wires.iter().copied().collect::<Vec<_>>(), [30], "a stable graph");
        assert_eq!(live.graph_missing_frames, 1);
        // A Pull holds the graph in the incoming layer: an outgoing graph is not it.
        let mut pull = LiveEvidence::default();
        pull.observe(&paint([&a, &b], [true, true], Some(30)), 0, true, tickers, INCOMING);
        assert_eq!(pull.graph_missing_frames, 1);
    }

    /// A layer laid out but never painted (skipped, faded out or replaced
    /// by a texture) shows no pane, tick or graph.
    #[test]
    fn only_what_reaches_paint_counts() {
        let mut live = LiveEvidence::default();
        for n in 1..4 {
            let (a, b) = (ticked(n), ticked(100 + n));
            live.observe(&paint([&a, &b], [false, true], None), 0, true, [Some(7), Some(8)], OUTGOING);
        }
        assert_eq!(live.painted_panes, [0, 3]);
        assert_eq!(live.ticker_ticks.each_ref().map(|t| t.len()), [0, 3]);
        assert_eq!(live.graph_missing_frames, 3);
        assert!(live.graph_wires.is_empty());
    }

    /// While Push/Pull waits, the arriving layer is laid out at opacity 0
    /// from previews and paints nothing: no stale pane. The outgoing layer
    /// still paints, so a stale frame there counts, waiting or not.
    #[test]
    fn stale_counts_only_painted_panes() {
        let (a, b) = (ticked(1), ticked(101));
        let mut waiting = paint([&a, &b], [true, false], None);
        waiting.panes[1].3 = false;
        assert_eq!(stale_panes(&waiting), 0, "an invisible arriving preview");
        waiting.panes[0].3 = false;
        assert_eq!(stale_panes(&waiting), 1, "a stale outgoing pane that painted");
        waiting.painted.push(Rc::clone(&b));
        assert_eq!(stale_panes(&waiting), 2, "a stale arriving pane once it paints");
    }

    #[test]
    fn latest_tick_reads_the_highest_tick_shown() {
        assert_eq!(crate::terminal_bench::latest_tick(&ticked(17)), Some(17));
        let mut two = (*ticked(3)).clone();
        two.lines.push(ticked(4).lines[0].clone());
        assert_eq!(crate::terminal_bench::latest_tick(&two), Some(4));
        let mut none = (*ticked(1)).clone();
        none.lines.clear();
        assert_eq!(crate::terminal_bench::latest_tick(&none), None);
    }

    #[test]
    fn mid_visual_capture_waits_for_mid_phase_and_visible_graph() {
        assert!(!should_capture_mid_visual(false, true, 0.50, true));
        assert!(!should_capture_mid_visual(false, false, 0.0, true));
        assert!(!should_capture_mid_visual(false, false, 0.05, true));
        assert!(!should_capture_mid_visual(false, false, 0.44, true));
        assert!(!should_capture_mid_visual(false, false, 0.50, false));
        assert!(!should_capture_mid_visual(false, false, 0.75, true));
        assert!(!should_capture_mid_visual(true, false, 0.50, true));
        assert!(should_capture_mid_visual(false, false, 0.45, true));
        assert!(should_capture_mid_visual(false, false, 0.50, true));
    }

    #[test]
    fn summarize_values_computes_deterministic_median_and_p95() {
        assert_eq!(summarize_values(&[]), None);
        assert_eq!(
            summarize_values(&[4.0]),
            Some(SummaryStats { median: 4.0, p95: 4.0 })
        );
        // 20 unsorted values 1.0..=20.0: median = 10.5, p95 index = ceil(19) - 1 = 18 => 19.0.
        let mut vals: Vec<f64> = (1..=20).map(f64::from).collect();
        vals.reverse();
        assert_eq!(
            summarize_values(&vals),
            Some(SummaryStats { median: 10.5, p95: 19.0 })
        );
    }

    #[test]
    fn summarize_switches_splits_push_pull_and_all() {
        let switches = vec![
            json!({
                "direction": "push",
                "time_to_first_animated_frame_ms": 12.0,
                "time_to_first_moving_frame_ms": 30.0,
                "total_ink_captures": 1,
                "snapshots": 0,
                "frames": [{"cpu_ms": 2.0, "draw_ms": 3.0, "submit_ms": 1.0}],
            }),
            json!({
                "direction": "pull",
                "time_to_first_animated_frame_ms": 24.0,
                "time_to_first_moving_frame_ms": null,
                "total_ink_captures": 3,
                "snapshots": 2,
                "frames": [
                    {"cpu_ms": 6.0, "draw_ms": 8.0, "submit_ms": 2.0},
                    {"cpu_ms": 10.0, "draw_ms": 12.0, "submit_ms": 4.0},
                ],
            }),
        ];
        let all = summarize_switches(&switches, None);
        assert_eq!(all["switches"], 2);
        assert_eq!(all["frame_count"], 3);
        assert_eq!(all["time_to_first_animated_frame_ms"]["median"], 18.0);
        assert_eq!(all["time_to_first_moving_frame_ms"]["median"], 30.0, "a switch that never moved is not timed");
        assert_eq!(all["cpu_ms"]["median"], 6.0);
        assert_eq!(all["cpu_ms"]["p95"], 10.0);
        assert_eq!(all["snapshots_per_switch"]["median"], 1.0);

        let pull = summarize_switches(&switches, Some("pull"));
        assert_eq!(pull["switches"], 1);
        assert_eq!(pull["time_to_first_animated_frame_ms"]["median"], 24.0);
    }

    #[test]
    fn the_grid_fit_is_the_default_zoom_and_a_requested_zoom_replaces_it() {
        // 1.8 / 5 rounds to 0.35999998 in f32: compare the grid fit within 1e-6.
        let near = |zoom: f32, expected: f32| (zoom - expected).abs() < 1e-6;
        assert!(near(fit_zoom(16, None), 0.45), "{}", fit_zoom(16, None));
        assert!(near(fit_zoom(17, None), 0.36), "{}", fit_zoom(17, None));
        // A requested zoom is used as given.
        assert_eq!(fit_zoom(17, Some(0.45)), 0.45);
        assert_eq!(fit_zoom(16, Some(0.36)), 0.36);
        for invalid in [0., -1., f32::NAN, f32::INFINITY] {
            assert_eq!(fit_zoom(12, Some(invalid)), fit_zoom(12, None));
        }
    }

    #[test]
    fn direct_paints_count_motion_only_in_flight_frames() {
        let mut direct = DirectPaints::default();
        direct.observe((3, 2), true);
        direct.observe((3, 1), false);
        direct.observe((3, 0), true);
        assert_eq!(direct, DirectPaints { paints: 9, motion: 3, flight_motion_frames: 1 });
    }

    /// The trace proves the requested path ran, or names the switch that did not.
    #[test]
    fn direct_evidence_checks_each_mode() {
        use crate::terminal_bench::DirectText;
        let switch = |direct: u32, motion: u32, flight: u32, captures: u32| json!({
            "direct_paints": direct, "motion_paints": motion,
            "flight_motion_frames": flight, "total_ink_captures": captures,
        });
        let ok = |mode, switches: &[serde_json::Value]| direct_evidence(mode, switches)["ok"] == true;
        assert!(ok(DirectText::Off, &[switch(0, 0, 0, 4)]));
        assert!(!ok(DirectText::Off, &[switch(5, 0, 0, 0)]));
        assert!(ok(DirectText::Motion, &[switch(40, 12, 3, 0), switch(40, 9, 2, 0)]));
        assert!(!ok(DirectText::Motion, &[switch(40, 12, 3, 0), switch(40, 0, 0, 0)]), "a switch without motion density");
        assert!(!ok(DirectText::Motion, &[switch(40, 12, 3, 1)]), "retained ink");
        assert!(ok(DirectText::Static, &[switch(40, 0, 0, 0)]));
        assert!(!ok(DirectText::Static, &[switch(40, 1, 1, 0)]));
        assert!(!ok(DirectText::Static, &[switch(0, 0, 0, 0)]), "no direct paint");
        assert!(!ok(DirectText::Static, &[]), "no switches");
        let failed = direct_evidence(DirectText::Motion, &[switch(40, 12, 3, 0), switch(0, 0, 0, 2)]);
        assert_eq!(failed["mode"], "motion");
        assert_eq!(failed["failures"].as_array().unwrap().len(), 3);
        assert!(failed["failures"][0].as_str().unwrap().starts_with("switch 1:"));
    }
}
