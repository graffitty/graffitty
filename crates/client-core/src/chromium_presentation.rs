//! Chromium presentation mode policy.
//!
//! Presentation mode hides the pane title, browser tabs, and address/navigation
//! toolbar inside the same pane, independently of "Expand to Main View" and OS
//! fullscreen. Both frontends feed pointer, touch, Escape key, focus-loss, and
//! timer events into [`PresentationState`] so timing and geometry rules stay
//! identical everywhere.

/// Verified Chromium hold-Escape exit duration (`exclusive_access_manager.cc`).
pub const ESC_HOLD_MS: u64 = 1500;
/// Match Chromium's delay before showing the exit affordance.
const ESC_HINT_MS: u64 = 500;
/// Desktop pointer dwell time in the top-center zone before revealing the exit pill.
pub const DESKTOP_DWELL_MS: u64 = 500;
/// Duration the exit pill stays visible after being revealed before auto-hiding.
pub const PILL_AUTO_HIDE_MS: u64 = 3000;

/// Maximum width of the desktop top-center dwell zone in logical pane points.
pub const DESKTOP_DWELL_WIDTH: f32 = 220.0;
/// Most pixels an automatic stream may cost: 4% over 2560×1440, so a
/// 1280:1600 pane with its chrome removed still gets the 2160 tier.
const STREAM_PIXEL_BUDGET: f32 = 3_840_000.;

/// Stream height for a page of `extent` points drawn `physical_height` device
/// pixels tall, camera zoom included. Detail follows the zoom one to one, up
/// to 2160 lines if that tier fits the pixel budget and 1440 otherwise.
///
/// The caller rounds up to a tier, so the budget is checked at the full tier.
/// This never changes the page's CSS size.
pub fn stream_demand([width, height]: [f32; 2], physical_height: f32) -> f32 {
    let fits = height > 0. && 2160. * 2160. * width / height <= STREAM_PIXEL_BUDGET;
    physical_height.min(if fits { 2160. } else { 1440. })
}

/// A page picture this much larger than its stream asks for the visible part.
const PART_GAIN: f32 = 1.15;
/// Ask only while this little of the page is visible, margin included.
const PART_AREA: f32 = 0.7;
/// Room around the visible part, so a small move stays inside it.
const PART_MARGIN: f32 = 0.125;
/// Ask again once this much more is drawn than is visible.
const PART_EXCESS: f32 = 2.2;

/// The part of a zoomed page to stream sharply: left, top, width and height as
/// fractions of the page, and the device pixels its height covers on screen.
pub type PagePart = [f32; 5];

/// Keeps the requested part steady while the view moves within it.
#[derive(Clone, Copy, Debug, Default)]
pub struct VisiblePart(Option<PagePart>);

impl VisiblePart {
    /// `page` and `view` are left, top, width and height in device pixels;
    /// `stream_height` is what the whole page streams at.
    pub fn step(&mut self, page: [f32; 4], view: [f32; 4], stream_height: f32) -> Option<PagePart> {
        self.0 = self.next(page, view, stream_height);
        self.0
    }

    fn next(&self, page: [f32; 4], view: [f32; 4], stream_height: f32) -> Option<PagePart> {
        if page[2] <= 0. || page[3] <= 0. || page[3] <= stream_height * PART_GAIN { return None; }
        // Start and end of the visible part along one axis, `margin` included.
        let span = |axis: usize, margin: f32| {
            let start = (view[axis] - page[axis]) / page[axis + 2];
            let length = view[axis + 2] / page[axis + 2];
            let (start, end) = (start.max(0.), (start + length).min(1.));
            let room = (end - start) * margin;
            ((start - room).max(0.), (end + room).min(1.))
        };
        let (x, y) = (span(0, 0.), span(1, 0.));
        if x.1 <= x.0 || y.1 <= y.0 { return None; }
        let (wide_x, wide_y) = (span(0, PART_MARGIN), span(1, PART_MARGIN));
        let area = |x: (f32, f32), y: (f32, f32)| (x.1 - x.0) * (y.1 - y.0);
        if area(wide_x, wide_y) > PART_AREA { return None; }
        let near = 1e-4;
        if let Some(part @ [left, top, width, height, lines]) = self.0
            && left <= x.0 + near && top <= y.0 + near && left + width >= x.1 - near && top + height >= y.1 - near
            && width * height <= area(x, y) * PART_EXCESS
            && (0.8..1.25).contains(&(height * page[3] / lines))
        {
            return Some(part);
        }
        let (width, height) = (wide_x.1 - wide_x.0, wide_y.1 - wide_y.0);
        Some([wide_x.0, wide_y.0, width, height, (height * page[3]).ceil()])
    }
}

