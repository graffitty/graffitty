//! World flight trial: a real session switch (Fly Away and In) over an
//! authored 3D world whose camera travels between the two
//! sessions' places, unlike the screen-space fly_away order trial.
//!
//! Hidden window, no display link. From the switch request, the world
//! camera, the flight, weather and the camera glide read one simulated
//! clock (`bench::SimClock`, via `session_transition::frame_instant`). It
//! holds while the arrival binds and then steps 1/60 s per drawn frame, so
//! a readback never moves the animation and Fly Away and In lands exactly
//! on its 126th frame. `GRAFFITTY_TEST_WORLD_FLIGHT_CLOCK=real` keeps the
//! wall clock instead. From the switch until the live canvas has drawn for
//! `LIVE_FRAMES`, each frame is drawn through the normal session path and
//! read back offscreen, with the world camera that drew it
//! (`Preview::terminal_cameras`, the cameras the flight observes).
//!
//! Per frame, `world-flight.json` records the camera and where the departing
//! pane's rectangle belongs: projected from the departure's wall (the first
//! camera the flight saw) through this frame's camera (`world_sheet`).
//! `tests/gpui/world_flight_probe.py` colours the departing pane magenta and
//! the arriving one cyan, then judges:
//! - follow vs screen-lock: the magenta stays with its projected rectangle
//!   across at least 3 moving camera samples, not where it rested;
//! - handoff: the arrival's last flight frame and the live canvas agree.
//!
//! Per frame it also records `sim_ms` (simulated time since the request,
//! None on the wall clock) and `flight_t` (seconds the flight has flown).
//!
//! Env: `GRAFFITTY_TEST_WORLD_FLIGHT=1`, `GRAFFITTY_TEST_GRID_DIR=<evidence>`,
//! `GRAFFITTY_TEST_HOME=<arrival workspace>`, optional
//! `GRAFFITTY_TEST_WORLD_FLIGHT_CLOCK=real`; the app starts on the departure.
use super::WorkspaceTrial;
use super::graph_tab_push::{export_pane_rects, panes_ready, scenery_ready};
use crate::session_transition::{Mode, WorldCameras, WorldWall, bench};
use graffitty_scene_core::{camera_motion::Frame, world_sheet};
use gpui::*;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Frames at rest on the departure before the switch: marker drawn, follow settled.
const SETTLE_FRAMES: u32 = 30;
/// Frames of the live canvas after the flight and travel end.
const LIVE_FRAMES: u32 = 12;
/// Captures kept per run; later frames are recorded without an image.
const MAX_CAPTURES: usize = 180;
const TIMEOUT_SECS: u64 = 150;
const FRAME_INTERVAL: Duration = Duration::from_millis(8);
/// Captures while the simulated clock holds for the arrival to bind: the
/// camera rests on them, so more would only fill the disk and the cap.
const HELD_CAPTURES: usize = 4;
/// Simulated steps after the flight starts before the trial gives up: ten
/// simulated seconds, against a 2.1 s flight and travel.
const MAX_SIM_STEPS: u64 = 10 * bench::SIM_HZ;

