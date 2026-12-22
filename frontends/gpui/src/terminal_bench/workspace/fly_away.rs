//! Fly Away order trial: the arriving graph draws sharp over its blurred
//! selection glow and under the panes, as Godot's TabTransition2D does.
//!
//! Hidden window, no display link: the flight clock is pinned and each frame
//! is drawn on demand and read back offscreen (`Offscreen`). Diagnostic frames
//! hide the lifted outlines or the sharp graph, or force the depth blur off.
//! `tests/gpui/fly_away_order.py` prepares Beta (two panes, one wire) and
//! checks the PNGs and `fly-away-order.json`.
use super::{WorkspaceTrial, pin_resources};
use crate::session_transition::{ArrivalZoom, Mode, bench};
use graffitty_protocol::pane_id;
use gpui::*;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Flight seconds: mid-arrival (blur 3 px, opacity 0.5) and nearly landed
/// (opaque and unblurred, so the top layer decides each pixel).
const MOMENTS: [(&str, f32); 2] = [("mid", 0.08 + 0.42 * 0.5), ("land", 0.08 + 0.42 * 0.97)];
/// Shown lifted layers: outlines, graph.
const LAYERS: [(&str, [bool; 2]); 4] =
    [("full", [true, true]), ("outlines", [true, false]), ("graph", [false, true]), ("neither", [false, false])];
/// Wall-clock frames for the session camera glide (0.5 s) and late snapshots to settle.
const SETTLE_FRAMES: u32 = 60;

struct Shot {
    name: String,
    clock: f32,
    blur: Option<f32>,
    layers: [bool; 2],
}

fn shots() -> Vec<Shot> {
    let mut shots = Vec::new();
    for (moment, clock) in MOMENTS {
        // Mid-arrival repeats with the blur forced off: the graph must not change.
        let blurs: &[(&str, Option<f32>)] = if moment == "mid" { &[("", None), ("-noblur", Some(0.))] } else { &[("", None)] };
        for &(suffix, blur) in blurs {
            for (layer, layers) in LAYERS {
                shots.push(Shot { name: format!("{moment}{suffix}-{layer}"), clock, blur, layers });
            }
        }
    }
    shots
}

