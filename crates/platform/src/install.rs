//! Paths to installed executables that stay valid after an upgrade.
use std::path::{Path, PathBuf};

/// Returns whether `path` is a directory link (a symlink on Unix, or a
/// directory symlink or NTFS junction on Windows).
///
/// On Windows, `FileType::is_symlink()` is false for NTFS directory junctions
/// (`IO_REPARSE_TAG_MOUNT_POINT`). Checking the directory and reparse-point
/// attributes together with `read_link` detects junctions without treating
/// plain directories or non-link reparse points as links.
#[cfg(windows)]
pub fn is_directory_link(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x0010;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    let Ok(metadata) = std::fs::symlink_metadata(path) else {
        return false;
    };
    let attributes = metadata.file_attributes();
    if metadata.file_type().is_symlink() {
        return attributes & FILE_ATTRIBUTE_DIRECTORY != 0 || path.is_dir();
    }
    attributes & FILE_ATTRIBUTE_DIRECTORY != 0
        && attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        && std::fs::read_link(path).is_ok()
}

/// Returns whether `path` is a symlink.
#[cfg(not(windows))]
pub fn is_directory_link(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

/// Returns a path to `exe` that still works after an upgrade.
///
/// Linux keeps each version in its own directory, `installs/<version>`. The
/// link `installs/current` points to the version in use.
///
/// Windows standalone installs keep each version in
/// `%USERPROFILE%\.graffitty\packages\standalone\releases\<version>-<unique>`,
/// with junctions at `standalone\current` and `%LOCALAPPDATA%\Programs\Graffitty`
/// pointing to the active release. Long-running processes and relaunches prefer
/// the stable `%LOCALAPPDATA%\Programs\Graffitty` path when it points into the
/// same releases directory, falling back to `standalone\current`.
///
/// macOS replaces the app bundle in place, so `exe` is returned unchanged.
pub fn stable_path(exe: &Path) -> PathBuf {
    let local_app_data = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()).map(PathBuf::from)
    } else {
        None
    };
    stable_path_with(exe, local_app_data.as_deref(), cfg!(windows))
}

/// Resolves the server executable to start when restarting a running server.
///
/// When both `recorded` (the server's own recorded command[0]) and `current_cli`
/// belong to the same managed Graffitty installation, this returns the stable
/// path of `current_cli` so restarting from a new managed CLI launches the new
/// server even if `recorded` pointed at an absolute old release directory or a
/// moved-aside `.old-` copy. Unrelated or unmanaged servers keep their own
/// executable path (normalized via `stable_path` if versioned).
pub fn restart_executable(recorded: &Path, current_cli: &Path) -> PathBuf {
    let local_app_data = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()).map(PathBuf::from)
    } else {
        None
    };
    restart_executable_with(recorded, current_cli, local_app_data.as_deref(), cfg!(windows))
}

fn name_eq(path: &Path, expected: &str, ignore_case: bool) -> bool {
    path.file_name().and_then(|name| name.to_str()).is_some_and(|name| {
        if ignore_case { name.eq_ignore_ascii_case(expected) } else { name == expected }
    })
}

fn same_path(a: &Path, b: &Path, ignore_case: bool) -> bool {
    if !ignore_case {
        return a == b;
    }
    dunce::simplified(a).as_os_str().eq_ignore_ascii_case(dunce::simplified(b).as_os_str())
}

fn programs_dir(local_app_data: Option<&Path>) -> Option<PathBuf> {
    local_app_data.map(|dir| dir.join("Programs").join("Graffitty"))
}

fn programs_points_into_releases(programs: &Path, releases: &Path, ignore_case: bool) -> bool {
    if !is_directory_link(programs) {
        return false;
    }
    let (Ok(target), Ok(releases_canon)) = (dunce::canonicalize(programs), dunce::canonicalize(releases)) else {
        return false;
    };
    target.parent().is_some_and(|parent| same_path(parent, &releases_canon, ignore_case))
}

