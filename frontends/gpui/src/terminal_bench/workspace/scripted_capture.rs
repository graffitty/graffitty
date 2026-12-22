//! Scripted capture: type a validated script into the focused pane of the
//! benchmark's private owner and save every frame as a PNG.
//!
//! Developer-only (`terminal-bench` feature, macOS, `--bench-workspace`).
//! Hidden window, hidden GPU canvas (`WorkspaceTrial`), no socket API.
//!
//! Env:
//! - `GRAFFITTY_TEST_SCRIPTED_CAPTURE=<script.json>`: UTF-8 JSON
//!   `{"frames": 1..=3600, "actions": [{"frame": 0-based, "text": "..."}]}`.
//! - `GRAFFITTY_TEST_GRID_DIR=<evidence>`: receives `frame-000000.png` ..
//!   and `scripted-capture.json` when every frame was saved.
//!
//! Every check runs before the first byte is sent: the script, the
//! destination, and the private owner (`--session-connection` names the
//! descriptor in `GRAFFITTY_SERVER_DESCRIPTOR`, which is not the user's
//! default, and the harness's `owner.json` beside it records that server's
//! pid). Text is sent only as terminal input bytes to the focused pane
//! (`Desktop::send_pane_input`); this process never runs it.
//!
//! Clock: `bench::SimClock` at `SIM_HZ` (60), one step per drawn frame, as in
//! `world_flight`. PTY echo is asynchronous: the server answers on its own
//! schedule, so text sent at frame N can first appear on any later frame.
//!
//! Expand probe (opt-in, `GRAFFITTY_TEST_SCRIPTED_EXPAND=1`): the same run with
//! a script of no actions and more than `EXPAND_FRAME` frames, on a shown tab
//! that tiles exactly two Main View panes, none expanded. Before capture frame
//! `EXPAND_FRAME` draws, it calls `Desktop::expand_pane` once on the locked
//! focused pane, then captures every frame. Each record gains `expand`:
//! `background_depth`, `animating`, `raised`, `expanded`, `rects` (the tab's
//! pane rectangles, animated sheet edges included), `drawn` (the pane scene's
//! drawn bounds; tiles covered by a raised sheet are not drawn there),
//! `real_ms` and `since_expand_ms`. Read animation progress against `sim_ms`.
//! The wall-clock fields include the asynchronous workspace edit and GPU readback.
//!
//! `GRAFFITTY_TEST_SCRIPTED_EXPAND=collapse` toggles the same pane again at
//! capture frame `COLLAPSE_FRAME`, after the Expand has landed; `interrupt`
//! does so at `INTERRUPT_FRAME`, mid-motion. The script must reach past that
//! frame. The records and metadata stay the same: `since_expand_ms` counts
//! from the first request.
use super::{WorkspaceTrial, pin_resources};
use crate::session_transition::bench;
use gpui::{App, AppContext, WindowHandle};
use graffitty_protocol::pane_id;
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub(super) const ENV: &str = "GRAFFITTY_TEST_SCRIPTED_CAPTURE";
/// Opt-in Expand probe on this harness; see the module docs.
pub(super) const EXPAND_ENV: &str = "GRAFFITTY_TEST_SCRIPTED_EXPAND";
/// The capture frame whose update asks to expand the focused pane.
const EXPAND_FRAME: u32 = 3;
/// The frame `collapse` toggles the pane back, once the Expand has landed.
const COLLAPSE_FRAME: u32 = 36;
/// The frame `interrupt` toggles the pane back, mid-motion.
const INTERRUPT_FRAME: u32 = 10;

/// What the Expand probe asks for (`EXPAND_ENV`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ExpandProbe {
    /// `1`: expand at `EXPAND_FRAME`.
    Expand,
    /// `collapse`: then toggle the same pane back at `COLLAPSE_FRAME`.
    Collapse,
    /// `interrupt`: then toggle it back at `INTERRUPT_FRAME`.
    Interrupt,
}

