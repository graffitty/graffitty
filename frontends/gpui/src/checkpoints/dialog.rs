//! The checkpoint dialog: what to save or restore on the left, the preview on
//! the right, and what is checked below. Phones stack the parts. It is its own
//! window on a desktop and a movable panel inside the workspace elsewhere.
use super::*;
use super::form::{Focus, Mode};
use crate::elastic::Elastic;
use crate::rename::{DeskText, chrome};
use crate::text_box::{TextBox, line, mouse};
use gpui::{EntityInputHandler, Role, SharedString, UTF16Selection, accesskit::Toggled};
use graffitty_workspace_core::{
    checkpoint_choice::{All, age},
    checkpoint_preview::Counts,
};

/// The dialog's full size, and how its own window draws it.
const SIZE: [f32; 2] = [980., 640.];
const WINDOW_SCALE: f32 = 0.8;
/// Narrower than this, the parts stack.
const WIDE: f32 = 620.;
/// Shorter than this, the left side scrolls as a whole.
const SHORT: f32 = 420.;
/// Stacked, the preview keeps this height and the lists give way. A panel too
/// short for that, as over an on-screen keyboard, puts them side by side.
const PREVIEW: f32 = 236.;
const STACKED: f32 = 530.;
/// Two and a half rows: the half says that a stacked list scrolls.
const LIST: f32 = 132.;

const DIM: u32 = 0x9aa9b9;
const ACCENT: u32 = 0xc6a0f6;
const EDGE: u32 = 0x515c6c;
const WELL: u32 = 0x1c2027;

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

/// Covers the whole dialog while the server list is open, so a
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

/// Fills `text`'s `%d`s in order.
fn fill(text: String, numbers: &[usize]) -> String {
    numbers.iter().fold(text, |text, n| text.replacen("%d", &n.to_string(), 1))
}

/// How the dialog arranges its parts, from its size.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Shape {
    /// The totals, the name and the buttons fit in one row.
    wide: bool,
    /// The lists beside the preview, this wide. None: above it.
    beside: Option<f32>,
    /// The lists scroll as one.
    short: bool,
}

impl Shape {
    /// For `size` points of content drawn at `scale`, with lists as wide as
    /// `sidebar` where there is room.
    fn of(size: Size<Pixels>, scale: f32, sidebar: f32) -> Self {
        let (width, height) = (f32::from(size.width) / scale, f32::from(size.height) / scale);
        let wide = width >= WIDE;
        let beside = if wide { Some(sidebar::fitted(sidebar, width)) } else { (height < STACKED).then_some(width * 0.42) };
        Self { wide, beside, short: beside.is_some() && (height < SHORT || !wide) }
    }
}

/// The "All sessions" box: checked, cleared, or a dash for some of them.
fn all_check(all: All) -> Div {
    match all {
        All::Some => div().size(px(16.)).flex_none().flex().items_center().justify_center().child(
            div().size(px(12.)).rounded(px(2.)).bg(rgb(ACCENT)).flex().items_center().justify_center()
                .child(div().w(px(8.)).h(px(2.)).bg(rgb(0x242830))),
        ),
        all => chrome::check(all == All::All),
    }
}

impl Desktop {
    /// The server list is open over the dialog.
    fn checkpoint_popup_open(&self) -> bool {
        self.checkpoints.form.as_ref().is_some_and(|form| form.expanded && !self.checkpoints.busy && form.machines.len() > 1)
    }

    fn close_checkpoint_popup(&mut self, cx: &mut Context<Self>) {
        if let Some(form) = &mut self.checkpoints.form {
            form.expanded = false;
        }
        cx.notify();
    }

    fn checkpoint_title(&self) -> String {
        self.label("Checkpoints")
    }

    pub(crate) fn checkpoint_overlay(&self) -> Option<Entity<CheckpointDialog>> {
        self.checkpoints.inline.clone().filter(|_| self.checkpoint_embedded())
    }

