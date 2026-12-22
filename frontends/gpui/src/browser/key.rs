/// CDP key text and Windows virtual-key code. Windows defines function-key codes through F24.
pub(super) fn cdp_key<'a>(name: &'a str, text: Option<&'a str>) -> (&'a str, u32) {
    const FUNCTION_KEYS: [&str; 35] = [
        "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12", "F13", "F14",
        "F15", "F16", "F17", "F18", "F19", "F20", "F21", "F22", "F23", "F24", "F25", "F26", "F27",
        "F28", "F29", "F30", "F31", "F32", "F33", "F34", "F35",
    ];
    if let Some(n) = name.strip_prefix('f').and_then(|s| s.parse::<usize>().ok()) {
        if let Some(&key) = n.checked_sub(1).and_then(|i| FUNCTION_KEYS.get(i)) {
            return (key, if n <= 24 { 111 + n as u32 } else { 0 });
        }
    }
    match name {
        "enter" => ("Enter", 13),
        "backspace" => ("Backspace", 8),
        "insert" => ("Insert", 45),
        "delete" => ("Delete", 46),
        "tab" => ("Tab", 9),
        "escape" => ("Escape", 27),
        "left" => ("ArrowLeft", 37),
        "up" => ("ArrowUp", 38),
        "right" => ("ArrowRight", 39),
        "down" => ("ArrowDown", 40),
        "space" => (" ", 32),
        "shift" => ("Shift", 16),
        "control" => ("Control", 17),
        "alt" => ("Alt", 18),
        "meta" => ("Meta", 91),
        "home" => ("Home", 36),
        "end" => ("End", 35),
        "pageup" => ("PageUp", 33),
        "pagedown" => ("PageDown", 34),
        name => (
            text.unwrap_or(name),
            match name {
                ";" | ":" => 186,
                "=" | "+" => 187,
                "," | "<" => 188,
                "-" | "_" => 189,
                "." | ">" => 190,
                "/" | "?" => 191,
                "`" | "~" => 192,
                "[" | "{" => 219,
                "\\" | "|" => 220,
                "]" | "}" => 221,
                "'" | "\"" => 222,
                "!" => 49,
                "@" => 50,
                "#" => 51,
                "$" => 52,
                "%" => 53,
                "^" => 54,
                "&" => 55,
                "*" => 56,
                "(" => 57,
                ")" => 48,
                _ if name.len() != 1 => 0,
                _ => name
                    .chars()
                    .next()
                    .filter(char::is_ascii_alphanumeric)
                    .map_or(0, |c| c.to_ascii_uppercase() as u32),
            },
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_and_shifted_keys_keep_their_identity() {
        assert_eq!(cdp_key("insert", None), ("Insert", 45));
        assert_eq!(cdp_key("f12", None), ("F12", 123));
        assert_eq!(cdp_key("f35", None), ("F35", 0));
        assert_eq!(cdp_key("?", Some("?")).1, cdp_key("/", None).1);
        assert_eq!(cdp_key("!", Some("!")).1, cdp_key("1", None).1);
        assert_eq!(cdp_key("unknown", None).1, 0);
    }

    /// 6.16: every function key keeps its name (Windows codes stop at F24),
    /// Tab stays a named key, and a shifted symbol shares its unshifted key's
    /// code, so a release sent after Shift lifts matches the press.
    #[test]
    fn function_keys_tab_and_shifted_symbols_keep_their_codes() {
        for n in 1..=35u32 {
            let (name, want) = (format!("f{n}"), format!("F{n}"));
            assert_eq!(cdp_key(&name, None), (want.as_str(), if n <= 24 { 111 + n } else { 0 }));
        }
        assert_eq!(cdp_key("tab", Some("\t")), ("Tab", 9));
        for (shifted, plain) in [(":", ";"), ("+", "="), ("?", "/"), ("{", "["), ("|", "\\")] {
            let (key, code) = cdp_key(shifted, Some(shifted));
            assert_eq!(key, shifted);
            assert!(code > 0, "{shifted}");
            assert_eq!(code, cdp_key(plain, None).1, "{shifted} and {plain}");
        }
    }

    #[test]
    fn navigation_editing_and_unicode_keys_preserve_cdp_identity() {
        for (name, expected_key, expected_vk) in [
            ("right", "ArrowRight", 39),
            ("left", "ArrowLeft", 37),
            ("up", "ArrowUp", 38),
            ("down", "ArrowDown", 40),
            ("backspace", "Backspace", 8),
            ("delete", "Delete", 46),
            ("enter", "Enter", 13),
            ("space", " ", 32),
            ("escape", "Escape", 27),
        ] {
            assert_eq!(cdp_key(name, None), (expected_key, expected_vk), "{name}");
        }
        // Unicode characters from "Unicode café 한글" keep their text intact.
        assert_eq!(cdp_key("é", Some("é")), ("é", 0));
        assert_eq!(cdp_key("한", Some("한")), ("한", 0));
        assert_eq!(cdp_key("글", Some("글")), ("글", 0));
        assert_eq!(cdp_key("g", Some("한")), ("한", 71));
    }
}
