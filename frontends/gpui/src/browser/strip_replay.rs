use super::*;
use gpui::{TouchEvent, TouchPhase};
use std::time::{Duration, Instant};

pub(super) struct Target {
    pub owner: gpui::EntityId,
    pub pane: u64,
    pub page: u64,
    pub bounds: std::cell::Cell<Option<Bounds<Pixels>>>,
}
impl gpui::Global for Target {}

#[derive(Default, Debug)]
pub(crate) struct Trial {
    requested: usize,
    selecting: bool,
    closing: Option<u64>,
    drag: Option<(Instant, f32, Point<Pixels>, Point<Pixels>)>,
    moved: bool,
    expected: Vec<u64>,
    released: bool,
    cancel: bool,
    checking_order: bool,
}

impl Trial {
    pub(crate) fn step(
        &mut self,
        ui: &mut Desktop,
        win: &mut Window,
        cx: &mut Context<Desktop>,
    ) -> Result<bool> {
        if !ui.workspace_topology_ready {
            return Ok(false);
        }
        anyhow::ensure!(
            ui.touch.enabled,
            "Run the browser strip replay with --touch-controls"
        );
        if self.requested == 0 && !ui.frames.is_empty() {
            ui.perform(graffitty_client_config::bindings::Action::NewChromium, cx)?;
            self.requested = 1;
            return Ok(false);
        }
        let Some(id) = ui.browsers.keys().next().copied() else {
            return Ok(false);
        };
        let order = live_page_ids(&ui.pane_meta(id)["state"]);
        let now = Instant::now();
        let (drawn, width, limit) = browser_tabs::with_strip(ui.strip_owner, id, |strip| {
            (
                strip.drawn_order_matches(&order) && !strip.active(now),
                strip.tab_width,
                strip.closing_available(),
            )
        });
        let Some(closing) = self.closing else {
            if order.len() < self.requested || !drawn || width <= 0. {
                return Ok(false);
            }
            // At maximum width the surviving pages cannot widen, so closing
            // mode would have nothing to hold.
            if order.len() < 3 || width >= 240. {
                ui.browser_command(id, "tab-new", json!({}), cx)?;
                self.requested += 1;
                return Ok(false);
            }
            // Touch mounts × only on the selected page.
            if ui.pane_meta(id)["state"]["tabs"][0]["selected"] != true {
                if !self.selecting {
                    ui.browser_command(id, "tab-select", json!({"chromium_id":order[0]}), cx)?;
                    self.selecting = true;
                }
                return Ok(false);
            }
            if ui.pane == Some(id) && smoke::click_first_browser_close(ui, win, cx)? {
                self.closing = Some(order[0]);
            }
            return Ok(false);
        };
        if order.contains(&closing) || (!drawn && self.drag.is_none()) {
            return Ok(false);
        }
        anyhow::ensure!(
            order.len() + 1 == self.requested,
            "Unexpected page count after close"
        );
        let touch = |finger, phase, position, cx: &mut Context<Desktop>| {
            win.defer(cx, move |win, cx| {
                win.dispatch_event(
                    gpui::PlatformInput::Touch(TouchEvent {
                        id: gpui::TouchId(finger),
                        phase,
                        position,
                        ..Default::default()
                    }),
                    cx,
                );
            });
        };
        let Some((start, held, from, to)) = self.drag else {
            let held = if self.cancel {
                width
            } else {
                limit.ok_or_else(|| {
                    anyhow::anyhow!("Closing the first page did not hold the strip width")
                })?
            };
            if !cx.has_global::<Target>() {
                cx.set_global(Target {
                    owner: ui.strip_owner,
                    pane: id,
                    page: order[0],
                    bounds: Default::default(),
                });
                cx.notify();
                return Ok(false);
            }
            let Some(rect) = cx.global::<Target>().bounds.take() else {
                return Ok(false);
            };
            cx.remove_global::<Target>();
            let from = rect.center();
            // Cross one page midpoint with the finger below the strip.
            let to = from + point(rect.size.width, rect.size.height * 2.);
            self.expected = order.clone();
            if !self.cancel {
                self.expected.swap(0, 1);
            }
            touch(1, TouchPhase::Started, from, cx);
            self.drag = Some((now, held, from, to));
            return Ok(false);
        };
        if !self.moved && start.elapsed() >= Duration::from_millis(160) {
            touch(1, TouchPhase::Moved, to, cx);
            self.moved = true;
            return Ok(false);
        }
        if self.cancel {
            anyhow::ensure!(
                order == self.expected,
                "Cancelled drag reordered pages: {order:?}"
            );
            let selected = ui.pane_meta(id)["state"]["tabs"][0]["selected"] == true;
            if !self.released {
                if !selected
                    || !ui
                        .page_drag
                        .as_ref()
                        .is_some_and(|d| d.left.is_some() && d.drop == 1)
                {
                    return Ok(false);
                }
                touch(2, TouchPhase::Started, from, cx);
                self.released = true;
                return Ok(false);
            }
            if !self.checking_order {
                if ui.page_drag.is_some() {
                    return Ok(false);
                }
                touch(2, TouchPhase::Ended, from, cx);
                touch(1, TouchPhase::Ended, to, cx);
                // Observe a fresh Chromium update after the cancelled release.
                ui.browser_command(id, "tab-select", json!({"chromium_id":order[1]}), cx)?;
                self.checking_order = true;
                return Ok(false);
            }
            return Ok(drawn
                && !selected
                && ui.pane_meta(id)["state"]["tabs"][1]["selected"] == true);
        }
        if !self.released && start.elapsed() >= Duration::from_millis(2200) {
            anyhow::ensure!(
                ui.page_drag.as_ref().is_some_and(|d| d.pane == id
                    && d.page == order[0]
                    && d.left.is_some()
                    && d.drop == 1),
                "Page drag missed the second slot, from {from:?} to {to:?}, drag {:?}",
                ui.page_drag.as_ref().map(|d| (d.page, d.left, d.drop))
            );
            anyhow::ensure!(
                limit == Some(held),
                "Lost width hold during the drag: {limit:?}, expected {held}"
            );
            touch(1, TouchPhase::Ended, to, cx);
            self.released = true;
        }
        if !self.released || start.elapsed() < Duration::from_millis(4500) {
            return Ok(false);
        }
        anyhow::ensure!(
            limit.is_none(),
            "Idle strip stayed constrained to {limit:?} after the drag"
        );
        anyhow::ensure!(ui.page_drag.is_none(), "Page drag survived release");
        anyhow::ensure!(
            order == self.expected,
            "Wrong page order after release: {order:?}, expected {:?}",
            self.expected
        );
        if drawn {
            self.drag = None;
            self.released = false;
            self.moved = false;
            self.cancel = true;
        }
        Ok(false)
    }
}
