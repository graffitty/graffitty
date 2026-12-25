//! `gft self update` fetches the installer script, then runs it. The script,
//! not this binary, holds the install steps.
//!
//! Graffitty has one installer, the current one on its website. It is the
//! same script a first install runs, it upgrades from every earlier version,
//! and a mistake in it is fixed for everyone by publishing it again; a script
//! frozen in each release could never be repaired. The website also says what
//! the latest version is and where its archives are stored.
//!
//! `gft world install` runs no script. It reads the same published world.json
//! as the app's Install button and shares its installer crate.
use graffitty_world_installer::{CATALOG, Installer, Stage};
use serde_json::Value;
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

/// The current Graffitty installer.
pub(crate) fn script_url(windows: bool) -> &'static str {
    if windows { "https://graffitty.com/install.ps1" } else { "https://graffitty.com/install.sh" }
}
pub fn self_update(version: Option<&str>, handoff: bool) -> Result<()> {
    let exe = dunce::canonicalize(std::env::current_exe()?)?;
    let env = self_update_env(&exe, version, handoff)?;
    let script = fetch(script_url(cfg!(windows)))?;
    if cfg!(windows) {
        return run_apart(&script, &env, in_versioned_release(&exe));
    }
    run(&script, &[], &env)
}

/// The installer resolves the listing once and compares its archive checksum
/// to the installed receipt. A tag alone cannot identify a republished build.
/// `GRAFFITTY_HANDOFF` is always passed explicitly (`1` by default, `0` with
/// `--install-only`) so an inherited variable never triggers a surprise restart.
fn self_update_env(exe: &Path, version: Option<&str>, handoff: bool) -> Result<Vec<(&'static str, OsString)>> {
    self_update_env_with(exe, version, handoff, installation(exe))
}

fn self_update_env_with(
    exe: &Path,
    version: Option<&str>,
    handoff: bool,
    installed: Option<Vec<(&'static str, OsString)>>,
) -> Result<Vec<(&'static str, OsString)>> {
    let mut env = installed.ok_or_else(|| {
        format!(
            "this gft runs from {}, not from an installed Graffitty (a development build?). \
             gft self update replaces the installed copy; install Graffitty with its installer first",
            exe.display()
        )
    })?;
    let version = match version {
        Some(version) if version != "latest" => requested_tag(version)?,
        _ => "latest".to_owned(),
    };
    env.push(("GRAFFITTY_VERSION", version.into()));
    env.push(("GRAFFITTY_INSTALL_SKIP_IF_EXISTS", "1".into()));
    env.push(("GRAFFITTY_HANDOFF", OsString::from(if handoff { "1" } else { "0" })));
    Ok(env)
}

pub fn world_install(id: &str) -> Result<()> {
    if !CATALOG.iter().any(|entry| entry.id == id) {
        let known: Vec<_> = CATALOG.iter().map(|entry| entry.id).collect();
        return Err(format!("unknown world {id:?}; available: {}", known.join(", ")).into());
    }
    let worlds = worlds_dir()?;
    install_world(Installer::catalog_only(worlds.clone()), id)?;
    println!("Installed at {}", worlds.join(id).display());
    println!("Restart Graffitty and choose it under View > World");
    Ok(())
}

fn worlds_dir() -> Result<PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()).map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|home| home.join(".local/share")))
        .ok_or("No data directory for installed worlds")?;
    Ok(base.join("graffitty/worlds"))
}

