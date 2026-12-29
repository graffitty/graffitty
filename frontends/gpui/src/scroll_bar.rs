//! The workspace's overlay scroll bar for the focused terminal: drag the
//! thumb, hold on the track to page, and a hover fade.
use super::*;
use graffitty_scene_core::scroll::{ScrollGesture, Scroller, PIXELS_PER_ROW};
use graffitty_terminal_core::vt::{screen::Screen, terminal::ScrollViewport};
use std::time::{Duration, Instant};

/// The default bar width; the thumb is a capsule inside it.
const WIDTH: f32 = 8.;
const MIN_THUMB: f64 = 20.;
/// TerminalScrollBar: a held track pages after 0.35 s, then every 0.08 s.
const INITIAL_DELAY: Duration = Duration::from_millis(350);
const REPEAT_DELAY: Duration = Duration::from_millis(80);
/// The hover fade, sine ease-out.
const HOVER_FADE: f32 = 0.15;

/// Pointer state of the bar.
#[derive(Default)]
pub struct BarInput {
    hover: bool,
    pane: Option<u64>,
    /// The thumb drag: pointer y and offset (rows) at the press.
    drag: Option<(f32, f64)>,
    /// A held track: -1 up, 1 down, and the pointer's y in the bar.
    page: Option<(i8, f32)>,
    /// Raw touch contact currently owning the bar's drag or track hold.
    touch: Option<TouchId>,
    generation: u64,
    /// The hover amount fades from `.0` toward the target since `.1`.
    fade: (f32, Option<Instant>, f32),
    /// The bar's top and height, from its last paint.
    bounds: std::rc::Rc<std::cell::Cell<(f32, f32)>>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum TouchAction {
    /// Touch belongs elsewhere; leave propagation intact.
    Ignore,
    /// Claim without disturbing the active touch (e.g. a second finger over the bar).
    Consume,
    /// Begin a bar press at bar-local `y` owned by `id`.
    Press { id: TouchId, y: f32 },
    /// Follow the owned touch to bar-local `y`.
    Move { y: f32 },
    /// Clean lift of the owned touch at bar-local `y`.
    End { y: f32 },
    /// Cancel or drop the owned touch immediately.
    Cancel,
}

impl BarInput {
    pub(super) fn retain_pane(&mut self, pane: Option<u64>) {
        if self.pane != pane {
            self.release();
        }
    }

    fn route_touch(&self, e: &TouchEvent, over: bool, current_pane: Option<u64>) -> TouchAction {
        let y = f32::from(e.position.y) - self.bounds.get().0;
        match e.phase {
            TouchPhase::Started => {
                if !over {
                    return TouchAction::Ignore;
                }
                if self.touch.is_some_and(|owner| owner != e.id) {
                    return TouchAction::Consume;
                }
                TouchAction::Press { id: e.id, y }
            }
            TouchPhase::Moved => {
                if self.touch != Some(e.id) {
                    return TouchAction::Ignore;
                }
                if self.pane != current_pane || (self.drag.is_none() && self.page.is_none()) {
                    return TouchAction::Cancel;
                }
                TouchAction::Move { y }
            }
            TouchPhase::Ended => {
                if self.touch != Some(e.id) {
                    return TouchAction::Ignore;
                }
                if self.pane != current_pane || (self.drag.is_none() && self.page.is_none()) {
                    return TouchAction::Cancel;
                }
                TouchAction::End { y }
            }
            TouchPhase::Cancelled => {
                if self.touch != Some(e.id) {
                    return TouchAction::Ignore;
                }
                TouchAction::Cancel
            }
            _ => TouchAction::Ignore,
        }
    }

    fn release(&mut self) -> bool {
        if self.drag.is_none() && self.page.is_none() && self.touch.is_none() {
            return false;
        }
        let was_touch = self.touch.take().is_some();
        self.drag = None;
        self.page = None;
        self.pane = None;
        if was_touch {
            self.hover = false;
        }
        self.generation += 1;
        self.set_hover_target(Instant::now());
        true
    }

    /// The faded hover amount now, and whether it is still moving.
    fn amount(&self, now: Instant) -> (f32, bool) {
        let (from, start, target) = self.fade;
        let Some(start) = start else { return (target, false) };
        let t = (now.duration_since(start).as_secs_f32() / HOVER_FADE).min(1.);
        // Tween TRANS_SINE, EASE_OUT.
        let eased = (t * std::f32::consts::FRAC_PI_2).sin();
        (from + (target - from) * eased, t < 1.)
    }

