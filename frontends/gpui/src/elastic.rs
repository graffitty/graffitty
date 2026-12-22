//! Godot's `ElasticScrollContainer` for GPUI lists: trackpad pans scroll by
//! the distance travelled and pull past either end with the terminal's rubber
//! band, which springs back; wheels keep their steps and never stretch.
//!
//! The shared `scroll::ElasticGesture` owns the motion, as Godot's
//! `ElasticScroller` does; this adapter feeds it a tracked element's scroll
//! events and draws its offset and pull through the element's `ScrollHandle`.
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::Instant;

use std::collections::HashMap;

use gpui::{point, px, App, Pixels, Point, ScrollHandle, ScrollEvent, ScrollWheelHook, StatefulInteractiveElement, TouchPhase, Window};
use graffitty_scene_core::scroll::{ElasticGesture, Scroller};
use graffitty_workspace_core::motion::SlideClock;

/// Seconds on one clock shared by every list's gesture times.
fn now() -> f64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f64()
}

struct Motion {
    band: ElasticGesture,
    horizontal: bool,
    /// Fold vertical wheel/trackpad deltas into horizontal scroll (Godot's
    /// tab strip does; TouchKeyBar does not). Touch drags never fold axes.
    fold_vertical: bool,
    /// Allow rubber-band pulling when `max_offset == 0` (Godot's
    /// ServerBrowserPage disables touch drag when all rows fit).
    pull_unscrollable: bool,
    /// A frame is already scheduled to advance the release.
    pumping: bool,
    /// About advances its spring when the selectable text is rendered.
    dialog: bool,
    release: Option<(f64, Option<SlideClock>)>,
    /// Points one wheel notch scrolls, when the list sets its own (Godot's
    /// tab strip: 64); otherwise GPUI's line height.
    wheel_step: Option<f32>,
}

/// One scrolling list's handle and rubber band, kept across renders by
/// [`Lists`]. A horizontal strip also scrolls with vertical swipes, as Godot's
/// tab strip folds both axes.
#[derive(Clone)]
pub struct ElasticList {
    handle: Rc<ScrollHandle>,
    motion: Rc<RefCell<Motion>>,
}

impl Default for ElasticList {
    fn default() -> Self { Self::new(false) }
}

impl ElasticList {
    fn new(horizontal: bool) -> Self {
        let handle = Rc::new(ScrollHandle::new());
        let motion = Rc::new(RefCell::new(Motion {
            band: ElasticGesture::default(),
            horizontal,
            fold_vertical: horizontal,
            pull_unscrollable: true,
            pumping: false,
            dialog: false,
            release: None,
            wheel_step: None,
        }));
        let list = Self { handle, motion };
        let handle = Rc::downgrade(&list.handle);
        let motion = list.motion.clone();
        list.handle.set_wheel_hook(Some(ScrollWheelHook(Rc::new(move |event, window, cx| {
            handle.upgrade().is_some_and(|handle| Self { handle, motion: motion.clone() }.wheel(event, window, cx))
        }))));
        list
    }

    pub fn handle(&self) -> &ScrollHandle {
        &self.handle
    }

    /// A finger, fling or spring-back is moving the list (Godot's
    /// `ElasticScroller.is_active`): content must not be scrolled under it.
    pub fn active(&self) -> bool {
        let motion = self.motion.borrow();
        motion.band.active() || motion.band.needs_tick()
    }

    /// A finger or glide is currently driving the list (`Elastic::scrolling`),
    /// as opposed to a spring-back release already playing out.
    #[cfg_attr(not(any(target_os = "android", target_os = "ios")), allow(dead_code))]
    pub fn scrolling(&self) -> bool {
        self.motion.borrow().band.elastic.scrolling()
    }

    /// Releases an active finger pull into its spring-back animation, e.g. when
    /// a mobile window deactivates before delivering touch-up.
    #[cfg_attr(not(any(target_os = "android", target_os = "ios")), allow(dead_code))]
    pub fn release_pull(&self, window: &mut Window) {
        if !self.scrolling() {
            return;
        }
        self.pan(Point::default(), TouchPhase::Cancelled, now());
        self.pump(window);
    }

    pub fn set_wheel_step(&self, step: Option<f32>) {
        self.motion.borrow_mut().wheel_step = step;
    }

