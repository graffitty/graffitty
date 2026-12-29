//! Tab markers for unseen agent outcomes. What counts as on screen, seen and
//! receipted lives in client-core's `AttentionView`; this gathers the inputs.
use super::*;
use graffitty_client_core::attention_view::{AttentionView, Observation, RETRY};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The tab marker's colours.
const WAITING: u32 = 0xe3b341;
const COMPLETED: u32 = 0x8ab4f8;

#[derive(Clone, Debug, PartialEq, Eq)]
struct AttentionScope {
    descriptor: PathBuf,
    remote_url: Option<String>,
    server_epoch: Option<String>,
}

type AttentionInputs = (u64, u64, String, Vec<u64>, Vec<u64>, bool);

#[derive(Default)]
pub(super) struct Attention {
    view: AttentionView,
    /// Server identity and epoch that `view` belongs to.
    scope: Option<AttentionScope>,
    /// Epoch reported by the current connection (`Event::Ready` or `Event::Topology`).
    connection_epoch: Option<String>,
    /// The last `session_list` revision.
    pub catalog_revision: u64,
    pub inventory: std::cell::RefCell<graffitty_client_core::agent_catalog::Inventory>,
    /// Bumped by each graph snapshot.
    pub graph_revision: u64,
    /// The inputs of the last refresh; a refresh repeats each `RETRY` anyway.
    inputs: Option<AttentionInputs>,
    refreshed: Option<Instant>,
    /// Receipt request ticket → its event.
    tickets: BTreeMap<u64, String>,
    /// One-second repair timer; dropping `Attention` cancels it cleanly.
    wake: Option<Task<()>>,
}

fn normalize_epoch(epoch: Option<&str>) -> Option<&str> {
    epoch.filter(|epoch| !epoch.is_empty())
}

impl Attention {
    pub(super) fn epoch(&self) -> &str {
        self.connection_epoch.as_deref().unwrap_or_default()
    }

    fn reset_scope(&mut self, descriptor: &Path, remote_url: Option<&str>, server_epoch: Option<&str>) {
        self.view = AttentionView::default();
        self.inventory.take();
        self.tickets.clear();
        self.inputs = None;
        self.refreshed = None;
        self.scope = Some(AttentionScope {
            descriptor: descriptor.to_path_buf(),
            remote_url: remote_url.map(str::to_owned),
            server_epoch: server_epoch.map(str::to_owned),
        });
    }

    /// Resets epoch-scoped catalog, activity and pending receipts when switching
    /// servers or entering a restarted server's new epoch. Same-epoch reconnects
    /// keep `view` intact so pending receipts retry once inventory arrives.
    fn sync_scope(&mut self, descriptor: &Path, remote_url: Option<&str>, server_epoch: Option<&str>) -> bool {
        let server_epoch = normalize_epoch(server_epoch);
        let server_changed = self.scope.as_ref().is_some_and(|scope| {
            scope.descriptor.as_path() != descriptor || scope.remote_url.as_deref() != remote_url
        });
        let epoch_changed = !server_changed
            && self.scope.as_ref().is_some_and(|scope| {
                matches!(
                    (scope.server_epoch.as_deref(), server_epoch),
                    (Some(prev), Some(next)) if prev != next
                )
            });
        if server_changed || epoch_changed {
            self.reset_scope(descriptor, remote_url, server_epoch);
            return true;
        }
        match &mut self.scope {
            Some(scope) => {
                if scope.server_epoch.is_none() {
                    scope.server_epoch = server_epoch.map(str::to_owned);
                }
            }
            None => {
                self.scope = Some(AttentionScope {
                    descriptor: descriptor.to_path_buf(),
                    remote_url: remote_url.map(str::to_owned),
                    server_epoch: server_epoch.map(str::to_owned),
                });
            }
        }
        false
    }

    fn sync_current_scope(&mut self, descriptor: &Path, remote_url: Option<&str>) -> bool {
        let epoch = self.connection_epoch.take();
        let changed = self.sync_scope(descriptor, remote_url, epoch.as_deref());
        self.connection_epoch = epoch;
        changed
    }

    /// Drops in-flight receipt tracking for a lost or replaced connection while
    /// preserving pending reads and server scope for a same-epoch reconnect.
    fn disconnect(&mut self) {
        // A connection may send its first list before it identifies its epoch.
        // Start its inventory independently of the previous revision floor.
        self.inventory.take();
        self.view.disconnected();
        self.tickets.clear();
        self.inputs = None;
        self.connection_epoch = None;
    }

    /// Adopts a replacement connection. Drops in-flight state and immediately
    /// resets `view` when switching servers so old state cannot leak before
    /// the first render or `session_list` arrives.
    fn adopt(&mut self, descriptor: &Path, remote_url: Option<&str>) -> bool {
        self.disconnect();
        self.catalog_revision = 0;
        self.sync_scope(descriptor, remote_url, None)
    }

    /// Handles `Event::Ready` on a connection: drops in-flight state and resets
    /// immediately if the server identity or reported epoch changed.
    fn ready(&mut self, descriptor: &Path, remote_url: Option<&str>, server_epoch: Option<&str>) -> bool {
        self.disconnect();
        let server_epoch = normalize_epoch(server_epoch);
        self.connection_epoch = server_epoch.map(str::to_owned);
        self.sync_scope(descriptor, remote_url, server_epoch)
    }