impl ExpandProbe {
    /// The capture frames that toggle the locked pane, first to last.
    fn requests(self) -> &'static [u32] {
        match self {
            Self::Expand => &[EXPAND_FRAME],
            Self::Collapse => &[EXPAND_FRAME, COLLAPSE_FRAME],
            Self::Interrupt => &[EXPAND_FRAME, INTERRUPT_FRAME],
        }
    }
}
const MAX_FRAMES: u32 = 3600;
/// A script larger than this is refused before parsing.
const MAX_SCRIPT_BYTES: u64 = 1 << 20;
const MAX_ACTIONS: usize = 3600;
const MAX_ACTION_BYTES: usize = 4096;
const MAX_TOTAL_BYTES: usize = 64 * 1024;
/// Uncaptured draws after the pane is ready, so frame 0 is not a first draw.
const WARM_FRAMES: u32 = 8;
const READY_TIMEOUT: Duration = Duration::from_secs(60);
const RUN_TIMEOUT: Duration = Duration::from_secs(900);
const FRAME_INTERVAL: Duration = Duration::from_millis(8);
pub(super) const COMPLETION: &str = "scripted-capture.json";
/// The other `--bench-workspace` modes; a script runs alone.
const OTHER_MODES: [&str; 11] = [
    "GRAFFITTY_TEST_WORKSPACE_REPEAT",
    "GRAFFITTY_TEST_PANE_ZOOM",
    "GRAFFITTY_TEST_DOCK_TOGGLE",
    "GRAFFITTY_TEST_FIT_HITCH",
    "GRAFFITTY_TEST_DOCK_HIT",
    "GRAFFITTY_TEST_DOCK_SLIDE_HIT",
    "GRAFFITTY_TEST_DOCK_DRAG_TOGGLE",
    "GRAFFITTY_TEST_GRAPH_DOCK_TOGGLE",
    "GRAFFITTY_TEST_WORLD_FLIGHT",
    "GRAFFITTY_TEST_GRAPH_TAB_PUSH",
    super::graph_pulse::ENV,
];

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawScript {
    frames: u32,
    actions: Vec<RawAction>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAction {
    frame: u32,
    text: String,
}

/// A validated script: `inputs[frame]` holds that frame's texts in order.
#[derive(Debug, PartialEq)]
pub(super) struct Script {
    pub(super) frames: u32,
    pub(super) inputs: Vec<Vec<String>>,
}

impl Script {
    fn actions(&self) -> usize {
        self.inputs.iter().map(Vec::len).sum()
    }
}

/// Parse and check the whole script. Nothing is sent from a rejected one.
pub(super) fn parse_script(bytes: &[u8]) -> Result<Script, String> {
    let text = std::str::from_utf8(bytes).map_err(|e| format!("script is not UTF-8: {e}"))?;
    let raw: RawScript = serde_json::from_str(text).map_err(|e| format!("script JSON: {e}"))?;
    if !(1..=MAX_FRAMES).contains(&raw.frames) {
        return Err(format!("frames must be 1..={MAX_FRAMES}, got {}", raw.frames));
    }
    if raw.actions.len() > MAX_ACTIONS {
        return Err(format!("at most {MAX_ACTIONS} actions, got {}", raw.actions.len()));
    }
    let mut inputs = vec![Vec::new(); raw.frames as usize];
    let mut total = 0usize;
    let mut last = 0u32;
    for (index, action) in raw.actions.into_iter().enumerate() {
        if action.frame >= raw.frames {
            return Err(format!("action {index}: frame {} is past the last frame {}", action.frame, raw.frames - 1));
        }
        if action.frame < last {
            return Err(format!("action {index}: frame {} comes before frame {last}", action.frame));
        }
        if action.text.is_empty() {
            return Err(format!("action {index}: text is empty"));
        }
        if action.text.len() > MAX_ACTION_BYTES {
            return Err(format!("action {index}: text is {} bytes, at most {MAX_ACTION_BYTES}", action.text.len()));
        }
        total += action.text.len();
        if total > MAX_TOTAL_BYTES {
            return Err(format!("script text exceeds {MAX_TOTAL_BYTES} bytes"));
        }
        last = action.frame;
        inputs[action.frame as usize].push(action.text);
    }
    Ok(Script { frames: raw.frames, inputs })
}

fn read_script(path: &Path) -> Result<Script, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut bytes = Vec::new();
    file.take(MAX_SCRIPT_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if bytes.len() as u64 > MAX_SCRIPT_BYTES {
        return Err(format!("script is larger than {MAX_SCRIPT_BYTES} bytes"));
    }
    parse_script(&bytes)
}

pub(super) fn frame_name(index: u32) -> String {
    format!("frame-{index:06}.png")
}

/// The names this run writes, so a stale run can never be mistaken for it.
fn outputs(frames: u32) -> impl Iterator<Item = String> {
    (0..frames).map(frame_name).chain(std::iter::once(COMPLETION.to_owned()))
}

/// What identifies the current private test owner.
#[derive(Debug, Default)]
pub(super) struct Owner<'a> {
    /// `--session-connection=` this app attached through.
    pub(super) connection: Option<&'a Path>,
    /// `GRAFFITTY_SERVER_DESCRIPTOR`, set by the harness for its own server.
    pub(super) harness: Option<&'a Path>,
    /// The descriptor a plain launch would use (the user's owner).
    pub(super) default: Option<&'a Path>,
    /// `server.json` and the harness's `owner.json`, both beside the descriptor.
    pub(super) server_json: &'a str,
    pub(super) owner_json: &'a str,
}

