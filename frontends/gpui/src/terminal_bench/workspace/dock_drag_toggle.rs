//! Cmd+B under a held pane title in Main View: the drag must keep the pane
//! where the pointer holds it, aim its drop under the pointer, and end on
//! the release, while the docks slide. The held drag keeps the view on
//! screen, as a navigated one does (`dock_transition_moves_workspace`).
//!
//! Each case starts in Main View with the docks shown and nothing moving.
//! Frame 1 presses the pane's title (window position from the frame on
//! screen); frame 2 presses Cmd+B (hide). Then:
//!
//! - `drag-then-toggle`: the press moves `FIRST_STEP` on frame 1, past the
//!   slop, so the drag has moved before Cmd+B; it moves `STEP` more every
//!   frame from frame 2.
//! - `press-then-toggle`: the press holds still through Cmd+B and two
//!   sliding frames, then moves `FIRST_STEP`, then `STEP` every frame, from
//!   frame 5.
//! - `release-mid-slide`: as `drag-then-toggle`, but released on frame 3,
//!   right after the first frame of the slide drew.
//!
//! The moving cases stop after `STEPS` steps, hold until nothing moves,
//! then release. Every case waits for the drop to land.
//!
//! Hidden window, frames drawn on demand and read back offscreen.
//! `tests/gpui/dock_drag_toggle_probe.py` judges `dock-drag-toggle.json` and
//! the `{case}-{frame}.png` images. Runs only with
//! `GRAFFITTY_TEST_DOCK_DRAG_TOGGLE`.
use super::dock_hit::{Input, drag, moved, press_point, ready, xy};
use super::dock_slide_hit::{busy, look, send, state};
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
/// The first move, logical px: 11.7 px, well past the title's 6 px slop
/// (`pane_drag::MOVE_SLOP`) at Main View's zoom 1, so it starts the drag.
const FIRST_STEP: (f32, f32) = (10., 6.);
/// Each later move, logical px.
const STEP: (f32, f32) = (5., 3.);
/// Steps in all: longer than the slide.
const STEPS: u32 = 16;
/// `press-then-toggle`'s first move.
const LATE_MOVE_FRAME: u32 = 5;
/// `release-mid-slide`'s release.
const RELEASE_FRAME: u32 = 3;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Case {
    DragThenToggle,
    PressThenToggle,
    ReleaseMidSlide,
}