    /// Records `Event::Topology`'s reported epoch. A live topology with no
    /// epoch cannot confirm a previous epoch and resets epoch-scoped state.
    fn observe_topology_epoch(
        &mut self,
        descriptor: &Path,
        remote_url: Option<&str>,
        server_epoch: Option<&str>,
        topology_ready: bool,
    ) -> bool {
        let resolving = self.connection_epoch.is_none();
        let current = resolving.then(|| self.inventory.borrow().clone());
        let changed = if let Some(epoch) = normalize_epoch(server_epoch) {
            self.connection_epoch = Some(epoch.to_owned());
            self.sync_scope(descriptor, remote_url, Some(epoch))
        } else if self.sync_current_scope(descriptor, remote_url) {
            true
        } else if topology_ready && resolving && self.scope.as_ref().is_some_and(|scope| scope.server_epoch.is_some()) {
            self.reset_scope(descriptor, remote_url, None);
            true
        } else {
            false
        };
        // reset_scope drops the previous epoch's receipts. A validated list
        // received on this connection already belongs to the resolved epoch.
        if changed && let Some(current) = current {
            current.share(self.inventory.get_mut());
        }
        changed
    }

    /// Whether a refresh must run now rather than short-circuiting on unchanged inputs.
    fn should_refresh(&self, inputs: &AttentionInputs, now: Instant) -> bool {
        let due = self.refreshed.is_none_or(|at| now.duration_since(at) >= RETRY);
        due || self.inputs.as_ref() != Some(inputs)
    }

    /// Delay until the next repair tick: the remaining window before `RETRY`
    /// when returning early, or a full `RETRY` interval after a refresh.
    fn wake_delay(&self, now: Instant) -> Duration {
        self.refreshed
            .and_then(|at| RETRY.checked_sub(now.duration_since(at)))
            .filter(|remaining| !remaining.is_zero())
            .unwrap_or(RETRY)
    }
}

/// A connection is ready for attention reconciliation only after authentication,
/// topology attachment for the active workspace, and a real `session_list`.
fn attention_ready(server_lost: bool, workspace: &str, topology_ready: bool, sessions: &Value) -> bool {
    !server_lost && !workspace.is_empty() && topology_ready && sessions.is_array()
}

/// Only feed the live graph once the current connection has delivered topology
/// for `self.workspace`, preventing a prior server's graph from polluting a
/// reset `AttentionView` during the reconnect gap.
fn attention_graph<'a>(topology_ready: bool, graph: &'a Value, empty: &'a Value) -> &'a Value {
    if topology_ready { graph } else { empty }
}

impl Desktop {
    /// Panes of the active tab the user can see now: none while the window
    /// is inactive (`AgentAttention.host_in_view`) or shows another server.
    fn attention_visible(&self, win: &Window) -> Vec<u64> {
        let in_view = win.is_window_active() && !self.background_server;
        let (Some(tab), true) = (self.tab, in_view) else { return Vec::new() };
        let (Some(layout), Some(area)) = (self.state.layout.tabs.get(&tab), self.tab_area(tab)) else {
            return Vec::new();
        };
        let shown = self.visible_canvas(win, area, self.sheet_projection(win, area));
        let panes = self.displayed_pane_order().rev().filter_map(|SessionId(id)| {
            let key = pane_id::address(id);
            if self.covered_tile(&key) || layout.window(&key).is_none() {
                return None;
            }
            let rect = *self.pane_rects.get(&key)?;
            Some((id, self.displayed_pane_rect(&key, rect, area)))
        });
        graffitty_client_core::attention_visibility::visible(shown, panes)
    }

    /// `AgentAttention.refresh`: on any input change, else every second.
    pub(super) fn refresh_attention(&mut self, win: &Window, cx: &mut Context<Self>) {
        let now = Instant::now();
        let scope_changed = self
            .attention
            .sync_current_scope(&self.connection.descriptor, self.remote_url.as_deref());
        for (ticket, event) in std::mem::take(&mut self.attention.tickets) {
            match self.connection.client.take_reply(ticket) {
                Some(_) => self.attention.view.replied(&event, now),
                None => {
                    self.attention.tickets.insert(ticket, event);
                }
            }
        }
        let live: Vec<u64> = self
            .state
            .layout
            .tabs
            .values()
            .flat_map(|layout| layout.windows.iter().filter_map(|w| pane_id::parse(&w.key)))
            .collect();
        let visible = self.attention_visible(win);
        let inventory = self.attention.inventory.borrow().clone();
        let sessions = if inventory.sessions.is_null() { &self.sessions } else { inventory.sessions.as_ref() };
        let ready = attention_ready(
            self.messages.server_lost(),
            &self.workspace,
            self.workspace_topology_ready,
            sessions,
        );
        let inputs = (self.resource_revision, self.attention.graph_revision, self.workspace.clone(), live, visible, ready);
        if !self.attention.should_refresh(&inputs, now) {
            self.ensure_attention_wake(win, now, cx);
            return;
        }
        let empty_graph = Value::Null;
        let observation = Observation {
            workspace: &self.workspace,
            graph: attention_graph(self.workspace_topology_ready, &self.graph.live.raw, &empty_graph),
            sessions,
            catalog_revision: inventory.revision,
            ready,
            live: &inputs.3,
            visible: &inputs.4,
        };
        let changed = self.attention.view.refresh(&observation, now);
        self.attention.inputs = Some(inputs);
        self.attention.refreshed = Some(now);
        if ready {
            for receipt in self.attention.view.receipts() {
                let call = json!({"type": "controller_rpc", "call": {"version": graffitty_protocol::VERSION,
                    "method": "agent.seen", "params": {"target": pane_id::address(receipt.pane), "event": receipt.event}}});
                match self.connection.client.request_async(call) {
                    Ok(ticket) => {
                        self.attention.tickets.insert(ticket, receipt.event);
                    }
                    Err(_) => self.attention.view.replied(&receipt.event, now),
                }
            }
        }
        if changed || scope_changed {
            cx.notify();
        }
        self.ensure_attention_wake(win, now, cx);
    }

