//! iPad hardware keyboard: UIKit presses (USB HID usages and
//! `UIKeyModifierFlags`) to GPUI keystrokes, and which presses stay on
//! UIKit's text path.
//!
//! - While the keyboard is up the hidden text view is first responder.
//!   Characters, Space, Enter and Backspace stay on UIKit's text path, so
//!   input methods compose; Escape, arrows, Tab, navigation and function
//!   keys and shortcuts become GPUI key events.
//! - The Metal view forwards typing to GPUI. Both views leave input-source
//!   switching to iPadOS.

use gpui::{Keystroke, Modifiers};

const CAPS_LOCK: u32 = 1 << 16;
const SHIFT: u32 = 1 << 17;
const CONTROL: u32 = 1 << 18;
const ALT: u32 = 1 << 19;
const COMMAND: u32 = 1 << 20;

/// Initial delay and interval of a held key's repeats, in seconds.
pub(crate) const REPEAT_DELAY: f64 = 0.4;
pub(crate) const REPEAT_INTERVAL: f64 = 0.05;

/// Where one press goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Route {
    /// UIKit text input or system handling.
    Text,
    /// A GPUI key event.
    Key,
    /// A modifier key: a GPUI modifiers change (and UIKit sees it too).
    Modifier,
}

/// `UIKeyModifierFlags` as GPUI modifiers.
pub(crate) fn modifiers(flags: u32) -> Modifiers {
    Modifiers {
        control: flags & CONTROL != 0,
        alt: flags & ALT != 0,
        shift: flags & SHIFT != 0,
        platform: flags & COMMAND != 0,
        function: false,
    }
}

/// Caps Lock is on.
pub(crate) fn caps_lock(flags: u32) -> bool {
    flags & CAPS_LOCK != 0
}

/// Korean Apple keyboards label Caps Lock 한/A. Keep both halves of the
/// press in the responder chain even when it reaches the Metal view.
pub(crate) fn forward_modifier(code: u32, text_view: bool) -> bool {
    text_view || code == 0x39
}

/// How `pressesEnded`/`pressesCancelled` handles a modifier key: returns
/// `(notify_modifiers_changed, forward_to_super)`. While a child responder
/// (`GPUITextInputView` or `GPUIFormField`) owns first responder, bubbling
/// modifier releases on the Metal view must continue to UIKit/iPadOS untouched
/// and only notify GPUI if the Metal view itself still held that modifier.
pub(crate) fn ended_modifier_action(
    code: u32,
    text_view: bool,
    first_responder: bool,
    was_held: bool,
) -> (bool, bool) {
    if !text_view && !first_responder {
        (was_held, true)
    } else {
        (true, forward_modifier(code, text_view))
    }
}

/// Paired KeyDown and KeyUp events for UIKit's `deleteBackward`, matching
/// `dispatch_enter_key` and Android's `screen::window::delete_backward` so
/// Kitty key-release tracking stays balanced.
pub(crate) fn delete_backward_events() -> [gpui::PlatformInput; 2] {
    let keystroke = Keystroke {
        modifiers: Modifiers::default(),
        key: "backspace".to_string(),
        key_char: None,
    };
    [
        gpui::PlatformInput::KeyDown(gpui::KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        }),
        gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }),
    ]
}

/// Left/right Control, Shift, Option and Command, and Caps Lock.
fn is_modifier(code: u32) -> bool {
    matches!(code, 0xE0..=0xE7 | 0x39)
}

/// The `UIKeyModifierFlags` bit a held modifier key sets; 0 for others
/// (Caps Lock reports its state in every press's flags).
pub(crate) fn modifier_flag(code: u32) -> u32 {
    match code {
        0xE0 | 0xE4 => CONTROL,
        0xE1 | 0xE5 => SHIFT,
        0xE2 | 0xE6 => ALT,
        0xE3 | 0xE7 => COMMAND,
        _ => 0,
    }
}

/// Keys GPUI names rather than types.
fn named(code: u32) -> Option<&'static str> {
    Some(match code {
        0x28 | 0x58 => "enter",
        0x29 => "escape",
        0x2A => "backspace",
        0x2B => "tab",
        0x2C => "space",
        0x3A..=0x45 => ["f1", "f2", "f3", "f4", "f5", "f6", "f7", "f8", "f9", "f10", "f11", "f12"][(code - 0x3A) as usize],
        0x68..=0x73 => ["f13", "f14", "f15", "f16", "f17", "f18", "f19", "f20", "f21", "f22", "f23", "f24"][(code - 0x68) as usize],
        0x49 => "insert",
        0x4A => "home",
        0x4B => "pageup",
        0x4C => "delete",
        0x4D => "end",
        0x4E => "pagedown",
        0x4F => "right",
        0x50 => "left",
        0x51 => "down",
        0x52 => "up",
        _ => return None,
    })
}

