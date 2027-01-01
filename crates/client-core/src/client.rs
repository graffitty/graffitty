//! Nonblocking packet replay and request correlation.
use crate::transport::ClientTransport;
use anyhow::{Context, Result, ensure};
use graffitty_protocol::{ChromiumId, SessionId};
use graffitty_transport::ipc::{self as ipc, Packet};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    io,
    time::{Duration, Instant},
};

/// A server error reply. Displays as the server's message; `code` is the
/// machine-readable reason when the server gave one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerError {
    pub code: Option<String>,
    pub message: String,
}

impl ServerError {
    pub fn from_reply(reply: &Value) -> Self {
        Self {
            code: reply["error"]["code"].as_str().map(str::to_owned),
            message: reply["message"].as_str().unwrap_or("Server error").to_owned(),
        }
    }

    /// The pane closed or left this subscription while input was in flight.
    pub fn is_pane_gone(&self) -> bool {
        matches!(self.code.as_deref(), Some("pane_closed" | "pane_moved"))
    }

    pub fn pane_gone(error: &anyhow::Error) -> bool {
        error.downcast_ref::<Self>().is_some_and(Self::is_pane_gone)
    }
}

impl std::fmt::Display for ServerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for ServerError {}

pub enum Event {
    Scene { session: SessionId, commit: crate::scene::Commit },
    Asset { session: SessionId, pixels: crate::scene::Pixels },
    Ready(Value),
    Topology(Value),
    Resources(Value),
    Notification(Value),
    FrontendRequest(Value),
    Chromium {
        session: ChromiumId,
        header: Value,
        bytes: Vec<u8>,
    },
    Message(Value),
    Binary {
        header: Value,
        bytes: Vec<u8>,
    },
}

/// The feature a network client announces to have terminal output wait for
/// its confirmations, which `Client::poll` sends.
pub const SCENE_FLOW: &str = "scene-flow-v1";

pub struct Client {
    transport: ClientTransport,
    input_target: crate::remote_state::InputTarget,
    ime_delivery: BTreeMap<u64, crate::input_delivery::InputDelivery>,
    /// When the current IME commit boundary for a pane was flushed to the wire:
    /// stale terminal frames already in flight before that instant must not
    /// release the held following key prematurely.
    ime_commit_sent: BTreeMap<u64, Instant>,
    controller: Option<crate::controller::Bridge>,
    controller_pending: std::sync::Arc<std::sync::atomic::AtomicBool>,
    graph: crate::graph_state::GraphState,
    /// Cached graph snapshot with local optimistic edit previews merged in.
    graph_effective: Option<graffitty_protocol::graph::Snapshot>,
    /// Request type and, for workspace edits, the call site for diagnostics.
    pending: BTreeMap<u64, String>,
    replies: BTreeMap<u64, Value>,
    queued: VecDeque<Event>,
    /// `layout_applied` read while the scene worker still prepared terminal
    /// packets sent before it: it reaches the caller after their scenes.
    after_scenes: VecDeque<Value>,
    read_error: Option<io::Error>,
    scene_worker: crate::scene_worker::Worker,
    /// The newest terminal packet not yet confirmed to a server that waits
    /// for it, so output cannot pile up on the way and delay everything else.
    scene_flow: Option<u64>,
    wakeup: Option<std::sync::Arc<crate::wakeup::Wakeup>>,
    poll_pending: std::sync::Arc<std::sync::atomic::AtomicBool>,
    revision: std::sync::Arc<std::sync::atomic::AtomicU64>,
    /// Sessions this connection asked the server to stream. A new connection
    /// (a reconnect, a restarted server) starts with none.
    subscribed: Vec<SessionId>,
}

impl Client {
    /// The caller authenticates the transport before adopting it.
    pub fn new(transport: ClientTransport) -> Self {
        Self {
            input_target: crate::remote_state::InputTarget::new(!transport.is_remote()),
            transport,
            ime_delivery: BTreeMap::new(),
            ime_commit_sent: BTreeMap::new(),
            controller: None,
            controller_pending: Default::default(),
            graph: Default::default(),
            graph_effective: None,
            pending: Default::default(),
            replies: Default::default(),
            queued: Default::default(),
            after_scenes: Default::default(),
            read_error: None,
            scene_worker: Default::default(),
            scene_flow: None,
            wakeup: None,
            poll_pending: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
            revision: Default::default(),
            subscribed: Vec::new(),
        }
    }

    /// Drain the local socket on a thread. A macOS local socket holds only
    /// 8 KiB in flight; a frontend polling once per frame otherwise receives
    /// a 4 MB scrollback snapshot at 8 KiB per frame. Call before `wakeup`.
    pub fn relay_reads(&mut self) -> Result<()> {
        ensure!(self.wakeup.is_none(), "Relay reads before subscribing to wakeups");
        Ok(self.transport.relay_reads()?)
    }

    fn request_poll(&self) {
        if !self.poll_pending.swap(true, std::sync::atomic::Ordering::Release)
            && let Some(wake) = &self.wakeup {
            wake.notify();
        }
    }

    pub(crate) fn queue(&mut self, events: Vec<Event>) {
        self.queued.extend(events);
        self.request_poll();
    }

    pub fn wakeup(&mut self) -> Result<std::sync::Arc<crate::wakeup::Wakeup>> {
        if self.wakeup.is_none() {
            self.wakeup = Some(std::sync::Arc::new(crate::wakeup::Wakeup {
                transport: self.transport.readiness()?,
                pending: self.poll_pending.clone(),
                controller_pending: self.controller_pending.clone(),
                preparing: self.scene_worker.in_flight.clone(),
                prepared: self.scene_worker.ready.clone(),
                revision: self.revision.clone(),
                #[cfg(unix)]
                listeners: Default::default(),
                probes: Default::default(),
            }));
        }
        Ok(self.wakeup.as_ref().unwrap().clone())
    }
    /// Last validated server graph (with local optimistic edit previews merged in).
    pub fn graph(&self) -> Option<&graffitty_protocol::graph::Snapshot> {
        self.graph_effective.as_ref().or_else(|| self.graph.snapshots.get(&0))
    }

    fn sync_graph_effective(&mut self) {
        let Some(base) = self.graph.snapshots.get(&0) else {
            self.graph_effective = None;
            return;
        };
        let Some(previews) = self.graph.previews.get(&0).filter(|p| !p.is_empty()) else {
            self.graph_effective = None;
            return;
        };
        let mut merged = base.clone();
        let mut edges: BTreeMap<String, graffitty_protocol::graph::Edge> = merged
            .edges
            .drain(..)
            .map(|e| (e.key(), e))
            .collect();
        for (key, edge) in previews {
            match edge {
                Some(edge) => {
                    edges.insert(key.clone(), edge.clone());
                }
                None => {
                    edges.remove(key);
                }
            }
        }
        merged.edges = edges.into_values().collect();
        self.graph_effective = Some(merged);
    }

    pub fn preview_connect(&mut self, params: &Value) -> std::result::Result<(), String> {
        self.graph.preview_connect(0, params).map(|_| ())?;
        self.sync_graph_effective();
        Ok(())
    }

    pub fn preview_disconnect(
        &mut self,
        source: &str,
        target: &str,
        from_port: &str,
        to_port: &str,
    ) {
        self.graph.preview_disconnect(0, source, target, from_port, to_port);
        self.sync_graph_effective();
    }

    pub fn rollback_graph(&mut self) {
        self.graph.rollback(0);
        self.sync_graph_effective();
    }

    pub fn revision(&self) -> u64 { self.revision.load(std::sync::atomic::Ordering::Acquire) }

    pub fn is_remote(&self) -> bool {
        self.transport.is_remote()
    }

    pub fn video_transport(&self, streaming: bool) -> Option<Value> {
        self.transport.video_transport(streaming)
    }

    pub fn publish_controller(&mut self, alias: &str, identity: &str) -> Result<()> {
        self.controller = None;
        if alias.is_empty() { return Ok(()); }
        ensure!(self.is_remote(), "Server aliases require a remote attachment");
        self.controller = Some(crate::controller::Bridge::with_wakeup(
            &crate::controller::state_directory()?, alias, identity, Some(self.controller_pending.clone()),
        )?);
        Ok(())
    }