    fn set_hover_target(&mut self, now: Instant) {
        let target = if self.hover || self.drag.is_some() { 1. } else { 0. };
        if target != self.fade.2 {
            self.fade = (self.amount(now).0, Some(now), target);
        }
    }
}

/// Which side of the thumb `y` lies on: -1 above, 1 below, 0 on it.
fn track_direction(y: f32, thumb: (f64, f64)) -> i8 {
    let (start, length) = (thumb.0 as f32, thumb.1 as f32);
    if y < start { -1 } else if y >= start + length { 1 } else { 0 }
}

/// ScrollBar's thumb drag: the offset moves by the pointer's travel over
/// the track left beside the thumb, in proportion to the range.
fn drag_offset(at_press: f64, travel: f32, track: f64, thumb: f64, range: f64) -> f64 {
    let free = (track - thumb).max(1.);
    (at_press + f64::from(travel) / free * range).clamp(0., range)
}

fn scroller(mirror: &Mirror) -> Result<Scroller> {
    let max = mirror.vt.scrollback_rows()? as f64 * PIXELS_PER_ROW;
    Ok(Scroller {
        offset: (max - f64::from(mirror.scroll) * PIXELS_PER_ROW).clamp(0., max),
        max,
        bounds: f64::from(mirror.rows) * PIXELS_PER_ROW,
    })
}

/// The rubber-band phases of a scroll event; a wheel outside a gesture has
/// none and never stretches. `now` is the receiver's own clock in seconds.
/// Panes a prompt or scroll jump has moved since their last fling. The
/// fling that was coasting then (touch, or the OS's trackpad momentum) must
/// not carry the view away from where the jump put it; the next gesture
/// scrolls as usual.
#[derive(Default)]
pub(crate) struct MomentumCut {
    panes: std::collections::BTreeSet<u64>,
}

impl MomentumCut {
    /// A jump moved `id`'s view: drop the rest of its current fling.
    pub(crate) fn cut(&mut self, id: u64) {
        self.panes.insert(id);
    }

    /// Whether `id` takes a scroll in `phase`. Momentum after a jump is
    /// dropped; anything else (a new gesture, a wheel) ends the cut.
    pub(crate) fn takes(&mut self, id: u64, phase: TouchPhase) -> bool {
        let momentum = matches!(phase, TouchPhase::MomentumStarted | TouchPhase::MomentumMoved | TouchPhase::MomentumEnded);
        if momentum {
            return !self.panes.contains(&id);
        }
        self.panes.remove(&id);
        true
    }
}

pub(super) fn scroll_gesture(phase: TouchPhase, now: f64) -> Option<ScrollGesture> {
    let momentum = matches!(phase, TouchPhase::MomentumStarted | TouchPhase::MomentumMoved | TouchPhase::MomentumEnded);
    (!matches!(phase, TouchPhase::Unphased)).then(|| ScrollGesture {
        began: matches!(phase, TouchPhase::Started | TouchPhase::MomentumStarted),
        ended: matches!(phase, TouchPhase::Ended | TouchPhase::MomentumEnded),
        momentum,
        // Queued Android moves retain their sampling intervals during dispatch.
        time: Some(now - crate::touch::slide::touch_time().elapsed().as_secs_f64()),
        // AppKit reports momentum just after the fingers lift; wait for it
        // before treating the lift as the end.
        hold_end: cfg!(target_os = "macos") && matches!(phase, TouchPhase::Ended),
    })
}

/// Rows a wheel turn moves toward older output. macOS counts notches.
pub(super) fn wheel_rows(event: &ScrollEvent, lines: f32, extent: u16) -> f32 {
    graffitty_scene_core::scroll::wheel_distance(lines, event.source == gpui::ScrollSource::PageWheel, extent, cfg!(target_os = "macos"))
}

fn smooth(mirror: &Mirror) -> bool {
    !mirror.tools.frozen() && mirror.tools.mode() != Some("quick_select")
        && mirror.vt.active_screen().ok() == Some(Screen::Primary)
        && !mirror.vt.is_mouse_tracking().unwrap_or(false)
}

/// Scroll `mirror` so `offset` rows sit above the viewport.
/// Copy mode (including its interactive search prompt) owns the frozen viewport
/// and cursor, so delegate in whole rows through `copy_scroll`; other frozen
/// or non-smooth states snap to whole rows instead of creating a fractional
/// shift.
fn apply_scroll_offset(mirror: &mut Mirror, offset: f64, page: f64, total: f64) -> Result<()> {
    if !offset.is_finite() {
        return Ok(());
    }
    let max_offset = (total - page).max(0.);
    let clamped = offset.clamp(0., max_offset);
    if mirror.tools.copy_active() {
        // Clear any pre-existing sub-row scroll so copy mode stays on whole
        // rows even when the rounded target equals the current viewport top.
        mirror.scroll = mirror.scroll.clamp(0., max_offset as f32).ceil();
        let target = clamped.round() as i64;
        mirror.with_tool_viewport(|tools, vt| {
            let current = vt.scrollbar()?.offset as i64;
            tools.copy_scroll(vt, target - current);
            Ok(())
        })?;
        return Ok(());
    }
    let target = if mirror.tools.frozen() || !smooth(mirror) {
        clamped.round()
    } else {
        clamped
    };
    mirror.scroll = (max_offset - target) as f32;
    Ok(())
}

impl Desktop {
    pub(super) fn pull_rows(&self, id: u64) -> f32 {
        self.scroll_gestures.get(&id).map_or(0., |g| (g.elastic.stretch() / PIXELS_PER_ROW) as f32)
    }

