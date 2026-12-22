use crate::{Event, Manifest, Output, Result, Rpc};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::Mutex,
    time::{Duration, Instant},
};

/// How a checkpoint relaunches a node, declared when it starts.
///
/// Never put secret values in the command or environment: keep a reference,
/// such as a credential name in secrets.toml, and resolve the secret again
/// after the relaunch.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize)]
pub struct Restore {
    pub command: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
}
impl Restore {
    /// This process's own command line and working directory.
    pub fn current_process() -> Result<Self> {
        let mut command: Vec<String> = std::env::args().collect();
        if command.is_empty() {
            return Err("Process has no command line".into());
        }
        command[0] = std::env::current_exe()?.to_string_lossy().into_owned();
        Ok(Self {
            command,
            cwd: Some(std::env::current_dir()?.to_string_lossy().into_owned()),
            env: BTreeMap::new(),
        })
    }
}
/// The state a node reported before the checkpoint that relaunched it.
pub fn restored_state() -> Result<Option<Value>> {
    let Some(path) = std::env::var_os("GRAFFITTY_NODE_STATE") else {
        return Ok(None);
    };
    Ok(Some(serde_json::from_slice(&std::fs::read(path)?)?))
}

/// Owns registration lifetime. Dropping it sends SessionEnd, including on errors.
/// UI nodes keep their own loops and use this without adopting the handler runtime.
pub struct Session<R: Rpc> {
    rpc: R,
    heartbeat: Instant,
    identity: Value,
    replay: Mutex<Replay>,
}

/// What a restarted server needs to hold this registration again.
struct Replay {
    /// The exact SessionStart params, identity and explicit pid included.
    start: Value,
    /// The last manifest the host accepted.
    manifest: Option<Value>,
    /// The last state the host accepted; `Some(Null)` once cleared.
    state: Option<Value>,
    /// Set by a lost registration, cleared only by a complete replay, so a
    /// partial failure is retried even after SessionStart alone succeeded.
    pending: bool,
}

