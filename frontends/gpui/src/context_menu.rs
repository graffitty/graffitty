use super::*;

/// Set during smoke runs: menus stay in-app so fixtures can click them.
pub(super) struct InAppMenus;
impl Global for InAppMenus {}

/// Godot's `prefer_native_menu`: on platforms with native context menus
/// (macOS), shows `items` natively and calls `choose` with the picked tag.
/// Returns false when the caller should draw its in-app menu instead.
pub(super) fn native(
    at: Point<Pixels>,
    items: Vec<gpui::PopupMenuItem>,
    window: &Window,
    cx: &mut Context<Desktop>,
    choose: impl FnOnce(&mut Desktop, usize, &mut Context<Desktop>) + 'static,
) -> bool {
    if cx.has_global::<InAppMenus>() {
        return false;
    }
    let Some(chosen) = window.popup_native_menu(at, items) else {
        return false;
    };
    cx.spawn(async move |ui, cx| {
        if let Some(tag) = chosen.await.ok().flatten() {
            let _ = ui.update(cx, |ui, cx| {
                choose(ui, tag, cx);
                cx.notify();
            });
        }
    })
    .detach();
    true
}

/// A native row.
pub(super) fn action(tag: usize, label: String, enabled: bool) -> gpui::PopupMenuItem {
    gpui::PopupMenuItem::Action { tag, label, enabled, checked: false, icon_svg: None }
}

/// The deferred layer of the Close dialog and its failure: above every
/// popup's `with_priority` (menus 3, dropdowns up to 5), so a native close
/// request covers any menu still open and takes its clicks.
pub(super) const MODAL_LAYER: usize = 6;

pub(super) fn overlay(ui: &Desktop, list: impl IntoElement, close: fn(&mut Desktop), cx: &mut Context<Desktop>) -> Div {
    let dismiss =
        move |ui: &mut Desktop, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Desktop>| {
            close(ui);
            cx.stop_propagation();
            cx.notify();
        };
    // Escape closes the popup this overlay holds (its list, drawn just before).
    if let Some(last) = ui.popup_menus.borrow_mut().shown.last_mut() {
        last.1.get_or_insert(close);
    }
    div()
        .absolute()
        .inset_0()
        .child(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(MouseButton::Left, cx.listener(dismiss))
                .on_mouse_down(MouseButton::Right, cx.listener(dismiss)),
        )
        .child(list)
}

/// A menu row's icon: a bundled SVG asset or inline SVG source.
pub(super) enum Icon {
    Asset(&'static str),
    Svg(String),
}

/// One PopupMenu item.
pub(super) struct Item<T> {
    label: String,
    value: T,
    icon: Option<Icon>,
    danger: bool,
    heading: bool,
    disabled: bool,
    /// A radio-check item: `Some(checked)`.
    radio: Option<bool>,
    /// A check item: `Some(checked)`.
    check: Option<bool>,
    /// TouchMenu's `wrap_title`: on touch the label wraps instead of trimming.
    wrap: bool,
    /// The accelerator, right-aligned (TouchMenu._add_row's hint).
    shortcut: Option<String>,
    // A horizontal group shares one visual row but each button has its own
    // navigation index and touch bounds.
    buttons: Vec<Item<T>>,
}

impl<T> Item<T> {
    pub fn new(label: String, value: T) -> Self {
        Self { label, value, icon: None, danger: false, heading: false, disabled: false, radio: None, check: None, wrap: false, shortcut: None, buttons: Vec::new() }
    }
    pub fn buttons(mut self, buttons: Vec<Self>) -> Self {
        self.buttons = buttons;
        self
    }
    pub fn heading(label: String, value: T) -> Self {
        Self { heading: true, disabled: true, ..Self::new(label, value) }
    }
    #[cfg(test)]
    pub(super) fn is_heading(&self) -> bool {
        self.heading
    }
    #[cfg(test)]
    pub(super) fn is_disabled(&self) -> bool {
        self.disabled
    }
    #[cfg(test)]
    pub(super) fn label_text(&self) -> &str {
        &self.label
    }
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }
    /// PopupChrome.mark_danger: red icon and red text.
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
    /// PopupMenu.add_radio_check_item.
    pub fn radio(mut self, checked: bool) -> Self {
        self.radio = Some(checked);
        self
    }
    /// PopupMenu.add_check_item.
    pub fn check(mut self, checked: bool) -> Self {
        self.check = Some(checked);
        self
    }
    /// A subtab title row (TerminalTabBar's `wrap_title` metadata): on touch
    /// it wraps, its number before `\u{a0}\u{a0}` kept on the first line, and
    /// widens the menu up to [`TOUCH_TITLE_FRACTION`] of the window.
    pub fn wrap_title(mut self) -> Self {
        self.wrap = true;
        self
    }
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
    /// TouchMenu's shortcut hint: 12 pt at half opacity on the right; the
    /// tooltip reads "Label (Key)".
    pub fn shortcut(mut self, shortcut: Option<String>) -> Self {
        self.shortcut = shortcut;
        self
    }
}

/// WorkspaceView.split_direction_icon: a split square with an arrow toward
/// the side the new pane takes.
pub(super) fn split_icon(direction: &str) -> String {
    let arrow = match direction {
        "left" => "M10.5 12H5.5M7.5 10L5.5 12L7.5 14",
        "right" => "M13.5 12H18.5M16.5 10L18.5 12L16.5 14",
        "up" => "M12 10.5V5.5M10 7.5L12 5.5L14 7.5",
        _ => "M12 13.5V18.5M10 16.5L12 18.5L14 16.5",
    };
    let divider = if matches!(direction, "up" | "down") { r#"<path d="M3 12h18"/>"# } else { r#"<path d="M12 3v18"/>"# };
    format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><g fill="none" stroke="white" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="3" width="18" height="18" rx="2"/>{divider}<path stroke-width="1.75" d="{arrow}"/></g></svg>"#)
}

/// PopupChrome row and separator heights: 16 pt text with 22 pt of
/// v_separation; a 1 pt line with half the separation around it.
pub(super) const ROW: f32 = 44.;
/// TouchMenu.MAX_WIDTH: phone menus are at most this wide; longer
/// labels trim.
const TOUCH_MAX_WIDTH: f32 = 320.;
/// TouchMenu.SUBTAB_WIDTH_FRACTION: a touch menu with title rows grows to
/// this share of the window, and the titles wrap.
const TOUCH_TITLE_FRACTION: f32 = 0.7;
/// TouchMenu.MIN_TOUCH_WIDTH: never narrower than a finger target.
const TOUCH_MIN_WIDTH: f32 = 160.;
/// TouchMenu.MARGIN: the menu keeps this far from the window's edges.
const TOUCH_MARGIN: f32 = 8.;

/// TouchMenu._fit's width limit for a touch menu in a window `viewport` wide.
fn touch_width_limit(viewport: f32, titles: bool) -> f32 {
    let usable = (viewport - TOUCH_MARGIN * 2.).max(1.);
    if titles { (viewport * TOUCH_TITLE_FRACTION).min(usable) } else { TOUCH_MAX_WIDTH.min(usable) }
}
pub(super) const SEPARATOR: f32 = 11.;

/// PopupChrome's panel: translucent near-black, 1 pt white 14% border,
/// radius 10, 8 pt margins, a soft shadow; 16 pt ink text.
pub(super) fn panel<E: Styled>(element: E) -> E {
    element
        .p(px(8.))
        .rounded(px(10.))
        .border_1()
        .border_color(gpui::white().opacity(0.14))
        .bg(Hsla::from(Rgba { r: 0.055, g: 0.055, b: 0.065, a: 0.96 }))
        .shadow(vec![BoxShadow {
            color: gpui::black().opacity(0.25),
            offset: point(px(0.), px(3.)),
            blur_radius: px(10.),
            spread_radius: px(0.),
            inset: false,
        }])
        .text_size(px(16.))
        .text_color(rgb(INK))
}

/// PopupChrome's hover: UIAccent.PRIMARY at 28%.
pub(super) fn hover() -> Hsla {
    Hsla::from(rgb(0x7544a1)).opacity(0.28)
}

/// A touch-menu row under a held finger: white 24%, clearly brighter than
/// [`hover`] and readable under both ink and red danger text.
pub(super) fn pressed() -> Hsla {
    gpui::white().opacity(0.24)
}

/// PopupChrome's disabled ink: 35%.
pub(super) fn disabled() -> Hsla {
    Hsla::from(rgb(INK)).opacity(0.35)
}

/// PopupChrome's separator: white 12%, inset 4 pt.
pub(super) fn separator() -> Div {
    separator_of(SEPARATOR)
}

/// Labelled section divider height (TouchMenu's `── Panels ──` row).
const HEADING_HEIGHT: f32 = 28.;
/// Minimum visible width of each horizontal rule flanking a section heading.
const HEADING_LINE_MIN_WIDTH: f32 = 12.;

fn separator_of(height: f32) -> Div {
    div()
        .w_full()
        .h(px(height))
        .flex_none()
        .flex()
        .items_center()
        .child(div().mx(px(4.)).h(px(1.)).w_full().bg(gpui::white().opacity(0.12)))
}

/// Labelled divider: centered caption flanked by two visible horizontal lines.
fn heading_row(label: String, height: f32) -> Div {
    let line = || {
        div()
            .flex_1()
            .min_w(px(HEADING_LINE_MIN_WIDTH))
            .h(px(1.))
            .bg(gpui::white().opacity(0.22))
    };
    div()
        .w_full()
        .h(px(height))
        .flex_none()
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(4.))
        .text_size(px(13.))
        .text_color(rgb(0x9aa9b9))
        .child(line())
        .child(div().flex_initial().min_w_0().truncate().whitespace_nowrap().child(label))
        .child(line())
}

