use super::*;
use std::ops::Range;
use crate::address_field::Field;
use graffitty_terminal_core::utf16;

/// An unchanged ASCII key needs a DOM keydown. Composition, replacement
/// and text-only input continue through Chromium's insertion path.
#[cfg(any(target_os = "macos", test))]
fn page_pass_through(key: &Keystroke, text: &str, replacing: bool, composing: bool) -> bool {
    !replacing && !composing && text.len() == 1 && !text.as_bytes()[0].is_ascii_control()
        && !key.modifiers.control && !key.modifiers.platform && !key.modifiers.alt
        && key.key_char.as_deref() == Some(text)
}

#[derive(Default)]
pub struct Composition {
    pub text: String,
    selected: Range<usize>,
    pub cursor: Option<Bounds<Pixels>>,
}

impl Composition {
    /// Replace `range` (UTF-16 units of the marked text; `None` is all of it)
    /// with `text`, as the input method's new marked text.
    ///
    /// The marked text is the whole document the input method sees. A range
    /// past its end (a position the method kept from before a commit, while
    /// keys arrive faster than it re-reads) replaces all of the marked text,
    /// as `None` does. Dropping it would lose the keystroke.
    pub(crate) fn mark(&mut self, range: Option<Range<usize>>, text: &str, selected: Option<Range<usize>>) {
        let units = self.text.encode_utf16().count();
        let range = range.filter(|r| r.start <= r.end && r.end <= units).unwrap_or(0..units);
        let (bytes, actual) = utf16::range(&self.text, range);
        self.text.replace_range(bytes, text);
        if let Some(r) = selected {
            let start = actual.start.saturating_add(r.start);
            let end = actual.start.saturating_add(r.end);
            self.select_units(start..end);
        } else {
            let end = units - actual.len() + text.encode_utf16().count();
            self.selected = end..end;
        }
    }

    fn select_units(&mut self, range: Range<usize>) {
        self.selected = utf16::range(&self.text, range).1;
    }

    /// Present a field and its provisional replacement as one UTF-16 document.
    pub(super) fn over_field(&self, mut field: Field) -> Field {
        if !self.text.is_empty() {
            let replaced = field.selection();
            let start = replaced.start;
            field.text.replace_range(replaced, &self.text);
            let end = start + self.text.len();
            field.marked = Some(start..end);
            let offset = field.unit(start);
            field.anchor = field.byte(offset.saturating_add(self.selected.start)).min(end);
            field.caret = field.byte(offset.saturating_add(self.selected.end)).min(end);
        }
        field
    }

    /// Terminal.set_preedit's layout: each character takes one cell, or two
    /// when wide, and the text stops at the terminal's right edge (`room`
    /// cells from the cursor). Returns each drawn character with its cell
    /// offset and width, and the cell span of the dotted rule: the part
    /// being composed, or the last character when the method gives none.
    pub(crate) fn cells(&self, room: u16) -> (Vec<(char, u16, u16)>, Option<(u16, u16)>) {
        let chars: Vec<char> = self.text.chars().collect();
        let index = |unit: usize| {
            let mut seen = 0;
            chars.iter().position(|c| { let at = seen >= unit; seen += c.len_utf16(); at }).unwrap_or(chars.len())
        };
        let (from, to) = if self.selected.end > self.selected.start {
            (index(self.selected.start), index(self.selected.end))
        } else {
            (chars.len().saturating_sub(1), chars.len())
        };
        let mut drawn = Vec::new();
        let mut rule: Option<(u16, u16)> = None;
        let mut x = 0u16;
        for (i, &ch) in chars.iter().enumerate() {
            let width = if unicode_width::UnicodeWidthChar::width(ch).unwrap_or(1) > 1 { 2 } else { 1 };
            if x + width > room {
                break;
            }
            drawn.push((ch, x, width));
            if (from..to).contains(&i) {
                rule = Some(rule.map_or((x, x + width), |(lo, _)| (lo, x + width)));
            }
            x += width;
        }
        (drawn, rule)
    }

    /// The character being composed and its cell offset from the cursor:
    /// the start of the selected part, else the last character.
    pub(crate) fn composing(&self) -> Option<(char, u16)> {
        let chars: Vec<char> = self.text.chars().collect();
        let mut seen = 0;
        let start = chars.iter().position(|c| { let at = seen >= self.selected.start; seen += c.len_utf16(); at });
        let index = if self.selected.end > self.selected.start { start? } else { chars.len().checked_sub(1)? };
        let index = index.min(chars.len().checked_sub(1)?);
        let advance = chars[..index].iter()
            .map(|&c| if unicode_width::UnicodeWidthChar::width(c).unwrap_or(1) > 1 { 2 } else { 1 })
            .sum();
        Some((chars[index], advance))
    }

    /// `frame` without the cells the composition at `[col, row]` covers, or
    /// the caret: like ghostty and Godot, neither glyph nor background shows
    /// under it, so no edge of a TUI's own cursor block peeks out at any zoom.
    pub(crate) fn uncover(&self, frame: &graffitty_protocol::Frame, [col, row]: [u16; 2]) -> graffitty_protocol::Frame {
        let (drawn, _) = self.cells(frame.columns.saturating_sub(col));
        let end = col + drawn.last().map_or(0, |(_, at, width)| at + width);
        let mut frame = frame.clone();
        if let Some(line) = frame.lines.get_mut(usize::from(row)) {
            line.retain(|cell| cell.0 + cell.1 <= col || cell.0 >= end);
        }
        frame.cursor.clear();
        frame
    }

    /// Take the text to commit after `range` is replaced with `text`.
    pub(crate) fn commit(&mut self, range: Option<Range<usize>>, text: &str) -> String {
        self.mark(range, text, None);
        self.selected = 0..0;
        std::mem::take(&mut self.text)
    }

    /// `mark`, returning the composed character and its cell advance when
    /// this is a keystroke (Godot's `set_preedit` emits `keystroke`): the
    /// marked text changed and is not empty. Moving the mark is not typing.
    pub(crate) fn mark_typed(&mut self, range: Option<Range<usize>>, text: &str, selected: Option<Range<usize>>) -> Option<(char, u16)> {
        let before = self.text.clone();
        self.mark(range, text, selected);
        if self.text == before { None } else { self.composing() }
    }

    /// `commit`, and whether the commit sparks: only text that arrives
    /// without a shown composition. Composed text sparked as it was marked.
    pub(crate) fn commit_typed(&mut self, range: Option<Range<usize>>, text: &str) -> (String, bool) {
        let composed = !self.text.is_empty();
        (self.commit(range, text), !composed)
    }