/// Only an explicit null transport: the server answers `"inbox"` while it
/// still holds this session's SessionStart registration.
pub(crate) fn registration_lost(reply: &Value) -> bool {
    reply.get("transport").is_some_and(Value::is_null)
}
impl<R: Rpc> Session<R> {
    pub fn start(rpc: R, resume_inbox: bool) -> Result<Self> {
        Self::start_with_provider(rpc, None, resume_inbox)
    }
    /// Providers identify real integrations; a generic node leaves this absent.
    /// Process identity never manufactures a conversation/session reference.
    pub fn start_with_provider(rpc: R, provider: Option<&str>, resume_inbox: bool) -> Result<Self> {
        Self::begin(rpc, provider, resume_inbox, None)
    }
    /// Opt in to checkpoint recovery: a restore runs `restore` in this
    /// node's pane, and `restored_state` returns its last reported state.
    pub fn start_restorable(
        rpc: R,
        provider: Option<&str>,
        resume_inbox: bool,
        restore: &Restore,
    ) -> Result<Self> {
        Self::begin(rpc, provider, resume_inbox, Some(restore))
    }
    fn begin(
        rpc: R,
        provider: Option<&str>,
        resume_inbox: bool,
        restore: Option<&Restore>,
    ) -> Result<Self> {
        let mut event = json!({"kind":"custom","event":"SessionStart",
            "pid":std::process::id(),"resume_inbox":resume_inbox,"transport":"inbox"});
        if let Some(provider) = provider {
            event["provider"] = json!(provider);
        }
        if let Some(restore) = restore {
            event["restore"] = serde_json::to_value(restore)?;
        }
        rpc.call("agent.event", event.clone())?;
        let mut identity = json!({"kind":"custom"});
        if let Some(provider) = provider {
            identity["provider"] = json!(provider);
        }
        Ok(Self::started(rpc, identity, event))
    }
    fn started(rpc: R, identity: Value, start: Value) -> Self {
        Self {
            rpc,
            heartbeat: Instant::now(),
            identity,
            replay: Mutex::new(Replay {
                start,
                manifest: None,
                state: None,
                pending: false,
            }),
        }
    }
    fn replay(&self) -> std::sync::MutexGuard<'_, Replay> {
        self.replay
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    /// Native provider bridges share lifecycle, heartbeat and inbox handling with
    /// custom nodes, while retaining the host's built-in Read/Send/Completed ports.
    pub fn start_agent(rpc: R, provider: &str, fields: Value) -> Result<Self> {
        let mut event = fields.as_object().cloned().ok_or("Expected agent fields")?;
        event.extend(
            json!({"kind":"agent","provider":provider,"event":"SessionStart",
            "transport":"inbox","integrated":true})
            .as_object()
            .unwrap()
            .clone(),
        );
        event.entry("pid").or_insert(json!(std::process::id()));
        let event = Value::Object(event);
        rpc.call("agent.event", event.clone())?;
        Ok(Self::started(
            rpc,
            json!({"kind":"agent","provider":provider}),
            event,
        ))
    }
    pub fn call(&self, method: &str, params: Value) -> Result<Value> {
        self.rpc.call(method, params)
    }
    /// Report lifecycle metadata or a completed turn (Stop). Identity is owned
    /// by this session, and cannot be changed through the supplied fields.
    pub fn event(&self, event: &str, fields: Value) -> Result<Value> {
        let mut params = fields.as_object().cloned().ok_or("Expected event fields")?;
        params.remove("provider");
        params.extend(self.identity.as_object().unwrap().clone());
        params.insert("event".into(), json!(event));
        self.call("agent.event", Value::Object(params))
    }
    /// Keep `state`, any JSON up to 64 KiB, for this node's next relaunch from
    /// a checkpoint; null clears it. Never include secret values.
    pub fn report_state(&self, state: Value) -> Result<()> {
        self.call("agent.checkpoint", json!({"state":state.clone()}))?;
        self.replay().state = Some(state);
        Ok(())
    }
    pub fn register(&self, manifest: &Manifest) -> Result<()> {
        manifest.validate()?;
        self.register_raw(serde_json::to_value(manifest)?)
    }
    /// Accept dynamic application manifests, validated by the same host schema.
    pub fn register_raw(&self, manifest: Value) -> Result<()> {
        let manifest = graffitty_protocol::graph::normalize_manifest(&manifest)?;
        self.call("agent.register", manifest.clone())?;
        self.replay().manifest = Some(manifest);
        Ok(())
    }
    /// Keep the registration alive, at most every 5 seconds. A reply with
    /// `transport: null` means the server restarted and lost it: SessionStart,
    /// the manifest and the last state are sent again (see `recover`). A
    /// failed heartbeat or replay returns its error and is retried when the
    /// next 5 seconds have passed, never sooner.
    pub fn heartbeat(&mut self) -> Result<()> {
        if self.heartbeat.elapsed() < Duration::from_secs(5) {
            return Ok(());
        }
        let result = self
            .call("agent.heartbeat", json!({}))
            .and_then(|reply| self.recover(&reply));
        self.heartbeat = Instant::now();
        result
    }
    /// After a heartbeat `reply`, replay this registration if the server lost
    /// it, or if an earlier replay failed part way, then confirm the inbox
    /// transport is back. Normal replies send nothing.
    pub(crate) fn recover(&self, reply: &Value) -> Result<()> {
        let (start, manifest, state) = {
            let mut replay = self.replay();
            if registration_lost(reply) {
                replay.pending = true;
            }
            if !replay.pending {
                return Ok(());
            }
            (
                replay.start.clone(),
                replay.manifest.clone(),
                replay.state.clone(),
            )
        };
        self.call("agent.event", start)?;
        if let Some(manifest) = manifest {
            self.call("agent.register", manifest)?;
        }
        if let Some(state) = state {
            self.call("agent.checkpoint", json!({"state":state}))?;
        }
        if self.call("agent.heartbeat", json!({}))?["transport"] != "inbox" {
            return Err("Graph registration was not restored".into());
        }
        self.replay().pending = false;
        Ok(())
    }
    /// Look at pending events. They stay queued until `ack` or `forward`.
    pub fn inbox_raw(&self) -> Result<Vec<Value>> {
        self.events("graph.inbox")
    }
    pub fn inbox(&self) -> Result<Vec<Event>> {
        parse(self.inbox_raw()?)
    }
    /// Consume pending events: the host removes them and records them as read
    /// from the inbox. They cannot be acknowledged or forwarded afterwards.
    pub fn take_raw(&self) -> Result<Vec<Value>> {
        self.events("graph.take")
    }
    pub fn take(&self) -> Result<Vec<Event>> {
        parse(self.take_raw()?)
    }
    fn events(&self, method: &str) -> Result<Vec<Value>> {
        self.call(method, json!({}))?["events"]
            .as_array()
            .cloned()
            .ok_or_else(|| "Invalid host inbox response".into())
    }
    pub fn ack(&self, event_id: &str) -> Result<()> {
        self.ack_with_status(event_id, "delivered")
    }
    pub fn ack_with_status(&self, event_id: &str, status: &str) -> Result<()> {
        self.call("graph.ack", json!({"event_id":event_id,"status":status}))?;
        Ok(())
    }
    pub fn forward(&self, event_id: &str, output: &Output) -> Result<Value> {
        output.validate()?;
        self.forward_raw(
            event_id,
            &output.port,
            Value::Object(output.content.clone()),
        )
    }
    /// Start a message on a Send output. Unlike forward, this has no parent
    /// event; an omitted payload is sent as null. The host owns fan-out and limits.
    pub fn emit(
        &self,
        output: &Output,
        run_id: Option<&str>,
        outcome: Option<&str>,
    ) -> Result<Value> {
        output.validate()?;
        let mut params = output.content.clone();
        params.entry("payload").or_insert(Value::Null);
        params.insert("output".into(), json!(output.port));
        if let Some(run_id) = run_id {
            params.insert("run_id".into(), json!(run_id));
        }
        if let Some(outcome) = outcome {
            params.insert("outcome".into(), json!(outcome));
        }
        let result = self.call("graph.emit", Value::Object(params))?;
        if result["status"] != "queued" {
            return Err("Output was not queued".into());
        }
        Ok(result)
    }
    pub fn forward_raw(&self, event_id: &str, output: &str, content: Value) -> Result<Value> {
        let result = self.call(
            "graph.forward",
            json!({"event_id":event_id,"output":output,"content":content}),
        )?;
        if result["status"] != "queued" {
            return Err("Output was not queued; input retained".into());
        }
        Ok(result)
    }
    pub fn progress(
        &self,
        event_id: &str,
        status: &str,
        message: &str,
        details: Value,
    ) -> Result<()> {
        if !["pending", "failed"].contains(&status) {
            return Err("Invalid progress status".into());
        }
        self.call(
            "graph.progress",
            json!({"event_id":event_id,"status":status,"message":message,"details":details}),
        )?;
        Ok(())
    }
}
fn parse(events: Vec<Value>) -> Result<Vec<Event>> {
    events
        .into_iter()
        .map(|v| Ok(serde_json::from_value(v)?))
        .collect()
}
impl<R: Rpc> Drop for Session<R> {
    fn drop(&mut self) {
        let _ = self.event("SessionEnd", json!({}));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, rc::Rc};

