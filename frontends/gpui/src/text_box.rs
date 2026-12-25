//! The text box dialogs, Settings, server forms and the queue share.
//!
//! - [`TextBox`] holds the text, its undo history, its limits and its menu.
//! - [`mouse`] makes a drawn box take clicks, drags and the right-click menu.
//! - [`line`] and [`lines`] draw a box of one or several lines.
//!
//! A view implements [`TextHost`] to say which box a click belongs to. Phones
//! lay the system's own field over a one-line box, so [`mouse`] skips them.
use crate::address_field::{Field, History, KeyEdit, caret_key, typed};
use crate::browser::{FieldLine, line_with};
use crate::{context_menu, language, rename::chrome};
use gpui::{prelude::*, *};
use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;

/// An editing menu's rows.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum MenuAction {
    Cut,
    Copy,
    Paste,
    SelectAll,
    Clear,
    Undo,
    Redo,
}

pub(crate) const MENU: [Option<(MenuAction, &str)>; 9] = [
    Some((MenuAction::Cut, "Cut")),
    Some((MenuAction::Copy, "Copy")),
    Some((MenuAction::Paste, "Paste")),
    None,
    Some((MenuAction::SelectAll, "Select All")),
    Some((MenuAction::Clear, "Clear")),
    None,
    Some((MenuAction::Undo, "Undo")),
    Some((MenuAction::Redo, "Redo")),
];

/// What a box takes besides one line of any text.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub(crate) struct Limits {
    pub characters: Option<usize>,
    pub digits: bool,
    /// Line breaks stay.
    pub lines: bool,
}

#[derive(Clone, Default)]
pub(crate) struct TextBox {
    field: Field,
    history: History,
    pub limits: Limits,
    /// The open in-app menu's corner.
    menu: Option<Point<Pixels>>,
    /// A press began here and its button is still down.
    selecting: bool,
    /// Where [`line`] scrolled to.
    scroll: Rc<Cell<f32>>,
    /// Where [`lines`] scrolled to, and the caret it last brought into view.
    list: ScrollHandle,
    followed: Rc<Cell<Option<usize>>>,
    /// The text as [`lines`] last drew it: Up, Down, Home and End need it.
    layout: Rc<RefCell<Option<TextLayout>>>,
}

impl std::ops::Deref for TextBox {
    type Target = Field;
    fn deref(&self) -> &Field {
        &self.field
    }
}

impl std::ops::DerefMut for TextBox {
    fn deref_mut(&mut self) -> &mut Field {
        &mut self.field
    }
}

impl TextBox {
    pub fn new(text: String) -> Self {
        Self { field: Field::new(text), ..Self::default() }
    }

    pub fn limited(limits: Limits) -> Self {
        Self { limits, ..Self::default() }
    }

    pub fn field(&self) -> &Field {
        &self.field
    }

    /// Shows another text, all selected, and returns the old one. The new
    /// text starts its own history.
    pub fn swap(&mut self, text: String) -> String {
        let limits = self.limits;
        let old = std::mem::replace(self, Self { limits, ..Self::new(text) });
        self.field.anchor = 0;
        old.field.text
    }

    /// Shows another text, the caret after it, with its own history.
    pub fn set(&mut self, text: String) {
        self.swap(text);
        self.field.anchor = self.field.caret;
    }