/// Resolves a stable path for `exe` using an explicit `LOCALAPPDATA` directory
/// and Windows-layout flag.
pub fn stable_path_with(exe: &Path, local_app_data: Option<&Path>, windows_layout: bool) -> PathBuf {
    let simplified = dunce::simplified(exe);
    if windows_layout {
        let programs = programs_dir(local_app_data);
        for ancestor in simplified.ancestors().skip(1) {
            if let Some(releases) = ancestor.parent()
                && name_eq(releases, "releases", true)
                && let Some(standalone) = releases.parent()
                && let Ok(rest) = simplified.strip_prefix(ancestor)
            {
                if let Some(programs) = programs.as_deref()
                    && programs_points_into_releases(programs, releases, true)
                    && programs.join(rest).is_file()
                {
                    return programs.join(rest);
                }
                let current = standalone.join("current");
                if is_directory_link(&current) && current.join(rest).is_file() {
                    return current.join(rest);
                }
            }
            if name_eq(ancestor, "current", true)
                && is_directory_link(ancestor)
                && let Ok(rest) = simplified.strip_prefix(ancestor)
                && let Some(programs) = programs.as_deref()
                && is_directory_link(programs)
                && programs.join(rest).is_file()
                && let Ok(programs_target) = dunce::canonicalize(programs)
            {
                let same_target = dunce::canonicalize(ancestor)
                    .is_ok_and(|current_target| same_path(&programs_target, &current_target, true));
                let same_releases = ancestor
                    .parent()
                    .and_then(|standalone| dunce::canonicalize(standalone.join("releases")).ok())
                    .is_some_and(|releases_canon| {
                        programs_target.parent().is_some_and(|parent| same_path(parent, &releases_canon, true))
                    });
                if same_target || same_releases {
                    return programs.join(rest);
                }
            }
        }
    }
    for version in simplified.ancestors().skip(1) {
        let Some(installs) = version.parent() else { break };
        let current = installs.join("current");
        if is_directory_link(&current)
            && let Ok(rest) = simplified.strip_prefix(version)
            && current.join(rest).is_file()
        {
            return current.join(rest);
        }
    }
    exe.to_path_buf()
}

#[derive(Debug)]
enum ManagedRoot {
    WindowsStandalone(PathBuf),
    WindowsPrograms(PathBuf),
    VersionedInstalls(PathBuf),
}

fn strip_gft_aside(path: &Path, windows_layout: bool) -> PathBuf {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return path.to_path_buf();
    };
    let (prefix, base) = if windows_layout { ("gft.exe.old-", "gft.exe") } else { ("gft.old-", "gft") };
    let matches = name.get(..prefix.len()).is_some_and(|head| {
        if windows_layout { head.eq_ignore_ascii_case(prefix) } else { head == prefix }
    });
    if matches { path.with_file_name(base) } else { path.to_path_buf() }
}

fn managed_install_root(
    exe: &Path,
    local_app_data: Option<&Path>,
    windows_layout: bool,
) -> Option<ManagedRoot> {
    let cleaned = strip_gft_aside(dunce::simplified(exe), windows_layout);
    let expected_name = if windows_layout { "gft.exe" } else { "gft" };
    if !name_eq(&cleaned, expected_name, windows_layout) {
        return None;
    }
    if windows_layout {
        let programs = programs_dir(local_app_data);
        for ancestor in cleaned.ancestors().skip(1) {
            if let Some(releases) = ancestor.parent()
                && name_eq(releases, "releases", true)
                && let Some(standalone) = releases.parent()
            {
                let linked = is_directory_link(&standalone.join("current"))
                    || programs
                        .as_deref()
                        .is_some_and(|p| programs_points_into_releases(p, releases, true));
                if linked && let Ok(releases_canon) = dunce::canonicalize(releases) {
                    return Some(ManagedRoot::WindowsStandalone(releases_canon));
                }
            }
            if name_eq(ancestor, "current", true) && is_directory_link(ancestor) {
                if let Ok(target) = dunce::canonicalize(ancestor)
                    && let Some(releases) = target.parent()
                    && name_eq(releases, "releases", true)
                    && let Ok(releases_canon) = dunce::canonicalize(releases)
                {
                    return Some(ManagedRoot::WindowsStandalone(releases_canon));
                }
                if let Some(standalone) = ancestor.parent()
                    && let Ok(releases_canon) = dunce::canonicalize(standalone.join("releases"))
                    && releases_canon.is_dir()
                {
                    return Some(ManagedRoot::WindowsStandalone(releases_canon));
                }
            }
            if let Some(programs) = programs.as_deref() {
                let matches_programs = same_path(ancestor, programs, true)
                    || dunce::canonicalize(ancestor).ok()
                        .zip(dunce::canonicalize(programs).ok())
                        .is_some_and(|(a, b)| same_path(&a, &b, true));
                if matches_programs {
                    if is_directory_link(programs)
                        && let Ok(target) = dunce::canonicalize(programs)
                        && let Some(releases) = target.parent()
                        && name_eq(releases, "releases", true)
                        && let Ok(releases_canon) = dunce::canonicalize(releases)
                    {
                        return Some(ManagedRoot::WindowsStandalone(releases_canon));
                    }
                    if let Ok(programs_canon) = dunce::canonicalize(programs)
                        && programs_canon.is_dir()
                    {
                        return Some(ManagedRoot::WindowsPrograms(programs_canon));
                    }
                }
            }
        }
        return None;
    }
    for version in cleaned.ancestors().skip(1) {
        let Some(installs) = version.parent() else { break };
        if is_directory_link(&installs.join("current"))
            && let Ok(installs_canon) = dunce::canonicalize(installs)
        {
            return Some(ManagedRoot::VersionedInstalls(installs_canon));
        }
    }
    None
}

