//! Command-line launch options: SpawnPreferences.options,
//! SharedWorkspace._ready and paths.launch_directory.
use graffitty_client_core::server::AttachOptions;
use serde_json::{Map, Value, json};
use std::path::{Component, Path, PathBuf};

/// This process's arguments after the program name.
pub(crate) fn args() -> Vec<String> {
    std::env::args().skip(1).collect()
}

/// Whether this is a packaged app: an executable inside a macOS `.app`
/// bundle or outside a cargo `target` tree.
pub(crate) fn packaged() -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    if exe.ancestors().any(|dir| dir.extension().is_some_and(|ext| ext == "app")) {
        return true;
    }
    !exe.ancestors().any(|dir| dir.file_name().is_some_and(|name| name == "target"))
}

/// paths.launch_directory: `GRAFFITTY_INITIAL_PWD`, a packaged app's home,
/// else the current directory.
pub(crate) fn launch_directory() -> PathBuf {
    if let Some(initial) = std::env::var_os("GRAFFITTY_INITIAL_PWD").filter(|v| !v.is_empty()) {
        return initial.into();
    }
    if packaged() && let Some(home) = crate::commands::home_dir() {
        return home;
    }
    std::env::current_dir().unwrap_or_default()
}

/// LaunchServices starts macOS Finder/Dock apps with a system-only `PATH`.
/// Append standard user and Homebrew bin directories when missing while
/// preserving any existing CLI `PATH` priority (matching `apps/cli/src/main.rs`).
#[cfg(any(target_os = "macos", test))]
fn augmented_macos_path(
    current: Option<&std::ffi::OsStr>,
    home: Option<&Path>,
) -> Option<std::ffi::OsString> {
    let mut paths: Vec<PathBuf> = match current {
        Some(value) if !value.is_empty() => std::env::split_paths(value).collect(),
        _ => Vec::new(),
    };
    let home_bin = home
        .filter(|dir| !dir.as_os_str().is_empty())
        .map(|dir| dir.join(".local/bin"));
    let mut changed = false;
    for dir in home_bin
        .into_iter()
        .chain([PathBuf::from("/opt/homebrew/bin"), PathBuf::from("/usr/local/bin")])
    {
        if !paths.contains(&dir) {
            paths.push(dir);
            changed = true;
        }
    }
    changed.then(|| std::env::join_paths(paths).ok()).flatten()
}

/// Augment `PATH` for packaged macOS launches before spawning threads or the
/// local session server. Must be called at startup while single-threaded.
#[cfg(target_os = "macos")]
pub(crate) fn ensure_macos_packaged_path() {
    if !packaged() {
        return;
    }
    let current = std::env::var_os("PATH");
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if let Some(path) = augmented_macos_path(current.as_deref(), home.as_deref()) {
        // SAFETY: Called at the top of `main` before any threads are spawned.
        unsafe { std::env::set_var("PATH", path) };
    }
}

fn expand_home(path: &str) -> PathBuf {
    match (path.strip_prefix('~'), crate::commands::home_dir()) {
        (Some(""), Some(home)) => home,
        (Some(rest), Some(home)) if rest.starts_with('/') || (cfg!(windows) && rest.starts_with('\\')) => {
            home.join(&rest[1..])
        }
        _ => path.into(),
    }
}

/// String.simplify_path for an absolute path.
fn simplify(path: &Path) -> PathBuf {
    let mut result = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                result.pop();
            }
            other => result.push(other),
        }
    }
    result
}

