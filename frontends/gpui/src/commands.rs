use super::*;
use anyhow::Context as _;
use graffitty_client_config::{
    bindings::{self, Action, Chord, Platform, Shortcut},
    config::{Dirs, Resolved},
    remembered,
};
use graffitty_client_core::{key_bindings, remote_state, tools};
use graffitty_terminal_core::vt::screen::Screen;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NavigationRoute {
    Literal,
    NoGeometry,
    Waiting,
    Rejected,
    Query(u64, std::time::Instant),
}

impl NavigationRoute {
    fn resolve(literal: bool, has_origin: bool) -> Self {
        if literal { Self::Literal } else if has_origin { Self::Waiting } else { Self::NoGeometry }
    }

    fn submitted(ticket: Result<u64>, deadline: std::time::Instant) -> Self {
        match ticket {
            Ok(ticket) => Self::Query(ticket, deadline),
            Err(_) => Self::Rejected,
        }
    }

    fn effects(self, result: Option<&serde_json::Value>) -> bool {
        self == Self::Literal || result.is_some_and(|v| v["effects"] == true)
    }
}

const NAVIGATION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
const MAX_NAVIGATION_WAITERS: usize = 16;

fn navigation_key(stroke: &Keystroke) -> String {
    let m = stroke.modifiers;
    let mut key = String::new();
    for (pressed, modifier) in [(m.control, "ctrl+"), (m.alt, "alt+"), (m.shift, "shift+"), (m.platform, "meta+")] {
        if pressed { key.push_str(modifier); }
    }
    key.push_str(&stroke.key.to_ascii_lowercase());
    key
}

/// Only the head can issue an RPC. Keep ordinary text attached to its
/// preceding stroke even when a burst exceeds the navigator queue limit.
fn enqueue_navigation(queue: &mut std::collections::VecDeque<NavigationInput>, input: NavigationInput) -> bool {
    if queue.len() > MAX_NAVIGATION_WAITERS { return false; }
    queue.push_back(input);
    queue.len() == 1
}

// Pop before replay. Neither a late reply nor a stale timer can consume
// the same stroke twice. Only a timeout, literal or explicit pass forwards.
fn take_navigation(
    queue: &mut std::collections::VecDeque<NavigationInput>,
    now: std::time::Instant,
    poll: impl FnOnce(u64) -> Option<Result<Value>>,
) -> Option<(NavigationInput, Option<Value>, Option<u64>)> {
    let mut cancel = None;
    let mut consume = false;
    let result = match queue.front()?.route {
        NavigationRoute::Waiting => return None,
        NavigationRoute::Query(ticket, deadline) => match poll(ticket) {
            Some(Ok(reply)) => {
                consume = reply["result"]["outcome"] != "pass";
                Some(reply)
            }
            Some(Err(_)) => { consume = true; None }
            None if now < deadline => return None,
            None => { cancel = Some(ticket); None }
        },
        NavigationRoute::Rejected => { consume = true; None }
        NavigationRoute::Literal | NavigationRoute::NoGeometry => None,
    };
    let mut input = queue.pop_front()?;
    if consume { input.bytes.clear(); }
    Some((input, result, cancel))
}

// Only a navigator-directed focus change carries ordinary typing with it.
// Requests made from the previous pane must never decide the new focus.
fn retire_navigation(
    queue: &mut std::collections::VecDeque<NavigationInput>,
    mut cancel: impl FnMut(u64),
    mut replay: Option<((u64, u64), &mut Vec<FollowingInput>)>,
) {
    for mut pending in queue.drain(..) {
        if let NavigationRoute::Query(ticket, _) = pending.route {
            cancel(ticket);
        }
        if let Some((origin, events)) = &mut replay
            && pending.target == Some(*origin)
        {
            events.append(&mut pending.following);
        }
    }
}

#[cfg(test)]
mod navigation_tests {
    use super::{FollowingInput, Keystroke, NavigationInput, NavigationRoute, retire_navigation};

    #[test]
    fn a_pending_tab_edit_blocks_a_second_resize_until_acknowledged() {
        use super::submit_tab_layout;
        use super::Action::{BalanceTileSizes, ResizePaneToFitMainView, ToggleTiling};
        for first in [ResizePaneToFitMainView, ToggleTiling, BalanceTileSizes] {
            let mut pending = Default::default();
            assert_eq!(submit_tab_layout(first, &mut pending, || Ok(7)).unwrap(), Some(7));
            assert_eq!(submit_tab_layout(ResizePaneToFitMainView, &mut pending, || panic!("second edit")).unwrap(), None);
            assert!(pending.remove(&7));
            assert_eq!(submit_tab_layout(ResizePaneToFitMainView, &mut pending, || Ok(8)).unwrap(), Some(8));
        }
    }

    #[test]
    fn navigation_moves_keep_typing_in_order_but_manual_focus_discards_it() {
        let make = |ticket, target, text: &str| NavigationInput {
            route: NavigationRoute::Query(ticket, std::time::Instant::now()), target, bytes: vec![12],
            stroke: Keystroke::parse("ctrl-l").unwrap(), name: "l".into(),
            following: vec![FollowingInput::Text { text: text.into(), commit: true, spark: false }],
        };
        let a = (7, 10);
        let mut queue = [make(1, Some(a), "한"), make(2, None, "stale"), make(3, Some(a), "글")].into();
        let mut replay = Vec::new();
        let mut canceled = Vec::new();
        retire_navigation(&mut queue, |t| canceled.push(t), Some((a, &mut replay)));
        assert_eq!(canceled, [1, 2, 3]);
        assert!(queue.is_empty());
        let text: String = replay.iter().map(|event| match event {
            FollowingInput::Text { text, commit: true, spark: false } => text.as_str(),
            _ => panic!("lost composition metadata"),
        }).collect();
        assert_eq!(text, "한글");
        queue.push_back(make(4, Some(a), "drop"));
        retire_navigation(&mut queue, |t| canceled.push(t), None);
        assert_eq!(canceled.last(), Some(&4));
        assert!(queue.is_empty());
    }

    use serde_json::json;

    fn stroke(route: NavigationRoute, bytes: &[u8]) -> NavigationInput {
        NavigationInput {
            route, target: Some((7, 10)), bytes: bytes.to_vec(),
            stroke: Keystroke::parse("ctrl-j").unwrap(), name: "j".into(),
            following: vec![FollowingInput::Text { text: "한".into(), commit: true, spark: false }],
        }
    }

    #[test]
    fn edge_consumes_press_repeat_and_release_bytes() {
        let now = std::time::Instant::now();
        for bytes in [b"\n".as_slice(), b"\x08", b"\x1b[106;5:2u", b"\x1b[106;5:3u"] {
            for decision in ["edge", "moved", "pass"] {
                let mut queue = [stroke(NavigationRoute::Query(1, now), bytes)].into();
                let (input, _, _) = super::take_navigation(&mut queue, now, |_| Some(Ok(json!({
                    "result": {"outcome":decision}
                })))).unwrap();
                assert_eq!(input.bytes, if decision == "pass" { bytes } else { &[] });
                assert_eq!(input.following.len(), 1);
            }
        }
    }

    #[test]
    fn a_rejected_lookup_does_not_submit_the_shell_line() {
        let now = std::time::Instant::now();
        let route = NavigationRoute::submitted(Err(anyhow::anyhow!("capacity")), now);
        let mut queue = [stroke(route, b"\n"), stroke(NavigationRoute::Query(2, now), b"\n")].into();
        for _ in 0..2 {
            let (input, _, _) = super::take_navigation(&mut queue, now, |id| {
                assert_eq!(id, 2);
                Some(Err(anyhow::anyhow!("busy")))
            }).unwrap();
            assert!(input.bytes.is_empty());
            assert_eq!(input.following.len(), 1);
        }
    }

    #[test]
    fn only_the_first_of_forty_repeats_starts_a_lookup() {
        let mut queue = std::collections::VecDeque::new();
        for index in 0..40 {
            let start = super::enqueue_navigation(&mut queue, NavigationInput {
                route: NavigationRoute::Waiting, target: Some((7, 10)), bytes: vec![10],
                stroke: Keystroke::parse("ctrl-j").unwrap(), name: "j".into(), following: vec![],
            });
            assert_eq!(start, index == 0);
            if start {
                queue.front_mut().unwrap().route = NavigationRoute::Query(1, std::time::Instant::now());
            }
        }
        assert_eq!(queue.len(), 17);
        queue.back_mut().unwrap().following.push(FollowingInput::Text { text: "x".into(), commit: true, spark: false });
        let mut replay = Vec::new();
        let mut canceled = Vec::new();
        retire_navigation(&mut queue, |t| canceled.push(t), Some(((7, 10), &mut replay)));
        assert_eq!(canceled, [1]);
        assert_eq!(replay.len(), 1);
    }

    #[test]
    fn an_unanswered_decision_expires_only_after_ten_seconds() {
        let now = std::time::Instant::now();
        let deadline = now + super::NAVIGATION_TIMEOUT;
        let mut first = stroke(NavigationRoute::Query(1, deadline), b"\n");
        first.following.push(FollowingInput::Key(first.stroke.clone(), "j".into(), super::input::KeyAction::Release));
        let mut queue = [first, stroke(NavigationRoute::Waiting, b"b")].into();
        assert!(super::take_navigation(&mut queue, now + std::time::Duration::from_millis(9999), |_| None).is_none());
        let (input, _, cancel) = super::take_navigation(&mut queue, deadline, |_| None).unwrap();
        assert_eq!(cancel, Some(1));
        assert_eq!(input.bytes, b"\n");
        assert!(matches!(input.following.as_slice(), [
            FollowingInput::Text { text, commit: true, .. }, FollowingInput::Key(_, _, super::input::KeyAction::Release)
        ] if text == "한"));
        assert!(super::take_navigation(&mut queue, deadline, |_| panic!("late reply consumed")).is_none());
        assert_eq!(queue.len(), 1);
    }

    #[test]
    fn literal_navigation_bypasses_rpc_and_preserves_typing_effects() {
        for origin in [false, true] {
            let route = NavigationRoute::resolve(true, origin);
            assert!(route.effects(None));
        }
        let direct = NavigationRoute::resolve(false, false);
        assert!(!direct.effects(None));
        let query = NavigationRoute::resolve(false, true);
        assert_eq!(query, NavigationRoute::Waiting);
        assert!(!query.effects(None));
        assert!(!query.effects(Some(&json!({"outcome":"edge"}))));
        assert!(query.effects(Some(&json!({"outcome":"pass", "effects":true}))));
    }
}

/// Tab edits share the workspace revision. Keep the ticket until the
/// request loop acknowledges it, independently of unrelated RPCs.
fn submit_tab_layout(
    action: Action,
    pending: &mut std::collections::BTreeSet<u64>,
    submit: impl FnOnce() -> Result<u64>,
) -> Result<Option<u64>> {
    if action == Action::ResizePaneToFitMainView && !pending.is_empty() {
        return Ok(None);
    }
    let ticket = submit()?;
    pending.insert(ticket);
    Ok(Some(ticket))
}

pub(super) struct RememberedFile(pub Option<PathBuf>);
impl Global for RememberedFile {}

pub(super) fn home_dir() -> Option<PathBuf> {
    #[cfg(target_os = "android")]
    if let Some(home) = graffitty_protocol::home_env() { return Some(home.into()); }
    std::env::home_dir()
}

#[cfg(any(target_os = "ios", target_os = "android"))]
static MOBILE_DIRS: std::sync::OnceLock<Dirs> = std::sync::OnceLock::new();

#[cfg(any(target_os = "ios", target_os = "android"))]
pub(super) fn init_mobile_dirs() -> Result<()> {
    use gpui_mobile::packages::path_provider;
    let home = home_dir().context("Missing home directory")?;
    let support = path_provider::support_directory().map_err(anyhow::Error::msg)?;
    let cache = path_provider::cache_directory().map_err(anyhow::Error::msg)?;
    let dirs = Dirs::mobile(home.clone(), &support, cache);
    if let Err(error) = crate::mobile_import::import(&home, &support, cfg!(target_os = "ios")) {
        eprintln!("Mobile settings import incomplete, retrying next launch: {error}");
    }
    MOBILE_DIRS.get_or_init(|| dirs);
    Ok(())
}

#[cfg(any(target_os = "ios", target_os = "android"))]
pub(super) fn platform_dirs() -> Dirs {
    MOBILE_DIRS.get().expect("mobile directories initialized before configuration").clone()
}

#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub(super) fn platform_dirs() -> Dirs {
    let home = home_dir();
    let dir = |key: &str, fallback: &str| {
        let base = std::env::var_os(key).map(PathBuf::from).filter(|p| p.is_absolute())
            .or_else(|| Some(home.as_ref()?.join(fallback)))?;
        Some(base.join("graffitty"))
    };
    Dirs {
        config: dir("XDG_CONFIG_HOME", ".config"),
        cache: dir("XDG_CACHE_HOME", ".cache"),
        data: dir("XDG_DATA_HOME", ".local/share"),
        state: dir("XDG_STATE_HOME", ".local/state"),
        home,
    }
}

pub(super) fn state_directory() -> Option<PathBuf> {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    return MOBILE_DIRS.get()?.state.clone();
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    graffitty_protocol::server_state_directory()
}

pub(crate) fn remote_connection(
    transport: graffitty_client_core::transport::ClientTransport,
    url: &str,
) -> Result<Connection> {
    let state = state_directory().context("Missing user state directory")?;
    Connection::from_remote(transport, url, &state)
}

pub(super) fn font_cache_directory() -> Option<PathBuf> {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    let root = platform_dirs().cache?;
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    let root = state_directory()?;
    Some(root.join("server-fonts"))
}

pub fn configuration() -> Result<(Resolved, PathBuf, RememberedFile)> {
    let dirs = platform_dirs();
    dirs.home.as_ref().context("Missing home directory")?;
    let mut files = vec![];
    let no_config = std::env::args().any(|a| a == "--no-config");
    let path = dirs.config.as_ref().unwrap().join("client.toml");
    if !no_config && path.is_file() {
        files.push(path.clone());
    }
    for arg in std::env::args().skip(1) {
        if let Some(path) = arg.strip_prefix("--config=") {
            files.push(PathBuf::from(
                dirs.expand(path).map_err(anyhow::Error::msg)?,
            ));
        }
    }
    let remembered = dirs.state.as_ref().unwrap().join("remembered.toml");
    // graffitty/config Bindings.platform: iOS has its own binding map;
    // desktop touch simulation uses Android's.
    let platform_name = if cfg!(target_os = "ios") {
        "ios"
    } else if touch::touch_controls() {
        "android"
    } else {
        std::env::consts::OS
    };
    let platform = Platform::from_name(platform_name)
        .ok_or_else(|| anyhow::anyhow!("Unsupported desktop platform"))?;
    let settings = remembered::load(
        &files,
        (!no_config).then_some(remembered.as_path()),
        platform,
        &dirs,
    )
    .map_err(anyhow::Error::msg)?;
    crate::launch::validate_startup(&settings).map_err(anyhow::Error::msg)?;
    Ok((settings, path, RememberedFile((!no_config).then_some(remembered))))
}

#[derive(Clone, PartialEq, Debug, gpui::Action)]
#[action(namespace = shell, no_json)]
pub(super) struct ShellCommand(pub Action);

#[derive(Clone, PartialEq, Debug, gpui::Action)]
#[action(namespace = sessions, no_json)]
pub(super) struct StepSession(pub Action);
#[cfg(target_os = "macos")]
gpui::actions!(window, [Minimize, Zoom, BringAllToFront]);
gpui::actions!(sessions, [LastSession, ReturnToThisComputer]);
#[derive(Clone, PartialEq, Debug, gpui::Action)]
#[action(namespace = sessions, no_json)]
pub(super) struct SelectSession(pub String);
gpui::actions!(view, [FloatingPanePhysics]);

