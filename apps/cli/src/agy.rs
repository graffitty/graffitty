//! Bind the visible AGY client to the exact conversation it streams.
//! Shared-server hooks cannot identify the pane that attached to it.
mod acp;
mod files;
mod graph;
pub(crate) mod hook;
pub(crate) mod locate;
mod sender;
mod watch;

use graph::Graph;
use sender::Sender;
pub(crate) use crate::integration_setup::agy_hooks::installed;
use graffitty_workspace_core::checkpoint::agent_locations;
use serde_json::{Value, json};
use std::{
    env,
    ffi::OsString,
    fs::{self, File},
    io::{self, BufRead, BufReader, IsTerminal, Write},
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc,
    time::{Duration, Instant},
};
use uuid::Uuid;

fn poll_delay(busy: bool, sending: bool) -> Duration {
    // Check for cancellation and delivery confirmation promptly during a turn.
    Duration::from_millis(if busy || sending { 100 } else { 500 })
}

fn stop_precedes_start(start: Option<&Value>, stop: Option<&Value>) -> bool {
    matches!((start, stop), (Some(a), Some(b)) if a["at"].as_u64() > b["at"].as_u64())
}

struct Binding {
    dir: PathBuf,
    id: String,
    nonce: String,
    _lock: File,
    graph: Graph,
    busy: bool,
    sender: Option<(Sender, Instant)>,
}

impl Binding {
    fn bind(root: &Path, id: &str, pid: u32) -> io::Result<Self> {
        let dir = root
            .join("antigravity-cli/brain")
            .join(id)
            .join(".system_generated/logs");
        // Empty conversations have no transcript directory until the first turn.
        fs::create_dir_all(&dir)?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(dir.join(".graffitty-lock"))?;
        fs2::FileExt::try_lock_exclusive(&lock)?;
        let nonce = Uuid::new_v4().to_string();
        let mut marker = tempfile::NamedTempFile::new_in(&dir)?;
        marker.write_all(nonce.as_bytes())?;
        marker.persist(dir.join(".graffitty-active"))?;
        Ok(Self {
            graph: Graph::new(
                id,
                pid,
                &dir.join("transcript.jsonl"),
                root.to_str().map(|root| {
                    let cwd = env::current_dir().ok();
                    restore(root, id, cwd.as_deref(), |name| env::var(name).ok())
                }),
            ),
            dir,
            id: id.into(),
            nonce,
            _lock: lock,
            busy: false,
            sender: None,
        })
    }
    fn marker(&self, event: &str) -> PathBuf {
        self.dir.join(format!(".graffitty-{event}-{}", self.nonce))
    }
    fn take(&self, event: &str) -> Option<Value> {
        let path = self.marker(event);
        let data = fs::read(&path).ok()?;
        fs::remove_file(path).ok()?;
        serde_json::from_slice(&data).ok()
    }
    fn step(&mut self, program: &Path, args: &[OsString], cancelled: bool, exiting: bool) {
        let start = self.take("start");
        let stop = self.take("stop");
        // A single filesystem notification can cover the end of one turn
        // and the start of the next. Preserve their order before checking the inbox.
        let next_turn = stop_precedes_start(start.as_ref(), stop.as_ref());
        let prompt = start.as_ref().and_then(|value| value["prompt"].as_str());
        if !next_turn && let Some(prompt) = prompt {
            self.busy = true;
            self.graph.submitted(prompt);
        }
        // Escape can cancel before agy emits a Stop hook.
        // A delayed Stop can belong to the preceding turn. Until the new
        // prompt is accepted, its sender must survive that old hook.
        if cancelled || (stop.is_some() && !self.graph.pending()) {
            let stop = stop.unwrap_or_default();
            self.busy = false;
            if cancelled || stop["interrupted"] == true {
                self.graph.stopped(true);
            } else if stop["error"] == false
                && let Some(text) = stop["text"].as_str()
            {
                self.graph.completed(text);
            } else {
                self.graph.stopped(false);
            }
            self.sender = None;
            if self.graph.pending() {
                self.graph.failed();
            }
        }
        if next_turn && let Some(prompt) = prompt {
            self.busy = true;
            self.graph.submitted(prompt);
        }
        if exiting {
            return;
        }
        if let Some((child, when)) = &mut self.sender {
            if child.exited() || (self.graph.pending() && when.elapsed() > Duration::from_secs(45))
            {
                self.sender = None;
                if self.graph.pending() {
                    self.graph.failed();
                }
            }
        }
        if let Some(prompt) = self.graph.tick(!self.busy && self.sender.is_none()) {
            match Sender::start(program, args, &self.id, &prompt) {
                Ok(child) => self.sender = Some((child, Instant::now())),
                Err(_) => self.graph.failed(),
            }
        }
    }
}

impl Drop for Binding {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.dir.join(".graffitty-active"));
        for event in ["start", "stop"] {
            let _ = fs::remove_file(self.marker(event));
        }
        self.graph.end();
    }
}

