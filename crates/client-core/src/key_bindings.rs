//! Framework-independent terminal key sequences, leader key, transient key
//! tables, and per-mode modal key bindings.
//!
//! Frontends supply canonical chords (key name + modifier booleans) and
//! dispatch returned terminal actions or attach returned `modal_action` strings
//! to `tools::Controller::key` JSON events.
use std::collections::{BTreeMap, HashSet};
use std::time::{Duration, Instant};

const MAX_TABLE_STACK: usize = 16;
const DEFAULT_TIMEOUT: Duration = Duration::from_millis(1000);

/// Canonical chord independent of any UI framework's keycode representation.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct KeyChord {
    pub key: String,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub meta: bool,
}

impl KeyChord {
    pub fn new(
        key: impl Into<String>,
        ctrl: bool,
        alt: bool,
        shift: bool,
        meta: bool,
    ) -> Self {
        Self {
            key: key.into(),
            ctrl,
            alt,
            shift,
            meta,
        }
    }
}

/// One element of a multi-key sequence: either the configured leader or a chord.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SequenceKey {
    Leader,
    Chord(KeyChord),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeySequenceBinding {
    pub keys: Vec<SequenceKey>,
    pub action: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyTableSpec {
    pub bindings: Vec<KeySequenceBinding>,
    pub one_shot: bool,
    pub timeout: Duration,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    Pass,
    Consume,
    Action(String),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct ModalTable {
    bindings: BTreeMap<KeyChord, String>,
    defaults: BTreeMap<KeyChord, String>,
    configured: bool,
}

/// Terminal key sequence / leader / transient key table state plus resolved
/// modal key tables (`search`, `copy_mode`, `quick_select`).
#[derive(Clone, Debug)]
pub struct KeyBindings {
    sequences: Vec<KeySequenceBinding>,
    tables: BTreeMap<String, KeyTableSpec>,
    leader: Option<KeyChord>,
    timeout: Duration,
    stack: Vec<(String, Instant)>,
    pending: Vec<SequenceKey>,
    deadline: Option<Instant>,
    held: HashSet<String>,
    pane: Option<u64>,
    modal: BTreeMap<String, ModalTable>,
}

impl Default for KeyBindings {
    fn default() -> Self {
        Self::new()
    }
}

impl KeyBindings {
    pub fn new() -> Self {
        Self {
            sequences: Vec::new(),
            tables: BTreeMap::new(),
            leader: None,
            timeout: DEFAULT_TIMEOUT,
            stack: Vec::new(),
            pending: Vec::new(),
            deadline: None,
            held: HashSet::new(),
            pane: None,
            modal: BTreeMap::new(),
        }
    }

    pub fn configure(
        &mut self,
        sequences: Vec<KeySequenceBinding>,
        tables: BTreeMap<String, KeyTableSpec>,
        leader: Option<KeyChord>,
        timeout: Duration,
    ) {
        self.sequences = sequences;
        self.tables = tables;
        self.leader = leader;
        self.timeout = timeout.max(Duration::from_millis(1));
        self.reset();
    }

    /// Configure one modal table (`search`, `copy_mode`, or `quick_select`).
    /// When `configured` is true, `bindings` replaces `defaults` for that mode
    /// and omitted default keys resolve to `"unbound"`.
    pub fn configure_modal(
        &mut self,
        mode: impl Into<String>,
        bindings: BTreeMap<KeyChord, String>,
        defaults: BTreeMap<KeyChord, String>,
        configured: bool,
    ) {
        self.modal.insert(
            mode.into(),
            ModalTable {
                bindings,
                defaults,
                configured,
            },
        );
    }

    pub fn pending(&self) -> bool {
        !self.pending.is_empty() || !self.stack.is_empty()
    }

    pub fn active_table(&self) -> Option<&str> {
        self.stack.last().map(|(name, _)| name.as_str())
    }

    pub fn reset(&mut self) {
        self.stack.clear();
        self.pending.clear();
        self.deadline = None;
    }

    pub fn cancel(&mut self) {
        self.reset();
        self.held.clear();
    }

    pub fn release(&mut self, physical: &str) -> bool {
        self.held.remove(physical)
    }

    pub fn is_held(&self, physical: &str) -> bool {
        self.held.contains(physical)
    }

    pub fn action(&mut self, action: &str, pane: Option<u64>) -> bool {
        self.action_at(action, pane, Instant::now())
    }

    pub fn action_at(&mut self, action: &str, pane: Option<u64>, now: Instant) -> bool {
        if action == "pop_key_table" {
            self.stack.pop();
            self.pending.clear();
            self.deadline = None;
            return true;
        }
        if let Some(name) = action.strip_prefix("activate_key_table:")
            && let Some(table) = self.tables.get(name)
        {
            if self.stack.len() == MAX_TABLE_STACK {
                self.stack.remove(0);
            }
            self.pane = pane;
            self.stack.push((name.to_owned(), now + table.timeout));
            self.pending.clear();
            self.deadline = None;
            return true;
        }
        false
    }

    pub fn press(
        &mut self,
        chord: &KeyChord,
        physical: &str,
        repeat: bool,
        pane: Option<u64>,
    ) -> Decision {
        self.press_at(chord, physical, repeat, pane, Instant::now())
    }

    pub fn press_at(
        &mut self,
        chord: &KeyChord,
        physical: &str,
        repeat: bool,
        pane: Option<u64>,
        now: Instant,
    ) -> Decision {
        if self.pane != pane && self.pending() {
            self.reset();
        }
        if repeat {
            if self.held.contains(physical) {
                return Decision::Consume;
            }
        } else {
            self.held.remove(physical);
        }
        while self.stack.last().is_some_and(|(_, until)| *until <= now) {
            self.stack.pop();
            self.pending.clear();
            self.deadline = None;
        }
        if self.deadline.is_some_and(|until| until <= now) {
            self.pending.clear();
            self.deadline = None;
        }
        if self.pending.is_empty() && self.stack.is_empty() && self.leader.as_ref() == Some(chord) {
            self.pane = pane;
            self.pending.push(SequenceKey::Leader);
            self.deadline = Some(now + self.timeout);
            self.held.insert(physical.to_owned());
            return Decision::Consume;
        }
        if self.sequences.is_empty() && self.stack.is_empty() {
            return Decision::Pass;
        }
        let table = self
            .stack
            .last()
            .and_then(|(name, _)| self.tables.get(name));
        let bindings = table.map_or(self.sequences.as_slice(), |t| t.bindings.as_slice());
        let had_prefix = !self.pending.is_empty();
        let table_leader = table.is_some()
            && !had_prefix
            && self.leader.as_ref() == Some(chord)
            && bindings
                .iter()
                .any(|binding| matches!(binding.keys.first(), Some(SequenceKey::Leader)));
        self.pending.push(if table_leader {
            SequenceKey::Leader
        } else {
            SequenceKey::Chord(chord.clone())
        });
        let exact = bindings
            .iter()
            .find(|binding| binding.keys == self.pending)
            .map(|binding| binding.action.clone());
        let prefix = bindings
            .iter()
            .any(|binding| binding.keys.starts_with(&self.pending));
        if let Some(action) = exact {
            let one_shot = table.is_some_and(|t| t.one_shot);
            self.pending.clear();
            self.deadline = None;
            self.held.insert(physical.to_owned());
            if one_shot {
                self.stack.pop();
            }
            return Decision::Action(action);
        }
        if prefix {
            self.pane = pane;
            self.deadline = Some(now + self.timeout);
            self.held.insert(physical.to_owned());
            return Decision::Consume;
        }
        self.pending.clear();
        self.deadline = None;
        if had_prefix || table.is_some() {
            self.held.insert(physical.to_owned());
            if table.is_some_and(|t| t.one_shot) {
                self.stack.pop();
            }
            Decision::Consume
        } else {
            Decision::Pass
        }
    }

    /// Value for `modal_action` in `tools::Controller::key` JSON.
    ///
    /// - Returns the configured action for any bound key in `mode`.
    /// - For `quick_select`, returns `Some("unbound")` for keys outside the
    ///   active table so removed defaults do not fire while single characters
    ///   still type labels.
    /// - For `search` and `copy_mode`, returns `Some("unbound")` when the user
    ///   configured that mode and omitted a built-in default (such as the copy
    ///   chord), and `None` otherwise so Vim keys keep working natively.
    pub fn modal_action(&self, mode: &str, chord: &KeyChord) -> Option<&str> {
        let table = self.modal.get(mode)?;
        if let Some(action) = table.bindings.get(chord) {
            return Some(action.as_str());
        }
        if mode == "quick_select" {
            return Some("unbound");
        }
        if table.configured && (table.defaults.contains_key(chord) || is_default_copy_chord(chord))
        {
            return Some("unbound");
        }
        None
    }

    /// Whether direct shortcuts should yield `chord` to the active modal mode
    /// (because `mode` explicitly binds `chord` or explicitly unbound its
    /// built-in default).
    pub fn modal_intercepts(&self, mode: &str, chord: &KeyChord) -> bool {
        let Some(table) = self.modal.get(mode) else {
            return false;
        };
        table.bindings.contains_key(chord)
            || (table.configured
                && (table.defaults.contains_key(chord)
                    || (matches!(mode, "copy_mode" | "search") && is_default_copy_chord(chord))))
    }
}

/// Matches `tools::copy::copy_chord`: Cmd+C (without Ctrl/Alt) or Ctrl+Shift+C.
fn is_default_copy_chord(chord: &KeyChord) -> bool {
    chord.key == "C"
        && !chord.alt
        && ((chord.meta && !chord.ctrl) || (chord.ctrl && chord.shift && !chord.meta))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn plain(key: &str) -> KeyChord {
        KeyChord::new(key, false, false, false, false)
    }

    fn ctrl(key: &str) -> KeyChord {
        KeyChord::new(key, true, false, false, false)
    }

    fn configured_keyboard() -> KeyBindings {
        let mut kb = KeyBindings::new();
        let mut tables = BTreeMap::new();
        tables.insert(
            "once".into(),
            KeyTableSpec {
                bindings: vec![KeySequenceBinding {
                    keys: vec![SequenceKey::Chord(plain("R"))],
                    action: "reset_font_size".into(),
                }],
                one_shot: true,
                timeout: Duration::from_millis(500),
            },
        );
        tables.insert(
            "nav".into(),
            KeyTableSpec {
                bindings: vec![
                    KeySequenceBinding {
                        keys: vec![SequenceKey::Chord(plain("J"))],
                        action: "scroll_page_down".into(),
                    },
                    KeySequenceBinding {
                        keys: vec![SequenceKey::Chord(plain("Escape"))],
                        action: "pop_key_table".into(),
                    },
                ],
                one_shot: false,
                timeout: Duration::from_millis(1000),
            },
        );
        kb.configure(
            vec![
                KeySequenceBinding {
                    keys: vec![SequenceKey::Leader, SequenceKey::Chord(plain("F"))],
                    action: "search".into(),
                },
                KeySequenceBinding {
                    keys: vec![
                        SequenceKey::Chord(plain("G")),
                        SequenceKey::Chord(plain("G")),
                    ],
                    action: "scroll_top".into(),
                },
                KeySequenceBinding {
                    keys: vec![SequenceKey::Leader, SequenceKey::Chord(plain("T"))],
                    action: "activate_key_table:once".into(),
                },
                KeySequenceBinding {
                    keys: vec![SequenceKey::Leader, SequenceKey::Chord(plain("N"))],
                    action: "activate_key_table:nav".into(),
                },
            ],
            tables,
            Some(plain("Space")),
            Duration::from_millis(500),
        );
        kb
    }

    #[test]
    fn sequences_succeed_cancel_and_time_out() {
        let mut kb = configured_keyboard();
        let t0 = Instant::now();

        // Sequence success: G, G -> scroll_top
        assert_eq!(kb.press_at(&plain("G"), "g", false, Some(1), t0), Decision::Consume);
        assert!(kb.pending());
        assert_eq!(kb.press_at(&plain("G"), "g", true, Some(1), t0), Decision::Consume);
        assert!(kb.release("g"));
        assert_eq!(
            kb.press_at(&plain("G"), "g", false, Some(1), t0 + Duration::from_millis(100)),
            Decision::Action("scroll_top".into())
        );
        assert!(!kb.pending());
        assert!(kb.release("g"));

        // Sequence cancellation on mismatch (or Escape)
        assert_eq!(kb.press_at(&plain("G"), "g", false, Some(1), t0), Decision::Consume);
        assert_eq!(
            kb.press_at(&plain("Escape"), "escape", false, Some(1), t0),
            Decision::Consume
        );
        assert!(!kb.pending());
        assert!(kb.release("escape"));
        assert_eq!(kb.press_at(&plain("G"), "g", false, Some(1), t0), Decision::Consume);
        assert_eq!(kb.press_at(&plain("X"), "x", false, Some(1), t0), Decision::Consume);
        assert_eq!(kb.press_at(&plain("X"), "x", false, Some(1), t0), Decision::Pass);

        // Leader success and timeout
        assert_eq!(kb.press_at(&plain("Space"), "space", false, Some(1), t0), Decision::Consume);
        assert_eq!(
            kb.press_at(&plain("F"), "f", false, Some(1), t0 + Duration::from_millis(200)),
            Decision::Action("search".into())
        );
        assert_eq!(kb.press_at(&plain("Space"), "space", false, Some(1), t0), Decision::Consume);
        assert_eq!(
            kb.press_at(&plain("F"), "f", false, Some(1), t0 + Duration::from_millis(600)),
            Decision::Pass
        );
    }

    #[test]
    fn key_tables_enter_pop_one_shot_and_expire() {
        let mut kb = configured_keyboard();
        let t0 = Instant::now();

        // One-shot table via leader sequence
        assert_eq!(kb.press_at(&plain("Space"), "space", false, Some(1), t0), Decision::Consume);
        let action = kb.press_at(&plain("T"), "t", false, Some(1), t0);
        assert_eq!(action, Decision::Action("activate_key_table:once".into()));
        assert!(kb.action_at("activate_key_table:once", Some(1), t0));
        assert_eq!(kb.active_table(), Some("once"));
        assert_eq!(
            kb.press_at(&plain("R"), "r", false, Some(1), t0 + Duration::from_millis(100)),
            Decision::Action("reset_font_size".into())
        );
        assert_eq!(kb.active_table(), None);
        assert_eq!(kb.press_at(&plain("R"), "r", false, Some(1), t0), Decision::Pass);

        // Persistent table stays active until pop_key_table or timeout or pane switch
        assert!(kb.action_at("activate_key_table:nav", Some(1), t0));
        assert_eq!(kb.press_at(&plain("J"), "j", false, Some(1), t0), Decision::Action("scroll_page_down".into()));
        assert_eq!(kb.active_table(), Some("nav"));
        assert_eq!(kb.press_at(&plain("Escape"), "escape", false, Some(1), t0), Decision::Action("pop_key_table".into()));
        assert!(kb.action_at("pop_key_table", Some(1), t0));
        assert_eq!(kb.active_table(), None);

        // Table timeout
        assert!(kb.action_at("activate_key_table:nav", Some(1), t0));
        assert_eq!(
            kb.press_at(&plain("J"), "j", false, Some(1), t0 + Duration::from_millis(1500)),
            Decision::Pass
        );
        assert_eq!(kb.active_table(), None);

        // Pane change resets pending table
        assert!(kb.action_at("activate_key_table:nav", Some(1), t0));
        assert_eq!(kb.press_at(&plain("J"), "j", false, Some(2), t0), Decision::Pass);
        assert_eq!(kb.active_table(), None);
    }

    #[test]
    fn key_table_leader_sequences_match_for_persistent_and_one_shot_tables() {
        let mut kb = KeyBindings::new();
        let mut tables = BTreeMap::new();
        tables.insert(
            "nav".into(),
            KeyTableSpec {
                bindings: vec![
                    KeySequenceBinding {
                        keys: vec![SequenceKey::Leader, SequenceKey::Chord(plain("F"))],
                        action: "search".into(),
                    },
                    KeySequenceBinding {
                        keys: vec![SequenceKey::Chord(plain("Escape"))],
                        action: "pop_key_table".into(),
                    },
                ],
                one_shot: false,
                timeout: Duration::from_millis(1000),
            },
        );
        tables.insert(
            "once".into(),
            KeyTableSpec {
                bindings: vec![KeySequenceBinding {
                    keys: vec![SequenceKey::Leader, SequenceKey::Chord(plain("R"))],
                    action: "reset_font_size".into(),
                }],
                one_shot: true,
                timeout: Duration::from_millis(1000),
            },
        );
        tables.insert(
            "direct_space".into(),
            KeyTableSpec {
                bindings: vec![KeySequenceBinding {
                    keys: vec![SequenceKey::Chord(plain("Space"))],
                    action: "scroll_page_down".into(),
                }],
                one_shot: true,
                timeout: Duration::from_millis(1000),
            },
        );
        kb.configure(Vec::new(), tables, Some(plain("Space")), Duration::from_millis(500));
        let t0 = Instant::now();

        // Persistent table matches Leader + F and stays active.
        assert!(kb.action_at("activate_key_table:nav", Some(1), t0));
        assert_eq!(kb.press_at(&plain("Space"), "space", false, Some(1), t0), Decision::Consume);
        assert_eq!(
            kb.press_at(&plain("F"), "f", false, Some(1), t0 + Duration::from_millis(100)),
            Decision::Action("search".into())
        );
        assert_eq!(kb.active_table(), Some("nav"));

        // Mismatch after Leader inside persistent table consumes without popping.
        assert_eq!(kb.press_at(&plain("Space"), "space", false, Some(1), t0), Decision::Consume);
        assert_eq!(kb.press_at(&plain("X"), "x", false, Some(1), t0), Decision::Consume);
        assert_eq!(kb.active_table(), Some("nav"));

        // One-shot table stays active after Leader prefix and pops after the second key.
        assert!(kb.action_at("activate_key_table:once", Some(1), t0));
        assert_eq!(kb.press_at(&plain("Space"), "space", false, Some(1), t0), Decision::Consume);
        assert_eq!(kb.active_table(), Some("once"));
        assert_eq!(
            kb.press_at(&plain("R"), "r", false, Some(1), t0 + Duration::from_millis(100)),
            Decision::Action("reset_font_size".into())
        );
        assert_eq!(kb.active_table(), Some("nav"));
        assert!(kb.action_at("pop_key_table", Some(1), t0));
        assert_eq!(kb.active_table(), None);

        // Table without Leader sequences still matches the leader chord directly.
        assert!(kb.action_at("activate_key_table:direct_space", Some(1), t0));
        assert_eq!(
            kb.press_at(&plain("Space"), "space", false, Some(1), t0),
            Decision::Action("scroll_page_down".into())
        );
        assert_eq!(kb.active_table(), None);
    }

    #[test]
    fn fresh_press_and_cancel_clear_stale_held_keys() {
        let mut kb = configured_keyboard();
        let t0 = Instant::now();

        // Missing release while active: cancel (e.g. window blur) clears state and held set.
        assert!(kb.action_at("activate_key_table:nav", Some(1), t0));
        assert_eq!(
            kb.press_at(&plain("J"), "j", false, Some(1), t0),
            Decision::Action("scroll_page_down".into())
        );
        assert!(kb.is_held("j"));
        assert!(kb.pending());
        kb.cancel();
        assert!(!kb.pending());
        assert!(!kb.is_held("j"));
        assert!(!kb.release("j"));

        // Even without cancel, a fresh non-repeat pass clears a stale held entry so repeats
        // and the subsequent release are not swallowed.
        assert_eq!(kb.press_at(&plain("Space"), "space", false, Some(1), t0), Decision::Consume);
        assert_eq!(
            kb.press_at(&plain("F"), "f", false, Some(1), t0),
            Decision::Action("search".into())
        );
        assert!(kb.is_held("f"));
        assert_eq!(
            kb.press_at(&plain("F"), "f", false, Some(1), t0 + Duration::from_millis(100)),
            Decision::Pass
        );
        assert!(!kb.is_held("f"));
        assert_eq!(
            kb.press_at(&plain("F"), "f", true, Some(1), t0 + Duration::from_millis(120)),
            Decision::Pass
        );
        assert!(!kb.release("f"));
    }

    #[test]
    fn modal_bindings_distinguish_modes_and_unbind_defaults() {
        let mut kb = KeyBindings::new();
        let copy_cmd = KeyChord::new("C", false, false, false, true);
        let search_defaults = BTreeMap::from([(copy_cmd.clone(), "copy".into())]);
        let copy_defaults = BTreeMap::from([(copy_cmd.clone(), "accept".into())]);
        let quick_defaults = BTreeMap::from([
            (plain("Escape"), "cancel".into()),
            (plain("Enter"), "previous".into()),
        ]);

        // Same key Ctrl+J mapped to different actions across all three modes;
        // defaults omitted from configured modes become "unbound".
        kb.configure_modal(
            "search",
            BTreeMap::from([(ctrl("J"), "next".into())]),
            search_defaults,
            true,
        );
        kb.configure_modal(
            "copy_mode",
            BTreeMap::from([(ctrl("J"), "down".into())]),
            copy_defaults,
            true,
        );
        kb.configure_modal(
            "quick_select",
            BTreeMap::from([
                (ctrl("J"), "previous".into()),
                (plain("Q"), "cancel".into()),
            ]),
            quick_defaults,
            true,
        );

        assert_eq!(kb.modal_action("search", &ctrl("J")), Some("next"));
        assert_eq!(kb.modal_action("copy_mode", &ctrl("J")), Some("down"));
        assert_eq!(kb.modal_action("quick_select", &ctrl("J")), Some("previous"));
        assert_eq!(kb.modal_action("quick_select", &plain("Q")), Some("cancel"));

        // Default unbinding: Cmd+C omitted from search/copy_mode, Escape omitted from quick_select.
        assert_eq!(kb.modal_action("search", &copy_cmd), Some("unbound"));
        assert_eq!(kb.modal_action("copy_mode", &copy_cmd), Some("unbound"));
        assert!(kb.modal_intercepts("copy_mode", &copy_cmd));
        assert_eq!(kb.modal_action("quick_select", &plain("Escape")), Some("unbound"));
        assert!(kb.modal_intercepts("quick_select", &plain("Escape")));

        // Regular Vim keys in copy_mode stay None so native Vim navigation runs.
        assert_eq!(kb.modal_action("copy_mode", &plain("K")), None);
        assert!(!kb.modal_intercepts("copy_mode", &plain("K")));
        // Plain label character in quick_select returns "unbound" without intercepting shell shortcuts.
        assert_eq!(kb.modal_action("quick_select", &plain("A")), Some("unbound"));
        assert!(!kb.modal_intercepts("quick_select", &plain("A")));
    }

    #[test]
    fn modal_action_integrates_with_tools_controller() {
        let mut vt = graffitty_terminal_core::new_vt(32, 4, 100).unwrap();
        vt.vt_write(b"https://example.test\r\nsecond line");
        let mut kb = KeyBindings::new();
        kb.configure_modal(
            "quick_select",
            BTreeMap::from([(plain("Q"), "cancel".into())]),
            BTreeMap::from([(plain("Escape"), "cancel".into())]),
            true,
        );
        let mut tools = crate::tools::Controller::default();
        tools.start(&mut vt, "quick_select", "").unwrap();
        assert_eq!(tools.mode(), Some("quick_select"));

        // Unbound Escape does not cancel quick_select.
        let mut esc = json!({"key": "Escape", "action": "key_press", "ctrl": false, "alt": false, "shift": false, "meta": false});
        if let Some(action) = kb.modal_action("quick_select", &plain("Escape")) {
            esc["modal_action"] = json!(action);
        }
        tools.key(&mut vt, &esc).unwrap();
        assert_eq!(tools.mode(), Some("quick_select"));

        // Remapped Q cancels quick_select.
        let mut q = json!({"key": "q", "action": "key_press", "ctrl": false, "alt": false, "shift": false, "meta": false});
        if let Some(action) = kb.modal_action("quick_select", &plain("Q")) {
            q["modal_action"] = json!(action);
        }
        tools.key(&mut vt, &q).unwrap();
        assert_eq!(tools.mode(), None);
    }
}
