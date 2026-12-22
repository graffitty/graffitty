//! Remove this startup conversion on 2027-01-22 (AGENTS.md).
use crate::{config, remembered};
use std::{fs, io::Write, path::Path};
use toml_edit::{DocumentMut, Item, Table, TableLike};

/// Fill missing leaves only. A new value wins even if it is false or zero.
fn fill(item: &mut Item, old: &dyn TableLike) {
    let inline = item.is_inline_table();
    let target = item.as_table_like_mut().unwrap();
    for (key, value) in old.iter() {
        if let Some(existing) = target.get_mut(key) {
            if existing.is_table_like()
                && let Some(from) = value.as_table_like()
            {
                fill(existing, from);
            }
        } else {
            target.insert(key, moved(value.clone(), inline));
        }
    }
}

// A trailing comment must end before the next comma or closing brace.
fn moved(mut item: Item, inline: bool) -> Item {
    if inline
        && let Some(value) = item.as_value_mut()
        && let Some(suffix) = value.decor().suffix().and_then(|s| s.as_str())
        && suffix.contains('#')
        && !suffix.ends_with('\n')
    {
        let suffix = format!("{suffix}\n");
        value.decor_mut().set_suffix(suffix);
    }
    item
}

fn convert(source: &str) -> Result<Option<String>, String> {
    if !source.contains("effects") && !source.contains('\\') {
        return Ok(None);
    }
    let mut doc = source.parse::<DocumentMut>().map_err(|e| e.to_string())?;
    let Some(terminal) = doc.get_mut("terminal").and_then(Item::as_table_like_mut) else {
        return Ok(None);
    };
    let Some(old) = terminal.remove("effects") else {
        return Ok(None);
    };
    let from = old
        .as_table_like()
        .ok_or("terminal.effects must be a table")?;
    if terminal.is_empty() {
        doc.remove("terminal");
    }
    let effects = doc.entry("effects").or_insert_with(|| {
        let mut table = Table::new();
        table.set_implicit(true);
        Item::Table(table)
    });
    let inline = effects.is_inline_table();
    let effects = effects
        .as_table_like_mut()
        .ok_or("effects must be a table")?;
    if let Some(current) = effects.get_mut("terminal") {
        if !current.is_table_like() {
            return Err("effects.terminal must be a table".into());
        }
        fill(current, from);
    } else {
        effects.insert("terminal", moved(old, inline));
    }
    let output = doc.to_string();
    Ok(Some(if source.contains("\r\n") {
        output.replace("\r\n", "\n").replace('\n', "\r\n")
    } else {
        output
    }))
}

fn replace(path: &Path, original: &str, updated: &str, is_state: bool) -> std::io::Result<()> {
    // Keep symlinks to dotfiles intact. Never overwrite a concurrent edit.
    let path = path.canonicalize()?;
    let _guard = is_state.then(|| remembered::lock_file(&path)).transpose()?;
    let meta = fs::metadata(&path)?;
    if !meta.is_file() || meta.permissions().readonly() {
        return Err(std::io::ErrorKind::PermissionDenied.into());
    }
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
    tmp.write_all(updated.as_bytes())?;
    tmp.as_file().set_permissions(meta.permissions())?;
    tmp.as_file().sync_all()?;
    if fs::read_to_string(&path)? != original {
        return Err(std::io::Error::other(
            "configuration changed during upgrade",
        ));
    }
    tmp.persist(path)?;
    Ok(())
}

/// A UI save can precede startup conversion. Keep valid choices even if
/// the remembered file contains a stale scalar where a table belongs.
pub(crate) fn normalize_state(table: &mut toml::Table) {
    let Some(old) = table
        .get_mut("terminal")
        .and_then(toml::Value::as_table_mut)
        .and_then(|terminal| terminal.remove("effects"))
    else {
        return;
    };
    let mut merged = old.as_table().cloned().unwrap_or_default();
    let effects = table
        .entry("effects")
        .or_insert_with(|| toml::Table::new().into());
    if !effects.is_table() {
        *effects = toml::Table::new().into();
    }
    let effects = effects.as_table_mut().unwrap();
    if let Some(toml::Value::Table(current)) = effects.remove("terminal") {
        config::merge(&mut merged, current);
    }
    if !merged.is_empty() {
        effects.insert("terminal".into(), merged.into());
    }
}