// Never discover by directory, title, the last modified transcript or a server-wide log.
fn observe(line: &str, current: &mut Option<String>) -> bool {
    let Some((file, rest)) = line.split_once(" conversation_manager.go:") else {
        return false;
    };
    if !file.starts_with('I') {
        return false;
    }
    let Some((_, message)) = rest.split_once("] ") else {
        return false;
    };
    if let Some(id) = message.strip_prefix("Streaming conversation ") {
        *current = Uuid::parse_str(id.trim()).ok().map(|id| id.to_string());
    } else if message.starts_with("Starting new conversation")
        || message.starts_with("project: switching to conversation")
    {
        *current = None;
    }
    message
        .strip_prefix("Cancelling in-progress response for conversation ")
        .is_some_and(|id| Some(id.trim()) == current.as_deref())
}

/// How a checkpoint relaunches this launcher on the same conversation. `env`
/// gives the client's variables; the ones it lacks are removed.
pub(crate) fn restore(
    profile: &str,
    id: &str,
    cwd: Option<&Path>,
    env: impl Fn(&str) -> Option<String>,
) -> Value {
    let env: serde_json::Map<_, _> = agent_locations("antigravity")
        .iter()
        .map(|name| (name.to_string(), json!(env(name))))
        .collect();
    json!({
        "command":["gft", "agent", "run", "agy", "--home", profile, "--", "--conversation", id],
        "env":env,
        "cwd":cwd.and_then(Path::to_str),
    })
}

pub(crate) fn profile_home(home: Option<&str>) -> io::Result<PathBuf> {
    home.map(PathBuf::from)
        .or_else(|| env::home_dir().map(|p| p.join(".gemini")))
        .filter(|p| p.is_absolute())
        .ok_or_else(|| io::Error::other("Expected an absolute AGY profile directory"))
}

