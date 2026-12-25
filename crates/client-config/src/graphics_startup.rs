//! Which renderer the app starts with, and what happens when one fails.
//!
//! The app saves a [`Startup`] before it opens its first window and again
//! after the first frame. A renderer that already drew on this driver needs no
//! watching. A new one is watched by a second process, which moves on to the
//! next renderer when the app dies first.
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Renderer {
    Direct3d,
    Vulkan,
    Opengl,
    /// Drawn by the CPU.
    Software,
    Metal,
}

impl Renderer {
    /// What to try on this system, best first.
    pub fn chain(os: &str) -> &'static [Self] {
        match os {
            "windows" => &[Self::Direct3d, Self::Vulkan, Self::Opengl, Self::Software],
            "macos" => &[Self::Metal],
            _ => &[Self::Vulkan, Self::Opengl, Self::Software],
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Direct3d => "Direct3D 12",
            Self::Vulkan => "Vulkan",
            Self::Opengl => "OpenGL",
            Self::Software => "CPU",
            Self::Metal => "Metal",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cause {
    /// The driver refused to open the window.
    Refused,
    /// The driver never answered.
    Timeout,
    /// The app ended before it drew anything.
    Exited,
}

impl Cause {
    /// A key of the localization catalog.
    pub fn text(self) -> &'static str {
        match self {
            Self::Refused => "Graphics driver initialization failed",
            Self::Timeout => "No startup progress",
            Self::Exited => "Early exit (cause unknown)",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Failure {
    pub renderer: Renderer,
    pub cause: Cause,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Startup {
    version: u8,
    /// The app version, the graphics cards and their drivers.
    fingerprint: String,
    renderer: Renderer,
    /// It has drawn a frame on this fingerprint.
    proven: bool,
    /// It draws with the CPU.
    pub software: bool,
    /// An app started and has not drawn yet.
    starting: bool,
    failures: Vec<Failure>,
    /// The user has read which renderer is in use.
    pub told: bool,
}

impl Startup {
    pub fn new(fingerprint: &str, chain: &[Renderer]) -> Self {
        Self {
            version: 1,
            fingerprint: fingerprint.into(),
            renderer: chain[0],
            proven: false,
            software: false,
            starting: false,
            failures: vec![],
            told: false,
        }
    }

    /// The saved one, or a fresh start on another app version or driver.
    pub fn load(path: &Path, fingerprint: &str, chain: &[Renderer]) -> Self {
        std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Self>(&bytes).ok())
            .filter(|saved| {
                saved.version == 1
                    && saved.fingerprint == fingerprint
                    && chain.contains(&saved.renderer)
            })
            .unwrap_or_else(|| Self::new(fingerprint, chain))
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let folder = path.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(folder)?;
        // Another window's app may read it meanwhile.
        let partial = path.with_extension(format!("{}.tmp", std::process::id()));
        std::fs::write(&partial, serde_json::to_vec(self)?)?;
        std::fs::rename(&partial, path)
    }

    pub fn renderer(&self) -> Renderer {
        self.renderer
    }

    pub fn failures(&self) -> &[Failure] {
        &self.failures
    }

    /// The app is about to open its first window. True: watch it. A proven
    /// renderer whose last app never drew is watched again, not given up:
    /// a power cut looks the same.
    pub fn begin(&mut self) -> bool {
        let watch = !self.proven || self.starting;
        self.starting = true;
        watch
    }

    /// The first frame is on screen.
    pub fn drew(&mut self, software: bool) {
        (self.proven, self.starting, self.software) = (true, false, software);
    }

    /// The app ends on purpose. True: it had not drawn yet.
    pub fn closed(&mut self) -> bool {
        std::mem::take(&mut self.starting)
    }

    /// Give up on the renderer. False when none is left.
    pub fn fail(&mut self, cause: Cause, chain: &[Renderer]) -> bool {
        self.failures.push(Failure { renderer: self.renderer, cause });
        (self.proven, self.starting, self.told) = (false, false, false);
        let next = chain.iter().find(|next| self.failures.iter().all(|failure| failure.renderer != **next));
        if let Some(next) = next {
            self.renderer = *next;
        }
        next.is_some()
    }

    /// Every renderer failed: the next launch tries them all again.
    pub fn start_over(&mut self, chain: &[Renderer]) {
        *self = Self::new(&self.fingerprint, chain);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINUX: &str = "linux";

    #[test]
    fn a_renderer_that_drew_is_watched_again_only_after_a_crash_or_a_driver_change() {
        let folder = tempfile::tempdir().unwrap();
        let (path, chain) = (folder.path().join("state/graphics.json"), Renderer::chain(LINUX));
        let mut first = Startup::load(&path, "driver 1", chain);
        assert!(first.begin(), "a new driver is watched");
        first.drew(false);
        first.save(&path).unwrap();
        let mut second = Startup::load(&path, "driver 1", chain);
        assert!(!second.begin(), "it drew before");
        second.save(&path).unwrap();
        // It died before drawing.
        let mut third = Startup::load(&path, "driver 1", chain);
        assert_eq!(third.renderer(), Renderer::Vulkan);
        assert!(third.begin());
        assert!(third.closed());
        assert!(!third.begin(), "closing the window is no crash");
        assert!(Startup::load(&path, "driver 2", chain).begin());
        std::fs::write(&path, "{").unwrap();
        assert_eq!(Startup::load(&path, "driver 1", chain), Startup::new("driver 1", chain));
    }

    #[test]
    fn failures_step_through_the_renderers_and_a_new_driver_starts_over() {
        let folder = tempfile::tempdir().unwrap();
        let (path, chain) = (folder.path().join("graphics.json"), Renderer::chain("windows"));
        let mut state = Startup::new("driver 1", chain);
        for next in [Renderer::Vulkan, Renderer::Opengl, Renderer::Software] {
            state.begin();
            assert!(state.fail(Cause::Exited, chain));
            assert_eq!(state.renderer(), next);
            assert!(state.begin(), "each is watched");
        }
        state.drew(true);
        state.save(&path).unwrap();
        let mut kept = Startup::load(&path, "driver 1", chain);
        assert_eq!((kept.renderer(), kept.software, kept.begin()), (Renderer::Software, true, false));
        assert_eq!(Startup::load(&path, "driver 2", chain).renderer(), Renderer::Direct3d);
        assert!(!kept.fail(Cause::Refused, chain), "none is left");
        assert_eq!(kept.failures().len(), 4);
        kept.start_over(chain);
        assert_eq!(kept, Startup::new("driver 1", chain));
    }
}