/// Per-pane layout zoom. Keep desktop breakpoints until the user chooses
/// Fit to Pane or zooms in. Display density affects the stream separately.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PageScale {
    pub fit: bool,
    step: i8,
}

impl PageScale {
    const LEVELS: [u16; 15] = [25, 33, 50, 67, 75, 80, 90, 100, 110, 125, 150, 175, 200, 250, 300];

    pub fn percent(self) -> u16 {
        Self::LEVELS[(self.step + 7) as usize]
    }

    pub fn adjusted(self, direction: i8) -> Self {
        let step = if direction == 0 { 0 } else { (self.step + direction.signum()).clamp(-7, 7) };
        Self { step, ..self }
    }

    pub fn page_size(self, [width, height]: [f32; 2]) -> [u32; 2] {
        let baseline = if self.fit { 1. } else { (1280. / width.max(1.)).max(1.) };
        let scale = (baseline * 100. / f32::from(self.percent())).min(4096. / width.max(height).max(1.));
        [width, height].map(|n| ((n * scale).round() as u32).clamp(64, 4096))
    }
}

/// Height of the desktop top-center dwell zone from the pane's top edge in logical points.
pub const DESKTOP_DWELL_HEIGHT: f32 = 28.0;

/// Distance from the top edge of the pane where a downward touch drag can begin.
pub const TOUCH_TOP_BAND: f32 = 56.0;
/// Downward touch drag distance required to reveal the exit pill.
pub const TOUCH_REVEAL_DRAG_DISTANCE: f32 = 28.0;
/// Minimum vertical-to-horizontal ratio so sideways swipes do not reveal the pill.
pub const TOUCH_VERTICAL_RATIO: f32 = 1.2;

/// Chrome-style four-corner fullscreen icon SVG (24x24, white stroke).
pub const FULLSCREEN_ICON_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><g fill="none" stroke="white" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M4 9V5a1 1 0 0 1 1-1h4"/><path d="M15 4h4a1 1 0 0 1 1 1v4"/><path d="M20 15v4a1 1 0 0 1-1 1h-4"/><path d="M9 20H5a1 1 0 0 1-1-1v-4"/></g></svg>"#;

/// Four-corner exit-fullscreen icon SVG (24x24, white stroke) for the exit pill.
pub const EXIT_FULLSCREEN_ICON_SVG: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><g fill="none" stroke="white" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M9 4v4a1 1 0 0 1-1 1H4"/><path d="M20 9h-4a1 1 0 0 1-1-1V4"/><path d="M15 20v-4a1 1 0 0 1 1-1h4"/><path d="M4 15h4a1 1 0 0 1 1 1v4"/></g></svg>"#;

/// Effective `(header_height, browser_chrome_height)` for a Chromium pane.
///
/// Presentation mode removes both so the page occupies the full pane height.
pub const fn effective_chrome_heights(
    presenting: bool,
    header_height: f32,
    browser_chrome_height: f32,
) -> (f32, f32) {
    if presenting {
        (0.0, 0.0)
    } else {
        (header_height, browser_chrome_height)
    }
}

/// Effective horizontal page inset inside a Chromium pane.
pub const fn effective_page_inset(presenting: bool, normal_inset: f32) -> f32 {
    if presenting { 0.0 } else { normal_inset }
}

/// Height of the desktop top-center dwell zone, clamped on small panes.
pub fn desktop_dwell_height(height: f32) -> f32 {
    DESKTOP_DWELL_HEIGHT
        .min(height * 0.25)
        .max(16.0_f32.min(height))
}

/// Whether `local` (in pane-local points) sits inside the top-center desktop
/// dwell zone for a pane of `pane_size`.
pub fn in_desktop_dwell_zone(local: [f32; 2], pane_size: [f32; 2]) -> bool {
    if !local[0].is_finite()
        || !local[1].is_finite()
        || !pane_size[0].is_finite()
        || !pane_size[1].is_finite()
        || pane_size[0] <= 0.0
        || pane_size[1] <= 0.0
    {
        return false;
    }
    let zone_w = DESKTOP_DWELL_WIDTH.min(pane_size[0]);
    let zone_h = desktop_dwell_height(pane_size[1]);
    let left = (pane_size[0] - zone_w) * 0.5;
    let right = left + zone_w;
    local[0] >= left && local[0] <= right && local[1] >= 0.0 && local[1] <= zone_h
}