    /// The marked text a shortcut commits before it runs, if any.
    pub(crate) fn pending(&self) -> Option<String> {
        (!self.text.is_empty()).then(|| self.text.clone())
    }
}

/// ghostty's dotted underline across `width`: dots at least 3 px wide,
/// one gap per dot. Returns each dot's left edge and width.
pub(crate) fn dots(width: f32, thickness: f32) -> Vec<(f32, f32)> {
    let width = width.round().max(1.);
    let dot = thickness.max(3.);
    let count = ((width / dot) / 2.).floor().max(1.);
    let gap = ((width - count * dot).max(0.) / count).ceil();
    (0..count as u32)
        .map(|i| {
            let x = (i as f32 * (dot + gap)).min(width - 1.);
            (x, (width - x).min(dot))
        })
        .collect()
}

impl Desktop {
    fn dialog_document(&self) -> Option<Field> {
        let field = if let Some(editor) = &self.editor {
            editor.input_field()
        } else if self.palette.open {
            self.palette_field()
        } else {
            return None;
        };
        Some(self.composition.over_field(field))
    }

    fn insert_dialog_text(&mut self, text: &str, cx: &App) {
        if let Some(editor) = &mut self.editor {
            editor.insert(text);
        } else {
            self.palette_commit(None, text, cx);
        }
    }

    fn finish_dialog_composition(&mut self, cx: &App) {
        let text = std::mem::take(&mut self.composition).text;
        if !text.is_empty() {
            self.insert_dialog_text(&text, cx);
        }
    }

    /// Explicit replacement ranges are relative to the entire visible field.
    /// An implicit replacement reuses the selection underneath the marked span.
    fn select_dialog_replacement(&mut self, range: Option<Range<usize>>, cx: &App) {
        let Some(range) = range else { return };
        let Some(document) = self.dialog_document() else { return };
        if document.utf16_marked() == Some(range.clone()) { return; }
        self.finish_dialog_composition(cx);
        let mut field = if let Some(editor) = &self.editor { editor.input_field() } else { self.palette_field() };
        field.select_units(range);
        if let Some(editor) = &mut self.editor {
            (editor.anchor, editor.caret) = (field.anchor, field.caret);
        } else {
            self.set_palette_field(field, cx);
        }
    }
}

/// What is open when native IME input arrives, in `Desktop::key` order: the
/// Rename/Settings editor and dictation take keys before a modal mod dialog,
/// and a modal mod dialog takes them before Command Palette. Command Palette
/// keeps IME over a text dialog.
#[derive(Clone, Copy, Default)]
struct ImeModal {
    close: bool,
    editor: bool,
    dictation: bool,
    palette: bool,
    text_dialog: bool,
    mod_dialog: bool,
}

impl ImeModal {
    fn blocks(self) -> bool {
        self.close || (!self.editor && !self.dictation && (self.mod_dialog || (self.text_dialog && !self.palette)))
    }
}

/// Whether a terminal tool mode suppresses OS IME composition (Godot's
/// `terminal.rs`: copy-mode navigation suppresses IME, while search accepts it).
pub(crate) fn tool_suppresses_ime(mode: Option<&str>) -> bool {
    matches!(mode, Some("copy_mode" | "quick_select"))
}

/// Whether a key press while terminal tools are active should defer to the OS
/// input method for text composition (search prompt `/` / `?` / `s` flash).
#[allow(clippy::too_many_arguments)]
pub(crate) fn tool_defers_to_ime(
    mode: Option<&str>,
    key: &str,
    key_char: Option<&str>,
    control: bool,
    platform: bool,
    option_as_alt: bool,
    composing: bool,
    ime_active: bool,
) -> bool {
    if mode != Some("search") || control || platform || option_as_alt {
        return false;
    }
    let printable = key_char
        .is_some_and(|text| !text.is_empty() && !text.chars().any(char::is_control));
    let editing = composing
        && key_release::is_preedit_editing_key(key)
        && !matches!(key, "enter" | "escape");
    if !(printable || editing) {
        return false;
    }
    composing
        || !key.is_ascii()
        || key_char.is_some_and(|text| !text.is_ascii())
        || ime_active
}

impl Desktop {
    /// Active terminal tool mode on the focused terminal pane, if any.
    pub(crate) fn terminal_tool_mode(&self) -> Option<&'static str> {
        let id = self.pane.filter(|&id| id < pane_id::CHROMIUM_BASE)?;
        self.mirrors.get(&id)?.tools.mode()
    }

    /// Route committed IME text into an active terminal tool (search or Quick
    /// Select) instead of leaking it to the PTY. Copy-mode navigation
    /// suppresses IME, so stray commits there are dropped safely.
    pub(crate) fn commit_terminal_tool_text(
        &mut self,
        id: u64,
        text: &str,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let Some(mirror) = self.mirrors.get_mut(&id) else {
            return Ok(());
        };
        if !mirror.tools.active() {
            return Ok(());
        }
        if mirror.tools.mode() == Some("copy_mode") {
            return Ok(());
        }
        let effect = mirror.with_tool_viewport(|tools, vt| tools.text(vt, text))?;
        let reset = mirror.catch_up()?;
        if reset {
            self.apply_mirror_theme(id)?;
        }
        self.tool_effect(effect, cx)?;
        self.refresh(id)?;
        Ok(())
    }

    // Native composition callbacks can arrive without a matching key event.
    fn modal_blocks_ime(&self) -> bool {
        if self.empty_session.is_failed() {
            return true;
        }
        ImeModal {
            close: self.pending_close.is_some() || self.close_state.failure.is_some(),
            editor: self.editor.is_some(),
            dictation: self.dictation.owns_keyboard(),
            palette: self.palette.open,
            text_dialog: self.messages.dialog.is_some(),
            mod_dialog: self.has_modal_mod_overlay(),
        }
        .blocks()
    }

    /// A modal took the keyboard: drop the preedit left under it, so it is
    /// not drawn and never commits into the terminal or palette later.
    /// Call it once a modal mod dialog opens; blocked IME callbacks call it.
    pub(crate) fn drop_preedit_under_modal(&mut self, cx: &mut Context<Self>) {
        if self.modal_blocks_ime() && !self.composition.text.is_empty() {
            self.cancel_editor_preedit(cx);
        }
    }
}

/// Whether a native field must hide for the floating `⋯` pill or a toast
/// over it. Editor and dictation dialogs both occlude the pill.
#[cfg(any(test, target_os = "ios", target_os = "android"))]
fn pointer_covered(above_touch_layer: bool, menu_over: bool, notice_over: bool) -> bool {
    (!above_touch_layer && menu_over) || notice_over
}

