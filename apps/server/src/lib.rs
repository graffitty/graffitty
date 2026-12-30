//! Session owner implementation, run by `gft server`. No windowing.
// stderr may itself be a full server.log. A failed diagnostic must never
// unwind the owner or its holder while they are handling another failure.
// Each line starts with its local time, so logs can be ordered afterwards.
macro_rules! eprintln {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let now = chrono::Local::now();
        crate::server_log::roll(now.date_naive());
        let _ = writeln!(std::io::stderr().lock(), "{} {}",
            now.format("%Y-%m-%dT%H:%M:%S%.3f%:z"), format_args!($($arg)*));
    }};
}

use graffitty_protocol::pane_id::address as pane_address;
pub mod fonts;
mod server_log;
#[cfg(target_os = "macos")]
mod macos_context;
use graffitty_platform::process_cwd;
mod chromium_video;
mod closed_chromiums;
mod chromium_flow;
mod video_datagram;
#[cfg(any(target_os = "macos", windows))]
mod chromium_gpu;
mod terminal_scene;
mod pane_updates;
mod layout_applied;
use graffitty_remote_auth as auth;
#[cfg(not(windows))]
mod chromium_capture;
#[cfg(windows)]
#[path = "chromium_capture_windows.rs"]
mod chromium_capture;
mod chromium_control;
mod chromium;
mod chromium_region;
mod connection;
mod identity;
use connection::Connection;
use graffitty_session_transport as ipc;
pub use graffitty_terminal_core::{checkpoint, images, inline_images, notification_protocol, screen, terminal_protocol, terminal_text};
use graffitty_workspace_core::graph;
mod workspace;
mod session_management;
mod session_checkpoints;
mod checkpoint_commands;
mod session_switch;
mod session_registry;
#[cfg(unix)]
mod session_jobs;
mod session_transfer;
mod frontend;
mod navigator;
mod size_claims;
pub mod session;
pub mod spawn;
mod shell_hooks;
mod terminfo;
mod shell_integration;
mod workers;
pub mod settings;
mod agent_completion;
mod native_delivery;
mod agent_context;
mod pane_claim;
mod effects_api;
mod resources;
mod wake;
mod host_auth;
mod regroup;
mod recent;
mod titles;
pub mod api;
mod agent_watch;
mod terminal_api;
mod controller;
mod terminal_run;
mod tiling_api;
mod graph_wiring;
mod graph_reconnect;
mod filetree;
mod dictation;
mod terminal_input;
mod typing_guard;
use api::{DispatchError, error_details};
mod close_policy;
pub mod holder;
pub mod holder_proto;
mod holder_link;
pub use holder_link::build_id;
mod owner_state;
mod clipboard;
mod file_transfer;
use serde_json::{Value, json};
pub use session::Error;
use session::Session;
mod options;
pub use options::Options;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, OpenOptions},
    io::{Read, Write},
    net::TcpListener,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use tungstenite::{Message, protocol::WebSocketConfig};
use graffitty_protocol::VERSION;
use spawn::Prepare as _;

/// Space out topology snapshots while only terminal traffic changes.
/// Workers can update foreground apps and agent status without waking us.
#[derive(Default)]
struct TopologyPace {
    panes: [usize; 2],
    next: Option<Instant>,
    gap: Duration,
    compare: bool,
}

impl TopologyPace {
    fn activity(&mut self) {
        self.compare = true;
        // Recheck next tick too. Earlier clients may have missed this change.
        self.next = None;
        self.gap = Duration::ZERO;
    }

    fn message(&mut self, header: &Value) {
        // Keys and scene acknowledgements do not change workspace structure.
        if !matches!(header["type"].as_str(), Some("input" | "scene_ack" | "chromium_ack")) {
            self.activity();
        }
    }

    fn begin(&mut self, now: Instant, panes: [usize; 2]) {
        if panes != self.panes {
            self.panes = panes;
            self.activity();
        }
        self.compare = self.next.is_none_or(|at| now >= at);
        if self.compare {
            self.next = Some(now + self.gap);
            self.gap = (self.gap * 2).clamp(Duration::from_millis(8), Duration::from_millis(50));
        }
    }
}

/// The topology a client last received, as `Server::broadcast` compares
/// each pass with it.
#[derive(Default)]
struct SentTopology {
    /// `pane_updates::Tracker::structural` of the full topology sent.
    full: String,
    /// The same without the graph's journal, with the journal's stamp
    /// (`Graph::journal_stamp`), as the last pass compared them. While both
    /// hold, the full topology is unchanged and its journal is never built.
    basis: Option<(String, Option<u64>)>,
    /// When the next pass may compare, and the terminals and chromiums the
    /// last one saw.
    next: Option<(Instant, [usize; 2])>,
}

impl SentTopology {
    /// Terminal output wakes the server far more often than its structure
    /// changes, and a pass costs time for every pane. Between requests and
    /// opened or closed panes, passes take at most a fifth of the server's
    /// time; a small session still compares on every wake.
    const SHARE: u32 = 4;
    const LONGEST: Duration = Duration::from_millis(250);

    fn due(&self, panes: [usize; 2], now: Instant) -> bool {
        self.next.is_none_or(|(at, seen)| now >= at || seen != panes)
    }

    fn compared(&mut self, panes: [usize; 2], began: Instant, ended: Instant) {
        self.next = Some((ended + (ended.duration_since(began) * Self::SHARE).min(Self::LONGEST), panes));
    }

    /// A request may have changed the layout: the next pass compares.
    fn requested(&mut self) {
        self.next = None;
    }

    /// The next pass compares in full (a workspace switch).
    fn clear(&mut self) {
        *self = Self::default();
    }

    /// Whether `topology` goes out in full. It comes built with
    /// `"journal": null` (`Graph::snapshot_without_journal`); `stamp` is its
    /// graph's journal stamp and `journal` builds that journal. A changed
    /// topology leaves with its journal filled in, so the wire JSON is that of
    /// `Graph::snapshot`.
    fn changed(&mut self, topology: &mut Value, stamp: Option<u64>, journal: impl FnOnce() -> Value) -> bool {
        let basis = (pane_updates::Tracker::structural(topology), stamp);
        if self.basis.as_ref() == Some(&basis) {
            return false;
        }
        if stamp.is_some() {
            topology["graph"]["journal"] = journal();
        }
        let full = pane_updates::Tracker::structural(topology);
        self.basis = Some(basis);
        if self.full == full {
            return false;
        }
        self.full = full;
        true
    }
}

#[cfg(test)]
mod sent_topology_tests {
    use super::{TopologyPace, SentTopology};

    #[test]
    fn terminal_traffic_does_not_restart_topology_checks() {
        use std::time::{Duration, Instant};
        let start = Instant::now();
        let mut pace = TopologyPace::default();
        let mut checks = 0;
        for tick in 0..125 {
            pace.begin(start + Duration::from_millis(8 * tick), [40, 0]);
            for kind in ["input", "scene_ack", "chromium_ack"] {
                pace.message(&serde_json::json!({"type":kind}));
            }
            checks += usize::from(pace.compare);
        }
        assert!((18..=25).contains(&checks), "{checks} checks during typing");
        pace.message(&serde_json::json!({"type":"workspace_edit"}));
        assert!(pace.compare);
        pace.begin(start + Duration::from_secs(1), [40, 0]);
        assert!(pace.compare);
    }

    #[test]
    fn quiet_metadata_checks_back_off_and_activity_reaches_earlier_clients() {
        use std::time::{Duration, Instant};
        let start = Instant::now();
        let mut pace = TopologyPace::default();
        let mut checks = 0;
        for tick in 0..125 {
            pace.begin(start + Duration::from_millis(8 * tick), [10, 0]);
            checks += usize::from(pace.compare);
        }
        assert!((18..=25).contains(&checks), "{checks} checks in one quiet second");
        let at = |ms| start + Duration::from_millis(ms);
        pace.activity();
        pace.begin(at(1000), [10, 0]);
        assert!(pace.compare, "wake");
        pace.begin(at(1008), [10, 0]);
        assert!(pace.compare, "follow-up pass");
        pace.begin(at(1016), [10, 0]);
        pace.begin(at(1024), [10, 0]);
        assert!(!pace.compare);
        pace.activity();
        assert!(pace.compare, "request during this pass");
        pace.begin(at(1032), [10, 0]);
        assert!(pace.compare, "earlier clients catch up");
        pace.begin(at(1040), [10, 0]);
        pace.begin(at(1041), [10, 1]);
        assert!(pace.compare, "pane count changed");
    }

    #[test]
    fn a_costly_pass_waits_unless_a_request_or_a_pane_calls_for_one() {
        use std::time::{Duration, Instant};
        let (mut sent, start) = (SentTopology::default(), Instant::now());
        let after = |ms| start + Duration::from_millis(ms);
        assert!(sent.due([3, 0], start));
        sent.compared([3, 0], start, after(10));
        assert!(!sent.due([3, 0], after(49)) && sent.due([3, 0], after(50)), "It rests four times what it took");
        assert!(sent.due([4, 0], after(11)) && sent.due([3, 1], after(11)), "An opened or closed pane shows at once");
        sent.requested();
        assert!(sent.due([3, 0], after(11)), "So does what a request changed");
        sent.compared([3, 0], start, after(900));
        assert!(sent.due([3, 0], after(1150)), "Never longer than a quarter of a second");
    }
    use serde_json::{Value, json};
    use std::cell::Cell;

    fn topology(title: &str, tabs: u64) -> Value {
        json!({"type":"topology","tabs":(1..=tabs).map(|id| json!({"id":id,"title":title})).collect::<Vec<_>>(),
            "panes":[{"id":1,"title":title}],"chromiums":[],"graph":{"nodes":[],"revision":1,"journal":null}})
    }

    /// Each pass as `Server::broadcast` makes it. Returns whether the
    /// topology went out, what went out, and whether the journal was built.
    fn pass(sent: &mut SentTopology, mut light: Value, stamp: Option<u64>, journal: &Value) -> (bool, Value, bool) {
        let built = Cell::new(false);
        let changed = sent.changed(&mut light, stamp, || { built.set(true); journal.clone() });
        (changed, light, built.get())
    }

    #[test]
    fn an_idle_pass_never_builds_the_journal() {
        let mut sent = SentTopology::default();
        let journal = json!({"pending":1,"events":[{"event_id":"a"}]});
        let (changed, out, built) = pass(&mut sent, topology("t", 1), Some(7), &journal);
        assert!(changed && built, "the first pass sends in full");
        assert_eq!(out["graph"]["journal"], journal, "with its journal, as Graph::snapshot carries it");
        for _ in 0..3 {
            assert_eq!(pass(&mut sent, topology("t", 1), Some(7), &journal), (false, topology("t", 1), false));
        }
        // A volatile field (a title) is not structure: it travels as a delta,
        // as before, and the journal stays unbuilt.
        let (changed, _, built) = pass(&mut sent, topology("spinner", 1), Some(7), &journal);
        assert!(!changed && !built);
    }

    #[test]
    fn a_journal_or_structure_change_goes_out_at_once() {
        let mut sent = SentTopology::default();
        let journal = json!({"pending":1});
        pass(&mut sent, topology("t", 1), Some(7), &journal);
        let changed_journal = json!({"pending":0});
        let (changed, out, _) = pass(&mut sent, topology("t", 1), Some(8), &changed_journal);
        assert!(changed, "a journal-only change, the same pass");
        assert_eq!(out["graph"]["journal"], changed_journal);
        // A new stamp over equal content (a no-op change, a restored graph)
        // compares in full and sends nothing.
        assert!(!pass(&mut sent, topology("t", 1), Some(9), &changed_journal).0);
        assert!(pass(&mut sent, topology("t", 2), Some(9), &changed_journal).0, "a new tab");
        // A workspace switch clears it: the next pass sends in full.
        sent.clear();
        assert!(pass(&mut sent, topology("t", 2), Some(9), &changed_journal).0);
    }

    #[test]
    fn a_workspace_without_a_graph_compares_as_before() {
        let mut sent = SentTopology::default();
        let mut light = topology("t", 1);
        light["graph"] = Value::Null;
        let (changed, out, built) = pass(&mut sent, light.clone(), None, &Value::Null);
        assert!(changed && !built);
        assert_eq!(out, light);
        assert!(!pass(&mut sent, light, None, &Value::Null).0);
    }
}

struct Client {
    storage_status: graffitty_protocol::storage::StorageStatus,
    frontend_client: u64,
    session_switch: bool,
    last_input: HashMap<u64, Instant>,
    auth: auth::wire::Session,
    socket: Connection,
    network_generation: u64,
    api_reply: Option<mpsc::Receiver<Value>>,
    api_done: bool,
    api_stream: bool,
    rpc_pending: Vec<(Value, mpsc::Receiver<Value>)>,
    authenticated: bool,
    opened: Instant,
    workspace: String,
    workspace_incarnation: u64,
    workspace_closed: bool,
    catalog_revision: u64,
    subscribed: Vec<u64>,
    revisions: HashMap<u64, u64>,
    /// Structural topology signature last delivered; volatile pane fields
    /// travel as `pane_update` deltas tracked separately.
    topology: SentTopology,
    pane_updates: pane_updates::Tracker,
    scenes: terminal_scene::Replication,
    font_pending: Option<serde_json::Value>,
    bell_events: bool,
    clipboard_events: bool,
    clipboard_generations: HashMap<u64, u64>,
    #[cfg(any(target_os = "macos", windows))]
    gpu: chromium_gpu::Channels,
    video_codecs: Option<Vec<graffitty_chromium_video::Codec>>,
    /// Codecs this client could not start a decoder for, per chromium. A device
    /// can run out of hardware decoders for one more stream while its other
    /// streams keep decoding, so a refusal counts only for the pane it came from.
    video_rejected: HashMap<u64, Vec<graffitty_chromium_video::Codec>>,
    video_quality: chromium_video::Quality,
    /// Displayed physical height tier per subscribed chromium. It selects
    /// this client's video rendition and the page's shared render scale.
    chromium_viewports: HashMap<u64,u32>,
    /// The parts of zoomed pages this client shows.
    chromium_regions: HashMap<u64, chromium_region::Wanted>,
    /// Subscribed chromiums this client paused because they are off-screen
    /// or too small to read. They keep their pane state but receive no frames.
    chromium_paused: std::collections::HashSet<u64>,
    chromium_png: bool,
    /// Congested viewers get an independent encoder until unsubscribing. This
    /// preserves their P-frame history without holding healthy viewers back.
    video_isolated: std::collections::HashSet<u64>,
    video_cursors: HashMap<u64, (chromium_video::Stream, u64, u64)>,
    chromium_flow: HashMap<u64, chromium_flow::Flow>,
    /// The login's datagram cipher until `ready` offers the side channel.
    datagram_key: Option<auth::Datagram>,
    /// Chromium video beside the WebSocket, once the client confirmed a path.
    datagram: Option<video_datagram::Peer>,
    notifications: HashMap<u64, u64>,
    input_sequences: HashMap<u64, u64>,
    resources_at: Instant,
    resources_enabled: bool,
    /// The last system usage sample sent; `None` while not subscribed.
    system_usage_sent: Option<u64>,
    /// This client's workspace edits waiting for their resized terminals.
    layouts: Vec<layout_applied::Pending>,
}
fn client_video_pacing(c: &Client, id: u64) -> u64 {
    if c.video_isolated.contains(&id) { c.frontend_client } else { 0 }
}
/// The codecs this client can decode for one chromium, or `None` when it
/// negotiated no hardware video at all.
fn client_video_codecs(c: &Client, id: u64) -> Option<Vec<graffitty_chromium_video::Codec>> {
    let rejected = c.video_rejected.get(&id);
    c.video_codecs.as_ref().map(|caps| caps.iter().copied()
        .filter(|codec| rejected.is_none_or(|rejected| !rejected.contains(codec))).collect())
}
fn client_video_quality(c: &Client, id: u64) -> chromium_video::Quality {
    c.video_quality.for_viewport(id, &c.chromium_viewports)
}

struct Server {
    settings: settings::Settings,
    fonts: fonts::Fonts,
    recent_font_size: Option<u16>,
    frontend: frontend::Broker,
    /// Live session-switching viewers, including those without a presentation RPC handler.
    viewer_workspaces: HashMap<u64, String>,
    size_claims: size_claims::Claims,
    local_token: String,
    remote_token: String,
    remote_listener: Option<TcpListener>,
    ssh_listener: Option<TcpListener>,
    ssh_idle_since: Option<Instant>,
    /// Why configured remote access is off, when its address could not be bound.
    remote_error: Option<Value>,
    /// UDP beside the remote listener, for chromium video datagrams.
    datagrams: video_datagram::Datagrams,
    pending_handshakes: Arc<connection::Handshakes>,
    network_generation: u64,
    descriptor: PathBuf,
    auth_path: PathBuf,
    auth: auth::Server,
    auth_config: auth::Config,
    /// What each terminal and Chromium uses.
    resources: Arc<terminal_resource_monitor::Service>,
    /// What the whole computer uses.
    system_monitor: terminal_resource_monitor::SystemMonitor,
    sessions: BTreeMap<u64, Session>,
    workspaces: session_registry::Registry,
    session_name_cache: std::cell::RefCell<HashMap<String, (Instant, Option<String>)>>,
    /// Agent titles for session descriptors, taken at turn boundaries: pane -> (status, title).
    agent_title_cache: std::cell::RefCell<HashMap<u64, (String, String)>>,
    pane_catalog_titles: std::cell::RefCell<HashMap<u64, session_management::CatalogTitle>>,
    /// `terminal.run --wire` requests waiting for their agent to register.
    pending_wires: HashMap<u64, graph_wiring::Pending>,
    started_session: bool,
    lifecycle_dirty: bool,
    workspace_incarnations: HashMap<String, u64>,
    workspace_state: workspace::Store,
    tab_titles: HashMap<u64, String>,
    retired_tabs: regroup::RetiredTabs,
    next: u64,
    next_chromium: u64,
    shell: String,
    epoch: String,
    catalog_revision: u64,
    catalog_snapshot: Value,
    catalog_due: Option<(Instant, [usize; 3])>,
    activity_clock: graph::ActivityClock,
    graphs: HashMap<String, graph::Graph>,
    /// Each workspace's wire keys when its routes were last pruned.
    /// Per workspace: graph revision and edge count when its wire keys were
    /// last read. Edge removals bump the revision, so unchanged graphs cost
    /// nothing per tick.
    wire_keys: HashMap<String, WireKeys>,
    chromiums: BTreeMap<u64, chromium::Chromium>,
    filetrees: filetree::Filetrees,
    dictation: dictation::Service,
    uploads: file_transfer::Store,
    chromium_ticket: u64,
    retired_chromiums: Vec<chromium::Chromium>,
    closed_chromiums: closed_chromiums::ClosedChromiums,
    endpoint: String,
    cli: String,
    workers: workers::Workers,
    scan_at: Instant,
    app_scan_at: Instant,
    app_groups: HashMap<u64, Option<i32>>,
    foreground_apps: HashMap<u64, Value>,
    native_pending: HashMap<String, native_delivery::Submission>,
    /// Earliest retry for a Codex thread without a rollout or with a full queue.
    codex_retry_after: HashMap<String, Instant>,
    completions: agent_completion::Completions,
    agent_contexts: HashMap<String, mpsc::SyncSender<Value>>,
    pane_claims: pane_claim::Claims,
    checkpoint_lifecycle: session_checkpoints::Lifecycle,
    /// Where terminals run so they outlive this process (Unix); None keeps
    /// them in-process.
    holders: Option<session::Holders>,
    /// Stop by handing terminals to the next server instead of ending them.
    handover: bool,
    /// This restart is for an upgrade: holders must not start a new server.
    park: bool,
    /// What to tell local frontends when this server hands over:
    /// - `Some(true)`: reopen as the newly installed version.
    /// - `Some(false)`: close, because your files are about to be replaced.
    /// - `None`: nothing. They reconnect on their own.
    frontend_notice: Option<bool>,
    /// Process ids of the local frontends that were told to close for an upgrade.
    parked_frontends: Vec<u32>,
    /// End all local sessions, then drain acknowledgements before exiting.
    closing: bool,
    owner_runtime: PathBuf,
    storage: graffitty_protocol::storage::StorageStatus,
    owner_writer: owner_state::Writer,
    saved_owner: Option<owner_state::OwnerState>,
    owner_extra: serde_json::Map<String, Value>,
    /// The workspace a frontend showed last: attached at startup or switched to.
    last_viewed: Option<String>,
}
struct ApiRequest {
    value: Value,
    reply: mpsc::SyncSender<Value>,
}
struct ApiWaiting {
    request: ApiRequest,
    chromium: u64,
    ticket: u64,
    started: Instant,
}

fn packet(header: &Value, payload: &[u8]) -> Vec<u8> {
    graffitty_protocol::pack(header, payload).expect("server generated a bounded wire header")
}
fn unpack(bytes: &[u8]) -> Result<(Value, &[u8]), Error> {
    Ok(graffitty_protocol::unpack(bytes, graffitty_protocol::MAX_COMMAND_PACKET)?)
}
fn queue(client: &mut Client, message: Message) -> Result<(), Error> {
    match client.socket.send(message) {
        Ok(()) => Ok(()),
        // tungstenite retains the unwritten bytes. Flush them on subsequent
        // ticks; the configured maximum write buffer still bounds memory.
        Err(tungstenite::Error::Io(error)) if error.kind() == std::io::ErrorKind::WouldBlock => {
            Ok(())
        }
        Err(error) => Err(error.into()),
    }
}
/// A wire's key as frontends name its route: `from[/port]>to[/port]`.
fn wire_key(edge: &Value) -> String {
    let text = |field: &str| edge[field].as_str().unwrap_or_default();
    format!("{}>{}", graffitty_protocol::graph::socket(text("from"), text("from_port")),
        graffitty_protocol::graph::socket(text("to"), text("to_port")))
}
fn wire_keys(graph: &graph::Graph) -> std::collections::BTreeSet<String> {
    graph.edges.values().map(wire_key).collect()
}
type WireKeys = (u64, usize, std::collections::BTreeSet<String>);
/// Wires gone since the last look. An unchanged graph revision and edge
/// count skip the scan, so idle ticks allocate nothing. A first look only
/// records, so routes orphaned before startup stay.
fn removed_wires(seen: &mut HashMap<String, WireKeys>, workspace: &str, graph: &graph::Graph) -> std::collections::BTreeSet<String> {
    let stamp = (graph.notification_revision().0, graph.edges.len());
    match seen.get_mut(workspace) {
        Some(entry) if (entry.0, entry.1) == stamp => Default::default(),
        Some(entry) => {
            let keys = wire_keys(graph);
            let removed = entry.2.difference(&keys).cloned().collect();
            *entry = (stamp.0, stamp.1, keys);
            removed
        }
        None => {
            seen.insert(workspace.into(), (stamp.0, stamp.1, wire_keys(graph)));
            Default::default()
        }
    }
}
fn has_wire(graph: Option<&graph::Graph>, key: &str) -> bool {
    graph.is_some_and(|graph| graph.edges.values().any(|edge| wire_key(edge) == key))
}
#[cfg(test)]
#[test]
fn wire_keys_match_the_route_keys_frontends_write() {
    for edge in [json!({"from":"t1","from_port":"send","to":"t2","to_port":"in"}), json!({"from":"t1","to":"t2"})] {
        let typed: graffitty_protocol::graph::Edge = serde_json::from_value(edge.clone()).unwrap();
        assert_eq!(wire_key(&edge), typed.key());
    }
}
#[cfg(test)]
#[test]
fn removed_wires_rescans_only_after_a_graph_change() {
    let mut graph = graph::Graph::default();
    for id in [1, 2, 3] {
        graph.add(id, format!("Terminal {id}"));
        graph.dispatch(id, "agent.event", &json!({"provider":"claude","event":"SessionStart","pid":id,"session_id":format!("s{id}")})).unwrap();
    }
    graph.dispatch(1, "graph.connect", &json!({"from":"t1","to":"t2","send":true})).unwrap();
    graph.dispatch(2, "graph.connect", &json!({"from":"t2","to":"t3","turn_completed":true})).unwrap();
    let key = |to: &str| wire_key(graph.edges.values().find(|e| e["to"] == to).unwrap());
    let (sent, completed) = (key("t2"), key("t3"));
    let mut seen = HashMap::new();
    assert!(removed_wires(&mut seen, "w", &graph).is_empty(), "first look only records");
    // An unchanged graph is not rescanned: a planted key survives.
    seen.get_mut("w").unwrap().2.insert("planted".into());
    graph.dispatch(1, "agent.heartbeat", &json!({})).ok();
    assert!(removed_wires(&mut seen, "w", &graph).is_empty());
    assert!(seen.get_mut("w").unwrap().2.remove("planted"));
    graph.dispatch(1, "graph.disconnect", &json!({"from":"t1","to":"t2"})).unwrap();
    assert_eq!(removed_wires(&mut seen, "w", &graph), [sent].into());
    graph.remove(3);
    assert_eq!(removed_wires(&mut seen, "w", &graph), [completed].into());
    assert!(removed_wires(&mut seen, "w", &graph).is_empty());
}

fn send(client: &mut Client, value: Value) -> Result<(), Error> {
    queue(client, Message::Text(value.to_string().into()))
}
/// Discovery runs outside the server loop. A hook may register a different
/// agent in the same pane before the worker returns its observation.
fn scan_registration(node: &Value) -> Value {
    json!([node["provider"], node["pid"], node["started"], node["session_id"], node["transport"]])
}

fn scan_baseline(root: &mut Value, node: &Value) {
    for field in ["observed_turn", "rollout_scan"] {
        if let Some(value) = node.get(field) {
            // A null observed_turn identifies a sampled daemon thread with zero turns.
            root["session_id"] = node["session_id"].clone();
            root[field] = value.clone();
        }
    }
}

#[cfg(test)]
mod scan_tests {
    use super::*;

    #[test]
    fn empty_sample_is_distinct_from_first_attachment() {
        let mut root = json!({});
        scan_baseline(&mut root, &json!({"session_id":"a"}));
        assert!(root.get("observed_turn").is_none());
        scan_baseline(&mut root, &json!({"session_id":"a","observed_turn":null}));
        assert_eq!(root, json!({"session_id":"a","observed_turn":null}));
    }

    #[test]
    fn scan_follows_registration_across_status_changes_only() {
        let mut graph = graph::Graph::default();
        graph.add(1, "review".into());
        let start = json!({"provider":"codex","event":"SessionStart","pid":10,"session_id":"first"});
        graph.dispatch(1, "agent.event", &start).unwrap();
        let sampled = scan_registration(&graph.nodes["t1"]);
        graph.dispatch(1, "agent.event", &json!({"provider":"codex","event":"UserPromptSubmit","pid":10,"session_id":"first"})).unwrap();
        assert_eq!(sampled, scan_registration(&graph.nodes["t1"]));
        let mut replacement = start;
        replacement["session_id"] = json!("replacement");
        graph.dispatch(1, "agent.event", &replacement).unwrap();
        assert_ne!(sampled, scan_registration(&graph.nodes["t1"]));
    }
}

impl Server {
    fn stops_when_empty(&self) -> bool {
        // A server meant to be reached remotely stays, also while its address is taken.
        self.remote_listener.is_none() && self.remote_error.is_none()
    }

    fn catalog_counts(&self) -> [usize; 3] {
        [self.workspaces.len(), self.sessions.len(), self.chromiums.len()]
    }

    fn refresh_catalog(&mut self, now: Instant) -> Result<(), Error> {
        let snapshot = json!({
            "type": "session_list",
            "sessions": session_management::descriptions(self),
            "stops_when_empty": self.stops_when_empty(),
        });
        if self.catalog_snapshot != snapshot {
            self.catalog_revision = self.activity_clock.next();
            self.queue_owner_state()?;
            self.catalog_snapshot = snapshot;
        }
        // Check names and settled titles every 50 ms instead of on every 8 ms wake.
        self.catalog_due = Some((now + Duration::from_millis(50), self.catalog_counts()));
        Ok(())
    }

    fn send_catalog(&self, c: &mut Client) -> Result<(), Error> {
        let mut snapshot = self.catalog_snapshot.clone();
        snapshot["revision"] = json!(self.catalog_revision);
        send(c, snapshot)?;
        c.catalog_revision = self.catalog_revision;
        Ok(())
    }