/// SpawnPreferences.options: `--shell=` (not a login shell), `--cwd=`,
/// `--cwd <dir>`, `--working-directory=`, `--storage=`, `--apc=`; the cwd
/// targets the local server, defaults to the host launch directory, and
/// resolves to a native host path.
pub(crate) fn spawn_options(args: &[String], launch_directory: &Path) -> Map<String, Value> {
    let mut result = Map::new();
    let mut cwd = None;
    for (i, arg) in args.iter().enumerate() {
        if let Some(shell) = arg.strip_prefix("--shell=") {
            result.insert("shell".into(), json!(shell));
            result.insert("login".into(), json!(false));
        } else if let Some(dir) = arg.strip_prefix("--cwd=").or_else(|| arg.strip_prefix("--working-directory=")) {
            cwd = Some(dir.to_owned());
        } else if arg == "--cwd" && let Some(dir) = args.get(i + 1) {
            cwd = Some(dir.clone());
        } else if let Some(mb) = arg.strip_prefix("--storage=") {
            result.insert("kitty_image_storage_mb".into(), json!(mb.parse::<i64>().unwrap_or(0)));
        } else if let Some(mib) = arg.strip_prefix("--apc=") {
            result.insert("kitty_image_transmission_mib".into(), json!(mib.parse::<i64>().unwrap_or(0)));
        }
    }
    let cwd = match cwd {
        Some(dir) => {
            let dir = expand_home(&dir);
            if dir.is_absolute() { simplify(&dir) } else { simplify(&launch_directory.join(dir)) }
        }
        None => launch_directory.to_owned(),
    };
    result.insert("cwd".into(), json!(cwd));
    result
}

/// An attach-only launch must never fall through to a new or last-used session.
pub(crate) fn validate_attach(args: &[String]) -> anyhow::Result<()> {
    if args.iter().any(|arg| arg == "--attach-session") {
        anyhow::ensure!(requested_workspace(args).is_some(), "--attach-session requires --workspace");
    }
    Ok(())
}

/// SharedWorkspace._ready: which session a window attaches to and how it
/// creates one. `first` is the app's first window; later windows (and
/// `--new-session`) start a fresh session.
pub(crate) fn attach_options(args: &[String], launch_directory: &Path, first: bool, options: &mut AttachOptions) {
    let has = |flag: &str| args.iter().any(|arg| arg == flag);
    options.workspace = "main".into();
    options.capabilities.insert("spawn".into(), Value::Object(spawn_options(args, launch_directory)));
    let mut new_session = true;
    if let Some(workspace) = requested_workspace(args) {
        options.workspace = workspace;
        new_session = false;
    }
    if has("--attach-session") {
        options.capabilities.insert("require_workspace".into(), json!(true));
    }
    // The first window reuses the session a frontend showed last, else the
    // oldest, else starts one.
    if first && new_session && !has("--new-session") {
        options.workspace.clear();
        new_session = false;
        options.capabilities.insert("workspace_fallback".into(), json!(true));
    }
    if new_session {
        options.capabilities.insert("new_session".into(), json!(true));
    }
}

/// Value of `--workspace=<name>` or `--workspace <name>` in launch args.
pub(super) fn requested_workspace(args: &[String]) -> Option<String> {
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if let Some(name) = arg.strip_prefix("--workspace=") {
            if !name.is_empty() {
                return Some(name.to_owned());
            }
        } else if arg == "--workspace"
            && let Some(name) = iter.next()
            && !name.is_empty() && !name.starts_with("--")
        {
            return Some(name.clone());
        }
    }
    None
}

/// The prepared checkpoint `--restore-checkpoint=` names.
pub(crate) fn restore_checkpoint(args: &[String]) -> Option<PathBuf> {
    args.iter().find_map(|arg| arg.strip_prefix("--restore-checkpoint=")).map(PathBuf::from)
}

/// `--session-connection=`: another server's descriptor.
pub(crate) fn session_connection(args: &[String]) -> Option<PathBuf> {
    args.iter().find_map(|arg| arg.strip_prefix("--session-connection=")).map(PathBuf::from)
}

/// Startup world selection override (`SharedWorkspace._ready`): `--plugin=<world>`
/// or `--no-plugin` (last flag wins).
#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub(crate) enum PluginOverride {
    /// `--plugin=<world>`: override the startup world (with leading `~` expanded).
    World(String),
    /// `--no-plugin`: suppress any configured world plugin (`startup_world = ""`).
    Disable,
}

/// Startup CLI options parsed from `args` (`TerminalWorld._ready` and
/// `SharedWorkspace._ready`).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Launch {
    pub backdrop: crate::backdrop::Backdrop,
    pub recording: bool,
    pub no_focus_skip: bool,
    no_tabfx: bool,
    render_scale: Option<f32>,
    motion_render_scale: Option<f32>,
    /// `--no-fx`: disable decorative effects for this launch.
    pub no_fx: bool,
    /// `--plugin=<world>` / `--no-plugin`: startup world override.
    pub plugin: Option<PluginOverride>,
}

