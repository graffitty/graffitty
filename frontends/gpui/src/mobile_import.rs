//! Import missing files once on the first launch with native storage.
use std::{fs, io, path::Path};

const MARKER: &str = ".native-folders-imported";

pub(super) fn import(home: &Path, support: &Path, ios: bool) -> io::Result<()> {
    let marker = support.join(MARKER);
    if marker.try_exists()? {
        return Ok(());
    }
    fs::create_dir_all(support)?;
    for (kind, old) in [
        ("config", ".config"),
        ("data", ".local/share"),
        ("state", ".local/state"),
    ] {
        let dest = support.join(kind);
        copy_missing(&home.join(old).join("graffitty"), &dest)?;
        if ios {
            copy_missing(&home.join("Documents").join(kind), &dest)?;
        }
    }
    // Finish only after every file succeeds. A retry skips already published files.
    fs::write(marker, [])
}

fn copy_missing(src: &Path, dest: &Path) -> io::Result<()> {
    match fs::symlink_metadata(src) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    }
    if dest.try_exists()? && !dest.symlink_metadata()?.is_dir() {
        return Ok(());
    }
    fs::create_dir_all(dest)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let name = entry.file_name();
        let target = dest.join(&name);
        let kind = entry.file_type()?;
        if kind.is_dir() {
            if name != "server-fonts" {
                copy_missing(&entry.path(), &target)?;
            }
        } else if kind.is_file()
            && !target.try_exists()?
            && name != "graffitty-gpui.log"
            && name != "graffitty-gpui.log.1"
        {
            let mut tmp = tempfile::NamedTempFile::new_in(dest)?;
            io::copy(&mut fs::File::open(entry.path())?, &mut tmp)?;
            tmp.persist_noclobber(target).map_err(|e| e.error)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, relative: &str, text: &str) {
        let file = root.join(relative);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }

    #[test]
    fn imports_once_on_both_platforms_without_overwriting_or_resurrecting() {
        for ios in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let home = dir.path();
            let support = if ios {
                home.join("Library/Application Support")
            } else {
                home.to_owned()
            };
            write(home, ".config/graffitty/client.toml", "old");
            write(home, ".local/share/graffitty/mods/m", "mod");
            write(
                home,
                ".local/state/graffitty/remote-connections.json",
                "servers",
            );
            write(home, "Documents/state/remote-views.json", "views");
            write(home, "Documents/state/remote-connections.json", "older");
            write(home, ".local/state/graffitty/server-fonts/a", "cache");
            write(&support, "config/client.toml", "new");
            import(home, &support, ios).unwrap();
            assert_eq!(
                fs::read_to_string(support.join("config/client.toml")).unwrap(),
                "new"
            );
            assert_eq!(
                fs::read_to_string(support.join("data/mods/m")).unwrap(),
                "mod"
            );
            assert_eq!(support.join("state/remote-views.json").exists(), ios);
            assert!(!support.join("state/server-fonts").exists());
            let servers = support.join("state/remote-connections.json");
            assert_eq!(fs::read_to_string(&servers).unwrap(), "servers");
            fs::remove_file(&servers).unwrap();
            import(home, &support, ios).unwrap();
            assert!(!servers.exists());
            assert!(
                home.join(".local/state/graffitty/remote-connections.json")
                    .exists()
            );
        }
    }
}

#[cfg(all(unix, test))]
#[test]
fn failed_import_retries_without_following_links() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let support = home.join("support");
    fs::create_dir_all(home.join("Documents/state")).unwrap();
    fs::write(home.join("Documents/state/servers"), "saved").unwrap();
    symlink(home, home.join("Documents/state/link")).unwrap();
    fs::write(&support, "blocked").unwrap();
    assert!(import(home, &support, true).is_err());
    fs::remove_file(&support).unwrap();
    import(home, &support, true).unwrap();
    assert!(support.join("state/servers").exists());
    assert!(!support.join("state/link").exists());
}