/// A printable key's US-layout character, when UIKit reports none.
fn printable(code: u32) -> Option<char> {
    Some(match code {
        0x04..=0x1D => (b'a' + (code - 0x04) as u8) as char,
        0x1E..=0x26 => (b'1' + (code - 0x1E) as u8) as char,
        0x27 | 0x62 => '0',
        0x59..=0x61 => (b'1' + (code - 0x59) as u8) as char,
        0x2D | 0x56 => '-',
        0x2E => '=',
        0x2F => '[',
        0x30 => ']',
        0x31 | 0x64 => '\\',
        0x32 => '#',
        0x33 => ';',
        0x34 => '\'',
        0x35 => '`',
        0x36 => ',',
        0x37 | 0x63 => '.',
        0x38 | 0x54 => '/',
        0x55 => '*',
        0x57 => '+',
        _ => return None,
    })
}

/// Where a press goes. `text_view`: the text view is first responder;
/// `composing`: it holds marked text, which owns navigation/typing keys
/// while Ctrl/Cmd chords (other than Ctrl+Space) still route to GPUI.
pub(crate) fn route(code: u32, flags: u32, text_view: bool, composing: bool) -> Route {
    if is_modifier(code) {
        return Route::Modifier;
    }
    // Dedicated Hangul/English (LANG1) and Control-Space switch sources.
    if code == 0x90 || (flags & CONTROL != 0 && code == 0x2C) {
        return Route::Text;
    }
    if !text_view {
        return Route::Key;
    }
    if flags & (CONTROL | COMMAND) != 0 {
        return Route::Key;
    }
    if composing {
        return Route::Text;
    }
    match named(code) {
        Some("enter") if flags & (SHIFT | ALT) != 0 => Route::Key,
        Some("backspace") if flags & ALT != 0 => Route::Key,
        Some("enter" | "backspace" | "space") | None => Route::Text,
        Some(_) => Route::Key,
    }
}

/// The GPUI keystroke for a press: `typed` is UIKey's `characters`, `base`
/// its `charactersIgnoringModifiers` (the layout's key, unshifted). `None`
/// for a modifier or a key GPUI has no name for.
pub(crate) fn keystroke(code: u32, flags: u32, typed: Option<&str>, base: Option<&str>) -> Option<Keystroke> {
    if is_modifier(code) {
        return None;
    }
    let modifiers = modifiers(flags);
    // As on a hardware keyboard elsewhere, Control, Option and Command
    // chords carry no typed text.
    let types = !modifiers.control && !modifiers.alt && !modifiers.platform;
    if let Some(name) = named(code) {
        let key_char = match name {
            "space" => Some(" "),
            "enter" => Some("\n"),
            "tab" => Some("\t"),
            _ => None,
        };
        return Some(Keystroke { modifiers, key: name.into(), key_char: key_char.filter(|_| types).map(str::to_owned) });
    }
    let single = |text: Option<&str>| {
        let mut chars = text?.chars();
        let ch = chars.next().filter(|ch| !ch.is_control())?;
        chars.next().is_none().then_some(ch)
    };
    let key = single(base).or_else(|| printable(code))?.to_lowercase().to_string();
    let key_char = typed.filter(|t| types && !t.is_empty() && !t.chars().any(char::is_control)).map(str::to_owned);
    Some(Keystroke { modifiers, key, key_char })
}

/// A press consumed by the Metal view has no subsequent UIKit insertText.
pub(crate) fn unhandled_text(key: &Keystroke, result: &gpui::DispatchEventResult) -> Option<String> {
    if !result.propagate || result.default_prevented {
        return None;
    }
    key.key_char.clone().filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
}

/// The Cmd chord a UIKit edit action stands for (Cmd+C/X/V/A and the
/// shortcut bar's Paste), so it reaches GPUI's bindings.
pub(crate) fn edit_action_chord(action: &str) -> Option<Keystroke> {
    let key = match action {
        "copy:" => "c",
        "cut:" => "x",
        "paste:" => "v",
        "selectAll:" => "a",
        _ => return None,
    };
    let modifiers = Modifiers { platform: true, ..Modifiers::default() };
    Some(Keystroke { modifiers, key: key.into(), key_char: None })
}