#[derive(Clone, PartialEq, Debug, gpui::Action)]
#[action(namespace = view, no_json)]
pub(super) struct NavigationMode(pub &'static str);

pub(super) struct ShellBindings(pub bindings::ResolvedBindings);
impl Global for ShellBindings {}

impl ShellBindings {
    #[cfg(target_os = "macos")]
    pub(super) fn bind_menu_action(&self, action: Action, menu_action: impl gpui::Action, cx: &mut App) {
        let Some(shortcut) = self.0.actions.get(&action).into_iter().flatten()
            .find(|s| !s.prefix && !self.0.conditions.contains_key(s)) else { return };
        let chord = &shortcut.chord;
        let m = chord.modifiers;
        let mut keys = String::new();
        for (set, prefix) in [(m.ctrl, "ctrl-"), (m.alt, "alt-"), (m.shift, "shift-"), (m.meta, "cmd-")] {
            if set { keys.push_str(prefix); }
        }
        keys.push_str(&key_symbol(&chord.key).to_ascii_lowercase());
        let context = gpui::KeyBindingContextPredicate::parse("Terminal").ok().map(std::rc::Rc::new);
        match KeyBinding::load(&keys, Box::new(menu_action), context, false, None, cx) {
            Ok(binding) => cx.bind_keys([binding]),
            Err(error) => eprintln!("Menu shortcut {keys:?} is not a keystroke: {error}"),
        }
    }

    /// The keys shown beside a menu item: the direct shortcut, else the
    /// prefix sequence. Only text: the workspace itself handles the keys, so
    /// a browser page still gets those that belong to it.
    pub(super) fn menu_hint(&self, action: Action) -> Option<String> {
        Some(shortcut_text(&self.0, action)).filter(|hint| !hint.is_empty())
    }
}

/// Shortcut shown beside a command line row: the direct key, else the prefix sequence.
pub(super) fn shortcut_text(bindings: &bindings::ResolvedBindings, action: Action) -> String {
    let Some(shortcuts) = bindings.actions.get(&action) else {
        return String::new();
    };
    match shortcuts.iter().find(|s| !s.prefix).or(shortcuts.first()) {
        Some(s) if s.prefix => format!("{}, {}", key_label(&bindings.prefix), key_label(&s.chord)),
        Some(s) => key_label(&s.chord),
        None => String::new(),
    }
}

pub(super) fn key_symbol(key: &str) -> &str {
    match key {
        "Backslash" => "\\", "Bar" => "|", "Minus" => "-", "Underscore" => "_",
        "Equal" => "=", "Plus" => "+", "Slash" => "/", "Comma" => ",", "Period" => ".",
        "BracketLeft" => "[", "BracketRight" => "]", "Semicolon" => ";", "Colon" => ":",
        "Apostrophe" => "'", "QuoteLeft" => "`", "Percent" => "%", "Dollar" => "$", "At" => "@",
        key => key,
    }
}

fn terminal_chord_key(key: &str) -> &str {
    match key {
        "Up" => "ArrowUp",
        "Down" => "ArrowDown",
        "Left" => "ArrowLeft",
        "Right" => "ArrowRight",
        _ => key_symbol(key),
    }
}

/// WorkspacePrefix.key_label: ⌃⌥⇧⌘ symbols on macOS/iOS, named modifiers elsewhere.
fn key_label(chord: &Chord) -> String {
    let mac = cfg!(any(target_os = "macos", target_os = "ios"));
    let m = chord.modifiers;
    let key = match key_symbol(&chord.key) {
        "Enter" if mac => "↩",
        "Escape" if mac => "⎋",
        "Tab" if mac => "⇥",
        "Backspace" if mac => "⌫",
        "Delete" if mac => "⌦",
        "Left" if mac => "←",
        "Right" if mac => "→",
        "Up" if mac => "↑",
        "Down" if mac => "↓",
        "Home" if mac => "↖",
        "End" if mac => "↘",
        "PageUp" if mac => "⇞",
        "PageDown" if mac => "⇟",
        key => key,
    };
    if mac {
        let mut label = String::new();
        for (pressed, symbol) in [(m.ctrl, '⌃'), (m.alt, '⌥'), (m.shift, '⇧'), (m.meta, '⌘')] {
            if pressed { label.push(symbol); }
        }
        label.push_str(key);
        label
    } else {
        let mut parts = Vec::new();
        if m.ctrl { parts.push("Ctrl"); }
        if m.alt { parts.push("Alt"); }
        if m.shift { parts.push("Shift"); }
        if m.meta { parts.push(if cfg!(windows) { "Win" } else { "Super" }); }
        parts.push(key);
        parts.join("+")
    }
}

pub(super) const NAVIGATION_MODES: [(&str, &str); 3] = [
    ("weighted", "Weighted"), ("spatial", "Spatial"), ("nearest", "Nearest"),
];

pub(super) struct ViewMenuState {
    pub session_rows: Vec<(String, String)>,
    pub active_session: String,
    pub connected: bool,
    pub next_session: bool,
    pub previous_session: bool,
    pub last_session: bool,
    pub status_line: bool,
    pub agents_open: bool,
    pub sessions_open: bool,
    pub side_panels_visible: bool,
    pub pane_status_open: bool,
    pub resource_monitor_open: bool,
    pub messages_open: bool,
    pub notifications_open: bool,
    pub fonts_enabled: bool,
    pub multi_monitor_enabled: bool,
    pub world: framing::World,
    pub effects_profile: String,
    pub custom_profiles: Vec<String>,
    pub cursor_trail: effects::CursorTrailMode,
    pub tab_effect: tab_transition::Mode,
    pub session_effect: session_transition::Mode,
    pub physics: bool,
    pub navigation: String,
    pub scroll_fingers: u8,
    /// A swapped-in remote window can go back to its local session.
    pub return_home: bool,
    /// The active world's `[worlds.<id>]` table, for SetWorldSetting checks.
    pub world_table: Option<toml::Value>,
}
impl Global for ViewMenuState {}

/// The chord a key selects after the prefix (WorkspacePrefix.handle, IN-10).
/// An explicit binding wins. Otherwise the split punctuation the key typed
/// does, without the Shift or Option that typed it, so the Korean `₩` and
/// German Option+Shift+7 both reach `Prefix+Backslash`.
pub(super) fn prefixed_chord(bindings: &bindings::ResolvedBindings, k: &Keystroke) -> Chord {
    let chord = key_chord(k);
    if bindings.action_for(&Shortcut { prefix: true, chord: chord.clone() }).is_some() {
        return chord;
    }
    let Some(c) = bindings::prefix_punctuation(k.key_char.as_deref().unwrap_or(&k.key), chord.modifiers) else {
        return chord;
    };
    let key = match c {
        '\\' => "Backslash",
        '|' => "Bar",
        '-' => "Minus",
        _ => "Underscore",
    };
    Chord { key: key.into(), modifiers: Default::default() }
}

/// In-window popup menus whose keyboard navigation (`context_menu::popup_key`)
/// must not be preempted by `"Terminal"` `cx.bind_keys` shortcuts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct PopupMenuOverlays {
    pub touch_menu: bool,
    pub title_context: bool,
    pub empty_context: bool,
    pub text_menu: bool,
    pub link_menu: bool,
    pub browser_menu: bool,
    pub browser_toolbar_menu: bool,
}

impl PopupMenuOverlays {
    pub(super) fn any(self) -> bool {
        self.touch_menu
            || self.title_context
            || self.empty_context
            || self.text_menu
            || self.link_menu
            || self.browser_menu
            || self.browser_toolbar_menu
    }
}

/// Modal surfaces and popups that intercept keys before `Desktop::shortcut`
/// in `Desktop::key`, so `"Terminal"` `cx.bind_keys` shortcuts must not
/// preempt them while active.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct TerminalKeyOverlays {
    pub editor: bool,
    pub palette: bool,
    pub tab_menu: bool,
    pub close: bool,
    pub checkpoint: bool,
    pub clipboard_consent: bool,
    pub text_dialog: bool,
    pub mod_dialog: bool,
    pub dictation: bool,
    pub inline_history: bool,
    pub graph: bool,
    pub popup_menu: bool,
    pub empty_session_failed: bool,
}

impl TerminalKeyOverlays {
    pub(super) fn any(self) -> bool {
        self.editor
            || self.palette
            || self.tab_menu
            || self.close
            || self.checkpoint
            || self.clipboard_consent
            || self.text_dialog
            || self.mod_dialog
            || self.dictation
            || self.inline_history
            || self.graph
            || self.popup_menu
            || self.empty_session_failed
    }
}

/// Whether the desktop root attaches the `"Terminal"` GPUI key context.
///
/// Dropped while a workspace prefix, pending terminal key sequence/table,
/// active modal terminal tool, or blocking overlay owns keyboard input so
/// macOS `cx.bind_keys` menu shortcuts cannot preempt `on_key_down`.
pub(super) fn terminal_key_context_active(
    has_terminal_pane: bool,
    prefix: bool,
    key_binding_pending: bool,
    modal_tool_active: bool,
    overlay_active: bool,
) -> bool {
    has_terminal_pane && !prefix && !key_binding_pending && !modal_tool_active && !overlay_active
}

pub(super) fn active_platform() -> Platform {
    let platform_name = if cfg!(target_os = "ios") {
        "ios"
    } else if touch::touch_controls() {
        "android"
    } else {
        std::env::consts::OS
    };
    Platform::from_name(platform_name).unwrap_or(Platform::Linux)
}

pub(super) fn key_binding_chord(chord: &Chord) -> key_bindings::KeyChord {
    key_bindings::KeyChord::new(
        chord.key.clone(),
        chord.modifiers.ctrl,
        chord.modifiers.alt,
        chord.modifiers.shift,
        chord.modifiers.meta,
    )
}

pub(super) fn terminal_key_bindings(settings: &Resolved) -> key_bindings::KeyBindings {
    terminal_key_bindings_for(settings, active_platform())
}

pub(super) fn terminal_key_bindings_for(
    settings: &Resolved,
    platform: Platform,
) -> key_bindings::KeyBindings {
    let mut compiled = key_bindings::KeyBindings::new();
    let terminal = settings.settings.terminal.as_ref();
    let parse_sequence =
        |seq: &graffitty_client_config::config::KeySequence| -> Option<key_bindings::KeySequenceBinding> {
            let mut keys = Vec::with_capacity(seq.keys.len());
            for key in &seq.keys {
                if key == "Leader" {
                    keys.push(key_bindings::SequenceKey::Leader);
                } else {
                    let chord = bindings::parse_chord(key, platform).ok()?;
                    keys.push(key_bindings::SequenceKey::Chord(key_binding_chord(&chord)));
                }
            }
            (!keys.is_empty()).then_some(key_bindings::KeySequenceBinding {
                keys,
                action: seq.action.clone(),
            })
        };
    let leader = terminal
        .and_then(|t| t.leader.as_deref())
        .and_then(|s| bindings::parse_chord(s, platform).ok())
        .map(|c| key_binding_chord(&c));
    let timeout_ms = terminal
        .and_then(|t| t.sequence_timeout_ms)
        .unwrap_or(1000)
        .clamp(1, 60000) as u64;
    let sequences: Vec<_> = terminal
        .and_then(|t| t.key_sequences.as_ref())
        .into_iter()
        .flatten()
        .filter_map(parse_sequence)
        .collect();
    let mut tables = BTreeMap::new();
    for (name, table) in terminal.and_then(|t| t.key_tables.as_ref()).into_iter().flatten() {
        let mut entries = Vec::with_capacity(table.bindings.len() + table.sequences.len());
        for binding in &table.bindings {
            if let Ok(chord) = bindings::parse_chord(&binding.key, platform) {
                entries.push(key_bindings::KeySequenceBinding {
                    keys: vec![key_bindings::SequenceKey::Chord(key_binding_chord(&chord))],
                    action: binding.action.clone(),
                });
            }
        }
        entries.extend(table.sequences.iter().filter_map(parse_sequence));
        tables.insert(
            name.clone(),
            key_bindings::KeyTableSpec {
                bindings: entries,
                one_shot: table.one_shot,
                timeout: std::time::Duration::from_millis(table.timeout_ms.clamp(1, 60000) as u64),
            },
        );
    }
    compiled.configure(
        sequences,
        tables,
        leader,
        std::time::Duration::from_millis(timeout_ms),
    );
    let mut default_modals = bindings::default_modal_bindings(platform);
    let configured_modals = terminal.and_then(|t| t.modal_key_bindings.as_ref());
    for &mode in bindings::MODAL_MODES {
        let defaults: BTreeMap<_, _> = default_modals
            .remove(mode)
            .unwrap_or_default()
            .into_iter()
            .map(|(chord, action)| (key_binding_chord(&chord), action))
            .collect();
        if let Some(entries) = configured_modals.and_then(|m| m.get(mode)) {
            let custom: BTreeMap<_, _> = entries
                .iter()
                .filter_map(|entry| {
                    let chord = bindings::parse_chord(&entry.key, platform).ok()?;
                    Some((key_binding_chord(&chord), entry.action.clone()))
                })
                .collect();
            compiled.configure_modal(mode, custom, defaults, true);
        } else {
            compiled.configure_modal(mode, defaults.clone(), defaults, false);
        }
    }
    compiled
}

pub(super) fn key_chord(k: &Keystroke) -> Chord {
    let m = k.modifiers;
    let label = match k.key.as_str() {
        " " => "Space",
        "\\" => "Backslash",
        "/" => "Slash",
        "|" => "Bar",
        "-" => "Minus",
        "_" => "Underscore",
        "=" => "Equal",
        "+" => "Plus",
        "," => "Comma",
        "." => "Period",
        ";" => "Semicolon",
        ":" => "Colon",
        "'" => "Apostrophe",
        "`" => "QuoteLeft",
        "[" => "BracketLeft",
        "]" => "BracketRight",
        "%" => "Percent",
        "$" => "Dollar",
        "@" => "At",
        name => bindings::NAMED_KEYS
            .iter()
            .find(|s| s.eq_ignore_ascii_case(name))
            .copied()
            .unwrap_or(name),
    };
    Chord {
        key: if label.len() == 1 || (label.starts_with('f') && label[1..].parse::<u8>().is_ok())
        {
            label.to_ascii_uppercase()
        } else {
            label.to_owned()
        },
        modifiers: bindings::Modifiers {
            ctrl: m.control,
            alt: m.alt,
            meta: m.platform,
            shift: m.shift,
        },
    }
}

impl Desktop {
    /// LiveSessionMenu: a remote window swapped in for a local one returns there.
    pub(super) fn can_return_home(&self) -> bool {
        self.connection.client.is_remote() && self.local_return.is_some()
    }

    /// Sessions::Return to This Computer: this window shows its local session again.
    pub(super) fn return_to_this_computer(&self, cx: &mut Context<Self>) {
        if let (Some(handle), Some(home)) = (self.host_window.downcast::<Desktop>(), self.local_return.clone()) {
            let settings = self.window_settings();
            cx.defer(move |cx| servers::return_home(handle, home, settings, cx));
        }
    }


    pub(super) fn sync_view_menu(&self, cx: &mut Context<Self>) {
        let desktops = cx
            .windows()
            .into_iter()
            .filter(|w| w.downcast::<Desktop>().is_some())
            .count();
        if !can_sync_view_menu(self.host_window, cx.active_window(), desktops) {
            return;
        }
        self.apply_view_menu(cx);
    }

    pub(super) fn sync_active_view_menu(&self, window: &Window, cx: &mut Context<Self>) {
        if window.is_window_active()
            || (!cfg!(target_os = "macos") && cx.active_window().is_none() && cx.windows().len() == 1)
        {
            self.apply_view_menu(cx);
        }
    }

