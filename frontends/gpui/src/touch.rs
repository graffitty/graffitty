//! Floating workspace controls for the desktop touch interaction profile.
use super::*;
use graffitty_client_config::{
    bindings::Action,
    config::{
        DEFAULT_TOUCH_BUTTONS, DEFAULT_TOUCH_KEYS, TouchButton, TouchKey, TouchKeyName as Key,
    },
};
use graffitty_scene_core::floating_buttons::{self as layout, Rect};
use graffitty_scene_core::mic_gesture::{self, Lift, Press as MicPress};
use graffitty_scene_core::{floating_profile, mobile_menu};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

#[allow(dead_code)]
mod keyboard;
mod motion;
pub(super) mod slide;

pub(crate) const KEY_STRIP_HEIGHT: f32 = 36.;
const KEY_BACKGROUND: u32 = 0x1a1a1a99;

pub struct Controls {
    /// Window coordinates after layout, including swipe and press transforms.
    pub(super) menu_bounds: std::rc::Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
    strip_width: std::cell::Cell<Option<f32>>,
    pub enabled: bool,
    pub strip: bool,
    /// The strip is up with under [`COMPACT_HEIGHT`] of viewport: the tab
    /// bar, `⋯` menu and docked bands give way ([`compact`]).
    pub(crate) compact: bool,
    /// The active profile's anchors: each button's spot as a fraction of
    /// the room on `reference` (FloatingButtons.entries[id].anchor).
    pub(crate) anchors: [[f32; 2]; 4],
    /// The canvas the anchors were saved against; `None` until a drag
    /// saves the profile, so defaults follow the current canvas.
    reference: Option<[f32; 2]>,
    /// The layer below the tab bar without the keyboard: the canvas
    /// layouts are solved on (see [`unobstructed`]).
    canvas: Option<[f32; 2]>,
    /// The active profile's key ([`floating_profile::key`]); `None` until synced.
    profile: Option<String>,
    /// Saved layouts by profile key.
    pub(crate) profiles: BTreeMap<String, FloatProfile>,
    /// Profile keys already checked against the global config directory.
    loaded_profiles: std::collections::BTreeSet<String>,
    /// The open main-menu popup: its app menu, then submenus (`main_menu`).
    pub(crate) menu: Option<Vec<usize>>,
    /// MobileMenu.expanded: the `⋯` pill shows its icon bar.
    pub(crate) menu_expanded: bool,
    /// The bar's last expand or collapse: when, and the progress it left.
    menu_motion: Option<(Instant, f32)>,
    /// The app menus the bar shows an icon for.
    pub(crate) menu_groups: usize,
    press: Option<Press>,
    /// Numbers presses, so a hold timer acts only on its own press.
    serial: u64,
    /// FloatingButtons._last_tap: the button, when the tap lifted, and
    /// whether it could move then.
    last_tap: Option<(usize, Instant, bool)>,
    /// The touch on a strip key (TouchKeyBar's own touch tracking).
    key_touch: Option<KeyTouch>,
    chords: graffitty_client_core::pointer_chords::PointerChords,
    modifiers: [u8; 3],
    hovered: Option<usize>,
    pressed_key: Option<usize>,
    held: BTreeMap<String, [u8; 3]>,
    /// The pane the bar last sent to (TouchKeyBar.selected_session).
    pane: Option<u64>,
    /// The held arrow's generation; a new one or a stop cancels its repeat.
    arrow: u64,
    arrow_held: bool,
    arrow_pending: bool,
    /// The held arrow's key and the modifiers its first press took: every
    /// repeat sends the same chord (TouchKeyBar.start_arrow's `held_arrow`).
    arrow_chord: Option<(String, [u8; 3])>,
    /// The strip is sending its held arrow now. Only these presses take or
    /// repeat `arrow_chord`; a hardware arrow meanwhile is an ordinary key.
    arrow_sending: bool,
    /// A keyboard sharing these modifiers (Android SwiftKey, IN-08).
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    peer: Option<Peer>,
    /// A shared keyboard key is being dispatched: the modifiers apply even
    /// with the strip hidden (TouchKeyBar._shared_key_in_progress).
    pub(crate) shared_key: bool,
    /// Most recent touch-modified press/repeat `(original_char, modified_stroke)`,
    /// preventing unhandled pre-scene fallbacks from leaking raw unmodified text.
    touched_down: Option<(Option<String>, Keystroke)>,
    /// What the keyboard editor last typed into: connection, workspace, pane,
    /// and whether a live terminal (not a modal, menu, inspector or tool mode)
    /// took the keys.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    keyboard_target: Option<KeyboardTarget>,
    /// The keyboard editor makes typed letters keys: Ctrl or Alt is armed.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    keyboard_shortcut: bool,
    /// The read-only dialog last seen with the keyboard up
    /// ([`dismiss_for_modal`]).
    #[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
    dialog: Option<ModalDialog>,
    /// A list the touch layer slides itself ([`slide`]).
    slide: Option<slide::Slide>,
    /// Where each floating button is drawn, settling or easing ([`motion`]).
    motion: std::cell::RefCell<motion::Motion>,
}

/// A keyboard that shows and edits the bar's Ctrl/Alt/Shift.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
struct Peer {
    /// Its connection; another connection's commands are stale.
    session: String,
    /// The last command or key it sent, acknowledged with the state.
    ack: i32,
    /// What it was last told: (armed, locked).
    published: Option<(u8, u8)>,
}

/// A command from a keyboard sharing the modifiers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub enum PeerCommand {
    Hello,
    /// 1 Ctrl, 2 Alt, 4 Shift.
    Cycle(u8),
    Bye,
}

/// The state to tell a shared keyboard: session, acknowledged sequence,
/// armed and locked masks (1 Ctrl, 2 Alt, 4 Shift).
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub type PeerState = (String, i32, u8, u8);

/// Identity of the Android keyboard editor's active destination: reconnects,
/// session switches, pane switches and terminal-vs-overlay transitions all
/// invalidate the previous editor session.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) struct KeyboardTarget {
    pub(crate) connection: u64,
    pub(crate) workspace: String,
    pub(crate) pane: Option<u64>,
    pub(crate) terminal: bool,
}

/// Resolution of an unhandled pre-scene fallback text commit against the touch
/// strip's most recent modified press/repeat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PreSceneFallback {
    /// No matching strip-modified keystroke; deliver the original text.
    Keep,
    /// A strip Ctrl/Alt/Meta or non-text chord owned this key; suppress plain fallback.
    Drop,
    /// One-shot/locked Shift uppercased the character; deliver this text instead.
    Replace(String),
}

/// Input-ownership flags deciding whether a live terminal owns Android keyboard
/// input (rather than a modal, palette, Queue Inspector, menu or terminal tool).
#[derive(Clone, Copy, Debug, Default)]
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) struct TerminalKeyboardFlags {
    pub(crate) strip_target: bool,
    pub(crate) palette_open: bool,
    pub(crate) embedded_queue_open: bool,
    pub(crate) history_ime_focused: bool,
    pub(crate) popup_menus: commands::PopupMenuOverlays,
    pub(crate) graph_menu_open: bool,
    pub(crate) terminal_tool_active: bool,
}

impl TerminalKeyboardFlags {
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub(crate) fn terminal_active(self) -> bool {
        self.strip_target
            && !self.palette_open
            && !self.embedded_queue_open
            && !self.history_ime_focused
            && !self.popup_menus.any()
            && !self.graph_menu_open
            && !self.terminal_tool_active
    }
}

/// Allow a sideways swipe to cancel the first key before it reaches the terminal.
const SLIDE_GRACE: Duration = Duration::from_millis(100);
/// Repeat from the time of contact, including the slide grace period.
const ARROW_HOLD_DELAY: Duration = Duration::from_millis(250);

/// Use the hardware contact time. A delayed frame must not restart the
/// swipe window or add another full interval to each repeat.
fn strip_key_wait(deadline: Duration, elapsed: Duration) -> Duration {
    deadline.saturating_sub(elapsed).max(Duration::from_millis(1))
}

/// Advance a repeat deadline from its scheduled time `due` rather than from
/// when a delayed frame resumed. A stall longer than `interval` resets from
/// `now` so a single slow frame never bursts catch-up repeats.
fn next_repeat_deadline(due: Instant, now: Instant, interval: Duration) -> (Instant, Duration) {
    let next = due + interval;
    match next.checked_duration_since(now) {
        Some(remaining) if !remaining.is_zero() => (next, remaining.max(Duration::from_millis(1))),
        _ => (now + interval, interval),
    }
}

/// TouchKeyBar._process: the n-th repeat waits 80 ms less 5 ms per
/// repeat, down to 20 ms (SwiftKey's programming arrows).
fn arrow_interval(count: u32) -> Duration {
    Duration::from_secs_f32((0.08 - count as f32 * 0.005).max(0.02))
}

/// FloatingButtons.HOLD_MS: a still hold this long unlocks dragging.
const HOLD: Duration = Duration::from_millis(350);
// The one hold timer also reveals the microphone's cancel hint.
const _: () = assert!(HOLD.as_millis() == mic_gesture::HOLD.as_millis());
/// FloatingButtons.SLOP: moving farther before the hold cancels it.
const HOLD_SLOP: f32 = 16.;
/// FloatingButtons.DOUBLE_TAP_MS: a press this soon after a tap may move
/// a button whose own hold does something else (the microphone).
const DOUBLE_TAP: Duration = Duration::from_millis(400);
/// TouchKeyBar.SWIPE_SLOP: a touch moving farther slides the strip
/// instead of pressing its key.
const KEY_SLIDE: f32 = 8.;
/// The keyboard's and the microphone's indices among the floating buttons.
const KEYBOARD: usize = 0;
const TEXT_SIZE: usize = 1;
const MIC: usize = 2;
/// The swipe-up track ("slide to unlock") fades in this fast once the finger
/// has risen past [`mic_gesture::TRACK_SHOW`]. It is the button plus its
/// [`mic_gesture::track`] travel, so the armed button covers the ↵ at its top end.
const TRACK_FADE: Duration = Duration::from_millis(120);
/// The desktop status-bar microphone's held copy: its side, centered on the icon.
const STATUS_MIC: f32 = 28.;
/// FloatingButtons._process: a button picked up to move grows this much
/// about its center until it is put down.
const PICKUP_SCALE: f32 = 1.12;

/// `place` scaled about its center (FloatingButtons sets the pivot there).
fn scaled(place: Rect, scale: f32) -> Rect {
    if scale == 1. {
        return place;
    }
    let (w, h) = (place.w * scale, place.h * scale);
    Rect::new([place.x - (w - place.w) / 2., place.y - (h - place.h) / 2.], [w, h])
}

/// The armed track, and the held button: Graffitty's pressed purple.
const ARMED_PURPLE: u32 = 0x38264fd9;
/// The `⋯` main menu's index (MobileMenu): phones have no menu bar.
const MENU: usize = 3;
/// Whether this platform floats the `⋯` menu: macOS uses its menu bar.
const MAIN_MENU: bool = cfg!(any(target_os = "ios", target_os = "android")) || DESKTOP_MENU;
/// Linux and Windows draw the `⋯` menu even without touch controls, as
/// their only app menu (TerminalHost._build_window_menu's `floating_ui`).
pub(crate) const DESKTOP_MENU: bool = cfg!(any(target_os = "linux", target_os = "freebsd", windows));
/// Strip keys' hover indices follow the floating buttons'.
const FIRST_KEY: usize = 4;

/// A floating button's width and height: the text-size pair is two
/// buttons wide; the `⋯` pill is 44 tall and `menu_width` wide.
fn button_size(index: usize, menu_width: f32) -> [f32; 2] {
    match index {
        1 => [104., 52.],
        MENU => [menu_width, mobile_menu::HEIGHT],
        _ => [52., 52.],
    }
}
/// The icon row's own list, and how far its icons are scrolled left.
pub(crate) const MENU_ICONS: &str = slide::MENU_ICONS;
impl Desktop {
    pub(super) fn menu_icons_scrolled(&self) -> f32 {
        -f32::from(self.lists.get(MENU_ICONS, true).handle().offset().x)
    }
}

/// MobileMenu's ElasticScrollContainer.begin_touch_drag: a finger on the
/// expanded bar's icons, at `x` from its left, moved `delta` sideways past
/// DRAG_SLOP (12 pt) slides them when they overflow, unless the bar is
/// moving.
fn menu_icons_drag(groups: usize, width: f32, x: f32, delta: [f32; 2]) -> bool {
    let overflow = groups as f32 * mobile_menu::ICON > mobile_menu::icons_width(width);
    let on_icons = x >= mobile_menu::PAD && x - mobile_menu::PAD < mobile_menu::icons_width(width);
    overflow && on_icons && delta[0].abs() >= delta[1].abs() && delta[0].hypot(delta[1]) > 12.
}

/// What a tap `x` points from the bar's left edge does.
#[derive(Debug, PartialEq)]
pub(crate) enum MenuTap {
    Expand,
    /// Opens or closes the popup of the `n`th icon.
    Group(usize),
    Collapse,
    Nothing,
}

/// MobileMenu's handles: the collapsed pill expands; expanded, its icons
/// open their menus and the last button collapses it. `width` is the
/// expanded bar's; its icons are scrolled `scrolled` points left.
pub(crate) fn menu_tap(expanded: bool, groups: usize, width: f32, x: f32, scrolled: f32) -> MenuTap {
    if !expanded {
        return MenuTap::Expand;
    }
    if x >= width - mobile_menu::PAD - mobile_menu::ICON {
        return MenuTap::Collapse;
    }
    if x < mobile_menu::PAD || x - mobile_menu::PAD >= mobile_menu::icons_width(width) {
        return MenuTap::Nothing;
    }
    let slot = (x - mobile_menu::PAD + scrolled) / mobile_menu::ICON;
    if slot >= 0. && (slot as usize) < groups { MenuTap::Group(slot as usize) } else { MenuTap::Nothing }
}
/// Touch screens: every pointer event comes from GPUI's touch recognizer,
/// so strip keys act on the raw contacts instead (see [`KeyTouch`]).
const TOUCH_SCREEN: bool = cfg!(any(target_os = "ios", target_os = "android"));

/// FloatingButtons.MARGIN: buttons stay this far inside the free area.
const MARGIN: f32 = 8.;
/// Keyboard, text size, microphone and the top-left menu, below the tabs.
const DEFAULT_ANCHORS: [[f32; 2]; 4] = [[1., 1.], [0.5, 1.], [0.8, 1.], [0., 0.]];
/// AndroidKeyboardInsets.update_inset: a landscape keyboard leaving less
/// than this above it hides the tab bar, `⋯` menu and docked bands while
/// the strip shows.
const COMPACT_HEIGHT: f32 = 220.;

/// One screen's saved layout.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FloatProfile {
    /// The unobstructed canvas the anchors are fractions of.
    pub reference: [f32; 2],
    pub anchors: [[f32; 2]; 4],
}

impl FloatProfile {
    pub fn valid(&self) -> bool {
        self.reference.iter().all(|v| v.is_finite() && *v > 0.)
            && self.anchors.iter().flatten().all(|v| (0. ..=1.).contains(v))
    }
}

/// A modal dialog with nothing to type into (AndroidKeyboardInsets.update_inset).
#[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ModalDialog {
    Close,
    Text,
    ClipboardConsent,
    Failure,
    EmptySession,
    Checkpoint,
    /// A modal mod dialog (`openOverlay`); mods draw no text fields.
    ModOverlay,
}

/// Strip keys that act without `Desktop::key`: actions, Copy and Paste.
fn acts_without_key(key: &TouchKey) -> bool {
    matches!(key, TouchKey::Action(_) | TouchKey::Key(Key::Copy | Key::Paste))
}

#[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
fn dismiss_for_modal(
    seen: Option<ModalDialog>,
    dialog: Option<ModalDialog>,
    keyboard: bool,
) -> (Option<ModalDialog>, bool) {
    let dialog = dialog.filter(|_| keyboard);
    (dialog, dialog.is_some() && dialog != seen)
}

/// Global base path for floating button & mobile menu layouts (`<config_dir>/touch-buttons.json`).
fn global_profile_base() -> Option<PathBuf> {
    Some(commands::platform_dirs().config?.join("touch-buttons.json"))
}

/// FloatingLayoutProfile.load_profile: reads the per-screen profile, seeding it
/// from the default unqualified profile the first time a screen size is seen.
fn load_profile_from(base: &std::path::Path, key: &str) -> Option<FloatProfile> {
    let target = floating_profile::path(base, key);
    let read = |path: &std::path::Path| -> Option<FloatProfile> {
        let profile: FloatProfile = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
        profile.valid().then_some(profile)
    };
    if let Some(profile) = read(&target) {
        return Some(profile);
    }
    if let Some(default) = floating_profile::seed(base, key)
        && let Some(seed) = read(&default)
    {
        let _ = save_profile_to(&target, &seed);
        return Some(seed);
    }
    None
}

fn save_profile_to(path: &std::path::Path, profile: &FloatProfile) -> Result<()> {
    let Some(parent) = path.parent() else {
        return Ok(());
    };
    std::fs::create_dir_all(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer(file.as_file_mut(), profile)?;
    file.persist(path)?;
    Ok(())
}

/// The canvas to solve on. Without a keyboard it is what the layer shows
/// (`seen`, below the tab bar). A keyboard shortens the viewport, so the
/// last full height at this width stands in (`known`: the remembered
/// canvas, else the saved reference). This keeps keyboard frames from ever
/// becoming a reference, and a drag over the keyboard is saved against the
/// whole screen (UI-04).
fn unobstructed(known: Option<[f32; 2]>, seen: [f32; 2], keyboard: bool) -> [f32; 2] {
    let known = known.filter(|c| keyboard && (c[0] - seen[0]).abs() < 0.5);
    [seen[0], known.map_or(seen[1], |c| c[1].max(seen[1]))]
}

/// The free area in layer coordinates: above the key strip, inside the margin.
fn free_area(seen: [f32; 2], strip: bool) -> Rect {
    let strip = if strip { KEY_STRIP_HEIGHT } else { 0. };
    Rect::new(
        [MARGIN; 2],
        [(seen[0] - 2. * MARGIN).max(0.), (seen[1] - strip - 2. * MARGIN).max(0.)],
    )
}

/// TouchKeyBar.strip_range on a bar `width` wide with `keys` of keys: the
/// blank lead before the keys, so the keys' left end can reach mid-screen,
/// and the scroll offset at rest (TouchKeyBar._place_strip: left end on the
/// left edge, or keys that fit on the right edge).
fn strip_range(width: f32, keys: f32) -> (f32, f32) {
    let low = width - keys;
    let lead = low.max(width / 2.);
    (lead, lead - low.max(0.))
}

/// Puts the strip at rest when the bar's width changes (rotation, fold,
/// first layout), as TouchKeyBar._place_strip does; otherwise it stays.
/// Applied before building `strip` so `Div::prepaint` lays out at the resting
/// offset on the very first frame (no one-frame jump or no-op refresh).
fn apply_strip_rest(list: &elastic::ElasticList, previous: &std::cell::Cell<Option<f32>>, width: f32, rest: f32) {
    list.set_fold_vertical(false);
    if previous.replace(Some(width)) != Some(width) {
        list.handle().set_offset(point(px(-rest), px(0.)));
        list.handle().set_overscroll(Point::default());
    }
}

/// AndroidKeyboardInsets.update_inset: a landscape keyboard with the strip
/// leaves too little room for the tab bar, `⋯` menu and docked bands.
#[cfg_attr(not(any(target_os = "ios", target_os = "android")), allow(dead_code))]
fn compact(strip: bool, viewport_height: f32) -> bool {
    strip && viewport_height < COMPACT_HEIGHT
}

/// The layout one frame draws: anchors on their reference, solved on the
/// canvas (FloatingButtons.layout).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Placing {
    anchors: [[f32; 2]; 4],
    reference: [f32; 2],
    canvas: [f32; 2],
    /// The `⋯` pill's width this frame.
    menu_width: f32,
}

impl Placing {
    /// FloatingButtons._homes: each button's preferred rect on the reference.
    fn homes(&self, buttons: &[usize]) -> Vec<(usize, Rect)> {
        buttons
            .iter()
            .map(|&id| {
                let size = button_size(id, self.menu_width);
                let room = [0, 1].map(|axis| (self.reference[axis] - 2. * MARGIN - size[axis]).max(0.));
                (id, Rect::new([0, 1].map(|axis| MARGIN + room[axis] * self.anchors[id][axis]), size))
            })
            .collect()
    }

    /// Where each shown button goes, inside `free`.
    fn targets(&self, buttons: &[usize], free: Rect) -> BTreeMap<usize, [f32; 2]> {
        layout::solve(&self.homes(buttons), self.reference, self.canvas, free).into_iter().collect()
    }
}

/// FloatingButtons._gesture: one finger or mouse button on a floating button.
struct Press {
    button: usize,
    /// The touch contact that owns it; `None` for a mouse.
    contact: Option<u64>,
    serial: u64,
    position: Point<Pixels>,
    /// The button's top-left in layer coordinates when it was pressed.
    origin: [f32; 2],
    /// Where a drag holds it (the finger, kept inside the free area).
    to: [f32; 2],
    start: Instant,
    /// FloatingButtons.can_reposition when it landed.
    can_move: bool,
    /// A press right after a tap on the same button: its hold moves it.
    double_hold: bool,
    /// Left the slop before the hold: no drag, and no tap for a button
    /// whose hold moves it.
    moved: bool,
    /// The button follows the finger.
    dragging: bool,
    increase: bool,
    /// The microphone press was [`MicPress::Stop`]: lifting sends.
    stop_mic: bool,
    /// Dictation immediately refused to start on this press: suppress recording
    /// slide/send/cancel actions while preserving floating double-tap-to-move.
    mic_refused: bool,
    /// The held microphone's or keyboard's slide: drawn offset, and up far
    /// enough for Enter.
    slide: [f32; 2],
    enter: bool,
    /// When the finger first rose past [`mic_gesture::TRACK_SHOW`]: the track shows from
    /// then until the lift.
    track_since: Option<Instant>,
}

/// What lifting a floating button does (FloatingButtons._finish).
#[derive(Debug, PartialEq)]
enum Release {
    /// Nothing more: a moved hold let go, or a canceled drag.
    Nothing,
    /// A drag ended here (layer coordinates): save it.
    Moved { button: usize, to: [f32; 2] },
    /// The microphone's recording is canceled.
    Discard,
    Tap { button: usize, increase: bool },
    /// The microphone lifted: deliver (with Enter when slid up), or keep
    /// recording after a quick first tap.
    Mic(Lift),
    /// The keyboard button slid up: press Enter.
    Enter,
}

/// A finger on the key strip (either a key or its blank lead/gaps). The strip
/// owns its contact directly from touch-down, so vertical thumb drift off the
/// 36 pt bar never drops the drag or leaks into the workspace.
struct KeyTouch {
    sent: bool,
    began: Instant,
    id: u64,
    key: Option<(usize, TouchKey, Bounds<Pixels>)>,
    start: Point<Pixels>,
}

/// What a raw-touch hitbox in the touch layer covers.
pub(crate) enum RawTarget {
    /// Floating button `index`, whose top-left is at `origin` (layer
    /// coordinates: x as in the window, y below the tab bar).
    Button { index: usize, origin: [f32; 2] },
    Key { index: usize, key: TouchKey },
    /// The full key-strip bar (catches blank lead and gaps between keys).
    Strip,
    /// A touch selection's handle ([`crate::touch_selection`]).
    SelectionHandle { end: bool },
    SelectionPrompt { end: bool, next: bool },
    /// A touch selection's copy pill.
    CopyPill,
}

/// What a strip contact did.
#[derive(Debug, PartialEq)]
enum KeyEnd {
    /// Contact belongs to something else (not the strip's active contact).
    Other,
    /// Handled silently while staying claimed by the strip (still pressing).
    Claimed,
    /// The contact lifted or cancelled without tapping a key.
    Lifted,
    /// The key is tapped on lift.
    Tap(TouchKey),
    /// Moved horizontally past `KEY_SLIDE`: the strip slides from `from`.
    Slide { from: Point<Pixels> },
}

/// AndroidKeyboardInsets.SHORTCUT_BAR_MAX: an iPad keyboard this short is
/// only the shortcut bar above a hardware keyboard.
#[cfg(target_os = "ios")]
const SHORTCUT_BAR_MAX: f32 = 120.;

/// InteractionProfile.touch_controls: `--touch-controls`, the environment
/// switch, or a phone.
pub(crate) fn touch_controls() -> bool {
    cfg!(any(target_os = "ios", target_os = "android")) || std::env::args().any(|a| a == "--touch-controls") || std::env::var("GRAFFITTY_TOUCH_CONTROLS").as_deref() == Ok("1")
}

fn hold_to_move(button: usize) -> bool {
    // Dictation registers the microphone without hold_to_move: its hold talks.
    button != MIC
}

impl Controls {
    #[cfg(any(test, target_os = "android", target_os = "ios"))]
    pub(super) fn menu_over(&self, field: Bounds<Pixels>) -> bool {
        self.menu_bounds.get().is_some_and(|bar| !bar.intersect(&field).is_empty())
    }
}

impl Default for Controls {
    fn default() -> Self {
        Self {
            menu_bounds: Default::default(),
            strip_width: Default::default(),
            enabled: touch_controls(),
            strip: false,
            compact: false,
            anchors: DEFAULT_ANCHORS,
            reference: None,
            canvas: None,
            profile: None,
            profiles: BTreeMap::new(),
            loaded_profiles: std::collections::BTreeSet::new(),
            menu: None,
            menu_expanded: false,
            menu_motion: None,
            menu_groups: 0,
            press: None,
            serial: 0,
            last_tap: None,
            key_touch: None,
            chords: Default::default(),
            modifiers: [0; 3],
            hovered: None,
            pressed_key: None,
            held: Default::default(),
            pane: None,
            arrow: 0,
            arrow_held: false,
            arrow_pending: false,
            arrow_chord: None,
            arrow_sending: false,
            peer: None,
            shared_key: false,
            touched_down: None,
            keyboard_target: None,
            keyboard_shortcut: false,
            dialog: None,
            slide: None,
            motion: Default::default(),
        }
    }
}

impl Controls {
    pub(super) fn floating_pressed(&self) -> bool {
        self.press.is_some()
    }

    pub(super) fn mic_pressed(&self) -> bool {
        self.press.as_ref().is_some_and(|p| p.button == MIC && !p.mic_refused)
    }

    pub(super) fn end_mic_press(&mut self) {
        if self.press.as_ref().is_some_and(|p| p.button == MIC) {
            let _ = self.release(true, Instant::now());
        }
    }

    /// Keeps a microphone press active only while dictation actually started;
    /// immediate refusals disarm dictation gestures so releasing after `HOLD`
    /// or sliding cannot dismiss the error bar, while preserving double-tap +
    /// hold repositioning on a movable floating button.
    pub(super) fn settle_mic_start(&mut self, recording: bool) -> bool {
        if !recording {
            if let Some(press) = self.press.as_mut().filter(|p| p.button == MIC && p.can_move) {
                press.mic_refused = true;
            } else {
                self.end_mic_press();
            }
            return false;
        }
        self.mic_pressed()
    }

    pub(super) fn status_mic_held(&self) -> bool {
        !self.enabled && self.press.as_ref().is_some_and(|p| p.button == MIC && p.contact.is_none())
    }

    /// Whether the `⋯` button and its menu float: always on phones, Linux
    /// and Windows, never on macOS.
    pub(crate) fn floats_menu(&self) -> bool {
        MAIN_MENU
    }

    pub(super) fn content_packet(&mut self, id: u64, mut mods: Modifiers, down: u8, up: u8) -> Modifiers {
        apply(&mut mods, self.chords.packet(id, down, up, self.strip, &mut self.modifiers));
        mods
    }

    pub(super) fn wheel_modifiers(&mut self, id: u64, mut mods: Modifiers, spend: bool) -> Modifiers {
        apply(&mut mods, self.chords.wheel(id, self.strip, &mut self.modifiers, spend));
        mods
    }

    pub(super) fn reset_content(&mut self) {
        self.chords = Default::default();
    }

    pub(super) fn deferred_right(&mut self, id: u64) {
        self.chords.packet(id, 2, 0, false, &mut self.modifiers);
    }

