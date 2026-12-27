//! Direct touch on the workspace.
//!
//! Every contact has one owner while it is down:
//! - **Workspace:** `scene-core`'s `TouchArena`, the recognizer Graffitty
//!   uses. It turns contacts into pointer presses, terminal scrolling,
//!   panning and pinch zoom.
//! - **Surface:** chrome the contact landed on (tab bar, docks, menus).
//!   GPUI's own touch recognizer drives it. Floating buttons and strip keys
//!   read their raw contacts in [`crate::touch`].
//!
//! A docked panel's list is a *yielding* surface (GE-08): it scrolls on its
//! own, but a finger resting there joins a workspace finger as a pinch.
//! Three fingers sideways switch servers ([`crate::remote_swipe`], GE-07).
//!
//! Sidecar sends [`TouchEvent`]s on Mac too. Trackpad gestures have a separate path.
use super::*;
use graffitty_scene_core::glam::Vec2;
use graffitty_scene_core::touch::{Action, Button, Contact, ScrollStage, TouchArena, Zone};
use std::{cell::RefCell, time::{Duration, Instant}};

/// How often held contacts and flings advance (long press, pinch grace, momentum).
const TICK: Duration = Duration::from_millis(8);

/// View → Terminal Touch Scrolling: how many fingers scroll a terminal. With
/// one (the default) a finger drag scrolls; with three, one finger selects
/// text and three fingers scroll.
#[derive(Clone, PartialEq, Debug, gpui::Action)]
#[action(namespace = view, no_json)]
pub(crate) struct TerminalTouchScrolling(pub u8);

/// The choice made in this run, for every window; until then each window
/// follows `[touch] scroll_fingers`.
pub(crate) struct ScrollFingers(pub u8);
impl Global for ScrollFingers {}

#[derive(Default)]
pub(crate) struct DirectTouch {
    arena: TouchArena,
    epoch: Option<Instant>,
    /// Terminal contents drawn this frame, in window pixels.
    pub(crate) scroll_surfaces: Rc<RefCell<Vec<Bounds<Pixels>>>>,
    /// Chromium pages drawn this frame: one finger always scrolls them.
    pub(crate) page_surfaces: Rc<RefCell<Vec<Bounds<Pixels>>>>,
    /// Pane handles can extend into the scrollable content on either side.
    geometry_surfaces: Rc<RefCell<Vec<Bounds<Pixels>>>>,
    /// Pane-header buttons. Away from the fitted zoom the header keeps its
    /// size while the body shrinks, so buttons cover terminal rows.
    control_surfaces: Rc<RefCell<Vec<Bounds<Pixels>>>>,
    /// Docked panel lists drawn this frame. Hitboxes, so whatever is
    /// drawn over a list keeps its touches.
    pub(crate) yield_surfaces: Rc<RefCell<Vec<Hitbox>>>,
    /// The pane the last workspace gesture started on (MobilePointer.scroll_target).
    scroll_target: Option<String>,
    /// Where the first finger landed, and the point of each pane under it
    /// ([`Desktop::pane_grab`]). Its press comes up to `PINCH_GRACE_MS` later,
    /// when the view or the panes may have moved.
    grab: Option<(Point<Pixels>, Vec<(String, [f32; 2])>)>,
    /// The first finger is down on a pane's title or a divider. Taking Main
    /// View's size then would lay the panes out anew and pull what it holds
    /// from under it, so the claim waits for the lift: whether one is due.
    held_claim: Option<bool>,
    /// A synthesized left press is down.
    left: Option<Point<Pixels>>,
    /// A scroll gesture (finger drag or coasting fling) is still open until `ScrollStage::Ended`.
    scroll_open: bool,
    momentum: bool,
    /// This touch scrolled or zoomed the view: its lift leaves a touch
    /// selection's copy pill hidden.
    moved_view: bool,
    /// A fling update scrolled nothing; the next tick stops the fling.
    stalled: bool,
    ticking: bool,
    /// Panes whose fling a prompt or scroll jump ended (`scroll_bar`).
    pub(crate) momentum_cut: crate::scroll_bar::MomentumCut,
}

impl DirectTouch {
    /// Whether a claim on Main View's size waits for the finger to lift.
    pub(crate) fn holds_claim(&mut self) -> bool {
        self.held_claim.as_mut().map(|due| *due = true).is_some()
    }

    /// Whether `at` is on a pane's title or a divider, off their buttons.
    fn on_handle(&self, at: Point<Pixels>) -> bool {
        let contains = |b: &Bounds<Pixels>| b.contains(&at);
        self.geometry_surfaces.borrow().iter().any(contains) && !self.control_surfaces.borrow().iter().any(contains)
    }

    /// The point of pane `key` the finger pressing at `at` landed on.
    pub(crate) fn grabbed(&self, key: &str, at: Point<Pixels>) -> Option<[f32; 2]> {
        let (landed, panes) = self.grab.as_ref()?;
        (is_synthesizing() && *landed == at).then(|| panes.iter().find(|(pane, _)| pane == key).map(|(_, grab)| *grab))?
    }

    fn now(&mut self) -> i64 {
        self.epoch.get_or_insert_with(Instant::now).elapsed().as_millis() as i64
    }

    /// Whether held contacts or a fling still need ticks.
    fn active(&self) -> bool {
        !self.arena.gesture.fingers().is_empty() || self.momentum || self.scroll_open
    }

    fn drag_scrolls(&self, at: Point<Pixels>, terminal_scroll: bool) -> bool {
        let contains = |b: &Bounds<Pixels>| b.contains(&at);
        !self.geometry_surfaces.borrow().iter().any(contains)
            && !self.control_surfaces.borrow().iter().any(contains)
            && (self.page_surfaces.borrow().iter().any(contains)
                || (terminal_scroll && self.scroll_surfaces.borrow().iter().any(contains)))
    }

    /// The terminal under the fling moved nothing (its first row or live
    /// bottom): the fling ends there, so the next tap clicks (GE-10).
    pub(crate) fn fling_stalled(&mut self) {
        self.stalled |= self.momentum;
    }

    /// A key press ends the fling, as `MobilePointer._input` (GE-10).
    pub(crate) fn stop_fling(&mut self) {
        self.arena.gesture.stop_scroll();
    }

    /// Stops any coasting fling and immediately flushes its `ScrollStage::Ended`
    /// action so the previous scroll target closes cleanly before a new touch
    /// overwrites `scroll_anchor`.
    fn stop_fling_now(&mut self, now: i64) -> Vec<Action> {
        self.stop_fling();
        if self.arena.gesture.fingers().is_empty() {
            self.arena.gesture.advance(now)
        } else {
            Vec::new()
        }
    }