    /// Answers heartbeats like the server: `"inbox"` while it holds the
    /// SessionStart registration, null after a restart drops it.
    #[derive(Default)]
    struct Host {
        calls: Vec<(String, Value)>,
        registered: bool,
        unrestorable: bool,
        fail_once: Option<&'static str>,
    }

    fn host() -> (Rc<RefCell<Host>>, impl Fn(&str, Value) -> Result<Value>) {
        let host = Rc::new(RefCell::new(Host::default()));
        let shared = host.clone();
        (host, move |method: &str, params: Value| {
            let mut h = shared.borrow_mut();
            h.calls.push((method.to_owned(), params.clone()));
            if h.fail_once == Some(method) {
                h.fail_once = None;
                return Err("Connection removed".into());
            }
            if method == "agent.event" && params["event"] == "SessionStart" {
                h.registered = true;
            }
            Ok(match method {
                "agent.heartbeat" if h.registered && !h.unrestorable => {
                    json!({"ok":true,"transport":"inbox"})
                }
                "agent.heartbeat" => json!({"ok":true,"transport":null}),
                _ => json!({"ok":true}),
            })
        })
    }

    fn due<R: Rpc>(session: &mut Session<R>) {
        session.heartbeat = Instant::now().checked_sub(Duration::from_secs(6)).unwrap();
    }