/// Height reserved for the exit gesture, including on small panes.
pub fn touch_top_height(height: f32) -> f32 {
    TOUCH_TOP_BAND.min(height * 0.35).max(16.0_f32.min(height))
}

/// Height reserved at the top of a presenting pane for the exit gesture.
pub fn reserved_top_height(height: f32, touch: bool) -> f32 {
    if touch {
        touch_top_height(height)
    } else {
        desktop_dwell_height(height)
    }
}

/// Whether a touch contact starting at `local` sits inside the pane's top edge
/// band where a downward drag can reveal the exit pill.
pub fn in_touch_top_band(local: [f32; 2], pane_size: [f32; 2]) -> bool {
    if !local[0].is_finite()
        || !local[1].is_finite()
        || !pane_size[0].is_finite()
        || !pane_size[1].is_finite()
        || pane_size[0] <= 0.0
        || pane_size[1] <= 0.0
    {
        return false;
    }
    let band_h = touch_top_height(pane_size[1]);
    local[0] >= 0.0 && local[0] <= pane_size[0] && local[1] >= 0.0 && local[1] <= band_h
}

/// Whether dragging from `start` to `current` qualifies as a downward reveal
/// gesture for the exit pill.
pub fn is_downward_reveal_drag(start: [f32; 2], current: [f32; 2]) -> bool {
    if !start[0].is_finite()
        || !start[1].is_finite()
        || !current[0].is_finite()
        || !current[1].is_finite()
    {
        return false;
    }
    let dx = (current[0] - start[0]).abs();
    let dy = current[1] - start[1];
    dy >= TOUCH_REVEAL_DRAG_DISTANCE && dy >= dx * TOUCH_VERTICAL_RATIO
}

/// Outcome of an event or timer tick on [`PresentationState`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Transition {
    /// Presentation mode changed (entered or exited).
    pub presentation_changed: bool,
    /// Exit pill visibility changed (shown or hidden).
    pub pill_changed: bool,
    /// Presentation mode was just exited.
    pub exited: bool,
    /// Touch downward drag just revealed the exit pill.
    pub touch_revealed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct TouchReveal {
    id: i32,
    start: [f32; 2],
    triggered: bool,
    pull: f32,
}

/// Per-pane presentation state machine.
#[derive(Clone, Debug, PartialEq)]
pub struct PresentationState {
    active: bool,
    pill_visible: bool,
    // Last rendered position and the start of the current ease-out.
    pill_motion: (f32, f32, u64),
    pill_hide_at: Option<u64>,
    dwell_started_at: Option<u64>,
    dwell_armed: bool,
    esc_hold_started_at: Option<u64>,
    touch_reveal: Option<TouchReveal>,
}

impl Default for PresentationState {
    fn default() -> Self {
        Self::new()
    }
}