    /// Flushes `ScrollStage::Ended` immediately after a single-finger touch
    /// brakes a coasting fling on the same pane (before or after the first
    /// momentum tick), so a quick flick before the next 8 ms tick still starts
    /// a fresh `TouchPhase::Started` scroll.
    fn flush_braked_fling(&mut self, now: i64) -> Vec<Action> {
        if (self.momentum || self.scroll_open) && self.arena.gesture.fingers().len() == 1 {
            self.arena.gesture.advance(now)
        } else {
            Vec::new()
        }
    }

    /// Maps a recognizer scroll stage to GPUI's touch phase while keeping
    /// `scroll_open` and `momentum` synchronized across interruptions and fresh starts.
    fn scroll_phase(&mut self, stage: ScrollStage) -> TouchPhase {
        match stage {
            ScrollStage::Began => {
                self.scroll_open = true;
                self.momentum = false;
                TouchPhase::Started
            }
            ScrollStage::Changed => {
                self.scroll_open = true;
                TouchPhase::Moved
            }
            ScrollStage::Momentum if !self.momentum => {
                self.scroll_open = true;
                self.momentum = true;
                TouchPhase::MomentumStarted
            }
            ScrollStage::Momentum => {
                self.scroll_open = true;
                TouchPhase::MomentumMoved
            }
            ScrollStage::Ended => {
                self.scroll_open = false;
                if std::mem::take(&mut self.momentum) {
                    TouchPhase::MomentumEnded
                } else {
                    TouchPhase::Ended
                }
            }
        }
    }
}

fn vec(at: Point<Pixels>) -> Vec2 {
    Vec2::new(f32::from(at.x), f32::from(at.y))
}

fn point_of(v: Vec2) -> Point<Pixels> {
    point(px(v.x), px(v.y))
}

/// True while `direct_touch::dispatch` is replaying synthesized mouse input
/// from a touchscreen contact (so desktop hover dwell ignores touch motion).
pub(crate) fn is_synthesizing() -> bool {
    SYNTHESIZING_TOUCH.with(std::cell::Cell::get)
}

