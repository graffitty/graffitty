//! Run with --features terminal-bench -- --bench-terminal on macOS.
//! Pass --verify-fields to check first focus and resize in a hidden login field.
//! Pass --uncapped-background to isolate GPUI’s inactive-window limit.
//! Use --full-redraw as a control or --verify-patches for a blocking pixel comparison.
//! Add --hold-ink to --verify-patches to keep the last patched texture, as a
//! drawn frame does, so patches take the shared (copy-on-write) path.
//! Use --offscreen for GPU submissions without display pacing or a visible window.
//! Use --progress-panes=N to update N terminals together (default 1).
//! In offscreen mode GRAFFITTY_TEST_GRID_DIR saves sample frames for image comparisons.
//! Force redraws in a standalone window without a session server or PTYs.
use crate::{
    mod_panel::Workspace, terminal, terminal_cache, terminal_fonts::FontSet, terminal_runs,
};
use gpui::*;
use graffitty_protocol::{Cell, Frame};
use graffitty_terminal_core::screen::Decorations;
use std::{rc::Rc, time::Instant};

mod workspace;
pub(super) use workspace::{WorkspaceTrial, run_fly_away_order, run_workspace};

thread_local! {
    pub(crate) static VERIFY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(crate) static TRANSIENT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(crate) static FULL_REDRAW: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static STAGES: std::cell::RefCell<Vec<(&'static str, Instant)>> = const { std::cell::RefCell::new(Vec::new()) };
    static PAINT_END: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
    pub(crate) static CAPTURES: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
    #[cfg(feature = "macos-wgpu")]
    static PAINT_TICK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static PATCHES: std::cell::Cell<(u64,u64,u64)> = const { std::cell::Cell::new((0,0,0)) };
    /// wgpu patches of a drawn front: count, full copies skipped, scanlines not copied.
    static SHARED: std::cell::Cell<(u64,u64,u64)> = const { std::cell::Cell::new((0,0,0)) };
    /// `--hold-ink`: keep the latest patched texture until the next patch replaces it.
    static HOLD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static HELD: std::cell::RefCell<Option<LayerTexture>> = const { std::cell::RefCell::new(None) };
    static TRANSITION: std::cell::RefCell<TransitionPaint> = std::cell::RefCell::new(TransitionPaint::default());
    /// `GRAFFITTY_TEST_DIRECT_TEXT`: `(direct paints, of which motion-density paints)`.
    static DIRECT_PAINTS: std::cell::Cell<(u32, u32)> = const { std::cell::Cell::new((0, 0)) };
}

/// Offline A/B only: paint terminals as shipped Android does (no retained
/// ink, the `not(retained_ink)` draw, pane `overflow_hidden`, leaving layers navigating).
/// `GRAFFITTY_TEST_DIRECT_TEXT=motion` keeps Android's motion glyph density;
/// `static` paints the same direct path at the window density throughout.
/// Unset keeps the macOS path. It is a device comparison only, not a device result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DirectText {
    Off,
    Motion,
    Static,
}

impl DirectText {
    pub(crate) fn parse(value: Option<&str>) -> Result<Self, String> {
        match value {
            None => Ok(Self::Off),
            Some("motion") => Ok(Self::Motion),
            Some("static") => Ok(Self::Static),
            Some(other) => Err(format!("GRAFFITTY_TEST_DIRECT_TEXT must be motion or static, not {other:?}")),
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Motion => "motion",
            Self::Static => "static",
        }
    }
}

/// The process's `GRAFFITTY_TEST_DIRECT_TEXT`, read once (every pane asks every frame).
pub(crate) fn direct_text() -> DirectText {
    static MODE: std::sync::OnceLock<DirectText> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| {
        let value = std::env::var("GRAFFITTY_TEST_DIRECT_TEXT").ok();
        DirectText::parse(value.as_deref()).unwrap_or_else(|error| panic!("{error}"))
    })
}

/// Paint: a terminal took the direct path; `moving` when it used the motion density.
pub(crate) fn note_direct_paint(moving: bool) {
    DIRECT_PAINTS.with(|n| {
        let (direct, motion) = n.get();
        n.set((direct + 1, motion + u32::from(moving)));
    });
}