/// TouchMenu's metrics: every menu on touch, and desktop menus with a red
/// item. Rows 40 pt on touch (28 pt with 14 pt text on desktop), 20 pt icons,
/// 9 pt separators, a 0.12 s linear fade-in.
const TOUCH_ROW: f32 = 40.;
const TOUCH_DESKTOP_ROW: f32 = 28.;
const TOUCH_ICON: f32 = 20.;
const TOUCH_SEPARATOR: f32 = 9.;
const TOUCH_FADE: std::time::Duration = std::time::Duration::from_millis(120);

/// A popup's row height, icon size, separator height and text size; None
/// for the text keeps the panel's 16 pt.
pub(super) fn metrics(touch: bool, danger: bool) -> (f32, f32, f32, Option<f32>) {
    match (touch, danger) {
        (true, _) => (TOUCH_ROW, TOUCH_ICON, TOUCH_SEPARATOR, None),
        (false, true) => (TOUCH_DESKTOP_ROW, TOUCH_ICON, TOUCH_SEPARATOR, Some(14.)),
        (false, false) => (ROW, 16., SEPARATOR, None),
    }
}

/// UIAccent.DANGER and PopupChrome.INK.
const DANGER: u32 = 0xff625c;
const INK: u32 = 0xfafafa;

// Two 8 pt insets and two 1 pt borders surround the menu rows.
fn needs_scroll(
    rows: usize,
    headings: usize,
    separators: usize,
    metrics: (f32, f32, f32, Option<f32>),
    wraps: bool,
    available: Option<f32>,
) -> bool {
    let content = 18. + rows as f32 * metrics.0 + headings as f32 * HEADING_HEIGHT + separators as f32 * metrics.2;
    wraps || available.is_some_and(|height| content > height)
}

/// PopupChrome: a dark translucent panel (radius 10, 1 pt white 14% border,
/// 8 pt margins, soft shadow) that fades in over 0.18 s; 16 pt rows with 22 pt
/// of vertical separation, a 6 pt-round PRIMARY 28% hover, inset separators.
/// Touch menus and menus with a red item take TouchMenu's metrics instead
/// ([`metrics`]). `None` items are separators. The menu stays inside the window.
pub(super) fn popup<T: Clone + 'static>(
    ui: &Desktop,
    id: &'static str,
    at: Point<Pixels>,
    items: Vec<Option<Item<T>>>,
    cx: &mut Context<Desktop>,
    choose: impl Fn(&mut Desktop, T, &mut Window, &mut Context<Desktop>) + 'static,
) -> AnyElement {
    popup_closing(ui, id, at, items, None, cx, choose)
}

/// [`popup`] that never rises over its anchor: it fits the room below `at`
/// and scrolls (a menu opened from a button, Popups.open_button).
pub(super) fn popup_below<T: Clone + 'static>(
    ui: &Desktop,
    id: &'static str,
    at: Point<Pixels>,
    items: Vec<Option<Item<T>>>,
    cx: &mut Context<Desktop>,
    choose: impl Fn(&mut Desktop, T, &mut Window, &mut Context<Desktop>) + 'static,
) -> AnyElement {
    popup_placed(ui, id, at, items, None, Placement::Below, cx, choose)
}

/// A row's activation, as a tap runs it.
type Activate = Rc<dyn Fn(&mut Desktop, &mut Window, &mut Context<Desktop>)>;

/// TouchMenu's keyboard state for one popup: the highlighted row, and each
/// row's activation (`None` for separators and disabled rows).
#[derive(Default)]
struct Nav {
    room: Option<Size<f32>>,
    painted: Option<WindowId>,
    selected: Option<usize>,
    rows: Vec<Option<Activate>>,
    /// The visible panel rectangle, for [`touch_step`] to track touches on
    /// disabled rows, separators and headings without blocking outside taps.
    panel: Option<Bounds<Pixels>>,
    /// Each enabled row's painted bounds, for [`touch_step`].
    bounds: Vec<Option<Bounds<Pixels>>>,
    /// Set by [`Menus::reopen`] so the next render resets scroll immediately
    /// without wiping the cached window `room`.
    reopened: bool,
}

/// A finger held on an enabled touch-menu row, which shows [`pressed`].
/// Lifting while still holding this row activates it directly from raw
/// [`gpui::TouchEvent`]s and cancels the recognizer contact so neither GPUI's
/// recognizer nor Android's `screen::gesture` synthesizes a duplicate tap or
/// right-click.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Press {
    menu: &'static str,
    row: usize,
    touch: gpui::TouchId,
    start: Point<Pixels>,
}

/// A single-finger contact that began inside an open menu popup (whether on an
/// enabled row, a disabled row, a separator, or a heading).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Contact {
    menu: &'static str,
    touch: gpui::TouchId,
    start: Point<Pixels>,
    /// True once travel exceeded [`press_slop`], so release belongs to scrolling.
    scrolled: bool,
}

/// The touch state shared by every open popup. `contact` tracks the first
/// finger inside a menu. Once another finger cancels the press, wait for
/// every overlapping touch to lift before accepting a new tap.
#[derive(Clone, Debug, Default, PartialEq)]
struct TouchState {
    press: Option<Press>,
    contact: Option<Contact>,
    ignored: Vec<gpui::TouchId>,
}

