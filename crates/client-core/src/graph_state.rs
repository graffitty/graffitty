//! Apply typed graph updates for all frontends, independent of transport.
//! Reject an invalid packet before changing state.
//!
//! The workspace server handles delivery, permissions, retention, and revisions.
use crate::graph_flow::{Flights, TransferKind};
use graffitty_protocol::graph::{self, Edge, Journal, JournalRow, Snapshot};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Serialize)]
pub struct Transfer {
    pub source: String,
    pub target: String,
    pub event_id: String,
    pub status: String,
    pub failed: bool,
    /// A conversation receipt for a message whose transfer this state already
    /// reported on the same wire revision: show only its checkmark.
    pub arrived: bool,
}
#[derive(Default, Debug, Serialize)]
pub struct Changes {
    pub changed: bool,
    pub agent_inputs: bool,
    pub journal_edges: BTreeSet<String>,
    pub transfers: Vec<Transfer>,
    pub runs: BTreeSet<String>,
    pub limits: bool,
}
#[derive(Default)]
pub struct JournalCache {
    pub snapshots: BTreeMap<u64, Journal>,
    pub entries: BTreeMap<String, JournalRow>,
}
impl JournalCache {
    pub fn receive(&mut self, owner: u64, snapshot: Option<Journal>) -> BTreeSet<String> {
        let old = self.snapshots.get(&owner).cloned().unwrap_or_default();
        if let Some(snapshot) = snapshot {
            self.snapshots.insert(owner, snapshot);
        } else {
            self.snapshots.remove(&owner);
        }
        let entries: BTreeMap<_, _> = self
            .snapshots
            .values()
            .flat_map(|s| s.events.iter())
            .map(|row| (row.delivery.event_id.clone(), row.clone()))
            .collect();
        let mut affected = BTreeSet::new();
        for id in self.entries.keys().chain(entries.keys()) {
            if self.entries.get(id) == entries.get(id) {
                continue;
            }
            for row in [self.entries.get(id), entries.get(id)]
                .into_iter()
                .flatten()
            {
                affected.insert(row.edge.clone());
            }
        }
        let empty = Journal::default();
        let current = self.snapshots.get(&owner).unwrap_or(&empty);
        for key in old.by_edge.keys().chain(current.by_edge.keys()) {
            if old.by_edge.get(key) != current.by_edge.get(key) {
                affected.insert(key.clone());
            }
        }
        self.entries = entries;
        affected
    }
    pub fn snapshot(&self, edge: &str) -> Journal {
        self.scoped_snapshot(edge, None)
    }
    pub fn scoped_snapshot(&self, edge: &str, created_revision: Option<u64>) -> Journal {
        let mut result = Journal::default();
        result.events = self
            .entries
            .values()
            .filter(|row| edge.is_empty() || (row.edge == edge && created_revision.is_none_or(|start| row.delivery.edge_revision >= start)))
            .cloned()
            .collect();
        result
            .events
            .sort_by(|a, b| b.queued_at.total_cmp(&a.queued_at));
        let mut total = 0u64;
        for value in self.snapshots.values() {
            result.history_limit = value.history_limit;
            result.transition_limit = value.transition_limit;
            if edge.is_empty() {
                result.pending = result.pending.saturating_add(value.pending);
                total = total
                    .saturating_add(value.events.len() as u64)
                    .saturating_add(value.omitted);
            } else if let Some(counts) = value.by_edge.get(edge) {
                if let Some(start) = created_revision {
                    for count in counts.by_revision.range(start..).map(|(_, count)| count) {
                        result.pending = result.pending.saturating_add(count.pending);
                        total = total.saturating_add(count.total);
                    }
                } else {
                    result.pending = result.pending.saturating_add(counts.all.pending);
                    total = total.saturating_add(counts.all.total);
                }
            }
        }
        // A combined count across owners has no single authority for Delete all.
        if let Some(start) = created_revision {
            let mut sources = self.snapshots.values().filter_map(|value| value.by_edge.get(edge));
            if let Some(counts) = sources.next()
                && sources.next().is_none()
                && counts.delete_scope.as_ref().is_some_and(|scope| scope.created_revision == start)
            {
                result.by_edge.insert(edge.to_owned(), counts.clone());
            }
        }
        result.omitted = total.saturating_sub(result.events.len() as u64);
        result
    }
}
#[derive(Default)]
pub struct GraphState {
    pub snapshots: BTreeMap<u64, Snapshot>,
    pub journal: JournalCache,
    pub(crate) previews: BTreeMap<u64, BTreeMap<String, Option<Edge>>>,
    flights: Flights,
}
impl GraphState {
    pub fn receive(&mut self, owner: u64, value: Value) -> graph::Result<Changes> {
        let snapshot = if value.as_object().is_some_and(|v| v.is_empty()) {
            None
        } else {
            Some(Snapshot::decode(value)?)
        };
        Ok(self.replace(owner, snapshot))
    }
    pub fn replace(&mut self, owner: u64, snapshot: Option<Snapshot>) -> Changes {
        let mut changes = Changes::default();
        let before = self.snapshots.get(&owner);
        if before == snapshot.as_ref() {
            return changes;
        }
        changes.changed = true;
        let cleared_preview = self.previews.remove(&owner).is_some();
        let empty = Snapshot::default();
        let old = before.unwrap_or(&empty);
        let next = snapshot.as_ref().unwrap_or(&empty);
        changes.agent_inputs = cleared_preview
            || before.is_some() != snapshot.is_some()
            || old.nodes != next.nodes
            || old.edges != next.edges;
        // Attaching and reconnecting import history silently, not as new deliveries.
        if before.is_some() {
            let previous: BTreeMap<_, _> = old
                .journal
                .events
                .iter()
                .map(|row| (&row.delivery.event_id, &row.status))
                .collect();
            for row in &next.journal.events {
                if previous.get(&row.delivery.event_id).copied() == Some(&row.status) {
                    continue;
                }
                if let Some(kind) = TransferKind::classify(&row.status, row.pending) {
                    let (id, revision) = (&row.delivery.event_id, row.delivery.edge_revision);
                    let failed = kind == TransferKind::Failed;
                    let arrived = kind == TransferKind::Receipt && self.flights.arrived(id, &row.edge, revision);
                    if !failed {
                        self.flights.flew(id, &row.edge, revision);
                    }
                    changes.transfers.push(Transfer {
                        source: row.delivery.source.clone(),
                        target: row.delivery.target.clone(),
                        event_id: id.clone(),
                        status: row.status.clone(),
                        failed,
                        arrived,
                    });
                }
            }
        }
        for key in old.runs.keys().chain(next.runs.keys()) {
            if old.runs.get(key) != next.runs.get(key) {
                changes.runs.insert(key.clone());
            }
        }
        changes.limits = old.limits != next.limits;
        changes.journal_edges = self
            .journal
            .receive(owner, snapshot.as_ref().map(|s| s.journal.clone()));
        let entries = &self.journal.entries;
        self.flights.retain(|id| entries.contains_key(id));
        if let Some(snapshot) = snapshot {
            self.snapshots.insert(owner, snapshot);
        } else {
            self.snapshots.remove(&owner);
        }
        changes
    }
    pub fn preview_connect(&mut self, owner: u64, params: &Value) -> graph::Result<Edge> {
        let state = self
            .snapshots
            .get(&owner)
            .ok_or("Graph server is not connected")?;
        let from = state
            .nodes
            .iter()
            .find(|n| params["from"] == n.node)
            .ok_or("Choose a node on the same server workspace")?;
        let to = state
            .nodes
            .iter()
            .find(|n| params["to"] == n.node)
            .ok_or("Choose a node on the same server workspace")?;
        let previous = |key: &str| {
            if let Some(edge) = self.previews.get(&owner).and_then(|edges| edges.get(key)) {
                return edge.clone();
            }
            state.edges.iter().find(|e| e.key() == key).cloned()
        };
        let mut edge = graph::connection(params, from, to, previous)?;
        edge.created_revision = previous(&edge.key()).and_then(|e| e.created_revision);
        self.previews
            .entry(owner)
            .or_default()
            .insert(edge.key(), Some(edge.clone()));
        Ok(edge)
    }
    pub fn rollback(&mut self, owner: u64) {
        self.previews.remove(&owner);
    }
    pub fn preview_disconnect(
        &mut self,
        owner: u64,
        source: &str,
        target: &str,
        from_port: &str,
        to_port: &str,
    ) {
        let Some(snapshot) = self.snapshots.get(&owner) else {
            return;
        };
        let mut edges: BTreeMap<_, _> = snapshot
            .edges
            .iter()
            .map(|edge| (edge.key(), edge.clone()))
            .collect();
        let previews = self.previews.entry(owner).or_default();
        for (key, edge) in previews.iter() {
            if let Some(edge) = edge {
                edges.insert(key.clone(), edge.clone());
            } else {
                edges.remove(key);
            }
        }
        for (key, edge) in edges {
            if edge.from == source
                && edge.to == target
                && (from_port.is_empty() || edge.from_port == from_port)
                && (to_port.is_empty() || edge.to_port == to_port)
            {
                previews.insert(key, None);
            }
        }
    }
    /// Godot's dynamic rendering boundary. Rust frontends can access typed
    /// snapshots directly; converting to UI dictionaries never parses JSON again.
    pub fn view(&self) -> Value {
        let mut nodes = BTreeMap::new();
        let mut owners = BTreeMap::new();
        let mut edges = BTreeMap::new();
        let mut queues = BTreeMap::new();
        let mut receipts = Vec::new();
        for (owner, snapshot) in &self.snapshots {
            for node in &snapshot.nodes {
                nodes.insert(&node.node, node);
                owners.insert(&node.node, *owner);
            }
            for edge in &snapshot.edges {
                edges.insert(edge.key(), edge);
            }
            if let Some(previews) = self.previews.get(owner) {
                for (key, edge) in previews {
                    if let Some(edge) = edge {
                        edges.insert(key.clone(), edge);
                    } else {
                        edges.remove(key);
                    }
                }
            }
            queues.extend(snapshot.queues.iter());
            receipts.extend(&snapshot.receipts);
        }
        let event_edges: BTreeMap<_, _> = self
            .journal
            .entries
            .iter()
            .map(|(id, row)| (id, &row.edge))
            .collect();
        json!({"nodes":nodes,"owners":owners,"edges":edges,"queues":queues,"receipts":receipts,
            "event_edges":event_edges,"journal_entries":self.journal.entries})
    }
}