thread_local! {
    static SYNTHESIZING_TOUCH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// A press abandoned mid-gesture (a pinch took its finger, a long press
/// became a menu) is released off the window, so no control sees a click.
pub(crate) fn abandoned() -> Point<Pixels> {
    point(px(-100_000.), px(-100_000.))
}

impl Desktop {
    /// The last child of the workspace: a hitbox that tells whether a new
    /// contact landed on the workspace or on something drawn over it
    /// (overlays occlude it), and the [`TouchEvent`] listener itself.
    pub(super) fn direct_touch_layer(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        self.direct_touch.scroll_surfaces.borrow_mut().clear();
        self.direct_touch.page_surfaces.borrow_mut().clear();
        self.direct_touch.geometry_surfaces.borrow_mut().clear();
        self.direct_touch.control_surfaces.borrow_mut().clear();
        self.direct_touch.yield_surfaces.borrow_mut().clear();
        self.browser_presentation.begin_frame();
        let owner = cx.weak_entity();
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |_, hitbox, window, _| {
                window.on_mouse_event(move |e: &TouchEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    let over = hitbox.is_hovered(window);
                    let owned = owner
                        .update(cx, |ui, cx| ui.direct_touch(e, over, window, cx))
                        .unwrap_or(false);
                    if owned {
                        cx.stop_propagation();
                    }
                });
            },
        )
        .absolute()
        .inset_0()
    }

    /// Marks a terminal's content, where one finger scrolls instead of pressing.
    pub(super) fn touch_scroll_surface(&self) -> impl IntoElement {
        let surfaces = self.direct_touch.scroll_surfaces.clone();
        canvas(move |bounds, _, _| surfaces.borrow_mut().push(bounds), |_, _, _, _| {})
            .absolute()
            .inset_0()
    }

    /// Use the actual laid-out handle, including any cuts around pane headers.
    pub(super) fn touch_geometry_surface(&self) -> impl IntoElement {
        let surfaces = self.direct_touch.geometry_surfaces.clone();
        canvas(move |bounds, _, _| surfaces.borrow_mut().push(bounds), |_, _, _, _| {})
            .absolute()
            .inset_0()
    }

    /// Marks a pane-header button. A finger there taps the button and never
    /// scrolls the terminal underneath.
    pub(super) fn touch_control_surface(&self) -> impl IntoElement {
        let surfaces = self.direct_touch.control_surfaces.clone();
        canvas(move |bounds, _, _| surfaces.borrow_mut().push(bounds), |_, _, _, _| {})
            .absolute()
            .inset_0()
    }

    /// Marks a Chromium page, which one finger always scrolls.
    pub(super) fn touch_page_surface(&self) -> impl IntoElement {
        let surfaces = self.direct_touch.page_surfaces.clone();
        canvas(move |bounds, _, _| surfaces.borrow_mut().push(bounds), |_, _, _, _| {})
            .absolute()
            .inset_0()
    }

    /// A docked panel's list, below its `header` height: one finger there
    /// is the list's, unless a workspace finger makes it a pinch.
    pub(super) fn touch_yield_surface(&self, header: f32) -> impl IntoElement {
        let surfaces = self.direct_touch.yield_surfaces.clone();
        canvas(
            move |bounds, window, _| surfaces.borrow_mut().push(window.insert_hitbox(bounds, HitboxBehavior::Normal)),
            |_, _, _, _| {},
        )
        .absolute()
        .left_0()
        .right_0()
        .bottom_0()
        .top(px(header))
    }

    /// MobilePointer._yields_at: the contact landed on a docked list, with
    /// nothing drawn over it there.
    fn yields_at(&self, window: &Window) -> bool {
        self.direct_touch.yield_surfaces.borrow().iter().any(|surface| surface.is_hovered(window))
    }

    /// MobilePointer._zone: where a new contact belongs.
    fn touch_zone(&self, at: Point<Pixels>, over: bool, window: &Window) -> Zone {
        let idle = self.direct_touch.arena.gesture.fingers().is_empty();
        if idle && over && self.on_canvas(at, window) {
            return Zone::Workspace;
        }
        if self.yields_at(window) {
            return Zone::Yielding;
        }
        // A later finger joins the gesture anywhere but on chrome.
        if idle || !over { Zone::Exclusive } else { Zone::Workspace }
    }

    /// Feeds one contact; returns whether the workspace owns it.
    fn direct_touch(&mut self, e: &TouchEvent, over: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let now = self.direct_touch.now();
        let id = e.id.0 as i32;
        let position = vec(e.position);
        let mut zone = Zone::Workspace;
        let contact = match e.phase {
            TouchPhase::Started => {
                // A second finger ends the hold: a pinch claims at once.
                let first = self.direct_touch.arena.gesture.fingers().is_empty();
                self.direct_touch.held_claim = (first && over
                    && self.unproject_wall_hit(e.position).is_some_and(|at| self.direct_touch.on_handle(at))).then_some(false);
                self.note_main_activity(true, cx);
                if self.has_active_dock_touch(e.id) {
                    self.cancel_dock_drag(cx);
                    return true;
                }
                // A stall reported for the glide this touch brakes is spent.
                self.direct_touch.stalled = false;
                zone = self.touch_zone(e.position, over, window);
                if zone == Zone::Workspace {
                    // Any new workspace touch hides a selection's copy pill.
                    self.touch_selection.workspace_touched();
                }
                if zone == Zone::Workspace && self.direct_touch.arena.gesture.fingers().is_empty() {
                    let panes = self.pane_rects.keys()
                        .filter_map(|key| Some((key.clone(), self.pane_grab(key, e.position, window)?))).collect();
                    self.direct_touch.grab = Some((e.position, panes));
                    self.direct_touch.moved_view = false;
                    // Momentum builds only within one pane: a touch on the
                    // flinging pane brakes it, one anywhere else stops it.
                    let target = self.pane_at(e.position, window, cx);
                    if target.is_none() || target != self.direct_touch.scroll_target {
                        let ended = self.direct_touch.stop_fling_now(now);
                        self.touch_actions(ended, e.modifiers, window, cx);
                    }
                    self.direct_touch.scroll_target = target;
                    let swipe = self.remote_swipe_width(window, cx);
                    self.direct_touch.arena.gesture.set_remote_swipe_width(swipe);
                    // MobilePointer._drag_scrolls: one finger scrolls a Chromium
                    // page always, and a terminal unless three are chosen or
                    // Shift on the strip selects.
                    let surface_pos = self.unproject_wall_hit(e.position);
                    let on_pill = surface_pos.is_some_and(|p| self.browser_presentation_on_pill(p));
                    let terminal_scroll = self.scroll_fingers(cx) == 1 && !self.touch.shift_drag_selects();
                    let scrolls = !on_pill
                        && surface_pos.is_some_and(|p| self.direct_touch.drag_scrolls(p, terminal_scroll));
                    self.direct_touch.arena.gesture.set_drag_scroll(scrolls);
                    if let Some(p) = surface_pos {
                        self.browser_presentation_touch_down(id, p, false);
                    } else {
                        self.browser_presentation_touch_cancel(cx);
                    }
                } else {
                    self.browser_presentation_touch_cancel(cx);
                }
                Contact::Down { id, position }
            }
            TouchPhase::Moved => {
                self.note_main_activity(false, cx);
                match self.browser_presentation_touch_move(id, self.unproject_wall(e.position), cx) {
                    crate::browser_presentation::TouchMoveOutcome::Revealed => {
                        let actions = self.direct_touch.arena.cancel();
                        self.direct_touch.arena.forget(id);
                        self.touch_actions(actions, e.modifiers, window, cx);
                        return true;
                    }
                    crate::browser_presentation::TouchMoveOutcome::Consumed => {
                        return true;
                    }
                    crate::browser_presentation::TouchMoveOutcome::PassThrough => {}
                }
                Contact::Move { id, position }
            }
            TouchPhase::Ended => {
                if self.browser_presentation_touch_up(id, cx) {
                    return true;
                }
                Contact::Up { id, position }
            }
            // A surface's own contact was canceled: nothing in the workspace ends with it.
            TouchPhase::Cancelled if !self.direct_touch.arena.gesture.fingers().contains_key(&id) => {
                if self.browser_presentation_touch_up(id, cx) {
                    return true;
                }
                self.direct_touch.arena.forget(id);
                return false;
            }
            TouchPhase::Cancelled => {
                if self.browser_presentation_touch_up(id, cx) {
                    return true;
                }
                Contact::Cancel
            }
            // Touchscreen contacts never take trackpad phases.
            _ => return false,
        };
        let routed = self.direct_touch.arena.handle(contact, zone, now);
        for taken in &routed.yielded {
            window.cancel_touch(gpui::TouchId(taken.id as u64));
            // A docked list keeps its own finger, and would never see it lift.
            self.cancel_mod_touch(gpui::TouchId(taken.id as u64), window, cx);
        }
        if !routed.workspace && e.phase == TouchPhase::Started && self.direct_touch.arena.gesture.fingers().is_empty() {
            let ended = self.direct_touch.stop_fling_now(now);
            self.touch_actions(ended, e.modifiers, window, cx);
        }
        self.touch_actions(routed.actions, e.modifiers, window, cx);
        // After the drop, which was aimed at the panes as they were.
        if self.direct_touch.arena.gesture.fingers().is_empty() && self.direct_touch.held_claim.take() == Some(true) {
            self.note_main_activity(true, cx);
        }
        if routed.workspace && e.phase == TouchPhase::Started {
            let ended = self.direct_touch.flush_braked_fling(now);
            self.touch_actions(ended, e.modifiers, window, cx);
        }
        self.tick_direct_touch(window, cx);
        // The last finger up, not after a scroll: a touch selection gets its
        // copy pill and handles, after the synthesized release lands.
        if routed.workspace && e.phase == TouchPhase::Ended && self.direct_touch.arena.gesture.fingers().is_empty() {
            if self.direct_touch.moved_view {
                // A scroll's lift: the pill returns once a fling settles.
                self.touch_selection.view_released();
                cx.notify();
            } else {
                let ui = cx.entity().downgrade();
                let lifted = e.position;
                window.defer(cx, move |_, cx| {
                    let _ = ui.update(cx, |ui, cx| ui.touch_selection_released(Some(lifted), cx));
                });
            }
        }
        routed.workspace
    }

    /// Abandons every contact (focus loss).
    pub(super) fn cancel_direct_touch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.browser_presentation_touch_cancel(cx);
        self.direct_touch.stalled = false;
        self.direct_touch.held_claim = None;
        let actions = self.direct_touch.arena.cancel();
        self.touch_actions(actions, Modifiers::default(), window, cx);
        self.direct_touch.scroll_open = false;
        self.direct_touch.momentum = false;
    }

    /// Advances held contacts and flings every few milliseconds until idle.
    fn tick_direct_touch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.direct_touch.ticking || !self.direct_touch.active() {
            return;
        }
        self.direct_touch.ticking = true;
        cx.spawn_in(window, async move |ui, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let more = ui
                    .update_in(cx, |ui, window, cx| {
                        let now = ui.direct_touch.now();
                        if std::mem::take(&mut ui.direct_touch.stalled) && ui.direct_touch.arena.gesture.fingers().is_empty() {
                            ui.direct_touch.stop_fling();
                        }
                        let actions = ui.direct_touch.arena.gesture.advance(now);
                        ui.touch_actions(actions, window.modifiers(), window, cx);
                        let more = ui.direct_touch.active();
                        ui.direct_touch.ticking = more;
                        more
                    })
                    .unwrap_or(false);
                if !more {
                    return;
                }
            }
        })
        .detach();
    }

    /// MobilePointer's signal handlers: the recognizer's actions as GPUI input.
    fn touch_actions(&mut self, actions: Vec<Action>, modifiers: Modifiers, window: &mut Window, cx: &mut Context<Self>) {
        for action in actions {
            match action {
                Action::Button { .. } | Action::Motion { .. } | Action::Canceled => {
                    if matches!(action, Action::Canceled) {
                        // MobilePointer._cancel_drag: whatever the press was dragging stops.
                        self.pan = None;
                    }
                    for input in pointer_input(&mut self.direct_touch.left, &action) {
                        let event = match input {
                            Pointer::Move { at, pressed } => PlatformInput::MouseMove(MouseMoveEvent {
                                position: at,
                                pressed_button: pressed,
                                modifiers: self.touch.pointer_modifiers(modifiers, false),
                            }),
                            Pointer::Down { button, at, click_count } => PlatformInput::MouseDown(MouseDownEvent {
                                button,
                                position: at,
                                modifiers: self.touch.pointer_modifiers(modifiers, false),
                                click_count,
                                first_mouse: false,
                            }),
                            Pointer::Up { button, at, click_count } => PlatformInput::MouseUp(MouseUpEvent {
                                button,
                                position: at,
                                modifiers: self.touch.pointer_modifiers(modifiers, true),
                                click_count,
                            }),
                        };
                        dispatch(window, cx, event);
                    }
                }
                Action::Pinch { previous, center, factor } => {
                    self.direct_touch.moved_view = true;
                    // Direct gestures take over from a wheel zoom still easing out.
                    self.wheel.cancel();
                    let delta = center - previous;
                    self.transform_workspace(factor, point_of(previous), [delta.x, delta.y], window, cx);
                }
                Action::Scroll { anchor, delta, stage } => {
                    if !matches!(stage, ScrollStage::Ended) {
                        self.direct_touch.moved_view = true;
                    }
                    let touch_phase = self.direct_touch.scroll_phase(stage);
                    let modifiers = self.touch.pointer_modifiers(modifiers, matches!(stage, ScrollStage::Ended));
                    let event = ScrollEvent {
                        position: point_of(anchor),
                        delta: ScrollDelta::Pixels(point_of(delta)),
                        modifiers,
                        touch_phase,
                        source: gpui::ScrollSource::Touch,
                    };
                    dispatch(window, cx, PlatformInput::Scroll(event));
                }
                Action::RemoteSwipe { progress, finished, commit } => {
                    self.remote_swipe(progress, finished, commit, window, cx);
                }
            }
        }
    }
}

