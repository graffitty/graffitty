//! Touch selection in text we draw and a person edits: boxes of several
//! lines and the dictation draft. One-line boxes use the phone's own field.
//!
//! - A hold selects a word and goes on selecting as the finger moves.
//! - Handles at both ends move either one.
//! - A pill offers Cut, Copy, Paste and Select All. In an empty text, only Paste.
use super::*;
use crate::address_field::Field;
use crate::rename::DeskText;
use crate::selectable::{Contact, HOLD, Selectable, selection_handles};
use crate::text_box::{self, MenuAction};
use gpui::{TextLayout, TouchEvent, TouchPhase};
use std::ops::Range;

/// The pill's popup name.
pub(crate) const PILL: &str = "draft-menu";

/// The text a finger edits.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Draft {
    /// The open dialog's box.
    Editor,
    Dictation,
}

#[derive(Default)]
pub(crate) struct DraftTouch {
    draft: Option<Draft>,
    selectable: Selectable,
    menu: Option<Pill>,
}

/// The open pill. A text or selection changed by the keyboard closes it.
struct Pill {
    at: Point<Pixels>,
    selection: Range<usize>,
    length: usize,
}

impl DraftTouch {
    pub(crate) fn open(&self) -> bool {
        self.menu.is_some()
    }

    fn take(&mut self, draft: Draft) {
        if self.draft != Some(draft) {
            *self = Self { draft: Some(draft), ..Self::default() };
        }
    }
}

/// The field follows the touch selection; the caret is the end that moves.
fn adopt(field: &mut Field, selected: Range<usize>, fixed: Option<usize>) {
    field.marked = None;
    (field.anchor, field.caret) = if fixed == Some(selected.end) { (selected.end, selected.start) } else { (selected.start, selected.end) };
}

/// The pill's rows for a text of `length` with `selected` bytes.
fn rows(length: usize, selected: &Range<usize>) -> Vec<(MenuAction, &'static str)> {
    let mut rows = Vec::new();
    if !selected.is_empty() {
        rows.extend([(MenuAction::Cut, "Cut"), (MenuAction::Copy, "Copy")]);
    }
    rows.push((MenuAction::Paste, "Paste"));
    if length > 0 && *selected != (0..length) {
        rows.push((MenuAction::SelectAll, "Select All"));
    }
    rows
}

impl Desktop {
    fn draft_field(&self, draft: Draft) -> Option<&Field> {
        match draft {
            Draft::Editor => self.editor_field(),
            Draft::Dictation => self.dictation.editable().then_some(&self.dictation.draft),
        }
    }

    fn draft_field_mut(&mut self, draft: Draft) -> Option<&mut Field> {
        match draft {
            Draft::Editor => self.editor_field_mut(),
            Draft::Dictation => self.dictation.editable().then_some(&mut self.dictation.draft),
        }
    }

    /// The touch selection, brought up to date with what the keyboard did.
    fn draft_selectable(&mut self, draft: Draft) -> Option<&mut Selectable> {
        let field = self.draft_field(draft)?;
        let (text, range) = (field.text.clone(), field.selection());
        self.draft_touch.take(draft);
        self.draft_touch.selectable.show(&text, range);
        Some(&mut self.draft_touch.selectable)
    }

    /// Hands a touch selection to the field.
    fn adopt_draft(&mut self, draft: Draft) {
        let Some(text) = self.draft_field(draft).map(|field| field.text.clone()) else { return };
        let selectable = &self.draft_touch.selectable;
        let Some(selected) = selectable.selected(&text) else { return };
        let fixed = selectable.fixed_end(&text);
        if let Some(field) = self.draft_field_mut(draft) {
            adopt(field, selected, fixed);
        }
    }

    fn show_draft_menu(&mut self, draft: Draft, at: Option<Point<Pixels>>) {
        let state = self.draft_field(draft).map(|field| (field.selection(), field.text.len()));
        self.draft_touch.menu = at.zip(state).map(|(at, (selection, length))| Pill { at, selection, length });
    }

