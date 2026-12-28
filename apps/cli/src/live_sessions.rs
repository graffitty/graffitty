//! tmux-style live sessions on the shared local owner, independent of a GUI.
use crate::{options::NewSession, transport};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

pub(crate) fn descriptor() -> Result<PathBuf> {
    graffitty_graph_protocol::local_server_descriptor()
}

/// A crashed server can leave a descriptor behind, but releases its lock.
pub(crate) fn server_running() -> Result<bool> {
    Ok(graffitty_session_transport::server_holds_lock(&descriptor()?.with_extension("lock"))?)
}

pub(crate) fn context() -> Result<(String, String)> {
    graffitty_graph_protocol::local_server()
}

pub(crate) fn call(method: &str, params: Value) -> Result<Value> {
    let (endpoint, token) = context()?;
    use graffitty_graph_protocol::Rpc;
    graffitty_graph_protocol::Client::new(endpoint, token)
        .with_timeout(Duration::from_secs(10)).call(method, params)
}

/// Wait for the targeted owner to release its descriptor after graceful shutdown.
pub fn stop_server(kill_sessions: bool) -> Result<()> {
    use graffitty_graph_protocol::Rpc;
    let (endpoint, token) = context()?;
    let client = graffitty_graph_protocol::Client::new(endpoint, token.clone());
    client.with_timeout(Duration::from_secs(10)).call("server.stop", json!({"kill_sessions":kill_sessions}))?;
    let deadline = Instant::now() + Duration::from_secs(10);
    while context().is_ok_and(|(_, current)| current == token) {
        if Instant::now() >= deadline {
            return Err("Timed out waiting for the session server to stop".into());
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    println!("Server stopped");
    Ok(())
}

/// Restarts the server without closing terminals. The holders keep every
/// program and the new server adopts them. Returns when the new server
/// answers.
///
/// With `relaunch` (used after an upgrade), open windows reopen as the new
/// version.
pub fn restart_server(relaunch: bool) -> Result<()> {
    let before = context()?;
    if let Some(pid) = server_pid()
        && let Some(service) = graffitty_platform::service::of(pid)
    {
        return restart_service(&service, pid, relaunch, &before.1);
    }
    let result = call("server.restart", json!({"relaunch": relaunch}))?;
    // Start the new server here, as soon as the old one has exited. A holder
    // would also start it, but only after a delay, and there is no holder when
    // there are no terminals.
    if let Ok(command) = serde_json::from_value::<Vec<String>>(result["command"].clone())
        && !command.is_empty()
    {
        let command = resolved_restart_command(command, std::env::current_exe().ok().as_deref());
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if !server_running()? {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        // An open window may already have started the server.
        if context().is_err() {
            spawn_server(&command)?;
        }
    }
    report_restart(&before.1, &result, Duration::from_secs(30))
}

fn server_pid() -> Option<u32> {
    let bytes = fs::read(descriptor().ok()?).ok()?;
    serde_json::from_slice::<Value>(&bytes).ok()?["pid"].as_u64()?.try_into().ok()
}

/// Restarts a server that systemd runs. systemd must start the next one: a
/// server started here would lock the service out of its own terminals.
fn restart_service(service: &graffitty_platform::service::Service, pid: u32, relaunch: bool, before: &str) -> Result<()> {
    let leftover = service.keep_terminals(pid)
        .map_err(|error| format!("The server was not restarted; terminals keep running. {error}"))?;
    // A server from before 0.0.22 tells its holders to start the next server.
    // Parking it stops them.
    let park = call("server.status", json!({}))?["service"].is_null();
    let result = call("server.restart", if park { json!({"park": true}) } else { json!({"relaunch": relaunch}) })?;
    service.start(pid, &leftover)?;
    let descriptor = descriptor()?;
    // Neither file is for this restart: systemd brings the command and the
    // environment.
    let record = descriptor.with_extension("update.json");
    let parked: Value = fs::read(&record).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
    let _ = fs::remove_file(record);
    let _ = fs::remove_file(graffitty_server::handover_environment_path(&descriptor));
    if parked["frontends"].as_array().is_some_and(|windows| !windows.is_empty()) {
        println!("Open Graffitty windows closed; open them again");
    }
    report_restart(before, &result, Duration::from_secs(60))
        .map_err(|error| format!("{error}. Terminals keep running; check the service {}", service.unit).into())
}

/// Waits until the next server answers, then says what was kept.
fn report_restart(before: &str, result: &Value, wait: Duration) -> Result<()> {
    let deadline = Instant::now() + wait;
    loop {
        // The next owner keeps the endpoint but publishes a new local token.
        if context().is_ok_and(|now| now.1 != before) && call("session.list", json!({})).is_ok() {
            let kept = result["terminals"].as_u64().unwrap_or(0);
            // Kept terminals stay on the holder of the build that started
            // them; say so, so older processes left running are explained.
            let status = call("server.status", json!({}))?;
            let terminals = status["draining_terminals"].as_u64().unwrap_or(0);
            let holders = status["draining_holders"].as_u64().unwrap_or(0);
            if terminals > 0 {
                println!(
                    "Restarted; {kept} terminal(s) kept, {terminals} still on {holders} older-build holder(s) until they exit"
                );
            } else {
                println!("Restarted; {kept} terminal(s) kept");
            }
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err("Timed out waiting for the restarted session server".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Stops child processes from inheriting this command's output handles.
/// Windows passes every inheritable handle to a new process. A server holding
/// this command's output would make the caller wait until the server exits.
#[cfg(windows)]
pub(crate) fn keep_output_private() {
    use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation};
    use windows_sys::Win32::System::Console::{GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE};
    for which in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        let handle = unsafe { GetStdHandle(which) };
        if !handle.is_null() && handle != INVALID_HANDLE_VALUE {
            unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, 0) };
        }
    }
}

/// Starts `command` as a session server that outlives its caller.
///
/// On Windows it leaves the caller's job object when the job allows it. An
/// installer, an SSH session or a scheduled task runs in a job, and ending that
/// job ends every process in it: the server and, through the holders it starts,
/// every terminal. A job that forbids leaving keeps the server inside.
pub(crate) fn spawn_independent(command: &mut Command) -> std::io::Result<std::process::Child> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
        command.spawn()
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const ACCESS_DENIED: i32 = 5;
        keep_output_private();
        command.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB);
        match command.spawn() {
            Err(error) if error.raw_os_error() == Some(ACCESS_DENIED) => {
                command.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
                command.spawn()
            }
            started => started,
        }
    }
}

