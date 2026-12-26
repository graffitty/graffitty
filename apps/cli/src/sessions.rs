//! Native checkpoint storage and conservative PID-to-conversation discovery.
//! Ported from tmux-restore-agents' foreground ownership / exact-ID approach.
use crate::platform::OpenOptionsExt;
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use crate::options::CheckpointCommand;
use graffitty_workspace_core::{checkpoint::{checkpoint_name, summary_counts}, checkpoint_preview::{Preview, select_sessions}};
use graffitty_protocol::spawn::CheckpointShell;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    io::{BufRead, BufReader, Read, Write},

    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn running_contexts() -> Result<Vec<(String, String)>> {
    use crate::transport::Stream;
    let mut contexts = Vec::new();
    #[cfg(unix)]
    let uid = fs::metadata(home())?.uid();
    // AgentAPI uses /tmp on Unix, which differs from macOS TMPDIR.
    let root = if cfg!(unix) { PathBuf::from("/tmp") } else { std::env::temp_dir() };
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if !entry
            .file_name()
            .to_string_lossy()
            .starts_with("graffitty-")
        {
            continue;
        }
        let meta = entry.path().symlink_metadata()?;
        if !meta.is_dir() { continue; }
        #[cfg(unix)]
        if meta.uid() != uid || meta.permissions().mode() & 0o777 != 0o700 {
            continue;
        }
        let path = entry.path().join("session.json");
        let Ok(meta) = path.symlink_metadata() else {
            continue;
        };
        if !meta.is_file()

            || meta.len() > 4096
        {
            continue;
        }
        #[cfg(unix)]
        if meta.uid() != uid || meta.permissions().mode() & 0o077 != 0 { continue; }
        let Ok(bytes) = fs::read(&path) else {
            continue;
        };
        let Ok(v) = serde_json::from_slice::<Value>(&bytes) else {
            continue;
        };
        if let (Some(socket), Some(token)) = (v["socket"].as_str(), v["token"].as_str()) {
            if (socket.starts_with("tcp://127.0.0.1:") || Path::new(socket) == entry.path().join("api.sock"))
                && Stream::connect(socket).is_ok()
            {
                contexts.push((socket.to_owned(), token.to_owned()));
            }
        }
    }
    Ok(contexts)
}

/// List local owners across independent state directories. The runtime marker
/// contains only a PID and path. Read credentials from the private descriptor and
/// require its endpoint to belong to the runtime that advertised it.
fn agent_owners() -> Result<Vec<(String, String)>> {
    #[cfg(unix)]
    let base = PathBuf::from("/tmp");
    #[cfg(windows)]
    let base = std::env::temp_dir();
    let mut owners = BTreeMap::new();
    for entry in fs::read_dir(base)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let Some(id) = name.strip_prefix("graffitty-core-") else { continue };
        if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let dir = entry.path();
        let Ok(meta) = dir.symlink_metadata() else { continue };
        if !meta.is_dir() { continue; }
        #[cfg(unix)]
        if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
            continue;
        }
        let marker = dir.join("agent-owner.json");
        let Ok(meta) = marker.symlink_metadata() else { continue };
        if !meta.is_file() || meta.len() > 16384 { continue; }
        let Ok(bytes) = fs::read(marker) else { continue };
        let Ok(owner) = serde_json::from_slice::<Value>(&bytes) else { continue };
        let Some(pid) = owner["pid"].as_i64().filter(|pid| *pid > 0) else { continue };
        if process(pid).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound
            || cfg!(unix) && e.raw_os_error() == Some(libc::ESRCH)) { continue; }
        let Some(path) = owner["descriptor"].as_str().map(Path::new) else { continue };
        if !path.is_absolute() { continue; }
        let Ok((endpoint, token)) = graffitty_graph_protocol::local_server_at(path) else { continue };
        #[cfg(unix)]
        let expected = format!("ipc://{}/session.sock", dir.display());
        #[cfg(windows)]
        let expected = format!(r"ipc://\\.\pipe\{name}");
        if endpoint == expected {
            owners.insert(endpoint, token);
        }
    }
    Ok(owners.into_iter().collect())
}

pub fn discover_agent_context(thread_id: &str) -> Result<(String, String)> {
    uuid::Uuid::parse_str(thread_id)?;
    let home = crate::agent_bridge::provider_home("codex").canonicalize()?;
    let owners = agent_owners()?;
    let params = json!({"thread_id":thread_id, "provider_home":home});
    let replies = std::thread::scope(|scope| {
        let jobs: Vec<_> = owners.into_iter().map(|(endpoint, token)| {
            let params = params.clone();
            scope.spawn(move || {
                let reply = crate::call_context("agent.context", params,
                    Duration::from_secs(30), Some((endpoint.clone(), token)));
                (endpoint, reply)
            })
        }).collect();
        jobs.into_iter().map(|job| job.join().expect("agent lookup")).collect::<Vec<_>>()
    });
    select_agent_context(replies)
}

/// Pick the one server that owns this thread. Any reply other than
/// `unresolved_thread` (including an unreachable server) fails the lookup,
/// so a message never goes to the wrong pane on another server.
fn select_agent_context(replies: Vec<(String, Value)>) -> Result<(String, String)> {
    let mut matches = Vec::new();
    for (endpoint, reply) in replies {
        if reply["error"]["code"] == "unresolved_thread" { continue; }
        let result = graffitty_graph_protocol::response("agent.context", reply)?;
        let token = result["token"].as_str().filter(|s| !s.is_empty())
            .ok_or("Session server returned no pane capability")?;
        matches.push((endpoint, token.to_owned()));
    }
    match matches.len() {
        1 => Ok(matches.pop().unwrap()),
        0 => Err("No live Graffitty pane matches this Codex home and thread. Resume the thread in its Graffitty pane.".into()),
        n => Err(format!("Found {n} live Graffitty panes for this Codex home and thread across servers. Close duplicate clients before retrying.").into()),
    }
}

pub fn discover_context() -> Result<(String, String)> {
    let mut contexts = running_contexts()?;
    if contexts.len() != 1 {
        return Err(format!(
            "Found {} running Graffitty instances; run save inside the intended window",
            contexts.len()
        )
        .into());
    }
    Ok(contexts.remove(0))
}

fn home() -> PathBuf {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_default()
}
fn root() -> PathBuf {
    std::env::var_os("GRAFFITTY_CHECKPOINT_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::var_os("XDG_STATE_HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| home().join(".local/state"))
                .join("graffitty/checkpoints")
        })
}
fn directory(tag: &str) -> Result<PathBuf> {
    if tag.is_empty() || tag.len() > 100 || tag.chars().any(char::is_control) {
        return Err("tag must contain 1–100 printable bytes".into());
    }
    // Hex is injective even on case-insensitive filesystems; never interpret tag as a path.
    Ok(root().join(
        tag.as_bytes()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>(),
    ))
}
fn private_dir(path: &Path) -> Result<()> {
    fs::create_dir_all(path)?;
    #[cfg(unix)]
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    #[cfg(windows)]
    graffitty_session_transport::local_json::restrict_directory(path)?;
    Ok(())
}
// One lock per tag coordinates CLI writers, auto-save workers and readers.
// Atomic rename prevents partial documents; it does not serialize retention.
fn lock_history(dir: &Path) -> Result<fs::File> {
    private_dir(dir)?;
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(dir.join("history.lock"))?;
    lock.lock()?;
    Ok(lock)
}
fn atomic(path: &Path, bytes: &[u8], mode: u32) -> Result<()> {
    let temp = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&temp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        fs::rename(&temp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}
fn write_checkpoint(path: &Path, v: &Value) -> Result<()> {
    let bytes = serde_json::to_vec_pretty(v)?;
    if bytes.len() > 4 * 1024 * 1024 {
        return Err("checkpoint exceeds 4 MiB".into());
    }
    atomic(path, &bytes, 0o600)
}
fn history(dir: &Path) -> Result<Vec<PathBuf>> {
    if !dir.exists() {
        return Ok(vec![]);
    }
    let mut paths = fs::read_dir(dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .starts_with("checkpoint-")
                && p.extension().is_some_and(|e| e == "json")
        })
        .collect::<Vec<_>>();
    paths.sort();
    paths.reverse();
    Ok(paths)
}
fn read(path: &Path) -> Result<Value> {
    let bytes = fs::read(path)?;
    if bytes.len() > 4 * 1024 * 1024 {
        return Err("checkpoint exceeds 4 MiB".into());
    }
    let value: Value = serde_json::from_slice(&bytes)?;
    validate(&value)?;
    Ok(value)
}
const NOT_IN_HISTORY: &str = "Checkpoint is not in this history";
/// The path of the history entry `checkpoint` names, by index in `dir` or by
/// path in any tag, with that history locked. An entry pruned or replaced
/// before the lock is an error.
fn locked_entry(dir: &Path, checkpoint: &str) -> Result<(PathBuf, fs::File)> {
    if let Ok(index) = checkpoint.parse::<usize>() {
        let lock = lock_history(dir)?;
        let (path, _) = restorable_history(dir)?.nth(index).ok_or("checkpoint index not found")?;
        return Ok((path, lock));
    }
    let path = std::path::absolute(checkpoint)?;
    let dir = path.parent().ok_or(NOT_IN_HISTORY)?;
    let parent = |path: &Path| fs::canonicalize(path).ok().and_then(|path| path.parent().map(Path::to_path_buf));
    if parent(dir).is_none_or(|parent| Some(parent) != fs::canonicalize(root()).ok()) {
        return Err(NOT_IN_HISTORY.into());
    }
    let lock = lock_history(dir)?;
    if !history(dir)?.contains(&path) {
        return Err(NOT_IN_HISTORY.into());
    }
    Ok((path, lock))
}
/// A history entry as `checkpoint list` prints it.
fn listed(path: &Path, v: &Value) -> Value {
    // One Graffitty window is one session; tabs and panes (terminals
    // and chromiums) are summed across them, as tmux-restore-agents lists.
    let (windows, tabs, panes, agents) = summary_counts(v);
    json!({"path":path,"saved_at":v["saved_at"],"name":v["name"],"windows":windows,"tabs":tabs,"panes":panes,"agents":agents})
}
// List and numeric restore share the same ordering of restorable entries.
fn restorable_history(dir: &Path) -> Result<impl Iterator<Item = (PathBuf, Value)>> {
    Ok(history(dir)?.into_iter().filter_map(|path| {
        let value = read(&path).ok()?;
        Some((path, value))
    }))
}
pub use crate::checkpoint::validate;
fn output(program: &str, args: &[&str]) -> Option<String> {
    output_with(program, args, &[])
}
/// Runs a provider command in an agent's own locations: a value sets a
/// variable, and None removes one the agent did not have.
fn output_with(program: &str, args: &[&str], env: &[(&str, Option<&str>)]) -> Option<String> {
    // Files, not pipes: a verbose provider cannot deadlock before the timeout.
    let path = std::env::temp_dir().join(format!("graffitty-discovery-{}", uuid::Uuid::new_v4()));
    let file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&path)
        .ok()?;
    let result = (|| {
        let mut command = Command::new(program);
        for (name, value) in env {
            match value {
                Some(value) => command.env(name, value),
                None => command.env_remove(name),
            };
        }
        let mut child = command
            .args(args)
            .env("LC_ALL", "C")
            .env("TZ", "UTC")
            .stdout(file)
            .stderr(Stdio::null())
            .stdin(Stdio::null())
            .spawn()
            .ok()?;
        let start = std::time::Instant::now();
        loop {
            if let Some(status) = child.try_wait().ok()? {
                if !status.success() {
                    return None;
                }
                break;
            }
            if start.elapsed() > Duration::from_secs(8) {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        if fs::metadata(&path).ok()?.len() > 4 * 1024 * 1024 {
            return None;
        }
        fs::read_to_string(&path).ok()
    })();
    let _ = fs::remove_file(path);
    result
}
#[derive(Clone)]
pub(crate) struct Process {
    pub(crate) pid: i64,
    pub(crate) parent: i64,
    pub(crate) group: i64,
    pub(crate) foreground: i64,
    pub(crate) tty: String,
    pub(crate) state: String,
    pub(crate) started: String,
    /// Linux `/proc/<pid>/stat` starttime in clock ticks since boot. `started`
    /// truncates it to seconds; providers that record ticks compare these.
    pub(crate) start_ticks: Option<u64>,
    pub(crate) executable: String,
}

/// How Claude Code writes `procStart` on one platform.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProcStartForm {
    /// macOS `ps -o lstart=` text, matching `started`.
    LstartText,
    /// Linux `/proc/<pid>/stat` starttime clock ticks, matching `start_ticks`.
    /// Claude's Linux build reads only `/proc` (no `ps` text fallback).
    ProcTicks,
    /// Windows creation time as a decimal FILETIME (100 ns since 1601),
    /// matching `started` as read by `GetProcessTimes`.
    Filetime,
}