/// Accept only the harness's own server: the attached descriptor is the one
/// the harness started, is not the default owner, and `owner.json` names
/// that descriptor and the pid `server.json` reports. Paths come canonical.
pub(super) fn check_owner(owner: &Owner) -> Result<(), String> {
    let connection = owner.connection.ok_or("needs --session-connection=<private descriptor>")?;
    let harness = owner.harness.ok_or("needs GRAFFITTY_SERVER_DESCRIPTOR from the private test owner")?;
    if connection != harness {
        return Err(format!("--session-connection {} is not the test owner {}", connection.display(), harness.display()));
    }
    if owner.default == Some(connection) {
        return Err("refusing the default session owner".into());
    }
    let server: Value = serde_json::from_str(owner.server_json).map_err(|e| format!("server.json: {e}"))?;
    let record: Value = serde_json::from_str(owner.owner_json).map_err(|e| format!("owner.json: {e}"))?;
    let pid = server["pid"].as_u64().ok_or("server.json has no pid")?;
    if record["pid"].as_u64() != Some(pid) {
        return Err(format!("owner.json pid {} is not the server's {pid}", record["pid"]));
    }
    let named = record["descriptor"].as_str().ok_or("owner.json has no descriptor")?;
    let named = std::fs::canonicalize(named).unwrap_or_else(|_| PathBuf::from(named));
    if named != connection {
        return Err(format!("owner.json names {}, not {}", named.display(), connection.display()));
    }
    Ok(())
}

fn canonical(path: Option<PathBuf>) -> Option<PathBuf> {
    path.map(|p| std::fs::canonicalize(&p).unwrap_or(p))
}

fn verify_owner() -> Result<(), String> {
    let args: Vec<String> = std::env::args().collect();
    let connection = canonical(crate::launch::session_connection(&args));
    let harness = canonical(std::env::var_os("GRAFFITTY_SERVER_DESCRIPTOR").map(PathBuf::from));
    let default = canonical(graffitty_protocol::server_state_directory().map(|d| d.join("server.json")));
    let beside = |name: &str| -> Result<String, String> {
        let dir = connection.as_deref().and_then(Path::parent).ok_or("no private descriptor")?;
        std::fs::read_to_string(dir.join(name)).map_err(|e| format!("{name}: {e}"))
    };
    let (server_json, owner_json) = match connection {
        Some(_) => (beside("server.json")?, beside("owner.json")?),
        None => Default::default(),
    };
    check_owner(&Owner {
        connection: connection.as_deref(),
        harness: harness.as_deref(),
        default: default.as_deref(),
        server_json: &server_json,
        owner_json: &owner_json,
    })
}

