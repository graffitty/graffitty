//! Workspace repeat trial: repeated session switches with the user paths
//! that keep firing while a switch is pending. Regression for the repeated
//! "Session is not in this workspace" rejection.
//!
//! Hidden window on the benchmark's private owner. Each round sends a real
//! `session_switch` (`Desktop::request`). Then, with no await in between,
//! it drives the old session's focused pane the way a user or the app would:
//! - key presses through the window (`Window::dispatch_event`);
//! - a paste (`Desktop::paste_text`, the command's own entry point);
//! - an Appearance theme change (`reapply_terminal_themes`);
//! - a queued asset flush.
//!
//! The server reads one socket in order, so it always handles the switch
//! before those sends. Any send that passes GPUI's guards targets a pane
//! outside the new session, and the server rejects it. With
//! `GRAFFITTY_TEST_WORKSPACE_REJECTION=1` the server logs each rejection, and
//! `tests/gpui/workspace_repeat_probe.py` fails on any. There is no timing.
//! Every third round bounces: it switches away and straight back, with the
//! stale sends in between.
//!
//! Positive controls:
//! - each round ends on the expected session with a ready, focused pane;
//! - the theme change is still held for the old pane, which proves that
//!   path ran;
//! - the round then types `echo ok<round>` into the new pane, which the probe
//!   finds in that session's history.
//!
//! Env: `GRAFFITTY_TEST_WORKSPACE_REPEAT=<rounds, 1..=30>`,
//! `GRAFFITTY_TEST_WORKSPACE_REPEAT_PEER=<the other session's name or ID>`,
//! `GRAFFITTY_TEST_GRID_DIR=<evidence>`. The app starts on the first
//! session. Writes `workspace-repeat.json`.
use gpui::*;
use graffitty_protocol::pane_id;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

pub(super) const ENV: &str = "GRAFFITTY_TEST_WORKSPACE_REPEAT";
const PEER_ENV: &str = "GRAFFITTY_TEST_WORKSPACE_REPEAT_PEER";
/// Unset: the default switch rounds. `transfer`: `transfer_race` instead.
const MODE_ENV: &str = "GRAFFITTY_TEST_WORKSPACE_REPEAT_MODE";

// Opt-in second mode: another client moves the focused pane away.
#[path = "workspace_transfer_race.rs"]
mod transfer_race;
pub(super) const RESULT: &str = "workspace-repeat.json";
const MAX_ROUNDS: u32 = 30;
/// Ready ticks in a row before a round acts, so arrival work has settled.
const SETTLE_TICKS: u32 = 6;
const ROUND_TIMEOUT: Duration = Duration::from_secs(30);
const FRAME_INTERVAL: Duration = Duration::from_millis(8);

pub(super) fn rounds(setting: &str) -> Result<u32, String> {
    match setting.parse::<u32>() {
        Ok(n) if (1..=MAX_ROUNDS).contains(&n) => Ok(n),
        _ => Err(format!("{ENV}={setting}: use 1..={MAX_ROUNDS}")),
    }
}

/// Every third round switches away and straight back.
pub(super) fn bounces(round: u32) -> bool {
    round % 3 == 2
}

/// The text typed into the old pane while the switch is pending, and the
/// command typed into the new pane once it shows. Two digits, so no
/// round's marker is part of another's.
pub(super) fn stale_text(round: u32) -> String {
    format!("echo stale{round:02}")
}
pub(super) fn ok_text(round: u32) -> String {
    format!("echo ok{round:02}")
}

/// A foreground colour of its own per round, so the theme always changes.
pub(super) fn round_colour(round: u32) -> String {
    format!("#{:06x}", 0x102030 + round * 0x030201)
}

/// Keys for `text` as the platform names them.
pub(super) fn keys(text: &str) -> Vec<String> {
    text.chars().map(|c| if c == ' ' { "space".into() } else { c.to_string() }).collect()
}

/// The focused terminal pane, once the session shows and the app may type into it.
fn ready_pane(ui: &crate::Desktop, session: &str) -> Option<u64> {
    let pane = ui.pane.filter(|&pane| pane < pane_id::CHROMIUM_BASE)?;
    let ready = ui.workspace == session
        && ui.workspace_requests.is_empty()
        && ui.session_switching.is_none()
        && ui.mirrors.contains_key(&pane)
        && ui.frames.contains_key(&pane)
        && !ui.subscribed.is_empty()
        && ui.subscribed.iter().all(|id| ui.frames.contains_key(&id.0))
        && ui.can_target_pane(pane);
    ready.then_some(pane)
}