#[cfg(windows)]
const HOST_PROC_START_FORM: ProcStartForm = ProcStartForm::Filetime;
#[cfg(any(target_os = "linux", target_os = "android"))]
const HOST_PROC_START_FORM: ProcStartForm = ProcStartForm::ProcTicks;
#[cfg(not(any(windows, target_os = "linux", target_os = "android")))]
const HOST_PROC_START_FORM: ProcStartForm = ProcStartForm::LstartText;

/// Whether a provider's recorded process start names this process.
///
/// The session registry is keyed by PID, so this exact birth-time comparison
/// is what rejects a stale record left behind for a recycled PID.
pub(crate) fn proc_start_matches(recorded: &str, p: &Process) -> bool {
    proc_start_matches_in(HOST_PROC_START_FORM, recorded, p)
}

fn proc_start_matches_in(form: ProcStartForm, recorded: &str, p: &Process) -> bool {
    let recorded = recorded.split_whitespace().collect::<Vec<_>>().join(" ");
    let number = |text: &str| {
        (!text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()))
            .then(|| text.parse::<u64>().ok())
            .flatten()
    };
    match form {
        // Ticks only; a process read without ticks cannot match them.
        ProcStartForm::ProcTicks => {
            number(&recorded).is_some_and(|ticks| Some(ticks) == p.start_ticks)
        }
        ProcStartForm::LstartText => {
            !recorded.is_empty() && number(&recorded).is_none() && recorded == p.started
        }
        // Exact 100 ns creation time; both sides must be plain decimal.
        ProcStartForm::Filetime => {
            number(&recorded).is_some_and(|time| number(&p.started) == Some(time))
        }
    }
}
#[cfg(windows)]
pub(crate) fn processes() -> HashMap<i64, Process> {
    crate::platform::processes(None)
}
#[cfg(any(target_os = "macos", target_os = "linux", target_os = "android"))]
pub(crate) fn processes() -> HashMap<i64, Process> {
    crate::process_inventory::processes()
}
#[cfg(all(unix, not(any(target_os = "macos", target_os = "linux", target_os = "android"))))]
pub(crate) fn processes() -> HashMap<i64, Process> {
    process_list(&output("ps", &["-ax", "-o", PROCESS_LIST_FORMAT]).unwrap_or_default())
}

/// Only the supplied panes need executable paths and creation times during discovery.
pub(crate) fn pane_processes(roots: &[i64]) -> HashMap<i64, Process> {
    #[cfg(windows)]
    { crate::platform::processes(Some(roots)) }
    #[cfg(any(target_os = "macos", target_os = "linux", target_os = "android"))]
    { crate::process_inventory::panes(roots) }
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "linux", target_os = "android"))))]
    { let _ = roots; processes() }
}

#[cfg(windows)]
pub(crate) use crate::platform::process;
#[cfg(any(target_os = "macos", target_os = "linux", target_os = "android"))]
pub(crate) use crate::process_inventory::process;
#[cfg(all(unix, not(any(target_os = "macos", target_os = "linux", target_os = "android"))))]
pub(crate) fn process(pid: i64) -> std::io::Result<Process> {
    processes().remove(&pid).ok_or(std::io::ErrorKind::NotFound.into())
}

/// The columns of a process list: `ps -ax -o` with this format prints one.
pub(crate) const PROCESS_LIST_FORMAT: &str = "pid=,ppid=,pgid=,tpgid=,tty=,state=,lstart=,comm=";

/// The processes in a list of `PROCESS_LIST_FORMAT` lines.
pub(crate) fn process_list(text: &str) -> HashMap<i64, Process> {
    text.lines()
        .filter_map(|line| {
            let fields: Vec<_> = line.split_whitespace().collect();
            if fields.len() < 12 {
                return None;
            }
            let p = Process {
                pid: fields[0].parse().ok()?,
                parent: fields[1].parse().ok()?,
                group: fields[2].parse().ok()?,
                foreground: fields[3].parse().ok()?,
                tty: fields[4].into(),
                state: fields[5].into(),
                started: fields[6..11].join(" "),
                start_ticks: None,
                executable: fields[11..].join(" "),
            };
            Some((p.pid, p))
        })
        .collect()
}
/// The agent CLI an executable runs as. Claude's native installer runs
/// `…/claude/versions/<version>`, a file named after its version. The `agy`
/// command can be a wrapper around a program named `antigravity`.
pub(crate) fn agent_name(executable: &str) -> Option<&'static str> {
    let path = Path::new(executable);
    let stem = path.file_stem()?.to_str()?;
    if let Some(name) = ["claude", "codex", "opencode", "pi"].into_iter().find(|name| *name == stem) {
        return Some(name);
    }
    if ["agy", "antigravity"].contains(&stem) {
        return Some("antigravity");
    }
    let mut parents = path.ancestors().skip(1);
    (parents.next()?.file_name()? == "versions" && parents.next()?.file_name()? == "claude").then_some("claude")
}

/// Whether a hook runs in a session hosted by the provider's background
/// daemon instead of in a terminal, and the conversation it was forked from.
/// `commands` are the hook's ancestors' command lines, nearest first.
pub(crate) fn background_session(commands: &[String]) -> Option<Option<String>> {
    if !commands.iter().any(|c| c.split_whitespace().any(|a| a == "--bg-pty-host")) {
        return None;
    }
    // The session's own process comes before its pty host: `--resume <transcript> --fork-session`.
    let parent = commands.iter().find_map(|command| {
        let args: Vec<_> = command.split_whitespace().collect();
        if args.contains(&"--bg-pty-host") || !args.contains(&"--fork-session") {
            return None;
        }
        // The transcript path may contain spaces; a bare session id has none.
        let source = command.split_once("--resume ")?.1;
        let source = source.find(".jsonl").map_or_else(|| source.split_whitespace().next().unwrap_or(""), |end| &source[..end]);
        Path::new(source).file_name().and_then(|s| s.to_str()).filter(|s| !s.is_empty()).map(str::to_owned)
    });
    Some(parent)
}

/// Command lines of a process's ancestors, nearest first.
#[cfg(unix)]
pub(crate) fn ancestor_commands(pid: i64, table: &HashMap<i64, Process>) -> Vec<String> {
    let mut commands = Vec::new();
    let mut cursor = table.get(&pid).map_or(0, |p| p.parent);
    let mut seen = HashSet::new();
    while cursor > 1 && seen.insert(cursor) && commands.len() < 8 {
        let Some(process) = table.get(&cursor) else { break };
        if let Ok(output) = std::process::Command::new("ps").args(["-o", "args=", "-p", &cursor.to_string()]).output() {
            commands.push(String::from_utf8_lossy(&output.stdout).trim().to_owned());
        }
        cursor = process.parent;
    }
    commands
}

#[cfg(not(unix))]
pub(crate) fn ancestor_commands(_: i64, _: &HashMap<i64, Process>) -> Vec<String> {
    Vec::new()
}

pub(crate) fn hook_owner<'a>(
    pid: i64,
    provider: &str,
    table: &'a HashMap<i64, Process>,
) -> Option<&'a Process> {
    // Hook runners insert shells and may detach their own process group/TTY.
    // Walk actual ancestors, never trust an inherited PID or pick an unrelated process.
    //
    // The walk ends where it would leave the terminal the agent runs in. What
    // started that terminal is not the agent of this pane, even when it is the
    // same program: an agent that launches Graffitty, or runs its tests, is an
    // ancestor of every hook inside.
    let on_terminal = |process: &Process| !process.tty.is_empty() && !process.tty.starts_with('?');
    let mut terminal: Option<&str> = None;
    let mut cursor = pid;
    let mut seen = HashSet::new();
    while cursor > 1 && seen.insert(cursor) {
        let process = table.get(&cursor)?;
        // Runner shells without a terminal are passed through; another
        // terminal is where the walk stops.
        if on_terminal(process) {
            match terminal {
                Some(tty) if process.tty != tty => return None,
                _ => terminal = Some(&process.tty),
            }
        }
        if cursor != pid
            && !process.state.contains('Z')
            && agent_name(&process.executable) == Some(provider)
        {
            return Some(process);
        }
        cursor = process.parent;
    }
    None
}