fn zoom_json(zoom: Option<ArrivalZoom>) -> Value {
    zoom.map_or(Value::Null, |z| json!({"ratio": z.ratio, "opacity": z.opacity, "blur": z.blur}))
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Stage {
    /// Beta is shown: register both panes as agents.
    Agents,
    /// Wire the left pane to the right one.
    Connect,
    /// Leave for Alpha without an effect.
    Away,
    /// Return to Beta with Fly Away and a pinned clock.
    Back(u32),
    Settle(u32),
    Capture(usize),
    Done,
}

fn ready(ui: &crate::Desktop) -> bool {
    !ui.subscribed.is_empty() && ui.subscribed.iter().all(|id| ui.frames.contains_key(&id.0))
}

pub(crate) fn run_fly_away_order(handle: WindowHandle<crate::Desktop>, cx: &mut App) {
    if std::env::var_os("GRAFFITTY_TEST_INTERRUPT_DRAG").is_some() {
        return super::interrupt_drag::run(handle, cx);
    }
    let dir = PathBuf::from(std::env::var_os("GRAFFITTY_TEST_GRID_DIR").expect("evidence directory"));
    let home = std::env::var("GRAFFITTY_TEST_HOME").expect("arrival workspace ID");
    let away = std::env::var("GRAFFITTY_TEST_AWAY").expect("departure workspace ID");
    let shots = shots();
    cx.spawn(async move |cx| {
        let started = Instant::now();
        let mut stage = Stage::Agents;
        let mut record = serde_json::Map::new();
        loop {
            cx.background_executor().timer(Duration::from_millis(16)).await;
            assert!(started.elapsed().as_secs() < 90, "Fly Away order trial stalled at {stage:?}");
            let capture = if let Stage::Capture(i) = stage { Some(&shots[i]) } else { None };
            let previous = std::mem::discriminant(&stage);
            stage = handle
                .update(cx, |ui, win, cx| -> anyhow::Result<Stage> {
                    if ready(ui) && pin_resources(ui) {
                        cx.notify();
                    }
                    let graph = ui.connection.client.graph();
                    let agents = graph.map_or(0, |g| g.nodes.iter().filter(|n| n.builtin()).count());
                    let edges = graph.map_or(0, |g| g.edges.len());
                    Ok(match stage {
                        Stage::Agents if ui.workspace == home && ready(ui) && ui.frames.len() == 2 => {
                            for id in ui.frames.keys().copied().collect::<Vec<_>>() {
                                ui.request(json!({"type":"rpc","session":id,"method":"agent.event",
                                    "params":{"provider":"codex","event":"SessionStart","session_id":format!("order-{id}")}}))?;
                            }
                            Stage::Connect
                        }
                        Stage::Connect if agents == 2 => {
                            let mut ids: Vec<_> = ui.frames.keys().map(|id| pane_id::address(*id)).collect();
                            ids.sort_by(|a, b| ui.pane_rects[a][0].total_cmp(&ui.pane_rects[b][0]));
                            ui.graph_edit("graph.connect", json!({"from":ids[0],"to":ids[1],"from_port":"send","to_port":"in"}))?;
                            ui.graph.open = true;
                            Stage::Away
                        }
                        Stage::Away if edges == 1 && ui.graph.pending_edits.is_empty() => {
                            ui.session_effect = Mode::None;
                            ui.request(json!({"type":"session_switch","name":away}))?;
                            Stage::Back(0)
                        }
                        Stage::Back(n) if ui.workspace == away && ready(ui) => {
                            if n < SETTLE_FRAMES {
                                Stage::Back(n + 1)
                            } else {
                                ui.session_effect = Mode::FlyAway;
                                bench::CLOCK.set(Some(shots[0].clock));
                                bench::DRAWN.set(None);
                                ui.request(json!({"type":"session_switch","name":home}))?;
                                Stage::Settle(0)
                            }
                        }
                        Stage::Settle(n) if ui.workspace == home && bench::DRAWN.get().is_some_and(|d| d.0) => {
                            // Main View hides the boundary and selection glow. Move
                            // the live camera after the session switch has settled.
                            if n == SETTLE_FRAMES {
                                let size = win.viewport_size();
                                // The clock is pinned mid-flight. Real input is blocked
                                // until landing, so set up Overview outside that guard.
                                let flight = ui.session_flight.take().expect("pinned arrival");
                                let before = ui.navigation;
                                ui.zoom_workspace(0.75, gpui::point(size.width / 2., size.height / 2.), win, cx);
                                ui.session_flight = Some(flight);
                                assert_ne!(ui.navigation, before, "fixture needs a zoomed-out view");
                            }
                            if n < SETTLE_FRAMES + 30 { Stage::Settle(n + 1) } else { Stage::Capture(0) }
                        }
                        other => other,
                    })
                })
                .unwrap()
                .expect("Fly Away order trial step");
            if previous != std::mem::discriminant(&stage) { eprintln!("Fly Away {stage:?}"); }
            if let (Some(shot), Stage::Capture(_)) = (capture, stage) {
                bench::CLOCK.set(Some(shot.clock));
                bench::BLUR.set(shot.blur);
                bench::LAYERS.set(shot.layers);
                // A frame that skips the arrival must not inherit the last shot's record.
                bench::DRAWN.set(None);
                cx.update(|cx| cx.global_mut::<WorkspaceTrial>().capture = Some(dir.join(format!("{}.png", shot.name))));
            }
            cx.update_window(handle.into(), |_, win, cx| {
                win.refresh();
                win.draw(cx).clear(cx);
            })
            .unwrap();
            if let (Some(shot), Stage::Capture(i)) = (capture, stage) {
                let (show_live, outlines, graph) = bench::DRAWN.get().expect("arrival frame drawn");
                record.insert(shot.name.clone(), json!({
                    "clock": shot.clock, "show_live": show_live, "layers": shot.layers,
                    "outlines": zoom_json(outlines), "graph": zoom_json(graph),
                }));
                stage = if i + 1 < shots.len() { Stage::Capture(i + 1) } else { Stage::Done };
            }
            if stage == Stage::Done {
                bench::LAYERS.set([true; 2]);
                bench::BLUR.set(None);
                // Interrupt the real live zoom while the departing letters still
                // cover the same rectangle. Readback would consume the source.
                bench::CLOCK.set(Some(MOMENTS[0].1));
                cx.update(|cx| cx.global_mut::<WorkspaceTrial>().snapshot_source = true);
                cx.update_window(handle.into(), |_, win, cx| {
                    win.refresh();
                    win.draw(cx).clear(cx);
                }).unwrap();
                handle.update(cx, |ui, _, _| bench::interrupt_zoom(ui)).unwrap();
                cx.update_window(handle.into(), |_, win, cx| {
                    win.refresh();
                    win.draw(cx).clear(cx);
                }).unwrap();
                let kept_zoomed = bench::KEPT_ZOOMED.get();
                assert!(kept_zoomed > 0, "interruption lost every full-window zoom layer");
                // Compare the same camera before and after the departure is
                // captured. At clock zero nothing has moved or faded yet.
                handle.update(cx, |ui, _, _| {
                    ui.session_flight = None;
                    ui.glide = None;
                }).unwrap();
                // The real lens and strip layout still advance on wall time.
                // Let them settle before freezing the departure clock.
                for _ in 0..SETTLE_FRAMES {
                    cx.background_executor().timer(Duration::from_millis(16)).await;
                    cx.update_window(handle.into(), |_, win, cx| {
                        win.refresh();
                        win.draw(cx).clear(cx);
                    }).unwrap();
                }
                bench::CLOCK.set(Some(0.));
                for name in ["live", "departure", "cached", "first-motion"] {
                    if name == "first-motion" {
                        bench::CLOCK.set(Some(1. / 120.));
                    }
                    if name == "departure" {
                        // Readback consumes the scene. Draw directly once so the
                        // departure can snapshot the live workspace primitives.
                        cx.update(|cx| cx.global_mut::<WorkspaceTrial>().snapshot_source = true);
                        cx.update_window(handle.into(), |_, win, cx| {
                            win.refresh();
                            win.draw(cx).clear(cx);
                        }).unwrap();
                        handle.update(cx, |ui, _, _| {
                            ui.session_effect = if ui.world.path() == "flat-3d" {
                                Mode::FlyAwayAndIn
                            } else {
                                Mode::FlyAway
                            };
                            ui.begin_session_flight("color-probe", false);
                        }).unwrap();
                    }
                    let path = dir.join(format!("color-{name}.png"));
                    cx.update(|cx| cx.global_mut::<WorkspaceTrial>().capture = Some(path));
                    cx.update_window(handle.into(), |_, win, cx| {
                        win.refresh();
                        win.draw(cx).clear(cx);
                    }).unwrap();
                }
                handle.update(cx, |ui, win, _| bench::prepare_interrupt(ui, win)).unwrap();
                for (name, visible) in [("outlined", true), ("plain", false)] {
                    bench::LAYERS.set([visible, false]);
                    let path = dir.join(format!("approach-{name}.png"));
                    cx.update(|cx| cx.global_mut::<WorkspaceTrial>().capture = Some(path));
                    cx.update_window(handle.into(), |_, win, cx| {
                        win.refresh();
                        win.draw(cx).clear(cx);
                    }).unwrap();
                }
                bench::LAYERS.set([true; 2]);
                handle.update(cx, |ui, win, _| bench::interrupt(ui, win)).unwrap();
                // At 400 ms the retired graph is gone and the next arrival has
                // not begun. Isolate the graph and the outline ink separately.
                for millis in [0, 50, 250, 400] {
                    bench::CLOCK.set(Some(millis as f32 / 1000.));
                    for (layer, visible) in [("full", [true, true]), ("hidden", [true, false]), ("plain", [false, false])] {
                        bench::LAYERS.set(visible);
                        let path = dir.join(format!("retire-{millis}-{layer}.png"));
                        cx.update(|cx| cx.global_mut::<WorkspaceTrial>().capture = Some(path));
                        cx.update_window(handle.into(), |_, win, cx| {
                            win.refresh();
                            win.draw(cx).clear(cx);
                        }).unwrap();
                    }
                }
                bench::LAYERS.set([true; 2]);
                // Finish the interrupted flight on either side of the exact
                // handoff. The same stationary Beta prompt must occupy both.
                let capture_handoff = |cx: &mut gpui::AsyncApp, prefix: &str| {
                    let mut frames = vec![("assembled".to_owned(), -0.0001), ("live".to_owned(), 0.0001)];
                    if prefix == "handoff" {
                        // Isolate graph ink at the same pose before releasing the snapshot.
                        frames.insert(0, ("hidden".to_owned(), -0.0001));
                        frames.extend((1..=6).map(|i| (format!("live-{i}"), i as f32 / 60.)));
                    }
                    for (name, delta) in frames {
                        bench::LAYERS.set([true, name != "hidden"]);
                        let seconds = bench::landing_clock() + delta;
                        bench::CLOCK.set(Some(seconds));
                        if prefix == "resized" {
                            handle.update(cx, |ui, _, _| bench::seek_landing(ui, seconds)).unwrap();
                        }
                        let path = dir.join(format!("{prefix}-{name}.png"));
                        cx.update(|cx| cx.global_mut::<WorkspaceTrial>().capture = Some(path));
                        cx.update_window(handle.into(), |_, win, cx| {
                            win.refresh();
                            win.draw(cx).clear(cx);
                        }).unwrap();
                        handle.update(cx, |ui, _, _| {
                            if delta < 0. {
                                assert!(bench::has_snapshot(ui), "missing landing snapshot");
                            } else {
                                assert!(ui.session_flight.is_none(), "flight retained at {name}");
                            }
                        }).unwrap();
                    }
                };
                capture_handoff(cx, "handoff");
                // Switch to a real, previously narrow PTY while it is producing output.
                // Hold the flight clock at zero, leaving the server and layout clocks live.
                let mut resized = Value::Null;
                if let Ok(target) = std::env::var("GRAFFITTY_TEST_NARROW") {
                    let row = |f: &graffitty_protocol::Frame, index: usize| -> String {
                        f.lines[index].iter().map(|c| c.2.as_str()).collect::<String>().trim().to_owned()
                    };
                    bench::FIRST_READY.set(None);
                    bench::GRACE_MS.set(None);
                    bench::CLOCK.set(Some(0.));
                    handle.update(cx, |ui, _, _| {
                        ui.session_effect = Mode::FlyAwayAndIn;
                        ui.request(json!({"type": "session_switch", "name": target})).unwrap();
                    }).unwrap();
                    let start = Instant::now();
                    loop {
                        cx.background_executor().timer(Duration::from_millis(16)).await;
                        cx.update_window(handle.into(), |_, win, cx| {
                            win.refresh();
                            win.draw(cx).clear(cx);
                        }).unwrap();
                        let seen = handle.update(cx, |ui, _, _| {
                            ui.workspace == target && bench::captured_grid(ui).is_some()
                        }).unwrap();
                        if seen { break; }
                        assert!(start.elapsed().as_secs() < 5, "no resized arrival captured");
                    }
                    let before = handle.update(cx, |ui, _, _| {
                        let (_, frame) = bench::captured_grid(ui).unwrap();
                        [row(frame, 0), row(frame, 2)]
                    }).unwrap();
                    cx.background_executor().timer(Duration::from_millis(500)).await;
                    // Start the incoming ink after the slow resize handler has run.
                    bench::CLOCK.set(Some(0.60));
                    cx.update_window(handle.into(), |_, win, cx| {
                        win.refresh();
                        win.draw(cx).clear(cx);
                    }).unwrap();
                    let first_tick = handle.update(cx, |ui, _, _| {
                        row(bench::captured_grid(ui).unwrap().1, 2)
                    }).unwrap();
                    // Once visible the letters must remain fixed as the live counter advances.
                    cx.background_executor().timer(Duration::from_millis(500)).await;
                    bench::CLOCK.set(Some(0.70));
                    cx.update_window(handle.into(), |_, win, cx| {
                        win.refresh();
                        win.draw(cx).clear(cx);
                    }).unwrap();
                    resized = handle.update(cx, |ui, _, _| {
                        let (id, frame) = bench::captured_grid(ui).expect("lost resized flight");
                        let live = ui.frames.get(&id).expect("missing live PTY");
                        json!({"before": before, "first_tick": first_tick, "grace_ms": bench::GRACE_MS.get(),
                            "initial": [row(frame, 1), row(live, 1)],
                            "alternate": ui.mirrors[&id].full_screen(), "resizes": ui.mirrors[&id].resizes(),
                            "captured": [frame.columns, frame.rows], "live": [live.columns, live.rows],
                            "labels": [row(frame, 0), row(live, 0)], "ticks": [row(frame, 2), row(live, 2)]})
                    }).unwrap();
                    capture_handoff(cx, "resized");
                    bench::SIM_NOW.set(None);
                }
                bench::CLOCK.set(None);
                let renderer = if cfg!(feature = "macos-wgpu") { "wgpu" } else { "metal" };
                let result = json!({"resized": resized, "renderer": renderer, "shots": record, "kept_zoomed": kept_zoomed});
                std::fs::write(dir.join("fly-away-order.json"), serde_json::to_vec_pretty(&result).unwrap()).unwrap();
                cx.update(|cx| cx.quit());
                break;
            }
        }
    })
    .detach();
}
