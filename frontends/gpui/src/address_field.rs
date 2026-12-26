//! LineEdit for the Chromium address: a caret and a selection that keys,
//! clicks and drags move, scrolled so the caret stays in view.
use graffitty_terminal_core::{text_words, utf16};

#[derive(Default, Clone, Debug, PartialEq)]
pub(super) struct Field {
    pub text: String,
    /// Byte offsets: the selection runs from `anchor` to `caret`.
    pub anchor: usize,
    pub caret: usize,
    /// The input method's composition (byte offsets): typed, not yet final.
    /// Any other edit or caret move leaves it as ordinary text.
    pub marked: Option<std::ops::Range<usize>>,
}

impl Field {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    pub(crate) fn native(&self, id: String, bounds: gpui::Bounds<gpui::Pixels>, kind: gpui::TextInputKind,
        masked: bool, placeholder: String) -> gpui::NativeTextField {
        gpui::NativeTextField { covered: false, pointer_covered: false, id, bounds, kind, masked, placeholder, text: self.text.clone(), selection: self.utf16_selection().0 }
    }

    pub(crate) fn select_units(&mut self, range: std::ops::Range<usize>) {
        self.anchor = self.byte(range.start);
        self.caret = self.byte(range.end);
    }

    pub fn new(text: String) -> Self {
        Self { caret: text.len(), anchor: text.len(), text, marked: None }
    }

    /// The byte offset of UTF-16 offset `unit`, clamped to the text.
    pub fn byte(&self, unit: usize) -> usize {
        utf16::boundary(&self.text, unit).0
    }

    /// The UTF-16 offset of byte offset `byte`.
    pub fn unit(&self, byte: usize) -> usize {
        self.text[..self.boundary(byte)].encode_utf16().count()
    }

    /// The text in UTF-16 `range`, clamped to the text, and that range.
    pub fn utf16_text(&self, range: std::ops::Range<usize>) -> (String, std::ops::Range<usize>) {
        let (bytes, actual) = utf16::range(&self.text, range);
        (self.text[bytes].to_owned(), actual)
    }

    /// The selection in UTF-16 units, and whether the caret leads it.
    pub fn utf16_selection(&self) -> (std::ops::Range<usize>, bool) {
        let range = self.selection();
        (self.unit(range.start)..self.unit(range.end), self.caret < self.anchor)
    }

    /// The composition in UTF-16 units.
    pub fn utf16_marked(&self) -> Option<std::ops::Range<usize>> {
        self.marked.clone().map(|range| self.unit(range.start)..self.unit(range.end))
    }

    /// Selects what an input method replaces: `range` (UTF-16) when it
    /// names one, else the marked text, else the selection.
    pub(super) fn target(&mut self, range: Option<std::ops::Range<usize>>) {
        let marked = self.marked.take();
        if let Some(range) = range.map(|r| self.byte(r.start)..self.byte(r.end)).or(marked) {
            self.anchor = range.start;
            self.caret = range.end;
        }
    }

    /// Text an input method commits: it replaces the composition.
    pub fn commit(&mut self, range: Option<std::ops::Range<usize>>, text: &str) {
        self.target(range);
        self.insert(text);
    }

    /// An input method's composition: replaces like [`Self::commit`], stays
    /// marked, and selects `selected` (UTF-16, inside `text`), else puts the
    /// caret after it.
    pub fn mark(&mut self, range: Option<std::ops::Range<usize>>, text: &str, selected: Option<std::ops::Range<usize>>) {
        self.target(range);
        let start = self.selection().start;
        self.insert(text);
        let end = self.caret;
        self.marked = (end > start).then_some(start..end);
        if let Some(selected) = selected {
            let offset = self.unit(start);
            (self.anchor, self.caret) =
                (self.byte(offset.saturating_add(selected.start)).min(end), self.byte(offset.saturating_add(selected.end)).min(end));
        }
    }