    /// The dialog inside this window, over a backdrop.
    fn checkpoint_frame(&self, viewport: Size<Pixels>, parts: &mut Parts, cx: &mut Context<Self>) -> Div {
        // A phone keeps full-size text; only a very low window shrinks it.
        // Little is left over a keyboard while a row is renamed: then one row is enough.
        let renaming = self.checkpoints.form.as_ref().is_some_and(|form| form.rename.is_some());
        let scale = chrome::fit_scale(viewport, [340., if renaming { 150. } else { 380. }]);
        let room = usable(viewport).size;
        let compact = f32::from(room.width) - 26. * scale < WIDE * scale || f32::from(room.height) < SHORT * scale;
        // A phone gives the dialog all its height, and its title's place to the modes.
        let size = size(px(SIZE[0]).min(room.width), if compact { room.height } else { px(SIZE[1]).min(room.height) });
        let head = if compact { 38. } else { 28. };
        let inner = gpui::size(size.width - px(26. * scale), size.height - px((26. + 8. + head) * scale));
        let modes = self.checkpoints.form.as_ref().filter(|_| compact).map(|form| self.checkpoint_modes(form, scale, cx));
        let drag = &self.checkpoints.drag;
        let (offset, centred) = (drag.offset, drag.centred.clone());
        chrome::backdrop()
            .occlude()
            .bg(rgba(0x00000060))
            .on_mouse_move(cx.listener(move |ui, e: &MouseMoveEvent, _, cx| {
                let drag = &mut ui.checkpoints.drag;
                let Some(grab) = drag.grab else { return };
                // A release outside the window ends the drag at the next move.
                if e.pressed_button != Some(MouseButton::Left) {
                    drag.grab = None;
                    return;
                }
                let wanted = e.position - grab;
                drag.offset = drag.centred.get().map_or(wanted, |centred| clamp_offset(wanted, centred, usable(viewport)));
                cx.notify();
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|ui, _, _, _| ui.checkpoints.drag.grab = None))
            .child(
                chrome::panel_scaled(scale)
                    .id("checkpoint-dialog")
                    .relative()
                    .left(offset.x)
                    .top(offset.y)
                    .w(size.width)
                    .h(size.height)
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .gap(px(8. * scale))
                    .child(
                        canvas(move |bounds, _, _| centred.set(Some(Bounds::new(bounds.origin - offset, bounds.size))), |_, _, _, _| {})
                            .absolute()
                            .inset_0(),
                    )
                    .child(self.checkpoint_title_bar(modes, scale, cx))
                    .child(self.checkpoint_body(inner, !compact, scale, parts, cx)),
            )
    }

    /// The title over a bar that moves the dialog, or `modes`; and an X.
    fn checkpoint_title_bar(&self, modes: Option<Stateful<Div>>, scale: f32, cx: &mut Context<Self>) -> AnyElement {
        let close = div()
            .id("close-checkpoints")
            .role(gpui::Role::Button)
            .aria_label(SharedString::from(self.label("Close")))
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
        if let Some(modes) = modes {
            return div().flex().flex_none().items_center().gap(px(8. * scale)).text_size(px(14. * scale))
                .child(modes.flex_1().min_w_0()).child(close.flex_none()).into_any_element();
        }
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
            .child(chrome::title(self.checkpoint_title()).text_size(px(15. * scale)))
            .child(div().absolute().right_0().top_0().child(close))
            .into_any_element()
    }

    /// Everything under the title, with the modes unless they are above it.
    fn checkpoint_body(&self, size: Size<Pixels>, modes: bool, scale: f32, parts: &mut Parts, cx: &mut Context<Self>) -> Div {
        let Some(form) = &self.checkpoints.form else { return div() };
        let shape = Shape::of(size, scale, self.checkpoints.sidebar.wanted());
        let body = div().flex_1().min_h_0().w_full().flex().flex_col().gap(px(12. * scale))
            .text_size(px(14. * scale)).line_height(px(20. * scale));
        // A phone's keyboard leaves room for the renamed row and nothing else.
        if shape.short && form.rename.is_some() {
            return body
                .child(self.checkpoint_history_list(form, scale, parts, cx).flex_1().min_h_0())
                .children(self.checkpoint_message(form));
        }
        let gap = px(10. * scale);
        let mut choices = div().flex().flex_col().gap(gap);
        if modes {
            choices = choices.child(self.checkpoint_modes(form, scale, cx).flex_none());
        }
        if form.machines.len() > 1 {
            choices = choices.child(self.checkpoint_servers(form, scale, cx).flex_none());
        }
        // `more`: what a list has above its rows. Stacked lists shrink to a row
        // before the preview gets smaller.
        let listed = |list: Div, more: f32| match shape {
            Shape { beside: None, .. } => list.flex_shrink(1.).min_h(px((56. + more) * scale)).max_h(px((LIST + more) * scale)),
            Shape { short: true, .. } => list.flex_none().max_h(px((LIST + more) * scale)),
            _ => list.flex_1().min_h_0(),
        };
        if form.mode == Mode::Restore {
            choices = choices
                .child(self.checkpoint_tags(form, scale, cx).flex_none())
                .child(listed(self.checkpoint_history_list(form, scale, parts, cx), 0.));
        }
        choices = choices.child(listed(self.checkpoint_session_list(form, scale, cx), 34.));
        // Its heading repeats what the lists highlight.
        let preview = self.checkpoint_preview_side(form, shape.wide && !shape.short, scale, cx);
        let middle = if let Some(width) = shape.beside {
            let choices = choices.w(px(width * scale)).flex_none();
            let choices = if shape.short {
                div().id("checkpoint-choices").flex_none().h_full().overflow_y_scroll().child(choices).into_any_element()
            } else {
                choices.h_full().into_any_element()
            };
            let room = f32::from(size.width) / scale;
            div().relative().flex().gap(px(sidebar::GAP * scale)).child(choices).child(preview.flex_1().min_w_0().h_full())
                .when(shape.wide, |d| d.child(self.checkpoint_divider(width, room, scale, cx)))
        } else {
            // The map measures its box, which a growing one only has once placed.
            choices.child(div().relative().flex_1().min_h(px(PREVIEW * scale)).child(preview.absolute().inset_0()))
        };
        body.child(middle.flex_1().min_h_0())
            .child(self.checkpoint_footer(form, shape, scale, parts, cx))
    }

    /// One part of a switch between two views.
    fn checkpoint_segment(&self, id: &'static str, text: &str, chosen: bool, scale: f32) -> Stateful<Div> {
        let text = SharedString::from(self.label(text));
        div()
            .id(id)
            .role(Role::Tab)
            .aria_label(text.clone())
            .aria_selected(chosen)
            .flex_1()
            .min_w_0()
            .h(px((32. * scale).max(26.)))
            .px(px(8. * scale))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(7. * scale))
            .cursor_pointer()
            .map(|d| {
                if chosen {
                    d.bg(rgb(0x424c5b)).text_color(rgb(0xfaf5ff))
                } else {
                    d.text_color(rgb(0xb9c3d0)).hover(|s| s.bg(rgb(0x2c323c)))
                }
            })
            .child(div().min_w_0().truncate().child(text))
    }

