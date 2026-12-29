//! One primary instance per desktop app role on a session server: a second launch hands its
//! window or checkpoint restore to the running app and exits.
use super::*;
use graffitty_graph_protocol::application::{self, Instance, Launch, Primary};
use graffitty_session_transport::local_json::{Listener, Stream};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::sync::Mutex;
use std::time::Duration;

/// A second launch waits this long for a starting app to publish its socket.
const WAIT: Duration = Duration::from_secs(30);
/// One request line (AgentSocket's MAX_REQUEST).
const MAX_REQUEST: u64 = 4 * 1024 * 1024;

/// The primary role, held until the app exits.
static PRIMARY: Mutex<Option<Primary>> = Mutex::new(None);
/// The session server this primary app was launched for (`--session-connection=`),
/// or None for the default server. Its windows open there unless a launch names one.
static PRIMARY_SERVER: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Folder services can open windows even when the app skipped handover.
pub(crate) fn set_primary_server(descriptor: PathBuf) {
    *PRIMARY_SERVER.lock().unwrap() = Some(descriptor);
}

/// The temporary runtime directory holding `session.json` and the API socket.
static RUNTIME_DIR: Mutex<Option<PathBuf>> = Mutex::new(None);

/// What `_hand_over_launch` decided.
pub(crate) enum Handover {
    /// This process is the app (or runs without the gate).
    Run,
    /// The running app opened this launch; exit with this code.
    Exit(i32),
    /// The running app did not answer; run separately and say why.
    Alone(String),
}

/// Development runs never open their windows in the installed app.
fn role() -> &'static str {
    if launch::packaged() { application::RELEASE } else { application::DEVELOPMENT }
}

/// The request a second launch forwards. A restore carries the launch's
/// arguments too, so it imports into the server the launch named.
fn handover_request(args: &[String], cwd: &Path) -> (&'static str, Value) {
    let mut method = "application.open_window";
    let mut params = json!({"fresh_session": true, "args": args, "cwd": cwd});
    for arg in args {
        if arg.starts_with("--remote-connections=") || arg.starts_with("--remote-connection=") {
            method = "application.open_remote";
            params = json!({"args": args});
        } else if let Some(path) = arg.strip_prefix("--restore-checkpoint=") {
            method = "application.restore_checkpoint";
            params = json!({"path": path, "args": args});
        }
    }
    (method, params)
}

/// The server a new window attaches to: the one its launch names, else the
/// one this primary app was launched for. None: the default server.
fn window_server(args: &[String], primary: Option<PathBuf>) -> Option<PathBuf> {
    launch::session_connection(args).or(primary)
}

/// Keep the server and display options on a forwarded restore. The checkpoint
/// supplies the workspace and shell, and its saved world wins when present.
fn restore_args(params: &Value) -> Vec<String> {
    params["args"].as_array().into_iter().flatten()
        .filter_map(Value::as_str)
        .filter(|arg| arg.starts_with("--session-connection=")
            || arg.starts_with("--plugin=") || arg.starts_with("--render-scale=")
            || arg.starts_with("--motion-render-scale=")
            || matches!(*arg, "--no-plugin" | "--no-fx" | "--no-tabfx" | "--no-focus-skip"))
        .map(str::to_owned)
        .collect()
}

/// Whether a window may open another workspace window, and if its own
/// connection allows it: an SSH window cannot (`NewWindow` needs a direct
/// connection to the same server).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Opener {
    Ready,
    Ssh,
    NotReady,
}

/// The first ready window that is not SSH. Only when every ready window is
/// SSH does the request report that SSH cannot; with none ready, busy.
fn choose_opener<T>(candidates: impl IntoIterator<Item = (T, Opener)>) -> std::result::Result<T, (&'static str, &'static str)> {
    let mut ssh = false;
    for (window, opener) in candidates {
        match opener {
            Opener::Ready => return Ok(window),
            Opener::Ssh => ssh = true,
            Opener::NotReady => {}
        }
    }
    Err(if ssh {
        ("unsupported", "Open another SSH window from Servers…")
    } else {
        ("busy", "No window is ready to open a workspace")
    })
}

