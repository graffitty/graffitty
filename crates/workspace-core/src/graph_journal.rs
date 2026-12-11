//! Server-owned, metadata-only delivery history. Payloads never enter snapshots.
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet, VecDeque};

const HISTORY_LIMIT: usize = 200;
const TRANSITION_LIMIT: usize = 20;

pub(crate) struct Journal {
    history_limit: usize,
    transition_limit: usize,
    entries: BTreeMap<String, Value>,
    finished: VecDeque<String>,
}

impl Default for Journal {
    fn default() -> Self { Self::with_limits(HISTORY_LIMIT, TRANSITION_LIMIT) }
}
impl Journal {
    pub fn with_limits(history_limit: usize, transition_limit: usize) -> Self {
        Self { history_limit, transition_limit, entries: BTreeMap::new(), finished: VecDeque::new() }
    }
    pub fn native_pending(&self, id: &str) -> bool {
        self.entries
            .get(id)
            .is_some_and(|row| row["pending"] == true && matches!(row["status"].as_str(), Some("queued in Codex" | "queue acceptance unconfirmed")))
    }
    pub fn contains(&self, id: &str) -> bool { self.entries.contains_key(id) }
    /// Still waiting in Graffitty: queued, or waiting with a stated reason.
    pub fn queued_here(&self, id: &str) -> bool {
        self.entries.get(id).is_some_and(|row| row["pending"] == true
            && row["status"].as_str().is_some_and(|s| s == "queued in Graffitty" || s.starts_with("waiting: ")))
    }

    pub fn cancellation_requested(&self, id: &str) -> bool {
        self.entries.get(id).is_some_and(|row| row["pending"] == true &&
            row["status"].as_str().is_some_and(|s| s.starts_with("cancellation pending: ")))
    }

    pub fn matching_ids(&self, edge: &str, revision: u64, pending: bool, ids: Option<&HashSet<String>>) -> HashSet<String> {
        self.entries.iter().filter(|(id, row)| row["edge"] == edge
            && row["edge_revision"].as_u64().is_some_and(|r| r >= revision)
            && row["pending"] == pending && ids.is_none_or(|ids| ids.contains(*id)))
            .map(|(id, _)| id.clone()).collect()
    }

    pub fn remove_finished(&mut self, ids: &HashSet<String>) {
        self.finished.retain(|id| !ids.contains(id));
        self.entries.retain(|id, _| !ids.contains(id));
    }

    pub fn request_removal(&mut self, ids: &HashSet<String>, queued: &HashSet<String>) {
        for id in ids {
            if self.cancellation_requested(id) { continue; }
            if let Some(event) = self.entries.get(id).cloned() {
                if queued.contains(id) { self.record(&event, "cancelled: user request", false); }
                else { self.record(&event, "cancellation pending: user request", true); }
            }
        }
    }

    /// Keep pending native submissions and queued events with their receiver.
    /// A queued event may already have a prompt-start transition before RPC ack.
    pub fn transfer_pending(&mut self, receivers: &HashSet<String>, queued: &HashSet<String>, target: &mut Self) -> HashSet<String> {
        let mut moved = HashSet::new();
        self.entries.retain(|id, entry| {
            if entry["target"].as_str().is_some_and(|target| receivers.contains(target)) && (entry["pending"] == true || queued.contains(id)) {
                target.entries.insert(id.clone(), entry.take());
                moved.insert(id.clone());
                false
            } else { true }
        });
        self.finished.retain(|id| {
            if !moved.contains(id) { return true; }
            target.finished.push_back(id.clone());
            false
        });
        target.trim();
        moved
    }

    fn trim(&mut self) {
        while self.finished.len() > self.history_limit {
            self.entries.remove(&self.finished.pop_front().unwrap());
        }
    }

    pub fn started(&mut self, target: &str, prompt: &str) {
        let header = prompt.lines().next().unwrap_or("");
        if !header.starts_with("[Graffitty ") || !header.ends_with(']') {
            return;
        }
        let Some(id) = header
            .split_once("; event ")
            .and_then(|(_, tail)| tail.split_once("; run "))
            .map(|(id, _)| id)
        else {
            return;
        };
        self.confirm(target, id);
    }
    pub fn confirm(&mut self, target: &str, id: &str) {
        if let Some(row) = self
            .entries
            .get(id)
            .filter(|row| row["target"] == target)
            .cloned()
        {
            self.record(&row, "received in conversation", false);
        }
    }
    pub fn record(&mut self, event: &Value, status: &str, pending: bool) {
        let Some(id) = event["event_id"].as_str() else {
            return;
        };
        let now = super::graph::now();
        let entry = self.entries.entry(id.into()).or_insert_with(|| {
            json!({
                "event_id":id,"source":event["source"],"target":event["target"],
                "source_port":event["source_port"],"target_port":event["target_port"],
                "edge":super::graph::event_key(event),"edge_revision":event["edge_revision"],"run_id":event["run_id"],
                "kind":event.get("kind").unwrap_or(&event["type"]),
                "queued_at":event.get("created").cloned().unwrap_or(json!(now)),"transitions":[],
            })
        });
        // The prompt-start hook can arrive before the queue RPC finishes.
        if entry["status"] == "received in conversation" {
            return;
        }
        let status: String = status.chars().take(256).collect();
        if entry["status"] == status && entry["pending"] == pending {
            return;
        }
        entry["status"] = json!(status);
        entry["pending"] = json!(pending);
        entry["updated_at"] = json!(now);
        let transitions = entry["transitions"].as_array_mut().unwrap();
        transitions.push(json!({"at":now,"status":status}));
        if transitions.len() > self.transition_limit {
            transitions.remove(0);
        }
        self.finished.retain(|value| value != id);
        if !pending {
            self.finished.push_back(id.into());
        }
        self.trim();
    }

    pub fn snapshot(&self, edge: &str) -> Value {
        let mut rows: Vec<_> = self
            .entries
            .values()
            .filter(|row| edge.is_empty() || row["edge"] == edge)
            .cloned()
            .collect();
        let mut by_edge = BTreeMap::<_, graffitty_protocol::graph::EdgeCounts>::new();
        for row in &rows {
            let counts = by_edge.entry(row["edge"].as_str().unwrap().to_owned()).or_default();
            let revision = row["edge_revision"].as_u64().expect("journal event has an edge revision");
            for count in [&mut counts.all, counts.by_revision.entry(revision).or_default()] {
                count.total += 1;
                count.pending += u64::from(row["pending"] == true);
            }
        }
        let pending = rows.iter().filter(|row| row["pending"] == true).count();
        let total = rows.len();
        rows.sort_by(|a, b| {
            b["pending"]
                .as_bool()
                .cmp(&a["pending"].as_bool())
                .then_with(|| {
                    b["queued_at"]
                        .as_f64()
                        .unwrap_or(0.0)
                        .total_cmp(&a["queued_at"].as_f64().unwrap_or(0.0))
                })
        });
        let mut budget = 3 * 1024 * 1024;
        let mut selected = Vec::new();
        for row in rows {
            let bytes = row.to_string().len();
            if selected.len() >= 1000 || bytes > budget {
                break;
            }
            budget -= bytes;
            selected.push(row);
        }
        selected.sort_by(|a, b| {
            b["queued_at"]
                .as_f64()
                .unwrap_or(0.0)
                .total_cmp(&a["queued_at"].as_f64().unwrap_or(0.0))
        });
        json!({"pending":pending,"omitted":total-selected.len(),"events":selected,
            "history_limit":self.history_limit,"transition_limit":self.transition_limit,"by_edge":by_edge})
    }
}