    pub fn selection(&self) -> std::ops::Range<usize> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }

    pub fn selected_text(&self) -> &str {
        &self.text[self.selection()]
    }

    pub fn select_all(&mut self) {
        self.marked = None;
        self.anchor = 0;
        self.caret = self.text.len();
    }

    /// Replaces the selection (or inserts at the caret).
    pub fn insert(&mut self, text: &str) {
        self.marked = None;
        let range = self.selection();
        let text: String = text.chars().filter(|c| !c.is_control()).collect();
        self.text.replace_range(range.clone(), &text);
        self.caret = range.start + text.len();
        self.anchor = self.caret;
    }

    fn previous(&self, at: usize) -> usize {
        self.text[..at].char_indices().next_back().map_or(0, |(i, _)| i)
    }

    fn next(&self, at: usize) -> usize {
        at + self.text[at..].chars().next().map_or(0, char::len_utf8)
    }

    /// Backspace or Delete: the selection, else one character.
    pub fn delete(&mut self, forward: bool) {
        if self.selection().is_empty() {
            self.anchor = if forward { self.next(self.caret) } else { self.previous(self.caret) };
        }
        self.insert("");
    }

    /// Left, Right, Home or End (Command+Left/Right too); Shift extends.
    pub fn move_caret(&mut self, key: &str, command: bool, extend: bool) {
        self.marked = None;
        let range = self.selection();
        self.caret = match key {
            "home" => 0,
            "end" => self.text.len(),
            "left" if command => 0,
            "right" if command => self.text.len(),
            "left" if !range.is_empty() && !extend => range.start,
            "right" if !range.is_empty() && !extend => range.end,
            "left" => self.previous(self.caret),
            _ => self.next(self.caret),
        };
        if !extend {
            self.anchor = self.caret;
        }
    }

    /// LineEdit's word breaks: the start of the word before byte `at`.
    fn word_left(&self, at: usize) -> usize {
        let before: Vec<(usize, char)> = self.text[..at].char_indices().collect();
        let mut index = before.len();
        while index > 0 && !is_word(before[index - 1].1) {
            index -= 1;
        }
        while index > 0 && is_word(before[index - 1].1) {
            index -= 1;
        }
        before.get(index).map_or(at, |(byte, _)| *byte)
    }

    /// The end of the word after byte `at`.
    fn word_right(&self, at: usize) -> usize {
        let mut chars = self.text[at..].char_indices().peekable();
        while chars.next_if(|(_, c)| !is_word(*c)).is_some() {}
        while chars.next_if(|(_, c)| is_word(*c)).is_some() {}
        chars.peek().map_or(self.text.len(), |(offset, _)| at + offset)
    }

    /// Alt+Left/Right (Ctrl off macOS): the caret moves a word; Shift extends.
    pub fn move_word(&mut self, forward: bool, extend: bool) {
        self.marked = None;
        self.caret = if forward { self.word_right(self.caret) } else { self.word_left(self.caret) };
        if !extend {
            self.anchor = self.caret;
        }
    }

    /// Alt+Backspace/Delete (Ctrl off macOS): the selection, else to the
    /// word's edge.
    pub fn delete_word(&mut self, forward: bool) {
        if self.selection().is_empty() {
            self.anchor = if forward { self.word_right(self.caret) } else { self.word_left(self.caret) };
        }
        self.insert("");
    }

    /// Command+Backspace/Delete: the selection, else to the field's edge.
    pub fn delete_to_edge(&mut self, forward: bool) {
        if self.selection().is_empty() {
            self.anchor = if forward { self.text.len() } else { 0 };
        }
        self.insert("");
    }

    /// A press at byte `index`: one click places the caret (Shift extends),
    /// two select the word, three everything.
    pub fn press(&mut self, index: usize, clicks: usize, extend: bool) {
        self.marked = None;
        let index = self.boundary(index);
        match clicks {
            0 | 1 => {
                self.caret = index;
                if !extend {
                    self.anchor = index;
                }
            }
            2 => {
                let first = self.text[..index].rfind('\n').map_or(0, |i| i + 1);
                let line = self.text[first..].split('\n').next().unwrap_or_default();
                let chars: Vec<char> = line.chars().collect();
                let column = self.text[first..index].chars().count();
                let (start, end) = text_words::word_range(&chars, column, text_words::DEFAULT_WORD_BOUNDARIES);
                let byte = |column: usize| first + line.char_indices().nth(column).map_or(line.len(), |(b, _)| b);
                (self.anchor, self.caret) = (byte(start), byte(end));
            }
            _ => self.select_all(),
        }
    }

    pub fn drag_to(&mut self, index: usize) {
        self.caret = self.boundary(index);
    }

    fn boundary(&self, index: usize) -> usize {
        self.text.floor_char_boundary(index.min(self.text.len()))
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// LineEdit's undo stack: each edit saves the text and caret before it; a
/// composition saves once, when it starts.
#[derive(Default, Clone, Debug)]
pub(super) struct History {
    undo: Vec<(String, usize)>,
    redo: Vec<(String, usize)>,
}

impl History {
    /// After an edit from `before`: a changed text can be undone.
    pub fn record(&mut self, before: &Field, after: &Field) {
        if before.text != after.text && before.marked.is_none() {
            self.undo.push((before.text.clone(), before.caret));
            self.redo.clear();
        }
    }

    /// Overwrites the saved texts in memory.
    pub fn wipe(&mut self) {
        for (text, _) in self.undo.iter_mut().chain(&mut self.redo) {
            zeroize::Zeroize::zeroize(text);
        }
        *self = Self::default();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Undo (or redo): the saved text, caret there, nothing selected.
    pub fn step(&mut self, field: &mut Field, redo: bool) {
        let (from, to) = if redo { (&mut self.redo, &mut self.undo) } else { (&mut self.undo, &mut self.redo) };
        let Some((text, caret)) = from.pop() else { return };
        to.push((std::mem::replace(&mut field.text, text), field.caret));
        field.marked = None;
        field.caret = field.boundary(caret);
        field.anchor = field.caret;
    }
}

/// What a key asks of a field beyond editing it.
#[derive(Debug, PartialEq)]
pub(super) enum KeyEdit {
    /// Not a field key: the caller handles it.
    Unhandled,
    Done,
    /// Copy (or cut, already deleted) this text to the clipboard.
    Copy(String),
    /// Insert the clipboard's text.
    Paste,
}

/// LineEdit's keys: `mac` uses Command for edges and clipboard, Alt for
/// words, and Control+A/E for line ends; elsewhere Control does clipboard
/// and words. Undoable edits are recorded.
pub(super) fn edit_key(field: &mut Field, history: &mut History, k: &gpui::Keystroke, mac: bool) -> KeyEdit {
    match (caret_key(field, history, k, mac), typed(k)) {
        (KeyEdit::Unhandled, Some(text)) => {
            paste(field, history, text);
            KeyEdit::Done
        }
        (result, _) => result,
    }
}

/// The text a key types.
pub(super) fn typed(k: &gpui::Keystroke) -> Option<&str> {
    k.key_char.as_deref().filter(|_| !k.modifiers.platform && !k.modifiers.control)
}

/// [`edit_key`] without typing: `Unhandled` for a key that types.
pub(super) fn caret_key(field: &mut Field, history: &mut History, k: &gpui::Keystroke, mac: bool) -> KeyEdit {
    let m = k.modifiers;
    let command = if mac { m.platform } else { m.control };
    let word = if mac { m.alt && !m.platform } else { m.control && !m.alt };
    let key = k.key.as_str();
    let before = field.clone();
    let result = match key {
        "z" if command && !m.alt => {
            history.step(field, m.shift);
            return KeyEdit::Done;
        }
        "y" if command && !mac && !m.alt && !m.shift => {
            history.step(field, true);
            return KeyEdit::Done;
        }
        "a" if command && !m.alt => {
            field.select_all();
            KeyEdit::Done
        }
        "a" | "e" if mac && m.control && !m.platform && !m.alt => {
            field.move_caret(if key == "a" { "home" } else { "end" }, false, m.shift);
            KeyEdit::Done
        }
        "c" | "x" if command && !m.alt => {
            let text = field.selected_text().to_owned();
            if text.is_empty() {
                KeyEdit::Done
            } else {
                if key == "x" {
                    field.insert("");
                }
                KeyEdit::Copy(text)
            }
        }
        "v" if command && !m.alt => return KeyEdit::Paste,
        "left" | "right" if word => {
            field.move_word(key == "right", m.shift);
            KeyEdit::Done
        }
        "left" | "right" | "home" | "end" => {
            field.move_caret(key, command, m.shift);
            KeyEdit::Done
        }
        "backspace" | "delete" if word => {
            field.delete_word(key == "delete");
            KeyEdit::Done
        }
        "backspace" | "delete" if command && mac => {
            field.delete_to_edge(key == "delete");
            KeyEdit::Done
        }
        "backspace" | "delete" => {
            field.delete(key == "delete");
            KeyEdit::Done
        }
        _ => return KeyEdit::Unhandled,
    };
    history.record(&before, field);
    result
}

/// Pastes `text` as LineEdit does: escapes (newlines, tabs) dropped.
pub(super) fn paste(field: &mut Field, history: &mut History, text: &str) {
    let before = field.clone();
    field.insert(text);
    history.record(&before, field);
}

/// LineEdit's Text Writing Direction.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) enum Direction {
    /// Same as Layout Direction: the app's layout is left to right.
    #[default]
    Inherited,
    /// Auto-Detect Direction: the first strong character decides.
    Auto,
    Ltr,
    Rtl,
}

/// How a field draws its text: LineEdit's writing direction and Display
/// Control Characters.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) struct Look {
    pub direction: Direction,
    pub controls: bool,
}

