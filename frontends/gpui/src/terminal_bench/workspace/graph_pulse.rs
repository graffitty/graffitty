//! Graph pulse capture: one message delivery on a real graph wire, captured
//! at fixed ages, with its painted window and PNG positions.
//!
//! Developer-only (`terminal-bench` feature, macOS, `--bench-workspace`).
//! Hidden window, hidden GPU canvas (`WorkspaceTrial`), no socket API and no
//! provider. The pulse comes from the client's delivery handling: the trial
//! hands `Desktop::observe_graph` (what an `Event::Topology` calls) the
//! server's latest graph snapshot plus one journal row, as the delivery
//! worker records it after handing a message to its receiver. `Flow::update`
//! classifies that status and starts the pulse.
//!
//! Synthetic: the journal row (no `agent.event` or `graph.ack` reaches the
//! server), its delivery over the socket, and the frame clock (see below).
//!
//! Env (opt-in, on the `graph_tab_push_bench.py` workspace):
//! - `GRAFFITTY_TEST_GRAPH_PULSE=1`
//! - `GRAFFITTY_TEST_GRAPH_PULSE_STATUS` (default `sent to receiver`): the
//!   recorded status, one of `DELIVERED`.
//! - `GRAFFITTY_TEST_GRID_DIR=<evidence>`: receives `pulse-base.png`,
//!   `pulse-<age>s.png` for each of `AGES`, and `pulse.json`.
//! - `GRAFFITTY_TEST_PANES` (default 12), `GRAFFITTY_TEST_EDGES` (required),
//!   `GRAFFITTY_TEST_GRAPH_ZOOM` (optional): as for the Push/Pull trial.
//!
//! The pulse rides the graph tab's first wire by key. Its age is set before
//! each captured draw, and the draw's own `tick_graph_flow` adds the clamped
//! frame step `STEP` (its `dt` is capped at 0.1 s). Stage the elapsed time
//! immediately before each capture so display-link ticks cannot shorten it. After
//! every draw the trial checks the age it painted at. Any other draw in
//! between would show up as a different age and fail the run.
//!
//! Every age is shorter than the shortest traversal (1.2 s), so each capture
//! shows the pulse travelling. `pulse.json` records, per capture, the boxes
//! this frame added to the painted graph's marker bounds
//! (`chrome_excluded_bounds`) over the pulse-free `pulse-base.png`: centres
//! in window points and in PNG pixels (window points × `pixels_per_point`).
//! A trail pulse adds up to four dot boxes (head first). An icon pulse adds one.
use super::graph_tab_push::{fit_zoom, panes_ready, reset_frame_counters, scenery_ready};
use super::{WorkspaceTrial, pin_resources};
use crate::tab_transition::Mode;
use gpui::*;
use graffitty_protocol::graph::Edge;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub(super) const ENV: &str = "GRAFFITTY_TEST_GRAPH_PULSE";
/// Pulse ages captured, in seconds. All below `pulse_duration`'s 1.2 s floor.
pub(super) const AGES: [f32; 3] = [0.3, 0.6, 0.9];
/// The step `tick_graph_flow` adds when at least 0.1 s passed since its last tick.
const STEP: f32 = 0.1;
/// Simulated elapsed time comfortably above `STEP`.
const CAPTURE_GAP: Duration = Duration::from_millis(150);
const FRAME_INTERVAL: Duration = Duration::from_millis(8);
const SETTLE_FRAMES: u32 = 15;
const TIMEOUT: Duration = Duration::from_secs(120);
const EVENT_ID: &str = "bench:pulse";
const STATUS_ENV: &str = "GRAFFITTY_TEST_GRAPH_PULSE_STATUS";
/// Journal statuses (not pending) the server records once a message reaches
/// its receiver: Claude and agent-inbox hand-off, direct Codex acceptance
/// and a conversation receipt. Each starts one travelling pulse.
pub(super) const DELIVERED: [&str; 3] = ["sent to receiver", "delivered to Codex", "received in conversation"];
/// The receipt status: its pulse carries a checkmark after arriving.
const RECEIPT: &str = "received in conversation";

/// `graph` with one more journal row: the delivery worker's record that
/// `EVENT_ID` crossed `edge` with `status` (the server's row form).
pub(super) fn delivered(graph: &Value, edge: &Edge, status: &str) -> Value {
    let mut graph = graph.clone();
    let row = json!({
        "event_id": EVENT_ID, "source": edge.from, "target": edge.to,
        "source_port": edge.from_port, "target_port": edge.to_port,
        "edge": edge.key(), "edge_revision": edge.revision, "run_id": "bench", "kind": "message",
        "queued_at": 0., "transitions": [], "status": status, "pending": false,
    });
    match graph["journal"]["events"].as_array_mut() {
        Some(events) => events.push(row),
        None => graph["journal"]["events"] = json!([row]),
    }
    graph
}

