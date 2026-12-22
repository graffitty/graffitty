use super::{CAPTURES, Offscreen, PAINT_END, PATCHES, SAMPLES, STAGES, report};

mod dock_drag_toggle;
mod dock_hit;
mod dock_slide_hit;
mod dock_toggle;
mod fit_hitch;
mod fly_away;
mod interrupt_drag;
mod graph_dock_toggle;
mod graph_pulse;
mod graph_tab_push;
mod pane_zoom;
mod scripted_capture;
mod workspace_repeat;
#[cfg(all(feature = "world-preview", wgpu_renderer))]
mod world_flight;
pub(crate) use fly_away::run_fly_away_order;
use gpui::*;
use std::time::Instant;

#[cfg(feature = "macos-wgpu")]
thread_local! {
    pub(super) static PAINT_COUNTS: std::cell::Cell<[u64; 4]> = const { std::cell::Cell::new([0; 4]) };
}

#[cfg(feature = "macos-wgpu")]
fn render_counts([submits, writes, bind_groups, textures]: [u64; 4]) -> serde_json::Value {
    serde_json::json!({
        "submits": submits, "buffer_writes": writes,
        "bind_groups": bind_groups, "textures": textures,
    })
}

#[cfg(feature = "macos-wgpu")]
thread_local! {
    pub(super) static PAINT_PASSES: std::cell::Cell<[u64; 5]> = const { std::cell::Cell::new([0; 5]) };
}

#[cfg(feature = "macos-wgpu")]
thread_local! {
    pub(super) static PAINT_PROFILE: std::cell::Cell<[[u64; gpui_wgpu::PROFILE_LEN]; 2]> =
        const { std::cell::Cell::new([[0; gpui_wgpu::PROFILE_LEN]; 2]) };
}

/// Flat `off_*` / `on_*` keys, so results.json takes a median per entry.
#[cfg(feature = "macos-wgpu")]
fn profile_counts([off, on]: [[u64; gpui_wgpu::PROFILE_LEN]; 2]) -> serde_json::Value {
    let entries = |prefix: &'static str, bank: [u64; gpui_wgpu::PROFILE_LEN]| {
        gpui_wgpu::PROFILE_NAMES.iter().zip(bank).map(move |(name, n)| (format!("{prefix}_{name}"), serde_json::Value::from(n)))
    };
    serde_json::Value::Object(entries("off", off).chain(entries("on", on)).collect())
}

#[cfg(feature = "macos-wgpu")]
fn pass_counts([passes, linear_passes, linear_runs, group_ns, skipped]: [u64; 5]) -> serde_json::Value {
    serde_json::json!({
        "passes": passes, "linear_passes": linear_passes, "linear_runs": linear_runs,
        "skipped": skipped, "group_us": group_ns as f64 / 1000.,
    })
}

fn thread_cpu_ms() -> f64 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: ts is writable for the duration of the system call.
    let result = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) };
    assert_eq!(result, 0, "thread CPU clock unavailable");
    ts.tv_sec as f64 * 1000. + ts.tv_nsec as f64 / 1_000_000.
}

/// Exercise the real desktop against the benchmark's private owner without a
/// display link. Includes layout, panel effects, terminal layers and submission.
#[derive(Default)]
pub(crate) struct WorkspaceTrial {
    snapshot_source: bool,
    capture: Option<std::path::PathBuf>,
}
impl Global for WorkspaceTrial {}

impl WorkspaceTrial {
    pub(crate) fn wrap(&mut self, root: AnyElement) -> AnyElement {
        if std::mem::take(&mut self.snapshot_source) { return root; }
        crate::gpu_canvas::GpuCanvas::new(root, Offscreen(self.capture.take())).into_any_element()
    }
}

/// The memory every benchmark pane shows (8M).
const PINNED_MEMORY: f64 = 8. * 1048576.;

/// The reading every benchmark pane shows. Live samples race the server's
/// 1 s sampler: a capture could show "—" before the first sample, or a value
/// that changed between trials.
fn pinned_sample() -> crate::resources::Snapshot {
    serde_json::from_value(serde_json::json!({
        "status": "running", "cpu_valid": true, "cpu_percent": 0.0,
        "memory_current": PINNED_MEMORY,
    }))
    .expect("a pinned resource sample")
}

fn is_pinned(sample: &crate::resources::Snapshot) -> bool {
    sample.status() == "running"
        && sample.sample.cpu_valid
        && sample.sample.cpu_percent == Some(0.)
        && sample.sample.memory_current == Some(PINNED_MEMORY)
}

/// Give every pane `pinned_sample`. Returns whether anything changed.
fn pin_resources(ui: &mut crate::Desktop) -> bool {
    let pinned = ui.resource_samples.len() == ui.subscribed.len()
        && ui
            .subscribed
            .iter()
            .all(|id| ui.resource_samples.get(&id.0).is_some_and(is_pinned));
    if !pinned {
        ui.resource_samples = ui
            .subscribed
            .iter()
            .map(|id| (id.0, pinned_sample()))
            .collect();
    }
    !pinned
}