    /// The one-second repair tick: a missed change or early return cannot
    /// leave the retry loop stopped.
    fn ensure_attention_wake(&mut self, win: &Window, now: Instant, cx: &mut Context<Self>) {
        if self.attention.wake.is_none() {
            let delay = self.attention.wake_delay(now);
            self.attention.wake = Some(cx.spawn_in(win, async move |ui, cx| {
                cx.background_executor().timer(delay).await;
                let _ = ui.update_in(cx, |ui, win, cx| {
                    ui.attention.wake = None;
                    ui.refresh_attention(win, cx);
                });
            }));
        }
    }

    /// A lost or replaced connection: receipts in flight on the old one retry
    /// if the window reconnects to the same server epoch.
    pub(super) fn reset_attention(&mut self) {
        self.attention.disconnect();
    }

    /// Syncs attention scope to a newly adopted connection immediately so
    /// switching servers cannot leak state before `Event::Ready` or render.
    pub(super) fn adopt_attention_connection(&mut self) {
        self.attention.adopt(&self.connection.descriptor, self.remote_url.as_deref());
    }

    /// Handles `Event::Ready` on a connection: drops in-flight receipts and
    /// resets immediately if the server identity or reported epoch changed.
    pub(super) fn attention_ready_event(&mut self, epoch: Option<&str>) {
        self.attention
            .ready(&self.connection.descriptor, self.remote_url.as_deref(), epoch);
    }

    /// Syncs attention scope to `Event::Topology`'s reported epoch.
    pub(super) fn observe_attention_epoch(&mut self, epoch: Option<&str>, cx: &App) {
        let pending = self.attention.epoch().is_empty();
        self.attention.observe_topology_epoch(
            &self.connection.descriptor,
            self.remote_url.as_deref(),
            epoch,
            self.workspace_topology_ready,
        );
        if pending && !self.attention.epoch().is_empty() {
            self.share_agent_catalog(cx);
        }
    }

    /// The panes on screen in a focused window at the last refresh
    /// (AgentAttention._visible_panes).
    pub(super) fn panes_in_view(&self) -> &[u64] {
        self.attention.inputs.as_ref().filter(|_| !self.background_server).map_or(&[], |inputs| inputs.4.as_slice())
    }

    /// A catalog agent's attention with this window's sent reads applied
    /// (AgentAttention.project_attention).
    pub(super) fn projected_attention(&self, value: &Value) -> Value {
        self.attention.view.projected(value)
    }

    /// The tab's marker, `{state, count}`.
    pub(super) fn tab_attention(&self, tab: u64) -> Value {
        let panes = self.state.layout.tabs.get(&tab).into_iter().flat_map(|l| l.windows.iter().filter_map(|w| pane_id::parse(&w.key)));
        self.attention.view.marker(&self.workspace, panes)
    }
}

/// `TabStrip.AttentionDot`: a 4 pt dot in the tab's top-right corner, or a
/// 12 pt pill with the count when several panes need attention.
pub(super) fn attention_dot(marker: &Value) -> Option<Div> {
    let color = match marker["state"].as_str()? {
        "waiting" => WAITING,
        "completed" => COMPLETED,
        _ => return None,
    };
    let count = marker["count"].as_u64().unwrap_or(1);
    let dot = div().absolute().top(px(3.)).right(px(5.)).bg(rgb(color)).rounded_full();
    Some(if count <= 1 {
        dot.size(px(8.))
    } else {
        dot.h(px(12.))
            .min_w(px(8.))
            .px(px(3.))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(9.))
            .line_height(px(12.))
            .text_color(Hsla::from(Rgba { r: 0.08, g: 0.09, b: 0.1, a: 1. }))
            .child(count.to_string())
    })
}

#[cfg(test)]
mod attention_dot_tests {
    // Explicit imports: `use super::*` would shadow `#[test]` with `gpui::test`.
    use super::{COMPLETED, WAITING, attention_dot};
    use gpui::{Display, Fill, Length, Styled, px, rgb};
    use serde_json::json;

    #[test]
    fn attention_dot_maps_waiting_completed_and_cleared_marker_states() {
        let assert_single_dot = |marker, expected_color: u32| {
            let mut dot = attention_dot(&marker).expect("single-dot marker");
            let style = dot.style();
            assert_eq!(style.background, Some(Fill::from(rgb(expected_color))));
            assert_eq!(style.size.width, Some(Length::from(px(8.))));
            assert_eq!(style.size.height, Some(Length::from(px(8.))));
            assert_eq!(style.min_size.width, None);
            assert_eq!(style.display, None);
        };
        let assert_pill = |marker, expected_color: u32| {
            let mut pill = attention_dot(&marker).expect("multi-count pill marker");
            let style = pill.style();
            assert_eq!(style.background, Some(Fill::from(rgb(expected_color))));
            assert_eq!(style.size.width, None);
            assert_eq!(style.size.height, Some(Length::from(px(12.))));
            assert_eq!(style.min_size.width, Some(Length::from(px(8.))));
            assert_eq!(style.display, Some(Display::Flex));
        };

        assert_ne!(WAITING, COMPLETED);
        assert_single_dot(json!({"state": "waiting", "count": 1}), WAITING);
        assert_single_dot(json!({"state": "waiting", "count": 0}), WAITING);
        assert_single_dot(json!({"state": "waiting"}), WAITING);
        assert_pill(json!({"state": "waiting", "count": 3}), WAITING);

        assert_single_dot(json!({"state": "completed", "count": 1}), COMPLETED);
        assert_single_dot(json!({"state": "completed", "count": 0}), COMPLETED);
        assert_single_dot(json!({"state": "completed"}), COMPLETED);
        assert_pill(json!({"state": "completed", "count": 2}), COMPLETED);

        assert!(attention_dot(&json!({"state": "", "count": 0})).is_none());
        assert!(attention_dot(&json!({"state": "idle", "count": 1})).is_none());
        assert!(attention_dot(&json!({"state": "unknown", "count": 1})).is_none());
        assert!(attention_dot(&json!({})).is_none());
    }
}

