//! Record AGY turn boundaries for the bridge watching a conversation.
//!
//! The bridge puts a UUID in `.graffitty-active` beside the transcript. Each hook
//! then replaces `.graffitty-start-<UUID>` or `.graffitty-stop-<UUID>`.
//! Failures stay silent: AGY waits for hooks, and their input is private.
use serde_json::{Value, json};
use std::{
    fs,
    io::{Error, ErrorKind, Read, Result, Seek, SeekFrom, Write},
    path::{Component, Path, PathBuf},
    time::Duration,
};

const MAX_INPUT: u64 = 8 * 1024 * 1024;
const MAX_TRANSCRIPT: u64 = 16 * 1024 * 1024;

pub(crate) fn run() -> Result<()> {
    run_with(std::io::stdin().lock(), std::io::stdout().lock())
}

fn run_with(mut input: impl Read, mut output: impl Write) -> Result<()> {
    // Answer first, so no later failure can change AGY's turn.
    output.write_all(b"{}\n")?;
    output.flush()?;
    let mut bytes = Vec::new();
    if input
        .by_ref()
        .take(MAX_INPUT + 1)
        .read_to_end(&mut bytes)
        .is_err()
    {
        return Ok(());
    }
    if bytes.len() as u64 > MAX_INPUT {
        // Let AGY finish writing instead of seeing a broken pipe.
        let _ = std::io::copy(&mut input, &mut std::io::sink());
        return Ok(());
    }
    let _ = record(&bytes);
    Ok(())
}

fn record(input: &[u8]) -> Result<()> {
    let hook: Value = serde_json::from_slice(input)?;
    let event = hook["hookEventName"].as_str().unwrap_or_default();
    let interrupted = matches!(
        hook["terminationReason"].as_str(),
        Some("USER_CANCELED" | "USER_CANCELLED")
    );
    if event != "PreInvocation" && (event != "Stop" || (!interrupted && hook["fullyIdle"] != true))
    {
        return Ok(());
    }
    let logs = logs(&hook)?;
    let nonce = nonce(&logs)?;
    let prompt = hook["lastUserInput"].as_str().unwrap_or_default();
    let id = uuid::Uuid::new_v4().to_string();
    let at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as u64;
    if event == "PreInvocation" {
        // AGY repeats this before every model call. The bridge ignores repeats.
        return write_marker(
            &logs,
            &format!(".graffitty-start-{nonce}"),
            &json!({"id":id,"at":at,"prompt":prompt}),
        );
    }
    let reply = reply(&logs, prompt);
    let completed = matches!(
        hook["terminationReason"].as_str(),
        Some("NO_TOOL_CALL" | "TERMINAL_STEP_TYPE" | "INJECTED_RESPONSE")
    ) && hook["error"].as_str().unwrap_or_default().is_empty();
    write_marker(
        &logs,
        &format!(".graffitty-stop-{nonce}"),
        &json!({"id":id,"at":at,"interrupted":interrupted,"error":!interrupted && (!completed || reply.is_err()),"text":reply.unwrap_or_default()}),
    )
}

fn invalid(message: &'static str) -> Error {
    Error::new(ErrorKind::InvalidData, message)
}

fn is_uuid(text: &str) -> bool {
    uuid::Uuid::parse_str(text).is_ok_and(|id| id.to_string() == text)
}

/// Accepts only this conversation's standard AGY CLI transcript location.
fn logs(hook: &Value) -> Result<PathBuf> {
    let id = hook["conversationId"].as_str().unwrap_or_default();
    let path = Path::new(hook["transcriptPath"].as_str().unwrap_or_default());
    let conversation = Path::new(id).join(".system_generated").join("logs");
    let expected = Path::new("antigravity-cli")
        .join("brain")
        .join(&conversation)
        .join("transcript_full.jsonl");
    if !is_uuid(id)
        || !path.is_absolute()
        || path.components().any(|part| part == Component::ParentDir)
        || !path.ends_with(expected)
    {
        return Err(invalid("Unexpected AGY transcript path"));
    }
    let logs = path.parent().ok_or_else(|| invalid("Missing AGY logs"))?;
    // A link must not redirect one conversation's markers to another.
    if !fs::canonicalize(logs)?.ends_with(conversation) {
        return Err(invalid("Redirected AGY logs"));
    }
    Ok(logs.into())
}