    fn apply_view_menu(&self, cx: &mut Context<Self>) {
        let rows = || self.sessions.as_array().into_iter().flatten().filter_map(|row| {
            let id = row["id"].as_str()?;
            let name = ["name", "automatic_name"].into_iter()
                .find_map(|field| row[field].as_str().filter(|name| !name.is_empty())).unwrap_or("");
            Some((id, name))
        });
        let connected = !self.messages.server_lost();
        let next_session = connected && self.can_step_session(1, cx);
        let previous_session = connected && self.can_step_session(-1, cx);
        let last_session = connected && remote_state::last_session(&self.sessions, &self.last_session, &self.workspace).is_some();
        let side_panels_visible = !self.docks.hidden;
        let fonts_enabled = self.fonts_menu_enabled();
        let multi_monitor_enabled = self.multi_monitor_menu_enabled();
        let fx = self.settings.settings.effects.as_ref();
        let effects_profile = fx.and_then(|e| e.profile.as_deref()).unwrap_or("world");
        let custom_profiles = fx.and_then(|e| e.profiles.as_ref());
        let cursor_trail = effects::CursorTrailMode::current(&self.settings.settings);
        let checked = self.physics_intent().unwrap_or(false);
        if cx.try_global::<ViewMenuState>().is_none_or(|state| {
            state.active_session != self.workspace
                || state.connected != connected
                || state.next_session != next_session
                || state.previous_session != previous_session
                || state.last_session != last_session
                || !rows().eq(state.session_rows.iter().map(|(id, name)| (id.as_str(), name.as_str())))
                || state.world != self.world || state.effects_profile != effects_profile
                || !state.custom_profiles.iter().eq(custom_profiles.into_iter().flat_map(|p| p.keys()))
                || state.sessions_open != self.docks.panel_open(dock::SESSIONS)
                || state.agents_open != self.docks.panel_open(0) || state.side_panels_visible != side_panels_visible
                || state.cursor_trail != cursor_trail || state.pane_status_open != self.docks.panel_visible(2)
                || state.resource_monitor_open != self.docks.panel_visible(3)
                || state.messages_open != self.messages.is_open() || state.notifications_open != self.docks.panel_visible(4)
                || state.fonts_enabled != fonts_enabled || state.multi_monitor_enabled != multi_monitor_enabled
                || state.status_line != self.docks.status_line_visible() || state.physics != checked || state.navigation != self.navigator_algorithm
                || state.tab_effect != self.tab_effect || state.session_effect != self.session_effect
                || state.scroll_fingers != self.scroll_fingers(cx)
                || state.return_home != self.can_return_home()
                || state.world_table.as_ref() != self.world_table().as_deref()
        }) {
            cx.set_global(ViewMenuState {
                session_rows: rows().map(|(id, name)| (id.to_owned(), name.to_owned())).collect(),
                active_session: self.workspace.clone(),
                connected,
                next_session,
                previous_session,
                last_session,
                world: self.world,
                effects_profile: effects_profile.to_owned(),
                custom_profiles: custom_profiles.into_iter().flat_map(|p| p.keys().cloned()).collect(),
                cursor_trail,
                status_line: self.docks.status_line_visible(),
                agents_open: self.docks.panel_open(0),
                sessions_open: self.docks.panel_open(dock::SESSIONS),
                side_panels_visible,
                pane_status_open: self.docks.panel_visible(2),
                resource_monitor_open: self.docks.panel_visible(3),
                messages_open: self.messages.is_open(),
                notifications_open: self.docks.panel_visible(4),
                fonts_enabled,
                multi_monitor_enabled,
                tab_effect: self.tab_effect,
                session_effect: self.session_effect,
                physics: checked,
                navigation: self.navigator_algorithm.clone(),
                scroll_fingers: self.scroll_fingers(cx),
                return_home: self.can_return_home(),
                world_table: self.world_table().map(std::borrow::Cow::into_owned),
            });
            checkpoints::install(&cx.global::<language::Preference>().0, cx);
        }
    }

    fn navigator_owner(&self, pane: u64) -> Option<u64> {
        if pane < pane_id::CHROMIUM_BASE { Some(pane) }
        else { self.metadata.get(&pane)?["owner"].as_u64() }
    }

    pub(super) fn configure_navigation(&mut self, mode: &str) -> Result<()> {
        if let Some(owner) = self.pane.and_then(|p| self.navigator_owner(p))
            && self.can_target_pane(owner)
        {
            let ticket = self.connection.client.request_async(json!({"type":"rpc","session":owner,
                "method":"navigator.configure","params":{"algorithm":mode}}))?;
            self.navigator_config_ticket = Some(ticket);
            self.requests.push((ticket, None));
        }
        Ok(())
    }

    pub(super) fn navigation_rects(&self) -> std::borrow::Cow<'_, BTreeMap<String, [f32; 4]>> {
        if let Some(tab) = self.tab && let Some(layout) = self.state.layout.tabs.get(&tab)
            && self.expansion.raised().is_some() && let Some(area) = self.tab_area(tab)
        {
            return std::borrow::Cow::Owned(layout.navigation_rects(area));
        }
        std::borrow::Cow::Borrowed(&self.pane_rects)
    }

    pub(super) fn focus_direction(&mut self, direction: String) -> Result<()> {
        let (Some(tab), Some(origin)) = (self.tab, self.pane) else { return Ok(()) };
        if !self.can_target_pane(origin) { return Ok(()); }
        if self.focus_request.is_some_and(|(_, t, p)| (t,p) == (tab,origin)) {
            self.focus_queue.push_back(direction);
            return Ok(());
        }
        let Some(owner) = self.navigator_owner(origin) else { return Ok(()) };
        if !self.can_target_pane(owner) { return Ok(()); }
        let key = pane_id::address(origin);
        if !self.pane_rects.contains_key(&key) { return Ok(()) }
        let ticket = self.connection.client.request_async(json!({"type":"rpc","session":owner,
            "method":"navigator.select","params":{"direction":direction,
            "context":{"origin":key,"rects":self.navigation_rects()}}}))?;
        if self.focus_request.is_some() { self.focus_queue.clear(); }
        self.focus_request = Some((ticket, tab, origin));
        self.requests.push((ticket, None));
        Ok(())
    }

    pub(super) fn physics_intent(&self) -> Option<bool> {
        let tab = self.tab?;
        let layout = self.state.layout.tabs.get(&tab)?;
        self.pending_physics.get(&tab).copied().or_else(|| {
            self.tiling_requests.values().find_map(|edit| match edit {
                TilingEdit::Physics { tab: target, enabled } if *target == tab => Some(*enabled),
                _ => None,
            })
        }).or(Some(layout.physics))
    }

    pub(super) fn toggle_pane_physics(&mut self) -> Result<()> {
        let Some((tab, current)) = self.tab.zip(self.physics_intent()) else { return Ok(()) };
        self.pending_physics.insert(tab, !current);
        self.flush_pending_physics()
    }

    pub(super) fn flush_pending_physics(&mut self) -> Result<()> {
        if self.pending_physics.is_empty() || self.workspace_edit_pending() || self.pending_pane_focus.is_some() {
            return Ok(());
        }
        // Focus and sizing replies can advance the revision. Build the edit
        // from the latest tab after those replies, even if focus moved.
        while let Some((tab, enabled)) = self.pending_physics.pop_first() {
            let Some(mut layout) = self.state.layout.tabs.get(&tab).cloned() else { continue };
            if layout.physics == enabled { continue; }
            layout.physics = enabled;
            self.request_tiling_edit(json!({"type":"workspace_edit", "expected_revision":self.state.revision,
                "edit":{"op":"tab", "tab":tab, "layout":layout, "settings":null}}), TilingEdit::Physics { tab, enabled })?;
            break;
        }
        Ok(())
    }
}

/// HostActions.REPEATABLE: held keys repeat these actions.
fn is_repeatable(action: Action) -> bool {
    matches!(
        action,
        Action::IncreaseFontSize
            | Action::DecreaseFontSize
            | Action::ScrollPageUp
            | Action::ScrollPageDown
            | Action::PreviousPrompt
            | Action::NextPrompt
    )
}

impl Desktop {
    pub(super) fn create_window_session(
        descriptor: &std::path::Path,
        workspace: String,
        create: Value,
    ) -> Result<String> {
        let mut connection = Self::attach_workspace(descriptor, workspace)?;
        let timeout = std::time::Duration::from_secs(10);
        let created = connection.client.request(create, timeout, |_| {})?;
        let tab = created["tab"].as_u64().context("Missing created tab")?;
        let target = connection.client.request(
            json!({"type":"session_transfer","tab":tab}), timeout, |_| {},
        )?;
        Ok::<_, anyhow::Error>(target["workspace"].as_str()
            .context("Missing transferred session")?.to_owned())
    }
}

/// What can make a New Window transfer a tab twice, or into the wrong
/// session (TerminalApplication.open_session_window's guards).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct WindowTransfers {
    /// No session shows: an emptied origin waits for its transfer reply,
    /// and the server would pick an unrelated session.
    pub no_session: bool,
    /// A close prompt is open.
    pub closing: bool,
    /// This window is detaching into its own session (`detach_transfer`).
    pub detaching: bool,
    /// A live tab tear still shows the source session.
    pub tearing: bool,
    /// A whole-tab transfer may close this session (`transfer_close`).
    pub closing_origin: bool,
    /// A pane drag's session switch is pending.
    pub switching: bool,
    /// A pane released on another session's row waits to move.
    pub dropping: bool,
    /// Panes moved out await the workspace update that removes them.
    pub moving_panes: bool,
    /// This window's previous New Window is still creating its session.
    pub opening: bool,
}

impl WindowTransfers {
    /// A temporary tab made now would land beside none of these.
    pub(super) fn idle(self) -> bool {
        self == Self::default()
    }
}

/// Windows whose New Window is between `create` and opening its session.
#[derive(Default)]
struct OpeningWindows(std::collections::BTreeSet<WindowId>);
impl Global for OpeningWindows {}

fn end_new_window(window: WindowId, cx: &mut App) {
    cx.default_global::<OpeningWindows>().0.remove(&window);
}

impl Desktop {
    /// The one guard New Window and `application.open_window` share.
    pub(super) fn window_transfers(&self, cx: &App) -> WindowTransfers {
        WindowTransfers {
            no_session: self.workspace.is_empty(),
            closing: self.pending_close.is_some(),
            detaching: self.detach_transfer.is_some(),
            tearing: self.tab_strip.tear_tab.is_some(),
            closing_origin: self.transfer_close.is_some(),
            switching: !self.drag_switches.is_empty(),
            dropping: self.session_drop.is_some(),
            moving_panes: !self.transferred_panes.is_empty(),
            opening: cx
                .try_global::<OpeningWindows>()
                .is_some_and(|open| open.0.contains(&self.host_window.window_id())),
        }
    }

    pub(super) fn opens_session_window(&self, cx: &App) -> bool {
        self.window_transfers(cx).idle()
    }

    /// Marks this window's New Window in flight until `end_new_window`.
    fn begin_new_window(&self, cx: &mut App) -> WindowId {
        let window = self.host_window.window_id();
        cx.default_global::<OpeningWindows>().0.insert(window);
        window
    }
}

/// HostActions.applicable: terminal-only shortcuts (`HostActions.TERMINAL`)
/// apply only while a terminal pane has focus, so Chromium panes receive
/// chords like `Ctrl+Shift+C`/`V`/`F` and terminal `Ignore` bindings intact.
fn action_applicable_for_pane(action: Action, focused_terminal: bool) -> bool {
    use Action::*;
    if matches!(
        action,
        Copy
            | Paste
            | Find
            | Ignore
            | SendText
            | ScrollPageUp
            | ScrollPageDown
            | ScrollTop
            | ScrollBottom
            | CopyMode
            | QuickSelect
            | CopyLastOutput
            | PreviousPrompt
            | NextPrompt
    ) {
        return focused_terminal;
    }
    true
}

/// Keys with Cmd (Ctrl elsewhere) that a browser pane has a use for.
fn browser_shares(chord: &Chord) -> bool {
    let m = chord.modifiers;
    let primary = if cfg!(target_os = "macos") { m.meta } else { m.ctrl };
    !primary || m.alt || if m.shift {
        matches!(chord.key.as_str(), "Z" | "G" | "R" | "Equal" | "Plus")
    } else {
        matches!(chord.key.as_str(), "T" | "W" | "R" | "L" | "F" | "G" | "A" | "C" | "X" | "V" | "Z"
            | "BracketLeft" | "BracketRight" | "Equal" | "Plus" | "Minus" | "0"
            | "Left" | "Right" | "Up" | "Down" | "Backspace" | "Delete" | "Home" | "End")
    }
}

/// Whether `shortcut` runs `action` because the configuration says so.
fn is_configured(shortcut: &Shortcut, action: Action) -> bool {
    static BUILT_IN: std::sync::OnceLock<std::collections::BTreeMap<Action, Vec<Shortcut>>> = std::sync::OnceLock::new();
    let built_in = BUILT_IN.get_or_init(|| bindings::Platform::from_name(std::env::consts::OS)
        .map(bindings::default_bindings).unwrap_or_default());
    !built_in.get(&action).is_some_and(|keys| keys.contains(shortcut))
}

/// Direct terminal shortcuts yield while a terminal modal tool (`copy_mode`,
/// `search`, or `quick_select`) owns keyboard input.
fn modal_tool_yields_shortcut(prefix: bool, modal_tool_active: bool, action: Action) -> bool {
    !prefix && modal_tool_active && action.is_terminal()
}

impl Desktop {
    /// HostActions.applicable: terminal-only shortcuts do not execute or swallow
    /// keys when a Chromium pane has focus, so keys flow through to
    /// `browser_page_key` instead.
    fn action_applicable(&self, action: &Action) -> bool {
        let focused_terminal = self
            .pane
            .is_some_and(|id| id < pane_id::CHROMIUM_BASE && self.mirrors.contains_key(&id));
        action_applicable_for_pane(*action, focused_terminal)
    }

    /// Whether a workspace shortcut wins over the focused browser's own keys:
    /// one set in the configuration, or a text size key over a panel.
    /// The built-in keys that both have, such as Cmd+T, act on the browser.
    fn workspace_takes_key(&self, browser: u64, chord: &Chord) -> bool {
        let shortcut = Shortcut { prefix: false, chord: chord.clone() };
        let Some(action) = self.settings.bindings.action_for(&shortcut).filter(|action| self.action_applicable(action)) else {
            return false;
        };
        // One whose condition fails here does nothing: the page gets the key.
        if !self.shortcut_condition_holds(&shortcut, action).unwrap_or(false) {
            return false;
        }
        is_configured(&shortcut, action)
            // The address field has no use for the others, such as Cmd+B.
            || self.address_editing(browser) && !browser_shares(chord)
            || matches!(action, Action::IncreaseFontSize | Action::DecreaseFontSize | Action::ResetFontSize)
                && self.key_zoom.is_some()
    }

    fn shortcut_condition_holds(&self, shortcut: &Shortcut, action: Action) -> Result<bool> {
        let condition = self.settings.bindings.conditions.get(shortcut).copied();
        if condition.is_none() && !scrolls_history(action) {
            return Ok(true);
        }
        let Some(m) = self.pane.and_then(|id| self.mirrors.get(&id)) else {
            return Ok(condition.is_none());
        };
        let alt_screen = m.vt.active_screen()? == Screen::Alternate;
        let prompt = matches!(condition, Some(c) if c.state == bindings::TerminalState::Prompt)
            && m.vt.is_cursor_at_prompt()?;
        Ok(shortcut_runs(action, condition, prompt, alt_screen))
    }

    /// Waits up to 10 s for a reply to `ticket` on `ui`'s live connection.
    pub(super) async fn await_client_reply(
        ui: &WeakEntity<Self>,
        generation: u64,
        ticket: u64,
        cx: &mut gpui::AsyncApp,
    ) -> Option<Result<Value>> {
        Self::await_client_reply_with_timeout(ui, generation, ticket, std::time::Duration::from_secs(10), cx).await
    }

    pub(super) async fn await_client_reply_with_timeout(
        ui: &WeakEntity<Self>,
        generation: u64,
        ticket: u64,
        timeout: std::time::Duration,
        cx: &mut gpui::AsyncApp,
    ) -> Option<Result<Value>> {
        let started = std::time::Instant::now();
        loop {
            cx.background_executor().timer(std::time::Duration::from_millis(16)).await;
            let polled = ui.update(cx, |ui, _| {
                if ui.connection_generation != generation { return Some(None); }
                match ui.connection.client.take_reply(ticket) {
                Some(reply) => {
                    ui.workspace_requests.remove(&ticket);
                    Some(Some(reply))
                }
                None if started.elapsed() > timeout || ui.messages.server_lost() => {
                    ui.workspace_requests.remove(&ticket);
                    ui.connection.client.cancel_request(ticket);
                    Some(None)
                }
                None => None,
                }
            });
            match polled {
                Ok(Some(reply)) => return reply,
                Ok(None) => continue,
                Err(_) => return None,
            }
        }
    }

