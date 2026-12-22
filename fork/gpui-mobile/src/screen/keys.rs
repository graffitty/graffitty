//! On-screen keyboard text to GPUI keystrokes.
//!
//! Soft keyboards deliver committed text, not key codes. Each character
//! becomes the keystroke a hardware keyboard would produce, so key bindings
//! and terminal key encoding see Enter, Tab and Backspace as keys.

#![cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]

use gpui::{Keystroke, Modifiers};

/// The keystroke for one typed character.
pub(crate) fn keystroke_for_char(ch: char, modifiers: Modifiers) -> Keystroke {
    let named = match ch {
        '\n' | '\r' => Some("enter"),
        '\t' => Some("tab"),
        ' ' => Some("space"),
        '\u{1b}' => Some("escape"),
        '\u{8}' | '\u{7f}' => Some("backspace"),
        _ => None,
    };
    if let Some(key) = named {
        let key_char = match ch {
            ' ' => Some(" ".to_owned()),
            '\n' | '\r' => Some("\n".to_owned()),
            '\t' => Some("\t".to_owned()),
            _ => None,
        };
        return Keystroke { modifiers, key: key.to_owned(), key_char };
    }
    let mut modifiers = modifiers;
    let key = if ch.is_ascii_uppercase() {
        modifiers.shift = true;
        ch.to_ascii_lowercase().to_string()
    } else {
        ch.to_string()
    };
    // Control and Alt chords carry no typed text, as on a hardware keyboard.
    let key_char = (!modifiers.control && !modifiers.alt && !modifiers.platform).then(|| ch.to_string());
    Keystroke { modifiers, key, key_char }
}

/// The keystrokes for a committed string, one per character.
#[cfg_attr(target_os = "android", allow(dead_code))]
pub(crate) fn keystrokes_for_text(text: &str, modifiers: Modifiers) -> Vec<Keystroke> {
    text.chars().map(|ch| keystroke_for_char(ch, modifiers)).collect()
}

/// The Backspace key.
#[cfg_attr(target_os = "android", allow(dead_code))]
pub(crate) fn backspace(modifiers: Modifiers) -> Keystroke {
    Keystroke { modifiers, key: "backspace".into(), key_char: None }
}

/// The press Android Back offers the front window ([`gpui::MOBILE_BACK_KEY`]):
/// no modifiers and no text, so nothing can type it into a terminal.
#[cfg_attr(target_os = "ios", allow(dead_code))]
pub(crate) fn back_press() -> gpui::KeyDownEvent {
    let keystroke = Keystroke { modifiers: Modifiers::default(), key: gpui::MOBILE_BACK_KEY.into(), key_char: None };
    gpui::KeyDownEvent { keystroke, is_held: false, prefer_character_input: false }
}

/// Whether the front window took Back (closed a menu or dialog): a
/// listener stopped the press. No window or no listener leaves it unused.
#[cfg_attr(target_os = "ios", allow(dead_code))]
pub(crate) fn back_taken(result: Option<gpui::DispatchEventResult>) -> bool {
    result.is_some_and(|result| !result.propagate)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_and_shift() {
        let k = keystroke_for_char('a', Modifiers::default());
        assert_eq!((k.key.as_str(), k.key_char.as_deref(), k.modifiers.shift), ("a", Some("a"), false));
        let k = keystroke_for_char('A', Modifiers::default());
        assert_eq!((k.key.as_str(), k.key_char.as_deref(), k.modifiers.shift), ("a", Some("A"), true));
    }

    #[test]
    fn named_keys() {
        let keys: Vec<_> = keystrokes_for_text("\n\t ", Modifiers::default())
            .into_iter()
            .map(|k| k.key)
            .collect();
        assert_eq!(keys, ["enter", "tab", "space"]);
        assert_eq!(backspace(Modifiers::default()).key, "backspace");
    }

    #[test]
    fn non_ascii_text_keeps_its_character() {
        let k = keystroke_for_char('한', Modifiers::default());
        assert_eq!((k.key.as_str(), k.key_char.as_deref()), ("한", Some("한")));
    }

    #[test]
    fn back_is_a_bare_press_taken_only_when_stopped() {
        let press = back_press();
        assert_eq!((press.keystroke.key.as_str(), press.keystroke.key_char, press.is_held), ("back", None, false));
        assert_eq!(press.keystroke.modifiers, Modifiers::default());
        assert!(!back_taken(None));
        let result = |propagate| Some(gpui::DispatchEventResult { propagate, default_prevented: false });
        assert!(!back_taken(result(true)));
        assert!(back_taken(result(false)));
    }

    #[test]
    fn control_chords_have_no_text() {
        let k = keystroke_for_char('c', Modifiers::control());
        assert_eq!((k.key.as_str(), k.key_char, k.modifiers.control), ("c", None, true));
    }
}
