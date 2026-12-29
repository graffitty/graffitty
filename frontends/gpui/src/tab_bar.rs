//! The workspace tab strip: tabs, their close buttons, the all-tabs and
//! new-tab actions, and the drag-to-reorder motion.
use super::*;
use crate::tab_families::StripSlot;
use graffitty_client_config::bindings::Action;
use graffitty_scene_core::tab_strip::{
    self, AUTOSCROLL_SPEED, ExternalDropHint, LayoutInput, NAVIGATION_BUTTON_WIDTH,
    TOUCH_CLOSE_ROOM,
};

pub(crate) mod live_tear;

/// TabActionStyle.apply_surface: white over the action while hovered, pressed.
pub(crate) const HOVER: f32 = 0.10;
pub(crate) const PRESSED: f32 = 0.16;

/// TabActionStyle.apply_surface's hover and pressed fills.
pub(crate) fn action_surface(d: Stateful<Div>) -> Stateful<Div> {
    d.hover(|s| s.bg(gpui::white().opacity(HOVER))).active(|s| s.bg(gpui::white().opacity(PRESSED)))
}

pub(crate) struct TabPress {
    pub(crate) id: u64,
    pub(crate) x: Pixels,
    pub(crate) detached_grab: Point<Pixels>,
    pub(crate) was_selected: bool,
    /// The strip's scroll offset at the press: the lifted tab stays under
    /// the pointer while the strip scrolls.
    pub(crate) scroll: Pixels,
}

/// A tab's fitted caption, its font size and its left margin.
struct TabLabel {
    caption: SharedString,
    size: u8,
    margin: f32,
}

/// The strip's own motion state.
#[derive(Default)]
pub(crate) struct TabStrip {
    /// The live tear-off is still attached to the source until the server transfers it.
    pub(crate) tear_tab: Option<u64>,
    /// The last edge autoscroll frame while a dragged tab nears an end.
    autoscroll: Option<std::time::Instant>,
    /// The strip's order when a dragged tab was dropped: the dropped order
    /// shows until the strip's order changes, at most [`COMMIT_HOLD`].
    pub(crate) dropped: Option<(Vec<u64>, std::time::Instant)>,
    /// Each tab's label as last shown, which it keeps while it closes.
    labels: BTreeMap<u64, TabLabel>,
    /// The family reorder awaiting the server.
    pub(super) family_reorder: Option<tab_families::FamilyReorder>,
    /// TerminalTabBar.remembered: each subtab family's last shown member.
    remembered: BTreeMap<u64, u64>,
    /// The finger on the strip (touch screens).
    pub(crate) touch: Option<tab_touch::TabTouch>,
    /// The dragged tab is the window's only one: the window follows it.
    pub(crate) window_drag: bool,
    /// The tab whose centred close is under the pointer: it replaces the caption.
    hovered_close: Option<u64>,
    armed_close: Rc<std::cell::Cell<Option<u64>>>,
    empty_press: Option<(u64, usize)>,
    /// An empty subtab slot being dragged (`(anchor_tab, slot)`): enters
    /// `SUBTAB` over another monitor-group window and is blocked elsewhere.
    pub(crate) empty_drag: Option<(u64, usize)>,
    /// Sibling tab hovered during a `DraggedTab` drag (0.5 s spring-loaded switch).
    pub(super) spring_hover: Option<(u64, std::time::Instant)>,
    /// The tab of another window this drag rests on, before it opens there.
    far_hover: Option<(gpui::WindowHandle<Desktop>, u64, std::time::Instant)>,
    /// That window and the tab it showed, to show again unless the drag joins it.
    far_origin: Option<(gpui::WindowHandle<Desktop>, u64)>,
    /// The tab active before `DraggedTab` spring-hover switched to a sibling.
    pub(super) spring_origin: Option<u64>,
    /// The session active before `DraggedTab` hovered a Sessions panel row.
    session_origin: Option<String>,
    pub(super) carried: Option<Rc<pane_drag::window_drop::CarriedTab>>,
    /// Sessions panel row hovered during a `DraggedTab` drag (0.5 s spring-loaded switch).
    session_hover: Option<(String, std::time::Instant)>,
    /// TabStrip.external_drop_hint: where a pane dragged over the strip
    /// would land as a new tab.
    incoming: Option<usize>,
    /// The slot and caption of a tab carried over this strip while a
    /// Sessions preview shows another session ([`docks_into_preview`]).
    previewed_slot: Option<(usize, String)>,
    /// Where the strip's content starts (window x, scrolled), its tab
    /// width and how many tabs it lays out: another window's drag places
    /// its incoming tab with these.
    layout: Rc<std::cell::Cell<(f32, f32, usize)>>,
    /// A tab moved here from another window, until this window's topology
    /// shows it: it goes before that tab (None: last), then shows.
    pub(crate) arrival: Option<(u64, Option<u64>, std::time::Instant)>,
}

impl TabStrip {
    // During a native move the pointer is sampled before the window catches
    // up. Applying that delta to the tab as well makes it slide inside the bar.
    fn lift(&self, in_band: bool, offset: impl FnOnce() -> Option<f32>) -> Option<f32> {
        if self.window_drag { Some(0.) } else if in_band { offset() } else { None }
    }

    /// A valid Sessions target turns a whole-window move into a tab drag.
    /// Leaving the row can then dock the tab in the revealed workspace.
    fn enter_sessions_target(&mut self, server: &str, source: &str) -> bool {
        if server.is_empty() || server != source {
            self.session_hover = None;
            return false;
        }
        self.window_drag = false;
        true
    }

    fn switch_workspace(&mut self, carrying: bool) {
        let previous = std::mem::take(self);
        if carrying {
            self.spring_origin = previous.spring_origin;
            self.session_origin = previous.session_origin;
            self.carried = previous.carried;
            self.touch = previous.touch.filter(|t| t.dragging);
            self.window_drag = previous.window_drag;
        }
    }
}

/// TabStrip._commit_timer: how long a dropped order waits for the owner.
const COMMIT_HOLD: std::time::Duration = std::time::Duration::from_secs(6);

/// TabStrip._draw_hover: a pane dragged onto tab `tab` outlines it, and a bar
/// fills along its foot over the 0.5 s before it opens.
fn spring_hint(tab: u64, width: f32, spring: Option<(u64, std::time::Instant)>, now: std::time::Instant) -> Option<Div> {
    let (_, since) = spring.filter(|(hovered, _)| *hovered == tab)?;
    let progress = (now.saturating_duration_since(since).as_secs_f32() / 0.5).min(1.);
    let accent = rgb(0x8caee8);
    Some(div().absolute().inset(px(1.)).border_2().border_color(accent)
        .child(div().absolute().left(px(4.)).bottom_0().h(px(3.)).w(px((width - 14.) * progress)).bg(accent)))
}

/// `order` with `tab` moved before `before` (None: last); None when that
/// changes nothing.
fn order_before(order: &[u64], tab: u64, before: Option<u64>) -> Option<Vec<u64>> {
    let mut next: Vec<u64> = order.iter().copied().filter(|id| *id != tab).collect();
    let at = before.and_then(|b| next.iter().position(|id| *id == b)).unwrap_or(next.len());
    next.insert(at, tab);
    (next != order).then_some(next)
}

/// How wide a tab caption `text` is at `size` points.
fn caption_width(text: &str, size: u8, window: &Window) -> f32 {
    let mut style = window.text_style();
    style.font_family = pane_header::TITLE_FONT.into();
    style.font_weight = FontWeight::SEMIBOLD;
    let text = SharedString::from(text.to_owned());
    let line = window.text_system().shape_line(text.clone(), px(f32::from(size)), &[style.to_run(text.len())], None);
    f32::from(line.width)
}

/// Whether a 3D scenery world mounts full-window behind both the tab bar and
/// workspace body so the selected tab opening reveals the live scenery.
pub(super) fn full_window_scenery(has_scenery: bool, owner_root: bool, tab_bar_visible: bool) -> bool {
    has_scenery && owner_root && tab_bar_visible
}

/// The fallback fill behind `tab_frame::paint` so the active tab opening
/// matches the main workspace background without double-blending:
/// - `None` when a full-window scenery layer, wallpaper/transparent backdrop
///   (`a <= 0`), or slid root background already sits behind the tab bar.
/// - `Some(world_fill)` when the workspace body owns its own solid/translucent
///   `world_background` below the bar.
pub(super) fn selected_tab_backdrop(
    world_fill: Rgba,
    full_window_scenery: bool,
    root_paints_world: bool,
) -> Option<Rgba> {
    if full_window_scenery || root_paints_world || world_fill.a <= 0. {
        None
    } else {
        Some(world_fill)
    }
}

/// TerminalTabBar._layout_tabs: room above the tabs (Windows' bar is 40 pt).
pub(crate) const TAB_TOP: f32 = if cfg!(windows) { 6. } else { 8. };

/// A tooltip reading `text`.
pub(crate) fn hint(text: String) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    move |_, cx| cx.new(|_| status::Hint(text.clone())).into()
}

/// The tab strip's left padding. macOS keeps 81 pt for the traffic lights, which
/// native fullscreen hides: there the strip starts at the 8 pt action gap, as the
/// zero safe title margin does (TerminalTabBar._sync_window_frame). AppKit shows
/// the buttons again as fullscreen ends, and the room returns.
fn strip_left_padding(macos: bool, fullscreen: bool, frame_left: f32, units: f32) -> f32 {
    if macos && !fullscreen { 81. * units } else { 8. + frame_left }
}

/// AppKit owns empty title space. The scroll container spans the full bar,
/// so replace it with its individual scrolled, clipped tab slots.
#[cfg(any(target_os = "macos", test))]
fn title_controls(children: &[Bounds<Pixels>], slots: &[Bounds<Pixels>], overflow: bool, units: f32) -> Vec<[f64; 4]> {
    let [menu, strip, new_tab, rest @ ..] = children else { return Vec::new() };
    [menu, new_tab].into_iter().chain(rest.iter().take(usize::from(overflow))).copied()
        .chain(slots.iter().filter(|tab| tab.intersects(strip)).map(|tab| tab.intersect(strip)))
        .map(|b| [b.left(), b.top(), b.size.width, b.size.height].map(|v| f64::from(f32::from(v) / units)))
        .collect()
}

/// Ends every mouse tab drag of this window, before panes, browsers, docks or
/// strip controls dispatch their own release handlers. The release position
/// decides, as synthetic and late events may not move the cached pointer.
pub(super) fn capture(cx: &Context<Desktop>) -> impl IntoElement {
    let source = cx.weak_entity();
    canvas(
        |_, _, _| (),
        move |_, _, window, _| {
            window.on_mouse_event(move |event: &MouseUpEvent, phase, win, cx| {
                if phase != DispatchPhase::Capture || event.button != MouseButton::Left || !cx.has_active_drag() {
                    return;
                }
                let _ = source.update(cx, |ui, cx| {
                    let Some(tab) = ui.dragging_tab else { return };
                    let at = event.position;
                    if cfg!(target_os = "macos") && event.click_count == 0 {
                        ui.cancel_tab_drag(win, cx);
                    } else if ui.tab_strip.window_drag {
                        ui.finish_window_drag(at, win, cx);
                    } else if pane_drag::window_drop::outside_source(at, win, ui, cx) {
                        ui.finish_tab_drop(tab, at, true, win, cx);
                    } else {
                        match tab_release(at, win.viewport_size(), ui.tab_bar_height()) {
                            TabRelease::Reorder => ui.finish_tab_reorder(tab, at, win, cx),
                            TabRelease::Canvas => ui.finish_tab_drop(tab, at, false, win, cx),
                            TabRelease::Outside => ui.finish_tab_drop(tab, at, true, win, cx),
                        }
                    }
                    cx.notify();
                    cx.stop_propagation();
                });
            });
        },
    ).absolute()
}

/// TerminalApplication.DETACH_DISTANCE: up to 48 pt below its bar, a tab
/// drag inside its own window stays a strip reorder.
const REORDER_BAND: f32 = 48.;

/// Where a mouse tab drag ends in its source window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TabRelease {
    /// The strip, its gaps and controls, or the band below them: the tab
    /// takes the slot it was dragged over.
    Reorder,
    /// This window, below the band: join the shown tab or tear off.
    Canvas,
    /// Outside the window: another window, a Sessions panel or tear-off.
    Outside,
}

fn tab_release(at: Point<Pixels>, viewport: Size<Pixels>, bar: f32) -> TabRelease {
    if !Bounds::new(Point::default(), viewport).contains(&at) {
        TabRelease::Outside
    } else if in_reorder_band(at, viewport, bar) {
        TabRelease::Reorder
    } else {
        TabRelease::Canvas
    }
}

/// `_within_bar(source, position, DETACH_DISTANCE)` over the source window.
/// A hidden bar has no band.
pub(super) fn in_reorder_band(at: Point<Pixels>, viewport: Size<Pixels>, bar: f32) -> bool {
    bar > 0. && Bounds::new(Point::default(), viewport).contains(&at) && f32::from(at.y) < bar + REORDER_BAND
}

/// Align a detached tab with the first slot of its new, unscrolled strip.
fn detached_x(pointer: Pixels, first: Pixels, source: Pixels, scroll: Pixels) -> Pixels {
    pointer - source + first - scroll
}