/// `(direct paints, motion-density paints)` since the last call.
pub(crate) fn take_direct_paints() -> (u32, u32) {
    DIRECT_PAINTS.take()
}

/// What a drawn frame of a tab Push/Pull painted (tests/gpui/graph_tab_push_bench.py).
/// Push/Pull zooms and fades the live panes and graph; only Fly session
/// switches take snapshots. Layers register what they lay out at render;
/// the painters report what actually reached paint, so a layer replaced by
/// a texture, skipped or faded out paints nothing here.
#[derive(Default)]
pub(crate) struct TransitionPaint {
    /// Tab-level snapshots or layer captures painted, by kind
    /// (`note_tab_snapshot`); per-pane retained ink is `CAPTURES`.
    pub snapshots: std::collections::BTreeMap<&'static str, u32>,
    /// Render: `(pane, frame identity, outgoing, live)` for each pane a
    /// Push/Pull layer laid out; `live` when that frame was the pane's
    /// newest scene then (not a preview, copy or snapshot).
    pub panes: Vec<(u64, usize, bool, bool)>,
    /// Paint: each frame a terminal surface painted, held so identities stay unique.
    pub painted: Vec<Rc<Frame>>,
    /// Render: `(outgoing, graph identity)` for each graph a Push/Pull layer laid out.
    pub graphs: Vec<(bool, usize)>,
    /// Paint: `(graph identity, wires)` for each transition graph painted.
    pub painted_graphs: Vec<(usize, usize)>,
}

impl TransitionPaint {
    /// Push/Pull panes a terminal surface painted this frame: `(pane, outgoing, frame)`.
    pub fn painted_panes(&self) -> impl Iterator<Item = (u64, bool, &Rc<Frame>)> {
        self.panes.iter().filter_map(|&(id, identity, outgoing, _)| {
            let frame = self.painted.iter().find(|f| Rc::as_ptr(f) as usize == identity)?;
            Some((id, outgoing, frame))
        })
    }

    /// Push/Pull graphs painted this frame: `(outgoing, wires)`.
    pub fn painted_graphs(&self) -> impl Iterator<Item = (bool, usize)> {
        self.graphs.iter().filter_map(|&(outgoing, identity)| {
            let &(_, wires) = self.painted_graphs.iter().find(|(id, _)| *id == identity)?;
            Some((outgoing, wires))
        })
    }
}

/// A tab-level snapshot or layer capture of `kind` painted: Push/Pull must
/// take none (only Fly session switches do).
pub(crate) fn note_tab_snapshot(kind: &'static str) {
    TRANSITION.with_borrow_mut(|paint| *paint.snapshots.entry(kind).or_default() += 1);
}

/// Render: a Push/Pull layer laid out pane `id` with `frame`; `outgoing`
/// for the departing tab, `live` when `frame` is the pane's newest scene.
pub(crate) fn note_transition_pane(id: u64, frame: &Rc<Frame>, outgoing: bool, live: bool) {
    TRANSITION.with_borrow_mut(|paint| paint.panes.push((id, Rc::as_ptr(frame) as usize, outgoing, live)));
}

/// Paint: a terminal surface painted `frame`. Kept only in frames whose
/// render laid out a Push/Pull pane, so other benches hold no frames.
pub(crate) fn note_terminal_paint(frame: &Rc<Frame>) {
    TRANSITION.with_borrow_mut(|paint| if !paint.panes.is_empty() { paint.painted.push(frame.clone()) });
}

/// Render: a Push/Pull layer laid out its tab's graph (`graph`: its identity).
pub(crate) fn note_transition_graph(outgoing: bool, graph: usize) {
    TRANSITION.with_borrow_mut(|paint| paint.graphs.push((outgoing, graph)));
}

/// Paint: a transition graph painted `wires` wires (kept as `note_terminal_paint`).
pub(crate) fn note_graph_paint(graph: usize, wires: usize) {
    TRANSITION.with_borrow_mut(|paint| if !paint.graphs.is_empty() { paint.painted_graphs.push((graph, wires)) });
}

