//! Fade the native full-window artwork after the first GPUI frame is presented.

#[cfg(any(target_os = "ios", target_os = "android"))]
use gpui::Window;
#[cfg(target_os = "ios")]
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::time::Instant;

#[cfg(target_os = "ios")]
unsafe extern "C" {
    fn graffitty_ios_launch_cover(view: *mut std::ffi::c_void, opacity: f32);
}

#[derive(Default)]
pub(super) enum Cover {
    #[default]
    Ready,
    Fading(Instant),
    Gone,
}

impl Cover {
    pub(super) fn is_visible(&self) -> bool {
        !matches!(self, Self::Gone)
    }

    /// Ends the cover at once; true when a native cover may still be attached.
    /// Repeating it reports false.
    fn end(&mut self) -> bool {
        std::mem::replace(self, Self::Gone).is_visible()
    }

    /// The home window lost activation (backgrounded or asleep mid-launch)
    /// or handed off to a workspace: remove the native view now, so it
    /// never shows again on resume or on the way back. Idempotent.
    #[cfg(target_os = "ios")]
    pub(super) fn cancel(&mut self, window: &Window) {
        if !self.end() {
            return;
        }
        if let Ok(RawWindowHandle::UiKit(handle)) = HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
            // SAFETY: on the main thread; UIKit only uses the borrowed view during this call.
            // Opacity 0 removes the cover; with none attached it does nothing.
            unsafe { graffitty_ios_launch_cover(handle.ui_view.as_ptr(), 0.0) };
        }
    }

    #[cfg(target_os = "android")]
    pub(super) fn cancel(&mut self, _window: &Window) {
        if self.end() {
            gpui_mobile::android::graffitty::launch_opacity(0.);
        }
    }

    #[cfg(target_os = "android")]
    pub(super) fn draw(&mut self, window: &mut Window) {
        let presented = gpui_mobile::first_frame_presented();
        let Some(opacity) = self.step(Instant::now(), presented) else { return };
        if presented {
            gpui_mobile::android::graffitty::launch_opacity(opacity);
        }
        if opacity > 0. {
            window.request_animation_frame();
        }
    }

    /// One draw at `now`: the opacity for the native cover, or `None` once it
    /// is gone. The fade starts only from a draw after GPUI presented its
    /// first frame (`presented`); until then the cover stays fully opaque.
    fn step(&mut self, now: Instant, presented: bool) -> Option<f32> {
        let since = match *self {
            Self::Ready => now,
            Self::Fading(since) => since,
            Self::Gone => return None,
        };
        let opacity = graffitty_scene_core::launch::cover_opacity(now.duration_since(since));
        if opacity <= 0.0 {
            *self = Self::Gone;
        } else if presented {
            *self = Self::Fading(since);
        }
        Some(opacity)
    }

    #[cfg(target_os = "ios")]
    pub(super) fn draw(&mut self, window: &mut Window) {
        let now = Instant::now();
        let presented = gpui_mobile::first_frame_presented();
        if !self.is_visible() {
            return;
        }
        let Ok(RawWindowHandle::UiKit(handle)) = HasWindowHandle::window_handle(window).map(|h| h.as_raw()) else {
            *self = Self::Gone;
            return;
        };
        let Some(opacity) = self.step(now, presented) else { return };
        // SAFETY: GPUI renders on the main thread. UIKit only uses the borrowed view during this call.
        unsafe { graffitty_ios_launch_cover(handle.ui_view.as_ptr(), opacity) };
        if opacity > 0.0 {
            window.request_animation_frame();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Cover;
    use std::time::{Duration, Instant};

    const FADE: Duration = Duration::from_millis(350);

    #[test]
    fn the_cover_stays_opaque_until_the_first_frame_is_presented() {
        let t0 = Instant::now();
        let mut cover = Cover::Ready;
        // `open_window` draws before any frame is presented, then slow
        // launches draw again: none of them may start the fade.
        for late in [0, 200, 5_000] {
            assert_eq!(cover.step(t0 + Duration::from_millis(late), false), Some(1.0));
            assert!(matches!(cover, Cover::Ready), "{late} ms before presentation");
        }
        // The first draw after presentation starts the clock there.
        let shown = t0 + Duration::from_secs(10);
        assert_eq!(cover.step(shown, true), Some(1.0));
        assert!(matches!(cover, Cover::Fading(since) if since == shown));
        assert_eq!(cover.step(shown + FADE / 2, true), Some(0.5));
        assert!(matches!(cover, Cover::Fading(since) if since == shown), "the start stays put");
    }

    #[test]
    fn the_fade_ends_at_the_shared_duration_and_stays_gone() {
        let shown = Instant::now();
        let mut cover = Cover::Ready;
        assert_eq!(cover.step(shown, true), Some(1.0));
        let almost = cover.step(shown + FADE - Duration::from_millis(1), true).unwrap();
        assert!(almost > 0.0 && cover.is_visible());
        // The last step removes the UIKit view (opacity 0), once.
        assert_eq!(cover.step(shown + FADE, true), Some(0.0));
        assert!(!cover.is_visible());
        assert_eq!(cover.step(shown + FADE * 10, true), None);
        assert!(!cover.end(), "nothing is left to cancel");
    }

    #[test]
    fn a_resume_long_after_the_first_frame_removes_the_cover_without_redrawing_it() {
        // Backgrounded mid-fade: the next draw is past the fade.
        let shown = Instant::now();
        let mut cover = Cover::Fading(shown);
        assert_eq!(cover.step(shown + Duration::from_secs(30), true), Some(0.0));
        assert_eq!(cover.step(shown + Duration::from_secs(31), true), None);
    }

    #[test]
    fn cancelling_before_or_during_the_fade_leaves_nothing_to_draw() {
        let t0 = Instant::now();
        // Before the first presented frame, after an unpresented draw.
        let mut early = Cover::Ready;
        assert_eq!(early.step(t0, false), Some(1.0));
        assert!(early.end());
        assert_eq!(early.step(t0 + Duration::from_millis(1), true), None, "no fade restarts after a cancel");
        // Mid-fade.
        let mut fading = Cover::Ready;
        fading.step(t0, true);
        assert!(fading.end());
        assert_eq!(fading.step(t0 + FADE / 4, true), None);
        assert!(!fading.end());
    }

    #[test]
    fn ending_the_cover_is_idempotent() {
        for mut cover in [Cover::Ready, Cover::Fading(Instant::now())] {
            assert!(cover.end(), "a cover not yet gone may hold the native view");
            assert!(!cover.is_visible());
            assert!(!cover.end(), "a second cancel removes nothing");
        }
        assert!(!Cover::Gone.end());
    }
}