impl Desktop {
    /// The title bar row holding the workspace tabs.
    pub(crate) fn tab_bar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let now = std::time::Instant::now();
        if self.tab_motion.waiting() { self.tab_motion.pointer(false, false, now); }
        self.tab_motion.expire_touch(self.dragging_tab.is_some(), now);
        self.keep_tab_menu_fresh(cx);
        self.raise_tab_menu_keyboard(window);
        self.autoscroll_drag(&self.lists.get("tab-strip", true), window, now);
        let opening = Rc::new(std::cell::Cell::new(None));
        let measured = opening.clone();
        let owner = cx.weak_entity();
        let strip_tabs = self.strip_tabs();
        let visible_tabs: Vec<u64> = strip_tabs.iter().map(|t| t.id).collect();
        let visible_tabs = &visible_tabs[..];
        let carries_window = !self.touch.enabled && self.monitor.is_none() && visible_tabs.len() == 1;
        let selected = visible_tabs.iter().position(|id| Some(*id) == self.tab);
        let placeholders = self.empty_slots();
        // Empty subtab slots stand in their family's place among the tabs.
        let slots = tab_families::place_empty(visible_tabs, &placeholders, self.state.subtabs.as_ref());
        let count = visible_tabs.len() + placeholders.len();
        // Linux and Windows: room for the caption buttons (window_frame).
        let frame = self.frame_margins(window);
        let left_padding = strip_left_padding(cfg!(target_os = "macos"), window.is_fullscreen(), frame[0], window.logical_units_per_point());
        // TabStripNavigation: the right title margin plus an 8 pt action gap, and room
        // for the menu and plus buttons (28 pt + 8 pt gap each).
        let available = (f32::from(window.viewport_size().width) - left_padding - 8. - 72. - frame[1]).max(0.);
        // TabStrip._fit & TabStripNavigation.layout: shared width and overflow geometry.
        let ordinal = caption_width(&count.max(1).to_string(), 14, window);
        self.tab_motion.set_away(self.dragging_tab.filter(|_| self.tab_drag.away), now);
        let away = self.tab_motion.away();
        self.tab_motion.prepare_close(visible_tabs, placeholders.len(), now);
        let strip_layout = tab_strip::layout(LayoutInput {
            available_width: available,
            tab_count: count,
            external_drop_hint: None,
            min_tab_width: 32.,
            max_tab_width: 240.,
            compact_ordinal_width: Some(ordinal),
            touch: self.touch.enabled,
            navigation_width: 2. * NAVIGATION_BUTTON_WIDTH,
            closing_available: self.tab_motion.closing_available(),
        });
        let overflow = strip_layout.overflow;
        let available = strip_layout.strip_available;
        let tab_width = strip_layout.tab_width;
        // TabStrip is a ScrollContainer: every tab is laid out and the
        // strip scrolls by pixels, with the rubber band at either end.
        let strip_scroll = self.lists.get("tab-strip", true);
        strip_scroll.set_wheel_step(Some(64.));
        // Closing tabs keep their fitted label (`TabStrip::labels`), not this caption.
        let widths = self.tab_motion.observe(visible_tabs, tab_width, |_| String::new(), now);
        let target_width = tab_width;
        self.tab_strip.layout.set((self.tab_strip.layout.get().0, tab_width, slots.len()));
        let incoming = self.incoming_pane(tab_width, slots.len(), window);
        self.tab_strip.incoming = incoming.as_ref().map(|(index, _)| *index);
        // Another window's tab or pane over this strip.
        let incoming = incoming.or_else(|| pane_drag::window_drop::strip_hint(window, cx)
            .map(|(index, title)| (index.min(slots.len()), title)))
            // A tab carried in from the session this preview hides.
            .or_else(|| self.tab_strip.previewed_slot.clone().filter(|_| self.dragging_tab.is_some())
                .map(|(index, title)| (index.min(slots.len()), title)));
        self.tab_motion.set_incoming(incoming.as_ref().map(|(index, _)| tab_families::tab_from(&slots, *index)), tab_width, now);
        if self.tab_motion.active(now) {
            window.request_animation_frame();
        }
        // Strip children: each tab after its gap, then the closing slots after it.
        let closing_after = |after: Option<u64>| self.tab_motion.closing.iter().filter(move |c| c.after == after);
        let gap_before = |before: Option<u64>| self.tab_motion.gap(before, now).map(|_| None);
        let mut child_ids: Vec<Option<u64>> = closing_after(None).map(|_| None).collect();
        let mut selected_empty = None;
        for &slot in &slots {
            match slot {
                StripSlot::Tab(tab) => {
                    child_ids.extend(gap_before(Some(tab)));
                    child_ids.push(Some(tab));
                    child_ids.extend(closing_after(Some(tab)).map(|_| None));
                }
                StripSlot::Empty(anchor, slot) => {
                    if self.shows_empty_slot(anchor, slot) {
                        selected_empty = Some(child_ids.len());
                    }
                    child_ids.push(None);
                }
            }
        }
        child_ids.extend(gap_before(None));
        if let Some(tab) = self.reveal_tab {
            if let Some(i) = child_ids.iter().position(|id| *id == Some(tab)) {
                strip_scroll.handle().scroll_to_item(i);
            }
            // A new tab is still growing: follow it to its full width.
            if !self.tab_motion.active(now) {
                self.reveal_tab = None;
            }
        }
        let selected_tab = selected.map(|i| visible_tabs[i]);
        let hit_bounds = self.tab_hit_bounds.clone();
        let dragged = self.dragging_tab;
        let lift = self.tab_lift(window).filter(|_| away.is_none()).map(px);
        let selected_offset = if away.is_some() && away == self.tab {
            None
        } else if dragged.is_some() && dragged == self.tab {
            lift
        } else {
            Some(px(self.tab.map_or(0., |id| {
                let drag = self.tab_drag.offset(id, now);
                if drag != 0. { drag } else { self.tab_motion.offset(id, now) }
            })))
        };
        let tab_bar = self.tab_bar_height();
        let spring = self.geometry.as_ref().and_then(|drag| drag.spring_hover()).or(self.tab_strip.spring_hover);
        if spring.is_some() {
            window.request_animation_frame();
        }
        // TerminalTabBar._connect_host: the action and its shortcut, when bound.
        let shortcut_tip = |label: &str, action: Action| {
            let shortcut = commands::shortcut_text(&self.settings.bindings, action);
            (!shortcut.is_empty()).then(|| format!("{} ({shortcut})", self.label(label)))
        };
        let close_tip = shortcut_tip("Close tab", Action::CloseTab);
        let new_tip = shortcut_tip("New terminal tab", Action::NewTab);
        #[cfg(target_os = "macos")]
        let commands_index = 1 + usize::from(self.touch.enabled);
        #[cfg(target_os = "macos")]
        let tab_targets = Rc::new(std::cell::RefCell::new(Vec::<Bounds<Pixels>>::new()));
        #[cfg(target_os = "macos")]
        let measured_targets = tab_targets.clone();
        let mut bar = div()
            .relative()
            .flex()
            .items_center()
            .h(px(tab_bar))
            .w_full()
            .gap(px(3.))
            .pl(px(left_padding))
            .overflow_hidden()
            .on_drag_move::<DraggedTab>(cx.listener(|ui, e: &gpui::DragMoveEvent<DraggedTab>, win, cx| {
                let drag = e.drag(cx).clone();
                let id = drag.id;
                if ui.dragging_tab != Some(id) { return; }
                if ui.update_tab_sessions_drop(id, e.event.position, win, cx) {
                    if drag.empty_slot.is_none() { ui.tab_drag.leave(std::time::Instant::now()); }
                    cx.notify();
                    return;
                }
                if ui.tab_strip.window_drag {
                    ui.carry_window(id, &drag.caption, e.event.position, win, cx);
                    return;
                }
                let outside = pane_drag::window_drop::outside_source(e.event.position, win, ui, cx);
                let in_bar = !outside && in_tab_bar(win, ui.tab_bar_height());
                if in_bar {
                    ui.track_tab_drag_spring(id, e.event.position, win, cx);
                } else {
                    ui.tab_strip.spring_hover = None;
                }
                // Off the strip the tab tears off into a live window (or the
                // TabDragPreview chip), except where another window, own canvas
                // join, or SUBTAB/block takes the drag. Within the reorder band
                // the strip alone shows where it lands. Both are only ordered
                // out there, so coming back off the strip is immediate.
                if !outside && in_reorder_band(e.event.position, win.viewport_size(), ui.tab_bar_height()) {
                    pane_drag::window_drop::clear(cx);
                    tab_preview::conceal(cx);
                    live_tear::conceal(cx);
                } else if ui.cross_window_tab_motion(id, drag.empty_slot, &drag.caption, e.event.position, outside, win, cx) || in_bar {
                    tab_preview::conceal(cx);
                    live_tear::conceal(cx);
                } else if (outside || ui.on_canvas(e.event.position, win))
                    && ui.float_live_tear(&drag, e.event.position, win, cx)
                {
                    tab_preview::conceal(cx);
                } else {
                    live_tear::conceal(cx);
                    let [x, y] = tab_preview::CHIP_ORIGIN;
                    let grab = point(px(ui.tab_drag.grab[0] + x), px(ui.tab_drag.grab[1] + y));
                    let viewport = win.viewport_size();
                    let window = [f32::from(viewport.width), f32::from(viewport.height)];
                    if tab_preview::native() {
                        let preview = ui.tab_preview(&drag, window, cx);
                        tab_preview::follow(grab, 1. / win.logical_units_per_point(), preview, cx);
                    }
                }
                let band = !outside && in_reorder_band(e.event.position, win.viewport_size(), ui.tab_bar_height());
                ui.track_previewed_slot(band && drag.empty_slot.is_none(), &drag.caption, e.event.position);
                if drag.empty_slot.is_some() {
                    cx.notify();
                    return;
                }
                let now = std::time::Instant::now();
                if band { ui.update_tab_drag_target(id, e.event.position.x, now); } else { ui.tab_drag.leave(now); }
                cx.notify();
            }))
            .on_children_prepainted(move |children, _win, _| {
                #[cfg(not(target_os = "macos"))]
                let _ = children;
                #[cfg(target_os = "macos")]
                {
                    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
                    let Ok(handle) = _win.window_handle() else { return };
                    let RawWindowHandle::AppKit(view) = handle.as_raw() else { return };
                    let units = _win.logical_units_per_point();
                    let rects = title_controls(&children[commands_index..], &tab_targets.borrow(), overflow, units);
                    unsafe extern "C" {
                        fn gft_set_tab_strip_controls(view: *mut std::ffi::c_void, rects: *const [f64; 4], count: usize, height: f64);
                    }
                    // AppKit copies the rectangles before this buffer goes away.
                    unsafe {
                        gft_set_tab_strip_controls(view.ns_view.as_ptr(), rects.as_ptr(), rects.len(), (tab_bar / units).into());
                    }
                }
            })
            .child(
                canvas(
                    |_, _, _| (),
                    move |b, _, window, _| {
                        // TabStrip._input: closing mode ends when the pointer leaves
                        // the strip plus 60×40 pt, or presses outside it.
                        let origin = [f32::from(b.origin.x), f32::from(b.origin.y)];
                        let extent = [f32::from(b.size.width), f32::from(b.size.height)];
                        let in_area = move |position: Point<Pixels>| {
                            tab_strip::in_close_area(
                                [f32::from(position.x), f32::from(position.y)],
                                origin,
                                extent,
                                1.,
                            )
                        };
                        let owner = owner.clone();
                        let pointer = Rc::new(move |inside: bool, pressed: bool, window: &mut Window, cx: &mut App| {
                            let _ = owner.update(cx, |ui, cx| {
                                if ui.tab_motion.pointer(inside, pressed, std::time::Instant::now()) {
                                    cx.notify();
                                } else if ui.tab_motion.waiting() {
                                    // Count down the 0.3 s before closing mode ends.
                                    window.request_animation_frame();
                                }
                            });
                        });
                        let moved = pointer.clone();
                        let pressed = pointer.clone();
                        window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
                            if phase == DispatchPhase::Bubble { moved(in_area(e.position), false, window, cx); }
                        });
                        window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                            if phase == DispatchPhase::Capture && !in_area(e.position) { pressed(false, true, window, cx); }
                        });
                        window.on_mouse_event(move |_: &MouseExitEvent, phase, window, cx| {
                            if phase == DispatchPhase::Bubble { pointer(false, false, window, cx); }
                        });
                        let chrome = rgb(0x20242c);
                        let Some((tab, viewport_left, viewport_right)) = opening.get() else {
                            window.paint_quad(fill(b, chrome));
                            return;
                        };
                        tab_frame::paint(b, tab, viewport_left..viewport_right, chrome, 1., window);
                    },
                )
                .absolute()
                .inset_0()
                .size_full(),
            );
        if self.touch.enabled {
            bar = bar.child(self.tab_touch_follower(cx));
        }
        #[cfg(target_os = "ios")]
        {
            bar = bar.child(self.back_to_servers(cx));
        }
        bar = bar.child(
            div()
                .id("commands")
                .role(gpui::Role::Button)
                .aria_label(self.label("Show all tabs"))
                .cursor_pointer()
                .size(px(28.))
                .mt(px(TAB_TOP))
                .mr(px(5.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                .map(action_surface)
                .when(self.lists_workspace_tabs(), |s| s.bg(gpui::white().opacity(PRESSED)))
                .tooltip(hint(format!("{} (:ShowAllTabs)", self.label("Show all tabs"))))
                .child(tab_menu::TabIcon::Chevron.element())
                .child({
                    let anchor = self.tab_menu.anchor.clone();
                    canvas(move |bounds, _, _| anchor.set(bounds), |_, _, _, _| {}).absolute().size_full()
                })
                .on_click(cx.listener(|ui, _, _, cx| {
                    ui.toggle_tab_menu();
                    cx.notify();
                })),
        );
        let mut strip = div()
            .on_children_prepainted({
                let measured = measured.clone();
                let strip_scroll = strip_scroll.clone();
                let layout = self.tab_strip.layout.clone();
                move |mut buttons, _, _| {
                    // Layout bounds, before the strip's scroll moves them.
                    let scrolled = strip_scroll.handle().offset().x;
                    let (_, width, count) = layout.get();
                    layout.set((f32::from(strip_scroll.handle().bounds().left() + scrolled), width, count));
                    for b in &mut buttons {
                        b.origin.x += scrolled;
                    }
                    *hit_bounds.borrow_mut() = child_ids.iter().zip(buttons.iter()).filter_map(|(id, b)| Some(((*id)?, *b))).collect();
                    let viewport = strip_scroll.handle().bounds();
                    measured.set({
                        let i = selected_tab.and_then(|tab| child_ids.iter().position(|id| *id == Some(tab))).or(selected_empty);
                        i.and_then(|i| {
                        let mut active = *buttons.get(i)?;
                        active.origin.x += selected_offset?;
                        Some((active, viewport.left(), viewport.right() + px(3.)))
                    })});
                    #[cfg(target_os = "macos")]
                    measured_targets.replace(buttons);
                }
            })
            .id("tab-strip")
            .flex()
            .items_center()
            .gap(px(3.))
            .h_full()
            .min_w_0()
            .flex_shrink(1.)
            .max_w(px(available))
            .overflow_x_scroll()
            .track_scroll(strip_scroll.handle());
        let mut empty_tabs: std::collections::VecDeque<_> = slots.iter().filter_map(|slot| match *slot {
            StripSlot::Empty(anchor, slot) => Some((anchor, slot)),
            StripSlot::Tab(_) => None,
        }).map(|(anchor, slot)| self.empty_tab(anchor, slot, target_width, now, window, cx)).collect();
        let mut last_labels = std::mem::take(&mut self.tab_strip.labels);
        let mut labels = BTreeMap::new();
        let closing_slot = |closing: &tab_motion::Closing| {
            // TabStrip: a closed tab's slot collapses, clipping its full shell.
            // The 3 pt strip gap after it closes with the slot, so removing
            // the finished slot does not jump and its label stays in place.
            let gap = px(-3. * closing.collapsed(now));
            div().flex_none().mt(px(TAB_TOP)).mr(gap).h(px(34.)).w(px(closing.width(now))).overflow_hidden()
                // The label stays as the tab last showed it. A tab dragged away has none.
                .children(last_labels.get(&closing.id).map(|label| {
                    div()
                        .w(px(closing.from_width()))
                        .h(px(34.))
                        .pl(px(label.margin))
                        .flex()
                        .items_center()
                        .overflow_hidden()
                        .child(title::tab_caption(label.caption.clone(), label.size, rgb(0xdfdfdf).into(), window))
                }))
        };
        for closing in self.tab_motion.closing.iter().filter(|c| c.after.is_none()) {
            strip = strip.child(closing_slot(closing));
        }
        let gap_slot = |before: Option<u64>| {
            // TabStrip.set_external_drop_hint: a placeholder tab, with the
            // 3 pt insertion line at its leading edge (_draw_body). Its gap
            // opens and closes, so the neighbours slide.
            let gap = self.tab_motion.gap(before, now)?;
            let accent = rgb(0x8caee8);
            let title = incoming.as_ref().map(|(_, title)| title.clone()).unwrap_or_default();
            Some(div().flex_none().relative().mt(px(TAB_TOP)).h(px(34.)).w(px(target_width * gap.open))
                .mr(px(-tab_strip::TAB_GAP * (1. - gap.open)))
                .children(gap.placeholder.map(|(grown, slide)| {
                    div().absolute().top_0().left(px(slide * (target_width + tab_strip::TAB_GAP))).h(px(34.)).w(px(target_width * grown))
                        .child(div().size_full().rounded(px(7.)).bg(rgb(0x3b4350)).border_1().border_color(accent).overflow_hidden()
                            .pl(px(10.)).flex().items_center().whitespace_nowrap().font_family(pane_header::TITLE_FONT)
                            .font_weight(FontWeight::SEMIBOLD).text_size(px(14.)).text_color(rgb(0xdfdfdf)).child(title))
                        .child(div().absolute().left(px(-3.)).top(px(2.)).h(px(30.)).w(px(3.)).bg(accent))
                })))
        };
        for &slot in &slots {
            let tab = match slot {
                StripSlot::Tab(tab) => tab,
                StripSlot::Empty(..) => {
                    strip = strip.children(empty_tabs.pop_front());
                    continue;
                }
            };
            let Some(index) = visible_tabs.iter().position(|&id| id == tab) else { continue };
            strip = strip.children(gap_slot(Some(tab)));
            // The tab under the pointer keeps its size while its slot reopens.
            let slot_width = widths[index];
            let tab_width = if dragged == Some(tab) { target_width } else { slot_width };
            // TabStrip.reconcile: an untitled tab reads "New tab".
            let title = match self.tab_caption(tab) {
                title if title.is_empty() => self.label("New tab"),
                title => title,
            };
            let title = title.as_str();
            // TabStrip._close_allowance: the selected or hovered tab reserves
            // 40 pt of title room for its close button, a resting tab 20.
            let selected_tab_here = self.tab == Some(tab);
            let reserved = selected_tab_here || self.hovered_tab == Some(tab);
            let allowance = if reserved { 40. } else { 20. };
            // TerminalHost.get_tabs: the progress of the tab's focused terminal.
            let progress = self.state.layout.tabs.get(&tab)
                .and_then(|layout| pane_id::parse(&layout.focused))
                .and_then(|pane| self.mirrors.get(&pane))
                .and_then(|mirror| title::tab_progress(&mirror.progress));
            let (caption, caption_size) = self.title_layouts.fit_progress(
                WorkspaceTarget::Tab(tab),
                title,
                Some(strip_tabs[index].ordinal.as_str()),
                progress,
                (tab_width - allowance).max(0.),
                window,
            );
            // TabStrip._fit_button: an ordinal-only (compact) tab whose number
            // and close do not fit side by side centres the close over it.
            let compact = caption.as_ref() == strip_tabs[index].ordinal;
            let text_width = compact.then(|| caption_width(&caption, caption_size, window));
            let overlays = text_width.is_some_and(|w| w + 40. > tab_width);
            let centered_close = overlays && !self.touch.enabled;
            let shows_close = shows_close(tab_width, text_width, self.touch.enabled, selected_tab_here, reserved);
            // TabStrip._apply_title_margins.
            let (margin_left, margin_right) = if overlays {
                (4., if self.touch.enabled && reserved { 30. } else { 4. })
            } else {
                (10., if reserved { 30. } else { 10. })
            };
            let touch_target = self.touch.enabled.then(|| self.tab_touch_target(tab, None, shows_close, cx));
            if away != Some(tab) {
                labels.insert(tab, TabLabel { caption: caption.clone(), size: caption_size, margin: margin_left });
            }
            let marker = self.tab_attention(tab);
            let dot = attention::attention_dot(&marker).filter(|_| away != Some(tab));
            let slot = div().id(("tab-slot", tab)).relative().mt(px(TAB_TOP)).h(px(34.)).w(px(slot_width))
                .mr(px(self.tab_motion.trailing(tab, now) - tab_strip::TAB_GAP))
                // The capture-phase release normally ends the drag first; this
                // covers a platform delivering the drop without it.
                .on_drop(cx.listener(move |ui, drag: &DraggedTab, window, cx| {
                    if ui.dragging_tab != Some(drag.id) {
                        return;
                    }
                    let pointer = ui.tab_pointer(window);
                    ui.finish_tab_reorder(drag.id, pointer, window, cx);
                    cx.notify();
                }));
            strip = strip.child(slot.child(
                div()
                    .id(("tab", tab))
                    .role(Role::Tab)
                    .aria_label(title.to_owned())
                    .aria_selected(selected_tab_here)
                    // TerminalTabBar: the title, and the prefix hint on the armed tab.
                    .tooltip({
                        // TerminalTabBar.present_tabs: a subtab's number leads its tooltip.
                        let mut tip = if strip_tabs[index].family { format!("{}  {title}", strip_tabs[index].ordinal) } else { title.to_owned() };
                        let attention = graffitty_client_core::attention_view::describe(&marker);
                        if !attention.is_empty() {
                            tip = format!("{tip}\n{attention}");
                        }
                        if self.prefix && self.tab == Some(tab) {
                            tip = format!("{tip}\n{}", self.label("Prefix active · : or a number opens the command line · Esc to cancel"));
                        }
                        move |_, cx| cx.new(|_| status::Hint(tip.clone())).into()
                    })
                    .text_size(px(f32::from(caption_size)))
                    .when(self.prefix && self.tab == Some(tab), |d| {
                        d.text_color(rgb(0xffd078))
                    })
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |ui, event: &MouseDownEvent, _, cx| {
                            ui.title_context = Some((WorkspaceTarget::Tab(tab), event.position));
                            cx.stop_propagation();
                            cx.notify();
                        }),
                    )
                    // TabStrip: a middle press closes the tab, as its × does.
                    .on_mouse_down(MouseButton::Middle, cx.listener(move |ui, _, _, cx| {
                        cx.stop_propagation();
                        ui.close_tab_from_strip(tab, target_width, cx);
                        cx.notify();
                    }))
                    .on_mouse_down(MouseButton::Left, cx.listener(move |ui, e: &MouseDownEvent, _, cx| {
                        let was_selected = ui.tab == Some(tab);
                        let scroll = ui.lists.get("tab-strip", true).handle().offset().x;
                        let bounds = ui.tab_hit_bounds.borrow();
                        let mut detached_grab = e.position;
                        if let Some((_, first)) = bounds.first()
                            && let Some((_, source)) = bounds.iter().find(|(id, _)| *id == tab)
                        {
                            detached_grab.x = detached_x(e.position.x, first.left(), source.left(), scroll);
                        }
                        drop(bounds);
                        ui.tab_press = Some(TabPress { id: tab, x: e.position.x, detached_grab, was_selected, scroll });
                        if !was_selected {
                            let result = ui.select(Some(tab));
                            if let Some(member) = ui.monitor.clone() {
                                member.sync_family_for_tab(tab, ui, cx);
                            }
                            ui.result(result, cx);
                            cx.notify();
                        }
                    }))
                    .cursor_pointer()
                    .rounded_t_md()
                    .left(if dragged == Some(tab) {
                        lift.unwrap_or_default()
                    } else {
                        let drag = self.tab_drag.offset(tab, now);
                        px(if drag != 0. { drag } else { self.tab_motion.offset(tab, now) })
                    })
                    .when(away == Some(tab) || (dragged == Some(tab) && lift.is_none()), |d| d.opacity(0.))
                    .h(px(34.))
                    .pl(px(margin_left))
                    .pr(px(margin_right))
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .w(px(tab_width))
                    .flex_shrink(1.)
                    .relative()
                    // The connected-tab hover: 7 % white, inset 3 pt at the sides,
                    // 2 pt at the top and 6 pt above the toolbar.
                    .when(self.tab != Some(tab) && dragged.is_none(), |d| {
                        d.group("tab-hover").child(
                            div()
                                .absolute()
                                .left(px(3.))
                                .right(px(3.))
                                .top(px(2.))
                                .bottom(px(6.))
                                .rounded(px(12.))
                                .group_hover("tab-hover", |s| s.bg(gpui::white().opacity(0.07))),
                        )
                    })
                    .child(div().flex_1().min_w_0().h_full().flex().items_center().when(centered_close && self.tab_strip.hovered_close == Some(tab), |d| d.opacity(0.)).child(title::tab_caption(
                        caption.clone(),
                        caption_size,
                        rgb(if self.tab != Some(tab) {
                            0xdfdfdf
                        } else if self.prefix {
                            0xffd078
                        } else {
                            0xffffff
                        }).into(),
                        window,
                    )))
                    .on_hover(cx.listener(move |ui, hovered: &bool, _, cx| {
                        if *hovered {
                            ui.hovered_tab = Some(tab);
                        } else if ui.hovered_tab == Some(tab) {
                            ui.hovered_tab = None;
                        }
                        cx.notify();
                    }))
                    .when(
                        shows_close,
                        |d| {
                            d.child(
                                div()
                                    .id(("close-tab", tab))
                                    .role(Role::Button)
                                    .aria_label(self.label("Close tab"))
                                    .absolute()
                                    .top(relative(0.5))
                                    .mt(px(-12.))
                                    // A centred close stays invisible until the pointer is on it.
                                    .when(centered_close, |d| d.left(relative(0.5)).ml(px(-12.)).opacity(0.)
                                        .on_hover(cx.listener(move |ui, hovered: &bool, _, cx| {
                                            if *hovered {
                                                ui.tab_strip.hovered_close = Some(tab);
                                            } else if ui.tab_strip.hovered_close == Some(tab) {
                                                ui.tab_strip.hovered_close = None;
                                            }
                                            cx.notify();
                                        })))
                                    .when(!centered_close, |d| d.right(px(4.)))
                                    .size(px(24.))
                                    .rounded(px(12.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .hover(|s| s.bg(gpui::white().opacity(HOVER)).opacity(1.))
                                    .active(|s| s.bg(gpui::white().opacity(PRESSED)).opacity(1.))
                                    .when_some(close_tip.clone(), |d, tip| d.tooltip(hint(tip)))
                                    .child(tab_menu::TabIcon::Close.element())
                                    .on_mouse_down(MouseButton::Left, cx.listener(move |ui, _, _, cx| {
                                        ui.tab_strip.armed_close.set(Some(tab));
                                        cx.stop_propagation();
                                    }))
                                    .child({
                                        let armed = self.tab_strip.armed_close.clone();
                                        canvas(|_, _, _| (), move |bounds, _, window, _| {
                                            window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, _| {
                                                if phase == gpui::DispatchPhase::Capture && armed.get() == Some(tab)
                                                    && (e.pressed_button != Some(MouseButton::Left) || !bounds.contains(&e.position))
                                                {
                                                    armed.set(None);
                                                }
                                            });
                                        }).absolute().inset_0()
                                    })
                                    .on_click(cx.listener(move |ui, event, _, cx| {
                                        cx.stop_propagation();
                                        if matches!(event, ClickEvent::Mouse(_)) && ui.tab_strip.armed_close.take() != Some(tab) {
                                            return;
                                        }
                                        ui.close_tab_from_strip(tab, target_width, cx);
                                        cx.notify();
                                    })),
                            )
                        },
                    )
                    .children(touch_target)
                    .on_drag(
                        DraggedTab {
                            workspace: self.workspace.clone(),
                            id: tab,
                            empty_slot: None,
                            carries_window,
                            source_window: window.window_handle(),
                            caption: caption.clone(),
                            width: tab_width,
                            caption_size: f32::from(caption_size),
                            tab_bar: self.tab_bar_height(),
                        },
                        {
                            let source = cx.weak_entity();
                            move |drag, grab, _, cx| {
                                let mut live = false;
                                let _ = source.update(cx, |ui, cx| {
                                    live = tab_drag_starts(&drag.workspace, &ui.workspace, ui.state.tabs.contains_key(&drag.id));
                                    if !live {
                                        return;
                                    }
                                    ui.dragging_tab = Some(drag.id);
                                    ui.tab_strip.empty_drag = None;
                                    ui.tab_strip.spring_hover = None;
                                    ui.tab_strip.spring_origin = None;
                                    ui.tab_strip.session_hover = None;
                                    ui.tab_strip.session_origin = Some(ui.workspace.clone());
                                    // TerminalApplication.begin_drag: a window's only tab carries
                                    // the window itself, where the app opens windows.
                                    ui.tab_strip.window_drag = drag.carries_window;
                                    ui.tab_strip.dropped = None;
                                    ui.tab_drag = Default::default();
                                    ui.tab_drag.grab = [grab.x.into(), grab.y.into()];
                                    ui.tab_strip.carried = ui.snapshot_tab(drag.id);
                                    cx.notify();
                                });
                                cx.new(|_| inert_unless(live, drag))
                            }
                        },
                    )
                    .on_click(cx.listener(move |ui, event, _, cx| {
                        let was_selected = match event {
                            ClickEvent::Mouse(_) | ClickEvent::Touch(_) => ui.tab_press.take()
                                .is_some_and(|press| press.id == tab && press.was_selected),
                            ClickEvent::Keyboard(_) => ui.tab == Some(tab),
                        };
                        if was_selected && ui.tab == Some(tab) {
                            ui.prefix_trigger = None;
                            ui.prefix = !ui.prefix;
                        } else if ui.tab != Some(tab) && matches!(event, ClickEvent::Keyboard(_)) {
                            let result = ui.select(Some(tab));
                            if let Some(member) = ui.monitor.clone() {
                                member.sync_family_for_tab(tab, ui, cx);
                            }
                            ui.result(result, cx);
                        }
                        cx.notify();
                    })),
            ).children(dot).children(spring_hint(tab, tab_width, spring, now)));
            for closing in self.tab_motion.closing.iter().filter(|c| c.after == Some(tab)) {
                strip = strip.child(closing_slot(closing));
            }
        }
        strip = strip.children(gap_slot(None));
        last_labels.retain(|id, _| self.tab_motion.closing.iter().any(|closing| closing.id == *id));
        labels.append(&mut last_labels);
        self.tab_strip.labels = labels;
        bar = bar.child(strip);
        bar = bar.child(
            div()
                .id("new")
                .role(Role::Button)
                .aria_label(self.label("New terminal tab"))
                .cursor_pointer()
                .flex_none()
                .size(px(28.))
                .mt(px(TAB_TOP))
                .ml(px(4.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(14.))
                .map(action_surface)
                .when_some(new_tip, |d, tip| d.tooltip(hint(tip)))
                .child(tab_menu::TabIcon::Plus.element())
                .on_click(cx.listener(|ui, _, _, cx| {
                    let r = ui.perform(Action::NewTab, cx);
                    ui.result(r, cx);
                })),
        );
        if overflow {
            bar = bar.child(self.scroll_buttons(&strip_scroll, cx));
        }
        bar = bar
            .child(self.title_drag_area())
            .children(self.caption_buttons(1, window, cx))
            .children(self.caption_buttons(0, window, cx).map(|group| group.absolute().left_0().top_0()));
        bar
    }

    /// Whether this window shows that empty subtab slot.
    fn shows_empty_slot(&self, anchor: u64, slot: usize) -> bool {
        self.tab.is_none() && self.empty_slot == Some((anchor, slot))
    }

    /// SubtabView.empty_tab: an untitled tab for a family's empty Main View.
    fn empty_tab(&mut self, anchor: u64, slot: usize, width: f32, now: std::time::Instant, window: &mut Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let chosen = self.shows_empty_slot(anchor, slot);
        let family = self.state.subtabs.as_ref().and_then(|layout| layout.address(anchor)).map_or(0, |(family, _)| family);
        let ordinal = tab_families::label(family, slot);
        let (caption, caption_size) = self.title_layouts.fit_progress(
            WorkspaceTarget::Tab(anchor), "-", Some(&ordinal), None, (width - 20.).max(0.), window,
        );
        let compact = caption.as_ref() == ordinal && caption_width(&caption, caption_size, window) + 20. > width;
        let margin = if compact { 4. } else { 10. };
        let mut tip = format!("{ordinal}  -");
        if chosen && self.prefix {
            tip.push('\n');
            tip.push_str(&self.label("Prefix active · : or a number opens the command line · Esc to cancel"));
        }
        let touch = self.touch.enabled.then(|| self.tab_touch_target(anchor, Some(slot), false, cx));
        let choose = cx.listener(move |ui, event: &ClickEvent, _, cx| {
            let retap = ui.tab_strip.empty_press.take() == Some((anchor, slot)) || matches!(event, ClickEvent::Keyboard(_));
            if retap && ui.shows_empty_slot(anchor, slot) {
                ui.prefix_trigger = None;
                ui.prefix = !ui.prefix;
                cx.notify();
            } else if !ui.shows_empty_slot(anchor, slot) {
                ui.show_empty_slot(anchor, slot, cx);
            }
        });
        div()
            .id(("empty-slot", anchor * 64 + slot as u64))
            .role(Role::Tab)
            .aria_label(tip.clone())
            .aria_selected(chosen)
            .tooltip(move |_, cx| cx.new(|_| status::Hint(tip.clone())).into())
            .relative()
            .left(px(if self.monitor.is_some() { self.tab_drag.offset(anchor, now) } else { 0. }))
            .mt(px(TAB_TOP))
            .h(px(34.))
            .w(px(width))
            .pl(px(margin))
            .pr(px(margin))
            .flex()
            .items_center()
            .overflow_hidden()
            .flex_shrink(1.)
            .cursor_pointer()
            .when(!chosen, |d| {
                d.group("empty-hover").child(
                    div().absolute().left(px(3.)).right(px(3.)).top(px(2.)).bottom(px(6.)).rounded(px(12.))
                        .group_hover("empty-hover", |s| s.bg(gpui::white().opacity(0.07))),
                )
            })
            .child(title::tab_caption(caption.clone(), caption_size, rgb(if chosen && self.prefix { 0xffd078 } else if chosen { 0xffffff } else { 0xdfdfdf }).into(), window))
            .children(touch)
            .on_mouse_down(MouseButton::Left, cx.listener(move |ui, _, _, cx| {
                if !ui.touch.enabled {
                    ui.tab_strip.empty_press = ui.shows_empty_slot(anchor, slot).then_some((anchor, slot));
                    if ui.tab_strip.empty_press.is_none() { ui.show_empty_slot(anchor, slot, cx); }
                }
            }))
            // A tap or the keyboard; the mouse already chose it on the press.
            .on_click(choose)
            // TerminalTabBar._show_window_menu on an empty tab: its slots only.
            .on_mouse_down(MouseButton::Right, cx.listener(move |ui, e: &MouseDownEvent, _, cx| {
                ui.empty_context = Some((anchor, slot, e.position));
                cx.stop_propagation();
                cx.notify();
            }))
            .on_drag(
                DraggedTab {
                    workspace: self.workspace.clone(),
                    id: anchor,
                    empty_slot: Some((anchor, slot)),
                    carries_window: false,
                    source_window: window.window_handle(),
                    caption,
                    width,
                    caption_size: f32::from(caption_size),
                    tab_bar: self.tab_bar_height(),
                },
                {
                    let source = cx.weak_entity();
                    move |drag, grab, _, cx| {
                        let mut live = false;
                        let _ = source.update(cx, |ui, cx| {
                            live = tab_drag_starts(&drag.workspace, &ui.workspace, ui.state.tabs.contains_key(&drag.id));
                            if !live {
                                return;
                            }
                            ui.dragging_tab = Some(drag.id);
                            ui.tab_strip.carried = None;
                            ui.tab_strip.empty_drag = drag.empty_slot;
                            ui.tab_strip.window_drag = false;
                            ui.tab_strip.spring_hover = None;
                            ui.tab_strip.spring_origin = None;
                            ui.tab_strip.session_hover = None;
                            ui.tab_strip.session_origin = None;
                            ui.tab_strip.dropped = None;
                            ui.tab_drag = Default::default();
                            ui.tab_drag.grab = [grab.x.into(), grab.y.into()];
                            cx.notify();
                        });
                        cx.new(|_| inert_unless(live, drag))
                    }
                },
            )
    }

    /// The strip's slots in order: this window's tabs and empty subtabs.
    fn strip_slots(&self) -> Vec<StripSlot> {
        tab_families::place_empty(&self.strip_order(), &self.empty_slots(), self.state.subtabs.as_ref())
    }

    /// The tabs and empty subtabs the keyboard steps through and numbers.
    pub(crate) fn numbered_slots(&self) -> Vec<StripSlot> {
        tab_families::place_empty(&self.visible_tabs(), &self.empty_slots(), self.state.subtabs.as_ref())
    }

    /// The slot this window shows.
    pub(crate) fn shown_slot(&self) -> Option<StripSlot> {
        self.tab.map(StripSlot::Tab).or(self.empty_slot.map(|(anchor, slot)| StripSlot::Empty(anchor, slot)))
    }

    /// Shows a tab or an empty subtab; the other monitor windows follow.
    pub(crate) fn show_slot(&mut self, slot: StripSlot, cx: &mut Context<Self>) -> Result<()> {
        match slot {
            StripSlot::Tab(tab) => {
                self.select(Some(tab))?;
                if let Some(member) = self.monitor.clone() {
                    member.sync_family_for_tab(tab, self, cx);
                }
            }
            StripSlot::Empty(anchor, slot) => self.show_empty_slot(anchor, slot, cx),
        }
        Ok(())
    }

    /// TabStrip._request_close: closing from the strip keeps the tabs'
    /// widths (closing mode), so the next × lands under the pointer; on touch
    /// for 2 s.
    pub(crate) fn close_tab_from_strip(&mut self, tab: u64, tab_width: f32, cx: &mut Context<Self>) {
        let touch = self.touch.enabled;
        self.tab_motion.request_close(tab_width, self.empty_slots().len(), touch, std::time::Instant::now());
        if touch {
            cx.spawn(async move |ui, cx| {
                cx.background_executor().timer(tab_motion::TOUCH_CLOSE_EXIT).await;
                let _ = ui.update(cx, |_, cx| cx.notify());
            }).detach();
        }
        let result = self.request_conditional_close(WorkspaceTarget::Tab(tab));
        self.result(result, cx);
    }

    /// Moves tab `source` to `target`'s place; with subtabs, its whole family
    /// to `target`'s family (TerminalTabBar._move_tab).
    pub(crate) fn reorder_tab(&mut self, source: u64, target: u64) -> Result<()> {
        if let Some(groups) = &self.state.subtabs {
            let Some(order) = tab_families::reorder_families(groups, source, target) else { return Ok(()) };
            let families = groups.families.clone();
            let ticket = self.send_family_reorder(&order)?;
            if let Some(previous) = self.tab_strip.family_reorder.take() {
                self.connection.client.cancel_request(previous.ticket);
            }
            self.tab_strip.family_reorder = Some(tab_families::FamilyReorder { ticket, attempt: 0, families, order });
            return Ok(());
        }
        let mut order = self.state.order.clone();
        let index = |id| order.iter().position(|&item| id == item);
        let (Some(from), Some(to)) = (index(source), index(target)) else {
            return Ok(());
        };
        order.remove(from);
        order.insert(to, source);
        self.request(json!({"type":"workspace_edit","expected_revision":self.state.revision,"edit":{"op":"reorder","tabs":order}}))
    }

    fn send_family_reorder(&mut self, order: &[u64]) -> Result<u64> {
        self.connection.client.request_async(json!({"type":"workspace_edit","expected_revision":self.state.revision,
            "edit":{"op":"reorder","tabs":order}}))
    }

    /// TerminalTabBar._move_tab: a family reorder refused for a stale
    /// revision is sent again (three tries) while the families are unchanged.
    pub(crate) fn poll_family_reorder(&mut self) -> Result<()> {
        let Some(pending) = &self.tab_strip.family_reorder else { return Ok(()) };
        let Some(reply) = self.connection.client.take_reply(pending.ticket) else { return Ok(()) };
        let mut pending = self.tab_strip.family_reorder.take().unwrap();
        let Err(error) = reply else { return Ok(()) };
        let unchanged = self.state.subtabs.as_ref().is_some_and(|groups| groups.families == pending.families);
        if tab_families::retries(&error.to_string(), pending.attempt, unchanged) {
            pending.ticket = self.send_family_reorder(&pending.order)?;
            pending.attempt += 1;
            self.tab_strip.family_reorder = Some(pending);
            return Ok(());
        }
        // Graffitty only warns in its log.
        eprintln!("Tab family reorder failed: {error}");
        Ok(())
    }

    /// TabStrip.incoming_placement for the pane this window drags over its
    /// strip: the index its new tab would take, and its title. None when
    /// its tab has no other pane (it would stay a tab of its own).
    fn incoming_pane(&self, width: f32, count: usize, window: &Window) -> Option<(usize, String)> {
        let (pane, source) = self.geometry.as_ref()?.tab_candidate(&self.workspace)?;
        let pointer = window.mouse_position();
        if pointer.y < px(0.) || pointer.y >= px(self.tab_bar_height()) {
            return None;
        }
        if self.state.layout.tabs.get(&source).is_none_or(|layout| layout.windows.len() < 2) {
            return None;
        }
        let x = f32::from(pointer.x) - self.tab_strip.layout.get().0;
        let hint = tab_strip::external_drop_hint(
            x,
            f32::from(pointer.y),
            0.,
            f32::from(window.viewport_size().width),
            self.tab_bar_height(),
            count,
            width,
            self.tab_strip.incoming,
        );
        let key = pane_id::address(pane);
        if self.monitor.is_some() && !pane_drag::window_drop::monitor_insertion(false, self.carries_whole_tab(&key), hint.hover_index) {
            return None;
        }
        Some((hint.index, self.pane_drag_title(&key)))
    }

    pub(crate) fn local_pane_hint(&self, position: Point<Pixels>) -> ExternalDropHint {
        self.strip_drop_hint(position, self.tab_strip.incoming)
    }

    /// TabStrip.incoming_placement for another window's drag at window-local
    /// `local`, with its placeholder now at `gap`.
    pub(crate) fn strip_drop_hint(&self, local: Point<Pixels>, gap: Option<usize>) -> ExternalDropHint {
        let (origin, width, count) = self.tab_strip.layout.get();
        let strip_width = (count as f32 * (width.max(1.) + tab_strip::TAB_GAP)).max(width.max(1.));
        tab_strip::external_drop_hint(
            f32::from(local.x) - origin,
            f32::from(local.y),
            0.,
            strip_width,
            self.tab_bar_height(),
            count,
            width.max(1.),
            gap,
        )
    }

    /// The tab under another window's drag at `local`, unless it already shows.
    pub(crate) fn strip_hovered(&self, local: Point<Pixels>, gap: Option<usize>) -> Option<u64> {
        let index = self.strip_drop_hint(local, gap).hover_index?;
        match self.strip_slots().get(index)? {
            StripSlot::Tab(tab) if self.tab != Some(*tab) => Some(*tab),
            _ => None,
        }
    }

    /// The tab a tab arriving at strip `index` goes before (None: last).
    pub(crate) fn strip_before(&self, index: usize) -> Option<u64> {
        tab_families::tab_from(&self.strip_slots(), index)
    }

    /// Wait for tab `tab` moving here from another window, then place it
    /// before `before` and show it (TerminalApplication.move_workspace).
    pub(crate) fn expect_tab(&mut self, tab: u64, before: Option<u64>) {
        self.tab_strip.arrival = Some((tab, before, std::time::Instant::now()));
    }

    pub(crate) fn finish_tab_arrival(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let Some((tab, before, since)) = self.tab_strip.arrival else { return Ok(()) };
        if !self.state.tabs.contains_key(&tab) || !self.state.order.contains(&tab) {
            if since.elapsed() > std::time::Duration::from_secs(10) {
                self.tab_strip.arrival = None;
            }
            return Ok(());
        }
        self.tab_strip.arrival = None;
        self.claim_created_tab(tab, cx);
        self.place_tab_before(tab, before)?;
        self.select(Some(tab))?;
        if let Some(member) = self.monitor.clone() {
            member.sync_family_for_tab(tab, self, cx);
        }
        self.reveal_tab = Some(tab);
        cx.notify();
        Ok(())
    }

    /// Moves `tab` before `before` (None: last) in the session's order;
    /// subtab families keep their order.
    pub(crate) fn place_tab_before(&mut self, tab: u64, before: Option<u64>) -> Result<()> {
        if self.state.subtabs.is_some() || before == Some(tab) {
            return Ok(());
        }
        let Some(order) = order_before(&self.state.order, tab, before) else { return Ok(()) };
        self.request(json!({"type":"workspace_edit","expected_revision":self.state.revision,"edit":{"op":"reorder","tabs":order}}))
    }

    /// Where a pane dropped on the strip lands: before this tab (None: at
    /// the end), while the strip shows its placeholder.
    pub(crate) fn incoming_before(&self) -> Option<Option<u64>> {
        let index = self.tab_strip.incoming?;
        Some(self.strip_before(index))
    }

    /// The dragged tab's offset from its slot: under the pointer, where
    /// the pointer is on the strip or in the reorder band below it.
    pub(super) fn tab_lift(&self, window: &Window) -> Option<f32> {
        let pointer = self.tab_pointer(window);
        let in_band = self.tab_strip.touch.as_ref().is_some_and(|touch| touch.dragging)
            || in_reorder_band(pointer, window.viewport_size(), self.tab_bar_height());
        self.tab_strip.lift(in_band, || self.tab_lift_at(pointer))
    }

    /// [`Self::tab_lift`] with the pointer at `pointer`.
    pub(crate) fn tab_lift_at(&self, pointer: Point<Pixels>) -> Option<f32> {
        let press = self.tab_press.as_ref()
            .filter(|press| self.dragging_tab == Some(press.id))?;
        let scroll = self.lists.get("tab-strip", true).handle().offset().x;
        Some(f32::from(pointer.x - press.x + press.scroll - scroll))
    }

    pub(super) fn update_tab_drag_target(&mut self, id: u64, x: Pixels, now: std::time::Instant) {
        let bounds = self.tab_hit_bounds.borrow();
        let Some(&(first_tab, first)) = bounds.first() else { return };
        // A monitor window's empty subtabs stand for their family, so a tab
        // can move past them.
        let order: Vec<_> = if self.monitor.is_some() {
            self.strip_slots().into_iter().map(StripSlot::anchor).collect()
        } else {
            bounds.iter().map(|(id, _)| *id).collect()
        };
        let leading = order.iter().position(|&id| id == first_tab).unwrap_or(0) as f32;
        let first = f32::from(first.left()) - leading * (self.tab_strip.layout.get().1 + tab_strip::TAB_GAP);
        // The settled width: the first tab may still grow, or be dragged away.
        self.tab_drag.update(&order, id, f32::from(x) - first, self.tab_strip.layout.get().1, now);
    }

    /// Where the drag's pointer is: the strip's finger, else the mouse.
    fn tab_pointer(&self, window: &Window) -> Point<Pixels> {
        self.tab_strip.touch.as_ref().filter(|t| t.dragging).map_or_else(|| window.mouse_position(), |t| t.point)
    }

    /// The tabs the strip shows, in order (TerminalTabBar.present_tabs).
    fn strip_tabs(&mut self) -> Vec<tab_families::StripTab> {
        let mut remembered = std::mem::take(&mut self.tab_strip.remembered);
        let tabs = self.present_tabs(&mut remembered);
        self.tab_strip.remembered = remembered;
        tabs
    }

    fn present_tabs(&self, remembered: &mut BTreeMap<u64, u64>) -> Vec<tab_families::StripTab> {
        if let Some(tab) = self.tab_strip.tear_tab {
            return tab_families::present(&[tab], None, Some(tab), false, remembered);
        }
        let listed = if self.presentation.is_some() || self.monitor.is_some() { self.visible_tabs() } else { Cow::Borrowed(&self.state.order[..]) };
        tab_families::present(&listed, self.state.subtabs.as_ref(), self.tab, self.monitor.is_some(), remembered)
    }

    /// The tab ids in strip order, as the next render shows them.
    pub(crate) fn strip_order(&self) -> Vec<u64> {
        self.present_tabs(&mut self.tab_strip.remembered.clone()).into_iter().map(|t| t.id).collect()
    }

    /// A tab was dropped elsewhere: its slot stays closed until it leaves.
    fn hold_dropped_away(&mut self, tab: u64, cx: &mut Context<Self>) {
        self.tab_motion.hold_away(tab, std::time::Instant::now());
        cx.spawn(async move |ui, cx| {
            cx.background_executor().timer(tab_motion::LEAVE_HOLD).await;
            let _ = ui.update(cx, |_, cx| cx.notify());
        }).detach();
    }

    /// The order a drop is held in. A monitor window's empty subtabs count, as
    /// they do during the drag.
    fn dropped_order(&self) -> Vec<u64> {
        if self.monitor.is_some() {
            self.strip_slots().into_iter().map(StripSlot::anchor).collect()
        } else {
            self.strip_order()
        }
    }

    /// TabStrip.commit_drag: the dropped tab settles into its slot, and the
    /// strip keeps that order until the server's reorder arrives (6 s at most).
    pub(crate) fn hold_dropped_order(&mut self, dropped: u64, lifted: f32, cx: &mut Context<Self>) {
        let order = self.dropped_order();
        let now = std::time::Instant::now();
        self.tab_drag.settle(&order, dropped, lifted, now);
        self.tab_strip.dropped = Some((order, now));
        cx.spawn(async move |ui, cx| {
            cx.background_executor().timer(COMMIT_HOLD).await;
            let _ = ui.update(cx, |_, cx| cx.notify());
        }).detach();
    }

    pub(super) fn reset_session_tab_strip(&mut self, preview_switch: bool) {
        if let Some(pending) = self.tab_strip.family_reorder.take() {
            self.connection.client.cancel_request(pending.ticket);
        }
        let carrying = preview_switch && self.dragging_tab.is_some();
        self.tab_strip.switch_workspace(carrying);
        self.tab_motion = Default::default();
        self.tab_hit_bounds = Default::default();
        self.hovered_tab = None;
        self.reveal_tab = None;
        let grab = self.tab_drag.grab;
        self.tab_drag = Default::default();
        if carrying {
            self.tab_drag.grab = grab;
        } else {
            self.dragging_tab = None;
            self.tab_press = None;
        }
    }

    pub(crate) fn cancel_tab_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // TerminalApplication.cancel_drag: the tab stays; hints and the preview go at once.
        cx.stop_active_drag(window);
        self.dragging_tab = None;
        self.tab_strip.window_drag = false;
        self.tab_drag = Default::default();
        self.restore_tab_drag_previews(cx);
        pane_drag::window_drop::clear(cx);
        tab_preview::hide(cx);
        live_tear::close(cx);
        self.tab_press = None;
        self.tab_strip.empty_drag = None;
    }

    /// Once no tab is dragged: ends the drag's preview, and its slides once
    /// the dropped order is no longer held.
    pub(crate) fn settle_tab_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = std::time::Instant::now();
        if !cx.has_active_drag() && !self.tab_strip.touch.as_ref().is_some_and(|t| t.dragging) {
            if self.dragging_tab.take().is_some() {
                // The preview and Sessions hint are app-wide. A repaint of an
                // idle sibling must leave the dragging window's preview alone.
                self.restore_tab_drag_previews(cx);
                tab_preview::hide(cx);
                live_tear::close(cx);
                pane_drag::window_drop::clear(cx);
            }
            self.tab_strip.window_drag = false;
            self.tab_strip.empty_drag = None;
            self.tab_strip.spring_hover = None;
            self.tab_strip.session_hover = None;
            let held = self.tab_strip.dropped.as_ref()
                .is_some_and(|(order, since)| now.saturating_duration_since(*since) < COMMIT_HOLD && *order == self.dropped_order());
            if !held {
                if let Some((mut order, _)) = self.tab_strip.dropped.take() {
                    let tabs = self.strip_order();
                    order.retain(|id| tabs.contains(id));
                    self.tab_motion.finish_drag(&order, &self.tab_drag, now);
                }
                self.tab_drag = Default::default();
            }
        }
        if self.tab_drag.animating(now) {
            window.request_animation_frame();
        }
    }

    /// Hovering a dragged tab over a Sessions panel (`SessionPanelDrag.update`).
    pub(super) fn update_tab_sessions_drop(&mut self, id: u64, position: Point<Pixels>, win: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.tab_strip.empty_drag.is_some() {
            return false;
        }
        let Some(target) = self.sessions_drop_at(position, self.tab_strip.window_drag, win, cx) else {
            mod_panel::set_sessions_drop_hint(None, cx);
            self.tab_strip.session_hover = None;
            return false;
        };
        pane_drag::window_drop::clear(cx);
        tab_preview::conceal(cx);
        live_tear::conceal(cx);
        self.tab_strip.spring_hover = None;
        let source = self.session_group().to_owned();
        if !self.tab_strip.enter_sessions_target(&target.server, &source) {
            mod_panel::set_sessions_drop_hint(None, cx);
            return true;
        }
        mod_panel::set_sessions_drop_hint(Some(target.clone()), cx);
        let row = (!target.session.is_empty() && target.session != self.workspace).then_some(target.session);
        if row.as_ref() != self.tab_strip.session_hover.as_ref().map(|(s, _)| s) {
            self.tab_strip.session_hover = row.map(|s| (s, std::time::Instant::now()));
            if let Some(hover) = self.tab_strip.session_hover.clone() {
                cx.spawn_in(win, async move |view, cx| {
                    cx.background_executor().timer(std::time::Duration::from_millis(500)).await;
                    let _ = view.update_in(cx, |ui, win, cx| {
                        if ui.dragging_tab != Some(id) || ui.tab_strip.session_hover.as_ref() != Some(&hover) {
                            return;
                        }
                        let result = ui.preview_tab_session(hover.0);
                        ui.result(result, cx);
                        Desktop::request_redraw(win);
                        cx.notify();
                    });
                })
                .detach();
            }
        }
        true
    }

    pub(super) fn preview_tab_session(&mut self, target: String) -> Result<()> {
        if self.tab_strip.carried.is_none() && let Some(tab) = self.dragging_tab {
            self.tab_strip.carried = self.snapshot_tab(tab);
        }
        self.tab_strip.session_origin.get_or_insert_with(|| self.workspace.clone());
        if self.tab_strip.session_origin.as_deref() == Some(&self.workspace) && self.tab_strip.spring_origin.is_none() {
            self.tab_strip.spring_origin = self.tab;
        }
        self.drag_switch_to(target)
    }

    /// Releasing a dragged tab over a Sessions panel (`SessionPanelDrag.finish`).
    pub(crate) fn finish_tab_sessions_drop(
        &mut self,
        tab: u64,
        position: Point<Pixels>,
        win: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        mod_panel::set_sessions_drop_hint(None, cx);
        self.tab_strip.session_hover = None;
        if self.tab_strip.empty_drag.is_some() {
            return false;
        }
        let Some(target) = self.sessions_drop_at(position, self.tab_strip.window_drag, win, cx) else {
            return false;
        };
        if target.server.is_empty() || target.server != self.session_group() {
            self.restore_tab_drag_previews(cx);
            return true;
        }
        self.tab_strip.carried = None;
        let origin = self.tab_strip.session_origin.take().unwrap_or_else(|| self.workspace.clone());
        self.tab_strip.spring_origin = None;
        let destination = (!target.session.is_empty()).then_some(target.session);
        if self.tab_drag.away && destination.as_ref() != Some(&self.workspace) {
            self.hold_dropped_away(tab, cx);
        }
        if self.drag_switches.is_empty() {
            self.drop_tab_on_session(tab, origin, destination, win, cx);
        } else {
            // A preview switch still in flight reaches the server first. Sent
            // now, the transfer would leave from that session instead.
            self.after_drag_switches(None, win, move |ui, win, cx| ui.drop_tab_on_session(tab, origin, destination, win, cx), cx);
        }
        true
    }

    /// Spring-loaded sibling tab switch during a `DraggedTab` drag along its own bar.
    pub(super) fn track_tab_drag_spring(&mut self, id: u64, position: Point<Pixels>, win: &mut Window, cx: &mut Context<Self>) {
        if self.tab_strip.empty_drag.is_some() {
            self.tab_strip.spring_hover = None;
            return;
        }
        let hit = self
            .tab_hit_bounds
            .borrow()
            .iter()
            .find(|(tab, bounds)| *tab != id && Some(*tab) != self.tab && bounds.contains(&position))
            .map(|(tab, _)| *tab);
        if hit == self.tab_strip.spring_hover.map(|(tab, _)| tab) {
            return;
        }
        self.tab_strip.spring_hover = hit.map(|tab| (tab, std::time::Instant::now()));
        let Some(hover) = self.tab_strip.spring_hover else { return };
        cx.spawn_in(win, async move |view, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(500)).await;
            let _ = view.update_in(cx, |ui, win, cx| {
                if ui.dragging_tab != Some(id)
                    || ui.tab_strip.spring_hover != Some(hover)
                    || !ui.visible_tabs().contains(&hover.0)
                {
                    return;
                }
                if ui.tab_strip.session_origin.as_deref().is_none_or(|ws| ws == ui.workspace) {
                    ui.tab_strip.spring_origin.get_or_insert_with(|| ui.tab.unwrap_or(id));
                }
                ui.tab_strip.spring_hover = None;
                let result = ui.select(Some(hover.0));
                ui.result(result, cx);
                Desktop::request_redraw(win);
                cx.notify();
            });
        })
        .detach();
    }

    /// The same hover over another window's strip (`TerminalApplication._hover_tab`):
    /// `over` is that window and the tab under the pointer there.
    pub(super) fn track_far_tab_spring(&mut self, id: u64, over: Option<(gpui::WindowHandle<Desktop>, Option<u64>)>, win: &Window, cx: &mut Context<Self>) {
        if let Some((window, _)) = over && self.tab_strip.far_origin.is_some_and(|(origin, _)| origin != window) {
            self.restore_far_tab(cx);
        }
        let hit = over.and_then(|(window, tab)| Some((window, tab?)));
        if hit == self.tab_strip.far_hover.map(|(window, tab, _)| (window, tab)) {
            return;
        }
        self.tab_strip.far_hover = hit.map(|(window, tab)| (window, tab, std::time::Instant::now()));
        let Some(hover) = self.tab_strip.far_hover else { return };
        cx.spawn_in(win, async move |view, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(500)).await;
            let _ = view.update(cx, |ui, cx| {
                if ui.dragging_tab != Some(id) || ui.tab_strip.far_hover != Some(hover) {
                    return;
                }
                ui.tab_strip.far_hover = None;
                let (window, tab, _) = hover;
                let shown = window.update(cx, |target, win, cx| {
                    if !target.visible_tabs().contains(&tab) {
                        return None;
                    }
                    let shown = target.tab;
                    let result = target.select(Some(tab));
                    target.result(result, cx);
                    Desktop::request_redraw(win);
                    cx.notify();
                    shown
                }).ok().flatten();
                if let Some(shown) = shown {
                    ui.tab_strip.far_origin.get_or_insert((window, shown));
                }
            });
        })
        .detach();
    }

    /// A drop that waited for its own session: a join keeps the hovered tab.
    fn end_far_tab(&mut self, far: Option<(gpui::WindowHandle<Desktop>, u64)>, joined: bool, cx: &mut Context<Self>) {
        if !joined && far.is_some() {
            // A drag begun meanwhile keeps its own hovered window.
            let later = std::mem::replace(&mut self.tab_strip.far_origin, far);
            let hover = self.tab_strip.far_hover;
            self.restore_far_tab(cx);
            self.tab_strip.far_origin = later;
            self.tab_strip.far_hover = hover;
        }
    }

    /// Another window's strip shows the tab it had before this drag hovered it.
    fn restore_far_tab(&mut self, cx: &mut Context<Self>) {
        self.tab_strip.far_hover = None;
        let Some((window, tab)) = self.tab_strip.far_origin.take() else { return };
        cx.defer(move |cx| {
            let _ = window.update(cx, |ui, win, cx| {
                if ui.tab != Some(tab) && ui.visible_tabs().contains(&tab) {
                    let result = ui.select(Some(tab));
                    ui.result(result, cx);
                    Desktop::request_redraw(win);
                    cx.notify();
                }
            });
        });
    }

    /// Restores any tab or session preview opened while hovering during a tab drag.
    pub(crate) fn restore_tab_drag_previews(&mut self, cx: &mut Context<Self>) {
        mod_panel::set_sessions_drop_hint(None, cx);
        self.restore_far_tab(cx);
        self.tab_strip.spring_hover = None;
        self.tab_strip.session_hover = None;
        self.tab_strip.empty_drag = None;
        let tab = self.tab_strip.spring_origin.take();
        self.tab_strip.carried = None;
        let session = self.tab_strip.session_origin.take();
        if session.as_deref().is_none_or(|ws| ws == self.workspace) {
            if let Some(tab) = tab && self.tab != Some(tab) && self.visible_tabs().contains(&tab) {
                let result = self.select(Some(tab));
                self.result(result, cx);
            }
        } else if let (Some(ws), Some(tab)) = (&session, tab) {
            // The topology handler validates and selects this tab after the switch.
            self.session_tabs.insert(ws.clone(), tab);
        }
        if let Some(ws) = session
            && self.drag_switches.last().map_or(self.workspace.as_str(), |(_, target)| target.as_str()) != ws
        {
            let result = self.drag_switch_to(ws);
            self.result(result, cx);
        }
    }

    /// Over this strip, while a Sessions preview shows another session, the
    /// carried tab shows the slot it would take there. Elsewhere, or before
    /// the preview lands, none.
    fn track_previewed_slot(&mut self, over_strip: bool, caption: &str, at: Point<Pixels>) {
        let docks = over_strip
            && docks_into_preview(self.tab_strip.session_origin.as_deref(), &self.workspace, !self.drag_switches.is_empty());
        let gap = self.tab_strip.previewed_slot.as_ref().map(|(index, _)| *index);
        self.tab_strip.previewed_slot = docks.then(|| (self.strip_drop_hint(at, gap).index, caption.to_owned()));
    }

    /// A release at `at` on this strip during a landed Sessions preview:
    /// the tab's origin and the tab it goes before (None: last).
    fn previewed_dock(&self, at: Point<Pixels>) -> Option<(String, Option<u64>)> {
        if self.tab_strip.empty_drag.is_some() || self.tab_strip.window_drag {
            return None;
        }
        let origin = self.tab_strip.session_origin.as_deref()?;
        if !docks_into_preview(Some(origin), &self.workspace, !self.drag_switches.is_empty()) {
            return None;
        }
        let gap = self.tab_strip.previewed_slot.as_ref().map(|(index, _)| *index);
        let index = self.strip_drop_hint(at, gap).index;
        Some((origin.to_owned(), self.strip_before(index)))
    }

    /// The dragged tab's session while a Sessions preview, or a preview
    /// switch still in flight, shows another one here. A drop into another
    /// window reads this window's session (`move_tab_to_strip`,
    /// `snapshot_tab`) and the server moves a whole tab from the attached one.
    fn origin_hidden_by_preview(&self) -> Option<String> {
        preview_hides_origin(self.tab_strip.session_origin.as_deref(), &self.workspace, !self.drag_switches.is_empty())
    }

    /// Runs `land` once every preview switch has arrived, with the
    /// topology shown, and this window shows `session` when given. Gives up
    /// after 10 s or a reconnect, leaving the tab where it is.
    fn after_drag_switches(
        &mut self,
        session: Option<String>,
        win: &Window,
        land: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let generation = self.connection_generation;
        cx.spawn_in(win, async move |view, cx| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            let mut land = Some(land);
            while std::time::Instant::now() < deadline {
                cx.background_executor().timer(std::time::Duration::from_millis(25)).await;
                let done = view.update_in(cx, |ui, win, cx| {
                    if ui.connection_generation != generation {
                        return true;
                    }
                    if !switches_settled(&ui.workspace, session.as_deref(), ui.workspace_topology_ready, !ui.drag_switches.is_empty()) {
                        return false;
                    }
                    if let Some(land) = land.take() {
                        land(ui, win, cx);
                    }
                    true
                });
                if !matches!(done, Ok(false)) {
                    return;
                }
            }
        })
        .detach();
    }

    /// Clears saved spring/session preview origins when a drop keeps its destination.
    pub(crate) fn keep_tab_drag_destination(&mut self, cx: &mut Context<Self>) {
        mod_panel::set_sessions_drop_hint(None, cx);
        self.tab_strip.far_hover = None;
        self.tab_strip.far_origin = None;
        self.tab_strip.spring_hover = None;
        self.tab_strip.spring_origin = None;
        self.tab_strip.session_hover = None;
        self.tab_strip.carried = None;
        self.tab_strip.session_origin = None;
        self.tab_strip.empty_drag = None;
    }

    /// TerminalApplication.update_drag with `window_drag`: the window moves
    /// so the grabbed point of its only tab stays under the pointer, which
    /// stays in its slot; the window beneath shows where it would join.
    fn carry_window(&mut self, tab: u64, title: &str, position: Point<Pixels>, win: &mut Window, cx: &mut Context<Self>) {
        let Some(grab) = self.tab_press.as_ref().map(|press| press.detached_grab) else { return };
        let units = 1. / win.logical_units_per_point();
        win.move_window_to(win.bounds().origin + (position - grab) * units);
        self.cross_window_tab_motion(tab, None, title, position, true, win, cx);
    }

    /// TabStrip.commit_drag for a mouse release on the strip, its gaps and
    /// controls, or the reorder band below it: the tab takes the slot it was
    /// dragged over. A Sessions panel there still takes the tab first.
    fn finish_tab_reorder(&mut self, tab: u64, at: Point<Pixels>, win: &mut Window, cx: &mut Context<Self>) {
        if self.tab_strip.window_drag {
            self.finish_window_drag(at, win, cx);
            return;
        }
        // Read before the drag and its session preview are cleared.
        let lifted = self.tab_lift_at(at);
        let own = self.tab_strip.empty_drag.is_none()
            && self.tab_strip.session_origin.as_deref().is_none_or(|ws| ws == self.workspace);
        let docked = self.previewed_dock(at);
        self.tab_strip.previewed_slot = None;
        self.dragging_tab = None;
        cx.stop_active_drag(win);
        tab_preview::hide(cx);
        live_tear::close(cx);
        pane_drag::window_drop::clear(cx);
        if self.finish_tab_sessions_drop(tab, at, win, cx) {
            self.tab_drag = Default::default();
            return;
        }
        if let Some((origin, before)) = docked {
            // TerminalApplication DOCKED → _dock_tab: the revealed session's
            // strip takes the tab at that slot and stays on screen.
            self.keep_tab_drag_destination(cx);
            self.tab_drag = Default::default();
            self.expect_tab(tab, before);
            let destination = self.workspace.clone();
            self.drop_tab_on_session(tab, origin, Some(destination), win, cx);
            return;
        }
        if self.tab_drag.away {
            // Released on its way back, before another move.
            self.update_tab_drag_target(tab, at.x, std::time::Instant::now());
        }
        let target = self.tab_drag.target.filter(|target| own && *target != tab);
        self.restore_tab_drag_previews(cx);
        match (target, lifted) {
            (Some(target), Some(lifted)) => {
                let result = self.reorder_tab(tab, target);
                if result.is_ok() {
                    self.hold_dropped_order(tab, lifted, cx);
                } else {
                    self.tab_drag = Default::default();
                }
                self.result(result, cx);
            }
            _ => self.tab_drag = Default::default(),
        }
    }

    /// Complete the source window's mouse drag exactly once, including a
    /// release over an occluding canvas or outside every application window.
    /// A detaching release keeps the live tear-off window; any other result
    /// closes it.
    fn finish_tab_drop(&mut self, tab: u64, at: Point<Pixels>, outside: bool, win: &mut Window, cx: &mut Context<Self>) {
        self.dragging_tab = None;
        self.tab_strip.previewed_slot = None;
        cx.stop_active_drag(win);
        pane_drag::window_drop::clear(cx);
        let empty = self.tab_strip.empty_drag;
        let mut detach = false;
        let mut hidden = None;
        if !self.finish_tab_sessions_drop(tab, at, win, cx) {
            if outside && let Some(origin) = self.origin_hidden_by_preview() {
                // Another window's strip or canvas, or the desktop, takes the
                // tab only from its own session: return there first.
                let carried = self.tab_strip.carried.clone();
                let press = self.tab_press.take().map(|press| press.detached_grab);
                // Over the desktop the chip stays under the pointer until the
                // torn-off window replaces it; a join drops it.
                let preview = empty.is_none().then(|| self.take_preview(cx)).flatten();
                // The drop below still joins the tab hovered in the other window.
                let far = self.tab_strip.far_origin.take();
                self.restore_tab_drag_previews(cx);
                self.commit_live_tear(tab, false, cx);
                tab_preview::hide(cx);
                self.after_drag_switches(Some(origin), win, move |ui, win, cx| {
                    // A drag begun meanwhile keeps its own carried tab.
                    let later = std::mem::replace(&mut ui.tab_strip.carried, carried);
                    let joined = ui.cross_window_tab_drop(tab, empty, at, win, cx);
                    ui.tab_strip.carried = later;
                    ui.end_far_tab(far, joined, cx);
                    if empty.is_none() { ui.hold_dropped_away(tab, cx); }
                    if !joined && empty.is_none() {
                        ui.detach_released_tab(tab, Some(at), preview, press, win, cx);
                    }
                    cx.notify();
                }, cx);
                return;
            }
            let joined = if outside {
                self.cross_window_tab_drop(tab, empty, at, win, cx)
            } else {
                empty.is_none() && self.merge_tab_into_own_canvas(tab, at, win, cx)
            };
            if joined {
                self.keep_tab_drag_destination(cx);
            } else {
                // Releases above this are reorders (`TabRelease::Reorder`).
                detach = empty.is_none() && (outside || self.on_canvas(at, win));
                hidden = self.origin_hidden_by_preview();
                self.restore_tab_drag_previews(cx);
            }
            if self.tab_drag.away && (joined || detach) {
                self.hold_dropped_away(tab, cx);
            }
        }
        // Before the normal detach, so a still deferred live open never
        // becomes a second window.
        if !self.commit_live_tear(tab, detach, cx) && detach {
            match release_detach(hidden) {
                ReleaseDetach::Now => self.detach_tab(tab, Some(at), win, cx),
                // The shown state is the previewed session's, which lacks the
                // tab: detach from its own session once it is back.
                ReleaseDetach::After(origin) => {
                    let press = self.tab_press.take().map(|press| press.detached_grab);
                    let preview = self.take_preview(cx);
                    self.after_drag_switches(Some(origin), win, move |ui, win, cx| {
                        ui.hold_dropped_away(tab, cx);
                        ui.detach_released_tab(tab, Some(at), preview, press, win, cx);
                        cx.notify();
                    }, cx);
                }
            }
        }
        tab_preview::hide(cx);
        self.tab_press = None;
    }

    /// The mouse released a window carried by its only tab: over a Sessions
    /// panel or another window the tab moves/joins; elsewhere the window stays.
    pub(crate) fn finish_window_drag(&mut self, position: Point<Pixels>, win: &mut Window, cx: &mut Context<Self>) {
        if !self.tab_strip.window_drag {
            return;
        }
        let Some(tab) = self.dragging_tab.take() else {
            self.tab_strip.window_drag = false;
            return;
        };
        cx.stop_active_drag(win);
        tab_preview::hide(cx);
        live_tear::close(cx);
        let on_sessions = self.finish_tab_sessions_drop(tab, position, win, cx);
        self.tab_strip.window_drag = false;
        if on_sessions {
            return;
        }
        if let Some(origin) = self.origin_hidden_by_preview() {
            // As in `finish_tab_drop`: the window first shows its own session again.
            let carried = self.tab_strip.carried.clone();
            let far = self.tab_strip.far_origin.take();
            self.restore_tab_drag_previews(cx);
            self.after_drag_switches(Some(origin), win, move |ui, win, cx| {
                let later = std::mem::replace(&mut ui.tab_strip.carried, carried);
                let joined = ui.cross_window_tab_drop(tab, None, position, win, cx);
                ui.tab_strip.carried = later;
                ui.end_far_tab(far, joined, cx);
                cx.notify();
            }, cx);
            return;
        }
        if !self.cross_window_tab_drop(tab, None, position, win, cx) {
            self.restore_tab_drag_previews(cx);
        } else {
            self.keep_tab_drag_destination(cx);
        }
    }

    /// TabStrip._process_body: a tab dragged within 32 pt of either end of
    /// the strip scrolls it that way at 500 pt/s, and keeps choosing its slot.
    fn autoscroll_drag(&mut self, strip: &elastic::ElasticList, window: &mut Window, now: std::time::Instant) {
        let last = self.tab_strip.autoscroll.take();
        if self.tab_strip.window_drag || self.tab_drag.away {
            return;
        }
        let pointer = self.tab_pointer(window);
        let Some(id) = self.dragging_tab.filter(|_| pointer.y >= px(0.) && pointer.y < px(self.tab_bar_height())) else { return };
        let handle = strip.handle();
        let viewport = handle.bounds();
        let x = f32::from(pointer.x - viewport.left());
        let direction = tab_strip::autoscroll_direction(x, f32::from(viewport.size.width));
        if direction == 0. {
            return;
        }
        let dt = last.map_or(0., |t| now.saturating_duration_since(t).as_secs_f32().min(0.1));
        let mut offset = handle.offset();
        let before = offset.x;
        offset.x = px(-(-f32::from(before) + direction * AUTOSCROLL_SPEED * dt).clamp(0., f32::from(handle.max_offset().x)));
        handle.set_offset(offset);
        self.tab_strip.autoscroll = Some(now);
        window.request_animation_frame();
        // The tabs moved on screen with the strip; their slots follow at once.
        let mut bounds = self.tab_hit_bounds.borrow_mut();
        for (_, b) in bounds.iter_mut() {
            b.origin.x += offset.x - before;
        }
        drop(bounds);
        self.update_tab_drag_target(id, pointer.x, now);
    }

    /// TabStripNavigation's ‹ › after the + button: each scrolls the strip by
    /// 70 % of its width, greyed at its end.
    fn scroll_buttons(&self, strip: &elastic::ElasticList, cx: &mut Context<Self>) -> Div {
        let handle = strip.handle();
        let scrolled = -f32::from(handle.offset().x);
        let limit = f32::from(handle.max_offset().x);
        let buttons = [("‹", "Scroll tabs left", scrolled <= 0., -1.), ("›", "Scroll tabs right", scrolled >= limit - 1., 1.)];
        div().flex_none().flex().h_full().ml(px(4.)).children(buttons.into_iter().map(|(glyph, label, disabled, sign)| {
            let strip = strip.clone();
            div()
                .id(SharedString::from(format!("tab-scroll-{glyph}")))
                .role(Role::Button)
                .aria_label(self.label(label))
                .tooltip(hint(self.label(label)))
                .w(px(NAVIGATION_BUTTON_WIDTH))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(16.))
                .text_color(rgb(0xdfdfdf))
                .when(disabled, |d| d.opacity(0.4))
                .when(!disabled, |d| {
                    d.cursor_pointer().map(action_surface).on_click(cx.listener(move |_, _, _, cx| {
                        let handle = strip.handle();
                        let width = f32::from(handle.bounds().size.width);
                        let limit = f32::from(handle.max_offset().x);
                        let mut offset = handle.offset();
                        offset.x = px(-(-f32::from(offset.x) + sign * width * 0.7).clamp(0., limit));
                        handle.set_offset(offset);
                        cx.notify();
                    }))
                })
                .child(glyph)
        }))
    }
}

