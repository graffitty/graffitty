//! Paint and dispatch the shared JavaScript dock views in native GPUI windows.
use super::*;
use graffitty_client_core::{agents, agents_tree, localization};
use graffitty_mods::{Color, Draw, Mods, Options, PointerEvent, Rect, engine::Button};
use graffitty_scene_core::{fling::ScrollMotion, glam::Vec2, scroll::ScrollGesture};
use std::{
    cell::Cell,
    hash::{Hash, Hasher},
    path::Path,
    time::{Duration, Instant},
};

/// Where a development build finds `res://` files. A release has the built-in
/// mods inside it, and not the folders of the computer that built it.
const ROOT: &str = match option_env!("GRAFFITTY_BUILD_VERSION") {
    Some(_) => "",
    None => env!("CARGO_MANIFEST_DIR"),
};
pub(super) const PANE_STATUS: usize = 3;
pub(super) const RESOURCE_MONITOR: usize = 4;
/// The built-in mods; configured `[mods.X]` panels follow, in dock order
/// (`dock::user_panels`).
const NAMES: [&str; 5] = ["agents", "sessions", "status-line", "pane-status", "resource-monitor"];

/// The dock panel (`dock::PANELS`) a mod panel draws in; the status line has a place of its own.
pub(super) fn dock_index(index: usize) -> Option<usize> {
    match index {
        0 | 1 => Some(index),
        PANE_STATUS => Some(2),
        RESOURCE_MONITOR => Some(3),
        i if i >= NAMES.len() => Some(dock::PANELS.len() + i - NAMES.len()),
        _ => None,
    }
}

/// The mod panel dock panel `panel` draws; Notifications and Messages are native.
pub(super) fn mod_index(panel: usize) -> Option<usize> {
    match panel {
        0 | 1 => Some(panel),
        2 => Some(PANE_STATUS),
        3 => Some(RESOURCE_MONITOR),
        p if p >= dock::PANELS.len() => Some(NAMES.len() + p - dock::PANELS.len()),
        _ => None,
    }
}
struct ModPreferences(Rc<std::cell::RefCell<graffitty_mods::host::SharedStore>>);
impl Global for ModPreferences {}

pub(super) enum RowMod {
    TabMenu,
    CommandLine,
    TouchControls,
}

struct StripMotionItem {
    motion: graffitty_workspace_core::status_strip::Motion,
    from_alpha: f32,
    to_alpha: f32,
    end_visible: bool,
}

struct StripFitMotion {
    began: Instant,
    tab: Option<u64>,
    end_proj: (f32, f32, f32),
    bounds: [f32; 4],
    start_weight: f32,
    items: BTreeMap<String, StripMotionItem>,
    end_placements: BTreeMap<String, ([f32; 4], [f32; 4])>,
}

/// How long a still finger rests on a mod panel before arming hold-to-drag
/// or a long-press context menu (ModView.HOLD_MSEC).
const MOD_HOLD: Duration = Duration::from_millis(450);

#[derive(Clone, Copy)]
struct ModFinger {
    id: TouchId,
    // Layout can move while the finger is down. Measure scrolling in the
    // original panel coordinates, even when its current bounds have changed.
    scroll_origin: Point<Pixels>,
    scroll_zoom: f32,
    start: [f32; 2],
    last: [f32; 2],
    serial: u64,
    dragged: bool,
    held: bool,
    /// Landed on a gliding list: stops the glide and does not tap.
    braked: bool,
    /// Held, then moved past the slop: press-and-drag rather than long press.
    wandered: bool,
}

impl ModFinger {
    fn scroll_point(&self, position: Point<Pixels>) -> [f32; 2] {
        let p = position - self.scroll_origin;
        [f32::from(p.x) / self.scroll_zoom, f32::from(p.y) / self.scroll_zoom]
    }

    /// A held finger drags what it pressed.
    fn drag_to(&mut self, [x, y]: [f32; 2]) -> PointerEvent {
        self.wandered |= (x - self.start[0]).hypot(y - self.start[1]) > 8.;
        PointerEvent::Move { x, y }
    }

    /// What the mod sees when the finger leaves: a tap is a left click, a
    /// still long press a right click, a held drag ends where it is.
    fn lift(&self, canceled: bool) -> Vec<PointerEvent> {
        let ([x, y], [last_x, last_y]) = (self.start, self.last);
        let mut events = match (self.held, canceled) {
            (true, true) => vec![PointerEvent::Cancel { x: last_x, y: last_y }],
            (true, false) if self.wandered => vec![PointerEvent::Up { x: last_x, y: last_y, button: Button::Left }],
            (true, false) => vec![
                PointerEvent::Cancel { x, y },
                PointerEvent::Move { x, y },
                PointerEvent::Down { x, y, button: Button::Right, click_count: 1 },
                PointerEvent::Up { x, y, button: Button::Right },
            ],
            (false, false) if !self.dragged && !self.braked => vec![
                PointerEvent::Move { x, y },
                PointerEvent::Down { x, y, button: Button::Left, click_count: 1 },
                PointerEvent::Up { x, y, button: Button::Left },
            ],
            _ => return Vec::new(),
        };
        events.push(PointerEvent::Leave);
        events
    }
}

#[derive(Default)]
struct ModTouch {
    finger: Option<ModFinger>,
    momentum: ScrollMotion,
    momentum_at: [f32; 2],
    flinging: bool,
    serial: u64,
    /// A finger here stopped GPUI's recognizer glide. The recognizer closes
    /// that stream on a later frame; drop its leftovers until it does.
    recognizer_stopped: bool,
}

impl ModTouch {
    /// A finger lands on this copy. `recognizer_glide` is the event's
    /// `braking`: GPUI's recognizer was gliding. `None` leaves the contact to
    /// the recognizer. Otherwise: whether the finger brakes a glide (so its
    /// lift is no tap) and the wheel that closes the stopped glide now.
    fn land(&mut self, interactive: bool, recognizer_glide: bool, at: [f32; 2], now_secs: f64) -> Option<(bool, Option<PointerEvent>)> {
        let own_glide = self.flinging || self.momentum.velocity() != Vec2::ZERO;
        // Blank space: the recognizer catches its own glide.
        if !interactive && !own_glide {
            return None;
        }
        let close_at = if self.flinging { Some(self.momentum_at) } else { recognizer_glide.then_some(at) };
        self.flinging = false;
        self.recognizer_stopped |= recognizer_glide;
        let close = close_at.map(|[x, y]| PointerEvent::Wheel { x, y, dx: 0., dy: 0., gesture: mod_touch_phase(false, true, true, now_secs) });
        Some((own_glide || recognizer_glide, close))
    }

    /// The finger rested for `MOD_HOLD`: it presses. A later finger, or one
    /// that already scrolls, does not.
    fn hold(&mut self, serial: u64) -> Option<[PointerEvent; 2]> {
        let finger = self.finger.as_mut().filter(|f| f.serial == serial && !f.dragged && !f.held)?;
        finger.held = true;
        let [x, y] = finger.start;
        Some([PointerEvent::Move { x, y }, PointerEvent::Down { x, y, button: Button::Left, click_count: 1 }])
    }

    /// Whether a recognizer scroll reaches the mod. The stopped glide's end
    /// arrives a frame late, often after the finger's own drag began; passed
    /// on, it would end that drag mid-stroke.
    fn passes_recognizer(&mut self, phase: TouchPhase) -> bool {
        if !self.recognizer_stopped {
            return true;
        }
        match phase {
            TouchPhase::MomentumStarted | TouchPhase::MomentumMoved => false,
            TouchPhase::MomentumEnded => {
                self.recognizer_stopped = false;
                false
            }
            _ => {
                self.recognizer_stopped = false;
                true
            }
        }
    }
}

fn mod_touch_phase(began: bool, ended: bool, momentum: bool, now_secs: f64) -> Option<ScrollGesture> {
    Some(ScrollGesture { began, ended, momentum, time: Some(now_secs), hold_end: false })
}

fn mod_cursor_style(cursor: graffitty_mods::Cursor) -> CursorStyle {
    match cursor {
        graffitty_mods::Cursor::Pointer => CursorStyle::PointingHand,
        graffitty_mods::Cursor::ResizeHorizontal => CursorStyle::ResizeLeftRight,
        graffitty_mods::Cursor::Arrow => CursorStyle::Arrow,
    }
}

/// ModView.gui_input: Shift turns a vertical wheel sideways, as browsers do.
fn mod_wheel(e: &ScrollEvent) -> (f32, f32) {
    let d = e.delta.pixel_delta(px(24.));
    let (dx, dy) = (-f32::from(d.x), -f32::from(d.y));
    if e.modifiers.shift && dx == 0. { (dy, 0.) } else { (dx, dy) }
}

fn tip_id(index: usize, tip: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    index.hash(&mut hasher);
    tip.hash(&mut hasher);
    hasher.finish()
}

fn anim_clock_ms() -> f64 {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f64() * 1000.
}

/// `Draw::Text.frames`: advance animated text on the frontend clock (ModView.paint).
fn frame_text<'a>(text: &'a str, frames: &'a Option<(Vec<String>, f32)>) -> &'a str {
    match frames {
        Some((list, step)) if !list.is_empty() && *step > 0. => {
            let index = ((anim_clock_ms() / f64::from(*step)) as usize) % list.len();
            &list[index]
        }
        _ => text,
    }
}

fn mod_pane_kind(id: Option<u64>) -> &'static str {
    match id {
        Some(id) if id > pane_id::CHROMIUM_BASE => "chromium",
        _ => "terminal",
    }
}

fn mod_entry_path(entry: &str) -> PathBuf {
    entry.strip_prefix("res://").map(|s| Path::new(ROOT).join(s)).unwrap_or_else(|| PathBuf::from(entry))
}

/// The bundled source of a built-in panel mod still configured at its
/// `res://` entry; `None` for every other mod or entry.
fn builtin_mod_source(name: &str, entry: &str) -> Option<&'static str> {
    const SOURCES: [&str; 5] = [
        include_str!("../mods/agents/main.js"),
        include_str!("../mods/sessions/main.js"),
        include_str!("../mods/status-line/main.js"),
        include_str!("../mods/pane-status/main.js"),
        include_str!("../mods/resource-monitor/main.js"),
    ];
    let index = NAMES.iter().position(|builtin| *builtin == name)?;
    (entry == format!("res://mods/{name}/main.js")).then(|| SOURCES[index])
}

/// Which host data streams a panel slot receives on each render.
/// Bundled built-ins compute only what they read; extra panels and custom mods
/// replacing a built-in slot receive every window and app stream
/// (ModService.publish_window).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PanelStreams {
    agents: bool,
    sessions: bool,
    resources: bool,
    pane_resources: bool,
    panes_and_focus: bool,
    session_bar: bool,
}

fn is_custom_panel(index: usize, name: &str, entry: Option<&str>) -> bool {
    index >= NAMES.len()
        || entry.is_none_or(|entry| builtin_mod_source(name, entry).is_none())
}

fn is_custom_row_mod(name: &str, entry: Option<&str>) -> bool {
    entry.is_some_and(|entry| entry != format!("res://mods/{name}/main.js"))
}

fn is_custom_pane_mod(entry: Option<&str>) -> bool {
    entry.is_some_and(|entry| entry != "res://mods/pane-strip/main.js")
}

fn panel_streams(index: usize, name: &str, entry: Option<&str>) -> PanelStreams {
    let custom = is_custom_panel(index, name, entry);
    PanelStreams {
        agents: matches!(index, 0 | 2) || custom,
        sessions: index == 1 || custom,
        resources: index == PANE_STATUS || custom,
        pane_resources: index == RESOURCE_MONITOR || custom,
        panes_and_focus: custom,
        session_bar: index == 2 || custom,
    }
}

fn mod_asset_root(entry: Option<&str>) -> Option<PathBuf> {
    mod_entry_path(entry?).parent().map(Path::to_path_buf)
}

/// A mod's own file: absolute, or relative to its entry. Anything else is a
/// bundled icon name, which `dock::Icons` reads from the app itself.
fn resolve_mod_asset(path: &str, asset_root: Option<&Path>) -> Option<PathBuf> {
    if path.trim_start().starts_with('<') || path.contains("://") {
        return None;
    }
    let candidate = Path::new(path);
    if candidate.is_absolute() {
        return candidate.is_file().then(|| candidate.to_path_buf());
    }
    let root = asset_root?;
    let joined = root.join(candidate);
    joined.is_file().then_some(joined)
}

/// What a pane strip shows: its `pane/<key>` snapshot, before formatting.
/// A strip whose payload and mod copies are unchanged and clean draws the
/// same frame again (see [`CachedStrip`]).
#[derive(Clone, Debug, PartialEq)]
struct StripPayloadKey {
    numbered: Option<usize>,
    cpu_bits: Option<u64>,
    memory_bits: Option<u64>,
    agent: Option<Value>,
}

impl StripPayloadKey {
    /// The `pane/<key>` snapshot the strip mods read.
    fn json(&self, key: &str) -> Value {
        let cpu = self.cpu_bits.map(f64::from_bits).map_or_else(|| "—".to_owned(), |v| format!("{v:.0}%"));
        let memory = self.memory_bits.map(f64::from_bits).map_or_else(
            || "—".to_owned(),
            |v| {
                let mib = v / 1048576.;
                if mib >= 1024. { format!("{:.1}G", mib / 1024.) } else { format!("{mib:.0}M") }
            },
        );
        let label = self.numbered.map_or_else(|| key.to_owned(), |i| format!(".{} ({key})", i + 1));
        json!({"pane": key, "label": label, "cpu": cpu, "memory": memory, "agent": self.agent})
    }
}

/// A pane's last stacked strip frame, with the payload and copies it came from.
struct CachedStrip {
    key: StripPayloadKey,
    copies: Vec<(u64, Option<String>)>,
    frame: graffitty_mods::Frame,
    /// Custom mods' copies, each with its top and height in `frame`. They take
    /// pointer input first; the bundled strip is only a handle of its pane.
    inputs: Vec<(u64, f32, f32)>,
}

impl CachedStrip {
    fn matches(
        &self,
        key: &StripPayloadKey,
        copies: &[(u64, Option<&str>)],
        mut needs_frame: impl FnMut(u64) -> bool,
    ) -> bool {
        self.key == *key
            && !self.frame.animated_text
            && self.copies.len() == copies.len()
            && self
                .copies
                .iter()
                .zip(copies)
                .all(|((cid, entry), &(copy, spec_entry))| {
                    *cid == copy && entry.as_deref() == spec_entry
                })
            && copies.iter().all(|&(copy, _)| !needs_frame(copy))
    }
}

pub struct Panels {
    language: Rc<Cell<&'static str>>,
    /// Each pane's copy of each `host = "pane"` mod.
    strips: BTreeMap<(u64, String), u64>,
    /// Each pane's last strip frame, reused while its payload and mod copies
    /// stay unchanged and clean.
    strip_frames: BTreeMap<u64, CachedStrip>,
    /// Each strip's last placement and its owner's frame then: a strip stays
    /// where it was while that still fits.
    placements: BTreeMap<String, ([f32; 4], [f32; 4])>,
    /// Last displayed strip appearance in canvas/sheet coordinates:
    /// `(canvas_rect, natural_size, alpha)`, so a new or interrupted fit
    /// begins from the exact displayed geometry and fractional opacity.
    last_strips: BTreeMap<String, ([f32; 4], [f32; 2], f32)>,
    last_strips_tab: Option<u64>,
    /// Active status-strip motion during a `FitMotion`.
    strip_motion: Option<StripFitMotion>,
    /// One tab-menu copy per visible menu row.
    tab_rows: Vec<u64>,
    command_rows: Vec<u64>,
    touch_faces: Vec<u64>,
    /// One pane-header copy per subscribed pane.
    headers: BTreeMap<u64, u64>,
    /// Each pane's title copy of a custom pane-header mod.
    titles: BTreeMap<u64, u64>,
    host: Result<Mods, String>,
    /// Each mod's name: [`NAMES`], then the configured panels.
    names: Vec<String>,
    /// Each panel mod's entry directory for resolving relative assets.
    asset_roots: Vec<Option<PathBuf>>,
    copies: Vec<Result<u64, String>>,
    /// Only the embedded status line can own a native microphone hit target.
    builtin_status: bool,
    bounds: Vec<Rc<Cell<Bounds<Pixels>>>>,
    /// Each panel's last drawn magnification: hits are in layout units.
    zooms: Vec<Cell<f32>>,
    /// Per-copy pointer cursor reported by `Mods::pointer`.
    cursors: BTreeMap<u64, graffitty_mods::Cursor>,
    /// Per-copy active hover tooltip text from `Mods::tooltip`.
    tooltips: BTreeMap<u64, String>,
    /// Mounted mod view holding a native left-button press.
    mouse_owner: Rc<Cell<Option<EntityId>>>,
    /// Per-copy direct-touch scroll, elastic fling and long-press state.
    touches: BTreeMap<u64, ModTouch>,
    began: Instant,
    timer_wake: Option<(Instant, Task<()>)>,
    /// Layer-level pane strip opacity (kept at 1.0 during FitMotion now that
    /// each strip carries its own per-strip alpha).
    pub(super) strip_fade: Cell<f32>,
    /// Each strip as drawn in the last frame, with its pane, in every tab layer.
    #[cfg(feature = "e2e")]
    pub(super) drawn_strips: std::cell::RefCell<Vec<(String, [f32; 4], [f32; 4])>>,
    /// The window's display scale, set by the workspace before it paints the
    /// pane headers: their icons rasterize for it (`pane_header_element`).
    pub(super) header_display_scale: Cell<f32>,
    /// Active mod overlays (`openOverlay` / `closeOverlay`), bottom to top.
    overlays: overlay::OverlayStore,
    /// Load and runtime errors for the Messages panel (ModService's
    /// push_error), each text once.
    reports: Rc<std::cell::RefCell<Reports>>,
}

/// Mod errors and warnings waiting for the Messages panel.
#[derive(Default)]
pub(super) struct Reports {
    pending: std::collections::VecDeque<(bool, String)>,
    seen: std::collections::VecDeque<String>,
}

impl Reports {
    /// Suppress repeated frame errors within the Messages history window.
    fn push(&mut self, warning: bool, message: String) {
        if self.seen.contains(&message) {
            return;
        }
        eprintln!("{message}");
        if self.seen.len() == crate::messages::HISTORY_LIMIT {
            self.seen.pop_front();
        }
        if self.pending.len() == crate::messages::HISTORY_LIMIT {
            self.pending.pop_front();
        }
        self.seen.push_back(message.clone());
        self.pending.push_back((warning, message));
    }
}

/// ModService._write_declarations: `<data>/mods/graffitty.d.ts`, rewritten
/// only when it differs.
fn write_declarations(data: &Path) -> std::io::Result<()> {
    let path = data.join("mods").join("graffitty.d.ts");
    if std::fs::read_to_string(&path).is_ok_and(|text| text == graffitty_mods::DECLARATIONS) {
        return Ok(());
    }
    std::fs::create_dir_all(data.join("mods"))?;
    std::fs::write(path, graffitty_mods::DECLARATIONS)
}

/// A hit target inside a Sessions panel during a pane or tab
/// drag.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SessionDropTarget {
    pub server: String,
    pub session: String,
    pub key: String,
}

/// Active `"sessions_drop"` highlight published to every Sessions panel.
#[derive(Default)]
pub(crate) struct SessionsDropHint(pub Option<SessionDropTarget>);
impl Global for SessionsDropHint {}

/// Updates `"sessions_drop"` and refreshes open windows when it changes.
pub(crate) fn set_sessions_drop_hint(target: Option<SessionDropTarget>, cx: &mut App) {
    let current = cx.default_global::<SessionsDropHint>();
    if current.0 == target {
        return;
    }
    current.0 = target;
    for handle in cx.windows() {
        let _ = handle.update(cx, |_, w, _| w.refresh());
    }
}

/// The [`ModPreferences`] revision every window was last asked to draw.
#[derive(Default)]
struct SharedRevision(u64);
impl Global for SharedRevision {}

/// Redraws every window after a mod called `setShared`: each has its own host.
fn refresh_shared_readers(cx: &mut App) {
    let Some(revision) = cx.try_global::<ModPreferences>().map(|store| store.0.borrow().revision()) else { return };
    if std::mem::replace(&mut cx.default_global::<SharedRevision>().0, revision) != revision {
        cx.refresh_windows();
    }
}

