//! Bounded, data-only scripted capture for GPUI desktop recordings.
//!
//! Unlike `RecordScript` (which loaded arbitrary script under
//! `--write-movie`), Graffitty never executes external scripts or shell
//! commands. Instead, a recording launch pairs two explicit CLI flags:
//!
//! ```sh
//! graffitty \
//!   --record-script="$PWD/demo-script.json" \
//!   --record-output="$PWD/frames"
//! ```
//!
//! A recording launch always runs isolated (never hands over to a running user
//! window) and validates the entire script, output directory, and planned file
//! names before touching the workspace or sending any bytes.
//!
//! ## Example `demo-script.json`
//!
//! ```json
//! {
//!   "version": 1,
//!   "quit_on_finish": true,
//!   "steps": [
//!     { "type": "wait", "ms": 500 },
//!     { "type": "screenshot", "name": "initial" },
//!     { "type": "type", "text": "hello" },
//!     { "type": "wait", "ms": 400 },
//!     { "type": "action", "action": "NewPaneRight" },
//!     { "type": "wait", "ms": 300 },
//!     { "type": "capture_sequence", "frames": 10, "interval_ms": 50, "prefix": "split" },
//!     { "type": "screenshot", "name": "final" }
//!   ]
//! }
//! ```
//!
//! Each `screenshot` and `capture_sequence` frame is written as a PNG inside
//! `--record-output`, followed by a `recording.json` manifest summarizing the
//! captured frames. Use FFmpeg to encode the saved PNG sequence into a video:
//!
//! ```sh
//! ffmpeg -framerate 20 -i frames/split-%06d.png -c:v libx264 -pix_fmt yuv420p demo.mp4
//! ```
use crate::Desktop;
use gpui::{AnyElement, App, AppContext, Bounds, Global, IntoElement as _, Pixels, Window, WindowHandle};
use graffitty_client_config::bindings::Action;
use graffitty_protocol::pane_id;
use serde::Deserialize;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::io::{Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub(crate) const SCRIPT_FLAG: &str = "--record-script=";
pub(crate) const OUTPUT_FLAG: &str = "--record-output=";
pub(crate) const MANIFEST: &str = "recording.json";
pub(crate) const CAPTURE_SUPPORTED: bool = cfg!(any(native_metal, wgpu_renderer));

const SCHEMA_VERSION: u32 = 1;
const MAX_SCRIPT_BYTES: u64 = 1 << 20;
const MAX_STEPS: usize = 256;
const MAX_WAIT_MS: u64 = 30_000;
const MAX_TOTAL_WAIT_MS: u64 = 180_000;
const MAX_TEXT_BYTES: usize = 4096;
const MAX_TOTAL_TEXT_BYTES: usize = 64 * 1024;
const MAX_SCREENSHOTS: usize = 3600;
const MAX_SEQUENCE_FRAMES: u32 = 600;
const MIN_INTERVAL_MS: u64 = 16;
const MAX_INTERVAL_MS: u64 = 1000;
const MAX_NAME_LEN: usize = 64;
const MAX_PREFIX_LEN: usize = 48;
const READY_TIMEOUT: Duration = Duration::from_secs(30);
const READY_POLL: Duration = Duration::from_millis(50);

fn default_quit() -> bool {
    true
}

fn default_interval_ms() -> u64 {
    50
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawScript {
    version: u32,
    #[serde(default = "default_quit")]
    quit_on_finish: bool,
    steps: Vec<RawStep>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum RawStep {
    Wait {
        ms: u64,
    },
    Type {
        text: String,
    },
    Action {
        action: String,
    },
    Screenshot {
        #[serde(default)]
        name: Option<String>,
    },
    CaptureSequence {
        frames: u32,
        #[serde(default = "default_interval_ms")]
        interval_ms: u64,
        #[serde(default)]
        prefix: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Step {
    Wait { ms: u64 },
    Type { text: String },
    Action { action: Action },
    Screenshot { file: String },
    CaptureSequence { files: Vec<String>, interval_ms: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Script {
    pub(crate) quit_on_finish: bool,
    pub(crate) steps: Vec<Step>,
    pub(crate) files: Vec<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct Plan {
    pub(crate) script_path: PathBuf,
    pub(crate) output_dir: PathBuf,
    pub(crate) script: Script,
}

/// Allowlist of safe presentation, navigation, and workspace actions that a
/// data-only recording script may invoke via `Desktop::perform`.
///
/// Excludes clipboard, checkpoint, browser launch, window/session close,
/// dictation, and arbitrary mod/text-injection actions.
pub(crate) fn is_allowed_action(action: Action) -> bool {
    use Action::*;
    matches!(
        action,
        NewTab
            | NextTab
            | PreviousTab
            | ShowAllTabs
            | SelectTab1
            | SelectTab2
            | SelectTab3
            | SelectTab4
            | SelectTab5
            | SelectTab6
            | SelectTab7
            | SelectTab8
            | SelectTab9
            | NewPaneLeft
            | NewPaneRight
            | NewPaneAbove
            | NewPaneBelow
            | FocusLeft
            | FocusRight
            | FocusUp
            | FocusDown
            | BalanceTileSizes
            | ResizePaneToFitMainView
            | ExpandPaneToMainView
            | FitToPane
            | FitToMainView
            | FitToAllPanes
            | Overview
            | ToggleTiling
            | ToggleSidePanels
            | ToggleFiletree
            | ToggleFiletreeFocus
            | SettleEffects
            | PaneStatus
            | ResourceMonitor
            | StatusLine
            | Agents
            | AllSessions
            | Messages
            | Notifications
            | Find
            | CopyMode
            | ScrollPageUp
            | ScrollPageDown
            | ScrollTop
            | ScrollBottom
            | IncreaseFontSize
            | DecreaseFontSize
            | ResetFontSize
    )
}

fn is_reserved_windows_name(raw: &str) -> bool {
    matches!(
        raw.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

fn validate_name(raw: &str, max_len: usize, field: &str) -> Result<(), String> {
    if raw.is_empty() || raw.len() > max_len {
        return Err(format!("{field} must be 1..={max_len} characters"));
    }
    if !raw
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(format!(
            "{field} must use only ASCII letters, digits, '-' or '_'"
        ));
    }
    if is_reserved_windows_name(raw) {
        return Err(format!("{field} cannot use reserved device name {raw:?}"));
    }
    Ok(())
}

fn frame_file(index: u32) -> String {
    format!("frame-{index:06}.png")
}

/// Parse and validate a v1 data-only recording script before any action runs.
pub(crate) fn parse_script(bytes: &[u8]) -> Result<Script, String> {
    let text = std::str::from_utf8(bytes).map_err(|e| format!("record script is not UTF-8: {e}"))?;
    let raw: RawScript =
        serde_json::from_str(text).map_err(|e| format!("record script JSON: {e}"))?;
    if raw.version != SCHEMA_VERSION {
        return Err(format!(
            "record script version must be {SCHEMA_VERSION}, got {}",
            raw.version
        ));
    }
    if raw.steps.is_empty() || raw.steps.len() > MAX_STEPS {
        return Err(format!(
            "record script steps must be 1..={MAX_STEPS}, got {}",
            raw.steps.len()
        ));
    }

    let mut steps = Vec::with_capacity(raw.steps.len());
    let mut files = Vec::new();
    let mut seen = BTreeSet::new();
    let mut next_frame: u32 = 0;
    let mut total_wait_ms: u64 = 0;
    let mut total_text_bytes: usize = 0;

    let mut register_file = |file: String, step_index: usize| -> Result<String, String> {
        if files.len() >= MAX_SCREENSHOTS {
            return Err(format!(
                "step {step_index}: recording exceeds {MAX_SCREENSHOTS} screenshots"
            ));
        }
        if !seen.insert(file.to_ascii_lowercase()) {
            return Err(format!("step {step_index}: duplicate screenshot name {file}"));
        }
        files.push(file.clone());
        Ok(file)
    };

    for (index, step) in raw.steps.into_iter().enumerate() {
        match step {
            RawStep::Wait { ms } => {
                if ms > MAX_WAIT_MS {
                    return Err(format!(
                        "step {index}: wait ms must be 0..={MAX_WAIT_MS}, got {ms}"
                    ));
                }
                total_wait_ms = total_wait_ms.saturating_add(ms);
                if total_wait_ms > MAX_TOTAL_WAIT_MS {
                    return Err(format!(
                        "step {index}: total wait time exceeds {MAX_TOTAL_WAIT_MS} ms"
                    ));
                }
                steps.push(Step::Wait { ms });
            }
            RawStep::Type { text } => {
                if text.chars().any(char::is_control) {
                    return Err(format!("step {index}: type only accepts printable text"));
                }
                if text.is_empty() {
                    return Err(format!("step {index}: type text is empty"));
                }
                if text.len() > MAX_TEXT_BYTES {
                    return Err(format!(
                        "step {index}: type text is {} bytes, at most {MAX_TEXT_BYTES}",
                        text.len()
                    ));
                }
                total_text_bytes = total_text_bytes.saturating_add(text.len());
                if total_text_bytes > MAX_TOTAL_TEXT_BYTES {
                    return Err(format!(
                        "step {index}: total typed text exceeds {MAX_TOTAL_TEXT_BYTES} bytes"
                    ));
                }
                steps.push(Step::Type { text });
            }
            RawStep::Action { action } => {
                let Some(parsed) = Action::from_name(&action) else {
                    return Err(format!("step {index}: unknown action {action:?}"));
                };
                if !is_allowed_action(parsed) {
                    return Err(format!(
                        "step {index}: action {action:?} is not allowed in recording scripts"
                    ));
                }
                steps.push(Step::Action { action: parsed });
            }
            RawStep::Screenshot { name } => {
                let file = match name {
                    Some(raw) => {
                        validate_name(&raw, MAX_NAME_LEN, "screenshot name")
                            .map_err(|e| format!("step {index}: {e}"))?;
                        format!("{raw}.png")
                    }
                    None => {
                        let name = frame_file(next_frame);
                        next_frame += 1;
                        name
                    }
                };
                let file = register_file(file, index)?;
                steps.push(Step::Screenshot { file });
            }
            RawStep::CaptureSequence {
                frames,
                interval_ms,
                prefix,
            } => {
                if !(1..=MAX_SEQUENCE_FRAMES).contains(&frames) {
                    return Err(format!(
                        "step {index}: capture_sequence frames must be 1..={MAX_SEQUENCE_FRAMES}, got {frames}"
                    ));
                }
                if !(MIN_INTERVAL_MS..=MAX_INTERVAL_MS).contains(&interval_ms) {
                    return Err(format!(
                        "step {index}: capture_sequence interval_ms must be {MIN_INTERVAL_MS}..={MAX_INTERVAL_MS}, got {interval_ms}"
                    ));
                }
                if let Some(ref p) = prefix {
                    validate_name(p, MAX_PREFIX_LEN, "capture_sequence prefix")
                        .map_err(|e| format!("step {index}: {e}"))?;
                }
                let seq_wait = u64::from(frames.saturating_sub(1)).saturating_mul(interval_ms);
                total_wait_ms = total_wait_ms.saturating_add(seq_wait);
                if total_wait_ms > MAX_TOTAL_WAIT_MS {
                    return Err(format!(
                        "step {index}: total wait time exceeds {MAX_TOTAL_WAIT_MS} ms"
                    ));
                }
                let mut seq_files = Vec::with_capacity(frames as usize);
                for frame in 0..frames {
                    let file = match &prefix {
                        Some(p) => format!("{p}-{frame:06}.png"),
                        None => {
                            let name = frame_file(next_frame);
                            next_frame += 1;
                            name
                        }
                    };
                    seq_files.push(register_file(file, index)?);
                }
                steps.push(Step::CaptureSequence {
                    files: seq_files,
                    interval_ms,
                });
            }
        }
    }

    Ok(Script {
        quit_on_finish: raw.quit_on_finish,
        steps,
        files,
    })
}

fn read_script(path: &Path) -> Result<Script, String> {
    let meta =
        std::fs::metadata(path).map_err(|e| format!("--record-script {}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!(
            "--record-script: {} is not a regular file",
            path.display()
        ));
    }
    let file =
        std::fs::File::open(path).map_err(|e| format!("--record-script {}: {e}", path.display()))?;
    let mut bytes = Vec::new();
    file.take(MAX_SCRIPT_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("--record-script {}: {e}", path.display()))?;
    if bytes.len() as u64 > MAX_SCRIPT_BYTES {
        return Err(format!(
            "--record-script: script is larger than {MAX_SCRIPT_BYTES} bytes"
        ));
    }
    parse_script(&bytes)
}

fn create_output_file(path: &Path) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    options.open(path)
}

/// Validate `--record-script=<file.json>` and `--record-output=<dir>` at launch.
/// Returns `Ok(None)` when neither flag is present.
pub(crate) fn prepare(args: &[String]) -> Result<Option<Plan>, String> {
    prepare_with(args, CAPTURE_SUPPORTED)
}

fn prepare_with(args: &[String], capture_supported: bool) -> Result<Option<Plan>, String> {
    let script_arg = args
        .iter()
        .rev()
        .find_map(|arg| arg.strip_prefix(SCRIPT_FLAG));
    let output_arg = args
        .iter()
        .rev()
        .find_map(|arg| arg.strip_prefix(OUTPUT_FLAG));
    match (script_arg, output_arg) {
        (None, None) => Ok(None),
        (Some(_), None) | (Some(_), Some("")) => {
            Err("--record-script runs only while recording; add --record-output=<dir>.".into())
        }
        (None, Some(_)) | (Some(""), Some(_)) => {
            Err("--record-output requires --record-script=<file.json>.".into())
        }
        (Some(script_str), Some(output_str)) => {
            if !capture_supported {
                return Err("PNG frame capture requires the wgpu or Metal renderer".into());
            }
            let script_path = PathBuf::from(script_str);
            let output_dir = PathBuf::from(output_str);
            let script = read_script(&script_path)?;
            if !output_dir.is_dir() {
                return Err(format!(
                    "--record-output: {} is not an existing directory",
                    output_dir.display()
                ));
            }
            for name in script
                .files
                .iter()
                .map(String::as_str)
                .chain(std::iter::once(MANIFEST))
            {
                let target = output_dir.join(name);
                if std::fs::symlink_metadata(&target).is_ok() {
                    return Err(format!(
                        "--record-output: {} already exists",
                        target.display()
                    ));
                }
            }
            Ok(Some(Plan {
                script_path,
                output_dir,
                script,
            }))
        }
    }
}

struct CaptureRequest {
    path: PathBuf,
    done: async_channel::Sender<Result<[u32; 2], String>>,
}

/// Window-render hook installed only while a scripted recording is active.
#[derive(Default)]
pub(crate) struct Recorder {
    pending: Option<CaptureRequest>,
}

impl Global for Recorder {}

impl Recorder {
    pub(crate) fn wrap(&mut self, root: AnyElement) -> AnyElement {
        let Some(request) = self.pending.take() else {
            return root;
        };
        crate::gpu_canvas::GpuCanvas::new(root, CapturePass(RefCell::new(Some(request))))
            .into_any_element()
    }
}

struct CapturePass(RefCell<Option<CaptureRequest>>);

impl crate::gpu_canvas::Pass for CapturePass {
    fn paint(
        &self,
        frame: crate::gpu_canvas::Frame,
        child: &mut AnyElement,
        w: &mut Window,
        cx: &mut App,
    ) {
        let Some(request) = self.0.borrow_mut().take() else {
            child.paint(w, cx);
            return;
        };
        let [width, height] = frame.extent();
        let result = capture_png(
            w,
            [u64::from(width), u64::from(height)],
            frame.bounds,
            |win| child.paint(win, cx),
            &request.path,
        );
        let _ = request.done.try_send(result);
    }
}

#[cfg_attr(not(any(native_metal, wgpu_renderer, test)), allow(dead_code))]
fn save_rgba_png(
    path: &Path,
    bytes: &[u8],
    width: u32,
    height: u32,
    stride: usize,
    swap_rb: bool,
) -> Result<[u32; 2], String> {
    let row_bytes = width as usize * 4;
    if width == 0 || height == 0 {
        return Err("captured frame has zero extent".into());
    }
    if stride < row_bytes || bytes.len() < height as usize * stride {
        return Err(format!(
            "captured buffer too small for {width}x{height} (stride {stride}, len {})",
            bytes.len()
        ));
    }
    let mut rgba = Vec::with_capacity(row_bytes * height as usize);
    for row in bytes.chunks_exact(stride).take(height as usize) {
        rgba.extend_from_slice(&row[..row_bytes]);
    }
    if swap_rb {
        for pixel in rgba.chunks_exact_mut(4) {
            pixel.swap(0, 2);
        }
    }
    let image = image::RgbaImage::from_raw(width, height, rgba)
        .ok_or_else(|| format!("captured buffer size mismatch for {width}x{height}"))?;
    let mut encoded = Vec::new();
    image
        .write_to(&mut Cursor::new(&mut encoded), image::ImageFormat::Png)
        .map_err(|e| format!("encode {}: {e}", path.display()))?;
    create_output_file(path)
        .and_then(|mut file| file.write_all(&encoded))
        .map_err(|e| format!("save {}: {e}", path.display()))?;
    Ok([width, height])
}

#[cfg(native_metal)]
fn capture_png(
    win: &mut Window,
    [width, height]: [u64; 2],
    bounds: Bounds<Pixels>,
    mut paint: impl FnMut(&mut Window),
    path: &Path,
) -> Result<[u32; 2], String> {
    let stride = (width * 4).next_multiple_of(256);
    let len = height * stride;
    let mut readback = None;
    let texture = win.capture_filtered_layer(
        Some([width, height]),
        |_, win| paint(win),
        crate::objc2_bridge::layer_filter(|fresh, commands| {
            let buffer = fresh
                .device()
                .new_buffer(len, metal::MTLResourceOptions::StorageModeShared);
            let blit = commands.new_blit_command_encoder();
            blit.copy_from_texture_to_buffer(
                fresh,
                0,
                0,
                metal::MTLOrigin { x: 0, y: 0, z: 0 },
                metal::MTLSize {
                    width,
                    height,
                    depth: 1,
                },
                &buffer,
                0,
                stride,
                len,
                metal::MTLBlitOption::empty(),
            );
            blit.end_encoding();
            readback = Some((commands.to_owned(), buffer));
            Some(crate::objc2_bridge::layer(fresh.to_owned()))
        }),
    );
    let Some(texture) = texture else {
        return Err("Metal renderer did not return a captured layer".into());
    };
    win.paint_layer_texture(bounds, 1., texture);
    let Some((commands, buffer)) = readback else {
        return Err("Metal frame readback did not execute".into());
    };
    commands.wait_until_completed();
    if commands.status() != metal::MTLCommandBufferStatus::Completed {
        return Err("Metal command buffer failed during frame capture".into());
    }
    // SAFETY: The GPU blit completed and `buffer` stays alive while saving.
    let bytes = unsafe {
        std::slice::from_raw_parts(buffer.contents().cast::<u8>(), len as usize)
    };
    save_rgba_png(path, bytes, width as u32, height as u32, stride as usize, true)
}

#[cfg(wgpu_renderer)]
fn capture_png(
    win: &mut Window,
    [width, height]: [u64; 2],
    bounds: Bounds<Pixels>,
    mut paint: impl FnMut(&mut Window),
    path: &Path,
) -> Result<[u32; 2], String> {
    use gpui_wgpu::wgpu;
    let stride = (width * 4).next_multiple_of(256);
    let len = height * stride;
    let mut readback: Option<Result<(wgpu::Buffer, bool), String>> = None;
    let texture = win.capture_filtered_layer(
        Some([width, height]),
        |_, win| paint(win),
        crate::gpu_canvas::backend(|fresh, commands| {
            let Some(source) = commands.texture(fresh) else {
                readback = Some(Err("captured wgpu texture unavailable".into()));
                return Some(fresh.clone());
            };
            let actual_w = u64::from(source.width());
            let actual_h = u64::from(source.height());
            if actual_w != width || actual_h != height {
                readback = Some(Err(format!(
                    "captured texture size {actual_w}x{actual_h} did not match expected {width}x{height}"
                )));
                return Some(fresh.clone());
            }
            let swap_rb = matches!(
                source.format(),
                wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb
            );
            let device = commands.device();
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Scripted recording capture"),
                size: len,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let mut encoder = device.create_command_encoder(&Default::default());
            encoder.copy_texture_to_buffer(
                source.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: &buffer,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(stride as u32),
                        rows_per_image: Some(height as u32),
                    },
                },
                source.size(),
            );
            let submission = commands.queue().submit([encoder.finish()]);
            let (tx, rx) = std::sync::mpsc::channel();
            buffer
                .slice(..)
                .map_async(wgpu::MapMode::Read, move |result| {
                    let _ = tx.send(result);
                });
            let timeout = Duration::from_secs(10);
            if let Err(error) = device.poll(wgpu::PollType::Wait {
                submission_index: Some(submission),
                timeout: Some(timeout),
            }) {
                readback = Some(Err(format!("wgpu readback poll failed: {error}")));
                return Some(fresh.clone());
            }
            match rx.recv_timeout(timeout) {
                Ok(Ok(())) => readback = Some(Ok((buffer, swap_rb))),
                Ok(Err(error)) => {
                    readback = Some(Err(format!("wgpu buffer map failed: {error}")));
                }
                Err(_) => {
                    readback = Some(Err("wgpu frame readback timed out".into()));
                }
            }
            Some(fresh.clone())
        }),
    );
    let Some(texture) = texture else {
        return Err("wgpu renderer did not return a captured layer".into());
    };
    win.paint_layer_texture(bounds, 1., texture);
    let (buffer, swap_rb) =
        readback.ok_or_else(|| "wgpu frame readback did not execute".to_owned())??;
    let mapped = buffer
        .slice(..)
        .get_mapped_range()
        .map_err(|e| format!("read captured pixels: {e}"))?;
    save_rgba_png(
        path,
        &mapped,
        width as u32,
        height as u32,
        stride as usize,
        swap_rb,
    )
}

#[cfg(not(any(native_metal, wgpu_renderer)))]
fn capture_png(
    win: &mut Window,
    _extent: [u64; 2],
    _bounds: Bounds<Pixels>,
    mut paint: impl FnMut(&mut Window),
    _path: &Path,
) -> Result<[u32; 2], String> {
    paint(win);
    Err("PNG frame capture requires the wgpu or Metal renderer".into())
}

fn ready_terminal(ui: &Desktop) -> Option<u64> {
    let pane = ui.pane.filter(|&id| id < pane_id::CHROMIUM_BASE)?;
    let ready = ui.workspace_topology_ready
        && !ui.connection.client.is_remote()
        && ui.frames.contains_key(&pane)
        && ui.can_target_pane(pane);
    ready.then_some(pane)
}

fn capture_frame(
    handle: WindowHandle<Desktop>,
    path: &Path,
    cx: &mut gpui::AsyncApp,
) -> Result<[u32; 2], String> {
    let (tx, rx) = async_channel::bounded(1);
    cx.update(|cx| {
        cx.global_mut::<Recorder>().pending = Some(CaptureRequest {
            path: path.to_path_buf(),
            done: tx,
        });
    });
    cx.update_window(handle.into(), |_, win, cx| {
        win.refresh();
        win.draw(cx).clear(cx);
    })
    .map_err(|e| format!("window closed during capture: {e}"))?;
    rx.try_recv()
        .map_err(|_| format!("frame was not captured for {}", path.display()))?
}

async fn execute_plan(
    plan: &Plan,
    handle: WindowHandle<Desktop>,
    started: Instant,
    captures: &mut Vec<Value>,
    completed_steps: &mut usize,
    cx: &mut gpui::AsyncApp,
) -> Result<(), String> {
    loop {
        let ready = handle
            .update(cx, |ui, _, _| ready_terminal(ui).is_some())
            .map_err(|e| format!("window closed before workspace was ready: {e}"))?;
        if ready {
            break;
        }
        if started.elapsed() >= READY_TIMEOUT {
            return Err("timed out waiting for a focused terminal pane".into());
        }
        cx.background_executor().timer(READY_POLL).await;
    }

    for (step_index, step) in plan.script.steps.iter().enumerate() {
        match step {
            Step::Wait { ms } => {
                if *ms > 0 {
                    cx.background_executor()
                        .timer(Duration::from_millis(*ms))
                        .await;
                }
            }
            Step::Type { text } => {
                handle
                    .update(cx, |ui, _, cx| -> Result<(), String> {
                        let pane = ready_terminal(ui).ok_or_else(|| {
                            format!("step {step_index}: no focused terminal pane is ready")
                        })?;
                        ui.send_pane_input(pane, text.as_bytes())
                            .map_err(|e| format!("step {step_index}: send input: {e}"))?;
                        cx.notify();
                        Ok(())
                    })
                    .map_err(|e| format!("step {step_index}: window closed: {e}"))??;
            }
            Step::Action { action } => {
                let action = *action;
                handle
                    .update(cx, |ui, _, cx| -> Result<(), String> {
                        ui.perform(action, cx).map_err(|e| {
                            format!("step {step_index}: action {}: {e}", action.name())
                        })?;
                        cx.notify();
                        Ok(())
                    })
                    .map_err(|e| format!("step {step_index}: window closed: {e}"))??;
            }
            Step::Screenshot { file } => {
                let [width, height] = capture_frame(handle, &plan.output_dir.join(file), cx)?;
                captures.push(json!({
                    "step": step_index,
                    "image": file,
                    "width": width,
                    "height": height,
                    "elapsed_ms": started.elapsed().as_secs_f64() * 1000.,
                }));
            }
            Step::CaptureSequence { files, interval_ms } => {
                for (frame_index, file) in files.iter().enumerate() {
                    if frame_index > 0 {
                        cx.background_executor()
                            .timer(Duration::from_millis(*interval_ms))
                            .await;
                    }
                    let [width, height] =
                        capture_frame(handle, &plan.output_dir.join(file), cx)?;
                    captures.push(json!({
                        "step": step_index,
                        "frame": frame_index,
                        "image": file,
                        "width": width,
                        "height": height,
                        "elapsed_ms": started.elapsed().as_secs_f64() * 1000.,
                    }));
                }
            }
        }
        *completed_steps = step_index + 1;
    }
    Ok(())
}

/// Run a validated recording plan against `handle`, saving PNGs and `recording.json`.
pub(crate) fn run(plan: Plan, handle: WindowHandle<Desktop>, cx: &mut App) {
    cx.set_global(Recorder::default());
    cx.spawn(async move |cx| {
        let started = Instant::now();
        let mut captures: Vec<Value> = Vec::new();
        let mut completed_steps: usize = 0;
        let outcome = execute_plan(
            &plan,
            handle,
            started,
            &mut captures,
            &mut completed_steps,
            cx,
        )
        .await;

        let _ = handle.update(cx, |ui, _, cx| {
            ui.launch_options.recording = false;
            cx.notify();
        });
        let manifest = json!({
            "version": SCHEMA_VERSION,
            "status": if outcome.is_ok() { "ok" } else { "error" },
            "error": outcome.as_ref().err(),
            "script": plan.script_path,
            "steps_total": plan.script.steps.len(),
            "steps_completed": completed_steps,
            "screenshots": captures,
            "elapsed_ms": started.elapsed().as_secs_f64() * 1000.,
        });
        if let Ok(bytes) = serde_json::to_vec_pretty(&manifest)
            && let Err(error) = create_output_file(&plan.output_dir.join(MANIFEST))
                .and_then(|mut file| file.write_all(&bytes))
        {
            eprintln!("record-script: failed to write {MANIFEST}: {error}");
        }
        if let Err(ref error) = outcome {
            eprintln!("record-script failed: {error}");
            let _ = handle.update(cx, |ui, _, cx| {
                ui.messages.record(format!("Recording script failed: {error}"));
                cx.notify();
            });
        }
        let _ = cx.update(|cx| {
            if cx.has_global::<Recorder>() {
                cx.global_mut::<Recorder>().pending = None;
            }
            if plan.script.quit_on_finish {
                cx.quit();
            }
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(json: &str) -> Result<Script, String> {
        parse_script(json.as_bytes())
    }

    #[test]
    fn valid_data_only_script_parses_and_plans_outputs() {
        let script = parse(
            r#"{
                "version": 1,
                "steps": [
                    {"type": "wait", "ms": 250},
                    {"type": "screenshot", "name": "start"},
                    {"type": "type", "text": "hi"},
                    {"type": "action", "action": "NewPaneRight"},
                    {"type": "capture_sequence", "frames": 2, "interval_ms": 50, "prefix": "split"},
                    {"type": "screenshot"}
                ]
            }"#,
        )
        .unwrap();
        assert!(script.quit_on_finish);
        assert_eq!(script.steps.len(), 6);
        assert_eq!(
            script.files,
            ["start.png", "split-000000.png", "split-000001.png", "frame-000000.png"]
        );
    }

    #[test]
    fn rejects_wrong_version_unknown_fields_and_disallowed_actions() {
        assert!(parse(r#"{"version": 2, "steps": [{"type": "wait", "ms": 1}]}"#).is_err());
        assert!(parse(r#"{"version": 1, "steps": []}"#).is_err());
        assert!(parse(r#"{"version": 1, "shell": "sh", "steps": [{"type": "wait", "ms": 1}]}"#).is_err());
        assert!(parse(r#"{"version": 1, "steps": [{"type": "exec", "cmd": "ls"}]}"#).is_err());
        assert!(parse(r#"{"version":1,"steps":[{"type":"type","text":"hello\r"}]}"#).is_err());
        for forbidden in ["ClosePane", "CloseTab", "SendText", "NewWindow", "CloseWindow", "CloseSession", "Checkpoints", "OpenPanel", "NewChromium", "Paste", "Copy"] {
            let raw = format!(r#"{{"version": 1, "steps": [{{"type": "action", "action": "{forbidden}"}}]}}"#);
            assert!(parse(&raw).is_err(), "accepted disallowed action {forbidden}");
        }
    }

    #[test]
    fn rejects_path_traversal_duplicates_and_bounds_violations() {
        for bad_name in ["", "../escape", "sub/frame", "a\\b", "has space", "bad.png"] {
            let raw = format!(r#"{{"version": 1, "steps": [{{"type": "screenshot", "name": "{bad_name}"}}]}}"#);
            assert!(parse(&raw).is_err(), "accepted unsafe name {bad_name:?}");
        }
        assert!(
            parse(r#"{"version": 1, "steps": [{"type": "screenshot", "name": "dup"}, {"type": "screenshot", "name": "dup"}]}"#)
                .is_err()
        );
        assert!(parse(r#"{"version": 1, "steps": [{"type": "wait", "ms": 30001}]}"#).is_err());
        assert!(parse(r#"{"version": 1, "steps": [{"type": "type", "text": ""}]}"#).is_err());
        assert!(parse(r#"{"version": 1, "steps": [{"type": "capture_sequence", "frames": 0}]}"#).is_err());
        assert!(parse(r#"{"version": 1, "steps": [{"type": "capture_sequence", "frames": 601}]}"#).is_err());
        assert!(parse(r#"{"version": 1, "steps": [{"type": "capture_sequence", "frames": 2, "interval_ms": 10}]}"#).is_err());
    }

    #[test]
    fn prepare_requires_paired_flags_and_refuses_existing_outputs() {
        let dir = tempfile::tempdir().unwrap();
        let script_path = dir.path().join("demo.json");
        std::fs::write(
            &script_path,
            r#"{"version": 1, "steps": [{"type": "screenshot", "name": "shot"}]}"#,
        )
        .unwrap();
        let out_dir = dir.path().join("out");
        std::fs::create_dir(&out_dir).unwrap();

        assert!(prepare(&[]).unwrap().is_none());
        assert!(prepare(&[format!("{SCRIPT_FLAG}{}", script_path.display())]).is_err());
        assert!(prepare(&[format!("{OUTPUT_FLAG}{}", out_dir.display())]).is_err());

        let args = vec![
            format!("{SCRIPT_FLAG}{}", script_path.display()),
            format!("{OUTPUT_FLAG}{}", out_dir.display()),
        ];
        assert!(prepare_with(&args, false).is_err());
        let plan = prepare_with(&args, true).unwrap().unwrap();
        assert_eq!(plan.script.files, ["shot.png"]);

        // Preexisting target file must be refused rather than overwritten.
        std::fs::write(out_dir.join("shot.png"), b"old").unwrap();
        assert!(prepare_with(&args, true).is_err());
    }

    #[test]
    fn rejects_case_insensitive_collisions_and_reserved_windows_names() {
        assert!(
            parse(r#"{"version": 1, "steps": [{"type": "screenshot", "name": "Shot"}, {"type": "screenshot", "name": "shot"}]}"#)
                .is_err()
        );
        for reserved in ["CON", "con", "Prn", "AUX", "nul", "COM1", "com9", "LPT1", "lpt9"] {
            let raw = format!(
                r#"{{"version": 1, "steps": [{{"type": "screenshot", "name": "{reserved}"}}]}}"#
            );
            assert!(parse(&raw).is_err(), "accepted reserved name {reserved}");
        }
    }

    #[test]
    fn save_rgba_png_swaps_bgra_and_rejects_short_buffers() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("frame.png");
        // 1x1 BGRA pixel: B=10, G=20, R=30, A=255.
        let mut buf = vec![0u8; 256];
        buf[0..4].copy_from_slice(&[10, 20, 30, 255]);
        assert_eq!(save_rgba_png(&out, &buf, 1, 1, 256, true), Ok([1, 1]));
        let decoded = image::open(&out).unwrap().to_rgba8();
        assert_eq!(decoded.get_pixel(0, 0).0, [30, 20, 10, 255]);
        // Exclusive creation refuses overwriting an existing output file.
        assert!(save_rgba_png(&out, &buf, 1, 1, 256, true).is_err());
        assert!(save_rgba_png(&out, &buf[..2], 1, 1, 256, true).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn refuses_dangling_symlinks_in_prepare_and_save() {
        let dir = tempfile::tempdir().unwrap();
        let script_path = dir.path().join("demo.json");
        std::fs::write(
            &script_path,
            r#"{"version": 1, "steps": [{"type": "screenshot", "name": "shot"}]}"#,
        )
        .unwrap();
        let out_dir = dir.path().join("out");
        std::fs::create_dir(&out_dir).unwrap();
        let outside = dir.path().join("outside-target.png");
        let link = out_dir.join("shot.png");
        std::os::unix::fs::symlink(&outside, &link).unwrap();

        let args = vec![
            format!("{SCRIPT_FLAG}{}", script_path.display()),
            format!("{OUTPUT_FLAG}{}", out_dir.display()),
        ];
        assert!(prepare_with(&args, true).is_err());

        let mut buf = vec![0u8; 256];
        buf[0..4].copy_from_slice(&[10, 20, 30, 255]);
        assert!(save_rgba_png(&link, &buf, 1, 1, 256, true).is_err());
        assert!(!outside.exists());
    }

    #[test]
    fn prepare_refuses_existing_manifest_and_missing_output_dir() {
        let dir = tempfile::tempdir().unwrap();
        let script_path = dir.path().join("demo.json");
        std::fs::write(
            &script_path,
            r#"{"version": 1, "quit_on_finish": false, "steps": [{"type": "screenshot", "name": "shot"}]}"#,
        )
        .unwrap();
        let missing_dir = dir.path().join("missing");
        let args = vec![
            format!("{SCRIPT_FLAG}{}", script_path.display()),
            format!("{OUTPUT_FLAG}{}", missing_dir.display()),
        ];
        assert!(prepare_with(&args, true).is_err());

        let out_dir = dir.path().join("out");
        std::fs::create_dir(&out_dir).unwrap();
        let args = vec![
            format!("{SCRIPT_FLAG}{}", script_path.display()),
            format!("{OUTPUT_FLAG}{}", out_dir.display()),
        ];
        let plan = prepare_with(&args, true).unwrap().unwrap();
        assert!(!plan.script.quit_on_finish);

        std::fs::write(out_dir.join(MANIFEST), b"{}").unwrap();
        assert!(prepare_with(&args, true).is_err());
    }

    #[test]
    fn enforces_total_wait_budget_and_handles_rgba_and_zero_extent() {
        // 600 frames at 500 ms interval = 299,500 ms > MAX_TOTAL_WAIT_MS (180,000 ms).
        assert!(
            parse(r#"{"version": 1, "steps": [{"type": "capture_sequence", "frames": 600, "interval_ms": 500}]}"#)
                .is_err()
        );
        // Unnamed capture_sequence and screenshot share the sequential frame counter.
        let seq = parse(
            r#"{"version": 1, "steps": [{"type": "capture_sequence", "frames": 2, "interval_ms": 20}, {"type": "screenshot"}]}"#,
        )
        .unwrap();
        assert_eq!(seq.files, ["frame-000000.png", "frame-000001.png", "frame-000002.png"]);

        let dir = tempfile::tempdir().unwrap();
        let rgba_out = dir.path().join("rgba.png");
        let mut buf = vec![0u8; 256];
        buf[0..4].copy_from_slice(&[40, 50, 60, 255]);
        assert_eq!(save_rgba_png(&rgba_out, &buf, 1, 1, 256, false), Ok([1, 1]));
        let decoded = image::open(&rgba_out).unwrap().to_rgba8();
        assert_eq!(decoded.get_pixel(0, 0).0, [40, 50, 60, 255]);
        assert!(save_rgba_png(&dir.path().join("zero.png"), &buf, 0, 1, 256, false).is_err());
        assert!(save_rgba_png(&dir.path().join("zero-h.png"), &buf, 1, 0, 256, false).is_err());
    }
}