/// The age to set before a draw so that the draw paints at `target`.
pub(super) fn staged_age(target: f32) -> f32 {
    target - STEP
}

/// The age a draw of a pulse staged at `staged` paints at: `Flow::advance`
/// adds the clamped step, which is `STEP` after a full `CAPTURE_GAP`.
pub(super) fn painted_age(staged: f32) -> f32 {
    staged + STEP
}

pub(super) fn image_name(age: Option<f32>) -> String {
    age.map_or_else(|| "pulse-base.png".to_owned(), |age| format!("pulse-{age:.1}s.png"))
}

/// Boxes in `frame` with no box in `base` at the same place (within 0.5 pt).
pub(super) fn added_boxes(base: &[[f32; 4]], frame: &[[f32; 4]]) -> Vec<[f32; 4]> {
    let same = |a: &[f32; 4], b: &[f32; 4]| a.iter().zip(b).all(|(a, b)| (a - b).abs() <= 0.5);
    frame.iter().filter(|b| !base.iter().any(|a| same(a, b))).copied().collect()
}

/// The diagram origin: the one offset (within 0.01 pt) that maps a local
/// socket centre of the wire's source and one of its target onto their
/// window positions.
pub(super) fn diagram_origin(
    from: [f32; 2],
    from_locals: &[[f32; 2]],
    to: [f32; 2],
    to_locals: &[[f32; 2]],
) -> Option<[f32; 2]> {
    let offsets = |at: [f32; 2], locals: &[[f32; 2]]| -> Vec<[f32; 2]> {
        locals.iter().map(|l| [at[0] - l[0], at[1] - l[1]]).collect()
    };
    let (a, b) = (offsets(from, from_locals), offsets(to, to_locals));
    let mut found = a.into_iter().filter(|o| b.iter().any(|p| (o[0] - p[0]).abs() <= 0.01 && (o[1] - p[1]).abs() <= 0.01));
    let origin = found.next()?;
    found.all(|o| (o[0] - origin[0]).abs() <= 0.01 && (o[1] - origin[1]).abs() <= 0.01).then_some(origin)
}

/// The wire the pulse rides: the graph tab's first edge by key.
fn pulse_edge(ui: &crate::Desktop) -> Option<Edge> {
    let graph = ui.connection.client.graph()?;
    graph.edges.iter().filter(|e| e.revision.is_some()).min_by_key(|e| e.key()).cloned()
}

/// Run the delivery through the client's topology handling, and check it
/// started exactly the one pulse a delivery starts.
fn deliver(ui: &mut crate::Desktop, edge: &Edge, status: &str) -> Value {
    let latest = ui.graph.live.raw.clone();
    assert!(latest["edges"].is_array(), "the server's graph snapshot has arrived");
    // A view's first snapshot imports history silently: make sure it was seen.
    ui.observe_graph(&latest);
    assert!(ui.graph.live.flow.pulses.is_empty(), "the latest snapshot starts no pulse of its own");
    ui.observe_graph(&delivered(&latest, edge, status));
    let flow = &ui.graph.live.flow;
    let [pulse] = &flow.pulses[..] else {
        panic!("the delivery started {} pulses, not one", flow.pulses.len())
    };
    assert_eq!((pulse.event_id.as_str(), pulse.edge.as_str()), (EVENT_ID, edge.key().as_str()));
    assert_eq!(Some(pulse.edge_revision), edge.revision);
    assert!(!pulse.failed && pulse.age == 0., "a fresh, travelling pulse");
    assert_eq!(pulse.confirmed, status == RECEIPT);
    assert!(flow.waiting.is_empty(), "a delivered row leaves nothing waiting");
    json!({
        "via": "Desktop::observe_graph", "status": status, "event_id": EVENT_ID,
        "edge": edge.key(), "edge_revision": edge.revision, "confirmed": pulse.confirmed,
    })
}

/// The painted graph's marker boxes, diagram-local.
fn marker_boxes(ui: &crate::Desktop) -> Vec<[f32; 4]> {
    ui.painted_graph.chrome_excluded_bounds([0., 0.])
}