    /// A prompt or scroll jump moves `id`'s view: the fling coasting there
    /// stops, its elastic pull is dropped, and momentum still arriving for
    /// it is ignored until the next gesture.
    pub(super) fn end_scroll_motion(&mut self, id: u64) {
        self.direct_touch.stop_fling();
        self.scroll_gestures.remove(&id);
        self.direct_touch.momentum_cut.cut(id);
    }

    pub(super) fn precise_scroll(&mut self, id: u64, pixels: f64, phase: TouchPhase) -> Result<()> {
        if !self.direct_touch.momentum_cut.takes(id, phase) {
            return Ok(());
        }
        // A scroll takes over from a prompt arrow's easing on this pane.
        self.touch_selection.stop_prompt_motion(id);
        let Some(mirror) = self.mirrors.get_mut(&id) else { return Ok(()) };
        let delta = pixels * self.scroll_multiplier;
        let now = self.started.elapsed().as_secs_f64();
        // The OS supplies fling deltas after release. Keep the spring attached
        // to the same pane while those deltas cross a scrollback boundary.
        let phased = match phase {
            TouchPhase::Moved => self.scroll_gestures.contains_key(&id),
            _ => scroll_gesture(phase, now).is_some(),
        };
        if phased && smooth(mirror) {
            let at = scroller(mirror)?;
            let gesture = scroll_gesture(phase, now).expect("phased");
            let motion = self.scroll_gestures.entry(id).or_default();
            let from = (mirror.scroll, motion.elastic.stretch());
            let pos = motion.scroll(at.offset, at.max, at.bounds, -delta, Some(gesture), now);
            mirror.scroll = ((at.max - pos) / PIXELS_PER_ROW) as f32;
            // `_fling_scrolled`: a fling update that moved nothing ran into
            // an end, so the touch fling stops (GE-10).
            if matches!(phase, TouchPhase::MomentumMoved) && delta != 0. && (mirror.scroll, motion.elastic.stretch()) == from {
                self.direct_touch.fling_stalled();
            }
        } else {
            self.scroll_gestures.remove(&id);
            mirror.scroll += (delta / PIXELS_PER_ROW) as f32;
        }
        self.refresh(id)
    }

    /// Scroll `id`'s history by a trackpad or wheel event.
    pub(super) fn scroll_history(&mut self, id: u64, event: &ScrollEvent) -> Result<()> {
        match event.delta {
            ScrollDelta::Pixels(d) => self.precise_scroll(id, f64::from(f32::from(d.y)), event.touch_phase),
            ScrollDelta::Lines(d) => {
                self.scroll_gestures.remove(&id);
                let Some(mirror) = self.mirrors.get_mut(&id) else { return Ok(()) };
                mirror.scroll += wheel_rows(event, d.y, mirror.rows) * self.scroll_multiplier as f32;
                self.refresh(id)
            }
        }
    }

    /// The wheel and trackpad scroll the focused terminal over its bar too.
    /// Its history moves even when a program tracks the mouse.
    fn bar_scroll(&mut self, event: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if framing::zoom_modifier(event) {
            self.canvas_scroll(event, window, cx);
            return;
        }
        let Some(id) = self.pane else { return };
        let Some(mirror) = self.mirrors.get(&id) else { return };
        let result = if mirror.tools.copy_active() {
            let (rows, precise) = match event.delta {
                ScrollDelta::Pixels(d) => (f32::from(d.y) / PIXELS_PER_ROW as f32, true),
                ScrollDelta::Lines(d) => (wheel_rows(event, d.y, mirror.rows), false),
            };
            let rows = pointer::accumulate_wheel(&mut self.wheel_pending, id, rows * self.scroll_multiplier as f32, precise, Instant::now());
            match self.scroll_range() {
                Some((offset, ..)) if rows != 0. => self.scroll_to_offset(offset - f64::from(rows)),
                _ => Ok(()),
            }
        } else if mirror.tools.mode() == Some("quick_select") {
            Ok(())
        } else {
            self.scroll_history(id, event)
        };
        self.result(result, cx);
        cx.notify();
    }

    pub(super) fn tick_scroll_gestures(&mut self, window: &Window) {
        let now = self.started.elapsed().as_secs_f64();
        self.scroll_gestures.retain(|id, motion| {
            let Some(mirror) = self.mirrors.get(id).filter(|m| smooth(m)) else { return false };
            if motion.needs_tick() {
                let Ok(at) = scroller(mirror) else { return false };
                motion.tick(now, at, true);
                if motion.needs_tick() { window.request_animation_frame(); }
            }
            motion.active()
        });
    }