/// A drag starts only from the strip it was pressed in. A session switch
/// can land between the press and the drag threshold, before the strip is
/// drawn again: that press names a tab this session does not have.
fn tab_drag_starts(drag_workspace: &str, workspace: &str, has_tab: bool) -> bool {
    drag_workspace == workspace && has_tab
}

/// The drag GPUI carries for a press: a stale one shows nothing, and no
/// handler takes it (`dragging_tab` stays unset).
fn inert_unless(live: bool, drag: &DraggedTab) -> DraggedTab {
    let mut drag = drag.clone();
    // `DraggedTab::render` draws nothing for a carried window.
    drag.carries_window |= !live;
    drag
}

/// [`Desktop::origin_hidden_by_preview`]: the origin, unless this window
/// already shows it with no preview switch in flight.
fn preview_hides_origin(origin: Option<&str>, workspace: &str, switches_in_flight: bool) -> Option<String> {
    origin.filter(|origin| *origin != workspace || switches_in_flight).map(str::to_owned)
}

/// Whether a tab carried over this window's strip docks into the session a
/// Sessions preview shows. Graffitty treats the revealed host as another
/// presentation, so its bar is DOCKED, not REORDER. Only once the preview has
/// landed: while a switch is in flight the strip may still be the origin's.
fn docks_into_preview(origin: Option<&str>, workspace: &str, switches_in_flight: bool) -> bool {
    !switches_in_flight && !workspace.is_empty() && origin.is_some_and(|origin| origin != workspace)
}