    fn checkpoint_modes(&self, form: &Form, scale: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        let modes = [("checkpoint-mode-save", "Save", Mode::Save), ("checkpoint-mode-restore", "Restore", Mode::Restore)];
        segments("checkpoint-modes", scale).children(modes.map(|(id, text, mode)| {
            self.checkpoint_segment(id, text, form.mode == mode, scale)
                .on_click(cx.listener(move |ui, _, _, cx| ui.turn_checkpoints(mode, cx)))
        }))
    }

    fn checkpoint_tags(&self, form: &Form, scale: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        let tags = [("checkpoint-tag-manual", "Manual"), ("checkpoint-tag-auto", "Auto")];
        segments("checkpoint-tags", scale).children(tags.into_iter().enumerate().map(|(tag, (id, text))| {
            self.checkpoint_segment(id, text, form.tag == tag, scale)
                .on_click(cx.listener(move |ui, _, _, cx| ui.select_checkpoint_tag(tag, cx)))
        }))
    }

    /// The server to save on or restore from, and the list it opens.
    fn checkpoint_servers(&self, form: &Form, scale: f32, cx: &mut Context<Self>) -> Div {
        let choosable = !self.checkpoints.busy;
        let current = form.machine().map(|machine| machine.label.clone()).unwrap_or_default();
        let open = self.checkpoint_popup_open();
        let button = chrome::button_face_scaled("checkpoint-machine", choosable, open, scale, None)
            .w_full()
            .h(px((36. * scale).max(28.)))
            .justify_between()
            .aria_label(SharedString::from(format!("{}: {current}", self.label("Server"))))
            .child(div().flex_1().min_w_0().truncate().child(current))
            .child(tab_menu::TabIcon::Chevron.element_sized(14. * scale))
            .when(choosable, |d| {
                d.on_click(cx.listener(|ui, _, _, cx| {
                    if let Some(form) = &mut ui.checkpoints.form {
                        form.expanded = !form.expanded;
                        cx.stop_propagation();
                    }
                    cx.notify();
                }))
            });
        let mut list = div()
            .id("checkpoint-machines")
            .w_full()
            .occlude()
            .p(px(4. * scale))
            .rounded(px(8. * scale))
            .border_1()
            .border_color(rgb(EDGE))
            .bg(rgb(0x242830))
            .shadow_md()
            .max_h(px(180. * scale))
            .overflow_y_scroll()
            .flex()
            .flex_col();
        for (i, machine) in form.machines.iter().enumerate().filter(|_| open) {
            list = list.child(
                row(("checkpoint-machine-choice", i), i == form.selected, true, scale)
                    .flex_none()
                    .child(div().min_w_0().truncate().child(machine.label.clone()))
                    .on_click(cx.listener(move |ui, _, _, cx| ui.select_checkpoint_machine(i, cx))),
            );
        }
        div().relative().child(button).when(open, |d| {
            d.child(
                div().absolute().left_0().right_0().top(gpui::relative(1.)).pt(px(4. * scale))
                    .child(gpui::deferred(list).with_priority(2)),
            )
        })
    }

    /// A list in a dark box with its scroll bar.
    fn checkpoint_well(&self, id: &'static str, rows: Vec<AnyElement>, scale: f32) -> Div {
        let list = self.lists.get(id, false);
        div().flex().flex_col().rounded(px(8. * scale)).bg(rgb(WELL)).overflow_hidden().child(
            div()
                .id(id)
                .role(Role::List)
                .min_h_0()
                .flex_1()
                .overflow_y_scroll()
                .elastic_y(&list)
                .p(px(4. * scale))
                .flex()
                .flex_col()
                .gap(px(2. * scale))
                .children(rows)
                .child(crate::elastic::bar(list.clone())),
        )
    }

    fn checkpoint_note(&self, text: &str, scale: f32) -> AnyElement {
        div().p(px(8. * scale)).text_color(rgb(DIM)).child(self.label(text)).into_any_element()
    }