    pub fn shortcut(
        &mut self,
        k: &Keystroke,
        event: input::KeyAction,
        cx: &mut Context<Self>,
    ) -> Result<bool> {
        // A consumed press owns its repeats and release, even after the
        // condition stops holding (e.g. a program enters the alternate screen
        // mid-hold): the program never saw the press. `quick_keys` swallow
        // these echoes too.
        if event == input::KeyAction::Repeat && self.key_bindings.is_held(&k.key) {
            return Ok(true);
        }
        if self.held.contains(&k.key) && event == input::KeyAction::Repeat {
            if !self.prefix {
                let chord = key_chord(k);
                let shortcut = Shortcut { prefix: false, chord: chord.clone() };
                if chord != self.settings.bindings.prefix
                    && let Some(action) = self.settings.bindings.action_for(&shortcut)
                    && is_repeatable(action)
                    && !modal_tool_yields_shortcut(false, self.terminal_tool_mode().is_some(), action)
                    && self.action_applicable(&action)
                    && self.shortcut_condition_holds(&shortcut, action)?
                {
                    self.perform(action, cx)?;
                    cx.notify();
                }
            }
            return Ok(true);
        }
        let m = k.modifiers;
        let mut chord = key_chord(k);
        let trigger = chord == self.settings.bindings.prefix;
        if let Some(id) = self
            .pane
            .filter(|id| *id >= pane_id::CHROMIUM_BASE && self.metadata.contains_key(id))
            && !self.prefix
            && (!trigger || self.browser_editing_chrome(id))
            && !self.workspace_takes_key(id, &chord)
            && self.chrome_key(id, k, event, cx)?
        {
            cx.notify();
            return Ok(true);
        }
        if event == input::KeyAction::Release {
            return Ok(false);
        }
        if trigger && self.prefix {
            self.prefix = false;
            self.key_bindings.reset();
            self.held.insert(k.key.clone());
            self.send_prefix()?;
            cx.notify();
            return Ok(true);
        }
        if trigger {
            self.prefix_trigger = Some(k.clone());
            self.prefix = true;
            self.key_bindings.reset();
            self.held.insert(k.key.clone());
            cx.notify();
            return Ok(true);
        }
        let prefix = std::mem::take(&mut self.prefix);
        // WorkspacePrefix.handle: bare prefix key without modifiers sends prefix.
        if prefix
            && !self.settings.bindings.prefix.key.is_empty()
            && chord.modifiers == bindings::Modifiers::default()
            && chord.key == self.settings.bindings.prefix.key
        {
            self.held.insert(k.key.clone());
            self.send_prefix()?;
            cx.notify();
            return Ok(true);
        }
        if prefix && !m.platform && !m.alt && !m.control {
            let text = k.key_char.as_deref().unwrap_or(&k.key);
            if matches!(text, ":" | "%" | "@" | "$")
                || (text.len() == 1 && text.as_bytes()[0].is_ascii_digit())
            {
                self.open_palette(match text {
                    ":" => String::new(),
                    "%" => "t".into(),
                    other => other.into(),
                }, cx);
                self.held.insert(k.key.clone());
                cx.notify();
                return Ok(true);
            }
        }
        if prefix {
            chord = prefixed_chord(&self.settings.bindings, k);
        }
        if !prefix {
            let kb_chord = key_binding_chord(&chord);
            if let Some(mode) = self.terminal_tool_mode() {
                if self.key_bindings.modal_intercepts(mode, &kb_chord) {
                    return Ok(false);
                }
            } else if let Some(id) = self
                .pane
                .filter(|id| *id < pane_id::CHROMIUM_BASE && self.mirrors.contains_key(id))
            {
                match self.key_bindings.press(
                    &kb_chord,
                    &k.key,
                    event == input::KeyAction::Repeat,
                    Some(id),
                ) {
                    key_bindings::Decision::Consume => {
                        cx.notify();
                        return Ok(true);
                    }
                    key_bindings::Decision::Action(action) => {
                        self.perform_terminal_sequence_action(id, &action, cx)?;
                        cx.notify();
                        return Ok(true);
                    }
                    key_bindings::Decision::Pass => {}
                }
            }
        }
        if !prefix && self.route_navigation_key(k, event, cx)? {
            return Ok(true);
        }
        let shortcut = Shortcut { prefix, chord };
        let Some(action) = self.settings.bindings.action_for(&shortcut) else {
            return Ok(prefix);
        };
        if modal_tool_yields_shortcut(prefix, self.terminal_tool_mode().is_some(), action) {
            return Ok(false);
        }
        // WorkspacePrefix.handle: the key after the prefix never types into
        // the pane, even when its action cannot run here.
        if !self.action_applicable(&action) {
            return Ok(prefix);
        }
        if !self.shortcut_condition_holds(&shortcut, action)? {
            return Ok(prefix);
        }
        self.held.insert(k.key.clone());
        match action {
            // A repeat can arrive without its initial press after a focus change.
            Action::ToggleDictation if event != input::KeyAction::Press => {}
            Action::SendText => {
                if let (Some(id), Some(text)) =
                    (self.pane, self.settings.bindings.texts.get(&shortcut))
                {
                    let bytes = text.as_bytes().to_vec();
                    self.send_pane_input(id, &bytes)?;
                }
            }
            _ => self.perform(action, cx)?,
        }
        cx.notify();
        Ok(true)
    }

    fn perform_terminal_sequence_action(
        &mut self,
        id: u64,
        action: &str,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if self.key_bindings.action(action, Some(id)) {
            return Ok(());
        }
        if action == "ignore" {
            return Ok(());
        }
        if let Some(text) = action.strip_prefix("send_text:") {
            self.send_pane_input(id, text.as_bytes())?;
            return Ok(());
        }
        let Some(mapped) = terminal_sequence_action(action) else {
            return Ok(());
        };
        if scrolls_history(mapped)
            && self
                .mirrors
                .get(&id)
                .is_some_and(|m| m.vt.active_screen().ok() == Some(Screen::Alternate))
        {
            return Ok(());
        }
        self.perform(mapped, cx)
    }

    fn route_navigation_key(
        &mut self,
        stroke: &Keystroke,
        event: input::KeyAction,
        cx: &mut Context<Self>,
    ) -> Result<bool> {
        let (Some(tab), Some(pane)) = (self.tab, self.pane) else { return Ok(false) };
        if !self.can_target_pane(pane) { return Ok(false); }
        let Some(mirror) = self.mirrors.get(&pane) else { return Ok(false) };
        if self.navigator_bindings.is_null() || mirror.tools.active() {
            return Ok(false);
        }
        let m = stroke.modifiers;
        let key = navigation_key(stroke);
        if self.navigator_bindings.get(&key).is_none() {
            return Ok(false);
        }
        self.navigation_held.insert(stroke.key.clone());
        let literal = std::mem::take(&mut self.literal_navigation_key);
        let chord = key_chord(stroke);
        let name = if stroke.key.len() == 1 { stroke.key.as_str() } else { terminal_chord_key(&chord.key) };
        let mut bytes = input::encode_action(&mirror.vt, name, m.control, m.alt, m.shift, m.platform, event)?;
        bytes.extend(input::encode_action(&mirror.vt, name, m.control, m.alt, m.shift, m.platform, input::KeyAction::Release)?);
        let origin = pane_id::address(pane);
        let route = NavigationRoute::resolve(literal, self.pane_rects.contains_key(&origin));
        let start = enqueue_navigation(&mut self.navigation_inputs, NavigationInput {
            route, stroke: stroke.clone(), name: name.to_owned(),
            target: Some((tab, pane)), bytes, following: Vec::new(),
        });
        if start && self.finish_navigation_inputs(cx)? {
            cx.notify();
        }
        Ok(true)
    }

    pub(super) fn retain_navigation_focus(&mut self, focus: Option<(u64, u64)>) {
        if self.navigation_inputs.back().is_some_and(|pending| focus.is_none() || pending.target != focus) {
            retire_navigation(&mut self.navigation_inputs, |t| self.connection.client.cancel_request(t), None);
        }
        // The ordinary request loop consumes navigator.select replies.
        if self.focus_request.is_some_and(|(_, tab, pane)| Some((tab, pane)) != focus) {
            self.focus_request = None;
            self.focus_queue.clear();
        }
    }

    pub(super) fn finish_navigation_inputs(&mut self, cx: &mut Context<Self>) -> Result<bool> {
        let mut changed = false;
        while let Some(input) = self.navigation_inputs.front() {
            let Some((tab, pane)) = input.target.filter(|&(tab, pane)| {
                self.tab == Some(tab) && self.pane == Some(pane)
                    && !self.mirrors.get(&pane).is_some_and(|m| m.tools.active())
            }) else {
                retire_navigation(&mut self.navigation_inputs, |t| self.connection.client.cancel_request(t), None);
                break;
            };
            if input.route == NavigationRoute::Waiting {
                let origin = pane_id::address(pane);
                let key = navigation_key(&input.stroke);
                let route = if self.pane_rects.contains_key(&origin) {
                    let ticket = self.connection.client.request_async(json!({
                        "type":"rpc", "session":pane, "method":"navigator.input",
                        "params":{"key":key,"context":{"origin":origin,"rects":self.navigation_rects()}}
                    }));
                    NavigationRoute::submitted(ticket, std::time::Instant::now() + NAVIGATION_TIMEOUT)
                } else {
                    NavigationRoute::NoGeometry
                };
                self.navigation_inputs.front_mut().unwrap().route = route;
                if let NavigationRoute::Query(..) = route {
                    // A silent connection cannot wake the ordinary reply loop.
                    cx.spawn(async move |ui, cx| {
                        cx.background_executor().timer(NAVIGATION_TIMEOUT).await;
                        let _ = ui.update(cx, |ui, cx| {
                            if ui.navigation_inputs.front().is_some_and(|i| i.route == route) {
                                let result = ui.finish_navigation_inputs(cx);
                                ui.result(result.map(|_| ()), cx);
                                cx.notify();
                            }
                        });
                    }).detach();
                    break;
                }
            }
            let Some((mut input, result, cancel)) = take_navigation(
                &mut self.navigation_inputs, std::time::Instant::now(), |ticket| self.connection.client.take_reply(ticket),
            ) else { break };
            if let Some(ticket) = cancel { self.connection.client.cancel_request(ticket); }
            let outcome = result.as_ref().map(|v| &v["result"]);
            let decision = outcome.and_then(|v| v["outcome"].as_str()).unwrap_or("pass");
            match decision {
                "pass" if !input.bytes.is_empty() && self.can_target_pane(pane) => {
                    self.send_pane_input(pane, &input.bytes)?;
                    if input.route.effects(outcome) {
                        self.after_terminal_key(pane, &input.stroke, &input.name, input::KeyAction::Press, cx)?;
                    }
                }
                "moved" => {
                    if let Some(destination) = outcome.and_then(|v| v["destination"].as_str())
                        && self.pane_rects.contains_key(destination)
                        && let Some(id) = pane_id::parse(destination)
                    {
                        if id != pane {
                            retire_navigation(
                                &mut self.navigation_inputs, |t| self.connection.client.cancel_request(t),
                                Some(((tab, pane), &mut input.following)),
                            );
                        }
                        self.click_pane(id, cx);
                        self.view_state.clear_instant_reveal();
                        self.pending_reveal = Some(id);
                        changed = true;
                    }
                }
                _ => {}
            }
            let Some(destination) = self.pane else { continue };
            if self.mirrors.get(&destination).is_some_and(|m| m.tools.active()) { continue; }
            for event in input.following {
                match event {
                    FollowingInput::Text { text, .. } if destination >= pane_id::CHROMIUM_BASE => {
                        self.browser_event(destination, "Input.insertText", json!({"text":text}))?;
                    }
                    FollowingInput::Text { text, commit, spark } => {
                        self.send_terminal_text(destination, &text, commit, spark, cx)?;
                    }
                    FollowingInput::Key(stroke, _, action) if destination >= pane_id::CHROMIUM_BASE => {
                        self.browser_page_key(destination, &stroke, action, cx)?;
                    }
                    FollowingInput::Key(stroke, name, action) => {
                        if !self.can_target_pane(destination) { continue; }
                        // A queued release reaches the pane its replayed press reached.
                        if action == input::KeyAction::Release && !self.terminal_presses.release(&stroke.key, destination) {
                            continue;
                        }
                        if let Some(mirror) = self.mirrors.get(&destination) {
                            let m = stroke.modifiers;
                            let bytes = input::encode_action(&mirror.vt, &name, m.control, m.alt, m.shift, m.platform, action)?;
                            if !bytes.is_empty() {
                                self.send_pane_input(destination, &bytes)?;
                                if action == input::KeyAction::Press {
                                    self.terminal_presses.press(&stroke.key, destination);
                                }
                                self.after_terminal_key(destination, &stroke, &name, action, cx)?;
                            }
                        }
                    }
                }
            }
        }
        Ok(changed)
    }

    fn send_prefix(&mut self) -> Result<()> {
        let Some(id) = self.pane else { return Ok(()) };
        let chord = &self.settings.bindings.prefix;
        let trigger = self.prefix_trigger.take().filter(|k| &key_chord(k) == chord);
        let key = key_symbol(&chord.key).to_ascii_lowercase();
        let mods = chord.modifiers;
        if id >= pane_id::CHROMIUM_BASE {
            let stroke = trigger.unwrap_or(Keystroke {
                key,
                key_char: None,
                modifiers: Modifiers {
                    control: mods.ctrl,
                    alt: mods.alt,
                    shift: mods.shift,
                    platform: mods.meta,
                    ..Default::default()
                },
            });
            self.browser_key(id, &stroke, input::KeyAction::Press)?;
            self.browser_key(id, &stroke, input::KeyAction::Release)?;
        } else if let Some(m) = self.mirrors.get(&id) {
            let name = terminal_chord_key(&chord.key);
            let name = if name.len() == 1 && !mods.shift { name.to_ascii_lowercase() } else { name.to_owned() };
            let name = trigger.as_ref().and_then(|k| k.key_char.as_deref())
                .filter(|text| text.chars().count() == 1 && !text.chars().any(char::is_control))
                .unwrap_or(&name);
            let mut bytes = Vec::new();
            for action in [input::KeyAction::Press, input::KeyAction::Release] {
                bytes.extend(input::encode_action(&m.vt, name, mods.ctrl, mods.alt, mods.shift, mods.meta, action)?);
            }
            self.send_pane_input(id, &bytes)?;
        }
        Ok(())
    }

    pub(super) fn fit_to_pane(&mut self, id: u64) -> Result<()> {
        if self.toggle_pane_framing(id)? { self.fit_fallback = Some(id); }
        if self.frames_main() {
            self.main_size.release_layout();
            self.main_size.request_claim(self.tab);
        }
        self.fit_requested = true;
        Ok(())
    }

    pub(super) fn expand_pane(&mut self, id: u64) -> Result<()> {
        let Some(tab) = self.tab else { return Ok(()) };
        let Some(layout) = self.state.layout.tabs.get(&tab) else { return Ok(()) };
        let key = pane_id::address(id);
        if !layout.can_expand(&key) { return Ok(()); }
        // Resolve the tap against the most recent intent, including a toggle
        // whose focus or workspace reply has yet to arrive.
        let expanded = self.deferred_expansion.filter(|(target, _, _)| *target == tab)
            .map(|(_, pane, expand)| pane == id && expand)
            .or_else(|| self.tiling_requests.values().find_map(|edit| match edit {
                TilingEdit::Expansion { tab: target, pane, expand } if *target == tab => Some(*pane == id && *expand),
                _ => None,
            }))
            .unwrap_or_else(|| layout.expanded_tile() == Some(key.as_str()));
        self.deferred_expansion = Some((tab, id, !expanded));
        self.flush_deferred_expansion()
    }