/// Mouse input synthesized from a recognizer action, before modifiers.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Pointer {
    Move { at: Point<Pixels>, pressed: Option<MouseButton> },
    Down { button: MouseButton, at: Point<Pixels>, click_count: usize },
    Up { button: MouseButton, at: Point<Pixels>, click_count: usize },
}

/// MobilePointer's press handlers. `left` is the synthesized left press
/// still down. Each press is released once: a canceled gesture (long press,
/// pinch, focus loss) releases it off the window at [`abandoned`], and the
/// recognizer's own canceled release that follows adds nothing.
/// At most two events, on the stack: this runs for every finger motion.
fn pointer_input(left: &mut Option<Point<Pixels>>, action: &Action) -> std::iter::Flatten<std::array::IntoIter<Option<Pointer>, 2>> {
    let events: [Option<Pointer>; 2] = match *action {
        Action::Button { button, pressed, position, double, canceled, .. } => {
            let button = match button {
                Button::Left => MouseButton::Left,
                Button::Right => MouseButton::Right,
            };
            let at = point_of(position);
            let click_count = if double { 2 } else { 1 };
            if pressed {
                if button == MouseButton::Left {
                    *left = Some(at);
                }
                [Some(Pointer::Move { at, pressed: None }), Some(Pointer::Down { button, at, click_count })]
            } else if button == MouseButton::Left && left.take().is_none() && canceled {
                [None, None]
            } else {
                [Some(Pointer::Up { button, at: if canceled { abandoned() } else { at }, click_count }), None]
            }
        }
        Action::Motion { position, .. } => {
            let at = point_of(position);
            let pressed = left.is_some().then_some(MouseButton::Left);
            if pressed.is_some() {
                *left = Some(at);
            }
            [Some(Pointer::Move { at, pressed }), None]
        }
        Action::Canceled => [
            left.take().map(|_| Pointer::Up { button: MouseButton::Left, at: abandoned(), click_count: 1 }),
            None,
        ],
        _ => [None, None],
    };
    events.into_iter().flatten()
}

/// Delivers synthesized input after the touch that caused it: the window
/// is still dispatching the touch.
fn dispatch(window: &Window, cx: &mut App, event: PlatformInput) {
    window.defer(cx, move |window, cx| {
        SYNTHESIZING_TOUCH.with(|flag| flag.set(true));
        let _ = window.dispatch_event(event, cx);
        SYNTHESIZING_TOUCH.with(|flag| flag.set(false));
    });
}

impl Desktop {
    /// How many fingers scroll a terminal ([`TerminalTouchScrolling`]).
    pub(super) fn scroll_fingers(&self, cx: &App) -> u8 {
        cx.try_global::<ScrollFingers>().map_or(self.settings.settings.touch.scroll_fingers.unwrap_or(1), |f| f.0)
    }