impl PresentationState {
    pub fn new() -> Self {
        Self {
            active: false,
            pill_visible: false,
            pill_motion: (0., 0., 0),
            pill_hide_at: None,
            dwell_started_at: None,
            dwell_armed: true,
            esc_hold_started_at: None,
            touch_reveal: None,
        }
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn is_pill_visible(&self) -> bool {
        self.active && self.pill_visible
    }

    pub fn is_esc_held(&self) -> bool {
        self.active && self.esc_hold_started_at.is_some()
    }

    /// Enters presentation mode with the exit pill hidden by default.
    pub fn enter(&mut self) -> Transition {
        if self.active {
            return Transition::default();
        }
        self.active = true;
        self.pill_motion = (0., 0., 0);
        self.pill_visible = false;
        self.pill_hide_at = None;
        self.dwell_started_at = None;
        self.dwell_armed = true;
        self.esc_hold_started_at = None;
        self.touch_reveal = None;
        Transition {
            presentation_changed: true,
            ..Default::default()
        }
    }

    /// Exits presentation mode and clears all timers and gesture tracking.
    pub fn exit(&mut self) -> Transition {
        if !self.active {
            return Transition::default();
        }
        let had_pill = self.pill_visible;
        *self = Self::new();
        Transition {
            presentation_changed: true,
            pill_changed: had_pill,
            exited: true,
            touch_revealed: false,
        }
    }

    /// Toggles presentation mode on or off.
    pub fn toggle(&mut self) -> Transition {
        if self.active {
            self.exit()
        } else {
            self.enter()
        }
    }

    /// Desktop pointer motion inside the presenting pane (or `None` when left).
    pub fn pointer_moved(
        &mut self,
        local: Option<[f32; 2]>,
        pane_size: [f32; 2],
        now_ms: u64,
    ) -> Transition {
        if !self.active {
            return Transition::default();
        }
        let in_zone = local.is_some_and(|p| in_desktop_dwell_zone(p, pane_size));
        if !in_zone {
            self.dwell_started_at = None;
            self.dwell_armed = true;
        } else if !self.pill_visible && self.dwell_armed && self.dwell_started_at.is_none() {
            self.dwell_started_at = Some(now_ms);
        }
        self.tick(now_ms)
    }

    /// Desktop pointer left the presenting pane.
    pub fn pointer_left(&mut self, now_ms: u64) -> Transition {
        self.pointer_moved(None, [0.0, 0.0], now_ms)
    }

    /// Records a touch contact start inside the presenting pane.
    ///
    /// Returns `true` when the contact starts inside the top band and is being
    /// watched for a downward reveal drag. A second simultaneous finger cancels
    /// tracking so pinch zoom stays unobstructed.
    pub fn touch_down(&mut self, touch_id: i32, local: [f32; 2], pane_size: [f32; 2]) -> bool {
        if !self.active {
            return false;
        }
        if self.touch_reveal.is_some() {
            self.touch_reveal = None;
            return false;
        }
        if in_touch_top_band(local, pane_size) {
            self.touch_reveal = Some(TouchReveal {
                id: touch_id,
                start: local,
                triggered: false,
                pull: 0.,
            });
            true
        } else {
            false
        }
    }

    /// Advances an active top-edge touch drag.
    pub fn touch_move(&mut self, touch_id: i32, local: [f32; 2], now_ms: u64) -> Transition {
        if !self.active {
            return Transition::default();
        }
        let mut cancel = false;
        let mut reveal = false;
        if let Some(gesture) = self.touch_reveal.as_mut()
            && gesture.id == touch_id
        {
            let dy = local[1] - gesture.start[1];
            let dx = (local[0] - gesture.start[0]).abs();
            gesture.pull = if gesture.triggered || dy >= dx * TOUCH_VERTICAL_RATIO {
                (dy / 54.).clamp(0., 1.)
            } else { 0. };
            if gesture.triggered {
                self.pill_hide_at = Some(now_ms.saturating_add(PILL_AUTO_HIDE_MS));
                return Transition::default();
            }
            if is_downward_reveal_drag(gesture.start, local) {
                gesture.triggered = true;
                reveal = true;
            } else {
                if (dx > TOUCH_REVEAL_DRAG_DISTANCE && dy < TOUCH_REVEAL_DRAG_DISTANCE * 0.5)
                    || dy < -(TOUCH_REVEAL_DRAG_DISTANCE * 0.5)
                {
                    cancel = true;
                }
            }
        }
        if cancel {
            self.touch_reveal = None;
        }
        if reveal {
            let was_visible = self.pill_visible;
            self.pill_visible = true;
            self.pill_hide_at = Some(now_ms.saturating_add(PILL_AUTO_HIDE_MS));
            self.dwell_started_at = None;
            self.dwell_armed = false;
            return Transition {
                presentation_changed: false,
                pill_changed: !was_visible,
                exited: false,
                touch_revealed: true,
            };
        }
        self.tick(now_ms)
    }

    /// Return slide progress and whether another animation frame is needed.
    /// Track the finger directly, then ease from the release position.
    pub fn pill_frame(&mut self, now_ms: u64) -> (f32, bool) {
        if !self.active { return (0., false); }
        if let Some(g) = self.touch_reveal.filter(|g| g.triggered || !self.pill_visible) {
            self.pill_motion = (g.pull, g.pull, now_ms);
            return (g.pull, false);
        }
        let target = if self.pill_visible { 1. } else { 0. };
        let (from, previous_target, start) = self.pill_motion;
        let t = (now_ms.saturating_sub(start) as f32 / 190.).min(1.);
        let current = previous_target + (from - previous_target) * (1. - t).powi(3);
        if target != previous_target {
            self.pill_motion = (current, target, now_ms);
        }
        (current, current != target)
    }

    /// Ends touch tracking when a contact lifts or is canceled (`None` cancels any).
    pub fn touch_up_or_cancel(&mut self, touch_id: Option<i32>) {
        if touch_id.is_none() || self.touch_reveal.is_some_and(|g| Some(g.id) == touch_id) {
            self.touch_reveal = None;
        }
    }

    pub fn is_touch_tracking(&self, touch_id: i32) -> bool {
        self.touch_reveal.is_some_and(|g| g.id == touch_id)
    }

    pub fn is_touch_consumed(&self, touch_id: i32) -> bool {
        self.touch_reveal
            .is_some_and(|g| g.id == touch_id && g.triggered)
    }

    /// Handles an Escape press or auto-repeat while the presenting pane owns focus.
    ///
    /// Follows Chromium's `exclusive_access_manager.cc`:
    /// - Initial bare Escape press starts the 1500 ms timer.
    /// - Key repeats never restart the timer.
    /// - Orphaned repeats without an initial press do not start the timer.
    /// - Modified Escape cancels any pending hold.
    pub fn escape_down(&mut self, is_repeat: bool, has_modifiers: bool, now_ms: u64) -> Transition {
        if !self.active {
            return Transition::default();
        }
        if has_modifiers {
            self.esc_hold_started_at = None;
            return self.tick(now_ms);
        }
        if self.esc_hold_started_at.is_none() && !is_repeat {
            self.esc_hold_started_at = Some(now_ms);
        }
        self.tick(now_ms)
    }

    /// Cancels the Escape hold timer on release (short Escape works normally).
    pub fn escape_up(&mut self) {
        self.esc_hold_started_at = None;
    }

    /// Cancels Escape hold, dwell hover, and touch tracking on focus loss.
    pub fn focus_lost(&mut self) {
        self.esc_hold_started_at = None;
        self.dwell_started_at = None;
        self.dwell_armed = true;
        self.touch_reveal = None;
    }

    /// Advances active timers to `now_ms`.
    pub fn tick(&mut self, now_ms: u64) -> Transition {
        if !self.active {
            return Transition::default();
        }
        if let Some(started) = self.esc_hold_started_at
            && now_ms.saturating_sub(started) >= ESC_HOLD_MS
        {
            return self.exit();
        }
        let mut out = Transition::default();
        let elapsed =
            |start: Option<u64>, delay| start.is_some_and(|t| now_ms.saturating_sub(t) >= delay);
        if !self.pill_visible
            && (elapsed(self.dwell_started_at, DESKTOP_DWELL_MS)
                || elapsed(self.esc_hold_started_at, ESC_HINT_MS))
        {
            self.pill_visible = true;
            self.pill_hide_at = Some(now_ms.saturating_add(PILL_AUTO_HIDE_MS));
            self.dwell_started_at = None;
            self.dwell_armed = false;
            out.pill_changed = true;
        }
        if self.pill_visible
            && let Some(hide_at) = self.pill_hide_at
            && now_ms >= hide_at
        {
            self.pill_visible = false;
            self.pill_hide_at = None;
            out.pill_changed = true;
        }
        out
    }

    /// Earliest monotonic millisecond deadline requiring a timer wakeup, if any.
    pub fn next_deadline_ms(&self) -> Option<u64> {
        if !self.active {
            return None;
        }
        let esc = self.esc_hold_started_at.map(|s| {
            s.saturating_add(if self.pill_visible {
                ESC_HOLD_MS
            } else {
                ESC_HINT_MS
            })
        });
        let dwell = if !self.pill_visible {
            self.dwell_started_at
                .map(|s| s.saturating_add(DESKTOP_DWELL_MS))
        } else {
            None
        };
        let hide = if self.pill_visible {
            self.pill_hide_at
        } else {
            None
        };
        [esc, dwell, hide].into_iter().flatten().min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_zoomed_page_streams_the_visible_part_with_room_to_move() {
        let view = [0., 0., 1600., 1000.];
        let mut part = VisiblePart::default();
        assert_eq!(part.step([0., 0., 1600., 1000.], view, 1440.), None, "The whole page is sharp enough");
        assert_eq!(part.step([-100., -100., 1900., 1200.], view, 720.), None, "Nearly all of it is visible");
        // Four times the window, centred.
        let first = part.step([-2400., -1500., 6400., 4000.], view, 1440.).unwrap();
        let near = |a: f32, b: f32| (a - b).abs() < 1e-3;
        assert!(near(first[0], 0.34375) && near(first[1], 0.34375) && near(first[2], 0.3125) && near(first[3], 0.3125));
        assert_eq!(first[4], 1250.);
        assert_eq!(part.step([-2250., -1420., 6400., 4000.], view, 1440.), Some(first), "Small moves keep the part");
        let moved = part.step([-3200., -1500., 6400., 4000.], view, 1440.).unwrap();
        assert!(moved[0] > first[0] && moved[0] <= 0.5 && moved[0] + moved[2] >= 0.75);
        let edge = part.step([-4800., -3000., 6400., 4000.], view, 1440.).unwrap();
        assert!(near(edge[0] + edge[2], 1.) && near(edge[1] + edge[3], 1.) && edge[0] <= 0.75);
        let closer = part.step([-11200., -7000., 12800., 8000.], view, 1440.).unwrap();
        assert!(closer[2] < edge[2], "Zooming in narrows the part");
        assert_eq!(part.step([2000., 0., 6400., 4000.], view, 1440.), None, "Off screen");
    }

    #[test]
    fn stream_detail_follows_camera_zoom_within_the_pixel_budget() {
        // Portrait and floating 1280:1600 panes, the last one less its chrome.
        for extent in [[282., 542.], [800., 1200.], [640., 800.], [1280., 1600.], [1276., 1562.]] {
            for (zoom, demand) in [(0.25, 400.), (0.5, 800.), (1., 1600.), (1.3, 2080.), (4., 2160.)] {
                assert_eq!(stream_demand(extent, 1600. * zoom), demand, "{extent:?} at {zoom}");
            }
        }
        // 2160 lines would cost too many pixels on wider pages.
        for extent in [[900., 1000.], [1000., 1000.], [900., 650.], [1920., 1080.]] {
            assert_eq!(stream_demand(extent, 800.), 800.);
            assert_eq!(stream_demand(extent, 2400.), 1440.);
        }
        assert_eq!(stream_demand([0., 0.], 0.), 0.);
    }

    #[test]
    fn zoom_steps_reset_and_preserve_layout_mode() {
        for fit in [false, true] {
            let base = PageScale { fit, ..Default::default() };
            let extent = [640., 360.];
            assert_eq!(base.percent(), 100);
            assert_eq!(base.adjusted(1).adjusted(1).page_size(extent),
                if fit { [512, 288] } else { [1024, 576] });
            for dir in [-1, 1] {
                let limit = (0..20).fold(base, |z, _| z.adjusted(dir));
                assert_eq!(limit.percent(), if dir < 0 { 25 } else { 300 });
                assert_eq!(limit.adjusted(0), base);
            }
        }
    }

    #[test]
    fn fit_reflows_without_shrinking_text() {
        let fit = PageScale { fit: true, ..Default::default() };
        assert_eq!(fit.page_size([324., 901.]), [324, 901]);
        assert_eq!(fit.page_size([533.4, 816.]), [533, 816]);
        assert_eq!(fit.page_size([900., 650.]), [900, 650]);
        assert_eq!(fit.page_size([2000., 1000.]), [2000, 1000]);
        assert_eq!(fit.page_size([5000., 2500.]), [4096, 2048]);
    }

    #[test]
    fn panes_default_to_desktop_layout() {
        let fit = PageScale { fit: true, ..Default::default() };
        assert_eq!(fit.page_size([640., 360.]), [640, 360]);
        assert_eq!(PageScale::default().page_size([640., 360.]), [1280, 720]);
        assert_eq!(PageScale::default().page_size([360., 800.]), [1280, 2844]);
        assert_eq!(PageScale::default().page_size([100., 3000.]), [137, 4096]);
        assert_eq!(PageScale::default().page_size([2000., 1000.]), [2000, 1000]);
    }


    #[test]
    fn enters_with_hidden_pill_and_removes_chrome_heights() {
        let mut state = PresentationState::new();
        assert!(!state.is_active());
        assert!(!state.is_pill_visible());
        assert_eq!(effective_chrome_heights(false, 30.0, 84.0), (30.0, 84.0));
        assert_eq!(effective_page_inset(false, 0.5), 0.5);

        let tr = state.enter();
        assert!(tr.presentation_changed);
        assert!(!tr.pill_changed);
        assert!(!tr.exited);
        assert!(state.is_active());
        assert!(
            !state.is_pill_visible(),
            "exit pill stays hidden by default"
        );
        assert_eq!(state.next_deadline_ms(), None);
        assert_eq!(effective_chrome_heights(true, 30.0, 84.0), (0.0, 0.0));
        assert_eq!(effective_page_inset(true, 0.5), 0.0);

        let exited = state.toggle();
        assert!(exited.presentation_changed);
        assert!(exited.exited);
        assert!(!state.is_active());
    }

    #[test]
    fn desktop_dwell_reveals_at_500ms_and_auto_hides_at_3000ms() {
        let mut state = PresentationState::new();
        state.enter();
        let pane = [1000.0, 700.0];

        // Outside top-center (far left) never starts dwell.
        state.pointer_moved(Some([10.0, 10.0]), pane, 100);
        assert_eq!(state.next_deadline_ms(), None);

        // Entering top-center arms the 500 ms dwell timer.
        let tr = state.pointer_moved(Some([500.0, 10.0]), pane, 1000);
        assert!(!tr.pill_changed);
        assert_eq!(state.next_deadline_ms(), Some(1500));

        // Still hidden at 499 ms.
        assert!(!state.tick(1499).pill_changed);
        assert!(!state.is_pill_visible());

        // Reveals at 500 ms and schedules 3000 ms auto-hide.
        let tr = state.tick(1500);
        assert!(tr.pill_changed);
        assert!(state.is_pill_visible());
        assert_eq!(state.next_deadline_ms(), Some(4500));

        // Still visible at 2999 ms after reveal.
        assert!(!state.tick(4499).pill_changed);
        assert!(state.is_pill_visible());

        // Auto-hides at 3000 ms after reveal.
        let tr = state.tick(4500);
        assert!(tr.pill_changed);
        assert!(!state.is_pill_visible());
        assert_eq!(state.next_deadline_ms(), None);

        // Parked pointer in top-center does not re-trigger until leaving and re-entering.
        state.pointer_moved(Some([500.0, 10.0]), pane, 4600);
        assert_eq!(state.next_deadline_ms(), None);
        state.pointer_moved(Some([500.0, 200.0]), pane, 4700);
        state.pointer_moved(Some([500.0, 10.0]), pane, 4800);
        assert_eq!(state.next_deadline_ms(), Some(5300));
    }

    #[test]
    fn desktop_dwell_cancels_when_pointer_leaves_zone() {
        let mut state = PresentationState::new();
        state.enter();
        let pane = [800.0, 600.0];
        state.pointer_moved(Some([400.0, 12.0]), pane, 100);
        assert_eq!(state.next_deadline_ms(), Some(600));
        state.pointer_moved(Some([400.0, 100.0]), pane, 350);
        assert_eq!(state.next_deadline_ms(), None);
        assert!(!state.tick(1000).pill_changed);
        assert!(!state.is_pill_visible());
    }

    #[test]
    fn expanded_top_band_still_requires_a_downward_pull() {
        let mut state = PresentationState::new();
        state.enter();
        let pane = [400., 800.];
        assert!(!state.touch_down(1, [200., 57.], pane));
        assert!(state.touch_down(2, [200., 56.], pane));
        assert!(!state.is_pill_visible());
        assert!(!state.touch_move(2, [200., 83.], 100).touch_revealed);
        assert!(state.touch_move(2, [200., 85.], 110).touch_revealed);
        assert!(state.is_pill_visible());
        assert!(!in_touch_top_band([200., 40.], [400., 100.]));
    }

    #[test]
    fn reserved_top_height_matches_desktop_and_touch_zones_on_large_and_small_panes() {
        assert_eq!(reserved_top_height(300.0, true), TOUCH_TOP_BAND);
        assert_eq!(reserved_top_height(300.0, false), DESKTOP_DWELL_HEIGHT);
        assert_eq!(reserved_top_height(100.0, true), 35.0);
        assert_eq!(reserved_top_height(80.0, false), 20.0);
        assert_eq!(reserved_top_height(20.0, true), 16.0);
        assert_eq!(reserved_top_height(20.0, false), 16.0);
        assert_eq!(reserved_top_height(10.0, true), 10.0);
        assert_eq!(reserved_top_height(10.0, false), 10.0);
        // Upper corners stay inside the touch top band for downward exit pulls.
        assert!(in_touch_top_band([0.0, 0.0], [400.0, 300.0]));
        assert!(in_touch_top_band([400.0, 56.0], [400.0, 300.0]));
    }

    #[test]
    fn touch_downward_drag_from_top_reveals_pill_and_auto_hides() {
        let mut state = PresentationState::new();
        state.enter();
        let pane = [400.0, 800.0];

        // Starting mid-pane never reveals the pill.
        assert!(!state.touch_down(1, [200.0, 120.0], pane));
        assert!(!state.touch_move(1, [200.0, 220.0], 100).touch_revealed);
        state.touch_up_or_cancel(Some(1));
        assert!(!state.is_pill_visible());

        // Short tap inside top band does not reveal.
        assert!(state.touch_down(2, [200.0, 12.0], pane));
        assert!(!state.touch_move(2, [200.0, 20.0], 200).touch_revealed);
        state.touch_up_or_cancel(Some(2));
        assert!(!state.is_pill_visible());

        // Horizontal swipe along top band cancels instead of revealing.
        assert!(state.touch_down(3, [100.0, 12.0], pane));
        assert!(!state.touch_move(3, [150.0, 18.0], 300).touch_revealed);
        assert!(!state.is_touch_tracking(3));
        state.touch_up_or_cancel(Some(3));

        // Second finger cancels single-finger top-edge tracking (pinch safety).
        assert!(state.touch_down(4, [200.0, 12.0], pane));
        assert!(!state.touch_down(5, [250.0, 200.0], pane));
        assert!(!state.is_touch_tracking(4));

        // Downward drag from top edge reveals pill and schedules 3000 ms auto-hide.
        assert!(state.touch_down(6, [180.0, 14.0], pane));
        let tr = state.touch_move(6, [185.0, 46.0], 1000);
        assert!(tr.touch_revealed);
        assert!(tr.pill_changed);
        assert!(state.is_pill_visible());
        assert!(state.is_touch_consumed(6));
        assert_eq!(state.next_deadline_ms(), Some(4000));
        state.touch_up_or_cancel(Some(6));

        assert!(!state.tick(3999).pill_changed);
        assert!(state.tick(4000).pill_changed);
        assert!(!state.is_pill_visible());
    }

    #[test]
    fn pill_tracks_drag_and_eases_on_release_and_timeout() {
        let mut state = PresentationState::new();
        state.enter();
        state.touch_down(1, [120., 1.], [240., 300.]);
        state.touch_move(1, [120., 14.], 10);
        let first = state.pill_frame(10).0;
        assert!(first > 0. && first < 0.5);
        assert!(state.touch_move(1, [120., 36.], 20).touch_revealed);
        assert!(state.pill_frame(20).0 > first);
        state.touch_move(1, [120., 44.], 30);
        let release = state.pill_frame(30).0;
        state.touch_up_or_cancel(Some(1));
        assert_eq!(state.pill_frame(31), (release, true));
        assert!(state.pill_frame(90).0 > release);
        assert_eq!(state.pill_frame(250), (1., false));
        state.tick(4000);
        assert_eq!(state.pill_frame(4000), (1., true));
        assert_eq!(state.pill_frame(4200), (0., false));
    }

    #[test]
    fn hold_escape_exits_at_1500ms_without_restarting_on_repeats() {
        let mut state = PresentationState::new();
        state.enter();

        // Orphaned repeat without an initial press never starts the timer.
        state.escape_down(true, false, 100);
        assert!(!state.is_esc_held());
        assert_eq!(state.next_deadline_ms(), None);

        // Initial bare Escape starts the 1500 ms timer.
        assert!(!state.escape_down(false, false, 1000).exited);
        assert!(state.is_esc_held());
        assert_eq!(state.next_deadline_ms(), Some(1500));

        // Repeats must NOT restart the timer.
        for t in [1300, 1600, 1900, 2200, 2499] {
            let tr = state.escape_down(true, false, t);
            assert!(!tr.exited);
            assert_eq!(state.is_pill_visible(), t >= 1500);
            assert_eq!(
                state.next_deadline_ms(),
                Some(if t < 1500 { 1500 } else { 2500 })
            );
        }

        // At 1500 ms total hold, presentation mode exits.
        let tr = state.escape_down(true, false, 2500);
        assert!(tr.exited);
        assert!(tr.presentation_changed);
        assert!(!state.is_active());
    }

    #[test]
    fn held_escape_provides_feedback_even_without_key_repeat() {
        let mut state = PresentationState::new();
        state.enter();
        state.escape_down(false, false, 0);
        assert!(!state.tick(499).pill_changed);
        assert!(state.tick(500).pill_changed);
        assert_eq!(state.next_deadline_ms(), Some(1500));
        assert!(state.tick(1500).exited);
    }

    #[test]
    fn short_escape_and_focus_loss_cancel_hold_timer() {
        let mut state = PresentationState::new();
        state.enter();

        // Short Escape press + release cancels timer.
        state.escape_down(false, false, 1000);
        assert_eq!(state.next_deadline_ms(), Some(1500));
        state.escape_up();
        assert!(!state.is_esc_held());
        assert_eq!(state.next_deadline_ms(), None);
        assert!(!state.tick(3000).exited);
        assert!(state.is_active());

        // Focus loss cancels held Escape without exiting presentation mode.
        state.escape_down(false, false, 4000);
        assert!(state.is_esc_held());
        state.focus_lost();
        assert!(!state.is_esc_held());
        assert!(!state.tick(6000).exited);
        assert!(state.is_active());

        // Modified Escape does not start or preserve hold.
        state.escape_down(false, true, 7000);
        assert!(!state.is_esc_held());
        assert!(!state.tick(9000).exited);
        assert!(state.is_active());
    }
}