    pub fn perform(&mut self, action: Action, cx: &mut Context<Self>) -> Result<()> {
        use Action::*;
        // TerminalHost._on_menu_action: not while the dictation transcript has focus.
        if self.dictation.owns_keyboard() {
            return Ok(());
        }
        let id = self.pane;
        // Restore before creating a neighbour. The new surface may keep the
        // owner's focus (for example a browser opening beside a terminal).
        if matches!(action, NewPaneLeft | NewPaneRight | NewPaneAbove | NewPaneBelow
            | NewChromium | ToggleFiletree | ToggleFiletreeFocus)
            && let Some(tab) = self.tab
            && let Some(layout) = self.state.layout.tabs.get(&tab)
            && let Some(pane) = layout.expanded_tile().and_then(pane_id::parse)
        {
            let mut layout = layout.clone();
            layout.expanded = None;
            // Track the collapse like an explicit restore. A concurrent focus
            // update can advance the revision before the new pane arrives.
            self.request_tiling_edit(json!({"type":"workspace_edit","expected_revision":self.state.revision,
                "edit":{"op":"tab","tab":tab,"layout":layout,"settings":null}}),
                TilingEdit::Expansion { tab, pane, expand: false })?;
        }
        match action {
            NewTab => self.request(json!({"type":"create","kind":"tab",
                "session":id.filter(|id| *id < pane_id::CHROMIUM_BASE)}))?,
            NewPaneLeft|NewPaneRight|NewPaneAbove|NewPaneBelow=>self.request(json!({"type":"create","kind":"pane","session":id,
                "before":matches!(action,NewPaneLeft|NewPaneAbove),"axis":if matches!(action,NewPaneAbove|NewPaneBelow){"v"}else{"h"}}))?,
            NextTab|PreviousTab=>if let Some(slot)=tab_families::step(&self.numbered_slots(),self.shown_slot(),action==NextTab){self.show_slot(slot,cx)?;},
            FocusLeft|FocusRight|FocusUp|FocusDown=>self.focus_direction(action.name().trim_start_matches("Focus").to_ascii_lowercase())?,
            CloseTab=>if let Some(tab)=self.tab {self.request_conditional_close(WorkspaceTarget::Tab(tab))?;cx.notify();},
            RenamePane=>if let Some(id)=self.pane{self.start_rename(WorkspaceTarget::Pane(id));},
            ClosePane=>if let Some(id)=id {self.request_conditional_close(WorkspaceTarget::Pane(id))?;cx.notify();},
            SendPrefix=>self.send_prefix()?,
            SendLiteral=>self.literal_navigation_key=true,
            TogglePrefix=>{self.prefix_trigger=None;self.prefix=!self.prefix;},
            ToggleDictation=>self.toggle_dictation(cx)?,
            SettleEffects=>{self.settle_typing_effects();cx.notify();},
            // Every effect hold of the focused terminal, whatever its scope.
            ReleaseEffectHolds=>if let Some(id)=id.filter(|id|*id<pane_id::CHROMIUM_BASE) {
                self.request(json!({"type":"rpc","session":id,"method":"effects.release","params":{}}))?},
            ShowAllTabs=>self.toggle_tab_menu(),
            CloseWindow=>self.request_close_window(cx),
            NewWindow => {
                // TerminalApplication.open_session_window: a window moving tabs,
                // or already opening one, opens none.
                if self.touch.enabled || !self.opens_session_window(cx) {
                    return Ok(());
                }
                let source = id.and_then(|pane| self.navigator_owner(pane));
                let mut create = json!({"type":"create","kind":"tab","session":source});
                self.apply_spawn_defaults(&mut create);
                if let Some(url) = self.remote_url.clone().filter(|_| self.connection.client.is_remote()) {
                    if self.messages.server_lost() {
                        return Ok(());
                    }
                    if url.starts_with("ssh://") {
                        anyhow::bail!("{}", self.label("Open another SSH window from Servers…"));
                    }
                    let generation = self.connection_generation;
                    let password = self.remote_password.clone();
                    let settings = self.window_settings();
                    // The temporary tab is made in, and moved out of, this session only.
                    let origin = self.workspace.clone();
                    let opening = self.begin_new_window(cx);
                    cx.spawn(async move |ui, cx| {
                        let outcome: Result<(String, String, graffitty_client_core::transport::ClientTransport)> = async {
                            // A cancelled sign-in must not leave a newly detached session behind.
                            let sign_url = url.clone();
                            let (auth, used_password) = cx
                                .background_spawn(async move {
                                    let pw = match password {
                                        Some(pw) => pw,
                                        None => crate::vault::entry(&sign_url)
                                            .and_then(|e| e.get_password())
                                            .unwrap_or_default(),
                                    };
                                    let stream = servers::saved_stream(&sign_url);
                                    let auth = servers::sign_in_streaming(&sign_url, &pw, stream)?;
                                    Ok::<_, anyhow::Error>((auth, pw))
                                })
                                .await?;
                            let link = match auth {
                                graffitty_client_core::transport::Authentication::Connected(link) => link,
                                graffitty_client_core::transport::Authentication::CodeRequired(pending) => {
                                    let (reply, verified) = async_channel::bounded(1);
                                    ui.update(cx, |ui, cx| {
                                        anyhow::ensure!(ui.connection_generation == generation, "Connection changed");
                                        ui.verify_pending_link(url.clone(), pending, reply, cx)
                                    })??;
                                    verified.recv().await.context("Window verification cancelled")?
                                }
                            };
                            let create_ticket = ui.update(cx, |ui, _| {
                                anyhow::ensure!(ui.connection_generation == generation, "Connection changed");
                                anyhow::ensure!(ui.workspace == origin, "Session changed");
                                ui.connection.client.request_async(create)
                            })??;
                            let created = Self::await_client_reply(&ui, generation, create_ticket, cx)
                                .await
                                .context("Timed out creating tab")??;
                            let tab = created["tab"].as_u64().context("Missing created tab")?;
                            let transfer_ticket = ui.update(cx, |ui, _| {
                                anyhow::ensure!(ui.connection_generation == generation, "Connection changed");
                                ui.connection.client.request_async(json!({"type":"session_transfer","tab":tab,"source":origin}))
                            })??;
                            let transferred = Self::await_client_reply(&ui, generation, transfer_ticket, cx)
                                .await
                                .context("Timed out transferring session")??;
                            let target = transferred["workspace"]
                                .as_str()
                                .context("Missing transferred session")?
                                .to_owned();
                            Ok((target, used_password, link))
                        }
                        .await;
                        let _ = cx.update(|cx| {
                            end_new_window(opening, cx);
                            let Some(source) = ui.upgrade() else { return };
                            if source.read(cx).connection_generation != generation { return; }
                            let opened = outcome.and_then(|(target, used_password, transport)| {
                                let connection = crate::commands::remote_connection(transport, &url)?;
                                let handle = open_desktop(connection, settings, None, None, false, cx)?;
                                handle.update(cx, |desktop, _, _| {
                                    desktop.remote_url = Some(url.clone());
                                    desktop.remote_password = Some(used_password);
                                    desktop.remote_initial_session = Some(target);
                                })?;
                                Ok(())
                            });
                            source.update(cx, |ui, cx| ui.result(opened, cx));
                        });
                    })
                    .detach();
                } else {
                    let descriptor = self.connection.descriptor.clone();
                    let workspace = self.workspace.clone();
                    let opening = self.begin_new_window(cx);
                    let task = cx.background_spawn(async move {
                        Self::create_window_session(&descriptor, workspace, create)
                    });
                    cx.spawn(async move |ui, cx| {
                        let target = task.await;
                        let _ = cx.update(|cx| {
                            end_new_window(opening, cx);
                            Self::open_session_window(ui, target, cx)
                        });
                    }).detach();
                }
            }
            NewChromium => self.create_chromium(None, None)?,
            // _toggle_fit_frame animates; the next frame starts it.
            FitToPane => if let Some(id) = id { self.fit_to_pane(id)?; },
            FitToMainView=>{
                self.fit_view(framing::FrameMode::Main)?;
                self.main_size.release_layout();
                self.main_size.request_claim(self.tab);
                self.fit_requested=true;
            },
            FitToAllPanes=>{self.fit_view(framing::FrameMode::All)?;self.fit_requested=true;},
            MainViewSizeFitToThisWindow => {
                if cx.has_global::<framing::FollowServer>() {
                    cx.remove_global::<framing::FollowServer>();
                    checkpoints::install(&cx.global::<language::Preference>().0, cx);
                }
                if let Err(error) = framing::save_main_view_size(true, cx) { self.messages.warn(error.to_string()); }
                self.main_size.request_claim(self.tab);
                let window = self.host_window.downcast::<Desktop>().expect("desktop window");
                cx.defer(move |cx| {
                    let _ = window.update(cx, |ui, window, cx| {
                        let result = ui.sync_main_size(window, cx);
                        ui.result(result, cx);
                    });
                });
                cx.refresh_windows();
            }
            MainViewSizeFollowServer => {
                if !cx.has_global::<framing::FollowServer>() {
                    cx.set_global(framing::FollowServer);
                    checkpoints::install(&cx.global::<language::Preference>().0, cx);
                }
                if let Err(error) = framing::save_main_view_size(false, cx) { self.messages.warn(error.to_string()); }
                self.main_size.stop_fitting();
                cx.refresh_windows();
            }
            Overview=>self.fit_view(framing::FrameMode::Overview)?,
            ExpandPaneToMainView => {
                if let Some(id) = id {
                    self.expand_pane(id)?;
                }
            }
            BalanceTileSizes | ResizePaneToFitMainView | ToggleTiling => {
                if action == ResizePaneToFitMainView && (self.geometry.is_some()
                    || self.pending_drop.is_some() || self.strip_drop.is_some() || self.session_drop.is_some()
                    || self.workspace_edit_pending() || self.pending_pane_focus.is_some() || id.is_none())
                {
                    return Ok(());
                }
                if let Some(tab) = self.tab {
                    let mut layout = self.state.layout.tabs[&tab].clone();
                    let area = self.state.tabs[&tab].area;
                    if action == BalanceTileSizes {
                        if !layout.enabled { return Ok(()) }
                        layout.tiles = layout.normalized_tiles();
                        if let Some(tiles) = &mut layout.tiles { tiles.balance(); }
                    } else if action == ToggleTiling {
                        if layout.enabled {
                            layout.cycle(&["floating".into()], area)?;
                        } else {
                            for pane in &mut layout.windows {
                                pane.graph_floating = false;
                            }
                            layout.enabled = true;
                            layout.tiles = layout.normalized_tiles();
                        }
                    } else if let Some(id) = id {
                        let key = pane_id::address(id);
                        if !layout.window(&key).is_some_and(|w| w.shown) { return Ok(()) }
                        layout.resize_to_fit_main(&key, area)?;
                    }
                    if let Some(ticket) = submit_tab_layout(action, &mut self.workspace_requests, || {
                        self.connection.client.request_async(json!({"type":"workspace_edit","expected_revision":self.state.revision,
                            "edit":{"op":"tab","tab":tab,"layout":layout,"settings":null}}))
                    })? {
                        self.requests.push((ticket, None));
                    }
                }
            }
            RenameSession | CloseSession => {
                if let Some(id) = self.workspace.strip_prefix('$').and_then(|s| s.parse().ok()) {
                    let target = WorkspaceTarget::Session(id);
                    if action == RenameSession {
                        self.start_rename(target);
                    } else {
                        self.prompt_close(target);
                    }
                    cx.notify();
                }
            }
            NewSession=>self.request(json!({"type":"session_new"}))?,
            LastSession=>if let Some(target)=remote_state::last_session(&self.sessions,&self.last_session,&self.workspace) {
                self.request(json!({"type":"session_switch","name":target}))?;
            },
            NextAgent | PreviousAgent => self.step_agent(action == NextAgent, cx)?,
            NextSession | PreviousSession => self.step_session(if action == NextSession { 1 } else { -1 }, cx)?,
            ToggleFiletree|ToggleFiletreeFocus=>self.toggle_filetree(action==ToggleFiletreeFocus)?,
            Notifications=>self.toggle_panel(4,cx),
            Info => self.show_about(cx),
            Servers=>self.show_servers(cx)?,
            SessionTransitionNone | SessionTransitionFlyAway | SessionTransitionFlyAwayAndIn => {
                if let Some((_, mode, _)) = session_transition::Mode::COMMANDS.iter().find(|(id, _, _)| *id == action) {
                    self.session_effect = *mode;
                    self.clear_session_flight();
                    self.remember_transition("session_switch", mode.name(), cx);
                }
            }
            TabTransitionNone | TabTransitionPushPull => {
                self.tab_effect = if action == TabTransitionNone { tab_transition::Mode::None } else { tab_transition::Mode::PushPull };
                if self.tab_effect == tab_transition::Mode::None { self.clear_departure(); }
                self.remember_transition("tab_switch", self.tab_effect.name(), cx);
            }
            RemoteAccessSettings=>self.show_remote_settings(cx)?,
            Messages => {
                self.messages.sync_shared(cx);
                self.messages.toggle();
                cx.notify();
            }
            StatusLine=>self.toggle_status_line(cx),
            PaneStatus=>self.toggle_panel(2,cx),
            HandGestures => self.toggle_hands(false, cx),
            ToggleGestureActions => self.toggle_hands(true, cx),
            ResourceMonitor=>self.toggle_panel(3,cx),
            Agents=>self.toggle_panel(0,cx),
            ToggleSidePanels=>self.toggle_docks(cx),
            Checkpoints=>self.open_checkpoints(cx),
            AllSessions=>self.toggle_panel(dock::SESSIONS, cx),
            IncreaseFontSize|DecreaseFontSize|ResetFontSize=>if let Some(target)=self.key_zoom.clone() {
                let direction = match action { IncreaseFontSize => 1, DecreaseFontSize => -1, _ => 0 };
                self.zoom(target, direction, cx);
            } else if let Some(browser) = id.filter(|id| *id >= pane_id::CHROMIUM_BASE) {
                let direction = match action { IncreaseFontSize => 1, DecreaseFontSize => -1, _ => 0 };
                self.browser_zoom(browser, direction, cx)?;
            } else if let Some(size)=id.and_then(|id|self.metadata.get(&id)).and_then(|m|m["font_size"].as_i64()) {
                self.request(json!({"type":"font_size","session":id,"size":match action {IncreaseFontSize=>font_step(size,true),DecreaseFontSize=>font_step(size,false),_=>self.default_size}}))?;
            },
            Copy => if let Some(id) = id {
                if id >= pane_id::CHROMIUM_BASE {
                    let key = Keystroke::parse(if cfg!(target_os = "macos") { "cmd-c" } else { "ctrl-c" })?;
                    for event in [input::KeyAction::Press, input::KeyAction::Release] {
                        if !self.chrome_key(id, &key, event, cx)? {
                            self.browser_page_key(id, &key, event, cx)?;
                        }
                    }
                    cx.notify();
                } else if let Some(m) = self.mirrors.get_mut(&id) && m.tools.active() {
                    // The shown match, as the tool's own copy key takes it.
                    let mut effect = m.with_tool_viewport(|tools, vt| {
                        let (_, effect) = tools.key(vt, &json!({ "key": "c", "action": "key_press", "modal_action": "copy" }))?;
                        tools.key(vt, &json!({ "key": "c", "action": "key_release" }))?;
                        Ok(effect)
                    })?;
                    effect.copy = effect.copy.filter(|text| !text.is_empty());
                    if effect.copy.is_some() {
                        self.tool_effect(effect, cx)?;
                    } else if let Some(m) = self.mirrors.get(&id) {
                        selection::copy(m, graffitty_client_config::config::CopyOnSelect::Clipboard, cx)?;
                    }
                } else if let Some(m) = self.mirrors.get(&id) {
                    selection::copy(m, graffitty_client_config::config::CopyOnSelect::Clipboard, cx)?;
                }
            },
            Paste => if let Some(id) = id {
                if id >= pane_id::CHROMIUM_BASE {
                    let key = Keystroke::parse(if cfg!(target_os = "macos") { "cmd-v" } else { "ctrl-v" })?;
                    for event in [input::KeyAction::Press, input::KeyAction::Release] {
                        if !self.chrome_key(id, &key, event, cx)? {
                            self.browser_page_key(id, &key, event, cx)?;
                        }
                    }
                    cx.notify();
                } else {
                    self.paste_clipboard(id, cx)?;
                }
            },
            Find|CopyMode|QuickSelect|CopyLastOutput|PreviousPrompt|NextPrompt|ScrollPageUp|ScrollPageDown|ScrollTop|ScrollBottom=>{
                let Some(id)=id else{return Ok(())};
                // A jump ends the fling coasting there, so it stays put (GE-10).
                if matches!(action,PreviousPrompt|NextPrompt|ScrollPageUp|ScrollPageDown|ScrollTop|ScrollBottom){self.end_scroll_motion(id);}
                if let Some(m)=self.mirrors.get_mut(&id){
                    let command=match action {Find=>"search",CopyMode=>"copy_mode",QuickSelect=>"quick_select",CopyLastOutput=>"copy_last_output",
                        PreviousPrompt=>"previous_prompt",NextPrompt=>"next_prompt",ScrollPageUp=>"scroll_page_up",ScrollPageDown=>"scroll_page_down",ScrollTop=>"scroll_top",_=>"scroll_bottom"};
                    let (effect, reset) = m.start_tool(command, "")?;
                    if reset {
                        self.apply_mirror_theme(id)?;
                    }
                    self.tool_effect(effect,cx)?;
                    self.refresh(id)?;
                }
            }
            a if a.name().starts_with("SelectTab")=>{
                let n=a.name().as_bytes().last().unwrap()-b'0';
                if let Some(slot)=numbered_tab(&self.numbered_slots(),n){self.show_slot(slot,cx)?;}
            }
            a if a.name().starts_with("SelectSession")=>{
                let n=a.name().as_bytes().last().unwrap()-b'0';
                if let Some(name)=remote_state::numbered_session(&self.sessions,n){self.request(json!({"type":"session_switch","name":name}))?;}
            }
            _=>{}
        }
        Ok(())
    }
    pub(crate) fn apply_mirror_theme(&mut self, id: u64) -> Result<()> {
        if let Some(mirror) = self.mirrors.get_mut(&id) {
            let theme = terminal::apply_theme(mirror, &self.settings.settings.terminal)?;
            if schedule_theme(&self.published_themes, &mut self.pending_themes, id, theme) {
            }
        }
        Ok(())
    }
    pub fn tool_effect(&mut self, e: tools::Effect, cx: &mut Context<Self>) -> Result<()> {
        if let Some(s) = e.copy {
            cx.write_to_clipboard(ClipboardItem::new_string(s));
        }
        if e.paste {
            self.perform(Action::Paste, cx)?;
        }
        Ok(())
    }
}

