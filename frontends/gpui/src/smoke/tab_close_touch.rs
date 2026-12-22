//! Replay a finger leaving the close button, returning, and trying again.
use super::*;

#[derive(Default)]
pub(super) struct Trial {
    stage: u8,
    began: Option<Instant>,
    last_move: Option<Instant>,
    tab: Option<u64>,
    taps: usize,
    select_calls: Rc<std::cell::Cell<usize>>,
    center: Point<Pixels>,
}

impl Trial {
    pub(super) fn step(&mut self, ui: &mut Desktop, win: &mut Window, cx: &mut Context<Desktop>) -> anyhow::Result<bool> {
        anyhow::ensure!(self.began.get_or_insert_with(Instant::now).elapsed() < Duration::from_secs(12),
            "Touch close replay stalled in stage {}, tab {:?}, selected {:?}, bounds {:?}, point {:?}, messages {:?}", self.stage, self.tab, ui.tab, ui.tab_hit_bounds.borrow(), self.center, ui.messages.latest());
        let window = win.window_handle();
        let calls = self.select_calls.clone();
        let dispatch = |events: Vec<(TouchPhase, Point<Pixels>)>, cx: &mut Context<Desktop>| {
            cx.defer(move |cx| {
                window.update(cx, |_, win, cx| {
                    SMOKE_TAB_SELECT_CALLS.set(Some(0));
                    for (phase, position) in events {
                        win.dispatch_event(gpui::PlatformInput::Touch(TouchEvent {
                            id: gpui::TouchId(1), phase, position, ..Default::default()
                        }), cx);
                    }
                    calls.set(calls.get() + SMOKE_TAB_SELECT_CALLS.replace(None).unwrap());
                }).unwrap();
            });
        };
        match self.stage {
            0 if ui.tab.is_some() => {
                ui.perform(Action::NewTab, cx)?;
                self.last_move = Some(Instant::now());
                self.stage = 1;
            }
            1 if ui.state.tabs.len() == 2 && self.last_move.unwrap().elapsed() >= Duration::from_millis(800) => {
                let Some(tab) = ui.tab else { return Ok(false) };
                if let Some(expected) = self.tab {
                    anyhow::ensure!(self.select_calls.get() == usize::from(self.taps <= 2),
                        "Tap {} called select {} times through release", self.taps, self.select_calls.get());
                    anyhow::ensure!(tab == expected && ui.prefix == (self.taps == 3),
                        "Tap {} selected {tab}, expected {expected}, prefix {}", self.taps, ui.prefix);
                    anyhow::ensure!(ui.tab_strip.touch.is_none() && ui.tab_press.is_none(),
                        "Tab release retained an active contact");
                }
                // Switch twice, then tap the active tab twice to arm and clear the prefix.
                if self.taps < 4 {
                    let slots = ui.tab_hit_bounds.borrow();
                    let Some(&(target, bounds)) = slots.iter().find(|(id, _)| (*id == tab) == (self.taps >= 2))
                        else { return Ok(false) };
                    let at = point(bounds.left() + px(10.), bounds.center().y);
                    self.tab = Some(target);
                    self.taps += 1;
                    self.select_calls.set(0);
                    self.center = at;
                    dispatch(vec![(TouchPhase::Started, at)], cx);
                    self.stage = 7;
                    return Ok(false);
                }
                let Some((_, bounds)) = ui.tab_hit_bounds.borrow().iter().find(|(id, _)| *id == tab).copied() else { return Ok(false) };
                self.center = point(bounds.right() - px(16.), bounds.center().y);
                self.tab = Some(tab);
                dispatch(vec![(TouchPhase::Started, self.center)], cx);
                self.stage = 2;
            }
            2 => {
                anyhow::ensure!(ui.tab_strip.touch.as_ref().is_some_and(|t| t.close_armed_at(self.center)), "Close press missed the button at {:?}, slots {:?}", self.center, ui.tab_hit_bounds.borrow());
                dispatch(vec![(TouchPhase::Moved, self.center - point(px(20.), px(0.))), (TouchPhase::Moved, self.center)], cx);
                self.last_move = Some(Instant::now());
                self.stage = 3;
            }
            3 if self.last_move.unwrap().elapsed() >= Duration::from_millis(650) => {
                anyhow::ensure!(ui.title_context.is_none(), "Returning to close rearmed the hold menu");
                dispatch(vec![(TouchPhase::Ended, self.center)], cx);
                self.stage = 4;
            }
            4 => {
                anyhow::ensure!(ui.tab_strip.touch.is_none() && ui.close_request.is_none()
                    && ui.pending_close.is_none() && ui.state.tabs.contains_key(&self.tab.unwrap()),
                    "Returning to close rearmed the tap");
                dispatch(vec![(TouchPhase::Started, self.center)], cx);
                self.stage = 5;
            }
            5 => {
                anyhow::ensure!(ui.tab_strip.touch.as_ref().is_some_and(|t| t.close_armed_at(self.center)), "Fresh close tap missed the button");
                dispatch(vec![(TouchPhase::Ended, self.center)], cx);
                self.stage = 6;
            }
            6 if !ui.state.tabs.contains_key(&self.tab.unwrap()) || ui.pending_close.is_some() => return Ok(true),
            7 => {
                let retap = self.taps >= 3;
                anyhow::ensure!(self.select_calls.get() == usize::from(!retap),
                    "Tap {} called select {} times on press", self.taps, self.select_calls.get());
                anyhow::ensure!(ui.tab == self.tab && ui.tab_strip.touch.is_some()
                    && ui.tab_press.as_ref().is_some_and(|press| {
                        Some(press.id) == self.tab && press.was_selected == retap
                    }), "Tap {} did not capture the expected tab on press", self.taps);
                anyhow::ensure!(ui.prefix == (self.taps == 4), "Prefix changed before release");
                dispatch(vec![(TouchPhase::Ended, self.center)], cx);
                self.last_move = Some(Instant::now());
                self.stage = 1;
            }
            _ => {}
        }
        Ok(false)
    }
}
