//! The checkpoint dialog: one movable panel for the Sessions menu,
//! checkpoint history, results and the Save form. Its title bar drags it;
//! its X closes it.
use super::*;
use crate::elastic::Elastic;
use crate::rename::chrome;

/// The dialog's place relative to its centred position, and the press that
/// moves it.
#[derive(Default)]
pub(super) struct Drag {
    offset: Point<Pixels>,
    /// The pointer minus `offset` while the title bar is held.
    grab: Option<Point<Pixels>>,
    /// The panel's last painted bounds without `offset`, for keeping it on screen.
    centred: Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
}

/// While previewing the Save form's counts.
const COUNTING: &str = "Counting…";
const COUNTS: &str = "%d sessions, %d tabs, %d panes, %d agents";

/// The rect `chrome::backdrop` centres the dialog in: 12 pt from the sides,
/// 32 pt from the top and 12 pt from the bottom.
fn usable(viewport: Size<Pixels>) -> Bounds<Pixels> {
    Bounds::new(
        point(px(12.), px(32.)),
        size(
            (viewport.width - px(24.)).max(px(1.)),
            (viewport.height - px(44.)).max(px(1.)),
        ),
    )
}

/// Keep the whole panel inside `area`. A panel larger than `area` slides
/// only until one of its edges meets the area's, so neither its title bar
/// nor its buttons can be dragged out of reach.
fn clamp_offset(
    offset: Point<Pixels>,
    centred: Bounds<Pixels>,
    area: Bounds<Pixels>,
) -> Point<Pixels> {
    fn axis(value: f32, start: f32, end: f32, area_start: f32, area_end: f32) -> f32 {
        let (low, high) = (area_start - start, area_end - end);
        if low <= high {
            value.clamp(low, high)
        } else {
            value.clamp(high, low)
        }
    }
    point(
        px(axis(
            offset.x.into(),
            centred.left().into(),
            centred.right().into(),
            area.left().into(),
            area.right().into(),
        )),
        px(axis(
            offset.y.into(),
            centred.top().into(),
            centred.bottom().into(),
            area.top().into(),
            area.bottom().into(),
        )),
    )
}

/// Covers the whole dialog while the Save form's server list is open, so a
/// press anywhere else, including on the dropdown itself, only closes the
/// list and reaches nothing beneath it. The list is deferred, so it stays
/// above this layer.
fn popup_dismiss_layer(close: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static) -> Div {
    div()
        .absolute()
        .inset_0()
        .occlude()
        .on_any_mouse_down(move |event, window, cx| {
            cx.stop_propagation();
            close(event, window, cx);
        })
}

fn counts(label: String, preview: [u64; 4]) -> String {
    preview
        .iter()
        .fold(label, |text, n| text.replacen("%d", &n.to_string(), 1))
}

impl Desktop {
    /// The Save form's server list is open over the form.
    fn checkpoint_popup_open(&self) -> bool {
        self.checkpoints
            .save
            .as_ref()
            .is_some_and(|form| form.expanded && !self.checkpoints.busy && form.machines.len() > 1)
    }

    fn close_checkpoint_popup(&mut self, cx: &mut Context<Self>) {
        if let Some(form) = &mut self.checkpoints.save {
            form.expanded = false;
        }
        cx.notify();
    }