/// Maximum logical height (pt) of the iPad hardware-keyboard shortcut bar
/// (matching `frontends/gpui/src/touch.rs:SHORTCUT_BAR_MAX`). Any keyboard inset
/// taller than this is a full software keyboard.
pub(crate) const SHORTCUT_BAR_MAX: f32 = 120.0;

/// Window during which a full software keyboard notification after
/// hardware-keyboard auto-focus is treated as triggered by that auto-focus
/// rather than an intentional user action.
pub(crate) const HARDWARE_AUTO_FOCUS_GRACE: std::time::Duration =
    std::time::Duration::from_millis(500);

/// Periodic recovery owns the terminal's hidden editor, and a shown form field
/// that lost the keyboard to the Metal view: there every key would arrive raw,
/// so Korean would split into jamo. Leave other native controls and ongoing
/// composition alone even when GPUI still has focus.
pub(crate) fn should_recover_ime(first: bool, form: bool, metal_first: bool, modal: bool) -> bool {
    !first && (!form || metal_first) && !modal
}

/// Whether iOS may auto-focus the hidden `UITextView` (or native form field)
/// for hardware-keyboard IME without an explicit software-keyboard request.
///
/// Requires an active GPUI text input so non-text screens (such as the server
/// list on launch) keep first responder on `GPUIMetalView` and never pop up
/// UIKit's software keyboard.
pub(crate) fn should_auto_focus_text_input(
    text_input_focused: bool,
    has_input_handler: bool,
    hardware_keyboard_connected: bool,
    keyboard_requested: bool,
    suppressed: bool,
) -> bool {
    text_input_focused
        && has_input_handler
        && hardware_keyboard_connected
        && !keyboard_requested
        && !suppressed
}

/// Whether `hide_keyboard()` should keep the text input as first responder for
/// hardware-keyboard IME instead of resigning to `GPUIMetalView`.
///
/// Resigns whenever no text input is focused or a full software keyboard is
/// actually visible (`keyboard_height > SHORTCUT_BAR_MAX`), so explicit hide
/// always dismisses an on-screen keyboard.
pub(crate) fn should_keep_text_input_on_hide(
    text_input_focused: bool,
    has_input_handler: bool,
    hardware_keyboard_connected: bool,
    suppressed: bool,
    keyboard_height: f32,
) -> bool {
    should_auto_focus_text_input(
        text_input_focused,
        has_input_handler,
        hardware_keyboard_connected,
        false,
        suppressed,
    ) && keyboard_height <= SHORTCUT_BAR_MAX
}

/// Whether `hide_keyboard()` should commit the scratch text view's open
/// composition (deferred `unmarkText`) instead of silently resetting it.
/// Keeping the hidden text view focused for terminal/hardware IME with no
/// native form field mounted keeps the same input active, so committing.
pub(crate) fn should_commit_composition_on_hide(keep_text_input: bool, has_form_field: bool) -> bool {
    keep_text_input && !has_form_field
}

/// Whether a keyboard frame notification represents an unexpected full software
/// keyboard raised by hardware-keyboard auto-focus rather than user intent.
pub(crate) fn should_resign_unexpected_soft_keyboard(
    overlap: f32,
    auto_focused_recently: bool,
    keyboard_requested: bool,
) -> bool {
    overlap > SHORTCUT_BAR_MAX && auto_focused_recently && !keyboard_requested
}

/// Which auto-focused responder to resign to `GPUIMetalView` when the last
/// hardware keyboard disconnects while no software keyboard was requested.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DisconnectResign {
    /// Software keyboard was requested, or neither text responder owns focus.
    None,
    /// Resign the hidden scratch `UITextView`.
    TextView,
    /// Resign the mounted native `GPUIFormField`.
    FormField,
}

