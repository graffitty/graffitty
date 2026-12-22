//! Reserve a conversation ID without sending a model prompt.
use graffitty_graph_protocol::read_message;
use serde_json::{Value, json};
use std::{
    ffi::OsString,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

// Leave conversation selection, prompts and unknown options to the interactive client.
pub(super) fn fresh(mut options: &[OsString]) -> bool {
    while let Some((arg, rest)) = options.split_first() {
        options = rest;
        match arg.to_str() {
            Some("--dangerously-skip-permissions") => (),
            Some("--mode" | "--model" | "--effort") => {
                let Some((value, rest)) = options.split_first() else {
                    return false;
                };
                if value.to_string_lossy().starts_with('-') {
                    return false;
                }
                options = rest;
            }
            Some(s)
                if ["--mode=", "--model=", "--effort="]
                    .iter()
                    .any(|p| s.starts_with(p)) =>
            {
                ()
            }
            _ => return false,
        }
    }
    true
}

fn exchange(mut stdin: impl Write, mut stdout: impl BufRead, cwd: &Path) -> Option<Uuid> {
    let mut request = |id: u32, method: &str, params: Value| -> Option<Value> {
        writeln!(
            stdin,
            "{}",
            json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
        )
        .ok()?;
        stdin.flush().ok()?;
        loop {
            let message: Value = serde_json::from_slice(&read_message(&mut stdout).ok()??).ok()?;
            if message["jsonrpc"] != "2.0" {
                return None;
            }
            if message.get("id").is_none() && message["method"].is_string() {
                continue;
            }
            if message["id"] != id || message.get("error").is_some() {
                return None;
            }
            return message.get("result").cloned();
        }
    };
    let init = request(
        1,
        "initialize",
        json!({"protocolVersion":1,"clientCapabilities":{}}),
    )?;
    if init["protocolVersion"] != 1 {
        return None;
    }
    let session = request(
        2,
        "session/new",
        json!({"cwd":cwd.to_str()?,"mcpServers":[]}),
    )?;
    Uuid::parse_str(session["sessionId"].as_str()?).ok()
}

pub(super) fn create(mut command: Command) -> Option<Uuid> {
    let cwd = std::env::current_dir().ok()?;
    let mut child = command
        .arg("acp")
        .env_remove("AGY_ENABLE_SHARED_SERVER")
        .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let input = child.stdin.take().unwrap();
    let output = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    // Bound the entire handshake even if the CLI waits for authentication.
    let worker = thread::Builder::new()
        .name("agy-acp".into())
        .spawn(move || {
            let id = exchange(input, BufReader::new(output), &cwd);
            let _ = tx.send(id);
        });
    if worker.is_ok() {
        if let Ok(id) = rx.recv_timeout(Duration::from_secs(15)) {
            let deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < deadline {
                match child.try_wait() {
                    Ok(Some(_)) => return id,
                    Ok(None) => thread::sleep(Duration::from_millis(20)),
                    Err(_) => break,
                }
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_fresh_interactive_launches_reserve_an_id() {
        assert!(fresh(&[]));
        assert!(fresh(&[
            "--mode".into(),
            "auto".into(),
            "--dangerously-skip-permissions".into()
        ]));
        for flag in [
            "--continue",
            "-r",
            "--conversation=x",
            "--prompt-interactive",
            "--unknown",
        ] {
            assert!(!fresh(&[flag.into()]));
        }
    }
    #[test]
    fn reject_invalid_ids_and_unrelated_replies() {
        for (id, value) in [(2, "../other"), (3, "b27671d2-6bdf-4b76-94f7-2f4615f184f2")] {
            let init = json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}});
            let reply = json!({"jsonrpc":"2.0","id":id,"result":{"sessionId":value}});
            let data = format!("{init}\n{reply}\n");
            assert!(exchange(Vec::new(), data.as_bytes(), Path::new(".")).is_none());
        }
    }
}