/// The highest `tick N` a frame shows (the bench's ticking pane prints one
/// every 30 ms), read from its cells.
pub(crate) fn latest_tick(frame: &Frame) -> Option<u64> {
    frame.lines.iter().filter_map(|line| {
        let text: String = line.iter().map(|cell| cell.2.as_str()).collect();
        text.match_indices("tick ").filter_map(|(at, word)| {
            let digits: String = text[at + word.len()..].chars().take_while(char::is_ascii_digit).collect();
            digits.parse().ok()
        }).max()
    }).max()
}

/// This frame's Push/Pull paint, emptied for the next.
pub(crate) fn take_transition() -> TransitionPaint {
    TRANSITION.take()
}

pub(super) fn stage(name: &'static str) {
    STAGES.with_borrow_mut(|stages| {
        if stages.len() < 16 {
            stages.push((name, Instant::now()));
        }
    });
}

pub(crate) fn note_patch(height: u64, full: u64) {
    let (count, pixels, total) = PATCHES.get();
    PATCHES.set((count + 1, pixels + height, total + full));
}

/// A patch whose front a drawn frame holds; `skipped`: the full copy's scanlines a trailing spare avoided.
#[cfg_attr(native_metal, allow(dead_code))]
pub(crate) fn note_shared_patch(skipped: Option<u64>) {
    let (count, skips, rows) = SHARED.get();
    SHARED.set((count + 1, skips + u64::from(skipped.is_some()), rows + skipped.unwrap_or(0)));
}

// Test only. Read both images on the same queue after the patch and a fresh draw.
pub(crate) fn compare_ink(
    win: &mut Window,
    updated: &LayerTexture,
    [width, height]: [u64; 2],
    paint: impl FnMut(&mut Window),
) {
    read_layers(
        win,
        Some(updated),
        [width, height],
        paint,
        |bytes, stride| {
            let len = height * stride;
            let (expected, actual) = bytes.split_at(len as usize);
            for (i, (a, b)) in expected
                .chunks_exact(stride as usize)
                .zip(actual.chunks_exact(stride as usize))
                .enumerate()
            {
                assert!(
                    a[..width as usize * 4] == b[..width as usize * 4],
                    "Terminal patch differs from full redraw at scanline {i}"
                );
            }
        },
    );
    // Like the previous visible scene: the next patch cannot write this texture in place.
    if HOLD.get() {
        HELD.set(Some(updated.clone()));
    }
}