    fn remote_descriptor(&self) -> Value {
        self.remote_listener.as_ref().map(|listener| json!({
            "url":format!("ws://{}",listener.local_addr().unwrap()),
            "token":self.remote_token,"protocol":VERSION,"pid":std::process::id()
        })).unwrap_or(Value::Null)
    }
    fn publish_descriptor(&self) -> Result<(), Error> {
        let remote=self.remote_descriptor();
        // Explicit --listen callers retain the old remote connection-file contract.
        let mut value=if remote.is_null() {
            json!({"url":self.endpoint,"token":self.local_token,"protocol":VERSION,"pid":std::process::id()})
        } else { remote.clone() };
        value["local"]=json!({"url":self.endpoint,"token":self.local_token,"protocol":VERSION,
            "restore_shell":self.settings.terminal.restore_shell()});
        value["remote"]=remote;
        owner_state::write_atomic(&self.descriptor, &serde_json::to_vec(&value)?)?;
        Ok(())
    }
    fn create_with_spawn(
        &mut self,
        workspace: &str,
        tab: Option<u64>,
        source: Option<u64>,
        options: Option<spawn::SpawnOptions>,
    ) -> Result<u64, Error> {
        self.create_with_environment(workspace, tab, source, options, &[], SavedIdentity::default(), None)
    }
    /// Restore a saved terminal ID when free, otherwise use the next terminal number.
    fn pane_identity(&self, saved: SavedIdentity) -> u64 {
        let next = saved.through.filter(|id| *id < SavedIdentity::LIMIT)
            .map_or(self.next, |id| self.next.max(id + 1));
        SavedIdentity::choose([saved.pane, None], next, |id| !self.sessions.contains_key(&id))
    }
    /// A new tab's identity: the saved one, else `fallback`, while no live tab
    /// has it, else the next unused one after `taken`.
    fn tab_identity(&self, saved: Option<u64>, fallback: u64, taken: u64) -> u64 {
        // The workspace layout accepts only positive tab IDs.
        SavedIdentity::choose([saved, Some(fallback)], self.next.max(taken.saturating_add(1)), |tab| {
            !self.sessions.values().any(|s| s.tab == tab) && !self.chromiums.values().any(|b| b.tab == tab)
        })
    }
    fn chromium_identity(&self, saved: Option<u64>, through: Option<u64>) -> Result<u64, Error> {
        let base = graffitty_protocol::pane_id::CHROMIUM_BASE;
        let id = SavedIdentity::choose_chromium(saved, through, self.next_chromium, |id| {
            !self.chromiums.contains_key(&id) && !self.retired_chromiums.iter().any(|b| b.id == id)
        });
        if id >= 2 * base { return Err("Chromium ID space exhausted".into()); }
        Ok(id)
    }

    fn identities_taken(&mut self, ids: &[u64]) {
        for id in ids {
            self.next = self.next.max(id + 1);
        }
    }
    /// Only server-owned integrations can set managed environment identities.
    /// Public SpawnOptions still reject every GRAFFITTY_* override.
    fn create_with_environment(
        &mut self,
        workspace: &str,
        tab: Option<u64>,
        source: Option<u64>,
        options: Option<spawn::SpawnOptions>,
        managed_environment: &[(&str, String)],
        saved: SavedIdentity,
        split_rect: Option<[f32; 4]>,
    ) -> Result<u64, Error> {
        if self.sessions.len() >= graffitty_workspace_core::session::MAX_TERMINALS_PER_SERVER {
            return Err(session_management::terminal_limit(self));
        }
        // New tabs inherit the source tab's layout area; splits keep their
        // existing settings. Rendering choices belong to each frontend.
        let mut initial_rect = split_rect;
        let inherited = if tab.is_none() {
            let state = self.workspace_state.snapshot(workspace);
            let settings = source.and_then(|id| self.sessions.get(&id))
                .filter(|session| session.workspace == workspace)
                .and_then(|session| state.tabs.get(&session.tab).cloned())
                .unwrap_or_else(|| {
                    let [width, height] = self.settings.terminal.workspace_size;
                    graffitty_workspace_core::state::TabSettings { area: [0., 34., f32::from(width), f32::from(height)-34.] }
                });
            let layout = state.layout.new_tab_layout();
            initial_rect = layout.enabled.then(|| layout.inner_area(settings.area));
            Some(settings)
        } else { None };
        let cwd = source.and_then(|id| self.sessions.get(&id)).and_then(Session::cwd);
        let effective = self.settings.spawn_options(options.as_ref());
        let prepared = effective.prepare(&self.shell, cwd.as_deref())?;
        let stable_shell = session::stable_shell_path(&effective, &self.shell, &prepared.shell);
        let id = self.pane_identity(saved);
        if id >= graffitty_protocol::pane_id::CHROMIUM_BASE { return Err("Terminal ID space exhausted".into()); }
        let new_tab = self.tab_identity(saved.tab, id, id);
        let initial_font = self.recent_font_size.unwrap_or_else(|| source.and_then(|id| self.sessions.get(&id)).map_or(self.settings.terminal.font.size, |s| s.font_size));
        let mut session = Session::new_with_font(
            id,
            tab.unwrap_or(new_tab),
            workspace,
            &self.shell,
            &self.endpoint,
            &uuid::Uuid::new_v4().simple().to_string(),
            &self.cli,
            cwd.as_deref(),
            Some(&prepared),
            Some(&stable_shell),
            Some((initial_font, self.fonts.metrics(initial_font), self.settings.terminal.content_insets)),
            initial_rect.map(|rect| workspace::content_size(rect, self.settings.terminal.content_insets)),
            managed_environment,
            self.holders.as_mut(),
        )?;
        session.checkpoint_shell = session::checkpoint_shell(
            &effective,
            &session.shell,
            &prepared,
            session.interactive_shell,
        );
        if let Some(source) = source.and_then(|id| self.sessions.get(&id)) {
            session.set_terminal_theme(source.terminal_theme().clone())?;
            // A split/new tab follows the live cwd, but retains the original
            // owner-side fallback if that directory is subsequently removed.
            if options.as_ref().and_then(|v| v.cwd.as_ref()).is_none() {
                session.initial_directory.clone_from(&source.initial_directory);
            }
        }
        // A pane that cannot keep its ID must not take another saved pane's.
        if let Some(through) = saved.through.filter(|id| *id < SavedIdentity::LIMIT) {
            self.identities_taken(&[through]);
        }
        self.identities_taken(&[id]);
        if tab.is_none() {
            self.identities_taken(&[new_tab]);
        }
        if let Some(tab) = tab {
            let n = self
                .sessions
                .values()
                .filter(|s| s.workspace == workspace && s.tab == tab)
                .count();
            session.rect[0] += n as f64 * 64.;
            session.rect[1] += n as f64 * 64.;
        }
        self.graphs
            .entry(workspace.into())
            .or_insert_with(|| graph::Graph::with_activity_clock(self.settings.nodes.clone(), self.activity_clock.clone()))
            .add(id, session.title());
        if let Some(pid) = session.pid() {
            self.resources.register(id, pid, Duration::from_secs(1), true);
        }
        self.sessions.insert(id, session);
        self.started_session = true;
        if self.workspaces.insert(workspace.into()) {
            self.workspace_incarnations.insert(workspace.into(), self.workspaces.info(workspace).id.0);
        }
        if let Some(settings) = inherited {
            let applied = (|| -> Result<(), Error> {
                workspace::reconcile_membership(self, workspace, false)?;
                let state = self.workspace_state.snapshot(workspace);
                self.workspace_state.edit(workspace, state.revision,
                    graffitty_workspace_core::state::Edit::Tab {
                        tab: new_tab, layout: state.layout.tabs[&new_tab].clone(), settings: Some(settings),
                    })?;
                workspace::sync_terminal_geometry(self, workspace)
            })();
            if let Err(error) = applied { self.close(id); return Err(error); }
        }
        Ok(id)
    }
    /// However a wire left the graph (disconnect, reconnect, pane close,
    /// port change, transfer), prune its route and unused reroutes in that
    /// workspace. Runs between client messages, after a frontend's own edits.
    /// Expired wires stay in the graph, so their routes stay too.
    fn prune_removed_wires(&mut self) -> Result<bool, Error> {
        self.wire_keys.retain(|workspace, _| self.graphs.contains_key(workspace));
        let mut changed = false;
        for (workspace, graph) in &self.graphs {
            let removed = removed_wires(&mut self.wire_keys, workspace, graph);
            changed |= self.workspace_state.prune_wires(workspace, &removed)?;
        }
        Ok(changed)
    }
    fn agents(&mut self) -> bool {
        let before: HashMap<_, _> = self.graphs.iter().map(|(key, graph)| (key.clone(), graph.notification_revision())).collect();
        let mut program_status_reset = false;
        for graph in self.graphs.values_mut() {
            graph.expire();
        }
        for (key, context, result) in self.workers.poll() {
            if key.starts_with("context:") {
                agent_context::finish(self, &key, &context, &result);
            } else if key == "foreground_apps" {
                for root in context.as_array().into_iter().flatten() {
                    let Some(id) = root["id"].as_u64() else { continue };
                    let Some(session) = self.sessions.get_mut(&id) else { continue };
                    // Ignore a worker observation of a job that has already left.
                    if json!(session.pid()) != root["pid"] || json!(session.foreground()) != root["foreground"] {
                        continue;
                    }
                    if let Some(app) = result.get(pane_address(id)).filter(|v| v.is_object()) {
                        self.foreground_apps.insert(id, app.clone());
                        if session.reset_program_status_at_shell(app) {
                            program_status_reset = true;
                            self.checkpoint_lifecycle.reported(id, &session.program_status);
                            if let Some(graph) = self.graphs.get_mut(&session.workspace) {
                                graph.observe_program_status(id, None);
                            }
                        }
                    }
                }
            } else if key == "scan" {
                if let Some(found) = result.as_object() {
                    for (key, state) in found {
                        let Some(id) = key
                            .strip_prefix('t')
                            .and_then(|s| s.parse::<u64>().ok())
                        else {
                            continue;
                        };
                        let Some(session) = self.sessions.get(&id) else {
                            continue;
                        };
                        if session.exited && state["status"] != "offline" { continue; }
                        let graph = self.graphs.get_mut(&session.workspace).unwrap();
                        let Some(previous) = graph.nodes.get(key).cloned() else {
                            continue;
                        };
                        if context.get(key) != Some(&scan_registration(&previous)) { continue; }
                        if previous["transport"] != "inbox"
                            && !graffitty_workspace_core::graph::is_custom_node(&previous) {
                            self.checkpoint_lifecycle.observe(id, state);
                        }
                        let outcomes = graph.observe_agent_outcomes(id, state);
                        if !outcomes.is_empty() || state["turn_outcomes"].is_array() {
                            self.completions.observe_turns(&session.workspace, id, &previous, graph, outcomes);
                        } else {
                            self.completions.observe(&session.workspace, id, &previous, graph);
                        }
                    }
                }
            } else if key.starts_with("completion:") {
                self.completions.finish(&key, &result, &mut self.graphs);
            } else if key.starts_with("native:") {
                native_delivery::finish_poll(&mut self.native_pending, &mut self.graphs, &context, &result);
            } else if key.starts_with("cancel:") {
                native_delivery::finish_cancel(&mut self.native_pending, &mut self.graphs, &context, &result);
            } else if key.starts_with("deliver:") {
                if let Some(graph) = self.graphs.get_mut(context["workspace"].as_str().unwrap_or("")) {
                    graph.push_finished(context["event"]["event_id"].as_str().unwrap_or(""));
                }
                if let Some(delay) = native_delivery::defer_submit(&mut self.graphs, &context, &result) {
                    let target = format!("{}/{}", context["workspace"].as_str().unwrap_or(""), pane_address(context["id"].as_u64().unwrap_or(0)));
                    self.codex_retry_after.insert(target, Instant::now() + delay);
                } else {
                    native_delivery::finish_submit(&mut self.native_pending, &mut self.graphs, context, &result);
                }
            }
        }
        self.completions.advance(&mut self.graphs);
        for (key, request) in self.completions.requests() {
            if self.workers.start(&self.cli, key.clone(), request, json!({})) {
                self.completions.launched(&key);
            }
        }
        for (id, record) in native_delivery::cancellations(&mut self.native_pending, &self.graphs) {
            if self.workers.start(&self.cli,format!("cancel:{id}"),json!({"op":"codex_cancel","target":record["target"],"submission_id":record["submission_id"],"event_id":id}),record.clone()) { self.native_pending.get_mut(&id).unwrap().cancelling = true; }
        }
        let groups: HashMap<_, _> = self.sessions.values_mut().filter(|s| !s.exited)
            .map(|s| {
                let pgid = s.foreground();
                // A `process` effect hold ends with the group that printed it.
                s.effect_holds.foreground_changed(pgid);
                (s.id, pgid)
            }).collect();
        if !groups.is_empty() && !self.workers.busy("foreground_apps")
            && (groups != self.app_groups || self.app_scan_at.elapsed() >= Duration::from_millis(400))
        {
            let roots: Vec<_> = self.sessions.values().filter(|s| !s.exited).map(|s| {
                let key = pane_address(s.id);
                let node = &self.graphs[&s.workspace].nodes[&key];
                json!({"id":s.id,"node":key,"pid":s.pid(),"foreground":groups[&s.id],
                    "agent":{"pid":node["pid"],"provider":node["provider"],"started":node["started"],
                        "integrated":node["integrated"]}})
            }).collect();
            if self.workers.foreground(json!(roots)) {
                self.app_groups = groups;
                self.app_scan_at = Instant::now();
            }
        }
        self.foreground_apps.retain(|id, _| self.sessions.get(id).is_some_and(|s| !s.exited));
        if self.scan_at.elapsed() > Duration::from_secs(2) && !self.workers.busy("scan") {
            let mut registrations = serde_json::Map::new();
            let roots: Vec<_> = self.sessions.values().filter_map(|s| {
                let key = pane_address(s.id);
                let node = &self.graphs[&s.workspace].nodes[&key];
                // A closed shell's PID can be reused. Only check its registered agent.
                let shell = if s.exited { None } else { s.pid() };
                if shell.is_none() && (node["pid"].is_null() || node["status"] == "offline") { return None; }
                let mut root = json!({"node":key,"pid":shell,"agent_pid":node["pid"],"started":node["started"],
                    "provider_home":node["provider_home"],"launch_context":node["launch_context"]});
                scan_baseline(&mut root, node);
                registrations.insert(key, scan_registration(node));
                Some(root)
            }).collect();
            if !roots.is_empty() && self.completions.ready_for_scan() {
                self.workers.start(&self.cli, "scan".into(), json!({"op":"scan","roots":roots}), Value::Object(registrations));
            }
            let mut targets: HashMap<String, Vec<Value>> = HashMap::new();
            for submission in self.native_pending.values() {
                let record = &submission.record;
                if !self.graphs.get(record["workspace"].as_str().unwrap_or("")).is_some_and(|g| native_delivery::allowed(g, record)) { continue; }
                targets.entry(record["event"]["target"].as_str().unwrap_or("").into()).or_default().push(record.clone());
            }
            for (target, records) in targets {
                self.workers.start(&self.cli, format!("native:{target}"),
                    json!({"op":"codex_queue_status","target":records[0]["target"]}),json!({"records":records}));
            }
            self.scan_at = Instant::now();
        }
        self.codex_retry_after.retain(|_, at| *at > Instant::now());
        let (mut waiting, mut pushing) = (Vec::new(), Vec::new());
        for (workspace, graph) in &self.graphs {
            for (key, queue) in &graph.queues {
                let Some(event) = queue.first() else {
                    continue;
                };
                if !graph.allowed(event) { continue; }
                let Some(node) = graph.nodes.get(key) else {
                    continue;
                };
                let provider = node["provider"].as_str().unwrap_or("");
                if node["transport"] == "inbox" || node["status"] == "offline" || !["codex", "claude"].contains(&provider) {
                    continue;
                }
                // New Codex messages go straight into the conversation (turn/steer or
                // turn/start), so queue reconciliation records no longer gate them.
                // Keep FIFO order and recheck the wire and receiver before every retry.
                if provider == "codex" && self.codex_retry_after.contains_key(&format!("{workspace}/{key}")) {
                    continue;
                }
                if provider == "claude" && node["socket_path"].as_str().unwrap_or("").is_empty() {
                    // Show why the head message cannot be sent yet.
                    let status = node["discovery_note"].as_str()
                        .map_or("queued in Graffitty".to_owned(), |note| format!("waiting: {note}"));
                    waiting.push((workspace.clone(), event.clone(), status));
                    continue;
                }
                let id = key
                    .trim_start_matches('t')
                    .parse::<u64>()
                    .unwrap_or(0);
                if self.sessions.get(&id).is_none_or(|s| s.typing_guard.blocked()) { continue; }
                let text = graph.delivery_prompt(event);
                let mut request = json!({"op":"claude_send","target":node,"text":text,"event_id":event["event_id"]});
                let mut context = json!({"id":id,"workspace":workspace,"target":node,"inbox_generation":graph.inbox_generation(key),"event":event,"text":text});
                if provider == "codex" {
                    let room = native_delivery::queue_room(&self.native_pending, self.workers.codex_adds());
                    request["op"] = json!("codex_queue");
                    request["allow_queue"] = json!(room);
                    context["allow_queue"] = json!(room);
                }
                if self.workers.start(&self.cli, format!("deliver:{id}"), request, context) {
                    pushing.push((workspace.clone(), event["event_id"].as_str().unwrap_or("").to_owned()));
                }
            }
        }
        for (workspace, event, status) in waiting {
            if let Some(graph) = self.graphs.get_mut(&workspace) { graph.queued_status(&event, &status); }
        }
        // graph.take must not also hand these to the receiver.
        for (workspace, event_id) in pushing {
            if let Some(graph) = self.graphs.get_mut(&workspace) { graph.push_started(&event_id); }
        }
        program_status_reset
            || self.graphs.iter().any(|(key, graph)| before.get(key) != Some(&graph.notification_revision()))
    }
    fn remember_font_size(&mut self, size: Option<u16>) {
        if self.recent_font_size != size {
            self.recent_font_size = size;
            recent::save(&self.descriptor, size, self.settings.terminal.font.size);
        }
    }

    #[cfg(target_os = "macos")]
    fn sync_chromium_windows(&mut self) {
        let roots: Vec<_> = self.chromiums.values().filter(|b|b.main_window)
            .map(|b|b.id).collect();
        for root in roots {
            let session = self.chromiums[&root].session_id;
            let windows: Vec<i64> = self.chromiums[&root].state["windows"].as_array()
                .map(|a|a.iter().filter_map(|w|w["id"].as_i64()).collect()).unwrap_or_default();
            for window in windows {
                if self.chromiums[&root].window_is_closing(window) { continue; }
                if self.chromiums.values().any(|b|b.session_id==session && b.state["windowId"]==window) { continue; }
                if self.chromiums.len() >= 32 { break; }
                let Ok(id) = self.chromium_identity(None, None) else { break };
                match self.chromiums[&root].sibling(id,window,self.resources.clone()) {
                    Ok(chromium)=>{self.next_chromium = id + 1; self.chromiums.insert(id,chromium);self.lifecycle_dirty=true;},
                    Err(error)=>eprintln!("Could not mirror Chromium window: {error}"),
                }
            }
        }
        let closed:Vec<_>=self.chromiums.values().filter(|b|b.state["closed"]==true).map(|b|b.id).collect();
        for id in closed { self.retire_chromium(id); }
    }
    fn retire_chromium(&mut self, id: u64) {
        filetree::closing(self, id);
        if let Some(chromium) = self.chromiums.remove(&id) {
            self.lifecycle_dirty = true;
            self.closed_chromiums.remember(id, &chromium.workspace);
            let tab = chromium.tab;
            if chromium.main_window {
                let replacement=self.chromiums.values().filter(|b|b.session_id==chromium.session_id).map(|b|b.id).min();
                if let Some(replacement)=replacement {
                    for other in self.chromiums.values_mut().filter(|b|b.session_id==chromium.session_id) {
                        other.main_window=other.id==replacement;
                        other.state["mainWindow"]=json!(other.main_window);
                        other.owner=if other.main_window {if chromium.owner==id {other.id}else{chromium.owner}} else {replacement};
                    }
                }
            }
            chromium.stop();
            self.retired_chromiums.push(chromium);
            if !self.sessions.values().any(|s|s.tab==tab) && !self.chromiums.values().any(|b|b.tab==tab) {
                self.tab_titles.remove(&tab);
            }
        }
    }
    /// `roots` and every terminal [`Self::close`] ends with them.
    fn closing_with(&self, roots: impl IntoIterator<Item = u64>) -> std::collections::BTreeSet<u64> {
        let links: Vec<_> = self.sessions.values().filter(|s| s.dies_with_parent)
            .filter_map(|s| Some((s.id, s.spawned_by?))).collect();
        graffitty_workspace_core::closing::closing_with(roots, &links)
    }
    fn close(&mut self, id: u64) {
        filetree::closing(self, id);
        // Children end with their parent unless they asked to outlive it;
        // survivors forget the parent instead of pointing at a closed pane.
        let children: Vec<(u64, bool)> = self.sessions.values()
            .filter(|s| s.spawned_by == Some(id)).map(|s| (s.id, s.dies_with_parent)).collect();
        let ending: Vec<u64> = children.iter().filter(|(_, dies)| *dies).map(|(id, _)| *id).collect();
        let surviving: Vec<u64> = children.iter().filter(|(_, dies)| !*dies).map(|(id, _)| *id).collect();
        for child in surviving {
            if let Some(session) = self.sessions.get_mut(&child) { session.spawned_by = None; }
        }
        for child in ending {
            self.close(child);
        }
        if let Some(session) = self.sessions.remove(&id) {
            self.uploads.remove(&self.owner_runtime.join("files"), id);
            self.checkpoint_lifecycle.closed(id);
            self.pending_wires.remove(&id);
            self.pending_wires.retain(|_, pending| pending.parent != id);
            self.lifecycle_dirty = true;
            self.resources.remove(id);
            if !self.sessions.values().any(|s| s.tab == session.tab) && !self.chromiums.values().any(|b| b.tab == session.tab) {
                self.tab_titles.remove(&session.tab);
            }
            if let Some(graph) = self.graphs.get_mut(&session.workspace) {
                graph.remove(id);
            }
            let ids = regroup::owned_chromium_ids(id, self.chromiums.values().map(|b|(b.id,b.owner)));
            for id in ids {
                self.retire_chromium(id);
            }
        }
    }
    fn retire_empty_workspaces(&mut self) -> Result<(), Error> {
        if !self.lifecycle_dirty { return Ok(()); }
        // Publish membership before session_closed, even if a new pane replaces an exit.
        self.catalog_due = None;
        let empty: Vec<_> = self.workspaces.iter().filter(|name| {
            !self.sessions.values().any(|s| &s.workspace == *name)
                && !self.chromiums.values().any(|b| &b.workspace == *name)
        }).cloned().collect();
        for name in empty {
            self.workspace_state.remove_live(&name, true)?;
            self.graphs.remove(&name);
            self.workspaces.remove(&name);
            self.workspace_incarnations.remove(&name);
        }
        self.lifecycle_dirty = false;
        Ok(())
    }
    // Used before frontend routing as well as by the headless server.
    fn chromium_target_params(&mut self, caller: u64, params: &Value) -> Result<Value, Error> {
        let Some(target) = params.get("chromium") else {
            return Ok(params.clone());
        };
        let target = target.as_str().ok_or("Chromium target must be a string")?;
        let workspace = self
            .sessions
            .get(&caller)
            .map(|s| s.workspace.clone())
            .or_else(|| self.chromiums.get(&caller).map(|b| b.workspace.clone()))
            .ok_or("Unknown pane")?;
        workspace::sync(self, &workspace)?;
        let state = self.workspace_state.snapshot(&workspace);
        let Some(key) = terminal_api::resolve_in_workspace(&state, &workspace, target) else {
            return Err(self.closed_chromiums.unresolved_target(&workspace, target, &params["action"],
                |id| self.chromiums.contains_key(&id)));
        };
        let id = graffitty_workspace_core::pane_id::parse(&key).unwrap();
        if !self.chromiums.contains_key(&id) {
            return Err(api::error(
                "invalid_target",
                "Target is a terminal pane, not a Chromium pane",
            ));
        }
        let chromium = &self.chromiums[&id];
        let mut owner=chromium.owner;
        for _ in 0..self.chromiums.len() {
            let Some(parent)=self.chromiums.get(&owner) else {break};
            if parent.owner==owner {break}
            owner=parent.owner;
        }
        api::chromium_owner(
            filetree::owner(self, caller),
            filetree::owner(self, owner),
            chromium.workspace == workspace,
        )?;
        let mut params = params.clone();
        params["chromium"] = json!(key);
        Ok(params)
    }

