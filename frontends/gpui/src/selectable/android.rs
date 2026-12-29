//! Android owns the scroll, text selection and contextual toolbar together.
//! One lease per painted reader prevents an old frame removing its replacement.
use gpui::{Bounds, IntoElement, Pixels, Styled, canvas};
use serde_json::json;
use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, Ordering};

struct Reader {
    _activation: gpui::Subscription,
    owner: u64,
    state: RefCell<String>,
}

impl Reader {
    fn hide(&self) {
        if !self.state.take().is_empty() {
            send(json!({"remove":self.owner}));
        }
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.hide();
    }
}

fn send(payload: serde_json::Value) {
    gpui_mobile::android::graffitty::selectable_reader(&payload.to_string());
}

pub(crate) fn action(kind: &str, copy: bool, text: &str) {
    send(json!({"kind":kind,"copy":copy,"text":text}));
}

pub(crate) fn reader(kind: &'static str, text: String, log: bool) -> impl IntoElement {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    canvas(
        |_, _, _| (),
        move |bounds: Bounds<Pixels>, _, window, cx| {
            if !window.is_window_active() {
                return;
            }
            let entity = window.use_keyed_state("native-reader", cx, |window, cx| Reader {
                _activation: cx.observe_window_activation(
                    window,
                    |reader: &mut Reader, window, _| {
                        if !window.is_window_active() {
                            reader.hide();
                        }
                    },
                ),
                owner: NEXT.fetch_add(1, Ordering::Relaxed),
                state: RefCell::default(),
            });
            let reader = entity.read(cx);
            let scale = window.scale_factor();
            let origin = gpui_mobile::android::graffitty::content_origin();
            let placement =
                crate::native_placement::place(bounds, window.content_mask().bounds, origin, scale);
            let [x, y, w, h] = placement.clip;
            let [left, top, width, height] = placement.content;
            let data = json!({
                "owner":reader.owner, "kind":kind, "log":log, "text":text, "scale":scale,
                "x":x, "y":y, "w":w, "h":h,
                "top":top, "left":left, "width":width, "height":height
            })
            .to_string();
            let mut previous = reader.state.borrow_mut();
            if *previous != data {
                gpui_mobile::android::graffitty::selectable_reader(&data);
                *previous = data;
            }
        },
    )
    .size_full()
}