    fn checkpoint_history_list(&self, form: &Form, scale: f32, parts: &mut Parts, cx: &mut Context<Self>) -> Div {
        let now = chrono::Utc::now().timestamp();
        let mut rows: Vec<AnyElement> = Vec::new();
        for (i, entry) in form.shown_entries().iter().enumerate() {
            let chosen = i == form.entry[form.tag];
            let ago = self.checkpoint_age(now - entry.saved_at);
            let (name, when) = match &entry.name {
                Some(name) => (name.clone(), Some(ago)),
                None => (ago, None),
            };
            let held = SharedString::from(self.checkpoint_counts(entry.counts));
            let row_name = SharedString::from(format!("{name}, {held}"));
            let rename = form.rename.as_ref().filter(|rename| rename.path == entry.path);
            let title = match rename {
                Some(rename) => {
                    // Also once a keyboard has taken its room.
                    self.lists.get("checkpoint-history", false).handle().scroll_to_item(i);
                    let age = when.clone().unwrap_or_else(|| name.clone());
                    self.checkpoint_rename_field(rename, age, scale, parts, cx).mb(px(4. * scale)).into_any_element()
                }
                None => div().flex().gap(px(8. * scale))
                    .child(div().flex_1().min_w_0().truncate().child(name))
                    .children(when.map(|when| div().flex_none().text_color(rgb(DIM)).child(when)))
                    .into_any_element(),
            };
            let pencil = (chosen && rename.is_none()).then(|| {
                let finger = cfg!(any(target_os = "ios", target_os = "android")) || self.touch.enabled;
                div()
                    .id("checkpoint-rename-button")
                    .role(Role::Button)
                    .aria_label(SharedString::from(self.label("Rename…")))
                    .flex_none()
                    .size(px(if finger { 44. } else { 28. } * scale))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(7. * scale))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(0x515c6c)))
                    .child(gpui::svg().path("square-pen.svg").size(px(15. * scale)).text_color(rgb(0xd8dde6)))
                    .on_click(cx.listener(move |ui, _, _, cx| {
                        cx.stop_propagation();
                        ui.rename_checkpoint(i, cx);
                    }))
            });
            rows.push(
                row(("checkpoint-entry", i), chosen, form.focus == Focus::History, scale)
                    .role(Role::ListItem)
                    .aria_label(row_name)
                    .aria_selected(chosen)
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(4. * scale))
                    .child(div().flex_1().min_w_0().child(title).child(counted(small(scale), &held)))
                    .children(pencil)
                    .on_click(cx.listener(move |ui, _, _, cx| ui.select_checkpoint_entry(i, cx)))
                    .relative()
                    .child(self.checkpoint_row_hold(i, cx))
                    // On a phone, also a finger that rested on the row.
                    .on_mouse_down(MouseButton::Right, cx.listener(move |ui, e: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        ui.open_checkpoint_menu(i, e.position, window, cx);
                    }))
                    .into_any_element(),
            );
        }
        if rows.is_empty() && form.failure.is_none() {
            rows.push(self.checkpoint_note(if form.history.is_some() { "No checkpoints" } else { "Loading checkpoint history…" }, scale));
        }
        self.checkpoint_well("checkpoint-history", rows, scale)
    }

    /// "All sessions" over the sessions, each with its check box.
    fn checkpoint_session_list(&self, form: &Form, scale: f32, cx: &mut Context<Self>) -> Div {
        let all = form.choice.all();
        let text = SharedString::from(self.label("All sessions"));
        let sessions = form.preview.as_ref().map_or(&[][..], |preview| &preview.sessions);
        let checked = sessions.iter().filter(|session| form.choice.has(&session.id)).count();
        let toggle = div()
            .id("checkpoint-all")
            .role(Role::CheckBox)
            .aria_label(text.clone())
            .aria_toggled(match all {
                All::All => Toggled::True,
                All::Some => Toggled::Mixed,
                All::None => Toggled::False,
            })
            .flex_none()
            .h(px((30. * scale).max(26.)))
            .px(px(12. * scale))
            .flex()
            .items_center()
            .gap(px(8. * scale))
            .rounded(px(7. * scale))
            .child(all_check(all))
            .child(div().flex_1().min_w_0().truncate().child(text))
            .when(!sessions.is_empty(), |d| {
                d.child(div().flex_none().text_color(rgb(DIM)).child(format!("{checked}/{}", sessions.len())))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(0x2c323c)))
                    .on_click(cx.listener(|ui, _, _, cx| ui.toggle_checkpoint_sessions(cx)))
            })
            .when(sessions.is_empty(), |d| d.opacity(0.5));
        let shown = self.checkpoints.preview.session().map(|session| session.id.as_str());
        let mut rows: Vec<AnyElement> = Vec::new();
        for (i, session) in sessions.iter().enumerate() {
            let chosen = shown == Some(session.id.as_str());
            let checked = form.choice.has(&session.id);
            let name = SharedString::from(if session.name.trim().is_empty() { session.id.clone() } else { session.name.clone() });
            let counts = session.counts();
            let id = session.id.clone();
            rows.push(
                row(("checkpoint-session", i), chosen, form.focus == Focus::Sessions, scale)
                    .role(Role::ListItem)
                    .aria_label(name.clone())
                    .aria_selected(chosen)
                    .flex_none()
                    .pl_0()
                    .flex()
                    .items_center()
                    .child(
                        // Larger than the drawn box, for a finger.
                        div()
                            .id(("checkpoint-session-check", i))
                            .role(Role::CheckBox)
                            .aria_label(name.clone())
                            .aria_toggled(if checked { Toggled::True } else { Toggled::False })
                            .flex_none()
                            .p(px(8. * scale))
                            .cursor_pointer()
                            .child(chrome::check(checked))
                            .on_click(cx.listener(move |ui, _, _, cx| {
                                cx.stop_propagation();
                                ui.toggle_checkpoint_session(&id, cx);
                            })),
                    )
                    .child(
                        div().flex_1().min_w_0().when(!checked, |d| d.opacity(0.55))
                            .child(div().truncate().child(name))
                            .child(counted(small(scale), &fill(
                                self.label("Tabs %d · Panes %d · Agents %d"),
                                &[counts.tabs, counts.panes, counts.agents],
                            ))),
                    )
                    .on_click(cx.listener(move |ui, _, _, cx| ui.show_checkpoint_session(i, cx)))
                    .into_any_element(),
            );
        }
        if rows.is_empty() {
            let note = if form.preview.is_some() { "No sessions" } else { "Loading preview…" };
            if form.failure.is_none() && (form.preview.is_some() || self.checkpoint_loading(form)) {
                rows.push(self.checkpoint_note(note, scale));
            }
        }
        let mut list = self.checkpoint_well("checkpoint-sessions", rows, scale);
        list = list.flex_1().min_h_0();
        div().flex().flex_col().gap(px(4. * scale)).child(toggle).child(list)
    }

    /// A preview is on its way, rather than having nothing to show.
    fn checkpoint_loading(&self, form: &Form) -> bool {
        form.preview.is_none()
            && form.failure.is_none()
            && (form.mode == Mode::Save || form.history.is_none() || form.shown_entry().is_some())
    }

    /// The preview, `headed` by the checkpoint's and the shown session's names.
    fn checkpoint_preview_side(&self, form: &Form, headed: bool, scale: f32, cx: &mut Context<Self>) -> Div {
        let session = self.checkpoints.preview.session().filter(|_| form.preview.is_some());
        let left_out = session.is_some_and(|session| !form.choice.has(&session.id));
        let entry = form.shown_entry().filter(|_| form.mode == Mode::Restore);
        let heading = entry.map(|entry| {
            entry.name.clone().unwrap_or_else(|| self.checkpoint_age(chrono::Utc::now().timestamp() - entry.saved_at))
        });
        let note = match form.failure {
            Some(failure) => Some(failure),
            None if self.checkpoint_loading(form) => Some("Loading preview…"),
            None if form.preview.is_none() => Some("No checkpoints"),
            None if session.is_none() => Some("No sessions"),
            None => None,
        };
        let side = div().id("checkpoint-preview").role(Role::Group).size_full().flex().flex_col().gap(px(8. * scale))
            .children(headed.then(|| {
                div().flex_none().h(px(20. * scale)).flex().gap(px(8. * scale))
                    .children(heading.map(|name| div().min_w_0().truncate().text_color(rgb(0xedf0f5)).child(name)))
                    .children(session.map(|session| div().min_w_0().truncate().text_color(rgb(DIM)).child(session.name.clone())))
            }))
            .child(match note {
                Some(note) => div()
                    .flex_1().min_h_0().rounded(px(8. * scale)).bg(rgb(WELL)).p(px(16. * scale))
                    .flex().items_center().justify_center().text_center().text_color(rgb(DIM))
                    .child(self.label(note)),
                None => div().flex_1().min_h_0().when(left_out, |d| d.opacity(0.45))
                    .child(self.checkpoint_preview(&self.checkpoints.preview, scale, cx)),
            });
        div().flex().flex_col().child(side)
    }

    /// What is checked, the name, and the buttons; or the question about
    /// sessions that are already open.
    fn checkpoint_footer(&self, form: &Form, shape: Shape, scale: f32, parts: &mut Parts, cx: &mut Context<Self>) -> Div {
        let busy = self.checkpoints.busy;
        let footer = div().flex_none().flex().flex_col().gap(px(8. * scale));
        let cancel = |ui: &Self| chrome::button_scaled("dismiss-checkpoints", ui.label("Cancel"), true, false, scale);
        if form.already.is_some() {
            return footer
                .child(div().whitespace_normal().child(self.label("Sessions from this checkpoint are already open.")))
                .child(
                    chrome::actions()
                        .child(cancel(self).on_click(cx.listener(|ui, _, _, cx| {
                            if let Some(form) = &mut ui.checkpoints.form {
                                form.already = None;
                            }
                            cx.notify();
                        })))
                        .child(
                            chrome::button_scaled("copy-checkpoint", self.label("Restore another copy"), true, false, scale)
                                .on_click(cx.listener(|ui, _, _, cx| ui.restore_checkpoint(false, cx))),
                        )
                        .child(
                            chrome::button_scaled("open-checkpoint-session", self.label("Open the existing session"), true, true, scale)
                                .on_click(cx.listener(|ui, _, _, cx| ui.open_restored_copy(cx))),
                        ),
                );
        }
        let counts = form.preview.as_ref().map(|_| self.checkpoint_counts(form.counts())).unwrap_or_default();
        let ready = !busy && (form.failure.is_some() || form.ready());
        let (id, caption) = match (form.mode, busy) {
            (Mode::Save, true) => ("save-checkpoint", "Saving…"),
            (Mode::Save, false) => ("save-checkpoint", "Save"),
            (Mode::Restore, true) => ("restore-checkpoint", "Restoring…"),
            (Mode::Restore, false) => ("restore-checkpoint", "Restore"),
        };
        let caption = if form.failure.is_some() && !busy { "Retry" } else { caption };
        let submit = chrome::button_scaled(id, self.label(caption), ready, ready, scale)
            .when(ready, |b| b.on_click(cx.listener(|ui, _, _, cx| ui.submit_checkpoints(cx))));
        let buttons = chrome::actions().flex_none()
            .child(cancel(self).on_click(cx.listener(|ui, _, _, cx| ui.close_checkpoints(cx))))
            .child(submit);
        let totals = div().id("checkpoint-counts").role(Role::Label).aria_label(SharedString::from(counts.clone()))
            .min_w_0().text_color(rgb(DIM)).child(counted(div(), &counts));
        let name = (form.mode == Mode::Save).then(|| self.checkpoint_name(form, scale, parts, cx));
        let footer = footer.children(self.checkpoint_message(form));
        if shape.wide {
            footer.child(
                div().flex().items_center().gap(px(12. * scale))
                    .child(totals.flex_1())
                    .children(name.map(|name| name.w(px(280. * scale)).flex_none()))
                    .child(buttons),
            )
        } else {
            footer.child(totals).children(name.map(|name| name.w_full())).child(buttons)
        }
    }

    /// Why the last action did not work.
    fn checkpoint_message(&self, form: &Form) -> Option<Stateful<Div>> {
        let message = self.label(form.message?);
        Some(div().id("checkpoint-message").flex_none().whitespace_normal().text_color(rgb(0xed8796)).child(message))
    }

    fn checkpoint_name(&self, form: &Form, scale: f32, parts: &mut Parts, cx: &mut Context<Self>) -> Stateful<Div> {
        let edited = form.focus == Focus::Name && !self.checkpoints.busy;
        let hint = self.label("Name (optional)");
        self.checkpoint_text("checkpoint-name", hint.clone(), hint, &form.name, edited, scale, parts, cx)
            // A phone focuses on a tap, so a scroll over the box does not.
            .on_click(cx.listener(|ui, _, _, cx| {
                ui.checkpoints.focus_name();
                cx.notify();
            }))
    }

    /// A one-line text box, with the keyboard while it is `edited`.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn checkpoint_text(
        &self,
        id: &'static str,
        name: String,
        hint: String,
        text: &TextBox,
        edited: bool,
        scale: f32,
        parts: &mut Parts,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (drawn, hit) = line(&text.text, Some(hint), edited.then(|| (text, text.field())));
        let bounds = parts.name.clone();
        let field = div()
            .id(id)
            .role(Role::TextInput)
            .aria_label(SharedString::from(name))
            .relative()
            .h(px((42. * scale).max(32.)))
            .px(px(10. * scale))
            .flex()
            .items_center()
            .rounded(px(10. * scale))
            .border_1()
            .border_color(rgb(if edited { ACCENT } else { EDGE }))
            .bg(rgb(WELL))
            .cursor_text()
            .child(canvas(move |at, _, _| bounds.set(at), |_, _, _, _| {}).absolute().inset_0())
            .child(drawn)
            .children(edited.then(|| parts.input.take()).flatten());
        mouse(field, DeskText::Checkpoint, edited.then_some(text), false, hit, cx)
    }

    fn checkpoint_counts(&self, counts: Counts) -> String {
        fill(self.label("Sessions %d · Tabs %d · Panes %d · Agents %d"), &[counts.sessions, counts.tabs, counts.panes, counts.agents])
    }

    fn checkpoint_age(&self, seconds: i64) -> String {
        self.label("%s ago").replacen("%s", &age(seconds), 1)
    }
}