/// TerminalApplication._hand_over_launch.
pub(crate) fn hand_over(args: &[String]) -> Handover {
    let (method, params) = handover_request(args, &launch::launch_directory());
    let directory = match application::directory(launch::session_connection(args).as_deref()) {
        Ok(directory) => directory,
        Err(error) => return Handover::Alone(error.to_string()),
    };
    match Instance::new(directory, role()).launch(method, &params, WAIT) {
        Ok(Launch::Primary(primary)) => {
            *PRIMARY.lock().unwrap() = Some(primary);
            Handover::Run
        }
        Ok(Launch::Forwarded(_)) => {
            println!("Graffitty is already running; opened there.");
            Handover::Exit(0)
        }
        Ok(Launch::Rejected(message)) => {
            eprintln!("Graffitty is already running and refused this launch: {message}");
            Handover::Exit(1)
        }
        Ok(Launch::Unanswered(message)) => {
            println!("The running Graffitty did not answer ({message}); starting another app");
            Handover::Alone(message)
        }
        Err(error) => Handover::Alone(error.to_string()),
    }
}

/// Gives up the app role so a relaunch takes it before this process exits,
/// and removes `session.json` and the temporary runtime directory.
pub(crate) fn release() {
    if let Some(primary) = PRIMARY.lock().unwrap().take()
        && let Some(token) = app_token()
    {
        primary.withdraw(&token);
    }
    cleanup_runtime_dir();
}