/// Starts a session server as an independent process. `command` is its full
/// command line.
pub(crate) fn spawn_server(command: &[String]) -> Result<()> {
    let (program, arguments) = command.split_first().ok_or("Empty server command")?;
    let path = descriptor()?;
    // The caller waits for the winning owner. Leave its handover files intact.
    if graffitty_session_transport::server_holds_lock(&path.with_extension("lock"))? {
        return Ok(());
    }
    let parent = path.parent().ok_or("Missing descriptor directory")?;
    let log = fs::OpenOptions::new().create(true).append(true).open(parent.join("server.log"))?;
    let mut server = Command::new(program);
    server.args(arguments).stdin(Stdio::null()).stdout(log.try_clone()?).stderr(log);
    // A handover leaves the old server's environment: the new one keeps it,
    // whoever runs this command (an agent, a pane's shell). Read once.
    let inherited = graffitty_server::handover_environment_path(&path);
    if let Ok(bytes) = fs::read(&inherited) {
        let _ = fs::remove_file(&inherited);
        let environment: std::collections::BTreeMap<String, String> = serde_json::from_slice(&bytes)
            .map_err(|_| "The previous session server left an unreadable environment")?;
        server.env_clear().envs(environment);
    }
    spawn_independent(&mut server)?;
    Ok(())
}

