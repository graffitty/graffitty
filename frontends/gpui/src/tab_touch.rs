//! TabStrip touch model on phones: a finger on a tab selects it and drags
//! it once it moves 6 pt; held still 0.5 s on a tab or its × it opens the
//! tab menu while still down. The strip itself never scrolls under a finger
//! (‹ › and the all-tabs menu reach the rest).
//!
//! The strip claims the contact from GPUI's recognizer, which would scroll
//! the strip and drag only after its own long press.
use super::*;
use std::time::{Duration, Instant};

/// TabStrip: movement that turns a press into a drag, or ends a hold.
const DRAG_SLOP: f32 = 6.;
/// TabStrip._touch_hold.
const HOLD: Duration = Duration::from_millis(500);

/// The gap between the finger and the dragged tab's label.
const LABEL_LIFT: f32 = 18.;
const LABEL_WIDTH: f32 = 280.;

/// One finger on the strip.
pub(crate) struct TabTouch {
    contact: u64,
    tab: u64,
    empty: Option<usize>,
    start: Point<Pixels>,
    pub(crate) point: Point<Pixels>,
    /// Present only for a contact that began on the close button.
    close: Option<Rc<ClosePress>>,
    was_selected: bool,
    /// The hold opened the tab menu: lifting does nothing more.
    held: bool,
    pub(crate) dragging: bool,
    /// The tab's caption when the drag began. A Sessions preview can hide the tab.
    caption: SharedString,
    began: Instant,
}

impl TabTouch {
    pub(super) fn close_armed_at(&self, point: Point<Pixels>) -> bool {
        self.close.as_ref().is_some_and(|close| close.contains(point))
    }
}

/// The visible close button can move under a stationary finger during tab layout.
struct ClosePress {
    bounds: std::cell::Cell<Option<Bounds<Pixels>>>,
    hold_allowed: std::cell::Cell<bool>,
}

impl ClosePress {
    fn new(bounds: Bounds<Pixels>) -> Self {
        Self { bounds: std::cell::Cell::new(Some(bounds)), hold_allowed: std::cell::Cell::new(true) }
    }

    fn contains(&self, point: Point<Pixels>) -> bool {
        self.bounds.get().is_some_and(|bounds| bounds.contains(&point))
    }

    fn layout(&self, bounds: Option<Bounds<Pixels>>, point: Point<Pixels>) {
        if self.bounds.get().is_some() {
            self.bounds.set(bounds.filter(|bounds| bounds.contains(&point)));
        }
    }

    fn moved(&self, point: Point<Pixels>, past_slop: bool) {
        self.layout(self.bounds.get(), point);
        if past_slop { self.hold_allowed.set(false); }
    }

    fn can_hold(&self, point: Point<Pixels>) -> bool {
        self.hold_allowed.get() && self.contains(point)
    }
}

/// What a finger moving from `start` to `point` on the strip does now.
#[derive(Debug, PartialEq)]
enum Motion {
    Still,
    /// Past the slop on a tab: it starts dragging the tab.
    Drag,
    /// Past the slop on a ×: the hold ends, nothing drags.
    Leave,
}

fn motion(start: Point<Pixels>, point: Point<Pixels>, on_close: bool) -> Motion {
    if ((point - start).magnitude() as f32) <= DRAG_SLOP {
        Motion::Still
    } else if on_close {
        Motion::Leave
    } else {
        Motion::Drag
    }
}

#[derive(Debug, PartialEq, Eq)]
enum HoldOutcome {
    Ignore,
    Cancel,
    Open,
}

fn hold_outcome(
    touch: Option<&TabTouch>,
    contact: Option<(u64, Instant)>,
    active: bool,
    tab_exists: bool,
) -> HoldOutcome {
    let Some(touch) = touch.filter(|t| Some((t.contact, t.began)) == contact) else {
        return HoldOutcome::Ignore;
    };
    if !active {
        return HoldOutcome::Cancel;
    }
    if touch.dragging
        || touch.held
        || motion(touch.start, touch.point, touch.close.is_some()) != Motion::Still
        || !touch.close.as_ref().is_none_or(|close| close.can_hold(touch.point))
    {
        return HoldOutcome::Ignore;
    }
    if !tab_exists {
        return HoldOutcome::Cancel;
    }
    HoldOutcome::Open
}

