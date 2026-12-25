//! Checkpoint history for authenticated clients, local or remote:
//! `checkpoint_info`, `checkpoint_preview`, `checkpoint_save`,
//! `checkpoint_restore` and `checkpoint_rename`.
//!
//! - The server captures its own sessions; a client only adds how its
//!   windows were shown.
//! - Restores name an entry from this server's history, never a file.
//! - History work runs `gft checkpoint` on a worker thread; the reply
//!   arrives through the client's pending replies.
use crate::{Error, Server, api, session_checkpoints};
use graffitty_workspace_core::{
    checkpoint::{MAX_SHOWN_WINDOWS, apply_presentations as present, checkpoint_name, shown_plugin, validate},
    checkpoint_preview::{Preview, select_sessions, selected},
};
use serde_json::{Map, Value, json};
use std::{
    ffi::OsStr,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

/// The request types this module answers.
pub const KINDS: [&str; 5] = ["checkpoint_info", "checkpoint_preview", "checkpoint_save", "checkpoint_restore", "checkpoint_rename"];

/// Histories a client may list and restore.
const TAGS: [&str; 2] = ["manual", "auto"];
/// Checkpoint jobs running at once, across clients.
const MAX_JOBS: usize = 4;
/// How long one `gft checkpoint` run may take.
const CLI_TIMEOUT: Duration = Duration::from_secs(120);
/// The most output read from one run, and the largest prepared document.
const MAX_OUTPUT: u64 = 8 << 20;
const MAX_SHOWN_BYTES: usize = 256 << 10;
const MAX_PATH: usize = 4096;
/// The most sessions one checkpoint holds.
const MAX_SESSIONS: usize = 100;

static JOBS: AtomicUsize = AtomicUsize::new(0);

/// One of [`MAX_JOBS`] running checkpoint jobs. Dropping it frees the slot
/// and wakes the server, also when the job panics, so the limit never
/// leaks and the client's pending reply is collected at once.
struct Slot(&'static AtomicUsize);

impl Slot {
    fn take(jobs: &'static AtomicUsize) -> Option<Self> {
        if jobs.fetch_add(1, Ordering::SeqCst) >= MAX_JOBS {
            jobs.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        Some(Self(jobs))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
        crate::wake::notify();
    }
}

fn invalid(message: &str) -> Error {
    api::error("invalid_params", message)
}

/// `gft checkpoint …` with fixed arguments; never a shell.
type Run<'a> = &'a dyn Fn(&[&OsStr]) -> Result<Value, Error>;

/// What the worker needs from the server.
struct Helper {
    cli: PathBuf,
    scratch: PathBuf,
    history: usize,
}

impl Helper {
    fn run(&self, args: &[&OsStr]) -> Result<Value, Error> {
        run_cli(&self.cli, args, self.history)
    }
}

/// Starts `kind`; the reply (`{…}` or `{"error":{code,message}}`) arrives
/// on the receiver. `local` is the server's own judgement of the requesting
/// socket (a private local socket), never a client claim: only a local
/// client's restore relaunches saved agents and nodes, as `gft checkpoint
/// restore` on this computer does.
pub fn start(server: &mut Server, kind: &str, value: &Value, local: bool) -> Result<mpsc::Receiver<Value>, Error> {
    let job = match kind {
        "checkpoint_info" => {
            let history_only = match &value["history_only"] {
                Value::Null => false,
                Value::Bool(only) => *only,
                _ => return Err(invalid("history_only must be a boolean")),
            };
            let preview = if history_only {
                Current::Omitted
            } else {
                Current::Capture(capture(server).unwrap_or_else(|error| {
                    // The histories stay listable when nothing can be captured.
                    eprintln!("[checkpoints] Preview capture failed: {error}");
                    None
                }))
            };
            Job::Info { preview }
        }
        "checkpoint_preview" => {
            let (tag, path) = entry_params(value)?;
            Job::Preview { tag, path }
        }
        "checkpoint_save" => {
            let shown = shown(value.get("shown"))?;
            let name = name(value.get("name"))?;
            let sessions = sessions(value.get("sessions"))?;
            let mut document = capture(server)?.ok_or_else(|| api::error("no_sessions", "No terminal layout to save"))?;
            if let Some(sessions) = sessions {
                select_sessions(&mut document, &sessions).map_err(|error| invalid(&error.to_string()))?;
            }
            if let Some(name) = name {
                document["name"] = json!(name);
            }
            present(&mut document, &shown);
            validate(&document).map_err(|error| invalid(&format!("Invalid window presentation: {error}")))?;
            Job::Save { document }
        }
        "checkpoint_restore" => {
            let (tag, path) = entry_params(value)?;
            Job::Restore { tag, path, sessions: sessions(value.get("sessions"))?, local }
        }
        "checkpoint_rename" => {
            let (tag, path) = entry_params(value)?;
            if !value["name"].is_string() {
                return Err(invalid("name must be a string"));
            }
            Job::Rename { tag, path, name: name(value.get("name"))?.unwrap_or_default() }
        }
        _ => return Err(api::error("invalid_request", "Unknown checkpoint request")),
    };
    let slot = Slot::take(&JOBS).ok_or_else(|| api::error("busy", "Checkpoints are busy; retry shortly"))?;
    let helper = Helper {
        cli: PathBuf::from(&server.cli),
        scratch: server.descriptor.parent().unwrap_or(Path::new(".")).to_path_buf(),
        history: server.settings.checkpoints.history,
    };
    let (tx, rx) = mpsc::sync_channel(1);
    // A thread that cannot start drops its closure, and with it the slot.
    std::thread::Builder::new().name("checkpoint-request".into()).spawn(move || {
        let _slot = slot;
        send_result(tx, move || {
            let run = |args: &[&OsStr]| helper.run(args);
            job.run(&run, &helper.scratch)
        });
    })?;
    Ok(rx)
}

/// Send the checkpoint error before releasing the slot wakes the RPC loop.
/// A disconnected reply channel would be reported as a closed terminal.
fn send_result(tx: mpsc::SyncSender<Value>, work: impl FnOnce() -> Result<Value, Error> + std::panic::UnwindSafe) {
    let result = std::panic::catch_unwind(work)
        .unwrap_or_else(|_| Err(failed("Checkpoint worker stopped unexpectedly")));
    let reply = result.unwrap_or_else(|error| json!({"error": api::error_details(&error)}));
    let _ = tx.send(reply);
}

/// Every session as the server holds it, or `None` without sessions.
fn capture(server: &mut Server) -> Result<Option<Value>, Error> {
    if server.sessions.is_empty() {
        return Ok(None);
    }
    let names = session_checkpoints::session_keys(server);
    let document = session_checkpoints::capture(server, &names)?;
    // Sessions whose panes are all chromiums are not saved.
    Ok(document["windows"].as_array().is_some_and(|w| !w.is_empty()).then_some(document))
}

/// What `checkpoint_info` previews.
enum Current {
    /// `history_only`: no preview and no process discovery.
    Omitted,
    /// The server's capture, or `None` without sessions.
    Capture(Option<Value>),
}

/// The [`Preview`] a save would hold now: the capture matched to this
/// computer's processes by the CLI, as `checkpoint_save` does, so agents are
/// marked. `null` when that fails.
fn preview(run: Run, scratch: &Path, captured: Option<&Value>) -> Value {
    let Some(document) = captured else { return json!(Preview::default()) };
    let read = with_input(scratch, document, |input| {
        run(&[OsStr::new("checkpoint"), OsStr::new("save"), OsStr::new("--tag"), OsStr::new("manual"), OsStr::new("--input"), input, OsStr::new("--preview")])
    });
    match read.and_then(printed_preview) {
        Ok(preview) => json!(preview),
        Err(error) => {
            eprintln!("[checkpoints] Preview failed: {error}");
            Value::Null
        }
    }
}

fn printed_preview(printed: Value) -> Result<Preview, Error> {
    serde_json::from_value(printed).map_err(|_| failed("gft checkpoint printed an invalid preview"))
}

/// What the history entry `path` of `tag` holds. Nothing is written.
fn saved_preview(run: Run, tag: &str, path: &str) -> Result<Preview, Error> {
    listed(run, tag, path)?;
    printed_preview(run(&[OsStr::new("checkpoint"), OsStr::new("restore"), OsStr::new("--preview"),
        OsStr::new("--tag"), OsStr::new(tag), OsStr::new("--checkpoint"), OsStr::new(path)])?)
}

/// Runs `work` with `document` in a private request file, removed after.
fn with_input(scratch: &Path, document: &Value, work: impl FnOnce(&OsStr) -> Result<Value, Error>) -> Result<Value, Error> {
    let input = scratch.join(format!("checkpoint-request-{}.json", uuid::Uuid::new_v4()));
    let result = (|| -> Result<Value, Error> {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&input)?;
        file.write_all(&serde_json::to_vec(document)?)?;
        file.sync_all()?;
        drop(file);
        work(input.as_os_str())
    })();
    let _ = fs::remove_file(&input);
    result
}

enum Job {
    Info { preview: Current },
    Preview { tag: &'static str, path: String },
    Save { document: Value },
    Restore { tag: &'static str, path: String, sessions: Option<Vec<String>>, local: bool },
    /// An empty `name` removes the name.
    Rename { tag: &'static str, path: String, name: String },
}

impl Job {
    fn run(self, run: Run, scratch: &Path) -> Result<Value, Error> {
        match self {
            Job::Info { preview } => {
                let mut reply = json!({});
                if let Current::Capture(captured) = &preview {
                    reply["preview"] = self::preview(run, scratch, captured.as_ref());
                }
                for tag in TAGS {
                    reply[tag] = Value::Array(list(run, tag)?);
                }
                Ok(reply)
            }
            Job::Preview { tag, path } => Ok(json!({"preview": saved_preview(run, tag, &path)?})),
            Job::Save { document } => save(run, scratch, &document),
            Job::Restore { tag, path, sessions, local } => prepare(run, tag, &path, sessions.as_deref(), local),
            Job::Rename { tag, path, name } => Ok(json!({"entry": rename(run, tag, &path, &name)?})),
        }
    }
}

/// `gft checkpoint list` entries, as the CLI lists them, newest first.
fn list(run: Run, tag: &str) -> Result<Vec<Value>, Error> {
    let listed = run(&[OsStr::new("checkpoint"), OsStr::new("list"), OsStr::new("--tag"), OsStr::new(tag)])?;
    let entries = listed.as_array().ok_or_else(|| failed("Invalid checkpoint list"))?;
    entries
        .iter()
        .map(list_entry)
        .collect()
}

fn list_entry(entry: &Value) -> Result<Value, Error> {
    if !entry["path"].is_string() {
        return Err(failed("Invalid checkpoint list"));
    }
    let mut kept = Map::new();
    for field in ["path", "saved_at", "name", "windows", "tabs", "panes", "agents"] {
        kept.insert(field.into(), entry[field].clone());
    }
    Ok(Value::Object(kept))
}

/// Names the history entry `path` of `tag` and returns it as [`list`] does.
fn rename(run: Run, tag: &str, path: &str, name: &str) -> Result<Value, Error> {
    listed(run, tag, path)?;
    let name = format!("--name={name}");
    let renamed = run(&[OsStr::new("checkpoint"), OsStr::new("rename"), OsStr::new("--tag"), OsStr::new(tag),
        OsStr::new("--checkpoint"), OsStr::new(path), OsStr::new(&name)]);
    match renamed {
        Ok(entry) => list_entry(&entry),
        // An automatic save can prune the entry after the first look.
        Err(error) => listed(run, tag, path).and(Err(error)),
    }
}

fn failed(message: &str) -> Error {
    api::error("checkpoint_failed", message)
}

/// Saves `document` to the manual history: `{receipt:{path,windows,tabs,panes,agents}}`.
fn save(run: Run, scratch: &Path, document: &Value) -> Result<Value, Error> {
    let saved = with_input(scratch, document, |input| {
        run(&[OsStr::new("checkpoint"), OsStr::new("save"), OsStr::new("--tag"), OsStr::new("manual"), OsStr::new("--input"), input])
    })?;
    if !saved["path"].is_string() {
        return Err(failed("Invalid checkpoint save receipt"));
    }
    let mut receipt = Map::new();
    for field in ["path", "windows", "tabs", "panes", "agents"] {
        receipt.insert(field.into(), saved[field].clone());
    }
    Ok(json!({"receipt": receipt}))
}

fn entry_params(value: &Value) -> Result<(&'static str, String), Error> {
    let tag = value["tag"].as_str().and_then(|tag| TAGS.into_iter().find(|known| *known == tag));
    let tag = tag.ok_or_else(|| invalid("tag must be manual or auto"))?;
    let path = value["path"]
        .as_str()
        .filter(|path| !path.is_empty() && path.len() <= MAX_PATH && !path.contains('\0'))
        .ok_or_else(|| invalid("path must be a checkpoint path from checkpoint_info"))?;
    Ok((tag, path.to_owned()))
}

/// The optional `sessions` array: IDs from a [`Preview`]; `None` for all.
fn sessions(value: Option<&Value>) -> Result<Option<Vec<String>>, Error> {
    let Some(value) = value.filter(|value| !value.is_null()) else { return Ok(None) };
    let ids: Vec<String> = value.as_array().filter(|ids| ids.len() <= MAX_SESSIONS)
        .and_then(|ids| ids.iter().map(|id| id.as_str().map(str::to_owned)).collect())
        .ok_or_else(|| invalid("sessions must be an array of session IDs"))?;
    selected(&ids, &ids).map_err(|error| invalid(&error.to_string()))?;
    Ok(Some(ids))
}

/// The optional `name`; `None` when blank.
fn name(value: Option<&Value>) -> Result<Option<String>, Error> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(typed)) => checkpoint_name(typed).map_err(|error| invalid(&error)),
        Some(_) => Err(invalid("name must be a string")),
    }
}

/// Only a path this history lists; the CLI then locks and reads it.
fn listed(run: Run, tag: &str, path: &str) -> Result<(), Error> {
    if list(run, tag)?.iter().any(|entry| entry["path"].as_str() == Some(path)) {
        return Ok(());
    }
    Err(api::error("not_found", "Checkpoint is not in this history"))
}

/// Prepares the history entry `path` of `tag`, or only its `sessions`:
/// `{document}`, without the server's receipt path. A `local` restore keeps
/// the prepared folder: its panes run the launchers the CLI wrote there.
fn prepare(run: Run, tag: &str, path: &str, sessions: Option<&[String]>, local: bool) -> Result<Value, Error> {
    match sessions {
        Some(chosen) => {
            let saved: Vec<String> = saved_preview(run, tag, path)?.sessions.into_iter().map(|session| session.id).collect();
            selected(&saved, chosen).map_err(|error| invalid(&error.to_string()))?;
        }
        None => listed(run, tag, path)?,
    }
    let mut args: Vec<&OsStr> = vec![OsStr::new("checkpoint"), OsStr::new("restore")];
    if !local {
        args.push(OsStr::new("--remote"));
    }
    args.extend([OsStr::new("--prepare-only"), OsStr::new("--tag"), OsStr::new(tag), OsStr::new("--checkpoint"), OsStr::new(path)]);
    for id in sessions.unwrap_or_default() {
        args.extend([OsStr::new("--session"), OsStr::new(id)]);
    }
    let prepared = run(&args)?;
    let prepared = Path::new(prepared["prepared"].as_str().ok_or_else(|| failed("Missing prepared checkpoint"))?);
    // `<history>/restore-<uuid>/layout.json`, beside the checkpoint itself.
    let run_dir = prepared.parent().filter(|dir| {
        prepared.file_name() == Some(OsStr::new("layout.json"))
            && dir.file_name().and_then(OsStr::to_str).is_some_and(|name| name.starts_with("restore-"))
            && dir.parent() == Path::new(path).parent()
    });
    let run_dir = run_dir.ok_or_else(|| failed("Unexpected prepared checkpoint location"))?;
    let read = (|| -> Result<Value, Error> {
        let mut bytes = Vec::new();
        fs::File::open(prepared)?.take(MAX_OUTPUT + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_OUTPUT {
            return Err(failed("Prepared checkpoint is too large"));
        }
        Ok(serde_json::from_slice(&bytes)?)
    })();
    // A remote restore writes no launchers; nothing else needs the folder.
    // A local one runs them, so the folder stays unless it cannot be read.
    if !local || read.is_err() {
        let _ = fs::remove_dir_all(run_dir);
    }
    let mut document = read?;
    let object = document.as_object_mut().ok_or_else(|| failed("Invalid prepared checkpoint"))?;
    object.remove("receipt");
    Ok(json!({"document": document}))
}

/// The optional `shown` array: how a client's windows were presented.
fn shown(value: Option<&Value>) -> Result<Vec<Value>, Error> {
    let Some(value) = value.filter(|value| !value.is_null()) else { return Ok(Vec::new()) };
    let windows = value.as_array().filter(|a| a.len() <= MAX_SHOWN_WINDOWS).ok_or_else(|| invalid("shown must be an array of at most 64 windows"))?;
    if serde_json::to_vec(value)?.len() > MAX_SHOWN_BYTES {
        return Err(invalid("shown is too large"));
    }
    let number = |v: &Value| v.as_f64().is_some_and(f64::is_finite);
    for window in windows {
        let window = window.as_object().ok_or_else(|| invalid("shown windows must be objects"))?;
        for (key, v) in window {
            let ok = match key.as_str() {
                "tabs" => v.as_array().is_some_and(|tabs| tabs.len() <= 1000 && tabs.iter().all(Value::is_u64)),
                "active" => v.is_u64(),
                "position" | "size" => v.as_array().is_some_and(|pair| pair.len() == 2 && pair.iter().all(number)),
                "scale_factor" => graffitty_workspace_core::checkpoint::valid_scale(v),
                "mode" => v.as_i64().is_some_and(|mode| (0..=4).contains(&mode)),
                "plugin" => v.as_str().is_some_and(shown_plugin),
                "navigation" => v.as_object().is_some_and(|tabs| tabs.iter().all(|(id, nav)| id.parse::<u64>().is_ok() && nav.is_object())),
                _ => false,
            };
            if !ok {
                return Err(invalid(&format!("Invalid shown window field {key}")));
            }
        }
        if !window.contains_key("tabs") {
            return Err(invalid("shown windows need tabs"));
        }
    }
    Ok(windows.clone())
}



/// Runs `cli` with `args`, reading its JSON output; kills it after
/// [`CLI_TIMEOUT`].
fn run_cli(cli: &Path, args: &[&OsStr], history: usize) -> Result<Value, Error> {
    let mut child = Command::new(cli)
        .args(args)
        .env("GRAFFITTY_CHECKPOINT_HISTORY", history.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let pipe = |stream: Option<Box<dyn Read + Send>>| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            if let Some(mut stream) = stream {
                let _ = stream.by_ref().take(MAX_OUTPUT + 1).read_to_end(&mut bytes);
                // Keep draining: a CLI blocked on a full pipe would only end
                // at the timeout, hiding that it printed too much.
                let _ = std::io::copy(&mut stream, &mut std::io::sink());
            }
            bytes
        })
    };
    let stdout = pipe(child.stdout.take().map(|s| Box::new(s) as Box<dyn Read + Send>));
    let stderr = pipe(child.stderr.take().map(|s| Box::new(s) as Box<dyn Read + Send>));
    let deadline = Instant::now() + CLI_TIMEOUT;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(failed("gft checkpoint timed out"));
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let (stdout, stderr) = (stdout.join().unwrap_or_default(), stderr.join().unwrap_or_default());
    if !status.success() {
        let detail = String::from_utf8_lossy(&stderr);
        let detail = detail.trim().lines().last().unwrap_or("gft checkpoint failed");
        let detail: String = detail.strip_prefix("gft checkpoint: ").unwrap_or(detail).chars().take(1000).collect();
        return Err(failed(&detail));
    }
    if stdout.len() as u64 > MAX_OUTPUT {
        return Err(failed("gft checkpoint printed too much"));
    }
    serde_json::from_slice(&stdout).map_err(|_| failed("gft checkpoint printed invalid JSON"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn captured() -> Value {
        json!({"version":1,"windows":[
            {"workspace":"$1","active":1,"position":[0,0],"size":[1280,800],"mode":0,"plugin":"",
             "tabs":[{"id":1,"focused":"t1","tree":{"pane":"t1"}},{"id":2,"focused":"t2","tree":{"pane":"t2"}}],
             "panes":[{"id":1,"pid":-1,"cwd":"/tmp"},{"id":2,"pid":-1,"cwd":"/tmp"}],"chromiums":[]},
            {"workspace":"$2","active":3,"position":[0,0],"size":[1280,800],"mode":0,"plugin":"",
             "tabs":[{"id":3,"focused":"t3","tree":{"windows":[{"pane":"t3"},{"pane":"t4"}]}}],
             "panes":[{"id":3,"pid":-1,"cwd":"/tmp"},{"id":4,"pid":-1,"cwd":"/tmp"}],"chromiums":[]}]})
    }

    /// A stand-in CLI answering by subcommand and recording every call.
    struct Fake {
        calls: RefCell<Vec<Vec<String>>>,
        answer: Box<dyn Fn(&[String]) -> Result<Value, Error>>,
    }

    impl Fake {
        fn new(answer: impl Fn(&[String]) -> Result<Value, Error> + 'static) -> Self {
            Self { calls: RefCell::default(), answer: Box::new(answer) }
        }

        fn call(&self, args: &[&OsStr]) -> Result<Value, Error> {
            let args: Vec<String> = args.iter().map(|a| a.to_string_lossy().into_owned()).collect();
            self.calls.borrow_mut().push(args.clone());
            (self.answer)(&args)
        }
    }

    fn entry(path: &str) -> Value {
        json!({"path":path,"saved_at":100,"name":"Release","windows":1,"tabs":2,"panes":3,"agents":1,"extra":"dropped"})
    }

    fn temp() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gft-checkpoint-commands-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn histories(args: &[String]) -> Result<Value, Error> {
        match args[3].as_str() {
            "manual" => Ok(json!([entry("/h/m/checkpoint-2.json"), entry("/h/m/checkpoint-1.json")])),
            "auto" => Ok(json!([])),
            _ => unreachable!(),
        }
    }

    const LISTS: [[&str; 4]; 2] = [["checkpoint", "list", "--tag", "manual"], ["checkpoint", "list", "--tag", "auto"]];

    #[test]
    fn info_lists_both_histories_even_without_sessions() {
        let fake = Fake::new(histories);
        let run = |args: &[&OsStr]| fake.call(args);
        let reply = Job::Info { preview: Current::Capture(None) }.run(&run, Path::new("/nowhere")).unwrap();
        assert_eq!(reply["preview"], json!({"name":null,"sessions":[]}));
        assert_eq!(reply["manual"][0], json!({"path":"/h/m/checkpoint-2.json","saved_at":100,"name":"Release","windows":1,"tabs":2,"panes":3,"agents":1}));
        assert_eq!(reply["manual"].as_array().unwrap().len(), 2);
        assert_eq!(reply["auto"], json!([]));
        assert_eq!(*fake.calls.borrow(), LISTS, "no sessions: no process discovery");
    }

    #[test]
    fn history_only_info_omits_the_preview_and_never_discovers_processes() {
        let fake = Fake::new(histories);
        let run = |args: &[&OsStr]| fake.call(args);
        let reply = Job::Info { preview: Current::Omitted }.run(&run, Path::new("/nowhere")).unwrap();
        assert!(reply.get("preview").is_none());
        assert_eq!(reply["manual"].as_array().unwrap().len(), 2);
        assert_eq!(*fake.calls.borrow(), LISTS);
    }

    #[test]
    fn the_preview_reads_agents_through_the_save_pipeline() {
        let scratch = temp();
        let seen = RefCell::new(Value::Null);
        let fake = Fake::new(|args| match args[1].as_str() {
            "save" => Ok(json!(Preview::from_document(&captured()))),
            _ => histories(args),
        });
        let run = |args: &[&OsStr]| {
            if args[1] == "save" {
                *seen.borrow_mut() = serde_json::from_slice(&fs::read(Path::new(args[5])).unwrap()).unwrap();
            }
            fake.call(args)
        };
        let reply = Job::Info { preview: Current::Capture(Some(captured())) }.run(&run, &scratch).unwrap();
        assert_eq!(reply["preview"], json!(Preview::from_document(&captured())));
        assert_eq!(*seen.borrow(), captured(), "the CLI previews the server's own capture");
        let calls = fake.calls.borrow();
        assert_eq!(calls[0][..5], ["checkpoint", "save", "--tag", "manual", "--input"]);
        assert_eq!(calls[0][6], "--preview");
        assert_eq!(calls[1..], LISTS);
        assert!(fs::read_dir(&scratch).unwrap().next().is_none(), "the request file is removed");
        let _ = fs::remove_dir_all(scratch);
    }

    #[test]
    fn a_failed_preview_is_null_and_the_histories_still_list() {
        let scratch = temp();
        for answer in [Err(failed("foreground agent changed during capture; checkpoint not written")), Ok(json!({"windows":1}))] {
            let answer = RefCell::new(Some(answer));
            let fake = Fake::new(move |args| match args[1].as_str() {
                "save" => answer.borrow_mut().take().unwrap(),
                _ => histories(args),
            });
            let run = |args: &[&OsStr]| fake.call(args);
            let reply = Job::Info { preview: Current::Capture(Some(captured())) }.run(&run, &scratch).unwrap();
            assert_eq!(reply["preview"], Value::Null);
            assert_eq!(reply["manual"].as_array().unwrap().len(), 2);
        }
        let _ = fs::remove_dir_all(scratch);
    }

    #[test]
    fn save_writes_the_server_capture_and_returns_only_the_receipt() {
        let scratch = temp();
        let document = captured();
        let seen = RefCell::new(Value::Null);
        let fake = Fake::new(|_| Ok(json!({"path":"/h/m/checkpoint-3.json","windows":2,"tabs":3,"panes":3,"agents":0,"unchanged":false})));
        let run = |args: &[&OsStr]| {
            let input = Path::new(args[5]);
            *seen.borrow_mut() = serde_json::from_slice(&fs::read(input).unwrap()).unwrap();
            fake.call(args)
        };
        let reply = Job::Save { document: document.clone() }.run(&run, &scratch).unwrap();
        assert_eq!(reply, json!({"receipt":{"path":"/h/m/checkpoint-3.json","windows":2,"tabs":3,"panes":3,"agents":0}}));
        assert_eq!(*seen.borrow(), document);
        let call = &fake.calls.borrow()[0];
        assert_eq!(call[..5], ["checkpoint", "save", "--tag", "manual", "--input"]);
        assert!(fs::read_dir(&scratch).unwrap().next().is_none(), "the request file is removed");
        let _ = fs::remove_dir_all(scratch);
    }

    #[test]
    fn shown_windows_only_change_presentation() {
        let shown = shown(Some(&json!([{"tabs":[3],"active":3,"position":[10.,20.],"size":[1600.,1000.],"scale_factor":2,"mode":2,
            "plugin":"flat-3d","navigation":{"3":{"overview":true}}}]))).unwrap();
        let mut document = captured();
        present(&mut document, &shown);
        assert_eq!(document["windows"][0], captured()["windows"][0], "a session that was not shown keeps the server's");
        let window = &document["windows"][1];
        assert_eq!((window["position"].clone(), window["size"].clone(), window["mode"].clone()), (json!([10., 20.]), json!([1600., 1000.]), json!(2)));
        assert_eq!(window["scale_factor"], 2);
        assert_eq!(window["plugin"], "flat-3d");
        assert_eq!(window["tabs"][0]["navigation"], json!({"overview":true}));
        assert_eq!(window["panes"], captured()["windows"][1]["panes"], "panes come from the server");
        validate(&captured()).unwrap();
        validate(&document).unwrap();

        assert!(super::shown(None).unwrap().is_empty());
        assert!(super::shown(Some(&Value::Null)).unwrap().is_empty());
        for bad in [
            json!({"tabs":[1]}),
            json!([{"position":[0,0]}]),
            json!([{"tabs":[1],"panes":[{"id":1,"cwd":"/etc"}]}]),
            json!([{"tabs":[1],"mode":9}]),
            json!([{"tabs":[1],"scale_factor":0}]),
            json!([{"tabs":["1"]}]),
            json!([{"tabs":[1],"size":[1]}]),
            json!([{"tabs":[1],"plugin":"a\nb"}]),
            json!([{"tabs":[1],"plugin":"x".repeat(101)}]),
            json!([{"tabs":[1],"navigation":{"x":{}}}]),
            Value::Array(vec![json!({"tabs":[1]}); 65]),
        ] {
            let error = super::shown(Some(&bad)).unwrap_err();
            assert_eq!(api::error_details(&error)["code"], "invalid_params", "{bad}");
        }
        // The limits clients trim to are accepted.
        assert_eq!(super::shown(Some(&Value::Array(vec![json!({"tabs":[1],"plugin":"x".repeat(100)}); 64]))).unwrap().len(), 64);
    }

    #[test]
    fn entry_params_accept_only_known_histories_and_plain_paths() {
        assert_eq!(entry_params(&json!({"tag":"auto","path":"/h/a/checkpoint-1.json"})).unwrap(), ("auto", "/h/a/checkpoint-1.json".into()));
        for bad in [
            json!({"tag":"other","path":"/x"}),
            json!({"path":"/x"}),
            json!({"tag":"manual"}),
            json!({"tag":"manual","path":""}),
            json!({"tag":"manual","path":"a\0b"}),
            json!({"tag":"manual","path":"x".repeat(MAX_PATH + 1)}),
        ] {
            assert_eq!(api::error_details(&entry_params(&bad).unwrap_err())["code"], "invalid_params", "{bad}");
        }
    }

    #[test]
    fn restore_prepares_only_a_listed_checkpoint_and_drops_the_receipt() {
        let history = temp();
        let checkpoint = history.join("checkpoint-1.json");
        let run_dir = history.join("restore-abc");
        fs::create_dir_all(&run_dir).unwrap();
        fs::write(run_dir.join("layout.json"), serde_json::to_vec(&json!({"version":1,"windows":[],"keep_ids":true,"receipt":run_dir.join("ready.json")})).unwrap()).unwrap();
        let listed = checkpoint.to_string_lossy().into_owned();
        let prepared = run_dir.join("layout.json");
        let fake = Fake::new(move |args| match args[1].as_str() {
            "list" => Ok(json!([entry(&listed)])),
            "restore" => Ok(json!({"prepared": prepared})),
            _ => unreachable!(),
        });
        let run = |args: &[&OsStr]| fake.call(args);
        let path = checkpoint.to_string_lossy().into_owned();

        let error = Job::Restore { tag: "manual", path: "/etc/passwd".into(), sessions: None, local: false }.run(&run, &history).unwrap_err();
        assert_eq!(api::error_details(&error)["code"], "not_found");
        assert_eq!(fake.calls.borrow().len(), 1, "an unlisted path is never prepared");

        let reply = Job::Restore { tag: "manual", path: path.clone(), sessions: None, local: false }.run(&run, &history).unwrap();
        assert_eq!(reply, json!({"document":{"version":1,"windows":[],"keep_ids":true}}));
        assert_eq!(fake.calls.borrow()[2], ["checkpoint", "restore", "--remote", "--prepare-only", "--tag", "manual", "--checkpoint", path.as_str()]);
        assert!(!run_dir.exists(), "the prepared folder is removed");
        let _ = fs::remove_dir_all(history);
    }

    #[test]
    fn a_local_restore_keeps_trusted_relaunches_and_a_network_restore_asks_for_remote() {
        let history = temp();
        let checkpoint = history.join("checkpoint-1.json").to_string_lossy().into_owned();
        // As the CLI prepares each: local keeps the agent and node and points at
        // launchers in its folder; `--remote` strips them and writes none.
        let trusted = json!({"version":1,"windows":[{"panes":[{"id":3,"agent":{"kind":"codex","session_id":"x"},
            "node":{"command":["n"]},"restore_shell":"launch-3"}],"chromiums":[]}]});
        let stripped = json!({"version":1,"windows":[{"panes":[{"id":3}],"chromiums":[]}]});
        for (local, document) in [(true, trusted), (false, stripped)] {
            let run_dir = history.join(if local { "restore-local" } else { "restore-network" });
            fs::create_dir_all(&run_dir).unwrap();
            let mut written = document.clone();
            written["receipt"] = json!(run_dir.join("ready.json"));
            fs::write(run_dir.join("layout.json"), serde_json::to_vec(&written).unwrap()).unwrap();
            fs::write(run_dir.join("launch-3"), "").unwrap();
            let (listed, prepared) = (checkpoint.clone(), run_dir.join("layout.json"));
            let fake = Fake::new(move |args| match args[1].as_str() {
                "list" => Ok(json!([entry(&listed)])),
                _ => Ok(json!({"prepared": prepared})),
            });
            let run = |args: &[&OsStr]| fake.call(args);
            let reply = Job::Restore { tag: "manual", path: checkpoint.clone(), sessions: None, local }.run(&run, &history).unwrap();
            assert_eq!(reply, json!({"document": document}), "the prepared document is returned as the CLI wrote it (local {local})");
            let mut expected = vec!["checkpoint", "restore"];
            if !local {
                expected.push("--remote");
            }
            expected.extend(["--prepare-only", "--tag", "manual", "--checkpoint", checkpoint.as_str()]);
            assert_eq!(fake.calls.borrow()[1], expected, "argv for local {local}");
            assert_eq!(run_dir.join("launch-3").exists(), local, "only a local restore keeps the launchers it runs");
        }
        let _ = fs::remove_dir_all(history);
    }

    #[test]
    fn a_saved_checkpoint_previews_only_from_its_history() {
        let fake = Fake::new(|args| match args[1].as_str() {
            "restore" => Ok(json!(Preview::from_document(&captured()))),
            _ => histories(args),
        });
        let run = |args: &[&OsStr]| fake.call(args);
        let preview = |path: &str| Job::Preview { tag: "manual", path: path.into() }.run(&run, Path::new("/nowhere"));
        assert_eq!(api::error_details(&preview("/etc/passwd").unwrap_err())["code"], "not_found");
        assert_eq!(fake.calls.borrow().len(), 1, "an unlisted path is never read");
        let reply = preview("/h/m/checkpoint-1.json").unwrap();
        assert_eq!(reply, json!({"preview": Preview::from_document(&captured())}));
        assert_eq!(fake.calls.borrow()[2], ["checkpoint", "restore", "--preview", "--tag", "manual", "--checkpoint", "/h/m/checkpoint-1.json"]);
    }

    #[test]
    fn a_restore_prepares_only_the_chosen_sessions() {
        let history = temp();
        let checkpoint = history.join("checkpoint-1.json").to_string_lossy().into_owned();
        let run_dir = history.join("restore-some");
        fs::create_dir_all(&run_dir).unwrap();
        fs::write(run_dir.join("layout.json"), "{}").unwrap();
        let (path, prepared) = (checkpoint.clone(), run_dir.join("layout.json"));
        let fake = Fake::new(move |args| match (args[1].as_str(), args[2].as_str()) {
            ("list", _) => Ok(json!([entry(&path)])),
            (_, "--preview") => Ok(json!(Preview::from_document(&captured()))),
            _ => Ok(json!({"prepared": prepared})),
        });
        let run = |args: &[&OsStr]| fake.call(args);
        let restore = |ids: &[&str]| {
            let sessions = Some(ids.iter().map(|id| id.to_string()).collect());
            Job::Restore { tag: "manual", path: checkpoint.clone(), sessions, local: false }.run(&run, &history)
        };
        let error = restore(&["$2", "$7"]).unwrap_err();
        assert_eq!(api::error_details(&error), json!({"code":"invalid_params","message":"Unknown session: $7"}));
        assert!(!fake.calls.borrow().iter().any(|call| call.contains(&"--prepare-only".to_owned())), "nothing was prepared");
        restore(&["$2"]).unwrap();
        assert_eq!(fake.calls.borrow().last().unwrap()[7..], [checkpoint.as_str(), "--session", "$2"]);
        let _ = fs::remove_dir_all(history);
    }

    #[test]
    fn a_rename_names_only_a_listed_checkpoint() {
        let fake = Fake::new(|args| match args[1].as_str() {
            "rename" => Ok(entry("/h/m/checkpoint-1.json")),
            _ => histories(args),
        });
        let run = |args: &[&OsStr]| fake.call(args);
        let rename = |path: &str, name: &str| Job::Rename { tag: "manual", path: path.into(), name: name.into() }.run(&run, Path::new("/nowhere"));
        assert_eq!(api::error_details(&rename("/etc/passwd", "x").unwrap_err())["code"], "not_found");
        assert_eq!(fake.calls.borrow().len(), 1, "an unlisted path is never written");
        let reply = rename("/h/m/checkpoint-1.json", "--tag").unwrap();
        assert_eq!(reply, json!({"entry":{"path":"/h/m/checkpoint-1.json","saved_at":100,"name":"Release","windows":1,"tabs":2,"panes":3,"agents":1}}));
        assert_eq!(fake.calls.borrow()[2], ["checkpoint", "rename", "--tag", "manual", "--checkpoint", "/h/m/checkpoint-1.json", "--name=--tag"]);
    }

    #[test]
    fn an_entry_pruned_during_a_rename_is_not_found() {
        for (pruned, code) in [(true, "not_found"), (false, "checkpoint_failed")] {
            let gone = std::cell::Cell::new(false);
            let fake = Fake::new(move |args| match args[1].as_str() {
                "rename" => { gone.set(pruned); Err(failed("No space left on device")) }
                _ if gone.get() => Ok(json!([])),
                _ => histories(args),
            });
            let run = |args: &[&OsStr]| fake.call(args);
            let error = Job::Rename { tag: "manual", path: "/h/m/checkpoint-1.json".into(), name: String::new() }.run(&run, Path::new("/nowhere")).unwrap_err();
            assert_eq!(api::error_details(&error)["code"], code);
        }
    }

    #[test]
    fn names_and_session_lists_are_checked_before_any_work() {
        assert_eq!(name(None).unwrap(), None);
        assert_eq!(name(Some(&json!("  "))).unwrap(), None);
        assert_eq!(name(Some(&json!(" Release "))).unwrap().as_deref(), Some("Release"));
        assert_eq!(sessions(None).unwrap(), None);
        assert_eq!(sessions(Some(&json!(["$2", "#0"]))).unwrap().unwrap(), ["$2", "#0"]);
        for bad in [json!(3), json!("a\nb"), json!("x".repeat(81))] {
            assert_eq!(api::error_details(&name(Some(&bad)).unwrap_err())["code"], "invalid_params", "{bad}");
        }
        for bad in [json!([]), json!("$1"), json!([1]), json!(["$1", "$1"]), json!(vec!["$1"; 101])] {
            assert_eq!(api::error_details(&sessions(Some(&bad)).unwrap_err())["code"], "invalid_params", "{bad}");
        }
    }

    #[test]
    fn a_prepared_file_outside_the_history_is_refused() {
        let history = temp();
        let checkpoint = history.join("checkpoint-1.json").to_string_lossy().into_owned();
        let listed = checkpoint.clone();
        let fake = Fake::new(move |args| match args[1].as_str() {
            "list" => Ok(json!([entry(&listed)])),
            _ => Ok(json!({"prepared":"/tmp/restore-x/layout.json"})),
        });
        let run = |args: &[&OsStr]| fake.call(args);
        let error = Job::Restore { tag: "manual", path: checkpoint, sessions: None, local: false }.run(&run, &history).unwrap_err();
        assert_eq!(api::error_details(&error)["code"], "checkpoint_failed");
        let _ = fs::remove_dir_all(history);
    }

    #[test]
    fn cli_failures_report_the_cli_message() {
        let fake = Fake::new(|_| Err(failed("tag must contain 1–100 printable bytes")));
        let run = |args: &[&OsStr]| fake.call(args);
        let error = Job::Info { preview: Current::Omitted }.run(&run, Path::new("/nowhere")).unwrap_err();
        assert_eq!(api::error_details(&error), json!({"code":"checkpoint_failed","message":"tag must contain 1–100 printable bytes"}));
    }

    #[test]
    fn a_panicked_worker_reports_a_checkpoint_error_to_the_requester() {
        let (tx, rx) = mpsc::sync_channel(1);
        send_result(tx, || panic!("internal panic details"));
        let reply = api::rpc_response(json!(42), api::completed(&rx).unwrap());
        assert_eq!(reply["request"], 42);
        assert_eq!(reply["type"], "error");
        assert_eq!(reply["error"]["code"], "checkpoint_failed");
        assert_eq!(reply["message"], "Checkpoint worker stopped unexpectedly");
    }

    #[test]
    fn a_job_slot_caps_running_jobs_and_frees_even_after_a_panic() {
        static RUNNING: AtomicUsize = AtomicUsize::new(0);
        let held: Vec<_> = (0..MAX_JOBS).map(|_| Slot::take(&RUNNING).unwrap()).collect();
        assert!(Slot::take(&RUNNING).is_none(), "one job more than the limit is busy");
        assert_eq!(RUNNING.load(Ordering::SeqCst), MAX_JOBS, "a refused job holds no slot");
        drop(held);
        assert_eq!(RUNNING.load(Ordering::SeqCst), 0);
        let slot = Slot::take(&RUNNING).unwrap();
        let panicked = std::thread::spawn(move || {
            let _slot = slot;
            panic!("checkpoint job failed");
        })
        .join();
        assert!(panicked.is_err());
        assert_eq!(RUNNING.load(Ordering::SeqCst), 0, "a panicking job frees its slot");
    }

    /// Restores the only listed checkpoint of `history` while the CLI
    /// reports `prepared` as its prepared document.
    fn restore_from(history: &Path, prepared: &Path) -> Result<Value, Error> {
        let listed = history.join("checkpoint-1.json").to_string_lossy().into_owned();
        let path = listed.clone();
        let prepared = prepared.to_path_buf();
        let fake = Fake::new(move |args| match args[1].as_str() {
            "list" => Ok(json!([entry(&listed)])),
            _ => Ok(json!({"prepared": prepared})),
        });
        let run = |args: &[&OsStr]| fake.call(args);
        Job::Restore { tag: "manual", path, sessions: None, local: false }.run(&run, history)
    }

    #[test]
    fn an_unreadable_prepared_checkpoint_still_removes_its_folder() {
        let history = temp();
        for (contents, code) in [("not json", None), ("[]", Some("checkpoint_failed"))] {
            let run_dir = history.join("restore-bad");
            fs::create_dir_all(&run_dir).unwrap();
            fs::write(run_dir.join("layout.json"), contents).unwrap();
            let error = restore_from(&history, &run_dir.join("layout.json")).unwrap_err();
            if let Some(code) = code {
                assert_eq!(api::error_details(&error)["code"], code, "{contents}");
            }
            assert!(!run_dir.exists(), "{contents}: the prepared folder is removed");
        }
        let run_dir = history.join("restore-large");
        fs::create_dir_all(&run_dir).unwrap();
        fs::write(run_dir.join("layout.json"), vec![b' '; MAX_OUTPUT as usize + 1]).unwrap();
        let error = restore_from(&history, &run_dir.join("layout.json")).unwrap_err();
        assert_eq!(api::error_details(&error)["message"], "Prepared checkpoint is too large");
        assert!(!run_dir.exists());
        let _ = fs::remove_dir_all(history);
    }

    #[test]
    fn unexpected_prepared_locations_are_refused_and_never_removed() {
        let history = temp();
        let other = history.join("restore-other");
        let nested = history.join("sub").join("restore-x");
        for dir in [&other, &nested] {
            fs::create_dir_all(dir).unwrap();
            fs::write(dir.join("layout.json"), "{}").unwrap();
        }
        for prepared in [
            // Climbs out of one run folder into another.
            history.join("restore-a").join("..").join("restore-other").join("layout.json"),
            // Deeper than the history folder.
            nested.join("layout.json"),
            // Not the prepared document.
            other.join("ready.json"),
            // Not a run folder.
            history.join("sub").join("layout.json"),
        ] {
            let error = restore_from(&history, &prepared).unwrap_err();
            assert_eq!(api::error_details(&error)["code"], "checkpoint_failed", "{}", prepared.display());
        }
        assert!(other.join("layout.json").exists() && nested.join("layout.json").exists(), "nothing was removed");
        let _ = fs::remove_dir_all(history);
    }

    #[test]
    fn an_invalid_history_list_is_an_error_and_restores_nothing() {
        for listed in [json!({"path":"/h/m/checkpoint-1.json"}), json!([{"saved_at":1}])] {
            let fake = Fake::new(move |args| match args[1].as_str() {
                "list" => Ok(listed.clone()),
                _ => unreachable!("an invalid list never prepares"),
            });
            let run = |args: &[&OsStr]| fake.call(args);
            let error = Job::Restore { tag: "auto", path: "/h/m/checkpoint-1.json".into(), sessions: None, local: false }.run(&run, Path::new("/nowhere")).unwrap_err();
            assert_eq!(api::error_details(&error), json!({"code":"checkpoint_failed","message":"Invalid checkpoint list"}));
            assert_eq!(*fake.calls.borrow(), [["checkpoint", "list", "--tag", "auto"]]);
        }
    }

    #[cfg(unix)]
    #[test]
    fn run_cli_reports_oversized_output_without_waiting_for_the_timeout() {
        let dir = temp();
        let script = dir.join("gft");
        // More than the limit plus any pipe buffer: unread, it would block the CLI.
        fs::write(&script, format!("#!/bin/sh\nhead -c {} /dev/zero\n", MAX_OUTPUT + (1 << 20))).unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
        let started = Instant::now();
        let error = run_cli(&script, &[], 1).unwrap_err();
        assert_eq!(api::error_details(&error), json!({"code":"checkpoint_failed","message":"gft checkpoint printed too much"}));
        assert!(started.elapsed() < Duration::from_secs(30), "took {:?}", started.elapsed());
        let _ = fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn run_cli_reads_json_and_the_last_error_line() {
        let dir = temp();
        let script = dir.join("gft");
        fs::write(&script, "#!/bin/sh\nif [ \"$1\" = ok ]; then printf '{\"n\":%s}' \"$GRAFFITTY_CHECKPOINT_HISTORY\"; else echo note >&2; echo 'gft checkpoint: disk full' >&2; exit 3; fi\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(run_cli(&script, &[OsStr::new("ok")], 7).unwrap(), json!({"n":7}));
        let error = run_cli(&script, &[OsStr::new("no")], 7).unwrap_err();
        assert_eq!(api::error_details(&error), json!({"code":"checkpoint_failed","message":"disk full"}));
        let _ = fs::remove_dir_all(dir);
    }
}
