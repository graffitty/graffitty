//! DictationBar's TextEdit: once the microphone has drained, the transcript
//! takes a caret, a selection and the keyboard (Dictation.gd:_preview_input,
//! _input, _refresh; DictationBar.gd:build_preview).
//!
//! - A tap places the caret (two select a word, three everything), a drag
//!   selects, and the soft keyboard opens.
//! - Right-click or a long press opens Cut / Copy / Paste.
//! - Enter sends the draft as it stands, Shift+Enter adds a line, Esc discards.
//! - An edit while the server is still finishing drops its late transcript.
//! - A press outside the bar drops focus. While focused the transcript takes
//!   every key: nothing reaches the terminal or the menu shortcuts.
use super::*;
use crate::address_field::{KeyEdit, edit_key};
use std::ops::Range;

/// TextEdit's menu rows (Godot's default: Cut, Copy, Paste | Select All,
/// Clear | Undo, Redo).
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum MenuAction {
    Cut,
    Copy,
    Paste,
    SelectAll,
    Clear,
    Undo,
    Redo,
}

const MENU: [Option<(MenuAction, &str)>; 9] = [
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

impl Dictation {
    /// DictationBar's `preview.editable`: not while the microphone records or
    /// drains, nor once sent.
    pub(crate) fn editable(&self) -> bool {
        !self.delivering() && self.capture.as_ref().is_none_or(Capture::drained)
    }

    /// Dictation.owns_keyboard: the key dialog is open, or the bar is up
    /// and its transcript has focus.
    pub(crate) fn owns_keyboard(&self) -> bool {
        self.key_form.is_some() || self.bar_focused()
    }

    /// The bar is up and its transcript has focus.
    pub(crate) fn bar_focused(&self) -> bool {
        self.focused && self.shown()
    }

    /// Close the dictation bar's open text context menu, if any.
    pub(crate) fn dismiss_menu(&mut self) -> bool {
        self.menu.take().is_some()
    }

    /// One undoable edit. A changed text while the server is still finishing
    /// drops its late transcript (Dictation._cancel_pending_result).
    fn edit<R>(&mut self, edit: impl FnOnce(&mut Field, &mut History) -> R) -> R {
        let before = self.draft.clone();
        let result = edit(&mut self.draft, &mut self.history);
        self.history.record(&before, &self.draft);
        if self.draft.text != before.text {
            self.draft_copied = false;
            if self.capture.is_some() {
                self.end_capture();
                self.submit = None;
                self.clear_keyboard_stop();
            }
        }
        result
    }

    /// Commit any active IME composition (e.g. composing Hangul) in place so
    /// the composed characters stay in the draft when a dictation shortcut runs.
    pub(super) fn preserve_composition(&mut self) -> bool {
        self.draft.marked.take().is_some()
    }

    /// The input method's selection (UTF-16) in what the keyboard types
    /// into: the key dialog's key, else the transcript. The iOS editor and
    /// Android keyboards move the caret and select this way.
    #[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
    ///
    /// Inside the composition the keyboard keeps composing; anywhere else the
    /// composition stays as typed text, so the next commit replaces the new
    /// selection rather than the old composition. A covered key (its model
    /// list open) takes no selection, as it takes no text.
    pub(crate) fn select_typed(&mut self, range: Range<usize>) {
        let field = match self.key_form.as_mut() {
            Some(form) if form.model_open() => return,
            Some(form) => &mut form.key,
            None => &mut self.draft,
        };
        let (start, end) = (range.start.min(range.end), range.start.max(range.end));
        if field.utf16_marked().is_none_or(|marked| start < marked.start || end > marked.end) {
            field.marked = None;
        }
        field.select_units(range);
    }

    /// The input method's committed text into the transcript, line breaks
    /// kept. False for a bare line break from the keyboard's Enter, which
    /// sends instead (nothing changes).
    fn commit_typed(&mut self, range: Option<Range<usize>>, text: &str) -> bool {
        if text == "\n" && range.is_none() && self.draft.marked.is_none() {
            return false;
        }
        let text = text.replace("\r\n", "\n");
        let mut lines = text.split('\n');
        let first = lines.next().unwrap_or_default().to_owned();
        self.edit(|field, _| field.commit(range, &first));
        for line in lines {
            self.insert_lines(&format!("\n{line}"));
        }
        true
    }

    /// TextEdit's insert: unlike a LineEdit, line breaks stay.
    fn insert_lines(&mut self, text: &str) {
        let text = text.replace("\r\n", "\n");
        self.edit(|field, _| {
            for (i, line) in text.split('\n').enumerate() {
                if i > 0 {
                    let at = field.selection();
                    field.text.replace_range(at.clone(), "\n");
                    field.caret = at.start + 1;
                    field.anchor = field.caret;
                }
                field.insert(line);
            }
        });
    }
}

/// What a key does to the focused transcript.
#[derive(Debug, PartialEq)]
enum Key {
    Ignore,
    Send,
    Discard,
    Edit(KeyEdit),
}

/// Whether `k` matches a direct (non-prefix) `ToggleDictation` shortcut.
pub(super) fn is_toggle_dictation_shortcut(
    bindings: &graffitty_client_config::bindings::ResolvedBindings,
    k: &Keystroke,
) -> bool {
    let shortcut = graffitty_client_config::bindings::Shortcut {
        prefix: false,
        chord: crate::commands::key_chord(k),
    };
    bindings.action_for(&shortcut)
        == Some(graffitty_client_config::bindings::Action::ToggleDictation)
}

/// Dictation._preview_input and _input: Enter (not Shift+Enter) sends, Esc
/// discards, Shift+Enter breaks the line; the rest edits as TextEdit does.
fn key(dictation: &mut Dictation, k: &Keystroke, action: input::KeyAction, mac: bool) -> Key {
    if action == input::KeyAction::Release {
        return Key::Ignore;
    }
    match k.key.as_str() {
        "enter" if !k.modifiers.shift => {
            if action == input::KeyAction::Press { Key::Send } else { Key::Ignore }
        }
        "enter" => {
            dictation.insert_lines("\n");
            Key::Edit(KeyEdit::Done)
        }
        "escape" => {
            if action == input::KeyAction::Press { Key::Discard } else { Key::Ignore }
        }
        _ => Key::Edit(dictation.edit(|field, history| edit_key(field, history, k, mac))),
    }
}

impl Desktop {
    /// The transcript took a tap at `index` (byte offset): it takes focus and
    /// the soft keyboard (TextEdit's gui_input on a phone).
    pub(super) fn focus_dictation(&mut self, index: usize, clicks: usize, extend: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.dictation.editable() {
            return;
        }
        self.dictation.focused = true;
        self.dictation.draft.press(index, clicks, extend);
        if cfg!(any(target_os = "ios", target_os = "android")) && !window.is_soft_keyboard_visible() {
            window.set_soft_keyboard_visible(true);
        }
        cx.notify();
    }

    /// Dictation._input: a press outside the bar releases its focus.
    pub(super) fn blur_dictation(&mut self, cx: &mut Context<Self>) {
        if self.dictation.focused && self.dictation.menu.is_none() {
            self.dictation.focused = false;
            self.dictation.draft.marked = None;
            cx.notify();
        }
    }

    /// A key while the transcript has focus; it takes every key.
    pub(crate) fn dictation_key(
        &mut self,
        k: &Keystroke,
        action: input::KeyAction,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if action == input::KeyAction::Release {
            return Ok(());
        }
        if self.dictation.key_form.is_some() {
            let command = if cfg!(target_os = "macos") { k.modifiers.platform } else { k.modifiers.control };
            let was_open_models = self
                .dictation
                .key_form
                .as_ref()
                .is_some_and(crate::servers::key_form::KeyForm::model_open);
            let was_saving = self
                .dictation
                .key_form
                .as_ref()
                .is_some_and(crate::servers::key_form::KeyForm::saving);
            crate::servers::key_form::key(self, k, action, command, cx);
            let now_open_models = self
                .dictation
                .key_form
                .as_ref()
                .is_some_and(crate::servers::key_form::KeyForm::model_open);
            let now_saving = self
                .dictation
                .key_form
                .as_ref()
                .is_some_and(crate::servers::key_form::KeyForm::saving);
            if action == input::KeyAction::Press
                && crate::servers::key_form::holds_key_after_press(
                    &k.key,
                    was_open_models,
                    now_open_models,
                    was_saving,
                    now_saving,
                )
            {
                self.held.insert(k.key.clone());
            }
            return Ok(());
        }
        if is_toggle_dictation_shortcut(&self.settings.bindings, k) {
            if action != input::KeyAction::Press {
                return Ok(());
            }
            // Swallow key repeats while held; `main.rs` clears `self.held` on key release.
            if !self.held.insert(k.key.clone()) {
                return Ok(());
            }
            if self.dictation.mic_press() == Press::Ignore {
                return Ok(());
            }
            if self.dictation.preserve_composition() {
                #[cfg(target_os = "macos")]
                crate::ime::discard_macos_marked_text(cx);
            }
            let result = self.toggle_dictation(cx);
            cx.notify();
            return result;
        }
        let result = match key(&mut self.dictation, k, action, cfg!(target_os = "macos")) {
            Key::Ignore => Ok(()),
            Key::Send => {
                if self.dictation.preserve_composition() {
                    #[cfg(target_os = "macos")]
                    crate::ime::discard_macos_marked_text(cx);
                }
                let result = self.finish_dictation(false, cx);
                if self.dictation.closing_async() {
                    self.held.insert(k.key.clone());
                }
                result
            }
            Key::Discard => {
                self.cancel_dictation(cx);
                if self.dictation.closing_async() {
                    self.held.insert(k.key.clone());
                }
                Ok(())
            }
            Key::Edit(KeyEdit::Copy(text)) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                Ok(())
            }
            Key::Edit(KeyEdit::Paste) => {
                self.paste_dictation(cx);
                Ok(())
            }
            Key::Edit(_) => Ok(()),
        };
        cx.notify();
        result
    }

    fn paste_dictation(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) {
            self.dictation.insert_lines(&text);
        }
    }

    fn dictation_menu_action(&mut self, action: MenuAction, cx: &mut Context<Self>) {
        match action {
            MenuAction::Cut | MenuAction::Copy => {
                let cut = action == MenuAction::Cut;
                let text = self.dictation.edit(|field, _| {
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
            MenuAction::Paste => self.paste_dictation(cx),
            MenuAction::SelectAll => self.dictation.draft.select_all(),
            MenuAction::Clear => self.dictation.edit(|field, _| {
                field.select_all();
                field.insert("");
            }),
            MenuAction::Undo | MenuAction::Redo => {
                self.dictation.edit(|field, history| history.step(field, action == MenuAction::Redo))
            }
        }
        cx.notify();
    }

    /// TextEdit's right click or long press: focus, the caret at the press
    /// unless text is selected, then the editing menu — native on macOS,
    /// else in-app.
    pub(super) fn open_dictation_menu(&mut self, index: usize, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.dictation.editable() {
            return;
        }
        self.dictation.focused = true;
        if self.dictation.draft.selection().is_empty() {
            self.dictation.draft.press(index, 1, false);
        }
        let rows = self.dictation_menu_rows();
        let items = rows
            .iter()
            .map(|row| match row {
                None => gpui::PopupMenuItem::Separator,
                Some((action, label, enabled)) => context_menu::action(*action as usize, self.label(label), *enabled),
            })
            .collect();
        let chosen = context_menu::native(at, items, window, cx, move |ui, tag, cx| {
            if let Some((action, _)) = MENU.iter().flatten().find(|(action, _)| *action as usize == tag) {
                ui.dictation_menu_action(*action, cx);
            }
        });
        if !chosen {
            self.dictation.menu = Some(at);
        }
        cx.notify();
    }

    fn dictation_menu_rows(&self) -> Vec<Option<(MenuAction, &'static str, bool)>> {
        let selected = !self.dictation.draft.selection().is_empty();
        MENU.iter()
            .map(|row| {
                row.map(|(action, label)| {
                    let enabled = match action {
                        MenuAction::Cut | MenuAction::Copy => selected,
                        MenuAction::Undo => self.dictation.history.can_undo(),
                        MenuAction::Redo => self.dictation.history.can_redo(),
                        _ => true,
                    };
                    (action, label, enabled)
                })
            })
            .collect()
    }

    /// The in-app editing menu, when open.
    pub(super) fn dictation_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let at = self.dictation.menu?;
        let items = self
            .dictation_menu_rows()
            .into_iter()
            .map(|row| row.map(|(action, label, enabled)| context_menu::Item::new(self.label(label), action).disabled(!enabled)))
            .collect();
        Some(context_menu::popup_closing(self, "dictation-menu", at, items, Some(|ui| ui.dictation.menu = None), cx, |ui, action, _, cx| {
            ui.dictation.menu = None;
            ui.dictation_menu_action(action, cx);
        }))
    }

    // The input method's view of the focused transcript (ime.rs).

    pub(crate) fn dictation_ime_text(&self, range: Range<usize>, actual: &mut Option<Range<usize>>) -> Option<String> {
        let (text, range) = self.dictation.typed().utf16_text(range);
        *actual = Some(range);
        Some(text)
    }

    pub(crate) fn dictation_ime_selection(&self) -> UTF16Selection {
        let (range, reversed) = self.dictation.typed().utf16_selection();
        UTF16Selection { range, reversed }
    }

    pub(crate) fn dictation_ime_marked(&self) -> Option<Range<usize>> {
        self.dictation.typed().utf16_marked()
    }

    pub(crate) fn dictation_ime_unmark(&mut self, cx: &mut Context<Self>) {
        match self.dictation.key_form.as_mut() {
            Some(form) => form.key.marked = None,
            None => self.dictation.draft.marked = None,
        }
        cx.notify();
    }

    /// Committed text; a bare line break from the keyboard's Enter sends,
    /// as the Enter key does.
    pub(crate) fn dictation_ime_commit(&mut self, range: Option<Range<usize>>, text: &str, cx: &mut Context<Self>) {
        if self.key_form_commit(range.clone(), text, cx) {
            return;
        }
        if !self.dictation.commit_typed(range, text) {
            let result = self.finish_dictation(false, cx);
            self.result(result, cx);
            return;
        }
        cx.notify();
    }

    pub(crate) fn dictation_ime_mark(&mut self, range: Option<Range<usize>>, text: &str, selected: Option<Range<usize>>, cx: &mut Context<Self>) {
        match self.dictation.key_form.as_mut() {
            Some(form) => form.key.mark(range, text, selected),
            None => self.dictation.edit(|field, _| field.mark(range, text, selected)),
        }
        cx.notify();
    }

    /// The caret in window coordinates, for the candidate window.
    pub(crate) fn dictation_ime_caret(&self) -> Option<Bounds<Pixels>> {
        if let Some(form) = &self.dictation.key_form {
            return Some(form.key_bounds());
        }
        let at = self.dictation.preview.caret_at(self.dictation.draft.caret)?;
        Some(Bounds::new(at, size(px(1.), px(preview::LINE))))
    }
}

#[cfg(test)]
mod tests {
    use super::{Capture, Dictation, Field, Key, RECORD, key};
    use crate::address_field::KeyEdit;
    use std::sync::{Arc, atomic::AtomicU8};

    fn stroke(chord: &'static str) -> gpui::Keystroke {
        gpui::Keystroke::parse(chord).unwrap()
    }

    fn draft(text: &str) -> Dictation {
        Dictation { draft: Field::new(text.into()), focused: true, ..Dictation::default() }
    }

    #[test]
    fn the_input_methods_selection_reaches_the_transcript_and_its_replacement_spans_lines() {
        // The iOS editor selects across the line break, then pastes over it.
        let mut dictation = draft("one\ntwo");
        dictation.select_typed(2..6);
        assert_eq!(dictation.typed().utf16_selection(), (2..6, false));
        assert!(dictation.commit_typed(None, "X"));
        assert_eq!(dictation.draft.text, "onXo");
        // A caret move alone selects nothing.
        dictation.select_typed(1..1);
        assert_eq!(dictation.typed().utf16_selection(), (1..1, false));
    }

    #[test]
    fn a_multiline_selection_in_utf16_units_takes_a_multiline_commit() {
        // UTF-16: 가 1, 😀 2, line break 1, 둘 1. Select the emoji and the break.
        let mut dictation = draft("가😀\n둘");
        dictation.select_typed(1..4);
        assert_eq!(dictation.draft.selected_text(), "😀\n");
        assert!(dictation.commit_typed(None, "a\r\nb"));
        assert_eq!(dictation.draft.text, "가a\nb둘");
        assert_eq!(dictation.typed().utf16_selection(), (4..4, false), "the caret follows the commit");
        // The keyboard's bare Enter sends and leaves the text alone.
        assert!(!dictation.commit_typed(None, "\n"));
        assert_eq!(dictation.draft.text, "가a\nb둘");
    }

    #[test]
    fn selecting_inside_the_composition_keeps_it_and_outside_ends_it() {
        let mut dictation = draft("ab");
        dictation.draft.mark(None, "하", None);
        assert_eq!(dictation.typed().utf16_marked(), Some(2..3));
        // The keyboard moves within its composition: it keeps composing.
        dictation.select_typed(3..2);
        assert_eq!(dictation.typed().utf16_marked(), Some(2..3));
        assert!(dictation.commit_typed(None, "한"));
        assert_eq!(dictation.draft.text, "ab한");
        // A selection elsewhere leaves the composition as typed text, and
        // the commit replaces that selection, not the old composition.
        dictation.draft.mark(None, "글", None);
        dictation.select_typed(0..1);
        assert_eq!(dictation.typed().utf16_marked(), None);
        assert!(dictation.commit_typed(None, "X"));
        assert_eq!(dictation.draft.text, "Xb한글");
    }

    #[test]
    fn enter_sends_shift_enter_breaks_the_line_and_escape_discards() {
        use graffitty_client_core::input::KeyAction;
        let mut dictation = draft("ls");
        assert_eq!(key(&mut dictation, &stroke("enter"), KeyAction::Press, false), Key::Send);
        assert_eq!(key(&mut dictation, &stroke("enter"), KeyAction::Repeat, false), Key::Ignore);
        assert_eq!(key(&mut dictation, &stroke("enter"), KeyAction::Release, false), Key::Ignore);
        assert_eq!(key(&mut dictation, &stroke("shift-enter"), KeyAction::Press, false), Key::Edit(KeyEdit::Done));
        assert_eq!(dictation.draft.text, "ls\n");
        assert_eq!(key(&mut dictation, &stroke("escape"), KeyAction::Press, false), Key::Discard);
        assert_eq!(key(&mut dictation, &stroke("escape"), KeyAction::Repeat, false), Key::Ignore);
        key(&mut dictation, &stroke("backspace"), KeyAction::Press, false);
        assert_eq!(dictation.draft.text, "ls");
        assert_eq!(key(&mut dictation, &stroke("ctrl-z"), KeyAction::Press, false), Key::Edit(KeyEdit::Done));
        assert_eq!(dictation.draft.text, "ls\n", "edits undo");
        // Shift+Enter and Backspace repeats still edit the transcript.
        assert_eq!(key(&mut dictation, &stroke("shift-enter"), KeyAction::Repeat, false), Key::Edit(KeyEdit::Done));
        assert_eq!(dictation.draft.text, "ls\n\n");
        key(&mut dictation, &stroke("backspace"), KeyAction::Repeat, false);
        assert_eq!(dictation.draft.text, "ls\n");
    }

    #[test]
    fn closing_async_tracks_pending_delivery_or_drain_submit() {
        let mut dictation = draft("echo hi");
        assert!(!dictation.closing_async());
        dictation.delivery = Some((1, std::time::Instant::now()));
        assert!(dictation.closing_async());
        dictation.delivery = None;
        dictation.submit = Some(false);
        assert!(dictation.closing_async());
        dictation.submit = None;
        assert!(!dictation.closing_async());
    }

    #[test]
    fn pasted_lines_keep_their_breaks() {
        let mut dictation = draft("a");
        dictation.insert_lines("b\r\nc");
        assert_eq!(dictation.draft.text, "ab\nc");
        assert_eq!(dictation.draft.caret, 4);
    }

    #[test]
    fn an_edit_while_the_server_finishes_drops_its_late_transcript() {
        let (_send, events) = async_channel::unbounded();
        let mut dictation = draft("hello");
        dictation.capture = Some(Capture { state: Arc::new(AtomicU8::new(RECORD)), events, owner: 1, live: None, drained: false, interim: None });
        dictation.submit = Some(true);
        assert!(!dictation.editable(), "not while the microphone records");
        // A caret move is no edit.
        key(&mut dictation, &stroke("left"), graffitty_client_core::input::KeyAction::Press, false);
        assert!(dictation.capture.is_some());
        key(&mut dictation, &stroke("backspace"), graffitty_client_core::input::KeyAction::Press, false);
        assert!(dictation.capture.is_none() && dictation.submit.is_none());
        assert_eq!(dictation.draft.text, "helo");
        assert!(dictation.editable());
    }

    #[test]
    fn editing_a_drained_draft_clears_keyboard_stop_and_deferred_enter() {
        let (_send, events) = async_channel::unbounded();
        let mut dictation = draft("hello");
        dictation.capture = Some(Capture {
            state: Arc::new(AtomicU8::new(super::STOP)),
            events,
            owner: 1,
            live: None,
            drained: true,
            interim: None,
        });
        dictation.submit = Some(false);
        dictation.keyboard_stop = true;
        dictation.deferred_enter = true;
        assert!(dictation.editable());
        // Caret navigation leaves pending keyboard stop intact.
        key(&mut dictation, &stroke("left"), graffitty_client_core::input::KeyAction::Press, false);
        assert!(dictation.capture.is_some() && dictation.keyboard_stop && dictation.deferred_enter);
        // Editing drops the late transcript and releases Enter ownership.
        key(&mut dictation, &stroke("backspace"), graffitty_client_core::input::KeyAction::Press, false);
        assert!(dictation.capture.is_none() && dictation.submit.is_none());
        assert!(!dictation.keyboard_stop && !dictation.deferred_enter);
        assert_eq!(
            graffitty_scene_core::mic_gesture::recording_key(
                dictation.recording() && dictation.submit.is_none(),
                dictation.keyboard_stop,
                dictation.delivering(),
                false,
            ),
            graffitty_scene_core::mic_gesture::RecordingKey::Pass,
        );
    }

    #[test]
    fn toggle_dictation_shortcut_matches_default_and_custom_bindings_and_preserves_hangul() {
        use super::is_toggle_dictation_shortcut;
        use graffitty_client_config::bindings::Platform;
        use graffitty_client_config::config::{Dirs, parse, resolve_documents};

        let mac = resolve_documents(vec![], Platform::Macos).unwrap().bindings;
        assert!(is_toggle_dictation_shortcut(&mac, &stroke("cmd-d")));
        assert!(!is_toggle_dictation_shortcut(&mac, &stroke("ctrl-shift-d")));

        let linux = resolve_documents(vec![], Platform::Linux).unwrap().bindings;
        assert!(is_toggle_dictation_shortcut(&linux, &stroke("ctrl-shift-d")));

        let custom_doc = parse(
            "[bindings]\nToggleDictation = 'Alt+J'",
            std::path::Path::new("/cfg/client.toml"),
            &Dirs::default(),
        )
        .unwrap();
        let custom = resolve_documents(vec![custom_doc], Platform::Macos).unwrap().bindings;
        assert!(is_toggle_dictation_shortcut(&custom, &stroke("alt-j")));
        assert!(!is_toggle_dictation_shortcut(&custom, &stroke("cmd-d")));

        let unbound_doc = parse(
            "[bindings]\nToggleDictation = []",
            std::path::Path::new("/cfg/client.toml"),
            &Dirs::default(),
        )
        .unwrap();
        let unbound = resolve_documents(vec![unbound_doc], Platform::Macos).unwrap().bindings;
        assert!(!is_toggle_dictation_shortcut(&unbound, &stroke("cmd-d")));

        // Composing Hangul stays in the draft when the shortcut commits preedit in place.
        let mut dictation = draft("안녕");
        dictation.draft.mark(None, "하", None);
        assert_eq!(dictation.draft.text, "안녕하");
        assert!(dictation.draft.marked.is_some());
        assert!(dictation.preserve_composition());
        assert_eq!(dictation.draft.text, "안녕하");
        assert!(dictation.draft.marked.is_none());
        assert!(!dictation.preserve_composition());
    }
}