    pub fn set_fold_vertical(&self, fold: bool) {
        self.motion.borrow_mut().fold_vertical = fold;
    }

    pub fn set_pull_unscrollable(&self, pull: bool) {
        self.motion.borrow_mut().pull_unscrollable = pull;
    }

    /// Ends any active elastic stretch or release immediately.
    pub fn reset_elastic(&self) {
        {
            let mut motion = self.motion.borrow_mut();
            let config = motion.band.elastic.config();
            motion.band = ElasticGesture::new(config);
            motion.release = None;
        }
        self.handle.set_overscroll(Point::default());
    }

    /// Puts the list at its start with no pull, release or pending lift,
    /// as a dialog that keeps its list opens. Closed mid-pull or scrolled,
    /// it would otherwise reopen displaced and jump under the next touch.
    pub fn rest_at_start(&self) {
        {
            let mut motion = self.motion.borrow_mut();
            let config = motion.band.elastic.config();
            motion.band = ElasticGesture::new(config);
            motion.release = None;
        }
        self.handle.set_overscroll(Point::default());
        self.handle.set_offset(Point::default());
    }

    /// What the strip's wheel hook does with `event`, for smoke tests.
    pub fn wheel_hook(&self, event: &ScrollEvent) -> bool {
        self.wheel_steps(event)
    }

    /// A finger the app follows itself, not GPUI's recognizer, moves the
    /// list: one phased pan, as the recognizer's touch scroll would be.
    /// Returns whether the list moved or pulled.
    pub fn touch_pan(&self, delta: Point<Pixels>, phase: TouchPhase, window: &mut Window) -> bool {
        let before = (self.handle.offset(), self.handle.overscroll());
        // Direct touch drags move strictly along the list's own axis so
        // diagonal thumb drift never cancels or reverses motion.
        let delta = if self.motion.borrow().horizontal {
            point(delta.x, Pixels::ZERO)
        } else {
            point(Pixels::ZERO, delta.y)
        };
        self.pan(delta, phase, now());
        let moved = (self.handle.offset(), self.handle.overscroll()) != before;
        if moved {
            window.refresh();
        }
        self.pump(window);
        moved
    }

    /// A notched wheel over a list with its own step: either axis moves it
    /// by whole steps, ending any pull, as Godot's TabStrip._gui_input.
    fn wheel_steps(&self, event: &ScrollEvent) -> bool {
        let (step, horizontal) = {
            let motion = self.motion.borrow();
            (motion.wheel_step, motion.horizontal)
        };
        let (Some(step), gpui::ScrollDelta::Lines(lines)) = (step, event.delta) else {
            return false;
        };
        let along = if horizontal { lines.x + lines.y } else { lines.y };
        let at = self.scroller(horizontal);
        let position = (at.offset - f64::from(along * step)).clamp(0., at.max);
        {
            let mut motion = self.motion.borrow_mut();
            motion.band.elastic.reset();
            motion.release = None;
        }
        self.apply(horizontal, position, 0.);
        true
    }

    fn scroller(&self, horizontal: bool) -> Scroller {
        let max = self.handle.max_offset();
        let bounds = self.handle.bounds().size;
        let offset = self.handle.offset();
        let (max, page, offset) = if horizontal {
            (max.x, bounds.width, offset.x)
        } else {
            (max.y, bounds.height, offset.y)
        };
        Scroller { offset: f64::from(-offset).clamp(0., f64::from(max)), max: f64::from(max), bounds: f64::from(page) }
    }

    fn apply(&self, horizontal: bool, position: f64, pull: f64) {
        let mut offset = self.handle.offset();
        let shift: Point<Pixels> = if horizontal {
            offset.x = px(-position as f32);
            point(px(pull as f32), px(0.))
        } else {
            offset.y = px(-position as f32);
            point(px(0.), px(pull as f32))
        };
        self.handle.set_offset(offset);
        self.handle.set_overscroll(shift);
    }

