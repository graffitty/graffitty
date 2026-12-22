//! A browser pane's address and find fields as Godot's LineEdits
//! (ChromiumChrome's address, ChromiumFindBar's field): editing keys with
//! undo, the Cut/Copy/Paste menu, and the input method — compositions stay
//! marked in the field, commits replace them, and the soft keyboard's text
//! and deletions land there.
use super::*;
use crate::address_field::{CONTROL_CHARACTERS, Direction, Field, History, KeyEdit, Look};
use std::ops::Range;

/// LineEdit's context menu rows.
#[derive(Clone, Copy, PartialEq, Debug)]
enum MenuAction {
    Emoji,
    Cut,
    Copy,
    Paste,
    SelectAll,
    Clear,
    Undo,
    Redo,
    /// Open the Text Writing Direction or Insert Control Character page.
    Open(Page),
    Direction(Direction),
    DisplayControls,
    Insert(char),
    /// Back from a page to the menu (the in-app menu's pages).
    Back,
}

/// The in-app menu's page: PopupMenu's submenus.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
enum Page {
    #[default]
    Main,
    Direction,
    Controls,
}

/// One menu row: its action, untranslated label, whether it is enabled,
/// and its check (Some) or radio (via `radio`) mark.
struct Row {
    action: MenuAction,
    label: &'static str,
    enabled: bool,
    check: Option<bool>,
    radio: bool,
}

fn row(action: MenuAction, label: &'static str, enabled: bool) -> Option<Row> {
    Some(Row { action, label, enabled, check: None, radio: false })
}

/// LineEdit._generate_context_menu's rows on `page`; Emoji & Symbols only
/// where the system has its picker (macOS).
fn menu_rows(page: Page, history: &History, look: Look) -> Vec<Option<Row>> {
    match page {
        Page::Main => {
            let mut rows = Vec::new();
            if cfg!(target_os = "macos") {
                rows.extend([row(MenuAction::Emoji, "Emoji & Symbols", true), None]);
            }
            rows.extend([
                row(MenuAction::Cut, "Cut", true),
                row(MenuAction::Copy, "Copy", true),
                row(MenuAction::Paste, "Paste", true),
                None,
                row(MenuAction::SelectAll, "Select All", true),
                row(MenuAction::Clear, "Clear", true),
                None,
                row(MenuAction::Undo, "Undo", history.can_undo()),
                row(MenuAction::Redo, "Redo", history.can_redo()),
                None,
                row(MenuAction::Open(Page::Direction), "Text Writing Direction", true),
                None,
                Some(Row { check: Some(look.controls), ..row(MenuAction::DisplayControls, "Display Control Characters", true).unwrap() }),
                row(MenuAction::Open(Page::Controls), "Insert Control Character", true),
            ]);
            rows
        }
        Page::Direction => [
            (Direction::Inherited, "Same as Layout Direction"),
            (Direction::Auto, "Auto-Detect Direction"),
            (Direction::Ltr, "Left-to-Right"),
            (Direction::Rtl, "Right-to-Left"),
        ]
        .into_iter()
        .map(|(direction, label)| Some(Row { check: Some(look.direction == direction), radio: true, ..row(MenuAction::Direction(direction), label, true).unwrap() }))
        .collect(),
        Page::Controls => CONTROL_CHARACTERS.iter().map(|control| control.and_then(|(label, c)| row(MenuAction::Insert(c), label, true))).collect(),
    }
}

