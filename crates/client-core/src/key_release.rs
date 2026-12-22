//! Keeps terminal key presses and releases paired when an input method owns some keys.
//!
//! A press can go to the input method instead of the terminal:
//! - **After the app sees it** (macOS, or an active IME): the frontend defers
//!   the press and records the key in its IME set. That key's repeats and
//!   release then stay with the IME ([`ime_owns_key`]).
//! - **Before the app sees it** (Linux XIM or Wayland text input, Android
//!   `InputConnection`): only the release arrives. [`TerminalPresses`] lets a
//!   release through only after its press reached the same pane, so the
//!   terminal never gets an orphan Kitty release.
use std::collections::{HashMap, HashSet};

use crate::input::KeyAction;

/// Keys that edit or navigate an IME preedit, even without a character.
/// Android reports Space as `" "`.
pub fn is_preedit_editing_key(key: &str) -> bool {
    matches!(
        key,
        "enter" | "escape" | "backspace" | "delete" | "tab" | "space" | " "
            | "left" | "right" | "up" | "down" | "home" | "end" | "pageup" | "pagedown"
    )
}

/// One terminal key press or repeat, as the frontend sees it.
#[derive(Clone, Copy, Debug, Default)]
pub struct TerminalKey<'a> {
    pub key: &'a str,
    pub key_char: Option<&'a str>,
    pub control: bool,
    pub platform: bool,
    /// Option sends terminal Alt (no composition is active).
    pub option_as_alt: bool,
    /// The input method has marked text.
    pub composing: bool,
    /// The terminal requested Kitty key reports.
    pub kitty: bool,
    pub ime_active: bool,
}

impl TerminalKey<'_> {
    /// Whether the input method takes this press or repeat instead of the terminal.
    ///
    /// Chords always reach the terminal. Printable text and preedit editing keys
    /// go to the input method while it composes, for non-ASCII text, without
    /// Kitty key reports, or while an input method is active.
    pub fn defers_to_ime(&self) -> bool {
        if self.control || self.platform || self.option_as_alt {
            return false;
        }
        let printable = self
            .key_char
            .is_some_and(|text| !text.is_empty() && !text.chars().any(char::is_control));
        if !(printable || (self.composing && is_preedit_editing_key(self.key))) {
            return false;
        }
        self.composing
            || !self.key.is_ascii()
            || self.key_char.is_some_and(|text| !text.is_ascii())
            || !self.kitty
            || self.ime_active
    }
}

/// Whether this repeat or release belongs to a key whose press went to the
/// input method. A release ends that ownership. A new press starts over.
pub fn ime_owns_key(ime_held: &mut HashSet<String>, key: &str, action: KeyAction) -> bool {
    if action == KeyAction::Press {
        ime_held.remove(key);
        false
    } else if action == KeyAction::Release {
        ime_held.remove(key)
    } else {
        ime_held.contains(key)
    }
}

/// Where a terminal key event goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// Encode it for the focused pane now.
    Send,
    /// Queue it behind the pending navigation reply, which decides its pane.
    Queue,
    /// Drop it: a release whose press this pane never accepted.
    Drop,
}

/// Keys whose press a terminal accepted, and the pane that accepted it.
#[derive(Debug, Default)]
pub struct TerminalPresses {
    /// `None`: the press waits behind a navigation reply, so its pane is
    /// not known yet.
    held: HashMap<String, Option<u64>>,
}

impl TerminalPresses {
    /// Routes a key event for `pane`. `queued`: input for this pane waits
    /// behind a navigation reply.
    ///
    /// Presses and repeats follow the queue. A release goes straight to the
    /// pane that accepted its press, follows a queued press, or is dropped.
    /// Call [`Self::press`] once a sent press is accepted.
    pub fn route(&mut self, key: &str, action: KeyAction, pane: u64, queued: bool) -> Route {
        if action != KeyAction::Release {
            if action == KeyAction::Press {
                self.held.remove(key);
                if queued {
                    self.held.insert(key.to_owned(), None);
                }
            }
            return if queued { Route::Queue } else { Route::Send };
        }
        match self.held.remove(key) {
            Some(Some(owner)) if owner == pane => Route::Send,
            Some(None) if queued => Route::Queue,
            _ => Route::Drop,
        }
    }

    /// `pane` accepted this press, sent directly or replayed after navigation.
    pub fn press(&mut self, key: &str, pane: u64) {
        self.held.insert(key.to_owned(), Some(pane));
    }

    /// Whether a replayed release may reach `pane`: its press was accepted
    /// there. Consumes the press either way.
    pub fn release(&mut self, key: &str, pane: u64) -> bool {
        self.held.remove(key) == Some(Some(pane))
    }