    pub(super) fn cancel_content(&mut self, id: u64) -> Modifiers {
        let mut mods = Modifiers::default();
        apply(&mut mods, self.chords.cancel(id));
        mods
    }

    pub fn pointer_modifiers(&mut self, mut mods: Modifiers, release: bool) -> Modifiers {
        if !self.strip { return mods; }
        apply(&mut mods, self.modifiers);
        if release {
            self.consume();
        }
        mods
    }

    fn consume(&mut self) {
        for m in &mut self.modifiers {
            if *m == 1 {
                *m = 0;
            }
        }
    }

    /// TouchKeyBar.update_host: another pane drops one-shot modifiers,
    /// held keys and a repeating arrow; locked modifiers stay.
    /// TouchKeyBar.shift_drag_selects: Shift on the strip makes the next
    /// terminal drag a Shift+drag, which selects text.
    pub fn shift_drag_selects(&self) -> bool {
        self.strip && self.modifiers[2] > 0
    }

    pub fn sync_pane(&mut self, pane: Option<u64>) {
        if self.pane == pane {
            return;
        }
        self.pane = pane;
        self.stop_arrow();
        self.held.clear();
        self.touched_down = None;
        self.modifiers = self.modifiers.map(|m| if m == 2 { 2 } else { 0 });
    }

    fn clear_strip_state(&mut self) {
        self.stop_arrow();
        self.key_touch = None;
        self.pressed_key = None;
        self.held.clear();
        self.touched_down = None;
        self.modifiers = [0; 3];
    }

    /// TouchKeyBar focus out, pause or exit: everything is released,
    /// locked modifiers and Android keyboard ownership included.
    pub fn focus_lost(&mut self) {
        self.clear_strip_state();
        self.keyboard_target = None;
        self.keyboard_shortcut = false;
    }

    /// Off, armed (one-shot), locked, off again (TouchKeyBar.cycle_modifier).
    fn cycle(&mut self, index: usize) {
        self.modifiers[index] = (self.modifiers[index] + 1) % 3;
    }

    fn stop_arrow(&mut self) {
        self.stop_arrow_repeat();
        self.arrow_pending = false;
    }

    /// Stops scheduled repeats without discarding a pending pre-grace tap, so
    /// a second finger landing during `SLIDE_GRACE` cancels hold/repeat while
    /// a clean lift inside the key still taps once.
    fn stop_arrow_repeat(&mut self) {
        self.arrow += 1;
        self.arrow_held = false;
        self.arrow_chord = None;
    }

    /// Records that the held strip key emitted: no release tap is owed,
    /// and a touch contact can no longer turn into a strip slide.
    fn mark_arrow_sent(&mut self, touch: bool) {
        self.arrow_pending = false;
        if touch && let Some(contact) = self.key_touch.as_mut() {
            contact.sent = true;
        }
    }

    /// FloatingButtons._begin: a finger or mouse lands on a floating button.
    #[allow(clippy::too_many_arguments)]
    fn begin(
        &mut self,
        button: usize,
        contact: Option<u64>,
        position: Point<Pixels>,
        origin: [f32; 2],
        now: Instant,
        can_move: bool,
        increase: bool,
        stop_mic: bool,
    ) -> u64 {
        let double_hold = self.last_tap.take().is_some_and(|(tapped, at, could)| {
            tapped == button && could && now.saturating_duration_since(at) <= DOUBLE_TAP
        });
        self.serial += 1;
        self.press = Some(Press {
            button,
            contact,
            serial: self.serial,
            position,
            origin,
            to: origin,
            start: now,
            can_move,
            double_hold,
            moved: false,
            dragging: false,
            increase,
            stop_mic,
            mic_refused: false,
            slide: [0.; 2],
            enter: false,
            track_since: None,
        });
        self.serial
    }

    /// Dictation._drag's hint: "< Slide to cancel" shows only once the
    /// same microphone press has been held [`mic_gesture::HOLD`], so a
    /// quick press never flashes it.
    fn cancel_hint_due(&self, now: Instant) -> bool {
        self.press.as_ref().is_some_and(|p| {
            p.button == MIC && !p.mic_refused && now.saturating_duration_since(p.start) >= mic_gesture::HOLD
        })
    }

    /// FloatingButtons._process: a still hold has unlocked dragging.
    fn hold_due(&self, now: Instant) -> bool {
        self.press.as_ref().is_some_and(|p| {
            !p.dragging
                && !p.moved
                && now.saturating_duration_since(p.start) >= HOLD
                && (p.double_hold || (hold_to_move(p.button) && p.can_move))
        })
    }

    /// FloatingButtons._move (and Dictation._drag for the microphone): a
    /// dragged button follows the finger inside the `free` area. False
    /// when the microphone slid away: the press is canceled.
    fn drag(&mut self, at: Point<Pixels>, free: Rect) -> bool {
        let menu_width = self.menu_width(free.w + 2. * MARGIN, Instant::now());
        let Some(press) = self.press.as_mut() else {
            return true;
        };
        let delta = [
            f32::from(at.x - press.position.x),
            f32::from(at.y - press.position.y),
        ];
        if press.dragging {
            let size = button_size(press.button, menu_width);
            let end = [free.x + free.w - size[0], free.y + free.h - size[1]];
            let start = free.origin();
            press.to = [0, 1].map(|axis| (press.origin[axis] + delta[axis]).clamp(start[axis], end[axis].max(start[axis])));
            return true;
        }
        press.moved |= delta[0].hypot(delta[1]) > HOLD_SLOP;
        if (press.button != MIC && press.button != KEYBOARD) || press.mic_refused {
            return true;
        }
        // The status-bar microphone (desktop, no touch controls) has the short track.
        let status_mic = !self.enabled && press.button == MIC && press.contact.is_none();
        let slid = mic_gesture::slide(delta, true, mic_gesture::track(status_mic, STATUS_MIC).travel);
        press.enter = slid.enter;
        if press.track_since.is_none() && slid.shows_track() {
            press.track_since = Some(Instant::now());
        }
        if press.button == KEYBOARD {
            // Only its swipe up does something; sideways it stays put, and a
            // hold's jitter leaves it still: it rides only a shown track.
            let riding = slid.upward && press.track_since.is_some();
            press.slide = if riding { slid.offset } else { [0.; 2] };
            return true;
        }
        // A quick press's jitter leaves the button (and the status mic's held
        // copy) unshown; once it slid, it follows until it is back in place.
        let follows = slid.moves_button() || press.slide != [0.; 2];
        press.slide = if follows { slid.offset } else { [0.; 2] };
        !slid.cancel
    }

    /// Starts following the finger (the hold was due).
    fn start_drag(&mut self) {
        if let Some(press) = self.press.as_mut() {
            press.dragging = true;
            press.slide = [0.; 2];
            press.enter = false;
            press.track_since = None;
        }
    }

    /// FloatingButtons._finish: what lifting (or canceling) the press does.
    fn release(&mut self, canceled: bool, now: Instant) -> Release {
        let Some(press) = self.press.take() else {
            return Release::Nothing;
        };
        // FloatingButtons._finish: every lift settles, a canceled one too.
        let scale = self.press_scale(&press);
        self.motion.get_mut().release(press.button, scale, now);
        if canceled {
            return if press.button == MIC && !press.dragging && !press.mic_refused {
                Release::Discard
            } else {
                Release::Nothing
            };
        }
        if press.dragging {
            return Release::Moved { button: press.button, to: press.to };
        }
        if press.button == KEYBOARD && press.enter {
            return Release::Enter;
        }
        if hold_to_move(press.button) && press.moved {
            return Release::Nothing;
        }
        let held = now.saturating_duration_since(press.start);
        if !press.moved && !press.double_hold && held < HOLD {
            self.last_tap = Some((press.button, now, press.can_move));
        }
        if press.button == MIC {
            if press.mic_refused {
                Release::Nothing
            } else {
                Release::Mic(mic_gesture::lift(press.stop_mic, press.enter, held))
            }
        } else {
            Release::Tap { button: press.button, increase: press.increase }
        }
    }

    /// The layout for profile `key` with the layer showing `seen` (below
    /// the tab bar), without committing it. A profile not yet active is
    /// read from its saved layout, or the defaults.
    fn placing(&self, key: &str, seen: [f32; 2], keyboard: bool) -> Placing {
        let (anchors, reference, known) = if self.profile.as_deref() == Some(key) {
            (self.anchors, self.reference, self.canvas.or(self.reference))
        } else {
            let saved = self.profiles.get(key);
            let reference = saved.map(|p| p.reference);
            (saved.map_or(DEFAULT_ANCHORS, |p| p.anchors), reference, reference)
        };
        let canvas = unobstructed(known, seen, keyboard);
        Placing { anchors, reference: reference.unwrap_or(canvas), canvas, menu_width: self.menu_width(seen[0], Instant::now()) }
    }

    /// MobileMenu.progress: 0 collapsed, 1 expanded, eased between (cubic out).
    pub(crate) fn menu_progress(&self, now: Instant) -> f32 {
        let target = if self.menu_expanded { 1. } else { 0. };
        let Some((start, from)) = self.menu_motion else {
            return target;
        };
        mobile_menu::progress(from, target, now.saturating_duration_since(start))
    }

    /// The bar is still widening or narrowing.
    pub(crate) fn menu_moving(&self, now: Instant) -> bool {
        self.menu_motion.is_some_and(|(start, _)| mobile_menu::moving(now.saturating_duration_since(start)))
    }

    /// The expanded bar's width on a layer `available` wide.
    pub(crate) fn menu_full_width(&self, available: f32) -> f32 {
        mobile_menu::full_width(self.menu_groups, available)
    }

    /// The `⋯` pill's width now: collapsed, expanded or between.
    fn menu_width(&self, available: f32, now: Instant) -> f32 {
        let full = self.menu_full_width(available);
        mobile_menu::width(full, self.menu_progress(now))
    }

    /// MobileMenu.set_expanded: collapsing closes its popup. `animate`
    /// from `now`; `None` jumps (WorkspaceMenus.dismiss).
    pub(crate) fn set_menu_expanded(&mut self, value: bool, now: Option<Instant>) {
        if value != self.menu_expanded {
            self.menu_motion = now.map(|now| (now, self.menu_progress(now)));
        }
        self.menu_expanded = value;
        if !value {
            self.menu = None;
        }
    }

    /// The held button's scale: picked up 1.12, else pressed 0.92; the `⋯`
    /// bar keeps its size (FloatingButtons' `scale_feedback`).
    fn press_scale(&self, press: &Press) -> f32 {
        match (press.button, press.dragging) {
            (MENU, _) => 1.,
            (_, true) => PICKUP_SCALE,
            (_, false) => motion::PRESS_SCALE,
        }
    }

    /// The text-size half a lift would tap, for the `touch-controls` face's
    /// `pressed_half`. Moving, picking the button up, lifting or canceling clears it.
    fn pressed_half(&self, index: usize) -> Option<&'static str> {
        let press = self.press.as_ref().filter(|p| p.button == index && index == TEXT_SIZE)?;
        (!press.dragging && !press.moved).then_some(if press.increase { "plus" } else { "minus" })
    }

    /// The whole capsule turns purple while held, except the text-size pair:
    /// its face marks the pressed half, and only a pick-up tints the capsule.
    fn capsule_tinted(&self, index: usize) -> bool {
        self.press.as_ref().is_some_and(|p| p.button == index && (index != TEXT_SIZE || p.dragging))
    }

    /// The scale button `index` is drawn at: held, settling, or 1.
    fn button_scale(&self, index: usize, now: Instant) -> f32 {
        match self.press.as_ref().filter(|p| p.button == index) {
            Some(press) => self.press_scale(press),
            None => self.motion.borrow().scale(index, now).unwrap_or(1.),
        }
    }

    /// FloatingButtons._sync_profile and layout: commits the layout
    /// [`placing`](Self::placing) shows. Entering another profile cancels a
    /// press, so a release after rotating or folding never saves the old
    /// screen's drag in the new profile; returns that release.
    fn sync(&mut self, key: &str, seen: [f32; 2], keyboard: bool) -> Release {
        let placing = self.placing(key, seen, keyboard);
        let mut released = Release::Nothing;
        if self.profile.as_deref() != Some(key) {
            released = self.release(true, Instant::now());
            // A new profile places its buttons at once.
            self.motion.get_mut().clear();
            self.last_tap = None;
            self.anchors = placing.anchors;
            self.reference = self.profiles.get(key).map(|p| p.reference);
            self.profile = Some(key.to_owned());
        }
        self.canvas = Some(placing.canvas);
        released
    }

    /// FloatingButtons._save_position: a drag ended at `to`. Every button
    /// is rebased onto the whole current canvas, not the area the keyboard
    /// leaves, and the profile is saved.
    fn place(&mut self, button: usize, to: [f32; 2], buttons: &[usize]) {
        let (Some(key), Some(canvas)) = (self.profile.clone(), self.canvas) else {
            return;
        };
        let menu_width = self.menu_width(canvas[0], Instant::now());
        let placing = Placing { anchors: self.anchors, reference: self.reference.unwrap_or(canvas), canvas, menu_width };
        let whole = Rect::new([MARGIN; 2], canvas.map(|v| (v - 2. * MARGIN).max(0.)));
        let mut positions = placing.targets(buttons, whole);
        positions.insert(button, to);
        for (id, at) in positions {
            let size = button_size(id, menu_width);
            self.anchors[id] = [0, 1].map(|axis| {
                ((at[axis] - MARGIN) / (canvas[axis] - 2. * MARGIN - size[axis]).max(1.)).clamp(0., 1.)
            });
        }
        self.reference = Some(canvas);
        self.profiles.insert(key, FloatProfile { reference: canvas, anchors: self.anchors });
    }

    /// Saved layouts from a profile map; the next sync reloads the active
    /// profile from them. Invalid profiles are dropped.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn restore(&mut self, profiles: &BTreeMap<String, FloatProfile>) {
        self.profiles = profiles.iter().filter(|(_, p)| p.valid()).map(|(k, p)| (k.clone(), p.clone())).collect();
        self.profile = None;
        self.canvas = None;
    }

    /// Loads the global per-screen profile from `<config_dir>` once per key
    /// (with fallback seeding from the default profile for newly seen screens).
    fn ensure_global_profile(&mut self, key: &str) {
        if !self.loaded_profiles.insert(key.to_owned()) {
            return;
        }
        if self.profiles.contains_key(key) {
            return;
        }
        if let Some(base) = global_profile_base()
            && let Some(profile) = load_profile_from(&base, key)
        {
            self.profiles.insert(key.to_owned(), profile);
        }
    }

    /// Saves the active oriented screen's floating button & menu profile globally
    /// under `<config_dir>` so dragged layouts carry across servers.
    fn save_active_profile(&self) -> Result<()> {
        let Some(key) = self.profile.as_deref() else {
            return Ok(());
        };
        let Some(profile) = self.profiles.get(key) else {
            return Ok(());
        };
        let Some(base) = global_profile_base() else {
            return Ok(());
        };
        save_profile_to(&floating_profile::path(&base, key), profile)
    }

    /// A finger lands on the strip (key or blank area); true when a key
    /// presses. A finger braking the strip's own glide only brakes/slides it.
    fn key_lands(&mut self, braking: bool, id: u64, key: Option<(usize, TouchKey, Bounds<Pixels>)>, start: Point<Pixels>) -> bool {
        if braking || self.key_touch.is_some() || self.press.is_some() {
            return false;
        }
        self.key_down(id, key, start);
        self.pressed_key.is_some()
    }

    /// A finger lands on the strip: if it hit a key, it shows pressed at once.
    fn key_down(&mut self, id: u64, key: Option<(usize, TouchKey, Bounds<Pixels>)>, start: Point<Pixels>) {
        self.pressed_key = key.as_ref().map(|(index, _, _)| *index);
        self.key_touch = Some(KeyTouch { id, key, start, sent: false, began: slide::touch_time() });
    }

    /// Follows the strip's own contact (TouchKeyBar._input, arrow_input):
    /// horizontal movement past `KEY_SLIDE` switches to sliding the strip
    /// regardless of vertical drift; leaving a key unpresses it and stops
    /// arrow repeat while keeping the contact available to slide.
    fn key_contact(&mut self, id: u64, phase: TouchPhase, at: Point<Pixels>) -> KeyEnd {
        let Some(touch) = self.key_touch.as_mut() else {
            return KeyEnd::Other;
        };
        if touch.id != id {
            if phase == TouchPhase::Started {
                self.stop_arrow_repeat();
            }
            return KeyEnd::Other;
        }
        match phase {
            TouchPhase::Started => KeyEnd::Claimed,
            TouchPhase::Moved => {
                let dx = f32::from(at.x - touch.start.x);
                if !touch.sent && dx.abs() > KEY_SLIDE {
                    let from = touch.start;
                    self.key_touch = None;
                    self.pressed_key = None;
                    self.stop_arrow();
                    return KeyEnd::Slide { from };
                }
                if let Some((index, _, bounds)) = &touch.key {
                    let pressed = bounds.contains(&at);
                    self.pressed_key = pressed.then_some(*index);
                    if !pressed {
                        self.stop_arrow();
                    }
                }
                KeyEnd::Claimed
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                let touch = self.key_touch.take().expect("checked above");
                self.pressed_key = None;
                let pending = self.arrow_pending;
                self.stop_arrow();
                if phase == TouchPhase::Ended
                    && let Some((_, key, bounds)) = touch.key
                    && (at.x - touch.start.x).abs() <= px(KEY_SLIDE)
                    && (pending || !repeats(&key))
                    && bounds.contains(&at)
                {
                    KeyEnd::Tap(key)
                } else {
                    KeyEnd::Lifted
                }
            }
            // Contacts on a touchscreen never take trackpad phases.
            _ => KeyEnd::Claimed,
        }
    }

    pub fn stroke(&mut self, key: &Keystroke, action: input::KeyAction) -> Option<Keystroke> {
        self.touched_down = None;
        let active = match action {
            input::KeyAction::Release => self.held.remove(&key.key)?,
            input::KeyAction::Repeat => *self.held.get(&key.key)?,
            input::KeyAction::Press => {
                // Match TouchKeyBar: a fresh press never inherits modifiers
                // from an earlier key whose release was swallowed (for
                // example, an IME-deferred non-ASCII key).
                self.held.remove(&key.key);
                // A held strip arrow repeats the chord its first press took,
                // so one-shot Shift+→ keeps extending a selection. Only the
                // shown strip's own sends: a hidden strip adds nothing.
                let held_arrow = self.arrow_sending && self.arrow_held && self.strip
                    && REPEAT_NAMES.contains(&key.key.as_str());
                let repeat = self.arrow_chord.as_ref().filter(|(k, _)| held_arrow && *k == key.key).map(|&(_, chord)| chord);
                let active = match repeat {
                    Some(chord) => chord,
                    None => {
                        // Modifiers apply only while the bar is shown, or to
                        // a keyboard that shares them.
                        let active = if self.strip || self.shared_key { self.modifiers } else { [0; 3] };
                        if held_arrow {
                            self.arrow_chord = Some((key.key.clone(), active));
                        }
                        if active == [0; 3] {
                            return None;
                        }
                        self.consume();
                        active
                    }
                };
                if active == [0; 3] {
                    return None;
                }
                self.held.insert(key.key.clone(), active);
                active
            }
            _ => return None,
        };
        let mut stroke = key.clone();
        apply(&mut stroke.modifiers, active);
        if stroke.modifiers.control || stroke.modifiers.alt || stroke.modifiers.platform {
            // Modified printable input uses the terminal encoder instead of an unmodified IME commit.
            stroke.key_char = None;
        } else if active[2] != 0 {
            let shifted = match stroke.key_char.as_deref() {
                Some(ch) if ch.chars().count() == 1 => {
                    let upper = ch.to_uppercase();
                    (upper.as_str() != ch && upper.chars().count() == 1).then_some(upper)
                }
                None if stroke.key.len() == 1 && stroke.key.as_bytes()[0].is_ascii_lowercase() => {
                    Some(stroke.key.to_ascii_uppercase())
                }
                _ => None,
            };
            if let Some(upper) = shifted {
                stroke.key_char = Some(upper);
            }
        }
        if matches!(action, input::KeyAction::Press | input::KeyAction::Repeat) {
            self.touched_down = Some((key.key_char.clone(), stroke.clone()));
        }
        Some(stroke)
    }

    /// Drops a key's held touch modifiers when the press is handed off to the
    /// OS input method, whose early release return skips `stroke(_, Release)`.
    pub fn clear_held(&mut self, key: &str) {
        self.held.remove(key);
        if self.touched_down.as_ref().is_some_and(|(_, stroke)| stroke.key == key) {
            self.touched_down = None;
        }
    }

    /// Takes the most recent touch-modified press/repeat `(original_char, stroke)`.
    pub(crate) fn take_touched_down(&mut self) -> Option<(Option<String>, Keystroke)> {
        self.touched_down.take()
    }

    /// Restores a previously taken `touched_down` snapshot after committing open
    /// preedit ahead of a chord so the chord's own pre-scene fallback still matches.
    pub(crate) fn restore_touched_down(&mut self, touched_down: Option<(Option<String>, Keystroke)>) {
        self.touched_down = touched_down;
    }

    /// Resolves an unhandled fallback `replace_text_in_range(None, text)` before
    /// a terminal pane's first `Event::Scene` arrives so strip Ctrl/Alt chords
    /// never leak plain letters and one-shot Shift never leaks lowercase text.
    pub(crate) fn resolve_pre_scene_fallback(&mut self, text: &str) -> PreSceneFallback {
        if self
            .touched_down
            .as_ref()
            .and_then(|(original_char, _)| original_char.as_deref())
            != Some(text)
        {
            return PreSceneFallback::Keep;
        }
        let Some((_, stroke)) = self.touched_down.take() else {
            return PreSceneFallback::Keep;
        };
        if !stroke.modifiers.is_subset_of(&Modifiers::shift()) {
            return PreSceneFallback::Drop;
        }
        match stroke.key_char {
            Some(ch) if !ch.is_empty() && !ch.chars().any(char::is_control) => {
                if ch == text {
                    PreSceneFallback::Keep
                } else {
                    PreSceneFallback::Replace(ch)
                }
            }
            _ => PreSceneFallback::Drop,
        }
    }
}

/// The keyboard side of the strip.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
impl Controls {
    /// TouchKeyBar.modifier_masks: (armed, locked); locked is part of armed.
    pub fn modifier_masks(&self) -> (u8, u8) {
        self.modifiers.iter().zip([1, 2, 4]).fold((0, 0), |(armed, locked), (&state, bit)| {
            (armed | if state > 0 { bit } else { 0 }, locked | if state == 2 { bit } else { 0 })
        })
    }

    /// AndroidTerminalIme._native_modifier_command. False for a stale
    /// keyboard; otherwise publish with `peer_state(true)`.
    pub fn peer_command(&mut self, session: &str, sequence: i32, command: PeerCommand) -> bool {
        if command == PeerCommand::Hello {
            self.peer = Some(Peer { session: session.to_owned(), ack: sequence, published: None });
            return true;
        }
        if !self.peer_key(session, sequence) {
            return false;
        }
        match command {
            PeerCommand::Cycle(bit) => {
                if let Some(index) = [1, 2, 4].iter().position(|b| *b == bit) {
                    self.cycle(index);
                }
            }
            // A keyboard restart detaches it, not the bar's selection: the
            // next keyboard receives the still-authoritative state.
            PeerCommand::Bye => self.peer = None,
            PeerCommand::Hello => {}
        }
        true
    }

    /// AndroidTerminalIme._native_shared_key: whether a key from `session`
    /// is current; it is then acknowledged.
    pub fn peer_key(&mut self, session: &str, sequence: i32) -> bool {
        match self.peer.as_mut().filter(|peer| peer.session == session) {
            Some(peer) => {
                peer.ack = sequence;
                true
            }
            None => false,
        }
    }

    /// TouchKeyBar.reset_keyboard_buffer: the keyboard editor restarts
    /// (Some: in shortcut mode, typed letters as keys) when Ctrl or Alt was
    /// armed or spent, or when the keys go to another target.
    pub fn keyboard_reset(&mut self, target: KeyboardTarget) -> Option<bool> {
        let shortcut = self.modifier_masks().0 & 3 != 0;
        let moved = self.keyboard_target.as_ref().is_some_and(|old| *old != target);
        self.keyboard_target = Some(target);
        let toggled = std::mem::replace(&mut self.keyboard_shortcut, shortcut) != shortcut;
        (moved || toggled).then_some(shortcut)
    }

    /// The last target published to the Android keyboard editor.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub(crate) fn keyboard_target(&self) -> Option<&KeyboardTarget> {
        self.keyboard_target.as_ref()
    }

    /// A shared keyboard changed the modifiers itself: no restart, which
    /// would break its held gesture (TouchKeyBar._shared_key_in_progress).
    pub fn keep_keyboard(&mut self) {
        self.keyboard_shortcut = self.modifier_masks().0 & 3 != 0;
    }

    /// The state to tell the keyboard: always when `force` (it waits for
    /// the acknowledgment), otherwise only when the selection changed.
    pub fn peer_state(&mut self, force: bool) -> Option<PeerState> {
        let masks = self.modifier_masks();
        let peer = self.peer.as_mut()?;
        if !force && peer.published == Some(masks) {
            return None;
        }
        peer.published = Some(masks);
        Some((peer.session.clone(), peer.ack, masks.0, masks.1))
    }
}

fn apply(mods: &mut Modifiers, active: [u8; 3]) {
    mods.control |= active[0] != 0;
    mods.alt |= active[1] != 0;
    mods.shift |= active[2] != 0;
}

/// Whether a touch/shared-modified keystroke kept its original non-ASCII text
/// (for example SwiftKey Shift + Korean `ㅃ`), so it must stay on the UTF-8 IME
/// path instead of the terminal key encoder.
pub(crate) fn keeps_non_ascii_ime_char(original: &Keystroke, touched: &Keystroke) -> bool {
    !touched.modifiers.control
        && !touched.modifiers.alt
        && !touched.modifiers.platform
        && touched.key_char == original.key_char
        && touched.key_char.as_deref().is_some_and(|text| !text.is_ascii())
}

/// Resolves the IME character for `Desktop::key` and whether a touch-modified
/// key press/repeat must commit any open preedit before encoding directly.
pub(crate) fn touch_key_ime<'a>(
    original: &'a Keystroke,
    touched: Option<&'a Keystroke>,
    action: input::KeyAction,
) -> (Option<&'a str>, bool) {
    let untouched_non_ascii = touched.is_some_and(|stroke| keeps_non_ascii_ime_char(original, stroke));
    let effective = touched.unwrap_or(original);
    let ime_char = effective.key_char.as_deref().filter(|_| touched.is_none() || untouched_non_ascii);
    let commit_preedit = touched.is_some() && !untouched_non_ascii && action != input::KeyAction::Release;
    (ime_char, commit_preedit)
}

impl Desktop {
    /// What positions the floating buttons this frame: the profile key, the
    /// layer below the tab bar, and whether the keyboard shortens it.
    fn touch_frame(&self, win: &Window, cx: &App) -> (String, [f32; 2], bool) {
        let view = win.viewport_size();
        let seen = [f32::from(view.width), (f32::from(view.height) - self.tab_bar_height()).max(0.)];
        #[cfg(any(target_os = "ios", target_os = "android"))]
        let (screen, keyboard) = (
            win.display(cx).map(|d| {
                let size = d.bounds().size;
                [f32::from(size.width), f32::from(size.height)]
            }),
            win.is_soft_keyboard_visible(),
        );
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        let (screen, keyboard) = {
            let _ = cx;
            (None, false)
        };
        (floating_profile::key(screen), seen, keyboard)
    }

    /// The floating buttons on screen, in layout order.
    fn touch_buttons(&self) -> Vec<usize> {
        let opts = &self.settings.settings.touch;
        let configured = opts.buttons.as_deref().unwrap_or(&DEFAULT_TOUCH_BUTTONS);
        let menu = self.touch.floats_menu() && !self.touch.compact;
        [TouchButton::Keyboard, TouchButton::TextSize, TouchButton::Microphone]
            .into_iter()
            .enumerate()
            // Without touch controls only the `⋯` menu floats.
            .filter(|(_, kind)| self.touch.enabled && configured.contains(kind))
            .map(|(index, _)| index)
            .chain(menu.then_some(MENU))
            .collect()
    }

