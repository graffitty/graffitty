//! The model list (Godot's OptionButton popup).
//!
//! - It floats below the model button, or above it when only that side has
//!   room, and stays inside the safe area ([`graffitty_client_core::dropdown`]).
//!   The dialog never reflows.
//! - It smoothly fades and slides on both open and close, continuing from the
//!   current progress on mid-flight reversals.
//! - While open, a tap outside the list closes it without reaching what lies
//!   beneath; while fading out, the backdrop and hitboxes drop immediately.
use std::time::{Duration, Instant};
use super::*;
use graffitty_client_core::dropdown::{GAP, PAD, ROW, content_height, place};

/// How far the list slides in from or back toward the button.
pub(super) const SLIDE: f32 = 6.;
pub(super) const OPEN: Duration = Duration::from_millis(160);
pub(super) const CLOSE: Duration = Duration::from_millis(120);
const FILL: u32 = 0x2e3038;
const EDGE: u32 = 0x45474f;

/// One sampled frame of the floating model list.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Frame {
    /// Visual progress in `0.0..=1.0` (`0.0` hidden, `1.0` fully open).
    pub(super) progress: f32,
    /// True while logically open (backdrop and option clicks are active).
    pub(super) interactive: bool,
    /// True while another animation frame is needed.
    pub(super) animating: bool,
    /// Provider index whose options render in this frame.
    pub(super) provider: usize,
    /// Highlighted model in this frame.
    pub(super) selected: &'static str,
}

/// Interruptible open/close motion for the floating model list.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Motion {
    open: bool,
    from: f32,
    started: Option<Instant>,
    duration: Duration,
    /// Frozen while closing so a provider change mid-fade never swaps rows.
    provider: usize,
    /// Highlighted option; updated when a choice triggers the close fade.
    selected: &'static str,
}

fn ease_out_cubic(t: f32) -> f32 {
    1. - (1. - t).powi(3)
}

fn ease_out_quad(t: f32) -> f32 {
    1. - (1. - t).powi(2)
}

/// Vertical offset during opening and closing: slides from or toward the button.
pub(super) fn slide_offset(above: bool, progress: f32) -> f32 {
    let slide = if above { SLIDE } else { -SLIDE };
    slide * (1. - progress.clamp(0., 1.))
}

/// Inner padding inside the 1 px border so total inset matches `PAD`.
pub(super) fn inner_padding() -> f32 {
    (PAD - 1.).max(0.)
}

impl Motion {
    pub(super) fn closed(provider: usize, selected: &'static str) -> Self {
        Self {
            open: false,
            from: 0.,
            started: None,
            duration: Duration::ZERO,
            provider,
            selected,
        }
    }

    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    pub(super) fn progress(&self, now: Instant) -> f32 {
        let target = if self.open { 1. } else { 0. };
        let Some(started) = self.started else {
            return target;
        };
        if self.duration.is_zero() {
            return target;
        }
        let elapsed = now.saturating_duration_since(started).as_secs_f32();
        let t = (elapsed / self.duration.as_secs_f32()).clamp(0., 1.);
        let eased = if self.open { ease_out_cubic(t) } else { ease_out_quad(t) };
        (self.from + (target - self.from) * eased).clamp(0., 1.)
    }

    pub(super) fn open_at(&mut self, provider: usize, selected: &'static str, now: Instant) {
        if self.open && self.provider == provider {
            self.selected = selected;
            return;
        }
        let cur = self.progress(now);
        self.open = true;
        self.provider = provider;
        self.selected = selected;
        let distance = (1. - cur).clamp(0., 1.);
        if distance <= f32::EPSILON {
            self.from = 1.;
            self.started = None;
            self.duration = Duration::ZERO;
        } else {
            self.from = cur;
            self.started = Some(now);
            self.duration = OPEN.mul_f32(distance);
        }
    }

    pub(super) fn close_at(&mut self, selected: Option<&'static str>, now: Instant) {
        if let Some(model) = selected {
            self.selected = model;
        }
        if !self.open {
            return;
        }
        let cur = self.progress(now);
        self.open = false;
        let distance = cur.clamp(0., 1.);
        if distance <= f32::EPSILON {
            self.from = 0.;
            self.started = None;
            self.duration = Duration::ZERO;
        } else {
            self.from = cur;
            self.started = Some(now);
            self.duration = CLOSE.mul_f32(distance);
        }
    }

    /// Samples the current frame and settles finished transitions.
    /// Returns `None` once closed and fully hidden.
    pub(super) fn sample(&mut self, now: Instant) -> Option<Frame> {
        let animating = self.started.is_some_and(|started| {
            !self.duration.is_zero() && now.saturating_duration_since(started) < self.duration
        });
        let progress = if animating {
            self.progress(now)
        } else {
            let target = if self.open { 1. } else { 0. };
            self.from = target;
            self.started = None;
            self.duration = Duration::ZERO;
            target
        };
        if !self.open && !animating {
            return None;
        }
        Some(Frame {
            progress,
            interactive: self.open,
            animating,
            provider: self.provider,
            selected: self.selected,
        })
    }
}

