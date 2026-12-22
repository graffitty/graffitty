//! Delivery to verified existing Codex sessions. Preserves the original thread owner.
//!
//! A thread loaded by a reachable owner takes the message directly: `turn/start`
//! when idle, `turn/steer` into the active turn otherwise. An embedded TUI is
//! reachable only through its durable queue. Never read or modify the terminal composer.
use crate::agent_bridge::Result;
use graffitty_protocol::{CodexCancelOutcome, CodexQueueStatus};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// Deliver one graph message to the original thread owner.
pub fn deliver(target: &Value, text: &str, event_id: &str, allow_queue: bool) -> Result<Value> {
    let client_id = uuid::Uuid::parse_str(event_id)?.to_string();
    let input = json!([{"type":"text","text":text,"text_elements":[]}]);
    let (thread, route) = route(target)?;
    match route {
        Route::Owner(mut rpc) => direct(&mut rpc, &thread, &input, &client_id),
        Route::Embedded { .. } if !allow_queue => Ok(json!({"queueFull":true})),
        embedded => queue(&thread, embedded, json!({"input":input,"clientUserMessageId":client_id})),
    }
}

/// One JSON-RPC exchange with the thread's owner.
trait Call {
    fn call(&mut self, method: &str, params: Value) -> Result<Value>;
}
impl Call for crate::codex_discovery::Rpc {
    fn call(&mut self, method: &str, params: Value) -> Result<Value> { crate::codex_discovery::Rpc::call(self, method, params) }
}

/// An explicit JSON-RPC rejection: nothing was accepted. Both transports keep
/// the error object as the message.
fn rejected(error: &str) -> bool {
    serde_json::from_str::<Value>(error).is_ok_and(|reply| reply["code"].is_i64())
}

/// Start or steer a turn on the state `thread/read` reports. Anything unclear
/// sends nothing. A lost reply to a submission might mean it was accepted, so
/// it is never retried; the server marks it unconfirmed without a queue entry.
fn direct(rpc: &mut dyn Call, thread: &str, input: &Value, client_id: &str) -> Result<Value> {
    // An explicit steer rejection (the active turn ended) is read once more.
    for _ in 0..2 {
        let read = rpc.call("thread/read", json!({"threadId":thread,"includeTurns":false}))?;
        let state = &read["thread"];
        if state["id"] != thread {
            return Err("Codex answered for a different thread; no message was sent".into());
        }
        if state["canAcceptDirectInput"] == false {
            return Err("Codex thread does not accept direct input; no message was sent".into());
        }
        let (method, mut params) = match state["status"]["type"].as_str() {
            Some("idle") => ("turn/start", json!({})),
            Some("active") => {
                if state["status"]["activeFlags"].as_array().is_none_or(|flags| !flags.is_empty()) {
                    return Err("Codex is waiting on approval or input; no message was sent".into());
                }
                let page = rpc.call("thread/turns/list",
                    json!({"threadId":thread,"sortDirection":"desc","itemsView":"summary","limit":1}))?;
                let [turn] = page["data"].as_array().ok_or("Missing Codex turn summaries")?.as_slice() else {
                    return Err("Codex reported an active thread without its turn; no message was sent".into());
                };
                if turn["status"] != "inProgress" { continue; }
                let id = turn["id"].as_str().filter(|id| !id.is_empty()).ok_or("Missing Codex turn ID")?;
                ("turn/steer", json!({"expectedTurnId":id}))
            }
            status => return Err(format!("Codex thread is {}; no message was sent", status.unwrap_or("unknown")).into()),
        };
        params["threadId"] = json!(thread);
        params["input"] = input.clone();
        params["clientUserMessageId"] = json!(client_id);
        match rpc.call(method, params) {
            Ok(reply) => {
                let turn = if method == "turn/start" { &reply["turn"]["id"] } else { &reply["turnId"] };
                return Ok(match turn.as_str().filter(|id| !id.is_empty()) {
                    Some(id) => json!({"direct":true,"turnId":id}),
                    None => json!({"direct":true,"acceptanceUnconfirmed":true}),
                });
            }
            Err(error) if method == "turn/steer" && rejected(&error.to_string()) => continue,
            Err(error) if rejected(&error.to_string()) => return Err(error),
            Err(_) => return Ok(json!({"direct":true,"acceptanceUnconfirmed":true})),
        }
    }
    Err("Codex turn kept changing; no message was sent".into())
}