/// Decides which auto-focused text responder must resign on hardware-keyboard
/// disconnect so unplugging the keyboard does not pop up an unrequested soft
/// keyboard.
pub(crate) fn disconnect_resign_target(
    keyboard_requested: bool,
    form_first_responder: bool,
    text_view_first_responder: bool,
) -> DisconnectResign {
    if keyboard_requested {
        DisconnectResign::None
    } else if form_first_responder {
        DisconnectResign::FormField
    } else if text_view_first_responder {
        DisconnectResign::TextView
    } else {
        DisconnectResign::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_responders_forward_input_source_keys_to_ipados() {
        for text_view in [false, true] {
            for flags in [0, CAPS_LOCK] {
                assert_eq!(route(0x39, flags, text_view, false), Route::Modifier);
                assert!(forward_modifier(0x39, text_view));
                assert_eq!(route(0x90, flags, text_view, false), Route::Text);
                assert_eq!(route(0x2C, flags | CONTROL, text_view, false), Route::Text);
            }
            assert_eq!(forward_modifier(0xE0, text_view), text_view);
        }
    }

    #[test]
    fn the_text_view_keeps_typing_and_hands_gpui_the_rest() {
        // A letter, Space, Enter and Backspace stay with UIKit (and IMEs).
        for code in [0x04, 0x2C, 0x28, 0x2A] {
            assert_eq!(route(code, 0, true, false), Route::Text, "{code:#x}");
        }
        assert_eq!(route(0x04, SHIFT, true, false), Route::Text);
        // Escape, arrows, Tab and function keys reach GPUI.
        for code in [0x29, 0x50, 0x2B, 0x3A, 0x4B] {
            assert_eq!(route(code, 0, true, false), Route::Key, "{code:#x}");
        }
        // Ctrl and Cmd chords too, even on letters and Enter.
        assert_eq!(route(0x06, CONTROL, true, false), Route::Key);
        assert_eq!(route(0x28, COMMAND, true, false), Route::Key);
        assert_eq!(route(0x28, CONTROL, true, false), Route::Key);
        // Modified Enter and Alt+Backspace go to GPUI so modifiers are preserved.
        for code in [0x28, 0x58] {
            for flags in [SHIFT, ALT, CONTROL, SHIFT | ALT, SHIFT | CONTROL] {
                assert_eq!(route(code, flags, true, false), Route::Key, "{code:#x} {flags:#x}");
            }
        }
        assert_eq!(route(0x2A, ALT, true, false), Route::Key);
        // Ctrl+Space stays with UIKit for iPadOS input-source switching.
        assert_eq!(route(0x2C, CONTROL, true, false), Route::Text);
    }

    #[test]
    fn a_composition_keeps_navigation_but_allows_ctrl_and_cmd_chords() {
        // Navigation, Escape, Tab, and typing stay with the input method.
        assert_eq!(route(0x29, 0, true, true), Route::Text);
        assert_eq!(route(0x50, 0, true, true), Route::Text);
        assert_eq!(route(0x2B, 0, true, true), Route::Text);
        assert_eq!(route(0x04, 0, true, true), Route::Text);
        // Ctrl+Space stays with UIKit for iPadOS input-source switching.
        assert_eq!(route(0x2C, CONTROL, true, true), Route::Text);
        // Ctrl/Cmd chords route to GPUI (which commits preedit first).
        assert_eq!(route(0x06, CONTROL, true, true), Route::Key); // Ctrl+C
        assert_eq!(route(0x05, CONTROL, true, true), Route::Key); // Ctrl+B
        assert_eq!(route(0x1A, COMMAND, true, true), Route::Key); // Cmd+W
        assert_eq!(route(0xE1, SHIFT, true, true), Route::Modifier);
    }

    #[test]
    fn metal_view_routes_letters_and_enter_to_gpui() {
        assert_eq!(route(0x04, 0, false, false), Route::Key);
        assert_eq!(route(0x28, 0, false, false), Route::Key);
        assert_eq!(route(0xE0, CONTROL, false, false), Route::Modifier);
    }

    #[test]
    fn chords_name_the_unshifted_key_without_text() {
        let ctrl_c = keystroke(0x06, CONTROL, Some("\u{3}"), Some("c")).unwrap();
        assert_eq!((ctrl_c.key.as_str(), ctrl_c.key_char.as_deref()), ("c", None));
        assert!(ctrl_c.modifiers.control);
        let cmd_shift_t = keystroke(0x17, COMMAND | SHIFT, Some("T"), Some("T")).unwrap();
        assert_eq!(cmd_shift_t.key, "t");
        assert!(cmd_shift_t.modifiers.platform && cmd_shift_t.modifiers.shift);
    }

    #[test]
    fn typed_keys_carry_their_text_from_the_layout() {
        let shifted = keystroke(0x04, SHIFT, Some("A"), Some("a")).unwrap();
        assert_eq!((shifted.key.as_str(), shifted.key_char.as_deref()), ("a", Some("A")));
        // A French layout's A key, at the US Q position.
        let azerty = keystroke(0x14, 0, Some("a"), Some("a")).unwrap();
        assert_eq!(azerty.key, "a");
        // No characters reported: the US layout.
        assert_eq!(keystroke(0x1E, 0, None, None).unwrap().key, "1");
    }

    #[test]
    fn metal_view_forwards_only_unconsumed_printable_hardware_text() {
        let pass = gpui::DispatchEventResult { propagate: true, default_prevented: false };
        for (code, flags, text) in [
            (0x04, 0, "a"), (0x05, SHIFT, "B"), (0x1E, 0, "1"), (0x38, SHIFT, "?"),
            (0x2C, 0, " "), (0x14, 0, "a"), (0x04, 0, "한"),
        ] {
            assert_eq!(route(code, flags, false, false), Route::Key);
            assert_eq!(route(code, flags, true, false), Route::Text);
            let key = keystroke(code, flags, Some(text), Some(text)).unwrap();
            assert_eq!(unhandled_text(&key, &pass).as_deref(), Some(text));
            for (propagate, default_prevented) in [(false, false), (true, true)] {
                let handled = gpui::DispatchEventResult { propagate, default_prevented };
                assert_eq!(unhandled_text(&key, &handled), None);
            }
        }
        for (code, flags) in [(0x06, CONTROL), (0x06, COMMAND), (0x28, 0), (0x2B, 0), (0x50, 0)] {
            let key = keystroke(code, flags, Some("c"), None).unwrap();
            assert_eq!(unhandled_text(&key, &pass), None);
        }
    }

    #[test]
    fn named_keys_and_modifiers() {
        let escape = keystroke(0x29, 0, Some("\u{1b}"), Some("\u{1b}")).unwrap();
        assert_eq!((escape.key.as_str(), escape.key_char), ("escape", None));
        assert_eq!(keystroke(0x2B, 0, None, None).unwrap().key_char.as_deref(), Some("\t"));
        assert_eq!(keystroke(0x2C, 0, Some(" "), Some(" ")).unwrap().key, "space");
        assert_eq!(keystroke(0x52, ALT, None, None).unwrap().key, "up");
        assert_eq!(keystroke(0x58, 0, None, None).unwrap().key, "enter");
        assert!(keystroke(0xE3, COMMAND, None, None).is_none());
    }

    #[test]
    fn edit_actions_become_cmd_chords() {
        let paste = edit_action_chord("paste:").unwrap();
        assert_eq!(paste.key, "v");
        assert!(paste.modifiers.platform);
        assert!(edit_action_chord("delete:").is_none());
    }

    #[test]
    fn lost_ime_recovers_without_stealing_native_input() {
        assert!(should_recover_ime(false, false, false, false));
        assert!(!should_recover_ime(true, false, false, false));
        assert!(!should_recover_ime(false, true, false, false));
        assert!(should_recover_ime(false, true, true, false));
        assert!(!should_recover_ime(false, true, true, true));
        assert!(!should_recover_ime(false, false, true, true));
    }

    #[test]
    fn hardware_keyboard_never_auto_focuses_without_text_input() {
        // Server list on launch: hardware keyboard reported (e.g. iOS Simulator
        // or iPad Magic Keyboard), but no GPUI text input is focused.
        assert!(!should_auto_focus_text_input(false, false, true, false, false));
        assert!(!should_auto_focus_text_input(true, false, true, false, false));
        assert!(!should_auto_focus_text_input(false, true, true, false, false));
        // Focused terminal/field with hardware keyboard connected allows IME auto-focus.
        assert!(should_auto_focus_text_input(true, true, true, false, false));
        // No hardware keyboard, explicit request active, or suppressed: do not auto-focus.
        assert!(!should_auto_focus_text_input(true, true, false, false, false));
        assert!(!should_auto_focus_text_input(true, true, true, true, false));
        assert!(!should_auto_focus_text_input(true, true, true, false, true));
    }

    #[test]
    fn hide_keyboard_resigns_when_unfocused_or_full_soft_keyboard_visible() {
        // iPad with hardware keyboard and only shortcut bar (or 0 height): keep IME responder.
        assert!(should_keep_text_input_on_hide(true, true, true, false, 0.0));
        assert!(should_keep_text_input_on_hide(true, true, true, false, SHORTCUT_BAR_MAX));
        // Full software keyboard visible (simulator or Show On-Screen Keyboard): must resign.
        assert!(!should_keep_text_input_on_hide(true, true, true, false, 336.0));
        // Non-text screen (e.g. returned to server list) or no hardware keyboard: must resign.
        assert!(!should_keep_text_input_on_hide(false, false, true, false, 0.0));
        assert!(!should_keep_text_input_on_hide(true, true, false, false, 0.0));
        assert!(!should_keep_text_input_on_hide(true, true, true, true, 0.0));
    }

    #[test]
    fn unexpected_soft_keyboard_resigns_only_for_unrequested_auto_focus() {
        // Unrequested full soft keyboard right after hardware auto-focus: resign.
        assert!(should_resign_unexpected_soft_keyboard(336.0, true, false));
        // iPad shortcut bar alone is expected and allowed.
        assert!(!should_resign_unexpected_soft_keyboard(55.0, true, false));
        assert!(!should_resign_unexpected_soft_keyboard(SHORTCUT_BAR_MAX, true, false));
        // Intentional soft keyboard request or direct tap (not auto-focused): keep.
        assert!(!should_resign_unexpected_soft_keyboard(336.0, true, true));
        assert!(!should_resign_unexpected_soft_keyboard(336.0, false, false));
    }

    #[test]
    fn unfocused_metal_view_forwards_bubbled_modifier_releases_without_duplicate_notify() {
        // GPUITextInputView handled Ctrl/Shift release first (already removed from held)
        // and bubbled it to the unfocused Metal view: must forward to UIKit without re-notifying.
        for code in [0xE0, 0xE1, 0xE2, 0xE3, 0x39] {
            assert_eq!(ended_modifier_action(code, false, false, false), (false, true), "{code:#x}");
        }
        // Modifier held on Metal view before focus moved to a form field: clear GPUI state and forward.
        assert_eq!(ended_modifier_action(0xE0, false, false, true), (true, true));
        // Focused Metal view keeps existing modifier routing (only Caps Lock forwards).
        assert_eq!(ended_modifier_action(0xE0, false, true, true), (true, false));
        assert_eq!(ended_modifier_action(0x39, false, true, false), (true, true));
        // Text view always notifies and forwards its modifier releases.
        assert_eq!(ended_modifier_action(0xE0, true, true, true), (true, true));
    }

    #[test]
    fn hide_keyboard_commits_scratch_composition_only_when_keeping_terminal_ime() {
        assert!(should_commit_composition_on_hide(true, false));
        assert!(!should_commit_composition_on_hide(true, true));
        assert!(!should_commit_composition_on_hide(false, false));
        assert!(!should_commit_composition_on_hide(false, true));
    }

    #[test]
    fn hardware_keyboard_disconnect_resigns_auto_focused_form_or_text_view() {
        // Explicit soft-keyboard request keeps whichever responder owns it.
        assert_eq!(disconnect_resign_target(true, true, false), DisconnectResign::None);
        assert_eq!(disconnect_resign_target(true, false, true), DisconnectResign::None);
        // Unrequested auto-focus on either a native form field or scratch text view must resign.
        assert_eq!(disconnect_resign_target(false, true, false), DisconnectResign::FormField);
        assert_eq!(disconnect_resign_target(false, false, true), DisconnectResign::TextView);
        assert_eq!(disconnect_resign_target(false, false, false), DisconnectResign::None);
    }

    #[test]
    fn delete_backward_emits_paired_key_down_and_key_up() {
        let [down, up] = delete_backward_events();
        match down {
            gpui::PlatformInput::KeyDown(ev) => {
                assert_eq!(ev.keystroke.key, "backspace");
                assert_eq!(ev.keystroke.key_char, None);
                assert_eq!(ev.keystroke.modifiers, Modifiers::default());
                assert!(!ev.is_held);
                assert!(!ev.prefer_character_input);
            }
            other => panic!("expected KeyDown, got {other:?}"),
        }
        match up {
            gpui::PlatformInput::KeyUp(ev) => {
                assert_eq!(ev.keystroke.key, "backspace");
                assert_eq!(ev.keystroke.key_char, None);
                assert_eq!(ev.keystroke.modifiers, Modifiers::default());
            }
            other => panic!("expected KeyUp, got {other:?}"),
        }
    }
}