/// Installs `id` and waits, showing progress in a terminal. Ctrl-C stops the
/// download and removes its partial files; a second one exits at once.
fn install_world(installer: Installer, id: &str) -> Result<()> {
    use std::io::{IsTerminal, Write};
    use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
    let release = installer.latest(id)?;
    println!("Installing {} {} ({} MB)", release.manifest.name, release.manifest.version, release.size / 1_000_000);
    let stopped = Arc::new(AtomicBool::new(false));
    let signal = stopped.clone();
    ctrlc::set_handler(move || {
        if signal.swap(true, Ordering::Relaxed) {
            std::process::exit(130);
        }
    })?;
    let mut err = std::io::stderr();
    let terminal = err.is_terminal();
    installer.install(id);
    loop {
        let status = installer.status(id);
        if !status.busy {
            break;
        }
        if stopped.load(Ordering::Relaxed) {
            installer.cancel(id);
        }
        if terminal {
            let step = match status.stage {
                Stage::Downloading => "Downloading",
                Stage::Verifying => "Verifying",
                Stage::Extracting => "Unpacking",
                _ => "Installing",
            };
            let percent = (status.bytes * 100).checked_div(status.total_bytes).unwrap_or(0);
            let _ = write!(err, "\r{step:<11} {percent:>3}%");
            let _ = err.flush();
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    if terminal {
        let _ = write!(err, "\r{:16}\r", "");
    }
    if let Some(error) = installer.last_error(id) {
        return Err(error.into());
    }
    // A cancelled job records no error. One that finished first is installed.
    if stopped.load(Ordering::Relaxed) && installer.installed_version(id).as_ref() != Some(&release.manifest.version) {
        return Err("cancelled".into());
    }
    Ok(())
}

/// Whether `published` is a newer release than `installed`. Build metadata
/// alone never counts.
fn newer(published: &str, installed: &str) -> Result<bool> {
    let version = semver::Version::parse;
    Ok(version(published)?.cmp_precedence(&version(installed)?).is_gt())
}

/// Updates an installed Bistro whose world.json names an older version.
pub fn update_worlds() -> Result<()> {
    let worlds = worlds_dir()?;
    let dir = worlds.join("bistro");
    if !dir.is_dir() || dir.is_symlink() {
        return Ok(());
    }
    let installer = Installer::catalog_only(worlds);
    let Some(installed) = installer.installed_version("bistro") else {
        eprintln!("Bistro version unknown. Keeping the installed folder.");
        return Ok(());
    };
    if newer(&installer.latest("bistro")?.manifest.version, &installed)? {
        install_world(installer, "bistro")?;
    }
    Ok(())
}

/// The variables that point the installer at the copy this gft belongs to, or
/// `None` when this gft is not part of an installation.
///
/// - macOS: `<folder>/Graffitty.app/Contents/Resources/graffitty/tools/gft`.
/// - Linux: `<installs>/<version>/tools/gft`, with an `<installs>/current` link.
/// - Windows: `%LOCALAPPDATA%\Programs\Graffitty\tools\gft.exe` (or the release
///   it links to), or another managed release under
///   `%USERPROFILE%\.graffitty\packages\standalone\releases\<release>\tools\gft.exe`
///   while `standalone\current` or `%LOCALAPPDATA%\Programs\Graffitty` points
///   into that releases folder.
fn installation(exe: &Path) -> Option<Vec<(&'static str, OsString)>> {
    let named = |path: &Path, name: &str| {
        path.file_name().is_some_and(|n| {
            if cfg!(windows) { n.eq_ignore_ascii_case(name) } else { n == name }
        })
    };
    let tools = exe.parent().filter(|tools| named(tools, "tools"))?;
    let root = tools.parent()?;
    if cfg!(target_os = "macos") {
        // root is Graffitty.app/Contents/Resources/graffitty.
        let app = root.ancestors().nth(3)?;
        let layout = named(root, "graffitty")
            && named(root.parent()?, "Resources")
            && named(app, "Graffitty.app")
            && app.join("Contents/MacOS/Graffitty").is_file();
        if !layout {
            return None;
        }
        return Some(vec![("GRAFFITTY_APP_DIR", app.parent()?.into())]);
    }
    if cfg!(windows) {
        let local_app_data = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()).map(PathBuf::from);
        let user_profile = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()).map(PathBuf::from);
        return windows_installation(root, local_app_data.as_deref(), user_profile.as_deref());
    }
    linux_installation(root, LINUX_PLATFORM)
}

fn same_windows_path(a: &Path, b: &Path) -> bool {
    a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
}

fn is_managed_windows_release(dir: &Path, releases: &Path) -> bool {
    dir.file_name().is_some_and(|name| !name.to_string_lossy().starts_with('.'))
        && dir.parent().is_some_and(|parent| same_windows_path(parent, releases))
        && dir.join("Graffitty.exe").is_file()
}