/// Submit through Codex's native queue, for an owner that only reads its queue.
fn queue(thread: &str, route: Route, params: Value) -> Result<Value> {
    send(thread, route, "thread/queue/add", params).or_else(|error| {
        // Both transports preserve explicit JSON-RPC rejections. A lost
        // reply might mean the submission was accepted, so never retry it.
        if queue_full(&error.to_string()) { Ok(json!({"queueFull":true})) } else { Err(error) }
    })
}

fn queue_full(error: &str) -> bool {
    let Ok(reply) = serde_json::from_str::<Value>(error) else { return false };
    reply["code"] == -32600 && reply["message"].as_str().is_some_and(|message| {
        message.strip_prefix("queue cannot contain more than ")
            .and_then(|s| s.strip_suffix(" submissions"))
            .is_some_and(|limit| limit.parse::<usize>().is_ok())
    })
}

pub fn cancel_queue(target: &Value, id: Option<&str>, event: &str) -> Result<Value> {
    let resolved;
    let submission_id = if let Some(id) = id { id } else {
        resolved = match queued_ids(target) {
            Ok(map) => map,
            Err(e) if e.is::<ProcessEnded>() => return Ok(json!(CodexCancelOutcome::ProcessEnded)),
            Err(e) => return Err(e),
        };
        let Some(id) = resolved.get(event) else { return Ok(json!(CodexCancelOutcome::Absent)); };
        id
    };
    let deletion = queue_request(target, "thread/queue/delete", json!({"queuedSubmissionId":submission_id}));
    match &deletion {
        Ok(reply) if reply["deleted"] == true => return Ok(json!(CodexCancelOutcome::Deleted)),
        Ok(reply) if reply["deleted"] == false => return Ok(json!(CodexCancelOutcome::Absent)),
        Err(error) if error.is::<ProcessEnded>() => return Ok(json!(CodexCancelOutcome::ProcessEnded)),
        _ => {}
    }
    // A lost reply can follow an effective delete. Only a complete queue
    // listing for this same verified target can establish absence.
    match queued_ids(target) {
        Ok(ids) if ids.values().all(|id| id != submission_id) => return Ok(json!(CodexCancelOutcome::Absent)),
        Err(error) if error.is::<ProcessEnded>() => return Ok(json!(CodexCancelOutcome::ProcessEnded)),
        _ => {}
    }
    deletion.and_then(|_| Err("Codex did not confirm queue deletion".into()))
}

pub fn queue_status(target: &Value) -> Result<Value> {
    match queued_ids(target) {
        Ok(submissions) => Ok(json!(CodexQueueStatus::Listed { submissions })),
        Err(error) if error.is::<ProcessEnded>() => Ok(json!(CodexQueueStatus::ProcessEnded)),
        Err(error) => Err(error),
    }
}

/// Return a complete queue snapshot; errors must never be treated as an empty queue.
fn queued_ids(target: &Value) -> Result<std::collections::BTreeMap<String, String>> {
    let mut ids = std::collections::BTreeMap::new();
    let mut cursor = Value::Null;
    let mut seen = std::collections::HashSet::new();
    for _ in 0..128 {
        let page = queue_request(target, "thread/queue/list", json!({"cursor":cursor,"limit":100}))?;
        for item in page["data"].as_array().ok_or("Invalid Codex queue response")? {
            let client_id = item["clientUserMessageId"].as_str().ok_or("Missing queued message identity")?;
            let key = uuid::Uuid::parse_str(client_id).map(|id| id.simple().to_string()).unwrap_or_else(|_| client_id.into());
            ids.insert(key,
                item["id"].as_str().ok_or("Missing queued submission ID")?.into());
        }
        cursor = page["nextCursor"].clone();
        if cursor.is_null() { return Ok(ids); }
        let next = cursor.as_str().ok_or("Invalid Codex queue cursor")?;
        if !seen.insert(next.to_owned()) { return Err("Repeated Codex queue cursor".into()); }
    }
    Err("Codex queue snapshot exceeded page limit".into())
}

#[derive(Debug)]
struct ProcessEnded;
impl std::fmt::Display for ProcessEnded {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("Original Codex process ended") }
}
impl std::error::Error for ProcessEnded {}

