//! Horizontal touch lists the touch layer slides directly (`TouchKeyBar` and
//! `MobileMenu`'s icon bar): owns the raw contact from touch-down so vertical
//! thumb drift off a narrow bar never drops the drag or leaks into the
//! workspace, with `ScrollMotion`'s fling and `ElasticList`'s rubber band.
use super::*;
use graffitty_scene_core::{fling::ScrollMotion, glam::Vec2};

/// The key strip's and the icon bar's lists ([`crate::elastic::Lists`]).
pub(super) const STRIP: &str = "touch-keys";
pub(super) const MENU_ICONS: &str = "menu-icons";

/// One contact sliding a horizontal list, then its glide.
pub(super) struct Slide {
    /// The contact while it is down.
    contact: Option<u64>,
    list: &'static str,
    last: Point<Pixels>,
    motion: ScrollMotion,
    epoch: Instant,
    /// The glide's number; a new touch or slide ends an older one.
    glide: u64,
}

pub(crate) fn touch_time() -> Instant {
    #[cfg(target_os = "android")]
    return gpui_mobile::android::graffitty::touch_time();
    #[cfg(target_os = "ios")]
    return gpui_mobile::ios::touch_time();
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    Instant::now()
}

impl Slide {
    fn ms(&self, at: Instant) -> i64 {
        at.saturating_duration_since(self.epoch).as_millis() as i64
    }
}

/// Horizontal-only delta: diagonal thumb drift must never cancel or inject
/// vertical velocity into a horizontal strip (TouchKeyBar.gd:469).
fn horizontal_vec(delta: Point<Pixels>) -> Vec2 {
    Vec2::new(f32::from(delta.x), 0.)
}

fn horizontal_point(delta: Point<Pixels>) -> Point<Pixels> {
    point(delta.x, px(0.))
}

impl Controls {
    pub(super) fn strip_gliding(&self) -> bool {
        self.slide.as_ref().is_some_and(|slide| slide.list == STRIP && slide.glide != 0)
    }

    /// Contact `id` is sliding a list.
    pub(super) fn sliding(&self, id: u64) -> bool {
        self.slide.as_ref().is_some_and(|s| s.contact == Some(id))
    }
}

impl Desktop {
    /// Contact `id`, which landed at `from` and is now `at`, starts sliding
    /// `list`: the whole horizontal move from the landing slides it, as
    /// TouchKeyBar's slop does.
    pub(crate) fn begin_slide(&mut self, list: &'static str, id: u64, from: Point<Pixels>, at: Point<Pixels>, began: Instant, win: &mut Window, cx: &mut App) {
        // A second contact cannot take the first list's in-progress drag.
        // Its owner still needs to deliver Ended to that elastic list.
        if self.touch.slide.as_ref().is_some_and(|slide| slide.contact.is_some()) {
            return;
        }
        let previous = self.stop_slide(win, cx).filter(|slide| slide.list == list);
        let (epoch, motion) = previous.map_or_else(
            || (began, ScrollMotion::default()),
            |slide| (slide.epoch, slide.motion),
        );
        let mut slide = Slide { contact: Some(id), list, last: at, motion, epoch, glide: 0 };
        slide.motion.begin(slide.ms(began));
        let delta = horizontal_point(at - from);
        if delta.x != px(0.) {
            slide.motion.track(horizontal_vec(delta), slide.ms(touch_time()));
        }
        let elastic = self.lists.get(list, true);
        elastic.set_fold_vertical(false);
        elastic.touch_pan(delta, TouchPhase::Started, win);
        self.touch.slide = Some(slide);
    }

    /// The sliding contact moved, lifted or was canceled.
    pub(crate) fn follow_slide(&mut self, phase: TouchPhase, at: Point<Pixels>, win: &mut Window, cx: &mut Context<Self>) {
        let Some(slide) = self.touch.slide.as_mut() else { return };
        let list = self.lists.get(slide.list, true);
        if phase == TouchPhase::Moved || (phase == TouchPhase::Ended && at != slide.last) {
            let delta = horizontal_point(at - slide.last);
            slide.last = at;
            let ms = slide.ms(touch_time());
            slide.motion.track(horizontal_vec(delta), ms);
            list.touch_pan(delta, TouchPhase::Moved, win);
            if phase == TouchPhase::Moved { return; }
        }
        slide.contact = None;
        list.touch_pan(Point::default(), TouchPhase::Ended, win);
        // A slide flicks on; a cancel only lets go.
        if phase == TouchPhase::Ended {
            let ms = slide.ms(touch_time());
            slide.motion.release(ms);
        } else {
            slide.motion.stop();
        }
        if slide.motion.velocity() == Vec2::ZERO {
            self.touch.slide = None;
            return;
        }
        list.touch_pan(Point::default(), TouchPhase::MomentumStarted, win);
        self.touch.serial += 1;
        slide.glide = self.touch.serial;
        let glide = slide.glide;
        self.schedule_glide(glide, win, cx);
    }

    /// Drives the strip glide on the display's vsync (`on_next_frame`) instead
    /// of an out-of-phase background timer, avoiding frame jitter and input
    /// coalescing spikes.
    fn schedule_glide(&self, glide: u64, win: &mut Window, cx: &mut Context<Self>) {
        let ui = cx.entity().downgrade();
        win.on_next_frame(move |win, cx| {
            let _ = ui.update(cx, |ui, cx| {
                if ui.advance_glide(glide, win) {
                    ui.schedule_glide(glide, win, cx);
                }
            });
        });
    }

    /// One glide step; false once it rests or another took over.
    fn advance_glide(&mut self, glide: u64, win: &mut Window) -> bool {
        let Some(slide) = self.touch.slide.as_mut().filter(|s| s.glide == glide) else { return false };
        let list = self.lists.get(slide.list, true);
        let ms = slide.ms(Instant::now());
        let delta = slide.motion.advance(ms);
        if delta.x == 0. {
            if slide.motion.velocity() != Vec2::ZERO { return true; }
            self.touch.slide = None;
            list.touch_pan(Point::default(), TouchPhase::MomentumEnded, win);
            return false;
        }
        // A glide into an end moves nothing: it ends there, so the next tap
        // presses a key (GE-12).
        if !list.touch_pan(point(px(delta.x), px(0.)), TouchPhase::MomentumMoved, win) {
            slide.motion.stop();
        }
        true
    }

    /// A finger on a gliding list stops it; returns that list, so the
    /// finger only brakes it. Leaves an active finger drag (`glide == 0`) intact.
    pub(super) fn stop_slide(&mut self, win: &mut Window, _: &mut App) -> Option<Slide> {
        if !self.touch.slide.as_ref().is_some_and(|s| s.glide != 0) {
            return None;
        }
        let slide = self.touch.slide.take()?;
        self.lists.get(slide.list, true).touch_pan(Point::default(), TouchPhase::MomentumEnded, win);
        Some(slide)
    }
}

#[cfg(test)]
mod tests {
    use super::{horizontal_point, horizontal_vec};
    use gpui::{point, px};
    use graffitty_scene_core::glam::Vec2;

    #[test]
    fn horizontal_slide_ignores_vertical_drift() {
        let diagonal = point(px(24.), px(-30.));
        assert_eq!(horizontal_vec(diagonal), Vec2::new(24., 0.));
        assert_eq!(horizontal_point(diagonal), point(px(24.), px(0.)));
    }
}
