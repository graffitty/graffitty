//! Choices made in the UI (menus, panels, the Effects dialog), kept between
//! launches.
//!
//! The file is a client.toml layer below every user file, so a key the user
//! sets in client.toml always wins and the rest follow the last choice.
//! Saving UI choices leaves client.toml untouched.
use crate::bindings::Platform;
use crate::config::{self, Resolved};
use std::path::{Path, PathBuf};

/// Only these keys participate in client configuration. Layout is separate.
/// `*` matches any one name. World tables are remembered per world: their
/// transitions, and settings chosen from `SetWorldSetting` menu entries.
/// A world's `terminal` override is the user's alone.
pub const KEYS: [&[&str]; 7] = [
    &["language"],
    &["effects", "profile"],
    &["touch", "scroll_fingers"],
    &["effects", "disabled"],
    &["effects", "camera", "dof_blur_tint"],
    &["effects", "terminal"],
    &["worlds", "*", "*"],
];

fn keep(table: &mut toml::Table, prefix: &mut Vec<String>) {
    table.retain(|key, value| {
        prefix.push(key.to_string());
        if prefix.len() == 3 && prefix[0] == "worlds" && prefix[2] == "terminal" {
            prefix.pop();
            return false;
        }
        let exact = KEYS.iter().any(|allowed| {
            prefix.len() >= allowed.len() && allowed.iter().zip(prefix.iter()).all(|(a, b)| *a == "*" || a == b)
        });
        let parent = KEYS.iter().any(|allowed| {
            prefix.len() < allowed.len() && allowed.iter().zip(prefix.iter()).all(|(a, b)| *a == "*" || a == b)
        });
        let kept = exact
            || (parent
                && match value {
                    toml::Value::Table(inner) => {
                        keep(inner, prefix);
                        !inner.is_empty()
                    }
                    _ => false,
                });
        prefix.pop();
        kept
    });
}

/// The remembered layer in `source`; unreadable text remembers nothing.
pub fn layer(source: &str) -> toml::Table {
    let mut table: toml::Table = source.parse().unwrap_or_default();
    keep(&mut table, &mut Vec::new());
    table
}

/// Resolve `paths` over the remembered layer. A remembered choice that no
/// longer validates (a profile removed from client.toml) is dropped, never
/// reported: only the user's own files can be a configuration error.
pub fn load(
    paths: &[PathBuf],
    remembered: Option<&Path>,
    platform: Platform,
    dirs: &config::Dirs,
) -> Result<Resolved, String> {
    let mut documents = Vec::new();
    for path in paths {
        let source = crate::terminal_effects_upgrade::read(path, false)?;
        documents.push(config::parse(&source, path, dirs)?);
    }
    let base = remembered
        .filter(|path| !path.is_symlink())
        .and_then(|path| crate::terminal_effects_upgrade::read(path, true).ok())
        .map(|source| layer(&source))
        .filter(|layer| !layer.is_empty());
    if let Some(mut base) = base {
        let resolve = |base: &toml::Table| {
            let mut layered = vec![base.clone()];
            layered.extend(documents.iter().cloned());
            config::resolve_documents(layered, platform)
        };
        if let Ok(resolved) = resolve(&base) {
            return Ok(resolved);
        }
        // A missing profile must not discard the other remembered choices.
        if remove_profile(&mut base)
            && let Ok(resolved) = resolve(&base)
        {
            return Ok(resolved);
        }
    }
    config::resolve_documents(documents, platform)
}

/// Drop `effects.profile`, and `effects` itself if nothing else is in it.
fn remove_profile(layer: &mut toml::Table) -> bool {
    let Some(effects) = layer.get_mut("effects").and_then(toml::Value::as_table_mut) else {
        return false;
    };
    let removed = effects.remove("profile").is_some();
    if effects.is_empty() {
        layer.remove("effects");
    }
    removed
}

/// View → Terminal Touch Scrolling: 1 or 3 fingers scroll a terminal.
pub fn remember_touch_scroll_fingers(path: &Path, count: u8) -> Result<(), String> {
    let touch = toml::Table::from_iter([("scroll_fingers".into(), i64::from(count).into())]);
    remember(path, toml::Table::from_iter([("touch".into(), touch.into())]))
}

