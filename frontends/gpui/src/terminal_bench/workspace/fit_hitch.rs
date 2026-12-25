//! Fit hitch probe (opt-in): Fit to Main View from zoomed out, with and
//! without a Cmd+B pressed with it, its frames on time or one of them late.
//!
//! Each case starts zoomed out (0.6, docks shown) with nothing moving. On
//! frame 1 it presses Cmd+B (`toggle-*` cases), then Fit to Main View. Late
//! frames wait `hitches` ms before drawing the fit's 3rd and 6th moving
//! frames (`HITCH_AT`); the others draw as soon as the last one is read back.
//!
//! Every row is read after its frame drew, so it holds what that frame
//! showed: the fit's sampled time and weight, the pane, the status strips
//! and the header zoom. `tests/gpui/fit_hitch_probe.py` judges
//! `fit-hitch.json` and the `{case}-{frame}.png` images. Runs only with
//! `GRAFFITTY_TEST_FIT_HITCH`.
use super::dock_toggle::{busy, ready, state};
use super::{WorkspaceTrial, pin_resources};
use gpui::*;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Frames before each case, so the previous one's motion has stopped.
const SETTLE_FRAMES: u32 = 45;
/// Frames kept once nothing moves or waits for the server.
const TAIL_FRAMES: u32 = 12;
/// A case still moving after this many frames fails the run.
const CASE_LIMIT: u32 = 240;
/// Settling (back to Main View, docks shown, then zoomed out) takes no longer.
const SETTLE_LIMIT: u32 = 600;
const OVERVIEW_ZOOM: f32 = 0.6;
/// The wait before a frame on time.
const FRAME: Duration = Duration::from_millis(16);
/// The fit's moving frames (1-based) a late frame comes before, in order.
const HITCH_AT: [u32; 2] = [3, 6];

struct Case {
    name: &'static str,
    /// Cmd+B on frame 1, with the fit.
    toggle: bool,
    /// How late each late frame is, in ms, at `HITCH_AT`.
    hitches: &'static [u64],
}

