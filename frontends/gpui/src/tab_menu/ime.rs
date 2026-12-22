//! The input method composes in the tab menu's search (TabMenu.search is a
//! LineEdit): marked text, commits and the candidate window's caret.
use super::*;
use crate::address_field::Field;

impl Desktop {
    /// The search field while the tab menu owns typing.
    pub(crate) fn tab_menu_ime(&self) -> Option<&Field> {
        (self.tab_menu.open && self.editor.is_none() && !self.palette.open).then_some(&self.tab_menu.field)
    }

    /// Edits the search for the input method; a changed query filters again.
    pub(crate) fn tab_menu_ime_edit(&mut self, edit: impl FnOnce(&mut Field), cx: &mut Context<Self>) {
        let before = self.tab_menu.field.clone();
        edit(&mut self.tab_menu.field);
        if self.tab_menu.field.text != before.text {
            self.tab_menu.history.record(&before, &self.tab_menu.field);
            self.refresh_tab_menu(true);
        }
        cx.notify();
    }

    /// The caret in window coordinates, where the candidate window opens.
    pub(crate) fn tab_menu_ime_caret(&self, window: &Window) -> Option<Bounds<Pixels>> {
        let bounds = self.tab_menu.field_bounds.get();
        if bounds.size.height <= px(0.) {
            return None;
        }
        let text: SharedString = self.tab_menu.field.text.clone().into();
        let run = TextRun { len: text.len(), font: font(STRIP_FONT), color: rgb(0xdfdfdf).into(), background_color: None, underline: None, strikethrough: None };
        let line = window.text_system().shape_line(text, px(FONT_SIZE), &[run], None);
        let x = line.x_for_index(self.tab_menu.field.caret) - px(self.tab_menu.field_scroll.get());
        Some(Bounds::new(point(bounds.origin.x + x, bounds.origin.y), size(px(1.), bounds.size.height)))
    }
}