fn cleanup_runtime_dir() {
    if let Some(directory) = RUNTIME_DIR.lock().unwrap().take() {
        let _ = std::fs::remove_file(directory.join("session.json"));
        if let Ok(entries) = std::fs::read_dir(&directory) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if (name.starts_with("codex-") && name.ends_with(".json"))
                    || name.ends_with(".sock")
                {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
        let _ = std::fs::remove_dir(&directory);
    }
}

static TOKEN: Mutex<Option<String>> = Mutex::new(None);
fn app_token() -> Option<String> {
    TOKEN.lock().unwrap().clone()
}

type Request = (Value, async_channel::Sender<Value>);

/// Starts the private API socket and publishes it for later launches.
pub(crate) fn start(settings: graffitty_client_config::config::Resolved, cx: &mut App) -> Result<()> {
    if PRIMARY.lock().unwrap().is_none() {
        return Ok(());
    }
    let temporary = if cfg!(windows) { std::env::temp_dir() } else { PathBuf::from("/tmp") };
    let directory = temporary.join(format!("graffitty-{}-{}", std::process::id(), &uuid::Uuid::new_v4().simple().to_string()[..16]));
    // Never reuse a preexisting directory, including a symlink.
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(&directory)?;
    *RUNTIME_DIR.lock().unwrap() = Some(directory.clone());
    let started = (|| -> Result<()> {
        #[cfg(windows)]
        graffitty_session_transport::local_json::restrict_directory(&directory)?;
        let listener = Listener::bind(&directory)?;
        let endpoint = listener.endpoint(&directory)?;
        let token = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
        *TOKEN.lock().unwrap() = Some(token.clone());
        let (sender, receiver) = async_channel::bounded::<Request>(32);
        let (connections, accepted) = async_channel::bounded::<Stream>(32);
        for _ in 0..4 {
            let accepted = accepted.clone();
            let sender = sender.clone();
            std::thread::Builder::new().name("app-socket-client".into()).spawn(move || {
                while let Ok(stream) = accepted.recv_blocking() {
                    serve(stream, sender.clone());
                }
            })?;
        }
        std::thread::Builder::new().name("app-socket".into()).spawn(move || {
            run_accept_loop(|| listener.accept(), &connections, std::thread::sleep);
        })?;
        cx.spawn(async move |cx| {
            while let Ok((request, reply)) = receiver.recv().await {
                match cx.update(|cx| respond(&request, &token, &settings, cx)) {
                    Reply::Now(response) => {
                        let _ = reply.try_send(response);
                    }
                    Reply::Later(task) => cx
                        .background_spawn(async move {
                            let _ = reply.try_send(task.await);
                        })
                        .detach(),
                }
            }
        })
        .detach();
        // AgentAPI's session.json: `gft call session.capture` outside a pane finds this app.
        write_private(&directory.join("session.json"), json!({"socket": endpoint, "token": app_token()}).to_string().as_bytes())?;
        if let Some(primary) = PRIMARY.lock().unwrap().as_ref() {
            primary.publish(&endpoint, app_token().as_deref().unwrap_or_default())?;
        }
        Ok(())
    })();
    if started.is_err() {
        cleanup_runtime_dir();
    }
    started
}

const ACCEPT_ERROR_BACKOFF: Duration = Duration::from_millis(50);

/// Interrupted calls retry immediately. Other errors wait to avoid spinning.
fn run_accept_loop<T>(
    mut accept: impl FnMut() -> std::io::Result<T>,
    connections: &async_channel::Sender<T>,
    mut backoff: impl FnMut(Duration),
) {
    loop {
        match accept() {
            Ok(stream) => {
                if connections.send_blocking(stream).is_err() {
                    break;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => backoff(ACCEPT_ERROR_BACKOFF),
        }
    }
}

/// An answer now, or one the local server gives later.
enum Reply {
    Now(Value),
    Later(Task<Value>),
}

impl From<Value> for Reply {
    fn from(value: Value) -> Self {
        Self::Now(value)
    }
}

/// A file only this user can read (0600).
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)?.write_all(bytes)
}

/// Checkpoints.capture for the app capability: every local session's
/// layout, enriched with each shown window's geometry and navigation.
fn capture(cx: &mut App) -> Reply {
    if checkpoints::is_busy() || !checkpoints::try_begin() {
        return error("busy", "Checkpoint action already in progress").into();
    }
    let Some(descriptor) = cx.windows().into_iter().filter_map(|w| w.downcast::<Desktop>()).find_map(|w| {
        w.read(cx).ok().filter(|d| !d.connection.client.is_remote()).map(|d| d.connection.descriptor.clone())
    }) else {
        checkpoints::finish();
        return error("busy", "No window is ready yet").into();
    };
    let shown = checkpoints::shown_windows(&descriptor, cx);
    Reply::Later(cx.background_spawn(async move {
        let result = graffitty_graph_protocol::local_server_at(&descriptor)
            .map_err(|e| e.to_string())
            .and_then(|(endpoint, token)| {
                graffitty_graph_protocol::Rpc::call(&graffitty_graph_protocol::Client::new(endpoint, token), "session.checkpoint", json!({})).map_err(|e| e.to_string())
            })
            .and_then(|captured| checkpoints::windowed_checkpoint(&captured, &shown).map_err(|e| e.to_string()));
        checkpoints::finish();
        match result {
            Ok(checkpoint) => json!({"result": checkpoint}),
            Err(message) => json!({"error": {"message": message}}),
        }
    }))
}

/// One connection: one request line, one reply line.
fn serve(stream: Stream, sender: async_channel::Sender<Request>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let mut reader = BufReader::new(stream).take(MAX_REQUEST);
    let mut line = Vec::new();
    if reader.read_until(b'\n', &mut line).is_err() || !line.ends_with(b"\n") {
        return;
    }
    let request: Value = serde_json::from_slice(&line).unwrap_or(Value::Null);
    let (reply, answer) = async_channel::bounded(1);
    let mut response = if sender.send_blocking((request.clone(), reply)).is_ok() {
        answer.recv_blocking().unwrap_or_else(|_| error("unavailable", "Graffitty is quitting"))
    } else {
        error("unavailable", "Graffitty is quitting")
    };
    response["id"] = request["id"].clone();
    response["version"] = json!(1);
    let mut stream = reader.into_inner().into_inner();
    let _ = stream.write_all(format!("{response}\n").as_bytes());
}

fn error(code: &str, message: &str) -> Value {
    json!({"error": {"code": code, "message": message}})
}

fn has_record_flags(args: &[String]) -> bool {
    args.iter()
        .any(|arg| arg.starts_with("--record-script=") || arg.starts_with("--record-output="))
}

/// AgentAPI._handle and dispatch's `application.*` methods.
fn respond(request: &Value, token: &str, settings: &graffitty_client_config::config::Resolved, cx: &mut App) -> Reply {
    if !request.is_object() {
        return error("invalid_request", "Expected JSON object").into();
    }
    if request["version"] != 1 {
        return error("unsupported_version", "API version 1 required").into();
    }
    if request["token"].as_str() != Some(token) {
        return error("unauthorized", "Valid workspace capability required").into();
    }
    let params = &request["params"];
    if !params.is_object() {
        return error("invalid_params", "Expected object params").into();
    }
    let strings = |value: &Value| -> Vec<String> { value.as_array().into_iter().flatten().filter_map(|a| a.as_str().map(str::to_owned)).collect() };
    match request["method"].as_str().unwrap_or_default() {
        "" => error("invalid_request", "Expected method").into(),
        "application.launch_info" => {
            let windows = cx.windows().into_iter().filter(|w| w.downcast::<Desktop>().is_some()).count();
            #[cfg(not(any(target_os = "ios", target_os = "android")))]
            let (scripted_capture, scripted_capture_active) = (
                crate::record_script::CAPTURE_SUPPORTED,
                cx.has_global::<crate::record_script::Recorder>(),
            );
            #[cfg(any(target_os = "ios", target_os = "android"))]
            let (scripted_capture, scripted_capture_active) = (false, false);
            json!({"result": {
                "fresh_sessions": true,
                "script_reload": false,
                "scripted_capture": scripted_capture,
                "scripted_capture_active": scripted_capture_active,
                "window_count": windows,
            }})
            .into()
        }
        "application.open_window" if params["fresh_session"] == true => {
            let args = strings(&params["args"]);
            if has_record_flags(&args) {
                return error("forbidden", "Scripted recording must launch an isolated instance").into();
            }
            if let Err(reason) = launch::validate_attach(&args) {
                return error("invalid_params", &reason.to_string()).into();
            }
            // TerminalApplication.open_local_session: if a shared window
            // already shows `--workspace=<name>`, focus it instead of opening
            // a duplicate window.
            if let Some(workspace) = crate::launch::requested_workspace(&args)
                && let Some(descriptor) = window_server(&args, PRIMARY_SERVER.lock().unwrap().clone())
                && focus_local_workspace(&descriptor, &workspace, cx)
            {
                return json!({"result": {"opened": true}}).into();
            }
            let cwd = params["cwd"].as_str().filter(|cwd| !cwd.is_empty()).map(PathBuf::from).unwrap_or_else(launch::launch_directory);
            open_local_window(args, cwd, None, settings.clone(), cx);
            json!({"result": {"opened": true}}).into()
        }
        "application.open_window" => {
            // Use the same create-and-transfer sequence as the New Window menu.
            // The focused window first; an SSH one gives way to another ready window.
            let active = cx.active_window().and_then(|w| w.downcast::<Desktop>());
            let candidates: Vec<_> = active.into_iter().chain(
                cx.windows().into_iter().filter_map(|w| w.downcast::<Desktop>()),
            ).collect();
            let candidates = candidates.into_iter().map(|handle| {
                let opener = handle.read(cx).map_or(Opener::NotReady, |ui| {
                    // The same transfer guard as the New Window command.
                    let ready = ui.opens_session_window(cx)
                        && !ui.touch.enabled
                        && !ui.dictation.owns_keyboard()
                        && !ui.messages.server_lost()
                        && (!ui.connection.client.is_remote() || ui.remote_url.is_some());
                    let ssh = ui.connection.client.is_remote()
                        && ui.remote_url.as_deref().is_some_and(|url| url.starts_with("ssh://"));
                    match (ready, ssh) {
                        (false, _) => Opener::NotReady,
                        (true, true) => Opener::Ssh,
                        (true, false) => Opener::Ready,
                    }
                });
                (handle, opener)
            }).collect::<Vec<_>>();
            let handle = match choose_opener(candidates) {
                Ok(handle) => handle,
                Err((code, message)) => return error(code, message).into(),
            };
            if let Err(err) = handle.update(cx, |ui, _, cx| {
                ui.perform(graffitty_client_config::bindings::Action::NewWindow, cx)
            }).and_then(|result| result) {
                return error("busy", &err.to_string()).into();
            }
            cx.activate(true);
            json!({"result": {"opened": true}}).into()
        }
        "application.restore_checkpoint" => {
            if checkpoints::is_busy() || !checkpoints::try_begin() {
                return error("busy", "Checkpoint action already in progress").into();
            }
            let Some(path) = params["path"].as_str().filter(|p| !p.is_empty()) else {
                checkpoints::finish();
                return error("invalid_params", "path must name a prepared checkpoint").into();
            };
            if !std::path::Path::new(path).is_file() {
                checkpoints::finish();
                return error("invalid_params", &format!("No checkpoint at {path}")).into();
            }
            open_local_window(restore_args(params), launch::launch_directory(), Some(PathBuf::from(path)), settings.clone(), cx);
            json!({"result": {"accepted": true}}).into()
        }
        // TerminalApplication.open_remote_launch.
        "application.open_remote" => {
            if !params["args"].is_array() {
                return error("invalid_params", "Expected launch arguments").into();
            }
            let Some(source) = remote_launch::source_window(cx) else {
                return error("busy", "No desktop window is ready").into();
            };
            match remote_launch::prepare(&strings(&params["args"])).filter(|prepared| !prepared.is_empty()) {
                Some(prepared) => {
                    remote_launch::present_with(source, prepared, crate::servers::prompt_code_required, cx);
                    cx.activate(true);
                    json!({"result": {"opened": true}}).into()
                }
                None => error("invalid_params", "Cannot read remote connection settings").into(),
            }
        }
        "session.capture" if params["layout"] == true => capture(cx),
        _ => error("forbidden", "Application capability cannot control individual panes").into(),
    }
}

/// What a macOS Dock reopen (`hasVisibleWindows == NO`) should do: activate an
/// existing Desktop window (e.g. minimized or hidden) without opening a
/// duplicate, open one when none exists, or ignore while one is already opening.
#[cfg(any(target_os = "macos", test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReopenAction<T> {
    Activate(T),
    Open,
    Ignore,
}

