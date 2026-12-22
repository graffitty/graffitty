//! Verify new floating and stashed panes push right around their fixed source
//! without vertical drift and settle without overlapping (`new_terminal_physics_smoke.gd`).
use super::*;
use graffitty_workspace_core::tiling::Rect;

#[derive(Default)]
pub(super) struct Trial {
    pub phase: usize,
    started: Option<Instant>,
    timer: Option<Instant>,
    original: String,
    added: String,
    before: Rect,
    start: Rect,
}

fn overlaps(a: Rect, b: Rect) -> bool {
    a[0] < b[0] + b[2] && a[0] + a[2] > b[0] && a[1] < b[1] + b[3] && a[1] + a[3] > b[1]
}

fn approx_rect(a: Rect, b: Rect) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() < 0.5)
}

impl Trial {
    pub(super) fn step(
        &mut self,
        ui: &mut Desktop,
        win: &mut Window,
        cx: &mut Context<Desktop>,
    ) -> Result<bool> {
        anyhow::ensure!(
            self.started.get_or_insert_with(Instant::now).elapsed() < Duration::from_secs(30),
            "New pane physics replay stalled at phase {}",
            self.phase
        );
        let Some(tab) = ui.tab else { return Ok(false) };
        let Some(area) = ui.tab_area(tab) else { return Ok(false) };
        win.defer(cx, |w, c| {
            w.refresh();
            w.draw(c).clear(c);
        });
        match self.phase {
            0 if ui.workspace_topology_ready
                && !ui.frames.is_empty()
                && !ui.workspace_edit_pending()
                && ui.pane.is_some() =>
            {
                let original = pane_id::address(ui.pane.unwrap());
                let before = [area[0] + 100., area[1] + 100., 360., 240.];
                let mut layout = ui.state.layout.tabs[&tab].clone();
                layout.enabled = false;
                layout.physics = true;
                layout.expanded = None;
                layout.window_mut(&original)
                    .ok_or_else(|| anyhow::anyhow!("Missing source pane {original}"))?
                    .rect = before;
                self.original = original;
                self.before = before;
                ui.request(json!({
                    "type": "workspace_edit",
                    "expected_revision": ui.state.revision,
                    "edit": { "op": "tab", "tab": tab, "layout": layout, "settings": null }
                }))?;
                self.phase = 1;
            }
            1 if !ui.workspace_edit_pending()
                && !ui.state.layout.tabs[&tab].enabled
                && ui.state.layout.tabs[&tab].physics
                && ui.pane_rects.get(&self.original).is_some_and(|&r| approx_rect(r, self.before)) =>
            {
                ui.perform(Action::Overview, cx)?;
                self.phase = 2;
            }
            2 if ui.fit_motion.is_none() && !ui.fit_requested && ui.glide.is_none() => {
                anyhow::ensure!(ui.overview_shown(), "Expected Overview before adding a floating pane");
                ui.perform(Action::NewPaneRight, cx)?;
                self.phase = 3;
            }
            3 if ui.state.layout.tabs[&tab].windows.len() == 2
                && !ui.workspace_edit_pending()
                && ui.pane.is_some() =>
            {
                let added = pane_id::address(ui.pane.unwrap());
                if added == self.original {
                    return Ok(false);
                }
                let Some(&start) = ui.pane_rects.get(&added) else { return Ok(false) };
                let expected_start_x = self.before[0] + (self.before[2] - 40.).max(40.);
                anyhow::ensure!(
                    start[0] >= expected_start_x - 0.5 && overlaps(start, self.before),
                    "New floating pane did not start overlapping source on its right: start={start:?} before={:?}",
                    self.before
                );
                self.added = added;
                self.start = start;
                self.timer = Some(Instant::now());
                self.phase = 4;
            }
            4 if self.timer.unwrap().elapsed() >= Duration::from_millis(800) => {
                anyhow::ensure!(ui.overview_shown(), "Adding a floating pane exited Overview");
                let orig = ui.pane_rects[&self.original];
                let cur = ui.pane_rects[&self.added];
                anyhow::ensure!(approx_rect(orig, self.before), "Original floating pane moved: {orig:?} vs {:?}", self.before);
                anyhow::ensure!(cur[0] > self.start[0], "New floating pane was not pushed right: {cur:?} vs {:?}", self.start);
                anyhow::ensure!((cur[1] - self.start[1]).abs() < 1.0, "Contact pushed floating pane vertically: {cur:?} vs {:?}", self.start);
                self.phase = 5;
            }
            5 if self.timer.unwrap().elapsed() >= Duration::from_millis(3000) => {
                let orig = ui.pane_rects[&self.original];
                let cur = ui.pane_rects[&self.added];
                anyhow::ensure!(approx_rect(orig, self.before), "Original floating pane drifted after settle: {orig:?}");
                anyhow::ensure!(!overlaps(cur, self.before), "New floating pane still overlaps original: {cur:?} vs {:?}", self.before);
                anyhow::ensure!((cur[1] - self.start[1]).abs() < 1.0, "Settled floating pane drifted vertically: {cur:?}");

                // Switch to a tiled tab with the original pane stashed right of Main View.
                let stashed_before = [area[0] + area[2] + 100., self.before[1], 360., 240.];
                let mut layout = ui.state.layout.tabs[&tab].clone();
                layout.enabled = true;
                layout.physics = true;
                layout.expanded = None;
                for window in &mut layout.windows {
                    window.shown = true;
                    window.graph_floating = false;
                    if window.key == self.original {
                        window.stashed = true;
                        window.rect = stashed_before;
                    } else {
                        window.stashed = false;
                    }
                }
                layout.focused = self.original.clone();
                layout.tiles = layout.normalized_tiles();
                self.before = stashed_before;
                ui.request(json!({
                    "type": "workspace_edit",
                    "expected_revision": ui.state.revision,
                    "edit": { "op": "tab", "tab": tab, "layout": layout, "settings": null }
                }))?;
                self.phase = 6;
            }
            6 if !ui.workspace_edit_pending()
                && ui.state.layout.tabs[&tab].enabled
                && ui.state.layout.tabs[&tab].window(&self.original).is_some_and(|w| w.stashed)
                && ui.pane_rects.get(&self.original).is_some_and(|&r| approx_rect(r, self.before)) =>
            {
                if ui.pane.map(pane_id::address).as_deref() != Some(self.original.as_str()) {
                    if let Some(id) = pane_id::parse(&self.original) {
                        ui.click_pane(id, cx);
                    }
                    return Ok(false);
                }
                ui.perform(Action::NewPaneRight, cx)?;
                self.phase = 7;
            }
            7 if ui.state.layout.tabs[&tab].windows.len() == 3
                && !ui.workspace_edit_pending()
                && ui.pane.is_some() =>
            {
                let added = pane_id::address(ui.pane.unwrap());
                if added == self.original || added == self.added {
                    return Ok(false);
                }
                let Some(&start) = ui.pane_rects.get(&added) else { return Ok(false) };
                anyhow::ensure!(
                    ui.state.layout.tabs[&tab].window(&added).is_some_and(|w| w.stashed),
                    "New neighbor of stashed source must also be stashed"
                );
                let expected_start_x = self.before[0] + (self.before[2] - 40.).max(40.);
                anyhow::ensure!(
                    start[0] >= expected_start_x - 0.5 && overlaps(start, self.before),
                    "New stashed pane did not start overlapping source on its right: start={start:?} before={:?}",
                    self.before
                );
                self.added = added;
                self.start = start;
                self.timer = Some(Instant::now());
                self.phase = 8;
            }
            8 if self.timer.unwrap().elapsed() >= Duration::from_millis(800) => {
                let orig = ui.pane_rects[&self.original];
                let cur = ui.pane_rects[&self.added];
                anyhow::ensure!(approx_rect(orig, self.before), "Stashed source pane moved: {orig:?} vs {:?}", self.before);
                anyhow::ensure!(cur[0] > self.start[0], "New stashed pane did not push right: {cur:?} vs {:?}", self.start);
                anyhow::ensure!(!overlaps(cur, self.before), "New stashed pane still overlaps source: {cur:?} vs {:?}", self.before);
                anyhow::ensure!((cur[1] - self.start[1]).abs() < 1.0, "Stashed contact drifted vertically: {cur:?} vs {:?}", self.start);
                return Ok(true);
            }
            _ => {}
        }
        Ok(false)
    }
}