pub fn remember_effect_settings(
    path: &Path,
    preset: Option<config::ParticlePreset>,
    amount: Option<i64>,
    scale: Option<f64>,
    pane_zoom: Option<f64>,
    cursor_trail: Option<config::CursorTrailSection>,
    disabled: Option<&[String]>,
    blur_tint: Option<&config::Color>,
) -> Result<(), String> {
    let edits = config::TerminalEffectsSection {
        typing_particles: (preset.is_some() || amount.is_some() || scale.is_some())
            .then_some(config::TypingParticlesSection { preset, amount, scale }),
        typing_pane_zoom: pane_zoom.map(|scale| config::TypingPaneZoomSection { scale: Some(scale) }),
        cursor_trail,
        ..Default::default()
    };
    let effects = toml::Table::try_from(edits).map_err(|e| e.to_string())?;
    let mut patch = toml::Table::new();
    let mut scene_effects = toml::Table::new();
    if !effects.is_empty() {
        scene_effects.insert("terminal".into(), effects.into());
    }
    if let Some(tint) = blur_tint {
        scene_effects.insert("camera".into(), toml::Value::Table(toml::toml! { dof_blur_tint = (tint.as_str()) }));
    }
    if let Some(disabled) = disabled {
        let values = toml::Value::try_from(disabled).map_err(|error| error.to_string())?;
        scene_effects.insert("disabled".into(), values);
    }
    if !scene_effects.is_empty() {
        patch.insert("effects".into(), toml::Value::Table(scene_effects));
    }
    remember(path, patch)
}

pub fn remember_effects_profile(path: &Path, name: &str) -> Result<(), String> {
    let effects = toml::Table::from_iter([("profile".into(), name.into())]);
    remember(path, toml::Table::from_iter([("effects".into(), effects.into())]))
}

/// Merge `choice` (a client.toml fragment) into the remembered file. Tables
/// merge key by key; arrays and scalars replace.
pub fn remember(path: &Path, choice: toml::Table) -> Result<(), String> {
    let mut choice = choice;
    keep(&mut choice, &mut Vec::new());
    if choice.is_empty() {
        return Err("nothing to remember: not a remembered key".into());
    }
    update(path, |table, _| {
        crate::terminal_effects_upgrade::normalize_state(table);
        let separate = ["server", "main_view", "checkpoint_dialog"].map(|key| (key, table.remove(key)));
        keep(table, &mut Vec::new());
        merge_choice(table, choice)?;
        for (key, value) in separate {
            if let Some(value) = value { table.insert(key.into(), value); }
        }
        Ok(())
    }).map_err(|error| format!("{}: {error}", path.display()))
}

fn merge_choice(table: &mut toml::Table, choice: toml::Table) -> Result<(), String> {
    config::merge(table, choice);
    // World tables are opaque to the schema; a transition is always a name.
    let worlds = table.get("worlds").and_then(toml::Value::as_table);
    for world in worlds.into_iter().flat_map(toml::Table::values) {
        for group in world.as_table().into_iter().flat_map(toml::Table::values) {
            if !group.get("effect").is_none_or(toml::Value::is_str) {
                return Err("a world transition effect must be a name".into());
            }
        }
    }
    config::validate_document(table)
}

/// App-wide docks and complete window snapshots keyed by display UUID.
/// Never pass either section to the client.toml resolver.
#[derive(Default)]
pub struct Layout {
    pub docks: Option<toml::Value>,
    pub windows: toml::Table,
}

impl Layout {
    fn take(table: &mut toml::Table) -> Self {
        Self {
            docks: table.remove("docks"),
            windows: match table.remove("windows") {
                Some(toml::Value::Table(windows)) => windows,
                _ => toml::Table::new(),
            },
        }
    }

    pub fn read(path: &Path) -> Self {
        read_table(path).map(|mut table| Self::take(&mut table)).unwrap_or_default()
    }
}

pub fn fit_to_window(path: &Path) -> bool {
    read_table(path).ok()
        .and_then(|t| t.get("main_view")?.get("fit_to_window")?.as_bool())
        .unwrap_or(true)
}

pub fn save_fit_to_window(path: &Path, fit: bool) -> std::io::Result<()> {
    update(path, |table, _| {
        table.entry("main_view").or_insert_with(|| toml::Table::new().into())
            .as_table_mut().ok_or("Invalid main_view table")?
            .insert("fit_to_window".into(), fit.into());
        Ok(())
    })
}