#[cfg(test)]
mod reconnect_scope_tests {
    use super::{Attention, attention_graph, attention_ready};
    use graffitty_client_core::attention_view::{Observation, RETRY, Receipt};
    use serde_json::{Value, json};
    use std::path::Path;
    use std::time::{Duration, Instant};

    const FIRST: &str = "00000000-0000-4000-8000-000000000001";
    const SECOND: &str = "00000000-0000-4000-8000-000000000002";

    fn graph_row(pane: u64, event: &str, seen: bool, revision: u64) -> Value {
        json!({"nodes": [{
            "node": format!("t{pane}"),
            "attention": {"event": event, "kind": "completed", "seen": seen},
            "activity_revision": revision,
        }]})
    }

    fn session_catalog(workspace: &str, pane: u64, event: &str, seen: bool, revision: u64) -> Value {
        json!([{
            "id": workspace,
            "agents": [{
                "pane": pane,
                "attention": {"event": event, "kind": "completed", "seen": seen},
                "activity_revision": revision,
            }],
        }])
    }

    #[test]
    fn attention_ready_requires_connected_workspace_topology_and_session_list() {
        let sessions = json!([]);
        assert!(attention_ready(false, "main", true, &sessions));
        assert!(!attention_ready(true, "main", true, &sessions));
        assert!(!attention_ready(false, "", true, &sessions));
        assert!(!attention_ready(false, "main", false, &sessions));
        assert!(!attention_ready(false, "main", true, &Value::Null));
    }

    #[test]
    fn same_epoch_reconnect_keeps_pending_receipt_across_null_session_list() {
        let mut attention = Attention::default();
        let desc = Path::new("server");
        let now = Instant::now();

        let g = graph_row(1, FIRST, false, 10);
        let s = session_catalog("main", 1, FIRST, false, 10);
        assert!(!attention.sync_scope(desc, None, Some("epoch-1")));
        let initial = Observation {
            workspace: "main",
            graph: &g,
            sessions: &s,
            catalog_revision: 10,
            ready: attention_ready(false, "main", true, &s),
            live: &[1],
            visible: &[1],
        };
        assert!(!attention.view.refresh(&initial, now), "visible read leaves the marker empty");
        assert_eq!(attention.view.receipts(), [Receipt { pane: 1, event: FIRST.into() }]);

        // Reconnect: adopt_connection clears sessions to Null and topology_ready to false;
        // Event::Ready disconnects in-flight receipts before session_list arrives.
        attention.view.disconnected();
        assert!(!attention.sync_scope(desc, None, None));
        let gap = Observation {
            workspace: "main",
            graph: &g,
            sessions: &Value::Null,
            catalog_revision: 10,
            ready: attention_ready(false, "main", false, &Value::Null),
            live: &[1],
            visible: &[],
        };
        attention.view.refresh(&gap, now);

        // Same-epoch topology + real session_list arrive: pending read survives and retries.
        assert!(!attention.sync_scope(desc, None, Some("epoch-1")));
        let resumed = Observation {
            workspace: "main",
            graph: &g,
            sessions: &s,
            catalog_revision: 10,
            ready: attention_ready(false, "main", true, &s),
            live: &[1],
            visible: &[],
        };
        attention.view.refresh(&resumed, now);
        assert_eq!(attention.view.marker("main", [1]), json!({"state": "", "count": 0}));
        assert_eq!(attention.view.receipts(), [Receipt { pane: 1, event: FIRST.into() }]);
    }

    #[test]
    fn new_server_epoch_resets_stale_catalog_revision_and_activity() {
        let mut attention = Attention::default();
        let desc = Path::new("server");
        let now = Instant::now();

        // Previous epoch reaches revision 25 on pane t1.
        let old_g = graph_row(1, FIRST, true, 25);
        let old_s = session_catalog("main", 1, FIRST, true, 25);
        assert!(!attention.sync_scope(desc, None, Some("epoch-1")));
        attention.view.refresh(
            &Observation {
                workspace: "main",
                graph: &old_g,
                sessions: &old_s,
                catalog_revision: 25,
                ready: true,
                live: &[1],
                visible: &[],
            },
            now,
        );
        assert_eq!(attention.view.marker("main", [1]), json!({"state": "", "count": 0}));

        // Server restarts with a new epoch: revisions restart at 1 on reused pane t1.
        assert!(attention.sync_scope(desc, None, Some("epoch-2")));
        let new_g = graph_row(1, SECOND, false, 1);
        let new_s = session_catalog("main", 1, SECOND, false, 1);
        assert!(attention.view.refresh(
            &Observation {
                workspace: "main",
                graph: &new_g,
                sessions: &new_s,
                catalog_revision: 1,
                ready: true,
                live: &[1],
                visible: &[],
            },
            now,
        ));
        assert_eq!(attention.view.marker("main", [1]), json!({"state": "completed", "count": 1}));

        // Looking at pane t1 in the new epoch clears its marker and emits a receipt for SECOND.
        assert!(attention.view.refresh(
            &Observation {
                workspace: "main",
                graph: &new_g,
                sessions: &new_s,
                catalog_revision: 1,
                ready: true,
                live: &[1],
                visible: &[1],
            },
            now,
        ));
        assert_eq!(attention.view.marker("main", [1]), json!({"state": "", "count": 0}));
        assert_eq!(attention.view.receipts(), [Receipt { pane: 1, event: SECOND.into() }]);
    }