    fn methods(host: &Rc<RefCell<Host>>, from: usize) -> Vec<String> {
        host.borrow().calls[from..]
            .iter()
            .map(|(m, _)| m.clone())
            .collect()
    }

    fn restart(host: &Rc<RefCell<Host>>) -> usize {
        let mut h = host.borrow_mut();
        h.registered = false;
        h.calls.len()
    }

    const MANIFEST: &str = r#"{"name":"judge","inputs":[{"id":"in"}],"outputs":[{"id":"out"}]}"#;

    #[test]
    fn normal_heartbeats_send_nothing_else() {
        let (host, rpc) = host();
        let mut session = Session::start(rpc, true).unwrap();
        session
            .register_raw(serde_json::from_str(MANIFEST).unwrap())
            .unwrap();
        for _ in 0..3 {
            due(&mut session);
            session.heartbeat().unwrap();
        }
        assert_eq!(
            methods(&host, 0),
            [
                "agent.event",
                "agent.register",
                "agent.heartbeat",
                "agent.heartbeat",
                "agent.heartbeat"
            ]
        );
        // Only an explicit null is a lost registration.
        assert!(!registration_lost(&json!({"ok":true})));
        assert!(!registration_lost(&json!({"ok":true,"transport":"inbox"})));
        assert!(registration_lost(&json!({"ok":true,"transport":null})));
    }

    #[test]
    fn lost_registration_replays_start_manifest_and_cleared_state() {
        let (host, rpc) = host();
        let restore = Restore {
            command: vec!["/usr/local/bin/judge".into()],
            cwd: Some("/work".into()),
            ..Default::default()
        };
        let mut session =
            Session::start_restorable(rpc, Some("telegram"), false, &restore).unwrap();
        session
            .register_raw(serde_json::from_str(MANIFEST).unwrap())
            .unwrap();
        session.report_state(json!({"cursor":3})).unwrap();
        session.report_state(Value::Null).unwrap();
        let (start, manifest) = {
            let h = host.borrow();
            (h.calls[0].1.clone(), h.calls[1].1.clone())
        };
        let mark = restart(&host);
        due(&mut session);
        session.heartbeat().unwrap();
        let replay = host.borrow().calls[mark..].to_vec();
        assert_eq!(
            methods(&host, mark),
            [
                "agent.heartbeat",
                "agent.event",
                "agent.register",
                "agent.checkpoint",
                "agent.heartbeat"
            ]
        );
        assert_eq!(replay[1].1, start);
        assert_eq!(
            (
                replay[1].1["provider"].clone(),
                replay[1].1["resume_inbox"].clone()
            ),
            (json!("telegram"), json!(false))
        );
        assert_eq!(
            replay[1].1["restore"],
            json!({"command":["/usr/local/bin/judge"],"cwd":"/work"})
        );
        assert_eq!(replay[2].1, manifest);
        assert_eq!(
            replay[3].1,
            json!({"state":null}),
            "a cleared state stays cleared"
        );
        // Throttled and already restored: nothing more.
        let after = host.borrow().calls.len();
        session.heartbeat().unwrap();
        assert_eq!(host.borrow().calls.len(), after);
    }