/// Which Expand probe this run is: `1`, `collapse` or `interrupt` turn it
/// on, and only for a script that sends nothing and reaches past its last
/// request frame.
fn expand_probe(value: Option<&std::ffi::OsStr>, script: &Script) -> Result<Option<ExpandProbe>, String> {
    let Some(value) = value else { return Ok(None) };
    let probe = match value.to_str() {
        Some("1") => ExpandProbe::Expand,
        Some("collapse") => ExpandProbe::Collapse,
        Some("interrupt") => ExpandProbe::Interrupt,
        _ => return Err(format!("{EXPAND_ENV} must be 1, collapse or interrupt")),
    };
    if script.actions() != 0 {
        return Err(format!("{EXPAND_ENV} needs a script with no actions"));
    }
    let last = *probe.requests().last().expect("a first request");
    if script.frames <= last {
        return Err(format!("{EXPAND_ENV} needs more than {last} frames"));
    }
    Ok(Some(probe))
}

/// The Expand probe's tab: tiled, exactly two Main View panes, none expanded.
fn two_tiled_panes(layout: &graffitty_workspace_core::tiling::TabLayout) -> bool {
    layout.enabled
        && layout.expanded_tile().is_none()
        && layout.windows.len() == 2
        && layout.windows.iter().all(|window| window.in_main())
}

/// What one Expand probe frame drew, read right after that frame's draw.
fn expand_record(ui: &crate::Desktop, started: Instant, expanded_at: Option<Instant>) -> Value {
    let layout = ui.tab.and_then(|tab| ui.state.layout.tabs.get(&tab));
    let drawn: std::collections::BTreeMap<String, [f32; 4]> = ui.pane_scene.frame.samples().iter()
        .map(|sample| (pane_id::address(sample.key), sample.bounds()))
        .collect();
    json!({
        "background_depth": ui.background_depth(),
        "animating": ui.expansion.animating(),
        "raised": ui.expansion.raised(),
        "expanded": layout.and_then(|layout| layout.expanded_tile()),
        "rects": &ui.pane_rects,
        "drawn": drawn,
        "real_ms": started.elapsed().as_secs_f64() * 1000.,
        "since_expand_ms": expanded_at.map(|at| at.elapsed().as_secs_f64() * 1000.),
    })
}

/// Script, destination and owner, all checked before the window is touched.
fn prepare() -> Result<(Script, PathBuf, Option<ExpandProbe>), String> {
    if let Some(other) = OTHER_MODES.iter().find(|name| std::env::var_os(name).is_some()) {
        return Err(format!("{ENV} runs alone; {other} is also set"));
    }
    let script = read_script(Path::new(&std::env::var_os(ENV).ok_or("no script")?))?;
    let expand = expand_probe(std::env::var_os(EXPAND_ENV).as_deref(), &script)?;
    let dir = PathBuf::from(std::env::var_os("GRAFFITTY_TEST_GRID_DIR").ok_or("needs GRAFFITTY_TEST_GRID_DIR")?);
    if !dir.is_dir() {
        return Err(format!("{} is not a directory", dir.display()));
    }
    if let Some(stale) = outputs(script.frames).find(|name| dir.join(name).exists()) {
        return Err(format!("{} already exists", dir.join(stale).display()));
    }
    verify_owner()?;
    Ok((script, dir, expand))
}

