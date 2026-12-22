//! Install Graffitty's entry in Antigravity's global `config/hooks.json`.
//! Only the `graffitty` key is ours. An edited entry is refused, never replaced.
use super::{OpenOptionsExt, Result, backup_path, fs, print_preview, resolved_path, write_config};
use serde_json::{Map, Value, json};
use std::path::Path;

const KEY: &str = "graffitty";
const EVENTS: [&str; 2] = ["PreInvocation", "Stop"];
const ARGS: &str = " internal agy-hook";

/// An absolute path that means the same quoted or not in any POSIX shell.
fn plain_path(path: &str) -> bool {
    path.starts_with('/') && path.bytes().all(|b| b.is_ascii_alphanumeric() || b"/._-+".contains(&b))
}

/// AGY may run hooks without the user's PATH, so prefer this executable. A path
/// that needs quoting (spaces, any Windows path) uses `gft` from PATH instead.
fn command(executable: Option<&Path>) -> String {
    let program = executable.and_then(Path::to_str).filter(|path| plain_path(path)).unwrap_or("gft");
    format!("{program}{ARGS}")
}

fn entry(command: &str) -> Value {
    Value::Object(EVENTS.map(|event| (event.to_owned(), json!([{"type":"command","command":command}]))).into_iter().collect())
}

/// Exactly what some Graffitty install wrote, perhaps from another path.
fn owned(value: &Value) -> bool {
    value["Stop"][0]["command"].as_str().is_some_and(|command| {
        command.strip_suffix(ARGS).is_some_and(|program| program == "gft" || plain_path(program))
            && *value == entry(command)
    })
}

fn parse(source: &str) -> Result<Map<String, Value>> {
    if source.trim().is_empty() { return Ok(Map::new()); }
    match serde_json::from_str(source)? {
        Value::Object(entries) => Ok(entries),
        _ => Err("Antigravity hooks.json must contain a JSON object".into()),
    }
}

fn update(before: &Map<String, Value>, command: &str, remove: bool) -> Result<Map<String, Value>> {
    let mut after = before.clone();
    if before.get(KEY).is_some_and(|value| !owned(value)) {
        return Err("The graffitty entry in hooks.json was edited. Review it manually.".into());
    }
    if remove { after.remove(KEY); } else { after.insert(KEY.into(), entry(command)); }
    Ok(after)
}

pub(crate) fn installed(root: &Path) -> bool {
    fs::read_to_string(root.join("config/hooks.json")).ok()
        .and_then(|s| parse(&s).ok())
        .is_some_and(|config| config.get(KEY).is_some_and(owned))
}

/// `root` is the Antigravity home that contains `config/`.
pub(crate) fn configure(root: &Path, apply: bool, status: bool, remove: bool) -> super::Result<()> {
    let executable = std::env::current_exe().ok().map(|exe| graffitty_platform::install::stable_path(&exe));
    configure_command(root, &command(executable.as_deref()), apply, status, remove)
}

