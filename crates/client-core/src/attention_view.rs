//! What one server connection shows of agent attention: which panes are on
//! screen, which events that makes seen, and which read receipts to send.
//!
//! The same steps as Godot's `AgentAttention.gd` refresh, for one connection:
//! merge the session's graph with the catalog by activity revision, count an
//! event as displayed only when the on-screen pane's own row carries it, and
//! retry each pending receipt until the server's own evidence settles it.
//! `AgentAttention` keeps the projection and the pending reads.
use crate::agent_attention::AgentAttention;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};
use std::time::{Duration, Instant};

/// Godot's `REPAIR_INTERVAL`: a sent receipt is retried this long after its reply.
pub const RETRY: Duration = Duration::from_secs(1);
/// Receipts in flight at once; the rest of the connection stays free for terminal actions.
const IN_FLIGHT: usize = 8;

/// One connection's state, as the frontend has it at a refresh.
pub struct Observation<'a> {
    /// The attached session.
    pub workspace: &'a str,
    /// The session's graph snapshot (`{"nodes": [{"node": "tN", ...}]}`).
    pub graph: &'a Value,
    /// The server's `session_list` sessions, with their `agents` rows.
    pub sessions: &'a Value,
    pub catalog_revision: u64,
    /// The connection is authenticated and its catalog and graph describe `workspace`.
    pub ready: bool,
    /// Every pane in the attached session's layout.
    pub live: &'a [u64],
    /// Panes the user can see now: the active tab's presented panes while the
    /// window is in view, else none.
    pub visible: &'a [u64],
}

/// A read receipt to send as `agent.seen` with `target: "t{pane}"`.
#[derive(Debug, PartialEq, Eq)]
pub struct Receipt {
    pub pane: u64,
    pub event: String,
}

#[derive(Default)]
struct Catalog {
    revision: u64,
    /// Agent pane → the session the catalog places it in.
    destinations: BTreeMap<u64, String>,
}

#[derive(Default)]
pub struct AttentionView {
    core: AgentAttention,
    /// The newest row per scoped pane, from the last refresh.
    activity: BTreeMap<String, Value>,
    catalog: Option<Catalog>,
    /// Event → when its reply arrived (None while the request is in flight).
    acknowledging: BTreeMap<String, Option<Instant>>,
}

fn scoped(session: &str, pane: u64) -> String {
    format!("{session}/{pane}")
}

fn revision(row: &Value) -> u64 {
    row["activity_revision"].as_u64().unwrap_or(0)
}

/// `AgentAttention._newer`: no current row, or a later activity revision.
fn newer(candidate: &Value, current: Option<&Value>) -> bool {
    current.is_none_or(|current| revision(candidate) > revision(current))
}

impl Catalog {
    /// `AgentAttention.outside_catalog`: the complete inventory places this
    /// pane in another session, and no newer graph evidence says otherwise.
    fn excludes(&self, pane: u64, session: &str, row: &Value) -> bool {
        revision(row) <= self.revision && self.destinations.get(&pane).map(String::as_str) != Some(session)
    }
}