    /// Rows above the viewport, rows in it, and all rows, while the focused
    /// terminal's primary screen has more rows than fit.
    fn scroll_range(&mut self) -> Option<(f64, f64, f64)> {
        let mirror = self.mirrors.get_mut(&self.pane?)?;
        if mirror.vt.active_screen().ok()? != Screen::Primary {
            return None;
        }
        let back = mirror.scroll.ceil();
        mirror.vt.scroll_viewport(ScrollViewport::Delta(-(back as isize)));
        let bar = mirror.vt.scrollbar();
        mirror.vt.scroll_viewport(ScrollViewport::Bottom);
        let bar = bar.ok()?;
        // A partly scrolled row counts toward the offset.
        let offset = bar.offset as f64 + f64::from(back - mirror.scroll);
        (bar.total > bar.len).then_some((offset, bar.len as f64, bar.total as f64))
    }

    /// Scroll the focused terminal so `offset` rows sit above the viewport.
    fn scroll_to_offset(&mut self, offset: f64) -> Result<()> {
        let Some((_, page, total)) = self.scroll_range() else { return Ok(()) };
        let Some(id) = self.pane else { return Ok(()) };
        let Some(mirror) = self.mirrors.get_mut(&id) else { return Ok(()) };
        self.scroll_gestures.remove(&id);
        apply_scroll_offset(mirror, offset, page, total)?;
        self.refresh(id)
    }

    fn thumb_span(&mut self) -> Option<(f64, f64)> {
        let (offset, page, total) = self.scroll_range()?;
        let stretch = f64::from(self.pull_rows(self.pane?));
        let track = f64::from(self.bar_input.bounds.get().1);
        Some(graffitty_scene_core::scroll::scroll_thumb(track, offset, total - page, page, stretch, MIN_THUMB))
    }

    fn bar_press(&mut self, y: f32, cx: &mut Context<Self>) -> bool {
        let Some(thumb) = self.thumb_span() else { return false };
        let Some((offset, page, _)) = self.scroll_range() else { return false };
        let now = Instant::now();
        self.bar_release(cx);
        self.bar_input.pane = self.pane;
        self.bar_input.generation += 1;
        match track_direction(y, thumb) {
            0 => self.bar_input.drag = Some((y, offset)),
            direction => {
                // Jump one page immediately on press, then repeat after
                // INITIAL_DELAY while the track stays held.
                let result = self.scroll_to_offset(offset + f64::from(direction) * page);
                self.result(result, cx);
                self.bar_input.page = Some((direction, y));
                let generation = self.bar_input.generation;
                cx.spawn(async move |ui, cx| {
                    let mut wait = INITIAL_DELAY;
                    loop {
                        cx.background_executor().timer(wait).await;
                        wait = REPEAT_DELAY;
                        let going = ui.update(cx, |ui, cx| {
                            if ui.bar_input.generation != generation { return false; }
                            if ui.bar_input.pane != ui.pane { ui.bar_release(cx); return false; }
                            let Some((direction, y)) = ui.bar_input.page else { return false };
                            // Stop paging once the thumb reaches the pointer.
                            let (Some(thumb), Some((offset, page, _))) = (ui.thumb_span(), ui.scroll_range()) else {
                                ui.bar_release(cx);
                                return false;
                            };
                            if track_direction(y, thumb) == direction {
                                let result = ui.scroll_to_offset(offset + f64::from(direction) * page);
                                ui.result(result, cx);
                                cx.notify();
                            }
                            true
                        }).unwrap_or(false);
                        if !going { return; }
                    }
                }).detach();
            }
        }
        self.bar_input.set_hover_target(now);
        cx.notify();
        true
    }

    fn bar_touch(&mut self, e: &TouchEvent, over: bool, cx: &mut Context<Self>) -> bool {
        match self.bar_input.route_touch(e, over, self.pane) {
            TouchAction::Ignore => false,
            TouchAction::Consume => true,
            TouchAction::Press { id, y } => {
                self.bar_input.hover = false;
                if self.bar_press(y, cx) {
                    self.bar_input.touch = Some(id);
                    true
                } else {
                    false
                }
            }
            TouchAction::Move { y } => {
                self.bar_move(y, false, cx);
                true
            }
            TouchAction::End { y } => {
                if self.bar_input.drag.is_some() {
                    self.bar_move(y, false, cx);
                }
                self.bar_release(cx);
                true
            }
            TouchAction::Cancel => {
                self.bar_release(cx);
                true
            }
        }
    }

    fn bar_move(&mut self, y: f32, inside: bool, cx: &mut Context<Self>) {
        if let Some((start, at_press)) = self.bar_input.drag {
            if let (Some(thumb), Some((_, page, total))) = (self.thumb_span(), self.scroll_range()) {
                let offset = drag_offset(at_press, y - start, f64::from(self.bar_input.bounds.get().1), thumb.1, total - page);
                let result = self.scroll_to_offset(offset);
                self.result(result, cx);
            }
        } else if let Some(page) = &mut self.bar_input.page {
            page.1 = y;
        }
        let hover = inside && self.thumb_span().is_some_and(|thumb| track_direction(y, thumb) == 0);
        if hover != self.bar_input.hover || self.bar_input.drag.is_some() {
            self.bar_input.hover = hover;
            self.bar_input.set_hover_target(Instant::now());
            cx.notify();
        }
    }