/// Waits until a session server answers.
pub(crate) fn wait_for_server(deadline: Instant) -> Result<()> {
    while call("session.list", json!({})).is_err() {
        if Instant::now() >= deadline {
            return Err("Timed out waiting for the session server".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Ok(())
}

pub fn capture_checkpoint() -> Result<Value> {
    // A caller inside a pane supplies its own capability. Check it before
    // using the local owner's separate authority to capture all its sessions.
    match (std::env::var_os("GRAFFITTY_SOCKET"), std::env::var_os("GRAFFITTY_TOKEN")) {
        (None, None) => {}
        (Some(socket), Some(token)) => {
            let socket = socket.to_str().filter(|s| !s.is_empty()).ok_or("Missing pane socket")?;
            let token = token.to_str().filter(|s| !s.is_empty()).ok_or("Missing pane capability")?;
            let reply = graffitty_graph_protocol::Client::new(socket, token)
                .with_timeout(Duration::from_secs(10)).exchange("pane.list", json!({}))?;
            if let Some(error) = reply.get("error") {
                return Err(format!("{}: {}", error["code"].as_str().unwrap_or("request_failed"),
                    error["message"].as_str().unwrap_or("Pane capability rejected")).into());
            }
            graffitty_graph_protocol::response("pane.list", reply)?;
        }
        _ => return Err("Checkpoint requires both the pane socket and capability".into()),
    }
    call("session.checkpoint", json!({}))
}

pub(crate) fn start_server() -> Result<()> {
    let path = descriptor()?;
    // Do not replace or terminate an existing owner.
    if let Ok(bytes) = fs::read(&path) {
        if let Ok(data) = serde_json::from_slice::<Value>(&bytes) {
            let local = &data["local"];
            if local["url"]
                .as_str()
                .is_some_and(|url| transport::Stream::connect(url).is_ok())
            {
                return Ok(());
            }
        }
    }
    let parent = path.parent().ok_or("Missing descriptor directory")?;
    fs::create_dir_all(parent)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;
    }
    let binary = match std::env::var_os("GRAFFITTY_SERVER") {
        Some(path) => PathBuf::from(path),
        None => graffitty_platform::install::stable_path(&std::env::current_exe()?),
    };
    let log = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(parent.join("server.log"))?;
    let mut command = Command::new(binary);
    command
        .args(["server", "--connection"])
        .arg(&path)
        .arg("--auth-file")
        .arg(parent.join("auth.json"))
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log);
    let mut child = spawn_independent(&mut command)?;
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if call("session.list", json!({})).is_ok() {
            return Ok(());
        }
        if let Some(status) = child.try_wait()? {
            // Another launcher may have won the descriptor lock.
            if call("session.list", json!({})).is_ok() {
                return Ok(());
            }
            return Err(format!(
                "Session server exited {status}; see {}",
                parent.join("server.log").display()
            )
            .into());
        }
        if Instant::now() >= deadline {
            return Err("Timed out starting session server".into());
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

pub fn list(as_json: bool) -> Result<()> {
    let value = call("session.list", json!({}))?;
    if as_json {
        println!("{}", value["sessions"]);
    } else {
        for entry in value["sessions"].as_array().ok_or("Invalid session list")? {
            println!(
                "{}: {} windows, {} panes{}",
                entry["name"].as_str().or(entry["automatic_name"].as_str())
                    .map(|name| format!("{name} {}", entry["id"].as_str().unwrap_or("")))
                    .unwrap_or_else(|| entry["id"].as_str().unwrap_or("").to_owned()),
                entry["windows"],
                entry["panes"],
                if entry["attached"] == true {
                    " (attached)"
                } else {
                    ""
                }
            );
        }
        println!("{}/{} terminals in use", value["terminals"]["used"], value["terminals"]["limit"]);
    }
    Ok(())
}
pub fn rename(target: &str, name: &str) -> Result<()> {
    call("session.rename", json!({"name":target,"new_name":name}))?;
    Ok(())
}
pub fn target(method: &str, name: &str) -> Result<()> {
    call(method, json!({"name":name}))?;
    Ok(())
}
pub fn attach(name: &str) -> Result<()> {
    if let Some(result) = pane_call("session.attach", json!({"name":name})) {
        result?;
        return Ok(());
    }
    target("session.has", name)?;
    Err(crate::launch(
        vec![format!("--workspace={name}"), "--attach-session".into()],
        None,
    )
    .into())
}

// A server-owned shell deliberately receives only its pane capability, not
// the daemon's administrative descriptor. Route through that exact owner.
fn pane_call(method: &str, params: Value) -> Option<Result<Value>> {
    if let (Ok(socket), Ok(token)) = (std::env::var("GRAFFITTY_SOCKET"), std::env::var("GRAFFITTY_TOKEN")) {
        if !socket.is_empty() && !token.is_empty() {
            let response = crate::call_context(method, params, Duration::from_secs(10), Some((socket, token)));
            if let Some(error) = response.get("error") {
                return Some(Err(error["message"].as_str().unwrap_or("Session command failed").to_owned().into()));
            }
            return Some(Ok(response["result"].clone()));
        }
    }
    None
}
pub fn new(args: NewSession) -> Result<()> {
    let cwd = match args.cwd {
        Some(path) => fs::canonicalize(path)?,
        None => std::env::current_dir()?,
    };
    if !cwd.is_dir() {
        return Err("Starting directory is not a directory".into());
    }
    if let Some(result) = pane_call("session.create", json!({
        "name":args.session_name, "spawn":{"cwd":cwd}, "detached":args.detached
    })) {
        let value = result?;
        if args.detached {
            println!("{}", value["id"].as_str().ok_or("Missing session ID")?);
        }
        return Ok(());
    }
    start_server()?;
    let value = call(
        "session.new",
        json!({"name":args.session_name,"spawn":{"cwd":cwd}}),
    )?;
    let name = value["id"].as_str().ok_or("Missing session ID")?;
    if args.detached {
        println!("{name}");
        Ok(())
    } else {
        attach(name)
    }
}

/// Resolves the server binary in a `server.restart` command while keeping all
/// recorded flags and arguments intact.
fn resolved_restart_command(command: Vec<String>, current_exe: Option<&Path>) -> Vec<String> {
    resolved_restart_command_with(
        command,
        current_exe,
        graffitty_platform::install::restart_executable,
        graffitty_platform::install::stable_path,
    )
}

fn resolved_restart_command_with(
    mut command: Vec<String>,
    current_exe: Option<&Path>,
    resolve_restart: impl FnOnce(&Path, &Path) -> PathBuf,
    resolve_stable: impl FnOnce(&Path) -> PathBuf,
) -> Vec<String> {
    if let Some(program) = command.first_mut() {
        let recorded = Path::new(program.as_str());
        let resolved = match current_exe {
            Some(cli) => resolve_restart(recorded, cli),
            None => resolve_stable(recorded),
        };
        *program = resolved.to_string_lossy().into_owned();
    }
    command
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn create_dir_link(link: &Path, target: &Path) {
        if let Some(parent) = link.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        std::os::unix::fs::symlink(target, link).unwrap();
    }

    #[cfg(windows)]
    fn create_dir_link(link: &Path, target: &Path) {
        if let Some(parent) = link.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let status = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .status()
            .unwrap();
        assert!(status.success(), "mklink /J failed for {}", link.display());
    }

    #[cfg(unix)]
    #[test]
    fn restart_command_updates_managed_server_and_keeps_flags_and_unmanaged_servers() {
        let root = tempfile::tempdir().unwrap();
        let installs = root.path().join("installs");
        for version in ["0.1.0", "0.2.0"] {
            fs::create_dir_all(installs.join(version).join("tools")).unwrap();
            fs::write(installs.join(version).join("tools/gft"), version).unwrap();
        }
        std::os::unix::fs::symlink("0.2.0", installs.join("current")).unwrap();

        let old_server = installs.join("0.1.0/tools/gft");
        let new_cli = installs.join("0.2.0/tools/gft");
        let flags = [
            "server".to_owned(),
            "--connection".to_owned(),
            "/tmp/server.json".to_owned(),
            "--auth-file".to_owned(),
            "/tmp/auth.json".to_owned(),
        ];

        let mut managed = vec![old_server.to_string_lossy().into_owned()];
        managed.extend(flags.iter().cloned());
        let resolved = resolved_restart_command(managed, Some(&new_cli));
        assert_eq!(resolved[0], installs.join("current/tools/gft").to_string_lossy().as_ref());
        assert_eq!(&resolved[1..], &flags);

        let unmanaged_bin = root.path().join("dev/gft");
        fs::create_dir_all(unmanaged_bin.parent().unwrap()).unwrap();
        fs::write(&unmanaged_bin, "dev").unwrap();
        let mut unmanaged = vec![unmanaged_bin.to_string_lossy().into_owned()];
        unmanaged.extend(flags.iter().cloned());
        let resolved_unmanaged = resolved_restart_command(unmanaged, Some(&new_cli));
        assert_eq!(resolved_unmanaged[0], unmanaged_bin.to_string_lossy().as_ref());
        assert_eq!(&resolved_unmanaged[1..], &flags);
    }

    #[test]
    fn restart_command_updates_windows_standalone_and_keeps_flags_and_unmanaged_servers() {
        let root = tempfile::tempdir().unwrap();
        let local_app_data = root.path().join("LocalAppData");
        let standalone = root.path().join(".graffitty/packages/standalone");
        let releases = standalone.join("releases");
        let prev = releases.join("0.0.16-aaa");
        let legacy = releases.join("legacy-deadbeef");
        let active = releases.join("0.0.17-bbb");
        for dir in [&prev, &legacy, &active] {
            fs::create_dir_all(dir.join("tools")).unwrap();
            fs::write(dir.join("tools/gft.exe"), "gft").unwrap();
        }
        let current = standalone.join("current");
        let programs = local_app_data.join("Programs/Graffitty");
        create_dir_link(&current, &active);
        create_dir_link(&programs, &active);

        let new_cli = active.join("tools/gft.exe");
        let expected = programs.join("tools/gft.exe");
        let flags = [
            "server".to_owned(),
            "--connection".to_owned(),
            "/tmp/server.json".to_owned(),
            "--auth-file".to_owned(),
            "/tmp/auth.json".to_owned(),
        ];

        let resolve_cmd = |program: &Path, cli: Option<&Path>, local: Option<&Path>| {
            let mut cmd = vec![program.to_string_lossy().into_owned()];
            cmd.extend(flags.iter().cloned());
            resolved_restart_command_with(
                cmd,
                cli,
                |r, c| graffitty_platform::install::restart_executable_with(r, c, local, true),
                |r| graffitty_platform::install::stable_path_with(r, local, true),
            )
        };

        for recorded in [
            prev.join("tools/gft.exe"),
            legacy.join("tools/gft.exe"),
            releases.join("0.0.15-removed/tools/gft.exe"),
            current.join("tools/gft.exe"),
            programs.join("tools/gft.exe.old-1234-abcd"),
            programs.join("tools/gft.exe"),
        ] {
            let resolved = resolve_cmd(&recorded, Some(&new_cli), Some(&local_app_data));
            assert_eq!(
                resolved[0],
                expected.to_string_lossy().as_ref(),
                "recorded {}",
                recorded.display()
            );
            assert_eq!(&resolved[1..], &flags);
        }

        // Without current_exe, managed releases still normalize via stable_path_with.
        let resolved_no_cli = resolve_cmd(&prev.join("tools/gft.exe"), None, Some(&local_app_data));
        assert_eq!(resolved_no_cli[0], expected.to_string_lossy().as_ref());
        assert_eq!(&resolved_no_cli[1..], &flags);

        // Without Programs\Graffitty linked, fall back to standalone\current.
        let other_local = root.path().join("OtherLocalAppData");
        let resolved_fallback = resolve_cmd(&prev.join("tools/gft.exe"), Some(&new_cli), Some(&other_local));
        assert_eq!(resolved_fallback[0], current.join("tools/gft.exe").to_string_lossy().as_ref());
        assert_eq!(&resolved_fallback[1..], &flags);

        // Unmanaged dev and custom installs keep their own binary and flags.
        let dev_server = root.path().join("dev/target/debug/gft.exe");
        let custom_server = local_app_data.join("Programs/Custom/tools/gft.exe");
        for server in [&dev_server, &custom_server] {
            fs::create_dir_all(server.parent().unwrap()).unwrap();
            fs::write(server, "other").unwrap();
            let resolved = resolve_cmd(server, Some(&new_cli), Some(&local_app_data));
            assert_eq!(resolved[0], server.to_string_lossy().as_ref());
            assert_eq!(&resolved[1..], &flags);
        }
    }
}