    #[test]
    fn server_switch_with_topology_epoch_records_new_epoch_for_subsequent_restart() {
        let mut attention = Attention::default();
        let server_a = Path::new("server-a");
        let server_b = Path::new("server-b");
        let now = Instant::now();

        assert!(!attention.sync_scope(server_a, None, Some("epoch-a1")));

        // Switch to server B after its topology (epoch-b1) already arrived before render.
        assert!(attention.sync_scope(server_b, None, Some("epoch-b1")));
        let b1_g = graph_row(1, FIRST, true, 25);
        let b1_s = session_catalog("main", 1, FIRST, true, 25);
        attention.view.refresh(
            &Observation {
                workspace: "main",
                graph: &b1_g,
                sessions: &b1_s,
                catalog_revision: 25,
                ready: true,
                live: &[1],
                visible: &[],
            },
            now,
        );
        assert_eq!(attention.view.marker("main", [1]), json!({"state": "", "count": 0}));

        // Server B restarts to epoch-b2 with lower activity_revision on reused pane t1.
        assert!(attention.sync_scope(server_b, None, Some("epoch-b2")));
        let b2_g = graph_row(1, SECOND, false, 1);
        let b2_s = session_catalog("main", 1, SECOND, false, 1);
        assert!(attention.view.refresh(
            &Observation {
                workspace: "main",
                graph: &b2_g,
                sessions: &b2_s,
                catalog_revision: 1,
                ready: true,
                live: &[1],
                visible: &[],
            },
            now,
        ));
        assert_eq!(attention.view.marker("main", [1]), json!({"state": "completed", "count": 1}));
    }

    #[test]
    fn early_return_after_mid_interval_refresh_rearms_wake_for_remaining_retry_window() {
        let mut attention = Attention::default();
        let desc = Path::new("server");
        let t0 = Instant::now();
        let g = graph_row(1, FIRST, false, 10);
        let s = session_catalog("main", 1, FIRST, false, 10);
        let obs = |visible: &'static [u64]| Observation {
            workspace: "main",
            graph: &g,
            sessions: &s,
            catalog_revision: 10,
            ready: true,
            live: &[1],
            visible,
        };

        // t = 0.0s: initial visible read sends FIRST receipt and arms a 1s wake.
        assert!(!attention.sync_scope(desc, None, Some("epoch-1")));
        let inputs_0 = (1, 1, "main".to_owned(), vec![1], vec![1], true);
        assert!(attention.should_refresh(&inputs_0, t0));
        attention.view.refresh(&obs(&[1]), t0);
        attention.inputs = Some(inputs_0);
        attention.refreshed = Some(t0);
        assert_eq!(attention.view.receipts(), [Receipt { pane: 1, event: FIRST.into() }]);
        assert_eq!(attention.wake_delay(t0), RETRY);

        // t = 0.4s: an input change refreshes while the original t=1.0s wake stays armed.
        let t1 = t0 + Duration::from_millis(400);
        let inputs_1 = (2, 1, "main".to_owned(), vec![1], vec![], true);
        assert!(attention.should_refresh(&inputs_1, t1));
        attention.view.refresh(&obs(&[]), t1);
        attention.inputs = Some(inputs_1.clone());
        attention.refreshed = Some(t1);

        // t = 1.0s: original wake fires (wake becomes None), failed reply arrives,
        // and inputs are unchanged (< RETRY since t1). Early return must re-arm wake
        // for the remaining 0.4s rather than letting the repair loop stop.
        let t2 = t0 + Duration::from_millis(1000);
        attention.view.replied(FIRST, t2);
        assert!(!attention.should_refresh(&inputs_1, t2));
        let remaining = attention.wake_delay(t2);
        assert_eq!(remaining, Duration::from_millis(400));

        // t = 1.4s: re-armed wake fires -> due == true, runs refresh and re-arms full RETRY.
        let t3 = t2 + remaining;
        assert!(attention.should_refresh(&inputs_1, t3));
        attention.view.refresh(&obs(&[]), t3);
        attention.refreshed = Some(t3);
        assert!(attention.view.receipts().is_empty(), "still within RETRY cooldown since t2 reply");
        assert_eq!(attention.wake_delay(t3), RETRY);

