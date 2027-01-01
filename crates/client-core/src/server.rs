//! Common private-server discovery and attachment. Only isolated, explicitly
//! owned test servers are stopped when their connection is dropped.
use crate::{
    client::{Client, Event},
    transport::ClientTransport,
};
use anyhow::{Context, Result, bail, ensure};
use graffitty_transport::ipc::{self as ipc, Packet};
use serde_json::{Value, json};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

#[derive(Clone, Debug)]
pub struct Paths {
    pub directory: PathBuf,
    pub descriptor: PathBuf,
}
impl Paths {
    /// Both shipping frontends discover the same owner. Tests can use
    /// in_directory or pass an explicit descriptor to every connection API.
    pub fn discover() -> Result<Self> {
        Self::in_directory(graffitty_protocol::server_state_directory().context("Missing user state directory")?)
    }
    pub fn in_directory(directory: PathBuf) -> Result<Self> {
        private_directory(&directory)?;
        Ok(Self {
            descriptor: directory.join("server.json"),
            directory,
        })
    }
}

/// Diagnose a failed local launch once. A remote peer's storage is unknowable here.
pub fn exhausted_local_directory(descriptor: &Path) -> Option<PathBuf> {
    let runtime = if cfg!(unix) { PathBuf::from("/tmp") } else { std::env::temp_dir() };
    [descriptor.parent()?, runtime.as_path()].into_iter().find_map(|directory| {
        let existing = directory.ancestors().find(|path| path.is_dir())?;
        volume_exhausted(existing).then(|| existing.to_owned())
    })
}

#[cfg(unix)]
fn volume_exhausted(path: &Path) -> bool {
    use std::{ffi::CString, mem::MaybeUninit, os::unix::ffi::OsStrExt};
    let Ok(path) = CString::new(path.as_os_str().as_bytes()) else { return false };
    let mut stats = MaybeUninit::uninit();
    // statvfs initializes stats on success. Both pointers are valid for the call.
    if unsafe { libc::statvfs(path.as_ptr(), stats.as_mut_ptr()) } != 0 { return false; }
    let stats = unsafe { stats.assume_init() };
    (stats.f_blocks > 0 && stats.f_bavail == 0) || (stats.f_files > 0 && stats.f_favail == 0)
}

#[cfg(windows)]
fn volume_exhausted(path: &Path) -> bool {
    fs2::available_space(path).is_ok_and(|bytes| bytes == 0)
}

