//! Locate the local Unix Chromium host used by the session server.
use std::{
    fs,
    path::{Path, PathBuf},
};

#[cfg(target_os = "macos")]
fn bundled_host(exe: &Path) -> Option<PathBuf> {
    // macOS may report the MacOS/gft symlink or its tools/gft target.
    let dir = exe.parent()?;
    let runtime = if dir.ends_with("Contents/MacOS") {
        dir.parent()?.join("Resources/graffitty")
    } else if dir.ends_with("Contents/Resources/graffitty/tools") {
        dir.parent()?.to_owned()
    } else {
        return None;
    };
    Some(runtime.join("Chromium GPU Host.app/Contents/MacOS/probe"))
}

pub fn executable() -> Result<PathBuf, Box<dyn std::error::Error>> {
    if let Some(path) = std::env::var_os("GRAFFITTY_CHROMIUM_HOST") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Ok(path);
        }
        return Err("GRAFFITTY_CHROMIUM_HOST does not point to a chromium host".into());
    }
    let exe = std::env::current_exe().ok();
    #[cfg(target_os = "macos")]
    if let Some(path) = exe.as_deref().and_then(bundled_host).filter(|p| p.is_file()) {
        return Ok(path);
    }
    let current = std::env::current_dir()?;
    let mut roots: Vec<PathBuf> = current.ancestors().take(5).map(Path::to_path_buf).collect();
    if let Some(exe) = exe {
        for parent in exe.ancestors().skip(1).take(5) {
            roots.push(parent.into());
        }
    }
    // A source build can be frozen outside the checkout for isolated tests.
    // Installed bundles above remain the first choice; the build-time checkout
    // is only a development fallback when its explicit host pointer exists.
    roots.push(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."));
    for root in roots {
        for directory in [root.join("dist"), root.clone()] {
            if let Ok(relative) = fs::read_to_string(directory.join("chromium-host-path.txt")) {
                let path = directory.join(relative.trim());
                if path.is_file() {
                    return Ok(path);
                }
            }
            let path = directory.join("Chromium GPU Host.app/Contents/MacOS/probe");
            if cfg!(target_os = "macos") && path.is_file() {
                return Ok(path);
            }
        }
    }
    let script = if cfg!(target_os = "macos") {
        "build.sh"
    } else {
        "build-linux.sh"
    };
    Err(format!(
        "GPU chromium host missing: build apps/server/chromium/{script} or set GRAFFITTY_CHROMIUM_HOST"
    )
    .into())
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn packaged_gui_and_both_gft_paths_find_the_same_host() {
        let contents = Path::new("/Apps/Graffitty.app/Contents");
        let expected = contents.join("Resources/graffitty/Chromium GPU Host.app/Contents/MacOS/probe");
        for entry in ["MacOS/Graffitty", "MacOS/gft", "Resources/graffitty/tools/gft"] {
            assert_eq!(bundled_host(&contents.join(entry)).as_ref(), Some(&expected));
        }
        assert_eq!(bundled_host(Path::new("/dev/target/release/gft")), None);
    }
}