impl Launch {
    /// Parse the overrides for one window. Only finite scales are meaningful.
    pub(crate) fn parse(args: &[String]) -> Self {
        let mut options = Self { backdrop: crate::backdrop::parse(args), ..Self::default() };
        let scale = |s: &str| s.parse::<f32>().ok().filter(|v| v.is_finite()).map(|v| v.clamp(0.25, 1.));
        for arg in args {
            if arg == "--no-tabfx" {
                options.no_tabfx = true;
            } else if arg == "--no-focus-skip" {
                options.no_focus_skip = true;
            } else if let Some(value) = arg.strip_prefix("--render-scale=") {
                options.render_scale = scale(value).or(options.render_scale);
            } else if let Some(value) = arg.strip_prefix("--motion-render-scale=") {
                options.motion_render_scale = scale(value).or(options.motion_render_scale);
            } else if arg == "--no-fx" {
                options.no_fx = true;
            } else if let Some(world) = arg.strip_prefix("--plugin=") {
                let expanded = expand_home(world).to_string_lossy().into_owned();
                options.plugin = Some(PluginOverride::World(expanded));
            } else if arg == "--no-plugin" {
                options.plugin = Some(PluginOverride::Disable);
            }
        }
        options
    }

    pub(super) fn tab_effect(&self, configured: crate::tab_transition::Mode) -> crate::tab_transition::Mode {
        if self.no_tabfx { crate::tab_transition::Mode::None } else { configured }
    }

    pub(super) fn scales(&self, still: f32, motion: f32) -> (f32, f32) {
        let still = self.render_scale.unwrap_or(still);
        (still, self.motion_render_scale.unwrap_or(motion).min(still))
    }

    /// This window's settings: `base` with `--no-fx` and `--plugin=` /
    /// `--no-plugin` applied. `base` stays as configured, so one window's
    /// flags never reach the next (SharedWorkspace._ready per `launch_args`).
    pub(crate) fn window_settings(
        &self,
        base: &graffitty_client_config::config::Resolved,
    ) -> graffitty_client_config::config::Resolved {
        let mut settings = base.clone();
        if self.no_fx {
            settings.settings.effects.get_or_insert_default().profile = Some("off".into());
        }
        if let Some(world) = self.startup_world() {
            settings.settings.world.get_or_insert_default().path = Some(world.to_owned());
            // The named world wins over the power world for this window.
            if let Some(power) = settings.settings.power.as_mut() {
                power.enabled = Some(false);
            }
        }
        settings
    }

    /// Resolved startup world override: `Some("")` for `--no-plugin`,
    /// `Some(world)` for `--plugin=<world>`, `None` when unspecified.
    #[allow(dead_code)]
    pub(crate) fn startup_world(&self) -> Option<&str> {
        match &self.plugin {
            Some(PluginOverride::World(world)) => Some(world.as_str()),
            Some(PluginOverride::Disable) => Some(""),
            None => None,
        }
    }
}

/// `--no-fx`: whether decorative effects were disabled on the command line.
#[allow(dead_code)]
pub(crate) fn no_fx(args: &[String]) -> bool {
    Launch::parse(args).no_fx
}

/// `--plugin=<world>` / `--no-plugin`: startup world override, if any.
#[allow(dead_code)]
pub(crate) fn plugin(args: &[String]) -> Option<PluginOverride> {
    Launch::parse(args).plugin
}