    #[test]
    fn agent_sessions_replay_their_own_identity_and_explicit_pid() {
        let (host, rpc) = host();
        let mut session =
            Session::start_agent(rpc, "pi", json!({"pid":42,"session_id":"s1"})).unwrap();
        let start = host.borrow().calls[0].1.clone();
        assert_eq!(
            (start["pid"].clone(), start["kind"].clone()),
            (json!(42), json!("agent"))
        );
        let mark = restart(&host);
        due(&mut session);
        session.heartbeat().unwrap();
        assert_eq!(
            methods(&host, mark),
            ["agent.heartbeat", "agent.event", "agent.heartbeat"]
        );
        assert_eq!(host.borrow().calls[mark + 1].1, start);
    }

    #[test]
    fn a_partial_replay_is_retried_after_the_server_answers_inbox_again() {
        let (host, rpc) = host();
        let mut session = Session::start(rpc, true).unwrap();
        session
            .register_raw(serde_json::from_str(MANIFEST).unwrap())
            .unwrap();
        let mark = restart(&host);
        host.borrow_mut().fail_once = Some("agent.register");
        due(&mut session);
        let error = session.heartbeat().unwrap_err();
        assert_eq!(
            error.to_string(),
            "Connection removed",
            "the original error"
        );
        assert_eq!(
            methods(&host, mark),
            ["agent.heartbeat", "agent.event", "agent.register"]
        );
        // A failed replay still waits 5 seconds before the next attempt.
        let mark = host.borrow().calls.len();
        session.heartbeat().unwrap();
        assert_eq!(methods(&host, mark), Vec::<String>::new());
        // SessionStart already landed, so the server says "inbox" now; the
        // manifest is still owed and the whole registration is replayed.
        due(&mut session);
        session.heartbeat().unwrap();
        assert_eq!(
            methods(&host, mark),
            [
                "agent.heartbeat",
                "agent.event",
                "agent.register",
                "agent.heartbeat"
            ]
        );
        let mark = host.borrow().calls.len();
        due(&mut session);
        session.heartbeat().unwrap();
        assert_eq!(methods(&host, mark), ["agent.heartbeat"]);
    }

    #[test]
    fn a_failed_heartbeat_waits_five_seconds_and_then_retries() {
        let (host, rpc) = host();
        let mut session = Session::start(rpc, true).unwrap();
        host.borrow_mut().fail_once = Some("agent.heartbeat");
        due(&mut session);
        let error = session.heartbeat().unwrap_err();
        assert_eq!(
            error.to_string(),
            "Connection removed",
            "the original error"
        );
        let mark = host.borrow().calls.len();
        session.heartbeat().unwrap();
        assert_eq!(
            methods(&host, mark),
            Vec::<String>::new(),
            "no retry before 5 seconds"
        );
        due(&mut session);
        session.heartbeat().unwrap();
        assert_eq!(methods(&host, mark), ["agent.heartbeat"]);
    }

    #[test]
    fn only_accepted_manifests_and_states_are_replayed() {
        let (host, rpc) = host();
        let mut session = Session::start(rpc, true).unwrap();
        host.borrow_mut().fail_once = Some("agent.register");
        assert!(
            session
                .register_raw(serde_json::from_str(MANIFEST).unwrap())
                .is_err()
        );
        host.borrow_mut().fail_once = Some("agent.checkpoint");
        assert!(session.report_state(json!({"cursor":1})).is_err());
        let mark = restart(&host);
        due(&mut session);
        session.heartbeat().unwrap();
        assert_eq!(
            methods(&host, mark),
            ["agent.heartbeat", "agent.event", "agent.heartbeat"]
        );
    }

    #[test]
    fn an_unrestored_registration_is_an_error() {
        let (host, rpc) = host();
        let mut session = Session::start(rpc, true).unwrap();
        host.borrow_mut().unrestorable = true;
        due(&mut session);
        let error = session.heartbeat().unwrap_err();
        assert!(error.to_string().contains("not restored"), "{error}");
    }

    #[test]
    fn sessions_stay_send_and_sync_with_a_thread_safe_transport() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<Session<crate::Client>>();
    }
}