#[cfg(any(target_os = "macos", test))]
fn reopen_action<T>(desktops: impl IntoIterator<Item = T>, opening: bool) -> ReopenAction<T> {
    if let Some(window) = desktops.into_iter().next() {
        ReopenAction::Activate(window)
    } else if opening {
        ReopenAction::Ignore
    } else {
        ReopenAction::Open
    }
}

/// macOS Dock reopen when no windows are visible: bring an existing Desktop
/// window (such as a minimized one) forward, or open a local window if none exist.
#[cfg(target_os = "macos")]
pub(crate) fn reopen_desktop(
    settings: &graffitty_client_config::config::Resolved,
    cx: &mut App,
) {
    static REOPENING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let stack = cx.window_stack().unwrap_or_default();
    let desktops = cx
        .active_window()
        .into_iter()
        .chain(stack)
        .chain(cx.windows())
        .filter_map(|w| w.downcast::<Desktop>());
    match reopen_action(desktops, REOPENING.load(std::sync::atomic::Ordering::SeqCst)) {
        ReopenAction::Activate(handle) => {
            let _ = handle.update(cx, |_, win, _| win.activate_window());
            cx.activate(true);
        }
        ReopenAction::Open => {
            if REOPENING.swap(true, std::sync::atomic::Ordering::SeqCst) {
                return;
            }
            open_local_window_inner(
                vec![],
                launch::launch_directory(),
                None,
                true,
                settings.clone(),
                Some(&REOPENING),
                cx,
            );
        }
        ReopenAction::Ignore => {}
    }
}

