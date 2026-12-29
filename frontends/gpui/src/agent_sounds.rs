use super::*;
use graffitty_client_config::config::SoundsSection;
use graffitty_client_core::agents::{Agents, Input};
use rodio::{Decoder, Source};
use std::{collections::HashMap, io::Cursor, path::Path, sync::Arc};

gpui::actions!(view, [ToggleAgentSounds]);

pub(super) struct Sounds {
    pub enabled: bool,
    config: SoundsSection,
    config_dir: PathBuf,
    models: HashMap<(PathBuf, Option<u32>), Agents>,
    playing: Arc<()>,
}
impl Global for Sounds {}

pub(super) fn install(config: SoundsSection, file: &Path, cx: &mut App) {
    cx.set_global(Sounds {
        enabled: config.enabled.unwrap_or(true),
        config,
        config_dir: file.parent().unwrap_or(Path::new(".")).into(),
        models: HashMap::new(),
        playing: Arc::new(()),
    });
    cx.on_action(|_: &ToggleAgentSounds, cx| {
        let state = cx.global_mut::<Sounds>();
        state.enabled = !state.enabled;
        checkpoints::install(&cx.global::<language::Preference>().0, cx);
    });
}

pub(super) fn observe(ui: &Desktop, cx: &mut Context<Desktop>) {
    // Agents.refresh_body's `looking` vs `focused`: a Done sound is muted while
    // the agent's pane is on screen in a focused window (`looking`), distinct
    // from whether it is the focused pane (`focused`). Local read receipts are
    // projected before observing.
    if ui.messages.server_lost() { return; }
    let active = cx.active_window().map(|w| w.window_id());
    let mut views = vec![(
        ui.workspace.clone(),
        ui.panes_in_view().to_vec(),
        (!ui.background_server && active == Some(ui.host_window.window_id())).then_some(ui.pane).flatten(),
    )];
    let mut sibling_handles = Vec::new();
    // Every window gets the same catalog. Let one connection observe it in wire order.
    for handle in cx
        .windows()
        .into_iter()
        .filter_map(|w| w.downcast::<Desktop>())
    {
        if handle.window_id() == ui.host_window.window_id() {
            continue;
        }
        if let Ok(other) = handle.read(cx)
            && live_sound_peer(
                (&ui.connection.descriptor, ui.connection.server_pid),
                (&other.connection.descriptor, other.connection.server_pid),
                other.messages.server_lost(),
            )
        {
            // A window that shows the server hears it for the hidden ones.
            if ui.background_server || handle.window_id().as_u64() < ui.host_window.window_id().as_u64() {
                return;
            }
            views.push((
                other.workspace.clone(),
                other.panes_in_view().to_vec(),
                (active == Some(handle.window_id())).then_some(other.pane).flatten(),
            ));
            sibling_handles.push(handle);
        }
    }
    let mut inputs = Vec::new();
    let inventory = ui.attention.inventory.borrow().clone();
    for session in inventory.sessions.as_array().into_iter().flatten() {
        let Some(ws) = session["id"].as_str() else {
            continue;
        };
        for agent in session["agents"].as_array().into_iter().flatten() {
            let Some(id) = agent["pane"].as_u64() else {
                continue;
            };
            let looking = views
                .iter()
                .any(|(workspace, panes, _)| workspace == ws && panes.contains(&id));
            let focused = views
                .iter()
                .any(|(workspace, _, focused_pane)| workspace == ws && *focused_pane == Some(id));
            let mut agent = agent.clone();
            if !agent["attention"].is_null() {
                let mut projected = if ws == ui.workspace {
                    ui.projected_attention(&agent["attention"])
                } else {
                    agent["attention"].clone()
                };
                for handle in &sibling_handles {
                    if let Ok(other) = handle.read(cx)
                        && other.workspace == ws
                    {
                        projected = other.projected_attention(&projected);
                    }
                }
                agent["attention"] = projected;
            }
            if let Some(input) = catalog_input(&agent, ws, id, looking, focused, None) {
                inputs.push(input);
            }
        }
    }
    let state = cx.global_mut::<Sounds>();
    let model = state
        .models
        .entry((ui.connection.descriptor.clone(), ui.connection.server_pid))
        .or_default();
    let (_, alerts) = model.observe(inputs, chrono::Utc::now().timestamp() as u64);
    if state.enabled {
        for kind in alerts {
            state.play(&kind);
        }
    }
}