    pub fn local_peer_pid(&self) -> Option<u32> {
        self.transport.local_peer_pid()
    }

    pub fn send(&mut self, value: &Value) -> Result<()> {
        if !self.input_target.selected() && unrouted_pane_message(value) {
            return Ok(());
        }
        let bytes = serde_json::to_vec(value)?;
        ensure!(
            bytes.len() <= ipc::MAX_PACKET,
            "Session output limit reached"
        );
        self.transport.send(Packet::Text(bytes))?;
        self.request_poll();
        Ok(())
    }

    #[track_caller]
    pub fn request_async(&mut self, value: Value) -> Result<u64> {
        self.request_payload_async(value, None)
    }

    pub fn request_binary_async(&mut self, value: Value, bytes: &[u8]) -> Result<u64> {
        self.request_payload_async(value, Some(bytes))
    }

    #[track_caller]
    fn request_payload_async(&mut self, mut value: Value, bytes: Option<&[u8]>) -> Result<u64> {
        ensure!(value.is_object(), "Session request must be an object");
        ensure!(
            self.has_request_capacity(),
            "Too many pending session requests"
        );
        // Tasks for a closed connection can still wake after its replacement.
        // Keep their reply and cancellation IDs distinct across client instances.
        static NEXT_REQUEST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let sequence = NEXT_REQUEST.fetch_update(
            std::sync::atomic::Ordering::Relaxed, std::sync::atomic::Ordering::Relaxed,
            |next| next.checked_add(1),
        ).map_err(|_| anyhow::anyhow!("Session request IDs exhausted"))?;
        value["request"] = json!(sequence);
        if let Some(bytes) = bytes { self.send_binary(&value, bytes)?; } else { self.send(&value)?; }
        if matches!(value["type"].as_str(), Some("session_switch" | "session_new")) {
            self.input_target.switching(sequence);
        }
        let kind = value["type"].as_str().unwrap_or_default();
        let label = if kind == "workspace_edit" {
            // Keep only the source basename. Absolute build paths and the
            // workspace payload do not belong in user-visible diagnostics.
            let caller = std::panic::Location::caller();
            let file = caller.file().rsplit(['/', '\\']).next().unwrap_or("client");
            format!("{kind} @ {file}:{}", caller.line())
        } else {
            kind.to_owned()
        };
        self.pending.insert(sequence, label);
        Ok(sequence)
    }

    pub fn take_reply(&mut self, sequence: u64) -> Option<Result<Value>> {
        let kind = self.pending.get(&sequence).cloned().unwrap_or_default();
        let reply = self.take_reply_message(sequence)?;
        Some(if reply["type"] == "error" {
            let mut error = ServerError::from_reply(&reply);
            if error.message.starts_with("Workspace revision conflict:") && kind.starts_with("workspace_edit @ ") {
                error.message.push_str(&format!(" ({kind}, request {sequence})"));
            }
            // The server's catch-all names no request; say which one it refused.
            if error.message == "Unknown action" && !kind.is_empty() {
                error.message = format!("Unknown action: {kind}");
            }
            Err(error.into())
        } else {
            Ok(reply)
        })
    }

    /// Keep structured errors intact for adapters (for example revision-CAS
    /// conflicts carrying the authoritative workspace snapshot).
    pub fn take_reply_message(&mut self, sequence: u64) -> Option<Value> {
        let reply = self.replies.remove(&sequence)?;
        self.pending.remove(&sequence);
        Some(reply)
    }

    pub fn has_reply(&self, sequence: u64) -> bool {
        self.replies.contains_key(&sequence)
    }

    pub fn has_request_capacity(&self) -> bool {
        self.pending.len() < 1024
    }

    /// Includes completed replies until consumed or canceled by their caller.
    pub fn pending_request_count(&self) -> usize {
        self.pending.len()
    }

    pub fn cancel_request(&mut self, sequence: u64) {
        self.pending.remove(&sequence);
        self.replies.remove(&sequence);
    }

    /// Startup/explicit actions may wait while still replaying unrelated events.
    /// Ordinary frame loops should use request_async and poll.
    pub fn request(
        &mut self,
        value: Value,
        timeout: Duration,
        mut event: impl FnMut(Event),
    ) -> Result<Value> {
        let id = self.request_async(value)?;
        let result = (|| {
            let deadline = Instant::now() + timeout;
            loop {
                for next in self.poll()? {
                    event(next);
                }
                if let Some(reply) = self.take_reply(id) {
                    return reply;
                }
                ensure!(Instant::now() < deadline, "Session server reply timed out");
                std::thread::sleep(Duration::from_millis(2));
            }
        })();
        if result.is_err() {
            self.cancel_request(id);
        }
        result
    }

    /// User input and explicitly authorized protocol replies share the wire.
    /// Scrolling/focus changes are presentation choices left to the adapter.
    pub fn input(&mut self, session: SessionId, bytes: &[u8]) -> Result<()> {
        self.input_with_commit(session, bytes, false)
    }

    /// Keep keys behind an IME commit until the terminal echoes it or the
    /// silent-terminal deadline expires. Each pane has its own boundary.
    pub fn input_with_commit(&mut self, session: SessionId, bytes: &[u8], commit: bool) -> Result<()> {
        if let Some(error) = &self.read_error {
            // Poll still owns the original error until the final events are delivered.
            return Err(io::Error::new(error.kind(), error.to_string()).into());
        }
        // A key from an outgoing view must never reach a later session.
        // Discard it before either the immediate send or the IME queue.
        if !self.input_target.accepts_input() {
            return Ok(());
        }
        if !commit && !self.ime_delivery.contains_key(&session.0) {
            return self.send_binary(&json!({"type":"input","session":session}), bytes);
        }
        let queue = self.ime_delivery.entry(session.0).or_default();
        ensure!(queue.can_queue(bytes.len()), "Terminal input queue is full");
        queue.push(bytes, commit);
        self.request_poll();
        self.flush_ime_input(session)
    }

    fn flush_ime_input(&mut self, session: SessionId) -> Result<()> {
        let now = Instant::now();
        let queue = self.ime_delivery.get_mut(&session.0).expect("queued pane");
        let bytes = queue.take(now);
        let now_waiting = queue.waiting();
        if queue.pending_bytes() == 0 && queue.remaining(now).is_none() {
            self.ime_delivery.remove(&session.0);
            self.ime_commit_sent.remove(&session.0);
        }
        if !bytes.is_empty() {
            for chunk in bytes.chunks(graffitty_protocol::MAX_COMMAND_PACKET / 2) {
                self.send_binary(&json!({"type":"input","session":session}), chunk)?;
            }
            if self.read_error.is_none() {
                match self.transport.flush() {
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                    result => result?,
                }
            }
            if now_waiting {
                self.ime_commit_sent.insert(session.0, Instant::now());
            } else {
                self.ime_commit_sent.remove(&session.0);
            }
        }
        Ok(())
    }

    pub fn send_binary(&mut self, header: &Value, bytes: &[u8]) -> Result<()> {
        let packet = graffitty_protocol::pack(header, bytes)?;
        ensure!(
            packet.len() <= graffitty_protocol::MAX_COMMAND_PACKET,
            "Session output limit reached"
        );
        self.transport.send(Packet::Binary(packet))?;
        self.request_poll();
        Ok(())
    }

    pub fn subscribe(&mut self, sessions: &[SessionId]) -> Result<()> {
        ensure!(
            sessions.len() <= graffitty_protocol::MAX_SESSION_SUBSCRIPTIONS,
            "Too many session subscriptions"
        );
        // session_closed already removed the streams on the server. Sending
        // another unsubscribe before selecting a workspace is a protocol error.
        if sessions.is_empty() && self.subscribed.is_empty() {
            return Ok(());
        }
        self.send(&json!({"type":"subscribe","sessions":sessions}))?;
        self.subscribed = sessions.to_vec();
        Ok(())
    }

    /// The sessions this connection's server streams: compare against this,
    /// not a window's own memory, which outlives a reconnect.
    pub fn subscribed(&self) -> &[SessionId] {
        &self.subscribed
    }

    /// Discard any queued post-IME input for a pane leaving this workspace.
    pub fn drop_ime_input(&mut self, session: SessionId) {
        self.ime_delivery.remove(&session.0);
        self.ime_commit_sent.remove(&session.0);
    }