/// Read-only installations can still launch during the grace period.
pub(crate) fn read(path: &Path, is_state: bool) -> Result<String, String> {
    let error = |e: String| format!("{}: {e}", path.display());
    let source = fs::read_to_string(&path).map_err(|e| error(e.to_string()))?;
    let Some(updated) = convert(&source).map_err(error)? else {
        return Ok(source);
    };
    let table = updated
        .parse::<toml::Table>()
        .map_err(|e| error(e.to_string()))?;
    if is_state {
        config::validate_document(&remembered::layer(&updated)).map_err(error)?;
    } else {
        config::validate_document(&table).map_err(error)?;
    }
    if let Err(e) = replace(path, &source, &updated, is_state) {
        eprintln!("{}: using converted effects in memory: {e}", path.display());
    }
    Ok(updated)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bindings::Platform;

    #[test]
    fn startup_rewrites_both_files_once_and_preserves_overrides() {
        let dir = tempfile::tempdir().unwrap();
        let client = dir.path().join("client.toml");
        let state = dir.path().join("remembered.toml");
        fs::write(&client, "# keep me\n[terminal]\nfont_size = 14 # text\n[terminal.effects.cursor_trail]\nstyle = 'blaze'\ndelay_ms = 3\n[effects.terminal.cursor_trail]\ndelay_ms = 0\n[effects]\nprofile = 'off'\n").unwrap();
        fs::write(&state, "[terminal.effects.typing_particles]\namount = 8\n[docks]\nwidth = 150\n[windows.left]\nversion = 1\n").unwrap();
        let load = || {
            remembered::load(
                std::slice::from_ref(&client),
                Some(&state),
                Platform::Linux,
                &config::Dirs::default(),
            )
            .unwrap()
            .settings
        };
        let settings = load();
        assert_eq!(settings.terminal.unwrap().font_size, Some(14));
        let fx = settings.effects.unwrap();
        assert_eq!(fx.profile.as_deref(), Some("off"));
        let terminal = fx.terminal.unwrap();
        assert_eq!(terminal.typing_particles.unwrap().amount, Some(8));
        let trail = terminal.cursor_trail.unwrap();
        assert_eq!(trail.delay_ms, Some(0));
        assert!(trail.style.is_some());
        let text = fs::read_to_string(&client).unwrap();
        assert!(text.contains("# keep me") && text.contains("# text"));
        assert!(!text.contains("terminal.effects"));
        let state_text = fs::read_to_string(&state).unwrap();
        assert!(state_text.contains("[effects.terminal.typing_particles]"));
        assert!(!state_text.contains("terminal.effects"));
        assert_eq!(remembered::Layout::read(&state).windows.len(), 1);
        assert!(convert(&text).unwrap().is_none());
        load();
        assert_eq!(fs::read_to_string(client).unwrap(), text);
        assert_eq!(fs::read_to_string(state).unwrap(), state_text);
    }

    #[test]
    fn handles_dotted_inline_and_quoted_keys() {
        for input in [
            "terminal.effects.typing_particles.amount = 7\n",
            "[terminal]\neffects.typing_particles.amount = 7\n",
            "terminal = { effects = {typing_particles = {amount = 7}} }\n",
            "['terminal'.'effects'.typing_particles]\namount = 7\n",
            "effects = { profile = 'off' }\n[terminal.effects.typing_particles]\namount = 7\n",
            "effects.profile = 'off'\n[terminal.effects.typing_particles]\namount = 7\n",
            "[effects]\nprofile = 'off'\n[terminal.effects.typing_particles]\namount = 7\n",
        ] {
            let updated = convert(input).unwrap().unwrap();
            let doc = updated
                .parse::<toml::Table>()
                .unwrap_or_else(|e| panic!("{updated}: {e}"));
            assert_eq!(
                doc["effects"]["terminal"]["typing_particles"]["amount"].as_integer(),
                Some(7),
                "{updated}"
            );
            assert!(!doc.contains_key("terminal"));
        }
    }

    #[test]
    fn invalid_config_is_never_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("client.toml");
        for source in [
            "[terminal.effects",
            "[terminal.effects.typing_particles]\namount = -1",
        ] {
            fs::write(&path, source).unwrap();
            assert!(read(&path, false).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), source);
        }
    }

    #[test]
    fn state_save_before_load_keeps_old_choices() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("remembered.toml");
        fs::write(&path, "[terminal.effects.typing_particles]\namount=7\n").unwrap();
        remembered::remember_touch_scroll_fingers(&path, 3).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains("terminal.effects"));
        assert_eq!(
            remembered::layer(&text)["effects"]["terminal"]["typing_particles"]["amount"]
                .as_integer(),
            Some(7)
        );
    }

    #[cfg(unix)]
    #[test]
    fn follows_symlinks_and_leaves_readonly_files_intact() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("actual");
        let link = dir.path().join("client.toml");
        let old = "[terminal.effects.typing_particles]\namount=7\n";
        fs::write(&path, old).unwrap();
        symlink(&path, &link).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o400)).unwrap();
        assert!(read(&link, false).unwrap().contains("effects.terminal"));
        assert_eq!(fs::read_to_string(&path).unwrap(), old);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        read(&link, false).unwrap();
        assert!(link.is_symlink());
        assert!(
            fs::read_to_string(&path)
                .unwrap()
                .contains("effects.terminal")
        );
        assert_eq!(
            fs::metadata(path).unwrap().permissions().mode() & 0o777,
            0o640
        );
    }

    #[test]
    fn inline_destination_preserves_trailing_comments() {
        for source in [
            "[effects]\nterminal = {cursor_trail = {delay_ms=0}}\n[terminal.effects.cursor_trail]\nstyle='blaze' # keep\n",
            "effects = {profile='off'}\n[terminal]\neffects = {typing_particles={amount=7}} # keep\n",
        ] {
            let updated = convert(source).unwrap().unwrap();
            assert!(updated.contains("# keep"));
            let table = updated.parse::<toml::Table>().unwrap();
            config::validate_document(&table).unwrap();
            assert!(table["effects"]["terminal"].is_table());
        }
    }

    #[test]
    fn stale_effects_do_not_block_layout_updates() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("remembered.toml");
        fs::write(&path, "[terminal]\neffects=1\n[docks]\nwidth=320\n").unwrap();
        assert!(remembered::Layout::read(&path).docks.is_some());
        remembered::save_layout(
            &path,
            None,
            Some(("right", toml::Value::Table(Default::default()))),
        )
        .unwrap();
        assert!(
            remembered::Layout::read(&path)
                .windows
                .contains_key("right")
        );
        assert_eq!(
            fs::read_to_string(&path)
                .unwrap()
                .parse::<toml::Table>()
                .unwrap()["terminal"]["effects"]
                .as_integer(),
            Some(1)
        );
        remembered::remember_touch_scroll_fingers(&path, 3).unwrap();
        assert!(
            remembered::Layout::read(&path)
                .windows
                .contains_key("right")
        );
        fs::write(
            &path,
            "effects=1\n[terminal.effects.typing_particles]\namount=7\n",
        )
        .unwrap();
        remembered::remember_touch_scroll_fingers(&path, 3).unwrap();
        let table = remembered::layer(&fs::read_to_string(&path).unwrap());
        assert_eq!(
            table["effects"]["terminal"]["typing_particles"]["amount"].as_integer(),
            Some(7)
        );
    }
}
