//! Connects one AGY conversation to its pane's graph inbox.
//!
//! Each message is handed out at most once per process. Lifecycle events and
//! acknowledgements wait in order while the server is unreachable.
use graffitty_graph_protocol::{Client, MAX_REQUEST, Rpc};
use graffitty_workspace_core::graph::message_prompt;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const PROVIDER: &str = "antigravity";
const RPC_TIMEOUT: Duration = Duration::from_secs(2);
/// The server marks an inbox agent offline after 15 seconds without one.
const HEARTBEAT: Duration = Duration::from_secs(5);
const FALLBACK: Duration = Duration::from_millis(500);
const RETRY_MIN: Duration = Duration::from_secs(1);
const RETRY_MAX: Duration = Duration::from_secs(10);
const MAX_REJECTIONS: u8 = 3;
const RECEIVED: &str = "received in conversation";
const UNCONFIRMED: &str = "failed: Antigravity delivery unconfirmed; not resent";

enum Failure {
    /// The server answered and refused the request.
    Rejected(String),
    /// The server may or may not have applied the request.
    Unreachable,
}

struct Request {
    method: &'static str,
    params: Value,
    rejections: u8,
}

/// A message given to the sender whose admission is still unknown.
struct Pending {
    event_id: String,
    /// First prompt line. It holds the event and run IDs.
    header: String,
}

pub(super) struct Graph {
    /// `None` outside a Graffitty pane, where every call is a no-op.
    rpc: Option<Box<dyn Rpc + Send>>,
    id: String,
    pid: u32,
    transcript: PathBuf,
    /// How a checkpoint relaunches this conversation.
    restore: Option<Value>,
    registered: bool,
    /// A later registration must restore the status and run it resets.
    registered_before: bool,
    ended: bool,
    idle: bool,
    turn: Option<String>,
    last_completion: Option<String>,
    pending: Option<Pending>,
    /// Every event ever handed out, with the receipt to repeat if it reappears.
    handled: HashMap<String, &'static str>,
    outbox: VecDeque<Request>,
    heartbeat_at: Option<Instant>,
    poll_at: Option<Instant>,
    watching: bool,
    retry_at: Option<Instant>,
    retry_delay: Duration,
}

impl Graph {
    /// `pid` is the long-lived AGY client in this pane, not a hook or server.
    /// `transcript` must be absolute: the server opens it for `graph.read`.
    pub(super) fn new(id: &str, pid: u32, transcript: &Path, restore: Option<Value>) -> Self {
        let rpc = Client::from_env()
            .ok()
            .map(|client| Box::new(client.with_timeout(RPC_TIMEOUT)) as Box<dyn Rpc + Send>);
        Self {
            restore,
            ..Self::with_rpc(id, pid, transcript, rpc)
        }
    }

    fn with_rpc(id: &str, pid: u32, transcript: &Path, rpc: Option<Box<dyn Rpc + Send>>) -> Self {
        Self {
            rpc,
            id: id.into(),
            pid,
            transcript: transcript.into(),
            restore: None,
            registered: false,
            registered_before: false,
            ended: false,
            idle: true,
            turn: None,
            last_completion: None,
            pending: None,
            handled: HashMap::new(),
            outbox: VecDeque::new(),
            heartbeat_at: None,
            poll_at: None,
            watching: false,
            retry_at: None,
            retry_delay: RETRY_MIN,
        }
    }

    pub(super) fn notify(&mut self, change: super::watch::Change) {
        if change.changed || self.watching != change.online {
            self.poll_at = None;
        }
        if change.ready {
            // A new subscription may belong to a restarted server.
            self.heartbeat_at = None;
        }
        self.watching = change.online;
    }

    pub(super) fn delay(&self) -> Duration {
        let now = Instant::now();
        if let Some(at) = self.retry_at {
            return at.saturating_duration_since(now);
        }
        let mut delay = self
            .heartbeat_at
            .map_or(HEARTBEAT, |at| at.saturating_duration_since(now));
        if self.idle && !self.pending() {
            if let Some(at) = self.poll_at {
                delay = delay.min(at.saturating_duration_since(now));
            }
        }
        delay
    }

    /// Returns the next full prompt to submit. The caller must then see it in
    /// [`Self::submitted`] or call [`Self::failed`]; no other message is
    /// returned until one of them happens.
    pub(super) fn tick(&mut self, idle: bool) -> Option<String> {
        self.tick_at(idle, Instant::now())
    }

