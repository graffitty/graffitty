//! Presentation of authoritative graph journal transitions. A receipt is a
//! transport event, never evidence that a model finished processing a message.
use graffitty_protocol::graph::{Edge, LineStyle, PortMode};
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

pub fn wire_paused(muted: bool, stop_at: Option<f64>, now: f64) -> bool {
    muted || stop_at.is_some_and(|t| t > 0. && t <= now)
}

/// An inactive connection has no active line style and draws dotted.
/// A preview uses the proposed output mode but retains the old wire's pause state.
pub fn wire_style(
    edge: &Edge,
    style: Option<LineStyle>,
    preview: Option<PortMode>,
    now: f64,
) -> Option<LineStyle> {
    if wire_paused(edge.muted, edge.stop_at, now) {
        return None;
    }
    let conditional = match preview {
        Some(PortMode::Read | PortMode::Send) => true,
        Some(PortMode::TurnCompleted) => false,
        None => !edge.turn_completed && (edge.read || edge.send),
    };
    Some(style.unwrap_or(if conditional { LineStyle::Dashed } else { LineStyle::Solid }))
}

#[derive(Clone, Debug, Serialize)]
pub struct Pulse {
    pub event_id: String,
    pub edge: String,
    pub edge_revision: u64,
    pub failed: bool,
    /// "received in conversation": after arriving, a tick stays for
    /// `RECEIPT_DURATION` near the receiving port.
    pub confirmed: bool,
    pub age: f32,
    #[serde(skip)]
    pub clock: Arc<PulseClock>,
}

/// Live paints and transition snapshots share the first visible wire length.
/// Only the clock is shared. Each snapshot retains its captured age and status.
#[derive(Debug, Default)]
pub struct PulseClock {
    duration: OnceLock<f32>,
    painted: AtomicBool,
}

impl PulseClock {
    /// A receipt for a message whose flight already finished: no travel
    /// time, so it shows only the checkmark.
    fn arrived() -> Arc<Self> {
        let clock = Self::default();
        let _ = clock.duration.set(0.);
        Arc::new(clock)
    }
}

/// Messages this view already animated across a wire revision, so a late
/// conversation receipt does not fly them again. Only transitions seen live
/// count: imported history stays quiet and a first receipt still travels.
#[derive(Debug, Default)]
pub(crate) struct Flights(BTreeMap<String, (String, u64)>);

impl Flights {
    pub(crate) fn flew(&mut self, id: &str, edge: &str, revision: u64) {
        self.0.insert(id.into(), (edge.into(), revision));
    }

    /// `id` already travelled this wire revision.
    pub(crate) fn arrived(&self, id: &str, edge: &str, revision: u64) -> bool {
        self.0.get(id).is_some_and(|(e, r)| e == edge && *r == revision)
    }

    /// Forget messages the journal no longer lists.
    pub(crate) fn retain(&mut self, mut listed: impl FnMut(&str) -> bool) {
        self.0.retain(|id, _| listed(id));
    }
}

const RECEIPT_DURATION: f32 = 1.2;
const TAIL_DURATION: f32 = 0.12;

/// One traversal at up to 220 screen pixels per second.
pub fn pulse_duration(initial_length: f32) -> f32 {
    (initial_length / 220.).max(1.2)
}

#[derive(Clone, Copy, Debug)]
pub struct PulseFrame {
    /// The trail runs past the endpoint. Failure crosses stop at the endpoint.
    pub distance: f32,
    pub opacity: f32,
    pub receipt: bool,
    pub finished: bool,
}

/// Reproject the same progress onto a wire that may have moved or changed length.
pub fn pulse_frame(age: f32, duration: f32, length: f32, confirmed: bool) -> PulseFrame {
    let receipt = confirmed && age >= duration;
    let end = duration + if confirmed { RECEIPT_DURATION } else { TAIL_DURATION };
    let distance = if age <= duration {
        // A zero duration (an arrived receipt) is already at the end.
        length * if duration > 0. { (age / duration).clamp(0., 1.) } else { 1. }
    } else {
        length + 24. * (age - duration) / TAIL_DURATION
    };
    let fade = if confirmed { 0.2 } else { TAIL_DURATION };
    PulseFrame {
        distance,
        opacity: ((end - age) / fade).clamp(0., 1.),
        receipt,
        finished: age >= end,
    }
}

impl Pulse {
    /// Called by the renderer on the actual painted route, including detached failures.
    pub fn paint_frame(&self, length: f32) -> PulseFrame {
        let duration = self.clock.duration.get_or_init(|| pulse_duration(length));
        self.clock.painted.store(true, Ordering::Relaxed);
        pulse_frame(self.age, *duration, length, self.confirmed)
    }