pub(crate) fn run(argv: &[OsString]) -> std::process::ExitCode {
    match launch(argv) {
        Ok(code) => std::process::ExitCode::from(code),
        Err(error) => {
            eprintln!("agy: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}

fn launch(argv: &[OsString]) -> io::Result<u8> {
    let executable = if cfg!(windows) { "agy.exe" } else { "agy" };
    let program = env::split_paths(&env::var_os("PATH").unwrap_or_default())
        .map(|dir| dir.join(executable))
        .find(|p| p.is_absolute() && p.is_file())
        .ok_or_else(|| io::Error::other("Install agy on PATH"))?;
    let program = program.as_path();
    let (home, options) = match argv {
        [flag, path, rest @ ..] if flag == "--home" => {
            let path = path
                .to_str()
                .ok_or_else(|| io::Error::other("Invalid AGY profile path"))?;
            (Some(path), rest)
        }
        [flag] if flag == "--home" => return Err(io::Error::other("Missing AGY profile path")),
        _ => (None, argv),
    };
    let root = profile_home(home)?;
    let mut profile = OsString::from("--gemini_dir=");
    profile.push(&root);
    // Explicit -- separates profile setup from interactive client options.
    let interactive = matches!(options, [first, ..] if first == "--");
    if (!options.is_empty() && !interactive)
        || !io::stdin().is_terminal()
        || !io::stdout().is_terminal()
        || env::var_os("GRAFFITTY_PANE").is_none_or(|v| v.is_empty())
    {
        let mut direct = Command::new(program);
        if home.is_some() {
            direct.arg(&profile);
        }
        if options
            .first()
            .is_some_and(|a| a == "server" || a == "--server")
        {
            direct.env("AGY_ENABLE_SHARED_SERVER", "1");
        }
        direct.args(if interactive { &options[1..] } else { options });
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            return Err(direct.exec());
        }
        #[cfg(not(unix))]
        return Ok(direct.status()?.code().unwrap_or(1) as u8);
    }
    let options = if interactive { &options[1..] } else { options };
    let root = root.as_path();
    if !installed(root) {
        return Err(io::Error::other(format!(
            "Install the hooks first with gft integrate agent agy --home {:?} --apply",
            root
        )));
    }
    if options.iter().any(|s| {
        matches!(
            s.to_string_lossy()
                .split('=')
                .next()
                .unwrap_or_default()
                .trim_start_matches('-'),
            "gemini_dir" | "gemini-dir" | "log-file" | "server" | "no-server"
        )
    }) {
        return Err(io::Error::other("Use --home to select the shared profile"));
    }
    let args = [profile];
    let detached = || {
        let mut command = Command::new(program);
        command.args(&args);
        for key in [
            "GRAFFITTY_SOCKET",
            "GRAFFITTY_TOKEN",
            "GRAFFITTY_PANE",
            "GRAFFITTY_TAB_ID",
            "GRAFFITTY_SURFACE_ID",
        ] {
            command.env_remove(key);
        }
        command
    };
    let status = detached()
        .args(["server", "start"])
        .env("AGY_ENABLE_SHARED_SERVER", "1")
        .stdout(std::process::Stdio::null())
        .status()?;
    if !status.success() {
        return Ok(status.code().unwrap_or(1) as u8);
    }
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("client.log");
    let mut log = BufReader::new(File::create_new(&path)?);
    let (wake, events) = mpsc::sync_channel(1);
    let mut files = files::Files::new(&path, wake.clone());
    // Start the waiter first so a thread allocation failure cannot orphan the client.
    let (send_child, child) = mpsc::channel::<std::process::Child>();
    let (done, exit) = mpsc::channel();
    let exited = wake.clone();
    std::thread::Builder::new()
        .name("agy-client-exit".into())
        .spawn(move || {
            if let Ok(mut child) = child.recv() {
                let _ = done.send(child.wait());
                let _ = exited.try_send(());
            }
        })?;
    let mut client = Command::new(program);
    client.args(&args).args(options);
    if acp::fresh(options) {
        if let Some(id) = acp::create(detached()) {
            client.arg("--conversation").arg(id.to_string());
        }
    }
    let client = client
        .env("AGY_ENABLE_SHARED_SERVER", "1")
        .args(["--server", "--log-file"])
        .arg(&path)
        .spawn()?;
    // The interactive child handles Ctrl+C itself.
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGINT, libc::SIG_IGN);
    }
    #[cfg(windows)]
    let _ = ctrlc::set_handler(|| {});
    let pid = client.id();
    send_child
        .send(client)
        .map_err(|_| io::Error::other("Client waiter stopped"))?;
    let mut watch = None;
    let mut binding: Option<Binding> = None;
    let mut current = None;
    let mut line = String::new();
    loop {
        // Drain final hook markers before SessionEnd, without starting another delivery.
        let status = exit.try_recv().ok();
        let mut cancelled = None;
        while let Ok(n) = log.read_line(&mut line) {
            if n == 0 || !line.ends_with('\n') {
                break;
            }
            if observe(&line, &mut current) {
                cancelled = current.clone();
            }
            line.clear();
        }
        if binding.as_ref().map(|b| &b.id) != current.as_ref() {
            binding = None;
            if let Some(id) = &current {
                binding = Binding::bind(root, id, pid).ok();
            }
            if let Some(files) = &mut files {
                files.set_markers(binding.as_ref().map(|b| b.dir.as_path()));
            }
        }
        let healthy = files.as_ref().is_some_and(files::Files::healthy);
        let delay = if let Some(b) = &mut binding {
            let subscription = watch.get_or_insert_with(|| {
                graffitty_graph_protocol::Client::from_env()
                    .map(|client| watch::Watch::start(client, wake.clone()))
                    .unwrap_or_default()
            });
            b.graph.notify(subscription.take());
            b.step(
                program,
                &args,
                cancelled.as_ref() == Some(&b.id),
                status.is_some(),
            );
            let active = b.busy || b.sender.is_some();
            let rescan = if healthy && !cfg!(windows) {
                Duration::from_millis(if active { 500 } else { 2000 })
            } else {
                poll_delay(b.busy, b.sender.is_some())
            };
            rescan.min(b.graph.delay())
        } else if current.is_some() {
            Duration::from_millis(250)
        } else if healthy && !cfg!(windows) {
            Duration::from_secs(2)
        } else {
            poll_delay(false, false)
        };
        if let Some(status) = status {
            return Ok(status?.code().unwrap_or(1) as u8);
        }
        let _ = events.recv_timeout(delay);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn coalesced_hooks_keep_the_latest_turn_active() {
        let first = serde_json::json!({"at":1});
        let second = serde_json::json!({"at":2});
        assert!(stop_precedes_start(Some(&second), Some(&first)));
        assert!(!stop_precedes_start(Some(&first), Some(&second)));
        assert!(!stop_precedes_start(Some(&second), None));
    }

    #[test]
    fn slow_polling_only_when_idle() {
        assert_eq!(poll_delay(false, false), Duration::from_millis(500));
        for (busy, sending) in [(true, false), (false, true), (true, true)] {
            assert_eq!(poll_delay(busy, sending), Duration::from_millis(100));
        }
    }

    #[test]
    fn bind_only_the_client_stream() {
        let id = Uuid::new_v4().to_string();
        let mut current = None;
        observe(
            &format!("I1222 10:00:00 1 server.go:42] Created conversation {id}"),
            &mut current,
        );
        assert_eq!(current, None);
        observe(
            &format!("I1222 10:00:00 1 conversation_manager.go:1639] Streaming conversation {id}"),
            &mut current,
        );
        assert_eq!(current.as_ref(), Some(&id));
        let cancel = "I1222 10:00:00 1 conversation_manager.go:2685] Cancelling in-progress response for conversation ";
        assert!(!observe(
            &format!("{cancel}{}", Uuid::new_v4()),
            &mut current
        ));
        assert!(observe(&format!("{cancel}{id}"), &mut current));
        observe(
            "I1222 10:00:00 1 conversation_manager.go:983] Starting new conversation",
            &mut current,
        );
        assert_eq!(current, None);
        observe(
            "I1222 10:00:00 1 conversation_manager.go:1] Streaming conversation ../other",
            &mut current,
        );
        assert_eq!(current, None);
    }
}