    fn tick_at(&mut self, idle: bool, now: Instant) -> Option<String> {
        if !self.active() {
            return None;
        }
        self.observe(idle);
        if !self.sync(now)
            || !idle
            || self.pending.is_some()
            || self.poll_at.is_some_and(|at| now < at)
        {
            return None;
        }
        // Reconcile at the heartbeat even if a notification went missing.
        self.poll_at = Some(now + if self.watching { HEARTBEAT } else { FALLBACK });
        let inbox = self.call("graph.inbox", json!({}), now).ok()?;
        for event in inbox["events"].as_array()? {
            let Some(event_id) = event["event_id"].as_str().filter(|id| !id.is_empty()) else {
                continue;
            };
            // A server restored from an older snapshot can list it again.
            if let Some(status) = self.handled.get(event_id).copied() {
                self.queue_ack(event_id, status);
                continue;
            }
            // Check the wire and the user's typing immediately before handing over.
            let ready = self
                .call("agent.delivery", json!({"event_id":event_id}), now)
                .ok()?;
            if ready["ready"] != true {
                return None;
            }
            let prompt = message_prompt(event);
            self.handled.insert(event_id.into(), UNCONFIRMED);
            self.pending = Some(Pending {
                event_id: event_id.into(),
                header: header(&prompt).into(),
            });
            return Some(prompt);
        }
        None
    }

    /// Whether a returned message still awaits `submitted` or `failed`.
    pub(super) fn pending(&self) -> bool {
        self.pending.is_some()
    }

    /// Reports a prompt AGY accepted, whether typed by the user or delivered.
    pub(super) fn submitted(&mut self, prompt: &str) {
        self.submitted_at(prompt, Instant::now());
    }

    fn submitted_at(&mut self, prompt: &str, now: Instant) {
        // One turn can invoke the model several times with the same prompt.
        if !self.active() || prompt.trim().is_empty() || self.turn.as_deref() == Some(prompt) {
            return;
        }
        if let Some(pending) = self
            .pending
            .take_if(|pending| pending.header == header(prompt))
        {
            self.handled.insert(pending.event_id.clone(), RECEIVED);
            self.queue_ack(&pending.event_id, RECEIVED);
        }
        self.idle = false;
        self.turn = Some(prompt.into());
        self.last_completion = None;
        self.queue_event("UserPromptSubmit", json!({"prompt":prompt}));
        self.sync(now);
    }

    /// Reports the final reply of a turn. A repeated Stop hook has no effect.
    pub(super) fn stopped(&mut self, interrupted: bool) {
        if !self.active() {
            return;
        }
        self.idle = true;
        self.poll_at = None;
        self.turn = None;
        self.queue_event("Stop", json!({
            "outcome":if interrupted { "interrupted" } else { "error" },"completion_id":uuid::Uuid::new_v4().to_string(),
        }));
        self.sync(Instant::now());
    }

    pub(super) fn completed(&mut self, text: &str) {
        self.completed_at(text, Instant::now());
    }

    fn completed_at(&mut self, text: &str, now: Instant) {
        if !self.active() || self.last_completion.as_deref() == Some(text) {
            return;
        }
        self.idle = true;
        self.poll_at = None;
        self.turn = None;
        self.last_completion = Some(text.into());
        // Every retry keeps this ID, so the server emits one completion.
        self.queue_event("Stop", json!({
            "text":text, "outcome":"completed", "completion_id":uuid::Uuid::new_v4().to_string(),
        }));
        self.sync(now);
    }

    /// Reports that the sender cannot tell whether AGY accepted the message.
    /// The message leaves the queue and is never handed out again.
    pub(super) fn failed(&mut self) {
        self.failed_at(Instant::now());
    }

    fn failed_at(&mut self, now: Instant) {
        if self.active() && self.fail_pending() {
            self.sync(now);
        }
    }

    /// Makes one attempt to send waiting reports and close the session.
    pub(super) fn end(&mut self) {
        self.end_at(Instant::now());
    }

    fn end_at(&mut self, now: Instant) {
        if !self.active() {
            return;
        }
        self.fail_pending();
        if self.registered_before {
            self.queue_event("SessionEnd", json!({}));
            self.retry_at = None;
            self.sync(now);
        }
        self.ended = true;
        self.outbox.clear();
    }