    /// Overwrites the text and its history in memory: for passwords.
    pub fn wipe(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.field.text);
        self.history.wipe();
        self.field = Field::default();
    }

    /// One undoable edit.
    fn edit<R>(&mut self, edit: impl FnOnce(&mut Field) -> R) -> R {
        let before = self.field.clone();
        let result = edit(&mut self.field);
        self.history.record(&before, &self.field);
        result
    }

    /// The part of `text` that fits in place of the selection.
    fn accepted(&self, text: &str) -> String {
        let taken = self.field.text.chars().count() - self.field.selected_text().chars().count();
        let room = self.limits.characters.map_or(usize::MAX, |most| most.saturating_sub(taken));
        text.replace("\r\n", "\n")
            .chars()
            .filter(|c| (self.limits.lines && matches!(c, '\n' | '\t')) || !c.is_control())
            .filter(|c| !self.limits.digits || c.is_ascii_digit())
            .take(room)
            .collect()
    }

    /// Typed or pasted text in place of the selection. Text of which nothing
    /// fits changes nothing.
    pub fn insert(&mut self, text: &str) {
        let accepted = self.accepted(text);
        if accepted.is_empty() && !text.is_empty() {
            self.field.marked = None;
            return;
        }
        self.edit(|field| replace(field, &accepted));
    }

    /// Text an input method commits.
    pub fn commit(&mut self, range: Option<Range<usize>>, text: &str) {
        let before = self.field.clone();
        self.field.target(range);
        let accepted = self.accepted(text);
        if !accepted.is_empty() || text.is_empty() || before.marked.is_some() {
            replace(&mut self.field, &accepted);
        } else {
            (self.field.anchor, self.field.caret) = (before.anchor, before.caret);
        }
        self.history.record(&before, &self.field);
    }

    /// An input method's composition: the edit is undone as one.
    pub fn mark(&mut self, range: Option<Range<usize>>, text: &str, selected: Option<Range<usize>>) {
        self.edit(|field| field.mark(range, text, selected));
    }

    /// The text as [`lines`] last drew it.
    pub fn layout(&self) -> Option<TextLayout> {
        self.layout.borrow().clone()
    }

    pub fn menu_open(&self) -> bool {
        self.menu.is_some()
    }

    /// Closes the menu. The key that did so does nothing else.
    pub fn close_menu(&mut self) -> bool {
        self.menu.take().is_some()
    }

    /// The editing keys. A `secret` text is never copied, and its words are
    /// not told apart. False: not a key a text box takes.
    pub fn key(&mut self, k: &Keystroke, secret: bool, cx: &mut App) -> bool {
        let mac = cfg!(any(target_os = "macos", target_os = "ios"));
        if self.limits.lines && (self.delete_to_row_edge(k, mac) || self.line_key(k, mac)) {
            return true;
        }
        match self.press_key(k, secret, mac) {
            KeyEdit::Unhandled => return false,
            KeyEdit::Done => {}
            KeyEdit::Copy(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            KeyEdit::Paste => self.paste(cx),
        }
        true
    }

    fn press_key(&mut self, k: &Keystroke, secret: bool, mac: bool) -> KeyEdit {
        let mut k = k.clone();
        if secret {
            let command = if mac { k.modifiers.platform } else { k.modifiers.control };
            if command && matches!(k.key.as_str(), "c" | "x") {
                return KeyEdit::Done;
            }
            let word = if mac { k.modifiers.alt } else { k.modifiers.control };
            if word && !(mac && command) {
                match k.key.as_str() {
                    "left" | "right" => {
                        k.key = if k.key == "left" { "home" } else { "end" }.into();
                        k.modifiers.alt = false;
                        k.modifiers.control = false;
                    }
                    "backspace" | "delete" => {
                        self.edit(|field| field.delete_to_edge(k.key == "delete"));
                        return KeyEdit::Done;
                    }
                    _ => {}
                }
            }
        }
        match caret_key(&mut self.field, &mut self.history, &k, mac) {
            KeyEdit::Unhandled => match typed(&k) {
                Some(text) => {
                    self.insert(text);
                    KeyEdit::Done
                }
                None => KeyEdit::Unhandled,
            },
            done => done,
        }
    }

    fn paste(&mut self, cx: &mut App) {
        if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
            self.insert(&text);
        }
    }

    /// Command+Backspace or Delete in a box of several lines: the selection,
    /// else to the row's edge. At the edge it joins the lines.
    fn delete_to_row_edge(&mut self, k: &Keystroke, mac: bool) -> bool {
        let forward = k.key == "delete";
        if !mac || !k.modifiers.platform || !(forward || k.key == "backspace") {
            return false;
        }
        let edge = self.row_edge(forward);
        self.edit(|field| {
            if field.selection().is_empty() && edge != field.caret {
                field.anchor = field.text.floor_char_boundary(edge.min(field.text.len()));
            }
            field.delete(forward);
        });
        true
    }

    /// Up, Down, Home and End in a box of several lines.
    fn line_key(&mut self, k: &Keystroke, mac: bool) -> bool {
        let command = if mac { k.modifiers.platform } else { k.modifiers.control };
        let to = match k.key.as_str() {
            "up" if command => 0,
            "down" if command => self.field.text.len(),
            "up" | "down" => {
                let down = k.key == "down";
                self.beside(|at, layout| point(at.x, at.y + layout.line_height() * if down { 1.5 } else { -0.5 }))
                    .unwrap_or_else(|| row_beside(&self.field.text, self.field.caret, down))
            }
            "home" | "end" if !command => self.row_edge(k.key == "end"),
            "left" | "right" if mac && command => self.row_edge(k.key == "right"),
            "a" | "e" if mac && k.modifiers.control && !command && !k.modifiers.alt => self.row_edge(k.key == "e"),
            _ => return false,
        };
        self.field.marked = None;
        self.field.caret = self.field.text.floor_char_boundary(to.min(self.field.text.len()));
        if !k.modifiers.shift {
            self.field.anchor = self.field.caret;
        }
        true
    }

    fn row_edge(&self, end: bool) -> usize {
        self.beside(|at, layout| {
            let bounds = layout.bounds();
            point(if end { bounds.right() + px(1.) } else { bounds.left() }, at.y + layout.line_height() / 2.)
        })
        .unwrap_or_else(|| {
            let (text, caret) = (&self.field.text, self.field.caret);
            if end { text[caret..].find('\n').map_or(text.len(), |i| caret + i) } else { text[..caret].rfind('\n').map_or(0, |i| i + 1) }
        })
    }

    /// The byte at a point named from the caret's, in the drawn text.
    fn beside(&self, target: impl Fn(Point<Pixels>, &TextLayout) -> Point<Pixels>) -> Option<usize> {
        let layout = self.layout.borrow();
        let layout = layout.as_ref().filter(|layout| layout.text() == self.field.text)?;
        let to = target(layout.position_for_index(self.field.caret)?, layout);
        if to.y > layout.bounds().bottom() {
            return Some(self.field.text.len());
        }
        Some(layout.index_for_position(to).unwrap_or_else(|i| i))
    }

    /// Whether the menu row can act on a `secret` or plain text.
    fn offers(&self, action: MenuAction, secret: bool) -> bool {
        match action {
            MenuAction::Cut | MenuAction::Copy => !secret && !self.field.selection().is_empty(),
            MenuAction::SelectAll | MenuAction::Clear => !self.field.text.is_empty(),
            MenuAction::Undo => self.history.can_undo(),
            MenuAction::Redo => self.history.can_redo(),
            MenuAction::Paste => true,
        }
    }

    fn act(&mut self, action: MenuAction, cx: &mut App) {
        match action {
            MenuAction::Cut | MenuAction::Copy => {
                let text = self.field.selected_text().to_owned();
                if action == MenuAction::Cut {
                    self.insert("");
                }
                if !text.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            }
            MenuAction::Paste => self.paste(cx),
            MenuAction::SelectAll => self.field.select_all(),
            MenuAction::Clear => self.edit(|field| {
                field.select_all();
                field.insert("");
            }),
            MenuAction::Undo | MenuAction::Redo => self.history.step(&mut self.field, action == MenuAction::Redo),
        }
    }
}