impl Look {
    /// Whether `text` lays out right to left (right-aligned).
    pub fn rtl(&self, text: &str) -> bool {
        match self.direction {
            Direction::Rtl => true,
            Direction::Auto => text.chars().find_map(|c| if strong_rtl(c) { Some(true) } else { c.is_alphabetic().then_some(false) })
                .unwrap_or(false),
            Direction::Inherited | Direction::Ltr => false,
        }
    }
}

/// A strong right-to-left letter (Hebrew, Arabic, Syriac, Thaana, N'Ko and
/// their presentation forms and supplements).
pub(super) fn strong_rtl(c: char) -> bool {
    matches!(c as u32, 0x0590..=0x08FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFF | 0x10800..=0x10FFF | 0x1E800..=0x1EFFF)
}

/// LineEdit's Insert Control Character rows (None: a separator).
pub(super) const CONTROL_CHARACTERS: [Option<(&str, char)>; 18] = [
    Some(("Left-to-Right Mark (LRM)", '\u{200E}')),
    Some(("Right-to-Left Mark (RLM)", '\u{200F}')),
    Some(("Start of Left-to-Right Embedding (LRE)", '\u{202A}')),
    Some(("Start of Right-to-Left Embedding (RLE)", '\u{202B}')),
    Some(("Start of Left-to-Right Override (LRO)", '\u{202D}')),
    Some(("Start of Right-to-Left Override (RLO)", '\u{202E}')),
    Some(("Pop Direction Formatting (PDF)", '\u{202C}')),
    None,
    Some(("Arabic Letter Mark (ALM)", '\u{061C}')),
    Some(("Left-to-Right Isolate (LRI)", '\u{2066}')),
    Some(("Right-to-Left Isolate (RLI)", '\u{2067}')),
    Some(("First Strong Isolate (FSI)", '\u{2068}')),
    Some(("Pop Direction Isolate (PDI)", '\u{2069}')),
    None,
    Some(("Zero-Width Joiner (ZWJ)", '\u{200D}')),
    Some(("Zero-Width Non-Joiner (ZWNJ)", '\u{200C}')),
    Some(("Word Joiner (WJ)", '\u{2060}')),
    Some(("Soft Hyphen (SHY)", '\u{00AD}')),
];

