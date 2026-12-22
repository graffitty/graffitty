//! Transfer race: another client moves the focused pane's tab to a new
//! session while GPUI still shows it. Reproduces the stale pane requests
//! and counts the errors the user sees.
//!
//! Opt-in second mode of the workspace repeat trial:
//! `GRAFFITTY_TEST_WORKSPACE_REPEAT=<rounds>` plus
//! `GRAFFITTY_TEST_WORKSPACE_REPEAT_MODE=transfer`. Without the mode
//! variable the default switch rounds run unchanged.
//! Driven by `tests/gpui/workspace_transfer_race_probe.py`.
//!
//! Each round:
//! 1. Settles on the session with a ready, focused pane.
//! 2. Barrier, bounded by `BARRIER_TIMEOUT`, on the GPUI main thread. No
//!    await, so GPUI cannot poll the server's new topology:
//!    - writes `transfer-race-ready-NN.json` with the focused pane;
//!    - the probe's source client adds a spare tab and moves that pane's
//!      tab to a new session; the destination client attaches there;
//!    - the probe writes `transfer-race-go-NN.json`.
//! 3. Still before any poll, drives the moved pane through the normal user
//!    paths, guards included: key presses through the window, a paste, an
//!    Appearance theme change and an asset flush. GPUI has not seen the move
//!    yet, so those guards still allow the pane.
//! 4. Lets GPUI poll. Waits until it drops the moved pane and settles on
//!    another pane, then drains the server's error replies for `DRAIN`.
//! 5. Counts the errors the user can see: "Session is not in this
//!    workspace" in the Messages panel. The server log records every
//!    rejection separately; the probe compares the two.
//! 6. Positive control: types `echo raceokNN` into the newly focused pane.
//!
//! Writes `workspace-transfer-race.json`.

use super::{change_theme, draw, ready_pane, round_colour, type_keys, SETTLE_TICKS};
use gpui::*;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub(super) const MODE: &str = "transfer";
pub(super) const RESULT: &str = "workspace-transfer-race.json";
/// The server's text for a pane that lives in another session.
pub(super) const FORBIDDEN: &str = "Session is not in this workspace";
/// How long the main thread waits for the probe at the barrier.
const BARRIER_TIMEOUT: Duration = Duration::from_secs(20);
const BARRIER_POLL: Duration = Duration::from_millis(5);
const ROUND_TIMEOUT: Duration = Duration::from_secs(30);
/// After GPUI drops the moved pane, time for the error replies to arrive.
const DRAIN: Duration = Duration::from_millis(1500);
const FRAME_INTERVAL: Duration = Duration::from_millis(8);

pub(super) fn ready_file(round: u32) -> String {
    format!("transfer-race-ready-{round:02}.json")
}
pub(super) fn go_file(round: u32) -> String {
    format!("transfer-race-go-{round:02}.json")
}
/// Typed into the moved pane at the barrier; never Enter.
pub(super) fn stale_text(round: u32) -> String {
    format!("echo racestale{round:02}")
}
pub(super) fn paste_marker(round: u32) -> String {
    format!("racepastestale{round:02}")
}
/// Typed into the newly focused pane once GPUI settles.
pub(super) fn ok_text(round: u32) -> String {
    format!("echo raceok{round:02}")
}

/// Errors the Messages panel shows as stale-workspace rejections.
pub(super) fn shown(panel: &str) -> usize {
    panel.matches(FORBIDDEN).count()
}

/// Writes `value` to `dir/name` whole, so the reader never sees a partial file.
fn publish(dir: &Path, name: &str, value: &Value) {
    let partial = dir.join(format!("{name}.partial"));
    std::fs::write(&partial, serde_json::to_vec(value).unwrap()).unwrap();
    std::fs::rename(&partial, dir.join(name)).unwrap();
}

/// Blocks the calling (main) thread until the probe answers. Blocking is the
/// point: GPUI polls the server only from this thread.
pub(super) fn wait_for(path: &Path, timeout: Duration) -> Result<Value, String> {
    let since = Instant::now();
    loop {
        if let Ok(bytes) = std::fs::read(path) {
            return serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display()));
        }
        if since.elapsed() >= timeout {
            return Err(format!("barrier: no {} after {timeout:?}", path.display()));
        }
        std::thread::sleep(BARRIER_POLL);
    }
}

