//! Self-update runs `finish` after the installer switches to the new release.
//! Holders keep terminals alive while the server restarts and windows reopen.
//! A parked Windows update from an earlier installer also needs `finish`.
//! Versioned Windows installs can switch releases without parking the server.
use crate::live_sessions::{call, context, descriptor, server_running, restart_server, spawn_server, wait_for_server};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// How long to wait for the windows to close. After that, the upgrade is cancelled.
const FRONTEND_EXIT: Duration = Duration::from_secs(30);
/// Added to the name of a file that was renamed because a process still uses it.
const ASIDE: &str = ".old-";

fn record_path() -> Result<PathBuf> {
    Ok(descriptor()?.with_extension("update.json"))
}

fn save_checkpoint() {
    let saved = std::env::current_exe().and_then(|exe| {
        std::process::Command::new(exe)
            .args(["checkpoint", "save", "--tag", "auto"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .status()
    });
    if !saved.is_ok_and(|status| status.success()) {
        eprintln!("gft internal update: could not save a checkpoint; continuing, terminals keep running");
    }
}

/// Whether a live session server answers at the descriptor.
fn server_present() -> bool {
    context().is_ok() && server_running().unwrap_or(false)
}

/// Waits until the old server has exited. It holds a lock on the descriptor until then.
fn wait_for_exit(deadline: Instant) -> Result<()> {
    loop {
        if !server_running()? {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err("The session server did not leave in time".into());
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

pub fn prepare() -> Result<()> {
    if !server_present() {
        println!("No session server is running");
        return Ok(());
    }
    save_checkpoint();
    let record = record_path()?;
    let _ = fs::remove_file(&record);
    let result = call("server.restart", json!({"park": true}))?;
    wait_for_exit(Instant::now() + Duration::from_secs(30))?;
    let mut parked: Value = serde_json::from_slice(&fs::read(&record)?)?;
    let frontends: Vec<u32> = serde_json::from_value(parked["frontends"].clone()).unwrap_or_default();
    // Record each window's executable now, while the window still runs.
    // `finish` reopens the windows from this list.
    let mut executables: Vec<String> = frontends
        .iter()
        .filter_map(|pid| process::executable(*pid))
        .map(|exe| parked_launcher(&exe).to_string_lossy().into_owned())
        .collect();
    executables.sort();
    executables.dedup();
    parked["executables"] = json!(executables);
    fs::write(&record, serde_json::to_vec(&parked)?)?;
    let cleared = (|| -> Result<()> {
        let deadline = Instant::now() + FRONTEND_EXIT;
        for pid in &frontends {
            if !process::wait_exit(*pid, deadline) {
                return Err(format!("A Graffitty window (process {pid}) did not close").into());
            }
        }
        let root = installation()?;
        move_aside(&root)
    })();
    if let Err(error) = cleared {
        // The upgrade is cancelled. The old files are still in place, so start the
        // old server and its windows again.
        eprintln!("gft internal update: {error}; restoring the session server");
        finish()?;
        return Err(error);
    }
    println!("Parked; {} terminal(s) kept", result["terminals"].as_u64().unwrap_or(0));
    Ok(())
}

fn verify_running_build(status: &Value, installed: &str) -> Result<()> {
    if status["build"].as_str() != Some(installed) {
        return Err("The server restarted on a different build. Check the server launch path before retrying.".into());
    }
    Ok(())
}

pub fn finish() -> Result<()> {
    let record = record_path()?;
    let bytes = match fs::read(&record) {
        Ok(bytes) => Some(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    let Some(bytes) = bytes else {
        if !server_present() {
            println!("No session server is running");
            return Ok(());
        }
        if call("server.status", json!({}))?["build"] == graffitty_server::build_id() {
            println!("The session server already runs this version");
            return Ok(());
        }
        save_checkpoint();
        // The server is still running the old build. Restart it and reopen the windows.
        restart_server(true)?;
        // A holder or another window can win the race to start the next server.
        return verify_running_build(&call("server.status", json!({}))?, &graffitty_server::build_id());
    };
    let parked: Value = serde_json::from_slice(&bytes)?;
    if context().is_err() || call("session.list", json!({})).is_err() {
        let mut command: Vec<String> = serde_json::from_value(parked["command"].clone())
            .map_err(|_| "The parked server left no command to start it again")?;
        // Start the server from this installation, not from the path the old one recorded.
        *command.first_mut().ok_or("The parked server left an empty command")? =
            graffitty_platform::install::stable_path(&std::env::current_exe()?).to_string_lossy().into_owned();
        spawn_server(&command)?;
        wait_for_server(Instant::now() + Duration::from_secs(30))?;
    }
    fs::remove_file(&record)?;
    for launcher in parked_launchers(&parked["executables"]) {
        if let Err(error) = process::open(&launcher) {
            eprintln!("gft internal update: cannot reopen {}: {error}", launcher.display());
        }
    }
    if let Ok(root) = installation() {
        remove_aside(&root);
    }
    println!("Resumed; {} terminal(s) kept", parked["terminals"].as_u64().unwrap_or(0));
    Ok(())
}

/// The folder Graffitty is installed in. This executable is `<folder>/tools/gft`.
fn installation() -> Result<PathBuf> {
    let exe = std::env::current_exe()?;
    Ok(exe.parent().and_then(Path::parent).ok_or("This executable is not part of an installation")?.to_path_buf())
}

fn files(root: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(root).into_iter().flatten().flatten() {
        let path = entry.path();
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => files(&path, found),
            Ok(kind) if kind.is_file() => found.push(path),
            _ => {}
        }
    }
}

fn is_aside(path: &Path) -> bool {
    path.file_name().is_some_and(|name| name.to_string_lossy().contains(ASIDE))
}

/// Normalizes a frontend executable recorded before an upgrade so relaunching
/// opens the active stable installation path rather than an old release copy.
fn parked_launcher(executable: &str) -> PathBuf {
    parked_launcher_with(executable, cfg!(windows), graffitty_platform::install::stable_path)
}

fn parked_launcher_with(
    executable: &str,
    windows: bool,
    resolve: impl FnOnce(&Path) -> PathBuf,
) -> PathBuf {
    let path = Path::new(executable);
    let cleaned = if windows
        && let Some(name) = path.file_name().and_then(|n| n.to_str())
    {
        let stripped = ["Graffitty.exe", "GraffittyRuntime.exe"].into_iter().find_map(|base| {
            let prefix = format!("{base}{ASIDE}");
            name.get(..prefix.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(&prefix))
                .then_some(base)
        });
        match stripped {
            Some(base) => path.with_file_name(base),
            None => path.to_owned(),
        }
    } else {
        path.to_owned()
    };
    let launcher = if windows
        && cleaned
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case("GraffittyRuntime.exe"))
    {
        cleaned.with_file_name("Graffitty.exe")
    } else {
        cleaned
    };
    resolve(&launcher)
}

fn parked_launchers(executables: &Value) -> Vec<PathBuf> {
    parked_launchers_with(executables, cfg!(windows), graffitty_platform::install::stable_path)
}

fn parked_launchers_with(
    executables: &Value,
    windows: bool,
    resolve: impl Fn(&Path) -> PathBuf,
) -> Vec<PathBuf> {
    let mut launchers = Vec::new();
    for executable in executables.as_array().into_iter().flatten().filter_map(Value::as_str) {
        let launcher = parked_launcher_with(executable, windows, &resolve);
        let duplicate = launchers.iter().any(|existing: &PathBuf| {
            if windows {
                existing.as_os_str().eq_ignore_ascii_case(launcher.as_os_str())
            } else {
                existing == &launcher
            }
        });
        if !duplicate {
            launchers.push(launcher);
        }
    }
    launchers
}

/// Deletes files that an earlier upgrade renamed and that no process uses any more.
fn remove_aside(root: &Path) {
    let mut found = Vec::new();
    files(root, &mut found);
    for path in found.into_iter().filter(|path| is_aside(path)) {
        let _ = fs::remove_file(path);
    }
}

/// Renames every file that a running process still uses, so the installer can
/// write the new file under the old name. Only Windows needs this.
///
/// A terminal holder keeps running from the renamed file until its last
/// terminal ends.
fn move_aside(root: &Path) -> Result<()> {
    remove_aside(root);
    if !cfg!(windows) {
        return Ok(());
    }
    let mut found = Vec::new();
    files(root, &mut found);
    for path in found.into_iter().filter(|path| !is_aside(path) && process::in_use(path)) {
        let mut name = path.file_name().unwrap_or_default().to_os_string();
        name.push(format!("{ASIDE}{}-{}", std::process::id(), uuid::Uuid::new_v4().simple()));
        let aside = path.with_file_name(name);
        fs::rename(&path, &aside)
            .map_err(|error| format!("{} is in use and cannot be moved aside: {error}", path.display()))?;
        // Put a copy back under the old name. If the upgrade stops here, Graffitty
        // still starts.
        fs::copy(&aside, &path)?;
    }
    Ok(())
}

#[cfg(unix)]
mod process {
    use std::path::Path;
    use std::time::{Duration, Instant};

    /// Not needed on Unix: the installer never closes a window. The server tells
    /// each window to reopen itself.
    pub fn executable(_pid: u32) -> Option<String> {
        None
    }

    pub fn wait_exit(pid: u32, deadline: Instant) -> bool {
        while unsafe { libc::kill(pid as i32, 0) } == 0 {
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        true
    }

    pub fn in_use(_path: &Path) -> bool {
        false
    }

    pub fn open(executable: &Path) -> std::io::Result<()> {
        use std::process::Stdio;
        std::process::Command::new(executable)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(drop)
    }
}

#[cfg(windows)]
mod process {
    use std::os::windows::{fs::OpenOptionsExt, process::CommandExt};
    use std::path::Path;
    use std::time::Instant;
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW,
        WaitForSingleObject,
    };

    pub fn executable(pid: u32) -> Option<String> {
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return None;
            }
            let mut path = [0u16; 32768];
            let mut length = path.len() as u32;
            let found = QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut length) != 0;
            CloseHandle(process);
            found.then(|| String::from_utf16_lossy(&path[..length as usize]))
        }
    }

    pub fn wait_exit(pid: u32, deadline: Instant) -> bool {
        unsafe {
            let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
            if process.is_null() {
                // The process has already exited.
                return true;
            }
            let left = deadline.saturating_duration_since(Instant::now()).as_millis() as u32;
            let ended = WaitForSingleObject(process, left) == WAIT_OBJECT_0;
            CloseHandle(process);
            ended
        }
    }

    /// True if a process has the file open or is running from it.
    pub fn in_use(path: &Path) -> bool {
        std::fs::OpenOptions::new().read(true).write(true).share_mode(0).open(path).is_err()
    }

    pub fn open(executable: &Path) -> std::io::Result<()> {
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        let mut command = std::process::Command::new(executable);
        // Do not pass the installer's output handles to the window. The installer
        // would wait for them until the window closed.
        crate::live_sessions::keep_output_private();
        command.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        if let Some(home) = std::env::var_os("USERPROFILE") {
            command.current_dir(home);
        }
        command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB);
        match command.spawn() {
            // The installer's job object forbids leaving it. Start the window inside the job.
            Err(error) if error.raw_os_error() == Some(5) => {
                command.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
                command.spawn().map(drop)
            }
            started => started.map(drop),
        }
    }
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
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .status()
            .unwrap();
        assert!(status.success(), "mklink /J failed for {}", link.display());
    }

    #[test]
    fn a_responsive_server_must_also_be_the_installed_build() {
        assert!(verify_running_build(&json!({"build": "new"}), "new").is_ok());
        assert!(verify_running_build(&json!({"build": "old"}), "new").is_err());
        assert!(verify_running_build(&json!({}), "new").is_err());
    }

    #[test]
    fn parked_launchers_resolve_runtime_aside_and_versioned_paths_and_deduplicate() {
        let root = tempfile::tempdir().unwrap();
        let local_app_data = root.path().join("LocalAppData");
        let standalone = root.path().join(".graffitty/packages/standalone");
        let releases = standalone.join("releases");
        let prev = releases.join("0.0.16-aaa");
        let legacy = releases.join("legacy-deadbeef");
        let active = releases.join("0.0.17-bbb");
        for dir in [&prev, &legacy, &active] {
            fs::create_dir_all(dir).unwrap();
            fs::write(dir.join("Graffitty.exe"), "app").unwrap();
        }
        fs::write(prev.join("GraffittyRuntime.exe"), "runtime").unwrap();
        fs::write(legacy.join("GraffittyRuntime.exe"), "runtime").unwrap();

        let current = standalone.join("current");
        let programs = local_app_data.join("Programs/Graffitty");
        create_dir_link(&current, &active);
        create_dir_link(&programs, &active);

        let stable_app = programs.join("Graffitty.exe");
        let unmanaged_custom = root.path().join("dev/custom/Graffitty.exe");
        let unmanaged_godot = local_app_data.join("Programs/Graffitty Godot/Graffitty.exe");
        for path in [&unmanaged_custom, &unmanaged_godot] {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "other").unwrap();
        }

        let recorded = json!([
            prev.join("Graffitty.exe").to_string_lossy(),
            prev.join("GraffittyRuntime.exe").to_string_lossy(),
            legacy.join("GraffittyRuntime.exe").to_string_lossy(),
            current.join("Graffitty.exe").to_string_lossy(),
            programs.join("Graffitty.exe.old-42-abcd").to_string_lossy(),
            programs.join("GraffittyRuntime.exe.old-42-abcd").to_string_lossy(),
            programs.join("Graffitty.exe").to_string_lossy(),
            unmanaged_custom.to_string_lossy(),
            unmanaged_godot.to_string_lossy(),
        ]);
        let resolve = |path: &Path| {
            graffitty_platform::install::stable_path_with(path, Some(&local_app_data), true)
        };
        let launchers = parked_launchers_with(&recorded, true, resolve);
        assert_eq!(launchers, vec![stable_app, unmanaged_custom.clone(), unmanaged_godot.clone()]);

        // Without Programs\Graffitty pointing into releases (e.g. foreign junction),
        // fall back to standalone\current rather than hijacking the foreign target.
        let foreign_local = root.path().join("ForeignLocalAppData");
        let foreign_target = root.path().join("foreign-target");
        fs::create_dir_all(&foreign_target).unwrap();
        fs::write(foreign_target.join("Graffitty.exe"), "foreign").unwrap();
        create_dir_link(&foreign_local.join("Programs/Graffitty"), &foreign_target);

        let fallback_recorded = json!([
            legacy.join("GraffittyRuntime.exe").to_string_lossy(),
            prev.join("Graffitty.exe").to_string_lossy(),
            unmanaged_custom.to_string_lossy(),
        ]);
        let fallback_resolve = |path: &Path| {
            graffitty_platform::install::stable_path_with(path, Some(&foreign_local), true)
        };
        let fallback_launchers = parked_launchers_with(&fallback_recorded, true, fallback_resolve);
        assert_eq!(fallback_launchers, vec![current.join("Graffitty.exe"), unmanaged_custom]);
    }
}
