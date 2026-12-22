//! Drag the second tab past its neighbour, one point below the strip.
use super::*;

#[derive(Default)]
pub(super) struct Trial {
    stage: u8,
    began: Option<Instant>,
    original: Vec<u64>,
    start: Point<Pixels>,
    end: Point<Pixels>,
    cancelled_once: bool,
}

impl Trial {
    pub(super) fn step(&mut self, ui: &mut Desktop, win: &mut Window, cx: &mut Context<Desktop>) -> anyhow::Result<bool> {
        anyhow::ensure!(self.began.get_or_insert_with(Instant::now).elapsed() < Duration::from_secs(15),
            "Touch reorder stalled in stage {} with order {:?}", self.stage, ui.strip_order());
        let handle = win.window_handle();
        let dispatch = |phase, position, cx: &mut Context<Desktop>| {
            cx.defer(move |cx| {
                handle.update(cx, |_, win, cx| win.dispatch_event(gpui::PlatformInput::Touch(TouchEvent {
                    id: gpui::TouchId(1), phase, position, ..Default::default()
                }), cx)).unwrap();
            });
        };
        // On the second drag, the last move is over the original tab.
        // Only the lift event contains the final horizontal displacement.
        let moved = if self.cancelled_once { point(self.start.x, self.end.y) } else { self.end };
        match self.stage {
            0 if ui.tab.is_some() => {
                ui.perform(Action::NewTab, cx)?;
                self.stage = 1;
            }
            // During insertion the growing tab's centre can still hit its ×.
            // Use the settled title, including after a cancelled drag.
            1 if ui.strip_order().len() == 2 && !ui.tab_motion.active(Instant::now())
                && !ui.tab_drag.animating(Instant::now()) && ui.created_tab.is_none() => {
                self.original = ui.strip_order();
                let slots = ui.tab_hit_bounds.borrow();
                let bounds = |tab| slots.iter().find(|(id, _)| *id == tab).map(|(_, b)| *b);
                let (Some(first), Some(second)) = (bounds(self.original[0]), bounds(self.original[1])) else { return Ok(false) };
                self.start = second.center();
                // Stay inside the leading quarter of the first slot, clear
                // of the edge where the Sessions dock can accept a drop.
                self.end = point(first.left() + first.size.width * 0.125, px(ui.tab_bar_height() + 1.));
                dispatch(TouchPhase::Started, self.start, cx);
                self.stage = 2;
            }
            2 => {
                anyhow::ensure!(ui.tab_strip.touch.is_some(), "Strip did not capture touch");
                dispatch(TouchPhase::Moved, moved, cx);
                self.stage = 3;
            }
            3 => {
                anyhow::ensure!(ui.dragging_tab == Some(self.original[1]) && ui.tab_drag.target == Some(self.original[usize::from(self.cancelled_once)]),
                    "Drag from {:?} to {moved:?} in {:?} got tab {:?} and target {:?} after cancel={}",
                    self.start, self.original, ui.dragging_tab, ui.tab_drag.target, self.cancelled_once);
                anyhow::ensure!(ui.tab_lift(win) == Some(f32::from(moved.x - self.start.x)),
                    "The dragged tab lost its visible offset below the strip");
                let phase = if self.cancelled_once { TouchPhase::Ended } else { TouchPhase::Cancelled };
                anyhow::ensure!(ui.sessions_drop_at(self.end, false, win, cx).is_none(),
                    "Sessions panel occupies the reorder point {:?}", self.end);
                dispatch(phase, self.end, cx);
                self.stage = 4;
            }
            4 if !self.cancelled_once => {
                anyhow::ensure!(ui.tab_strip.touch.is_none() && ui.dragging_tab.is_none()
                    && ui.tab_strip.dropped.is_none() && ui.strip_order() == self.original, "Cancelled drag changed the order");
                self.cancelled_once = true;
                self.stage = 1;
            }
            4 if ui.strip_order() == [self.original[1], self.original[0]] => {
                anyhow::ensure!(ui.tab_strip.touch.is_none() && ui.dragging_tab.is_none(), "Released touch is still captured");
                return Ok(true);
            }
            4 => {
                anyhow::ensure!(ui.tab_strip.touch.is_none() && ui.dragging_tab.is_none(),
                    "Release at {:?} left a drag active", self.end);
                anyhow::ensure!(ui.tab_strip.dropped.is_some(),
                    "No reorder after release at {:?}, target {:?}, slots {:?}, notice {:?}",
                    self.end, ui.tab_drag.target, ui.tab_hit_bounds.borrow(), ui.messages.latest());
            }
            _ => {}
        }
        Ok(false)
    }
}