/// How wide someone made the lists of the checkpoint dialog.
pub fn checkpoint_sidebar(path: &Path) -> Option<f32> {
    let width = read_table(path).ok()?.get("checkpoint_dialog")?.get("sidebar")?.as_float()? as f32;
    width.is_finite().then_some(width)
}

/// None returns to the usual width.
pub fn save_checkpoint_sidebar(path: &Path, width: Option<f32>) -> std::io::Result<()> {
    update(path, |table, _| {
        match width {
            Some(width) => table.insert("checkpoint_dialog".into(), toml::Table::from_iter([("sidebar".into(), f64::from(width).into())]).into()),
            None => table.remove("checkpoint_dialog"),
        };
        Ok(())
    })
}

pub fn save_layout(path: &Path, docks: Option<toml::Value>, window: Option<(&str, toml::Value)>) -> std::io::Result<()> {
    update(path, |_, layout| {
        if let Some(docks) = docks {
            layout.docks = Some(docks);
        }
        if let Some((display, snapshot)) = window {
            layout.windows.insert(display.to_owned(), snapshot);
        }
        Ok(())
    })
}

fn read_table(path: &Path) -> std::io::Result<toml::Table> {
    match std::fs::read_to_string(path) {
        Ok(source) => source.parse::<toml::Table>().map_err(std::io::Error::other),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(toml::Table::new()),
        Err(e) => Err(e),
    }
}

/// Lock a stable sibling because the data file is replaced on every write.
/// The two frontends can save choices concurrently.
pub(crate) fn lock_file(path: &Path) -> std::io::Result<std::fs::File> {
    let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true)
        .open(path.with_extension("lock"))?;
    lock.lock()?;
    Ok(lock)
}