    /// A scroll event over the list. Phased pans move it with the band;
    /// a wheel step ends any pull and scrolls natively.
    fn wheel(&self, event: &ScrollEvent, window: &mut Window, _: &mut App) -> bool {
        if self.wheel_steps(event) {
            return true;
        }
        let mut delta = event.delta.pixel_delta(px(16.));
        if event.source == gpui::ScrollSource::Touch {
            let (horizontal, pull_unscrollable) = {
                let motion = self.motion.borrow();
                (motion.horizontal, motion.pull_unscrollable)
            };
            if horizontal {
                delta.y = Pixels::ZERO;
            } else {
                delta.x = Pixels::ZERO;
            }
            if !pull_unscrollable && self.scroller(horizontal).max <= 0. {
                // Consume touch scroll without pulling when all items fit
                // (ServerBrowserPage.gd:49), so GPUI's native scroll does not
                // take over or clip cards against a tight scroll box.
                if matches!(event.touch_phase, TouchPhase::MomentumMoved) {
                    window.stop_touch_momentum();
                }
                return true;
            }
        }
        let before = (self.handle.offset(), self.handle.overscroll());
        let taken = self.pan(delta, event.touch_phase, now());
        if taken {
            // A fling update that moved nothing ran into an end, or a lift
            // already handed the pulled edge to the spring: stop touch
            // momentum so the next tap clicks instead of braking (GE-10, GE-12).
            let animating = self.motion.borrow().band.elastic.animating();
            if (matches!(event.touch_phase, TouchPhase::MomentumStarted) && animating)
                || (matches!(event.touch_phase, TouchPhase::MomentumMoved)
                    && delta != Point::default()
                    && (self.handle.offset(), self.handle.overscroll()) == before)
            {
                window.stop_touch_momentum();
            }
            if (self.handle.offset(), self.handle.overscroll()) != before {
                window.refresh();
            }
            self.pump(window);
        }
        taken
    }

    /// Godot's `ElasticScrollContainer.elastic_pan` for one scroll event;
    /// `delta` is GPUI's (positive moves the content down or right).
    /// Returns whether the list took it; otherwise native scrolling does.
    pub(crate) fn pan(&self, delta: Point<Pixels>, phase: TouchPhase, now: f64) -> bool {
        let Some(mut gesture) = crate::scroll_bar::scroll_gesture(phase, now) else {
            let mut motion = self.motion.borrow_mut();
            if motion.band.active() || motion.band.elastic.stretch() != 0. || motion.release.is_some() {
                motion.band.elastic.reset();
                motion.release = None;
                drop(motion);
                self.handle.set_overscroll(Point::default());
            }
            return false;
        };
        // Cancelled touch pans (e.g. mobile gesture arbitration or OS cancel)
        // must release into the spring instead of stranding the pull.
        if phase == TouchPhase::Cancelled {
            gesture.ended = true;
            gesture.hold_end = false;
        }
        let (horizontal, fold_vertical) = {
            let motion = self.motion.borrow();
            (motion.horizontal, motion.fold_vertical)
        };
        let (along, across) = if horizontal {
            if fold_vertical {
                (delta.x + delta.y, Pixels::ZERO)
            } else {
                (delta.x, delta.y)
            }
        } else {
            (delta.y, delta.x)
        };
        // A mostly perpendicular pan belongs to whatever scrolls that way.
        if across.abs() > along.abs() && !self.motion.borrow().band.active() {
            return false;
        }
        let at = self.scroller(horizontal);
        let (position, pull) = {
            let mut motion = self.motion.borrow_mut();
            let animating = motion.band.elastic.animating();
            let position = motion.band.scroll(at.offset, at.max, at.bounds, -f64::from(along), Some(gesture), now);
            if motion.dialog {
                if !motion.band.elastic.animating() {
                    motion.release = None;
                } else if !animating {
                    motion.release = Some((now, None));
                }
            }
            (position, motion.band.elastic.stretch())
        };
        self.apply(horizontal, position, pull);
        true
    }

    /// Advances a release or a held end; returns whether it needs more frames.
    fn settle(&self, now: f64) -> bool {
        let horizontal = self.motion.borrow().horizontal;
        let at = self.scroller(horizontal);
        let (more, pull) = {
            let mut motion = self.motion.borrow_mut();
            // The first dialog paint after lift can be late. Start there at
            // the visible pull and bound subsequent hitches with the shared clock.
            let sample = match motion.release.as_mut() {
                Some((start, clock)) => *start + f64::from(clock.get_or_insert_with(|| SlideClock::new(now)).tick(now)),
                None => now,
            };
            motion.band.tick(sample, at, true);
            if !motion.band.elastic.animating() {
                motion.release = None;
            }
            (motion.band.needs_tick(), motion.band.elastic.stretch())
        };
        self.apply(horizontal, at.offset, pull);
        more
    }