/// Replaces the selection, line breaks included.
fn replace(field: &mut Field, text: &str) {
    let range = field.selection();
    field.marked = None;
    field.text.replace_range(range.clone(), text);
    field.caret = range.start + text.len();
    field.anchor = field.caret;
}

/// The byte one line up or down at the same column, before the first draw.
fn row_beside(text: &str, caret: usize, down: bool) -> usize {
    let start = text[..caret].rfind('\n').map_or(0, |i| i + 1);
    let column = text[start..caret].chars().count();
    let row = if down {
        match text[caret..].find('\n') {
            Some(i) => caret + i + 1,
            None => return text.len(),
        }
    } else if start == 0 {
        return 0;
    } else {
        text[..start - 1].rfind('\n').map_or(0, |i| i + 1)
    };
    let line = text[row..].split('\n').next().unwrap_or_default();
    row + line.char_indices().nth(column).map_or(line.len(), |(i, _)| i)
}

/// A view with [`TextBox`]es.
pub(crate) trait TextHost: Sized + 'static {
    /// Names one box.
    type Text: Clone + 'static;
    fn text_box(&mut self, text: &Self::Text) -> Option<&mut TextBox>;
    /// A press on the box: it takes the keyboard. False when it cannot be
    /// edited now.
    fn focus_text(&mut self, text: &Self::Text, window: &mut Window, cx: &mut Context<Self>) -> bool;
    /// The menu changed the text from `before`.
    fn text_edited(&mut self, _text: &Self::Text, _before: TextBox, _cx: &mut Context<Self>) {}
}

