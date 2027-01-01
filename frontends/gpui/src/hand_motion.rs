//! Camera hand gestures on the workspace: pan, zoom, fit, fit all, text size,
//! terminal scroll and session steps.
//!
//! `graffitty_hand_tracking` recognises the gestures. Distances arrive in
//! camera frame heights ("fh") and scale with the visible workspace height.
//! Pan and zoom are absolute: each value counts from the gesture's begin, so
//! bringing the hands back restores the view, even after the Main View
//! detent or the zoom limit held a step. Scrolling is a wheel over the
//! focused terminal, so copy mode, mouse-tracking and alternate-screen
//! programs get it as they get a wheel. Carrying, resizing, dropping,
//! and monitor focus are handled elsewhere.
use super::*;
use graffitty_client_config::bindings::Action;
use graffitty_hand_tracking::Action as Hand;

/// WorkspaceView.HAND_PAN_GAIN: view pixels per fh of visible height.
const PAN_GAIN: f32 = 2.;
/// WorkspaceView.HAND_SCROLL_ROWS: terminal rows per fh.
const SCROLL_ROWS: f32 = 60.;
/// `apply_hand_actions` clamps a zoom to e^±3 of its begin.
const ZOOM_LIMIT: f32 = 3.;

/// What the current hand gestures have applied so far.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Motion {
    /// The pan offset already applied since `PanBegin`, view pixels.
    pan: [f32; 2],
    /// The tab and its view scale at `ZoomBegin`.
    zoom: Option<(u64, f32)>,
    /// Rows a scroll has not moved yet (`_hand_scroll_rows`).
    scroll_rows: f32,
}

impl Motion {
    /// The step that takes the applied pan to `offset` from where the hand
    /// took hold. The caller applies it and calls [`Self::panned`].
    fn pan_step(&self, offset: [f32; 2]) -> Option<[f32; 2]> {
        let step = [offset[0] - self.pan[0], offset[1] - self.pan[1]];
        (offset.iter().all(|v| v.is_finite()) && step != [0., 0.]).then_some(step)
    }

    fn panned(&mut self, offset: [f32; 2]) {
        self.pan = offset;
    }

    /// The begin scale of a zoom on `tab`. A zoom that began without a view,
    /// or on another tab, starts from the view now (`scale` at `ln_scale`).
    fn zoom_base(&mut self, tab: u64, ln_scale: f32, scale: f32) -> f32 {
        match self.zoom {
            Some((began, base)) if began == tab => base,
            _ => {
                let base = scale / ln_scale.clamp(-ZOOM_LIMIT, ZOOM_LIMIT).exp();
                self.zoom = Some((tab, base));
                base
            }
        }
    }

    /// Whole rows to scroll for `distance` fh, keeping the fraction.
    fn scroll_step(&mut self, distance: f32) -> i32 {
        if !distance.is_finite() {
            return 0;
        }
        self.scroll_rows += distance * SCROLL_ROWS;
        let rows = self.scroll_rows.trunc();
        self.scroll_rows -= rows;
        rows as i32
    }
}

/// The factor that takes the view from `scale` to `base` × e^`ln_scale`,
/// clamped to e^±3. It compares with the view itself, so a step the
/// detent snapped or the zoom limit cut never shifts the later ones.
fn zoom_factor(base: f32, ln_scale: f32, scale: f32) -> Option<f32> {
    let factor = base * ln_scale.clamp(-ZOOM_LIMIT, ZOOM_LIMIT).exp() / scale;
    (ln_scale.is_finite() && base > 0. && scale > 0. && factor.is_finite() && (factor - 1.).abs() > 1e-4)
        .then_some(factor)
}

/// The wheel distance of `rows` terminal rows; positive scrolls into history.
fn scroll_pixels(rows: i32) -> f32 {
    rows as f32 * graffitty_scene_core::scroll::PIXELS_PER_ROW as f32
}

/// The middle of what shows of canvas `rect` within `visible`
/// (`[left, top, right, bottom]`, window pixels) under the sheet projection
/// `(scale, x, y)` of tab `area`.
fn visible_middle(
    rect: [f32; 4],
    area: [f32; 4],
    (scale, x, y): (f32, f32, f32),
    tab_bar: f32,
    visible: [f32; 4],
) -> Option<[f32; 2]> {
    // min/max would turn NaN coordinates into the viewport edges.
    if scale <= 0. || !rect.into_iter().chain(area).chain(visible).chain([scale, x, y, tab_bar]).all(f32::is_finite) {
        return None;
    }
    let left = (x + (rect[0] - area[0]) * scale).max(visible[0]);
    let top = (tab_bar + y + (rect[1] - area[1]) * scale).max(visible[1]);
    let right = (x + (rect[0] + rect[2] - area[0]) * scale).min(visible[2]);
    let bottom = (tab_bar + y + (rect[1] + rect[3] - area[1]) * scale).min(visible[3]);
    (left < right && top < bottom).then_some([(left + right) * 0.5, (top + bottom) * 0.5])
}

