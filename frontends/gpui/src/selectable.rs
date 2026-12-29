//! Read-only text that selects like a terminal and copies the
//! selection (GE-13).
//!
//! - Mouse: a press, double press or triple press selects by character,
//!   word or line; dragging extends by that unit. Right click opens Copy /
//!   Select All; the copy shortcut copies.
//! - Touch: holding a finger still for [`HOLD`] selects the word under it at
//!   once; dragging on extends by words and lifting opens Copy / Select All.
//!   A double tap selects a word and opens the same menu. Moving past
//!   [`SLOP`] first scrolls instead.
//!
//! The hold reads raw contacts beside GPUI's touch recognizer, which still
//! taps and scrolls; a hold takes the finger from it (`Window::cancel_touch`).
#[cfg(target_os = "android")]
pub(crate) mod android;

use super::*;
use graffitty_terminal_core::text_words::{self, Position};
use std::time::{Duration, Instant};

/// The text views that select.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum TextView {
    Messages,
    /// The text dialog: the Graffitty log or Info.
    Dialog,
    /// A notification history card's body, by entry id.
    Notice(u64),
    /// An expanded graph delivery's details, by row.
    Delivery(u64),
}

/// Whether the text view owning `messages.menu` is currently rendered in the
/// main workspace window (not closed, folded, hidden with side panels, aged out
/// of notification history, or hosted in a separate desktop window).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct TextMenuVisibility {
    pub messages_visible: bool,
    pub dialog_open: bool,
    pub notice_visible: bool,
    pub delivery_visible: bool,
}

