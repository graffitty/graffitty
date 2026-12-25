//! The text size chosen last, which new terminals start with. It sits beside
//! the server descriptor so that it survives a server restart, and never
//! touches the user's configuration.
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Recent {
    version: u32,
    font_size: u16,
    /// The configured size when `font_size` was chosen.
    configured_size: u16,
}

fn path(descriptor: &Path) -> PathBuf {
    descriptor.with_extension("recent.json")
}

/// The saved size. A missing or invalid file means the `configured` size, and
/// so does one from before the user changed that setting.
pub fn load(descriptor: &Path, configured: u16) -> Option<u16> {
    let recent: Recent = serde_json::from_slice(&std::fs::read(path(descriptor)).ok()?).ok()?;
    (recent.version == VERSION && recent.configured_size == configured && (1..=72).contains(&recent.font_size)).then_some(recent.font_size)
}

/// Saves `size`, chosen over the `configured` one, or forgets it. The terminal already has its new size, so a
/// failure is only logged.
pub fn save(descriptor: &Path, size: Option<u16>, configured: u16) {
    let path = path(descriptor);
    let saved = match size {
        Some(font_size) => serde_json::to_vec(&Recent { version: VERSION, font_size, configured_size: configured })
            .map_err(std::io::Error::from)
            .and_then(|bytes| crate::owner_state::write_atomic(&path, &bytes)),
        None => match std::fs::remove_file(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        },
    };
    if let Err(error) = saved {
        eprintln!("Could not save the recent font size: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_size_survives_and_invalid_files_are_ignored() {
        let directory = tempfile::tempdir().unwrap();
        let descriptor = directory.path().join("server.json");
        assert_eq!(load(&descriptor, 14), None);
        save(&descriptor, Some(19), 14);
        assert_eq!(load(&descriptor, 14), Some(19));
        assert_eq!(load(&descriptor, 16), None, "a changed setting wins");
        for invalid in [
            "", "{}", r#"{"version":1,"font_size":19}"#,
            r#"{"version":1,"font_size":0,"configured_size":14}"#,
            r#"{"version":1,"font_size":73,"configured_size":14}"#,
            r#"{"version":2,"font_size":19,"configured_size":14}"#,
        ] {
            std::fs::write(path(&descriptor), invalid).unwrap();
            assert_eq!(load(&descriptor, 14), None, "{invalid}");
        }
        save(&descriptor, None, 14);
        assert!(!path(&descriptor).exists());
        save(&descriptor, None, 14);
    }
}