    fn dispatch(&mut self, id: u64, method: &str, params: &Value) -> Result<Value, Error> {
        if !params.is_object() {
            return Err(api::error("invalid_params", "Expected object params"));
        }
        let workspace = self
            .sessions
            .get(&id)
            .map(|s| s.workspace.clone())
            .or_else(|| {
                self.chromiums
                    .get(&id)
                    .filter(|b| {
                        b.owner == id
                            && method.starts_with("chromium.")
                            && method != "chromium.create"
                    })
                    .map(|b| b.workspace.clone())
            })
            .ok_or("Unknown pane")?;
        if method == "agent.delivery" {
            let event_id = params["event_id"].as_str().ok_or("Expected event_id")?;
            let ready = self.sessions.get(&id).is_some_and(|s| !s.typing_guard.blocked())
                && self.graphs.get(&workspace).is_some_and(|graph|
                    graph.queues.get(&pane_address(id)).is_some_and(|queue|
                        queue.iter().any(|event| event["event_id"] == event_id && graph.allowed(event))));
            return Ok(json!({"ready":ready}));
        }
        let normalized;
        let params = if method.starts_with("chromium.") {
            normalized = self.chromium_target_params(id, params)?;
            &normalized
        } else {
            params
        };
        if method == "chromium.open" {
            let path = params["path"].as_str().ok_or("Expected file path")?;
            let target = params["chromium"]
                .as_str()
                .and_then(graffitty_workspace_core::pane_id::parse);
            let force_new = params
                .get("new")
                .map(|v| v.as_bool().ok_or("new must be a boolean"))
                .transpose()?
                .unwrap_or(false);
            let explicit_profile = !params["profile"].is_null() || !params["profile_template"].is_null();
            if target.is_some() && explicit_profile {
                return Err("Profile options create a chromium pane; they cannot be combined with --target".into());
            }
            let profile = chromium::Profile::select(params, &self.settings.chromium)?;
            return filetree::open_chromium_file(self, id, path, target, force_new, profile);
        }
        if method == "filetree.toggle" {
            return filetree::toggle(self, id, params);
        }
        if method == "filetree.open_file" {
            return filetree::open_file(self, id, params);
        }
        if method == "pane.send" {
            return filetree::send(self, id, params);
        }
        if method == "window.set_title" || method == "chromium.set_title" {
            return titles::set(self, id, method, params);
        }
        if method == "tab.set_title" {
            let tabs: std::collections::BTreeSet<_> = self
                .sessions
                .values()
                .filter(|s| s.workspace == workspace)
                .map(|s| s.tab)
                .chain(self.chromiums.values().filter(|b|b.workspace==workspace).map(|b|b.tab))
                .collect();
            let target = if let Some(position) = params["position"].as_u64() {
                // Positions follow the workspace's tab order, not tab IDs.
                let index = position.checked_sub(1).ok_or("Tab positions start at 1")?;
                workspace::sync(self, &workspace)?;
                *self
                    .workspace_state
                    .snapshot(&workspace)
                    .order
                    .get(usize::try_from(index)?)
                    .ok_or("Unknown tab position")?
            } else if let Some(target) = params["id"].as_u64() {
                target
            } else if let Some(target) = params["target"].as_str() {
                if target.starts_with(['@', ':']) {
                    workspace::sync(self, &workspace)?;
                    terminal_api::tab(&self.workspace_state.snapshot(&workspace), target)
                        .ok_or("Unknown tab target")?
                } else {
                    let pane = target.trim_start_matches('t').parse::<u64>()?;
                    self.sessions
                        .get(&pane)
                        .filter(|s| s.workspace == workspace)
                        .ok_or("Unknown pane")?
                        .tab
                }
            } else {
                self.sessions[&id].tab
            };
            if !tabs.contains(&target) {
                return Err("Tab is not in this workspace".into());
            }
            let title = titles::validate(&params["title"])?;
            if title.is_empty() {
                self.tab_titles.remove(&target);
            } else {
                self.tab_titles.insert(target, title.into());
            }
            return Ok(json!({"id":target,"title":title}));
        }
        if method == "agent.event" && params["event"] == "UserPromptSubmit" {
            self.native_pending.retain(|_, submission| !native_delivery::prompt_started(submission, id, params));
        }
        if method == "session.capture" {
            if params["layout"] == true {
                return session_checkpoints::capture(self, &[workspace.clone()]);
            }
            let s = &self.sessions[&id];
            return Ok(json!({"text":s.history()?,"columns":s.columns,"rows":s.rows}));
        }
        if method == "chromium.create" {
            if self.chromiums.len() >= 32 {
                return Err("Server chromium limit reached".into());
            }
            if self.chromiums.values().filter(|b| b.owner == id).count() >= 8 {
                return Err("Maximum 8 chromiums per terminal".into());
            }
            let url = params["url"].as_str().unwrap_or("about:blank");
            if !chromium::is_allowed_web_url(url) {
                return Err(api::error("invalid_url", "Use http(s) or about:blank"));
            }
            let profile = chromium::Profile::select(params, &self.settings.chromium)?;
            let template = match &profile {
                chromium::Profile::Template(path) => json!(path.to_string_lossy()),
                _ => Value::Null,
            };
            if params.get("id").is_some_and(|saved| !saved.is_u64()) {
                return Err("Expected a saved chromium ID".into());
            }
            if params.get("through").is_some_and(|value| !value.is_u64()) {
                return Err("Expected a saved Chromium ID in through".into());
            }
            let chromium_id = self.chromium_identity(params["id"].as_u64(), params["through"].as_u64())?;
            let chromium = chromium::Chromium::new(
                chromium_id,
                id,
                workspace.clone(),
                self.sessions[&id].tab,
                url.into(),
                profile,
                params.get("adapter_luid").map(|v| v.as_i64().ok_or("Expected a Windows adapter LUID")).transpose()?,
                &self.settings.chromium,
                Arc::clone(&self.resources),
            )?;
            let result = json!({"chromium":pane_address(chromium_id),"id":chromium_id,
                "surface":chromium_id,"pane":pane_address(chromium_id),"tab_id":id,
                "native_visible":false,"profile":chromium.state["profile"],
                "temporary_profile":chromium.state["temporaryProfile"],"profile_template":template,"exited":false});
            self.next_chromium = self.next_chromium.max(chromium_id + 1);
            self.chromiums.insert(chromium_id, chromium);
            let tab = self.sessions[&id].tab;
            if let Err(error) = workspace::place_chromium_beside_owner(self, &workspace, tab, id, chromium_id) {
                // The Chromium still opens, where a new pane would by default.
                eprintln!("[chromium] could not place %{chromium_id} beside %{id}: {error}");
            }
            return Ok(result);
        }
        if method.starts_with("chromium.") {
            let chromium_id = params["chromium"]
                .as_str()
                .and_then(graffitty_workspace_core::pane_id::parse)
                .ok_or_else(|| api::error("invalid_target", "Explicit cN required"))?;
            let chromium = self
                .chromiums
                .get_mut(&chromium_id)
                .ok_or_else(|| api::error("not_found", "Chromium no longer exists"))?;
            match method {
                "chromium.close" => {
                    self.retire_chromium(chromium_id);
                    return Ok(json!({"closed":params["chromium"]}));
                }
                "chromium.restart" => {
                    let replacement = chromium.restart(&self.settings.chromium, Arc::clone(&self.resources))?;
                    // Dropping the stopped chromium reaps its finished worker.
                    self.chromiums.insert(chromium_id, replacement);
                    return Ok(json!({"restarted":params["chromium"]}));
                }
                "chromium.input" => {
                    chromium.input(params.get("event").cloned().ok_or("Expected input event")?)?;
                    return Ok(json!({"accepted":true}));
                }
                "chromium.result" => {
                    let ticket = params["ticket"].as_u64().ok_or("Expected ticket")?;
                    return Ok(chromium.results.remove(&ticket).unwrap_or(Value::Null));
                }
                "chromium.command" => {
                    let action = params["action"].as_str().ok_or("Expected action")?;
                    let args = params.get("args").cloned().unwrap_or(json!({}));
                    chromium::validate_rpc_command(action, &args)?;
                    self.chromium_ticket += 1;
                    chromium.command(self.chromium_ticket, action.into(), args)?;
                    return Ok(json!({"ticket":self.chromium_ticket}));
                }
                "chromium.attach" | "chromium.detach" | "chromium.eval" | "chromium.snapshot" | "chromium.fill" | "chromium.scroll"
                | "chromium.navigate" | "chromium.click" | "chromium.press" | "chromium.wait" => {
                    if method == "chromium.navigate"
                        && !params["url"].as_str().is_some_and(chromium::is_allowed_web_url)
                    {
                        return Err(api::error("invalid_url", "Use http(s) or about:blank"));
                    }
                    self.chromium_ticket += 1;
                    chromium.command(self.chromium_ticket, method.into(), params.clone())?;
                    return Ok(json!({"_ticket":self.chromium_ticket,"_chromium":chromium_id}));
                }
                _ => return Err("Unsupported headless chromium method".into()),
            }
        }
        if method == "graph.spawn" {
            // The same launch as terminal.run --agent: the new agent records
            // this terminal as its parent and accepts the same placement.
            let mut request = params.clone();
            let provider = request.as_object_mut().unwrap().remove("provider").ok_or("Expected provider")?;
            request["agent"] = provider;
            return terminal_run::run(self, id, &request);
        }
        if method == "notification.bind" {
            let event_id = params["event_id"].as_str().ok_or("Expected event ID")?;
            let notification_id = params["notification_id"]
                .as_str()
                .ok_or("Expected notification ID")?;
            if notification_id.len() > 256 {
                return Err("Notification ID too long".into());
            }
            let graph = &self.graphs[&workspace];
            let event = graph
                .queues
                .get(&pane_address(id))
                .and_then(|q| q.iter().find(|e| e["event_id"] == event_id))
                .ok_or("Pending event not found")?
                .clone();
            if !graph.allowed(&event) { return Err("Pending event not found".into()); }
            let session = self.sessions.get_mut(&id).unwrap();
            session.notification_sequence += 1;
            session.notifications.push_back((session.notification_sequence,json!({"binding":{"notification_id":notification_id,"event":event,"focus_target":params.get("focus_target").cloned().unwrap_or(json!("original"))}})));
            if session.notifications.len() > 256 {
                session.notifications.pop_front();
            }
            return Ok(json!({"ok":true}));
        }
        if method == "graph.connect" {
            regroup::validate_connection(self, &workspace, params)?;
        }
        if method == "graph.read" {
            let source = params["node"].as_str().ok_or("Expected node")?;
            let graph = &self.graphs[&workspace];
            if !graph.can_read(source, &pane_address(id)) {
                return Err(Box::new(DispatchError(graph.read_denied(source, &pane_address(id)))));
            }
            let node = graph.nodes.get(source).ok_or("Unknown node")?;
            let path = node["transcript_path"]
                .as_str()
                .ok_or("Session transcript is not available yet")?;
            let mut file = std::fs::File::open(path)?;
            let size = file.metadata()?.len();
            let sessions = json!([{"provider":node["provider"],"id":node["session_id"],"path":path,"checkpoint":{"byte_offset":size}}]);
            if let Some(offset) = params["offset"].as_u64() {
                use std::io::{Seek, SeekFrom};
                file.seek(SeekFrom::Start(offset))?;
                let mut bytes = Vec::new();
                file.take(512 * 1024).read_to_end(&mut bytes)?;
                // Leave a character cut by the chunk or the writer for the next read.
                let partial = bytes.utf8_chunks().last().map_or(0, |chunk| {
                    let tail = chunk.invalid();
                    if std::str::from_utf8(tail).is_err_and(|e| e.error_len().is_none()) { tail.len() } else { 0 }
                });
                bytes.truncate(bytes.len() - partial);
                if !graph.can_read(source, &pane_address(id)) {
                    return Err(Box::new(DispatchError(graph.read_denied(source, &pane_address(id)))));
                }
                if !bytes.is_empty() {
                    self.graphs.get_mut(&workspace).unwrap().record_read(source, &pane_address(id));
                }
                return Ok(
                    json!({"sessions":sessions,"text":String::from_utf8_lossy(&bytes),"offset":offset,"next_offset":offset+bytes.len() as u64,"size":size}),
                );
            }
            if !graph.can_read(source, &pane_address(id)) {
                return Err(Box::new(DispatchError(graph.read_denied(source, &pane_address(id)))));
            }
            return Ok(json!({"sessions":sessions,"size":size,"format":"jsonl"}));
        }
        let graph = self.graphs
            .get_mut(&workspace)
            .unwrap();
        let result = graph.dispatch(id, method, params)?;
        if method == "agent.event" {
            if params["event"] == "SessionStart" && let Some(pending) = self.pending_wires.remove(&id) {
                // The lead's declared wiring, now that the child advertises ports.
                let outcome = graph_wiring::apply(graph, pending.parent, id, &pending.wires);
                if let Some(failed) = outcome["failed"].as_array().filter(|f| !f.is_empty()) {
                    eprintln!("[graph] %{} wiring %{} -> {}", pending.parent, id, Value::Array(failed.clone()));
                }
            }
            self.checkpoint_lifecycle.hook(id, &params["event"], &graph.nodes[&pane_address(id)]);
            if matches!(params["event"].as_str(), Some("SessionStart" | "SessionEnd")) {
                self.app_scan_at = Instant::now() - Duration::from_millis(400);
            }
        }
        Ok(result)
    }
    /// Which window answers a terminal's window commands: the one that typed
    /// into the terminal, then the one that typed in this workspace last
    /// (agents and scripts typing through the CLI count as neither), then one
    /// showing the terminal's tab.
    fn preferred_windows(&self, session: &Session) -> Vec<u64> {
        let mut preferred: Vec<u64> = session.typed_by.into_iter().collect();
        preferred.extend(self.frontend.typed(&session.workspace));
        preferred.extend(self.size_claims.showing(&session.workspace, session.tab));
        preferred
    }

    /// Gives a pane from `tiling.new-window` the keyboard in the window that
    /// `tiling.focus` would use. Other windows keep their own focus.
    fn focus_created_tile(&mut self, request: &Value, created: &Value) {
        if !created.is_string() { return; }
        let Some(session) = request["token"].as_str()
            .and_then(|token| self.sessions.values().find(|s| s.token == token)) else { return };
        let (workspace, id) = (session.workspace.clone(), session.id);
        let preferred = self.preferred_windows(session);
        // The command already has its answer; no window is fine too.
        let (reply, _) = std::sync::mpsc::sync_channel(1);
        let _ = self.frontend.enqueue(&workspace, id,
            &json!({"method":"tiling.focus","params":{"pane":created}}), reply, &preferred);
    }

    fn request(&mut self, id: u64, method: &str, params: &Value) -> Result<api::Reply, Error> {
        if frontend::needs_window(method) {
            // No window showing this session took it (lib.rs routes those first).
            return Err(api::error("frontend_unavailable", &format!(
                "{method} needs a Graffitty window showing this session, and none is open. Open the session in the Graffitty app, then retry.")));
        }
        if tiling_api::handles(method) {
            return tiling_api::dispatch(self, id, method, params).map(|result| api::Reply::Ready(json!({"result":result})));
        }
        if method == "navigator.input" {
            let session = self.sessions.get(&id).ok_or("Unknown navigator pane")?;
            navigator::input(&self.settings.navigator, session.foreground(), params)
        } else if method == "navigator.select" {
            navigator::select(&self.settings.navigator, params).map(api::Reply::Ready)
        } else if method == "navigator.configure" {
            let algorithm = params["algorithm"].as_str().ok_or("Expected navigation algorithm")?;
            let mut config = self.settings.navigator.clone();
            config.algorithm = algorithm.into();
            config.validate()?;
            self.settings.navigator = config;
            Ok(api::Reply::Ready(json!({"result":self.settings.navigator})))
        } else if method.starts_with("dictation.") {
            self.dictation.request(&self.settings.dictation, id, method, params, None)
        } else if method == "pane.list" {
            // Every session on this server, not only the caller's window.
            let object = params.as_object().ok_or_else(|| api::error("invalid_params", "Expected object params"))?;
            if object.keys().any(|key| key != "target") {
                return Err(api::error("invalid_params", "pane.list accepts only target"));
            }
            let target = params.get("target").filter(|v| !v.is_null()).map(|v| v.as_str()
                .ok_or_else(|| api::error("invalid_target", "target must be a string"))).transpose()?;
            controller::list_panes(self, target).map(|result| api::Reply::Ready(json!({"result":result})))
        } else if terminal_api::handles(method) {
            terminal_api::dispatch(self, id, method, params)
        } else if effects_api::handles(method) {
            effects_api::dispatch(self, id, method, params).map(|result| api::Reply::Ready(json!({"result":result})))
        } else if method == "terminal.run" {
            terminal_run::run(self, id, params).map(|result| api::Reply::Ready(json!({"result":result})))
        } else if method == "pane.place" {
            terminal_run::place(self, id, params).map(|result| api::Reply::Ready(json!({"result":result})))
        } else {
            self.dispatch(id, method, params).map(|result| api::Reply::Ready(json!({"result":result})))
        }
    }
    fn api(&mut self, value: Value) -> api::Reply {
        let result = (|| -> Result<api::Reply, Error> {
            if self.closing {
                return Err(api::error("server_closing", "Server is closing"));
            }
            if value["method"] == "agent.context" {
                return agent_context::start(self, &value);
            }
            if pane_claim::handles(value["method"].as_str().unwrap_or("")) {
                return pane_claim::dispatch(self, &value);
            }
            if session_management::handles(value["method"].as_str().unwrap_or("")) {
                if value["token"].as_str() != Some(self.local_token.as_str()) {
                    return Err(api::error("forbidden", "Local server capability required"));
                }
                return session_management::dispatch(self, &value).map(|result| api::Reply::Ready(json!({"result":result})));
            }
            if value["method"] == "terminal.put" && value["token"].as_str() == Some(self.local_token.as_str()) {
                return controller::dispatch(self, &json!({"version":value["version"],"method":value["method"],"params":value["params"]}));
            }
            let (id, method, params) = api::request(&value, |token| {
                self.sessions.values().find(|s| s.token == token).map(|s| s.id)
            })?;
            self.request(id, method, &params)
        })();
        let result = result.and_then(|reply| self.commit_api_reply(value["method"].as_str(), reply));
        match result {
            Ok(reply) => reply,
            Err(error) => {
                api::Reply::Ready(json!({"error":error_details(&error)}))
            }
        }
    }
    /// The topology as one client sees it, including who sizes each tab.
    fn client_topology(&mut self, workspace: &str, client: u64) -> Value {
        self.client_topology_with(workspace, client, true)
    }
    /// `journal` false leaves the graph's journal `null`, for
    /// `SentTopology::changed` to fill in only when the topology goes out.
    fn client_topology_with(&mut self, workspace: &str, client: u64, journal: bool) -> Value {
        let mut topology = self.topology(workspace, journal);
        self.size_claims.annotate(&mut topology, workspace, client);
        topology
    }
    fn topology(&mut self, workspace: &str, journal: bool) -> Value {
        if let Err(error) = workspace::reconcile(self, workspace, true) {
            eprintln!("[workspace] {error}");
        }
        let state = self.workspace_state.snapshot(workspace);
        let sessions: Vec<_> = self.sessions.values().filter(|s| s.workspace == workspace).collect();
        let panes: Vec<_> = sessions.iter().map(|s| {
            let rect = state.layout.tabs.get(&s.tab).and_then(|t|t.window(&pane_address(s.id)))
                .map(|w| w.rect.map(f64::from)).unwrap_or(s.rect);
            json!({"id":s.id,"tab":s.tab,"title":s.title(),"title_is_fallback":s.pinned_title.is_empty() && s.automatic_title().is_empty(),"pinned_title":s.pinned_title,"builtin_title":s.builtin_title,"automatic_title":s.automatic_title(),"rect":rect,"columns":s.columns,"rows":s.rows,"exited":s.exited,"font_size":s.font_size,"font_metrics":self.fonts.metrics(s.font_size),"content_insets":self.settings.terminal.content_insets,"pid":s.pid(),"shell":s.shell,"app":self.foreground_apps.get(&s.id).cloned().unwrap_or(json!({})),"limits":s.limits,"spawned_by":s.spawned_by,"dies_with_parent":s.dies_with_parent,"effect_holds":s.effect_holds.snapshot(),"filetree":filetree::checkpoint(self, s.id),"filetree_owner":filetree::connection_owner(self, s.id),"filetree_open":self.filetrees.active.values().any(|tree| tree.owner == filetree::owner(self, s.id))})
        }).collect();
        let tabs: Vec<_> = state.order.iter().map(|id| {
            let panes: Vec<_> = sessions.iter().filter(|s| s.tab == *id).collect();
            let chromium = self.chromiums.values().find(|b| b.workspace == workspace && b.tab == *id);
            let title = panes.first().map(|s|s.title()).or_else(||chromium.map(|b|b.title())).unwrap_or_else(||"Workspace".into());
            let keys: Vec<_> = panes.iter().map(|s|s.id).collect();
            json!({"id":id,"title":self.tab_titles.get(id).cloned().unwrap_or(title),"pinned":self.tab_titles.contains_key(id),"sessions":keys})
        }).collect();
        let chromiums:Vec<_>=self.chromiums.values().filter(|b|b.workspace==workspace).map(|b|json!({"id":b.id,"owner":b.owner,"tab":b.tab,"title":b.title(),"pinned_title":b.pinned_title,"automatic_title":b.automatic_title(),"state":b.state})).collect();
        json!({"type":"topology","navigator":self.settings.navigator,"terminal_font":self.fonts.manifest(),"host_os":std::env::consts::OS,"headless":true,"authoritative_layout":true,
            "workspace_revision":state.revision,"workspace_state":state,"epoch":self.epoch,"workspace":self.workspaces.id(workspace),
            "tabs":tabs,"panes":panes,"chromiums":chromiums,"edges":[],"graph":self.graphs.get(workspace).map(|g| if journal { g.snapshot() } else { g.snapshot_without_journal() })})
    }
    /// A request for a pane outside the caller's workspace. `pane_closed`
    /// means the pane no longer exists anywhere: a request sent before the
    /// caller saw it close, which clients need not report. Anything else is
    /// `forbidden`.
    fn workspace_target_error(&self, id: u64) -> Error {
        if self.sessions.contains_key(&id) || self.chromiums.contains_key(&id) {
            api::error("forbidden", "Session is not in this workspace")
        } else {
            api::error("pane_closed", "Pane is closed")
        }
    }

    fn trace_workspace_rejection(&self, workspace: &str, request: &Value) {
        if std::env::var_os("GRAFFITTY_TEST_WORKSPACE_REJECTION").is_some() {
            let mut sessions: Vec<_> = self.sessions.values()
                .filter(|session| session.workspace == workspace).map(|session| session.id).collect();
            sessions.sort_unstable();
            let owner = request["session"].as_u64().and_then(|id| self.sessions.get(&id))
                .map(|session| self.workspaces.id(&session.workspace));
            eprintln!("Workspace rejection: request={} method={} sequence={} target={} workspace={} sessions={sessions:?} target_owner={owner:?}",
                request["type"], request["method"], request["request"], request["session"], self.workspaces.id(workspace));
        }
    }