pub(super) fn text_menu_visible(view: TextView, visibility: TextMenuVisibility) -> bool {
    match view {
        TextView::Messages => visibility.messages_visible,
        TextView::Dialog => visibility.dialog_open,
        TextView::Notice(_) => visibility.notice_visible,
        TextView::Delivery(_) => visibility.delivery_visible,
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Unit {
    Character,
    Word,
    Line,
}

struct TextSelection {
    unit: Unit,
    anchor: (Position, Position),
    span: (Position, Position),
    dragging: bool,
}

/// Movement that makes a finger scroll instead of hold: the recognizer's
/// `SLOP` (`fork/gpui/src/platform/mobile/gesture.rs`), so both agree.
const SLOP: f32 = 10.;
/// A still finger this long selects its word. Just under the recognizer's
/// `LONG_PRESS` (450 ms), so the text takes the finger before the
/// recognizer turns it into a drag or a right click.
pub(crate) const HOLD: Duration = Duration::from_millis(440);

/// A finger on the text that may hold a word.
#[derive(Clone, Copy, Debug)]
struct Hold {
    id: u64,
    origin: Point<Pixels>,
    began: Instant,
    /// The hold selected a word: the text owns this finger.
    held: bool,
}

/// What a raw contact does to the text.
#[derive(Debug, PartialEq)]
pub(crate) enum Contact {
    /// Not the text's: the recognizer taps or scrolls with it.
    Pass,
    /// The text owns the finger: it selects, and the recognizer drops it.
    Take,
    /// The finger lifted from a held selection: show Copy / Select All.
    Menu,
}

#[derive(Default)]
pub(crate) struct Selectable {
    #[cfg(target_os = "android")]
    reader_bounds: Rc<std::cell::Cell<Bounds<Pixels>>>,
    selection: Option<TextSelection>,
    line_click: text_words::LineClick,
    hold: Option<Hold>,
    handle: Option<(u64, Position, Point<Pixels>)>,
    /// Where a mouse drag rests past the list's top or bottom edge.
    past_edge: Option<Point<Pixels>>,
    scrolling_edge: bool,
    /// The last render's text and layout, for drags the auto-scroll extends.
    latest: std::cell::RefCell<Option<(Rc<str>, Index)>>,
    /// Configured `terminal.selection_word_boundaries`; `None` uses Ghostty's defaults.
    word_boundaries: Option<Rc<[char]>>,
}

/// SelectableText._process: a drag past an edge scrolls a quarter of the
/// overshoot per frame toward the pointer.
const EDGE_SCROLL: f32 = 0.25;

/// How far `y` lies past `top`..`bottom`: negative above, positive below.
fn overshoot(y: f32, top: f32, bottom: f32) -> f32 {
    if y < top { y - top } else if y > bottom { y - bottom } else { 0. }
}

/// The selection shared by notification and delivery texts: only the one
/// touched last keeps its selection.
#[derive(Default)]
pub(super) struct Recent {
    view: Option<TextView>,
    selectable: Selectable,
    /// Takes the copy shortcut; made on the first press.
    focus: Option<FocusHandle>,
}

impl Selectable {
    pub(crate) fn clear(&mut self) {
        self.cancel_contacts();
        self.line_click = Default::default();
        self.selection = None;
    }

    /// A pan can win before the finger crosses the text hold threshold.
    /// Cancel only a pending hold. An established selection owns its drag.
    pub(crate) fn yield_to_scroll(&mut self, list: &crate::elastic::ElasticList) -> &mut Self {
        if self.hold.is_some_and(|hold| !hold.held) && list.scrolling() {
            self.hold = None;
        }
        self
    }

    pub(crate) fn cancel_contacts(&mut self) {
        self.release();
        self.handle = None;
        self.hold = None;
    }

    pub(crate) fn set_word_boundaries(&mut self, boundaries: Option<&[char]>) {
        self.word_boundaries = boundaries.map(Rc::from);
    }

    pub(crate) fn mouse_press(&mut self, text: &str, index: usize, event: &MouseDownEvent) {
        let p = event.position;
        let double = event.click_count == 2;
        let line = self.line_click.press(double, [p.x.into(), p.y.into()], Instant::now());
        self.press(text, index, if line { 3 } else if double { 2 } else { 1 });
    }

    /// Starts a selection at byte `index` of `text`.
    pub(crate) fn press(&mut self, text: &str, index: usize, clicks: usize) {
        let unit = match clicks {
            2 => Unit::Word,
            3 => Unit::Line,
            _ => Unit::Character,
        };
        let boundaries = self.word_boundaries.as_deref().unwrap_or(text_words::DEFAULT_WORD_BOUNDARIES);
        let anchor = span(text, position(text, index), unit, boundaries);
        self.selection = Some(TextSelection { unit, anchor, span: anchor, dragging: true });
    }

    /// Shows `range` of a text whose selection lives elsewhere. A hold or a
    /// handle that made this same selection keeps going.
    pub(crate) fn show(&mut self, text: &str, range: std::ops::Range<usize>) {
        if self.selected(text) == (!range.is_empty()).then(|| range.clone()) {
            return;
        }
        let span = (position(text, range.start), position(text, range.end));
        self.selection = (!range.is_empty()).then_some(TextSelection { unit: Unit::Character, anchor: span, span, dragging: false });
    }

    /// The end that stays while a handle moves the other.
    pub(crate) fn fixed_end(&self, text: &str) -> Option<usize> {
        self.handle.map(|(_, fixed, _)| byte(text, fixed))
    }

    fn move_handle(&mut self, fixed: Position, at: Position) {
        if at != fixed && let Some(selection) = &mut self.selection {
            selection.span = (fixed.min(at), fixed.max(at));
        }
    }

    /// Extend a held selection with the latest layout, scrolling its own
    /// viewport while the pointer rests beyond either edge.
    pub(crate) fn drag_frame(&mut self, handle: &gpui::ScrollHandle, at: Point<Pixels>, text: &str, index: usize) -> bool {
        if !self.drag(text, index) { return false; }
        let bounds = handle.bounds();
        let past = overshoot(f32::from(at.y), f32::from(bounds.top()), f32::from(bounds.bottom()));
        let offset = handle.offset();
        let y = (offset.y - px(past * EDGE_SCROLL)).clamp(-handle.max_offset().y, px(0.));
        if offset.y == y { return false; }
        handle.set_offset(gpui::point(offset.x, y));
        true
    }

    /// A mouse drag extends a pressed selection.
    pub(crate) fn drag(&mut self, text: &str, index: usize) -> bool {
        if !self.selection.as_ref().is_some_and(|s| s.dragging) {
            return false;
        }
        self.extend(text, index);
        true
    }

    fn extend(&mut self, text: &str, index: usize) {
        let boundaries = self.word_boundaries.as_deref().unwrap_or(text_words::DEFAULT_WORD_BOUNDARIES);
        if let Some(selection) = self.selection.as_mut() {
            let current = span(text, position(text, index), selection.unit, boundaries);
            selection.span = text_words::extend(selection.anchor, current);
        }
    }

    pub(crate) fn release(&mut self) {
        self.past_edge = None;
        if let Some(selection) = &mut self.selection {
            selection.dragging = false;
        }
    }

    pub(crate) fn select_all(&mut self, text: &str) {
        let end = position(text, text.len());
        self.selection = Some(TextSelection { unit: Unit::Character, anchor: ((0, 0), end), span: ((0, 0), end), dragging: false });
    }

    /// The selected bytes of `text`, if any are selected.
    pub(crate) fn selected(&self, text: &str) -> Option<std::ops::Range<usize>> {
        let (from, to) = self.selection.as_ref()?.span;
        let range = byte(text, from)..byte(text, to);
        (!range.is_empty()).then_some(range)
    }

    /// SelectableText.copy: the selection, or everything with none.
    pub(crate) fn copy_text(&self, text: &str) -> String {
        self.selected(text).map_or_else(|| text.to_owned(), |range| text[range].to_owned())
    }

    /// A finger landed (`over`: on this text). True when it may become a
    /// hold, so the caller starts the hold timer.
    pub(crate) fn touch_began(&mut self, id: u64, at: Point<Pixels>, now: Instant, over: bool) -> bool {
        // Another finger means a pinch or a scroll, not a hold.
        if let Some(hold) = self.hold.take().filter(|h| h.id != id) {
            if hold.held {
                self.release();
            }
            return false;
        }
        if over {
            self.hold = Some(Hold { id, origin: at, began: now, held: false });
        }
        over
    }

    /// The hold timer of the finger that landed at `began` ran out.
    pub(crate) fn hold_elapsed(&mut self, id: u64, began: Instant, text: &str, index: &dyn Fn(Point<Pixels>) -> usize) -> bool {
        match self.hold {
            Some(hold) if hold.id == id && hold.began == began && !hold.held => {
                self.hold_word(text, index);
                true
            }
            _ => false,
        }
    }

    fn hold_word(&mut self, text: &str, index: &dyn Fn(Point<Pixels>) -> usize) {
        if let Some(hold) = self.hold.as_mut() {
            hold.held = true;
            let origin = hold.origin;
            self.press(text, index(origin), 2);
        }
    }

    pub(crate) fn touch_moved(&mut self, id: u64, at: Point<Pixels>, now: Instant, text: &str, index: &dyn Fn(Point<Pixels>) -> usize) -> Contact {
        let Some(hold) = self.hold.filter(|h| h.id == id) else {
            return Contact::Pass;
        };
        if !hold.held {
            let travel = at - hold.origin;
            if f32::from(travel.x).hypot(f32::from(travel.y)) > SLOP {
                self.hold = None;
                return Contact::Pass;
            }
            if now.saturating_duration_since(hold.began) < HOLD {
                return Contact::Pass;
            }
            // The timer is late: the hold is due all the same.
            self.hold_word(text, index);
        }
        self.extend(text, index(at));
        Contact::Take
    }

    pub(crate) fn touch_ended(&mut self, id: u64, now: Instant, cancelled: bool, text: &str, index: &dyn Fn(Point<Pixels>) -> usize) -> Contact {
        let Some(hold) = self.hold.filter(|h| h.id == id) else {
            return Contact::Pass;
        };
        if !hold.held {
            if cancelled || now.saturating_duration_since(hold.began) < HOLD {
                self.hold = None;
                return Contact::Pass;
            }
            self.hold_word(text, index);
        }
        self.hold = None;
        self.release();
        if !cancelled && self.selected(text).is_some() { Contact::Menu } else { Contact::Take }
    }
}

/// Byte `index` of `text` as (line, character column).
fn position(text: &str, index: usize) -> Position {
    let index = index.min(text.len());
    let before = &text[..text.floor_char_boundary(index)];
    let line = before.matches('\n').count();
    let start = before.rfind('\n').map_or(0, |i| i + 1);
    (line, before[start..].chars().count())
}

/// (line, character column) of `text` as a byte index, clamped to its line.
fn byte(text: &str, (line, column): Position) -> usize {
    let mut start = 0;
    for (i, content) in text.split('\n').enumerate() {
        if i == line {
            return start + content.char_indices().nth(column).map_or(content.len(), |(b, _)| b);
        }
        start += content.len() + 1;
    }
    text.len()
}

/// The span a press at `at` selects: SelectableText._span.
fn span(text: &str, at: Position, unit: Unit, boundaries: &[char]) -> (Position, Position) {
    let content: Vec<char> = text.split('\n').nth(at.0).unwrap_or("").chars().collect();
    let (start, end) = match unit {
        Unit::Character => return (at, at),
        Unit::Word => text_words::word_range(&content, at.1, boundaries),
        Unit::Line => match text_words::line_range(&content) {
            (s, e) if s == e => (0, content.len()),
            range => range,
        },
    };
    ((at.0, start), (at.0, end))
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum TextShortcut {
    Copy,
    SelectAll,
}

/// DiagnosticPanel.handle_shortcut: Command-C (Ctrl-C elsewhere), no Option.
fn copy_chord_for(k: &Keystroke, mac: bool) -> bool {
    let command = if mac { k.modifiers.platform } else { k.modifiers.control };
    k.key.eq_ignore_ascii_case("c") && command && !k.modifiers.alt
}

/// Select all in read-only text views: Command-A (Ctrl-A elsewhere), no Option/Shift.
fn select_all_chord_for(k: &Keystroke, mac: bool) -> bool {
    let command = if mac { k.modifiers.platform } else { k.modifiers.control };
    k.key.eq_ignore_ascii_case("a") && command && !k.modifiers.alt && !k.modifiers.shift
}

pub(super) fn text_shortcut_for(
    k: &Keystroke,
    bindings: &graffitty_client_config::bindings::ResolvedBindings,
    mac: bool,
) -> Option<TextShortcut> {
    use graffitty_client_config::bindings::{Action, Shortcut};
    if copy_chord_for(k, mac) {
        return Some(TextShortcut::Copy);
    }
    if select_all_chord_for(k, mac) {
        return Some(TextShortcut::SelectAll);
    }
    let shortcut = Shortcut { prefix: false, chord: crate::commands::key_chord(k) };
    (bindings.action_for(&shortcut) == Some(Action::Copy)).then_some(TextShortcut::Copy)
}

/// Only `Action::Copy` belongs to a focused read-only text view; every other
/// shell action bubbles to the workspace.
pub(super) fn intercepts_shell_action(action: graffitty_client_config::bindings::Action) -> bool {
    action == graffitty_client_config::bindings::Action::Copy
}

/// A window position to a byte index of the laid-out text.
type Index = Rc<dyn Fn(Point<Pixels>) -> usize>;

/// Where a selection starts to show. The start of a wrapped line has the same
/// index as the end of the line above it, which the layout answers with; the
/// `next` character tells which line the first selected one is on.
fn start_tip(tip: Point<Pixels>, next: Option<Point<Pixels>>, left: Pixels) -> Point<Pixels> {
    match next {
        Some(next) if next.y > tip.y => point(left, next.y),
        _ => tip,
    }
}

pub(super) fn selection_handles<T: 'static>(
    layout: TextLayout,
    text: Rc<str>,
    range: std::ops::Range<usize>,
    owner: WeakEntity<T>,
    selectable: impl Fn(&mut T) -> Option<&mut Selectable> + Copy + 'static,
    show_menu: impl Fn(&mut T, Option<Point<Pixels>>) + Copy + 'static,
) -> AnyElement {
    let hit_layout = layout.clone();
    let radius = px(touch_selection::RADIUS);
    let target_size = px(touch_selection::TARGET);
    let first = text.get(range.clone()).and_then(|selected| selected.chars().next()).filter(|&c| c != '\n');
    canvas(move |bounds, win, _| {
        [false, true].map(|end| {
            let mut tip = layout.position_for_index(if end { range.end } else { range.start })?;
            if let Some(first) = first.filter(|_| !end) {
                tip = start_tip(tip, layout.position_for_index(range.start + first.len_utf8()), layout.bounds().left());
            }
            // Scrolled out of a box.
            if tip.y + layout.line_height() < bounds.top() || tip.y > bounds.bottom() { return None; }
            let x = if end { tip.x + radius } else { tip.x - radius };
            let center = point(x.clamp(bounds.left() + radius, bounds.right().max(bounds.left() + radius * 2.) - radius),
                               tip.y + layout.line_height() + radius);
            let target = Bounds::new(center - point(target_size / 2., radius), size(target_size, target_size));
            Some((center, tip, win.insert_hitbox(target, HitboxBehavior::Normal)))
        })
    }, move |_, ends, win, _| {
        for (i, handle) in ends.iter().enumerate() {
            let Some((center, _, _)) = handle else { continue };
            let ink = Bounds::new(*center - point(radius, radius), size(radius * 2., radius * 2.));
            let corners = gpui::Corners {
                top_left: if i == 1 { px(0.) } else { radius },
                top_right: if i == 0 { px(0.) } else { radius },
                bottom_left: radius,
                bottom_right: radius,
            };
            win.paint_quad(fill(ink, rgb(touch_selection::ACCENT)).corner_radii(corners));
        }
        win.on_mouse_event(move |e: &TouchEvent, phase, win, cx| {
            if phase != DispatchPhase::Capture { return; }
            let claimed = owner.update(cx, |ui, cx| {
                let Some(s) = selectable(ui) else { return false };
                if e.phase == TouchPhase::Started && s.handle.is_none() {
                    let Some((end, (_, tip, _))) = ends.iter().enumerate().filter_map(|(i, v)| Some((i, v.as_ref()?)))
                        .filter(|(_, (_, _, hit))| hit.is_hovered(win))
                        .min_by_key(|(_, (center, _, _))| (f32::from(center.x - e.position.x).hypot(f32::from(center.y - e.position.y)) * 16.) as u32)
                        else { return false };
                    let Some(sel) = &s.selection else { return false };
                    let fixed = if end == 0 { sel.span.1 } else { sel.span.0 };
                    s.handle = Some((e.id.0, fixed, *tip + point(px(0.), hit_layout.line_height() / 2.) - e.position));
                    s.hold = None;
                }
                let Some((id, fixed, offset)) = s.handle else { return false };
                if id != e.id.0 { return false; }
                if matches!(e.phase, TouchPhase::Moved | TouchPhase::Ended) {
                    let index = hit_layout.index_for_position(e.position + offset).unwrap_or_else(|i| i);
                    s.move_handle(fixed, position(&text, index));
                }
                // It asks which end moved.
                show_menu(ui, (e.phase == TouchPhase::Ended).then_some(e.position));
                if matches!(e.phase, TouchPhase::Ended | TouchPhase::Cancelled) && let Some(s) = selectable(ui) { s.handle = None; }
                cx.notify();
                true
            }).unwrap_or(false);
            if claimed {
                if e.phase == TouchPhase::Started { win.cancel_touch(e.id); }
                cx.stop_propagation();
            }
        });
    }).absolute().inset_0().into_any_element()
}

impl Desktop {
    /// `view`'s selection, if it has one (another text may hold the shared one).
    fn selectable(&mut self, view: TextView) -> Option<&mut Selectable> {
        let boundaries = self.selection_word_boundaries.as_deref();
        let selectable = match view {
            TextView::Messages => Some(&mut self.messages.view),
            TextView::Dialog => Some(&mut self.messages.dialog_view),
            TextView::Notice(_) | TextView::Delivery(_) => {
                let recent = &mut self.messages.recent;
                (recent.view == Some(view)).then_some(&mut recent.selectable)
            }
        };
        if let Some(selectable) = selectable {
            if selectable.word_boundaries.as_deref() != boundaries {
                selectable.set_word_boundaries(boundaries);
            }
            return Some(selectable);
        }
        None
    }

    fn selectable_ref(&self, view: TextView) -> Option<&Selectable> {
        match view {
            TextView::Messages => Some(&self.messages.view),
            TextView::Dialog => Some(&self.messages.dialog_view),
            TextView::Notice(_) | TextView::Delivery(_) => {
                let recent = &self.messages.recent;
                (recent.view == Some(view)).then_some(&recent.selectable)
            }
        }
    }

    /// `view`'s selection, taking the shared one from another text.
    fn own_selectable(&mut self, view: TextView, cx: &mut Context<Self>) -> &mut Selectable {
        if matches!(view, TextView::Notice(_) | TextView::Delivery(_)) {
            let recent = &mut self.messages.recent;
            if recent.view != Some(view) {
                recent.view = Some(view);
                recent.selectable = Selectable::default();
            }
            if recent.focus.is_none() {
                recent.focus = Some(cx.focus_handle());
            }
        }
        self.selectable(view).expect("owned")
    }

    /// The keyboard is on read-only message or notification text.
    #[cfg(target_os = "macos")]
    pub(super) fn reading_messages(&self, window: &Window) -> bool {
        self.message_focus.is_focused(window)
            || self.messages.recent.focus.as_ref().is_some_and(|focus| focus.is_focused(window))
    }

    fn text_focus(&self, view: TextView) -> Option<FocusHandle> {
        match view {
            TextView::Messages => Some(self.message_focus.clone()),
            TextView::Dialog => Some(self.log_focus.clone()),
            TextView::Notice(_) | TextView::Delivery(_) => {
                let recent = &self.messages.recent;
                recent.focus.clone().filter(|_| recent.view == Some(view))
            }
        }
    }

    pub(super) fn release_text_drags(&mut self) {
        self.messages.view.cancel_contacts();
        self.messages.dialog_view.cancel_contacts();
        self.messages.recent.selectable.cancel_contacts();
    }

    /// A left drag moved to `at`: past the edge of the list `key` (its
    /// `elastic_y` key), scroll toward it every frame until it returns or
    /// the button lifts.
    fn drag_edge(&mut self, view: TextView, key: SharedString, at: Point<Pixels>, cx: &mut Context<Self>) {
        let bounds = self.lists.get(&key, false).handle().bounds();
        let past = overshoot(f32::from(at.y), f32::from(bounds.top()), f32::from(bounds.bottom()));
        let Some(selectable) = self.selectable(view) else { return };
        selectable.past_edge = (past != 0.).then_some(at);
        if selectable.scrolling_edge || past == 0. {
            return;
        }
        selectable.scrolling_edge = true;
        cx.spawn(async move |ui, cx| loop {
            cx.background_executor().timer(Duration::from_millis(16)).await;
            let going = ui.update(cx, |ui, cx| {
                let list = ui.lists.get(&key, false);
                let Some(selectable) = ui.selectable(view) else { return false };
                let Some(at) = selectable.past_edge.filter(|_| selectable.selection.as_ref().is_some_and(|s| s.dragging)) else {
                    selectable.past_edge = None;
                    selectable.scrolling_edge = false;
                    return false;
                };
                let (handle, bounds) = (list.handle(), list.handle().bounds());
                let past = overshoot(f32::from(at.y), f32::from(bounds.top()), f32::from(bounds.bottom()));
                let mut offset = handle.offset();
                offset.y = (offset.y - px(past * EDGE_SCROLL)).clamp(-handle.max_offset().y, px(0.));
                handle.set_offset(offset);
                let latest = selectable.latest.borrow().clone();
                if let Some((text, index)) = latest {
                    selectable.extend(&text, index(at));
                }
                cx.notify();
                true
            });
            if !matches!(going, Ok(true)) {
                break;
            }
        })
        .detach();
    }

    #[cfg(target_os = "android")]
    pub(super) fn native_reader(&self, view: TextView) -> Option<&'static str> {
        let bounds = self.selectable_ref(view)?.reader_bounds.get();
        if self.touch.menu_over(bounds) || self.notice_over(bounds)
            || self.popup_menus.borrow().covers_native_field(self.host_window.window_id())
            || self.editor.is_some() || self.palette.open || self.pending_close.is_some()
        {
            return None;
        }
        match view {
            TextView::Dialog => Some("dialog"),
            TextView::Messages if !self.dialog_over_input() && self.menu_items().is_none()
                && !self.history_open() && !self.tab_menu.open
                && !self.mod_popup_over(bounds) => Some("messages"),
            _ => None,
        }
    }

    /// `text` as a SelectableText with its Copy / Select All menu: the caller
    /// sizes and scrolls the returned element.
    pub(super) fn selectable_text(&self, view: TextView, id: impl Into<ElementId>, text: String, cx: &mut Context<Self>) -> Stateful<Div> {
        let menu = self.text_menu_for(view, &text, cx);
        self.selectable_element(view, id, text, cx).children(menu)
    }

    /// The SelectableText alone, for a caller that places its menu with
    /// [`Self::text_menu_for`] once it can lend the context mutably.
    pub(super) fn selectable_element(&self, view: TextView, id: impl Into<ElementId>, text: String, cx: &Context<Self>) -> Stateful<Div> {
        let mut styled = StyledText::new(text.clone());
        if let Some(range) = self.selectable_ref(view).and_then(|s| s.selected(&text)) {
            // UIAccent.SELECTION, the selection colour for text views.
            styled = styled.with_highlights([(
                range,
                HighlightStyle { background_color: Some(rgb(0x68408d).into()), ..Default::default() },
            )]);
        }
        let handles = self.touch.enabled.then(|| self.selectable_ref(view)?.selected(&text)).flatten()
            .map(|range| selection_handles(styled.layout().clone(), text.as_str().into(), range, cx.weak_entity(),
                move |ui| ui.selectable(view), move |ui, at| ui.messages.menu = at.map(|at| (view, at))));
        let layout = styled.layout().clone();
        let index: Index = Rc::new(move |at: Point<Pixels>| layout.index_for_position(at).unwrap_or_else(|i| i));
        let text: Rc<str> = text.into();
        if let Some(selectable) = self.selectable_ref(view) {
            *selectable.latest.borrow_mut() = Some((text.clone(), index.clone()));
        }
        let touch = self.touch.enabled;
        let (down, moved, up, typed, action_text, right, raw) = (
            text.clone(),
            text.clone(),
            text.clone(),
            text.clone(),
            text.clone(),
            text.clone(),
            text,
        );
        let (index_down, index_moved, index_raw) = (index.clone(), index.clone(), index);
        let (outside, index_outside) = (moved.clone(), index_moved.clone());
        // The list this text scrolls in; a dialog's text is its own list.
        let id: ElementId = id.into();
        let key: SharedString = match (view, &id) {
            (TextView::Dialog, ElementId::Name(name)) => name.clone(),
            (TextView::Dialog, _) => "about-text".into(),
            (TextView::Messages, _) => "message-history".into(),
            (TextView::Notice(_), _) => "notification-history".into(),
            (TextView::Delivery(_), _) => "graph-history-rows".into(),
        };
        #[cfg(target_os = "android")]
        let native = self.native_reader(view).map(|kind| {
            android::reader(kind, typed.to_string(), key.as_str() == "graffitty-log")
        });
        let key_moved = key.clone();
        let touch_list = self.lists.get(&key, false);
        let owner = cx.weak_entity();
        // Raw contacts on the text itself: it scrolls with its content.
        let contacts = canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |_, hitbox, window, _| {
                // A drag that leaves the text keeps extending, and past the
                // list's edge scrolls it (SelectableText._process).
                let dragger = owner.clone();
                window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                    if phase != DispatchPhase::Bubble || e.pressed_button != Some(MouseButton::Left) {
                        return;
                    }
                    let _ = dragger.update(cx, |ui, cx| {
                        if ui.selectable(view).is_some_and(|s| s.drag(&outside, index_outside(e.position))) {
                            ui.drag_edge(view, key.clone(), e.position, cx);
                            cx.notify();
                        }
                    });
                });
                window.on_mouse_event(move |e: &TouchEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    let over = e.phase == TouchPhase::Started && hitbox.is_hovered(window);
                    let claimed = owner
                        .update(cx, |ui, cx| ui.text_touch(view, &touch_list, e, over, &raw, &index_raw, window, cx))
                        .unwrap_or(false);
                    if claimed {
                        cx.stop_propagation();
                    }
                });
            },
        )
        .absolute()
        .inset_0();
        let container = div()
            .id(id)
            .when_some(self.text_focus(view), |text, focus| text.track_focus(&focus))
            .cursor(CursorStyle::IBeam)
            .on_mouse_down(MouseButton::Left, cx.listener(move |ui, e: &MouseDownEvent, win, cx| {
                // A touch arrives here as a tap or double tap (click count).
                ui.messages.menu = None;
                ui.own_selectable(view, cx).mouse_press(&down, index_down(e.position), e);
                if let Some(focus) = ui.text_focus(view) {
                    win.focus(&focus, cx);
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .on_mouse_move(cx.listener(move |ui, e: &MouseMoveEvent, _, cx| {
                if e.pressed_button == Some(MouseButton::Left)
                    && ui.selectable(view).is_some_and(|s| s.drag(&moved, index_moved(e.position)))
                {
                    ui.drag_edge(view, key_moved.clone(), e.position, cx);
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(move |ui, e: &MouseUpEvent, _, cx| {
                let Some(selectable) = ui.selectable(view) else { return };
                selectable.release();
                // A double tap's word gets the menu a hold would.
                if touch && e.click_count >= 2 && selectable.selected(&up).is_some() {
                    ui.messages.menu = Some((view, e.position));
                    cx.notify();
                }
            }))
            .on_mouse_up_out(MouseButton::Left, cx.listener(move |ui, _, _, _| {
                if let Some(selectable) = ui.selectable(view) {
                    selectable.release();
                }
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |ui, e: &MouseDownEvent, window, cx| {
                if let Some(focus) = ui.text_focus(view) {
                    window.focus(&focus, cx);
                }
                // SelectableText._show_menu: `prefer_native_menu` for the pointer.
                let items = vec![
                    context_menu::action(0, ui.label("Copy"), !right.is_empty()),
                    context_menu::action(1, ui.label("Select All"), true),
                ];
                let chosen = right.clone();
                if !context_menu::native(e.position, items, window, cx, move |ui, tag, cx| ui.text_menu_choice(view, tag == 0, &chosen, cx)) {
                    ui.messages.menu = Some((view, e.position));
                }
                cx.stop_propagation();
                cx.notify();
            }))
            // On macOS, `cmd-c` (and Edit -> Copy) dispatches `ShellCommand(Copy)`
            // before `on_key_down` while `desktop` has the `"Terminal"` context.
            // Intercept Copy here so focused read-only text copies itself instead
            // of falling through to terminal copy, while other shell actions bubble.
            .on_action(cx.listener(move |ui, command: &crate::commands::ShellCommand, _, cx| {
                if intercepts_shell_action(command.0) {
                    ui.copy_selectable(view, &action_text, cx);
                } else {
                    cx.propagate();
                }
            }))
            .on_key_down(cx.listener(move |ui, e: &KeyDownEvent, _, cx| {
                let Some(shortcut) = text_shortcut_for(&e.keystroke, &ui.settings.bindings, cfg!(target_os = "macos")) else {
                    return;
                };
                if !e.is_held {
                    match shortcut {
                        TextShortcut::Copy => ui.copy_selectable(view, &typed, cx),
                        TextShortcut::SelectAll => {
                            #[cfg(target_os = "android")]
                            if let Some(kind) = ui.native_reader(view) {
                                android::action(kind, false, &typed);
                                cx.stop_propagation();
                                return;
                            }
                            ui.own_selectable(view, cx).select_all(&typed);
                            cx.notify();
                        }
                    }
                }
                cx.stop_propagation();
            }));
        #[cfg(target_os = "android")]
        let container = container.when_some(self.selectable_ref(view), |container, model| {
            let last = model.reader_bounds.clone();
            container.child(canvas(|_, _, _| (), move |bounds, _, _, _| last.set(bounds)).absolute().inset_0())
        });
        #[cfg(target_os = "android")]
        if let Some(native) = native {
            return container.child(native);
        }
        container.child(
                div()
                    .relative()
                    .child(styled)
                    .child(contacts)
                    .when(handles.is_some(), |d| d.pb(px(touch_selection::TARGET)))
                    .children(handles),
            )
    }

    /// A raw contact on (or still held from) `view`; true when the text owns it.
    #[allow(clippy::too_many_arguments)]
    fn text_touch(
        &mut self,
        view: TextView,
        list: &crate::elastic::ElasticList,
        e: &TouchEvent,
        over: bool,
        text: &Rc<str>,
        index: &Index,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let now = Instant::now();
        let contact = match e.phase {
            TouchPhase::Started => {
                let selectable = if over { Some(self.own_selectable(view, cx)) } else { self.selectable(view) };
                if selectable.is_some_and(|s| s.touch_began(e.id.0, e.position, now, over)) {
                    let (id, text, index, list) = (e.id, text.clone(), index.clone(), list.clone());
                    cx.spawn_in(window, async move |ui, cx| {
                        cx.background_executor().timer(HOLD).await;
                        let _ = ui.update_in(cx, |ui, window, cx| {
                            if ui.selectable(view).is_some_and(|s| s.yield_to_scroll(&list).hold_elapsed(id.0, now, &text, &*index)) {
                                ui.took_touch(view, id.0, window, cx);
                            }
                        });
                    })
                    .detach();
                }
                return false;
            }
            TouchPhase::Moved => match self.selectable(view) {
                Some(selectable) => selectable.yield_to_scroll(list).touch_moved(e.id.0, e.position, now, text, &**index),
                None => return false,
            },
            TouchPhase::Ended | TouchPhase::Cancelled => {
                let cancelled = e.phase == TouchPhase::Cancelled;
                match self.selectable(view) {
                    Some(selectable) => selectable.yield_to_scroll(list).touch_ended(e.id.0, now, cancelled, text, &**index),
                    None => return false,
                }
            }
            // Touchscreen contacts never take trackpad phases.
            _ => return false,
        };
        match contact {
            Contact::Pass => return false,
            Contact::Take => {}
            Contact::Menu => self.messages.menu = Some((view, e.position)),
        }
        self.took_touch(view, e.id.0, window, cx);
        true
    }

    /// The text selects with finger `id`: the recognizer lets it go without
    /// a click or a scroll.
    fn took_touch(&mut self, view: TextView, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        window.cancel_touch(gpui::TouchId(id));
        if let Some(focus) = self.text_focus(view) {
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    /// Whether an open `messages.menu` is currently rendered in the main window.
    pub(super) fn text_menu_visible_in_window(&self, cx: &App) -> bool {
        let Some((view, _)) = self.messages.menu else {
            return false;
        };
        let visibility = match view {
            TextView::Messages => TextMenuVisibility {
                messages_visible: self.messages.is_open()
                    && self.docks.panel_visible_in_window(dock::MESSAGES),
                ..Default::default()
            },
            TextView::Dialog => TextMenuVisibility {
                dialog_open: self.messages.dialog.is_some(),
                ..Default::default()
            },
            TextView::Notice(id) => TextMenuVisibility {
                notice_visible: self.docks.panel_visible_in_window(dock::NOTIFICATIONS)
                    && cx.try_global::<notifications::History>().is_some_and(|h| h.contains(id)),
                ..Default::default()
            },
            TextView::Delivery(key) => TextMenuVisibility {
                delivery_visible: self.has_visible_delivery_text(key),
                ..Default::default()
            },
        };
        text_menu_visible(view, visibility)
    }

    /// `view`'s Copy / Select All menu, when it is open.
    pub(super) fn text_menu_for(&self, view: TextView, text: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (_, at) = self.messages.menu.filter(|(v, _)| *v == view)?;
        let mut items = vec![Some(context_menu::Item::new(self.label("Copy"), true).disabled(text.is_empty()))];
        let selected = self.selectable_ref(view).and_then(|state| state.selected(text));
        if !self.touch.enabled || (!text.is_empty() && selected != Some(0..text.len())) {
            items.push(Some(context_menu::Item::new(self.label("Select All"), false)));
        }
        let text: Rc<str> = text.into();
        let at = if self.touch.enabled {
            let y = if at.y >= px(60.) { at.y - px(56.) } else { at.y + px(touch_selection::TARGET) };
            point(at.x, y)
        } else { at };
        Some(context_menu::popup_placed(self, "text-menu", at, items, Some(|ui| ui.messages.menu = None), context_menu::Placement::TextSelection, cx, move |ui, copy, _, cx| {
            if copy || !ui.touch.enabled { ui.messages.menu = None; }
            ui.text_menu_choice(view, copy, &text, cx);
        }))
    }

    /// Copies `view`'s selected text, or all of `text` when nothing is selected.
    pub(super) fn copy_selectable(&self, view: TextView, text: &str, cx: &mut Context<Self>) {
        #[cfg(target_os = "android")]
        if let Some(kind) = self.native_reader(view) {
            return android::action(kind, true, text);
        }
        let copied = self.selectable_ref(view).map_or_else(|| text.to_owned(), |s| s.copy_text(text));
        if !copied.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(copied));
        }
    }

    /// SelectableText's menu actions: Copy, or Select All.
    fn text_menu_choice(&mut self, view: TextView, copy: bool, text: &str, cx: &mut Context<Self>) {
        if copy {
            self.copy_selectable(view, text, cx);
        } else {
            self.own_selectable(view, cx).select_all(text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Contact, HOLD, SLOP, Selectable, Unit, overshoot};

    #[test]
    fn a_selection_from_a_wrapped_line_shows_its_handle_on_that_line() {
        use gpui::{point, px};
        let at = |x: f32, y: f32| point(px(x), px(y));
        // The end of the line above has the same index as the wrapped line's start.
        assert_eq!(super::start_tip(at(300., 10.), Some(at(18., 30.)), px(10.)), at(10., 30.));
        assert_eq!(super::start_tip(at(40., 10.), Some(at(48., 10.)), px(10.)), at(40., 10.));
        assert_eq!(super::start_tip(at(40., 10.), None, px(10.)), at(40., 10.));
    }

    #[test]
    fn drags_past_either_edge_overshoot() {
        assert_eq!(overshoot(-12., 0., 100.), -12.);
        assert_eq!(overshoot(50., 0., 100.), 0.);
        assert_eq!(overshoot(130., 0., 100.), 30.);
    }
    use gpui::{Pixels, Point, point, px};
    use std::time::{Duration, Instant};

    #[test]
    fn active_about_scroll_does_not_get_hijacked_by_text_hold_or_release() {
        let report = "Graffitty: 0.0.16\nPlatform: Android";
        let index = |_: Point<Pixels>| 2usize;
        let began = Instant::now();
        let after_hold = began + crate::selectable::HOLD + Duration::from_millis(20);
        let mut selectable = crate::selectable::Selectable::default();
        let list = crate::elastic::ElasticList::default();

        assert!(selectable.touch_began(1, point(px(10.), px(10.)), began, true));
        // Platform recognizer enters an active pull (e.g. 9 pt > 8 pt iOS slop,
        // still below selectable::SLOP = 10 pt).
        assert!(list.pan(point(px(0.), px(9.)), gpui::TouchPhase::Started, 0.));
        assert!(list.scrolling());

        assert!(!selectable.yield_to_scroll(&list).hold_elapsed(1, began, report, &index));
        assert_eq!(selectable.selected(report), None);
        assert_eq!(
            selectable.yield_to_scroll(&list).touch_moved(1, point(px(10.), px(19.)), after_hold, report, &index),
            crate::selectable::Contact::Pass
        );
        assert_eq!(
            selectable.yield_to_scroll(&list).touch_ended(1, after_hold, false, report, &index),
            crate::selectable::Contact::Pass
        );
        assert_eq!(selectable.selected(report), None);
    }

    fn word(text: &str, at: &str) -> Option<String> {
        let mut view = Selectable::default();
        view.press(text, text.find(at).unwrap(), 2);
        view.selected(text).map(|r| text[r].to_owned())
    }

    #[test]
    fn a_held_word_can_cross_lines_before_select_all_and_dismissal() {
        let text = "alpha beta\ngamma delta";
        let mut view = Selectable::default();
        let t = Instant::now();
        assert!(view.touch_began(1, at(72.), t, true));
        assert!(view.hold_elapsed(1, t, text, &index));
        assert_eq!(view.touch_ended(1, t + HOLD, false, text, &index), Contact::Menu);
        assert_eq!(view.copy_text(text), "beta");
        view.move_handle((0, 6), (1, 5));
        assert_eq!(view.copy_text(text), "beta\ngamma");
        view.move_handle((0, 6), (0, 0));
        assert_eq!(view.copy_text(text), "alpha ");
        view.select_all(text);
        assert_eq!(view.selected(text), Some(0..text.len()));
        view.clear();
        assert_eq!(view.selected(text), None);
    }

    #[test]
    fn touch_handles_can_shrink_and_cross_over_multibyte_text() {
        let text = "오류: bad frame";
        let mut view = Selectable::default();
        view.select_all(text);
        view.move_handle((0, 4), (0, 7));
        assert_eq!(view.copy_text(text), "bad");
        view.move_handle((0, 4), (0, 0));
        assert_eq!(view.copy_text(text), "오류: ");
    }

    #[test]
    fn reversing_a_path_drag_and_extending_a_trimmed_line_keep_the_original_unit() {
        let text = "cd ~/project/graffitty-dev; echo $HOME\n  Build 42 (debug)  \nlast line";
        let mut view = Selectable::default();
        view.press(text, text.find("project").unwrap(), 2);
        assert_eq!(view.copy_text(text), "~/project/graffitty-dev");
        assert!(view.drag(text, text.find("echo").unwrap() + 1));
        assert_eq!(view.copy_text(text), "~/project/graffitty-dev; echo");
        assert!(view.drag(text, 1));
        assert_eq!(view.copy_text(text), "cd ~/project/graffitty-dev");
        view.release();
        view.press(text, text.find("42").unwrap(), 3);
        assert_eq!(view.copy_text(text), "Build 42 (debug)");
        assert!(view.drag(text, text.find("last").unwrap()));
        view.release();
        assert_eq!(view.copy_text(text), "Build 42 (debug)  \nlast line");
    }

    #[test]
    fn presses_select_characters_words_and_lines() {
        let text = "Error: bad frame\nsrc/main.rs:12";
        let mut view = Selectable::default();
        view.press(text, 9, 2);
        assert_eq!(view.selected(text).map(|r| &text[r]), Some("bad"));
        view.drag(text, 14);
        assert_eq!(view.selected(text).map(|r| &text[r]), Some("bad frame"));
        view.release();
        assert!(!view.drag(text, 0));
        view.press(text, 20, 3);
        assert_eq!(view.selected(text).map(|r| &text[r]), Some("src/main.rs:12"));
        view.press(text, 3, 1);
        assert_eq!(view.selected(text), None);
        assert_eq!(view.copy_text(text), text);
        view.drag(text, 20);
        assert_eq!(view.copy_text(text), "or: bad frame\nsrc");
        view.select_all(text);
        assert_eq!(view.copy_text(text), text);
        view.clear();
        assert_eq!(view.selected(text), None);
    }

    #[test]
    fn words_follow_terminal_boundaries_in_any_script() {
        assert_eq!(word("open ~/project/graffitty-dev now", "graffitty").as_deref(), Some("~/project/graffitty-dev"));
        // Hangul and CJK are characters, not bytes: the run up to a boundary.
        assert_eq!(word("오류: 연결 실패", "결").as_deref(), Some("연결"));
        assert_eq!(word("오류: 연결 실패", "패").as_deref(), Some("실패"));
        assert_eq!(word("日本語 テキスト", "キ").as_deref(), Some("テキスト"));
        assert_eq!(word("文件(src/主.rs)", "主").as_deref(), Some("src/主.rs"));
        let text = "노드 → 출력\n두 번째";
        let mut view = Selectable::default();
        view.press(text, text.find("출").unwrap(), 2);
        view.extend(text, text.find("번").unwrap());
        assert_eq!(view.copy_text(text), "출력\n두 번째");
    }

    fn at(x: f32) -> Point<Pixels> {
        point(px(x), px(10.))
    }

    /// One glyph per 10 px: "alpha beta gamma".
    fn index(p: Point<Pixels>) -> usize {
        (f32::from(p.x) / 10.) as usize
    }

    const TEXT: &str = "alpha beta gamma";

    #[test]
    fn a_still_hold_selects_its_word_then_drags_by_words() {
        let t = Instant::now();
        let mut view = Selectable::default();
        assert!(view.touch_began(1, at(72.), t, true));
        let early = t + HOLD - Duration::from_millis(1);
        assert_eq!(view.touch_moved(1, at(74.), early, TEXT, &index), Contact::Pass);
        assert_eq!(view.selected(TEXT), None, "nothing before the hold");
        // A stale timer from an earlier finger does nothing.
        assert!(!view.hold_elapsed(1, t - Duration::from_millis(5), TEXT, &index));
        assert!(view.hold_elapsed(1, t, TEXT, &index));
        assert_eq!(view.copy_text(TEXT), "beta");
        assert!(!view.hold_elapsed(1, t, TEXT, &index), "one hold per finger");
        assert_eq!(view.touch_moved(1, at(125.), t + HOLD * 2, TEXT, &index), Contact::Take);
        assert_eq!(view.copy_text(TEXT), "beta gamma");
        assert_eq!(view.touch_ended(1, t + HOLD * 3, false, TEXT, &index), Contact::Menu);
        // Copy takes the selection, not the whole text.
        assert_eq!(view.copy_text(TEXT), "beta gamma");
        // The finger is gone: later contacts pass.
        assert_eq!(view.touch_moved(1, at(10.), t + HOLD * 4, TEXT, &index), Contact::Pass);
    }

    #[test]
    fn moving_first_scrolls_and_a_quick_lift_taps() {
        let t = Instant::now();
        let mut view = Selectable::default();
        view.touch_began(1, at(72.), t, true);
        assert_eq!(view.touch_moved(1, at(72. + SLOP + 1.), t + Duration::from_millis(50), TEXT, &index), Contact::Pass);
        assert!(!view.hold_elapsed(1, t, TEXT, &index), "a scroll never holds");
        assert_eq!(view.touch_moved(1, at(72.), t + HOLD, TEXT, &index), Contact::Pass);
        view.touch_began(2, at(72.), t, true);
        assert_eq!(view.touch_ended(2, t + Duration::from_millis(100), false, TEXT, &index), Contact::Pass);
        assert!(!view.hold_elapsed(2, t, TEXT, &index));
        assert_eq!(view.selected(TEXT), None);
    }

    #[test]
    fn a_late_timer_still_holds() {
        let t = Instant::now();
        let mut view = Selectable::default();
        // Moved within the slop once the hold is due.
        view.touch_began(1, at(72.), t, true);
        assert_eq!(view.touch_moved(1, at(76.), t + HOLD, TEXT, &index), Contact::Take);
        assert_eq!(view.copy_text(TEXT), "beta");
        // Lifted still once the hold is due.
        let mut view = Selectable::default();
        view.touch_began(1, at(15.), t, true);
        assert_eq!(view.touch_ended(1, t + HOLD, false, TEXT, &index), Contact::Menu);
        assert_eq!(view.copy_text(TEXT), "alpha");
    }

    #[test]
    fn a_second_finger_or_a_cancel_stops_the_hold() {
        let t = Instant::now();
        let mut view = Selectable::default();
        view.touch_began(1, at(72.), t, true);
        assert!(!view.touch_began(2, at(300.), t + Duration::from_millis(30), false));
        assert!(!view.hold_elapsed(1, t, TEXT, &index));
        view.touch_began(3, at(72.), t, true);
        assert_eq!(view.touch_ended(3, t + HOLD, true, TEXT, &index), Contact::Pass);
        assert_eq!(view.selected(TEXT), None);
        // A finger elsewhere does not start a hold here.
        assert!(!view.touch_began(4, at(72.), t, false));
        assert!(!view.hold_elapsed(4, t, TEXT, &index));
    }

    #[test]
    fn blur_cancels_old_contacts_and_preserves_selected_text() {
        let t = Instant::now();
        let mut view = Selectable::default();
        view.select_all(TEXT);
        assert!(view.touch_began(1, at(72.), t, true));
        view.cancel_contacts();
        assert!(!view.hold_elapsed(1, t, TEXT, &index));
        assert_eq!(view.copy_text(TEXT), TEXT);
        view.handle = Some((2, (0, 0), at(5.)));
        view.past_edge = Some(at(80.));
        view.cancel_contacts();
        assert!(view.handle.is_none() && view.past_edge.is_none());
        assert!(view.touch_began(3, at(15.), t, true));
        assert!(view.hold_elapsed(3, t, TEXT, &index));
        assert_eq!(view.copy_text(TEXT), "alpha");
    }

    #[test]
    fn a_double_tap_selects_a_word() {
        let mut view = Selectable::default();
        view.press(TEXT, index(at(72.)), 2);
        view.release();
        assert_eq!(view.selection.as_ref().map(|s| s.unit), Some(Unit::Word));
        assert_eq!(view.copy_text(TEXT), "beta");
    }

    #[test]
    fn custom_word_boundaries_override_defaults() {
        let text = "open src/main.rs now";
        let mut view = Selectable::default();
        view.set_word_boundaries(Some(&['/', ' ']));
        view.press(text, text.find("main").unwrap(), 2);
        assert_eq!(view.selected(text).map(|r| &text[r]), Some("main.rs"));
        view.set_word_boundaries(None);
        view.press(text, text.find("main").unwrap(), 2);
        assert_eq!(view.selected(text).map(|r| &text[r]), Some("src/main.rs"));
    }

    #[test]
    fn shortcuts_and_shell_action_interception_match_platform_and_preserve_other_actions() {
        use super::{TextShortcut, intercepts_shell_action, text_shortcut_for};
        use graffitty_client_config::bindings::{Action, Platform};
        use graffitty_client_config::config::resolve_documents;

        let mac_bindings = resolve_documents(vec![], Platform::Macos).unwrap().bindings;
        let linux_bindings = resolve_documents(vec![], Platform::Linux).unwrap().bindings;
        let key = |spec: &'static str| gpui::Keystroke::parse(spec).unwrap();

        // macOS: Cmd+C / Cmd+A copy and select all; Ctrl+C / Alt+Cmd+C / Shift+Cmd+A do not.
        assert_eq!(text_shortcut_for(&key("cmd-c"), &mac_bindings, true), Some(TextShortcut::Copy));
        assert_eq!(text_shortcut_for(&key("cmd-a"), &mac_bindings, true), Some(TextShortcut::SelectAll));
        assert_eq!(text_shortcut_for(&key("ctrl-c"), &mac_bindings, true), None);
        assert_eq!(text_shortcut_for(&key("alt-cmd-c"), &mac_bindings, true), None);
        assert_eq!(text_shortcut_for(&key("shift-cmd-a"), &mac_bindings, true), None);

        // Non-macOS: Ctrl+C / Ctrl+Shift+C copy and Ctrl+A selects all.
        assert_eq!(text_shortcut_for(&key("ctrl-c"), &linux_bindings, false), Some(TextShortcut::Copy));
        assert_eq!(text_shortcut_for(&key("ctrl-shift-c"), &linux_bindings, false), Some(TextShortcut::Copy));
        assert_eq!(text_shortcut_for(&key("ctrl-a"), &linux_bindings, false), Some(TextShortcut::SelectAll));
        assert_eq!(text_shortcut_for(&key("alt-ctrl-a"), &linux_bindings, false), None);

        // ShellCommand interception captures only Copy; other actions bubble to workspace.
        assert!(intercepts_shell_action(Action::Copy));
        assert!(!intercepts_shell_action(Action::Paste));
        assert!(!intercepts_shell_action(Action::ToggleSidePanels));
        assert!(!intercepts_shell_action(Action::FitToPane));

        // Korean warning panel: copies whole text when unselected, selection when selected,
        // and full text again after Select All.
        let warning = "경고: 설정 파일을 읽을 수 없습니다\nsrc/commands.rs:88";
        let mut view = Selectable::default();
        assert_eq!(view.copy_text(warning), warning);
        view.press(warning, warning.find("설정").unwrap(), 2);
        assert_eq!(view.copy_text(warning), "설정");
        view.select_all(warning);
        assert_eq!(view.selected(warning), Some(0..warning.len()));
        assert_eq!(view.copy_text(warning), warning);
    }

    #[test]
    fn text_menu_visibility_requires_matching_view_to_be_rendered() {
        use super::{TextMenuVisibility, TextView, text_menu_visible};

        let none = TextMenuVisibility::default();
        for view in [
            TextView::Messages,
            TextView::Dialog,
            TextView::Notice(7),
            TextView::Delivery(99),
        ] {
            assert!(!text_menu_visible(view, none));
        }

        let messages_only = TextMenuVisibility { messages_visible: true, ..none };
        assert!(text_menu_visible(TextView::Messages, messages_only));
        assert!(!text_menu_visible(TextView::Dialog, messages_only));
        assert!(!text_menu_visible(TextView::Notice(7), messages_only));
        assert!(!text_menu_visible(TextView::Delivery(99), messages_only));

        let dialog_only = TextMenuVisibility { dialog_open: true, ..none };
        assert!(text_menu_visible(TextView::Dialog, dialog_only));
        assert!(!text_menu_visible(TextView::Messages, dialog_only));

        let notice_only = TextMenuVisibility { notice_visible: true, ..none };
        assert!(text_menu_visible(TextView::Notice(7), notice_only));
        assert!(!text_menu_visible(TextView::Delivery(99), notice_only));

        let delivery_only = TextMenuVisibility { delivery_visible: true, ..none };
        assert!(text_menu_visible(TextView::Delivery(99), delivery_only));
        assert!(!text_menu_visible(TextView::Notice(7), delivery_only));
    }
}