/// UserConfig.validate_startup: checks regex patterns and referenced font/mod
/// files on disk so `--check-config` and desktop startup fail with exit code 2.
pub(crate) fn validate_startup(resolved: &graffitty_client_config::config::Resolved) -> Result<(), String> {
    if let Some(terminal) = resolved.settings.terminal.as_ref() {
        for path in [
            terminal.font_regular_path.as_deref(),
            terminal.font_bold_path.as_deref(),
            terminal.font_italic_path.as_deref(),
            terminal.font_bold_italic_path.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            let trimmed = path.trim();
            if !trimmed.is_empty() && !std::path::Path::new(trimmed).is_file() {
                return Err(format!("font file does not exist: {trimmed}"));
            }
        }
        for pattern in terminal.hyperlink_patterns.iter().flatten() {
            fancy_regex::Regex::new(pattern)
                .map_err(|e| format!("Invalid terminal.hyperlink_patterns regex {pattern:?}: {e}"))?;
        }
        for pattern in terminal.quick_select_patterns.iter().flatten() {
            fancy_regex::Regex::new(pattern)
                .map_err(|e| format!("Invalid terminal.quick_select_patterns regex {pattern:?}: {e}"))?;
        }
    }
    for (name, spec) in &resolved.mods {
        if spec.enabled == Some(false) {
            continue;
        }
        if let Some(entry) = spec.entry.as_deref().map(str::trim).filter(|s| !s.is_empty())
            && !entry.starts_with("res://")
            && !std::path::Path::new(entry).is_file()
        {
            return Err(format!("mod entry does not exist: {name} ({entry})"));
        }
    }
    Ok(())
}

/// `--check-config`'s report.
pub(crate) fn config_report(settings: &graffitty_client_config::config::Settings) -> Value {
    let terminal = settings.terminal.as_ref();
    let window = settings.window.as_ref();
    let regular = terminal.and_then(|t| t.font_regular_path.clone()).unwrap_or_default();
    let font_paths: Vec<String> = if regular.is_empty() {
        vec![]
    } else {
        let path = |p: Option<&String>| p.cloned().unwrap_or_default();
        vec![
            regular,
            path(terminal.and_then(|t| t.font_bold_path.as_ref())),
            path(terminal.and_then(|t| t.font_italic_path.as_ref())),
            path(terminal.and_then(|t| t.font_bold_italic_path.as_ref())),
        ]
    };
    json!({
        "valid": true,
        "font_size": terminal.and_then(|t| t.font_size).unwrap_or(16),
        "font_paths": font_paths,
        "max_fps": window.and_then(|w| w.max_fps).unwrap_or(120),
        "inactive_max_fps": window.and_then(|w| w.inactive_max_fps).unwrap_or(30),
    })
}

