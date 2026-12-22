//! `gft self update` and `gft world install`: fetch an installer script, then
//! run it. The script, not this binary, holds the install steps.
//!
//! Graffitty has one installer, the current one on its website. It is the
//! same script a first install runs, it upgrades from every earlier version,
//! and a mistake in it is fixed for everyone by publishing it again; a script
//! frozen in each release could never be repaired. The website also says what
//! the latest version is and where its archives are stored.
//!
//! A world's installer still comes from the release tag of its repository.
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
/// A world's installer, at the root of its repository. It takes the release tag as
/// its only argument.
const WORLD_SCRIPT: &str = if cfg!(windows) { "install.ps1" } else { "install.sh" };

/// Downloadable worlds `gft world install` knows: id and repository.
const BISTRO_REPO: &str = "graffitty/bistro-world";
pub const WORLDS: &[(&str, &str)] = &[("bistro", BISTRO_REPO)];

pub fn self_update(version: Option<&str>, handoff: bool) -> Result<()> {
    let exe = dunce::canonicalize(std::env::current_exe()?)?;
    let env = self_update_env(&exe, version, handoff)?;
    let script = fetch(script_url(cfg!(windows)))?;
    if cfg!(windows) {
        // Windows locks a running gft.exe. The install script runs in its own
        // window and this process exits now, so nothing here holds the files
        // the script replaces.
        run_detached(&script, &env)?;
        println!("The installer continues in a new window");
        return Ok(());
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

pub fn world_install(id: &str, version: Option<&str>) -> Result<()> {
    let repo = WORLDS.iter().find(|(known, _)| *known == id).map(|(_, repo)| *repo).ok_or_else(|| {
        let known: Vec<_> = WORLDS.iter().map(|(id, _)| *id).collect();
        format!("unknown world {id:?}; available: {}", known.join(", "))
    })?;
    let tag = release_tag(version, repo)?;
    println!("Installing {id} {tag} from {repo}");
    let script = fetch_script(repo, &tag, WORLD_SCRIPT)?;
    install_world(&worlds_dir()?, id, &tag, &script)
}

fn worlds_dir() -> Result<PathBuf> {
    let base = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()).map(PathBuf::from)
        .or_else(|| std::env::home_dir().map(|home| home.join(".local/share")))
        .ok_or("No data directory for installed worlds")?;
    Ok(base.join("graffitty/worlds"))
}

const RECEIPT: &str = ".gft-release";

fn install_world(worlds: &Path, id: &str, tag: &str, script: &[u8]) -> Result<()> {
    std::fs::create_dir_all(worlds)?;
    let stage = tempfile::Builder::new().prefix(".gft-world-").tempdir_in(worlds)?;
    run(script, &[tag.to_owned()], &[("XDG_DATA_HOME", stage.path().as_os_str().to_owned())])?;
    let ready = stage.path().join("graffitty/worlds").join(id);
    if !ready.symlink_metadata()?.is_dir() || std::fs::read_dir(&ready)?.next().is_none() {
        return Err("World installer did not produce a world folder".into());
    }
    std::fs::write(ready.join(RECEIPT), tag)?;
    let installed = worlds.join(id);
    let old = stage.path().join("previous");
    let replacing = installed.try_exists()?;
    if replacing {
        std::fs::rename(&installed, &old)?;
    }
    if let Err(error) = std::fs::rename(&ready, &installed) {
        if replacing && std::fs::rename(&old, &installed).is_err() {
            let saved = stage.keep().join("previous");
            return Err(format!("{error}. Previous world preserved at {}", saved.display()).into());
        }
        return Err(error.into());
    }
    Ok(())
}

fn installed_tag(dir: &Path) -> Result<Option<String>> {
    use sha2::{Digest, Sha256};
    let receipt = dir.join(RECEIPT);
    if receipt.is_symlink() { return Ok(None); }
    if receipt.try_exists()? {
        return checked_tag(std::fs::read_to_string(receipt)?.trim().to_owned()).map(Some);
    }
    // The first two official releases had no receipt. Identify their
    // published packs exactly. Never infer a version from an engine or date.
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_file()
            || !matches!(entry.file_name().to_str(), Some("bistro.pck" | "bistro.json" | "LICENSE.txt" | ".DS_Store"))
        {
            return Ok(None);
        }
    }
    let pack = dir.join("bistro.pck");
    if !pack.is_file() || pack.is_symlink() { return Ok(None); }
    let mut digest = Sha256::new();
    use std::io::Read;
    let mut file = std::fs::File::open(pack)?;
    let mut buf = [0; 65536];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 { break; }
        digest.update(&buf[..n]);
    }
    let hash: String = digest.finalize().iter().map(|b| format!("{b:02x}")).collect();
    Ok(match hash.as_str() {
        "13e89208319d523833132d4cb70b959e54868e8b1811b3a4c8b114d2614b5cb4" => Some("v0.0.1".into()),
        "fb55fd2bab243ae832630c44b776e8aaa6c46f9e47e0b7445f8833ed81812f37" => Some("v0.0.2".into()),
        _ => None,
    })
}