    /// Keep the text and thumb on the same release sample. The scroll hook
    /// notifies the owning view on lift, then the view requests its own frames.
    pub(crate) fn dialog_frame(&self, window: &Window) {
        let needs_tick = {
            let mut motion = self.motion.borrow_mut();
            motion.dialog = true;
            motion.band.needs_tick()
        };
        if needs_tick && self.settle(now()) {
            window.request_animation_frame();
        }
    }

    /// Settle each frame until the band rests, as Godot's `_advance` does.
    fn pump(&self, window: &mut Window) {
        let dialog_needs_frame = {
            let mut motion = self.motion.borrow_mut();
            if !motion.band.needs_tick() {
                return;
            }
            if motion.dialog {
                true
            } else if motion.pumping {
                return;
            } else {
                motion.pumping = true;
                false
            }
        };
        if dialog_needs_frame {
            window.refresh();
            return;
        }
        let list = self.clone();
        window.on_next_frame(move |window, _| {
            list.motion.borrow_mut().pumping = false;
            let before = list.handle.overscroll();
            let more = list.settle(now());
            if list.handle.overscroll() != before {
                window.refresh();
            }
            if more {
                list.pump(window);
            }
        });
    }
}

/// Lists owned by a single window, retained across its renders.
#[derive(Default)]
pub(crate) struct Lists(RefCell<HashMap<String, ElasticList>>);

impl Lists {
    pub(crate) fn get(&self, key: &str, horizontal: bool) -> ElasticList {
        let mut lists = self.0.borrow_mut();
        if let Some(list) = lists.get(key) { return list.clone(); }
        let list = ElasticList::new(horizontal);
        lists.insert(key.to_owned(), list.clone());
        list
    }
}

/// Rubber-band scrolling for an element that already has `overflow_*_scroll`.
pub trait Elastic: StatefulInteractiveElement + Sized {
    /// Pull past the vertical ends of this window’s list.
    fn elastic_y(self, list: &ElasticList) -> Self {
        self.track_scroll(list.handle()).restrict_scroll_to_axis()
    }
}

impl<E: StatefulInteractiveElement> Elastic for E {}

/// The bar's width and shortest thumb, as the terminal's (`scroll_bar.rs`).
const BAR_WIDTH: f32 = 8.;
const MIN_THUMB: f64 = 20.;

thread_local! {
    /// The thumb being dragged: its list, the pointer y and offset at the press.
    static BAR_DRAG: std::cell::Cell<Option<(gpui::WindowId, gpui::EntityId, f32, f32)>> = const { std::cell::Cell::new(None) };
}

pub(super) fn cancel_bar_drag(window: gpui::WindowId) {
    BAR_DRAG.with(|drag| {
        if drag.get().is_some_and(|(owner, ..)| owner == window) { drag.set(None); }
    });
}

/// The thumb's (start, length) along a track of `page` points.
fn thumb(page: f32, offset: f32, max: f32, stretch: f32) -> (f32, f32) {
    let (start, length) = graffitty_scene_core::scroll::scroll_thumb(
        f64::from(page), f64::from(offset), f64::from(max), f64::from(page), f64::from(stretch), MIN_THUMB,
    );
    (start as f32, length as f32)
}

/// Godot ScrollBar's drag: the offset moves by the pointer's travel over the
/// track left beside the thumb, in proportion to the range.
fn dragged(at: f32, travel: f32, page: f32, thumb: f32, max: f32) -> f32 {
    let free = (page - thumb).max(1.);
    (at + travel * max / free).clamp(0., max)
}