/// Finds the byte of the field a point in the window is over.
pub(crate) type Hit = Rc<dyn Fn(Point<Pixels>, &Window) -> usize>;

/// Clicks place the caret, select a word or everything; a drag selects; a
/// right click opens the menu. `text_box` is the box when it is being edited.
pub(crate) fn mouse<V: TextHost>(
    element: Stateful<Div>,
    text: V::Text,
    text_box: Option<&TextBox>,
    secret: bool,
    hit: Hit,
    cx: &mut Context<V>,
) -> Stateful<Div> {
    if cfg!(any(target_os = "ios", target_os = "android")) {
        return element;
    }
    pointer(element, text, text_box, secret, hit, cx)
}

/// [`mouse`], also for the taps on a phone's box of several lines, which has
/// no system field over it.
pub(crate) fn pointer<V: TextHost>(
    element: Stateful<Div>,
    text: V::Text,
    text_box: Option<&TextBox>,
    secret: bool,
    hit: Hit,
    cx: &mut Context<V>,
) -> Stateful<Div> {
    let (left, left_hit) = (text.clone(), hit.clone());
    let (right, right_hit) = (text.clone(), hit.clone());
    element
        .on_mouse_down(MouseButton::Left, cx.listener(move |ui, e: &MouseDownEvent, window, cx| {
            let index = left_hit(e.position, window);
            if ui.focus_text(&left, window, cx) && let Some(b) = ui.text_box(&left) {
                b.menu = None;
                // A hidden password does not show where its words end.
                b.field.press(index, if secret && e.click_count == 2 { 3 } else { e.click_count }, e.modifiers.shift);
                b.selecting = e.click_count < 2;
            }
            cx.notify();
        }))
        .on_mouse_down(MouseButton::Right, cx.listener(move |ui, e: &MouseDownEvent, window, cx| {
            let index = right_hit(e.position, window);
            if ui.focus_text(&right, window, cx) {
                open_menu(ui, &right, index, secret, e.position, window, cx);
            }
            cx.stop_propagation();
            cx.notify();
        }))
        .when(text_box.is_some_and(|b| b.selecting), |element| {
            // The drag follows the pointer anywhere in the window.
            let ui = cx.weak_entity();
            let text = text.clone();
            element.child(
                canvas(|_, _, _| (), move |_, _, window, _| {
                    let (moved, at) = (ui.clone(), text.clone());
                    window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                        if phase == DispatchPhase::Capture {
                            let index = hit(e.position, window);
                            let _ = moved.update(cx, |ui, cx| {
                                if let Some(b) = ui.text_box(&at) {
                                    if e.pressed_button == Some(MouseButton::Left) {
                                        b.field.drag_to(index);
                                    } else {
                                        b.selecting = false;
                                    }
                                    cx.notify();
                                }
                            });
                        }
                    });
                    window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture && e.button == MouseButton::Left {
                            let _ = ui.update(cx, |ui, cx| {
                                if let Some(b) = ui.text_box(&text) {
                                    b.selecting = false;
                                }
                                cx.notify();
                            });
                        }
                    });
                })
                .absolute()
                .size_0(),
            )
        })
        .children(text_box.and_then(|b| menu(b, text, secret, cx)))
}