    pub(crate) fn checkpoint_overlay(&self, cx: &mut Context<Self>) -> Option<Div> {
        if !self.checkpoint_embedded() {
            return None;
        }
        let save = self.checkpoints.save.as_ref();
        let menu = self.checkpoints.menu.as_ref().filter(|_| save.is_none());
        if save.is_none() && menu.is_none() {
            return None;
        }
        // A message is Godot's AcceptDialog: its text and one OK.
        let message = menu.is_some_and(|m| m.rows.iter().all(|(_, c)| *c == Choice::Dismiss));
        let measure = self.checkpoints.viewport.clone();
        let viewport = self
            .checkpoints
            .viewport
            .get()
            .or_else(|| self.resize_anchor.map(|([w, h], ..)| size(px(w), px(h))));
        let minimum = match (save, message) {
            (Some(_), _) => [420., 320.],
            (None, true) => [420., 180.],
            (None, false) => [420., 480.],
        };
        let scale = viewport.map_or(1., |v| chrome::fit_scale(v, minimum));
        let title = match (save, menu) {
            (Some(_), _) => self.label(SAVE),
            (None, Some(menu)) => self.label(&menu.title),
            (None, None) => String::new(),
        };
        let body = match (save, menu) {
            (Some(form), _) => self.checkpoint_save_form(form, scale, cx),
            (None, Some(menu)) => self.checkpoint_list_body(menu, message, scale, cx),
            (None, None) => div(),
        };
        let drag = &self.checkpoints.drag;
        let offset = drag.offset;
        let centred = drag.centred.clone();
        let probe = cx.has_global::<smoke::SaveGeometryProbe>();
        Some(
            chrome::backdrop()
                .occlude()
                .bg(rgba(0x00000060))
                .on_mouse_move(cx.listener(|ui, e: &MouseMoveEvent, _, cx| {
                    let drag = &mut ui.checkpoints.drag;
                    let Some(grab) = drag.grab else { return };
                    // A release outside the window ends the drag at the next move.
                    if e.pressed_button != Some(MouseButton::Left) {
                        drag.grab = None;
                        return;
                    }
                    let wanted = e.position - grab;
                    drag.offset = match (drag.centred.get(), ui.checkpoints.viewport.get()) {
                        (Some(centred), Some(viewport)) => {
                            clamp_offset(wanted, centred, usable(viewport))
                        }
                        _ => wanted,
                    };
                    cx.notify();
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|ui, _, _, _| ui.checkpoints.drag.grab = None),
                )
                .child(
                    canvas(
                        move |_, w, _| {
                            let vp = w.viewport_size();
                            if measure.replace(Some(vp)) != Some(vp) {
                                w.request_animation_frame();
                            }
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                )
                .child(
                    chrome::panel_scaled(scale)
                        .text_size(px(14. * scale))
                        .id("checkpoint-dialog")
                        .relative()
                        .left(offset.x)
                        .top(offset.y)
                        .w(px(420. * scale))
                        .max_w_full()
                        .max_h_full()
                        .when(save.is_some(), |d| d.h(px(300. * scale)).overflow_hidden())
                        .when(save.is_none(), |d| d.overflow_y_scroll())
                        .flex()
                        .flex_col()
                        .gap(px(8. * scale))
                        .child(
                            canvas(
                                move |bounds, _, _| {
                                    centred
                                        .set(Some(Bounds::new(bounds.origin - offset, bounds.size)))
                                },
                                |_, _, _, _| {},
                            )
                            .absolute()
                            .inset_0(),
                        )
                        .when(probe, |d| {
                            d.child(smoke::probe_bounds(|p, b| p.dialog = Some(b)))
                        })
                        .child(self.checkpoint_title_bar(title, scale, cx))
                        .child(body),
                )
                .when(self.checkpoint_popup_open(), |backdrop| {
                    backdrop.child(popup_dismiss_layer(cx.listener(
                        |ui, _: &MouseDownEvent, _, cx| ui.close_checkpoint_popup(cx),
                    )))
                }),
        )
    }

    /// The title, centred, over a bar that moves the dialog, and an X.
    fn checkpoint_title_bar(
        &self,
        title: String,
        scale: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let close = div()
            .id("close-checkpoints")
            .role(gpui::Role::Button)
            .aria_label(SharedString::from(self.label("Close")))
            .absolute()
            .right_0()
            .top_0()
            .size(px(28. * scale))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(8. * scale))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(0x424c5b)))
            .child(tab_menu::TabIcon::Close.element_sized(14. * scale))
            // Pressing the X never starts a drag.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|ui, _, _, cx| ui.close_checkpoints(cx)));
        let probe = cx.has_global::<smoke::SaveGeometryProbe>();
        div()
            .id("checkpoint-title")
            .relative()
            .min_h(px(28. * scale))
            .px(px(32. * scale))
            .flex()
            .items_center()
            .justify_center()
            .cursor(CursorStyle::OpenHand)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|ui, e: &MouseDownEvent, _, cx| {
                    let drag = &mut ui.checkpoints.drag;
                    drag.grab = Some(e.position - drag.offset);
                    cx.stop_propagation();
                }),
            )
            .when(probe, |d| {
                d.child(smoke::probe_bounds(|p, b| p.title = Some(b)))
            })
            .child(chrome::title(title).text_size(px(15. * scale)))
            .child(close)
    }

    /// The Sessions menu, a history list or a result message.
    fn checkpoint_list_body(
        &self,
        menu: &List,
        message: bool,
        scale: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut items = div()
            .id("checkpoint-records")
            .max_h(px(430. * scale))
            .overflow_y_scroll()
            .elastic_y(&self.lists.get("checkpoint-records", false));
        for (i, (label, choice)) in menu.rows.iter().enumerate().filter(|_| !message) {
            let inert = *choice == Choice::Inert;
            items = items.child(
                div()
                    .id(("checkpoint-choice", i))
                    .p(px(6. * scale))
                    .rounded(px(5. * scale))
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .cursor_pointer()
                    // UIAccent's ItemList selection: ACTIVE with an accent edge.
                    .when(i == menu.selected && !inert, |d| {
                        d.bg(rgb(0x38264f))
                            .border_color(rgb(0xc6a0f6))
                            .text_color(rgb(0xfaf5ff))
                    })
                    .when(inert, |d| d.opacity(0.5).cursor_default())
                    .child(label.translated(self))
                    .on_click(cx.listener(move |ui, _, _, cx| ui.checkpoint_choose(i, cx))),
            );
        }
        let action = if message {
            chrome::button_scaled("dismiss-checkpoints", self.label("OK"), true, true, scale)
        } else {
            chrome::button_scaled(
                "dismiss-checkpoints",
                self.label("Cancel"),
                true,
                false,
                scale,
            )
        };
        div()
            .flex()
            .flex_col()
            .gap(px(8. * scale))
            .when_some(menu.body.as_ref(), |panel, body| {
                panel.child(div().whitespace_normal().child(self.label(body)))
            })
            .when(!message, |panel| {
                panel.child(items.child(crate::elastic::bar(
                    self.lists.get("checkpoint-records", false),
                )))
            })
            .child(
                chrome::actions()
                    .child(action.on_click(cx.listener(|ui, _, _, cx| ui.close_checkpoints(cx)))),
            )
    }

    /// Save checkpoint: the server to save on, what it would save, the last
    /// result and Save, enabled once the preview arrived and nothing runs.
    fn checkpoint_save_form(&self, form: &SaveForm, scale: f32, cx: &mut Context<Self>) -> Div {
        let probe = cx.has_global::<smoke::SaveGeometryProbe>();
        let busy = self.checkpoints.busy;
        let choosable = !busy && form.machines.len() > 1;
        let current = form
            .machines
            .get(form.selected)
            .map(|m| m.label.clone())
            .unwrap_or_default();
        let dropdown =
            chrome::button_face_scaled("checkpoint-machine", choosable, form.expanded, scale, None)
                .w_full()
                .justify_between()
                .aria_label(SharedString::from(format!(
                    "{}: {current}",
                    self.label("Server")
                )))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(current),
                )
                // One server is no choice: no chevron, and the face above is disabled.
                .when(form.machines.len() > 1, |d| {
                    d.child(tab_menu::TabIcon::Chevron.element_sized(14. * scale))
                })
                .when(choosable, |d| {
                    d.on_click(cx.listener(|ui, _, _, cx| {
                        if let Some(form) = &mut ui.checkpoints.save {
                            form.expanded = !form.expanded;
                            cx.stop_propagation();
                        }
                        cx.notify();
                    }))
                })
                .when(probe, |d| {
                    d.relative()
                        .child(smoke::probe_bounds(|p, b| p.dropdown = Some(b)))
                });
        let mut machines = div()
            .id("checkpoint-machines")
            .w_full()
            .occlude()
            .rounded(px(6. * scale))
            .border_1()
            .border_color(rgb(0x515c6c))
            .bg(rgb(0x242830))
            .shadow_md()
            .max_h(px(112. * scale))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .when(probe, |d| {
                d.relative()
                    .child(smoke::probe_bounds(|p, b| p.machines = Some(b)))
            });
        for (i, machine) in form
            .machines
            .iter()
            .enumerate()
            .filter(|_| form.expanded && choosable)
        {
            machines = machines.child(
                div()
                    .id(("checkpoint-machine-choice", i))
                    .flex_none()
                    .truncate()
                    .p(px(6. * scale))
                    .rounded(px(5. * scale))
                    .border_1()
                    .border_color(gpui::transparent_black())
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(0x343b46)))
                    .when(i == form.selected, |d| {
                        d.bg(rgb(0x38264f))
                            .border_color(rgb(0xc6a0f6))
                            .text_color(rgb(0xfaf5ff))
                    })
                    .child(machine.label.clone())
                    .on_click(cx.listener(move |ui, _, _, cx| {
                        if let Some(form) = &mut ui.checkpoints.save {
                            form.expanded = false;
                        }
                        ui.select_checkpoint_machine(i, cx);
                    })),
            );
        }
        let preview = match form.preview {
            Some(preview) => counts(self.label(COUNTS), preview),
            None if form.message.is_some() => String::new(),
            None => self.label(COUNTING),
        };
        let retry = form.preview.is_none() && form.message.is_some();
        let ready = (retry || form.preview.is_some_and(|counts| counts[0] > 0)) && !busy;
        let caption = if busy {
            "Saving…"
        } else if retry {
            "Retry"
        } else {
            "Save"
        };
        let save =
            chrome::button_scaled("save-checkpoint", self.label(caption), ready, ready, scale)
                .when(ready, |b| {
                    b.on_click(cx.listener(|ui, _, _, cx| ui.submit_checkpoint(cx)))
                })
                .when(probe, |d| {
                    d.relative()
                        .child(smoke::probe_bounds(|p, b| p.save = Some(b)))
                });
        let cancel = chrome::button_scaled(
            "dismiss-checkpoints",
            self.label("Cancel"),
            true,
            false,
            scale,
        )
        .on_click(cx.listener(|ui, _, _, cx| ui.close_checkpoints(cx)))
        .when(probe, |d| {
            d.relative()
                .child(smoke::probe_bounds(|p, b| p.cancel = Some(b)))
        });
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap(px(8. * scale))
            .child(
                div()
                    .relative()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(px(4. * scale))
                    .child(
                        div()
                            .text_size(px(14. * scale))
                            .text_color(rgb(0x9aa9b9))
                            .child(self.label("Server")),
                    )
                    .child(dropdown)
                    .when(form.expanded && choosable, |d| {
                        d.child(
                            div()
                                .absolute()
                                .left_0()
                                .right_0()
                                .top(gpui::relative(1.))
                                .child(gpui::deferred(machines).with_priority(2)),
                        )
                    }),
            )
            .child(
                div()
                    .id("checkpoint-save-details")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .when(probe, |d| {
                        d.relative()
                            .child(smoke::probe_bounds(|p, b| p.details = Some(b)))
                    })
                    .on_click(cx.listener(|ui, _, _, cx| {
                        if let Some(form) = &mut ui.checkpoints.save {
                            form.expanded = false;
                            cx.notify();
                        }
                    }))
                    .whitespace_normal()
                    .when(form.preview.is_none(), |d| d.text_color(rgb(0x9aa9b9)))
                    .child(preview)
                    .when_some(form.message.as_ref(), |d, message| {
                        d.child(
                            div()
                                .whitespace_normal()
                                .text_size(px(14. * scale))
                                .when(probe, |d| {
                                    d.relative()
                                        .child(smoke::probe_bounds(|p, b| p.details_text = Some(b)))
                                })
                                .child(self.label(message)),
                        )
                    }),
            )
            .child(chrome::actions().flex_none().child(cancel).child(save))
    }
}

