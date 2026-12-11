//! Apply typed graph updates for all frontends, independent of transport.
//! Reject an invalid packet before changing state.
//!
//! The workspace server handles delivery, permissions, retention, and revisions.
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
        result.omitted = total.saturating_sub(result.events.len() as u64);
        result
    }
}
#[derive(Default)]
pub struct GraphState {
    pub snapshots: BTreeMap<u64, Snapshot>,
    pub journal: JournalCache,
    previews: BTreeMap<u64, BTreeMap<String, Option<Edge>>>,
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
                let handoff = matches!(row.status.as_str(), "queued in Codex" | "pending: queued in OpenCode" | "pending: waiting for Pi to admit the message");
                if (row.pending && !handoff) || previous.get(&row.delivery.event_id).copied() == Some(&row.status)
                {
                    continue;
                }
                let failed = row.status.starts_with("failed") || row.status.starts_with("cancel");
                if failed || handoff
                    || matches!(
                        row.status.as_str(),
                        "sent to receiver" | "submitted" | "delivered" | "received in conversation" | "read from inbox" | "transcript read"
                    )
                {
                    changes.transfers.push(Transfer {
                        source: row.delivery.source.clone(),
                        target: row.delivery.target.clone(),
                        event_id: row.delivery.event_id.clone(),
                        status: row.status.clone(),
                        failed,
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
            "by_edge":{edge:{"total":8,"pending":5,"by_revision":{
                "1":{"total":5,"pending":2},"4":{"total":1,"pending":1},"6":{"total":2,"pending":2}
            }}}
        });
        let mut state = GraphState::default();
        state.receive(1,graph).unwrap();
        let current = state.journal.scoped_snapshot(edge,Some(4));
        assert!(current.events.is_empty());
        assert_eq!((current.pending,current.omitted),(3,3));
        let old = state.journal.scoped_snapshot(edge,Some(1));
        assert_eq!((old.events.len(),old.pending,old.omitted),(1,5,7));
        let all = state.journal.snapshot(edge);
        assert_eq!((all.events.len(),all.pending,all.omitted),(1,5,7));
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
}