fn label(text: &str, cx: &App) -> String {
    use graffitty_client_core::localization;
    let locale = localization::effective(None, &cx.global::<language::Preference>().0);
    localization::text(locale, text).into_owned()
}

/// The menu acts on the selection; without one the caret moves to the press.
fn open_menu<V: TextHost>(
    ui: &mut V,
    text: &V::Text,
    index: usize,
    secret: bool,
    at: Point<Pixels>,
    window: &mut Window,
    cx: &mut Context<V>,
) {
    let Some(b) = ui.text_box(text) else { return };
    b.selecting = false;
    if b.field.selection().is_empty() {
        b.field.press(index, 1, false);
    }
    let items = MENU
        .iter()
        .map(|row| match row {
            None => PopupMenuItem::Separator,
            Some((action, name)) => context_menu::action(*action as usize, label(name, cx), b.offers(*action, secret)),
        })
        .collect();
    let chosen = if cx.has_global::<context_menu::InAppMenus>() { None } else { window.popup_native_menu(at, items) };
    let Some(chosen) = chosen else {
        b.menu = Some(at);
        return;
    };
    let text = text.clone();
    cx.spawn(async move |ui, cx| {
        let Some(tag) = chosen.await.ok().flatten() else { return };
        if let Some((action, _)) = MENU.iter().flatten().find(|(action, _)| *action as usize == tag) {
            let _ = ui.update(cx, |ui, cx| choose(ui, &text, *action, cx));
        }
    })
    .detach();
}

pub(crate) fn choose<V: TextHost>(ui: &mut V, text: &V::Text, action: MenuAction, cx: &mut Context<V>) {
    if let Some(b) = ui.text_box(text) {
        b.menu = None;
        let before = b.clone();
        b.act(action, cx);
        if b.field.text != before.field.text {
            ui.text_edited(text, before, cx);
        }
    }
    cx.notify();
}

/// The in-app menu, when open.
fn menu<V: TextHost>(b: &TextBox, text: V::Text, secret: bool, cx: &mut Context<V>) -> Option<AnyElement> {
    let at = b.menu?;
    let (row, _, _, _) = context_menu::metrics(false, false);
    let close = text.clone();
    let rows = MENU.iter().map(|item| {
        let Some((action, name)) = *item else { return context_menu::separator().into_any_element() };
        let (enabled, name) = (b.offers(action, secret), label(name, cx));
        let text = text.clone();
        div()
            .id(("text-menu", action as usize))
            .role(Role::MenuItem)
            .aria_label(name.clone())
            .h(px(row))
            .px(px(8.))
            .flex()
            .items_center()
            .rounded(px(6.))
            .child(name)
            .when(!enabled, |d| d.text_color(context_menu::disabled()))
            .when(enabled, |d| {
                d.cursor_pointer().hover(|s| s.bg(context_menu::hover())).on_click(cx.listener(move |ui, _, _, cx| {
                    choose(ui, &text, action, cx);
                }))
            })
            .into_any_element()
    });
    let list = context_menu::panel(div())
        .id("text-menu-panel")
        .occlude()
        .cursor_default()
        .min_w(px(180.))
        .flex()
        .flex_col()
        .children(rows.collect::<Vec<_>>())
        // A press on the menu is not a press on the box under it.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .on_mouse_down_out(cx.listener(move |ui, _, _, cx| {
            if let Some(b) = ui.text_box(&close) {
                b.menu = None;
            }
            cx.notify();
        }));
    Some(
        deferred(anchored().position(at).snap_to_window_with_margin(px(8.)).child(list))
            .with_priority(context_menu::MODAL_LAYER + 1)
            .into_any_element(),
    )
}