/// Where the diagram's origin is in window points, before the wall projection.
fn find_origin(ui: &crate::Desktop, win: &Window, edge: &Edge) -> Option<[f32; 2]> {
    let tab = ui.tab?;
    let area = ui.state.tabs.get(&tab)?.area;
    let (sockets, _, _) = ui.port_probe(tab, area, ui.sheet_projection(win, area));
    let locals = |node: &str, output: bool| -> Vec<[f32; 2]> {
        sockets.iter().filter(|s| s.0 == node && s.1 == output).map(|s| s.2).collect()
    };
    let at = |node: &str, port: &str, output: bool| {
        ui.graph_socket_position(win, node, port, output).map(|p| [f32::from(p.x), f32::from(p.y)])
    };
    diagram_origin(
        at(&edge.from, &edge.from_port, true)?,
        &locals(&edge.from, true),
        at(&edge.to, &edge.to_port, false)?,
        &locals(&edge.to, false),
    )
}

/// One added box as window points and PNG pixels (through the Flat 3D wall).
fn placed(ui: &crate::Desktop, win: &Window, origin: [f32; 2], b: [f32; 4]) -> Value {
    let local = [b[0] + b[2] / 2., b[1] + b[3] / 2.];
    let at = Bounds::new(point(px(origin[0] + local[0]), px(origin[1] + local[1])), size(px(0.), px(0.)));
    let at = ui.project_wall_bounds(at).origin;
    let window = [f32::from(at.x), f32::from(at.y)];
    let scale = win.scale_factor();
    json!({
        "local": local, "radius": b[2] / 2., "window": window,
        "pixel": [(window[0] * scale).round(), (window[1] * scale).round()],
    })
}

#[derive(Default)]
struct Run {
    /// The journal status the delivery records, one of `DELIVERED`.
    status: String,
    /// What the delivery handling started, for the report.
    delivery: Option<Value>,
    tab: Option<u64>,
    settled: u32,
    /// Marker boxes of the pulse-free base capture.
    base: Option<Vec<[f32; 4]>>,
    /// The pulse has drawn once at age 0 (its clock and duration are set).
    warmed: bool,
    /// Next index into `AGES`.
    next: usize,
    /// The age the pending capture must paint at.
    expected: Option<f32>,
    origin: Option<[f32; 2]>,
    shots: Vec<Value>,
}

/// What the next draw is.
enum Step {
    /// Not ready yet: draw and look again.
    Wait,
    /// Draw, and capture `image_name(age)`.
    Capture(Option<f32>),
    /// Draw once with the delivered pulse at age 0.
    Warm,
    Done,
}

impl Run {
    fn prepare(
        &mut self,
        ui: &mut crate::Desktop,
        win: &mut Window,
        cx: &mut Context<crate::Desktop>,
        panes: usize,
        edges: usize,
        zoom: f32,
    ) -> anyhow::Result<Step> {
        let tab = match self.tab {
            Some(tab) => tab,
            None => {
                let found = ui.visible_tabs().iter().copied().find(|tab| {
                    ui.state.layout.tabs.get(tab).is_some_and(|l| l.windows.len() == panes)
                });
                let Some(tab) = found else { return Ok(Step::Wait) };
                *self.tab.insert(tab)
            }
        };
        if ui.tab != Some(tab) {
            ui.tab_effect = Mode::None;
            ui.select(Some(tab))?;
            cx.notify();
            return Ok(Step::Wait);
        }
        if pin_resources(ui) {
            cx.notify();
        }
        let server_edges = ui.connection.client.graph().map_or(0, |g| g.edges.len());
        if !panes_ready(ui, panes) || server_edges != edges || !ui.graph.pending_edits.is_empty() || !scenery_ready(ui) {
            return Ok(Step::Wait);
        }
        let Some(area) = ui.state.tabs.get(&tab).map(|t| t.area) else { return Ok(Step::Wait) };
        let scale = ui.sheet_projection(win, area).0;
        if (zoom - scale).abs() > 0.0001 {
            let center = point(win.viewport_size().width / 2., win.viewport_size().height / 2.);
            ui.zoom_workspace(zoom / scale, center, win, cx);
            self.settled = 0;
            return Ok(Step::Wait);
        }
        if self.settled < SETTLE_FRAMES {
            self.settled += 1;
            return Ok(Step::Wait);
        }
        let edge = pulse_edge(ui).expect("the graph tab has a wire");
        if self.base.is_none() {
            let flow = &ui.graph.live.flow;
            assert!(flow.pulses.is_empty() && flow.waiting.is_empty(), "the base capture shows no message markers");
            return Ok(Step::Capture(None));
        }
        if !self.warmed {
            self.delivery = Some(deliver(ui, &edge, &self.status));
            self.warmed = true;
            cx.notify();
            return Ok(Step::Warm);
        }
        ui.stage_graph_tick(CAPTURE_GAP);
        let flow = &mut ui.graph.live.flow;
        let Some(&age) = AGES.get(self.next) else { return Ok(Step::Done) };
        let count = flow.pulses.len();
        let [pulse] = &mut flow.pulses[..] else {
            panic!("expected only the bench pulse, found {count} pulses")
        };
        assert_eq!(pulse.event_id, EVENT_ID);
        pulse.age = staged_age(age);
        self.expected = Some(painted_age(pulse.age));
        if self.origin.is_none() {
            self.origin = Some(find_origin(ui, win, &edge).expect("one diagram origin for the wire's sockets"));
        }
        cx.notify();
        Ok(Step::Capture(Some(age)))
    }