#[cfg(test)]
mod tests {
    use super::{clamp_offset, counts, usable};
    use gpui::{Bounds, point, px, size};

    #[test]
    fn a_dragged_dialog_stays_inside_the_usable_window() {
        let area = usable(size(px(1024.), px(768.)));
        assert_eq!(
            area,
            Bounds::new(point(px(12.), px(32.)), size(px(1000.), px(724.)))
        );
        // A 420 x 300 panel centred in that area.
        let centred = Bounds::new(point(px(302.), px(244.)), size(px(420.), px(300.)));
        assert_eq!(
            clamp_offset(point(px(40.), px(-20.)), centred, area),
            point(px(40.), px(-20.))
        );
        assert_eq!(
            clamp_offset(point(px(-900.), px(900.)), centred, area),
            point(px(-290.), px(212.))
        );
        assert_eq!(
            clamp_offset(point(px(900.), px(-900.)), centred, area),
            point(px(290.), px(-212.))
        );
    }

    #[test]
    fn a_dialog_taller_than_the_window_keeps_its_title_reachable() {
        let area = Bounds::new(point(px(12.), px(32.)), size(px(1000.), px(300.)));
        // Centred, its top is 50 above the area and its bottom 50 below.
        let centred = Bounds::new(point(px(302.), px(-18.)), size(px(420.), px(400.)));
        // Down until its top reaches the area's top, up until its bottom does.
        assert_eq!(
            clamp_offset(point(px(0.), px(500.)), centred, area).y,
            px(50.)
        );
        assert_eq!(
            clamp_offset(point(px(0.), px(-500.)), centred, area).y,
            px(-50.)
        );
    }