const CASES: [(&str, Case); 3] = [
    ("drag-then-toggle", Case::DragThenToggle),
    ("press-then-toggle", Case::PressThenToggle),
    ("release-mid-slide", Case::ReleaseMidSlide),
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Stage {
    Wait,
    /// Frames before case `.0`; the last one is recorded as frame 0.
    Settle(usize, u32),
    /// Case `.0`, frame `.1`, quiet frames `.2`.
    Run(usize, u32, u32),
    Done,
}

/// This case's press: where, the pointer now, steps sent, released.
#[derive(Clone, Copy, Default)]
struct Hold {
    at: Option<Point<Pixels>>,
    pointer: Option<Point<Pixels>>,
    steps: u32,
    released: bool,
}

impl Hold {
    fn step(&mut self) -> Input {
        let pointer = self.pointer.or(self.at).unwrap_or_default();
        let (x, y) = if self.steps == 0 { FIRST_STEP } else { STEP };
        let next = point(pointer.x + px(x), pointer.y + px(y));
        self.pointer = Some(next);
        self.steps += 1;
        Input::Move(next)
    }

    fn release(&mut self) -> Input {
        self.released = true;
        Input::Up(self.pointer.or(self.at).unwrap_or_default(), 1)
    }
}

/// Writes `dock-drag-toggle.json` with every frame so far; `error` says
/// why the probe stopped early.
fn save(dir: &std::path::Path, frames: &[Value], error: Option<&str>) {
    let renderer = if cfg!(feature = "macos-wgpu") { "wgpu" } else { "metal" };
    let cases: Vec<&str> = CASES.iter().map(|(name, _)| *name).collect();
    let record = json!({ "renderer": renderer, "cases": cases, "first_step": [FIRST_STEP.0, FIRST_STEP.1], "step": [STEP.0, STEP.1],
                         "steps": STEPS,
                         "toggle_frame": 2, "release_frame": RELEASE_FRAME, "frames": frames, "error": error });
    std::fs::write(dir.join("dock-drag-toggle.json"), serde_json::to_vec_pretty(&record).unwrap()).unwrap();
}

pub(crate) fn run_dock_drag_toggle(handle: WindowHandle<crate::Desktop>, cx: &mut App) {
    let dir = PathBuf::from(std::env::var_os("GRAFFITTY_TEST_GRID_DIR").expect("evidence directory"));
    cx.spawn(async move |cx| {
        let started = Instant::now();
        let mut stage = Stage::Wait;
        let mut toggled = None;
        let mut frames: Vec<Value> = Vec::new();
        let mut error: Option<String> = None;
        let mut hold = Hold::default();
        let mut key = String::new();
        loop {
            cx.background_executor().timer(Duration::from_millis(16)).await;
            let current = stage;
            if started.elapsed().as_secs() >= 90 && error.is_none() {
                error = Some(format!("stalled at {current:?}"));
            }
            // Input sent before this frame draws, after its row.
            let mut inputs: Vec<Input> = Vec::new();
            let rows_before = frames.len();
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
                        entry["pointer"] = json!(pointer.map(xy));
                        entry["geometry"] = json!(ui.geometry.is_some());
                        entry["pending_drop"] = json!(ui.pending_drop.is_some());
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
                            if ui.geometry.is_some() || ui.pending_drop.is_some() {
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
                            hold = Hold::default();
                            record(&mut frames, index, 0, json!({}), toggled, None, &key, ui, win, cx);
                            Stage::Run(index, 1, 0)
                        }
                        Stage::Run(index, frame, quiet) => {
                            let (name, case) = CASES[index];
                            if frame >= CASE_LIMIT {
                                error = Some(if hold.released && (ui.geometry.is_some() || ui.pending_drop.is_some()) {
                                    format!("stuck: {name} still holds a drag ({}) or a drop ({}) {frame} frames on",
                                            ui.geometry.is_some(), ui.pending_drop.is_some())
                                } else {
                                    format!("{name} still moving after {frame} frames")
                                });
                                return Stage::Done;
                            }
                            // The pointer the row shows: before this frame's input, while held.
                            let pointer_before = hold.pointer.filter(|_| !hold.released);
                            let mut extra = json!({});
                            if frame == 1 {
                                // Frame 0 drew; nothing changed since. Its title is on screen.
                                let Some((at, placed)) = press_point(ui, win, &key) else {
                                    error = Some(format!("{name}: no title point to press"));
                                    return Stage::Done;
                                };
                                let mut drawn = look(ui, win, &key, Some(at));
                                drawn["placed"] = json!(placed);
                                extra["plan"] = json!({ "key": key, "at": xy(at), "drawn": drawn });
                                hold.at = Some(at);
                                inputs.push(Input::Down(at, 1));
                                hold.pointer = Some(at);
                                if case != Case::PressThenToggle {
                                    inputs.push(hold.step());
                                }
                            } else if frame == 2 {
                                // What Cmd+B (ToggleSidePanels) does, with the button held.
                                let before = look(ui, win, &key, hold.pointer);
                                ui.toggle_docks(cx);
                                toggled = Some(Instant::now());
                                extra["toggle"] = json!({ "before": before, "after": look(ui, win, &key, hold.pointer),
                                                          "drag": drag(ui, win, hold.pointer) });
                                if case == Case::DragThenToggle {
                                    inputs.push(hold.step());
                                }
                            } else if !hold.released {
                                let stepping = match case {
                                    Case::DragThenToggle => true,
                                    Case::PressThenToggle => frame >= LATE_MOVE_FRAME,
                                    Case::ReleaseMidSlide => false,
                                };
                                if case == Case::ReleaseMidSlide && frame == RELEASE_FRAME {
                                    extra["released_sliding"] = json!(ui.docks.slide.is_some());
                                    inputs.push(hold.release());
                                } else if stepping && hold.steps < STEPS {
                                    inputs.push(hold.step());
                                }
                            }
                            let still = !busy(ui)
                                && ui.pending_drop.is_none()
                                && inputs.is_empty()
                                && !frames.last().is_some_and(|last| moved(last, &state(ui, win, &key, toggled)));
                            let quiet = if still { quiet + 1 } else { 0 };
                            if !hold.released && frame > 2 && quiet >= TAIL_FRAMES {
                                extra["released_sliding"] = json!(ui.docks.slide.is_some());
                                inputs.push(hold.release());
                                record(&mut frames, index, frame, extra, toggled, pointer_before, &key, ui, win, cx);
                                return Stage::Run(index, frame + 1, 0);
                            }
                            record(&mut frames, index, frame, extra, toggled, pointer_before, &key, ui, win, cx);
                            if !hold.released || quiet < TAIL_FRAMES || ui.geometry.is_some() || ui.pending_drop.is_some() {
                                return Stage::Run(index, frame + 1, quiet);
                            }
                            if index + 1 < CASES.len() { Stage::Settle(index + 1, 0) } else { Stage::Done }
                        }
                        Stage::Done => Stage::Done,
                    }
                })
                .unwrap();
            if std::mem::discriminant(&current) != std::mem::discriminant(&stage) {
                eprintln!("dock drag toggle {stage:?}");
                save(&dir, &frames, error.as_deref());
            }
            if !inputs.is_empty() {
                let sent = send(handle, cx, &key, std::mem::take(&mut inputs));
                if let Some(row) = frames.last_mut() {
                    row["dispatch"] = sent.into();
                    // The pointer this frame draws with.
                    row["pointer_drawn"] = json!(if hold.released { None } else { hold.pointer.map(xy) });
                }
            } else if let Some(row) = frames.last_mut() {
                row["pointer_drawn"] = json!(if hold.released { None } else { hold.pointer.map(xy) });
            }
            cx.update_window(handle.into(), |_, win, cx| {
                win.refresh();
                win.draw(cx).clear(cx);
            })
            .unwrap();
            // The drag as this frame drew it. The row's own `drag` is read
            // before the frame: right after Cmd+B that view is not on
            // screen yet (the frame, or the next input, rebases it first).
            if frames.len() > rows_before {
                let pointer = if hold.released { None } else { hold.pointer };
                let drawn = handle.update(cx, |ui, win, _| drag(ui, win, pointer)).unwrap_or(Value::Null);
                if let Some(row) = frames.last_mut() {
                    row["drawn_drag"] = drawn;
                }
            }
            if stage == Stage::Done {
                save(&dir, &frames, error.as_deref());
                if let Some(error) = &error {
                    eprintln!("dock drag toggle FAILED: {error}");
                }
                cx.update(|cx| cx.quit());
                break;
            }
        }
    })
    .detach();
}