    /// Commits this frame's profile and canvas. A press interrupted by a
    /// new profile is canceled; an unmoved microphone discards its words.
    pub(crate) fn sync_touch_layout(&mut self, win: &Window, cx: &mut Context<Self>) {
        let (key, seen, keyboard) = self.touch_frame(win, cx);
        self.touch.ensure_global_profile(&key);
        if self.touch.sync(&key, seen, keyboard) == Release::Discard {
            self.cancel_dictation(cx);
        }
    }

    /// FloatingButtons.can_reposition: not while dictation records or sends.
    fn float_can_move(&self) -> bool {
        !self.dictation.recording() && !self.dictation.delivering()
    }

    /// A window can lose focus before receiving the final touch event.
    pub(super) fn cancel_touch_controls(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        self.touch.focus_lost();
        if self.touch.status_mic_held() {
            self.cancel_dictation(cx);
        }
        self.touch.press = None;
        self.touch.last_tap = None;
        if self.stop_slide(win, cx).is_none() {
            self.follow_slide(TouchPhase::Cancelled, Point::default(), win, cx);
        }
    }

    pub(super) fn press_status_mic(&mut self, at: Point<Pixels>, center: Point<Pixels>, win: &Window, cx: &mut Context<Self>) {
        let origin = [f32::from(center.x) - STATUS_MIC / 2., f32::from(center.y) - self.tab_bar_height() - STATUS_MIC / 2.];
        self.float_begin(MIC, None, at, origin, win, cx);
    }

    /// A finger or mouse lands on floating button `index`, whose top-left
    /// is at `origin` (layer coordinates).
    fn float_begin(&mut self, index: usize, contact: Option<u64>, at: Point<Pixels>, origin: [f32; 2], win: &Window, cx: &mut Context<Self>) {
        self.sync_touch_layout(win, cx);
        // Sent text cannot be called back (Dictation's `dispatched`), and a
        // draining microphone waits. A second release while the provider
        // finishes still sends the draft.
        let mic = (index == MIC).then(|| self.dictation.mic_press());
        if self.touch.press.is_some() || mic == Some(MicPress::Ignore) {
            return;
        }
        let can_move = (index != MIC || self.touch.enabled) && self.float_can_move();
        // Dictation._press: a press while the bar is up (a recording, a
        // draft or an error) stops and delivers.
        let stop_mic = mic == Some(MicPress::Stop);
        let increase = f32::from(at.x) >= origin[0] + 52.;
        self.clear_wire_hover(cx);
        let serial = self.touch.begin(index, contact, at, origin, Instant::now(), can_move, increase, stop_mic);
        if mic == Some(MicPress::Record) {
            let result = self.start_dictation(cx);
            self.result(result, cx);
            // Dictation._start: recording starts with a buzz.
            if self.touch.settle_mic_start(self.dictation.recording()) {
                win.haptic(gpui::Haptic::LongPress);
            }
        }
        // Starting capture resets the previous draft and its held flag.
        if self.touch.mic_pressed() {
            self.dictation.set_mic_held(true);
        }
        if self.touch.press.is_none() {
            cx.notify();
            return;
        }
        // One timer: the hold unlocks dragging after HOLD, and a still-held
        // microphone shows its cancel hint. The status mic never drags.
        let status_mic = self.touch.status_mic_held();
        let window = win.window_handle();
        cx.spawn(async move |ui, cx| {
            cx.background_executor().timer(HOLD).await;
            let _ = window.update(cx, |_, win, cx| ui.update(cx, |ui, cx| {
                if !ui.touch.press.as_ref().is_some_and(|p| p.serial == serial) { return; }
                if index == MIC { cx.notify(); }
                if !status_mic { ui.float_hold(serial, win, cx); }
            }));
        })
        .detach();
        cx.notify();
    }

    /// The hold is due: the button follows the finger. A double-tap hold on
    /// the microphone first discards the recording its first tap started.
    fn float_hold(&mut self, serial: u64, win: &Window, cx: &mut Context<Self>) {
        if !self.touch.press.as_ref().is_some_and(|p| p.serial == serial) || !self.touch.hold_due(Instant::now()) {
            return;
        }
        if self.touch.press.as_ref().is_some_and(|p| p.button == MIC) {
            self.dictation.set_mic_held(false);
            self.cancel_dictation(cx);
        }
        if self.float_can_move() {
            self.touch.start_drag();
            // FloatingButtons._process: the button lifts with a buzz.
            win.haptic(gpui::Haptic::LongPress);
        } else {
            self.touch.press = None;
        }
        cx.notify();
    }

    fn float_move(&mut self, at: Point<Pixels>, win: &mut Window, cx: &mut Context<Self>) {
        let Some(press) = self.touch.press.as_ref() else {
            return;
        };
        let serial = press.serial;
        let (_, seen, _) = self.touch_frame(win, cx);
        let free = free_area(seen, self.touch.strip);
        self.float_hold(serial, win, cx);
        if let Some(press) = self.touch.press.as_ref()
            && let Some(contact) = press.contact
            && press.button == MENU
            && self.touch.menu_expanded
            && !press.dragging
        {
            let full = self.touch.menu_full_width(seen[0]);
            let delta = [f32::from(at.x - press.position.x), f32::from(at.y - press.position.y)];
            if menu_icons_drag(self.touch.menu_groups, full, f32::from(press.position.x) - press.origin[0], delta) {
                // The icons take the finger: no tap, no move (mover.cancel_gesture).
                let from = press.position;
                let began = press.start;
                self.touch.press = None;
                self.begin_slide(slide::MENU_ICONS, contact, from, at, began, win, cx);
                cx.notify();
                return;
            }
        }
        if !self.touch.drag(at, free) && self.touch.release(true, Instant::now()) == Release::Discard {
            self.dictation.set_mic_held(false);
            self.cancel_dictation(cx);
        }
        cx.notify();
    }

    fn float_finish(&mut self, canceled: bool, win: &mut Window, cx: &mut Context<Self>) {
        // A rotation or fold since the press cancels it here.
        self.sync_touch_layout(win, cx);
        if let Some(serial) = self.touch.press.as_ref().map(|p| p.serial) {
            self.float_hold(serial, win, cx);
        }
        // Where the finger landed on the `⋯` bar picks its handle.
        let was_mic = self.touch.press.as_ref().is_some_and(|p| p.button == MIC);
        let menu_x = self.touch.press.as_ref().map(|p| f32::from(p.position.x) - p.origin[0]);
        let release = self.touch.release(canceled, Instant::now());
        if was_mic {
            self.dictation.set_mic_held(false);
        }
        match release {
            Release::Nothing => {}
            Release::Moved { button, to } => {
                let buttons = self.touch_buttons();
                self.touch.place(button, to, &buttons);
                // Saved globally now: floating control positions carry across
                // servers and survive mobile app termination without window close.
                let result = self.touch.save_active_profile();
                self.result(result, cx);
            }
            Release::Discard => self.cancel_dictation(cx),
            Release::Mic(Lift::Latch) => {}
            Release::Mic(Lift::Send { enter }) => {
                let result = if enter {
                    self.release_dictation_enter(cx)
                } else {
                    self.release_dictation_insert(cx)
                };
                self.result(result, cx);
            }
            Release::Enter => {
                let result = self.swipe_enter(win, cx);
                self.result(result, cx);
            }
            Release::Tap { button: KEYBOARD, .. } => {
                // RemoteManager._toggle_keyboard: the keyboard opens for the
                // focused terminal or closes; the key strip follows it.
                #[cfg(any(target_os = "ios", target_os = "android"))]
                if win.is_soft_keyboard_visible() {
                    win.set_soft_keyboard_visible(false);
                } else {
                    self.focus.focus(win, cx);
                    win.set_soft_keyboard_visible(true);
                }
                #[cfg(not(any(target_os = "ios", target_os = "android")))]
                {
                    let _ = win;
                    self.touch.strip = !self.touch.strip;
                    // Hiding the strip lets go of its held arrow and chord.
                    if !self.touch.strip {
                        self.touch.clear_strip_state();
                    }
                }
            }
            Release::Tap { button: MENU, .. } => self.menu_bar_tap(menu_x.unwrap_or(0.), win, cx),
            Release::Tap { increase, .. } => {
                let action = if increase {
                    Action::IncreaseFontSize
                } else {
                    Action::DecreaseFontSize
                };
                let result = self.perform(action, cx);
                self.result(result, cx);
            }
        }
        cx.notify();
    }

    /// The mouse moves (desktop touch controls; touch screens send raw contacts).
    pub fn touch_motion(&mut self, e: &MouseMoveEvent, win: &mut Window, cx: &mut Context<Self>) {
        if !self.touch.press.as_ref().is_some_and(|p| p.contact.is_none()) {
            return;
        }
        if e.pressed_button != Some(MouseButton::Left) {
            if self.touch.status_mic_held() {
                self.float_finish(true, win, cx);
                return;
            }
            if self.touch.press.as_ref().is_some_and(|p| p.button == MIC) {
                self.dictation.set_mic_held(false);
            }
            self.touch.press = None;
            return;
        }
        self.float_move(e.position, win, cx);
    }

    pub fn touch_release(&mut self, e: &MouseUpEvent, win: &mut Window, cx: &mut Context<Self>) {
        if !self.touch.press.as_ref().is_some_and(|p| p.contact.is_none()) {
            return;
        }
        // A floating button is no text input: releasing it does not raise
        // the on-screen keyboard.
        win.prevent_default();
        if self.touch.status_mic_held() {
            // A fast flick may have no intermediate mouse move.
            self.float_move(e.position, win, cx);
        }
        self.float_finish(false, win, cx);
    }

    /// A raw contact landed on a floating button or the key strip; returns
    /// whether it is claimed from GPUI's recognizer. Both floating buttons and
    /// the key strip own their contacts directly.
    fn touch_began(&mut self, target: &RawTarget, e: &TouchEvent, bounds: Bounds<Pixels>, win: &mut Window, cx: &mut Context<Self>) -> bool {
        match target {
            RawTarget::SelectionHandle { .. } | RawTarget::SelectionPrompt { .. } | RawTarget::CopyPill => {
                self.touch_selection_began(target, e.id.0, e.position, bounds, win, cx)
            }
            RawTarget::Button { index, origin } => {
                self.float_begin(*index, Some(e.id.0), e.position, *origin, win, cx);
                true
            }
            RawTarget::Key { index, key } => {
                self.strip_touch_began(Some((*index, key.clone(), bounds)), e, win, cx)
            }
            RawTarget::Strip => {
                self.strip_touch_began(None, e, win, cx)
            }
        }
    }

    fn strip_touch_began(
        &mut self,
        key: Option<(usize, TouchKey, Bounds<Pixels>)>,
        e: &TouchEvent,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        // Only the strip's own glide brakes a landing finger.
        if self.touch.strip_gliding() {
            self.begin_slide(slide::STRIP, e.id.0, e.position, e.position, slide::touch_time(), win, cx);
            cx.notify();
            return true;
        }
        self.stop_slide(win, cx);
        if self.touch.key_touch.is_some() || self.touch.press.is_some() {
            if self.touch.key_touch.is_some() {
                self.touch.stop_arrow_repeat();
            } else {
                self.touch.stop_arrow();
            }
            return true;
        }
        let pressed_arrow = key.as_ref().and_then(|(_, k, _)| repeats(k).then(|| k.clone()));
        if self.touch.key_lands(false, e.id.0, key, e.position) {
            if let Some(k) = pressed_arrow {
                self.hold_arrow(&k, win, cx);
            }
            cx.notify();
        }
        true
    }

    /// Every raw contact reaching the touch layer; returns whether it is claimed.
    fn touch_contact(&mut self, e: &TouchEvent, win: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.touch_selection_contact(e, win, cx) {
            return true;
        }
        if self.touch.sliding(e.id.0) {
            if e.phase != TouchPhase::Started {
                self.follow_slide(e.phase, e.position, win, cx);
            }
            return true;
        }
        if self.touch.press.as_ref().is_some_and(|p| p.contact == Some(e.id.0)) {
            match e.phase {
                TouchPhase::Started => {}
                TouchPhase::Moved => self.float_move(e.position, win, cx),
                TouchPhase::Ended => self.float_finish(false, win, cx),
                TouchPhase::Cancelled => self.float_finish(true, win, cx),
                // Touchscreen contacts never take trackpad phases.
                _ => {}
            }
            return true;
        }
        let began = self.touch.key_touch.as_ref().map(|touch| touch.began);
        let pressed = self.touch.pressed_key;
        let end = self.touch.key_contact(e.id.0, e.phase, e.position);
        if self.touch.pressed_key != pressed {
            cx.notify();
        }
        match end {
            KeyEnd::Other => false,
            KeyEnd::Claimed => true,
            KeyEnd::Slide { from } => {
                self.begin_slide(slide::STRIP, e.id.0, from, e.position, began.expect("a slide begins on a strip contact"), win, cx);
                cx.notify();
                true
            }
            KeyEnd::Lifted | KeyEnd::Tap(_) => {
                if let KeyEnd::Tap(key) = end {
                    let result = self.tap_key(&key, win, cx);
                    self.result(result, cx);
                }
                cx.notify();
                true
            }
        }
    }