/// Counts such as "Tabs 5 · Panes 9" on as many lines as they need. A line
/// ends between two counts, never inside one.
fn counted(line: Div, counts: &str) -> Div {
    let last = counts.matches(" · ").count();
    line.flex().flex_wrap().children(counts.split(" · ").enumerate().map(|(i, count)| {
        div().flex_none().whitespace_nowrap().child(if i < last { format!("{count} ·\u{a0}") } else { count.to_owned() })
    }))
}

/// The track two [`Desktop::checkpoint_segment`]s sit in.
fn segments(id: &'static str, scale: f32) -> Stateful<Div> {
    div().id(id).role(Role::TabList).flex().gap(px(2. * scale)).p(px(3. * scale)).rounded(px(9. * scale)).bg(rgb(WELL))
}

fn small(scale: f32) -> Div {
    div().text_size(px((12. * scale).max(10.5))).line_height(px(17. * scale)).text_color(rgb(DIM))
}

/// A list row. The chosen one has an accent edge while its list has the keyboard.
fn row(id: impl Into<ElementId>, chosen: bool, focused: bool, scale: f32) -> Stateful<Div> {
    div()
        .id(id)
        .py(px(5. * scale))
        .px(px(8. * scale))
        .rounded(px(6. * scale))
        .border_1()
        .border_color(gpui::transparent_black())
        .cursor_pointer()
        .map(|d| match (chosen, focused) {
            (true, true) => d.bg(rgb(0x38264f)).border_color(rgb(ACCENT)).text_color(rgb(0xfaf5ff)),
            (true, false) => d.bg(rgb(0x343b46)),
            _ => d.hover(|s| s.bg(rgb(0x2c323c))),
        })
}