impl AttentionView {
    /// Applies one observation. Returns whether a tab marker changed.
    pub fn refresh(&mut self, view: &Observation, now: Instant) -> bool {
        self.acknowledging.retain(|_, replied| replied.is_none_or(|at| now.duration_since(at) < RETRY));
        let sessions_known = view.sessions.is_array();
        let ready = view.ready && sessions_known;
        let sessions = view.sessions.as_array().map(Vec::as_slice).unwrap_or_default();
        if ready && self.catalog.as_ref().is_none_or(|c| view.catalog_revision >= c.revision) {
            let mut destinations = BTreeMap::new();
            for session in sessions {
                for agent in session["agents"].as_array().into_iter().flatten() {
                    if let (Some(pane), Some(id)) = (agent["pane"].as_u64(), session["id"].as_str()) {
                        destinations.insert(pane, id.to_owned());
                    }
                }
            }
            self.catalog = Some(Catalog { revision: view.catalog_revision, destinations });
        }
        let mut nodes: BTreeMap<String, Value> = BTreeMap::new();
        let mut live: HashSet<String> = view.live.iter().map(|&pane| scoped(view.workspace, pane)).collect();
        let merge = |session: &str, pane: u64, row: &Value, nodes: &mut BTreeMap<String, Value>| {
            let key = scoped(session, pane);
            if newer(row, nodes.get(&key)) {
                let mut row = row.clone();
                row["wire"] = json!(pane);
                nodes.insert(key, row);
            }
        };
        // The attached session's graph, then its catalog rows when newer.
        let mut shown: BTreeMap<u64, Value> = BTreeMap::new();
        for row in view.graph["nodes"].as_array().into_iter().flatten() {
            let Some(pane) = row["node"].as_str().and_then(graffitty_protocol::pane_id::parse) else { continue };
            if self.catalog.as_ref().is_some_and(|c| c.excludes(pane, view.workspace, row)) {
                continue;
            }
            merge(view.workspace, pane, row, &mut nodes);
            shown.insert(pane, row.clone());
        }
        if ready {
            for session in sessions {
                let Some(id) = session["id"].as_str() else { continue };
                for agent in session["agents"].as_array().into_iter().flatten() {
                    let Some(pane) = agent["pane"].as_u64() else { continue };
                    if id == view.workspace && newer(agent, shown.get(&pane)) {
                        shown.insert(pane, agent.clone());
                    }
                    live.insert(scoped(id, pane));
                    let mut row = agent.clone();
                    row["program_status"] = agent["program"].clone();
                    merge(id, pane, &row, &mut nodes);
                }
            }
        }
        // A retained layout can outlive the inventory entry of a closed or moved pane.
        for (key, prior) in &self.activity {
            if nodes.contains_key(key) {
                continue;
            }
            let Some((session, pane)) = key.rsplit_once('/').and_then(|(s, p)| Some((s, p.parse::<u64>().ok()?))) else { continue };
            if self.catalog.as_ref().is_some_and(|c| c.excludes(pane, session, prior)) {
                nodes.insert(key.clone(), json!({"wire": pane}));
            }
        }
        let mut visible = HashSet::new();
        for (key, row) in nodes.iter_mut() {
            if let Some(prior) = self.activity.get(key)
                && newer(prior, Some(row))
            {
                *row = prior.clone();
            }
        }
        if ready {
            // Only the attached session's own rows describe what the user saw.
            for &pane in view.visible {
                let key = scoped(view.workspace, pane);
                let (Some(event), Some(row)) = (shown.get(&pane).map(|r| &r["attention"]["event"]), nodes.get(&key)) else { continue };
                if event.is_string() && &row["attention"]["event"] == event {
                    visible.insert(key);
                }
            }
        }
        let observed = Value::Object(nodes.iter().map(|(k, v)| (k.clone(), v.clone())).collect());
        let mut changed = self.core.observe(&observed, &visible, &live);
        self.activity = nodes;
        if ready {
            let mut rows = serde_json::Map::new();
            if self.core.has_pending() {
                for session in sessions {
                    for agent in session["agents"].as_array().into_iter().flatten() {
                        if let Some(pane) = agent["pane"].as_u64() {
                            rows.insert(pane.to_string(), agent.clone());
                        }
                    }
                }
            }
            changed |= self.core.reconcile_inventory(view.catalog_revision, &Value::Object(rows));
        }
        changed
    }

