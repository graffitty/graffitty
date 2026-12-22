//! Which saved floating-control layout a screen uses (FloatingLayoutProfile).
//!
//! The oriented physical screen names the profile, so cover/inner screens
//! and portrait/landscape each keep their own layout. The keyboard and the
//! app window never change it. Reverse orientations share a size and so a
//! profile. A desktop window has one profile: the unqualified base file,
//! which also seeds each new screen's profile.
//!
//! Adapters choose the size unit (GPUI logical points, Godot pixels) and the
//! file format; the key, the file name and the seeding rule live here.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The profile key for the oriented screen `[width, height]`: `"WxH"`,
/// rounded. No screen, or one under 1 × 1, is the desktop profile `""`.
pub fn key(screen: Option<[f32; 2]>) -> String {
    match screen {
        Some([w, h]) if w >= 1. && h >= 1. => format!("{}x{}", w.round(), h.round()),
        _ => String::new(),
    }
}

/// The file for profile `key`: `base` for the desktop profile, else
/// `<base>.display-<key>`.
pub fn path(base: &Path, key: &str) -> PathBuf {
    if key.is_empty() {
        return base.to_path_buf();
    }
    let mut name = OsString::from(base.as_os_str());
    name.push(".display-");
    name.push(key);
    PathBuf::from(name)
}

/// Where a profile with no saved file starts: a copy of the base layout,
/// for any screen profile. The desktop profile is the base itself.
pub fn seed(base: &Path, key: &str) -> Option<PathBuf> {
    (!key.is_empty()).then(|| base.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::{key, path, seed};
    use std::collections::BTreeSet;
    use std::path::Path;

    /// Cover and inner screens, each portrait and landscape.
    const SCREENS: [[f32; 2]; 4] = [[1080., 2520.], [2520., 1080.], [1968., 2184.], [2184., 1968.]];

    #[test]
    fn each_oriented_screen_has_its_own_profile() {
        let keys: BTreeSet<_> = SCREENS.iter().map(|s| key(Some(*s))).collect();
        assert_eq!(keys.len(), 4, "cover/inner × portrait/landscape: {keys:?}");
        assert_eq!(key(Some([1080., 2520.])), "1080x2520");
        assert_eq!(key(Some([2520., 1080.])), "2520x1080", "landscape is its own profile");
        // Logical sizes round, so one screen keeps one key.
        assert_eq!(key(Some([411.43, 914.29])), "411x914");
        assert_eq!(key(Some([411.5, 914.5])), "412x915");
    }

    #[test]
    fn desktop_and_missing_screens_use_the_base_profile() {
        assert_eq!(key(None), "");
        assert_eq!(key(Some([0., 0.])), "");
        assert_eq!(key(Some([0.6, 900.])), "");
        assert_eq!(key(Some([-1080., 2520.])), "");
        assert_eq!(key(Some([f32::NAN, 2520.])), "");
    }

    #[test]
    fn profile_files_sit_beside_the_base() {
        let base = Path::new("/config/touch-buttons.json");
        assert_eq!(path(base, ""), base, "desktop keeps its regular layout file");
        assert_eq!(path(base, "1080x2520"), Path::new("/config/touch-buttons.json.display-1080x2520"));
        // Godot's virtual paths take the same suffix.
        assert_eq!(path(Path::new("user://touch-menu.conf"), "2520x1080"), Path::new("user://touch-menu.conf.display-2520x1080"));
        let files: BTreeSet<_> = SCREENS.iter().map(|s| path(base, &key(Some(*s)))).collect();
        assert_eq!(files.len(), 4);
        assert!(!files.contains(base));
    }

    #[test]
    fn new_screen_profiles_seed_from_the_base() {
        let base = Path::new("/config/touch-buttons.json");
        assert_eq!(seed(base, "1080x2520").as_deref(), Some(base));
        assert_eq!(seed(base, ""), None, "the base never seeds itself");
    }
}