/// What the view that shows the dialog adds to it: the input handler for the
/// name, and where the name was drawn.
pub(super) struct Parts {
    input: Option<AnyElement>,
    name: Rc<std::cell::Cell<Bounds<Pixels>>>,
}

/// The dialog as its own window's root, or as a panel inside the workspace.
/// The workspace owns its state; this view has the keyboard.
pub(crate) struct CheckpointDialog {
    owner: WeakEntity<Desktop>,
    focus: FocusHandle,
    pub(super) windowed: bool,
    pub(super) pace: super::pacing::Pace,
    name: Rc<std::cell::Cell<Bounds<Pixels>>>,
    /// A row takes a new name: a phone shows its keyboard for it.
    renaming: bool,
    _watch: Vec<gpui::Subscription>,
}

impl CheckpointDialog {
    fn new(owner: &Entity<Desktop>, windowed: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut watch = vec![cx.observe(owner, |view, _, cx| view.workspace_changed(cx))];
        if windowed {
            // Its render reads the workspace, which would redraw it with every terminal.
            window.redraw_only_on_request(owner.entity_id());
            watch.push(cx.observe_release_in(owner, window, |_, _, window, _| window.remove_window()));
        }
        Self { owner: owner.downgrade(), focus: cx.focus_handle(), windowed, pace: Default::default(), name: Rc::default(), renaming: false, _watch: watch }
    }

