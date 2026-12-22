//! Join the TUI-owned codex_tui TCP listener to the daemon's per-thread MCP origin.
//! No launch interception, title changes, screen parsing, or tool invocation.
#[cfg(unix)]
use std::os::unix::{fs::{FileTypeExt, MetadataExt}, net::UnixStream};
#[cfg(windows)]
use uds_windows::UnixStream;
use crate::agent_bridge::Result;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
    time::{Duration, Instant},
};
#[cfg(unix)]
use std::{fs, process::Command};
use tungstenite::{Message, WebSocket};

#[derive(Debug)]
struct RpcError(Value);
impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { self.0.fmt(f) }
}
impl std::error::Error for RpcError {}

impl RpcError {
    fn before_first_turn(&self, id: &str) -> bool {
        self.0["code"] == -32600 && self.0["message"].as_str().is_some_and(|message|
            message == format!("thread {id} is not materialized yet; thread/turns/list is unavailable before first user message"))
    }
}

pub struct Rpc {
    socket: WebSocket<UnixStream>,
    id: u64,
    deadline: Instant,
}
impl Rpc {
    pub fn connect(home: &Path) -> Result<Self> {
        let path = home.join("app-server-control/app-server-control.sock");
        #[cfg(unix)]
        let meta = fs::metadata(&path)?;
        #[cfg(unix)]
    if !meta.file_type().is_socket() || meta.uid() != unsafe { libc::geteuid() } {
            return Err("Invalid Codex daemon socket owner/type".into());
        }
        Self::from_stream(UnixStream::connect(path)?)
    }
    fn from_stream(stream: UnixStream) -> Result<Self> {
        stream.set_read_timeout(Some(Duration::from_secs(3)))?;
        stream.set_write_timeout(Some(Duration::from_secs(3)))?;
        let (socket, _) = tungstenite::client("ws://localhost/", stream)?;
        let mut rpc = Self {
            socket,
            id: 0,
            deadline: Instant::now() + Duration::from_secs(12),
        };
        rpc.call("initialize", json!({"clientInfo":{"name":"graffitty_discovery","version":env!("GRAFFITTY_VERSION")},"capabilities":{"experimentalApi":true}}))?;
        rpc.socket.send(Message::Text(
            json!({"method":"initialized"}).to_string().into(),
        ))?;
        Ok(rpc)
    }
    pub fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.id += 1;
        self.socket.send(Message::Text(
            json!({"id":self.id,"method":method,"params":params})
                .to_string()
                .into(),
        ))?;
        loop {
            if Instant::now() >= self.deadline {
                return Err("Codex discovery timed out".into());
            }
            if let Message::Text(text) = self.socket.read()? {
                let response: Value = serde_json::from_str(&text)?;
                if response["id"] == self.id {
                    if let Some(error) = response.get("error") {
                        return Err(RpcError(error.clone()).into());
                    }
                    return Ok(response["result"].clone());
                }
            }
        }
    }
}