    /// After a capture's draw: check the painted age and record the boxes.
    fn record(&mut self, ui: &crate::Desktop, win: &Window, age: Option<f32>) {
        let boxes = marker_boxes(ui);
        let Some(age) = age else {
            self.base = Some(boxes);
            return;
        };
        let pulses = &ui.graph.live.flow.pulses;
        let painted = pulses.first().map(|p| p.age);
        assert_eq!(
            painted, self.expected,
            "the {age}s capture painted its pulse at {painted:?}; another draw or a different frame step ran"
        );
        let added = added_boxes(self.base.as_deref().unwrap_or_default(), &boxes);
        assert!(!added.is_empty(), "the {age}s capture painted no pulse marker");
        let origin = self.origin.expect("origin found before the capture");
        let edge = pulse_edge(ui).map(|e| e.key()).unwrap_or_default();
        self.shots.push(json!({
            "age": age, "painted_age": painted, "edge": edge, "image": image_name(Some(age)),
            "pixels_per_point": win.scale_factor(), "origin": origin,
            "marks": added.into_iter().map(|b| placed(ui, win, origin, b)).collect::<Vec<_>>(),
        }));
        self.next += 1;
    }
}

pub(super) fn run_graph_pulse(handle: WindowHandle<crate::Desktop>, cx: &mut App) {
    let dir = PathBuf::from(std::env::var_os("GRAFFITTY_TEST_GRID_DIR").expect("graph pulse evidence directory"));
    let panes: usize = std::env::var("GRAFFITTY_TEST_PANES").ok().and_then(|v| v.parse().ok()).unwrap_or(12);
    let edges: usize = std::env::var("GRAFFITTY_TEST_EDGES")
        .expect("GRAFFITTY_TEST_EDGES")
        .parse()
        .expect("numeric GRAFFITTY_TEST_EDGES");
    let zoom = fit_zoom(
        panes,
        std::env::var("GRAFFITTY_TEST_GRAPH_ZOOM").ok().map(|v| v.parse().expect("GRAFFITTY_TEST_GRAPH_ZOOM is a zoom")),
    );
    let status = std::env::var(STATUS_ENV).unwrap_or_else(|_| DELIVERED[0].to_owned());
    assert!(DELIVERED.contains(&status.as_str()), "{STATUS_ENV} is one of {DELIVERED:?}, not {status:?}");
    cx.spawn(async move |cx| {
        let started = Instant::now();
        let mut run = Run { status, ..Run::default() };
        loop {
            cx.background_executor().timer(FRAME_INTERVAL).await;
            assert!(started.elapsed() < TIMEOUT, "graph pulse capture timed out");
            let step = handle
                .update(cx, |ui, win, cx| run.prepare(ui, win, cx, panes, edges, zoom))
                .unwrap()
                .expect("graph pulse step");
            let capture = match step {
                Step::Done => break,
                Step::Capture(age) => {
                    cx.update(|cx| cx.global_mut::<WorkspaceTrial>().capture = Some(dir.join(image_name(age))));
                    Some(age)
                }
                Step::Wait | Step::Warm => None,
            };
            reset_frame_counters();
            cx.update_window(handle.into(), |_, win, cx| {
                win.refresh();
                win.draw(cx).clear(cx);
            })
            .unwrap();
            if let Some(age) = capture {
                handle.update(cx, |ui, win, _| run.record(ui, win, age)).unwrap();
            }
        }
        write_report(&dir, &run, panes, edges, zoom);
        cx.update(|cx| cx.quit());
    })
    .detach();
}

