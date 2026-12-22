//! Header press probe: a pane header pressed right after a navigated Cmd+B,
//! before the frame for that Cmd+B draws, must aim where the screen shows it.
//!
//! Each case starts zoomed out (0.6, docks shown) with nothing moving. On
//! frame 1 it presses Cmd+B, sends left-button input at a point on the drawn
//! header, then draws:
//!
//! - `press`: a press; the move by `MOVE` follows once frame 1 drew.
//! - `press-move`: the press and the move, both before frame 1 draws.
//! - `fit`: a double-click, which fits the pane from the view on screen.
//!
//! Drag cases hold the button until nothing moves, then release.
//!
//! Hidden window, frames drawn on demand and read back offscreen.
//! `tests/gpui/dock_hit_probe.py` judges `dock-hit.json` and the
//! `{case}-{frame}.png` images. Runs only with `GRAFFITTY_TEST_DOCK_HIT`.
use super::{WorkspaceTrial, pin_resources};
use graffitty_protocol::pane_id;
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
const OVERVIEW_ZOOM: f32 = 0.6;
/// The press sits this far (canvas px) left of the header's right end, clear
/// of its controls (`pane_physics::DEFAULT_CONTROLS`, 180) ...
const PRESS_FROM_RIGHT: f32 = 220.;
/// ... and this far down its 30 px.
const PRESS_DOWN: f32 = 15.;
/// The drag's move in logical px: past the 6 px slop at this zoom.
pub(super) const MOVE: (f32, f32) = (60., 40.);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Case {
    Press,
    PressMove,
    Fit,
}

const CASES: [(&str, Case); 3] = [("press", Case::Press), ("press-move", Case::PressMove), ("fit", Case::Fit)];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Stage {
    Wait,
    /// Frames before case `.0`; the last one is recorded as frame 0.
    Settle(usize, u32),
    /// Case `.0`, frame `.1` (Cmd+B and the press on frame 1), quiet frames
    /// `.2`, button released `.3`.
    Run(usize, u32, u32, bool),
    Done,
}

/// Left-button input, sent as AppKit would.
#[derive(Clone, Copy)]
pub(super) enum Input {
    Down(Point<Pixels>, usize),
    Up(Point<Pixels>, usize),
    Move(Point<Pixels>),
}

impl Input {
    pub(super) fn event(self) -> PlatformInput {
        let modifiers = Modifiers::default();
        match self {
            Input::Down(position, click_count) => PlatformInput::MouseDown(MouseDownEvent {
                button: MouseButton::Left, position, modifiers, click_count, first_mouse: false,
            }),
            Input::Up(position, click_count) => PlatformInput::MouseUp(MouseUpEvent {
                button: MouseButton::Left, position, modifiers, click_count,
            }),
            Input::Move(position) => PlatformInput::MouseMove(MouseMoveEvent {
                position, pressed_button: Some(MouseButton::Left), modifiers,
            }),
        }
    }

    pub(super) fn at(self) -> Point<Pixels> {
        match self {
            Input::Down(at, _) | Input::Up(at, _) | Input::Move(at) => at,
        }
    }

    pub(super) fn label(self) -> String {
        match self {
            Input::Down(_, clicks) => format!("down{clicks}"),
            Input::Up(_, clicks) => format!("up{clicks}"),
            Input::Move(_) => "move".into(),
        }
    }
}

pub(super) fn xy(at: Point<Pixels>) -> [f32; 2] {
    [f32::from(at.x), f32::from(at.y)]
}

pub(super) fn ready(ui: &crate::Desktop) -> bool {
    ui.subscribed.len() == 1
        && ui.subscribed.iter().all(|id| {
            ui.frames.contains_key(&id.0) && ui.pane_rects.contains_key(&pane_id::address(id.0))
        })
}

fn busy(ui: &crate::Desktop) -> bool {
    ui.docks.slide.is_some()
        || ui.docks.freeze.is_some()
        || ui.main_size.layout.is_some()
        || ui.wheel.active()
        || ui.fit_motion.is_some()
}

/// A point on the pane's header as the view projects it now, in window
/// coordinates, and the canvas point it was placed at.
pub(super) fn press_point(ui: &crate::Desktop, win: &Window, key: &str) -> Option<(Point<Pixels>, [f32; 2])> {
    let area = ui.tab_area(ui.tab?)?;
    let (scale, ox, oy) = ui.sheet_projection(win, area);
    let rect = ui.displayed_pane_rect(key, *ui.pane_rects.get(key)?, area);
    if rect[2] < PRESS_FROM_RIGHT + 40. {
        return None;
    }
    let canvas = [rect[0] + rect[2] - PRESS_FROM_RIGHT, rect[1] + PRESS_DOWN];
    let sheet = point(
        px(ox + (canvas[0] - area[0]) * scale),
        px(ui.tab_bar_height() + oy + (canvas[1] - area[1]) * scale),
    );
    Some((ui.project_wall_bounds(Bounds::new(sheet, Size::default())).origin, canvas))
}