pub(crate) fn run_workspace(handle: WindowHandle<crate::Desktop>, cx: &mut App) {
    // Developer capture: a validated script typed into the private owner's focused pane, one PNG per frame.
    if std::env::var_os(scripted_capture::ENV).is_some() {
        return scripted_capture::run_scripted_capture(handle, cx);
    }
    // tests/gpui/workspace_repeat_probe.py: stale user paths while session switches are pending.
    if std::env::var_os(workspace_repeat::ENV).is_some() {
        return workspace_repeat::run_workspace_repeat(handle, cx);
    }
    // tests/gpui/zoom_focus_order.py: the typing pane zoom's focus glow order.
    if std::env::var_os("GRAFFITTY_TEST_PANE_ZOOM").is_some() {
        return pane_zoom::run_pane_zoom_order(handle, cx);
    }
    // tests/gpui/dock_toggle_probe.py: Cmd+B frames in Main View and zoomed out.
    if std::env::var_os("GRAFFITTY_TEST_DOCK_TOGGLE").is_some() {
        return dock_toggle::run_dock_toggle(handle, cx);
    }
    // tests/gpui/fit_hitch_probe.py (opt-in): Fit to Main View with late frames, with and without Cmd+B.
    if std::env::var_os("GRAFFITTY_TEST_FIT_HITCH").is_some() {
        return fit_hitch::run_fit_hitch(handle, cx);
    }
    // tests/gpui/dock_hit_probe.py: a pane header pressed right after Cmd+B, before its frame draws.
    if std::env::var_os("GRAFFITTY_TEST_DOCK_HIT").is_some() {
        return dock_hit::run_dock_hit(handle, cx);
    }
    // tests/gpui/dock_slide_hit_probe.py: a pane title pressed while Main View slides with the docks.
    if std::env::var_os("GRAFFITTY_TEST_DOCK_SLIDE_HIT").is_some() {
        return dock_slide_hit::run_dock_slide_hit(handle, cx);
    }
    // tests/gpui/dock_drag_toggle_probe.py: Cmd+B while a pane title is held or dragged in Main View.
    if std::env::var_os("GRAFFITTY_TEST_DOCK_DRAG_TOGGLE").is_some() {
        return dock_drag_toggle::run_dock_drag_toggle(handle, cx);
    }
    // tests/gpui/graph_dock_toggle_bench.py (opt-in): Cmd+B cost and rebuilds over a large graph.
    if std::env::var_os("GRAFFITTY_TEST_GRAPH_DOCK_TOGGLE").is_some() {
        return graph_dock_toggle::run_graph_dock_toggle(handle, cx);
    }
    // tests/gpui/world_flight_probe.py: a session flight over a travelling 3D world camera.
    if std::env::var_os("GRAFFITTY_TEST_WORLD_FLIGHT").is_some() {
        #[cfg(all(feature = "world-preview", wgpu_renderer))]
        return world_flight::run_world_flight(handle, cx);
        #[cfg(not(all(feature = "world-preview", wgpu_renderer)))]
        panic!("GRAFFITTY_TEST_WORLD_FLIGHT needs the world-preview feature on wgpu");
    }
    // Opt-in on the graph_tab_push_bench.py workspace: one synthetic pulse captured at fixed ages.
    if std::env::var_os(graph_pulse::ENV).is_some() {
        return graph_pulse::run_graph_pulse(handle, cx);
    }
    // tests/gpui/graph_tab_push_bench.py: large-graph tab Push/Pull stutter benchmark.
    if std::env::var_os("GRAFFITTY_TEST_GRAPH_TAB_PUSH").is_some() {
        return graph_tab_push::run_graph_tab_push(handle, cx);
    }
    let dir = std::path::PathBuf::from(
        std::env::var_os("GRAFFITTY_TEST_GRID_DIR").expect("grid evidence directory"),
    );
    let count: usize = std::env::var("GRAFFITTY_TEST_PANES")
        .unwrap()
        .parse()
        .unwrap();
    cx.spawn(async move |cx| {
        let started = Instant::now();
        let mut samples = Vec::new();
        let mut tick = 0;
        let mut trace = vec![];
        loop {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(8))
                .await;
            let ready = handle
                .update(cx, |ui, win, cx| {
                    if ui.subscribed.len() != count
                        || !ui.subscribed.iter().all(|id| ui.frames.contains_key(&id.0))
                    {
                        assert!(
                            started.elapsed().as_secs() < 60,
                            "received {} frames, subscribed to {} panes, expected {count}",
                            ui.frames.len(),
                            ui.subscribed.len()
                        );
                        return false;
                    }
                    // Runs right before this tick's draw, with no await between,
                    // so a live resource event can never reach a captured frame.
                    if pin_resources(ui) {
                        cx.notify();
                    }
                    let Some(tab) = ui.tab.and_then(|id| ui.state.tabs.get(&id)) else {
                        return false;
                    };
                    let area = tab.area;
                    let scale = ui.sheet_projection(win, area).0;
                    let center = point(
                        win.viewport_size().width / 2.,
                        win.viewport_size().height / 2.,
                    );
                    let fit = if count == 16 {
                        0.38
                    } else {
                        1.8 / (count as f32).sqrt().ceil()
                    };
                    let target = if tick < 20 {
                        fit
                    } else {
                        fit * (0.9 + 0.1 * ((tick - 20) as f32 * 0.15).cos())
                    };
                    if (target - scale).abs() > 0.00001 {
                        ui.zoom_workspace(target / scale, center, win, cx);
                    }
                    if tick == 0 {
                        eprintln!(
                            "first complete workspace after {:.1}ms",
                            started.elapsed().as_secs_f64() * 1000.
                        );
                    }
                    if tick == 18 || tick == 50 {
                        let (scale, ox, oy) = ui.sheet_projection(win, area);
                        let rects = ui
                            .pane_rects
                            .values()
                            .map(|r| {
                                [
                                    ox + (r[0] - area[0]) * scale,
                                    ui.tab_bar_height() + oy + (r[1] - area[1]) * scale,
                                    r[2] * scale,
                                    r[3] * scale,
                                ]
                                .map(|p| p * win.scale_factor())
                            })
                            .collect::<Vec<_>>();
                        std::fs::write(
                            dir.join(format!("workspace-{tick}.json")),
                            serde_json::to_vec(&rects).unwrap(),
                        )
                        .unwrap();
                        eprintln!(
                            "workspace panes={count} tick={tick} scale={scale} size={:?}",
                            win.viewport_size()
                        );
                        cx.global_mut::<WorkspaceTrial>().capture =
                            Some(dir.join(format!("workspace-{tick}.png")));
                    }
                    true
                })
                .unwrap();
            STAGES.with_borrow_mut(Vec::clear);
            PAINT_END.set(None);
            CAPTURES.set(0);
            PATCHES.set((0, 0, 0));
            #[cfg(feature = "macos-wgpu")]
            gpui_wgpu::take_render_counts();
            #[cfg(feature = "macos-wgpu")]
            gpui_wgpu::take_pass_counts();
            #[cfg(feature = "macos-wgpu")]
            gpui_wgpu::take_profile();
            let cpu_start = thread_cpu_ms();
            let start = Instant::now();
            cx.update_window(handle.into(), |_, win, cx| {
                win.refresh();
                win.draw(cx).clear(cx);
            })
            .unwrap();
            if !ready {
                continue;
            }
            if tick >= 20 && tick != 50 {
                let draw = start.elapsed().as_secs_f64() * 1000.;
                let cpu = thread_cpu_ms() - cpu_start;
                let paint = PAINT_END
                    .get()
                    .expect("workspace was not painted")
                    .duration_since(start)
                    .as_secs_f64()
                    * 1000.;
                let times = STAGES.with_borrow(|stages| {
                    stages
                        .iter()
                        .map(|(name, at)| (*name, at.duration_since(start).as_secs_f64() * 1000.))
                        .collect::<std::collections::BTreeMap<_, _>>()
                });
                samples.push(draw);
                let sample = serde_json::json!({
                    "tick": tick, "draw_ms": draw, "cpu_ms": cpu, "paint_ms": paint,
                    "submit_ms": draw - paint, "ink_captures": CAPTURES.get(),
                    "ink_patches": PATCHES.get().0, "stages": times,
                });
                #[cfg(feature = "macos-wgpu")]
                let sample = {
                    let mut sample = sample;
                    sample["wgpu_paint"] = render_counts(PAINT_COUNTS.get());
                    sample["wgpu_passes_paint"] = pass_counts(PAINT_PASSES.get());
                    sample["wgpu_passes_submit"] = pass_counts(gpui_wgpu::take_pass_counts());
                    sample["wgpu_submit"] = render_counts(gpui_wgpu::take_render_counts());
                    sample["wgpu_profile_paint"] = profile_counts(PAINT_PROFILE.get());
                    sample["wgpu_profile_submit"] = profile_counts(gpui_wgpu::take_profile());
                    sample
                };
                trace.push(sample);
            }
            tick += 1;
            if samples.len() == SAMPLES {
                std::fs::write(
                    dir.join("frames.json"),
                    serde_json::to_vec_pretty(&trace).unwrap(),
                )
                .unwrap();
                report("workspace draw and submit", &mut samples);
                cx.update(|cx| cx.quit());
                break;
            }
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::{PINNED_MEMORY, is_pinned, pinned_sample};

    #[test]
    fn pinned_sample_reads_running_zero_cpu_and_fixed_memory() {
        let sample = pinned_sample();
        assert!(is_pinned(&sample));
        assert_eq!(sample.sample.memory_current, Some(PINNED_MEMORY));
    }
}
