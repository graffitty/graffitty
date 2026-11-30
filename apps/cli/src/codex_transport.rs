//! Queue delivery to verified existing Codex sessions. Preserves the original thread owner.
use crate::agent_bridge::Result;
use graffitty_protocol::{CodexCancelOutcome, CodexQueueStatus};
use serde_json::{Value, json};
use std::path::Path;

/// Submit through Codex's native queue; never read or modify the terminal composer.
pub fn queue(target: &Value, text: &str, event_id: &str) -> Result<Value> {
    queue_request(target, "thread/queue/add", json!({"input":[{"type":"text","text":text,"text_elements":[]}],"clientUserMessageId":uuid::Uuid::parse_str(event_id)?.to_string()}))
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

fn queue_request(target: &Value, method: &str, mut params: Value) -> Result<Value> {
    let thread = target["session_id"].as_str().ok_or("Codex thread not resolved from process evidence")?;
    uuid::Uuid::parse_str(thread)?;
    let owner = verified_owner(target)?;
    let home = Path::new(target["provider_home"].as_str().ok_or("Codex home missing")?);
    params["threadId"] = json!(thread);
    if target["discovery_transport"] == "codex_tui_listener" {
        return crate::codex_discovery::verify(target, home, owner.pid)?.call(method, params);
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
        return embedded_queue(&owner.executable, home, store, method, params);
    }
    if let Some(reason) = target["queue_error"].as_str() { return Err(reason.into()); }
    if target["integrated"] != true {
        return Err("Codex thread has no verified queue binding; no message was sent".into());
    }
    crate::codex_discovery::Rpc::connect(home)?.call(method, params)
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
