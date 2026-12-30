//! PowerMonitor and TerminalHost power worlds: with `[power]` enabled, a
//! new window opens in the battery or external-power world, and (with
//! `follow_changes`) every window switches when the source changes.
use super::*;
use std::io::BufRead;
use std::process::{Child, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

/// PowerMonitor's known source: `Some(on_battery)`, or `None` while unknown.
#[derive(Default)]
pub(super) struct Power(pub Option<bool>);
impl Global for Power {}

/// Owns the spawned `gft --power-monitor` process and its reader thread so the
/// child is killed and reaped on shutdown or drop (PowerMonitor._exit_tree).
struct Monitor {
    child: Arc<Mutex<Option<Child>>>,
    reader: Option<JoinHandle<()>>,
}

impl Monitor {
    fn shutdown(&mut self) {
        if let Ok(mut guard) = self.child.lock()
            && let Some(mut child) = guard.take()
        {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl Global for Monitor {}

/// PowerMonitor._accept: `Some(Some(on_battery))` for a known source,
/// `Some(None)` for an unavailable one, `None` for a malformed line.
fn parse(line: &str) -> Option<Option<bool>> {
    let state: Value = serde_json::from_str(line).ok()?;
    let available = state["available"].as_bool()?;
    Some(state["on_battery"].as_bool().filter(|_| available))
}

/// Resolve power settings through the same world list as the menu.
pub(super) fn world_for(settings: &graffitty_client_config::config::Settings, on_battery: bool) -> Option<framing::World> {
    let power = settings.power.as_ref().filter(|p| p.enabled == Some(true))?;
    // PowerSettings defaults: battery_world = "flat-2d", external_world = "flat-3d".
    let path = if on_battery {
        power.battery_world.as_deref().unwrap_or("flat-2d")
    } else {
        power.external_world.as_deref().unwrap_or("flat-3d")
    };
    framing::World::from_path(path)
}

/// The world a new window starts in: the power world while the source is known.
pub(super) fn initial_world(settings: &graffitty_client_config::config::Settings, cx: &App) -> Option<framing::World> {
    world_for(settings, cx.try_global::<Power>()?.0?)
}

fn initial_source(success: bool, stdout: &[u8], watching: bool) -> Option<bool> {
    if !success || !watching { return None; }
    parse(String::from_utf8_lossy(stdout).lines().next()?)?
}

/// PowerMonitor._ready: reads the state once, then follows `--power-monitor`.
pub(super) fn start(cx: &mut App) {
    cx.set_global(Power(None));
    let Ok(cli) = cli_binary() else { return };
    let probe = graffitty_platform::spawn::quiet_command(&cli).arg("--power-state").output().ok();
    let mut monitor = graffitty_platform::spawn::quiet_command(&cli).arg("--power-monitor").stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok();
    let pipe = monitor.as_mut().and_then(|child| child.stdout.take());
    cx.set_global(Power(probe.and_then(|out| initial_source(out.status.success(), &out.stdout, pipe.is_some()))));
    let Some(mut child) = monitor else { return };
    let Some(stdout) = pipe else {
        let _ = child.kill();
        let _ = child.wait();
        return;
    };
    let child = Arc::new(Mutex::new(Some(child)));
    let reader_child = Arc::clone(&child);
    let (sender, receiver) = async_channel::unbounded();
    let reader = std::thread::spawn(move || {
        for line in std::io::BufReader::new(stdout).lines().map_while(Result::ok) {
            if let Some(state) = parse(&line) && sender.send_blocking(state).is_err() {
                break;
            }
        }
        let _ = sender.send_blocking(None);
        if let Ok(mut guard) = reader_child.lock()
            && let Some(mut child) = guard.take()
        {
            let _ = child.kill();
            let _ = child.wait();
        }
    });
    cx.set_global(Monitor { child, reader: Some(reader) });
    cx.on_app_quit(|cx| {
        stop(cx);
        async {}
    })
    .detach();
    cx.spawn(async move |cx| {
        while let Ok(state) = receiver.recv().await {
            let _ = cx.update(|cx| changed(state, cx));
        }
    })
    .detach();
}

/// PowerMonitor._exit_tree: kills and reaps `--power-monitor` and joins its reader thread.
pub(super) fn stop(cx: &mut App) {
    if cx.has_global::<Monitor>() {
        let _ = cx.remove_global::<Monitor>();
    }
}

/// The source to switch to: only a known one that differs from the last state.
fn new_source(before: Option<bool>, now: Option<bool>) -> Option<bool> {
    now.filter(|now| before != Some(*now))
}

/// The world an open window switches to, unless its settings keep the world
/// or that world failed to load twice.
fn world_after_change(
    settings: &graffitty_client_config::config::Settings,
    on_battery: bool,
    state_file: Option<&std::path::Path>,
) -> Option<framing::World> {
    settings.power.as_ref().filter(|p| p.follow_changes != Some(false))?;
    world_for(settings, on_battery).filter(|world| !state_file.is_some_and(|file|
        graffitty_client_config::world_startup::blocked(file, &world.selection_path())))
}

/// PowerMonitor.source_changed: a new known source switches each window
/// that follows changes; repeated or unknown states change nothing.
fn changed(state: Option<bool>, cx: &mut App) {
    let before = cx.try_global::<Power>().and_then(|p| p.0);
    cx.set_global(Power(state));
    let Some(on_battery) = new_source(before, state) else { return };
    for handle in cx.windows().into_iter().filter_map(|w| w.downcast::<Desktop>()) {
        let _ = handle.update(cx, |ui, window, cx| {
            let state_file = super::world_state_file(cx);
            if let Some(world) = world_after_change(&ui.settings.settings, on_battery, state_file.as_deref()) {
                // Automatic switches must not overwrite the user's menu choice.
                ui.world = world;
                ui.apply_world_settings();
                ui.sync_active_view_menu(window, cx);
                cx.notify();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{new_source, parse, world_after_change, world_for};

    fn settings(text: &str) -> graffitty_client_config::config::Settings {
        let path = std::path::Path::new("/config/client.toml");
        let document = graffitty_client_config::config::parse(text, path, &Default::default()).unwrap();
        graffitty_client_config::config::resolve_documents(vec![document], graffitty_client_config::bindings::Platform::Macos).unwrap().settings
    }

    #[test]
    fn the_world_switches_once_per_new_source() {
        let mut state = None;
        let mut switches = Vec::new();
        for now in [Some(true), Some(true), None, None, Some(false), Some(false), Some(true)] {
            switches.extend(new_source(state, now));
            state = now;
        }
        assert_eq!(switches, [true, false, true], "repeats and an unknown source switch nothing");
    }

    #[test]
    fn a_window_follows_the_source_only_when_its_settings_say_so() {
        let world = |text: &str, on_battery| world_after_change(&settings(text), on_battery, None).map(|w| w.path().to_owned());
        assert_eq!(world("[power]\nenabled = true", true).as_deref(), Some("flat-2d"));
        assert_eq!(world("[power]\nenabled = true", false).as_deref(), Some("flat-3d"));
        let swapped = "[power]\nenabled = true\nbattery_world = \"flat-3d\"\nexternal_world = \"flat-2d\"";
        assert_eq!(world(swapped, true).as_deref(), Some("flat-3d"));
        for off in ["", "[power]\nenabled = false", "[power]\nbattery_world = \"flat-2d\""] {
            assert_eq!(world(off, true), None, "{off:?}");
        }
        let startup_only = "[power]\nenabled = true\nfollow_changes = false";
        assert_eq!(world(startup_only, true), None);
        assert!(world_for(&settings(startup_only), true).is_some(), "a new window still starts in the power world");
    }

    #[test]
    fn a_world_that_failed_to_load_twice_is_not_switched_to() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("world-startup.json");
        let on = settings("[power]\nenabled = true");
        let world = world_for(&on, true).unwrap();
        let state = |attempts: u32| serde_json::json!({"loading": world.selection_path(), "attempts": attempts}).to_string();
        std::fs::write(&file, state(1)).unwrap();
        assert!(world_after_change(&on, true, Some(&file)).is_some());
        std::fs::write(&file, state(2)).unwrap();
        assert!(world_after_change(&on, true, Some(&file)).is_none());
        assert!(world_after_change(&on, false, Some(&file)).is_some(), "the other world still loads");
    }

    #[test]
    fn startup_needs_a_successful_probe_and_a_live_pipe() {
        let battery = br#"{"available":true,"on_battery":true}"#;
        assert_eq!(super::initial_source(true, battery, true), Some(true));
        assert_eq!(super::initial_source(false, battery, true), None);
        assert_eq!(super::initial_source(true, battery, false), None);
    }

    #[test]
    fn only_an_available_source_is_known() {
        assert_eq!(parse(r#"{"available":true,"on_battery":true}"#), Some(Some(true)));
        assert_eq!(parse(r#"{"available":true,"on_battery":false}"#), Some(Some(false)));
        assert_eq!(parse(r#"{"available":false}"#), Some(None));
        assert_eq!(parse(r#"{"available":true}"#), Some(None));
        assert_eq!(parse("nonsense"), None);
    }
}