fn press(win: &mut Window, cx: &mut App, key: &str) {
    let keystroke = Keystroke::parse_with_os(key, gpui::OperatingSystem::Mac).expect("keystroke");
    win.dispatch_event(
        PlatformInput::KeyDown(KeyDownEvent { keystroke: keystroke.clone(), is_held: false, prefer_character_input: false }),
        cx,
    );
    win.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke }), cx);
}

fn type_keys(handle: WindowHandle<crate::Desktop>, cx: &mut AsyncApp, text: &str, enter: bool) {
    cx.update_window(handle.into(), |_, win, cx| {
        for key in keys(text) {
            press(win, cx, &key);
        }
        if enter {
            press(win, cx, "enter");
        }
    })
    .unwrap();
}

fn draw(handle: WindowHandle<crate::Desktop>, cx: &mut AsyncApp) {
    cx.update_window(handle.into(), |_, win, cx| {
        win.refresh();
        win.draw(cx).clear(cx);
    })
    .unwrap();
}

/// The Appearance form's apply step with only the foreground changed.
fn change_theme(ui: &mut crate::Desktop, colour: &str) -> anyhow::Result<()> {
    let mut terminal = serde_json::to_value(&ui.settings.settings.terminal)?;
    if terminal.is_null() {
        terminal = json!({});
    }
    terminal["foreground"] = json!(colour);
    ui.settings.settings.terminal = serde_json::from_value(terminal)?;
    ui.reapply_terminal_themes()
}

/// The stale user paths, against `pane` of the session being left.
fn stale_sends(ui: &mut crate::Desktop, pane: u64, round: u32) -> anyhow::Result<bool> {
    ui.paste_text(pane, format!("pastestale{round}"))?;
    change_theme(ui, &round_colour(round))?;
    ui.flush_terminal_assets()?;
    // Held, not sent: the theme path ran and its guard kept it back.
    Ok(ui.pending_themes.contains_key(&pane))
}

