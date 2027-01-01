//! Compact agent and session panels use the same geometry and platform art.
use super::*;

mod bands;
mod inline;
use graffitty_scene_core::dock_layout::{EdgeRow, edge_reach, header_right_padding, rows_beyond_status, stack_divider_reach};
use bands::{
    BandRect, BandSide, DEFAULT_ROW_HEIGHT, MIN_BAND_HEIGHT, MIN_HEIGHT, MIN_PANEL, Placement, Slot,
};

pub(super) const SESSIONS: usize = 1;
pub(super) const NOTIFICATIONS: usize = 4;
/// MessagesWindow: shown while there are messages to read.
pub(super) const MESSAGES: usize = 5;
/// MessagesWindow's preferred height in a band.
const MESSAGES_HEIGHT: f32 = 180.;
const DOCK_RADIUS: f32 = 8.;
/// Docked surfaces blur what is behind them (Metal and wgpu; Windows'
/// `gpui-pre-windows` DirectX 11 renderer ignores `QuadComposite::BlurredBackdrop`
/// and `OpaqueAlpha`, so keeping this off there prevents black fringes
/// and jagged corner quads; native floating panel desktop blur uses Windows
/// Acrylic/Mica/Tabbed via `WindowBackgroundAppearance`).
pub(super) const BACKDROP_BLUR: bool = !cfg!(windows_dx11);

fn glass_rect(origin: Point<Pixels>, width: f32, height: f32, scale: f32) -> [f32; 4] {
    [f32::from(origin.x), f32::from(origin.y), width, height].map(|v| v * scale)
}

/// Thirds of a point can round to opposite sides of a device-pixel tie
/// when added to a fractional origin. Keep the original spans in that case.
fn rounded_grid_matches(scale: f32, origin: Point<Pixels>) -> bool {
    let x = f32::from(origin.x);
    let y = f32::from(origin.y);
    x >= 0. && y >= 0. && (matches!(scale, 1. | 2. | 4.)
        || (scale == 3. && x.fract() == 0. && y.fract() == 0.))
}

/// Logical `[start, end)` X range of the straight `y = -1` top fringe emitted
/// by `rounded_surface` when `first_row < 0.`.
fn top_fringe_span(width: f32, radius: f32) -> Option<[f32; 2]> {
    let start = radius.ceil().max(0.);
    let end = (width - radius).ceil().min(width.ceil());
    (start < end).then_some([start, end])
}

/// Paints a rounded `BlurredBackdrop` surface (plus optional `y = -1` top
/// fringe when `first_row < 0.`), using a single GPU-rounded quad on wgpu when
/// exact parity holds and falling back to `rounded_surface` otherwise.
#[allow(clippy::too_many_arguments)]
pub(super) fn paint_rounded_backdrop(
    origin: Point<Pixels>,
    width: f32,
    height: f32,
    radius: f32,
    first_row: f32,
    color: Rgba,
    blur: f32,
    glass: bool,
    win: &mut Window,
) {
    let scale = win.scale_factor();
    // Android commonly uses fractional densities. Let the shader round
    // the corners on that grid instead of submitting each edge span.
    if WGPU_RENDERER && (cfg!(target_os = "android") || rounded_grid_matches(scale, origin)) {
        if width <= 0. || height <= 0. {
            return;
        }
        let r = radius.min(width * 0.5).min(height * 0.5);
        if first_row < 0.
            && let Some([start, end]) = top_fringe_span(width, r)
        {
            let pixel = px(1. / scale);
            let fringe = Bounds::new(
                point(origin.x + px(start), origin.y - pixel),
                size(px(end - start), pixel),
            );
            win.paint_quad(fill(fringe, gpui::opaque_backdrop_alpha()));
        }
        let body = Bounds::new(origin, size(px(width.ceil()), px(height.ceil())));
        let background = if glass {
            gpui::glass_backdrop_fill(color, 1., blur, glass_rect(origin, width, height, scale))
        } else {
            gpui::blurred_backdrop_fill(color, 1., blur)
        }
        .with_backdrop_rounding(scale, width, height);
        win.paint_quad(quad(
            body,
            px(r),
            background,
            px(0.),
            transparent_black(),
            BorderStyle::Solid,
        ));
        return;
    }
    let step = 1. / scale;
    rounded_surface(origin, width, height, radius, first_row, step, |rect, coverage| {
        if first_row < 0. && rect.top() < origin.y {
            let pixel = px(1. / scale);
            let fringe = Bounds::new(point(rect.left(), origin.y - pixel), size(rect.size.width, pixel));
            win.paint_quad(fill(fringe, gpui::opaque_backdrop_alpha()));
            return;
        }
        let background = if glass {
            gpui::glass_backdrop_fill(color, coverage, blur, glass_rect(origin, width, height, scale))
        } else {
            gpui::blurred_backdrop_fill(color, coverage, blur)
        };
        win.paint_quad(fill(rect, background));
    });
}

pub(super) fn status_surface(fill_color: Rgba, blur: f32, top: bool) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, win, _| {
            let width = f32::from(bounds.size.width);
            let height = f32::from(bounds.size.height) - 1.;
            let top_y = bounds.top() + px(if top { 0. } else { 1. });
            let origin = point(bounds.left(), top_y);
            // Per-pixel edge spans never overlap: one draw order for all.
            win.paint_layer(bounds, |win| {
                if BACKDROP_BLUR && blur > 0. {
                    paint_rounded_backdrop(origin, width, height, DOCK_RADIUS, -1., fill_color, blur, true, win);
                } else {
                    let step = 1. / win.scale_factor();
                    rounded_surface(origin, width, height, DOCK_RADIUS, -1., step, |bounds, coverage| {
                        let mut tint = fill_color;
                        tint.a *= coverage;
                        win.paint_quad(fill(bounds, gpui::source_over_fill(tint)));
                    });
                }
            });
            if BACKDROP_BLUR && blur > 0. {
                paint_left_fringe(origin, width, height, win);
            }
        },
    )
    .absolute()
    .inset_0()
}

/// TranslucentPanelWindow._update_embedded_backdrop: an in-window floating
/// panel's surface, its tint over the blurred scene behind it.
pub(super) fn floating_surface(color: Rgba, blur: f32) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, win, _| {
            let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
            // Per-pixel edge spans never overlap: one draw order for all.
            win.paint_layer(bounds, |win| {
                paint_rounded_backdrop(bounds.origin, width, height, DOCK_RADIUS, 0., color, blur, true, win);
            });
        },
    )
    .absolute()
    .inset_0()
}

fn paint_left_fringe(origin: Point<Pixels>, width: f32, height: f32, win: &mut Window) {
    let radius = DOCK_RADIUS.min(width * 0.5).min(height * 0.5);
    let straight = height - 2. * radius;
    if width > 0. && straight > 0. {
        // One physical pixel against the shell.
        let pixel = 1. / win.scale_factor();
        let start = origin + point(px(-pixel), px(radius));
        let fringe = Bounds::new(start, size(px(pixel), px(straight)));
        win.paint_quad(fill(fringe, gpui::opaque_backdrop_alpha()));
    }
}

/// Paints `gpui::rounded_corners::rounded_spans` at `origin`; wgpu's
/// single-quad `fs_backdrop` reproduces it pixel for pixel.
pub(super) fn rounded_surface(
    origin: Point<Pixels>,
    width: f32,
    height: f32,
    radius: f32,
    first_row: f32,
    step: f32,
    mut paint: impl FnMut(Bounds<Pixels>, f32),
) {
    gpui::rounded_corners::rounded_spans(width, height, radius, first_row, step, |[x, y, w, h], alpha| {
        paint(Bounds::new(origin + point(px(x), px(y)), size(px(w), px(h))), alpha)
    });
}

#[derive(rust_embed::Embed)]
#[folder = "icons/"]
#[include = "*.svg"]
#[include = "*.png"]
#[include = "*.webp"]
struct SceneIcons;

#[derive(rust_embed::Embed)]
#[folder = "mods/icons/"]
#[include = "*.svg"]
struct ModIcons;

#[derive(rust_embed::Embed)]
#[folder = "../../assets/icons/"]
#[include = "*.svg"]
#[include = "*.png"]
struct AssetIcons;

pub struct Icons;
const PLATFORM: &[u8] = if cfg!(target_os = "macos") {
    include_bytes!("../icons/os-macos.svg")
} else if cfg!(windows) {
    include_bytes!("../icons/os-windows.svg")
} else {
    include_bytes!("../icons/os-linux.svg")
};

impl AssetSource for Icons {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        // Inline SVG source (menu icons drawn in code, e.g. split arrows).
        if path.starts_with("<svg") {
            return Ok(Some(Cow::Owned(path.as_bytes().to_vec())));
        }
        if path == "effects/glitter-dot.svg" {
            return Ok(Some(Cow::Borrowed(include_bytes!("../assets/glitter-dot.svg"))));
        }
        if let Some((_, bytes)) = pane_header::ICONS.iter().find(|(key, _)| *key == path) {
            return Ok(Some(Cow::Borrowed(*bytes)));
        }
        if path == "platform.svg" {
            return Ok(Some(Cow::Borrowed(PLATFORM)));
        }
        // Installed clients have no checkout. Resolve bare icon names in the
        // same order on desktop and mobile, including the nested Lucide set.
        // A path may name a folder inside them, as `lucide/circle-check.svg`.
        if path.contains('\\') || path.split('/').any(|part| matches!(part, "" | "." | "..")) {
            return Ok(None);
        }
        Ok(ModIcons::get(path)
            .or_else(|| SceneIcons::get(path))
            .or_else(|| AssetIcons::get(path))
            .or_else(|| AssetIcons::get(&format!("lucide/{path}")))
            .map(|file| file.data))
    }
    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(if path.is_empty() {
            let mut names = vec![
                "platform.svg".into(),
                "zoom-in.svg".into(),
                "keyboard.svg".into(),
                "microphone.svg".into(),
                "stop.svg".into(),
            ];
            names.extend(pane_header::ICONS.iter().map(|(name, _)| (*name).into()));
            names
        } else {
            vec![]
        })
    }
}
use graffitty_client_config::mods::Side;
pub(super) const HANDS: usize = 6;
pub const PANELS: [&str; 7] = [
    "agents",
    "sessions",
    "pane-status",
    "resource-monitor",
    "notifications",
    "messages",
    "hand-gestures",
];
pub const TITLES: [&str; 7] = [
    "Agents",
    "Sessions",
    "Pane Status",
    "Resource Monitor",
    "Notifications",
    "Graffitty messages",
    "Hand Gestures",
];
const SIDES: [Side; 4] = [Side::Left, Side::Right, Side::Top, Side::Bottom];
pub(super) const COMPACT: f32 = bands::COMPACT_WIDTH;

/// A mouse width drag on `side`'s edge: the width shown at the press plus
/// the pointer's travel away from that edge since. A press anywhere on the
/// handle keeps the width; a 1-point jiggle moves it 1 point. The pointer's
/// absolute position would snap it by up to the handle's reach and gap,
/// enough to cross the compact width on a double-click's first press.
fn dragged_width(side: usize, shown: f32, origin: Point<Pixels>, at: Point<Pixels>) -> f32 {
    let delta = at - origin;
    shown + f32::from([delta.x, -delta.x, delta.y, -delta.y][side])
}

/// A sidebar button with a held-finger look. GPUI's hover never answers a
/// finger, and its tap only arrives on lift.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PressButton {
    /// A docked panel header's close button.
    Docked(usize),
    /// An in-window floating panel's close button.
    Inline(usize),
    /// Notifications' "Clear".
    ClearNotifications,
    /// Messages' "Open log".
    OpenLog,
    /// Messages' "Dismiss".
    DismissMessages,
}

/// A finger holding a [`PressButton`]: it shows pressed. A close button
/// turns red with a white glyph; an action button takes its hover look.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ButtonPress {
    pub button: PressButton,
    touch: TouchId,
}

/// One button's view of a raw touch. Every button sees each event.
/// A finger landing on `button` (`over`) presses it. The press ends when that
/// finger slides off `bounds`, lifts or is cancelled, and when a second
/// finger lands anywhere. A contact that only brakes a fling presses nothing.
/// Feedback only: the tap that acts still comes from GPUI's recognizer, and
/// no event is consumed.
pub(super) fn button_press_step(
    press: Option<ButtonPress>,
    button: PressButton,
    bounds: Bounds<Pixels>,
    e: &TouchEvent,
    over: bool,
) -> Option<ButtonPress> {
    match e.phase {
        TouchPhase::Started => match press {
            Some(held) if held.touch != e.id => None,
            // A contact that only stops a fling is no tap.
            None if over && !e.braking => Some(ButtonPress { button, touch: e.id }),
            held => held,
        },
        TouchPhase::Moved => press.filter(|held| held.touch != e.id || held.button != button || bounds.contains(&e.position)),
        TouchPhase::Ended | TouchPhase::Cancelled => press.filter(|held| held.touch != e.id),
        _ => press,
    }
}

/// What a mouse press on a sidebar's edge does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EdgePress {
    /// The first click: a width drag.
    Drag,
    /// The second click of a double-click: fold or unfold.
    Fold,
    /// The first click of the next double-click in the same run.
    Wait,
}

/// The press's role by `click_count`. A double-click again mid-slide counts
/// on (3, 4): every second click folds, so it reverses the slide. A width
/// drag on the run's third click would start from the fold's target, end
/// the slide where a jiggle left it, and the fourth click would fold the
/// same way again instead of reversing.
fn edge_press(click_count: usize) -> EdgePress {
    match click_count {
        0 | 1 => EdgePress::Drag,
        n if n % 2 == 0 => EdgePress::Fold,
        _ => EdgePress::Wait,
    }
}

/// A resize handle a finger can take: a sidebar's edge, or the divider
/// after `panel` in a stack or row.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Handle {
    Width(usize),
    Divider { side: usize, panel: usize, next: usize },
    /// A band row's terminal-facing edge.
    Row { side: usize, row: usize },
}

/// A finger that landed on a resize handle. Past the drag slop it takes the
/// contact from GPUI's recognizer and resizes from the rendered size; a tap
/// stays a click, so a double tap on a sidebar's edge still folds.
#[derive(Clone, Copy)]
struct HandleTouch {
    handle: Handle,
    id: TouchId,
    start: Point<Pixels>,
    /// The handle's stored sizes when the finger landed (cancel restores these).
    before: (f32, f32),
    /// The handle's clamped on-screen size when the finger landed (dragging starts here).
    shown: f32,
    dragging: bool,
}

#[derive(Clone, Copy)]
enum Drag {
    /// A sidebar's or band's edge: its stored width when the press began
    /// (Escape puts it back), where the press began, and the width shown
    /// then. The edge follows the pointer's travel from there
    /// ([`dragged_width`]), as a finger's does.
    Width { side: usize, before: f32, origin: Point<Pixels>, shown: f32 },
    /// A panel, where the press began, whether a click without movement folds
    /// it, and the owning touch contact when started by finger.
    Panel(usize, Point<Pixels>, bool, Option<TouchId>),
    /// The mouse moves or resizes an in-window floating panel
    /// (`DockLayout::grab`).
    Inline,
    /// The status line's body, where the press began, whether it was
    /// at the top: it moves between the top and bottom bands, and the owning
    /// touch contact `(id, dragging)` when started by finger (pending until
    /// travel reaches 8 pt so taps still reach status-line buttons).
    Status(Point<Pixels>, bool, Option<(TouchId, bool)>),
    /// The divider after `panel` in a sidebar's stack or a band's row: it
    /// moves weight between `panel` and `next` (DockableListPanel's
    /// "height" / "band_weight" resize). Their weights when the press began.
    Divider { side: usize, panel: usize, next: usize, origin: Point<Pixels>, weights: (f32, f32) },
    /// A band row's edge ("band_height"), and the row's height when the press began.
    Row { side: usize, row: usize, origin: Point<Pixels>, height: f32 },
}

impl Drag {
    fn mouse_owned(self) -> bool {
        !matches!(self, Self::Panel(_, _, _, Some(_)) | Self::Status(_, _, Some(_)))
    }
}

/// ListDockSpace._saved: the docks, each panel keyed by its persistence key
/// (`panel:<folder>` for a configured mod), so a changed mod list keeps
/// every other panel's place.
#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Preferences {
    /// Each side's docked panels, in order.
    columns: [Vec<String>; 4],
    widths: [f32; 4],
    expanded: [f32; 4],
    #[serde(default)]
    sessions_closed: bool,
    /// The band the status line was dragged to; `None` keeps the mod's place.
    #[serde(default)]
    status_top: Option<bool>,
    /// Whether the user left the status line open; `None` keeps the mod's `open`.
    #[serde(default)]
    status_open: Option<bool>,
    #[serde(default = "natural")]
    status_scale: f32,
    /// Magnification of each mod's overlays, by mod name.
    #[serde(default)]
    overlay_scales: BTreeMap<String, f32>,
    /// The top and bottom bands' row heights (ListDockSpace.band_rows).
    #[serde(default)]
    band_rows: [Vec<f32>; 2],
    #[serde(default)]
    panels: BTreeMap<String, SavedPanel>,
}

/// One panel's saved state.
#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct SavedPanel {
    #[serde(default)]
    folded: bool,
    #[serde(default)]
    floating: Option<[f32; 4]>,
    /// Its magnification.
    #[serde(default = "natural")]
    scale: f32,
    /// Where it was docked when closed ([`Closed`]).
    #[serde(default)]
    closed: Option<Closed>,
    /// Its window bounds when it was closed while floating: it opens
    /// floating there again (PanelWindow.default_dock_side).
    #[serde(default)]
    closed_floating: Option<[f32; 4]>,
    /// Its share of its stack or row.
    #[serde(default = "natural")]
    weight: f32,
    /// Its band row, top to bottom.
    #[serde(default)]
    row: usize,
    /// Whether it was open (ListDockSpace._saved "open").
    #[serde(default)]
    open: bool,
}

/// ListDockSpace.save_layout for a closed panel: its side and place there,
/// so reopening returns it (`restore_panel`).
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Closed {
    side: usize,
    order: usize,
    /// In a band: its row, whether that row was its own, and the row's height.
    #[serde(default)]
    row: usize,
    #[serde(default)]
    own_row: bool,
    #[serde(default)]
    height: f32,
}

fn natural() -> f32 {
    1.
}

/// The configured `[mods.X]` panels and bars beyond the built-in ones, in
/// the mods' order (ListDockSpace.restore_open walks `mod_order`).
pub(super) fn user_panels(mods: &graffitty_client_config::mods::Registry) -> Vec<String> {
    use graffitty_client_config::mods::Host;
    let order = graffitty_client_config::mods::order(mods).unwrap_or_else(|_| mods.keys().cloned().collect());
    order
        .into_iter()
        .filter(|name| !PANELS.contains(&name.as_str()) && name != "status-line")
        .filter(|name| {
            mods.get(name).is_some_and(|m| matches!(m.host, Some(Host::Panel | Host::Bar)) && m.enabled != Some(false))
        })
        .collect()
}

/// Every dock panel's mod name: the built-ins, then [`user_panels`].
fn panel_names(mods: &graffitty_client_config::mods::Registry) -> Vec<String> {
    PANELS.iter().map(|&name| name.to_owned()).chain(user_panels(mods)).collect()
}

/// ListDockSpace's persistence key for a panel.
fn persistence_key(name: &str) -> String {
    match name {
        "notifications" | "messages" => name.into(),
        _ => graffitty_client_config::mods::persistence_key(name),
    }
}

/// PanelWindow.SCALE_STEP and ListDockSpace.MIN_SCALE / MAX_SCALE.
const SCALE_STEP: f32 = 0.1;
const MIN_SCALE: f32 = 0.5;
const MAX_SCALE: f32 = 3.0;
/// ListDockSpace.COLLAPSED_WIDTH: a folded sidebar's rail is as narrow
/// as a drag can make it.
const COLLAPSED: f32 = bands::COLLAPSED_WIDTH;

/// DockableListPanel.apply_scale: the title row's height at a magnification.
fn header_height(scale: f32) -> f32 {
    (20. * scale).round()
}

/// PanelWindow.zoom_step: +1 larger, -1 smaller, 0 natural size; clamped
/// and snapped to hundredths.
fn zoom_scale(scale: f32, direction: i32) -> f32 {
    let next = if direction == 0 { 1. } else { scale + SCALE_STEP * direction as f32 };
    (next.clamp(MIN_SCALE, MAX_SCALE) * 100.).round() / 100.
}

/// A saved magnification, or the natural size for a broken one.
fn restored_scale(scale: f32) -> f32 {
    if scale.is_finite() { scale.clamp(MIN_SCALE, MAX_SCALE) } else { 1. }
}

/// What the font size keys resize under the pointer.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum ZoomTarget {
    Panel(usize),
    StatusLine,
    /// The overlays of this mod.
    Overlay(String),
}

/// The magnification step a font size key asks for.
pub(super) fn zoom_direction(k: &Keystroke, bindings: &graffitty_client_config::bindings::ResolvedBindings) -> Option<i32> {
    use graffitty_client_config::bindings::{Action, Shortcut};
    match bindings.action_for(&Shortcut { prefix: false, chord: crate::commands::key_chord(k) })? {
        Action::IncreaseFontSize => Some(1),
        Action::DecreaseFontSize => Some(-1),
        Action::ResetFontSize => Some(0),
        _ => None,
    }
}

/// Whether mod `name` is placed after the status line, directly or behind
/// another mod that is.
fn follows_status(mods: &graffitty_client_config::mods::Registry, name: &str) -> bool {
    let after = |name: &str| mods.get(name).and_then(|spec| spec.after.as_deref());
    // `mods::order` rejects cycles; the bound only guards an unchecked registry.
    std::iter::successors(after(name), |&name| after(name)).take(mods.len()).any(|name| name == "status-line")
}

struct Detached {
    /// Its own window, or `None` drawn inside the workspace window: the
    /// touch profile, where a window covers the whole screen. The bounds
    /// are then in the body's points, below the tab bar; otherwise on the
    /// desktop.
    window: Option<WindowHandle<FloatingPanel>>,
    home: usize,
    bounds: Rc<std::cell::Cell<[f32; 4]>>,
}

/// A panel window `float_panel` scheduled but has not opened yet. Saves in
/// between record the panel as floating at `bounds`, as it will be (5.H9).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Opening {
    /// The side it is docked on and floats from.
    side: usize,
    bounds: [f32; 4],
    /// A save has written it as floating.
    recorded: bool,
}

fn rectangle(b: Bounds<Pixels>) -> [f32; 4] {
    [
        b.origin.x.into(),
        b.origin.y.into(),
        b.size.width.into(),
        b.size.height.into(),
    ]
}

pub struct DockLayout {
    pub gap: f32,
    center_width: f32,
    columns: [Vec<usize>; 4],
    /// Each panel's mod name, by panel ID: [`PANELS`], then [`user_panels`].
    names: Vec<String>,
    /// Whether each panel was open in the restored docks, if they knew it.
    saved_open: Vec<Option<bool>>,
    floating: Vec<Option<Detached>>,
    /// Scheduled panel windows, by panel ([`Opening`]).
    opening: std::collections::BTreeMap<usize, Opening>,
    /// A settled window left the saved docks behind the shown ones.
    opening_owed: bool,
    /// DockableWindow._native_rect: where each panel last floated, kept
    /// when it docks or closes so the next float reuses it.
    last_floating: Vec<Option<[f32; 4]>>,
    widths: [f32; 4],
    expanded: [f32; 4],
    folded: Vec<bool>,
    /// Each panel's magnification; see [`zoom_scale`].
    pub(super) scales: Vec<f32>,
    /// A configured bar's preferred height before magnification
    /// (PanelWindow's preferred_size.y, else MIN_BAND_HEIGHT); `None` for
    /// any other panel.
    bars: Vec<Option<f32>>,
    /// Whether each panel is placed after the status line ([`follows_status`]).
    after_status: Vec<bool>,
    /// Where each panel was last painted in this window, title row included.
    areas: Vec<Rc<std::cell::Cell<Bounds<Pixels>>>>,
    status_area: Rc<std::cell::Cell<Bounds<Pixels>>>,
    /// Each panel's share of its stack or row (DockableListPanel.weight).
    weights: Vec<f32>,
    /// Each band panel's row, top to bottom ([`bands`]).
    rows: Vec<usize>,
    /// The top and bottom bands' row heights, by row.
    band_rows: [Vec<f32>; 2],
    drag: Option<Drag>,
    /// The columns as they were when a panel drag began. While it moves, the
    /// dock shows the panel in the slot a drop would give it.
    settled: Option<Placement>,
    /// The floating panel window our pointer loop is moving: it previews
    /// the dock slot under the pointer and docks there on release.
    moving: Option<FloatingMove>,
    /// Another `Desktop` window currently previewing a floating panel dragged
    /// from this window (`DockableListPanel.preview_space` across windows).
    cross_preview: Option<WindowHandle<Desktop>>,
    closed_sessions: Option<(usize, Option<[f32; 4]>)>,
    /// Where each closed panel was docked; the sessions and messages panels
    /// keep their own (`closed_sessions`, `closed_messages`).
    closed: Vec<Option<Closed>>,
    /// Panels closed while floating: they open floating again, at
    /// `last_floating` (PanelWindow.default_dock_side). The sessions,
    /// messages and notifications panels keep their own close.
    closed_floating: Vec<bool>,
    /// Where the messages panel goes when it next opens: its side, and its
    /// window bounds when it was floating. Graffitty docks it at the
    /// bottom.
    closed_messages: (usize, Option<[f32; 4]>),
    pub hidden: bool,
    /// ListDockSpace.compact_keyboard_bands: a landscape keyboard hides the
    /// top and bottom bands and the status line until room returns.
    pub compact_keyboard_bands: bool,
    pub status_top: bool,
    /// The status line was dragged to its band (saved with the docks).
    status_moved: bool,
    /// The user's own choice to show or close the status line (saved with the docks).
    status_open: Option<bool>,
    /// The status line's height before magnification.
    status_natural: f32,
    pub(super) status_scale: f32,
    /// Its height on screen, 0 while closed ([`DockLayout::show_status`]).
    pub status_height: f32,
    pub(super) overlay_scales: BTreeMap<String, f32>,
    /// The touch profile: floating panels stay in the workspace window and
    /// empty edges take a drop 56 points out.
    touch: bool,
    /// The in-window floating panel a finger or the mouse moves or resizes.
    grab: Option<inline::Grab>,
    /// A finger on a resize handle ([`HandleTouch`]).
    width_touch: Option<HandleTouch>,
    /// The sidebar button a finger holds ([`button_press_step`]).
    button_press: Option<ButtonPress>,
    /// In-window floating panels, bottom to top.
    raised: Vec<usize>,
    /// Cmd+B motion of the docked panels and status bar toward their edges.
    pub slide: Option<Slide>,
    /// The workspace image Cmd+B shows until the final layout is ready.
    pub freeze: Option<super::dock_slide::Freeze>,
}

/// Where a slide starts, resolved against the shown insets on its first frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SlideStart {
    Shown,
    Collapsed,
    At([f32; 4]),
}

impl SlideStart {
    /// The insets this point stands for, `shown` being the reservation
    /// while shown.
    pub fn insets(self, shown: [f32; 4]) -> [f32; 4] {
        match self {
            SlideStart::Shown => shown,
            SlideStart::Collapsed => [0.; 4],
            SlideStart::At(v) => v,
        }
    }
}

/// DockVisibilityTransition, on the shared `motion::DockSlide` path:
/// each edge accelerates when hiding and slows as it opens.
pub struct Slide {
    pub hidden: bool,
    start: SlideStart,
    /// When the docks began to move, the reservation they slide to, the
    /// path, and its clock (a hitch advances it by at most one late frame).
    began: Option<(std::time::Instant, [f32; 4], DockSlide, SlideClock)>,
    /// Whether the docks wait for the workspace's reflow.
    hold: SlideHold,
    /// A sidebar fold (double-click on its gap): the reservation the
    /// workspace keeps for the capture frame. The slide ends at the docks'
    /// new reservation.
    fold: Option<[f32; 4]>,
    /// Whether this slide refits the workspace (`frames_main()` at toggle time).
    /// Away from Main View only the panels move; the workspace and background
    /// stay pinned to their exact screen coordinates.
    moves_workspace: bool,
    /// Whether this slide originally owned Main View and later gave up
    /// workspace motion (`release_workspace`). Distinguishes a released hold
    /// from a fresh panel-only toggle before the first rendered frame.
    workspace_released: bool,
    /// Main View's placement when the docks began to move: carried over from
    /// a reversed slide, else resolved on the first moving frame.
    from: std::cell::Cell<Option<SlidePlacement>>,
    /// Main View's placement on the latest moving frame.
    last: std::cell::Cell<Option<SlidePlacement>>,
}

/// A toggle never presents a half-updated workspace: the screen keeps its
/// frame until the reflow for the new reservation is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlideHold {
    /// The toggle's first frame: the reservation, projection and server area
    /// stay as on screen while that frame keeps an image of the workspace.
    Capture,
    /// The new reservation applies; the image shows and the clock waits.
    Wait,
    /// The docks move over the live workspace.
    Off,
}

use graffitty_workspace_core::motion::{DockSlide, Placement as SlidePlacement, SlideClock};

impl Slide {
    pub fn new(hidden: bool, start: SlideStart, hold: SlideHold, moves_workspace: bool) -> Self {
        Self {
            hidden,
            start,
            began: None,
            hold,
            fold: None,
            moves_workspace,
            workspace_released: false,
            from: Default::default(),
            last: Default::default(),
        }
    }
    /// `play_to`: one sidebar folds to its rail or unfolds. `from`: the
    /// reservation the workspace is laid out for now.
    fn fold(start: SlideStart, from: [f32; 4], hold: SlideHold, moves_workspace: bool) -> Self {
        Self { fold: Some(from), ..Self::new(false, start, hold, moves_workspace) }
    }
    /// Reverses `previous`: Main View continues from the placement it
    /// showed last, so nothing jumps.
    pub fn after(self, previous: Option<&Slide>) -> Self {
        self.from.set(previous.and_then(|slide| slide.last.get()));
        self
    }
    /// Main View's placement when the docks began to move; `rest` resolves
    /// it once for a slide that starts from rest.
    pub fn placement_from(&self, rest: impl FnOnce() -> SlidePlacement) -> SlidePlacement {
        let from = self.from.get().unwrap_or_else(rest);
        self.from.set(Some(from));
        from
    }
    /// Records Main View's placement on this frame.
    pub fn showed(&self, placement: SlidePlacement) {
        self.last.set(Some(placement));
    }
    pub fn moves_workspace(&self) -> bool {
        self.moves_workspace
    }
    /// The user took the camera mid-slide: from here only the panels move,
    /// and a reversal never continues the placement shown before.
    pub fn release_workspace(&mut self) {
        self.workspace_released = true;
        self.moves_workspace = false;
        self.last.set(None);
    }
    pub fn workspace_released(&self) -> bool {
        self.workspace_released
    }
    pub fn is_fold(&self) -> bool {
        self.fold.is_some()
    }
    /// The reservation the workspace is framed for when this slide begins
    /// (the previous toggle's target); the capture frame lays it out.
    pub fn on_screen_layout(&self, shown: [f32; 4]) -> [f32; 4] {
        // Cmd+B: the previous toggle's target, shown when now hiding.
        self.fold.unwrap_or(if self.hidden { shown } else { [0.; 4] })
    }
    /// True until the docks' clock starts.
    pub fn fresh(&self) -> bool {
        self.began.is_none()
    }
    pub fn hold(&self) -> SlideHold {
        self.hold
    }
    /// True on the toggle's capture frame: the docks still reserve what
    /// the screen shows.
    pub fn holding(&self) -> bool {
        self.hold == SlideHold::Capture
    }
    pub fn set_hold(&mut self, hold: SlideHold) {
        self.hold = hold;
    }
    /// The insets this slide began from, `shown` being the reservation
    /// while shown.
    pub fn start_insets(&self, shown: [f32; 4]) -> [f32; 4] {
        self.start.insets(shown)
    }
    /// The visual insets at `now`, or None once the docks have arrived.
    /// While held the docks stay at the start and the clock waits.
    pub fn visual(&mut self, shown: [f32; 4], now: std::time::Instant) -> Option<[f32; 4]> {
        let target = if self.hidden { [0.; 4] } else { shown };
        let start = self.start.insets(shown);
        if self.hold != SlideHold::Off {
            return Some(start);
        }
        if self.began.as_ref().is_none_or(|(_, s, _, _)| *s != shown) {
            if self.began.is_some() {
                // The window resized mid-slide; Graffitty ends the slide
                // there.
                return None;
            }
            self.began = Some((now, shown, DockSlide::new(start, target), SlideClock::new(0.)));
        }
        let (began, _, path, clock) = self.began.as_mut()?;
        let seconds = clock.tick(now.saturating_duration_since(*began).as_secs_f64());
        (!path.finished(seconds)).then(|| path.sample(seconds))
    }
    /// Where the docks are on screen: the path at the time the last drawn
    /// frame sampled. A reversal starts here, so nothing jumps; a query never
    /// advances the clock or reads past the frame on screen.
    pub fn current(&self) -> SlideStart {
        let Some((_, _, path, clock)) = &self.began else { return self.start };
        SlideStart::At(path.sample(clock.elapsed()))
    }
}

impl DockLayout {
    fn touch_owns_pointer(&self) -> bool {
        self.width_touch.is_some()
            || self.grab.is_some_and(|grab| grab.contact.is_some())
            || self.drag.is_some_and(|drag| !drag.mouse_owned())
    }

    pub(super) fn status_line_visible(&self) -> bool {
        !self.hidden && self.status_height > 0.
    }

    /// Whether the status line is drawn: shown, and not given way to a
    /// landscape keyboard ([`Self::compact_keyboard_bands`]).
    pub(super) fn status_line_drawn(&self, sliding: bool) -> bool {
        !self.compact_keyboard_bands && if sliding { self.status_height > 0. } else { self.status_line_visible() }
    }

    fn show_status(&mut self, shown: bool) {
        self.status_height = if shown { (self.status_natural * self.status_scale).round() } else { 0. };
    }

    /// The saved magnification, and the user's choice to show or close it.
    fn restore_status(&mut self, prefs: &Preferences, enabled: bool) {
        self.status_scale = restored_scale(prefs.status_scale);
        self.status_open = prefs.status_open;
        self.show_status(enabled && prefs.status_open.unwrap_or(self.status_height > 0.));
    }

    pub(super) fn overlay_scale(&self, name: &str) -> f32 {
        self.overlay_scales.get(name).copied().unwrap_or(1.)
    }

    /// The status line or mod panel drawn at `at`, floating ones first. A
    /// panel counts whole: its title row, folded or not.
    fn zoom_target_at(&self, at: Point<Pixels>) -> Option<ZoomTarget> {
        let on = |panel: &usize| mod_panel::mod_index(*panel).is_some() && self.areas[*panel].get().contains(&at);
        if let Some(panel) = self.inline_order().into_iter().rev().find(|panel| self.areas[*panel].get().contains(&at)) {
            return on(&panel).then_some(ZoomTarget::Panel(panel));
        }
        if self.status_area.get().contains(&at) {
            return Some(ZoomTarget::StatusLine);
        }
        self.columns.iter().flatten().copied().find(on).map(ZoomTarget::Panel)
    }

    fn status_side(&self) -> usize {
        if self.status_top { 2 } else { 3 }
    }

    /// The panels in band rows beyond the status line, at the window edge:
    /// those placed after it, and Messages alone in the band.
    fn beyond_status(&self) -> Vec<usize> {
        let side = self.status_side();
        if self.status_height <= 0. {
            return Vec::new();
        }
        let mut rows = self.placement().rows_of(side);
        if side == 3 {
            rows.reverse();
        }
        let kinds: Vec<EdgeRow> = rows.iter().map(|row| {
            // Rows run downward, so after a top status line is already inside it.
            let follows = |&panel: &usize| side == 3 && self.after_status[panel];
            if row.iter().all(|&panel| panel == MESSAGES) {
                EdgeRow::Lone
            } else if row.iter().all(|panel| *panel == MESSAGES || follows(panel)) {
                EdgeRow::Follows
            } else {
                EdgeRow::Inner
            }
        }).collect();
        rows.truncate(rows_beyond_status(&kinds));
        rows.concat()
    }

    /// How far the status line stands from its window edge, beyond the gap:
    /// the extent of the rows beyond it.
    pub(super) fn status_offset(&self, insets: [f32; 4]) -> f32 {
        let beyond = self.beyond_status();
        if beyond.is_empty() {
            return 0.;
        }
        let side = self.status_side();
        let room = (insets[side] - self.status_room(side)).max(0.);
        self.strips(side, room - self.gap)
            .iter()
            .filter(|(row, ..)| row.iter().all(|panel| beyond.contains(panel)))
            .map(|(_, offset, length, _)| offset + length + self.gap)
            .fold(0., f32::max)
            .min(room)
    }

    /// The status line's reservation in `side`'s band.
    fn status_room(&self, side: usize) -> f32 {
        if side == self.status_side() && self.status_height > 0. { self.status_height + self.gap } else { 0. }
    }

    /// `float_panel` scheduled `panel`'s window, floating from `side`.
    pub(super) fn begin_opening(&mut self, panel: usize, side: usize, bounds: [f32; 4]) {
        self.opening.insert(panel, Opening { side, bounds, recorded: false });
    }

    /// A save is writing every scheduled window as floating.
    fn record_openings(&mut self) {
        for opening in self.opening.values_mut() {
            opening.recorded = true;
        }
    }

    /// `panel`'s scheduled window opened, failed to open or was no longer
    /// wanted. True when the docks must be saved now: once, after the last
    /// scheduled window, and only if the saved docks differ from the shown
    /// ones (an opened window never saved, or a saved one that did not open).
    pub(super) fn settle_opening(&mut self, panel: usize, opened: bool) -> bool {
        let recorded = self.opening.remove(&panel).is_some_and(|o| o.recorded);
        self.opening_owed |= opened != recorded;
        self.opening.is_empty() && std::mem::take(&mut self.opening_owed)
    }

    /// Closes the floating panels' windows. The saved docks open them again.
    pub(super) fn close_windows(&mut self, cx: &mut App) {
        let windows: Vec<_> = self.floating.iter_mut().filter_map(|f| f.take()?.window).collect();
        cx.defer(move |cx| {
            for window in windows {
                let _ = window.update(cx, |_, win, _| win.remove_window());
            }
        });
    }

    /// Ends `panel`'s floating, remembering its rect for the next float.
    fn take_floating(&mut self, panel: usize) -> Option<Detached> {
        let detached = self.floating[panel].take()?;
        self.last_floating[panel] = Some(detached.bounds.get());
        Some(detached)
    }

    /// Whether `panel` floats again once closed floating. Notifications
    /// docks right (NotificationsWindow); sessions and messages keep their
    /// own closed place.
    fn floats_again(&self, panel: usize) -> bool {
        panel != SESSIONS && panel != MESSAGES && self.name(panel) != "notifications"
    }

    /// DockableWindow._close_panel for a floating panel: it stops floating
    /// and, as ListDockSpace saves `"side": ""`, opens floating next time.
    fn close_floating_panel(&mut self, panel: usize) -> Option<Detached> {
        let detached = self.take_floating(panel)?;
        if self.floats_again(panel) {
            self.closed_floating[panel] = true;
            self.closed[panel] = None;
        }
        Some(detached)
    }

    /// ListDockSpace.restore_panel's floating half: each panel saved closed
    /// while floating floats again at its saved bounds.
    fn restore_closed_floating(&mut self, prefs: &Preferences) {
        for i in 0..self.panel_count() {
            let rect = prefs.panels.get(&self.key(i)).and_then(|p| p.closed_floating).filter(|r| {
                r.iter().all(|v| v.is_finite()) && r[2] > 0. && r[3] > 0. && !self.panel_open(i) && self.floats_again(i)
            });
            self.closed_floating[i] = rect.is_some();
            if rect.is_some() {
                self.last_floating[i] = rect;
                self.closed[i] = None;
            }
        }
    }

    /// ListDockSpace.save_layout for a docked panel about to close: its
    /// order on `side` and, in a band, its row, whether the row was its
    /// own, and that row's height.
    fn closing_place(&self, panel: usize, side: usize) -> Closed {
        let order = self.columns[side].iter().position(|&id| id == panel).unwrap_or(0);
        let mut closed = Closed { side, order, row: 0, own_row: false, height: 0. };
        if side >= 2 {
            let p = self.placement();
            let rows = p.rows_of(side);
            closed.row = rows.iter().position(|r| r.contains(&panel)).unwrap_or(0);
            closed.own_row = rows.get(closed.row).is_some_and(|r| r.len() == 1);
            closed.height = p.heights_of(side).get(closed.row).copied().unwrap_or(DEFAULT_ROW_HEIGHT);
        }
        closed
    }

    /// ListDockSpace.restore_panel: back where it was closed, at the
    /// sidebar's stored width; in a band, its own row comes back where it
    /// was, or it joins the row it was in.
    fn reopen_at(&mut self, panel: usize, closed: Closed) {
        let mut p = self.placement();
        if closed.side < 2 {
            let column = &mut p.columns[closed.side];
            column.insert(closed.order.min(column.len()), panel);
        } else {
            let count = p.rows_of(closed.side).len();
            if closed.own_row || count == 0 {
                p.insert_row(panel, closed.side, closed.row.min(count), closed.height.max(MIN_BAND_HEIGHT));
            } else {
                p.join_row(panel, closed.side, closed.row.min(count - 1), usize::MAX);
            }
        }
        self.place(p);
    }

    /// The default side (from `DockLayout::new`'s columns) of mod panel
    /// `id` when `prefs` has no entry for it at all. A saved entry, open or
    /// explicitly closed, wins; so does a place the saved columns gave it.
    fn unsaved_default(&self, id: usize, prefs: &Preferences, placed: &std::collections::BTreeSet<usize>, is_mod: bool) -> Option<usize> {
        if !is_mod || placed.contains(&id) || prefs.panels.contains_key(&self.key(id)) {
            return None;
        }
        self.columns.iter().position(|c| c.contains(&id))
    }

    pub(super) fn push_panel(&mut self, panel: usize, side: usize) {
        if !self.panel_open(panel) {
            self.columns[side.min(3)].push(panel);
        }
    }

    pub(super) fn remove_panel(&mut self, panel: usize) -> Option<usize> {
        let side = self.columns.iter().position(|c| c.contains(&panel))?;
        if side < 2 {
            self.columns[side].retain(|&id| id != panel);
        } else {
            let mut placement = self.placement();
            placement.remove(panel);
            self.place(placement);
        }
        Some(side)
    }

    pub(super) fn docked_panels(&self) -> Vec<(usize, usize)> {
        self.columns
            .iter()
            .enumerate()
            .flat_map(|(side, col)| col.iter().map(move |&panel| (panel, side)))
            .collect()
    }

    pub(super) fn panel_key(&self, panel: usize) -> String {
        self.key(panel)
    }

    pub(super) fn panel_by_key(&self, key: &str) -> Option<usize> {
        self.panel_id(key)
    }

    pub(super) fn has_any_docked(&self) -> bool {
        self.columns.iter().any(|c| !c.is_empty())
    }

    pub(super) fn clear_preview(&mut self, panel: usize) -> bool {
        if let Some(settled) = self.settled.take() {
            self.show_slot(panel, None, &settled)
        } else {
            false
        }
    }

    pub(super) fn commit_preview(&mut self, panel: usize) -> bool {
        let previewed = self.previewing(panel);
        self.settled = None;
        if previewed {
            self.hidden = false;
        }
        previewed
    }

    pub fn new(settings: &graffitty_client_config::config::Resolved, touch: bool) -> Self {
        Self::for_window(settings, touch, false)
    }

    pub(super) fn for_window(settings: &graffitty_client_config::config::Resolved, touch: bool, monitor_peer: bool) -> Self {
        let names = panel_names(&settings.mods);
        let count = names.len();
        let mut layout = Self {
            gap: settings.settings.tiling.as_ref().and_then(|t| t.gap).unwrap_or(8.).clamp(0., 128.) as f32,
            center_width: bands::center_minimum(touch),
            columns: Default::default(),
            names: names.clone(),
            saved_open: vec![None; count],
            floating: (0..count).map(|_| None).collect(),
            opening: Default::default(),
            opening_owed: false,
            last_floating: vec![None; count],
            widths: [COLLAPSED, COLLAPSED, 220., 220.],
            expanded: [300.; 4],
            folded: vec![false; count],
            scales: vec![1.; count],
            bars: names
                .iter()
                .enumerate()
                .map(|(i, name)| {
                    let spec = settings.mods.get(name).filter(|_| i >= PANELS.len())?;
                    (spec.host == Some(graffitty_client_config::mods::Host::Bar)).then(|| {
                        let preferred = match (spec.size, spec.place) {
                            (Some(size), Some(Side::Top | Side::Bottom)) => size as f32,
                            (Some(_), Some(Side::Left | Side::Right)) => 560.,
                            _ => 0.,
                        };
                        if preferred > 0. { preferred } else { MIN_BAND_HEIGHT }
                    })
                })
                .collect(),
            after_status: names.iter().map(|name| follows_status(&settings.mods, name)).collect(),
            areas: (0..count).map(|_| Default::default()).collect(),
            status_area: Default::default(),
            weights: vec![1.; count],
            rows: vec![0; count],
            band_rows: Default::default(),
            drag: None,
            settled: None,
            moving: None,
            cross_preview: None,
            closed_sessions: None,
            closed: vec![None; count],
            closed_floating: vec![false; count],
            closed_messages: (3, None),
            hidden: false,
            compact_keyboard_bands: false,
            status_top: false,
            status_moved: false,
            status_open: None,
            status_natural: 28.,
            status_scale: 1.,
            status_height: 0.,
            overlay_scales: Default::default(),
            touch,
            grab: None,
            width_touch: None,
            button_press: None,
            raised: Vec::new(),
            slide: None,
            freeze: None,
        };
        // Before the panels: one may be placed after it.
        if let Some(spec) = settings.mods.get("status-line")
            && spec.enabled != Some(false)
        {
            layout.status_top = spec.place == Some(Side::Top);
            layout.status_natural = spec.size.unwrap_or(28.) as f32;
            layout.show_status(spec.open != Some(false));
        }
        if monitor_peer { return layout; }
        for (i, name) in names.iter().enumerate() {
            if let Some(spec) = settings.mods.get(name)
                && spec.open != Some(false)
                && spec.enabled != Some(false)
                // A panel placed nowhere, built-in or configured, opens as a
                // window (PanelWindow.default_dock_side); see `open_user_panels`.
                && !floats_by_default(spec)
            {
                let side = SIDES
                    .iter()
                    .position(|s| Some(*s) == spec.place)
                    .unwrap_or(0);
                if name == "pane-status" && side < 2 {
                    layout.attach_pane_status_sidebar(i, side, spec.size);
                } else if side >= 2 {
                    layout.dock_band_after(i, side, spec.size.map_or(DEFAULT_ROW_HEIGHT, |s| s as f32), false, spec.after.as_deref());
                } else {
                    layout.attach_configured_sidebar(i, side, spec.size, spec.after.as_deref());
                }
            }
        }
        layout
    }

    fn attach_configured_sidebar(&mut self, index: usize, side: usize, size: Option<f64>, after: Option<&str>) {
        // Only the first panel sets the rail and its expanded width.
        if self.columns[side].is_empty() {
            if let Some(size) = size {
                self.expanded[side] = size as f32;
            }
            self.widths[side] = COLLAPSED;
        }
        self.push_side(index, side, after);
    }

    fn attach_pane_status_sidebar(&mut self, index: usize, side: usize, preferred: Option<f64>) {
        // A pane joining an occupied sidebar shares its current width.
        if self.columns[side].is_empty() && self.widths[side] < COMPACT
            && let Some(width) = preferred
        {
            self.expanded[side] = width as f32;
        }
        self.columns[side].push(index);
    }

    /// A sidebar's width follows the pressed mouse or a finger past its
    /// slop. Main reflows live, one offer at a time, and keeps each TUI's
    /// content until its repaint (`sync_main_size`). The mouse counts too:
    /// otherwise every move resized the terminals before the last reflow
    /// landed, and a TUI flashed blank rows and gaps.
    /// A finger or the mouse drags a dock's edge or a divider in it.
    pub(super) fn resizing(&self) -> bool {
        self.width_touch.is_some()
            || matches!(self.drag, Some(Drag::Width { .. } | Drag::Row { .. } | Drag::Divider { .. }))
    }

    pub(super) fn dragging_sidebar_width(&self) -> bool {
        matches!(self.drag, Some(Drag::Width { side: 0 | 1, .. }))
            || matches!(self.width_touch, Some(HandleTouch {
                handle: Handle::Width(0 | 1), dragging: true, ..
            }))
    }

    /// Whether a finger holds `button` ([`button_press_step`]).
    pub(super) fn button_pressed(&self, button: PressButton) -> bool {
        self.button_press.is_some_and(|press| press.button == button)
    }

    pub fn insets(&self, width: f32, height: f32) -> [f32; 4] {
        // Capture the old layout. DockFrame::offer_area sends the final size.
        if let Some(slide) = self.slide.as_ref().filter(|s| s.holding())
            && let Some(from) = slide.fold
        {
            return from;
        }
        if self.hidden != self.slide.as_ref().is_some_and(Slide::holding) {
            return [0.; 4];
        }
        self.shown_insets(width, height)
    }

    /// The docks' edges on screen: a slide's last drawn edges, else
    /// `insets`. The canvas the pointer sees ends here (`on_canvas`), also
    /// while docks still slide toward their final reservation.
    pub fn on_screen_insets(&self, width: f32, height: f32) -> [f32; 4] {
        match self.slide.as_ref() {
            Some(slide) => slide.current().insets(self.shown_insets(width, height)),
            None => self.insets(width, height),
        }
    }

    /// The reservation the docks take while shown, hidden or not.
    pub fn shown_insets(&self, width: f32, height: f32) -> [f32; 4] {
        let bands = !self.compact_keyboard_bands;
        let sides: [bool; 4] = std::array::from_fn(|side| !self.columns[side].is_empty() && (side < 2 || bands));
        let mut result = [0.; 4];
        let status_side = if self.status_top { 2 } else { 3 };
        if self.status_height > 0. && bands {
            result[status_side] = self.status_height + self.gap;
        }
        let (left_col, right_col) = bands::sidebar_column_rects(
            BandRect::new(0., 0., width, height),
            sides[0],
            sides[1],
            self.widths[0],
            self.widths[1],
            self.center_width,
            self.gap,
        );
        if sides[0] {
            result[0] = left_col.width + self.gap;
        }
        if sides[1] {
            result[1] = right_col.width + self.gap;
        }
        let available = (height - result[2] - result[3]).max(0.);
        let minimums: [f32; 4] = std::array::from_fn(|side| if side >= 2 && sides[side] { self.band_minimum(side) } else { 0. });
        let both = minimums[2] + minimums[3];
        let mut remaining = (available - MIN_HEIGHT).max(both).min(available);
        for side in 2..4 {
            if sides[side] {
                // The top band leaves the bottom one its minimum; when both
                // minimums do not fit, they share what there is by minimum.
                let limit = if side == 2 && sides[3] {
                    if both > remaining { remaining * minimums[2] / both } else { remaining - minimums[3] }
                } else {
                    remaining
                };
                let size = bands::rows_total(&self.band_heights(side, true), self.gap);
                let extent = (size + self.gap).min(limit);
                result[side] += extent;
                remaining -= extent;
            }
        }
        result
    }

    /// True when this window renders panel `id` itself (docked or inline floating).
    pub(super) fn panel_visible_in_window(&self, id: usize) -> bool {
        self.panel_visible(id)
            && !self.folded[id]
            && self.floating[id].as_ref().is_none_or(|f| f.window.is_none())
    }

    /// True when this window renders the Sessions panel itself (docked or inline floating).
    pub(super) fn sessions_visible_in_window(&self) -> bool {
        self.panel_visible_in_window(SESSIONS)
    }

    pub fn panel_visible(&self, id: usize) -> bool {
        !self.hidden && self.panel_open(id)
    }

    /// The side panel `id` is docked on.
    pub(super) fn side_of(&self, id: usize) -> Option<usize> {
        self.columns.iter().position(|c| c.contains(&id))
    }

    pub(super) fn panel_open(&self, id: usize) -> bool {
        self.floating[id].is_some() || self.columns.iter().any(|c| c.contains(&id))
    }

    /// Whether panel `id`, just opened, must show the hidden docks: it is
    /// docked in them. A floating panel is not (`open_floating` shows them).
    /// Hand Gestures can start tracking while the docks stay hidden.
    pub(super) fn reveals(&self, id: usize) -> bool {
        id != HANDS && self.hidden && self.floating[id].is_none() && self.columns.iter().any(|c| c.contains(&id))
    }
    pub fn preferences(&self) -> Preferences {
        // A scheduled window still docked where it floats from is saved as
        // `float_panel` will leave it: out of its dock, floating from there.
        let mut placement = self.placement();
        let mut opening = std::collections::BTreeMap::new();
        for (&panel, o) in &self.opening {
            if self.floating.get(panel).is_none_or(Option::is_some) || !placement.columns[o.side].contains(&panel) {
                continue;
            }
            if o.side < 2 {
                placement.columns[o.side].retain(|&id| id != panel);
            } else {
                placement.remove(panel);
            }
            opening.insert(panel, (o.side, o.bounds));
        }
        let Placement { mut columns, rows, band_rows, weights, .. } = placement;
        let mut floating: Vec<_> = (0..self.names.len())
            .map(|i| {
                if let Some(f) = self.floating[i].as_ref() {
                    columns[f.home].push(i);
                    return Some(f.bounds.get());
                }
                let &(home, bounds) = opening.get(&i)?;
                columns[home].push(i);
                Some(bounds)
            })
            .collect();
        if let Some((side, bounds)) = self.closed_sessions {
            columns[side].push(SESSIONS);
            floating[SESSIONS] = bounds;
        }
        if !self.panel_open(MESSAGES) {
            columns[self.closed_messages.0].push(MESSAGES);
            floating[MESSAGES] = self.closed_messages.1;
        }
        let panels = (0..self.names.len())
            .map(|i| {
                let saved = SavedPanel {
                    folded: self.folded[i],
                    floating: floating[i],
                    scale: self.scales[i],
                    closed: self.closed[i].filter(|_| !self.panel_open(i)),
                    closed_floating: self.last_floating[i].filter(|_| self.closed_floating[i] && !self.panel_open(i)),
                    weight: weights[i],
                    row: rows[i],
                    open: self.panel_open(i),
                };
                (self.key(i), saved)
            })
            .collect();
        Preferences {
            sessions_closed: self.closed_sessions.is_some(),
            columns: columns.map(|ids| ids.into_iter().map(|i| self.key(i)).collect()),
            widths: self.widths,
            expanded: self.expanded,
            status_top: self.status_moved.then_some(self.status_top),
            status_open: self.status_open,
            status_scale: self.status_scale,
            overlay_scales: self.overlay_scales.clone(),
            band_rows,
            panels,
        }
    }

    /// Panel `id`'s persistence key.
    fn key(&self, id: usize) -> String {
        persistence_key(&self.names[id])
    }

    /// The panel whose persistence key or mod name is `name`.
    /// Docks `panel` at the end of sidebar `side`, or right after the panel
    /// named by `after` there (ListDockSpace.dock_default).
    fn push_side(&mut self, panel: usize, side: usize, after: Option<&str>) {
        match self.after(side, after).and_then(|t| self.columns[side].iter().position(|&p| p == t)) {
            Some(at) => self.columns[side].insert(at + 1, panel),
            None => self.columns[side].push(panel),
        }
    }

    pub(super) fn panel_id(&self, name: &str) -> Option<usize> {
        self.names.iter().position(|n| n == name || persistence_key(n) == name)
    }

    /// Panel `id`'s mod name.
    pub(super) fn name(&self, id: usize) -> &str {
        &self.names[id]
    }

    pub(super) fn panel_count(&self) -> usize {
        self.names.len()
    }

    /// Lays out the settled docks with `panel` in `slot`, or as they were.
    /// A sidebar it opens shows at its last expanded width. Returns
    /// whether anything changed.
    fn show_slot(&mut self, panel: usize, slot: Option<Slot>, settled: &Placement) -> bool {
        let next = preview(settled, self.expanded, panel, slot);
        let changed = next != self.placement();
        self.place(next);
        changed
    }

    /// The docks' arrangement, for a drag's preview and its undo.
    fn placement(&self) -> Placement {
        Placement {
            columns: self.columns.clone(),
            widths: self.widths,
            rows: self.rows.clone(),
            band_rows: self.band_rows.clone(),
            weights: self.weights.clone(),
        }
    }

    /// ListDockSpace.bar_height: a row of only bars is exactly as tall as
    /// its tallest bar at its magnification; `None` for any other row.
    fn bar_height(&self, row: &[usize]) -> Option<f32> {
        row.iter()
            .map(|&panel| Some(self.bars.get(panel).copied().flatten()? * self.scales[panel]))
            .try_fold(0f32, |tallest, h| Some(tallest.max(h?)))
            .filter(|h| *h > 0.)
            .map(f32::round)
    }

    /// ListDockSpace.heights_of: each band row's height, a bars-only row at
    /// its bars' height; `shown` (reflow) shrinks an all-folded row to one
    /// status row.
    fn band_heights(&self, side: usize, shown: bool) -> Vec<f32> {
        let p = self.placement();
        p.rows_of(side)
            .iter()
            .zip(p.heights_of(side))
            .map(|(row, stored)| match (self.bar_height(row), self.folded_row_floor(row)) {
                (Some(bar), _) => bar,
                (None, Some(floor)) if shown && row.iter().all(|&panel| self.folded[panel]) => floor,
                (None, Some(floor)) if shown => stored.max(floor),
                (None, _) => stored,
            })
            .collect()
    }

    /// The height a band row needs for its folded panels' zoomed headers
    /// (`MIN_BAND_HEIGHT.max(header_height)`); `None` with none folded.
    fn folded_row_floor(&self, row: &[usize]) -> Option<f32> {
        row.iter()
            .filter(|&&panel| self.folded[panel])
            .map(|&panel| MIN_BAND_HEIGHT.max(header_height(self.scales[panel])))
            .reduce(f32::max)
    }

    /// Band `side`'s rows fitted into `length` (ListDockSpace._fit_heights).
    /// A short window shrinks rows toward the terminal, but never a row below
    /// its folded header (5.H8); other rows keep `fit_band_heights`' floor.
    fn fit_band(&self, side: usize, length: f32) -> Vec<f32> {
        let rows = self.placement().rows_of(side);
        let floors: Vec<f32> = rows
            .iter()
            .map(|row| match self.bar_height(row) {
                Some(_) => MIN_BAND_HEIGHT,
                None => self.folded_row_floor(row).unwrap_or(MIN_BAND_HEIGHT),
            })
            .collect();
        graffitty_scene_core::dock_layout::fit_band_rows(
            BandSide::from_top(side == 2),
            &self.band_heights(side, true),
            length,
            self.gap,
            &floors,
        )
    }

    /// The least a shown band reserves: one panel's minimum, or its folded
    /// rows' headers and gaps when they need more (5.H8).
    fn band_minimum(&self, side: usize) -> f32 {
        let folded: f32 = self
            .placement()
            .rows_of(side)
            .iter()
            .filter(|row| self.bar_height(row).is_none())
            .filter_map(|row| self.folded_row_floor(row))
            .map(|floor| floor + self.gap)
            .sum();
        (MIN_PANEL + self.gap).max(folded)
    }

    /// Whether band `side`'s `row` holds only bars: it has no resize edge.
    fn bars_only(&self, side: usize, row: usize) -> bool {
        self.placement().rows_of(side).get(row).is_some_and(|r| self.bar_height(r).is_some())
    }

    /// What a dock shows within `length`: a sidebar's one stack, or a
    /// band's rows (ListDockSpace.reflow with _fit_heights), each as its
    /// panels, its offset from the window-side edge, its size, and its row.
    fn strips(&self, side: usize, length: f32) -> Vec<(Vec<usize>, f32, f32, usize)> {
        if side < 2 {
            return vec![(self.columns[side].clone(), 0., length, 0)];
        }
        let rows = self.placement().rows_of(side);
        let band_side = BandSide::from_top(side == 2);
        let heights = self.fit_band(side, length);
        let total = bands::rows_total(&heights, self.gap);
        let area = BandRect::new(0., 0., 0., total + 2. * self.gap);
        let rects = bands::band_row_rects(band_side, area, 0., 0., 0., &heights, self.gap);
        rows.into_iter()
            .zip(rects)
            .enumerate()
            .map(|(row, (r, rect))| {
                let offset = if side == 2 {
                    rect.y - self.gap
                } else {
                    (area.end_y() - self.gap) - rect.end_y()
                };
                (r, offset, rect.height, row)
            })
            .collect()
    }

    /// Sets band `side`'s `row`th row height (`band_rows`).
    fn set_row_height(&mut self, side: usize, row: usize, height: f32) {
        let mut p = self.placement();
        p.compact(side);
        if let Some(stored) = p.band_rows[side - 2].get_mut(row) {
            *stored = height;
        }
        self.place(p);
    }

    fn place(&mut self, p: Placement) {
        self.columns = p.columns;
        self.widths = p.widths;
        self.rows = p.rows;
        self.band_rows = p.band_rows;
        self.weights = p.weights;
    }

    /// ListDockSpace.dock_default for a band: `panel` gets its own row next
    /// to the terminal, or at the window edge (`outer`, Graffitty messages).
    fn dock_band(&mut self, panel: usize, side: usize, height: f32, outer: bool) {
        self.dock_band_after(panel, side, height, outer, None);
    }

    /// ListDockSpace.dock_default's `after`: the panel docked on `side`
    /// that a mod names to follow.
    fn after(&self, side: usize, after: Option<&str>) -> Option<usize> {
        let id = self.panel_id(after?)?;
        self.columns[side].contains(&id).then_some(id)
    }

    /// [`Self::dock_band`], on the row after the panel named by `after`
    /// when that one is on the band.
    fn dock_band_after(&mut self, panel: usize, side: usize, height: f32, outer: bool, after: Option<&str>) {
        let target = self.after(side, after);
        let mut p = self.placement();
        let count = p.rows_of(side).len();
        let row = match target {
            Some(target) => p.rows[target] + 1,
            // Right below the status line, before the rows already there.
            None if after == Some("status-line") && side == self.status_side() => {
                let beyond = self.beyond_status();
                let rows = p.rows_of(side);
                let beyond = rows.iter().filter(|row| row.iter().all(|panel| beyond.contains(panel))).count();
                if side == 2 { beyond } else { count - beyond }
            }
            None if (side == 2) != outer => count,
            None => 0,
        };
        p.insert_row(panel, side, row, height);
        self.place(p);
    }

    /// True while a floating panel's window is dragged over a dock that
    /// previews it: the preview shows its content, the window none.
    pub(super) fn previewing(&self, panel: usize) -> bool {
        self.settled.is_some() && self.columns.iter().any(|c| c.contains(&panel))
            && (self.floating[panel].is_some() || self.settled.as_ref().is_some_and(|p| !p.columns.iter().any(|c| c.contains(&panel))))
    }

    /// ListDockSpace.side_scale: the largest magnification in a column.
    pub(super) fn side_scale(&self, side: usize) -> f32 {
        self.columns[side].iter().map(|&panel| self.scales[panel]).fold(1., f32::max)
    }

    /// DockableListPanel.finish after a width drag: a sidebar left at least
    /// compact remembers that width for unfolding; one dragged into its
    /// rail remembers the width it had before.
    fn remember_expanded(&mut self, side: usize, before: f32) {
        self.expanded[side] = bands::sidebar_remember_expanded(
            self.widths[side],
            before,
            self.expanded[side],
            self.side_scale(side),
        );
    }

    /// Puts a handle's sizes back (DockableListPanel.finish(cancel)).
    fn restore_handle(&mut self, handle: Handle, (a, b): (f32, f32)) {
        match handle {
            Handle::Width(side) => self.widths[side] = a,
            Handle::Row { side, row } => self.set_row_height(side, row, a),
            Handle::Divider { panel, next, .. } => {
                self.weights[panel] = a;
                self.weights[next] = b;
            }
        }
    }

    /// A lift keeps the live width. Cancel restores the starting width.
    /// None when `id` owns no resize.
    fn end_handle_touch(&mut self, id: TouchId, lifted: bool) -> Option<HandleTouch> {
        let touch = self.width_touch.filter(|t| t.id == id)?;
        self.width_touch = None;
        if touch.dragging {
            match touch.handle {
                Handle::Width(side) if lifted => self.remember_expanded(side, touch.before.0),
                _ if lifted => {}
                handle => self.restore_handle(handle, touch.before),
            }
        }
        Some(touch)
    }

    pub(super) fn toggle_width(&mut self, side: usize) {
        let (width, expanded) = bands::sidebar_toggle_fold(
            self.widths[side],
            self.expanded[side],
            self.side_scale(side),
        );
        self.widths[side] = width;
        self.expanded[side] = expanded;
    }

    /// Capture the old layout before a Flat 2D fold, including a reversal.
    pub(super) fn start_fold(&mut self, side: usize, from: [f32; 4], moves_workspace: bool, live: bool) {
        let start = self.slide.as_ref().map_or(SlideStart::At(from), |slide| match slide.current() {
            SlideStart::Shown => SlideStart::At(from),
            SlideStart::Collapsed => SlideStart::At([0.; 4]),
            at => at,
        });
        self.toggle_width(side);
        let hold = super::dock_slide::slide_hold(moves_workspace && !live, &mut self.freeze);
        self.slide = Some(Slide::fold(start, from, hold, moves_workspace).after(self.slide.as_ref()));
    }

    /// ListDockSpace.rescale: a sidebar collapsed to its rail stays a rail
    /// at the width the new magnification needs; a width the user dragged
    /// to keeps its size.
    pub(super) fn rescale(&mut self, panel: usize, previous: f32) {
        let Some(side) = self.columns.iter().position(|c| c.contains(&panel)) else { return };
        if side >= 2 {
            return;
        }
        let others = self.columns[side].iter().filter(|&&p| p != panel).map(|&p| self.scales[p]).fold(1., f32::max);
        self.widths[side] = bands::sidebar_rescaled_width(
            self.widths[side],
            others.max(previous),
            others.max(self.scales[panel]),
        );
    }
}
/// Native desktop backdrop applied behind a floating panel window
/// (`DesktopBlur.apply_to`).
#[derive(Clone, Copy, PartialEq)]
enum DesktopBackdrop {
    None,
    #[cfg(target_os = "macos")]
    Radius(i32),
    #[cfg(not(target_os = "macos"))]
    Appearance(WindowBackgroundAppearance),
}

pub(crate) struct FloatingPanel {
    bounds_save: Option<gpui::Task<()>>,
    pub(super) parent_window: AnyWindowHandle,
    owner: WeakEntity<Desktop>,
    panel: usize,
    focus: FocusHandle,
    /// A title press still under the 8-point drag threshold: where it began.
    press: Option<Point<Pixels>>,
    /// The desktop backdrop last applied (`DesktopBlur.apply_to`).
    blur: Option<DesktopBackdrop>,
}

/// DockableWindow._title_event's Escape: it ends a title press that has not
/// moved yet too, so the release no longer folds and motion no longer drags.
/// Consumed only when a press or a move ended (`cancel` ends the move).
fn escape_title(press: &mut Option<Point<Pixels>>, cancel: impl FnOnce() -> bool) -> bool {
    let pressed = press.take().is_some();
    cancel() || pressed
}

/// The floating panel window our pointer loop moves.
struct FloatingMove {
    panel: usize,
    token: std::rc::Rc<()>,
    /// The window's frame before the move, restored when Escape cancels it.
    origin: Option<[f64; 4]>,
}

pub(super) fn focus_owner(
    focus: &FocusHandle,
    parent: Option<AnyWindowHandle>,
    win: &mut Window,
    cx: &mut Context<Desktop>,
) {
    if let Some(parent) = parent {
        let focus = focus.clone();
        win.defer(cx, move |_, cx| {
            let _ = parent.update(cx, move |_, w, cx| {
                w.activate_window();
                focus.focus(w, cx);
            });
        });
    } else {
        focus.focus(win, cx);
    }
}

fn above_source<T: PartialEq>(stack: &[T], source: T, target: T) -> bool {
    let rank = |id| stack.iter().position(|w| *w == id);
    rank(target).zip(rank(source)).is_some_and(|(a, b)| a < b)
}

#[core::prelude::v1::test]
fn floating_drop_checks_the_frontmost_window_including_source() {
    assert!(above_source(&[3, 2, 1], 1, 2));
    assert!(!above_source(&[3, 1, 2], 1, 2));
    assert!(!above_source(&[], 1, 2));
}

fn title_click(start: Point<Pixels>, end: Point<Pixels>, on_title: bool) -> bool {
    let d = end - start;
    on_title && f32::from(d.x).hypot(f32::from(d.y)) < 8.
}

#[core::prelude::v1::test]
fn title_release_checks_final_displacement() {
    let at = |x| point(px(x), px(10.));
    assert!(title_click(at(1.), at(8.), true));
    assert!(!title_click(at(1.), at(9.), true));
    assert!(!title_click(at(1.), at(1.), false));
}

impl Render for FloatingPanel {
    /// DockableWindow chrome on a borderless native window: a rounded
    /// surface, a 24-point title (click folds, drag moves or docks), a close
    /// button, and 4-point resize edges. Nothing else.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let panel = self.panel;
        let parent = self.parent_window;
        let extent = window.viewport_size();
        let (width, height) = (f32::from(extent.width), f32::from(extent.height));
        let Ok((previewing, folded, color, blur, title, body)) = self.owner.update(cx, |ui, cx| {
            let previewing = ui.docks.previewing(panel)
                || (ui.docks.moving.as_ref().is_some_and(|m| m.panel == panel)
                    && ui.docks.cross_preview.is_some());
            let folded = ui.docks.folded[panel];
            let name = ui.docks.name(panel).to_owned();
            let color = ui.panel_surface(&name);
            // While the dock previews the panel, the live content is there
            // only: one panel, one layout (DockableWindow.set_dock_preview).
            // DockableWindow.geometry_changed: narrower than 80 pt (in the
            // panel's units) a floating panel shows its compact form.
            let compact = width / ui.docks.scales[panel] < COMPACT;
            ui.tick_mods();
            let body = (!previewing && !folded)
                .then(|| ui.list_panel(panel, compact, false, Some(parent), window, cx));
            ui.finish_mod_frame(window, cx);
            (previewing, folded, color, ui.panel_desktop_backdrop(&name, color), ui.panel_title(panel), body)
        }) else {
            return div().into_any_element();
        };
        if window.is_window_active() && window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
        }
        let blur = if previewing { DesktopBackdrop::None } else { blur };
        if self.blur != Some(blur) {
            self.blur = Some(blur);
            set_desktop_blur(window, blur);
        }
        let keys = cx.listener(move |p, e: &KeyDownEvent, _, cx| {
            let handled = if e.keystroke.key == "escape" {
                let owner = p.owner.clone();
                escape_title(&mut p.press, || owner.update(cx, |ui, cx| ui.cancel_floating_move(panel, cx)).unwrap_or(false))
            } else {
                p.owner.update(cx, |ui, cx| ui.floating_panel_key(panel, &e.keystroke, e.is_held, cx)).unwrap_or(false)
            };
            if handled {
                cx.stop_propagation();
                cx.notify();
            }
        });
        if previewing {
            // Only the empty, still-pressed window remains.
            return div().size_full().track_focus(&self.focus).on_key_down(keys).into_any_element();
        }
        let label = |source: &str| self.owner.upgrade().map_or_else(|| source.to_owned(), |owner| owner.read(cx).label(source));
        let close = div()
            .id("floating-close")
            .role(Role::Button)
            .aria_label(label("Close"))
            .size(px(FLOATING_TITLE))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(11.))
            .text_color(rgb(0xe4e7ed))
            .hover(|close| close.bg(rgb(0xc42b1c)).text_color(gpui::white()))
            .child("×")
            .on_click(cx.listener(move |p, e: &ClickEvent, _, cx| {
                // The resize edges lie over the button's outer border.
                if chrome_hit(width, height, folded, false, [e.position().x.into(), e.position().y.into()])
                    == Some(ChromeHit::Close)
                {
                    let _ = p.owner.update(cx, |ui, cx| ui.close_floating(panel, cx));
                }
            }));
        let title = div()
            .id("floating-title")
            .role(Role::Button)
            .aria_label(label("Click to fold or unfold; drag to move or undock"))
            .flex_1()
            .min_w_0()
            .h_full()
            .pl(px(6.))
            .flex()
            .items_center()
            .overflow_hidden()
            .whitespace_nowrap()
            .cursor_move()
            .font_family(mod_panel::STRIP_FONT)
            .text_size(px(11.))
            .text_color(rgb(0xa2a4ae))
            .child(title);
        let mut frame = div()
            .size_full()
            .relative()
            .track_focus(&self.focus)
            // Windows cuts the window's corners itself. A second, rounder cut
            // here leaves the system's bright blur showing at each corner.
            .when(!cfg!(windows), |frame| frame.rounded(px(DOCK_RADIUS)))
            .bg(color)
            .text_color(rgb(0xe4e7ed))
            .flex()
            .flex_col()
            .on_action(cx.listener(move |p, command: &crate::commands::ShellCommand, _, cx| {
                if panel == MESSAGES && crate::selectable::intercepts_shell_action(command.0) {
                    let _ = p.owner.update(cx, |ui, cx| ui.copy_messages(cx));
                } else if !cfg!(target_os = "macos") || matches!(command.0,
                    graffitty_client_config::bindings::Action::Copy | graffitty_client_config::bindings::Action::Paste)
                {
                    cx.propagate();
                } else {
                    let parent = p.parent_window;
                    let action = command.clone();
                    cx.defer(move |cx| {
                        let Some(owner) = parent.downcast::<Desktop>().and_then(|h| h.try_read(cx)) else { return };
                        let focus = owner.focus.clone();
                        let _ = parent.update(cx, |_, win, cx| focus.dispatch_action(&action, win, cx));
                    });
                }
            }))
            .on_key_down(keys)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |p, e: &MouseDownEvent, _, cx| {
                    if chrome_hit(width, height, folded, false, [e.position.x.into(), e.position.y.into()]) == Some(ChromeHit::Title) {
                        p.press = Some(e.position);
                        cx.stop_propagation();
                    }
                }),
            )
            .on_mouse_move(cx.listener(|p, e: &MouseMoveEvent, window, cx| p.title_motion(e, window, cx)))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(move |p, e: &MouseUpEvent, window, cx| {
                    // A title click without a drag folds (DockableWindow.toggle_fold).
                    let on_title = chrome_hit(width, height, folded, false, [e.position.x.into(), e.position.y.into()])
                        == Some(ChromeHit::Title);
                    if p.press.take().is_some_and(|start| title_click(start, e.position, on_title)) {
                        p.toggle_fold(window, cx);
                    }
                }),
            )
            .child(div().h(px(FLOATING_TITLE)).flex_shrink_0().flex().child(title).child(close))
            .children(body.map(|body| div().flex_1().min_h_0().flex().flex_col().child(body)));
        if !folded {
            for (edge, [x, y, w, h]) in resize_regions(width, height).into_iter().enumerate() {
                frame = frame.child(
                    div()
                        .id(("floating-resize", edge))
                        .role(Role::Splitter)
                        .aria_label(graffitty_client_core::localization::text(
                            graffitty_client_core::localization::effective(None, &cx.global::<language::Preference>().0),
                            "Drag to resize width and height",
                        ).into_owned())
                        .on_a11y_action(gpui::accesskit::Action::Increment, move |_, window, _| {
                            step_floating_resize(edge, SPLITTER_STEP, window);
                        })
                        .on_a11y_action(gpui::accesskit::Action::Decrement, move |_, window, _| {
                            step_floating_resize(edge, -SPLITTER_STEP, window);
                        })
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .w(px(w))
                        .h(px(h))
                        .cursor(RESIZE_CURSORS[edge])
                        // Before the panel's content, which reaches the edges.
                        .on_mouse_down(MouseButton::Left, cx.listener(move |_, _: &MouseDownEvent, window, cx| {
                            start_resize(edge, window, cx);
                            cx.stop_propagation();
                        })),
                );
            }
        }
        frame.into_any_element()
    }
}

impl FloatingPanel {
    /// Owner window & desktop entity when this native floating window hosts the Sessions panel.
    pub(crate) fn sessions_owner(&self) -> Option<(AnyWindowHandle, WeakEntity<Desktop>)> {
        (self.panel == SESSIONS).then(|| (self.parent_window, self.owner.clone()))
    }

    /// Past 8 points a title press moves the window; the dock under the
    /// pointer previews it (DockableWindow._title_event).
    fn title_motion(&mut self, e: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(start) = self.press else { return };
        if e.pressed_button != Some(MouseButton::Left) {
            self.press = None;
            return;
        }
        let moved = e.position - start;
        if f32::from(moved.x).hypot(f32::from(moved.y)) < 8. {
            return;
        }
        self.press = None;
        if global_cursor().is_none() {
            window.start_window_move();
            return;
        }
        let grab = start * (1. / window.logical_units_per_point());
        let panel = self.panel;
        let _ = self.owner.update(cx, |ui, cx| ui.follow_floating(panel, grab, cx));
    }

    /// DockableWindow._apply_floating_fold: only the title stays; the
    /// expanded height comes back on unfold.
    fn toggle_fold(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let panel = self.panel;
        let Ok(Some((folded, expanded))) = self.owner.update(cx, |ui, cx| {
            let detached = ui.docks.floating[panel].as_ref()?;
            let expanded = detached.bounds.get()[3];
            ui.docks.folded[panel] = !ui.docks.folded[panel];
            if ui.docks.folded[panel] {
                ui.clear_panel_text_menu(panel);
            }
            ui.save_docks(cx);
            cx.notify();
            Some((ui.docks.folded[panel], expanded))
        }) else {
            return;
        };
        let points = if folded { FLOATING_TITLE / window.logical_units_per_point() } else { expanded };
        set_window_height(window, points);
        // AppKit keeps a borderless window's shadow from its last outline:
        // recompute it once the new size has drawn, or the folded title keeps
        // the cut-off square bottom of the expanded shadow.
        window.on_next_frame(|window, _| window.on_next_frame(|window, _| refresh_shadow(window)));
        cx.notify();
    }
}

impl Desktop {
    fn panel_allows(&self, id: usize, side: Side) -> bool {
        let name = self.docks.name(id);
        matches!(name, "notifications" | "messages" | "hand-gestures")
            || self.settings.mods.get(name).is_some_and(|spec| {
                spec.enabled != Some(false) && spec.sides.as_ref().is_none_or(|s| s.contains(&side))
            })
    }
    /// PanelWindow.dock_only: a configured `bar` is a titleless strip that
    /// never leaves the top and bottom docks.
    pub(super) fn dock_only(&self, id: usize) -> bool {
        id >= PANELS.len()
            && self.settings.mods.get(self.docks.name(id)).is_some_and(|m| m.host == Some(graffitty_client_config::mods::Host::Bar))
    }

    /// A panel's title: the built-ins' own, or the mod's `title`
    /// (PanelWindow: `tr(title)`).
    pub(super) fn panel_title(&self, id: usize) -> String {
        let name = self.docks.name(id);
        let configured = self.settings.mods.get(name).and_then(|m| m.title.as_deref());
        self.label(title_source(configured, TITLES.get(id).copied(), name))
    }

    /// PanelWindow.dock_sides for the status line: whether its `sides`
    /// let it sit in the top band (`top`) or the bottom one.
    fn status_allows(&self, top: bool) -> bool {
        status_side_allowed(self.settings.mods.get("status-line").and_then(|m| m.sides.as_deref()), top)
    }

    /// DockableWindow's preferred_size: Notifications 320×560, Messages
    /// 420×180; a mod with `size` gets 420×size on a band or size×560 on a
    /// side (PanelWindow); anything else 420×560.
    pub(super) fn preferred_floating(&self, id: usize) -> [f32; 2] {
        let name = self.docks.name(id);
        match name {
            "notifications" => return [320., 560.],
            "messages" => return [420., 180.],
            _ => {}
        }
        match self.settings.mods.get(name).map(|m| (m.size, m.place)) {
            Some((Some(size), Some(Side::Top | Side::Bottom))) => [420., size as f32],
            Some((Some(size), Some(Side::Left | Side::Right))) => [size as f32, 560.],
            _ => [420., 560.],
        }
    }

    /// DockableWindow.float_native's rect: where the panel last floated, else
    /// its preferred size with no position.
    pub(super) fn floating_rect(&self, id: usize, units_per_point: f32) -> ([f32; 2], Option<[f32; 2]>) {
        match self.docks.last_floating[id] {
            Some([x, y, w, h]) => ([w, h], Some([x, y])),
            None => (self.preferred_floating(id).map(|v| v / units_per_point), None),
        }
    }

    /// PanelWindow.open for a panel placed nowhere: a window over the
    /// middle of this one, docking home to its first allowed side.
    fn open_floating(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(home) = (0..4).find(|&side| self.panel_allows(index, SIDES[side])) else { return };
        self.docks.columns[home].push(index);
        let present = index != HANDS;
        if present {
            self.docks.hidden = false;
        }
        let owner = cx.entity();
        let host = self.host_window;
        cx.defer(move |cx| {
            let _ = host.update(cx, |_, win, cx| {
                let units = if owner.read(cx).docks.touch { 1. } else { win.logical_units_per_point() };
                let view = win.viewport_size().map(|v| v / units);
                let ([w, h], at) = owner.read(cx).floating_rect(index, units);
                let extent = size(px(w), px(h)).min(&view);
                let mut origin = point((view.width - extent.width) / 2., (view.height - extent.height) / 2.);
                if !owner.read(cx).docks.touch {
                    origin += win.bounds().origin;
                }
                let origin = at.map_or(origin, |[x, y]| point(px(x), px(y)));
                owner.update(cx, |ui, cx| {
                    let result = ui.float_panel(index, Bounds::new(origin, extent), present, win, cx);
                    ui.result(result, cx);
                });
            });
        });
        cx.notify();
    }

    /// ListDockSpace.restore_open for mod panels placed nowhere, built-in
    /// (`[mods.agents] place = "none"`) or configured: each opens as a window
    /// when it was open last time, or, never saved, when the mod says
    /// `open = true`. Notifications and Messages are not mods.
    pub(super) fn open_user_panels(&mut self, cx: &mut Context<Self>) {
        for index in 0..self.docks.panel_count() {
            let Some(spec) = self.settings.mods.get(self.docks.name(index)) else { continue };
            if spec.enabled == Some(false) {
                continue;
            }
            let open = self.docks.saved_open[index].unwrap_or(spec.open == Some(true));
            if open && floats_by_default(spec) && !self.docks.panel_open(index) {
                self.open_floating(index, cx);
            }
        }
    }

    pub(super) fn panel_blur(&self, name: &str, color: Rgba, scale: f32) -> f32 {
        let spec = self.settings.mods.get(name);
        if panel_wants_blur(spec, color.a) {
            // Graffitty scales the configured radius by window density on its
            // logical root. Native Metal keeps the square it was matched at; wgpu
            // takes the radius × density in framebuffer pixels.
            let density = if cfg!(native_metal) { scale * scale } else { scale };
            spec.and_then(|m| m.background_blur_radius).unwrap_or(12.) as f32 * density
        } else {
            0.
        }
    }

    /// TranslucentPanelWindow._backdrop_changed + DesktopBlur.apply_to:
    /// honors both the panel's opt-in and `[window] background_blur`, plus
    /// Windows `[window.windows] blur_material` (`acrylic`/`mica`/`tabbed`).
    fn panel_desktop_backdrop(&self, name: &str, color: Rgba) -> DesktopBackdrop {
        panel_backdrop(self.settings.mods.get(name), self.settings.settings.window.as_ref(), color.a)
    }

    /// DesktopBlur._refresh_panel_backdrops: reapplies desktop backdrops on
    /// every open native floating panel window after window blur settings change.
    #[allow(dead_code)] // Wired from main.rs:sync_background in Batch 2B.
    pub(super) fn refresh_panel_backdrops(&self, cx: &mut Context<Self>) {
        for detached in self.docks.floating.iter().flatten() {
            if let Some(handle) = detached.window {
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |panel, _, cx| {
                        panel.blur = None;
                        cx.notify();
                    });
                });
            }
        }
    }

    /// DockableWindow._close_panel: the floating panel closes, remembered
    /// where it was, and the keyboard returns to the workspace.
    fn close_floating(&mut self, panel: usize, cx: &mut Context<Self>) {
        self.cancel_floating_move(panel, cx);
        if self.docks.floating[panel].is_some() {
            self.toggle_panel(panel, cx);
        }
        let (parent, focus) = (self.host_window, self.focus.clone());
        cx.defer(move |cx| {
            let _ = parent.update(cx, |_, win, cx| {
                win.activate_window();
                focus.focus(win, cx);
            });
        });
    }

    pub fn panel_surface(&self, name: &str) -> Rgba {
        let mut fill = rgb(0x202126);
        fill.a = self
            .settings
            .mods
            .get(name)
            .and_then(|m| m.background_opacity)
            // Messages and Notifications: the built-in tool panel default.
            .unwrap_or(0.7) as f32;
        fill
    }
    pub(super) fn docked_surface(&self, name: &str) -> Rgba {
        let mut fill = self.panel_surface(name);
        if let Some(alpha) = self.settings.mods.get(name).and_then(|m| m.docked_background_opacity) {
            fill.a = alpha as f32;
        }
        fill
    }

    pub fn toggle_status_line(&mut self, cx: &mut Context<Self>) {
        let Some(spec) = self.settings.mods.get("status-line") else { return };
        if spec.enabled == Some(false) {
            return;
        }
        self.docks.status_natural = spec.size.unwrap_or(28.) as f32;
        let shown = self.docks.hidden || self.docks.status_height == 0.;
        self.docks.show_status(shown);
        self.docks.status_open = Some(shown);
        if self.docks.hidden {
            self.toggle_docks(cx);
        }
        self.save_docks(cx);
        cx.notify();
    }

    pub fn toggle_panel(&mut self, index: usize, cx: &mut Context<Self>) {
        if index == HANDS {
            self.toggle_hands(false, cx);
            return;
        }
        if index != MESSAGES && index != NOTIFICATIONS && !self.docks.panel_open(index)
            && let Some(member) = &self.monitor
        {
            let name = self.docks.name(index);
            let owner = member.handles().into_iter().find(|h| {
                if AnyWindowHandle::from(*h) == self.host_window { return false; }
                h.read(cx).is_ok_and(|ui| ui.docks.panel_id(name)
                    .is_some_and(|i| ui.docks.panel_open(i)))
            }).or_else(|| member.primary());
            if let Some(owner) = owner.filter(|h| AnyWindowHandle::from(*h) != self.host_window) {
                let _ = owner.update(cx, |ui, _, cx| {
                    if let Some(i) = ui.docks.panel_id(name) {
                        ui.toggle_local_panel(i, cx);
                    }
                });
                return;
            }
        }
        self.toggle_local_panel(index, cx);
    }

    pub(super) fn toggle_local_panel(&mut self, index: usize, cx: &mut Context<Self>) {
        // PanelWindow.open: a disabled mod panel never opens; it may still
        // close if a settings reload disabled it while open.
        if refuses_open(self.settings.mods.get(self.docks.name(index)), self.docks.panel_open(index)) {
            self.messages.warn(format!("Mod {} is not a dockable panel", self.docks.name(index)));
            return;
        }
        if index == MESSAGES {
            // MessagesWindow._close_panel: closing it dismisses the
            // messages; it opens again with the next one.
            if self.docks.panel_open(MESSAGES) {
                self.messages.dismiss();
                self.close_messages_panel(cx);
            }
            cx.notify();
            return;
        }
        if let Some(f) = self.docks.close_floating_panel(index) {
            self.clear_panel_text_menu(index);
            if index == SESSIONS {
                self.docks.closed_sessions = Some((f.home, Some(f.bounds.get())));
                self.docks.closed[SESSIONS] = None;
            }
            self.docks.release_inline(index);
            if let Some(window) = f.window {
                cx.defer(move |cx| {
                    let _ = window.update(cx, |_, w, _| w.remove_window());
                });
            }
        } else if let Some(side) = self.docks.columns.iter().position(|c| c.contains(&index)) {
            self.clear_panel_text_menu(index);
            self.docks.closed_floating[index] = false;
            if index == SESSIONS {
                self.docks.closed_sessions = Some((side, None));
            }
            // Sessions too keeps its order, row and height (r74 #2).
            self.docks.closed[index] = Some(self.docks.closing_place(index, side));
            self.docks.remove_panel(index);
        } else if index == SESSIONS {
            self.show_sessions(cx);
            return;
        } else if self.docks.closed_floating[index] && !self.dock_only(index) {
            // PanelWindow.default_dock_side: closed floating, it floats again.
            self.docks.closed_floating[index] = false;
            self.open_floating(index, cx);
            return;
        } else if let Some(closed) = self.docks.closed[index].take().filter(|c| self.panel_allows(index, SIDES[c.side])) {
            self.docks.reopen_at(index, closed);
        } else if index == HANDS {
            self.docks.dock_band(HANDS, 3, hand_panel::HEIGHT, false);
        } else if self.docks.name(index) == "notifications" {
            // ListDockSpace.dock_default: a new sidebar starts as its compact
            // rail; the stored expanded width stays for expanding.
            if self.docks.columns[1].is_empty() {
                self.docks.widths[1] = COLLAPSED;
            }
            self.docks.columns[1].push(index);
        } else if let Some(spec) = self.settings.mods.get(self.docks.name(index))
            && spec.enabled != Some(false)
        {
            let placed = SIDES.iter().position(|s| Some(*s) == spec.place);
            if placed.is_none() {
                // PanelWindow.default_dock_side: a panel placed nowhere,
                // built-in or configured, opens as its own window.
                self.open_floating(index, cx);
                return;
            }
            let side = placed.unwrap_or(0);
            if self.docks.name(index) == "pane-status" && side < 2 {
                self.docks.attach_pane_status_sidebar(index, side, spec.size);
            } else if side < 2 {
                self.docks.attach_configured_sidebar(index, side, spec.size, spec.after.as_deref());
            } else {
                let after = spec.after.as_deref();
                self.docks.dock_band_after(index, side, spec.size.map_or(DEFAULT_ROW_HEIGHT, |s| s as f32), false, after);
            }
        }
        // A panel opened into hidden docks shows them as Cmd+B does: they
        // slide in, a resting Main View holds its frame until the reflow,
        // and a navigated view keeps its place, instead of jumping in one
        // frame.
        if self.docks.reveals(index) {
            self.toggle_docks(cx);
        }
        self.sync_resource_subscription(cx);
        self.save_docks(cx);
        cx.notify();
    }

    fn list_panel(
        &self,
        index: usize,
        compact: bool,
        horizontal: bool,
        parent: Option<AnyWindowHandle>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let panel = |name: &str| {
            div()
                .id(SharedString::from(name.to_owned()))
                .occlude()
                .flex_1()
                .min_h_0()
                .rounded(px(DOCK_RADIUS))
                // Floating, the window's frame paints the surface once
                // (DockableWindow.apply_background): the body stays clear.
                .when(
                    // Docked surfaces paint with their backdrop blur (dock_columns).
                    parent.is_none() && !BACKDROP_BLUR,
                    |p| p.bg(self.docked_surface(name)),
                )
                // Inner lists (script_panel, notice_list, messages_body) own
                // their own scrolling so dragging the title bar or margins
                // never rubber-bands the panel chrome.
                .overflow_hidden()
                .flex()
                .flex_col()
        };
        let name = self.docks.name(index);
        let mut content = panel(name).when(index == SESSIONS, |panel| panel.on_mouse_down(MouseButton::Right,
            cx.listener(move |ui, _, win, cx| {
                focus_owner(&ui.focus, parent, win, cx);
                ui.open_checkpoints(cx);
                cx.stop_propagation();
            })
        ));
        // Docked, and in the dock's preview of a dragged window, the panel
        // shows its header; floating, the window's chrome has the title.
        let bar = self.dock_only(index);
        if !compact && !bar && parent.is_none() {
            let title = self.panel_title(index);
            // DockableListPanel.apply_scale: the title row draws at the panel's magnification.
            let header = header_height(self.docks.scales[index]);
            let font = 11. * self.docks.scales[index];
            content = content.child(
                div()
                    .id(("dock-title", index))
                    .role(Role::Button)
                    .aria_label(self.label("Click to fold or unfold; drag to move or undock"))
                    .h(px(header))
                    .flex_shrink_0()
                    .pl(px(4.))
                    .pr(px(header_right_padding(self.docks.side_of(index) == Some(0), self.docks.touch)))
                    .font_family(mod_panel::STRIP_FONT)
                    .cursor_move()
                    .flex()
                    .items_center()
                    .justify_between()
                    // DockableListPanel title: 11 pt, dimmed.
                    .text_size(px(font))
                    .text_color(rgb(0xa2a4ae))
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .flex()
                            .items_center()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(title)
                            .child(self.panel_touch_target(index, true, cx)),
                    )
                    .map(|row| {
                        // Every docked panel closes from its header.
                        row.child(
                            div()
                                .id(("close-docked", index))
                                .role(Role::Button)
                                .aria_label(self.label("Close"))
                                .relative()
                                .size(px(header))
                                .flex_shrink_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(|close| close.bg(rgb(0xc42b1c)).text_color(gpui::white()))
                                .when(self.docks.button_pressed(PressButton::Docked(index)), |close| {
                                    close.bg(rgb(0xc42b1c)).text_color(gpui::white())
                                })
                                .child("×")
                                .child(self.button_touch_target(PressButton::Docked(index), cx))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |ui, _, win, cx| {
                                    ui.toggle_panel(index, cx);
                                    ui.focus.focus(win, cx);
                                    cx.stop_propagation();
                                })),
                        )
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |ui, e: &MouseDownEvent, win, cx| {
                            if index == MESSAGES {
                                win.focus(&ui.message_focus, cx);
                            }
                            ui.begin_mouse_dock_input(|ui| {
                                ui.docks.drag = Some(Drag::Panel(index, e.position, true, None));
                            });
                            cx.stop_propagation();
                        }),
                    ),
            );
            if self.docks.folded[index] {
                // Only the header stays. The panel's flex_1 basis of zero
                // would win over its height, so the basis is the header's.
                return content
                    .overflow_hidden()
                    .flex_none()
                    .flex_basis(px(header))
                    .h(px(header));
            }
        }
        if (compact && horizontal || bar) && parent.is_none() && self.docks.floating[index].is_none() {
            // DockableListPanel.body_input: a compact top or bottom band has
            // no title row, so a press on its body starts the drag. Rows that
            // handle their own clicks stop the press first. A double click
            // floats it as its own window, centred at its preferred size
            // (DockableWindow.float_native).
            content = content.on_mouse_down(
                MouseButton::Left,
                cx.listener(move |ui, e: &MouseDownEvent, win, cx| {
                    ui.begin_mouse_dock_input(|ui| {
                        if e.click_count == 2 && !bar && !ui.docks.touch {
                            ui.docks.drag = None;
                            let units = win.logical_units_per_point();
                            let view = win.viewport_size().map(|v| v / units);
                            let ([w, h], at) = ui.floating_rect(index, units);
                            let extent = size(px(w), px(h)).min(&view);
                            let origin = win.bounds().origin + point((view.width - extent.width) / 2., (view.height - extent.height) / 2.);
                            let origin = at.map_or(origin, |[x, y]| point(px(x), px(y)));
                            let result = ui.float_panel(index, Bounds::new(origin, extent), true, win, cx);
                            ui.result(result, cx);
                        } else {
                            ui.docks.drag = Some(Drag::Panel(index, e.position, false, None));
                        }
                    });
                    cx.stop_propagation();
                }),
            );
        }
        if index == HANDS {
            return content.children(self.hand_panel(window, cx));
        }
        if name == "notifications" {
            return self.notice_list(content, compact, cx);
        }
        if name == "messages" {
            return content.overflow_hidden().child(self.messages_body(compact, cx));
        }
        if name == "pane-status" && compact {
            return content.child(self.script_panel(mod_panel::PANE_STATUS, true, horizontal, parent, window, cx));
        }
        // Expanded too, the pane-status mod draws the readout (ModService._resources).
        let Some(index) = mod_panel::mod_index(index) else { return content };
        let script = self
            .script_panel(index, compact, horizontal, parent, window, cx)
            .when(compact && parent.is_none(), |view| {
                view.my(px(if horizontal { 2. } else { 4. }))
            })
            .when(!compact, |view| {
                // The dock and panel body each inset the content by 4 points.
                // The body also separates the mod from its footer by 2 points.
                view.mx(px(if parent.is_none() { 8. } else { 4. }))
                    .mt(px(4.)).mb(px(6.))
            });
        content.child(script)
    }

    /// `travel` moves each side's docks that far toward its edge.
    /// During a fold the visible width drives both panel layout and compact mode.
    pub fn dock_columns(&self, insets: [f32; 4], travel: [f32; 4], window: &Window, cx: &mut Context<Self>) -> Div {
        let mut layer = div().absolute().inset_0().when(travel != [0.; 4], |d| d.overflow_hidden());
        // Each one painted this frame measures itself again.
        for area in self.docks.areas.iter().chain([&self.docks.status_area]) {
            area.set(Default::default());
        }
        let beyond = self.docks.beyond_status();
        for side in 0..4 {
            if self.docks.columns[side].is_empty() {
                continue;
            }
            let room = self.docks.status_room(side);
            let extent = insets[side] - room;
            if extent <= self.docks.gap {
                continue;
            }
            for (stack, offset, length, row) in self.docks.strips(side, extent - self.docks.gap) {
                let bar = if stack.iter().all(|panel| beyond.contains(panel)) { 0. } else { room };
                let mut column = div().absolute().flex().gap(px(self.docks.gap));
                column = if side < 2 {
                    column
                        .top(px(self.docks.gap))
                        .bottom(px(self.docks.gap))
                        .w(px(extent - self.docks.gap))
                        .flex_col()
                        .when(side == 0, |d| d.left(px(self.docks.gap - travel[0])))
                        .when(side == 1, |d| d.right(px(self.docks.gap - travel[1])))
                } else {
                    column
                        .left(px(insets[0] + self.docks.gap))
                        .right(px(insets[1] + self.docks.gap))
                        .h(px(length))
                        .when(side == 2, |d| d.top(px(bar + self.docks.gap + offset - travel[2])))
                        .when(side == 3, |d| d.bottom(px(bar + self.docks.gap + offset - travel[3])))
                };
                // TranslucentPanelWindow._update_docked_backdrop: the radius
                // times the density, on Retina and standard displays alike.
                if BACKDROP_BLUR {
                    let scale = window.scale_factor();
                    let styles: Vec<_> = stack
                        .iter()
                        .map(|&index| {
                            let name = self.docks.name(index);
                            let color = self.docked_surface(name);
                            let blur = self.panel_blur(name, color, scale);
                            (color, blur)
                        })
                        .collect();
                    let panels = Rc::new(std::cell::RefCell::new(Vec::new()));
                    let measured = panels.clone();
                    column = column
                        .on_children_prepainted(move |children, _, _| {
                            let mut bounds = measured.borrow_mut();
                            bounds.clear();
                            bounds.extend(
                                children
                                    .iter()
                                    .skip(1)
                                    .copied()
                                    .zip(&styles)
                                    .map(|(b, &style)| (b, style)),
                            );
                        })
                        .child(
                            canvas(
                                |_, _, _| (),
                                move |area, _, win, _| {
                                    // Per-pixel edges never overlap: one draw order for all.
                                    win.paint_layer(area, |win| {
                                    for &(panel, (color, blur)) in panels.borrow().iter() {
                                        let width = f32::from(panel.size.width);
                                        let height = f32::from(panel.size.height);
                                        if blur > 0. {
                                            paint_rounded_backdrop(
                                                panel.origin,
                                                width,
                                                height,
                                                DOCK_RADIUS,
                                                -1.,
                                                color,
                                                blur,
                                                true,
                                                win,
                                            );
                                            paint_left_fringe(panel.origin, width, height, win);
                                        } else {
                                            rounded_surface(
                                                panel.origin,
                                                width,
                                                height,
                                                DOCK_RADIUS,
                                                0.,
                                                1.,
                                                |rect, coverage| {
                                                    win.paint_quad(fill(
                                                        rect,
                                                        gpui::linear_light_fill(Rgba {
                                                            a: color.a * coverage,
                                                            ..color
                                                        }),
                                                    ));
                                                },
                                            );
                                        }
                                    }
                                    });
                                },
                            )
                            .absolute()
                            .inset_0(),
                        );
                }
                // Flex leaves space unused when the grow factors sum to less than one.
                // Give every open cell at least one unit while preserving the saved ratios.
                let weight_unit = stack.iter().map(|&p| self.docks.weights[p].max(0.001))
                    .fold(1.0_f32, f32::min);
                let horizontal = side >= 2;
                // Use this frame's cell widths, including a panel's first frame in a new row.
                let cells = horizontal.then(|| {
                    let width = f32::from(window.viewport_size().width)
                        - insets[0] - insets[1] - 2. * self.docks.gap;
                    let weights: Vec<_> = stack.iter().map(|&p| self.docks.weights[p]).collect();
                    bands::weighted_spans(0., width, &weights, MIN_PANEL, self.docks.gap)
                });
                for (place, &panel) in stack.iter().enumerate() {
                    let scale = self.docks.scales[panel];
                    let compact = if let Some(cells) = &cells {
                        graffitty_scene_core::dock_layout::compact_band(cells[place].1, length, scale)
                    } else {
                        length / scale < COMPACT
                    };
                    let compact = compact && !(horizontal && self.docks.folded[panel]);
                    let list = self.list_panel(panel, compact, horizontal, None, window, cx);
                    // DockableListPanel.prepare: a list body yields to a pinch
                    // (GE-08), except a compact band's, which drags the band.
                    // The header above it, folded or not, keeps its touches.
                    let header = !compact;
                    let folded = header && self.docks.folded[panel];
                    let body = !(compact && horizontal) && !folded;
                    // ListDockSpace.cells / row_cells: each panel has its minimum,
                    // and the rest of the stack or row is shared by weight.
                    let cell = div()
                        .relative()
                        .min_w_0()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .when_else(
                            folded && !horizontal,
                            // ListDockSpace.cells: a folded panel is one status row tall.
                            |d| d.flex_none().h(px(MIN_BAND_HEIGHT.max(header_height(scale)))),
                            |d| d.flex_basis(px(if horizontal { MIN_PANEL } else { MIN_HEIGHT })).flex_grow(self.docks.weights[panel].max(0.001) / weight_unit).flex_shrink(1.),
                        )
                        .child(list)
                        .child(measured(&self.docks.areas[panel]))
                        .when(body, |d| d.child(self.touch_yield_surface(if header { header_height(scale) } else { 0. })))
                        .when_some(stack.get(place + 1), |d, &next| d.child(self.divider(side, panel, next, folded, header_height(scale), cx)));
                    column = column.child(cell);
                }
                let reach = edge_reach(self.docks.touch);
                let edge = if side < 2 {
                    div()
                        .id(("dock-sidebar-edge", side))
                        .role(Role::Splitter)
                        .aria_label(self.label("Resize sidebar"))
                        .on_a11y_action(gpui::accesskit::Action::Increment, {
                            let owner = cx.weak_entity();
                            move |_, window, cx| {
                                let _ = owner.update(cx, |ui, cx| ui.step_sidebar_width(side, SPLITTER_STEP, window, cx));
                            }
                        })
                        .on_a11y_action(gpui::accesskit::Action::Decrement, {
                            let owner = cx.weak_entity();
                            move |_, window, cx| {
                                let _ = owner.update(cx, |ui, cx| ui.step_sidebar_width(side, -SPLITTER_STEP, window, cx));
                            }
                        })
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .w(px(self.docks.gap + 2. * reach))
                        .cursor_col_resize()
                        .when(side == 0, |d| d.left(px(extent - reach)))
                        .when(side == 1, |d| d.right(px(extent - reach)))
                        // Over the workspace's edge too: a finger there resizes.
                        .occlude()
                        .child(self.handle_touch_target(Handle::Width(side), cx))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |ui, e: &MouseDownEvent, window, cx| {
                                ui.begin_mouse_dock_input(|ui| match edge_press(e.click_count) {
                                    EdgePress::Fold => ui.fold_sidebar(side, window, cx),
                                    EdgePress::Drag => {
                                        let ((before, _), shown) = ui.handle_sizes(Handle::Width(side), window);
                                        ui.docks.drag = Some(Drag::Width { side, before, origin: e.position, shown });
                                    }
                                    EdgePress::Wait => {}
                                });
                                cx.stop_propagation();
                                cx.notify();
                            }),
                        )
                        .into_any_element()
                } else if self.docks.bars_only(side, row) {
                    // ListDockSpace.bar_height: a bars-only row is never resized.
                    div().into_any_element()
                } else {
                    // DockableListPanel's band edge: each row's own, on its
                    // terminal side, reaching a little into the row.
                    let mut inner = reach.min(length / 4.);
                    if side == 2 && stack.iter().all(|&p| self.docks.folded[p]) {
                        let header = stack
                            .iter()
                            .map(|&p| header_height(self.docks.scales[p]))
                            .fold(0.0_f32, f32::max);
                        inner = inner.min(stack_divider_reach(self.docks.touch, true, header));
                    }
                    let at = bar + self.docks.gap + offset + length - inner;
                    div()
                        .id(("dock-row-edge", side * 16 + row))
                        .role(Role::Splitter)
                        .aria_label(self.label("Resize panel height"))
                        .on_a11y_action(gpui::accesskit::Action::Increment, {
                            let owner = cx.weak_entity();
                            move |_, window, cx| {
                                let _ = owner.update(cx, |ui, cx| ui.step_row_height(side, row, length, SPLITTER_STEP, window, cx));
                            }
                        })
                        .on_a11y_action(gpui::accesskit::Action::Decrement, {
                            let owner = cx.weak_entity();
                            move |_, window, cx| {
                                let _ = owner.update(cx, |ui, cx| ui.step_row_height(side, row, length, -SPLITTER_STEP, window, cx));
                            }
                        })
                        .absolute()
                        .left(px(insets[0]))
                        .right(px(insets[1]))
                        .h(px(self.docks.gap + reach + inner))
                        .cursor_row_resize()
                        .when(side == 2, |d| d.top(px(at - travel[2])))
                        .when(side == 3, |d| d.bottom(px(at - travel[3])))
                        .occlude()
                        .child(self.handle_touch_target(Handle::Row { side, row }, cx))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |ui, e: &MouseDownEvent, _, cx| {
                                ui.begin_mouse_dock_input(|ui| {
                                    let height = ui.docks.placement().heights_of(side).get(row).copied().unwrap_or(length);
                                    ui.docks.drag = Some(Drag::Row { side, row, origin: e.position, height });
                                });
                                cx.stop_propagation();
                                cx.notify();
                            }),
                        )
                        .into_any_element()
                };
                // Keep the contents inside the live width, including the first
                // frame in which the list grows out of compact mode.
                let column = column.when(side < 2, |d| d.overflow_hidden());
                layer = layer.child(column).child(edge);
            }
        }
        layer
    }

    /// The panels floating inside this window, over the docks and the status
    /// line. `sliding` clips them like the docks.
    pub(super) fn floating_layer(&self, sliding: bool, window: &Window, cx: &mut Context<Self>) -> Option<Div> {
        let panels = if self.docks.hidden { Vec::new() } else { self.inline_panels(window, cx) };
        (!panels.is_empty())
            .then(|| div().absolute().inset_0().when(sliding, |d| d.overflow_hidden()).children(panels))
    }

    /// Persists the current dock layout immediately: phones are often killed
    /// without running window `on_release`.
    pub(super) fn save_docks(&mut self, cx: &mut Context<Self>) {
        self.docks.record_openings();
        let result = crate::placement::store(self, cx, true);
        self.result(result, cx);
    }

    /// See [`DockLayout::settle_opening`].
    fn settle_opening(&mut self, panel: usize, opened: bool, cx: &mut Context<Self>) {
        if self.docks.settle_opening(panel, opened) {
            self.save_docks(cx);
        }
    }

    pub fn restore_docks(&mut self, prefs: &Preferences, win: &Window, cx: &mut Context<Self>) {
        if prefs.widths.iter().chain(&prefs.expanded).any(|w| !w.is_finite() || !(1. ..=10000.).contains(w)) {
            return;
        }
        let mut ids = std::collections::BTreeSet::new();
        let mut columns: [Vec<usize>; 4] = Default::default();
        for (side, items) in prefs.columns.iter().enumerate() {
            for id in items.iter().filter_map(|key| self.docks.panel_id(key)) {
                if ids.insert(id) && self.panel_allows(id, SIDES[side]) {
                    columns[side].push(id);
                }
            }
        }
        // ListDockSpace.restore_open: a mod panel the saved docks never
        // knew, built-in or configured, keeps its own default place. One
        // saved closed stays closed; Notifications and Messages are no mods.
        for id in 0..self.docks.panel_count() {
            let is_mod = self.settings.mods.contains_key(self.docks.name(id));
            if let Some(side) = self.docks.unsaved_default(id, prefs, &ids, is_mod) {
                columns[side].push(id);
            }
        }
        let saved: Vec<Option<&SavedPanel>> = (0..self.docks.panel_count()).map(|i| prefs.panels.get(&self.docks.key(i))).collect();
        self.docks.saved_open = saved.iter().map(|p| p.map(|p| p.open)).collect();
        // PanelWindow.dock_only: a bar never floats. A saved floating one
        // that was open takes its default dock instead (UI-09).
        let mut floating: Vec<Option<[f32; 4]>> = saved.iter().map(|p| p.and_then(|p| p.floating)).collect();
        let mut bars_home = Vec::new();
        for id in 0..self.docks.panel_count() {
            if self.dock_only(id) && floating[id].take().is_some() {
                columns.iter_mut().for_each(|c| c.retain(|&p| p != id));
                if saved[id].is_some_and(|p| p.open) {
                    bars_home.push(id);
                }
            }
        }
        for f in &mut self.docks.floating {
            if let Some(window) = f.take().and_then(|f| f.window) {
                win.defer(cx, move |_, cx| {
                    let _ = window.update(cx, |_, win, _| win.remove_window());
                });
            }
        }
        // Another window may have raised or dismissed messages since.
        self.messages.sync_shared(cx);
        let show_messages = self.messages.is_open() && saved[MESSAGES].is_some_and(|p| p.open);
        self.docks.grab = None;
        self.docks.raised.clear();
        self.docks.closed_sessions = None;
        if prefs.sessions_closed
            && let Some(side) = columns.iter().position(|c| c.contains(&SESSIONS))
        {
            columns[side].retain(|&id| id != SESSIONS);
            self.docks.closed_sessions = Some((
                side,
                floating[SESSIONS]
                    .filter(|r| r.iter().all(|v| v.is_finite()) && r[2] > 0. && r[3] > 0.),
            ));
        }
        // With messages to show, the panel keeps its place and size. Those of
        // an earlier run are gone: it only remembers its place.
        self.docks.closed_messages = restore_messages(&mut columns, floating[MESSAGES], show_messages);
        self.docks.columns = columns;
        self.docks.widths = prefs.widths;
        self.docks.expanded = prefs.expanded;
        for (i, panel) in saved.iter().enumerate() {
            let Some(panel) = panel else { continue };
            // ListDockSpace.restore_panel: a bar is never folded.
            self.docks.folded[i] = restored_folded(panel.folded, self.dock_only(i));
            self.docks.scales[i] = restored_scale(panel.scale);
            self.docks.weights[i] = if panel.weight.is_finite() && panel.weight > 0. { panel.weight } else { 1. };
            self.docks.rows[i] = panel.row.min(self.docks.panel_count());
        }
        self.docks.band_rows = prefs.band_rows.clone().map(|heights| {
            heights.into_iter().map(|h| if h.is_finite() { h.max(MIN_BAND_HEIGHT) } else { DEFAULT_ROW_HEIGHT }).collect()
        });
        let mut placement = self.docks.placement();
        placement.compact(2);
        placement.compact(3);
        self.docks.place(placement);
        for id in bars_home {
            let Some(spec) = self.settings.mods.get(self.docks.name(id)) else { continue };
            if let Some(side) = SIDES.iter().position(|s| Some(*s) == spec.place).filter(|&side| side >= 2) {
                let height = spec.size.map_or(DEFAULT_ROW_HEIGHT, |s| s as f32);
                self.docks.dock_band_after(id, side, height, false, spec.after.as_deref());
            }
        }
        // A saved band the mod no longer allows keeps its configured place.
        if let Some(top) = prefs.status_top.filter(|&top| self.status_allows(top)) {
            self.docks.status_top = top;
            self.docks.status_moved = true;
        }
        let enabled = self.settings.mods.get("status-line").is_some_and(|spec| spec.enabled != Some(false));
        self.docks.restore_status(prefs, enabled);
        self.docks.overlay_scales = prefs.overlay_scales.iter().map(|(name, &scale)| (name.clone(), restored_scale(scale))).collect();
        self.docks.closed = (0..self.docks.panel_count())
            .map(|i| {
                saved[i]
                    .and_then(|p| p.closed)
                    .filter(|c| c.side < 4 && !self.docks.panel_open(i) && (i != SESSIONS || prefs.sessions_closed) && i != MESSAGES)
            })
            .collect();
        self.docks.restore_closed_floating(prefs);
        // Restore placement without opening a camera on startup.
        if !self.hands.open {
            if let Some(side) = self.docks.side_of(HANDS) {
                self.docks.closed[HANDS] = Some(self.docks.closing_place(HANDS, side));
                self.docks.remove_panel(HANDS);
            }
            if let Some(bounds) = floating[HANDS].take() {
                self.docks.last_floating[HANDS] = Some(bounds);
                self.docks.closed_floating[HANDS] = true;
                self.docks.closed[HANDS] = None;
            }
        }
        // ListDockSpace: Cmd+B's hidden docks are window state only; every
        // launch shows them.
        for (id, rect) in floating.iter().enumerate() {
            if (id == SESSIONS && prefs.sessions_closed) || (id == MESSAGES && !show_messages) {
                continue;
            }
            if let Some([x, y, w, h]) = *rect
                && [x, y, w, h].iter().all(|v| v.is_finite())
                && w > 0.
                && h > 0.
            {
                let result = self.float_panel(
                    id,
                    Bounds::new(point(px(x), px(y)), size(px(w), px(h))),
                    false,
                    win,
                    cx,
                );
                self.result(result, cx);
            }
        }
        self.sync_resource_subscription(cx);
        cx.notify();
    }

    /// Double-click on a sidebar's gap: `toggle_fold(side, true)`. The
    /// sidebar folds to its rail or unfolds, sliding like Cmd+B: the frame
    /// on screen holds until the workspace has reflowed, then the edge moves
    /// over it. Again mid-way reverses from where the edge is.
    pub fn fold_sidebar(&mut self, side: usize, window: &Window, cx: &mut Context<Self>) {
        let (w, h) = (f32::from(window.viewport_size().width), f32::from(window.viewport_size().height) - self.chrome_height());
        if self.docks.hidden {
            self.docks.toggle_width(side);
            self.save_docks(cx);
            cx.notify();
            return;
        }
        let from = self.docks.shown_insets(w, h);
        let moves_workspace = graffitty_scene_core::main_detent::dock_transition_moves_workspace(
            self.frames_main(),
            self.geometry.is_some(),
        );
        if !moves_workspace {
            self.main_size.hold_layout(true, from, self.tab);
            if let Some((_, _, tab, _, view, _)) = self.resize_anchor
                && Some(tab) == self.tab
            {
                self.adaptive.hold_docks(tab, view, from);
            }
        }
        if moves_workspace {
            self.capture_held_panes();
        }
        self.docks.start_fold(side, from, moves_workspace, self.live_dock_view());
        self.save_docks(cx);
        cx.notify();
    }

    /// Each terminal's content as a workspace-moving slide (Cmd+B or a
    /// sidebar fold) begins. A reversal keeps the last complete repaint.
    fn capture_held_panes(&mut self) {
        let Some(tab) = self.tab else { return };
        let panes: Vec<_> = self.frames.iter()
            .filter(|(id, _)| self.pane_rects.contains_key(&pane_id::address(**id)))
            .filter_map(|(&id, frame)| Some((
                id,
                frame.clone(),
                self.terminal_decorations.get(&id).cloned(),
                super::dock_slide::live_grid(self.mirrors.get(&id))?,
            )))
            .collect();
        self.held_panes.capture(tab, panes);
    }

    pub(super) fn clear_panel_text_menu(&mut self, panel: usize) {
        match panel {
            MESSAGES => self
                .messages
                .clear_menu_for(|view| view == crate::selectable::TextView::Messages),
            NOTIFICATIONS => self
                .messages
                .clear_menu_for(|view| matches!(view, crate::selectable::TextView::Notice(_))),
            _ => {}
        }
    }

    /// Wayland: opens the floating panels again that `show_floating` closed.
    fn reopen_floating(&mut self, focused: Option<usize>, cx: &mut Context<Self>) {
        let owner = cx.entity();
        let host = self.host_window;
        for panel in 0..self.docks.panel_count() {
            let Some(detached) = self.docks.floating[panel].take_if(|d| d.window.is_some()) else { continue };
            let [x, y, w, h] = detached.bounds.get();
            self.docks.columns[detached.home].push(panel);
            let owner = owner.clone();
            cx.defer(move |cx| {
                let _ = host.update(cx, |_, win, cx| {
                    owner.update(cx, |ui, cx| {
                        let bounds = Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
                        let result = ui.float_panel(panel, bounds, focused == Some(panel), win, cx);
                        ui.result(result, cx);
                    });
                });
            });
        }
    }

    pub fn toggle_docks(&mut self, cx: &mut Context<Self>) {
        self.toggle_docks_for(None, cx);
    }

    /// [`Self::toggle_docks`], giving the keyboard to a floating panel it opens again.
    fn toggle_docks_for(&mut self, focused: Option<usize>, cx: &mut Context<Self>) {
        self.docks.hidden = !self.docks.hidden;
        let hidden = self.docks.hidden;
        if hidden {
            self.clear_panel_text_menu(MESSAGES);
            self.clear_panel_text_menu(NOTIFICATIONS);
        }
        let start = match &self.docks.slide {
            Some(slide) => slide.current(),
            None if hidden => SlideStart::Shown,
            None => SlideStart::Collapsed,
        };
        // The main view reflows for the new reservation; hold the frame on
        // screen until it has. A navigated camera, or a held pane drag,
        // offers no new area and only moves the panels.
        let moves_workspace = graffitty_scene_core::main_detent::dock_transition_moves_workspace(
            self.frames_main(),
            self.geometry.is_some(),
        );
        if !moves_workspace
            && let Some((_, _, tab, _, view, old_insets)) = self.resize_anchor
            && Some(tab) == self.tab
        {
            self.adaptive.hold_docks(tab, view, old_insets);
            self.main_size.hold_layout(true, old_insets, Some(tab));
        }
        if moves_workspace {
            self.capture_held_panes();
        }
        let resting = moves_workspace && !self.live_dock_view();
        // Reversed while waiting: the image on screen stays.
        let hold = super::dock_slide::slide_hold(resting, &mut self.docks.freeze);
        self.docks.slide = Some(Slide::new(hidden, start, hold, moves_workspace).after(self.docks.slide.as_ref()));
        // DockableWindow.set_workspace_active: floating panels hide with the
        // docks and come back with them; they never go to the Dock.
        let parent = self.host_window;
        if !hidden && !cfg!(target_os = "macos") && !crate::desktop_pointer::can_follow() {
            self.reopen_floating(focused, cx);
        } else {
            for window in self.docks.floating.iter().flatten().filter_map(|panel| panel.window) {
                let handle = window.into();
                cx.defer(move |cx| show_floating(cx, parent, handle, !hidden));
            }
        }
        self.sync_resource_subscription(cx);
        cx.notify();
    }

    pub(super) fn show_sessions(&mut self, cx: &mut Context<Self>) {
        if self.docks.floating[SESSIONS].is_some() && self.docks.hidden {
            self.toggle_docks_for(Some(SESSIONS), cx);
            // On its way back as a new window.
            if self.docks.floating[SESSIONS].is_none() {
                return;
            }
        }
        if let Some(panel) = &self.docks.floating[SESSIONS] {
            match panel.window {
                Some(handle) => cx.defer(move |cx| {
                    let _ = handle.update(cx, |_, win, _| win.activate_window());
                }),
                None => {
                    self.docks.raise(SESSIONS);
                    cx.notify();
                }
            }
            return;
        }
        let existing = self
            .docks
            .columns
            .iter()
            .position(|c| c.contains(&SESSIONS));
        let saved = self.docks.closed_sessions;
        // `[mods.sessions] place = "none"`, never placed yet: a window
        // (PanelWindow.default_dock_side), as for any mod panel.
        if existing.is_none()
            && saved.is_none()
            && self.docks.closed[SESSIONS].is_none()
            && self.settings.mods.get(PANELS[SESSIONS]).is_some_and(|m| m.enabled != Some(false) && floats_by_default(m))
        {
            self.open_floating(SESSIONS, cx);
            return;
        }
        let configured = self
            .settings
            .mods
            .get(PANELS[SESSIONS])
            .and_then(|m| m.place);
        let Some(side) = existing
            .or(saved.map(|(side, _)| side))
            .or_else(|| SIDES.iter().position(|s| Some(*s) == configured))
            .filter(|&i| self.panel_allows(SESSIONS, SIDES[i]))
            .or_else(|| SIDES.iter().position(|s| self.panel_allows(SESSIONS, *s)))
        else {
            return;
        };
        self.docks.closed_sessions = None;
        // Closed docked, it returns to its order, row and height there.
        let closed = self.docks.closed[SESSIONS].take().filter(|c| c.side == side && matches!(saved, Some((_, None))));
        match (existing, closed) {
            (Some(_), _) => {}
            (None, Some(closed)) => self.docks.reopen_at(SESSIONS, closed),
            (None, None) if side >= 2 => self.docks.dock_band(SESSIONS, side, DEFAULT_ROW_HEIGHT, false),
            (None, None) => self.docks.columns[side].push(SESSIONS),
        }
        if let Some((_, Some([x, y, w, h]))) = saved {
            let owner = self.host_window.downcast::<Desktop>().unwrap();
            cx.defer(move |cx| {
                let _ = owner.update(cx, |ui, win, cx| {
                    let bounds = Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
                    let result = ui.float_panel(SESSIONS, bounds, true, win, cx);
                    ui.result(result, cx);
                });
            });
            return;
        }
        if self.docks.hidden {
            self.toggle_docks(cx);
        }
        self.docks.folded[SESSIONS] = false;
        if existing.is_some() && side < 2 && self.docks.widths[side] < COMPACT * self.docks.side_scale(side) {
            self.docks.toggle_width(side);
        }
        self.save_docks(cx);
        cx.notify();
    }

    /// The mod view under the pointer that the font size keys resize: windows
    /// above this one first, then what this window draws, top to bottom.
    pub(super) fn zoom_target(&self, window: &Window, cx: &mut Context<Self>) -> Option<ZoomTarget> {
        // A phone's or tablet's pointer stays where a finger last touched.
        if self.touch.enabled && cfg!(any(target_os = "android", target_os = "ios")) {
            return None;
        }
        self.window_zoom_target(cx).or_else(|| {
            let at = window.mouse_position();
            let overlay = self.mod_panels.borrow().overlay_at(at);
            overlay.map(ZoomTarget::Overlay).or_else(|| self.docks.zoom_target_at(at))
        })
    }

    /// The floating panel or overlay window under the pointer, while the
    /// workspace has the keys.
    fn window_zoom_target(&self, cx: &mut Context<Self>) -> Option<ZoomTarget> {
        let overlays = self.mod_panels.borrow().overlay_windows();
        let panels: Vec<_> = self.docks.floating.iter().enumerate()
            .filter(|&(panel, _)| mod_panel::mod_index(panel).is_some())
            .filter_map(|(panel, f)| Some((panel, f.as_ref()?.window?)))
            .collect();
        if overlays.is_empty() && panels.is_empty() {
            return None;
        }
        let (cursor, _) = global_cursor()?;
        let over = |window: &mut Window| {
            dock_pointer(window, cursor)
                .is_some_and(|at| Bounds::new(Point::default(), window.viewport_size()).contains(&at))
        };
        for (name, handle) in overlays {
            if handle.update(cx, |_, window, _| over(window)).unwrap_or(false) {
                return Some(ZoomTarget::Overlay(name));
            }
        }
        panels.into_iter()
            .find(|(_, handle)| handle.update(cx, |_, window, _| over(window)).unwrap_or(false))
            .map(|(panel, _)| ZoomTarget::Panel(panel))
    }

    pub(super) fn zoom(&mut self, target: ZoomTarget, direction: i32, cx: &mut Context<Self>) {
        match target {
            ZoomTarget::Panel(panel) => self.zoom_panel(panel, direction, cx),
            ZoomTarget::Overlay(name) => self.zoom_overlays(&name, direction, cx),
            ZoomTarget::StatusLine => {
                let next = zoom_scale(self.docks.status_scale, direction);
                if next == self.docks.status_scale {
                    return;
                }
                self.docks.status_scale = next;
                self.docks.show_status(self.docks.status_height > 0.);
                self.save_docks(cx);
                cx.notify();
            }
        }
    }

    /// Steps the magnification of mod `name`'s overlays: the previous and the
    /// new one, or `None` at the limit.
    pub(super) fn step_overlay_scale(&mut self, name: &str, direction: i32) -> Option<[f32; 2]> {
        let previous = self.docks.overlay_scale(name);
        let next = zoom_scale(previous, direction);
        if next == previous {
            return None;
        }
        if next == 1. {
            self.docks.overlay_scales.remove(name);
        } else {
            self.docks.overlay_scales.insert(name.to_owned(), next);
        }
        Some([previous, next])
    }

    /// Measures the status line for [`Self::zoom_target`].
    pub(super) fn measure_status_line(&self) -> impl IntoElement {
        measured(&self.docks.status_area)
    }

    /// Opens or closes the messages panel with the messages: it shows while
    /// any are unread, where it was last placed (the bottom at first).
    pub(super) fn sync_messages_panel(&mut self, win: &Window, cx: &mut Context<Self>) {
        self.messages.sync_shared(cx);
        let open = self.docks.panel_open(MESSAGES);
        if self.messages.is_open() == open {
            return;
        }
        if open {
            self.close_messages_panel(cx);
            return;
        }
        let (side, floating) = self.docks.closed_messages;
        if side >= 2 {
            // ListDockSpace.dock_default: Graffitty's messages take the outer row.
            self.docks.dock_band(MESSAGES, side, MESSAGES_HEIGHT, true);
        } else {
            if self.docks.columns[side].is_empty() {
                self.docks.widths[side] = 420.;
            }
            self.docks.columns[side].push(MESSAGES);
        }
        if let Some([x, y, w, h]) = floating {
            let bounds = Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
            let _ = self.float_panel(MESSAGES, bounds, false, win, cx);
        }
    }

    fn close_messages_panel(&mut self, cx: &mut Context<Self>) {
        if let Some(f) = self.docks.take_floating(MESSAGES) {
            self.docks.closed_messages = (f.home, Some(f.bounds.get()));
            self.docks.release_inline(MESSAGES);
            if let Some(window) = f.window {
                cx.defer(move |cx| {
                    let _ = window.update(cx, |_, w, _| w.remove_window());
                });
            }
        } else if let Some(side) = self.docks.remove_panel(MESSAGES) {
            self.docks.closed_messages = (side, None);
        }
    }

    /// Handle magnification and message copy/select-all shortcuts in a floating panel.
    pub(super) fn floating_panel_key(
        &mut self,
        panel: usize,
        k: &Keystroke,
        is_held: bool,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(action) = floating_key_action(panel, k, &self.settings.bindings, cfg!(target_os = "macos")) else {
            return false;
        };
        match action {
            FloatingKeyAction::CopyMessages => {
                if !is_held {
                    self.copy_messages(cx);
                }
            }
            FloatingKeyAction::SelectAllMessages => {
                if !is_held {
                    self.select_all_messages(cx);
                }
            }
            FloatingKeyAction::Zoom(direction) => self.zoom_panel(panel, direction, cx),
        }
        true
    }

    /// PanelWindow.zoom_step for a docked panel: the panel redraws at its new
    /// magnification and the dock follows (ListDockSpace.rescale).
    fn zoom_panel(&mut self, panel: usize, direction: i32, cx: &mut Context<Self>) {
        let previous = self.docks.scales[panel];
        let next = zoom_scale(previous, direction);
        if next == previous {
            return;
        }
        self.docks.scales[panel] = next;
        self.docks.rescale(panel, previous);
        self.save_docks(cx);
        cx.notify();
    }

    pub(super) fn float_panel(
        &mut self,
        panel: usize,
        mut bounds: Bounds<Pixels>,
        present: bool,
        win: &Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let Some(side) = self
            .docks
            .columns
            .iter()
            .position(|items| items.contains(&panel))
        else {
            return Ok(());
        };
        if self.docks.touch {
            self.float_inline(panel, rectangle(bounds), cx);
            return Ok(());
        }
        let owner = cx.entity();
        let parent_window = win.window_handle();

        // float_native: reachable on the display's usable area (no menu bar or Dock).
        if let Some(display) = win.display(cx) {
            let screen = display.visible_bounds();
            bounds.size = bounds.size.min(&screen.size);
            let last = crate::placement::last_origin(screen, bounds.size);
            bounds.origin.x = bounds.origin.x.clamp(screen.left(), last.x);
            bounds.origin.y = bounds.origin.y.clamp(screen.top(), last.y);
        }
        let title = self.panel_title(panel);
        let scale = win.logical_units_per_point();
        self.docks.begin_opening(panel, side, rectangle(bounds));
        win.defer(cx, move |_, cx| {
            // A server behind the window shows no panels. It restores the saved
            // docks when it is shown, so it neither opens nor saves this one.
            if owner.read(cx).background_server {
                owner.update(cx, |ui, _| { ui.docks.settle_opening(panel, false); });
                return;
            }
            // Already floating (raise it), or moved or closed meanwhile.
            let wanted = {
                let desktop = owner.read(cx);
                if let Some(detached) = &desktop.docks.floating[panel] {
                    Err(detached.window.filter(|_| present))
                } else {
                    let layout = &desktop.docks;
                    Ok(layout.columns[side].contains(&panel).then(|| layout.folded[panel]))
                }
            };
            let folded = match wanted {
                Ok(Some(found)) => found,
                unwanted => {
                    if let Err(Some(handle)) = unwanted {
                        let _ = handle.update(cx, |_, window, _| window.activate_window());
                    }
                    owner.update(cx, |ui, cx| ui.settle_opening(panel, false, cx));
                    return;
                }
            };
            let parent = owner.clone();
            let geometry = Rc::new(std::cell::Cell::new(rectangle(bounds)));
            let tracked = geometry.clone();
            // DockableWindow._apply_floating_fold: a folded panel opens as its
            // title; its bounds keep the expanded height.
            let mut opened = bounds;
            if folded {
                opened.size.height = px(FLOATING_TITLE) * (1. / scale);
            }
            let visible = present || !owner.read(cx).docks.hidden;
            let result = cx.open_window(
                WindowOptions {
                    #[cfg(target_os = "linux")]
                    app_id: Some(crate::DESKTOP_APP_ID.into()),
                    #[cfg(target_os = "macos")]
                    srgb_window: true,
                    show: visible,
                    focus: visible,
                    window_bounds: Some(WindowBounds::Windowed(opened)),
                    // The title names the window for the system; we draw no bar.
                    titlebar: Some(TitlebarOptions {
                        title: Some(title.into()),
                        appears_transparent: true,
                        traffic_light_position: None,
                    }),
                    is_minimizable: false,
                    // DockableWindow `transient`: above the workspace window,
                    // without a taskbar button. macOS attaches it (`set_child`).
                    #[cfg(not(target_os = "macos"))]
                    kind: WindowKind::Floating,
                    // Its title is ours; the system adds no second one.
                    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
                    window_decorations: Some(WindowDecorations::Client),
                    // The frame paints the rounded, translucent surface.
                    window_background: WindowBackgroundAppearance::Transparent,
                    ..Default::default()
                },
                move |window, cx| {
                    // DockableWindow._init: borderless, our own chrome.
                    make_borderless(window);
                    crate::window_frame::round_corners(window);
                    let weak = owner.downgrade();
                    window.on_window_should_close(cx, move |_, cx| {
                        let _ = weak.update(cx, |ui, cx| ui.close_floating(panel, cx));
                        false
                    });
                    cx.new(|cx| {
                        cx.observe_window_bounds(window, move |p: &mut FloatingPanel, w, cx| {
                            let mut rect = rectangle(w.window_bounds().get_bounds());
                            // DockableWindow.floating_rect: folded, the expanded height stays.
                            if p.owner.upgrade().is_some_and(|ui| ui.read(cx).docks.folded[panel]) {
                                rect[3] = tracked.get()[3];
                            }
                            if tracked.replace(rect) == rect { return; }
                            let owner = p.owner.clone();
                            let timer = cx.background_executor().clone();
                            p.bounds_save = Some(cx.spawn(async move |_, cx| {
                                timer.timer(std::time::Duration::from_millis(250)).await;
                                let _ = owner.update(cx, |ui, cx| ui.save_docks(cx));
                            }));
                        })
                        .detach();
                        cx.observe(&owner, |_, _, cx| cx.notify()).detach();
                        cx.observe_release_in(&owner, window, |_, _, win, _| win.remove_window())
                            .detach();
                        let focus = cx.focus_handle();
                        if present {
                            window.focus(&focus, cx);
                        }
                        cx.observe_window_activation(window, |panel: &mut FloatingPanel, win, _| {
                            // A started docking drag already consumed this press.
                            if !win.is_window_active() { panel.press = None; }
                        }).detach();
                        FloatingPanel {
                            bounds_save: None,
                            parent_window,
                            owner: owner.downgrade(),
                            panel,
                            focus,
                            press: None,
                            blur: None,
                        }
                    })
                },
            );
            parent.update(cx, |ui, cx| {
                match result {
                    Ok(handle) => {
                        let child = handle.into();
                        if ui.docks.hidden && !present {
                            cx.defer(move |cx| show_floating(cx, parent_window, child, false));
                        } else if ui.docks.moving.as_ref().is_none_or(|m| m.panel != panel) {
                            // DockableWindow.transient: it moves with the workspace window.
                            cx.defer(move |cx| set_child(cx, parent_window, child, true));
                        }
                        ui.docks.remove_panel(panel);
                        ui.clear_panel_text_menu(panel);
                        ui.docks.floating[panel] = Some(Detached {
                            window: Some(handle),
                            home: side,
                            bounds: geometry,
                        });
                        ui.sync_resource_subscription(cx);
                        ui.settle_opening(panel, true, cx);
                    }
                    Err(e) => {
                        ui.messages.record(e.to_string());
                        ui.settle_opening(panel, false, cx);
                    }
                }
                cx.notify();
            });
        });
        Ok(())
    }

    pub fn dock_motion(&mut self, e: &MouseMoveEvent, win: &Window, cx: &mut Context<Self>) {
        if let Some(Drag::Inline) = self.docks.drag {
            if e.pressed_button == Some(MouseButton::Left) {
                self.grab_motion(None, e.position, win, cx);
            } else {
                self.docks.drag = None;
                self.grab_release(None, cx);
            }
            return;
        }
        if e.pressed_button != Some(MouseButton::Left) {
            let mut changed = false;
            if let Some(Drag::Status(_, top, _)) = self.docks.drag {
                self.docks.status_moved |= top != self.docks.status_top;
                changed = true;
            }
            if let Some(Drag::Width { side, before, .. }) = self.docks.drag {
                self.docks.remember_expanded(side, before);
                changed = true;
            }
            if matches!(self.docks.drag, Some(Drag::Row { .. } | Drag::Divider { .. })) {
                changed = true;
            }
            self.docks.drag = None;
            if self.docks.moving.is_some() {
                return;
            }
            if let Some(settled) = self.docks.settled.take() {
                self.docks.place(settled);
                cx.notify();
            }
            if changed {
                self.save_docks(cx);
            }
            return;
        }
        if let Some(Drag::Row { side, row, origin, height }) = self.docks.drag {
            let grow = f32::from(e.position.y - origin.y) * if side == 3 { -1. } else { 1. };
            self.set_row_height(side, row, height + grow, win);
            cx.notify();
            return;
        }
        if let Some(Drag::Divider { side, panel, next, origin, weights }) = self.docks.drag {
            let travel = if side < 2 { e.position.y - origin.y } else { e.position.x - origin.x };
            self.drag_divider(side, panel, next, f32::from(travel), weights, win);
            cx.notify();
            return;
        }
        if let Some(Drag::Status(origin, was_top, None)) = self.docks.drag {
            self.drag_status_to(origin, was_top, e.position, win, cx);
            return;
        }
        if let Some(Drag::Panel(panel, origin, _, None)) = self.docks.drag {
            self.drag_panel_to(panel, origin, None, e.position, win, cx);
            return;
        }
        if let Some(Drag::Width { side, origin, shown, .. }) = self.docks.drag {
            self.set_dock_width(side, dragged_width(side, shown, origin, e.position), win);
            cx.notify();
        }
    }

    /// Top inset and drawable height of the dock layer in this native window.
    fn dock_viewport(&self, win: &Window) -> (f32, f32) {
        let height = f32::from(win.viewport_size().height);
        (self.tab_bar_height(), (height - self.chrome_height()).max(0.))
    }

    /// Sets a sidebar's or band's width, within what leaves the center its room.
    fn set_dock_width(&mut self, side: usize, width: f32, win: &Window) {
        let w = f32::from(win.viewport_size().width);
        let limit = if side < 2 {
            bands::sidebar_width_limit(
                w,
                !self.docks.columns[side ^ 1].is_empty(),
                self.docks.center_width,
                self.docks.gap,
            )
        } else {
            let h = self.dock_viewport(win).1.max(1.);
            let insets = self.docks.insets(w, h);
            // The status line's room comes out of the band's limit on either side of it.
            let bar = if side == if self.docks.status_top { 2 } else { 3 } && self.docks.status_height > 0. {
                self.docks.status_height + self.docks.gap
            } else {
                0.
            };
            (h - insets[side ^ 1] - bar - MIN_HEIGHT - self.docks.gap).max(MIN_PANEL)
        };
        self.docks.widths[side] = width.clamp(MIN_PANEL, limit);
    }

    /// DockableListPanel's divider after `panel`: across the gap to `next`,
    /// reaching a little into `panel`, never into the next one's title row
    /// or a folded panel's own header/close button.
    fn divider(
        &self,
        side: usize,
        panel: usize,
        next: usize,
        folded: bool,
        header: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let hit = if side < 2 {
            stack_divider_reach(self.docks.touch, folded, header)
        } else {
            edge_reach(self.docks.touch)
        };
        let gap = self.docks.gap;
        div()
            .id(("dock-divider", panel))
            .role(Role::Splitter)
            .aria_label(self.label("Resize stacked panels"))
            .on_a11y_action(gpui::accesskit::Action::Increment, {
                let owner = cx.weak_entity();
                move |_, window, cx| {
                    let _ = owner.update(cx, |ui, cx| ui.step_divider(side, panel, next, SPLITTER_STEP, window, cx));
                }
            })
            .on_a11y_action(gpui::accesskit::Action::Decrement, {
                let owner = cx.weak_entity();
                move |_, window, cx| {
                    let _ = owner.update(cx, |ui, cx| ui.step_divider(side, panel, next, -SPLITTER_STEP, window, cx));
                }
            })
            .absolute()
            .occlude()
            .when_else(
                side < 2,
                |d| d.left_0().right_0().bottom(px(-gap)).h(px(gap + hit)).cursor_row_resize(),
                |d| d.top_0().bottom_0().right(px(-gap)).w(px(gap + hit)).cursor_col_resize(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |ui, e: &MouseDownEvent, _, cx| {
                    ui.begin_mouse_dock_input(|ui| {
                        let weights = (ui.docks.weights[panel], ui.docks.weights[next]);
                        ui.docks.drag = Some(Drag::Divider { side, panel, next, origin: e.position, weights });
                    });
                    cx.stop_propagation();
                }),
            )
            .child(self.handle_touch_target(Handle::Divider { side, panel, next }, cx))
    }

    /// DockableListPanel.resize_to for a divider: the pointer's travel over
    /// the stack's or row's flexible length moves weight between the two.
    fn drag_divider(&mut self, side: usize, panel: usize, next: usize, travel: f32, weights: (f32, f32), win: &Window) {
        let w = f32::from(win.viewport_size().width);
        let h = self.dock_viewport(win).1.max(1.);
        let insets = self.docks.insets(w, h);
        let gap = self.docks.gap;
        // In a band, the divider shares out its own row ("band_weight").
        let items = if side < 2 {
            self.docks.columns[side].clone()
        } else {
            self.docks.placement().rows_of(side).into_iter().find(|r| r.contains(&panel)).unwrap_or_default()
        };
        let (length, minimum) = if side < 2 {
            (h - 2. * gap, MIN_HEIGHT)
        } else {
            (w - insets[0] - insets[1] - 2. * gap, MIN_PANEL)
        };
        let total: f32 = items.iter().map(|&p| self.docks.weights[p]).sum();
        let (weight, rest) = divided(weights, travel, total, flexible(length, items.len(), minimum, gap));
        self.docks.weights[panel] = weight;
        self.docks.weights[next] = rest;
    }

    /// Raw contacts on a resize handle ([`HandleTouch`]).
    fn handle_touch_target(&self, handle: Handle, cx: &mut Context<Self>) -> impl IntoElement {
        let owner = cx.weak_entity();
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |_, hitbox, window, _| {
                window.on_mouse_event(move |e: &TouchEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    let over = e.phase == TouchPhase::Started && hitbox.is_hovered(window);
                    let claimed = owner.update(cx, |ui, cx| ui.handle_touch(handle, e, over, window, cx)).unwrap_or(false);
                    if claimed {
                        cx.stop_propagation();
                    }
                });
            },
        )
        .absolute()
        .inset_0()
    }

    /// Raw contacts on a [`PressButton`]: its pressed look while a finger
    /// holds it ([`button_press_step`]). Never claims the contact. The
    /// button must be `.relative()`.
    pub(super) fn button_touch_target(&self, button: PressButton, cx: &mut Context<Self>) -> impl IntoElement {
        let owner = cx.weak_entity();
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds, hitbox, window, _| {
                window.on_mouse_event(move |e: &TouchEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    let over = e.phase == TouchPhase::Started && hitbox.is_hovered(window);
                    let _ = owner.update(cx, |ui, cx| {
                        let next = button_press_step(ui.docks.button_press, button, bounds, e, over);
                        if next != ui.docks.button_press {
                            ui.docks.button_press = next;
                            cx.notify();
                        }
                    });
                });
            },
        )
        .absolute()
        .inset_0()
    }

    /// Raw contacts landing on a docked panel's title row (so dragging starts
    /// immediately on finger motion without waiting for a 450 ms long press).
    fn panel_touch_target(&self, panel: usize, fold: bool, cx: &mut Context<Self>) -> impl IntoElement {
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
                        .update(cx, |ui, cx| {
                            if ui.has_active_dock_touch(e.id) {
                                ui.cancel_dock_drag(cx);
                                return true;
                            }
                            if ui.docks.drag.is_some() || ui.docks.width_touch.is_some() || ui.docks.grab.is_some() {
                                return false;
                            }
                            ui.docks.drag = Some(Drag::Panel(panel, e.position, fold, Some(e.id)));
                            true
                        })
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

    /// Raw contacts landing on the status line body to drag it between top and bottom.
    pub(super) fn status_touch_target(&self, cx: &mut Context<Self>) -> impl IntoElement {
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
                        .update(cx, |ui, cx| {
                            if ui.has_active_dock_touch(e.id) {
                                ui.cancel_dock_drag(cx);
                                return true;
                            }
                            if ui.docks.drag.is_some() || ui.docks.width_touch.is_some() || ui.docks.grab.is_some() {
                                return false;
                            }
                            ui.docks.drag = Some(Drag::Status(e.position, ui.docks.status_top, Some((e.id, false))));
                            // Let `script_panel(2)` and GPUI's recognizer see the start so a tap clicks.
                            false
                        })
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

    fn drag_status_to(&mut self, origin: Point<Pixels>, was_top: bool, position: Point<Pixels>, win: &Window, cx: &mut Context<Self>) {
        let moved = f32::from(position.x - origin.x).hypot(f32::from(position.y - origin.y));
        if moved >= 8. {
            let h = self.dock_viewport(win).1;
            let y = f32::from(position.y) - self.dock_viewport(win).0;
            let insets = self.docks.insets(f32::from(win.viewport_size().width), h);
            let top = status_band(was_top, y, h, insets, drop_reach(self.docks.touch));
            // ListDockSpace plans only the bands `sides` allows.
            let top = if self.status_allows(top) { top } else { self.docks.status_top };
            if top != self.docks.status_top {
                self.docks.status_top = top;
                cx.notify();
            }
        }
    }

    fn drag_panel_to(
        &mut self,
        panel: usize,
        origin: Point<Pixels>,
        contact: Option<TouchId>,
        position: Point<Pixels>,
        win: &Window,
        cx: &mut Context<Self>,
    ) {
        let moved = f32::from(position.x - origin.x).hypot(f32::from(position.y - origin.y));
        if moved >= 8. || self.docks.settled.is_some() {
            let settled = self.settled_placement();
            let slot = self.dock_slot(panel, position, &settled, win);
            // A bar stays in the docks (PanelWindow.dock_only).
            if slot.is_none() && moved >= 8. && !self.dock_only(panel) {
                // DockableListPanel.drag_to: away from every dock the panel
                // becomes its own window under the pointer, and the rest of
                // the drag moves that window.
                self.docks.drag = None;
                self.docks.settled = None;
                self.docks.show_slot(panel, None, &settled);
                self.detach_under_pointer(panel, origin, contact, position, &settled, win, cx);
                return;
            }
            if self.docks.show_slot(panel, slot, &settled) {
                cx.notify();
            }
        }
    }

    /// True while another finger already owns a dock resize, docked panel drag,
    /// or inline floating panel grab.
    pub(super) fn has_active_dock_touch(&self, id: TouchId) -> bool {
        self.docks.width_touch.is_some_and(|t| t.id != id)
            || self.docks.grab.is_some_and(|g| g.contact.is_some_and(|c| c != id.0))
            || matches!(
                self.docks.drag,
                Some(Drag::Panel(_, _, _, Some(c)) | Drag::Status(_, _, Some((c, _)))) if c != id
            )
    }

    /// A handle's stored sizes now (for cancel restore) and clamped rendered
    /// size on screen (for drag start without deadzone on narrow screens).
    fn handle_sizes(&self, handle: Handle, win: &Window) -> ((f32, f32), f32) {
        let w = f32::from(win.viewport_size().width);
        let h = self.dock_viewport(win).1.max(1.);
        let insets = self.docks.insets(w, h);
        match handle {
            Handle::Width(side) => {
                let stored = self.docks.widths[side];
                let shown = (insets[side] - self.docks.gap).clamp(MIN_PANEL, stored.max(MIN_PANEL));
                ((stored, 0.), shown)
            }
            Handle::Divider { panel, next, .. } => ((self.docks.weights[panel], self.docks.weights[next]), 0.),
            Handle::Row { side, row } => {
                let stored = self.docks.placement().heights_of(side).get(row).copied().unwrap_or(0.);
                let bar = if side == if self.docks.status_top { 2 } else { 3 } && self.docks.status_height > 0. {
                    self.docks.status_height + self.docks.gap
                } else {
                    0.
                };
                let limit = (insets[side] - bar - self.docks.gap).max(0.);
                let fitted = self.docks.fit_band(side, limit);
                let shown = fitted.get(row).copied().unwrap_or(stored);
                ((stored, 0.), shown)
            }
        }
    }

    /// Ends finger `id`'s resize ([`DockLayout::end_handle_touch`]), saving
    /// and repainting after a drag. Returns whether it was dragging.
    fn finish_handle_touch(&mut self, id: TouchId, lifted: bool, cx: &mut Context<Self>) -> bool {
        let Some(touch) = self.docks.end_handle_touch(id, lifted) else { return false };
        if touch.dragging {
            if lifted {
                self.save_docks(cx);
            }
            cx.notify();
        }
        touch.dragging
    }

    /// Whether `e` belongs to a finger resizing at `handle`.
    fn handle_touch(&mut self, handle: Handle, e: &TouchEvent, over: bool, win: &Window, cx: &mut Context<Self>) -> bool {
        if e.phase == TouchPhase::Started {
            // DockableListPanel._input: a second finger cancels a resize,
            // putting the sizes back.
            if let Some(touch) = self.docks.width_touch.filter(|t| t.id != e.id) {
                self.docks.width_touch = None;
                if touch.dragging {
                    self.docks.restore_handle(touch.handle, touch.before);
                    cx.notify();
                }
                return true;
            }
            if over && self.docks.width_touch.is_none() && self.docks.drag.is_none() && self.docks.grab.is_none() {
                let (before, shown) = self.handle_sizes(handle, win);
                self.docks.width_touch =
                    Some(HandleTouch { handle, id: e.id, start: e.position, before, shown, dragging: false });
            }
            // GPUI's recognizer sees it too, so a tap stays a click.
            return false;
        }
        let Some(mut touch) = self.docks.width_touch.filter(|t| t.id == e.id && t.handle == handle) else {
            return false;
        };
        match e.phase {
            TouchPhase::Moved => {
                let delta = e.position - touch.start;
                if !touch.dragging {
                    if f32::from(delta.x).hypot(f32::from(delta.y)) < 8. {
                        return false;
                    }
                    touch.dragging = true;
                    win.cancel_touch(e.id);
                }
                self.docks.width_touch = Some(touch);
                match handle {
                    Handle::Width(side) => {
                        let grow = [delta.x, -delta.x, delta.y, -delta.y][side];
                        self.set_dock_width(side, touch.shown + f32::from(grow), win);
                    }
                    Handle::Divider { side, panel, next } => {
                        let travel = if side < 2 { delta.y } else { delta.x };
                        self.drag_divider(side, panel, next, f32::from(travel), touch.before, win);
                    }
                    Handle::Row { side, row } => {
                        let grow = f32::from(delta.y) * if side == 3 { -1. } else { 1. };
                        self.set_row_height(side, row, touch.shown + grow, win);
                    }
                }
                cx.notify();
            }
            // DockableListPanel.finish(cancel): a cancelled touch puts the sizes back.
            phase => return self.finish_handle_touch(e.id, phase == TouchPhase::Ended, cx),
        }
        touch.dragging
    }

    /// Escape in the owner also cancels a panel which has just detached.
    pub(super) fn cancel_dock_move(&mut self, cx: &mut Context<Self>) -> bool {
        if let Some(panel) = self.docks.moving.as_ref().map(|m| m.panel) {
            return self.cancel_floating_move(panel, cx);
        }
        self.cancel_dock_drag(cx)
    }

    /// DockableListPanel.finish(true): Escape, a second finger or the window
    /// losing focus ends a docked panel's drag or a resize, restoring the
    /// docks as they were. Returns whether one ended.
    pub(super) fn cancel_dock_drag(&mut self, cx: &mut Context<Self>) -> bool {
        let mut ended = false;
        if let Some(touch) = self.docks.width_touch.take() {
            if touch.dragging {
                self.docks.restore_handle(touch.handle, touch.before);
                cx.notify();
            }
            ended = true;
        }
        if let Some(grab) = self.docks.grab {
            self.grab_cancel(grab.contact, cx);
            ended = true;
        }
        match self.docks.drag {
            Some(Drag::Width { side, before, .. }) => self.docks.widths[side] = before,
            Some(Drag::Panel(..)) => {
                if let Some(settled) = self.docks.settled.take() {
                    self.docks.place(settled);
                }
            }
            Some(Drag::Row { side, row, height, .. }) => self.docks.set_row_height(side, row, height),
            Some(Drag::Status(_, _, Some((_, false)))) => {
                self.docks.drag = None;
                return ended;
            }
            Some(Drag::Status(_, top, _)) => self.docks.status_top = top,
            Some(Drag::Divider { panel, next, weights, .. }) => {
                self.docks.weights[panel] = weights.0;
                self.docks.weights[next] = weights.1;
            }
            Some(Drag::Inline) => {}
            None => return ended,
        }
        self.docks.drag = None;
        cx.notify();
        true
    }

    fn begin_mouse_dock_input(&mut self, start: impl FnOnce(&mut Self)) {
        if !self.docks.touch_owns_pointer() {
            start(self);
        }
    }

    /// DockableListPanel.body_input for the status line, a bar with no
    /// title row: a press on its body drags it to the top or bottom band.
    pub(super) fn press_status_line(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if self.docks.drag.is_none() && !self.docks.touch_owns_pointer() {
            self.docks.drag = Some(Drag::Status(position, self.docks.status_top, None));
            cx.notify();
        }
    }

    pub fn dock_release(&mut self, e: &MouseUpEvent, win: &Window, cx: &mut Context<Self>) {
        if let Some(Drag::Width { side, before, .. }) = self.docks.drag {
            self.docks.drag = None;
            self.docks.remember_expanded(side, before);
            self.save_docks(cx);
            cx.notify();
            return;
        }
        if matches!(self.docks.drag, Some(Drag::Row { .. } | Drag::Divider { .. })) {
            self.docks.drag = None;
            self.save_docks(cx);
            cx.notify();
            return;
        }
        if let Some(Drag::Status(_, top, _)) = self.docks.drag {
            self.docks.drag = None;
            if top != self.docks.status_top {
                self.docks.status_moved = true;
            }
            self.save_docks(cx);
            cx.notify();
            return;
        }
        if let Some(Drag::Inline) = self.docks.drag {
            self.docks.drag = None;
            self.grab_release(None, cx);
            return;
        }
        let Some(Drag::Panel(panel, origin, fold, _)) = self.docks.drag.take() else {
            return;
        };
        self.finish_panel_release(panel, origin, fold, e.position, win, cx);
    }

    fn finish_panel_release(
        &mut self,
        panel: usize,
        origin: Point<Pixels>,
        fold: bool,
        position: Point<Pixels>,
        win: &Window,
        cx: &mut Context<Self>,
    ) {
        let settled = self.docks.settled.take().unwrap_or_else(|| self.docks.placement());
        let dx = f32::from(position.x - origin.x);
        let dy = f32::from(position.y - origin.y);
        if dx.hypot(dy) < 8. {
            self.docks.show_slot(panel, None, &settled);
            if fold {
                self.docks.folded[panel] = !self.docks.folded[panel];
                if self.docks.folded[panel] {
                    self.clear_panel_text_menu(panel);
                }
            }
        } else {
            let slot = self.dock_slot(panel, position, &settled, win);
            self.docks.show_slot(panel, slot, &settled);
            if slot.is_none() && !self.dock_only(panel) {
                self.detach_under_pointer(panel, origin, None, position, &settled, win, cx);
                // Detaching in this release handler has no remaining pointer to follow.
                self.docks.drag = None;
                self.docks.grab = None;
                self.save_docks(cx);
                return;
            }
        }
        self.save_docks(cx);
        cx.notify();
    }

    /// Opens a docked panel as its own window with its title under `pointer`,
    /// and, while the button stays down, moves that window with the pointer.
    /// Releasing over a dock docks it again (`floating_moved`).
    fn detach_under_pointer(
        &mut self,
        panel: usize,
        press: Point<Pixels>,
        contact: Option<TouchId>,
        pointer: Point<Pixels>,
        settled: &Placement,
        win: &Window,
        cx: &mut Context<Self>,
    ) {
        let ratio = self.grab_ratio(panel, press, settled, win);
        if self.docks.touch {
            self.detach_inline(panel, ratio, contact.map(|c| c.0), pointer, win, cx);
            return;
        }
        let units = win.logical_units_per_point();
        let ([w, h], _) = self.floating_rect(panel, units);
        let grab = point(px(grab_x(w * units, ratio)), px(FLOATING_TITLE / 2.)) * (1. / units);
        let bounds = Bounds::new(win.bounds().origin + pointer * (1. / units) - grab, size(px(w), px(h)));
        let result = self.float_panel(panel, bounds, false, win, cx);
        self.result(result, cx);
        cx.notify();
        self.follow_floating(panel, grab, cx);
    }

    /// DockableWindow._start_mac_move and _mac_drag_frame: while the button
    /// stays down, the floating window follows the pointer at its grab
    /// offset (points from its top-left), detached from the workspace window
    /// as AppKit throttles moving child windows; the dock under the pointer
    /// previews the panel, and the release docks it there.
    pub(super) fn follow_floating(&mut self, panel: usize, grab: Point<Pixels>, cx: &mut Context<Self>) {
        if global_cursor().is_none() {
            return;
        }
        if let Some(previous) = self.docks.moving.as_ref().map(|m| m.panel) {
            self.cancel_floating_move(previous, cx);
        }
        let token = std::rc::Rc::new(());
        self.docks.moving = Some(FloatingMove { panel, token: token.clone(), origin: None });
        let parent = self.host_window;
        let timer = cx.background_executor().clone();
        cx.spawn(async move |ui, cx| {
            let mut detached = false;
            loop {
                let Ok(Some((window, known))) = ui.update(cx, |ui, _| {
                    let m = ui.docks.moving.as_ref().filter(|m| std::rc::Rc::ptr_eq(&m.token, &token))?;
                    Some((ui.docks.floating[panel].as_ref().and_then(|f| f.window), m.origin.is_some()))
                }) else {
                    break;
                };
                let Some((cursor, pressed)) = global_cursor() else {
                    let _ = ui.update(cx, |ui, cx| ui.cancel_floating_move(panel, cx));
                    break;
                };
                if let Some(window) = window {
                    if !detached {
                        detached = true;
                        let _ = cx.update(|cx| set_child(cx, parent, window.into(), false));
                    }
                    let frame = window
                        .update(cx, |_, w, _| {
                            let frame = drag_origin(w);
                            place_title_at(w, cursor, grab);
                            frame
                        })
                        .ok()
                        .flatten();
                    if !known {
                        let _ = ui.update(cx, |ui, _| {
                            if let Some(m) = ui.docks.moving.as_mut() {
                                m.origin = frame;
                            }
                        });
                    }
                    let _ = parent.update(cx, |_, win, cx| {
                        ui.update(cx, |ui, cx| ui.floating_moved(panel, cursor, win, cx))
                    });
                }
                if !pressed {
                    let _ = ui.update(cx, |ui, cx| ui.finish_floating_move(panel, cx));
                    break;
                }
                timer.timer(std::time::Duration::from_millis(8)).await;
            }
        })
        .detach();
    }

    /// Clears any dock preview held on another `Desktop` window for `panel`.
    fn clear_cross_preview(&mut self, panel: usize, cx: &mut Context<Self>) {
        let Some(target) = self.docks.cross_preview.take() else { return };
        let key = self.docks.panel_key(panel);
        cx.defer(move |cx| {
            let _ = target.update(cx, |other_ui, _, other_cx| {
                if let Some(other_panel) = other_ui.docks.panel_by_key(&key)
                    && other_ui.docks.clear_preview(other_panel)
                {
                    other_cx.notify();
                }
            });
        });
    }

    /// Hit-tests all other `Desktop` windows (Multi-Monitor siblings first,
    /// matching `MonitorSubtabs.dock_window_at`) at desktop cursor position `cursor`.
    fn desktop_window_at(
        &self,
        cursor: Point<Pixels>,
        cx: &mut App,
    ) -> Option<(WindowHandle<Desktop>, Point<Pixels>)> {
        let me = self.host_window;
        let mut candidates: Vec<WindowHandle<Desktop>> = Vec::new();
        if let Some(member) = &self.monitor {
            for handle in member.handles().into_iter().rev() {
                if AnyWindowHandle::from(handle) != me {
                    candidates.push(handle);
                }
            }
        }
        for handle in cx.windows().into_iter().filter_map(|w| w.downcast::<Desktop>()) {
            if AnyWindowHandle::from(handle) != me && !candidates.contains(&handle) {
                candidates.push(handle);
            }
        }
        if let Some(stack) = cx.window_stack() {
            candidates.sort_by_key(|h| stack.iter().position(|w| *w == AnyWindowHandle::from(*h)).unwrap_or(usize::MAX));
        }
        for handle in candidates {
            let local = handle
                .update(cx, |_, win, _| {
                    let local = dock_pointer(win, cursor)?;
                    let view = win.viewport_size();
                    let inside = local.x >= px(0.)
                        && local.y >= px(0.)
                        && local.x < view.width
                        && local.y < view.height;
                    inside.then_some(local)
                })
                .ok()
                .flatten();
            if let Some(local) = local {
                return Some((handle, local));
            }
        }
        None
    }

    /// MonitorSubtabs._return_panels: transfers all docked and floating panels
    /// from this window back to `target` (e.g. when a Multi-Monitor window closes).
    #[allow(dead_code)] // Wired from monitor_windows.rs in Batch 2B.
    pub(super) fn return_panels_to(&mut self, target: WindowHandle<Desktop>, cx: &mut Context<Self>) {
        if AnyWindowHandle::from(target) == self.host_window {
            return;
        }
        if let Some(moving) = self.docks.moving.take() {
            self.clear_cross_preview(moving.panel, cx);
            self.docks.clear_preview(moving.panel);
        }
        let docked: Vec<(String, usize, bool, f32)> = self
            .docks
            .docked_panels()
            .into_iter()
            .map(|(panel, side)| {
                (
                    self.docks.panel_key(panel),
                    side,
                    self.docks.folded[panel],
                    self.docks.scales[panel],
                )
            })
            .collect();
        for &(panel, _) in &self.docks.docked_panels() {
            self.docks.remove_panel(panel);
        }
        let mut floating: Vec<(String, usize, bool, f32, [f32; 4])> = Vec::new();
        for panel in 0..self.docks.panel_count() {
            if let Some(detached) = self.docks.take_floating(panel) {
                let bounds = detached.bounds.get();
                floating.push((
                    self.docks.panel_key(panel),
                    detached.home,
                    self.docks.folded[panel],
                    self.docks.scales[panel],
                    bounds,
                ));
                self.docks.release_inline(panel);
                if let Some(handle) = detached.window {
                    cx.defer(move |cx| {
                        let _ = handle.update(cx, |_, w, _| w.remove_window());
                    });
                }
            }
        }
        if docked.is_empty() && floating.is_empty() {
            return;
        }
        cx.defer(move |cx| {
            let _ = target.update(cx, |dest, win, cx| {
                for (key, side, folded, scale) in docked {
                    let Some(panel) = dest.docks.panel_by_key(&key) else { continue };
                    if panel == HANDS || dest.docks.panel_open(panel) {
                        continue;
                    }
                    dest.docks.folded[panel] = folded;
                    dest.docks.scales[panel] = scale;
                    let allowed_side = if dest.panel_allows(panel, SIDES[side]) {
                        Some(side)
                    } else {
                        (0..4).find(|&s| dest.panel_allows(panel, SIDES[s]))
                    };
                    if let Some(side) = allowed_side {
                        if side >= 2 {
                            let height = if panel == MESSAGES {
                                MESSAGES_HEIGHT
                            } else {
                                DEFAULT_ROW_HEIGHT
                            };
                            dest.docks.dock_band(panel, side, height, panel == MESSAGES);
                        } else {
                            dest.docks.push_panel(panel, side);
                        }
                        dest.docks.hidden = false;
                    }
                }
                for (key, home, folded, scale, [x, y, w, h]) in floating {
                    let Some(panel) = dest.docks.panel_by_key(&key) else { continue };
                    if panel == HANDS || dest.docks.panel_open(panel) {
                        continue;
                    }
                    dest.docks.folded[panel] = folded;
                    dest.docks.scales[panel] = scale;
                    dest.docks.push_panel(panel, home);
                    let bounds = Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
                    let result = dest.float_panel(panel, bounds, false, win, cx);
                    dest.result(result, cx);
                }
                dest.sync_resource_subscription(cx);
                dest.save_docks(cx);
                cx.notify();
            });
        });
        self.sync_resource_subscription(cx);
        cx.notify();
    }

    /// DockableWindow._finish_drag: a previewed dock takes the panel and its
    /// window closes; otherwise the window stays where it was dropped.
    pub(super) fn finish_floating_move(&mut self, panel: usize, cx: &mut Context<Self>) {
        self.docks.moving = None;
        if let Some(target) = self.docks.cross_preview.take() {
            let key = self.docks.panel_key(panel);
            let folded = self.docks.folded[panel];
            let scale = self.docks.scales[panel];
            let committed = target
                .update(cx, |other_ui, _, other_cx| {
                    let Some(other_panel) = other_ui.docks.panel_by_key(&key) else {
                        return false;
                    };
                    if other_ui.docks.commit_preview(other_panel) {
                        other_ui.docks.folded[other_panel] = folded;
                        other_ui.docks.scales[other_panel] = scale;
                        other_ui.docks.hidden = false;
                        other_ui.sync_resource_subscription(other_cx);
                        other_ui.save_docks(other_cx);
                        other_cx.notify();
                        true
                    } else {
                        other_ui.docks.clear_preview(other_panel);
                        other_cx.notify();
                        false
                    }
                })
                .unwrap_or(false);
            if committed {
                self.docks.clear_preview(panel);
                self.docks.remove_panel(panel);
                if let Some(detached) = self.docks.take_floating(panel)
                    && let Some(handle) = detached.window
                {
                    cx.defer(move |cx| {
                        let _ = handle.update(cx, |_, w, _| w.remove_window());
                    });
                }
                self.sync_resource_subscription(cx);
                cx.notify();
                return;
            }
        }
        let previewed = self.docks.commit_preview(panel);
        let parent = self.host_window;
        if previewed && let Some(detached) = self.docks.take_floating(panel) {
            self.docks.hidden = false;
            if let Some(handle) = detached.window {
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |_, w, _| w.remove_window());
                });
            }
        } else if let Some(child) = self.docks.floating[panel].as_ref().and_then(|d| d.window) {
            let child = child.into();
            cx.defer(move |cx| {
                set_child(cx, parent, child, true);
                let _ = child.update(cx, |_, w, _| w.activate_window());
            });
        }
        self.save_docks(cx);
        cx.notify();
    }

    /// DockableWindow.cancel_native_drag: Escape puts the window back where
    /// the drag began and clears the dock preview. Returns whether a drag ended.
    pub(super) fn cancel_floating_move(&mut self, panel: usize, cx: &mut Context<Self>) -> bool {
        let Some(moving) = self.docks.moving.take_if(|m| m.panel == panel) else {
            return false;
        };
        self.clear_cross_preview(panel, cx);
        if let Some(settled) = self.docks.settled.take() {
            self.docks.show_slot(panel, None, &settled);
        }
        if let Some(child) = self.docks.floating[panel].as_ref().and_then(|d| d.window) {
            let parent = self.host_window;
            cx.defer(move |cx| {
                if let Some(frame) = moving.origin {
                    let _ = child.update(cx, |_, w, _| restore_origin(w, frame));
                }
                set_child(cx, parent, child.into(), true);
            });
        }
        cx.notify();
        true
    }

    /// The pointer of a moving floating panel window, in desktop points:
    /// preview the dock slot under it like a docked panel's drag. The slot
    /// is hit-tested against the layout from before the drag, so the
    /// preview it produces never moves the slot (no oscillation).
    pub(super) fn floating_moved(
        &mut self,
        panel: usize,
        cursor: Point<Pixels>,
        win: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.docks.floating[panel].is_none() || self.docks.drag.is_some() {
            return;
        }
        let peer = self.desktop_window_at(cursor, cx);
        if let Some(local) = dock_pointer(win, cursor) {
            let view = win.viewport_size();
            let inside = local.x >= px(0.)
                && local.y >= px(0.)
                && local.x < view.width
                && local.y < view.height;
            let covered = peer.is_some_and(|(target, _)| cx.window_stack().is_some_and(|stack| {
                above_source(&stack, self.host_window, target.into())
            }));
            if inside && !covered {
                self.clear_cross_preview(panel, cx);
                self.preview_floating(panel, local, win, cx);
                return;
            }
        }
        if self.docks.clear_preview(panel) {
            cx.notify();
        }
        // Cross-window docking: hit-test all other Desktop windows (including Multi-Monitor).
        // A camera belongs to its workspace window, including when floating.
        if panel != HANDS && let Some((target, local)) = peer {
            if self.docks.cross_preview.is_some_and(|prev| prev != target) {
                self.clear_cross_preview(panel, cx);
            }
            let key = self.docks.panel_key(panel);
            let previewed = target
                .update(cx, |other_ui, other_win, other_cx| {
                    let Some(other_panel) = other_ui.docks.panel_by_key(&key) else {
                        return false;
                    };
                    if other_ui.docks.panel_open(other_panel) && !other_ui.docks.previewing(other_panel) {
                        return false;
                    }
                    other_ui.preview_floating(other_panel, local, other_win, other_cx);
                    other_ui.docks.previewing(other_panel)
                })
                .unwrap_or(false);
            let next = previewed.then_some(target);
            if self.docks.cross_preview != next {
                self.docks.cross_preview = next;
                cx.notify();
            }
        } else {
            self.clear_cross_preview(panel, cx);
        }
    }

    /// Previews `panel` docked at the slot under `local`, a point in this
    /// window, or restores the settled docks when there is none.
    pub(super) fn preview_floating(
        &mut self,
        panel: usize,
        local: Point<Pixels>,
        win: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.update_floating_preview(panel, local, win) { cx.notify(); }
    }

    fn update_floating_preview(&mut self, panel: usize, local: Point<Pixels>, win: &Window) -> bool {
        let view = win.viewport_size();
        let inside = local.x >= px(0.)
            && local.y >= px(0.)
            && local.x < view.width
            && local.y < view.height;
        let settled = self.settled_placement();
        let slot = if inside { self.dock_slot(panel, local, &settled, win) } else { None };
        let changed = self.docks.show_slot(panel, slot, &settled);
        if slot.is_none() { self.docks.settled = None; }
        changed
    }

    /// Where a dropped panel lands: the nearest allowed edge within its dock's
    /// reach, and the slot among that edge's panels under the pointer. Hit-tests
    /// the layout from before the drag, not the live preview.
    fn dock_slot(&mut self, panel: usize, position: Point<Pixels>, settled: &Placement, win: &Window) -> Option<Slot> {
        let w = f32::from(win.viewport_size().width);
        let h = self.dock_viewport(win).1;
        let x = f32::from(position.x);
        let y = f32::from(position.y) - self.dock_viewport(win).0;
        // Past the window's edge is away from every dock.
        if x < 0. || x >= w || position.y < px(0.) || position.y >= win.viewport_size().height {
            return None;
        }
        let live = self.docks.placement();
        self.docks.place(settled.clone());
        let insets = self.docks.insets(w, h);
        let beyond = self.docks.beyond_status();
        self.docks.place(live);
        let allowed = std::array::from_fn(|i| self.panel_allows(panel, SIDES[i]));
        let room = Room { gap: self.docks.gap, center: self.docks.center_width };
        let (side, index) = drop_slot(allowed, insets, settled, panel, [x, y], [w, h], drop_reach(self.docks.touch), room)?;
        if side < 2 {
            return Some(Slot { side, index, row: None });
        }
        // ListDockSpace._plan_band, against the band without the panel.
        let mut rest = settled.clone();
        rest.remove(panel);
        let gap = self.docks.gap;
        let heights = rest.heights_of(side);
        let mut row_rects = bands::band_row_rects(
            BandSide::from_top(side == 2),
            BandRect::new(0., 0., w, h),
            insets[0],
            insets[1],
            0.,
            &heights,
            gap,
        );
        // The rows inside the status line leave it its room.
        let room = self.docks.status_room(side) * if side == 2 { 1. } else { -1. };
        for (rect, row) in row_rects.iter_mut().zip(rest.rows_of(side)) {
            if !row.iter().all(|panel| beyond.contains(panel)) {
                rect.y += room;
            }
        }
        let rects: Vec<(f32, f32)> = row_rects.iter().map(|r| (r.y, r.end_y())).collect();
        let (row, new) = bands::plan_row(&rects, y, gap);
        let index = if new {
            0
        } else {
            let members = &rest.rows_of(side)[row];
            let weights: Vec<f32> = members.iter().map(|&p| rest.weights[p]).collect();
            let cells = bands::band_row_cells(row_rects[row], &weights, gap);
            cells.iter().position(|cell| x < cell.center_x()).unwrap_or(members.len())
        };
        Some(Slot { side, index, row: Some((row, new)) })
    }

    /// DockableListPanel._drag_grab_ratio: where across its docked cell the
    /// title was pressed, 0 at the left edge and 1 at the right.
    fn grab_ratio(&self, panel: usize, press: Point<Pixels>, settled: &Placement, win: &Window) -> f32 {
        let w = f32::from(win.viewport_size().width);
        let h = self.dock_viewport(win).1;
        let insets = self.docks.insets(w, h);
        let x = f32::from(press.x);
        let Some(side) = settled.columns.iter().position(|c| c.contains(&panel)) else { return 0.5 };
        let (start, width) = match side {
            0 => (0., insets[0]),
            1 => (w - insets[1], insets[1]),
            _ => {
                let gap = self.docks.gap;
                let Some(members) = settled.rows_of(side).into_iter().find(|row| row.contains(&panel)) else { return 0.5 };
                let weights: Vec<f32> = members.iter().map(|&p| settled.weights[p]).collect();
                let (span_x, span_w) = bands::band_span(0., w, insets[0], insets[1], gap);
                let cells = bands::band_row_cells(BandRect::new(span_x, 0., span_w, 0.), &weights, gap);
                members
                    .iter()
                    .position(|&p| p == panel)
                    .and_then(|i| cells.get(i).map(|cell| (cell.x, cell.width)))
                    .unwrap_or((0., w))
            }
        };
        ((x - start) / width.max(1.)).clamp(0., 1.)
    }

    /// The docks as they were when the current drag began.
    fn settled_placement(&mut self) -> Placement {
        if self.docks.settled.is_none() {
            self.docks.settled = Some(self.docks.placement());
        }
        self.docks.settled.clone().unwrap()
    }

    /// ListDockSpace.band_height_limit: what a band's rows may take, leaving
    /// the terminal its minimum, the other band, and the status line.
    fn band_limit(&self, side: usize, win: &Window) -> f32 {
        let h = self.dock_viewport(win).1.max(1.);
        let p = self.docks.placement();
        let gap = self.docks.gap;
        let other = p.band_extent(side ^ 1, gap);
        let status = if self.docks.status_height > 0. { self.docks.status_height + gap } else { 0. };
        bands::band_height_limit(h, other, status, gap)
    }

    /// DockableListPanel.resize_to("band_height"): one row's height, within
    /// what the band's other rows leave.
    fn set_row_height(&mut self, side: usize, row: usize, height: f32, win: &Window) {
        let heights = self.docks.placement().heights_of(side);
        let gap = self.docks.gap;
        let others: f32 = heights.iter().enumerate().filter(|&(i, _)| i != row).map(|(_, h)| h + gap).sum();
        let limit = MIN_BAND_HEIGHT.max(self.band_limit(side, win) - others);
        self.docks.set_row_height(side, row, height.clamp(MIN_BAND_HEIGHT, limit));
    }

    fn step_sidebar_width(&mut self, side: usize, delta: f32, win: &Window, cx: &mut Context<Self>) {
        let before = self.docks.widths[side];
        self.set_dock_width(side, before + delta, win);
        self.docks.remember_expanded(side, before);
        self.save_docks(cx);
        cx.notify();
    }

    fn step_row_height(&mut self, side: usize, row: usize, fallback: f32, delta: f32, win: &Window, cx: &mut Context<Self>) {
        let current = self.docks.placement().heights_of(side).get(row).copied().unwrap_or(fallback);
        self.set_row_height(side, row, current + delta, win);
        self.save_docks(cx);
        cx.notify();
    }

    fn step_divider(&mut self, side: usize, panel: usize, next: usize, delta: f32, win: &Window, cx: &mut Context<Self>) {
        let weights = (self.docks.weights[panel], self.docks.weights[next]);
        self.drag_divider(side, panel, next, delta, weights, win);
        self.save_docks(cx);
        cx.notify();
    }
}

/// Accessible increment/decrement step (points) for VoiceOver/TalkBack splitters.
pub(super) const SPLITTER_STEP: f32 = 24.;

/// Adjusts a floating window's size along `edge` by `delta` points (positive grows).
fn step_floating_resize(edge: usize, delta: f32, window: &mut Window) {
    let dx = if matches!(edge, 0 | 3 | 5) { -delta } else if matches!(edge, 2 | 4 | 7) { delta } else { 0. };
    let dy = if matches!(edge, 0..=2) { -delta } else if matches!(edge, 5..=7) { delta } else { 0. };
    if let Some(frame) = native_frame(window) {
        let [fx, fy, fw, fh] = frame.map(|v| v as f32);
        let [x, top, w, h] = resized([fx, -(fy + fh), fw, fh], edge, [dx, dy]);
        set_native_frame(window, [x, -top - h, w, h].map(f64::from));
    } else {
        let scale = window.logical_units_per_point();
        let view = window.viewport_size();
        let w = (f32::from(view.width) / scale + if dx != 0. { delta } else { 0. }).max(FLOATING_MIN[0]);
        let h = (f32::from(view.height) / scale + if dy != 0. { delta } else { 0. }).max(FLOATING_MIN[1]);
        window.resize(size(px(w * scale), px(h * scale)));
    }
}

/// ListDockSpace.stack_flexible: what `count` panels of `minimum` each
/// leave of `length` to share by weight.
fn flexible(length: f32, count: usize, minimum: f32, gap: f32) -> f32 {
    (length - count as f32 * minimum - count.saturating_sub(1) as f32 * gap).max(1.)
}

/// DockableListPanel.resize_to: `travel` over the `flexible` length moves
/// that share of the `total` weight from the second panel to the first.
fn divided((first, second): (f32, f32), travel: f32, total: f32, flexible: f32) -> (f32, f32) {
    let floor = 0.001_f32.min((first + second) / 2.);
    let weight = (first + travel / flexible * total).clamp(floor, first + second - floor);
    (weight, first + second - weight)
}

/// ListDockSpace.plan for the status line: the band whose reach (its
/// extent, at least `reach`) the pointer is in; elsewhere it stays.
/// PanelWindow._ready's `title = tr(manifest.title)`: a mod's configured
/// title wins, built-ins included; Notifications and Messages, not mods,
/// keep their own; a mod without one shows its name. The caller localizes.
fn title_source<'a>(configured: Option<&'a str>, builtin: Option<&'a str>, name: &'a str) -> &'a str {
    configured.or(builtin).unwrap_or(name)
}

/// Whether a status line with `sides` may sit in the top band (`top`) or
/// the bottom one. No `sides` allows both.
fn status_side_allowed(sides: Option<&[Side]>, top: bool) -> bool {
    sides.is_none_or(|sides| sides.contains(if top { &Side::Top } else { &Side::Bottom }))
}

fn status_band(top: bool, y: f32, h: f32, insets: [f32; 4], reach: f32) -> bool {
    if y <= insets[2].max(reach) {
        true
    } else if h - y <= insets[3].max(reach) {
        false
    } else {
        top
    }
}

/// How far out an empty edge takes a drop: ListDockSpace's 32 points, 56
/// with touch controls.
fn drop_reach(touch: bool) -> f32 {
    if touch { 56. } else { 32. }
}

/// The docks' gap and the terminal's minimum width (ListDockSpace.gap and
/// center_minimum), for [`drop_slot`].
#[derive(Clone, Copy)]
struct Room {
    gap: f32,
    center: f32,
}

/// ListDockSpace.plan: where a dropped panel lands, from the settled layout
/// so a preview cannot move its own slot.
///
/// - Bands first: top, then bottom, when the pointer is over the span between
///   the sidebars and within `reach` of the band's occupied rows.
/// - Then the left, then the right sidebar: within its width and gap when
///   occupied, else within `reach`; refused when the terminal would be
///   narrower than its minimum.
/// - A sidebar slot is before the first settled, weighted cell whose centre
///   is past the pointer.
fn drop_slot(
    allowed: [bool; 4],
    insets: [f32; 4],
    settled: &Placement,
    panel: usize,
    [x, y]: [f32; 2],
    [w, h]: [f32; 2],
    reach: f32,
    room: Room,
) -> Option<(usize, usize)> {
    let others = |side: usize| -> Vec<usize> { settled.columns[side].iter().copied().filter(|&i| i != panel).collect() };
    let (left, right) = (!others(0).is_empty(), !others(1).is_empty());
    // _band_span: between the sidebars' edges, a gap in from each.
    let (span_start, span_width) = bands::band_span(
        0.,
        w,
        if left { insets[0] } else { 0. },
        if right { insets[1] } else { 0. },
        room.gap,
    );
    if span_width >= MIN_PANEL && x >= span_start && x <= span_start + span_width {
        for side in [2, 3] {
            let near = if side == 2 { y <= insets[2].max(room.gap) + reach } else { y >= h - insets[3].max(room.gap) - reach };
            if allowed[side] && near {
                return Some((side, 0));
            }
        }
    }
    let side = [0, 1].into_iter().find(|&side| {
        let occupied = if side == 0 { left } else { right };
        let edge = if occupied { insets[side] } else { reach };
        if side == 0 { x <= edge } else { x >= w - edge }
    })?;
    if !allowed[side] {
        return None;
    }
    let opposite = if side == 0 { right } else { left };
    if w < room.center + (MIN_PANEL + room.gap) * if opposite { 2. } else { 1. } {
        return None;
    }
    let items = others(side);
    let weights: Vec<f32> = items.iter().map(|&p| settled.weights[p]).collect();
    let cells = bands::weighted_spans(room.gap, h - 2. * room.gap, &weights, MIN_PANEL, room.gap);
    let index = cells.iter().position(|&(start, length)| y < start + length / 2.).unwrap_or(items.len());
    Some((side, index))
}

/// The docks with `panel` previewed at `slot`, or as settled. A sidebar the
/// panel opens shows at its last expanded width; a new band row gets the
/// panel's own row height (ListDockSpace._preferred_row_height).
fn preview(settled: &Placement, expanded: [f32; 4], panel: usize, slot: Option<Slot>) -> Placement {
    let mut next = settled.clone();
    let Some(Slot { side, index, row }) = slot else { return next };
    match row {
        None => {
            if next.columns[side].iter().all(|&i| i == panel) {
                next.widths[side] = expanded[side];
            }
            next.join_column(panel, side, index);
        }
        Some((row, true)) => {
            let own = (2..4).find(|&s| settled.columns[s].contains(&panel)).and_then(|s| {
                let rows = settled.rows_of(s);
                let at = rows.iter().position(|r| r.contains(&panel))?;
                settled.heights_of(s).get(at).copied()
            });
            let height = own.unwrap_or(if panel == MESSAGES { MESSAGES_HEIGHT } else { DEFAULT_ROW_HEIGHT });
            next.insert_row(panel, side, row, height);
        }
        Some((row, false)) => next.join_row(panel, side, row, index),
    }
    next
}

/// AppKit reports both the pointer and native window frame in desktop points,
/// increasing upwards. Dock hit tests start at the window's top-left.
#[cfg(any(target_os = "macos", test))]
fn local_dock_pointer(cursor: Point<Pixels>, frame: Bounds<Pixels>) -> Point<Pixels> {
    point(cursor.x - frame.left(), frame.origin.y + frame.size.height - cursor.y)
}

#[cfg(target_os = "macos")]
fn dock_pointer(win: &Window, cursor: Point<Pixels>) -> Option<Point<Pixels>> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let RawWindowHandle::AppKit(handle) = HasWindowHandle::window_handle(win).ok()?.as_raw() else {
        return None;
    };
    // The handle borrows GPUI's NSView for the lifetime of this call.
    let view = unsafe { handle.ns_view.cast::<objc2_app_kit::NSView>().as_ref() };
    let frame = view.window()?.frame();
    Some(local_dock_pointer(cursor, Bounds::new(
        point(px(frame.origin.x as f32), px(frame.origin.y as f32)),
        size(px(frame.size.width as f32), px(frame.size.height as f32)),
    )) * win.logical_units_per_point())
}

/// Moves a window so the desktop point `cursor` (AppKit points, increasing
/// upwards) sits `grab` from its top-left corner.
#[cfg(target_os = "macos")]
fn place_title_at(win: &Window, cursor: Point<Pixels>, grab: Point<Pixels>) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let Ok(handle) = HasWindowHandle::window_handle(win) else { return };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else { return };
    // The handle borrows GPUI's NSView for the lifetime of this call.
    let view = unsafe { handle.ns_view.cast::<objc2_app_kit::NSView>().as_ref() };
    let Some(window) = view.window() else { return };
    let top_left = objc2_foundation::NSPoint::new(
        f64::from(f32::from(cursor.x - grab.x)),
        f64::from(f32::from(cursor.y + grab.y)),
    );
    if window.frame().origin.x != top_left.x || window.frame().origin.y + window.frame().size.height != top_left.y {
        window.setFrameTopLeftPoint(top_left);
    }
}

#[cfg(not(target_os = "macos"))]
fn place_title_at(win: &Window, cursor: Point<Pixels>, grab: Point<Pixels>) {
    crate::desktop_pointer::place_at(win, cursor, grab);
}

/// DockableWindow.TITLE_HEIGHT.
pub(super) const FLOATING_TITLE: f32 = 24.;

/// DockableWindow.float_from_drag: the title stays under the pointer at the
/// same share of its width, 12 from the left and a title height from the right.
pub(super) fn grab_x(width: f32, ratio: f32) -> f32 {
    (width * ratio).clamp(12., 12f32.max(width - FLOATING_TITLE))
}
/// DockableWindow._layout_frame resize edge thickness.
const RESIZE_EDGE: f32 = 4.;
/// DockableWindow's minimum floating size: 40 wide, 100 tall.
const FLOATING_MIN: [f32; 2] = [40., 100.];
/// Cursors over the resize regions, in [`resize_regions`] order.
const RESIZE_CURSORS: [CursorStyle; 8] = [
    CursorStyle::ResizeUpLeftDownRight,
    CursorStyle::ResizeUpDown,
    CursorStyle::ResizeUpRightDownLeft,
    CursorStyle::ResizeLeftRight,
    CursorStyle::ResizeLeftRight,
    CursorStyle::ResizeUpRightDownLeft,
    CursorStyle::ResizeUpDown,
    CursorStyle::ResizeUpLeftDownRight,
];

/// DockableWindow._layout_frame: top-left, top, top-right, left, right,
/// bottom-left, bottom, bottom-right; each `[x, y, w, h]`, 4 points thick.
fn resize_regions(w: f32, h: f32) -> [[f32; 4]; 8] {
    let e = RESIZE_EDGE;
    let (iw, ih) = ((w - e * 2.).max(0.), (h - e * 2.).max(0.));
    [
        [0., 0., e, e],
        [e, 0., iw, e],
        [w - e, 0., e, e],
        [0., e, e, ih],
        [w - e, e, e, ih],
        [0., h - e, e, e],
        [e, h - e, iw, e],
        [w - e, h - e, e, e],
    ]
}

/// What a point in a floating panel window hits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChromeHit {
    Resize(usize),
    Close,
    Title,
    Body,
}

/// DockableWindow's chrome hit regions. Resize edges lie over everything and
/// are gone while folded; the close button is the title row's last 24
/// points. While a dock previews the panel the window has no chrome.
fn chrome_hit(w: f32, h: f32, folded: bool, previewing: bool, [x, y]: [f32; 2]) -> Option<ChromeHit> {
    if previewing || x < 0. || y < 0. || x >= w || y >= h {
        return None;
    }
    if !folded
        && let Some(edge) = resize_regions(w, h)
            .iter()
            .position(|&[rx, ry, rw, rh]| x >= rx && x < rx + rw && y >= ry && y < ry + rh)
    {
        return Some(ChromeHit::Resize(edge));
    }
    if y < FLOATING_TITLE {
        Some(if x >= w - FLOATING_TITLE { ChromeHit::Close } else { ChromeHit::Title })
    } else {
        (!folded).then_some(ChromeHit::Body)
    }
}

/// A window `[x, top, w, h]` (top-down) with `edge` dragged by `(dx, dy)`:
/// the opposite edges stay, and the size keeps [`FLOATING_MIN`].
fn resized([x, y, w, h]: [f32; 4], edge: usize, [dx, dy]: [f32; 2]) -> [f32; 4] {
    let (mut x, mut y, mut w, mut h) = (x, y, w, h);
    if matches!(edge, 0 | 3 | 5) {
        let right = x + w;
        w = (w - dx).max(FLOATING_MIN[0]);
        x = right - w;
    } else if matches!(edge, 2 | 4 | 7) {
        w = (w + dx).max(FLOATING_MIN[0]);
    }
    if matches!(edge, 0..=2) {
        let bottom = y + h;
        h = (h - dy).max(FLOATING_MIN[1]);
        y = bottom - h;
    } else if matches!(edge, 5..=7) {
        h = (h + dy).max(FLOATING_MIN[1]);
    }
    [x, y, w, h]
}

/// DisplayServer.window_start_resize: on macOS our loop follows the pointer
/// while the button is down; elsewhere the system resizes.
fn start_resize(edge: usize, window: &mut Window, cx: &mut Context<FloatingPanel>) {
    let (Some(frame), Some((start, _))) = (native_frame(window), global_cursor()) else {
        const EDGES: [ResizeEdge; 8] = [
            ResizeEdge::TopLeft,
            ResizeEdge::Top,
            ResizeEdge::TopRight,
            ResizeEdge::Left,
            ResizeEdge::Right,
            ResizeEdge::BottomLeft,
            ResizeEdge::Bottom,
            ResizeEdge::BottomRight,
        ];
        window.start_window_resize(EDGES[edge]);
        return;
    };
    let handle = window.window_handle();
    let timer = cx.background_executor().clone();
    // AppKit frames grow upwards; resize in top-down coordinates.
    let [fx, fy, fw, fh] = frame.map(|v| v as f32);
    let top_down = [fx, -(fy + fh), fw, fh];
    cx.spawn(async move |_, cx| {
        while let Some((now, true)) = global_cursor() {
            let delta = [f32::from(now.x - start.x), -f32::from(now.y - start.y)];
            let [x, top, w, h] = resized(top_down, edge, delta);
            let next = [x, -top - h, w, h].map(f64::from);
            if handle.update(cx, |_, w, _| set_native_frame(w, next)).is_err() {
                break;
            }
            timer.timer(std::time::Duration::from_millis(8)).await;
        }
    })
    .detach();
}

/// Resizes a floating window to `height` points, keeping its top edge.
fn set_window_height(window: &mut Window, height: f32) {
    if let Some([x, y, w, h]) = native_frame(window) {
        let height = f64::from(height);
        set_native_frame(window, [x, y + h - height, w, height]);
    } else {
        let width = window.viewport_size().width;
        window.resize(size(width, px(height * window.logical_units_per_point())));
    }
}

/// The window's AppKit frame `[x, y, w, h]`, in desktop points growing upwards.
#[cfg(target_os = "macos")]
fn native_frame(win: &Window) -> Option<[f64; 4]> {
    let f = ns_window(win)?.frame();
    Some([f.origin.x, f.origin.y, f.size.width, f.size.height])
}

#[cfg(not(target_os = "macos"))]
fn native_frame(_: &Window) -> Option<[f64; 4]> {
    None
}

#[cfg(target_os = "macos")]
fn set_native_frame(win: &Window, [x, y, w, h]: [f64; 4]) {
    use objc2_foundation::{NSPoint, NSRect, NSSize};
    if let Some(window) = ns_window(win) {
        window.setFrame_display(NSRect::new(NSPoint::new(x, y), NSSize::new(w, h)), true);
    }
}

#[cfg(not(target_os = "macos"))]
fn set_native_frame(_: &Window, _: [f64; 4]) {}

/// Where a floating panel's drag began, for `restore_origin`: its frame on
/// macOS, else its content's desktop pixel.
fn drag_origin(win: &Window) -> Option<[f64; 4]> {
    if cfg!(target_os = "macos") {
        return native_frame(win);
    }
    crate::desktop_pointer::origin(win).map(|[x, y]| [x.into(), y.into(), 0., 0.])
}

fn restore_origin(win: &Window, frame: [f64; 4]) {
    if cfg!(target_os = "macos") {
        set_native_frame(win, frame);
    } else {
        crate::desktop_pointer::move_to(win, [frame[0] as i32, frame[1] as i32]);
    }
}

/// Recomputes the window shadow from the transparent surface's current shape.
#[cfg(target_os = "macos")]
fn refresh_shadow(win: &Window) {
    if let Some(window) = ns_window(win) {
        window.invalidateShadow();
    }
}

#[cfg(not(target_os = "macos"))]
fn refresh_shadow(_: &Window) {}

#[cfg(target_os = "macos")]
fn ns_window(win: &Window) -> Option<objc2::rc::Retained<objc2_app_kit::NSWindow>> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let RawWindowHandle::AppKit(handle) = HasWindowHandle::window_handle(win).ok()?.as_raw() else {
        return None;
    };
    // The handle borrows GPUI's NSView for the lifetime of this call.
    let view = unsafe { handle.ns_view.cast::<objc2_app_kit::NSView>().as_ref() };
    view.window()
}

/// Draw only the panel's own chrome. AppKit routes performClose through
/// the standard close button, which requires both Titled and Closable even
/// when the button is hidden.
#[cfg(target_os = "macos")]
fn make_borderless(win: &Window) {
    if let Some(window) = ns_window(win) {
        use objc2_app_kit::{NSWindowButton, NSWindowStyleMask as Style, NSWindowTitleVisibility};
        window.setStyleMask(Style::Titled | Style::Closable | Style::FullSizeContentView);
        window.setTitleVisibility(NSWindowTitleVisibility::Hidden);
        window.setTitlebarAppearsTransparent(true);
        // Without its style mask a button turns gray but stays visible.
        for kind in [NSWindowButton::CloseButton, NSWindowButton::MiniaturizeButton, NSWindowButton::ZoomButton] {
            if let Some(button) = window.standardWindowButton(kind) {
                button.setHidden(true);
            }
        }
        window.setExcludedFromWindowsMenu(true);
    }
}

#[cfg(not(target_os = "macos"))]
fn make_borderless(_: &Window) {}

/// A dialog in a window of its own never goes full screen by itself. macOS
/// then gives it no full screen button, and window managers such as AeroSpace
/// let it float at its own size instead of tiling it. It stays resizable, and
/// opens above a full screen workspace window. Maximizing is off, and the title
/// bar is dark like the page below it.
#[cfg(target_os = "macos")]
pub(crate) fn keep_dialog_size(win: &Window) {
    if let Some(window) = ns_window(win) {
        use objc2_app_kit::{NSAppearance, NSAppearanceCustomization, NSAppearanceNameDarkAqua, NSWindowButton, NSWindowCollectionBehavior as Behavior};
        // SAFETY: a constant that AppKit defines.
        window.setAppearance(NSAppearance::appearanceNamed(unsafe { NSAppearanceNameDarkAqua }).as_deref());
        if let Some(zoom) = window.standardWindowButton(NSWindowButton::ZoomButton) { zoom.setEnabled(false); }
        window.setCollectionBehavior((window.collectionBehavior() - Behavior::FullScreenPrimary) | Behavior::FullScreenAuxiliary);
    }
}

#[cfg(not(target_os = "macos"))]
pub(crate) fn keep_dialog_size(_: &Window) {}

/// How many title bar buttons a person can use, and whether the window may have
/// one for full screen. macOS gives that button only to an app in the Dock,
/// which the test app is not, so this reads the window's own setting.
#[cfg(all(target_os = "macos", feature = "e2e"))]
pub(crate) fn title_buttons(win: &Window) -> Option<(usize, bool)> {
    use objc2_app_kit::{NSWindowButton, NSWindowCollectionBehavior as Behavior, NSWindowStyleMask as Style};
    let window = ns_window(win)?;
    let shown = [NSWindowButton::CloseButton, NSWindowButton::MiniaturizeButton, NSWindowButton::ZoomButton]
        .into_iter().filter_map(|kind| window.standardWindowButton(kind)).filter(|button| !button.isHidden() && button.isEnabled()).count();
    let full_screen = window.styleMask().contains(Style::Resizable)
        && !window.collectionBehavior().intersects(Behavior::FullScreenAuxiliary | Behavior::FullScreenNone);
    Some((shown, full_screen))
}

/// DockableWindow `transient = true`: on macOS a child window of the
/// workspace window, moving with it and staying above it.
#[cfg(target_os = "macos")]
fn set_child(cx: &mut App, parent: AnyWindowHandle, child: AnyWindowHandle, attached: bool) {
    let Ok(Some(parent)) = parent.update(cx, |_, w, _| ns_window(w)) else { return };
    let Ok(Some(child)) = child.update(cx, |_, w, _| ns_window(w)) else { return };
    if attached {
        if child.isVisible() {
            // SAFETY: both windows are live AppKit windows on the main thread.
            unsafe { parent.addChildWindow_ordered(&child, objc2_app_kit::NSWindowOrderingMode::Above) };
        }
    } else {
        parent.removeChildWindow(&child);
    }
}

#[cfg(not(target_os = "macos"))]
fn set_child(cx: &mut App, parent: AnyWindowHandle, child: AnyWindowHandle, attached: bool) {
    // An owned window moves on its own: a drag need not detach it.
    if attached {
        let _ = parent.update(cx, |_, parent, cx| {
            child.update(cx, |_, child, _| crate::desktop_pointer::set_owner(child, parent))
        });
    }
}

/// Hides a floating panel window with the docks, or shows it again above
/// the workspace window.
fn show_floating(cx: &mut App, parent: AnyWindowHandle, child: AnyWindowHandle, shown: bool) {
    #[cfg(target_os = "macos")]
    {
        let Ok((was_active, Some(window))) = child.update(cx, |_, w, _| (w.is_window_active(), ns_window(w))) else {
            return;
        };
        if shown {
            window.orderFront(None);
            set_child(cx, parent, child, true);
        } else {
            window.orderOut(None);
            if was_active {
                let _ = parent.update(cx, |_, w, _| w.activate_window());
            }
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let was_active = child
            .update(cx, |_, w, _| {
                let active = w.is_window_active();
                if crate::desktop_pointer::can_follow() {
                    crate::desktop_pointer::set_shown(w, shown);
                } else if !shown {
                    // Wayland cannot hide a window: `reopen_floating` brings it back.
                    w.remove_window();
                }
                active
            })
            .unwrap_or(false);
        if !shown && was_active {
            let _ = parent.update(cx, |_, w, _| w.activate_window());
        }
    }
}

/// DesktopBlur.apply_to: applies the desktop backdrop behind a floating panel
/// window, or removes it on `DesktopBackdrop::None`.
#[cfg(target_os = "macos")]
fn set_desktop_blur(win: &Window, backdrop: DesktopBackdrop) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    unsafe extern "C" {
        fn gft_set_window_blur(view: *mut std::ffi::c_void, radius: i32) -> bool;
    }
    let radius = match backdrop {
        DesktopBackdrop::Radius(radius) => radius,
        DesktopBackdrop::None => 0,
    };
    if let Ok(handle) = HasWindowHandle::window_handle(win)
        && let RawWindowHandle::AppKit(view) = handle.as_raw()
    {
        // SAFETY: GPUI's NSView outlives this call.
        unsafe { gft_set_window_blur(view.ns_view.as_ptr(), radius) };
    }
}

#[cfg(not(target_os = "macos"))]
fn set_desktop_blur(win: &Window, backdrop: DesktopBackdrop) {
    win.set_background_appearance(match backdrop {
        DesktopBackdrop::Appearance(appearance) => appearance,
        DesktopBackdrop::None => WindowBackgroundAppearance::Transparent,
    });
}

/// Windows and X11: desktop pixels; none on Wayland.
#[cfg(not(target_os = "macos"))]
fn dock_pointer(win: &Window, cursor: Point<Pixels>) -> Option<Point<Pixels>> {
    crate::desktop_pointer::local_pointer(win, cursor)
}

#[cfg(target_os = "macos")]
fn global_cursor() -> Option<(Point<Pixels>, bool)> {
    use objc2_app_kit::NSEvent;
    let at = NSEvent::mouseLocation();
    let pressed = NSEvent::pressedMouseButtons() & 1 != 0;
    Some((point(px(at.x as f32), px(at.y as f32)), pressed))
}

#[cfg(not(target_os = "macos"))]
fn global_cursor() -> Option<(Point<Pixels>, bool)> {
    crate::desktop_pointer::global_cursor()
}

#[cfg(test)]
mod docking_tests {
    use super::{
        Bounds, ChromeHit, FLOATING_TITLE, Placement, Room, Slot, chrome_hit, drop_slot, local_dock_pointer, point,
        preview, px, resize_regions, resized, size,
    };

    const ROOM: Room = Room { gap: 8., center: 320. };

    /// Hovering a dock slot with a dragged panel: every evaluation hit-tests
    /// the settled docks, so the preview it shows is the same each time and
    /// never feeds back into the next slot (the flicker this replaced).
    #[test]
    fn dock_preview_is_stable_while_hovering() {
        // Agents on the left, Sessions (1) floating, pane status at the bottom.
        let settled = Placement {
            columns: [vec![0], vec![], vec![], vec![2]],
            widths: [220., 44., 220., 28.],
            rows: vec![0; 6],
            band_rows: [vec![], vec![28.]],
            weights: vec![1.; 6],
        };
        let column = |slot: Option<(usize, usize)>| slot.map(|(side, index)| Slot { side, index, row: None });
        let expanded = [300., 320., 300., 300.];
        let allowed = [true, true, false, false];
        let insets = [228., 0., 0., 36.];
        let pointer = [20., 500.];
        let viewport = [1280., 760.];
        let slot = drop_slot(allowed, insets, &settled, 1, pointer, viewport, 32., ROOM);
        assert_eq!(slot, Some((0, 1)), "below the agents in the left column");
        let shown = preview(&settled, expanded, 1, column(slot));
        assert_eq!(shown.columns[0], vec![0, 1]);
        for _ in 0..8 {
            let again = drop_slot(allowed, insets, &settled, 1, pointer, viewport, 32., ROOM);
            assert_eq!(again, slot);
            assert_eq!(preview(&settled, expanded, 1, column(again)), shown);
        }
        // An empty sidebar opens at its expanded width, and only for the preview.
        let right = drop_slot(allowed, insets, &settled, 1, [1270., 300.], viewport, 32., ROOM);
        assert_eq!(right, Some((1, 0)));
        let opened = preview(&settled, expanded, 1, column(right));
        assert_eq!((opened.columns[1].clone(), opened.widths[1]), (vec![1], 320.));
        assert_eq!(preview(&settled, expanded, 1, None), settled);
        // Above the bottom band's only row is a new row, at the panel's own height.
        let row = preview(&settled, expanded, 1, Some(Slot { side: 3, index: 0, row: Some((0, true)) }));
        assert_eq!((row.rows_of(3), row.heights_of(3)), (vec![vec![1], vec![2]], vec![160., 28.]));
        // Away from every dock nothing previews; a disallowed edge never does.
        assert_eq!(drop_slot(allowed, insets, &settled, 1, [640., 380.], viewport, 32., ROOM), None);
        assert_eq!(drop_slot(allowed, insets, &settled, 1, [640., 750.], viewport, 32., ROOM), None);
    }

    /// Moving a docked panel within its own column hit-tests the others only.
    #[test]
    fn dock_slot_ignores_the_dragged_panel() {
        let mut settled = Placement {
            columns: [vec![0, 1, 2], vec![], vec![], vec![]],
            widths: [220., 44., 220., 28.],
            rows: vec![0; 6],
            band_rows: [vec![], vec![]],
            weights: vec![1.; 6],
        };
        let allowed = [true; 4];
        let insets = [228., 0., 0., 0.];
        // Two others share 760 less gaps: centres near 190 and 570.
        assert_eq!(drop_slot(allowed, insets, &settled, 1, [10., 100.], [1280., 760.], 32., ROOM), Some((0, 0)));
        assert_eq!(drop_slot(allowed, insets, &settled, 1, [10., 300.], [1280., 760.], 32., ROOM), Some((0, 1)));
        assert_eq!(drop_slot(allowed, insets, &settled, 1, [10., 700.], [1280., 760.], 32., ROOM), Some((0, 2)));
        // Weighted cells: a heavy first panel moves its own centre down to ~274.
        settled.weights[0] = 3.;
        assert_eq!(drop_slot(allowed, insets, &settled, 1, [10., 250.], [1280., 760.], 32., ROOM), Some((0, 0)));
    }

    /// ListDockSpace.plan: a band beats the sidebar under the same pointer,
    /// and a sidebar is refused when the terminal would get too narrow.
    #[test]
    fn bands_come_first_and_the_centre_keeps_its_minimum() {
        let settled = Placement {
            columns: [vec![0], vec![], vec![], vec![]],
            widths: [220., 44., 220., 28.],
            rows: vec![0; 6],
            band_rows: [vec![], vec![]],
            weights: vec![1.; 6],
        };
        let allowed = [true; 4];
        let insets = [228., 0., 0., 0.];
        assert_eq!(drop_slot(allowed, insets, &settled, 1, [300., 20.], [1280., 760.], 32., ROOM), Some((2, 0)));
        assert_eq!(drop_slot(allowed, insets, &settled, 1, [100., 20.], [1280., 760.], 32., ROOM), Some((0, 0)));
        assert_eq!(drop_slot(allowed, insets, &settled, 1, [355., 400.], [360., 760.], 32., ROOM), None);
    }

    /// DockableWindow's chrome: 24-point title with the close button at its
    /// end, 4-point resize edges over everything, nothing else.
    #[test]
    fn floating_chrome_hits_like_reference() {
        let (w, h) = (420., 560.);
        assert_eq!(FLOATING_TITLE, 24.);
        assert_eq!(chrome_hit(w, h, false, false, [100., 12.]), Some(ChromeHit::Title));
        assert_eq!(chrome_hit(w, h, false, false, [410., 12.]), Some(ChromeHit::Close));
        assert_eq!(chrome_hit(w, h, false, false, [100., 200.]), Some(ChromeHit::Body));
        assert_eq!(chrome_hit(w, h, false, false, [100., 2.]), Some(ChromeHit::Resize(1)));
        assert_eq!(chrome_hit(w, h, false, false, [2., 2.]), Some(ChromeHit::Resize(0)));
        assert_eq!(chrome_hit(w, h, false, false, [418., 12.]), Some(ChromeHit::Resize(4)));
        assert_eq!(chrome_hit(w, h, false, false, [418., 558.]), Some(ChromeHit::Resize(7)));
        assert_eq!(chrome_hit(w, h, false, false, [200., 558.]), Some(ChromeHit::Resize(6)));
        // Folded: only the title row, without edges.
        assert_eq!(chrome_hit(w, 24., true, false, [100., 2.]), Some(ChromeHit::Title));
        assert_eq!(chrome_hit(w, 24., true, false, [419., 2.]), Some(ChromeHit::Close));
        // While a dock previews the panel the window shows no chrome.
        assert_eq!(chrome_hit(w, h, false, true, [100., 12.]), None);
        assert_eq!(chrome_hit(w, h, false, false, [420., 12.]), None);
        let regions = resize_regions(w, h);
        assert_eq!(regions[1], [4., 0., 412., 4.]);
        assert_eq!(regions[7], [416., 556., 4., 4.]);
    }

    /// Edge resizing keeps the opposite edges and the 40 x 100 minimum.
    #[test]
    fn floating_resize_keeps_opposite_edges() {
        let window = [100., 50., 420., 560.];
        assert_eq!(resized(window, 7, [30., 40.]), [100., 50., 450., 600.]);
        assert_eq!(resized(window, 0, [30., 40.]), [130., 90., 390., 520.]);
        assert_eq!(resized(window, 3, [500., 0.]), [480., 50., 40., 560.]);
        assert_eq!(resized(window, 1, [0., 900.]), [100., 510., 420., 100.]);
        assert_eq!(resized(window, 4, [0., 30.]), [100., 50., 420., 560.]);
    }

    /// DockVisibilityTransition.play, step for step.
    #[test]
    fn sidebar_fold_slides_like_cmd_b() {
        use super::{Slide, SlideHold, SlideStart};
        let wide = [228., 0., 0., 36.];
        let rail = [60., 0., 0., 36.];
        let t = std::time::Instant::now();
        let step = std::time::Duration::from_millis(20);
        let mut fold = Slide::fold(SlideStart::At(wide), wide, super::SlideHold::Off, true);
        assert!(fold.is_fold() && !fold.holding());
        assert_eq!(fold.visual(rail, t), Some(wide));
        assert!(fold.visual(rail, t + step).unwrap()[0] < wide[0]);
        let path = super::DockSlide::new(wide, rail);
        let (first, second) = (wide[0] - path.sample(0.020)[0], path.sample(0.020)[0] - path.sample(0.040)[0]);
        assert_eq!((first, second), (1., 2.));
        assert_eq!(path.sample(2.), rail);
        let mid = fold.visual(rail, t + 2 * step + 5 * step).unwrap();
        assert!(mid[0] < wide[0] && mid[0] > rail[0] && mid[3] == 36., "only the folded edge moves");
        // Reversing mid-way unfolds from where the edge is, using the showing curve.
        let at = fold.current();
        assert_eq!(at, SlideStart::At(mid));
        assert_eq!(fold.visual(rail, t + 2 * step + 60 * step), None, "arrived");
        let mut unfold = Slide::fold(at, rail, super::SlideHold::Off, true);
        assert_eq!(unfold.visual(wide, t), Some(mid));
        let back = super::DockSlide::new(mid, wide);
        assert_eq!(back.sample(2.), wide);
        assert_eq!(unfold.visual(wide, t + step).unwrap()[0], mid[0] + ((wide[0] - mid[0]) / 4.).floor());
        // Compact and wide layouts use the same animated bounds as the workspace.
        let settings = graffitty_client_config::config::resolve_documents(vec![], graffitty_client_config::bindings::Platform::Macos).unwrap();
        let docks = super::DockLayout::new(&settings, true);
        let frame = [0., 32., 1280., 688.];
        for (mut slide, from, to) in [
            (Slide::fold(SlideStart::At(wide), wide, super::SlideHold::Off, true), wide, rail),
            (Slide::fold(SlideStart::At(rail), rail, super::SlideHold::Off, true), rail, wide),
        ] {
            let mut last = from[0];
            let mut ms = 0;
            while let Some(edge) = slide.visual(to, t + std::time::Duration::from_millis(ms)) {
                let length = docks.strips(0, edge[0] - 8.)[0].2;
                assert_eq!(length < super::COMPACT, edge[0] < super::COMPACT + 8.);
                assert!(edge[0] >= from[0].min(to[0]) && edge[0] <= from[0].max(to[0]), "between the two widths");
                assert!(if from[0] > to[0] { edge[0] <= last } else { edge[0] >= last }, "monotonic");
                let workspace = crate::dock_slide::main_rect(frame, edge);
                assert_eq!(workspace[0], 8. + length, "the workspace edge meets the panel's inner edge");
                last = edge[0];
                ms += 5;
            }
            assert!(ms > 100, "takes Cmd+B's steps, not a jump");
        }
        // Cmd+B keeps its own capture layout.
        assert_eq!(Slide::new(true, SlideStart::Shown, SlideHold::Capture, true).on_screen_layout(wide), wide);
        assert_eq!(Slide::new(false, SlideStart::Collapsed, SlideHold::Capture, true).on_screen_layout(wide), [0.; 4]);
    }

    #[test]
    fn pointer_hits_the_same_slot_on_offset_displays() {
        for display in [point(px(0.), px(0.)), point(px(1280.), px(-800.)), point(px(-1920.), px(300.))] {
            let frame = Bounds::new(display + point(px(100.), px(100.)), size(px(860.), px(540.)));
            let cursor = display + point(px(125.), px(410.));
            assert_eq!(local_dock_pointer(cursor, frame), point(px(25.), px(230.)));
        }
    }
}

pub(super) fn dock_pointer_in(win: &Window, cursor: Point<Pixels>) -> Option<Point<Pixels>> {
    dock_pointer(win, cursor)
}

/// Dock drags own the pointer until release: listen in the capture phase so
/// a terminal or panel under the pointer can neither see nor stop the events.
pub(super) fn capture(cx: &Context<Desktop>) -> impl IntoElement {
    let ui = cx.weak_entity();
    canvas(
        |_, _, _| (),
        move |_, _, win, _| {
            // DockableListPanel._input: drive touch-owned panel/status drags,
            // and cancel any dock drag or resize when a second finger lands.
            let fingers = ui.clone();
            win.on_mouse_event(move |e: &TouchEvent, phase, win, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                let _ = fingers.update(cx, |ui, cx| {
                    let mut cancel_mod = false;
                    let handled = 'docks: {
                        if e.phase == TouchPhase::Started {
                            break 'docks ui.has_active_dock_touch(e.id) && ui.cancel_dock_drag(cx);
                        }
                        // A resize's handle can leave the frame mid-drag (Cmd+B hides
                        // the docks, or its side empties). Its lift still ends here,
                        // so Main reflows instead of holding the old width.
                        if matches!(e.phase, TouchPhase::Ended | TouchPhase::Cancelled)
                            && ui.docks.width_touch.is_some_and(|t| t.id == e.id)
                        {
                            break 'docks ui.finish_handle_touch(e.id, e.phase == TouchPhase::Ended, cx);
                        }
                        if ui.docks.grab.is_some_and(|grab| grab.contact == Some(e.id.0)) {
                            match e.phase {
                                TouchPhase::Moved => ui.grab_motion(Some(e.id.0), e.position, win, cx),
                                TouchPhase::Ended => ui.grab_release(Some(e.id.0), cx),
                                TouchPhase::Cancelled => ui.grab_cancel(Some(e.id.0), cx),
                                _ => {}
                            }
                            break 'docks true;
                        }
                        match ui.docks.drag {
                            Some(Drag::Panel(panel, origin, fold, Some(c))) if c == e.id => {
                                match e.phase {
                                    TouchPhase::Moved => ui.drag_panel_to(panel, origin, Some(c), e.position, win, cx),
                                    TouchPhase::Ended => {
                                        ui.docks.drag = None;
                                        ui.finish_panel_release(panel, origin, fold, e.position, win, cx);
                                    }
                                    TouchPhase::Cancelled => {
                                        ui.cancel_dock_drag(cx);
                                    }
                                    _ => {}
                                }
                                true
                            }
                            Some(Drag::Status(origin, was_top, Some((c, dragging)))) if c == e.id => {
                                match e.phase {
                                    TouchPhase::Moved => {
                                        if !dragging {
                                            let moved = f32::from(e.position.x - origin.x)
                                                .hypot(f32::from(e.position.y - origin.y));
                                            if moved < 8. {
                                                break 'docks false;
                                            }
                                            ui.docks.drag = Some(Drag::Status(origin, was_top, Some((c, true))));
                                            win.cancel_touch(e.id);
                                            cancel_mod = true;
                                        }
                                        ui.drag_status_to(origin, was_top, e.position, win, cx);
                                        true
                                    }
                                    TouchPhase::Ended => {
                                        ui.docks.drag = None;
                                        if dragging {
                                            if was_top != ui.docks.status_top {
                                                ui.docks.status_moved = true;
                                            }
                                            ui.save_docks(cx);
                                            cx.notify();
                                            true
                                        } else {
                                            false
                                        }
                                    }
                                    TouchPhase::Cancelled => {
                                        if dragging {
                                            ui.cancel_dock_drag(cx);
                                            true
                                        } else {
                                            ui.docks.drag = None;
                                            false
                                        }
                                    }
                                    _ => dragging,
                                }
                            }
                            _ => false,
                        }
                    };
                    if cancel_mod {
                        ui.cancel_mod_touch(e.id, win, cx);
                    }
                    if handled {
                        cx.stop_propagation();
                    }
                });
            });
            let motion = ui.clone();
            win.on_mouse_event(move |e: &MouseMoveEvent, phase, win, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                let _ = motion.update(cx, |ui, cx| {
                    if ui.touch.status_mic_held() && win.window_handle().window_id() == ui.host_window.window_id() {
                        ui.touch_motion(e, win, cx);
                        cx.stop_propagation();
                        return;
                    }
                    if ui.docks.drag.is_some_and(Drag::mouse_owned) {
                        ui.dock_motion(e, win, cx);
                        cx.stop_propagation();
                    }
                });
            });
            let release = ui.clone();
            win.on_mouse_event(move |e: &MouseUpEvent, phase, win, cx| {
                if phase != DispatchPhase::Capture || e.button != MouseButton::Left {
                    return;
                }
                let _ = release.update(cx, |ui, cx| {
                    if ui.touch.status_mic_held() && win.window_handle().window_id() == ui.host_window.window_id() {
                        ui.touch_release(e, win, cx);
                        cx.stop_propagation();
                        return;
                    }
                    if ui.docks.drag.is_some_and(Drag::mouse_owned) {
                        ui.dock_release(e, win, cx);
                        ui.docks.drag = None;
                        cx.stop_propagation();
                    }
                });
            });
        },
    )
    .absolute()
    .size_0()
}

/// Fills its parent and keeps where that was painted in `area`.
fn measured(area: &Rc<std::cell::Cell<Bounds<Pixels>>>) -> impl IntoElement + use<> {
    let area = area.clone();
    canvas(move |bounds, _, _| area.set(bounds), |_, _, _, _| {}).absolute().inset_0()
}

/// Takes the saved messages panel out of the restored columns: its messages
/// are from an earlier run, so only its place is kept for the next message.
/// PanelWindow.open: a disabled mod panel that is not open refuses to open.
/// Notifications and Messages have no mod spec and always may.
fn refuses_open(spec: Option<&graffitty_client_config::mods::Mod>, open: bool) -> bool {
    !open && spec.is_some_and(|m| m.enabled == Some(false))
}

/// Whether a panel's own settings ask for blur: a see-through panel that has not opted out.
fn panel_wants_blur(spec: Option<&graffitty_client_config::mods::Mod>, opacity: f32) -> bool {
    opacity < 1. && spec.and_then(|m| m.background_blur).unwrap_or(true)
}

/// The desktop backdrop of a floating panel of this `opacity`.
fn panel_backdrop(
    spec: Option<&graffitty_client_config::mods::Mod>,
    window_cfg: Option<&graffitty_client_config::config::WindowSection>,
    opacity: f32,
) -> DesktopBackdrop {
    let window_allows = window_cfg
        .and_then(|c| c.background_blur)
        .unwrap_or(!cfg!(target_os = "linux"));
    if !panel_wants_blur(spec, opacity) || !window_allows {
        return DesktopBackdrop::None;
    }
    #[cfg(target_os = "macos")]
    {
        let radius = spec
            .and_then(|m| m.background_blur_radius)
            .unwrap_or(12.)
            .clamp(0., 64.)
            .round() as i32;
        if radius > 0 {
            DesktopBackdrop::Radius(radius)
        } else {
            DesktopBackdrop::None
        }
    }
    #[cfg(target_os = "windows")]
    {
        use graffitty_client_config::config::BlurMaterial;
        let appearance = match window_cfg
            .and_then(|c| c.windows.as_ref())
            .and_then(|w| w.blur_material)
        {
            Some(BlurMaterial::Mica) => WindowBackgroundAppearance::MicaBackdrop,
            Some(BlurMaterial::Tabbed) => WindowBackgroundAppearance::MicaAltBackdrop,
            Some(BlurMaterial::Acrylic) | None => WindowBackgroundAppearance::Blurred,
        };
        DesktopBackdrop::Appearance(appearance)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let radius = spec
            .and_then(|m| m.background_blur_radius)
            .unwrap_or(12.)
            .clamp(0., 64.)
            .round() as i32;
        if radius > 0 {
            DesktopBackdrop::Appearance(WindowBackgroundAppearance::Blurred)
        } else {
            DesktopBackdrop::None
        }
    }
}

#[cfg(test)]
mod backdrop_tests {
    use super::{DesktopBackdrop, panel_backdrop, panel_wants_blur};
    use graffitty_client_config::{bindings::Platform, config::resolve_documents};

    #[test]
    fn a_panel_and_the_user_can_each_turn_its_blur_off() {
        let backdrop = |text: &str, opacity| {
            let config = graffitty_client_config::config::parse(text, std::path::Path::new("/config/client.toml"), &Default::default()).unwrap();
            let settings = resolve_documents(vec![config], Platform::Macos).unwrap();
            let spec = settings.mods.get("agents");
            (panel_wants_blur(spec, opacity), panel_backdrop(spec, settings.settings.window.as_ref(), opacity) != DesktopBackdrop::None)
        };
        const ON: &str = "[window]\nbackground_blur = true\n";
        assert_eq!(backdrop(ON, 0.7), (true, true));
        assert_eq!(backdrop(ON, 1.), (false, false), "an opaque panel has nothing to blur");
        assert_eq!(backdrop(&format!("{ON}[mods.agents]\nbackground_blur = false"), 0.7), (false, false), "the panel opts out");
        // The user's setting is about the desktop behind the window, not the workspace behind a docked panel.
        let off = "[window]\nbackground_blur = false\n[mods.agents]\nbackground_blur = true";
        assert_eq!(backdrop(off, 0.7), (true, false), "a panel cannot override the user");
        #[cfg(target_os = "macos")]
        assert_eq!(backdrop(&format!("{ON}[mods.agents]\nbackground_blur_radius = 0"), 0.7), (true, false));
    }
}

/// PanelWindow.default_dock_side: a mod panel whose `place` names no side
/// (`"none"`) opens floating, built-in or not.
fn floats_by_default(spec: &graffitty_client_config::mods::Mod) -> bool {
    !SIDES.iter().any(|s| Some(*s) == spec.place)
}

/// A restored panel's folded state; a bar has no header to fold
/// (`panel.dialog.folded = entry.folded and not dock_only()`).
fn restored_folded(saved: bool, dock_only: bool) -> bool {
    saved && !dock_only
}

/// Where Messages reopens. It leaves `columns` unless it is shown now.
fn restore_messages(columns: &mut [Vec<usize>; 4], floating: Option<[f32; 4]>, shown: bool) -> (usize, Option<[f32; 4]>) {
    if shown { take_messages(&mut columns.clone(), floating) } else { take_messages(columns, floating) }
}

fn take_messages(columns: &mut [Vec<usize>; 4], floating: Option<[f32; 4]>) -> (usize, Option<[f32; 4]>) {
    let Some(side) = columns.iter().position(|c| c.contains(&MESSAGES)) else {
        return (3, None);
    };
    columns[side].retain(|&id| id != MESSAGES);
    (side, floating.filter(|r| r.iter().all(|v| v.is_finite()) && r[2] > 0. && r[3] > 0.))
}

/// Actions handled directly by a floating panel window's key listener.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum FloatingKeyAction {
    CopyMessages,
    SelectAllMessages,
    Zoom(i32),
}

fn floating_key_action(
    panel: usize,
    k: &Keystroke,
    bindings: &graffitty_client_config::bindings::ResolvedBindings,
    mac: bool,
) -> Option<FloatingKeyAction> {
    if panel == MESSAGES
        && let Some(shortcut) = crate::selectable::text_shortcut_for(k, bindings, mac)
    {
        return Some(match shortcut {
            crate::selectable::TextShortcut::Copy => FloatingKeyAction::CopyMessages,
            crate::selectable::TextShortcut::SelectAll => FloatingKeyAction::SelectAllMessages,
        });
    }
    zoom_direction(k, bindings).map(FloatingKeyAction::Zoom)
}

#[cfg(test)]
mod grab_tests {
    use super::grab_x;

    #[test]
    fn a_detached_title_keeps_its_share_clear_of_the_ends() {
        assert_eq!(grab_x(420., 0.5), 210.);
        assert_eq!(grab_x(420., 0.), 12.);
        assert_eq!(grab_x(420., 1.), 396.);
        assert_eq!(grab_x(20., 0.9), 12.);
    }
}

#[cfg(test)]
mod messages_tests {
    use super::{DockLayout, restore_messages, take_messages, MESSAGES};

    /// MessagesWindow: "Messages sit below the status line, at the window
    /// edge, not between it and the terminal."
    #[test]
    fn messages_sit_beyond_the_status_line() {
        use graffitty_client_config::{bindings::Platform, config::resolve_documents};
        let mut docks = DockLayout::new(&resolve_documents(vec![], Platform::Macos).unwrap(), false);
        docks.dock_band(MESSAGES, 3, 180., true);
        assert_eq!(docks.beyond_status(), [MESSAGES]);
        // Band 180 + status 28 + two gaps reserved: the status line rises by the band.
        let insets = docks.shown_insets(1280., 800.);
        assert_eq!(insets[3], 180. + 28. + 2. * docks.gap);
        assert_eq!(docks.status_offset(insets), 180. + docks.gap);
        docks.dock_band(2, 3, 100., false);
        assert!(docks.beyond_status().is_empty(), "a shared band stays inside");
        assert_eq!(docks.status_offset(docks.shown_insets(1280., 800.)), 0.);
        docks.remove_panel(2);
        docks.show_status(false);
        assert!(docks.beyond_status().is_empty(), "no status line, nothing to sit beyond");
    }

    #[test]
    fn restored_messages_keep_only_their_place() {
        let mut columns: [Vec<usize>; 4] = [vec![0], vec![], vec![MESSAGES, 2], vec![]];
        assert_eq!(take_messages(&mut columns, Some([1., 2., 420., 180.])), (2, Some([1., 2., 420., 180.])));
        assert_eq!(columns[2], vec![2]);
        assert_eq!(take_messages(&mut columns, None), (3, None));
        // Shown now: it stays docked, and still knows where to reopen.
        let mut shown = [vec![], vec![], vec![], vec![MESSAGES]];
        assert_eq!(restore_messages(&mut shown, None, true), (3, None));
        assert_eq!(shown[3], [MESSAGES]);
        assert_eq!(restore_messages(&mut shown, None, false), (3, None));
        assert!(shown[3].is_empty());
        let mut columns: [Vec<usize>; 4] = [vec![], vec![MESSAGES], vec![], vec![]];
        assert_eq!(take_messages(&mut columns, Some([0., 0., 0., 180.])), (1, None));
    }

    #[test]
    fn floating_messages_handles_copy_and_select_all_without_affecting_other_panels() {
        use super::{FloatingKeyAction, PANELS, SESSIONS, floating_key_action};
        use graffitty_client_config::bindings::Platform;
        use graffitty_client_config::config::resolve_documents;

        let notifications = PANELS.iter().position(|&name| name == "notifications").unwrap();
        let mac = resolve_documents(vec![], Platform::Macos).unwrap().bindings;
        let linux = resolve_documents(vec![], Platform::Linux).unwrap().bindings;
        let key = |spec: &'static str| gpui::Keystroke::parse(spec).unwrap();

        assert_eq!(floating_key_action(MESSAGES, &key("cmd-c"), &mac, true), Some(FloatingKeyAction::CopyMessages));
        assert_eq!(floating_key_action(MESSAGES, &key("cmd-a"), &mac, true), Some(FloatingKeyAction::SelectAllMessages));
        assert_eq!(floating_key_action(MESSAGES, &key("ctrl-c"), &linux, false), Some(FloatingKeyAction::CopyMessages));
        assert_eq!(floating_key_action(MESSAGES, &key("ctrl-a"), &linux, false), Some(FloatingKeyAction::SelectAllMessages));
        // Unrelated floating panels keep zoom shortcuts but do not swallow copy/select-all.
        assert_eq!(floating_key_action(SESSIONS, &key("cmd-c"), &mac, true), None);
        assert_eq!(floating_key_action(notifications, &key("cmd-a"), &mac, true), None);
        assert_eq!(floating_key_action(MESSAGES, &key("cmd-="), &mac, true), Some(FloatingKeyAction::Zoom(1)));
        assert_eq!(floating_key_action(SESSIONS, &key("cmd-="), &mac, true), Some(FloatingKeyAction::Zoom(1)));
    }
}

#[cfg(test)]
mod user_panel_tests {
    use super::{DockLayout, PANELS};
    use graffitty_client_config::bindings::Platform;
    use graffitty_client_config::config::resolve_documents;

    #[test]
    fn bundled_panels_open_on_their_default_sides_with_distinct_status_tint() {
        use graffitty_client_config::mods::{Host, Side};
        let config = graffitty_client_config::config::parse(
            "[mods.pane-status]\nopen = true\n[mods.resource-monitor]\nopen = true",
            std::path::Path::new("/config/client.toml"),
            &Default::default(),
        ).unwrap();
        let settings = resolve_documents(vec![config], Platform::Macos).unwrap();
        let docks = DockLayout::new(&settings, false);
        for (name, side) in [("sessions", 0), ("agents", 0), ("pane-status", 0), ("resource-monitor", 3)] {
            let spec = &settings.mods[name];
            assert_eq!(spec.host, Some(Host::Panel));
            assert_eq!(spec.place, Some(if side == 0 { Side::Left } else { Side::Bottom }));
            assert!(docks.columns[side].contains(&docks.panel_id(name).unwrap()), "{name}");
            assert_eq!(spec.background_opacity, Some(0.7), "{name}");
            assert_eq!(spec.docked_background_opacity, Some(0.7), "{name}");
            assert_eq!(spec.background_blur, Some(true), "{name}");
        }
        let status = &settings.mods["status-line"];
        assert_eq!(status.host, Some(Host::Bar));
        assert_eq!(status.place, Some(Side::Bottom));
        assert!(!docks.status_top && docks.status_height > 0.);
        assert_eq!(status.docked_background_opacity, Some(0.45));
        assert_eq!(status.background_blur, Some(true));
    }

    #[test]
    fn configured_builds_follows_agents_and_saves_closed_despite_open_default() {
        use graffitty_client_config::mods::Side;
        let config = graffitty_client_config::config::parse(
            r#"
            [mods.agents]
            entry = "custom/panel.js"
            size = 260
            props.message = "Agents"
            [mods.builds]
            entry = "custom/panel.js"
            title = "Builds"
            host = "panel"
            place = "left"
            after = "agents"
            sides = ["left", "right", "bottom"]
            open = true
            props.message = "Builds"
            [mods.resource-monitor]
            open = true
            after = "status-line"
            size = 160
            "#,
            std::path::Path::new("/config/client.toml"),
            &Default::default(),
        ).unwrap();
        let settings = resolve_documents(vec![config], Platform::Macos).unwrap();
        let builds = &settings.mods["builds"];
        assert_eq!(settings.mods["agents"].entry, builds.entry);
        assert_eq!(settings.mods["agents"].props["message"].as_str(), Some("Agents"));
        assert_eq!(builds.props["message"].as_str(), Some("Builds"));
        assert_eq!(builds.sides, Some(vec![Side::Left, Side::Right, Side::Bottom]));
        let mut docks = DockLayout::new(&settings, false);
        let agents = docks.panel_id("agents").unwrap();
        let panel = docks.panel_id("builds").unwrap();
        assert_eq!(docks.widths[0], super::COLLAPSED);
        assert_eq!(docks.expanded[0], 260.);
        assert!(docks.columns[0].windows(2).any(|pair| pair == [agents, panel]));
        let monitor = docks.panel_id("resource-monitor").unwrap();
        assert!(!docks.status_top && docks.status_height > 0.);
        assert!(docks.columns[3].contains(&monitor));
        assert_eq!(docks.band_rows[1][docks.rows[monitor]], 160.);
        assert_eq!(docks.remove_panel(panel), Some(0));
        let saved = serde_json::to_value(docks.preferences()).unwrap();
        assert_eq!(saved["panels"]["panel:builds"]["open"], false);
        assert_eq!(builds.open, Some(true));
        assert!(docks.panel_open(agents) && docks.panel_open(monitor));
    }

    /// `[mods.X]` panels and bars dock after the built-ins and save under
    /// ListDockSpace's `panel:<folder>` keys.
    #[test]
    fn configured_panels_dock_and_save_by_name() {
        let config = graffitty_client_config::config::parse(
            r#"
            [mods.notes]
            entry = "/mods/notes/main.js"
            host = "panel"
            place = "right"
            open = true
            [mods.ticker]
            entry = "/mods/ticker/main.js"
            host = "bar"
            open = true
            [mods.later]
            entry = "/mods/later/main.js"
            host = "panel"
            "#,
            std::path::Path::new("/config/client.toml"),
            &Default::default(),
        )
        .unwrap();
        let settings = resolve_documents(vec![config], Platform::Macos).unwrap();
        let docks = DockLayout::new(&settings, false);
        let notes = docks.panel_id("panel:notes").unwrap();
        let ticker = docks.panel_id("ticker").unwrap();
        assert!(notes >= PANELS.len() && ticker >= PANELS.len());
        assert!(docks.columns[1].contains(&notes));
        assert!(docks.columns[3].contains(&ticker), "a bar opens in the bottom band");
        assert!(!docks.columns.iter().any(|c| c.contains(&docks.panel_id("later").unwrap())));
        let saved = serde_json::to_value(docks.preferences()).unwrap();
        assert!(saved["columns"][1].as_array().unwrap().contains(&"panel:notes".into()));
        assert_eq!(saved["panels"]["panel:ticker"]["open"], true);
        assert_eq!(saved["panels"]["panel:later"]["open"], false);
    }
}

#[cfg(test)]
mod pointer_owner_tests {
    use super::{Drag, TouchId, point, px};

    #[test]
    fn mouse_capture_only_drives_mouse_drags() {
        let at = point(px(5.), px(6.));
        let id = TouchId(7);
        assert!(Drag::Panel(0, at, true, None).mouse_owned());
        assert!(Drag::Status(at, true, None).mouse_owned());
        assert!(Drag::Inline.mouse_owned());
        assert!(!Drag::Panel(0, at, true, Some(id)).mouse_owned());
        for moving in [false, true] {
            assert!(!Drag::Status(at, true, Some((id, moving))).mouse_owned());
        }
    }
}

#[cfg(test)]
mod fold_tests {
    use super::{DockLayout, MIN_PANEL};
    use graffitty_client_config::bindings::Platform;
    use graffitty_client_config::config::resolve_documents;

    #[test]
    fn hand_camera_folds_and_reopens_in_its_dock() {
        let settings = resolve_documents(vec![], Platform::Macos).unwrap();
        let mut docks = DockLayout::new(&settings, false);
        let panel = super::HANDS;
        assert!(!docks.panel_open(panel));
        assert_eq!(docks.name(panel), "hand-gestures");
        docks.dock_band(panel, 3, crate::hand_panel::HEIGHT, false);
        docks.hidden = true;
        assert!(!docks.reveals(panel));
        assert_eq!(docks.insets(1280., 800.), [0.; 4]);
        docks.hidden = false;
        let full = docks.insets(1280., 800.)[3];
        docks.folded[panel] = true;
        let folded = docks.insets(1280., 800.)[3];
        assert!(folded > 0. && folded < full);
        let place = docks.closing_place(panel, 3);
        docks.remove_panel(panel);
        docks.reopen_at(panel, place);
        assert_eq!(docks.side_of(panel), Some(3));
        assert_eq!(docks.insets(1280., 800.)[3], folded);
        docks.folded[panel] = false;
        assert_eq!(docks.insets(1280., 800.)[3], full);
    }

    /// A fold ends at the drag minimum, times the
    /// column's largest magnification, and the terminal starts right after
    /// it; Agents over Sessions in one column.
    #[test]
    fn fold_ends_at_the_drag_minimum() {
        let settings = resolve_documents(vec![], Platform::Macos).unwrap();
        let mut docks = DockLayout::new(&settings, false);
        docks.columns[0] = vec![0, 1];
        docks.widths[0] = 300.;
        for (scale, rail) in [(1., MIN_PANEL), (1.5, MIN_PANEL * 1.5)] {
            docks.scales[0] = scale;
            docks.toggle_width(0);
            assert_eq!(docks.widths[0], rail);
            assert_eq!(docks.insets(1280., 800.)[0], rail + docks.gap, "the terminal starts right after the rail");
            docks.toggle_width(0);
            assert_eq!(docks.widths[0], 300.);
        }
    }

    /// Animated and plain folds end at the same rail
    /// width, workspace inset and panel strips; in a mixed-scale column (Agents
    /// 150%, Sessions 100%), folding puts both panels into compact rail mode
    /// and unfolding restores 300 px and non-compact mode.
    #[test]
    fn fold_rail_matches_plain_and_sets_compact_for_mixed_scale_column() {
        use super::{COLLAPSED, COMPACT, Slide, SlideStart, zoom_scale};
        use std::time::{Duration, Instant};

        let settings = resolve_documents(vec![], Platform::Macos).unwrap();
        let mut docks = DockLayout::new(&settings, false);
        docks.columns[0] = vec![0, 1];
        docks.widths[0] = 300.;
        docks.scales[0] = 1.;
        docks.scales[1] = 1.;

        let step = Duration::from_millis(8);
        for (label, zoom_steps, expected_scale) in [("100%", 0usize, 1.0_f32), ("Agents at 150%", 5usize, 1.5_f32)] {
            for _ in 0..zoom_steps {
                let previous = docks.scales[0];
                docks.scales[0] = zoom_scale(previous, 1);
                docks.rescale(0, previous);
            }
            assert_eq!(docks.side_scale(0), expected_scale, "{label}: column scale");
            let rail = COLLAPSED * docks.side_scale(0);
            assert_eq!(rail, MIN_PANEL * docks.side_scale(0), "{label}: rail matches drag minimum");

            // Plain fold.
            docks.toggle_width(0);
            let plain_insets = docks.insets(1280., 800.);
            let plain = (docks.widths[0], plain_insets, docks.strips(0, plain_insets[0] - docks.gap));
            docks.toggle_width(0);
            assert_eq!(docks.widths[0], 300., "{label}: plain unfold restores width");

            // Animated fold (Desktop::fold_sidebar).
            let from = docks.shown_insets(1280., 800.);
            docks.toggle_width(0);
            let target = docks.shown_insets(1280., 800.);
            docks.slide = Some(Slide::fold(SlideStart::At(from), from, super::SlideHold::Off, true));
            assert!(
                docks.slide.as_ref().is_some_and(|s| s.is_fold() && !s.holding()),
                "{label}: fold slides without freeze hold"
            );
            let start = Instant::now();
            let mut steps = 0usize;
            let mut prev = from[0];
            let mut last_edge = from;
            while let Some(edge) = docks.slide.as_mut().unwrap().visual(target, start + step * steps as u32) {
                assert!(
                    edge[0] >= rail + docks.gap - 1e-3 && edge[0] <= 300. + docks.gap + 1e-3,
                    "{label}: slide edge {} stays between rail and expanded width",
                    edge[0]
                );
                assert!(edge[0] <= prev + 1e-4, "{label}: fold edge moves monotonically ({prev} -> {})", edge[0]);
                if steps > 0 {
                    assert!(edge[0] < prev, "{label}: fold edge advances on step {steps}");
                }
                assert_eq!(docks.on_screen_insets(1280., 800.), edge, "{label}: on_screen_insets follows fold step {steps}");
                prev = edge[0];
                last_edge = edge;
                steps += 1;
                assert!(steps < 200, "{label}: fold slide finishes");
            }
            // At 152 ms the 240 point fold is 60% through its last
            // segment (127 to 240). The 260 point fold needs a ninth
            // segment and reaches 80% of it at 176 ms.
            let (count, remaining) = if expected_scale == 1. { (23, 1.) } else { (20, 45.2) };
            assert_eq!(steps, count, "{label}: fold duration in 8 ms samples");
            assert!((last_edge[0] - target[0] - remaining).abs() < 0.001, "{label}: {last_edge:?}");
            // Read `Slide::current()` via `on_screen_insets` at completion before clearing `docks.slide`.
            let animated_insets = docks.on_screen_insets(1280., 800.);
            let animated = (docks.widths[0], animated_insets, docks.strips(0, animated_insets[0] - docks.gap));
            docks.slide = None;
            assert_eq!(docks.on_screen_insets(1280., 800.), plain_insets, "{label}: settled insets match plain");

            assert_eq!(animated, plain, "{label}: animated and plain folds end alike");
            assert_eq!(animated.0, rail, "{label}: animated fold ends at rail");
            assert_eq!(animated.1[0], docks.gap + rail, "{label}: terminal starts right after rail");
            assert_eq!(animated.2.len(), 1);
            assert_eq!(animated.2[0].0, vec![0, 1], "{label}: Agents over Sessions");
            assert_eq!(animated.2[0].2, rail, "{label}: both panels share the rail width");
            for panel in [0usize, 1] {
                assert!(
                    animated.2[0].2 / docks.scales[panel] < COMPACT,
                    "{label}: panel {panel} (scale {}) enters compact rail mode at width {rail}",
                    docks.scales[panel]
                );
            }

            // Animated unfold restores 300 px and leaves compact mode for both panels.
            let from = docks.shown_insets(1280., 800.);
            docks.toggle_width(0);
            let target = docks.shown_insets(1280., 800.);
            docks.slide = Some(Slide::fold(SlideStart::At(from), from, super::SlideHold::Off, true));
            let mut unfold_steps = 0usize;
            let mut prev_unfold = from[0];
            let mut last_unfold = from;
            while let Some(edge) = docks.slide.as_mut().unwrap().visual(target, start + step * unfold_steps as u32) {
                assert!(
                    edge[0] >= rail + docks.gap - 1e-3 && edge[0] <= 300. + docks.gap + 1e-3,
                    "{label}: unfold edge {} stays between rail and expanded width",
                    edge[0]
                );
                assert!(
                    edge[0] >= prev_unfold - 1e-4,
                    "{label}: unfold edge moves monotonically ({prev_unfold} -> {})",
                    edge[0]
                );
                if unfold_steps > 0 {
                    assert!(edge[0] > prev_unfold, "{label}: unfold edge advances on step {unfold_steps}");
                }
                assert_eq!(docks.on_screen_insets(1280., 800.), edge, "{label}: on_screen_insets follows unfold step {unfold_steps}");
                prev_unfold = edge[0];
                last_unfold = edge;
                unfold_steps += 1;
                assert!(unfold_steps < 200, "{label}: unfold slide finishes");
            }
            assert!(unfold_steps > 1, "{label}: unfold slides across multiple frames");
            assert!(
                (last_unfold[0] - target[0]).abs() <= 2.,
                "{label}: last unfold step {} converges to target {}",
                last_unfold[0],
                target[0]
            );
            assert_eq!(docks.on_screen_insets(1280., 800.), target, "{label}: finished unfold reaches 300 px target");
            docks.slide = None;
            assert_eq!(docks.widths[0], 300., "{label}: unfolding restores 300 px");
            for panel in [0usize, 1] {
                assert!(
                    docks.widths[0] / docks.scales[panel] >= COMPACT,
                    "{label}: panel {panel} leaves compact mode once unfolded"
                );
            }
        }
    }

    /// ListDockSpace.dock_default: a mod's `after` docks it right after the
    /// named panel in a sidebar, and on the next row in a band.
    #[test]
    fn after_follows_its_target() {
        let settings = resolve_documents(vec![], Platform::Macos).unwrap();
        let mut docks = DockLayout::new(&settings, false);
        docks.columns[0] = vec![0, 1];
        docks.push_side(4, 0, Some("agents"));
        assert_eq!(docks.columns[0], [0, 4, 1]);
        docks.push_side(5, 0, Some("missing"));
        assert_eq!(docks.columns[0], [0, 4, 1, 5]);
        docks.dock_band(2, 3, 120., false);
        docks.dock_band(3, 3, 120., false);
        let first = docks.rows[2].min(docks.rows[3]);
        let target = if docks.rows[2] == first { 2 } else { 3 };
        docks.columns[0].retain(|&p| p != 1);
        docks.dock_band_after(1, 3, 120., false, Some(docks.name(target)).map(str::to_owned).as_deref());
        assert_eq!(docks.rows[1], first + 1);
    }

    /// 5.M20: a folded band row is one header tall at any zoom, never below
    /// the band minimum (`MIN_BAND_HEIGHT.max(header_height)`).
    #[test]
    fn folded_panel_fits_zoomed_header() {
        let settings = resolve_documents(vec![], Platform::Macos).unwrap();
        for side in [2, 3] {
            for (scale, height) in [(0.5, 32.), (1., 32.), (1.6, 32.), (1.7, 34.), (3., 60.)] {
                let mut docks = DockLayout::new(&settings, false);
                docks.columns.iter_mut().for_each(Vec::clear);
                docks.status_height = 0.;
                let mut placement = docks.placement();
                placement.insert_row(0, side, 0, 150.);
                docks.place(placement);
                docks.scales[0] = scale;
                docks.folded[0] = true;
                assert_eq!(docks.band_heights(side, true), [height], "{scale}x");
                assert_eq!(docks.strips(side, 600.)[0].2, height, "{scale}x");
                assert_eq!(docks.insets(800., 800.)[side], height + docks.gap, "{scale}x");
            }
        }
    }

    /// 5.H8: a folded panel's zoomed header keeps its height in a short
    /// window and beside an open neighbour in its row (private b24d8ffb).
    #[test]
    fn folded_band_header_survives_a_short_window_and_an_open_neighbor() {
        let settings = resolve_documents(vec![], Platform::Macos).unwrap();
        for side in [2, 3] {
            let mut docks = DockLayout::new(&settings, false);
            docks.columns.iter_mut().for_each(Vec::clear);
            docks.status_height = 0.;
            let mut placement = docks.placement();
            placement.insert_row(0, side, 0, 32.);
            placement.join_row(1, side, 0, 1);
            docks.place(placement);
            docks.scales[0] = 3.;
            docks.folded[0] = true;
            let inset = docks.insets(800., 140.)[side];
            assert_eq!(inset, 60. + docks.gap);
            assert_eq!(docks.strips(side, inset - docks.gap)[0].2, 60.);

            docks.set_row_height(side, 0, 150.);
            assert_eq!(docks.strips(side, 64.)[0].2, 64.);
            docks.folded[1] = true;
            assert_eq!(docks.strips(side, 50.)[0].2, 60.);
            let opposite = 5 - side;
            let mut placement = docks.placement();
            placement.insert_row(2, opposite, 0, 200.);
            docks.place(placement);
            let insets = docks.insets(800., 220.);
            assert_eq!(insets[side], 60. + docks.gap);
            assert_eq!(insets[2] + insets[3], 120.);
            docks.folded[0] = false;
            docks.folded[1] = false;
            assert_eq!(docks.strips(side, 200.)[0].2, 150.);
        }
    }

    #[test]
    fn removing_a_band_panel_preserves_sibling_heights_and_weights() {
        let settings = resolve_documents(vec![], Platform::Macos).unwrap();
        let mut docks = DockLayout::new(&settings, false);
        let mut placement = docks.placement();
        for (row, panel) in [0, 1, 2].into_iter().enumerate() {
            placement.insert_row(panel, 2, row, 80. + row as f32 * 20.);
        }
        placement.join_row(3, 2, 2, 1);
        docks.place(placement);
        assert_eq!(docks.remove_panel(1), Some(2));
        assert_eq!(docks.rows[2], 1);
        assert_eq!(docks.band_rows[0][1], 120.);
        let mut placement = docks.placement();
        let weight = placement.weights[3];
        placement.join_row(3, 2, 1, 0);
        assert_eq!(placement.weights[3], weight);
    }

    /// ListDockSpace.set_compact_keyboard_bands: a landscape keyboard takes
    /// the top and bottom bands and the status line away, sidebars stay,
    /// and closing it restores every band where it was.
    #[test]
    fn a_landscape_keyboard_compacts_the_bands() {
        let settings = resolve_documents(vec![], Platform::Macos).unwrap();
        let mut docks = DockLayout::new(&settings, false);
        docks.columns[0] = vec![0];
        docks.widths[0] = 300.;
        docks.dock_band(1, 2, 120., false);
        docks.status_height = 28.;
        let full = docks.insets(1280., 800.);
        assert!(full[2] > 0. && full[3] > 0., "a band and the status line reserve room: {full:?}");
        docks.compact_keyboard_bands = true;
        assert_eq!(docks.insets(1280., 800.), [full[0], 0., 0., 0.]);
        assert!(!docks.status_line_drawn(false) && !docks.status_line_drawn(true));
        docks.compact_keyboard_bands = false;
        assert_eq!(docks.insets(1280., 800.), full);
        assert!(docks.status_line_drawn(false));
    }
}

#[cfg(test)]
mod button_press_tests {
    use super::{PressButton, ButtonPress, button_press_step};
    use gpui::{Bounds, TouchEvent, TouchId, TouchPhase, point, px, size};

    fn touch(id: u64, phase: TouchPhase, x: f32, y: f32) -> TouchEvent {
        TouchEvent { id: TouchId(id), phase, position: point(px(x), px(y)), ..Default::default() }
    }

    /// The docked header's close button and an in-window panel's, both 20 pt.
    const DOCKED: PressButton = PressButton::Docked(1);
    const INLINE: PressButton = PressButton::Inline(4);
    /// Notifications' Clear (44 pt touch row) and Messages' stacked 80×48
    /// "Open log" and "Dismiss", 4 pt apart.
    const CLEAR: PressButton = PressButton::ClearNotifications;
    const OPEN_LOG: PressButton = PressButton::OpenLog;
    const DISMISS: PressButton = PressButton::DismissMessages;
    const ALL: [PressButton; 5] = [DOCKED, INLINE, CLEAR, OPEN_LOG, DISMISS];

    fn bounds(button: PressButton) -> Bounds<gpui::Pixels> {
        let [x, y, w, h] = match button {
            DOCKED => [200., 10., 20., 20.],
            INLINE => [400., 10., 20., 20.],
            CLEAR => [500., 100., 40., 44.],
            OPEN_LOG => [600., 100., 80., 48.],
            _ => [600., 152., 80., 48.],
        };
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    fn center(button: PressButton) -> [f32; 2] {
        let b = bounds(button);
        [f32::from(b.center().x), f32::from(b.center().y)]
    }

    /// Every button's target sees each event, as `button_touch_target` does;
    /// `over` is the button the finger lands on.
    fn step(press: Option<ButtonPress>, e: &TouchEvent, landed_on: Option<PressButton>) -> Option<ButtonPress> {
        ALL.into_iter().fold(press, |press, button| {
            button_press_step(press, button, bounds(button), e, landed_on == Some(button))
        })
    }

    fn pressed(press: Option<ButtonPress>) -> Option<PressButton> {
        press.map(|held| held.button)
    }

    /// controls.md: the dock close button is red with a white glyph on press.
    /// A finger holds it from touch-down, a small wobble keeps it, and the
    /// lift clears it; the other button never lights.
    #[test]
    fn a_held_finger_presses_only_its_close_button_until_it_lifts() {
        for button in [DOCKED, INLINE] {
            let [x, y] = center(button);
            let press = step(None, &touch(1, TouchPhase::Started, x, y), Some(button));
            assert_eq!(pressed(press), Some(button), "touch-down shows the press at once");
            let press = step(press, &touch(1, TouchPhase::Moved, x + 3., y - 2.), None);
            assert_eq!(pressed(press), Some(button), "a wobble inside keeps it");
            assert_eq!(step(press, &touch(1, TouchPhase::Ended, x + 3., y - 2.), None), None, "the lift clears it");
        }
    }

    /// No sticky press (ID644): sliding off, a cancel, a second finger and a
    /// fling brake each leave both buttons transparent. A press elsewhere
    /// never lights a close button.
    #[test]
    fn sliding_off_cancel_second_finger_and_braking_leave_no_press() {
        let down = touch(1, TouchPhase::Started, 210., 20.);
        let held = step(None, &down, Some(DOCKED));
        assert_eq!(step(held, &touch(1, TouchPhase::Moved, 260., 20.), None), None, "slid off the button");
        let back = step(step(held, &touch(1, TouchPhase::Moved, 260., 20.), None), &touch(1, TouchPhase::Moved, 210., 20.), None);
        assert_eq!(back, None, "returning does not press again");
        assert_eq!(step(held, &touch(1, TouchPhase::Cancelled, 210., 20.), None), None, "cancelled");
        assert_eq!(step(held, &touch(2, TouchPhase::Started, 600., 300.), None), None, "a second finger anywhere");
        assert_eq!(step(held, &touch(2, TouchPhase::Ended, 600., 300.), None), held, "another finger's lift ends nothing");
        let braking = TouchEvent { braking: true, ..down };
        assert_eq!(step(None, &braking, Some(DOCKED)), None, "stopping a fling is no tap");
        assert_eq!(step(None, &touch(1, TouchPhase::Started, 300., 20.), None), None, "a press elsewhere");
    }

    /// divider74 §2.2: Notifications' Clear and Messages' Open log / Dismiss
    /// show their press from touch-down until the lift, like the close
    /// buttons; only the held button lights.
    #[test]
    fn a_held_finger_presses_a_sidebar_action_until_it_lifts() {
        for button in [CLEAR, OPEN_LOG, DISMISS] {
            let [x, y] = center(button);
            let press = step(None, &touch(7, TouchPhase::Started, x, y), Some(button));
            assert_eq!(pressed(press), Some(button), "{button:?}: touch-down shows the press at once");
            let press = step(press, &touch(7, TouchPhase::Moved, x + 6., y + 4.), None);
            assert_eq!(pressed(press), Some(button), "{button:?}: a wobble inside keeps it");
            assert_eq!(step(press, &touch(7, TouchPhase::Ended, x + 6., y + 4.), None), None, "{button:?}: the lift clears it");
            assert_eq!(step(press, &touch(7, TouchPhase::Cancelled, x, y), None), None, "{button:?}: a cancel clears it");
        }
    }

    /// No sticky press (ID644) between the stacked Messages actions: sliding
    /// from Open log onto Dismiss clears Open log and does not press Dismiss.
    /// A scroll fling brake on Clear presses nothing.
    #[test]
    fn sliding_between_stacked_actions_presses_neither() {
        let [x, y] = center(OPEN_LOG);
        let held = step(None, &touch(3, TouchPhase::Started, x, y), Some(OPEN_LOG));
        assert_eq!(pressed(held), Some(OPEN_LOG));
        let [_, below] = center(DISMISS);
        let slid = step(held, &touch(3, TouchPhase::Moved, x, below), None);
        assert_eq!(slid, None, "Open log clears and Dismiss stays at rest");
        assert_eq!(step(slid, &touch(3, TouchPhase::Ended, x, below), None), None);
        let [x, y] = center(CLEAR);
        let braking = TouchEvent { braking: true, ..touch(4, TouchPhase::Started, x, y) };
        assert_eq!(step(None, &braking, Some(CLEAR)), None, "stopping a list fling is no tap");
    }
}

#[cfg(test)]
mod zoom_tests {
    use super::zoom_scale;

    /// PanelWindow.zoom_step: 0.1 steps between 0.5 and 3.0, snapped to
    /// hundredths; 0 returns to the natural size.
    #[test]
    fn a_divider_moves_weight_between_its_two_panels() {
        // Two panels of 100 minimum in 500 with an 8 gap share 292.
        let flexible = super::flexible(500., 2, 100., 8.);
        assert_eq!(flexible, 292.);
        let (a, b) = super::divided((1., 1.), 73., 2., flexible);
        assert!((a - 1.5).abs() < 1e-4 && (b - 0.5).abs() < 1e-4);
        let (a, b) = super::divided((1., 1.), -1000., 2., flexible);
        assert!(a == 0.001 && (b - 1.999).abs() < 1e-4);
        assert_eq!(super::divided((0.0004, 0.0004), 20., 2., flexible), (0.0004, 0.0004));
    }

    #[test]
    fn the_status_line_moves_to_the_band_it_is_dragged_into() {
        let insets = [0., 0., 0., 36.];
        assert!(super::status_band(false, 10., 800., insets, 32.));
        assert!(!super::status_band(true, 780., 800., insets, 32.));
        assert!(super::status_band(true, 400., 800., insets, 32.), "between the bands it stays");
    }

    #[test]
    fn panel_zoom_steps_like_reference() {
        assert_eq!(zoom_scale(1., 1), 1.1);
        assert_eq!(zoom_scale(1.1, -1), 1.);
        assert_eq!(zoom_scale(0.5, -1), 0.5);
        assert_eq!(zoom_scale(2.95, 1), 3.);
        assert_eq!(zoom_scale(2.4, 0), 1.);
        let mut scale = 1.;
        for _ in 0..7 {
            scale = zoom_scale(scale, 1);
        }
        assert_eq!(scale, 1.7);
    }

    /// Bar magnification assertions: a bar row scales to 1.5x, ignores a stale
    /// stored row height (192 px), and shrinks to 0.5x without clamping up to
    /// `MIN_BAND_HEIGHT`.
    #[test]
    fn bar_row_tracks_panel_scale_ignores_stale_row_height_and_shrinks_below_minimum() {
        use super::DockLayout;
        use graffitty_client_config::bindings::Platform;
        use graffitty_client_config::config::{parse, resolve_documents};

        let config = parse(
            r#"
            [mods.ticker]
            entry = "/mods/ticker/main.js"
            host = "bar"
            place = "bottom"
            size = 28
            open = true
            "#,
            std::path::Path::new("/config/client.toml"),
            &Default::default(),
        )
        .unwrap();
        let settings = resolve_documents(vec![config], Platform::Macos).unwrap();
        let mut docks = DockLayout::new(&settings, false);
        docks.status_height = 0.;
        let ticker = docks.panel_id("ticker").unwrap();
        assert!(docks.columns[3].contains(&ticker));
        assert!(docks.bars_only(3, 0));
        assert_eq!(docks.band_heights(3, true), vec![28.]);
        assert_eq!(docks.strips(3, 600.)[0].2, 28.);
        assert_eq!(docks.insets(1280., 800.)[3], 28. + docks.gap);

        for _ in 0..5 {
            docks.scales[ticker] = zoom_scale(docks.scales[ticker], 1);
        }
        assert_eq!(docks.scales[ticker], 1.5);
        assert_eq!(docks.band_heights(3, true), vec![42.]);
        assert_eq!(docks.strips(3, 600.)[0].2, 42.);
        assert_eq!(docks.insets(1280., 800.)[3], 42. + docks.gap);

        // Stale or dragged row height never makes a bars-only row taller than its bar.
        docks.set_row_height(3, 0, 192.);
        assert_eq!(docks.band_rows[1][0], 192.);
        assert_eq!(docks.band_heights(3, true), vec![42.]);
        assert_eq!(docks.strips(3, 600.)[0].2, 42.);
        assert_eq!(docks.insets(1280., 800.)[3], 42. + docks.gap);

        // 10 steps down from 1.5x reaches 0.5x (14 px), below MIN_BAND_HEIGHT (32 px).
        for _ in 0..10 {
            docks.scales[ticker] = zoom_scale(docks.scales[ticker], -1);
        }
        assert_eq!(docks.scales[ticker], 0.5);
        assert_eq!(docks.band_heights(3, true), vec![14.]);
        assert_eq!(docks.strips(3, 600.)[0].2, 14.);
        assert_eq!(docks.strips(3, 10.)[0].2, 14.);
        assert_eq!(docks.insets(1280., 800.)[3], 14. + docks.gap);
    }

    /// Layout persistence assertions: each panel's magnification round-trips
    /// through `DockLayout::preferences()` JSON.
    #[test]
    fn panel_scales_round_trip_through_saved_preferences() {
        use super::{DockLayout, Preferences, SESSIONS, SavedPanel};
        use graffitty_client_config::bindings::Platform;
        use graffitty_client_config::config::{parse, resolve_documents};

        let config = parse(
            r#"
            [mods.ticker]
            entry = "/mods/ticker/main.js"
            host = "bar"
            place = "bottom"
            size = 28
            open = true
            "#,
            std::path::Path::new("/config/client.toml"),
            &Default::default(),
        )
        .unwrap();
        let settings = resolve_documents(vec![config], Platform::Macos).unwrap();
        let mut docks = DockLayout::new(&settings, false);
        let ticker = docks.panel_id("ticker").unwrap();
        for _ in 0..2 {
            docks.scales[SESSIONS] = zoom_scale(docks.scales[SESSIONS], -1);
        }
        for _ in 0..5 {
            docks.scales[ticker] = zoom_scale(docks.scales[ticker], 1);
        }

        let json = serde_json::to_string(&docks.preferences()).unwrap();
        let loaded: Preferences = serde_json::from_str(&json).unwrap();
        let sessions_key = docks.key(SESSIONS);
        let ticker_key = docks.key(ticker);
        assert!((loaded.panels[&sessions_key].scale - 0.8).abs() < 1e-6);
        assert!((loaded.panels[&ticker_key].scale - 1.5).abs() < 1e-6);

        let default_panel: SavedPanel = serde_json::from_str("{}").unwrap();
        assert_eq!(default_panel.scale, 1.0);
    }

    /// Compact threshold, collapsed rail rescaling, zoom reset at 100 px, and
    /// lower/upper scale clamp assertions.
    #[test]
    fn compact_threshold_collapsed_rail_and_zoom_reset_follow_panel_scale() {
        use super::{COLLAPSED, COMPACT, DockLayout, MAX_SCALE, MIN_SCALE, SESSIONS, header_height};
        use graffitty_client_config::bindings::Platform;
        use graffitty_client_config::config::resolve_documents;

        let settings = resolve_documents(vec![], Platform::Macos).unwrap();
        let mut docks = DockLayout::new(&settings, false);
        docks.columns[0] = vec![SESSIONS];
        docks.widths[0] = 300.;
        docks.expanded[0] = 300.;
        let natural_header = header_height(1.);

        for _ in 0..5 {
            let previous = docks.scales[SESSIONS];
            docks.scales[SESSIONS] = zoom_scale(previous, 1);
            docks.rescale(SESSIONS, previous);
        }
        assert_eq!(docks.scales[SESSIONS], 1.5);
        assert_eq!(header_height(docks.scales[SESSIONS]), (natural_header * 1.5).round());
        assert_eq!(docks.widths[0], 300.);
        assert!(docks.widths[0] / docks.scales[SESSIONS] < 300.);
        assert!(docks.widths[0] / docks.scales[SESSIONS] >= COMPACT);

        // 100 px is compact at 150% (66.7 logical units < 80).
        docks.widths[0] = 100.;
        assert!(docks.widths[0] / docks.scales[SESSIONS] < COMPACT);
        docks.toggle_width(0);
        assert_eq!(docks.widths[0], 300.);
        assert!(docks.widths[0] / docks.scales[SESSIONS] >= COMPACT);

        // Refolding enters the magnified rail, and stepping down rescales the rail.
        docks.toggle_width(0);
        assert_eq!(docks.widths[0], COLLAPSED * 1.5);
        let previous = docks.scales[SESSIONS];
        docks.scales[SESSIONS] = zoom_scale(previous, -1);
        docks.rescale(SESSIONS, previous);
        assert_eq!(docks.scales[SESSIONS], 1.4);
        assert_eq!(docks.widths[0], COLLAPSED * 1.4);

        // Reset at 100 px returns to 1.0x, keeps the width, and exits compact mode.
        docks.widths[0] = 100.;
        let previous = docks.scales[SESSIONS];
        docks.scales[SESSIONS] = zoom_scale(previous, 0);
        docks.rescale(SESSIONS, previous);
        assert_eq!(docks.scales[SESSIONS], 1.0);
        assert_eq!(docks.widths[0], 100.);
        assert!(docks.widths[0] / docks.scales[SESSIONS] >= COMPACT);

        for _ in 0..40 {
            docks.scales[SESSIONS] = zoom_scale(docks.scales[SESSIONS], -1);
        }
        assert_eq!(docks.scales[SESSIONS], MIN_SCALE);
        for _ in 0..60 {
            docks.scales[SESSIONS] = zoom_scale(docks.scales[SESSIONS], 1);
        }
        assert_eq!(docks.scales[SESSIONS], MAX_SCALE);
    }
}

#[cfg(test)]
mod band_layout_tests {
    use super::{BandRect, BandSide, DockLayout, Slide, SlideHold, SlideStart, bands};
    use graffitty_client_config::bindings::Platform;
    use graffitty_client_config::config::resolve_documents;

    fn fresh_docks(touch: bool) -> DockLayout {
        let settings = resolve_documents(vec![], Platform::Macos).unwrap();
        let mut docks = DockLayout::new(&settings, touch);
        docks.columns = Default::default();
        docks.band_rows = Default::default();
        docks.rows.fill(0);
        docks.weights.fill(1.);
        docks.status_height = 0.;
        docks.status_top = false;
        docks.gap = 8.;
        docks
    }

    /// Layout invariants: a compact bottom status bar reserves its own
    /// `status_height + gap` strip clear of adjacent bottom band rows (and
    /// their resize edges), and touch drags transition between bottom and top
    /// bands using touch reach while obeying `status_side_allowed`.
    #[test]
    fn status_line_stays_clear_of_adjacent_band_rows_and_uses_touch_reach() {
        let mut docks = fresh_docks(true);
        docks.hidden = false;
        docks.status_height = 28.;
        docks.status_top = false;

        let status_only = docks.shown_insets(390., 800.);
        assert_eq!(status_only[3], 28. + docks.gap, "status bar reserves height + gap");

        // Docking a panel in the bottom band stacks strictly above the status bar.
        docks.dock_band(0, 3, 60., false);
        let with_band = docks.shown_insets(390., 800.);
        assert!(
            with_band[3] > status_only[3] + 40.,
            "bottom band row adds its own extent above the status bar: {with_band:?}"
        );
        assert_eq!(
            docks.status_offset(with_band),
            0.,
            "non-messages bottom band sits inside the status line, never overlapping it"
        );

        let reach = super::drop_reach(true);
        assert_eq!(reach, 56.);
        assert!(super::status_band(false, 20., 800., status_only, reach), "drag to top band reach moves up");
        assert!(!super::status_band(false, 400., 800., status_only, reach), "middle drag keeps bottom");
        assert!(!super::status_band(true, 760., 800., status_only, reach), "drag to bottom band reach moves down");
        assert!(!super::status_side_allowed(Some(&[super::Side::Bottom]), true));
        assert!(super::status_side_allowed(Some(&[super::Side::Bottom]), false));
    }

    #[test]
    fn sidebar_touch_tracks_each_move_until_the_resizing_finger_lifts() {
        for side in 0..2 {
            let mut docks = fresh_docks(true);
            docks.hidden = false;
            docks.push_panel(0, side);
            docks.widths[side] = 220.;
            let mut touch = super::HandleTouch {
                handle: super::Handle::Width(side),
                id: gpui::TouchId(1),
                start: Default::default(),
                before: (220., 0.),
                shown: 220.,
                dragging: false,
            };
            docks.width_touch = Some(touch);
            assert!(!docks.dragging_sidebar_width());
            touch.dragging = true;
            docks.width_touch = Some(touch);
            for width in [300., 180., 340., 260.] {
                docks.widths[side] = width;
                assert!(docks.dragging_sidebar_width());
                assert_eq!(docks.insets(1280., 800.)[side], width + docks.gap);
            }
            assert!(docks.end_handle_touch(gpui::TouchId(1), true).is_some());
            assert!(!docks.dragging_sidebar_width());
            assert_eq!(docks.insets(1280., 800.)[side], 260. + docks.gap);
        }
    }

    /// -sidecar` (GE-02): with desktop controls (`touch_controls == false`), a
    /// finger dragging the inside edge of a docked sidebar by +60 px widens it
    /// and commits on lift, while a cancelled touch restores the original
    /// width.
    #[test]
    fn desktop_sidecar_touch_resizes_docked_sidebar() {
        for lifted in [true, false] {
            let mut docks = fresh_docks(false);
            docks.hidden = false;
            docks.push_panel(0, 0);
            docks.widths[0] = 220.;
            let origin = gpui::point(gpui::px(220. + docks.gap), gpui::px(400.));
            docks.width_touch = Some(super::HandleTouch {
                handle: super::Handle::Width(0),
                id: gpui::TouchId(1),
                start: origin,
                before: (220., 0.),
                shown: 220.,
                dragging: true,
            });
            let dragged = super::dragged_width(
                0,
                220.,
                origin,
                gpui::point(gpui::px(220. + docks.gap + 60.), gpui::px(400.)),
            );
            assert_eq!(dragged, 280.);
            docks.widths[0] = dragged;
            assert!(docks.dragging_sidebar_width());
            assert_eq!(docks.insets(1280., 800.)[0], 280. + docks.gap);

            let ended = docks.end_handle_touch(gpui::TouchId(1), lifted).expect("resizing finger");
            assert!(ended.dragging);
            assert!(!docks.dragging_sidebar_width());
            let expected = if lifted { 280. } else { 220. };
            assert_eq!(docks.widths[0], expected);
            assert_eq!(docks.insets(1280., 800.)[0], expected + docks.gap);
        }
    }

    #[test]
    fn only_sidebar_width_drags_coalesce_reflows() {
        let mut docks = fresh_docks(true);
        docks.hidden = false;
        docks.push_panel(0, 0);
        let original = docks.insets(1280., 800.);
        for handle in [super::Handle::Width(2), super::Handle::Width(3), super::Handle::Row { side: 0, row: 0 }] {
            docks.width_touch = Some(super::HandleTouch {
                handle,
                id: gpui::TouchId(1),
                start: Default::default(),
                before: (0., 0.),
                shown: 0.,
                dragging: true,
            });
            assert!(!docks.dragging_sidebar_width());
            assert_eq!(docks.insets(1280., 800.), original);
        }
    }

    /// A mouse sidebar drag reflows Main as a finger's does: from the press
    /// until the release or Escape, one offer at a time with each TUI held
    /// until its repaint. Without it every move resized the terminals
    /// before the last reflow landed (flashing rows, gaps). Band, row,
    /// divider and status drags never coalesce.
    #[test]
    fn a_mouse_sidebar_drag_coalesces_reflows_like_a_finger() {
        for side in 0..2 {
            let mut docks = fresh_docks(false);
            docks.hidden = false;
            docks.push_panel(0, side);
            docks.widths[side] = 220.;
            assert!(!docks.dragging_sidebar_width());
            docks.drag = Some(super::Drag::Width { side, before: 220., origin: Default::default(), shown: 220. });
            for width in [300., 180., 340., 260.] {
                docks.widths[side] = width;
                assert!(docks.dragging_sidebar_width(), "side {side} at {width}");
                assert_eq!(docks.insets(1280., 800.)[side], width + docks.gap, "Main follows the live edge");
            }
            docks.drag = None;
            assert!(!docks.dragging_sidebar_width(), "released: the normal offer rules apply");
            assert_eq!(docks.insets(1280., 800.)[side], 260. + docks.gap);
        }
        let mut docks = fresh_docks(false);
        docks.hidden = false;
        docks.push_panel(0, 0);
        for (name, drag) in [
            ("top band", super::Drag::Width { side: 2, before: 120., origin: Default::default(), shown: 120. }),
            ("bottom band", super::Drag::Width { side: 3, before: 120., origin: Default::default(), shown: 120. }),
            ("row", super::Drag::Row { side: 2, row: 0, origin: Default::default(), height: 120. }),
            ("divider", super::Drag::Divider { side: 0, panel: 0, next: 1, origin: Default::default(), weights: (1., 1.) }),
            ("status", super::Drag::Status(Default::default(), false, None)),
        ] {
            docks.drag = Some(drag);
            assert!(!docks.dragging_sidebar_width(), "{name}");
        }
    }

    /// A mouse double-click on the edge of a sidebar just wider than compact.
    /// The first press can land anywhere on the handle (5-point reach plus
    /// the gap). Its 1-point jiggle moves the edge 1 point. The pointer's
    /// absolute position would snap the edge up to 5 points inward, into
    /// compact mode before the fold, and the double-click would unfold it
    /// again instead of folding. Now it folds to the rail and unfolds back.
    #[test]
    fn a_mouse_double_click_folds_from_where_its_first_press_was() {
        let at = |x: f32| gpui::point(gpui::px(x), gpui::px(400.));
        for side in 0..2 {
            let mut docks = fresh_docks(false);
            docks.hidden = false;
            docks.push_panel(0, side);
            let width = super::COMPACT + 4.;
            docks.widths[side] = width;
            // The handle spans from 5 points inside the edge to the gap plus 5 past it.
            let edge = |offset: f32| if side == 0 { width + docks.gap + offset } else { 1280. - width - docks.gap - offset };
            for offset in [-5., 0., 4., 13.] {
                let press = at(edge(offset));
                assert_eq!(super::dragged_width(side, width, press, press), width, "a press keeps the width");
                for jiggle in [-1., 1.] {
                    let moved = super::dragged_width(side, width, press, at(edge(offset) + jiggle));
                    assert_eq!((moved - width).abs(), 1., "offset {offset}, jiggle {jiggle}");
                    assert!(moved >= super::COMPACT, "no compact mode before the fold");
                }
            }
            // First click: press on the inner end, a 1-point jiggle inward, release.
            let press = at(edge(-5.));
            docks.drag = Some(super::Drag::Width { side, before: width, origin: press, shown: width });
            docks.widths[side] = super::dragged_width(side, width, press, at(edge(-6.)));
            assert_eq!(docks.widths[side], width - 1.);
            docks.drag = None;
            docks.remember_expanded(side, width);
            // Second press: the fold.
            docks.toggle_width(side);
            assert_eq!(docks.widths[side], super::COLLAPSED * docks.side_scale(side), "folded to the rail");
            docks.toggle_width(side);
            assert_eq!(docks.widths[side], width - 1., "unfolds to the width it had");
        }
    }

    /// A double-click on the edge, then another while the fold still slides
    /// (AppKit counts the clicks on: 3, 4). The third click leaves the width
    /// and the slide alone. The fourth reverses from the edge on screen,
    /// with no jump, back to the wide width. At every frame the compact form
    /// shows only while the visible width is below the compact width, so
    /// the rail's icons never lay out wider than the edge.
    #[test]
    fn a_quick_second_double_click_reverses_the_fold_from_the_edge_on_screen() {
        use super::{EdgePress, edge_press};
        let presses: Vec<_> = (1..=6).map(edge_press).collect();
        use EdgePress::{Drag, Fold, Wait};
        assert_eq!(presses, [Drag, Fold, Wait, Fold, Wait, Fold]);
        let (w, h) = (1280., 800.);
        let t = std::time::Instant::now();
        let ms = std::time::Duration::from_millis;
        let mut docks = fresh_docks(false);
        docks.hidden = false;
        docks.push_panel(0, 0);
        docks.widths[0] = 300.;
        docks.expanded[0] = 300.;
        // Clicks 1 and 2: no motion, then the fold (`Desktop::fold_sidebar`).
        let wide = docks.shown_insets(w, h);
        docks.toggle_width(0);
        let rail = docks.shown_insets(w, h);
        assert!(rail[0] < wide[0]);
        let mut slide = Slide::fold(SlideStart::At(wide), wide, super::SlideHold::Off, true);
        assert_eq!(slide.visual(rail, t), Some(wide));
        let mid = slide.visual(rail, t + ms(120)).expect("still sliding");
        assert!(mid[0] < wide[0] && mid[0] > rail[0]);
        // Click 3 waits: the width and the slide stay as they are.
        assert_eq!(docks.shown_insets(w, h), rail);
        // Click 4: the reversal starts where the edge is.
        let start = match slide.current() {
            SlideStart::Shown => SlideStart::At(rail),
            SlideStart::Collapsed => SlideStart::At([0.; 4]),
            at => at,
        };
        assert_eq!(start, SlideStart::At(mid));
        docks.toggle_width(0);
        let back = docks.shown_insets(w, h);
        assert_eq!(back, wide, "unfolds to the width it had");
        let mut reverse = Slide::fold(start, rail, super::SlideHold::Off, true).after(Some(&slide));
        let mut last = mid[0];
        let mut elapsed = 0;
        while let Some(edge) = reverse.visual(back, t + ms(120 + elapsed)) {
            assert!(edge[0] >= last && edge[0] <= wide[0], "{elapsed} ms: {} after {last}", edge[0]);
            if elapsed == 0 {
                assert_eq!(edge, mid, "no jump at the reversal");
            }
            let length = docks.strips(0, edge[0] - docks.gap)[0].2;
            assert_eq!(length, edge[0] - docks.gap, "the column is the visible width");
            assert_eq!(length < super::COMPACT, edge[0] < super::COMPACT + docks.gap);
            last = edge[0];
            elapsed += 8;
        }
        assert!(elapsed > 0, "the reversal animates");
        assert!(last > mid[0], "it moved back toward the wide width");
    }

    /// The lift that ends a sidebar resize reflows Main to the new width and
    /// keeps it; a cancel puts the old width back at once, also after Main
    /// reflowed mid-drag. Another finger's lift ends nothing. `dock::capture`
    /// delivers these even when the handle left the frame mid-drag.
    #[test]
    fn ending_a_sidebar_touch_reflows_on_lift_and_restores_on_cancel() {
        let touch = |side, id| super::HandleTouch {
            handle: super::Handle::Width(side),
            id: gpui::TouchId(id),
            start: Default::default(),
            before: (220., 0.),
            shown: 220.,
            dragging: true,
        };
        for side in 0..2 {
            for lifted in [true, false] {
                let mut docks = fresh_docks(true);
                docks.hidden = false;
                docks.push_panel(0, side);
                docks.widths[side] = 220.;
                docks.width_touch = Some(touch(side, 1));
                docks.widths[side] = 300.;
                assert!(docks.end_handle_touch(gpui::TouchId(2), lifted).is_none());
                assert!(docks.dragging_sidebar_width(), "another finger's lift ends nothing");
                assert_eq!(docks.insets(1280., 800.)[side], 300. + docks.gap);
                let ended = docks.end_handle_touch(gpui::TouchId(1), lifted).expect("the resizing finger");
                assert!(ended.dragging);
                assert!(docks.width_touch.is_none());
                let want = if lifted { 300. } else { 220. };
                assert_eq!(docks.widths[side], want);
                assert_eq!(docks.insets(1280., 800.)[side], want + docks.gap);
                assert!(docks.end_handle_touch(gpui::TouchId(1), lifted).is_none(), "a second delivery is a no-op");
            }
        }
    }

    /// A panel opened into hidden docks (`toggle_panel`) leaves them hidden,
    /// reserving nothing, until `toggle_docks` slides them in: placing it
    /// never shows them in one frame. Only a docked panel reveals them.
    #[test]
    fn a_panel_opened_into_hidden_docks_reveals_them_only_by_their_slide() {
        let mut docks = fresh_docks(false);
        docks.hidden = true;
        assert!(!docks.reveals(0), "a closed panel shows nothing");
        assert_eq!(docks.shown_insets(1280., 800.), [0.; 4], "no panel docked yet");
        docks.push_panel(0, 0);
        assert_eq!(docks.insets(1280., 800.), [0.; 4], "placed while hidden: still no reservation");
        let shown = docks.shown_insets(1280., 800.);
        assert!(shown[0] > 0., "the slide's target includes the panel: {shown:?}");
        assert!(docks.reveals(0), "a docked panel opened while hidden shows the docks");
        docks.hidden = false;
        assert!(!docks.reveals(0), "shown docks need no reveal");
        // What `toggle_docks` starts: from no reservation to the one with the panel.
        let slide = Slide::new(false, SlideStart::Collapsed, SlideHold::Capture, true);
        assert_eq!(slide.on_screen_layout(shown), [0.; 4]);
    }

    #[test]
    fn desktop_bands_match_shared_scene_core_rects() {
        let mut docks = fresh_docks(false);
        assert_eq!(docks.center_width, 320.);
        docks.columns[0] = vec![0];
        docks.widths[0] = 300.;
        let mut p = docks.placement();
        p.insert_row(1, 3, 0, 160.);
        p.join_row(2, 3, 0, 1);
        p.insert_row(3, 3, 1, 100.);
        docks.place(p);
        docks.status_height = 28.;

        // 1440x862 desktop: left sidebar 300 + 8 = 308; bottom status 28 + 8 = 36,
        // band rows [160, 100] -> total 268 + 8 = 276, total bottom inset = 312.
        let insets = docks.shown_insets(1440., 862.);
        assert_eq!(insets, [308., 0., 0., 312.]);

        let bar = docks.status_room(3);
        assert_eq!(bar, 36.);
        let extent = insets[3] - bar;
        let strips = docks.strips(3, extent - docks.gap);
        assert_eq!(strips.len(), 2);
        assert_eq!((&strips[0].0[..], strips[0].1, strips[0].2, strips[0].3), (&[1, 2][..], 108., 160., 0));
        assert_eq!((&strips[1].0[..], strips[1].1, strips[1].2, strips[1].3), (&[3][..], 0., 100., 1));

        let shared = bands::band_row_rects(
            BandSide::Bottom,
            BandRect::new(0., 0., 1440., 862.),
            insets[0],
            insets[1],
            bar,
            &[160., 100.],
            docks.gap,
        );
        for ((_, offset, height, _), rect) in strips.iter().zip(&shared) {
            let gpui_y = 862. - (bar + docks.gap + offset) - height;
            assert!((gpui_y - rect.y).abs() < 1e-4);
            assert!((height - rect.height).abs() < 1e-4);
        }
    }

    #[test]
    fn mobile_portrait_and_landscape_bands_clamp_from_terminal_side() {
        let mut docks = fresh_docks(true);
        assert_eq!(docks.center_width, 120.);
        let mut p = docks.placement();
        p.insert_row(0, 2, 0, 100.);
        p.insert_row(1, 3, 0, 160.);
        p.insert_row(2, 3, 1, 120.);
        docks.place(p);
        docks.status_height = 28.;

        // Mobile portrait 390x844: plenty of vertical height, both bands keep requested sizes.
        // Top: 100 + 8 = 108. Bottom: status 36 + band (288 + 8 = 296) = 332.
        let portrait = docks.shown_insets(390., 844.);
        assert_eq!(portrait, [0., 0., 108., 332.]);
        let top_strips = docks.strips(2, portrait[2] - docks.gap);
        assert_eq!(top_strips.len(), 1);
        assert_eq!((top_strips[0].1, top_strips[0].2), (0., 100.));

        // Mobile landscape 844x390: available after status (36) is 354, minus MIN_HEIGHT (100) = 254.
        // Top takes 108, leaving 146 for bottom band (extent - gap = 138).
        // Bottom rows [160, 120] shrink row 0 (terminal-facing) from 160 -> 32, row 1 from 120 -> 98.
        let landscape = docks.shown_insets(844., 390.);
        assert_eq!(landscape, [0., 0., 108., 182.]);
        let bar = docks.status_room(3);
        let bottom_strips = docks.strips(3, landscape[3] - bar - docks.gap);
        assert_eq!(bottom_strips.len(), 2);
        assert_eq!((bottom_strips[0].1, bottom_strips[0].2), (106., 32.));
        assert_eq!((bottom_strips[1].1, bottom_strips[1].2), (0., 98.));
    }

    #[test]
    fn sidebar_geometry_matches_reference_on_narrow_folded_resized_and_touch_windows() {
        // Narrow desktop (600 px) with two 300 px sidebars: left gets 224 (+8 = 232), right gets 40 (+8 = 48).
        let mut desktop = fresh_docks(false);
        desktop.columns[0] = vec![0];
        desktop.columns[1] = vec![1];
        desktop.widths[0] = 300.;
        desktop.widths[1] = 300.;
        assert_eq!(desktop.shown_insets(600., 700.), [232., 48., 0., 0.]);
        // Sub-minimum window (70 px): both sidebars keep MIN_PANEL (40 + 8 = 48).
        assert_eq!(desktop.shown_insets(70., 200.), [48., 48., 0., 0.]);

        // Folded sidebar rail follows magnification via rescale and remembers expanded width on drag.
        desktop.toggle_width(0);
        assert_eq!(desktop.widths[0], 40.);
        desktop.scales[0] = 1.5;
        desktop.rescale(0, 1.0);
        assert_eq!(desktop.widths[0], 60.);
        assert_eq!(desktop.shown_insets(1280., 800.)[0], 68.);
        desktop.widths[0] = 50.;
        desktop.remember_expanded(0, 260.);
        assert_eq!(desktop.expanded[0], 260.);
        desktop.toggle_width(0);
        assert_eq!(desktop.widths[0], 260.);

        // Touch portrait phone (390 px, center_width = 120): left rail 40, right 300 -> [48, 222].
        let mut touch = fresh_docks(true);
        touch.columns[0] = vec![0];
        touch.columns[1] = vec![1];
        touch.widths[0] = 40.;
        touch.widths[1] = 300.;
        assert_eq!(touch.shown_insets(390., 844.), [48., 222., 0., 0.]);
        assert_eq!(bands::sidebar_width_limit(390., true, touch.center_width, touch.gap), 214.);
        assert_eq!(bands::sidebar_width_limit(1280., true, desktop.center_width, desktop.gap), 904.);
    }

    /// Window shrink round-trip (`220x180` -> `1280x800` -> `1280x900`):
    /// temporary size constraints clamp rendered insets without detaching
    /// docked panels, overwriting preferred sidebar widths, or altering stack
    /// weight proportions.
    #[test]
    fn shrinking_window_preserves_dock_ownership_preferred_widths_and_stack_weights() {
        let mut docks = fresh_docks(false);
        docks.columns[0] = vec![0, 1];
        docks.widths[0] = 320.;
        docks.expanded[0] = 320.;
        docks.weights[0] = 1.7;
        docks.weights[1] = 0.8;
        let ratio = docks.weights[0] / docks.weights[1];

        let tiny = docks.insets(220., 180.);
        assert_eq!(tiny[0], super::COLLAPSED + docks.gap);
        assert_eq!(docks.columns[0], vec![0, 1], "shrinking never detaches sidebar panels");
        assert_eq!(docks.widths[0], 320., "preferred width stays intact");
        assert!((docks.weights[0] / docks.weights[1] - ratio).abs() < 1e-6);

        let restored = docks.insets(1280., 800.);
        assert_eq!(restored[0], 320. + docks.gap);
        assert_eq!(docks.columns[0], vec![0, 1]);
        let taller = docks.insets(1280., 900.);
        assert_eq!(taller[0], 320. + docks.gap);
        assert!((docks.weights[0] / docks.weights[1] - ratio).abs() < 1e-6);
    }

    /// Gap sweep (`0.0`, `8.0`, `24.0`) on both left and right sidebars: insets
    /// include the outer gap exactly once, and dragging from the terminal-side
    /// gap boundary (`insets[0] + gap + 2` / `1280 - insets[1] - gap - 2`,
    /// matching `panel.end.x + gap + 2` / `panel.x - gap - 2`) moves width by
    /// pointer delta.
    ///
    /// Note: `dragged_width` only tests pointer-delta width math; verifying
    /// that `Desktop::dock_columns`'s `dock-sidebar-edge` splitter hit span
    /// covers `boundary` across `gap` requires either factoring a production
    /// hit-span helper from `dock_columns` or a rendered GPUI hit-test harness.
    #[test]
    fn tiling_gaps_zero_default_and_large_reserve_once_and_drag_boundaries() {
        let at = |x: f32| gpui::point(gpui::px(x), gpui::px(300.));
        for gap in [0.0_f32, 8.0, 24.0] {
            for side in 0..2 {
                let mut docks = fresh_docks(false);
                docks.gap = gap;
                docks.columns[side] = vec![0];
                docks.widths[side] = 260.;
                let insets = docks.insets(1280., 800.);
                assert_eq!(insets[side], 260. + gap, "side={side} gap={gap} reserves gap once");

                let boundary = if side == 0 {
                    insets[0] + gap + 2.
                } else {
                    1280. - insets[1] - gap - 2.
                };
                let outward = if side == 0 { 40. } else { -40. };
                let widened = super::dragged_width(side, 260., at(boundary), at(boundary + outward));
                assert_eq!(widened, 300., "side={side} gap={gap} boundary widen");
                let narrowed = super::dragged_width(side, 260., at(boundary), at(boundary - outward));
                assert_eq!(narrowed, 220., "side={side} gap={gap} boundary narrow");
            }
        }
    }

    /// `set_panels_hidden(true/false)`: hiding docks releases all workspace insets
    /// (sidebars + status bar + bands) without mutating serialized `Preferences`,
    /// and showing restores exact insets.
    #[test]
    fn hiding_docks_keeps_saved_preferences_unchanged_and_restores_insets() {
        let mut docks = fresh_docks(false);
        docks.columns[0] = vec![0];
        docks.widths[0] = 280.;
        docks.dock_band(2, 3, 120., false);
        docks.status_height = 28.;

        let before_insets = docks.insets(1280., 800.);
        assert!(before_insets[0] > 280. && before_insets[3] > 140.);
        let before_json = serde_json::to_string(&docks.preferences()).unwrap();

        docks.hidden = true;
        assert_eq!(docks.insets(1280., 800.), [0.; 4]);
        assert!(!docks.status_line_visible());
        assert!(!docks.panel_visible(0));
        assert_eq!(
            serde_json::to_string(&docks.preferences()).unwrap(),
            before_json,
            "hiding panels must not alter saved layout JSON",
        );

        docks.hidden = false;
        assert_eq!(docks.insets(1280., 800.), before_insets);
        assert!(docks.status_line_visible());
        assert!(docks.panel_visible(0));
    }

    #[test]
    fn single_quad_requires_a_stable_device_grid() {
        use super::rounded_grid_matches;
        use gpui::{point, px};

        let origin = point(px(98.5 / 3.), px(194.5 / 3.));
        assert!(!rounded_grid_matches(3., origin));
        assert!(rounded_grid_matches(3., point(px(17.), px(30.))));
        for scale in [1., 2., 4.] {
            assert!(rounded_grid_matches(scale, origin));
            assert!(!rounded_grid_matches(scale, point(px(-1.), px(0.))));
        }
        assert!(!rounded_grid_matches(2.625, origin));
    }

    #[test]
    fn top_fringe_span_matches_rounded_surface() {
        use super::{DOCK_RADIUS, rounded_surface, top_fringe_span};
        use gpui::{point, px};
        for (width, height, radius) in [
            (1265., 29., DOCK_RADIUS),
            (240., 740., DOCK_RADIUS),
            (240.5, 350.25, DOCK_RADIUS),
            (17.5, 40., DOCK_RADIUS),
            (16.5, 40., DOCK_RADIUS),
            (16., 40., DOCK_RADIUS),
            (12., 12., DOCK_RADIUS),
            (100., 80., 0.),
        ] {
            let r = radius.min(width * 0.5).min(height * 0.5);
            let mut left = f32::INFINITY;
            let mut right = f32::NEG_INFINITY;
            rounded_surface(point(px(0.), px(0.)), width, height, radius, -1., 0.5, |rect, _| {
                if rect.top() < px(0.) {
                    left = left.min(f32::from(rect.left()));
                    right = right.max(f32::from(rect.right()));
                }
            });
            let expected = (left < right).then_some([left, right]);
            assert_eq!(
                top_fringe_span(width, r),
                expected,
                "width={width} height={height} radius={radius}"
            );
        }
    }

    #[test]
    fn folded_stacked_panel_close_button_clears_divider_and_sidebar_edge() {
        for touch in [false, true] {
            let full_reach = super::edge_reach(touch);
            for scale in [0.5_f32, 1.0, 1.2, 1.5, 1.6, 2.0, 3.0] {
                let header = super::header_height(scale);
                let cell = super::MIN_BAND_HEIGHT.max(header);
                let divider_reach = super::stack_divider_reach(touch, true, header);
                assert!(
                    cell - divider_reach >= header,
                    "touch={touch} scale={scale} header={header} cell={cell} reach={divider_reach}"
                );
                assert_eq!(super::stack_divider_reach(touch, false, header), full_reach);

                // Folded top band edge also stays below the scaled header/close button.
                let band_inner = full_reach.min(cell / 4.).min(divider_reach);
                assert!(cell - band_inner >= header);

                // Left-sidebar right padding still keeps the close button clear of the vertical edge.
                let width = 200.;
                let close_right = width - super::header_right_padding(true, touch);
                assert!(close_right <= width - full_reach);
            }
        }
    }

    /// Geometric invariants for `floating_surface` (`(200, 150, 400, 300)`,
    /// `DOCK_RADIUS = 8`, `first_row = 0`): title and body share one non-overlapping
    /// full-coverage backdrop layer, and outer/bottom rounded corners `(1, h-2)` /
    /// `(w-2, h-2)` emit zero coverage.
    #[test]
    fn floating_surface_rounded_spans_cover_title_and_body_once_and_leave_corners_transparent() {
        use super::{DOCK_RADIUS, FLOATING_TITLE, rounded_grid_matches, rounded_surface};
        use gpui::{Bounds, Pixels, point, px};

        let origin = point(px(200.), px(150.));
        let (width, height) = (400., 300.);
        for scale in [1.0_f32, 2.0_f32] {
            assert!(rounded_grid_matches(scale, origin));
            let mut spans: Vec<(Bounds<Pixels>, f32)> = Vec::new();
            rounded_surface(origin, width, height, DOCK_RADIUS, 0., 1. / scale, |rect, coverage| {
                spans.push((rect, coverage));
            });
            let cover = |lx: f32, ly: f32| -> (usize, f32) {
                let p = origin + point(px(lx + 0.25), px(ly + 0.25));
                let mut count = 0usize;
                let mut total = 0.0_f32;
                for &(rect, alpha) in &spans {
                    if p.x >= rect.left() && p.x < rect.right() && p.y >= rect.top() && p.y < rect.bottom() {
                        count += 1;
                        total += alpha;
                    }
                }
                (count, total)
            };

            // Title row center (`y = FLOATING_TITLE / 2`) and body center share one
            // full-coverage pass without overlapping spans (no double-tint).
            assert_eq!(cover(width / 3., FLOATING_TITLE * 0.5), (1, 1.0), "title single pass @ {scale}x");
            assert_eq!(cover(width * 0.5, height * 0.5), (1, 1.0), "body single pass @ {scale}x");

            // Left, right and bottom mid-edge probes also receive exact single-pass full
            // coverage with no gap or double-tint.
            for (ex, ey) in [
                (0., height * 0.5),
                (width - 0.5, height * 0.5),
                (width * 0.5, height - 0.5),
            ] {
                assert_eq!(
                    cover(ex, ey),
                    (1, 1.0),
                    "edge ({ex}, {ey}) must be covered once at full opacity @ {scale}x"
                );
            }

            // Outer corners and the bottom corner probes
            // `(1, h-2)` and `(w-2, h-2)` sit outside the rounded backdrop mask.
            for (cx, cy) in [
                (0., 0.),
                (width - 1., 0.),
                (0., height - 1.),
                (width - 1., height - 1.),
                (1., height - 2.),
                (width - 2., height - 2.),
            ] {
                let (count, total) = cover(cx, cy);
                assert_eq!(
                    (count, total),
                    (0, 0.0),
                    "rounded corner ({cx}, {cy}) must stay transparent @ {scale}x"
                );
            }
        }
    }
}

/// 5.H9: saves made while `float_panel`'s window is scheduled record the
/// panel as it will be, the last scheduled window settles with one write,
/// and a window that fails or is cancelled writes back the docks shown.
#[cfg(test)]
mod opening_tests {
    use super::{Detached, DockLayout};
    use graffitty_client_config::bindings::Platform;
    use graffitty_client_config::config::resolve_documents;

    const A: [f32; 4] = [40., 60., 320., 240.];
    const B: [f32; 4] = [400., 80., 300., 200.];

    /// Agents (0) over Sessions (1) on the left, panel 2 in the bottom band.
    fn docks() -> DockLayout {
        let settings = resolve_documents(vec![], Platform::Macos).unwrap();
        let mut docks = DockLayout::new(&settings, false);
        docks.columns = Default::default();
        docks.band_rows = Default::default();
        docks.rows.fill(0);
        docks.columns[0] = vec![0, 1];
        docks.dock_band(2, 3, 120., false);
        docks
    }

    /// What `float_panel` does once the window opened.
    fn opened(docks: &mut DockLayout, panel: usize, side: usize, bounds: [f32; 4]) {
        docks.remove_panel(panel);
        docks.floating[panel] = Some(Detached { window: None, home: side, bounds: std::rc::Rc::new(std::cell::Cell::new(bounds)) });
    }

    fn saved(docks: &DockLayout) -> serde_json::Value {
        serde_json::to_value(docks.preferences()).unwrap()
    }

    fn floating(saved: &serde_json::Value, docks: &DockLayout, panel: usize) -> serde_json::Value {
        saved["panels"][docks.key(panel)]["floating"].clone()
    }

    #[test]
    fn a_save_before_the_windows_open_records_them_as_floating_once() {
        let mut docks = docks();
        let docked = saved(&docks);
        // MonitorSubtabs._return_panels: two windows scheduled, then one save.
        docks.begin_opening(0, 0, A);
        docks.begin_opening(2, 3, B);
        docks.record_openings();
        let written = saved(&docks);
        assert_ne!(written, docked);
        assert_eq!(floating(&written, &docks, 0), serde_json::json!(A));
        assert_eq!(floating(&written, &docks, 2), serde_json::json!(B));
        // Both windows open: no further write, and the written docks are exact.
        opened(&mut docks, 0, 0, A);
        assert!(!docks.settle_opening(0, true), "another window is still scheduled");
        opened(&mut docks, 2, 3, B);
        assert!(!docks.settle_opening(2, true), "the earlier save already wrote this state");
        assert_eq!(saved(&docks), written);
    }

    #[test]
    fn windows_opened_without_an_earlier_save_write_once_after_the_last() {
        let mut docks = docks();
        // restore_docks schedules each saved window and saves nothing first.
        docks.begin_opening(0, 0, A);
        docks.begin_opening(1, 0, B);
        opened(&mut docks, 0, 0, A);
        assert!(!docks.settle_opening(0, true));
        opened(&mut docks, 1, 0, B);
        assert!(docks.settle_opening(1, true), "one write for both windows");
        assert!(!docks.settle_opening(1, false), "nothing is owed twice");
    }

    #[test]
    fn a_window_that_fails_to_open_writes_back_the_docked_panel() {
        let mut docks = docks();
        let docked = saved(&docks);
        docks.begin_opening(1, 0, A);
        docks.record_openings();
        assert_eq!(floating(&saved(&docks), &docks, 1), serde_json::json!(A));
        // open_window failed: the panel stays where it is shown, in its dock.
        assert!(docks.settle_opening(1, false));
        assert_eq!(saved(&docks), docked);
        // Without an earlier save, nothing needs rewriting.
        docks.begin_opening(1, 0, A);
        assert!(!docks.settle_opening(1, false));
        assert_eq!(saved(&docks), docked);
    }

    #[test]
    fn a_panel_moved_or_closed_before_its_window_opens_saves_where_it_is() {
        let mut docks = docks();
        docks.begin_opening(1, 0, A);
        // The user docks it on the right before the deferred open runs.
        docks.remove_panel(1);
        docks.push_panel(1, 1);
        let moved = saved(&docks);
        assert_eq!(floating(&moved, &docks, 1), serde_json::Value::Null);
        assert_eq!(moved["columns"][1], serde_json::json!([docks.key(1)]));
        docks.record_openings();
        // The deferred open sees the move and gives up: write the docks once.
        assert!(docks.settle_opening(1, false));
        assert_eq!(saved(&docks), moved);
        // Closed before it opened: never recorded as floating.
        docks.begin_opening(0, 0, B);
        docks.remove_panel(0);
        assert_eq!(floating(&saved(&docks), &docks, 0), serde_json::Value::Null);
        assert!(!docks.settle_opening(0, false));
    }
}

#[cfg(test)]
mod escape_title_tests {
    use super::escape_title;
    use gpui::{point, px};

    #[test]
    fn escape_ends_an_unmoved_title_press_so_the_release_does_not_fold() {
        let mut press = Some(point(px(40.), px(10.)));
        assert!(escape_title(&mut press, || false), "consumed like DockableWindow._title_event");
        assert_eq!(press, None);
        // With nothing pressed or moving, Escape reaches the panel's content.
        assert!(!escape_title(&mut press, || false));
    }

    #[test]
    fn escape_still_cancels_a_floating_move() {
        let mut press = None;
        let mut cancelled = false;
        assert!(escape_title(&mut press, || { cancelled = true; true }));
        assert!(cancelled);
        let mut press = Some(point(px(1.), px(1.)));
        let mut asked = false;
        assert!(escape_title(&mut press, || { asked = true; false }));
        assert!(asked, "the move is cancelled even when a press is pending");
    }
}

#[cfg(test)]
mod closed_floating_tests {
    use super::{DockLayout, Detached, MESSAGES, PANELS, Preferences, SESSIONS};
    use graffitty_client_config::bindings::Platform;
    use graffitty_client_config::config::resolve_documents;

    const RECT: [f32; 4] = [10., 20., 420., 560.];

    fn docks() -> DockLayout {
        DockLayout::new(&resolve_documents(vec![], Platform::Macos).unwrap(), false)
    }

    fn float(docks: &mut DockLayout, panel: usize) {
        docks.remove_panel(panel);
        docks.floating[panel] = Some(Detached { window: None, home: 0, bounds: std::rc::Rc::new(std::cell::Cell::new(RECT)) });
    }

    fn restart(saved: serde_json::Value) -> DockLayout {
        let prefs: Preferences = serde_json::from_value(saved).unwrap();
        let mut next = docks();
        // restore_docks first rebuilds the columns from the saved ones.
        for i in 0..next.panel_count() {
            next.remove_panel(i);
        }
        next.restore_closed_floating(&prefs);
        next
    }

    /// PanelWindow.default_dock_side: Agents closed while floating opens
    /// floating again, also after a restart, at its last bounds.
    #[test]
    fn a_panel_closed_floating_floats_again_after_a_restart() {
        let agents = PANELS.iter().position(|&n| n == "agents").unwrap();
        let mut docks = docks();
        float(&mut docks, agents);
        assert!(docks.close_floating_panel(agents).is_some());
        assert!(docks.closed_floating[agents] && docks.closed[agents].is_none());
        let saved = serde_json::to_value(docks.preferences()).unwrap();
        let panel = &saved["panels"][docks.key(agents)];
        assert_eq!(panel["closed_floating"], serde_json::json!(RECT));
        assert!(panel["floating"].is_null() && panel["open"] == false, "it does not reopen at launch");
        let next = restart(saved);
        assert!(next.closed_floating[agents]);
        assert_eq!(next.last_floating[agents], Some(RECT));
    }

    #[test]
    fn sessions_messages_and_notifications_keep_their_own_close() {
        let notifications = PANELS.iter().position(|&n| n == "notifications").unwrap();
        let mut docks = docks();
        for panel in [SESSIONS, MESSAGES, notifications] {
            float(&mut docks, panel);
            assert!(docks.close_floating_panel(panel).is_some());
            assert!(!docks.closed_floating[panel], "{} must not float again", PANELS[panel]);
        }
    }

    #[test]
    fn a_bad_or_open_saved_rect_does_not_float_again() {
        let agents = PANELS.iter().position(|&n| n == "agents").unwrap();
        let mut docks = docks();
        float(&mut docks, agents);
        docks.close_floating_panel(agents);
        let mut saved = serde_json::to_value(docks.preferences()).unwrap();
        saved["panels"][docks.key(agents)]["closed_floating"] = serde_json::json!([0., 0., 0., 560.]);
        assert!(!restart(saved.clone()).closed_floating[agents], "no area");
        saved["panels"][docks.key(agents)]["closed_floating"] = serde_json::json!(RECT);
        let prefs: Preferences = serde_json::from_value(saved).unwrap();
        let mut open = super::DockLayout::new(&resolve_documents(vec![], Platform::Macos).unwrap(), false);
        open.restore_closed_floating(&prefs);
        assert!(!open.panel_open(agents) || !open.closed_floating[agents], "a docked panel is not also closed floating");
    }
}

#[cfg(test)]
mod closed_place_tests {
    use super::{DockLayout, SESSIONS, restored_folded};
    use graffitty_client_config::bindings::Platform;
    use graffitty_client_config::config::resolve_documents;

    fn docks() -> DockLayout {
        let mut docks = DockLayout::new(&resolve_documents(vec![], Platform::Macos).unwrap(), false);
        docks.columns = Default::default();
        docks.band_rows = Default::default();
        docks.rows.fill(0);
        docks
    }

    /// ListDockSpace.restore_panel: Sessions closed in the middle of a
    /// sidebar comes back there, not at its end.
    #[test]
    fn a_closed_sidebar_panel_reopens_at_its_order() {
        let mut docks = docks();
        docks.columns[0] = vec![0, SESSIONS, 2];
        let closed = docks.closing_place(SESSIONS, 0);
        docks.remove_panel(SESSIONS);
        assert_eq!(docks.columns[0], vec![0, 2]);
        docks.reopen_at(SESSIONS, closed);
        assert_eq!(docks.columns[0], vec![0, SESSIONS, 2]);
    }

    /// Its own band row and that row's height come back, not a fresh
    /// default-height row.
    #[test]
    fn a_closed_band_panel_reopens_in_its_own_row_and_height() {
        let mut docks = docks();
        docks.dock_band(0, 3, 120., false);
        docks.dock_band(SESSIONS, 3, 200., false);
        let closed = docks.closing_place(SESSIONS, 3);
        assert!(closed.own_row);
        let height = closed.height;
        let rows_before = docks.placement().rows_of(3).len();
        docks.remove_panel(SESSIONS);
        docks.reopen_at(SESSIONS, closed);
        let p = docks.placement();
        assert_eq!(p.rows_of(3).len(), rows_before);
        let row = p.rows_of(3).iter().position(|r| r.contains(&SESSIONS)).unwrap();
        assert_eq!(row, closed.row);
        assert_eq!(p.heights_of(3)[row], height);
    }

    /// UI-09: "Restore a saved folded bar and verify its contents are shown."
    #[test]
    fn a_restored_bar_is_never_folded() {
        assert!(!restored_folded(true, true));
        assert!(restored_folded(true, false));
        assert!(!restored_folded(false, false));
    }
}

#[cfg(test)]
mod place_none_tests {
    use super::{DockLayout, PANELS, SESSIONS, floats_by_default};
    use graffitty_client_config::bindings::Platform;
    use graffitty_client_config::config::{parse, resolve_documents};

    fn settings(toml: &str) -> graffitty_client_config::config::Resolved {
        let config = parse(toml, std::path::Path::new("/config/client.toml"), &Default::default()).unwrap();
        resolve_documents(vec![config], Platform::Macos).unwrap()
    }

    fn docked(docks: &DockLayout, name: &str) -> bool {
        let id = docks.panel_id(name).unwrap();
        docks.columns.iter().any(|c| c.contains(&id))
    }

    #[test]
    fn monitor_peers_have_the_same_commands_without_duplicate_docks() {
        let config = settings("");
        let primary = DockLayout::new(&config, false);
        let peer = DockLayout::for_window(&config, false, true);
        assert_eq!(peer.names, primary.names);
        assert!(docked(&primary, "agents"));
        assert!(peer.docked_panels().is_empty());
    }

    /// PanelWindow.default_dock_side treats built-ins like any mod panel:
    /// `place = "none"` opens a window instead of the left sidebar.
    #[test]
    fn a_built_in_placed_nowhere_does_not_dock() {
        let defaults = DockLayout::new(&settings(""), false);
        assert!(docked(&defaults, "agents"), "the default Agents panel docks left");
        let agents = defaults.panel_id("agents").unwrap();
        assert!(defaults.columns[0].contains(&agents), "the default Agents panel docks in the left sidebar");
        let overridden = settings("[mods.agents]\nplace = \"none\"\n[mods.sessions]\nplace = \"none\"\nopen = true\n");
        let docks = DockLayout::new(&overridden, false);
        assert!(!docked(&docks, "agents") && !docked(&docks, "sessions"));
        assert!(floats_by_default(&overridden.mods["agents"]));
        assert!(floats_by_default(&overridden.mods[PANELS[SESSIONS]]));
        assert!(!floats_by_default(&settings("").mods["agents"]));
    }

    /// Notifications and Messages are not mods: nothing floats them by default.
    #[test]
    fn only_mod_panels_float_by_default() {
        let resolved = settings("");
        assert!(!resolved.mods.contains_key("notifications") && !resolved.mods.contains_key("messages"));
    }
}

#[cfg(test)]
mod mod_override_tests {
    use super::{PANELS, Side, TITLES, status_side_allowed, title_source};
    use graffitty_client_config::bindings::Platform;
    use graffitty_client_config::config::{parse, resolve_documents};

    fn settings(toml: &str) -> graffitty_client_config::config::Resolved {
        let config = parse(toml, std::path::Path::new("/config/client.toml"), &Default::default()).unwrap();
        resolve_documents(vec![config], Platform::Macos).unwrap()
    }

    /// mods-reference: `[mods.agents] title = "My Agents"` renames the
    /// built-in panel.
    #[test]
    fn a_built_in_panel_takes_its_configured_title() {
        let agents = PANELS.iter().position(|&n| n == "agents").unwrap();
        let renamed = settings("[mods.agents]\ntitle = \"My Agents\"\n");
        let title = renamed.mods["agents"].title.as_deref();
        assert_eq!(title_source(title, TITLES.get(agents).copied(), "agents"), "My Agents");
        // The default keeps the localized built-in key.
        let defaults = settings("");
        assert_eq!(title_source(defaults.mods["agents"].title.as_deref(), TITLES.get(agents).copied(), "agents"), "Agents");
        // Notifications is no mod; a user mod without a title shows its name.
        assert_eq!(title_source(None, Some(TITLES[4]), "notifications"), "Notifications");
        assert_eq!(title_source(None, None, "notes"), "notes");
    }

    /// UI-09 with `[mods.status-line] sides = ["bottom"]`: the status line
    /// never moves to, or restores into, the top band.
    #[test]
    fn the_status_line_stays_in_its_allowed_band() {
        assert!(status_side_allowed(None, true) && status_side_allowed(None, false));
        let bottom = [Side::Bottom];
        assert!(!status_side_allowed(Some(&bottom), true));
        assert!(status_side_allowed(Some(&bottom), false));
        let restricted = settings("[mods.status-line]\nsides = [\"top\"]\nplace = \"top\"\n");
        let sides = restricted.mods["status-line"].sides.as_deref();
        assert!(status_side_allowed(sides, true) && !status_side_allowed(sides, false));
    }
}

#[cfg(test)]
mod saved_entry_tests {
    use super::{DockLayout, MESSAGES, PANELS, Preferences, SESSIONS, refuses_open};
    use graffitty_client_config::bindings::Platform;
    use graffitty_client_config::config::{parse, resolve_documents};
    use std::collections::BTreeSet;

    fn settings(toml: &str) -> graffitty_client_config::config::Resolved {
        let config = parse(toml, std::path::Path::new("/config/client.toml"), &Default::default()).unwrap();
        resolve_documents(vec![config], Platform::Macos).unwrap()
    }

    fn prefs(panels: serde_json::Value) -> Preferences {
        serde_json::from_value(serde_json::json!({
            "columns": [[], [], [], []], "widths": [44., 44., 220., 220.], "expanded": [300., 300., 300., 300.],
            "panels": panels,
        }))
        .unwrap()
    }

    /// ListDockSpace.restore_open: `saved.get(key, {}).get("open", spec.open)`.
    #[test]
    fn a_built_in_missing_from_the_saved_docks_takes_its_default_place() {
        let resolved = settings("");
        let docks = DockLayout::new(&resolved, false);
        let agents = docks.panel_id("agents").unwrap();
        let side = docks.columns.iter().position(|c| c.contains(&agents)).expect("Agents opens by default");
        let none = BTreeSet::new();
        assert_eq!(docks.unsaved_default(agents, &prefs(serde_json::json!({})), &none, true), Some(side));
        // Saved closed on purpose: it stays closed.
        let closed = prefs(serde_json::json!({ docks.key(agents): { "open": false } }));
        assert_eq!(docks.unsaved_default(agents, &closed, &none, true), None);
        // Already placed by the saved columns: not added twice.
        assert_eq!(docks.unsaved_default(agents, &prefs(serde_json::json!({})), &BTreeSet::from([agents]), true), None);
    }

    #[test]
    fn notifications_and_messages_are_not_restored_as_mods() {
        let resolved = settings("");
        let docks = DockLayout::new(&resolved, false);
        let notifications = PANELS.iter().position(|&n| n == "notifications").unwrap();
        for panel in [notifications, MESSAGES] {
            let is_mod = resolved.mods.contains_key(PANELS[panel]);
            assert!(!is_mod);
            assert_eq!(docks.unsaved_default(panel, &prefs(serde_json::json!({})), &BTreeSet::new(), is_mod), None);
        }
    }

    /// `enabled = false` disables the mod: Sessions placed nowhere no
    /// longer floats, and an open one may still close.
    #[test]
    fn a_disabled_built_in_never_opens() {
        let disabled = settings("[mods.sessions]\nenabled = false\nplace = \"none\"\n");
        let spec = disabled.mods.get(PANELS[SESSIONS]);
        assert!(refuses_open(spec, false));
        assert!(!refuses_open(spec, true), "closing stays possible");
        let defaults = settings("");
        assert!(!refuses_open(defaults.mods.get(PANELS[SESSIONS]), false));
        assert!(!refuses_open(None, false), "Notifications and Messages are no mods");
        let docks = DockLayout::new(&disabled, false);
        assert!(!docks.columns.iter().any(|c| c.contains(&SESSIONS)));
    }

    /// Short bar row JSON fixture (`28.0` px bottom bar row alongside `395.5` px
    /// left sidebar): `Preferences` deserialization preserves both the sidebar
    /// width and the 28 px row height.
    #[test]
    fn short_bar_row_preferences_json_deserializes_with_sidebar_width_intact() {
        let resolved = settings("");
        let docks = DockLayout::new(&resolved, false);
        let saved: Preferences = serde_json::from_value(serde_json::json!({
            "columns": [[docks.key(SESSIONS)], [], [], []],
            "widths": [395.5, 300.0, 220.0, 220.0],
            "expanded": [395.5, 300.0, 300.0, 300.0],
            "band_rows": [[], [28.0]],
            "panels": {
                docks.key(SESSIONS): {
                    "open": true,
                    "folded": false,
                    "weight": 1.0,
                    "row": 0,
                    "scale": 1.0
                }
            }
        }))
        .unwrap();
        assert!((saved.widths[0] - 395.5).abs() < 1e-4);
        assert_eq!(saved.band_rows, [Vec::<f32>::new(), vec![28.0]]);
        assert!(saved.panels[&docks.key(SESSIONS)].open);
    }
}

#[cfg(test)]
mod pane_icon_tests {
    use super::Icons;
    use gpui::AssetSource;
    use std::borrow::Cow;

    fn assert_rasterizes_nonempty(label: &str, bytes: &[u8]) {
        let svg = std::str::from_utf8(bytes)
            .unwrap_or_else(|e| panic!("{label} is not UTF-8 SVG: {e}"))
            .replace("currentColor", "#ffffff");
        let tree = resvg::usvg::Tree::from_str(&svg, &Default::default())
            .unwrap_or_else(|e| panic!("{label} failed SVG parse: {e}"));
        let view = tree.size();
        assert!(view.width() > 0. && view.height() > 0., "{label} has empty SVG viewbox");
        let mut pixmap = resvg::tiny_skia::Pixmap::new(24, 24).expect("24x24 pixmap");
        let transform = resvg::tiny_skia::Transform::from_scale(
            24.0 / view.width(),
            24.0 / view.height(),
        );
        resvg::render(&tree, transform, &mut pixmap.as_mut());
        let opaque = pixmap.pixels().iter().filter(|p| p.alpha() > 0).count();
        assert!(opaque > 0, "{label} rasterized with zero opaque pixels");
    }

    #[test]
    fn pane_strip_and_context_menu_icons_are_embedded_and_rasterize() {
        for name in [
            "folder-tree.svg",
            "chromium-white.svg",
            "stats.svg",
            "trash-2.svg",
            "x.svg",
            "cpu.svg",
            "ram.svg",
            "split-right.svg",
            "split-down.svg",
            "circle-pause.svg",
        ] {
            let asset = Icons
                .load(name)
                .unwrap_or_else(|e| panic!("Icons::load({name}) error: {e}"))
                .unwrap_or_else(|| panic!("Icons::load({name}) missing"));
            assert!(
                matches!(asset, Cow::Borrowed(_)),
                "{name} must be embedded rather than read from a checkout"
            );
            assert_rasterizes_nonempty(name, asset.as_ref());
        }

        for dir in ["left", "right", "up", "down"] {
            let inline = crate::context_menu::split_icon(dir);
            let loaded = Icons
                .load(&inline)
                .unwrap_or_else(|e| panic!("Icons::load(split_icon({dir})) error: {e}"))
                .unwrap_or_else(|| panic!("Icons::load(split_icon({dir})) missing"));
            assert_eq!(loaded.as_ref(), inline.as_bytes());
            assert_rasterizes_nonempty(&format!("split_icon({dir})"), loaded.as_ref());
        }

        assert!(Icons.load("../x.svg").unwrap().is_none());
        assert!(Icons.load("nested/x.svg").unwrap().is_none());
    }
}

#[cfg(test)]
mod status_line_tests {
    use super::{DockLayout, MESSAGES, Preferences, SESSIONS, ZoomTarget, point, px, size, zoom_direction, zoom_scale};
    use gpui::{Bounds, Keystroke};
    use graffitty_client_config::{bindings::Platform, config::{Resolved, parse, resolve_documents}};

    fn settings(text: &str) -> Resolved {
        let config = parse(text, std::path::Path::new("/config/client.toml"), &Default::default()).unwrap();
        resolve_documents(vec![config], Platform::Macos).unwrap()
    }

    fn reloaded(docks: &DockLayout, settings: &Resolved) -> DockLayout {
        // The docks are stored as TOML.
        let saved: Preferences = toml::Value::try_from(docks.preferences()).unwrap().try_into().unwrap();
        let mut next = DockLayout::new(settings, false);
        next.restore_status(&saved, true);
        next.overlay_scales = saved.overlay_scales;
        next
    }

    #[test]
    fn the_status_line_zooms_with_its_reservation_and_keeps_its_scale() {
        let settings = settings("");
        let mut docks = DockLayout::new(&settings, false);
        assert_eq!((docks.status_height, docks.shown_insets(1280., 800.)[3]), (28., 28. + docks.gap));
        for (steps, direction, scale, height) in [(5, 1, 1.5, 42.), (40, 1, 3., 84.), (40, -1, 0.5, 14.), (1, 0, 1., 28.), (5, 1, 1.5, 42.)] {
            for _ in 0..steps {
                docks.status_scale = zoom_scale(docks.status_scale, direction);
            }
            docks.show_status(true);
            assert_eq!((docks.status_scale, docks.status_height), (scale, height));
            assert_eq!(docks.shown_insets(1280., 800.)[3], height + docks.gap);
        }
        docks.overlay_scales.insert("picker".into(), 1.2);
        let next = reloaded(&docks, &settings);
        assert_eq!((next.status_scale, next.status_height), (1.5, 42.));
        assert_eq!((next.overlay_scale("picker"), next.overlay_scale("other")), (1.2, 1.));
    }

    #[test]
    fn a_closed_status_line_stays_closed_and_an_untouched_one_follows_its_mod() {
        let (open, closed) = (settings(""), settings("[mods.status-line]\nopen = false\n"));
        let mut docks = DockLayout::new(&open, false);
        assert!(!reloaded(&docks, &closed).status_line_visible(), "never toggled: the mod decides");
        for shown in [false, true] {
            docks.show_status(shown);
            docks.status_open = Some(shown);
            assert_eq!(reloaded(&docks, &open).status_line_visible(), shown);
            assert_eq!(reloaded(&docks, &closed).status_line_visible(), shown);
        }
        let saved = docks.preferences();
        docks.restore_status(&saved, false);
        assert!(!docks.status_line_visible(), "a disabled mod never shows");
    }

    /// ListDockSpace.dock_default: a band's rows run top to bottom, and
    /// `after` takes the row below its target.
    #[test]
    fn a_panel_after_the_status_line_takes_the_row_below_it() {
        let after = |place: &str| settings(&format!(
            "[mods.status-line]\nplace = \"{place}\"\n[mods.notes]\nentry = \"/n.js\"\nhost = \"panel\"\nplace = \"{place}\"\nafter = \"status-line\"\nsize = 160\nopen = true\n\
             [mods.ticker]\nentry = \"/t.js\"\nhost = \"bar\"\nplace = \"{place}\"\nafter = \"notes\"\nsize = 20\nopen = true\n"));
        let mut docks = DockLayout::new(&after("bottom"), false);
        let (notes, ticker) = (docks.panel_id("notes").unwrap(), docks.panel_id("ticker").unwrap());
        assert_eq!(docks.beyond_status(), [ticker, notes], "a mod after one of them follows too");
        let insets = docks.shown_insets(1280., 800.);
        assert_eq!(insets[3], 160. + 20. + 28. + 3. * docks.gap);
        assert_eq!(docks.status_offset(insets), 160. + 20. + 2. * docks.gap, "both rows are below it");
        // A panel docked next to the terminals stays above the status line.
        docks.dock_band(SESSIONS, 3, 100., false);
        assert_eq!(docks.beyond_status(), [ticker, notes]);
        assert_eq!(docks.status_offset(docks.shown_insets(1280., 800.)), 160. + 20. + 2. * docks.gap);

        let mut docks = DockLayout::new(&after("top"), false);
        docks.dock_band(MESSAGES, 2, 100., false);
        assert!(docks.beyond_status().is_empty(), "below a top status line is toward the terminals");
        assert_eq!(docks.status_offset(docks.shown_insets(1280., 800.)), 0.);
        assert_eq!(docks.placement().rows_of(2)[0], [notes]);
    }

    #[test]
    fn font_size_keys_reach_a_whole_panel_and_the_topmost_one() {
        let mut docks = DockLayout::new(&settings(""), false);
        docks.columns = [vec![SESSIONS], vec![], vec![], vec![MESSAGES]];
        let area = |x: f32, y: f32, w: f32, h: f32| Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
        docks.areas[SESSIONS].set(area(0., 0., 200., 500.));
        docks.areas[MESSAGES].set(area(200., 400., 600., 100.));
        docks.status_area.set(area(200., 500., 600., 28.));
        let at = |docks: &DockLayout, x: f32, y: f32| docks.zoom_target_at(point(px(x), px(y)));
        assert_eq!(at(&docks, 5., 2.), Some(ZoomTarget::Panel(SESSIONS)), "its title row");
        docks.folded[SESSIONS] = true;
        assert_eq!(at(&docks, 5., 2.), Some(ZoomTarget::Panel(SESSIONS)), "folded");
        assert_eq!(at(&docks, 300., 510.), Some(ZoomTarget::StatusLine));
        assert_eq!(at(&docks, 300., 450.), None, "Messages is not a mod");
        assert_eq!(at(&docks, 300., 200.), None, "a terminal");
        // One floating in this window covers what is under it.
        docks.areas[0].set(area(100., 0., 300., 600.));
        docks.floating[0] = Some(super::Detached { window: None, home: 0, bounds: Default::default() });
        assert_eq!(at(&docks, 150., 2.), Some(ZoomTarget::Panel(0)));
        assert_eq!(at(&docks, 300., 510.), Some(ZoomTarget::Panel(0)));

        let bindings = settings("").bindings;
        let step = |key: &'static str| zoom_direction(&Keystroke::parse(key).unwrap(), &bindings);
        assert_eq!((step("cmd-="), step("cmd--"), step("cmd-0"), step("a")), (Some(1), Some(-1), Some(0), None));
    }
}