    /// Receipts to send now; each is marked in flight until `replied`.
    pub fn receipts(&mut self) -> Vec<Receipt> {
        let mut out = Vec::new();
        for receipt in self.core.acknowledgements().as_array().into_iter().flatten() {
            let (Some(key), Some(event)) = (receipt["key"].as_str(), receipt["event"].as_str()) else { continue };
            if self.acknowledging.contains_key(event) {
                continue;
            }
            if self.acknowledging.len() >= IN_FLIGHT {
                break;
            }
            let Some(pane) = self.activity.get(key).and_then(|row| row["wire"].as_u64()) else { continue };
            self.acknowledging.insert(event.to_owned(), None);
            out.push(Receipt { pane, event: event.to_owned() });
        }
        out
    }

    /// A receipt's reply (or failure) arrived: retry after `RETRY` unless the
    /// server's own snapshot has settled it by then.
    pub fn replied(&mut self, event: &str, now: Instant) {
        if let Some(at) = self.acknowledging.get_mut(event) {
            *at = Some(now);
        }
    }

    /// A lost connection drops replies still in flight; they retry on the next one.
    pub fn disconnected(&mut self) {
        self.acknowledging.clear();
    }

    /// `{state: "waiting" | "completed" | "", count}` for panes of the attached session.
    pub fn marker(&self, workspace: &str, panes: impl IntoIterator<Item = u64>) -> Value {
        let keys: Vec<String> = panes.into_iter().map(|pane| scoped(workspace, pane)).collect();
        self.core.marker(keys.iter().map(String::as_str))
    }

    /// The effective attention of a catalog row, with pending reads applied,
    /// read-only (Agents.refresh_body's `project_attention`).
    pub fn projected(&self, value: &Value) -> Value {
        self.core.projected_attention(value)
    }

    /// The effective attention of a catalog row, with pending reads applied.
    pub fn project_attention(&mut self, value: &Value) -> Value {
        self.core.project_attention(value)
    }
}