    pub(super) fn bar_release(&mut self, cx: &mut Context<Self>) {
        if self.bar_input.release() {
            cx.notify();
        }
    }

    pub(super) fn scroll_bar(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.bar_input.pane != self.pane { self.bar_release(cx); }
        let Some((offset, page, total)) = self.scroll_range() else { self.bar_release(cx); return None };
        let stretch = f64::from(self.pull_rows(self.pane?));
        let thumb = move |track: f64| {
            graffitty_scene_core::scroll::scroll_thumb(track, offset, total - page, page, stretch, MIN_THUMB)
        };
        let (hover, fading) = self.bar_input.amount(Instant::now());
        let pressed = if self.bar_input.drag.is_some() { 1. } else { 0. };
        let measured = self.bar_input.bounds.clone();
        let ui = cx.weak_entity();
        let touch_ui = ui.clone();
        // terminal_scroll_bar: a faint track with a hairline on its leading
        // edge under the pointer; the capsule widens from 2.5 to 3.5 radius;
        // 62% grey at 55%, 72% hovered, +14% pressed, with an 18% black
        // hairline rim just outside.
        let skin = canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds, hitbox, window, _| {
                measured.set((f32::from(bounds.top()), f32::from(bounds.size.height)));
                if hover > 0. {
                    window.paint_quad(fill(bounds, gpui::source_over_fill(rgba(0xffffff00 | (hover * 0.06 * 255.).round() as u32))));
                    let edge = Bounds::new(bounds.origin, size(px(1.), bounds.size.height));
                    window.paint_quad(fill(edge, gpui::source_over_fill(rgba(0xffffff00 | (hover * 0.10 * 255.).round() as u32))));
                }
                if fading { window.request_animation_frame(); }
                let (start, length) = thumb(f64::from(bounds.size.height));
                let (start, length) = (start as f32, length as f32);
                let radius = (WIDTH * 0.5 - 1.5) + hover;
                let center = bounds.left() + px(WIDTH * 0.5);
                let rim_width = (2. * radius + 2.).min(WIDTH);
                let rim = Bounds::new(
                    point(center - px(rim_width / 2.), bounds.top() + px(start)),
                    size(px(rim_width), px(length)),
                );
                window.paint_quad(
                    fill(rim, gpui::source_over_fill(rgba(0x00000000)))
                        .corner_radii(px(rim_width / 2.))
                        .border_widths(px(1.))
                        .border_color(Hsla::from(rgba(0x0000002e))),
                );
                let inner = Bounds::new(
                    point(center - px(radius), bounds.top() + px(start + 1.)),
                    size(px(2. * radius), px((length - 2.).max(0.))),
                );
                let alpha = ((0.55 + (0.72 - 0.55) * hover + 0.14 * pressed).min(1.) * 255.).round() as u32;
                window.paint_quad(
                    fill(inner, gpui::source_over_fill(rgba(0x9e9e9e00 | alpha))).corner_radii(px(radius)),
                );
                // Claim raw touches on the bar directly so thumb drags and track
                // holds bypass gesture recognition and never emit duplicate input.
                window.on_mouse_event(move |e: &TouchEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture { return; }
                    let over = e.phase == TouchPhase::Started && hitbox.is_hovered(window);
                    let claimed = touch_ui
                        .update(cx, |ui, cx| ui.bar_touch(e, over, cx))
                        .unwrap_or(false);
                    if claimed {
                        cx.stop_propagation();
                    }
                });
            },
        );
        // The drag and a held track follow the pointer anywhere in the window.
        let capture = canvas(|_, _, _| (), move |_, _, window, _| {
            let motion = ui.clone();
            window.on_mouse_event(move |e: &MouseMoveEvent, phase, _, cx| {
                if phase != DispatchPhase::Capture { return; }
                let _ = motion.update(cx, |ui, cx| {
                    if ui.bar_input.touch.is_some() { return; }
                    if ui.bar_input.drag.is_some() || ui.bar_input.page.is_some() {
                        if ui.bar_input.pane != ui.pane || e.pressed_button != Some(MouseButton::Left) {
                            ui.bar_release(cx);
                            return;
                        }
                        let y = f32::from(e.position.y) - ui.bar_input.bounds.get().0;
                        ui.bar_move(y, true, cx);
                    }
                });
            });
            let release = ui.clone();
            window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture && e.button == MouseButton::Left {
                    let _ = release.update(cx, |ui, cx| {
                        if ui.bar_input.touch.is_none() {
                            ui.bar_release(cx);
                        }
                    });
                }
            });
        });
        Some(
            div()
                .id("terminal-scroll-bar")
                .absolute()
                .top_0()
                .bottom_0()
                .right_0()
                .w(px(WIDTH))
                .occlude()
                .child(skin.size_full())
                .child(capture.absolute().size_0())
                .on_scroll(cx.listener(|ui, e: &ScrollEvent, window, cx| ui.bar_scroll(e, window, cx)))
                .on_mouse_move(cx.listener(|ui, e: &MouseMoveEvent, _, cx| {
                    if ui.bar_input.touch.is_none() && ui.bar_input.drag.is_none() {
                        let y = f32::from(e.position.y) - ui.bar_input.bounds.get().0;
                        ui.bar_move(y, true, cx);
                    }
                }))
                .on_hover(cx.listener(|ui, inside: &bool, _, cx| {
                    if !*inside && ui.bar_input.hover {
                        ui.bar_input.hover = false;
                        ui.bar_input.set_hover_target(Instant::now());
                        cx.notify();
                    }
                }))
                .on_mouse_down(MouseButton::Left, cx.listener(|ui, e: &MouseDownEvent, _, cx| {
                    if ui.bar_input.touch.is_some() {
                        cx.stop_propagation();
                        return;
                    }
                    let y = f32::from(e.position.y) - ui.bar_input.bounds.get().0;
                    ui.bar_press(y, cx);
                    cx.stop_propagation();
                }))
                .into_any_element(),
        )
    }
}