/// Matches a Sessions panel hit key against `groups` and
/// `source_server`.
pub(crate) fn classify_sessions_hits<'a, I>(
    hits: I,
    source_server: &str,
    groups: &[String],
) -> SessionDropTarget
where
    I: IntoIterator<Item = (&'a str, bool)>,
{
    let contained: Vec<&'a str> = hits.into_iter().filter_map(|(k, inside)| inside.then_some(k)).collect();
    let mut longest_first: Vec<_> = groups.iter().collect();
    longest_first.sort_by_key(|group| std::cmp::Reverse(group.len()));
    for group in longest_first {
        let prefix = session_row_key(group, "");
        for &key in &contained {
            if let Some(id) = key.strip_prefix(&prefix) {
                return SessionDropTarget {
                    server: group.clone(),
                    session: id.to_owned(),
                    key: key.to_owned(),
                };
            }
        }
        for key in [format!("server-{group}"), format!("new-{group}"), format!("empty-{group}")] {
            if contained.iter().any(|&k| k == key) {
                return SessionDropTarget {
                    server: group.clone(),
                    session: String::new(),
                    key,
                };
            }
        }
    }
    if contained.iter().any(|&k| k == "list") {
        return SessionDropTarget {
            server: source_server.to_owned(),
            session: String::new(),
            key: "list".to_owned(),
        };
    }
    SessionDropTarget { server: String::new(), session: String::new(), key: String::new() }
}

pub(super) struct DockViewport {
    bounds: Bounds<Pixels>,
    scroll: graffitty_mods::engine::ScrollView,
}

impl DockViewport {
    fn restore(self, host: &mut Mods, copy: u64, bounds: &Cell<Bounds<Pixels>>) {
        // script_panel lays out against the last measurement. An old
        // compact panel is taller and would clamp the offset too early.
        bounds.set(self.bounds);
        host.restore_scroll(copy, self.scroll);
    }
}

impl Panels {
    pub(super) fn dock_viewports(&self) -> BTreeMap<String, DockViewport> {
        let Ok(host) = &self.host else { return BTreeMap::new() };
        self.names.iter().zip(&self.copies).enumerate().filter_map(|(i, (name, copy))| {
            dock_index(i)?;
            let scroll = host.scroll_view(*copy.as_ref().ok()?)?;
            Some((name.clone(), DockViewport { bounds: self.bounds[i].get(), scroll }))
        }).collect()
    }

    pub(super) fn restore_dock_viewports(&mut self, mut views: BTreeMap<String, DockViewport>) {
        let Ok(host) = &mut self.host else { return };
        for (i, (name, copy)) in self.names.iter().zip(&self.copies).enumerate() {
            if let (Ok(copy), Some(view)) = (copy, views.remove(name)) {
                self.touches.remove(copy);
                view.restore(host, *copy, &self.bounds[i]);
            }
        }
    }

    /// Retain placement across tab switches, then release it when the owning
    /// topology removes the pane (or this desktop changes workspace).
    pub(super) fn retire_pane(&mut self, id: u64) {
        let key = pane_id::address(id);
        self.placements.remove(&key);
        self.last_strips.remove(&key);
        self.strip_frames.remove(&id);
        if let Some(motion) = &mut self.strip_motion {
            motion.end_placements.remove(&key);
            motion.items.remove(&key);
        }
        if let Ok(host) = &mut self.host {
            host.remove_snapshot(&format!("pane/{key}"));
        }
        let mut retired = Vec::new();
        self.strips.retain(|(pane, _), copy| {
            if *pane != id { return true }
            retired.push(*copy);
            false
        });
        // A replacement workspace can reuse the same pane ID before the next draw.
        retired.extend(self.headers.remove(&id));
        retired.extend(self.titles.remove(&id));
        for copy in retired {
            self.retire_copy(copy);
        }
    }

    pub(super) fn measured_bounds(&self, index: usize) -> Bounds<Pixels> { self.bounds[index].get() }

    /// The mod's own tooltip at a point in the copy's layout.
    pub(super) fn tooltip(&self, copy: u64, x: f32, y: f32) -> Option<String> {
        self.host.as_ref().ok()?.tooltip(copy, x, y)
    }

    pub(super) fn shared_value(&self, key: &str) -> Option<Value> {
        self.host.as_ref().ok()?.shared_value(key)
    }

    /// The Sessions panel drop target under `point`, if `point` falls inside
    /// the Sessions panel's measured bounds.
    pub(super) fn session_drop_at(
        &self,
        point: Point<Pixels>,
        source_server: &str,
        groups: &[String],
    ) -> Option<SessionDropTarget> {
        let bounds = self.bounds[1].get();
        if !bounds.contains(&point) {
            return None;
        }
        let local = (point - bounds.origin) / self.zooms[1].get();
        let copy = *self.copies[1].as_ref().ok()?;
        let hits = self.host.as_ref().ok()?.hits(copy);
        let target = classify_sessions_hits(
            hits.iter().map(|hit| (hit.key.as_str(), hit.rect.contains(local.x.into(), local.y.into()))),
            source_server,
            groups,
        );
        Some(target)
    }

    /// Where the mod drew element `key`, in window points.
    pub(super) fn hit_rect(&self, index: usize, key: &str) -> Option<Bounds<Pixels>> {
        let host = self.host.as_ref().ok()?;
        let copy = *self.copies[index].as_ref().ok()?;
        let rect = host.hits(copy).into_iter().find(|h| h.key == key)?.rect;
        let zoom = self.zooms[index].get();
        let origin = self.bounds[index].get().origin + point(px(rect.x * zoom), px(rect.y * zoom));
        Some(Bounds::new(origin, size(px(rect.w * zoom), px(rect.h * zoom))))
    }

    pub(super) fn set_language(&mut self, choice: &str) {
        self.language.set(localization::effective(None, choice));
        self.invalidate_text();
    }

    pub(super) fn invalidate_text(&mut self) {
        self.strip_frames.clear();
        if let Ok(host) = &mut self.host { host.invalidate_all(); }
        self.overlays.mark_all_windows_dirty();
    }

    pub fn new(settings: &graffitty_client_config::config::Resolved, cx: &mut App) -> Self {
        let lang = localization::effective(
            None,
            settings.settings.language.as_deref().unwrap_or("auto"),
        );
        let language = Rc::new(Cell::new(lang));
        let current = language.clone();
        let state_dir = crate::commands::state_directory();
        if !cx.has_global::<ModPreferences>() {
            let path = state_dir.as_ref().map(|dir| dir.join("mods/shared.json"));
            cx.set_global(ModPreferences(Rc::new(std::cell::RefCell::new(
                graffitty_mods::host::SharedStore::load(path),
            ))));
        }
        let reports = Rc::new(std::cell::RefCell::new(Reports::default()));
        let log = reports.clone();
        let mut host = Mods::with_shared_store(Options {
            state_dir,
            // The extension's mod log: errors and warnings reach Messages.
            log: Box::new(move |level, msg| match level {
                "error" | "warn" => log.borrow_mut().push(level == "warn", format!("mods: {msg}")),
                _ => eprintln!("mods: {msg}"),
            }),
            translate: Box::new(move |s| localization::text(current.get(), s).into_owned()),
        }, cx.global::<ModPreferences>().0.clone());
        if let Err(error) = &host {
            reports.borrow_mut().push(false, format!("Mods failed to start: {error}"));
        }
        // Once per run, as ModService._ready.
        static DECLARATIONS: std::sync::Once = std::sync::Once::new();
        if host.is_ok() && let Some(data) = crate::commands::platform_dirs().data {
            DECLARATIONS.call_once(|| {
                if let Err(error) = write_declarations(&data) {
                    reports.borrow_mut().push(false, format!("Could not write mod declarations: {error}"));
                }
            });
        }
        if let Ok(host) = &mut host {
            host.set_theme(json!({
	"background": "#202126", "chrome": "#202126", "surface": "#202126", "canvas": "#1a1b1f",
	"popover": "#24262c", "raised": "#303238", "hover": "#282a30", "selected": "#303238", "pressed": "#393c43",
	"border": "#42444d", "input": "#ffffff2e", "foreground": "#e4e4e7", "muted": "#a2a4ae", "dim": "#8b93a1",
	"accent": "#c6a0f6", "accent_foreground": "#faf5ff", "solid": "#7544a1", "solid_foreground": "#faf5ff",
	"selection": "#68408d", "working": "#ffd078", "blocked": "#ff8080", "done": "#8ab4f8", "idle": "#8b93a1",
	"unknown": "#8b93a1", "connected": "#a9b86d", "ansi1": "#ff8080", "ansi2": "#a9b86d", "ansi3": "#ffd078",
	"ansi4": "#8ab4f8", "ansi5": "#c6a0f6", "ansi6": "#89ddbd",
}));
        }
        let names: Vec<String> =
            NAMES.iter().map(|&name| name.to_owned()).chain(dock::user_panels(&settings.mods)).collect();
        let asset_roots: Vec<Option<PathBuf>> = names
            .iter()
            .map(|name| mod_asset_root(settings.mods.get(name).and_then(|s| s.entry.as_deref())))
            .collect();
        let mut builtin_status = false;
        let copies = (0..names.len()).map(|i| {
            let name = names[i].as_str();
            let spec = settings.mods.get(name);
            let entry = spec
                .and_then(|s| s.entry.as_deref())
                .ok_or_else(|| format!("Missing mod {name}"))?;
            let props = spec.map_or_else(|| json!({}), |s| json!(s.props));
            let host = host.as_mut().map_err(|e| e.clone())?;
            if let Some(source) = builtin_mod_source(name, entry).filter(|_| i < NAMES.len()) {
                builtin_status |= i == 2;
                host.load_source(name, source, props)
            } else {
                host.load_entry(name, &mod_entry_path(entry), props)
            }
        }).collect::<Vec<Result<u64, String>>>();
        for (name, copy) in names.iter().zip(&copies) {
            // A missing host is reported once above.
            if let (Err(error), Ok(_)) = (copy, &host) {
                reports.borrow_mut().push(false, format!("Mod {name}: {error}"));
            }
        }
        Self {
            reports,
            language,
            host,
            strips: Default::default(),
            strip_frames: Default::default(),
            placements: Default::default(),
            last_strips: Default::default(),
            last_strips_tab: None,
            strip_motion: None,
            tab_rows: Default::default(),
            command_rows: Default::default(),
            touch_faces: Default::default(),
            headers: Default::default(),
            titles: Default::default(),
            bounds: (0..names.len()).map(|_| Default::default()).collect(),
            zooms: (0..names.len()).map(|_| Cell::new(1.)).collect(),
            cursors: Default::default(),
            tooltips: Default::default(),
            touches: Default::default(),
            mouse_owner: Default::default(),
            names,
            asset_roots,
            copies,
            builtin_status,
            began: Instant::now(),
            timer_wake: None,
            strip_fade: Cell::new(1.),
            #[cfg(feature = "e2e")]
            drawn_strips: Default::default(),
            header_display_scale: Cell::new(2.),
            overlays: Default::default(),
        }
    }
}


/// Agents._ready / _save: one app-wide agent list whose pins and
/// status-change stamps persist in `<state>/agents.json`.
struct SharedAgents {
    model: agents::Agents,
    saved: String,
}
static AGENTS: std::sync::Mutex<Option<SharedAgents>> = std::sync::Mutex::new(None);
static AGENT_REPORTS: std::sync::Mutex<Vec<(bool, String)>> = std::sync::Mutex::new(Vec::new());

fn agents_path() -> Option<PathBuf> {
    Some(crate::commands::state_directory()?.join("agents.json"))
}

/// Runs `f` on the app-wide agent list, then saves it if it changed.
pub(super) fn with_agents<T>(f: impl FnOnce(&mut agents::Agents) -> T) -> T {
    let mut guard = AGENTS.lock().unwrap_or_else(|e| e.into_inner());
    let shared = guard.get_or_insert_with(|| {
        let mut model = agents::Agents::default();
        if let Some(path) = agents_path() {
            match std::fs::read_to_string(&path) {
                Ok(text) => {
                    if let Err(error) = model.restore(&text) {
                        let msg = format!("Invalid agent list state: {error}");
                        eprintln!("{msg}");
                        AGENT_REPORTS.lock().unwrap_or_else(|e| e.into_inner()).push((true, msg));
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    let msg = format!("Invalid agent list state: {error}");
                    eprintln!("{msg}");
                    AGENT_REPORTS.lock().unwrap_or_else(|e| e.into_inner()).push((true, msg));
                }
            }
        }
        let saved = model.save();
        SharedAgents { model, saved }
    });
    let result = f(&mut shared.model);
    let data = shared.model.save();
    if data != shared.saved
        && let Some(path) = agents_path()
    {
        let temporary = path.with_extension("json.tmp");
        let written = path.parent().is_some_and(|dir| std::fs::create_dir_all(dir).is_ok())
            && std::fs::write(&temporary, &data).is_ok()
            && std::fs::rename(&temporary, &path).is_ok();
        if written {
            shared.saved = data;
        }
    }
    result
}

mod agent_windows;
use agent_windows::{AgentSource, agent_sources};
use graffitty_client_core::agent_catalog;

/// The row one step from the focused one, in the order the panel lists them.
fn agent_step(rows: &Value, forward: bool) -> Option<String> {
    let mut order: Vec<(&str, bool)> = Vec::new();
    for row in rows.as_array().into_iter().flatten() {
        if let Some(id) = row["id"].as_str() {
            order.push((id, row["focused"] == true));
        }
        for sub in row["subs"].as_array().into_iter().flatten() {
            if sub["kind"] == "agent" && let Some(id) = sub["row_id"].as_str() {
                order.push((id, sub["focused"] == true));
            }
        }
    }
    let last = order.len().checked_sub(1)?;
    let target = match (forward, order.iter().position(|(_, focused)| *focused)) {
        (true, Some(i)) => if i < last { i + 1 } else { 0 },
        (false, Some(i)) => if i > 0 { i - 1 } else { last },
        (true, None) => 0,
        (false, None) => last,
    };
    Some(order[target].0.to_owned())
}

fn agent_rows(model: &mut agents::Agents, sources: &[AgentSource<'_>]) -> Value {
    let mut inputs = vec![];
    let mut children = BTreeMap::new();
    let mut captions = BTreeMap::new();
    let mut remotes = BTreeMap::new();
    for source in sources {
        let ui = source.catalog;
        let remote = ui.remote_label();
        for session in source.sessions.as_array().into_iter().flatten() {
            let Some(ws) = session["id"].as_str() else {
                continue;
            };
            let identity = |key: &str| agent_catalog::route(ui.session_group(), ui.attention.epoch(), ws, key);
            let tree = &session["agent_tree"];
            let (nodes, edges) = agent_catalog::tree(tree);
            let mut parents = BTreeMap::new();
            for tree in agents_tree::trees(&nodes, &edges) {
                let root = identity(&tree.root);
                let mut subs = vec![];
                for row in tree.rows {
                    let key = identity(&row.key);
                    parents.insert(key.clone(), root.clone());
                    let mut sub = json!(row);
                    sub["away_id"] = json!(key);
                    if row.kind == "agent" {
                        sub["row_id"] = json!(key);
                    }
                    subs.push(sub);
                }
                children.insert(root, subs);
            }
            for agent in session["agents"].as_array().into_iter().flatten() {
                let Some(id) = agent["pane"].as_u64() else {
                    continue;
                };
                let key = pane_id::address(id);
                let row = identity(&key);
                // Agents.refresh_body: `looking` is visible on screen in a
                // focused window; `focused` is the focused pane itself.
                let active = source.active.filter(|view| view.workspace == ws);
                let shown = active.is_some_and(|view| view.panes_in_view().contains(&id));
                let focused = active.is_some_and(|view| view.pane == Some(id));
                // Agents.refresh_body: a read this window sent shows at once,
                // before the next session_list confirms it.
                let mut agent = agent.clone();
                if !agent["attention"].is_null() {
                    agent["attention"] = active.unwrap_or(ui).projected_attention(&agent["attention"]);
                }
                let input = agent_sounds::catalog_input(&agent, ws, id, shown, focused, parents.get(&row)).map(|mut input| {
                    input.id = row.clone();
                    input
                });
                remotes.insert(row.clone(), json!(remote));
                let caption = ["name", "automatic_name"]
                    .into_iter()
                    .filter_map(|field| session[field].as_str())
                    .find(|name| !name.is_empty())
                    .unwrap_or(ws.trim_start_matches('$'));
                captions.insert(row, json!(caption));
                if let Some(mut a) = input {
                    if let Some(title) = active.or_else(|| (ws == ui.workspace).then_some(ui)).and_then(|view| view.metadata.get(&id))
                        .and_then(|pane| pane["title"].as_str()).filter(|title| !title.is_empty())
                    {
                        a.title = title.to_owned();
                    }
                    inputs.push(a);
                }
            }
        }
    }
    let (rows, _) = model.observe(inputs, chrono::Utc::now().timestamp() as u64);
    let mut by_id: BTreeMap<_, _> = rows
        .iter()
        .map(|row| {
            let mut value = json!(row);
            value["session"] = captions.remove(&row.id).unwrap_or_default();
            value["remote"] = remotes.remove(&row.id).unwrap_or_default();
            (row.id.clone(), value)
        })
        .collect();
    let mut nested = std::collections::BTreeSet::new();
    for (root, subs) in &mut children {
        if !by_id.contains_key(root) {
            continue;
        }
        for sub in subs {
            let Some(id) = sub["row_id"].as_str() else {
                continue;
            };
            if let Some(row) = by_id.get(id) {
                nested.insert(id.to_owned());
                sub.as_object_mut()
                    .unwrap()
                    .extend(row.as_object().unwrap().clone());
            }
        }
    }
    Value::Array(
        rows.into_iter()
            .filter(|row| !nested.contains(&row.id))
            .map(|row| {
                let mut value = by_id.remove(&row.id).unwrap();
                value["subs"] = json!(children.remove(&row.id).unwrap_or_default());
                value
            })
            .collect(),
    )
}

pub(crate) mod overlay;
mod strip_label;
mod moving_labels;
pub(super) use strip_label::Workspace;
fn is_status_label(key: &str) -> bool {
    matches!(key, "session-name/0" | "session-id/0") || key.starts_with("agents/")
}
pub(super) const STRIP_FONT: &str = "Open Sans";
// UiFonts selects variations of the same bundled fallback face.
fn panel_embolden(spec: &graffitty_mods::FontSpec) -> f32 {
    match spec.weight {
        800.. => 1.,
        600.. => 0.6,
        _ => 0.,
    }
}

fn panel_advance(line: &ShapedLine, extra: Pixels) -> Pixels {
    line.width + extra * line.runs.iter().map(|run| run.glyphs.len()).sum::<usize>() as f32
}

fn panel_glyph_line(
    system: &WindowTextSystem,
    text: &str,
    spec: &graffitty_mods::FontSpec,
) -> ShapedLine {
    let mut face = font(STRIP_FONT);
    face.weight = FontWeight(spec.weight as f32);
    face.fallbacks = Some(FontFallbacks::from_fonts(vec!["Lucida Grande".into()]));
    let run = TextRun {
        len: text.len(),
        font: face,
        color: rgb(0xffffff).into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    system.shape_line(text.to_owned().into(), px(spec.size), &[run], None)
}

struct PanelMeasure<'a> {
    system: &'a WindowTextSystem,
    prefix: Option<&'a str>,
    status: bool,
    family: Option<&'static str>,
}

impl graffitty_mods::TextMeasure for PanelMeasure<'_> {
    fn measure(
        &mut self,
        key: &str,
        text: &str,
        spec: &graffitty_mods::FontSpec,
        max: Option<f32>,
    ) -> (f32, f32) {
        let family = if self.status && is_status_label(key) {
            Some(STRIP_FONT)
        } else {
            self.family
        };
        if (self.prefix == Some(text) && spec.size == 11.) || (family.is_some() && !text.contains('\n')) {
            let line = panel_glyph_line(self.system, text, spec);
            let advance = panel_advance(&line, px(panel_embolden(spec) * spec.size / 64.));
            if family.is_some() && max.is_some_and(|width| width > 0. && px(width) < advance) {
                return Measure(self.system, family).measure(key, text, spec, max);
            }
            // TextParagraph rounds ascent and descent separately before centering the slot.
            return (
                advance.ceil().into(),
                (line.ascent.ceil() + line.descent.ceil()).into(),
            );
        }
        Measure(self.system, family).measure(key, text, spec, max)
    }
}

fn keycap_outline(rect: Rect, origin: Rect, radius: f32, color: Color) -> AnyElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, win, _| {
            // StyleBoxFlat, per physical pixel: a 1 pt band inside a rounded
            // rectangle whose radius gains half the 1 pt antialiasing ring,
            // with a quarter-point feather on both sides.
            const FEATHER: f32 = 0.25;
            let step = 1. / win.scale_factor();
            let (w, h) = (rect.w, rect.h);
            let r = (radius + 0.5).min(w * 0.5).min(h * 0.5);
            let inside = |x: f32, y: f32| {
                let (qx, qy) = (x.min(w - x), y.min(h - y));
                if qx < r && qy < r { r - (r - qx).hypot(r - qy) } else { qx.min(qy) }
            };
            let band = |d: f32| {
                ((d + FEATHER / 2.) / FEATHER).clamp(0., 1.) * ((1. - d + FEATHER / 2.) / FEATHER).clamp(0., 1.)
            };
            // Four samples per physical pixel.
            let coverage = |x: i32, y: i32| {
                let mut sum = 0.;
                for (i, j) in [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)] {
                    sum += band(inside((x as f32 + i) * step, (y as f32 + j) * step));
                }
                sum / 4.
            };
            let (columns, rows) = ((w / step).round() as i32, (h / step).round() as i32);
            // Row runs never overlap: one draw order for all.
            win.paint_layer(bounds, |win| for y in 0..rows {
                let mut x = 0;
                while x < columns {
                    let start = x;
                    let alpha = coverage(x, y);
                    x += 1;
                    while x < columns && coverage(x, y) == alpha {
                        x += 1;
                    }
                    if alpha > 0. {
                        let mut tint = ink(color);
                        tint.a *= alpha;
                        let origin = bounds.origin + point(px(start as f32 * step), px(y as f32 * step));
                        win.paint_quad(fill(
                            Bounds::new(origin, size(px((x - start) as f32 * step), px(step))),
                            gpui::source_over_fill(tint),
                        ));
                    }
                }
            });
        },
    )
    .absolute()
    .left(px(rect.x - origin.x))
    .top(px(rect.y - origin.y))
    .w(px(rect.w))
    .h(px(rect.h))
    .into_any_element()
}

fn panel_grid_text(draw: &Draw, origin: Rect, window: &Window) -> Option<AnyElement> {
    let Draw::Text {
        rect,
        text,
        font,
        color,
        align,
        truncate,
        frames,
        highlight,
        ..
    } = draw
    else {
        return None;
    };
    let text = frame_text(text, frames);
    if text.contains('\n') {
        return None;
    }
    let mut line = panel_glyph_line(window.text_system(), text, font);
    let strength = panel_embolden(font);
    let extra = px(strength * font.size / 64.);
    let outline_strength = (strength * font.size * window.scale_factor() * 4.) as u16;
    let mut advance = panel_advance(&line, extra);
    let mut visible_prefix = text;
    if advance > px(rect.w) && *truncate {
        // TRIM_ELLIPSIS: whole glyphs that fit, then "…" in the same face, so
        // a cut line keeps the weight and place of a whole one.
        let ellipsis = panel_advance(&panel_glyph_line(window.text_system(), "…", font), extra);
        let glyphs: Vec<_> = line.runs.iter().flat_map(|run| &run.glyphs).collect();
        if glyphs.windows(2).any(|pair| pair[0].index > pair[1].index) {
            // Visual order cannot identify a logical prefix in a bidirectional run.
            // Let the normal text element truncate and shape its styled source.
            return None;
        }
        let mut fitted = 0;
        for i in 0..glyphs.len() {
            let next = glyphs.get(i + 1);
            let end = next.map_or(line.width, |g| g.position.x) + extra * (i + 1) as f32;
            if end + ellipsis > px(rect.w) {
                break;
            }
            fitted = next.map_or(text.len(), |g| g.index);
        }
        visible_prefix = text.get(..fitted)?.trim_end();
        line = panel_glyph_line(window.text_system(), &format!("{visible_prefix}…"), font);
        advance = panel_advance(&line, extra);
        if advance > px(rect.w) && !visible_prefix.is_empty() {
            // Fallback when shaping the cut text widened it (kerning or ligatures).
            use unicode_segmentation::UnicodeSegmentation;
            let (last, _) = visible_prefix.grapheme_indices(true).next_back()?;
            visible_prefix = visible_prefix[..last].trim_end();
            line = panel_glyph_line(window.text_system(), &format!("{visible_prefix}…"), font);
            advance = panel_advance(&line, extra);
        }
    }
    if advance > px(rect.w) || line
        .runs
        .iter()
        .flat_map(|run| &run.glyphs)
        .any(|g| g.is_emoji)
    {
        return None;
    }
    let spare = px(rect.w) - advance;
    let offset = match align {
        graffitty_mods::TextAlign::Left => px(0.),
        graffitty_mods::TextAlign::Center => spare / 2.,
        graffitty_mods::TextAlign::Right => spare,
    };
    let size = px(font.size);
    let tint: gpui::Hsla = ink(*color).into();
    // `highlight`: byte offsets of the marked characters. A cut line keeps the
    // same prefix, so its offsets still apply; the "…" is never marked.
    let marked: Option<(std::collections::HashSet<usize>, gpui::Hsla)> = highlight.as_ref().map(|(indices, colour)| {
        let wanted: std::collections::HashSet<usize> = indices.iter().copied().collect();
        (visible_prefix.char_indices().enumerate().filter(|(i, _)| wanted.contains(i)).map(|(_, (byte, _))| byte).collect(), ink(*colour).into())
    });
    Some(
        canvas(
            |_, _, _| (),
            move |bounds, _, win, _| {
                let baseline = bounds.top() + line.ascent.ceil();
                let mut pen = bounds.left() + offset;
                for run in &line.runs {
                    for glyph in &run.glyphs {
                        let origin = point(pen + glyph.position.x, baseline + glyph.position.y);
                        let colour = match &marked {
                            Some((bytes, mark)) if bytes.contains(&glyph.index) => *mark,
                            _ => tint,
                        };
                        let _ = win.paint_root_glyph_emboldened(origin, run.font_id, glyph.id, size, colour, outline_strength);
                        pen += extra;
                    }
                }
            },
        )
        .absolute()
        .left(px(rect.x - origin.x))
        .top(px(rect.y - origin.y))
        .w(px(rect.w))
        .h(px(rect.h))
        .into_any_element(),
    )
}

// Android can substitute a taller font partway through a title. Keep the
// primary face's baseline even when resizing hides the fallback glyphs.
#[cfg(target_os = "android")]
fn agent_title(draw: &Draw, origin: Rect, window: &Window, cx: &App) -> Option<AnyElement> {
    let Draw::Text {
        rect, text, font, color, align: graffitty_mods::TextAlign::Left,
        truncate: true, highlight: None, frames: None, ..
    } = draw else { return None };
    if text.contains('\n') || rect.w <= 0. || rect.h <= 0. {
        return None;
    }
    let mut face = window.text_style().font();
    face.weight = FontWeight(font.weight as f32);
    let size = px(font.size);
    let mut run = TextRun {
        len: text.len(), font: face.clone(), color: ink(*color).into(),
        background_color: None, underline: None, strikethrough: None,
    };
    let system = window.text_system();
    let sample = system.shape_line("Ag".into(), size, &[TextRun { len: 2, ..run.clone() }], None);
    let mut line = system.shape_line(text.clone().into(), size, std::slice::from_ref(&run), None);
    let width = px(rect.w);
    if line.width > width {
        let mut wrapper = cx.text_system().line_wrapper(face, size);
        let (short, _) = wrapper.truncate_line(
            text.clone().into(), width, "…", std::slice::from_ref(&run), gpui::TruncateFrom::End,
        );
        run.len = short.len();
        line = system.shape_line(short, size, &[run], None);
    }
    let shift = ((sample.ascent - sample.descent) - (line.ascent - line.descent)) / 2.;
    Some(canvas(|_, _, _| (), move |bounds, _, win, cx| {
        let start = bounds.origin + point(px(0.), shift);
        let _ = line.paint(start, bounds.size.height, gpui::TextAlign::Left, Some(width), win, cx);
    }).absolute().left(px(rect.x - origin.x)).top(px(rect.y - origin.y))
        .w(width).h(px(rect.h)).into_any_element())
}

/// The GPUI-text fallback's `highlight`: one StyledText, so marking a
/// character recolours it without reshaping or moving the line.
fn highlighted_text(text: String, highlight: Option<(Vec<usize>, graffitty_mods::Color)>) -> AnyElement {
    let Some((indices, colour)) = highlight else { return text.into_any_element() };
    let wanted: std::collections::HashSet<usize> = indices.into_iter().collect();
    let mark = gpui::HighlightStyle { color: Some(ink(colour).into()), ..Default::default() };
    let ranges: Vec<_> = text.char_indices().enumerate()
        .filter(|(i, _)| wanted.contains(i))
        .map(|(_, (byte, c))| (byte..byte + c.len_utf8(), mark))
        .collect();
    gpui::StyledText::new(text).with_highlights(ranges).into_any_element()
}

struct Measure<'a>(&'a WindowTextSystem, Option<&'static str>);
impl graffitty_mods::TextMeasure for Measure<'_> {
    fn measure(
        &mut self,
        key: &str,
        text: &str,
        spec: &graffitty_mods::FontSpec,
        max: Option<f32>,
    ) -> (f32, f32) {
        if text.contains('\n') {
            return text
                .split('\n')
                .map(|line| self.measure(key, line, spec, max))
                .fold((0.0, 0.0), |(w, h), (lw, lh)| (w.max(lw), h + lh));
        }
        let mut face = font(self.1.unwrap_or(".SystemUIFont"));
        face.weight = FontWeight(spec.weight as f32);
        let run = TextRun {
            len: text.len(),
            font: face,
            color: rgb(0xffffff).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = self
            .0
            .shape_line(text.to_owned().into(), px(spec.size), &[run], None);
        // A slot a fraction too narrow cuts text that has room, so round up.
        let width = f32::from(line.width).ceil();
        let line_height = if self.1.is_some() {
            f32::from(line.ascent + line.descent).ceil()
        } else {
            spec.size * 1.3
        };
        match max.filter(|v| *v > 0. && *v < width) {
            Some(w) => (w, line_height * (width / w).ceil()),
            None => (width, line_height),
        }
    }
}
fn ink(c: Color) -> Rgba {
    Rgba {
        r: c.r,
        g: c.g,
        b: c.b,
        a: c.a,
    }
}
#[derive(Clone, Copy, Eq, Hash, PartialEq)]
enum PanelIcon {
    Zoom,
    MacOs14,
    MacOs16,
}

fn retire_icon(image: Arc<gpui::RenderImage>, cx: &App) {
    // Wait for the current scene to finish using this atlas entry.
    cx.spawn(async move |cx| cx.update(|cx| cx.drop_image(image, None))).detach();
}

fn panel_icon(icon: PanelIcon, color: Color, cx: &App) -> Arc<gpui::RenderImage> {
    // RenderImage uploads BGRA. The source is grayscale so only tint channels need reordering.
    let tint = [color.b, color.g, color.r, color.a].map(|v| (v * 255.).round() as u8);
    thread_local! {
        static IMAGES: std::cell::RefCell<lru::LruCache<(PanelIcon, [u8; 4]), Arc<gpui::RenderImage>>> =
            std::cell::RefCell::new(lru::LruCache::new(std::num::NonZeroUsize::new(128).unwrap()));
    }
    IMAGES.with_borrow_mut(|images| {
        if let Some(image) = images.get(&(icon, tint)) { return image.clone(); }
        let image = {
            let bytes: &[u8] = match icon {
                PanelIcon::Zoom => include_bytes!("../assets/zoom-in.png"),
                PanelIcon::MacOs14 => include_bytes!("../assets/os-macos-14.png"),
                PanelIcon::MacOs16 => include_bytes!("../assets/os-macos.png"),
            };
            let mut raster = image::load_from_memory(bytes)
                .expect("embedded panel icon")
                .into_rgba8();
            for pixel in raster.pixels_mut() {
                for (channel, factor) in pixel.0.iter_mut().zip(tint) {
                    *channel = ((u16::from(*channel) * u16::from(factor) + 127) / 255) as u8;
                }
            }
            Arc::new(gpui::RenderImage::new(vec![image::Frame::new(raster)]))
        };
        if let Some((_, old)) = images.push((icon, tint), image.clone()) { retire_icon(old, cx); }
        image
    })
}

/// A mod's SVG: `currentColor` white, rasterized at device size in full
/// color, then multiplied by the tint. Provider logos keep their own colors;
/// monochrome icons take the tint. A `.png` path is decoded and scaled
/// instead of rasterized. `grayscale`: desaturated, as `Image.adjust_bcs(1,
/// 1, 0)` draws an offline agent's logo.
pub(super) fn svg_icon(
    path: &str,
    color: Color,
    size: [f32; 2],
    density: f32,
    grayscale: bool,
    cx: &App,
) -> Option<Arc<gpui::RenderImage>> {
    svg_icon_in(path, None, color, size, density, grayscale, cx)
}

fn svg_icon_in(
    path: &str,
    asset_root: Option<&Path>,
    color: Color,
    size: [f32; 2],
    density: f32,
    grayscale: bool,
    cx: &App,
) -> Option<Arc<gpui::RenderImage>> {
    let resolved = resolve_mod_asset(path, asset_root);
    let cache_key = resolved
        .as_ref()
        .map_or_else(|| path.to_owned(), |p| p.to_string_lossy().into_owned());
    let tint = [color.r, color.g, color.b, color.a].map(|v| (v * 255.).round() as u8);
    let pixels = icon_pixels(size, density);
    thread_local! {
        static IMAGES: std::cell::RefCell<lru::LruCache<(String, [u8; 4], [u32; 2], bool), Option<Arc<gpui::RenderImage>>>> =
            std::cell::RefCell::new(lru::LruCache::new(std::num::NonZeroUsize::new(256).unwrap()));
    }
    IMAGES.with_borrow_mut(|images| {
        let key = (cache_key, tint, pixels, grayscale);
        if let Some(image) = images.get(&key) { return image.clone(); }
        let image = (|| {
                // `svg()` also takes inline source, as the pane-header splits do.
                let bytes = if let Some(file) = &resolved {
                    std::borrow::Cow::Owned(std::fs::read(file).ok()?)
                } else if path.trim_start().starts_with('<') {
                    std::borrow::Cow::Owned(path.as_bytes().to_vec())
                } else {
                    AssetSource::load(&dock::Icons, path).ok()??
                };
                // A PNG logo (Codex's) is drawn: scaled to the rect, then
                // multiplied by the tint.
                let straight: Vec<[u8; 4]> = if path.to_ascii_lowercase().ends_with(".png") {
                    let decoded = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png).ok()?.to_rgba8();
                    image::imageops::resize(&decoded, pixels[0], pixels[1], image::imageops::FilterType::Triangle)
                        .pixels()
                        .map(|p| p.0)
                        .collect()
                } else {
                    let source = std::str::from_utf8(&bytes)
                        .ok()?
                        .replace("currentColor", "#ffffff");
                    let tree = resvg::usvg::Tree::from_str(&source, &Default::default()).ok()?;
                    let mut pixmap = resvg::tiny_skia::Pixmap::new(pixels[0], pixels[1])?;
                    let view = tree.size();
                    let transform = resvg::tiny_skia::Transform::from_scale(
                        pixels[0] as f32 / view.width(),
                        pixels[1] as f32 / view.height(),
                    );
                    resvg::render(&tree, transform, &mut pixmap.as_mut());
                    pixmap
                        .pixels()
                        .iter()
                        .map(|p| {
                            let p = p.demultiply();
                            [p.red(), p.green(), p.blue(), p.alpha()]
                        })
                        .collect()
                };
                let mut raster = image::RgbaImage::new(pixels[0], pixels[1]);
                for (out, straight) in raster.pixels_mut().zip(straight) {
                    let [mut r, mut g, mut b, a] = std::array::from_fn(|i| {
                        ((u16::from(straight[i]) * u16::from(tint[i]) + 127) / 255) as u8
                    });
                    if grayscale {
                        // Image.adjust_bcs luminance.
                        let grey = (f32::from(r) * 0.3 + f32::from(g) * 0.59 + f32::from(b) * 0.11).round().min(255.) as u8;
                        (r, g, b) = (grey, grey, grey);
                    }
                    // RenderImage uploads BGRA.
                    out.0 = [b, g, r, a];
                }
                Some(Arc::new(gpui::RenderImage::new(vec![image::Frame::new(
                    raster,
                )])))
        })();
        if let Some((_, Some(old))) = images.push(key, image.clone()) { retire_icon(old, cx); }
        image
    })
}

/// The raster (and cache key) size of an icon drawn `size` points wide at
/// `density` pixels per point.
fn icon_pixels(size: [f32; 2], density: f32) -> [u32; 2] {
    size.map(|v| (v * density).round().clamp(1., 256.) as u32)
}

/// A pane-header toolbar icon, rasterized as the status strips rasterize theirs.
/// `slot` is painted()'s own rect, so layout and hit geometry stay as drawn.
/// Only the raster changes: the icon's unzoomed size at a bucketed density
/// ([`strip_icon_density`]), so a Push/Pull zoom reuses a few rasters per icon
/// instead of rasterizing and uploading a new size on every frame.
#[derive(Debug, PartialEq)]
struct HeaderIcon {
    slot: Rect,
    size: [f32; 2],
    density: f32,
}

/// A still `Draw::Svg` of a header drawn at `header_scale`. Spinners and other
/// draws stay with painted().
fn header_icon(draw: &Draw, header_scale: f32, display_scale: f32) -> Option<HeaderIcon> {
    let Draw::Svg { rect, spin_ms: None, .. } = draw else { return None };
    if !(header_scale.is_finite() && header_scale > 0.) {
        return None;
    }
    Some(HeaderIcon {
        slot: *rect,
        size: [rect.w / header_scale, rect.h / header_scale],
        density: strip_icon_density(display_scale, header_scale),
    })
}

/// Raster density for a pane status strip icon. Starts from the device pixels
/// per layout point (display scale times the strip's zoom). Rounds up to the
/// power-of-two buckets the metric icons use: 2, 4, 8, 16. A continuous zoom
/// then reuses at most four rasters per icon.
///
/// A resting strip on a display the bucket does not divide evenly (1.25x,
/// 1.5x, 2.625x, 3x) takes the display's own pixels instead. A bucket there
/// would be resampled by a fractional ratio and stay soft while still.
fn strip_icon_density(scale_factor: f32, draw_scale: f32) -> f32 {
    let bucket = (scale_factor * draw_scale).max(2.).log2().ceil().exp2().min(16.);
    let resting = (draw_scale - 1.).abs() <= 1e-3;
    let uneven = (bucket / scale_factor).fract() != 0.;
    if resting && uneven && (1.0..=16.0).contains(&scale_factor) { scale_factor } else { bucket }
}

/// How long spinners turn within one frame before the whole window redraws.
const SPIN_REDRAW: Duration = Duration::from_secs(1);

/// The angle now of an icon turning once per `period` milliseconds.
fn spin_angle(period: f32) -> gpui::Radians {
    let turn = (anim_clock_ms() % f64::from(period)) / f64::from(period);
    gpui::radians((turn * std::f64::consts::TAU) as f32)
}

/// A decorative icon should not redraw the whole workspace. Ticks turn the
/// icons inside the last frame; the window redraws once per [`SPIN_REDRAW`],
/// or when an icon is in a layer the frame holds as one picture.
fn spinner_tick(window: &Window, cx: &App) {
    thread_local! {
        static PENDING: std::cell::RefCell<std::collections::HashSet<gpui::WindowId>> = Default::default();
    }
    let id = window.window_handle().window_id();
    if !window.is_visible() || !PENDING.with_borrow_mut(|pending| pending.insert(id)) {
        return;
    }
    let delay = |window: &Window| Duration::from_millis(if window.is_window_active() { 50 } else { 125 });
    let mut wait = delay(window);
    window.spawn(cx, async move |cx| {
        let started = Instant::now();
        loop {
            cx.background_executor().timer(wait).await;
            let next = cx.update(|window, _| {
                if !window.is_visible() || !window.has_spins() {
                    return None;
                }
                if started.elapsed() < SPIN_REDRAW && window.turn_spins(spin_angle) {
                    return Some(delay(window));
                }
                window.refresh();
                None
            });
            match next {
                Ok(Some(next)) => wait = next,
                _ => break,
            }
        }
        PENDING.with_borrow_mut(|pending| pending.remove(&id));
    }).detach();
}