pub fn private_directory(path: &Path) -> Result<()> {
    fs::create_dir_all(path)?;
    ensure!(
        fs::symlink_metadata(path)?.is_dir(),
        "State directory is not a directory"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

#[derive(Clone)]
pub struct AttachOptions {
    pub workspace: String,
    /// Existing protocol feature/spawn options. Identity fields below always
    /// come from the private descriptor and cannot be overridden by this map.
    pub capabilities: serde_json::Map<String, Value>,
}
impl Default for AttachOptions {
    fn default() -> Self {
        Self {
            workspace: "main".into(),
            capabilities: json!({
                "features":["bell"], "chromium_image_format":"png"
            })
            .as_object()
            .unwrap()
            .clone(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Launch {
    pub binary: PathBuf,
    /// Explicit default shell for a newly started server. `None` leaves the choice
    /// to the server's `[terminal] shell`, `SHELL` and platform default.
    pub shell: Option<String>,
    /// Optional explicit launch directory, principally for isolated fixtures.
    pub working_directory: Option<PathBuf>,
}

pub struct Connection {
    pub client: Client,
    pub descriptor: PathBuf,
    pub server_pid: Option<u32>,
    /// True only when this connection actually started the owner process.
    pub newly_started: bool,
    owned: Option<ServerOwner>,
}

/// Lifetime handle for an isolated local server and its private descriptor
/// directory. Dropping it stops the server before removing the directory.
pub struct ServerOwner {
    descriptor: PathBuf,
    _owned: OwnedServer,
    _directory: Option<tempfile::TempDir>,
}

impl ServerOwner {
    pub fn descriptor(&self) -> &Path {
        &self.descriptor
    }
}

impl Connection {
    /// Adopt a transport after the network login has verified the server.
    pub fn from_remote(transport: ClientTransport, url: &str, state: &Path) -> Result<Self> {
        use sha2::{Digest, Sha256};
        ensure!(transport.is_remote(), "Expected an authenticated network transport");
        let identity: String = Sha256::digest(url.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect();
        // Signing in read the ready message: the window learns who the server
        // is and what it offers here, and picks its session afterwards.
        let mut ready = transport.remote_ready().clone();
        ready["workspace"] = json!("");
        ready["created"] = json!(false);
        let mut client = Client::new(transport);
        client.queue(vec![Event::Ready(ready)]);
        Ok(Self {
            client,
            // A remote window needs a distinct state directory and has no local IPC descriptor.
            descriptor: state.join("remote-servers").join(identity).join("server.json"),
            server_pid: None,
            newly_started: false,
            owned: None,
        })
    }

    pub fn attach(path: &Path, options: &AttachOptions) -> Result<Self> {
        let (descriptor, peer) = Self::endpoint(path)?;
        Self::authenticate(path, options, descriptor, peer)
    }

    fn endpoint(path: &Path) -> Result<(Value, ipc::Peer)> {
        let descriptor = read_descriptor(path)?;
        let local = &descriptor["local"];
        let peer = ipc::Peer::new(ipc::connect(
            local["url"].as_str().context("Missing IPC URL")?,
        )?);
        Ok((descriptor, peer))
    }

    fn authenticate(path: &Path, options: &AttachOptions, descriptor: Value, mut peer: ipc::Peer) -> Result<Self> {
        let local = &descriptor["local"];
        let mut auth = Value::Object(options.capabilities.clone());
        auth["type"] = json!("auth_local");
        auth["version"] = json!(graffitty_protocol::VERSION);
        auth["token"] = local["token"].clone();
        ensure!(auth["token"].as_str().is_some(), "Missing local capability");
        auth["workspace"] = json!(options.workspace);
        peer.send(Packet::Text(serde_json::to_vec(&auth)?))?;
        let mut client = Client::new(ClientTransport::Local(peer));
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut queued = Vec::new();
        loop {
            let events = client.poll()?;
            let mut ready = false;
            for event in events {
                match &event {
                    Event::Ready(value) => {
                        ensure!(
                            value["version"] == graffitty_protocol::VERSION,
                            "Unsupported session protocol"
                        );
                        ready = true;
                    }
                    Event::Message(value) if value["type"] == "error" => {
                        bail!(
                            "{}",
                            value["message"]
                                .as_str()
                                .unwrap_or("Session authentication failed")
                        );
                    }
                    _ => {}
                }
                queued.push(event);
                ensure!(
                    queued.len() <= 256,
                    "Too many messages before session authentication"
                );
            }
            if ready {
                break;
            }
            ensure!(
                Instant::now() < deadline,
                "Session authentication timed out"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        client.queue(queued);
        Ok(Self {
            client,
            descriptor: path.to_owned(),
            server_pid: descriptor_pid(&descriptor),
            newly_started: false,
            owned: None,
        })
    }

    /// The server's descriptor lock arbitrates simultaneous frontend starts.
    /// Successfully attached persistent servers outlive every frontend window.
    pub fn connect_or_start(path: &Path, launch: &Launch, options: &AttachOptions) -> Result<Self> {
        let mut deadline = Instant::now() + Duration::from_secs(2);
        let lock = path.with_extension("lock");
        loop {
            // Once connected, never replay an authentication request. It can
            // create a session even if its reply is delayed or lost.
            let error = match Self::endpoint(path) {
                Ok((descriptor, peer)) => {
                    let pid = descriptor_pid(&descriptor);
                    match Self::authenticate(path, options, descriptor, peer) {
                        // A server that is restarting still accepts connections
                        // but answers none. The app reopened by an update meets
                        // it. Ask the server that takes its place.
                        Err(error) if disconnected(&error) && succeeded(path, pid) => {
                            deadline = Instant::now() + Duration::from_secs(2);
                            continue;
                        }
                        result => return result,
                    }
                }
                Err(error) => error,
            };
            if options.capabilities.get("require_workspace") == Some(&json!(true)) {
                return Err(error);
            }
            if !ipc::server_holds_lock(&lock)? {
                break;
            }
            // A concurrent starter may still be publishing its endpoint.
            if Instant::now() >= deadline {
                return Err(error.context("Existing session server holds the lock but is unreachable"));
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        private_directory(path.parent().context("Missing descriptor directory")?)?;
        let mut child = spawn(path, launch, true)?
            .map(|spawned| OwnedServer::persistent_launch(spawned.child));
        let mut connection = Self::attach(path, options)?;
        if let Some(mut owner) = child.take() {
            connection.newly_started = true;
            let mut process = owner.child.take().unwrap();
            // Keep only a reaper; it never stops an independently owned server.
            std::thread::spawn(move || {
                let _ = process.wait();
            });
        }
        Ok(connection)
    }

    pub fn isolated(launch: &Launch, options: &AttachOptions) -> Result<Self> {
        Self::isolated_with(launch, |path| Self::attach(path, options))
    }

    /// Start a private server and let the caller restore a workspace before
    /// the first display attaches. A failed restore drops the private owner.
    pub fn isolated_with(launch: &Launch, attach: impl FnOnce(&Path) -> Result<Self>) -> Result<Self> {
        let base = if cfg!(unix) {
            PathBuf::from("/tmp")
        } else {
            std::env::temp_dir()
        };
        let directory = tempfile::Builder::new()
            .prefix("gr-client-")
            .tempdir_in(base)?;
        let path = directory.path().join("server.json");
        let spawned = spawn(&path, launch, false)?.context("Missing isolated server")?;
        let owned = OwnedServer::isolated(spawned);
        let mut connection = attach(&path)?;
        connection.newly_started = true;
        connection.owned = Some(ServerOwner {
            descriptor: path,
            _owned: owned,
            _directory: Some(directory),
        });
        Ok(connection)
    }

    /// An attached or persistent owner is never stopped. This is idempotent
    /// and allows a frontend to release its isolated fixture before all UI
    /// callbacks holding the connection have themselves been dropped.
    pub fn stop_owned(&mut self) {
        self.owned.take();
    }

    /// True when dropping this connection stops its (isolated) server.
    pub fn owns_server(&self) -> bool {
        self.owned.is_some()
    }

    /// Removes and returns the isolated server lifetime handle, if owned, so a
    /// frontend can park it while swapping a window to a remote server.
    pub fn take_owner(&mut self) -> Option<ServerOwner> {
        self.owned.take()
    }

    /// Adopts an isolated server lifetime handle when this connection targets
    /// the same descriptor and does not already own one. Returns `Some(owner)`
    /// unchanged otherwise.
    pub fn adopt_owner(&mut self, owner: ServerOwner) -> Option<ServerOwner> {
        if self.owned.is_none() && self.descriptor == owner.descriptor {
            self.owned = Some(owner);
            None
        } else {
            Some(owner)
        }
    }

    /// Hand an isolated owner's lifetime, with its private descriptor
    /// directory, to another client of the same server. A frontend whose
    /// first window retires keeps the sessions of its remaining windows.
    pub fn hand_off_owner(&mut self, to: &mut Connection) {
        if let Some(owner) = self.owned.take() {
            self.owned = to.adopt_owner(owner);
        }
    }
}

fn read_descriptor(path: &Path) -> Result<Value> {
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(graffitty_protocol::MAX_SERVER_DESCRIPTOR_BYTES + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= graffitty_protocol::MAX_SERVER_DESCRIPTOR_BYTES,
        "Session descriptor is too large"
    );
    serde_json::from_slice(&bytes).context("Invalid session descriptor")
}
/// The server closed the connection instead of answering.
fn disconnected(error: &anyhow::Error) -> bool {
    use std::io::ErrorKind::{BrokenPipe, ConnectionAborted, ConnectionReset, NotConnected, UnexpectedEof};
    error.downcast_ref::<std::io::Error>().is_some_and(|error| {
        matches!(error.kind(), BrokenPipe | ConnectionAborted | ConnectionReset | NotConnected | UnexpectedEof)
    })
}

/// Waits for another server to publish itself in place of `pid`.
fn succeeded(path: &Path, pid: Option<u32>) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if read_descriptor(path).is_ok_and(|descriptor| descriptor_pid(&descriptor) != pid) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

fn descriptor_pid(value: &Value) -> Option<u32> {
    u32::try_from(value["pid"].as_u64()?).ok()
}

const ISOLATED_STOP_RPC_TIMEOUT: Duration = Duration::from_secs(10);
const ISOLATED_STOP_EXIT_WAIT: Duration = Duration::from_secs(10);
const LEGACY_EXIT_WAIT: Duration = Duration::from_secs(3);
const MAX_STOP_REPLY_BYTES: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
struct LocalEndpoint {
    url: String,
    token: String,
}

struct SpawnedServer {
    child: Child,
    local: Option<LocalEndpoint>,
}

fn local_endpoint(descriptor: &Value) -> Option<LocalEndpoint> {
    let local = &descriptor["local"];
    let url = local["url"].as_str()?;
    let token = local["token"].as_str()?;
    if !url.starts_with("ipc://") || token.is_empty() {
        return None;
    }
    Some(LocalEndpoint {
        url: url.to_owned(),
        token: token.to_owned(),
    })
}

fn spawn(path: &Path, launch: &Launch, persistent: bool) -> Result<Option<SpawnedServer>> {
    let directory = path.parent().context("Missing descriptor directory")?;
    ensure!(
        launch.binary.is_file(),
        "Session server binary is missing: {}",
        launch.binary.display()
    );
    let log_path = directory.join("server.log");
    let mut options = fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let log = options.open(&log_path)?;
    // The log is appended to across runs; a failure must quote this run only.
    let logged_before = log.metadata()?.len();
    // The server may start in another working directory; a relative binary
    // path would then name a different file.
    let binary = std::path::absolute(&launch.binary)?;
    let mut command = Command::new(&binary);
    command
        .arg("server")
        .arg("--connection")
        .arg(path)
        .arg("--auth-file")
        .arg(directory.join("auth.json"))
        .args(launch.shell.iter().flat_map(|shell| ["--shell", shell.as_str()]))
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log);
    if let Some(cwd) = &launch.working_directory {
        command.current_dir(cwd);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        if persistent {
            command.process_group(0);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let mut child = command.spawn().context("Start private session server")?;
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Ok(descriptor) = read_descriptor(path) {
            if descriptor_pid(&descriptor) == Some(child.id()) {
                let local = (!persistent).then(|| local_endpoint(&descriptor)).flatten();
                return Ok(Some(SpawnedServer { child, local }));
            }
        }
        if let Some(status) = child.try_wait()? {
            if persistent {
                // The lock winner may still be publishing its descriptor. The
                // subsequent authenticated attach proves ownership, not PID reuse.
                let race_deadline = Instant::now() + Duration::from_secs(2);
                while Instant::now() < race_deadline {
                    // A stale descriptor from the previous owner may still be
                    // present while the lock winner starts. Wait for a usable
                    // endpoint, not merely a parseable old JSON file.
                    if read_descriptor(path).ok().is_some_and(|value| {
                        let local = &value["local"];
                        local["url"]
                            .as_str()
                            .is_some_and(|url| ipc::connect(url).is_ok())
                    }) {
                        return Ok(None);
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
            if let Some(fault) = graffitty_protocol::storage::StorageFault::from_exit(status.code()) {
                return Err(fault.io_error()).context("Cannot start session server");
            }
            bail!("Session server exited {status}: {}", written_since(&log_path, logged_before));
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            bail!("Session server start timed out");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// What a server wrote to its log after `offset`: its last few lines, which
/// hold the reason it stopped. Earlier runs' lines are someone else's story.
fn written_since(log: &Path, offset: u64) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let mut text = String::new();
    if let Ok(mut file) = fs::File::open(log) {
        // A server that archived yesterday's log started a new, shorter file.
        let offset = if file.metadata().is_ok_and(|m| m.len() < offset) { 0 } else { offset };
        let mut bytes = Vec::new();
        if file.seek(SeekFrom::Start(offset)).is_ok() && file.read_to_end(&mut bytes).is_ok() {
            text = String::from_utf8_lossy(&bytes).into_owned();
        }
    }
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
    lines[lines.len().saturating_sub(3)..].join("; ")
}

fn reply_confirms_stop(reply: &Value, request_id: &str) -> bool {
    if reply.get("id").and_then(Value::as_str) != Some(request_id) {
        return false;
    }
    reply["result"]["stopping"] == json!(true)
        || reply["error"]["code"] == json!("server_closing")
}

fn read_reply_line(reader: &mut impl Read, deadline: Instant) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 256];
    loop {
        if Instant::now() >= deadline {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        match reader.read(&mut chunk) {
            Ok(0) => return Err(std::io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => {
                if let Some(pos) = chunk[..n].iter().position(|b| *b == b'\n') {
                    if bytes.len() + pos > MAX_STOP_REPLY_BYTES {
                        return Err(std::io::ErrorKind::InvalidData.into());
                    }
                    bytes.extend_from_slice(&chunk[..pos]);
                    return Ok(bytes);
                }
                if bytes.len() + n > MAX_STOP_REPLY_BYTES {
                    return Err(std::io::ErrorKind::InvalidData.into());
                }
                bytes.extend_from_slice(&chunk[..n]);
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        }
    }
}

/// Request graceful shutdown only for an isolated child process using the
/// immutable local endpoint snapshot captured at spawn time, verified on the
/// same connection via kernel peer PID while the child handle is still live.
fn send_peer_bound_stop(
    endpoint: &LocalEndpoint,
    expected_pid: u32,
    timeout: Duration,
    mut child_still_live: impl FnMut() -> bool,
) -> bool {
    if expected_pid == 0 || !endpoint.url.starts_with("ipc://") || endpoint.token.is_empty() {
        return false;
    }
    if !child_still_live() {
        return false;
    }
    let timeout = timeout.max(Duration::from_millis(1));
    let deadline = Instant::now() + timeout;
    let request_id = format!("isolated-stop-{expected_pid}");
    let request = json!({
        "id": request_id,
        "version": 1,
        "token": endpoint.token,
        "method": "server.stop",
        "params": { "kill_sessions": true },
    });
    let Ok(mut payload) = serde_json::to_vec(&request) else {
        return false;
    };
    payload.push(b'\n');

    #[cfg(any(unix, windows))]
    let reply_bytes = {
        use std::io::Write;
        let Ok(mut stream) = ipc::BlockingStream::connect(&endpoint.url) else {
            return false;
        };
        if stream.server_process_id().ok() != Some(expected_pid) {
            return false;
        }
        if !child_still_live() {
            return false;
        }
        if stream.set_write_timeout(Some(timeout)).is_err()
            || stream.set_read_timeout(Some(timeout)).is_err()
        {
            return false;
        }
        if stream.write_all(&payload).is_err() {
            return false;
        }
        let Ok(bytes) = read_reply_line(&mut stream, deadline) else {
            return false;
        };
        bytes
    };

    #[cfg(not(any(unix, windows)))]
    let reply_bytes: Vec<u8> = {
        let _ = (&payload, deadline);
        return false;
    };

    serde_json::from_slice::<Value>(&reply_bytes)
        .ok()
        .is_some_and(|reply| reply_confirms_stop(&reply, &request_id))
}

fn request_graceful_stop(child: &mut Child, endpoint: &LocalEndpoint, timeout: Duration) -> bool {
    if !matches!(child.try_wait(), Ok(None)) {
        return false;
    }
    let expected_pid = child.id();
    send_peer_bound_stop(endpoint, expected_pid, timeout, || {
        matches!(child.try_wait(), Ok(None))
    })
}

#[cfg(unix)]
fn send_sigterm(child: &Child) {
    if let Ok(pid) = libc::pid_t::try_from(child.id()) {
        if pid > 0 {
            unsafe {
                libc::kill(pid, libc::SIGTERM);
            }
        }
    }
}

fn wait_for_exit(child: &mut Child, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return true,
            Ok(None) => {
                if Instant::now() >= deadline {
                    return false;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(_) => return false,
        }
    }
}

struct OwnedServer {
    child: Option<Child>,
    /// Original local endpoint snapshot for a freshly spawned isolated server only.
    /// Always `None` for persistent launches so they never receive `server.stop`.
    isolated_stop: Option<LocalEndpoint>,
}

impl OwnedServer {
    fn persistent_launch(child: Child) -> Self {
        Self {
            child: Some(child),
            isolated_stop: None,
        }
    }

    fn isolated(spawned: SpawnedServer) -> Self {
        Self {
            child: Some(spawned.child),
            isolated_stop: spawned.local,
        }
    }

    #[cfg(test)]
    fn empty() -> Self {
        Self {
            child: None,
            isolated_stop: None,
        }
    }
}

impl Drop for OwnedServer {
    fn drop(&mut self) {
        let Some(child) = self.child.as_mut() else {
            return;
        };
        if !matches!(child.try_wait(), Ok(None)) {
            return;
        }
        if let Some(endpoint) = self.isolated_stop.as_ref() {
            if request_graceful_stop(child, endpoint, ISOLATED_STOP_RPC_TIMEOUT) {
                if wait_for_exit(child, ISOLATED_STOP_EXIT_WAIT) {
                    return;
                }
            } else {
                #[cfg(unix)]
                if matches!(child.try_wait(), Ok(None)) {
                    send_sigterm(child);
                    if wait_for_exit(child, ISOLATED_STOP_EXIT_WAIT) {
                        return;
                    }
                }
            }
            if matches!(child.try_wait(), Ok(None)) {
                let _ = child.kill();
                let _ = child.wait();
            }
            return;
        }
        #[cfg(unix)]
        if matches!(child.try_wait(), Ok(None)) {
            send_sigterm(child);
        }
        wait_for_exit(child, LEGACY_EXIT_WAIT);
        if matches!(child.try_wait(), Ok(None)) {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[cfg(test)]
mod report_tests {
    #[test]
    fn a_failed_start_quotes_only_what_that_run_wrote() {
        let directory = tempfile::tempdir().unwrap();
        let log = directory.path().join("server.log");
        let earlier = "gft server: Server already running for this connection file\n";
        std::fs::write(&log, format!("{earlier}one\ntwo\n\nthree\ngft server: 127.0.0.1:7183 is in use by nginx (pid 7)\n")).unwrap();
        assert_eq!(
            super::written_since(&log, earlier.len() as u64),
            "two; three; gft server: 127.0.0.1:7183 is in use by nginx (pid 7)"
        );
        let end = std::fs::metadata(&log).unwrap().len();
        assert_eq!(super::written_since(&log, end), "");
    }

    #[test]
    fn a_failed_start_after_a_new_day_quotes_the_new_log() {
        let directory = tempfile::tempdir().unwrap();
        let log = directory.path().join("server.log");
        // The launcher measured yesterday's longer file; the server moved it away.
        std::fs::write(&log, "gft server: No space left on device (os error 28)\n").unwrap();
        assert_eq!(super::written_since(&log, 10_000), "gft server: No space left on device (os error 28)");
    }
}


#[cfg(test)]
mod descriptor_tests {
    #[test]
    fn both_sides_of_the_descriptor_size_limit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.json");
        let mut bytes = br#"{"local":{}}"#.to_vec();
        bytes.resize(graffitty_protocol::MAX_SERVER_DESCRIPTOR_BYTES as usize, b' ');
        std::fs::write(&path, &bytes).unwrap();
        assert!(super::read_descriptor(&path).is_ok());
        bytes.push(b' ');
        std::fs::write(&path, bytes).unwrap();
        assert_eq!(super::read_descriptor(&path).unwrap_err().to_string(), "Session descriptor is too large");
    }
}

#[cfg(test)]
mod owner_lock_tests {
    use super::ipc::server_holds_lock;
    use fs2::FileExt;

    #[test]
    fn ownership_probe_distinguishes_the_server_from_shared_observers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.lock");
        assert!(!server_holds_lock(&path).unwrap());
        let owner = std::fs::OpenOptions::new().create_new(true).read(true).write(true).open(&path).unwrap();
        FileExt::lock_shared(&owner).unwrap();
        assert!(!server_holds_lock(&path).unwrap());
        FileExt::unlock(&owner).unwrap();
        FileExt::lock_exclusive(&owner).unwrap();
        assert!(server_holds_lock(&path).unwrap());
        FileExt::unlock(&owner).unwrap();
        assert!(!server_holds_lock(&path).unwrap());
    }

    fn fixture() -> (tempfile::TempDir, super::Launch) {
        let dir = tempfile::tempdir().unwrap();
        let launch = super::Launch {
            binary: dir.path().join("must-not-launch"),
            shell: None,
            working_directory: None,
        };
        (dir, launch)
    }

    #[test]
    fn a_locked_missing_endpoint_never_launches_a_competing_server() {
        let (dir, launch) = fixture();
        let lock = std::fs::File::create(dir.path().join("server.lock")).unwrap();
        FileExt::lock_exclusive(&lock).unwrap();
        let path = dir.path().join("server.json");
        let connect = || super::Connection::connect_or_start(&path, &launch, &Default::default()).err().unwrap();
        assert!(connect().to_string().contains("holds the lock"));
        drop(lock);
        assert!(connect().to_string().contains("binary is missing"));
    }

    #[cfg(unix)]
    #[test]
    fn a_restarting_server_hands_the_launch_to_its_successor() {
        use super::ipc::{Packet, Peer};
        let (dir, launch) = fixture();
        std::fs::set_permissions(dir.path(), std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
        let path = dir.path().join("server.json");
        let publish = |pid: u32, socket: &std::path::Path| {
            let local = serde_json::json!({"url": format!("ipc://{}", socket.display()), "token":"fixture"});
            std::fs::write(&path, serde_json::json!({"pid":pid,"local":local}).to_string()).unwrap();
        };
        let accept = |listener: &_| loop {
            match super::ipc::accept(listener) {
                Ok(stream) => break Peer::new(stream),
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                Err(error) => panic!("{error}"),
            }
        };
        let (old, new) = (dir.path().join("old"), dir.path().join("new"));
        let (leaving, next) = (super::ipc::bind(&old).unwrap(), super::ipc::bind(&new).unwrap());
        publish(1, &old);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                drop(accept(&leaving));
                drop(leaving);
                std::thread::sleep(std::time::Duration::from_millis(50));
                publish(2, &new);
                let mut peer = accept(&next);
                let ready = serde_json::json!({"type":"ready","version":graffitty_protocol::VERSION,"workspace":"$1"});
                peer.send(Packet::Text(ready.to_string().into_bytes())).unwrap();
                std::thread::sleep(std::time::Duration::from_millis(200));
            });
            let connection = super::Connection::connect_or_start(&path, &launch, &Default::default()).unwrap();
            assert_eq!(connection.server_pid, Some(2));
            assert!(!connection.newly_started);
        });
    }

    #[cfg(unix)]
    #[test]
    fn a_silent_connected_server_times_out_without_relaunching() {
        let (dir, launch) = fixture();
        super::private_directory(dir.path()).unwrap();
        let socket = dir.path().join("ipc");
        let _listener = super::ipc::bind(&socket).unwrap();
        let path = dir.path().join("server.json");
        let local = serde_json::json!({"url": format!("ipc://{}", socket.display()), "token":"fixture"});
        std::fs::write(&path, serde_json::json!({"local":local}).to_string()).unwrap();
        let error = super::Connection::connect_or_start(&path, &launch, &Default::default()).err().unwrap();
        assert_eq!(error.to_string(), "Session authentication timed out");
        assert!(!dir.path().join("server.log").exists());
    }

    #[cfg(unix)]
    #[test]
    fn parked_server_owner_only_reattaches_to_matching_descriptor() {
        let local_path = std::path::PathBuf::from("/tmp/isolated/server.json");
        let remote_path = std::path::PathBuf::from("/tmp/remote-servers/abc/server.json");
        let owner = super::ServerOwner {
            descriptor: local_path.clone(),
            _owned: super::OwnedServer::empty(),
            _directory: None,
        };
        assert_eq!(owner.descriptor(), local_path.as_path());
        // Mismatched descriptor keeps ownership parked instead of dropping it.
        let dir = tempfile::tempdir().unwrap();
        super::private_directory(dir.path()).unwrap();
        let remote_sock = dir.path().join("r");
        let _remote_listener = super::ipc::bind(&remote_sock).unwrap();
        let mut remote = super::Connection {
            client: crate::client::Client::new(crate::transport::ClientTransport::Local(
                super::ipc::Peer::new(
                    super::ipc::connect(&format!("ipc://{}", remote_sock.display())).unwrap(),
                ),
            )),
            descriptor: remote_path,
            server_pid: None,
            newly_started: false,
            owned: None,
        };
        let parked = remote.adopt_owner(owner).expect("remote connection must not consume local owner");
        assert!(!remote.owns_server());

        let local_sock = dir.path().join("l");
        let _local_listener = super::ipc::bind(&local_sock).unwrap();
        let mut local = super::Connection {
            client: crate::client::Client::new(crate::transport::ClientTransport::Local(
                super::ipc::Peer::new(
                    super::ipc::connect(&format!("ipc://{}", local_sock.display())).unwrap(),
                ),
            )),
            descriptor: local_path,
            server_pid: None,
            newly_started: false,
            owned: None,
        };
        assert!(local.adopt_owner(parked).is_none());
        assert!(local.owns_server());
        assert!(local.take_owner().is_some());
        assert!(!local.owns_server());
    }
}

#[cfg(test)]
mod isolated_teardown_tests {
    use super::{LocalEndpoint, local_endpoint, reply_confirms_stop};
    use serde_json::json;

    #[test]
    fn local_endpoint_requires_ipc_url_and_token() {
        let valid = json!({"local": {"url": "ipc:///tmp/gft.sock", "token": "tok123"}});
        assert_eq!(
            local_endpoint(&valid),
            Some(LocalEndpoint {
                url: "ipc:///tmp/gft.sock".into(),
                token: "tok123".into(),
            })
        );
        assert_eq!(
            local_endpoint(&json!({"local": {"url": "tcp://127.0.0.1:7183", "token": "tok123"}})),
            None
        );
        assert_eq!(
            local_endpoint(&json!({"local": {"url": "ipc:///tmp/gft.sock", "token": ""}})),
            None
        );
        assert_eq!(local_endpoint(&json!({"local": {}})), None);
    }

    #[test]
    fn reply_confirms_stop_checks_id_and_stopping_status() {
        assert!(reply_confirms_stop(
            &json!({"id": "stop-1", "version": 1, "result": {"stopping": true}}),
            "stop-1"
        ));
        assert!(reply_confirms_stop(
            &json!({"id": "stop-1", "version": 1, "error": {"code": "server_closing"}}),
            "stop-1"
        ));
        assert!(!reply_confirms_stop(
            &json!({"id": "other", "version": 1, "result": {"stopping": true}}),
            "stop-1"
        ));
        assert!(!reply_confirms_stop(
            &json!({"id": "stop-1", "version": 1, "error": {"code": "forbidden"}}),
            "stop-1"
        ));
        assert!(!reply_confirms_stop(
            &json!({"id": "stop-1", "version": 1, "result": {"stopping": false}}),
            "stop-1"
        ));
    }

    #[cfg(any(target_os = "macos", target_os = "linux", target_os = "android"))]
    #[test]
    fn peer_bound_stop_authenticates_only_matching_live_peer() {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::os::unix::net::UnixListener;
        use std::time::Duration;

        let dir = tempfile::Builder::new()
            .prefix("gr-stop-")
            .tempdir_in("/tmp")
            .unwrap();
        let sock = dir.path().join("s.sock");
        let listener = UnixListener::bind(&sock).unwrap();
        let endpoint = LocalEndpoint {
            url: format!("ipc://{}", sock.display()),
            token: "isolated-secret".into(),
        };
        let own_pid = std::process::id();

        // 1. Matching peer PID + live child sends authenticated server.stop on same connection.
        let server = std::thread::spawn({
            let listener = listener.try_clone().unwrap();
            move || {
                let (mut stream, _) = listener.accept().unwrap();
                stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                let mut line = String::new();
                BufReader::new(&stream).read_line(&mut line).unwrap();
                let req: serde_json::Value = serde_json::from_str(&line).unwrap();
                assert_eq!(req["version"], 1);
                assert_eq!(req["method"], "server.stop");
                assert_eq!(req["token"], "isolated-secret");
                assert_eq!(req["params"], json!({"kill_sessions": true}));
                let reply = json!({
                    "id": req["id"],
                    "version": 1,
                    "result": {"stopping": true}
                });
                writeln!(stream, "{reply}").unwrap();
            }
        });
        assert!(super::send_peer_bound_stop(
            &endpoint,
            own_pid,
            Duration::from_secs(2),
            || true
        ));
        server.join().unwrap();

        // Accept only after the client has closed. macOS can reject a
        // timeout change on a disconnected socket, so check EOF directly.
        listener.set_nonblocking(true).unwrap();
        let assert_no_request = || {
            let (mut stream, _) = listener.accept().unwrap();
            assert_eq!(stream.read(&mut [0; 1]).unwrap(), 0);
        };
        let wrong_pid = own_pid.checked_add(1).unwrap_or(1);
        assert!(!super::send_peer_bound_stop(
            &endpoint, wrong_pid, Duration::from_secs(2), || true
        ));
        assert_no_request();

        // The child exits between the initial check and the write.
        let mut checks = 0;
        assert!(!super::send_peer_bound_stop(
            &endpoint, own_pid, Duration::from_secs(2), || {
                checks += 1;
                checks == 1
            }
        ));
        assert_no_request();

        // 4. Already-exited child does not connect at all.
        assert!(!super::send_peer_bound_stop(
            &endpoint,
            own_pid,
            Duration::from_secs(2),
            || false
        ));
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }
}