#[cfg(test)]
mod tests {
    use super::{
        BarInput, MomentumCut, TouchAction, WIDTH, apply_scroll_offset, drag_offset, scroller,
        smooth, track_direction,
    };
    use gpui::{TouchEvent, TouchId, TouchPhase, point, px};
    use graffitty_client_core::mirror::Mirror;
    use graffitty_scene_core::scroll::PIXELS_PER_ROW;

    #[test]
    fn finger_lift_ends_the_elastic_pull_before_a_cut_coast() {
        let mut cut = MomentumCut::default();
        let phases = [TouchPhase::Started, TouchPhase::Moved, TouchPhase::Ended,
            TouchPhase::MomentumStarted, TouchPhase::MomentumMoved, TouchPhase::MomentumEnded];
        for (index, phase) in phases.into_iter().enumerate() {
            let gesture = super::scroll_gesture(phase, 1.).unwrap();
            assert_eq!(gesture.began, index == 0 || index == 3);
            assert_eq!(gesture.ended, index == 2 || index == 5);
            assert_eq!(gesture.momentum, index >= 3);
            assert_eq!(cut.takes(1, phase), index < 3);
            if index == 2 { cut.cut(1); }
        }
        assert!(cut.takes(1, TouchPhase::Started));
    }

    #[test]
    fn a_prompt_jump_cuts_the_coasting_fling_until_the_next_gesture() {
        let mut cut = MomentumCut::default();
        assert!(cut.takes(3, TouchPhase::MomentumMoved), "an uncut fling scrolls");
        cut.cut(3);
        for phase in [TouchPhase::MomentumMoved, TouchPhase::MomentumEnded, TouchPhase::MomentumStarted] {
            assert!(!cut.takes(3, phase), "{phase:?} after the jump is dropped");
        }
        // Only the jumped pane: another pane's fling continues.
        assert!(cut.takes(4, TouchPhase::MomentumMoved));
        // The next gesture scrolls and its own fling counts again.
        assert!(cut.takes(3, TouchPhase::Started));
        assert!(cut.takes(3, TouchPhase::MomentumMoved));
        // A wheel notch ends a cut as well.
        cut.cut(3);
        assert!(cut.takes(3, TouchPhase::Unphased));
        assert!(cut.takes(3, TouchPhase::MomentumMoved));
    }
    use std::time::{Duration, Instant};

    #[test]
    fn track_sides_and_drag_follow_reference_scroll_bar() {
        assert_eq!(track_direction(5., (10., 20.)), -1);
        assert_eq!(track_direction(15., (10., 20.)), 0);
        assert_eq!(track_direction(30., (10., 20.)), 1);
        // 50 px of travel over 100 px of free track moves half the range.
        assert_eq!(drag_offset(10., 50., 120., 20., 200.), 110.);
        assert_eq!(drag_offset(10., -500., 120., 20., 200.), 0.);
        assert_eq!(drag_offset(10., 500., 120., 20., 200.), 200.);
    }

    #[test]
    fn thumb_hit_testing_tracks_the_drawn_span_and_release_ends_the_highlight() {
        let span = graffitty_scene_core::scroll::scroll_thumb(300., 50., 75., 25., 0., super::MIN_THUMB);
        let (top, length) = (span.0 as f32, span.1 as f32);
        assert!(span.1 >= super::MIN_THUMB && top > 0. && top + length < 300.);
        let middle = top + length * 0.5;
        assert_eq!(track_direction(top - 1., span), -1);
        assert_eq!(track_direction(middle, span), 0);
        assert_eq!(track_direction(top + length + 1., span), 1);
        let mut bar = BarInput { drag: Some((middle, 50.)), ..BarInput::default() };
        let start = Instant::now();
        bar.set_hover_target(start);
        assert_eq!(bar.amount(start + Duration::from_millis(200)), (1., false));
        assert!(bar.release());
        assert!(bar.drag.is_none());
        assert_eq!(bar.amount(Instant::now() + Duration::from_millis(200)), (0., false));
        assert!(!bar.release());
    }

