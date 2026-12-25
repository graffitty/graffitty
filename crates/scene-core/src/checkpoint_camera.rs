//! The checkpoint preview's camera: pure maths, no GPUI.
//!
//! `[x, y, w, h]` rectangles are canvas units; everything else is viewport
//! pixels from the preview's top left corner.
use crate::main_detent::WheelZoomAccumulator;
use glam::Vec2;

/// Room around a fitted tab, in viewport pixels: enough for Main View's name.
const MARGIN: f32 = 24.;
/// How far wires may widen a fit on each side, relative to the panes.
const DETOUR: f32 = 0.15;
/// Panning keeps at least this much of the tab in sight.
const KEEP: f32 = 48.;
/// Zoom limits, relative to the fitted zoom.
const OUT: f32 = 0.5;
const IN: f32 = 12.;
/// A fit eases for this many seconds.
const FIT_TIME: f32 = 0.18;

/// `viewport = canvas * zoom + offset`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Projection {
    pub zoom: f32,
    pub offset: Vec2,
}

impl Projection {
    pub fn rect(self, [x, y, w, h]: [f32; 4]) -> [f32; 4] {
        let at = Vec2::new(x, y) * self.zoom + self.offset;
        [at.x, at.y, w * self.zoom, h * self.zoom]
    }

    fn center(self, viewport: Vec2) -> Vec2 {
        (viewport * 0.5 - self.offset) / self.zoom
    }

    fn about(zoom: f32, center: Vec2, viewport: Vec2) -> Self {
        Self { zoom, offset: viewport * 0.5 - center * zoom }
    }
}

/// The box around Main View and every pane, wherever a floating pane sits.
/// Unusable rectangles are skipped.
pub fn content(area: [f32; 4], panes: impl IntoIterator<Item = [f32; 4]>) -> [f32; 4] {
    let (mut lo, mut hi) = (Vec2::INFINITY, Vec2::NEG_INFINITY);
    for [x, y, w, h] in std::iter::once(area).chain(panes) {
        if [x, y, w, h].iter().all(|n| n.is_finite()) && w > 0. && h > 0. {
            lo = lo.min(Vec2::new(x, y));
            hi = hi.max(Vec2::new(x + w, y + h));
        }
    }
    if lo.x < hi.x && lo.y < hi.y { [lo.x, lo.y, hi.x - lo.x, hi.y - lo.y] } else { [0., 0., 1., 1.] }
}

/// `content` grown to hold the wires at `points`, by at most `DETOUR` of its
/// size on each side: one long detour must not shrink the panes much.
pub fn with_wires([x, y, w, h]: [f32; 4], points: impl IntoIterator<Item = Vec2>) -> [f32; 4] {
    let (min, max) = (Vec2::new(x, y), Vec2::new(x + w, y + h));
    let room = (max - min) * DETOUR;
    let (mut lo, mut hi) = (min, max);
    for p in points.into_iter().filter(|p| p.is_finite()) {
        lo = lo.min(p);
        hi = hi.max(p);
    }
    let (lo, hi) = (lo.max(min - room), hi.min(max + room));
    [lo.x, lo.y, hi.x - lo.x, hi.y - lo.y]
}

/// All of `content`, centred in the viewport.
pub fn fitted([x, y, w, h]: [f32; 4], viewport: Vec2) -> Projection {
    let room = (viewport - 2. * MARGIN).max(viewport * 0.5).max(Vec2::ONE);
    let zoom = (room.x / w.max(1e-3)).min(room.y / h.max(1e-3));
    Projection::about(zoom, Vec2::new(x + w * 0.5, y + h * 0.5), viewport)
}

/// Fitted until the user moves it. Then it keeps its zoom and its centre, also
/// while the viewport changes size.
#[derive(Clone, Debug, Default)]
pub struct Camera {
    view: Option<(f32, Vec2)>,
    wheel: WheelZoomAccumulator,
    /// Where a fit started, and the seconds since.
    fitting: Option<(f32, Vec2, f32)>,
}

impl Camera {
    pub fn projection(&self, content: [f32; 4], viewport: Vec2) -> Projection {
        let fit = fitted(content, viewport);
        if let Some((zoom, center, elapsed)) = self.fitting {
            let left = (1. - elapsed / FIT_TIME).clamp(0., 1.).powi(3);
            let zoom = fit.zoom * (zoom / fit.zoom).powf(left);
            return Projection::about(zoom, fit.center(viewport).lerp(center, left), viewport);
        }
        self.view.map_or(fit, |(zoom, center)| held(Projection::about(zoom, center, viewport), content, viewport))
    }