/// How [`line`] and [`lines`] draw a box being edited.
struct Caret {
    at: usize,
    selection: Range<usize>,
    marked: Option<Range<usize>>,
}

impl Caret {
    fn of(field: &Field) -> Self {
        Self { at: field.caret, selection: field.selection(), marked: field.marked.clone() }
    }
}

/// One line of text in the style around it, as tall as its line. The box being
/// edited passes its `field` (any composition included): it shows the caret
/// and scrolls to it. Another box passes only its `text`. An empty box shows
/// its `hint`.
pub(crate) fn line(text: &str, hint: Option<String>, edited: Option<(&TextBox, &Field)>) -> (Div, Hit) {
    type Drawn = (FieldLine, Bounds<Pixels>, f32);
    let drawn: Rc<RefCell<Option<Drawn>>> = Rc::default();
    let caret = edited.map(|(_, field)| Caret::of(field));
    let scroll = edited.map(|(b, _)| b.scroll.clone()).unwrap_or_default();
    let text: SharedString = edited.map_or(text, |(_, field)| field.text.as_str()).to_owned().into();
    let end = text.len();
    let hint = hint.filter(|_| end == 0);
    let hit = drawn.clone();
    let element = div().relative().w_full().overflow_hidden().whitespace_nowrap()
        // Gives the box its line's height.
        .child(div().invisible().child("\u{200b}"))
        .children(hint.map(|hint| div().absolute().top_0().left(px(2.)).text_color(rgb(0x7f8794)).child(hint)))
        .child(canvas(
            move |bounds, window, cx| {
                let style = window.text_style();
                let scale = cx.try_global::<gpui::UiTextScale>().map_or(1., |s| s.0);
                let size = style.font_size.to_pixels(window.rem_size()) * scale;
                let line = line_with(&text, Default::default(), style.font(), size, style.color, window);
                let offset = caret.as_ref().map_or(0., |caret| {
                    let x = f32::from(line.x_for_index(caret.at));
                    crate::address_field::line_offset(scroll.get(), x, f32::from(bounds.size.width), f32::from(line.width()), false)
                });
                scroll.set(offset);
                drawn.replace(Some((line, bounds, offset)));
                (drawn, caret)
            },
            move |bounds, (drawn, caret), window, cx| {
                let drawn = drawn.borrow();
                let Some((line, _, offset)) = drawn.as_ref() else { return };
                let origin = point(bounds.left() - px(*offset), bounds.top());
                let height = bounds.size.height;
                let span = |range: Range<usize>| {
                    let (a, b) = (line.x_for_index(range.start), line.x_for_index(range.end));
                    (origin.x + a.min(b), (a - b).abs())
                };
                if let Some(caret) = &caret && !caret.selection.is_empty() {
                    let (left, width) = span(caret.selection.clone());
                    window.paint_quad(fill(Bounds::new(point(left, bounds.top()), size(width, height)), rgb(chrome::SELECTION)));
                }
                line.paint(origin, height, window, cx);
                if let Some(caret) = &caret {
                    if let Some(marked) = caret.marked.clone() {
                        let (left, width) = span(marked);
                        window.paint_quad(fill(Bounds::new(point(left, bounds.bottom() - px(1.)), size(width, px(1.))), rgb(chrome::CARET)));
                    }
                    let at = crate::browser::field_caret(bounds, f32::from(line.x_for_index(caret.at)), *offset);
                    window.paint_quad(fill(at, rgb(chrome::CARET)));
                }
            },
        ).absolute().inset_0());
    let hit: Hit = Rc::new(move |at, _| {
        hit.borrow().as_ref().map_or(end, |(line, bounds, offset)| line.closest_index_for_x(at.x - bounds.left() + px(*offset)))
    });
    (element, hit)
}