pub(super) fn run_workspace_repeat(handle: WindowHandle<crate::Desktop>, cx: &mut App) {
    let total = rounds(&std::env::var(ENV).unwrap_or_default()).unwrap_or_else(|error| panic!("{error}"));
    let dir = std::path::PathBuf::from(std::env::var_os("GRAFFITTY_TEST_GRID_DIR").expect("evidence directory"));
    assert!(dir.is_dir(), "{} is not a directory", dir.display());
    match std::env::var(MODE_ENV).ok().filter(|mode| !mode.is_empty()) {
        None => {}
        Some(mode) if mode == transfer_race::MODE => return transfer_race::run(handle, cx, total, dir),
        Some(mode) => panic!("{MODE_ENV}={mode}: use {}", transfer_race::MODE),
    }
    let peer = std::env::var(PEER_ENV).ok().filter(|p| !p.is_empty()).unwrap_or_else(|| panic!("{PEER_ENV} names the other session"));
    cx.spawn(async move |cx| {
        let started = Instant::now();
        // The two sessions, from the catalog once the first one shows.
        let (first, second) = loop {
            cx.background_executor().timer(FRAME_INTERVAL).await;
            assert!(started.elapsed() < ROUND_TIMEOUT, "the first session never became ready");
            let found = handle
                .update(cx, |ui, _, _| {
                    ready_pane(ui, &ui.workspace)?;
                    let other = ui.sessions.as_array()?.iter()
                        .filter(|s| s["name"] == peer.as_str() || s["id"] == peer.as_str())
                        .filter_map(|s| s["id"].as_str())
                        .find(|id| *id != ui.workspace)?;
                    Some((ui.workspace.clone(), other.to_owned()))
                })
                .unwrap();
            draw(handle, cx);
            if let Some(pair) = found {
                break pair;
            }
        };
        let mut current = first.clone();
        let mut records = Vec::new();
        for round in 0..total {
            // Settle on `current`.
            let since = Instant::now();
            let mut steady = 0;
            let old = loop {
                cx.background_executor().timer(FRAME_INTERVAL).await;
                assert!(since.elapsed() < ROUND_TIMEOUT, "round {round}: {current} never settled");
                let pane = handle.update(cx, |ui, _, _| ready_pane(ui, &current)).unwrap();
                draw(handle, cx);
                steady = if pane.is_some() { steady + 1 } else { 0 };
                if steady >= SETTLE_TICKS {
                    break pane.unwrap();
                }
            };
            let old_panes: Vec<u64> = handle.update(cx, |ui, _, _| ui.subscribed.iter().map(|id| id.0).collect()).unwrap();
            let away = if current == first { second.clone() } else { first.clone() };
            let bounce = bounces(round);
            let expected = if bounce { current.clone() } else { away.clone() };
            // One synchronous block: no await until every stale send is out.
            handle
                .update(cx, |ui, _, _| ui.request(json!({"type": "session_switch", "name": away})))
                .unwrap()
                .expect("session switch request");
            type_keys(handle, cx, &stale_text(round), false);
            let held = handle
                .update(cx, |ui, _, _| stale_sends(ui, old, round))
                .unwrap()
                .expect("stale user paths");
            if bounce {
                handle
                    .update(cx, |ui, _, _| ui.request(json!({"type": "session_switch", "name": current})))
                    .unwrap()
                    .expect("return switch request");
            }
            assert!(held, "round {round}: the theme change for pane {old} was not held while the switch was pending");
            // Positive control: the expected session shows, ready to type into.
            let since = Instant::now();
            let mut steady = 0;
            let arrived = loop {
                cx.background_executor().timer(FRAME_INTERVAL).await;
                assert!(since.elapsed() < ROUND_TIMEOUT, "round {round}: never arrived on {expected}");
                let pane = handle.update(cx, |ui, _, _| ready_pane(ui, &expected)).unwrap();
                draw(handle, cx);
                steady = if pane.is_some() { steady + 1 } else { 0 };
                if steady >= SETTLE_TICKS {
                    break pane.unwrap();
                }
            };
            let panes: Vec<u64> = handle.update(cx, |ui, _, _| ui.subscribed.iter().map(|id| id.0).collect()).unwrap();
            if !bounce {
                assert!(!panes.contains(&old), "round {round}: pane {old} of {current} still shows after switching to {away}");
            }
            type_keys(handle, cx, &ok_text(round), true);
            draw(handle, cx);
            eprintln!("Workspace repeat round {round}: {current} -> {expected} bounce={bounce} old=t{old} arrived=t{arrived}");
            records.push(json!({
                "round": round, "from": current, "away": away, "to": expected, "bounce": bounce,
                "old_pane": old, "old_panes": old_panes, "pane": arrived, "panes": panes,
                "stale": stale_text(round), "ok": ok_text(round), "theme_held": held,
            }));
            current = expected;
        }
        // Let the last marker's keys reach the server before quitting.
        for _ in 0..SETTLE_TICKS {
            cx.background_executor().timer(FRAME_INTERVAL).await;
            draw(handle, cx);
        }
        let result: Value = json!({"sessions": [first, second], "rounds": records});
        std::fs::write(dir.join(RESULT), serde_json::to_vec_pretty(&result).unwrap()).unwrap();
        cx.update(|cx| cx.quit());
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::{MAX_ROUNDS, bounces, keys, ok_text, round_colour, rounds, stale_text};

    #[test]
    fn rounds_are_bounded_and_bounce_every_third() {
        assert_eq!(rounds("6"), Ok(6));
        for bad in ["0", "31", "-1", "x", ""] {
            assert!(rounds(bad).is_err(), "{bad}");
        }
        let bounced: Vec<u32> = (0..9).filter(|&r| bounces(r)).collect();
        assert_eq!(bounced, [2, 5, 8]);
    }

    #[test]
    fn markers_never_contain_each_other_and_type_as_keys() {
        for round in 0..MAX_ROUNDS {
            let (stale, ok) = (stale_text(round), ok_text(round));
            assert!(!stale.contains(&ok) && !ok.contains(&stale));
            for other in (0..MAX_ROUNDS).filter(|&other| other != round) {
                assert!(!ok_text(other).contains(&ok) && !stale_text(other).contains(&stale), "{round} vs {other}");
            }
        }
        assert_eq!(ok_text(3), "echo ok03");
        assert_eq!(keys("echo ok03"), ["e", "c", "h", "o", "space", "o", "k", "0", "3"]);
        let colours: std::collections::BTreeSet<_> = (0..MAX_ROUNDS).map(round_colour).collect();
        assert_eq!(colours.len(), MAX_ROUNDS as usize, "every round changes the theme");
        assert!(colours.iter().all(|c| c.len() == 7 && c.starts_with('#')));
    }
}