        // t = 2.4s: next full RETRY tick runs refresh and retries the failed receipt.
        let t4 = t3 + attention.wake_delay(t3);
        assert!(attention.should_refresh(&inputs_1, t4));
        attention.view.refresh(&obs(&[]), t4);
        attention.refreshed = Some(t4);
        assert_eq!(attention.view.receipts(), [Receipt { pane: 1, event: FIRST.into() }]);
    }

    #[test]
    fn connection_loss_and_same_epoch_adoption_preserve_pending_receipt_and_clear_tickets() {
        let mut attention = Attention::default();
        let desc = Path::new("server-a");
        let now = Instant::now();
        let g = graph_row(1, FIRST, false, 10);
        let s = session_catalog("main", 1, FIRST, false, 10);

        assert!(!attention.ready(desc, None, Some("epoch-1")));
        attention.catalog_revision = 10;
        let initial = Observation {
            workspace: "main",
            graph: &g,
            sessions: &s,
            catalog_revision: attention.catalog_revision,
            ready: attention_ready(false, "main", true, &s),
            live: &[1],
            visible: &[1],
        };
        assert!(!attention.view.refresh(&initial, now));
        assert_eq!(attention.view.receipts(), [Receipt { pane: 1, event: FIRST.into() }]);
        attention.tickets.insert(42, FIRST.into());
        attention.inputs = Some((1, 1, "main".into(), vec![1], vec![1], true));

        // Connection loss (`discard_connection_requests` -> `reset_attention`)
        // clears tickets/inputs/connection_epoch without wiping `view` or `scope`.
        attention.disconnect();
        assert!(attention.tickets.is_empty());
        assert!(attention.inputs.is_none());
        assert!(attention.connection_epoch.is_none());
        assert_eq!(attention.view.marker("main", [1]), json!({"state": "", "count": 0}));

        // Adopting a replacement connection to the same server keeps `view` and `scope`.
        assert!(!attention.adopt(desc, None));
        assert_eq!(attention.catalog_revision, 0);
        // Remote-style `Event::Ready` without epoch keeps state during the pre-topology gap.
        assert!(!attention.ready(desc, None, None));
        let empty = Value::Null;
        let gap = Observation {
            workspace: "main",
            graph: attention_graph(false, &g, &empty),
            sessions: &Value::Null,
            catalog_revision: attention.catalog_revision,
            ready: attention_ready(false, "main", false, &Value::Null),
            live: &[1],
            visible: &[],
        };
        attention.view.refresh(&gap, now);

        // Same-epoch topology + `session_list` arrive: pending receipt retries even off-screen.
        assert!(!attention.observe_topology_epoch(desc, None, Some("epoch-1"), true));
        attention.catalog_revision = 10;
        let resumed = Observation {
            workspace: "main",
            graph: attention_graph(true, &g, &empty),
            sessions: &s,
            catalog_revision: attention.catalog_revision,
            ready: attention_ready(false, "main", true, &s),
            live: &[1],
            visible: &[],
        };
        attention.view.refresh(&resumed, now);
        assert_eq!(attention.view.marker("main", [1]), json!({"state": "", "count": 0}));
        assert_eq!(attention.view.receipts(), [Receipt { pane: 1, event: FIRST.into() }]);
    }

    #[test]
    fn adopting_different_server_resets_immediately_and_blocks_stale_graph_before_topology() {
        let mut attention = Attention::default();
        let server_a = Path::new("server-a");
        let server_b = Path::new("server-b");
        let now = Instant::now();

        let a_graph = graph_row(1, FIRST, false, 25);
        let a_sessions = session_catalog("main", 1, FIRST, false, 25);
        assert!(!attention.ready(server_a, Some("wss://a.example"), Some("epoch-a1")));
        attention.catalog_revision = 25;
        attention.view.refresh(
            &Observation {
                workspace: "main",
                graph: &a_graph,
                sessions: &a_sessions,
                catalog_revision: attention.catalog_revision,
                ready: true,
                live: &[1],
                visible: &[1],
            },
            now,
        );
        assert_eq!(attention.view.receipts(), [Receipt { pane: 1, event: FIRST.into() }]);
        attention.tickets.insert(7, FIRST.into());

        // Switching servers on `adopt_connection` resets immediately before `Event::Ready` or render.
        attention.disconnect();
        assert!(attention.adopt(server_b, Some("wss://b.example")));
        assert!(attention.tickets.is_empty());
        assert_eq!(attention.catalog_revision, 0);
        assert!(attention.view.receipts().is_empty());
        assert_eq!(
            attention.view.projected(&json!({"event": FIRST, "kind": "completed", "seen": false}))["seen"],
            json!(false),
        );

        // Pre-topology refresh must ignore the prior server's retained `graph.live.raw`.
        let empty = Value::Null;
        attention.view.refresh(
            &Observation {
                workspace: "main",
                graph: attention_graph(false, &a_graph, &empty),
                sessions: &Value::Null,
                catalog_revision: 0,
                ready: false,
                live: &[1],
                visible: &[],
            },
            now,
        );
        assert_eq!(attention.view.marker("main", [1]), json!({"state": "", "count": 0}));

        // Server B delivers topology + catalog starting at lower activity_revision 1.
        assert!(!attention.observe_topology_epoch(server_b, Some("wss://b.example"), Some("epoch-b1"), true));
        let b_graph = graph_row(1, SECOND, false, 1);
        let b_sessions = session_catalog("main", 1, SECOND, false, 1);
        attention.catalog_revision = 1;
        assert!(attention.view.refresh(
            &Observation {
                workspace: "main",
                graph: attention_graph(true, &b_graph, &empty),
                sessions: &b_sessions,
                catalog_revision: 1,
                ready: true,
                live: &[1],
                visible: &[],
            },
            now,
        ));
        assert_eq!(attention.view.marker("main", [1]), json!({"state": "completed", "count": 1}));
        assert!(attention.view.receipts().is_empty());
    }

    #[test]
    fn ready_and_topology_epoch_changes_reset_without_clobbering_new_catalog_revision() {
        let mut attention = Attention::default();
        let desc = Path::new("server-a");
        let now = Instant::now();

        let old_g = graph_row(1, FIRST, false, 25);
        let old_s = session_catalog("main", 1, FIRST, false, 25);
        assert!(!attention.ready(desc, None, Some("epoch-1")));
        attention.catalog_revision = 25;
        attention.view.refresh(
            &Observation {
                workspace: "main",
                graph: &old_g,
                sessions: &old_s,
                catalog_revision: 25,
                ready: true,
                live: &[1],
                visible: &[1],
            },
            now,
        );
        assert_eq!(attention.view.receipts(), [Receipt { pane: 1, event: FIRST.into() }]);

        // Local restart: `Event::Ready` reports `epoch-2` before `session_list` arrives.
        attention.disconnect();
        assert!(!attention.adopt(desc, None));
        assert!(attention.ready(desc, None, Some("epoch-2")));
        assert!(attention.view.receipts().is_empty());
        assert_eq!(
            attention.view.projected(&json!({"event": FIRST, "kind": "completed", "seen": false}))["seen"],
            json!(false),
        );

        attention.inventory.get_mut().receive(25, &old_s);
        // Remote restart: `Event::Ready` omits epoch, `session_list` sets catalog_revision = 5,
        // and then `Event::Topology` reports `epoch-3`.
        attention.disconnect();
        assert!(!attention.adopt(desc, None));
        assert!(!attention.ready(desc, None, None));
        attention.catalog_revision = 5;
        let fresh = session_catalog("main", 2, FIRST, false, 5);
        assert!(attention.inventory.get_mut().receive(5, &fresh));
        assert!(attention.observe_topology_epoch(desc, None, Some("epoch-3"), true));
        assert_eq!(attention.catalog_revision, 5);
        let inventory = attention.inventory.borrow();
        assert_eq!(inventory.revision, 5);
        assert_eq!(inventory.sessions.as_ref(), &fresh);
    }

    #[test]
    fn topology_without_epoch_after_reconnect_resets_previous_epoch_state() {
        let mut attention = Attention::default();
        let desc = Path::new("server-a");
        let now = Instant::now();

        let old_g = graph_row(1, FIRST, false, 25);
        let old_s = session_catalog("main", 1, FIRST, false, 25);
        assert!(!attention.ready(desc, None, Some("epoch-1")));
        attention.view.refresh(
            &Observation {
                workspace: "main",
                graph: &old_g,
                sessions: &old_s,
                catalog_revision: 25,
                ready: true,
                live: &[1],
                visible: &[1],
            },
            now,
        );
        assert_eq!(attention.view.receipts(), [Receipt { pane: 1, event: FIRST.into() }]);

        // Reconnect where neither `Event::Ready` nor `Event::Topology` reports a non-empty epoch:
        // must not assume the prior `epoch-1` still applies.
        attention.disconnect();
        assert!(!attention.adopt(desc, None));
        assert!(!attention.ready(desc, None, None));
        attention.catalog_revision = 3;
        assert!(attention.observe_topology_epoch(desc, None, Some(""), true));
        assert_eq!(attention.catalog_revision, 3);
        assert!(attention.view.receipts().is_empty());

        let new_g = graph_row(1, SECOND, false, 1);
        let new_s = session_catalog("main", 1, SECOND, false, 1);
        assert!(attention.view.refresh(
            &Observation {
                workspace: "main",
                graph: &new_g,
                sessions: &new_s,
                catalog_revision: 3,
                ready: true,
                live: &[1],
                visible: &[],
            },
            now,
        ));
        assert_eq!(attention.view.marker("main", [1]), json!({"state": "completed", "count": 1}));
    }

    #[test]
    fn osc_clear_preserves_local_read_across_failed_receipt_until_retry() {
        let mut viewer = Attention::default();
        let mut observer = Attention::default();
        let desc = Path::new("server-osc");
        let t0 = Instant::now();
        assert!(!viewer.ready(desc, None, Some("epoch-1")));
        assert!(!observer.ready(desc, None, Some("epoch-1")));

        let osc_graph = |seen: bool, revision: u64, program: Value| {
            json!({"nodes": [{
                "node": "t1",
                "provider": "shell",
                "program_status": program,
                "attention": {"event": FIRST, "kind": "completed", "seen": seen},
                "activity_revision": revision,
            }]})
        };
        let osc_sessions = |seen: bool, revision: u64, program: Value| {
            json!([{
                "id": "main",
                "agents": [{
                    "pane": 1,
                    "provider": "shell",
                    "program": program,
                    "attention": {"event": FIRST, "kind": "completed", "seen": seen},
                    "activity_revision": revision,
                }],
            }])
        };

        // OSC 7501 working -> idle completes turn 1; viewer sees it while observer does not.
        let idle = json!({"app": "pi", "state": "idle"});
        let g1 = osc_graph(false, 10, idle.clone());
        let s1 = osc_sessions(false, 10, idle.clone());
        viewer.catalog_revision = 10;
        observer.catalog_revision = 10;
        viewer.view.refresh(
            &Observation {
                workspace: "main",
                graph: &g1,
                sessions: &s1,
                catalog_revision: 10,
                ready: true,
                live: &[1],
                visible: &[1],
            },
            t0,
        );
        observer.view.refresh(
            &Observation {
                workspace: "main",
                graph: &g1,
                sessions: &s1,
                catalog_revision: 10,
                ready: true,
                live: &[1],
                visible: &[],
            },
            t0,
        );
        assert_eq!(viewer.view.marker("main", [1]), json!({"state": "", "count": 0}));
        assert_eq!(observer.view.marker("main", [1]), json!({"state": "completed", "count": 1}));
        assert_eq!(viewer.view.receipts(), [Receipt { pane: 1, event: FIRST.into() }]);
        viewer.tickets.insert(101, FIRST.into());
        assert!(observer.view.receipts().is_empty());

        // Viewer looks away, then PTY emits OSC 7501 clear (program: null) while receipt is still held.
        let t1 = t0 + Duration::from_millis(100);
        let g_clear = osc_graph(false, 11, Value::Null);
        let s_clear = osc_sessions(false, 11, Value::Null);
        viewer.catalog_revision = 11;
        observer.catalog_revision = 11;
        for peer in [&mut viewer, &mut observer] {
            peer.view.refresh(
                &Observation {
                    workspace: "main",
                    graph: &g_clear,
                    sessions: &s_clear,
                    catalog_revision: 11,
                    ready: true,
                    live: &[1],
                    visible: &[],
                },
                t1,
            );
        }
        let unseen_attention = json!({"event": FIRST, "kind": "completed", "seen": false});
        assert_eq!(viewer.view.marker("main", [1]), json!({"state": "", "count": 0}));
        assert_eq!(viewer.view.projected(&unseen_attention)["seen"], json!(true));
        assert_eq!(observer.view.marker("main", [1]), json!({"state": "completed", "count": 1}));
        assert_eq!(observer.view.projected(&unseen_attention)["seen"], json!(false));

        // The held receipt fails; before RETRY it stays quiet, then retries after RETRY + OSC idle.
        let t_fail = t1 + Duration::from_millis(50);
        assert_eq!(viewer.tickets.remove(&101).as_deref(), Some(FIRST));
        viewer.view.replied(FIRST, t_fail);
        viewer.view.refresh(
            &Observation {
                workspace: "main",
                graph: &g_clear,
                sessions: &s_clear,
                catalog_revision: 11,
                ready: true,
                live: &[1],
                visible: &[],
            },
            t_fail + RETRY / 2,
        );
        assert!(viewer.view.receipts().is_empty(), "must wait full RETRY after failed reply");
        assert_eq!(viewer.view.marker("main", [1]), json!({"state": "", "count": 0}));

        let t_retry = t_fail + RETRY;
        let g_idle_again = osc_graph(false, 12, idle.clone());
        let s_idle_again = osc_sessions(false, 12, idle.clone());
        viewer.catalog_revision = 12;
        viewer.view.refresh(
            &Observation {
                workspace: "main",
                graph: &g_idle_again,
                sessions: &s_idle_again,
                catalog_revision: 12,
                ready: true,
                live: &[1],
                visible: &[],
            },
            t_retry,
        );
        assert_eq!(viewer.view.receipts(), [Receipt { pane: 1, event: FIRST.into() }]);

        // Server settles seen: true and both peers converge with no further receipts.
        let g_seen = osc_graph(true, 13, idle.clone());
        let s_seen = osc_sessions(true, 13, idle);
        for peer in [&mut viewer, &mut observer] {
            peer.catalog_revision = 13;
            peer.view.refresh(
                &Observation {
                    workspace: "main",
                    graph: &g_seen,
                    sessions: &s_seen,
                    catalog_revision: 13,
                    ready: true,
                    live: &[1],
                    visible: &[],
                },
                t_retry + Duration::from_millis(50),
            );
            assert_eq!(peer.view.marker("main", [1]), json!({"state": "", "count": 0}));
            assert_eq!(peer.view.projected(&g_seen["nodes"][0]["attention"])["seen"], json!(true));
            assert!(peer.view.receipts().is_empty());
        }
    }

    #[test]
    fn stale_receipt_keeps_new_completion_and_cross_session_failed_receipt_retries_from_catalog() {
        const THIRD: &str = "00000000-0000-4000-8000-000000000003";
        let mut phone = Attention::default();
        let desc = Path::new("server-mobile");
        let t0 = Instant::now();
        assert!(!phone.ready(desc, None, Some("epoch-1")));

        // Turn 2 (FIRST) completes; phone views pane 1 and holds the receipt in flight.
        let g1 = graph_row(1, FIRST, false, 10);
        let s1 = session_catalog("main", 1, FIRST, false, 10);
        phone.catalog_revision = 10;
        phone.view.refresh(
            &Observation {
                workspace: "main",
                graph: &g1,
                sessions: &s1,
                catalog_revision: 10,
                ready: true,
                live: &[1],
                visible: &[1],
            },
            t0,
        );
        assert_eq!(phone.view.receipts(), [Receipt { pane: 1, event: FIRST.into() }]);
        phone.tickets.insert(1, FIRST.into());

        // Phone looks away; turn 3 (SECOND) completes before the stale FIRST receipt replies.
        let t1 = t0 + Duration::from_millis(100);
        let g2 = graph_row(1, SECOND, false, 11);
        let s2 = session_catalog("main", 1, SECOND, false, 11);
        phone.catalog_revision = 11;
        phone.view.refresh(
            &Observation {
                workspace: "main",
                graph: &g2,
                sessions: &s2,
                catalog_revision: 11,
                ready: true,
                live: &[1],
                visible: &[],
            },
            t1,
        );
        assert_eq!(phone.tickets.remove(&1).as_deref(), Some(FIRST));
        phone.view.replied(FIRST, t1);
        phone.view.refresh(
            &Observation {
                workspace: "main",
                graph: &g2,
                sessions: &s2,
                catalog_revision: 11,
                ready: true,
                live: &[1],
                visible: &[],
            },
            t1 + RETRY,
        );
        assert_eq!(phone.view.marker("main", [1]), json!({"state": "completed", "count": 1}));
        assert_eq!(
            phone.view.projected(&json!({"event": SECOND, "kind": "completed", "seen": false}))["seen"],
            json!(false),
        );
        assert!(phone.view.receipts().is_empty(), "stale FIRST reply must not acknowledge SECOND");

        // Turn 4 (THIRD) completes; phone reads it, switches to "elsewhere", and the receipt fails.
        let t2 = t1 + RETRY + Duration::from_millis(50);
        let g3 = graph_row(1, THIRD, false, 12);
        let s3 = session_catalog("main", 1, THIRD, false, 12);
        phone.catalog_revision = 12;
        phone.view.refresh(
            &Observation {
                workspace: "main",
                graph: &g3,
                sessions: &s3,
                catalog_revision: 12,
                ready: true,
                live: &[1],
                visible: &[1],
            },
            t2,
        );
        assert_eq!(phone.view.receipts(), [Receipt { pane: 1, event: THIRD.into() }]);
        phone.tickets.insert(2, THIRD.into());

        // Phone moves to session "elsewhere"; graph is empty for "elsewhere" while catalog retains "main".
        let empty_graph = json!({"nodes": []});
        let t_switch = t2 + Duration::from_millis(50);
        phone.view.refresh(
            &Observation {
                workspace: "elsewhere",
                graph: &empty_graph,
                sessions: &s3,
                catalog_revision: 12,
                ready: true,
                live: &[2],
                visible: &[2],
            },
            t_switch,
        );
        assert_eq!(phone.tickets.remove(&2).as_deref(), Some(THIRD));
        phone.view.replied(THIRD, t_switch);

        // After RETRY, phone retries THIRD for pane 1 using catalog evidence while still on "elsewhere".
        phone.view.refresh(
            &Observation {
                workspace: "elsewhere",
                graph: &empty_graph,
                sessions: &s3,
                catalog_revision: 12,
                ready: true,
                live: &[2],
                visible: &[2],
            },
            t_switch + RETRY,
        );
        assert_eq!(phone.view.marker("main", [1]), json!({"state": "", "count": 0}));
        assert_eq!(phone.view.receipts(), [Receipt { pane: 1, event: THIRD.into() }]);
    }
}