/// A new window on the local server: a fresh session started with `args`
/// in `cwd`, or the session a prepared checkpoint restores. Without a
/// `--session-connection=` in `args`, the server this app was launched for.
pub(crate) fn open_local_window(
    args: Vec<String>,
    cwd: PathBuf,
    checkpoint: Option<PathBuf>,
    settings: graffitty_client_config::config::Resolved,
    cx: &mut App,
) {
    open_local_window_inner(args, cwd, checkpoint, false, settings, None, cx);
}

fn open_local_window_inner(
    args: Vec<String>,
    cwd: PathBuf,
    checkpoint: Option<PathBuf>,
    resume_last: bool,
    settings: graffitty_client_config::config::Resolved,
    in_flight: Option<&'static std::sync::atomic::AtomicBool>,
    cx: &mut App,
) {
    let restoring = checkpoint.is_some();
    // SharedWorkspace._ready: this window's own `--no-fx`, `--plugin=`, and
    // backdrop flags on the configuration rather than the first window's flags.
    let launch = launch::Launch::parse(&args);
    let settings = launch.window_settings(&settings);
    let primary = PRIMARY_SERVER.lock().unwrap().clone();
    let task = cx.background_spawn(async move {
        let descriptor = match window_server(&args, primary) {
            Some(path) => path,
            None => local_descriptor()?,
        };
        let mut options = AttachOptions::default();
        video::configure(&mut options);
        options.capabilities.insert("features".into(), json!(osc_clipboard::FEATURES));
        launch::attach_options(&args, &cwd, resume_last, &mut options);
        let mut launch = local_launch()?;
        launch.shell = options.capabilities["spawn"]["shell"].as_str().map(str::to_owned);
        checkpoints::LocalWindow::connect(Some(&descriptor), &launch, options, checkpoint.as_deref())
    });
    cx.spawn(async move |cx| {
        let connection = task.await;
        if restoring {
            checkpoints::finish();
        }
        let _ = cx.update(|cx| {
            match connection.and_then(|window| window.with_launch(launch).open(settings, resume_last, cx)) {
                Ok(handle) => {
                    let _ = handle.update(cx, |_, win, _| win.activate_window());
                    cx.activate(true);
                }
                Err(error) => {
                    eprintln!("Could not open a window: {error:#}");
                    // Messages in a window that is still open.
                    if let Some(window) = cx.windows().into_iter().find_map(|w| w.downcast::<Desktop>()) {
                        let _ = window.update(cx, |ui, _, cx| {
                            ui.messages.record(error.to_string());
                            cx.notify();
                        });
                    }
                }
            }
        });
        if let Some(flag) = in_flight {
            flag.store(false, std::sync::atomic::Ordering::SeqCst);
        }
    })
    .detach();
}