/// Tab shortcuts count from one in the strip's order. Nine selects the last tab.
fn numbered_tab<T: Copy>(tabs: &[T], number: u8) -> Option<T> {
    match number {
        1..=8 => tabs.get(usize::from(number - 1)),
        9 => tabs.last(),
        _ => None,
    }.copied()
}

#[cfg(test)]
mod numbered_tab_tests {
    use super::numbered_tab;

    #[test]
    fn nine_selects_the_last_tab_and_a_number_past_the_end_does_nothing() {
        let three = [7, 3, 5];
        assert_eq!([1, 2, 3].map(|n| numbered_tab(&three, n)), [Some(7), Some(3), Some(5)]);
        assert_eq!((4..=8).filter_map(|n| numbered_tab(&three, n)).count(), 0);
        assert_eq!(numbered_tab(&three, 9), Some(5));
        let twelve: Vec<u64> = (20..32).collect();
        assert_eq!(numbered_tab(&twelve, 8), Some(27));
        assert_eq!(numbered_tab(&twelve, 9), Some(31), "nine is the last tab, not the ninth");
        assert_eq!(numbered_tab::<u64>(&[], 1), None);
        assert_eq!(numbered_tab::<u64>(&[], 9), None);
    }
}

/// TerminalFontSizing: 10% steps, at least one point each, within 1..=72.
pub(super) fn font_step(size: i64, increase: bool) -> i64 {
    let scaled = if increase { size as f64 * 1.1 } else { size as f64 / 1.1 };
    let next = if increase { (size + 1).max(scaled.round() as i64) } else { (size - 1).min(scaled.round() as i64) };
    next.clamp(1, 72)
}

/// The terminal sequence/table action names mapped to shared actions.
fn terminal_sequence_action(action: &str) -> Option<Action> {
    use Action::*;
    Some(match action {
        "search" => Find,
        "quick_select" => QuickSelect,
        "copy_mode" => CopyMode,
        "copy_last_output" => CopyLastOutput,
        "copy" => Copy,
        "paste" => Paste,
        "previous_prompt" => PreviousPrompt,
        "next_prompt" => NextPrompt,
        "scroll_page_up" => ScrollPageUp,
        "scroll_page_down" => ScrollPageDown,
        "scroll_top" => ScrollTop,
        "scroll_bottom" => ScrollBottom,
        "increase_font_size" => IncreaseFontSize,
        "decrease_font_size" => DecreaseFontSize,
        "reset_font_size" => ResetFontSize,
        _ => return None,
    })
}

/// Scrollback and prompt-jump actions move the main screen's history.
fn scrolls_history(action: Action) -> bool {
    use Action::*;
    matches!(action, PreviousPrompt | NextPrompt | ScrollPageUp | ScrollPageDown | ScrollTop | ScrollBottom)
}

/// Whether a terminal shortcut runs instead of passing its key to the
/// program. Scrollback and prompt jumps always fall through on the alternate
/// screen, whatever their `when`, so full-screen programs keep
/// Shift+PageUp/Home/End. Otherwise the user's `when` decides.
fn shortcut_runs(action: Action, condition: Option<bindings::Condition>, prompt: bool, alt_screen: bool) -> bool {
    if alt_screen && scrolls_history(action) {
        return false;
    }
    match condition {
        Some(c) if c.state == bindings::TerminalState::AltScreen => alt_screen != c.negated,
        Some(c) => prompt != c.negated,
        None => true,
    }
}

#[cfg(test)]
mod shortcut_tests {
    #[test]
    fn prompt_jumps_yield_modified_arrows_during_a_command_and_resume_after_a_tui() {
        use super::{Action, Screen, shortcut_runs};
        use graffitty_client_config::bindings::Condition;
        use graffitty_client_core::input;
        let mut vt = graffitty_terminal_core::new_vt(80, 24, 100).unwrap();
        let prompt = b"\x1b]133;A\x07$ \x1b]133;B\x07";
        let command = b"pi\r\n\x1b]133;C\x07";
        let jumps = [
            (Action::PreviousPrompt, "ArrowUp", b"\x1b[1;2A"),
            (Action::NextPrompt, "ArrowDown", b"\x1b[1;2B"),
        ];
        let main_only = Condition::parse("!alt_screen").unwrap();
        vt.vt_write(prompt);
        for (action, _, _) in jumps {
            assert!(shortcut_runs(action, Some(Condition::PROMPT), vt.is_cursor_at_prompt().unwrap(), false));
        }
        vt.vt_write(command);
        vt.vt_write(b"inline TUI on the main screen\r\n");
        let alternate = vt.active_screen().unwrap() == Screen::Alternate;
        assert!(!alternate);
        for (action, key, bytes) in jumps {
            assert!(!shortcut_runs(action, Some(Condition::PROMPT), vt.is_cursor_at_prompt().unwrap(), alternate));
            let mut sent = Vec::new();
            for event in [input::KeyAction::Press, input::KeyAction::Release] {
                sent.extend(input::encode_action(&vt, key, false, false, true, false, event).unwrap());
            }
            assert_eq!(sent.as_slice(), bytes);
        }
        assert!(shortcut_runs(Action::Ignore, Some(main_only), false, alternate));
        vt.vt_write(b"\x1b[?1049h");
        assert!(!shortcut_runs(Action::Ignore, Some(main_only), false, vt.active_screen().unwrap() == Screen::Alternate));
        assert!(!input::encode(&vt, "F8", false, false, false, false).unwrap().is_empty());
        vt.vt_write(b"\x1b[?1049l\x1b]133;D;0\x07");
        vt.vt_write(prompt);
        let alternate = vt.active_screen().unwrap() == Screen::Alternate;
        assert!(shortcut_runs(Action::PreviousPrompt, Some(Condition::PROMPT), vt.is_cursor_at_prompt().unwrap(), alternate));
        vt.vt_write(command);
        assert!(!vt.is_cursor_at_prompt().unwrap());
        assert!(shortcut_runs(Action::PreviousPrompt, None, vt.is_cursor_at_prompt().unwrap(), alternate));
    }

    /// Scrollback keys always reach full-screen programs, even with an
    /// explicit `when = "alt_screen"`.
    #[test]
    fn scrollback_shortcuts_fall_through_on_the_alternate_screen() {
        use super::{Action, shortcut_runs};
        use graffitty_client_config::bindings::Condition;
        let alt = Condition::parse("alt_screen").unwrap();
        let not_alt = Condition::parse("!alt_screen").unwrap();
        for action in [
            Action::ScrollPageUp,
            Action::ScrollPageDown,
            Action::ScrollTop,
            Action::ScrollBottom,
            Action::PreviousPrompt,
            Action::NextPrompt,
        ] {
            assert!(shortcut_runs(action, None, false, false), "{action:?} scrolls the main screen");
            assert!(!shortcut_runs(action, None, false, true), "{action:?} passes through to the TUI");
            assert!(!shortcut_runs(action, Some(alt), false, true), "explicit alt_screen {action:?} still passes through");
            assert!(!shortcut_runs(action, Some(alt), false, false), "and does nothing on the main screen");
            assert!(!shortcut_runs(action, Some(not_alt), false, true));
            assert!(shortcut_runs(action, Some(not_alt), false, false));
        }
        // Default prompt jumps still need the prompt, and yield to TUIs.
        assert!(shortcut_runs(Action::PreviousPrompt, Some(Condition::PROMPT), true, false));
        assert!(!shortcut_runs(Action::NextPrompt, Some(Condition::PROMPT), false, false));
        assert!(!shortcut_runs(Action::PreviousPrompt, Some(Condition::PROMPT), true, true));
        let not_prompt = Condition::parse("!prompt").unwrap();
        assert!(shortcut_runs(Action::ScrollTop, Some(not_prompt), false, false));
        assert!(!shortcut_runs(Action::ScrollTop, Some(not_prompt), false, true));
        // Other actions' conditions are unchanged on the alternate screen.
        assert!(shortcut_runs(Action::Copy, Some(not_prompt), false, true));
        assert!(shortcut_runs(Action::Copy, Some(alt), false, true), "alt_screen still gates other actions");
        assert!(!shortcut_runs(Action::Copy, Some(alt), false, false));
        // Other terminal actions keep working on the alternate screen.
        for action in [Action::Copy, Action::Find, Action::QuickSelect, Action::SendText] {
            assert!(shortcut_runs(action, None, false, true), "{action:?}");
        }
    }

    #[test]
    fn holding_the_dictation_shortcut_does_not_toggle_again() {
        assert!(!super::is_repeatable(super::Action::ToggleDictation));
    }

    /// The macOS backslash key after Ctrl+A splits right with ABC, Korean
    /// (`₩`) and German Option+Shift+7 input (IN-06, IN-10).
    #[test]
    fn the_backslash_key_after_the_prefix_splits_right_on_every_mac_layout() {
        use super::{Action, Shortcut, prefixed_chord};
        use graffitty_client_config::bindings::Platform;
        use graffitty_client_config::config::resolve_documents;
        use gpui::{Keystroke, Modifiers};

        let bindings = resolve_documents(vec![], Platform::Macos).unwrap().bindings;
        let stroke = |key: &str, key_char: &str, modifiers: Modifiers| Keystroke {
            modifiers,
            key: key.into(),
            key_char: Some(key_char.into()),
        };
        let after_prefix = |k: &Keystroke| bindings.action_for(&Shortcut { prefix: true, chord: prefixed_chord(&bindings, k) });
        let option = Modifiers { alt: true, ..Default::default() };

        assert_eq!(after_prefix(&stroke("\\", "\\", Modifiers::default())), Some(Action::NewPaneRight));
        assert_eq!(after_prefix(&stroke("\\", "₩", Modifiers::default())), Some(Action::NewPaneRight));
        assert_eq!(after_prefix(&stroke("₩", "₩", Modifiers::default())), Some(Action::NewPaneRight));
        assert_eq!(after_prefix(&stroke("/", "\\", option)), Some(Action::NewPaneRight));
        assert_eq!(after_prefix(&stroke("|", "|", Modifiers::default())), Some(Action::NewPaneLeft));
        // A key that types no split punctuation keeps its own chord.
        assert_eq!(after_prefix(&stroke("/", "/", Modifiers::default())), None);
    }

    /// IN-06: with Korean 2-Set input, a letter after Ctrl+A runs the same
    /// prefixed action as with ABC. The jamo the key would compose never
    /// replaces the physical key or reads as split punctuation.
    #[test]
    fn korean_two_set_letters_after_the_prefix_match_abc() {
        use super::{Shortcut, prefixed_chord};
        use graffitty_client_config::bindings::Platform;
        use graffitty_client_config::config::resolve_documents;
        use gpui::{Keystroke, Modifiers};

        let bindings = resolve_documents(vec![], Platform::Macos).unwrap().bindings;
        let after_prefix = |key: &str, key_char: &str| {
            let k = Keystroke { modifiers: Modifiers::default(), key: key.into(), key_char: Some(key_char.into()) };
            bindings.action_for(&Shortcut { prefix: true, chord: prefixed_chord(&bindings, &k) })
        };
        let two_set = [
            ("q", "ㅂ"), ("w", "ㅈ"), ("e", "ㄷ"), ("r", "ㄱ"), ("t", "ㅅ"), ("y", "ㅛ"), ("u", "ㅕ"),
            ("i", "ㅑ"), ("o", "ㅐ"), ("p", "ㅔ"), ("a", "ㅁ"), ("s", "ㄴ"), ("d", "ㅇ"), ("f", "ㄹ"),
            ("g", "ㅎ"), ("h", "ㅗ"), ("j", "ㅓ"), ("k", "ㅏ"), ("l", "ㅣ"), ("z", "ㅋ"), ("x", "ㅌ"),
            ("c", "ㅊ"), ("v", "ㅍ"), ("b", "ㅠ"), ("n", "ㅜ"), ("m", "ㅡ"),
        ];
        let mut bound = 0;
        for (key, jamo) in two_set {
            let abc = after_prefix(key, key);
            assert_eq!(after_prefix(key, jamo), abc, "Prefix+{key} typed as {jamo}");
            bound += usize::from(abc.is_some());
        }
        assert_eq!(after_prefix("c", "ㅊ"), Some(super::Action::NewTab));
        assert!(bound >= 5, "the default prefix table binds letters ({bound})");
    }

    /// IN-10: an explicit `Prefix+Alt+…` binding beats the punctuation it types.
    #[test]
    fn an_explicit_prefixed_modifier_binding_beats_split_punctuation() {
        use super::{Action, Chord, Shortcut, prefixed_chord};
        use graffitty_client_config::bindings::{Modifiers as Keys, Platform};
        use graffitty_client_config::config::resolve_documents;
        use gpui::{Keystroke, Modifiers};

        let mut bindings = resolve_documents(vec![], Platform::Macos).unwrap().bindings;
        let option_minus = Chord { key: "Minus".into(), modifiers: Keys { alt: true, ..Default::default() } };
        bindings.actions.insert(Action::NewTab, vec![Shortcut { prefix: true, chord: option_minus }]);
        // A layout whose Option+- types a backslash.
        let k = Keystroke {
            modifiers: Modifiers { alt: true, ..Default::default() },
            key: "-".into(),
            key_char: Some("\\".into()),
        };
        let chord = prefixed_chord(&bindings, &k);
        assert_eq!(bindings.action_for(&Shortcut { prefix: true, chord }), Some(Action::NewTab));
    }