impl Desktop {
    /// TabStrip._tab_input / _touch_input: claims a finger landing on strip
    /// tab `tab`, or on its × (right, 24 pt, inset 4) where it `shows_close`.
    pub(crate) fn tab_touch_target(&self, tab: u64, empty: Option<usize>, shows_close: bool, cx: &mut Context<Self>) -> AnyElement {
        let owner = cx.weak_entity();
        let pressed = self.tab_strip.touch.as_ref().filter(|t| t.tab == tab)
            .and_then(|t| Some((t.close.clone()?, t.point)));
        canvas(
            move |bounds, window, _| {
                let close = shows_close.then(|| Bounds::new(
                    point(bounds.right() - px(28.), bounds.center().y - px(12.)),
                    size(px(24.), px(24.)),
                ));
                if let Some((pressed, point)) = &pressed { pressed.layout(close, *point); }
                (window.insert_hitbox(bounds, HitboxBehavior::Normal), close)
            },
            move |_, (hitbox, close), window, _| {
                window.on_mouse_event(move |e: &TouchEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture || e.phase != TouchPhase::Started || !hitbox.is_hovered(window) {
                        return;
                    }
                    let claimed = owner.update(cx, |ui, cx| ui.tab_touch_began(tab, empty, close, e, window, cx)).unwrap_or(false);
                    if claimed {
                        cx.stop_propagation();
                    }
                });
            },
        )
        .absolute()
        .inset_0()
        .into_any_element()
    }

    /// Follows the finger the strip claimed, wherever it goes.
    pub(crate) fn tab_touch_follower(&self, cx: &mut Context<Self>) -> AnyElement {
        let owner = cx.weak_entity();
        canvas(
            |_, _, _| {},
            move |_, _, window, _| {
                window.on_mouse_event(move |e: &TouchEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture || e.phase == TouchPhase::Started {
                        return;
                    }
                    let claimed = owner.update(cx, |ui, cx| ui.tab_touch_contact(e, window, cx)).unwrap_or(false);
                    if claimed {
                        cx.stop_propagation();
                    }
                });
            },
        )
        .absolute()
        .size_0()
        .into_any_element()
    }

    fn tab_touch_began(&mut self, tab: u64, empty: Option<usize>, close: Option<Bounds<Pixels>>, e: &TouchEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.touch.enabled || self.tab_strip.touch.is_some() {
            return false;
        }
        let on_close = close.is_some_and(|b| b.contains(&e.position));
        let was_selected = empty.map_or(self.tab == Some(tab), |slot| self.empty_slot == Some((tab, slot)));
        let scroll = self.lists.get("tab-strip", true).handle().offset().x;
        self.tab_press = Some(tab_bar::TabPress { id: tab, x: e.position.x, detached_grab: e.position, was_selected, scroll });
        self.tab_strip.touch = Some(TabTouch {
            contact: e.id.0,
            empty,
            tab,
            start: e.position,
            point: e.position,
            close: close.filter(|_| on_close).map(|b| Rc::new(ClosePress::new(b))),
            was_selected,
            held: false,
            dragging: false,
            caption: if empty.is_some() { "-".into() } else { self.tab_caption(tab).into() },
            began: Instant::now(),
        });
        // As a mouse press does, take the shared size back from another client.
        self.note_main_activity(true, cx);
        // The emulated press selects the tab; a × press does not.
        if let Some(slot) = empty {
            if !was_selected { self.show_empty_slot(tab, slot, cx); }
        } else if !on_close && !was_selected {
            let result = self.select(Some(tab));
            self.result(result, cx);
        }
        self.time_tab_hold(window, cx);
        cx.notify();
        true
    }

    /// TabStrip._touch_hold: a finger still after 0.5 s opens the tab menu.
    fn time_tab_hold(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let contact = self.tab_strip.touch.as_ref().map(|t| (t.contact, t.began));
        cx.spawn_in(window, async move |ui, cx| {
            cx.background_executor().timer(HOLD).await;
            let _ = ui.update_in(cx, |ui, window, cx| {
                let tab_exists = ui.tab_strip.touch.as_ref().is_some_and(|t| match t.empty {
                    Some(slot) => ui.empty_slot == Some((t.tab, slot)) && ui.empty_slots().contains(&(t.tab, slot)),
                    None => ui.state.tabs.contains_key(&t.tab),
                });
                match hold_outcome(ui.tab_strip.touch.as_ref(), contact, window.is_window_active(), tab_exists) {
                    HoldOutcome::Ignore => {}
                    HoldOutcome::Cancel => ui.finish_tab_touch(true, window, cx),
                    HoldOutcome::Open => {
                        if let Some(touch) = ui.tab_strip.touch.as_mut() {
                            touch.held = true;
                            if let Some(slot) = touch.empty {
                                ui.empty_context = Some((touch.tab, slot, touch.start));
                            } else {
                                ui.title_context = Some((WorkspaceTarget::Tab(touch.tab), touch.start));
                            }
                            cx.notify();
                        }
                    }
                }
            });
        }).detach();
    }

    fn tab_touch_contact(&mut self, e: &TouchEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(touch) = self.tab_strip.touch.as_mut().filter(|t| t.contact == e.id.0) else {
            return false;
        };
        let previous_x = touch.point.x;
        touch.point = e.position;
        match e.phase {
            TouchPhase::Moved => {
                let movement = motion(touch.start, touch.point, touch.close.is_some());
                if let Some(close) = &touch.close { close.moved(touch.point, movement == Motion::Leave); }
                if !touch.held && !touch.dragging && movement == Motion::Drag {
                    touch.dragging = true;
                    let tab = touch.tab;
                    self.dragging_tab = Some(tab);
                    self.tab_strip.dropped = None;
                    self.tab_strip.empty_drag = touch.empty.map(|slot| (tab, slot));
                    self.tab_strip.spring_hover = None;
                    self.tab_strip.spring_origin = None;
                    self.tab_drag = Default::default();
                    self.tab_strip.carried = self.tab_strip.empty_drag.is_none().then(|| self.snapshot_tab(tab)).flatten();
                }
                if self.tab_strip.touch.as_ref().is_some_and(|t| t.dragging) {
                    let id = self.tab_strip.touch.as_ref().map(|t| t.tab).unwrap_or_default();
                    if self.tab_strip.empty_drag.is_none() && self.update_tab_sessions_drop(id, e.position, window, cx) {
                        self.tab_drag = Default::default();
                        cx.notify();
                        return true;
                    }
                    // As the mouse does: a pause over another tab opens it,
                    // and the workspace then previews joining it.
                    if self.tab_strip.empty_drag.is_none() && e.position.y < px(self.tab_bar_height()) {
                        self.track_tab_drag_spring(id, e.position, window, cx);
                    } else {
                        self.tab_strip.spring_hover = None;
                    }
                    if self.tab_strip.empty_drag.is_none() && self.touch_tab_joins(id, e.position, window) {
                        self.cross_window_tab_motion(id, None, "", e.position, false, window, cx);
                    } else {
                        pane_drag::window_drop::clear(cx);
                    }
                    self.update_tab_drag_target(id, e.position.x, Instant::now());
                    window.request_animation_frame();
                    cx.notify();
                }
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                let cancelled = e.phase == TouchPhase::Cancelled;
                if !cancelled && touch.dragging && previous_x != e.position.x {
                    let id = touch.tab;
                    self.update_tab_drag_target(id, e.position.x, Instant::now());
                }
                self.finish_tab_touch(cancelled, window, cx);
            }
            _ => {}
        }
        true
    }

    /// The dragged tab's caption above the finger, once it leaves the strip.
    /// The strip itself draws the lifted tab.
    pub(crate) fn tab_touch_label(&self, window: &Window) -> Option<impl IntoElement + use<>> {
        let touch = self.tab_strip.touch.as_ref().filter(|touch| touch.dragging)?;
        if tab_bar::in_reorder_band(touch.point, window.viewport_size(), self.tab_bar_height()) {
            return None;
        }
        let label = div()
            .id("tab-drag-label")
            .flex_none()
            .max_w(px(LABEL_WIDTH))
            .px(px(12.))
            .py(px(6.))
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(touch_selection::ACCENT))
            .bg(rgba(0x242b3be0))
            .text_size(px(14.))
            .text_color(rgb(0xf1f5fb))
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .child(touch.caption.clone());
        // An empty box at the finger centres the label over it.
        Some(div()
            .absolute()
            .left(touch.point.x)
            .top(touch.point.y - px(LABEL_LIFT))
            .size_0()
            .flex()
            .justify_center()
            .items_end()
            .child(label))
    }

    /// Whether a finger lifting at `at` joins the dragged tab into the shown one.
    fn touch_tab_joins(&self, tab: u64, at: Point<Pixels>, window: &Window) -> bool {
        self.tab.is_some_and(|shown| shown != tab)
            && !tab_bar::in_reorder_band(at, window.viewport_size(), self.tab_bar_height())
            && self.on_canvas(at, window)
    }

    /// Clears any active strip touch contact or touch drag on window blur.
    pub(super) fn cancel_tab_touch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_tab_touch(true, window, cx);
    }

    fn finish_tab_touch(&mut self, cancelled: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(touch) = self.tab_strip.touch.take() else { return };
        if touch.dragging {
            // TabStrip.commit_drag.
            let lifted = self.tab_lift_at(touch.point);
            self.dragging_tab = None;
            pane_drag::window_drop::clear(cx);
            let mut handled = touch.empty.is_none() && !cancelled && self.finish_tab_sessions_drop(touch.tab, touch.point, window, cx);
            if touch.empty.is_none() && !handled && !cancelled && self.touch_tab_joins(touch.tab, touch.point, window)
                && self.merge_tab_into_own_canvas(touch.tab, touch.point, window, cx)
            {
                self.keep_tab_drag_destination(cx);
                handled = true;
            }
            if !handled {
                self.restore_tab_drag_previews(cx);
            }
            let target = self.tab_drag.target.filter(|_| !cancelled && !handled);
            match (target, lifted) {
                (Some(target), Some(lifted)) if target != touch.tab => {
                    let result = self.reorder_tab(touch.tab, target);
                    if result.is_ok() {
                        self.hold_dropped_order(touch.tab, lifted, cx);
                    } else {
                        self.tab_drag = Default::default();
                    }
                    self.result(result, cx);
                }
                _ => self.tab_drag = Default::default(),
            }
        } else if !touch.held && !cancelled {
            if touch.close.is_some() {
                // A × press counts where the finger lifts on it.
                let bounds = self.tab_hit_bounds.borrow().iter().find(|(id, _)| *id == touch.tab).map(|(_, b)| *b);
                if let Some(bounds) = bounds
                    && self.state.tabs.contains_key(&touch.tab)
                    && bounds.contains(&touch.point) && touch.close_armed_at(touch.point)
                {
                    let width = f32::from(bounds.size.width);
                    self.close_tab_from_strip(touch.tab, width, cx);
                }
            } else if touch.was_selected && touch.empty.map_or(self.tab == Some(touch.tab), |slot| self.empty_slot == Some((touch.tab, slot))) {
                // TerminalTabBar: tapping the selected tab arms the prefix.
                self.prefix_trigger = None;
                self.prefix = !self.prefix;
            }
        }
        self.tab_strip.empty_drag = None;
        self.tab_press = None;
        window.request_animation_frame();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{ClosePress, HoldOutcome, Motion, TabTouch, hold_outcome, motion};
    use gpui::{Bounds, point, px, size};
    use std::time::Instant;

    #[test]
    fn close_contact_stays_disarmed_after_leaving_or_losing_the_button() {
        let bounds = Bounds::new(point(px(50.), px(10.)), size(px(24.), px(24.)));
        let center = bounds.center();
        for changed in [None, Some(Bounds::new(point(px(80.), px(10.)), bounds.size))] {
            let press = ClosePress::new(bounds);
            press.layout(changed, center);
            press.layout(Some(bounds), center);
            assert!(!press.contains(center));
            assert!(!press.can_hold(center));
        }
        let press = ClosePress::new(bounds);
        assert!(press.can_hold(center));
        press.moved(point(px(72.), center.y), true);
        press.moved(center, false);
        assert!(press.contains(center));
        assert!(!press.can_hold(center));
        press.moved(point(px(80.), center.y), true);
        press.moved(center, false);
        assert!(!press.contains(center));
    }


    #[test]
    fn six_points_turn_a_press_into_a_drag_except_on_a_close() {
        let start = point(px(100.), px(20.));
        assert_eq!(motion(start, point(px(105.), px(20.)), false), Motion::Still);
        assert_eq!(motion(start, point(px(107.), px(20.)), false), Motion::Drag);
        assert_eq!(motion(start, point(px(107.), px(20.)), true), Motion::Leave);
    }

    #[test]
    fn hold_timer_cancels_inactive_window_or_removed_tab() {
        let began = Instant::now();
        let start = point(px(40.), px(16.));
        let mut touch = TabTouch {
            contact: 3,
            empty: None,
            tab: 11,
            start,
            point: start,
            close: None,
            was_selected: true,
            held: false,
            dragging: false,
            caption: Default::default(),
            began,
        };
        let contact = Some((3, began));
        assert_eq!(hold_outcome(Some(&touch), contact, true, true), HoldOutcome::Open);
        assert_eq!(hold_outcome(Some(&touch), contact, false, true), HoldOutcome::Cancel);
        assert_eq!(hold_outcome(Some(&touch), contact, true, false), HoldOutcome::Cancel);
        assert_eq!(hold_outcome(Some(&touch), Some((4, began)), false, true), HoldOutcome::Ignore);
        assert_eq!(hold_outcome(None, contact, false, true), HoldOutcome::Ignore);
        touch.empty = Some(1);
        assert_eq!(hold_outcome(Some(&touch), contact, true, true), HoldOutcome::Open);
        assert_eq!(hold_outcome(Some(&touch), contact, true, false), HoldOutcome::Cancel);
        touch.dragging = true;
        assert_eq!(hold_outcome(Some(&touch), contact, true, true), HoldOutcome::Ignore);
        assert_eq!(hold_outcome(Some(&touch), contact, false, true), HoldOutcome::Cancel);
    }
}