fn nonce(logs: &Path) -> Result<String> {
    let path = logs.join(".graffitty-active");
    if !fs::symlink_metadata(&path)?.is_file() {
        return Err(invalid("Invalid bridge marker"));
    }
    let mut text = String::new();
    fs::File::open(path)?.take(64).read_to_string(&mut text)?;
    let nonce = text.trim();
    if !is_uuid(nonce) {
        return Err(invalid("Invalid bridge marker"));
    }
    Ok(nonce.into())
}

fn write_marker(logs: &Path, name: &str, value: &Value) -> Result<()> {
    let mut file = tempfile::Builder::new()
        .prefix(".graffitty-tmp-")
        .tempfile_in(logs)?;
    file.write_all(value.to_string().as_bytes())?;
    let path = logs.join(name);
    let mut attempts = 0;
    loop {
        match file.persist(&path) {
            Ok(_) => return Ok(()),
            // Windows refuses the replacement while the bridge reads the old marker.
            Err(error) if cfg!(windows) && attempts < 5 => {
                attempts += 1;
                file = error.file;
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => return Err(error.error),
        }
    }
}

/// Returns the last model response after the newest user input.
fn reply(logs: &Path, prompt: &str) -> Result<String> {
    let transcript = tail(&logs.join("transcript.jsonl"), MAX_TRANSCRIPT)?;
    let mut response = None;
    for line in lines(&transcript) {
        // An incomplete line could be the real final response.
        let step: Value = serde_json::from_slice(line)?;
        match step["type"].as_str() {
            Some("PLANNER_RESPONSE") if response.is_none() => response = Some(step),
            Some("USER_INPUT") => {
                // A transcript that has not caught up still ends with the previous turn.
                if !words(&content(logs, step)?).contains(&words(prompt)) {
                    return Err(invalid("AGY transcript is behind this turn"));
                }
                let response = response.ok_or_else(|| invalid("No AGY response"))?;
                return content(logs, response);
            }
            _ => {}
        }
    }
    Err(invalid("No AGY user input"))
}

/// The compact transcript shortens long fields and lists them in the step.
fn content(logs: &Path, step: Value) -> Result<String> {
    let shortened = match &step["truncated_fields"] {
        Value::Null => false,
        Value::Array(fields) => !fields.is_empty(),
        Value::Object(fields) => !fields.is_empty(),
        _ => true,
    };
    let step = if shortened {
        let index = step["step_index"]
            .as_u64()
            .ok_or_else(|| invalid("Missing AGY step index"))?;
        let full = tail(&logs.join("transcript_full.jsonl"), MAX_TRANSCRIPT)?;
        lines(&full)
            .filter_map(|line| serde_json::from_slice::<Value>(line).ok())
            .find(|full| full["step_index"] == index && full["type"] == step["type"])
            .ok_or_else(|| invalid("Missing full AGY step"))?
    } else {
        step
    };
    Ok(step["content"].as_str().unwrap_or_default().into())
}

fn words(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Newest first.
fn lines(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    bytes
        .rsplit(|byte| *byte == b'\n')
        .filter(|line| !line.trim_ascii().is_empty())
}

/// Reads at most `limit` bytes from the end, without a partial first line.
fn tail(path: &Path, limit: u64) -> Result<Vec<u8>> {
    if !fs::metadata(path)?.is_file() {
        return Err(invalid("Invalid AGY transcript"));
    }
    let mut file = fs::File::open(path)?;
    let start = file.metadata()?.len().saturating_sub(limit);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(limit).read_to_end(&mut bytes)?;
    if start > 0 {
        let end = bytes.iter().position(|byte| *byte == b'\n');
        bytes.drain(..end.map_or(bytes.len(), |end| end + 1));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "ec33ebf9-0cba-4100-8142-c61503f6c587";
    const NONCE: &str = "0b9d3a52-6f0e-4d0c-9a53-3f2f4c1f7f10";

    struct Fixture {
        _root: tempfile::TempDir,
        logs: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let root = tempfile::tempdir().unwrap();
            let logs = root
                .path()
                .join("antigravity-cli/brain")
                .join(ID)
                .join(".system_generated/logs");
            fs::create_dir_all(&logs).unwrap();
            fs::write(logs.join(".graffitty-active"), NONCE).unwrap();
            Self { _root: root, logs }
        }

        fn hook(&self, event: &str, prompt: &str) -> Value {
            json!({
                "hookEventName":event, "conversationId":ID, "lastUserInput":prompt,
                "transcriptPath":self.logs.join("transcript_full.jsonl"),
                "fullyIdle":true, "terminationReason":"NO_TOOL_CALL", "error":"",
            })
        }

        fn transcript(&self, name: &str, steps: &[Value]) {
            let text: String = steps.iter().map(|step| format!("{step}\n")).collect();
            fs::write(self.logs.join(name), text).unwrap();
        }

        fn marker(&self, kind: &str) -> Option<Value> {
            let path = self.logs.join(format!(".graffitty-{kind}-{NONCE}"));
            fs::read(path)
                .ok()
                .map(|bytes| serde_json::from_slice(&bytes).unwrap())
        }

        fn stop(&self, hook: &Value) -> Value {
            send(hook);
            self.marker("stop").unwrap()
        }

        fn unmarked(&self) -> bool {
            self.marker("start").is_none() && self.marker("stop").is_none()
        }
    }

    fn send(hook: &Value) {
        send_bytes(hook.to_string().as_bytes());
    }

    fn send_bytes(bytes: &[u8]) {
        let mut output = Vec::new();
        run_with(bytes, &mut output).unwrap();
        assert_eq!(output, b"{}\n");
    }

    fn step(index: u64, kind: &str, content: &str) -> Value {
        json!({"step_index":index,"type":kind,"content":content})
    }

    #[test]
    fn each_start_replaces_the_marker_with_a_new_id() {
        let fixture = Fixture::new();
        send(&fixture.hook("PreInvocation", "hello\n\"world\""));
        let first = fixture.marker("start").unwrap();
        assert_eq!(first["prompt"], "hello\n\"world\"");
        assert!(is_uuid(first["id"].as_str().unwrap()));
        send(&fixture.hook("PreInvocation", "next"));
        let second = fixture.marker("start").unwrap();
        assert_eq!(second["prompt"], "next");
        assert_ne!(first["id"], second["id"]);
        assert!(fixture.marker("stop").is_none());
        // The active file and one marker: no temporary files remain.
        assert_eq!(fs::read_dir(&fixture.logs).unwrap().count(), 2);
    }

    #[test]
    fn stop_reports_only_the_final_response_of_this_turn() {
        let fixture = Fixture::new();
        fixture.transcript(
            "transcript.jsonl",
            &[
                step(0, "USER_INPUT", "old"),
                step(1, "PLANNER_RESPONSE", "old reply"),
                step(
                    2,
                    "USER_INPUT",
                    "<USER_REQUEST>\nnew  work\n</USER_REQUEST>",
                ),
                step(3, "PLANNER_RESPONSE", "checking"),
                step(4, "GENERIC", "tool output"),
                step(5, "PLANNER_RESPONSE", "done"),
                step(6, "SYSTEM_MESSAGE", "note"),
            ],
        );
        let stop = fixture.stop(&fixture.hook("Stop", "new work"));
        assert_eq!(stop["text"], "done");
        assert_eq!(stop["error"], false);
        assert!(is_uuid(stop["id"].as_str().unwrap()));
    }

    #[test]
    fn an_unready_transcript_never_replays_the_previous_turn() {
        let fixture = Fixture::new();
        let mut steps = vec![
            step(0, "USER_INPUT", "old"),
            step(1, "PLANNER_RESPONSE", "old reply"),
        ];
        let hook = fixture.hook("Stop", "new");
        for _ in 0..2 {
            fixture.transcript("transcript.jsonl", &steps);
            let stop = fixture.stop(&hook);
            assert_eq!((&stop["text"], &stop["error"]), (&json!(""), &json!(true)));
            steps.push(step(2, "USER_INPUT", "new"));
        }
        steps.push(step(3, "PLANNER_RESPONSE", "checking"));
        fixture.transcript("transcript.jsonl", &steps);
        let path = fixture.logs.join("transcript.jsonl");
        let mut file = fs::OpenOptions::new().append(true).open(path).unwrap();
        file.write_all(b"{\"type\":\"PLANNER_RES").unwrap();
        let stop = fixture.stop(&hook);
        assert_eq!((&stop["text"], &stop["error"]), (&json!(""), &json!(true)));
    }

    #[test]
    fn shortened_content_comes_from_the_full_transcript() {
        let fixture = Fixture::new();
        let mut short = step(1, "PLANNER_RESPONSE", "long...");
        short["truncated_fields"] = json!(["content"]);
        fixture.transcript("transcript.jsonl", &[step(0, "USER_INPUT", "work"), short]);
        let hook = fixture.hook("Stop", "work");
        assert_eq!(fixture.stop(&hook)["error"], true);
        fixture.transcript(
            "transcript_full.jsonl",
            &[
                step(0, "USER_INPUT", "work"),
                step(1, "PLANNER_RESPONSE", "long reply"),
            ],
        );
        let stop = fixture.stop(&hook);
        assert_eq!(
            (&stop["text"], &stop["error"]),
            (&json!("long reply"), &json!(false))
        );
    }

    #[test]
    fn cancelled_turns_are_distinct_from_errors() {
        let fixture = Fixture::new();
        fixture.transcript(
            "transcript.jsonl",
            &[
                step(0, "USER_INPUT", "work"),
                step(1, "PLANNER_RESPONSE", "partial"),
            ],
        );
        for (reason, error) in [
            ("USER_CANCELED", ""),
            ("ERROR", ""),
            ("NO_TOOL_CALL", "failed"),
        ] {
            let mut hook = fixture.hook("Stop", "work");
            hook["terminationReason"] = json!(reason);
            hook["error"] = json!(error);
            let interrupted = reason == "USER_CANCELED";
            hook["fullyIdle"] = json!(!interrupted);
            let stop = fixture.stop(&hook);
            assert_eq!(stop["interrupted"], interrupted);
            assert_eq!(stop["error"], !interrupted);
            assert_eq!(stop["text"], "partial");
        }
    }

    #[test]
    fn other_events_and_running_background_work_are_ignored() {
        let fixture = Fixture::new();
        let mut busy = fixture.hook("Stop", "work");
        busy["fullyIdle"] = json!(false);
        send(&busy);
        send(&fixture.hook("PostInvocation", "work"));
        send_bytes(b"not json");
        send_bytes(&vec![b' '; MAX_INPUT as usize + 2]);
        assert!(fixture.unmarked());
    }

    #[test]
    fn an_absent_or_invalid_bridge_writes_nothing() {
        let fixture = Fixture::new();
        let active = fixture.logs.join(".graffitty-active");
        for nonce in ["", "../../escape", "{0b9d3a52-6f0e-4d0c-9a53-3f2f4c1f7f10}"] {
            fs::write(&active, nonce).unwrap();
            send(&fixture.hook("PreInvocation", "work"));
        }
        fs::remove_file(&active).unwrap();
        send(&fixture.hook("PreInvocation", "work"));
        assert_eq!(fs::read_dir(&fixture.logs).unwrap().count(), 0);
    }

    #[test]
    fn mismatched_transcript_paths_are_rejected() {
        let fixture = Fixture::new();
        let mut other = fixture.hook("PreInvocation", "work");
        other["conversationId"] = json!(NONCE);
        send(&other);
        let parent = fixture.logs.join("../logs/transcript_full.jsonl");
        let relative = Path::new("antigravity-cli/brain")
            .join(ID)
            .join(".system_generated/logs/transcript_full.jsonl");
        for path in [fixture.logs.join("transcript.jsonl"), parent, relative] {
            let mut hook = fixture.hook("PreInvocation", "work");
            hook["transcriptPath"] = json!(path);
            send(&hook);
        }
        assert!(fixture.unmarked());
    }

    #[test]
    fn tail_drops_a_partial_first_line() {
        let fixture = Fixture::new();
        let path = fixture.logs.join("transcript.jsonl");
        fs::write(&path, "first\nsecond\nthird\n").unwrap();
        assert_eq!(tail(&path, 9).unwrap(), b"third\n");
        assert_eq!(tail(&path, 100).unwrap(), b"first\nsecond\nthird\n");
    }
}