/// `_select_central_pane`: the pane whose centre is nearest `point`.
fn nearest_pane<'a>(rects: impl IntoIterator<Item = (&'a String, &'a [f32; 4])>, point: [f32; 2]) -> Option<&'a str> {
    rects
        .into_iter()
        .map(|(key, r)| {
            let (dx, dy) = (r[0] + r[2] * 0.5 - point[0], r[1] + r[3] * 0.5 - point[1]);
            (key, dx * dx + dy * dy)
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(key, _)| key.as_str())
}

impl Desktop {
    /// Applies one hand action to the workspace (`apply_hand_actions`).
    pub(crate) fn hand_motion(&mut self, action: Hand, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            Hand::PanBegin => self.hand_motion.pan = [0., 0.],
            Hand::ZoomBegin => self.hand_motion.zoom = self.tab.zip(self.hand_zoom_scale(window)),
            _ if self.messages.dialog.is_some() || self.has_modal_mod_overlay() => {}
            Hand::Pan(fh) => {
                let height = self.hand_view_height(window);
                self.hand_pan([fh[0] * height * PAN_GAIN, fh[1] * height * PAN_GAIN], window, cx);
            }
            Hand::Zoom(ln_scale) => self.hand_zoom(ln_scale, window, cx),
            Hand::Fit => self.hand_command(Action::FitToPane, window, cx),
            Hand::FitAll => self.hand_command(Action::FitToAllPanes, window, cx),
            Hand::Font(direction) if direction != 0 => {
                let action = if direction > 0 { Action::IncreaseFontSize } else { Action::DecreaseFontSize };
                self.hand_command(action, window, cx);
            }
            Hand::Session(direction) if direction != 0 => {
                let result = self.step_session(direction.signum() as isize, cx);
                self.result(result, cx);
            }
            Hand::Scroll(distance) => self.hand_scroll(distance, window, cx),
            // Move, Commit, Drop, ResizeBegin, Resize and Monitor carry and
            // size panes; Font(0) and Session(0) do nothing.
            _ => {}
        }
    }

    /// `viewport_content_rect().size.y`: the workspace height between the
    /// chrome and the docks.
    fn hand_view_height(&self, window: &Window) -> f32 {
        let w = f32::from(window.viewport_size().width);
        let h = f32::from(window.viewport_size().height) - self.chrome_height();
        let [_, _, top, bottom] = self.docks.insets(w, h);
        (h - top - bottom).max(1.)
    }

    /// The middle of the visible workspace in window coordinates, where
    /// zooms centre so the workspace never slides sideways.
    fn hand_view_point(&self, window: &Window) -> Point<Pixels> {
        let [x, y] = self.view_centre(window);
        point(px(x), px(y + self.tab_bar_height()))
    }

    /// Whether the workspace takes a hand pan or zoom now, as
    /// `transform_workspace_from` decides. A refused step stays pending, so
    /// the next accepted one still lands where the hand is.
    fn hand_moves_workspace(&self, window: &Window) -> bool {
        self.tab.is_some()
            && self.geometry.is_none()
            && self.graph.drag.is_none()
            && !self.palette.open
            && !self.sidebar
            && self.on_shown_canvas(self.hand_view_point(window), window)
    }

    /// `_hand_pan`: the workspace follows the fingertip, `offset` view pixels
    /// from where it took hold, through the Main View detent without
    /// snapping; the pane nearest the middle is selected.
    fn hand_pan(&mut self, offset: [f32; 2], window: &mut Window, cx: &mut Context<Self>) {
        let Some(step) = self.hand_motion.pan_step(offset) else { return };
        if !self.hand_moves_workspace(window) {
            return;
        }
        self.pan_by(point(px(step[0]), px(step[1])), window);
        self.hand_motion.panned(offset);
        self.select_central_pane(window, cx);
        cx.notify();
    }

    /// The view scale a zoom step builds on: the pose held behind the Main
    /// View detent while it holds one, otherwise the view's own.
    fn hand_zoom_scale(&mut self, window: &Window) -> Option<f32> {
        let area = self.tab_area(self.tab?)?;
        let held = self.magnet.begin(std::time::Instant::now()).map(|(_, zoom)| zoom);
        Some(held.unwrap_or_else(|| self.base_projection(window, area).0))
    }

    /// `zoom`: the scale against the begin, about the middle of the view.
    fn hand_zoom(&mut self, ln_scale: f32, window: &mut Window, cx: &mut Context<Self>) {
        if !ln_scale.is_finite() || !self.hand_moves_workspace(window) {
            return;
        }
        let Some((tab, scale)) = self.tab.zip(self.hand_zoom_scale(window)) else { return };
        let base = self.hand_motion.zoom_base(tab, ln_scale, scale);
        let Some(factor) = zoom_factor(base, ln_scale, scale) else { return };
        // Direct gestures take over from a wheel zoom still easing out.
        self.wheel.cancel();
        let at = self.hand_view_point(window);
        self.zoom_workspace(factor, at, window, cx);
    }

    /// Fit, fit all and text size run as their menu commands do.
    fn hand_command(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let result = self.perform(action, cx);
        self.result(result, cx);
        cx.notify();
        Self::request_redraw(window);
    }

    /// `_hand_scroll` (`scroll_terminal_rows`): positive distances scroll the
    /// focused terminal into its history, as a precise wheel over its visible
    /// middle. The terminal's wheel handling then serves copy mode, mouse
    /// tracking, alternate scroll, mouse bindings and the local scrollback.
    fn hand_scroll(&mut self, distance: f32, window: &mut Window, cx: &mut Context<Self>) {
        let rows = self.hand_motion.scroll_step(distance);
        if rows == 0 {
            return;
        }
        let Some(position) = self.hand_scroll_point(window) else { return };
        let event = ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(0.), px(scroll_pixels(rows)))),
            modifiers: Modifiers::default(),
            touch_phase: TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        };
        window.defer(cx, move |window, cx| {
            let _ = window.dispatch_event(PlatformInput::Scroll(event), cx);
        });
    }

    /// The window point over the middle of the focused terminal's visible
    /// part, through the Flat 3D wall; `None` when it shows nowhere.
    fn hand_scroll_point(&self, window: &Window) -> Option<Point<Pixels>> {
        let id = self.pane.filter(|id| *id < pane_id::CHROMIUM_BASE)?;
        let area = self.tab_area(self.tab?)?;
        let key = pane_id::address(id);
        let rect = self.displayed_pane_rect(&key, *self.pane_rects.get(&key)?, area);
        let view = window.viewport_size();
        let (w, h) = (f32::from(view.width), f32::from(view.height));
        let [left, right, top, bottom] = self.docks.insets(w, h - self.chrome_height());
        let tab_bar = self.tab_bar_height();
        let visible = [left, tab_bar + top, w - right, h - bottom - self.key_strip_reserve()];
        let [x, y] = visible_middle(rect, area, self.sheet_projection(window, area), tab_bar, visible)?;
        Some(self.project_wall_bounds(Bounds::new(point(px(x), px(y)), size(px(0.), px(0.)))).origin)
    }

    /// `_select_central_pane`: panning by hand keeps the pane nearest the
    /// middle of the view selected.
    fn select_central_pane(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(area) = self.tab.and_then(|tab| self.tab_area(tab)) else { return };
        let (scale, ox, oy) = self.sheet_projection(window, area);
        if scale <= 0. {
            return;
        }
        let [x, y] = self.view_centre(window);
        let middle = [area[0] + (x - ox) / scale, area[1] + (y - oy) / scale];
        let Some(id) = nearest_pane(&self.pane_rects, middle).and_then(pane_id::parse) else { return };
        if self.pane != Some(id) {
            self.click_pane(id, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Motion, SCROLL_ROWS, ZOOM_LIMIT, nearest_pane, scroll_pixels, visible_middle, zoom_factor};
    use std::collections::BTreeMap;

    #[test]
    fn a_pan_lands_where_the_hand_is_whatever_path_it_took() {
        let mut motion = Motion::default();
        let mut shown = [0., 0.];
        for offset in [[10., 0.], [25., -5.], [40., 12.], [0., 0.]] {
            if let Some(step) = motion.pan_step(offset) {
                shown = [shown[0] + step[0], shown[1] + step[1]];
                motion.panned(offset);
            }
            assert_eq!(shown, offset);
        }
        // An unchanged or broken offset moves nothing.
        assert_eq!(motion.pan_step([0., 0.]), None);
        assert_eq!(motion.pan_step([f32::NAN, 0.]), None);
        // A refused step stays pending: the next one catches up.
        assert_eq!(motion.pan_step([30., 0.]), Some([30., 0.]));
        assert_eq!(motion.pan_step([50., 0.]), Some([50., 0.]));
    }

    #[test]
    fn a_zoom_is_its_scale_against_the_begin_within_the_limit() {
        let mut scale = 0.5_f32;
        for ln in [0.2, 0.5, -0.1, 0.] {
            scale *= zoom_factor(0.5, ln, scale).unwrap_or(1.);
            assert!(((scale / 0.5).ln() - ln).abs() < 1e-5, "{ln}: {scale}");
        }
        // Past e^±3 the hands change nothing more.
        let factor = zoom_factor(0.5, 5., scale).unwrap();
        assert!((factor.ln() - ZOOM_LIMIT).abs() < 1e-5);
        scale *= factor;
        assert_eq!(zoom_factor(0.5, 9., scale), None);
        assert_eq!(zoom_factor(0.5, f32::INFINITY, scale), None);
        assert_eq!(zoom_factor(0.5, 0.1, 0.), None);
    }

    #[test]
    fn a_zoom_the_view_held_back_still_lands_where_the_hands_are() {
        // The detent snapped the view to 1.0 while the hands asked for 1.05;
        // the next step reaches the hands' 1.2, not 1.2 × 1.0 / 1.05.
        let factor = zoom_factor(1., 1.2_f32.ln(), 1.).unwrap();
        assert!((factor - 1.2).abs() < 1e-5, "{factor}");
        // The zoom limit cut a step at 6.0: coming back lands on the begin.
        assert!((zoom_factor(4., 0., 6.).unwrap() * 6. - 4.).abs() < 1e-4);
    }

    #[test]
    fn a_zoom_keeps_the_scale_it_began_at_on_its_tab() {
        let mut motion = Motion { zoom: Some((1, 0.8)), ..Default::default() };
        assert_eq!(motion.zoom_base(1, 0.4, 3.), 0.8);
        // Another tab, or no view at the begin: the view now at this value.
        let base = motion.zoom_base(2, 2_f32.ln(), 3.);
        assert!((base - 1.5).abs() < 1e-5, "{base}");
        assert_eq!(motion.zoom, Some((2, base)));
        assert_eq!(zoom_factor(base, 2_f32.ln(), 3.), None, "no jump where it took over");
    }

    #[test]
    fn scrolling_keeps_the_fraction_and_follows_the_hand_both_ways() {
        let mut motion = Motion::default();
        let step = 0.3 / SCROLL_ROWS;
        assert_eq!([motion.scroll_step(step), motion.scroll_step(step), motion.scroll_step(step)], [0, 0, 0]);
        assert_eq!(motion.scroll_step(step), 1, "the fourth small step passes a row");
        // 0.2 kept + 2.5 = 2 rows, 0.7 kept; 0.7 - 3 = -2 rows, -0.3 kept.
        assert_eq!(motion.scroll_step(2.5 / SCROLL_ROWS), 2);
        assert_eq!(motion.scroll_step(-3. / SCROLL_ROWS), -2, "the hand back scrolls back");
        assert_eq!(motion.scroll_step(f32::NAN), 0);
    }

    #[test]
    fn a_scroll_is_a_wheel_over_what_shows_of_the_terminal() {
        assert_eq!(scroll_pixels(2), 2. * graffitty_scene_core::scroll::PIXELS_PER_ROW as f32);
        assert!(scroll_pixels(-1) < 0., "negative distances scroll back toward the prompt");
        let area = [100., 50., 1000., 800.];
        // At scale 2 from (10, 20) under a 30 px tab bar, the pane shows at
        // x 210..410, y 150..350.
        let projection = (2., 10., 20.);
        let open = [0., 30., 1200., 900.];
        assert_eq!(visible_middle([200., 100., 100., 100.], area, projection, 30., open), Some([310., 250.]));
        // A dock covering x < 300 leaves 300..410 showing.
        assert_eq!(visible_middle([200., 100., 100., 100.], area, projection, 30., [300., 30., 1200., 900.]), Some([355., 250.]));
        // Scrolled out of view: nowhere to scroll.
        assert_eq!(visible_middle([200., 100., 100., 100.], area, projection, 30., [500., 30., 1200., 900.]), None);
        assert_eq!(visible_middle([200., 100., 100., 100.], area, (f32::NAN, 0., 0.), 30., open), None);
    }

    #[test]
    fn the_pane_nearest_the_middle_is_selected() {
        let rects: BTreeMap<String, [f32; 4]> = [
            ("t1".to_owned(), [0., 0., 100., 100.]),
            ("t2".to_owned(), [120., 0., 100., 100.]),
            ("c3".to_owned(), [0., 120., 220., 80.]),
        ]
        .into();
        assert_eq!(nearest_pane(&rects, [60., 40.]), Some("t1"));
        assert_eq!(nearest_pane(&rects, [175., 60.]), Some("t2"));
        assert_eq!(nearest_pane(&rects, [110., 170.]), Some("c3"));
        assert_eq!(nearest_pane(&BTreeMap::new(), [0., 0.]), None);
    }
}
