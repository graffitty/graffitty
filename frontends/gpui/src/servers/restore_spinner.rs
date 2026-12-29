//! The native animator outlives stalls in workspace construction. The keyed
//! state retires when the first frame without the cover replaces it.
use gpui::{App, Bounds, IntoElement, Pixels, Styled, Window, canvas, px};

#[derive(Default)]
struct Spinner {
    _activation: Option<gpui::Subscription>,
    #[cfg(target_os = "ios")]
    layer: std::cell::Cell<*mut std::ffi::c_void>,
    #[cfg(target_os = "android")]
    id: std::cell::OnceCell<i64>,
    #[cfg(target_os = "android")]
    bounds: std::cell::Cell<Option<[i32; 3]>>,
}

#[cfg(target_os = "ios")]
unsafe extern "C" {
    fn graffitty_restore_spinner(
        view: *mut std::ffi::c_void,
        layer: *mut std::ffi::c_void,
        x: f32,
        y: f32,
        size: f32,
    ) -> *mut std::ffi::c_void;
}

impl Spinner {
    fn place(&self, bounds: Bounds<Pixels>, window: &Window) {
        #[cfg(target_os = "ios")]
        {
            let x = f32::from(bounds.origin.x);
            let y = f32::from(bounds.origin.y);
            let size = f32::from(bounds.size.width);
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            if let Ok(RawWindowHandle::UiKit(h)) =
                HasWindowHandle::window_handle(window).map(|h| h.as_raw())
            {
                // SAFETY: main thread, UIKit borrows the view. Keep one retained layer until Drop.
                self.layer.set(unsafe {
                    graffitty_restore_spinner(h.ui_view.as_ptr(), self.layer.get(), x, y, size)
                });
            }
        }
        #[cfg(target_os = "android")]
        {
            let origin = gpui_mobile::android::graffitty::content_origin();
            let [x, y, side, _] =
                crate::native_placement::place(bounds, bounds, origin, window.scale_factor()).clip;
            let rect = [x, y, side];
            if self.bounds.replace(Some(rect)) != Some(rect) {
                gpui_mobile::android::graffitty::restore_spinner(self.id(), rect);
            }
        }
    }

    #[cfg(target_os = "android")]
    fn id(&self) -> i64 {
        use std::sync::atomic::{AtomicI64, Ordering};
        static NEXT: AtomicI64 = AtomicI64::new(1);
        *self.id.get_or_init(|| NEXT.fetch_add(1, Ordering::Relaxed))
    }

    fn hide(&self) {
        #[cfg(target_os = "ios")]
        // SAFETY: consume the retained layer once on the UI thread.
        unsafe {
            graffitty_restore_spinner(std::ptr::null_mut(), self.layer.take(), 0., 0., 0.);
        }
        #[cfg(target_os = "android")]
        if self.bounds.take().is_some() {
            gpui_mobile::android::graffitty::restore_spinner(self.id(), [0; 3]);
        }
    }
}

impl Drop for Spinner {
    fn drop(&mut self) {
        self.hide();
    }
}

pub(super) fn element() -> impl IntoElement {
    canvas(
        |_, _, _| (),
        |bounds, _, window: &mut Window, cx: &mut App| {
            if !window.is_window_active() {
                return;
            }
            let spinner = window.use_keyed_state("restore-spinner", cx, |window, cx| {
                let mut state = Spinner::default();
                state._activation = Some(cx.observe_window_activation(
                    window,
                    |spinner: &mut Spinner, window, _| {
                        if !window.is_window_active() {
                            spinner.hide();
                        }
                    },
                ));
                state
            });
            spinner.read(cx).place(bounds, window);
        },
    )
    .size(px(20.))
}