fn read_layers(
    win: &mut Window,
    updated: Option<&LayerTexture>,
    [width, height]: [u64; 2],
    mut paint: impl FnMut(&mut Window),
    read: impl FnOnce(&[u8], u64),
) {
    let stride = (width * 4).next_multiple_of(256);
    let len = height * stride;
    let total = if updated.is_some() { len * 2 } else { len };
    let mut readback = None;
    win.capture_filtered_layer(
        Some([width, height]),
        |_, win| paint(win),
        #[cfg(native_metal)]
        crate::objc2_bridge::layer_filter(|fresh, commands| {
            let buffer = fresh
                .device()
                .new_buffer(total, metal::MTLResourceOptions::StorageModeShared);
            let blit = commands.new_blit_command_encoder();
            let second = match updated {
                Some(layer) => Some((len, crate::objc2_bridge::texture(layer)?)),
                None => None,
            };
            for (offset, source) in std::iter::once((0, fresh)).chain(second) {
                blit.copy_from_texture_to_buffer(
                    source,
                    0,
                    0,
                    metal::MTLOrigin { x: 0, y: 0, z: 0 },
                    metal::MTLSize {
                        width,
                        height,
                        depth: 1,
                    },
                    &buffer,
                    offset,
                    stride,
                    len,
                    metal::MTLBlitOption::empty(),
                );
            }
            blit.end_encoding();
            readback = Some((commands.to_owned(), buffer));
            Some(crate::objc2_bridge::layer(fresh.to_owned()))
        }),
        #[cfg(not(native_metal))]
        crate::gpu_canvas::backend(|fresh, commands| {
            use gpui_wgpu::wgpu;
            let device = commands.device();
            let buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("Terminal patch verification"),
                size: total,
                usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let mut encoder = device.create_command_encoder(&Default::default());
            for (offset, layer) in std::iter::once((0, fresh)).chain(updated.map(|t| (len, t))) {
                let source = commands.texture(layer)?;
                assert_eq!(
                    [source.width() as u64, source.height() as u64],
                    [width, height]
                );
                encoder.copy_texture_to_buffer(
                    source.as_image_copy(),
                    wgpu::TexelCopyBufferInfo {
                        buffer: &buffer,
                        layout: wgpu::TexelCopyBufferLayout {
                            offset,
                            bytes_per_row: Some(stride as u32),
                            rows_per_image: Some(height as u32),
                        },
                    },
                    source.size(),
                );
            }
            let submission = commands.queue().submit([encoder.finish()]);
            let (tx, rx) = std::sync::mpsc::channel();
            buffer
                .slice(..)
                .map_async(wgpu::MapMode::Read, move |result| {
                    let _ = tx.send(result);
                });
            let timeout = std::time::Duration::from_secs(10);
            device
                .poll(wgpu::PollType::Wait {
                    submission_index: Some(submission),
                    timeout: Some(timeout),
                })
                .expect("terminal patch readback timed out");
            rx.recv_timeout(timeout).unwrap().unwrap();
            readback = Some(buffer);
            Some(fresh.clone())
        }),
    )
    .expect("capture reference ink");
    #[cfg(native_metal)]
    let bytes = {
        let (commands, buffer) = readback.as_ref().unwrap();
        commands.wait_until_completed();
        assert_eq!(commands.status(), metal::MTLCommandBufferStatus::Completed);
        // SAFETY: The GPU copies completed and the buffer outlives the comparison.
        unsafe { std::slice::from_raw_parts(buffer.contents().cast::<u8>(), total as usize) }
    };
    #[cfg(not(native_metal))]
    let bytes = readback
        .as_ref()
        .unwrap()
        .slice(..)
        .get_mapped_range()
        .expect("read terminal patch pixels");
    read(&bytes, stride);
}

const WARM: usize = 8;
const SAMPLES: usize = 60;
const PHASES: [&str; 3] = ["static", "zoom", "progress"];

#[derive(Default)]
struct Samples {
    paint: Vec<f64>,
    interval: Vec<f64>,
    active: usize,
    #[cfg(feature = "macos-wgpu")]
    paint_counts: [u64; 4],
    last: Option<Instant>,
}

struct Offscreen(Option<std::path::PathBuf>);

impl crate::gpu_canvas::Pass for Offscreen {
    fn paint(
        &self,
        frame: crate::gpu_canvas::Frame,
        child: &mut AnyElement,
        w: &mut Window,
        cx: &mut App,
    ) {
        stage("paint");
        if let Some(path) = &self.0 {
            let [width, height] = frame.extent();
            read_layers(
                w,
                None,
                [width.into(), height.into()],
                |win| child.paint(win, cx),
                |bytes, stride| {
                    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
                    for row in bytes.chunks_exact(stride as usize) {
                        rgba.extend_from_slice(&row[..width as usize * 4]);
                    }
                    // Both Mac renderers use BGRA8 layers.
                    for pixel in rgba.chunks_exact_mut(4) {
                        pixel.swap(0, 2);
                    }
                    image::save_buffer(path, &rgba, width, height, image::ColorType::Rgba8)
                        .expect("save grid frame");
                },
            );
            return;
        }
        w.capture_layer(None, |_, w| {
            child.paint(w, cx);
            #[cfg(feature = "macos-wgpu")]
            workspace::PAINT_COUNTS.set(gpui_wgpu::take_render_counts());
            #[cfg(feature = "macos-wgpu")]
            workspace::PAINT_PASSES.set(gpui_wgpu::take_pass_counts());
            #[cfg(feature = "macos-wgpu")]
            workspace::PAINT_PROFILE.set(gpui_wgpu::take_profile());
            PAINT_END.set(Some(Instant::now()));
        })
        .expect("offscreen terminal composition");
    }
}

