use super::*;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

pub(super) struct Trial {
    expected: Vec<String>,
    observed: Vec<String>,
    custom: bool,
    last_progress: Instant,
}

impl Trial {
    pub fn load() -> Result<Self> {
        let dir = PathBuf::from(
            std::env::var_os("GRAFFITTY_TEST_EVIDENCE")
                .ok_or_else(|| anyhow::anyhow!("Missing agent shortcut evidence directory"))?,
        );
        let reference: Value = serde_json::from_slice(&std::fs::read(dir.join("godot.json"))?)?;
        let expected: Vec<String> = serde_json::from_value(reference["trace"].clone())?;
        anyhow::ensure!(
            expected.len() == 7,
            "Expected two complete three-agent cycles"
        );
        Ok(Self {
            expected,
            observed: Vec::new(),
            last_progress: Instant::now(),
            custom: std::env::args().any(|s| s == "--test-custom-keys"),
        })
    }

    pub fn step(&mut self, ui: &mut Desktop, win: &mut Window) -> Result<bool> {
        let index = self.observed.len();
        let id = ui.pane.map(pane_id::address);
        anyhow::ensure!(
            self.last_progress.elapsed() < Duration::from_secs(10),
            "expected {}, focused {id:?}, trace {:?}",
            self.expected[index],
            self.observed
        );
        if ui.frames.len() != 3
            || ui.sessions.as_array().is_none_or(|s| {
                s.iter()
                    .all(|w| w["agents"].as_array().is_none_or(|a| a.len() < 3))
            })
        {
            return Ok(false);
        }
        if id.as_ref() != Some(&self.expected[index]) {
            return Ok(false);
        }
        self.last_progress = Instant::now();
        self.observed.push(id.unwrap());
        println!("Agent focus {:?}", self.observed);
        if self.observed == self.expected {
            return Ok(true);
        }
        let RawWindowHandle::AppKit(view) = HasWindowHandle::window_handle(win)
            .map_err(|e| anyhow::anyhow!("{e}"))?
            .as_raw()
        else {
            anyhow::bail!("Expected macOS window")
        };
        unsafe extern "C" {
            fn gft_fixture_agent_key(view: *mut std::ffi::c_void, forward: bool, custom: bool);
        }
        unsafe {
            gft_fixture_agent_key(view.ns_view.as_ptr(), index < 3, self.custom);
        }
        Ok(false)
    }
}