    /// TerminalApplication.set_terminal_touch_scroll_fingers: every window
    /// follows it, and the next launch remembers it.
    pub(super) fn set_terminal_touch_scrolling(&mut self, fingers: u8, cx: &mut Context<Self>) {
        if fingers != 1 && fingers != 3 {
            return;
        }
        cx.set_global(ScrollFingers(fingers));
        self.settings.settings.touch.scroll_fingers = Some(fingers);
        if let Some(path) = &cx.global::<commands::RememberedFile>().0
            && let Err(error) = graffitty_client_config::remembered::remember_touch_scroll_fingers(path, fingers)
        {
            self.messages.warn(error);
        }
        self.sync_view_menu(cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{Pointer, abandoned, point_of, pointer_input};
    use crate::pane_drag::{LeftRelease, left_release};
    use gpui::{MouseButton, Pixels, Point};
    use graffitty_scene_core::glam::Vec2;
    use graffitty_scene_core::touch::{Action, Contact, HOLD_MS, PINCH_GRACE_MS, TouchNavigation};

    #[test]
    fn divider_grip_owns_both_edges_over_terminal_and_browser_content() {
        let touch = super::DirectTouch::default();
        let area = |x, width| gpui::Bounds::new(
            gpui::point(gpui::px(x), gpui::px(0.)),
            gpui::size(gpui::px(width), gpui::px(200.)),
        );
        touch.scroll_surfaces.borrow_mut().push(area(0., 98.));
        touch.page_surfaces.borrow_mut().push(area(102., 98.));
        touch.geometry_surfaces.borrow_mut().push(area(78., 44.));
        let at = |x| point_of(Vec2::new(x, 50.));
        for x in [79., 100., 121.] {
            assert!(!touch.drag_scrolls(at(x), true));
        }
        for terminal_scroll in [true, false] {
            assert!(touch.drag_scrolls(at(150.), terminal_scroll));
            assert!(!touch.drag_scrolls(at(250.), terminal_scroll), "empty workspace");
            assert!(!touch.drag_scrolls(at(121.), terminal_scroll), "divider over the page");
        }
        assert!(touch.drag_scrolls(at(77.), true));
        assert!(!touch.drag_scrolls(at(77.), false));
        assert!(touch.drag_scrolls(at(123.), false));
    }

    /// Zoomed out, a pane-header button covers terminal rows. A tap there
    /// stays a tap, so finger drift cannot turn it into a terminal scroll.
    #[test]
    fn a_held_title_puts_off_the_main_view_claim_until_the_lift() {
        let mut touch = super::DirectTouch::default();
        assert!(!touch.holds_claim(), "nothing held: input claims at once");
        touch.held_claim = Some(false);
        assert!(touch.holds_claim());
        assert_eq!(touch.held_claim.take(), Some(true), "the lift owes the claim");
        assert!(!touch.holds_claim());
    }

    #[test]
    fn header_button_over_terminal_rows_never_drag_scrolls() {
        let touch = super::DirectTouch::default();
        let area = |x, y, width, height| gpui::Bounds::new(
            gpui::point(gpui::px(x), gpui::px(y)),
            gpui::size(gpui::px(width), gpui::px(height)),
        );
        // Terminal content starts under the full-size header.
        touch.scroll_surfaces.borrow_mut().push(area(0., 12., 300., 200.));
        touch.control_surfaces.borrow_mut().push(area(240., 6., 24., 24.));
        let at = |x, y| point_of(Vec2::new(x, y));
        for (x, y) in [(241., 13.), (252., 18.), (263., 29.)] {
            assert!(!touch.drag_scrolls(at(x, y), true), "({x}, {y})");
        }
        // Between and below the buttons the terminal still scrolls.
        assert!(touch.drag_scrolls(at(236., 18.), true));
        assert!(touch.drag_scrolls(at(252., 31.), true));
    }

    /// The mouse input one finger on a divider (not a terminal) synthesizes.
    fn replay(steps: &[(i64, Option<Contact>)]) -> (Vec<Pointer>, Option<Point<Pixels>>) {
        let mut g = TouchNavigation::default();
        g.set_drag_scroll(false);
        let mut left = None;
        let mut out = vec![];
        for &(now, contact) in steps {
            let actions: Vec<Action> = match contact {
                Some(contact) => g.handle(contact, now).1,
                None => g.advance(now),
            };
            for action in &actions {
                out.extend(pointer_input(&mut left, action));
            }
        }
        (out, left)
    }

    fn left_ups(out: &[Pointer]) -> Vec<Point<Pixels>> {
        out.iter()
            .filter_map(|p| match *p {
                Pointer::Up { button: MouseButton::Left, at, .. } => Some(at),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_stationary_hold_on_a_divider_abandons_its_press_once() {
        let origin = Vec2::new(200., 300.);
        let at = |dx: f32, dy: f32| Some(Contact::Move { id: 0, position: origin + Vec2::new(dx, dy) });
        let (out, left) = replay(&[
            (0, Some(Contact::Down { id: 0, position: origin })),
            (PINCH_GRACE_MS, None),
            // Finger jitter under the slop drags nothing.
            (200, at(3., 1.)),
            (300, at(-2., 4.)),
            (HOLD_MS, None),
            (HOLD_MS + 40, Some(Contact::Up { id: 0, position: origin + Vec2::new(1., 2.) })),
        ]);
        assert!(out.contains(&Pointer::Down { button: MouseButton::Left, at: point_of(origin), click_count: 1 }));
        assert!(!out.iter().any(|p| matches!(p, Pointer::Move { pressed: Some(_), .. })), "{out:?}");
        // One release, off the window, so the divider drag rolls back instead of committing.
        assert_eq!(left_ups(&out), vec![abandoned()]);
        assert_eq!(left_release(abandoned(), 1, false), LeftRelease::Abandon);
        assert_eq!(left, None);
        // The long press is still a right click where the finger rests, after the release.
        let released = out.iter().position(|p| matches!(p, Pointer::Up { button: MouseButton::Left, .. })).unwrap();
        let right: Vec<_> = out[released..]
            .iter()
            .filter(|p| matches!(p, Pointer::Down { button: MouseButton::Right, .. } | Pointer::Up { button: MouseButton::Right, .. }))
            .copied()
            .collect();
        assert_eq!(right, vec![
            Pointer::Down { button: MouseButton::Right, at: point_of(origin), click_count: 1 },
            Pointer::Up { button: MouseButton::Right, at: point_of(origin), click_count: 1 },
        ]);
    }

    #[test]
    fn a_genuine_divider_drag_commits_where_the_finger_lifts() {
        let origin = Vec2::new(200., 300.);
        let end = Vec2::new(320., 300.);
        let (out, left) = replay(&[
            (0, Some(Contact::Down { id: 0, position: origin })),
            (PINCH_GRACE_MS, None),
            (150, Some(Contact::Move { id: 0, position: Vec2::new(260., 300.) })),
            (200, Some(Contact::Move { id: 0, position: end })),
            (250, Some(Contact::Up { id: 0, position: end })),
        ]);
        assert!(out.contains(&Pointer::Move { at: point_of(end), pressed: Some(MouseButton::Left) }));
        assert_eq!(left_ups(&out), vec![point_of(end)]);
        assert_eq!(left_release(point_of(end), 1, false), LeftRelease::Commit);
        assert_eq!(left, None);
    }

    #[test]
    fn a_pinch_over_a_page_releases_its_press_outside_the_page() {
        // The page sees every release that `abandoned` marks at (-1, -1)
        // (`Desktop::browser_view`), so the pressed link is not clicked.
        let down = |id, x| Some(Contact::Down { id, position: Vec2::new(x, 300.) });
        let up = |id, x| Some(Contact::Up { id, position: Vec2::new(x, 300.) });
        let (tap, _) = replay(&[(0, down(0, 200.)), (PINCH_GRACE_MS, None), (150, up(0, 200.))]);
        assert_eq!(left_ups(&tap), vec![point_of(Vec2::new(200., 300.))], "one finger clicks where it lifts");
        let (pinch, left) = replay(&[(0, down(0, 200.)), (PINCH_GRACE_MS, None), (200, down(1, 400.)), (400, up(0, 200.)), (420, up(1, 400.))]);
        let ups = left_ups(&pinch);
        assert_eq!((ups, left), (vec![abandoned()], None));
        // No window has this point, so the page's own area never takes the release.
        assert!(f32::from(abandoned().x) < 0. && f32::from(abandoned().y) < 0.);
    }

    #[test]
    fn a_pinch_abandons_the_press_once() {
        let (out, left) = replay(&[
            (0, Some(Contact::Down { id: 0, position: Vec2::new(200., 300.) })),
            (PINCH_GRACE_MS, None),
            (200, Some(Contact::Down { id: 1, position: Vec2::new(400., 300.) })),
            (300, Some(Contact::Move { id: 1, position: Vec2::new(450., 300.) })),
            (400, Some(Contact::Up { id: 1, position: Vec2::new(450., 300.) })),
            (420, Some(Contact::Up { id: 0, position: Vec2::new(200., 300.) })),
        ]);
        assert_eq!(left_ups(&out), vec![abandoned()]);
        assert_eq!(left, None);
    }

    fn collect_scroll_phases(touch: &mut super::DirectTouch, actions: Vec<Action>) -> Vec<(Vec2, gpui::TouchPhase)> {
        actions
            .into_iter()
            .filter_map(|action| match action {
                Action::Scroll { anchor, stage, .. } => Some((anchor, touch.scroll_phase(stage))),
                _ => None,
            })
            .collect()
    }

    fn start_fling(touch: &mut super::DirectTouch, anchor: Vec2) -> i64 {
        touch.arena.gesture.set_drag_scroll(true);
        let steps = [
            (0, Contact::Down { id: 0, position: anchor }),
            (16, Contact::Move { id: 0, position: anchor + Vec2::new(0., 20.) }),
            (32, Contact::Move { id: 0, position: anchor + Vec2::new(0., 50.) }),
            (48, Contact::Move { id: 0, position: anchor + Vec2::new(0., 90.) }),
            (64, Contact::Move { id: 0, position: anchor + Vec2::new(0., 140.) }),
            (80, Contact::Move { id: 0, position: anchor + Vec2::new(0., 190.) }),
            (84, Contact::Up { id: 0, position: anchor + Vec2::new(0., 190.) }),
        ];
        for (now, contact) in steps {
            let routed = touch.arena.handle(contact, graffitty_scene_core::touch::Zone::Workspace, now);
            let _ = collect_scroll_phases(touch, routed.actions);
        }
        let momentum = touch.arena.gesture.advance(100);
        let phases = collect_scroll_phases(touch, momentum);
        assert_eq!(phases, vec![(anchor, gpui::TouchPhase::MomentumStarted)]);
        assert!(touch.momentum && touch.active());
        100
    }

    #[test]
    fn interrupting_a_fling_on_another_pane_flushes_momentum_before_a_quick_flick() {
        let mut touch = super::DirectTouch::default();
        let pane_a = Vec2::new(100., 100.);
        let pane_b = Vec2::new(400., 100.);
        let now = start_fling(&mut touch, pane_a);

        // Touching another pane flushes MomentumEnded on pane A immediately.
        let ended = touch.stop_fling_now(now + 2);
        assert_eq!(collect_scroll_phases(&mut touch, ended), vec![(pane_a, gpui::TouchPhase::MomentumEnded)]);
        assert!(!touch.momentum && !touch.active());

        // A quick coalesced flick on pane B within the same 8 ms window starts a fresh gesture.
        let down = touch.arena.handle(Contact::Down { id: 1, position: pane_b }, graffitty_scene_core::touch::Zone::Workspace, now + 2);
        assert!(collect_scroll_phases(&mut touch, down.actions).is_empty());
        let up = touch.arena.handle(Contact::Up { id: 1, position: pane_b + Vec2::new(0., 40.) }, graffitty_scene_core::touch::Zone::Workspace, now + 4);
        let phases = collect_scroll_phases(&mut touch, up.actions);
        assert_eq!(phases.first().copied(), Some((pane_b, gpui::TouchPhase::Started)));
    }

    #[test]
    fn braking_a_fling_on_the_same_pane_flushes_momentum_before_a_quick_flick() {
        let mut touch = super::DirectTouch::default();
        let pane_a = Vec2::new(100., 100.);
        let now = start_fling(&mut touch, pane_a);

        // Braking on the same pane ends the prior momentum immediately without waiting 8 ms.
        let down = touch.arena.handle(Contact::Down { id: 1, position: pane_a }, graffitty_scene_core::touch::Zone::Workspace, now + 2);
        assert!(collect_scroll_phases(&mut touch, down.actions).is_empty());
        let ended = touch.flush_braked_fling(now + 2);
        assert_eq!(collect_scroll_phases(&mut touch, ended), vec![(pane_a, gpui::TouchPhase::MomentumEnded)]);
        assert!(!touch.momentum);

        // A fast flick right after braking starts with TouchPhase::Started, never Moved/MomentumMoved.
        let up = touch.arena.handle(Contact::Up { id: 1, position: pane_a + Vec2::new(0., 40.) }, graffitty_scene_core::touch::Zone::Workspace, now + 4);
        let phases = collect_scroll_phases(&mut touch, up.actions);
        assert_eq!(phases.first().copied(), Some((pane_a, gpui::TouchPhase::Started)));
        if !phases.iter().any(|(_, p)| *p == gpui::TouchPhase::Ended) {
            let next = touch.arena.gesture.advance(now + 20);
            let next_phases = collect_scroll_phases(&mut touch, next);
            assert!(
                next_phases.first().is_some_and(|(_, p)| matches!(p, gpui::TouchPhase::MomentumStarted | gpui::TouchPhase::Ended)),
                "{next_phases:?}"
            );
        }
    }

    #[test]
    fn braking_a_fling_before_first_momentum_tick_flushes_ended_before_a_quick_flick() {
        let mut touch = super::DirectTouch::default();
        let pane_a = Vec2::new(100., 100.);
        touch.arena.gesture.set_drag_scroll(true);
        for (now, contact) in [
            (0, Contact::Down { id: 0, position: pane_a }),
            (16, Contact::Move { id: 0, position: pane_a + Vec2::new(0., 20.) }),
            (32, Contact::Move { id: 0, position: pane_a + Vec2::new(0., 50.) }),
            (48, Contact::Move { id: 0, position: pane_a + Vec2::new(0., 90.) }),
            (64, Contact::Move { id: 0, position: pane_a + Vec2::new(0., 140.) }),
            (80, Contact::Move { id: 0, position: pane_a + Vec2::new(0., 190.) }),
            (84, Contact::Up { id: 0, position: pane_a + Vec2::new(0., 190.) }),
        ] {
            let routed = touch.arena.handle(contact, graffitty_scene_core::touch::Zone::Workspace, now);
            let _ = collect_scroll_phases(&mut touch, routed.actions);
        }
        // Before the first 8 ms advance tick, the fling is open but momentum has not started yet.
        assert!(touch.scroll_open && !touch.momentum && touch.active());

        let down = touch.arena.handle(Contact::Down { id: 1, position: pane_a }, graffitty_scene_core::touch::Zone::Workspace, 86);
        assert!(collect_scroll_phases(&mut touch, down.actions).is_empty());
        let ended = touch.flush_braked_fling(86);
        assert_eq!(collect_scroll_phases(&mut touch, ended), vec![(pane_a, gpui::TouchPhase::Ended)]);
        assert!(!touch.scroll_open && !touch.momentum);

        let up = touch.arena.handle(Contact::Up { id: 1, position: pane_a + Vec2::new(0., 40.) }, graffitty_scene_core::touch::Zone::Workspace, 88);
        let phases = collect_scroll_phases(&mut touch, up.actions);
        assert_eq!(phases.first().copied(), Some((pane_a, gpui::TouchPhase::Started)));
    }

    #[test]
    fn held_selection_releases_cleanly_on_focus_loss_cancel() {
        let mut touch = super::DirectTouch::default();
        touch.arena.gesture.set_drag_scroll(true);
        let at = Vec2::new(160., 220.);
        let mut left = None;
        for (now, contact) in [
            (0, Contact::Down { id: 0, position: at }),
            (40, Contact::Up { id: 0, position: at }),
            (80, Contact::Down { id: 0, position: at }),
            // A moving finger still has a grace period to turn into a pinch.
            (80 + graffitty_scene_core::touch::MOVING_GRACE_MS,
                Contact::Move { id: 0, position: at + Vec2::new(35., 0.) }),
        ] {
            let routed = touch.arena.handle(contact, graffitty_scene_core::touch::Zone::Workspace, now);
            assert!(routed.workspace);
            for action in &routed.actions {
                let _ = pointer_input(&mut left, action).count();
            }
        }
        assert!(left.is_some(), "double-tap drag holds a terminal selection press");
        assert!(!touch.arena.gesture.fingers().is_empty());

        let canceled = touch.arena.cancel();
        let mut cancel_out = Vec::new();
        for action in &canceled {
            cancel_out.extend(pointer_input(&mut left, action));
        }
        assert_eq!(left, None, "focus-loss cancel releases the held selection button");
        assert!(touch.arena.gesture.fingers().is_empty());
        assert_eq!(left_ups(&cancel_out), vec![abandoned()]);

        // Focus-loss cancel during a coasting fling ends scroll and momentum state cleanly.
        let mut flinging = super::DirectTouch::default();
        let _ = start_fling(&mut flinging, at);
        assert!(flinging.scroll_open && flinging.momentum && flinging.active());
        let canceled = flinging.arena.cancel();
        assert_eq!(
            collect_scroll_phases(&mut flinging, canceled),
            vec![(at, gpui::TouchPhase::MomentumEnded)]
        );
        assert!(!flinging.scroll_open && !flinging.momentum && !flinging.active());
        assert!(flinging.arena.gesture.fingers().is_empty());
    }

    #[test]
    fn exclusive_overlay_touches_never_enter_workspace_and_two_finger_pan_resumes_cleanly() {
        let mut touch = super::DirectTouch::default();
        let center = Vec2::new(200., 300.);
        let now = start_fling(&mut touch, center);
        let mut left = None;

        // An overlay touch stays outside the workspace and stops any coasting fling
        // (`Desktop::direct_touch` flushes `stop_fling_now` on `!routed.workspace` Started).
        let down = touch.arena.handle(
            Contact::Down { id: 10, position: center },
            graffitty_scene_core::touch::Zone::Exclusive,
            now + 2,
        );
        assert!(!down.workspace && down.actions.is_empty());
        assert!(touch.arena.gesture.fingers().is_empty());
        let ended = touch.stop_fling_now(now + 2);
        assert_eq!(
            collect_scroll_phases(&mut touch, ended),
            vec![(center, gpui::TouchPhase::MomentumEnded)]
        );
        assert!(!touch.momentum && !touch.scroll_open && !touch.active());

        for (t, contact) in [
            (now + 20, Contact::Move { id: 10, position: Vec2::new(240., 320.) }),
            (now + 40, Contact::Up { id: 10, position: Vec2::new(240., 320.) }),
        ] {
            let routed = touch.arena.handle(contact, graffitty_scene_core::touch::Zone::Exclusive, t);
            assert!(!routed.workspace);
            assert!(routed.actions.is_empty());
            assert!(touch.arena.gesture.fingers().is_empty());
            assert!(!touch.active());
        }

        let mut pan = Vec2::ZERO;
        let mut pointer_out = Vec::new();
        let mut process = |actions: Vec<Action>| {
            for action in actions {
                if let Action::Pinch { previous, center, .. } = action {
                    pan += center - previous;
                }
                pointer_out.extend(pointer_input(&mut left, &action));
            }
        };
        let base = now + 1000;
        let r1 = touch.arena.handle(Contact::Down { id: 1, position: center - Vec2::new(30., 0.) }, graffitty_scene_core::touch::Zone::Workspace, base);
        assert!(r1.workspace);
        process(r1.actions);
        let r2 = touch.arena.handle(Contact::Down { id: 2, position: center + Vec2::new(30., 0.) }, graffitty_scene_core::touch::Zone::Workspace, base);
        assert!(r2.workspace);
        process(r2.actions);
        process(touch.arena.gesture.advance(base + graffitty_scene_core::touch::SCROLL_GRACE_MS));
        for (t, contact) in [
            (base + 140, Contact::Move { id: 1, position: center + Vec2::new(50., 30.) }),
            (base + 150, Contact::Move { id: 2, position: center + Vec2::new(110., 30.) }),
            (base + 200, Contact::Up { id: 1, position: center + Vec2::new(50., 30.) }),
            (base + 210, Contact::Up { id: 2, position: center + Vec2::new(110., 30.) }),
        ] {
            let routed = touch.arena.handle(contact, graffitty_scene_core::touch::Zone::Workspace, t);
            assert!(routed.workspace);
            process(routed.actions);
        }

        assert!(pan.length() > 10., "two-finger pan resumes after overlays: {pan:?}");
        assert_eq!(left, None);
        assert!(!pointer_out.iter().any(|p| matches!(p, Pointer::Down { .. } | Pointer::Up { .. })));
        assert!(touch.arena.gesture.fingers().is_empty());
    }

    /// Covers the `DirectTouch` gesture/pointer synthesis layer of
    /// `pinch_selection_guard`:
    /// - One-finger scroll mode scrolls a terminal without starting a left press.
    /// - Three-finger scroll mode starts a left press on one-finger drags, and a second
    ///   finger arriving on the same frame as grace expiry, right after movement, or 200 ms
    ///   into a drag releases that press once off-window at `abandoned()`, transitions to
    ///   pinch zoom, and synthesizes no further pressed pointer events after lift.
    ///
    /// `pointer.rs` then clears the selection without copying it; the end-to-end
    /// case `android-simulated/direct-touch` checks that.
    #[test]
    fn pinch_cancels_three_finger_mode_selection_and_one_finger_mode_scrolls_instead() {
        let touch_surfaces = super::DirectTouch::default();
        touch_surfaces.scroll_surfaces.borrow_mut().push(gpui::Bounds::new(
            gpui::point(gpui::px(0.), gpui::px(0.)),
            gpui::size(gpui::px(500.), gpui::px(500.)),
        ));
        let at = Vec2::new(200., 220.);
        assert!(touch_surfaces.drag_scrolls(point_of(at), true), "One-finger mode scrolls terminals");
        assert!(!touch_surfaces.drag_scrolls(point_of(at), false), "Three-finger mode selects on terminals");

        let zone = graffitty_scene_core::touch::Zone::Workspace;
        for drag_scroll in [true, false] {
            for delay in [-1i64, 0, 200] {
                let mut touch = super::DirectTouch::default();
                touch.arena.gesture.set_drag_scroll(drag_scroll);
                let mut left = None;
                let mut before_pinch = Vec::new();
                let mut during_and_after_pinch = Vec::new();
                let mut pinch_zoom = 1.0f32;
                let mut scrolled_before_pinch = false;

                let run = |touch: &mut super::DirectTouch,
                           left: &mut Option<Point<Pixels>>,
                           out: &mut Vec<Pointer>,
                           zoom: &mut f32,
                           scrolled: &mut bool,
                           now: i64,
                           contact: Option<Contact>| {
                    let actions = match contact {
                        Some(c) => touch.arena.handle(c, zone, now).actions,
                        None => touch.arena.gesture.advance(now),
                    };
                    for action in &actions {
                        if let Action::Pinch { factor, .. } = *action {
                            *zoom *= factor;
                        }
                        if matches!(action, Action::Scroll { .. }) {
                            *scrolled = true;
                        }
                        out.extend(pointer_input(left, action));
                    }
                };

                let t_second = if delay < 0 {
                    // Second finger arrives in the same frame that expires the initial pinch grace.
                    run(&mut touch, &mut left, &mut before_pinch, &mut pinch_zoom, &mut scrolled_before_pinch, 0, Some(Contact::Down { id: 0, position: at }));
                    run(&mut touch, &mut left, &mut before_pinch, &mut pinch_zoom, &mut scrolled_before_pinch, PINCH_GRACE_MS, None);
                    PINCH_GRACE_MS
                } else {
                    run(&mut touch, &mut left, &mut before_pinch, &mut pinch_zoom, &mut scrolled_before_pinch, 0, Some(Contact::Down { id: 0, position: at }));
                    if delay > 0 {
                        run(&mut touch, &mut left, &mut before_pinch, &mut pinch_zoom, &mut scrolled_before_pinch, delay, None);
                    }
                    let t_move = delay.max(graffitty_scene_core::touch::MOVING_GRACE_MS);
                    run(&mut touch, &mut left, &mut before_pinch, &mut pinch_zoom, &mut scrolled_before_pinch, t_move, Some(Contact::Move { id: 0, position: at + Vec2::new(80., 0.) }));
                    if !drag_scroll && delay > 0 {
                        assert!(left.is_some(), "three-finger mode starts left selection drag before pinch");
                        assert!(before_pinch.iter().any(|p| matches!(p, Pointer::Down { button: MouseButton::Left, .. })));
                    }
                    if drag_scroll && delay >= 0 {
                        assert_eq!(left, None, "one-finger mode never presses Left while dragging a terminal");
                        assert!(scrolled_before_pinch, "one-finger drag scrolls instead of selecting");
                    }
                    t_move + 10
                };

                // Second finger lands and spreads into a pinch.
                run(&mut touch, &mut left, &mut during_and_after_pinch, &mut pinch_zoom, &mut scrolled_before_pinch, t_second, Some(Contact::Down { id: 1, position: at + Vec2::new(180., 70.) }));
                let t_zoom = t_second + graffitty_scene_core::touch::SCROLL_GRACE_MS + 10;
                run(&mut touch, &mut left, &mut during_and_after_pinch, &mut pinch_zoom, &mut scrolled_before_pinch, t_zoom, None);
                run(&mut touch, &mut left, &mut during_and_after_pinch, &mut pinch_zoom, &mut scrolled_before_pinch, t_zoom + 16, Some(Contact::Move { id: 1, position: at + Vec2::new(250., 100.) }));
                assert!((pinch_zoom - 1.0).abs() > 0.05, "drag_scroll={drag_scroll} delay={delay} zooms: {pinch_zoom}");
                assert_eq!(left, None, "pinch leaves no held left press (drag_scroll={drag_scroll}, delay={delay})");

                // Any press that had started before the pinch is abandoned once off-window.
                let started_left = before_pinch.iter().any(|p| matches!(p, Pointer::Down { button: MouseButton::Left, .. }));
                if started_left {
                    assert_eq!(left_ups(&during_and_after_pinch), vec![abandoned()]);
                } else {
                    assert!(left_ups(&during_and_after_pinch).is_empty());
                }

                // Lifting both fingers and waiting 600 ms never resumes a pressed drag.
                let mut post_pinch = Vec::new();
                for (t, contact) in [
                    (t_zoom + 32, Some(Contact::Up { id: 1, position: at + Vec2::new(250., 100.) })),
                    (t_zoom + 48, Some(Contact::Move { id: 0, position: at + Vec2::new(100., 20.) })),
                    (t_zoom + 64, Some(Contact::Up { id: 0, position: at + Vec2::new(100., 20.) })),
                    (t_zoom + 664, None),
                ] {
                    run(&mut touch, &mut left, &mut post_pinch, &mut pinch_zoom, &mut scrolled_before_pinch, t, contact);
                }
                assert_eq!(left, None);
                assert!(
                    !post_pinch.iter().any(|p| matches!(
                        p,
                        Pointer::Down { .. } | Pointer::Up { .. } | Pointer::Move { pressed: Some(_), .. }
                    )),
                    "canceled press must not resume after pinch (drag_scroll={drag_scroll}, delay={delay}): {post_pinch:?}"
                );
                assert!(touch.arena.gesture.fingers().is_empty());
            }
        }
    }
}