    /// Focus moved to another pane: releases for accepted presses are dropped.
    /// Presses still queued keep their place; the queue decides their pane.
    pub fn switch_pane(&mut self) {
        self.held.retain(|_, pane| pane.is_none());
    }

    /// Blur or disconnect, which also abandon queued input.
    pub fn clear(&mut self) {
        self.held.clear();
    }

    pub fn is_empty(&self) -> bool {
        self.held.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press<'a>(key: &'a str, key_char: Option<&'a str>) -> TerminalKey<'a> {
        TerminalKey { key, key_char, kitty: true, ..Default::default() }
    }

    #[test]
    fn a_release_whose_press_the_platform_ime_took_never_reaches_the_terminal() {
        // Linux, Wayland or Android: the IME consumed `g`, then Enter committed
        // the text and cleared the composition. Only the releases arrive.
        let mut ime = HashSet::new();
        let mut terminal = TerminalPresses::default();
        for key in ["g", "enter"] {
            assert!(!ime_owns_key(&mut ime, key, KeyAction::Release));
            assert_eq!(terminal.route(key, KeyAction::Release, 1, false), Route::Drop);
            assert_eq!(terminal.route(key, KeyAction::Release, 1, true), Route::Drop, "{key}, queued");
        }
    }

    #[test]
    fn kitty_press_repeat_release_stay_paired_and_a_duplicate_release_is_dropped() {
        let mut ime = HashSet::new();
        let mut terminal = TerminalPresses::default();
        assert!(!ime_owns_key(&mut ime, "a", KeyAction::Press));
        assert!(!press("a", Some("a")).defers_to_ime());
        assert_eq!(terminal.route("a", KeyAction::Press, 1, false), Route::Send);
        terminal.press("a", 1);
        // Repeats pass and keep the press.
        for _ in 0..3 {
            assert!(!ime_owns_key(&mut ime, "a", KeyAction::Repeat));
            assert_eq!(terminal.route("a", KeyAction::Repeat, 1, false), Route::Send);
        }
        assert!(!ime_owns_key(&mut ime, "a", KeyAction::Release));
        assert_eq!(terminal.route("a", KeyAction::Release, 1, false), Route::Send);
        assert_eq!(terminal.route("a", KeyAction::Release, 1, false), Route::Drop);
        assert!(terminal.is_empty());
    }

    #[test]
    fn a_press_the_pane_did_not_accept_gets_no_release() {
        // The press was routed but its send failed or the pane could not take
        // input, so the frontend never called `press`.
        let mut terminal = TerminalPresses::default();
        assert_eq!(terminal.route("a", KeyAction::Press, 1, false), Route::Send);
        assert_eq!(terminal.route("a", KeyAction::Release, 1, false), Route::Drop);
        // A new press replaces an earlier accepted one, even if it then fails.
        terminal.press("b", 1);
        assert_eq!(terminal.route("b", KeyAction::Press, 1, false), Route::Send);
        assert_eq!(terminal.route("b", KeyAction::Release, 1, false), Route::Drop);
    }

    #[test]
    fn a_press_deferred_to_the_ime_keeps_its_repeats_and_release() {
        let mut ime = HashSet::new();
        assert!(!ime_owns_key(&mut ime, "g", KeyAction::Press));
        assert!(TerminalKey { ime_active: true, ..press("g", Some("g")) }.defers_to_ime());
        ime.insert("g".to_owned());
        assert!(ime_owns_key(&mut ime, "g", KeyAction::Repeat));
        assert!(ime_owns_key(&mut ime, "g", KeyAction::Repeat));
        assert!(ime_owns_key(&mut ime, "g", KeyAction::Release));
        // The release ended ownership: a later release is not the IME's.
        assert!(!ime_owns_key(&mut ime, "g", KeyAction::Release));
        // A new press starts over even if a release was lost.
        ime.insert("h".to_owned());
        assert!(!ime_owns_key(&mut ime, "h", KeyAction::Press));
        assert!(ime.is_empty());
    }

    #[test]
    fn chords_reach_the_terminal_even_while_composing() {
        let composing = TerminalKey { composing: true, ime_active: true, ..press("c", Some("c")) };
        assert!(!TerminalKey { control: true, ..composing }.defers_to_ime());
        assert!(!TerminalKey { platform: true, ..composing }.defers_to_ime());
        assert!(!TerminalKey { option_as_alt: true, ..press("c", Some("c")) }.defers_to_ime());
    }

    #[test]
    fn composition_text_and_kitty_mode_decide_who_takes_a_key() {
        // Preedit editing keys without a character, including Android's " ".
        for key in ["enter", "backspace", "left", " ", "space"] {
            assert!(TerminalKey { composing: true, ..press(key, None) }.defers_to_ime(), "{key}");
            assert!(!press(key, None).defers_to_ime(), "{key}");
        }
        // Non-ASCII text defers in Kitty mode with no IME active.
        assert!(press("a", Some("한")).defers_to_ime());
        assert!(!press("ㅎ", None).defers_to_ime(), "no character, not composing");
        // Without Kitty reports, printable text always goes through the IME path.
        assert!(TerminalKey { kitty: false, ..press("a", Some("a")) }.defers_to_ime());
        // Alt+a with no character while composing is not printable text.
        assert!(!TerminalKey { composing: true, ..press("a", None) }.defers_to_ime());
        // Control characters are not printable.
        assert!(!press("tab", Some("\t")).defers_to_ime());
    }

    #[test]
    fn a_release_after_a_pane_switch_blur_or_disconnect_is_dropped() {
        let mut terminal = TerminalPresses::default();
        // Focus moved without a reset: the new pane gets no orphan release.
        terminal.press("a", 1);
        assert_eq!(terminal.route("a", KeyAction::Release, 2, false), Route::Drop);
        assert_eq!(terminal.route("a", KeyAction::Release, 1, false), Route::Drop, "consumed");
        // A pane switch drops accepted presses; blur or disconnect drops all.
        terminal.press("b", 1);
        terminal.switch_pane();
        assert_eq!(terminal.route("b", KeyAction::Release, 1, false), Route::Drop);
        terminal.press("c", 2);
        terminal.clear();
        assert_eq!(terminal.route("c", KeyAction::Release, 2, false), Route::Drop);
        // A fresh press after the reset pairs again.
        terminal.press("b", 1);
        assert_eq!(terminal.route("b", KeyAction::Release, 1, false), Route::Send);
        // The IME set survives a pane switch until its release or blur.
        let mut ime = HashSet::from(["g".to_owned()]);
        terminal.switch_pane();
        assert!(ime_owns_key(&mut ime, "g", KeyAction::Release));
    }

    #[test]
    fn a_queued_press_and_release_follow_the_navigation_to_one_pane() {
        let mut terminal = TerminalPresses::default();
        // Both wait behind the reply for pane 1.
        assert_eq!(terminal.route("x", KeyAction::Press, 1, true), Route::Queue);
        assert_eq!(terminal.route("x", KeyAction::Repeat, 1, true), Route::Queue);
        assert_eq!(terminal.route("x", KeyAction::Release, 1, true), Route::Queue);
        // The reply moved focus to pane 5 (a pane switch) before the replay.
        terminal.switch_pane();
        // The replayed press reached pane 5, so its replayed release does too.
        terminal.press("x", 5);
        assert!(terminal.release("x", 5));
        assert!(!terminal.release("x", 5));
        assert!(terminal.is_empty());
    }

    #[test]
    fn a_queued_press_still_held_pairs_with_its_pane_after_the_replay() {
        let mut terminal = TerminalPresses::default();
        assert_eq!(terminal.route("x", KeyAction::Press, 1, true), Route::Queue);
        // A pane switch while queued keeps the press in the queue.
        terminal.switch_pane();
        // Replayed at pane 5; the key lifts after the queue drained.
        terminal.press("x", 5);
        assert_eq!(terminal.route("x", KeyAction::Release, 5, false), Route::Send);
        // Lifting on another pane instead sends nothing anywhere.
        terminal.press("y", 5);
        assert_eq!(terminal.route("y", KeyAction::Release, 1, false), Route::Drop);
    }

    #[test]
    fn a_queued_press_that_never_replayed_gets_no_release() {
        let mut terminal = TerminalPresses::default();
        // The queue was abandoned (focus left its tab) or the replay failed.
        assert_eq!(terminal.route("x", KeyAction::Press, 1, true), Route::Queue);
        assert_eq!(terminal.route("x", KeyAction::Release, 1, false), Route::Drop);
        assert_eq!(terminal.route("z", KeyAction::Press, 1, true), Route::Queue);
        assert!(!terminal.release("z", 5), "a replayed release whose press did not replay");
        // A press accepted directly before the navigation began releases on its pane.
        terminal.press("w", 1);
        assert_eq!(terminal.route("w", KeyAction::Release, 1, true), Route::Send);
        terminal.press("v", 1);
        assert_eq!(terminal.route("v", KeyAction::Release, 2, true), Route::Drop);
    }
}