pub(super) fn run(handle: WindowHandle<crate::Desktop>, cx: &mut App, total: u32, dir: PathBuf) {
    cx.spawn(async move |cx| {
        let mut records = Vec::new();
        let mut session = String::new();
        for round in 0..total {
            // 1. Settle on the session with a focused pane.
            let since = Instant::now();
            let mut steady = 0;
            let pane = loop {
                cx.background_executor().timer(FRAME_INTERVAL).await;
                assert!(since.elapsed() < ROUND_TIMEOUT, "round {round}: the session never settled");
                let pane = handle.update(cx, |ui, _, _| ready_pane(ui, &ui.workspace)).unwrap();
                draw(handle, cx);
                steady = if pane.is_some() { steady + 1 } else { 0 };
                if steady >= SETTLE_TICKS {
                    break pane.unwrap();
                }
            };
            let (workspace, panes, before) = handle
                .update(cx, |ui, _, _| {
                    let panes: Vec<u64> = ui.subscribed.iter().map(|id| id.0).collect();
                    (ui.workspace.clone(), panes, shown(&ui.messages_panel_text()))
                })
                .unwrap();
            if session.is_empty() {
                session = workspace.clone();
            }
            assert_eq!(workspace, session, "round {round}: GPUI left its session");
            // 2. Barrier. From here to the stale sends there is no await.
            publish(&dir, &ready_file(round), &json!({"round": round, "workspace": workspace, "pane": pane, "panes": panes}));
            let go = wait_for(&dir.join(go_file(round)), BARRIER_TIMEOUT).unwrap_or_else(|e| panic!("round {round}: {e}"));
            assert_eq!(go["moved"], json!(pane), "round {round}: the probe moved another pane");
            // 3. The user paths against the moved pane, guards included.
            let armed = handle
                .update(cx, |ui, _, _| (ui.can_target_pane(pane), ui.pane == Some(pane)))
                .unwrap();
            type_keys(handle, cx, &stale_text(round), false);
            let theme_sent = handle
                .update(cx, |ui, _, _| -> anyhow::Result<bool> {
                    ui.paste_text(pane, paste_marker(round))?;
                    change_theme(ui, &round_colour(round))?;
                    ui.flush_terminal_assets()?;
                    // Flushed means the guard let the theme request out.
                    Ok(!ui.pending_themes.contains_key(&pane))
                })
                .unwrap()
                .expect("stale user paths");
            // 4. GPUI may poll again: wait until it drops the moved pane.
            let since = Instant::now();
            let mut steady = 0;
            let arrived = loop {
                cx.background_executor().timer(FRAME_INTERVAL).await;
                assert!(since.elapsed() < ROUND_TIMEOUT, "round {round}: GPUI never dropped moved pane t{pane}");
                let next = handle
                    .update(cx, |ui, _, _| {
                        let gone = !ui.metadata.contains_key(&pane) && !ui.subscribed.iter().any(|id| id.0 == pane);
                        ready_pane(ui, &session).filter(|&next| gone && next != pane)
                    })
                    .unwrap();
                draw(handle, cx);
                steady = if next.is_some() { steady + 1 } else { 0 };
                if steady >= SETTLE_TICKS {
                    break next.unwrap();
                }
            };
            let drained = Instant::now();
            while drained.elapsed() < DRAIN {
                cx.background_executor().timer(FRAME_INTERVAL).await;
                draw(handle, cx);
            }
            // 5. What the user sees now.
            let (after, open) = handle
                .update(cx, |ui, _, _| (shown(&ui.messages_panel_text()), ui.messages.is_open()))
                .unwrap();
            // 6. Positive control on the pane GPUI focuses now.
            type_keys(handle, cx, &ok_text(round), true);
            draw(handle, cx);
            eprintln!("Transfer race round {round}: moved t{pane} to {} shown {before}->{after}", go["destination"]);
            records.push(json!({
                "round": round, "workspace": workspace, "moved": pane, "panes": panes,
                "destination": go["destination"], "spare": go["spare"],
                "armed": armed.0, "focused": armed.1, "theme_sent": theme_sent,
                "shown_before": before, "shown_after": after, "panel_open": open,
                "arrived": arrived, "stale": stale_text(round), "paste": paste_marker(round), "ok": ok_text(round),
            }));
        }
        for _ in 0..SETTLE_TICKS {
            cx.background_executor().timer(FRAME_INTERVAL).await;
            draw(handle, cx);
        }
        let (panel, open) = handle
            .update(cx, |ui, _, _| (ui.messages_panel_text(), ui.messages.is_open()))
            .unwrap();
        let result = json!({
            "mode": MODE, "workspace": session, "rounds": records,
            "shown_total": shown(&panel), "panel_open": open, "panel_text": panel,
        });
        std::fs::write(dir.join(RESULT), serde_json::to_vec_pretty(&result).unwrap()).unwrap();
        cx.update(|cx| cx.quit());
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::{FORBIDDEN, go_file, ok_text, paste_marker, publish, ready_file, shown, stale_text, wait_for};
    use serde_json::json;
    use std::time::{Duration, Instant};

    #[test]
    fn markers_are_distinct_and_never_contain_each_other() {
        let mut all = Vec::new();
        for round in 0..super::super::MAX_ROUNDS {
            let (stale, paste, ok) = (stale_text(round), paste_marker(round), ok_text(round));
            assert!(stale.contains("stale") && paste.contains("stale") && !ok.contains("stale"));
            all.extend([stale.replace("echo ", ""), paste, ok.replace("echo ", "")]);
        }
        for (i, a) in all.iter().enumerate() {
            for (j, b) in all.iter().enumerate() {
                assert!(i == j || !a.contains(b.as_str()), "{a} contains {b}");
            }
        }
        assert_eq!(ready_file(3), "transfer-race-ready-03.json");
        assert_eq!(go_file(12), "transfer-race-go-12.json");
    }

    #[test]
    fn shown_counts_each_panel_entry() {
        let panel = format!("Error: {FORBIDDEN}\nmain.rs:1\n\nError: Pane is closed\nmain.rs:2\n\nError: {FORBIDDEN}\nmain.rs:1");
        assert_eq!(shown(&panel), 2);
        assert_eq!(shown(""), 0);
    }

    #[test]
    fn the_barrier_reads_a_published_file_and_times_out_without_one() {
        let dir = std::env::temp_dir().join(format!("gft-race-barrier-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let missing = dir.join(go_file(0));
        let _ = std::fs::remove_file(&missing);
        let started = Instant::now();
        assert!(wait_for(&missing, Duration::from_millis(30)).is_err());
        assert!(started.elapsed() >= Duration::from_millis(30));
        publish(&dir, &go_file(0), &json!({"moved": 7}));
        assert_eq!(wait_for(&missing, Duration::from_millis(30)).unwrap()["moved"], 7);
        assert!(!dir.join(format!("{}.partial", go_file(0))).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