/// When a detaching release opens the tab's window.
#[derive(Debug, PartialEq)]
enum ReleaseDetach {
    /// This window shows the tab's session.
    Now,
    /// A Sessions preview shows another session here: once this window
    /// shows the named origin again.
    After(String),
}

/// [`ReleaseDetach`] from [`Desktop::origin_hidden_by_preview`], read before
/// the release restores the preview.
fn release_detach(hidden_origin: Option<String>) -> ReleaseDetach {
    hidden_origin.map_or(ReleaseDetach::Now, ReleaseDetach::After)
}

/// Whether a deferred drop may run ([`Desktop::after_drag_switches`]).
fn switches_settled(workspace: &str, session: Option<&str>, topology_ready: bool, switches_in_flight: bool) -> bool {
    !switches_in_flight && topology_ready && session.is_none_or(|session| session == workspace)
}

/// TabStrip._update_close_visibility: none below the 32 pt minimum; touch
/// compact tabs only when selected with room beside the number; a centred
/// close only on the selected tab (hover shows it elsewhere); otherwise on
/// the selected or hovered (`reserved`) tab. `text_width` is the number's
/// width on a compact tab, `None` on a tab with a title.
fn shows_close(tab_width: f32, text_width: Option<f32>, touch: bool, selected: bool, reserved: bool) -> bool {
    match text_width {
        _ if tab_width < 32. => false,
        Some(text) if touch => selected && tab_width >= text + TOUCH_CLOSE_ROOM,
        Some(text) if text + 40. > tab_width => selected,
        _ => reserved,
    }
}

