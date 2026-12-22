//! A floating pane's resize bands as one element (desktop).
//!
//! Each band keeps the layout node, hitbox, cursor and press of the div it
//! replaces (`div().absolute().left().top().w().h().cursor()` with a left
//! mouse-down listener), in the same order, without a `Div` and a listener
//! per band. Uses only `gpui`, so the gpui crate's window tests can build it.

use gpui::*;
use std::rc::Rc;

/// What a press on band `index` runs, on the view that owns the bands.
pub(crate) type BandPress<V> = Rc<dyn Fn(&mut V, usize, &MouseDownEvent, &mut Window, &mut Context<V>)>;

/// Bands `[x, y, w, h]` in the parent's space, front-most last, each with
/// its hover cursor.
pub(crate) struct ResizeBands<V: 'static> {
    bands: Vec<([f32; 4], CursorStyle)>,
    view: WeakEntity<V>,
    press: BandPress<V>,
}

impl<V: 'static> ResizeBands<V> {
    pub(crate) fn new(bands: Vec<([f32; 4], CursorStyle)>, view: WeakEntity<V>, press: BandPress<V>) -> Self {
        Self { bands, view, press }
    }
}

#[derive(Default)]
struct BandStyle(StyleRefinement);

impl Styled for BandStyle {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.0
    }
}

/// The layout a band div gets from `div().absolute().left().top().w().h()`.
pub(crate) fn band_style([x, y, w, h]: [f32; 4]) -> StyleRefinement {
    BandStyle::default().absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h)).0
}

/// Which band a press goes to. Each band div bubbled its press in reverse
/// paint order and stopped propagation, so the last hovered band wins.
pub(crate) fn pressed_band(count: usize, hovered: impl Fn(usize) -> bool) -> Option<usize> {
    (0..count).rev().find(|&i| hovered(i))
}

impl<V: 'static> IntoElement for ResizeBands<V> {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl<V: 'static> Element for ResizeBands<V> {
    type RequestLayoutState = Vec<LayoutId>;
    type PrepaintState = Vec<Hitbox>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, cx: &mut App) -> (LayoutId, Vec<LayoutId>) {
        let bands: Vec<LayoutId> = self.bands.iter().map(|(rect, _)| {
            let mut style = Style::default();
            style.refine(&band_style(*rect));
            window.request_layout(style, [], cx)
        }).collect();
        // An empty box at the parent's origin: each band keeps the offset, and
        // so the device-pixel snapping, it had as the parent's own child.
        let mut root = Style::default();
        root.refine(&band_style([0.; 4]));
        (window.request_layout(root, bands.iter().copied(), cx), bands)
    }

    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, bands: &mut Vec<LayoutId>, window: &mut Window, _: &mut App) -> Vec<Hitbox> {
        bands.iter().map(|&band| {
            let bounds = window.layout_bounds(band);
            window.insert_hitbox(bounds, HitboxBehavior::Normal)
        }).collect()
    }

    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut Vec<LayoutId>, hitboxes: &mut Vec<Hitbox>, window: &mut Window, cx: &mut App) {
        // Div::paint per band: a drag's own cursor while one is active.
        for (hitbox, (_, cursor)) in hitboxes.iter().zip(&self.bands) {
            if cx.has_active_drag() {
                if let Some(cursor) = cx.active_drag_cursor_style() {
                    window.set_window_cursor_style(cursor);
                }
            } else {
                window.set_cursor_style(*cursor, hitbox);
            }
        }
        let hitboxes = std::mem::take(hitboxes);
        let (view, press) = (self.view.clone(), self.press.clone());
        window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || e.button != MouseButton::Left {
                return;
            }
            let Some(band) = pressed_band(hitboxes.len(), |i| hitboxes[i].is_hovered(window)) else { return };
            view.update(cx, |view, cx| press(view, band, e, window, cx)).ok();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{band_style, pressed_band};
    use gpui::{CursorStyle, Styled, div, px};

    #[test]
    fn band_layout_matches_the_band_div() {
        for rect in [[12.5, 40.25, 1.26, 52.], [-9., -9., 400.3, 17.08], [0.; 4]] {
            let [x, y, w, h] = rect;
            let mut band = div().absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h))
                .cursor(CursorStyle::ResizeLeftRight);
            let mut layout = band.style().clone();
            // The cursor is painted per hitbox, not laid out.
            layout.mouse_cursor = None;
            assert_eq!(layout, band_style(rect));
        }
    }

    #[test]
    fn the_last_hovered_band_takes_the_press() {
        // A corner overlaps both of its sides; the corner comes later.
        let hovered = [true, false, true, false, true, false, false, false];
        assert_eq!(pressed_band(8, |i| hovered[i]), Some(4));
        assert_eq!(pressed_band(8, |_| false), None);
        assert_eq!(pressed_band(0, |_| true), None);
    }
}