/// Result of feeding one raw touch event to [`touch_step`].
#[derive(Clone, Debug, PartialEq)]
struct TouchOutcome {
    state: TouchState,
    /// Enabled `(menu, row)` activated by a clean lift on the held row.
    activate: Option<(&'static str, usize)>,
    /// Cancel the platform/GPUI touch recognizer and stop propagation on this
    /// non-scrolling release so no synthesized click or right-click follows.
    cancel_touch: bool,
}

/// How far a held finger may travel and stay pressed: the recognizer's tap
/// slop, past which the contact scrolls instead of tapping.
fn press_slop() -> Pixels {
    gpui::GestureTuning::default().touch_slop
}

/// Whether `position` still holds `press` in its menu's `rows`.
fn holds(press: &Press, rows: &[Option<Bounds<Pixels>>], position: Point<Pixels>) -> bool {
    rows.get(press.row).copied().flatten().is_some_and(|row| row.contains(&position))
        && (position - press.start).magnitude() <= f64::from(f32::from(press_slop()))
}

/// Background for a popup row: a held touch row wins over keyboard selection,
/// and disabled rows never take a background.
fn row_background(disabled: bool, held: bool, selected: bool) -> Option<Hsla> {
    if disabled {
        None
    } else if held {
        Some(pressed())
    } else if selected {
        Some(hover())
    } else {
        None
    }
}

/// Hover styling is disabled on disabled rows, while a finger holds the row,
/// and after touch input: a touch moves GPUI's pointer to where it lands and
/// leaves it there, so hover would keep lighting the row under the last
/// touch (after a scroll, a lift off the row, or a submenu opening under the
/// finger) and read as a press. Only [`pressed`] answers a finger.
fn row_hover_enabled(disabled: bool, held: bool, touch_input: bool) -> bool {
    !disabled && !held && !touch_input
}

/// One popup's view of a raw touch. The topmost popup sees each event first,
/// so the first menu containing a new finger claims it; only that menu moves
/// or releases it. Leaving the row, passing the slop, a second finger and
/// cancel clear the press. Lifting while still holding an enabled row returns
/// `activate`; non-scrolling lifts inside the menu return `cancel_touch`.
fn touch_step(
    mut state: TouchState,
    menu: &'static str,
    panel: Option<Bounds<Pixels>>,
    rows: &[Option<Bounds<Pixels>>],
    e: &gpui::TouchEvent,
) -> TouchOutcome {
    use gpui::TouchPhase;
    let owned_press = state.press.filter(|press| press.touch == e.id && press.menu == menu);
    let owned_contact = state.contact.filter(|contact| contact.touch == e.id && contact.menu == menu);
    let unchanged = |state| TouchOutcome { state, activate: None, cancel_touch: false };
    match e.phase {
        TouchPhase::Started => {
            if state.contact.is_some_and(|contact| contact.touch == e.id) {
                return unchanged(state);
            }
            if state.contact.is_some() || !state.ignored.is_empty() {
                state.press = None;
                if !state.ignored.contains(&e.id) {
                    state.ignored.push(e.id);
                }
                return unchanged(state);
            }
            if e.braking {
                return unchanged(state);
            }
            if let Some(row) = rows.iter().position(|row| row.is_some_and(|row| row.contains(&e.position))) {
                return unchanged(TouchState {
                    press: Some(Press { menu, row, touch: e.id, start: e.position }),
                    contact: Some(Contact { menu, touch: e.id, start: e.position, scrolled: false }),
                    ..state
                });
            }
            if panel.is_some_and(|bounds| bounds.contains(&e.position)) {
                return unchanged(TouchState {
                    press: None,
                    contact: Some(Contact { menu, touch: e.id, start: e.position, scrolled: false }),
                    ..state
                });
            }
            unchanged(state)
        }
        TouchPhase::Moved => {
            let Some(mut contact) = owned_contact else {
                return unchanged(state);
            };
            if (e.position - contact.start).magnitude() > f64::from(f32::from(press_slop())) {
                contact.scrolled = true;
            }
            let press = owned_press.filter(|press| holds(press, rows, e.position));
            unchanged(TouchState { press, contact: Some(contact), ..state })
        }
        TouchPhase::Ended => {
            if let Some(contact) = owned_contact {
                let activate = owned_press
                    .filter(|press| holds(press, rows, e.position))
                    .map(|press| (press.menu, press.row));
                let scrolled = contact.scrolled
                    || (e.position - contact.start).magnitude() > f64::from(f32::from(press_slop()));
                return TouchOutcome {
                    state: TouchState { press: None, contact: None, ..state },
                    activate,
                    cancel_touch: !scrolled,
                };
            }
            state.ignored.retain(|touch| *touch != e.id);
            unchanged(state)
        }
        TouchPhase::Cancelled => {
            state.press = state.press.filter(|press| press.touch != e.id);
            state.contact = state.contact.filter(|contact| contact.touch != e.id);
            state.ignored.retain(|touch| *touch != e.id);
            unchanged(state)
        }
        _ => unchanged(state),
    }
}

/// Mouse and keyboard clicks activate via `on_click`; touch releases activate
/// directly from raw [`gpui::TouchEvent`]s in [`press_listener`], so any
/// synthesized touch click is rejected here.
fn touch_click_allowed(touch: bool) -> bool {
    !touch
}

#[derive(Default)]
pub(super) struct Menus {
    nav: std::collections::HashMap<&'static str, Nav>,
    shown: Vec<(&'static str, Option<fn(&mut Desktop)>)>,
    touch: TouchState,
    /// The window's last input was a touch, as the menus last painted.
    touch_input: bool,
}

/// Menu `id`'s pressed row and its rows' last painted bounds, for the
/// `--test-touch-menu-press` replay.
pub(super) fn touch_probe(menus: &Menus, id: &'static str) -> (Option<usize>, Vec<Option<Bounds<Pixels>>>) {
    let pressed = menus.touch.press.filter(|press| press.menu == id).map(|press| press.row);
    (pressed, menus.nav.get(id).map(|nav| nav.bounds.clone()).unwrap_or_default())
}

/// The shared press, contact and ignored touch, for replay failure messages:
/// they tell a press that never landed from one cleared later.
pub(super) fn touch_debug(menus: &Menus) -> String {
    format!("{:?}", menus.touch)
}

/// Records the visible part of row `index` in menu `id` while it paints:
/// a row scrolled out of the panel cannot be pressed through its edge.
fn row_bounds(id: &'static str, index: usize, menus: Rc<std::cell::RefCell<Menus>>) -> impl IntoElement {
    canvas(
        move |bounds, window, _| {
            let visible = bounds.intersect(&window.content_mask().bounds);
            let mut menus = menus.borrow_mut();
            let rows = &mut menus.nav.entry(id).or_default().bounds;
            if rows.len() <= index {
                rows.resize(index + 1, None);
            }
            let visible = (!visible.is_empty()).then_some(visible);
            rows[index] = visible;
            if menus.touch.press.is_some_and(|press| !keeps_press(&press, id, index, visible)) {
                menus.touch.press = None;
                window.refresh();
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

/// Whether `press` survives row `index` of menu `id` painting at `visible`.
/// A resize or scroll that moves the held row out from under the finger ends
/// the press. One that leaves the row under the finger keeps it.
fn keeps_press(press: &Press, id: &'static str, index: usize, visible: Option<Bounds<Pixels>>) -> bool {
    press.menu != id || press.row != index || visible.is_some_and(|row| row.contains(&press.start))
}

/// Records the visible panel bounds of menu `id` outside its scrolling body so
/// touches on disabled rows, separators and headings are tracked without
/// changing the scroll range.
fn panel_bounds(id: &'static str, menus: Rc<std::cell::RefCell<Menus>>) -> impl IntoElement {
    canvas(
        move |bounds, window, _| {
            let visible = bounds.intersect(&window.content_mask().bounds);
            menus.borrow_mut().nav.entry(id).or_default().panel = (!visible.is_empty()).then_some(visible);
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

/// Feeds raw touches to [`touch_step`] for menu `id`, redrawing when its
/// pressed row changes and activating directly on a clean lift. Scrolling
/// contacts still propagate to the scroll recognizer.
fn press_listener(
    id: &'static str,
    menus: Rc<std::cell::RefCell<Menus>>,
    owner: WeakEntity<Desktop>,
) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            let menus = menus.clone();
            let owner = owner.clone();
            window.on_mouse_event(move |e: &gpui::TouchEvent, phase, window, cx| {
                if phase != gpui::DispatchPhase::Bubble {
                    return;
                }
                let (changed, cancel_touch, activate) = {
                    let mut menus = menus.borrow_mut();
                    // A press or contact in a menu that has since closed was never released here.
                    if let Some(press) = menus.touch.press
                        && !menus.shown.iter().any(|(shown, _)| *shown == press.menu)
                    {
                        menus.touch.press = None;
                    }
                    if let Some(contact) = menus.touch.contact
                        && !menus.shown.iter().any(|(shown, _)| *shown == contact.menu)
                    {
                        menus.touch.contact = None;
                    }
                    let (panel, rows) = menus
                        .nav
                        .get(id)
                        .map(|menu| (menu.panel, menu.bounds.clone()))
                        .unwrap_or_default();
                    // Claim dismissal before mobile synthesizes a page tap.
                    // MouseUp would otherwise raise the focused page's IME.
                    if id == "browser-toolbar-menu" && e.phase == gpui::TouchPhase::Started
                        && menus.touch.contact.is_none()
                        && panel.is_some_and(|bounds| !bounds.contains(&e.position))
                        && let Some((top, Some(close))) = menus.shown.last().copied()
                        && top == id
                    {
                        drop(menus);
                        cx.stop_propagation();
                        let _ = owner.update(cx, |ui, cx| {
                            close(ui);
                            cx.notify();
                        });
                        return;
                    }
                    let previous = menus.touch.press;
                    let outcome = touch_step(std::mem::take(&mut menus.touch), id, panel, &rows, e);
                    let changed = outcome.state.press != previous;
                    menus.touch = outcome.state;
                    let activate = outcome.activate.and_then(|(menu, row)| {
                        menus.nav.get(menu).and_then(|nav| nav.rows.get(row).cloned().flatten())
                    });
                    (changed, outcome.cancel_touch, activate)
                };
                if cancel_touch {
                    window.cancel_touch(e.id);
                    cx.stop_propagation();
                }
                if let Some(activate) = activate {
                    let _ = owner.update(cx, |ui, cx| activate(ui, window, cx));
                    window.refresh();
                } else if changed {
                    let _ = owner.update(cx, |_, cx| cx.notify());
                    window.refresh();
                }
            });
        },
    )
    .absolute()
    .size_0()
}

impl Menus {
    pub(super) fn reopen(&mut self, id: &'static str) {
        if let Some(nav) = self.nav.get_mut(id) {
            nav.selected = None;
            nav.panel = None;
            nav.rows.clear();
            nav.bounds.clear();
            nav.reopened = true;
        }
        self.shown.retain(|(shown, _)| *shown != id);
        if self.touch.press.is_some_and(|press| press.menu == id) {
            self.touch.press = None;
        }
        if self.touch.contact.is_some_and(|contact| contact.menu == id) {
            self.touch.contact = None;
        }
    }

    pub(super) fn begin_frame(&mut self) {
        // A closed popup receives no release events.
        if self.shown.is_empty() { self.touch = TouchState::default(); }
        self.shown.clear();
    }

    // Both keyboard routing and native field coverage run after the popup's
    // layout records its window. Cached panel bounds can outlive the popup.
    fn top_in_window(&self, here: WindowId) -> Option<(&'static str, Option<fn(&mut Desktop)>)> {
        self.shown.iter().rev().find(|(id, _)| self.nav.get(id).and_then(|menu| menu.painted) == Some(here)).copied()
    }

    #[cfg(any(test, target_os = "ios", target_os = "android"))]
    pub(super) fn covers_native_field(&self, here: WindowId) -> bool {
        // Outside taps belong to the dismiss layer even away from the panel.
        self.top_in_window(here).is_some()
    }
}

/// Record `"escape"` in `held` when a fresh `Press` closes a popup so trailing
/// repeats/releases do not cascade into an underlying modal or focused pane.
fn popup_escape_closes(press: bool, held: &mut std::collections::HashSet<String>) -> bool {
    if press {
        held.insert("escape".to_owned());
        true
    } else {
        false
    }
}

/// Whether a popup navigation key may run [`navigate`]: Up/Down repeat while
/// held, whereas Enter/Right activate only on a fresh `Press`.
pub(super) fn popup_nav_allows(key: &str, press: bool, down: bool) -> bool {
    match key {
        "up" | "down" => down,
        "enter" | "right" => press,
        _ => false,
    }
}

/// Record an activating popup key (`"enter"`/`"right"`) in `held` so trailing
/// repeats and release after the popup closes do not leak to the focused pane
/// or a newly opened modal.
pub(super) fn record_popup_activate_key(key: &str, held: &mut std::collections::HashSet<String>) {
    held.insert(key.to_owned());
}

/// TouchMenu._key for the innermost popup `ui` drew in `window`, for menus
/// without their own key routing: Up/Down and Enter/Right as [`navigate`],
/// Escape closes it. Whether the popup took the key.
pub(super) fn popup_key(ui: &mut Desktop, key: &str, press: bool, down: bool, window: &mut Window, cx: &mut Context<Desktop>) -> bool {
    let here = window.window_handle().window_id();
    let open = ui.popup_menus.borrow().top_in_window(here);
    let Some((id, close)) = open else { return false };
    match key {
        "escape" => {
            let Some(close) = close else { return false };
            if popup_escape_closes(press, &mut ui.held) {
                close(ui);
                cx.notify();
            }
            true
        }
        "up" | "down" | "enter" | "right" => {
            if popup_nav_allows(key, press, down) {
                if let NavKey::Activate(activate) = navigate(ui, id, key) {
                    record_popup_activate_key(key, &mut ui.held);
                    activate(ui, window, cx);
                }
                cx.notify();
            }
            true
        }
        // TouchMenu._key: an open popup owns all keyboard input so keys do not
        // leak to the terminal or editor behind it.
        _ => true,
    }
}

/// TouchMenu._key's Up/Down: the next enabled row after `from`, wrapping;
/// `None` when no row is enabled.
fn step(enabled: &[bool], from: Option<usize>, up: bool) -> Option<usize> {
    let count = enabled.len();
    let start = from.unwrap_or(if up { 0 } else { count.wrapping_sub(1) });
    (1..=count)
        .map(|n| if up { (start + count * n - n) % count } else { (start + n) % count })
        .find(|&i| enabled[i])
}

/// What a key did to popup `id` ([`navigate`]).
pub(super) enum NavKey {
    /// Not a navigation key.
    Other,
    /// The highlight moved (or there was nothing to move to).
    Moved,
    /// Enter or Right on a highlighted row: run it.
    Activate(Activate),
}

/// TouchMenu._key for popup `id`: Up/Down move a wrapping highlight that
/// skips disabled rows and scrolls into view; Enter or Right activates it.
pub(super) fn navigate(ui: &Desktop, id: &'static str, key: &str) -> NavKey {
    let mut menus = ui.popup_menus.borrow_mut();
    let Some(menu) = menus.nav.get_mut(id) else { return NavKey::Other };
    match key {
        "up" | "down" => {
            let enabled: Vec<bool> = menu.rows.iter().map(Option::is_some).collect();
            if let Some(next) = step(&enabled, menu.selected, key == "up") {
                menu.selected = Some(next);
                // The panel's first two children are its sizing and touch-press canvases.
                ui.lists.get(id, false).handle().scroll_to_item(next + 2);
            }
            NavKey::Moved
        }
        "enter" | "right" => match menu.selected.and_then(|row| menu.rows.get(row).cloned().flatten()) {
            Some(activate) => NavKey::Activate(activate),
            None => NavKey::Moved,
        },
        _ => NavKey::Other,
    }
}

/// Records the window size for menu `id` and opens it at its first row;
/// redraws when either changes what the menu shows.
fn fit_to_window(id: &'static str, menus: Rc<std::cell::RefCell<Menus>>, list: crate::elastic::ElasticList) -> impl IntoElement {
    canvas(
        move |_, window, cx| {
            let mut opened = false;
            window.use_keyed_state(SharedString::from(format!("{id}-opened")), cx, |_, _| opened = true);
            let mut menus = menus.borrow_mut();
            let menu = menus.nav.entry(id).or_default();
            if opened {
                menu.selected = None;
                menu.panel = None;
                menu.bounds.clear();
                let handle = list.handle();
                handle.set_offset(Point::default());
                handle.set_overscroll(Point::default());
            }
            menu.painted = Some(window.window_handle().window_id());
            // Rows read this as they render. A modality change refreshes the
            // window; repaint once more so hover follows it in that frame.
            let touch_input = window.last_input_was_touch();
            if std::mem::replace(&mut menus.touch_input, touch_input) != touch_input {
                window.refresh();
            }
            if opened && menus.touch.press.is_some_and(|press| press.menu == id) {
                menus.touch.press = None;
            }
            if opened && menus.touch.contact.is_some_and(|contact| contact.menu == id) {
                menus.touch.contact = None;
            }
            let viewport = window.viewport_size();
            let room = size(f32::from(viewport.width), f32::from(viewport.height));
            // A resize alone keeps a held press. The rows check whether it is
            // still under the finger as they repaint (`keeps_press`).
            let previous_room = menus.nav.entry(id).or_default().room.replace(room);
            if previous_room != Some(room) || opened {
                window.refresh();
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_0()
}

/// [`popup`] that runs `close` on a press outside it, for menus without
/// a full-window [`overlay`].
pub(super) fn popup_closing<T: Clone + 'static>(
    ui: &Desktop,
    id: &'static str,
    at: Point<Pixels>,
    items: Vec<Option<Item<T>>>,
    close: Option<fn(&mut Desktop)>,
    cx: &mut Context<Desktop>,
    choose: impl Fn(&mut Desktop, T, &mut Window, &mut Context<Desktop>) + 'static,
) -> AnyElement {
    popup_placed(ui, id, at, items, close, Placement::Pointer, cx, choose)
}

pub(super) enum Placement {
    Pointer,
    Below,
    TextSelection,
}

pub(super) fn popup_placed<T: Clone + 'static>(
    ui: &Desktop,
    id: &'static str,
    at: Point<Pixels>,
    items: Vec<Option<Item<T>>>,
    close: Option<fn(&mut Desktop)>,
    placement: Placement,
    cx: &mut Context<Desktop>,
    choose: impl Fn(&mut Desktop, T, &mut Window, &mut Context<Desktop>) + 'static,
) -> AnyElement {
    let choose = Rc::new(move |ui: &mut Desktop, value, window: &mut Window, cx: &mut Context<Desktop>| {
        choose(ui, value, window, cx);
        cx.notify();
    });
    let selected = ui.popup_menus.borrow().nav.get(id).and_then(|menu| menu.selected);
    let held = ui.popup_menus.borrow().touch.press.filter(|press| press.menu == id).map(|press| press.row);
    let touch_input = ui.popup_menus.borrow().touch_input;
    let mut nav_rows: Vec<Option<Activate>> = Vec::with_capacity(items.len());
    // Within the window's 4 pt snap margin; flicks glide and ends pull (GE-09, GE-12).
    let room = ui.popup_menus.borrow().nav.get(id).and_then(|menu| menu.room);
    let inset = if ui.touch.enabled && ui.touch.strip { touch::KEY_STRIP_HEIGHT } else { 0. };
    let list = ui.lists.get(id, false);
    if ui.popup_menus.borrow_mut().nav.get_mut(id).is_some_and(|nav| std::mem::take(&mut nav.reopened)) {
        let handle = list.handle();
        handle.set_offset(Point::default());
        handle.set_overscroll(Point::default());
    }
    let touch = cfg!(any(target_os = "ios", target_os = "android"));
    let titles = touch && items.iter().flatten().any(|item| item.wrap);
    // TouchMenu draws every touch menu and desktop menus with a red item.
    let touch_menu = touch || items.iter().flatten().any(|item| item.danger);
    let (row_height, icon_size, separator_height, text_size) = metrics(touch, touch_menu);
    let pill = matches!(placement, Placement::TextSelection) && ui.touch.enabled;
    let above = if matches!(placement, Placement::Below) { f32::from(at.y) } else { 0. };
    let available = room.map(|room| (room.height - inset - above - 8.).max(ROW));
    let separators = items.iter().filter(|item| item.is_none()).count();
    let headings = items.iter().flatten().filter(|item| item.heading).count();
    let scroll = !pill && needs_scroll(
        items.len() - separators - headings, headings, separators, metrics(touch, touch_menu), titles, available,
    );
    let base = panel(div().id(id).flex());
    let mut panel = if pill {
        base.flex_row().items_center().p(px(0.)).px(px(4.)).rounded_full().bg(rgba(0x12171f9e))
    } else {
        base.flex_col().when(scroll, |panel| panel.overflow_y_scroll().elastic_y(&list))
    }
        .when_some(available, |panel, height| panel.max_h(px(height)))
        .when(touch && !pill, |panel| {
            let limit = touch_width_limit(room.map_or(TOUCH_MAX_WIDTH / TOUCH_TITLE_FRACTION, |room| room.width), titles);
            // As wide as the widest row up to the limit; title rows wrap there.
            panel.min_w(px(TOUCH_MIN_WIDTH.min(limit))).max_w(px(limit))
        })
        .child(fit_to_window(id, ui.popup_menus.clone(), list.clone()))
        .child(press_listener(id, ui.popup_menus.clone(), cx.weak_entity()))
        .occlude()
        .when_some(close, |panel, close| panel.on_mouse_down_out(cx.listener(move |ui, _, _, cx| {
            close(ui);
            cx.notify();
        })));
    for item in items {
        let Some(item) = item else {
            nav_rows.push(None);
            panel = panel.child(separator_of(separator_height));
            continue;
        };
        if item.heading {
            nav_rows.push(None);
            panel = panel.child(heading_row(item.label, HEADING_HEIGHT));
            continue;
        }
        let mut item = item;
        let buttons = std::mem::take(&mut item.buttons);
        let grouped = !buttons.is_empty();
        let mut group = if grouped {
            Some(div().flex().flex_none().items_center().px(px(6.)).gap(px(2.))
                .text_color(rgb(INK))
                .child(div().min_w_0().truncate().mr_auto().pr(px(8.)).child(item.label.clone())))
        } else {
            None
        };
        for item in (!grouped).then_some(item).into_iter().chain(buttons) {
            let index = nav_rows.len();
            let color = if item.danger { rgb(DANGER) } else { rgb(INK) };
            let fg: Hsla = if item.disabled { disabled() } else { color.into() };
            let icon = item.icon.map(|icon| {
                let image = match icon {
                    Icon::Asset(path) => svg().path(path),
                    Icon::Svg(source) => svg().path(SharedString::from(source)),
                };
                image.size(px(icon_size)).flex_none().text_color(fg).into_any_element()
            });
            // UIAccent's PopupMenu radio and check icons: #9aa9b9 outlines, accent when chosen.
            let radio = item.radio.map(|checked| {
                div().flex_none().when(item.disabled, |d| d.opacity(0.35)).child(crate::rename::chrome::radio(checked))
            });
            let check = item.check.map(|checked| {
                div().flex_none().when(item.disabled, |d| d.opacity(0.35)).child(crate::rename::chrome::check(checked))
            });
            let choose = choose.clone();
            let value = item.value.clone();
            nav_rows.push((!item.disabled).then(|| {
                let (choose, value) = (choose.clone(), value.clone());
                Rc::new(move |ui: &mut Desktop, window: &mut Window, cx: &mut Context<Desktop>| choose(ui, value.clone(), window, cx)) as Activate
            }));
            let tooltip = item.shortcut.as_ref().map(|key| format!("{} ({key})", item.label));
            let name = item.label.clone();
            let shortcut = item.shortcut.map(|key| {
                div().ml_auto().pl(px(8.)).flex_none().text_size(px(12.)).opacity(0.5).child(key)
            });
            let wraps = touch && item.wrap;
            let label = if wraps {
                // TouchMenu's SubtabNumber: the number shares the title's first
                // line, and the title wraps beside it.
                let (number, title) = match item.label.split_once("\u{a0}\u{a0}") {
                    Some((number, title)) => (Some(number.to_owned()), title.trim().to_owned()),
                    None => (None, item.label),
                };
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_start()
                    .gap(px(6.))
                    .children(number.map(|number| div().flex_none().child(number)))
                    .child(div().flex_1().min_w_0().whitespace_normal().child(title))
                    .into_any_element()
            } else {
                div().min_w_0().truncate().child(item.label).into_any_element()
            };
            if pill && index > 0 {
                panel = panel.child(div().w(px(1.)).h(px(18.)).bg(gpui::white().opacity(0.14)));
            }
            let button = div()
                    .id((id, index))
                    .role(Role::MenuItem)
                    .aria_label(name)
                    .when(grouped, |row| row.min_w(px(if touch { 42. } else { 34. })).justify_center().rounded_full())
                    .when(!wraps, |row| row.flex_none().h(px(row_height)).whitespace_nowrap())
                    .when(wraps, |row| row.flex_none().min_h(px(row_height)).py(px(6.)))
                    .when_some(text_size, |row, size| row.text_size(px(size)))
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .rounded(px(6.))
                    .when(pill, |row| row.h(px(40.)).min_w(px(52.)).px(px(12.)).justify_center().rounded_full().text_size(px(14.)))
                    .text_color(fg)
                    .children(radio)
                    .children(check)
                    .children(icon)
                    .child(label)
                    .children(shortcut)
                    .when_some(tooltip, |row, tooltip| row.tooltip(crate::browser::hint(tooltip)))
                    .when_some(row_background(item.disabled, held == Some(index), selected == Some(index)), |row, bg| row.bg(bg))
                    .when(!item.disabled, |row| {
                        row.relative()
                            .child(row_bounds(id, index, ui.popup_menus.clone()))
                            .cursor_pointer()
                            .when(row_hover_enabled(item.disabled, held == Some(index), touch_input), |row| row.hover(|s| s.bg(hover())))
                            .on_click(cx.listener(move |ui, _, window, cx| {
                                if touch_click_allowed(window.last_input_was_touch()) {
                                    choose(ui, value.clone(), window, cx);
                                }
                            }))
                    });
            if let Some(row) = group.take() {
                group = Some(row.child(button));
            } else {
                panel = panel.child(button);
            }
        }
        if let Some(row) = group {
            panel = panel.child(row);
        }
    }
    let panel = panel.when(scroll, |panel| panel.child(crate::elastic::bar(list)));
    let mut menus = ui.popup_menus.borrow_mut();
    let nav = menus.nav.entry(id).or_default();
    // Enabled rows record their bounds again as they paint. Separators,
    // headings and disabled rows never do, so they lose any old bounds now.
    nav.bounds.resize(nav_rows.len(), None);
    for (bounds, row) in nav.bounds.iter_mut().zip(&nav_rows) {
        if row.is_none() {
            *bounds = None;
        }
    }
    nav.rows = nav_rows;
    menus.shown.push((id, close));
    deferred(
        anchored()
            .position(at)
            .snap_to_window_with_margin(Edges { top: px(4.), right: px(4.), bottom: px(4. + inset), left: px(4.) })
            .child(
                div()
                    .relative()
                    .child(panel.with_animation(id, if touch_menu {
                        Animation::new(TOUCH_FADE)
                    } else {
                        Animation::new(std::time::Duration::from_millis(180)).with_easing(|t| 1. - (1. - t).powi(3))
                    }, |panel, t| panel.opacity(t)))
                    .child(panel_bounds(id, ui.popup_menus.clone())),
            ),
    )
    .with_priority(3)
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{metrics, step, touch_width_limit};

    /// r70 F1: every deferred popup in this frontend stays under Close.
    #[test]
    fn the_close_dialogs_draw_above_every_deferred_popup() {
        let mut dirs = vec![std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
        let mut highest = None;
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    dirs.push(path);
                } else if path.extension() == Some("rs".as_ref()) {
                    let text = std::fs::read_to_string(&path).unwrap();
                    for (at, call) in text.match_indices("with_priority(") {
                        let digits: String = text[at + call.len()..].chars().take_while(char::is_ascii_digit).collect();
                        if let Ok(priority) = digits.parse::<usize>() {
                            assert!(priority < super::MODAL_LAYER, "{} draws a popup at {priority}", path.display());
                            highest = highest.max(Some(priority));
                        }
                    }
                }
            }
        }
        assert_eq!(highest, Some(super::MODAL_LAYER - 1), "MODAL_LAYER sits just above the highest popup");
    }

    #[test]
    fn a_popup_covers_native_fields_only_in_its_own_window_and_frame() {
        let mut menus = super::Menus::default();
        let here = super::WindowId::from(1);
        let other = super::WindowId::from(2);
        menus.shown.push(("main", Some(|_| {})));
        assert!(!menus.covers_native_field(here));
        menus.nav.entry("main").or_default().painted = Some(here);
        assert!(menus.covers_native_field(here));
        assert!(!menus.covers_native_field(other));
        menus.shown.push(("nested", None));
        menus.nav.entry("nested").or_default().painted = Some(other);
        assert!(menus.covers_native_field(here));
        assert!(menus.covers_native_field(other));
        menus.reopen("nested");
        assert!(!menus.covers_native_field(other));
        menus.begin_frame();
        assert!(!menus.covers_native_field(here));
    }

    #[test]
    fn info_fits_without_a_scroll_track_and_long_or_wrapped_menus_can_scroll() {
        for touch in [false, true] {
            let m = metrics(touch, touch);
            assert!(!super::needs_scroll(1, 0, 0, m, false, None));
            assert!(!super::needs_scroll(1, 0, 0, m, false, Some(18. + m.0)));
            assert!(super::needs_scroll(1, 0, 0, m, false, Some(17. + m.0)));
            assert!(super::needs_scroll(2, 0, 1, m, false, Some(18. + 2. * m.0)));
            assert!(super::needs_scroll(1, 0, 0, m, true, Some(80.)));
            // Heading divider adds HEADING_HEIGHT rather than a full tappable row.
            assert!(!super::needs_scroll(1, 1, 0, m, false, Some(18. + m.0 + super::HEADING_HEIGHT)));
            assert!(super::needs_scroll(1, 1, 0, m, false, Some(17. + m.0 + super::HEADING_HEIGHT)));
        }
    }

    #[test]
    fn heading_item_is_disabled_and_non_interactive() {
        let heading = super::Item::heading("Panels".into(), ());
        assert!(heading.is_heading());
        assert!(heading.is_disabled());
        assert_eq!(heading.label_text(), "Panels");
        let regular = super::Item::new("Agents Panel".into(), ());
        assert!(!regular.is_heading());
        assert!(!regular.is_disabled());
    }

    #[test]
    fn arrows_wrap_and_skip_disabled_rows() {
        let enabled = [true, false, true, true];
        assert_eq!(step(&enabled, None, false), Some(0));
        assert_eq!(step(&enabled, None, true), Some(3));
        assert_eq!(step(&enabled, Some(0), false), Some(2));
        assert_eq!(step(&enabled, Some(2), true), Some(0));
        assert_eq!(step(&enabled, Some(3), false), Some(0));
        assert_eq!(step(&enabled, Some(0), true), Some(3));
        assert_eq!(step(&[false, false], None, false), None);
        assert_eq!(step(&[], None, true), None);
    }

    #[test]
    fn touch_menus_and_red_desktop_menus_take_touch_menu_metrics() {
        assert_eq!(metrics(true, false), (40., 20., 9., None));
        assert_eq!(metrics(true, true), (40., 20., 9., None));
        assert_eq!(metrics(false, true), (28., 20., 9., Some(14.)));
        assert_eq!(metrics(false, false), (44., 16., 11., None));
    }

    /// Mirrors `mobile_menu_smoke.gd` L154-157: popup panels use 10 pt rounded
    /// corners, a 1 px white 14% border, and 0.96 settled background opacity.
    #[test]
    fn popup_panel_uses_rounded_bordered_chrome_and_settled_opacity() {
        use gpui::{BoxShadow, Fill, Hsla, Rgba, Styled, div, point, px, rgb};
        let mut actual = super::panel(div());
        let bg = Hsla::from(Rgba { r: 0.055, g: 0.055, b: 0.065, a: 0.96 });
        assert_eq!(actual.style().background, Some(Fill::from(bg)));
        let mut expected = div()
            .p(px(8.))
            .rounded(px(10.))
            .border_1()
            .border_color(gpui::white().opacity(0.14))
            .bg(bg)
            .shadow(vec![BoxShadow {
                color: gpui::black().opacity(0.25),
                offset: point(px(0.), px(3.)),
                blur_radius: px(10.),
                spread_radius: px(0.),
                inset: false,
            }])
            .text_size(px(16.))
            .text_color(rgb(super::INK));
        assert_eq!(actual.style(), expected.style());
        assert_eq!(super::TOUCH_FADE, std::time::Duration::from_millis(120));
    }

    #[test]
    fn title_menus_widen_to_seventy_percent() {
        // TouchMenu._fit: 320 pt without titles, 70% of the window with them.
        assert_eq!(touch_width_limit(400., false), 320.);
        assert_eq!(touch_width_limit(1000., true), 700.);
        // Always inside the 8 pt margins.
        assert_eq!(touch_width_limit(300., false), 284.);
        assert_eq!(touch_width_limit(400., true), 280.);
        assert_eq!(touch_width_limit(20., true), 4.);
    }

    #[test]
    fn split_icons_point_toward_the_new_pane_side_with_matching_dividers() {
        let mut seen = std::collections::BTreeSet::new();
        for dir in ["left", "right", "up", "down"] {
            let svg = super::split_icon(dir);
            assert!(svg.starts_with("<svg"), "{dir} must produce inline SVG");
            assert!(seen.insert(svg.clone()), "{dir} split icon must be distinct");
            if matches!(dir, "left" | "right") {
                assert!(svg.contains("M12 3v18"), "{dir} uses vertical divider");
            } else {
                assert!(svg.contains("M3 12h18"), "{dir} uses horizontal divider");
            }
            let tree = resvg::usvg::Tree::from_str(&svg, &Default::default())
                .unwrap_or_else(|e| panic!("split_icon({dir}) invalid SVG: {e}"));
            let mut pixmap = resvg::tiny_skia::Pixmap::new(24, 24).expect("24x24 pixmap");
            resvg::render(&tree, resvg::tiny_skia::Transform::identity(), &mut pixmap.as_mut());
            let (mut left, mut right, mut top, mut bottom) = (0usize, 0usize, 0usize, 0usize);
            for (idx, pixel) in pixmap.pixels().iter().enumerate() {
                if pixel.alpha() == 0 {
                    continue;
                }
                let x = idx % 24;
                let y = idx / 24;
                if x < 12 { left += 1; } else { right += 1; }
                if y < 12 { top += 1; } else { bottom += 1; }
            }
            match dir {
                "left" => {
                    assert!(left > right, "left arrow ink must sit on left half ({left} vs {right})");
                    assert!(top.abs_diff(bottom) <= 2, "left icon stays vertically symmetric ({top} vs {bottom})");
                }
                "right" => {
                    assert!(right > left, "right arrow ink must sit on right half ({right} vs {left})");
                    assert!(top.abs_diff(bottom) <= 2, "right icon stays vertically symmetric ({top} vs {bottom})");
                }
                "up" => {
                    assert!(top > bottom, "up arrow ink must sit on top half ({top} vs {bottom})");
                    assert!(left.abs_diff(right) <= 2, "up icon stays horizontally symmetric ({left} vs {right})");
                }
                "down" => {
                    assert!(bottom > top, "down arrow ink must sit on bottom half ({bottom} vs {top})");
                    assert!(left.abs_diff(right) <= 2, "down icon stays horizontally symmetric ({left} vs {right})");
                }
                _ => unreachable!(),
            }
        }
    }

    #[test]
    fn check_item_retains_checkbox_label_and_prefix_shortcut_hint() {
        let item = super::Item::new("Agents Panel".into(), ())
            .check(true)
            .shortcut(Some("Ctrl+A, /".into()));
        assert_eq!(item.label, "Agents Panel");
        assert_eq!(item.check, Some(true));
        assert_eq!(item.radio, None);
        assert_eq!(item.shortcut.as_deref(), Some("Ctrl+A, /"));
        assert!(!item.danger);
        assert!(!item.disabled);

        let close = super::Item::new("Close pane".into(), ())
            .icon(super::Icon::Asset("trash-2.svg"))
            .danger()
            .shortcut(Some("Ctrl+Shift+W".into()));
        assert!(close.danger);
        assert!(matches!(close.icon, Some(super::Icon::Asset("trash-2.svg"))));
        assert_eq!(close.shortcut.as_deref(), Some("Ctrl+Shift+W"));
        assert_eq!(close.check, None);
    }

    mod touch {
        use super::super::{
            TouchOutcome, TouchState, hover, keeps_press, pressed, row_background, row_hover_enabled,
            touch_click_allowed, touch_step,
        };
        use gpui::{Bounds, Pixels, TouchEvent, TouchId, TouchPhase, point, px, size};

        const MENU: &str = "menu";
        const SUBMENU: &str = "submenu";

        /// Three 44 pt rows from y = 0; the middle one is disabled.
        fn rows() -> Vec<Option<Bounds<Pixels>>> {
            let row = |top: f32| Some(Bounds::new(point(px(0.), px(top)), size(px(200.), px(44.))));
            vec![row(0.), None, row(88.)]
        }

        fn panel() -> Option<Bounds<Pixels>> {
            Some(Bounds::new(point(px(0.), px(0.)), size(px(200.), px(132.))))
        }

        fn touch(id: u64, phase: TouchPhase, x: f32, y: f32) -> TouchEvent {
            TouchEvent { id: TouchId(id), phase, position: point(px(x), px(y)), ..Default::default() }
        }

        fn run(events: &[TouchEvent]) -> TouchOutcome {
            let rows = rows();
            let panel = panel();
            let mut last = TouchOutcome { state: TouchState::default(), activate: None, cancel_touch: false };
            for e in events {
                last = touch_step(last.state, MENU, panel, &rows, e);
            }
            last
        }

        #[test]
        fn a_held_row_is_pressed_until_release_and_activates_directly_once() {
            let held = run(&[touch(1, TouchPhase::Started, 20., 20.)]);
            assert_eq!(held.state.press.map(|p| (p.menu, p.row)), Some((MENU, 0)));
            assert_eq!(held.activate, None);
            assert!(!held.cancel_touch);

            let moved = run(&[touch(1, TouchPhase::Started, 20., 20.), touch(1, TouchPhase::Moved, 24., 22.)]);
            assert!(moved.state.press.is_some(), "jitter inside the slop keeps the press");
            assert_eq!(moved.activate, None);

            let released = run(&[touch(1, TouchPhase::Started, 20., 20.), touch(1, TouchPhase::Ended, 22., 21.)]);
            assert_eq!(released.state.press, None);
            assert_eq!(released.state.contact, None);
            assert_eq!(released.activate, Some((MENU, 0)));
            assert!(released.cancel_touch, "clean touch release cancels synthesized tap/right-click");

            // Touch clicks are never dispatched via synthesized on_click; mouse/keyboard clicks are.
            assert!(!touch_click_allowed(true));
            assert!(touch_click_allowed(false));
        }

        #[test]
        fn held_row_background_beats_hover_and_disabled_rows_take_no_background() {
            assert_eq!(row_background(false, true, false), Some(pressed()));
            assert_eq!(row_background(false, true, true), Some(pressed()));
            assert_eq!(row_background(false, false, true), Some(hover()));
            assert_eq!(row_background(false, false, false), None);
            assert_eq!(row_background(true, true, true), None);
            assert_eq!(row_background(true, false, true), None);
            assert!(!row_hover_enabled(false, true, false), "hover must not overwrite a held touch press");
            assert!(row_hover_enabled(false, false, false));
            assert!(!row_hover_enabled(true, false, false));
            assert!(!row_hover_enabled(true, true, false));
        }

        /// ID644: after a touch, GPUI's pointer stays where the finger
        /// landed. A scroll that ends the press, a lift off the row, or a
        /// submenu opening under the finger must not leave that row lit:
        /// only a held row shows feedback on touch.
        #[test]
        fn touch_input_shows_only_the_pressed_row() {
            let rows = rows();
            let started = touch_step(TouchState::default(), MENU, panel(), &rows, &touch(1, TouchPhase::Started, 20., 10.));
            let held = started.state.press.map(|press| press.row);
            assert_eq!(held, Some(0));
            let feedback = |state: &TouchState, row: usize| {
                let held = state.press.map(|press| press.row) == Some(row);
                (row_background(false, held, false), row_hover_enabled(false, held, true))
            };
            assert_eq!(feedback(&started.state, 0), (Some(pressed()), false));
            assert_eq!(feedback(&started.state, 1), (None, false));

            // Dragging past the slop scrolls: the press ends and no row lights.
            let scrolled = touch_step(started.state, MENU, panel(), &rows, &touch(1, TouchPhase::Moved, 20., 70.));
            assert_eq!(scrolled.state.press, None);
            for row in 0..rows.len() {
                assert_eq!(feedback(&scrolled.state, row), (None, false), "row {row} after a scroll");
            }
            let lifted = touch_step(scrolled.state, MENU, panel(), &rows, &touch(1, TouchPhase::Ended, 20., 70.));
            for row in 0..rows.len() {
                assert_eq!(feedback(&lifted.state, row), (None, false), "row {row} after the lift");
            }
            // A mouse or trackpad pointer still hovers.
            assert!(row_hover_enabled(false, false, false));
        }

        #[test]
        fn a_tap_released_just_past_a_row_edge_activates_nothing_and_cancels_synthesized_tap() {
            let rows = vec![
                Some(Bounds::new(point(px(0.), px(0.)), size(px(200.), px(44.)))),
                Some(Bounds::new(point(px(0.), px(44.)), size(px(200.), px(44.)))),
            ];
            let panel = Some(Bounds::new(point(px(0.), px(0.)), size(px(200.), px(88.))));
            let started = touch_step(TouchState::default(), MENU, panel, &rows, &touch(1, TouchPhase::Started, 20., 41.));
            let ended = touch_step(started.state.clone(), MENU, panel, &rows, &touch(1, TouchPhase::Ended, 20., 46.));
            assert_eq!(ended.state.press, None);
            assert_eq!(ended.activate, None);
            assert!(ended.cancel_touch, "prevent Android/GPUI recognizer from firing tap on either row");

            // Android synthesizes Moved at the release point immediately before Ended.
            let moved = touch_step(started.state, MENU, panel, &rows, &touch(1, TouchPhase::Moved, 20., 46.));
            assert_eq!(moved.state.press, None);
            let ended_after_move = touch_step(moved.state, MENU, panel, &rows, &touch(1, TouchPhase::Ended, 20., 46.));
            assert_eq!(ended_after_move.activate, None);
            assert!(ended_after_move.cancel_touch);
        }

        #[test]
        fn no_menu_row_activates_until_all_overlapping_contacts_lift() {
            use TouchPhase::{Cancelled, Ended, Started};
            for sequence in [
                [(0, Started), (1, Started), (0, Ended), (2, Started), (2, Ended), (1, Ended)],
                [(0, Started), (1, Started), (2, Started), (0, Cancelled), (2, Ended), (1, Cancelled)],
            ] {
                let mut state = TouchState::default();
                for (step, (id, phase)) in sequence.into_iter().enumerate() {
                    let result = touch_step(state, MENU, panel(), &rows(), &touch(id, phase, 20., 20.));
                    assert_eq!(result.activate, None);
                    state = result.state;
                    assert_eq!(state.press.is_some(), step == 0);
                }
                assert_eq!(state, TouchState::default());
                let down = touch_step(state, MENU, panel(), &rows(), &touch(1, Started, 20., 20.));
                assert_eq!(touch_step(down.state, MENU, panel(), &rows(), &touch(1, Ended, 20., 20.)).activate, Some((MENU, 0)));
            }
        }

        #[test]
        fn drag_off_scroll_cancel_disabled_and_extra_fingers_clear_without_selecting() {
            let started = touch(1, TouchPhase::Started, 20., 20.);
            // Dragging off the row, then back onto it, never re-arms it.
            let off = run(&[
                started.clone(),
                touch(1, TouchPhase::Moved, 20., 60.),
                touch(1, TouchPhase::Moved, 20., 20.),
                touch(1, TouchPhase::Ended, 20., 20.),
            ]);
            assert_eq!((off.state.press, off.activate), (None, None));
            assert!(!off.cancel_touch, "scrolled gesture finishes with the scroll recognizer");

            // A scroll passes the slop while staying on the row.
            let scrolled = run(&[started.clone(), touch(1, TouchPhase::Moved, 20., 35.)]);
            assert_eq!(scrolled.state.press, None);
            let scrolled_end = run(&[
                started.clone(),
                touch(1, TouchPhase::Moved, 20., 35.),
                touch(1, TouchPhase::Ended, 20., 35.),
            ]);
            assert_eq!(scrolled_end.activate, None);
            assert!(!scrolled_end.cancel_touch, "scroll release preserves momentum");

            // The system takes the touch.
            let cancelled = run(&[started.clone(), touch(1, TouchPhase::Cancelled, 20., 20.)]);
            assert_eq!((cancelled.state.press, cancelled.state.contact, cancelled.activate), (None, None, None));

            // A second finger clears the press, and neither finger claims a row.
            let two = run(&[started.clone(), touch(2, TouchPhase::Started, 20., 100.)]);
            assert_eq!(two.state.press, None);
            let lifted = run(&[
                started.clone(),
                touch(2, TouchPhase::Started, 20., 100.),
                touch(2, TouchPhase::Ended, 20., 100.),
                touch(1, TouchPhase::Ended, 20., 20.),
            ]);
            assert_eq!(lifted.activate, None);
            assert!(lifted.cancel_touch);

            // Disabled rows never press, cancel non-scrolling taps, and block a second finger.
            let on_disabled = run(&[touch(1, TouchPhase::Started, 20., 60.)]);
            assert_eq!(on_disabled.state.press, None);
            assert!(on_disabled.state.contact.is_some());
            let disabled_second = run(&[
                touch(1, TouchPhase::Started, 20., 60.),
                touch(2, TouchPhase::Started, 20., 20.),
            ]);
            assert_eq!(disabled_second.state.press, None);
            let disabled_tap = run(&[
                touch(1, TouchPhase::Started, 20., 60.),
                touch(1, TouchPhase::Ended, 20., 60.),
            ]);
            assert_eq!(disabled_tap.activate, None);
            assert!(disabled_tap.cancel_touch);

            // A touch outside the panel is untouched so the overlay backdrop can dismiss.
            let outside = run(&[
                touch(1, TouchPhase::Started, 250., 20.),
                touch(1, TouchPhase::Ended, 250., 20.),
            ]);
            assert_eq!((outside.state.press, outside.state.contact, outside.activate), (None, None, None));
            assert!(!outside.cancel_touch);

            // A finger braking a fling never presses.
            let braking = TouchEvent { braking: true, ..started };
            assert_eq!(run(&[braking]).state.press, None);
        }

        #[test]
        fn the_topmost_menu_owns_a_press_and_a_fresh_tap_selects_again() {
            let rows = rows();
            let panel = panel();
            // A submenu over its parent sees the touch first and claims it.
            let down = touch(1, TouchPhase::Started, 20., 20.);
            let s1 = touch_step(TouchState::default(), SUBMENU, panel, &rows, &down);
            let s2 = touch_step(s1.state, MENU, panel, &rows, &down);
            assert_eq!(s2.state.press.map(|p| p.menu), Some(SUBMENU));

            // The parent's view of the release leaves the submenu's press alone.
            let up = touch(1, TouchPhase::Ended, 20., 20.);
            let s3 = touch_step(s2.state, MENU, panel, &rows, &up);
            assert!(s3.state.press.is_some());
            assert_eq!(s3.activate, None);
            assert!(!s3.cancel_touch);
            let s4 = touch_step(s3.state, SUBMENU, panel, &rows, &up);
            assert_eq!(s4.activate, Some((SUBMENU, 0)));
            assert!(s4.cancel_touch);

            // A new tap after a cancelled one still selects exactly once.
            let again = run(&[
                touch(1, TouchPhase::Started, 20., 20.),
                touch(1, TouchPhase::Cancelled, 20., 20.),
                touch(2, TouchPhase::Started, 20., 100.),
                touch(2, TouchPhase::Ended, 20., 100.),
            ]);
            assert_eq!(again.activate, Some((MENU, 2)));
            assert!(again.cancel_touch);
        }

        #[test]
        fn a_held_press_survives_repaints_and_resizes_while_its_row_stays_under_the_finger() {
            let press = run(&[touch(1, TouchPhase::Started, 20., 20.)]).state.press.unwrap();
            let row = |top: f32, width: f32| Some(Bounds::new(point(px(0.), px(top)), size(px(width), px(44.))));
            // Repainting in place, or a resize that leaves the row under the
            // finger (the Mac replay's held row), keeps the press.
            assert!(keeps_press(&press, MENU, 0, row(0., 200.)));
            assert!(keeps_press(&press, MENU, 0, row(-10., 120.)));
            // Other rows and other menus never end it.
            assert!(keeps_press(&press, MENU, 2, None));
            assert!(keeps_press(&press, SUBMENU, 0, None));
            // The row moved out from under the finger, or scrolled out of view.
            assert!(!keeps_press(&press, MENU, 0, row(34., 200.)));
            assert!(!keeps_press(&press, MENU, 0, None));
        }

        #[test]
        fn releasing_after_rows_shift_under_a_held_finger_activates_nothing() {
            let rows_before = rows();
            let panel = panel();
            let started = touch_step(
                TouchState::default(),
                MENU,
                panel,
                &rows_before,
                &touch(1, TouchPhase::Started, 20., 20.),
            );
            assert_eq!(started.state.press.map(|p| p.row), Some(0));
            // Simulate window resize shifting rows down by 34 pt while the finger stays at y = 20.
            let rows_after: Vec<Option<Bounds<Pixels>>> = rows_before
                .iter()
                .map(|r| r.map(|b| Bounds::new(point(b.origin.x, b.origin.y + px(34.)), b.size)))
                .collect();
            let ended = touch_step(
                started.state,
                MENU,
                panel,
                &rows_after,
                &touch(1, TouchPhase::Ended, 20., 20.),
            );
            assert_eq!(ended.state.press, None);
            assert_eq!(ended.activate, None);
            assert!(ended.cancel_touch);
        }

        #[test]
        fn closing_a_submenu_mid_press_never_selects_the_parent_underneath() {
            let mut menus = super::super::Menus::default();
            menus.shown.extend([(MENU, None), (SUBMENU, None)]);
            let down = touch(1, TouchPhase::Started, 20., 20.);
            menus.touch = touch_step(TouchState::default(), SUBMENU, panel(), &rows(), &down).state;
            assert_eq!(menus.touch.press.map(|p| p.menu), Some(SUBMENU));
            menus.reopen(SUBMENU);
            assert_eq!(menus.shown.iter().map(|item| item.0).collect::<Vec<_>>(), [MENU]);
            let up = touch(1, TouchPhase::Ended, 20., 20.);
            let ended = touch_step(menus.touch, MENU, panel(), &rows(), &up);
            assert_eq!(ended.activate, None);
            let down = touch(2, TouchPhase::Started, 20., 20.);
            let fresh = touch_step(ended.state, MENU, panel(), &rows(), &down);
            let up = touch(2, TouchPhase::Ended, 20., 20.);
            assert_eq!(touch_step(fresh.state, MENU, panel(), &rows(), &up).activate, Some((MENU, 0)));
        }

        #[test]
        fn reopen_preserves_window_room_and_clears_bounds_and_press() {
            let mut menus = super::super::Menus::default();
            let nav = menus.nav.entry(MENU).or_default();
            nav.room = Some(size(1280., 1106.));
            nav.bounds = rows();
            nav.panel = panel();
            menus.touch = touch_step(
                TouchState::default(),
                MENU,
                panel(),
                &rows(),
                &touch(1, TouchPhase::Started, 20., 20.),
            )
            .state;
            assert!(menus.touch.press.is_some());

            menus.reopen(MENU);
            let nav = menus.nav.get(MENU).expect("reopen keeps nav entry with room");
            assert_eq!(nav.room, Some(size(1280., 1106.)));
            assert!(nav.reopened);
            assert!(nav.bounds.is_empty());
            assert_eq!(nav.panel, None);
            assert_eq!(menus.touch.press, None);
            assert_eq!(menus.touch.contact, None);
        }
    }
}

#[cfg(test)]
mod descender_tests {
    use super::{HEADING_HEIGHT, metrics};
    use gpui::{TextStyle, px};

    /// Every single-line menu label clips to its own line box (`truncate`).
    /// GPUI centres the font's ascent and descent in that box, so j, g and y
    /// must fit inside it at each menu text size, and the box inside its row.
    #[test]
    fn menu_line_boxes_hold_descenders() {
        let font = include_bytes!("../fonts/GodotOpenSansSemiBold.ttf");
        let face = ttf_parser::Face::parse(font, 0).unwrap();
        let em = f32::from(face.units_per_em());
        // Rows (touch 16 pt, red desktop 14 pt, desktop 16 pt), the heading's
        // 13 pt caption and the 12 pt shortcut hint.
        let mut boxes: Vec<(f32, f32)> = [true, false]
            .into_iter()
            .flat_map(|touch| [(touch, touch), (touch, !touch)])
            .map(|(touch, danger)| {
                let (row, _, _, text) = metrics(touch, danger);
                (text.unwrap_or(16.), row)
            })
            .collect();
        boxes.extend([(13., HEADING_HEIGHT), (12., metrics(true, false).0)]);
        for (size, row) in boxes {
            // The labels inherit GPUI's default line height; none sets its own.
            let style = TextStyle { font_size: px(size).into(), ..TextStyle::default() };
            let line = f32::from(style.line_height_in_pixels(px(16.)));
            assert!(line <= row, "{size} pt line box {line} exceeds its {row} pt row");
            let scale = size / em;
            let baseline = (line + scale * (f32::from(face.ascender()) + f32::from(face.descender()))) / 2.;
            for ch in ['j', 'g', 'y', 'p', 'q', 'Å'] {
                let bounds = face.glyph_bounding_box(face.glyph_index(ch).unwrap()).unwrap();
                assert!(baseline - scale * f32::from(bounds.y_min) <= line, "{ch} clips below at {size} pt");
                assert!(baseline - scale * f32::from(bounds.y_max) >= 0., "{ch} clips above at {size} pt");
            }
        }
    }

    /// A fallback font (Korean) joins the line: GPUI centres the tallest
    /// ascent plus the deepest descent. Fonts measured for this test:
    /// Open Sans 1.362 em, Apple SD Gothic Neo 1.200 em, NanumGothic 1.000 em,
    /// Noto Color Emoji 1.172 em. Each leaves room inside the line box.
    #[test]
    fn menu_line_boxes_leave_room_for_taller_fallback_fonts() {
        for size in [12., 13., 14., 16.] {
            let style = TextStyle { font_size: px(size).into(), ..TextStyle::default() };
            let line = f32::from(style.line_height_in_pixels(px(16.)));
            // Open Sans's own extent plus Apple SD Gothic Neo's deeper 0.300 em descent.
            let mixed = size * (2189. / 2048. + 0.300);
            assert!(mixed <= line, "{size} pt mixed Latin and Korean ({mixed}) overflows {line}");
        }
    }

    #[test]
    fn popup_escape_close_tracks_held_key_to_block_repeat_cascade() {
        use graffitty_client_core::input::KeyAction;
        use std::collections::HashSet;

        let mut held = HashSet::new();
        assert!(!super::popup_escape_closes(false, &mut held));
        assert!(held.is_empty());

        assert!(super::popup_escape_closes(true, &mut held));
        assert!(held.contains("escape"));
        assert!(!crate::palette::modal_handles_key(&held, "escape", KeyAction::Repeat));
        assert!(!crate::palette::modal_handles_key(&held, "escape", KeyAction::Release));
    }

    #[test]
    fn popup_nav_blocks_enter_and_right_repeats_and_tracks_held_key() {
        use graffitty_client_core::input::KeyAction;
        use std::collections::HashSet;

        for key in ["up", "down"] {
            assert!(super::popup_nav_allows(key, true, true));
            assert!(super::popup_nav_allows(key, false, true));
            assert!(!super::popup_nav_allows(key, false, false));
        }
        for key in ["enter", "right"] {
            assert!(super::popup_nav_allows(key, true, true));
            assert!(!super::popup_nav_allows(key, false, true));
            assert!(!super::popup_nav_allows(key, false, false));
        }
        assert!(!super::popup_nav_allows("escape", true, true));
        assert!(!super::popup_nav_allows("a", true, true));

        let mut held = HashSet::new();
        super::record_popup_activate_key("enter", &mut held);
        super::record_popup_activate_key("right", &mut held);
        for key in ["enter", "right"] {
            assert!(held.contains(key));
            assert!(!crate::palette::modal_handles_key(&held, key, KeyAction::Repeat));
            assert!(!crate::palette::modal_handles_key(&held, key, KeyAction::Release));
        }
    }
}