/// What the app makes of window point `at` now: the view, the canvas point
/// under it, the pane its own hit test finds there, and where a fit started
/// now would begin (`animate_pane_fit`).
fn aim(ui: &crate::Desktop, win: &Window, cx: &App, at: Point<Pixels>) -> Value {
    let area = ui.tab.and_then(|tab| ui.tab_area(tab));
    let projection = area.map(|area| ui.sheet_projection(win, area));
    json!({
        "area": area,
        "projection": projection.map(|(s, x, y)| [s, x, y]),
        "fit_start": projection.map(|(s, x, y)| [s, x, y]),
        "canvas": ui.canvas_point(at, win),
        "pane_at": ui.pane_at(at, win, cx),
    })
}

/// The header drag in progress: its press, and with the pointer at
/// `pointer`, the canvas point the drop aims at (`drag_geometry`) beside the
/// one under the pointer in the view now.
pub(super) fn drag(ui: &crate::Desktop, win: &Window, pointer: Option<Point<Pixels>>) -> Value {
    let Some(drag) = ui.geometry.as_ref() else { return Value::Null };
    let (key, origin, sheet_origin, scale) = drag.bench_press();
    let mut value = json!({
        "key": key, "origin": xy(origin), "sheet_origin": sheet_origin, "scale": scale,
        "moved": drag.has_moved(), "outside_main": drag.started_outside_main,
    });
    if let Some(pointer) = pointer {
        let delta = ui.unproject_wall(pointer) - ui.unproject_wall(origin);
        value["pointer"] = json!(xy(pointer));
        value["drop"] = json!([
            sheet_origin[0] + f32::from(delta.x) / scale,
            sheet_origin[1] + f32::from(delta.y) / scale,
        ]);
        value["pointer_canvas"] = json!(ui.canvas_point(pointer, win));
    }
    value
}

/// The state behind this frame. `pane` is the pane's live projection in
/// device pixels.
fn state(ui: &crate::Desktop, win: &Window, key: &str, toggled: Option<Instant>) -> Value {
    let size = win.viewport_size();
    let (width, height) = (f32::from(size.width), f32::from(size.height) - ui.chrome_height());
    let device = win.scale_factor();
    let area = ui.tab.and_then(|tab| ui.tab_area(tab));
    let projection = area.map(|area| ui.sheet_projection(win, area));
    let pane = projection.zip(area).and_then(|((scale, ox, oy), area)| {
        let ([x, y, w, h], _) = ui.displayed_pose(key, *ui.pane_rects.get(key)?, area);
        Some([ox + (x - area[0]) * scale, ui.tab_bar_height() + oy + (y - area[1]) * scale, w * scale, h * scale]
            .map(|p| p * device))
    });
    json!({
        "ms": toggled.map(|at| at.elapsed().as_secs_f64() * 1000.),
        "hidden": ui.docks.hidden,
        "frames_main": ui.frames_main(),
        "framing": format!("{:?}", ui.framing),
        "fit_motion": ui.fit_motion.is_some(),
        "fit_start": ui.fit_motion.as_ref().map(|motion| { let (s, x, y) = motion.start(); [s, x, y] }),
        "sliding": ui.docks.slide.is_some(),
        "layout_pending": ui.main_size.layout.is_some(),
        "busy": busy(ui),
        "insets": ui.docks.insets(width, height),
        "area": area,
        "projection": projection.map(|(s, x, y)| [s, x, y]),
        "pane": pane,
        "device": device,
    })
}

/// The pane or the view moved between two rows.
pub(super) fn moved(a: &Value, b: &Value) -> bool {
    ["pane", "projection"].iter().any(|key| match (a[*key].as_array(), b[*key].as_array()) {
        (Some(a), Some(b)) => a.len() != b.len()
            || a.iter().zip(b).any(|(a, b)| (a.as_f64().unwrap_or(0.) - b.as_f64().unwrap_or(0.)).abs() > 0.25),
        (a, b) => a.is_some() != b.is_some(),
    })
}