fn is_control_character(c: char) -> bool {
    CONTROL_CHARACTERS.iter().flatten().any(|(_, control)| *control == c)
}

/// The text a field draws: with `controls`, each control character shows
/// as its code in brackets. Also each char boundary's (field byte, drawn
/// byte).
pub(super) fn shown(text: &str, controls: bool) -> (String, Vec<(usize, usize)>) {
    let mut drawn = String::with_capacity(text.len());
    let mut map = Vec::with_capacity(text.len() + 1);
    for (byte, c) in text.char_indices() {
        map.push((byte, drawn.len()));
        if controls && is_control_character(c) {
            drawn.push_str(&format!("[{:04X}]", c as u32));
        } else {
            drawn.push(c);
        }
    }
    map.push((text.len(), drawn.len()));
    (drawn, map)
}

/// The drawn byte of field byte `byte`.
pub(super) fn drawn_byte(map: &[(usize, usize)], byte: usize) -> usize {
    map.iter().rev().find(|(field, _)| *field <= byte).map_or(0, |(_, drawn)| *drawn)
}

/// The field byte nearest drawn byte `drawn`: inside a shown control
/// character, its nearer edge.
pub(super) fn field_byte(map: &[(usize, usize)], drawn: usize) -> usize {
    let at = map.iter().rposition(|(_, d)| *d <= drawn).unwrap_or(0);
    let (field, start) = map[at];
    match map.get(at + 1) {
        Some(&(next, end)) if drawn > start && (drawn - start) * 2 >= end - start => next,
        _ => field,
    }
}

