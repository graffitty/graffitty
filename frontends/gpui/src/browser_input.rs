//! Buttons and keys held down on a Chromium page are released when the page
//! loses focus or the app deactivates: nothing stays stuck down in the
//! page.
use super::*;

/// Stable key identity across modifier state transitions: releasing Shift
/// before a letter or OEM key still releases the entry inserted while Shift
/// was held.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum HeldKey {
    Code(u64),
    Name(String),
}

fn held_key(args: &Value) -> HeldKey {
    if let Some(vk) = args["windowsVirtualKeyCode"].as_u64().filter(|&vk| vk > 0) {
        return HeldKey::Code(vk);
    }
    if let Some(code) = args["code"].as_str().filter(|s| !s.is_empty()) {
        return HeldKey::Name(code.to_owned());
    }
    HeldKey::Name(args["key"].as_str().unwrap_or_default().to_lowercase())
}

/// One page's held input: CDP button bits (left 1, right 2, middle 4), the
/// pointer's last page position, and each pressed key's keyDown.
#[derive(Default, Debug)]
struct Held {
    buttons: u8,
    pointer: (f32, f32),
    keys: BTreeMap<HeldKey, Value>,
}

#[derive(Default)]
pub struct Input {
    held: BTreeMap<u64, Held>,
}

impl Input {
    pub fn pointer(&mut self, id: u64, at: (f32, f32)) {
        if let Some(held) = self.held.get_mut(&id) {
            held.pointer = at;
        }
    }

    pub fn button(&mut self, id: u64, bit: u8, pressed: bool, at: (f32, f32)) {
        let held = self.held.entry(id).or_default();
        held.pointer = at;
        if pressed {
            held.buttons |= bit;
        } else {
            held.buttons &= !bit;
        }
        self.prune(id);
    }

    pub fn holds(&self, id: u64, bit: u8) -> bool {
        self.held.get(&id).is_some_and(|held| held.buttons & bit != 0)
    }

    pub fn clear(&mut self) {
        self.held.clear();
    }

    pub fn drop_pane(&mut self, id: u64) {
        self.held.remove(&id);
    }

    /// Records a key event sent to the page.
    pub fn key(&mut self, id: u64, args: &Value) {
        let key = held_key(args);
        if args["type"] == "keyUp" {
            if let Some(held) = self.held.get_mut(&id) {
                held.keys.remove(&key);
            }
            self.prune(id);
        } else {
            self.held.entry(id).or_default().keys.insert(key, args.clone());
        }
    }

    fn prune(&mut self, id: u64) {
        if self.held.get(&id).is_some_and(|held| held.buttons == 0 && held.keys.is_empty()) {
            self.held.remove(&id);
        }
    }

    /// ChromiumSession.release_input: a release for each held button at the
    /// last pointer, then a keyUp without text, commands or modifiers for
    /// each held key.
    fn release(&mut self, id: u64) -> Vec<(&'static str, Value)> {
        let Some(mut held) = self.held.remove(&id) else { return Vec::new() };
        let (x, y) = held.pointer;
        let mut events = Vec::new();
        for (bit, button) in [(1, "left"), (2, "right"), (4, "middle")] {
            if held.buttons & bit != 0 {
                held.buttons &= !bit;
                events.push(("Input.dispatchMouseEvent", json!({"type":"mouseReleased","x":x,"y":y,
                    "button":button,"buttons":held.buttons,"clickCount":1})));
            }
        }
        for mut args in held.keys.into_values() {
            args["type"] = json!("keyUp");
            args["modifiers"] = json!(0);
            if let Some(args) = args.as_object_mut() {
                args.remove("text");
                args.remove("commands");
            }
            events.push(("Input.dispatchKeyEvent", args));
        }
        events
    }
}

impl Desktop {
    /// Releases any held mouse buttons and keys on a single Chromium page.
    pub(super) fn release_browser_pane_input(&mut self, id: u64) {
        let chord = self.touch.cancel_content(id);
        if !self.can_target_pane(id) {
            self.browser_motion.remove(&id);
            self.browser_input.drop_pane(id);
            return;
        }
        let flushed = self.flush_browser_motion(id);
        let mut result = flushed.map(|_| ());
        for (method, mut params) in self.browser_input.release(id) {
            if method == "Input.dispatchMouseEvent" {
                params["modifiers"] = json!(crate::browser::modifiers(chord));
            }
            if self.can_target_pane(id) {
                result = result.and_then(|_| self.browser_event(id, method, params));
            }
        }
        if let Err(e) = result {
            eprintln!("Chromium input release failed: {e:#}");
        }
    }