    pub fn is_fitted(&self) -> bool {
        self.view.is_none()
    }

    /// Zoom by `factor` about `anchor`, and pan by `delta`.
    pub fn transform(&mut self, factor: f32, anchor: Vec2, delta: Vec2, content: [f32; 4], viewport: Vec2) {
        if !factor.is_finite() || factor <= 0. || !anchor.is_finite() || !delta.is_finite() {
            return;
        }
        let old = self.projection(content, viewport);
        let fit = fitted(content, viewport).zoom;
        let zoom = (old.zoom * factor).clamp(fit * OUT, fit * IN);
        let offset = anchor + delta + (old.offset - anchor) * (zoom / old.zoom);
        let new = held(Projection { zoom, offset }, content, viewport);
        self.fitting = None;
        self.view = Some((new.zoom, new.center(viewport)));
    }

    /// A direct gesture: takes over from a wheel zoom that is still easing.
    pub fn gesture(&mut self, factor: f32, anchor: Vec2, delta: Vec2, content: [f32; 4], viewport: Vec2) {
        self.wheel.cancel();
        self.transform(factor, anchor, delta, content, viewport);
    }

    /// Wheel notches zoom smoothly, as in the workspace.
    pub fn notch(&mut self, notches: f32, anchor: Vec2, content: [f32; 4], viewport: Vec2) {
        let step = self.wheel.add(notches, anchor, 1., None);
        self.transform(step.factor, anchor, Vec2::ZERO, content, viewport);
    }

    /// Ease back to the whole tab.
    pub fn fit(&mut self, content: [f32; 4], viewport: Vec2) {
        if self.view.is_some() {
            let now = self.projection(content, viewport);
            self.fitting = Some((now.zoom, now.center(viewport), 0.));
        }
        self.wheel.cancel();
        self.view = None;
    }

    pub fn moving(&self) -> bool {
        self.fitting.is_some() || self.wheel.active()
    }

    /// Move on by `dt` seconds.
    pub fn advance(&mut self, dt: f32, content: [f32; 4], viewport: Vec2) {
        if let Some((.., elapsed)) = &mut self.fitting {
            *elapsed += dt.max(0.);
            if *elapsed >= FIT_TIME {
                self.fitting = None;
            }
        }
        if self.wheel.active() {
            let step = self.wheel.advance(dt);
            self.transform(step.factor, step.anchor, Vec2::ZERO, content, viewport);
        }
    }
}

/// `view`, with part of the content kept inside the viewport.
fn held(mut view: Projection, content: [f32; 4], viewport: Vec2) -> Projection {
    let [x, y, w, h] = view.rect(content);
    let (at, size) = (Vec2::new(x, y), Vec2::new(w, h));
    let keep = Vec2::splat(KEEP).min(size).min(viewport * 0.5);
    view.offset += at.clamp(keep - size, viewport - keep) - at;
    view
}