fn update(
    path: &Path,
    edit: impl FnOnce(&mut toml::Table, &mut Layout) -> Result<(), String>,
) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if path.is_symlink() { return Err(std::io::ErrorKind::PermissionDenied.into()); }
    if path.file_name().and_then(|name| name.to_str()).is_some_and(|name|
        name.eq_ignore_ascii_case("client.toml") || name.eq_ignore_ascii_case("server.toml")) {
        return Err(std::io::ErrorKind::PermissionDenied.into());
    }
    let _guard = lock_file(path)?;
    let mut table = read_table(path)?;
    let mut layout = Layout::take(&mut table);
    edit(&mut table, &mut layout).map_err(std::io::Error::other)?;
    if let Some(docks) = layout.docks {
        table.insert("docks".into(), docks);
    }
    if !layout.windows.is_empty() {
        table.insert("windows".into(), layout.windows.into());
    }
    let text = toml::to_string(&table).map_err(std::io::Error::other)?;
    use std::io::Write;
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    tmp.write_all(text.as_bytes())?;
    if let Ok(meta) = std::fs::metadata(path) {
        if meta.permissions().readonly() {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        tmp.as_file().set_permissions(meta.permissions())?;
    }
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, source: &str) -> PathBuf {
        let directory = std::env::temp_dir().join(format!(
            "graffitty-remembered-{}-{name}",
            std::process::id()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        let path = directory.join("file.toml");
        std::fs::write(&path, source).unwrap();
        path
    }

    fn table(source: &str) -> toml::Table {
        source.parse().unwrap()
    }

    #[test]
    fn explicit_client_keys_win_and_the_rest_follow_the_last_choice() {
        let remembered = file("layer", "");
        remember(&remembered, table("[effects.camera]\ndof_blur_tint = '#6684c7'")).unwrap();
        remember(&remembered, table("[effects]\nprofile = 'off'\ndisabled = ['camera.tilt']")).unwrap();
        remember(
            &remembered,
            table("[effects.terminal.cursor_trail]\nstyle = 'blaze'\ndelay_ms = 0"),
        )
        .unwrap();
        let load = |source: &str| {
            let client = file("client", source);
            load(&[client], Some(&remembered), Platform::Linux, &config::Dirs::default())
                .unwrap()
                .settings
        };
        let settings = load("");
        let effects = settings.effects.as_ref().unwrap();
        assert_eq!(effects.profile.as_deref(), Some("off"));
        let tint = effects.camera.as_ref().unwrap().dof_blur_tint.as_ref().unwrap();
        assert_eq!(toml::Value::try_from(tint).unwrap().as_str(), Some("#6684c7"));
        assert_eq!(effects.disabled.as_ref().unwrap().as_slice(), ["camera.tilt"]);
        let trail = settings.effects.unwrap().terminal.unwrap().cursor_trail.unwrap();
        assert_eq!(trail.delay_ms, Some(0));

        let settings = load(
            "[effects]\nprofile = 'mild'\n[effects.terminal.cursor_trail]\ndelay_ms = 5",
        );
        let effects = settings.effects.as_ref().unwrap();
        assert_eq!(effects.profile.as_deref(), Some("mild"));
        assert_eq!(effects.disabled.as_ref().unwrap().as_slice(), ["camera.tilt"]);
        let trail = settings.effects.unwrap().terminal.unwrap().cursor_trail.unwrap();
        assert_eq!(trail.delay_ms, Some(5));
        assert_eq!(toml::Value::try_from(trail.style).unwrap().as_str(), Some("blaze"));
    }

    #[test]
    fn transitions_are_remembered_per_world_below_the_users_world_table() {
        let remembered = file("worlds", "");
        remember(&remembered, table("[worlds.flat-3d.tab_switch]\neffect = 'none'")).unwrap();
        remember(&remembered, table("[worlds.flat-3d.session_switch]\neffect = 'fly_away'")).unwrap();
        remember(&remembered, table("[worlds.bistro.session_switch]\neffect = 'none'")).unwrap();
        assert!(remember(&remembered, table("[worlds.flat-3d.tab_switch]\neffect = 1")).is_err());
        assert!(remember(&remembered, table("[worlds.flat-3d.terminal]\nfont_size = 30")).is_err());
        remember(&remembered, table("[worlds.my-world.weather]\nkind = 'none'")).unwrap();
        let client = file(
            "worlds-client",
            "[worlds.flat-3d.session_switch]\neffect = 'fly_away_and_in'\n[worlds.flat-3d.terminal_window]\nblur_radius = 4",
        );
        let worlds = load(&[client], Some(&remembered), Platform::Linux, &config::Dirs::default())
            .unwrap()
            .settings
            .worlds
            .unwrap();
        let flat = &worlds["flat-3d"];
        assert_eq!(flat["tab_switch"]["effect"].as_str(), Some("none"));
        assert_eq!(flat["session_switch"]["effect"].as_str(), Some("fly_away_and_in"));
        assert_eq!(flat["terminal_window"]["blur_radius"].as_integer(), Some(4));
        assert_eq!(worlds["bistro"]["session_switch"]["effect"].as_str(), Some("none"));
        assert_eq!(worlds["my-world"]["weather"]["kind"].as_str(), Some("none"));
    }

    #[test]
    fn terminal_touch_scrolling_is_remembered_below_client_toml() {
        let remembered = file("scroll-fingers", "");
        remember_touch_scroll_fingers(&remembered, 3).unwrap();
        let fingers = |files: &[PathBuf]| {
            load(files, Some(&remembered), Platform::Android, &config::Dirs::default()).unwrap().settings.touch.scroll_fingers
        };
        assert_eq!(fingers(&[]), Some(3));
        assert_eq!(fingers(&[file("scroll-fingers-client", "[touch]\nscroll_fingers = 1\n")]), Some(1), "client.toml wins");
        assert!(remember_touch_scroll_fingers(&remembered, 2).is_err(), "Only 1 or 3");
    }

    #[test]
    fn one_effects_dialog_save_keeps_camera_terminal_and_disabled() {
        let path = file("effects-dialog", "[effects]\nprofile = 'off'");
        let tint: config::Color = toml::Value::String("#6684c7".into()).try_into().unwrap();
        remember_effect_settings(&path, None, Some(9), None, None, None,
            Some(&["camera.tilt".into()]), Some(&tint)).unwrap();
        let fx = load(&[], Some(&path), Platform::Linux, &config::Dirs::default())
            .unwrap().settings.effects.unwrap();
        assert_eq!(fx.profile.as_deref(), Some("off"));
        assert_eq!(fx.disabled.unwrap(), ["camera.tilt"]);
        assert_eq!(fx.camera.unwrap().dof_blur_tint.unwrap().as_str(), "#6684c7");
        assert_eq!(fx.terminal.unwrap().typing_particles.unwrap().amount, Some(9));
    }

    #[test]
    fn a_later_choice_replaces_the_earlier_one() {
        let remembered = file("replace", "");
        remember(&remembered, table("[effects]\nprofile = 'off'\ndisabled = ['lighting']")).unwrap();
        remember(&remembered, table("[effects]\nprofile = 'world'\ndisabled = []")).unwrap();
        let effects = load(&[], Some(&remembered), Platform::Linux, &config::Dirs::default())
            .unwrap()
            .settings
            .effects
            .unwrap();
        assert_eq!(effects.profile.as_deref(), Some("world"));
        assert!(effects.disabled.unwrap().is_empty());
    }

    #[test]
    fn only_remembered_keys_are_read_or_written() {
        let remembered = file(
            "keys",
            "language = 'ja'\n[effects]\nprofile = 'mild'\n[effects.profiles.x.camera]\nzoom = 1.2\n[terminal]\nfont_size = 30",
        );
        let settings = load(&[], Some(&remembered), Platform::Linux, &config::Dirs::default())
            .unwrap()
            .settings;
        assert_eq!(settings.language.as_deref(), Some("ja"));
        assert_eq!(settings.terminal, None);
        let effects = settings.effects.as_ref().unwrap();
        assert_eq!(effects.profile.as_deref(), Some("mild"));
        assert_eq!(effects.profiles, None);
        assert!(remember(&remembered, table("language = 3")).is_err());
        assert!(remember(&remembered, table("[effects]\nprofile = 3")).is_err());
        assert!(remember(&remembered, table("[effects.terminal.cursor_trail]\nstyle = 'nope'")).is_err());
    }

    #[test]
    fn gui_saves_preserve_host_and_user_files() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("remembered.toml");
        let client = dir.path().join("client.toml");
        let server = dir.path().join("server.toml");
        let source = "# user owned\nlanguage = 'fr'\n";
        for path in [&client, &server] {
            std::fs::write(path, source).unwrap();
            assert!(save_fit_to_window(path, false).is_err());
        }
        std::fs::write(&state, "[server.remote]\nenabled = false\nport = 7183").unwrap();
        save_fit_to_window(&state, false).unwrap();
        remember(&state, table("language = 'ko'")).unwrap();
        save_layout(&state, None, None).unwrap();
        assert!(!fit_to_window(&state));
        assert_eq!(read_table(&state).unwrap()["server"]["remote"]["port"].as_integer(), Some(7183));
        let result = load(std::slice::from_ref(&client), Some(&state), Platform::Linux, &config::Dirs::default()).unwrap();
        assert_eq!(result.settings.language.as_deref(), Some("fr"));
        #[cfg(unix)]
        {
            let link = dir.path().join("linked.toml");
            std::os::unix::fs::symlink(&client, &link).unwrap();
            assert!(remember(&link, table("language = 'ko'")).is_err());
        }
        for path in [&client, &server] { assert_eq!(std::fs::read_to_string(path).unwrap(), source); }
    }

    #[test]
    fn the_checkpoint_sidebar_is_kept_beside_the_other_choices() {
        let path = file("sidebar", "language = 'ja'");
        assert_eq!(checkpoint_sidebar(&path), None);
        save_checkpoint_sidebar(&path, Some(412.5)).unwrap();
        remember_touch_scroll_fingers(&path, 3).unwrap();
        assert_eq!(checkpoint_sidebar(&path), Some(412.5));
        assert_eq!(layer(&std::fs::read_to_string(&path).unwrap()), table("language = 'ja'\n[touch]\nscroll_fingers = 3"));
        save_checkpoint_sidebar(&path, None).unwrap();
        assert_eq!(checkpoint_sidebar(&path), None);
    }

    #[test]
    fn layouts_replace_snapshots_and_stay_out_of_the_settings_layer() {
        let path = file("layouts", "[effects]\nprofile = 'off'");
        let snapshot = |src: &str| toml::Value::Table(table(src));
        save_layout(
            &path,
            Some(snapshot("width = 200")),
            Some(("left", snapshot("tab = 7"))),
        ).unwrap();
        save_layout(&path, None, Some(("right", snapshot("tab = 9")))).unwrap();
        remember_touch_scroll_fingers(&path, 3).unwrap();
        save_layout(&path, None, Some(("left", snapshot("workspace = 'a'")))).unwrap();
        let layout = Layout::read(&path);
        assert_eq!(layout.docks.unwrap()["width"].as_integer(), Some(200));
        assert_eq!(layout.windows["right"]["tab"].as_integer(), Some(9));
        assert!(layout.windows["left"].get("tab").is_none());
        let settings = layer(&std::fs::read_to_string(&path).unwrap());
        assert_eq!(settings, table("[effects]\nprofile = 'off'\n[touch]\nscroll_fingers = 3"));
    }

    #[test]
    fn concurrent_display_writes_preserve_other_displays() {
        let path = file("parallel", "");
        std::thread::scope(|scope| {
            for n in 0..8 {
                let path = &path;
                scope.spawn(move || {
                    let value = toml::Value::Table(table("version = 1"));
                    save_layout(path, None, Some((&n.to_string(), value))).unwrap();
                });
            }
        });
        assert_eq!(Layout::read(&path).windows.len(), 8);
    }

    #[test]
    fn failed_layout_update_leaves_unreadable_file_intact() {
        let path = file("malformed", "[invalid");
        assert!(save_layout(&path, Some(toml::Table::new().into()), None).is_err());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "[invalid");
    }

    #[test]
    fn a_stale_profile_keeps_the_other_remembered_choices() {
        let remembered = file(
            "stale-profile",
            "[effects]\nprofile = 'calm'\ndisabled = ['camera.tilt']\n\
             [effects.terminal.typing_particles]\namount = 9\n\
             [touch]\nscroll_fingers = 3\n\
             [worlds.flat-3d.tab_switch]\neffect = 'none'\n",
        );
        let load = |name: &str, source: &str| {
            load(&[file(name, source)], Some(&remembered), Platform::Linux, &config::Dirs::default())
        };
        let settings = load("stale-profile-client", "[terminal]\nfont_size = 14\n").unwrap().settings;
        let effects = settings.effects.unwrap();
        assert_eq!(effects.profile, None);
        assert_eq!(effects.disabled.unwrap(), ["camera.tilt"]);
        assert_eq!(effects.terminal.unwrap().typing_particles.unwrap().amount, Some(9));
        assert_eq!(settings.touch.scroll_fingers, Some(3));
        assert_eq!(settings.worlds.unwrap()["flat-3d"]["tab_switch"]["effect"].as_str(), Some("none"));
        assert_eq!(settings.terminal.unwrap().font_size, Some(14));

        // The choice applies again once client.toml defines the profile.
        let settings = load("restored-profile-client", "[effects.profiles.calm.camera]\nzoom = 1.2\n")
            .unwrap()
            .settings;
        assert_eq!(settings.effects.unwrap().profile.as_deref(), Some("calm"));
        // The user's own unknown profile is still an error.
        assert!(load("invalid-profile-client", "[effects]\nprofile = 'nope'\n").is_err());
    }

    #[test]
    fn a_stale_or_broken_choice_is_dropped_without_an_error() {
        // "calm" was a user profile when it was chosen; client.toml no longer defines it.
        let remembered = file("stale", "[effects]\nprofile = 'calm'\n");
        let client = file("stale-client", "[terminal]\nfont_size = 14\n");
        let settings = load(&[client], Some(&remembered), Platform::Linux, &config::Dirs::default())
            .unwrap()
            .settings;
        assert_eq!(settings.effects, None);
        assert_eq!(settings.terminal.unwrap().font_size, Some(14));
        let broken = file("broken", "not toml [");
        assert!(load(&[], Some(&broken), Platform::Linux, &config::Dirs::default()).is_ok());
        let missing = broken.with_file_name("missing.toml");
        assert!(load(&[], Some(&missing), Platform::Linux, &config::Dirs::default()).is_ok());
        // The user's own error is still reported.
        let invalid = file("invalid-client", "[effects]\nprofile = 'nope'\n");
        assert!(load(&[invalid], Some(&remembered), Platform::Linux, &config::Dirs::default()).is_err());
    }
}