#[cfg(any(test, not(any(target_os = "ios", target_os = "android"))))]
fn desktop_accepts_text_input(
    modal_blocks_ime: bool,
    prefix: bool,
    terminal_focused: bool,
    tool_mode: Option<&str>,
) -> bool {
    if modal_blocks_ime {
        return false;
    }
    if terminal_focused && tool_suppresses_ime(tool_mode) {
        return false;
    }
    !prefix
}

/// Resolves an unhandled pre-scene fallback commit against the touch strip's
/// most recent modified key press. Active preedit commits (`composing == true`)
/// are never intercepted or allowed to consume `touched_down`, so committing
/// open composition before a chord preserves both the composition and the
/// chord's pre-scene fallback guard.
fn resolve_pre_scene_commit(
    touch: &mut touch::Controls,
    range: Option<&Range<usize>>,
    composing: bool,
    pre_scene_terminal: bool,
    text: &str,
) -> touch::PreSceneFallback {
    if range.is_some() || composing || !pre_scene_terminal {
        return touch::PreSceneFallback::Keep;
    }
    touch.resolve_pre_scene_fallback(text)
}

impl EntityInputHandler for Desktop {
    // Desktop input methods (AppKit, Windows IMM32, Wayland text-input)
    // otherwise intercept printable keys before `on_key_down`. Suppress IME
    // while a modal blocks text, a navigation tool owns the pane, or a
    // workspace prefix is armed.
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    fn accepts_text_input(&self, _: &mut Window, _: &mut Context<Self>) -> bool {
        desktop_accepts_text_input(
            self.modal_blocks_ime(),
            self.prefix,
            self.editor.is_none()
                && !self.palette.open
                && !self.tab_menu.open
                && !self.dictation.owns_keyboard()
                && self.ime_field().is_none()
                && self.history_ime().is_none(),
            self.terminal_tool_mode(),
        )
    }

    #[cfg(any(target_os = "ios", target_os = "android"))]
    fn native_text_field(&self, bounds: Bounds<Pixels>, window: &Window, _: &App) -> Option<gpui::NativeTextField> {
        if self.modal_blocks_ime() { return None; }
        // A native editor sits above the entire GPU surface and intercepts
        // the pill's touches. Keep the GPUI input handler for covered fields.
        let editor = || {
            use gpui::TextInputKind;
            if self.dictation.owns_keyboard() { return self.native_dictation_key(); }
            if let Some(editor) = &self.editor { return editor.inline_native_field(bounds, &self.composition); }
            if self.palette.open {
                return Some(self.composition.over_field(self.palette_field()).native("command-palette".into(), bounds, TextInputKind::Text, false, String::new()));
            }
            if let Some((id, which)) = self.ime_field() {
                let kind = if which == browser_field::BrowserField::Address { TextInputKind::Address } else { TextInputKind::Text };
                return Some(self.browser_field(which).native(format!("browser-{id}-{which:?}"), bounds, kind, false, String::new()));
            }
            let (field, id) = self.tab_menu_ime().map(|field| (field, "tab-search"))
                .or_else(|| self.history_ime().map(|field| (field, "graph-history")))?;
            Some(field.native(id.into(), bounds, TextInputKind::Text, false, String::new()))
        };
        let mut field = editor().filter(|field| !field.bounds.is_empty())?;
        let above_dialogs = self.editor.is_some() || self.dictation.owns_keyboard();
        field.pointer_covered = pointer_covered(
            self.editor.is_some() || self.dictation.key_form_open() || field.id == "graph-history",
            self.touch.menu_over(field.bounds),
            self.notice_over(field.bounds),
        );
        field.covered |= self.popup_menus.borrow().covers_native_field(window.window_handle().window_id())
            || (!above_dialogs && (self.dialog_over_input() || self.menu_items().is_some()
                || self.mod_popup_over(field.bounds)));
        Some(field)
    }