    /// Fair, bounded polling. Subsystem messages remain observable to adapters;
    /// canceled replies cannot grow the response table.
    pub fn poll(&mut self) -> Result<Vec<Event>> {
        let before = self.revision();
        let result = self.poll_inner().and_then(|events| {
            // A successful switch clears the queue in poll_inner. A rejected
            // or same-session request lets the original pane resume delivery.
            if self.read_error.is_none() && self.input_target.accepts_input() && !self.ime_delivery.is_empty() {
                let panes: Vec<_> = self.ime_delivery.keys().copied().collect();
                for pane in panes {
                    self.flush_ime_input(SessionId(pane))?;
                }
                if self.ime_delivery.values().any(|queue| queue.pending_bytes() != 0) {
                    self.request_poll();
                }
            }
            Ok(events)
        });
        if self.revision() != before && let Some(wake) = &self.wakeup {
            wake.notify();
        }
        if result.is_err() || self.read_error.is_some() { self.controller = None; }
        result
    }

    fn poll_inner(&mut self) -> Result<Vec<Event>> {
        self.poll_pending.store(true, std::sync::atomic::Ordering::Release);
        if self.read_error.is_none() {
            let requests = self.controller.as_mut().map(|c| c.poll()).unwrap_or_default();
            for request in requests { self.send(&request)?; }
        }
        let mut flush_pending = false;
        if self.read_error.is_none() { match self.transport.flush() {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => { flush_pending = true; }
            result => result?,
        } }
        let mut events: Vec<_> = self.queued.drain(..).collect();
        if !events.is_empty() { self.revision.fetch_add(1, std::sync::atomic::Ordering::Release); }
        // Fast output is thousands of small commits per second. Taking only
        // a few per poll left a polling-per-frame UI seconds behind its PTY.
        let draining = Instant::now();
        for n in 0.. {
            if n >= 8 && draining.elapsed() >= Duration::from_millis(4) { break; }
            use std::sync::mpsc::TryRecvError;
            let prepared = match self.scene_worker.output.try_recv() {
                Ok(prepared) => prepared,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) if !events.is_empty() => return Ok(events),
                Err(TryRecvError::Disconnected) => {
                    self.poll_pending.store(false, std::sync::atomic::Ordering::Release);
                    anyhow::bail!("Terminal replica worker stopped");
                }
            };
            self.revision.fetch_add(1, std::sync::atomic::Ordering::Release);
            use crate::scene_worker::Prepared;
            match prepared {
                Prepared::Terminal(session, commit, received_at) => {
                    if (!commit.text.is_empty() || commit.terminal.is_some())
                        && self.ime_commit_sent.get(&session.0).is_none_or(|&sent| received_at > sent)
                        && let Some(queue) = self.ime_delivery.get_mut(&session.0)
                    {
                        queue.output_received();
                        self.ime_commit_sent.remove(&session.0);
                    }
                    events.push(Event::Scene { session, commit });
                }
                Prepared::Asset(session, pixels) => events.push(Event::Asset { session, pixels }),
                Prepared::AssetError(session, error) => events.push(Event::Message(json!({"type":"terminal_asset_error","session":session,"message":error}))),
                Prepared::Error(session, error) => {
                    if self.read_error.is_none() && self.subscribed.contains(&session) {
                        self.send(&json!({"type":"terminal_resync","session":session}))?;
                    }
                    events.push(Event::Message(json!({"type":"terminal_replica_error","session":session,"message":error})));
                }
            }
        }
        if !self.scene_worker.flush() { return Ok(events) }
        // Confirm only what is prepared and handed over: a busy client then
        // gets the newest state next, not every state it missed.
        if self.read_error.is_none() && self.scene_worker.idle() && let Some(sequence) = self.scene_flow.take() {
            self.send(&json!({"type":"scene_ack","sequence":sequence}))?;
        }
        // The server sends `layout_applied` after the scenes its edit
        // resized; those come through the worker, so keep that order here:
        // nothing after it is read until they are out.
        if !self.after_scenes.is_empty() {
            if !self.scene_worker.idle() { return Ok(events) }
            events.extend(self.after_scenes.drain(..).map(Event::Message));
        }
        if self.read_error.is_some() {
            if !events.is_empty() || !self.scene_worker.idle() { return Ok(events) }
            return Err(self.read_error.take().unwrap().into());
        }
        let mut total = 0;
        let reading = Instant::now();
        for _ in 0..128 {
            // Terminal packets and controller replies can continue below. Yield to input
            // and painting even when the socket has a continuous stream of those packets.
            if total >= ipc::MAX_PACKET || (total > 0 && reading.elapsed() >= Duration::from_millis(2)) {
                break;
            }
            let packet = match self.transport.read() {
                Ok(packet) => {
                    self.revision.fetch_add(1, std::sync::atomic::Ordering::Release);
                    packet
                },
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    // A chunk without a result wakes nobody, so a confirmation still due asks for a poll.
                    self.poll_pending.store(flush_pending || self.scene_flow.is_some() || self.transport.needs_poll(), std::sync::atomic::Ordering::Release);
                    break;
                }
                Err(e) if total > 0 || !events.is_empty() || !self.scene_worker.idle() => {
                    // A final close reply/event and EOF often arrive in the
                    // same poll. Deliver those packets before reporting EOF.
                    self.read_error = Some(e);
                    break;
                }
                Err(e) => return Err(e.into()),
            };
            match packet {
                Packet::Text(bytes) => {
                    total += bytes.len();
                    let value = crate::graph_state::decode_message(&bytes).map_err(anyhow::Error::msg)?;
                    if self.controller.as_mut().is_some_and(|c| c.complete(&value)) { continue; }
                    let live = (value["type"] == "topology").then(|| value["panes"].as_array()).flatten()
                        .map(|panes| panes.iter().filter_map(|pane| pane["id"].as_u64().map(SessionId)).collect())
                        .or_else(|| matches!(value["type"].as_str(), Some("session_switched" | "session_closed")).then(Default::default));
                    if value["type"] == "topology" {
                        if let Some(snapshot) = value.get("graph") {
                            self.graph.receive(0, snapshot.clone()).map_err(anyhow::Error::msg)?;
                            self.sync_graph_effective();
                        }
                    } else if matches!(value["type"].as_str(), Some("ready" | "session_switched" | "session_closed")) {
                        let selected = value["type"] != "session_closed"
                            && value["workspace"].as_str().is_some_and(|id| !id.is_empty());
                        self.input_target.select(selected);
                        if !selected || value["type"] == "session_switched" {
                            self.subscribed.clear();
                            self.ime_delivery.clear();
                            self.ime_commit_sent.clear();
                        }
                        self.graph.replace(0, None);
                        self.sync_graph_effective();
                    }
                    if let Some(id) = value["request"].as_u64() {
                        self.input_target.replied(id);
                        if self.pending.contains_key(&id) {
                            self.replies.insert(id, value);
                        }
                    } else if value["type"] == graffitty_protocol::layout::LayoutApplied::TYPE && !self.scene_worker.idle() {
                        self.after_scenes.push_back(value);
                        break;
                    } else {
                        events.push(match value["type"].as_str() {
                            Some("ready") => Event::Ready(value),
                            Some("topology") => Event::Topology(value),
                            Some("resources") => Event::Resources(value),
                            Some("notification") => Event::Notification(value),
                            Some("frontend_request") => Event::FrontendRequest(value),
                            _ => Event::Message(value),
                        });
                    }
                    if let Some(live) = live {
                        if !self.scene_worker.submit(crate::scene_worker::Job::Retain(live)) { break; }
                    }
                }
                Packet::Binary(bytes) => {
                    total += bytes.len();
                    let (header, payload) = graffitty_protocol::unpack(&bytes, ipc::MAX_PACKET)?;
                    self.scene_flow = header["flow"].as_u64().or(self.scene_flow);
                    if header["type"] == "terminal" {
                        let job = crate::scene_worker::Job::Terminal(SessionId(header["session"].as_u64().context("Missing terminal ID")?),
                            serde_json::from_value(header.clone())?, serde_json::from_value(header["scene"].clone())?, payload.to_vec(), Instant::now());
                        if !self.scene_worker.submit(job) { break }
                        continue;
                    }
                    if header["type"] == "terminal_asset" {
                        let job = crate::scene_worker::Job::Asset(SessionId(header["session"].as_u64().context("Missing asset session")?),
                            serde_json::from_value(header["asset"].clone())?, payload.to_vec());
                        if !self.scene_worker.submit(job) { break }
                        continue;
                    }
                    events.push(match header["type"].as_str() {
                        Some("chromium") => Event::Chromium {
                            session: ChromiumId(
                                header["session"].as_u64().context("Missing chromium ID")?,
                            ),
                            bytes: payload.to_vec(),
                            header,
                        },
                        _ => Event::Binary {
                            bytes: payload.to_vec(),
                            header,
                        },
                    });
                }
            }
        }
        Ok(events)
    }
}

