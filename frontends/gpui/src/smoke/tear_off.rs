//! Exercise window-level mouse routing and the server handoff together.
use super::*;

pub(crate) struct Title(pub u64, pub std::cell::Cell<Option<Point<Pixels>>>);
impl gpui::Global for Title {}
use gpui::{MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput};

#[derive(Default)]
pub(super) struct Trial {
    pane: bool,
    refusal: bool,
    stage: u8,
    target: Option<u64>,
    start: Point<Pixels>,
    carried: Option<gpui::WindowId>,
    cancelled: bool,
    workspace: String,
    original_tab: u64,
    original_pane: u64,
    moved_pane: u64,
    order: Vec<u64>,
    selection: Option<u64>,
}

impl Trial {
    pub fn requested() -> Option<Self> {
        std::env::args().find_map(|arg| match arg.as_str() {
            "--test-transfer-refusal" => Some(Self { refusal: true, ..Self::default() }),
            "--test-detach-tab" => Some(Self::default()),
            "--test-detach-pane" => Some(Self {
                pane: true,
                ..Self::default()
            }),
            _ => None,
        })
    }
    pub fn step(
        &mut self,
        ui: &mut Desktop,
        win: &mut Window,
        cx: &mut Context<Desktop>,
        start: Instant,
    ) -> Result<bool> {
        anyhow::ensure!(
            start.elapsed() < Duration::from_secs(25),
            "Tear-off stalled at stage {}. Tabs {:?}, drag {:?}, geometry {}, status {:?}",
            self.stage,
            ui.strip_order(),
            ui.dragging_tab,
            ui.geometry.is_some(),
            ui.messages.latest()
        );
        let outside = point(win.viewport_size().width + px(72.), px(148.));
        #[cfg(target_os = "macos")]
        if self.pane && self.stage == 2 {
            // Hover can reveal buttons and resize the title. Use the painted slot.
            let Some(position) = cx.global::<Title>().1.get() else {
                return Ok(false);
            };
            let from = ui
                .flat_surface
                .get()
                .and_then(|(area, wall)| wall.project(area, position))
                .unwrap_or(position);
            if self.cancelled {
                // Exercise the real AppKit release after the cancellation trial.
                mouse_gesture(from, outside, 1, false, win, cx);
                self.stage = 6;
            } else {
                // A synthetic NSEvent cannot hold the physical button down between
                // frames. Dispatch through GPUI while waiting for Escape instead.
                win.defer(cx, move |win, cx| {
                    win.refresh();
                    win.draw(cx).clear(cx);
                    win.dispatch_event(
                        PlatformInput::MouseDown(MouseDownEvent {
                            position: from,
                            click_count: 1,
                            button: MouseButton::Left,
                            ..Default::default()
                        }),
                        cx,
                    );
                    win.dispatch_event(
                        PlatformInput::MouseMove(MouseMoveEvent {
                            position: outside,
                            pressed_button: Some(MouseButton::Left),
                            modifiers: Default::default(),
                        }),
                        cx,
                    );
                });
                self.stage = 5;
            }
            return Ok(false);
        }
        let dispatch = |event, cx: &mut Context<Desktop>| {
            let handle = win.window_handle();
            cx.defer(move |cx| {
                handle
                    .update(cx, |_, win, cx| {
                        win.dispatch_event(event, cx);
                        win.refresh();
                    })
                    .unwrap();
            });
        };
        let movement = |position| {
            PlatformInput::MouseMove(MouseMoveEvent {
                position,
                pressed_button: Some(MouseButton::Left),
                modifiers: Default::default(),
            })
        };
        if self.pane && (3..=5).contains(&self.stage) {
            anyhow::ensure!(
                ui.geometry.is_some(),
                "Pane drag lost at stage {} after pressing {:?}, pane {:?}, areas {:?}, world {:?}",
                self.stage,
                self.start,
                ui.pane,
                ui.pane_rects,
                ui.world
            );
        }
        match self.stage {
            0 if ui.tab.is_some() && ui.pane.is_some() && !ui.frames.is_empty() => {
                self.workspace = ui.workspace.clone();
                self.original_tab = ui.tab.unwrap();
                self.original_pane = ui.pane.unwrap();
                ui.perform(
                    if self.pane {
                        // Leave the original pane in the source window.
                        Action::NewPaneRight
                    } else {
                        Action::NewTab
                    },
                    cx,
                )?;
            }
            1 if start.elapsed() > Duration::from_millis(1200)
                && ui.fit_motion.is_none()
                && ui.session_flight.is_none()
                && ui.main_size.ticket.is_none()
                // An isolated server warning can cover the tab strip on narrow windows.
                && !ui.toasts.active() =>
            {
                if self.pane {
                    if ui.frames.len() != 2 || ui.pane_rects.len() != 2 {
                        return Ok(false);
                    }
                    let id = ui.pane.unwrap();
                    if cx.try_global::<Title>().is_none_or(|probe| probe.0 != id) {
                        cx.set_global(Title(id, Default::default()));
                        cx.notify();
                        return Ok(false);
                    }
                    let Some(position) = cx.global::<Title>().1.get() else {
                        return Ok(false);
                    };
                    self.start = ui
                        .flat_surface
                        .get()
                        .and_then(|(area, wall)| wall.project(area, position))
                        .unwrap_or(position);
                    self.target = Some(id);
                } else {
                    let tabs = ui.strip_order();
                    if tabs.len() != 2 || ui.tab != Some(tabs[1]) || ui.pane.is_none() {
                        return Ok(false);
                    }
                    if self.refusal {
                        let selection = (ui.tab, ui.pane);
                        let streams = ui.connection.client.subscribed().to_vec();
                        if !streams.contains(&SessionId(ui.pane.unwrap())) || ui.departure.is_some() {
                            return Ok(false);
                        }
                        // Reject locally before writing any transfer to the server.
                        let err = ui.submit_tab_transfer(ui.tab, serde_json::Value::Null).unwrap_err();
                        anyhow::ensure!(err.to_string().contains("Session request must be an object"), "{err}");
                        anyhow::ensure!(selection == (ui.tab, ui.pane), "Transfer refusal changed selection");
                        anyhow::ensure!(ui.transferred_panes.is_empty(), "Source remains released");
                        anyhow::ensure!(
                            ui.connection.client.subscribed().contains(&SessionId(ui.pane.unwrap())),
                            "Transfer refusal did not resubscribe the selected pane"
                        );
                        println!("Rejected transfer restored the tab, focus and live subscription.");
                        return Ok(true);
                    }
                    let Some(bounds) = ui
                        .tab_hit_bounds
                        .borrow()
                        .iter()
                        .find(|(id, _)| *id == tabs[1])
                        .map(|(_, b)| *b)
                    else {
                        return Ok(false);
                    };
                    self.start = bounds.center();
                    self.target = Some(tabs[1]);
                }
                if !self.cancelled {
                    self.order = ui.strip_order();
                    self.selection = ui.tab;
                    self.moved_pane = ui.pane.unwrap();
                }
                anyhow::ensure!(
                    self.moved_pane != self.original_pane && ui.pane == Some(self.moved_pane),
                    "Expected the newly created terminal to remain selected"
                );
                dispatch(
                    PlatformInput::MouseMove(MouseMoveEvent {
                        position: self.start,
                        pressed_button: None,
                        modifiers: Default::default(),
                    }),
                    cx,
                );
            }
            2 if !self.pane => {
                let target = self.target.unwrap();
                let Some(bounds) = ui
                    .tab_hit_bounds
                    .borrow()
                    .iter()
                    .find(|(tab, _)| *tab == target)
                    .map(|(_, b)| *b)
                else {
                    return Ok(false);
                };
                // Keep the press left of the close button after hover has laid it out.
                self.start = point(bounds.left() + px(8.), bounds.center().y);
                let down = PlatformInput::MouseDown(MouseDownEvent {
                    position: self.start,
                    button: MouseButton::Left,
                    click_count: 1,
                    ..Default::default()
                });
                let drag = movement(self.start + point(px(14.), px(0.)));
                win.defer(cx, move |win, cx| {
                    win.refresh();
                    win.draw(cx).clear(cx);
                    win.dispatch_event(down, cx);
                    win.dispatch_event(drag, cx);
                    win.refresh();
                });
                self.stage = 4;
                return Ok(false);
            }
            2 => dispatch(
                PlatformInput::MouseDown(MouseDownEvent {
                    position: self.start,
                    button: MouseButton::Left,
                    click_count: 1,
                    ..Default::default()
                }),
                cx,
            ),
            3 => dispatch(movement(self.start + point(px(20.), px(14.))), cx),
            4 => {
                if !self.pane {
                    anyhow::ensure!(
                        ui.dragging_tab == self.target && cx.has_active_drag(),
                        "Tab drag did not start at {:?}, target {:?}, pressed {:?}, drag {:?}, active {}, hit bounds {:?}",
                        self.start,
                        self.target,
                        ui.tab_press.as_ref().map(|press| press.id),
                        ui.dragging_tab,
                        cx.has_active_drag(),
                        ui.tab_hit_bounds.borrow()
                    );
                }
                dispatch(movement(outside), cx)
            }
            5 => {
                if self.pane && !self.cancelled {
                    anyhow::ensure!(
                        ui.geometry.as_ref().and_then(|drag| drag.moving_pane()) == self.target,
                        "The pane did not start moving before Escape"
                    );
                    if tab_preview::NATIVE {
                        let Some(preview) = cx
                            .windows()
                            .into_iter()
                            .find(|w| w.downcast::<tab_preview::TabPreview>().is_some())
                        else {
                            return Ok(false);
                        };
                        self.carried = Some(preview.window_id());
                    }
                }
                if !self.pane && tab_bar::live_tear::LIVE {
                    let target = self.target.unwrap();
                    anyhow::ensure!(
                        ui.dragging_tab == Some(target) && ui.visible_tabs().contains(&target),
                        "Source lost tab {target} before release. Drag {:?}, active {}, tabs {:?}, cancelled {}, windows {}",
                        ui.dragging_tab,
                        cx.has_active_drag(),
                        ui.visible_tabs(),
                        self.cancelled,
                        cx.windows().len()
                    );
                    let Some(child) = cx
                        .windows()
                        .into_iter()
                        .find(|handle| tab_bar::live_tear::excluded(*handle, cx))
                        .and_then(|handle| handle.downcast::<Desktop>())
                    else {
                        return Ok(false);
                    };
                    // The carried window must already paint live terminal data.
                    if !child.update(cx, |peer, w, _| {
                        peer.workspace == ui.workspace
                            && peer.tab == Some(target)
                            && peer.strip_order() == [target]
                            && peer.frames.contains_key(&self.moved_pane)
                            && w.is_visible()
                    })? {
                        return Ok(false);
                    }
                    self.carried = Some(child.window_id());
                }
                if !self.cancelled && (self.pane || tab_bar::live_tear::LIVE) {
                    dispatch(
                        PlatformInput::KeyDown(gpui::KeyDownEvent {
                            keystroke: Keystroke::parse("escape")?,
                            is_held: false,
                            prefer_character_input: false,
                        }),
                        cx,
                    );
                    self.stage = 9;
                    return Ok(false);
                }
                dispatch(
                    PlatformInput::MouseUp(MouseUpEvent {
                        position: outside,
                        button: MouseButton::Left,
                        click_count: 1,
                        ..Default::default()
                    }),
                    cx,
                );
            }
            9 => {
                anyhow::ensure!(
                    ui.dragging_tab.is_none()
                        && !cx.has_active_drag()
                        && ui.geometry.is_none()
                        && ui.workspace == self.workspace
                        && ui.strip_order() == self.order
                        && ui.tab == self.selection
                        && ui.pane == Some(self.moved_pane)
                        && ui.metadata.contains_key(&self.original_pane)
                        && ui.metadata.contains_key(&self.moved_pane),
                    "Escape changed the source workspace, tab order, selection or pane ownership"
                );
                if cx
                    .windows()
                    .iter()
                    .any(|w| Some(w.window_id()) == self.carried)
                {
                    return Ok(false);
                }
                dispatch(
                    PlatformInput::MouseUp(MouseUpEvent {
                        position: outside,
                        button: MouseButton::Left,
                        click_count: 1,
                        ..Default::default()
                    }),
                    cx,
                );
                self.carried = None;
                self.cancelled = true;
                self.stage = 1;
                println!(
                    "Escape cleared the drag and preserved workspace, tab order, selection and pane IDs."
                );
                return Ok(false);
            }
            6..=8 => {
                let target = self.target.unwrap();
                anyhow::ensure!(
                    ui.workspace == self.workspace,
                    "The source window switched sessions"
                );
                if ui.visible_tabs().as_ref() != [self.original_tab]
                    || ui.tab != Some(self.original_tab)
                    || !ui.frames.contains_key(&self.original_pane)
                    || ui.metadata.contains_key(&self.moved_pane)
                {
                    return Ok(false);
                }
                for other in cx
                    .windows()
                    .into_iter()
                    .filter(|h| h.window_id() != win.window_handle().window_id())
                    .filter_map(|h| h.downcast::<Desktop>())
                {
                    if other.update(cx, |child, _, _| {
                        child.workspace != ui.workspace
                            && child.detach_transfer.is_none()
                            && child.workspace_topology_ready
                            && child.visible_tabs().len() == 1
                            && child.tab == child.visible_tabs().first().copied()
                            && child.frames.contains_key(&self.moved_pane)
                            && !child.metadata.contains_key(&self.original_pane)
                            && (self.pane || child.tab == Some(target))
                    })? {
                        anyhow::ensure!(
                            ui.dragging_tab.is_none() && ui.geometry.is_none(),
                            "Source still dragging"
                        );
                        if let Some(carried) = self.carried {
                            anyhow::ensure!(
                                other.window_id() == carried
                                    && !tab_bar::live_tear::excluded(other.into(), cx),
                                "Release replaced the carried window or left it in drag mode"
                            );
                        }
                        #[cfg(target_os = "macos")]
                        {
                            // Finish the pane handoff before arranging the overlap fixture.
                            if cx
                                .windows()
                                .iter()
                                .any(|w| w.downcast::<tab_preview::TabPreview>().is_some())
                            {
                                return Ok(false);
                            }
                            let at = point(px(160.), px(160.));
                            let source = tab_preview::ns_window(win)
                                .ok_or_else(|| anyhow::anyhow!("Missing source NSWindow"))?;
                            let sibling = other
                                .update(cx, |_, w, _| tab_preview::ns_window(w))?
                                .ok_or_else(|| anyhow::anyhow!("Missing sibling NSWindow"))?;
                            if self.stage == 6 {
                                // GPUI origins are relative to each window's display. Use AppKit
                                // desktop points and leave both windows partially visible.
                                let frame = source.frame();
                                sibling.setFrameTopLeftPoint(objc2_foundation::NSPoint::new(
                                    frame.origin.x + 24.,
                                    frame.origin.y + frame.size.height - 24.,
                                ));
                                sibling.orderFront(None);
                                self.stage = 7;
                                return Ok(false);
                            }
                            let desktop = placement::desktop_window_bounds(win, cx).origin
                                + at * (1. / win.logical_units_per_point());
                            let bounds = other
                                .update(cx, |_, w, cx| placement::desktop_window_bounds(w, cx))?;
                            let stack = cx.window_stack().unwrap_or_default();
                            let front = stack.iter().find(|h| {
                                h.window_id() == other.window_id()
                                    || h.window_id() == win.window_handle().window_id()
                            });
                            let sibling_first = self.stage == 7;
                            anyhow::ensure!(
                                bounds.contains(&desktop)
                                    && front
                                        .is_some_and(|h| (h.window_id() == other.window_id())
                                            == sibling_first)
                                    && stack.iter().any(|h| h.window_id() == other.window_id())
                                    && stack.contains(&win.window_handle()),
                                "Stage {} overlap fixture failed. Point {desktop:?}, sibling {bounds:?}, stack {stack:?}",
                                self.stage
                            );
                            anyhow::ensure!(
                                pane_drag::window_drop::outside_source(at, win, ui, cx)
                                    == sibling_first,
                                "Stage {} routed the overlapping drop to the wrong window",
                                self.stage
                            );
                            if sibling_first {
                                source.orderFront(None);
                                self.stage = 8;
                                return Ok(false);
                            }
                            println!("The overlapping drop followed the frontmost GPUI window.");
                        }
                        other.update(cx, |_, w, _| w.remove_window())?;
                        println!(
                            "A dragged {} opened in a separate window with its live terminal.",
                            if self.pane { "pane" } else { "tab" }
                        );
                        return Ok(true);
                    }
                }
                return Ok(false);
            }
            _ => return Ok(false),
        }
        self.stage += 1;
        Ok(false)
    }
}