const CASES: [Case; 8] = [
    Case { name: "fit", toggle: false, hitches: &[] },
    Case { name: "fit-hitch-80", toggle: false, hitches: &[80] },
    Case { name: "fit-hitch-120", toggle: false, hitches: &[120] },
    Case { name: "fit-hitch-80-120", toggle: false, hitches: &[80, 120] },
    Case { name: "toggle-fit", toggle: true, hitches: &[] },
    Case { name: "toggle-fit-hitch-80", toggle: true, hitches: &[80] },
    Case { name: "toggle-fit-hitch-120", toggle: true, hitches: &[120] },
    Case { name: "toggle-fit-hitch-80-120", toggle: true, hitches: &[80, 120] },
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Stage {
    Wait,
    /// Back to Main View with the docks shown before case `.0`.
    Settle(usize, u32),
    /// Zoomed out, waiting for the zoom to rest; then frame 0 is recorded.
    Zoom(usize, u32),
    /// Case `.0` runs.
    Run(usize),
    Done,
}

/// The run stops as stalled when its stage stays the same this long.
const STALL_LIMIT: Duration = Duration::from_secs(25);
/// The whole run stops by then, before `fit_hitch_probe.py`'s cap.
const RUN_LIMIT: Duration = Duration::from_secs(225);

/// The state behind the frame that just drew: `dock_toggle::state`, and
/// what the fit, the status strips and the header showed.
fn row(ui: &mut crate::Desktop, win: &Window, epoch: Instant) -> Value {
    let ms = |at: Instant| at.saturating_duration_since(epoch).as_secs_f64() * 1000.;
    // Every frame the fit ticked since the last row, this one's last: a
    // render the bench did not draw advances the clock too.
    let ticks: Vec<f64> = ui.fit_motion.as_mut().map_or_else(Vec::new, |fit| fit.take_ticks().into_iter().map(ms).collect());
    let mut entry = state(ui, win, None);
    let area = ui.tab.and_then(|tab| ui.tab_area(tab));
    entry["fit"] = ui.fit_motion.as_ref().map_or(Value::Null, |fit| {
        json!({
            "weight": fit.weight(),
            "seconds": fit.sampled_seconds(),
            "held": fit.is_held(),
            // A reflowing fit fades the held frame out over the live workspace.
            "fading": fit.fading().is_some() && graffitty_scene_core::fit_reflow::image_opacity(fit.weight()) > 0.,
            "began_ms": ms(fit.began()),
            "ticks_ms": ticks,
        })
    });
    // The title's zoom as drawn, and as the fit shows it after the frame.
    entry["header_zoom"] = ui.painted_navigation_zoom.into();
    entry["deliberate_zoom"] = area.map(|area| ui.deliberate_scale(win, area)).into();
    let strips: Vec<Value> = ui
        .painted_strips
        .iter()
        .map(|(key, _, rect, alpha)| json!({ "key": key, "rect": rect, "alpha": alpha }))
        .collect();
    entry["strips"] = strips.into();
    entry["strip_fade"] = ui.painted_strip_fade.into();
    entry["graph_nodes"] = ui.connection.client.graph().map_or(0, |g| g.nodes.len()).into();
    entry
}

/// Writes `fit-hitch.json` with every frame so far; `error` says why the
/// probe stopped early.
fn save(dir: &std::path::Path, frames: &[Value], error: Option<&str>) {
    let renderer = if cfg!(feature = "macos-wgpu") { "wgpu" } else { "metal" };
    let cases: Vec<Value> = CASES
        .iter()
        .map(|case| json!({ "name": case.name, "toggle": case.toggle, "hitches": case.hitches }))
        .collect();
    let record = json!({
        "renderer": renderer, "cases": cases, "hitch_at": HITCH_AT, "frame_ms": FRAME.as_secs_f64() * 1000.,
        "seconds": graffitty_scene_core::inspection::SECONDS, "frames": frames, "error": error,
    });
    std::fs::write(dir.join("fit-hitch.json"), serde_json::to_vec_pretty(&record).unwrap()).unwrap();
}

pub(crate) fn run_fit_hitch(handle: WindowHandle<crate::Desktop>, cx: &mut App) {
    let dir = PathBuf::from(std::env::var_os("GRAFFITTY_TEST_GRID_DIR").expect("evidence directory"));
    cx.spawn(async move |cx| {
        let started = Instant::now();
        let mut stage = Stage::Wait;
        let mut progressed = Instant::now();
        let mut last_stage = stage;
        let mut frames: Vec<Value> = Vec::new();
        let mut error: Option<String> = None;
        // The running case: its frame, the fit's moving frames drawn, quiet
        // frames at the end, the next late frame, and whether a fit showed.
        let (mut frame, mut moving, mut quiet, mut hitch, mut saw_fit) = (0u32, 0u32, 0u32, 0usize, false);
        // The case's frame 1 draw, which `ms` and `fit.began_ms` count from.
        let mut epoch = Instant::now();
        let mut wait = FRAME;
        // How late the next frame is, for its row.
        let mut late: Option<u64> = None;
        loop {
            cx.background_executor().timer(wait).await;
            wait = FRAME;
            if stage != last_stage {
                last_stage = stage;
                progressed = Instant::now();
            }
            if progressed.elapsed() >= STALL_LIMIT {
                error = Some(format!("stalled at {stage:?}: no progress for {} s", STALL_LIMIT.as_secs()));
            } else if started.elapsed() >= RUN_LIMIT {
                error = Some(format!("out of time at {stage:?}: {} s in all", RUN_LIMIT.as_secs()));
            }
            let current = stage;
            // Whether this iteration's frame is recorded, under which name.
            let mut capture: Option<(usize, u32)> = None;
            stage = handle
                .update(cx, |ui, win, cx| {
                    if error.is_some() {
                        return Stage::Done;
                    }
                    if !ready(ui) {
                        return current;
                    }
                    if pin_resources(ui) {
                        cx.notify();
                    }
                    match current {
                        Stage::Wait => Stage::Settle(0, 0),
                        Stage::Settle(index, n) => {
                            if n >= SETTLE_LIMIT {
                                error = Some(format!("{}: could not return to Main View with the docks shown", CASES[index].name));
                                return Stage::Done;
                            }
                            let moving = busy(ui) || ui.fit_motion.is_some();
                            if !moving && ui.docks.hidden {
                                ui.toggle_docks(cx);
                                return Stage::Settle(index, n + 1);
                            }
                            if !moving && !ui.frames_main() {
                                if let Err(problem) = ui.perform(graffitty_client_config::bindings::Action::FitToMainView, cx) {
                                    error = Some(format!("{}: Fit to Main View: {problem}", CASES[index].name));
                                    return Stage::Done;
                                }
                                return Stage::Settle(index, n + 1);
                            }
                            if n < SETTLE_FRAMES || moving {
                                return Stage::Settle(index, n + 1);
                            }
                            let size = win.viewport_size();
                            ui.zoom_workspace(OVERVIEW_ZOOM, point(size.width / 2., size.height / 2.), win, cx);
                            Stage::Zoom(index, 0)
                        }
                        Stage::Zoom(index, n) => {
                            if n >= SETTLE_LIMIT {
                                error = Some(format!("{}: the zoom out never rested", CASES[index].name));
                                return Stage::Done;
                            }
                            if n < SETTLE_FRAMES || busy(ui) || ui.fit_motion.is_some() {
                                return Stage::Zoom(index, n + 1);
                            }
                            if ui.frames_main() || ui.docks.hidden {
                                error = Some(format!("{}: starts with frames_main = {}, hidden = {}",
                                                     CASES[index].name, ui.frames_main(), ui.docks.hidden));
                                return Stage::Done;
                            }
                            (frame, moving, quiet, hitch, saw_fit) = (0, 0, 0, 0, false);
                            late = None;
                            capture = Some((index, 0));
                            Stage::Run(index)
                        }
                        Stage::Run(index) => {
                            frame += 1;
                            if frame > CASE_LIMIT {
                                error = Some(format!("{} still moving after {CASE_LIMIT} frames", CASES[index].name));
                                return Stage::Done;
                            }
                            if frame == 1 {
                                if CASES[index].toggle {
                                    ui.toggle_docks(cx);
                                }
                                if let Err(problem) = ui.perform(graffitty_client_config::bindings::Action::FitToMainView, cx) {
                                    error = Some(format!("{}: Fit to Main View: {problem}", CASES[index].name));
                                    return Stage::Done;
                                }
                            }
                            capture = Some((index, frame));
                            current
                        }
                        Stage::Done => Stage::Done,
                    }
                })
                .unwrap();
            if let Some((index, n)) = capture {
                let name = format!("{}-{n:03}", CASES[index].name);
                handle
                    .update(cx, |_, _, cx| cx.global_mut::<WorkspaceTrial>().capture = Some(dir.join(format!("{name}.png"))))
                    .unwrap();
            }
            let drawn = Instant::now();
            if capture.is_some_and(|(_, n)| n == 1) {
                epoch = drawn;
            }
            cx.update_window(handle.into(), |_, win, cx| {
                win.refresh();
                win.draw(cx).clear(cx);
            })
            .unwrap();
            if let Some((index, n)) = capture {
                let entry = handle
                    .update(cx, |ui, win, _| {
                        let mut entry = row(ui, win, epoch);
                        entry["case"] = CASES[index].name.into();
                        entry["frame"] = n.into();
                        entry["image"] = format!("{}-{n:03}.png", CASES[index].name).into();
                        // When this frame drew, from the case's frame 1.
                        entry["ms"] = (n > 0).then(|| drawn.saturating_duration_since(epoch).as_secs_f64() * 1000.).into();
                        entry["late_ms"] = late.take().into();
                        entry["busy"] = busy(ui).into();
                        let fit = ui.fit_motion.as_ref();
                        let advancing = fit.is_some_and(|fit| !fit.is_held() && fit.sampled_seconds() > 0.);
                        (entry, fit.is_some(), advancing, busy(ui))
                    })
                    .unwrap();
                let (entry, fitting, advancing, busy_now) = entry;
                frames.push(entry);
                if n > 0 {
                    saw_fit |= fitting;
                    if advancing {
                        moving += 1;
                        if let (Some(&ms), Some(&at)) = (CASES[index].hitches.get(hitch), HITCH_AT.get(hitch))
                            && moving + 1 == at
                        {
                            wait = Duration::from_millis(ms);
                            late = Some(ms);
                            hitch += 1;
                        }
                    }
                    quiet = if fitting || busy_now { 0 } else { quiet + 1 };
                    if quiet >= TAIL_FRAMES {
                        if !saw_fit {
                            error = Some(format!("{}: Fit to Main View never animated", CASES[index].name));
                            stage = Stage::Done;
                        } else if hitch < CASES[index].hitches.len() {
                            error = Some(format!("{}: the fit ended before its late frames ({hitch} of {})",
                                                 CASES[index].name, CASES[index].hitches.len()));
                            stage = Stage::Done;
                        } else {
                            stage = if index + 1 < CASES.len() { Stage::Settle(index + 1, 0) } else { Stage::Done };
                        }
                    }
                }
            }
            if std::mem::discriminant(&current) != std::mem::discriminant(&stage) {
                eprintln!("fit hitch {stage:?}");
                save(&dir, &frames, error.as_deref());
            }
            if stage == Stage::Done {
                save(&dir, &frames, error.as_deref());
                if let Some(error) = &error {
                    eprintln!("fit hitch FAILED: {error}");
                }
                cx.update(|cx| cx.quit());
                break;
            }
        }
    })
    .detach();
}