    #[test]
    fn hover_fades_in_over_150_ms() {
        let mut bar = BarInput { hover: true, ..BarInput::default() };
        let start = Instant::now();
        bar.set_hover_target(start);
        assert_eq!(bar.amount(start).0, 0.);
        assert!((bar.amount(start + Duration::from_millis(75)).0 - 0.7071).abs() < 1e-3);
        assert_eq!(bar.amount(start + Duration::from_millis(200)), (1., false));
    }

    #[test]
    fn scroller_tracks_fractional_offset_and_alternate_screen_disables_smooth() {
        let mut mirror = Mirror::new(80, 20, (8, 16), Default::default()).unwrap();
        let history = "scrollbar history\r\n".repeat(180);
        mirror.vt.vt_write(history.as_bytes());
        let scrollback = mirror.vt.scrollback_rows().unwrap();
        assert!(scrollback > 24, "expected scrollback history, got {scrollback}");
        assert!(smooth(&mirror));

        mirror.scroll = scrollback as f32 - 12.5;
        let state = scroller(&mirror).unwrap();
        assert!((state.offset / PIXELS_PER_ROW - 12.5).abs() < 1e-3, "got {}", state.offset / PIXELS_PER_ROW);
        assert_eq!(state.bounds, 20. * PIXELS_PER_ROW);

        mirror.scroll = scrollback as f32 - 24.0;
        let state = scroller(&mirror).unwrap();
        assert!((state.offset / PIXELS_PER_ROW - 24.0).abs() < 1e-3, "got {}", state.offset / PIXELS_PER_ROW);

        // Consecutive fractional steps and out-of-range scroll positions clamp to [0, scrollback].
        mirror.scroll = scrollback as f32 - 2.25;
        assert!((scroller(&mirror).unwrap().offset / PIXELS_PER_ROW - 2.25).abs() < 1e-3);
        mirror.scroll -= 1.0;
        assert!((scroller(&mirror).unwrap().offset / PIXELS_PER_ROW - 3.25).abs() < 1e-3);
        mirror.scroll = scrollback as f32 + 500.0;
        assert_eq!(scroller(&mirror).unwrap().offset, 0.0);
        mirror.scroll = -10.0;
        assert_eq!(scroller(&mirror).unwrap().offset, scrollback as f64 * PIXELS_PER_ROW);

        mirror.vt.vt_write(b"\x1b[?1049h");
        assert!(!smooth(&mirror), "alternate screen must disable smooth scroll");
        mirror.vt.vt_write(b"\x1b[?1049l");
        assert!(smooth(&mirror));
    }

    #[test]
    fn bar_input_retain_pane_cancels_active_drag_and_paging_on_pane_change() {
        assert_eq!(WIDTH, 8.);
        let mut bar = BarInput {
            pane: Some(1),
            drag: Some((40., 12.5)),
            page: Some((-1, 10.)),
            generation: 3,
            ..BarInput::default()
        };
        bar.retain_pane(Some(1));
        assert!(bar.drag.is_some() && bar.page.is_some() && bar.generation == 3);
        bar.retain_pane(Some(2));
        assert!(bar.drag.is_none() && bar.page.is_none() && bar.pane.is_none());
        assert_eq!(bar.generation, 4);
    }

    fn touch(id: u64, phase: TouchPhase, x: f32, y: f32) -> TouchEvent {
        TouchEvent { id: TouchId(id), phase, position: point(px(x), px(y)), ..Default::default() }
    }