    fn handle(&mut self, c: &mut Client, value: Value, binary: Option<&[u8]>) -> Result<(), Error> {
        let kind = value["type"].as_str().unwrap_or("");
        if binary.is_none() && !matches!(kind, "input" | "scene_ack") {
            c.topology.requested();
            if kind != "chromium_ack" {
                self.catalog_due = None;
            }
        }
        if c.authenticated && matches!(kind, "session_switch" | "terminal_theme")
            && std::env::var_os("GRAFFITTY_TEST_WORKSPACE_ORDER").is_some()
        {
            static SEQUENCE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
            let n = SEQUENCE.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            eprintln!("Workspace order {n}: client={} workspace={} handling {kind} target={}",
                c.frontend_client, self.workspaces.id(&c.workspace), value.get("session").unwrap_or(&value["name"]));
        }
        if self.closing {
            return send(c, json!({"type":"error", "request":value["request"], "message":"Server is closing",
                "error":{"code":"server_closing", "message":"Server is closing"}}));
        }
        if !c.authenticated {
            if binary.is_some() {
                return Err("Authentication failed".into());
            }
            // This machine presents the local capability. Every other client
            // completes the OPAQUE login, whose key encrypts all later records.
            let local = kind == "auth_local" && (c.socket.is_local() || c.socket.is_loopback());
            let result = if local {
                if value["token"].as_str() != Some(self.local_token.as_str()) || value["version"] != VERSION {
                    return Err("Invalid local capability or protocol".into());
                }
                json!({"type":"authenticated","context":value})
            } else if c.socket.is_local() {
                return Err("Private connections use the local capability".into());
            } else {
                let result = c.auth.step(&mut self.auth, &value)?;
                if let Some(channel) = c.auth.take_channel() {
                    c.socket.secure(channel)?;
                }
                if let Some(key) = c.auth.take_datagram() { c.datagram_key = Some(key); }
                result
            };
            if result["type"] != "authenticated" {
                return send(c, result);
            }
            let value = &result["context"];
            // Remote authentication grants access to this server. Selecting a
            // session is a separate authenticated request, never a login input.
            let mut created_on_attach = None;
            let key = if local {
            let target = value["workspace"].as_str().unwrap_or("");
            let new = local && value["new_session"] == true;
            let found = if new || target.is_empty() { None } else {
                match self.workspaces.resolve(target) {
                    Ok(key) => Some(key),
                    Err(graffitty_workspace_core::session::SessionError::NotFound(_)) => None,
                    Err(error) => return Err(error.into()),
                }
            };
            // Prefer the session a frontend showed last, then the oldest.
            let fallback = if !new && found.is_none() && (target.is_empty() || value["workspace_fallback"] == true) {
                self.last_viewed.clone().filter(|key| self.workspaces.contains(key))
                    .or_else(|| self.workspaces.iter().min_by_key(|key| self.workspaces.info(key).id).cloned())
            } else { None };
            if let Some(key) = found.or(fallback) { key } else {
                // A local frontend resuming its last session on a server with
                // none starts a fresh one rather than reviving a stale name.
                let resume = local && value["workspace_fallback"] == true;
                if !new && !resume && (value["require_workspace"] == true || target.starts_with('$') || target.starts_with('=')) {
                    return Err(format!("Session not found: {target}").into());
                }
                let name = (!new && !resume && !target.is_empty()).then_some(target);
                let spawn = if local { value.get("spawn").cloned().unwrap_or(json!({})) } else { json!({}) };
                // A restore's first pane asks for its saved identity.
                let saved = if local { value.get("saved").cloned().unwrap_or(json!({})) } else { json!({}) };
                if self.storage.recovery.is_some() { self.save_owner_state()?; }
                let created = session_management::dispatch(self, &json!({"version":1,"method":"session.new","params":{"name":name,"spawn":spawn,"saved":saved}}))?;
                created_on_attach = Some(created.clone());
                self.workspaces.resolve(created["id"].as_str().unwrap())?
            }
            } else { String::new() };
            let workspace = key.as_str();
            c.workspace = key.clone();
            c.workspace_incarnation = self.workspace_incarnations.get(workspace).copied().unwrap_or(0);
            c.authenticated = true;
            c.socket.allow_authenticated_uploads();
            c.chromium_png = value["chromium_image_format"] == "png";
            c.video_quality = chromium_video::Quality::parse(&value["chromium_stream"]);
            c.video_rejected.clear();
            c.video_codecs = value.get("chromium_video").map(|caps|
                caps.as_array().map(|a| a.iter().filter_map(|v| v.as_str().and_then(graffitty_chromium_video::Codec::parse)).collect()).unwrap_or_default());
            if value["features"].as_array().is_some_and(|a| a.iter().any(|v| v == "scene-flow-v1")) { c.scenes.enable_flow(c.socket.is_local()); }
            c.session_switch = value["features"].as_array().is_some_and(|a| a.iter().any(|v| v == "session-switch-v1"));
            if c.session_switch && !workspace.is_empty() {
                self.viewer_workspaces.insert(c.frontend_client, key.clone());
            }
            c.bell_events = value["features"].as_array().is_some_and(|a| a.iter().any(|v| v == "bell"));
            c.clipboard_events = value["features"].as_array().is_some_and(|a| a.iter().any(|v| v == "clipboard"));
            for s in self
                .sessions
                .values()
                .filter(|s| s.workspace == c.workspace)
            {
                c.notifications.insert(s.id, s.notification_sequence);
                c.input_sequences.insert(s.id, s.input_sequence);
            }
            let fresh = created_on_attach.is_some() && value.get("saved").is_none();
            if let Some(created) = created_on_attach { self.commit_result(&created)?; } else { self.queue_owner_state()?; }
            let selected = if workspace.is_empty() { String::new() } else { self.workspaces.id(workspace) };
            let mut ready = json!({"type":"ready","version":VERSION,"epoch":self.epoch,"workspace":selected,"created":fresh,"hostname":identity::hostname(),"platform":std::env::consts::OS,"username":identity::username(),"resource_subscription":true,"system_usage_subscription":true});
            // Only encrypted logins offer datagrams: their key seals them.
            if let (Some(key), Some(port), true) = (c.datagram_key.take(), self.datagrams.port(),
                value["features"].as_array().is_some_and(|a| a.iter().any(|v| v == video_datagram::FEATURE)))
            {
                let ssrc = c.frontend_client as u32;
                c.datagram = Some(video_datagram::Peer::new(key, ssrc));
                ready["video_datagram"] = json!({"port": port, "ssrc": ssrc});
            }
            return send(c, ready);
        }
        // Authentication above grants a server capability. This path never
        // runs for pane-token JSON RPC and does not switch the viewer's session.
        if kind == "controller_rpc" {
            let result = if c.rpc_pending.len() >= 32 {
                Err(api::error("busy", "Too many pending terminal requests"))
            } else { controller::dispatch(self, &value["call"]) };
            let result = result.and_then(|reply| self.commit_api_reply(value["call"]["method"].as_str(), reply));
            return match result {
                Ok(api::Reply::Pending(receiver)) => { c.rpc_pending.push((value["request"].clone(), receiver)); Ok(()) },
                Ok(api::Reply::Ready(reply)) => send(c, api::rpc_response(value["request"].clone(), reply)),
                Err(error) => send(c, api::rpc_response(value["request"].clone(), json!({"error":error_details(&error)}))),
            };
        }
        if kind == "storage_retry" {
            if self.storage.checkpoint.is_some() { self.checkpoint_lifecycle.retry_requested = true; }
            let result = (|| -> Result<(), Error> {
                if self.workspace_state.fault.is_some() { self.workspace_state.retry()?; }
                self.save_owner_state()?;
                Ok(())
            })();
            return send(c, match result {
                Ok(()) => json!({"type":"ack","request":value["request"]}),
                Err(e) => json!({"type":"error","request":value["request"],"message":e.to_string()}),
            });
        }
        // Checkpoint history belongs to the server, not to a selected session.
        if checkpoint_commands::KINDS.contains(&kind) {
            let request = value["request"].clone();
            let started = if c.rpc_pending.len() >= 32 {
                Err(api::error("busy", "Too many pending requests"))
            } else {
                checkpoint_commands::start(self, kind, &value, c.socket.is_local())
            };
            return match started {
                Ok(receiver) => { c.rpc_pending.push((request, receiver)); Ok(()) }
                Err(error) => send(c, api::rpc_response(request, json!({"error":error_details(&error)}))),
            };
        }
        let server_command = matches!(kind, "session_checkpoint" | "session_switch" | "session_new" | "session_rename" | "session_origin" | "session_kill"
            | "resource_subscription" | "system_usage_subscription" | "scene_ack" | "font_path" | "font_asset" | "font_config"
            | "auth_settings" | "auth_reload" | "remote_access"
            | "terminal_gpu_offer" | "terminal_gpu_confirm" | "terminal_gpu_reject" | "close_server");
        if !server_command && (c.workspace_closed || self.workspace_incarnations.get(&c.workspace) != Some(&c.workspace_incarnation)) {
            let operation = kind.chars().take(48).filter(|ch| ch.is_ascii_lowercase() || *ch == '_').collect::<String>();
            eprintln!("[session] No session is selected: client={} operation={operation} closed={} incarnation={}",
                c.frontend_client, c.workspace_closed, c.workspace_incarnation);
            return send(c, json!({"type":"error", "request":value["request"], "message":"No session is selected",
                "error":{"code":"no_session","message":"No session is selected"}}));
        }
        if kind == "rpc" {
            let result = (|| -> Result<api::Reply, Error> {
                let id = value["session"].as_u64().ok_or("Expected session")?;
                if !self.sessions.get(&id).is_some_and(|s| s.workspace == c.workspace)
                    && !self.chromiums.get(&id).is_some_and(|b| b.owner == id && b.workspace == c.workspace) {
                    self.trace_workspace_rejection(&c.workspace, &value);
                    return Err(self.workspace_target_error(id));
                }
                if c.rpc_pending.len() >= 32 { return Err(api::error("busy", "Too many pending terminal requests")); }
                let method = value["method"].as_str().ok_or("Expected method")?;
                if method.starts_with("dictation.") {
                    self.dictation.request(&self.settings.dictation, id, method, &value["params"], binary)
                } else {
                    self.request(id, method, &value["params"])
                }
            })();
            let result = result.and_then(|reply| self.commit_api_reply(value["method"].as_str(), reply));
            return match result {
                Ok(api::Reply::Pending(receiver)) => { c.rpc_pending.push((value["request"].clone(), receiver)); Ok(()) },
                Ok(api::Reply::Ready(reply)) => send(c, api::rpc_response(value["request"].clone(), reply)),
                Err(error) => send(c, api::rpc_response(value["request"].clone(), json!({"error":error_details(&error)}))),
            };
        }
        if kind == "resource_subscription" {
            let enabled = value["enabled"].as_bool().ok_or("Expected resource subscription boolean")?;
            if enabled && !c.resources_enabled {
                // Unwatched readings are old. Measure again before sending the first.
                let measure = if self.resources.set_watched(true) { Duration::from_millis(100) } else { Duration::ZERO };
                c.resources_at = Instant::now() - Duration::from_secs(1) + measure;
            }
            c.resources_enabled = enabled;
            return Ok(());
        }
        if kind == "system_usage_subscription" {
            let enabled = value["enabled"].as_bool().ok_or("Expected system usage subscription boolean")?;
            c.system_usage_sent = enabled.then(|| c.system_usage_sent.unwrap_or(0));
            return Ok(());
        }
        if kind == "scene_ack" {
            if let Some(sequence) = value["sequence"].as_u64() { c.scenes.acknowledge(sequence); }
            return Ok(());
        }
        if kind == "font_path" {
            let path = if c.socket.is_local() { self.fonts.local_path(value["sha256"].as_str().unwrap_or("")) } else { None };
            return send(c, json!({"type":"ack","request":value["request"],"font_path":path}));
        }
        if kind == "font_asset" {
            if c.font_pending.is_some() {
                return send(c, json!({"type":"error","request":value["request"],"message":"Font request already pending"}));
            }
            c.font_pending = Some(value);
            return Ok(());
        }
        if matches!(kind, "terminal_asset_request" | "terminal_resync") {
            let id = value["session"].as_u64().ok_or("Missing terminal session")?;
            let session = self.sessions.get_mut(&id).filter(|s| s.workspace == c.workspace && c.subscribed.contains(&id)).ok_or("Terminal is not subscribed")?;
            if kind == "terminal_resync" { c.scenes.forget(id); }
            else {
                let key = terminal_scene::requested_key(&value)?;
                let _ = session.scene_graphics()?;
                if let Some(asset) = session.scene_assets.assets.get(&key) { c.scenes.request(id, asset.clone())?; }
            }
            if value.get("request").is_some() { return send(c, json!({"type":"ack","request":value["request"]})); }
            return Ok(());
        }
        #[cfg(target_os = "macos")]
        if matches!(kind, "terminal_gpu_offer" | "terminal_gpu_confirm" | "terminal_gpu_reject") {
            return terminal_scene::gpu_command(c, &value);
        }
        #[cfg(any(target_os = "macos", windows))]
        if matches!(kind, "chromium_gpu_offer" | "chromium_gpu_confirm" | "chromium_gpu_reject") {
            return chromium_gpu::Channels::handle(self, c, &value);
        }
        if kind == "main_view" {
            let view = if value["tab"].is_null() {
                None
            } else {
                let tab = value["tab"].as_u64().ok_or("Expected tab")?;
                let pane = value["pane"].as_str().ok_or("Expected pane")?;
                let state = self.workspace_state.snapshot(&c.workspace);
                state.layout.tabs.get(&tab).map(|layout| {
                    let focused = if layout.window(pane).is_some() { pane } else { "" };
                    (c.workspace.clone(), tab, focused.to_owned())
                })
            };
            let shown = view.is_some();
            if value["active"] != true {
                eprintln!("[main-view] client {} ({}) shows {:?}", c.frontend_client, if c.socket.is_local() { "local" } else { "network" }, view);
            }
            self.size_claims.present(c.frontend_client, view);
            if shown && value["active"] == true { self.size_claims.activity(c.frontend_client, Instant::now()); }
            return send(c, json!({"type":"ack","request":value["request"]}));
        }
        if kind == "graph_reconnect" {
            let result = graph_reconnect::reconnect(self, &c.workspace, &value);
            return send(c, match result {
                Ok(()) => json!({"type":"ack","request":value["request"]}),
                Err(e) => json!({"type":"error","request":value["request"],"message":e.to_string()}),
            });
        }
        if matches!(kind, "workspace_get" | "workspace_edit") {
            let mut resized = None;
            let result = (|| -> Result<Value, Error> {
                workspace::reconcile(self, &c.workspace, kind == "workspace_get")?;
                let state = if kind == "workspace_edit" {
                    let revision = value["expected_revision"].as_u64().ok_or("Expected workspace revision")?;
                    let mut edit = serde_json::from_value::<graffitty_workspace_core::state::Edit>(value["edit"].clone())?;
                    // A frontend fitting the main view to its window claims the
                    // tab's area. The latest claim wins unless the owner is still active (see size_claims).
                    // A queued fit can arrive after this window left the tab or opened Overview.
                    let mut claimed = None;
                    if let graffitty_workspace_core::state::Edit::Tab { tab, settings, .. } = &mut edit {
                        if value["claim"] == true {
                            let allowed = self.size_claims.can_fit(&c.workspace, *tab, c.frontend_client, Instant::now());
                            eprintln!("[main-view] client {} ({}) claims {}/{} area {}: {}", c.frontend_client,
                                if c.socket.is_local() { "local" } else { "network" }, c.workspace, tab,
                                value["edit"]["settings"]["area"], if allowed { "accepted" } else { "refused (not shown in Main, or the owner is active)" });
                            if allowed { claimed = Some(*tab); } else { *settings = None; }
                        } else if !self.size_claims.can_refit(&c.workspace, *tab, c.frontend_client) {
                            // Keep pane moves and split weights, but discard a stale window size.
                            *settings = None;
                        }
                    }
                    // Scans wires only for routes pruned after this edit's revision.
                    let graph = self.graphs.get(&c.workspace);
                    let state = self.workspace_state.edit_live(&c.workspace, revision, edit, |key| has_wire(graph, key))?;
                    if let Some(tab) = claimed { self.size_claims.claim(&c.workspace, tab, c.frontend_client); }
                    let before = layout_applied::generations(&self.sessions, &c.workspace);
                    workspace::sync_terminal_geometry(self, &c.workspace)?;
                    resized = Some((state.revision, layout_applied::resized(&self.sessions, &before)));
                    state
                } else { self.workspace_state.snapshot(&c.workspace) };
                if kind == "workspace_edit" { self.save_owner_state()?; }
                Ok(json!({"type":"ack","request":value["request"],"workspace":self.workspaces.id(&c.workspace),"workspace_state":state}))
            })();
            let resized = resized.filter(|_| result.is_ok());
            send(c, match result {
                Ok(reply) => reply,
                Err(error) => json!({"type":"error","request":value["request"],"message":error.to_string(),
                    "workspace":self.workspaces.id(&c.workspace),"workspace_state":self.workspace_state.snapshot(&c.workspace)}),
            })?;
            // After the reply and the resized scenes, the edit is on this client.
            if let (Some((revision, terminals)), Some(edit)) = (resized, value["request"].as_u64()) {
                let applied = graffitty_protocol::layout::LayoutApplied { edit, revision };
                layout_applied::track(c, &self.sessions, applied, terminals)?;
            }
            return Ok(());
        }
        if kind == "auth_settings" || kind == "auth_reload" {
            let result = if !c.socket.is_local() {
                Err("Host authentication is controlled locally".into())
            } else if kind == "auth_reload" {
                host_auth::reload(self, value["rotate"] == true, value.get("remote"), value.get("auth"))
            } else {
                host_auth::settings(self)
            };
            return send(c, match result {
                Ok(result) => json!({"type":"ack","request":value["request"],"result":result}),
                Err(error) => json!({"type":"error","request":value["request"],"message":error.to_string()}),
            });
        }
        if kind == "remote_access" {
            let request=value["request"].clone();
            let result=(|| -> Result<Value,Error> {
                if !c.socket.is_local() { return Err("Remote access is controlled locally".into()); }
                host_auth::remote_access(self, value["enabled"] == true, value["address"].as_str())
            })();
            return send(c,match result {
                Ok(result)=>json!({"type":"ack","request":request,"result":result}),
                Err(error)=>json!({"type":"error","request":request,"message":error.to_string()}),
            });
        }
        if matches!(kind, "frontend_register" | "frontend_unregister" | "frontend_reply") {
            let result = (|| -> Result<Value, Error> {
                if !c.socket.is_local() { return Err("Presentation ownership requires a private local connection".into()); }
                if kind == "frontend_register" {
                    let generation=value["generation"].as_u64().ok_or("Missing frontend generation")?;
                    let owner = self.frontend.register(&c.workspace,c.frontend_client,generation);
                    self.last_viewed = Some(c.workspace.clone());
                    self.queue_owner_state()?;
                    return Ok(json!({"owner":owner}));
                }
                if kind == "frontend_unregister" {
                    self.frontend.disconnect(c.frontend_client);
                    return Ok(json!({}));
                }
                let ticket=value["ticket"].as_u64().ok_or("Missing frontend request ticket")?;
                self.frontend.complete(&c.workspace,c.frontend_client,ticket,&value["response"])?;
                Ok(json!({}))
            })();
            return send(c,match result {
                Ok(result)=>json!({"type":"ack","request":value["request"],"result":result}),
                Err(error)=>json!({"type":"error","request":value["request"],"message":error.to_string()}),
            });
        }
        if kind == "subscribe" {
            let ids = value["sessions"]
                .as_array()
                .ok_or("Expected session list")?;
            if ids.len() > graffitty_protocol::MAX_SESSION_SUBSCRIPTIONS {
                return Err("Too many subscriptions".into());
            }
            c.subscribed = ids
                .iter()
                .filter_map(Value::as_u64)
                .filter(|id| {
                    self.sessions
                        .get(id)
                        .is_some_and(|s| s.workspace == c.workspace)
                        || self
                            .chromiums
                            .get(id)
                            .is_some_and(|b| b.workspace == c.workspace)
                })
                .collect();
            c.chromium_viewports.retain(|id,_| c.subscribed.contains(id));
            c.chromium_regions.retain(|id,_| c.subscribed.contains(id));
            c.chromium_paused.retain(|id| c.subscribed.contains(id));
            c.video_isolated.retain(|id| c.subscribed.contains(id));
            for session in self.sessions.values_mut() {
                session.clipboard.subscribe(c.frontend_client, c.clipboard_events && session.workspace == c.workspace && c.subscribed.contains(&session.id));
            }
            c.chromium_flow.retain(|id, _| self.chromiums.contains_key(id));
            for (id, flow) in &mut c.chromium_flow {
                if !c.subscribed.contains(id) { flow.restart(); }
            }
            c.revisions.clear();
            c.scenes.subscribe(&c.subscribed);
            c.video_cursors.clear();
            return Ok(());
        }
        if kind == "chromium_stream" {
            let views = chromium_video::parse_viewports(&value["viewports"], |id| {
                c.subscribed.contains(&id)
                    && self.chromiums.get(&id).is_some_and(|b| b.workspace == c.workspace)
            })?;
            let regions = chromium_region::parse(&value["regions"], |id| views.displayed.contains_key(&id))?;
            let changed = chromium_video::changed_viewports(c.video_quality, &c.chromium_viewports, &views.displayed);
            // A camera move can leave most panes in their current rendition.
            // Preserve their reference cursors rather than forcing keyframes.
            c.video_cursors.retain(|id, _| !changed.contains(id));
            // Frames in flight when a pane pauses are never acknowledged by a
            // decoder that stopped presenting; resume with a fresh window.
            for id in views.paused.symmetric_difference(&c.chromium_paused) {
                c.video_cursors.remove(id);
                if let Some(flow) = c.chromium_flow.get_mut(id) { flow.restart(); }
            }
            c.chromium_viewports = views.displayed;
            c.chromium_regions = regions;
            c.chromium_paused = views.paused;
            return Ok(());
        }
        if kind == "chromium_ack" {
            if let (Some(id), Some(frame)) = (value["session"].as_u64(), value["frame"].as_u64()) {
                // Optional: a client acknowledging on receipt held the frame for no time.
                let held = Duration::from_millis(value["held_ms"].as_u64().unwrap_or(0));
                if let Some(flow) = c.chromium_flow.get_mut(&id) { flow.acknowledge_held(frame, held); }
                if let Some(peer) = &mut c.datagram { peer.sender.acknowledge(id, frame); }
            }
            return Ok(());
        }
        if kind == "chromium_video_reset" {
            if let Some(id) = value["session"].as_u64() {
                c.video_cursors.remove(&id);
                // The client asked for a keyframe: nothing it has not yet
                // acknowledged is of use to it. Holding the window for those
                // frames would only delay the keyframe.
                if let Some(flow) = c.chromium_flow.get_mut(&id) { flow.restart(); }
            }
            return Ok(());
        }
        if kind == "chromium_video_reject" {
            if let (Some(id), Some(codec)) = (value["session"].as_u64(), value["codec"].as_str().and_then(graffitty_chromium_video::Codec::parse)) {
                if c.subscribed.contains(&id) {
                    let rejected = c.video_rejected.entry(id).or_default();
                    if !rejected.contains(&codec) { rejected.push(codec); }
                    c.video_cursors.remove(&id);
                }
            }
            return Ok(());
        }
        let request = value["request"].clone();
        let result = (|| -> Result<Value, Error> {
            let id = value["session"].as_u64().unwrap_or(u64::MAX);
            if kind == "font_config" {
                if !c.socket.is_local() { return Err("Font settings are controlled locally".into()); }
                let config: fonts::Config = serde_json::from_value(value["config"].clone())?;
                if config.paths.iter().any(|path| !path.is_empty() && !std::path::Path::new(path).is_absolute()) {
                    return Err("Live font file paths must be absolute".into());
                }
                let fonts = fonts::Fonts::load(&config, std::path::Path::new("."))?;
                let metrics = fonts.metrics(config.size);
                for session in self.sessions.values().filter(|s| !s.exited) {
                    if session.logical_extent.0 < f64::from(metrics.width)*f64::from(session::MIN_COLUMNS) || session.logical_extent.1 < f64::from(metrics.height) {
                        return Err(format!("Font does not fit pane {}: at least {} columns and one row are required", session.id, session::MIN_COLUMNS).into());
                    }
                }
                let previous: Vec<_> = self.sessions.values().filter(|s| !s.exited).map(|s| (s.id,s.font_size)).collect();
                for &(id, _) in &previous {
                    if let Err(error) = self.sessions.get_mut(&id).unwrap().configure_font(config.size, metrics) {
                        for &(id, size) in &previous {
                            self.sessions.get_mut(&id).unwrap().configure_font(size, self.fonts.metrics(size))?;
                        }
                        return Err(error);
                    }
                }
                self.fonts = fonts;
                self.settings.terminal.font = config;
                self.remember_font_size(None);
                return Ok(json!({"config":self.settings.terminal.font}));
            }
            if kind == "session_checkpoint" {
                let capture = session_management::dispatch(self, &json!({"version":1,"method":"session.checkpoint","params":{}}))?;
                return Ok(json!({"result":capture}));
            }
            if kind == "session_switch" {
                let name = value["name"].as_str().ok_or("Expected session name")?;
                return session_switch::apply(self, c, name);
            }
            if kind == "session_origin" {
                let origin = serde_json::from_value(value["origin"].clone())?;
                let key = self.workspaces.resolve(value["name"].as_str().ok_or("Expected a session $id")?)?;
                self.workspaces.set_origin(&key, origin)?;
                return Ok(json!({}));
            }
            if kind == "session_rename" {
                return session_management::dispatch(self, &json!({"version":1,"method":"session.rename",
                    "params":{"name":value["name"],"new_name":value["new_name"]}}));
            }
            if kind == "session_kill" {
                // The authenticated client targets one stable session on this
                // server without switching its current workspace or stopping it.
                return session_management::dispatch(self, &json!({"version":1,"method":"session.kill",
                    "params":{"name":value["name"]}}));
            }
            if kind == "session_new" {
                if value.get("if_empty").is_some_and(|v| !v.is_boolean()) {
                    return Err("if_empty must be boolean".into());
                }
                // Empty-inventory attachments race across clients. Check and
                // create on the owner thread so they share the first session.
                if value["if_empty"] == true {
                    let existing = self.workspaces.iter()
                        .min_by_key(|key| self.workspaces.info(key).id).cloned();
                    if let Some(key) = existing {
                        let session = session_management::description(self, &key);
                        session_switch::apply(self, c, session["id"].as_str().unwrap())?;
                        return Ok(session);
                    }
                }
                // Authenticated local and remote clients create a named session
                // through the same validation as `gft session new`.
                let mut params = json!({"name":value["name"]});
                for field in ["spawn", "saved"] {
                    if let Some(option) = value.get(field) {
                        params[field] = option.clone();
                    }
                }
                let created = session_management::dispatch(self, &json!({
                    "version":1, "method":"session.new", "params":params
                }))?;
                session_switch::show(self, c, created["id"].as_str().unwrap(), value.get("saved").is_none())?;
                return Ok(created);
            }
            if kind == "sync" {
                // Queue the authoritative workspace membership before this
                // request's ack, so a resumed frontend can drain stale backlog.
                self.refresh_catalog(Instant::now())?;
                self.send_catalog(c)?;
                let topology = self.client_topology(&c.workspace, c.frontend_client);
                send(c, topology)?;
                return Ok(json!({}));
            }
            if kind == "restore_graph" {
                return session_checkpoints::restore_graph(self, &c.workspace, &value);
            }
            // Empty workspaces remain attachable and can create their first tab.
            if kind == "create" && value["kind"] != "pane" {
                let options = value.get("spawn").cloned().map(serde_json::from_value::<spawn::SpawnOptions>).transpose()?;
                let source = if id == u64::MAX { None } else {
                    let session = self.sessions.get(&id).ok_or("Unknown source session")?;
                    if session.workspace != c.workspace { return Err("Source session is not in this workspace".into()); }
                    Some(id)
                };
                let saved = SavedIdentity::parse(&value)?;
                let created = self.create_with_environment(&c.workspace, None, source, options, &[], saved, None)?;
                return Ok(json!({"created":created,"tab":self.sessions[&created].tab}));
            }
            if kind == "regroup" {
                let surface = value["pane"].as_str().map(str::to_owned).unwrap_or_else(||pane_address(id));
                if !value["tab"].is_null() && !value["tab"].is_u64() { return Err("Expected destination tab ID or null".into()); }
                if value.get("browser_only").is_some_and(|v| !v.is_boolean()) { return Err("browser_only must be boolean".into()); }
                if value.get("new_tab").is_some_and(|saved| !saved.is_u64() || !value["tab"].is_null()) { return Err("new_tab names the saved ID of a tab this move creates".into()); }
                let slot = value.get("subtab").map(|n| n.as_u64().filter(|n| (1..=64).contains(n))
                    .map(|n| n as usize - 1).ok_or("Expected subtab number 1–64")).transpose()?;
                if slot.is_some() && (value.get("new_tab").is_some() || value["browser_only"] == true || value["restore"] == true) {
                    return Err("Subtab destinations cannot restore or detach panes".into());
                }
                let placement = value.get("placement").map(|p| serde_json::from_value(p.clone())).transpose()?;
                if placement.is_some() && slot.is_some()
                    && let Some(expected) = value.get("expected_revision")
                    && expected.as_u64() != Some(self.workspace_state.snapshot(&c.workspace).revision)
                {
                    return Err("Drop destination changed".into());
                }
                if placement.is_some() && slot.is_none() {
                    let tab = value["tab"].as_u64().ok_or("Placement requires a destination tab")?;
                    let state = self.workspace_state.snapshot(&c.workspace);
                    if !state.tabs.contains_key(&tab) || value["expected_revision"].as_u64() != Some(state.revision) {
                        return Err("Drop destination changed".into());
                    }
                }
                return regroup::apply(self,&c.workspace,&surface,value["tab"].as_u64(),value["restore"]==true,value["browser_only"]==true,value["new_tab"].as_u64(),slot,placement.as_ref(),value.get("expected_move"));
            }
            if kind == "session_transfer" {
                // Like session_new/session_switch, authenticated remote clients
                // may transfer on this server. apply validates source ownership
                // and destination identity before moving any live processes.
                return session_transfer::apply(self, &c.workspace, &value);
            }
            if kind == "close_server" {
                // Even authenticated loopback WebSockets are remote clients.
                // Only the private local IPC transport may stop this server.
                if !c.socket.is_local() {
                    return Err(api::error("forbidden", "Server shutdown requires local IPC"));
                }
                session_management::close_all(self)?;
                self.closing = true;
                return Ok(json!({"server_closed":true}));
            }
            if kind == "close_status" {
                let tabs: Vec<u64> = serde_json::from_value(value["tabs"].clone())?;
                if tabs.len() > graffitty_workspace_core::session::MAX_TABS_PER_SESSION { return Err("Too many tabs in close request".into()); }
                for tab in &tabs {
                    if !self.sessions.values().any(|s|s.workspace==c.workspace && s.tab==*tab)
                        && !self.chromiums.values().any(|b|b.workspace==c.workspace && b.tab==*tab) {
                        return Err("Tab is not in this workspace".into());
                    }
                }
                // A single pane's close checks that terminal, the terminals
                // that close with it and the chromiums they own.
                let panes: Vec<u64> = serde_json::from_value(value.get("panes").cloned().unwrap_or(json!([])))?;
                if panes.len() > graffitty_workspace_core::session::MAX_TERMINALS_PER_SERVER { return Err("Too many panes in close request".into()); }
                for pane in &panes {
                    if !self.sessions.get(pane).is_some_and(|s|s.workspace==c.workspace) {
                        return Err("Pane is not in this workspace".into());
                    }
                }
                let named:Vec<_>=self.sessions.values().filter(|s|s.workspace==c.workspace&&(tabs.contains(&s.tab)||panes.contains(&s.id))).map(|s|s.id).collect();
                let closing=self.closing_with(named.iter().copied());
                // Terminals the request does not name never close unasked.
                let takes_others=closing.len()>named.len();
                let sessions:Vec<_>=self.sessions.values().filter(|s|closing.contains(&s.id)).collect();
                let programs:Vec<_>=sessions.iter().filter(|s|close_policy::has_running_program(s.pid(),s.exited)).map(|s|s.id).collect();
                let chromiums:Vec<_>=self.chromiums.values().filter(|b|b.workspace==c.workspace&&(tabs.contains(&b.tab)||sessions.iter().any(|s|s.id==b.owner))).map(|b|b.id).collect();
                return Ok(json!({"confirmation_required":takes_others||!programs.is_empty()||!chromiums.is_empty(),"programs":programs,"chromiums":chromiums}));
            }
            if matches!(kind, "close_group_if_idle" | "close_group") {
                let tab=value["tab"].as_u64().ok_or("Expected tab")?;
                if !self.sessions.values().any(|s|s.workspace==c.workspace && s.tab==tab)
                    && !self.chromiums.values().any(|b|b.workspace==c.workspace && b.tab==tab) {
                    return Err("Tab is not in this workspace".into());
                }
                let chromiums:Vec<_>=self.chromiums.values().filter(|b|b.workspace==c.workspace && b.tab==tab).map(|b|b.id).collect();
                let panes:Vec<_>=self.sessions.values().filter(|s|s.workspace==c.workspace && s.tab==tab).map(|s|s.id).collect();
                if kind == "close_group_if_idle" {
                    let ends_session = !self.sessions.values().any(|s| s.workspace == c.workspace && s.tab != tab)
                        && !self.chromiums.values().any(|b| b.workspace == c.workspace && b.tab != tab && !panes.contains(&b.owner));
                    let closes_chromium = !chromiums.is_empty() || self.chromiums.values().any(|b| panes.contains(&b.owner));
                    let takes_others = self.closing_with(panes.iter().copied()).len() > panes.len();
                    if ends_session || closes_chromium || takes_others || panes.iter().any(|id| {
                        let session = &self.sessions[id];
                        close_policy::has_running_program(session.pid(), session.exited)
                    }) {
                        return Ok(json!({"confirmation_required":true}));
                    }
                }
                for chromium in chromiums {self.retire_chromium(chromium);}
                for pane in panes {self.close(pane);}
                self.tab_titles.remove(&tab);
                return Ok(if kind == "close_group_if_idle" { json!({"confirmation_required":false}) } else { json!({}) });
            }
            if kind == "create" {
                let created = workspace::create_pane(self, &c.workspace, id, &value)?;
                return Ok(json!({"created":created}));
            }
            let Some(session) = self.sessions.get_mut(&id).filter(|s| s.workspace == c.workspace) else {
                self.trace_workspace_rejection(&c.workspace, &value);
                // Only an accepted subscription proves this client previously
                // viewed the pane here. Never forward late input to its new owner.
                if matches!(kind, "input" | "paste" | "terminal_theme")
                    && c.subscribed.contains(&id) && self.sessions.contains_key(&id)
                {
                    return Err(api::error("pane_moved", "Session is not in this workspace"));
                }
                return Err(self.workspace_target_error(id));
            };
            // A focus report is the window's, not the user typing.
            let focus = kind == "input" && binary.is_some_and(|bytes| matches!(bytes, b"\x1b[I" | b"\x1b[O"));
            if !focus && matches!(kind, "input" | "text" | "paste" | "clipboard_reply") {
                session.typed_by = Some(c.frontend_client);
                self.frontend.note_input(&c.workspace, c.frontend_client);
            }
            match kind {
                "terminal_theme" => {
                    if !c.subscribed.contains(&id) { return Err("Terminal is not subscribed".into()); }
                    let theme = serde_json::from_value::<graffitty_protocol::terminal_theme::Theme>(value["theme"].clone())?;
                    session.set_terminal_theme(theme)?;
                }
                "local_attachment" => {
                    if !c.socket.is_local() || session.exited { return Err("A live local terminal is required".into()); }
                    let name = value["name"].as_str().ok_or("Expected attachment name")?;
                    let path = file_transfer::local_destination(&self.owner_runtime.join("files"), id, name)?;
                    return Ok(json!({"path":path,"text":file_transfer::quoted_path(&path.to_string_lossy())}));
                }
                "clipboard_reply" => {
                    use base64::Engine as _;
                    if !c.clipboard_events || !c.subscribed.contains(&id) { return Err("Clipboard frontend is not subscribed".into()); }
                    let encoded = value["data"].as_str().filter(|s| s.len() <= 65536).ok_or("Invalid clipboard reply data")?;
                    let bytes = base64::engine::general_purpose::STANDARD.decode(encoded)?;
                    session.clipboard.reply(c.frontend_client,
                        value["generation"].as_u64().ok_or("Missing clipboard generation")?,
                        value["ticket"].as_u64().ok_or("Missing clipboard ticket")?,
                        value["offset"].as_u64().ok_or("Missing clipboard offset")? as usize,
                        bytes.len(), value["done"].as_bool().ok_or("Missing clipboard completion")?)?;
                    if !bytes.is_empty() { session.input(bytes)?; }
                }
                "input" => session.input(binary.ok_or("Use binary input packets")?.to_vec())?,
                "text" => session.input(
                    value["text"]
                        .as_str()
                        .ok_or("Expected text")?
                        .as_bytes()
                        .to_vec(),
                )?,
                "paste" => session.paste(value["text"].as_str().ok_or("Expected text")?)?,
                "resize_pixels" => {
                    let width = value["width"].as_f64().filter(|v| v.is_finite() && *v > 0. && *v <= 100000.).ok_or("Invalid logical width")?;
                    let height = value["height"].as_f64().filter(|v| v.is_finite() && *v > 0. && *v <= 100000.).ok_or("Invalid logical height")?;
                    if self.size_claims.can_resize_pane(&c.workspace, session.tab, c.frontend_client) {
                        session.resize_pixels(width, height)?;
                    }
                }
                "resize" => {
                    let cols = value["columns"]
                        .as_u64()
                        .filter(|v| *v <= 500)
                        .ok_or("Invalid columns")?;
                    let rows = value["rows"]
                        .as_u64()
                        .filter(|v| *v <= 300)
                        .ok_or("Invalid rows")?;
                    session.resize(cols as u16, rows as u16)?;
                }
                "font_size" => {
                    let size = value["size"].as_u64()
                        .filter(|size| (1..=72).contains(size))
                        .ok_or("Font size must be between 1 and 72")? as u16;
                    session.configure_font(size, self.fonts.metrics(size))?;
                    if value["remember"].as_bool() != Some(false) { self.remember_font_size(Some(size)); }
                }
                "history" => {
                    let text = session.history()?;
                    send(c, json!({"type":"history","session":id,"text":text}))?;
                }
                "close_if_idle" => {
                    let busy = close_policy::has_running_program(session.pid(), session.exited);
                    let attached = self.chromiums.values().any(|browser| browser.owner == id);
                    let ends_workspace = !self.sessions.values().any(|pane| pane.workspace == c.workspace && pane.id != id)
                        && !self.chromiums.values().any(|browser| browser.workspace == c.workspace && browser.owner != id);
                    let confirm = busy || attached || ends_workspace;
                    if !confirm { self.close(id); }
                    return Ok(json!({"confirmation_required":confirm}));
                }
                "close" => {
                    self.close(id);
                }
                other => return Err(format!("Unknown action: {other}").into()),
            }
            if matches!(kind, "input" | "text" | "paste") {
                let session = self.sessions.get_mut(&id).ok_or("Session closed")?;
                let now = Instant::now();
                c.last_input.insert(id, now);
                session.typing_guard.human(now);
                session.clipboard.interact(c.frontend_client);
            }
            Ok(json!({}))
        })();
        let result = result.and_then(|reply| {
            self.retire_empty_workspaces()?;
            match kind {
                "text" | "input" | "paste" | "history" | "sync" | "terminal_theme" | "session_checkpoint" => {}
                "session_switch" => self.queue_owner_state()?,
                _ if binary.is_none() => self.commit_result(&reply)?,
                _ => {}
            }
            Ok(reply)
        });
        // Raw input has no acknowledgment; report only delivery failures.
        if binary.is_some() && result.is_ok() {
            return Ok(());
        }
        match result {
            Ok(mut reply) => {
                reply["type"] = json!("ack");
                reply["request"] = request;
                send(c, reply)
            }
            Err(error) => send(
                c,
                json!({"type":"error","request":request,"message":error.to_string(),"error":error_details(&error)}),
            ),
        }
    }
    fn disconnect_client(&mut self, c: &mut Client, error: Option<Error>) {
        let reason = error.map(|error| {
            if c.socket.is_local() {
                eprintln!("[local] Client disconnected: {error}");
            } else {
                eprintln!("[network] Client {} disconnected: {error}", c.frontend_client);
            }
            connection::failure_close(c.authenticated, &error.to_string())
        });
        self.viewer_workspaces.remove(&c.frontend_client);
        self.frontend.disconnect(c.frontend_client);
        for session in self.sessions.values_mut() {
            session.clipboard.subscribe(c.frontend_client, false);
        }
        self.size_claims.release(c.frontend_client);
        let _ = c.socket.close(reason);
    }