impl Desktop {
    /// TerminalApplication._post_handover_failure: the first window says the
    /// running app did not answer (a 20 s warning).
    pub(crate) fn post_handover_failure(&mut self, reason: String, cx: &mut Context<Self>) {
        let body = notifications::NoticeBody::WithDetail("The running Graffitty did not answer, so this window runs separately.", reason.chars().take(16384).collect());
        self.post_notice(notifications::Level::Warning, "Started another Graffitty", body, 20., Some("handover-failed"), cx);
    }
}



/// Focus an existing shared local window already showing `workspace`.
fn focus_local_workspace(descriptor: &Path, workspace: &str, cx: &mut App) -> bool {
    let target = cx.windows().into_iter().filter_map(|w| w.downcast::<Desktop>()).find(|handle| {
        handle.read(cx).ok().is_some_and(|ui| {
            !ui.connection.client.is_remote() && ui.presentation.is_none()
                && !ui.messages.server_lost() && ui.connection.descriptor == descriptor
                && graffitty_client_core::remote_state::matches_session(&ui.sessions, &ui.workspace, workspace)
        })
    });
    if let Some(handle) = target
        && handle.update(cx, |_, win, _| win.activate_window()).is_ok()
    {
        cx.activate(true);
        return true;
    }
    false
}

/// Resolve the same active release as the server when relaunching the app.
pub(crate) fn installed_path(path: PathBuf) -> PathBuf {
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    { graffitty_platform::install::stable_path(&path) }
    #[cfg(any(target_os = "ios", target_os = "android"))]
    { path }
}

/// The app's executable, read at startup before an upgrade can replace
/// it.
static EXECUTABLE: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
pub(crate) fn remember_executable() {
    EXECUTABLE.get_or_init(|| std::env::current_exe().ok().map(installed_path));
}

/// TerminalApplication.leave_for_update: the server was upgraded. Quit
/// without asking; with `relaunch`, start the new app first. It takes the
/// app role and resumes the session last shown.
pub(crate) fn leave_for_update(relaunch: bool, cx: &mut App) {
    static CLOSING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if CLOSING.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    // The relaunched app must become the app, not hand its window to this one.
    release();
    // Without this launch's arguments (`--cwd`): they would open a pane again.
    if relaunch && let Some(Some(app)) = EXECUTABLE.get() {
        if let Err(error) = std::process::Command::new(app).spawn() {
            eprintln!("Cannot relaunch Graffitty: {error}");
        }
    }
    cx.quit();
}