/// Decode text packets in Rust for all transports (including the Godot remote
/// adapter). Integer IDs/checkpoints never make a JSON -> floating-point detour.
pub fn decode_message(bytes: &[u8]) -> graph::Result<Value> {
    if bytes.len() > 8 * 1024 * 1024 {
        return Err("Server message exceeds the size limit".into());
    }
    let message: Value =
        serde_json::from_slice(bytes).map_err(|e| format!("Invalid server message: {e}"))?;
    if !message.is_object() {
        return Err("Invalid server message".into());
    }
    if message["type"] == "topology" {
        if let Some(graph) = message.get("graph") {
            Snapshot::decode(graph.clone())?;
        }
    }
    Ok(message)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn snapshot() -> Value {
        json!({"nodes":[{"node":"t1","provider":"claude"},{"node":"t2","kind":"custom"}],
        "edges":[],"queues":{},"journal":{"events":[]},"limits":{"run_messages":100}})
    }
    fn row(status: &str, pending: bool) -> Value {
        json!({"event_id":"e","source":"t1","target":"t2","edge_revision":1,"edge":"t1/send>t2/in", "pending":pending,
        "status":status,"queued_at":1.,"updated_at":2.})
    }
    #[test]
    fn pi_handoff_then_confirmed_receipt_each_animate_once() {
        let mut state = GraphState::default();
        let mut graph = snapshot();
        state.receive(1, graph.clone()).unwrap();
        for (status, pending) in [("pending: waiting for Pi to admit the message", true), ("received in conversation", false)] {
            graph["journal"]["events"] = json!([row(status, pending)]);
            let changes = state.receive(1, graph.clone()).unwrap();
            assert_eq!(changes.transfers.len(), 1);
            assert_eq!(changes.transfers[0].status, status);
            assert!(state.receive(1, graph.clone()).unwrap().transfers.is_empty());
        }
    }
    #[test]
    fn a_receipt_after_a_reported_transfer_is_marked_arrived() {
        let mut state = GraphState::default();
        let mut graph = snapshot();
        state.receive(1, graph.clone()).unwrap();
        graph["journal"]["events"] = json!([row("delivered to Codex", false)]);
        let sent = state.receive(1, graph.clone()).unwrap();
        assert!(sent.transfers.len() == 1 && !sent.transfers[0].arrived, "the first delivery travels");
        graph["journal"]["events"] = json!([row("received in conversation", false)]);
        let receipt = state.receive(1, graph.clone()).unwrap();
        assert_eq!(receipt.transfers.len(), 1);
        assert!(receipt.transfers[0].arrived && !receipt.transfers[0].failed);

        // Queued handoff, then leaving the queue, then the receipt.
        let mut queued = GraphState::default();
        let mut graph = snapshot();
        queued.receive(1, graph.clone()).unwrap();
        for (status, pending) in [("queued in Codex", true), ("left Codex queue", false)] {
            graph["journal"]["events"] = json!([row(status, pending)]);
            queued.receive(1, graph.clone()).unwrap();
        }
        graph["journal"]["events"] = json!([row("received in conversation", false)]);
        assert!(queued.receive(1, graph).unwrap().transfers[0].arrived);
    }
    #[test]
    fn a_receipt_without_a_reported_transfer_still_travels() {
        // Delivered before this state attached: the baseline is quiet.
        let mut state = GraphState::default();
        let mut graph = snapshot();
        graph["journal"]["events"] = json!([row("delivered to Codex", false)]);
        assert!(state.receive(1, graph.clone()).unwrap().transfers.is_empty());
        graph["journal"]["events"] = json!([row("received in conversation", false)]);
        let changes = state.receive(1, graph.clone()).unwrap();
        assert!(changes.transfers.len() == 1 && !changes.transfers[0].arrived);

        // A message the journal dropped is forgotten; another wire revision travels.
        let mut state = GraphState::default();
        let mut graph = snapshot();
        state.receive(1, graph.clone()).unwrap();
        graph["journal"]["events"] = json!([row("submitted", false)]);
        state.receive(1, graph.clone()).unwrap();
        graph["journal"]["events"] = json!([]);
        state.receive(1, graph.clone()).unwrap();
        let mut again = row("received in conversation", false);
        again["edge_revision"] = json!(2);
        graph["journal"]["events"] = json!([again]);
        assert!(!state.receive(1, graph).unwrap().transfers[0].arrived);
    }
    #[test]
    fn direct_codex_delivery_emits_one_transfer_only_after_acceptance() {
        let mut state = GraphState::default();
        let mut graph = snapshot();
        state.receive(1, graph.clone()).unwrap();
        for (status, pending) in [("queued in Graffitty", true), ("delivery unconfirmed", false)] {
            graph["journal"]["events"] = json!([row(status, pending)]);
            assert!(state.receive(1, graph.clone()).unwrap().transfers.is_empty());
        }
        graph["journal"]["events"] = json!([row("delivered to Codex", false)]);
        let changes = state.receive(1, graph.clone()).unwrap();
        assert_eq!(changes.transfers.len(), 1);
        assert!(!changes.transfers[0].failed);
        assert!(state.receive(1, graph.clone()).unwrap().transfers.is_empty());
        assert!(GraphState::default().receive(1, graph).unwrap().transfers.is_empty());
    }

    #[test]
    fn an_expired_edge_keeps_its_queue_until_the_server_cancels_delivery() {
        let mut state = GraphState::default();
        let mut packet = snapshot();
        packet["edges"] = json!([{"from":"t1","to":"t2","from_port":"send","to_port":"in",
            "send":true,"stop_at":1.0,"revision":1}]);
        packet["queues"]["t2"] = json!([{"source":"t1","target":"t2","source_port":"send",
            "target_port":"in","event_id":"pending","edge_revision":1}]);
        state.receive(1, packet.clone()).unwrap();
        let edge = &state.snapshots[&1].edges[0];
        assert!(crate::graph_flow::wire_paused(edge.muted, edge.stop_at, 2.));
        assert!(!crate::graph_flow::wire_paused(false, None, 2.));
        assert_eq!(state.view()["queues"]["t2"], packet["queues"]["t2"]);
        packet["queues"]["t2"] = json!([]);
        state.receive(1, packet).unwrap();
        let view = state.view();
        assert_eq!(view["queues"]["t2"], json!([]));
        assert_eq!(view["edges"].as_object().unwrap().len(), 1);
        assert_eq!(view["edges"]["t1/send>t2/in"]["stop_at"], 1.0);
    }

    #[test]
    fn transcript_read_pulses_once_and_imported_history_stays_quiet() {
        let mut state = GraphState::default();
        let mut graph = snapshot();
        state.receive(1, graph.clone()).unwrap();
        graph["journal"]["events"] = json!([row("transcript read", false)]);
        let changes = state.receive(1, graph.clone()).unwrap();
        assert_eq!(changes.transfers.len(), 1);
        assert!(!changes.transfers[0].failed);
        assert!(state.receive(1, graph.clone()).unwrap().transfers.is_empty());
        assert!(GraphState::default().receive(1, graph).unwrap().transfers.is_empty());
    }
    #[test]
    fn atomic_receive_rejects_malformed_packets_and_keeps_exact_integers() {
        let mut state = GraphState::default();
        let valid = snapshot();
        state.receive(1, valid.clone()).unwrap();
        let before = state.view();
        for invalid in [
            json!({"nodes":[{"node":"t1","provider":7}]}),
            json!({"edges":[{"from":"t1","to":"t2","send":"yes"}]}),
            json!({"journal":{"events":[row("delivered",false),{"event_id":"missing fields"}]}}),
            json!({"journal":{"by_edge":{"t1/send>t2/in":{
                "total":1, "pending":1, "by_revision":{"1":{"total":1,"pending":1}},
                "delete_scope":{"created_revision":1,"pending_token":5,"history_token":"finished"}
            }}}}),
        ] {
            assert!(state.receive(1, invalid).is_err());
            assert_eq!(state.view(), before);
        }
        let message=decode_message(br#"{"type":"ack","request":9007199254740993,"result":{"checkpoint":{"byte_offset":9007199254740995}}}"#).unwrap();
        assert_eq!(message["request"].as_u64(), Some(9007199254740993));
        assert_eq!(
            message["result"]["checkpoint"]["byte_offset"].as_u64(),
            Some(9007199254740995)
        );
        assert!(decode_message(br#"{"type":"topology","graph":{"queues":[]}}"#).is_err());
    }
    #[test]
    fn revision_counts_include_omitted_rows_without_counting_the_previous_wire() {
        let edge = "t1/send>t2/in";
        let mut graph = snapshot();
        graph["journal"] = json!({
            "events":[row("delivered",false)],"omitted":7,"pending":5,
            "by_edge":{edge:{"total":8,"pending":5,
                "delete_scope":{"created_revision":4,"pending_token":"queued","history_token":"finished"},
                "by_revision":{
                "1":{"total":5,"pending":2},"4":{"total":1,"pending":1},"6":{"total":2,"pending":2}
            }}}
        });
        let mut state = GraphState::default();
        state.receive(1,graph).unwrap();
        let current = state.journal.scoped_snapshot(edge,Some(4));
        assert!(current.events.is_empty());
        assert_eq!((current.pending,current.omitted),(3,3));
        assert_eq!(current.by_edge[edge].delete_scope.as_ref().unwrap().pending_token, "queued");
        let old = state.journal.scoped_snapshot(edge,Some(1));
        assert_eq!((old.events.len(),old.pending,old.omitted),(1,5,7));
        let all = state.journal.snapshot(edge);
        assert_eq!((all.events.len(),all.pending,all.omitted),(1,5,7));
        assert!(old.by_edge.is_empty());
        let duplicate = state.journal.snapshots[&1].clone();
        state.journal.receive(2, Some(duplicate));
        assert!(state.journal.scoped_snapshot(edge,Some(4)).by_edge.is_empty());
    }

    #[test]
    fn newly_imported_cancellation_identifies_the_original_wire() {
        let mut state = GraphState::default();
        let mut snapshot = snapshot();
        state.receive(1, snapshot.clone()).unwrap();
        snapshot["edges"] = json!([{"from":"t1","to":"t2","from_port":"send","to_port":"in","revision":4}]);
        snapshot["journal"]["events"] = json!([row("cancelled: connection changed",false)]);
        let changes = state.receive(1, snapshot).unwrap();
        assert_eq!(changes.transfers.len(), 1);
        let failure = &changes.transfers[0];
        assert!(failure.failed);
        let view = state.view();
        assert_eq!(view["journal_entries"][&failure.event_id]["edge_revision"],1);
        assert_eq!(view["edges"]["t1/send>t2/in"]["revision"],4);
    }

    #[test]
    fn server_limit_changes_refresh_agents_only_when_replacing_a_preview() {
        let mut state = GraphState::default();
        let mut first = json!({"nodes":[{"node":"t1","provider":"claude"},{"node":"t2","provider":"codex"}],
            "limits":{"run_messages":17}});
        let second = json!({"nodes":[{"node":"t3","provider":"codex"}],"limits":{"run_messages":23}});
        assert!(state.receive(1, first.clone()).unwrap().agent_inputs);
        assert!(state.receive(2, second).unwrap().agent_inputs);
        assert_eq!(state.snapshots[&1].limits["run_messages"], 17);
        first["limits"]["run_messages"] = json!(5);
        let changed = state.receive(1, first.clone()).unwrap();
        assert!(changed.limits && !changed.agent_inputs);
        assert_eq!(state.snapshots[&1].limits["run_messages"], 5);
        let connect = json!({"from":"t1","to":"t2","send":true});
        state.preview_connect(1, &connect).unwrap();
        first["limits"]["pending_per_node"] = json!(7);
        let replaced = state.receive(1, first.clone()).unwrap();
        assert!(replaced.limits && replaced.agent_inputs);
        assert!(state.view()["edges"].as_object().unwrap().is_empty());
        assert!(!state.receive(1, first).unwrap().changed);
        assert!(state.replace(1, None).agent_inputs);
        assert!(state.preview_connect(1, &connect).is_err());
        assert_eq!(state.snapshots[&2].limits["run_messages"], 23);
    }

    #[test]
    fn previews_stay_visual_and_other_workspaces_survive_rejection() {
        let mut state = GraphState::default();
        let first =
            json!({"nodes":[{"node":"t1","provider":"claude"},{"node":"t2","provider":"codex"}]});
        let second =
            json!({"nodes":[{"node":"t3","provider":"claude"},{"node":"t4","provider":"codex"}]});
        state.receive(1, first.clone()).unwrap();
        state.receive(2, second).unwrap();
        let first_edge = state
            .preview_connect(1, &json!({"from":"t1","to":"t2","send":true}))
            .unwrap();
        let second_edge = state
            .preview_connect(2, &json!({"from":"t3","to":"t4","send":true}))
            .unwrap();
        assert_eq!(state.view()["edges"].as_object().unwrap().len(), 2);
        assert!(state.snapshots[&1].edges.is_empty());
        assert!(state.snapshots[&1].queues.is_empty());
        state.rollback(1);
        assert!(state.view()["edges"].get(first_edge.key()).is_none());
        assert!(state.view()["edges"].get(second_edge.key()).is_some());
        state.preview_disconnect(2, "t3", "t4", "send", "in");
        assert!(state.view()["edges"].as_object().unwrap().is_empty());
        state.rollback(2);
        let mut accepted = first;
        accepted["edges"] = json!([first_edge]);
        accepted["edges"][0]["created_revision"] = json!(5);
        state.receive(1, accepted).unwrap();
        assert_eq!(state.view()["edges"].as_object().unwrap().len(), 1);
        let params = json!({"from":"t1","to":"t2","send":true,"muted":true});
        assert_eq!(state.preview_connect(1, &params).unwrap().created_revision,Some(5));
        state.preview_disconnect(1, "t1", "t2", "send", "in");
        assert_eq!(state.preview_connect(1, &params).unwrap().created_revision,None);
    }
    #[test]
    fn imports_are_quiet_live_transitions_once_and_owners_stay_isolated() {
        let mut state = GraphState::default();
        let mut first = snapshot();
        first["journal"]["events"] = json!([row("delivered", false)]);
        assert!(
            state
                .receive(1, first.clone())
                .unwrap()
                .transfers
                .is_empty()
        );
        assert!(!state.receive(1, first.clone()).unwrap().changed);
        first["journal"]["events"] = json!([row("cancelled: removed", false)]);
        let changes = state.receive(1, first.clone()).unwrap();
        assert_eq!(changes.transfers.len(), 1);
        assert!(changes.transfers[0].failed);
        let mut second = snapshot();
        second["nodes"] = json!([{"node":"t3","kind":"custom"}]);
        state.receive(2, second).unwrap();
        state.receive(1, json!({})).unwrap();
        assert_eq!(state.view()["owners"]["t3"], 2);
        assert!(state.view()["nodes"].get("t1").is_none());
        assert!(state.journal.entries.is_empty());
        assert!(state.receive(1, first).unwrap().transfers.is_empty());
    }

    #[test]
    fn cross_server_connect_is_rejected_while_custom_node_ports_stay_scoped() {
        let mut state = GraphState::default();
        let custom_node = |id: &str| {
            json!({
                "node": id,
                "kind": "custom",
                "manifest": {
                    "name": "Remote test node",
                    "inputs": [{"id": "in"}],
                    "outputs": [{"id": "out"}]
                }
            })
        };
        state.receive(1, json!({"nodes": [custom_node("t101"), custom_node("t102")]})).unwrap();
        state.receive(2, json!({"nodes": [custom_node("t201")]})).unwrap();
        state.receive(3, json!({"nodes": [custom_node("t301")]})).unwrap();

        let view = state.view();
        assert_eq!(view["nodes"]["t101"]["manifest"]["name"], "Remote test node");
        assert_eq!(view["owners"]["t101"], 1);
        assert_eq!(view["owners"]["t201"], 2);
        assert_eq!(view["owners"]["t301"], 3);

        // Cross-workspace connection between server 1 and server 2 is rejected.
        let denied = state.preview_connect(
            1,
            &json!({"from": "t101", "to": "t201", "from_port": "out", "to_port": "in"}),
        );
        assert_eq!(denied.unwrap_err(), "Choose a node on the same server workspace");

        // Same-server connection between registered custom ports succeeds.
        let edge = state
            .preview_connect(
                1,
                &json!({"from": "t101", "to": "t102", "from_port": "out", "to_port": "in"}),
            )
            .unwrap();
        assert_eq!(edge.key(), "t101/out>t102/in");

        // Detaching server 1 removes only server 1's nodes and previews, leaving 2 and 3 intact.
        state.receive(1, json!({})).unwrap();
        let after = state.view();
        assert!(after["nodes"].get("t101").is_none());
        assert!(after["edges"].as_object().unwrap().is_empty());
        assert_eq!(after["owners"]["t201"], 2);
        assert_eq!(after["owners"]["t301"], 3);
    }

    /// Mirrors `client_scenarios/remote_client.gd` remote graph assertions:
    /// remote edges, node socket manifests, connection ownership, and
    /// post-connect `status == "busy"` transitions propagate cleanly.
    #[test]
    fn remote_graph_preserves_owner_manifest_edges_and_post_connect_status_updates() {
        let mut state = GraphState::default();
        let manifest = json!({
            "name": "Remote agent",
            "inputs": [{"id": "in"}],
            "outputs": [{"id": "out"}]
        });
        let initial = json!({
            "nodes": [
                {"node": "t1", "kind": "custom", "status": "idle", "manifest": manifest},
                {"node": "t2", "kind": "custom", "status": "idle", "manifest": manifest}
            ],
            "edges": [
                {"from": "t1", "from_port": "out", "to": "t2", "to_port": "in", "revision": 1}
            ]
        });
        let first = state.receive(7, initial).unwrap();
        assert!(first.changed);
        let view = state.view();
        assert_eq!(view["edges"].as_object().unwrap().len(), 1);
        assert_eq!(view["nodes"]["t1"]["manifest"]["name"], "Remote agent");
        assert_eq!(view["owners"]["t1"], 7);
        assert_eq!(view["owners"]["t2"], 7);
        assert_eq!(view["nodes"]["t1"]["status"], "idle");

        // Post-connect node status update reaches the client without dropping manifest or edges.
        let busy = json!({
            "nodes": [
                {"node": "t1", "kind": "custom", "status": "busy", "manifest": manifest},
                {"node": "t2", "kind": "custom", "status": "idle", "manifest": manifest}
            ],
            "edges": [
                {"from": "t1", "from_port": "out", "to": "t2", "to_port": "in", "revision": 1}
            ]
        });
        let updated = state.receive(7, busy).unwrap();
        assert!(updated.changed);
        let after = state.view();
        assert_eq!(after["nodes"]["t1"]["status"], "busy");
        assert_eq!(after["nodes"]["t1"]["manifest"]["name"], "Remote agent");
        assert_eq!(after["edges"].as_object().unwrap().len(), 1);
        assert_eq!(after["owners"]["t1"], 7);
    }
}