    /// Receives raw contacts on `target` (a floating button or strip key).
    pub(crate) fn raw_touch(&self, target: RawTarget, cx: &mut Context<Self>) -> impl IntoElement {
        let owner = cx.weak_entity();
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |_, hitbox, window, _| {
                window.on_mouse_event(move |e: &TouchEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture
                        || e.phase != TouchPhase::Started
                        || !hitbox.is_hovered(window)
                    {
                        return;
                    }
                    let claimed = owner
                        .update(cx, |ui, cx| ui.touch_began(&target, e, hitbox.bounds, window, cx))
                        .unwrap_or(false);
                    if claimed {
                        cx.stop_propagation();
                    }
                });
            },
        )
        .absolute()
        .inset_0()
    }

    /// Follows the raw contacts the touch layer's elements took.
    pub(super) fn raw_contacts(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let owner = cx.weak_entity();
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                window.on_mouse_event(move |e: &TouchEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    let claimed = owner.update(cx, |ui, cx| ui.touch_contact(e, window, cx)).unwrap_or(false);
                    if claimed {
                        cx.stop_propagation();
                    }
                });
            },
        )
        .absolute()
        .inset_0()
    }

    pub fn touch_layer(&mut self, win: &Window, cx: &mut Context<Self>) -> Div {
        let now = Instant::now();
        // Size the pill and paint its icons from the same menu snapshot.
        // A world change can rebuild the menus while the pill is open.
        let groups = if self.touch.floats_menu() && (self.touch.menu_expanded || self.touch.menu_moving(now)) {
            let groups = crate::main_menu::menu_groups(cx);
            self.touch.menu_groups = groups.len();
            groups
        } else {
            Vec::new()
        };
        let mut layer = div().absolute().inset_0().child(self.raw_contacts(cx));
        let opts = &self.settings.settings.touch;
        let buttons = opts.buttons.as_deref().unwrap_or(&DEFAULT_TOUCH_BUTTONS);
        let visible: Vec<_> = [
            TouchButton::Keyboard,
            TouchButton::TextSize,
            TouchButton::Microphone,
        ]
        .into_iter()
        .enumerate()
        .filter(|(_, kind)| self.touch.enabled && buttons.contains(kind))
        .collect();
        let defaults = DEFAULT_TOUCH_KEYS.map(TouchKey::Key);
        let keys = if self.touch.strip {
            opts.keys.as_deref().unwrap_or(&defaults)
        } else {
            &[]
        };
        let mic_disabled = self.dictation.mic_disabled();
        let mut specs = Vec::new();
        for &(index, kind) in &visible {
            let size = button_size(index, 0.);
            let pressed = self.touch.press.as_ref().is_some_and(|p| p.button == index);
            let scale = self.touch.button_scale(index, now);
            let size = size.map(|v| v * scale);
            let recording = kind == TouchButton::Microphone && self.dictation.recording();
            // Dictation._refresh: the microphone while held over a recording,
            // else the stop square whenever the bar is up.
            let button = if kind == TouchButton::Microphone && !(recording && pressed) && self.dictation.shown() {
                json!("stop")
            } else {
                json!(kind)
            };
            let mode = if kind == TouchButton::Microphone && mic_disabled {
                "disabled"
            } else {
                face_mode(self.touch.hovered == Some(index), pressed)
            };
            let mut palette = face_palette(false);
            if recording {
                for mode in ["normal", "hover", "pressed", "hover_pressed"] {
                    palette[mode] = json!("#ff6688ff");
                }
            }
            let mut spec = json!({"part":"button","button":button,"width":size[0],"height":size[1],
                "scale":scale,"palette":palette, "mode":mode});
            if let Some(half) = self.touch.pressed_half(index) {
                spec["pressed_half"] = json!(half);
            }
            specs.push((spec, size));
        }
        let mut key_layout = Vec::new();
        for (i, key) in keys.iter().enumerate() {
            let (label, state) = match key {
                TouchKey::Action(a) => (Some(a.label.as_str()), 0),
                TouchKey::Key(k) => {
                    let label = matches!(
                        k,
                        Key::Escape
                            | Key::Ctrl
                            | Key::Alt
                            | Key::Home
                            | Key::End
                            | Key::PageUp
                            | Key::PageDown
                            | Key::Delete
                    )
                    .then(|| key_label(*k));
                    (label, modifier(*k).map_or(0, |m| self.touch.modifiers[m]))
                }
            };
            let width = label.map_or(36., |text| {
                let run = TextRun {
                    len: text.len(),
                    font: font(pane_header::TITLE_FONT),
                    color: Hsla::default(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let line =
                    win.text_system()
                        .shape_line(text.to_owned().into(), px(14.), &[run], None);
                (f32::from(line.width).ceil() + 8.).max(36.)
            });
            let mut props = json!({"part":"key","locked":state == 2,"locked_color":"#94d1ffff",
                "mode":face_mode(self.touch.hovered == Some(i + FIRST_KEY), state > 0 || self.touch.pressed_key == Some(i)),
                "palette":key_palette(key, label.is_some())});
            match key {
                TouchKey::Key(k) => props["key"] = json!(k),
                TouchKey::Action(a) => props["label"] = json!(a.label),
            }
            specs.push((props, [width, KEY_STRIP_HEIGHT]));
            let divider = i > 0 && deletion_boundary(&keys[i - 1], key);
            key_layout.push((width, state, divider));
        }
        // A touch selection's copy pill shows the strip's copy icon.
        let pill = self.touch_selection_pill(now);
        if let Some(pill) = pill {
            if !pill.live || pill.alpha < 1. {
                win.request_animation_frame();
            }
            let held = pill.live && self.touch_selection_held();
            specs.push((json!({"part":"key","key":"copy","locked":false,"mode":face_mode(false, held),"palette":face_palette(false)}),
                touch_selection::PILL));
        }
        let mut faces = self.mod_rows(mod_panel::RowMod::TouchControls, &specs, win, cx);
        let pill_face = if pill.is_some() && faces.len() == specs.len() { faces.pop().flatten() } else { None };
        let mut faces = faces.into_iter();
        let mut menu_bar = None;
        let mut hints = Vec::new();
        let mut held = None;
        // FloatingButtons.layout: profile, canvas and free area for this
        // frame; the state commits right after it draws.
        let (key, seen, keyboard) = self.touch_frame(win, cx);
        let placing = self.touch.placing(&key, seen, keyboard);
        if self.touch.profile.as_deref() != Some(key.as_str()) || self.touch.canvas != Some(placing.canvas) {
            let owner = cx.weak_entity();
            let window = win.window_handle();
            cx.defer(move |cx| {
                let _ = window.update(cx, |_, win, cx| {
                    owner.update(cx, |ui, cx| {
                        ui.sync_touch_layout(win, cx);
                        cx.notify();
                    })
                });
            });
        }
        if self.touch.menu_moving(now) {
            win.request_animation_frame();
        }
        let shown = self.touch_buttons();
        let free = free_area(seen, self.touch.strip);
        let targets = placing.targets(&shown, free);
        for index in shown {
            let press = self.touch.press.as_ref().filter(|p| p.button == index);
            let [width, height] = button_size(index, placing.menu_width);
            // The held microphone follows its slide (Dictation._drag).
            let slide = press.map_or([0.; 2], |p| p.slide);
            // A held button stays where it was drawn, or follows the drag; a
            // free one settles or eases to its spot (`touch::motion`).
            let at = match press {
                Some(press) => {
                    let at = if press.dragging { press.to } else { press.origin };
                    self.touch.motion.borrow_mut().hold(index, [at[0] + slide[0], at[1] + slide[1]], now);
                    at
                }
                None => {
                    let (at, moving) = self.touch.motion.borrow_mut().follow(index, targets[&index], [width, height], free, index != MENU, now);
                    if moving {
                        win.request_animation_frame();
                    }
                    at
                }
            };
            // Layer coordinates start below the tab bar.
            let (left, top) = (at[0] + slide[0], self.tab_bar_height() + at[1] + slide[1]);
            let place = scaled(Rect::new([left, top], [width, height]), self.touch.button_scale(index, now));
            if let Some(press) = press.filter(|p| !p.dragging) {
                hints.extend(self.swipe_hints(press, at, [width, height]));
                if press.track_since.is_some_and(|since| now.saturating_duration_since(since) < TRACK_FADE) {
                    win.request_animation_frame();
                }
            }
            let button = self.float_hit(("floating-control", index), index, at, place, cx);
            let button = if index == MENU {
                menu_bar = Some((at, place));
                let bounds = self.touch.menu_bounds.clone();
                button.child(self.menu_bar(place.w, self.touch.menu_full_width(seen[0]), &groups, now))
                    .child(canvas(move |rect, _, _| bounds.set(Some(rect)), |_, _, _, _| {})
                        .absolute().inset_0())
            } else {
                button
                    .role(Role::Button)
                    .aria_label(self.label(self.float_tooltip(index)))
                    .tooltip(crate::browser::hint(self.label(self.float_tooltip(index))))
                    .rounded_full()
                    .bg(if self.touch.capsule_tinted(index) { rgba(ARMED_PURPLE) } else { rgba(0x12171fb8) })
                    .border_1()
                    .border_color(rgba(0xffffff29))
                    .shadow_md()
                    .flex()
                    .items_center()
                    .justify_center()
                    .children({
                        let face = faces.next().flatten();
                        if let Some(p) = press.filter(|p| !p.dragging && (index == MIC || index == KEYBOARD)) {
                            Some(swipe_face(face, p.slide[1], false, place.h))
                        } else {
                            face
                        }
                    })
            };
            let button = button.child(self.raw_touch(RawTarget::Button { index, origin: at }, cx));
            if (index == MIC || index == KEYBOARD) && press.is_some() {
                // The held button travels up its track, over the transcript bar.
                held = Some(button);
            } else {
                layer = layer.child(button);
            }
        }
        // Drawn last: over everything else in the layer, the strip included.
        // The bar's handles stay above the popup's outside-tap layer, so
        // one tap on another icon switches menus (MobileMenu._menu_input).
        let menu = menu_bar.and_then(|(origin, place)| {
            let popup = self.main_menu(point(px(place.x), px(place.y + place.h)), cx)?;
            let handles = self.float_hit("floating-control-menu-handles", MENU, origin, place, cx);
            Some(popup.child(handles.child(self.raw_touch(RawTarget::Button { index: MENU, origin }, cx))))
        });
        // Under the floating buttons and the transcript, over the workspace.
        if let Some(selection) = self.touch_selection_layer(pill, pill_face, cx) {
            layer = layer.child(selection);
        }
        // DictationBar: the live transcript while recording, then the draft,
        // 76 px over the strip (DictationBar._layout_bar).
        let bottom = if !self.touch.enabled && self.dictation.shown() && !self.docks.status_top && self.docks.status_line_visible() {
            // Leave the Stop button clickable even above a docked messages panel.
            let status = self.mod_panels.borrow().measured_bounds(2);
            (f32::from(win.viewport_size().height - status.origin.y) + 12.).max(76.)
        } else {
            76. + if self.touch.strip { KEY_STRIP_HEIGHT } else { 0. }
        };
        // The dictation bar stays above a Hand Gestures panel docked below.
        let bottom = if self.docks.side_of(dock::HANDS) == Some(3) && !self.docks.hidden {
            let size = win.viewport_size();
            bottom.max(self.docks.insets(f32::from(size.width), f32::from(size.height) - self.chrome_height())[3] + 12.)
        } else { bottom };
        if let Some(bar) = self.dictation_bar(bottom, win, cx) {
            layer = layer.child(bar);
        }
        if self.touch.status_mic_held() && let Some(press) = &self.touch.press {
            hints.extend(self.swipe_hints(press, press.origin, [STATUS_MIC; 2]));
            if press.track_since.is_some_and(|since| now.saturating_duration_since(since) < TRACK_FADE) {
                win.request_animation_frame();
            }
            if press.slide != [0.; 2] && self.dictation.recording() {
                held = Some(div().id("held-status-mic").absolute()
                    .left(px(press.origin[0] + press.slide[0]))
                    .top(px((self.tab_bar_height() + press.origin[1] + press.slide[1]).max(0.)))
                    .size(px(STATUS_MIC)).rounded_full().flex().items_center().justify_center()
                    .bg(if press.enter { rgba(ARMED_PURPLE) } else { rgba(0x12171fea) })
                    .child(swipe_face(
                        Some(svg().path("microphone.svg").size(px(18.)).text_color(rgb(0xff6688)).into_any_element()),
                        press.slide[1], true, STATUS_MIC,
                    )));
            }
        }
        // The slide track and hints, then the held button on its track, stay
        // above the transcript.
        layer = layer.children(hints).children(held);
        if !self.touch.strip {
            return layer.children(menu);
        }
        // TouchKeyBar.strip_range: the keys' left end slides from their
        // right end on the screen's edge to mid-screen, even when they fit.
        let keys_width = strip_content_width(&key_layout);
        let (lead, rest) = strip_range(seen[0], keys_width);
        let key_list = self.lists.get(slide::STRIP, true);
        apply_strip_rest(&key_list, &self.touch.strip_width, seen[0], rest);
        let mut strip = div()
            .id("touch-keys")
            .absolute()
            .occlude()
            .bottom_0()
            .left_0()
            .w_full()
            .overflow_x_scroll()
            .track_scroll(key_list.handle())
            .flex()
            .gap(px(KEY_GAP))
            .child(div().w(px(lead - KEY_GAP)).flex_shrink_0());
        for (i, key) in keys.iter().cloned().enumerate() {
            let (width, state, divider) = key_layout[i];
            if divider {
                // A sibling of the keys so the entire gap only scrolls the strip.
                strip = strip.child(
                    div().flex_shrink_0().w(px(DIVIDER_WIDTH)).h(px(KEY_STRIP_HEIGHT))
                        .flex().items_center().justify_center()
                        .child(div().w(px(1.)).h(px(20.)).bg(rgba(0xffffff55))),
                );
            }
            // The finger's key turns purple at once and clears on lift, slide or cancel.
            let (fill, border) = key_fill(state, self.touch.pressed_key == Some(i));
            let name = match &key {
                TouchKey::Key(k) => self.label(key_name(*k)),
                TouchKey::Action(a) => a.label.clone(),
            };
            strip = strip.child(
                div()
                    .id(("touch-key", i))
                    .role(Role::Button)
                    .aria_label(name.clone())
                    .when(!TOUCH_SCREEN, |d| d.tooltip(crate::browser::hint(name)))
                    .flex_shrink_0()
                    .h(px(KEY_STRIP_HEIGHT))
                    .w(px(width))
                    .rounded(px(3.))
                    .bg(rgba(fill))
                    .when_some(border, |d, border| d.border_1().rounded(px(4.)).border_color(rgba(border)))
                    .flex()
                    .items_center()
                    .justify_center()
                    .children(faces.next().flatten())
                    .child(self.raw_touch(RawTarget::Key { index: i, key: key.clone() }, cx))
                    .on_a11y_action(gpui::accesskit::Action::Click, {
                        let entity = cx.entity().downgrade();
                        let key = key.clone();
                        move |_, win, cx| {
                            let _ = entity.update(cx, |ui, cx| {
                                let result = ui.tap_key(&key, win, cx);
                                ui.result(result, cx);
                                cx.notify();
                            });
                        }
                    })
                    // A mouse; on touch screens, mouse_position stays pinned at
                    // touch-down, so hover callbacks would fire on every key
                    // scrolling past it and trigger redundant full renders.
                    .when(!TOUCH_SCREEN, |d| {
                        d.on_hover(
                            cx.listener(move |ui, inside, _, cx| ui.touch_hover(i + FIRST_KEY, *inside, cx)),
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener({
                                let key = key.clone();
                                move |ui, _, win, cx| {
                                    ui.touch.pressed_key = Some(i);
                                    // Arrows, ⌫ and Del act on press and repeat while held.
                                    if repeats(&key) {
                                        ui.hold_arrow(&key, win, cx);
                                    }
                                    cx.notify();
                                }
                            }),
                        )
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(|ui, _, _, cx| {
                                ui.touch.pressed_key = None;
                                ui.touch.stop_arrow();
                                cx.notify();
                            }),
                        )
                        .on_click(cx.listener(move |ui, _, win, cx| {
                            if repeats(&key) {
                                return;
                            }
                            let result = ui.tap_key(&key, win, cx);
                            ui.result(result, cx);
                            cx.notify();
                        }))
                    }),
            );
        }
        // The key row scrolls inside the full-width accessory bar. RawTarget::Strip
        // is appended after `strip` so per-key hitboxes run first in capture phase,
        // while touches on the blank lead or 2 px gaps still claim and slide the bar.
        layer.child(
            div()
                .absolute()
                .bottom_0()
                .w_full()
                .h(px(KEY_STRIP_HEIGHT))
                .occlude()
                .rounded(px(3.))
                .bg(rgba(KEY_BACKGROUND))
                .child(strip)
                .child(self.raw_touch(RawTarget::Strip, cx)),
        )
        .children(menu)
    }

    /// Floating button `index` at `place` (layer coordinates), laid out
    /// at `origin`: it takes the mouse; the caller adds its face, then its
    /// raw contacts.
    fn float_hit(&self, id: impl Into<ElementId>, index: usize, origin: [f32; 2], place: Rect, cx: &mut Context<Self>) -> Stateful<Div> {
        div()
            .id(id)
            .absolute()
            .occlude()
            .left(px(place.x))
            .top(px(place.y))
            .w(px(place.w))
            .h(px(place.h))
            .on_hover(cx.listener(move |ui, inside, _, cx| ui.touch_hover(index, *inside, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|ui, e, win, cx| ui.touch_release(e, win, cx)))
            .on_mouse_move(cx.listener(|ui, e, w, cx| ui.touch_motion(e, w, cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |ui, e: &MouseDownEvent, win, cx| {
                    ui.float_begin(index, None, e.position, origin, win, cx);
                    cx.stop_propagation();
                }),
            )
    }

    /// A floating button's tooltip (RemoteManager's keyboard button,
    /// TextSizeButton._init, Dictation._refresh).
    fn float_tooltip(&self, index: usize) -> &'static str {
        match index {
            KEYBOARD => "Tap to toggle keyboard; swipe up for Enter; hold to move",
            MIC if self.dictation.shown() => "Stop and send",
            MIC => "Dictation: hold to talk, or tap to start and stop",
            _ => "Text size · hold to move",
        }
    }

    fn touch_hover(&mut self, index: usize, inside: bool, cx: &mut Context<Self>) {
        if inside {
            self.touch.hovered = Some(index);
        } else if self.touch.hovered == Some(index) {
            self.touch.hovered = None;
            // A finger's key ends with its own contact, not with hover.
            if self.touch.key_touch.is_none() {
                self.touch.pressed_key = None;
                self.touch.stop_arrow();
            }
        }
        cx.notify();
    }

    fn hold_arrow(&mut self, key: &TouchKey, win: &mut Window, cx: &mut Context<Self>) {
        self.touch.sync_pane(self.pane);
        self.touch.stop_arrow();
        self.touch.arrow_held = true;
        let generation = self.touch.arrow;
        let started = self.touch.key_touch.as_ref().map_or_else(Instant::now, |t| t.began);
        let touch = self.touch.key_touch.is_some();
        let pending = touch;
        self.touch.arrow_pending = pending;
        if !pending {
            let result = self.send_held_arrow(key, win, cx);
            self.result(result, cx);
        }
        let palette_open = self.palette.open;
        let pane = self.pane;
        let key = key.clone();
        let window = win.window_handle();
        cx.spawn(async move |ui, cx| {
            let mut initial = pending;
            let first = if pending { SLIDE_GRACE } else { ARROW_HOLD_DELAY };
            let mut due = started + first;
            let mut wait = strip_key_wait(first, started.elapsed());
            let mut count = 0;
            loop {
                cx.background_executor().timer(wait).await;
                let held = window.update(cx, |_, win, cx| {
                    ui.update(cx, |ui, cx| {
                        // A stop, another arrow or another pane ends the repeat.
                        if ui.touch.arrow != generation || !ui.touch.arrow_held {
                            return false;
                        }
                        // Another pane or a hidden strip ends this hold and
                        // its chord, as a lift would.
                        if ui.pane != pane || ui.palette.open != palette_open || !ui.touch.strip {
                            ui.touch.stop_arrow();
                            return false;
                        }
                        ui.touch.mark_arrow_sent(touch);
                        let result = ui.send_held_arrow(&key, win, cx);
                        ui.result(result, cx);
                        true
                    }).unwrap_or(false)
                }).unwrap_or(false);
                if !held {
                    return;
                }
                let now = Instant::now();
                if initial {
                    initial = false;
                    due = (started + ARROW_HOLD_DELAY).max(now + arrow_interval(0));
                    wait = due.saturating_duration_since(now).max(Duration::from_millis(1));
                } else {
                    (due, wait) = next_repeat_deadline(due, now, arrow_interval(count));
                    count += 1;
                }
            }
        }).detach();
    }

    /// One send of the held arrow: it takes, then repeats, the hold's chord.
    fn send_held_arrow(&mut self, key: &TouchKey, win: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        self.touch.arrow_sending = true;
        let result = self.tap_key(key, win, cx);
        self.touch.arrow_sending = false;
        result
    }

    /// The key strip's height while it shows: the workspace ends above it.
    pub(crate) fn key_strip_reserve(&self) -> f32 {
        if self.touch.strip { KEY_STRIP_HEIGHT } else { 0. }
    }

    #[cfg(any(target_os = "ios", target_os = "android"))]
    fn strip_target(&self) -> bool {
        self.pane.is_some()
            && !self.graph.open
            && !self.tab_menu.open
            && self.pending_close.is_none()
            && self.messages.dialog.is_none()
            && self.osc_clipboard.consent.is_none()
            && self.close_state.failure.is_none()
            && !self.empty_session.is_failed()
            && !self.checkpoints.is_open()
            && self.editor.is_none()
            && !self.has_modal_mod_overlay()
            && !self.dictation.owns_keyboard()
    }

    /// Whether a live terminal pane (not the palette, embedded Queue Inspector,
    /// an open in-app/context menu, or a terminal tool mode such as copy mode,
    /// search or quick select) currently owns Android keyboard input.
    #[cfg(target_os = "android")]
    pub(crate) fn android_terminal_keyboard_active(&self, cx: &App) -> bool {
        let popup_menus = commands::PopupMenuOverlays {
            touch_menu: self.touch.menu.is_some(),
            title_context: self.title_context.is_some(),
            empty_context: self.empty_context.is_some(),
            text_menu: self.text_menu_visible_in_window(cx),
            link_menu: self.link_menu.is_some(),
            browser_menu: self.menu_items().is_some(),
            browser_toolbar_menu: self
                .browser_toolbar_menu
                .is_some_and(|(pane, _)| self.metadata.contains_key(&pane)),
        };
        let graph_menu_open = self.graph.wire_menu.is_some()
            || self.graph.reroute_menu.is_some()
            || self.graph.port_choice.is_some();
        let terminal_tool_active = self.pane.is_some_and(|pane| {
            self.mirrors.get(&pane).is_some_and(|mirror| mirror.tools.active())
        });
        TerminalKeyboardFlags {
            strip_target: self.strip_target(),
            palette_open: self.palette.open,
            embedded_queue_open: self.history_open() && !self.queue_windowed(),
            history_ime_focused: self.history_ime().is_some(),
            popup_menus,
            graph_menu_open,
            terminal_tool_active,
        }
        .terminal_active()
    }

    #[cfg(target_os = "android")]
    pub(crate) fn android_keyboard_target(&self, terminal: bool) -> KeyboardTarget {
        KeyboardTarget {
            connection: self.connection_generation,
            workspace: self.workspace.clone(),
            pane: self.pane,
            terminal,
        }
    }

    /// AndroidKeyboardInsets.update_inset: on a phone the key strip shows
    /// with the keyboard, for a terminal or browser pane. On Android the
    /// keyboard editor restarts for a new target or a Ctrl/Alt change.
    #[cfg(any(target_os = "ios", target_os = "android"))]
    pub(crate) fn sync_soft_keyboard(&mut self, window: &Window, cx: &App) {
        let strip_target = self.strip_target();
        // The open command line takes typing, but the strip stays for its
        // Esc, Tab and arrows (TouchKeyBar.key_target). Menus, embedded Queue
        // Inspector and terminal tools take keyboard input away from the PTY.
        #[cfg(target_os = "android")]
        let terminal = self.android_terminal_keyboard_active(cx);
        #[cfg(not(target_os = "android"))]
        let _ = cx;
        let keyboard_up = window.is_soft_keyboard_visible();
        // A read-only modal dialog has no keyboard destination: it hides it.
        let (seen, hide) = dismiss_for_modal(self.touch.dialog, self.read_only_dialog(), keyboard_up);
        self.touch.dialog = seen;
        if hide {
            window.set_soft_keyboard_visible(false);
        }
        // AndroidKeyboardInsets.shortcut_bar_only: above an iPad hardware
        // keyboard only the shortcut bar (<= 120 pt) shows; the terminal stays
        // above it, without the key strip.
        #[cfg(target_os = "ios")]
        let shortcut_bar = gpui_mobile::keyboard_height() <= SHORTCUT_BAR_MAX;
        #[cfg(not(target_os = "ios"))]
        let shortcut_bar = false;
        let strip = strip_target && keyboard_up && !shortcut_bar;
        if self.touch.strip && !strip {
            self.touch.clear_strip_state();
            self.dictation.set_mic_held(false);
        }
        self.touch.strip = strip;
        // Restored as soon as the keyboard closes or room returns.
        self.touch.compact = compact(strip, f32::from(window.viewport_size().height));
        self.docks.compact_keyboard_bands = self.touch.compact;
        #[cfg(target_os = "android")]
        {
            let target = self.android_keyboard_target(terminal);
            if let Some(shortcut) = self.touch.keyboard_reset(target) {
                gpui_mobile::android::graffitty::reset_android_keyboard(shortcut);
            }
        }
    }

    /// A modal dialog covers the native text fields.
    #[cfg(any(target_os = "ios", target_os = "android"))]
    pub(super) fn dialog_over_input(&self) -> bool {
        self.checkpoints.is_open() || self.read_only_dialog().is_some()
    }

    /// The open modal dialog that has no field to type into.
    #[cfg(any(target_os = "ios", target_os = "android"))]
    fn read_only_dialog(&self) -> Option<ModalDialog> {
        if self.pending_close.is_some() {
            Some(ModalDialog::Close)
        } else if self.messages.dialog.is_some() {
            Some(ModalDialog::Text)
        } else if self.osc_clipboard.consent.is_some() {
            Some(ModalDialog::ClipboardConsent)
        } else if self.close_state.failure.is_some() {
            Some(ModalDialog::Failure)
        } else if self.empty_session.is_failed() {
            Some(ModalDialog::EmptySession)
        } else if self.checkpoints.is_open() && !self.checkpoints.is_typing() {
            Some(ModalDialog::Checkpoint)
        } else if self.has_modal_mod_overlay() {
            Some(ModalDialog::ModOverlay)
        } else {
            None
        }
    }

    /// AndroidTerminalIme.finish_composition / iOS `finish_composition`: the
    /// keyboard's open syllable goes out as typed text before a strip key or
    /// shortcut, so the key follows it.
    pub(crate) fn finish_composition(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        #[cfg(target_os = "android")]
        if !self.composition.text.is_empty() {
            let text = self.composition.text.clone();
            gpui_mobile::android::graffitty::reset_android_keyboard(self.touch.modifier_masks().0 & 3 != 0);
            self.replace_text_in_range(None, &text, win, cx);
        }
        #[cfg(target_os = "ios")]
        if let Some(text) = gpui_mobile::ios::ffi::finish_composition() {
            if !text.is_empty() {
                self.replace_text_in_range(None, &text, win, cx);
            }
            self.unmark_text(win, cx);
        } else if !self.composition.text.is_empty() {
            let text = self.composition.text.clone();
            self.replace_text_in_range(None, &text, win, cx);
            self.unmark_text(win, cx);
        }
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        let _ = (win, cx);
    }

    /// The keyboard button's swipe up: Enter, as a strip key would send it.
    fn swipe_enter(&mut self, win: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        self.finish_composition(win, cx);
        self.touch.sync_pane(self.pane);
        let stroke = Keystroke::parse("enter")?;
        self.key(&stroke, input::KeyAction::Press, win, cx)?;
        self.key(&stroke, input::KeyAction::Release, win, cx)
    }

    /// The slide hints for a held button resting at `at` (layer
    /// coordinates): "< Slide to cancel" left of a recording microphone,
    /// and, once the finger has risen past [`mic_gesture::TRACK_SHOW`], the swipe-up
    /// track. The track rises from the button with the ↵ fixed in its top
    /// cap; the button travels up it, and the whole track turns purple when
    /// lifting will send. Nothing shows for a tap.
    fn swipe_hints(&self, press: &Press, at: [f32; 2], size: [f32; 2]) -> Vec<AnyElement> {
        let recording = press.button == MIC && self.dictation.recording();
        if !recording && press.button != KEYBOARD {
            return Vec::new();
        }
        let top = self.tab_bar_height() + at[1];
        let desktop = self.touch.status_mic_held();
        let track = mic_gesture::track(desktop, size[1]);
        let badge = mic_gesture::enter_badge(desktop, top);
        let mut hints = Vec::new();
        if let Some(since) = press.track_since {
            let appear = (since.elapsed().as_secs_f32() / TRACK_FADE.as_secs_f32()).min(1.);
            // Sliding toward cancel fades it.
            let canceling = ((-press.slide[0]).max(0.) / mic_gesture::SLIDE).min(1.);
            hints.push(
                div()
                    .absolute()
                    .left(px(at[0]))
                    .top(px(if badge { top + size[1] } else { top - track.travel }))
                    .w(px(size[0]))
                    .h(px(if badge { size[1] } else { size[1] + track.travel }))
                    .rounded_full()
                    .border_1()
                    .border_color(rgba(0xffffff29))
                    .bg(if press.enter { rgba(ARMED_PURPLE) } else { rgba(0x0000004d) })
                    .opacity(appear * (1. - canceling))
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(
                        div()
                            .h(px(size[1]))
                            .flex()
                            .items_center()
                            .child(svg().path("enter.svg").size(px(track.icon)).text_color(gpui::white())),
                    )
                    .into_any_element(),
            );
        }
        if recording && self.touch.cancel_hint_due(Instant::now()) {
            // Dictation's hint style: black at 30 %, 10 pt corners. It
            // fades as the button slides either way (Dictation._drag).
            let reach = if press.slide[1] < 0. { track.travel } else { mic_gesture::SLIDE };
            let slid = (press.slide[0].abs() + press.slide[1].abs()) / reach;
            hints.push(
                div()
                    .absolute()
                    .left(px(MARGIN))
                    .top(px(top))
                    .w(px((at[0] - 14. - MARGIN).max(0.)))
                    .h(px(size[1]))
                    .flex()
                    .items_center()
                    .justify_end()
                    .opacity(1. - slid.min(1.))
                    .child(
                        div()
                            .rounded(px(10.))
                            .bg(rgba(0x0000004d))
                            .text_color(gpui::white())
                            .px(px(10.))
                            .py(px(6.))
                            .text_size(px(14.))
                            .whitespace_nowrap()
                            .child(self.label("< Slide to cancel")),
                    )
                    .into_any_element(),
            );
        }
        hints
    }

    fn copy_chromium(&mut self, id: u64, cx: &mut Context<Self>) -> Result<()> {
        let stroke = Keystroke::parse(if cfg!(target_os = "macos") { "cmd-c" } else { "ctrl-c" })?;
        for event in [input::KeyAction::Press, input::KeyAction::Release] {
            if !self.chrome_key(id, &stroke, event, cx)? {
                self.browser_page_key(id, &stroke, event, cx)?;
            }
        }
        cx.notify();
        Ok(())
    }

    fn tap_key(&mut self, key: &TouchKey, win: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        // A modal mod dialog keeps every key from the workspace. The other
        // keys reach `Desktop::key`, where Esc closes it (`mod_overlay_key`).
        if acts_without_key(key) && self.has_modal_mod_overlay() {
            return Ok(());
        }
        // TouchKeyBar.press_key, start_arrow and cycle_modifier (Ctrl, Alt).
        if !matches!(key, TouchKey::Key(Key::Shift)) {
            self.finish_composition(win, cx);
        }
        self.touch.sync_pane(self.pane);
        let key = match key {
            TouchKey::Action(a) if a.action == Action::SendText => {
                if let Some(text) = &a.text {
                    self.replace_text_in_range(None, text, win, cx);
                }
                return Ok(());
            }
            TouchKey::Action(a) if a.action == Action::Copy => {
                if let Some(id) = self.pane
                    && id >= pane_id::CHROMIUM_BASE
                {
                    return self.copy_chromium(id, cx);
                }
                return self.perform(Action::Copy, cx);
            }
            TouchKey::Action(a) => return self.perform(a.action, cx),
            TouchKey::Key(k) => *k,
        };
        if let Some(i) = modifier(key) {
            self.touch.cycle(i);
            return Ok(());
        }
        if matches!(key, Key::Copy | Key::Paste) {
            if key == Key::Copy
                && let Some(id) = self.pane
                && id >= pane_id::CHROMIUM_BASE
            {
                return self.copy_chromium(id, cx);
            }
            return self.perform(
                if key == Key::Copy {
                    Action::Copy
                } else {
                    Action::Paste
                },
                cx,
            );
        }
        // Graffitty's key names never use `secondary-`, so the OS is moot.
        let stroke = Keystroke::parse_with_os(
            match key {
                Key::Escape => "escape",
                Key::PageUp => "pageup",
                Key::PageDown => "pagedown",
                Key::Backspace => "backspace",
                Key::Delete => "delete",
                _ => key_label(key),
            }
            .to_ascii_lowercase()
            .as_str(),
            gpui::OperatingSystem::Mac,
        )?;
        // At an empty prompt a hardware Backspace closes the palette. A
        // strip hold must stop there so repeats never reach the terminal.
        if self.palette.open {
            if matches!(key, Key::Backspace | Key::Delete) && self.palette.text.is_empty() {
                self.touch.stop_arrow();
                return Ok(());
            }
            if matches!(key, Key::Escape | Key::Tab | Key::Up | Key::Down | Key::Backspace | Key::Delete) {
                let modified = self.touch.stroke(&stroke, input::KeyAction::Press);
                self.touch.stroke(&stroke, input::KeyAction::Release);
                self.palette_key(modified.as_ref().unwrap_or(&stroke), input::KeyAction::Press, cx)?;
                cx.notify();
            }
            return Ok(());
        }
        self.key(&stroke, input::KeyAction::Press, win, cx)?;
        self.key(&stroke, input::KeyAction::Release, win, cx)
    }
}

/// Keys that act on press and repeat while held, on the arrows' timing
/// (`ARROW_HOLD_DELAY`, `arrow_interval`): the arrows, ⌫ and Del.
fn repeats(key: &TouchKey) -> bool {
    matches!(key, TouchKey::Key(Key::Left | Key::Right | Key::Up | Key::Down | Key::Backspace | Key::Delete))
}

/// `repeats`' keys by GPUI key name: a held one repeats the chord its first press took.
const REPEAT_NAMES: [&str; 6] = ["left", "right", "up", "down", "backspace", "delete"];

const KEY_GAP: f32 = 2.;
const DIVIDER_WIDTH: f32 = 7.;

/// Keep adjacent deletion keys together, including in a customized strip.
fn deletion_boundary(left: &TouchKey, right: &TouchKey) -> bool {
    let deletes = |key: &TouchKey| matches!(key, TouchKey::Key(Key::Delete | Key::Backspace));
    deletes(left) != deletes(right)
}

fn strip_content_width(layout: &[(f32, u8, bool)]) -> f32 {
    let gaps = layout.len().saturating_sub(1) as f32 * KEY_GAP;
    gaps + layout.iter().map(|&(width, _, divider)| {
        width + if divider { DIVIDER_WIDTH + KEY_GAP } else { 0. }
    }).sum::<f32>()
}

/// Forward delete's label and the ⌫ glyph.
const DELETE_RED: &str = "#ff5f57ff";
/// A strip key's background while a finger or the mouse holds it.
const KEY_PRESSED: u32 = 0x5a3d85ff;

/// A strip key's background and border: purple at once while held, over any
/// sticky state; an armed modifier keeps its grey border and a locked one its
/// blue border, so a press never hides which it is.
fn key_fill(state: u8, pressed: bool) -> (u32, Option<u32>) {
    let border = match state {
        0 => None,
        1 => Some(0x99a1ad99),
        _ => Some(0x94d1ffff),
    };
    let rest = match state {
        0 => KEY_BACKGROUND,
        1 => 0x3d424dff,
        _ => 0x1a4066ff,
    };
    (if pressed { KEY_PRESSED } else { rest }, border)
}

fn enter_fraction(y: f32, desktop: bool) -> f32 {
    let travel = mic_gesture::track(desktop, STATUS_MIC).travel;
    let t = ((-y - mic_gesture::TRACK_SHOW) / (travel - mic_gesture::TRACK_SHOW)).clamp(0., 1.);
    t * t * (3. - 2. * t)
}

// Follow the finger in both directions, even when the button covers the track icon.
fn swipe_face(face: Option<AnyElement>, y: f32, desktop: bool, side: f32) -> AnyElement {
    let mix = enter_fraction(y, desktop);
    let layer = || div().absolute().inset_0().flex().items_center().justify_center();
    let size = side * (0.34 + 0.16 * mix);
    div().relative().size(px(side)).flex_none()
        .child(layer().opacity(1. - mix).children(face))
        .child(layer().opacity(mix).child(svg().path("enter.svg").size(px(size)).text_color(gpui::white())))
        .into_any_element()
}

fn face_mode(hovered: bool, pressed: bool) -> &'static str {
    match (hovered, pressed) {
        (true, true) => "hover_pressed",
        (false, true) => "pressed",
        (true, false) => "hover",
        (false, false) => "normal",
    }
}

fn face_palette(text: bool) -> Value {
    let normal = if text { "#dfdfdfff" } else { "#ffffffff" };
    json!({"normal":normal, "hover":normal, "pressed":"#ffffffff", "hover_pressed":"#ffffffff",
        "disabled":if text { "#dfdfdf80" } else { "#ffffff66" }})
}

/// A strip key's face colors: Del and ⌫ are red, ⌫ as an outline at rest
/// and solid with a see-through × while pressed (the `touch-controls` mod).
fn key_palette(key: &TouchKey, text: bool) -> Value {
    let mut palette = face_palette(text);
    if matches!(key, TouchKey::Key(Key::Delete | Key::Backspace)) {
        for mode in ["normal", "hover", "pressed", "hover_pressed"] {
            palette[mode] = json!(DELETE_RED);
        }
    }
    palette
}

fn modifier(key: Key) -> Option<usize> {
    match key {
        Key::Ctrl => Some(0),
        Key::Alt => Some(1),
        Key::Shift => Some(2),
        _ => None,
    }
}
/// TouchKeyBar.KEYS' accessible names, its keys' tooltips.
fn key_name(key: Key) -> &'static str {
    match key {
        Key::Escape => "Escape",
        Key::Ctrl => "Control",
        Key::PageUp => "Page Up",
        Key::PageDown => "Page Down",
        Key::Delete => "Delete",
        key => key_label(key),
    }
}

fn key_label(key: Key) -> &'static str {
    match key {
        Key::Copy => "Copy",
        Key::Paste => "Paste",
        Key::Escape => "Esc",
        Key::Tab => "Tab",
        Key::Ctrl => "Ctrl",
        Key::Alt => "Alt",
        Key::Shift => "Shift",
        Key::Left => "Left",
        Key::Down => "Down",
        Key::Up => "Up",
        Key::Right => "Right",
        Key::Backspace => "Backspace",
        Key::Delete => "Del",
        Key::Home => "Home",
        Key::End => "End",
        Key::PageUp => "PgUp",
        Key::PageDown => "PgDn",
    }
}

#[cfg(test)]
mod arrow_tests {
    use super::{Controls, arrow_interval};
    use std::time::Duration;

    #[test]
    fn deletion_keys_share_a_divider_outside_the_hit_targets() {
        use super::{DEFAULT_TOUCH_KEYS, Key, TouchKey, deletion_boundary, strip_content_width};
        let keys = DEFAULT_TOUCH_KEYS.map(TouchKey::Key);
        let boundaries: Vec<_> = keys.windows(2).filter(|pair| deletion_boundary(&pair[0], &pair[1])).collect();
        assert_eq!(boundaries, [&[TouchKey::Key(Key::PageDown), TouchKey::Key(Key::Delete)][..]]);
        assert!(deletion_boundary(&TouchKey::Key(Key::Backspace), &TouchKey::Key(Key::Home)));
        assert_eq!(strip_content_width(&[]), 0.);
        // Three 36 pt keys with an 11 pt divider gap and a normal 2 pt gap.
        assert_eq!(strip_content_width(&[(36., 0, false), (36., 0, true), (36., 0, false)]), 121.);
    }

    #[test]
    fn delayed_touch_and_dispatch_do_not_restart_strip_deadlines() {
        use super::{SLIDE_GRACE, ARROW_HOLD_DELAY, strip_key_wait};
        let ms = Duration::from_millis;
        assert_eq!(strip_key_wait(SLIDE_GRACE, ms(0)), ms(100));
        assert_eq!(strip_key_wait(SLIDE_GRACE, ms(70)), ms(30));
        assert_eq!(strip_key_wait(ARROW_HOLD_DELAY, ms(115)), ms(135));
        assert_eq!(strip_key_wait(ms(80), ms(35)), ms(45));
        assert_eq!(strip_key_wait(SLIDE_GRACE, ms(500)), ms(1));
    }

    #[test]
    fn delayed_repeat_frame_carries_overshoot_without_bursting() {
        use super::next_repeat_deadline;
        use std::time::Instant;
        let ms = Duration::from_millis;
        let due = Instant::now();
        assert_eq!(next_repeat_deadline(due, due + ms(35), ms(80)), (due + ms(80), ms(45)));
        assert_eq!(next_repeat_deadline(due, due + ms(120), ms(80)), (due + ms(200), ms(80)));
        assert_eq!(next_repeat_deadline(due, due + ms(80), ms(80)), (due + ms(160), ms(80)));
    }

    #[test]
    fn capped_arrow_repeat_keeps_fifty_chords_per_second_at_sixty_hz() {
        let start = std::time::Instant::now();
        let mut due = start;
        let mut bar = Controls { strip: true, arrow_held: true, modifiers: [1, 0, 1], ..Controls::default() };
        let mut sends = 0;
        for frame in 0..60 {
            let now = start + Duration::from_secs_f64(frame as f64 / 60.);
            if now >= due {
                let chord = send(&mut bar, "right").unwrap();
                assert!(chord.modifiers.control && chord.modifiers.shift);
                due = super::next_repeat_deadline(due, now, arrow_interval(40 + sends)).0;
                sends += 1;
            }
        }
        assert_eq!(sends, 50);
        bar.stop_arrow();
        assert!(press(&mut bar, "right").is_none());
    }

    #[test]
    fn arrow_repeat_speeds_up_from_80_to_20_ms() {
        assert_eq!(super::ARROW_HOLD_DELAY, Duration::from_millis(250));
        assert_eq!(arrow_interval(0), Duration::from_secs_f32(0.08));
        assert_eq!(arrow_interval(4), Duration::from_secs_f32(0.06));
        assert_eq!(arrow_interval(40), Duration::from_secs_f32(0.02));
    }