#[cfg(test)]
mod tests {
    use super::run_accept_loop;
    use super::{Opener, ReopenAction, choose_opener, handover_request, has_record_flags, reopen_action, restore_args, window_server};
    use serde_json::json;
    use std::io::{Error, ErrorKind};
    use std::path::{Path, PathBuf};

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|a| a.to_string()).collect()
    }

    /// An app launched with `--session-connection=` opened forwarded
    /// restores, folder windows and plain launches on the default server.
    #[test]
    fn a_window_opens_on_the_server_its_launch_or_this_app_names() {
        let primary = Some(PathBuf::from("/custom/server.json"));
        assert_eq!(window_server(&[], primary.clone()), primary, "this app's server");
        let named = args(&["--session-connection=/other/server.json"]);
        assert_eq!(window_server(&named, primary), Some(PathBuf::from("/other/server.json")), "the launch's own");
        assert_eq!(window_server(&[], None), None, "the default server");
    }

    #[test]
    fn a_forwarded_restore_keeps_its_server_and_display_flags() {
        let launch = args(&["--session-connection=/custom/server.json", "--workspace=w", "--no-plugin",
            "--shell=ignored", "--plugin=flat-3d", "--no-fx", "--restore-checkpoint=/tmp/p.json"]);
        let (method, params) = handover_request(&launch, Path::new("/home"));
        assert_eq!(method, "application.restore_checkpoint");
        assert_eq!(params["path"], "/tmp/p.json");
        assert_eq!(restore_args(&params), args(&["--session-connection=/custom/server.json",
            "--no-plugin", "--plugin=flat-3d", "--no-fx"]));
        let options = args(&["--no-focus-skip", "--no-tabfx", "--render-scale=1", "--motion-render-scale=0.5"]);
        assert_eq!(restore_args(&json!({"args": options})), options);
        assert!(restore_args(&json!({"path": "/tmp/p.json"})).is_empty(), "none: this app's server");
        assert!(restore_args(&json!({"args": "--session-connection=/x"})).is_empty(), "not a list");
        let (method, params) = handover_request(&args(&["--workspace=w"]), Path::new("/home"));
        assert_eq!((method, params["fresh_session"].clone(), params["cwd"].clone()), ("application.open_window", json!(true), json!("/home")));
    }

    /// A focused SSH window no longer refuses a request another
    /// ready window can take. Only SSH windows: unsupported; none: busy.
    #[test]
    fn an_ssh_window_gives_way_to_another_ready_window() {
        assert_eq!(choose_opener([(1, Opener::Ssh), (2, Opener::NotReady), (3, Opener::Ready)]), Ok(3));
        assert_eq!(choose_opener([(1, Opener::Ready), (2, Opener::Ssh)]), Ok(1), "the focused window first");
        assert_eq!(choose_opener([(1, Opener::Ssh), (2, Opener::NotReady)]).unwrap_err().0, "unsupported");
        assert_eq!(choose_opener([(1, Opener::NotReady)]).unwrap_err().0, "busy");
        assert_eq!(choose_opener(Vec::<(u8, Opener)>::new()).unwrap_err().0, "busy");
    }

    #[test]
    fn accept_loop_recovers_then_stops_when_workers_close() {
        let (connections, accepted) = async_channel::bounded(2);
        let mut replies = [
            Err(Error::from(ErrorKind::Interrupted)),
            Err(Error::from(ErrorKind::ConnectionAborted)),
            Ok(1),
            Ok(2),
        ].into_iter();
        let mut backoffs = Vec::new();
        let mut closed = false;
        run_accept_loop(|| {
            if let Some(result) = replies.next() { return result; }
            assert!(!closed);
            assert_eq!(accepted.try_recv(), Ok(1));
            assert_eq!(accepted.try_recv(), Ok(2));
            accepted.close();
            closed = true;
            Ok(3)
        }, &connections, |delay| backoffs.push(delay));
        assert!(closed);
        assert_eq!(backoffs, [super::ACCEPT_ERROR_BACKOFF]);
    }

    #[test]
    fn dock_reopen_activates_existing_desktop_and_avoids_duplicate_opens() {
        // Minimized or hidden Desktop window: activate it instead of opening a second one.
        assert_eq!(reopen_action([7_u64, 9], false), ReopenAction::Activate(7));
        assert_eq!(reopen_action([7_u64], true), ReopenAction::Activate(7));
        // No Desktop window (e.g. only hidden auxiliary windows left): open one once.
        assert_eq!(reopen_action(Vec::<u64>::new(), false), ReopenAction::Open);
        assert_eq!(reopen_action(Vec::<u64>::new(), true), ReopenAction::Ignore);
    }

    #[test]
    fn record_flags_are_detected_for_handover_rejection() {
        assert!(!has_record_flags(&args(&["--workspace=main", "--no-fx"])));
        assert!(has_record_flags(&args(&["--record-script=/tmp/demo.json"])));
        assert!(has_record_flags(&args(&["--record-output=/tmp/frames"])));
    }
}