fn configure_command(root: &Path, command: &str, apply: bool, status: bool, remove: bool) -> Result<()> {
    if status && (apply || remove) {
        return Err("--status cannot be combined with --apply or --remove".into());
    }
    if !root.is_dir() {
        return Err(format!("Antigravity home not found: {}", root.display()).into());
    }
    // Follow symlinks so a linked dotfile stays a link.
    let path = resolved_path(&root.join("config").join("hooks.json"))?;
    let dir = path.parent().ok_or("hooks.json has no parent directory")?;
    if apply && !remove { fs::create_dir_all(dir)?; }
    // Preview, status and removal of a missing file create nothing.
    let _lock = if apply && dir.is_dir() {
        let lock = fs::OpenOptions::new().read(true).write(true).create(true).truncate(false)
            .mode(0o600).open(dir.join(".graffitty-integration.lock"))?;
        lock.lock()?;
        Some(lock)
    } else {
        None
    };
    let original = match fs::read_to_string(&path) {
        Ok(source) => Some(source),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    let before = parse(original.as_deref().unwrap_or(""))?;
    println!("Config: {}", path.display());
    if status {
        return match before.get(KEY) {
            Some(value) if *value == entry(command) => {
                println!("Antigravity hooks installed.");
                Ok(())
            }
            Some(value) if owned(value) => Err("Antigravity hooks use another gft path. Repeat setup with --apply.".into()),
            Some(_) => Err("The graffitty entry in hooks.json was edited. Review it manually.".into()),
            None => Err("Antigravity hooks missing. Repeat setup with --apply.".into()),
        };
    }
    let after = update(&before, command, remove)?;
    if after == before {
        println!("No changes needed.");
        return Ok(());
    }
    let after = Value::Object(after);
    print_preview(&Value::Object(before), &after);
    if original.is_some() { println!("First backup: {}", backup_path(&path).display()); }
    if !apply {
        println!("No files changed. Repeat with --apply.");
        return Ok(());
    }
    write_config(&path, original.as_deref(), &(serde_json::to_string_pretty(&after)? + "\n"))?;
    println!("{} Antigravity hooks. Restart Antigravity and its shared server to load the change.",
        if remove { "Removed" } else { "Installed" });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const GFT: &str = "gft internal agy-hook";

    fn home(source: Option<&str>) -> (tempfile::TempDir, std::path::PathBuf) {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("config").join("hooks.json");
        if let Some(source) = source {
            fs::create_dir(path.parent().unwrap()).unwrap();
            fs::write(&path, source).unwrap();
        }
        (root, path)
    }
    fn read(path: &Path) -> Value {
        serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn only_paths_that_need_no_quoting_are_absolute() {
        assert_eq!(command(Some(Path::new("/opt/homebrew/bin/gft"))), "/opt/homebrew/bin/gft internal agy-hook");
        for path in ["/Users/a b/gft", "/tmp/$(id)/gft", "/tmp/a'b/gft", "/tmp/a;b/gft", "relative/gft", r"C:\Programs\gft.exe"] {
            assert_eq!(command(Some(Path::new(path))), GFT, "{path}");
        }
        assert_eq!(command(None), GFT);
    }

    #[test]
    fn preview_status_and_empty_removal_write_nothing() {
        let (root, path) = home(None);
        configure_command(root.path(), GFT, false, false, false).unwrap();
        configure_command(root.path(), GFT, true, false, true).unwrap();
        assert!(configure_command(root.path(), GFT, false, true, false).is_err());
        assert!(configure_command(root.path(), GFT, true, true, false).is_err());
        assert!(!path.parent().unwrap().exists());
        assert!(configure_command(&root.path().join("missing"), GFT, true, false, false).is_err());
    }

    #[test]
    fn install_and_remove_keep_other_entries_and_the_first_backup() {
        let source = r#"{"lint":{"enabled":false,"Stop":[{"type":"command","command":"lint"}]}}"#;
        let (root, path) = home(Some(source));
        for _ in 0..2 { configure_command(root.path(), GFT, true, false, false).unwrap(); }
        let hook = json!([{"type":"command","command":GFT}]);
        let mut expected: Value = serde_json::from_str(source).unwrap();
        expected[KEY] = json!({"PreInvocation":hook,"Stop":hook});
        assert_eq!(read(&path), expected);
        configure_command(root.path(), GFT, false, true, false).unwrap();
        // A moved executable reads as outdated, then is repaired in place.
        let moved = "/opt/gft internal agy-hook";
        assert!(configure_command(root.path(), moved, false, true, false).is_err());
        configure_command(root.path(), moved, true, false, false).unwrap();
        configure_command(root.path(), moved, false, true, false).unwrap();
        // Any Graffitty path can remove the entry.
        configure_command(root.path(), GFT, true, false, true).unwrap();
        assert_eq!(read(&path), serde_json::from_str::<Value>(source).unwrap());
        assert_eq!(fs::read_to_string(backup_path(&path)).unwrap(), source);
    }

    #[test]
    fn edited_entries_and_invalid_files_are_refused_unchanged() {
        let hook = json!([{"type":"command","command":GFT}]);
        for source in [
            json!({KEY:{"PreInvocation":hook,"Stop":hook,"enabled":false}}).to_string(),
            json!({KEY:{"Stop":hook}}).to_string(),
            json!({KEY:{"PreInvocation":hook,"Stop":[{"type":"command","command":"rm x; gft internal agy-hook"}]}}).to_string(),
            "[]".into(), "{broken".into(),
        ] {
            let (root, path) = home(Some(&source));
            for remove in [false, true] {
                assert!(configure_command(root.path(), GFT, true, false, remove).is_err(), "{source}");
            }
            assert_eq!(fs::read_to_string(&path).unwrap(), source);
            assert!(!backup_path(&path).exists());
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_file_stays_a_link() {
        let (root, path) = home(None);
        let target = root.path().join("dotfiles.json");
        fs::write(&target, "{}").unwrap();
        fs::create_dir(path.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&target, &path).unwrap();
        configure_command(root.path(), GFT, true, false, false).unwrap();
        assert!(fs::symlink_metadata(&path).unwrap().is_symlink());
        assert_eq!(read(&target)[KEY], entry(GFT));
    }
}