    #[cfg(any(target_os = "ios", target_os = "android"))]
    fn set_selected_text_range(&mut self, range: Range<usize>, _: &mut Window, cx: &mut Context<Self>) {
        if self.modal_blocks_ime() { return; }
        if self.dictation.owns_keyboard() { return self.select_dictation_key(range, cx); }
        if self.editor.as_ref().is_some_and(rename::Editor::color_picker_open) { return; }
        if let Some(document) = self.dialog_document() {
            if let Some(marked) = document.utf16_marked()
                && (marked.start..=marked.end).contains(&range.start)
                && (marked.start..=marked.end).contains(&range.end)
            {
                self.composition.select_units(range.start - marked.start..range.end - marked.start);
            } else {
                self.select_dialog_replacement(Some(range), cx);
            }
            cx.notify();
            return;
        }
        if let Some(target) = self.ime_field() {
            return self.ime_edit(target, cx, |field| field.select_units(range));
        }
        if self.tab_menu_ime().is_some() {
            return self.tab_menu_ime_edit(|field| field.select_units(range), cx);
        }
        if self.history_ime().is_some() {
            return self.history_ime_edit(|field| field.select_units(range), cx);
        }
        cx.notify();
    }

    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        if self.modal_blocks_ime() { return None; }
        if self.dictation.owns_keyboard() {
            return self.dictation_ime_text(range, actual);
        }
        if let Some(field) = self.dialog_document() {
            let (text, range) = field.utf16_text(range);
            *actual = Some(range);
            return Some(text);
        }
        if let Some((_, field)) = self.ime_field() {
            return self.ime_field_text(field, range, actual);
        }
        if let Some(field) = self.tab_menu_ime().or_else(|| self.history_ime()) {
            let (text, range) = field.utf16_text(range);
            *actual = Some(range);
            return Some(text);
        }
        let (bytes, returned) = utf16::range(&self.composition.text, range);
        *actual = Some(returned);
        Some(self.composition.text[bytes].to_owned())
    }
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        if self.modal_blocks_ime() { return None; }
        if self.dictation.owns_keyboard() {
            return Some(self.dictation_ime_selection());
        }
        if let Some(field) = self.dialog_document() {
            let (range, reversed) = field.utf16_selection();
            return Some(UTF16Selection { range, reversed });
        }
        if let Some((_, field)) = self.ime_field() {
            return Some(self.ime_field_selection(field));
        }
        if let Some(field) = self.tab_menu_ime().or_else(|| self.history_ime()) {
            let (range, reversed) = field.utf16_selection();
            return Some(UTF16Selection { range, reversed });
        }
        Some(UTF16Selection {
            range: self.composition.selected.clone(),
            reversed: false,
        })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        if self.modal_blocks_ime() { return None; }
        if self.dictation.owns_keyboard() {
            return self.dictation_ime_marked();
        }
        if let Some(field) = self.dialog_document() {
            return field.utf16_marked();
        }
        if let Some((_, field)) = self.ime_field() {
            return self.browser_field(field).utf16_marked();
        }
        if let Some(field) = self.tab_menu_ime().or_else(|| self.history_ime()) {
            return field.utf16_marked();
        }
        (!self.composition.text.is_empty()).then(|| 0..self.composition.text.encode_utf16().count())
    }
    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.modal_blocks_ime() { return self.drop_preedit_under_modal(cx); }
        if self.dictation.owns_keyboard() {
            return self.dictation_ime_unmark(cx);
        }
        if self.editor.is_some() || self.palette.open {
            self.finish_dialog_composition(cx);
            cx.notify();
            return;
        }
        if let Some(target) = self.ime_field() {
            return self.ime_edit(target, cx, |field| field.marked = None);
        }
        if self.tab_menu_ime().is_some() {
            return self.tab_menu_ime_edit(|field| field.marked = None, cx);
        }
        if self.history_ime().is_some() {
            return self.history_ime_edit(|field| field.marked = None, cx);
        }
        self.composition.text.clear();
        self.composition.selected = 0..0;
        cx.notify();
    }
    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.modal_blocks_ime() { return self.drop_preedit_under_modal(cx); }
        if self.dictation.owns_keyboard() {
            return self.dictation_ime_commit(range, text, cx);
        }
        if self.editor.as_ref().is_some_and(rename::Editor::color_picker_open) { return; }
        if self.editor.is_some() || self.palette.open {
            self.select_dialog_replacement(range, cx);
            self.composition = Default::default();
            self.insert_dialog_text(text, cx);
            cx.notify();
            return;
        }
        if let Some(target) = self.ime_field() {
            return self.ime_edit(target, cx, |field| field.commit(range, text));
        }
        if self.tab_menu_ime().is_some() {
            return self.tab_menu_ime_edit(|field| field.commit(range, text), cx);
        }
        if self.history_ime().is_some() {
            return self.history_ime_edit(|field| field.commit(range, text), cx);
        }
        let mut fallback_owned = None;
        let pre_scene_terminal = self
            .pane
            .is_some_and(|id| id < pane_id::CHROMIUM_BASE && !self.mirrors.contains_key(&id));
        match resolve_pre_scene_commit(
            &mut self.touch,
            range.as_ref(),
            !self.composition.text.is_empty(),
            pre_scene_terminal,
            text,
        ) {
            touch::PreSceneFallback::Drop => {
                cx.notify();
                return;
            }
            touch::PreSceneFallback::Replace(upper) => fallback_owned = Some(upper),
            touch::PreSceneFallback::Keep => {}
        }
        let text = fallback_owned.as_deref().unwrap_or(text);
        // Keep IME commit boundaries for both finishing a local composition
        // and non-ASCII committed text (matching Godot's `is_ime_commit`), so
        // an immediately-following Right Arrow / shortcut waits for zsh to
        // update POSTDISPLAY even if the keyboard cleared composing spans first.
        let finished_composition = cfg!(any(target_os = "macos", target_os = "android", target_os = "ios"))
            && (!self.composition.text.is_empty() || !text.is_ascii());
        #[cfg(target_os = "macos")]
        let page_key = _window.text_input_key().filter(|key| {
            page_pass_through(&key.keystroke, text, range.is_some(), finished_composition)
        });
        let (committed, spark) = self.composition.commit_typed(range, text);
        if let Some(id) = self.pane
            && !committed.is_empty()
        {
            // A blocked session switch drops text. Preserve the original pane's
            // selection, scroll position and camera just as for a physical key.
            let tool_active = self.mirrors.get(&id).is_some_and(|m| m.tools.active());
            let queued = !tool_active && self.navigation_inputs.back()
                .is_some_and(|pending| pending.target == self.tab.map(|tab| (tab, id)));
            if !queued && !self.can_target_pane(id) {
                cx.notify();
                return;
            }
            // Typed text ends a terminal fling, as a key press does (GE-10),
            // and a touch selection's pill and handles.
            self.direct_touch.stop_fling();
            self.touch_selection.close();
            if queued && let Some(pending) = self.navigation_inputs.back_mut() {
                pending.following.push(FollowingInput::Text { text: committed, commit: finished_composition, spark });
                cx.notify();
                return;
            }
            if id >= pane_id::CHROMIUM_BASE {
                #[cfg(target_os = "macos")]
                if let Some(key) = page_key {
                    // The browser owns the matching physical release too.
                    self.ime_held.remove(&key.keystroke.key);
                    let action = if key.is_held { input::KeyAction::Repeat } else { input::KeyAction::Press };
                    let result = self.browser_key(id, &key.keystroke, action);
                    self.result(result, cx);
                    cx.notify();
                    return;
                }
                let result = self.browser_insert_text(id, &committed);
                self.result(result, cx);
            } else if tool_active {
                let result = self.commit_terminal_tool_text(id, &committed, cx);
                self.result(result, cx);
            } else {
                let result = self.send_terminal_text(id, &committed, finished_composition, spark, cx);
                self.result(result, cx);
            }
        }
        cx.notify();
    }
    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.modal_blocks_ime() { return self.drop_preedit_under_modal(cx); }
        if self.dictation.owns_keyboard() {
            return self.dictation_ime_mark(range, text, selected, cx);
        }
        if self.editor.as_ref().is_some_and(rename::Editor::color_picker_open) { return; }
        if self.editor.is_some() || self.palette.open {
            self.select_dialog_replacement(range, cx);
            self.composition.mark(None, text, selected);
            cx.notify();
            return;
        }
        if let Some(target) = self.ime_field() {
            return self.ime_edit(target, cx, |field| field.mark(range, text, selected));
        }
        if self.tab_menu_ime().is_some() {
            return self.tab_menu_ime_edit(|field| field.mark(range, text, selected), cx);
        }
        if self.history_ime().is_some() {
            return self.history_ime_edit(|field| field.mark(range, text, selected), cx);
        }
        if self.pane.is_some_and(|id| id < pane_id::CHROMIUM_BASE)
            && self.editor.is_none()
            && !self.palette.open
            && !self.tab_menu.open
            && tool_suppresses_ime(self.terminal_tool_mode())
        {
            if !self.composition.text.is_empty() {
                self.cancel_editor_preedit(cx);
            }
            return;
        }
        // Godot's set_preedit is a keystroke on every composition change:
        // sparks at the character composed, then the typing zoom and camera.
        // Nothing reaches the PTY until the commit.
        if let Some((ch, advance)) = self.composition.mark_typed(range, text, selected)
            && let Some(id) = self.pane.filter(|id| *id < pane_id::CHROMIUM_BASE && self.editor.is_none() && !self.palette.open && !self.tab_menu.open)
            && !self.mirrors.get(&id).is_some_and(|m| m.tools.active())
        {
            self.decorations.pulse_after(id, self.frames.get(&id), self.cell(id), &self.settings.settings, Some(ch), self.mirrors.get(&id), advance);
            self.typing_effects(id);
            self.note_main_activity(true, cx);
        }
        cx.notify();
    }
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        if self.modal_blocks_ime() { return None; }
        if self.dictation.owns_keyboard() {
            return self.dictation_ime_caret().or(Some(bounds));
        }
        if self.editor.is_some() || self.palette.open { return Some(bounds); }
        if let Some((_, field)) = self.ime_field() {
            return self.ime_field_caret(field, window).or(Some(bounds));
        }
        if self.tab_menu_ime().is_some() {
            return self.tab_menu_ime_caret(window).or(Some(bounds));
        }
        // Only return the terminal cursor when a terminal pane owns input;
        // Chromium panes, Rename/Settings dialogs, Command Palette and Queue
        // Inspector pass their own `bounds` into ElementInputHandler.
        let terminal_owns = self.pane.is_some_and(|id| id < pane_id::CHROMIUM_BASE)
            && self.editor.is_none()
            && !self.palette.open
            && !self.tab_menu.open
            && self.history_ime().is_none()
            && self.pending_close.is_none();
        if terminal_owns {
            Some(self.project_wall_bounds(self.composition.cursor.unwrap_or(bounds)))
        } else {
            Some(bounds)
        }
    }
    fn character_index_for_point(
        &mut self,
        _: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

impl Desktop {
    pub(super) fn send_terminal_text(
        &mut self, id: u64, committed: &str, commit: bool, spark: bool, cx: &mut Context<Self>,
    ) -> Result<()> {
        if !self.can_target_pane(id) { return Ok(()); }
        self.send_pane_input_with_commit(id, committed.as_bytes(), commit)?;
        if spark {
            self.decorations.pulse(
                id,
                self.frames.get(&id),
                self.cell(id),
                &self.settings.settings,
                committed.chars().next(),
                self.mirrors.get(&id),
            );
        } else {
            self.decorations.gate.pulse();
        }
        self.typing_effects(id);
        self.note_main_activity(true, cx);
        // Committed text follows typed keys: clear any active
        // terminal selection and show the prompt again.
        let mut needs_refresh = false;
        if let Some(m) = self.mirrors.get_mut(&id) {
            if !m.tools.frozen() && m.vt.selection().ok().flatten().is_some() {
                let _ = m.vt.set_selection(None);
                needs_refresh = true;
            }
            if std::mem::replace(&mut m.scroll, 0.) != 0. {
                needs_refresh = true;
            }
        }
        if needs_refresh { self.refresh(id)?; }
        cx.notify();
        Ok(())
    }

    /// A terminal keystroke's camera and pane motion, after its spark pulsed
    /// the effects gate: Main View returns, adaptive zoom and settle follow
    /// the pane, and the typing pane zooms (TerminalEffects._on_keystroke).
    fn typing_effects(&mut self, id: u64) {
        self.return_to_main_for_typing();
        self.adaptive.typed(id);
        self.settle.typed(self.tab, id);
        if self.decorations.gate.allows("pane_zoom") {
            self.typing_pane.pulse(self.tab, id, &self.settings.settings);
        }
    }
}

#[cfg(target_os = "macos")]
pub(crate) fn discard_macos_marked_text(cx: &mut Context<Desktop>) {
    // Defer onto the foreground executor so AppKit's TSM/IMK session cannot
    // re-entrantly invoke NSTextInputClient callbacks while GPUI holds an
    // active App borrow (matching gpui-macos's `update_ime_position`).
    cx.spawn(async move |_, _| {
        use objc2::runtime::{AnyClass, AnyObject, Bool};
        use objc2::{msg_send, sel};
        if objc2::MainThreadMarker::new().is_none() {
            return;
        }
        unsafe {
            if let Some(app_cls) = AnyClass::get(c"NSApplication") {
                let app: *mut AnyObject = msg_send![app_cls, sharedApplication];
                if !app.is_null() {
                    let key_window: *mut AnyObject = msg_send![app, keyWindow];
                    if !key_window.is_null() {
                        let responder: *mut AnyObject = msg_send![key_window, firstResponder];
                        if !responder.is_null() {
                            let has_ctx: Bool =
                                msg_send![responder, respondsToSelector: sel!(inputContext)];
                            if has_ctx.as_bool() {
                                let ctx: *mut AnyObject = msg_send![responder, inputContext];
                                if !ctx.is_null() {
                                    let can_discard: Bool =
                                        msg_send![ctx, respondsToSelector: sel!(discardMarkedText)];
                                    if can_discard.as_bool() {
                                        let _: () = msg_send![ctx, discardMarkedText];
                                        return;
                                    }
                                }
                            }
                        }
                    }
                }
            }
            if let Some(ctx_cls) = AnyClass::get(c"NSTextInputContext") {
                let ctx: *mut AnyObject = msg_send![ctx_cls, currentInputContext];
                if !ctx.is_null() {
                    let can_discard: Bool =
                        msg_send![ctx, respondsToSelector: sel!(discardMarkedText)];
                    if can_discard.as_bool() {
                        let _: () = msg_send![ctx, discardMarkedText];
                    }
                }
            }
        }
    })
    .detach();
}

impl Desktop {
    pub(crate) fn cancel_editor_preedit(&mut self, cx: &mut Context<Self>) {
        self.composition = Default::default();
        cx.notify();
        #[cfg(target_os = "macos")]
        discard_macos_marked_text(cx);
    }

    /// Commits and clears any active IME preedit/marked text ahead of a
    /// Ctrl/Cmd shortcut (matching Godot's `ime_shim.mm` `commit_terminal_marked`).
    pub(crate) fn commit_active_preedit(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        if self.dictation.owns_keyboard()
            || self.ime_field().is_some()
            || self.tab_menu_ime().is_some()
            || self.history_ime().is_some()
        {
            #[cfg(any(target_os = "ios", target_os = "android"))]
            self.finish_composition(win, cx);
            if self.marked_text_range(win, cx).is_some() {
                self.unmark_text(win, cx);
                #[cfg(target_os = "macos")]
                discard_macos_marked_text(cx);
            }
            return;
        }
        let saved_touched_down = self.touch.take_touched_down();
        #[cfg(any(target_os = "ios", target_os = "android"))]
        self.finish_composition(win, cx);
        if let Some(text) = self.composition.pending() {
            self.replace_text_in_range(None, &text, win, cx);
            self.unmark_text(win, cx);
            #[cfg(target_os = "macos")]
            discard_macos_marked_text(cx);
        }
        self.touch.restore_touched_down(saved_touched_down);
    }
}

#[cfg(test)]
mod tests {
    use super::{Composition, ImeModal, Keystroke, page_pass_through, pointer_covered};

    #[test]
    fn page_key_preserves_plain_letters_without_replaying_composition() {
        let mut key = Keystroke::parse("k").unwrap();
        key.key_char = Some("k".into());
        assert!(page_pass_through(&key, "k", false, false));
        assert!(!page_pass_through(&key, "k", false, true));
        assert!(!page_pass_through(&key, "k", true, false));
        for text in ["", "kk", "x", "한", "\n"] {
            assert!(!page_pass_through(&key, text, false, false));
        }
        key.modifiers.platform = true;
        assert!(!page_pass_through(&key, "k", false, false));
    }

    /// r64 F6: the pill under the dictation key dialog leaves its API key
    /// field shown and tappable; a toast above the dialog still hides it.
    #[test]
    fn only_what_is_drawn_above_a_field_covers_it() {
        assert!(pointer_covered(false, true, false), "the pill over a workspace field");
        assert!(!pointer_covered(true, true, false), "the pill under an editor or key dialog");
        assert!(pointer_covered(true, false, true), "a toast over the key dialog");
        assert!(!pointer_covered(false, false, false));
    }

    #[test]
    fn a_modal_mod_dialog_takes_ime_from_the_palette_under_it() {
        assert!(ImeModal { close: true, editor: true, ..Default::default() }.blocks());
        assert!(ImeModal { close: true, dictation: true, ..Default::default() }.blocks());
        let open = ImeModal { mod_dialog: true, ..Default::default() };
        assert!(open.blocks(), "terminal under a mod dialog");
        assert!(ImeModal { palette: true, ..open }.blocks(), "keys go to the dialog, so IME does too");
        assert!(ImeModal { palette: true, text_dialog: true, ..open }.blocks());
        // These take keys before the mod dialog in `Desktop::key`.
        assert!(!ImeModal { editor: true, ..open }.blocks(), "Rename/Settings editor");
        assert!(!ImeModal { dictation: true, ..open }.blocks(), "dictation keys");
    }

    #[test]
    fn command_palette_keeps_ime_over_a_text_dialog() {
        let text = ImeModal { text_dialog: true, ..Default::default() };
        assert!(text.blocks());
        assert!(!ImeModal { palette: true, ..text }.blocks());
        assert!(!ImeModal::default().blocks(), "nothing modal");
        assert!(!ImeModal { palette: true, ..Default::default() }.blocks());
    }

    #[test]
    fn the_spark_follows_the_character_being_composed() {
        let mut composition = Composition::default();
        assert_eq!(composition.composing(), None);
        composition.mark(None, "한ㄱ", Some(1..2));
        assert_eq!(composition.composing(), Some(('ㄱ', 2)), "after one wide syllable");
        composition.mark(None, "ab", None);
        assert_eq!(composition.composing(), Some(('b', 1)), "no selection: the last character");
    }

    #[test]
    fn nothing_of_the_terminal_shows_under_the_composition() {
        use graffitty_protocol::Cell;
        let mut frame = graffitty_protocol::Frame {
            columns: 10, rows: 1, foreground: "#ffffff".into(), background: "#000000".into(),
            title: String::new(), exited: false, font_size: 18, cursor: vec![2, 0], cursor_color: None,
            cursor_style: 0, input_modes: Vec::new(), kitty_keys: 0, lines: vec![vec![]],
        };
        let cell = |col, text: &str, bg: &str| Cell(col, 1, text.into(), "#000000".into(), bg.into(), 0);
        // A TUI's own cursor block at the composition, and text either side.
        frame.lines[0] = vec![cell(1, "a", "#000000"), cell(2, "", "#ffffff"), cell(3, "b", "#000000"), cell(4, "c", "#000000")];
        let mut composition = Composition::default();
        composition.mark(None, "한", None);
        let shown = composition.uncover(&frame, [2, 0]);
        let cols: Vec<u16> = shown.lines[0].iter().map(|c| c.0).collect();
        assert_eq!(cols, vec![1, 4], "a wide syllable covers two cells");
        assert!(shown.cursor.is_empty(), "the caret is not drawn under it");
    }

    #[test]
    fn dotted_rule_matches_ghostty() {
        // A 22 px wide cell pair with a 1 px rule: three 3 px dots, 5 px gaps.
        assert_eq!(super::dots(22., 1.), vec![(0., 3.), (8., 3.), (16., 3.)]);
    }

    #[test]
    fn preedit_snaps_to_cells_and_marks_like_godot() {
        let mut c = Composition::default();
        c.mark(None, "a한", None);
        let (drawn, rule) = c.cells(80);
        assert_eq!(drawn, vec![('a', 0, 1), ('한', 1, 2)]);
        // No composing part: the rule marks the last character.
        assert_eq!(rule, Some((1, 3)));
        c.mark(None, "a한b", Some(0..1));
        assert_eq!(c.cells(80).1, Some((0, 1)));
        // Stops at the right edge; a wide character never straddles it.
        assert_eq!(c.cells(2).0, vec![('a', 0, 1)]);
    }

    /// Replays the calls macOS's Korean 2-Set input method makes while typing
    /// "한글" faster than it settles: each syllable is marked jamo by jamo,
    /// and the next consonant commits it. Returns what reached the terminal.
    fn replay(calls: &[(&str, Option<std::ops::Range<usize>>, &str)]) -> (String, String) {
        let mut composition = Composition::default();
        let mut sent = String::new();
        for (call, range, text) in calls {
            match *call {
                "mark" => composition.mark(range.clone(), text, None),
                "insert" => sent.push_str(&composition.commit(range.clone(), text)),
                "unmark" => composition = Composition::default(),
                other => unreachable!("{other}"),
            }
        }
        (sent, composition.text)
    }

    #[test]
    fn two_set_typing_keeps_every_jamo() {
        let (sent, marked) = replay(&[
            ("mark", None, "ㅎ"),
            ("mark", None, "하"),
            ("mark", None, "한"),
            ("insert", None, "한"),
            ("mark", None, "ㄱ"),
            ("mark", None, "그"),
            ("mark", None, "글"),
            ("insert", None, "글"),
        ]);
        assert_eq!((sent.as_str(), marked.as_str()), ("한글", ""));
    }

    #[test]
    fn a_consonant_moving_to_the_next_syllable_commits_the_rest() {
        // "가" + ㄴ marks "간"; the vowel ㅏ then takes ㄴ into a new syllable.
        let (sent, marked) = replay(&[
            ("mark", None, "가"),
            ("mark", Some(0..1), "간"),
            ("insert", Some(0..1), "가"),
            ("mark", None, "나"),
        ]);
        assert_eq!((sent.as_str(), marked.as_str()), ("가", "나"));
    }

    #[test]
    fn a_stale_range_past_the_marked_text_replaces_it() {
        // After committing "한", the method may still address position 1 of
        // the old text. The jamo must survive.
        let (sent, marked) = replay(&[
            ("mark", None, "한"),
            ("insert", None, "한"),
            ("mark", Some(1..1), "ㄱ"),
            ("mark", Some(1..2), "그"),
            ("insert", Some(0..1), "그"),
        ]);
        assert_eq!((sent.as_str(), marked.as_str()), ("한그", ""));
    }

    /// macOS 2-Set "한글": every jamo the method marks is one keystroke
    /// (sparks and the typing zoom, from the very first), and the consonant
    /// that commits a shown syllable does not spark it a second time.
    #[test]
    fn every_composed_jamo_types_once_and_commits_do_not_spark_again() {
        let mut composition = Composition::default();
        let (mut typed, mut sent) = (Vec::new(), String::new());
        for (call, text) in [
            ("mark", "ㅎ"), ("mark", "하"), ("mark", "한"), ("insert", "한"),
            ("mark", "ㄱ"), ("mark", "그"), ("mark", "글"), ("insert", "글"),
        ] {
            if call == "mark" {
                typed.push(composition.mark_typed(None, text, None).map(|(ch, _)| ch));
            } else {
                let (committed, spark) = composition.commit_typed(None, text);
                assert!(!spark, "{committed} already sparked while composed");
                sent.push_str(&committed);
            }
        }
        assert_eq!(typed, ['ㅎ', '하', '한', 'ㄱ', '그', '글'].map(Some));
        assert_eq!(sent, "한글", "only commits reach the terminal");
    }

    #[test]
    fn korean_preedit_backspace_and_retype_commit_once_before_space() {
        let mut composition = Composition::default();
        for text in ["ㅎ", "하", "한", "한ㄱ", "한그", "한글", "한그", "한글"] {
            composition.mark_typed(None, text, None);
            assert_eq!(composition.pending().as_deref(), Some(text));
        }
        let (mut sent, spark) = composition.commit_typed(None, "한글");
        assert!(!spark);
        assert!(composition.pending().is_none());
        sent.push_str(&composition.commit_typed(None, " ").0);
        assert_eq!(sent, "한글 ");
    }

    /// Ctrl+A (the prefix) while 2-Set composes "하": the syllable reaches the
    /// terminal once, and nothing stays marked, so AppKit stops routing the
    /// key after the prefix to the input method first (gpui-macos keyDown's
    /// `is_composing`). The method may commit before the app's pre-shortcut
    /// commit (`commit_active_preedit`) or leave the mark for it.
    #[test]
    fn a_prefix_chord_commits_the_korean_preedit_once() {
        // `commit_active_preedit`'s terminal path: commit, then unmark.
        let shortcut = |composition: &mut Composition, sent: &mut String| {
            if let Some(text) = composition.pending() {
                sent.push_str(&composition.commit_typed(None, &text).0);
                *composition = Composition::default();
            }
        };
        for method_commits_first in [true, false] {
            let mut composition = Composition::default();
            let mut sent = String::new();
            for text in ["ㅎ", "하"] {
                composition.mark_typed(None, text, None);
            }
            assert_eq!(composition.pending().as_deref(), Some("하"));
            if method_commits_first {
                sent.push_str(&composition.commit_typed(None, "하").0);
            }
            shortcut(&mut composition, &mut sent);
            assert_eq!(sent, "하", "method commits first: {method_commits_first}");
            assert_eq!(composition.pending(), None, "nothing marked once the prefix arms");
            // A second pre-shortcut commit (Ctrl released and pressed again) sends nothing.
            shortcut(&mut composition, &mut sent);
            assert_eq!(sent, "하");
            // After the prefixed key, the next jamo composes normally.
            assert_eq!(composition.mark_typed(None, "ㄱ", None), Some(('ㄱ', 0)));
        }
    }

    #[test]
    fn only_a_changed_preedit_is_a_keystroke() {
        let mut c = Composition::default();
        assert_eq!(c.mark_typed(None, "ㅎ", None), Some(('ㅎ', 0)), "the first jamo types");
        assert_eq!(c.mark_typed(None, "ㅎ", None), None, "a duplicate notification");
        assert_eq!(c.mark_typed(None, "ㅎ", Some(0..1)), None, "moving the mark alone");
        assert_eq!(c.mark_typed(None, "한글", Some(1..2)), Some(('글', 2)), "past a wide syllable");
        assert_eq!(c.mark_typed(None, "", None), None, "a cancel");
    }

    #[test]
    fn text_committed_without_a_composition_sparks() {
        let mut c = Composition::default();
        assert_eq!(c.commit_typed(None, "é"), ("é".into(), true));
        c.mark(None, "한", None);
        assert_eq!(c.commit_typed(None, "한"), ("한".into(), false));
    }

    #[test]
    fn composition_never_splits_a_surrogate_pair() {
        let mut c = Composition::default();
        c.mark(None, "a🙂b", Some(2..2));
        assert_eq!(c.selected, 3..3);
        c.mark(Some(2..2), "한", Some(0..1));
        assert_eq!(c.text, "a🙂한b");
        assert_eq!(c.selected, 3..4);
        c.select_units(1..2);
        assert_eq!(c.selected, 1..3);
        assert_eq!(c.commit(Some(1..2), "é"), "aé한b");
    }

    #[test]
    fn utf16_ranges_address_astral_text() {
        let mut composition = Composition::default();
        composition.mark(None, "😀a", None);
        composition.mark(Some(2..3), "b", Some(0..1));
        assert_eq!(composition.text, "😀b");
        assert_eq!(composition.selected, 2..3);
    }

    #[test]
    fn terminal_tool_ime_suppresses_navigation_and_defers_search_composition() {
        assert!(super::tool_suppresses_ime(Some("copy_mode")));
        assert!(super::tool_suppresses_ime(Some("quick_select")));
        assert!(!super::tool_suppresses_ime(Some("search")));
        assert!(!super::tool_suppresses_ime(None));

        // Active IME in search defers printable keys to OS composition.
        assert!(super::tool_defers_to_ime(Some("search"), "g", Some("ㅎ"), false, false, false, false, true));
        assert!(super::tool_defers_to_ime(Some("search"), "g", Some("g"), false, false, false, false, true));
        // ASCII typing without active IME stays on direct tools.key handling.
        assert!(!super::tool_defers_to_ime(Some("search"), "a", Some("a"), false, false, false, false, false));
        // Preedit editing keys defer while composing, except Enter/Escape which finalize search.
        assert!(super::tool_defers_to_ime(Some("search"), "backspace", None, false, false, false, true, true));
        assert!(!super::tool_defers_to_ime(Some("search"), "enter", None, false, false, false, true, true));
        assert!(!super::tool_defers_to_ime(Some("search"), "escape", None, false, false, false, true, true));
        // Shortcuts and copy-mode navigation never defer to IME.
        assert!(!super::tool_defers_to_ime(Some("search"), "c", Some("c"), true, false, false, true, true));
        assert!(!super::tool_defers_to_ime(Some("copy_mode"), "g", Some("ㅎ"), false, false, false, false, true));
        assert!(!super::tool_defers_to_ime(Some("quick_select"), "a", Some("a"), false, false, false, false, true));
    }

    #[test]
    fn desktop_ime_acceptance_suppresses_modals_prefix_and_navigation_tools() {
        assert!(super::desktop_accepts_text_input(false, false, true, None));
        assert!(!super::desktop_accepts_text_input(true, false, true, None));
        assert!(!super::desktop_accepts_text_input(false, true, true, None));
        assert!(!super::desktop_accepts_text_input(false, false, true, Some("copy_mode")));
        assert!(!super::desktop_accepts_text_input(false, false, true, Some("quick_select")));
        assert!(super::desktop_accepts_text_input(false, false, true, Some("search")));
        // An editor, dictation bar, or field above a terminal in copy mode keeps IME active.
        assert!(super::desktop_accepts_text_input(false, false, false, Some("copy_mode")));
        assert!(!super::desktop_accepts_text_input(true, false, false, Some("search")));
    }

    #[test]
    fn pre_scene_composition_commit_never_consumes_or_corrupts_chord_fallback() {
        use crate::touch::{Controls, PeerCommand, PreSceneFallback};
        use gpui::Modifiers;

        let mut bar = Controls::default();
        bar.strip = true;
        bar.peer_command("k", 1, PeerCommand::Hello);

        // 1. Non-matching composition ("한") committed before Ctrl+c pre-scene fallback:
        //    "한" commits untouched and the subsequent fallback 'c' is still dropped.
        let plain_c = Keystroke { modifiers: Modifiers::default(), key: "c".into(), key_char: Some("c".into()) };
        bar.peer_command("k", 2, PeerCommand::Cycle(1)); // Ctrl
        assert!(bar.stroke(&plain_c, crate::input::KeyAction::Press).is_some());
        let mut comp = Composition::default();
        comp.mark(None, "한", None);
        assert_eq!(
            super::resolve_pre_scene_commit(&mut bar, None, !comp.text.is_empty(), true, "한"),
            PreSceneFallback::Keep
        );
        assert_eq!(comp.commit_typed(None, "한").0, "한");
        assert_eq!(
            super::resolve_pre_scene_commit(&mut bar, None, !comp.text.is_empty(), true, "c"),
            PreSceneFallback::Drop
        );

        // 2. Matching composition ("c") committed before Ctrl+c pre-scene fallback:
        //    composition "c" is not dropped, and the real fallback 'c' is still blocked.
        bar.peer_command("k", 3, PeerCommand::Cycle(1)); // Ctrl
        assert!(bar.stroke(&plain_c, crate::input::KeyAction::Press).is_some());
        comp.mark(None, "c", None);
        assert_eq!(
            super::resolve_pre_scene_commit(&mut bar, None, !comp.text.is_empty(), true, "c"),
            PreSceneFallback::Keep
        );
        assert_eq!(comp.commit_typed(None, "c").0, "c");
        assert_eq!(
            super::resolve_pre_scene_commit(&mut bar, None, !comp.text.is_empty(), true, "c"),
            PreSceneFallback::Drop
        );

        // 3. Matching composition ("a") committed before one-shot Shift+a:
        //    composition stays "a" and the fallback becomes "A" ("aA", never "Aa").
        let plain_a = Keystroke { modifiers: Modifiers::default(), key: "a".into(), key_char: Some("a".into()) };
        bar.peer_command("k", 4, PeerCommand::Cycle(4)); // Shift
        assert!(bar.stroke(&plain_a, crate::input::KeyAction::Press).is_some());
        comp.mark(None, "a", None);
        assert_eq!(
            super::resolve_pre_scene_commit(&mut bar, None, !comp.text.is_empty(), true, "a"),
            PreSceneFallback::Keep
        );
        assert_eq!(comp.commit_typed(None, "a").0, "a");
        assert_eq!(
            super::resolve_pre_scene_commit(&mut bar, None, !comp.text.is_empty(), true, "a"),
            PreSceneFallback::Replace("A".into())
        );

        // 4. SharedKey path after committing composition still finds touched_down intact.
        bar.peer_command("k", 5, PeerCommand::Cycle(1)); // Ctrl
        assert!(bar.stroke(&plain_c, crate::input::KeyAction::Press).is_some());
        comp.mark(None, "한", None);
        assert_eq!(
            super::resolve_pre_scene_commit(&mut bar, None, !comp.text.is_empty(), true, "한"),
            PreSceneFallback::Keep
        );
        assert_eq!(comp.commit_typed(None, "한").0, "한");
        let (orig, stroke) = bar.take_touched_down().expect("SharedKey fallback keeps touched_down");
        assert_eq!(orig.as_deref(), Some("c"));
        assert!(stroke.modifiers.control && stroke.key_char.is_none());
    }
}