thread_local! {
    /// Each pane's address and find field look (LineEdit's own properties).
    static LOOKS: std::cell::RefCell<BTreeMap<(u64, BrowserField), Look>> = Default::default();
    /// The in-app field menu's page.
    static PAGE: std::cell::Cell<Page> = Default::default();
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(super) enum BrowserField {
    Address,
    Find,
}

impl Desktop {
    /// The browser field that takes the input method's text: the focused
    /// pane's address or find field, unless a dialog, the command line or
    /// the tab list has the input.
    pub(super) fn ime_field(&self) -> Option<(u64, BrowserField)> {
        if self.editor.is_some() || self.palette.open || self.tab_menu.open {
            return None;
        }
        let id = self.pane.filter(|id| *id >= pane_id::CHROMIUM_BASE)?;
        if self.address_editing(id) {
            Some((id, BrowserField::Address))
        } else if self.find.has_focus(id) {
            Some((id, BrowserField::Find))
        } else {
            None
        }
    }

    pub(super) fn browser_field(&self, which: BrowserField) -> &Field {
        match which {
            BrowserField::Address => &self.address.field,
            BrowserField::Find => self.find.field(self.find.focused.or(self.pane)),
        }
    }

    fn browser_field_history(&self, which: BrowserField) -> &History {
        match which {
            BrowserField::Address => &self.address.history,
            BrowserField::Find => self.find.history(self.find.focused.or(self.pane)),
        }
    }

    fn browser_field_mut(&mut self, id: u64, which: BrowserField) -> (&mut Field, &mut History) {
        match which {
            BrowserField::Address => (&mut self.address.field, &mut self.address.history),
            BrowserField::Find => self.find.entry_mut(id),
        }
    }

    /// Edits the field with `edit`, undoably; a changed text asks the
    /// address for history or searches the page again, as typing does.
    fn field_edit<R>(&mut self, (id, which): (u64, BrowserField), cx: &mut Context<Self>, edit: impl FnOnce(&mut Field, &mut History) -> R) -> R {
        let (field, history) = self.browser_field_mut(id, which);
        let before = field.clone();
        let result = edit(field, history);
        history.record(&before, field);
        if field.text != before.text {
            match which {
                BrowserField::Address => self.query_history(id, cx),
                BrowserField::Find => self.find_edited(id, cx),
            }
        }
        cx.notify();
        result
    }

    /// The input method's edit.
    pub(super) fn ime_edit(&mut self, target: (u64, BrowserField), cx: &mut Context<Self>, edit: impl FnOnce(&mut Field)) {
        self.field_edit(target, cx, |field, _| edit(field));
    }

    /// A key typed into the focused field; false leaves it to the caller.
    pub(super) fn field_key(&mut self, target: (u64, BrowserField), k: &Keystroke, cx: &mut Context<Self>) -> bool {
        let mac = cfg!(target_os = "macos");
        match self.field_edit(target, cx, |field, history| crate::address_field::edit_key(field, history, k, mac)) {
            KeyEdit::Unhandled => false,
            KeyEdit::Done => true,
            KeyEdit::Copy(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                true
            }
            KeyEdit::Paste => {
                self.field_paste(target, cx);
                true
            }
        }
    }

    fn field_paste(&mut self, target: (u64, BrowserField), cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
            self.field_edit(target, cx, |field, history| crate::address_field::paste(field, history, &text));
        }
    }

    /// Field `which` of pane `id`'s look.
    pub(super) fn field_look(&self, id: u64, which: BrowserField) -> Look {
        LOOKS.with_borrow(|looks| looks.get(&(id, which)).copied().unwrap_or_default())
    }

    fn field_menu_action(&mut self, target: (u64, BrowserField), action: MenuAction, window: &Window, cx: &mut Context<Self>) {
        let look = |f: &dyn Fn(&mut Look)| LOOKS.with_borrow_mut(|looks| f(looks.entry(target).or_default()));
        match action {
            MenuAction::Emoji => window.show_character_palette(),
            MenuAction::Cut | MenuAction::Copy => {
                let cut = action == MenuAction::Cut;
                let text = self.field_edit(target, cx, |field, _| {
                    let text = field.selected_text().to_owned();
                    if cut {
                        field.insert("");
                    }
                    text
                });
                if !text.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            }
            MenuAction::Paste => self.field_paste(target, cx),
            MenuAction::SelectAll => self.field_edit(target, cx, |field, _| field.select_all()),
            MenuAction::Clear => self.field_edit(target, cx, |field, _| {
                field.select_all();
                field.insert("");
            }),
            MenuAction::Undo | MenuAction::Redo => {
                self.field_edit(target, cx, |field, history| history.step(field, action == MenuAction::Redo))
            }
            MenuAction::Direction(direction) => look(&|look| look.direction = direction),
            MenuAction::DisplayControls => look(&|look| look.controls = !look.controls),
            MenuAction::Insert(c) => self.field_edit(target, cx, |field, _| field.insert(&c.to_string())),
            MenuAction::Open(_) | MenuAction::Back => {}
        }
        cx.notify();
    }

    /// The native menu: pages become submenus; tags index `actions`.
    fn native_rows(&self, page: Page, target: (u64, BrowserField), actions: &mut Vec<MenuAction>) -> Vec<gpui::PopupMenuItem> {
        let (id, which) = target;
        menu_rows(page, self.browser_field_history(which), self.field_look(id, which))
            .into_iter()
            .map(|row| match row {
                None => gpui::PopupMenuItem::Separator,
                Some(Row { action: MenuAction::Open(page), label, enabled, .. }) => gpui::PopupMenuItem::Submenu {
                    label: self.label(label),
                    enabled,
                    items: self.native_rows(page, target, actions),
                },
                Some(row) => {
                    actions.push(row.action);
                    gpui::PopupMenuItem::Action {
                        tag: actions.len() - 1,
                        label: self.label(row.label),
                        enabled: row.enabled,
                        checked: row.check == Some(true),
                        icon_svg: None,
                    }
                }
            })
            .collect()
    }

    /// LineEdit's right click (a touch hold, on phones): the field takes
    /// focus, the caret moves to the press unless text is selected, and the
    /// editing menu opens — native on macOS (TerminalApplication._configure_dialog),
    /// else in-app.
    pub(super) fn open_field_menu(&mut self, target: (u64, BrowserField), at: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        let (_, which) = target;
        let mut actions = Vec::new();
        let items = self.native_rows(Page::Main, target, &mut actions);
        let chosen = context_menu::native(at, items, window, cx, move |ui, tag, cx| {
            if let Some(action) = actions.get(tag).copied() {
                ui.field_menu_choice(target, action, cx);
            }
        });
        if !chosen {
            PAGE.set(Page::Main);
            match which {
                BrowserField::Address => self.address.menu = Some(at),
                BrowserField::Find => self.find.menu = Some((target.0, at)),
            }
        }
        cx.notify();
    }

    /// A row chosen outside a window callback: Emoji & Symbols waits for
    /// the next frame of this window.
    fn field_menu_choice(&mut self, target: (u64, BrowserField), action: MenuAction, cx: &mut Context<Self>) {
        let entity = cx.entity();
        let window = self.host_window;
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| {
                entity.update(cx, |ui, cx| ui.field_menu_action(target, action, window, cx));
            });
        });
    }

    /// The in-app editing menu of field `which` in pane `id`, when open.
    pub(super) fn field_menu(&self, (id, which): (u64, BrowserField), cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.pane != Some(id) { return None; }
        let at = match which {
            BrowserField::Address => self.address.menu.filter(|_| self.address_editing(id))?,
            BrowserField::Find => self.find.menu.filter(|(pane, _)| *pane == id && self.find.has_focus(id)).map(|(_, at)| at)?,
        };
        let page = PAGE.get();
        let mut items: Vec<Option<context_menu::Item<MenuAction>>> = Vec::new();
        if page != Page::Main {
            // TouchMenu's pages: the submenu opens in place, behind a Back row.
            items.extend([Some(context_menu::Item::new(format!("‹ {}", self.label("Back")), MenuAction::Back)), None]);
        }
        items.extend(menu_rows(page, self.browser_field_history(which), self.field_look(id, which)).into_iter().map(|row| {
            row.map(|row| {
                let label = match row.action {
                    MenuAction::Open(_) => format!("{} ›", self.label(row.label)),
                    _ => self.label(row.label),
                };
                let item = context_menu::Item::new(label, row.action).disabled(!row.enabled);
                match row.check {
                    Some(checked) if row.radio => item.radio(checked),
                    Some(checked) => item.check(checked),
                    None => item,
                }
            })
        }));
        let close: fn(&mut Desktop) = match which {
            BrowserField::Address => |ui| ui.address.menu = None,
            BrowserField::Find => |ui| ui.find.menu = None,
        };
        Some(context_menu::popup_closing(self, "browser-field-menu", at, items, Some(close), cx, move |ui, action, window, cx| {
            match action {
                MenuAction::Open(page) => PAGE.set(page),
                MenuAction::Back => PAGE.set(Page::Main),
                action => {
                    close(ui);
                    ui.field_menu_action((id, which), action, window, cx);
                }
            }
            cx.notify();
        }))
    }

    pub(super) fn ime_field_text(&self, which: BrowserField, range: Range<usize>, actual: &mut Option<Range<usize>>) -> Option<String> {
        let (text, range) = self.browser_field(which).utf16_text(range);
        *actual = Some(range);
        Some(text)
    }

    pub(super) fn ime_field_selection(&self, which: BrowserField) -> UTF16Selection {
        let (range, reversed) = self.browser_field(which).utf16_selection();
        UTF16Selection { range, reversed }
    }

    /// The caret in window coordinates, where the input method's candidate
    /// window opens.
    pub(super) fn ime_field_caret(&self, which: BrowserField, window: &Window) -> Option<Bounds<Pixels>> {
        // Layout rounds the line box to device pixels. Shape with the exact
        // displayed size, including when the IME has edited text since paint.
        let (field, scroll, bounds, font_size, semibold, id) = match which {
            BrowserField::Address => {
                let a = &self.address;
                (&a.field, a.scroll.get(), a.bounds.get(), a.font_size.get(), true, a.pane?)
            }
            BrowserField::Find => {
                let id = self.find.focused.or(self.pane)?;
                let f = self.find.panes.get(&id)?;
                (&f.field, f.scroll.get(), f.bounds.get(), f.font_size.get(), false, id)
            }
        };
        if bounds.is_empty() || font_size <= px(0.) {
            return None;
        }
        let line = browser::field_line(&field.text, self.field_look(id, which), font_size, semibold, window);
        let caret = f32::from(line.x_for_index(field.caret));
        Some(browser::field_caret(bounds, caret, scroll))
    }

    /// The input method's handler over an edited browser field.
    pub(super) fn field_input(&self, kind: gpui::TextInputKind, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let focus = self.focus.clone();
        let entity = cx.entity();
        canvas(|_, _, _| (), move |bounds, _, window, cx| {
            window.handle_input(&focus, ElementInputHandler::new(bounds.intersect(&window.content_mask().bounds), entity).kind(kind), cx)
        })
        .absolute()
        .size_full()
    }
}