/// Two fingers' step from `old` to `new`: the zoom factor, the old middle and
/// how far the middle moved.
pub fn pinch(old: [Vec2; 2], new: [Vec2; 2]) -> (f32, Vec2, Vec2) {
    let apart = |[a, b]: [Vec2; 2]| a.distance(b).max(1.);
    let middle = |[a, b]: [Vec2; 2]| (a + b) * 0.5;
    (apart(new) / apart(old), middle(old), middle(new) - middle(old))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TAB: [f32; 4] = [100., 50., 1600., 1000.];
    const VIEW: Vec2 = Vec2::new(640., 420.);

    fn near(a: Vec2, b: Vec2) {
        assert!(a.distance(b) < 1e-2, "{a} != {b}");
    }

    fn canvas(view: Projection, at: Vec2) -> Vec2 {
        (at - view.offset) / view.zoom
    }

    #[test]
    fn a_fit_shows_all_panes_centred_on_any_screen() {
        let all = content(TAB, [[-300., 0., 500., 400.], [f32::NAN, 0., 9., 9.], [9e5, 0., 0., 9.]]);
        assert_eq!(all, [-300., 0., 2000., 1050.]);
        for view in [VIEW, Vec2::new(320., 180.), Vec2::new(40., 700.)] {
            let [x, y, w, h] = Camera::default().projection(all, view).rect(all);
            assert!(x >= 0. && y >= 0. && x + w <= view.x && y + h <= view.y);
            near(Vec2::new(x + w * 0.5, y + h * 0.5), view * 0.5);
        }
        assert_eq!(content([0.; 4], []), [0., 0., 1., 1.]);
        assert!(fitted(TAB, Vec2::ZERO).zoom > 0.);
    }

    #[test]
    fn a_fit_shows_wires_around_the_panes_but_not_a_huge_detour() {
        let panes = [0., 0., 1000., 400.];
        assert_eq!(with_wires(panes, [Vec2::new(500., 200.), Vec2::NAN]), panes);
        assert_eq!(with_wires(panes, [Vec2::new(-80., 430.), Vec2::new(1010., 5.)]), [-80., 0., 1090., 430.]);
        assert_eq!(with_wires(panes, [Vec2::new(-9000., 9000.)]), [-150., 0., 1150., 460.]);
    }

    #[test]
    fn zoom_keeps_the_point_under_the_pointer() {
        let mut camera = Camera::default();
        let at = Vec2::new(200., 150.);
        let before = canvas(camera.projection(TAB, VIEW), at);
        camera.gesture(1.7, at, Vec2::ZERO, TAB, VIEW);
        near(canvas(camera.projection(TAB, VIEW), at), before);
        camera.gesture(1.2, at, Vec2::new(12., -7.), TAB, VIEW);
        near(canvas(camera.projection(TAB, VIEW), at + Vec2::new(12., -7.)), before);
    }

    #[test]
    fn zoom_and_pan_stay_in_reach() {
        let mut camera = Camera::default();
        let fit = fitted(TAB, VIEW).zoom;
        camera.gesture(1e6, VIEW * 0.5, Vec2::ZERO, TAB, VIEW);
        assert!((camera.projection(TAB, VIEW).zoom / fit - IN).abs() < 1e-3);
        camera.gesture(1e-6, VIEW * 0.5, Vec2::ZERO, TAB, VIEW);
        assert!((camera.projection(TAB, VIEW).zoom / fit - OUT).abs() < 1e-3);
        camera.gesture(1., Vec2::ZERO, Vec2::new(1e5, -1e5), TAB, VIEW);
        let [x, y, _, h] = camera.projection(TAB, VIEW).rect(TAB);
        assert!((x - (VIEW.x - KEEP)).abs() < 1e-1 && (y + h - KEEP).abs() < 1e-1);
        let held = camera.projection(TAB, VIEW);
        for bad in [0., -1., f32::NAN] {
            camera.gesture(bad, Vec2::ZERO, Vec2::ZERO, TAB, VIEW);
        }
        assert_eq!(camera.projection(TAB, VIEW), held);
    }

    #[test]
    fn a_moved_view_keeps_its_centre_when_the_window_resizes() {
        let mut camera = Camera::default();
        camera.gesture(3., Vec2::new(200., 100.), Vec2::ZERO, TAB, VIEW);
        let (small, large) = (camera.projection(TAB, VIEW), camera.projection(TAB, VIEW * 1.5));
        near(small.center(VIEW), large.center(VIEW * 1.5));
        assert_eq!(small.zoom, large.zoom);
    }

    #[test]
    fn wheel_and_fit_ease_and_then_rest() {
        let mut camera = Camera::default();
        let start = camera.projection(TAB, VIEW).zoom;
        camera.notch(1., VIEW * 0.5, TAB, VIEW);
        assert!(camera.moving() && !camera.is_fitted());
        let first = camera.projection(TAB, VIEW).zoom;
        assert!(first > start);
        for _ in 0..60 {
            camera.advance(1. / 60., TAB, VIEW);
        }
        assert!(!camera.moving() && camera.projection(TAB, VIEW).zoom > first);

        let from = camera.projection(TAB, VIEW);
        camera.fit(TAB, VIEW);
        let eased = camera.projection(TAB, VIEW);
        assert!((eased.zoom - from.zoom).abs() < 1e-4);
        near(eased.offset, from.offset);
        for _ in 0..60 {
            camera.advance(1. / 60., TAB, VIEW);
        }
        assert!(!camera.moving() && camera.is_fitted());
        assert_eq!(camera.projection(TAB, VIEW), fitted(TAB, VIEW));
        camera.fit(TAB, VIEW);
        assert!(!camera.moving(), "a fitted view has nowhere to go");
    }

    #[test]
    fn a_pinch_zooms_and_pans_with_the_fingers() {
        let old = [Vec2::new(100., 100.), Vec2::new(200., 100.)];
        let new = [Vec2::new(60., 120.), Vec2::new(260., 120.)];
        assert_eq!(pinch(old, new), (2., Vec2::new(150., 100.), Vec2::new(10., 20.)));
        assert!(pinch([Vec2::ZERO; 2], new).0.is_finite());
    }
}
