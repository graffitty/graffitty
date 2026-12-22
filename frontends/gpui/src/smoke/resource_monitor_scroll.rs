//! Verify horizontal scrolling in Resource Monitor when docked in a narrow left
//! sidebar across trackpad pan, horizontal tilt wheel, and Shift+vertical wheel
//! (`resource_monitor_scroll_replay.gd`).
use super::*;
use graffitty_client_config::mods::Side;

#[derive(Default)]
pub(super) struct Trial {
    pub phase: usize,
    started: Option<Instant>,
    before_x: f32,
}

impl Trial {
    pub(super) fn step(
        &mut self,
        ui: &mut Desktop,
        win: &mut Window,
        cx: &mut Context<Desktop>,
    ) -> Result<bool> {
        anyhow::ensure!(
            self.started.get_or_insert_with(Instant::now).elapsed() < Duration::from_secs(20),
            "Resource Monitor horizontal scroll replay stalled at phase {}",
            self.phase
        );
        win.defer(cx, |w, c| {
            w.refresh();
            w.draw(c).clear(c);
        });
        let w = f32::from(win.viewport_size().width);
        let h = f32::from(win.viewport_size().height);
        let edges = ui.docks.insets(w, h - ui.tab_bar_height());
        match self.phase {
            0 if !ui.frames.is_empty() && ui.workspace_topology_ready => {
                let spec = ui.settings.mods.entry("resource-monitor".into()).or_default();
                spec.place = Some(Side::Left);
                spec.open = Some(true);
                spec.size = Some(300.);
                ui.docks = dock::DockLayout::new(&ui.settings, ui.touch.enabled);
                cx.notify();
                self.phase = 1;
            }
            1 => {
                if edges[0] < 200. && ui.docks.slide.is_none() {
                    ui.fold_sidebar(0, win, cx);
                    return Ok(false);
                }
                if edges[0] < 200. || ui.docks.slide.is_some() || ui.resource_samples.is_empty() {
                    return Ok(false);
                }
                let panels = ui.mod_panels.borrow();
                let (Some(columns), Some(col_cpu), Some(rows)) = (
                    panels.hit_rect(mod_panel::RESOURCE_MONITOR, "columns"),
                    panels.hit_rect(mod_panel::RESOURCE_MONITOR, "col-cpu"),
                    panels.hit_rect(mod_panel::RESOURCE_MONITOR, "rows"),
                ) else {
                    return Ok(false);
                };
                anyhow::ensure!(
                    f32::from(columns.size.width) > 0. && f32::from(columns.size.height) > 0.,
                    "Resource Monitor columns hit area missing"
                );
                let clipped_session = panels
                    .hit_rect(mod_panel::RESOURCE_MONITOR, "col-session")
                    .is_none_or(|r| f32::from(r.size.width) < 1.0);
                anyhow::ensure!(
                    clipped_session,
                    "Expected col-session to be clipped outside the narrow left sidebar"
                );
                self.before_x = f32::from(col_cpu.origin.x);
                let row_pt = point(rows.center().x, rows.top() + px(16.).min(rows.size.height * 0.5));
                drop(panels);
                // Sideways phased trackpad swipe over rows scrolls columns right (col-cpu.x decreases).
                win.defer(cx, move |w, c| {
                    for (phase, dx, dy) in [
                        (TouchPhase::Started, -24., -2.),
                        (TouchPhase::Moved, -72., -4.),
                        (TouchPhase::Ended, 0., 0.),
                    ] {
                        w.dispatch_event(
                            PlatformInput::Scroll(ScrollEvent {
                                position: row_pt,
                                delta: ScrollDelta::Pixels(point(px(dx), px(dy))),
                                touch_phase: phase,
                                ..Default::default()
                            }),
                            c,
                        );
                    }
                    w.refresh();
                    w.draw(c).clear(c);
                });
                self.phase = 2;
            }
            2 => {
                let panels = ui.mod_panels.borrow();
                let Some(col_cpu) = panels.hit_rect(mod_panel::RESOURCE_MONITOR, "col-cpu") else {
                    return Ok(false);
                };
                let Some(rows) = panels.hit_rect(mod_panel::RESOURCE_MONITOR, "rows") else {
                    return Ok(false);
                };
                let after = f32::from(col_cpu.origin.x);
                anyhow::ensure!(
                    after < self.before_x,
                    "Sideways trackpad swipe over rows did not scroll columns: {} -> {after}",
                    self.before_x
                );
                self.before_x = after;
                let row_pt = point(rows.center().x, rows.top() + px(16.).min(rows.size.height * 0.5));
                drop(panels);
                // Tilted horizontal wheel over rows scrolls columns further right.
                win.defer(cx, move |w, c| {
                    w.dispatch_event(
                        PlatformInput::Scroll(ScrollEvent {
                            position: row_pt,
                            delta: ScrollDelta::Lines(point(-3., 0.)),
                            touch_phase: TouchPhase::Unphased,
                            ..Default::default()
                        }),
                        c,
                    );
                    w.refresh();
                    w.draw(c).clear(c);
                });
                self.phase = 3;
            }
            3 => {
                let panels = ui.mod_panels.borrow();
                let Some(col_cpu) = panels.hit_rect(mod_panel::RESOURCE_MONITOR, "col-cpu") else {
                    return Ok(false);
                };
                let Some(header) = panels.hit_center(mod_panel::RESOURCE_MONITOR, "header") else {
                    return Ok(false);
                };
                let after = f32::from(col_cpu.origin.x);
                anyhow::ensure!(
                    after < self.before_x,
                    "Tilted horizontal wheel over rows did not scroll columns further: {} -> {after}",
                    self.before_x
                );
                self.before_x = after;
                drop(panels);
                // Shift + vertical wheel up over header scrolls columns back left.
                win.defer(cx, move |w, c| {
                    w.dispatch_event(
                        PlatformInput::Scroll(ScrollEvent {
                            position: header,
                            delta: ScrollDelta::Lines(point(0., 3.)),
                            modifiers: Modifiers { shift: true, ..Default::default() },
                            touch_phase: TouchPhase::Unphased,
                            ..Default::default()
                        }),
                        c,
                    );
                    w.refresh();
                    w.draw(c).clear(c);
                });
                self.phase = 4;
            }
            4 => {
                let panels = ui.mod_panels.borrow();
                let Some(col_cpu) = panels.hit_rect(mod_panel::RESOURCE_MONITOR, "col-cpu") else {
                    return Ok(false);
                };
                let after = f32::from(col_cpu.origin.x);
                anyhow::ensure!(
                    after > self.before_x,
                    "Shift+wheel up over header did not scroll columns back: {} -> {after}",
                    self.before_x
                );
                return Ok(true);
            }
            _ => {}
        }
        Ok(false)
    }
}
