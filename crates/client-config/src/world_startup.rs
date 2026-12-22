//! Per-device selection and interrupted world loads. Keep saved IDs separate
//! from config paths so a preset never becomes a filesystem search root.
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Default, Serialize, Deserialize)]
struct State {
    selected: Option<String>,
    loading: Option<String>,
    attempts: u8,
    owner: Option<u32>,
}

fn read(file: &Path) -> State {
    fs::read(file)
        .ok()
        .and_then(|data| serde_json::from_slice(&data).ok())
        .unwrap_or_default()
}

fn save(file: &Path, state: &State) -> std::io::Result<()> {
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = file.with_extension(format!("{}.tmp", std::process::id()));
    fs::write(&tmp, serde_json::to_vec(state)?)?;
    fs::rename(tmp, file)
}

pub fn selected(file: &Path, configured: Option<&str>) -> Option<String> {
    configured
        .map(str::to_owned)
        .or_else(|| read(file).selected)
}

pub fn choose(file: &Path, selection: String) -> std::io::Result<()> {
    let mut state = read(file);
    if state.loading.as_ref() == Some(&selection) {
        state = State::default();
    }
    state.selected = Some(selection);
    save(file, &state)
}

pub fn blocked(file: &Path, selection: &str) -> bool {
    let state = read(file);
    state.loading.as_deref() == Some(selection)
        && state.attempts >= 2
        && state.owner != Some(std::process::id())
}

/// Normal window close and a successful first render both disarm the marker.
/// Process termination during loading leaves it for the next launch.
pub struct Loading(PathBuf, String);

impl Loading {
    pub fn begin(file: &Path, selection: String) -> std::io::Result<Option<Self>> {
        let mut state = read(file);
        let same = state.loading.as_ref() == Some(&selection);
        if same && state.owner == Some(std::process::id()) {
            return Ok(None);
        }
        state.attempts = if same {
            state.attempts.saturating_add(1)
        } else {
            1
        };
        state.loading = Some(selection.clone());
        state.owner = Some(std::process::id());
        save(file, &state)?;
        Ok(Some(Self(file.to_owned(), selection)))
    }
}

impl Drop for Loading {
    fn drop(&mut self) {
        let state = read(&self.0);
        if state.loading.as_ref() == Some(&self.1) && state.owner == Some(std::process::id()) {
            let _ = save(
                &self.0,
                &State {
                    selected: state.selected,
                    ..Default::default()
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_config_wins_and_two_interrupted_loads_block_only_that_world() {
        let file = std::env::temp_dir().join(format!("world-startup-{}.json", std::process::id()));
        let id = "harbor/night";
        choose(&file, id.into()).unwrap();
        assert_eq!(selected(&file, None).as_deref(), Some(id));
        assert_eq!(selected(&file, Some("flat-3d")).as_deref(), Some("flat-3d"));
        for _ in 0..3 {
            drop(Loading::begin(&file, id.into()).unwrap());
        }
        assert_eq!(read(&file).attempts, 0);
        for count in 1..=2 {
            let guard = Loading::begin(&file, id.into()).unwrap();
            assert!(Loading::begin(&file, id.into()).unwrap().is_none());
            let mut state = read(&file);
            state.owner = Some(0);
            save(&file, &state).unwrap();
            drop(guard);
            assert_eq!(blocked(&file, id), count == 2);
            assert!(!blocked(&file, "harbor/day"));
        }
        choose(&file, id.into()).unwrap();
        assert!(!blocked(&file, id));
        fs::remove_file(file).unwrap();
    }
}