fn write_report(dir: &Path, run: &Run, panes: usize, edges: usize, zoom: f32) {
    let report = json!({
        "panes": panes, "edges": edges, "zoom": zoom, "step": STEP, "delivery": run.delivery,
        "base": image_name(None), "captures": run.shots,
    });
    std::fs::write(dir.join("pulse.json"), serde_json::to_vec_pretty(&report).unwrap()).unwrap();
    eprintln!("graph-pulse captures={} dir={}", run.shots.len(), dir.display());
}

#[cfg(test)]
mod tests {
    use super::{
        AGES, CAPTURE_GAP, DELIVERED, EVENT_ID, RECEIPT, STEP, Edge, Value, added_boxes, delivered,
        diagram_origin, image_name, json, painted_age, staged_age,
    };
    use graffitty_client_core::graph_flow::{Flow, Pulse, pulse_duration, pulse_frame};

    #[test]
    fn every_captured_age_shows_the_pulse_travelling() {
        for length in [1., 50., 264., 2000.] {
            let duration = pulse_duration(length);
            for age in AGES {
                let frame = pulse_frame(age, duration, length, false);
                assert!(!frame.finished && !frame.receipt, "{age}s on {length}");
                assert!(frame.distance > 0. && frame.distance < length, "{age}s on {length}: {}", frame.distance);
                assert_eq!(frame.opacity, 1.);
            }
        }
    }

    #[test]
    fn a_full_frame_step_paints_exactly_the_staged_age_plus_step() {
        // tick_graph_flow: dt = elapsed.as_secs_f32().min(0.1).
        assert_eq!(CAPTURE_GAP.as_secs_f32().min(0.1), STEP);
        for age in AGES {
            let mut flow = Flow::default();
            flow.pulses.push(Pulse { age: staged_age(age), ..pulse_fixture() });
            flow.advance(CAPTURE_GAP.as_secs_f32().min(0.1));
            assert_eq!(Some(flow.pulses[0].age), Some(painted_age(staged_age(age))));
            assert!((flow.pulses[0].age - age).abs() < 1e-6, "{age}");
        }
    }

    #[test]
    fn a_graph_update_keeps_the_pulse_on_its_current_wire() {
        let graph = json!({"edges": [{"from": "t1", "to": "t2", "from_port": "turn_completed", "to_port": "in", "revision": 7}],
            "journal": {"events": []}});
        let mut flow = Flow::default();
        flow.update(&graph, 0., 0.);
        flow.pulses.push(pulse_fixture());
        flow.update(&graph, 0., 0.);
        assert_eq!(flow.pulses.len(), 1, "the current wire keeps it");
        assert_eq!(flow.pulses[0].age, 0., "an update adds no time");
        let rewired = json!({"edges": [{"from": "t1", "to": "t2", "from_port": "turn_completed", "to_port": "in", "revision": 8}]});
        flow.update(&rewired, 0., 0.);
        assert!(flow.pulses.is_empty(), "a new revision drops it, so the trial would fail rather than show a stale pulse");
    }

    fn edge_fixture() -> Edge {
        let edge: Edge = serde_json::from_value(json!({
            "from": "t1", "to": "t2", "from_port": "turn_completed", "to_port": "in", "revision": 7
        }))
        .unwrap();
        assert_eq!(edge.key(), "t1/turn_completed>t2/in");
        edge
    }

    /// The server's snapshot: the wire, and one earlier delivery in history.
    fn snapshot() -> Value {
        json!({
            "edges": [{"from": "t1", "to": "t2", "from_port": "turn_completed", "to_port": "in", "revision": 7}],
            "journal": {"events": [{"event_id": "earlier", "edge": "t1/turn_completed>t2/in", "edge_revision": 7,
                "status": "received in conversation", "pending": false}]},
        })
    }

    /// The pulse the delivery handling starts, as the trial gets it.
    fn pulse_fixture() -> Pulse {
        let mut flow = Flow::default();
        flow.update(&snapshot(), 0., 0.);
        flow.update(&delivered(&snapshot(), &edge_fixture(), DELIVERED[0]), 0., 0.);
        flow.pulses[0].clone()
    }

