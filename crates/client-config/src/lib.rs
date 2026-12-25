//! Frontend-independent `client.toml` configuration.
//!
//! Frontends consume resolved bindings rather than maintaining independent menu
//! accelerators, prefix maps, or command-line names.
pub mod bindings;
pub mod config;
pub mod graphics_startup;
pub mod mods;
pub mod remembered;
pub mod rendering;
mod terminal_effects_upgrade;

use std::path::{Path, PathBuf};

/// The last directory name identifies a world shared by the two frontends.
pub fn world_folder_id(path: &str) -> Option<&str> {
    let sep = ['/', '\\'];
    if !path.contains(sep) || path.split(sep).any(|part| part == "..") {
        return None;
    }
    let id = path.trim_end_matches(sep).rsplit(sep).next()?;
    (!matches!(id, "" | ".") && !id.to_ascii_lowercase().ends_with(".pck")).then_some(id)
}

/// The base world ID of a `<world>/<preset>` selection path, matching the
/// manifest ID rules (1–48 lowercase ASCII letters, digits, and interior
/// hyphens) on both segments. Never matches filesystem paths (`/worlds/night`,
/// `./night`, `~/night`, `~user/night`, `.worlds/night`, `Worlds/Night`,
/// `a/b/night`, `C:\worlds\night`, `worlds/night/`).
pub fn world_selection_base(path: &str) -> Option<&str> {
    let (base, preset) = path.split_once('/')?;
    let id_segment = |part: &str| {
        let bytes = part.as_bytes();
        (1..=48).contains(&bytes.len())
            && bytes
                .iter()
                .all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            && !part.starts_with('-')
            && !part.ends_with('-')
    };
    (id_segment(base) && id_segment(preset)).then_some(base)
}

/// Find worlds in root order, sorted by ID within each root. The first folder
/// with the requested entry file wins. Listing a world never runs its script.
pub fn discover_worlds(roots: &[PathBuf], entry: &str) -> Vec<(String, PathBuf)> {
    if Path::new(entry).file_name().and_then(|name| name.to_str()) != Some(entry) {
        return Vec::new();
    }
    discover_worlds_with(
        roots,
        &[],
        |_, folder| folder.join(entry).is_file().then_some(()),
        |_| {},
    )
    .into_iter()
    .map(|(id, folder, ())| (id, folder))
    .collect()
}

/// Reserve an ID only after the frontend has accepted the folder's metadata.
pub fn discover_worlds_with<T>(
    roots: &[PathBuf],
    explicit: &[PathBuf],
    mut inspect: impl FnMut(&str, &Path) -> Option<T>,
    mut warn: impl FnMut(String),
) -> Vec<(String, PathBuf, T)> {
    let mut seen = std::collections::HashMap::<String, PathBuf>::new();
    let mut worlds = Vec::new();
    for folder in explicit {
        let Some(id) = folder.to_str().and_then(world_folder_id) else {
            continue;
        };
        if matches!(id, "flat-2d" | "flat-3d") {
            continue;
        }
        if let Some(previous) = seen.get(id) {
            if previous != folder && previous.canonicalize().ok() != folder.canonicalize().ok() {
                warn(format!(
                    "Ignoring duplicate world folder {} for {id}",
                    folder.display()
                ));
            }
            continue;
        }
        if let Some(metadata) = inspect(id, folder) {
            seen.insert(id.to_owned(), folder.clone());
            worlds.push((id.to_owned(), folder.clone(), metadata));
        } else {
            warn(format!(
                "Skipping incomplete world folder {}",
                folder.display()
            ));
        }
    }
    for root in roots {
        let Ok(children) = std::fs::read_dir(root) else {
            continue;
        };
        let start = worlds.len();
        for child in children.flatten() {
            let Ok(id) = child.file_name().into_string() else {
                continue;
            };
            if id.starts_with('.')
                || id.contains('\\')
                || id.trim().is_empty()
                || id.to_ascii_lowercase().ends_with(".pck")
                || matches!(id.as_str(), "flat-2d" | "flat-3d")
                || seen.contains_key(&id)
            {
                continue;
            }
            let folder = child.path();
            if let Some(metadata) = inspect(&id, &folder) {
                seen.insert(id.clone(), folder.clone());
                worlds.push((id, folder, metadata));
            }
        }
        worlds[start..].sort_unstable_by(|a, b| a.0.cmp(&b.0));
    }
    worlds
}

/// Explicit world values in selection order. Bare IDs are resolved by discovery.
pub fn explicit_world_folders(config: &config::Resolved) -> Result<Vec<PathBuf>, String> {
    let settings = &config.settings;
    let power = settings.power.as_ref();
    let paths = [
        settings.world.as_ref().and_then(|w| w.path.as_deref()),
        power.and_then(|p| p.external_world.as_deref()),
        power.and_then(|p| p.battery_world.as_deref()),
    ];
    let menu = config
        .menu
        .iter()
        .flatten()
        .filter_map(|item| item.path.as_deref());
    let mut folders = Vec::new();
    for path in paths.into_iter().flatten().chain(menu) {
        if path
            .trim_end_matches(['/', '\\'])
            .to_ascii_lowercase()
            .ends_with(".pck")
        {
            return Err(format!("Choose the world folder containing {path}"));
        }
        if world_selection_base(path).is_some() {
            continue;
        }
        if world_folder_id(path).is_some() {
            folders.push(PathBuf::from(path.trim_end_matches(['/', '\\'])));
        }
    }
    Ok(folders)
}

/// Prefer the first usable explicit folder, then runtime roots and installed worlds.
pub fn world_folders(
    config: &config::Resolved,
    default_root: Option<PathBuf>,
    entry: &str,
    mut warn: impl FnMut(String),
) -> Result<std::collections::BTreeMap<String, PathBuf>, String> {
    if Path::new(entry).file_name().and_then(|name| name.to_str()) != Some(entry) {
        return Err("Invalid world entry filename".into());
    }
    let explicit = explicit_world_folders(config)?;
    let settings = &config.settings;
    let roots: Vec<_> = settings
        .world
        .as_ref()
        .and_then(|w| w.runtime_dirs.as_ref())
        .into_iter()
        .flatten()
        .map(PathBuf::from)
        .chain(default_root)
        .collect();
    Ok(discover_worlds_with(
        &roots,
        &explicit,
        |_, folder| folder.join(entry).is_file().then_some(()),
        &mut warn,
    )
    .into_iter()
    .map(|(id, folder, ())| (id, folder))
    .collect())
}
pub mod world_startup;