    fn broadcast(&mut self, c: &mut Client, pass: Instant, pace: &mut TopologyPace) -> Result<(), Error> {
        if !c.authenticated {
            return Ok(());
        }
        self.storage.layout = self.workspace_state.fault;
        if c.storage_status != self.storage {
            send(c, json!({"type":"storage_status","status":self.storage}))?;
            c.storage_status = self.storage;
        }
        if self.catalog_due.is_none_or(|(due, seen)| pass >= due || seen != self.catalog_counts()) {
            self.refresh_catalog(pass)?;
        }
        if c.catalog_revision != self.catalog_revision {
            pace.activity();
            self.send_catalog(c)?;
        }
        let current_workspace = !c.workspace_closed && self.workspace_incarnations.get(&c.workspace) == Some(&c.workspace_incarnation);
        for session in self.sessions.values_mut() {
            if !current_workspace || !c.clipboard_events || session.workspace != c.workspace || !c.subscribed.contains(&session.id) {
                session.clipboard.subscribe(c.frontend_client, false);
            }
        }
        let mut replies = Vec::new();
        c.rpc_pending.retain(|(request, receiver)| {
            if let Some(reply) = api::completed(receiver) {
                replies.push(api::rpc_response(request.clone(), reply));
                false
            } else { true }
        });
        for reply in replies { send(c, reply)?; }
        if c.workspace_closed || c.workspace.is_empty() { return Ok(()); }
        if self.workspace_incarnations.get(&c.workspace) != Some(&c.workspace_incarnation) {
            pace.activity();
            let closed = format!("${}", c.workspace_incarnation);
            c.workspace_closed = c.socket.is_local();
            self.viewer_workspaces.remove(&c.frontend_client);
            self.frontend.disconnect(c.frontend_client);
            self.size_claims.release(c.frontend_client);
            c.workspace.clear();
            c.subscribed.clear();
            c.scenes.subscribe(&[]);
            return send(c, json!({"type":"session_closed", "workspace":closed}));
        }
        for event in self.frontend.events(&c.workspace, c.frontend_client) {
            send(c, event)?;
        }
        // The full topology goes out only when its structure changes. Title,
        // foreground-app and similar churn is coalesced into small deltas, so
        // an animated agent title no longer re-sends every pane to every client.
        // Each pass compares the topology without the graph's delivery journal
        // (up to 1000 rows), by the journal's stamp instead.
        let (began, panes) = (Instant::now(), [self.sessions.len(), self.chromiums.len()]);
        let mut topology_changed = false;
        if pace.compare && c.topology.due(panes, began) {
            let mut topology = self.client_topology_with(&c.workspace, c.frontend_client, false);
            let shown_graph = self.graphs.get(&c.workspace);
            let stamp = shown_graph.map(graph::Graph::journal_stamp);
            let now = Instant::now();
            topology_changed = c.topology.changed(&mut topology, stamp, || shown_graph.map_or(Value::Null, |g| g.journal_snapshot()));
            if topology_changed {
                pace.activity();
                c.pane_updates.reset(&topology, now);
                send(c, topology)?;
            } else if let Some(update) = c.pane_updates.delta(&topology, &c.subscribed, now) {
                send(c, update)?;
            }
            c.topology.compared(panes, began, Instant::now());
        }
        // The presentation must exist before its cached resource samples arrive.
        // Switching workspaces does not restart the server-owned sampler.
        if c.resources_enabled && (topology_changed || c.resources_at.elapsed() >= Duration::from_secs(1)) {
            c.resources_at = Instant::now();
            let samples: Vec<Value> = self.sessions.values()
                .filter(|s| s.workspace == c.workspace)
                .filter_map(|s| self.resources.snapshot(s.id).map(|sample| json!({
                    "session": s.id, "interval": 1.0, "snapshot": resources::snapshot(sample)
                }))).collect();
            if !samples.is_empty() {
                send(c, json!({"type":"resources", "samples":samples}))?;
            }
        }
        if let Some(sent) = c.system_usage_sent
            && let Some((sample, usage)) = self.system_monitor.latest().filter(|(sample, _)| *sample != sent)
        {
            c.system_usage_sent = Some(sample);
            send(c, resources::system_usage(&usage))?;
        }
        c.revisions
            .retain(|id, _| self.sessions.contains_key(id) || self.chromiums.contains_key(id));
        c.scenes.retain(&c.subscribed);
        // Hiding a tab pauses delivery, not the connection's verified native
        // capability. Dropping it on unsubscribe left frontends holding a
        // supposedly active texture while the server silently resumed video.
        #[cfg(any(target_os = "macos", windows))]
        c.gpu.retain(|id| self.chromiums.get(&id).is_some_and(|b| b.workspace == c.workspace));
        c.notifications
            .retain(|id, _| self.sessions.contains_key(id));
        c.input_sequences.retain(|id, _| self.sessions.contains_key(id));
        let workspace = c.workspace.clone();
        c.clipboard_generations.retain(|id, _| self.sessions.contains_key(id));
        if c.clipboard_events {
            for s in self.sessions.values_mut().filter(|s| s.workspace == workspace) {
                let packets = s.clipboard.take(c.frontend_client);
                let generation = s.clipboard.generation;
                if c.clipboard_generations.get(&s.id) != Some(&generation) {
                    send(c, json!({"type":"clipboard_reset","session":s.id,"generation":generation}))?;
                    c.clipboard_generations.insert(s.id, generation);
                }
                for (ticket, operation) in packets {
                    send(c, json!({"type":"clipboard","session":s.id,"generation":generation,"ticket":ticket,"operation":operation}))?;
                }
            }
        }
        for s in self.sessions.values().filter(|s| s.workspace == workspace) {
            let last_input = s.input_cursor(c.input_sequences.get(&s.id).copied());
            if c.subscribed.contains(&s.id) {
                let keys: Vec<_> = s.input_events.iter().filter(|(sequence, _)| *sequence > last_input).map(|(_, key)| key).collect();
                if !keys.is_empty() { send(c, json!({"type":"terminal_input","session":s.id,"keys":keys}))?; }
            }
            c.input_sequences.insert(s.id, s.input_sequence);
            // A pane moved in from another session resumes after its history.
            let last = s.notification_cursor(c.notifications.get(&s.id).copied());
            for (sequence, event) in &s.notifications {
                if *sequence > last && (event["bell"] != true || c.bell_events) {
                    let mut event = event.clone();
                    event["type"] = json!("notification");
                    event["session"] = json!(s.id);
                    send(c, event)?;
                }
            }
            c.notifications.insert(s.id, s.notification_sequence);
        }
        // One small on-demand font chunk ahead of terminal updates. Fonts gate
        // pane rendering on the client, so terminal output must not starve
        // them; the modest pending-bytes bound still keeps the queue shallow.
        if c.socket.pending_bytes() < 256 * 1024 {
            if let Some(value) = c.font_pending.take() {
                let result = self.fonts.asset(value["sha256"].as_str().unwrap_or(""), value["offset"].as_u64().unwrap_or(0) as usize, value["max_bytes"].as_u64().unwrap_or(32 * 1024).min(512 * 1024) as usize);
                send(c, match result {
                    Ok(asset) => json!({"type":"ack","request":value["request"],"font_asset":asset}),
                    Err(error) => json!({"type":"error","request":value["request"],"message":error.to_string()}),
                })?;
            }
        }
        for id in c.scenes.terminal_order(&c.subscribed) {
            if c.socket.pending_bytes() >= 4 * 1024 * 1024 { break; }
            let Some(s) = self
                .sessions
                .get_mut(&id)
                .filter(|s| s.workspace == c.workspace)
            else {
                continue;
            };
            terminal_scene::send_updates(c, s)?;
        }
        layout_applied::flush(c, &self.sessions)?;
        if c.socket.pending_bytes() < 256 * 1024 {
            if let Some(bytes) = c.scenes.asset(&mut self.sessions, c.socket.is_local()) { queue(c, Message::Binary(bytes.into()))?; }
        }
        for id in c.subscribed.clone() {
            // Do not build a backlog of obsolete chromium frames on a slow link.
            if c.socket.pending_bytes() > 64 * 1024 { break; }
            // The client keeps showing its last frame under a paused overlay.
            if c.chromium_paused.contains(&id) { continue; }
            let Some(chromium) = self
                .chromiums
                .get(&id)
                .filter(|b| b.workspace == c.workspace)
            else {
                continue;
            };
            #[cfg(any(target_os = "macos", windows))]
            {
                let was_active = c.gpu.active(id);
                if chromium_gpu::Channels::deliver(c, id, &chromium.video) { continue; }
                if was_active { send(c, json!({"type":"chromium_gpu_state","session":id,"active":false}))?; }
            }
            // Encoded frames and images wait for the client's acknowledgements.
            let flow = c.chromium_flow.entry(id).or_default();
            if !flow.ready() {
                if !flow.stuck() { continue; }
                // A frame the client can never acknowledge (lost beyond
                // retransmission, or an acknowledgement that went missing)
                // must not freeze the stream: restart it at a keyframe.
                flow.recover_stall();
                c.video_cursors.remove(&id);
                if *TRACE_VIDEO {
                    eprintln!("chromium {id} restarts a stalled stream at a keyframe");
                }
            }
            if let Some(caps) = &client_video_codecs(c, id) {
                if let Some(codec) = chromium.video.available(caps, client_video_quality(c, chromium.id), client_video_pacing(c, chromium.id)) {
                    let (_, epoch, sequence) = c.video_cursors.get(&id).copied().filter(|v| v.0 == codec).unwrap_or((codec, 0, 0));
                    if let Some(frame) = chromium.video.next(codec, epoch, sequence) {
                        let number = c.chromium_flow.entry(id).or_default().send(frame.bytes.len());
                        let header = graffitty_protocol::ChromiumVideoHeader {
                            session: id, format: codec.codec.name().to_owned(), frame: number,
                            epoch: frame.epoch, sequence: frame.sequence, key: frame.key,
                            width: frame.width, height: frame.height,
                            source_width: frame.source_width, source_height: frame.source_height,
                            region: frame.region,
                        };
                        if *TRACE_VIDEO {
                            eprintln!("chromium {id} sends epoch {} sequence {}", frame.epoch, frame.sequence);
                        }
                        let message = packet(&serde_json::to_value(header)?, &frame.bytes);
                        match c.datagram.as_mut().filter(|peer| peer.active) {
                            // A keyframe replaces everything of this pane still
                            // queued or awaiting resend on the datagram link.
                            Some(peer) if frame.key => peer.sender.send_keyframe(id, number, message, Instant::now())?,
                            Some(peer) => peer.sender.send(id, number, message, Instant::now())?,
                            None => queue(c, Message::Binary(message.into()))?,
                        }
                        c.video_cursors.insert(id, (codec, frame.epoch, frame.sequence));
                    }
                    continue;
                } else if !c.chromium_png && c.revisions.get(&id) != Some(&u64::MAX) {
                    queue(c, Message::Binary(packet(&json!({"type":"chromium","session":id,"format":"error",
                        "error":"No shared hardware video codec is available"}), &[]).into()))?;
                    c.revisions.insert(id, u64::MAX);
                }
                if !c.chromium_png { continue; }
            }
            if !c.chromium_png { continue; }
            let Some((revision, bytes, region)) = chromium.video.preview() else { continue; };
            if bytes.is_empty() || c.revisions.get(&id) == Some(&revision) {
                continue;
            }
            let number = c.chromium_flow.entry(id).or_default().send(bytes.len());
            if *TRACE_VIDEO {
                eprintln!("chromium {id} sends PNG revision {revision}, {} bytes", bytes.len());
            }
            let mut header = json!({"type":"chromium","session":id,"format":"png","frame":number});
            if let Some(region) = region { header["region"] = serde_json::to_value(region)?; }
            queue(
                c,
                Message::Binary(
                    packet(
                        &header,
                        &bytes,
                    )
                    .into(),
                ),
            )?;
            c.revisions.insert(id, revision);
        }
        Ok(())
    }
}
/// Opt-in delivery trace; pairs with the video pipeline's own.
static TRACE_VIDEO: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
    std::env::var("RUST_LOG").is_ok_and(|v| v.contains("graffitty_video"))
});
fn uses_gpu(client: &Client, id: u64) -> bool {
    #[cfg(any(target_os = "macos", windows))]
    { client.gpu.active(id) }
    #[cfg(not(any(target_os = "macos", windows)))]
    { let _ = (client, id); false }
}
/// Why a remote address could not be listened on: a sentence for logs, and the
/// parts of it for a frontend to say in the user's language.
#[derive(Debug)]
pub(crate) struct ListenError {
    address_unavailable: bool,
    message: String,
    pub(crate) detail: Value,
}
impl std::fmt::Display for ListenError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}
impl std::error::Error for ListenError {}

pub(crate) fn network_listener(address: &str) -> Result<TcpListener, ListenError> {
    // Honor the explicitly configured interface, including wildcard addresses.
    // Parsing/binding failure must not fall back to a different interface.
    let plain = |message: String| ListenError { address_unavailable: false, detail: json!({"address":address,"message":message}), message };
    let parsed: std::net::SocketAddr = address.parse().map_err(|error| plain(format!("{address}: {error}")))?;
    let listener = TcpListener::bind(parsed).map_err(|error| {
        if error.kind() != std::io::ErrorKind::AddrInUse {
            return ListenError {
                address_unavailable: error.kind() == std::io::ErrorKind::AddrNotAvailable,
                ..plain(format!("{parsed}: {error}"))
            };
        }
        // Say who holds the port: another Graffitty server and an unrelated
        // program call for different actions.
        let (holder, message, name, pid) = match graffitty_platform::port_owner::listening(parsed) {
            Some(owner) if owner.is_graffitty() =>
                ("graffitty", format!("{parsed} is in use by another Graffitty server (pid {})", owner.pid), owner.name, owner.pid),
            Some(owner) => ("program", format!("{parsed} is in use by {} (pid {})", owner.name, owner.pid), owner.name, owner.pid),
            None => ("unknown", format!("{parsed} is in use by another program"), String::new(), 0),
        };
        ListenError { address_unavailable: false, detail: json!({"address":parsed.to_string(),"message":message,"holder":holder,"name":name,"pid":pid}), message }
    })?;
    listener.set_nonblocking(true).map_err(|error| plain(format!("{parsed}: {error}")))?;
    Ok(listener)
}

// A VPN interface can appear after login. Retry only the saved endpoint.
struct StartupBind {
    address: String,
    next: Instant,
}

impl StartupBind {
    fn poll(&mut self, now: Instant, bind: impl FnOnce(&str) -> Result<TcpListener, ListenError>)
        -> Option<Result<TcpListener, ListenError>>
    {
        if now < self.next { return None; }
        self.next = now + Duration::from_secs(5);
        match bind(&self.address) {
            Err(error) if error.address_unavailable => None,
            result => Some(result),
        }
    }
}

#[cfg(test)]
mod listener_tests {
    use super::{network_listener, StartupBind, Instant, Duration};

    #[test]
    fn waits_for_saved_interface_and_stops_on_other_errors() {
        let now = Instant::now();
        let mut retry = StartupBind { address: "127.0.0.1:0".into(), next: now };
        assert!(retry.poll(now, |_| {
            let mut error = network_listener("invalid").unwrap_err();
            error.address_unavailable = true;
            Err(error)
        }).is_none());
        assert!(retry.poll(now + Duration::from_secs(4), |_| panic!("early retry")).is_none());
        let listener = retry.poll(now + Duration::from_secs(5), network_listener).unwrap().unwrap();
        assert!(listener.local_addr().unwrap().ip().is_loopback());
        retry.address = listener.local_addr().unwrap().to_string();
        assert!(retry.poll(now + Duration::from_secs(10), network_listener).unwrap().is_err());
    }

    #[test]
    fn binds_requested_loopback_and_wildcard_addresses() {
        for ip in ["127.0.0.1", "0.0.0.0"] {
            let listener = network_listener(&format!("{ip}:0")).unwrap();
            assert_eq!(listener.local_addr().unwrap().ip().to_string(), ip);
            assert_ne!(listener.local_addr().unwrap().port(), 0);
        }
    }

    #[test]
    fn invalid_or_occupied_address_does_not_fall_back() {
        assert!(network_listener("not-an-address:7183").is_err());
        let listener = network_listener("127.0.0.1:0").unwrap();
        let taken = listener.local_addr().unwrap();
        let error = network_listener(&taken.to_string()).unwrap_err().to_string();
        // The holder is this test, not a Graffitty server, and is named.
        assert!(error.starts_with(&format!("{taken} is in use by ")), "{error}");
        assert!(!error.contains("Graffitty server"), "{error}");
        assert!(error.contains(&format!("(pid {})", std::process::id())), "{error}");
    }
}
fn new_client(socket: Connection, network_generation: u64) -> Client {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    Client { frontend_client:NEXT.fetch_add(1,Ordering::Relaxed),session_switch:false,last_input:HashMap::new(),auth:Default::default(),socket,network_generation,api_reply:None,api_done:false,api_stream:false,rpc_pending:vec![],
        storage_status:Default::default(),authenticated:false,opened:Instant::now(),workspace:String::new(),workspace_incarnation:0,workspace_closed:false,catalog_revision:0,subscribed:vec![],
        revisions:HashMap::new(),topology:Default::default(),pane_updates:Default::default(),scenes:Default::default(),font_pending:None,bell_events:false,clipboard_events:false,clipboard_generations:HashMap::new(),
        #[cfg(any(target_os = "macos", windows))]
        gpu: Default::default(),
        video_codecs:None, video_rejected:HashMap::new(), video_quality:chromium_video::Quality::default(), chromium_viewports:HashMap::new(), chromium_regions:HashMap::new(), chromium_paused:Default::default(), chromium_png:false, video_isolated:Default::default(), video_cursors:HashMap::new(), chromium_flow:HashMap::new(),
        datagram_key:None, datagram:None,
        notifications:HashMap::new(),input_sequences:HashMap::new(),resources_at:Instant::now(),resources_enabled:true,system_usage_sent:None,layouts:vec![] }
}
/// Allow a launcher time to connect or retry. While any client is attached or
/// authenticating, a never-opened SSH owner stays available indefinitely.
fn ssh_startup_expired(since: &mut Option<Instant>, now: Instant, active: bool) -> bool {
    let Some(start) = since else { return false };
    if active { *start = now; }
    now.duration_since(*start) >= Duration::from_secs(300)
}

#[cfg(test)]
#[test]
fn only_ssh_startups_expire_after_five_uninterrupted_idle_minutes() {
    let start = Instant::now();
    let later = |s| start + Duration::from_secs(s);
    assert!(!ssh_startup_expired(&mut None, later(900), false));
    let mut since = Some(start);
    assert!(!ssh_startup_expired(&mut since, later(299), false));
    assert!(!ssh_startup_expired(&mut since, later(900), true));
    assert!(!ssh_startup_expired(&mut since, later(1199), false));
    assert!(ssh_startup_expired(&mut since, later(1200), false));
}
/// Run a session server in this process, or perform a requested server action.
/// Where a server handing over to its successor leaves its environment
/// (see `server.restart`); the next server starts with it.
pub fn handover_environment_path(descriptor: &std::path::Path) -> PathBuf {
    descriptor.with_extension("environment.json")
}

