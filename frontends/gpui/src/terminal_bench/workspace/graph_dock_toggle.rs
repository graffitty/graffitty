//! Cmd+B over a large agent graph (opt-in benchmark): what each frame costs
//! and rebuilds while the docks hide and show.
//!
//! Phases, on the graph tab of `graph_tab_push_bench.py`'s fixture (tiled):
//! a quiet baseline in Main View with nothing toggled, then per round
//! `main-hide`, `main-show` (Main View: the tiles slide with the docks) and
//! `overview-hide`, `overview-show` (zoomed out: the docks slide over a fixed
//! workspace). Each row is one drawn frame:
//! - `cpu_ms` / `draw_ms`: the draw's thread CPU and wall time; `step_cpu_ms`
//!   the input step before it (Cmd+B itself).
//! - `graph`: what the graph rebuilt in that frame (`diagram::BenchCount`):
//!   wired diagrams, automatic routes, marker route sets and plans, ribbon
//!   tessellations, GPU wire strokes and CPU-painted wires.
//! - `wgpu_*` (macOS wgpu renderer): render and pass counts.
//! - `ports`: the worst distance (points) between a shown socket and where
//!   its pane as drawn puts it, and between a wire's ends and its sockets.
//!
//! The last round's `main-hide` and `overview-hide` each capture one
//! mid-slide PNG (`captured` rows; their timing includes the readback).
//!
//! Driven by `tests/gpui/graph_dock_toggle_bench.py`:
//! - `GRAFFITTY_TEST_GRAPH_DOCK_TOGGLE=1`, `GRAFFITTY_TEST_GRID_DIR=<evidence>`
//! - `GRAFFITTY_TEST_PANES`, `GRAFFITTY_TEST_EDGES`: the graph tab's fixture
//! - `GRAFFITTY_TEST_ROUNDS=<toggle rounds, default 2>`
use super::dock_toggle::busy;
use super::graph_tab_push::{panes_ready, reset_frame_counters};
use super::{WorkspaceTrial, pin_resources, thread_cpu_ms};
#[cfg(feature = "macos-wgpu")]
use super::{PAINT_COUNTS, PAINT_PASSES, pass_counts, render_counts};
use super::super::{PAINT_END, STAGES};
use crate::graph::diagram::{BenchCount, take_bench_counts};
use graffitty_client_core::graph_flow::Waiting;
use crate::tab_transition::Mode;
use gpui::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Frames at rest before each phase, once nothing moves.
const SETTLE_FRAMES: u32 = 30;
/// The quiet baseline's frames.
const QUIET_FRAMES: u32 = 90;
/// Frames kept after a toggle once nothing moves or waits for the server.
const TAIL_FRAMES: u32 = 8;
/// A toggle still moving after this many frames fails the run.
const PHASE_LIMIT: u32 = 240;
/// Zoom factor from Main View to the overview.
const OVERVIEW_ZOOM: f32 = 0.6;
/// The mid-slide capture waits for this many slid frames.
const CAPTURE_FRAME: u32 = 6;
/// Frame pacing (120 Hz nominal), as `graph_tab_push`.
const FRAME_INTERVAL: Duration = Duration::from_millis(8);
/// The fixture must be on screen by then.
const WAIT_LIMIT: Duration = Duration::from_secs(60);
/// The whole run stops by then, before the driver's cap.
const RUN_LIMIT: Duration = Duration::from_secs(270);
/// `diagram::BenchCount` order.
const GRAPH_COUNTS: [&str; 7] =
    ["wired_diagrams", "routes", "marker_routes", "marker_plans", "ribbon_meshes", "gpu_strokes", "cpu_wires"];

struct Phase {
    name: &'static str,
    /// Zoomed out, off Main View.
    overview: bool,
    /// The docks are hidden as it starts.
    hidden: bool,
    /// Cmd+B on its first frame; the quiet baseline has none.
    toggle: bool,
}

const QUIET: Phase = Phase { name: "quiet", overview: false, hidden: false, toggle: false };
const ROUND: [Phase; 4] = [
    Phase { name: "main-hide", overview: false, hidden: false, toggle: true },
    Phase { name: "main-show", overview: false, hidden: true, toggle: true },
    Phase { name: "overview-hide", overview: true, hidden: false, toggle: true },
    Phase { name: "overview-show", overview: true, hidden: true, toggle: true },
];