/// `AgentAttention.describe`: the tab tooltip's attention line.
pub fn describe(marker: &Value) -> String {
    let count = marker["count"].as_u64().unwrap_or(0);
    let plural = if count == 1 { "" } else { "s" };
    match marker["state"].as_str() {
        Some("waiting") => format!("{count} agent{plural} awaiting input"),
        Some("completed") => format!("{count} unseen agent completion{plural}"),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::{AttentionView, Observation, Receipt, RETRY, describe};
    use serde_json::{Value, json};
    use std::time::{Duration, Instant};

    const FIRST: &str = "00000000-0000-4000-8000-000000000001";
    const SECOND: &str = "00000000-0000-4000-8000-000000000002";

    fn attention(event: &str, kind: &str, seen: bool, revision: u64) -> Value {
        json!({"attention": {"event": event, "kind": kind, "seen": seen}, "activity_revision": revision})
    }
    fn graph(rows: &[(u64, Value)]) -> Value {
        json!({"nodes": rows.iter().map(|(pane, row)| {
            let mut row = row.clone();
            row["node"] = json!(format!("t{pane}"));
            row
        }).collect::<Vec<_>>()})
    }
    fn catalog(rows: &[(&str, u64, Value)]) -> Value {
        let mut sessions: Vec<Value> = Vec::new();
        for (session, pane, row) in rows {
            let mut row = row.clone();
            row["pane"] = json!(pane);
            match sessions.iter_mut().find(|s| s["id"] == *session) {
                Some(s) => s["agents"].as_array_mut().unwrap().push(row),
                None => sessions.push(json!({"id": session, "agents": [row]})),
            }
        }
        Value::Array(sessions)
    }
    fn observe<'a>(graph: &'a Value, sessions: &'a Value, live: &'a [u64], visible: &'a [u64]) -> Observation<'a> {
        Observation { workspace: "main", graph, sessions, catalog_revision: 1, ready: true, live, visible }
    }

    #[test]
    fn visiting_a_wait_reads_only_that_uuid_and_detaching_preserves_the_next_result() {
        let mut view = AttentionView::default();
        let now = Instant::now();
        let empty = json!({"state":"", "count":0});
        let completed = json!({"state":"completed", "count":1});
        let next = "00000000-0000-4000-8000-000000000003";
        for (event, kind, revision, visible, expected) in [
            (FIRST, "completed", 2, 2, "1 unseen agent completion"),
            (SECOND, "waiting", 3, 2, "1 agent awaiting input"),
            (SECOND, "waiting", 3, 1, ""),
            (SECOND, "waiting", 3, 2, ""),
            (next, "completed", 4, 2, "1 unseen agent completion"),
        ] {
            let row = attention(event, kind, false, revision);
            let g = graph(&[(1, row.clone())]);
            let s = catalog(&[("main", 1, row)]);
            view.refresh(&observe(&g, &s, &[1, 2], &[visible]), now);
            assert_eq!(describe(&view.marker("main", [1])), expected);
            assert_eq!(view.marker("main", [2]), empty);
            if visible == 1 {
                assert_eq!(view.receipts(), [Receipt { pane: 1, event: SECOND.into() }]);
            }
            assert!(view.receipts().is_empty());
        }
        view.refresh(&observe(&graph(&[]), &Value::Null, &[1, 2], &[2]), now);
        assert_eq!(view.marker("main", [1]), completed);
        assert!(view.receipts().is_empty());
    }

    #[test]
    fn an_unseen_completion_marks_its_tab_until_it_is_on_screen() {
        let mut view = AttentionView::default();
        let now = Instant::now();
        let g = graph(&[(1, attention(FIRST, "completed", false, 2))]);
        let s = catalog(&[("main", 1, attention(FIRST, "completed", false, 2))]);
        assert!(view.refresh(&observe(&g, &s, &[1, 2], &[]), now));
        assert_eq!(view.marker("main", [1, 2]), json!({"state": "completed", "count": 1}));
        assert!(view.receipts().is_empty());
        // Looking at it reads it at once and sends one receipt.
        assert!(view.refresh(&observe(&g, &s, &[1, 2], &[1]), now));
        assert_eq!(view.marker("main", [1, 2]), json!({"state": "", "count": 0}));
        assert_eq!(view.receipts(), [Receipt { pane: 1, event: FIRST.into() }]);
        assert!(view.receipts().is_empty(), "one receipt in flight per event");
        // Without the server's own evidence it retries after the reply.
        view.replied(FIRST, now);
        view.refresh(&observe(&g, &s, &[1, 2], &[]), now + RETRY / 2);
        assert!(view.receipts().is_empty());
        view.refresh(&observe(&g, &s, &[1, 2], &[]), now + RETRY);
        assert_eq!(view.receipts().len(), 1);
    }

    #[test]
    fn server_evidence_settles_the_read() {
        let mut view = AttentionView::default();
        let now = Instant::now();
        let g = graph(&[(1, attention(FIRST, "completed", false, 2))]);
        let s = catalog(&[("main", 1, attention(FIRST, "completed", false, 2))]);
        view.refresh(&observe(&g, &s, &[1], &[1]), now);
        assert_eq!(view.receipts().len(), 1);
        let g = graph(&[(1, attention(FIRST, "completed", true, 3))]);
        let s = catalog(&[("main", 1, attention(FIRST, "completed", true, 3))]);
        view.refresh(&observe(&g, &s, &[1], &[]), now + Duration::from_secs(5));
        assert!(view.receipts().is_empty());
        assert_eq!(view.marker("main", [1]), json!({"state": "", "count": 0}));
    }

    #[test]
    fn waiting_wins_and_away_sessions_count_but_are_not_read() {
        let mut view = AttentionView::default();
        let g = graph(&[(1, attention(FIRST, "completed", false, 2)), (2, attention(SECOND, "waiting", false, 2))]);
        let s = catalog(&[("main", 1, attention(FIRST, "completed", false, 2)), ("main", 2, attention(SECOND, "waiting", false, 2)), ("away", 7, attention("e3", "completed", false, 1))]);
        view.refresh(&observe(&g, &s, &[1, 2], &[]), Instant::now());
        assert_eq!(view.marker("main", [1, 2]), json!({"state": "waiting", "count": 1}));
        assert_eq!(view.marker("away", [7]), json!({"state": "completed", "count": 1}));
        assert_eq!(describe(&view.marker("main", [1, 2])), "1 agent awaiting input");
        assert_eq!(describe(&json!({"state": "completed", "count": 2})), "2 unseen agent completions");
        assert_eq!(describe(&json!({"state": "", "count": 0})), "");
    }

    #[test]
    fn a_visible_pane_reads_only_the_event_its_own_row_displays() {
        let mut view = AttentionView::default();
        // The catalog has a newer event than the graph the pane displays.
        let g = graph(&[(1, attention(FIRST, "completed", false, 2))]);
        let s = catalog(&[("main", 1, attention(SECOND, "completed", false, 5))]);
        view.refresh(&observe(&g, &s, &[1], &[1]), Instant::now());
        // The catalog row is the newest view of this session, so it is the one shown.
        assert_eq!(view.receipts(), [Receipt { pane: 1, event: SECOND.into() }]);
        // A connection that is not ready reads nothing.
        let mut view = AttentionView::default();
        let s = catalog(&[("main", 1, attention(FIRST, "completed", false, 2))]);
        let unready = Observation { ready: false, ..observe(&g, &s, &[1], &[1]) };
        view.refresh(&unready, Instant::now());
        assert!(view.receipts().is_empty());
        assert_eq!(view.marker("main", [1]), json!({"state": "completed", "count": 1}));
    }

    #[test]
    fn a_graph_row_the_catalog_places_elsewhere_is_ignored() {
        let mut view = AttentionView::default();
        let g = graph(&[(1, attention(FIRST, "completed", false, 1))]);
        let s = catalog(&[("other", 1, attention(FIRST, "completed", false, 1))]);
        view.refresh(&observe(&g, &s, &[1], &[1]), Instant::now());
        assert!(view.receipts().is_empty(), "the moved pane's event is not on screen here");
        assert_eq!(view.marker("other", [1]), json!({"state": "completed", "count": 1}));
    }

    #[test]
    fn cross_session_local_read_remote_receipt_and_disconnect_retry() {
        let mut view = AttentionView::default();
        let now = Instant::now();
        let empty = graph(&[]);

        // Turn 1 finishes on "main" while this client looks at another session ("elsewhere").
        let turn1_unread = attention(FIRST, "completed", false, 2);
        let sessions_t1 = catalog(&[("main", 1, turn1_unread.clone())]);
        let away = Observation {
            workspace: "elsewhere",
            graph: &empty,
            sessions: &sessions_t1,
            catalog_revision: 1,
            ready: true,
            live: &[2],
            visible: &[2],
        };
        assert!(view.refresh(&away, now));
        assert_eq!(view.marker("main", [1]), json!({"state": "completed", "count": 1}));
        assert_eq!(view.projected(&turn1_unread["attention"])["seen"], json!(false));
        assert!(view.receipts().is_empty(), "looking at another session must not read main");

        // Switching to "main" and viewing pane 1 reads turn 1 optimistically and emits one receipt.
        let graph_t1 = graph(&[(1, turn1_unread.clone())]);
        assert!(view.refresh(&observe(&graph_t1, &sessions_t1, &[1], &[1]), now));
        assert_eq!(view.marker("main", [1]), json!({"state": "", "count": 0}));
        assert_eq!(view.projected(&turn1_unread["attention"])["seen"], json!(true));
        assert_eq!(view.receipts(), [Receipt { pane: 1, event: FIRST.into() }]);
        assert!(view.receipts().is_empty());

        // Losing the connection drops in-flight receipts so the next connection retries immediately.
        view.disconnected();
        assert_eq!(view.receipts(), [Receipt { pane: 1, event: FIRST.into() }]);

        // Server settles turn 1 as seen.
        let turn1_seen = attention(FIRST, "completed", true, 3);
        let graph_t1_seen = graph(&[(1, turn1_seen.clone())]);
        let sessions_t1_seen = catalog(&[("main", 1, turn1_seen)]);
        view.refresh(&observe(&graph_t1_seen, &sessions_t1_seen, &[1], &[1]), now + Duration::from_secs(1));
        assert!(view.receipts().is_empty());

        // Client returns to "elsewhere"; turn 2 finishes with a fresh unread event.
        let turn2_unread = attention(SECOND, "completed", false, 4);
        let sessions_t2 = catalog(&[("main", 1, turn2_unread.clone())]);
        let away_t2 = Observation {
            workspace: "elsewhere",
            graph: &empty,
            sessions: &sessions_t2,
            catalog_revision: 2,
            ready: true,
            live: &[2],
            visible: &[2],
        };
        assert!(view.refresh(&away_t2, now + Duration::from_secs(2)));
        assert_eq!(view.marker("main", [1]), json!({"state": "completed", "count": 1}));
        assert_eq!(view.projected(&turn2_unread["attention"])["seen"], json!(false));
        assert!(view.receipts().is_empty());

        // A remote peer reads turn 2 while this client stays on "elsewhere": marker and projection clear with no local receipt.
        let turn2_seen = attention(SECOND, "completed", true, 5);
        let sessions_t2_seen = catalog(&[("main", 1, turn2_seen.clone())]);
        let away_t2_seen = Observation {
            workspace: "elsewhere",
            graph: &empty,
            sessions: &sessions_t2_seen,
            catalog_revision: 3,
            ready: true,
            live: &[2],
            visible: &[2],
        };
        assert!(view.refresh(&away_t2_seen, now + Duration::from_secs(3)));
        assert_eq!(view.marker("main", [1]), json!({"state": "", "count": 0}));
        assert_eq!(view.projected(&turn2_seen["attention"])["seen"], json!(true));
        assert!(view.receipts().is_empty());
    }

    #[test]
    fn null_sessions_during_reconnect_preserves_pending_receipt_and_catalog() {
        let mut view = AttentionView::default();
        let now = Instant::now();
        let unread = attention(FIRST, "completed", false, 10);
        let g = graph(&[(1, unread.clone())]);
        let s = catalog(&[("main", 1, unread)]);

        let initial = Observation {
            workspace: "main",
            graph: &g,
            sessions: &s,
            catalog_revision: 10,
            ready: true,
            live: &[1],
            visible: &[1],
        };
        // An already-visible pane queues a read without changing the empty marker.
        assert!(!view.refresh(&initial, now));
        assert_eq!(view.marker("main", [1]), json!({"state": "", "count": 0}));
        assert_eq!(view.receipts(), [Receipt { pane: 1, event: FIRST.into() }]);

        // Reconnect clears `sessions` to Null before `session_list` arrives while
        // `catalog_revision` still holds the previous revision.
        view.disconnected();
        let reconnect_gap = Observation {
            workspace: "main",
            graph: &g,
            sessions: &Value::Null,
            catalog_revision: 10,
            ready: true,
            live: &[1],
            visible: &[],
        };
        view.refresh(&reconnect_gap, now + Duration::from_millis(100));

        // The pending read must survive the gap and retry once `session_list` returns.
        let restored = Observation {
            workspace: "main",
            graph: &g,
            sessions: &s,
            catalog_revision: 10,
            ready: true,
            live: &[1],
            visible: &[],
        };
        view.refresh(&restored, now + Duration::from_millis(200));
        assert_eq!(view.marker("main", [1]), json!({"state": "", "count": 0}));
        assert_eq!(view.receipts(), [Receipt { pane: 1, event: FIRST.into() }]);
    }
}