/// A spinning icon keeps ticking only while it reaches the screen: its painted
/// bounds meet the current clip. The root clip is the viewport; a captured
/// layer with its own extent clips to that extent, so icons in layers that
/// are projected afterwards keep turning.
fn spinner_visible(icon: Bounds<Pixels>, clip: Bounds<Pixels>) -> bool {
    icon.intersects(&clip)
}

/// Paints nothing; asks for the next spinner tick when the icon it overlays
/// is painted and visible. Replayed or cached frames do not paint it, and the
/// next live frame resumes the ticks.
fn spinner_ticker(angle: gpui::Radians, period: f32) -> impl IntoElement {
    canvas(|_, _, _| (), move |bounds, _, window, cx| {
        if spinner_visible(bounds, window.content_mask().bounds) {
            window.track_spin(bounds, angle, period);
            spinner_tick(window, cx);
        }
    })
    .absolute()
    .inset_0()
}

fn mod_animation(window: &Window, animated: bool) {
    if animated {
        window.request_animation_frame();
    }
}

/// Alpha of the halo just outside and inside a mod ring, matching the
/// coverage the one-pixel polyline feather leaves there.
const FEATHER_OUTER: f32 = 0.25;
const FEATHER_INNER: f32 = 0.6;

fn painted(
    draws: &mut impl Iterator<Item = Draw>,
    origin: Rect,
    strip_text: Option<&WindowTextSystem>,
    filtered_draw: Option<&dyn Fn(&Draw, Rect) -> Option<AnyElement>>,
    status_scale: Option<f32>,
    asset_root: Option<&Path>,
    cx: &App,
) -> Div {
    let slot = |r: Rect| {
        div()
            .absolute()
            .left(px(r.x - origin.x))
            .top(px(r.y - origin.y))
            .w(px(r.w))
            .h(px(r.h))
    };
    let mut parent = div().absolute().inset_0();
    while let Some(item) = draws.next() {
        if let Some(element) = filtered_draw.and_then(|paint| paint(&item, origin)) {
            parent = parent.child(element);
            continue;
        }
        let el = match item {
            Draw::Unclip => break,
            Draw::Clip { rect } => slot(rect).overflow_hidden().child(painted(draws, rect, strip_text, filtered_draw, status_scale, asset_root, cx)),
            Draw::Rect {
                rect,
                color,
                radius,
            } => slot(rect)
                .bg(ink(color))
                .rounded_tl(px(radius[0]))
                .rounded_tr(px(radius[1]))
                .rounded_br(px(radius[2]))
                .rounded_bl(px(radius[3])),
            Draw::Border {
                rect,
                width,
                color,
                radius,
            } => {
                // Layout rounds each edge to whole pixels, so a 1.5 px ring
                // arrives as 2 px on one side and 1 px on the other. A circle
                // with sides within a pixel of each other is one stroke at
                // their mean width.
                let half = rect.w.min(rect.h) / 2.;
                let mean = width.iter().sum::<f32>() / 4.;
                if (rect.w - rect.h).abs() < 0.5 && half > 0. && radius.iter().all(|v| *v + 0.01 >= half)
                    && mean > 0. && width.iter().all(|w| (*w - mean).abs() <= 0.5)
                {
                    // The stroke fades out over one device pixel beyond each edge;
                    // GPUI's quad edge is sharp. Paint the stroke, then a faint
                    // one-pixel halo outside and inside it.
                    let stroke = mean.min(half);
                    let color = ink(color);
                    parent = parent.child(slot(rect).child(gpui::canvas(|_, _, _| (), move |bounds, _, win, _| {
                        let pixel = 1. / win.scale_factor();
                        let ring = |win: &mut Window, b: Bounds<Pixels>, width: f32, alpha: f32| {
                            let mut c = color;
                            c.a *= alpha;
                            win.paint_quad(gpui::quad(b, b.size.width.min(b.size.height) / 2., gpui::transparent_black(),
                                px(width), c, gpui::BorderStyle::Solid));
                        };
                        ring(win, bounds, stroke, 1.);
                        ring(win, bounds.dilate(px(pixel)), pixel, FEATHER_OUTER);
                        ring(win, bounds.dilate(px(-stroke)), pixel, FEATHER_INNER);
                    }).size_full()));
                    continue;
                }
                slot(rect)
                    .border_t(px(width[0]))
                    .border_r(px(width[1]))
                    .border_b(px(width[2]))
                    .border_l(px(width[3]))
                    .border_color(ink(color))
                    .rounded_tl(px(radius[0]))
                    .rounded_tr(px(radius[1]))
                    .rounded_br(px(radius[2]))
                    .rounded_bl(px(radius[3]))
            }
            Draw::Scrollbar {
                thumb,
                track,
                color,
            } => {
                parent = parent.child(slot(track).bg(rgba(0xffffff09)));
                slot(thumb).rounded(px(3.)).bg(ink(color))
            }
            Draw::Text {
                rect,
                text,
                font,
                color,
                align,
                nowrap,
                truncate,
                key,
                frames,
                highlight,
            } => {
                let text = frame_text(&text, &frames).to_owned();
                slot(rect)
                    .when(cfg!(target_os = "macos") && status_scale.is_some() && is_status_label(&key), |d| d.font_family(STRIP_FONT))
                    .text_size(px(font.size))
                    .font_weight(FontWeight(font.weight as f32))
                    .line_height(strip_text.map_or(px(font.size * 1.3), |system| {
                        let mut face = gpui::font(STRIP_FONT);
                        face.weight = FontWeight(font.weight as f32);
                        let id = system.resolve_font(&face);
                        let ascent = f32::from(system.ascent(id, px(font.size)));
                        let descent = f32::from(system.descent(id, px(font.size))).abs();
                        // TextParagraph starts at the top of the slot with a whole-point ascent.
                        // GPUI centers its ascent and descent within the requested line height.
                        px(2. * ascent.ceil() - ascent + descent)
                    }))
                    .text_color(ink(color))
                    // The mod layout already placed the lines. A slot one line tall
                    // must not wrap again over a fraction of a pixel ("+ Add server").
                    .when(nowrap || (!text.contains('\n') && rect.h < font.size * 1.3 * 1.5), |d| d.whitespace_nowrap())
                    .when(truncate, |d| d.truncate())
                    .when(align == graffitty_mods::TextAlign::Right, |d| {
                        d.text_right()
                    })
                    .when(align == graffitty_mods::TextAlign::Center, |d| {
                        d.text_center()
                    })
                    .child(highlighted_text(text, highlight))
            }
            Draw::Svg { rect, path, color, spin_ms: None, grayscale: false }
                if status_scale == Some(2.) && path == "zoom-in.svg" && rect.w == 16. && rect.h == 16. =>
                slot(rect).child(img(panel_icon(PanelIcon::Zoom, color, cx)).size_full()),
            Draw::Svg {
                rect,
                path,
                color,
                spin_ms,
                grayscale,
            } => {
                let image = spin_ms
                    .is_none()
                    .then(|| {
                        svg_icon_in(
                            &path,
                            asset_root,
                            color,
                            [rect.w, rect.h],
                            status_scale.unwrap_or(2.).max(2.),
                            grayscale,
                            cx,
                        )
                    })
                    .flatten();
                match image {
                    Some(image) => slot(rect).child(img(image).size_full()),
                    None => {
                        let icon = match resolve_mod_asset(&path, asset_root) {
                            Some(file) => svg().external_path(file.to_string_lossy().into_owned()),
                            None => svg().path(path),
                        };
                        let mut tint = ink(color);
                        if grayscale {
                            let grey = tint.r * 0.3 + tint.g * 0.59 + tint.b * 0.11;
                            (tint.r, tint.g, tint.b) = (grey, grey, grey);
                        }
                        let icon = icon.size_full().text_color(tint);
                        // `spin(ms)`: one turn per period on the frontend's clock.
                        match spin_ms.filter(|p| *p > 0.) {
                            Some(period) => {
                                let angle = spin_angle(period);
                                let icon = icon.with_transformation(gpui::Transformation::rotate(angle));
                                slot(rect).child(icon).child(spinner_ticker(angle, period))
                            }
                            None => slot(rect).child(icon),
                        }
                    }
                }
            }
            Draw::Image {
                rect,
                path,
                opacity,
                grayscale,
            } => slot(rect).opacity(opacity).child(
                // A user mod's relative file resolves from its own directory;
                // a bare file name is an app resource so it does not parse as a URL.
                img(if let Some(file) = resolve_mod_asset(&path, asset_root) {
                    ImageSource::Resource(Resource::Path(Arc::from(file)))
                } else if path.contains("://") {
                    ImageSource::from(path)
                } else {
                    ImageSource::Resource(Resource::Embedded(path.into()))
                })
                    .size_full()
                    .when(grayscale, |i| i.grayscale(true)),
            ),
        };
        parent = parent.child(el);
    }
    parent
}
// GPUI maps hitboxes through the wall, but events still carry window coordinates.
fn header_pointer(
    surface: Option<(Bounds<Pixels>, flat_world::Wall)>,
    position: Point<Pixels>,
    origin: Point<Pixels>,
    scale: f32,
) -> (f32, f32) {
    let p = surface
        .and_then(|(b, wall)| wall.unproject_continuous(b, position))
        .unwrap_or(position)
        - origin;
    (f32::from(p.x) / scale, f32::from(p.y) / scale)
}

#[cfg(test)]
mod touch_tests {
    use super::{ModFinger, ModTouch, PointerEvent};
    use gpui::{TouchId, TouchPhase, point, px};

    fn resting(serial: u64) -> ModTouch {
        let finger = ModFinger {
            id: TouchId(1), scroll_origin: point(px(0.), px(0.)), scroll_zoom: 1., start: [40., 60.], last: [40., 60.],
            serial, dragged: false, held: false, braked: false, wandered: false,
        };
        ModTouch { finger: Some(finger), serial, ..ModTouch::default() }
    }

    /// The buttons that went down and up, and how the contact ended.
    fn clicks(events: &[PointerEvent]) -> Vec<String> {
        events.iter().filter_map(|event| Some(match event {
            PointerEvent::Down { button, .. } => format!("{button:?} down"),
            PointerEvent::Up { x, y, button } => format!("{button:?} up {x},{y}"),
            PointerEvent::Cancel { .. } => "cancel".into(),
            PointerEvent::Leave => "leave".into(),
            _ => return None,
        })).collect()
    }

    #[test]
    fn a_quick_tap_clicks_and_never_opens_the_menu() {
        let touch = resting(1);
        assert_eq!(clicks(&touch.finger.unwrap().lift(false)), ["Left down", "Left up 40,60", "leave"]);
        assert!(touch.finger.unwrap().lift(true).is_empty(), "a canceled tap does nothing");
    }

    #[test]
    fn stationary_release_changes_at_450_ms() {
        let start = std::time::Instant::now();
        let release = |ms| {
            let mut touch = resting(1);
            if start + std::time::Duration::from_millis(ms) >= start + super::MOD_HOLD {
                touch.hold(1).unwrap();
            }
            clicks(&touch.finger.unwrap().lift(false))
        };
        assert_eq!(release(449), ["Left down", "Left up 40,60", "leave"]);
        assert_eq!(release(450), ["cancel", "Right down", "Right up 40,60", "leave"]);
    }

    #[test]
    fn a_still_long_press_opens_the_menu_on_lift_without_a_click() {
        let mut touch = resting(1);
        assert_eq!(clicks(&touch.hold(1).unwrap()), ["Left down"], "the hold presses, and opens nothing yet");
        assert!(touch.hold(1).is_none(), "one hold per finger");
        let mut finger = touch.finger.unwrap();
        // A finger is never perfectly still.
        assert!(matches!(finger.drag_to([44., 63.]), PointerEvent::Move { x: 44., y: 63. }));
        // The left press is canceled first, so it never becomes a click.
        assert_eq!(clicks(&finger.lift(false)), ["cancel", "Right down", "Right up 40,60", "leave"]);
        assert_eq!(clicks(&finger.lift(true)), ["cancel", "leave"], "a canceled hold opens nothing");
    }

    #[test]
    fn a_held_finger_that_moves_drags_and_opens_no_menu() {
        let mut touch = resting(1);
        touch.hold(1).unwrap();
        let mut finger = touch.finger.unwrap();
        for at in [[60., 60.], [41., 60.]] {
            finger.drag_to(at);
            finger.last = at;
        }
        // Back near its start it is still a drag.
        assert_eq!(clicks(&finger.lift(false)), ["Left up 41,60", "leave"]);
    }

    #[test]
    fn a_scrolling_or_later_finger_is_no_long_press() {
        let mut touch = resting(2);
        assert!(touch.hold(1).is_none(), "the timer of an earlier finger");
        touch.finger.as_mut().unwrap().dragged = true;
        assert!(touch.hold(2).is_none(), "a scrolling finger");
        assert!(touch.finger.unwrap().lift(false).is_empty());
        touch.finger = None;
        assert!(touch.hold(2).is_none(), "a lifted finger");
    }

    #[test]
    fn stepping_through_agents_visits_a_child_between_its_neighbours() {
        let rows = |focused: &str| serde_json::json!([
            { "id": "t1", "focused": focused == "t1", "subs": [
                { "kind": "shell", "row_id": "t9" },
                { "kind": "agent", "row_id": "t3", "focused": focused == "t3" },
            ] },
            { "id": "t2", "focused": focused == "t2", "subs": [] },
        ]);
        for (from, next, previous) in [("t1", "t3", "t2"), ("t3", "t2", "t1"), ("t2", "t1", "t3"), ("", "t1", "t2")] {
            assert_eq!(super::agent_step(&rows(from), true).as_deref(), Some(next), "forward from {from:?}");
            assert_eq!(super::agent_step(&rows(from), false).as_deref(), Some(previous), "back from {from:?}");
        }
        assert_eq!(super::agent_step(&serde_json::json!([]), true), None);
    }

    fn closes_glide(event: Option<PointerEvent>) -> bool {
        matches!(event, Some(PointerEvent::Wheel { dx, dy, gesture: Some(g), .. })
            if dx == 0. && dy == 0. && g.ended && g.momentum && !g.began)
    }

    /// iOS: a flick from blank panel space glides under GPUI's recognizer.
    /// A finger then lands on a row and drags the other way. The recognizer
    /// closes its stopped glide a frame later, after that drag began.
    #[test]
    fn a_finger_that_stops_the_recognizer_glide_keeps_its_drag() {
        let mut touch = ModTouch::default();
        for phase in [TouchPhase::Started, TouchPhase::Moved, TouchPhase::Ended, TouchPhase::MomentumMoved] {
            assert!(touch.passes_recognizer(phase), "{phase:?}");
        }
        let (braked, close) = touch.land(true, true, [40., 60.], 1.0).expect("a row claims the finger");
        assert!(braked, "stopping a glide is no tap");
        assert!(closes_glide(close), "the glide closes before the finger's drag begins");
        // The finger's drag now owns the list: the late close is dropped.
        assert!(!touch.passes_recognizer(TouchPhase::MomentumMoved));
        assert!(!touch.passes_recognizer(TouchPhase::MomentumEnded));
        // The next recognizer stream reaches the mod again.
        assert!(touch.passes_recognizer(TouchPhase::Started));
        assert!(touch.passes_recognizer(TouchPhase::MomentumEnded));
    }

    #[test]
    fn blank_space_leaves_a_recognizer_glide_to_the_recognizer() {
        let mut touch = ModTouch::default();
        assert!(touch.land(false, true, [0., 0.], 1.0).is_none());
        assert!(touch.passes_recognizer(TouchPhase::MomentumEnded), "the recognizer ends its caught glide itself");
        assert!(touch.land(false, false, [0., 0.], 1.0).is_none());
    }

    #[test]
    fn a_row_tap_with_nothing_gliding_stays_a_tap() {
        let mut touch = ModTouch::default();
        let (braked, close) = touch.land(true, false, [0., 0.], 1.0).unwrap();
        assert!(!braked && close.is_none());
        assert!(touch.passes_recognizer(TouchPhase::MomentumEnded));
    }

    #[test]
    fn the_panels_own_glide_closes_where_it_ran() {
        let mut touch = ModTouch { flinging: true, momentum_at: [5., 7.], ..ModTouch::default() };
        let (braked, close) = touch.land(false, false, [90., 90.], 1.0).expect("its own glide is the panel's to stop");
        assert!(braked && !touch.flinging);
        assert!(matches!(close, Some(PointerEvent::Wheel { x, y, .. }) if x == 5. && y == 7.));
        assert!(touch.passes_recognizer(TouchPhase::MomentumEnded));
    }
}

#[cfg(test)]
mod header_tests {
    use super::{Vec2, flat_world::Wall, header_pointer};
    use gpui::{Bounds, point, px, size};

    #[test]
    fn pane_header_maps_the_displayed_button_back_to_mod_coordinates() {
        let bounds = Bounds::new(point(px(0.), px(40.)), size(px(1600.), px(958.)));
        let origin = point(px(900.), px(140.));
        let button = origin + point(px(300.), px(21.));
        let wall = Wall { tilt: Vec2::new(0.18, -0.1), curvature: 0.1, ..Wall::default() };
        let displayed = wall.project(bounds, button).unwrap();
        assert_ne!(displayed, button);
        let (x, y) = header_pointer(Some((bounds, wall)), displayed, origin, 1.5);
        assert!((x - 200.).abs() < 0.1 && (y - 14.).abs() < 0.1, "{x}, {y}");
        assert_eq!(header_pointer(None, button, origin, 1.5), (200., 14.));
    }

    #[test]
    fn pane_header_in_edge_margin_extrapolates_outside_instead_of_snapping() {
        let bounds = Bounds::new(point(px(0.), px(40.)), size(px(1600.), px(958.)));
        let origin = point(px(0.), px(40.));
        let wall = Wall { edge_margin: 40., ..Wall::default() };
        let button = origin + point(px(120.), px(15.));
        let displayed = wall.project(bounds, button).unwrap();
        let (x, y) = header_pointer(Some((bounds, wall)), displayed, origin, 1.);
        assert!((x - 120.).abs() < 0.1 && (y - 15.).abs() < 0.1, "{x}, {y}");
        if cfg!(not(native_metal)) {
            // A pointer in the transparent outer margin strip must stay negative
            // (outside the header) rather than falling back to raw window coords.
            let (mx, my) = header_pointer(Some((bounds, wall)), point(px(20.), px(55.)), origin, 1.);
            assert!(mx < 0. && my < 0., "margin pointer should extrapolate outside header: ({mx}, {my})");
        }
    }
}

#[derive(Debug)]
pub(super) struct PendingFocus {
    workspace: String,
    pane: u64,
    fit: bool,
    /// Cross-session arrival reveals snap without `FitMotion` so the arrival
    /// flight captures the framed target directly.
    instant: bool,
    started: std::time::Instant,
    /// Its tab shows in another Multi-Monitor slot: `route_mod_focus`
    /// hands it to that window on the next frame.
    route: bool,
    /// Its route waited: no window took the focus for the click yet, so
    /// the window that finally reveals it does.
    held: bool,
}

/// What `route_mod_focus` did with a pending focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Routed {
    /// Revealed in this window, or nothing to route.
    Stayed,
    /// Handed to the monitor window at this index in `member.handles()`.
    HandedOff(usize),
    /// Waiting for the group's session switch or the target window's
    /// session view (Agents._monitor_target returns null). A group
    /// window's next workspace update resumes it (`resume_mod_focus`).
    Held,
    /// Expired while it waited.
    Dropped,
}

impl Routed {
    /// The invoking window leaves activation to the routed window, or to
    /// whichever window reveals a held focus later.
    pub(super) fn leaves_invoker(self) -> bool {
        matches!(self, Routed::HandedOff(_) | Routed::Held)
    }
}

/// Whether a route may run now (Agents._monitor_target).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RevealWait {
    Go,
    Hold,
    Drop,
}

/// A switch commits its family after resizing the new layout, so a reveal
/// made earlier would be hidden again. A target window still showing
/// another session cannot reveal the agent yet.
fn reveal_wait(switching: bool, target_ready: Option<bool>, expired: bool) -> RevealWait {
    if expired {
        RevealWait::Drop
    } else if switching || target_ready == Some(false) {
        RevealWait::Hold
    } else {
        RevealWait::Go
    }
}

/// Where a Multi-Monitor group reveals a tab (Agents._monitor_target).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MonitorRoute {
    /// This window shows the tab's slot, or no group applies.
    Here,
    /// The window at this index in `window_slots` shows it.
    Window(usize),
    /// No window shows the slot: this window takes it (select_subtab).
    TakeSlot,
}

fn monitor_route(tab_slot: Option<usize>, my_slot: Option<usize>, window_slots: &[Option<usize>]) -> MonitorRoute {
    match (tab_slot, my_slot) {
        (Some(slot), Some(mine)) if slot != mine => window_slots
            .iter()
            .position(|s| *s == Some(slot))
            .map_or(MonitorRoute::TakeSlot, MonitorRoute::Window),
        _ => MonitorRoute::Here,
    }
}

// A restored fit or one still animating is already on its way to the
// requested view. Toggling it would take the agent out of view again.
fn agent_needs_fit_command(id: u64, mode: framing::FrameMode, navigation: framing::Navigation, settled_here: bool) -> bool {
    settled_here || mode != framing::FrameMode::Pane(id) || navigation != framing::Navigation::default()
}

/// Whether focusing an agent in `target_workspace` should snap without post-landing
/// `FitMotion`: true for cross-session switches, while the target session's topology
/// is still in flight (e.g. a second single-click after `session_switched`), or when
/// replacing a still-pending routed/held multi-monitor switch for the same workspace.
fn focus_is_instant(
    target_workspace: &str,
    current_workspace: &str,
    topology_ready: bool,
    existing: Option<&PendingFocus>,
) -> bool {
    target_workspace != current_workspace
        || !topology_ready
        || existing.is_some_and(|p| {
            p.instant
                && p.workspace == target_workspace
                && (p.route || p.held)
                && !p.expired()
        })
}

impl PendingFocus {
    pub(super) fn new(workspace: &str, pane: u64, fit: bool) -> Self {
        Self {
            workspace: workspace.into(),
            pane,
            fit,
            instant: false,
            started: std::time::Instant::now(),
            route: false,
            held: false,
        }
    }

    pub(super) fn with_instant(mut self, instant: bool) -> Self {
        self.instant = instant;
        self
    }

    /// Keeps a waiting route pending until an event resumes it.
    fn hold(&mut self) {
        self.route = true;
        self.held = true;
    }

    fn expired(&self) -> bool {
        self.started.elapsed() > std::time::Duration::from_secs(10)
    }

    fn upgrade_double_click(&mut self, workspace: &str, pane: u64) -> bool {
        if self.workspace != workspace || self.pane != pane || self.expired() {
            return false;
        }
        self.fit = true;
        true
    }

    /// Whether this pending focus stays valid after `session_switched` / `session_closed`.
    ///
    /// Clears focus targeting the session being closed or left so returning later
    /// cannot replay stale focus, while preserving intentional cross-session
    /// navigation toward an incoming destination.
    pub(super) fn survives_session_event(
        &self,
        switched: bool,
        previous_workspace: &str,
        event_workspace: Option<&str>,
    ) -> bool {
        if self.expired() {
            return false;
        }
        if switched {
            match event_workspace.filter(|w| !w.is_empty()) {
                Some(next) if next != previous_workspace => {
                    previous_workspace.is_empty() || self.workspace != previous_workspace
                }
                _ => true,
            }
        } else {
            let closed = event_workspace
                .filter(|w| !w.is_empty())
                .unwrap_or(previous_workspace);
            closed.is_empty() || self.workspace != closed
        }
    }

    /// Whether this pending focus stays valid after `Event::Ready` updates the
    /// active workspace from `previous_workspace` to `ready_workspace`.
    pub(super) fn survives_ready_workspace(
        &self,
        previous_workspace: &str,
        ready_workspace: &str,
    ) -> bool {
        if previous_workspace == ready_workspace {
            return !self.expired();
        }
        let next = (!ready_workspace.is_empty()).then_some(ready_workspace);
        self.survives_session_event(next.is_some(), previous_workspace, next)
    }

    #[cfg(test)]
    pub(super) fn target(&self) -> (&str, u64, bool) {
        (&self.workspace, self.pane, self.fit)
    }
}

/// Whether a pending focus can match panes in the window's current layout.
fn pending_focus_ready(focus: &PendingFocus, current_workspace: &str, topology_ready: bool) -> bool {
    topology_ready && !focus.expired() && focus.workspace == current_workspace
}

/// Target tab a pending focus will immediately reveal in this window on
/// topology arrival, so `Event::Topology` can select it directly instead of
/// selecting another tab first and cancelling `session_flight`.
fn pending_focus_arrival_tab(
    focus: Option<&PendingFocus>,
    current_workspace: &str,
    topology_ready: bool,
    pane_tab: impl FnOnce(u64) -> Option<u64>,
    monitor_switching: bool,
    target_slot: impl FnOnce(u64) -> Option<usize>,
    my_slot: Option<usize>,
) -> Option<u64> {
    let target = focus?;
    if !pending_focus_ready(target, current_workspace, topology_ready) || monitor_switching {
        return None;
    }
    let tab = pane_tab(target.pane)?;
    if target_slot(tab).is_some_and(|slot| my_slot.is_some_and(|mine| mine != slot)) {
        return None;
    }
    Some(tab)
}

/// Whether a deferred Multi-Monitor focus handoff still targets the same
/// desktop entity, connection generation, ready topology, and workspace.
fn handoff_still_valid(
    expected_identity: Option<(EntityId, u64)>,
    current_owner: EntityId,
    current_generation: u64,
    focus_workspace: &str,
    current_workspace: &str,
    topology_ready: bool,
) -> bool {
    expected_identity == Some((current_owner, current_generation))
        && topology_ready
        && current_workspace == focus_workspace
}

/// Whether a deferred cross-server agent focus handoff still targets the same
/// desktop entity, connection generation, and server session group.
fn elsewhere_handoff_still_valid(
    expected_owner: EntityId,
    current_owner: EntityId,
    expected_generation: u64,
    current_generation: u64,
    expected_group: &str,
    current_group: &str,
) -> bool {
    expected_owner == current_owner
        && expected_generation == current_generation
        && expected_group == current_group
}

/// Whether a previously held focus succeeded in revealing locally and should
/// now activate this window.
fn held_focus_should_activate(
    held_and_fresh: bool,
    applied_ok: bool,
    remaining: Option<&PendingFocus>,
) -> bool {
    held_and_fresh && applied_ok && remaining.is_none()
}

impl Desktop {
    pub(super) fn agent_row_id(&self, pane: u64) -> String {
        agent_catalog::route(self.session_group(), self.attention.epoch(), &self.workspace, &pane_id::address(pane))
    }