/// Several lines, wrapped, in a box that scrolls to the caret as it moves.
pub(crate) fn lines(id: &'static str, text: &str, edited: Option<(&TextBox, &Field)>) -> (Div, Hit) {
    let caret = edited.map(|(_, field)| Caret::of(field));
    let text = edited.map_or(text, |(_, field)| field.text.as_str());
    let len = text.len();
    let highlight = caret.as_ref().and_then(|caret| match &caret.marked {
        Some(marked) => Some((
            marked.clone(),
            HighlightStyle {
                underline: Some(UnderlineStyle { thickness: px(1.), color: Some(rgb(chrome::CARET).into()), wavy: false }),
                ..Default::default()
            },
        )),
        None if caret.selection.is_empty() => None,
        None => Some((
            caret.selection.clone(),
            HighlightStyle {
                background_color: Some(rgb(chrome::SELECTION).into()),
                color: Some(rgb(chrome::SELECTED_TEXT).into()),
                ..Default::default()
            },
        )),
    });
    // An empty text has no line to put the caret on.
    let shown = if len == 0 { " ".to_owned() } else { text.to_owned() };
    let styled = StyledText::new(shown).with_highlights(highlight);
    let layout = styled.layout().clone();
    let list = edited.map(|(b, _)| b.list.clone()).unwrap_or_default();
    let follow = edited.map(|(b, _)| {
        b.layout.replace(Some(layout.clone()));
        b.followed.clone()
    });
    let body = div().id(id).size_full().overflow_y_scroll().track_scroll(&list).child(
        div().relative().w_full().child(styled).children(caret.map(|caret| {
            let (layout, list) = (layout.clone(), list.clone());
            canvas(|_, _, _| (), move |_, _, window, _| {
                let Some(at) = layout.position_for_index(caret.at) else { return };
                let height = layout.line_height();
                window.paint_quad(fill(Bounds::new(at, size(px(1.), height)), rgb(chrome::CARET)));
                let Some(follow) = &follow else { return };
                if follow.replace(Some(caret.at)) != Some(caret.at) {
                    let view = list.bounds();
                    let past = (at.y + height - view.bottom()).max(px(0.)) + (at.y - view.top()).min(px(0.));
                    if past != px(0.) {
                        list.set_offset(point(list.offset().x, list.offset().y - past));
                        window.refresh();
                    }
                }
            })
            .absolute()
            .inset_0()
        })),
    );
    let hit: Hit = Rc::new(move |at, _| layout.index_for_position(at).unwrap_or_else(|i| i).min(len));
    (div().size_full().child(body), hit)
}

#[cfg(test)]
mod tests {
    use super::{KeyEdit, Limits, MenuAction, TextBox};
    use gpui::Keystroke;

    fn press(b: &mut TextBox, chord: &'static str, secret: bool) -> KeyEdit {
        b.press_key(&Keystroke::parse(chord).unwrap(), secret, true)
    }

    #[test]
    fn words_jump_and_edits_undo() {
        let mut b = TextBox::new("one two".into());
        press(&mut b, "alt-left", false);
        assert_eq!(b.caret, 4);
        press(&mut b, "alt-backspace", false);
        assert_eq!(b.text, "two");
        press(&mut b, "cmd-z", false);
        assert_eq!(b.text, "one two");
        press(&mut b, "cmd-shift-z", false);
        assert_eq!(b.text, "two");
    }