fn same_managed_root(a: &ManagedRoot, b: &ManagedRoot, ignore_case: bool) -> bool {
    match (a, b) {
        (ManagedRoot::WindowsStandalone(x), ManagedRoot::WindowsStandalone(y))
        | (ManagedRoot::WindowsPrograms(x), ManagedRoot::WindowsPrograms(y))
        | (ManagedRoot::VersionedInstalls(x), ManagedRoot::VersionedInstalls(y)) => {
            same_path(x, y, ignore_case)
        }
        _ => false,
    }
}

/// Resolves the restart server executable using an explicit `LOCALAPPDATA`
/// directory and Windows-layout flag.
pub fn restart_executable_with(
    recorded: &Path,
    current_cli: &Path,
    local_app_data: Option<&Path>,
    windows_layout: bool,
) -> PathBuf {
    if let (Some(recorded_root), Some(cli_root)) = (
        managed_install_root(recorded, local_app_data, windows_layout),
        managed_install_root(current_cli, local_app_data, windows_layout),
    ) && same_managed_root(&recorded_root, &cli_root, windows_layout)
    {
        return stable_path_with(current_cli, local_app_data, windows_layout);
    }
    stable_path_with(recorded, local_app_data, windows_layout)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn test_root(label: &str) -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("graffitty-install-{label}-{}-{id}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[cfg(unix)]
    fn create_dir_link(link: &Path, target: &Path) {
        if let Some(parent) = link.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::os::unix::fs::symlink(target, link).unwrap();
    }

    #[cfg(windows)]
    fn create_dir_link(link: &Path, target: &Path) {
        if let Some(parent) = link.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .status()
            .unwrap();
        assert!(status.success(), "mklink /J failed for {}", link.display());
    }

    #[cfg(unix)]
    #[test]
    fn a_versioned_installation_is_addressed_through_its_current_link() {
        let root = test_root("unix-versioned");
        for version in ["0.1.0", "0.2.0"] {
            std::fs::create_dir_all(root.join(version).join("tools")).unwrap();
            std::fs::write(root.join(version).join("tools/gft"), version).unwrap();
        }
        std::os::unix::fs::symlink("0.2.0", root.join("current")).unwrap();
        // An older version's path maps to `current` too: it restarts as the new version.
        for version in ["0.1.0", "0.2.0"] {
            assert_eq!(stable_path(&root.join(version).join("tools/gft")), root.join("current/tools/gft"));
        }
        // A file that the current version does not have keeps its own path.
        std::fs::write(root.join("0.1.0/tools/old"), "").unwrap();
        assert_eq!(stable_path(&root.join("0.1.0/tools/old")), root.join("0.1.0/tools/old"));
        std::fs::remove_file(root.join("current")).unwrap();
        assert_eq!(stable_path(&root.join("0.2.0/tools/gft")), root.join("0.2.0/tools/gft"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn windows_standalone_releases_resolve_to_programs_graffitty() {
        let root = test_root("win-standalone");
        let local_app_data = root.join("LocalAppData");
        let standalone = root.join(".graffitty/packages/standalone");
        let releases = standalone.join("releases");
        let prev = releases.join("0.0.16-aaa");
        let active = releases.join("0.0.17-bbb");
        for dir in [&prev, &active] {
            std::fs::create_dir_all(dir.join("tools")).unwrap();
            std::fs::write(dir.join("tools/gft.exe"), "gft").unwrap();
            std::fs::write(dir.join("Graffitty.exe"), "app").unwrap();
        }
        std::fs::write(prev.join("tools/legacy-only.exe"), "old").unwrap();

        let current = standalone.join("current");
        let programs = local_app_data.join("Programs/Graffitty");
        create_dir_link(&current, &active);
        create_dir_link(&programs, &active);

        assert!(is_directory_link(&current));
        assert!(is_directory_link(&programs));
        assert!(!is_directory_link(&active));

        // Active release, previous release, migrated previous release, and
        // standalone\current all resolve to stable Programs\Graffitty paths.
        for candidate in [
            active.join("tools/gft.exe"),
            prev.join("tools/gft.exe"),
            releases.join("previous-migrated/tools/gft.exe"),
            current.join("tools/gft.exe"),
            programs.join("tools/gft.exe"),
        ] {
            assert_eq!(
                stable_path_with(&candidate, Some(&local_app_data), true),
                programs.join("tools/gft.exe"),
                "server path for {}",
                candidate.display()
            );
        }
        for candidate in [
            active.join("Graffitty.exe"),
            prev.join("Graffitty.exe"),
            current.join("Graffitty.exe"),
            programs.join("Graffitty.exe"),
        ] {
            assert_eq!(
                stable_path_with(&candidate, Some(&local_app_data), true),
                programs.join("Graffitty.exe"),
                "frontend path for {}",
                candidate.display()
            );
        }

        // Files missing in the active release keep their original path.
        assert_eq!(
            stable_path_with(&prev.join("tools/legacy-only.exe"), Some(&local_app_data), true),
            prev.join("tools/legacy-only.exe")
        );

        // Without Programs\Graffitty linked, fall back to standalone\current.
        let other_local = root.join("OtherLocalAppData");
        assert_eq!(
            stable_path_with(&prev.join("tools/gft.exe"), Some(&other_local), true),
            current.join("tools/gft.exe")
        );

        // Unrelated directories named `releases` never resolve to Programs\Graffitty.
        let unrelated = root.join("dev/releases/0.1.0/tools/gft.exe");
        std::fs::create_dir_all(unrelated.parent().unwrap()).unwrap();
        std::fs::write(&unrelated, "dev").unwrap();
        assert_eq!(
            stable_path_with(&unrelated, Some(&local_app_data), true),
            unrelated
        );

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn restart_uses_new_managed_server_and_preserves_unmanaged_servers() {
        let root = test_root("restart-resolution");
        let local_app_data = root.join("LocalAppData");
        let standalone = root.join(".graffitty/packages/standalone");
        let releases = standalone.join("releases");
        let prev = releases.join("0.0.16-aaa");
        let active = releases.join("0.0.17-bbb");
        for dir in [&prev, &active] {
            std::fs::create_dir_all(dir.join("tools")).unwrap();
            std::fs::write(dir.join("tools/gft.exe"), "gft").unwrap();
        }
        let current = standalone.join("current");
        let programs = local_app_data.join("Programs/Graffitty");
        create_dir_link(&current, &active);
        create_dir_link(&programs, &active);

        let new_cli = active.join("tools/gft.exe");
        let expected = programs.join("tools/gft.exe");

        // Absolute old release, removed release, moved-aside .old- binary, and
        // standalone\current all restart as the active Programs\Graffitty server.
        for recorded in [
            prev.join("tools/gft.exe"),
            releases.join("0.0.15-removed/tools/gft.exe"),
            programs.join("tools/gft.exe.old-1234-abcd"),
            current.join("tools/gft.exe"),
            programs.join("tools/gft.exe"),
        ] {
            assert_eq!(
                restart_executable_with(&recorded, &new_cli, Some(&local_app_data), true),
                expected,
                "recorded {}",
                recorded.display()
            );
        }

        // Unrelated unmanaged servers (dev builds, Godot regression installs) stay untouched.
        let dev_server = root.join("dev/target/debug/gft.exe");
        std::fs::create_dir_all(dev_server.parent().unwrap()).unwrap();
        std::fs::write(&dev_server, "dev").unwrap();
        assert_eq!(
            restart_executable_with(&dev_server, &new_cli, Some(&local_app_data), true),
            dev_server
        );
        let godot_server = local_app_data.join("Programs/Graffitty Godot/tools/gft.exe");
        std::fs::create_dir_all(godot_server.parent().unwrap()).unwrap();
        std::fs::write(&godot_server, "godot").unwrap();
        assert_eq!(
            restart_executable_with(&godot_server, &new_cli, Some(&local_app_data), true),
            godot_server
        );

        // An unmanaged CLI restarting a managed old release still uses the managed stable path,
        // never hijacking the server to the dev CLI.
        assert_eq!(
            restart_executable_with(&prev.join("tools/gft.exe"), &dev_server, Some(&local_app_data), true),
            expected
        );

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn windows_junction_is_detected_even_when_is_symlink_is_false() {
        let root = test_root("win-junction");
        let target = root.join("target");
        let junction = root.join("junction");
        std::fs::create_dir_all(&target).unwrap();
        create_dir_link(&junction, &target);
        assert!(
            !std::fs::symlink_metadata(&junction).unwrap().file_type().is_symlink(),
            "NTFS junctions are not reported as symlinks by std FileType::is_symlink"
        );
        assert!(is_directory_link(&junction));
        assert!(!is_directory_link(&target));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
