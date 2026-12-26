//! Where a mod overlay (`openOverlay`) sits in its viewport.
//!
//! - A dialog centers; a popup opens at its anchor and flips left or up
//!   when it would cross the far margin.
//! - Both stay a margin inside the viewport and shrink to fit it.
//! - A caller's size wins over the kind's default, down to a minimum.
//!
//! Frontends adapt the kind to their platform with [`effective_kind`].

const DEFAULT_DIALOG_SIZE: [f32; 2] = [480., 360.];
const DEFAULT_POPUP_SIZE: [f32; 2] = [320., 240.];
const DEFAULT_WINDOW_SIZE: [f32; 2] = [520., 400.];
/// The smallest overlay, also a native overlay window's minimum size.
pub const MIN_OVERLAY_SIZE: [f32; 2] = [120., 80.];
const VIEWPORT_MARGIN: f32 = 16.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlayKind {
    Dialog,
    Popup,
    Window,
}

impl OverlayKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dialog => "dialog",
            Self::Popup => "popup",
            Self::Window => "window",
        }
    }
}

/// The kind as presented: where a frontend shows one window at a time
/// (`single_window`: mobile platforms, touch screens), a `window` overlay
/// is an in-window dialog.
pub fn effective_kind(kind: OverlayKind, single_window: bool) -> OverlayKind {
    if kind == OverlayKind::Window && single_window { OverlayKind::Dialog } else { kind }
}

/// The caller's `width` and `height`, else the kind's default, each at
/// least [`MIN_OVERLAY_SIZE`].
pub fn resolved_size(kind: OverlayKind, width: Option<f32>, height: Option<f32>) -> [f32; 2] {
    let default = match kind {
        OverlayKind::Dialog => DEFAULT_DIALOG_SIZE,
        OverlayKind::Popup => DEFAULT_POPUP_SIZE,
        OverlayKind::Window => DEFAULT_WINDOW_SIZE,
    };
    [
        width.unwrap_or(default[0]).max(MIN_OVERLAY_SIZE[0]),
        height.unwrap_or(default[1]).max(MIN_OVERLAY_SIZE[1]),
    ]
}

/// `size` at a magnification, never below [`MIN_OVERLAY_SIZE`].
pub fn scaled_size(size: [f32; 2], scale: f32) -> [f32; 2] {
    std::array::from_fn(|i| (size[i] * scale).round().max(MIN_OVERLAY_SIZE[i]))
}

/// Computes `[x, y, w, h]` inside a viewport of `[vw, vh]`.
/// Dialogs center; popups anchor near `anchor` (flipping if needed) and clamp inside the viewport.
pub fn place_in_viewport(
    kind: OverlayKind,
    desired: [f32; 2],
    anchor: Option<[f32; 2]>,
    viewport: [f32; 2],
) -> [f32; 4] {
    // Give up the outer margin before shrinking the overlay below its minimum.
    let axis = |i: usize| {
        let span = viewport[i].max(1.);
        let minimum = MIN_OVERLAY_SIZE[i].min(span);
        let margin = VIEWPORT_MARGIN.min((span - minimum) * 0.5);
        let size = desired[i].clamp(minimum, (span - 2. * margin).max(minimum));
        let room = span - size;
        let origin = match (kind, anchor) {
            (OverlayKind::Popup, Some(point)) => {
                let far = (room - margin).max(margin);
                let at = if point[i] <= far { point[i] } else { point[i] - size };
                at.clamp(margin, far)
            }
            _ => room * 0.5,
        };
        (origin, size)
    };
    let (x, w) = axis(0);
    let (y, h) = axis(1);
    [x, y, w, h]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dialogs_center_and_popups_flip_inside_the_viewport_margins() {
        // A dialog centers and shrinks inside a compact viewport.
        assert_eq!(place_in_viewport(OverlayKind::Dialog, [600., 500.], None, [400., 300.]), [16., 16., 368., 268.]);
        // A popup near the bottom-right flips left and up and stays inside the margins.
        let popup = place_in_viewport(OverlayKind::Popup, [200., 120.], Some([780., 580.]), [800., 600.]);
        assert_eq!(popup, [580., 460., 200., 120.]);
        // One with room opens at its anchor; one without an anchor centers.
        assert_eq!(place_in_viewport(OverlayKind::Popup, [200., 120.], Some([40., 50.]), [800., 600.]), [40., 50., 200., 120.]);
        assert_eq!(place_in_viewport(OverlayKind::Popup, [200., 120.], None, [800., 600.]), [300., 240., 200., 120.]);
        // A window overlay placed in-window centers like a dialog.
        assert_eq!(place_in_viewport(OverlayKind::Window, [200., 120.], Some([40., 50.]), [800., 600.]), [300., 240., 200., 120.]);
    }

    #[test]
    fn a_tiny_viewport_keeps_a_positive_overlay() {
        let [x, y, w, h] = place_in_viewport(OverlayKind::Popup, [320., 240.], Some([5., 5.]), [20., 10.]);
        assert_eq!([x, y, w, h], [0., 0., 20., 10.]);
        for width in 1..=165 {
            let span = width as f32;
            let [x, y, w, h] = place_in_viewport(
                OverlayKind::Popup, [320., 240.], Some([span, -3.]), [span, span],
            );
            assert!(x >= 0. && y >= 0. && x + w <= span && y + h <= span);
            assert!(w >= 120_f32.min(span) && h >= 80_f32.min(span));
        }
        assert_eq!(place_in_viewport(OverlayKind::Dialog, [320., 240.], None, [0., 0.]), [0., 0., 1., 1.]);
    }

    #[test]
    fn sizes_default_per_kind_and_never_go_below_the_minimum() {
        assert_eq!(resolved_size(OverlayKind::Dialog, None, None), DEFAULT_DIALOG_SIZE);
        assert_eq!(resolved_size(OverlayKind::Popup, None, None), DEFAULT_POPUP_SIZE);
        assert_eq!(resolved_size(OverlayKind::Window, None, None), DEFAULT_WINDOW_SIZE);
        assert_eq!(resolved_size(OverlayKind::Popup, Some(260.), Some(10.)), [260., MIN_OVERLAY_SIZE[1]]);
        assert_eq!(resolved_size(OverlayKind::Dialog, Some(1.), None), [MIN_OVERLAY_SIZE[0], DEFAULT_DIALOG_SIZE[1]]);
    }

    #[test]
    fn a_magnified_overlay_grows_and_keeps_the_minimum() {
        assert_eq!(scaled_size([320., 240.], 1.5), [480., 360.]);
        assert_eq!(scaled_size([320., 240.], 1.), [320., 240.]);
        assert_eq!(scaled_size([200., 100.], 0.5), MIN_OVERLAY_SIZE);
    }

    #[test]
    fn a_single_window_frontend_presents_window_overlays_as_dialogs() {
        assert_eq!(effective_kind(OverlayKind::Window, true), OverlayKind::Dialog);
        assert_eq!(effective_kind(OverlayKind::Window, false), OverlayKind::Window);
        for kind in [OverlayKind::Dialog, OverlayKind::Popup] {
            assert_eq!(effective_kind(kind, true), kind);
        }
        assert_eq!([OverlayKind::Dialog, OverlayKind::Popup, OverlayKind::Window].map(OverlayKind::as_str), ["dialog", "popup", "window"]);
    }
}