    pub(super) fn script_panel(
        &self,
        index: usize,
        compact: bool,
        horizontal: bool,
        parent: Option<AnyWindowHandle>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let mut panels = self.mod_panels.borrow_mut();
        let bounds = panels.bounds[index].clone();
        // ModView.set_zoom: the mod lays out in its own units and draws
        // `zoom` times larger; pointer positions are divided back.
        let zoom = dock_index(index).map_or(self.docks.status_scale, |panel| self.docks.scales[panel]);
        panels.zooms[index].set(zoom);
        let mut el = div()
            .id(("script-panel", index))
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .overflow_hidden();
        let copy = match panels.copies[index].clone() {
            Ok(id) => id,
            Err(err) => return el.child(err),
        };
        let name = panels.names[index].clone();
        // ModService.publish_window: a configured panel (including a custom mod
        // replacing a built-in slot) reads every window source, not only the
        // ones its built-in neighbours draw.
        let streams = panel_streams(
            index,
            &name,
            self.settings.mods.get(&name).and_then(|s| s.entry.as_deref()),
        );
        let rows = streams.agents.then(|| {
            let sources = agent_sources(self, cx);
            with_agents(|model| agent_rows(model, &sources))
        });
        let session_rows = streams.sessions.then(|| self.session_list_rows(cx));
        let asset_root = panels.asset_roots.get(index).and_then(|p| p.clone());
        let cursor = mod_cursor_style(
            panels
                .cursors
                .get(&copy)
                .copied()
                .unwrap_or(graffitty_mods::Cursor::Arrow),
        );
        let hovered_tip = (!self.touch.enabled)
            .then(|| panels.tooltips.get(&copy).cloned())
            .flatten()
            .filter(|t| !t.is_empty());
        let desktop_mic = index == 2 && panels.builtin_status && !self.touch.enabled && self.settings.settings.dictation.desktop_mic;
        // ModView.process: advance any active finger fling on this panel.
        let flinging = panels.advance_touch_fling(copy);
        let host = panels.host.as_mut().unwrap();
        if streams.resources {
            host.publish("resources", self.pane_status_resources());
        }
        if streams.pane_resources {
            host.publish("pane_resources", self.pane_resource_groups(cx));
        }
        if streams.panes_and_focus {
            host.publish("system_usage", self.system_usage.clone());
            host.publish("panes", self.mod_panes());
            host.publish("focused", json!({"pane": self.pane.map(pane_id::address), "tab": self.tab}));
        }
        if let Some(rows) = rows {
            host.publish("agents", rows);
            host.publish(
                "agent_selection",
                json!(
                    self.pane
                        .map(|p| self.agent_row_id(p))
                ),
            );
        }
        if let Some(session_rows) = session_rows {
            host.publish("sessions", session_rows);
            host.publish("sessions_pending", json!(self.session_switching.as_ref().map(|switching| json!({"server": self.session_group(), "session": switching.session}))));
            host.publish("sessions_status", json!(self.session_status));
            let drop_hint = cx
                .try_global::<SessionsDropHint>()
                .and_then(|h| h.0.as_ref())
                .map_or_else(|| json!({}), |t| json!({"server": t.server, "session": t.session, "key": t.key}));
            host.publish("sessions_drop", drop_hint);
        }
        host.publish(
            "window",
            json!({"touch":self.touch.enabled,"platform":std::env::consts::OS,"active":window.is_window_active()}),
        );
        let mut props = json!(self.settings.mods[&name].props);
        let size = bounds.get().size / zoom;
        if streams.session_bar {
            let streaming = self
                .subscribed
                .iter()
                .any(|id| id.0 >= pane_id::CHROMIUM_BASE);
            #[cfg(all(any(target_os = "macos", target_os = "ios", target_os = "android", windows), feature = "e2e"))]
            let streaming = streaming && !crate::e2e::staged(self.remote_url.as_deref());
            let video = self
                .connection
                .client
                .video_transport(streaming)
                .unwrap_or_else(|| json!({}));
            let session = self
                .sessions
                .as_array()
                .into_iter()
                .flatten()
                .find(|s| s["id"] == self.workspace);
            host.publish("session",json!({"name":session.map(session_name),"id":self.workspace,"local":!self.connection.client.is_remote(),"server":self.session_group(),
                // ModService._session: a remote session shows its server's OS.
                "platform":if self.connection.client.is_remote() { self.server_platform.as_str() } else { std::env::consts::OS },
                "connected":!self.messages.server_lost(),
                "video":video}));
            host.publish("effects", self.mod_effects());
            host.publish(
                "prefix",
                json!({"available":!self.settings.bindings.prefix.key.is_empty(),"active":self.prefix,"key":self.prefix_label()}),
            );
        }
        props["width"] = json!(f32::from(size.width));
        // PanelWindow._props: the host window, whether and where it is
        // docked, and `row` for a compact band's body.
        let side = dock_index(index)
            .map_or(Some(if self.docks.status_top { 2 } else { 3 }), |panel| self.docks.side_of(panel))
            .filter(|_| parent.is_none())
            .map_or("", |side| ["left", "right", "top", "bottom"][side]);
        props["window"] = json!(self.host_window.window_id().as_u64());
        props["docked"] = json!(!side.is_empty());
        props["side"] = json!(side);
        props["row"] = json!(if matches!(index, PANE_STATUS | RESOURCE_MONITOR) { horizontal } else { compact && horizontal });
        let compact = if matches!(index, PANE_STATUS | RESOURCE_MONITOR) || (index == 1 && parent.is_none()) {
            compact
        } else if size.width > px(0.) {
            size.width < px(80.)
        } else {
            compact
        };
        props["compact"] = json!(compact);
        if index == 2 {
            props["desktop_mic"] = json!(desktop_mic);
            props["mic_active"] = json!(desktop_mic && self.dictation.shown());
            props["mic_disabled"] = json!(desktop_mic && self.dictation.mic_disabled());
            // The effective configured ToggleDictation shortcut; "" when unbound.
            let shortcut = if desktop_mic { commands::shortcut_text(&self.settings.bindings, graffitty_client_config::bindings::Action::ToggleDictation) } else { String::new() };
            props["mic_shortcut"] = json!(shortcut);
        }
        host.set_props(copy, props);
        let mut animated_text = false;
        if size.width > px(0.) && size.height > px(0.) {
            let status_scale = (index == 2).then(|| window.scale_factor());
            let mac_status = cfg!(target_os = "macos") && status_scale.is_some();
            let prefix = (mac_status && status_scale == Some(2.)).then(|| self.prefix_label());
            let family = (cfg!(target_os = "macos") && matches!(index, 0 | 1 | RESOURCE_MONITOR)).then_some(STRIP_FONT);
            if let Some(family) = family {
                el = el.font_family(family);
            }
            let mut measure = PanelMeasure { system: window.text_system(), prefix: prefix.as_deref(), status: mac_status, family };
            match host.frame(copy, (size.width.into(), size.height.into()), &mut measure) {
                Ok(mut frame) => {
                    animated_text = frame.animated_text;
                    frame.scale(zoom);
                    let scaled = |r: Rect| Rect { x: r.x * zoom, y: r.y * zoom, w: r.w * zoom, h: r.h * zoom };
                    if desktop_mic && let Some(hit) = frame.hits.iter().find(|hit| hit.key == "status-mic") {
                        let rect = scaled(hit.rect);
                        let measured = bounds.clone();
                        el = el.child(div().absolute()
                            .left(px(rect.x)).top(px(rect.y)).w(px(rect.w)).h(px(rect.h))
                            .on_mouse_down(MouseButton::Left, cx.listener(move |ui, e: &MouseDownEvent, win, cx| {
                                cx.stop_propagation();
                                let center = measured.get().origin + point(px(rect.x + rect.w / 2.), px(rect.y + rect.h / 2.));
                                ui.press_status_mic(e.position, center, win, cx);
                            })));
                    }
                    let keycap = frame.hits.iter().find(|hit| hit.key == "prefix/0/0").map(|hit| scaled(hit.rect));
                    let border = frame.hits.iter().find(|hit| hit.key == "prefix/0").map(|hit| scaled(hit.rect));
                    let paint_panel = |draw: &Draw, origin: Rect| {
                        #[cfg(target_os = "android")]
                        if index == 0 {
                            return agent_title(draw, origin, window, cx);
                        }
                        if compact && index < 2 && family.is_some() && window.scale_factor() == 2.
                            && let Draw::Rect { rect, color, radius } = draw
                            && radius[0] > 0. && *radius == [radius[0]; 4]
                        {
                            let tint = ink(*color);
                            let radius = radius[0];
                            let highlight = canvas(
                                |_, _, _| (),
                                move |bounds, _, win, _| {
                                    win.paint_layer(bounds, |win| dock::rounded_surface(
                                        bounds.origin, bounds.size.width.into(), bounds.size.height.into(),
                                        radius, 0., 1., |span, coverage| {
                                            let color = Rgba { a: tint.a * coverage, ..tint };
                                            win.paint_quad(fill(span, gpui::source_over_fill(color)));
                                        },
                                    ));
                                },
                            );
                            return Some(highlight.absolute()
                                .left(px(rect.x - origin.x)).top(px(rect.y - origin.y))
                                .w(px(rect.w)).h(px(rect.h)).into_any_element());
                        }
                        if let Draw::Border { rect, width, radius, color } = draw
                            && Some(*rect) == border && *width == [1.; 4] && *radius == [radius[0]; 4]
                        {
                            return Some(keycap_outline(*rect, origin, radius[0], *color));
                        }
                        if window.scale_factor() == 2.
                            && let Draw::Svg { rect, path, color, spin_ms: None, grayscale: false } = draw
                            && path == "os-macos.svg" && rect.w == rect.h
                        {
                            let icon = match rect.w {
                                14. if mac_status => PanelIcon::MacOs14,
                                16. if family.is_some() => PanelIcon::MacOs16,
                                _ => return None,
                            };
                            return Some(img(panel_icon(icon, *color, cx)).absolute()
                                .left(px(rect.x - origin.x)).top(px(rect.y - origin.y))
                                .w(px(rect.w)).h(px(rect.h)).into_any_element());
                        }
                        if let Draw::Text { rect, key, .. } = draw
                            && (family.is_some() || Some(*rect) == keycap || (mac_status && is_status_label(key)))
                        {
                            return panel_grid_text(draw, origin, window);
                        }
                        None
                    };
                    el = el.child(painted(
                        &mut frame.draws.into_iter(), Rect::default(), None,
                        if mac_status || family.is_some() || (cfg!(target_os = "android") && index == 0) { Some(&paint_panel) } else { None },
                        status_scale,
                        asset_root.as_deref(),
                        cx,
                    ));
                }
                Err(err) => el = el.child(err),
            }
        }
        mod_animation(window, host.needs_frame(copy) || animated_text || flinging);
        el = el.cursor(cursor);
        if let Some(tip) = hovered_tip {
            el = el.child(
                div()
                    .id(("script-panel-tip", tip_id(index, &tip)))
                    .absolute()
                    .inset_0()
                    .tooltip(move |_, cx| cx.new(|_| status::Hint(tip.clone())).into()),
            );
        }
        let measured = bounds.clone();
        let touch_bounds = bounds.clone();
        let touch_owner = cx.weak_entity();
        el = el.child(
            canvas(
                move |b, w, _| {
                    if measured.replace(b).size != b.size {
                        w.request_animation_frame();
                    }
                    w.insert_hitbox(b, HitboxBehavior::Normal)
                },
                move |_, hitbox, window, _| {
                    let owner = touch_owner.clone();
                    let bounds = touch_bounds.clone();
                    window.on_mouse_event(move |e: &TouchEvent, phase, window, cx| {
                        if phase != DispatchPhase::Capture {
                            return;
                        }
                        let over = e.phase == TouchPhase::Started && hitbox.is_hovered(window);
                        let claimed = owner
                            .update(cx, |ui, cx| ui.mod_touch(copy, e, over, zoom, &bounds, parent, window, cx))
                            .unwrap_or(false);
                        if claimed {
                            cx.stop_propagation();
                        }
                    });
                },
            )
            .absolute()
            .inset_0(),
        );
        let local = move |p: Point<Pixels>| {
            let p = p - bounds.get().origin;
            (f32::from(p.x) / zoom, f32::from(p.y) / zoom)
        };
        drop(panels);
        el = self.mod_mouse_handlers(el, copy, local.clone(), parent, cx)
            .on_hover(cx.listener(move |ui, on: &bool, w, cx| {
                if !on {
                    ui.mod_event(copy, PointerEvent::Leave, parent, w, cx);
                }
            }));
        el.on_scroll(cx.listener(move |ui, e: &ScrollEvent, w, cx| {
            if ui.mod_panels.get_mut().touches.get_mut(&copy).is_some_and(|t| !t.passes_recognizer(e.touch_phase)) {
                return;
            }
            let (x, y) = local(e.position);
            let (dx, dy) = mod_wheel(e);
            // Trackpad phases pull the list past its ends; the host's
            // clock times them.
            let now = ui.mod_panels.get_mut().began.elapsed().as_secs_f64();
            ui.mod_event(
                copy,
                PointerEvent::Wheel {
                    x,
                    y,
                    dx,
                    dy,
                    gesture: crate::scroll_bar::scroll_gesture(e.touch_phase, now),
                },
                parent,
                w,
                cx,
            );
        }))
    }
    /// ModView.gui_input touch handling: finger scrolling with elastic fling,
    /// brake-on-tap, and 500 ms hold-to-drag / hold-lift context menu.
    #[allow(clippy::too_many_arguments)]
    fn mod_touch(
        &mut self,
        copy: u64,
        e: &TouchEvent,
        over: bool,
        zoom: f32,
        bounds: &Cell<Bounds<Pixels>>,
        parent: Option<AnyWindowHandle>,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let local_pt = e.position - bounds.get().origin;
        let (x, y) = (f32::from(local_pt.x) / zoom, f32::from(local_pt.y) / zoom);
        let mut events: Vec<PointerEvent> = Vec::new();
        let claimed;
        let mut spawn_hold: Option<u64> = None;
        let mut request_frame = false;
        let mut press_changed = false;
        {
            let panels = self.mod_panels.get_mut();
            let now_secs = crate::touch::slide::touch_time().saturating_duration_since(panels.began).as_secs_f64();
            let now_ms = (now_secs * 1000.) as i64;
            let Panels { host, touches, .. } = panels;
            let Ok(host) = host.as_mut() else { return false };
            match e.phase {
                TouchPhase::Started => {
                    if !over {
                        return false;
                    }
                    let interactive = host.interactive_at(copy, x, y);
                    let touch = touches.entry(copy).or_default();
                    if touch.finger.is_some() {
                        return false;
                    }
                    let Some((braked, close)) = touch.land(interactive, e.braking, [x, y], now_secs) else {
                        return false;
                    };
                    events.extend(close);
                    touch.momentum.begin(now_ms);
                    touch.serial += 1;
                    let serial = touch.serial;
                    touch.finger = Some(ModFinger {
                        id: e.id,
                        scroll_origin: bounds.get().origin,
                        scroll_zoom: zoom,
                        start: [x, y],
                        last: [x, y],
                        serial,
                        dragged: false,
                        held: false,
                        braked,
                        wandered: false,
                    });
                    // The finger shows its press at once, as touch menus do;
                    // the tap itself waits for the lift or the hold.
                    if !braked {
                        press_changed |= host.press_feedback(copy, Some((x, y)));
                    }
                    spawn_hold = Some(serial);
                    claimed = true;
                }
                TouchPhase::Moved => {
                    let Some(touch) = touches.get_mut(&copy) else { return false };
                    let Some(finger) = touch.finger.as_mut().filter(|f| f.id == e.id) else {
                        return false;
                    };
                    let [x, y] = if finger.held { [x, y] } else { finger.scroll_point(e.position) };
                    let relative = [x - finger.last[0], y - finger.last[1]];
                    finger.last = [x, y];
                    claimed = true;
                    if finger.held {
                        events.push(finger.drag_to([x, y]));
                    } else {
                        touch.momentum.track(Vec2::new(relative[0], relative[1]), now_ms);
                        let travel = (x - finger.start[0]).hypot(y - finger.start[1]);
                        let began = !finger.dragged && travel > 8.;
                        finger.dragged = finger.dragged || began;
                        if began {
                            press_changed |= host.press_feedback(copy, None);
                        }
                        if finger.dragged {
                            let at = finger.start;
                            events.push(PointerEvent::Wheel {
                                x: at[0],
                                y: at[1],
                                dx: if began { at[0] - x } else { -relative[0] },
                                dy: if began { at[1] - y } else { -relative[1] },
                                gesture: mod_touch_phase(began, false, false, now_secs),
                            });
                        }
                    }
                }
                _ => {
                    let canceled = e.phase != TouchPhase::Ended;
                    let Some(touch) = touches.get_mut(&copy) else { return false };
                    let Some(finger) = touch.finger.take_if(|f| f.id == e.id) else {
                        return false;
                    };
                    claimed = true;
                    press_changed |= host.press_feedback(copy, None);
                    if finger.dragged && !finger.held && !canceled {
                        let [x, y] = finger.scroll_point(e.position);
                        let delta = Vec2::new(x - finger.last[0], y - finger.last[1]);
                        if delta != Vec2::ZERO {
                            touch.momentum.track(delta, now_ms);
                            events.push(PointerEvent::Wheel { x: finger.start[0], y: finger.start[1], dx: -delta.x, dy: -delta.y,
                                gesture: mod_touch_phase(false, false, false, now_secs) });
                        }
                        touch.momentum.release(now_ms);
                        touch.momentum_at = finger.start;
                        if touch.momentum.velocity() == Vec2::ZERO {
                            events.push(PointerEvent::Wheel {
                                x: finger.start[0],
                                y: finger.start[1],
                                dx: 0.,
                                dy: 0.,
                                gesture: mod_touch_phase(false, true, true, now_secs),
                            });
                        } else {
                            touch.flinging = true;
                            request_frame = true;
                        }
                    } else {
                        touch.momentum.stop();
                        if finger.dragged && !finger.held {
                            events.push(PointerEvent::Wheel {
                                x: finger.start[0],
                                y: finger.start[1],
                                dx: 0.,
                                dy: 0.,
                                gesture: mod_touch_phase(false, true, true, now_secs),
                            });
                        }
                    }
                    events.extend(finger.lift(canceled));
                }
            }
        }
        for event in events {
            self.mod_event(copy, event, parent, win, cx);
        }
        if press_changed {
            cx.notify();
            win.refresh();
        }
        if let Some(serial) = spawn_hold {
            cx.spawn_in(win, async move |ui, cx| {
                cx.background_executor().timer(MOD_HOLD).await;
                let _ = ui.update_in(cx, |ui, win, cx| {
                    ui.mod_touch_hold(copy, serial, parent, win, cx);
                });
            })
            .detach();
        }
        if request_frame {
            win.request_animation_frame();
        }
        claimed
    }

    /// Cancels an active mod-panel finger contact taken over by an outer drag
    /// (such as dragging the status bar past its slop).
    pub(super) fn cancel_mod_touch(&mut self, id: TouchId, win: &mut Window, cx: &mut Context<Self>) {
        let mut pending: Vec<(u64, PointerEvent)> = Vec::new();
        let mut press_changed = false;
        {
            let panels = self.mod_panels.get_mut();
            let now_secs = crate::touch::slide::touch_time().saturating_duration_since(panels.began).as_secs_f64();
            let Panels { host, touches, .. } = panels;
            for (&copy, touch) in touches.iter_mut() {
                let Some(finger) = touch.finger.take_if(|f| f.id == id) else {
                    continue;
                };
                if let Ok(host) = host.as_mut() {
                    press_changed |= host.press_feedback(copy, None);
                }
                touch.momentum.stop();
                if finger.dragged && !finger.held {
                    pending.push((
                        copy,
                        PointerEvent::Wheel {
                            x: finger.start[0],
                            y: finger.start[1],
                            dx: 0.,
                            dy: 0.,
                            gesture: mod_touch_phase(false, true, true, now_secs),
                        },
                    ));
                }
                if finger.held {
                    pending.push((copy, PointerEvent::Cancel { x: finger.last[0], y: finger.last[1] }));
                    pending.push((copy, PointerEvent::Leave));
                }
            }
        }
        for (copy, event) in pending {
            self.mod_event(copy, event, None, win, cx);
        }
        if press_changed {
            cx.notify();
            win.refresh();
        }
    }

    fn mod_touch_hold(
        &mut self,
        copy: u64,
        serial: u64,
        parent: Option<AnyWindowHandle>,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let events = {
            let panels = self.mod_panels.get_mut();
            let Some(touch) = panels.touches.get_mut(&copy) else { return };
            let Some(events) = touch.hold(serial) else { return };
            events
        };
        for event in events {
            self.mod_event(copy, event, parent, win, cx);
        }
    }

    fn mod_mouse_handlers<E: InteractiveElement + ParentElement>(
        &self, mut el: E, copy: u64, local: impl Fn(Point<Pixels>) -> (f32, f32) + Clone + 'static,
        parent: Option<AnyWindowHandle>, cx: &mut Context<Self>,
    ) -> E {
        let active = self.mod_panels.borrow().mouse_owner.clone();
        let mount = Rc::new(Cell::new(None));
        let mounted = mount.clone();
        let pointer = active.clone();
        let owner = cx.weak_entity();
        let locate = local.clone();
        let capture = canvas(move |_, win, cx| {
            let state = win.use_keyed_state(("mod-mouse", copy), cx, |win, cx| {
                let id = cx.entity_id();
                let lost = pointer.clone();
                let view = owner.clone();
                let activation = cx.observe_window_activation(win, move |_, win, cx| {
                    if !win.is_window_active() && lost.get() == Some(id) {
                        lost.set(None);
                        let _ = view.update(cx, |ui, cx| ui.cancel_mod_mouse(copy, cx));
                    }
                });
                let lost = pointer.clone();
                let view = owner.clone();
                cx.on_release(move |_: &mut gpui::Subscription, cx| {
                    if lost.get() == Some(id) {
                        lost.set(None);
                        let _ = view.update(cx, |ui, cx| ui.cancel_mod_mouse(copy, cx));
                    }
                }).detach();
                activation
            });
            mounted.set(Some(state.entity_id()));
            state.entity_id()
        }, {
            let pointer = active.clone();
            let owner = cx.weak_entity();
            move |_, id: EntityId, win, _| {
                let motion = owner.clone();
                let held = pointer.clone();
                let pos = locate.clone();
                win.on_mouse_event(move |e: &MouseMoveEvent, phase, win, cx| {
                    if phase != DispatchPhase::Capture || held.get() != Some(id) { return; }
                    let (x, y) = pos(e.position);
                    let event = match e.pressed_button {
                        Some(MouseButton::Left) => PointerEvent::Move { x, y },
                        Some(_) => return,
                        None => {
                            held.set(None);
                            PointerEvent::Cancel { x, y }
                        }
                    };
                    let _ = motion.update(cx, |ui, cx| ui.mod_event(copy, event, parent, win, cx));
                });
                let held = pointer.clone();
                let release = owner.clone();
                let pos = locate.clone();
                win.on_mouse_event(move |e: &MouseUpEvent, phase, win, cx| {
                    if phase != DispatchPhase::Capture || e.button != MouseButton::Left || held.get() != Some(id) { return; }
                    held.set(None);
                    let (x, y) = pos(e.position);
                    let _ = release.update(cx, |ui, cx| ui.mod_event(copy, PointerEvent::Up { x, y, button: Button::Left }, parent, win, cx));
                });
            }
        });
        let pos = local.clone();
        el = el.child(capture.absolute().size_0()).on_mouse_move(cx.listener(move |ui, e: &MouseMoveEvent, win, cx| {
            let (x, y) = pos(e.position);
            ui.mod_event(copy, PointerEvent::Move { x, y }, parent, win, cx);
        }));
        for (native, button) in [(MouseButton::Left, Button::Left), (MouseButton::Right, Button::Right), (MouseButton::Middle, Button::Middle)] {
            let down = local.clone();
            let up = local.clone();
            let pressed = active.clone();
            let mounted = mount.clone();
            el = el.on_mouse_down(native, cx.listener(move |ui, e: &MouseDownEvent, win, cx| {
                let (x, y) = down(e.position);
                // The platform's own count: 2 on the second press of a double click.
                let click_count = u32::try_from(e.click_count).unwrap_or(u32::MAX);
                let handled = ui.mod_event(copy, PointerEvent::Down { x, y, button, click_count }, parent, win, cx);
                if handled && button == Button::Left {
                    pressed.set(mounted.get());
                }
            })).on_mouse_up(native, cx.listener(move |ui, e: &MouseUpEvent, win, cx| {
                let (x, y) = up(e.position);
                ui.mod_event(copy, PointerEvent::Up { x, y, button }, parent, win, cx);
            }));
        }
        el
    }

    fn cancel_mod_mouse(&mut self, copy: u64, cx: &mut Context<Self>) {
        if let Ok(host) = &mut self.mod_panels.get_mut().host {
            host.pointer(copy, PointerEvent::Cancel { x: -1., y: -1. });
            cx.notify();
        }
    }

    fn mod_event(
        &mut self,
        copy: u64,
        event: PointerEvent,
        parent: Option<AnyWindowHandle>,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let moving_momentum = matches!(&event, PointerEvent::Wheel { dx, dy, gesture: Some(gesture), .. }
            if gesture.momentum && !gesture.began && !gesture.ended && (*dx != 0. || *dy != 0.));
        let is_wheel = matches!(event, PointerEvent::Wheel { .. });
        let is_leave = matches!(event, PointerEvent::Leave);
        let is_click = matches!(event, PointerEvent::Up { .. });
        let move_at = match event {
            PointerEvent::Move { x, y } => Some((x, y)),
            _ => None,
        };
        let (result, redraw, requests, chrome_changed) = {
            let panels = self.mod_panels.get_mut();
            let Panels { host, cursors, tooltips, .. } = panels;
            let host = host.as_mut().unwrap();
            // Idle windows may have gone seconds without a render tick. Start
            // click timers from release and dispatch overdue clicks before press.
            if matches!(event, PointerEvent::Down { button: Button::Left, .. } | PointerEvent::Up { button: Button::Left, .. }) {
                host.tick(panels.began.elapsed().as_secs_f64() * 1000.);
            }
            let result = host.pointer(copy, event);
            let next_cursor = if is_leave { graffitty_mods::Cursor::Arrow } else { result.cursor };
            let cursor_changed = cursors.insert(copy, next_cursor) != Some(next_cursor);
            let tip_changed = if let Some((x, y)) = move_at {
                let next = host.tooltip(copy, x, y).filter(|t| !t.is_empty());
                let prev = tooltips.get(&copy).cloned();
                if prev != next {
                    match next {
                        Some(tip) => { tooltips.insert(copy, tip); }
                        None => { tooltips.remove(&copy); }
                    }
                    true
                } else {
                    false
                }
            } else if is_leave || is_wheel || matches!(event, PointerEvent::Cancel { .. }) {
                tooltips.remove(&copy).is_some()
            } else {
                false
            };
            (result, host.needs_frame(copy), host.take_requests(), cursor_changed || tip_changed)
        };
        if moving_momentum && !result.scrolled {
            win.stop_touch_momentum();
        }
        if result.handled {
            cx.stop_propagation();
        }
        let clicked = result.handled && is_click;
        self.dispatch_mod_requests(requests, Some((copy, parent)), win, cx);
        self.schedule_mod_timer(cx);
        // A click in a desktop view can change what native overlay windows show.
        if clicked && !self.mod_panels.get_mut().overlays.is_window_copy(copy) {
            self.mod_panels.get_mut().overlays.mark_all_windows_dirty();
        }
        self.drain_retired_overlay_windows(cx);
        self.refresh_dirty_overlay_windows(cx);
        refresh_shared_readers(cx);
        if redraw || result.handled || chrome_changed {
            cx.notify();
            win.refresh();
        }
        result.handled
    }

    /// Runs a mod's requests.
    pub(super) fn dispatch_mod_requests(
        &mut self, requests: Vec<graffitty_mods::Request>, pointer: Option<(u64, Option<AnyWindowHandle>)>,
        win: &mut Window, cx: &mut Context<Self>,
    ) {
        let mut focus_parent = None;
        let mut focus_redirected = false;
        for req in requests {
            if let graffitty_mods::Request::Notify { spec, .. } = &req {
                if let Some(id) = cx.default_global::<notifications::History>().post_mod(spec) {
                    self.deliver_notice(id, cx);
                }
                continue;
            }
            let req = match req {
                graffitty_mods::Request::OpenOverlay { copy, id, spec } => {
                    self.open_overlay(copy, id, spec, win, cx);
                    continue;
                }
                graffitty_mods::Request::CloseOverlay { id, .. } => {
                    self.close_overlay(&id, cx);
                    continue;
                }
                req => req,
            };
            if let graffitty_mods::Request::Run { copy: source_copy, name, args } = req {
                let elsewhere = match name.as_str() {
                    "OpenServers" | "ConnectServer" => true,
                    "SelectSession" | "NewSession" | "RenameSession" | "SessionContextMenu" =>
                        args["server"].as_str().is_some_and(|server| server != self.session_group()),
                    "FocusPane" if args["host"].is_u64() && args["key"].is_string() =>
                        args["host"].as_u64() != Some(self.host_window.window_id().as_u64()),
                    "FocusPane" | "FocusAgent" => args["id"].as_str().is_some_and(|id| self.agent_elsewhere(id, cx)),
                    _ => false,
                };
                let result = self.session_action(&name, &args, win, cx).unwrap_or_else(|| match name.as_str() {
                    "FocusPane" if args["host"].is_u64() && args["key"].is_string() => {
                        self.focus_resource_pane(args["host"].as_u64().unwrap(), args["key"].as_str().unwrap(), cx)
                    }
                    "FocusAgent" | "FocusPane" => {
                        match args["id"].as_str() {
                            Some(id) => self.focus_agent_row(id, args["fit"] == true, cx),
                            None => Ok(()),
                        }
                    }
                    "TogglePrefix" => {
                        self.prefix_trigger = None;
                        self.prefix = !self.prefix;
                        Ok(())
                    }
                    "ToggleEffect" => self.toggle_effect(args["effect"].as_str().unwrap_or_default(), cx),
                    "PinAgent" => {
                        if let Some(id) = args["id"].as_str().filter(|id| agent_catalog::pin_key(id).is_some()) {
                            with_agents(|model| model.pin(id.into(), args["pinned"] == true));
                        }
                        Ok(())
                    }
                    "PaneHeaderAction" => {
                        // Route by copy identity, never by the focused pane.
                        let pane = self.mod_panels.get_mut().headers.iter()
                            .find_map(|(&pane, &header)| (header == source_copy).then_some(pane));
                        self.pane_header_action(pane, args["action"].as_str().unwrap_or_default(), cx)
                    }
                    "OpenServers" => self.show_servers(cx),
                    _ => self.mod_host_action(&name, &args, cx),
                });
                // A reveal another monitor window shows goes there now, so
                // this window never takes the focus first (r58 gap 2).
                let handed_off = matches!(name.as_str(), "FocusAgent" | "FocusPane")
                    && result.is_ok() && !elsewhere && self.route_mod_focus(cx).leaves_invoker();
                // Focus requests without a pointer event still activate their owner.
                if name == "FocusAgent" && pointer.is_none() && invoker_keeps_focus(result.is_ok(), elsewhere, handed_off) {
                    win.activate_window();
                    focus_parent = Some(None);
                }
                focus_redirected |= result.is_ok() && (elsewhere || handed_off);
                if let Some((_, parent)) = pointer.filter(|(id, _)| *id == source_copy)
                    && self.mod_panels.borrow().overlays.run_focuses_desktop(source_copy, &name)
                {
                    focus_parent = Some(parent);
                }
                self.result(result, cx);
            }
        }
        if let Some(parent) = focus_parent && !focus_redirected {
            dock::focus_owner(&self.focus, parent, win, cx);
        }
    }

    pub(super) fn tick_mods(&mut self) -> bool {
        let panels = self.mod_panels.get_mut();
        let now = panels.began.elapsed().as_secs_f64() * 1000.;
        panels.host.as_mut().is_ok_and(|host| host.tick(now))
    }

    fn schedule_mod_timer(&mut self, cx: &mut Context<Self>) {
        let panels = self.mod_panels.get_mut();
        let deadline = panels.host.as_ref().ok().and_then(Mods::next_timer_deadline)
            .and_then(|ms| std::time::Duration::try_from_secs_f64(ms / 1000.).ok())
            .and_then(|after| panels.began.checked_add(after));
        if panels.timer_wake.as_ref().map(|(when, _)| *when) == deadline { return; }
        let window = self.host_window;
        panels.timer_wake = deadline.map(|when| (when, cx.spawn(async move |owner, cx| {
            cx.background_executor().timer(when.saturating_duration_since(Instant::now())).await;
            let _ = window.update(cx, |_, win, cx| owner.update(cx, |ui, cx| {
                ui.mod_panels.get_mut().timer_wake.take();
                let redraw = ui.tick_mods();
                ui.finish_mod_frame(win, cx);
                if redraw { cx.notify(); }
            }));
        })));
    }

    pub(super) fn finish_mod_frame(&mut self, win: &Window, cx: &mut Context<Self>) {
        self.route_mod_focus(cx);
        self.schedule_mod_timer(cx);
        self.drain_retired_overlay_windows(cx);
        self.sync_overlay_windows(cx);
        refresh_shared_readers(cx);
        let Ok(host) = &mut self.mod_panels.get_mut().host else { return };
        let requests = host.take_requests();
        if requests.is_empty() { return; }
        let owner = cx.weak_entity();
        win.defer(cx, move |win, cx| {
            let _ = owner.update(cx, |ui, cx| {
                ui.dispatch_mod_requests(requests, None, win, cx);
                cx.notify();
            });
        });
    }
    /// Agents.step: the focus moves one row along the whole Agents list
    /// (every server's window), wrapping; with no focused row it starts at
    /// the first row, or the last when stepping back.
    pub(super) fn step_agent(&mut self, forward: bool, cx: &mut Context<Self>) -> Result<()> {
        let rows = {
            let sources = agent_sources(self, cx);
            with_agents(|model| agent_rows(model, &sources))
        };
        match agent_step(&rows, forward) {
            Some(id) => self.focus_agent_row(&id, false, cx),
            None => Ok(()),
        }
    }