    #[test]
    fn resizing_another_key_strip_preserves_this_strips_scroll() {
        let first = crate::elastic::Lists::default();
        let second = crate::elastic::Lists::default();
        let (a, b) = (first.get("touch-keys", true), second.get("touch-keys", true));
        let (left, right) = (Controls::default(), Controls::default());
        super::apply_strip_rest(&a, &left.strip_width, 500., 150.);
        a.handle().set_offset(gpui::point(gpui::px(-32.), gpui::px(0.)));
        super::apply_strip_rest(&b, &right.strip_width, 800., 220.);
        super::apply_strip_rest(&a, &left.strip_width, 500., 150.);
        assert_eq!(a.handle().offset().x, gpui::px(-32.));
        assert_eq!(b.handle().offset().x, gpui::px(-220.));
    }

    fn press(bar: &mut Controls, key: &str) -> Option<gpui::Keystroke> {
        let stroke = gpui::Keystroke { modifiers: Default::default(), key: key.into(), key_char: None };
        let pressed = bar.stroke(&stroke, super::input::KeyAction::Press);
        bar.stroke(&stroke, super::input::KeyAction::Release);
        pressed
    }

    /// The strip's own send of its held arrow (`Desktop::send_held_arrow`).
    fn send(bar: &mut Controls, key: &str) -> Option<gpui::Keystroke> {
        bar.arrow_sending = true;
        let pressed = press(bar, key);
        bar.arrow_sending = false;
        pressed
    }

    #[test]
    fn a_hardware_arrow_during_a_strip_hold_leaves_the_holds_chord_alone() {
        let mut bar = Controls { strip: true, modifiers: [0, 0, 1], ..Controls::default() };
        bar.arrow_held = true;
        assert!(send(&mut bar, "right").expect("first repeat").modifiers.shift);
        // A hardware ← meanwhile is an ordinary key: the Shift is spent.
        assert!(press(&mut bar, "left").is_none());
        // …and the held → keeps its Shift.
        for _ in 0..3 {
            assert!(send(&mut bar, "right").expect("still Shift").modifiers.shift);
        }
        // Even a hardware → during the hold is plain.
        assert!(press(&mut bar, "right").is_none());
    }

    #[test]
    fn a_hidden_strip_or_a_stopped_hold_never_replays_the_chord() {
        let mut bar = Controls { strip: true, modifiers: [0, 0, 1], ..Controls::default() };
        bar.arrow_held = true;
        assert!(send(&mut bar, "right").expect("first repeat").modifiers.shift);
        // The strip hides with the arrow still marked held.
        bar.strip = false;
        assert!(send(&mut bar, "right").is_none());
        assert!(press(&mut bar, "right").is_none());
        // Shown again after the hold ended (pane change, hide, lift): plain.
        bar.strip = true;
        bar.stop_arrow();
        bar.arrow_held = true;
        assert!(send(&mut bar, "right").is_none());
    }

    #[test]
    fn a_held_arrow_repeats_the_chord_its_first_press_took() {
        // TouchKeyBar.start_arrow: one-shot Shift, then hold →.
        let mut bar = Controls { strip: true, modifiers: [0, 0, 1], ..Controls::default() };
        bar.arrow_held = true;
        for _ in 0..4 {
            let stroke = send(&mut bar, "right").expect("every repeat keeps Shift");
            assert!(stroke.modifiers.shift && !stroke.modifiers.control);
        }
        assert_eq!(bar.modifiers, [0; 3], "the one-shot Shift is spent once");
        // Another key during the hold takes nothing from the arrow's chord.
        assert!(press(&mut bar, "a").is_none());
        // The lift ends the hold: the next arrow is plain.
        bar.stop_arrow();
        assert!(send(&mut bar, "right").is_none());
    }

    #[test]
    fn a_plain_held_arrow_stays_plain_and_a_lock_outlives_the_hold() {
        let mut bar = Controls { strip: true, ..Controls::default() };
        bar.arrow_held = true;
        assert!(send(&mut bar, "left").is_none());
        // Arming Ctrl mid-hold does not change the arrow already repeating.
        bar.modifiers = [1, 0, 0];
        assert!(send(&mut bar, "left").is_none());
        assert_eq!(bar.modifiers, [1, 0, 0]);
        // A locked Ctrl repeats with the arrow and stays locked after it.
        bar.stop_arrow();
        bar.modifiers = [2, 0, 0];
        bar.arrow_held = true;
        for _ in 0..3 {
            assert!(send(&mut bar, "up").expect("locked Ctrl").modifiers.control);
        }
        bar.stop_arrow();
        assert_eq!(bar.modifiers, [2, 0, 0]);
    }

    /// A held ⌫ or Del repeats the chord its first press took, as an arrow.
    #[test]
    fn a_held_backspace_or_delete_repeats_its_first_chord() {
        for name in super::REPEAT_NAMES {
            let mut bar = Controls { strip: true, modifiers: [1, 0, 0], ..Controls::default() };
            bar.arrow_held = true;
            for _ in 0..3 {
                assert!(send(&mut bar, name).expect("every repeat keeps Ctrl").modifiers.control, "{name}");
            }
            assert_eq!(bar.modifiers, [0; 3], "{name}: the one-shot Ctrl is spent once");
            bar.stop_arrow();
            assert!(send(&mut bar, name).is_none(), "{name}");
        }
    }

    /// A pressed key turns purple over any sticky state, and armed and locked
    /// keep distinct borders; the release restores each state's own fill.
    #[test]
    fn pressed_keys_turn_purple_and_keep_their_sticky_border() {
        use super::{KEY_BACKGROUND, KEY_PRESSED, key_fill};
        for state in 0..=2 {
            assert_eq!(key_fill(state, true).0, KEY_PRESSED, "state {state}");
            assert_eq!(key_fill(state, true).1, key_fill(state, false).1, "state {state} keeps its border");
            assert_ne!(key_fill(state, false).0, KEY_PRESSED, "state {state} clears on release");
        }
        assert_eq!(key_fill(0, false), (KEY_BACKGROUND, None));
        assert_ne!(key_fill(1, false), key_fill(2, false), "armed and locked differ");
        assert!(key_fill(1, false).1.is_some() && key_fill(2, false).1.is_some());
    }

    /// Del and ⌫ are red in every state; other keys are not.
    #[test]
    fn delete_and_backspace_are_red() {
        use super::{DELETE_RED, key_palette};
        use graffitty_client_config::config::{TouchKey, TouchKeyName as Key};
        let del = key_palette(&TouchKey::Key(Key::Delete), true);
        let back = key_palette(&TouchKey::Key(Key::Backspace), false);
        let tab = key_palette(&TouchKey::Key(Key::Tab), false);
        for mode in ["normal", "hover", "pressed", "hover_pressed"] {
            assert_eq!(del[mode], DELETE_RED, "{mode}");
            assert_eq!(back[mode], DELETE_RED, "{mode}");
            assert_ne!(tab[mode], DELETE_RED, "{mode}");
        }
    }