pub(super) fn catalog_input(
    agent: &Value,
    ws: &str,
    id: u64,
    looking: bool,
    focused: bool,
    group: Option<&String>,
) -> Option<Input> {
    let key = graffitty_protocol::pane_id::address(id);
    let mut input = agent.clone();
    input["id"] = json!(format!("{ws}/{key}"));
    input["key"] = json!(key);
    input["focused"] = json!(focused);
    input["looking"] = json!(looking);
    input["group"] = json!(group);
    serde_json::from_value(input).ok()
}

static SOUND_REPORTS: std::sync::Mutex<Vec<(bool, String)>> = std::sync::Mutex::new(Vec::new());

fn report_sound(warning: bool, message: String) {
    eprintln!("{message}");
    let mut guard = SOUND_REPORTS.lock().unwrap_or_else(|e| e.into_inner());
    guard.push((warning, message));
}

pub(crate) fn drain_reports() -> Vec<(bool, String)> {
    let mut guard = SOUND_REPORTS.lock().unwrap_or_else(|e| e.into_inner());
    std::mem::take(&mut *guard)
}

fn audio_unavailable(failure: &str) -> bool {
    failure.starts_with("No audio output device")
        || failure.starts_with("Unsupported audio output format: ")
}

impl Sounds {
    fn play(&self, kind: &str) {
        // The windowless test app (`e2e`) stays silent.
        if cfg!(all(feature = "e2e", not(target_os = "android"))) || Arc::strong_count(&self.playing) > 4 {
            return;
        }
        let slot = self.playing.clone();
        let custom = match kind {
            "blocked" => &self.config.blocked,
            "done" => &self.config.done,
            _ => return,
        }
        .as_deref()
        .filter(|p| !p.is_empty())
        .map(|p| self.config_dir.join(p));
        std::thread::spawn(move || {
            let _slot = slot;
            let custom = custom.and_then(|p| {
                let result = custom_sound(&p);
                match result {
                    Ok(sound) => Some(sound),
                    Err(e) => {
                        eprintln!("Could not load agent sound {}: {e}", p.display());
                        report_sound(true, "Could not load custom agent sound; using bundled sound".into());
                        None
                    }
                }
            });
            let sound = custom.map(Ok).unwrap_or_else(|| {
                let bundled =
                    include_bytes!("../sounds/agent-attention.ogg");
                Decoder::new(Cursor::new(bundled.as_slice())).map_err(anyhow::Error::from).and_then(decode)
            });
            match sound {
                Ok((frames, rate)) => {
                    if let Err(e) = graffitty_dictation_audio::attention_output::play(frames, rate)
                    {
                        let failure = e.to_string();
                        if !audio_unavailable(&failure) {
                            report_sound(false, format!("Attention sound: {failure}"));
                        } else {
                            eprintln!("Agent sound playback unavailable: {failure}");
                        }
                    }
                }
                Err(e) => {
                    eprintln!("Could not decode bundled agent sound: {e}");
                    report_sound(false, "Could not decode attention sound".into());
                }
            }
        });
    }
}

fn live_sound_peer(current: (&Path, Option<u32>), peer: (&Path, Option<u32>), lost: bool) -> bool {
    !lost && current == peer
}

fn custom_sound(path: &Path) -> anyhow::Result<(Vec<[f32; 2]>, u32)> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NONBLOCK | libc::O_NOCTTY);
    let file = options.open(path)?;
    anyhow::ensure!(file.metadata()?.is_file(), "Expected a regular sound file");
    decode(Decoder::try_from(file)?)
}