/// The agent whose conversation a checkpoint saves for a pane. Live discovery
/// leaves Antigravity to its launcher, so only this looks for an `agy` client:
/// it owns the pane when every other agent there runs below it.
fn saved_agent(pid: i64, table: &HashMap<i64, Process>) -> Option<&Process> {
    let candidates = foreground_agents(pid, table);
    let below = |process: &Process, owner: i64| {
        let mut seen = HashSet::new();
        let mut cursor = process.pid;
        while cursor != owner {
            if !seen.insert(cursor) { return false; }
            let Some(process) = table.get(&cursor) else { return false };
            cursor = process.parent;
        }
        true
    };
    candidates.iter().copied()
        .find(|p| agent_name(&p.executable) == Some("antigravity") && candidates.iter().all(|other| below(other, p.pid)))
        .or_else(|| foreground(pid, table))
        .filter(|p| matches!(agent_name(&p.executable), Some("claude" | "codex" | "antigravity")))
}
#[cfg(windows)]
fn foreground_agents(pid: i64, table: &HashMap<i64, Process>) -> Vec<&Process> {
    if !table.contains_key(&pid) { return vec![]; }
    let mut descendants = HashSet::from([pid]);
    loop {
        let before = descendants.len();
        for process in table.values() {
            if descendants.contains(&process.parent) && table.get(&process.parent).is_some_and(|parent| parent.started.parse::<u64>().ok().zip(process.started.parse::<u64>().ok()).is_some_and(|(parent, child)| parent <= child)) {
                descendants.insert(process.pid);
            }
        }
        if descendants.len() == before { break; }
    }
    table.values().filter(|p| descendants.contains(&p.pid) &&
        Path::new(&p.executable).file_stem().and_then(|s| s.to_str()).is_some_and(|s| ["claude", "codex", "opencode", "pi", "agy", "antigravity"].contains(&s))).collect()
}
#[cfg(windows)]
pub(crate) fn foreground(pid: i64, table: &HashMap<i64, Process>) -> Option<&Process> {
    let mut candidates = foreground_agents(pid, table);
    candidates.retain(|p| agent_name(&p.executable) != Some("antigravity"));
    // A Codex TUI can own a same-named daemon child. Its listener is the
    // process-bound identity used by daemon inventory verification, so resolve
    // that identity before treating a same-named descendant as a package shim.
    let listeners: Vec<_> = candidates.iter().copied()
        .filter(|p| Path::new(&p.executable).file_stem().and_then(|s| s.to_str()) == Some("codex")
            && !crate::codex_discovery::listener_ports(p.pid).is_empty()).collect();
    if listeners.len() == 1 { return Some(listeners[0]); }
    if listeners.len() > 1 { return None; }
    // Package-manager shims can keep a same-named parent alive while the
    // actual native CLI runs below it. Keep the leaf of that provider chain;
    // unrelated sibling workers remain ambiguous.
    let candidates: Vec<_> = candidates.iter().copied().filter(|candidate| {
        !candidates.iter().any(|other| {
            if other.pid == candidate.pid
                || Path::new(&other.executable).file_stem() != Path::new(&candidate.executable).file_stem() {
                return false;
            }
            let mut cursor = other.parent;
            let mut seen = HashSet::new();
            while seen.insert(cursor) {
                if cursor == candidate.pid { return true; }
                let Some(parent) = table.get(&cursor) else { break };
                cursor = parent.parent;
            }
            false
        })
    }).collect();
    if candidates.len() == 1 { return Some(candidates[0]); }
    // Windows package-manager launchers and detached daemon children can also
    // be named codex.exe. The frontend's TCP listener identifies the process
    // to verify against the daemon inventory; never guess between listeners.
    let listeners: Vec<_> = candidates.iter().copied()
        .filter(|p| !crate::codex_discovery::listener_ports(p.pid).is_empty()).collect();
    if listeners.len() == 1 { Some(listeners[0]) } else { None }
}
#[cfg(unix)]
fn foreground_agents(pid: i64, table: &HashMap<i64, Process>) -> Vec<&Process> {
    let Some(shell) = table.get(&pid) else { return vec![] };
    if shell.foreground <= 0 || ["?", "??", "-"].contains(&shell.tty.as_str()) {
        return vec![];
    }
    let mut descendants = HashSet::from([pid]);
    loop {
        let before = descendants.len();
        for p in table.values() {
            if descendants.contains(&p.parent) {
                descendants.insert(p.pid);
            }
        }
        if descendants.len() == before {
            break;
        }
    }
    table
        .values()
        .filter(|p| {
            descendants.contains(&p.pid)
                && p.group == shell.foreground
                && p.tty == shell.tty
                && !p.state.contains('Z')
                && agent_name(&p.executable).is_some()
        })
        .collect()
}
#[cfg(unix)]
pub(crate) fn foreground(pid: i64, table: &HashMap<i64, Process>) -> Option<&Process> {
    let mut candidates = foreground_agents(pid, table);
    candidates.retain(|p| agent_name(&p.executable) != Some("antigravity"));
    if candidates.len() == 1 {
        Some(candidates[0])
    } else {
        None
    }
}
/// The conversation a Codex TUI shows, from its daemon's loaded threads. A
/// thread with no transcript yet has nothing to resume.
fn codex_daemon_thread(pid: i64, env: &BTreeMap<String, String>) -> Option<String> {
    let ports = crate::codex_discovery::listener_ports(pid);
    if ports.is_empty() { return None; }
    let codex_home = env.get("CODEX_HOME").filter(|dir| !dir.is_empty()).map(PathBuf::from)
        .unwrap_or_else(|| home().join(".codex"));
    let mut rpc = crate::codex_discovery::Rpc::connect(&codex_home).ok()?;
    let records = crate::codex_discovery::inventory(&mut rpc, &HashMap::new()).ok()?;
    let found = crate::codex_discovery::select(&records, &ports, &codex_home).ok()?;
    found["transcript_path"].is_string().then(|| canonical_id(&found["session_id"])).flatten()
}
fn canonical_id(v: &Value) -> Option<String> {
    let s = v.as_str()?;
    let id = uuid::Uuid::parse_str(s).ok()?.hyphenated().to_string();
    (id == s).then_some(id)
}
// A GUI launch can omit /usr/sbin from PATH. Losing the open rollout
// makes the next checkpoint lose the agent's conversation.
#[cfg(target_os = "macos")]
pub(crate) const LSOF: &str = "/usr/sbin/lsof";
#[cfg(not(target_os = "macos"))]
pub(crate) const LSOF: &str = "lsof";

pub(crate) fn open_paths(pid: i64) -> Vec<PathBuf> {
    let proc = PathBuf::from(format!("/proc/{pid}/fd"));
    if let Ok(entries) = fs::read_dir(proc) {
        return entries
            .filter_map(|e| fs::read_link(e.ok()?.path()).ok())
            .collect();
    }
    output(LSOF, &["-n", "-P", "-Fn", "-p", &pid.to_string()])
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.strip_prefix("n/").map(|p| PathBuf::from(format!("/{p}"))))
        .collect()
}
/// The provider locations an agent process was started with, read from its
/// own environment: a shell alias can give each agent its own account.
///
/// Where the OS withholds that, discovery searches this helper's locations
/// instead, so a resume still reuses the ones its conversation was found in.
fn locations(p: &Process, kind: &str) -> BTreeMap<String, String> {
    let names = graffitty_workspace_core::checkpoint::agent_locations(kind);
    u32::try_from(p.pid)
        .ok()
        .and_then(|pid| graffitty_platform::process_env::variables(pid, names))
        .unwrap_or_else(|| {
            names.iter().filter_map(|name| Some((name.to_string(), std::env::var(name).ok()?))).collect()
        })
}
// Process titles can be just "codex". Keep the actual provider image when available.
fn agent_image(pid: i64, kind: &str) -> Option<String> {
    #[cfg(target_os = "macos")]
    let path = {
        let mut bytes = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        let count = unsafe { libc::proc_pidpath(pid.try_into().ok()?, bytes.as_mut_ptr().cast(), bytes.len() as u32) };
        if count <= 0 { return None; }
        std::str::from_utf8(bytes.get(..count as usize)?).ok()?.trim_end_matches('\0').to_owned()
    };
    #[cfg(target_os = "linux")]
    let path = fs::read_link(format!("/proc/{pid}/exe")).ok()?.into_os_string().into_string().ok()?;
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    let path = { let _ = pid; String::new() };
    (Path::new(&path).is_absolute() && agent_name(&path) == Some(kind)).then_some(path)
}

fn agent(p: &Process, claude: &mut HashMap<BTreeMap<String, String>, Option<Value>>) -> Value {
    let kind = agent_name(&p.executable).unwrap_or_default();
    let mut env = locations(p, kind);
    if kind == "antigravity" {
        let client = crate::agy::locate::client(p.pid);
        // The process can be a versioned program that `agy` starts and the
        // next update removes, so only a program named `agy` is kept.
        let executable = agent_image(p.pid, kind)
            .filter(|path| Path::new(path).file_stem().is_some_and(|stem| stem == "agy"))
            .unwrap_or_else(|| "agy".into());
        return json!({"kind":kind,"session_id":client.conversation,"executable":executable,"env":env,
            "profile":client.profile,"shared":client.shared,"pid":p.pid,"started":p.started});
    }
    let mut id = None;
    if kind == "claude" {
        // `claude agents` lists only the sessions of its own configuration.
        let records = claude.entry(env.clone()).or_insert_with(|| {
            let variables: Vec<_> = graffitty_workspace_core::checkpoint::agent_locations(kind)
                .iter()
                .map(|name| (*name, env.get(*name).map(String::as_str)))
                .collect();
            output_with("claude", &["agents", "--json"], &variables)
                .and_then(|s| serde_json::from_str(&s).ok())
        });
        let matches: Vec<_> = records
            .as_ref()
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|r| r["pid"] == p.pid && r["kind"] == "interactive")
            .collect();
        if matches.len() == 1 {
            id = canonical_id(&matches[0]["sessionId"]);
        } else if matches.is_empty() {
            let config = env
                .get("CLAUDE_CONFIG_DIR")
                .filter(|dir| !dir.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| home().join(".claude"));
            let path = config.join(format!("sessions/{}.json", p.pid));
            if let Ok(bytes) = fs::read(path) {
                if bytes.len() <= 1024 * 1024 {
                    if let Ok(r) = serde_json::from_slice::<Value>(&bytes) {
                        if r["pid"] == p.pid
                            && r["kind"] == "interactive"
                            && r["entrypoint"] == "cli"
                            && r["procStart"].as_str().is_some_and(|s| proc_start_matches(s, p))
                        {
                            id = canonical_id(&r["sessionId"]);
                        }
                    }
                }
            }
        }
    } else if kind == "codex" {
        let mut ids = HashSet::new();
        let mut homes = HashSet::new();
        let mut invalid = false;
        for path in open_paths(p.pid) {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            if !name.starts_with("rollout-") || !name.ends_with(".jsonl") {
                continue;
            }
            let Some(root) = path
                .ancestors()
                .find(|p| p.file_name().is_some_and(|n| n == "sessions"))
                .and_then(Path::parent)
            else {
                continue;
            };
            let record = (|| -> Option<Value> {
                if path.symlink_metadata().ok()?.file_type().is_symlink() {
                    return None;
                }
                let mut line = String::new();
                BufReader::new(fs::File::open(&path).ok()?)
                    .take(1024 * 1024 + 1)
                    .read_line(&mut line)
                    .ok()?;
                if line.len() > 1024 * 1024 {
                    return None;
                }
                serde_json::from_str(&line).ok()
            })();
            if let Some(r) = record.filter(|r| r["type"] == "session_meta") {
                let thread = canonical_id(&r["payload"]["id"]);
                let session = canonical_id(&r["payload"]["session_id"]);
                if thread.is_some_and(|t| name.ends_with(&format!("-{t}.jsonl")))
                    && session.is_some()
                {
                    ids.insert(session.unwrap());
                    homes.insert(root.to_path_buf());
                } else {
                    invalid = true;
                }
            } else {
                invalid = true;
            }
        }
        if !invalid && ids.len() == 1 && homes.len() == 1 {
            id = ids.into_iter().next();
            // The rollout proves which home holds the conversation. Keep the
            // process's own spelling of it unless that points elsewhere.
            let proven = homes.into_iter().next().unwrap();
            let declared = env
                .get("CODEX_HOME")
                .filter(|dir| !dir.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| home().join(".codex"));
            if fs::canonicalize(declared).ok() != fs::canonicalize(&proven).ok() {
                env.insert("CODEX_HOME".into(), proven.to_string_lossy().into_owned());
            }
        }
    }
    // Codex 0.17x writes rollouts through its app-server daemon, so the TUI
    // holds none open. Ask the daemon which thread this TUI's listener serves,
    // as live discovery does (agent_bridge).
    if kind == "codex" && id.is_none() {
        id = codex_daemon_thread(p.pid, &env);
    }
    let executable = agent_image(p.pid, kind).unwrap_or_else(|| p.executable.clone());
    json!({"kind":kind,"session_id":id,"executable":executable,"env":env,"pid":p.pid,"started":p.started})
}
fn enrich(v: &mut Value, table: HashMap<i64, Process>) -> Result<()> {
    let mut claude = HashMap::new();
    for window in v["windows"].as_array_mut().unwrap() {
        for pane in window["panes"].as_array_mut().unwrap() {
            let pid = pane["pid"].as_i64().unwrap_or(-1);
            if !table.contains_key(&pid) {
                return Err(format!(
                    "pane {} shell is no longer running; checkpoint not written",
                    pane["id"]
                )
                .into());
            }
            pane.as_object_mut().unwrap().remove("agent");
            // A node that exited since the server's capture cannot relaunch.
            if pane["node"]["pid"].as_i64().is_some_and(|pid| !table.contains_key(&pid)) {
                pane.as_object_mut().unwrap().remove("node");
            }
            if pane.get("filetree").is_some() { continue; }
            // Opted-in nodes, including Pi, OpenCode and `gft agent run agy`,
            // declare their own relaunch. Discovery finds the other agents.
            if pane.get("node").is_none() {
                if let Some(p) = saved_agent(pid, &table) {
                    pane["agent"] = agent(p, &mut claude);
                }
            }
            // OSC 7 is optional; use the pane shell's OS cwd if available.
            if let Some(cwd)=u32::try_from(pid).ok().and_then(crate::process_cwd::for_pid) {
                pane["cwd"]=json!(cwd.to_str().ok_or("Shell working directory is not valid Unicode")?);
            } else if let Some(files)=output(LSOF,&["-a","-p",&pid.to_string(),"-d","cwd","-Fn"]) {
                // Older platforms can still use lsof for simple paths. Never
                // overwrite a valid OSC directory with an escaped non-path.
                if let Some(cwd)=files.lines().find_map(|line|line.strip_prefix('n')).filter(|path|Path::new(path).is_dir()) {
                    pane["cwd"]=json!(cwd);
                }
            }
        }
    }
    Ok(())
}

fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}
/// The file Windows can run for a saved program path. npm installs `pi`,
/// `pi.cmd` and `pi.ps1` side by side; the first is a Unix shell script, which
/// Windows hands to Git Bash in a window of its own.
fn windows_program(program: &str) -> String {
    let path = Path::new(program);
    if !path.is_absolute() || path.extension().is_some() {
        return program.into();
    }
    ["ps1", "exe", "cmd", "bat"].iter().map(|extension| path.with_extension(extension))
        .find(|path| path.is_file())
        .map_or_else(|| program.into(), |path| path.to_string_lossy().into_owned())
}
/// What a restored pane runs before it continues as the user's shell: a
/// resumed agent or a relaunched node, with its own directory and variables.
struct Relaunch {
    needs_shell_path: bool,
    command: Vec<String>,
    cwd: Option<String>,
    /// A value to set, or None to remove a variable the program did not have.
    env: Vec<(String, Option<String>)>,
}
impl Relaunch {
    fn node(node: &Value, state_path: &Path) -> Result<Self> {
        let mut command: Vec<String> = node["command"].as_array().unwrap().iter()
            .map(|arg| arg.as_str().unwrap().to_owned()).collect();
        // `gft agent run agy` finds `agy` on PATH.
        let needs_shell_path = command.get(1..4).is_some_and(|args| args == ["agent", "run", "agy"]);
        // A bare `gft` is this CLI, as built-in nodes declare themselves.
        if command[0] == "gft" {
            command[0] = std::env::current_exe()?.to_string_lossy().into_owned();
        }
        let mut env: Vec<_> = node["env"].as_object().into_iter().flatten()
            .map(|(name, value)| (name.clone(), value.as_str().map(str::to_owned))).collect();
        if let Some(state) = node.get("state") {
            atomic(state_path, &serde_json::to_vec(state)?, 0o600)?;
            env.push(("GRAFFITTY_NODE_STATE".into(), Some(state_path.to_string_lossy().into_owned())));
        }
        Ok(Self { needs_shell_path, command, cwd: node["cwd"].as_str().map(str::to_owned), env })
    }
    /// Resumes a discovered conversation in the provider locations its agent
    /// had, removing any the restoring environment adds.
    fn agent(kind: &str, executable: &str, id: String, agent: &Value) -> Result<Self> {
        let variable = |name: &str| agent["env"][name].as_str().map(str::to_owned);
        let env = graffitty_workspace_core::checkpoint::agent_locations(kind).iter()
            .map(|name| (name.to_string(), variable(name))).collect();
        if kind == "antigravity" {
            let profile = agent["profile"].as_str().unwrap();
            // The launcher starts the shared server that this client needs. It
            // refuses a profile without its hooks; there `agy` runs alone.
            if agent["shared"] == true && crate::agy::installed(Path::new(profile)) {
                return Self::node(&crate::agy::restore(profile, &id, None, variable), Path::new(""));
            }
            return Ok(Self { needs_shell_path: !Path::new(executable).is_absolute(), cwd: None, env,
                command: vec![executable.into(), format!("--gemini_dir={profile}"), "--conversation".into(), id] });
        }
        let resume = if kind == "codex" { "resume" } else { "--resume" };
        Ok(Self { needs_shell_path: !Path::new(executable).is_absolute(), command: vec![executable.into(), resume.into(), id], cwd: None, env })
    }
    /// The variables and directory belong to the relaunched program only;
    /// the shell that follows keeps the pane's own.
    fn sh(&self, program: &str, args: &[String], login: bool) -> String {
        let mut body = String::new();
        if let Some(cwd) = &self.cwd {
            body += &format!("cd -- {} 2>/dev/null\n", quote(cwd));
        }
        for (name, value) in &self.env {
            body += &match value {
                Some(value) => format!("export {name}={}\n", quote(value)),
                None => format!("unset {name}\n"),
            };
        }
        let command: Vec<_> = self.command.iter().map(|arg| quote(arg)).collect();
        body += &format!("exec {}", command.join(" "));
        let mut shell = vec![quote(program)];
        if login { shell.push("-l".into()); }
        shell.extend(args.iter().map(|arg| quote(arg)));
        let shell = shell.join(" ");
        // GUI launches can lack the agent's PATH. Load shell startup files
        // before applying the saved account variables in a separate process.
        if self.needs_shell_path && matches!(Path::new(program).file_name().and_then(|n| n.to_str()),
            Some("zsh" | "bash" | "sh" | "fish" | "ksh" | "dash")) {
            let launch = format!("exec /bin/sh -c {}", quote(&body));
            body = format!("exec {shell} -ic {}", quote(&launch));
        }
        format!("#!/bin/sh\n(\n{body}\n)\nexec {shell}\n")
    }
    /// PowerShell runs this with -NoExit and continues as the pane's shell,
    /// so it restores the directory and variables it changed.
    fn powershell(&self) -> String {
        let quote = |text: &str| format!("'{}'", text.replace('\'', "''"));
        let names: Vec<_> = self.env.iter().map(|(name, _)| quote(name)).collect();
        let mut script = format!("$saved = @{{}}\nforeach ($name in @({})) {{ $saved[$name] = [Environment]::GetEnvironmentVariable($name) }}\n", names.join(", "));
        for (name, value) in &self.env {
            let value = value.as_deref().map_or("$null".into(), quote);
            script += &format!("[Environment]::SetEnvironmentVariable({}, {value})\n", quote(name));
        }
        if let Some(cwd) = &self.cwd {
            script += &format!("Push-Location -LiteralPath {} -ErrorAction SilentlyContinue\n", quote(cwd));
        }
        let mut command: Vec<_> = self.command.iter().map(|arg| quote(arg)).collect();
        command[0] = quote(&windows_program(&self.command[0]));
        script += &format!("try {{ & {} }} catch {{ Write-Host $_ }} finally {{\n", command.join(" "));
        if self.cwd.is_some() {
            script += "    Pop-Location -ErrorAction SilentlyContinue\n";
        }
        script += "    foreach ($name in $saved.Keys) { [Environment]::SetEnvironmentVariable($name, $saved[$name]) }\n}\n";
        script
    }
    /// Writes the script and returns the pane's program and arguments. Windows
    /// cannot run a script file as a pane's program, so PowerShell runs it.
    fn write(
        &self,
        run: &Path,
        pane: &Value,
        shell: &CheckpointShell,
        windows: bool,
    ) -> Result<(String, Vec<String>)> {
        if windows {
            let path = run.join(format!("pane-{pane}.ps1"));
            let quote = |text: &str| format!("'{}'", text.replace('\'', "''"));
            let mut script = self.powershell();
            let mut args = Vec::new();
            let host = if graffitty_server::settings::is_powershell_host(&shell.program) {
                // Keep the saved options on the interactive host. Only its short-lived
                // child needs the execution policy used to run our generated script.
                if shell.login { args.push("-l".into()); }
                args.extend(shell.args.iter().cloned());
                args.extend(["-NoExit", "-Command"].map(str::to_owned));
                args.push(format!("& {} -NoLogo -NoProfile -ExecutionPolicy Bypass -File {}",
                    quote(&shell.program), quote(&path.to_string_lossy())));
                shell.program.clone()
            } else {
                let mut command = vec![quote(&shell.program)];
                if shell.login { command.push("'-l'".into()); }
                command.extend(shell.args.iter().map(|arg| quote(arg)));
                script.push_str(&format!("& {}\n", command.join(" ")));
                args.extend(["-NoLogo", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File"].map(str::to_owned));
                args.push(path.to_string_lossy().into_owned());
                graffitty_server::settings::windows_powershell(None)
            };
            // Windows PowerShell 5.1 needs a BOM to read Unicode paths as UTF-8.
            atomic(&path, format!("\u{feff}{script}").as_bytes(), 0o600)?;
            Ok((host, args))
        } else {
            let path = run.join(format!("pane-{pane}.sh"));
            atomic(&path, self.sh(&shell.program, &shell.args, shell.login).as_bytes(), 0o700)?;
            Ok((path.to_string_lossy().into_owned(), vec![]))
        }
    }
}
fn descriptor_shell(local: &Value) -> Result<Option<CheckpointShell>> {
    local.get("restore_shell").map(|value| {
        let shell: CheckpointShell = serde_json::from_value(value.clone())?;
        shell.validate()?;
        Ok(shell)
    }).transpose()
}

fn restore_shell() -> Result<CheckpointShell> {
    if crate::live_sessions::server_running()? {
        let local = graffitty_graph_protocol::local_descriptor_at(&crate::live_sessions::descriptor()?)?;
        if let Some(shell) = descriptor_shell(&local)? {
            return Ok(shell);
        }
    }
    // Servers predating per-pane shell capture did not publish this field.
    Ok(graffitty_server::settings::load_default().unwrap_or_default().terminal.restore_shell())
}

/// Only checkpoints from this history relaunch node commands or resume
/// agents: a file from elsewhere is data, so those panes come back as shells.
fn prepare(mut v: Value, dir: &Path, trusted: bool, remote: bool) -> Result<PathBuf> {
    let trusted = trusted && (remote || v["remote_capture"] != true);
    let run = dir.join(format!("restore-{}", uuid::Uuid::new_v4()));
    private_dir(&run)?;
    let mut shell = None;
    let mut write_launcher = |relaunch: Relaunch, pane: &mut Value| -> Result<()> {
        let saved: Option<CheckpointShell> = serde_json::from_value(pane["shell"].clone())?;
        let shell = match saved.as_ref().or(shell.as_ref()) {
            Some(shell) => shell,
            None => shell.insert(restore_shell()?),
        };
        let (program, args) = relaunch.write(&run, &pane["id"], shell, cfg!(windows))?;
        pane["shell"] = json!(shell);
        pane["restore_shell"] = json!(program);
        if !args.is_empty() {
            pane["restore_args"] = json!(args);
        }
        Ok(())
    };

    for w in v["windows"].as_array_mut().unwrap() {
        for p in w["panes"].as_array_mut().unwrap() {
            // Ignore executable launch fields in checkpoints; regenerate only supported resumes.
            p.as_object_mut().unwrap().remove("restore_shell");
            p.as_object_mut().unwrap().remove("restore_args");
            if !trusted { p.as_object_mut().unwrap().remove("shell"); }
            if remote {
                let pane = p.as_object_mut().unwrap();
                pane.remove("node");
                pane.remove("agent");
                continue;
            }
            let original = p["cwd"].as_str().unwrap();
            let mut cwd = PathBuf::from(original);
            while !cwd.is_dir() && cwd.pop() {}
            // Keep a saved root; use home only when a missing path fell back to it.
            if !cwd.is_absolute() || (cwd.parent().is_none() && cwd != Path::new(original)) {
                cwd = home();
            }
            if cwd.to_string_lossy() != original {
                eprintln!("pane {}: {} → {}", p["id"], original, cwd.display());
            }
            p["cwd"] = json!(cwd);
            if let Some(tree) = p.get_mut("filetree") {
                let original = tree["root"].as_str().unwrap();
                let mut root = PathBuf::from(original);
                while !root.is_dir() && root.pop() {}
                if !root.is_absolute() { root = home(); }
                if root.to_string_lossy() != original {
                    eprintln!("filetree root: {} → {}", original, root.display());
                }
                tree["root"] = json!(root);
                p.as_object_mut().unwrap().remove("agent");
                continue;
            }
            if let Some(node) = p.get("node").filter(|node| !node.is_null()).cloned() {
                if trusted {
                    let relaunch = Relaunch::node(&node, &run.join(format!("pane-{}-state.json", p["id"])))?;
                    write_launcher(relaunch, p)?;
                } else {
                    let command: Vec<_> = node["command"].as_array().unwrap().iter().filter_map(Value::as_str).map(quote).collect();
                    eprintln!("pane {}: not relaunching {} from a checkpoint outside your checkpoint history", p["id"], command.join(" "));
                    p.as_object_mut().unwrap().remove("node");
                }
                continue;
            }
            let a = &p["agent"].clone();
            let id = graffitty_workspace_core::checkpoint::agent_id(&a["session_id"]);
            if let Some(id) = id.as_ref().filter(|_| !trusted) {
                // A resume runs the saved executable, so it follows the same rule.
                eprintln!("pane {}: not resuming {} conversation {id} from a checkpoint outside your checkpoint history",
                    p["id"], a["kind"].as_str().unwrap_or("agent"));
                p.as_object_mut().unwrap().remove("agent");
            } else if let Some(id) = id {
                let kind = a["kind"].as_str().unwrap();
                let executable = a["executable"]
                    .as_str()
                    .filter(|s| {
                        Path::new(s).is_absolute()
                            && agent_name(s) == Some(kind)
                            && Path::new(s).is_file()
                    })
                    .unwrap_or(if kind == "antigravity" { "agy" } else { kind });
                let relaunch = Relaunch::agent(kind, executable, id, a)?;
                write_launcher(relaunch, p)?;
            } else if !a.is_null() {
                eprintln!(
                    "pane {}: agent session unresolved; restoring a shell",
                    p["id"]
                );
            }
        }
    }
    // Panes of a checkpoint from this history ask for the IDs they had.
    v["keep_ids"] = json!(trusted);
    v["receipt"] = json!(run.join("ready.json"));
    let path = run.join("layout.json");
    atomic(&path, &serde_json::to_vec(&v)?, 0o600)?;
    Ok(path)
}
/// What a rolling save does about the newest entry of its history.
#[derive(Debug, PartialEq)]
enum Rolling {
    /// Nothing changed since the newest entry: no write.
    Unchanged,
    /// The newest entry is closer than the spacing to the one before it, so
    /// it is only the latest state and the new save takes its place.
    Replace,
    Append,
}
fn rolling(new: &Value, newest: Option<&Value>, previous: Option<&Value>, spacing: u64) -> Rolling {
    let state = |v: &Value| {
        let mut v = v.clone();
        // A named save of the same state already covers a rolling one.
        for field in ["saved_at", "tag", "rolling", "name"] {
            v.as_object_mut().unwrap().remove(field);
        }
        v
    };
    let Some(newest) = newest else { return Rolling::Append };
    if state(newest) == state(new) {
        return Rolling::Unchanged;
    }
    // A deliberate pre-restart save must survive the next shutdown hook, and
    // an automatic one that the user named must survive the next save.
    if newest["rolling"] != true || newest["name"].is_string() { return Rolling::Append; }
    let apart = newest["saved_at"].as_u64().zip(previous.and_then(|p| p["saved_at"].as_u64()))
        .map(|(newest, previous)| newest.saturating_sub(previous));
    if apart.is_some_and(|apart| apart < spacing) { Rolling::Replace } else { Rolling::Append }
}
fn overlay_presentations(v: &mut Value, presentations: &Value) {
    let Some(map) = presentations.as_object() else { return; };
    let Some(windows) = v["windows"].as_array_mut() else { return; };
    for window in windows {
        let Some(key) = window.get("workspace").and_then(Value::as_str) else { continue; };
        let Some(overlay) = map.get(key).and_then(Value::as_object) else { continue; };
        for field in graffitty_workspace_core::checkpoint::PRESENTATION_FIELDS {
            if let Some(value) = overlay.get(field) {
                window[field] = value.clone();
            }
        }
        if let Some(nav_map) = overlay.get("navigation").and_then(Value::as_object) {
            if let Some(tabs) = window["tabs"].as_array_mut() {
                for tab in tabs {
                    if let Some(id) = tab.get("id").and_then(Value::as_i64) {
                        if let Some(nav) = nav_map.get(&id.to_string()) {
                            tab["navigation"] = nav.clone();
                        }
                    }
                }
            }
        }
    }
}

/// The IDs of the sessions that `chosen` names, each a saved ID or a name
/// that only one session has.
fn chosen_sessions(v: &Value, chosen: &[String]) -> Result<Vec<String>> {
    let sessions = Preview::from_document(v).sessions;
    chosen.iter().map(|chosen| {
        if sessions.iter().any(|session| session.id == *chosen) {
            return Ok(chosen.clone());
        }
        let named: Vec<_> = sessions.iter().filter(|session| session.name == *chosen).map(|session| session.id.as_str()).collect();
        match named[..] {
            [id] => Ok(id.to_owned()),
            [] => {
                let saved: Vec<_> = sessions.iter().map(|session| format!("{} ({})", session.id, session.name)).collect();
                Err(format!("Unknown session: {chosen}. Sessions: {}", saved.join(", ")).into())
            }
            _ => Err(format!("{} sessions are named {chosen}; use an ID: {}", named.len(), named.join(", ")).into()),
        }
    }).collect()
}

pub fn run(command: CheckpointCommand) -> Result<Value> {
    match command {
        CheckpointCommand::Save(args) => {
            let dir = directory(&args.selection.tag)?;
            // Every session of the server, also from inside a pane: a save
            // scoped to the caller's session could not restore the others.
            let mut v = if let Some(path) = &args.input {
                read(Path::new(path))?
            } else {
                crate::live_sessions::capture_checkpoint()?
            };
            if let Some(path) = &args.presentations {
                let presentations: Value = serde_json::from_str(&fs::read_to_string(path)?)?;
                overlay_presentations(&mut v, &presentations);
            }
            if !args.session.is_empty() {
                let chosen = chosen_sessions(&v, &args.session)?;
                select_sessions(&mut v, &chosen)?;
            }
            if let Some(name) = &args.name {
                if args.rolling.is_some() {
                    return Err("--name cannot be used with --rolling".into());
                }
                match checkpoint_name(name)? {
                    Some(name) => v["name"] = json!(name),
                    None => { v.as_object_mut().unwrap().remove("name"); }
                }
            }
            if args.preview && (args.input.is_none() || args.rolling.is_some()) {
                return Err("--preview requires --input and cannot use --rolling".into());
            }
            validate(&v)?;
            if args.remote {
                if args.input.is_none() || args.processes.is_some() {
                    return Err("--remote requires --input and cannot use --processes".into());
                }
                v["remote_capture"] = json!(true);
            } else {
                let mut default_shell = None;
                for window in v["windows"].as_array_mut().unwrap() {
                    for pane in window["panes"].as_array_mut().unwrap() {
                        if pane.get("shell").is_none() {
                            let shell = match &default_shell {
                                Some(shell) => shell,
                                None => default_shell.insert(restore_shell()?),
                            };
                            pane["shell"] = json!(shell);
                        }
                    }
                }
                // A capture taken elsewhere comes with the process list taken with
                // it; a live one is matched against this computer's processes.
                let listed = |path: &Option<String>| -> Result<HashMap<i64, Process>> {
                    match path {
                        Some(path) => Ok(process_list(&fs::read_to_string(path)?)),
                        None => Ok(processes()),
                    }
                };
                if args.processes.is_some() && args.input.is_none() {
                    return Err("--processes describes the capture given with --input".into());
                }
                enrich(&mut v, listed(&args.processes)?)?;
                validate(&v)?;
                // A process that exited or was replaced while metadata was read cannot be resumed safely.
                let after = listed(&args.processes)?;
                for w in v["windows"].as_array_mut().unwrap() {
                    for p in w["panes"].as_array_mut().unwrap() {
                        if let Some(pid) = p["agent"]["pid"].as_i64() {
                            if saved_agent(p["pid"].as_i64().unwrap_or(-1), &after).is_none_or(|a| {
                                a.pid != pid
                                    || p["agent"]["started"].as_str() != Some(a.started.as_str())
                            }) {
                                return Err(
                                    "foreground agent changed during capture; checkpoint not written"
                                        .into(),
                                );
                            }
                        }
                    }
                }
            }
            if args.preview {
                return Ok(json!(Preview::from_document(&v)));
            }
            v["saved_at"] = json!(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs());
            v["tag"] = json!(args.selection.tag);
            v["rolling"] = json!(args.rolling.is_some());
            let (windows_count, tabs_count, panes_count, agents_count) = summary_counts(&v);
            let _history_lock = lock_history(&dir)?;
            let mut replaced = None;
            if let Some(spacing) = args.rolling {
                // An unreadable entry counts as different and is never the one replaced.
                let entries = history(&dir)?;
                let stored = |index: usize| entries.get(index).and_then(|path| read(path).ok());
                match rolling(&v, stored(0).as_ref(), stored(1).as_ref(), spacing) {
                    Rolling::Unchanged => return Ok(json!({
                        "path": entries[0],
                        "unchanged": true,
                        "windows": windows_count,
                        "tabs": tabs_count,
                        "panes": panes_count, "agents": agents_count,
                    })),
                    Rolling::Replace => replaced = Some(entries[0].clone()),
                    Rolling::Append => {}
                }
            }
            let path = dir.join(format!(
                "checkpoint-{:020}-{}.json",
                SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos(),
                uuid::Uuid::new_v4()
            ));
            write_checkpoint(&path, &v)?;
            if let Some(replaced) = replaced {
                fs::remove_file(replaced)?;
            }
            let retain = std::env::var("GRAFFITTY_CHECKPOINT_HISTORY")
                .ok()
                .and_then(|s| s.parse::<usize>().ok())
                .filter(|n| *n > 0)
                .unwrap_or(20);
            for old in history(&dir)?.into_iter().skip(retain) {
                fs::remove_file(old)?;
            }
            Ok(json!({
                "path": path,
                "windows": windows_count,
                "tabs": tabs_count,
                "panes": panes_count, "agents": agents_count,
            }))
        }
        CheckpointCommand::List(args) => {
            let dir = directory(&args.tag)?;
            let _history_lock = lock_history(&dir)?;
            let mut entries = vec![];
            for (path, v) in restorable_history(&dir)? {
                entries.push(listed(&path, &v));
            }
            Ok(json!(entries))
        }
        CheckpointCommand::Rename(args) => {
            let name = checkpoint_name(&args.name)?;
            let (path, _history_lock) = locked_entry(&directory(&args.selection.tag)?, &args.checkpoint)?;
            let mut v = read(&path)?;
            match name {
                Some(name) => v["name"] = json!(name),
                None => { v.as_object_mut().unwrap().remove("name"); }
            }
            write_checkpoint(&path, &v)?;
            Ok(listed(&path, &v))
        }
        CheckpointCommand::Restore(args) => {
            let dir = directory(&args.selection.tag)?;
            let (v, trusted, path) = if let Ok(index) = args.checkpoint.parse::<usize>() {
                let _history_lock = lock_history(&dir)?;
                let (path, value) = restorable_history(&dir)?.nth(index).ok_or("checkpoint index not found")?;
                (value, true, path)
            } else {
                let path = PathBuf::from(args.checkpoint);
                let trusted = fs::canonicalize(&path).ok().zip(fs::canonicalize(root()).ok())
                    .is_some_and(|(path, root)| path.starts_with(root));
                // An explicit history path can belong to a different tag.
                let _history_lock = if trusted {
                    Some(lock_history(path.parent().ok_or("checkpoint has no parent")?)?)
                } else { None };
                (read(&path)?, trusted, path)
            };
            if args.remote && !args.prepare_only {
                return Err("--remote requires --prepare-only".into());
            }
            if args.preview {
                return Ok(json!(Preview::from_document(&v)));
            }
            let mut v = v;
            if !args.session.is_empty() {
                let chosen = chosen_sessions(&v, &args.session)?;
                // Where each session was in the file; its origin records it.
                v["source_windows"] = json!(select_sessions(&mut v, &chosen)?);
            }
            v["source"] = json!(path.file_name().map(|name| name.to_string_lossy()));
            let prepared = prepare(v, &dir, trusted, args.remote)?;
            if args.prepare_only {
                return Ok(json!({"prepared":prepared}));
            }
            crate::live_sessions::start_server()?;
            let descriptor = crate::live_sessions::descriptor()?;
            let result = graffitty_client_core::checkpoint::import(&descriptor, &prepared)
                .map_err(|error| format!("restore failed: {error:#}"))?;
            // A saved ID that a live pane already has was replaced by a new one.
            let renumbered: serde_json::Map<String, Value> = result["panes"].as_object().into_iter().flatten()
                .filter(|(saved, restored)| restored.as_u64().map(|id| id.to_string()).as_ref() != Some(*saved))
                .filter_map(|(saved, restored)| Some((graffitty_protocol::pane_id::address(saved.parse().ok()?), json!(graffitty_protocol::pane_id::address(restored.as_u64()?))))).collect();
            Ok(json!({"sessions":result["sessions"],"checkpoint":path,"renumbered":renumbered}))
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn agent_names_include_claudes_versioned_native_install() {
        for (path, name) in [
            ("/usr/local/bin/claude", Some("claude")),
            ("/Users/u/.local/share/claude/versions/2.1.326", Some("claude")),
            ("/opt/claude/versions/2", Some("claude")),
            ("/opt/homebrew/bin/codex", Some("codex")),
            ("pi", Some("pi")),
            ("/home/u/.local/bin/agy", Some("antigravity")),
            ("/opt/homebrew/Caskroom/antigravity-cli/1.5.27/antigravity", Some("antigravity")),
            ("/Users/u/.local/share/other/versions/2.1.326", None),
            ("/usr/bin/versions", None),
            ("/bin/zsh", None),
        ] {
            assert_eq!(super::agent_name(path), name, "{path}");
        }
    }


    use super::*;
    #[test]
    fn thread_lookup_needs_exactly_one_owning_server() {
        let unresolved = || json!({"error":{"code":"unresolved_thread","message":"No pane"}});
        let owner = |token: &str| json!({"result":{"token":token}});
        let none = select_agent_context(vec![("ipc://a".into(), unresolved()), ("ipc://b".into(), unresolved())]);
        assert!(none.unwrap_err().to_string().contains("No live Graffitty pane"));
        assert!(select_agent_context(vec![]).is_err());

        let found = select_agent_context(vec![("ipc://a".into(), unresolved()), ("ipc://b".into(), owner("tb"))]).unwrap();
        assert_eq!(found, ("ipc://b".to_owned(), "tb".to_owned()));

        let both = select_agent_context(vec![("ipc://a".into(), owner("ta")), ("ipc://b".into(), owner("tb"))]);
        assert!(both.unwrap_err().to_string().contains("Found 2 live Graffitty panes"));
    }

    #[test]
    fn thread_lookup_fails_closed_when_any_server_cannot_answer() {
        // An unreachable or rejecting server might be the real owner: never fall back to another one.
        let failed = json!({"error":{"code":"connection_failed","message":"Server unreachable"}});
        let error = select_agent_context(vec![("ipc://a".into(), failed), ("ipc://b".into(), json!({"result":{"token":"tb"}}))]);
        assert!(error.unwrap_err().to_string().contains("Server unreachable"));
        let ambiguous = json!({"error":{"code":"ambiguous_thread","message":"Found 2 live Graffitty panes for this Codex thread."}});
        assert!(select_agent_context(vec![("ipc://a".into(), ambiguous), ("ipc://b".into(), json!({"result":{"token":"tb"}}))]).is_err());
        for reply in [json!({"result":{}}), json!({"result":{"token":""}})] {
            assert!(select_agent_context(vec![("ipc://a".into(), reply)]).is_err());
        }
    }

    #[test]
    fn proc_start_matches_platform_specific_claude_records() {
        use ProcStartForm::*;
        let p = |started: &str, start_ticks| Process { pid: 7, parent: 1, group: 7, foreground: 7, tty: String::new(), state: "S".into(),
            started: started.into(), start_ticks, executable: "/opt/bin/claude".into() };
        let text = "Wed Dec 9 06:09:37 2026";
        // macOS: `ps -o lstart=` text, with its padding; never digits.
        assert!(proc_start_matches_in(LstartText, "Wed Dec  9 06:09:37 2026", &p(text, None)));
        assert!(!proc_start_matches_in(LstartText, "Wed Dec 9 06:09:38 2026", &p(text, None)));
        assert!(!proc_start_matches_in(LstartText, "100", &p("100", None)));
        assert!(!proc_start_matches_in(LstartText, "", &p("", None)));
        // Linux: /proc starttime ticks, compared exactly rather than in seconds.
        assert!(proc_start_matches_in(ProcTicks, "43639", &p(text, Some(43639))));
        assert!(!proc_start_matches_in(ProcTicks, "43640", &p(text, Some(43639))));
        // Ticks never match a process without them; Linux never records text.
        assert!(!proc_start_matches_in(ProcTicks, "43639", &p("43639", None)));
        assert!(!proc_start_matches_in(ProcTicks, text, &p(text, Some(43639))));
        assert!(!proc_start_matches_in(ProcTicks, text, &p(text, None)));
        assert!(!proc_start_matches_in(ProcTicks, "+43639", &p(text, Some(43639))));
        assert!(!proc_start_matches_in(ProcTicks, "", &p("", Some(43639))));
        assert!(!proc_start_matches_in(ProcTicks, "99999999999999999999999", &p(text, Some(43639))));
        // Windows: the FILETIME creation time `GetProcessTimes` reports, to the
        // 100 ns tick; a recycled PID has a different creation time.
        let filetime = "134421276226453209";
        assert!(proc_start_matches_in(Filetime, filetime, &p(filetime, None)));
        assert!(proc_start_matches_in(Filetime, " 134421276226453209 ", &p(filetime, None)));
        assert!(!proc_start_matches_in(Filetime, "134421276226453210", &p(filetime, None)));
        assert!(!proc_start_matches_in(Filetime, "13442127622", &p(filetime, None)));
        assert!(!proc_start_matches_in(Filetime, "+134421276226453209", &p(filetime, None)));
        assert!(!proc_start_matches_in(Filetime, "", &p("", None)));
        assert!(!proc_start_matches_in(Filetime, text, &p(text, None)));
        assert!(!proc_start_matches_in(Filetime, "43639", &p(text, Some(43639))));
        assert!(!proc_start_matches_in(Filetime, "99999999999999999999999", &p("99999999999999999999999", None)));
    }
    /// This host's real process start, as Claude Code would record it, names
    /// the process; one tick later does not.
    #[cfg(windows)]
    #[test]
    fn proc_start_matches_this_windows_process_creation_filetime() {
        let p = crate::platform::process(std::process::id() as i64).unwrap();
        let time: u64 = p.started.parse().unwrap();
        assert!(proc_start_matches(&time.to_string(), &p));
        assert!(!proc_start_matches(&(time + 1).to_string(), &p));
        assert!(!proc_start_matches(&(time - 1).to_string(), &p));
    }
    #[test]
    fn background_session_names_the_conversation_it_was_forked_from() {
        let session = "/opt/claude/versions/2 --session-id new-id --fork-session --resume /Users/Shared/my projects/gft/old-id.jsonl --reply-on-resume";
        let host = "/opt/claude/claude --bg-pty-host /tmp/pty.sock 67 16 -- /opt/claude/versions/2 --session-id new-id --fork-session --resume /tmp/other-id.jsonl";
        let commands = |list: &[&str]| list.iter().map(|c| c.to_string()).collect::<Vec<_>>();
        assert_eq!(background_session(&commands(&["/bin/sh -c hook", session, host, "claude daemon run"])), Some(Some("old-id".into())));
        assert_eq!(background_session(&commands(&["/opt/claude/versions/2 --session-id fresh", "claude --bg-pty-host /tmp/pty.sock 67 16 -- x"])), Some(None), "A new background session has no parent");
        assert_eq!(background_session(&commands(&["claude --resume old-id --fork-session", "/bin/zsh -li"])), None, "A fork typed in a pane runs in that pane");
    }
    fn fixture() -> Value {
        json!({"version":1,"windows":[{"active":3,"position":[10,20],"size":[900,700],"tabs":[{"id":3,"focused":"t3","tree":{"pane":"t3"}}],"panes":[{"id":3,"pid":-1,"cwd":"/tmp"}],"chromiums":[]}]})
    }
    #[test]
    fn a_preview_reads_through_the_save_pipeline_and_writes_nothing() {
        use crate::options::{CheckpointSave, CheckpointTag};
        let dir = std::env::temp_dir().join(format!("gft-preview-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let pid = std::process::id();
        let mut v = fixture();
        v["windows"][0]["panes"][0]["pid"] = json!(pid);
        v["windows"][0]["panes"][0]["shell"] = json!({"program":"/bin/sh","args":[],"login":false});
        let input = dir.join("capture.json");
        fs::write(&input, serde_json::to_vec(&v).unwrap()).unwrap();
        let processes = dir.join("processes.txt");
        fs::write(&processes, format!("{pid} 1 {pid} {pid} ttys001 Ss Wed Dec 9 06:09:37 2026 /bin/zsh\n")).unwrap();
        let tag = format!("preview-test-{}", uuid::Uuid::new_v4());
        let save = |rolling| CheckpointSave {
            remote: false,
            selection: CheckpointTag { tag: tag.clone() },
            input: Some(input.to_string_lossy().into_owned()),
            presentations: None,
            processes: Some(processes.to_string_lossy().into_owned()),
            rolling,
            name: Some(" Before the upgrade ".into()),
            session: vec![],
            preview: true,
        };
        let preview = run(CheckpointCommand::Save(save(None))).unwrap();
        assert_eq!(preview["name"], "Before the upgrade");
        assert_eq!((preview["sessions"][0]["id"].clone(), preview["sessions"][0]["tabs"][0]["panes"][0]["key"].clone()), (json!("#0"), json!("t3")));
        assert!(!directory(&tag).unwrap().exists(), "a preview writes no history");
        assert!(run(CheckpointCommand::Save(save(Some(60)))).is_err(), "a preview is never a rolling save");
        let _ = fs::remove_dir_all(dir);
    }
    #[cfg(windows)]
    #[test]
    fn windows_foreground_uses_unique_agent_descendant() {
        let row = |pid, parent, executable: &str| Process { pid, parent, started: "100".into(), start_ticks: None, executable: executable.into(), group: 0, foreground: 0, tty: String::new(), state: String::new() };
        let mut table = HashMap::from([(10, row(10, 1, "pwsh.exe")), (11, row(11, 10, "claude.exe")), (12, row(12, 2, "codex.exe"))]);
        assert_eq!(foreground(10, &table).unwrap().pid, 11);
        table.insert(13, row(13, 10, "codex.exe"));
        assert!(foreground(10, &table).is_none());
    }
    #[cfg(windows)]
    #[test]
    fn windows_foreground_resolves_provider_shim_but_not_sibling_workers() {
        let row = |pid, parent, executable: &str| Process { pid, parent, started: "100".into(), start_ticks: None, executable: executable.into(), group: 0, foreground: 0, tty: String::new(), state: String::new() };
        let mut table = HashMap::from([
            (10, row(10, 1, "pwsh.exe")),
            (11, row(11, 10, r"C:\shims\claude.exe")),
            (12, row(12, 11, r"C:\packages\claude.exe")),
        ]);
        assert_eq!(foreground(10, &table).unwrap().pid, 12);
        table.insert(13, row(13, 11, r"C:\other\claude.exe"));
        assert!(foreground(10, &table).is_none());
    }
    #[test]
    fn rolling_saves_skip_unchanged_state_and_space_out_history() {
        let at = |seconds: u64, cwd: &str| {
            let mut v = fixture();
            v["saved_at"] = json!(seconds);
            v["tag"] = json!("auto");
            v["rolling"] = json!(true);
            v["windows"][0]["panes"][0]["cwd"] = json!(cwd);
            v
        };
        let new = at(4000, "/new");
        let mut explicit = at(70, "/b");
        explicit["rolling"] = json!(false);
        assert_eq!(rolling(&new, Some(&explicit), Some(&at(10, "/a")), 1800), Rolling::Append);
        assert_eq!(rolling(&new, None, None, 1800), Rolling::Append);
        assert_eq!(rolling(&new, Some(&at(10, "/new")), None, 1800), Rolling::Unchanged);
        let mut named = at(10, "/new");
        named["name"] = json!("Release");
        assert_eq!(rolling(&new, Some(&named), None, 1800), Rolling::Unchanged);
        let mut kept = at(70, "/b");
        kept["name"] = json!("Release");
        assert_eq!(rolling(&new, Some(&kept), Some(&at(10, "/a")), 1800), Rolling::Append, "a named entry is kept");
        // The only entry anchors the history; the next save starts the rolling head.
        assert_eq!(rolling(&new, Some(&at(10, "/a")), None, 1800), Rolling::Append);
        assert_eq!(rolling(&new, Some(&at(70, "/b")), Some(&at(10, "/a")), 1800), Rolling::Replace);
        assert_eq!(rolling(&new, Some(&at(1810, "/b")), Some(&at(10, "/a")), 1800), Rolling::Append);
    }
    #[test]
    fn sessions_are_chosen_by_id_or_a_name_only_one_has() {
        let session = |id: &str, name: &str| json!({"workspace":id,"session_name":name,"tabs":[],"panes":[]});
        let v = json!({"windows":[session("$1", "work"), session("$2", "$1"), session("$3", "notes"), session("$4", "notes")]});
        let chosen = |names: &[&str]| chosen_sessions(&v, &names.iter().map(|name| name.to_string()).collect::<Vec<_>>());
        assert_eq!(chosen(&["work", "$3"]).unwrap(), ["$1", "$3"]);
        assert_eq!(chosen(&["$1"]).unwrap(), ["$1"], "an ID wins over a name");
        assert!(chosen(&["notes"]).unwrap_err().to_string().contains("$3, $4"));
        assert!(chosen(&["gone"]).unwrap_err().to_string().starts_with("Unknown session: gone"));
    }
    #[test]
    fn rejects_incomplete_or_ambiguous_layouts() {
        assert!(validate(&fixture()).is_ok());
        let mut v = fixture();
        v["windows"][0]["panes"][0]["id"] = json!(4);
        assert!(validate(&v).is_err());
        let mut v = fixture();
        let w = v["windows"][0].clone();
        v["windows"].as_array_mut().unwrap().push(w);
        assert!(validate(&v).is_err());
        let mut v = fixture();
        v["windows"][0]["active"] = json!(99);
        assert!(validate(&v).is_err());
        let mut v = fixture();
        v["windows"] = json!([]);
        assert!(validate(&v).is_err());
    }
    #[test]
    fn hook_owner_walks_shells_and_node_launcher_without_guessing() {
        let base = Process {
            pid: 10,
            parent: 1,
            group: 10,
            foreground: 10,
            tty: "ttys001".into(),
            state: "S".into(),
            started: "now".into(),
            start_ticks: None,
            executable: "/bin/node".into(),
        };
        let mut table = HashMap::from([
            (10, base.clone()),
            (
                11,
                Process {
                    pid: 11,
                    parent: 10,
                    executable: "/vendor/bin/codex".into(),
                    ..base.clone()
                },
            ),
            (
                12,
                Process {
                    pid: 12,
                    parent: 11,
                    executable: "/bin/sh".into(),
                    tty: "??".into(),
                    ..base.clone()
                },
            ),
            (
                13,
                Process {
                    pid: 13,
                    parent: 12,
                    executable: "/bin/gft".into(),
                    ..base.clone()
                },
            ),
            (
                99,
                Process {
                    pid: 99,
                    executable: "/bin/claude".into(),
                    ..base.clone()
                },
            ),
        ]);
        assert_eq!(hook_owner(13, "codex", &table).unwrap().pid, 11);
        assert!(hook_owner(13, "claude", &table).is_none());
        // The same agent program further up, on another terminal, started this
        // terminal (it launched the app, or runs its tests). It is not this pane's agent.
        table.get_mut(&10).unwrap().parent = 99;
        table.get_mut(&99).unwrap().tty = "ttys009".into();
        assert!(hook_owner(13, "claude", &table).is_none());
        table.get_mut(&99).unwrap().tty = "ttys001".into();
        assert_eq!(hook_owner(13, "claude", &table).unwrap().pid, 99);
        table.get_mut(&10).unwrap().parent = 1;
        table.get_mut(&11).unwrap().state = "Z".into();
        assert!(hook_owner(13, "codex", &table).is_none());
        table.get_mut(&12).unwrap().parent = 13;
        assert!(hook_owner(13, "codex", &table).is_none());
    }
    #[cfg(unix)]
    #[test]
    fn a_checkpoint_saves_the_agent_that_started_the_others() {
        let row = |pid, parent, executable: &str| (pid, Process { pid, parent, group: 2, foreground: 2, tty: "ttys001".into(),
            state: "S".into(), started: "now".into(), start_ticks: None, executable: executable.into() });
        let saved = |rows: &[(i64, i64, &str)]| {
            let table: HashMap<_, _> = [(1, 0, "/bin/zsh")].iter().chain(rows).map(|(pid, parent, name)| row(*pid, *parent, name)).collect();
            (saved_agent(1, &table).map(|p| p.pid), foreground(1, &table).map(|p| p.pid))
        };
        // Live discovery never reports Antigravity; its launcher does.
        assert_eq!(saved(&[(2, 1, "/opt/antigravity")]), (Some(2), None));
        assert_eq!(saved(&[(2, 1, "agy"), (3, 2, "sh"), (4, 3, "codex"), (5, 3, "claude")]), (Some(2), None));
        assert_eq!(saved(&[(2, 1, "codex"), (3, 2, "agy")]), (Some(2), Some(2)));
        assert_eq!(saved(&[(2, 1, "agy"), (3, 1, "agy")]), (None, None));
        assert_eq!(saved(&[(2, 1, "pi")]), (None, Some(2)));
    }
    #[cfg(unix)]
    #[test]
    fn foreground_requires_unique_descendant_on_same_tty() {
        let shell = Process {
            pid: 1,
            parent: 0,
            group: 1,
            foreground: 2,
            tty: "ttys001".into(),
            state: "S".into(),
            started: "now".into(),
            start_ticks: None,
            executable: "/bin/zsh".into(),
        };
        let child = Process {
            pid: 2,
            parent: 1,
            group: 2,
            executable: "/bin/codex".into(),
            ..shell.clone()
        };
        let mut table = HashMap::from([(1, shell), (2, child.clone())]);
        assert_eq!(foreground(1, &table).unwrap().pid, 2);
        table.get_mut(&2).unwrap().tty = "ttys002".into();
        assert!(foreground(1, &table).is_none());
        table.insert(2, child.clone());
        table.insert(3, Process { pid: 3, ..child });
        assert!(foreground(1, &table).is_none());
        table.remove(&3);
        table.get_mut(&2).unwrap().parent = 99;
        assert!(foreground(1, &table).is_none());
    }
    #[test]
    fn tag_encoding_is_case_sensitive_and_cannot_escape() {
        assert_ne!(directory("Main").unwrap(), directory("main").unwrap());
        assert!(
            !directory("../../x")
                .unwrap()
                .file_name()
                .unwrap()
                .to_string_lossy()
                .contains('/')
        );
        assert!(directory("").is_err());
        assert!(directory("bad\n").is_err());
    }
    fn relaunch() -> Relaunch {
        Relaunch {
            needs_shell_path: false,
            command: vec!["C:/Tools/judge.exe".into(), "two words".into(), "it's".into()],
            cwd: Some("C:/Work Dir".into()),
            env: vec![("MODE".into(), Some("strict".into())), ("XDG_DATA_HOME".into(), None),
                      ("GRAFFITTY_NODE_STATE".into(), Some("C:/state.json".into()))],
        }
    }
    #[test]
    fn relaunch_scripts_keep_the_following_shell_clean() {
        assert_eq!(relaunch().sh("/bin/zsh", &[], true), "#!/bin/sh\n(\ncd -- 'C:/Work Dir' 2>/dev/null\nexport MODE='strict'\nunset XDG_DATA_HOME\n\
            export GRAFFITTY_NODE_STATE='C:/state.json'\nexec 'C:/Tools/judge.exe' 'two words' 'it'\\''s'\n)\nexec '/bin/zsh' -l\n");
        assert_eq!(relaunch().powershell(), "$saved = @{}\nforeach ($name in @('MODE', 'XDG_DATA_HOME', 'GRAFFITTY_NODE_STATE')) { $saved[$name] = [Environment]::GetEnvironmentVariable($name) }\n\
            [Environment]::SetEnvironmentVariable('MODE', 'strict')\n[Environment]::SetEnvironmentVariable('XDG_DATA_HOME', $null)\n\
            [Environment]::SetEnvironmentVariable('GRAFFITTY_NODE_STATE', 'C:/state.json')\n\
            Push-Location -LiteralPath 'C:/Work Dir' -ErrorAction SilentlyContinue\n\
            try { & 'C:/Tools/judge.exe' 'two words' 'it''s' } catch { Write-Host $_ } finally {\n    Pop-Location -ErrorAction SilentlyContinue\n    foreach ($name in $saved.Keys) { [Environment]::SetEnvironmentVariable($name, $saved[$name]) }\n}\n");
        let run = std::env::temp_dir().join(format!("graffitty-relaunch-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&run).unwrap();
        let pwsh = run.join("pwsh.exe").to_string_lossy().into_owned();
        let saved = CheckpointShell { program: pwsh.clone(), args: vec!["-NoProfile".into(), "-STA".into()], login: false };
        let (program, args) = relaunch().write(&run, &json!(3), &saved, true).unwrap();
        assert_eq!(program, pwsh);
        assert_eq!(args[..4], ["-NoProfile", "-STA", "-NoExit", "-Command"]);
        assert!(args[4].contains("-NoProfile -ExecutionPolicy Bypass -File "));
        let ps1 = run.join("pane-3.ps1");
        assert_eq!(fs::read_to_string(&ps1).unwrap(), format!("\u{feff}{}", relaunch().powershell()));
        let posix = CheckpointShell { program: "/bin/zsh".into(), args: vec![], login: true };
        relaunch().write(&run, &json!(3), &posix, true).unwrap();
        assert!(fs::read_to_string(&ps1).unwrap().ends_with("& '/bin/zsh' '-l'\n"));
        let (script, args) = relaunch().write(&run, &json!(3), &posix, false).unwrap();
        assert!(args.is_empty() && script.ends_with("pane-3.sh"));
        fs::remove_dir_all(run).unwrap();
    }
    #[test]
    fn windows_restores_run_the_launcher_beside_a_unix_script() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name).to_string_lossy().into_owned();
        let create = |name: &str| fs::write(path(name), "").unwrap();
        create("pi");
        assert_eq!(windows_program(&path("pi")), path("pi"), "nothing else to run");
        create("pi.cmd");
        assert_eq!(windows_program(&path("pi")), path("pi.cmd"));
        create("pi.ps1");
        assert_eq!(windows_program(&path("pi")), path("pi.ps1"));
        // A chosen file, or a name the shell looks up itself, stays as saved.
        assert_eq!(windows_program(&path("pi.cmd")), path("pi.cmd"));
        assert_eq!(windows_program("pi"), "pi");
        let relaunch = Relaunch { needs_shell_path: false, command: vec![path("pi"), "--session".into(), "a b".into()], cwd: None, env: vec![] };
        assert!(relaunch.powershell().contains(&format!("& '{}' '--session' 'a b' }}", path("pi.ps1"))));
        assert!(relaunch.sh("/bin/sh", &[], false).contains(&format!("exec '{}' '--session'", path("pi"))));
    }
    #[test]
    fn agents_resume_in_exactly_their_own_provider_locations() {
        let agent = json!({"kind":"codex","env":{"CODEX_HOME":"/accounts/work"}});
        let relaunch = Relaunch::agent("codex", "/bin/codex", "id".into(), &agent).unwrap();
        assert_eq!(relaunch.command, ["/bin/codex", "resume", "id"]);
        // A location the agent did not have is removed, not inherited from the restoring shell.
        assert_eq!(relaunch.env, [("CODEX_HOME".into(), Some("/accounts/work".into())), ("CODEX_SQLITE_HOME".into(), None)]);
        let relaunch = Relaunch::agent("claude", "claude", "id".into(), &json!({"kind":"claude","env":{}})).unwrap();
        assert_eq!((relaunch.command, relaunch.env), (vec!["claude".into(), "--resume".into(), "id".into()],
            vec![("CLAUDE_CONFIG_DIR".into(), None)]));
    }
    #[test]
    fn antigravity_resumes_on_its_own_profile_and_server() {
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path().to_str().unwrap();
        let resume = |shared: bool, executable: &str| Relaunch::agent("antigravity", executable, "id".into(),
            &json!({"kind":"antigravity","env":{"AGY_CLI_FORCE_FILE_TOKEN_STORAGE":"true"},"profile":profile,"shared":shared})).unwrap();
        // Without it, a profile that keeps its sign-in in a file looks signed out.
        let env = [("AGY_CLI_FORCE_FILE_TOKEN_STORAGE".to_owned(), Some("true".to_owned()))];
        let alone = |program: &str| vec![program.to_owned(), format!("--gemini_dir={profile}"), "--conversation".into(), "id".into()];
        let absolute = dir.path().join("agy").to_string_lossy().into_owned();
        let relaunch = resume(false, &absolute);
        assert_eq!((relaunch.command, relaunch.needs_shell_path), (alone(&absolute), false));
        // Without its hooks the launcher would refuse, so the client runs alone.
        let relaunch = resume(true, "agy");
        assert_eq!((relaunch.command, relaunch.needs_shell_path), (alone("agy"), true));
        fs::create_dir(dir.path().join("config")).unwrap();
        fs::write(dir.path().join("config/hooks.json"),
            r#"{"graffitty":{"PreInvocation":[{"type":"command","command":"gft internal agy-hook"}],"Stop":[{"type":"command","command":"gft internal agy-hook"}]}}"#).unwrap();
        let relaunch = resume(true, "agy");
        assert_eq!(relaunch.command[0], std::env::current_exe().unwrap().to_string_lossy());
        assert_eq!(relaunch.command[1..], ["agent", "run", "agy", "--home", profile, "--", "--conversation", "id"]);
        assert!(relaunch.needs_shell_path, "the launcher finds agy on PATH");
        assert_eq!(relaunch.env, env);
        let relaunch = resume(false, "agy");
        assert_eq!((relaunch.command, &relaunch.env[..]), (alone("agy"), &env[..]));
    }
    #[test]
    fn antigravity_resumes_only_from_local_history() {
        let dir = tempfile::tempdir().unwrap();
        let id = "22222222-2222-4222-8222-222222222222";
        let profile = dir.path().to_str().unwrap();
        let agent = json!({"kind":"antigravity","session_id":id,"executable":"/missing/agy","env":{},"profile":profile,"shared":false});
        for (field, value) in [("agent", agent), ("node", crate::agy::restore(profile, id, None, |_| None))] {
            for (trusted, remote_capture, remote) in [(true, false, false), (false, false, false), (true, true, false), (true, true, true)] {
                let mut document = fixture();
                document["windows"][0]["panes"][0][field] = value.clone();
                document["windows"][0]["panes"][0]["shell"] = json!({"program":"/bin/sh","args":[],"login":false});
                if remote_capture { document["remote_capture"] = json!(true); }
                validate(&document).unwrap();
                let saved = read(&prepare(document, dir.path(), trusted, remote).unwrap()).unwrap();
                let pane = &saved["windows"][0]["panes"][0];
                let launches = trusted && !remote_capture;
                assert_eq!(pane.get("restore_shell").is_some(), launches, "{field} {trusted} {remote_capture} {remote}");
                assert_eq!(pane.get(field).is_some(), launches, "{field} {trusted} {remote_capture} {remote}");
            }
        }
    }
    #[test]
    fn only_local_history_preserves_the_checkpoint_shell() {
        let dir = tempfile::tempdir().unwrap();
        let shell = json!({"program":"/bin/sh","args":["-i"],"login":false});
        // (from this history, captured on a remote server, prepared for that server, keeps shell)
        for (trusted, remote_capture, remote, kept) in [
            (true, false, false, true),
            (false, false, false, false),
            // A remote capture restored here launches local programs: never trusted.
            (true, true, false, false),
            (true, true, true, true),
            (false, true, true, false),
        ] {
            let mut document = fixture();
            document["windows"][0]["panes"][0]["shell"] = shell.clone();
            if remote_capture { document["remote_capture"] = json!(true); }
            let saved = read(&prepare(document, dir.path(), trusted, remote).unwrap()).unwrap();
            let case = format!("trusted={trusted} remote_capture={remote_capture} remote={remote}");
            assert_eq!(saved["windows"][0]["panes"][0].get("shell"), kept.then_some(&shell), "{case}");
            assert_eq!(saved["keep_ids"], json!(trusted && (remote || !remote_capture)), "{case}");
        }
    }

    #[test]
    fn prepare_keeps_a_saved_root_but_sends_missing_paths_home() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().ancestors().last().unwrap().to_path_buf();
        let missing = root.join(format!("graffitty-missing-{}", uuid::Uuid::new_v4()));
        for (original, expected) in [(root.clone(), root), (missing, home())] {
            let mut document = fixture();
            document["windows"][0]["panes"][0]["cwd"] = json!(original);
            let saved = read(&prepare(document, dir.path(), true, false).unwrap()).unwrap();
            assert_eq!(saved["windows"][0]["panes"][0]["cwd"], json!(expected), "{}", original.display());
        }
    }

    #[test]
    fn descriptor_shell_distinguishes_missing_from_invalid() {
        assert_eq!(descriptor_shell(&json!({})).unwrap(), None);
        for invalid in [Value::Null, json!({"program":"","args":[],"login":false})] {
            assert!(descriptor_shell(&json!({"restore_shell":invalid})).is_err());
        }
        let shell = json!({"program":"/bin/sh","args":["-i"],"login":false});
        assert_eq!(json!(descriptor_shell(&json!({"restore_shell":shell})).unwrap()), shell);
    }

    #[test]
    fn prepare_never_replays_unresolved_or_arbitrary_commands() {
        let dir = std::env::temp_dir().join(format!("graffitty-test-{}", uuid::Uuid::new_v4()));
        let mut v = fixture();
        v["windows"][0]["panes"][0]["restore_shell"] = json!("/tmp/untrusted");
        v["windows"][0]["panes"][0]["agent"] = json!({"kind":"codex","session_id":null,"env":{}});
        let path = prepare(v, &dir, true, false).unwrap();
        let saved = read(&path).unwrap();
        assert!(
            saved["windows"][0]["panes"][0]
                .get("restore_shell")
                .is_none()
        );
        #[cfg(unix)]
        assert_eq!(
            fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        fs::remove_dir_all(dir).unwrap();
        assert_eq!(quote("a'b; $(id)"), "'a'\\''b; $(id)'");
    }
    #[test]
    fn overlay_presentations_updates_matching_window_and_keeps_all_sessions() {
        let mut v = json!({
            "version": 1,
            "windows": [
                {
                    "workspace": "$1",
                    "position": [0, 0],
                    "size": [1280, 800],
                    "mode": 0,
                    "plugin": "",
                    "tabs": [{"id": 10}, {"id": 11}],
                    "panes": [{"id": 1}, {"id": 2}],
                    "chromiums": [{"id": 3}]
                },
                {
                    "workspace": "$2",
                    "position": [0, 0],
                    "size": [1000, 700],
                    "mode": 0,
                    "plugin": "",
                    "tabs": [{"id": 20}],
                    "panes": [{"id": 4}],
                    "chromiums": []
                }
            ]
        });
        overlay_presentations(&mut v, &json!({
            "$1": {
                "position": [120, 80],
                "size": [1440, 900],
                "scale_factor": 2,
                "mode": 2,
                "plugin": "bistro",
                "navigation": {"10": {"overview": true, "zoom": 0.8}}
            }
        }));
        assert_eq!(v["windows"][0]["position"], json!([120, 80]));
        assert_eq!(v["windows"][0]["size"], json!([1440, 900]));
        assert_eq!(v["windows"][0]["scale_factor"], 2);
        assert_eq!(v["windows"][0]["mode"], json!(2));
        assert_eq!(v["windows"][0]["plugin"], json!("bistro"));
        assert_eq!(v["windows"][0]["tabs"][0]["navigation"], json!({"overview": true, "zoom": 0.8}));
        assert!(v["windows"][0]["tabs"][1].get("navigation").is_none());
        assert_eq!(v["windows"][1]["workspace"], json!("$2"));
        assert_eq!(v["windows"][1]["plugin"], json!(""));
        assert_eq!(summary_counts(&v), (2, 3, 4, 0));
        v["windows"][0]["panes"][0]["agent"] = json!({"kind":"claude","session_id":"22222222-2222-4222-8222-222222222222"});
        v["windows"][1]["panes"][0]["agent"] = json!({"session_id":null});
        assert_eq!(summary_counts(&v), (2, 3, 4, 1));
    }
}
