//! Main View slide press probe. While the docks slide (and Main View with
//! them) the mouse stops (`DockVisibilityTransition`): a pane title pressed
//! then starts nothing. A drag that does start must aim where the screen
//! shows it, as one at rest does.
//!
//! Each case starts in Main View with the docks shown and nothing moving.
//! Frame 1 presses Cmd+B (hide) and draws the toggle's capture frame, but
//! for the control. Then:
//!
//! - `rest-press`: the control, no Cmd+B: once frame 1 drew, a press on the
//!   title it shows. It must start a drag that aims there.
//! - `held-press`: right after that frame drew, before the server's reply
//!   (the held image shows), a press on the title frame 0 showed.
//! - `half-press`: once a frame drew with the edge past half way, `LATE_MS`
//!   later (a 20 ms slide step on), a press on the title that frame showed.
//! - `half-press-move`: the same press, then the move at once.
//! - `half-click`: the same press, then the release at once.
//!
//! Each press is followed by a move of `MOVE` from it (the presses alone
//! two frames later), held until nothing moves, then released.
//!
//! Hidden window, frames drawn on demand and read back offscreen.
//! `tests/gpui/dock_slide_hit_probe.py` judges `dock-slide-hit.json` and the
//! `{case}-{frame}.png` images. Runs only with `GRAFFITTY_TEST_DOCK_SLIDE_HIT`.
use super::dock_hit::{Input, MOVE, drag, moved, press_point, ready, xy};
use super::{WorkspaceTrial, pin_resources};
use crate::dock::SlideStart;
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
/// `half-*` press once a drawn frame shows the edge this far along.
const HALF: f32 = 0.5;
/// ... and this long after that frame drew: past one 20 ms slide step.
const LATE_MS: u64 = 24;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Case {
    RestPress,
    HeldPress,
    HalfPress,
    HalfPressMove,
    HalfClick,
}

const CASES: [(&str, Case); 5] = [
    ("rest-press", Case::RestPress),
    ("held-press", Case::HeldPress),
    ("half-press", Case::HalfPress),
    ("half-press-move", Case::HalfPressMove),
    ("half-click", Case::HalfClick),
];

impl Case {
    fn half(self) -> bool {
        !matches!(self, Case::RestPress | Case::HeldPress)
    }