    #[test]
    fn a_hidden_password_is_not_copied_and_shows_no_words() {
        let mut b = TextBox::new("one two".into());
        press(&mut b, "alt-left", true);
        assert_eq!(b.caret, 0);
        b.select_all();
        assert_eq!(press(&mut b, "cmd-c", true), KeyEdit::Done);
        assert_eq!(press(&mut b, "cmd-x", true), KeyEdit::Done);
        assert_eq!(b.text, "one two");
        assert!(!b.offers(MenuAction::Copy, true) && b.offers(MenuAction::Copy, false));
    }

    #[test]
    fn limits_hold_for_typing_pasting_and_input_methods() {
        let mut b = TextBox::limited(Limits { characters: Some(5), digits: true, lines: false });
        b.insert("71a83\n9");
        assert_eq!(b.text, "71839");
        b.commit(None, "4");
        assert_eq!(b.text, "71839");
        b.select_all();
        b.insert("80");
        assert_eq!(b.text, "80");
    }

    #[test]
    fn a_refused_composition_leaves_nothing_behind() {
        let mut b = TextBox::limited(Limits { characters: Some(6), ..Default::default() });
        b.insert("123456");
        b.mark(None, "ㅎ", None);
        b.commit(None, "한");
        assert_eq!((b.text.as_str(), b.selection()), ("123456", 6..6));
        let mut digits = TextBox::limited(Limits { digits: true, ..Default::default() });
        digits.insert("123");
        digits.commit(Some(0..2), "a");
        assert_eq!((digits.text.as_str(), digits.selection()), ("123", 3..3));
    }

    #[test]
    fn command_backspace_and_a_double_click_stay_in_their_line() {
        let mut b = TextBox::limited(Limits { lines: true, ..Default::default() });
        b.insert("one\ntwo\nthree");
        b.field.press(5, 2, false);
        assert_eq!(b.selected_text(), "two");
        b.field.press(6, 1, false);
        let key = |chord| Keystroke::parse(chord).unwrap();
        assert!(b.delete_to_row_edge(&key("cmd-backspace"), true));
        assert_eq!(b.text, "one\no\nthree");
        assert!(b.delete_to_row_edge(&key("cmd-delete"), true));
        assert_eq!(b.text, "one\n\nthree");
        assert!(b.delete_to_row_edge(&key("cmd-delete"), true));
        assert_eq!(b.text, "one\nthree");
        assert!(b.line_key(&key("ctrl-a"), true) && b.caret == 4);
        assert!(!b.delete_to_row_edge(&key("backspace"), true));
    }

    #[test]
    fn a_composition_is_undone_as_one_edit() {
        let mut b = TextBox::new("a".into());
        b.mark(None, "ㅎ", None);
        b.mark(None, "하", None);
        b.commit(None, "한");
        assert_eq!(b.text, "a한");
        press(&mut b, "cmd-z", false);
        assert_eq!(b.text, "a");
    }

    #[test]
    fn switching_boxes_does_not_undo_into_the_other_text() {
        let mut b = TextBox::new("one".into());
        b.insert("!");
        assert_eq!(b.swap("two".into()), "one!");
        assert_eq!((b.selected_text(), b.offers(MenuAction::Undo, false)), ("two", false));
    }

    #[test]
    fn lines_stay_and_the_caret_moves_between_them() {
        let mut b = TextBox::limited(Limits { lines: true, ..Default::default() });
        b.insert("alpha\r\nhi\nbravo");
        assert_eq!(b.text, "alpha\nhi\nbravo");
        for (key, caret) in [("up", 8), ("up", 2), ("end", 5), ("down", 8), ("home", 6), ("down", 9), ("down", 14)] {
            assert!(b.line_key(&Keystroke::parse(key).unwrap(), true));
            assert_eq!(b.caret, caret, "{key}");
        }
    }
}