/// ElasticScrollContainer's vertical bar for the list under `key`: 8 pt at
/// the right edge while it overflows, its thumb shortening against a pulled
/// end (ElasticBarSkin); dragging the thumb scrolls. Add it as the scrolling
/// element's last child.
pub fn bar(list: ElasticList) -> impl gpui::IntoElement {
    use gpui::{canvas, fill, Bounds, DispatchPhase, HitboxBehavior, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Styled, rgba, size};
    let id = Rc::as_ptr(&list.motion) as usize;
    let paint = list.clone();
    canvas(
        move |_, window, cx| {
            // The list's own box: this canvas scrolls with the content.
            let handle = list.handle();
            let (area, max) = (handle.bounds(), f32::from(handle.max_offset().y));
            (max > 0.).then(|| {
                let track = Bounds::new(point(area.right() - px(BAR_WIDTH), area.top()), size(px(BAR_WIDTH), area.size.height));
                let mount = window.use_keyed_state(("elastic-thumb", id), cx, |win, cx| {
                    let owner = win.window_handle().window_id();
                    let mount = cx.entity_id();
                    cx.on_release(move |_: &mut (), _| {
                        BAR_DRAG.with(|d| {
                            if d.get().is_some_and(|(w, id, ..)| (w, id) == (owner, mount)) { d.set(None); }
                        });
                    }).detach();
                });
                (track, window.insert_hitbox(track, HitboxBehavior::Normal), mount.entity_id())
            })
        },
        move |_, prepared, window, _| {
            let Some((track, hitbox, id)) = prepared else { return };
            let handle = paint.handle().clone();
            let page = f32::from(track.size.height);
            let max = f32::from(handle.max_offset().y);
            let offset = f32::from(-handle.offset().y);
            let (start, length) = thumb(page, offset, max, f32::from(handle.overscroll().y));
            let owner = window.window_handle().window_id();
            let dragging = BAR_DRAG.with(|d| d.get()).is_some_and(|(w, list, ..)| (w, list) == (owner, id));
            let capsule = Bounds::new(point(track.left() + px(1.5), track.top() + px(start)), size(px(BAR_WIDTH - 3.), px(length)));
            let color = if dragging { rgba(0xc4c4c4c0) } else { rgba(0x9e9e9e8c) };
            window.paint_quad(fill(capsule, color).corner_radii(px((BAR_WIDTH - 3.) / 2.)));
            let thumb_hit = Bounds::new(point(track.left(), track.top() + px(start)), size(track.size.width, px(length)));
            window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble && e.button == MouseButton::Left && hitbox.is_hovered(window) && thumb_hit.contains(&e.position) {
                    BAR_DRAG.with(|d| d.set(Some((owner, id, f32::from(e.position.y), offset))));
                    window.refresh();
                    cx.stop_propagation();
                }
            });
            let moved = handle.clone();
            window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, _| {
                let Some((w, list, pressed, at)) = BAR_DRAG.with(|d| d.get()) else { return };
                if w != owner || list != id { return; }
                if e.pressed_button != Some(MouseButton::Left) { cancel_bar_drag(owner); return; }
                if phase == DispatchPhase::Capture {
                    let max = f32::from(moved.max_offset().y);
                    let to = dragged(at, f32::from(e.position.y) - pressed, page, length, max);
                    moved.set_offset(point(moved.offset().x, px(-to)));
                    window.refresh();
                }
            });
            window.on_mouse_event(move |e: &MouseUpEvent, phase, window, _| {
                if phase == DispatchPhase::Capture && e.button == MouseButton::Left && BAR_DRAG.with(|d| d.get()).is_some_and(|(w, list, ..)| (w, list) == (owner, id)) {
                    BAR_DRAG.with(|d| d.set(None));
                    window.refresh();
                }
            });
        },
    )
    // Keep the zero-size marker at the content origin. Pinning it to the
    // border makes GPUI count the leading padding twice in the scroll range.
    // The track itself uses the scroll handle's bounds.
    .absolute()
    .size_0()
}