/// Writes `dock-hit.json` with every frame so far; `error` says why the
/// probe stopped early.
fn save(dir: &std::path::Path, frames: &[Value], error: Option<&str>) {
    let renderer = if cfg!(feature = "macos-wgpu") { "wgpu" } else { "metal" };
    let cases: Vec<&str> = CASES.iter().map(|(name, _)| *name).collect();
    let record = json!({ "renderer": renderer, "cases": cases, "move": [MOVE.0, MOVE.1],
                         "frames": frames, "error": error });
    std::fs::write(dir.join("dock-hit.json"), serde_json::to_vec_pretty(&record).unwrap()).unwrap();
}

pub(crate) fn run_dock_hit(handle: WindowHandle<crate::Desktop>, cx: &mut App) {
    let dir = PathBuf::from(std::env::var_os("GRAFFITTY_TEST_GRID_DIR").expect("evidence directory"));
    cx.spawn(async move |cx| {
        let started = Instant::now();
        let mut stage = Stage::Wait;
        let mut toggled = None;
        let mut frames: Vec<Value> = Vec::new();
        let mut error: Option<String> = None;
        // This case's press and where its move goes.
        let mut press: Option<(Point<Pixels>, Point<Pixels>)> = None;
        // The pointer while the button is held.
        let mut pointer: Option<Point<Pixels>> = None;
        loop {
            cx.background_executor().timer(Duration::from_millis(16)).await;
            let current = stage;
            if started.elapsed().as_secs() >= 90 && error.is_none() {
                error = Some(format!("stalled at {current:?}"));
            }
            // Input sent before this frame draws, after its row.
            let mut inputs: Vec<Input> = Vec::new();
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
                    let key = ui.subscribed.first().map(|id| pane_id::address(id.0)).unwrap_or_default();
                    // Records this frame's row; its draw is captured beside it.
                    let record = |frames: &mut Vec<Value>, index: usize, frame: u32, extra: Value,
                                      toggled: Option<Instant>, pointer: Option<Point<Pixels>>,
                                      ui: &crate::Desktop, win: &Window, cx: &mut Context<crate::Desktop>| {
                        let name = format!("{}-{frame:03}", CASES[index].0);
                        let mut entry = state(ui, win, &key, toggled);
                        entry["case"] = CASES[index].0.into();
                        entry["frame"] = frame.into();
                        entry["image"] = format!("{name}.png").into();
                        entry["drag"] = drag(ui, win, pointer);
                        if let Value::Object(extra) = extra {
                            entry.as_object_mut().unwrap().extend(extra);
                        }
                        frames.push(entry);
                        cx.global_mut::<WorkspaceTrial>().capture = Some(dir.join(format!("{name}.png")));
                    };
                    match current {
                        Stage::Wait => {
                            let size = win.viewport_size();
                            let height = f32::from(size.height) - ui.chrome_height();
                            if ui.docks.shown_insets(f32::from(size.width), height) == [0.; 4] {
                                ui.show_sessions(cx);
                            }
                            Stage::Settle(0, 0)
                        }
                        Stage::Settle(index, n) => {
                            let name = CASES[index].0;
                            // The last case's drop may still wait for the server.
                            if ui.geometry.is_some() {
                                return Stage::Settle(index, n);
                            }
                            // Main View, docks shown, then zoomed out about the centre.
                            if n == 0 && !ui.frames_main() {
                                if let Err(problem) = ui.perform(graffitty_client_config::bindings::Action::FitToMainView, cx) {
                                    error = Some(format!("{name}: Fit to Main View: {problem}"));
                                    return Stage::Done;
                                }
                                return Stage::Settle(index, 1);
                            }
                            if n > 0 && ui.frames_main() && !busy(ui) {
                                if ui.docks.hidden {
                                    ui.toggle_docks(cx);
                                } else {
                                    let size = win.viewport_size();
                                    ui.zoom_workspace(OVERVIEW_ZOOM, point(size.width / 2., size.height / 2.), win, cx);
                                }
                                return Stage::Settle(index, 1);
                            }
                            if n < SETTLE_FRAMES || busy(ui) {
                                return Stage::Settle(index, n + 1);
                            }
                            if ui.docks.hidden || ui.frames_main() {
                                error = Some(format!("{name}: starts with hidden = {}, frames_main = {}",
                                                     ui.docks.hidden, ui.frames_main()));
                                return Stage::Done;
                            }
                            toggled = None;
                            press = None;
                            pointer = None;
                            record(&mut frames, index, 0, json!({}), toggled, pointer, ui, win, cx);
                            Stage::Run(index, 1, 0, false)
                        }
                        Stage::Run(index, frame, quiet, mut released) => {
                            let (name, case) = CASES[index];
                            if frame >= CASE_LIMIT {
                                error = Some(format!("{name} still moving after {frame} frames"));
                                return Stage::Done;
                            }
                            let mut extra = json!({});
                            if frame == 1 {
                                // Frame 0 drew; nothing changed since. Its view is on screen.
                                let Some((at, placed)) = press_point(ui, win, &key) else {
                                    error = Some(format!("{name}: no header point to press"));
                                    return Stage::Done;
                                };
                                let to = point(at.x + px(MOVE.0), at.y + px(MOVE.1));
                                let drawn = aim(ui, win, cx, at);
                                let drawn_to = aim(ui, win, cx, to);
                                // What Cmd+B (ToggleSidePanels) does.
                                ui.toggle_docks(cx);
                                toggled = Some(Instant::now());
                                let blip = aim(ui, win, cx, at);
                                extra["plan"] = json!({ "key": key, "at": xy(at), "to": xy(to), "placed": placed,
                                                        "drawn": drawn, "drawn_to": drawn_to, "blip": blip });
                                press = Some((at, to));
                                inputs = match case {
                                    Case::Press => vec![Input::Down(at, 1)],
                                    Case::PressMove => vec![Input::Down(at, 1), Input::Move(to)],
                                    Case::Fit => vec![Input::Down(at, 1), Input::Up(at, 1), Input::Down(at, 2), Input::Up(at, 2)],
                                };
                            } else if frame == 2 && case == Case::Press && let Some((_, to)) = press {
                                // Frame 1 drew; the drag moves now.
                                inputs = vec![Input::Move(to)];
                            }
                            let quiet = if busy(ui) || frames.last().is_some_and(|last| moved(last, &state(ui, win, &key, toggled))) {
                                0
                            } else {
                                quiet + 1
                            };
                            let held = case != Case::Fit && !released && frame > 1;
                            if held && quiet >= TAIL_FRAMES && let Some((_, to)) = press {
                                inputs = vec![Input::Up(to, 1)];
                                released = true;
                                record(&mut frames, index, frame, extra, toggled, pointer, ui, win, cx);
                                return Stage::Run(index, frame + 1, 0, released);
                            }
                            record(&mut frames, index, frame, extra, toggled, pointer, ui, win, cx);
                            if frame == 1 || quiet < TAIL_FRAMES || (case != Case::Fit && !released) {
                                return Stage::Run(index, frame + 1, quiet, released);
                            }
                            if index + 1 < CASES.len() { Stage::Settle(index + 1, 0) } else { Stage::Done }
                        }
                        Stage::Done => Stage::Done,
                    }
                })
                .unwrap();
            if std::mem::discriminant(&current) != std::mem::discriminant(&stage) {
                eprintln!("dock hit {stage:?}");
                save(&dir, &frames, error.as_deref());
            }
            // Each input as dispatched: whether a handler took it, and the
            // view, fit and drag right after it.
            let mut sent = Vec::new();
            for input in inputs {
                let result = cx
                    .update_window(handle.into(), |_, win, cx| win.dispatch_event(input.event(), cx))
                    .unwrap();
                let held = !matches!(input, Input::Up(..));
                pointer = held.then(|| input.at()).filter(|_| matches!(stage, Stage::Run(index, ..) if CASES[index].1 != Case::Fit));
                let after = handle
                    .update(cx, |ui, win, _| {
                        let area = ui.tab.and_then(|tab| ui.tab_area(tab));
                        json!({ "input": input.label(), "at": xy(input.at()), "propagate": result.propagate,
                                "projection": area.map(|area| { let (s, x, y) = ui.sheet_projection(win, area); [s, x, y] }),
                                "fit_motion": ui.fit_motion.is_some(),
                                "fit_start": ui.fit_motion.as_ref().map(|motion| { let (s, x, y) = motion.start(); [s, x, y] }),
                                "framing": format!("{:?}", ui.framing),
                                "drag": drag(ui, win, Some(input.at())) })
                    })
                    .unwrap();
                sent.push(after);
            }
            if !sent.is_empty()
                && let Some(row) = frames.last_mut()
            {
                row["dispatch"] = sent.into();
            }
            cx.update_window(handle.into(), |_, win, cx| {
                win.refresh();
                win.draw(cx).clear(cx);
            })
            .unwrap();
            if stage == Stage::Done {
                save(&dir, &frames, error.as_deref());
                if let Some(error) = &error {
                    eprintln!("dock hit FAILED: {error}");
                }
                cx.update(|cx| cx.quit());
                break;
            }
        }
    })
    .detach();
}