    fn focus_agent_row(&mut self, id: &str, fit: bool, cx: &mut Context<Self>) -> Result<()> {
        let Some((group, epoch, address)) = agent_catalog::split(id) else {
            return self.focus_agent(id, fit);
        };
        let Some(target) = self.agent_destination(id, cx) else { return Ok(()) };
        if std::ptr::eq(target, self) {
            return self.focus_agent(address, fit);
        }
        let (group, epoch, address) = (group.to_owned(), epoch.to_owned(), address.to_owned());
        if target.background_server {
            if let Some(desktop) = crate::background_servers::find(&group, cx)
                && std::ptr::eq(desktop.read(cx), target)
            {
                cx.defer(move |cx| crate::background_servers::present(desktop, move |ui, _, _| {
                    if ui.attention.epoch() == epoch && ui.session_group() == group {
                        ui.focus_agent(&address, fit)?;
                    }
                    Ok(())
                }, cx));
            }
            return Ok(());
        }
        let Some(handle) = target.host_window.downcast::<Desktop>() else { return Ok(()) };
        let (target_owner, target_generation) = (target.strip_owner, target.connection_generation);
        let arrive = self.hand_over();
        cx.defer(move |cx| {
            let _ = handle.update(cx, |ui, window, cx| {
                if ui.attention.epoch() != epoch || ui.messages.server_lost() || !elsewhere_handoff_still_valid(
                    target_owner,
                    ui.strip_owner,
                    target_generation,
                    ui.connection_generation,
                    &group,
                    ui.session_group(),
                ) {
                    return;
                }
                arrive(ui, window, cx);
                let result = ui.focus_agent(&address, fit);
                // Its tab may show on another monitor of that server's group:
                // only the window that reveals it is activated.
                if !ui.route_mod_focus(cx).leaves_invoker() {
                    take_window_focus(ui, window, cx);
                }
                ui.result(result, cx);
                cx.notify();
            });
        });
        Ok(())
    }

    fn focus_agent(&mut self, address: &str, fit: bool) -> Result<()> {
        let Some((ws, key)) = address.rsplit_once('/') else { return Ok(()) };
        let Some(id) = pane_id::parse(key) else { return Ok(()) };
        // A second press can arrive before the first switch has a topology.
        if fit && self.mod_focus.as_mut().is_some_and(|p| p.upgrade_double_click(ws, id)) {
            return self.apply_mod_focus();
        }
        let switched_session = ws != self.workspace;
        let instant = focus_is_instant(
            ws,
            &self.workspace,
            self.workspace_topology_ready,
            self.mod_focus.as_ref(),
        );
        if switched_session {
            if let Err(error) = self.request(json!({"type":"session_switch","name":ws})) {
                self.mod_focus = None;
                self.messages.warn(format!("{}: {ws}", self.label("Could not switch session")));
                return Err(error);
            }
        }
        self.mod_focus = Some(PendingFocus::new(ws, id, fit).with_instant(instant));
        self.apply_mod_focus()
    }

    pub(super) fn apply_mod_focus(&mut self) -> Result<()> {
        let Some(target) = self.mod_focus.as_ref() else { return Ok(()) };
        if target.expired() {
            self.mod_focus = None;
            return Ok(());
        }
        if pending_focus_ready(target, &self.workspace, self.workspace_topology_ready)
            && let Some(tab) = self.tab_of(&pane_id::address(target.pane))
        {
            // Another monitor window shows the tab: route it there. During a
            // group session switch the slots are not final: route waits.
            if self.monitor.as_ref().is_some_and(|m| m.switching())
                || self.monitor_slot_of(tab).is_some_and(|slot| self.monitor.as_ref().is_some_and(|m| m.slot != slot))
            {
                if let Some(target) = self.mod_focus.as_mut() {
                    target.route = true;
                }
                return Ok(());
            }
            let (id, fit, instant) = (target.pane, target.fit, target.instant);
            self.mod_focus = None;
            // Agents._reveal: the same reveal as prefix navigation, which
            // also tells the server the focused pane.
            let settled_here = self.tab == Some(tab) && self.painted_tab.is_some_and(|(painted, _)| painted == tab)
                && self.fit_motion.is_none() && !self.fit_requested && self.glide.is_none();
            self.reveal(id)?;
            if fit && self.pane == Some(id) {
                // The normal reveal would reframe the pane on the next draw.
                self.pending_reveal = None;
                self.view_state.clear_instant_reveal();
                // Explicit fit supersedes any unapplied saved camera for this tab so
                // `restore_saved_view` cannot overwrite `FrameMode::Pane(id)`.
                self.view_state.discard_saved_view(tab);
                if agent_needs_fit_command(id, self.framing, self.navigation, settled_here) {
                    self.fit_to_pane(id)?;
                    // Selecting an agent must never turn a fresh fit into the
                    // overview fallback when the pane happens to fill Main.
                    self.fit_fallback = None;
                }
            } else if instant
                && self.pending_reveal == Some(id)
                && let Some(active_tab) = self.tab
            {
                self.view_state.mark_instant_reveal(
                    self.connection_generation,
                    &self.workspace,
                    active_tab,
                    id,
                );
            }
        }
        Ok(())
    }
}

impl Desktop {
    /// Tab that `mod_focus` will immediately reveal in this window on topology arrival.
    pub(super) fn pending_mod_focus_tab(&self) -> Option<u64> {
        let visible = self.visible_tabs();
        pending_focus_arrival_tab(
            self.mod_focus.as_ref(),
            &self.workspace,
            self.workspace_topology_ready,
            |pane| {
                let tab = self.tab_of(&pane_id::address(pane))?;
                (self.state.tabs.contains_key(&tab) && visible.contains(&tab)).then_some(tab)
            },
            self.monitor.as_ref().is_some_and(|m| m.switching()),
            |tab| self.monitor_slot_of(tab),
            self.monitor.as_ref().map(|m| m.slot),
        )
    }

    /// The Multi-Monitor slot that shows `tab`, while in a group.
    fn monitor_slot_of(&self, tab: u64) -> Option<usize> {
        self.monitor.as_ref()?;
        Some(self.state.subtabs.as_ref()?.address(tab)?.1)
    }

    /// Agents._monitor_target: a focus whose tab shows in another monitor
    /// window selects its family everywhere, then that window reveals and
    /// takes focus. A slot no window shows moves to this window first.
    /// While the group switches sessions, or the target window shows
    /// another session, the next workspace update resumes the reveal.
    pub(super) fn route_mod_focus(&mut self, cx: &mut Context<Self>) -> Routed {
        if !self.mod_focus.as_ref().is_some_and(|f| f.route) {
            return Routed::Stayed;
        }
        let Some(mut focus) = self.mod_focus.take() else { return Routed::Stayed };
        if focus.expired() {
            return Routed::Dropped;
        }
        if !pending_focus_ready(&focus, &self.workspace, self.workspace_topology_ready) {
            focus.hold();
            self.mod_focus = Some(focus);
            return Routed::Held;
        }
        focus.route = false;
        let tab = self.tab_of(&pane_id::address(focus.pane));
        let (Some(tab), Some(member)) = (tab, self.monitor.clone()) else { return Routed::Stayed };
        let handles = member.handles();
        let slots: Vec<_> = handles
            .iter()
            // This window is being updated: it cannot read itself.
            .map(|h| if h.window_id() == self.host_window.window_id() {
                Some(member.slot)
            } else {
                h.try_read(cx).and_then(|ui| Some(ui.monitor.as_ref()?.slot))
            })
            .collect();
        let route = monitor_route(self.monitor_slot_of(tab), Some(member.slot), &slots);
        let target_ready = handoff(route).map(|index| {
            handles[index].try_read(cx).is_some_and(|ui| ui.workspace == focus.workspace && ui.workspace_topology_ready)
        });
        match reveal_wait(member.switching(), target_ready, focus.expired()) {
            RevealWait::Go => {}
            RevealWait::Drop => return Routed::Dropped,
            RevealWait::Hold => {
                // No notify and no timer: a held focus waits for a group
                // window's workspace update, never redrawing every frame.
                focus.hold();
                self.mod_focus = Some(focus);
                return Routed::Held;
            }
        }
        let held = focus.held;
        let mut applied_local = false;
        match route {
            MonitorRoute::Window(index) => {
                member.sync_family_for_tab(tab, self, cx);
                let target = handles[index];
                let target_identity = target
                    .try_read(cx)
                    .map(|ui| (ui.strip_owner, ui.connection_generation));
                cx.defer(move |cx| {
                    let _ = target.update(cx, |ui, window, cx| {
                        if focus.expired()
                            || !handoff_still_valid(
                                target_identity,
                                ui.strip_owner,
                                ui.connection_generation,
                                &focus.workspace,
                                &ui.workspace,
                                ui.workspace_topology_ready,
                            )
                        {
                            return;
                        }
                        // Typing goes to the revealed terminal, not to the
                        // panel that last had this window's focus (r58 gap 1).
                        take_window_focus(ui, window, cx);
                        ui.mod_focus = Some(focus);
                        let result = ui.apply_mod_focus();
                        ui.result(result, cx);
                        cx.notify();
                    });
                });
            }
            MonitorRoute::TakeSlot => {
                if let Some(slot) = self.monitor_slot_of(tab) {
                    self.choose_subtab_slot(tab, slot, cx);
                }
                // Here now, or never: a slot that stays elsewhere is not retried.
                if self.monitor_slot_of(tab) == self.monitor.as_ref().map(|m| m.slot) {
                    self.mod_focus = Some(focus);
                    let result = self.apply_mod_focus();
                    applied_local = result.is_ok();
                    self.result(result, cx);
                }
            }
            MonitorRoute::Here => {
                self.mod_focus = Some(focus);
                let result = self.apply_mod_focus();
                applied_local = result.is_ok();
                self.result(result, cx);
            }
        }
        // A click whose route waited left this window unfocused.
        if held_focus_should_activate(held, applied_local, self.mod_focus.as_ref()) {
            self.focus_window_later(cx);
        }
        cx.notify();
        handoff(route).map_or(Routed::Stayed, Routed::HandedOff)
    }

    /// The workspace update path's `apply_mod_focus`. A held focus revealed
    /// here takes this window's focus, and peers holding one re-route: this
    /// window's session view may be what they waited for. Their redraw comes
    /// after this poll's `poll_monitor`, which ends a group's switch.
    pub(super) fn resume_mod_focus(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let held = self.mod_focus.as_ref().is_some_and(|f| f.held && !f.expired());
        let result = self.apply_mod_focus();
        if held_focus_should_activate(held, result.is_ok(), self.mod_focus.as_ref()) {
            self.focus_window_later(cx);
        }
        if let Some(member) = self.monitor.as_ref() {
            let me = self.host_window.window_id();
            let peers: Vec<_> = member.handles().into_iter().filter(|h| h.window_id() != me).collect();
            cx.defer(move |cx| {
                for peer in peers {
                    let _ = peer.update(cx, |ui, _, cx| {
                        if ui.mod_focus.as_ref().is_some_and(|f| f.held && f.route) {
                            cx.notify();
                        }
                    });
                }
            });
        }
        result
    }

    /// Activates this window and focuses its terminal after the current update.
    fn focus_window_later(&self, cx: &mut Context<Self>) {
        let (window, owner) = (self.host_window, cx.weak_entity());
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, win, cx| owner.update(cx, |ui, cx| take_window_focus(ui, win, cx)));
        });
    }
}

/// The window that reveals an agent becomes the key window and gives its
/// terminal the keyboard focus, as `dock::focus_owner` does for this one.
pub(super) fn take_window_focus(ui: &Desktop, window: &mut Window, cx: &mut Context<Desktop>) {
    window.activate_window();
    ui.focus.focus(window, cx);
}

/// The monitor window a route hands the reveal and focus to.
fn handoff(route: MonitorRoute) -> Option<usize> {
    match route {
        MonitorRoute::Window(index) => Some(index),
        MonitorRoute::Here | MonitorRoute::TakeSlot => None,
    }
}

/// The invoking window activates and takes the focus only when the reveal
/// stays with it: not for another server's window or another monitor's.
fn invoker_keeps_focus(succeeded: bool, elsewhere: bool, handed_off: bool) -> bool {
    succeeded && !elsewhere && !handed_off
}

impl Desktop {
    pub(super) fn strip_masks(
        &self,
        strips: &[(String, graffitty_mods::Frame, [f32; 4], f32)],
    ) -> Vec<framing::StripMask> {
        strips
            .iter()
            .filter_map(|(_, frame, bounds, alpha)| {
                if *alpha <= 0. {
                    return None;
                }
                let Draw::Rect {
                    rect,
                    color,
                    radius,
                } = frame.draws.first()?
                else {
                    return None;
                };
                if rect.x != 0.
                    || rect.y != 0.
                    || rect.w != bounds[2]
                    || rect.h != bounds[3]
                    || !radius.iter().all(|r| *r == radius[0] && *r > 0.)
                {
                    return None;
                }
                Some(framing::StripMask {
                    bounds: *bounds,
                    snapped: [bounds[0], bounds[1]],
                    radius: radius[0],
                    opacity: color.a * alpha,
                })
            })
            .collect()
    }

    /// Discards an interrupted fit's strip motion without committing its
    /// unreached destination placements (WorkspaceView._cancel_inspection).
    pub(super) fn cancel_strip_motion(&self) {
        self.mod_panels.borrow_mut().strip_motion = None;
    }

    /// Commits a completed fit's destination strip placements
    /// (WorkspaceView._finish_inspection).
    pub(super) fn finish_strip_motion(&self) {
        let mut panels = self.mod_panels.borrow_mut();
        if let Some(done) = panels.strip_motion.take()
            && done.tab == self.tab
        {
            panels.placements = done.end_placements;
        }
    }

    /// Pointer areas over the custom mods in `key`'s strip. What a mod does not
    /// handle reaches the strip beneath, which moves its pane.
    fn strip_inputs(&self, key: &str, scale: f32, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(pane) = pane_id::parse(key) else { return Vec::new() };
        let areas: Vec<_> = {
            let panels = self.mod_panels.borrow();
            let Some(strip) = panels.strip_frames.get(&pane) else { return Vec::new() };
            strip.inputs.iter().map(|&(copy, top, height)| {
                (copy, top, height, panels.cursors.get(&copy).copied().filter(|c| *c != graffitty_mods::Cursor::Arrow))
            }).collect()
        };
        areas.into_iter().map(|(copy, top, height, cursor)| {
            let origin: Rc<Cell<Point<Pixels>>> = Default::default();
            let measured = origin.clone();
            let surface = self.flat_surface.clone();
            let local = move |p| header_pointer(surface.get(), p, origin.get(), scale);
            let area = div()
                .id(("pane-strip-input", copy))
                .absolute().left_0().right_0()
                .top(px(top * scale)).h(px(height * scale))
                .when_some(cursor, |d, cursor| d.cursor(mod_cursor_style(cursor)))
                // A press the mod handles stops there, so select the pane first.
                .capture_any_mouse_down(cx.listener(move |ui, e: &MouseDownEvent, win, cx| {
                    if e.button == MouseButton::Left {
                        ui.click_pane(pane, cx);
                        ui.focus.focus(win, cx);
                        cx.notify();
                    }
                }))
                .child(canvas(move |b, _, _| measured.set(b.origin), |_, _, _, _| {}).absolute().inset_0());
            self.mod_mouse_handlers(area, copy, local.clone(), None, cx)
                .on_hover(cx.listener(move |ui, inside: &bool, win, cx| {
                    if !inside {
                        ui.mod_event(copy, PointerEvent::Leave, None, win, cx);
                    }
                }))
                .on_scroll(cx.listener(move |ui, e: &ScrollEvent, win, cx| {
                    let (x, y) = local(e.position);
                    let now = ui.mod_panels.get_mut().began.elapsed().as_secs_f64();
                    let (dx, dy) = mod_wheel(e);
                    let gesture = crate::scroll_bar::scroll_gesture(e.touch_phase, now);
                    ui.mod_event(copy, PointerEvent::Wheel { x, y, dx, dy, gesture }, None, win, cx);
                }))
                .into_any_element()
        }).collect()
    }

    pub(super) fn pane_strips(
        &self,
        win: &Window,
        area: [f32; 4],
        projection: (f32, f32, f32),
        strips: Vec<(String, graffitty_mods::Frame, [f32; 4], f32)>,
        cx: &mut Context<Self>,
    ) -> Div {
        let fade = self.mod_panels.borrow().strip_fade.get();
        self.pane_strips_layer(win, area, projection, &self.pane_rects, strips, fade, true, self.background_depth(), |key| self.covered_tile(key), cx)
    }