#[cfg(target_os = "macos")]
thread_local! {
    /// The desktops waiting for tab bar presses, by their window's view.
    static BAR_PRESSES: std::cell::RefCell<Vec<(usize, async_channel::Sender<()>)>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(target_os = "macos")]
#[unsafe(no_mangle)]
extern "C" fn gft_tab_bar_pressed(view: *mut std::ffi::c_void) {
    BAR_PRESSES.with_borrow_mut(|desktops| {
        desktops.retain(|(_, press)| !press.is_closed());
        for (_, press) in desktops.iter().filter(|(owner, _)| *owner == view as usize) {
            let _ = press.try_send(());
        }
    });
}

/// Types into the terminal after a press on the tab bar, as after a press on a
/// pane. Menus, dialogs and text fields keep the keyboard.
#[cfg(target_os = "macos")]
pub(super) fn listen_for_bar_presses(window: &Window, cx: &mut Context<Desktop>) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let Ok(RawWindowHandle::AppKit(view)) = HasWindowHandle::window_handle(window).map(|handle| handle.as_raw()) else {
        return;
    };
    let (press, presses) = async_channel::unbounded();
    let closing = press.clone();
    BAR_PRESSES.with_borrow_mut(|desktops| desktops.push((view.ns_view.as_ptr() as usize, press)));
    cx.on_release(move |_, _| { closing.close(); }).detach();
    cx.spawn_in(window, async move |ui, cx| {
        while presses.recv().await.is_ok() {
            // Each desktop of the window listens; only the one shown acts.
            let pressed = ui.update_in(cx, |ui, window, cx| {
                if !ui.background_server && (window.focused(cx).is_none() || ui.reading_messages(window)) {
                    ui.focus.focus(window, cx);
                    cx.notify();
                }
            });
            if pressed.is_err() { break; }
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "macos")]
    #[test]
    fn tab_strip_press_respects_command_drag() {
        unsafe extern "C" {
            fn gft_tab_strip_activates(in_bar: bool, flags: usize) -> bool;
        }
        const COMMAND: usize = 1 << 20;
        const SHIFT: usize = 1 << 17;
        unsafe {
            assert!(gft_tab_strip_activates(true, 0));
            assert!(gft_tab_strip_activates(true, SHIFT));
            assert!(!gft_tab_strip_activates(true, COMMAND | SHIFT));
            assert!(!gft_tab_strip_activates(false, 0));
        }
    }

    #[test]
    fn a_compact_touch_tab_shows_close_only_when_selected_with_room() {
        use super::{TOUCH_CLOSE_ROOM, shows_close};
        let number = 9.;
        let room = number + TOUCH_CLOSE_ROOM;
        assert!(room > 32.);
        // Tapping a narrow tab must select it, never close it.
        assert!(!shows_close(room - 0.5, Some(number), true, true, true));
        assert!(shows_close(room, Some(number), true, true, true));
        assert!(!shows_close(room, Some(number), true, false, false), "a resting tab has no close target");
        assert!(!shows_close(200., Some(number), true, false, true));
        // Wide tabs with a title: the selected one closes, others do not.
        assert!(shows_close(160., None, true, true, true));
        assert!(!shows_close(160., None, true, false, false));
        // Below the minimum nothing shows, on touch or with a mouse.
        for touch in [true, false] {
            assert!(!shows_close(31.9, None, touch, true, true));
            assert!(!shows_close(31.9, Some(number), touch, true, true));
        }
        // With a mouse the close sits over the number of the selected tab.
        assert!(shows_close(40., Some(number), false, true, true));
        assert!(!shows_close(40., Some(number), false, false, true));
        assert!(shows_close(60., Some(number), false, false, true));
    }

    use super::order_before;
    use graffitty_scene_core::tab_strip::{autoscroll_direction, drop_slot};

    #[test]
    fn releases_on_the_strip_and_the_band_below_it_reorder() {
        use super::{tab_release, TabRelease};
        use gpui::{point, px, size};
        let viewport = size(px(800.), px(600.));
        let bar = 42.;
        let at = |x: f32, y: f32| point(px(x), px(y));
        // A tab, a gap after the last tab, the + button and title area.
        for x in [60., 520., 700., 799.] {
            assert_eq!(tab_release(at(x, 20.), viewport, bar), TabRelease::Reorder);
        }
        // DETACH_DISTANCE below the bar, over occluding panes or docks.
        assert_eq!(tab_release(at(300., 42.), viewport, bar), TabRelease::Reorder);
        assert_eq!(tab_release(at(300., 89.9), viewport, bar), TabRelease::Reorder);
        assert_eq!(tab_release(at(300., 90.), viewport, bar), TabRelease::Canvas);
        assert_eq!(tab_release(at(300., 599.), viewport, bar), TabRelease::Canvas);
    }

    #[test]
    fn the_only_tab_stays_in_its_slot_while_the_window_moves() {
        let mut strip = super::TabStrip::default();
        strip.window_drag = true;
        for in_band in [true, false] {
            assert_eq!(strip.lift(in_band, || panic!("window movement is not a reorder")), Some(0.));
        }
        strip.window_drag = false;
        assert_eq!(strip.lift(true, || Some(-37.)), Some(-37.));
        assert_eq!(strip.lift(false, || Some(37.)), None);
    }

    #[test]
    fn releases_outside_the_window_never_reorder() {
        use super::{in_reorder_band, tab_release, TabRelease};
        use gpui::{point, px, size};
        let viewport = size(px(800.), px(600.));
        let at = |x: f32, y: f32| point(px(x), px(y));
        for p in [at(300., -1.), at(-1., 20.), at(800., 20.), at(300., 600.), at(872., 148.)] {
            assert!(!in_reorder_band(p, viewport, 42.));
            assert_eq!(tab_release(p, viewport, 42.), TabRelease::Outside);
        }
        // A hidden bar has no band: a release in the window joins or detaches.
        assert!(!in_reorder_band(at(300., 20.), viewport, 0.));
        assert_eq!(tab_release(at(300., 20.), viewport, 0.), TabRelease::Canvas);
    }

    #[test]
    fn a_detached_tab_keeps_the_press_offset_after_scrolling() {
        use gpui::px;
        // The tab starts 34 pt into the visible strip, pressed 21 pt from its left.
        assert_eq!(super::detached_x(px(55.), px(-166.), px(34.), px(-280.)), px(135.));
        assert_eq!(super::detached_x(px(335.), px(114.), px(314.), px(0.)), px(135.));
    }

    #[test]
    fn macos_title_controls_leave_drag_space_around_scrolled_tabs() {
        use gpui::{Bounds, point, px, size};
        let rect = |x, y, w, h| Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
        let children = [
            rect(162., 22., 56., 56.), rect(234., 0., 400., 84.),
            rect(648., 22., 56., 56.), rect(718., 0., 100., 84.),
        ];
        let tabs = [rect(0., 16., 120., 68.), rect(140., 16., 300., 68.), rect(446., 16., 300., 68.)];
        let targets = super::title_controls(&children, &tabs, false, 2.);
        assert_eq!(targets, [
            [81., 11., 28., 28.], [324., 11., 28., 28.],
            [117., 8., 103., 34.], [223., 8., 94., 34.],
        ]);
        let overflow = super::title_controls(&children, &tabs, true, 2.);
        assert_eq!(overflow[2], [359., 0., 50., 42.]);
    }

    #[test]
    fn macos_fullscreen_drops_the_traffic_light_gap_and_exiting_restores_it() {
        use super::strip_left_padding;
        assert_eq!(strip_left_padding(true, false, 0., 1.), 81.);
        assert_eq!(strip_left_padding(true, false, 0., 1.25), 81. * 1.25);
        assert_eq!(strip_left_padding(true, true, 0., 1.25), 8.);
        assert_eq!(strip_left_padding(true, false, 0., 1.25), 81. * 1.25, "exiting fullscreen");
        // Linux and Windows draw their own caption buttons beside the gap.
        assert_eq!(strip_left_padding(false, false, 96., 1.), 104.);
        assert_eq!(strip_left_padding(false, true, 0., 1.), 8.);
    }

    #[test]
    fn a_lone_tab_stops_moving_its_window_only_on_a_valid_sessions_target() {
        let mut strip = super::TabStrip::default();
        strip.window_drag = true;
        assert!(!strip.enter_sessions_target("", "local"));
        assert!(!strip.enter_sessions_target("peer", "local"));
        assert!(strip.window_drag);
        assert!(strip.enter_sessions_target("local", "local"));
        strip.switch_workspace(true);
        assert!(!strip.window_drag);
        assert_eq!(strip.lift(true, || Some(14.)), Some(14.));
    }

    #[test]
    fn session_preview_keeps_drag_origin_and_discards_old_strip_geometry() {
        let mut strip = super::TabStrip::default();
        strip.spring_origin = Some(12);
        strip.session_origin = Some("$1".into());
        strip.window_drag = true;
        strip.dropped = Some((vec![12], std::time::Instant::now()));
        strip.remembered.insert(4, 12);
        let old_layout = strip.layout.clone();
        old_layout.set((40., 120., 3));
        strip.switch_workspace(true);
        old_layout.set((0., 100., 2));
        assert_eq!(strip.layout.get(), (0., 0., 0));
        assert!(strip.remembered.is_empty() && strip.dropped.is_none());
        assert_eq!(strip.spring_origin, Some(12));
        assert_eq!(strip.session_origin.as_deref(), Some("$1"));
        assert!(strip.window_drag);
        strip.switch_workspace(false);
        assert!(strip.spring_origin.is_none() && strip.session_origin.is_none() && !strip.window_drag);
    }

    /// Over the revealed session's own strip a carried tab docks there.
    /// Its own session's strip still reorders, and nothing docks while the
    /// preview switch is in flight.
    #[test]
    fn a_tab_docks_into_the_strip_of_the_session_its_preview_reveals() {
        use super::docks_into_preview;
        assert!(docks_into_preview(Some("$1"), "$2", false), "the revealed session's strip");
        assert!(!docks_into_preview(Some("$1"), "$1", false), "its own strip reorders");
        assert!(!docks_into_preview(None, "$2", false), "no Sessions preview");
        assert!(!docks_into_preview(Some("$1"), "$2", true), "the preview has not landed");
        assert!(!docks_into_preview(Some("$1"), "", false), "no session shown");
    }

    /// A session switch between the press and the drag
    /// threshold leaves a press from the old strip; it starts no drag.
    #[test]
    fn a_drag_starts_only_from_the_strip_it_was_pressed_in() {
        assert!(super::tab_drag_starts("$1", "$1", true));
        assert!(!super::tab_drag_starts("$1", "$2", true), "the session switched before the threshold");
        assert!(!super::tab_drag_starts("$1", "$1", false), "the tab left meanwhile");
    }

    /// After a Sessions preview, a drop into another
    /// window waits until this window shows the tab's own session again, and
    /// a Sessions row drop waits for a preview switch still in flight.
    #[test]
    fn drops_wait_while_a_session_preview_hides_the_origin() {
        use super::{preview_hides_origin, switches_settled};
        assert_eq!(preview_hides_origin(Some("$1"), "$2", false).as_deref(), Some("$1"), "previewing $2");
        assert_eq!(preview_hides_origin(Some("$1"), "$1", true).as_deref(), Some("$1"), "a preview switch is in flight");
        assert_eq!(preview_hides_origin(Some("$1"), "$1", false), None, "no preview: the drop lands at once");
        assert_eq!(preview_hides_origin(None, "$2", true), None, "an empty-slot drag has no session origin");
        // The deferred cross-window drop lands on the origin, shown, with nothing in flight.
        assert!(!switches_settled("$2", Some("$1"), true, false), "still previewing");
        assert!(!switches_settled("$1", Some("$1"), false, false), "the origin's topology is not shown yet");
        assert!(!switches_settled("$1", Some("$1"), true, true), "another switch is queued");
        assert!(switches_settled("$1", Some("$1"), true, false));
        // A Sessions row drop needs only the switches to arrive.
        assert!(switches_settled("$2", None, true, false));
        assert!(!switches_settled("$2", None, true, true));
    }

    /// A tear-off released while a Sessions preview shows
    /// another session waits for the tab's own session; it is never sent
    /// against the previewed one (which silently dropped it).
    #[test]
    fn a_tear_off_after_a_session_preview_detaches_from_the_origin() {
        use super::{ReleaseDetach, preview_hides_origin, release_detach};
        assert_eq!(release_detach(preview_hides_origin(Some("$1"), "$2", false)), ReleaseDetach::After("$1".into()));
        assert_eq!(release_detach(preview_hides_origin(Some("$1"), "$1", true)), ReleaseDetach::After("$1".into()), "the switch back is in flight");
        assert_eq!(release_detach(preview_hides_origin(Some("$1"), "$1", false)), ReleaseDetach::Now);
        assert_eq!(release_detach(preview_hides_origin(None, "$1", false)), ReleaseDetach::Now, "no preview");
    }

    #[test]
    fn an_arriving_tab_goes_before_its_neighbour() {
        assert_eq!(order_before(&[1, 2, 3, 9], 9, Some(2)), Some(vec![1, 9, 2, 3]));
        assert_eq!(order_before(&[9, 1, 2], 9, None), Some(vec![1, 2, 9]));
        assert_eq!(order_before(&[1, 2, 9], 9, None), None);
        assert_eq!(order_before(&[1, 9, 2], 9, Some(2)), None);
    }

    #[test]
    fn an_arriving_tab_takes_stable_slots() {
        // Three 100 pt tabs (103 pt slots), no placeholder yet.
        assert_eq!(drop_slot(10., 3, 100., None).index, 0);
        assert_eq!(drop_slot(50., 3, 100., None).index, 1);
        assert_eq!(drop_slot(95., 3, 100., None).index, 1);
        assert_eq!(drop_slot(500., 3, 100., None).index, 3);
        // Over its own placeholder it stays; past it, tabs count one slot on.
        assert_eq!(drop_slot(150., 3, 100., Some(1)).index, 1);
        assert_eq!(drop_slot(215., 3, 100., Some(1)).index, 1);
        assert_eq!(drop_slot(300., 3, 100., Some(1)).index, 2);
        assert_eq!(drop_slot(400., 3, 100., Some(1)).index, 3);
    }

    #[test]
    fn a_tab_dragged_near_an_end_scrolls_that_way() {
        assert_eq!(autoscroll_direction(10., 400.), -1.);
        assert_eq!(autoscroll_direction(200., 400.), 0.);
        assert_eq!(autoscroll_direction(390., 400.), 1.);
    }

    #[test]
    fn selected_tab_backdrop_passes_through_scenery_wallpaper_and_root_fills() {
        use super::{full_window_scenery, selected_tab_backdrop};
        use gpui::{Rgba, rgb, rgba};

        let desktop_world = Rgba { a: 0.85, ..rgb(0x282c34) };
        let mobile_world = rgb(0x5c6572);

        // 3D scenery worlds mount full-window behind
        // the visible tab bar so the active tab opening stays transparent.
        assert!(full_window_scenery(true, true, true));
        assert!(!full_window_scenery(false, true, true));
        assert!(!full_window_scenery(true, false, true));
        assert!(!full_window_scenery(true, true, false));
        assert_eq!(selected_tab_backdrop(desktop_world, true, false), None);
        assert_eq!(selected_tab_backdrop(mobile_world, true, false), None);

        // Wallpaper / transparent backdrops (`a == 0`) and slid root fills
        // (`swipe != 0`) leave the tab bar transparent to avoid occlusion or double-blending.
        assert_eq!(selected_tab_backdrop(rgba(0), false, false), None);
        assert_eq!(selected_tab_backdrop(desktop_world, false, true), None);

        // Flat 2D / Flat 3D color mode matches the main workspace fill
        // (including mobile's tinted world fill, distinct from terminal panes).
        assert_eq!(selected_tab_backdrop(desktop_world, false, false), Some(desktop_world));
        assert_eq!(selected_tab_backdrop(mobile_world, false, false), Some(mobile_world));
    }
}