/// The focused terminal pane, once its stream is drawn and the app may type into it.
fn focused_terminal(ui: &crate::Desktop) -> Option<u64> {
    let pane = ui.pane.filter(|&pane| pane < pane_id::CHROMIUM_BASE)?;
    let ready = !ui.connection.client.is_remote()
        && ui.mirrors.contains_key(&pane)
        && ui.subscribed.iter().any(|id| id.0 == pane)
        && ui.subscribed.iter().all(|id| ui.frames.contains_key(&id.0))
        && ui.can_target_pane(pane);
    ready.then_some(pane)
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Stage {
    Waiting,
    Warm(u32),
    Capture(u32),
}

pub(super) fn run_scripted_capture(handle: WindowHandle<crate::Desktop>, cx: &mut App) {
    let (script, dir, probe) = prepare().unwrap_or_else(|error| panic!("{ENV}: {error}"));
    // A real shell exit removes the pane from the server. Exercise the
    // final frame in isolation while both private shells stay connected.
    let exit_frame = std::env::var("GRAFFITTY_TEST_EXIT_FRAME").ok().map(|raw| {
        let frame = raw.parse::<u32>().expect("exit frame must be an unsigned integer");
        assert!(frame < script.frames && script.actions() == 0 && probe.is_none(),
            "exit fixture needs a frame within an idle capture");
        frame
    });
    let expand = probe.is_some();
    let requests = probe.map_or(&[][..], ExpandProbe::requests);
    let probe = if expand { format!(", Expand at frame {EXPAND_FRAME}") } else { String::new() };
    eprintln!("scripted capture: {} frames, {} actions{probe}", script.frames, script.actions());
    cx.spawn(async move |cx| {
        let started = Instant::now();
        let mut stage = Stage::Waiting;
        let mut pane = None;
        let mut capture_started = None;
        let mut expanded_at = None;
        let mut clock: Option<bench::SimClock> = None;
        let mut records = Vec::with_capacity(script.frames as usize);
        let mut meta = json!({});
        loop {
            cx.background_executor().timer(FRAME_INTERVAL).await;
            assert!(started.elapsed() < RUN_TIMEOUT, "scripted capture stalled at {stage:?}");
            let sent = handle
                .update(cx, |ui, win, cx| -> Result<usize, String> {
                    match stage {
                        Stage::Waiting => {
                            assert!(started.elapsed() < READY_TIMEOUT, "no focused terminal pane became ready{}",
                                if expand { " in a tab tiling exactly two panes" } else { "" });
                            let tiled = || ui.tab.and_then(|tab| ui.state.layout.tabs.get(&tab)).is_some_and(two_tiled_panes);
                            if let Some(id) = focused_terminal(ui)
                                && (!expand || tiled())
                            {
                                pane = Some(id);
                                stage = Stage::Warm(0);
                            }
                        }
                        Stage::Warm(n) if n >= WARM_FRAMES => {
                            let size = win.viewport_size();
                            meta = json!({
                                "pane": pane, "workspace": ui.workspace,
                                "pixels_per_point": win.scale_factor(),
                                "viewport": [f32::from(size.width), f32::from(size.height)],
                            });
                            stage = Stage::Capture(0);
                        }
                        Stage::Warm(n) => stage = Stage::Warm(n + 1),
                        Stage::Capture(_) => {}
                    }
                    if pin_resources(ui) {
                        cx.notify();
                    }
                    let Stage::Capture(frame) = stage else { return Ok(0) };
                    if exit_frame.is_some_and(|start| frame >= start) {
                        let snapshot = ui.frames.get_mut(&1).ok_or("exit fixture needs t1")?;
                        std::rc::Rc::make_mut(snapshot).exited = true;
                    }
                    if requests.contains(&frame) {
                        let target = pane.expect("locked pane");
                        if focused_terminal(ui) != Some(target) {
                            return Err(format!("frame {frame}: pane {target} is no longer the focused terminal"));
                        }
                        // `expand_pane` toggles: a later request restores the same pane.
                        ui.expand_pane(target).map_err(|e| format!("frame {frame}: expand: {e}"))?;
                        // `since_expand_ms` counts from the first request.
                        if expanded_at.is_none() {
                            expanded_at = Some(Instant::now());
                        }
                    }
                    let texts = &script.inputs[frame as usize];
                    if texts.is_empty() {
                        return Ok(0);
                    }
                    let target = pane.expect("locked pane");
                    // The script types only into the pane focused when it started.
                    if focused_terminal(ui) != Some(target) {
                        return Err(format!("frame {frame}: pane {target} is no longer the focused terminal"));
                    }
                    for text in texts {
                        ui.send_pane_input(target, text.as_bytes()).map_err(|e| format!("frame {frame}: {e}"))?;
                    }
                    Ok(texts.len())
                })
                .unwrap()
                .unwrap_or_else(|error| panic!("{ENV}: {error}"));
            let Stage::Capture(frame) = stage else {
                cx.update_window(handle.into(), |_, win, cx| {
                    win.refresh();
                    win.draw(cx).clear(cx);
                })
                .unwrap();
                continue;
            };
            if frame == 0 {
                clock = Some(bench::SimClock::start(Instant::now()));
                capture_started = Some(Instant::now());
            }
            let image = frame_name(frame);
            let path = dir.join(&image);
            if exit_frame.is_some() {
                crate::terminal_bench::take_direct_paints();
            }
            cx.update(|cx| cx.global_mut::<WorkspaceTrial>().capture = Some(path.clone()));
            cx.update_window(handle.into(), |_, win, cx| {
                win.refresh();
                win.draw(cx).clear(cx);
            })
            .unwrap();
            // The readback is synchronous: a missing file means the canvas never painted.
            assert!(path.is_file(), "frame {frame} was not captured");
            let sim = clock.as_mut().expect("simulated clock");
            let mut record = json!({
                "index": frame, "image": image, "sim_ms": sim.seconds() * 1000., "inputs": sent,
            });
            if let Some(start) = exit_frame {
                record["synthetic_exit"] = json!(frame >= start);
                record["direct_paints"] = json!(crate::terminal_bench::take_direct_paints().0);
            }
            if expand {
                let since = capture_started.expect("capture start");
                record["expand"] = handle.update(cx, |ui, _, _| expand_record(ui, since, expanded_at)).unwrap();
            }
            records.push(record);
            sim.step();
            if frame + 1 < script.frames {
                stage = Stage::Capture(frame + 1);
                continue;
            }
            // Dropping the clock returns the app to the wall clock.
            drop(clock.take());
            let mut result = meta;
            result["frames"] = json!(script.frames);
            result["actions"] = json!(script.actions());
            result["clock"] = json!(format!("simulated {} Hz", bench::SIM_HZ));
            result["renderer"] = json!(if cfg!(feature = "macos-wgpu") { "wgpu" } else { "metal" });
            if expand {
                result["expand"] = json!({"frame": EXPAND_FRAME, "pane": pane});
            }
            result["records"] = Value::Array(records);
            std::fs::write(dir.join(COMPLETION), serde_json::to_vec_pretty(&result).unwrap()).unwrap();
            cx.update(|cx| cx.quit());
            break;
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn script(json: &str) -> Result<Script, String> {
        parse_script(json.as_bytes())
    }

    #[test]
    fn a_script_groups_texts_by_frame_in_order() {
        let got = script(r#"{"frames": 3, "actions": [
            {"frame": 0, "text": "echo hi\r"}, {"frame": 2, "text": "a"}, {"frame": 2, "text": "\u001b[A"}]}"#)
        .unwrap();
        assert_eq!(got, Script {
            frames: 3,
            inputs: vec![vec!["echo hi\r".into()], vec![], vec!["a".into(), "\x1b[A".into()]],
        });
        assert_eq!(got.actions(), 3);
        assert_eq!(script(r#"{"frames": 3600, "actions": []}"#).unwrap().inputs.len(), 3600);
    }

    #[test]
    fn frames_must_be_a_whole_number_from_1_to_3600() {
        for frames in ["0", "3601", "-1", "1.5", "\"10\"", "null", "1e30"] {
            let json = format!(r#"{{"frames": {frames}, "actions": []}}"#);
            assert!(script(&json).is_err(), "accepted frames {frames}");
        }
        assert!(script(r#"{"actions": []}"#).is_err());
        assert!(script(r#"{"frames": 1}"#).is_err());
    }

    #[test]
    fn actions_stay_inside_the_run_in_order_and_non_empty() {
        let bad = [
            r#"{"frames": 2, "actions": [{"frame": 2, "text": "a"}]}"#,
            r#"{"frames": 2, "actions": [{"frame": 1, "text": "a"}, {"frame": 0, "text": "b"}]}"#,
            r#"{"frames": 2, "actions": [{"frame": 0, "text": ""}]}"#,
            r#"{"frames": 2, "actions": [{"frame": -1, "text": "a"}]}"#,
            r#"{"frames": 2, "actions": [{"frame": 0}]}"#,
            r#"{"frames": 2, "actions": [{"frame": 0, "text": 7}]}"#,
        ];
        for json in bad {
            assert!(script(json).is_err(), "accepted {json}");
        }
    }

    #[test]
    fn unknown_fields_duplicates_and_invalid_utf8_are_refused() {
        assert!(script(r#"{"frames": 1, "actions": [], "fps": 30}"#).is_err());
        assert!(script(r#"{"frames": 1, "actions": [{"frame": 0, "text": "a", "run": true}]}"#).is_err());
        assert!(script(r#"{"frames": 1, "frames": 2, "actions": []}"#).is_err());
        assert!(script(r#"{"frames": 1, "actions": [{"frame": 0, "text": "\ud800"}]}"#).is_err());
        assert!(parse_script(b"{\"frames\": 1, \"actions\": [{\"frame\": 0, \"text\": \"\xff\"}]}").is_err());
        assert!(script("[1]").is_err());
    }

    #[test]
    fn text_sizes_are_capped_per_action_and_per_script() {
        let action = |frame: usize, len: usize| format!(r#"{{"frame": {frame}, "text": "{}"}}"#, "x".repeat(len));
        let one = format!(r#"{{"frames": 1, "actions": [{}]}}"#, action(0, MAX_ACTION_BYTES));
        assert!(script(&one).is_ok());
        let over = format!(r#"{{"frames": 1, "actions": [{}]}}"#, action(0, MAX_ACTION_BYTES + 1));
        assert!(script(&over).is_err());
        let many = (0..=MAX_TOTAL_BYTES / MAX_ACTION_BYTES).map(|f| action(f, MAX_ACTION_BYTES)).collect::<Vec<_>>();
        let total = format!(r#"{{"frames": 100, "actions": [{}]}}"#, many.join(","));
        assert!(script(&total).unwrap_err().contains("exceeds"));
        let count = vec![action(0, 1); MAX_ACTIONS + 1].join(",");
        assert!(script(&format!(r#"{{"frames": 1, "actions": [{count}]}}"#)).is_err());
    }

    #[test]
    fn frames_are_named_with_six_digits_and_the_run_lists_every_output() {
        assert_eq!(frame_name(0), "frame-000000.png");
        assert_eq!(frame_name(3599), "frame-003599.png");
        let names: Vec<_> = outputs(3).collect();
        assert_eq!(names, ["frame-000000.png", "frame-000001.png", "frame-000002.png", COMPLETION]);
    }

    const PRIVATE: &str = "/private/test/session-owner/server.json";
    const RECORD: &str = r#"{"pid": 42, "descriptor": "/private/test/session-owner/server.json"}"#;

    fn owner<'a>(connection: Option<&'a Path>, harness: Option<&'a Path>, default: Option<&'a Path>, owner_json: &'a str) -> Owner<'a> {
        Owner { connection, harness, default, server_json: r#"{"pid": 42, "local": {"url": "x"}}"#, owner_json }
    }

    #[test]
    fn only_the_harness_owner_it_recorded_is_accepted() {
        let private = Some(Path::new(PRIVATE));
        let user = Some(Path::new("/home/user/.local/state/graffitty/server.json"));
        assert_eq!(check_owner(&owner(private, private, user, RECORD)), Ok(()));
        // No descriptor, or the harness started a different server.
        assert!(check_owner(&owner(None, private, user, RECORD)).is_err());
        assert!(check_owner(&owner(private, None, user, RECORD)).is_err());
        assert!(check_owner(&owner(user, private, user, RECORD)).is_err());
        // The user's own owner, even when the environment names it.
        assert!(check_owner(&owner(user, user, user, RECORD)).is_err());
        // owner.json for another server or another descriptor, or none.
        assert!(check_owner(&owner(private, private, None, r#"{"pid": 7, "descriptor": "/private/test/session-owner/server.json"}"#)).is_err());
        assert!(check_owner(&owner(private, private, None, r#"{"pid": 42, "descriptor": "/elsewhere/server.json"}"#)).is_err());
        assert!(check_owner(&owner(private, private, None, "")).is_err());
    }

    #[test]
    fn the_expand_probe_is_opt_in_and_sends_nothing() {
        let empty = script(r#"{"frames": 4, "actions": []}"#).unwrap();
        let value = |v: &str| Some(std::ffi::OsString::from(v));
        assert_eq!(expand_probe(None, &empty), Ok(None), "ordinary captures stay as they are");
        assert_eq!(expand_probe(value("1").as_deref(), &empty), Ok(Some(ExpandProbe::Expand)));
        for refused in ["0", "true", "", "Collapse", "reverse", "collapse "] {
            assert!(expand_probe(value(refused).as_deref(), &empty).is_err(), "accepted {refused:?}");
        }
        let typed = script(r#"{"frames": 40, "actions": [{"frame": 0, "text": "a"}]}"#).unwrap();
        for probe in ["1", "collapse", "interrupt"] {
            assert!(expand_probe(value(probe).as_deref(), &typed).unwrap_err().contains("no actions"), "{probe}");
        }
        let short = script(r#"{"frames": 3, "actions": []}"#).unwrap();
        assert!(expand_probe(value("1").as_deref(), &short).unwrap_err().contains("more than 3"));
        assert_eq!(expand_probe(None, &typed), Ok(None));
        assert!(!OTHER_MODES.contains(&EXPAND_ENV), "the probe is part of a script run, not another mode");
    }

    #[test]
    fn collapse_and_interrupt_toggle_the_same_pane_again_on_their_frame() {
        let value = |v: &str| Some(std::ffi::OsString::from(v));
        let frames = |n: u32| script(&format!(r#"{{"frames": {n}, "actions": []}}"#)).unwrap();
        assert_eq!(ExpandProbe::Expand.requests(), [3]);
        assert_eq!(ExpandProbe::Collapse.requests(), [3, 36], "after the Expand has landed");
        assert_eq!(ExpandProbe::Interrupt.requests(), [3, 10], "mid-motion");
        // The script must capture the frame after the last request.
        for (probe, last, kind) in [("collapse", 36, ExpandProbe::Collapse), ("interrupt", 10, ExpandProbe::Interrupt)] {
            let refused = expand_probe(value(probe).as_deref(), &frames(last)).unwrap_err();
            assert!(refused.contains(&format!("more than {last}")), "{probe}: {refused}");
            assert_eq!(expand_probe(value(probe).as_deref(), &frames(last + 1)), Ok(Some(kind)));
        }
        assert_eq!(expand_probe(value("1").as_deref(), &frames(4)), Ok(Some(ExpandProbe::Expand)), "1 is unchanged");
        assert!(expand_probe(value("interrupt").as_deref(), &frames(36)).is_ok());
    }

    #[test]
    fn the_expand_probe_needs_exactly_two_tiled_main_panes() {
        use graffitty_workspace_core::tiling::{TabLayout, Window};
        let pane = |key: &str| Window::new(key, [0., 0., 400., 300.]);
        let tiled = TabLayout { enabled: true, windows: vec![pane("t1"), pane("t2")], ..Default::default() };
        assert!(two_tiled_panes(&tiled));
        assert!(!two_tiled_panes(&TabLayout { enabled: false, ..tiled.clone() }), "free panes");
        assert!(!two_tiled_panes(&TabLayout { windows: vec![pane("t1")], ..tiled.clone() }));
        assert!(!two_tiled_panes(&TabLayout { windows: vec![pane("t1"), pane("t2"), pane("t3")], ..tiled.clone() }));
        let mut stashed = tiled.clone();
        stashed.windows[1].stashed = true;
        assert!(!two_tiled_panes(&stashed), "a stashed pane is not in Main View");
        let mut expanded = tiled.clone();
        expanded.expanded = Some("t1".into());
        if expanded.expanded_tile().is_some() {
            assert!(!two_tiled_panes(&expanded), "already expanded");
        }
    }
}
