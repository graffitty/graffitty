//! Godot's PowerMonitor and TerminalHost power worlds: with `[power]`
//! enabled, a new window opens in the battery or external-power world, and
//! (with `follow_changes`) every window switches when the source changes.
use super::*;
use std::io::BufRead;
use std::process::{Child, Command, Stdio};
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
    // Godot's PowerSettings defaults: battery_world = "flat-2d", external_world = "flat-3d".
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

/// PowerMonitor._ready: reads the state once, then follows `--power-monitor`.
pub(super) fn start(cx: &mut App) {
    let Ok(cli) = cli_binary() else { return };
    let state = Command::new(&cli).arg("--power-state").output().ok()
        .and_then(|out| parse(String::from_utf8_lossy(&out.stdout).lines().next()?)).flatten();
    cx.set_global(Power(state));
    let Ok(mut child) = Command::new(&cli).arg("--power-monitor").stdout(Stdio::piped()).stderr(Stdio::null()).spawn() else { return };
    let Some(stdout) = child.stdout.take() else {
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

/// PowerMonitor.source_changed: a new known source switches each window
/// that follows changes; repeated or unknown states change nothing.
fn changed(state: Option<bool>, cx: &mut App) {
    let before = cx.try_global::<Power>().and_then(|p| p.0);
    cx.set_global(Power(state));
    let Some(on_battery) = state.filter(|now| before != Some(*now)) else { return };
    for handle in cx.windows().into_iter().filter_map(|w| w.downcast::<Desktop>()) {
        let _ = handle.update(cx, |ui, window, cx| {
            let follow = ui.settings.settings.power.as_ref().is_some_and(|p| p.follow_changes != Some(false));
            if let Some(world) = world_for(&ui.settings.settings, on_battery).filter(|_| follow) {
                // Automatic switches must not overwrite the user's menu choice.
                if super::world_state_file(cx).is_some_and(|file|
                    graffitty_client_config::world_startup::blocked(&file, &world.selection_path()))
                {
                    return;
                }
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
    use super::parse;

    #[test]
    fn only_an_available_source_is_known() {
        assert_eq!(parse(r#"{"available":true,"on_battery":true}"#), Some(Some(true)));
        assert_eq!(parse(r#"{"available":true,"on_battery":false}"#), Some(Some(false)));
        assert_eq!(parse(r#"{"available":false}"#), Some(None));
        assert_eq!(parse(r#"{"available":true}"#), Some(None));
        assert_eq!(parse("nonsense"), None);
    }
}