    /// WorkspacePane._release_chromium_input and ChromiumSession's
    /// APPLICATION_FOCUS_OUT: a page that is not the focused pane's, has
    /// given the keys to its address or find field, or sits in an inactive
    /// window gets its held input released.
    pub(super) fn sync_browser_input(&mut self, window: &Window, _: &App) {
        crate::browser_tabs::retain(self.strip_owner, |pane| self.metadata.contains_key(&pane));
        let active = window.is_window_active();
        let focused = self.pane.filter(|_| active && !self.text_field_focused());
        let presentation_focused = focused.filter(|_| {
            !self.graph.open
                && !self.palette.open
                && !self.tab_menu.open
                && self.pending_close.is_none()
                && self.editor.is_none()
                && !self.dictation.owns_keyboard()
        });
        self.sync_browser_presentation_focus(presentation_focused);
        let idle: Vec<u64> = self.browser_input.held.keys().copied().filter(|id| Some(*id) != focused).collect();
        for id in idle {
            self.release_browser_pane_input(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Input;
    use serde_json::json;

    #[test]
    fn held_buttons_and_keys_are_released_like_reference() {
        let mut input = Input::default();
        input.button(7, 1, true, (10., 20.));
        input.button(7, 2, true, (10., 20.));
        input.pointer(7, (30., 40.));
        input.key(7, &json!({"type":"keyDown","key":"Shift","modifiers":8,"text":"x","commands":["copy"]}));
        input.key(7, &json!({"type":"keyDown","key":"a","modifiers":8}));
        input.key(7, &json!({"type":"keyUp","key":"a","modifiers":8}));
        let events = input.release(7);
        let left = json!({"type":"mouseReleased","x":30.,"y":40.,"button":"left","buttons":2,"clickCount":1});
        let right = json!({"type":"mouseReleased","x":30.,"y":40.,"button":"right","buttons":0,"clickCount":1});
        let shift = json!({"type":"keyUp","key":"Shift","modifiers":0});
        assert_eq!(events.len(), 3);
        assert_eq!(events[0], ("Input.dispatchMouseEvent", left));
        assert_eq!(events[1], ("Input.dispatchMouseEvent", right));
        assert_eq!(events[2], ("Input.dispatchKeyEvent", shift));
        assert!(input.release(7).is_empty(), "released once");
    }

    #[test]
    fn a_released_page_holds_nothing() {
        let mut input = Input::default();
        input.button(3, 4, true, (0., 0.));
        assert!(input.holds(3, 4));
        input.button(3, 4, false, (0., 0.));
        assert!(!input.holds(3, 4));
        assert!(input.held.is_empty());
    }

    #[test]
    fn releasing_shift_before_letter_does_not_leak_uppercase_key() {
        let mut input = Input::default();
        // With windowsVirtualKeyCode (normal browser_key path)
        input.key(1, &json!({"type":"keyDown","key":"Shift","windowsVirtualKeyCode":16,"modifiers":8}));
        input.key(1, &json!({"type":"keyDown","key":"A","windowsVirtualKeyCode":65,"modifiers":8,"text":"A"}));
        input.key(1, &json!({"type":"keyUp","key":"Shift","windowsVirtualKeyCode":16,"modifiers":0}));
        input.key(1, &json!({"type":"keyUp","key":"a","windowsVirtualKeyCode":65,"modifiers":0}));
        assert!(input.release(1).is_empty(), "Shift+A then Shift up then a up must leave no held keys");

        // OEM punctuation with Shift (: -> ;)
        input.key(2, &json!({"type":"keyDown","key":":","windowsVirtualKeyCode":186,"modifiers":8,"text":":"}));
        input.key(2, &json!({"type":"keyUp","key":";","windowsVirtualKeyCode":186,"modifiers":0}));
        assert!(input.release(2).is_empty(), "OEM key must match by windowsVirtualKeyCode");

        // Fallback without windowsVirtualKeyCode (case-folded key)
        input.key(3, &json!({"type":"keyDown","key":"A","modifiers":8}));
        input.key(3, &json!({"type":"keyUp","key":"a","modifiers":0}));
        assert!(input.release(3).is_empty(), "Fallback key tracking must fold case");
    }

    /// 6.16: shifted symbols pressed with Shift and released after it (the
    /// keyUp names the unshifted key, same code) leave nothing stuck down.
    #[test]
    fn shifted_symbols_release_after_shift() {
        let mut input = Input::default();
        for (shifted, plain, code) in [(":", ";", 186), ("+", "=", 187), ("?", "/", 191), ("{", "[", 219), ("|", "\\", 220)] {
            input.key(1, &json!({"type":"keyDown","key":shifted,"windowsVirtualKeyCode":code,"modifiers":8,"text":shifted,"autoRepeat":false}));
            input.key(1, &json!({"type":"keyUp","key":plain,"windowsVirtualKeyCode":code,"modifiers":0,"autoRepeat":false}));
            assert!(input.release(1).is_empty(), "stuck {shifted} key");
        }
    }
}