    #[test]
    fn each_delivered_status_starts_one_travelling_pulse_on_the_wire() {
        for status in DELIVERED {
            let mut flow = Flow::default();
            flow.update(&snapshot(), 0., 0.);
            assert!(flow.pulses.is_empty(), "history is imported silently");
            flow.update(&delivered(&snapshot(), &edge_fixture(), status), 0., 0.);
            let [pulse] = &flow.pulses[..] else { panic!("{status}: {} pulses", flow.pulses.len()) };
            assert_eq!((pulse.event_id.as_str(), pulse.edge.as_str(), pulse.edge_revision), (EVENT_ID, "t1/turn_completed>t2/in", 7));
            assert!(!pulse.failed && pulse.age == 0., "{status}");
            assert_eq!(pulse.confirmed, status == RECEIPT, "{status}");
            assert!(flow.waiting.is_empty(), "{status}");
            let frame = pulse_frame(AGES[0], pulse_duration(100.), 100., pulse.confirmed);
            assert!(!frame.receipt && !frame.finished, "{status} travels at the first captured age");
        }
    }

    #[test]
    fn a_delivery_in_the_first_snapshot_is_history() {
        let mut flow = Flow::default();
        flow.update(&delivered(&snapshot(), &edge_fixture(), DELIVERED[0]), 0., 0.);
        assert!(flow.pulses.is_empty(), "why the trial observes the latest snapshot first");
    }

    #[test]
    fn the_same_delivery_seen_again_starts_nothing_more() {
        let mut flow = Flow::default();
        flow.update(&snapshot(), 0., 0.);
        let graph = delivered(&snapshot(), &edge_fixture(), DELIVERED[0]);
        flow.update(&graph, 0., 0.);
        flow.pulses[0].age = 0.4;
        flow.update(&graph, 0., 0.);
        flow.update(&snapshot(), 0., 0.);
        assert_eq!(flow.pulses.len(), 1, "a server snapshot without the row leaves the pulse travelling");
        assert_eq!(flow.pulses[0].age, 0.4, "and keeps its staged age");
    }

    #[test]
    fn statuses_that_do_not_hand_off_start_no_pulse() {
        for status in ["queued in Graffitty", "left Codex queue", "delivery unconfirmed"] {
            let mut flow = Flow::default();
            flow.update(&snapshot(), 0., 0.);
            flow.update(&delivered(&snapshot(), &edge_fixture(), status), 0., 0.);
            assert!(flow.pulses.is_empty(), "{status}");
        }
    }

    #[test]
    fn the_delivery_row_is_added_to_the_snapshot() {
        let graph = delivered(&snapshot(), &edge_fixture(), DELIVERED[1]);
        assert_eq!(graph["edges"], snapshot()["edges"]);
        let events = graph["journal"]["events"].as_array().unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0]["event_id"], "earlier");
        let row = &events[1];
        assert_eq!((row["edge"].as_str(), row["edge_revision"].as_u64()), (Some("t1/turn_completed>t2/in"), Some(7)));
        assert_eq!((row["status"].as_str(), row["pending"].as_bool()), (Some("delivered to Codex"), Some(false)));
        let bare = delivered(&json!({"edges": []}), &edge_fixture(), DELIVERED[0]);
        assert_eq!(bare["journal"]["events"].as_array().map(Vec::len), Some(1), "a snapshot without a journal gets one");
    }

    #[test]
    fn only_new_boxes_are_the_pulse() {
        let socket = [10., 10., 12., 12.];
        let base = [socket, [40., 40., 18., 18.]];
        let head = [100., 50., 10., 10.];
        let frame = [[10.2, 9.9, 12., 12.], head, [40., 40., 18., 18.]];
        assert_eq!(added_boxes(&base, &frame), vec![head]);
        assert!(added_boxes(&base, &base).is_empty());
    }

    #[test]
    fn the_origin_is_the_one_offset_both_sockets_agree_on() {
        let origin = [0., 40.];
        let from_locals = [[30., 20.], [30., 60.]];
        let to_locals = [[200., 20.]];
        let from = [from_locals[0][0] + origin[0], from_locals[0][1] + origin[1]];
        let to = [to_locals[0][0] + origin[0], to_locals[0][1] + origin[1]];
        assert_eq!(diagram_origin(from, &from_locals, to, &to_locals), Some(origin));
        assert_eq!(diagram_origin(from, &from_locals, [0., 0.], &to_locals), None, "no shared offset");
    }

    #[test]
    fn captures_have_their_own_names() {
        assert_eq!(image_name(None), "pulse-base.png");
        let names: Vec<_> = AGES.iter().map(|&age| image_name(Some(age))).collect();
        assert_eq!(names, ["pulse-0.3s.png", "pulse-0.6s.png", "pulse-0.9s.png"]);
    }
}