pub fn run(options: Options, foreground_apps: fn(&Value) -> Value) -> Result<(), Error> {
    if options.version {
        println!("gft server {} protocol={} {} {}", env!("GRAFFITTY_VERSION"), VERSION,
            std::env::consts::OS, std::env::consts::ARCH);
        return Ok(());
    }
    // Before any thread or child: holders and panes inherit this context.
    #[cfg(target_os = "macos")]
    macos_context::adopt_user_context("server");
    wake::init()?;
    let Options { config, connection, shell, listen, auth_file, set_password,
        clear_password, telegram_credential, telegram_chat_id, temporary_password_length, status, ssh_attach, ssh_owner, .. } = options;
    let home = std::env::var("HOME").or_else(|_| std::env::var("USERPROFILE"))?;
    // Without `--connection` this is the server the app looks for, so the app
    // attaches to a server started by hand instead of starting a second one.
    let descriptor = match connection {
        Some(path) => path,
        None => graffitty_protocol::default_server_descriptor().ok_or("Cannot resolve the server state directory")?,
    };
    if ssh_attach {
        use graffitty_graph_protocol::{Client, Rpc};
        let (endpoint, token) = graffitty_graph_protocol::local_server_at(&descriptor)?;
        let attachment = Client::new(endpoint, token).with_timeout(Duration::from_secs(10))
            .call("server.ssh_attach", json!({}))?;
        println!("{attachment}");
        return Ok(());
    }
    let explicit_config = config.is_some();
    let config_path = config
        .or_else(settings::default_config_path)
        .unwrap_or_else(|| PathBuf::from(format!("{home}/.config/graffitty/server.toml")));
    let mut settings = settings::Settings::load_with_state(
        &config_path, explicit_config, &descriptor.with_file_name("remembered.toml"),
    )?;
    // `--shell` names one executable and replaces the whole configured command.
    // Without either, `SHELL` on Unix, then the platform default.
    if let Some(shell) = &shell { settings.terminal.shell = Some(vec![shell.clone()]); }
    let default_shell = settings.terminal.shell
        .get_or_insert_with(settings::default_shell_command)
        .first()
        .cloned()
        .unwrap_or_default();
    settings.validate()?;
    // Beside the descriptor, where the app also keeps it.
    let auth_path = auth_file.unwrap_or_else(|| descriptor.with_file_name("auth.json"));
    let mut auth_config = auth::Config::load(&auth_path)?;
    if set_password || clear_password || telegram_credential.is_some() || telegram_chat_id.is_some() || temporary_password_length.is_some() {
        if set_password && clear_password {
            return Err("Choose set or clear password".into());
        }
        if set_password {
            let password = rpassword::prompt_password("New remote password: ")?;
            let confirmation = rpassword::prompt_password("Confirm password: ")?;
            if password != confirmation {
                return Err("Passwords do not match".into());
            }
            auth_config.set_password(&password)?;
        }
        if clear_password {
            auth_config.password = None;
        }
        if let Some(profile) = telegram_credential {
            auth_config.telegram_credential = if profile == "off" {
                None
            } else {
                if !graffitty_secrets::valid_name(&profile) { return Err("Invalid Telegram credential name".into()); }
                Some(profile)
            };
        }
        if let Some(chat) = telegram_chat_id {
            if chat.parse::<i64>().is_err() { return Err("Enter a numeric Telegram chat ID".into()); }
            auth_config.telegram_chat_id = Some(chat);
        }
        if let Some(length) = temporary_password_length {
            if ![6, 8, 10].contains(&length) {
                return Err("Temporary password length must be 6, 8, or 10".into());
            }
            auth_config.temporary_password_length = length;
        }
        auth_config.save(&auth_path)?;
        println!(
            "Remote authentication settings saved. Restart a running headless server to apply."
        );
        return Ok(());
    }
    if let Some(parent) = descriptor.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut options = OpenOptions::new();
    options.create(true).truncate(false).read(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let lock = options.open(descriptor.with_extension("lock"))?;
    let locked = fs2::FileExt::try_lock_exclusive(&lock);
    if status {
        if locked.is_ok() {
            return Err("Server is not running".into());
        }
        println!("{}", fs::read_to_string(&descriptor)?);
        return Ok(());
    }
    locked.map_err(|_| "Server already running for this connection file")?;
    // The launchers append here; from now on each day gets its own file.
    if let Err(error) = server_log::adopt(descriptor.with_file_name("server.log")) {
        eprintln!("[log] Cannot rotate the server log daily: {error}");
    }
    // Terminals a holder kept running after the previous owner left (planned
    // restart or crash). The next owner keeps that owner's identity, so the
    // programs' GRAFFITTY_SOCKET and capability tokens still reach it.
    let (holders, adopted) = {
        let restart = std::env::current_exe().map(|exe| {
            std::iter::once(graffitty_platform::install::stable_path(&exe).to_string_lossy().into_owned()).chain(std::env::args().skip(1)).collect()
        }).unwrap_or_default();
        let mut holders = holder_link::Holders::new(&descriptor, restart);
        if let Some(service) = graffitty_platform::service::of(std::process::id()) {
            holders.run_as(service);
        }
        let adopted = holders.attach_all();
        (holders, adopted)
    };
    let previous = owner_state::load(&descriptor)
        .filter(|state| adoptable_owner_state(state, &adopted));
    // A private IPC endpoint is always available. TCP is explicit opt-in.
    #[cfg(unix)] let runtime_base = PathBuf::from("/tmp");
    #[cfg(windows)] let runtime_base = std::env::temp_dir();
    let runtime = previous.as_ref().map(|state| state.runtime.clone())
        .unwrap_or_else(|| runtime_base.join(format!("graffitty-core-{}", uuid::Uuid::new_v4().simple())));
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)] { use std::os::unix::fs::DirBuilderExt; builder.mode(0o700); }
    if previous.is_none() || !runtime.is_dir() {
        builder.create(&runtime)?;
    }
    #[cfg(unix)] let ipc_path = runtime.join("session.sock");
    // The previous owner's endpoint, left behind by a crash.
    #[cfg(unix)] if previous.is_some() { let _ = fs::remove_file(&ipc_path); }
    // The pipe is named after the runtime directory. The next server uses the same
    // directory, so `GRAFFITTY_SOCKET` in running programs still works after a restart.
    #[cfg(windows)] let ipc_path = PathBuf::from(format!(r"\\.\pipe\{}",
        runtime.file_name().ok_or("Runtime directory has no name")?.to_string_lossy()));
    // Declared before the listener and server: on every exit path it drops
    // last, after both, and waits for chromium temporary sessions to go.
    let _chromium_cleanup = chromium::RuntimeCleanup;
    let private_listener = ipc::bind(&ipc_path)?;
    let local_token = format!("{}{}",uuid::Uuid::new_v4().simple(),uuid::Uuid::new_v4().simple());
    // `--listen` is the reason this server was started, so failing it is fatal.
    // Remote access from the configuration is an extra: when its address is
    // taken the server still runs for this computer and reports why.
    let mut startup_bind = None;
    let mut remote_error = None;
    let remote_listener = if let Some(listen) = listen {
        Some(network_listener(&listen)?)
    } else if settings.remote.enabled {
        let address = std::net::SocketAddr::new(settings.remote.bind_address.parse()?, settings.remote.port).to_string();
        match network_listener(&address) {
            Ok(listener) => Some(listener),
            Err(error) => {
                eprintln!("[remote] Remote access is off: {error}");
                if error.address_unavailable {
                    startup_bind = Some(StartupBind { address, next: Instant::now() + Duration::from_secs(5) });
                }
                remote_error = Some(error.detail);
                None
            }
        }
    } else { None };
    let token = if auth_config.password.is_some() {
        String::new()
    } else {
        auth::temporary_password(auth_config.temporary_password_length)?
    };
    let running = Arc::new(AtomicBool::new(true));
    let stop = running.clone();
    ctrlc::set_handler(move || stop.store(false, Ordering::Relaxed))?;
    let authentication = auth::Server::new(auth_config.clone(), &token)?;
    let epoch = previous.as_ref().map(|state| state.epoch.clone()).unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let workspace_state = workspace::Store::new(&descriptor, &epoch)?;
    let resources = terminal_resource_monitor::Service::new()?;
    resources.set_cpu_scale(match settings.resource_monitor.cpu_percent_scale {
        settings::CpuPercentScale::OneCore => terminal_resource_monitor::CpuScale::OneCore,
        settings::CpuPercentScale::AllCores => terminal_resource_monitor::CpuScale::AllCores,
    });
    let system_monitor = terminal_resource_monitor::SystemMonitor::new(Duration::from_secs(settings.system_usage.refresh_seconds))?;
    let owner_writer = owner_state::Writer::new(descriptor.clone())?;
    let mut server = Server {
        workspace_state,
        frontend: Default::default(),
        viewer_workspaces: HashMap::new(),
        size_claims: Default::default(),
        auth: authentication,
        auth_config,
        local_token,
        remote_token: token,
        remote_listener,
        ssh_listener: None,
        ssh_idle_since: ssh_owner.then(Instant::now),
        remote_error,
        datagrams: Default::default(),
        network_generation: 0,
        pending_handshakes: Default::default(),
        descriptor: descriptor.clone(),
        auth_path: auth_path.clone(),
        resources: Arc::new(resources),
        system_monitor,
        sessions: BTreeMap::new(),
        tab_titles: HashMap::new(),
        retired_tabs: Default::default(),
        activity_clock: graph::ActivityClock::default(),
        graphs: HashMap::new(),
        wire_keys: HashMap::new(),
        chromiums: BTreeMap::new(),
        filetrees: filetree::Filetrees::default(),
        dictation: dictation::Service::default(),
        uploads: Default::default(),
        chromium_ticket: 0,
        retired_chromiums: vec![],
        closed_chromiums: Default::default(),
        workers: workers::Workers::new(descriptor.parent().unwrap_or(std::path::Path::new(".")), settings.workers.clone(), foreground_apps)?,
        scan_at: Instant::now(),
        app_scan_at: Instant::now(),
        app_groups: HashMap::new(),
        foreground_apps: HashMap::new(),
        native_pending: HashMap::new(),
        codex_retry_after: HashMap::new(),
        completions: agent_completion::Completions::default(),
        agent_contexts: HashMap::new(),
        pane_claims: Default::default(),
        checkpoint_lifecycle: Default::default(),
        holders: Some(holders),
        handover: false,
        park: false,
        frontend_notice: None,
        parked_frontends: Vec::new(),
        closing: false,
        owner_runtime: runtime.clone(),
        storage: Default::default(),
        owner_writer,
        saved_owner: None,
        owner_extra: Default::default(),
        last_viewed: None,
        endpoint: format!("ipc://{}", ipc_path.display()),
        cli: graffitty_platform::install::stable_path(&std::env::current_exe()?).to_string_lossy().into_owned(),
        workspaces: session_registry::Registry::default(),
        session_name_cache: Default::default(),
        agent_title_cache: Default::default(),
        pane_catalog_titles: Default::default(),
        pending_wires: HashMap::new(),
        started_session: false,
        lifecycle_dirty: false,
        workspace_incarnations: HashMap::new(),
        next: 1,
        next_chromium: graffitty_protocol::pane_id::CHROMIUM_BASE + 1,
        shell: default_shell,
        recent_font_size: recent::load(&descriptor, settings.terminal.font.size),
        fonts: fonts::Fonts::load(&settings.terminal.font, config_path.parent().unwrap_or(std::path::Path::new(".")))?,
        settings,
        epoch,
        catalog_revision: 0,
        catalog_snapshot: Value::Null,
        catalog_due: None,
    };
    owner_state_adopt(&mut server, adopted, previous);
    server.save_owner_state()?;
    server.publish_descriptor()?;
    // Publish the PID and location only. Each owner keeps its capability in its own
    // private descriptor, including across holder-preserving restarts.
    owner_state::write_atomic(
        &runtime.join("agent-owner.json"),
        &serde_json::to_vec(&json!({"pid":std::process::id(),"descriptor":std::path::absolute(&descriptor)?}))?,
    )?;
    let mut automatic_checkpoints = session_checkpoints::Automatic::new(server.settings.checkpoints.interval_seconds);
    let (tx, rx) = mpsc::sync_channel(32);
    let (api_tx, api_rx) = mpsc::sync_channel::<ApiRequest>(32);
    let handshakes = Arc::new(AtomicUsize::new(0));
    // VideoToolbox can block during display changes. Accept terminal clients
    // while the process-wide encoder cache warms up.
    let _ = std::thread::Builder::new().name("video-warmup".into()).spawn(|| {
        graffitty_chromium_video::encoders(&graffitty_chromium_video::Codec::PREFERENCE);
    });
    let mut clients: Vec<Client> = vec![];
    let mut api_waiting: Vec<ApiWaiting> = vec![];
    let mut terminal_waiting: Vec<(ApiRequest, mpsc::Receiver<Value>)> = vec![];
    let mut empty_since: Option<Instant> = None;
    eprintln!(
        "[remote] {} (connection file: {})",
        server.endpoint,
        descriptor.display()
    );
    let mut agent_watches = Vec::new();
    let mut pace = TopologyPace::default();
    while running.load(Ordering::Relaxed) && !server.handover {
        if let Some(retry) = &mut startup_bind {
            // Explicit remote access changes clear the startup error, even on disable.
            if server.closing || server.remote_error.is_none() || server.remote_listener.is_some() {
                startup_bind = None;
            } else if let Some(result) = retry.poll(Instant::now(), network_listener) {
                startup_bind = None;
                match result {
                    Ok(listener) => {
                        server.remote_listener = Some(listener);
                        if let Err(error) = server.publish_descriptor() {
                            server.remote_listener = None;
                            eprintln!("[remote] Cannot publish listener: {error}");
                        } else {
                            server.remote_error = None;
                        }
                    }
                    Err(error) => server.remote_error = Some(error.detail),
                }
            }
        }
        for _ in 0..8 {
            if clients.len() >= 64 { break; }
            let Ok(stream) = ipc::accept(&private_listener) else { break; };
            clients.push(new_client(Connection::Local(ipc::Peer::new(stream)),server.network_generation));
        }
        for (listener, allow_local) in [(&server.remote_listener, true), (&server.ssh_listener, false)] {
            let Some(listener) = listener else { continue };
            let Ok((stream, _)) = listener.accept() else { continue };
            if clients.len() + handshakes.load(Ordering::Relaxed) >= 64 { continue; }
            let Ok(handshake_lease) = server.pending_handshakes.track(&stream) else { continue; };
            handshakes.fetch_add(1, Ordering::Relaxed);
            let count = handshakes.clone();
            let tx = tx.clone();
            let api_tx = api_tx.clone();
            let generation = server.network_generation;
            thread::spawn(move || {
                let _handshake_lease = handshake_lease;
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                let _ = stream.set_nodelay(true);
                connection::limit_unsent(&stream);
                // Only this machine may use the plaintext API or the local
                // capability; everyone else must complete the encrypted login.
                let loopback = allow_local && stream.peer_addr().is_ok_and(|a| a.ip().to_canonical().is_loopback());
                let mut first = [0];
                if stream.peek(&mut first).is_ok() && first[0] == b'{' {
                    if !loopback {
                        count.fetch_sub(1, Ordering::Relaxed);
                        return;
                    }
                    let mut stream = stream;
                    let mut bytes = Vec::new();
                    let mut buffer = [0u8; 4096];
                    while bytes.len() < 4 * 1024 * 1024 {
                        match stream.read(&mut buffer) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => bytes.extend_from_slice(&buffer[..n]),
                        }
                        if let Some(end) = bytes.iter().position(|b| *b == b'\n') {
                            if let Ok(value) = serde_json::from_slice::<Value>(&bytes[..end]) {
                                let watching = value["method"] == "graph.watch";
                                let (reply, rx) = mpsc::sync_channel(32);
                                if api_tx.try_send(ApiRequest { value, reply }).is_ok() {
                                    wake::notify();
                                    while let Ok(value) = rx.recv_timeout(Duration::from_secs(35)) {
                                        if writeln!(stream, "{value}").is_err() || !watching || value.get("error").is_some() { break; }
                                    }
                                }
                            }
                            break;
                        }
                    }
                    count.fetch_sub(1, Ordering::Relaxed);
                    return;
                }
                let limit = graffitty_protocol::MAX_COMMAND_PACKET + auth::CHANNEL_OVERHEAD;
                let config = WebSocketConfig::default()
                    .max_message_size(Some(limit))
                    .max_frame_size(Some(limit))
                    .max_write_buffer_size(8388608)
                    .write_buffer_size(0);
                if let Ok(socket) = tungstenite::accept_with_config(stream, Some(config)) {
                    let _ = socket.get_ref().set_nonblocking(true);
                    let _ = tx.try_send((connection::NetworkPeer::new(socket, loopback),generation));
                    wake::notify();
                }
                count.fetch_sub(1, Ordering::Relaxed);
            });
        }
        while let Ok((peer,generation)) = rx.try_recv() {
            if clients.len() < 32 {
                clients.push(new_client(Connection::Network(peer),generation));
            }
        }
        while let Ok(request) = api_rx.try_recv() {
            server.catalog_due = None;
            pace.activity();
            if request.value["method"] == "graph.watch" {
                agent_watch::subscribe(&mut server, &mut agent_watches, request);
                continue;
            }
            if matches!(request.value["method"].as_str(), Some("session.attach" | "session.create")) {
                let result = session_switch::from_pane(&mut server, &mut clients, &request.value)
                    .and_then(|reply| { server.commit_result(&reply)?; Ok(reply) });
                let response = match result {
                    Ok(value) => json!({"result":value}),
                    Err(error) => json!({"error":error_details(&error)}),
                };
                let mut response = response;
                response["id"] = request.value["id"].clone();
                response["version"] = json!(1);
                let _ = request.reply.try_send(response);
                continue;
            }
            // Existing server-only/other frontend clients retain their API behavior.
            // Invalid capabilities and request shapes still use the original auth path.
            if frontend::handles_request(&request.value)
                && request.value["version"] == 1 && request.value["params"].is_object()
                && request.value["token"].as_str().and_then(|token|server.sessions.values().find(|s|s.token==token))
                    .is_some_and(|s|server.frontend.has_owner(&s.workspace)) {
                let routed = (|| -> Result<(), Error> {
                    if request.value["version"] != 1 {
                        return Err("Unsupported API version".into());
                    }
                    if !request.value["params"].is_object() {
                        return Err("Expected params object".into());
                    }
                    let token = request.value["token"]
                        .as_str()
                        .ok_or("Missing capability")?;
                    let session = server
                        .sessions
                        .values()
                        .find(|s| s.token == token)
                        .ok_or("Invalid pane capability")?;
                    let workspace = session.workspace.clone();
                    let mut id = session.id;
                    let preferred = server.preferred_windows(session);
                    let mut value = request.value.clone();
                    if value["method"] == "navigator.focus" {
                        if let Some(tty) = value["params"]["client_tty"].as_str() {
                            id = server.sessions.values()
                                .find(|s| s.workspace == workspace && s.tty_name() == tty)
                                .map(|s| s.id).ok_or("tmux client is not attached to this Graffitty session")?;
                        }
                    }
                    if value["method"]
                        .as_str()
                        .is_some_and(|m| m.starts_with("chromium."))
                    {
                        value["params"] = server.chromium_target_params(id, &value["params"])?;
                    }
                    server
                        .frontend
                        .enqueue(&workspace, id, &value, request.reply.clone(), &preferred)?;
                    Ok(())
                })();
                if let Err(error) = routed {
                    let _ = request.reply.try_send(json!({"id":request.value["id"],"version":1,
                        "error":{"code":"frontend_unavailable","message":error.to_string()}}));
                }
                continue;
            }
            let mut response = match server.api(request.value.clone()) {
                api::Reply::Ready(value) => value,
                api::Reply::Pending(receiver) => { terminal_waiting.push((request, receiver)); continue; }
            };
            if request.value["method"] == "tiling.new-window" {
                server.focus_created_tile(&request.value, &response["result"]["created"]);
            }
            response["version"] = json!(1);
            response["id"] = request.value["id"].clone();
            if let (Some(ticket), Some(chromium)) = (
                response["result"]["_ticket"].as_u64(),
                response["result"]["_chromium"].as_u64(),
            ) {
                api_waiting.push(ApiWaiting {
                    request,
                    chromium,
                    ticket,
                    started: Instant::now(),
                });
            } else {
                let _ = request.reply.try_send(response);
            }
        }
        let mut owner_changed = false;
        for s in server.sessions.values_mut() {
            s.poll();
            if std::mem::take(&mut s.program_status_changed) {
                owner_changed = true;
                server.checkpoint_lifecycle.reported(s.id, &s.program_status);
                let status = s.program_status.status.as_ref().map(|status| json!(status));
                if let Some(graph) = server.graphs.get_mut(&s.workspace) {
                    graph.observe_program_status(s.id, status.as_ref());
                }
            }
        }
        pane_claim::poll(&mut server);
        filetree::poll(&mut server);
        server.dictation.poll();
        for (pane, progress) in server.uploads.expire() {
            if let Some(session) = server.sessions.get_mut(&pane) {
                session.upload_progress(progress);
            }
        }
        // Shell exit has the same lifecycle as closing a pane, even when no
        // frontend is attached to notice its final terminal frame.
        let exited: Vec<_> = server.sessions.values().filter(|s| s.exited).map(|s| s.id).collect();
        owner_changed |= !exited.is_empty();
        for id in exited { server.close(id); }
        server.poll_owner_writer()?;
        if owner_changed { server.queue_owner_state()?; }
        terminal_waiting.retain(|(request, receiver)| {
            if let Some(mut reply) = api::completed(receiver) {
                reply["version"] = json!(1);
                reply["id"] = request.value["id"].clone();
                let _ = request.reply.try_send(reply);
                false
            } else { true }
        });
        server.retire_empty_workspaces()?;
        for chromium in server.chromiums.values_mut() {
            // One shared page renders for its largest viewer. A viewer that
            // reports no displayed size keeps the page at CSS resolution.
            let (id, workspace) = (chromium.id, chromium.workspace.clone());
            let displays = |c: &Client| c.authenticated && c.workspace == workspace
                && c.subscribed.contains(&id) && !c.chromium_paused.contains(&id);
            // Paused viewers keep the last render scale; no frames reach them.
            let mut viewers = clients.iter().filter(|c| displays(c)).peekable();
            if viewers.peek().is_some() {
                // Only a page with one viewer can draw just the part they see.
                let mut watching = clients.iter().filter(|c| displays(c));
                let region = match (watching.next(), watching.next()) {
                    (Some(c), None) if !uses_gpu(c, id) => c.chromium_regions.get(&id).map(|wanted| {
                        let height = wanted.height.min(client_video_quality(c, id).lines());
                        chromium_region::Wanted { height, ..*wanted }
                    }),
                    _ => None,
                };
                chromium.render_demand(viewers.try_fold(0, |largest, c| {
                    c.chromium_viewports.get(&chromium.id).map(|&height| largest.max(height))
                }), region);
            }
            chromium.video.retain_pacing(&clients.iter()
                .filter(|c| displays(c))
                .map(|c| client_video_pacing(c, chromium.id)).collect());
            // Only sustained congestion splits a shared rendition. A transient
            // full window on a healthy link should not allocate another encoder.
            let candidates: Vec<_> = clients.iter()
                .filter(|c| displays(c))
                .filter(|c| !uses_gpu(c, chromium.id))
                .filter_map(|c| client_video_codecs(c, chromium.id)
                    .and_then(|caps| chromium.video.available(&caps, client_video_quality(c, chromium.id), client_video_pacing(c, chromium.id)))
                    .map(|stream| {
                        let flow = c.chromium_flow.get(&chromium.id);
                        let backlogged = c.socket.pending_bytes() > 64 * 1024;
                        (c.frontend_client, stream,
                            backlogged || flow.is_some_and(|f| f.congested()),
                            backlogged || flow.is_some_and(|f| f.saturated()),
                            !backlogged && flow.is_none_or(|f| f.ready()))
                    }))
                .collect();
            let mut consumers = Vec::new();
            for (client, mut stream, congested, saturated, ready) in candidates.iter().copied() {
                if stream.pacing == 0 && congested
                    && candidates.iter().any(|(_, other, _, _, ready)| *other == stream && *ready)
                {
                    stream.pacing = client;
                    clients.iter_mut().find(|c| c.frontend_client == client).unwrap().video_isolated.insert(chromium.id);
                }
                consumers.push((stream, saturated, ready));
            }
            // A shared rendition runs at the bitrate its most constrained
            // viewer's link carries; a congested viewer was split off above.
            let mut shares: HashMap<chromium_video::Stream, f32> = HashMap::new();
            for ((client, ..), (stream, ..)) in candidates.iter().zip(&consumers) {
                let (client, stream) = (*client, *stream);
                let share = clients.iter().find(|c| c.frontend_client == client)
                    .and_then(|c| c.chromium_flow.get(&chromium.id))
                    .map_or(1.0, chromium_flow::Flow::bitrate_share);
                let entry = shares.entry(stream).or_insert(1.0);
                *entry = entry.min(share);
            }
            // Pause while a live client is full, or while no client can take
            // a frame at all; a stalled client alone must not let it run ahead.
            let paused = consumers.iter().map(|(stream, _, _)| *stream)
                .filter(|stream| consumers.iter().any(|(s, saturated, _)| s == stream && *saturated)
                    || !consumers.iter().any(|(s, _, ready)| s == stream && *ready))
                .collect();
            chromium.video.demand(consumers.iter().map(|(stream, _, _)| *stream).collect(), paused, shares,
                clients.iter().any(|c| displays(c) && !uses_gpu(c, chromium.id) && c.chromium_png
                    && client_video_codecs(c, chromium.id).is_none_or(|caps| chromium.video.available(&caps, client_video_quality(c, chromium.id), client_video_pacing(c, chromium.id)).is_none())));
            // Capture stops once every viewer paused the pane, as for a pane
            // in a hidden workspace tab; resuming captures the current page.
            chromium.capture(clients.iter().any(|c| displays(c)));
            chromium.poll();
        }
        #[cfg(target_os = "macos")]
        server.sync_chromium_windows();
        api_waiting.retain(|waiting| {
            let result=server.chromiums.get_mut(&waiting.chromium).and_then(|b|b.results.remove(&waiting.ticket));
            let result=if result.is_none() && (!server.chromiums.contains_key(&waiting.chromium) || waiting.started.elapsed()>Duration::from_secs(32)){Some(json!({"error":{"code":"chromium_timeout","message":"Chromium closed or timed out"}}))}else{result};
            if let Some(mut result)=result {result["version"]=json!(1);result["id"]=waiting.request.value["id"].clone();let _=waiting.request.reply.try_send(result);false}else{true}
        });
        for chromium in &mut server.retired_chromiums {
            chromium.poll();
        }
        server.retired_chromiums.retain(|b| !b.finished());
        if server.agents() { server.queue_owner_state()?; }
        if server.prune_removed_wires()? { server.queue_owner_state()?; }
        server.frontend.expire(|id, workspace| server.sessions.get(&id).is_some_and(|s|s.workspace == workspace));
        agent_watch::flush(&server, &mut agent_watches);
        server.datagrams.sync(server.remote_listener.as_ref());
        server.datagrams.receive(&mut clients);
        server.resources.set_watched(clients.iter().any(|c| c.authenticated && c.resources_enabled));
        server.system_monitor.set_active(clients.iter().any(|c| c.authenticated && c.system_usage_sent.is_some()));
        let mut datagrams_pending = false;
        // All viewers share a catalog check until another request can change it.
        let pass = Instant::now();
        if server.closing || server.workspaces.is_empty() {
            pace.activity();
        }
        pace.begin(pass, [server.sessions.len(), server.chromiums.len()]);
        clients.retain_mut(|c| {
            let mut completed = false;
            let result = (|| -> Result<(), Error> {
                if !c.socket.is_local() && c.network_generation != server.network_generation {
                    return Err("Remote access disabled or changed".into());
                }
                if c.api_done {
                    match c.socket.flush() {
                        Err(tungstenite::Error::Io(e)) if e.kind()==std::io::ErrorKind::WouldBlock=>return Ok(()),
                        result=>result?,
                    }
                    completed = true;
                    return Ok(());
                }
                if let Some(reply) = &c.api_reply {
                    match reply.try_recv() {
                        Ok(value) => {
                            let finished = !c.api_stream || value.get("error").is_some();
                            send(c,value)?;
                            if finished { c.api_reply=None; c.api_done=true; }
                        }
                        Err(mpsc::TryRecvError::Disconnected) => return Err("API request failed".into()),
                        _ => {}
                    }
                    if !c.api_stream || c.api_done { return Ok(()); }
                }
                if !c.authenticated && !c.api_stream
                    && c.opened.elapsed() > Duration::from_secs(c.auth.timeout_seconds())
                {
                    return Err("Authentication timeout".into());
                }
                if !c.authenticated {
                    if let Some(message) = c.auth.poll()? {
                        send(c, message)?;
                    }
                }
                for _ in 0..64 {
                    match c.socket.read() {
                        Ok(Message::Text(text)) => {
                            let value: Value = serde_json::from_str(&text)?;
                            if !c.socket.is_local() && !graffitty_protocol::file_transfer::fits_command(&value, text.len()) {
                                return Err("Command exceeds the packet limit".into());
                            }
                            if c.socket.is_cli() {
                                if c.api_stream { return Err("Subscription does not accept further requests".into()); }
                                c.api_stream = value["method"] == "graph.watch";
                                let (reply, rx) = mpsc::sync_channel(32);
                                api_tx.try_send(ApiRequest { value, reply })?;
                                wake::notify();
                                c.api_reply=Some(rx);
                                break;
                            }
                            pace.message(&value);
                            server.handle(c, value, None)?
                        }
                        Ok(Message::Binary(bytes)) => {
                            let (header, payload) = unpack(&bytes)?;
                            pace.message(&header);
                            server.handle(c, header, Some(payload))?;
                        }
                        Ok(Message::Close(_)) => return Err("Detached".into()),
                        Ok(_) => {}
                        Err(tungstenite::Error::Io(e))
                            if e.kind() == std::io::ErrorKind::WouldBlock =>
                        {
                            break;
                        }
                        Err(e) => return Err(e.into()),
                    }
                }
                if !c.api_stream { server.broadcast(c, pass, &mut pace)?; }
                datagrams_pending |= server.datagrams.send(c);
                match c.socket.flush() {
                    Ok(()) => Ok(()),
                    Err(tungstenite::Error::Io(e))
                        if e.kind() == std::io::ErrorKind::WouldBlock =>
                    {
                        Ok(())
                    }
                    Err(e) => Err(e.into()),
                }
            })();
            if !completed && result.is_ok() { return true; }
            server.disconnect_client(c, result.err());
            false
        });
        automatic_checkpoints.poll(&mut server);
        // Remote-enabled servers remain discoverable with no sessions. A private
        // owner exits after its last session, draining acknowledgements and close
        // events first. Observers must not keep an empty private owner alive.
        let clients_active = !clients.is_empty() || handshakes.load(Ordering::Relaxed) > 0 || !api_waiting.is_empty();
        let startup_expired = ssh_startup_expired(&mut server.ssh_idle_since, Instant::now(), clients_active);
        if server.closing || (server.stops_when_empty() && (server.started_session || startup_expired) && server.workspaces.is_empty()) {
            let since = empty_since.get_or_insert_with(Instant::now);
            let pending = clients.iter().any(|c| c.socket.pending_bytes() > 0
                || c.api_reply.is_some() || c.api_done
                || (c.authenticated && !c.workspace_closed))
                || handshakes.load(Ordering::Relaxed) > 0 || !api_waiting.is_empty();
            if !pending || since.elapsed() >= Duration::from_secs(1) {
                server.pending_handshakes.revoke();
                break;
            }
        } else {
            empty_since = None;
        }
        #[cfg(unix)] {
            use std::os::fd::AsRawFd;
            let mut descriptors=vec![libc::pollfd { fd:ipc::listener_fd(&private_listener),events:libc::POLLIN,revents:0 }];
            for listener in [&server.remote_listener,&server.ssh_listener].into_iter().flatten() { descriptors.push(libc::pollfd {fd:listener.as_raw_fd(),events:libc::POLLIN,revents:0}); }
            if let Some(fd)=server.datagrams.raw_fd() { descriptors.push(libc::pollfd {fd,events:libc::POLLIN,revents:0}); }
            for client in &clients { descriptors.push(libc::pollfd {fd:client.socket.raw_fd(),events:libc::POLLIN | if client.socket.pending_bytes()>0 {libc::POLLOUT} else {0},revents:0}); }
            let pending=clients.iter().any(|c| c.socket.pending_bytes()<4*1024*1024 && c.scenes.pending());
            // Paced datagrams leave within a millisecond of their budget.
            let mut timeout = if pending { 0 } else if datagrams_pending { 1 } else { 8 };
            if timeout > 0 && let Some(deadline) = server.sessions.values()
                .filter_map(Session::publication_deadline).min()
            {
                let left = deadline.saturating_duration_since(Instant::now());
                timeout = timeout.min(left.as_nanos().div_ceil(1_000_000) as i32);
            }
            // A PTY wake needs immediate scene delivery, not a topology rebuild.
            wake::wait(descriptors, timeout);
        }
        #[cfg(windows)] {
            // Shared-GPU frames hop host -> chromium worker -> this loop ->
            // client; each hop waited a 15.6 ms tick and held local panes
            // near 21 fps, so presenting them needs precise timers too.
            let _ = datagrams_pending;
            wake::precise_timers(clients.iter().any(|c| c.authenticated
                && c.subscribed.iter().any(|id| c.chromium_flow.contains_key(id) || uses_gpu(c, *id))));
            std::thread::park_timeout(Duration::from_millis(1));
        }
    }
    if server.owner_writer.busy {
        if let Err(error) = server.finish_owner_write(true) {
            eprintln!("[recovery] Final background save failed: {error}");
        }
    }
    // systemd stops or restarts the service we run as. Terminals wait in their
    // holders for the next start. The checkpoint covers a computer shutdown.
    if !server.handover && !server.closing && !running.load(Ordering::Relaxed)
        && server.holders.as_ref().is_some_and(|holders| holders.outlive_service())
        && server.sessions.values().any(|session| session.is_held() && !session.exited)
    {
        automatic_checkpoints.finish(&mut server);
        server.handover = true;
    }
    let handover = server.handover;
    if handover {
        if let Some(relaunch) = server.frontend_notice {
            // Tell local frontends before this server exits:
            // - Parked: they must close. Their files are replaced next, and a frontend
            //   that stayed would start the old server again.
            // - After an upgrade: they reopen as the new version.
            server.parked_frontends = notify_update(&mut clients, relaunch);
        }
        hand_over(&mut server, &runtime);
    } else {
        // A planned restart keeps every program; any other end loses them.
        automatic_checkpoints.finish(&mut server);
    }
    let holders = server.holders.take();
    // Held sessions marked detached stay running; every other one ends here.
    drop(server);
    if let Some(mut holders) = holders.filter(|_| !handover) {
        holders.goodbye(holder_proto::Goodbye::Shutdown);
    }
    if !handover {
        owner_state::clear(&descriptor);
    }
    let _ = fs::remove_file(descriptor);
    drop(private_listener);
    // The next owner binds the same endpoint after a planned restart.
    if !handover {
        let _ = fs::remove_file(runtime.join("agent-owner.json"));
        let _ = fs::remove_dir_all(runtime.join("files"));
        let _ = fs::remove_dir(runtime);
    }
    Ok(())
}