    #[test]
    fn terminal_key_bindings_compile_leader_sequences_tables_and_modals() {
        use super::{key_binding_chord, key_chord, terminal_key_bindings_for, terminal_sequence_action};
        use graffitty_client_config::{
            bindings::{Action, Platform},
            config::{Dirs, parse, resolve_documents},
        };
        use graffitty_client_core::key_bindings::Decision;
        use gpui::{Keystroke, Modifiers};
        use std::path::Path;

        let table = parse(
            r#"
            [terminal]
            leader = "Space"
            sequence_timeout_ms = 750
            key_sequences = [
              { keys = ["G", "G"], action = "increase_font_size" },
              { keys = ["Leader", "F"], action = "decrease_font_size" },
              { keys = ["Leader", "S"], action = "search" },
              { keys = ["Leader", "T"], action = "activate_key_table:font" },
            ]
            [terminal.key_tables.font]
            one_shot = true
            timeout_ms = 500
            bindings = [{ key = "R", action = "reset_font_size" }]
            [terminal.modal_key_bindings]
            search = [{ key = "Ctrl+J", action = "next" }]
            copy_mode = [{ key = "Ctrl+J", action = "down" }]
            quick_select = [{ key = "Q", action = "cancel" }]
            "#,
            Path::new("/cfg/client.toml"),
            &Dirs::default(),
        )
        .unwrap();
        let resolved = resolve_documents(vec![table], Platform::Macos).unwrap();
        let mut kb = terminal_key_bindings_for(&resolved, Platform::Macos);
        let stroke = |key: &str, modifiers: Modifiers| {
            key_binding_chord(&key_chord(&Keystroke {
                modifiers,
                key: key.into(),
                key_char: None,
            }))
        };
        let plain = Modifiers::default();
        let ctrl = Modifiers { control: true, ..plain };
        let cmd = Modifiers { platform: true, ..plain };

        for (prefix, final_key, action) in [
            ("g", "g", Action::IncreaseFontSize),
            ("space", "f", Action::DecreaseFontSize),
            ("space", "s", Action::Find),
        ] {
            assert_eq!(kb.press(&stroke(prefix, plain), prefix, false, Some(1)), Decision::Consume);
            assert!(kb.release(prefix));
            let Decision::Action(name) = kb.press(&stroke(final_key, plain), final_key, false, Some(1)) else {
                panic!("sequence {prefix} {final_key} did not dispatch");
            };
            assert_eq!(terminal_sequence_action(&name), Some(action));
            assert!(kb.release(final_key));
            assert!(!kb.pending());
        }

        assert_eq!(kb.press(&stroke("space", plain), "space", false, Some(1)), Decision::Consume);
        assert!(kb.release("space"));
        assert_eq!(kb.press(&stroke("t", plain), "t", false, Some(1)), Decision::Action("activate_key_table:font".into()));
        assert!(kb.action("activate_key_table:font", Some(1)));
        assert!(kb.release("t"));
        assert_eq!(kb.press(&stroke("r", plain), "r", false, Some(1)), Decision::Action("reset_font_size".into()));
        assert_eq!(terminal_sequence_action("reset_font_size"), Some(Action::ResetFontSize));
        assert_eq!(kb.press(&stroke("r", plain), "r", true, Some(1)), Decision::Consume);
        assert!(kb.release("r"));
        assert_eq!(kb.press(&stroke("r", plain), "r", false, Some(1)), Decision::Pass);
        assert!(!kb.release("r"));

        assert_eq!(kb.modal_action("search", &stroke("j", ctrl)), Some("next"));
        assert_eq!(kb.modal_action("copy_mode", &stroke("j", ctrl)), Some("down"));
        assert_eq!(kb.modal_action("copy_mode", &stroke("c", cmd)), Some("unbound"));
        assert_eq!(kb.modal_action("quick_select", &stroke("q", plain)), Some("cancel"));
        assert_eq!(kb.modal_action("quick_select", &stroke("escape", plain)), Some("unbound"));
        assert_eq!(stroke("/", plain).key, "Slash");
    }

    #[test]
    fn terminal_key_context_yields_to_modal_tools_and_pending_key_tables() {
        use super::{key_binding_chord, key_chord, terminal_key_bindings_for, terminal_key_context_active};
        use graffitty_client_config::{
            bindings::Platform,
            config::{Dirs, parse, resolve_documents},
        };
        use graffitty_client_core::key_bindings::Decision;
        use gpui::{Keystroke, Modifiers};
        use std::path::Path;

        assert!(terminal_key_context_active(true, false, false, false, false));
        assert!(!terminal_key_context_active(false, false, false, false, false));
        assert!(!terminal_key_context_active(true, true, false, false, false));
        assert!(!terminal_key_context_active(true, false, true, false, false));
        assert!(!terminal_key_context_active(true, false, false, true, false));
        assert!(!terminal_key_context_active(true, false, false, false, true));

        let table = parse(
            r#"
            [terminal]
            leader = "Space"
            key_sequences = [
              { keys = ["Leader", "N"], action = "activate_key_table:nav" },
            ]
            [terminal.key_tables.nav]
            one_shot = false
            sequences = [
              { keys = ["Leader", "F"], action = "search" },
            ]
            "#,
            Path::new("/cfg/client.toml"),
            &Dirs::default(),
        )
        .unwrap();
        let resolved = resolve_documents(vec![table], Platform::Macos).unwrap();
        let mut kb = terminal_key_bindings_for(&resolved, Platform::Macos);
        let plain_key = |key: &str| {
            key_binding_chord(&key_chord(&Keystroke {
                modifiers: Modifiers::default(),
                key: key.into(),
                key_char: None,
            }))
        };

        assert!(terminal_key_context_active(true, false, kb.pending(), false, false));
        assert_eq!(kb.press(&plain_key("space"), "space", false, Some(1)), Decision::Consume);
        assert!(!terminal_key_context_active(true, false, kb.pending(), false, false));
        assert_eq!(
            kb.press(&plain_key("n"), "n", false, Some(1)),
            Decision::Action("activate_key_table:nav".into())
        );
        assert!(kb.action("activate_key_table:nav", Some(1)));
        assert!(!terminal_key_context_active(true, false, kb.pending(), false, false));
        assert_eq!(kb.press(&plain_key("space"), "space", false, Some(1)), Decision::Consume);
        assert_eq!(
            kb.press(&plain_key("f"), "f", false, Some(1)),
            Decision::Action("search".into())
        );

        let base = super::TerminalKeyOverlays::default();
        assert!(terminal_key_context_active(true, false, false, false, base.any()));
        for (name, overlays) in [
            ("dictation", super::TerminalKeyOverlays { dictation: true, ..base }),
            ("inline_history", super::TerminalKeyOverlays { inline_history: true, ..base }),
            ("graph", super::TerminalKeyOverlays { graph: true, ..base }),
            ("popup_menu", super::TerminalKeyOverlays { popup_menu: true, ..base }),
            ("empty_session_failed", super::TerminalKeyOverlays { empty_session_failed: true, ..base }),
            ("editor", super::TerminalKeyOverlays { editor: true, ..base }),
            ("palette", super::TerminalKeyOverlays { palette: true, ..base }),
            ("tab_menu", super::TerminalKeyOverlays { tab_menu: true, ..base }),
            ("close", super::TerminalKeyOverlays { close: true, ..base }),
            ("checkpoint", super::TerminalKeyOverlays { checkpoint: true, ..base }),
            ("clipboard_consent", super::TerminalKeyOverlays { clipboard_consent: true, ..base }),
            ("text_dialog", super::TerminalKeyOverlays { text_dialog: true, ..base }),
            ("mod_dialog", super::TerminalKeyOverlays { mod_dialog: true, ..base }),
        ] {
            assert!(!terminal_key_context_active(true, false, false, false, overlays.any()), "{name}");
        }

        let popups = super::PopupMenuOverlays::default();
        assert!(terminal_key_context_active(
            true,
            false,
            false,
            false,
            super::TerminalKeyOverlays { popup_menu: popups.any(), ..base }.any(),
        ));
        for (name, menus) in [
            ("touch_menu", super::PopupMenuOverlays { touch_menu: true, ..popups }),
            ("title_context", super::PopupMenuOverlays { title_context: true, ..popups }),
            ("empty_context", super::PopupMenuOverlays { empty_context: true, ..popups }),
            ("text_menu", super::PopupMenuOverlays { text_menu: true, ..popups }),
            ("link_menu", super::PopupMenuOverlays { link_menu: true, ..popups }),
            ("browser_menu", super::PopupMenuOverlays { browser_menu: true, ..popups }),
            ("browser_toolbar_menu", super::PopupMenuOverlays { browser_toolbar_menu: true, ..popups }),
        ] {
            let overlays = super::TerminalKeyOverlays { popup_menu: menus.any(), ..base };
            assert!(!terminal_key_context_active(true, false, false, false, overlays.any()), "{name}");
        }
    }

    #[test]
    fn modal_tools_yield_direct_terminal_shortcuts_only() {
        use super::{Action, modal_tool_yields_shortcut};

        for &action in Action::ALL {
            assert_eq!(
                modal_tool_yields_shortcut(false, true, action),
                action.is_terminal(),
                "direct {action:?} during an active modal tool"
            );
            assert!(
                !modal_tool_yields_shortcut(true, true, action),
                "prefixed {action:?} stays with workspace prefix handling"
            );
            assert!(
                !modal_tool_yields_shortcut(false, false, action),
                "{action:?} runs normally outside modal tools"
            );
        }
        for action in [
            Action::Paste,
            Action::SendText,
            Action::Copy,
            Action::Find,
            Action::CopyMode,
            Action::QuickSelect,
            Action::CopyLastOutput,
            Action::PreviousPrompt,
            Action::NextPrompt,
            Action::ScrollPageUp,
            Action::ScrollPageDown,
            Action::ScrollTop,
            Action::ScrollBottom,
            Action::IncreaseFontSize,
            Action::DecreaseFontSize,
            Action::ResetFontSize,
            Action::Ignore,
        ] {
            assert!(modal_tool_yields_shortcut(false, true, action), "{action:?}");
        }
        for action in [
            Action::NewTab,
            Action::ClosePane,
            Action::ToggleSidePanels,
            Action::FitToPane,
            Action::NextTab,
        ] {
            assert!(!modal_tool_yields_shortcut(false, true, action), "{action:?}");
        }
    }

    #[test]
    fn only_shortcuts_from_the_configuration_beat_the_browsers_own() {
        use super::{Shortcut, bindings::Action, is_configured};
        let platform = graffitty_client_config::bindings::Platform::from_name(std::env::consts::OS).unwrap();
        let key = |text: &str| Shortcut::parse(text, platform).unwrap();
        assert!(!is_configured(&key("CmdOrCtrlShift+T"), Action::NewTab));
        assert!(is_configured(&key("CmdOrCtrl+R"), Action::NewTab));
        assert!(is_configured(&key("CmdOrCtrlShift+T"), Action::NewWindow));
        for (text, shared) in [("CmdOrCtrl+T", true), ("CmdOrCtrl+Shift+T", false), ("CmdOrCtrl+Shift+W", false),
            ("CmdOrCtrl+B", false), ("CmdOrCtrl+A", true), ("CmdOrCtrl+Shift+Z", true), ("Tab", true)] {
            assert_eq!(super::browser_shares(&key(text).chord), shared, "{text}");
        }
    }

    #[test]
    fn terminal_only_actions_pass_through_on_chromium_panes() {
        use super::{Action, Shortcut, action_applicable_for_pane, key_chord};
        use graffitty_client_config::bindings::Platform;
        use graffitty_client_config::config::resolve_documents;
        use gpui::{Keystroke, Modifiers};

        for &action in Action::ALL {
            assert!(action_applicable_for_pane(action, true), "terminal pane runs {action:?}");
            let terminal_only = action.is_terminal()
                && !matches!(
                    action,
                    Action::IncreaseFontSize | Action::DecreaseFontSize | Action::ResetFontSize
                );
            assert_eq!(
                action_applicable_for_pane(action, false),
                !terminal_only,
                "non-terminal pane applicability for {action:?}"
            );
        }

        let ctrl_shift = Modifiers { control: true, shift: true, ..Default::default() };
        for platform in [Platform::Linux, Platform::Windows] {
            let bindings = resolve_documents(vec![], platform).unwrap().bindings;
            for (key, expected) in [("c", Action::Copy), ("v", Action::Paste), ("f", Action::Find)] {
                let stroke = Keystroke {
                    modifiers: ctrl_shift,
                    key: key.into(),
                    key_char: None,
                };
                let shortcut = Shortcut { prefix: false, chord: key_chord(&stroke) };
                let action = bindings.action_for(&shortcut);
                assert_eq!(action, Some(expected), "{platform:?} Ctrl+Shift+{key}");
                assert!(
                    !action_applicable_for_pane(expected, false),
                    "{platform:?} Ctrl+Shift+{key} must reach the Chromium page intact"
                );
            }
        }
    }

    #[test]
    fn show_all_tabs_remapping_uses_public_action_without_hardcoded_v() {
        // Remapping ShowAllTabs from Prefix+V to Prefix+G routes Ctrl+A G to
        // ShowAllTabs and unbinds Ctrl+A V across platforms.
        use super::{Action, Shortcut, prefixed_chord};
        use graffitty_client_config::{
            bindings::Platform,
            config::{Dirs, parse, resolve_documents},
        };
        use gpui::{Keystroke, Modifiers};
        use std::path::Path;

        let stroke = |k: &str| Keystroke {
            modifiers: Modifiers::default(),
            key: k.into(),
            key_char: Some(k.into()),
        };

        for platform in [Platform::Macos, Platform::Linux, Platform::Windows] {
            let defaults = resolve_documents(vec![], platform).unwrap().bindings;
            let default_v = Shortcut { prefix: true, chord: prefixed_chord(&defaults, &stroke("v")) };
            let default_g = Shortcut { prefix: true, chord: prefixed_chord(&defaults, &stroke("g")) };
            assert_eq!(defaults.action_for(&default_v), Some(Action::ShowAllTabs), "{platform:?} default Prefix+V");
            assert_eq!(defaults.action_for(&default_g), None, "{platform:?} default Prefix+G");

            let doc = parse(
                "[bindings]\nShowAllTabs = 'Prefix+G'\n",
                Path::new("/cfg/client.toml"),
                &Dirs::default(),
            )
            .unwrap();
            let remapped = resolve_documents(vec![doc], platform).unwrap().bindings;
            let remapped_v = Shortcut { prefix: true, chord: prefixed_chord(&remapped, &stroke("v")) };
            let remapped_g = Shortcut { prefix: true, chord: prefixed_chord(&remapped, &stroke("g")) };
            assert_eq!(remapped.action_for(&remapped_g), Some(Action::ShowAllTabs), "{platform:?} remapped Prefix+G");
            assert_eq!(remapped.action_for(&remapped_v), None, "{platform:?} old Prefix+V unbound");
        }
    }

    #[test]
    fn mac_font_shortcuts_repeat_increase_and_decrease_but_not_reset() {
        use super::{Action, Shortcut, is_repeatable, key_chord};
        use graffitty_client_config::{bindings::Platform, config::resolve_documents};
        use gpui::{Keystroke, Modifiers};

        let bindings = resolve_documents(vec![], Platform::Macos).unwrap().bindings;
        for (key, expected, repeat) in [
            ("=", Action::IncreaseFontSize, true),
            ("-", Action::DecreaseFontSize, true),
            ("0", Action::ResetFontSize, false),
        ] {
            let stroke = Keystroke {
                modifiers: Modifiers { platform: true, ..Default::default() },
                key: key.into(),
                key_char: None,
            };
            let shortcut = Shortcut { prefix: false, chord: key_chord(&stroke) };
            let action = bindings.action_for(&shortcut).expect("default font shortcut");
            assert_eq!(action, expected, "Cmd+{key}");
            assert_eq!(is_repeatable(action), repeat, "Cmd+{key}");
        }
    }