fn phase_at(index: usize) -> &'static Phase {
    if index == 0 { &QUIET } else { &ROUND[(index - 1) % ROUND.len()] }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Stage {
    Wait,
    /// Phase, frames settled.
    Settle(usize, u32),
    /// Phase, frame, frames at rest since the toggle.
    Run(usize, u32, u32),
    Done,
}

fn counts_json(counts: [u64; 7]) -> Value {
    Value::Object(GRAPH_COUNTS.iter().zip(counts).map(|(name, n)| (name.to_string(), n.into())).collect())
}

/// Worst socket-to-pane and wire-to-socket distances this frame, in points.
fn port_alignment(ui: &crate::Desktop, tab: u64, area: [f32; 4], projection: (f32, f32, f32)) -> Value {
    let (sockets, wire_gap, wires) = ui.port_probe(tab, area, projection);
    let (scale, ox, oy) = projection;
    // Each node side: the socket x error, then the shown rows' centre.
    let mut sides: BTreeMap<(String, bool), (f32, f32, usize, f32)> = BTreeMap::new();
    for (node, output, [x, y]) in &sockets {
        let Some(&laid) = ui.pane_rects.get(node) else { continue };
        let [rx, ry, rw, rh] = ui.displayed_pane_rect(node, laid, area);
        let edge = if *output { rx + rw + 6. } else { rx - 6. };
        let expected = [ox + (edge - area[0]) * scale, oy + (ry + rh / 2. - area[1]) * scale];
        let side = sides.entry((node.clone(), *output)).or_insert((0., 0., 0, expected[1]));
        side.0 = side.0.max((x - expected[0]).abs());
        side.1 += y;
        side.2 += 1;
    }
    let (mut socket_x, mut socket_y) = (0f32, 0f32);
    for (x_error, y_sum, n, mid) in sides.values() {
        socket_x = socket_x.max(*x_error);
        socket_y = socket_y.max((y_sum / *n as f32 - mid).abs());
    }
    json!({ "socket_x": socket_x, "socket_y": socket_y, "wire_gap": wire_gap,
            "sockets": sockets.len(), "sides": sides.len(), "wires": wires })
}

fn state(ui: &crate::Desktop, win: &Window) -> Value {
    let area = ui.tab.and_then(|tab| ui.tab_area(tab));
    json!({
        "hidden": ui.docks.hidden,
        "frames_main": ui.frames_main(),
        "sliding": ui.docks.slide.is_some(),
        "tile_slide": area.is_some_and(|area| ui.tile_slide(area).is_some()),
        "busy": busy(ui),
        "fit_motion": ui.fit_motion.is_some(),
        "layout_pending": ui.main_size.layout.is_some(),
        "scale": area.map(|area| ui.sheet_projection(win, area).0),
        "graph_painted": !ui.painted_graph.is_empty(),
    })
}

fn save(dir: &Path, header: &Value, frames: &[Value], error: Option<&str>) {
    let mut record = header.clone();
    record["frames"] = frames.into();
    record["error"] = error.into();
    std::fs::write(dir.join("graph-dock-toggle.json"), serde_json::to_vec_pretty(&record).unwrap()).unwrap();
}