    fn active(&self) -> bool {
        self.rpc.is_some() && !self.ended
    }

    fn fail_pending(&mut self) -> bool {
        let Some(pending) = self.pending.take() else {
            return false;
        };
        self.queue_ack(&pending.event_id, UNCONFIRMED);
        true
    }

    /// Covers turns without hooks, such as one the user interrupted.
    fn observe(&mut self, idle: bool) {
        if idle == self.idle {
            return;
        }
        self.idle = idle;
        if idle {
            self.turn = None;
        }
        // Only the latest of consecutive waiting status changes matters.
        if self
            .outbox
            .back()
            .is_some_and(|request| is_status(&request.params))
        {
            self.outbox.pop_back();
        }
        self.queue_event(if idle { "Ready" } else { "PreToolUse" }, json!({}));
    }

    fn event(&self, event: &str, mut params: Value) -> Value {
        params["kind"] = json!("agent");
        params["provider"] = json!(PROVIDER);
        params["session_id"] = json!(self.id);
        params["event"] = json!(event);
        fit(params)
    }

    fn queue_event(&mut self, event: &str, params: Value) {
        let params = self.event(event, params);
        self.outbox.push_back(Request {
            method: "agent.event",
            params,
            rejections: 0,
        });
    }

    fn queue_ack(&mut self, event_id: &str, status: &str) {
        self.outbox.push_back(Request {
            method: "graph.ack",
            params: json!({"event_id":event_id,"status":status}),
            rejections: 0,
        });
    }

    /// Registers, renews liveness, then sends the outbox in order.
    fn sync(&mut self, now: Instant) -> bool {
        if self.retry_at.is_some_and(|at| now < at) {
            return false;
        }
        if self.retry_at.take().is_some() {
            // A failed inbox read must retry even without another graph change.
            self.poll_at = None;
        }
        // Check the registration before reporting: a restarted server must
        // relearn this session before it can attribute a turn to its run.
        if self.registered
            && (!self.outbox.is_empty() || self.heartbeat_at.is_none_or(|at| now >= at))
            && !self.heartbeat(now)
        {
            return false;
        }
        loop {
            if !self.registered && !self.register(now) {
                return false;
            }
            let Some(request) = self.outbox.front() else {
                return true;
            };
            let (method, params) = (request.method, request.params.clone());
            match self.call(method, params, now) {
                Ok(reply) => {
                    let sent = self.outbox.pop_front();
                    let ended = sent.is_some_and(|request| request.params["event"] == "SessionEnd");
                    if method == "agent.event" && !ended && reply["transport"] != "inbox" {
                        self.registered = false;
                    }
                }
                // A lost reply already acknowledged it, or its wire was removed.
                Err(Failure::Rejected(message))
                    if method == "graph.ack" && message.contains("Pending event not found") =>
                {
                    self.outbox.pop_front();
                }
                Err(Failure::Rejected(_)) => {
                    // Do not let one refused report block every later one.
                    let request = self.outbox.front_mut().expect("request being sent");
                    request.rejections += 1;
                    if request.rejections >= MAX_REJECTIONS {
                        self.outbox.pop_front();
                    }
                    self.back_off(now);
                    return false;
                }
                Err(Failure::Unreachable) => return false,
            }
        }
    }

    fn heartbeat(&mut self, now: Instant) -> bool {
        match self.call("agent.heartbeat", json!({}), now) {
            Ok(reply) => {
                self.registered = reply["transport"] == "inbox";
                self.heartbeat_at = Some(now + HEARTBEAT);
                true
            }
            Err(Failure::Rejected(_)) => {
                self.back_off(now);
                false
            }
            Err(Failure::Unreachable) => false,
        }
    }