fn definitely_missing(pid: i64, error: &std::io::Error) -> bool {
    #[cfg(unix)]
    {
        // A missing /proc entry or failed process inventory can reflect access
        // restrictions. Confirm PID absence directly without sending a signal.
        (error.kind() == std::io::ErrorKind::NotFound || error.raw_os_error() == Some(libc::ESRCH))
            && unsafe { libc::kill(pid as libc::pid_t, 0) } == -1
            && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
    }
    #[cfg(windows)]
    {
        let _ = pid;
        // process() maps an exited PID or a confirmed process exit to NotFound.
        error.kind() == std::io::ErrorKind::NotFound
    }
}

fn verified_owner(target: &Value) -> Result<crate::sessions::Process> {
    let pid = target["pid"].as_f64().filter(|n| n.fract() == 0.0 && *n > 0.0 && *n <= i32::MAX as f64)
        .ok_or("Invalid Codex PID")? as i64;
    let birth = target["started"].as_str().filter(|s| !s.is_empty()).ok_or("Codex process start time missing")?;
    match crate::sessions::process(pid) {
        Ok(owner) if owner.pid != pid || owner.started.is_empty() => Err("Could not verify Codex process identity".into()),
        Ok(owner) if owner.started != birth || owner.state == "Z" => Err(ProcessEnded.into()),
        Ok(owner) => Ok(owner),
        Err(e) if definitely_missing(pid, &e) => Err(ProcessEnded.into()),
        Err(e) => Err(e.into()),
    }
}

/// How the verified original owner of the thread is reached.
enum Route {
    /// The owner's own app server, with the thread loaded.
    Owner(crate::codex_discovery::Rpc),
    /// An embedded TUI: only its durable queue store reaches it.
    Embedded { executable: String, home: PathBuf, paths: Vec<PathBuf> },
}

fn route(target: &Value) -> Result<(String, Route)> {
    let thread = target["session_id"].as_str().ok_or("Codex thread not resolved from process evidence")?;
    uuid::Uuid::parse_str(thread)?;
    let owner = verified_owner(target)?;
    let home = Path::new(target["provider_home"].as_str().ok_or("Codex home missing")?);
    if target["discovery_transport"] == "codex_tui_listener" {
        return Ok((thread.into(), Route::Owner(crate::codex_discovery::verify(target, home, owner.pid)?)));
    }
    let paths = crate::sessions::open_paths(owner.pid);
    let lock = home.join("thread-writer-locks").join(format!("{thread}.lock"));
    if target["discovery_transport"] == "codex_embedded" || paths.contains(&lock) {
        let identity = crate::agent_bridge::codex_identity(&paths);
        if identity["session_id"] != thread || identity["provider_home"] != target["provider_home"]
            || !paths.contains(&lock) || crate::sessions::agent_name(&owner.executable) != Some("codex")
            || !Path::new(&owner.executable).is_absolute() {
            return Err("Embedded Codex thread ownership could not be verified".into());
        }
        return Ok((thread.into(), Route::Embedded { executable: owner.executable, home: home.into(), paths }));
    }
    if let Some(reason) = target["queue_error"].as_str() { return Err(reason.into()); }
    if target["integrated"] != true {
        return Err("Codex thread has no verified queue binding; no message was sent".into());
    }
    Ok((thread.into(), Route::Owner(crate::codex_discovery::Rpc::connect(home)?)))
}

fn queue_request(target: &Value, method: &str, params: Value) -> Result<Value> {
    let (thread, route) = route(target)?;
    send(&thread, route, method, params)
}

fn send(thread: &str, route: Route, method: &str, mut params: Value) -> Result<Value> {
    params["threadId"] = json!(thread);
    let (executable, home, paths) = match route {
        Route::Owner(mut rpc) => return rpc.call(method, params),
        Route::Embedded { executable, home, paths } => (executable, home, paths),
    };
    // Codex stores the thread at its first turn; until then no other process
    // can queue into it. Nothing was sent: the server keeps the message.
    if method == "thread/queue/add" && !rollout_open(&paths, thread) {
        return Ok(json!({"threadNotStarted":true}));
    }
    let mut stores = paths.iter().filter(|p| p.file_name().is_some_and(|name| name == "queue_1.sqlite"))
        .filter_map(|p| p.parent()).collect::<Vec<_>>();
    stores.sort();
    stores.dedup();
    let [store] = stores.as_slice() else { return Err("Embedded Codex queue store could not be verified".into()); };
    embedded_queue(&executable, &home, store, method, params)
}