/// Request-less messages about the selected workspace's own pane streams:
/// Chromium frame acks, keyframe resets, codec rejects and viewport hints,
/// and terminal themes, assets and resyncs. Once `session_closed` is read,
/// or before a remote client selects a session, the server has no workspace
/// for them and answers each with `no_session`, which carries no request ID
/// and reached the Messages panel as "No session is selected". Poll reads
/// `session_closed` before the adapter handles frames received ahead of it,
/// so acks for those frames would go out after the server cleared the
/// workspace. They address streams that no longer exist, so nothing is lost.
/// Requests with an ID still go out and report their own errors.
fn unrouted_pane_message(value: &Value) -> bool {
    value["request"].is_null()
        && matches!(
            value["type"].as_str(),
            Some(
                "chromium_ack" | "chromium_video_reset" | "chromium_video_reject" | "chromium_stream"
                    | "terminal_theme" | "terminal_asset_request" | "terminal_resync"
            )
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_error_keeps_code_and_message() {
        let closed: anyhow::Error = ServerError::from_reply(&json!({
            "type": "error", "message": "Pane is closed",
            "error": {"code": "pane_closed", "message": "Pane is closed"},
        })).into();
        assert_eq!(closed.to_string(), "Pane is closed");
        assert!(ServerError::pane_gone(&closed));
        let moved: anyhow::Error = ServerError::from_reply(&json!({
            "type": "error", "message": "Session is not in this workspace",
            "error": {"code": "pane_moved"},
        })).into();
        assert!(ServerError::pane_gone(&moved));
        let forbidden: anyhow::Error = ServerError::from_reply(&json!({
            "type": "error", "message": "Session is not in this workspace",
            "error": {"code": "forbidden"},
        })).into();
        assert!(!ServerError::pane_gone(&forbidden));
        let plain: anyhow::Error = ServerError::from_reply(&json!({"type": "error"})).into();
        assert_eq!(plain.to_string(), "Server error");
        assert!(!ServerError::pane_gone(&anyhow::anyhow!("Pane is closed")));
    }
}

#[cfg(all(test, unix))]
mod worker_failure_tests {
    use super::*;

    #[test]
    fn workspace_conflicts_identify_the_request_site_without_leaking_paths() {
        let directory = tempfile::tempdir().unwrap();
        let paths = crate::server::Paths::in_directory(directory.path().into()).unwrap();
        let socket = paths.directory.join("edit-site");
        let listener = ipc::bind(&socket).unwrap();
        let peer = ipc::Peer::new(ipc::connect(&format!("ipc://{}", socket.display())).unwrap());
        let _server = ipc::Peer::new(ipc::accept(&listener).unwrap());
        let mut client = Client::new(ClientTransport::Local(peer));
        let ticket = client.request_async(json!({"type":"workspace_edit","expected_revision":12})).unwrap();
        let conflict = "Workspace revision conflict: expected 12, current 13";
        client.replies.insert(ticket, json!({"type":"error","message":conflict}));
        let error = client.take_reply(ticket).unwrap().unwrap_err().to_string();
        assert!(error.starts_with(conflict));
        assert!(error.contains("workspace_edit @ client.rs:"));
        assert!(error.ends_with(&format!("request {ticket})")));
    }

    #[test]
    fn rejected_transfer_can_send_a_restore_when_a_reply_is_consumed() {
        let directory = tempfile::tempdir().unwrap();
        let paths = crate::server::Paths::in_directory(directory.path().into()).unwrap();
        let socket = paths.directory.join("transfer-capacity");
        let listener = ipc::bind(&socket).unwrap();
        let peer = ipc::Peer::new(ipc::connect(&format!("ipc://{}", socket.display())).unwrap());
        let _server = ipc::Peer::new(ipc::accept(&listener).unwrap());
        let mut client = Client::new(ClientTransport::Local(peer));
        for sequence in 0..1024 {
            client.pending.insert(u64::MAX - sequence, "rpc".to_owned());
        }
        client.replies.insert(u64::MAX, json!({"type":"ok"}));
        assert!(!client.has_request_capacity());
        assert!(client.request_async(json!({"type":"session_transfer","tab":2})).is_err());
        client.take_reply(u64::MAX).unwrap().unwrap();
        assert!(client.has_request_capacity());
        let ticket = client.request_async(json!({"type":"regroup","pane":"t1","tab":1,"restore":true})).unwrap();
        assert!(!client.has_request_capacity());
        client.cancel_request(ticket);
        assert!(client.has_request_capacity());
    }

    #[test]
    fn topology_releases_closed_replicas_and_partial_images() {
        let directory = tempfile::tempdir().unwrap();
        let paths = crate::server::Paths::in_directory(directory.path().into()).unwrap();
        let socket = paths.directory.join("scene-topology");
        let listener = ipc::bind(&socket).unwrap();
        let peer = ipc::Peer::new(ipc::connect(&format!("ipc://{}", socket.display())).unwrap());
        let mut server = ipc::Peer::new(ipc::accept(&listener).unwrap());
        let mut client = Client::new(ClientTransport::Local(peer));
        fn next(client: &mut Client) -> Event {
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                let mut events = client.poll().unwrap();
                if !events.is_empty() {
                    assert_eq!(events.len(), 1);
                    return events.pop().unwrap();
                }
                assert!(Instant::now() < deadline);
                std::thread::yield_now();
            }
        }
        let terminal = |id, revision: u64| json!({
            "type":"terminal", "session":id, "columns":20, "rows":5,
            "limits":graffitty_terminal_core::TerminalLimits::default(),
            "scene":{"revision":revision,"base":revision-1,"snapshot":revision==1,
                     "replace":false,"offset":0,"total":1,"graphics_bytes":0,"commit":true}
        });
        let image = |id, offset| json!({
            "type":"terminal_asset", "session":id,
            "asset":{"asset":"f694916bf20bf44f294deb3629559f4ce8c8bceaf9b2c7597e1850e8b645cc56",
                     "width":1,"height":1,"format":"rgba","offset":offset,"total":4}
        });
        fn send(server: &mut ipc::Peer, header: Value, bytes: &[u8]) {
            let packet = graffitty_protocol::pack(&header, bytes).unwrap();
            server.send(Packet::Binary(packet)).unwrap();
        }
        for id in [7, 8] {
            send(&mut server, terminal(id, 1), b"a");
            assert!(matches!(next(&mut client), Event::Scene { session, .. } if session == SessionId(id)));
        }
        // Fill all 32 pending slots, then start two more transfers for the live panes.
        for id in (100..132).chain([7, 8]) {
            send(&mut server, image(id, 0), &[1]);
        }
        send(&mut server, image(7, 1), &[2, 3, 4]);
        assert!(matches!(next(&mut client), Event::Asset { session: SessionId(7), pixels } if *pixels.rgba == [1, 2, 3, 4]));
        send(&mut server, image(7, 0), &[1]);
        server.send(Packet::Text(br#"{"type":"topology","panes":[{"id":7}]}"#.to_vec())).unwrap();
        assert!(matches!(next(&mut client), Event::Topology(_)));

        send(&mut server, image(8, 1), &[2, 3, 4]);
        assert!(matches!(next(&mut client), Event::Message(v) if v["type"] == "terminal_asset_error" && v["message"] == "Missing image transfer start"));
        send(&mut server, image(7, 1), &[2, 3, 4]);
        assert!(matches!(next(&mut client), Event::Asset { session: SessionId(7), .. }));

        // A stray continuation for the completed asset must preserve pane 7's terminal.
        send(&mut server, image(7, 1), &[2, 3, 4]);
        assert!(matches!(next(&mut client), Event::Message(v) if v["type"] == "terminal_asset_error"));
        send(&mut server, terminal(7, 2), b"b");
        assert!(matches!(next(&mut client), Event::Scene { session: SessionId(7), .. }));
        assert_eq!(server.read().unwrap_err().kind(), io::ErrorKind::WouldBlock);
        send(&mut server, terminal(8, 2), b"b");
        assert!(matches!(next(&mut client), Event::Message(v) if v["type"] == "terminal_replica_error" && v["message"] == "Terminal revision gap"));
    }

    /// The server holds terminal output back until it is confirmed: a part of
    /// a scene yields no event, but the rest never comes unless it is confirmed.
    #[test]
    fn terminal_packets_are_confirmed_once_handed_over() {
        let directory = tempfile::tempdir().unwrap();
        let paths = crate::server::Paths::in_directory(directory.path().into()).unwrap();
        let socket = paths.directory.join("scene-flow");
        let listener = ipc::bind(&socket).unwrap();
        let peer = ipc::Peer::new(ipc::connect(&format!("ipc://{}", socket.display())).unwrap());
        let mut server = ipc::Peer::new(ipc::accept(&listener).unwrap());
        let mut client = Client::new(ClientTransport::Local(peer));
        let wakeup = client.wakeup().unwrap();
        for (offset, flow) in [(0, 1), (1, 2)] {
            server.send(Packet::Binary(graffitty_protocol::pack(&json!({
                "type":"terminal", "session":7, "columns":20, "rows":5, "flow":flow,
                "limits":graffitty_terminal_core::TerminalLimits::default(),
                "scene":{"revision":1,"base":0,"snapshot":true,"replace":true,
                         "offset":offset,"total":2,"graphics_bytes":0,"commit":offset == 1}
            }), b"a").unwrap())).unwrap();
            // A debug terminal engine takes seconds for the first scene.
            let (deadline, mut scenes) = (Instant::now() + Duration::from_secs(60), 0);
            let confirmed = loop {
                assert!(wakeup.is_ready(), "A confirmation still due asks for a poll");
                scenes += client.poll().unwrap().iter().filter(|event| matches!(event, Event::Scene { .. })).count();
                match server.read() {
                    Ok(Packet::Text(bytes)) => break serde_json::from_slice::<Value>(&bytes).unwrap(),
                    Ok(_) => panic!("Unexpected binary packet"),
                    Err(error) => assert_eq!(error.kind(), io::ErrorKind::WouldBlock),
                }
                assert!(Instant::now() < deadline, "No confirmation");
                std::thread::yield_now();
            };
            assert_eq!(confirmed, json!({"type":"scene_ack","sequence":flow}));
            assert_eq!(scenes, offset, "Confirmed only after the finished scene is handed over");
        }
        client.poll().unwrap();
        assert_eq!(server.read().unwrap_err().kind(), io::ErrorKind::WouldBlock, "Each packet is confirmed once");
    }

    /// The server acknowledges a layout edit after the scenes it resized
    /// (`layout_applied`); terminal packets reach the caller through the
    /// scene worker, so the acknowledgement must wait for them, or a frontend
    /// holding its frame until then shows the grid from before the resize.
    #[test]
    fn layout_applied_follows_the_scenes_sent_before_it() {
        let directory = tempfile::tempdir().unwrap();
        let paths = crate::server::Paths::in_directory(directory.path().into()).unwrap();
        let socket = paths.directory.join("layout-order");
        let listener = ipc::bind(&socket).unwrap();
        let peer = ipc::Peer::new(ipc::connect(&format!("ipc://{}", socket.display())).unwrap());
        let mut server = ipc::Peer::new(ipc::accept(&listener).unwrap());
        let mut client = Client::new(ClientTransport::Local(peer));
        // `total` is the transaction's length in bytes, all sent in one packet.
        let terminal = |revision: u64, total: usize| json!({
            "type":"terminal", "session":7, "columns":20, "rows":5,
            "limits":graffitty_terminal_core::TerminalLimits::default(),
            "scene":{"revision":revision,"base":revision-1,"snapshot":revision==1,
                     "replace":false,"offset":0,"total":total,"graphics_bytes":0,"commit":true}
        });
        let mut order = Vec::new();
        for round in 0..20u64 {
            // A large scene keeps the worker busy as the acknowledgement
            // is read right behind it.
            let text = vec![b'x'; 60_000];
            let packet = graffitty_protocol::pack(&terminal(round + 1, text.len()), &text).unwrap();
            server.send(Packet::Binary(packet)).unwrap();
            server.send(Packet::Text(format!(r#"{{"type":"layout_applied","edit":{round},"revision":{round}}}"#).into_bytes())).unwrap();
            // A debug terminal engine takes seconds for the first scene.
            let deadline = Instant::now() + Duration::from_secs(60);
            let mut seen = 0;
            while seen < 2 {
                // `send` queues what the socket does not take yet: a scene
                // this large reaches the client only as the server flushes.
                match server.flush() {
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                    result => result.unwrap(),
                }
                for event in client.poll().unwrap() {
                    match event {
                        Event::Scene { commit, .. } => order.push(format!("scene {}", commit.revision)),
                        Event::Message(v) if v["type"] == "layout_applied" => order.push(format!("applied {}", v["edit"])),
                        Event::Message(v) => panic!("unexpected {v} after {order:?}"),
                        _ => panic!("unexpected event after {order:?}"),
                    }
                    seen += 1;
                }
                assert!(Instant::now() < deadline, "{order:?}");
                std::thread::yield_now();
            }
        }
        let expected: Vec<_> = (0..20u64).flat_map(|r| [format!("scene {}", r + 1), format!("applied {r}")]).collect();
        assert_eq!(order, expected);
    }

    #[test]
    fn final_replica_error_survives_eof_without_sending_resync() {
        let directory = tempfile::tempdir().unwrap();
        let paths = crate::server::Paths::in_directory(directory.path().into()).unwrap();
        let socket = paths.directory.join("final-scene");
        let listener = ipc::bind(&socket).unwrap();
        let peer = ipc::Peer::new(ipc::connect(&format!("ipc://{}", socket.display())).unwrap());
        let mut server = ipc::Peer::new(ipc::accept(&listener).unwrap());
        let mut client = Client::new(ClientTransport::Local(peer));
        let header = json!({
            "type":"terminal", "session":7, "columns":20, "rows":5,
            "limits":graffitty_terminal_core::TerminalLimits::default(),
            "scene":{"revision":4,"base":3,"snapshot":false,"replace":false,
                     "offset":0,"total":1,"graphics_bytes":0,"commit":true}
        });
        server.send(Packet::Text(br#"{"type":"notification","message":"last"}"#.to_vec())).unwrap();
        server.send(Packet::Binary(graffitty_protocol::pack(&header, b"x").unwrap())).unwrap();
        // Keep the peer's read half open so an accidental write remains observable.
        assert_eq!(unsafe { libc::shutdown(server.raw_fd(), libc::SHUT_WR) }, 0);
        let first = client.poll().unwrap();
        assert!(matches!(&first[..], [Event::Notification(v)] if v["message"] == "last"));
        assert!(client.read_error.is_some());
        client.ime_delivery.entry(7).or_default().push(b"pending", false);
        let refused = client.input_with_commit(SessionId(7), b"new commit", true).unwrap_err();
        assert_eq!(refused.downcast_ref::<io::Error>().unwrap().kind(), io::ErrorKind::UnexpectedEof);
        assert_eq!(client.ime_delivery[&7].pending_bytes(), b"pending".len());
        let mut replica_errors = 0;
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            assert!(Instant::now() < deadline);
            match client.poll() {
                Ok(events) => {
                    for event in events {
                        assert!(matches!(event, Event::Message(ref v) if v["type"] == "terminal_replica_error" && v["session"] == 7));
                        replica_errors += 1;
                    }
                    std::thread::yield_now();
                }
                Err(error) => {
                    assert_eq!(error.downcast_ref::<io::Error>().unwrap().kind(), io::ErrorKind::UnexpectedEof);
                    break;
                }
            }
        }
        assert_eq!(replica_errors, 1);
        assert_eq!(server.read().unwrap_err().kind(), io::ErrorKind::WouldBlock);
    }

    #[cfg(unix)]
    #[test]
    fn local_subscription_observes_queued_events_and_socket_eof_after_rearm() {
        let directory = tempfile::Builder::new()
            .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700)).tempdir().unwrap();
        let socket = directory.path().join("notify");
        let listener = ipc::bind(&socket).unwrap();
        let peer = ipc::Peer::new(ipc::connect(&format!("ipc://{}", socket.display())).unwrap());
        let server = ipc::accept(&listener).unwrap();
        let mut client = Client::new(ClientTransport::Local(peer));
        client.poll().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let sub = client.wakeup().unwrap().subscribe(move || { let _ = tx.send(()); }).unwrap();
        client.queue(vec![Event::Message(json!("local"))]);
        rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(client.poll().unwrap().len(), 1);
        sub.rearm();
        drop(server);
        rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(client.poll().is_err());
    }

    #[test]
    fn worker_exit_delivers_queued_events_then_reports_failure_on_idle_socket() {
        let directory = tempfile::tempdir().unwrap();
        let paths = crate::server::Paths::in_directory(directory.path().into()).unwrap();
        let socket = paths.directory.join("worker-exit");
        let listener = ipc::bind(&socket).unwrap();
        let peer = ipc::Peer::new(ipc::connect(&format!("ipc://{}", socket.display())).unwrap());
        let _server = ipc::accept(&listener).unwrap();
        let mut client = Client::new(ClientTransport::Local(peer));
        let wake = client.wakeup().unwrap();
        client.poll().unwrap();
        assert!(client.scene_worker.submit(crate::scene_worker::Job::Panic));
        let deadline = Instant::now() + Duration::from_secs(2);
        while client.scene_worker.ready.load(std::sync::atomic::Ordering::Acquire) == 0 {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        assert!(wake.is_ready());
        client.queue(vec![Event::Message(json!("final event"))]);
        assert!(matches!(&client.poll().unwrap()[..], [Event::Message(v)] if *v == "final event"));
        assert_eq!(client.poll().err().unwrap().to_string(), "Terminal replica worker stopped");
        assert!(client.scene_worker.idle());
        assert!(!wake.is_ready());
    }

    fn read_packet(server: &mut ipc::Peer) -> Packet {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match server.read() {
                Ok(packet) => return packet,
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                    assert!(Instant::now() < deadline);
                    std::thread::yield_now();
                }
                Err(err) => panic!("unexpected read error: {err}"),
            }
        }
    }

    #[test]
    fn catalog_input_never_reaches_the_wire_or_a_later_session() {
        let directory = tempfile::tempdir().unwrap();
        let paths = crate::server::Paths::in_directory(directory.path().into()).unwrap();
        let socket = paths.directory.join("catalog-input");
        let listener = ipc::bind(&socket).unwrap();
        let peer = ipc::Peer::new(ipc::connect(&format!("ipc://{}", socket.display())).unwrap());
        let mut server = ipc::Peer::new(ipc::accept(&listener).unwrap());
        let mut client = Client::new(ClientTransport::Local(peer));
        let pane = SessionId(7);
        for state in [
            json!({"type":"ready","workspace":""}),
            json!({"type":"session_switched","workspace":"$2"}),
            json!({"type":"session_closed","workspace":"$2"}),
            json!({"type":"session_switched","workspace":"$3"}),
        ] {
            server.send(Packet::Text(serde_json::to_vec(&state).unwrap())).unwrap();
            let deadline = Instant::now() + Duration::from_secs(2);
            while client.poll().unwrap().is_empty() {
                assert!(Instant::now() < deadline);
                std::thread::yield_now();
            }
            if state["type"] == "session_switched" {
                client.input(pane, b"new").unwrap();
                let Packet::Binary(bytes) = read_packet(&mut server) else { panic!("expected input") };
                assert!(bytes.ends_with(b"new"));
            } else {
                for _ in 0..5 {
                    client.input(pane, b"key").unwrap();
                }
                client.input_with_commit(pane, "한".as_bytes(), true).unwrap();
                assert!(client.ime_delivery.is_empty());
            }
            assert_eq!(server.read().unwrap_err().kind(), io::ErrorKind::WouldBlock);
        }
    }

    #[test]
    fn pane_stream_messages_stay_off_the_wire_without_a_selected_session() {
        let directory = tempfile::tempdir().unwrap();
        let paths = crate::server::Paths::in_directory(directory.path().into()).unwrap();
        let socket = paths.directory.join("unrouted-media");
        let listener = ipc::bind(&socket).unwrap();
        let peer = ipc::Peer::new(ipc::connect(&format!("ipc://{}", socket.display())).unwrap());
        let mut server = ipc::Peer::new(ipc::accept(&listener).unwrap());
        let mut client = Client::new(ClientTransport::Local(peer));
        let ack = json!({"type":"chromium_ack","session":9,"frame":4,"held_ms":0});
        let unrouted = [
            ack.clone(),
            json!({"type":"chromium_video_reset","session":9}),
            json!({"type":"chromium_video_reject","session":9,"codec":"h264"}),
            json!({"type":"chromium_stream","viewports":{}}),
            json!({"type":"terminal_theme","session":7,"theme":{}}),
            json!({"type":"terminal_asset_request","session":7,"asset":"a"}),
            json!({"type":"terminal_resync","session":7}),
        ];
        let deliver = |server: &mut ipc::Peer, client: &mut Client, states: &[Value]| {
            for state in states {
                server.send(Packet::Text(serde_json::to_vec(state).unwrap())).unwrap();
            }
            let deadline = Instant::now() + Duration::from_secs(2);
            let mut events = Vec::new();
            while events.len() < states.len() {
                assert!(Instant::now() < deadline);
                events.extend(client.poll().unwrap());
                std::thread::yield_now();
            }
            events
        };
        let selected = |server: &mut ipc::Peer, client: &mut Client| {
            client.send(&ack).unwrap();
            let Packet::Text(bytes) = read_packet(server) else { panic!("expected ack") };
            assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap()["type"], "chromium_ack");
        };
        deliver(&mut server, &mut client, &[json!({"type":"ready","workspace":"$2"})]);
        selected(&mut server, &mut client);
        // A frame the server sent before closing the session is handled after
        // poll read `session_closed`: its ack would only earn `no_session`.
        let events = deliver(&mut server, &mut client, &[
            json!({"type":"storage_status","status":null}),
            json!({"type":"session_closed","workspace":"$2"}),
        ]);
        assert_eq!(events.len(), 2);
        for message in &unrouted {
            client.send(message).unwrap();
        }
        assert_eq!(server.read().unwrap_err().kind(), io::ErrorKind::WouldBlock);
        // Server commands and requests that report their own replies still go out.
        client.send(&json!({"type":"resource_subscription","enabled":true})).unwrap();
        assert!(matches!(read_packet(&mut server), Packet::Text(_)));
        client.request_async(json!({"type":"terminal_asset_request","session":7,"asset":"a"})).unwrap();
        assert!(matches!(read_packet(&mut server), Packet::Text(_)));
        deliver(&mut server, &mut client, &[json!({"type":"session_switched","workspace":"$3"})]);
        selected(&mut server, &mut client);
        // A remote client has no session until it selects one.
        deliver(&mut server, &mut client, &[json!({"type":"ready","workspace":""})]);
        client.send(&ack).unwrap();
        assert_eq!(server.read().unwrap_err().kind(), io::ErrorKind::WouldBlock);
    }

    #[test]
    fn outgoing_ime_input_waits_for_the_session_switch_result() {
        for (kind, switched) in [("session_switch", true), ("session_new", false)] {
            let directory = tempfile::tempdir().unwrap();
            let paths = crate::server::Paths::in_directory(directory.path().into()).unwrap();
            let socket = paths.directory.join("pending-switch");
            let listener = ipc::bind(&socket).unwrap();
            let peer = ipc::Peer::new(ipc::connect(&format!("ipc://{}", socket.display())).unwrap());
            let mut server = ipc::Peer::new(ipc::accept(&listener).unwrap());
            let mut client = Client::new(ClientTransport::Local(peer));
            let pane = SessionId(7);
            client.input_with_commit(pane, "한".as_bytes(), true).unwrap();
            assert!(matches!(read_packet(&mut server), Packet::Binary(_)));
            client.input(pane, b"held").unwrap();
            let id = client.request_async(json!({"type":kind, "name":"target"})).unwrap();
            assert!(matches!(read_packet(&mut server), Packet::Text(_)));

            // The old pane echoes after the server has received the request.
            client.ime_delivery.get_mut(&7).unwrap().output_received();
            client.poll().unwrap();
            assert!(matches!(server.read(), Err(e) if e.kind() == io::ErrorKind::WouldBlock),
                "input escaped onto the connection behind {kind}");
            client.input(SessionId(8), b"stale").unwrap();
            if switched {
                server.send(Packet::Text(br#"{"type":"session_switched","workspace":"$2"}"#.to_vec())).unwrap();
            }
            let reply = json!({"type": if switched { "result" } else { "error" }, "request":id});
            server.send(Packet::Text(serde_json::to_vec(&reply).unwrap())).unwrap();
            let deadline = Instant::now() + Duration::from_secs(2);
            while !client.has_reply(id) {
                assert!(Instant::now() < deadline);
                client.poll().unwrap();
            }
            if !switched {
                let Packet::Binary(bytes) = read_packet(&mut server) else { panic!("expected held input") };
                assert!(bytes.ends_with(b"held"));
            }
            assert!(matches!(server.read(), Err(e) if e.kind() == io::ErrorKind::WouldBlock));
            client.input(pane, b"new").unwrap();
            let Packet::Binary(bytes) = read_packet(&mut server) else { panic!("expected new input") };
            assert!(bytes.ends_with(b"new"));
        }
    }

    #[test]
    fn canceling_the_newest_switch_still_waits_for_its_wire_reply() {
        let directory = tempfile::tempdir().unwrap();
        let paths = crate::server::Paths::in_directory(directory.path().into()).unwrap();
        let socket = paths.directory.join("canceled-switch");
        let listener = ipc::bind(&socket).unwrap();
        let peer = ipc::Peer::new(ipc::connect(&format!("ipc://{}", socket.display())).unwrap());
        let mut server = ipc::Peer::new(ipc::accept(&listener).unwrap());
        let mut client = Client::new(ClientTransport::Local(peer));
        let first = client.request_async(json!({"type":"session_switch", "name":"first"})).unwrap();
        let last = client.request_async(json!({"type":"session_new", "name":"last"})).unwrap();
        client.cancel_request(last);
        for _ in 0..2 {
            assert!(matches!(read_packet(&mut server), Packet::Text(_)));
        }
        let reply = |server: &mut ipc::Peer, request| {
            let packet = json!({"type":"result", "request":request});
            server.send(Packet::Text(serde_json::to_vec(&packet).unwrap())).unwrap();
        };
        let deadline = Instant::now() + Duration::from_secs(2);
        reply(&mut server, first);
        while !client.has_reply(first) {
            assert!(Instant::now() < deadline);
            client.poll().unwrap();
        }
        client.input(SessionId(7), b"stale").unwrap();
        assert!(matches!(server.read(), Err(e) if e.kind() == io::ErrorKind::WouldBlock));
        reply(&mut server, last);
        while !client.input_target.accepts_input() {
            assert!(Instant::now() < deadline);
            client.poll().unwrap();
        }
        assert!(!client.has_reply(last));
        client.input(SessionId(7), b"new").unwrap();
        let Packet::Binary(bytes) = read_packet(&mut server) else { panic!("expected input") };
        assert!(bytes.ends_with(b"new"));
    }

    #[test]
    fn session_switched_drops_stale_ime_input_subscriptions_and_resync() {
        let directory = tempfile::tempdir().unwrap();
        let paths = crate::server::Paths::in_directory(directory.path().into()).unwrap();
        let socket = paths.directory.join("switch-stale-input");
        let listener = ipc::bind(&socket).unwrap();
        let peer = ipc::Peer::new(ipc::connect(&format!("ipc://{}", socket.display())).unwrap());
        let mut server = ipc::Peer::new(ipc::accept(&listener).unwrap());
        let mut client = Client::new(ClientTransport::Local(peer));
        client.subscribe(&[SessionId(7)]).unwrap();
        let _ = client.poll().unwrap();
        let _ = read_packet(&mut server);

        // Queue post-IME input behind a pending commit for pane 7.
        client.input_with_commit(SessionId(7), b"a", true).unwrap();
        let _ = read_packet(&mut server);
        client.input_with_commit(SessionId(7), b"b", false).unwrap();
        assert_eq!(client.ime_delivery[&7].pending_bytes(), 1);
        assert_eq!(server.read().unwrap_err().kind(), io::ErrorKind::WouldBlock);

        // Switching sessions clears subscriptions and queued IME input, and
        // suppresses resync for a late replica error from the outgoing pane.
        let gap = json!({
            "type":"terminal", "session":7, "columns":20, "rows":5,
            "limits":graffitty_terminal_core::TerminalLimits::default(),
            "scene":{"revision":4,"base":3,"snapshot":false,"replace":false,
                     "offset":0,"total":1,"graphics_bytes":0,"commit":true}
        });
        server.send(Packet::Text(br#"{"type":"session_switched","workspace":"$2"}"#.to_vec())).unwrap();
        server.send(Packet::Binary(graffitty_protocol::pack(&gap, b"x").unwrap())).unwrap();

        let deadline = Instant::now() + Duration::from_secs(2);
        let mut saw_switched = false;
        let mut saw_replica_error = false;
        while !(saw_switched && saw_replica_error) {
            assert!(Instant::now() < deadline);
            for event in client.poll().unwrap() {
                if matches!(&event, Event::Message(v) if v["type"] == "session_switched") {
                    saw_switched = true;
                }
                if matches!(&event, Event::Message(v) if v["type"] == "terminal_replica_error" && v["session"] == 7) {
                    saw_replica_error = true;
                }
            }
            std::thread::yield_now();
        }
        assert!(client.subscribed().is_empty());
        assert!(client.ime_delivery.is_empty());
        assert_eq!(server.read().unwrap_err().kind(), io::ErrorKind::WouldBlock);

        // Explicitly dropping IME input for a transferred pane also prevents flushing.
        client.input_with_commit(SessionId(9), b"x", true).unwrap();
        let _ = read_packet(&mut server);
        client.input_with_commit(SessionId(9), b"y", false).unwrap();
        client.drop_ime_input(SessionId(9));
        let _ = client.poll().unwrap();
        assert!(client.ime_delivery.is_empty());
        assert_eq!(server.read().unwrap_err().kind(), io::ErrorKind::WouldBlock);
    }

    #[test]
    fn overlapping_session_switches_hold_input_until_newest_switch_reply() {
        let directory = tempfile::tempdir().unwrap();
        let paths = crate::server::Paths::in_directory(directory.path().into()).unwrap();
        let socket = paths.directory.join("overlapping-switch");
        let listener = ipc::bind(&socket).unwrap();
        let peer = ipc::Peer::new(ipc::connect(&format!("ipc://{}", socket.display())).unwrap());
        let mut server = ipc::Peer::new(ipc::accept(&listener).unwrap());
        let mut client = Client::new(ClientTransport::Local(peer));

        let first = client.request_async(json!({"type":"session_switch", "name":"$2"})).unwrap();
        let second = client.request_async(json!({"type":"session_switch", "name":"$1"})).unwrap();
        for _ in 0..2 {
            assert!(matches!(read_packet(&mut server), Packet::Text(_)));
        }

        // First switch completes on the wire while the newer switch back to $1 is still pending.
        let deadline = Instant::now() + Duration::from_secs(2);
        server.send(Packet::Text(br#"{"type":"session_switched","workspace":"$2"}"#.to_vec())).unwrap();
        let reply_first = json!({"type":"result", "request":first});
        server.send(Packet::Text(serde_json::to_vec(&reply_first).unwrap())).unwrap();
        while !client.has_reply(first) {
            assert!(Instant::now() < deadline);
            client.poll().unwrap();
        }
        assert!(!client.input_target.accepts_input(), "earlier switch reply must not reopen input");
        client.input(SessionId(7), b"stale").unwrap();
        assert_eq!(server.read().unwrap_err().kind(), io::ErrorKind::WouldBlock);

        // Newer switch back to $1 completes and restores input delivery.
        server.send(Packet::Text(br#"{"type":"session_switched","workspace":"$1"}"#.to_vec())).unwrap();
        let reply_second = json!({"type":"result", "request":second});
        server.send(Packet::Text(serde_json::to_vec(&reply_second).unwrap())).unwrap();
        while !client.has_reply(second) {
            assert!(Instant::now() < deadline);
            client.poll().unwrap();
        }
        assert!(client.input_target.accepts_input());
        client.input(SessionId(7), b"fresh").unwrap();
        let Packet::Binary(bytes) = read_packet(&mut server) else { panic!("expected input") };
        assert!(bytes.ends_with(b"fresh"));
    }

    #[test]
    fn tab_switch_suppresses_late_resync_for_unsubscribed_pane_and_keeps_active_pane() {
        let directory = tempfile::tempdir().unwrap();
        let paths = crate::server::Paths::in_directory(directory.path().into()).unwrap();
        let socket = paths.directory.join("tab-switch-resync");
        let listener = ipc::bind(&socket).unwrap();
        let peer = ipc::Peer::new(ipc::connect(&format!("ipc://{}", socket.display())).unwrap());
        let mut server = ipc::Peer::new(ipc::accept(&listener).unwrap());
        let mut client = Client::new(ClientTransport::Local(peer));

        client.subscribe(&[SessionId(7)]).unwrap();
        let _ = read_packet(&mut server);
        // Switch tabs within the same session: pane 7 is unsubscribed, pane 8 is active.
        client.subscribe(&[SessionId(8)]).unwrap();
        let Packet::Text(sub) = read_packet(&mut server) else { panic!("expected subscribe") };
        assert_eq!(serde_json::from_slice::<Value>(&sub).unwrap(), json!({"type":"subscribe","sessions":[8]}));

        let gap = |id: u64| json!({
            "type":"terminal", "session":id, "columns":20, "rows":5,
            "limits":graffitty_terminal_core::TerminalLimits::default(),
            "scene":{"revision":4,"base":3,"snapshot":false,"replace":false,
                     "offset":0,"total":1,"graphics_bytes":0,"commit":true}
        });
        server.send(Packet::Binary(graffitty_protocol::pack(&gap(7), b"x").unwrap())).unwrap();
        server.send(Packet::Binary(graffitty_protocol::pack(&gap(8), b"y").unwrap())).unwrap();

        let deadline = Instant::now() + Duration::from_secs(2);
        let mut errors = Vec::new();
        while errors.len() < 2 {
            assert!(Instant::now() < deadline);
            for event in client.poll().unwrap() {
                if let Event::Message(v) = event && v["type"] == "terminal_replica_error" {
                    errors.push(v["session"].as_u64().unwrap());
                }
            }
            std::thread::yield_now();
        }
        assert_eq!(errors, [7, 8]);
        let Packet::Text(resync) = read_packet(&mut server) else { panic!("expected active pane resync") };
        assert_eq!(serde_json::from_slice::<Value>(&resync).unwrap(), json!({"type":"terminal_resync","session":8}));
        assert_eq!(server.read().unwrap_err().kind(), io::ErrorKind::WouldBlock);
    }

    #[test]
    fn session_switched_after_session_closed_in_same_batch_restores_input() {
        let directory = tempfile::tempdir().unwrap();
        let paths = crate::server::Paths::in_directory(directory.path().into()).unwrap();
        let socket = paths.directory.join("close-superseded-by-switch");
        let listener = ipc::bind(&socket).unwrap();
        let peer = ipc::Peer::new(ipc::connect(&format!("ipc://{}", socket.display())).unwrap());
        let mut server = ipc::Peer::new(ipc::accept(&listener).unwrap());
        let mut client = Client::new(ClientTransport::Local(peer));

        // Exceed Client::poll_inner's 128-packet receive budget so `session_closed`
        // and `session_switched("$2")` land in separate polls.
        server.send(Packet::Text(br#"{"type":"session_closed","workspace":"$1"}"#.to_vec())).unwrap();
        for id in 1..=130u64 {
            let ack = json!({"type":"ack","request":id});
            server.send(Packet::Text(serde_json::to_vec(&ack).unwrap())).unwrap();
        }
        server.send(Packet::Text(br#"{"type":"session_switched","workspace":"$2"}"#.to_vec())).unwrap();
        server.send(Packet::Text(br#"{"type":"ack","request":131}"#.to_vec())).unwrap();

        let first = client.poll().unwrap();
        let saw_closed = first.iter().any(|event| matches!(event, Event::Message(v) if v["type"] == "session_closed"));
        let saw_switched_early = first.iter().any(|event| matches!(event, Event::Message(v) if v["type"] == "session_switched"));
        assert!(saw_closed && !saw_switched_early, "first poll must stop before session_switched across the receive budget");
        assert!(!client.input_target.selected() && !client.input_target.accepts_input());
        client.input(SessionId(7), b"stale").unwrap();
        assert_eq!(server.read().unwrap_err().kind(), io::ErrorKind::WouldBlock);

        let deadline = Instant::now() + Duration::from_secs(2);
        let mut saw_switched = false;
        while !saw_switched {
            assert!(Instant::now() < deadline);
            match server.flush() {
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => {}
                result => result.unwrap(),
            }
            for event in client.poll().unwrap() {
                if let Event::Message(v) = event
                    && v["type"] == "session_switched"
                    && v["workspace"] == "$2"
                {
                    saw_switched = true;
                }
            }
            std::thread::yield_now();
        }
        assert!(client.input_target.selected() && client.input_target.accepts_input());
        client.input(SessionId(7), b"fresh").unwrap();
        let Packet::Binary(bytes) = read_packet(&mut server) else { panic!("expected input after switch") };
        assert!(bytes.ends_with(b"fresh"));
    }

    #[test]
    fn layout_applied_flushes_in_same_poll_after_scene_delivery_and_not_twice() {
        let directory = tempfile::tempdir().unwrap();
        let paths = crate::server::Paths::in_directory(directory.path().into()).unwrap();
        let socket = paths.directory.join("layout-same-poll");
        let listener = ipc::bind(&socket).unwrap();
        let peer = ipc::Peer::new(ipc::connect(&format!("ipc://{}", socket.display())).unwrap());
        let mut server = ipc::Peer::new(ipc::accept(&listener).unwrap());
        let mut client = Client::new(ClientTransport::Local(peer));
        let header = json!({
            "type":"terminal", "session":7, "columns":20, "rows":5,
            "limits":graffitty_terminal_core::TerminalLimits::default(),
            "scene":{"revision":1,"base":0,"snapshot":true,
                     "replace":false,"offset":0,"total":1,"graphics_bytes":0,"commit":true}
        });
        let packet = graffitty_protocol::pack(&header, b"a").unwrap();
        server.send(Packet::Binary(packet)).unwrap();
        server.send(Packet::Text(br#"{"type":"layout_applied","edit":8,"revision":8}"#.to_vec())).unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match server.flush() {
                Ok(()) => break,
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                    assert!(Instant::now() < deadline);
                    std::thread::yield_now();
                }
                Err(err) => panic!("flush failed: {err}"),
            }
        }
        let first = client.poll().unwrap();
        assert!(first.is_empty(), "layout_applied must wait while the preceding scene is unprepared or undelivered");
        assert_eq!(client.after_scenes.len(), 1);
        while client.scene_worker.in_flight.load(std::sync::atomic::Ordering::Acquire) != 0
            || client.scene_worker.ready.load(std::sync::atomic::Ordering::Acquire) == 0
        {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        let delivered = client.poll().unwrap();
        assert_eq!(delivered.len(), 2, "scene delivery and deferred layout_applied must flush in the same poll");
        assert!(matches!(&delivered[0], Event::Scene { session: SessionId(7), commit } if commit.revision == 1));
        assert!(matches!(&delivered[1], Event::Message(v) if v["type"] == "layout_applied" && v["edit"] == 8));
        assert!(client.after_scenes.is_empty());
        assert!(client.scene_worker.idle());
        assert!(client.poll().unwrap().is_empty(), "idle poll must not emit layout_applied twice");
    }
}