/// The same bar for a list that keeps its own pixel scroll (Godot's
/// TabListRows): `offset` of `max`, `pull` past an end (positive at the
/// bottom). Shown only; add it as the last child of the list's clipping box.
pub fn indicator(offset: f32, max: f32, pull: f32) -> impl gpui::IntoElement {
    use gpui::{canvas, fill, Bounds, Styled, rgba, size};
    canvas(
        |_, _, _| {},
        move |area: Bounds<Pixels>, _, window, _| {
            if max <= 0. {
                return;
            }
            let page = f32::from(area.size.height);
            let (start, length) = thumb(page, offset, max, pull);
            let capsule = Bounds::new(point(area.right() - px(BAR_WIDTH - 1.5), area.top() + px(start)), size(px(BAR_WIDTH - 3.), px(length)));
            window.paint_quad(fill(capsule, rgba(0x9e9e9e8c)).corner_radii(px((BAR_WIDTH - 3.) / 2.)));
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn releasing_list_owner_releases_wheel_callback_state() {
        let lists = super::Lists::default();
        let list = lists.get("test", false);
        let motion = std::rc::Rc::downgrade(&list.motion);
        drop(list);
        assert!(motion.upgrade().is_some());
        drop(lists);
        assert!(motion.upgrade().is_none());
    }

    /// The phases AppKit sends for a two-finger swipe down at the top of a
    /// list, then the lift: the list pulls past its start and springs back.
    #[test]
    fn a_trackpad_pull_past_the_start_springs_back() {
        let list = ElasticList::new(false);
        let mut t = 0.0;
        assert!(list.pan(point(px(0.), px(0.)), TouchPhase::Started, t));
        for _ in 0..10 {
            t += 0.016;
            assert!(list.pan(point(px(0.), px(20.)), TouchPhase::Moved, t));
        }
        let pull = list.handle.overscroll().y;
        assert!(pull < px(0.), "pulled {pull:?}");
        assert_eq!(list.handle.offset().y, px(0.));
        t += 0.016;
        list.pan(point(px(0.), px(0.)), TouchPhase::Ended, t);
        let mut frames = 0;
        while list.settle(t) {
            t += 0.016;
            frames += 1;
            assert!(frames < 400, "never settled");
        }
        assert_eq!(list.handle.overscroll(), Point::default());
        assert!(frames > 5, "sprang back in {frames} frames");
    }

    #[test]
    fn about_release_starts_at_the_visible_pull_even_after_a_late_frame() {
        let list = ElasticList::new(false);
        {
            let mut motion = list.motion.borrow_mut();
            motion.dialog = true;
            motion.band = ElasticGesture::new(graffitty_scene_core::scroll::ElasticConfig::DIRECT_TOUCH);
            // An unmounted test handle has no bounds. Supply the report's
            // viewport for the drag, then let the normal lift start the spring.
            let began = crate::scroll_bar::scroll_gesture(TouchPhase::Started, 0.);
            motion.band.scroll(0., 0., 240., -120., began, 0.);
        }
        list.pan(Point::default(), TouchPhase::Ended, 0.25);
        let pull = list.handle.overscroll().y;
        assert!(pull < px(-20.));
        assert!(list.settle(1.));
        assert_eq!(list.handle.overscroll().y, pull);
        assert!(list.settle(1.016));
        let returning = list.handle.overscroll().y;
        assert!(pull < returning && returning < px(0.));
        assert_eq!(list.handle.offset(), Point::default());
        for i in 2..60 {
            if !list.settle(1. + i as f64 * 0.016) { break; }
        }
        assert_eq!(list.handle.overscroll(), Point::default());
        assert!(!list.active());
    }

    #[test]
    fn cancelled_touch_pull_releases_smoothly_instead_of_stranding() {
        let list = ElasticList::new(false);
        {
            let mut motion = list.motion.borrow_mut();
            motion.dialog = true;
            motion.band = ElasticGesture::new(graffitty_scene_core::scroll::ElasticConfig::DIRECT_TOUCH);
            let began = crate::scroll_bar::scroll_gesture(TouchPhase::Started, 0.);
            motion.band.scroll(0., 0., 240., -120., began, 0.);
        }
        assert!(list.scrolling());
        list.pan(Point::default(), TouchPhase::Cancelled, 0.25);
        assert!(!list.scrolling());
        assert!(list.active());
        assert!(list.motion.borrow().release.is_some());
        let pull = list.handle.overscroll().y;
        assert!(pull < px(-20.), "pulled {pull:?}");
        assert!(list.settle(1.));
        assert_eq!(list.handle.overscroll().y, pull);
        let mut frames = 0;
        let mut t = 1.016;
        while list.settle(t) {
            t += 0.016;
            frames += 1;
            assert!(frames < 120, "never settled");
        }
        assert!(frames > 5, "released in {frames} frames");
        assert_eq!(list.handle.overscroll(), Point::default());
        assert!(!list.active());
    }

    #[test]
    fn about_dialog_flick_release_keeps_spring_through_momentum_phases() {
        let list = ElasticList::new(false);
        {
            let mut motion = list.motion.borrow_mut();
            motion.dialog = true;
            motion.band = ElasticGesture::new(graffitty_scene_core::scroll::ElasticConfig::DIRECT_TOUCH);
            let began = crate::scroll_bar::scroll_gesture(TouchPhase::Started, 0.);
            motion.band.scroll(0., 0., 240., -40., began, 0.);
            let moved = crate::scroll_bar::scroll_gesture(TouchPhase::Moved, 0.016);
            motion.band.scroll(0., 0., 240., -80., moved, 0.016);
        }
        list.pan(Point::default(), TouchPhase::Ended, 0.032);
        let pull = list.handle.overscroll().y;
        assert!(pull < px(-20.), "pulled {pull:?}");
        assert!(list.motion.borrow().release.is_some());
        // Synthetic mobile momentum phases right after lift must not snap or
        // clear the dialog release clock.
        list.pan(Point::default(), TouchPhase::MomentumStarted, 0.032);
        assert_eq!(list.handle.overscroll().y, pull);
        list.pan(point(px(0.), px(24.)), TouchPhase::MomentumMoved, 0.048);
        assert_eq!(list.handle.overscroll().y, pull);
        list.pan(Point::default(), TouchPhase::MomentumEnded, 0.064);
        assert_eq!(list.handle.overscroll().y, pull);
        assert!(list.motion.borrow().release.is_some());

        assert!(list.settle(0.5));
        assert_eq!(list.handle.overscroll().y, pull);
        let mut frames = 0;
        let mut t = 0.516;
        while list.settle(t) {
            t += 0.016;
            frames += 1;
            assert!(frames < 120, "never settled");
        }
        assert!(frames > 5, "sprang back in {frames} frames");
        assert_eq!(list.handle.offset(), Point::default());
        assert_eq!(list.handle.overscroll(), Point::default());
        assert!(!list.active());
    }

    #[test]
    fn reset_elastic_and_unphased_wheel_clear_pending_dialog_release() {
        let list = ElasticList::new(false);
        {
            let mut motion = list.motion.borrow_mut();
            motion.dialog = true;
            motion.band = ElasticGesture::new(graffitty_scene_core::scroll::ElasticConfig::DIRECT_TOUCH);
            let began = crate::scroll_bar::scroll_gesture(TouchPhase::Started, 0.);
            motion.band.scroll(0., 0., 240., -120., began, 0.);
        }
        list.pan(Point::default(), TouchPhase::Ended, 0.25);
        assert!(list.motion.borrow().release.is_some());
        list.reset_elastic();
        assert!(!list.active());
        assert!(list.motion.borrow().release.is_none());
        assert_eq!(list.handle.overscroll(), Point::default());

        {
            let mut motion = list.motion.borrow_mut();
            let began = crate::scroll_bar::scroll_gesture(TouchPhase::Started, 1.);
            motion.band.scroll(0., 0., 240., -120., began, 1.);
        }
        list.pan(Point::default(), TouchPhase::Ended, 1.25);
        assert!(list.motion.borrow().release.is_some());
        assert!(!list.pan(point(px(0.), px(24.)), TouchPhase::Unphased, 1.3));
        assert!(list.motion.borrow().release.is_none());
        assert_eq!(list.handle.overscroll(), Point::default());
    }

    /// A mouse wheel never stretches and clears a pull, as in Godot.
    #[test]
    fn a_wheel_step_clears_the_pull_and_scrolls_natively() {
        let list = ElasticList::new(false);
        list.pan(point(px(0.), px(0.)), TouchPhase::Started, 0.);
        list.pan(point(px(0.), px(40.)), TouchPhase::Moved, 0.016);
        assert_ne!(list.handle.overscroll(), Point::default());
        assert!(!list.pan(point(px(0.), px(24.)), TouchPhase::Unphased, 0.032));
        assert_eq!(list.handle.overscroll(), Point::default());
    }

    /// The thumb shows the page's share, and a drag over the free
    /// track covers the whole range.
    #[test]
    fn the_bar_thumb_tracks_the_page_and_drags_over_the_range() {
        // Godot: the shortest thumb plus the page's share of the rest.
        let (start, length) = thumb(100., 0., 300., 0.);
        assert_eq!((start, length), (0., 40.));
        assert_eq!(thumb(100., 300., 300., 0.).0, 60.);
        assert_eq!(dragged(0., 60., 100., 40., 300.), 300.);
        assert_eq!(dragged(150., -500., 100., 40., 300.), 0.);
    }

    /// Home's About keeps its list between openings: it reopens at the
    /// top and at rest, even after closing scrolled and mid-pull.
    #[test]
    fn a_reopened_list_rests_at_its_start() {
        let list = ElasticList::new(false);
        list.pan(point(px(0.), px(0.)), TouchPhase::Started, 0.);
        list.pan(point(px(0.), px(40.)), TouchPhase::Moved, 0.016);
        list.handle.set_offset(point(px(0.), px(-80.)));
        assert!(list.active());
        assert_ne!(list.handle.overscroll(), Point::default());
        list.rest_at_start();
        assert!(!list.active());
        assert_eq!((list.handle.offset(), list.handle.overscroll()), (Point::default(), Point::default()));
        // The next drag starts from rest: it pulls from zero, not from the old stretch.
        list.pan(point(px(0.), px(0.)), TouchPhase::Started, 1.);
        list.pan(point(px(0.), px(10.)), TouchPhase::Moved, 1.016);
        let pull = list.handle.overscroll().y;
        assert!(pull < px(0.) && pull > px(-10.), "pulled {pull:?}");
    }

    /// A sideways strip pulls sideways, and vertical swipes move it too.
    #[test]
    fn a_horizontal_strip_folds_vertical_swipes() {
        let list = ElasticList::new(true);
        list.pan(point(px(0.), px(0.)), TouchPhase::Started, 0.);
        list.pan(point(px(0.), px(30.)), TouchPhase::Moved, 0.016);
        assert!(list.handle.overscroll().x < px(0.));
        assert_eq!(list.handle.overscroll().y, px(0.));
    }

    /// Mirrors `mobile_menu_smoke.gd::check_horizontal_scroll`: in the narrow
    /// mobile menu's horizontal icon bar (`set_fold_vertical(false)`), both a
    /// sideways trackpad pan and a 5-step finger drag pull past the left edge
    /// (`overscroll().x < 0`) and spring back cleanly to zero on release.
    #[test]
    fn menu_icons_horizontal_drag_pulls_past_left_edge_and_springs_back() {
        let list = ElasticList::new(true);
        list.set_fold_vertical(false);

        // 1. Sideways trackpad pan past left edge -> spring back to 0.
        let mut t = 1.0;
        assert!(list.pan(point(px(60.), px(0.)), TouchPhase::Started, t));
        t += 0.016;
        assert!(list.pan(point(px(60.), px(0.)), TouchPhase::Moved, t));
        assert!(list.handle.overscroll().x < px(0.), "trackpad pan pulls past left edge");
        assert_eq!(list.handle.overscroll().y, px(0.));
        t += 0.016;
        list.pan(Point::default(), TouchPhase::Ended, t);
        let mut frames = 0;
        while list.settle(t) {
            t += 0.016;
            frames += 1;
            assert!(frames < 400, "trackpad pan never settled");
        }
        assert_eq!(list.handle.overscroll(), Point::default());
        assert!(frames > 0);

        // 2. Sideways finger drag (5 × +15 px) -> spring back to 0.
        t += 1.0;
        assert!(list.pan(Point::default(), TouchPhase::Started, t));
        for _ in 0..5 {
            t += 0.016;
            assert!(list.pan(point(px(15.), px(0.)), TouchPhase::Moved, t));
        }
        assert!(list.handle.overscroll().x < px(0.), "finger drag pulls past left edge");
        assert_eq!(list.handle.overscroll().y, px(0.));
        t += 0.016;
        list.pan(Point::default(), TouchPhase::Ended, t);
        let mut frames = 0;
        while list.settle(t) {
            t += 0.016;
            frames += 1;
            assert!(frames < 400, "finger drag never settled");
        }
        assert_eq!(list.handle.overscroll(), Point::default());
        assert!(frames > 0);
    }
}
