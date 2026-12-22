//! Tap the rendered Expand button on an unfocused tile. Exercise both
//! touch routing and the focus edit that can defer expansion.
use super::*;

#[derive(Default)]
pub(super) struct Trial {
    stage: u8,
    began: Option<Instant>,
    pressed: Option<Instant>,
    target: Option<u64>,
    restoring: bool,
    point: Option<Point<Pixels>>,
}

impl Trial {
    pub(super) fn step(
        &mut self,
        ui: &mut Desktop,
        win: &mut Window,
        cx: &mut Context<Desktop>,
    ) -> anyhow::Result<bool> {
        let tab_layout = ui.tab.and_then(|tab| ui.state.layout.tabs.get(&tab));
        anyhow::ensure!(
            self.began.get_or_insert_with(Instant::now).elapsed() < Duration::from_secs(30),
            "Touch expand replay stalled in stage {}: target {:?}, point {:?}, focused {:?}, expanded {:?}, deferred {:?}, pending focus {:?}, edit pending {}, messages {:?}",
            self.stage,
            self.target,
            self.point,
            ui.pane,
            tab_layout.and_then(|l| l.expanded_tile()),
            ui.deferred_expansion,
            ui.pending_pane_focus,
            ui.workspace_edit_pending(),
            ui.messages.latest()
        );
        anyhow::ensure!(
            ui.touch.enabled,
            "Run with --touch-controls: the header must take the touch layout"
        );
        let window = win.window_handle();
        let touch = |phase: TouchPhase, position: Point<Pixels>, cx: &mut Context<Desktop>| {
            cx.defer(move |cx| {
                window
                    .update(cx, |_, win, cx| {
                        win.dispatch_event(
                            gpui::PlatformInput::Touch(TouchEvent {
                                id: gpui::TouchId(1),
                                phase,
                                position,
                                ..Default::default()
                            }),
                            cx,
                        );
                    })
                    .unwrap();
            });
        };
        let Some(tab) = ui.tab else { return Ok(false) };
        if !ui.workspace_topology_ready || ui.session_flight.is_some() || ui.frames.is_empty() {
            return Ok(false);
        }
        let layout = &ui.state.layout.tabs[&tab];
        match self.stage {
            0 => {
                ui.perform(Action::NewPaneRight, cx)?;
                self.stage = 1;
            }
            1 if ui.frames.len() == 2 => {
                if !layout.enabled {
                    ui.perform(Action::ToggleTiling, cx)?;
                }
                self.stage = 2;
            }
            2 if layout.enabled
                && ui.frames.len() == 2
                && ui.fit_motion.is_none()
                && !ui.workspace_edit_pending() =>
            {
                // The pane that is not focused: its tap focuses it first.
                let Some(target) = ui.frames.keys().copied().find(|&id| Some(id) != ui.pane) else {
                    return Ok(false);
                };
                anyhow::ensure!(
                    layout.can_expand(&pane_id::address(target)),
                    "Two tiled panes cannot expand"
                );
                anyhow::ensure!(
                    layout.expanded_tile().is_none(),
                    "A pane is already expanded"
                );
                ui.settle_typing_effects();
                self.target = Some(target);
                self.stage = 3;
            }
            3 if !ui.workspace_edit_pending() && ui.fit_motion.is_none() => {
                let target = self.target.unwrap();
                cx.set_global(HeaderButtonProbe {
                    action: "expand",
                    pane: target,
                    title: Default::default(),
                    center: Default::default(),
                });
                cx.notify();
                self.stage = 4;
            }
            4 => {
                let Some(probe) = cx.try_global::<HeaderButtonProbe>() else {
                    return Ok(false);
                };
                let Some(point) = probe.center.get() else {
                    cx.notify();
                    return Ok(false);
                };
                cx.remove_global::<HeaderButtonProbe>();
                self.point = Some(point);
                touch(TouchPhase::Started, point, cx);
                self.pressed = Some(Instant::now());
                self.stage = 5;
            }
            // A quick tap: well under the long press.
            5 if self.pressed.unwrap().elapsed() >= Duration::from_millis(80) => {
                touch(TouchPhase::Ended, self.point.unwrap(), cx);
                self.stage = 6;
            }
            6 => {
                anyhow::ensure!(
                    ui.frames.len() == 2,
                    "The tap reached Split Down instead of Expand at {:?}",
                    self.point
                );
                let key = pane_id::address(self.target.unwrap());
                if self.restoring {
                    if layout.expanded_tile().is_none() && ui.expansion.raised().is_none() {
                        println!(
                            "Touch Restore at {:?} restored both tiles.",
                            self.point.unwrap()
                        );
                        let target = self.target.unwrap();
                        ui.expand_pane(target)?;
                        anyhow::ensure!(ui.workspace_edit_pending(), "Expand sent no layout edit");
                        ui.expand_pane(target)?;
                        self.stage = 7;
                    }
                } else if layout.expanded_tile() == Some(key.as_str()) && ui.expansion.blur >= 1. {
                    println!("Touch Expand at {:?} expanded {key}.", self.point.unwrap());
                    self.restoring = true;
                    self.stage = 3;
                }
            }
            7 if !ui.workspace_edit_pending() && ui.deferred_expansion.is_none()
                && ui.pending_pane_focus.is_none() => {
                anyhow::ensure!(layout.expanded_tile().is_none(), "Two rapid toggles left a tile expanded");
                return Ok(true);
            }
            _ => {}
        }
        Ok(false)
    }
}