    fn register(&mut self, now: Instant) -> bool {
        let mut start = json!({
            "pid":self.pid, "transport":"inbox", "integrated":true,
            "transcript_path":self.transcript.to_str(),
        });
        if let Some(restore) = &self.restore {
            start["restore"] = restore.clone();
        }
        let start = self.event("SessionStart", start);
        match self.call("agent.event", start, now) {
            Ok(reply) if reply["transport"] == "inbox" => {}
            Err(Failure::Unreachable) => return false,
            Ok(_) | Err(Failure::Rejected(_)) => {
                self.back_off(now);
                return false;
            }
        }
        self.registered = true;
        self.poll_at = None;
        self.heartbeat_at = Some(now + HEARTBEAT);
        let again = std::mem::replace(&mut self.registered_before, true);
        // SessionStart clears the turn's run, and its status on a new server.
        let queued = self
            .outbox
            .iter()
            .any(|request| request.params["event"] == "UserPromptSubmit");
        if again && !self.idle && !queued {
            let params = match &self.turn {
                Some(prompt) => self.event("UserPromptSubmit", json!({"prompt":prompt})),
                None => self.event("PreToolUse", json!({})),
            };
            self.outbox.push_front(Request {
                method: "agent.event",
                params,
                rejections: 0,
            });
        }
        true
    }

    fn call(&mut self, method: &str, params: Value, now: Instant) -> Result<Value, Failure> {
        let Some(rpc) = &self.rpc else {
            return Err(Failure::Unreachable);
        };
        // `response` prefixes a server refusal with its method.
        let result = rpc.call(method, params).map_err(|error| {
            let message = error.to_string();
            if message.starts_with(&format!("{method}: ")) {
                Failure::Rejected(message)
            } else {
                Failure::Unreachable
            }
        });
        match &result {
            Ok(_) => {
                self.retry_at = None;
                self.retry_delay = RETRY_MIN;
            }
            Err(Failure::Unreachable) => self.back_off(now),
            Err(Failure::Rejected(_)) => {}
        }
        result
    }

    /// Time spent waiting for a reply does not count towards the delay.
    fn back_off(&mut self, now: Instant) {
        self.retry_at = Some(now.max(Instant::now()) + self.retry_delay);
        self.retry_delay = (self.retry_delay * 2).min(RETRY_MAX);
    }
}

fn header(prompt: &str) -> &str {
    prompt.trim_start().lines().next().unwrap_or("").trim_end()
}

fn is_status(params: &Value) -> bool {
    matches!(params["event"].as_str(), Some("Ready" | "PreToolUse"))
}

/// Keeps a report below the request limit. The first prompt line identifies
/// its run; a long reply keeps its beginning.
fn fit(mut params: Value) -> Value {
    if params.to_string().len() + 4096 <= MAX_REQUEST {
        return params;
    }
    // JSON escapes can expand one byte to six.
    let limit = MAX_REQUEST / 8;
    if let Some(prompt) = params["prompt"].as_str() {
        params["prompt"] = json!(prefix(header(prompt), limit));
    }
    if let Some(text) = params["text"].as_str() {
        params["text"] = json!(prefix(text, limit));
    }
    params
}