/// Recognizes a Windows Graffitty installation from its bundle root:
/// - Canonical match with `%LOCALAPPDATA%\Programs\Graffitty` (either the
///   stable junction to the active release or a pre-migration real directory).
/// - Any managed release directory under
///   `%USERPROFILE%\.graffitty\packages\standalone\releases\<release>`
///   (including a previous or still-running release) while the stable junction
///   or `standalone\current` points to a managed release there.
fn windows_installation(
    root: &Path,
    local_app_data: Option<&Path>,
    user_profile: Option<&Path>,
) -> Option<Vec<(&'static str, OsString)>> {
    let root = dunce::canonicalize(root).ok()?;
    if !root.join("Graffitty.exe").is_file() {
        return None;
    }
    let stable_target = local_app_data
        .map(|dir| dir.join("Programs").join("Graffitty"))
        .and_then(|path| dunce::canonicalize(path).ok());
    if stable_target.as_deref().is_some_and(|target| same_windows_path(&root, target)) {
        return Some(Vec::new());
    }
    let standalone = user_profile?.join(".graffitty").join("packages").join("standalone");
    let releases = dunce::canonicalize(standalone.join("releases")).ok()?;
    if !is_managed_windows_release(&root, &releases) {
        return None;
    }
    let current_target = dunce::canonicalize(standalone.join("current")).ok();
    let active_managed = |target: Option<&Path>| {
        target.is_some_and(|dir| is_managed_windows_release(dir, &releases))
    };
    (active_managed(stable_target.as_deref()) || active_managed(current_target.as_deref()))
        .then(Vec::new)
}

/// The `PLATFORM` line of a Linux bundle built for this CPU.
const LINUX_PLATFORM: &str = if cfg!(target_arch = "aarch64") { "linux-arm64" } else { "linux-x86_64" };

/// `root` (`<installs>/<version>`) is a Graffitty release bundle that
/// `install.sh` installed and keeps a `current` link beside.
///
/// - `gft-gui` is the app's own executable, and `gft` links to `tools/gft`.
/// - `PLATFORM` names this CPU, and `build.json` names the GPUI frontend.
/// - `current` may point at a newer version. Its replaced version keeps
///   running and can still update.
fn linux_installation(root: &Path, platform: &str) -> Option<Vec<(&'static str, OsString)>> {
    let app = std::fs::symlink_metadata(root.join("gft-gui")).ok()?;
    let link = std::fs::read_link(root.join("gft")).ok()?;
    let built: Value = serde_json::from_slice(&std::fs::read(root.join("build.json")).ok()?).ok()?;
    let release = app.is_file()
        && link == Path::new("tools/gft")
        && std::fs::read_to_string(root.join("PLATFORM")).ok()?.trim_end() == platform
        && built["frontend"] == "gpui";
    let installs = root.parent()?;
    let current = std::fs::symlink_metadata(installs.join("current")).ok()?;
    (release && current.file_type().is_symlink()).then(|| vec![("GRAFFITTY_INSTALL_DIR", installs.into())])
}

/// `requested` as a tag such as `v0.1.0`, with a leading `v` added if missing.
fn requested_tag(requested: &str) -> Result<String> {
    checked_tag(if requested.starts_with('v') { requested.to_string() } else { format!("v{requested}") })
}

fn checked_tag(tag: String) -> Result<String> {
    if !valid_tag(&tag) {
        return Err(format!("invalid release tag {tag:?} (expected e.g. v0.1.0)").into());
    }
    Ok(tag)
}

/// The bytes at `url`.
pub(crate) fn fetch(url: &str) -> Result<Vec<u8>> {
    let response = client()?.get(url).send()?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Err(format!("{url} was not found").into());
    }
    Ok(response.error_for_status()?.bytes()?.to_vec())
}

pub(crate) fn client() -> Result<reqwest::blocking::Client> {
    Ok(reqwest::blocking::Client::builder()
        .https_only(true)
        .connect_timeout(Duration::from_secs(30))
        .user_agent(concat!("gft/", env!("GRAFFITTY_VERSION")))
        .timeout(Duration::from_secs(60))
        .build()?)
}

fn script_file(script: &[u8]) -> Result<tempfile::NamedTempFile> {
    let suffix = if cfg!(windows) { ".ps1" } else { ".sh" };
    let mut file = tempfile::Builder::new().prefix("graffitty-install-").suffix(suffix).tempfile()?;
    std::io::Write::write_all(&mut file, script)?;
    Ok(file)
}

/// Windows PowerShell 5.1, the shell the installers are written for.
///
/// It must not inherit `PSModulePath` from PowerShell 7: 5.1 would then load
/// 7's copies of its built-in modules, which it cannot use, and lose commands
/// such as `Get-FileHash`. Without the variable it uses its own module paths.
fn windows_powershell() -> Command {
    let mut command = Command::new("powershell");
    command.env_remove("PSModulePath");
    command
}