    /// The workspace, while its dialog is open here.
    fn open_owner(&self, window: &Window, cx: &App) -> Option<Entity<Desktop>> {
        let owner = self.owner.upgrade()?;
        let state = &owner.read(cx).checkpoints;
        let here = !self.windowed || state.window.is_some_and(|handle| handle.window_id() == window.window_handle().window_id());
        (state.is_open() && here).then_some(owner)
    }

    fn key(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        self.pace.use_now();
        let _ = self.owner.update(cx, |ui, cx| {
            if ui.checkpoints.is_open() {
                ui.checkpoint_key(&e.keystroke, e.is_held, window, cx);
                crate::palette::track_palette_close_key(&mut ui.held, &e.keystroke.key, ui.checkpoints.is_open());
            }
        });
    }

    /// Runs `edit` on the name while it is being typed.
    fn typed<R>(&self, cx: &mut Context<Self>, edit: impl FnOnce(&mut TextBox) -> R) -> Option<R> {
        self.pace.use_now();
        self.owner
            .update(cx, |ui, cx| {
                cx.notify();
                let form = ui.checkpoints.form.as_mut()?;
                let done = edit(form.typing_mut()?);
                form.message = None;
                Some(done)
            })
            .ok()
            .flatten()
    }

    fn typing<'a>(&self, cx: &'a App) -> Option<&'a TextBox> {
        self.owner.upgrade()?.read(cx).checkpoints.form.as_ref()?.typing()
    }
}

impl Render for CheckpointDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = div().id("checkpoint-window").size_full().track_focus(&self.focus).on_key_down(cx.listener(|view, e, window, cx| view.key(e, window, cx)));
        let Some(owner) = self.open_owner(window, cx) else {
            if self.windowed {
                window.remove_window();
            }
            return root;
        };
        let renaming = owner.read(cx).checkpoints.form.as_ref()
            .is_some_and(|form| form.rename.as_ref().is_some_and(|rename| !rename.sending));
        if std::mem::replace(&mut self.renaming, renaming) != renaming && cfg!(any(target_os = "ios", target_os = "android")) {
            window.set_soft_keyboard_visible(renaming);
        }
        self.pace.draw();
        let (focus, view) = (self.focus.clone(), cx.entity());
        let input = canvas(|_, _, _| (), move |bounds, _, window, cx| {
            window.handle_input(&focus, ElementInputHandler::new(bounds, view), cx)
        });
        let watcher = cx.weak_entity();
        let watch = canvas(|_, _, _| (), move |_, _, window, cx| {
            let _ = watcher.update(cx, |view, _| view.pace.listen(window));
        });
        let mut parts = Parts { input: Some(input.absolute().inset_0().into_any_element()), name: self.name.clone() };
        let viewport = window.viewport_size();
        let windowed = self.windowed;
        let (content, popup, menu, raise, title) = owner.update(cx, |ui, cx| {
            let content = if windowed {
                ui.yield_to_checkpoint_map(cx);
                let size = size(viewport.width - px(28.), viewport.height - px(28.));
                ui.checkpoint_body(size, true, WINDOW_SCALE, &mut parts, cx)
            } else {
                ui.checkpoint_frame(viewport, &mut parts, cx)
            };
            (content, ui.checkpoint_popup_open(), ui.checkpoint_menu(cx), std::mem::take(&mut ui.checkpoints.raise), ui.checkpoint_title())
        });
        if windowed {
            window.set_window_title(&title);
            // Chosen again while this window sits behind the main one.
            if raise {
                let focus = self.focus.clone();
                window.defer(cx, move |window, cx| {
                    window.activate_window();
                    focus.focus(window, cx);
                });
            }
        }
        let close = self.owner.clone();
        root.map(|d| if windowed { d.flex().flex_col().bg(rgb(0x242830)).p(px(14.)) } else { d.absolute().inset_0() })
            .text_color(rgb(0xd8dde6))
            .child(watch.absolute().size_0())
            .child(content)
            .children(menu)
            .when(popup, |d| {
                d.child(popup_dismiss_layer(move |_, _, cx| {
                    let _ = close.update(cx, |ui, cx| ui.close_checkpoint_popup(cx));
                }))
            })
    }
}

/// Typing in the name to save, or in a renamed row.
impl EntityInputHandler for CheckpointDialog {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    fn native_text_field(&self, _: Bounds<Pixels>, _: &Window, cx: &App) -> Option<gpui::NativeTextField> {
        let owner = self.owner.upgrade()?;
        let ui = owner.read(cx);
        let id = match &ui.checkpoints.form.as_ref()?.rename {
            Some(rename) => format!("checkpoint-rename-{}", rename.path),
            None => "checkpoint-name".into(),
        };
        Some(self.typing(cx)?.native(id, self.name.get(), gpui::TextInputKind::Text, false, ui.label("Name (optional)")))
    }