    /// The input right after the press, before any later frame draws.
    fn at_once(self, at: Point<Pixels>, to: Point<Pixels>) -> Vec<Input> {
        match self {
            Case::RestPress | Case::HeldPress | Case::HalfPress => vec![Input::Down(at, 1)],
            Case::HalfPressMove => vec![Input::Down(at, 1), Input::Move(to)],
            Case::HalfClick => vec![Input::Down(at, 1), Input::Up(at, 1)],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Stage {
    Wait,
    /// Frames before case `.0`; the last one is recorded as frame 0.
    Settle(usize, u32),
    /// Case `.0`, frame `.1` (Cmd+B on frame 1), quiet frames `.2`, button
    /// released `.3`.
    Run(usize, u32, u32, bool),
    Done,
}

pub(super) fn busy(ui: &crate::Desktop) -> bool {
    ui.docks.slide.is_some()
        || ui.docks.freeze.is_some()
        || ui.main_size.layout.is_some()
        || ui.wheel.active()
        || ui.fit_motion.is_some()
}

/// The sidebar the docks hold (left or right) and its shown reservation.
fn sidebar(ui: &crate::Desktop, win: &Window) -> (usize, [f32; 4]) {
    let size = win.viewport_size();
    let shown = ui.docks.shown_insets(f32::from(size.width), f32::from(size.height) - ui.chrome_height());
    (usize::from(shown[1] > shown[0]), shown)
}

/// The slide's edges now, and the share of the sidebar's travel covered.
fn edge(ui: &crate::Desktop, win: &Window) -> (Option<[f32; 4]>, Option<f32>) {
    let (side, shown) = sidebar(ui, win);
    let Some(SlideStart::At(insets)) = ui.docks.slide.as_ref().map(|slide| slide.current()) else { return (None, None) };
    (Some(insets), (shown[side] > 0.).then(|| 1. - insets[side] / shown[side]))
}

/// The view, the pane's displayed rect (canvas) and the slide now, and
/// the canvas point under `at`.
pub(super) fn look(ui: &crate::Desktop, win: &Window, key: &str, at: Option<Point<Pixels>>) -> Value {
    let area = ui.tab.and_then(|tab| ui.tab_area(tab));
    let rect = area.and_then(|area| Some(ui.displayed_pane_rect(key, *ui.pane_rects.get(key)?, area)));
    let (insets, slid) = edge(ui, win);
    json!({
        "area": area,
        "projection": area.map(|area| { let (s, x, y) = ui.sheet_projection(win, area); [s, x, y] }),
        "rect": rect,
        "edge": insets,
        "slid": slid,
        "sliding": ui.docks.slide.is_some(),
        "holding": ui.docks.slide.as_ref().is_some_and(|slide| slide.holding()),
        "freeze": ui.docks.freeze.as_ref().map(|freeze| freeze.taken()),
        "layout_pending": ui.main_size.layout.is_some(),
        "moves_workspace": ui.docks.slide.as_ref().map(|slide| slide.moves_workspace()),
        "frames_main": ui.frames_main(),
        "canvas": at.and_then(|at| ui.canvas_point(at, win)),
    })
}

/// The state behind this frame. `pane` is the pane's live projection in
/// device pixels.
pub(super) fn state(ui: &crate::Desktop, win: &Window, key: &str, toggled: Option<Instant>) -> Value {
    let device = win.scale_factor();
    let area = ui.tab.and_then(|tab| ui.tab_area(tab));
    let projection = area.map(|area| ui.sheet_projection(win, area));
    let pane = projection.zip(area).and_then(|((scale, ox, oy), area)| {
        let ([x, y, w, h], _) = ui.displayed_pose(key, *ui.pane_rects.get(key)?, area);
        Some([ox + (x - area[0]) * scale, ui.tab_bar_height() + oy + (y - area[1]) * scale, w * scale, h * scale]
            .map(|p| p * device))
    });
    let mut value = look(ui, win, key, None);
    value["ms"] = json!(toggled.map(|at| at.elapsed().as_secs_f64() * 1000.));
    value["hidden"] = json!(ui.docks.hidden);
    value["busy"] = json!(busy(ui));
    value["pane"] = json!(pane);
    value["device"] = json!(device);
    value
}

/// Writes `dock-slide-hit.json` with every frame so far; `error` says why
/// the probe stopped early.
fn save(dir: &std::path::Path, frames: &[Value], error: Option<&str>) {
    let renderer = if cfg!(feature = "macos-wgpu") { "wgpu" } else { "metal" };
    let cases: Vec<&str> = CASES.iter().map(|(name, _)| *name).collect();
    let record = json!({ "renderer": renderer, "cases": cases, "move": [MOVE.0, MOVE.1], "late_ms": LATE_MS,
                         "half": HALF, "frames": frames, "error": error });
    std::fs::write(dir.join("dock-slide-hit.json"), serde_json::to_vec_pretty(&record).unwrap()).unwrap();
}

/// Sends `inputs` one after another, each as dispatched: whether a handler
/// took it, and the view, pane and drag right after it.
pub(super) fn send(handle: WindowHandle<crate::Desktop>, cx: &mut AsyncApp, key: &str, inputs: Vec<Input>) -> Vec<Value> {
    let mut sent = Vec::new();
    for input in inputs {
        let result = cx
            .update_window(handle.into(), |_, win, cx| win.dispatch_event(input.event(), cx))
            .unwrap();
        let after = handle
            .update(cx, |ui, win, _| {
                let mut value = look(ui, win, key, Some(input.at()));
                value["input"] = json!(input.label());
                value["at"] = json!(xy(input.at()));
                value["propagate"] = json!(result.propagate);
                value["drag"] = drag(ui, win, Some(input.at()));
                value
            })
            .unwrap();
        sent.push(after);
    }
    sent
}

pub(crate) fn run_dock_slide_hit(handle: WindowHandle<crate::Desktop>, cx: &mut App) {
    let dir = PathBuf::from(std::env::var_os("GRAFFITTY_TEST_GRID_DIR").expect("evidence directory"));
    cx.spawn(async move |cx| {
        let started = Instant::now();
        let mut stage = Stage::Wait;
        let mut toggled = None;
        let mut frames: Vec<Value> = Vec::new();
        let mut error: Option<String> = None;
        // `held-press`: the press and its move, placed on frame 0's title.
        let mut planned: Option<(Point<Pixels>, Point<Pixels>)> = None;
        // The press made and where its move goes, and the frame it followed.
        let mut press: Option<(Point<Pixels>, Point<Pixels>, u32)> = None;
        // The move was sent.
        let mut moved_yet = false;
        // The pointer while the button is held.
        let mut pointer: Option<Point<Pixels>> = None;
        let mut key = String::new();
        loop {
            cx.background_executor().timer(Duration::from_millis(16)).await;
            let current = stage;
            if started.elapsed().as_secs() >= 90 && error.is_none() {
                error = Some(format!("stalled at {current:?}"));
            }
            // Input sent before this frame draws, after its row.
            let mut inputs: Vec<Input> = Vec::new();
            // Press once this frame drew: the case and the row's frame.
            let mut after_draw: Option<(Case, u32)> = None;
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
                    key = ui.subscribed.first().map(|id| pane_id::address(id.0)).unwrap_or_default();
                    // Records this frame's row; its draw is captured beside it.
                    let record = |frames: &mut Vec<Value>, index: usize, frame: u32, extra: Value,
                                  toggled: Option<Instant>, pointer: Option<Point<Pixels>>, key: &str,
                                  ui: &crate::Desktop, win: &Window, cx: &mut Context<crate::Desktop>| {
                        let name = format!("{}-{frame:03}", CASES[index].0);
                        let mut entry = state(ui, win, key, toggled);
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
                        Stage::Wait => Stage::Settle(0, 0),
                        Stage::Settle(index, n) => {
                            let name = CASES[index].0;
                            // The last case's drop may still wait for the server.
                            if ui.geometry.is_some() {
                                return Stage::Settle(index, n);
                            }
                            // Main View with the docks shown.
                            if n == 0 && !ui.frames_main() {
                                if let Err(problem) = ui.perform(graffitty_client_config::bindings::Action::FitToMainView, cx) {
                                    error = Some(format!("{name}: Fit to Main View: {problem}"));
                                    return Stage::Done;
                                }
                                return Stage::Settle(index, 1);
                            }
                            if n > 0 && ui.frames_main() && !busy(ui) {
                                let size = win.viewport_size();
                                let height = f32::from(size.height) - ui.chrome_height();
                                if ui.docks.shown_insets(f32::from(size.width), height) == [0.; 4] {
                                    ui.show_sessions(cx);
                                    return Stage::Settle(index, 1);
                                }
                                if ui.docks.hidden {
                                    ui.toggle_docks(cx);
                                    return Stage::Settle(index, 1);
                                }
                            }
                            if n < SETTLE_FRAMES || busy(ui) {
                                return Stage::Settle(index, n + 1);
                            }
                            if ui.docks.hidden || !ui.frames_main() {
                                error = Some(format!("{name}: starts with hidden = {}, frames_main = {}",
                                                     ui.docks.hidden, ui.frames_main()));
                                return Stage::Done;
                            }
                            toggled = None;
                            planned = None;
                            press = None;
                            moved_yet = false;
                            pointer = None;
                            record(&mut frames, index, 0, json!({}), toggled, pointer, &key, ui, win, cx);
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
                                if matches!(case, Case::RestPress | Case::HeldPress) {
                                    // Frame 0 drew; nothing changed since. The capture frame keeps it.
                                    let Some((at, placed)) = press_point(ui, win, &key) else {
                                        error = Some(format!("{name}: no title point to press"));
                                        return Stage::Done;
                                    };
                                    let to = point(at.x + px(MOVE.0), at.y + px(MOVE.1));
                                    let mut drawn = look(ui, win, &key, Some(at));
                                    drawn["placed"] = json!(placed);
                                    extra["plan"] = json!({ "key": key, "at": xy(at), "to": xy(to), "drawn": drawn });
                                    planned = Some((at, to));
                                    after_draw = Some((case, frame));
                                }
                                // What Cmd+B (ToggleSidePanels) does.
                                if case != Case::RestPress {
                                    ui.toggle_docks(cx);
                                    toggled = Some(Instant::now());
                                }
                            } else if case.half() && press.is_none()
                                && edge(ui, win).1.is_some_and(|share| share >= HALF)
                            {
                                after_draw = Some((case, frame));
                            }
                            // The move two frames after the press: a frame drew with the button held.
                            if let Some((_, to, pressed)) = press
                                && !moved_yet
                                && frame >= pressed + 2
                                && matches!(case, Case::RestPress | Case::HeldPress | Case::HalfPress)
                            {
                                inputs = vec![Input::Move(to)];
                                moved_yet = true;
                            }
                            let quiet = if busy(ui) || frames.last().is_some_and(|last| moved(last, &state(ui, win, &key, toggled))) {
                                0
                            } else {
                                quiet + 1
                            };
                            if press.is_some() && moved_yet && !released && quiet >= TAIL_FRAMES
                                && let Some((_, to, _)) = press
                            {
                                inputs = vec![Input::Up(to, 1)];
                                released = true;
                                record(&mut frames, index, frame, extra, toggled, pointer, &key, ui, win, cx);
                                return Stage::Run(index, frame + 1, 0, released);
                            }
                            record(&mut frames, index, frame, extra, toggled, pointer, &key, ui, win, cx);
                            if press.is_none() && !busy(ui) && frame > 1 {
                                error = Some(format!("{name}: the slide ended before the press"));
                                return Stage::Done;
                            }
                            if after_draw.is_some() || quiet < TAIL_FRAMES || !released {
                                return Stage::Run(index, frame + 1, quiet, released);
                            }
                            if index + 1 < CASES.len() { Stage::Settle(index + 1, 0) } else { Stage::Done }
                        }
                        Stage::Done => Stage::Done,
                    }
                })
                .unwrap();
            if std::mem::discriminant(&current) != std::mem::discriminant(&stage) {
                eprintln!("dock slide hit {stage:?}");
                save(&dir, &frames, error.as_deref());
            }
            if !inputs.is_empty() {
                let releases = inputs.iter().any(|input| matches!(input, Input::Up(..)));
                let sent = send(handle, cx, &key, std::mem::take(&mut inputs));
                pointer = if releases { None } else { press.map(|(_, to, _)| to) };
                if let Some(row) = frames.last_mut() {
                    row["dispatch"] = sent.into();
                }
            }
            let drew = Instant::now();
            cx.update_window(handle.into(), |_, win, cx| {
                win.refresh();
                win.draw(cx).clear(cx);
            })
            .unwrap();
            // No await since that draw, but for the press's own delay.
            if let Some((case, frame)) = after_draw {
                let drawn = handle
                    .update(cx, |ui, win, _| {
                        let place = match planned {
                            Some((at, to)) => Some((at, to, None)),
                            None => press_point(ui, win, &key).map(|(at, placed)| {
                                (at, point(at.x + px(MOVE.0), at.y + px(MOVE.1)), Some(placed))
                            }),
                        };
                        place.map(|(at, to, placed)| {
                            let mut drawn = look(ui, win, &key, Some(at));
                            drawn["placed"] = json!(placed);
                            (at, to, drawn)
                        })
                    })
                    .unwrap();
                let Some((at, to, drawn)) = drawn else {
                    error = Some(format!("{case:?}: no title point to press once the frame drew"));
                    continue;
                };
                if case.half() {
                    cx.background_executor().timer(Duration::from_millis(LATE_MS)).await;
                }
                let at_press = handle
                    .update(cx, |ui, win, _| {
                        let mut value = look(ui, win, &key, Some(at));
                        value["ms_since_draw"] = json!(drew.elapsed().as_secs_f64() * 1000.);
                        value
                    })
                    .unwrap();
                let inputs = case.at_once(at, to);
                let releases = inputs.iter().any(|input| matches!(input, Input::Up(..)));
                let moves = inputs.iter().any(|input| matches!(input, Input::Move(..)));
                let sent = send(handle, cx, &key, inputs);
                press = Some((at, to, frame));
                moved_yet = moves || releases;
                pointer = if releases { None } else if moves { Some(to) } else { Some(at) };
                if releases && let Stage::Run(index, next, quiet, _) = stage {
                    stage = Stage::Run(index, next, quiet, true);
                }
                if let Some(row) = frames.last_mut() {
                    row["press"] = json!({ "key": key, "at": xy(at), "to": xy(to), "drawn": drawn,
                                           "at_press": at_press, "dispatch": sent });
                }
            }
            if stage == Stage::Done {
                save(&dir, &frames, error.as_deref());
                if let Some(error) = &error {
                    eprintln!("dock slide hit FAILED: {error}");
                }
                cx.update(|cx| cx.quit());
                break;
            }
        }
    })
    .detach();
}