/// The identities a pane had when its checkpoint was saved, which a restore
/// asks to keep. Each is granted only while unused; see `Server::pane_identity`.
#[derive(Clone, Copy, Default)]
pub struct SavedIdentity {
    pub pane: Option<u64>,
    /// Only for a pane that opens a new tab.
    pub tab: Option<u64>,
    /// The largest ID in the checkpoint: new IDs start after it.
    pub through: Option<u64>,
}
impl SavedIdentity {
    /// Holder IDs fit in an unsigned 32-bit integer.
    const LIMIT: u64 = graffitty_protocol::pane_id::CHROMIUM_BASE;
    pub fn parse(value: &Value) -> Result<Self, Error> {
        let field = |name: &str| match value.get(name) {
            None | Some(Value::Null) => Ok(None),
            Some(saved) => saved.as_u64().map(Some).ok_or_else(|| Error::from(format!("Expected a saved ID in {name}"))),
        };
        Ok(Self { pane: field("id")?, tab: field("tab")?, through: field("through")? })
    }
    fn choose_chromium(saved: Option<u64>, through: Option<u64>, next: u64, unused: impl Fn(u64) -> bool) -> u64 {
        let base = graffitty_protocol::pane_id::CHROMIUM_BASE;
        let ordinal = |id: u64| id.checked_sub(base).filter(|n| (1..Self::LIMIT).contains(n));
        let first = next.saturating_sub(base).max(through.and_then(ordinal).map_or(1, |id| id + 1));
        base + Self::choose([saved.and_then(ordinal), None], first, |id| unused(base + id))
    }
    /// The first wanted identity, from 1 up, that nothing live has, else
    /// the next new one.
    fn choose(wanted: [Option<u64>; 2], next: u64, unused: impl Fn(u64) -> bool) -> u64 {
        if let Some(id) = wanted.into_iter().flatten().find(|id| (1..Self::LIMIT).contains(id) && unused(*id)) {
            return id;
        }
        let start = if (1..Self::LIMIT).contains(&next) { next } else { 1 };
        (start..Self::LIMIT).chain(1..start).find(|id| unused(*id)).unwrap_or(Self::LIMIT)
    }
}
#[cfg(test)]
mod saved_identity_tests {
    use super::SavedIdentity;
    use serde_json::json;

    #[test]
    fn a_saved_identity_is_kept_unless_something_live_has_it() {
        let live = [3, 7];
        let unused = |id: u64| !live.contains(&id);
        assert_eq!(SavedIdentity::choose([Some(5), None], 9, unused), 5);
        assert_eq!(SavedIdentity::choose([Some(40), None], 9, unused), 40, "IDs past the counter are kept too");
        assert_eq!(SavedIdentity::choose([Some(7), None], 9, unused), 9, "Restoring beside the original takes a new ID");
        assert_eq!(SavedIdentity::choose([None, None], 9, unused), 9);
        assert_eq!(SavedIdentity::choose([Some(u64::MAX), None], 9, unused), 9);
        assert_eq!(SavedIdentity::choose([Some(0), None], 9, unused), 9, "Pane IDs start at one");
        // A new tab prefers its saved ID, then its first pane's.
        assert_eq!(SavedIdentity::choose([Some(3), Some(5)], 9, unused), 5);
        assert_eq!(SavedIdentity::choose([Some(3), Some(7)], 9, unused), 9);
        assert_eq!(SavedIdentity::choose([Some(0), Some(0)], 9, unused), 9, "A layout tab is never zero");
    }
    #[test]
    fn exhausted_holder_counter_wraps_to_an_unused_id() {
        let limit = SavedIdentity::LIMIT;
        let unused = |id| ![1, limit - 1].contains(&id);
        for next in [limit - 1, limit, u64::MAX] {
            assert_eq!(SavedIdentity::choose([None, None], next, unused), 2);
        }
        assert_eq!(SavedIdentity::choose([None, None], limit, |_| true), 1);
    }

    #[test]
    fn conflicting_chromium_skips_free_saved_browsers() {
        let base = graffitty_protocol::pane_id::CHROMIUM_BASE;
        let through = Some(base + 2);
        let unused = |id| id != base + 1;
        assert_eq!(SavedIdentity::choose_chromium(Some(base + 1), through, base + 2, unused), base + 3);
        assert_eq!(SavedIdentity::choose_chromium(Some(base + 2), through, base + 4, unused), base + 2);
    }

    #[test]
    fn exhausted_chromium_counter_wraps_to_unused_browser_id() {
        let base = graffitty_protocol::pane_id::CHROMIUM_BASE;
        let unused = |id| ![base + 1, 2 * base - 1].contains(&id);
        for next in [2 * base - 1, 2 * base, u64::MAX] {
            assert_eq!(SavedIdentity::choose_chromium(None, None, next, unused), base + 2);
        }
        assert_eq!(SavedIdentity::choose_chromium(None, None, 2 * base, |_| true), base + 1);
    }

    #[test]
    fn saved_identities_are_optional_unsigned_numbers() {
        let saved = SavedIdentity::parse(&json!({"id":4,"tab":2,"through":9})).unwrap();
        assert_eq!((saved.pane, saved.tab, saved.through), (Some(4), Some(2), Some(9)));
        let saved = SavedIdentity::parse(&json!({"tab":null})).unwrap();
        assert_eq!((saved.pane, saved.tab), (None, None));
        assert!(SavedIdentity::parse(&json!({"id":"t4"})).is_err());
        assert!(SavedIdentity::parse(&json!({"id":-1})).is_err());
    }
}

impl Server {
    fn saved_agent_attention(&self) -> HashMap<u64, graph::AttentionState> {
        self.sessions.values().filter(|session| session.is_held() && !session.exited)
            .filter_map(|session| self.graphs.get(&session.workspace)?.attention_state(session.id)
                .map(|state| (session.id, state))).collect()
    }

    fn saved_transcripts(&self) -> HashMap<u64, owner_state::Transcript> {
        self.sessions.values().filter(|s| s.is_held() && !s.exited).filter_map(|session| {
            let node = self.graphs.get(&session.workspace)?.nodes.get(&pane_address(session.id))?;
            let previous = self.saved_owner.as_ref().and_then(|state| state.transcripts.get(&session.id));
            owner_state::Transcript::capture(node, previous).map(|record| (session.id, record))
        }).collect()
    }

    fn saved_codex_deliveries(&self) -> Vec<native_delivery::Saved> {
        native_delivery::save(&self.native_pending, &self.graphs, self.workers.codex_adds())
    }

    fn saved_wiring(&mut self) -> HashMap<String, std::sync::Arc<Value>> {
        self.graphs.iter_mut().filter_map(|(workspace, graph)|
            graph.owner_wiring().map(|saved| (workspace.clone(), saved))).collect()
    }

    fn saved_pending_graph(&self) -> HashMap<String, std::collections::BTreeMap<String, Vec<Value>>> {
        self.graphs.iter().filter_map(|(workspace, graph)| {
            let queues: std::collections::BTreeMap<_, _> = graph.queues.iter().filter_map(|(target, queue)| {
                let pending: Vec<_> = queue.iter().filter(|event| {
                    event["event_id"].as_str().is_some_and(|id| graph.awaiting_delivery(id)) && graph.allowed(event)
                }).cloned().collect();
                (!pending.is_empty()).then(|| (target.clone(), pending))
            }).collect();
            (!queues.is_empty()).then(|| (workspace.clone(), queues))
        }).collect()
    }

    fn owner_snapshot(&mut self) -> owner_state::OwnerState {
        let mut state = owner_state::OwnerState::new(&self.epoch, &self.owner_runtime, self.next, self.next_chromium, &self.tab_titles);
        state.extra.clone_from(&self.owner_extra);
        state.workspaces = self.workspaces.clone();
        state.filetrees = self.filetrees.saved();
        state.last_viewed = self.last_viewed.clone();
        state.agent_attention = self.saved_agent_attention();
        state.activity_revision = self.activity_clock.current();
        state.catalog_revision = self.catalog_revision;
        state.wiring = self.saved_wiring();
        state.codex_deliveries = self.saved_codex_deliveries();
        state.transcripts = self.saved_transcripts();
        state.sessions = self.sessions.values().filter(|s| s.is_held() && !s.exited).map(Session::saved).collect();
        state
    }

    fn finish_owner_write(&mut self, wait: bool) -> Result<(), Error> {
        let (state, result) = if wait {
            self.owner_writer.completed.recv()?
        } else {
            match self.owner_writer.completed.try_recv() {
                Ok(done) => done,
                Err(mpsc::TryRecvError::Empty) => return Ok(()),
                Err(e) => return Err(e.into()),
            }
        };
        self.owner_writer.busy = false;

        match result {
            Ok(()) => {
                self.saved_owner = Some(state);
                self.storage.recovery = None;
                Ok(())
            }
            Err(error) => {
                if let Some(fault) = graffitty_protocol::storage::StorageFault::from_error(&error) {
                    self.storage.recovery = Some(fault);
                }
                Err(error.into())
            }
        }
    }

    fn poll_owner_writer(&mut self) -> Result<(), Error> {
        if self.owner_writer.busy {
            if let Err(e) = self.finish_owner_write(false) {
                if graffitty_protocol::storage::StorageFault::from_error(e.as_ref()).is_none() { return Err(e); }
            }
        }
        if !self.owner_writer.busy && std::mem::take(&mut self.owner_writer.changed) {
            self.queue_owner_state()?;
        }
        Ok(())
    }

    fn queue_owner_state(&mut self) -> Result<(), Error> {
        if self.holders.is_none() { return Ok(()); }
        if self.owner_writer.busy {
            self.owner_writer.changed = true;
            return Ok(());
        }
        let state = self.owner_snapshot();
        if self.saved_owner.as_ref() != Some(&state) || self.storage.recovery.is_some() {
            self.owner_writer.submit(state)?;
        }
        Ok(())
    }

    fn commit_result(&mut self, reply: &Value) -> Result<(), Error> {
        self.save_owner_state().map_err(|error| {
            if let Some(fault) = graffitty_protocol::storage::StorageFault::from_error(error.as_ref()) {
                return Box::new(DispatchError(json!({"code":"recovery_save_failed","message":error.to_string(),
                    "storage":fault,"applied":true,"result":reply}))) as Error;
            }
            error
        })
    }

    fn commit_api_reply(&mut self, method: Option<&str>, reply: api::Reply) -> Result<api::Reply, Error> {
        // Input delivery and inspection do not mutate the recovery registry.
        if method.is_some_and(terminal_api::handles)
            || matches!(method, Some("session.list" | "session.capture" | "pane.list")) {
            return Ok(reply);
        }
        match &reply {
            api::Reply::Ready(value) => self.commit_result(&value["result"])?,
            api::Reply::Pending(_) => self.save_owner_state()?,
        }
        Ok(reply)
    }

    fn save_owner_state(&mut self) -> Result<(), Error> {
        if self.holders.is_none() { return Ok(()); }
        if self.owner_writer.busy {
            if let Err(e) = self.finish_owner_write(true) {
                if graffitty_protocol::storage::StorageFault::from_error(e.as_ref()).is_none() { return Err(e); }
            }
        }
        self.owner_writer.changed = false;
        let state = self.owner_snapshot();
        if self.saved_owner.as_ref() == Some(&state) && self.storage.recovery.is_none() { return Ok(()); }
        // Persist even an empty registry: deletion errors must not silently
        // leave stale metadata behind after the last pane closes.
        self.owner_writer.submit(state)?;
        self.finish_owner_write(true)
    }
}

/// Planned restart: the holder keeps every program; we save each screen exactly.
fn hand_over(server: &mut Server, runtime: &std::path::Path) {
    if let Some(holders) = server.holders.as_mut() {
        // After the goodbye the holder sends nothing more: every output it
        // forwarded is queued for its session and lands in the saved screen.
        holders.goodbye(if server.park { holder_proto::Goodbye::Park } else { holder_proto::Goodbye::Handover });
    }
    let mut state = owner_state::OwnerState::new(&server.epoch, runtime, server.next, server.next_chromium, &server.tab_titles);
    state.extra.clone_from(&server.owner_extra);
    state.workspaces = server.workspaces.clone();
    state.filetrees = server.filetrees.saved();
    for browser in server.chromiums.values_mut() {
        browser.poll();
        if browser.state["closed"] != true {
            state.chromiums.push(browser.handover());
        }
    }
    state.last_viewed = server.last_viewed.clone();
    for session in server.sessions.values_mut().filter(|s| s.is_held() && !s.exited) {
        match session.handover_screen() {
            Ok(screen) => {
                if let Err(error) = owner_state::save_screen(&server.descriptor, session.id, &screen) {
                    eprintln!("[holder] cannot save screen %{}: {error}", session.id);
                }
            }
            Err(error) => eprintln!("[holder] cannot capture screen %{}: {error}", session.id),
        }
        state.sessions.push(session.saved());
        if std::mem::take(&mut session.program_status_changed) {
            let status = session.program_status.status.as_ref().map(|status| json!(status));
            if let Some(graph) = server.graphs.get_mut(&session.workspace) {
                graph.observe_program_status(session.id, status.as_ref());
            }
        }
        session.detached = true;
    }
    state.agent_attention = server.saved_agent_attention();
    state.activity_revision = server.activity_clock.current();
    state.catalog_revision = server.catalog_revision;
    state.wiring = server.saved_wiring();
    state.codex_deliveries = server.saved_codex_deliveries();
    state.pending_graph = server.saved_pending_graph();
    state.transcripts = server.saved_transcripts();
    if let Err(error) = owner_state::save(&server.descriptor, &state) {
        eprintln!("[holder] cannot save owner state: {error}");
    }
    if server.park {
        let parked = json!({
            "command": server.holders.as_ref().map(|holders| holders.restart_command()),
            "terminals": state.sessions.len(),
            "frontends": server.parked_frontends,
        });
        if let Err(error) = owner_state::save_parked(&server.descriptor, &parked) {
            eprintln!("[holder] cannot record the parked server: {error}");
        }
    }
}

/// Tells every local frontend about an upgrade and waits a moment for them to
/// disconnect. Returns their process ids, on platforms that report them.
fn notify_update(clients: &mut [Client], relaunch: bool) -> Vec<u32> {
    let mut processes = Vec::new();
    for client in clients.iter_mut().filter(|c| c.authenticated && c.socket.is_local()) {
        if send(client, json!({"type":"update","relaunch":relaunch})).is_ok() {
            let _ = client.socket.flush();
        }
        if let connection::Connection::Local(peer) = &client.socket
            && let Some(pid) = peer.local_peer_pid()
        {
            processes.push(pid);
        }
    }
    // Wait while they are still connected. A frontend that only saw the
    // connection close would reconnect and start the old server again.
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut waiting: Vec<&mut Client> = clients.iter_mut().filter(|c| c.authenticated && c.socket.is_local()).collect();
    while !waiting.is_empty() && Instant::now() < deadline {
        waiting.retain_mut(|client| {
            let _ = client.socket.flush();
            loop {
                match client.socket.read() {
                    Ok(_) => {}
                    Err(tungstenite::Error::Io(error)) if error.kind() == std::io::ErrorKind::WouldBlock => return true,
                    Err(_) => return false,
                }
            }
        });
        std::thread::sleep(Duration::from_millis(5));
    }
    processes
}

/// Whether saved owner metadata still names at least one live pane to adopt.
fn adoptable_owner_state(
    state: &owner_state::OwnerState,
    adopted: &[holder_link::Adopted],
) -> bool {
    // A detached browser can be the only remaining pane.
    !state.chromiums.is_empty()
        || adopted.iter().any(|a| state.sessions.iter().any(|s| s.id == u64::from(a.terminal.id)))
}

/// Adopt the terminals held for the previous owner, as `create` registers new ones.
fn owner_state_adopt(server: &mut Server, adopted: Vec<holder_link::Adopted>, previous: Option<owner_state::OwnerState>) {
    let Some(previous) = previous else {
        adopted.into_iter().for_each(holder_link::Holders::discard);
        return;
    };
    server.activity_clock.resume_after(previous.activity_revision.max(previous.catalog_revision));
    server.catalog_revision = previous.catalog_revision;
    server.next = server.next.max(previous.next);
    server.next_chromium = server.next_chromium.max(previous.next_chromium);
    server.owner_extra = previous.extra;
    server.tab_titles = previous.tab_titles.clone();
    server.workspaces = previous.workspaces.clone();
    server.last_viewed = previous.last_viewed.clone();
    let mut workspaces = HashSet::new();
    let mut handed_over = HashSet::new();
    for adopted in adopted {
        let id = u64::from(adopted.terminal.id);
        let live_handover = adopted.previous == "handover";
        let Some(saved) = previous.sessions.iter().find(|s| s.id == id) else {
            holder_link::Holders::discard(adopted);
            continue;
        };
        let screen = (adopted.previous == "handover").then(|| owner_state::take_screen(&server.descriptor, id)).flatten();
        let session = match Session::adopt(saved, adopted, server.fonts.metrics(saved.font_size), screen) {
            Ok(session) => session,
            Err(error) => {
                eprintln!("[holder] cannot adopt terminal %{id}: {error}");
                continue;
            }
        };
        let graph = server.graphs
            .entry(session.workspace.clone())
            .or_insert_with(|| graph::Graph::with_activity_clock(server.settings.nodes.clone(), server.activity_clock.clone()));
        graph.add(id, session.title());
        if let Some(state) = previous.agent_attention.get(&id) {
            if let Err(error) = graph.restore_attention_state(id, state) {
                eprintln!("[holder] cannot restore attention for %{id}: {error}");
            }
        }
        if let Some(record) = previous.transcripts.get(&id) {
            record.restore(graph.nodes.get_mut(&pane_address(id)).unwrap());
        }
        let status = session.program_status.status.as_ref().map(|status| json!(status));
        graph.observe_program_status(id, status.as_ref());
        if let Some(pid) = session.pid() {
            server.resources.register(id, pid, Duration::from_secs(1), true);
        }
        server.workspaces.insert(session.workspace.clone());
        server.workspace_incarnations.entry(session.workspace.clone()).or_insert(server.workspaces.info(&session.workspace).id.0);
        workspaces.insert(session.workspace.clone());
        server.sessions.insert(id, session);
        if live_handover { handed_over.insert(pane_address(id)); }
        server.started_session = true;
    }
    for (workspace, saved) in previous.wiring {
        let mut saved = std::sync::Arc::unwrap_or_clone(saved);
        let Some(graph) = server.graphs.get_mut(&workspace) else { continue };
        // A holder can disappear before adoption. Restore only links whose
        // endpoints the new owner actually adopted in this workspace.
        let ids: HashMap<_, _> = graph.nodes.keys().map(|key| (key.clone(), key.clone())).collect();
        let mut connected = HashSet::new();
        if let Some(edges) = saved["edges"].as_array_mut() {
            edges.retain(|edge| {
                let Some((from, to)) = edge["from"].as_str().zip(edge["to"].as_str()) else { return false };
                if !ids.contains_key(from) || !ids.contains_key(to) { return false; }
                connected.insert(from.to_owned());
                connected.insert(to.to_owned());
                true
            });
        }
        if let Some(nodes) = saved["nodes"].as_array_mut() {
            nodes.retain(|n| n["node"].as_str().is_some_and(|key| connected.contains(key)));
        }
        if let Err(error) = graph.restore_checkpoint(&saved, &ids) {
            eprintln!("[holder] cannot restore connections in {workspace}: {error}");
        }
    }
    native_delivery::restore(&mut server.native_pending, &mut server.graphs, previous.codex_deliveries);
    for (workspace, queues) in previous.pending_graph {
        let Some(graph) = server.graphs.get_mut(&workspace) else { continue };
        owner_state::restore_pending(graph, queues, &handed_over);
    }
    // Restore the entire membership before either filetree adoption or
    // layout reconciliation can discard a missing Chromium reference.
    let mut browsers = previous.chromiums;
    // Detached windows must copy a shared template before its original
    // browser takes the persistent profile lock.
    browsers.sort_by_key(chromium::Handover::uses_persistent_profile);
    let browser_owners: HashSet<_> = browsers.iter().map(|b| (b.workspace.clone(), b.id)).collect();
    for mut browser in browsers {
        let id = browser.id;
        let name = browser.workspace.clone();
        if !server.workspaces.contains(&name) || server.chromiums.contains_key(&id)
            || id <= graffitty_protocol::pane_id::CHROMIUM_BASE || id >= server.next_chromium {
            continue;
        }
        if !server.sessions.get(&browser.owner).is_some_and(|s| s.workspace == name)
            && !browser_owners.contains(&(name.clone(), browser.owner)) {
            browser.owner = id;
        }
        let pane = browser.reopen(&server.settings.chromium, server.resources.clone());
        server.chromiums.insert(id, pane);
        server.workspace_incarnations.entry(name.clone()).or_insert(server.workspaces.info(&name).id.0);
        workspaces.insert(name);
        server.started_session = true;
    }
    filetree::adopt(server, previous.filetrees);
    for workspace in workspaces {
        if let Err(error) = workspace::sync(server, &workspace) {
            eprintln!("[holder] cannot restore workspace {workspace}: {error}");
        }
    }
    server.lifecycle_dirty = true;
    if let Err(error) = server.retire_empty_workspaces() {
        eprintln!("[holder] cannot retire empty workspaces: {error}");
    }
    if server.last_viewed.as_deref().is_some_and(|key| !server.workspaces.contains(key)) {
        server.last_viewed = None;
    }
    eprintln!("[holder] adopted {} terminal(s) from the previous server", server.sessions.len());
}

#[cfg(test)]
mod browser_handover_tests {
    use super::*;
    use graffitty_protocol::pane_id::CHROMIUM_BASE;
    use graffitty_workspace_core::{state::Edit, tiling::{Side, Window}};

    fn test_server(dir: &std::path::Path, descriptor: &std::path::Path, epoch: &str) -> Server {
        let mut settings = settings::Settings::default();
        // Force deterministic `Handover::reopen` fallback without spawning CEF.
        settings.chromium.sessions_directory = String::new();
        let auth_config = auth::Config::default();
        let auth = auth::Server::new(auth_config.clone(), "test-token").unwrap();
        let workspace_state = workspace::Store::new(descriptor, epoch).unwrap();
        let resources = Arc::new(terminal_resource_monitor::Service::new().unwrap());
        let owner_writer = owner_state::Writer::new(descriptor.to_path_buf()).unwrap();
        let workers = workers::Workers::new(dir, settings.workers.clone(), |_| Value::Null).unwrap();
        let fonts = fonts::Fonts::load(&settings.terminal.font, dir).unwrap();
        Server {
            workspace_state,
            frontend: Default::default(),
            viewer_workspaces: HashMap::new(),
            size_claims: Default::default(),
            auth,
            auth_config,
            local_token: String::new(),
            remote_token: String::new(),
            remote_listener: None,
            ssh_listener: None,
            ssh_idle_since: None,
            remote_error: None,
            datagrams: Default::default(),
            network_generation: 0,
            pending_handshakes: Default::default(),
            descriptor: descriptor.to_path_buf(),
            auth_path: descriptor.with_file_name("auth.json"),
            resources,
            system_monitor: terminal_resource_monitor::SystemMonitor::new(Duration::from_secs(5)).unwrap(),
            sessions: BTreeMap::new(),
            tab_titles: HashMap::new(),
            retired_tabs: Default::default(),
            activity_clock: graph::ActivityClock::default(),
            graphs: HashMap::new(),
            wire_keys: HashMap::new(),
            chromiums: BTreeMap::new(),
            filetrees: filetree::Filetrees::default(),
            dictation: dictation::Service::default(),
            uploads: Default::default(),
            chromium_ticket: 0,
            retired_chromiums: vec![],
            closed_chromiums: Default::default(),
            workers,
            scan_at: Instant::now(),
            app_scan_at: Instant::now(),
            app_groups: HashMap::new(),
            foreground_apps: HashMap::new(),
            native_pending: HashMap::new(),
            codex_retry_after: HashMap::new(),
            completions: agent_completion::Completions::default(),
            agent_contexts: HashMap::new(),
            pane_claims: Default::default(),
            checkpoint_lifecycle: Default::default(),
            holders: None,
            handover: false,
            park: false,
            frontend_notice: None,
            parked_frontends: Vec::new(),
            closing: false,
            owner_runtime: dir.to_path_buf(),
            storage: Default::default(),
            owner_writer,
            saved_owner: None,
            owner_extra: Default::default(),
            last_viewed: None,
            endpoint: String::new(),
            cli: String::new(),
            workspaces: session_registry::Registry::default(),
            session_name_cache: Default::default(),
            agent_title_cache: Default::default(),
            pane_catalog_titles: Default::default(),
            pending_wires: HashMap::new(),
            started_session: false,
            lifecycle_dirty: false,
            workspace_incarnations: HashMap::new(),
            next: 1,
            next_chromium: CHROMIUM_BASE + 1,
            shell: String::new(),
            recent_font_size: None,
            fonts,
            settings,
            epoch: epoch.into(),
            catalog_revision: 0,
            catalog_snapshot: Value::Null,
            catalog_due: None,
        }
    }

    #[test]
    fn owner_state_adopt_preserves_tiled_and_stashed_browsers_with_terminal() {
        let dir = tempfile::tempdir().unwrap();
        let descriptor = dir.path().join("server.json");
        let epoch = "handover-epoch";
        let mut state = owner_state::OwnerState::new(epoch, dir.path(), 2, CHROMIUM_BASE + 3, &HashMap::new());
        state.workspaces.insert("main".into());
        state.chromiums = vec![
            chromium::Handover::test_handover(CHROMIUM_BASE + 1, 1, "main", 7, chromium::Profile::Temporary),
            chromium::Handover::test_handover(
                CHROMIUM_BASE + 2,
                CHROMIUM_BASE + 2,
                "main",
                7,
                chromium::Profile::Temporary,
            ),
            // Out of next_chromium range: must be ignored during adoption.
            chromium::Handover::test_handover(CHROMIUM_BASE + 3, 1, "main", 7, chromium::Profile::Temporary),
        ];

        let mut store = workspace::Store::new(&descriptor, epoch).unwrap();
        let window = |key: &str| (7, Window::new(key, [0., 0., 500., 400.]));
        store.sync("main", &[window("t1"), window("c1"), window("c2")]).unwrap();
        let current = store.snapshot("main");
        let mut layout = current.layout.tabs[&7].clone();
        layout.enabled = true;
        let area = [0., 0., 2000., 1200.];
        layout.move_beside("c1", "t1", Side::Below, area).unwrap();
        layout.set_rect("c2", Some([2500., -300.]), Some([600., 520.]), area).unwrap();
        layout.focused = "c2".into();
        let saved = store.edit("main", current.revision, Edit::Tab { tab: 7, layout, settings: None }).unwrap();
        owner_state::save(&descriptor, &state).unwrap();

        let previous = owner_state::load(&descriptor).filter(|s| adoptable_owner_state(s, &[]));
        assert!(previous.is_some());

        let mut server = test_server(dir.path(), &descriptor, epoch);
        let shell = if cfg!(windows) { "cmd.exe" } else { "/bin/sh" };
        let terminal = Session::new(1, 7, "main", shell, "private", "capability", "graffitty", None, None).unwrap();
        server.sessions.insert(1, terminal);

        owner_state_adopt(&mut server, Vec::new(), previous);

        assert_eq!(server.chromiums.keys().copied().collect::<Vec<_>>(), [CHROMIUM_BASE + 1, CHROMIUM_BASE + 2]);
        assert_eq!(server.chromiums[&(CHROMIUM_BASE + 1)].owner, 1);
        assert_eq!(server.chromiums[&(CHROMIUM_BASE + 2)].owner, CHROMIUM_BASE + 2);
        assert!(server.started_session);
        assert_eq!(server.workspace_state.snapshot("main"), saved);
    }