/// Codex keeps a thread's rollout open once its first turn stores it. Only the
/// file name is needed: the first record can be larger than discovery reads.
fn rollout_open(paths: &[std::path::PathBuf], thread: &str) -> bool {
    let suffix = format!("-{thread}.jsonl");
    paths.iter().any(|p| p.file_name().and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with("rollout-") && n.ends_with(&suffix)))
}

/// A short-lived app server opens the same durable queue. Only the original TUI
/// has the thread loaded and can dispatch it. Never start or resume a thread here.
fn embedded_queue(executable: &str, home: &Path, store: &Path, method: &str, params: Value) -> Result<Value> {
    use std::{io::{BufRead, BufReader, Write}, process::{Command, Stdio}, sync::mpsc, time::Duration};
    let mut child = Command::new(executable).args(["app-server", "--listen", "stdio://"])
        .env("CODEX_HOME", home).env("CODEX_SQLITE_HOME", store).current_dir(home)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    let mut input = child.stdin.take().unwrap();
    let output = child.stdout.take().unwrap();
    let request = json!({"id":2,"method":method,"params":params});
    let (done, reply) = mpsc::sync_channel(1);
    let writing_add = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let ambiguous = writing_add.clone();
    std::thread::spawn(move || {
        let exchange = || -> Result<Value> {
            let mut lines = BufReader::new(output).lines();
            for message in [
                json!({"id":1,"method":"initialize","params":{"clientInfo":{"name":"graffitty","version":env!("GRAFFITTY_VERSION")},"capabilities":{"experimentalApi":true}}}),
                json!({"method":"initialized"}), request,
            ] {
                if message["method"] == "thread/queue/add" {
                    writing_add.store(true, std::sync::atomic::Ordering::Release);
                }
                writeln!(input, "{message}")?;
                if message.get("id").is_none() { continue; }
                loop {
                    let line = lines.next().ok_or("Codex queue helper closed its output")??;
                    let response: Value = serde_json::from_str(&line)?;
                    if response["id"] != message["id"] { continue; }
                    if let Some(error) = response.get("error") {
                        writing_add.store(false, std::sync::atomic::Ordering::Release);
                        return Err(error.to_string().into());
                    }
                    if message["id"] == 2 { return Ok(response["result"].clone()); }
                    break;
                }
            }
            Err("Codex queue helper returned no response".into())
        };
        let _ = done.send(exchange().map_err(|e| e.to_string()));
    });
    let result = reply.recv_timeout(Duration::from_secs(10));
    let _ = child.kill();
    let _ = child.wait();
    match result {
        Ok(Ok(value)) => Ok(value),
        _ if ambiguous.load(std::sync::atomic::Ordering::Acquire) => Ok(json!({"acceptanceUnconfirmed":true})),
        Ok(Err(error)) => Err(error.into()),
        Err(_) => Err("Codex queue helper timed out".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_explicit_queue_capacity_rejection_is_retryable() {
        let message = "queue cannot contain more than 100 submissions";
        assert!(queue_full(&json!({"code":-32600,"message":message}).to_string()));
        assert!(!queue_full(&json!({"code":-32600,"message":"invalid thread"}).to_string()));
        assert!(!queue_full(&json!({"code":-32000,"message":message}).to_string()));
        assert!(!queue_full(message));
        assert!(!queue_full("queue helper timed out"));
    }

    /// Replies in order; records every request.
    struct Script(std::collections::VecDeque<std::result::Result<Value, String>>, Vec<(String, Value)>);
    impl Call for Script {
        fn call(&mut self, method: &str, params: Value) -> Result<Value> {
            self.1.push((method.into(), params));
            self.0.pop_front().expect("an unscripted request").map_err(Into::into)
        }
    }

    const THREAD: &str = "00000000-0000-4000-8000-000000000001";
    const CLIENT: &str = "00000000-0000-4000-8000-0000000000aa";

    fn run(replies: Vec<std::result::Result<Value, String>>) -> (std::result::Result<Value, String>, Vec<(String, Value)>) {
        let mut script = Script(replies.into(), vec![]);
        let input = json!([{"type":"text","text":"hi","text_elements":[]}]);
        let result = direct(&mut script, THREAD, &input, CLIENT).map_err(|e| e.to_string());
        assert!(script.0.is_empty(), "unused replies {:?}", script.0);
        (result, script.1)
    }

    fn thread(status: Value) -> std::result::Result<Value, String> {
        Ok(json!({"thread":{"id":THREAD,"status":status,"canAcceptDirectInput":true}}))
    }

    fn turns(id: &str, status: &str) -> std::result::Result<Value, String> {
        Ok(json!({"data":[{"id":id,"status":status}],"nextCursor":null}))
    }

    fn rejection() -> std::result::Result<Value, String> {
        Err(json!({"code":-32600,"message":"expected active turn does not match"}).to_string())
    }

    fn methods(calls: &[(String, Value)]) -> Vec<&str> { calls.iter().map(|(m, _)| m.as_str()).collect() }

    #[test]
    fn an_idle_thread_starts_a_turn_with_the_graph_event_identity() {
        let (result, calls) = run(vec![thread(json!({"type":"idle"})), Ok(json!({"turn":{"id":"turn-1"}}))]);
        assert_eq!(result.unwrap(), json!({"direct":true,"turnId":"turn-1"}));
        assert_eq!(methods(&calls), ["thread/read", "turn/start"]);
        let start = &calls[1].1;
        assert_eq!((start["threadId"].as_str(), start["clientUserMessageId"].as_str()), (Some(THREAD), Some(CLIENT)));
        assert_eq!(start["input"][0]["text"], "hi");
        assert!(start.get("expectedTurnId").is_none());
    }

    #[test]
    fn an_active_thread_steers_only_the_turn_it_reported() {
        let (result, calls) = run(vec![
            thread(json!({"type":"active","activeFlags":[]})), turns("turn-7", "inProgress"), Ok(json!({"turnId":"turn-7"})),
        ]);
        assert_eq!(result.unwrap(), json!({"direct":true,"turnId":"turn-7"}));
        assert_eq!(methods(&calls), ["thread/read", "thread/turns/list", "turn/steer"]);
        assert_eq!(calls[2].1["expectedTurnId"], "turn-7");
        assert_eq!(calls[2].1["clientUserMessageId"], CLIENT);
    }

    #[test]
    fn a_rejected_steer_reads_the_thread_again() {
        let (result, calls) = run(vec![
            thread(json!({"type":"active","activeFlags":[]})), turns("turn-7", "inProgress"), rejection(),
            thread(json!({"type":"idle"})), Ok(json!({"turn":{"id":"turn-8"}})),
        ]);
        assert_eq!(result.unwrap(), json!({"direct":true,"turnId":"turn-8"}));
        assert_eq!(methods(&calls), ["thread/read", "thread/turns/list", "turn/steer", "thread/read", "turn/start"]);
    }

    #[test]
    fn a_lost_reply_is_never_retried() {
        for (status, extra) in [(json!({"type":"idle"}), vec![]), (json!({"type":"active","activeFlags":[]}), vec![turns("t", "inProgress")])] {
            let mut replies = vec![thread(status)];
            replies.extend(extra);
            replies.push(Err("Codex discovery timed out".into()));
            let (result, calls) = run(replies);
            assert_eq!(result.unwrap(), json!({"direct":true,"acceptanceUnconfirmed":true}));
            assert_eq!(calls.iter().filter(|(m, _)| m.starts_with("turn/")).count(), 1);
        }
        // A success without a turn ID cannot be tracked either.
        let (result, _) = run(vec![thread(json!({"type":"idle"})), Ok(json!({}))]);
        assert_eq!(result.unwrap(), json!({"direct":true,"acceptanceUnconfirmed":true}));
    }

    #[test]
    fn an_unclear_thread_sends_nothing() {
        let other = Ok(json!({"thread":{"id":"00000000-0000-4000-8000-000000000002","status":{"type":"idle"}}}));
        let refused = Ok(json!({"thread":{"id":THREAD,"status":{"type":"idle"},"canAcceptDirectInput":false}}));
        let cases: Vec<Vec<std::result::Result<Value, String>>> = vec![
            vec![other],
            vec![refused],
            vec![thread(json!({"type":"notLoaded"}))],
            vec![thread(json!({"type":"systemError"}))],
            vec![thread(json!({"type":"active","activeFlags":["waitingOnApproval"]}))],
            vec![thread(json!({"type":"active"}))],
            vec![thread(json!({"type":"active","activeFlags":[]})), Ok(json!({"data":[]}))],
            // The turn ends between reads both times.
            vec![thread(json!({"type":"active","activeFlags":[]})), turns("a", "completed"),
                 thread(json!({"type":"active","activeFlags":[]})), turns("b", "completed")],
            vec![thread(json!({"type":"idle"})), rejection()],
            vec![Err("Codex discovery timed out".into())],
        ];
        for replies in cases {
            let (result, calls) = run(replies);
            assert!(result.is_err(), "{calls:?} -> {result:?}");
            assert!(calls.iter().all(|(m, _)| !m.starts_with("turn/") || m == "turn/start"), "{calls:?}");
        }
    }

    #[test]
    fn only_json_rpc_errors_count_as_rejections() {
        assert!(rejected(&json!({"code":-32600,"message":"no"}).to_string()));
        assert!(!rejected("Codex discovery timed out"));
        assert!(!rejected(&json!({"message":"no code"}).to_string()));
    }

    use std::{io, process::{Command, Stdio}};

    #[test]
    fn only_this_threads_open_rollout_marks_it_started() {
        let thread = "00000000-0000-4000-8000-000000000001";
        let home = std::path::Path::new("codex-home");
        let lock = home.join(format!("thread-writer-locks/{thread}.lock"));
        let rollout = home.join(format!("sessions/2000/01/01/rollout-2000-01-01T00-00-00-{thread}.jsonl"));
        let other = home.join("sessions/2000/01/01/rollout-2000-01-01T00-00-00-00000000-0000-4000-8000-000000000002.jsonl");
        assert!(!rollout_open(&[lock.clone()], thread), "a fresh thread holds only its writer lock");
        assert!(!rollout_open(&[lock.clone(), other], thread), "another thread's rollout does not count");
        assert!(rollout_open(&[lock, rollout], thread), "a stored thread keeps its rollout open");
    }

    #[cfg(unix)]
    #[test]
    fn embedded_add_with_a_lost_reply_retains_its_tracking_identity() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let helper = dir.path().join("queue-helper");
        std::fs::write(&helper, "#!/bin/sh\nread -r init\necho '{\"id\":1,\"result\":{}}'\nread -r initialized\nread -r add\nprintf '%s' \"$add\" > admitted\n").unwrap();
        std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o700)).unwrap();
        let params = json!({"clientUserMessageId":uuid::Uuid::new_v4().to_string()});
        let reply = embedded_queue(helper.to_str().unwrap(), dir.path(), dir.path(), "thread/queue/add", params.clone()).unwrap();
        assert_eq!(reply, json!({"acceptanceUnconfirmed":true}));
        let admitted: Value = serde_json::from_slice(&std::fs::read(dir.path().join("admitted")).unwrap()).unwrap();
        assert_eq!(admitted["params"], params);
    }

    #[test]
    fn cancellation_distinguishes_retired_processes_from_unavailable_identity_evidence() {
        let pid = i64::from(std::process::id());
        let current = crate::sessions::process(pid).unwrap();
        let mut target = json!({"session_id":uuid::Uuid::new_v4().to_string(),"pid":pid,"started":current.started});
        assert!(verified_owner(&target).is_ok());
        assert!(!definitely_missing(pid, &io::ErrorKind::PermissionDenied.into()));
        #[cfg(unix)]
        assert!(!definitely_missing(pid, &io::ErrorKind::NotFound.into()), "hidden process metadata cannot prove exit");
        target["started"] = Value::Null;
        assert!(cancel_queue(&target, Some("submission"), "").is_err());
        target["started"] = json!("different birth");
        assert_eq!(queue_status(&target).unwrap(), json!(CodexQueueStatus::ProcessEnded));
        assert_eq!(cancel_queue(&target, Some("submission"), "").unwrap(), json!(CodexCancelOutcome::ProcessEnded));
        let mut child = Command::new(std::env::current_exe().unwrap()).arg("--list")
            .stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        target["pid"] = json!(child.id());
        child.wait().unwrap();
        assert_eq!(cancel_queue(&target, Some("submission"), "").unwrap(), json!(CodexCancelOutcome::ProcessEnded));
    }
}