    pub(crate) fn close_draft_menu(&mut self) {
        self.draft_touch.menu = None;
    }

    /// What a touch screen adds to the drawn text: the hold, the handles
    /// and the pill. The parent is positioned and as large as what shows.
    pub(crate) fn draft_touch_layer(&self, draft: Draft, layout: TextLayout, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.touch.enabled {
            return None;
        }
        let field = self.draft_field(draft)?;
        let (text, selected): (Rc<str>, _) = (field.text.as_str().into(), field.selection());
        let focused = draft == Draft::Editor || self.dictation.bar_focused();
        let handles = (focused && !selected.is_empty()).then(|| {
            selection_handles(layout.clone(), text.clone(), selected, cx.weak_entity(),
                move |ui: &mut Self| ui.draft_selectable(draft),
                move |ui, at| {
                    ui.adopt_draft(draft);
                    ui.show_draft_menu(draft, at);
                })
        });
        let owner = cx.weak_entity();
        let contacts = canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |_, hitbox, window, _| {
                window.on_mouse_event(move |e: &TouchEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble {
                        return;
                    }
                    let over = e.phase == TouchPhase::Started && hitbox.is_hovered(window);
                    let claimed = owner.update(cx, |ui, cx| ui.draft_contact(draft, e, over, &text, &layout, window, cx)).unwrap_or(false);
                    if claimed {
                        cx.stop_propagation();
                    }
                });
            },
        )
        .absolute()
        .inset_0();
        let menu = self.draft_menu(draft, cx);
        Some(div().absolute().inset_0().child(contacts).children(handles).children(menu).into_any_element())
    }

    #[allow(clippy::too_many_arguments)]
    fn draft_contact(&mut self, draft: Draft, e: &TouchEvent, over: bool, text: &Rc<str>, layout: &TextLayout, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let now = std::time::Instant::now();
        // The drawn text holds the composition. Once committed, the field does too.
        let mut text = text.clone();
        if over && draft == Draft::Editor && self.composition.pending().is_some() {
            self.commit_active_preedit(window, cx);
            let Some(field) = self.draft_field(draft).filter(|field| field.text == layout.text()) else { return false };
            text = field.text.as_str().into();
        }
        let index = byte_at(layout, text.len());
        if e.phase == TouchPhase::Started {
            if self.draft_selectable(draft).is_some_and(|s| s.touch_began(e.id.0, e.position, now, over)) {
                let (id, at, text) = (e.id, e.position, text.clone());
                cx.spawn_in(window, async move |ui, cx| {
                    cx.background_executor().timer(HOLD).await;
                    let _ = ui.update_in(cx, |ui, window, cx| {
                        if ui.draft_touch.draft == Some(draft) && ui.draft_touch.selectable.hold_elapsed(id.0, now, &text, &index) {
                            ui.took_draft_touch(draft, id, window, cx);
                            if text.is_empty() {
                                ui.show_draft_menu(draft, Some(at));
                            }
                        }
                    });
                })
                .detach();
            }
            return false;
        }
        if self.draft_touch.draft != Some(draft) {
            return false;
        }
        let selectable = &mut self.draft_touch.selectable;
        let contact = match e.phase {
            TouchPhase::Moved => selectable.touch_moved(e.id.0, e.position, now, &text, &index),
            TouchPhase::Ended | TouchPhase::Cancelled => selectable.touch_ended(e.id.0, now, e.phase == TouchPhase::Cancelled, &text, &index),
            _ => return false,
        };
        if contact == Contact::Pass {
            return false;
        }
        self.took_draft_touch(draft, e.id, window, cx);
        if contact == Contact::Menu {
            self.show_draft_menu(draft, Some(e.position));
        }
        true
    }

    /// The text selects with this finger: no tap, scroll or right click.
    fn took_draft_touch(&mut self, draft: Draft, id: gpui::TouchId, window: &mut Window, cx: &mut Context<Self>) {
        window.cancel_touch(id);
        match draft {
            Draft::Editor => {
                self.commit_active_preedit(window, cx);
            }
            Draft::Dictation => self.dictation.focused = true,
        }
        self.adopt_draft(draft);
        if cfg!(any(target_os = "ios", target_os = "android")) && !window.is_soft_keyboard_visible() {
            window.set_soft_keyboard_visible(true);
        }
        cx.notify();
    }

    fn draft_menu(&self, draft: Draft, cx: &mut Context<Self>) -> Option<AnyElement> {
        let field = self.draft_field(draft)?;
        let pill = self.draft_touch.menu.as_ref().filter(|pill| {
            self.draft_touch.draft == Some(draft) && pill.selection == field.selection() && pill.length == field.text.len()
        })?;
        let items = rows(pill.length, &pill.selection).into_iter()
            .map(|(action, name)| Some(context_menu::Item::new(self.label(name), action)))
            .collect();
        // Above the finger, or below the handles near the window's top.
        let y = if pill.at.y >= px(60.) { pill.at.y - px(56.) } else { pill.at.y + px(touch_selection::TARGET) };
        Some(context_menu::popup_placed(self, PILL, point(pill.at.x, y), items, Some(Self::close_draft_menu),
            context_menu::Placement::TextSelection, cx, move |ui, action, _, cx| ui.choose_draft_action(draft, action, cx)))
    }

    fn choose_draft_action(&mut self, draft: Draft, action: MenuAction, cx: &mut Context<Self>) {
        let at = self.draft_touch.menu.take().map(|pill| pill.at);
        match draft {
            Draft::Editor => text_box::choose(self, &DeskText::Editor, action, cx),
            Draft::Dictation => self.dictation_menu_action(action, cx),
        }
        match action {
            // The whole text can still be cut or copied.
            MenuAction::SelectAll => self.show_draft_menu(draft, at),
            // Copied: the handles go.
            MenuAction::Copy => {
                if let Some(field) = self.draft_field_mut(draft) {
                    field.caret = field.selection().end;
                    field.anchor = field.caret;
                }
            }
            _ => {}
        }
        cx.notify();
    }
}