fn interpreter(file: &Path) -> Command {
    if cfg!(windows) {
        let mut command = windows_powershell();
        command.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"]).arg(file);
        command
    } else {
        let mut command = Command::new("sh");
        command.arg(file);
        command
    }
}

/// Runs the script in this terminal and waits for it.
fn run(script: &[u8], args: &[String], env: &[(&str, OsString)]) -> Result<()> {
    // PowerShell must reopen the script without a writer holding the file.
    let path = script_file(script)?.into_temp_path();
    let status = interpreter(path.as_ref()).args(args).envs(env.iter().map(|(k, v)| (k, v))).status()?;
    if !status.success() {
        return Err(format!("the installer failed ({status})").into());
    }
    Ok(())
}

/// Whether this gft runs from its own release folder
/// (`releases\<release>\tools\gft.exe`). An update adds another folder, so
/// this gft may keep running. The older fixed folder is moved instead, which
/// Windows refuses while a program in it runs.
fn in_versioned_release(exe: &Path) -> bool {
    exe.ancestors().nth(3).and_then(Path::file_name).is_some_and(|name| name.eq_ignore_ascii_case("releases"))
}

/// Runs the script in a process of its own, without a window, and shows its
/// output here until it ends.
///
/// The update must outlive this terminal: it may restart the server, and
/// closing the terminal, Ctrl-C or the end of an SSH session must not stop it
/// halfway. It therefore writes to a file, which this process only reads.
/// With `follow` false this process ends at once and names that file.
#[cfg(windows)]
fn run_apart(script: &[u8], env: &[(&str, OsString)], follow: bool) -> Result<()> {
    let path = script_file(script)?.into_temp_path().keep()?;
    let (file, log) = tempfile::Builder::new().prefix("graffitty-update-").suffix(".log").append(true).tempfile()?.keep()?;
    let mut command = windows_powershell();
    command
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &wrapper(&path)])
        .envs(env.iter().map(|(k, v)| (k, v)))
        .stdin(std::process::Stdio::null())
        .stdout(file.try_clone()?)
        .stderr(file);
    if let Ok((columns, _)) = crossterm::terminal::size() {
        // The width of curl's progress bar.
        command.env("COLUMNS", columns.to_string());
    }
    let mut child = crate::live_sessions::spawn_independent(&mut command)?;
    if !follow {
        println!("The update continues in the background, because it replaces this gft. Its progress is in {}", log.display());
        return Ok(());
    }
    println!("Updating. You can close this terminal: the update continues in the background.");
    let status = show_until_exit(&mut child, &log, &mut std::io::stdout())?;
    if !status.success() {
        return Err(format!("the installer failed ({status}). Its output is in {}", log.display()).into());
    }
    let _ = std::fs::remove_file(&log);
    Ok(())
}

#[cfg(not(windows))]
fn run_apart(_script: &[u8], _env: &[(&str, OsString)], _follow: bool) -> Result<()> {
    unreachable!("only Windows runs the installer apart")
}

/// Runs and deletes the script at `path`. Its output is UTF-8 in any language
/// of Windows, and a failure ends with exit code 1.
#[cfg(windows)]
fn wrapper(path: &Path) -> String {
    let quoted = format!("'{}'", path.to_string_lossy().replace('\'', "''"));
    format!(
        "[Console]::OutputEncoding = New-Object Text.UTF8Encoding $false; $ProgressPreference = 'SilentlyContinue'; $code = 1; \
         try {{ & {quoted}; $code = 0 }} catch {{ Write-Host ('Update failed: ' + $_) }} \
         finally {{ Remove-Item -LiteralPath {quoted} -ErrorAction SilentlyContinue }}; exit $code"
    )
}