#[cfg(any(unix, test))]
fn linux_ports(tcp: &str, inodes: &HashSet<String>) -> HashSet<u16> {
    tcp.lines()
        .skip(1)
        .filter_map(|line| {
            let f: Vec<_> = line.split_whitespace().collect();
            if f.len() < 10 || f[3] != "0A" || !inodes.contains(f[9]) {
                return None;
            }
            let (address, port) = f[1].split_once(':')?;
            if address != "0100007F" {
                return None;
            }
            u16::from_str_radix(port, 16).ok()
        })
        .collect()
}
#[cfg(any(unix, test))]
fn lsof_ports(text: &str) -> HashSet<u16> {
    text.lines()
        .filter_map(|line| line.strip_prefix("n127.0.0.1:")?.parse().ok())
        .collect()
}
#[cfg(windows)]
pub fn listener_ports(pid: i64) -> HashSet<u16> { crate::platform::listener_ports(pid) }
#[cfg(unix)]
pub fn listener_ports(pid: i64) -> HashSet<u16> {
    if let Ok(entries) = fs::read_dir(format!("/proc/{pid}/fd")) {
        let inodes = entries
            .flatten()
            .filter_map(|entry| {
                let path = fs::read_link(entry.path()).ok()?;
                let text = path.to_string_lossy();
                Some(text.strip_prefix("socket:[")?.strip_suffix(']')?.to_owned())
            })
            .collect();
        return linux_ports(
            &fs::read_to_string(format!("/proc/{pid}/net/tcp")).unwrap_or_default(),
            &inodes,
        );
    }
    Command::new(crate::sessions::LSOF)
        .args([
            "-n",
            "-P",
            "-a",
            "-p",
            &pid.to_string(),
            "-iTCP",
            "-sTCP:LISTEN",
            "-Fn",
        ])
        .output()
        .ok()
        .map(|o| lsof_ports(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_default()
}
fn origin_port(origin: &str) -> Option<u16> {
    origin.strip_prefix("http://127.0.0.1:")?.parse().ok()
}

/// Read through the last observed turn, including its final outcome if it was
/// still running at the previous poll. A newly attached thread needs only a baseline.
/// The latest turn, turns that finished since `baseline`, and the graph event
/// IDs of user messages in the turns read. Codex keeps a queued message's
/// client ID on the user message of the turn it starts.
fn turn_updates(rpc: &mut Rpc, thread_id: &str, baseline: Option<&Value>) -> Result<(Value, Vec<Value>, Vec<String>)> {
    let mut cursor = Value::Null;
    let mut pages = HashSet::new();
    let mut latest = Value::Null;
    let mut outcomes = vec![];
    let mut received = vec![];
    'pages: loop {
        let mut params = json!({"threadId":thread_id,"sortDirection":"desc","itemsView":"summary",
            "limit":if baseline.is_some() { 16 } else { 1 }});
        if !cursor.is_null() { params["cursor"] = cursor.clone(); }
        let page = match rpc.call("thread/turns/list", params) {
            Ok(page) => page,
            Err(error) if cursor.is_null() && baseline.is_none_or(Value::is_null)
                && error.downcast_ref::<RpcError>().is_some_and(|e| e.before_first_turn(thread_id)) =>
                return Ok((Value::Null, vec![], vec![])),
            Err(error) => return Err(error),
        };
        for turn in page["data"].as_array().ok_or("Missing turn summaries")? {
            let summary = json!({"id":turn["id"],"status":turn["status"],"error":turn["error"]});
            received.extend(turn["items"].as_array().into_iter().flatten()
                .filter(|item| item["type"] == "userMessage")
                .filter_map(|item| uuid::Uuid::parse_str(item["clientId"].as_str()?).ok())
                .map(|id| id.simple().to_string()));
            if latest.is_null() { latest = summary.clone(); }
            let prior = baseline.filter(|old| old["id"] == turn["id"]);
            if matches!(turn["status"].as_str(), Some("completed" | "failed")) && baseline.is_some()
                && prior.is_none_or(|old| old["status"] != turn["status"]) {
                outcomes.push(summary);
            }
            if baseline.is_none() || prior.is_some() { break 'pages; }
        }
        cursor = page["nextCursor"].clone();
        if cursor.is_null() { break; }
        if !pages.insert(cursor.to_string()) { return Err("Codex turn pagination did not advance".into()); }
    }
    outcomes.reverse();
    Ok((latest, outcomes, received))
}

/// `observed_turn` key of a thread sampled before it wrote a rollout. Codex
/// creates the rollout with the first turn, so such a thread had no turns.
pub(crate) const BEFORE_ROLLOUT: &str = "before_rollout";

/// The `observed_turn` for a thread that has no rollout yet.
pub(crate) fn unwritten_turn() -> Value {
    json!({"before_rollout": true})
}

/// Whether a previous sample proved its thread had no rollout.
pub(crate) fn before_rollout(turn: &Value) -> bool {
    turn[BEFORE_ROLLOUT] == true
}

/// Any unwritten marker, including one retired with `false`. The server keeps
/// a reported `observed_turn` until it is replaced, so a marker is retired, not removed.
pub(crate) fn rollout_marker(turn: &Value) -> bool {
    turn.get(BEFORE_ROLLOUT).is_some()
}

/// Whether Codex itself says the thread has no turns: its pre-message error or
/// an empty, final first page. A missing `path` alone proves nothing.
fn proven_unwritten(rpc: &mut Rpc, thread_id: &str) -> bool {
    let params = json!({"threadId":thread_id,"sortDirection":"desc","itemsView":"summary","limit":1});
    match rpc.call("thread/turns/list", params) {
        Ok(page) => page["data"].as_array().is_some_and(Vec::is_empty) && page["nextCursor"].is_null(),
        Err(error) => error.downcast_ref::<RpcError>().is_some_and(|e| e.before_first_turn(thread_id)),
    }
}

/// What one sample reads about a thread's turns.
#[derive(Debug, PartialEq)]
enum TurnRead {
    /// No rollout, so no turns: report the marker.
    Unwritten,
    /// The rollout appeared after a sample proved there was none. Every turn
    /// is new, but the server ignores outcomes in the sample whose transcript
    /// path changed. Report the path with an empty baseline now; the next
    /// sample lists the turns.
    Materialized,
    /// Turns since the baseline, or only a baseline for a new attachment.
    List,
}

fn turn_read(thread: &Value, baseline: Option<&Value>) -> TurnRead {
    if !thread["path"].is_string() {
        TurnRead::Unwritten
    } else if baseline.is_some_and(before_rollout) {
        TurnRead::Materialized
    } else {
        TurnRead::List
    }
}

/// All loaded root threads with their configured TUI listener origins. Metadata only.
pub fn inventory(rpc: &mut Rpc, baselines: &HashMap<&str, &Value>) -> Result<Vec<Value>> {
    let mut cursor = Value::Null;
    let mut records = vec![];
    let mut pages = HashSet::new();
    loop {
        let page = rpc.call("thread/loaded/list", json!({"limit":100,"cursor":cursor}))?;
        for id in page["data"].as_array().ok_or("Missing loaded thread IDs")? {
            let id = id.as_str().ok_or("Invalid loaded thread ID")?;
            uuid::Uuid::parse_str(id)?;
            let response = rpc.call("thread/read", json!({"threadId":id,"includeTurns":false}))?;
            let thread = &response["thread"];
            if thread["ephemeral"] == true
                || thread["parentThreadId"].is_string()
                || thread["source"].get("subagent").is_some()
            {
                continue;
            }
            let mcp = rpc.call(
                "mcpServerStatus/list",
                json!({"threadId":id,"serverName":"codex_tui","detail":"toolsAndAuthOnly"}),
            )?;
            for server in mcp["data"].as_array().ok_or("Missing MCP inventory")? {
                if server["name"] == "codex_tui" {
                    if let Some(port) = server["httpOrigin"].as_str().and_then(origin_port) {
                        let mut record = json!({"thread":thread,"port":port});
                        // A retired embedded marker is no turn baseline: attach.
                        let baseline = baselines.get(id).copied().filter(|turn| !rollout_marker(turn) || before_rollout(turn));
                        match turn_read(thread, baseline) {
                            // Without that proof, report no turn: the previous
                            // baseline stands, or the next sample attaches.
                            TurnRead::Unwritten => if proven_unwritten(rpc, id) { record["turn"] = unwritten_turn(); },
                            // An explicit null is a zero-turn baseline (see `turn_updates`).
                            TurnRead::Materialized => record["turn"] = Value::Null,
                            TurnRead::List => match turn_updates(rpc, id, baseline) {
                                Ok((latest, outcomes, received)) => {
                                    record["turn"] = latest;
                                    record["turn_outcomes"] = json!(outcomes);
                                    record["received_event_ids"] = json!(received);
                                }
                                Err(error) => record["turn_error"] = json!(error.to_string()),
                            },
                        }
                        records.push(record);
                    }
                }
            }
        }
        cursor = page["nextCursor"].clone();
        if cursor.is_null() {
            return Ok(records);
        }
        if !pages.insert(cursor.to_string()) || pages.len() >= 10 {
            return Err("Codex inventory pagination did not finish".into());
        }
    }
}

pub fn select(records: &[Value], ports: &HashSet<u16>, home: &Path) -> Result<Value> {
    let candidates: Vec<_> = records
        .iter()
        .filter(|r| {
            r["port"]
                .as_u64()
                .is_some_and(|p| p <= 65535 && ports.contains(&(p as u16)))
        })
        .collect();
    if candidates.len() != 1 {
        return Err(format!(
            "Codex listener matches {} main threads; active thread is unresolved",
            candidates.len()
        )
        .into());
    }
    let record = candidates[0];
    let thread = &record["thread"];
    let status = match thread["status"]["type"].as_str().unwrap_or("") {
        "idle" => "idle",
        "active"
            if thread["status"]["activeFlags"]
                .as_array()
                .is_some_and(|flags| flags.iter().any(|flag| matches!(flag.as_str(), Some("waitingOnApproval" | "waitingOnUserInput")))) =>
        {
            "waiting"
        }
        // A quota failure can leave the thread in systemError at the input prompt.
        "systemError" if record["turn"]["status"] == "failed" => "idle",
        "active" => "busy",
        _ => "unknown",
    };
    let mut state = json!({"session_id":thread["id"],"transcript_path":thread["path"],"provider_home":home,
        "status":status,"discovery_transport":"codex_tui_listener","listener_port":record["port"],
        "queue_error":null,"discovery_note":record["turn_error"]});
    // `thread/read` names the thread's configured model. Report only what it states.
    if let Some(model) = graffitty_workspace_core::graph::model_id(&thread["model"]) {
        state["model"] = json!(model);
    }
    if let Some(turn) = record.get("turn") {
        state["observed_turn"] = turn.clone();
        if let Some(outcomes) = record.get("turn_outcomes") { state["turn_outcomes"] = outcomes.clone(); }
        if let Some(received) = record.get("received_event_ids") { state["received_event_ids"] = received.clone(); }
    }
    Ok(state)
}

fn same_binding(found: &Value, target: &Value) -> bool {
    found["session_id"].is_string()
        && found["session_id"] == target["session_id"]
        // Godot's JSON round trip converts integer ports into floating numbers.
        // Every u16 port is exactly representable as f64; compare its value.
        && found["listener_port"].is_number()
        && found["listener_port"].as_f64() == target["listener_port"].as_f64()
}

pub fn verify(target: &Value, home: &Path, pid: i64) -> Result<Rpc> {
    let ports = listener_ports(pid);
    if ports.is_empty() {
        return Err("Codex frontend listener disappeared".into());
    }
    let mut rpc = Rpc::connect(home)?;
    let found = select(&inventory(&mut rpc, &HashMap::new())?, &ports, home)?;
    if !same_binding(&found, target) {
        return Err("Codex frontend thread binding changed".into());
    }
    if crate::sessions::process(pid).ok()
        .is_none_or(|p| target["started"].as_str() != Some(p.started.as_str()))
        || listener_ports(pid) != ports
    {
        return Err("Codex process changed during verification".into());
    }
    Ok(rpc)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn binding_survives_godot_json_numbers_without_accepting_changed_identity() {
        let found = json!({"session_id":"thread-a", "listener_port":50985});
        let round_trip: Value =
            serde_json::from_str(r#"{"session_id":"thread-a","listener_port":50985.0}"#).unwrap();
        assert!(same_binding(&found, &round_trip));
        assert!(same_binding(&found, &found));
        for changed in [
            json!({"session_id":"thread-b", "listener_port":50985.0}),
            json!({"session_id":"thread-a", "listener_port":50986.0}),
            json!({"session_id":"thread-a", "listener_port":50985.5}),
            json!({"session_id":"thread-a", "listener_port":"50985"}),
            json!({"session_id":"thread-a"}),
        ] {
            assert!(!same_binding(&found, &changed));
        }
    }
    #[test]
    fn a_rollout_appearing_after_an_unwritten_sample_defers_its_turns_by_one_sample() {
        let unwritten = json!({"id":"main","path":null});
        let written = json!({"id":"main","path":"/codex/sessions/rollout-main.jsonl"});
        let marker = unwritten_turn();
        assert!(before_rollout(&marker));
        assert_eq!(marker[BEFORE_ROLLOUT], true);
        // No rollout: the marker, whatever came before.
        for baseline in [None, Some(&Value::Null), Some(&marker), Some(&json!({"id":"a","status":"completed"}))] {
            assert_eq!(turn_read(&unwritten, baseline), TurnRead::Unwritten);
        }
        // The path appears after the marker: report it with an empty baseline first.
        assert_eq!(turn_read(&written, Some(&marker)), TurnRead::Materialized);
        // No marker, no shortcut: a first attachment or a known turn reads as before,
        // so a resumed thread's history is never treated as new.
        for baseline in [None, Some(&Value::Null), Some(&json!({"id":"a","status":"completed"})),
            Some(&json!({"before_rollout":false})), Some(&json!({"rollout_offset":0}))] {
            assert_eq!(turn_read(&written, baseline), TurnRead::List);
        }
        // The marker reaches the server as the thread's observed turn, with no outcomes.
        let ports = HashSet::from([54726]);
        let record = json!({"port":54726,"thread":{"id":"main","path":null,"status":{"type":"idle"}},"turn":unwritten_turn()});
        let state = select(&[record], &ports, Path::new("/codex")).unwrap();
        assert_eq!((state["observed_turn"].clone(), state.get("turn_outcomes")), (marker.clone(), None));
        assert!(state["transcript_path"].is_null());
    }

    #[test]
    fn a_thread_without_a_path_is_marked_only_when_codex_says_it_has_no_turns() {
        let main = "11111111-1111-4111-8111-111111111111";
        let (client, server) = UnixStream::pair().unwrap();
        let peer = std::thread::spawn(move || {
            let mut ws = tungstenite::accept(server).unwrap();
            let unwritten = json!({"thread":{"id":main,"path":null,"status":{"type":"idle"}}});
            let written = json!({"thread":{"id":main,"path":"/codex/sessions/rollout-main.jsonl","status":{"type":"idle"}}});
            let pre_message = Err(json!({"code":-32600,"message":format!("thread {main} is not materialized yet; thread/turns/list is unavailable before first user message")}));
            let mut exchanges: Vec<(&str, std::result::Result<Value, Value>)> = vec![("initialize", Ok(json!({})))];
            let rounds: [(Value, Option<std::result::Result<Value, Value>>); 5] = [
                (unwritten.clone(), Some(pre_message.clone())),
                // No path, yet turns: an old thread, not a fresh one.
                (unwritten.clone(), Some(Ok(json!({"data":[{"id":"old","status":"failed"}],"nextCursor":null})))),
                (unwritten.clone(), Some(Err(json!({"code":-32603,"message":"internal"})))),
                (unwritten, Some(Ok(json!({"data":[],"nextCursor":null})))),
                // The path appears after the marker: no turn read in this sample.
                (written, None),
            ];
            for (thread, turns) in rounds {
                exchanges.push(("thread/loaded/list", Ok(json!({"data":[main],"nextCursor":null}))));
                exchanges.push(("thread/read", Ok(thread)));
                exchanges.push(("mcpServerStatus/list", Ok(json!({"data":[{"name":"codex_tui","httpOrigin":"http://127.0.0.1:54726"}]}))));
                if let Some(turns) = turns { exchanges.push(("thread/turns/list", turns)); }
            }
            for (method, result) in exchanges {
                let request: Value = loop {
                    let request: Value = serde_json::from_str(&ws.read().unwrap().into_text().unwrap()).unwrap();
                    if request["method"] != "initialized" { break request; }
                };
                assert_eq!(request["method"], method);
                if method == "thread/turns/list" {
                    assert_eq!(request["params"], json!({"threadId":main,"sortDirection":"desc","itemsView":"summary","limit":1}));
                }
                let reply = match result {
                    Ok(result) => json!({"id":request["id"],"result":result}),
                    Err(error) => json!({"id":request["id"],"error":error}),
                };
                ws.send(Message::Text(reply.to_string().into())).unwrap();
            }
        });
        let mut rpc = Rpc::from_stream(client).unwrap();
        let ports = HashSet::from([54726]);
        let mut sample = |baseline: Option<&Value>| {
            let baselines = baseline.map(|b| HashMap::from([(main, b)])).unwrap_or_default();
            select(&inventory(&mut rpc, &baselines).unwrap(), &ports, Path::new("/codex")).unwrap()
        };
        assert_eq!(sample(None)["observed_turn"], unwritten_turn());
        // Unproven: no observed turn at all, so nothing becomes a zero-turn baseline.
        for _ in 0..2 {
            let state = sample(None);
            assert!(state.get("observed_turn").is_none(), "{state}");
            assert!(state.get("turn_outcomes").is_none());
        }
        let marker = sample(None)["observed_turn"].clone();
        assert_eq!(marker, unwritten_turn());
        let materialized = sample(Some(&marker));
        assert_eq!(materialized["observed_turn"], Value::Null);
        assert_eq!(materialized["transcript_path"], "/codex/sessions/rollout-main.jsonl");
        assert!(materialized.get("turn_outcomes").is_none());
        peer.join().unwrap();
        assert!(rollout_marker(&json!({"before_rollout":false})) && !before_rollout(&json!({"before_rollout":false})));
        assert!(!rollout_marker(&Value::Null) && !rollout_marker(&json!({"rollout_offset":0})));
    }

    #[test]
    fn pre_message_error_identifies_only_the_requested_empty_thread() {
        let msg = "thread a is not materialized yet; thread/turns/list is unavailable before first user message";
        let empty = RpcError(json!({"code":-32600,"message":msg}));
        assert!(empty.before_first_turn("a"));
        assert!(!empty.before_first_turn("b"));
        assert!(!RpcError(json!({"code":-32600,"message":"invalid request"})).before_first_turn("a"));
        assert!(!RpcError(json!({"code":-32603,"message":msg})).before_first_turn("a"));
    }

    #[test]
    fn unix_port_ownership_and_origin_are_exact() {
        let inodes = HashSet::from(["42".to_owned()]);
        let table = "header\n0: 0100007F:D5C6 00000000:0000 0A 0:0 0:0 0 501 0 42\n1: 0100007F:D5C7 00000000:0000 01 0:0 0:0 0 501 0 42\n2: 0100007F:D5C8 00000000:0000 0A 0:0 0:0 0 501 0 99\n";
        assert_eq!(linux_ports(table, &inodes), HashSet::from([54726]));
        assert_eq!(
            lsof_ports("p10404\nf38\nn127.0.0.1:54726\nn*:9999\n"),
            HashSet::from([54726])
        );
        assert_eq!(origin_port("http://127.0.0.1:54726"), Some(54726));
        for bad in [
            "http://evil:54726",
            "http://127.0.0.1:54726/path",
            "https://127.0.0.1:54726",
            "http://127.0.0.1:99999",
        ] {
            assert_eq!(origin_port(bad), None);
        }
    }
    #[test]
    fn origin_join_rejects_ambiguity_and_handles_waiting() {
        let record = json!({"port":54726,"thread":{"id":"main","path":"/rollout","status":{"type":"active","activeFlags":["waitingOnApproval"]}}});
        let home = Path::new("/codex");
        let ports = HashSet::from([54726]);
        assert_eq!(
            select(&[record.clone()], &ports, home).unwrap()["status"],
            "waiting"
        );
        assert!(select(&[record.clone()], &HashSet::from([54727]), home).is_err());
        assert!(select(&[record.clone(), record], &ports, home).is_err());
    }
    #[test]
    fn the_thread_model_is_reported_only_as_codex_states_it() {
        let ports = HashSet::from([54726]);
        let read = |model: Value| {
            let record = json!({"port":54726,"thread":{"id":"main","model":model,"status":{"type":"idle"}}});
            select(&[record], &ports, Path::new("/codex")).unwrap()
        };
        assert_eq!(read(json!("gpt-6.1-codex"))["model"], "gpt-6.1-codex");
        // Absent, empty, ARN or forged values never reach the graph.
        for model in [Value::Null, json!(""), json!("arn:aws:bedrock:model"), json!("gpt; event\n"), json!(7)] {
            assert!(read(model.clone()).get("model").is_none(), "{model}");
        }
    }

    #[test]
    fn input_wait_is_distinct_from_active_work_and_idle() {
        let home = Path::new("/codex");
        let ports = HashSet::from([54726]);
        for (kind, flags, expected) in [
            ("active", json!(["waitingOnUserInput"]), "waiting"),
            ("active", json!(["waitingOnApproval"]), "waiting"),
            ("active", json!([]), "busy"),
            ("active", json!(["otherFlag"]), "busy"),
            ("idle", json!([]), "idle"),
        ] {
            let record = json!({"port":54726,"thread":{"id":"main","status":{"type":kind,"activeFlags":flags}}});
            assert_eq!(select(&[record], &ports, home).unwrap()["status"], expected);
        }
    }

    #[test]
    fn system_error_after_a_failed_turn_stops_working_and_resumes_on_retry() {
        let mut record = json!({"port":54726,"thread":{"id":"main","status":{"type":"systemError"}},
            "turn":{"id":"first","status":"failed","error":{"codexErrorInfo":"usageLimitExceeded"}}});
        let ports = HashSet::from([54726]);
        let read = |record| select(&[record], &ports, Path::new("/codex")).unwrap();
        let stopped = read(record.clone());
        assert_eq!(stopped["status"], "idle");
        assert_eq!(stopped["observed_turn"]["error"]["codexErrorInfo"], "usageLimitExceeded");
        record["thread"]["status"] = json!({"type":"active","activeFlags":[]});
        record["turn"] = json!({"id":"retry","status":"inProgress"});
        assert_eq!(read(record)["status"], "busy");
    }

    #[test]
    fn daemon_protocol_probe_is_metadata_only_and_skips_subagents() {
        let (client, server) = UnixStream::pair().unwrap();
        let peer = std::thread::spawn(move || {
            let mut ws = tungstenite::accept(server).unwrap();
            let main = "11111111-1111-4111-8111-111111111111";
            let child = "22222222-2222-4222-8222-222222222222";
            let exchanges = [
                ("initialize", json!({})),
                (
                    "thread/loaded/list",
                    json!({"data":[main,child],"nextCursor":null}),
                ),
                (
                    "thread/read",
                    json!({"thread":{"id":main,"path":"/fixture/rollout.jsonl","parentThreadId":null,"status":{"type":"active","activeFlags":[]}}}),
                ),
                (
                    "mcpServerStatus/list",
                    json!({"data":[{"name":"codex_tui","httpOrigin":"http://127.0.0.1:54726"}]}),
                ),
                (
                    "thread/turns/list",
                    json!({"data":[{"id":"retry","status":"inProgress","items":[
                        {"type":"userMessage","clientId":"5d093c9f-8a71-4726-b797-f3a4c2aab15b"},
                        {"type":"userMessage","clientId":null},{"type":"agentMessage","id":"m"}]},
                        {"id":"b","status":"completed"},{"id":"a","status":"completed"}],"nextCursor":"older"}),
                ),
                (
                    "thread/turns/list",
                    json!({"data":[{"id":"failed-turn","status":"failed","error":{"message":"Rate limit exceeded"},"items":[]}],"nextCursor":"unused"}),
                ),
                (
                    "thread/read",
                    json!({"thread":{"id":child,"parentThreadId":main}}),
                ),
                ("thread/turns/list", json!({"data":[{"id":"retry","status":"inProgress"}],"nextCursor":null})),
            ];
            let mut turn_pages = 0;
            for (method, result) in exchanges {
                let request: Value = loop {
                    let text = ws.read().unwrap().into_text().unwrap();
                    let request: Value = serde_json::from_str(&text).unwrap();
                    if request["method"] == "initialized" {
                        continue;
                    }
                    break request;
                };
                assert_eq!(request["method"], method);
                if method == "thread/read" {
                    assert_eq!(request["params"]["includeTurns"], false);
                }
                if method == "thread/turns/list" {
                    let mut expected = json!({"threadId":main,"limit":16,"sortDirection":"desc","itemsView":"summary"});
                    if turn_pages == 1 { expected["cursor"] = json!("older"); }
                    assert_eq!(request["params"], expected);
                    turn_pages += 1;
                }
                if method == "mcpServerStatus/list" {
                    assert_eq!(request["params"]["serverName"], "codex_tui");
                }
                ws.send(Message::Text(
                    json!({"id":request["id"],"result":result})
                        .to_string()
                        .into(),
                ))
                .unwrap();
            }
        });
        let mut rpc = Rpc::from_stream(client).unwrap();
        let prior = json!({"id":"failed-turn","status":"inProgress"});
        let records = inventory(&mut rpc, &HashMap::from([("11111111-1111-4111-8111-111111111111", &prior)])).unwrap();
        assert_eq!(records.len(), 1);
        let state = select(&records, &HashSet::from([54726]), Path::new("/codex")).unwrap();
        assert_eq!(state["observed_turn"]["status"], "inProgress");
        // A queued graph message that started a turn is in the conversation.
        assert_eq!(state["received_event_ids"], json!(["5d093c9f8a714726b797f3a4c2aab15b"]));
        assert_eq!(state["turn_outcomes"], json!([{"id":"failed-turn","status":"failed","error":{"message":"Rate limit exceeded"}},
            {"id":"a","status":"completed","error":null},{"id":"b","status":"completed","error":null}]));
        let (_, unchanged, _) = turn_updates(&mut rpc, "11111111-1111-4111-8111-111111111111", state.get("observed_turn")).unwrap();
        assert!(unchanged.is_empty());
        assert!(state["observed_turn"].get("items").is_none());
        assert_eq!(
            select(&records, &HashSet::from([54726]), Path::new("/codex")).unwrap()["status"],
            "busy"
        );
        peer.join().unwrap();
    }
}