struct Bench {
    progress_panes: usize,
    offscreen: bool,
    capture: Option<std::path::PathBuf>,
    transient: bool,
    frames: Vec<Rc<Frame>>,
    fonts: Rc<FontSet>,
    decorations: Rc<Decorations>,
    tick: usize,
    samples: Rc<std::cell::RefCell<Samples>>,
}

fn fixture(id: usize) -> Rc<Frame> {
    let lines = (0..24)
        .map(|row| {
            let line = format!("pane {id:02} row {row:02}  {}", "rendering ".repeat(7));
            line.chars()
                .take(80)
                .enumerate()
                .map(|(i, c)| {
                    Cell(
                        i as u16,
                        1,
                        c.to_string(),
                        "#ffffff".into(),
                        "#202020".into(),
                        0,
                    )
                })
                .collect()
        })
        .collect();
    Rc::new(Frame {
        columns: 80,
        rows: 24,
        lines,
        foreground: "#ffffff".into(),
        background: "#202020".into(),
        title: String::new(),
        exited: false,
        font_size: 14,
        cursor: vec![],
        cursor_color: None,
        cursor_style: 0,
        input_modes: vec![],
        kitty_keys: 0,
    })
}

fn report(name: &str, values: &mut [f64]) {
    values.sort_by(f64::total_cmp);
    eprintln!(
        "{name} n={} median={:.3}ms p95={:.3}ms",
        values.len(),
        values[values.len() / 2],
        values[(values.len() * 95).div_ceil(100) - 1]
    );
}