fn newer_bistro(dir: &Path, latest: impl FnOnce() -> Result<String>) -> Result<Option<String>> {
    if !dir.is_dir() || dir.is_symlink() { return Ok(None); }
    let Some(current) = installed_tag(dir)? else {
        eprintln!("Bistro version unknown. Keeping the installed folder.");
        return Ok(None);
    };
    let tag = latest()?;
    let version = |s: &str| semver::Version::parse(s.trim_start_matches('v'));
    Ok(version(&tag)?.cmp_precedence(&version(&current)?).is_gt().then_some(tag))
}

pub fn update_worlds() -> Result<()> {
    let dir = worlds_dir()?.join("bistro");
    if let Some(tag) = newer_bistro(&dir, || release_tag(None, BISTRO_REPO))? {
        world_install("bistro", Some(&tag))?;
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
///   A Godot regression bundle (`graffitty-godot`) never updates itself.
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

/// A world's tag: `requested`, or its repository's latest release when nothing
/// (or `latest`) is requested.
fn release_tag(requested: Option<&str>, repo: &str) -> Result<String> {
    match requested {
        Some(version) if version != "latest" => requested_tag(version),
        _ => checked_tag(latest_tag(repo)?),
    }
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

fn latest_tag(repo: &str) -> Result<String> {
    let response = client()?
        .get(format!("https://api.github.com/repos/{repo}/releases/latest"))
        .header("Accept", "application/vnd.github+json")
        .send()?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Err(format!("no published release found at https://github.com/{repo}/releases").into());
    }
    let release: Value = response.error_for_status()?.json()?;
    Ok(release["tag_name"].as_str().ok_or("the latest release has no tag")?.to_string())
}

/// `path` as committed at `tag`.
fn fetch_script(repo: &str, tag: &str, path: &str) -> Result<Vec<u8>> {
    let url = format!("https://raw.githubusercontent.com/{repo}/refs/tags/{tag}/{path}");
    let response = client()?.get(&url).send()?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Err(format!("{repo} has no {path} at {tag}").into());
    }
    Ok(response.error_for_status()?.bytes()?.to_vec())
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

/// Starts the script in a console window of its own and returns at once. The
/// window deletes the script and waits for Enter, so its output stays readable.
///
/// The window leaves this command's job object when the job allows it, so
/// ending an SSH session or a scheduled task does not stop an upgrade halfway.
#[cfg(windows)]
fn run_detached(script: &[u8], env: &[(&str, OsString)]) -> Result<()> {
    use std::os::windows::process::CommandExt;
    const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
    const ACCESS_DENIED: i32 = 5;
    let path = script_file(script)?.into_temp_path().keep()?;
    let quoted = format!("'{}'", path.to_string_lossy().replace('\'', "''"));
    let wrapper = format!(
        "try {{ & {quoted} }} catch {{ Write-Host ('Update failed: ' + $_) -ForegroundColor Red }} \
         finally {{ Remove-Item -LiteralPath {quoted} -ErrorAction SilentlyContinue }}; \
         Read-Host 'Press Enter to close'"
    );
    let mut command = windows_powershell();
    command
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", &wrapper])
        .envs(env.iter().map(|(k, v)| (k, v)))
        .creation_flags(CREATE_NEW_CONSOLE | CREATE_BREAKAWAY_FROM_JOB);
    match command.spawn() {
        Err(error) if error.raw_os_error() == Some(ACCESS_DENIED) => {
            command.creation_flags(CREATE_NEW_CONSOLE).spawn()?;
        }
        started => {
            started?;
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn run_detached(_script: &[u8], _env: &[(&str, OsString)]) -> Result<()> {
    unreachable!("only Windows runs the installer detached")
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
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("bistro");
        assert_eq!(newer_bistro(&dir, || panic!()).unwrap(), None);
        std::fs::create_dir(&dir).unwrap();
        assert_eq!(newer_bistro(&dir, || panic!()).unwrap(), None);
        std::fs::write(dir.join("local-file"), "personal").unwrap();
        assert_eq!(newer_bistro(&dir, || panic!()).unwrap(), None);
        std::fs::remove_file(dir.join("local-file")).unwrap();
        std::fs::write(dir.join(RECEIPT), "v0.0.9").unwrap();
        for tag in ["v0.0.8", "v0.0.9", "v0.0.9+rebuilt", "v0.0.9-rc.1"] {
            assert_eq!(newer_bistro(&dir, || Ok(tag.into())).unwrap(), None);
        }
        assert_eq!(newer_bistro(&dir, || Ok("v0.0.10".into())).unwrap().as_deref(), Some("v0.0.10"));
    }

    #[cfg(unix)]
    #[test]
    fn staged_world_install_records_the_tag_and_survives_a_failed_update() {
        let t = tempfile::tempdir().unwrap();
        let script = br#"mkdir -p "$XDG_DATA_HOME/graffitty/worlds/bistro"
echo content > "$XDG_DATA_HOME/graffitty/worlds/bistro/asset""#;
        install_world(t.path(), "bistro", "v0.0.3", script).unwrap();
        assert!(install_world(t.path(), "bistro", "v0.0.4", b"exit 1").is_err());
        assert_eq!(installed_tag(&t.path().join("bistro")).unwrap().as_deref(), Some("v0.0.3"));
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
        assert_eq!(release_tag(Some("0.2.0"), "graffitty/bistro-world").unwrap(), "v0.2.0");
    }

    #[test]
    fn foreground_installer_can_reopen_its_script() {
        run(b"exit 0", &[], &[]).unwrap();
        assert!(run(b"exit 3", &[], &[]).is_err());
    }

    #[test]
    fn windows_powershell_does_not_inherit_powershell_7_modules() {
        let command = windows_powershell();
        assert!(command.get_envs().any(|(name, value)| name == "PSModulePath" && value.is_none()));
    }

    #[test]
    fn unknown_worlds_are_refused_before_any_download() {
        let error = world_install("nowhere", Some("v0.0.1")).unwrap_err().to_string();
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

        // Not the Graffitty release: a Godot regression bundle, another CPU,
        // or a bundle missing the app, its gft link or its metadata.
        let godot = temporary.path().join("graffitty-godot/installs");
        linux_release(&godot.join("0.0.16"), platform, "godot");
        std::os::unix::fs::symlink("0.0.16", godot.join("current")).unwrap();
        assert_eq!(linux_installation(&godot.join("0.0.16"), platform), None, "Godot never updates itself");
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
        let godot = programs.join("Graffitty Godot");
        windows_release(&godot);
        assert_eq!(found(&godot), None, "Godot regression install never self-updates");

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