    #[test]
    fn touch_routing_owns_single_bar_contact_and_releases_on_cancel_or_pane_change() {
        let mut bar = BarInput::default();
        bar.bounds.set((32., 400.));

        // Off-bar touches never claim propagation (workspace/camera/pinch keep them).
        assert_eq!(bar.route_touch(&touch(1, TouchPhase::Started, 100., 132.), false, Some(1)), TouchAction::Ignore);

        // On-bar start claims the touch at bar-local y.
        assert_eq!(
            bar.route_touch(&touch(1, TouchPhase::Started, 396., 132.), true, Some(1)),
            TouchAction::Press { id: TouchId(1), y: 100. }
        );

        // Active thumb drag follows the owning finger even after leaving the 8 px strip.
        bar.pane = Some(1);
        bar.drag = Some((100., 50.));
        bar.touch = Some(TouchId(1));
        assert_eq!(bar.route_touch(&touch(1, TouchPhase::Moved, 280., 182.), false, Some(1)), TouchAction::Move { y: 150. });

        // A second finger over the bar is swallowed without disturbing the owner;
        // an off-bar second finger is ignored so workspace gestures are untouched.
        assert_eq!(bar.route_touch(&touch(2, TouchPhase::Started, 396., 200.), true, Some(1)), TouchAction::Consume);
        assert_eq!(bar.route_touch(&touch(2, TouchPhase::Started, 120., 200.), false, Some(1)), TouchAction::Ignore);
        assert_eq!(bar.route_touch(&touch(2, TouchPhase::Moved, 120., 240.), false, Some(1)), TouchAction::Ignore);
        assert_eq!(bar.route_touch(&touch(2, TouchPhase::Ended, 120., 240.), false, Some(1)), TouchAction::Ignore);

        // Clean lift ends at the final y; pane mismatch cancels immediately.
        assert_eq!(bar.route_touch(&touch(1, TouchPhase::Ended, 280., 192.), false, Some(1)), TouchAction::End { y: 160. });
        assert_eq!(bar.route_touch(&touch(1, TouchPhase::Moved, 280., 192.), false, Some(2)), TouchAction::Cancel);

        // Track hold cancel releases drag/page/touch/hover and bumps generation to stop repeat timers.
        bar.drag = None;
        bar.page = Some((-1, 40.));
        bar.hover = true;
        bar.generation = 5;
        assert_eq!(bar.route_touch(&touch(1, TouchPhase::Cancelled, 280., 220.), false, Some(1)), TouchAction::Cancel);
        assert!(bar.release());
        assert!(bar.touch.is_none() && bar.page.is_none() && bar.drag.is_none() && bar.pane.is_none());
        assert!(!bar.hover, "touch release must not leave sticky hover active");
        assert_eq!(bar.generation, 6);

        // Desktop mouse release preserves hover while the cursor remains on the thumb.
        bar.pane = Some(1);
        bar.drag = Some((80., 20.));
        bar.hover = true;
        assert!(bar.release());
        assert!(bar.hover);
    }

    #[test]
    fn scrollbar_offset_delegates_to_copy_scroll_and_snaps_frozen_modes() {
        let mut mirror = Mirror::new(80, 20, (8, 16), Default::default()).unwrap();
        let history = "scrollbar history line\r\n".repeat(180);
        mirror.vt.vt_write(history.as_bytes());
        let scrollback = mirror.vt.scrollback_rows().unwrap();
        let page = f64::from(mirror.rows);
        let total = scrollback as f64 + page;
        assert!(scrollback > 40, "expected scrollback history, got {scrollback}");

        // Normal primary screen preserves fractional scrollbar offsets.
        apply_scroll_offset(&mut mirror, 12.5, page, total).unwrap();
        assert!((mirror.scroll - (scrollback as f64 - 12.5) as f32).abs() < 1e-3);

        // Copy mode routes through copy_scroll in whole rows, keeping cursor
        // clamped inside the viewport and preventing extra rows under status.
        mirror.scroll = 0.;
        mirror.start_tool("copy_mode", "").unwrap();
        apply_scroll_offset(&mut mirror, 12.4, page, total).unwrap();
        assert_eq!(mirror.scroll.fract(), 0.);
        assert_eq!(mirror.scroll, (scrollback as f64 - 12.) as f32);
        let snap = mirror.tools.snapshot();
        assert_eq!(snap["copy"]["top"].as_u64(), Some(12));
        assert!(snap["copy"]["cursor"].is_array(), "copy cursor must remain visible");
        let (frame, fraction) = mirror.frame(14).unwrap();
        assert_eq!(fraction, 0.);
        assert_eq!(frame.lines.len(), usize::from(mirror.rows));

        // Interactive search (copy-mode prompt) also delegates and clears any
        // pre-existing fractional scroll even when rounded delta is zero.
        mirror.start_tool("search", "").unwrap();
        assert_eq!(mirror.tools.mode(), Some("search"));
        apply_scroll_offset(&mut mirror, 24.6, page, total).unwrap();
        assert_eq!(mirror.scroll.fract(), 0.);
        assert_eq!(mirror.scroll, (scrollback as f64 - 25.) as f32);
        let snap = mirror.tools.snapshot();
        assert_eq!(snap["copy"]["top"].as_u64(), Some(25));
        assert!(snap["copy"]["cursor"].is_array());

        mirror.scroll = (scrollback as f64 - 25.) as f32 - 0.4;
        apply_scroll_offset(&mut mirror, 25.1, page, total).unwrap();
        assert_eq!(mirror.scroll.fract(), 0.);
        assert_eq!(mirror.scroll, (scrollback as f64 - 25.) as f32);

        // Quick select (frozen, non-copy) snaps scrollbar offsets to whole rows.
        mirror.start_tool("quick_select", "").unwrap();
        assert_eq!(mirror.tools.mode(), Some("quick_select"));
        apply_scroll_offset(&mut mirror, 18.7, page, total).unwrap();
        assert_eq!(mirror.scroll.fract(), 0.);
        assert_eq!(mirror.scroll, (scrollback as f64 - 19.) as f32);
    }
}