    #[test]
    fn new_content_raises_the_window_and_a_new_layout_resizes_it() {
        use super::{window_change, window_size};
        // The first frame is the window as opened.
        assert_eq!(window_change(None, (4, true)), (false, None));
        // A redraw of the same content, such as an arriving preview.
        assert_eq!(window_change(Some((4, true)), (4, true)), (false, None));
        // Save chosen again while the window is behind: same layout, new generation.
        assert_eq!(window_change(Some((4, true)), (5, true)), (true, None));
        // A history opened over the Save form.
        assert_eq!(
            window_change(Some((5, true)), (6, false)),
            (true, Some(window_size(false)))
        );
        assert!(window_size(true).height < window_size(false).height);
    }

    #[test]
    fn the_save_preview_fills_windows_tabs_panes_and_agents_in_order() {
        assert_eq!(
            counts(
                "%d sessions, %d tabs, %d panes, %d agents".into(),
                [2, 5, 9, 3]
            ),
            "2 sessions, 5 tabs, 9 panes, 3 agents",
        );
    }
}

pub(super) struct CheckpointWindow {
    owner: WeakEntity<Desktop>,
    focus: FocusHandle,
    /// The owner's checkpoint generation and layout (Save form or list)
    /// this window last drew.
    shown: Option<(u64, bool)>,
    _release: gpui::Subscription,
    _observe: gpui::Subscription,
}