    #[test]
    fn owner_state_adopt_preserves_browser_only_workspace_and_detaches_dead_owner() {
        let dir = tempfile::tempdir().unwrap();
        let descriptor = dir.path().join("server.json");
        let epoch = "browser-only-epoch";
        let empty = owner_state::OwnerState::new(epoch, dir.path(), 1, CHROMIUM_BASE + 1, &HashMap::new());
        assert!(!adoptable_owner_state(&empty, &[]));

        let mut state = owner_state::OwnerState::new(epoch, dir.path(), 2, CHROMIUM_BASE + 3, &HashMap::new());
        state.workspaces.insert("main".into());
        state.chromiums = vec![
            chromium::Handover::test_handover(
                CHROMIUM_BASE + 1,
                99,
                "main",
                7,
                chromium::Profile::Persistent(dir.path().join("profile")),
            ),
            chromium::Handover::test_handover(
                CHROMIUM_BASE + 2,
                CHROMIUM_BASE + 2,
                "main",
                7,
                chromium::Profile::Temporary,
            ),
        ];

        let mut store = workspace::Store::new(&descriptor, epoch).unwrap();
        let window = |key: &str| (7, Window::new(key, [0., 0., 500., 400.]));
        store.sync("main", &[window("c1"), window("c2")]).unwrap();
        let current = store.snapshot("main");
        let mut layout = current.layout.tabs[&7].clone();
        layout.enabled = true;
        let area = [0., 0., 2000., 1200.];
        layout.set_rect("c2", Some([2500., -300.]), Some([600., 520.]), area).unwrap();
        layout.focused = "c2".into();
        let saved = store.edit("main", current.revision, Edit::Tab { tab: 7, layout, settings: None }).unwrap();
        owner_state::save(&descriptor, &state).unwrap();

        let previous = owner_state::load(&descriptor).filter(|s| adoptable_owner_state(s, &[]));
        assert!(previous.is_some());

        let mut server = test_server(dir.path(), &descriptor, epoch);
        owner_state_adopt(&mut server, Vec::new(), previous);

        assert_eq!(server.chromiums.keys().copied().collect::<Vec<_>>(), [CHROMIUM_BASE + 1, CHROMIUM_BASE + 2]);
        assert_eq!(server.chromiums[&(CHROMIUM_BASE + 1)].owner, CHROMIUM_BASE + 1);
        assert_eq!(server.chromiums[&(CHROMIUM_BASE + 2)].owner, CHROMIUM_BASE + 2);
        assert_eq!(server.chromiums[&(CHROMIUM_BASE + 1)].state["restartable"], true);
        assert!(server.started_session);
        assert_eq!(server.workspace_state.snapshot("main"), saved);
    }

    #[test]
    fn client_api_enforces_capability_and_ownership_and_delivers_pty_input() {
        let dir = tempfile::tempdir().unwrap();
        let descriptor = dir.path().join("server.json");
        let mut server = test_server(dir.path(), &descriptor, "client-smoke-epoch");
        server.workspaces.insert("main".into());
        let shell = if cfg!(windows) { "cmd.exe" } else { "/bin/sh" };
        let source = Session::new(1, 7, "main", shell, "private", "source-token", "graffitty", None, None).unwrap();
        let foreign = Session::new(2, 8, "main", shell, "private", "foreign-token", "graffitty", None, None).unwrap();
        server.sessions.insert(1, source);
        server.sessions.insert(2, foreign);
        let foreign_browser = chromium::Handover::test_handover(
            CHROMIUM_BASE + 1,
            2,
            "main",
            8,
            chromium::Profile::Temporary,
        )
        .reopen(&server.settings.chromium, server.resources.clone());
        server.chromiums.insert(CHROMIUM_BASE + 1, foreign_browser);

        let ready = |reply: api::Reply| match reply {
            api::Reply::Ready(value) => value,
            api::Reply::Pending(_) => panic!("expected immediate reply"),
        };

        // Invalid capabilities are denied before parameter or target execution.
        let bad_identify = ready(server.api(json!({
            "version": 1, "token": "wrong", "method": "identify", "params": {}
        })));
        assert_eq!(bad_identify["error"]["code"], "unauthorized");
        let bad_demo = ready(server.api(json!({
            "version": 1,
            "token": "invalid-test-token",
            "method": "internal.terminal.demo_type",
            "params": {"text": "bad", "interval_ms": 0}
        })));
        assert_eq!(bad_demo["error"]["code"], "unauthorized");

        // Cross-tab Chromium access and cross-tab demo_type are forbidden.
        let cross_snapshot = ready(server.api(json!({
            "version": 1,
            "token": "source-token",
            "method": "chromium.snapshot",
            "params": {"chromium": "c1"}
        })));
        assert_eq!(cross_snapshot["error"]["code"], "forbidden");
        let cross_close = ready(server.api(json!({
            "version": 1,
            "token": "source-token",
            "method": "chromium.close",
            "params": {"chromium": "c1"}
        })));
        assert_eq!(cross_close["error"]["code"], "forbidden");
        let cross_demo = ready(server.api(json!({
            "version": 1,
            "token": "source-token",
            "method": "internal.terminal.demo_type",
            "params": {"text": "bad", "tab_id": 1001}
        })));
        assert_eq!(cross_demo["error"]["code"], "forbidden");

        #[cfg(unix)]
        {
            let run_input = |server: &mut Server, method: &str, params: Value| -> Value {
                let receiver = match server.api(json!({
                    "version": 1, "token": "source-token", "method": method, "params": params
                })) {
                    api::Reply::Pending(rx) => rx,
                    api::Reply::Ready(other) => panic!("expected pending input reply for {method}: {other}"),
                };
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
                loop {
                    server.sessions.get_mut(&1).unwrap().poll();
                    if let Some(reply) = api::completed(&receiver) {
                        return reply;
                    }
                    assert!(std::time::Instant::now() < deadline, "{method} did not complete");
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
            };

            for key in ["Ctrl+e", "Ctrl+u"] {
                let reply = run_input(&mut server, "terminal.press", json!({"key": key}));
                assert_eq!(reply["result"]["keys_sent"], 1, "{key}: {reply}");
            }
            let command = "printf '%s%s\\n' 'TERMINAL_' 'CLIENT_OK'";
            let typed = run_input(
                &mut server,
                "internal.terminal.demo_type",
                json!({"text": command, "interval_ms": 0}),
            );
            assert_eq!(typed["result"]["keys_sent"], command.len(), "{typed}");
            let enter = run_input(&mut server, "terminal.press", json!({"key": "Enter"}));
            assert_eq!(enter["result"]["keys_sent"], 1, "{enter}");

            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            let mut text = String::new();
            while std::time::Instant::now() < deadline {
                server.sessions.get_mut(&1).unwrap().poll();
                let captured = ready(server.api(json!({
                    "version": 1,
                    "token": "source-token",
                    "method": "terminal.get_text",
                    "params": {"scrollback": false}
                })));
                text = captured["result"]["text"].as_str().unwrap_or("").to_owned();
                if text.contains("TERMINAL_CLIENT_OK") {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            assert!(
                text.contains("TERMINAL_CLIENT_OK"),
                "CLI key/text delivery must execute in the retained shell: {text:?}"
            );
        }

        // Closing private Chromium from its owner drains the server table.
        let closed = ready(server.api(json!({
            "version": 1,
            "token": "foreign-token",
            "method": "chromium.close",
            "params": {"chromium": "c1"}
        })));
        assert_eq!(closed["result"]["closed"], "c1");
        assert!(server.chromiums.is_empty());
    }

    /// The world is local to each client: server `topology` and
    /// `client_topology` payloads emit neither `tabs[*].plugin` nor
    /// `workspace_state.tabs[*].world` across multi-tab workspaces.
    #[test]
    fn server_topology_omits_tab_plugin_and_workspace_state_world() {
        let dir = tempfile::tempdir().unwrap();
        let descriptor = dir.path().join("server.json");
        let mut server = test_server(dir.path(), &descriptor, "world-local-epoch");
        server.workspaces.insert("main".into());
        let shell = if cfg!(windows) { "cmd.exe" } else { "/bin/sh" };
        for id in 1..=4u64 {
            let session = Session::new(
                id,
                id,
                "main",
                shell,
                "private",
                &format!("world-local-token-{id}"),
                "graffitty",
                None,
                None,
            )
            .unwrap();
            server.sessions.insert(id, session);
        }

        for topology in [
            server.topology("main", false),
            server.topology("main", true),
            server.client_topology("main", 1),
        ] {
            let tabs = topology["tabs"].as_array().unwrap();
            assert_eq!(tabs.len(), 4);
            for tab in tabs {
                assert!(tab.get("plugin").is_none(), "server topology tab must omit plugin: {tab}");
                assert!(tab.get("world").is_none(), "server topology tab must omit world: {tab}");
            }
            let ws_tabs = topology["workspace_state"]["tabs"].as_object().unwrap();
            assert_eq!(ws_tabs.len(), 4);
            for settings in ws_tabs.values() {
                assert!(
                    settings.get("world").is_none(),
                    "workspace_state tab settings must omit world: {settings}"
                );
                assert!(
                    settings.get("plugin").is_none(),
                    "workspace_state tab settings must omit plugin: {settings}"
                );
            }
        }
    }

    #[test]
    fn tab_title_position_follows_reordered_tabs_without_a_window() {
        let dir = tempfile::tempdir().unwrap();
        let descriptor = dir.path().join("server.json");
        let mut server = test_server(dir.path(), &descriptor, "tab-position-epoch");
        server.workspaces.insert("main".into());
        let shell = if cfg!(windows) { "cmd.exe" } else { "/bin/sh" };
        for id in 1..=2u64 {
            let session = Session::new(id, id, "main", shell, "private", &format!("tab-position-{id}"), "graffitty", None, None).unwrap();
            server.sessions.insert(id, session);
        }
        workspace::sync(&mut server, "main").unwrap();
        let revision = server.workspace_state.revision("main");
        server.workspace_state.edit("main", revision, Edit::Reorder { tabs: vec![2, 1] }).unwrap();

        let renamed = server.dispatch(1, "tab.set_title", &json!({"position": 1, "title": "First"})).unwrap();
        assert_eq!(renamed["id"], 2);
        assert_eq!(server.tab_titles.get(&2).map(String::as_str), Some("First"));
        assert!(!server.tab_titles.contains_key(&1));
        for (target, id) in [(":1", 2), ("@1", 1)] {
            let reply = server.dispatch(1, "tab.set_title", &json!({"target": target, "title": "Renamed"})).unwrap();
            assert_eq!(reply["id"], id);
        }
        for position in [0, 3] {
            assert!(server.dispatch(1, "tab.set_title", &json!({"position": position, "title": "None"})).is_err());
        }
    }

    #[test]
    fn graph_read_keeps_characters_whole_across_chunks() {
        let dir = tempfile::tempdir().unwrap();
        let descriptor = dir.path().join("server.json");
        let mut server = test_server(dir.path(), &descriptor, "graph-read-epoch");
        server.workspaces.insert("main".into());
        let shell = if cfg!(windows) { "cmd.exe" } else { "/bin/sh" };
        let session = Session::new(1, 1, "main", shell, "private", "graph-read", "graffitty", None, None).unwrap();
        server.sessions.insert(1, session);
        let path = dir.path().join("transcript.jsonl");
        let mut graph = graph::Graph::default();
        graph.nodes.insert("t1".into(), json!({"provider": "codex", "session_id": "test", "transcript_path": path}));
        server.graphs.insert("main".into(), graph);
        let read = |server: &mut Server, offset: u64| {
            server.dispatch(1, "graph.read", &json!({"node": "t1", "offset": offset})).unwrap()
        };

        const CHUNK: usize = 512 * 1024;
        for (character, before) in [("한", 1), ("한", 2), ("🙂", 1), ("🙂", 2), ("🙂", 3)] {
            let start = CHUNK - before;
            let text = format!("{}{character}end", "a".repeat(start));
            fs::write(&path, &text).unwrap();
            let first = read(&mut server, 0);
            assert_eq!(first["next_offset"], start);
            let second = read(&mut server, start as u64);
            assert_eq!(second["next_offset"], text.len());
            assert_eq!(format!("{}{}", first["text"].as_str().unwrap(), second["text"].as_str().unwrap()), text);
        }

        // Invalid bytes are still replaced, so a damaged transcript cannot stall reads.
        fs::write(&path, b"a\xffb\xff").unwrap();
        let damaged = read(&mut server, 0);
        assert_eq!(damaged["text"], "a\u{fffd}b\u{fffd}");
        assert_eq!(damaged["next_offset"], 4);

        // A character still being written waits for its remaining bytes.
        fs::write(&path, b"a\xed\x95").unwrap();
        assert_eq!(read(&mut server, 0)["next_offset"], 1);
        fs::write(&path, "a한").unwrap();
        assert_eq!(read(&mut server, 1)["text"], "한");
    }

    #[test]
    fn terminal_pid_enforces_opt_in_details_tab_scope_and_target_validation() {
        let dir = tempfile::tempdir().unwrap();
        let descriptor = dir.path().join("server.json");
        let mut server = test_server(dir.path(), &descriptor, "pid-scope-epoch");
        server.workspaces.insert("main".into());
        let shell = if cfg!(windows) { "cmd.exe" } else { "/bin/sh" };
        let t3 = Session::new(3, 7, "main", shell, "private", "t3-token", "graffitty", None, None).unwrap();
        let t3_pid = t3.pid();
        let t9 = Session::new(9, 9, "main", shell, "private", "t9-token", "graffitty", None, None).unwrap();
        server.sessions.insert(3, t3);
        server.sessions.insert(9, t9);
        let c3 = chromium::Handover::test_handover(
            CHROMIUM_BASE + 3,
            3,
            "main",
            7,
            chromium::Profile::Temporary,
        )
        .reopen(&server.settings.chromium, server.resources.clone());
        server.chromiums.insert(CHROMIUM_BASE + 3, c3);

        let call = |server: &mut Server, params: Value| match server.api(json!({
            "version": 1, "token": "t3-token", "method": "terminal.pid", "params": params
        })) {
            api::Reply::Ready(value) => value,
            api::Reply::Pending(_) => panic!("expected immediate terminal.pid reply"),
        };

        // Default lists this workspace's terminals (excluding Chromium) and omits `processes` (opt-in).
        let listed = call(&mut server, json!({}));
        let terminals = listed["result"]["terminals"].as_array().unwrap();
        assert_eq!(terminals.len(), 2);
        assert_eq!(terminals[0]["pane"], "t3");
        assert_eq!(terminals[1]["pane"], "t9");
        assert!(terminals[0].get("processes").is_none());

        // `details: true` includes process inventory and falls back to `unavailable` without samples.
        let detailed = call(&mut server, json!({"target": "t3", "details": true}));
        let row = &detailed["result"]["terminals"][0];
        assert_eq!(row["pane"], "t3");
        assert_eq!(row["root_pid"], json!(t3_pid));
        assert_eq!(row["status"], "unavailable");
        assert_eq!(row["processes"], json!([]));

        // Stable `@tab` filtering narrows to that tab's terminals.
        let by_tab = call(&mut server, json!({"target": "@9"}));
        let tab_terms = by_tab["result"]["terminals"].as_array().unwrap();
        assert_eq!(tab_terms.len(), 1);
        assert_eq!(tab_terms[0]["pane"], "t9");
        assert_eq!(tab_terms[0]["tab"], "@9");

        // Chromium targets, missing panes, and non-boolean `details` are rejected.
        assert_eq!(call(&mut server, json!({"target": "c3"}))["error"]["code"], "no_terminal");
        assert_eq!(call(&mut server, json!({"target": "t999"}))["error"]["code"], "invalid_target");
        assert_eq!(call(&mut server, json!({"details": "yes"}))["error"]["code"], "invalid_params");
    }

    fn local_client_pair(dir: &std::path::Path, name: &str, generation: u64) -> (Client, ipc::Peer) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        #[cfg(unix)]
        let path = dir.join(format!("{name}.sock"));
        #[cfg(windows)]
        let path = PathBuf::from(format!(
            r"\\.\pipe\graffitty-test-{name}-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let listener = ipc::bind(&path).unwrap();
        let peer = ipc::Peer::new(ipc::connect(&format!("ipc://{}", path.display())).unwrap());
        let accepted = ipc::Peer::new(ipc::accept(&listener).unwrap());
        let mut client = new_client(Connection::Local(accepted), generation);
        client.authenticated = true;
        (client, peer)
    }

    fn read_json_reply(client: &mut Client, peer: &mut ipc::Peer) -> Value {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let _ = client.socket.flush();
            match peer.read() {
                Ok(ipc::Packet::Text(bytes)) => return serde_json::from_slice(&bytes).unwrap(),
                Ok(ipc::Packet::Binary(_)) => panic!("expected text reply"),
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(Instant::now() < deadline, "timed out waiting for server reply");
                    thread::sleep(Duration::from_millis(1));
                }
                Err(error) => panic!("unexpected ipc read error: {error}"),
            }
        }
    }

    #[test]
    fn owner_state_adopt_retires_workspaces_without_adopted_panes() {
        let dir = tempfile::tempdir().unwrap();
        let descriptor = dir.path().join("server.json");
        let epoch = "orphan-workspace-epoch";
        let mut state = owner_state::OwnerState::new(epoch, dir.path(), 3, CHROMIUM_BASE + 2, &HashMap::new());
        state.workspaces.insert("orphan".into());
        state.workspaces.insert("live".into());
        state.last_viewed = Some("orphan".into());
        state.chromiums = vec![chromium::Handover::test_handover(
            CHROMIUM_BASE + 1,
            CHROMIUM_BASE + 1,
            "live",
            7,
            chromium::Profile::Temporary,
        )];

        let mut store = workspace::Store::new(&descriptor, epoch).unwrap();
        store.sync("orphan", &[(5, Window::new("c9", [0., 0., 500., 400.]))]).unwrap();
        store.sync("live", &[(7, Window::new("c1", [0., 0., 500., 400.]))]).unwrap();
        owner_state::save(&descriptor, &state).unwrap();

        let previous = owner_state::load(&descriptor).filter(|s| adoptable_owner_state(s, &[]));
        assert!(previous.is_some());

        let mut server = test_server(dir.path(), &descriptor, epoch);
        owner_state_adopt(&mut server, Vec::new(), previous);

        assert!(!server.workspaces.contains("orphan"));
        assert!(server.workspaces.contains("live"));
        assert!(!server.workspace_incarnations.contains_key("orphan"));
        assert!(server.workspace_incarnations.contains_key("live"));
        assert_eq!(server.last_viewed, None);
        assert!(server.workspace_state.snapshot("orphan").layout.tabs.is_empty());
        assert!(!server.workspace_state.snapshot("live").layout.tabs.is_empty());
        let reloaded = workspace::Store::new(&descriptor, epoch).unwrap();
        assert!(reloaded.snapshot("orphan").layout.tabs.is_empty());
        assert!(!reloaded.snapshot("live").layout.tabs.is_empty());
    }

    #[test]
    fn completed_api_connection_releases_viewer_and_size_claims() {
        let dir = tempfile::tempdir().unwrap();
        let mut server = test_server(dir.path(), &dir.path().join("server.json"), "api-close");
        let (mut client, _peer) = local_client_pair(dir.path(), "api-close", server.network_generation);
        let id = client.frontend_client;
        server.viewer_workspaces.insert(id, "main".into());
        assert!(server.frontend.register("main", id, 1));
        server.size_claims.claim("main", 1, id);
        assert!(!server.size_claims.can_resize_pane("main", 1, id + 1));

        server.disconnect_client(&mut client, None);
        assert!(!server.viewer_workspaces.contains_key(&id));
        assert!(!server.frontend.has_owner("main"));
        assert!(server.size_claims.can_resize_pane("main", 1, id + 1));
    }

    #[test]
    fn catalog_is_shared_until_the_deadline_or_a_request() {
        let dir = tempfile::tempdir().unwrap();
        let mut server = test_server(dir.path(), &dir.path().join("server.json"), "catalog");
        server.workspaces.insert("first".into());
        let (mut a, mut peer_a) = local_client_pair(dir.path(), "a", server.network_generation);
        let (mut b, mut peer_b) = local_client_pair(dir.path(), "b", server.network_generation);
        let start = Instant::now();
        let mut pace = TopologyPace::default();
        server.broadcast(&mut a, start, &mut pace).unwrap();
        let first = read_json_reply(&mut a, &mut peer_a);
        assert_eq!(first["type"], "session_list");
        assert_eq!(first["sessions"].as_array().unwrap().len(), 1);

        // Each description populates this cache, even when the revision stays the same.
        server.session_name_cache.borrow_mut().clear();
        server.handle(&mut a, json!({"type":"scene_ack","sequence":1}), None).unwrap();
        for ms in 0..50 {
            server.broadcast(&mut b, start + Duration::from_millis(ms), &mut pace).unwrap();
        }
        assert!(server.session_name_cache.borrow().is_empty());
        assert_eq!(read_json_reply(&mut b, &mut peer_b), first);

        server.workspaces.rename("first", Some("updated")).unwrap();
        let due = start + Duration::from_millis(50);
        server.broadcast(&mut b, due, &mut pace).unwrap();
        let changed = read_json_reply(&mut b, &mut peer_b);
        assert_eq!(changed["sessions"][0]["name"], "updated");
        assert_ne!(first["revision"], changed["revision"]);
        server.broadcast(&mut a, due, &mut pace).unwrap();
        assert_eq!(read_json_reply(&mut a, &mut peer_a), changed);

        server.workspaces.rename("first", Some("requested")).unwrap();
        server.handle(&mut a, json!({"type":"resource_subscription","enabled":false}), None).unwrap();
        server.broadcast(&mut a, due, &mut pace).unwrap();
        let requested = read_json_reply(&mut a, &mut peer_a);
        assert_eq!(requested["sessions"][0]["name"], "requested");

        server.workspaces.insert("second".into());
        server.broadcast(&mut a, due, &mut pace).unwrap();
        let expanded = read_json_reply(&mut a, &mut peer_a);
        assert_eq!(expanded["sessions"].as_array().unwrap().len(), 2);

        a.workspace = "first".into();
        a.workspace_incarnation = server.workspaces.info("first").id.0;
        server.workspace_incarnations.insert(a.workspace.clone(), a.workspace_incarnation);
        a.topology.compared([0, 0], start, due);
        server.handle(&mut a, json!({"type":"chromium_ack","session":1,"frame":1}), None).unwrap();
        assert!(a.topology.due([0, 0], due));
        assert!(server.catalog_due.is_some());

        server.handle(&mut a, json!({"type":"sync","request":1}), None).unwrap();
        assert_eq!(read_json_reply(&mut a, &mut peer_a), expanded);
        assert_eq!(read_json_reply(&mut a, &mut peer_a)["type"], "topology");
        assert_eq!(read_json_reply(&mut a, &mut peer_a)["type"], "ack");
    }

    #[test]
    fn catalog_rename_reaches_an_earlier_viewer_on_the_next_quiet_pass() {
        let dir = tempfile::tempdir().unwrap();
        let mut server = test_server(dir.path(), &dir.path().join("server.json"), "rename");
        server.workspaces.insert("first".into());
        let (mut a, mut peer_a) = local_client_pair(dir.path(), "a", server.network_generation);
        let (mut b, mut peer_b) = local_client_pair(dir.path(), "b", server.network_generation);
        let mut pace = TopologyPace::default();
        let pass = Instant::now();
        server.broadcast(&mut b, pass, &mut pace).unwrap();
        let before = read_json_reply(&mut b, &mut peer_b);

        let target = server.workspaces.id("first");
        server.handle(&mut a, json!({
            "type":"session_rename", "request":1, "name":target, "new_name":"renamed"
        }), None).unwrap();
        assert_eq!(read_json_reply(&mut a, &mut peer_a)["type"], "ack");
        server.broadcast(&mut a, pass, &mut pace).unwrap();
        let after = read_json_reply(&mut a, &mut peer_a);
        assert_ne!(before["revision"], after["revision"]);
        assert_eq!(after["sessions"][0]["name"], "renamed");

        server.session_name_cache.borrow_mut().clear();
        let next = pass + Duration::from_millis(8);
        pace.begin(next, [0, 0]);
        assert!(pace.compare);
        server.broadcast(&mut b, next, &mut pace).unwrap();
        assert_eq!(read_json_reply(&mut b, &mut peer_b), after);
        assert!(server.session_name_cache.borrow().is_empty());
    }

    #[test]
    fn catalog_precedes_session_closed_and_scene_ack_releases_flow_credit() {
        let dir = tempfile::tempdir().unwrap();
        let descriptor = dir.path().join("server.json");
        let mut server = test_server(dir.path(), &descriptor, "scene-ack-epoch");
        server.workspaces.insert("closed".into());
        server.workspaces.insert("alive".into());
        let closed_id = server.workspaces.info("closed").id.0;
        let alive_id = server.workspaces.info("alive").id.0;
        server.workspace_incarnations.insert("closed".into(), closed_id);
        server.workspace_incarnations.insert("alive".into(), alive_id);

        let shell = if cfg!(windows) { "cmd.exe" } else { "/bin/sh" };
        let mut closed_session = Session::new(1, 1, "closed", shell, "private", "closed-tok", "graffitty", None, None).unwrap();
        let output = closed_session.scripted_output();
        let mut alive_session = Session::new(2, 2, "alive", shell, "private", "alive-tok", "graffitty", None, None).unwrap();
        let _alive_output = alive_session.scripted_output();

        let (mut client, mut peer) = local_client_pair(dir.path(), "scene-ack", server.network_generation);
        client.scenes.enable_flow(false);
        client.workspace = "closed".into();
        client.workspace_incarnation = closed_id;
        client.subscribed = vec![1];

        let read_flow = |packet: &[u8]| -> u64 {
            assert_eq!(&packet[..4], b"GRT2");
            let length = u32::from_le_bytes(packet[4..8].try_into().unwrap()) as usize;
            let header: Value = serde_json::from_slice(&packet[8..8 + length]).unwrap();
            header["flow"].as_u64().unwrap()
        };
        let mut last_flow = 0u64;
        if let Some(packet) = client.scenes.terminal(&mut closed_session).unwrap() {
            last_flow = read_flow(&packet);
        }
        for _ in 0..8 {
            output.send(b"x".to_vec()).unwrap();
            closed_session.poll();
            while let Some(packet) = client.scenes.terminal(&mut closed_session).unwrap() {
                last_flow = read_flow(&packet);
            }
        }
        assert!(last_flow >= 8);
        output.send(b"y".to_vec()).unwrap();
        closed_session.poll();
        assert!(client.scenes.terminal(&mut closed_session).unwrap().is_none());

        server.sessions.insert(1, closed_session);
        server.sessions.insert(2, alive_session);
        let start = Instant::now();
        server.refresh_catalog(start).unwrap();
        server.send_catalog(&mut client).unwrap();
        let before = read_json_reply(&mut client, &mut peer);
        assert_eq!(before["sessions"].as_array().unwrap().len(), 2);

        server.close(1);
        server.retire_empty_workspaces().unwrap();
        server.broadcast(&mut client, start + Duration::from_millis(1), &mut TopologyPace::default()).unwrap();
        let catalog = read_json_reply(&mut client, &mut peer);
        assert_eq!(catalog["type"], "session_list");
        assert_eq!(catalog["sessions"].as_array().unwrap().len(), 1);
        assert_eq!(catalog["sessions"][0]["id"], server.workspaces.id("alive"));
        let closed_msg = read_json_reply(&mut client, &mut peer);
        assert_eq!(closed_msg["type"], "session_closed");
        assert!(client.workspace_closed);
        assert!(client.workspace.is_empty());

        server.handle(&mut client, json!({"type": "scene_ack", "sequence": last_flow}), None).unwrap();
        let alive_target = server.workspaces.id("alive");
        server.handle(&mut client, json!({"type": "session_switch", "request": 1, "name": alive_target}), None).unwrap();
        let switched = read_json_reply(&mut client, &mut peer);
        assert_eq!(switched["type"], "session_switched", "{switched}");
        let ack = read_json_reply(&mut client, &mut peer);
        assert_eq!(ack["type"], "ack", "{ack}");
        assert_eq!(ack["request"], 1);
        assert!(
            client.scenes.terminal(server.sessions.get_mut(&2).unwrap()).unwrap().is_some(),
            "scene_ack after workspace close must release flow credit"
        );
    }

    #[test]
    fn host_auth_commands_succeed_without_an_active_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let descriptor = dir.path().join("server.json");
        let mut server = test_server(dir.path(), &descriptor, "host-auth-epoch");
        let (mut client, mut peer) = local_client_pair(dir.path(), "host-auth", server.network_generation);
        client.workspace_closed = true;
        client.workspace.clear();

        server.handle(&mut client, json!({"type": "auth_settings", "request": 1}), None).unwrap();
        let reply = read_json_reply(&mut client, &mut peer);
        assert_eq!(reply["type"], "ack", "{reply}");
        assert_eq!(reply["request"], 1);
        assert_eq!(reply["result"]["mode"], "temporary");

        server.handle(&mut client, json!({"type": "auth_reload", "request": 2, "rotate": false}), None).unwrap();
        let reply = read_json_reply(&mut client, &mut peer);
        assert_eq!(reply["type"], "ack", "{reply}");
        assert_eq!(reply["request"], 2);

        server.handle(&mut client, json!({"type": "remote_access", "request": 3, "enabled": false}), None).unwrap();
        let reply = read_json_reply(&mut client, &mut peer);
        assert_eq!(reply["type"], "ack", "{reply}");
        assert_eq!(reply["request"], 3);
        assert_eq!(reply["result"], Value::Null);

        server.handle(&mut client, json!({"type": "workspace_get", "request": 4}), None).unwrap();
        let reply = read_json_reply(&mut client, &mut peer);
        assert_eq!(reply["type"], "error", "{reply}");
        assert_eq!(reply["request"], 4);
        assert_eq!(reply["error"]["code"], "no_session");
    }
}