/// The simulated clock, unless `GRAFFITTY_TEST_WORLD_FLIGHT_CLOCK=real`.
fn simulated_clock(setting: Option<&str>) -> Result<bool, String> {
    match setting {
        None | Some("simulated") => Ok(true),
        Some("real") => Ok(false),
        Some(other) => Err(format!("GRAFFITTY_TEST_WORLD_FLIGHT_CLOCK={other}: use real or simulated")),
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Stage {
    /// On the departure until its pane, scenery and travel are at rest.
    Rest(u32),
    /// The departure at rest, captured before anything is requested.
    Still,
    /// One direct draw: the departure snapshots the scene drawn before its
    /// first flight frame, and a readback would consume that scene.
    Primed,
    /// The switch is requested; frames are captured from the first flight frame.
    Fly,
    /// Flight and travel ended: the live canvas.
    Live(u32),
    Done,
}

fn frame_json(frame: Frame) -> Value {
    json!({
        "eye": frame.transform.translation.to_array(),
        "rotation": frame.transform.rotation.to_array(),
        "rect": frame.rect,
    })
}

pub(super) fn wall_json(wall: WorldWall) -> Value {
    json!({"frame": frame_json(wall.frame), "distance": wall.distance, "area": wall.area})
}

/// `rect` (window logical pixels, as captured with `wall` filling the
/// world's area) seen through `now` (camera and area this frame): its
/// projected bounds in framebuffer pixels, or None behind the eye. The same
/// map the departing chrome draws through (`SheetWarp::through`).
fn project(wall: WorldWall, now: WorldWall, rect: [f32; 4], scale: f32) -> Option<[f32; 4]> {
    world_sheet::project_rect(warp(wall, now)?, rect, crate::session_scatter::NEAR).map(|r| r.map(|v| v * scale))
}

/// `SheetWarp::through`'s matrix: window pixels as captured -> window pixels now.
fn warp(wall: WorldWall, now: WorldWall) -> Option<graffitty_scene_core::glam::Mat3> {
    let sheet = world_sheet::Wall::resting(wall.frame, wall.distance, wall.area[2] / wall.area[3].max(1.));
    world_sheet::window_warp(sheet, now.frame, wall.area, now.area)
}

/// `rect`'s corners (top-left, top-right, bottom-right, bottom-left) through
/// the same map, in framebuffer pixels: the probe fits the homography to them
/// and maps the painted content, not just the pane's bounds.
fn project_corners(wall: WorldWall, now: WorldWall, [x, y, w, h]: [f32; 4], scale: f32) -> Option<[[f32; 2]; 4]> {
    let matrix = warp(wall, now)?;
    let corners = [[x, y], [x + w, y], [x + w, y + h], [x, y + h]]
        .map(|p| world_sheet::sheet_point(matrix, p, crate::session_scatter::NEAR).map(|q| q.map(|v| v * scale)));
    Some([corners[0]?, corners[1]?, corners[2]?, corners[3]?])
}

fn cameras(ui: &crate::Desktop) -> Option<WorldCameras> {
    ui.preview.as_ref().and_then(|preview| preview.borrow().terminal_cameras())
}

fn travelling(ui: &crate::Desktop) -> bool {
    ui.preview.as_ref().is_some_and(|preview| preview.borrow().travelling())
}

fn area(ui: &crate::Desktop) -> Option<[f32; 4]> {
    ui.tab.and_then(|id| ui.state.tabs.get(&id)).map(|tab| tab.area)
}

pub(crate) fn run_world_flight(handle: WindowHandle<crate::Desktop>, cx: &mut App) {
    let dir = PathBuf::from(std::env::var_os("GRAFFITTY_TEST_GRID_DIR").expect("evidence directory"));
    if let Ok(zoom) = std::env::var("GRAFFITTY_TEST_WORLD_TAB_ZOOM") {
        let reverse = std::env::var_os("GRAFFITTY_TEST_WORLD_TAB_REVERSE").is_some();
        return run_world_tab(handle, cx, dir, zoom.parse().expect("departure zoom"), reverse);
    }
    let mut departure_zoom = std::env::var("GRAFFITTY_TEST_FLIGHT_ZOOM").ok()
        .map(|s| s.parse::<f32>().expect("departure zoom"));
    let home = std::env::var("GRAFFITTY_TEST_HOME").expect("arrival workspace ID");
    cx.spawn(async move |cx| {
        let started = Instant::now();
        let mut stage = Stage::Rest(0);
        // The departing pane in logical window pixels.
        let mut marker: Option<[f32; 4]> = None;
        // The departure's wall: the first camera seen while the flight flies
        // (`Flight::observe_world`).
        let mut wall: Option<WorldWall> = None;
        let mut requested: Option<Instant> = None;
        let mut frames: Vec<Value> = Vec::new();
        let mut captures = 0usize;
        // The departure snapshots the scene drawn before its first flight
        // frame. Every draw from `Primed` until the flight begins is direct
        // (as in the fly_away trial); a readback would consume that scene and
        // leave the departing sheet empty.
        let mut snapshotted = false;
        let mut meta = json!({});
        let simulated = simulated_clock(std::env::var("GRAFFITTY_TEST_WORLD_FLIGHT_CLOCK").ok().as_deref())
            .expect("invalid world flight clock");
        // Set before the still frame; dropped on every exit, so the wall clock returns.
        let mut clock: Option<bench::SimClock> = None;
        // The flight started: from then on every drawn frame steps the clock.
        let mut flight_started = false;
        let mut held_captures = 0usize;
        loop {
            cx.background_executor().timer(FRAME_INTERVAL).await;
            assert!(started.elapsed().as_secs() < TIMEOUT_SECS, "world flight trial stalled at {stage:?}");
            let previous = stage;
            stage = handle
                .update(cx, |ui, win, cx| -> anyhow::Result<Stage> {
                    Ok(match stage {
                        Stage::Rest(n) => {
                            if !panes_ready(ui, 1) || !scenery_ready(ui) || travelling(ui) || cameras(ui).is_none() {
                                return Ok(Stage::Rest(0));
                            }
                            if let Some(zoom) = departure_zoom.take() {
                                let size = win.viewport_size();
                                ui.zoom_workspace(zoom, point(size.width * 0.42, size.height * 0.48), win, cx);
                                return Ok(Stage::Rest(0));
                            }
                            if n < SETTLE_FRAMES {
                                return Ok(Stage::Rest(n + 1));
                            }
                            let area = area(ui).expect("departure tab area");
                            let scale = win.scale_factor();
                            let rects = export_pane_rects(ui, win, area);
                            let [rect] = rects[..] else { panic!("one departing pane, got {rects:?}") };
                            marker = Some(rect.map(|v| v / scale));
                            let size = win.viewport_size();
                            meta = json!({
                                "away": ui.workspace, "home": home, "pixels_per_point": scale,
                                "viewport": [f32::from(size.width), f32::from(size.height)],
                                "world": ui.world.path(),
                                "departing_pane": rect,
                                "rest_camera": cameras(ui).map(|c| wall_json(c.drawn)),
                            });
                            Stage::Still
                        }
                        Stage::Still => Stage::Primed,
                        Stage::Primed => {
                            ui.session_effect = Mode::FlyAwayAndIn;
                            bench::CLOCK.set(None);
                            bench::DRAWN.set(None);
                            ui.request(json!({"type": "session_switch", "name": home}))?;
                            requested = Some(Instant::now());
                            cx.notify();
                            Stage::Fly
                        }
                        Stage::Fly
                            if ui.workspace == home
                                && ui.session_flight.is_none()
                                && !travelling(ui)
                                && panes_ready(ui, 1) =>
                        {
                            Stage::Live(0)
                        }
                        Stage::Live(n) if n >= LIVE_FRAMES => Stage::Done,
                        Stage::Live(n) => Stage::Live(n + 1),
                        other => other,
                    })
                })
                .unwrap()
                .expect("world flight step");
            if previous != stage {
                eprintln!("World flight {stage:?}");
            }
            if stage == Stage::Still && simulated {
                clock = Some(bench::SimClock::start(Instant::now()));
            }
            let recording = !matches!(stage, Stage::Rest(_) | Stage::Done);
            let flying = handle.update(cx, |ui, _, _| ui.session_flight.is_some()).unwrap();
            // This draw takes the departure snapshot of the previous, direct draw.
            let departing = stage == Stage::Fly && !snapshotted && flying;
            let direct = stage == Stage::Primed || (stage == Stage::Fly && !snapshotted && !flying);
            snapshotted |= departing;
            if direct {
                cx.update(|cx| cx.global_mut::<WorkspaceTrial>().snapshot_source = true);
            }
            // The clock holds while the arrival binds: only a few of those frames keep images.
            let held = clock.is_some() && !flight_started && stage == Stage::Fly;
            let name = (recording && !direct && captures < MAX_CAPTURES && !(held && held_captures >= HELD_CAPTURES))
                .then(|| format!("frame-{:03}.png", frames.len()));
            let captured = name.is_some();
            bench::DRAWN.set(None);
            if let Some(name) = &name {
                captures += 1;
                held_captures += usize::from(held);
                let path = dir.join(name);
                cx.update(|cx| cx.global_mut::<WorkspaceTrial>().capture = Some(path));
            }
            cx.update_window(handle.into(), |_, win, cx| {
                win.refresh();
                win.draw(cx).clear(cx);
            })
            .unwrap();
            if recording {
                let record = handle
                    .update(cx, |ui, win, _| {
                        let flying = ui.session_flight.is_some();
                        let now = cameras(ui);
                        if flying && wall.is_none() {
                            wall = now.map(|c| c.drawn);
                        }
                        let scale = win.scale_factor();
                        let expected = wall.zip(now).zip(marker).and_then(|((wall, now), rect)| {
                            project(wall, now.drawn, rect, scale)
                        });
                        let corners = wall.zip(now).zip(marker).and_then(|((wall, now), rect)| {
                            project_corners(wall, now.drawn, rect, scale)
                        });
                        let live = area(ui).map(|area| export_pane_rects(ui, win, area));
                        let drawn = bench::DRAWN.get();
                        json!({
                            "index": frames.len(),
                            "image": name,
                            "ms": requested.map(|t| t.elapsed().as_secs_f64() * 1000.),
                            "stage": format!("{stage:?}"),
                            "workspace": ui.workspace,
                            "flying": flying,
                            "travelling": travelling(ui),
                            "materials": ui.preview.as_ref().map(|p| p.borrow().bench_materials()),
                            "show_live": drawn.map(|d| d.0),
                            "scenery_camera": ui.preview.as_ref().and_then(|p| p.borrow().scenery_camera()).map(wall_json),
                            "camera": now.map(|c| wall_json(c.drawn)),
                            "destination": now.and_then(|c| c.destination).map(wall_json),
                            "departure_wall": wall.map(wall_json),
                            "expected_departing": expected,
                            "expected_corners": corners,
                            "snapshot_frame": departing,
                            "direct": direct,
                            "live_panes": live,
                            "sim_ms": requested.and(clock.as_ref()).map(|c| c.seconds() * 1000.),
                            "flight_t": bench::flown(ui),
                        })
                    })
                    .unwrap();
                frames.push(record);
            }
            // Binding can finish on a draw skipped by the held-image cap.
            // Release the cap but redraw time zero before advancing in that case.
            if let Some(clock) = clock.as_mut() {
                flight_started |= handle.update(cx, |ui, _, _| bench::flown(ui).is_some()).unwrap()
                    || matches!(stage, Stage::Live(_));
                if flight_started && (!held || captured) {
                    assert!(clock.steps() < MAX_SIM_STEPS, "world flight overran {MAX_SIM_STEPS} simulated steps at {stage:?}");
                    clock.step();
                }
            }
            if stage == Stage::Done {
                drop(clock.take());
                let renderer = if cfg!(feature = "macos-wgpu") { "wgpu" } else { "metal" };
                let mut result = meta;
                result["renderer"] = json!(renderer);
                result["clock"] = json!(if simulated { format!("simulated {} Hz", bench::SIM_HZ) } else { "real".into() });
                result["frames"] = Value::Array(frames);
                std::fs::write(dir.join("world-flight.json"), serde_json::to_vec_pretty(&result).unwrap()).unwrap();
                cx.update(|cx| cx.quit());
                break;
            }
        }
    })
    .detach();
}

/// Capture a same-session switch from a zoomed tab to a resting tab.
/// Unlike a session flight, both tabs stay live and every draw can be read back.
fn run_world_tab(handle: WindowHandle<crate::Desktop>, cx: &mut App, dir: PathBuf, zoom: f32, reverse: bool) {
    use crate::session_transition::frame_instant;
    use crate::tab_transition::Mode as TabMode;

    let simulated = simulated_clock(std::env::var("GRAFFITTY_TEST_WORLD_FLIGHT_CLOCK").ok().as_deref())
        .expect("invalid world tab clock");
    cx.spawn(async move |cx| {
        let started = Instant::now();
        let mut stage = Stage::Rest(0);
        let mut frames = Vec::new();
        let mut clock = None;
        let mut requested = None;
        loop {
            cx.background_executor().timer(FRAME_INTERVAL).await;
            assert!(started.elapsed().as_secs() < TIMEOUT_SECS, "world tab stalled at {stage:?}");
            stage = handle.update(cx, |ui, win, cx| -> anyhow::Result<Stage> {
                let tabs = ui.visible_tabs().into_owned();
                let [left, right] = tabs[..] else { return Ok(Stage::Rest(0)) };
                let (from, to) = if reverse { (right, left) } else { (left, right) };
                Ok(match stage {
                    Stage::Rest(_) if ui.tab != Some(from) => {
                        ui.tab_effect = TabMode::None;
                        ui.select(Some(from))?;
                        cx.notify();
                        Stage::Rest(0)
                    }
                    Stage::Rest(0) => {
                        if !panes_ready(ui, 1) || !scenery_ready(ui) || travelling(ui) || cameras(ui).is_none() {
                            return Ok(Stage::Rest(0));
                        }
                        ui.tab_effect = TabMode::PushPull;
                        let size = win.viewport_size();
                        ui.zoom_workspace(zoom, point(size.width * 0.42, size.height * 0.48), win, cx);
                        Stage::Rest(1)
                    }
                    Stage::Rest(n) if n < SETTLE_FRAMES || ui.glide.is_some() => Stage::Rest(n + 1),
                    Stage::Rest(_) => Stage::Still,
                    Stage::Still => {
                        requested = Some(frame_instant());
                        ui.select(Some(to))?;
                        assert!(ui.departure.is_some(), "tab switch did not start Push/Pull");
                        cx.notify();
                        Stage::Fly
                    }
                    Stage::Fly if ui.tab == Some(to) && ui.departure.is_none() && ui.glide.is_none()
                        && !travelling(ui) && panes_ready(ui, 1) => Stage::Live(0),
                    Stage::Live(n) if n >= LIVE_FRAMES => Stage::Done,
                    Stage::Live(n) => Stage::Live(n + 1),
                    other => other,
                })
            }).unwrap().expect("world tab step");
            if stage == Stage::Done {
                break;
            }
            if stage == Stage::Still && simulated {
                clock = Some(bench::SimClock::start(Instant::now()));
            }
            let recording = !matches!(stage, Stage::Rest(_));
            let image = format!("tab-{:03}.png", frames.len());
            if recording {
                assert!(frames.len() < MAX_CAPTURES, "world tab exceeded capture budget at {stage:?}");
                cx.update(|cx| cx.global_mut::<WorkspaceTrial>().capture = Some(dir.join(&image)));
            }
            let before_draw = frame_instant();
            cx.update_window(handle.into(), |_, win, cx| {
                win.refresh();
                win.draw(cx).clear(cx);
            }).unwrap();
            if recording {
                let record = handle.update(cx, |ui, win, _| {
                    let transition = ui.departure.as_ref();
                    let preview = ui.preview.as_ref().expect("world preview").borrow();
                    json!({
                        "image": image, "stage": format!("{stage:?}"), "tab": ui.tab, "workspace": ui.workspace,
                        "ms": requested.map(|t| before_draw.saturating_duration_since(t).as_secs_f64() * 1000.),
                        "phase": transition.map(|d| d.phase_at(before_draw)),
                        "waiting": transition.is_some_and(|d| d.waiting()),
                        "ready": panes_ready(ui, 1),
                        "camera": wall_json(preview.scenery_camera().expect("world camera")),
                        "follow": preview.bench_follow(),
                        "materials": preview.bench_materials(),
                        "live_panes": area(ui).map(|a| export_pane_rects(ui, win, a)),
                    })
                }).unwrap();
                frames.push(record);
                if requested.is_some() && let Some(clock) = clock.as_mut() {
                    clock.step();
                }
            }
        }
        let result = json!({
            "zoom": zoom, "reverse": reverse, "simulated": simulated, "frames": frames,
        });
        std::fs::write(dir.join("world-tab.json"), serde_json::to_vec_pretty(&result).unwrap()).unwrap();
        cx.update(|cx| cx.quit());
    }).detach();
}

#[cfg(test)]
mod tests {
    use super::{HELD_CAPTURES, LIVE_FRAMES, MAX_CAPTURES, MAX_SIM_STEPS, bench, project, project_corners, simulated_clock};
    use crate::session_transition::WorldWall;
    use graffitty_scene_core::{Pose, camera_motion::Frame, glam::Vec3};

    const FULL: [f32; 4] = [0., 0., 800., 500.];

    fn wall(eye: Vec3, area: [f32; 4]) -> WorldWall {
        let half = 0.5;
        let frame = Frame { transform: Pose::from_translation(eye).looking_to(Vec3::NEG_Z, Vec3::Y), rect: [-half, -half, 2. * half, 2. * half] };
        WorldWall { frame, distance: 10., area }
    }

    fn near(got: [f32; 4], want: [f32; 4]) {
        for (a, b) in got.iter().zip(want) {
            assert!((a - b).abs() < 0.5, "{got:?} vs {want:?}");
        }
    }

    #[test]
    fn the_resting_camera_sees_the_pane_where_it_was() {
        let rest = wall(Vec3::ZERO, FULL);
        near(project(rest, rest, [100., 50., 200., 100.], 2.).unwrap(), [200., 100., 400., 200.]);
        // A world drawn into part of the window, off its centre.
        let part = wall(Vec3::ZERO, [100., 40., 600., 400.]);
        near(project(part, part, [150., 90., 200., 100.], 1.).unwrap(), [150., 90., 200., 100.]);
    }

    #[test]
    fn the_world_area_moving_carries_the_pane() {
        let then = wall(Vec3::ZERO, [100., 40., 600., 400.]);
        let now = wall(Vec3::ZERO, [130., 20., 600., 400.]);
        near(project(then, now, [150., 90., 200., 100.], 1.).unwrap(), [180., 70., 200., 100.]);
    }

    #[test]
    fn the_corners_bound_the_projected_rect() {
        let rest = wall(Vec3::ZERO, FULL);
        let now = wall(Vec3::new(0.5, 0.2, 1.), FULL);
        let rect = [300., 200., 200., 100.];
        let bounds = project(rest, now, rect, 2.).unwrap();
        let corners = project_corners(rest, now, rect, 2.).unwrap();
        let [mut lo, mut hi] = [[f32::INFINITY; 2], [f32::NEG_INFINITY; 2]];
        for [x, y] in corners {
            lo = [lo[0].min(x), lo[1].min(y)];
            hi = [hi[0].max(x), hi[1].max(y)];
        }
        near([lo[0], lo[1], hi[0] - lo[0], hi[1] - lo[1]], bounds);
    }

    #[test]
    fn the_clock_is_simulated_unless_real_is_asked_for() {
        assert_eq!(simulated_clock(None), Ok(true));
        assert_eq!(simulated_clock(Some("simulated")), Ok(true));
        assert_eq!(simulated_clock(Some("real")), Ok(false));
        assert!(simulated_clock(Some("wall")).is_err());
    }

    #[test]
    fn a_simulated_flight_fits_the_capture_cap_and_the_step_bound() {
        // Rest, the held bind, every flight step to landing, then the live canvas.
        let flight = bench::landing_steps() as usize;
        assert_eq!(flight, 126);
        assert!(1 + HELD_CAPTURES + flight + LIVE_FRAMES as usize + 2 <= MAX_CAPTURES);
        assert!(bench::landing_steps() + u64::from(LIVE_FRAMES) + 2 < MAX_SIM_STEPS);
    }

    #[test]
    fn a_camera_moving_right_moves_the_pane_left() {
        let rest = wall(Vec3::ZERO, FULL);
        let before = project(rest, rest, [300., 200., 200., 100.], 1.).unwrap();
        let moved = project(rest, wall(Vec3::new(1., 0., 0.), FULL), [300., 200., 200., 100.], 1.).unwrap();
        assert!(moved[0] < before[0] - 10., "rest {before:?}, moved {moved:?}");
    }
}