    pub(super) fn pane_strips_layer(
        &self,
        win: &Window,
        area: [f32; 4],
        (scale, ox, oy): (f32, f32, f32),
        rects: &BTreeMap<String, [f32; 4]>,
        strips: Vec<(String, graffitty_mods::Frame, [f32; 4], f32)>,
        fade: f32,
        interactive: bool,
        depth: f32,
        covered: impl Fn(&str) -> bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let mut background = Vec::new();
        let mut sheets = Vec::new();
        let mut layer = div().absolute().inset_0().when(fade < 1., |d| d.opacity(fade));
        let sheet_origin = [ox - area[0] * scale, oy + self.tab_bar_height() - area[1] * scale];
        let mut workspace = strip_label::Workspace::new(win, scale, sheet_origin, self.tab_bar_height());
        workspace.navigating = self.camera_motion.active();
        let mut animated = false;
        for (key, frame, [x, y, w, h], alpha) in strips {
            if alpha <= 0. {
                continue;
            }
            let blocked = covered(&key);
            // A moved Expand's sheets keep the depth of their own pane.
            let own_depth = pane_id::parse(&key).and_then(|id| self.expansion.sheet_depth(id));
            let interactive = interactive && !blocked;
            animated |= frame.animated_text;
            if !rects.contains_key(&key) { continue; }
            #[cfg(feature = "e2e")]
            let pane = rects[&key];
            #[cfg(feature = "e2e")]
            self.mod_panels.borrow().drawn_strips.borrow_mut().push((key.clone(), [x, y, w, h],
                [ox + (pane[0] - area[0]) * scale, oy + (pane[1] - area[1]) * scale, pane[2] * scale, pane[3] * scale]));
            let draw_scale = (w / frame.size.0.max(1.)).min(h / frame.size.1.max(1.)).max(0.01);
            let scaled = (draw_scale - 1.).abs() > 1e-3;
            let strip_tips: Vec<(usize, Rect, String)> = if interactive && !self.touch.enabled {
                frame
                    .hits
                    .iter()
                    .enumerate()
                    .filter_map(|(i, hit)| {
                        let tip = hit.tooltip.as_deref().filter(|t| !t.is_empty())?;
                        (!hit.rect.is_empty()).then(|| (i, hit.rect, tip.to_owned()))
                    })
                    .collect()
            } else {
                Vec::new()
            };
            let mut draws = frame
                .draws
                .into_iter()
                .map(|d| if scaled { scale_draw(d, draw_scale) } else { d })
                .peekable();
            let content = div().absolute().inset_0();
            let grid = cfg!(target_os = "macos");
            let icon_density = strip_icon_density(win.scale_factor(), draw_scale);
            let filtered_draw = |draw: &Draw, origin: Rect| {
                let card = [x, y + self.tab_bar_height()];
                if let Draw::Svg { rect, path, color, spin_ms: None, grayscale } = draw
                    && let Some(icon) = svg_icon_in(path, None, *color,
                        [rect.w / draw_scale, rect.h / draw_scale], icon_density, *grayscale, cx)
                {
                    if !grid {
                        // painted()'s own slot, only rasterized for this display and zoom.
                        return Some(div().absolute()
                            .left(px(rect.x - origin.x)).top(px(rect.y - origin.y))
                            .w(px(rect.w)).h(px(rect.h))
                            .child(img(icon).size_full()).into_any_element());
                    }
                    let bounds = Bounds::new(point(px(card[0] + rect.x), px(card[1] + rect.y)), size(px(rect.w), px(rect.h)));
                    return Some(canvas(|_, _, _| (), move |_, _, win, _| {
                        let _ = win.paint_transformed_image(bounds, bounds, icon);
                    }).absolute().size_full().into_any_element());
                }
                if !grid { return None; }
                if let Draw::Rect { rect, color, radius } = draw
                    && radius.iter().all(|r| *r == radius[0])
                {
                    let bounds = Bounds::new(point(px(card[0] + rect.x), px(card[1] + rect.y)), size(px(rect.w), px(rect.h)));
                    let (radius, tint) = (radius[0], ink(*color));
                    return Some(canvas(|_, _, _| (), move |_, _, win, _| {
                        win.paint_transformed_quad(fill(bounds, tint).corner_radii(px(radius)));
                    }).absolute().size_full().into_any_element());
                }
                if let Draw::Text { rect, text, font, color, align: graffitty_mods::TextAlign::Left,
                    nowrap: true, truncate: false, frames: None, highlight: None, .. } = draw
                    && !text.contains('\n')
                {
                    let native = ((font.size / draw_scale) * 64.).round() / 64.;
                    return moving_labels::text(win, card, *rect, text.clone().into(), native,
                        font.weight, *color, draw_scale, false);
                }
                if scaled { return None; }
                if let Draw::Svg { rect, .. } = draw
                    && frame.hits.iter().any(|hit| hit.rect == *rect && matches!(hit.key.as_str(), "cpu-icon" | "memory-icon"))
                {
                    // During motion, painted() already draws these from the SVG atlas.
                    if workspace.navigating { return None; }
                    return workspace.metric_icon(cx, card, draw);
                }
                let Draw::Text { rect, .. } = draw else { return None };
                let hit = frame.hits.iter().find(|hit| hit.rect == *rect
                    && matches!(hit.key.as_str(), "label" | "cpu" | "memory"))?;
                workspace.label(win, [x, y + self.tab_bar_height()], draw, hit.rect)
            };
            // Strip icons always take the display density; the grid also paints the rest.
            let filtered_draw: Option<&dyn Fn(&Draw, Rect) -> Option<AnyElement>> = Some(&filtered_draw);
            let mut strip = div()
                .when(interactive, |d| d.cursor_move())
                .when(alpha < 1., |d| d.opacity(alpha))
                .font_family(STRIP_FONT)
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(w))
                .h(px(h))
                .child(content.child(painted(
                    &mut draws,
                    Rect::default(),
                    Some(win.text_system()),
                    filtered_draw,
                    None,
                    None,
                    cx,
                )));
            for (hit_idx, rect, tip) in strip_tips {
                strip = strip.child(
                    div()
                        .id(SharedString::from(format!("pane-strip-tip-{key}-{hit_idx}")))
                        .absolute()
                        .left(px(rect.x * draw_scale))
                        .top(px(rect.y * draw_scale))
                        .w(px(rect.w * draw_scale))
                        .h(px(rect.h * draw_scale))
                        .tooltip(move |_, cx| cx.new(|_| status::Hint(tip.clone())).into()),
                );
            }
            if interactive {
                strip = strip.children(self.strip_inputs(&key, draw_scale, cx));
            }
            let card = if interactive {
                self.geometry_handle(strip, pane_drag::Handle::Position(key), scale, cx).into_any_element()
            } else {
                strip.into_any_element()
            };
            if let Some(own) = own_depth {
                sheets.push((own, card));
            } else if blocked {
                background.push(card);
            } else {
                layer = layer.child(card);
            }
        }
        mod_animation(win, animated);
        if background.is_empty() && sheets.is_empty() {
            return layer;
        }
        // Filter the covered badges together, keeping the active badge sharp.
        let filter = |depth: f32, cards: Vec<AnyElement>| {
            let cards = super::session_transition::covered_tiles(
                super::session_transition::ArrivalZoom {
                    ratio: 1.,
                    opacity: 1. - 0.36 * depth,
                    center: Some([0., 0.]),
                    blur: 0.55 * depth,
                },
                None,
                [0.; 4], // No foreground pane tint over the status cards.
                div().absolute().inset_0().children(cards),
            );
            div().absolute().inset_0().opacity(fade).child(cards)
        };
        let mut result = div().absolute().inset_0();
        if !background.is_empty() {
            result = result.child(filter(depth, background));
        }
        for (own, card) in sheets {
            result = result.child(filter(own, vec![card]));
        }
        result.child(layer)
    }
    /// Script-drawn buttons by name, for test scripts: each pane header's and
    /// each panel's, in that surface's own layout units.
    #[cfg(all(any(target_os = "macos", target_os = "ios", target_os = "android", windows), feature = "e2e"))]
    pub(super) fn test_hits(&self) -> Value {
        let panels = self.mod_panels.borrow();
        let Ok(host) = panels.host.as_ref() else { return Value::Null };
        let list = |copy: u64| -> Vec<Value> {
            host.hits(copy).into_iter().map(|hit| json!([hit.key, [hit.rect.x, hit.rect.y, hit.rect.w, hit.rect.h]])).collect()
        };
        let tips = |copy: u64| -> serde_json::Map<String, Value> {
            host.hits(copy).into_iter().filter_map(|hit| Some((hit.key.to_string(), json!(hit.tooltip.as_ref()?)))).collect()
        };
        let headers: serde_json::Map<_, _> = panels.headers.iter().map(|(pane, &copy)| (format!("pane-header-{pane}"), json!(list(copy)))).collect();
        let bodies: serde_json::Map<_, _> = panels.copies.iter().enumerate()
            .filter_map(|(i, copy)| Some((format!("script-panel-{i}"), json!({
                "name": panels.names.get(i), "zoom": panels.zooms.get(i).map_or(1., Cell::get), "hits": list(*copy.as_ref().ok()?), "tips": tips(*copy.as_ref().ok()?),
            })))).collect();
        json!({ "headers": headers, "panels": bodies })
    }

    // Retire header copies once per desktop frame, including an empty tab.
    // Each copy may still be visible in an outgoing session or tab flight.
    pub(super) fn prune_pane_headers(&self) {
        let spec = self.settings.mods.get("pane-header").filter(|s| s.enabled != Some(false));
        let mut panels = self.mod_panels.borrow_mut();
        let mut retired = Vec::new();
        let Panels { headers, titles, .. } = &mut *panels;
        for copies in [headers, titles] {
            copies.retain(|pane, copy| {
                let keep = spec.is_some() && self.drawn_pane(*pane);
                if !keep { retired.push(*copy); }
                keep
            });
        }
        for copy in retired {
            panels.retire_copy(copy);
        }
    }

    pub(super) fn prepare_title_only_header(&self, id: u64) -> Option<()> {
        let mut panels = self.mod_panels.borrow_mut();
        let Panels { host, headers, cursors, tooltips, .. } = &mut *panels;
        let host = host.as_mut().ok()?;
        if let Some(&copy) = headers.get(&id) {
            pane_header::reset_header_input(host, copy, cursors, tooltips);
        }
        Some(())
    }

    /// Lay out one pane's header with the pane-header mod, in header units.
    pub(super) fn pane_header_frame(&self, id: u64, props: Value, width: f32, win: &Window) -> Option<pane_header::HeaderLayout> {
        let spec = self.settings.mods.get("pane-header").filter(|s| s.enabled != Some(false))?;
        let mut panels = self.mod_panels.borrow_mut();
        let Panels { host, headers, reports, .. } = &mut *panels;
        let host = host.as_mut().ok()?;
        let copy = pane_header_copy(host, headers, id, spec, props, reports)?;
        let frame = host.frame(copy, (width.max(1.), pane_header::HEIGHT), &mut Measure(win.text_system(), Some(STRIP_FONT))).ok()?;
        if frame.animated_text || host.needs_frame(copy) {
            win.request_animation_frame();
        }
        let title = frame.hits.iter().find(|hit| hit.key == "title").map(|hit| hit.rect);
        Some(pane_header::HeaderLayout { title, interactive: Some((copy, frame)) })
    }

    /// Whether the user's own mod replaces the bundled pane header.
    fn custom_pane_header(&self) -> bool {
        self.settings.mods.get("pane-header")
            .is_some_and(|s| s.enabled != Some(false) && is_custom_row_mod("pane-header", s.entry.as_deref()))
    }

    /// Live data for a custom pane header, once before the panes lay out.
    pub(super) fn publish_pane_header_streams(&self, win: &Window, cx: &App) {
        if self.custom_pane_header() {
            let streams = self.custom_window_streams(cx);
            if let Ok(host) = &mut self.mod_panels.borrow_mut().host {
                self.publish_custom_streams(host, win.is_window_active(), streams);
            }
        }
    }

    /// The title a custom pane-header mod draws for `part: "title"`, `width`
    /// header units wide. A mod that draws nothing keeps the app's own title.
    pub(super) fn custom_pane_title(&self, id: u64, text: &str, width: f32, scale: f32, win: &Window, cx: &App) -> Option<AnyElement> {
        if !self.custom_pane_header() { return None; }
        let spec = self.settings.mods.get("pane-header")?;
        let size = (width.max(1.), pane_header::TITLE_HEIGHT);
        let props = json!({"part": "title", "text": text, "width": size.0, "font_size": 20, "color": "#ffffff"});
        let frame = {
            let mut panels = self.mod_panels.borrow_mut();
            let Panels { host, titles, reports, .. } = &mut *panels;
            let host = host.as_mut().ok()?;
            let copy = pane_header_copy(host, titles, id, spec, props, reports)?;
            let frame = host.frame(copy, size, &mut Measure(win.text_system(), Some(STRIP_FONT))).ok()?;
            if frame.animated_text || host.needs_frame(copy) {
                win.request_animation_frame();
            }
            frame
        };
        if frame.draws.is_empty() { return None; }
        let root = mod_asset_root(spec.entry.as_deref());
        let mut draws = frame.draws.into_iter().map(|draw| scale_draw(draw, scale));
        Some(div().absolute().w(px(size.0 * scale)).h(px(size.1 * scale)).overflow_hidden().font_family(STRIP_FONT)
            .child(painted(&mut draws, Rect::default(), None, None, None, root.as_deref(), cx))
            .into_any_element())
    }

    /// Paint a header frame at `scale` and route pointer input to its copy.
    pub(super) fn pane_header_element(&self, copy: u64, frame: graffitty_mods::Frame, scale: f32, cx: &mut Context<Self>) -> Div {
        let header_root = self
            .settings
            .mods
            .get("pane-header")
            .and_then(|s| mod_asset_root(s.entry.as_deref()));
        let (cursor, hovered_tip) = {
            let panels = self.mod_panels.borrow();
            let cursor = mod_cursor_style(
                panels
                    .cursors
                    .get(&copy)
                    .copied()
                    .unwrap_or(graffitty_mods::Cursor::Arrow),
            );
            let hovered_tip = (!self.touch.enabled)
                .then(|| panels.tooltips.get(&copy).cloned())
                .flatten()
                .filter(|t| !t.is_empty());
            (cursor, hovered_tip)
        };
        let display_scale = self.mod_panels.borrow().header_display_scale.get();
        let mut draws = frame.draws.into_iter().map(|draw| scale_draw(draw, scale));
        let app: &App = cx;
        let header_icons = |draw: &Draw, origin: Rect| {
            let icon = header_icon(draw, scale, display_scale)?;
            let Draw::Svg { path, color, grayscale, .. } = draw else { return None };
            let image = svg_icon_in(path, header_root.as_deref(), *color, icon.size, icon.density, *grayscale, app)?;
            let r = icon.slot;
            // painted()'s own slot for this draw.
            Some(div().absolute()
                .left(px(r.x - origin.x)).top(px(r.y - origin.y))
                .w(px(r.w)).h(px(r.h))
                .child(img(image).size_full()).into_any_element())
        };
        let painted_el = painted(&mut draws, Rect::default(), None, Some(&header_icons), None, header_root.as_deref(), app);
        let animated = frame.animated_text;
        let origin: Rc<Cell<Point<Pixels>>> = Default::default();
        let measured = origin.clone();
        let surface = self.flat_surface.clone();
        let local = move |p| header_pointer(surface.get(), p, origin.get(), scale);
        let mut el = div()
            .absolute()
            .inset_0()
            .cursor(cursor)
            .font_family(STRIP_FONT)
            .child(painted_el)
            .child(
                canvas(
                    move |b, window, _| {
                        measured.set(b.origin);
                        mod_animation(window, animated);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            );
        if let Some(tip) = hovered_tip {
            el = el.child(
                div()
                    .id(("pane-header-tip", tip_id(copy as usize, &tip)))
                    .absolute()
                    .inset_0()
                    .tooltip(move |_, cx| cx.new(|_| status::Hint(tip.clone())).into()),
            );
        }
        self.mod_mouse_handlers(el, copy, local, None, cx)
    }

    /// ModService._panes: every pane in every tab, with its kind and title.
    fn mod_panes(&self) -> Value {
        let mut panes = Vec::new();
        for tab in self.visible_tabs().iter() {
            for window in self.state.layout.tabs.get(tab).into_iter().flat_map(|layout| &layout.windows) {
                let pane = pane_id::parse(&window.key);
                let title = pane.and_then(|p| self.metadata.get(&p)?["title"].as_str()).filter(|t| !t.is_empty());
                panes.push(json!({
                    "key": window.key,
                    "kind": mod_pane_kind(pane),
                    "title": title.unwrap_or(&window.key),
                    "focused": pane.is_some() && pane == self.pane,
                }));
            }
        }
        Value::Array(panes)
    }

    /// ModService._effects: the selected profile, every profile with its
    /// label, the switched-off effects and whether the world has effects.
    fn mod_effects(&self) -> Value {
        let fx = self.settings.settings.effects.as_ref();
        let labels = ["World Default", "Off", "Mild", "Exaggerated"];
        let profiles: Vec<Value> = graffitty_client_config::config::BUILTIN_EFFECT_PROFILES.iter().zip(labels)
            .map(|(name, label)| json!({"name": name, "label": self.label(label)}))
            .chain(fx.and_then(|e| e.profiles.as_ref()).into_iter().flat_map(|p| p.keys()).map(|name| json!({"name": name, "label": name})))
            .collect();
        let mut disabled: Vec<String> = fx.and_then(|e| e.disabled.clone()).unwrap_or_default().into_iter().collect();
        disabled.sort();
        json!({
            "profile": fx.and_then(|e| e.profile.clone()).unwrap_or_else(|| "world".into()),
            "profiles": profiles,
            "disabled": disabled,
            "available": true,
        })
    }

    /// ModService.run: any other HostActions name runs on this window, the
    /// parameterized ones with the mod's arguments.
    fn mod_host_action(&mut self, name: &str, args: &Value, cx: &mut Context<Self>) -> Result<()> {
        use crate::checkpoints::configured::MenuCommand;
        use graffitty_client_config::bindings::Action;
        let text = |key: &str| args[key].as_str().map(str::to_owned);
        match Action::from_name(name) {
            Some(Action::OpenPanel) => self.configured_menu_command(&MenuCommand::OpenPanel(text("name").unwrap_or_default()), cx),
            Some(Action::SendText) => self.configured_menu_command(&MenuCommand::SendText(text("text").unwrap_or_default()), cx),
            Some(Action::NewChromium) => {
                self.configured_menu_command(&MenuCommand::NewChromium { url: text("url"), profile: text("profile") }, cx)
            }
            Some(Action::SetEffectsProfile) => {
                self.select_effects_profile(&text("profile").unwrap_or_default(), cx);
                Ok(())
            }
            // A mod can run commands without a physical input event.
            // Microphone capture requires the native button or a user command.
            Some(Action::Ignore | Action::ToggleDictation) => Ok(()),
            Some(action) => self.perform(action, cx),
            // ModService.run: unknown actions warn in Messages.
            None => {
                self.messages.warn(format!("Unknown mod action: {name}"));
                Ok(())
            }
        }
    }

    /// Moves queued mod errors and warnings into Messages.
    pub(super) fn drain_mod_reports(&mut self, cx: &mut Context<Self>) {
        let mut pending = std::mem::take(&mut self.mod_panels.get_mut().reports.borrow_mut().pending);
        pending.extend(crate::agent_sounds::drain_reports());
        pending.extend(std::mem::take(&mut *AGENT_REPORTS.lock().unwrap_or_else(|e| e.into_inner())));
        if pending.is_empty() {
            return;
        }
        for (warning, message) in pending {
            if warning {
                self.messages.warn(message);
            } else {
                self.messages.record(message);
            }
        }
        cx.notify();
    }

    /// Leave the header's buttons: the mod drops their hover state.
    pub(super) fn pane_header_leave(&mut self, pane: u64, win: &mut Window, cx: &mut Context<Self>) {
        if let Some(&copy) = self.mod_panels.get_mut().headers.get(&pane) {
            self.mod_event(copy, PointerEvent::Leave, None, win, cx);
        }
    }

    /// Everything a mod outside the docks can read, from [`Self::custom_window_streams`].
    fn publish_custom_streams(&self, host: &mut Mods, active: bool, (agents, sessions, pane_resources, drop_hint): (Value, Value, Value, Value)) {
        self.publish_local_window_streams(host, active);
        host.publish("agents", agents);
        host.publish("agent_selection", json!(self.pane.map(|p| self.agent_row_id(p))));
        host.publish("sessions", sessions);
        host.publish("sessions_drop", drop_hint);
        host.publish("pane_resources", pane_resources);
    }

    /// Reports why a Sessions action failed as `live("sessions_error")`; `null` clears it.
    pub(super) fn publish_sessions_error(&mut self, error: Option<String>) {
        if let Ok(host) = &mut self.mod_panels.get_mut().host {
            host.publish("sessions_error", json!(error));
        }
    }

    // Read peers before borrowing this window's panel host for painting.
    fn custom_window_streams(&self, cx: &App) -> (Value, Value, Value, Value) {
        let sources = agent_sources(self, cx);
        let hint = cx.try_global::<SessionsDropHint>()
            .and_then(|h| h.0.as_ref())
            .map_or_else(|| json!({}), |t| json!({"server": t.server, "session": t.session, "key": t.key}));
        (with_agents(|model| agent_rows(model, &sources)), self.session_list_rows(cx),
            self.pane_resource_groups(cx), hint)
    }

    /// Publishes this window's local streams onto `host` for custom non-dock mods
    /// (`mod_rows` and `host = "pane"` strips) so they match `ModService.publish_window`.
    fn publish_local_window_streams(&self, host: &mut Mods, active: bool) {
        host.publish("resources", self.pane_status_resources());
        host.publish("system_usage", self.system_usage.clone());
        host.publish("panes", self.mod_panes());
        host.publish("focused", json!({"pane": self.pane.map(pane_id::address), "tab": self.tab}));
        host.publish(
            "sessions_pending",
            json!(self.session_switching.as_ref().map(|switching| json!({"server": self.session_group(), "session": switching.session}))),
        );
        host.publish("sessions_status", json!(self.session_status));
        host.publish("window", json!({"touch": self.touch.enabled, "platform": std::env::consts::OS, "active": active}));
        let streaming = self.subscribed.iter().any(|id| id.0 >= pane_id::CHROMIUM_BASE);
        #[cfg(all(any(target_os = "macos", target_os = "ios", target_os = "android", windows), feature = "e2e"))]
        let streaming = streaming && !crate::e2e::staged(self.remote_url.as_deref());
        let video = self.connection.client.video_transport(streaming).unwrap_or_else(|| json!({}));
        let session = self.sessions.as_array().into_iter().flatten().find(|s| s["id"] == self.workspace);
        host.publish(
            "session",
            json!({
                "name": session.map(session_name),
                "id": self.workspace,
                "local": !self.connection.client.is_remote(),
                "server": self.session_group(),
                "platform": if self.connection.client.is_remote() { self.server_platform.as_str() } else { std::env::consts::OS },
                "connected": !self.messages.server_lost(),
                "video": video,
            }),
        );
        host.publish("effects", self.mod_effects());
        host.publish(
            "prefix",
            json!({"available": !self.settings.bindings.prefix.key.is_empty(), "active": self.prefix, "key": self.prefix_label()}),
        );
    }

    /// Paint each visible row with its registered mod and native host props.
    pub(super) fn mod_rows(&self, kind: RowMod, rows: &[(Value, [f32; 2])], win: &Window, cx: &App) -> Vec<Option<AnyElement>> {
        let grid = cfg!(target_os = "macos") && matches!(kind, RowMod::CommandLine | RowMod::TouchControls);
        let (name, source) = match kind {
            RowMod::TouchControls => ("touch-controls", include_str!("../mods/touch-controls/main.js")),
            RowMod::TabMenu => ("tab-menu", include_str!("../mods/tab-menu/main.js")),
            RowMod::CommandLine => ("command-line", include_str!("../mods/command-line/main.js")),
        };
        let spec = self.settings.mods.get(name).filter(|s| s.enabled != Some(false));
        let custom_streams = spec
            .filter(|s| !rows.is_empty() && is_custom_row_mod(name, s.entry.as_deref()))
            .map(|_| self.custom_window_streams(cx));
        let mut panels = self.mod_panels.borrow_mut();
        let row_count = if spec.is_some() { rows.len() } else { 0 };
        let copies = match kind {
            RowMod::TouchControls => &mut panels.touch_faces,
            RowMod::TabMenu => &mut panels.tab_rows,
            RowMod::CommandLine => &mut panels.command_rows,
        };
        if copies.len() > row_count {
            for copy in copies.split_off(row_count) {
                panels.retire_copy(copy);
            }
        }
        let Panels { host, tab_rows, command_rows, touch_faces, reports, .. } = &mut *panels;
        let copies = match kind {
            RowMod::TouchControls => touch_faces,
            RowMod::TabMenu => tab_rows,
            RowMod::CommandLine => command_rows,
        };
        let Ok(host) = host else { return Vec::new() };
        let Some(spec) = spec else { return Vec::new() };
        if let Some(streams) = custom_streams {
            self.publish_custom_streams(host, win.is_window_active(), streams);
        }
        let row_root = mod_asset_root(spec.entry.as_deref());
        let mut animated = false;
        let mut out = Vec::new();
        for (i, (context, [w, h])) in rows.iter().enumerate() {
            // Configured props first; host context cannot be forged by them.
            let mut props = match json!(spec.props) {
                Value::Object(map) => map,
                _ => Default::default(),
            };
            props.extend(context.as_object().cloned().unwrap_or_default());
            let props = Value::Object(props);
            let copy = if let Some(&copy) = copies.get(i) {
                host.set_props(copy, props);
                copy
            } else {
                let loaded = match spec.entry.as_deref() {
                    Some(path) if path == format!("res://mods/{name}/main.js") => host.load_source(name, source, props),
                    Some(path) => host.load_entry(name, &mod_entry_path(path), props),
                    None => Err(format!("{name} has no entry")),
                };
                match loaded {
                    Ok(copy) => {
                        copies.push(copy);
                        copy
                    }
                    Err(error) => {
                        reports.borrow_mut().push(false, format!("Mod {name}: {error}"));
                        return out;
                    }
                }
            };
            let mut native_measure = Measure(win.text_system(), Some(STRIP_FONT));
            let mut panel_measure = PanelMeasure { system: win.text_system(), prefix: None, status: false, family: Some(STRIP_FONT) };
            let measure: &mut dyn graffitty_mods::TextMeasure = if grid { &mut panel_measure } else { &mut native_measure };
            let element = host.frame(copy, (*w, *h), measure).ok().map(|frame| {
                animated |= frame.animated_text;
                let mut draws = frame.draws.into_iter();
                let paint_text = |draw: &Draw, origin: Rect| panel_grid_text(draw, origin, win);
                let filter: Option<&dyn Fn(&Draw, Rect) -> Option<AnyElement>> = grid.then_some(&paint_text);
                // Its own size even in a smaller box (a bordered button's
                // content): shrunk, its draws would shift right.
                div()
                    .relative()
                    .flex_none()
                    .w(px(*w))
                    .h(px(*h))
                    .font_family(STRIP_FONT)
                    .child(painted(&mut draws, Rect::default(), Some(win.text_system()), filter, None, row_root.as_deref(), cx))
                    .into_any_element()
            });
            out.push(element);
        }
        mod_animation(win, animated || copies.iter().any(|&copy| host.needs_frame(copy)));
        out
    }

    /// A leaving tab's status strips at `places` (pane key, rect, alpha),
    /// each with the frame its strip shows now.
    pub(super) fn transition_strips(&self, places: &[(String, [f32; 4], f32)]) -> Vec<(String, graffitty_mods::Frame, [f32; 4], f32)> {
        let panels = self.mod_panels.borrow();
        places.iter().filter_map(|(key, rect, alpha)| {
            let frame = panels.strip_frames.get(&pane_id::parse(key)?)?.frame.clone();
            Some((key.clone(), frame, *rect, *alpha))
        }).collect()
    }

    /// Lays out pane `key`'s strip again when what it shows changed.
    #[allow(clippy::too_many_arguments)]
    fn refresh_strip_frame(
        &self,
        host: &mut Mods,
        strips: &mut BTreeMap<(u64, String), u64>,
        strip_frames: &mut BTreeMap<u64, CachedStrip>,
        reports: &std::cell::RefCell<Reports>,
        specs: &[(&String, &graffitty_client_config::mods::Mod)],
        id: u64,
        key: &str,
        numbered: Option<usize>,
        win: &Window,
    ) {
        // Only the main Chromium window shows its session status strip.
        if self.metadata.get(&id).is_some_and(|m| m["state"]["mainWindow"] == false)
        {
            strip_frames.remove(&id);
            return;
        }
        let mut copies = Vec::new();
        for (name, spec) in specs {
            if let Some(&copy) = strips.get(&(id, (*name).clone())) {
                copies.push((copy, spec.entry.as_deref()));
                continue;
            }
            let mut props = json!(spec.props);
            props["pane"] = json!(key);
            props["window"] = json!(self.host_window.window_id().as_u64());
            let result = match spec.entry.as_deref() {
                Some("res://mods/pane-strip/main.js") => host.load_source(
                    name,
                    include_str!("../mods/pane-strip/main.js"),
                    props,
                ),
                Some(path) => host.load_entry(name, &mod_entry_path(path), props),
                None => continue,
            };
            match result {
                Ok(copy) => {
                    strips.insert((id, (*name).clone()), copy);
                    copies.push((copy, spec.entry.as_deref()));
                }
                Err(error) => reports.borrow_mut().push(false, format!("Mod {name}: {error}")),
            }
        }
        if copies.is_empty() {
            strip_frames.remove(&id);
            return;
        }
        let sample = self
            .resource_samples
            .get(&id)
            .filter(|s| s.status() == "running")
            .map(|s| &s.sample);
        let cpu = sample.filter(|s| s.cpu_valid).and_then(|s| s.cpu_percent);
        let memory = sample.filter(|s| s.memory_valid != Some(false)).and_then(|s| s.memory_current);
        let agent = self.connection.client.graph()
            .filter(|_| id < pane_id::CHROMIUM_BASE)
            .and_then(|g| g.nodes.iter().find(|n| n.node == key))
            .and_then(|n| graffitty_client_core::agent_badge::badge(n, &|s| self.label(s)));
        let payload = StripPayloadKey {
            numbered,
            cpu_bits: cpu.map(f64::to_bits),
            memory_bits: memory.map(f64::to_bits),
            agent,
        };
        let clean = strip_frames
            .get(&id)
            .is_some_and(|cached| cached.matches(&payload, &copies, |copy| host.needs_frame(copy)));
        if !clean {
            host.publish(&format!("pane/{key}"), payload.json(key));
            let copy_specs: Vec<(u64, Option<String>)> =
                copies.iter().map(|&(copy, entry)| (copy, entry.map(str::to_owned))).collect();
            let fitted: Vec<_> = copies
                .into_iter()
                .filter_map(|(copy, entry)| {
                    host.frame_fit(copy, &mut Measure(win.text_system(), Some(STRIP_FONT)))
                        .ok()
                        .map(|frame| (copy, entry, frame))
                })
                .collect();
            let single = fitted.len() == 1;
            let (mut inputs, mut top) = (Vec::new(), 0.);
            let stacked = fitted.into_iter().map(|(copy, entry, mut frame)| {
                // The extent: a lone presenter is at least 44 points tall.
                if single
                    && frame.size.1 < 44.
                    && let Ok(tall) = host.frame(
                        copy,
                        (frame.size.0.max(1.), 44.),
                        &mut Measure(win.text_system(), Some(STRIP_FONT)),
                    )
                {
                    frame = tall;
                }
                resolve_strip_assets(&mut frame, entry);
                if is_custom_pane_mod(entry) {
                    inputs.push((copy, top, frame.size.1));
                }
                top += frame.size.1;
                frame
            });
            match stack_frames(stacked) {
                Some(frame) => {
                    strip_frames.insert(id, CachedStrip { key: payload, copies: copy_specs, frame, inputs });
                }
                None => {
                    strip_frames.remove(&id);
                }
            }
        }
    }

    /// The strip each of `ids` last showed.
    pub(super) fn strip_frames(&self, ids: impl Iterator<Item = u64>) -> BTreeMap<u64, graffitty_mods::Frame> {
        let panels = self.mod_panels.borrow();
        ids.filter_map(|id| Some((id, panels.strip_frames.get(&id)?.frame.clone()))).collect()
    }

    /// The strips of panes drawn at `owners` (screen points) away from this
    /// window's workspace, each where it clears those panes inside `bounds`.
    pub(super) fn carried_strips(&self, win: &Window, owners: &[(String, [f32; 4])], bounds: [f32; 4],
        held: &BTreeMap<u64, graffitty_mods::Frame>) -> Vec<(String, graffitty_mods::Frame, [f32; 4], f32)> {
        use graffitty_workspace_core::status_strip::{Strip, place};
        let specs: Vec<_> = self.pane_strip_specs().collect();
        let numbered = self.tab.and_then(|tab| self.state.layout.tabs.get(&tab)).map(|tab| tab.numbered_keys()).unwrap_or_default();
        let mut panels = self.mod_panels.borrow_mut();
        let Panels { host, strips, strip_frames, reports, .. } = &mut *panels;
        let Ok(host) = host else { return Vec::new() };
        let mut shown = Vec::new();
        for (key, owner) in owners {
            let Some(id) = pane_id::parse(key) else { continue };
            // Once the pane has left this window, its last strip stays.
            let frame = match held.get(&id) {
                Some(frame) => frame.clone(),
                None => {
                    let number = numbered.iter().position(|k| k == key);
                    self.refresh_strip_frame(host, strips, strip_frames, reports, &specs, id, key, number, win);
                    let Some(cached) = strip_frames.get(&id) else { continue };
                    cached.frame.clone()
                }
            };
            let (w, h) = (frame.size.0.max(1.), frame.size.1.max(44.));
            shown.push((key.clone(), frame, Strip { owner: *owner, desired: [owner[0], owner[1] - h - 3., w, h], previous: None }));
        }
        let obstacles: Vec<_> = owners.iter().map(|(_, rect)| *rect).collect();
        let wanted: Vec<_> = shown.iter().map(|(.., strip)| *strip).collect();
        let placed = place(&wanted, bounds, &obstacles, &[]);
        shown.into_iter().zip(placed).filter_map(|((key, frame, _), at)| Some((key, frame, at?, 1.))).collect()
    }

    /// ModService.create_pane_strip: every enabled `host = "pane"` mod,
    /// stacked in registry order.
    fn pane_strip_specs(&self) -> impl Iterator<Item = (&String, &graffitty_client_config::mods::Mod)> {
        self.settings.mods.iter()
            .filter(|(_, spec)| spec.host == Some(graffitty_client_config::mods::Host::Pane) && spec.enabled != Some(false))
    }

    pub(super) fn pane_strip_layout(
        &self,
        win: &Window,
        area: [f32; 4],
        projection: (f32, f32, f32),
        insets: [f32; 4],
        for_transition: bool,
        cx: &App,
    ) -> Vec<(String, graffitty_mods::Frame, [f32; 4], f32)> {
        use graffitty_workspace_core::status_strip::{Motion, Strip, carry, place, reanchor};
        let specs: Vec<_> = self.pane_strip_specs().collect();
        let custom_streams = specs.iter().any(|(_, spec)| is_custom_pane_mod(spec.entry.as_deref()))
            .then(|| self.custom_window_streams(cx));
        let mut panels = self.mod_panels.borrow_mut();
        let mut retired = Vec::new();
        panels.strips.retain(|(id, name), copy| {
            let keep = self.drawn_pane(*id) && specs.iter().any(|(n, _)| *n == name);
            if !keep { retired.push(*copy); }
            keep
        });
        for copy in retired {
            panels.retire_copy(copy);
        }
        let Panels { host, strips, strip_frames, placements, last_strips, last_strips_tab, strip_motion, reports, strip_fade, .. } = &mut *panels;
        let Ok(host) = host else { return Vec::new() };
        if *last_strips_tab != self.tab {
            last_strips.clear();
            *strip_motion = None;
            *last_strips_tab = self.tab;
        }
        strip_frames.retain(|id, _| self.drawn_pane(*id));
        if specs.is_empty() {
            strip_frames.clear();
            *strip_motion = None;
            return Vec::new();
        }
        if let Some(streams) = custom_streams {
            self.publish_custom_streams(host, win.is_window_active(), streams);
        }
        // WorkspaceView._presentation_settled: hide ordinary live strips while a
        // camera glide is still in flight; transition captures pass `for_transition = true`.
        if !for_transition && self.glide.is_some() {
            strip_fade.set(0.);
            last_strips.clear();
            return Vec::new();
        }
        let deliberate_proj = self.deliberate_projection(win, area);
        let vp_w = f32::from(win.viewport_size().width);
        let vp_h = f32::from(win.viewport_size().height) - self.chrome_height();
        let bounds = [
            insets[0],
            insets[2],
            vp_w - insets[0] - insets[1],
            vp_h - insets[2] - insets[3],
        ];
        // Use displayed pane positions (including 150 ms shared-move tweens)
        // for owners, obstacles and occlusion (WorkspaceView._layout_status_strips).
        let displayed_rects: BTreeMap<String, [f32; 4]> = self
            .pane_rects
            .iter()
            .filter(|(k, _)| !self.carried_out.contains(k))
            .map(|(k, &r)| (k.clone(), self.displayed_pane_rect(k, r, area)))
            .collect();
        // Both transition endpoints share a single stack when strips are visible.
        let fallback_headers = std::cell::OnceCell::new();
        let live = self.pane_scene.tab == self.tab && self.pane_scene.area == area;
        let exposed_headers = if live { &self.pane_scene.headers } else { &fallback_headers };
        let numbered = self
            .tab
            .and_then(|tab| self.state.layout.tabs.get(&tab))
            .map(|tab| tab.numbered_keys())
            .unwrap_or_default();
        // A pane's number is its first position, as `Vec::position` found it.
        let mut numbered_index = std::collections::HashMap::new();
        for (i, k) in numbered.iter().enumerate() {
            numbered_index.entry(k.as_str()).or_insert(i);
        }
        // Each eligible pane's strip: its id and stacked size; the frame stays in `strip_frames`.
        let mut pane_sizes: BTreeMap<String, (u64, [f32; 2])> = BTreeMap::new();
        for key in displayed_rects.keys() {
            let Some(id) = pane_id::parse(key) else {
                continue;
            };
            let number = numbered_index.get(key.as_str()).copied();
            self.refresh_strip_frame(host, strips, strip_frames, reports, &specs, id, key, number, win);
            if let Some(cached) = strip_frames.get(&id) {
                pane_sizes.insert(key.clone(), (id, [cached.frame.size.0, cached.frame.size.1]));
            }
        }
        let to_screen = |r: [f32; 4], (s, ox, oy): (f32, f32, f32)| -> [f32; 4] {
            [ox + (r[0] - area[0]) * s, oy + (r[1] - area[1]) * s, r[2] * s, r[3] * s]
        };
        let to_canvas = |r: [f32; 4], (s, ox, oy): (f32, f32, f32)| -> [f32; 4] {
            let s = s.max(1e-4);
            [area[0] + (r[0] - ox) / s, area[1] + (r[1] - oy) / s, r[2] / s, r[3] / s]
        };
        let solve_at = |proj: (f32, f32, f32),
                        prior: &BTreeMap<String, ([f32; 4], [f32; 4])>|
         -> (BTreeMap<String, [f32; 4]>, BTreeMap<String, ([f32; 4], [f32; 4])>) {
            let mut updated = prior.clone();
            let exposed = exposed_headers.get_or_init(|| {
                if live {
                    return self.pane_scene.frame.stack().exposed_headers(pane_header::HEIGHT)
                        .map(|&id| pane_id::address(id)).collect::<std::collections::BTreeSet<_>>();
                }
                let order = self.displayed_pane_order().enumerate()
                    .map(|(index, id)| (pane_id::address(id.0), index as i32))
                    .collect::<BTreeMap<_, _>>();
                let layers = displayed_rects.iter().filter_map(|(key, &shown)| {
                    let rank = order.get(key).copied().unwrap_or(-1);
                    framing::pane_layer(key.as_str(), rank, self.pane_rects[key], shown)
                }).collect();
                let stack = graffitty_scene_core::pane_stack::PaneStack::new(layers);
                stack.exposed_headers(pane_header::HEIGHT)
                    .map(|key| (*key).to_owned()).collect::<std::collections::BTreeSet<_>>()
            });
            let obstacles: Vec<[f32; 4]> = displayed_rects.values().map(|&r| to_screen(r, proj)).collect();
            let mut desired = Vec::new();
            let mut keys = Vec::new();
            for (key, &(_, size)) in &pane_sizes {
                let Some(&r) = displayed_rects.get(key) else { continue };
                let owner = to_screen(r, proj);
                if owner[0] >= vp_w
                    || owner[1] >= vp_h
                    || owner[0] + owner[2] <= 0.
                    || owner[1] + owner[3] <= 0.
                    || (!exposed.contains(key.as_str()) && !self.covered_tile(key))
                {
                    continue;
                }
                let w = size[0].max(1.);
                let h = size[1].max(44.);
                let previous = prior.get(key).and_then(|&(rect, old_owner)| {
                    carry(rect, old_owner, owner, [w, h])
                });
                desired.push(Strip {
                    owner,
                    desired: [owner[0], owner[1] - h - 3., w, h],
                    previous,
                });
                keys.push(key.clone());
            }
            let ports = if self.connection.client.graph().is_some_and(|g| !g.nodes.is_empty())
                && self.tab.is_some_and(|id| self.state.layout.tabs.contains_key(&id))
            {
                self.socket_bounds_at(area, proj)
            } else {
                Vec::new()
            };
            let placed = place(&desired, bounds, &obstacles, &ports);
            let mut out = BTreeMap::new();
            for (key, (rect, strip)) in keys.into_iter().zip(placed.into_iter().zip(&desired)) {
                if let Some(rect) = rect {
                    updated.insert(key.clone(), (rect, strip.owner));
                    out.insert(key, rect);
                }
            }
            (out, updated)
        };
        // WorkspaceView._begin_status_motion / _animate_status_motion:
        // During a FitMotion (once released from any FitReflow hold), solve
        // destination placement ONCE and sample an immutable status_strip::Motion
        // route per strip with per-strip alpha.
        if let Some(fit) = self.fit_motion.as_ref().filter(|f| !f.is_held()) {
            let end_proj = self.base_projection(win, area);
            let weight = fit.weight();
            let same_fit = strip_motion
                .as_ref()
                .is_some_and(|m| m.began == fit.began() && m.tab == self.tab);
            let target_changed = strip_motion.as_ref().is_some_and(|m| {
                (m.end_proj.0 - end_proj.0).abs() > 1e-4
                    || (m.end_proj.1 - end_proj.1).abs() > 0.5
                    || (m.end_proj.2 - end_proj.2).abs() > 0.5
                    || (0..4).any(|i| (m.bounds[i] - bounds[i]).abs() > 0.5)
            });
            if !same_fit || target_changed {
                let (end_placed, end_placements) = solve_at(end_proj, placements);
                let start_scale = if same_fit { deliberate_proj.0 } else { fit.start().0 }.max(1e-4);
                let end_scale = end_proj.0.max(1e-4);
                let start_proj = fit.start();
                let mut items = BTreeMap::new();
                for (key, &(_, size)) in &pane_sizes {
                    let Some(&owner) = displayed_rects.get(key) else { continue };
                    let nat = [size[0].max(1.), size[1].max(44.)];
                    // After a FitReflow release, an old-sheet `last_strips` rect
                    // may overlap the reflowed `owner`; rebase it if needed.
                    let from = last_strips.get(key).copied().filter(|(r, _, a)| {
                        *a > 0.
                            && !(r[0] < owner[0] + owner[2]
                                && r[0] + r[2] > owner[0]
                                && r[1] < owner[1] + owner[3]
                                && r[1] + r[3] > owner[1])
                    });
                    let from = from.or_else(|| {
                        if same_fit {
                            return None;
                        }
                        let (start_placed, _) = solve_at(start_proj, placements);
                        start_placed.get(key).map(|&r| (to_canvas(r, start_proj), nat, 1.))
                    });
                    let to = end_placed.get(key).map(|&r| to_canvas(r, end_proj));
                    let (from_vis, to_vis) = (from.is_some(), to.is_some());
                    if !from_vis && !to_vis {
                        continue;
                    }
                    let (from_rect, to_rect) = match (from, to) {
                        (Some((f, _, _)), Some(t)) => (f, t),
                        (Some((f, _, _)), None) => {
                            let hidden = reanchor(
                                f,
                                owner,
                                [nat[0] / end_scale, nat[1] / end_scale],
                                [3. / end_scale, 3. / end_scale],
                            )
                            .unwrap_or(f);
                            (f, hidden)
                        }
                        (None, Some(t)) => {
                            let hidden = reanchor(
                                t,
                                owner,
                                [nat[0] / start_scale, nat[1] / start_scale],
                                [3. / start_scale, 3. / start_scale],
                            )
                            .unwrap_or(t);
                            (hidden, t)
                        }
                        (None, None) => continue,
                    };
                    let Some(motion) = Motion::new(owner, from_rect, to_rect) else {
                        continue;
                    };
                    items.insert(
                        key.clone(),
                        StripMotionItem {
                            motion,
                            from_alpha: from.map_or(0., |(_, _, a)| a),
                            to_alpha: if to_vis { 1. } else { 0. },
                            end_visible: to_vis,
                        },
                    );
                }
                *strip_motion = Some(StripFitMotion {
                    began: fit.began(),
                    tab: self.tab,
                    end_proj,
                    bounds,
                    start_weight: if same_fit { weight } else { 0. },
                    items,
                    end_placements,
                });
            }
            strip_fade.set(1.);
            last_strips.clear();
            let mut result = Vec::new();
            if let Some(motion) = strip_motion.as_ref() {
                let local_w = if motion.start_weight >= 1. - 1e-4 {
                    1.
                } else {
                    ((weight - motion.start_weight) / (1. - motion.start_weight)).clamp(0., 1.)
                };
                for (key, (id, size)) in pane_sizes {
                    let Some(item) = motion.items.get(&key) else { continue };
                    if weight >= 1. && !item.end_visible {
                        continue;
                    }
                    let Some(canvas_rect) = item.motion.sample(local_w) else { continue };
                    let alpha = (item.from_alpha + (item.to_alpha - item.from_alpha) * local_w).clamp(0., 1.);
                    if alpha <= 0.001 {
                        continue;
                    }
                    let Some(frame) = strip_frames.get(&id).map(|c| c.frame.clone()) else { continue };
                    let nat = [size[0].max(1.), size[1].max(44.)];
                    last_strips.insert(key.clone(), (canvas_rect, nat, alpha));
                    result.push((key, frame, to_screen(canvas_rect, projection), alpha));
                }
            }
            return result;
        }
        // Bake readable placement in the deliberate navigation frame, then
        // project through the displayed camera so typing zoom and glide move
        // strips together with their terminals (WorkspaceView._status_navigation_transform).
        strip_fade.set(1.);
        let (placed, updated) = solve_at(deliberate_proj, placements);
        *placements = updated;
        last_strips.clear();
        let mut result = Vec::new();
        for (key, (id, size)) in pane_sizes {
            let Some(&rect) = placed.get(&key) else { continue };
            let Some(frame) = strip_frames.get(&id).map(|c| c.frame.clone()) else { continue };
            let nat = [size[0].max(1.), size[1].max(44.)];
            let canvas_rect = to_canvas(rect, deliberate_proj);
            last_strips.insert(key.clone(), (canvas_rect, nat, 1.));
            result.push((key, frame, to_screen(canvas_rect, projection), 1.));
        }
        result
    }
}

/// Preserve the originating mod directory when several presenters merge into one frame.
fn resolve_strip_assets(frame: &mut graffitty_mods::Frame, entry: Option<&str>) {
    let Some(root) = mod_asset_root(entry) else { return };
    for draw in &mut frame.draws {
        let (Draw::Svg { path, .. } | Draw::Image { path, .. }) = draw else { continue };
        if Path::new(path).is_relative()
            && let Some(file) = resolve_mod_asset(path, Some(&root))
            && let Ok(absolute) = std::path::absolute(file)
            && let Some(resolved) = absolute.to_str()
        {
            *path = resolved.to_owned();
        }
    }
}

/// `id`'s copy of the pane-header mod in `copies`, loaded once, with `props`
/// over the configured ones.
fn pane_header_copy(
    host: &mut Mods, copies: &mut BTreeMap<u64, u64>, id: u64, spec: &graffitty_client_config::mods::Mod,
    props: Value, reports: &std::cell::RefCell<Reports>,
) -> Option<u64> {
    let mut merged = match json!(spec.props) {
        Value::Object(map) => map,
        _ => Default::default(),
    };
    merged.extend(props.as_object().cloned().unwrap_or_default());
    let props = Value::Object(merged);
    if let Some(&copy) = copies.get(&id) {
        host.set_props(copy, props);
        return Some(copy);
    }
    let loaded = match spec.entry.as_deref()? {
        "res://mods/pane-header/main.js" => host.load_source("pane-header", include_str!("../mods/pane-header/main.js"), props),
        path => host.load_entry("pane-header", &mod_entry_path(path), props),
    };
    let copy = loaded.map_err(|e| reports.borrow_mut().push(false, format!("Mod pane-header: {e}"))).ok()?;
    copies.insert(id, copy);
    Some(copy)
}

/// ModService.create_pane_strip's VBoxContainer (separation 0): `frames`
/// one under another, as wide as the widest.
fn stack_frames(frames: impl IntoIterator<Item = graffitty_mods::Frame>) -> Option<graffitty_mods::Frame> {
    let mut stacked: Option<graffitty_mods::Frame> = None;
    for frame in frames {
        let Some(top) = stacked.as_mut() else {
            stacked = Some(frame);
            continue;
        };
        let dy = top.size.1;
        let base = top.hits.len();
        top.draws.extend(frame.draws.into_iter().map(|draw| offset_draw(draw, dy)));
        top.hits.extend(frame.hits.into_iter().map(|mut hit| {
            hit.rect.y += dy;
            hit.parent = hit.parent.map(|parent| parent + base);
            hit
        }));
        top.size = (top.size.0.max(frame.size.0), dy + frame.size.1);
        top.animated_text |= frame.animated_text;
    }
    stacked
}

/// A draw moved `dy` down.
fn offset_draw(draw: Draw, dy: f32) -> Draw {
    let r = |r: Rect| Rect { y: r.y + dy, ..r };
    match draw {
        Draw::Rect { rect, color, radius } => Draw::Rect { rect: r(rect), color, radius },
        Draw::Border { rect, width, color, radius } => Draw::Border { rect: r(rect), width, color, radius },
        Draw::Text { key, rect, text, font, color, truncate, nowrap, align, frames, highlight } => {
            Draw::Text { key, rect: r(rect), text, font, color, truncate, nowrap, align, frames, highlight }
        }
        Draw::Svg { rect, path, color, spin_ms, grayscale } => Draw::Svg { rect: r(rect), path, color, spin_ms, grayscale },
        Draw::Image { rect, path, opacity, grayscale } => Draw::Image { rect: r(rect), path, opacity, grayscale },
        Draw::Clip { rect } => Draw::Clip { rect: r(rect) },
        Draw::Unclip => Draw::Unclip,
        Draw::Scrollbar { track, thumb, color } => Draw::Scrollbar { track: r(track), thumb: r(thumb), color },
    }
}

/// A draw at `scale` times its layout size.
fn scale_draw(draw: Draw, s: f32) -> Draw {
    let r = |r: Rect| Rect { x: r.x * s, y: r.y * s, w: r.w * s, h: r.h * s };
    let k = |v: [f32; 4]| v.map(|v| v * s);
    match draw {
        Draw::Rect { rect, color, radius } => Draw::Rect { rect: r(rect), color, radius: k(radius) },
        Draw::Border { rect, width, color, radius } => Draw::Border { rect: r(rect), width: k(width), color, radius: k(radius) },
        Draw::Text { key, rect, text, mut font, color, truncate, nowrap, align, frames, highlight } => {
            font.size *= s;
            Draw::Text { key, rect: r(rect), text, font, color, truncate, nowrap, align, frames, highlight }
        }
        Draw::Svg { rect, path, color, spin_ms, grayscale } => Draw::Svg { rect: r(rect), path, color, spin_ms, grayscale },
        Draw::Image { rect, path, opacity, grayscale } => Draw::Image { rect: r(rect), path, opacity, grayscale },
        Draw::Clip { rect } => Draw::Clip { rect: r(rect) },
        Draw::Unclip => Draw::Unclip,
        Draw::Scrollbar { track, thumb, color } => Draw::Scrollbar { track: r(track), thumb: r(thumb), color },
    }
}


/// SessionLabel.name_of: the manual name, else the server's automatic name.
fn session_name(row: &Value) -> &str {
    ["name", "automatic_name"]
        .into_iter()
        .filter_map(|field| row[field].as_str())
        .find(|name| !name.is_empty())
        .unwrap_or_default()
}

/// The Sessions panel's row key for session `id` in server group `group`.
pub(super) fn session_row_key(group: &str, id: &str) -> String {
    format!("session-{group}-{id}")
}

impl Desktop {
    /// The session group id: the avatar colour and saved row order key on it.
    pub(super) fn session_group(&self) -> &str {
        if self.connection.client.is_remote() {
            self.remote_url.as_deref().unwrap_or(self.resource_server.as_str())
        } else {
            graffitty_client_core::sessions_list::LOCAL
        }
    }
}

#[cfg(test)]
mod monitor_route_tests {
    use super::{MonitorRoute, handoff, invoker_keeps_focus, monitor_route};

    #[test]
    fn only_a_window_showing_the_slot_takes_the_focus_away() {
        let windows = [Some(0), Some(1)];
        assert_eq!(handoff(monitor_route(Some(1), Some(0), &windows)), Some(1));
        assert_eq!(handoff(monitor_route(Some(0), Some(0), &windows)), None);
        // A hidden slot moves to the invoker, which keeps the focus.
        assert_eq!(handoff(monitor_route(Some(2), Some(0), &windows)), None);
        assert_eq!(handoff(monitor_route(Some(1), None, &windows)), None);
    }

    #[test]
    fn a_reveal_waits_for_the_switch_and_its_target_then_expires() {
        use super::{RevealWait, reveal_wait};
        assert_eq!(reveal_wait(false, None, false), RevealWait::Go);
        assert_eq!(reveal_wait(false, Some(true), false), RevealWait::Go);
        assert_eq!(reveal_wait(true, None, false), RevealWait::Hold);
        assert_eq!(reveal_wait(true, Some(true), false), RevealWait::Hold);
        assert_eq!(reveal_wait(false, Some(false), false), RevealWait::Hold);
        assert_eq!(reveal_wait(true, Some(false), true), RevealWait::Drop);
    }

    #[test]
    fn a_held_route_stays_pending_and_leaves_the_invoker() {
        use super::{PendingFocus, Routed};
        let mut focus = PendingFocus::new("Beta", 8, false);
        assert!(!focus.route && !focus.held, "a new focus neither routes nor waits");
        focus.hold();
        assert!(focus.route && focus.held);
        focus.hold();
        assert!(focus.route && focus.held, "holding again changes nothing");
        assert!(Routed::Held.leaves_invoker() && Routed::HandedOff(1).leaves_invoker());
        assert!(!Routed::Stayed.leaves_invoker() && !Routed::Dropped.leaves_invoker());
    }

    #[test]
    fn the_invoker_never_activates_for_a_reveal_it_handed_off() {
        assert!(invoker_keeps_focus(true, false, false));
        assert!(!invoker_keeps_focus(true, false, true));
        assert!(!invoker_keeps_focus(true, true, false));
        assert!(!invoker_keeps_focus(false, false, false));
    }

    /// Agents._monitor_target: an agent's tab reveals in the window showing its slot.
    #[test]
    fn an_agent_on_another_monitor_reveals_in_that_window() {
        let windows = [Some(0), Some(1), Some(2)];
        assert_eq!(monitor_route(Some(2), Some(0), &windows), MonitorRoute::Window(2));
        assert_eq!(monitor_route(Some(1), Some(2), &windows), MonitorRoute::Window(1));
        // Its own slot, no group, or a tab without a slot: reveal here.
        assert_eq!(monitor_route(Some(0), Some(0), &windows), MonitorRoute::Here);
        assert_eq!(monitor_route(Some(2), None, &windows), MonitorRoute::Here);
        assert_eq!(monitor_route(None, Some(0), &windows), MonitorRoute::Here);
    }

    /// A slot no window shows moves to this window (select_subtab), and a
    /// window not read yet never claims a slot.
    #[test]
    fn a_hidden_slot_is_taken_here() {
        assert_eq!(monitor_route(Some(3), Some(0), &[Some(0), Some(1)]), MonitorRoute::TakeSlot);
        assert_eq!(monitor_route(Some(1), Some(0), &[Some(0), None]), MonitorRoute::TakeSlot);
    }
}

#[cfg(test)]
mod panel_data_tests {
    use super::Reports;

    #[test]
    fn dock_viewport_keeps_the_last_row_visible_after_widening_a_compact_panel() {
        use super::{Bounds, Cell, DockViewport, Mods, Options, px, size};
        use graffitty_mods::{MonospaceMeasure, layout::axis_key};

        let mut host = Mods::new(Options {
            state_dir: None,
            log: Box::new(|_, message| panic!("{message}")),
            translate: Box::new(str::to_owned),
        }).unwrap();
        let source = r#"
            import { View, div, v_flex } from "graffitty-ui";
            export default class extends View {
                render() {
                    return v_flex().id("list").size_full().overflow_y_scrollbar()
                        .child(div().h(500).flex_none());
                }
            }
        "#;
        let copy = host.load_source("list", source, serde_json::Value::Null).unwrap();
        let bounds = Cell::new(Bounds::new(Default::default(), size(px(44.), px(322.))));
        let key = axis_key("list", false);
        DockViewport {
            bounds: Bounds::new(Default::default(), size(px(280.), px(300.))),
            scroll: {
                let mut scroll = graffitty_mods::engine::ScrollView::default();
                scroll.offsets = [(key.clone(), 200.)].into();
                scroll
            },
        }.restore(&mut host, copy, &bounds);
        let viewport = bounds.get().size;
        host.frame(copy, (viewport.width.into(), viewport.height.into()), &mut MonospaceMeasure).unwrap();
        assert_eq!(host.scroll_view(copy).unwrap().offsets[&key], 200.);
    }
    use crate::messages::HISTORY_LIMIT;

    /// Only files the user can have resolve to disk; the source checkout never does.
    #[test]
    fn mod_assets_resolve_beside_the_entry_or_from_an_absolute_path() {
        let root = std::path::Path::new(super::ROOT);
        let file = root.join("icons/os-macos.svg");
        let resolve = |path: &str| super::resolve_mod_asset(path, Some(root));
        assert_eq!(resolve("icons/os-macos.svg"), Some(file.clone()));
        assert_eq!(super::resolve_mod_asset(file.to_str().unwrap(), None), Some(file));
        for path in ["os-macos.svg", "res://icons/os-macos.svg", "https://example.org/image.svg", "<svg/>"] {
            assert_eq!(resolve(path), None, "{path}");
        }
    }

    #[test]
    fn bundled_icons_load_by_name_or_folder_from_the_app_itself() {
        let load = |path: &str| gpui::AssetSource::load(&super::dock::Icons, path).unwrap();
        assert!(load("circle-check.svg").is_some());
        assert_eq!(load("lucide/circle-check.svg"), load("circle-check.svg"));
        for path in ["../icons/os-macos.svg", "lucide/../lucide/circle-check.svg", "/lucide/circle-check.svg", "lucide\\circle-check.svg", "absent/circle-check.svg"] {
            assert!(load(path).is_none(), "{path}");
        }
    }

    #[test]
    fn pane_inventory_preserves_terminal_and_browser_kinds() {
        for (key, expected) in [
            ("t1", "terminal"),
            ("c1", "chromium"),
            ("c2", "chromium"),
            ("t3", "terminal"),
        ] {
            assert_eq!(super::mod_pane_kind(super::pane_id::parse(key)), expected);
        }
    }

    #[test]
    fn an_error_flood_keeps_only_recent_reports_and_suppresses_retries() {
        let mut reports = Reports::default();
        for number in 0..=HISTORY_LIMIT {
            reports.push(false, number.to_string());
        }
        reports.push(false, HISTORY_LIMIT.to_string());
        assert_eq!(reports.seen.len(), HISTORY_LIMIT);
        assert_eq!(reports.pending.len(), HISTORY_LIMIT);
        assert_eq!(reports.pending.front().unwrap().1, "1");
        reports.pending.clear();
        reports.push(false, "1".into());
        assert!(reports.pending.is_empty());
        reports.push(true, "0".into());
        assert_eq!(reports.pending.pop_front(), Some((true, "0".into())));
    }
}

#[cfg(test)]
mod session_row_tests {
    use super::{SessionDropTarget, classify_sessions_hits};

    #[test]
    fn an_agent_toggles_back_only_from_a_visible_settled_fit() {
        use super::{agent_needs_fit_command, framing::{FrameMode, Navigation}};
        let nav = Navigation::default();
        assert!(!agent_needs_fit_command(8, FrameMode::Pane(8), nav, false));
        assert!(agent_needs_fit_command(8, FrameMode::Pane(8), nav, true));
        for mode in [FrameMode::Main, FrameMode::Pane(7), FrameMode::PaneOverview(8)] {
            assert!(agent_needs_fit_command(8, mode, nav, false));
            assert!(agent_needs_fit_command(8, mode, nav, true));
        }
    }

    #[test]
    fn double_click_upgrades_only_its_own_pending_session_switch() {
        let mut target = super::PendingFocus::new("Beta", 8, false);
        assert!(!target.upgrade_double_click("Alpha", 8));
        assert!(!target.upgrade_double_click("Beta", 7));
        assert!(!target.fit);
        let started = target.started;
        assert!(target.upgrade_double_click("Beta", 8));
        assert!(target.fit);
        assert_eq!(target.started, started);
        target.started -= std::time::Duration::from_secs(11);
        assert!(!target.upgrade_double_click("Beta", 8));
    }

    #[test]
    fn row_keys_carry_the_server_group() {
        assert_eq!(super::session_row_key("shared://local", "main"), "session-shared://local-main");
        assert_eq!(super::session_row_key("build-host", "a-b"), "session-build-host-a-b");
    }

    #[test]
    fn federated_drag_distinguishes_origin_preview_remote_and_blank_rows() {
        use crate::pane_drag::{Release, release_target};
        let groups = ["server-a".to_owned(), "server-b".to_owned()];
        let hits = |active: &str| classify_sessions_hits([
            ("list", true), ("session-server-a-$1", active == "origin"),
            ("session-server-a-$2", active == "preview"),
            ("session-server-b-$9", active == "remote"),
        ], "server-a", &groups);
        let own = hits("origin");
        assert_eq!(release_target("$1", "$2", Some(&own.session)), Release::Origin);
        let next = hits("preview");
        assert_eq!(next.server, "server-a");
        for (showing, switch) in [("$1", true), ("$2", false)] {
            assert_eq!(release_target("$1", showing, Some(&next.session)),
                Release::Session { name: "$2".into(), switch });
        }
        let remote = hits("remote");
        assert_eq!((remote.server.as_str(), remote.session.as_str()), ("server-b", "$9"));
        let blank = hits("blank");
        assert_eq!((blank.server.as_str(), blank.session.as_str(), blank.key.as_str()), ("server-a", "", "list"));
    }

    #[test]
    fn sessions_drop_matches_row_header_empty_and_list() {
        let groups = vec!["local".to_owned(), "remote-a".to_owned()];
        assert_eq!(
            classify_sessions_hits([("session-prod-eu-team-a", true)], "prod", &["prod".into(), "prod-eu".into()]),
            SessionDropTarget { server: "prod-eu".into(), session: "team-a".into(), key: "session-prod-eu-team-a".into() }
        );
        assert_eq!(
            classify_sessions_hits([("list", true), ("session-local-$2", true)], "local", &groups),
            SessionDropTarget { server: "local".into(), session: "$2".into(), key: "session-local-$2".into() }
        );
        assert_eq!(
            classify_sessions_hits([("list", true), ("server-local", true), ("new-local", true)], "local", &groups),
            SessionDropTarget { server: "local".into(), session: String::new(), key: "server-local".into() }
        );
        assert_eq!(
            classify_sessions_hits([("list", true), ("empty-remote-a", true)], "local", &groups),
            SessionDropTarget { server: "remote-a".into(), session: String::new(), key: "empty-remote-a".into() }
        );
        assert_eq!(
            classify_sessions_hits([("list", true)], "local", &groups),
            SessionDropTarget { server: "local".into(), session: String::new(), key: "list".into() }
        );
        assert_eq!(
            classify_sessions_hits([("add-server", true)], "local", &groups),
            SessionDropTarget { server: String::new(), session: String::new(), key: String::new() }
        );
    }

    /// SSH group-id routing: SSH profile URLs with schemes and hyphens round-trip
    /// through `session_row_key` and `classify_sessions_hits` distinctly from
    /// sibling profiles and tunnel URLs.
    #[test]
    fn ssh_profile_group_ids_roundtrip_through_session_row_keys_and_hit_classification() {
        use crate::pane_drag::{Release, release_target};

        let ssh = "ssh://prod-box";
        let ssh_eu = "ssh://prod-box-eu";
        let tunnel = "ws://127.0.0.1:41234";
        let groups = vec![ssh.to_owned(), ssh_eu.to_owned(), tunnel.to_owned()];

        let own_key = super::session_row_key(ssh, "$1");
        let sibling_key = super::session_row_key(ssh, "$2");
        let eu_key = super::session_row_key(ssh_eu, "$1");
        let tunnel_key = super::session_row_key(tunnel, "$2");

        let own = classify_sessions_hits([("list", true), (own_key.as_str(), true)], ssh, &groups);
        assert_eq!(own, SessionDropTarget { server: ssh.into(), session: "$1".into(), key: own_key.clone() });
        assert_eq!(release_target("$1", "$1", Some(&own.session)), Release::Origin);

        let sibling = classify_sessions_hits([("list", true), (sibling_key.as_str(), true)], ssh, &groups);
        assert_eq!(sibling, SessionDropTarget { server: ssh.into(), session: "$2".into(), key: sibling_key });
        assert_eq!(
            release_target("$1", "$1", Some(&sibling.session)),
            Release::Session { name: "$2".into(), switch: true }
        );

        let eu = classify_sessions_hits([("list", true), (eu_key.as_str(), true)], ssh, &groups);
        assert_eq!(eu, SessionDropTarget { server: ssh_eu.into(), session: "$1".into(), key: eu_key });

        let foreign = classify_sessions_hits([("list", true), (tunnel_key.as_str(), true)], ssh, &groups);
        assert_eq!(foreign, SessionDropTarget { server: tunnel.into(), session: "$2".into(), key: tunnel_key });
        assert_ne!(foreign.server, ssh);

        let list = classify_sessions_hits([("list", true)], ssh, &groups);
        assert_eq!(list, SessionDropTarget { server: ssh.into(), session: String::new(), key: "list".into() });

        let header = classify_sessions_hits([("list", true), ("server-ssh://prod-box", true)], ssh, &groups);
        assert_eq!(header, SessionDropTarget { server: ssh.into(), session: String::new(), key: "server-ssh://prod-box".into() });

        let empty_eu = classify_sessions_hits([("list", true), ("empty-ssh://prod-box-eu", true)], ssh, &groups);
        assert_eq!(empty_eu, SessionDropTarget { server: ssh_eu.into(), session: String::new(), key: "empty-ssh://prod-box-eu".into() });
    }
}

#[cfg(test)]
mod pane_mod_tests {
    use graffitty_mods::{Color, Draw, Frame, Rect};

    #[test]
    fn stacked_mods_keep_their_own_files_and_embedded_fallbacks() {
        let root = tempfile::tempdir().unwrap();
        let frames = ["first", "second"].map(|name| {
            let dir = root.path().join(name);
            std::fs::create_dir(&dir).unwrap();
            std::fs::write(dir.join("same.png"), name).unwrap();
            let mut frame = Frame {
                draws: ["same.png", "builtin.png"].map(|path| Draw::Image {
                    path: path.into(), rect: Rect { x: 0., y: 0., w: 1., h: 1. },
                    opacity: 1., grayscale: false,
                }).to_vec(),
                ..Default::default()
            };
            super::resolve_strip_assets(&mut frame, dir.join("main.js").to_str());
            frame
        });
        let stacked = super::stack_frames(frames).unwrap();
        for (pair, name) in stacked.draws.chunks_exact(2).zip(["first", "second"]) {
            let [Draw::Image { path: local, .. }, Draw::Image { path: embedded, .. }] = pair else { panic!() };
            assert_eq!(std::fs::read_to_string(local).unwrap(), name);
            assert_eq!(embedded, "builtin.png");
        }
    }

    #[test]
    fn pane_mods_stack_one_under_another() {
        let frame = |w: f32, h: f32| Frame {
            size: (w, h),
            draws: vec![Draw::Rect { rect: Rect { x: 0., y: 0., w, h }, color: Color { r: 0., g: 0., b: 0., a: 1. }, radius: [0.; 4] }],
            ..Default::default()
        };
        let stacked = super::stack_frames([frame(120., 44.), frame(200., 30.)]).unwrap();
        assert_eq!(stacked.size, (200., 74.));
        let Draw::Rect { rect, .. } = &stacked.draws[1] else { panic!() };
        assert_eq!(rect.y, 44.);
        assert!(super::stack_frames(std::iter::empty()).is_none());
    }

    #[test]
    fn cached_strip_invalidates_on_payload_copy_dirty_or_animated_text() {
        use super::{CachedStrip, StripPayloadKey};
        let key = StripPayloadKey {
            numbered: Some(0),
            cpu_bits: Some(12.5_f64.to_bits()),
            memory_bits: Some((8. * 1048576.0_f64).to_bits()),
            agent: None,
        };
        let copies = [(7_u64, Some("res://mods/pane-strip/main.js"))];
        let mut cached = CachedStrip {
            key: key.clone(),
            copies: vec![(7, Some("res://mods/pane-strip/main.js".into()))],
            frame: Frame::default(),
            inputs: Vec::new(),
        };

        // Clean hit.
        assert!(cached.matches(&key, &copies, |_| false));

        // Any payload field change invalidates.
        assert!(!cached.matches(&StripPayloadKey { numbered: Some(1), ..key.clone() }, &copies, |_| false));
        assert!(!cached.matches(&StripPayloadKey { cpu_bits: Some(13.0_f64.to_bits()), ..key.clone() }, &copies, |_| false));
        assert!(!cached.matches(&StripPayloadKey { memory_bits: None, ..key.clone() }, &copies, |_| false));
        assert!(!cached.matches(&StripPayloadKey { agent: Some(serde_json::json!({"status": "running"})), ..key.clone() }, &copies, |_| false));

        // Copy list or entry change invalidates.
        assert!(!cached.matches(&key, &[(8, Some("res://mods/pane-strip/main.js"))], |_| false));
        assert!(!cached.matches(&key, &[(7, Some("other/main.js"))], |_| false));
        assert!(!cached.matches(&key, &[], |_| false));

        // Host dirty (theme, timer, shared revision, or other snapshot key) invalidates.
        assert!(!cached.matches(&key, &copies, |copy| copy == 7));

        // Animated text always invalidates.
        cached.frame.animated_text = true;
        assert!(!cached.matches(&key, &copies, |_| false));
    }

    #[test]
    fn strip_payload_publishes_its_label_cpu_and_memory() {
        use super::StripPayloadKey;
        let mut payload = StripPayloadKey {
            numbered: Some(1),
            cpu_bits: Some(12.4_f64.to_bits()),
            memory_bits: Some((1536. * 1048576.0_f64).to_bits()),
            agent: None,
        };
        assert_eq!(
            payload.json("t3"),
            serde_json::json!({"pane": "t3", "label": ".2 (t3)", "cpu": "12%", "memory": "1.5G", "agent": null}),
        );
        payload.numbered = None;
        payload.cpu_bits = None;
        payload.memory_bits = Some((8. * 1048576.0_f64).to_bits());
        assert_eq!(
            payload.json("t3"),
            serde_json::json!({"pane": "t3", "label": "t3", "cpu": "—", "memory": "8M", "agent": null}),
        );
    }

    #[test]
    fn strip_payload_distinguishes_live_zero_from_unknown_and_omits_pane_title() {
        use super::StripPayloadKey;
        use graffitty_mods::{Mods, MonospaceMeasure, Options};

        let live_zero_numbered = StripPayloadKey {
            numbered: Some(0),
            cpu_bits: Some(0.0_f64.to_bits()),
            memory_bits: Some((10. * 1048576.0_f64).to_bits()),
            agent: None,
        };
        assert_eq!(
            live_zero_numbered.json("t3"),
            serde_json::json!({"pane": "t3", "label": ".1 (t3)", "cpu": "0%", "memory": "10M", "agent": null}),
        );
        let live_zero_unnumbered = StripPayloadKey { numbered: None, ..live_zero_numbered.clone() };
        assert_eq!(
            live_zero_unnumbered.json("t3"),
            serde_json::json!({"pane": "t3", "label": "t3", "cpu": "0%", "memory": "10M", "agent": null}),
        );
        let unavailable = StripPayloadKey {
            numbered: None,
            cpu_bits: None,
            memory_bits: None,
            agent: None,
        };
        assert_eq!(
            unavailable.json("t8"),
            serde_json::json!({"pane": "t8", "label": "t8", "cpu": "—", "memory": "—", "agent": null}),
        );

        let mut host = Mods::new(Options {
            state_dir: None,
            log: Box::new(|level, message| panic!("pane-strip mod error ({level}): {message}")),
            translate: Box::new(str::to_owned),
        })
        .expect("init graffitty_mods host");
        host.set_theme(serde_json::json!({"foreground": "#e4e4e7", "dim": "#8b93a1"}));
        let source = include_str!("../mods/pane-strip/main.js");
        let live_copy = host
            .load_source("pane-strip", source, serde_json::json!({"pane": "t3"}))
            .expect("load pane-strip for t3");
        host.publish("pane/t3", live_zero_numbered.json("t3"));
        host.frame_fit(live_copy, &mut MonospaceMeasure).expect("layout live zero strip");
        assert_eq!(host.texts(live_copy), [".1 (t3)", "0%", "10M"]);
        assert!(!host.hits(live_copy).iter().any(|h| h.key == "agent"));

        let unknown_copy = host
            .load_source("pane-strip", source, serde_json::json!({"pane": "t8"}))
            .expect("load pane-strip for t8");
        host.publish("pane/t8", unavailable.json("t8"));
        host.frame_fit(unknown_copy, &mut MonospaceMeasure).expect("layout unknown strip");
        assert_eq!(host.texts(unknown_copy), ["t8", "—", "—"]);
        assert!(!host.hits(unknown_copy).iter().any(|h| h.key == "agent"));
    }

    /// Across GPUI's `StripPayloadKey`, `CachedStrip`, `agent_badge::badge`, and
    /// both bundled `pane-strip` and `pane-status` mods: synchronous resource
    /// updates (`37%`/`128M` vs `37.0%`), full agent transition lifecycle
    /// (`codex/busy` -> `codex/idle` -> `claude/waiting` -> `codex/busy` ->
    /// detach), and hidden-strip retention of a newer `61%`/`256M` sample before
    /// re-display.
    #[test]
    fn pane_strip_and_pane_status_sync_resources_agent_lifecycle_detach_and_hidden_updates() {
        use super::{CachedStrip, StripPayloadKey};
        use graffitty_client_core::agent_badge::{badge, status_label};
        use graffitty_mods::{Mods, MonospaceMeasure, Options};
        use graffitty_protocol::graph::Node;
        use serde_json::json;

        let same = |s: &str| s.to_owned();
        let mut host = Mods::new(Options {
            state_dir: None,
            log: Box::new(|level, message| panic!("mod error ({level}): {message}")),
            translate: Box::new(str::to_owned),
        })
        .expect("init graffitty_mods host");
        host.set_theme(json!({"foreground": "#e4e4e7", "dim": "#8b93a1"}));

        let strip_src = include_str!("../mods/pane-strip/main.js");
        let status_src = include_str!("../mods/pane-status/main.js");
        let strip = host
            .load_source("pane-strip", strip_src, json!({"pane": "t1"}))
            .expect("load pane-strip");
        let monitor = host
            .load_source("pane-status", status_src, json!({"compact": false}))
            .expect("load pane-status");

        let make_strip_key = |cpu: f64, mem: f64, agent: Option<serde_json::Value>| StripPayloadKey {
            numbered: None,
            cpu_bits: Some(cpu.to_bits()),
            memory_bits: Some(mem.to_bits()),
            agent,
        };
        let make_monitor_payload = |cpu: f64, mem: f64, node: Option<&Node>| {
            let agent = node
                .and_then(|n| {
                    let b = badge(n, &same)?;
                    let status = n.extra.get("status").and_then(serde_json::Value::as_str).unwrap_or("unknown");
                    Some(json!({
                        "provider": b["provider"],
                        "name": b["name"],
                        "status": status,
                        "label": status_label(status, false, &same),
                        "since": serde_json::Value::Null,
                        "queued": 0,
                        "detail": "",
                        "session": "Session discovering…",
                        "queued_label": "0 messages awaiting delivery",
                    }))
                })
                .unwrap_or_else(|| json!({}));
            json!({
                "pane": "t1",
                "kind": "terminal",
                "label": "Pane t1",
                "status": "running",
                "status_label": "running",
                "message": "",
                "cpu": format!("{cpu:.0}%"),
                "memory": format!("{:.0}M", mem / 1048576.0),
                "metrics": [
                    {"id": "cpu", "icon": "cpu.svg", "value": format!("{cpu:.1}%"), "tooltip": "CPU"},
                    {"id": "memory", "icon": "ram.svg", "value": format!("{:.1} MiB", mem / 1048576.0), "tooltip": "Memory"},
                ],
                "tooltip": "",
                "agent": agent,
            })
        };

        // 1. Resource sample (37.0%, 128 MiB) updates both strip and open monitor synchronously.
        let initial_key = make_strip_key(37.0, 134_217_728.0, None);
        host.publish("pane/t1", initial_key.json("t1"));
        host.publish("resources", make_monitor_payload(37.0, 134_217_728.0, None));
        let strip_frame = host.frame_fit(strip, &mut MonospaceMeasure).expect("strip frame");
        host.frame(monitor, (320.0, 260.0), &mut MonospaceMeasure).expect("monitor frame");
        assert_eq!(host.texts(strip), ["t1", "37%", "128M"]);
        assert!(host.texts(monitor).iter().any(|t| t == "37.0%"), "{:?}", host.texts(monitor));
        assert!(!host.hits(strip).iter().any(|h| h.key == "agent"));
        assert!(!host.hits(monitor).iter().any(|h| h.key == "agent"));

        let copies = [(strip, Some("res://mods/pane-strip/main.js"))];
        let mut cached = CachedStrip {
            key: initial_key.clone(),
            copies: vec![(strip, Some("res://mods/pane-strip/main.js".into()))],
            frame: strip_frame,
            inputs: Vec::new(),
        };
        assert!(cached.matches(&initial_key, &copies, |c| host.needs_frame(c)));

        // 2. Agent transitions: codex/busy -> codex/idle -> claude/waiting -> codex/busy.
        for (provider, status, expected_spinning, expected_prefix) in [
            ("codex", "busy", true, "Codex · Running"),
            ("codex", "idle", false, "Codex · Done"),
            ("claude", "waiting", false, "Claude · Waiting"),
            ("codex", "busy", true, "Codex · Running"),
        ] {
            let node: Node = serde_json::from_value(json!({
                "node": "t1", "provider": provider, "status": status
            }))
            .unwrap();
            let agent = badge(&node, &same).expect("agent badge");
            assert_eq!(agent["provider"], provider);
            assert_eq!(agent["status"], status);
            assert_eq!(agent["spinning"], expected_spinning);

            let next_key = make_strip_key(37.0, 134_217_728.0, Some(agent));
            assert!(!cached.matches(&next_key, &copies, |c| host.needs_frame(c)));
            host.publish("pane/t1", next_key.json("t1"));
            host.publish("resources", make_monitor_payload(37.0, 134_217_728.0, Some(&node)));
            let frame = host.frame_fit(strip, &mut MonospaceMeasure).expect("strip agent frame");
            host.frame(monitor, (320.0, 260.0), &mut MonospaceMeasure).expect("monitor agent frame");

            let strip_agent = host.hits(strip).iter().find(|h| h.key == "agent").expect("strip agent hit").rect;
            let strip_tip = host
                .tooltip(strip, strip_agent.x + strip_agent.w / 2.0, strip_agent.y + strip_agent.h / 2.0)
                .expect("strip agent tooltip");
            assert!(strip_tip.starts_with(expected_prefix), "strip tip {strip_tip:?} vs {expected_prefix:?}");

            let monitor_agent = host.hits(monitor).iter().find(|h| h.key == "agent").expect("monitor agent hit").rect;
            let monitor_tip = host
                .tooltip(monitor, monitor_agent.x + monitor_agent.w / 2.0, monitor_agent.y + monitor_agent.h / 2.0)
                .expect("monitor agent tooltip");
            assert!(monitor_tip.starts_with(expected_prefix), "monitor tip {monitor_tip:?} vs {expected_prefix:?}");

            cached = CachedStrip {
                key: next_key,
                copies: vec![(strip, Some("res://mods/pane-strip/main.js".into()))],
                frame,
                inputs: Vec::new(),
            };
        }

        // 3. Remote detach removes the agent badge from both strip and monitor synchronously.
        let detached_key = make_strip_key(37.0, 134_217_728.0, None);
        assert!(!cached.matches(&detached_key, &copies, |c| host.needs_frame(c)));
        host.publish("pane/t1", detached_key.json("t1"));
        host.publish("resources", make_monitor_payload(37.0, 134_217_728.0, None));
        let frame = host.frame_fit(strip, &mut MonospaceMeasure).expect("detached strip frame");
        host.frame(monitor, (320.0, 260.0), &mut MonospaceMeasure).expect("detached monitor frame");
        assert!(!host.hits(strip).iter().any(|h| h.key == "agent"), "badge leaves strip on detach");
        assert!(!host.hits(monitor).iter().any(|h| h.key == "agent"), "badge leaves monitor on detach");
        cached = CachedStrip {
            key: detached_key,
            copies: vec![(strip, Some("res://mods/pane-strip/main.js".into()))],
            frame,
            inputs: Vec::new(),
        };

        // 4. Hidden strip receives a newer sample (61.0%, 256 MiB) before being rendered again.
        let hidden_update_key = make_strip_key(61.0, 268_435_456.0, None);
        host.publish("pane/t1", hidden_update_key.json("t1"));
        assert!(
            !cached.matches(&hidden_update_key, &copies, |c| host.needs_frame(c)),
            "cached strip must invalidate on updates received while hidden",
        );
        host.frame_fit(strip, &mut MonospaceMeasure).expect("re-shown strip frame");
        assert_eq!(host.texts(strip), ["t1", "61%", "256M"]);
    }
}

#[cfg(test)]
mod spinner_tests {
    use super::spinner_visible;
    use gpui::{Bounds, Pixels, point, px, size};

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    #[test]
    fn a_spinner_ticks_only_where_its_clip_shows_it() {
        let viewport = rect(0., 0., 800., 600.);
        assert!(spinner_visible(rect(10., 10., 12., 12.), viewport));
        assert!(spinner_visible(rect(-6., 10., 12., 12.), viewport), "half on screen still turns");
        assert!(!spinner_visible(rect(-40., 10., 12., 12.), viewport), "an offscreen pane header stops ticking");
        assert!(!spinner_visible(rect(800., 10., 12., 12.), viewport), "touching the edge shows nothing");
        // A scrolled-away row in a clipped panel.
        let list = rect(0., 100., 300., 200.);
        assert!(!spinner_visible(rect(20., 320., 12., 12.), list));
    }

    #[test]
    fn a_captured_layer_keeps_spinners_turning_inside_its_extent() {
        // Layer captures paint in local coordinates under an extent clip; the
        // projection decides visibility later, so the extent counts as shown.
        let extent = rect(0., 0., 2400., 1600.);
        assert!(spinner_visible(rect(1800., 1200., 12., 12.), extent));
    }
}

#[cfg(test)]
mod header_icon_tests {
    use super::{Draw, Rect, header_icon, icon_pixels, scale_draw, strip_icon_density};
    use graffitty_mods::Color;

    /// pane-header/main.js's toolbar: 24 pt file icons, 28 pt inline splits.
    const ICONS: [f32; 2] = [24., 28.];
    const DISPLAYS: [f32; 4] = [1., 2., 2.625, 3.];

    fn icon(side: f32, spin_ms: Option<f32>) -> Draw {
        Draw::Svg { rect: Rect { x: 40., y: 4., w: side, h: side }, path: "x.svg".into(),
            color: Color { r: 1., g: 1., b: 1., a: 1. }, spin_ms, grayscale: false }
    }

    /// Push/Pull header scales: 0.5 -> 1 -> 2 and back, 30 frames each way.
    fn push_pull() -> impl Iterator<Item = f32> {
        (0..30).map(|i| 0.5 * 4f32.powf(i as f32 / 29.)).chain((0..30).map(|i| 2. * 0.25f32.powf(i as f32 / 29.)))
    }

    #[test]
    fn push_pull_header_icons_reuse_bucketed_rasters() {
        for display in DISPLAYS {
            for side in ICONS {
                let mut fixed = Vec::new();
                let mut reused = Vec::new();
                for scale in push_pull() {
                    let Draw::Svg { rect, .. } = scale_draw(icon(side, None), scale) else { unreachable!() };
                    // The previous raster: the zoomed rect at a fixed 2x.
                    fixed.push(icon_pixels([rect.w, rect.h], 2.));
                    let header = header_icon(&scale_draw(icon(side, None), scale), scale, display).unwrap();
                    reused.push(icon_pixels(header.size, header.density));
                }
                for keys in [&mut fixed, &mut reused] {
                    keys.sort();
                    keys.dedup();
                }
                assert!(fixed.len() > 20, "{display}x {side} pt: {fixed:?}");
                assert!(reused.len() <= 4, "{display}x {side} pt: {reused:?}");
            }
        }
    }

    #[test]
    fn a_resting_header_icon_draws_the_display_pixels() {
        for display in DISPLAYS {
            for side in ICONS {
                let header = header_icon(&icon(side, None), 1., display).unwrap();
                let raster = icon_pixels(header.size, header.density)[0] as f32;
                let device = (side * display).round();
                // 1x and 2x keep their 2x raster; 2.625x and 3x their own pixels.
                assert!(raster == device || raster == 2. * device, "{display}x {side} pt: {raster} px for {device}");
                if display > 2. {
                    assert_eq!(raster, device, "{display}x {side} pt");
                }
            }
        }
    }

    #[test]
    fn a_moving_header_icon_is_never_upscaled() {
        for display in DISPLAYS {
            for scale in push_pull() {
                for side in ICONS {
                    let header = header_icon(&scale_draw(icon(side, None), scale), scale, display).unwrap();
                    let raster = icon_pixels(header.size, header.density)[0] as f32;
                    assert!(raster >= (side * scale * display).round(), "{display}x at {scale}: {raster} px");
                }
            }
        }
    }

    #[test]
    fn header_icons_keep_their_slot_and_leave_spinners_to_painted() {
        let drawn = scale_draw(icon(28., None), 1.7);
        let header = header_icon(&drawn, 1.7, 2.625).unwrap();
        let Draw::Svg { rect, .. } = drawn else { unreachable!() };
        assert_eq!(header.slot, rect);
        assert!((header.size[0] - 28.).abs() < 1e-4 && (header.size[1] - 28.).abs() < 1e-4);
        assert_eq!(header.density, strip_icon_density(2.625, 1.7));
        assert_eq!(header_icon(&icon(24., Some(800.)), 1., 2.), None);
        assert_eq!(header_icon(&Draw::Clip { rect: Rect::default() }, 1., 2.), None);
        for bad in [0., -1., f32::NAN, f32::INFINITY] {
            assert_eq!(header_icon(&icon(24., None), bad, 2.), None, "{bad}");
        }
    }
}

#[cfg(test)]
mod strip_icon_density_tests {
    use super::strip_icon_density;

    const DISPLAYS: [f32; 6] = [1., 1.25, 1.5, 2., 2.625, 3.];

    #[test]
    fn a_resting_strip_icon_follows_the_display_not_a_fixed_2x() {
        // 1x and 2x keep today's 32 px raster: an even 2:1 or 1:1 sample.
        // Fractional and 3x displays draw their own pixels, never a resample.
        let at_rest: Vec<f32> = DISPLAYS.iter().map(|&s| strip_icon_density(s, 1.)).collect();
        assert_eq!(at_rest, [2., 1.25, 1.5, 2., 2.625, 3.]);
        for scale in DISPLAYS {
            let raster = (16. * strip_icon_density(scale, 1.)).round();
            let device = (16. * scale).round();
            assert!(raster == device || raster == 2. * device, "{scale}x: {raster} px raster in {device} px");
        }
        // Float noise from projecting the resting strip still counts as rest.
        assert_eq!(strip_icon_density(2.625, 1.0004), 2.625);
    }

    #[test]
    fn a_moving_strip_icon_keeps_the_zoom_buckets() {
        assert_eq!(strip_icon_density(2.625, 1.01), 4.);
        assert_eq!(strip_icon_density(1.5, 0.99), 2.);
        assert_eq!(strip_icon_density(3., 1.2), 4.);
    }

    #[test]
    fn a_zoomed_strip_icon_is_never_upscaled_below_16x() {
        for scale in DISPLAYS {
            for step in 1..=400 {
                let zoom = step as f32 / 50.;
                let density = strip_icon_density(scale, zoom);
                let device = scale * zoom;
                if device <= 16. {
                    assert!(density >= device, "{scale}x at zoom {zoom}: {density} < {device}");
                }
                // Never more than twice the device pixels above the 2x floor.
                assert!(density <= (2. * device).max(2.), "{scale}x at zoom {zoom}: {density}");
            }
        }
        assert_eq!(strip_icon_density(2., 1.5), 4.);
        assert_eq!(strip_icon_density(3., 3.), 16.);
        assert_eq!(strip_icon_density(3., 100.), 16.);
    }

    #[test]
    fn a_continuous_zoom_reuses_at_most_four_rasters() {
        for scale in DISPLAYS {
            let mut seen: Vec<f32> = (0..=2000)
                .map(|step| 0.01 + step as f32 * 0.005)
                .filter(|zoom| (zoom - 1.).abs() > 1e-3)
                .map(|zoom| strip_icon_density(scale, zoom))
                .collect();
            seen.sort_by(f32::total_cmp);
            seen.dedup();
            assert!(seen.iter().all(|d| [2., 4., 8., 16.].contains(d)), "{scale}x: {seen:?}");
            assert!(seen.len() <= 4, "{scale}x: {seen:?}");
            // Rest adds at most its own display raster.
            let rest = strip_icon_density(scale, 1.);
            assert!(rest == scale || [2., 4.].contains(&rest), "{scale}x: {rest}");
        }
        // A bad zoom value still picks a bounded raster.
        assert_eq!(strip_icon_density(2., f32::NAN), 2.);
        assert_eq!(strip_icon_density(2., f32::INFINITY), 16.);
    }
}

#[cfg(test)]
mod panel_streams_tests {
    use super::{NAMES, PanelStreams, is_custom_pane_mod, is_custom_row_mod, panel_streams};

    const ALL: PanelStreams = PanelStreams {
        agents: true,
        sessions: true,
        resources: true,
        pane_resources: true,
        panes_and_focus: true,
        session_bar: true,
    };

    #[test]
    fn bundled_builtins_keep_their_targeted_streams() {
        let bundled = |i: usize| {
            let entry = format!("res://mods/{}/main.js", NAMES[i]);
            panel_streams(i, NAMES[i], Some(&entry))
        };
        assert_eq!(bundled(0), PanelStreams { agents: true, sessions: false, resources: false, pane_resources: false, panes_and_focus: false, session_bar: false });
        assert_eq!(bundled(1), PanelStreams { agents: false, sessions: true, resources: false, pane_resources: false, panes_and_focus: false, session_bar: false });
        assert_eq!(bundled(2), PanelStreams { agents: true, sessions: false, resources: false, pane_resources: false, panes_and_focus: false, session_bar: true });
        assert_eq!(bundled(3), PanelStreams { agents: false, sessions: false, resources: true, pane_resources: false, panes_and_focus: false, session_bar: false });
        assert_eq!(bundled(4), PanelStreams { agents: false, sessions: false, resources: false, pane_resources: true, panes_and_focus: false, session_bar: false });
    }

    #[test]
    fn custom_mods_replacing_builtin_slots_receive_all_window_streams() {
        for (i, &name) in NAMES.iter().enumerate() {
            assert_eq!(panel_streams(i, name, Some("/custom/panel/main.js")), ALL, "{name}");
        }
        assert_eq!(panel_streams(NAMES.len(), "extra", Some("res://mods/agents/main.js")), ALL);
    }

    #[test]
    fn custom_row_and_pane_mods_are_distinguished_from_bundled_builtins() {
        assert!(!is_custom_row_mod("tab-menu", Some("res://mods/tab-menu/main.js")));
        assert!(!is_custom_row_mod("command-line", Some("res://mods/command-line/main.js")));
        assert!(!is_custom_row_mod("touch-controls", Some("res://mods/touch-controls/main.js")));
        assert!(is_custom_row_mod("tab-menu", Some("/custom/tab-menu/main.js")));
        assert!(!is_custom_row_mod("tab-menu", None));

        assert!(!is_custom_pane_mod(Some("res://mods/pane-strip/main.js")));
        assert!(is_custom_pane_mod(Some("/custom/pane-strip/main.js")));
        assert!(!is_custom_pane_mod(None));
    }
}

#[cfg(test)]
mod cross_session_focus_tests {
    use super::{
        PendingFocus, elsewhere_handoff_still_valid, focus_is_instant, handoff_still_valid,
        held_focus_should_activate, pending_focus_arrival_tab, pending_focus_ready,
    };

    #[test]
    fn cross_session_pending_focus_marks_instant_reveal_only_for_session_switches() {
        let same_session = PendingFocus::new("alpha", 2, false);
        assert!(!same_session.instant);
        let mut cross_session = PendingFocus::new("beta", 2, false).with_instant(true);
        assert!(cross_session.instant);
        assert!(cross_session.upgrade_double_click("beta", 2));
        assert!(cross_session.fit);
        assert!(cross_session.instant);
    }

    #[test]
    fn mid_switch_reclick_before_topology_preserves_instant_reveal() {
        assert!(!focus_is_instant("alpha", "alpha", true, None));
        assert!(focus_is_instant("beta", "alpha", true, None));
        let unrouted = PendingFocus::new("beta", 99, false).with_instant(true);
        assert!(focus_is_instant("beta", "beta", false, Some(&unrouted)));
        assert!(focus_is_instant("beta", "beta", false, None));
        // A lingering unrouted/unheld PendingFocus for an absent pane in a settled
        // session must not turn ordinary same-session clicks into instant snaps.
        assert!(!focus_is_instant("beta", "beta", true, Some(&unrouted)));
        assert!(!focus_is_instant("alpha", "alpha", true, Some(&unrouted)));

        // A still-routed or held cross-session Multi-Monitor focus keeps instant mode
        // until it lands or expires, whereas a non-instant held focus never does.
        let mut routed = PendingFocus::new("beta", 2, false).with_instant(true);
        routed.route = true;
        assert!(focus_is_instant("beta", "beta", true, Some(&routed)));
        routed.hold();
        assert!(focus_is_instant("beta", "beta", true, Some(&routed)));
        assert!(!focus_is_instant("alpha", "alpha", true, Some(&routed)));

        let mut same_session_held = PendingFocus::new("beta", 2, false);
        same_session_held.hold();
        assert!(!focus_is_instant("beta", "beta", true, Some(&same_session_held)));

        if let Some(expired) = routed.started.checked_sub(std::time::Duration::from_secs(11)) {
            routed.started = expired;
            assert!(!focus_is_instant("beta", "beta", true, Some(&routed)));
        }
    }

    #[test]
    fn pending_focus_survives_intentional_cross_session_switch_and_drops_left_or_closed_session() {
        let to_beta = PendingFocus::new("beta", 2, false).with_instant(true);
        let on_alpha = PendingFocus::new("alpha", 1, false);
        let to_gamma = PendingFocus::new("gamma", 3, false).with_instant(true);

        // Intentional cross-session switch alpha -> beta preserves beta's pending focus
        // and pipelined gamma focus, but clears stale focus belonging to departed alpha.
        assert!(to_beta.survives_session_event(true, "alpha", Some("beta")));
        assert!(!on_alpha.survives_session_event(true, "alpha", Some("beta")));
        assert!(to_gamma.survives_session_event(true, "alpha", Some("beta")));

        // Leaving beta for gamma clears beta's pending focus so returning cannot replay it.
        assert!(!to_beta.survives_session_event(true, "beta", Some("gamma")));

        // Closing alpha clears alpha's focus but keeps an in-flight switch toward beta.
        assert!(!on_alpha.survives_session_event(false, "alpha", Some("alpha")));
        assert!(!on_alpha.survives_session_event(false, "alpha", None));
        assert!(to_beta.survives_session_event(false, "alpha", Some("alpha")));

        // Same-session confirmation keeps pending focus; expired entries are always dropped.
        assert!(on_alpha.survives_session_event(true, "alpha", Some("alpha")));
        let mut expired = PendingFocus::new("beta", 2, false).with_instant(true);
        if let Some(past) = expired.started.checked_sub(std::time::Duration::from_secs(11)) {
            expired.started = past;
            assert!(!expired.survives_session_event(true, "alpha", Some("beta")));
            assert!(!expired.survives_session_event(false, "alpha", Some("alpha")));
        }
    }

    #[test]
    fn pending_focus_requires_ready_topology_for_current_workspace() {
        let mut to_beta = PendingFocus::new("beta", 2, false).with_instant(true);
        assert!(pending_focus_ready(&to_beta, "beta", true));
        // Pre-topology reconnect or delayed previous-session topology must not consume mod_focus.
        assert!(!pending_focus_ready(&to_beta, "beta", false));
        assert!(!pending_focus_ready(&to_beta, "alpha", true));
        if let Some(past) = to_beta.started.checked_sub(std::time::Duration::from_secs(11)) {
            to_beta.started = past;
            assert!(!pending_focus_ready(&to_beta, "beta", true));
        }
    }

    #[test]
    fn pending_focus_arrival_tab_selects_target_tab_directly_for_local_window_only() {
        let mut to_beta = PendingFocus::new("beta", 2, false).with_instant(true);
        let tab_of = |pane| (pane == 2).then_some(20);

        // Cross-session arrival on beta picks target tab 20 directly (preserving session_flight).
        assert_eq!(pending_focus_arrival_tab(Some(&to_beta), "beta", true, tab_of, false, |_| None, None), Some(20));
        // A late topology for a previous workspace (topology_ready == false) must not match.
        assert_eq!(pending_focus_arrival_tab(Some(&to_beta), "beta", false, tab_of, false, |_| None, None), None);
        // Same monitor slot still selects locally; another slot or active group switch defers to routing.
        assert_eq!(pending_focus_arrival_tab(Some(&to_beta), "beta", true, tab_of, false, |_| Some(0), Some(0)), Some(20));
        assert_eq!(pending_focus_arrival_tab(Some(&to_beta), "beta", true, tab_of, false, |_| Some(1), Some(0)), None);
        assert_eq!(pending_focus_arrival_tab(Some(&to_beta), "beta", true, tab_of, true, |_| Some(0), Some(0)), None);
        // Workspace mismatch, absent pane, or expired focus does not override tab selection.
        assert_eq!(pending_focus_arrival_tab(Some(&to_beta), "alpha", true, tab_of, false, |_| None, None), None);
        assert_eq!(pending_focus_arrival_tab(Some(&to_beta), "beta", true, |_| None, false, |_| None, None), None);
        if let Some(past) = to_beta.started.checked_sub(std::time::Duration::from_secs(11)) {
            to_beta.started = past;
            assert_eq!(pending_focus_arrival_tab(Some(&to_beta), "beta", true, tab_of, false, |_| None, None), None);
        }
    }

    #[test]
    fn deferred_monitor_handoff_rejects_root_swap_generation_topology_or_workspace_change() {
        let owner_a = gpui::EntityId::from(10);
        let owner_b = gpui::EntityId::from(11);
        assert!(handoff_still_valid(Some((owner_a, 0)), owner_a, 0, "beta", "beta", true));
        // `swap_desktop` replaces the root Desktop at generation 0 with a new EntityId.
        assert!(!handoff_still_valid(Some((owner_a, 0)), owner_b, 0, "beta", "beta", true));
        assert!(!handoff_still_valid(Some((owner_a, 4)), owner_a, 5, "beta", "beta", true));
        assert!(!handoff_still_valid(Some((owner_a, 4)), owner_a, 4, "beta", "gamma", true));
        assert!(!handoff_still_valid(Some((owner_a, 4)), owner_a, 4, "beta", "beta", false));
        assert!(!handoff_still_valid(None, owner_a, 4, "beta", "beta", true));
    }

    #[test]
    fn deferred_cross_server_handoff_rejects_root_swap_generation_or_group_change() {
        let owner_a = gpui::EntityId::from(20);
        let owner_b = gpui::EntityId::from(21);
        assert!(elsewhere_handoff_still_valid(owner_a, owner_a, 0, 0, "srv-a", "srv-a"));
        assert!(!elsewhere_handoff_still_valid(owner_a, owner_b, 0, 0, "srv-a", "srv-a"));
        assert!(!elsewhere_handoff_still_valid(owner_a, owner_a, 0, 1, "srv-a", "srv-a"));
        assert!(!elsewhere_handoff_still_valid(owner_a, owner_a, 0, 0, "srv-a", "srv-b"));
    }

    #[test]
    fn held_focus_activates_window_only_when_fresh_apply_succeeds_and_consumes_focus() {
        let pending = PendingFocus::new("beta", 2, false).with_instant(true);
        assert!(held_focus_should_activate(true, true, None));
        assert!(!held_focus_should_activate(false, true, None));
        assert!(!held_focus_should_activate(true, false, None));
        assert!(!held_focus_should_activate(true, true, Some(&pending)));
    }

    #[test]
    fn pending_focus_survives_ready_workspace_for_intentional_targets_only() {
        let on_alpha = PendingFocus::new("alpha", 1, false);
        let to_beta = PendingFocus::new("beta", 2, false).with_instant(true);
        let to_gamma = PendingFocus::new("gamma", 3, false).with_instant(true);

        // Ready moving off previous workspace drops stale focus targeting previous,
        // while keeping intentional cross-session switches toward beta or gamma.
        assert!(!on_alpha.survives_ready_workspace("alpha", "beta"));
        assert!(to_beta.survives_ready_workspace("alpha", "beta"));
        assert!(to_gamma.survives_ready_workspace("alpha", "beta"));

        // Ready temporarily clearing workspace also drops stale focus for the old workspace.
        assert!(!on_alpha.survives_ready_workspace("alpha", ""));
        assert!(to_beta.survives_ready_workspace("alpha", ""));

        // Initial connect (empty -> beta) and same-workspace reconnect keep fresh targets.
        assert!(to_beta.survives_ready_workspace("", "beta"));
        assert!(on_alpha.survives_ready_workspace("alpha", "alpha"));

        let mut expired = PendingFocus::new("beta", 2, false).with_instant(true);
        if let Some(past) = expired.started.checked_sub(std::time::Duration::from_secs(11)) {
            expired.started = past;
            assert!(!expired.survives_ready_workspace("beta", "beta"));
            assert!(!expired.survives_ready_workspace("alpha", "beta"));
        }
    }
}