/// A short RTL line aligns to the right. Preserve scroll while layout has no width.
pub(super) fn line_offset(scroll: f32, caret: f32, width: f32, text: f32, rtl: bool) -> f32 {
    if width <= 0. {
        scroll
    } else if rtl && text < width {
        // Keep a right-edge insertion bar inside the clip.
        (text - width + 1.).min(0.)
    } else {
        scroll_for(scroll, caret, width, text)
    }
}

/// The scroll that keeps `caret_x` inside a field `width` wide, from the
/// previous `scroll`: LineEdit scrolls only as far as the caret needs.
pub(super) fn scroll_for(scroll: f32, caret_x: f32, width: f32, text_width: f32) -> f32 {
    let margin = 2.;
    let mut scroll = scroll.min((text_width - width + margin).max(0.));
    if caret_x - scroll > width - margin {
        scroll = caret_x - width + margin;
    }
    if caret_x < scroll {
        scroll = caret_x;
    }
    scroll.max(0.)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editing_follows_line_edit() {
        let mut field = Field::new("https://a.dev/x".into());
        field.select_all();
        field.insert("ex");
        assert_eq!((field.text.as_str(), field.caret), ("ex", 2));
        field.move_caret("left", false, false);
        field.insert("n");
        assert_eq!(field.text, "enx");
        field.move_caret("home", false, true);
        assert_eq!(field.selected_text(), "en");
        field.delete(false);
        assert_eq!(field.text, "x");
        field.move_caret("end", false, false);
        field.delete(false);
        field.delete(false);
        assert_eq!((field.text.as_str(), field.caret), ("", 0));
    }

    #[test]
    fn clicks_place_select_words_and_all() {
        let mut field = Field::new("open example.com now".into());
        field.press(3, 1, false);
        assert_eq!((field.anchor, field.caret), (3, 3));
        field.drag_to(9);
        assert_eq!(field.selected_text(), "n exam");
        field.press(8, 2, false);
        assert_eq!(field.selected_text(), "example.com");
        field.press(0, 3, false);
        assert_eq!(field.selected_text(), field.text);
    }

    /// Typing 한 then 국 on a Korean keyboard: each new jamo replaces the
    /// marked syllable, and the committed one stays before the next.
    #[test]
    fn marked_text_is_replaced_not_appended() {
        let mut field = Field::new("a".into());
        for preview in ["ㅎ", "하", "한"] {
            field.mark(None, preview, Some(preview.encode_utf16().count()..preview.encode_utf16().count()));
        }
        assert_eq!((field.text.as_str(), field.marked.clone()), ("a한", Some(1..4)));
        field.commit(None, "한");
        field.mark(None, "ㄱ", None);
        assert_eq!((field.text.as_str(), field.caret), ("a한ㄱ", 7));
        field.mark(None, "", None);
        assert_eq!((field.text.as_str(), field.marked.clone()), ("a한", None));
    }

    #[test]
    fn marked_text_ends_with_an_edit_and_follows_utf16_ranges() {
        let mut field = Field::new("😀x".into());
        assert_eq!((field.byte(2), field.unit(4)), (4, 2));
        field.mark(Some(2..3), "y", None);
        assert_eq!((field.text.as_str(), field.marked.clone()), ("😀y", Some(4..5)));
        field.move_caret("left", false, false);
        assert_eq!(field.marked, None, "a caret move leaves the text as typed");
        field.commit(None, "z");
        assert_eq!(field.text, "😀zy");
    }

    /// Android's keyboard deletes a range the field reported, then commits.
    #[test]
    fn input_methods_read_the_field_in_utf16() {
        let mut field = Field::new("😀ab".into());
        assert_eq!(field.utf16_text(1..9), ("ab".to_owned(), 2..4));
        assert_eq!(field.utf16_text(2..3).0, "a");
        field.press(4, 1, false);
        field.drag_to(5);
        assert_eq!(field.utf16_selection(), (2..3, false));
        field.commit(Some(3..4), "");
        assert_eq!(field.text, "😀a");
        field.mark(None, "한", None);
        assert_eq!(field.utf16_marked(), Some(3..4));
    }

    fn key(field: &mut Field, history: &mut History, chord: &'static str, mac: bool) -> KeyEdit {
        edit_key(field, history, &gpui::Keystroke::parse(chord).unwrap(), mac)
    }

    #[test]
    fn words_move_and_delete_like_line_edit() {
        let mut field = Field::new("https://a.dev/some_path x".into());
        let mut history = History::default();
        key(&mut field, &mut history, "alt-left", true);
        assert_eq!(field.caret, 24);
        key(&mut field, &mut history, "alt-left", true);
        assert_eq!(field.caret, 14, "underscores join a word");
        key(&mut field, &mut history, "alt-shift-right", true);
        assert_eq!(field.selected_text(), "some_path");
        key(&mut field, &mut history, "ctrl-left", false);
        assert_eq!((field.caret, field.anchor), (14, 14));
        key(&mut field, &mut history, "alt-backspace", true);
        assert_eq!(field.text, "https://a.some_path x");
        key(&mut field, &mut history, "ctrl-delete", false);
        assert_eq!(field.text, "https://a. x");
        key(&mut field, &mut history, "cmd-backspace", true);
        assert_eq!((field.text.as_str(), field.caret), (" x", 0));
        key(&mut field, &mut history, "ctrl-e", true);
        assert_eq!(field.caret, 2);
    }

    #[test]
    fn edits_undo_and_redo() {
        let mut field = Field::new("ab".into());
        let mut history = History::default();
        key(&mut field, &mut history, "c->c", true);
        key(&mut field, &mut history, "backspace", true);
        key(&mut field, &mut history, "left", true);
        assert_eq!(field.text, "ab");
        key(&mut field, &mut history, "cmd-z", true);
        assert_eq!((field.text.as_str(), field.caret), ("abc", 3));
        key(&mut field, &mut history, "cmd-z", true);
        assert_eq!(field.text, "ab");
        key(&mut field, &mut history, "cmd-shift-z", true);
        assert_eq!(field.text, "abc");
        key(&mut field, &mut history, "ctrl-y", false);
        assert_eq!(field.text, "ab");
        key(&mut field, &mut history, "end", true);
        key(&mut field, &mut history, "d->d", true);
        assert!(!history.can_redo(), "a new edit drops the redo");
        // A composition undoes as one edit.
        let before = field.clone();
        field.mark(None, "ㅎ", None);
        history.record(&before, &field);
        let before = field.clone();
        field.commit(None, "한");
        history.record(&before, &field);
        history.step(&mut field, false);
        assert_eq!(field.text, "abd");
    }

    #[test]
    fn clipboard_keys_ask_the_caller() {
        let mut field = Field::new("a\nb".into());
        let mut history = History::default();
        assert_eq!(key(&mut field, &mut history, "cmd-c", true), KeyEdit::Done, "nothing selected");
        field.select_all();
        assert_eq!(key(&mut field, &mut history, "ctrl-x", false), KeyEdit::Copy("a\nb".into()));
        assert_eq!(field.text, "");
        assert_eq!(key(&mut field, &mut history, "cmd-v", true), KeyEdit::Paste);
        paste(&mut field, &mut history, "x\ny\tz");
        assert_eq!(field.text, "xyz");
        assert_eq!(key(&mut field, &mut history, "cmd-r", true), KeyEdit::Unhandled);
    }

    #[test]
    fn control_characters_show_and_map_back() {
        let (drawn, map) = shown("a\u{200E}b", true);
        assert_eq!(drawn, "a[200E]b");
        assert_eq!(drawn_byte(&map, 4), 7, "after the mark");
        assert_eq!(field_byte(&map, 2), 1, "nearer the mark's start");
        assert_eq!(field_byte(&map, 5), 4, "nearer its end");
        assert_eq!(field_byte(&map, 8), 5);
        let (drawn, map) = shown("a\u{200E}b", false);
        assert_eq!((drawn.as_str(), drawn_byte(&map, 4)), ("a\u{200E}b", 4));
    }

    #[test]
    fn directions_follow_line_edit() {
        let auto = Look { direction: Direction::Auto, controls: false };
        assert!(auto.rtl("  שלום abc"));
        assert!(!auto.rtl("1 abc שלום"));
        assert!(!Look::default().rtl("שלום"));
        assert!(Look { direction: Direction::Rtl, controls: false }.rtl("abc"));
    }

    #[test]
    fn a_prefilled_field_uses_the_current_width_on_focus_and_resize() {
        let first = line_offset(0., 90., 0., 90., false);
        assert_eq!(first, 0.);
        let narrow = line_offset(first, 90., 60., 90., false);
        assert_eq!(narrow, 32.);
        assert_eq!(line_offset(narrow, 90., 120., 90., false), 0.);
        assert_eq!(line_offset(narrow, 0., 120., 90., true), -29.);
        assert_eq!(line_offset(-29., 0., 60., 90., true), 0.);
        assert_eq!(line_offset(0., 0., 90.5, 90., true), 0.);
    }

    #[test]
    fn the_caret_stays_in_view() {
        assert_eq!(scroll_for(0., 50., 100., 300.), 0.);
        assert_eq!(scroll_for(0., 250., 100., 300.), 152.);
        assert_eq!(scroll_for(152., 20., 100., 300.), 20.);
        assert_eq!(scroll_for(152., 120., 100., 120.), 22.);
    }
}