fn prefix(text: &str, limit: usize) -> &str {
    &text[..text.floor_char_boundary(limit)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct Host {
        calls: Vec<(String, Value)>,
        events: Vec<Value>,
        registered: bool,
        blocked: bool,
        down: bool,
        /// Apply the next call to this method, then lose its reply.
        lose: Option<&'static str>,
        reject: Option<&'static str>,
    }
    impl Host {
        fn call(&mut self, method: &str, params: Value) -> graffitty_graph_protocol::Result<Value> {
            if self.down {
                return Err("connection refused".into());
            }
            self.calls.push((method.into(), params.clone()));
            if self.reject == Some(method) {
                return Err(format!("{method}: refused").into());
            }
            let transport = |registered| {
                if registered {
                    json!("inbox")
                } else {
                    Value::Null
                }
            };
            let result = match method {
                "agent.event" => {
                    if params["event"] == "SessionStart" {
                        self.registered = true;
                    }
                    json!({"transport":transport(self.registered)})
                }
                "agent.heartbeat" => json!({"ok":true,"transport":transport(self.registered)}),
                "graph.inbox" => json!({"events":self.events}),
                "agent.delivery" => json!({"ready":!self.blocked}),
                "graph.ack" => {
                    let before = self.events.len();
                    self.events
                        .retain(|event| event["event_id"] != params["event_id"]);
                    if self.events.len() == before {
                        return Err("graph.ack: Pending event not found".into());
                    }
                    json!({"ok":true})
                }
                _ => panic!("unexpected {method}"),
            };
            if self.lose == Some(method) {
                self.lose = None;
                return Err("timed out".into());
            }
            Ok(result)
        }
        fn sent(&self, event: &str) -> Vec<&Value> {
            self.calls
                .iter()
                .map(|(_, params)| params)
                .filter(|params| params["event"] == event)
                .collect()
        }
        fn acks(&self) -> Vec<&Value> {
            self.calls
                .iter()
                .filter(|(method, _)| method == "graph.ack")
                .map(|(_, params)| params)
                .collect()
        }
    }

    fn message(id: &str) -> Value {
        json!({"event_id":id,"run_id":"run-1","source":"t1","source_agent":"Codex","text":format!("task {id}")})
    }

    fn setup(events: &[&str]) -> (Graph, Arc<Mutex<Host>>, Instant) {
        let host = Arc::new(Mutex::new(Host {
            events: events.iter().map(|id| message(id)).collect(),
            ..Host::default()
        }));
        let server = host.clone();
        let rpc = move |method: &str, params: Value| server.lock().unwrap().call(method, params);
        (
            Graph::with_rpc(
                "conversation",
                42,
                Path::new("/conversation/transcript.jsonl"),
                Some(Box::new(rpc)),
            ),
            host,
            Instant::now(),
        )
    }

    fn after(start: Instant, seconds: u64) -> Instant {
        start + Duration::from_secs(seconds)
    }

    #[test]
    fn graph_changes_wake_immediately_and_disconnect_restores_polling() {
        use super::super::watch::Change;
        let (mut graph, host, start) = setup(&[]);
        graph.notify(Change {
            online: true,
            changed: true,
            ready: true,
        });
        assert!(graph.tick_at(true, start).is_none());
        host.lock().unwrap().events.push(message("a"));
        assert!(graph.tick_at(true, after(start, 1)).is_none());
        graph.notify(Change {
            online: true,
            changed: true,
            ready: false,
        });
        assert!(graph.tick_at(true, after(start, 1)).is_some());

        let (mut graph, host, start) = setup(&[]);
        graph.notify(Change {
            online: true,
            changed: true,
            ready: true,
        });
        graph.tick_at(true, start);
        graph.notify(Change {
            online: false,
            changed: false,
            ready: false,
        });
        graph.tick_at(true, start);
        host.lock().unwrap().events.push(message("b"));
        assert!(graph.tick_at(true, start + FALLBACK).is_some());
    }

    #[test]
    fn expired_retry_wakes_the_inbox_once_before_the_heartbeat() {
        let (mut graph, host, start) = setup(&[]);
        graph.watching = true;
        host.lock().unwrap().lose = Some("graph.inbox");
        graph.tick_at(true, start);
        let retry = graph.retry_at.unwrap();
        graph.tick_at(true, retry);
        assert!(graph.retry_at.is_none());
        assert!(graph.delay() > Duration::ZERO);
        let inboxes = host
            .lock()
            .unwrap()
            .calls
            .iter()
            .filter(|(m, _)| m == "graph.inbox")
            .count();
        assert_eq!(inboxes, 2);
    }

    #[test]
    fn registers_the_client_and_delivers_one_message_at_a_time() {
        let (mut graph, host, start) = setup(&["a", "b"]);
        assert!(!graph.pending());
        let prompt = graph.tick_at(true, start).unwrap();
        assert!(graph.pending());
        assert_eq!(prompt, message_prompt(&message("a")));
        {
            let host = host.lock().unwrap();
            let registration = &host.calls[0].1;
            assert_eq!(registration["event"], "SessionStart");
            assert_eq!(registration["kind"], "agent");
            assert_eq!(registration["provider"], "antigravity");
            assert_eq!(registration["session_id"], "conversation");
            assert_eq!(registration["pid"], 42);
            assert_eq!(
                registration["transcript_path"],
                "/conversation/transcript.jsonl"
            );
            assert_eq!(registration["transport"], "inbox");
            assert!(host.acks().is_empty());
        }
        assert!(graph.tick_at(true, after(start, 1)).is_none());
        graph.submitted_at(&prompt, after(start, 2));
        assert!(!graph.pending());
        assert_eq!(
            host.lock().unwrap().acks(),
            [&json!({"event_id":"a","status":RECEIVED})]
        );
        assert!(graph.tick_at(false, after(start, 3)).is_none());
        graph.completed_at("done", after(start, 4));
        assert_eq!(
            graph.tick_at(true, after(start, 5)).unwrap(),
            message_prompt(&message("b"))
        );
    }

    #[test]
    fn interruption_releases_the_next_message_without_completing_the_previous_one() {
        let (mut graph, host, start) = setup(&["a", "b"]);
        let prompt = graph.tick_at(true, start).unwrap();
        graph.submitted_at(&prompt, start);
        graph.stopped(true);
        assert_eq!(
            graph.tick_at(true, after(start, 5)).unwrap(),
            message_prompt(&message("b"))
        );
        let state = host.lock().unwrap();
        let stops = state.sent("Stop");
        assert_eq!(stops.len(), 1);
        assert_eq!(stops[0]["outcome"], "interrupted");
        assert_eq!(state.acks().len(), 1);
    }

    #[test]
    fn another_prompt_does_not_acknowledge_the_message() {
        let (mut graph, host, start) = setup(&["a"]);
        let prompt = graph.tick_at(true, start).unwrap();
        graph.submitted_at("typed by the user", after(start, 1));
        assert!(host.lock().unwrap().acks().is_empty());
        assert_eq!(host.lock().unwrap().sent("UserPromptSubmit").len(), 1);
        graph.submitted_at(&prompt, after(start, 2));
        assert_eq!(host.lock().unwrap().acks().len(), 1);
    }

    #[test]
    fn busy_or_blocked_panes_receive_nothing() {
        let (mut graph, host, start) = setup(&["a"]);
        assert!(graph.tick_at(false, start).is_none());
        assert!(
            !host
                .lock()
                .unwrap()
                .calls
                .iter()
                .any(|(method, _)| method == "graph.inbox")
        );
        host.lock().unwrap().blocked = true;
        assert!(graph.tick_at(true, after(start, 1)).is_none());
        host.lock().unwrap().blocked = false;
        assert!(graph.tick_at(true, after(start, 2)).is_some());
    }

    #[test]
    fn a_lost_delivery_check_hands_the_message_out_once() {
        let (mut graph, host, start) = setup(&["a"]);
        host.lock().unwrap().lose = Some("agent.delivery");
        assert!(graph.tick_at(true, start).is_none());
        assert!(graph.tick_at(true, after(start, 20)).is_some());
        assert!(graph.tick_at(true, after(start, 40)).is_none());
    }

    #[test]
    fn a_lost_acknowledgement_is_retried_without_another_delivery() {
        let (mut graph, host, start) = setup(&["a"]);
        let prompt = graph.tick_at(true, start).unwrap();
        host.lock().unwrap().lose = Some("graph.ack");
        graph.submitted_at(&prompt, after(start, 1));
        assert!(host.lock().unwrap().sent("UserPromptSubmit").is_empty());
        assert!(graph.tick_at(false, after(start, 20)).is_none());
        {
            let host = host.lock().unwrap();
            assert_eq!(host.acks().len(), 2);
            assert_eq!(host.sent("UserPromptSubmit").len(), 1);
        }
        // An older server snapshot restores the message.
        host.lock().unwrap().events.push(message("a"));
        graph.completed_at("done", after(start, 21));
        assert!(graph.tick_at(true, after(start, 22)).is_none());
        assert!(graph.tick_at(true, after(start, 23)).is_none());
        assert!(host.lock().unwrap().events.is_empty());
    }

    #[test]
    fn an_ambiguous_failure_is_reported_and_not_resent() {
        let (mut graph, host, start) = setup(&["a", "b"]);
        graph.tick_at(true, start).unwrap();
        graph.failed_at(after(start, 1));
        assert_eq!(
            host.lock().unwrap().acks(),
            [&json!({"event_id":"a","status":UNCONFIRMED})]
        );
        assert_eq!(
            graph.tick_at(true, after(start, 2)).unwrap(),
            message_prompt(&message("b"))
        );
        graph.failed_at(after(start, 3));
        graph.failed_at(after(start, 4));
        assert_eq!(host.lock().unwrap().acks().len(), 2);
    }

    #[test]
    fn a_retried_stop_keeps_its_id_and_a_repeated_hook_is_ignored() {
        let (mut graph, host, start) = setup(&[]);
        graph.submitted_at("work", start);
        graph.submitted_at("work", start);
        host.lock().unwrap().lose = Some("agent.event");
        graph.completed_at("done", after(start, 1));
        graph.completed_at("done", after(start, 2));
        graph.submitted_at("work", after(start, 20));
        graph.completed_at("done", after(start, 21));
        let host = host.lock().unwrap();
        assert_eq!(host.sent("UserPromptSubmit").len(), 2);
        let ids: Vec<_> = host
            .sent("Stop")
            .iter()
            .map(|stop| stop["completion_id"].clone())
            .collect();
        assert_eq!(ids.len(), 3);
        assert_eq!(ids[0], ids[1]);
        assert_ne!(ids[1], ids[2]);
    }

    #[test]
    fn a_restarted_server_relearns_the_session_and_turn() {
        let (mut graph, host, start) = setup(&[]);
        graph.submitted_at("work", start);
        host.lock().unwrap().registered = false;
        assert!(graph.tick_at(false, after(start, 6)).is_none());
        {
            let host = host.lock().unwrap();
            assert_eq!(host.sent("SessionStart").len(), 2);
            assert_eq!(host.calls.last().unwrap().1["event"], "UserPromptSubmit");
        }
        graph.completed_at("done", after(start, 7));
        assert_eq!(host.lock().unwrap().sent("Stop").len(), 1);
    }

    #[test]
    fn events_wait_in_order_while_the_server_is_down() {
        let (mut graph, host, start) = setup(&[]);
        host.lock().unwrap().down = true;
        graph.submitted_at("work", start);
        graph.completed_at("done", after(start, 20));
        host.lock().unwrap().down = false;
        assert!(graph.tick_at(true, after(start, 40)).is_none());
        let host = host.lock().unwrap();
        let events: Vec<_> = host
            .calls
            .iter()
            .filter_map(|(_, params)| params["event"].as_str())
            .collect();
        assert_eq!(events, ["SessionStart", "UserPromptSubmit", "Stop"]);
    }

    #[test]
    fn heartbeats_continue_during_a_turn() {
        let (mut graph, host, start) = setup(&[]);
        graph.submitted_at("work", start);
        for second in 1..=12 {
            graph.tick_at(false, after(start, second));
        }
        let host = host.lock().unwrap();
        assert_eq!(
            host.calls
                .iter()
                .filter(|(method, _)| method == "agent.heartbeat")
                .count(),
            2
        );
    }

    #[test]
    fn a_refused_report_does_not_block_later_ones() {
        let (mut graph, host, start) = setup(&["a"]);
        let prompt = graph.tick_at(true, start).unwrap();
        host.lock().unwrap().reject = Some("graph.ack");
        graph.submitted_at(&prompt, after(start, 1));
        for step in 1..=4 {
            graph.tick_at(false, after(start, step * 20));
        }
        let host = host.lock().unwrap();
        assert_eq!(host.acks().len(), usize::from(MAX_REJECTIONS));
        assert_eq!(host.sent("UserPromptSubmit").len(), 1);
    }

    #[test]
    fn ending_reports_an_unconfirmed_message_once() {
        let (mut graph, host, start) = setup(&["a"]);
        graph.tick_at(true, start).unwrap();
        graph.end_at(after(start, 1));
        graph.end_at(after(start, 2));
        assert!(graph.tick_at(true, after(start, 3)).is_none());
        let host = host.lock().unwrap();
        assert_eq!(host.acks()[0]["status"], UNCONFIRMED);
        assert_eq!(host.sent("SessionEnd").len(), 1);
        assert_eq!(host.sent("SessionStart").len(), 1);
    }

    #[test]
    fn a_missing_pane_is_harmless() {
        let mut graph = Graph::with_rpc(
            "conversation",
            42,
            Path::new("/conversation/transcript.jsonl"),
            None,
        );
        assert!(graph.tick(true).is_none());
        graph.submitted("work");
        graph.completed("done");
        graph.failed();
        graph.end();
    }

    #[test]
    fn oversized_reports_keep_the_run_header_and_fit() {
        let long = "\u{1}é".repeat(MAX_REQUEST / 3);
        let prompt =
            fit(json!({"prompt":format!("[Graffitty message from t1; event a; run r]\n{long}")}));
        assert_eq!(
            prompt["prompt"],
            "[Graffitty message from t1; event a; run r]"
        );
        assert!(fit(json!({"text":long})).to_string().len() < MAX_REQUEST);
    }
}