/// Copies what `child` writes to `log` into `out` until the child ends. The
/// file, unlike a pipe, never blocks the child or ends with this process.
#[cfg(any(windows, test))]
fn show_until_exit(
    child: &mut std::process::Child,
    log: &Path,
    out: &mut impl std::io::Write,
) -> std::io::Result<std::process::ExitStatus> {
    use std::io::Read;
    let mut log = std::fs::File::open(log)?;
    let mut bytes = Vec::new();
    loop {
        // Asked before reading, so the last read has everything.
        let ended = child.try_wait()?;
        log.read_to_end(&mut bytes)?;
        let text = take_text(&mut bytes, ended.is_some());
        if !text.is_empty() {
            // A closed terminal does not change how the update ends.
            let _ = out.write_all(text.as_bytes()).and_then(|()| out.flush());
        }
        if let Some(status) = ended {
            return Ok(status);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Takes the text in `bytes`, leaving a character whose end is not written
/// yet unless this is the `last` read.
#[cfg(any(windows, test))]
fn take_text(bytes: &mut Vec<u8>, last: bool) -> String {
    let mut whole = bytes.len();
    if !last {
        let cut = bytes.utf8_chunks().last().map_or(0, |chunk| chunk.invalid().len());
        let tail = &bytes[whole - cut..];
        if std::str::from_utf8(tail).is_err_and(|error| error.error_len().is_none()) {
            whole -= cut;
        }
    }
    let rest = bytes.split_off(whole);
    String::from_utf8_lossy(&std::mem::replace(bytes, rest)).into_owned()
}

/// `v` followed by `major.minor.patch` and an optional `-`, `.` or `+` suffix.
pub(crate) fn valid_tag(tag: &str) -> bool {
    let Some(rest) = tag.strip_prefix('v') else { return false };
    let core_end = rest.find(['-', '+']).unwrap_or(rest.len());
    let (core, suffix) = rest.split_at(core_end);
    let mut parts = core.splitn(4, '.');
    let numbers = (0..3).all(|_| parts.next().is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())));
    let extra = parts.next();
    let suffix_ok = |s: &str| s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-.+".contains(&b));
    numbers
        && extra.is_none_or(|e| !e.is_empty() && suffix_ok(e))
        && (suffix.is_empty() || (suffix.len() > 1 && suffix_ok(suffix)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_newer_release_updates_an_installed_bistro() {
        for published in ["0.0.8", "0.0.9", "0.0.9+rebuilt", "0.0.9-rc.1"] {
            assert!(!newer(published, "0.0.9").unwrap(), "{published}");
        }
        assert!(newer("0.0.10", "0.0.9").unwrap());
    }

    #[test]
    fn release_tags_are_versions_only() {
        for tag in ["v0.1.0", "v12.0.3", "v0.2.0-rc.1", "v1.0.0+build.5", "v1.2.3.4"] {
            assert!(valid_tag(tag), "{tag}");
        }
        for tag in ["0.1.0", "v0.1", "v0.1.0-", "va.b.c", "v0.1.0/../main", "original-assets", "v0.1.0 x"] {
            assert!(!valid_tag(tag), "{tag}");
        }
    }

    #[test]
    fn a_requested_version_gets_its_v() {
        assert_eq!(requested_tag("0.2.0").unwrap(), "v0.2.0");
        assert_eq!(requested_tag("v0.2.0").unwrap(), "v0.2.0");
        assert!(requested_tag("main").is_err());
    }

    #[test]
    fn foreground_installer_can_reopen_its_script() {
        run(b"exit 0", &[], &[]).unwrap();
        assert!(run(b"exit 3", &[], &[]).is_err());
    }

    #[test]
    fn progress_waits_for_whole_characters() {
        let mut bytes = "50% \u{c124}".as_bytes().to_vec();
        let end = bytes.pop().unwrap();
        assert_eq!(take_text(&mut bytes, false), "50% ");
        bytes.push(end);
        assert_eq!(take_text(&mut bytes, false), "\u{c124}");
        // Bytes that can never become text do not hold up the rest.
        bytes.extend(b"a\xff");
        assert_eq!(take_text(&mut bytes, false), "a\u{fffd}");
        bytes.push(0xec);
        assert_eq!(take_text(&mut bytes, true), "\u{fffd}");
        assert!(bytes.is_empty());
    }

    #[test]
    #[cfg(unix)]
    fn output_shows_while_the_installer_runs() {
        /// Notes when each piece of output arrived.
        struct Seen(Vec<(std::time::Instant, String)>);
        impl std::io::Write for Seen {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.push((std::time::Instant::now(), String::from_utf8(bytes.to_vec()).unwrap()));
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
        }
        let (file, log) = tempfile::Builder::new().append(true).tempfile().unwrap().into_parts();
        let mut child = Command::new("sh")
            .args(["-c", "echo one; sleep 1; echo two >&2; exit 3"])
            .stdout(file.try_clone().unwrap()).stderr(file).spawn().unwrap();
        let mut seen = Seen(Vec::new());
        let status = show_until_exit(&mut child, &log, &mut seen).unwrap();
        assert_eq!(status.code(), Some(3));
        assert_eq!(seen.0.iter().map(|(_, text)| text.as_str()).collect::<String>(), "one\ntwo\n");
        assert!(seen.0.last().unwrap().0 - seen.0[0].0 > Duration::from_millis(500), "Both arrived only at the end");
    }

    /// The real process: hidden, in UTF-8 on any Windows, with its exit code.
    #[test]
    #[cfg(windows)]
    fn a_hidden_installer_reports_text_errors_and_failure() {
        let run = |script: &str| {
            let path = script_file(script.as_bytes()).unwrap().into_temp_path().keep().unwrap();
            let (file, log) = tempfile::Builder::new().append(true).tempfile().unwrap().into_parts();
            let mut command = windows_powershell();
            command.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &wrapper(&path)])
                .stdin(std::process::Stdio::null()).stdout(file.try_clone().unwrap()).stderr(file);
            let mut child = crate::live_sessions::spawn_independent(&mut command).unwrap();
            let mut out = Vec::new();
            let status = show_until_exit(&mut child, &log, &mut out).unwrap();
            assert!(!path.exists(), "The script is deleted");
            (status.code(), String::from_utf8(out).unwrap())
        };
        let (code, out) = run("$ErrorActionPreference = 'Stop'\nWrite-Host ([char]0xC124 + 'one')\n& cmd /c 'echo two 1>&2'\nWrite-Host three");
        assert_eq!(code, Some(0), "{out}");
        let lines: Vec<_> = out.lines().map(str::trim).collect();
        assert_eq!(lines, ["\u{c124}one", "two", "three"]);
        let (code, out) = run("throw ([char]0xC124 + ' broke')");
        assert_eq!(code, Some(1));
        assert_eq!(out.trim(), "Update failed: \u{c124} broke");
        // Another program's error text, in the language of this Windows.
        let (code, out) = run("[IO.File]::OpenRead('C:\\no such file')");
        assert_eq!(code, Some(1));
        assert!(out.contains("no such file") && !out.contains('\u{fffd}'), "{out}");
    }

    #[test]
    fn only_a_versioned_release_may_run_through_its_update() {
        let gft = |folder: &str| Path::new(folder).join("tools").join("gft.exe");
        assert!(in_versioned_release(&gft("packages/standalone/releases/v0.0.18-aaa")));
        assert!(!in_versioned_release(&gft("AppData/Local/Programs/Graffitty")));
    }

    #[test]
    fn windows_powershell_does_not_inherit_powershell_7_modules() {
        let command = windows_powershell();
        assert!(command.get_envs().any(|(name, value)| name == "PSModulePath" && value.is_none()));
    }

    #[test]
    fn unknown_worlds_are_refused_before_any_download() {
        let error = world_install("nowhere").unwrap_err().to_string();
        assert!(error.contains("available: bistro"), "{error}");
    }

    /// A Linux bundle as `prepare_bundle.py` stages it for `frontend`.
    #[cfg(unix)]
    fn linux_release(root: &Path, platform: &str, frontend: &str) {
        std::fs::create_dir_all(root.join("tools")).unwrap();
        std::fs::write(root.join("tools/gft"), "").unwrap();
        std::fs::write(root.join("gft-gui"), "").unwrap();
        if frontend == "gpui" {
            std::os::unix::fs::symlink("tools/gft", root.join("gft")).unwrap();
        }
        std::fs::write(root.join("PLATFORM"), format!("{platform}\n")).unwrap();
        std::fs::write(root.join("build.json"), serde_json::json!({"frontend": frontend}).to_string()).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn only_a_gpui_release_under_a_current_link_updates_itself_on_linux() {
        let temporary = tempfile::tempdir().unwrap();
        let installs = temporary.path().join("installs");
        let platform = "linux-x86_64";
        let found = |version: &str| linux_installation(&installs.join(version), platform);
        let expected = Some(vec![("GRAFFITTY_INSTALL_DIR", installs.clone().into_os_string())]);
        linux_release(&installs.join("0.0.16"), platform, "gpui");
        assert_eq!(found("0.0.16"), None, "install.sh has not made it current");
        std::os::unix::fs::symlink("0.0.16", installs.join("current")).unwrap();
        assert_eq!(found("0.0.16"), expected);

        // An upgrade advanced `current`; the replaced version can still update.
        linux_release(&installs.join("0.0.17"), platform, "gpui");
        std::fs::remove_file(installs.join("current")).unwrap();
        std::os::unix::fs::symlink("0.0.17", installs.join("current")).unwrap();
        assert_eq!(found("0.0.16"), expected);
        assert_eq!(found("0.0.17"), expected);

        // Not the Graffitty release: another app, another CPU, or a bundle
        // missing the app, its gft link or its metadata.
        let other = temporary.path().join("other/installs");
        linux_release(&other.join("0.0.16"), platform, "other");
        std::os::unix::fs::symlink("0.0.16", other.join("current")).unwrap();
        assert_eq!(linux_installation(&other.join("0.0.16"), platform), None, "another app");
        assert_eq!(linux_installation(&installs.join("0.0.16"), "linux-arm64"), None, "another CPU");
        let broken: [(&str, fn(&Path)); 6] = [
            ("no app", |root| std::fs::remove_file(root.join("gft-gui")).unwrap()),
            ("an app link", |root| {
                std::fs::remove_file(root.join("gft-gui")).unwrap();
                std::os::unix::fs::symlink("tools/gft", root.join("gft-gui")).unwrap();
            }),
            ("a gft copy", |root| {
                std::fs::remove_file(root.join("gft")).unwrap();
                std::fs::write(root.join("gft"), "").unwrap();
            }),
            ("gft linked elsewhere", |root| {
                std::fs::remove_file(root.join("gft")).unwrap();
                std::os::unix::fs::symlink("gft-gui", root.join("gft")).unwrap();
            }),
            ("no PLATFORM", |root| std::fs::remove_file(root.join("PLATFORM")).unwrap()),
            ("no frontend", |root| std::fs::write(root.join("build.json"), "{}").unwrap()),
        ];
        for (index, (what, damage)) in broken.into_iter().enumerate() {
            let version = format!("0.1.{index}");
            linux_release(&installs.join(&version), platform, "gpui");
            assert_eq!(found(&version), expected, "{what}: intact first");
            damage(&installs.join(&version));
            assert_eq!(found(&version), None, "{what}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn only_an_installed_gft_updates_itself() {
        let root = tempfile::tempdir().unwrap();
        let root = dunce::canonicalize(root.path()).unwrap();
        // A development build is never an installation.
        std::fs::create_dir_all(root.join("target/debug")).unwrap();
        assert!(installation(&root.join("target/debug/gft")).is_none());
        let exe = if cfg!(target_os = "macos") {
            let app = root.join("Apps/Graffitty.app");
            std::fs::create_dir_all(app.join("Contents/Resources/graffitty/tools")).unwrap();
            std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
            std::fs::write(app.join("Contents/MacOS/Graffitty"), "").unwrap();
            let env = installation(&app.join("Contents/Resources/graffitty/tools/gft")).unwrap();
            assert_eq!(env, vec![("GRAFFITTY_APP_DIR", root.join("Apps").into())]);
            app.join("Contents/Resources/graffitty/tools/gft")
        } else {
            let installs = root.join("installs");
            linux_release(&installs.join("0.1.0"), LINUX_PLATFORM, "gpui");
            assert!(installation(&installs.join("0.1.0/tools/gft")).is_none());
            std::os::unix::fs::symlink("0.1.0", installs.join("current")).unwrap();
            let env = installation(&installs.join("0.1.0/tools/gft")).unwrap();
            assert_eq!(env, vec![("GRAFFITTY_INSTALL_DIR", installs.clone().into_os_string())]);
            installs.join("0.1.0/tools/gft")
        };
        // A fixed tag: development builds have no release-format version.
        for (requested, expected) in [(Some("v0.1.0"), "v0.1.0"), (None, "latest")] {
            for (handoff, expected_handoff) in [(false, "0"), (true, "1")] {
                let env = self_update_env(&exe, requested, handoff).unwrap();
                assert!(env.contains(&("GRAFFITTY_VERSION", expected.into())));
                assert!(env.contains(&("GRAFFITTY_INSTALL_SKIP_IF_EXISTS", "1".into())));
                assert!(env.contains(&("GRAFFITTY_HANDOFF", expected_handoff.into())));
            }
        }
    }

    #[test]
    fn self_update_env_sets_handoff_explicitly() {
        let exe = Path::new("/installed/tools/gft");
        for (handoff, expected) in [(false, "0"), (true, "1")] {
            let env = self_update_env_with(exe, Some("0.2.0"), handoff, Some(Vec::new())).unwrap();
            assert_eq!(
                env,
                vec![
                    ("GRAFFITTY_VERSION", OsString::from("v0.2.0")),
                    ("GRAFFITTY_INSTALL_SKIP_IF_EXISTS", OsString::from("1")),
                    ("GRAFFITTY_HANDOFF", OsString::from(expected)),
                ]
            );
        }
        assert!(self_update_env_with(exe, None, false, None).is_err());
    }

    fn windows_release(root: &Path) {
        std::fs::create_dir_all(root.join("tools")).unwrap();
        std::fs::write(root.join("Graffitty.exe"), "").unwrap();
        std::fs::write(root.join("tools").join("gft.exe"), "").unwrap();
    }

    fn link_dir(target: &Path, link: &Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, link).unwrap();
        #[cfg(windows)]
        {
            let output = Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(link)
                .arg(target)
                .output()
                .unwrap();
            assert!(output.status.success(), "mklink /J failed for {}", link.display());
        }
    }

    fn remove_dir_link(link: &Path) {
        #[cfg(unix)]
        std::fs::remove_file(link).unwrap();
        #[cfg(windows)]
        std::fs::remove_dir(link).unwrap();
    }

    #[test]
    fn windows_standalone_and_legacy_installations_are_detected() {
        let temporary = tempfile::tempdir().unwrap();
        let local = temporary.path().join("LocalAppData");
        let profile = temporary.path().join("UserProfile");
        let programs = local.join("Programs");
        let stable = programs.join("Graffitty");
        let standalone = profile.join(".graffitty").join("packages").join("standalone");
        let releases = standalone.join("releases");
        let current = standalone.join("current");
        std::fs::create_dir_all(&programs).unwrap();
        std::fs::create_dir_all(&releases).unwrap();

        let found = |root: &Path| windows_installation(root, Some(&local), Some(&profile));

        // Unlinked release under standalone\releases is not an active install yet.
        let r1 = releases.join("0.0.16-aaa");
        windows_release(&r1);
        assert_eq!(found(&r1), None, "no stable or current junction yet");

        // Pre-migration real directory at %LOCALAPPDATA%\Programs\Graffitty still updates.
        windows_release(&stable);
        assert_eq!(found(&stable), Some(Vec::new()));
        assert_eq!(found(&r1), None, "unlinked standalone release stays rejected when stable is a legacy dir");
        std::fs::remove_dir_all(&stable).unwrap();

        // Active standalone install: both junctions point to the active release.
        let r2 = releases.join("0.0.17-bbb");
        let migrated_prev = releases.join("previous-20261221");
        windows_release(&r2);
        windows_release(&migrated_prev);
        link_dir(&r2, &current);
        link_dir(&r2, &stable);

        // Active release works via canonical release path and via either junction.
        assert_eq!(found(&r2), Some(Vec::new()));
        assert_eq!(found(&stable), Some(Vec::new()));
        assert_eq!(found(&current), Some(Vec::new()));

        // Previous and migrated releases under standalone\releases still update.
        assert_eq!(found(&r1), Some(Vec::new()));
        assert_eq!(found(&migrated_prev), Some(Vec::new()));

        // Works when only one of the two junctions is intact (repair case).
        remove_dir_link(&current);
        assert_eq!(found(&r1), Some(Vec::new()));
        link_dir(&r2, &current);
        remove_dir_link(&stable);
        assert_eq!(found(&r1), Some(Vec::new()));
        link_dir(&r2, &stable);

        // Reject non-install locations, hidden staging dirs, nested dirs, and incomplete bundles.
        let other = programs.join("Other App");
        windows_release(&other);
        assert_eq!(found(&other), None, "an install outside the managed releases never self-updates");

        let dev = temporary.path().join("target").join("debug");
        windows_release(&dev);
        assert_eq!(found(&dev), None, "development build never self-updates");

        let staging = releases.join(".staging-tmp");
        windows_release(&staging);
        assert_eq!(found(&staging), None, "hidden staging dir is not a release");

        let nested = r1.join("nested");
        windows_release(&nested);
        assert_eq!(found(&nested), None, "nested dir is not a release");

        let incomplete = releases.join("0.0.18-ccc");
        std::fs::create_dir_all(incomplete.join("tools")).unwrap();
        assert_eq!(found(&incomplete), None, "release missing Graffitty.exe is rejected");

        // Removing both junctions deactivates standalone detection.
        remove_dir_link(&current);
        remove_dir_link(&stable);
        assert_eq!(found(&r2), None);
        assert_eq!(found(&r1), None);
    }
}
