//! Typing pane zoom order trial: the focused pane's blue selection glow stays
//! above the neighbouring terminal that the enlarged pane overlaps.
//!
//! Hidden window, no display link: each frame is drawn on demand and read
//! back offscreen (`Offscreen`). `tests/gpui/zoom_focus_order.py` lays out two
//! panes with a gap narrower than the zoom's growth, then checks
//! `settled.png`, `zoomed.png` and `pane-zoom.json`.
use super::{WorkspaceTrial, pin_resources};
use graffitty_protocol::pane_id;
use gpui::*;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Frames after zooming the camera out, so Main View's indicators fade in.
const SETTLE_FRAMES: u32 = 60;
/// Frames of held typing. The zoom rises over 0.8 s; this is about 2 s.
const ZOOM_FRAMES: u32 = 120;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Stage {
    Wait,
    /// Focus the left pane, camera zoomed out: the glow sits in the gap.
    Settle(u32),
    /// Keep typing into the left pane until its zoom has landed.
    Zoom(u32),
    Done,
}

fn ready(ui: &crate::Desktop) -> bool {
    ui.subscribed.len() == 2
        && ui.subscribed.iter().all(|id| {
            ui.frames.contains_key(&id.0) && ui.pane_rects.contains_key(&pane_id::address(id.0))
        })
}

/// Left and right pane IDs by their sheet position.
fn panes(ui: &crate::Desktop) -> [u64; 2] {
    let mut ids: Vec<u64> = ui.subscribed.iter().map(|id| id.0).collect();
    ids.sort_by(|a, b| {
        ui.pane_rects[&pane_id::address(*a)][0].total_cmp(&ui.pane_rects[&pane_id::address(*b)][0])
    });
    [ids[0], ids[1]]
}

/// Where `id` is drawn this frame, in device pixels, with its magnification.
fn drawn(ui: &crate::Desktop, win: &Window, id: u64, area: [f32; 4]) -> Value {
    let key = pane_id::address(id);
    let rect = ui.pane_rects[&key];
    let ([x, y, w, h], magnification) = ui.displayed_pose(&key, rect, area);
    let (scale, ox, oy) = ui.sheet_projection(win, area);
    let device = win.scale_factor();
    let rect = [ox + (x - area[0]) * scale, ui.tab_bar_height() + oy + (y - area[1]) * scale, w * scale, h * scale]
        .map(|p| p * device);
    json!({
        "id": id, "rect": rect, "magnification": magnification,
        // framing::paint_selection_glow: GLOW_WIDTH sheet points at the pane's zoom.
        "glow_px": graffitty_scene_core::workspace_outline::GLOW_WIDTH * scale * magnification * device,
    })
}

fn snapshot(ui: &crate::Desktop, win: &Window, [left, right]: [u64; 2], area: [f32; 4]) -> Value {
    json!({
        "left": drawn(ui, win, left, area),
        "right": drawn(ui, win, right, area),
        "focused": ui.pane,
        "indicators": ui.painted_indicators,
        "raised": ui.typing_pane.raised(),
        "zoom_weight": ui.typing_pane.depth(),
    })
}

pub(crate) fn run_pane_zoom_order(handle: WindowHandle<crate::Desktop>, cx: &mut App) {
    let dir = PathBuf::from(std::env::var_os("GRAFFITTY_TEST_GRID_DIR").expect("evidence directory"));
    cx.spawn(async move |cx| {
        let started = Instant::now();
        let mut stage = Stage::Wait;
        let mut record = serde_json::Map::new();
        loop {
            cx.background_executor().timer(Duration::from_millis(16)).await;
            assert!(started.elapsed().as_secs() < 60, "pane zoom trial stalled at {stage:?}");
            let current = stage;
            stage = handle
                .update(cx, |ui, win, cx| {
                    if ready(ui) && pin_resources(ui) {
                        cx.notify();
                    }
                    let Some(area) = ui.tab.and_then(|id| ui.state.tabs.get(&id)).map(|tab| tab.area) else {
                        return current;
                    };
                    if !ready(ui) {
                        return current;
                    }
                    let ids = panes(ui);
                    // The server's focus could move; the trial types into the left pane.
                    ui.pane = Some(ids[0]);
                    let mut capture = |name: &str, ui: &crate::Desktop, win: &Window, cx: &mut Context<crate::Desktop>| {
                        record.insert(name.to_owned(), snapshot(ui, win, ids, area));
                        cx.global_mut::<WorkspaceTrial>().capture = Some(dir.join(format!("{name}.png")));
                    };
                    match current {
                        Stage::Wait => {
                            // Main View's indicators only show away from Main View.
                            let size = win.viewport_size();
                            ui.zoom_workspace(0.75, point(size.width / 2., size.height / 2.), win, cx);
                            Stage::Settle(0)
                        }
                        Stage::Settle(n) if n < SETTLE_FRAMES => Stage::Settle(n + 1),
                        Stage::Settle(_) => {
                            capture("settled", ui, win, cx);
                            Stage::Zoom(0)
                        }
                        Stage::Zoom(n) => {
                            // What a typed key does when `pane_zoom` is allowed.
                            ui.typing_pane.pulse(ui.tab, ids[0], &ui.settings.settings);
                            if n < ZOOM_FRAMES {
                                Stage::Zoom(n + 1)
                            } else {
                                capture("zoomed", ui, win, cx);
                                Stage::Done
                            }
                        }
                        Stage::Done => Stage::Done,
                    }
                })
                .unwrap();
            if std::mem::discriminant(&current) != std::mem::discriminant(&stage) {
                eprintln!("pane zoom {stage:?}");
            }
            cx.update_window(handle.into(), |_, win, cx| {
                win.refresh();
                win.draw(cx).clear(cx);
            })
            .unwrap();
            if stage == Stage::Done {
                let renderer = if cfg!(feature = "macos-wgpu") { "wgpu" } else { "metal" };
                record.insert("renderer".into(), renderer.into());
                std::fs::write(dir.join("pane-zoom.json"), serde_json::to_vec_pretty(&record).unwrap()).unwrap();
                cx.update(|cx| cx.quit());
                break;
            }
        }
    })
    .detach();
}