impl Render for Bench {
    fn render(&mut self, win: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let start = Instant::now();
        let phase = self.tick / (WARM + SAMPLES);
        let index = self.tick % (WARM + SAMPLES);
        self.tick += 1;
        if phase == PHASES.len() {
            return div();
        }
        #[cfg(feature = "macos-wgpu")]
        PAINT_TICK.set(self.tick);
        let record = index >= WARM;
        // Exclude the preceding frame's offscreen composite.
        #[cfg(feature = "macos-wgpu")]
        let _ = gpui_wgpu::take_render_counts();
        if index == WARM {
            PATCHES.set((0, 0, 0));
            SHARED.set((0, 0, 0));
        }
        let mut stats = self.samples.borrow_mut();
        if let Some(previous) = stats.last.replace(start)
            && record
        {
            stats
                .interval
                .push(start.duration_since(previous).as_secs_f64() * 1000.);
        }
        drop(stats);
        if phase == 2 {
            for (pane, slot) in self.frames.iter_mut().take(self.progress_panes).enumerate() {
                let old = &*slot;
                let mut frame = (**old).clone();
                let row = if VERIFY.get() {
                    [23, 12, 0, 9][index / 17]
                } else {
                    23
                };
                if VERIFY.get() {
                    frame.cursor = vec![(index % 80) as u16, row as u16];
                    frame.lines[row][0].4 = if index % 2 == 0 { "#ffff00" } else { "#202020" }.into();
                }
                for (i, cell) in frame.lines[row].iter_mut().enumerate() {
                    cell.2 = if i <= (index + pane) % 80 { "#" } else { "-" }.into();
                }
                let next = Rc::new(frame);
                terminal_runs::replace(old, &next, &self.decorations);
                *slot = next;
            }
        }
        terminal_cache::begin_frame();
        terminal_runs::begin_frame();
        let view = win.viewport_size();
        let fit = (f32::from(view.width) / 6500.).min(f32::from(view.height) / 3940.);
        let scale = fit
            * if phase == 1 {
                0.9 + 0.1 * (index as f32 * 0.12).sin()
            } else {
                1.
            };
        let capture = self
            .capture
            .as_ref()
            .filter(|_| index == WARM || (phase == 1 && index == WARM + 1))
            .map(|dir| dir.join(format!("{}-{index}.png", PHASES[phase])));
        // A single uncached frame at each sampled scale is sufficient to
        // compare a changing terminal with the settled image.
        TRANSIENT.set(self.transient && (self.capture.is_none() || capture.is_some()));
        let scale = if capture.is_some() && phase == 1 && index == WARM + 1 {
            0.827
        } else {
            scale
        };
        let mut workspace = Workspace::new(win, scale, [0.; 2], 0.);
        workspace.navigating = phase == 1;
        let mut root = div().size_full().bg(rgb(0x202020));
        for (i, frame) in self.frames.iter().enumerate() {
            let origin = point(
                px((i % 10) as f32 * 650. * scale),
                px((i / 10) as f32 * 394. * scale),
            );
            let surface = terminal::surface_with_decorations(
                workspace,
                origin,
                0.,
                frame.clone(),
                Default::default(),
                None,
                None,
                [8., 16.],
                None,
                rgb(0x202020),
                None,
                None,
                0.,
                self.fonts.clone(),
                scale,
                false,
                Default::default(),
                Some(self.decorations.clone()),
            );
            root = root.child(
                div()
                    .absolute()
                    .left(origin.x)
                    .top(origin.y)
                    .w(px(640. * scale))
                    .h(px(384. * scale))
                    .overflow_hidden()
                    .child(surface),
            );
        }
        let samples = self.samples.clone();
        if !self.offscreen {
            win.request_animation_frame();
        }
        let root = root.child(
            canvas(
                |_, _, _| (),
                move |_, _, win, cx| {
                    if !record {
                        return;
                    }
                    #[cfg(feature = "macos-wgpu")]
                    let counts = gpui_wgpu::take_render_counts();
                    let elapsed = start.elapsed().as_secs_f64() * 1000.;
                    let mut stats = samples.borrow_mut();
                    #[cfg(feature = "macos-wgpu")]
                    for (total, count) in stats.paint_counts.iter_mut().zip(counts) {
                        *total += count;
                    }
                    stats.paint.push(elapsed);
                    stats.active +=
                        usize::from(win.is_window_active() || cx.active_window().is_some());
                    if stats.paint.len() == SAMPLES {
                        eprintln!(
                            "100 panes {} {:?} backing={}",
                            PHASES[phase],
                            win.viewport_size(),
                            win.scale_factor()
                        );
                        eprintln!(
                            "active samples={}/{} display interval={:?}",
                            stats.active,
                            SAMPLES,
                            win.refresh_interval(cx)
                        );
                        #[cfg(feature = "macos-wgpu")]
                        {
                            let [submits, writes, groups, textures] = stats.paint_counts;
                            eprintln!("paint totals: submits={submits}, writes={writes}, groups={groups}, textures={textures}");
                        }
                        let (count, pixels, total) = PATCHES.get();
                        eprintln!("strip patches={count}, updated scanlines={pixels}/{total}");
                        let (shared, skips, rows) = SHARED.get();
                        eprintln!("shared patches={shared}, full copies skipped={skips}/{shared}, scanlines not copied={rows}");
                        // Native Metal never patches a held texture; it recaptures.
                        #[cfg(not(native_metal))]
                        if phase == 2 && VERIFY.get() && HOLD.get() {
                            assert!(skips > 0, "Held ink never skipped a full copy: {skips}/{shared}");
                            assert!(skips < shared, "Held ink never fell back to a full copy: {skips}/{shared}");
                        }
                        if phase == 2 && VERIFY.get() {
                            assert!(count >= 50, "Too few patched frames: {count}");
                            eprintln!(
                                "{count} patched textures match fresh redraws pixel for pixel"
                            );
                        }
                        report("render through paint", &mut stats.paint);
                        report("frame interval", &mut stats.interval);
                        *stats = Samples::default();
                        if phase + 1 == PHASES.len() {
                            cx.quit();
                        }
                    }
                },
            )
            .absolute()
            .size_full(),
        );
        if self.offscreen {
            div()
                .size_full()
                .child(crate::gpu_canvas::GpuCanvas::new(root, Offscreen(capture)))
        } else {
            root
        }
    }
}

mod fields;