fn byte_at(layout: &TextLayout, length: usize) -> impl Fn(Point<Pixels>) -> usize + 'static {
    let layout = layout.clone();
    move |at| layout.index_for_position(at).unwrap_or_else(|i| i).min(length)
}

#[cfg(test)]
mod tests {
    use super::{MenuAction, adopt, rows};
    use crate::address_field::Field;
    use crate::selectable::Selectable;

    #[test]
    fn the_pill_offers_what_the_text_allows() {
        let names = |length, selected| rows(length, &selected).into_iter().map(|(action, _)| action).collect::<Vec<_>>();
        assert_eq!(names(0, 0..0), [MenuAction::Paste]);
        assert_eq!(names(9, 3..3), [MenuAction::Paste, MenuAction::SelectAll]);
        assert_eq!(names(9, 3..5), [MenuAction::Cut, MenuAction::Copy, MenuAction::Paste, MenuAction::SelectAll]);
        assert_eq!(names(9, 0..9), [MenuAction::Cut, MenuAction::Copy, MenuAction::Paste]);
    }

    #[test]
    fn the_keyboard_edits_what_the_finger_selected() {
        let mut field = Field::new("하나 둘\n셋".into());
        let mut touch = Selectable::default();
        touch.press(&field.text, 8, 2);
        let selected = touch.selected(&field.text).unwrap();
        adopt(&mut field, selected.clone(), None);
        assert_eq!((field.selected_text(), field.caret), ("둘", selected.end));
        // The start handle moves the caret with it.
        adopt(&mut field, 0..selected.end, Some(selected.end));
        assert_eq!((field.selected_text(), field.caret), ("하나 둘", 0));
        // The keyboard moved the caret: the touch selection follows.
        touch.show(&field.text, 3..3);
        assert_eq!(touch.selected(&field.text), None);
    }
}