/// The separate window's size: the Save form is shorter than a list.
fn window_size(save: bool) -> Size<Pixels> {
    size(px(396.), px(if save { 246. } else { 330. }))
}

/// What a redraw does to the window, from what it last showed and shows now.
/// A new generation is a new menu, history, result or Save form: bring the
/// window forward, as it may be behind the main window. A new layout resizes it.
fn window_change(shown: Option<(u64, bool)>, now: (u64, bool)) -> (bool, Option<Size<Pixels>>) {
    let Some((generation, save)) = shown else {
        return (false, None);
    };
    (
        generation != now.0,
        (save != now.1).then(|| window_size(now.1)),
    )
}

fn checkpoint_window_key_allows(is_held: bool) -> bool {
    !is_held
}

fn track_checkpoint_window_close_key(
    held: &mut std::collections::HashSet<String>,
    key: &str,
    was_open: bool,
    still_open: bool,
) -> bool {
    was_open && crate::palette::track_palette_close_key(held, key, still_open)
}

impl Render for CheckpointWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let owner = self.owner.clone();
        let content =
            owner
                .update(cx, |ui, cx| {
                    let menu = ui.checkpoints.menu.as_ref()?;
                    if ui.checkpoints.window.is_none_or(|handle| {
                        handle.window_id() != window.window_handle().window_id()
                    }) {
                        return None;
                    }
                    window.set_window_title(&ui.label(&menu.title));
                    let now = (ui.checkpoints.generation, ui.checkpoints.save.is_some());
                    Some((
                        now,
                        if let Some(form) = &ui.checkpoints.save {
                            ui.checkpoint_save_form(form, 0.8, cx)
                        } else {
                            ui.checkpoint_list_body(
                                menu,
                                menu.rows.iter().all(|(_, c)| *c == Choice::Dismiss),
                                0.8,
                                cx,
                            )
                        },
                    ))
                })
                .ok()
                .flatten();
        let saving = content.as_ref().is_some_and(|(now, _)| now.1);
        let popup = saving
            && self
                .owner
                .upgrade()
                .is_some_and(|ui| ui.read(cx).checkpoint_popup_open());
        let dismiss = {
            let owner = self.owner.clone();
            move |_: &MouseDownEvent, _: &mut Window, cx: &mut App| {
                let _ = owner.update(cx, |ui, cx| ui.close_checkpoint_popup(cx));
            }
        };
        let content = match content {
            Some((now, body)) => {
                let (raise, resize) = window_change(self.shown.replace(now), now);
                if let Some(size) = resize {
                    window.resize(size);
                }
                // Choosing Save or a history again while this window sits
                // behind the main window only replaces its content.
                if raise {
                    let focus = self.focus.clone();
                    window.defer(cx, move |window, cx| {
                        window.activate_window();
                        focus.focus(window, cx);
                    });
                }
                Some(body)
            }
            None => {
                window.remove_window();
                None
            }
        };
        div()
            .id("checkpoint-window")
            .size_full()
            .bg(rgb(0x242830))
            .p(px(14.))
            .text_color(rgb(0xd8dde6))
            .text_size(px(13.))
            .line_height(px(18.))
            .when(saving, |d| d.flex().flex_col().overflow_hidden())
            .when(!saving, |d| d.overflow_y_scroll())
            .track_focus(&self.focus)
            .on_key_down(move |e: &KeyDownEvent, _, cx| {
                if checkpoint_window_key_allows(e.is_held) {
                    let _ = owner.update(cx, |ui, cx| {
                        let was_open = ui.checkpoints.menu.is_some();
                        if !was_open {
                            return;
                        }
                        ui.checkpoint_key(&e.keystroke, cx);
                        let still_open = ui.checkpoints.menu.is_some();
                        track_checkpoint_window_close_key(
                            &mut ui.held,
                            &e.keystroke.key,
                            was_open,
                            still_open,
                        );
                    });
                }
                cx.stop_propagation();
            })
            .children(content)
            .when(popup, |d| d.child(popup_dismiss_layer(dismiss)))
    }
}