pub fn run() -> anyhow::Result<()> {
    crate::application().run(|cx| {
        if std::env::args().any(|arg| arg == "--verify-fields") {
            fields::verify(cx);
            cx.quit();
            return;
        }
        VERIFY.set(std::env::args().any(|arg| arg == "--verify-patches"));
        HOLD.set(std::env::args().any(|arg| arg == "--hold-ink"));
        assert!(!HOLD.get() || VERIFY.get(), "--hold-ink needs --verify-patches");
        let progress_panes = std::env::args()
            .find_map(|arg| arg.strip_prefix("--progress-panes=").map(str::parse::<usize>))
            .transpose().expect("invalid --progress-panes").unwrap_or(1);
        assert!((1..=100).contains(&progress_panes), "--progress-panes must be 1..=100");
        assert!(!HOLD.get() || progress_panes == 1, "--hold-ink retains one pane");
        eprintln!("progress panes={progress_panes}");
        let transient = std::env::args().any(|arg| arg == "--transient-ink");
        FULL_REDRAW.set(std::env::args().any(|arg| arg == "--full-redraw"));
        let offscreen = std::env::args().any(|arg| arg == "--offscreen");
        let mut options = WindowOptions {
            show: !offscreen,
            focus: !offscreen,
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                None,
                size(px(1200.), px(760.)),
                cx,
            ))),
            ..Default::default()
        };
        if std::env::args().any(|arg| arg == "--uncapped-background") {
            options.inactive_frame_interval = None;
        }
        let handle = cx
            .open_window(options, |_, cx| {
                cx.new(|_| Bench {
                    progress_panes,
                    offscreen,
                    transient,
                    capture: std::env::var_os("GRAFFITTY_TEST_GRID_DIR")
                        .map(Into::into)
                        .filter(|_| offscreen),
                    frames: (0..100).map(fixture).collect(),
                    fonts: Default::default(),
                    decorations: Default::default(),
                    tick: 0,
                    samples: Default::default(),
                })
            })
            .unwrap();
        if offscreen {
            eprintln!("offscreen GPU benchmark, intervals exclude display pacing");
            cx.spawn(async move |cx| {
                #[cfg(feature = "macos-wgpu")]
                let mut totals = [0u64; 4];
                loop {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(1))
                        .await;
                    if cx
                        .update_window(handle.into(), |_, win, cx| {
                            win.refresh();
                            win.draw(cx).clear(cx);
                            #[cfg(feature = "macos-wgpu")]
                            {
                                let tick = PAINT_TICK.replace(0);
                                if tick > 0 && (tick - 1) % (WARM + SAMPLES) >= WARM {
                                    let counts = gpui_wgpu::take_render_counts();
                                    for (total, count) in totals.iter_mut().zip(counts) {
                                        *total += count;
                                    }
                                    if tick % (WARM + SAMPLES) == 0 {
                                        let [submits, writes, groups, textures] = totals;
                                        eprintln!("composite totals: submits={submits}, writes={writes}, groups={groups}, textures={textures}");
                                        totals = [0; 4];
                                    }
                                }
                            }
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            })
            .detach();
        } else {
            cx.activate(true);
        }
    });
    Ok(())
}

#[cfg(test)]
mod direct_text_tests {
    use super::DirectText;

    #[test]
    fn direct_text_is_opt_in_and_rejects_unknown_modes() {
        assert_eq!(DirectText::parse(None), Ok(DirectText::Off));
        assert_eq!(DirectText::parse(Some("motion")), Ok(DirectText::Motion));
        assert_eq!(DirectText::parse(Some("static")), Ok(DirectText::Static));
        for bad in ["", "1", "on", "Motion"] {
            assert!(DirectText::parse(Some(bad)).is_err(), "{bad:?}");
        }
        for mode in [DirectText::Motion, DirectText::Static] {
            assert_eq!(DirectText::parse(Some(mode.as_str())), Ok(mode));
        }
        // "off" is reported in results but is not an accepted value: unset is off.
        assert!(DirectText::parse(Some(DirectText::Off.as_str())).is_err());
    }

    #[test]
    fn direct_paints_count_motion_separately_and_reset() {
        let _ = super::take_direct_paints();
        super::note_direct_paint(true);
        super::note_direct_paint(false);
        assert_eq!(super::take_direct_paints(), (2, 1));
        assert_eq!(super::take_direct_paints(), (0, 0));
    }
}