/// TerminalHost._ready: `--chromium` opens a Chromium pane in the first
/// window, once it shows a pane to own it (up to 30 s).
pub(crate) fn open_chromium(handle: gpui::WindowHandle<crate::Desktop>, cx: &mut gpui::App) {
    cx.spawn(async move |cx| {
        for _ in 0..300 {
            cx.background_executor().timer(std::time::Duration::from_millis(100)).await;
            let opened = handle.update(cx, |ui, _, cx| {
                if ui.pane.is_none() || ui.tab.is_none() {
                    return false;
                }
                let result = ui.create_chromium(None, None);
                ui.result(result, cx);
                true
            });
            if opened.unwrap_or(true) {
                return;
            }
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(|s| s.to_string()).collect()
    }

    /// A configuration with a power world, so `--plugin=` must turn it off.
    fn configured() -> graffitty_client_config::config::Resolved {
        use graffitty_client_config::{bindings::Platform, config::{PowerSection, resolve_documents}};
        let mut base = resolve_documents(vec![], Platform::Macos).unwrap();
        base.settings.power = Some(PowerSection { enabled: Some(true), ..Default::default() });
        base
    }

    fn world(settings: &graffitty_client_config::config::Resolved) -> Option<&str> {
        settings.settings.world.as_ref()?.path.as_deref()
    }

    fn profile(settings: &graffitty_client_config::config::Resolved) -> Option<&str> {
        settings.settings.effects.as_ref()?.profile.as_deref()
    }

    /// Each window applies only its own flags; the configuration is never changed.
    #[test]
    fn window_flags_apply_to_their_own_window_only() {
        let base = configured();
        let plain = Launch::parse(&[]).window_settings(&base);
        assert_eq!((world(&plain), profile(&plain)), (world(&base), profile(&base)));
        assert_eq!(plain.settings.power, base.settings.power);

        let named = Launch::parse(&strings(&["--plugin=/worlds/garden"])).window_settings(&base);
        assert_eq!(world(&named), Some("/worlds/garden"));
        assert_eq!(named.settings.power.as_ref().and_then(|p| p.enabled), Some(false), "the named world wins over power");

        let none = Launch::parse(&strings(&["--no-plugin"])).window_settings(&base);
        assert_eq!(world(&none), Some(""));

        let quiet = Launch::parse(&strings(&["--no-fx"])).window_settings(&base);
        assert_eq!(profile(&quiet), Some("off"));
        assert_eq!(world(&quiet), world(&base), "--no-fx leaves the world");

        // The first window's flags never reach the configuration later windows use.
        assert_eq!(world(&base), configured().settings.world.as_ref().and_then(|w| w.path.as_deref()));
        assert_eq!(profile(&base), profile(&configured()));
        assert_eq!(base.settings.power.as_ref().and_then(|p| p.enabled), Some(true));
    }

    /// Without a power section `--plugin=` adds none.
    #[test]
    fn a_named_world_adds_no_power_section() {
        use graffitty_client_config::{bindings::Platform, config::resolve_documents};
        let mut base = resolve_documents(vec![], Platform::Macos).unwrap();
        base.settings.power = None;
        let named = Launch::parse(&strings(&["--plugin=/worlds/garden"])).window_settings(&base);
        assert_eq!(named.settings.power, None);
    }

    #[test]
    fn spawn_options_follow_spawn_preferences() {
        #[cfg(windows)]
        let (here, other, explicit, unsimplified) = (
            Path::new(r"C:\work\project"),
            r"C:\work\other",
            r"C:\tmp\x",
            "C:/tmp/sub/../x",
        );
        #[cfg(not(windows))]
        let (here, other, explicit, unsimplified) = (
            Path::new("/work/project"),
            "/work/other",
            "/tmp/x",
            "/tmp/sub/../x",
        );
        let options = spawn_options(&strings(&["--shell=/bin/zsh", "--cwd", "../other", "--storage=64", "--apc=8"]), here);
        assert_eq!(options["shell"], "/bin/zsh");
        assert_eq!(options["login"], false);
        assert_eq!(options["cwd"], other);
        assert_eq!(options["kitty_image_storage_mb"], 64);
        assert_eq!(options["kitty_image_transmission_mib"], 8);
        assert_eq!(spawn_options(&[], here)["cwd"], here.to_str().unwrap());
        assert_eq!(spawn_options(&[format!("--working-directory={explicit}")], here)["cwd"], explicit);
        assert_eq!(spawn_options(&[format!("--working-directory={unsimplified}")], here)["cwd"], explicit);
        #[cfg(windows)]
        {
            assert_eq!(spawn_options(&strings(&["--cwd", r"..\other"]), here)["cwd"], other);
            assert_eq!(spawn_options(&strings(&["--working-directory=/tmp/x"]), here)["cwd"], explicit);
        }
        assert!(!spawn_options(&[], here).contains_key("shell"));
        assert_eq!(
            Value::Object(spawn_options(&[], here)),
            json!({"cwd": here.to_str().unwrap()}),
            "no frontend shell, login, or image limit defaults are sent"
        );
        let explicit_override = spawn_options(&strings(&["--shell=/bin/sh", "--apc=12", "--cwd=subdir"]), here);
        assert_eq!(explicit_override["shell"], "/bin/sh");
        assert_eq!(explicit_override["login"], false);
        assert_eq!(explicit_override["kitty_image_transmission_mib"], 12);
        assert_eq!(explicit_override["cwd"], here.join("subdir").to_str().unwrap());
        assert!(!explicit_override.contains_key("kitty_image_storage_mb"));
    }

    #[test]
    fn launch_directory_prefers_initial_pwd_and_falls_back_nonempty() {
        const CASE_VAR: &str = "GRAFFITTY_LAUNCH_DIR_CASE";
        #[cfg(windows)]
        let launched = r"C:\launched\here";
        #[cfg(not(windows))]
        let launched = "/launched/here";

        if let Ok(case) = std::env::var(CASE_VAR) {
            match case.as_str() {
                "set" => {
                    let initial = launch_directory();
                    assert_eq!(initial, PathBuf::from(launched));
                    assert_eq!(Value::Object(spawn_options(&[], &initial)), json!({"cwd": launched}));
                }
                "empty" => {
                    // Empty GRAFFITTY_INITIAL_PWD is ignored in favor of the non-empty fallback.
                    let from_empty = launch_directory();
                    assert!(!from_empty.as_os_str().is_empty());
                    assert_ne!(from_empty, PathBuf::from(launched));
                    if !packaged() {
                        assert_eq!(from_empty, std::env::current_dir().unwrap());
                    }
                }
                "unset" => {
                    // Direct launch without GRAFFITTY_INITIAL_PWD still provides a non-empty cwd.
                    let direct = launch_directory();
                    assert!(!direct.as_os_str().is_empty());
                    assert!(spawn_options(&[], &direct)["cwd"].as_str().is_some_and(|cwd| !cwd.is_empty()));
                }
                other => panic!("unexpected {CASE_VAR}: {other:?}"),
            }
            return;
        }

        let exe = std::env::current_exe().unwrap();
        for (case, initial_pwd) in [
            ("set", Some(launched)),
            ("empty", Some("")),
            ("unset", None),
        ] {
            let mut cmd = std::process::Command::new(&exe);
            cmd.args([
                "--exact",
                "launch::tests::launch_directory_prefers_initial_pwd_and_falls_back_nonempty",
            ])
            .env(CASE_VAR, case);
            match initial_pwd {
                Some(value) => cmd.env("GRAFFITTY_INITIAL_PWD", value),
                None => cmd.env_remove("GRAFFITTY_INITIAL_PWD"),
            };
            let output = cmd.output().unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(
                output.status.success() && stdout.contains("running 1 test"),
                "case {case:?} failed (status: {}):\nstdout:\n{stdout}\nstderr:\n{stderr}",
                output.status,
            );
        }
    }

    #[test]
    fn attach_only_needs_a_specific_workspace() {
        for args in [vec!["--attach-session"], vec!["--attach-session", "--workspace="],
            vec!["--workspace", "--attach-session"]] {
            assert!(super::validate_attach(&strings(&args)).is_err());
        }
        assert!(super::validate_attach(&strings(&["--attach-session", "--workspace=team room"])).is_ok());
    }

    #[test]
    fn the_first_window_resumes_and_later_windows_start_fresh() {
        #[cfg(windows)]
        let here = Path::new(r"C:\work");
        #[cfg(not(windows))]
        let here = Path::new("/work");
        let mut first = AttachOptions::default();
        attach_options(&[], here, true, &mut first);
        assert_eq!(first.workspace, "");
        assert_eq!(first.capabilities["workspace_fallback"], true);
        assert!(!first.capabilities.contains_key("new_session"));
        assert_eq!(first.capabilities["spawn"]["cwd"], here.to_str().unwrap());
        for (is_first, directory) in [(true, "one"), (false, "two")] {
            let mut fresh = AttachOptions::default();
            let cwd = here.join(directory);
            attach_options(&strings(&["--new-session"]), &cwd, is_first, &mut fresh);
            assert_eq!(fresh.capabilities["new_session"], true);
            assert!(!fresh.capabilities.contains_key("workspace_fallback"));
            assert_eq!(fresh.capabilities["spawn"]["cwd"], cwd.to_str().unwrap());
        }
        let mut later = AttachOptions::default();
        attach_options(&[], here, false, &mut later);
        assert_eq!(later.capabilities["new_session"], true);
        for args in [
            strings(&["--workspace=team room", "--attach-session"]),
            strings(&["--workspace", "team room", "--attach-session"]),
        ] {
            let mut named = AttachOptions::default();
            attach_options(&args, here, false, &mut named);
            assert_eq!(named.workspace, "team room");
            assert_eq!(named.capabilities["require_workspace"], true);
            assert!(!named.capabilities.contains_key("new_session"));
        }
    }

    #[test]
    fn scenery_and_tab_overrides_belong_only_to_the_launching_window() {
        use crate::tab_transition::Mode;
        let first = Launch::parse(&strings(&["--render-scale=2", "--motion-render-scale=1", "--no-tabfx", "--no-focus-skip"]));
        assert_eq!(first.scales(0.8, 0.5), (1., 1.));
        assert_eq!(first.tab_effect(Mode::PushPull), Mode::None);
        assert!(first.no_focus_skip && !first.no_fx);
        let motion = Launch::parse(&strings(&["--motion-render-scale=1"]));
        assert_eq!(motion.scales(0.8, 0.5), (0.8, 0.8));
        let low = Launch::parse(&strings(&["--render-scale=0.5", "--motion-render-scale=-1", "--render-scale=NaN"]));
        assert_eq!(low.scales(1., 1.), (0.5, 0.25));
        let second = Launch::parse(&[]);
        assert_eq!(second.scales(0.8, 0.5), (0.8, 0.5));
        assert_eq!(second.tab_effect(Mode::PushPull), Mode::PushPull);
        assert!(!second.no_focus_skip);
    }

    #[test]
    fn launch_flags_parse_no_fx_and_plugin_overrides() {
        assert_eq!(Launch::parse(&[]), Launch::default());
        let parsed = Launch::parse(&strings(&["--no-fx", "--plugin=flat-3d"]));
        assert!(parsed.no_fx);
        assert_eq!(parsed.plugin, Some(PluginOverride::World("flat-3d".into())));
        assert_eq!(parsed.startup_world(), Some("flat-3d"));
        // Last flag wins, matching SharedWorkspace._ready.
        let cleared = Launch::parse(&strings(&["--plugin=flat-3d", "--no-plugin"]));
        assert_eq!(cleared.plugin, Some(PluginOverride::Disable));
        assert_eq!(cleared.startup_world(), Some(""));
        let restored = Launch::parse(&strings(&["--no-plugin", "--plugin=flat-2d"]));
        assert_eq!(restored.startup_world(), Some("flat-2d"));
        assert!(no_fx(&strings(&["--no-fx"])));
        assert!(!no_fx(&[]));
        assert_eq!(plugin(&strings(&["--no-plugin"])), Some(PluginOverride::Disable));
    }

    #[test]
    fn macos_packaged_path_appends_missing_bins_without_reordering_cli_path() {
        let home = Path::new("/Users/alice");
        let home_bin = home.join(".local/bin");
        let brew = PathBuf::from("/opt/homebrew/bin");
        let local = PathBuf::from("/usr/local/bin");

        // Finder/Dock system-only PATH gets ~/.local/bin, Homebrew and /usr/local/bin appended.
        let system = std::env::join_paths(["/usr/bin", "/bin", "/usr/sbin", "/sbin"]).unwrap();
        let augmented = augmented_macos_path(Some(&system), Some(home)).unwrap();
        let entries: Vec<PathBuf> = std::env::split_paths(&augmented).collect();
        assert_eq!(
            entries,
            vec![
                PathBuf::from("/usr/bin"),
                PathBuf::from("/bin"),
                PathBuf::from("/usr/sbin"),
                PathBuf::from("/sbin"),
                home_bin.clone(),
                brew.clone(),
                local.clone(),
            ]
        );

        // CLI PATH priority is preserved and only missing entries are appended at the end.
        let cli = std::env::join_paths(["/usr/local/bin", "/opt/homebrew/bin", "/usr/bin"]).unwrap();
        let augmented = augmented_macos_path(Some(&cli), Some(home)).unwrap();
        let entries: Vec<PathBuf> = std::env::split_paths(&augmented).collect();
        assert_eq!(
            entries,
            vec![local.clone(), brew.clone(), PathBuf::from("/usr/bin"), home_bin.clone()]
        );

        // Already-complete PATH is untouched.
        let complete = std::env::join_paths([
            brew.as_path(),
            home_bin.as_path(),
            local.as_path(),
            Path::new("/usr/bin"),
        ])
        .unwrap();
        assert_eq!(augmented_macos_path(Some(&complete), Some(home)), None);

        // Empty or missing PATH does not introduce an empty leading entry.
        for empty in [None, Some(std::ffi::OsStr::new(""))] {
            let augmented = augmented_macos_path(empty, None).unwrap();
            let entries: Vec<PathBuf> = std::env::split_paths(&augmented).collect();
            assert_eq!(entries, vec![brew.clone(), local.clone()]);
        }
    }
}