    /// The `touch-controls` face: ⌫ is a red outline at rest and, while
    /// pressed, one red even-odd shape whose × is a hole (the key's purple
    /// shows through); Del is a red text key.
    #[test]
    fn the_backspace_face_is_an_outline_at_rest_and_cut_out_while_pressed() {
        use graffitty_client_config::config::{TouchKey, TouchKeyName as Key};
        let mut host = graffitty_mods::Mods::new(graffitty_mods::Options {
            state_dir: None,
            log: Box::new(|_, _| {}),
            translate: Box::new(str::to_owned),
        })
        .unwrap();
        let source = include_str!("../mods/touch-controls/main.js");
        let copy = host.load_source("touch-controls", source, serde_json::json!({"part": "key"})).unwrap();
        let mut face = |key: Key, mode: &str| {
            host.set_props(copy, serde_json::json!({"part": "key", "key": key, "mode": mode, "locked": false,
                "locked_color": "#94d1ffff", "palette": super::key_palette(&TouchKey::Key(key), key == Key::Delete)}));
            host.frame(copy, (36., super::KEY_STRIP_HEIGHT), &mut graffitty_mods::MonospaceMeasure).unwrap().draws
        };
        let svg = |draws: Vec<graffitty_mods::Draw>| draws.into_iter().find_map(|draw| match draw {
            graffitty_mods::Draw::Svg { path, color, .. } => Some((path, color)),
            _ => None,
        }).expect("an icon");
        let (rest, rest_color) = svg(face(Key::Backspace, "normal"));
        assert!(rest.contains(r#"fill="none""#) && !rest.contains("evenodd"), "{rest}");
        for mode in ["pressed", "hover_pressed"] {
            let (pressed, color) = svg(face(Key::Backspace, mode));
            assert!(pressed.contains(r#"fill-rule="evenodd""#) && !pressed.contains(r#"fill="none""#), "{pressed}");
            assert_eq!(color, rest_color, "red at rest and pressed");
        }
        let (tab, tab_color) = svg(face(Key::Tab, "normal"));
        assert!(!tab.contains("evenodd"));
        assert_ne!(tab_color, rest_color, "only the delete keys are red");
        // Del is a label, not an icon.
        assert!(face(Key::Delete, "normal").iter().all(|draw| !matches!(draw, graffitty_mods::Draw::Svg { .. })));
    }

    #[test]
    fn modifiers_reset_like_the_reference_key_bar() {
        let mut bar = Controls { modifiers: [1, 2, 0], ..Controls::default() };
        bar.sync_pane(Some(3));
        assert_eq!(bar.modifiers, [0, 2, 0]);
        bar.modifiers[0] = 1;
        bar.sync_pane(Some(3));
        assert_eq!(bar.modifiers, [1, 2, 0]);
        bar.focus_lost();
        assert_eq!(bar.modifiers, [0; 3]);
    }
}

/// shared_modifiers_test: a keyboard sharing the bar's modifiers (IN-08).
#[cfg(test)]
mod shared_tests {
    use super::{
        Controls, KeyboardTarget, PeerCommand, PreSceneFallback, TerminalKeyboardFlags, input,
        key_release, touch_key_ime,
    };
    use gpui::{Keystroke, Modifiers};

    fn left() -> Keystroke {
        Keystroke { modifiers: Modifiers::default(), key: "left".into(), key_char: None }
    }

    fn shared(bar: &mut Controls, action: input::KeyAction) -> Keystroke {
        bar.shared_key = true;
        let stroke = bar.stroke(&left(), action).unwrap_or_else(left);
        bar.shared_key = false;
        stroke
    }

    #[test]
    fn deferred_click_and_strip_hide_keep_the_original_chord() {
        let mut bar = Controls { strip: true, ..Controls::default() };
        let plain = Modifiers::default();
        bar.cycle(0);
        bar.deferred_right(7);
        assert_eq!(bar.content_packet(7, plain, 2, 0), plain);
        assert_eq!(bar.content_packet(7, plain, 0, 2), plain);
        assert!(bar.content_packet(7, plain, 1, 0).control);
        bar.clear_strip_state();
        bar.strip = false;
        assert!(bar.content_packet(7, plain, 0, 1).control);
        assert_eq!(bar.content_packet(7, plain, 0, 0), plain);
    }

    #[test]
    fn shift_selects_one_drag_or_stays_locked_until_the_strip_closes() {
        let mut bar = Controls { strip: true, ..Controls::default() };
        let drag = |bar: &mut Controls| {
            assert!(bar.shift_drag_selects());
            for release in [false, false, true] {
                assert!(bar.pointer_modifiers(Modifiers::default(), release).shift);
            }
        };
        assert!(!bar.shift_drag_selects());
        bar.cycle(2);
        drag(&mut bar);
        assert!(!bar.shift_drag_selects());
        bar.cycle(2);
        bar.cycle(2);
        drag(&mut bar);
        drag(&mut bar);
        bar.clear_strip_state();
        bar.strip = false;
        assert!(!bar.shift_drag_selects());
        assert!(!bar.pointer_modifiers(Modifiers::default(), false).shift);
    }

    #[test]
    fn one_shot_ctrl_c_resets_the_editor_twice_and_preserves_release() {
        let mut bar = Controls { strip: true, ..Controls::default() };
        let target = KeyboardTarget { connection: 0, workspace: "main".into(), pane: Some(1), terminal: true };
        let plain = |key: &str| Keystroke { key: key.into(), key_char: Some(key.into()), modifiers: Modifiers::default() };
        assert_eq!(bar.keyboard_reset(target.clone()), None);
        bar.cycle(0);
        assert_eq!(bar.keyboard_reset(target.clone()), Some(true));
        let c = plain("c");
        let pressed = bar.stroke(&c, input::KeyAction::Press).unwrap();
        assert_eq!(pressed.key, "c");
        assert!(pressed.modifiers.control && pressed.key_char.is_none());
        let vt = graffitty_terminal_core::new_vt(80, 24, 100).unwrap();
        assert_eq!(encode_stroke(&vt, &pressed, input::KeyAction::Press), b"\x03");
        assert_eq!(bar.keyboard_reset(target.clone()), Some(false));
        let release = bar.stroke(&c, input::KeyAction::Release).unwrap();
        assert_eq!(release.key, "c");
        assert!(release.modifiers.control);
        assert_eq!(bar.keyboard_reset(target), None);
        assert!(bar.stroke(&plain("x"), input::KeyAction::Press).is_none());
    }

    #[test]
    fn shared_shift_survives_the_whole_hold_then_is_consumed() {
        let mut bar = Controls::default();
        assert!(bar.peer_command("keyboard", 1, PeerCommand::Hello));
        assert!(bar.peer_command("keyboard", 2, PeerCommand::Cycle(4)));
        assert_eq!(bar.modifier_masks(), (4, 0), "Keyboard Shift arms the hidden bar");
        assert!(shared(&mut bar, input::KeyAction::Press).modifiers.shift);
        for _ in 0..50 {
            assert!(shared(&mut bar, input::KeyAction::Repeat).modifiers.shift);
        }
        assert!(shared(&mut bar, input::KeyAction::Release).modifiers.shift);
        assert_eq!(bar.modifier_masks(), (0, 0), "The one-shot is spent");
        assert!(!shared(&mut bar, input::KeyAction::Press).modifiers.shift, "The next arrow is plain");
        // Without a shared key, a hidden bar still adds nothing.
        bar.peer_command("keyboard", 3, PeerCommand::Cycle(1));
        assert!(bar.stroke(&left(), input::KeyAction::Press).is_none());
    }

    #[test]
    fn bar_and_keyboard_share_state_and_reject_old_sessions() {
        let mut bar = Controls::default();
        bar.peer_command("current", 1, PeerCommand::Hello);
        bar.cycle(2);
        bar.peer_command("current", 2, PeerCommand::Cycle(4));
        assert_eq!(bar.modifier_masks(), (4, 4), "Shift in the other UI locks it");
        assert!(!bar.peer_command("old", 100, PeerCommand::Cycle(4)));
        assert!(!bar.peer_key("old", 101));
        assert_eq!(bar.modifier_masks(), (4, 4), "A stale keyboard changes nothing");
        assert!(bar.peer_command("current", 9, PeerCommand::Bye));
        assert!(bar.peer_state(true).is_none(), "Bye detaches the keyboard");
        assert_eq!(bar.modifier_masks(), (4, 4), "and keeps the bar's selection");
        bar.peer_command("replacement", 1, PeerCommand::Hello);
        bar.peer_command("replacement", 2, PeerCommand::Cycle(4));
        assert_eq!(bar.modifier_masks(), (0, 0), "The next keyboard cycles the kept lock off");
    }

    #[test]
    fn state_is_published_with_the_ack_and_on_change() {
        let mut bar = Controls::default();
        assert!(bar.peer_state(true).is_none(), "No keyboard, nothing to tell");
        bar.peer_command("k", 1, PeerCommand::Hello);
        assert_eq!(bar.peer_state(true), Some(("k".into(), 1, 0, 0)));
        assert_eq!(bar.peer_state(false), None, "Unchanged");
        bar.cycle(0);
        assert_eq!(bar.peer_state(false), Some(("k".into(), 1, 1, 0)), "A bar tap reaches the keyboard");
        bar.peer_key("k", 7);
        assert_eq!(bar.peer_state(true), Some(("k".into(), 7, 1, 0)));
    }

    /// TouchKeyBar.reset_keyboard_buffer: the strip's Ctrl or Alt restarts
    /// the keyboard editor in shortcut mode and back; Shift, an unchanged
    /// frame and a shared keyboard's own cycle do not.
    #[test]
    fn strip_ctrl_and_new_targets_restart_the_keyboard_editor() {
        let mut bar = Controls::default();
        let target = |connection: u64, workspace: &str, pane: Option<u64>, terminal: bool| KeyboardTarget {
            connection,
            workspace: workspace.into(),
            pane,
            terminal,
        };
        let pane = target(0, "main", Some(1), true);
        assert_eq!(bar.keyboard_reset(pane.clone()), None, "The first target is no move");
        bar.cycle(2);
        assert_eq!(bar.keyboard_reset(pane.clone()), None, "Shift keeps composing");
        bar.cycle(0);
        assert_eq!(bar.keyboard_reset(pane.clone()), Some(true), "Ctrl makes letters keys");
        assert_eq!(bar.keyboard_reset(pane.clone()), None);
        bar.strip = true;
        bar.stroke(&left(), input::KeyAction::Press);
        assert_eq!(bar.keyboard_reset(pane), Some(false), "The spent one-shot composes again");
        let pane2 = target(0, "main", Some(2), true);
        assert_eq!(bar.keyboard_reset(pane2.clone()), Some(false), "Another pane drops the syllable");
        bar.peer_command("k", 1, PeerCommand::Hello);
        bar.peer_command("k", 2, PeerCommand::Cycle(2));
        bar.keep_keyboard();
        assert_eq!(bar.keyboard_reset(pane2), None, "SwiftKey's own Alt keeps its gesture");
    }

    #[test]
    fn focus_loss_reconnect_session_switch_and_modal_transitions_invalidate_keyboard_target() {
        let mut bar = Controls::default();
        let main_pane = KeyboardTarget { connection: 1, workspace: "main".into(), pane: Some(7), terminal: true };
        assert_eq!(bar.keyboard_reset(main_pane.clone()), None);
        assert_eq!(bar.keyboard_target(), Some(&main_pane));

        // Same pane ID after reconnect or session switch still resets the keyboard editor.
        let reconnected = KeyboardTarget { connection: 2, workspace: "main".into(), pane: Some(7), terminal: true };
        assert_eq!(bar.keyboard_reset(reconnected.clone()), Some(false));
        let switched_session = KeyboardTarget { connection: 2, workspace: "other".into(), pane: Some(7), terminal: true };
        assert_eq!(bar.keyboard_reset(switched_session.clone()), Some(false));
        let tool_or_menu = KeyboardTarget { connection: 2, workspace: "other".into(), pane: Some(7), terminal: false };
        assert_eq!(bar.keyboard_reset(tool_or_menu), Some(false));

        // Window deactivation clears keyboard ownership until the window renders again.
        bar.focus_lost();
        assert_eq!(bar.keyboard_target(), None);
        assert_eq!(bar.keyboard_reset(switched_session.clone()), None);
        assert_eq!(bar.keyboard_target(), Some(&switched_session));
    }

    #[test]
    fn terminal_keyboard_flags_block_tool_modes_embedded_queue_and_open_menus() {
        let live = TerminalKeyboardFlags { strip_target: true, ..TerminalKeyboardFlags::default() };
        assert!(live.terminal_active());
        assert!(!TerminalKeyboardFlags { palette_open: true, ..live }.terminal_active());
        assert!(!TerminalKeyboardFlags { embedded_queue_open: true, ..live }.terminal_active());
        assert!(!TerminalKeyboardFlags { history_ime_focused: true, ..live }.terminal_active());
        assert!(!TerminalKeyboardFlags { graph_menu_open: true, ..live }.terminal_active());
        assert!(!TerminalKeyboardFlags { terminal_tool_active: true, ..live }.terminal_active());
        assert!(!TerminalKeyboardFlags { strip_target: false, ..live }.terminal_active());
        let popups = crate::commands::PopupMenuOverlays::default();
        for (name, popup_menus) in [
            ("touch_menu", crate::commands::PopupMenuOverlays { touch_menu: true, ..popups }),
            ("title_context", crate::commands::PopupMenuOverlays { title_context: true, ..popups }),
            ("empty_context", crate::commands::PopupMenuOverlays { empty_context: true, ..popups }),
            ("text_menu", crate::commands::PopupMenuOverlays { text_menu: true, ..popups }),
            ("link_menu", crate::commands::PopupMenuOverlays { link_menu: true, ..popups }),
            ("browser_menu", crate::commands::PopupMenuOverlays { browser_menu: true, ..popups }),
            (
                "browser_toolbar_menu",
                crate::commands::PopupMenuOverlays { browser_toolbar_menu: true, ..popups },
            ),
        ] {
            assert!(
                !TerminalKeyboardFlags { popup_menus, ..live }.terminal_active(),
                "open {name} must block Android live terminal keyboard ownership"
            );
        }
    }

    #[test]
    fn pre_scene_fallback_preserves_touched_down_across_unrelated_text() {
        let mut bar = Controls { strip: true, ..Controls::default() };
        let plain_c = Keystroke { modifiers: Modifiers::default(), key: "c".into(), key_char: Some("c".into()) };
        let plain_x = Keystroke { modifiers: Modifiers::default(), key: "x".into(), key_char: Some("x".into()) };
        let plain_a = Keystroke { modifiers: Modifiers::default(), key: "a".into(), key_char: Some("a".into()) };

        // Unrelated text (such as a flushed Hangul syllable) leaves Ctrl+c armed for its fallback.
        bar.cycle(0);
        assert!(bar.stroke(&plain_c, input::KeyAction::Press).is_some());
        assert_eq!(bar.resolve_pre_scene_fallback("한"), PreSceneFallback::Keep);
        assert_eq!(bar.resolve_pre_scene_fallback("c"), PreSceneFallback::Drop);
        assert_eq!(bar.resolve_pre_scene_fallback("c"), PreSceneFallback::Keep, "consumed once matched");

        // Alt+x stays intact across unrelated text too.
        bar.cycle(1);
        assert!(bar.stroke(&plain_x, input::KeyAction::Press).is_some());
        assert_eq!(bar.resolve_pre_scene_fallback("한"), PreSceneFallback::Keep);
        assert_eq!(bar.resolve_pre_scene_fallback("x"), PreSceneFallback::Drop);

        // One-shot Shift+a stays intact across unrelated text and uppercases only its own fallback.
        bar.cycle(2);
        assert!(bar.stroke(&plain_a, input::KeyAction::Press).is_some());
        assert_eq!(bar.resolve_pre_scene_fallback("한"), PreSceneFallback::Keep);
        assert_eq!(bar.resolve_pre_scene_fallback("a"), PreSceneFallback::Replace("A".into()));
        assert_eq!(bar.resolve_pre_scene_fallback("a"), PreSceneFallback::Keep);

        // Suspending touched_down around preedit commit keeps even matching-letter preedit safe.
        bar.cycle(0);
        assert!(bar.stroke(&plain_c, input::KeyAction::Press).is_some());
        let saved = bar.take_touched_down();
        assert_eq!(bar.resolve_pre_scene_fallback("c"), PreSceneFallback::Keep);
        bar.restore_touched_down(saved);
        assert_eq!(bar.resolve_pre_scene_fallback("c"), PreSceneFallback::Drop);
    }

    #[test]
    fn pre_scene_fallback_blocks_strip_ctrl_alt_and_preserves_oneshot_shift_case() {
        let mut bar = Controls { strip: true, ..Controls::default() };
        let plain_c = Keystroke { modifiers: Modifiers::default(), key: "c".into(), key_char: Some("c".into()) };
        let plain_x = Keystroke { modifiers: Modifiers::default(), key: "x".into(), key_char: Some("x".into()) };
        let plain_a = Keystroke { modifiers: Modifiers::default(), key: "a".into(), key_char: Some("a".into()) };

        // One-shot Ctrl+c must never leak plain 'c' before the first Event::Scene arrives.
        bar.cycle(0);
        assert!(bar.stroke(&plain_c, input::KeyAction::Press).is_some());
        assert_eq!(bar.resolve_pre_scene_fallback("c"), PreSceneFallback::Drop);

        // Locked Alt+x suppresses both press and repeat fallbacks.
        bar.cycle(1);
        bar.cycle(1);
        assert!(bar.stroke(&plain_x, input::KeyAction::Press).is_some());
        assert_eq!(bar.resolve_pre_scene_fallback("x"), PreSceneFallback::Drop);
        assert!(bar.stroke(&plain_x, input::KeyAction::Repeat).is_some());
        assert_eq!(bar.resolve_pre_scene_fallback("x"), PreSceneFallback::Drop);
        bar.stroke(&plain_x, input::KeyAction::Release);
        bar.cycle(1);

        // One-shot Shift+a delivers uppercase 'A' instead of leaking lowercase 'a'.
        bar.cycle(2);
        assert!(bar.stroke(&plain_a, input::KeyAction::Press).is_some());
        assert_eq!(bar.resolve_pre_scene_fallback("a"), PreSceneFallback::Replace("A".into()));

        // Unmodified letter stays unchanged.
        assert!(bar.stroke(&plain_a, input::KeyAction::Press).is_none());
        assert_eq!(bar.resolve_pre_scene_fallback("a"), PreSceneFallback::Keep);

        // Non-ASCII Shift text (e.g. Korean ㅃ) keeps its original UTF-8 text.
        let korean = Keystroke { modifiers: Modifiers::default(), key: "q".into(), key_char: Some("ㅃ".into()) };
        bar.cycle(2);
        assert!(bar.stroke(&korean, input::KeyAction::Press).is_some());
        assert_eq!(bar.resolve_pre_scene_fallback("ㅃ"), PreSceneFallback::Keep);
    }

    fn encode_stroke(vt: &graffitty_terminal_core::vt::Terminal<'_, '_>, stroke: &Keystroke, action: input::KeyAction) -> Vec<u8> {
        let name = stroke.key_char.as_deref().unwrap_or(&stroke.key);
        let m = stroke.modifiers;
        input::encode_action(vt, name, m.control, m.alt, m.shift, m.platform, action).unwrap()
    }

    #[test]
    fn touch_and_shared_shift_uppercase_letters_for_terminal_encoding() {
        let vt = graffitty_terminal_core::new_vt(80, 24, 100).unwrap();
        let plain_a = Keystroke { modifiers: Modifiers::default(), key: "a".into(), key_char: Some("a".into()) };

        // Visible strip: one-shot Shift uppercases one press, then returns to plain.
        let mut bar = Controls { strip: true, ..Controls::default() };
        bar.cycle(2);
        let pressed = bar.stroke(&plain_a, input::KeyAction::Press).expect("one-shot Shift modifies press");
        assert!(pressed.modifiers.shift);
        assert_eq!(pressed.key, "a");
        assert_eq!(pressed.key_char.as_deref(), Some("A"));
        assert_eq!(encode_stroke(&vt, &pressed, input::KeyAction::Press), b"A");
        let released = bar.stroke(&plain_a, input::KeyAction::Release).expect("release keeps press chord");
        assert!(released.modifiers.shift);
        assert_eq!(released.key_char.as_deref(), Some("A"));
        assert!(bar.stroke(&plain_a, input::KeyAction::Press).is_none(), "one-shot Shift is spent");
        assert_eq!(encode_stroke(&vt, &plain_a, input::KeyAction::Press), b"a");

        // Locked Shift uppercases repeated letters until cycled off.
        bar.cycle(2);
        bar.cycle(2);
        for _ in 0..2 {
            let locked = bar.stroke(&plain_a, input::KeyAction::Press).expect("locked Shift modifies press");
            assert_eq!(encode_stroke(&vt, &locked, input::KeyAction::Press), b"A");
            bar.stroke(&plain_a, input::KeyAction::Release);
        }

        // Hidden strip with a shared keyboard: one-shot Shift still uppercases once.
        let mut shared_bar = Controls::default();
        shared_bar.peer_command("keyboard", 1, PeerCommand::Hello);
        shared_bar.peer_command("keyboard", 2, PeerCommand::Cycle(4));
        shared_bar.shared_key = true;
        let shifted = shared_bar.stroke(&plain_a, input::KeyAction::Press).expect("shared Shift modifies press");
        assert_eq!(encode_stroke(&vt, &shifted, input::KeyAction::Press), b"A");
        shared_bar.stroke(&plain_a, input::KeyAction::Release);
        assert!(shared_bar.stroke(&plain_a, input::KeyAction::Press).is_none());
        shared_bar.shared_key = false;
    }

    #[test]
    fn shared_shortcuts_preserve_physical_key_and_shifted_punctuation() {
        let vt = graffitty_terminal_core::new_vt(80, 24, 100).unwrap();
        let mut bar = Controls::default();
        bar.peer_command("keyboard", 1, PeerCommand::Hello);
        bar.shared_key = true;

        // Shifted punctuation keeps physical key "1" and text "!" even when Shift is armed.
        bar.peer_command("keyboard", 2, PeerCommand::Cycle(4));
        let bang = Keystroke {
            modifiers: Modifiers { shift: true, ..Modifiers::default() },
            key: "1".into(),
            key_char: Some("!".into()),
        };
        let press = bar.stroke(&bang, input::KeyAction::Press).expect("armed Shift applies");
        assert_eq!(press.key, "1");
        assert_eq!(press.key_char.as_deref(), Some("!"));
        assert!(press.modifiers.shift);
        assert_eq!(encode_stroke(&vt, &press, input::KeyAction::Press), b"!");
        let release = bar.stroke(&bang, input::KeyAction::Release).expect("release keeps Shift");
        assert_eq!(release.key, "1");
        assert_eq!(release.key_char.as_deref(), Some("!"));
        assert!(release.modifiers.shift);

        // Ctrl+Shift clears key_char so the physical key encodes the chord.
        bar.peer_command("keyboard", 3, PeerCommand::Cycle(1));
        bar.peer_command("keyboard", 4, PeerCommand::Cycle(4));
        let letter_u = Keystroke { modifiers: Modifiers::default(), key: "u".into(), key_char: Some("u".into()) };
        let chord_press = bar.stroke(&letter_u, input::KeyAction::Press).expect("Ctrl+Shift applies");
        assert_eq!(chord_press.key, "u");
        assert_eq!(chord_press.key_char, None);
        assert!(chord_press.modifiers.control && chord_press.modifiers.shift);
        assert_eq!(
            encode_stroke(&vt, &chord_press, input::KeyAction::Press),
            input::encode_action(&vt, "u", true, false, true, false, input::KeyAction::Press).unwrap()
        );
        let chord_release = bar.stroke(&letter_u, input::KeyAction::Release).expect("release keeps Ctrl+Shift");
        assert_eq!(chord_release.key, "u");
        assert!(chord_release.modifiers.control && chord_release.modifiers.shift);
        bar.shared_key = false;
    }

    #[test]
    fn shared_shift_non_ascii_stays_on_ime_path_in_kitty_mode() {
        // IN-08: SwiftKey shared Shift + Korean Shift alternative (`ㅃ` on physical `q`)
        // keeps its UTF-8 text on the IME path even with Kitty keyboard reports enabled.
        let mut bar = Controls::default();
        bar.peer_command("keyboard", 1, PeerCommand::Hello);
        bar.peer_command("keyboard", 2, PeerCommand::Cycle(4));
        bar.shared_key = true;
        let original = Keystroke {
            modifiers: Modifiers { shift: true, ..Modifiers::default() },
            key: "q".into(),
            key_char: Some("ㅃ".into()),
        };
        let touched = bar.stroke(&original, input::KeyAction::Press);
        assert!(touched.is_some());
        let (ime_char, commit_preedit) = touch_key_ime(&original, touched.as_ref(), input::KeyAction::Press);
        assert_eq!(ime_char, Some("ㅃ"));
        assert!(!commit_preedit);
        let effective = touched.as_ref().unwrap();
        let terminal_key = key_release::TerminalKey {
            key: &effective.key,
            key_char: ime_char,
            control: effective.modifiers.control,
            platform: effective.modifiers.platform,
            option_as_alt: false,
            composing: false,
            kitty: true,
            ime_active: false,
        };
        assert!(terminal_key.defers_to_ime(), "non-ASCII Shift text must reach replace_text_in_range as UTF-8");
        bar.stroke(&original, input::KeyAction::Release);
        bar.shared_key = false;
    }

    #[test]
    fn touch_shift_printable_commits_open_preedit_before_encoding() {
        // Touch-strip Shift + ASCII letter bypasses OS IME so the encoder sends "A";
        // any open preedit must commit first so PTY output keeps input order.
        let vt = graffitty_terminal_core::new_vt(80, 24, 100).unwrap();
        let mut bar = Controls { strip: true, ..Controls::default() };
        bar.cycle(2);
        let original = Keystroke {
            modifiers: Modifiers::default(),
            key: "a".into(),
            key_char: Some("a".into()),
        };
        let touched = bar.stroke(&original, input::KeyAction::Press);
        let (ime_char, commit_preedit) = touch_key_ime(&original, touched.as_ref(), input::KeyAction::Press);
        assert_eq!(ime_char, None);
        assert!(commit_preedit, "touch-modified printable press commits active preedit first");
        let effective = touched.as_ref().unwrap();
        let terminal_key = key_release::TerminalKey {
            key: &effective.key,
            key_char: ime_char,
            control: effective.modifiers.control,
            platform: effective.modifiers.platform,
            option_as_alt: false,
            composing: false,
            kitty: false,
            ime_active: true,
        };
        assert!(!terminal_key.defers_to_ime());
        assert_eq!(encode_stroke(&vt, effective, input::KeyAction::Press), b"A");

        // Releases never commit preedit.
        let released = bar.stroke(&original, input::KeyAction::Release);
        let (release_ime_char, release_commit) = touch_key_ime(&original, released.as_ref(), input::KeyAction::Release);
        assert_eq!(release_ime_char, None);
        assert!(!release_commit);

        // Ctrl+non-ASCII still commits preedit and takes the chord encoder.
        bar.cycle(0);
        let hangul_q = Keystroke {
            modifiers: Modifiers::default(),
            key: "q".into(),
            key_char: Some("ㅃ".into()),
        };
        let ctrl_q = bar.stroke(&hangul_q, input::KeyAction::Press);
        let (ctrl_ime_char, ctrl_commit) = touch_key_ime(&hangul_q, ctrl_q.as_ref(), input::KeyAction::Press);
        assert_eq!(ctrl_ime_char, None);
        assert!(ctrl_commit);
    }

    #[test]
    fn ime_deferred_shift_non_ascii_leaves_no_stale_held_modifier_for_plain_key() {
        let hangul_q = Keystroke {
            modifiers: Modifiers { shift: true, ..Modifiers::default() },
            key: "q".into(),
            key_char: Some("ㅃ".into()),
        };
        let plain_q = Keystroke {
            modifiers: Modifiers::default(),
            key: "q".into(),
            key_char: Some("q".into()),
        };

        // Case 1: Desktop::key clears held state when deferring Shift+non-ASCII to IME.
        let mut bar = Controls::default();
        bar.peer_command("keyboard", 1, PeerCommand::Hello);
        bar.peer_command("keyboard", 2, PeerCommand::Cycle(4));
        bar.shared_key = true;
        let touched = bar.stroke(&hangul_q, input::KeyAction::Press);
        let (ime_char, commit_preedit) = touch_key_ime(&hangul_q, touched.as_ref(), input::KeyAction::Press);
        assert_eq!(ime_char, Some("ㅃ"));
        assert!(!commit_preedit);
        assert_eq!(bar.modifier_masks(), (0, 0), "one-shot Shift was consumed by the press");
        bar.clear_held(&hangul_q.key);
        bar.shared_key = false;
        assert!(bar.stroke(&plain_q, input::KeyAction::Repeat).is_none());
        assert!(bar.stroke(&plain_q, input::KeyAction::Release).is_none());

        // Case 2: Even if a prior release was dropped without clear_held, a fresh plain
        // Press clears any stale held entry so Repeat and Release never inject Shift or
        // uppercase "Q".
        let mut strip_bar = Controls { strip: true, ..Controls::default() };
        strip_bar.cycle(2);
        assert!(strip_bar.stroke(&hangul_q, input::KeyAction::Press).is_some());
        assert_eq!(strip_bar.modifier_masks(), (0, 0));
        assert!(strip_bar.stroke(&plain_q, input::KeyAction::Press).is_none());
        assert!(strip_bar.stroke(&plain_q, input::KeyAction::Repeat).is_none());
        assert!(strip_bar.stroke(&plain_q, input::KeyAction::Release).is_none());
    }
}

/// FloatingButtons, Dictation and TouchKeyBar timing: holds, slides
/// and key lifts.
#[cfg(test)]
mod hold_tests {
    use super::{Controls, HOLD, KeyEnd, Lift, MENU, MIC, MenuTap, Release, button_size, layout::Rect, menu_tap, mic_gesture::{self, SLIDE}, mobile_menu::COLLAPSED_WIDTH};
    use gpui::{Bounds, Pixels, Point, TouchPhase as Phase, point, px, size};
    use graffitty_client_config::config::{TouchKey, TouchKeyName as Key};
    use std::time::{Duration, Instant};

    const KEYBOARD: usize = 0;
    const TEXT_SIZE: usize = 1;

    fn at(x: f32, y: f32) -> Point<Pixels> {
        point(px(x), px(y))
    }

    fn ms(start: Instant, millis: u64) -> Instant {
        start + Duration::from_millis(millis)
    }

    /// The free area the tests drag in.
    const FREE: Rect = Rect { x: 8., y: 8., w: 300., h: 200. };

    fn press(bar: &mut Controls, button: usize, now: Instant, can_move: bool, stop_mic: bool) {
        bar.begin(button, Some(1), at(100., 100.), [100., 100.], now, can_move, true, stop_mic);
    }

    #[test]
    fn a_still_hold_unlocks_dragging_once_after_350_ms() {
        let mut bar = Controls::default();
        let t = Instant::now();
        press(&mut bar, KEYBOARD, t, true, false);
        assert!(!bar.hold_due(ms(t, 349)), "One 350 ms hold, not GPUI's 450 ms long press on top");
        assert!(bar.hold_due(ms(t, 350)));
        bar.start_drag();
        assert!(!bar.hold_due(ms(t, 900)), "Already dragging");
        assert!(bar.drag(at(150., 75.), FREE));
        assert_eq!(bar.press.as_ref().unwrap().to, [150., 75.], "The button follows the finger");
        assert!(bar.drag(at(1000., -1000.), FREE));
        assert_eq!(bar.press.as_ref().unwrap().to, [256., 8.], "Clamped inside the free area");
        assert_eq!(bar.anchors[KEYBOARD], [1., 1.], "Saved only when it lands");
        assert_eq!(
            bar.release(false, ms(t, 1200)),
            Release::Moved { button: KEYBOARD, to: [256., 8.] },
            "A drag does not toggle the keyboard"
        );
    }

    #[test]
    fn ending_a_floating_drag_releases_the_contact_and_allows_the_next_tap() {
        for canceled in [false, true] {
            let mut bar = Controls::default();
            bar.enabled = true;
            let t = Instant::now();
            press(&mut bar, KEYBOARD, t, true, false);
            assert!(bar.hold_due(t + HOLD));
            bar.start_drag();
            for x in [130., 160., 190.] {
                assert!(bar.drag(at(x, 80.), FREE));
                assert_eq!(bar.press.as_ref().unwrap().to, [x, 80.]);
            }
            let expected = if canceled { Release::Nothing } else {
                Release::Moved { button: KEYBOARD, to: [190., 80.] }
            };
            assert_eq!(bar.release(canceled, ms(t, 500)), expected);
            assert!(bar.press.is_none());
            assert_eq!(bar.release(false, ms(t, 510)), Release::Nothing);
            press(&mut bar, TEXT_SIZE, ms(t, 550), true, false);
            assert_eq!(bar.release(false, ms(t, 610)), Release::Tap { button: TEXT_SIZE, increase: true });
        }
    }

    #[test]
    fn the_floating_menu_owns_only_overlapping_native_fields() {
        use gpui::{Bounds, point, px, size};
        let bar = Controls::default();
        let field = Bounds::new(point(px(16.), px(50.)), size(px(280.), px(36.)));
        assert!(!bar.menu_over(field));
        let bounds = |left, width| Bounds::new(point(px(left), px(46.)), size(px(width), px(44.)));
        bar.menu_bounds.set(Some(bounds(12., 60.)));
        assert!(bar.menu_over(field));
        bar.menu_bounds.set(Some(bounds(296., 60.)));
        assert!(!bar.menu_over(field));
        bar.menu_bounds.set(Some(bounds(12., 320.)));
        assert!(bar.menu_over(field));
        bar.menu_bounds.set(None);
        assert!(!bar.menu_over(field));
    }

    #[test]
    fn the_main_menu_pill_taps_or_holds_to_move_like_the_others() {
        let mut bar = Controls::default();
        assert_eq!(bar.anchors[MENU], [0., 0.], "The menu starts at the top left below the tabs");
        assert_eq!(button_size(MENU, COLLAPSED_WIDTH), [60., 44.]);
        let t = Instant::now();
        press(&mut bar, MENU, t, true, false);
        assert_eq!(bar.release(false, ms(t, 120)), Release::Tap { button: MENU, increase: true });
        press(&mut bar, MENU, ms(t, 1000), true, false);
        assert!(bar.hold_due(ms(t, 1350)));
        bar.start_drag();
        assert!(bar.drag(at(150., 150.), FREE));
        assert_eq!(
            bar.release(false, ms(t, 1500)),
            Release::Moved { button: MENU, to: [150., 150.] },
            "A drag does not open the menu"
        );
    }

    #[test]
    fn the_main_menu_pill_widens_into_its_icon_bar_and_folds_back() {
        let mut bar = Controls::default();
        bar.menu_groups = 5;
        let t = Instant::now();
        assert_eq!(bar.menu_full_width(800.), 5. * 44. + 64., "MobileMenu.reflow");
        assert_eq!(bar.menu_full_width(200.), 176., "No wider than the screen less 24");
        assert_eq!(bar.menu_full_width(40.), COLLAPSED_WIDTH);
        bar.set_menu_expanded(true, Some(t));
        assert_eq!(bar.menu_progress(t), 0.);
        assert!(bar.menu_moving(ms(t, 120)));
        let half = bar.menu_progress(ms(t, 120));
        assert!(half > 0.5 && half < 1., "Cubic ease-out: past half way at half time, got {half}");
        assert_eq!(bar.menu_progress(ms(t, 240)), 1.);
        assert!(!bar.menu_moving(ms(t, 240)));
        bar.menu = Some(vec![2]);
        bar.set_menu_expanded(false, None);
        assert_eq!(bar.menu, None, "Folding closes the open menu");
        assert_eq!(bar.menu_progress(t), 0., "Back folds at once");
    }

    #[test]
    fn the_icon_bar_maps_taps_to_its_handles() {
        let width = 5. * 44. + 64.;
        assert_eq!(menu_tap(false, 5, width, 30., 0.), MenuTap::Expand);
        assert_eq!(menu_tap(true, 5, width, 4., 0.), MenuTap::Nothing, "The pill's margin");
        assert_eq!(menu_tap(true, 5, width, 8., 0.), MenuTap::Group(0));
        assert_eq!(menu_tap(true, 5, width, 8. + 44. * 4. + 43., 0.), MenuTap::Group(4));
        assert_eq!(menu_tap(true, 5, width, 8. + 44. * 5. + 2., 0.), MenuTap::Nothing, "The gap before the collapse button");
        assert_eq!(menu_tap(true, 5, width, width - 30., 0.), MenuTap::Collapse);
        // A narrow screen clips the icons; the collapse button stays reachable.
        assert_eq!(menu_tap(true, 5, 176., 176. - 52., 0.), MenuTap::Collapse);
        assert_eq!(menu_tap(true, 5, 176., 100., 0.), MenuTap::Group(2));
        // Overflowing icons scroll: a tap finds the icon under it, and the
        // collapse button covers what scrolls past the row.
        assert_eq!(menu_tap(true, 5, 176., 100., 88.), MenuTap::Group(4));
        assert_eq!(menu_tap(true, 5, 176., 8. + 116. + 1., 88.), MenuTap::Collapse);
    }

    #[test]
    fn moving_before_the_hold_cancels_both_tap_and_drag() {
        let mut bar = Controls::default();
        let t = Instant::now();
        press(&mut bar, KEYBOARD, t, true, false);
        assert!(bar.drag(at(117., 100.), FREE));
        assert!(!bar.hold_due(ms(t, 500)), "Moved past 16 px first");
        assert_eq!(bar.release(false, ms(t, 600)), Release::Nothing);
        // Jitter inside the slop still taps, on the half it landed on.
        press(&mut bar, TEXT_SIZE, t, true, false);
        assert!(bar.drag(at(110., 110.), FREE));
        assert_eq!(bar.release(false, ms(t, 120)), Release::Tap { button: TEXT_SIZE, increase: true });
    }

    #[test]
    fn the_text_size_face_marks_only_the_pressed_half() {
        let mut bar = Controls::default();
        let t = Instant::now();
        let half = |bar: &Controls| (bar.pressed_half(TEXT_SIZE), bar.capsule_tinted(TEXT_SIZE));
        assert_eq!(half(&bar), (None, false));
        // Each half while pressed; no whole-capsule tint. Lifting clears it.
        for (step, (increase, name)) in [(true, "plus"), (false, "minus")].into_iter().enumerate() {
            // Apart by more than a double tap, so no hold here moves the pair.
            let t = ms(t, step as u64 * 1000);
            bar.begin(TEXT_SIZE, Some(1), at(100., 100.), [100., 100.], t, true, increase, false);
            assert_eq!(half(&bar), (Some(name), false));
            assert!(bar.drag(at(105., 104.), FREE), "Jitter keeps the half pressed");
            assert_eq!(half(&bar), (Some(name), false));
            assert_eq!(bar.release(false, ms(t, 120)), Release::Tap { button: TEXT_SIZE, increase });
            assert_eq!(half(&bar), (None, false));
        }
        // Moving past the slop cancels the tap, and its half.
        let t = ms(t, 3000);
        press(&mut bar, TEXT_SIZE, t, true, false);
        assert!(bar.drag(at(117., 100.), FREE));
        assert_eq!(half(&bar), (None, false));
        assert_eq!(bar.release(false, ms(t, 200)), Release::Nothing);
        // Canceling clears it.
        let t = ms(t, 1000);
        press(&mut bar, TEXT_SIZE, t, true, false);
        bar.release(true, ms(t, 50));
        assert_eq!(half(&bar), (None, false));
        // A hold picks the pair up: the capsule tints, no half stays pressed.
        let t = ms(t, 1000);
        press(&mut bar, TEXT_SIZE, t, true, false);
        assert!(bar.hold_due(ms(t, HOLD.as_millis() as u64)));
        bar.start_drag();
        assert_eq!(half(&bar), (None, true));
        assert!(bar.drag(at(140., 120.), FREE));
        assert_eq!(half(&bar), (None, true));
        assert!(matches!(bar.release(false, ms(t, 900)), Release::Moved { button: TEXT_SIZE, .. }));
        assert_eq!(half(&bar), (None, false));
    }

    #[test]
    fn other_buttons_keep_the_purple_press_and_no_half() {
        let mut bar = Controls::default();
        let t = Instant::now();
        for button in [KEYBOARD, MIC] {
            press(&mut bar, button, t, true, false);
            assert_eq!((bar.pressed_half(button), bar.capsule_tinted(button)), (None, true));
            assert!(!bar.capsule_tinted(TEXT_SIZE));
            bar.release(true, ms(t, 50));
            assert!(!bar.capsule_tinted(button));
        }
    }

    #[test]
    fn a_locked_button_taps_after_a_long_hold() {
        let mut bar = Controls::default();
        let t = Instant::now();
        press(&mut bar, KEYBOARD, t, false, false);
        assert!(!bar.hold_due(ms(t, 1000)), "Dictation is busy: no move");
        assert_eq!(bar.release(false, ms(t, 1000)), Release::Tap { button: KEYBOARD, increase: true });
    }

    #[test]
    fn a_quick_mic_press_never_shows_slide_to_cancel() {
        for status in [true, false] {
            let mut bar = Controls::default();
            bar.enabled = !status;
            let t = Instant::now();
            let contact = (!status).then_some(1);
            bar.begin(MIC, contact, at(100., 100.), [86., 86.], t, !status, false, false);
            let hold = mic_gesture::HOLD.as_millis() as u64;
            assert!(!bar.cancel_hint_due(t) && !bar.cancel_hint_due(ms(t, hold - 1)), "A quick press shows no hint");
            assert!(bar.cancel_hint_due(ms(t, hold)), "The same press held HOLD shows it");
            assert!(bar.drag(at(80., 100.), FREE), "A short swipe keeps the press");
            assert_eq!(bar.release(false, ms(t, 50)), Release::Mic(Lift::Latch));
            assert!(!bar.cancel_hint_due(ms(t, hold)), "No press, no hint");
            bar.begin(MIC, contact, at(100., 100.), [86., 86.], ms(t, 1000), !status, false, true);
            assert!(!bar.cancel_hint_due(ms(t, 1000 + hold - 1)), "A new press starts its own hold");
            bar.press = None;
            bar.begin(KEYBOARD, contact, at(100., 100.), [86., 86.], t, true, false, false);
            assert!(!bar.cancel_hint_due(ms(t, 5000)), "Only the microphone shows it");
        }
    }

    #[test]
    fn a_quick_mic_press_jitter_never_draws_the_held_button() {
        for status in [true, false] {
            let mut bar = Controls::default();
            bar.enabled = !status;
            let t = Instant::now();
            let contact = (!status).then_some(1);
            bar.begin(MIC, contact, at(100., 100.), [86., 86.], t, !status, false, false);
            for jitter in [at(97., 98.), at(100., 90.), at(90., 101.), at(130., 100.)] {
                assert!(bar.drag(jitter, FREE));
                // touch.rs draws "held-status-mic" only for a non-zero slide.
                assert_eq!(bar.press.as_ref().unwrap().slide, [0.; 2], "{jitter:?} is a tap's jitter");
            }
            assert_eq!(bar.release(false, ms(t, 50)), Release::Mic(Lift::Latch), "The quick click still latches");
            bar.begin(MIC, contact, at(100., 100.), [86., 86.], ms(t, 1000), !status, false, true);
            assert!(bar.drag(at(100., 89.), FREE));
            assert_eq!(bar.press.as_ref().unwrap().slide, [0., -11.], "A slide moves the held button");
            assert!(bar.drag(at(100., 95.), FREE));
            assert_eq!(bar.press.as_ref().unwrap().slide, [0., -5.], "It follows back without jumping");
            assert!(bar.drag(at(100., 100.), FREE));
            assert!(bar.drag(at(100., 96.), FREE));
            assert_eq!(bar.press.as_ref().unwrap().slide, [0.; 2], "Back in place, jitter is ignored again");
        }
    }

    #[test]
    fn status_mic_captures_the_mouse_and_never_repositions_on_a_second_hold() {
        let mut bar = Controls::default();
        bar.enabled = false;
        let t = Instant::now();
        let origin = [86., 86.];
        bar.begin(MIC, None, at(100., 100.), origin, t, false, false, false);
        assert!(bar.status_mic_held());
        assert_eq!(bar.release(false, ms(t, 50)), Release::Mic(Lift::Latch));
        assert!(!bar.status_mic_held());
        bar.begin(MIC, None, at(100., 100.), origin, ms(t, 100), false, false, true);
        assert!(!bar.hold_due(ms(t, 600)));
        assert!(bar.drag(at(100., 20.), FREE));
        assert_eq!(bar.release(false, ms(t, 600)), Release::Mic(Lift::Send { enter: true }));
        bar.begin(MIC, None, at(100., 100.), origin, ms(t, 700), false, false, false);
        assert!(!bar.drag(at(20., 100.), FREE));
        assert_eq!(bar.release(true, ms(t, 750)), Release::Discard);
        assert!(!bar.status_mic_held());
    }

    #[test]
    fn swipe_faces_blend_before_enter_and_reverse_with_the_finger() {
        for (desktop, travel) in [(true, 40.), (false, 80.)] {
            let blend = |rise: f32| super::enter_fraction(-rise, desktop);
            assert_eq!(blend(10.), 0.);
            assert_eq!(blend((travel + 10.) / 2.), 0.5);
            assert_eq!(blend(travel), 1.);
            assert!(blend(travel - 5.) < 1.);
            assert_eq!(blend(0.), 0.);
        }
    }

    #[test]
    fn status_mic_sends_enter_on_its_short_track_and_floating_mic_keeps_the_long_one() {
        let mut bar = Controls::default();
        bar.enabled = false;
        let t = Instant::now();
        bar.begin(MIC, None, at(100., 100.), [86., 86.], t, false, false, false);
        assert!(bar.drag(at(100., 61.), FREE));
        assert!(!bar.press.as_ref().unwrap().enter, "39 px up is not yet Enter");
        assert!(bar.drag(at(100., 60.), FREE));
        let held = bar.press.as_ref().unwrap();
        assert!(held.enter && held.slide == [0., -mic_gesture::DESKTOP_SLIDE], "The held mic stops on the small ↵");
        assert_eq!(bar.release(false, ms(t, 50)), Release::Mic(Lift::Send { enter: true }));
        let mut floating = Controls::default();
        floating.enabled = true;
        floating.begin(MIC, None, at(100., 100.), [76., 76.], t, false, false, false);
        assert!(floating.drag(at(100., 60.), FREE));
        assert!(!floating.press.as_ref().unwrap().enter, "Touch controls keep the 80 px swipe");
    }

    #[test]
    fn the_microphone_hold_talks_and_a_quick_tap_keeps_recording() {
        let mut bar = Controls::default();
        let t = Instant::now();
        press(&mut bar, MIC, t, true, false);
        assert!(!bar.hold_due(ms(t, 1000)), "Its hold talks; it never moves on a single hold");
        assert_eq!(bar.release(false, ms(t, 1000)), Release::Mic(Lift::Send { enter: false }));
        press(&mut bar, MIC, ms(t, 5000), true, false);
        assert_eq!(bar.release(false, ms(t, 5100)), Release::Mic(Lift::Latch), "Tap: latched");
        press(&mut bar, MIC, ms(t, 9000), false, true);
        assert_eq!(bar.release(false, ms(t, 9100)), Release::Mic(Lift::Send { enter: false }), "Second tap stops");
    }

    #[test]
    fn the_microphone_slides_up_for_enter_and_left_to_cancel() {
        let mut bar = Controls::default();
        let t = Instant::now();
        press(&mut bar, MIC, t, true, false);
        assert!(bar.drag(at(100., 21.), FREE));
        assert!(!bar.press.as_ref().unwrap().enter, "79 px is short of Enter");
        assert!(bar.drag(at(105., 0.), FREE));
        assert!(bar.press.as_ref().unwrap().enter);
        assert!(bar.drag(at(100., -200.), FREE));
        assert_eq!(bar.press.as_ref().unwrap().slide, [0., -SLIDE], "The button follows at most 80 px");
        assert!(bar.drag(at(100., 40.), FREE));
        assert!(!bar.press.as_ref().unwrap().enter, "Sliding back inserts just the words");
        assert!(bar.drag(at(100., -100.), FREE));
        assert_eq!(bar.release(false, ms(t, 200)), Release::Mic(Lift::Send { enter: true }), "Even a quick slide sends");
        press(&mut bar, MIC, ms(t, 1000), true, false);
        assert!(bar.drag(at(21., 100.), FREE));
        assert!(!bar.drag(at(20., 105.), FREE), "80 px left cancels");
        assert_eq!(bar.release(true, ms(t, 1100)), Release::Discard);
    }

    #[test]
    fn the_keyboard_slides_up_for_enter_and_ignores_other_swipes() {
        let mut bar = Controls::default();
        let t = Instant::now();
        press(&mut bar, KEYBOARD, t, true, false);
        assert!(bar.press.as_ref().unwrap().track_since.is_none(), "A press alone shows no track");
        assert!(bar.drag(at(103., 92.), FREE));
        assert!(bar.press.as_ref().unwrap().track_since.is_none(), "A tap's jitter shows no track");
        assert!(bar.drag(at(100., 21.), FREE));
        assert!(bar.press.as_ref().unwrap().track_since.is_some(), "Rising past 10 pt shows the track");
        assert!(!bar.press.as_ref().unwrap().enter, "Below the ↵ end it is not armed");
        assert_eq!(bar.release(false, ms(t, 150)), Release::Nothing, "79 px up is a swipe that does nothing");
        press(&mut bar, KEYBOARD, ms(t, 500), true, false);
        assert!(bar.drag(at(-100., 98.), FREE));
        assert!(bar.press.as_ref().unwrap().track_since.is_none(), "Sideways shows no track");
        bar.release(false, ms(t, 600));
        press(&mut bar, KEYBOARD, ms(t, 1000), true, false);
        assert!(bar.drag(at(100., -200.), FREE));
        assert_eq!(bar.press.as_ref().unwrap().slide, [0., -SLIDE], "The button follows at most 80 px");
        assert_eq!(bar.release(false, ms(t, 1150)), Release::Enter);
        press(&mut bar, KEYBOARD, ms(t, 2000), true, false);
        assert!(bar.drag(at(-100., 100.), FREE), "Sliding left cancels nothing");
        assert_eq!(bar.press.as_ref().unwrap().slide, [0.; 2], "Sideways it stays put");
        assert_eq!(bar.release(false, ms(t, 2150)), Release::Nothing);
    }

    #[test]
    fn a_keyboard_hold_moves_it_despite_jitter_or_a_small_rise() {
        let mut bar = Controls::default();
        let t = Instant::now();
        press(&mut bar, KEYBOARD, t, true, false);
        assert!(bar.drag(at(102., 92.), FREE));
        let held = bar.press.as_ref().unwrap();
        assert!(held.track_since.is_none() && held.slide == [0.; 2], "A hold's jitter shows no track and leaves the button still");
        assert!(bar.hold_due(ms(t, 350)), "A still hold starts the move");
        bar.start_drag();
        assert!(bar.drag(at(60., 50.), FREE));
        assert_eq!(bar.release(false, ms(t, 900)), Release::Moved { button: KEYBOARD, to: [60., 50.] });
        press(&mut bar, KEYBOARD, ms(t, 2000), true, false);
        assert!(bar.drag(at(100., 87.), FREE));
        assert!(bar.press.as_ref().unwrap().track_since.is_some(), "Rising 13 pt shows the track");
        assert!(bar.hold_due(ms(t, 2350)), "A rise short of the 16 pt slop still lets the hold move it");
        bar.start_drag();
        let moving = bar.press.as_ref().unwrap();
        assert!(moving.track_since.is_none() && moving.slide == [0.; 2], "Moving hides the track");
        assert!(matches!(bar.release(false, ms(t, 2600)), Release::Moved { .. }), "The move neither toggles nor sends");
    }

    #[test]
    fn a_double_tap_hold_moves_the_microphone() {
        let mut bar = Controls::default();
        let t = Instant::now();
        press(&mut bar, MIC, t, true, false);
        assert_eq!(bar.release(false, ms(t, 100)), Release::Mic(Lift::Latch));
        // The first tap started recording: no move by itself, but the double-tap hold may.
        press(&mut bar, MIC, ms(t, 400), false, true);
        assert!(!bar.hold_due(ms(t, 400) + HOLD - Duration::from_millis(1)));
        assert!(bar.hold_due(ms(t, 400) + HOLD));
        bar.start_drag();
        assert_eq!(bar.release(false, ms(t, 1000)), Release::Moved { button: MIC, to: [100., 100.] }, "A move sends nothing");
        // Too slow a second press is an ordinary press.
        press(&mut bar, MIC, ms(t, 2000), true, false);
        bar.release(false, ms(t, 2100));
        press(&mut bar, MIC, ms(t, 2600), false, true);
        assert!(!bar.hold_due(ms(t, 3600)));
        // A canceled press discards only an unmoved microphone.
        assert_eq!(bar.release(true, ms(t, 3600)), Release::Discard);
    }

    fn key(bar: &mut Controls, id: u64, name: Key) {
        let bounds = Bounds::new(at(0., 0.), size(px(36.), px(36.)));
        bar.key_down(id, Some((4, TouchKey::Key(name), bounds)), at(18., 18.));
    }

    #[test]
    fn a_strip_key_taps_on_lift_unless_the_strip_slid() {
        let mut bar = Controls::default();
        key(&mut bar, 1, Key::Escape);
        assert_eq!(bar.pressed_key, Some(4), "Pressed at touch-down");
        assert_eq!(bar.key_contact(1, Phase::Moved, at(23., 18.)), KeyEnd::Claimed);
        assert_eq!(bar.pressed_key, Some(4));
        assert_eq!(bar.key_contact(1, Phase::Ended, at(23., 18.)), KeyEnd::Tap(TouchKey::Key(Key::Escape)));
        assert_eq!(bar.pressed_key, None);
        key(&mut bar, 2, Key::Ctrl);
        assert_eq!(bar.key_contact(2, Phase::Moved, at(27., 18.)), KeyEnd::Slide { from: at(18., 18.) }, "Past 8 px horizontally the strip slides");
        assert_eq!(bar.pressed_key, None, "Past 8 px the strip slides");
        assert_eq!(bar.modifiers, [0; 3], "No modifier latched");
        // Vertical drift outside the 36 pt bar still slides once horizontal travel exceeds 8 px.
        key(&mut bar, 3, Key::Alt);
        assert_eq!(bar.key_contact(3, Phase::Moved, at(20., -40.)), KeyEnd::Claimed);
        assert_eq!(bar.pressed_key, None, "Left key bounds vertically");
        assert_eq!(bar.key_contact(3, Phase::Moved, at(28., -60.)), KeyEnd::Slide { from: at(18., 18.) });
        // Blank lead area slides horizontally and lifts without tapping a key.
        bar.key_down(4, None, at(10., 18.));
        assert_eq!(bar.pressed_key, None);
        assert_eq!(bar.key_contact(4, Phase::Moved, at(22., -20.)), KeyEnd::Slide { from: at(10., 18.) });
    }

    #[test]
    fn tapping_the_deletion_divider_never_sends_a_key_but_dragging_scrolls() {
        let mut bar = Controls::default();
        let start = at(41., 18.);
        assert!(!bar.key_lands(false, 1, None, start));
        assert_eq!(bar.pressed_key, None);
        assert_eq!(bar.key_contact(1, Phase::Ended, at(48., 18.)), KeyEnd::Lifted);
        assert!(!bar.key_lands(false, 2, None, start));
        assert_eq!(bar.key_contact(2, Phase::Moved, at(53., 18.)), KeyEnd::Slide { from: start });
        assert!(!bar.arrow_held);
    }

    #[test]
    fn a_finger_braking_the_strip_presses_no_key() {
        let mut bar = Controls::default();
        let bounds = Bounds::new(at(0., 0.), size(px(36.), px(36.)));
        for name in [Key::Escape, Key::Left] {
            assert!(!bar.key_lands(true, 1, Some((4, TouchKey::Key(name), bounds)), at(18., 18.)));
            assert_eq!(bar.pressed_key, None, "{name:?} is not pressed");
            assert_eq!(bar.key_contact(1, Phase::Ended, at(18., 18.)), KeyEnd::Other);
        }
        // The strip rests now: the next finger presses.
        assert!(bar.key_lands(false, 2, Some((4, TouchKey::Key(Key::Escape), bounds)), at(18., 18.)));
        assert_eq!(bar.pressed_key, Some(4));
        assert!(!bar.key_lands(false, 3, Some((5, TouchKey::Key(Key::Tab), bounds)), at(54., 18.)), "One key at a time");
    }

    #[test]
    fn after_first_send_drift_cannot_slide_the_strip_even_after_leaving_the_key() {
        let mut bar = Controls::default();
        key(&mut bar, 1, Key::Left);
        bar.arrow_held = true;
        bar.arrow_pending = true;
        bar.mark_arrow_sent(true);
        assert!(!bar.arrow_pending);
        for x in [29., 44., 70.] {
            assert_eq!(bar.key_contact(1, Phase::Moved, at(x, 18.)), KeyEnd::Claimed);
            assert_eq!(bar.arrow_held, x < 36.);
        }
        assert_eq!(bar.key_contact(1, Phase::Ended, at(70., 18.)), KeyEnd::Lifted);
        key(&mut bar, 2, Key::Left);
        assert!(matches!(bar.key_contact(2, Phase::Moved, at(32., 18.)), KeyEnd::Slide { .. }));
    }

    #[test]
    fn a_quick_release_sends_the_pending_key_once_and_a_swipe_cancels_it() {
        let mut bar = Controls::default();
        for name in [Key::Backspace, Key::Delete, Key::Up, Key::Down, Key::Left, Key::Right] {
            for phase in [Phase::Ended, Phase::Moved, Phase::Cancelled] {
                key(&mut bar, 1, name);
                bar.arrow_held = true;
                bar.arrow_pending = true;
                let x = if phase == Phase::Moved { 31. } else { 18. };
                let end = bar.key_contact(1, phase, at(x, 18.));
                assert_eq!(matches!(end, KeyEnd::Tap(_)), phase == Phase::Ended);
                assert!(!bar.arrow_pending && !bar.arrow_held);
                assert_eq!(bar.key_contact(1, Phase::Ended, at(x, 18.)), KeyEnd::Other);
            }
        }
    }

    #[test]
    fn dragging_an_arrow_never_taps_and_repeating_never_adds_a_release_key() {
        let mut bar = Controls::default();
        for phase in [Phase::Moved, Phase::Ended] {
            key(&mut bar, 1, Key::Right);
            bar.arrow_held = true;
            let result = bar.key_contact(1, phase, at(30., 18.));
            assert!(matches!(result, KeyEnd::Slide { .. } | KeyEnd::Lifted));
            assert!(!bar.arrow_held);
        }
        key(&mut bar, 1, Key::Right);
        bar.arrow_held = true;
        assert_eq!(bar.key_contact(1, Phase::Ended, at(18., 18.)), KeyEnd::Lifted);
    }

    #[test]
    fn a_held_arrow_stops_on_lift_leaving_or_a_second_finger() {
        let mut bar = Controls::default();
        for (end, expected) in [
            ((1, Phase::Ended, at(18., 18.)), KeyEnd::Lifted),
            ((1, Phase::Cancelled, at(18., 18.)), KeyEnd::Lifted),
            ((2, Phase::Started, at(300., 18.)), KeyEnd::Other),
        ] {
            key(&mut bar, 1, Key::Left);
            bar.arrow_held = true;
            assert_eq!(bar.key_contact(end.0, end.1, end.2), expected);
            assert!(!bar.arrow_held, "{:?} stops the repeat", end.1);
        }
        // After a second finger stops arrow repeat, lifting the first arrow does not tap.
        assert_eq!(bar.key_contact(1, Phase::Ended, at(18., 18.)), KeyEnd::Lifted);
        let bounds = Bounds::new(at(0., 0.), size(px(36.), px(36.)));
        bar.key_down(3, Some((4, TouchKey::Key(Key::Up), bounds)), at(18., 32.));
        bar.arrow_held = true;
        assert_eq!(bar.key_contact(3, Phase::Moved, at(18., 37.)), KeyEnd::Claimed);
        assert_eq!(bar.pressed_key, None);
        assert!(!bar.arrow_held, "Leaving the key stops it, as the reference mouse_exited");
        assert_eq!(bar.key_contact(3, Phase::Ended, at(18., 37.)), KeyEnd::Lifted, "An arrow released outside its key sends nothing");
    }

    #[test]
    fn a_second_finger_during_slide_grace_stops_repeat_without_dropping_a_clean_tap() {
        for name in [Key::Backspace, Key::Delete, Key::Up, Key::Down, Key::Left, Key::Right] {
            // Rollover tap during SLIDE_GRACE: second finger cancels hold/repeat,
            // clean lift inside the key still emits one tap.
            let mut bar = Controls::default();
            key(&mut bar, 1, name);
            bar.arrow_held = true;
            bar.arrow_pending = true;
            let gen_before = bar.arrow;
            assert_eq!(bar.key_contact(2, Phase::Started, at(300., 18.)), KeyEnd::Other);
            assert_ne!(bar.arrow, gen_before, "{name:?}: repeat timer generation advances");
            assert!(!bar.arrow_held, "{name:?}: repeat stops");
            assert!(bar.arrow_pending, "{name:?}: pre-grace tap stays pending");
            assert_eq!(bar.pressed_key, Some(4));
            assert_eq!(bar.key_contact(1, Phase::Ended, at(18., 18.)), KeyEnd::Tap(TouchKey::Key(name)));
            assert!(!bar.arrow_pending && !bar.arrow_held);

            // Sliding or leaving bounds after the second finger still cancels the tap.
            key(&mut bar, 1, name);
            bar.arrow_held = true;
            bar.arrow_pending = true;
            assert_eq!(bar.key_contact(2, Phase::Started, at(300., 18.)), KeyEnd::Other);
            assert!(matches!(bar.key_contact(1, Phase::Moved, at(30., 18.)), KeyEnd::Slide { .. }));
            assert!(!bar.arrow_pending);

            key(&mut bar, 1, name);
            bar.arrow_held = true;
            bar.arrow_pending = true;
            assert_eq!(bar.key_contact(2, Phase::Started, at(300., 18.)), KeyEnd::Other);
            assert_eq!(bar.key_contact(1, Phase::Moved, at(18., 40.)), KeyEnd::Claimed);
            assert!(!bar.arrow_pending);
            assert_eq!(bar.key_contact(1, Phase::Ended, at(18., 18.)), KeyEnd::Lifted);

            // Once the initial press already fired, a second finger stops repeat with no extra tap.
            key(&mut bar, 1, name);
            bar.arrow_held = true;
            bar.arrow_pending = true;
            bar.mark_arrow_sent(true);
            assert_eq!(bar.key_contact(2, Phase::Started, at(300., 18.)), KeyEnd::Other);
            assert!(!bar.arrow_held && !bar.arrow_pending);
            assert_eq!(bar.key_contact(1, Phase::Ended, at(18., 18.)), KeyEnd::Lifted);
        }
    }

    /// A press already sent its key, so even a quick lift adds nothing.
    #[test]
    fn backspace_delete_and_arrows_never_send_again_on_lift() {
        for name in [Key::Backspace, Key::Delete, Key::Up, Key::Down, Key::Left, Key::Right] {
            assert!(super::repeats(&TouchKey::Key(name)), "{name:?}");
            let mut bar = Controls::default();
            key(&mut bar, 1, name);
            bar.arrow_held = true;
            assert_eq!(bar.key_contact(1, Phase::Ended, at(18., 18.)), KeyEnd::Lifted, "{name:?} already sent on press");
            for end in [(1, Phase::Cancelled, at(18., 18.)), (1, Phase::Moved, at(18., 40.)), (2, Phase::Started, at(300., 18.))] {
                key(&mut bar, 1, name);
                bar.arrow_held = true;
                bar.key_contact(end.0, end.1, end.2);
                assert!(!bar.arrow_held, "{name:?}: {:?} stops the repeat", end.1);
            }
        }
        for name in [Key::Tab, Key::Escape, Key::Home, Key::Ctrl, Key::Copy] {
            assert!(!super::repeats(&TouchKey::Key(name)), "{name:?}");
        }
    }

    /// Every strip key, modifiers included, shows pressed from touch-down
    /// until its lift, cancel or slide.
    #[test]
    fn every_strip_key_shows_pressed_until_release_or_cancel() {
        for name in [Key::Ctrl, Key::Shift, Key::Tab, Key::Backspace, Key::Delete, Key::Left] {
            for (phase, to) in [(Phase::Ended, at(18., 18.)), (Phase::Cancelled, at(18., 18.)), (Phase::Moved, at(40., 18.))] {
                let mut bar = Controls::default();
                key(&mut bar, 1, name);
                assert_eq!(bar.pressed_key, Some(4), "{name:?} pressed at once");
                bar.key_contact(1, phase, to);
                assert_eq!(bar.pressed_key, None, "{name:?} cleared by {phase:?}");
            }
        }
    }

    /// & French hint check: while finger 0 holds the microphone past HOLD, a
    /// second finger (id 1) scrolling elsewhere never drops or cancels finger
    /// 0's mic hold, and the shared catalog's French cancel hint is concise.
    #[test]
    fn second_finger_leaves_held_mic_recording_and_fr_cancel_hint_is_concise() {
        assert_eq!(
            graffitty_client_core::localization::text("fr", "< Slide to cancel"),
            "< Faire glisser pour annuler"
        );
        assert_eq!(
            graffitty_client_core::localization::text("en-US", "< Slide to cancel"),
            "< Slide to cancel"
        );

        let mut bar = Controls::default();
        bar.enabled = true;
        let t = Instant::now();
        bar.begin(MIC, Some(0), at(300., 700.), [274., 674.], t, true, false, false);
        assert!(bar.mic_pressed());
        assert!(!bar.cancel_hint_due(ms(t, 100)));
        assert!(bar.cancel_hint_due(ms(t, HOLD.as_millis() as u64)));

        // A second finger (e.g. scrolling the live dictation preview) is not claimed
        // by strip/button press tracking and leaves finger 0's microphone hold intact.
        assert!(!bar.key_lands(false, 1, None, at(150., 500.)));
        for (phase, pt) in [
            (Phase::Started, at(150., 500.)),
            (Phase::Moved, at(150., 555.)),
            (Phase::Ended, at(150., 555.)),
        ] {
            assert_eq!(bar.key_contact(1, phase, pt), KeyEnd::Other);
            assert!(bar.mic_pressed(), "second finger {phase:?} must not drop mic hold");
            assert_eq!(bar.press.as_ref().and_then(|p| p.contact), Some(0));
            assert!(bar.cancel_hint_due(ms(t, HOLD.as_millis() as u64 + 100)));
        }

        // Lifting finger 0 still sends normally.
        assert_eq!(
            bar.release(false, ms(t, HOLD.as_millis() as u64 + 250)),
            Release::Mic(Lift::Send { enter: false })
        );
    }

    /// L175-179: reversing expansion at 50 ms continues smoothly from the
    /// mid-flight progress without jumping and settles at collapsed width
    /// with no stale animation.
    #[test]
    fn reversing_menu_expansion_mid_flight_settles_at_collapsed_width() {
        let mut bar = Controls::default();
        bar.menu_groups = 5;
        let t = Instant::now();
        bar.set_menu_expanded(true, Some(t));
        let reverse_at = ms(t, 50);
        let mid = bar.menu_progress(reverse_at);
        assert!(mid > 0. && mid < 1., "expected mid-flight progress, got {mid}");
        assert!(bar.menu_width(390., reverse_at) > COLLAPSED_WIDTH);
        assert!(bar.menu_moving(reverse_at));

        bar.set_menu_expanded(false, Some(reverse_at));
        assert!(!bar.menu_expanded);
        assert!((bar.menu_progress(reverse_at) - mid).abs() < 1e-6, "no jump at reversal");
        let partway = bar.menu_progress(ms(reverse_at, 120));
        assert!(partway > 0. && partway < mid, "collapsing smoothly: mid={mid}, partway={partway}");
        assert!(bar.menu_moving(ms(reverse_at, 120)));

        let settled = ms(reverse_at, 240);
        assert_eq!(bar.menu_progress(settled), 0.);
        assert_eq!(bar.menu_width(390., settled), COLLAPSED_WIDTH);
        assert!(!bar.menu_moving(settled));
    }

    /// L119-127, L181-189 & narrow horizontal scroll: holding an icon or collapse
    /// handle on an expanded menu moves the bar without toggling it or opening a
    /// popup, and sideways drags past 12 pt on overflowing icons hand off to
    /// horizontal icon scrolling instead of activating a tap.
    #[test]
    fn dragging_expanded_menu_keeps_it_expanded_and_opens_no_popup() {
        let mut bar = Controls::default();
        bar.menu_groups = 5;
        bar.set_menu_expanded(true, None);
        let free = Rect::new([8., 8.], [374., 344.]);
        let t = Instant::now();

        // Hold on an icon slot, then on the collapse handle: both move the expanded bar.
        for (i, press_x) in [30., 260.].into_iter().enumerate() {
            let start = ms(t, i as u64 * 1000);
            bar.begin(MENU, Some(1), at(press_x, 30.), [8., 8.], start, true, false, false);
            assert!(bar.menu_expanded && bar.menu.is_none());
            assert!(!bar.hold_due(ms(start, 349)));
            assert!(bar.hold_due(ms(start, 350)));
            bar.start_drag();
            assert!(bar.drag(at(press_x + 40., 180.), free));
            assert_eq!(
                bar.release(false, ms(start, 500)),
                Release::Moved { button: MENU, to: [48., 158.] }
            );
            assert!(bar.menu_expanded, "dragging an expanded bar must not collapse it");
            assert_eq!(bar.menu, None, "dragging an icon must not open a popup");
        }

        // On a narrow 280 pt viewport, 5 icons overflow: sideways drag past 12 pt over
        // an icon claims horizontal scrolling; vertical drag or collapse-chevron drag does not.
        let narrow = bar.menu_full_width(280.);
        assert!(narrow <= 280. - 24.);
        assert!(super::menu_icons_drag(5, narrow, 40., [15., 2.]));
        assert!(!super::menu_icons_drag(5, narrow, 40., [10., 0.]), "inside 12 pt slop");
        assert!(!super::menu_icons_drag(5, narrow, 40., [5., 20.]), "mostly vertical");
        assert!(!super::menu_icons_drag(5, narrow, narrow - 24., [25., 0.]), "on collapse chevron");
        let wide = bar.menu_full_width(800.);
        assert!(!super::menu_icons_drag(5, wide, 40., [25., 0.]), "no overflow on wide screen");
    }

    /// L187-190: when the first microphone tap began while movement was disallowed
    /// (dictation busy), a double-tap + hold within DOUBLE_TAP must not unlock
    /// repositioning.
    #[test]
    fn busy_microphone_double_tap_hold_cannot_reposition() {
        let mut bar = Controls::default();
        let t = Instant::now();
        press(&mut bar, MIC, t, false, true);
        assert_eq!(bar.release(false, ms(t, 50)), Release::Mic(Lift::Send { enter: false }));
        press(&mut bar, MIC, ms(t, 150), false, true);
        assert!(!bar.hold_due(ms(t, 150) + HOLD), "busy first tap cannot arm double-tap drag");
        assert!(!bar.hold_due(ms(t, 150) + Duration::from_secs(1)));
        assert_eq!(bar.release(true, ms(t, 1200)), Release::Discard);

        // Even if dictation clears before the second tap, a busy first tap cannot arm drag.
        let t2 = ms(t, 2000);
        press(&mut bar, MIC, t2, false, true);
        assert_eq!(bar.release(false, ms(t2, 50)), Release::Mic(Lift::Send { enter: false }));
        press(&mut bar, MIC, ms(t2, 150), true, false);
        assert!(!bar.hold_due(ms(t2, 150) + HOLD));
        assert_eq!(bar.release(true, ms(t2, 600)), Release::Discard);

        // A quick tap on another button never arms a microphone double-tap hold.
        let t3 = ms(t, 4000);
        press(&mut bar, KEYBOARD, t3, true, false);
        assert_eq!(bar.release(false, ms(t3, 50)), Release::Tap { button: KEYBOARD, increase: true });
        press(&mut bar, MIC, ms(t3, 150), true, false);
        assert!(!bar.hold_due(ms(t3, 150) + HOLD));
        assert_eq!(bar.release(true, ms(t3, 600)), Release::Discard);
    }

    /// L129-132: moving the microphone far past tap slop without canceling left or
    /// arming Enter keeps it a microphone gesture rather than dragging or dropping
    /// it.
    #[test]
    fn large_non_cancel_movement_keeps_microphone_gesture_without_moving_button() {
        let mut bar = Controls::default();
        bar.enabled = true;
        let t = Instant::now();
        press(&mut bar, MIC, t, true, false);
        assert!(bar.drag(at(300., 250.), FREE), "large right/down movement does not cancel");
        assert_eq!(bar.press.as_ref().unwrap().to, [100., 100.], "button origin does not drag");
        assert_eq!(bar.release(false, ms(t, 120)), Release::Mic(Lift::Latch), "quick moved mic press still latches");

        let t2 = ms(t, 1000);
        press(&mut bar, MIC, t2, true, false);
        assert!(bar.drag(at(300., 250.), FREE));
        assert!(!bar.hold_due(ms(t2, 500)), "moving past slop never turns a mic press into a drag");
        assert_eq!(
            bar.release(false, ms(t2, 500)),
            Release::Mic(Lift::Send { enter: false }),
            "held moved mic press still sends without moving"
        );
    }

    /// L144-148: cancelling an active drag saves nothing and settles the button
    /// smoothly back to its last saved position.
    #[test]
    fn canceled_drag_saves_nothing_and_settles_back_to_saved_position() {
        let mut bar = Controls::default();
        bar.enabled = true;
        let canvas = [800., 900.];
        let buttons = [KEYBOARD, TEXT_SIZE, MIC];
        let free = super::free_area(canvas, false);
        bar.sync("test", canvas, false);
        bar.place(MIC, [8., 8.], &buttons);
        let saved_anchors = bar.anchors;
        let saved_pos = bar.placing("test", canvas, false).targets(&buttons, free)[&MIC];
        assert_eq!(saved_pos, [8., 8.]);

        let t = Instant::now();
        bar.begin(MIC, Some(1), at(34., 34.), saved_pos, t, true, false, false);
        assert_eq!(bar.release(false, ms(t, 50)), Release::Mic(Lift::Latch));
        bar.begin(MIC, Some(1), at(34., 34.), saved_pos, ms(t, 150), false, false, true);
        assert!(bar.hold_due(ms(t, 150) + HOLD));
        bar.start_drag();
        assert!(bar.drag(at(226., 226.), free));
        let dragged = bar.press.as_ref().unwrap().to;
        assert_eq!(dragged, [200., 200.]);
        bar.motion.borrow_mut().hold(MIC, dragged, ms(t, 600));

        let cancel_at = ms(t, 650);
        assert_eq!(bar.release(true, cancel_at), Release::Nothing);
        assert!(bar.press.is_none());
        assert_eq!(bar.anchors, saved_anchors);

        let (start_pos, moving) = bar.motion.borrow_mut().follow(MIC, saved_pos, [52., 52.], free, true, cancel_at);
        assert_eq!((start_pos, moving), (dragged, true));
        let (settled_pos, still_moving) =
            bar.motion.borrow_mut().follow(MIC, saved_pos, [52., 52.], free, true, ms(cancel_at, 400));
        assert_eq!((settled_pos, still_moving), (saved_pos, false));
    }

    /// L204-219: the real `touch-controls` mod renders the 104x52 text-size pill
    /// cleanly at rest and adds one inset circular highlight centered behind only
    /// the pressed half without errors.
    #[test]
    fn text_size_mod_renders_pressed_half_highlight_without_errors() {
        assert_eq!(button_size(TEXT_SIZE, COLLAPSED_WIDTH), [104., 52.]);
        let mut host = graffitty_mods::Mods::new(graffitty_mods::Options {
            state_dir: None,
            log: Box::new(|_, _| {}),
            translate: Box::new(str::to_owned),
        })
        .unwrap();
        let source = include_str!("../mods/touch-controls/main.js");
        let copy = host
            .load_source("touch-controls", source, serde_json::json!({"part": "button", "button": "text_size"}))
            .unwrap();
        let mut render = |mode: &str, pressed_half: Option<&str>| {
            let mut spec = serde_json::json!({
                "part": "button",
                "button": "text_size",
                "width": 104.,
                "height": 52.,
                "scale": 1.,
                "mode": mode,
                "palette": super::face_palette(false),
            });
            if let Some(half) = pressed_half {
                spec["pressed_half"] = serde_json::json!(half);
            }
            host.set_props(copy, spec);
            host.frame(copy, (104., 52.), &mut graffitty_mods::MonospaceMeasure)
                .expect("text_size mod renders without errors")
                .draws
        };
        let highlights = |draws: &[graffitty_mods::Draw]| -> Vec<(graffitty_mods::Rect, [f32; 4])> {
            draws
                .iter()
                .filter_map(|draw| match draw {
                    graffitty_mods::Draw::Rect { rect, radius, .. } if radius[0] > 0. => Some((*rect, *radius)),
                    _ => None,
                })
                .collect()
        };
        let rest = render("normal", None);
        assert_eq!(rest.len(), 18, "rest draws −, + and center divider without highlight");
        assert!(highlights(&rest).is_empty(), "rest omits circular pressed_half highlight");

        for (half, expected_cx) in [("minus", 26.), ("plus", 78.)] {
            let pressed = render("pressed", Some(half));
            assert_eq!(pressed.len(), 19, "{half} adds one circular highlight behind the active glyph");
            let circles = highlights(&pressed);
            assert_eq!(circles.len(), 1, "{half} draws exactly one highlight circle");
            let (rect, radius) = circles[0];
            assert_eq!(radius, [21.; 4]);
            assert_eq!((rect.w, rect.h), (42., 42.));
            assert_eq!(rect.x + rect.w / 2., expected_cx, "{half} highlight centers on its half");
            assert_eq!(rect.y + rect.h / 2., 26., "{half} highlight centers vertically");
        }

        let cleared = render("normal", None);
        assert_eq!(cleared.len(), 18);
        assert!(highlights(&cleared).is_empty(), "releasing clears pressed_half highlight");
    }
}

/// floating_profiles cases and FloatingButtons' keyboard rules (UI-03, UI-04,
/// UI-10): screen profiles, the unobstructed reference canvas, no drift across
/// keyboard cycles, and overlap resolution.
#[cfg(test)]
mod profile_tests {
    use super::{
        Controls, DEFAULT_ANCHORS, FloatProfile, MARGIN, MENU, MIC, Release, button_size, compact, free_area, strip_range,
        PICKUP_SCALE, floating_profile, layout::Rect, scaled, mobile_menu::COLLAPSED_WIDTH,
    };
    use gpui::{point, px};
    use std::{collections::BTreeMap, time::Instant};

    const KEYBOARD: usize = 0;
    const TEXT_SIZE: usize = 1;
    const ALL: [usize; 4] = [0, 1, 2, MENU];
    /// A phone's layer below the tab bar, and with a keyboard up.
    const FULL: [f32; 2] = [390., 760.];
    const TYPING: [f32; 2] = [390., 420.];

    fn positions(bar: &Controls, key: &str, seen: [f32; 2], keyboard: bool, strip: bool) -> BTreeMap<usize, [f32; 2]> {
        bar.placing(key, seen, keyboard).targets(&ALL, free_area(seen, strip))
    }

    fn rects(placed: &BTreeMap<usize, [f32; 2]>) -> Vec<Rect> {
        placed.iter().map(|(id, at)| Rect::new(*at, button_size(*id, COLLAPSED_WIDTH))).collect()
    }

    fn overlap(a: &Rect, b: &Rect) -> bool {
        a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
    }

    fn inside(r: &Rect, free: &Rect) -> bool {
        r.x >= free.x - 0.01 && r.y >= free.y - 0.01 && r.x + r.w <= free.x + free.w + 0.01 && r.y + r.h <= free.y + free.h + 0.01
    }

    fn close(a: [f32; 2], b: [f32; 2]) -> bool {
        (a[0] - b[0]).abs() < 1e-3 && (a[1] - b[1]).abs() < 1e-3
    }

    #[test]
    fn profiles_follow_the_oriented_screen_not_the_keyboard() {
        assert_eq!(floating_profile::key(Some([411.43, 914.29])), "411x914");
        assert_eq!(floating_profile::key(Some([914.29, 411.43])), "914x411", "Landscape is its own profile");
        assert_eq!(floating_profile::key(None), "", "A desktop window has one profile");
        assert_eq!(floating_profile::key(Some([0., 0.])), "");
        let screens = [[360., 780.], [780., 360.], [884., 1000.], [1000., 884.]];
        let keys: std::collections::BTreeSet<_> = screens.iter().map(|s| floating_profile::key(Some(*s))).collect();
        assert_eq!(keys.len(), 4, "Cover/inner × portrait/landscape");
    }

    #[test]
    fn four_profiles_keep_their_own_layouts_through_cycles_and_a_restart() {
        let screens = [[360., 780.], [780., 360.], [884., 1000.], [1000., 884.]];
        let seen = |s: [f32; 2]| [s[0], s[1] - 80.];
        let mut bar = Controls::default();
        let mut expected = Vec::new();
        for (i, screen) in screens.iter().enumerate() {
            let key = floating_profile::key(Some(*screen));
            bar.sync(&key, seen(*screen), false);
            assert_eq!(bar.anchors, DEFAULT_ANCHORS, "A new profile starts from the defaults");
            bar.place(KEYBOARD, [20. + 30. * i as f32, 40. + 20. * i as f32], &ALL);
            expected.push((key, seen(*screen), bar.anchors));
        }
        for _ in 0..10 {
            for (key, seen, anchors) in &expected {
                bar.sync(key, *seen, false);
                assert_eq!(bar.anchors, *anchors, "{key} keeps its own layout");
            }
        }
        bar.sync("1200x900", [1200., 820.], false);
        assert_eq!(bar.anchors, DEFAULT_ANCHORS, "Not another profile's later edits");
        // A restart: the saved placement's JSON restores each profile.
        let json = serde_json::to_string(&bar.profiles).unwrap();
        let mut restarted = Controls::default();
        restarted.restore(&serde_json::from_str(&json).unwrap());
        for (key, seen, anchors) in &expected {
            restarted.sync(key, *seen, false);
            assert_eq!(restarted.anchors, *anchors, "{key} after a restart");
            assert_eq!(positions(&restarted, key, *seen, false, false), positions(&bar, key, *seen, false, false));
        }
    }

    #[test]
    fn invalid_saved_profiles_are_dropped() {
        let mut saved = BTreeMap::new();
        saved.insert("390x844".to_owned(), FloatProfile { reference: [390., 760.], anchors: [[2., 0.]; 4] });
        saved.insert("844x390".to_owned(), FloatProfile { reference: [0., 300.], anchors: DEFAULT_ANCHORS });
        let mut bar = Controls::default();
        bar.restore(&saved);
        assert!(bar.profiles.is_empty());
    }

    #[test]
    fn keyboard_cycles_never_drift() {
        let key = "390x844";
        let mut bar = Controls::default();
        bar.sync(key, FULL, false);
        bar.place(KEYBOARD, [300., 600.], &ALL);
        let anchors = bar.anchors;
        let reference = bar.reference;
        let rest = positions(&bar, key, FULL, false, false);
        for cycle in 0..20 {
            bar.sync(key, TYPING, true);
            assert_eq!(bar.canvas, Some(FULL), "The keyboard never shrinks the canvas");
            let typing = positions(&bar, key, TYPING, true, true);
            let free = free_area(TYPING, true);
            for r in rects(&typing) {
                assert!(inside(&r, &free), "Cycle {cycle}: reachable above the keyboard and strip: {r:?}");
            }
            // A rapid close: one frame may still show the short viewport.
            if cycle % 3 == 0 {
                bar.sync(key, TYPING, false);
            }
            bar.sync(key, FULL, false);
            assert_eq!(positions(&bar, key, FULL, false, false), rest, "Cycle {cycle} returns home");
            assert_eq!((bar.anchors, bar.reference), (anchors, reference), "Nothing saved by the keyboard");
        }
    }

    #[test]
    fn a_drag_over_the_keyboard_is_saved_against_the_whole_screen() {
        let key = "390x844";
        let mut bar = Controls::default();
        bar.sync(key, FULL, false);
        bar.sync(key, TYPING, true);
        // Dropped just above the keyboard and strip.
        bar.place(KEYBOARD, [300., 300.], &ALL);
        assert_eq!(bar.reference, Some(FULL), "Not the smaller screen");
        let size = button_size(KEYBOARD, COLLAPSED_WIDTH);
        let span = [FULL[0] - 2. * MARGIN - size[0], FULL[1] - 2. * MARGIN - size[1]];
        assert!(close(bar.anchors[KEYBOARD], [(300. - MARGIN) / span[0], (300. - MARGIN) / span[1]]));
        bar.sync(key, FULL, false);
        assert!(close(positions(&bar, key, FULL, false, false)[&KEYBOARD], [300., 300.]), "It stays where it was dropped");
        for id in [TEXT_SIZE, MIC, MENU] {
            assert!(close(bar.anchors[id], DEFAULT_ANCHORS[id]), "{id} keeps its spot");
        }
    }

    #[test]
    fn rotating_with_the_keyboard_up_uses_the_saved_reference() {
        let mut bar = Controls::default();
        bar.sync("844x390", [844., 300.], false);
        bar.place(KEYBOARD, [400., 100.], &ALL);
        bar.sync("390x844", FULL, false);
        // Back to landscape with the keyboard already up.
        bar.sync("844x390", [844., 120.], true);
        assert_eq!(bar.canvas, Some([844., 300.]));
    }

    #[test]
    fn a_smaller_canvas_moves_edge_groups_with_their_edge() {
        let key = "390x844";
        let mut bar = Controls::default();
        bar.sync(key, FULL, false);
        bar.place(KEYBOARD, [330., 700.], &ALL);
        // The navigation bar took 60 px: the bottom-right group follows.
        let placed = positions(&bar, key, [390., 700.], false, false);
        assert!(close(placed[&KEYBOARD], [330., 640.]), "{placed:?}");
        assert_eq!(placed[&MENU], [MARGIN, MARGIN], "The menu stays at the upper left");
    }

    /// Buttons on one edge form a group that keeps its own spacing;
    /// groups on different edges never overlap.
    #[test]
    fn groups_dropped_onto_each_other_are_separated() {
        let key = "390x844";
        let mut bar = Controls::default();
        bar.sync(key, FULL, false);
        let text_size = positions(&bar, key, FULL, false, false)[&TEXT_SIZE];
        // The keyboard's center is in the right third; its edge covers the
        // bottom-center text-size pill.
        bar.place(KEYBOARD, [text_size[0] + 100., text_size[1] + 10.], &ALL);
        for (seen, keyboard, strip) in [(FULL, false, false), (TYPING, true, true)] {
            let placed = rects(&positions(&bar, key, seen, keyboard, strip));
            assert!(!overlap(&placed[KEYBOARD], &placed[TEXT_SIZE]), "{placed:?}");
            assert!(!overlap(&placed[MIC], &placed[TEXT_SIZE]), "{placed:?}");
            let free = free_area(seen, strip);
            assert!(placed.iter().all(|r| inside(r, &free)), "{placed:?}");
        }
    }

    #[test]
    fn rotating_or_folding_during_a_drag_cancels_it() {
        let mut bar = Controls::default();
        bar.sync("390x844", FULL, false);
        let t = Instant::now();
        bar.begin(KEYBOARD, Some(1), point(px(300.), px(700.)), [300., 700.], t, true, true, false);
        bar.start_drag();
        assert!(bar.drag(point(px(100.), px(100.)), free_area(FULL, false)));
        assert_eq!(bar.sync("844x390", [844., 300.], false), Release::Nothing);
        assert!(bar.press.is_none(), "The drag is gone");
        assert!(bar.profiles.is_empty(), "Nothing saved in either profile");
        bar.sync("390x844", FULL, false);
        assert_eq!(bar.anchors, DEFAULT_ANCHORS);
        // A recording microphone press is discarded instead.
        bar.begin(MIC, Some(2), point(px(10.), px(10.)), [0., 0.], t, true, true, false);
        assert_eq!(bar.sync("844x390", [844., 300.], false), Release::Discard);
    }

    /// A long still microphone hold keeps its press while the
    /// layer changes under it (keyboard, a transcript growing the bar), and
    /// only a double-tap hold within DOUBLE_TAP becomes a move.
    #[test]
    fn a_long_still_mic_hold_survives_layout_changes_and_sends_on_lift() {
        use super::{DOUBLE_TAP, Lift};
        let ms = |t: Instant, n| t + std::time::Duration::from_millis(n);
        let mut bar = Controls::default();
        bar.enabled = true;
        bar.sync("390x844", FULL, false);
        let t = Instant::now();
        bar.begin(MIC, Some(1), point(px(300.), px(700.)), [300., 700.], t, true, false, false);
        for (i, (seen, keyboard)) in [(FULL, true), ([390., 500.], true), (FULL, false)].into_iter().enumerate() {
            assert_eq!(bar.sync("390x844", seen, keyboard), Release::Nothing, "Same screen, new canvas {i}");
            assert!(bar.press.is_some(), "The held microphone keeps its press");
        }
        assert!(bar.drag(point(px(302.), px(697.)), free_area(FULL, false)), "Finger jitter keeps it");
        assert!(!bar.hold_due(ms(t, 5000)), "A still hold never turns into a move");
        assert_eq!(bar.release(false, ms(t, 5000)), Release::Mic(Lift::Send { enter: false }));
        // A tap, then a hold that starts after DOUBLE_TAP, still talks.
        bar.begin(MIC, Some(2), point(px(300.), px(700.)), [300., 700.], ms(t, 6000), true, false, false);
        assert_eq!(bar.release(false, ms(t, 6100)), Release::Mic(Lift::Latch));
        let late = 6100 + DOUBLE_TAP.as_millis() as u64 + 1;
        bar.begin(MIC, Some(3), point(px(300.), px(700.)), [300., 700.], ms(t, late), true, false, true);
        assert!(!bar.hold_due(ms(t, late + 2000)), "Only a double-tap hold moves the microphone");
        assert_eq!(bar.release(false, ms(t, late + 2000)), Release::Mic(Lift::Send { enter: false }));
    }

    #[test]
    fn the_strip_slides_like_references_even_when_its_keys_fit() {
        // Keys wider than the bar rest with their left end on its left edge;
        // they slide left to their right end, right to mid-screen.
        assert_eq!(strip_range(400., 900.), (200., 200.));
        // Keys that fit rest on the right edge and still slide right until
        // their left end reaches mid-screen.
        assert_eq!(strip_range(1000., 700.), (500., 200.));
        // Keys narrower than half the bar rest there and cannot slide.
        assert_eq!(strip_range(1000., 300.), (700., 0.));
    }

    #[test]
    fn a_short_landscape_keyboard_compacts_the_chrome() {
        assert!(compact(true, 200.));
        assert!(!compact(false, 200.), "Only while the strip shows");
        assert!(!compact(true, 300.));
        // `< 220.0`: 220 points left is room enough.
        assert!(compact(true, 219.9));
        assert!(!compact(true, 220.));
    }

    #[test]
    fn a_button_picked_up_grows_about_its_center() {
        let place = Rect::new([100., 200.], [50., 40.]);
        assert_eq!(scaled(place, 1.), place);
        let lifted = scaled(place, PICKUP_SCALE);
        assert!((lifted.w - 56.).abs() < 1e-4 && (lifted.h - 44.8).abs() < 1e-4);
        assert!((lifted.x + lifted.w / 2. - 125.).abs() < 1e-4 && (lifted.y + lifted.h / 2. - 220.).abs() < 1e-4);
    }

    #[test]
    fn global_profiles_persist_per_screen_and_seed_from_default() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("touch-buttons.json");
        let default = FloatProfile {
            reference: [400., 800.],
            anchors: [[0.2, 0.8], [0.5, 0.9], [0.7, 0.8], [0.5, 0.1]],
        };
        super::save_profile_to(&base, &default).unwrap();
        // Newly encountered screen size seeds from the default profile and writes its own file.
        let seeded = super::load_profile_from(&base, "390x844").unwrap();
        assert_eq!(seeded, default);
        assert!(super::floating_profile::path(&base, "390x844").is_file());
        // Editing that screen profile leaves the default and other screens intact.
        let custom = FloatProfile {
            reference: [390., 760.],
            anchors: [[0.9, 0.7], [0.5, 1.0], [0.8, 0.7], [0.2, 0.0]],
        };
        super::save_profile_to(&super::floating_profile::path(&base, "390x844"), &custom).unwrap();
        assert_eq!(super::load_profile_from(&base, "390x844"), Some(custom));
        assert_eq!(super::load_profile_from(&base, "844x390"), Some(default));
    }

    #[test]
    fn all_read_only_modals_dismiss_the_keyboard_once() {
        use super::{ModalDialog::*, dismiss_for_modal};
        assert_eq!(dismiss_for_modal(None, Some(ClipboardConsent), true), (Some(ClipboardConsent), true));
        assert_eq!(dismiss_for_modal(Some(ClipboardConsent), Some(ClipboardConsent), true), (Some(ClipboardConsent), false));
        assert_eq!(dismiss_for_modal(Some(ClipboardConsent), Some(Failure), true), (Some(Failure), true));
        assert_eq!(dismiss_for_modal(Some(Failure), Some(Checkpoint), true), (Some(Checkpoint), true));
        assert_eq!(dismiss_for_modal(Some(Checkpoint), Some(Checkpoint), false), (None, false));
    }

    #[test]
    fn a_modal_mod_dialog_dismisses_the_keyboard_once_and_blocks_direct_strip_actions() {
        use super::{Action, Key, ModalDialog::*, TouchKey, acts_without_key, dismiss_for_modal};
        use graffitty_client_config::config::TouchAction;
        assert_eq!(dismiss_for_modal(None, Some(ModOverlay), true), (Some(ModOverlay), true));
        assert_eq!(dismiss_for_modal(Some(ModOverlay), Some(ModOverlay), true), (Some(ModOverlay), false));
        // A dialog the overlay replaces still hides a reopened keyboard.
        assert_eq!(dismiss_for_modal(Some(Text), Some(ModOverlay), true), (Some(ModOverlay), true));
        // Actions, Copy and Paste would act behind the dialog; Esc and the
        // other keys go through `Desktop::key`, which the dialog owns.
        let action = TouchKey::Action(TouchAction { label: "Paste".into(), action: Action::Paste, text: None });
        for key in [action, TouchKey::Key(Key::Copy), TouchKey::Key(Key::Paste)] {
            assert!(acts_without_key(&key), "{key:?}");
        }
        for key in [Key::Escape, Key::Tab, Key::Up, Key::Ctrl] {
            assert!(!acts_without_key(&TouchKey::Key(key)), "{key:?}");
        }
    }

    #[test]
    fn end_mic_press_prevents_lift_from_sending_after_recording_interruption() {
        use super::{Controls, HOLD, MIC, Release};
        use gpui::{point, px};
        use std::time::Instant;

        let mut controls = Controls::default();
        let start = Instant::now();
        controls.begin(MIC, Some(1), point(px(100.), px(200.)), [74., 174.], start, true, false, false);
        assert!(controls.press.is_some());
        // Simulate interruption/error while the microphone is still held: ending the press
        // drops the active gesture so a later lift past HOLD does not emit Lift::Send.
        controls.end_mic_press();
        assert!(controls.press.is_none());
        assert_eq!(controls.release(false, start + HOLD * 2), Release::Nothing);
    }

    #[test]
    fn settle_mic_start_ends_press_when_dictation_refuses_to_record() {
        use super::{Controls, HOLD, Lift, MIC, Release, layout::Rect};
        use gpui::{point, px};
        use std::time::{Duration, Instant};

        let free = Rect::new([8., 8.], [300., 200.]);
        let mut controls = Controls::default();
        let start = Instant::now();
        // Non-movable mic (e.g. desktop status bar) ends the press immediately.
        controls.begin(MIC, None, point(px(160.), px(160.)), [134., 134.], start, false, false, false);
        assert!(!controls.settle_mic_start(false));
        assert!(!controls.mic_pressed());
        assert!(controls.press.is_none());

        // Movable floating mic disarms recording gestures while keeping double-tap-to-move alive.
        controls.begin(MIC, Some(1), point(px(160.), px(160.)), [134., 134.], start, true, false, false);
        assert!(!controls.settle_mic_start(false));
        assert!(!controls.mic_pressed());
        assert!(!controls.cancel_hint_due(start + HOLD * 2));
        // Sliding left or up and lifting after HOLD does not cancel or send/dismiss the error bar.
        assert!(controls.drag(point(px(40.), px(160.)), free));
        assert!(controls.drag(point(px(160.), px(40.)), free));
        assert_eq!(controls.release(false, start + HOLD * 2), Release::Nothing);

        // Double-tap + hold still repositions a movable floating mic even when dictation refuses.
        let tap1 = start + HOLD * 3;
        controls.begin(MIC, Some(2), point(px(160.), px(160.)), [134., 134.], tap1, true, false, false);
        assert!(!controls.settle_mic_start(false));
        assert_eq!(controls.release(false, tap1 + Duration::from_millis(50)), Release::Nothing);
        let tap2 = tap1 + Duration::from_millis(120);
        controls.begin(MIC, Some(3), point(px(160.), px(160.)), [134., 134.], tap2, true, false, false);
        assert!(!controls.settle_mic_start(false));
        assert!(controls.hold_due(tap2 + HOLD));
        controls.start_drag();
        assert!(controls.drag(point(px(200.), px(160.)), free));
        assert!(matches!(controls.release(false, tap2 + HOLD * 2), Release::Moved { button: MIC, .. }));

        // When recording actually started, the press remains active and a hold-lift sends.
        controls.begin(MIC, Some(4), point(px(160.), px(160.)), [134., 134.], start, true, false, false);
        assert!(controls.settle_mic_start(true));
        assert!(controls.mic_pressed());
        assert_eq!(controls.release(false, start + HOLD * 2), Release::Mic(Lift::Send { enter: false }));
    }

    /// Narrow portrait (`400x800`) and keyboard-open + key-strip bounds: even
    /// with the floating `⋯` menu fully expanded, every control stays inside
    /// `free_area` above the strip with zero overlap, and closing the keyboard
    /// restores the exact unobstructed placement.
    #[test]
    fn expanded_menu_and_floating_buttons_stay_inside_narrow_portrait_and_above_strip() {
        let key = "400x800";
        let portrait = [400., 760.];
        let with_keyboard = [400., 460.];
        let mut bar = Controls::default();
        bar.menu_groups = 4; // Shell, View, Sessions, Help
        bar.sync(key, portrait, false);
        bar.set_menu_expanded(true, None);
        assert_eq!(bar.menu_progress(Instant::now()), 1.0);
        assert!(
            bar.menu_full_width(portrait[0]) <= portrait[0] - 24. + 0.01,
            "expanded menu fits narrow portrait width"
        );

        let check_layout = |bar: &Controls, seen: [f32; 2], keyboard: bool, strip: bool| {
            let placing = bar.placing(key, seen, keyboard);
            let free = free_area(seen, strip);
            let placed = placing.targets(&ALL, free);
            let boxes: Vec<Rect> = placed
                .iter()
                .map(|(id, at)| Rect::new(*at, button_size(*id, placing.menu_width)))
                .collect();
            for rect in &boxes {
                assert!(inside(rect, &free), "seen={seen:?} keyboard={keyboard} strip={strip} rect={rect:?} free={free:?}");
            }
            for i in 0..boxes.len() {
                for j in (i + 1)..boxes.len() {
                    assert!(!overlap(&boxes[i], &boxes[j]), "overlap between {i} and {j}: {boxes:?}");
                }
            }
            placed
        };

        let rest = check_layout(&bar, portrait, false, false);
        bar.sync(key, with_keyboard, true);
        let _open = check_layout(&bar, with_keyboard, true, true);
        bar.sync(key, portrait, false);
        let restored = check_layout(&bar, portrait, false, false);
        assert_eq!(restored, rest, "closing keyboard restores expanded-menu and floating positions without drift");
    }

    /// L190-199: expanding the ⋯ menu from all four corners keeps the bar inside
    /// `free_area` on every intermediate frame.
    #[test]
    fn menu_expansion_from_all_four_corners_stays_in_bounds_every_frame() {
        let seen = [280., 360.];
        let free = free_area(seen, false);
        let mut bar = Controls::default();
        bar.menu_groups = 5;
        let full = bar.menu_full_width(seen[0]);
        assert!(full <= seen[0] - 24. + 0.01, "expanded bar fits narrow 280 pt viewport");

        for corner in [[0., 0.], [1., 0.], [0., 1.], [1., 1.]] {
            let mut anchors = DEFAULT_ANCHORS;
            anchors[MENU] = corner;
            for frame in 0..=14 {
                let progress = frame as f32 / 14.;
                let menu_width = super::mobile_menu::width(full, progress);
                let placing = super::Placing { anchors, reference: seen, canvas: seen, menu_width };
                let placed = placing.targets(&ALL, free);
                let rect = Rect::new(placed[&MENU], button_size(MENU, menu_width));
                assert!(
                    inside(&rect, &free),
                    "corner={corner:?} frame={frame} rect={rect:?} free={free:?}"
                );
            }
        }
    }

    /// L90-114: opening the keyboard lifts a bottom-right corner button while
    /// leaving an unobstructed middle button at its exact coordinates; folding
    /// preserves corner/middle anchors, and a deliberate move after expansion
    /// saves the exact position.
    #[test]
    fn unobstructed_middle_button_stays_still_when_keyboard_opens_and_follows_fold() {
        let key = "fold-test";
        let buttons = [KEYBOARD, MIC];
        let full = [820., 960.];
        let keyboard_open = [820., 660.];
        let folded = [430., 900.];
        let expanded = [1200., 900.];
        let mut bar = Controls::default();
        bar.sync(key, full, false);
        bar.anchors[KEYBOARD] = [1., 1.];
        bar.anchors[MIC] = [0.5, 0.5];

        let at_rest = bar.placing(key, full, false).targets(&buttons, free_area(full, false));
        assert_eq!(at_rest[&KEYBOARD], [full[0] - MARGIN - 52., full[1] - MARGIN - 52.]);
        assert_eq!(at_rest[&MIC], [384., 454.], "middle anchor centers on the unobstructed canvas");

        bar.sync(key, keyboard_open, true);
        let typing = bar.placing(key, keyboard_open, true).targets(&buttons, free_area(keyboard_open, false));
        assert_eq!(
            typing[&KEYBOARD],
            [keyboard_open[0] - MARGIN - 52., keyboard_open[1] - MARGIN - 52.],
            "opening the keyboard lifts the bottom-right button above it"
        );
        assert_eq!(
            typing[&MIC],
            at_rest[&MIC],
            "an unobstructed middle button stays completely still when available bounds shrink"
        );

        bar.sync(key, folded, false);
        let narrow = bar.placing(key, folded, false).targets(&buttons, free_area(folded, false));
        assert_eq!(narrow[&KEYBOARD], [folded[0] - MARGIN - 52., folded[1] - MARGIN - 52.]);
        assert!(close([narrow[&MIC][0] + 26., narrow[&MIC][1] + 26.], [folded[0] / 2., folded[1] / 2.]));

        bar.sync(key, expanded, false);
        bar.place(KEYBOARD, [800., 600.], &buttons);
        let moved = bar.placing(key, expanded, false).targets(&buttons, free_area(expanded, false));
        assert!(close(moved[&KEYBOARD], [800., 600.]), "a deliberate move after expansion saves the exact position");
    }
}

/// The touch bar during the long-press right click that opens a terminal
/// link menu (tests/e2e/controls.md). Content owns the click, and no
/// default right-button binding takes the click away from the link menu.
#[cfg(test)]
mod link_press_tests {
    use super::Controls;
    use crate::{mouse_bindings, pointer};
    use gpui::Modifiers;

    #[test]
    fn touch_bar_modifiers_carry_a_long_press_right_click_to_the_link_menu() {
        let bindings = mouse_bindings::initial(None);
        // Ctrl tapped once (one-shot), Shift locked.
        let mut bar = Controls { strip: true, modifiers: [1, 0, 2], ..Controls::default() };
        let plain = Modifiers::default();
        let down = bar.content_packet(1, plain, 2, 0);
        assert!(down.control && down.shift && !down.alt);
        let up = bar.content_packet(1, plain, 0, 2);
        assert!(up.control && up.shift, "the release still carries the one-shot");
        assert_eq!(bar.modifiers, [0, 0, 2], "the click spends only the one-shot");
        bar.strip = false;
        assert!(!bar.shift_drag_selects());
        assert_eq!(bar.pointer_modifiers(plain, false), plain);
        bar.strip = true;
        // No default binding owns a right click under these modifiers, so the
        // press reaches the link branch (`binding.is_none()`), not a binding.
        let bypass = mouse_bindings::SHIFT;
        for mods in [plain, down, Modifiers { shift: true, ..plain }, Modifiers { control: true, ..plain }] {
            assert_eq!(mouse_bindings::lookup(&bindings, 2, pointer::modifier_mask(mods), bypass), None, "{mods:?}");
        }
        // The next long press carries only the locked Shift.
        let next = bar.pointer_modifiers(plain, false);
        assert!(next.shift && !next.control);
    }
}