fn decode(mut sound: impl Source<Item = f32>) -> anyhow::Result<(Vec<[f32; 2]>, u32)> {
    let rate = sound.sample_rate();
    let channels = usize::from(sound.channels());
    anyhow::ensure!((1..=384_000).contains(&rate) && (1..=32).contains(&channels), "Unsupported sound format");
    let mut frames = Vec::new();
    for _ in 0..rate * 10 {
        let Some(left) = sound.next() else { break };
        let right = if channels > 1 {
            sound.next().unwrap_or(left)
        } else {
            left
        };
        for _ in 2..channels {
            sound.next();
        }
        frames.push([left, right]);
    }
    Ok((frames, rate))
}

#[cfg(test)]
mod tests {
    use super::{custom_sound, decode, live_sound_peer, Path, Source};

    struct TestSource {
        rate: u32,
        channels: u16,
    }

    impl Iterator for TestSource {
        type Item = f32;

        fn next(&mut self) -> Option<f32> {
            Some(0.25)
        }
    }

    impl Source for TestSource {
        fn current_span_len(&self) -> Option<usize> {
            None
        }

        fn channels(&self) -> u16 {
            self.channels
        }

        fn sample_rate(&self) -> u32 {
            self.rate
        }

        fn total_duration(&self) -> Option<std::time::Duration> {
            None
        }
    }

    #[test]
    fn playback_owner_only_considers_live_siblings_of_the_same_server() {
        let connection = (Path::new("shared"), Some(1));
        assert!(live_sound_peer(connection, connection, false));
        assert!(!live_sound_peer(connection, connection, true));
        assert!(!live_sound_peer(connection, (connection.0, Some(2)), false));
        assert!(!live_sound_peer(connection, (Path::new("other"), Some(1)), false));
    }

    #[test]
    fn custom_audio_decodes_a_regular_file_with_bounded_duration() {
        use std::io::Write;
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(include_bytes!("../sounds/agent-attention.ogg")).unwrap();
        file.flush().unwrap();
        let (frames, rate) = custom_sound(file.path()).unwrap();
        assert!(!frames.is_empty() && frames.len() <= rate as usize * 10);
        assert!(custom_sound(file.path().parent().unwrap()).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn custom_audio_rejects_fifo_without_blocking() {
        use std::{ffi::CString, os::unix::ffi::OsStrExt};
        let dir = tempfile::tempdir().unwrap();
        let fifo = dir.path().join("alert.fifo");
        let c_path = CString::new(fifo.as_os_str().as_bytes()).unwrap();
        let rc = unsafe { libc::mkfifo(c_path.as_ptr(), 0o600 as libc::mode_t) };
        assert_eq!(rc, 0, "mkfifo failed: {}", std::io::Error::last_os_error());
        assert!(custom_sound(&fifo).is_err());
    }

    #[test]
    fn decode_enforces_format_and_duration_bounds() {
        for (rate, channels) in [(0, 2), (384_001, 2), (u32::MAX, 2), (48_000, 0), (48_000, 33)] {
            assert!(decode(TestSource { rate, channels }).is_err(), "expected error for {rate} Hz, {channels} ch");
        }
        let (frames, rate) = decode(TestSource { rate: 800, channels: 3 }).unwrap();
        assert_eq!(rate, 800);
        assert_eq!(frames.len(), 8_000);
        assert_eq!(frames[0], [0.25, 0.25]);
    }

    #[test]
    fn missing_audio_output_is_not_an_error() {
        for failure in [
            "No audio output device",
            "No audio output device: snd_pcm_open failed (EHOSTDOWN)",
            "Unsupported audio output format: I24",
        ] {
            assert!(super::audio_unavailable(failure), "expected quiet: {failure}");
        }
        for failure in [
            "Audio stream failed",
            "Unsupported audio output format",
            "no audio output device",
        ] {
            assert!(!super::audio_unavailable(failure), "expected error: {failure}");
        }
    }
}