fn option_row<V: KeyFormHost>(
    index: usize,
    model: &'static str,
    selected: bool,
    interactive: bool,
    cx: &mut Context<V>,
) -> AnyElement {
    let base = Hsla::from(rgb(if selected { ACTIVE } else { BUTTON }));
    let border = if selected { rgb(ACCENT) } else { rgba(0x00000000) };
    let row = div()
        .flex_none()
        .w_full()
        .min_w_0()
        .h(px(ROW))
        .px(px(12.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .bg(base)
        .border_1()
        .border_color(border)
        .child(div().min_w_0().truncate().child(model));
    if !interactive {
        return row.into_any_element();
    }
    row.id(("dictation-model-option", index))
        .role(Role::Button)
        .aria_label(model)
        .cursor_pointer()
        .hover(move |s| s.bg(lighten(base, 0.12)))
        .active(move |s| s.bg(darken(base, 0.15)))
        .on_click(cx.listener(move |ui: &mut V, _, _, cx| {
            if let Some(form) = ui.key_form() {
                form.choose_model(model);
            }
            cx.notify();
        }))
        .into_any_element()
}

/// The open or closing list (and backdrop while open), over everything else.
pub(super) fn render<V: KeyFormHost>(form: &KeyForm, window: &Window, cx: &mut Context<V>) -> Option<AnyElement> {
    let mut motion = form.model_motion.get();
    let anchor = form.model_anchor.get();
    if anchor.size.width <= Pixels::ZERO {
        if motion.is_open() {
            window.request_animation_frame();
        }
        return None;
    }
    let frame = motion.sample(Instant::now());
    form.model_motion.set(motion);
    let frame = frame?;
    if frame.animating {
        window.request_animation_frame();
    }
    let safe = home_safe_area(window.insets());
    let viewport = window.viewport_size();
    let area = safe_viewport_size(viewport, &safe);
    let models = provider::models(PROVIDERS[frame.provider]);
    let p = place(
        [f32::from(anchor.origin.x), f32::from(anchor.origin.y), f32::from(anchor.size.width), f32::from(anchor.size.height)],
        content_height(models.len()),
        [f32::from(safe.left), f32::from(safe.top), f32::from(area.width), f32::from(area.height)],
    );
    let mut list = div()
        .w(px(p.w))
        .h(px(p.h))
        .p(px(inner_padding()))
        .rounded(px(8.))
        .bg(rgb(FILL))
        .border_1()
        .border_color(rgb(EDGE))
        .shadow(vec![BoxShadow {
            color: gpui::black().opacity(0.25),
            offset: point(px(0.), px(3.)),
            blur_radius: px(10.),
            spread_radius: px(0.),
            inset: false,
        }])
        .flex()
        .flex_col()
        .gap(px(GAP))
        .text_size(px(14.))
        .text_color(rgb(TEXT))
        .opacity(frame.progress);
    for (index, model) in models.iter().copied().enumerate() {
        list = list.child(option_row(index, model, model == frame.selected, frame.interactive, cx));
    }
    let list: AnyElement = if frame.interactive {
        list.id(("dictation-model-list", form.model_opens))
            .occlude()
            .when(p.scroll, |d| d.overflow_y_scroll())
            .when(!p.scroll, |d| d.overflow_hidden())
            .into_any_element()
    } else {
        list.overflow_hidden().into_any_element()
    };
    let list_y = p.y + slide_offset(p.above, frame.progress);
    // Out of the dialog's flow: the list and backdrop take no layout space.
    let mut overlay = div().absolute().size_0();
    if frame.interactive {
        let backdrop = div()
            .id("dictation-model-dismiss")
            .w(viewport.width)
            .h(viewport.height)
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|ui: &mut V, _, _, cx| {
                    cx.stop_propagation();
                    if let Some(form) = ui.key_form() {
                        form.close_models();
                    }
                    cx.notify();
                }),
            );
        overlay = overlay.child(
            deferred(anchored().position(point(px(0.), px(0.))).child(backdrop)).with_priority(4),
        );
    }
    Some(
        overlay
            .child(deferred(anchored().position(point(px(p.x), px(list_y))).child(list)).with_priority(5))
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::{CLOSE, Motion, OPEN, PAD, SLIDE, inner_padding, slide_offset};
    use std::time::{Duration, Instant};

    #[test]
    fn opening_and_closing_progress_is_smooth_and_bounded() {
        let t0 = Instant::now();
        let mut motion = Motion::closed(0, "model-a");
        assert!(motion.sample(t0).is_none());

        motion.open_at(0, "model-a", t0);
        let f0 = motion.sample(t0).expect("open starts immediately");
        assert_eq!((f0.progress, f0.interactive, f0.animating), (0., true, true));

        let mut prev = f0.progress;
        for ms in [40, 80, 120] {
            let f = motion.sample(t0 + Duration::from_millis(ms)).unwrap();
            assert!(f.progress > prev && f.progress < 1.);
            assert!(f.interactive && f.animating);
            prev = f.progress;
        }
        let open = motion.sample(t0 + OPEN).unwrap();
        assert_eq!((open.progress, open.interactive, open.animating), (1., true, false));

        let t1 = t0 + OPEN + Duration::from_millis(20);
        motion.close_at(Some("model-b"), t1);
        let c0 = motion.sample(t1).expect("close fades out from full opacity");
        assert_eq!((c0.progress, c0.interactive, c0.animating, c0.selected), (1., false, true, "model-b"));

        let mut prev = c0.progress;
        for ms in [30, 60, 90] {
            let f = motion.sample(t1 + Duration::from_millis(ms)).unwrap();
            assert!(f.progress < prev && f.progress > 0.);
            assert!(!f.interactive && f.animating);
            assert_eq!(f.selected, "model-b");
            prev = f.progress;
        }
        assert!(motion.sample(t1 + CLOSE).is_none());
        assert!(motion.sample(t1 + CLOSE + Duration::from_secs(1)).is_none());
    }

    #[test]
    fn mid_flight_reversals_continue_without_jumping() {
        let t0 = Instant::now();
        let mut motion = Motion::closed(0, "model-a");

        // Close mid-open: progress continues smoothly from the partial open value.
        motion.open_at(0, "model-a", t0);
        let mid_open_t = t0 + Duration::from_millis(40);
        let mid_open = motion.sample(mid_open_t).unwrap().progress;
        assert!(mid_open > 0. && mid_open < 1.);
        motion.close_at(None, mid_open_t);
        let rev_close = motion.sample(mid_open_t).unwrap();
        assert!((rev_close.progress - mid_open).abs() < 1e-5);
        assert!(!rev_close.interactive && rev_close.animating);
        assert!(motion.sample(mid_open_t + CLOSE).is_none());

        // Reopen mid-close: progress continues smoothly from the partial close value.
        let t1 = mid_open_t + CLOSE + Duration::from_millis(10);
        motion.open_at(0, "model-a", t1);
        let _ = motion.sample(t1 + OPEN).unwrap();
        let close_t = t1 + OPEN;
        motion.close_at(None, close_t);
        let mid_close_t = close_t + Duration::from_millis(60);
        let mid_close = motion.sample(mid_close_t).unwrap().progress;
        assert!(mid_close > 0. && mid_close < 1.);
        motion.open_at(0, "model-a", mid_close_t);
        let rev_open = motion.sample(mid_close_t).unwrap();
        assert!((rev_open.progress - mid_close).abs() < 1e-5);
        assert!(rev_open.interactive && rev_open.animating);
        let settled = motion.sample(mid_close_t + OPEN).unwrap();
        assert_eq!((settled.progress, settled.animating), (1., false));
    }

    #[test]
    fn closing_when_already_closed_or_closing_does_not_restart_fade() {
        let t0 = Instant::now();
        let mut motion = Motion::closed(0, "model-a");
        motion.close_at(None, t0);
        assert!(motion.sample(t0).is_none());

        motion.open_at(0, "model-a", t0);
        let _ = motion.sample(t0 + OPEN);
        let t1 = t0 + OPEN;
        motion.close_at(None, t1);
        let halfway = t1 + Duration::from_millis(60);
        let before = motion.sample(halfway).unwrap().progress;
        motion.close_at(None, halfway);
        let after = motion.sample(halfway).unwrap().progress;
        assert!((before - after).abs() < 1e-5);
        // Original close deadline still completes on schedule.
        assert!(motion.sample(t1 + CLOSE).is_none());
    }

    #[test]
    fn slide_offset_tracks_anchor_side_and_settles_at_zero() {
        assert_eq!(slide_offset(false, 0.), -SLIDE);
        assert_eq!(slide_offset(false, 0.5), -SLIDE * 0.5);
        assert_eq!(slide_offset(false, 1.), 0.);
        assert_eq!(slide_offset(true, 0.), SLIDE);
        assert_eq!(slide_offset(true, 0.5), SLIDE * 0.5);
        assert_eq!(slide_offset(true, 1.), 0.);
    }

    #[test]
    fn border_plus_inner_padding_matches_dropdown_pad() {
        assert_eq!(inner_padding() + 1., PAD);
    }
}