impl Desktop {
    pub(crate) fn checkpoint_embedded(&self) -> bool {
        self.checkpoints.menu.is_some()
            && (cfg!(any(target_os = "ios", target_os = "android")) || self.checkpoints.embedded)
    }

    pub(crate) fn sync_checkpoint_window(&mut self, parent: &Window, cx: &mut Context<Self>) {
        if self.checkpoints.menu.is_none()
            || self.checkpoint_embedded()
            || self.checkpoints.opening
            || self.checkpoints.window.is_some()
        {
            return;
        }
        self.checkpoints.opening = true;
        let owner = cx.weak_entity();
        let size = window_size(self.checkpoints.save.is_some());
        let bounds = Bounds::centered(parent.display(cx).map(|d| d.id()), size, cx);
        let title = self.label(&self.checkpoints.menu.as_ref().unwrap().title);
        cx.defer(move |cx| {
            let Some(entity) = owner.upgrade() else {
                return;
            };
            entity.update(cx, |ui, _| ui.checkpoints.opening = false);
            if entity.read(cx).checkpoints.menu.is_none() {
                return;
            }
            let options = WindowOptions {
                #[cfg(target_os = "linux")]
                app_id: Some(crate::DESKTOP_APP_ID.into()),
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some(title.into()),
                    appears_transparent: false,
                    traffic_light_position: None,
                }),
                is_minimizable: false,
                ..Default::default()
            };
            let watched = entity.clone();
            let opened = cx.open_window(options, move |window, cx| {
                // GPUI draws the first frame inside open_window, before it returns.
                watched.update(cx, |ui, _| {
                    ui.checkpoints.window = window.window_handle().downcast::<CheckpointWindow>()
                });
                cx.new(|cx| {
                    let focus = cx.focus_handle();
                    focus.focus(window, cx);
                    let release = cx.observe_release_in(&watched, window, |_, _, window, _| {
                        window.remove_window()
                    });
                    let observe = cx.observe(&watched, |_, _, cx| cx.notify());
                    let closing = owner.clone();
                    window.on_window_should_close(cx, move |window, cx| {
                        // A replaced window closing must not close its successor.
                        let id = window.window_handle().window_id();
                        let _ = closing.update(cx, |ui, cx| {
                            if ui
                                .checkpoints
                                .window
                                .is_some_and(|handle| handle.window_id() == id)
                            {
                                ui.close_checkpoints(cx);
                            }
                        });
                        true
                    });
                    CheckpointWindow {
                        owner,
                        focus,
                        shown: None,
                        _release: release,
                        _observe: observe,
                    }
                })
            });
            entity.update(cx, |ui, cx| {
                match opened {
                    Ok(handle) => ui.checkpoints.window = Some(handle),
                    Err(error) => {
                        ui.checkpoints.embedded = true;
                        ui.messages.warn(error.to_string());
                    }
                }
                cx.notify();
            });
        });
    }
}

#[cfg(test)]
mod window_key_tests {
    use super::{checkpoint_window_key_allows, track_checkpoint_window_close_key};
    use std::collections::HashSet;

    #[test]
    fn checkpoint_window_ignores_held_repeats_and_tracks_parent_close_keys() {
        assert!(checkpoint_window_key_allows(false));
        assert!(!checkpoint_window_key_allows(true));

        let mut held = HashSet::new();
        // When already closed or still open (e.g. collapsing a dropdown or switching view), nothing is tracked.
        assert!(!track_checkpoint_window_close_key(&mut held, "escape", false, false));
        assert!(!track_checkpoint_window_close_key(&mut held, "escape", true, true));
        assert!(!track_checkpoint_window_close_key(&mut held, "enter", true, true));
        assert!(held.is_empty());

        // Closing via Escape, Enter, or Space records the key in parent Desktop.held.
        for key in ["escape", "enter", "space"] {
            assert!(track_checkpoint_window_close_key(&mut held, key, true, false));
            assert!(held.contains(key));
        }
    }
}