    #[cfg(any(target_os = "ios", target_os = "android"))]
    fn set_selected_text_range(&mut self, range: std::ops::Range<usize>, _: &mut Window, cx: &mut Context<Self>) {
        self.typed(cx, |name| name.select_units(range));
    }

    fn text_for_range(
        &mut self,
        range: std::ops::Range<usize>,
        adjusted: &mut Option<std::ops::Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<String> {
        Some(crate::mobile_form::text_for_range(self.typing(cx)?, range, adjusted))
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, cx: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(crate::mobile_form::selection(self.typing(cx)?))
    }

    fn marked_text_range(&self, _: &mut Window, cx: &mut Context<Self>) -> Option<std::ops::Range<usize>> {
        self.typing(cx)?.utf16_marked()
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.typed(cx, |name| name.marked = None);
    }

    fn replace_text_in_range(&mut self, range: Option<std::ops::Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        self.typed(cx, |name| name.commit(range, text));
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<std::ops::Range<usize>>,
        text: &str,
        selected: Option<std::ops::Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.typed(cx, |name| name.mark(range, text, selected));
    }

    fn bounds_for_range(&mut self, _: std::ops::Range<usize>, bounds: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        let drawn = self.name.get();
        Some(if drawn.is_empty() { bounds } else { drawn })
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}

impl Desktop {
    pub(crate) fn checkpoint_embedded(&self) -> bool {
        self.checkpoints.is_open()
            && (cfg!(any(target_os = "ios", target_os = "android")) || self.checkpoints.embedded || self.touch.enabled)
    }

    /// Shows the open dialog, as a panel or a window, and puts the panel away
    /// with a closed one.
    pub(crate) fn sync_checkpoint_window(&mut self, parent: &mut Window, cx: &mut Context<Self>) {
        if !self.checkpoint_embedded() {
            // The keyboard returns to the workspace from the closed panel.
            if let Some(panel) = self.checkpoints.inline.take()
                && panel.read(cx).focus.is_focused(parent)
            {
                self.focus.focus(parent, cx);
            }
        } else if self.checkpoints.inline.is_none() {
            let owner = cx.entity();
            let panel = cx.new(|cx| CheckpointDialog::new(&owner, false, parent, cx));
            let focus = panel.read(cx).focus.clone();
            self.checkpoints.inline = Some(panel);
            focus.focus(parent, cx);
        }
        if !self.checkpoints.is_open() || self.checkpoint_embedded() || self.checkpoints.opening || self.checkpoints.window.is_some() {
            return;
        }
        self.checkpoints.opening = true;
        let owner = cx.weak_entity();
        let display = parent.display(cx);
        let [width, height] = SIZE;
        let room = display.as_ref().map_or(size(px(width), px(height)), |display| display.bounds().size);
        let size = size(px(width).min(room.width - px(40.)), px(height).min(room.height - px(120.)));
        let bounds = Bounds::centered(display.map(|d| d.id()), size, cx);
        let title = self.checkpoint_title();
        cx.defer(move |cx| {
            let Some(entity) = owner.upgrade() else { return };
            entity.update(cx, |ui, _| ui.checkpoints.opening = false);
            if !entity.read(cx).checkpoints.is_open() {
                return;
            }
            let options = WindowOptions {
                #[cfg(target_os = "linux")]
                app_id: Some(crate::DESKTOP_APP_ID.into()),
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(gpui::size(px(420.), px(420.))),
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
                crate::dock::keep_dialog_size(window);
                // GPUI draws the first frame inside open_window, before it returns.
                watched.update(cx, |ui, _| {
                    ui.checkpoints.window = window.window_handle().downcast::<CheckpointDialog>()
                });
                window.on_window_should_close(cx, move |window, cx| {
                    // A replaced window closing must not close its successor.
                    let id = window.window_handle().window_id();
                    let _ = owner.update(cx, |ui, cx| {
                        if ui.checkpoints.window.is_some_and(|handle| handle.window_id() == id) {
                            ui.close_checkpoints(cx);
                        }
                    });
                    true
                });
                cx.new(|cx| {
                    let dialog = CheckpointDialog::new(&watched, true, window, cx);
                    dialog.focus.focus(window, cx);
                    dialog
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
mod tests {
    use super::{Shape, clamp_offset, fill, usable};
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
    fn phones_stack_the_dialog_unless_it_is_too_short_for_the_preview() {
        let shape = |w: f32, h: f32, scale| Shape::of(size(px(w), px(h)), scale, 300.);
        assert_eq!(shape(952., 612., 0.8), Shape { wide: true, beside: Some(300.), short: false });
        assert_eq!(shape(340., 680., 1.), Shape { wide: false, beside: None, short: false });
        // Landscape, then a keyboard under the name.
        assert_eq!(shape(750., 270., 1.), Shape { wide: true, beside: Some(300.), short: true });
        assert_eq!(shape(350., 380., 1.), Shape { wide: false, beside: Some(147.), short: true });
    }

    #[test]
    fn counts_fill_in_order() {
        assert_eq!(fill("Tabs %d · Panes %d · Agents %d".into(), &[5, 9, 3]), "Tabs 5 · Panes 9 · Agents 3");
    }
}