    #[test]
    fn mac_close_keystrokes_resolve_pane_tab_and_window_without_repeating() {
        use super::{Action, Shortcut, action_applicable_for_pane, is_repeatable, key_chord, modal_tool_yields_shortcut};
        use graffitty_client_config::{bindings::Platform, config::resolve_documents};
        use gpui::{Keystroke, Modifiers};

        let bindings = resolve_documents(vec![], Platform::Macos).unwrap().bindings;
        let base = Modifiers { platform: true, ..Default::default() };
        for (modifiers, expected) in [
            (base, Action::ClosePane),
            (Modifiers { alt: true, ..base }, Action::CloseTab),
            (Modifiers { shift: true, ..base }, Action::CloseWindow),
        ] {
            let stroke = Keystroke {
                modifiers,
                key: "w".into(),
                key_char: None,
            };
            let shortcut = Shortcut { prefix: false, chord: key_chord(&stroke) };
            assert_eq!(bindings.action_for(&shortcut), Some(expected));
            assert!(!is_repeatable(expected), "{expected:?} must not repeat while held");
            assert!(!modal_tool_yields_shortcut(false, true, expected), "{expected:?} stays workspace-owned");
            assert!(action_applicable_for_pane(expected, true), "{expected:?} applies to terminal panes");
            assert!(action_applicable_for_pane(expected, false), "{expected:?} applies to Chromium panes");
        }
    }

    #[test]
    fn filetree_prefix_shortcuts_and_bare_prefix_key_apply_to_terminal_and_chromium_panes() {
        // Prefix+Tab closes filetree even while Chromium is focused, Prefix+Backspace reopens
        // with focus, and bare Prefix+a matches the prefix key so WorkspacePrefix forwards
        // Ctrl+A (Select All) to Chromium.
        use super::{Action, Shortcut, action_applicable_for_pane, key_chord, prefixed_chord};
        use graffitty_client_config::{
            bindings::{Modifiers as Keys, Platform},
            config::resolve_documents,
        };
        use gpui::{Keystroke, Modifiers};

        let plain = |key: &str| Keystroke {
            modifiers: Modifiers::default(),
            key: key.into(),
            key_char: None,
        };
        for platform in [Platform::Macos, Platform::Linux, Platform::Windows] {
            let bindings = resolve_documents(vec![], platform).unwrap().bindings;
            for (key, expected) in [
                ("tab", Action::ToggleFiletree),
                ("backspace", Action::ToggleFiletreeFocus),
            ] {
                let chord = prefixed_chord(&bindings, &plain(key));
                let shortcut = Shortcut { prefix: true, chord };
                assert_eq!(bindings.action_for(&shortcut), Some(expected), "{platform:?} Prefix+{key}");
                assert!(action_applicable_for_pane(expected, true), "{platform:?} {expected:?} on terminal");
                assert!(action_applicable_for_pane(expected, false), "{platform:?} {expected:?} on Chromium");
            }
            // Bare `a` after Ctrl+A matches `bindings.prefix.key` with empty modifiers,
            // triggering `send_prefix()` (Select All on Chromium).
            let bare_a = key_chord(&Keystroke {
                modifiers: Modifiers::default(),
                key: "a".into(),
                key_char: Some("a".into()),
            });
            assert_eq!(bare_a.modifiers, Keys::default());
            assert_eq!(bare_a.key, bindings.prefix.key, "{platform:?} bare prefix key");
            let send_prefix_shortcut = Shortcut { prefix: true, chord: bare_a };
            assert_eq!(
                bindings.action_for(&send_prefix_shortcut),
                Some(Action::SendPrefix),
                "{platform:?} Prefix+A resolves to SendPrefix"
            );
            assert!(action_applicable_for_pane(Action::SendPrefix, false));
        }
    }

    #[test]
    fn pane_title_menu_actions_resolve_configured_shortcuts_and_remappings() {
        use super::{Action, shortcut_text};
        use graffitty_client_config::{
            bindings::Platform,
            config::{Dirs, parse, resolve_documents},
        };
        use std::path::Path;

        for platform in [Platform::Macos, Platform::Linux, Platform::Windows, Platform::Android] {
            let defaults = resolve_documents(vec![], platform).unwrap().bindings;
            for action in [
                Action::ResizePaneToFitMainView,
                Action::NewPaneLeft,
                Action::NewPaneRight,
                Action::NewPaneAbove,
                Action::NewPaneBelow,
                Action::ToggleFiletree,
                Action::ClosePane,
            ] {
                assert!(
                    !shortcut_text(&defaults, action).is_empty(),
                    "{platform:?} default binding for {action:?}"
                );
            }
            // Filetree uses its actual prefix command binding; BalanceTileSizes has no default
            // so the tiled menu row falls back to ResizePaneToFitMainView's hint.
            assert!(shortcut_text(&defaults, Action::ToggleFiletree).contains(", "));
            assert!(shortcut_text(&defaults, Action::BalanceTileSizes).is_empty());

            let close = shortcut_text(&defaults, Action::ClosePane);
            assert!(close.ends_with('W'), "{platform:?} ClosePane hint: {close}");
            if !platform.is_apple() {
                assert!(
                    !close.contains('⌘') && !close.contains("Super") && !close.contains("Win"),
                    "{platform:?} ClosePane must not hardcode Meta/Cmd: {close}"
                );
            }
        }

        let mac = resolve_documents(vec![], Platform::Macos).unwrap().bindings;
        let android = resolve_documents(vec![], Platform::Android).unwrap().bindings;
        assert_ne!(
            shortcut_text(&mac, Action::ClosePane),
            shortcut_text(&android, Action::ClosePane),
            "Apple Cmd+W and Android Ctrl+Shift+W stay distinct"
        );

        let custom = parse(
            r#"
            [bindings]
            RenamePane = 'Prefix+M'
            BalanceTileSizes = 'Prefix+Z'
            ToggleFiletree = 'Prefix+F'
            NewChromium = 'Prefix+B'
            PaneStatus = 'Prefix+S'
            ClosePane = 'Ctrl+Shift+Q'
            "#,
            Path::new("/cfg/client.toml"),
            &Dirs::default(),
        )
        .unwrap();
        let resolved = resolve_documents(vec![custom], Platform::Linux).unwrap().bindings;
        for (action, suffix, prefixed) in [
            (Action::RenamePane, "M", true),
            (Action::BalanceTileSizes, "Z", true),
            (Action::ToggleFiletree, "F", true),
            (Action::NewChromium, "B", true),
            (Action::PaneStatus, "S", true),
            (Action::ClosePane, "Q", false),
        ] {
            let hint = shortcut_text(&resolved, action);
            assert!(hint.ends_with(suffix), "{action:?} remapped hint: {hint}");
            assert_eq!(hint.contains(", "), prefixed, "{action:?} prefix formatting: {hint}");
        }
    }

    #[test]
    fn tab_and_session_step_keystrokes_resolve_without_repeating_and_plain_digits_pass_through() {
        use super::{Action, Shortcut, action_applicable_for_pane, is_repeatable, key_chord, modal_tool_yields_shortcut};
        use graffitty_client_config::{bindings::Platform, config::resolve_documents};
        use gpui::{Keystroke, Modifiers};

        for platform in [Platform::Macos, Platform::Linux, Platform::Windows] {
            let bindings = resolve_documents(vec![], platform).unwrap().bindings;
            let app = if platform.is_apple() {
                Modifiers { platform: true, ..Default::default() }
            } else {
                Modifiers { control: true, shift: true, ..Default::default() }
            };
            for digit in 1..=9 {
                let expected = Action::from_name(&format!("SelectTab{digit}")).unwrap();
                let modified = Keystroke {
                    modifiers: app,
                    key: digit.to_string(),
                    key_char: None,
                };
                assert_eq!(
                    bindings.action_for(&Shortcut { prefix: false, chord: key_chord(&modified) }),
                    Some(expected),
                    "{platform:?} modified digit {digit}"
                );
                let plain = Keystroke {
                    modifiers: Modifiers::default(),
                    key: digit.to_string(),
                    key_char: Some(digit.to_string()),
                };
                assert_eq!(
                    bindings.action_for(&Shortcut { prefix: false, chord: key_chord(&plain) }),
                    None,
                    "{platform:?} plain digit {digit} belongs to the terminal"
                );
                assert!(!is_repeatable(expected), "{expected:?} must not repeat while held");
                assert!(action_applicable_for_pane(expected, true));
                assert!(action_applicable_for_pane(expected, false));
                assert!(!modal_tool_yields_shortcut(false, true, expected));
            }
            for (key, expected) in [("[", Action::PreviousSession), ("]", Action::NextSession)] {
                let stroke = Keystroke {
                    modifiers: Modifiers { alt: true, ..app },
                    key: key.into(),
                    key_char: None,
                };
                assert_eq!(
                    bindings.action_for(&Shortcut { prefix: false, chord: key_chord(&stroke) }),
                    Some(expected),
                    "{platform:?} {expected:?}"
                );
                assert!(!is_repeatable(expected), "{expected:?} must not repeat while held");
                assert!(action_applicable_for_pane(expected, true));
                assert!(action_applicable_for_pane(expected, false));
                assert!(!modal_tool_yields_shortcut(false, true, expected));
            }
        }
    }

    #[test]
    fn fit_pane_and_main_view_keystrokes_stay_distinct_across_platforms() {
        use super::{Action, Shortcut, key_chord};
        use graffitty_client_config::{bindings::Platform, config::resolve_documents};
        use gpui::{Keystroke, Modifiers};

        for platform in [Platform::Macos, Platform::Linux, Platform::Windows] {
            let bindings = resolve_documents(vec![], platform).unwrap().bindings;
            let app = if platform.is_apple() {
                Modifiers { platform: true, ..Default::default() }
            } else {
                Modifiers { control: true, shift: true, ..Default::default() }
            };
            let fit_pane = Keystroke {
                modifiers: app,
                key: "enter".into(),
                key_char: None,
            };
            let fit_main = Keystroke {
                modifiers: Modifiers { alt: true, ..app },
                key: "enter".into(),
                key_char: None,
            };
            assert_eq!(
                bindings.action_for(&Shortcut { prefix: false, chord: key_chord(&fit_pane) }),
                Some(Action::FitToPane),
                "{platform:?} FitToPane"
            );
            assert_eq!(
                bindings.action_for(&Shortcut { prefix: false, chord: key_chord(&fit_main) }),
                Some(Action::FitToMainView),
                "{platform:?} FitToMainView"
            );
        }
    }

    #[test]
    fn key_labels_format_platform_modifiers_named_keys_and_literal_punctuation() {
        use super::{Shortcut, key_label};
        use graffitty_client_config::bindings::Platform;

        let chord = |spec: &str, platform: Platform| Shortcut::parse(spec, platform).unwrap().chord;

        #[cfg(any(target_os = "macos", target_os = "ios"))]
        {
            assert_eq!(key_label(&chord("Shift+Cmd+T", Platform::Macos)), "⇧⌘T");
            assert_eq!(key_label(&chord("Ctrl+Alt+Shift+Cmd+X", Platform::Macos)), "⌃⌥⇧⌘X");
            assert_eq!(key_label(&chord("Cmd+Enter", Platform::Macos)), "⌘↩");
            assert_eq!(key_label(&chord("Shift+Backslash", Platform::Macos)), "⇧\\");
            assert_eq!(key_label(&chord("Ctrl+Shift+T", Platform::Macos)), "⌃⇧T");
            assert_eq!(key_label(&chord("Ctrl+Equal", Platform::Macos)), "⌃=");
            for (spec, expected) in [
                ("Escape", "⎋"),
                ("Tab", "⇥"),
                ("Backspace", "⌫"),
                ("Delete", "⌦"),
                ("Left", "←"),
                ("Right", "→"),
                ("Up", "↑"),
                ("Down", "↓"),
                ("Home", "↖"),
                ("End", "↘"),
                ("PageUp", "⇞"),
                ("PageDown", "⇟"),
            ] {
                assert_eq!(key_label(&chord(spec, Platform::Macos)), expected, "{spec}");
            }
        }

        #[cfg(not(any(target_os = "macos", target_os = "ios")))]
        {
            assert_eq!(key_label(&chord("Ctrl+Shift+T", Platform::Linux)), "Ctrl+Shift+T");
            assert_eq!(key_label(&chord("Ctrl+Equal", Platform::Linux)), "Ctrl+=");
            assert_eq!(key_label(&chord("Shift+Backslash", Platform::Linux)), "Shift+\\");
            assert_eq!(key_label(&chord("Ctrl+Enter", Platform::Linux)), "Ctrl+Enter");
        }
    }

    #[test]
    fn default_prefix_r_resolves_to_non_repeatable_settle_effects() {
        use super::{
            Action, Shortcut, action_applicable_for_pane, is_repeatable, key_chord,
            modal_tool_yields_shortcut, prefixed_chord,
        };
        use graffitty_client_config::{bindings::Platform, config::resolve_documents};
        use gpui::{Keystroke, Modifiers};

        let r = Keystroke {
            modifiers: Modifiers::default(),
            key: "r".into(),
            key_char: Some("r".into()),
        };
        let x = Keystroke {
            modifiers: Modifiers::default(),
            key: "x".into(),
            key_char: Some("x".into()),
        };
        for platform in [Platform::Macos, Platform::Linux, Platform::Windows] {
            let bindings = resolve_documents(vec![], platform).unwrap().bindings;
            let action = bindings.action_for(&Shortcut {
                prefix: true,
                chord: prefixed_chord(&bindings, &r),
            });
            assert_eq!(action, Some(Action::SettleEffects), "{platform:?} Prefix+R");
            assert!(!is_repeatable(Action::SettleEffects));
            assert!(action_applicable_for_pane(Action::SettleEffects, true));
            assert!(action_applicable_for_pane(Action::SettleEffects, false));
            assert!(!modal_tool_yields_shortcut(true, true, Action::SettleEffects));
            // Subsequent normal typing is not intercepted once prefix ends.
            assert_eq!(
                bindings.action_for(&Shortcut {
                    prefix: false,
                    chord: key_chord(&x),
                }),
                None,
                "{platform:?} plain X",
            );
        }
    }
}

#[cfg(test)]
mod window_transfer_tests {
    use super::WindowTransfers;

    #[test]
    fn a_window_showing_a_quiet_session_opens_a_new_window() {
        assert!(WindowTransfers::default().idle());
    }

    #[test]
    fn any_pending_transfer_or_open_blocks_a_new_window() {
        let base = WindowTransfers::default();
        for (name, blocked) in [
            ("no session", WindowTransfers { no_session: true, ..base }),
            ("close prompt", WindowTransfers { closing: true, ..base }),
            ("detaching", WindowTransfers { detaching: true, ..base }),
            ("tearing", WindowTransfers { tearing: true, ..base }),
            ("closing origin", WindowTransfers { closing_origin: true, ..base }),
            ("drag switch", WindowTransfers { switching: true, ..base }),
            ("session drop", WindowTransfers { dropping: true, ..base }),
            ("moving panes", WindowTransfers { moving_panes: true, ..base }),
            ("already opening", WindowTransfers { opening: true, ..base }),
        ] {
            assert!(!blocked.idle(), "{name} must block New Window");
        }
    }
}

#[cfg(test)]
mod font_step_tests {
    #[test]
    fn steps_match_reference() {
        assert_eq!([14, 15, 17].map(|s| super::font_step(s, true)), [15, 17, 19]);
        assert_eq!([17, 15, 2, 1].map(|s| super::font_step(s, false)), [15, 14, 1, 1]);
        for size in 2..=72 {
            assert!((1..size).contains(&super::font_step(size, false)));
        }
        assert_eq!(super::font_step(1, true), 2);
        assert_eq!(super::font_step(72, true), 72);
    }
}

pub(super) fn can_sync_view_menu<W: PartialEq>(host: W, active: Option<W>, desktop_count: usize) -> bool {
    active.as_ref() == Some(&host) || (active.is_none() && desktop_count <= 1)
}

#[cfg(test)]
mod view_menu_isolation_tests {
    #[test]
    fn inactive_window_cannot_clobber_active_window_view_menu() {
        assert!(super::can_sync_view_menu(1, Some(1), 2), "active window updates menus");
        assert!(!super::can_sync_view_menu(2, Some(1), 2), "background window must not clobber active window");
        assert!(super::can_sync_view_menu(1, None, 1), "sole window can sync when unfocused");
        assert!(!super::can_sync_view_menu(2, None, 2), "multiple unfocused windows do not race on global menu");
    }
}