    /// A cached transition can skip live paints. Only an actual route miss clears visibility.
    pub fn route_missing(&self) {
        self.clock.painted.store(false, Ordering::Relaxed);
    }

    /// Allow a new route half a second to appear before dropping an invisible pulse.
    pub fn keep_after_paint(&self) -> bool {
        if !self.clock.painted.load(Ordering::Relaxed) {
            return self.age < 0.5;
        }
        self.clock.duration.get().is_some_and(|&duration| {
            !pulse_frame(self.age, duration, 0., self.confirmed).finished
        })
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Waiting {
    pub edge: String,
    pub edge_revision: u64,
    pub received: bool,
    pub failed: bool,
    pub ids: BTreeSet<String>,
}

#[derive(Default, Serialize)]
pub struct Flow {
    pub pulses: Vec<Pulse>,
    pub waiting: Vec<Waiting>,
    pub blink: f32,
    #[serde(skip)]
    initialized: bool,
    #[serde(skip)]
    known: BTreeMap<String, String>,
    /// Graffitty keeps the last 256 queued event routes until transfer or
    /// rejection.
    #[serde(skip)]
    queued: VecDeque<(String, String, u64)>,
    #[serde(skip)]
    flights: Flights,
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or("")
}
fn endpoint(node: &str, port: &str) -> String {
    if port.is_empty() {
        node.into()
    } else {
        format!("{node}/{port}")
    }
}
pub fn edge_key(edge: &Value) -> String {
    format!(
        "{}>{}",
        endpoint(text(edge, "from"), text(edge, "from_port")),
        endpoint(text(edge, "to"), text(edge, "to_port"))
    )
}
fn event_edge(event: &Value) -> String {
    if let Some(edge) = event["edge"].as_str() {
        return edge.into();
    }
    format!(
        "{}>{}",
        endpoint(text(event, "source"), text(event, "source_port")),
        endpoint(text(event, "target"), text(event, "target_port"))
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum TransferKind {
    Sent,
    Receipt,
    Failed,
}

impl TransferKind {
    /// Direct Codex acceptance starts travel. Only a conversation receipt adds a checkmark.
    pub(crate) fn classify(status: &str, pending: bool) -> Option<Self> {
        match status {
            "queued in Codex"
            | "pending: queued in OpenCode"
            | "pending: waiting for Pi to admit the message" => Some(Self::Sent),
            _ if pending => None,
            "sent to receiver" | "submitted" | "delivered" | "delivered to Codex"
            | "read from inbox" | "transcript read" => Some(Self::Sent),
            "received in conversation" => Some(Self::Receipt),
            _ if status.starts_with("failed") || status.starts_with("cancel") => Some(Self::Failed),
            _ => None,
        }
    }
}

impl Flow {
    /// Previously queued wires whose last painted path can still receive a rejection.
    pub fn queued_routes(&self) -> impl Iterator<Item = (&str, u64)> {
        self.queued.iter().map(|(_, edge, revision)| (edge.as_str(), *revision))
    }

    pub fn active(&self) -> bool {
        !self.pulses.is_empty() || !self.waiting.is_empty()
    }

    /// Advance animation time without a new snapshot.
    pub fn advance(&mut self, dt: f32) {
        let dt = if dt.is_finite() { dt.max(0.) } else { 0. };
        self.blink = (self.blink + dt) % 1.2;
        for pulse in &mut self.pulses {
            pulse.age += dt;
        }
    }

    /// New views import history silently. Subsequent authoritative status
    /// changes animate once. Queued work remains stationary until transferred.
    pub fn update(&mut self, graph: &Value, dt: f32, now_unix: f64) {
        if !graph.is_object() {
            return;
        }
        self.advance(dt);
        let live: BTreeMap<_, _> = graph["edges"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|edge| {
                let paused = wire_paused(edge["muted"] == true, edge["stop_at"].as_f64(), now_unix);
                Some((edge_key(edge), (edge["revision"].as_u64()?, paused)))
            })
            .collect();
        let current = |key: &str, revision: u64| {
            live.get(key).is_some_and(|&(rev, _)| rev == revision)
        };
        self.pulses.retain(|pulse| pulse.failed || current(&pulse.edge, pulse.edge_revision));
        let mut known = BTreeMap::new();
        for row in graph["journal"]["events"].as_array().into_iter().flatten() {
            let id = text(row, "event_id");
            let status = text(row, "status");
            if id.is_empty() {
                continue;
            }
            known.insert(id.into(), status.into());
            if !self.initialized || self.known.get(id).map(String::as_str) == Some(status) {
                continue;
            }
            let Some(kind) = TransferKind::classify(status, row["pending"] == true) else {
                continue;
            };
            let failed = kind == TransferKind::Failed;
            let confirmed = kind == TransferKind::Receipt;
            let Some(edge_revision) = row["edge_revision"].as_u64() else { continue };
            let edge = event_edge(row);
            let queued = self.queued.iter().position(|(event, key, rev)| {
                event == id && key == &edge && *rev == edge_revision
            });
            if let Some(index) = queued {
                self.queued.remove(index);
            }
            if !current(&edge, edge_revision) && !(failed && queued.is_some()) {
                continue;
            }
            // A receipt keeps the pulse's travel time. Repeated rejections also
            // keep their original animation, even if the failure reason changed.
            if let Some(pulse) = self.pulses.iter_mut().find(|p| {
                p.event_id == id && p.edge == edge && p.edge_revision == edge_revision
            }) {
                if confirmed && !pulse.failed {
                    pulse.confirmed = true;
                    continue;
                }
                if failed && pulse.failed {
                    continue;
                }
            }
            // A receipt after its flight finished shows only the checkmark.
            let arrived = confirmed && self.flights.arrived(id, &edge, edge_revision);
            if !failed {
                self.flights.flew(id, &edge, edge_revision);
            }
            self.pulses.retain(|pulse| pulse.event_id != id);
            self.pulses.push(Pulse {
                event_id: id.into(),
                edge,
                edge_revision,
                failed,
                confirmed,
                age: 0.,
                clock: if arrived { PulseClock::arrived() } else { Default::default() },
            });
        }
        self.flights.retain(|id| known.contains_key(id));
        self.known = known;
        self.initialized = true;
        if self.pulses.len() > 64 {
            self.pulses.drain(..self.pulses.len() - 64);
        }

        let mut groups: BTreeMap<(String, WaitingKind), BTreeSet<String>> = BTreeMap::new();
        let mut add = |event: &Value, journal_pending: Option<bool>| {
            let edge = event_edge(event);
            let Some(&(revision, paused)) = live.get(&edge) else { return };
            let id = text(event, "event_id");
            let Some(kind) = WaitingKind::classify(
                id,
                revision,
                event["edge_revision"].as_u64(),
                paused,
                text(event, "status"),
                text(&event["progress"], "status"),
                journal_pending,
            ) else { return };
            if !self.queued.iter().any(|(event, _, _)| event == id) {
                self.queued.push_back((id.into(), edge.clone(), revision));
                if self.queued.len() > 256 {
                    self.queued.pop_front();
                }
            }
            groups.entry((edge, kind)).or_default().insert(id.into());
        };
        for queue in graph["queues"]
            .as_object()
            .into_iter()
            .flat_map(|queues| queues.values())
        {
            for event in queue.as_array().into_iter().flatten() {
                add(event, None);
            }
        }
        for row in graph["journal"]["events"].as_array().into_iter().flatten() {
            if row["pending"] == true {
                add(row, Some(true));
            }
        }
        self.waiting = groups
            .into_iter()
            .map(|((edge, kind), ids)| Waiting {
                edge_revision: live[&edge].0,
                edge,
                received: kind.received(),
                failed: kind == WaitingKind::Failed,
                ids,
            })
            .collect();
    }
}

/// Distinct groups on one wire, ordered from source to receiver.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum WaitingKind {
    Source,
    Received,
    Failed,
}

impl WaitingKind {
    /// A journal row can outlive its wire. Only a pending Codex handoff
    /// still needs a marker outside the live queue.
    pub fn classify(
        id: &str,
        revision: u64,
        event_revision: Option<u64>,
        paused: bool,
        status: &str,
        progress: &str,
        journal_pending: Option<bool>,
    ) -> Option<Self> {
        if paused || id.is_empty() || event_revision != Some(revision) {
            return None;
        }
        let handoff = status == "queued in Codex";
        if journal_pending.is_some_and(|pending| !pending || !handoff) {
            return None;
        }
        Some(match progress {
            "failed" => Self::Failed,
            "pending" => Self::Received,
            _ if handoff => Self::Received,
            _ => Self::Source,
        })
    }

    pub fn received(self) -> bool {
        self != Self::Source
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn wire_styles_follow_delivery_flags_and_preview_metadata_until_paused() {
        use LineStyle::{Dashed, Solid};
        let mut edge = Edge::default();
        assert_eq!(wire_style(&edge, None, None, 10.), Some(Solid));
        edge.send = true;
        assert_eq!(wire_style(&edge, None, None, 10.), Some(Dashed));
        assert_eq!(wire_style(&edge, Some(Solid), None, 10.), Some(Solid));
        assert_eq!(wire_style(&edge, Some(Solid), Some(PortMode::Send), 10.), Some(Solid));
        assert_eq!(wire_style(&edge, None, Some(PortMode::TurnCompleted), 10.), Some(Solid));
        edge.send = false;
        edge.read = true;
        assert_eq!(wire_style(&edge, None, None, 10.), Some(Dashed));
        edge.turn_completed = true;
        assert_eq!(wire_style(&edge, None, None, 10.), Some(Solid));
        assert_eq!(wire_style(&edge, Some(Dashed), None, 10.), Some(Dashed));
        assert_eq!(wire_style(&edge, Some(Dashed), Some(PortMode::TurnCompleted), 10.), Some(Dashed));
        for mode in [PortMode::Read, PortMode::Send] {
            assert_eq!(wire_style(&edge, None, Some(mode), 10.), Some(Dashed));
        }
        for style in [None, Some(Solid), Some(Dashed)] {
            for preview in [None, Some(PortMode::Send), Some(PortMode::TurnCompleted)] {
                edge.muted = true;
                edge.stop_at = None;
                assert_eq!(wire_style(&edge, style, preview, 10.), None);
                edge.muted = false;
                edge.stop_at = Some(10.);
                assert_eq!(wire_style(&edge, style, preview, 10.), None);
                assert!(wire_style(&edge, style, preview, 9.).is_some());
                edge.stop_at = Some(0.);
                assert!(wire_style(&edge, style, preview, 10.).is_some());
            }
        }
    }

    fn graph() -> Value {
        json!({"edges":[{"from":"t1","to":"t2","from_port":"answer","to_port":"prompt","revision":1}],"queues":{},"journal":{"events":[]}})
    }
    fn event(status: &str, pending: bool) -> Value {
        json!({"event_id":"e1","edge_revision":1,"source":"t1","target":"t2","source_port":"answer","target_port":"prompt","edge":"t1/answer>t2/prompt","status":status,"pending":pending})
    }

    #[test]
    fn direct_codex_delivery_travels_once_without_a_queue_marker() {
        let mut flow = Flow::default();
        let mut graph = graph();
        flow.update(&graph, 0., 100.);
        graph["journal"]["events"] = json!([event("delivered to Codex", false)]);
        flow.update(&graph, 0., 100.);
        assert_eq!(flow.pulses.len(), 1);
        assert!(!flow.pulses[0].failed && !flow.pulses[0].confirmed);
        assert!(flow.waiting.is_empty());
        flow.update(&graph, 0.25, 100.25);
        assert_eq!(flow.pulses.len(), 1);
        assert_eq!(flow.pulses[0].age, 0.25);
        assert!(flow.pulses[0].paint_frame(600.).distance > 0.);
        let mut attached = Flow::default();
        attached.update(&graph, 0., 101.);
        assert!(!attached.active());
    }

    #[test]
    fn transcript_read_runs_a_successful_pulse() {
        let mut flow = Flow::default();
        let mut graph = graph();
        flow.update(&graph, 0., 100.);
        graph["journal"]["events"] = json!([event("transcript read", false)]);
        flow.update(&graph, 0., 100.);
        assert_eq!(flow.pulses.len(), 1);
        assert!(!flow.pulses[0].failed);
        assert!(flow.waiting.is_empty());
    }
    #[test]
    fn zoom_keeps_first_painted_duration_through_handoff_and_receipt_fade() {
        let mut flow = Flow::default();
        let mut graph = graph();
        flow.update(&graph, 0., 100.);
        graph["journal"]["events"] = json!([event("queued in Codex", true)]);
        flow.update(&graph, 0., 100.);
        let painted = flow.pulses[0].clone();
        assert_eq!(painted.paint_frame(440.).distance, 0.);
        graph["journal"]["events"] = json!([event("received in conversation", false)]);
        flow.update(&graph, 1., 100.);
        let pulse = &flow.pulses[0];
        assert!(pulse.keep_after_paint());
        for length in [110., 440., 1760.] {
            let frame = pulse.paint_frame(length);
            assert_eq!(frame.distance, length / 2.);
            assert!(!frame.receipt);
        }
        flow.advance(1.);
        let tick = flow.pulses[0].paint_frame(1760.);
        assert!(tick.receipt && !tick.finished);
        assert_eq!(tick.opacity, 1.);
        flow.advance(1.1);
        let fading = flow.pulses[0].paint_frame(110.);
        assert!((fading.opacity - 0.5).abs() < 1e-5);
        flow.advance(0.11);
        assert!(!flow.pulses[0].keep_after_paint());
    }

    #[test]
    fn cached_paint_keeps_the_clock_until_a_route_really_disappears() {
        let mut flow = Flow::default();
        let mut graph = graph();
        flow.update(&graph, 0., 100.);
        graph["journal"]["events"] = json!([event("submitted", false)]);
        flow.update(&graph, 0., 100.);
        let painted = flow.pulses[0].clone();
        assert!(flow.pulses[0].keep_after_paint());
        painted.paint_frame(440.);
        flow.advance(0.6);
        assert!(flow.pulses[0].keep_after_paint());
        flow.advance(0.5);
        assert!(flow.pulses[0].keep_after_paint());
        painted.route_missing();
        assert!(!flow.pulses[0].keep_after_paint());
    }

    #[test]
    fn short_wire_tail_travels_beyond_the_port_while_the_cross_fades() {
        let duration = pulse_duration(50.);
        assert_eq!(duration, 1.2);
        let tail = pulse_frame(duration + 0.06, duration, 600., false);
        assert!((tail.distance - 612.).abs() < 1e-4);
        assert!((tail.opacity - 0.5).abs() < 1e-5);
        assert!(!tail.receipt && !tail.finished);
        assert!(pulse_frame(duration + 0.12, duration, 600., false).finished);
    }

    #[test]
    fn a_receipt_marks_the_pulse_in_flight_and_keeps_its_tick() {
        let mut flow = Flow::default();
        let mut graph = graph();
        flow.update(&graph, 0., 100.);
        graph["journal"]["events"] = json!([event("submitted", false)]);
        flow.update(&graph, 0., 100.);
        graph["journal"]["events"][0]["status"] = json!("received in conversation");
        flow.update(&graph, 0.5, 100.);
        assert_eq!(flow.pulses.len(), 1);
        assert!(flow.pulses[0].confirmed);
        assert!((flow.pulses[0].age - 0.5).abs() < 1e-6, "the pulse keeps travelling");
        flow.advance(1.2);
        assert!(!flow.pulses[0].paint_frame(100.).finished, "the tick outlasts the 0.12 s overshoot");
        flow.advance(1.);
        assert!(flow.pulses[0].paint_frame(100.).finished);
    }
    #[test]
    fn imported_history_is_quiet_and_each_transport_transition_runs_once() {
        let mut flow = Flow::default();
        let mut graph = graph();
        graph["journal"]["events"] = json!([event("delivered", false)]);
        flow.update(&graph, 0., 100.);
        assert!(!flow.active());
        graph["journal"]["events"][0]["status"] = json!("submitted");
        flow.update(&graph, 0., 100.);
        assert_eq!(flow.pulses.len(), 1);
        flow.update(&graph, 0.6, 100.);
        assert_eq!(flow.pulses.len(), 1);
        assert!((flow.pulses[0].paint_frame(100.).distance - 50.).abs() < 0.001);
        assert!(!flow.pulses[0].paint_frame(100.).finished);
        flow.update(&graph, 0.72, 100.);
        assert!(flow.pulses[0].paint_frame(100.).finished);
    }
    #[test]
    fn waiting_eligibility_rejects_old_or_paused_wires_and_completed_journal_rows() {
        use WaitingKind::{Failed, Received, Source};
        let classify = |id, revision, paused, status, progress, pending| {
            WaitingKind::classify(id, 2, revision, paused, status, progress, pending)
        };
        assert_eq!(classify("e", Some(2), false, "queued", "", None), Some(Source));
        assert_eq!(classify("e", Some(2), false, "queued", "pending", None), Some(Received));
        assert_eq!(classify("e", Some(2), false, "queued", "failed", None), Some(Failed));
        for revision in [None, Some(1), Some(3)] {
            assert_eq!(classify("e", revision, false, "queued", "failed", None), None);
        }
        assert_eq!(classify("", Some(2), false, "queued", "", None), None);
        assert_eq!(classify("e", Some(2), true, "queued", "pending", None), None);
        assert_eq!(classify("e", Some(2), false, "queued", "pending", Some(true)), None);
        let codex = "queued in Codex";
        assert_eq!(classify("e", Some(2), false, codex, "", Some(false)), None);
        assert_eq!(classify("e", Some(2), false, codex, "", Some(true)), Some(Received));
        assert_eq!(classify("e", Some(2), false, codex, "failed", Some(true)), Some(Failed));
    }

    #[test]
    fn queues_group_real_ids_and_pending_progress_moves_the_indicator() {
        let mut flow = Flow::default();
        let mut graph = graph();
        let first = event("queued", true);
        let mut second = first.clone();
        second["event_id"] = json!("e2");
        graph["queues"]["t2"] = json!([first, second]);
        flow.update(&graph, 0., 100.);
        assert_eq!(flow.waiting.len(), 1);
        assert_eq!(flow.waiting[0].ids.len(), 2);
        assert!(!flow.waiting[0].received);
        assert!(flow.pulses.is_empty());
        graph["queues"]["t2"][0]["progress"] = json!({"status":"pending"});
        flow.update(&graph, 0., 100.);
        assert_eq!(flow.waiting.len(), 2);
        assert_eq!(flow.waiting.iter().filter(|g| g.received).count(), 1);
        graph["queues"]["t2"][0]["progress"] = json!({"status":"failed"});
        flow.update(&graph, 0., 100.);
        assert!(flow.waiting.iter().any(|g| g.failed && g.received));
        graph["edges"][0]["muted"] = json!(true);
        flow.update(&graph, 0., 100.);
        assert!(flow.waiting.is_empty());
        graph["edges"][0]["muted"] = json!(false);
        graph["edges"][0]["stop_at"] = json!(99.);
        flow.update(&graph, 0., 100.);
        assert!(flow.waiting.is_empty());
    }
    #[test]
    fn replacement_wire_does_not_inherit_source_or_receiver_markers() {
        let mut flow = Flow::default();
        let mut graph = graph();
        graph["queues"]["t2"] = json!([event("queued", true)]);
        let mut handoff = event("queued in Codex", true);
        handoff["event_id"] = json!("e2");
        graph["journal"]["events"] = json!([handoff]);
        flow.update(&graph, 0., 100.);
        assert_eq!(flow.waiting.len(), 2);

        graph["edges"][0]["revision"] = json!(2);
        flow.update(&graph, 0., 100.);
        assert!(flow.waiting.is_empty());

        let mut current = event("queued", true);
        current["edge_revision"] = json!(2);
        current["event_id"] = json!("e3");
        graph["queues"]["t2"] = json!([current]);
        flow.update(&graph, 0., 100.);
        assert_eq!(flow.waiting.len(), 1);
        assert_eq!(flow.waiting[0].ids, BTreeSet::from([String::from("e3")]));
    }

    #[test]
    fn replacement_retires_in_flight_pulse_and_ignores_late_receipt() {
        let mut flow = Flow::default();
        let mut graph = graph();
        flow.update(&graph, 0., 100.);
        graph["journal"]["events"] = json!([event("submitted", false)]);
        flow.update(&graph, 0., 100.);
        assert_eq!(flow.pulses[0].edge_revision, 1);
        graph["edges"][0]["revision"] = json!(2);
        flow.update(&graph, 0.2, 100.);
        assert!(flow.pulses.is_empty());
        graph["journal"]["events"][0]["status"] = json!("received in conversation");
        flow.update(&graph, 0.1, 100.);
        assert!(flow.pulses.is_empty());
    }

    #[test]
    fn detached_rejection_requires_the_same_queued_event_and_revision() {
        let mut flow = Flow::default();
        let mut graph = graph();
        graph["queues"]["t2"] = json!([event("queued", true)]);
        flow.update(&graph, 0., 100.);
        graph["edges"][0]["revision"] = json!(2);
        graph["queues"] = json!({});
        flow.update(&graph, 0., 100.);
        let mut unrelated = event("failed", false);
        unrelated["event_id"] = json!("other");
        graph["journal"]["events"] = json!([unrelated, event("cancelled", false)]);
        flow.update(&graph, 0., 100.);
        assert_eq!(flow.pulses.len(), 1);
        assert_eq!(flow.pulses[0].event_id, "e1");
        assert!(flow.pulses[0].failed);
        assert_eq!(flow.pulses[0].edge_revision, 1);
        assert_eq!(flow.queued_routes().count(), 0);
    }

    #[test]
    fn rejection_replaces_transfer_once_on_the_current_wire() {
        let mut flow = Flow::default();
        let mut graph = graph();
        flow.update(&graph, 0., 100.);
        for status in ["submitted", "failed", "failed: timeout"] {
            graph["journal"]["events"] = json!([event(status, false)]);
            flow.update(&graph, 0.25, 100.);
        }
        assert_eq!(flow.pulses.len(), 1);
        assert!(flow.pulses[0].failed);
        assert_eq!(flow.pulses[0].age, 0.25);
    }

    #[test]
    fn codex_pending_rows_stay_queued_and_disconnect_failure_remains_visible() {
        let mut flow = Flow::default();
        let mut graph = graph();
        flow.update(&graph, 0., 100.);
        graph["journal"]["events"] = json!([event("queued in Codex", true)]);
        flow.update(&graph, 0., 100.);
        assert_eq!(flow.waiting.len(), 1);
        assert!(flow.waiting[0].received);
        assert_eq!(flow.pulses.len(), 1);
        graph["edges"] = json!([]);
        graph["journal"]["events"] = json!([event("cancelled: connection changed", false)]);
        flow.update(&graph, 0., 100.);
        assert!(flow.waiting.is_empty());
        assert_eq!(flow.pulses.len(), 1);
        assert!(flow.pulses[0].failed);
        flow.update(&graph, 0.1, 100.);
        assert_eq!(flow.pulses.len(), 1);
    }

    /// Server statuses from `apps/server/src/native_delivery.rs`. The handoff
    /// into Codex's queue travels once. Leaving the queue is not proof of a
    /// turn. The later conversation receipt shows only its tick: the message
    /// already flew, and the frontend retired that pulse.
    #[test]
    fn queued_codex_delivery_pulses_on_handoff_and_receipt_and_direct_receipt_can_arrive_first() {
        let mut direct_graph = graph();
        let mut flow = Flow::default();
        let mut graph = graph();
        flow.update(&graph, 0., 100.);
        graph["journal"]["events"] = json!([event("queue acceptance unconfirmed", true)]);
        flow.update(&graph, 0., 100.);
        assert!(!flow.active(), "an unconfirmed handoff stays still");
        graph["journal"]["events"] = json!([event("queued in Codex", true)]);
        flow.update(&graph, 0., 100.);
        assert_eq!(flow.pulses.len(), 1);
        assert!(!flow.pulses[0].confirmed && !flow.pulses[0].failed);
        assert!(flow.waiting.len() == 1 && flow.waiting[0].received);
        // The GPUI frame loop drops a pulse once its painted travel finishes.
        flow.pulses[0].paint_frame(600.);
        flow.advance(5.);
        flow.pulses.retain(Pulse::keep_after_paint);
        assert!(flow.pulses.is_empty());
        graph["journal"]["events"] = json!([event("left Codex queue", false)]);
        flow.update(&graph, 0., 100.);
        assert!(!flow.active(), "leaving the queue clears the marker without a pulse");
        graph["journal"]["events"] = json!([event("received in conversation", false)]);
        flow.update(&graph, 0., 100.);
        assert_eq!(flow.pulses.len(), 1);
        assert!(flow.pulses[0].confirmed && !flow.pulses[0].failed);
        assert_eq!(flow.pulses[0].age, 0.);
        let arrival = flow.pulses[0].paint_frame(600.);
        assert!(arrival.receipt && !arrival.finished, "no second flight");

        // Discovery can confirm a direct send before its acknowledgement; the
        // journal then keeps only the receipt. It still travels, with its tick.
        let mut direct = Flow::default();
        direct.update(&direct_graph, 0., 100.);
        let quiet = |id: &str, status: &str| {
            let mut row = event(status, false);
            row["event_id"] = json!(id);
            row
        };
        direct_graph["journal"]["events"] = json!([
            event("received in conversation", false),
            quiet("e2", "delivery unconfirmed"),
            quiet("e3", "already delivered to Codex; cannot recall"),
        ]);
        direct.update(&direct_graph, 0., 100.);
        assert_eq!(direct.pulses.len(), 1);
        assert_eq!(direct.pulses[0].event_id, "e1");
        assert!(direct.pulses[0].confirmed);
        direct.advance(pulse_duration(600.));
        assert!(direct.pulses[0].paint_frame(600.).receipt);
    }
    /// Paint at `length` and run the GPUI frame loop's pruning after `dt`.
    fn paint_and_prune(flow: &mut Flow, length: f32, dt: f32) {
        for pulse in &flow.pulses {
            pulse.paint_frame(length);
        }
        flow.advance(dt);
        flow.pulses.retain(Pulse::keep_after_paint);
    }

    #[test]
    fn a_late_receipt_after_a_finished_direct_flight_shows_only_the_checkmark() {
        let mut flow = Flow::default();
        let mut graph = graph();
        flow.update(&graph, 0., 100.);
        graph["journal"]["events"] = json!([event("delivered to Codex", false)]);
        flow.update(&graph, 0., 100.);
        assert!(flow.pulses.len() == 1 && !flow.pulses[0].confirmed, "the first delivery travels");
        assert!(!flow.pulses[0].paint_frame(100.).receipt);
        paint_and_prune(&mut flow, 100., 1.5);
        assert!(flow.pulses.is_empty(), "the 1.32 s flight finished");

        graph["journal"]["events"] = json!([event("received in conversation", false)]);
        flow.update(&graph, 0., 102.);
        let [tick] = &flow.pulses[..] else { panic!("{} pulses", flow.pulses.len()) };
        assert!(tick.confirmed && !tick.failed && tick.age == 0.);
        for length in [100., 600.] {
            let frame = tick.paint_frame(length);
            assert!(frame.receipt && !frame.finished, "checkmark from the first frame on {length}");
            assert_eq!((frame.distance, frame.opacity), (length, 1.));
        }
        assert!(flow.pulses[0].keep_after_paint());
        flow.advance(1.1);
        assert!((flow.pulses[0].paint_frame(100.).opacity - 0.5).abs() < 1e-5, "fades like any tick");
        flow.advance(0.15);
        assert!(!flow.pulses[0].keep_after_paint(), "gone after the 1.2 s tick");
        flow.update(&graph, 0., 103.);
        assert_eq!(flow.pulses.len(), 1, "the same receipt seen again adds nothing");
    }

    #[test]
    fn a_receipt_during_the_flight_still_upgrades_the_one_pulse() {
        let mut flow = Flow::default();
        let mut graph = graph();
        flow.update(&graph, 0., 100.);
        graph["journal"]["events"] = json!([event("delivered to Codex", false)]);
        flow.update(&graph, 0., 100.);
        paint_and_prune(&mut flow, 100., 0.5);
        graph["journal"]["events"] = json!([event("received in conversation", false)]);
        flow.update(&graph, 0., 100.5);
        assert_eq!(flow.pulses.len(), 1);
        assert!(flow.pulses[0].confirmed && (flow.pulses[0].age - 0.5).abs() < 1e-6);
        assert!(!flow.pulses[0].paint_frame(100.).receipt, "it keeps travelling");
        flow.advance(0.8);
        assert!(flow.pulses[0].paint_frame(100.).receipt);
    }

    #[test]
    fn a_receipt_for_a_flight_this_view_never_showed_still_travels() {
        // Attached while the message was already delivered: history is quiet.
        let mut flow = Flow::default();
        let mut graph = graph();
        graph["journal"]["events"] = json!([event("delivered to Codex", false)]);
        flow.update(&graph, 0., 100.);
        assert!(!flow.active(), "the baseline imports silently");
        graph["journal"]["events"] = json!([event("received in conversation", false)]);
        flow.update(&graph, 0., 100.);
        assert_eq!(flow.pulses.len(), 1);
        assert!(flow.pulses[0].confirmed);
        assert!(!flow.pulses[0].paint_frame(600.).receipt, "the first shown delivery travels");

        // A receipt that is itself the baseline stays quiet.
        let mut attached = Flow::default();
        attached.update(&graph, 0., 100.);
        assert!(!attached.active());
    }

    #[test]
    fn a_flight_on_an_old_wire_does_not_skip_travel_on_a_new_one() {
        let mut flights = Flights::default();
        flights.flew("e1", "t1/answer>t2/prompt", 1);
        assert!(flights.arrived("e1", "t1/answer>t2/prompt", 1));
        assert!(!flights.arrived("e1", "t1/answer>t2/prompt", 2));
        assert!(!flights.arrived("e1", "t1/other>t2/prompt", 1));
        assert!(!flights.arrived("e2", "t1/answer>t2/prompt", 1));
        flights.retain(|id| id != "e1");
        assert!(!flights.arrived("e1", "t1/answer>t2/prompt", 1), "a message the journal dropped is forgotten");
    }

    #[test]
    fn a_zero_duration_receipt_frame_is_finite() {
        let frame = pulse_frame(0., 0., 240., true);
        assert!(frame.distance.is_finite() && frame.receipt && !frame.finished);
        assert_eq!(frame.opacity, 1.);
        assert!(pulse_frame(1.2, 0., 240., true).finished);
    }

    #[test]
    fn expired_edge_drops_waiting_indicator_and_stays_paused_in_snapshot() {
        let mut flow = Flow::default();
        let mut snap = graph();
        snap["edges"][0]["stop_at"] = json!(150.0);
        snap["queues"] = json!({
            "t2": [{
                "event_id": "e1",
                "edge_revision": 1,
                "source": "t1",
                "target": "t2",
                "source_port": "answer",
                "target_port": "prompt"
            }]
        });
        flow.update(&snap, 0., 100.);
        assert_eq!(flow.waiting.len(), 1);
        assert!(!wire_paused(false, Some(150.0), 100.));

        // Once the deadline passes, the wire becomes paused/dotted and the waiting marker clears.
        assert!(wire_paused(false, Some(150.0), 160.));
        flow.update(&snap, 0.1, 160.);
        assert!(flow.waiting.is_empty());

        // After the server clears the queue while keeping the expired edge visible, waiting stays empty.
        snap["queues"] = json!({"t2": []});
        flow.update(&snap, 0.1, 161.);
        assert!(flow.waiting.is_empty());
        assert_eq!(snap["edges"].as_array().unwrap().len(), 1);
    }
}