pub(crate) fn run_graph_dock_toggle(handle: WindowHandle<crate::Desktop>, cx: &mut App) {
    let dir = PathBuf::from(std::env::var_os("GRAFFITTY_TEST_GRID_DIR").expect("evidence directory"));
    let env = |name: &str| std::env::var(name).ok().and_then(|v| v.parse::<usize>().ok());
    let panes = env("GRAFFITTY_TEST_PANES").unwrap_or(12);
    let edges = env("GRAFFITTY_TEST_EDGES").expect("GRAFFITTY_TEST_EDGES");
    let rounds = env("GRAFFITTY_TEST_ROUNDS").unwrap_or(2);
    let settling = env("GRAFFITTY_TEST_SETTLING") == Some(1);
    let active_marker = env("GRAFFITTY_TEST_ACTIVE_MARKER") == Some(1);
    let last_phase = if settling { 1 } else { rounds * ROUND.len() };
    let renderer = if cfg!(feature = "macos-wgpu") { "wgpu" } else { "metal" };
    let mut header = json!({ "active_marker": active_marker, "renderer": renderer, "panes": panes, "edges": edges, "rounds": rounds,
                         "overview_zoom": OVERVIEW_ZOOM, "graph_counts": GRAPH_COUNTS });
    cx.spawn(async move |cx| {
        let started = Instant::now();
        let mut stage = Stage::Wait;
        let mut marker: Option<Waiting> = None;
        let mut warmup_plans = 0u64;
        let mut graph_tab: Option<u64> = None;
        let mut frames: Vec<Value> = Vec::new();
        let mut error: Option<String> = None;
        let mut initial = None;
        let mut at_toggle = None;
        let mut toggled: Option<Instant> = None;
        // Slid frames this phase, and whether its capture is taken.
        let (mut slid, mut captured) = (0u32, false);
        loop {
            cx.background_executor().timer(FRAME_INTERVAL).await;
            if stage == Stage::Wait && started.elapsed() >= WAIT_LIMIT {
                error = Some(format!("the {panes}-pane, {edges}-edge graph tab never showed"));
            } else if started.elapsed() >= RUN_LIMIT {
                error = Some(format!("out of time at {stage:?}"));
            }
            if error.is_some() {
                stage = Stage::Done;
            }
            if stage == Stage::Done {
                save(&dir, &header, &frames, error.as_deref());
                if let Some(error) = &error {
                    eprintln!("graph-dock-toggle: {error}");
                }
                cx.update(|cx| cx.quit());
                break;
            }
            // Step 1: this frame's input, before its draw.
            let step_cpu = thread_cpu_ms();
            let mut capture = false;
            let current = stage;
            stage = handle
                .update(cx, |ui, win, cx| {
                    if pin_resources(ui) {
                        cx.notify();
                    }
                    match current {
                        Stage::Wait => {
                            let tab = match graph_tab {
                                Some(tab) => tab,
                                None => {
                                    let Some(&tab) = ui.visible_tabs().iter().find(|&&tab| {
                                        ui.state.layout.tabs.get(&tab).is_some_and(|l| l.windows.len() == panes)
                                    }) else { return current };
                                    *graph_tab.insert(tab)
                                }
                            };
                            if ui.tab != Some(tab) {
                                ui.tab_effect = Mode::None;
                                if let Err(problem) = ui.select(Some(tab)) {
                                    error = Some(format!("select the graph tab: {problem}"));
                                }
                                cx.notify();
                                return current;
                            }
                            let server_edges = ui.connection.client.graph().map_or(0, |g| g.edges.len());
                            if !panes_ready(ui, panes) || server_edges != edges || !ui.graph.pending_edits.is_empty() {
                                return current;
                            }
                            let size = win.viewport_size();
                            if ui.docks.shown_insets(f32::from(size.width), f32::from(size.height) - ui.chrome_height()) == [0.; 4] {
                                ui.show_sessions(cx);
                            }
                            if ui.docks.hidden {
                                ui.toggle_docks(cx);
                            }
                            if active_marker {
                                // A local received group exercises marker placement without a delivery.
                                marker = ui.connection.client.graph().and_then(|g| {
                                    g.edges.iter().find_map(|edge| Some(Waiting {
                                        edge: edge.key(),
                                        edge_revision: edge.revision?,
                                        received: true,
                                        failed: false,
                                        ids: ["bench-marker".to_owned()].into(),
                                    }))
                                });
                                if let Some(receipt) = &marker {
                                    ui.graph.live.bench_receipt = marker.clone();
                                    ui.graph.live.flow.waiting.push(receipt.clone());
                                } else {
                                    error = Some("no revisioned edge for the marker".into());
                                }
                            }
                            Stage::Settle(0, 0)
                        }
                        Stage::Settle(index, n) => {
                            let phase = phase_at(index);
                            if n == 0 {
                                if phase.overview && ui.frames_main() {
                                    let size = win.viewport_size();
                                    ui.zoom_workspace(OVERVIEW_ZOOM, point(size.width / 2., size.height / 2.), win, cx);
                                } else if !phase.overview && !ui.frames_main()
                                    && let Err(problem) = ui.perform(graffitty_client_config::bindings::Action::FitToMainView, cx)
                                {
                                    error = Some(format!("{}: Fit to Main View: {problem}", phase.name));
                                }
                                cx.notify();
                            }
                            if n >= SETTLE_FRAMES + PHASE_LIMIT {
                                error = Some(format!("{}: still settling after {n} frames", phase.name));
                            }
                            if n < SETTLE_FRAMES || busy(ui) || ui.fit_motion.is_some() {
                                return Stage::Settle(index, n + 1);
                            }
                            if ui.docks.hidden != phase.hidden || ui.frames_main() == phase.overview {
                                error = Some(format!("{}: starts with hidden = {}, frames_main = {}",
                                                     phase.name, ui.docks.hidden, ui.frames_main()));
                            }
                            if settling && index == 1 {
                                // Start real contacts on the server's free layout.
                                // Toggle as soon as at least one pane has moved.
                                if initial.is_none() {
                                    initial = Some(ui.pane_rects.clone());
                                    if let Err(problem) = ui.toggle_pane_physics() {
                                        error = Some(format!("enable pane physics: {problem}"));
                                    }
                                    cx.notify();
                                    return Stage::Settle(index, n + 1);
                                }
                                if initial.as_ref() == Some(&ui.pane_rects) || ui.settle.steps == 0 {
                                    return Stage::Settle(index, n + 1);
                                }
                            }
                            (slid, captured, toggled) = (0, false, None);
                            Stage::Run(index, 0, 0)
                        }
                        Stage::Run(index, frame, _) => {
                            let phase = phase_at(index);
                            if frame == 0 && phase.toggle {
                                if settling {
                                    at_toggle = Some((ui.pane_rects.clone(), ui.settle.steps));
                                }
                                ui.toggle_docks(cx);
                                toggled = Some(Instant::now());
                            }
                            // The last round's hides show one frame mid-slide.
                            let moving = ui.docks.slide.is_some();
                            slid += u32::from(moving);
                            if index + ROUND.len() > last_phase && phase.toggle && !phase.hidden
                                && !captured && moving && slid >= CAPTURE_FRAME
                            {
                                captured = true;
                                capture = true;
                                cx.global_mut::<WorkspaceTrial>().capture = Some(dir.join(format!("{}-mid.png", phase.name)));
                            }
                            current
                        }
                        Stage::Done => current,
                    }
                })
                .unwrap_or(Stage::Done);
            let step_cpu_ms = thread_cpu_ms() - step_cpu;

            // Step 2: the draw.
            reset_frame_counters();
            let between = take_bench_counts();
            let cpu_start = thread_cpu_ms();
            let start = Instant::now();
            cx.update_window(handle.into(), |_, win, cx| {
                win.refresh();
                win.draw(cx).clear(cx);
            })
            .unwrap();
            let draw_ms = start.elapsed().as_secs_f64() * 1000.;
            let cpu_ms = thread_cpu_ms() - cpu_start;
            let graph = take_bench_counts();
            // The receipt is seeded before the Wait → Settle draw. Later
            // draws can reuse its plan throughout the entire warmup.
            let seeded = current == Stage::Wait && stage == Stage::Settle(0, 0);
            if active_marker && (seeded || matches!(current, Stage::Settle(0, _))) {
                let plans = graph[BenchCount::MarkerPlan as usize];
                if seeded {
                    header["seed_marker_plans"] = plans.into();
                } else {
                    warmup_plans += between[BenchCount::MarkerPlan as usize];
                }
                warmup_plans += plans;
                header["warmup_marker_plans"] = warmup_plans.into();
            }
            // Check the last moving layout as well as the measured frames.
            if let (Some(group), Stage::Settle(index, _), Stage::Run(..)) = (&marker, current, stage)
                && phase_at(index).toggle
            {
                let painted = handle.update(cx, |ui, _, _| {
                    ui.painted_indicator_windows().1.iter().any(|(edge, received, _)| {
                        *received && edge == &group.edge
                    })
                }).unwrap_or(false);
                if !painted {
                    error = Some("missing painted receipt before the toggle".into());
                }
            }
            // Rows are the frames the Run arm stepped (Cmd+B on frame 0); a
            // frame that settled into Run, or ended the run, is not one.
            let (Stage::Run(index, frame, rest), Stage::Run(..)) = (current, stage) else { continue };

            // Step 3: the row for the frame just drawn.
            let row = handle.update(cx, |ui, win, _| {
                let paint_ms = PAINT_END.get().map(|end| end.duration_since(start).as_secs_f64() * 1000.);
                let stages = STAGES.with_borrow(|stages| {
                    stages.iter().map(|(name, at)| (*name, at.duration_since(start).as_secs_f64() * 1000.)).collect::<BTreeMap<_, _>>()
                });
                let area = ui.tab.and_then(|tab| ui.tab_area(tab));
                let ports = ui.tab.zip(area).map(|(tab, area)| port_alignment(ui, tab, area, ui.sheet_projection(win, area)));
                // The probe's own diagram is not this frame's.
                take_bench_counts();
                let mut row = state(ui, win);
                if let Some(group) = &marker {
                    let painted = ui.painted_indicator_windows().1.iter().any(|(edge, received, _)| {
                        *received && edge == &group.edge
                    });
                    row["marker_present"] = (painted && ui.graph.live.flow.waiting.iter().any(|w| {
                        w.received && w.edge == group.edge && w.edge_revision == group.edge_revision
                    })).into();
                }
                if let Some((rects, steps)) = &at_toggle {
                    row["steps_before"] = (*steps).into();
                    row["steps_after"] = ui.settle.steps.saturating_sub(*steps).into();
                    row["moved_before"] = (initial.as_ref() != Some(rects)).into();
                    row["moved_after"] = (rects != &ui.pane_rects).into();
                    row["free_physics"] = ui.tab.and_then(|tab| ui.state.layout.tabs.get(&tab))
                        .is_some_and(|layout| !layout.enabled && layout.physics).into();
                }
                row["phase"] = phase_at(index).name.into();
                row["round"] = index.saturating_sub(1).div_euclid(ROUND.len()).into();
                row["frame"] = frame.into();
                row["ms"] = toggled.map(|at| at.elapsed().as_secs_f64() * 1000.).into();
                row["captured"] = capture.into();
                row["step_cpu_ms"] = step_cpu_ms.into();
                row["cpu_ms"] = cpu_ms.into();
                row["draw_ms"] = draw_ms.into();
                row["paint_ms"] = paint_ms.into();
                row["stages"] = json!(stages);
                row["graph"] = counts_json(graph);
                row["ports"] = ports.into();
                #[cfg(feature = "macos-wgpu")]
                {
                    row["wgpu_paint"] = render_counts(PAINT_COUNTS.get());
                    row["wgpu_passes_paint"] = pass_counts(PAINT_PASSES.get());
                    row["wgpu_passes_submit"] = pass_counts(gpui_wgpu::take_pass_counts());
                    row["wgpu_submit"] = render_counts(gpui_wgpu::take_render_counts());
                }
                (row, busy(ui) || ui.fit_motion.is_some())
            });
            let Ok((row, moving)) = row else {
                stage = Stage::Done;
                continue;
            };
            frames.push(row);
            let phase = phase_at(index);
            let rest = if moving { 0 } else { rest + 1 };
            let ended = if phase.toggle { frame > 0 && rest >= TAIL_FRAMES } else { frame + 1 >= QUIET_FRAMES };
            stage = if ended {
                save(&dir, &header, &frames, None);
                if index >= last_phase { Stage::Done } else { Stage::Settle(index + 1, 0) }
            } else if frame + 1 >= PHASE_LIMIT {
                error = Some(format!("{} still moving after {PHASE_LIMIT} frames", phase.name));
                Stage::Done
            } else {
                Stage::Run(index, frame + 1, rest)
            };
        }
    })
    .detach();
}
