//! Off-screen and unreadably small browser panes pause their stream (height
//! 0) and show gray over their last picture:
//! RemoteClient.chromium_stream_paused and WorkspacePane's frozen overlay.
use super::*;
use graffitty_client_core::chromium_presentation::{PagePart, VisiblePart};
use std::time::{Duration, Instant};

/// Readable extents below this pause the pane (RemoteClient.PAUSE_HEIGHT).
const PAUSE_EXTENT: f32 = 96.;
/// A paused pane resumes only above this, so one near the threshold does not
/// alternate between keyframe restarts and pauses while the camera moves.
const RESUME_EXTENT: f32 = 128.;
/// A readable page keeps streaming while a strip at least a quarter of its
/// needed extent shows: below 24 pt it pauses, above 32 pt it resumes.
const VISIBLE_WEIGHT: f32 = 4.;
/// A shown pane pauses only after staying small this long.
const PAUSE_AFTER: Duration = Duration::from_millis(500);

#[derive(Default)]
struct Pause {
    paused: Option<bool>,
    since: Option<Instant>,
    /// Streams while a session flight lasts (`warm_chromium_stream`).
    warming: bool,
}

impl Pause {
    /// An arriving pane streams as shown (RemoteClient.warm_chromium_stream):
    /// through a session flight, then with the half second a shown pane gets.
    fn warm() -> Self {
        Self { paused: Some(false), since: None, warming: true }
    }

    /// A newly reported pane pauses at once; a shown one after a stable half
    /// second. It resumes as soon as it is readable. A warmed pane streams
    /// until its session flight lands.
    fn step(&mut self, extent: f32, now: Instant, transitioning: bool) -> bool {
        if self.warming {
            if transitioning {
                return false;
            }
            self.warming = false;
        }
        let paused = match self.paused {
            None => extent < PAUSE_EXTENT,
            Some(true) => extent < RESUME_EXTENT,
            Some(false) if extent >= PAUSE_EXTENT => {
                self.since = None;
                false
            }
            Some(false) => now.duration_since(*self.since.get_or_insert(now)) >= PAUSE_AFTER,
        };
        if paused {
            self.since = None;
        }
        self.paused = Some(paused);
        paused
    }
}

/// Standard stream height tiers (`RemoteClient.chromium_stream_height`).
const HEIGHT_TIERS: [u32; 8] = [144, 240, 360, 540, 720, 1080, 1440, 2160];

#[derive(Default)]
struct HeightHysteresis {
    height: u32,
    candidate: Option<(u32, Instant)>,
}

impl HeightHysteresis {
    /// An arriving pane starts at 720 or more, so a zooming arrival does not
    /// restart its stream at each tier (`warm_chromium_stream`).
    fn warm() -> Self {
        Self { height: 720, candidate: None }
    }

    /// Restore detail immediately when magnified; shrink only after 500 ms
    /// below `target * 0.9` so zooming around a boundary does not thrash
    /// server video reference cursors.
    fn step(&mut self, height: f32, now: Instant) -> (u32, bool) {
        let target = HEIGHT_TIERS
            .iter()
            .copied()
            .find(|&tier| height <= tier as f32)
            .unwrap_or(2160);
        let mut started_timer = false;
        if self.height == 0 || target > self.height {
            self.height = target;
            self.candidate = None;
        } else if target == self.height || height > target as f32 * 0.9 {
            self.candidate = None;
        } else if self.candidate.map(|(t, _)| t) != Some(target) {
            self.candidate = Some((target, now));
            started_timer = true;
        } else if let Some((_, since)) = self.candidate
            && now.duration_since(since) >= PAUSE_AFTER
        {
            self.height = target;
            self.candidate = None;
        }
        (self.height, started_timer)
    }
}

/// Per-window stream state. A newly visible pane gets the arrival grace
/// period once, even while the video subscription is reconnecting.
pub(crate) struct Stream {
    pause: Pause,
    height: HeightHysteresis,
    part: VisiblePart,
}

impl Default for Stream {
    fn default() -> Self {
        Self { pause: Pause::warm(), height: HeightHysteresis::warm(), part: VisiblePart::default() }
    }
}

impl Stream {
    /// The rendition height after this frame's pause step. A pane still
    /// warming (its session flight has not landed) keeps at least its
    /// arrival height, so a long flight does not drop it a tier
    /// (RemoteClient: `transitioning and warming` → `maxf(height, …)`).
    fn step_height(&mut self, height: f32, now: Instant) -> (u32, bool) {
        let height = if self.pause.warming { height.max(self.height.height as f32) } else { height };
        self.height.step(height.max(1.), now)
    }
}

/// Wakes the window once `PAUSE_AFTER` has passed, so a pane that stays small
/// pauses or drops its tier on time. An inactive macOS window skips a bare
/// notify, so it also asks AppKit to redraw (as `poll` does).
fn wake_after_pause(cx: &mut Context<Desktop>) {
    cx.spawn(async move |ui, cx| {
        cx.background_executor().timer(PAUSE_AFTER + Duration::from_millis(16)).await;
        let _ = ui.update(cx, |ui, cx| {
            cx.notify();
            let _ = ui.host_window.update(cx, |_, window, _| Desktop::request_redraw(window));
        });
    })
    .detach();
}

/// The extent that decides readability: the page's smaller side on screen,
/// limited by how much of it `view` leaves visible, or 0 when none is. A
/// visible pane with no picture yet streams until its first frame, however
/// small (chromium_pause_extent).
fn readable_extent(page: Bounds<Pixels>, view: Bounds<Pixels>, has_picture: bool) -> f32 {
    let shown = page.intersect(&view).size;
    let shown = f32::from(shown.width.min(shown.height));
    if shown <= 0. {
        return 0.;
    }
    let extent = f32::from(page.size.width.min(page.size.height)).min(shown * VISIBLE_WEIGHT);
    if has_picture { extent } else { extent.max(RESUME_EXTENT) }
}

/// The part of the window that shows panes: everything below the tab bar.
fn pane_view(window: Size<Pixels>, tab_bar: f32) -> Bounds<Pixels> {
    let top = px(tab_bar).min(window.height);
    Bounds::new(point(px(0.), top), size(window.width, window.height - top))
}

/// Where a `page` of this shape sits in its pane's page `area`.
fn page_bounds(area: Bounds<Pixels>, [width, height]: [f32; 2]) -> Option<Bounds<Pixels>> {
    let shown = [f32::from(area.size.width), f32::from(area.size.height)];
    if width <= 0. || height <= 0. || shown[0] <= 0. || shown[1] <= 0. { return None; }
    let fit = (shown[0] / width).min(shown[1] / height);
    let page = size(px(width * fit), px(height * fit));
    let inset = point((area.size.width - page.width) / 2., (area.size.height - page.height) / 2.);
    Some(Bounds::new(area.origin + inset, page))
}

impl Desktop {
    /// Whether browser `id`'s stream pauses this frame; `page` is its page
    /// area in window coordinates.
    pub(crate) fn browser_stream_paused(&self, id: u64, page: Bounds<Pixels>, window: &Window, cx: &mut Context<Self>) -> bool {
        let view = pane_view(window.viewport_size(), self.tab_bar_height());
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        let has_picture = self.browsers.contains_key(&id) || self.gpu.has_frame(id);
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        let has_picture = self.browsers.contains_key(&id);
        let extent = readable_extent(page, view, has_picture);
        let (paused, started_timer) = {
            let mut streams = self.browser_streams.borrow_mut();
            let entry = &mut streams.entry(id).or_default().pause;
            let had_since = entry.since.is_some();
            let paused = entry.step(extent, Instant::now(), self.session_flight.is_some());
            (paused, !had_since && entry.since.is_some())
        };
        if started_timer {
            wake_after_pause(cx);
        }
        paused
    }

    /// A page a drag shows outside this window streams, wherever it was here.
    pub(crate) fn stream_carried_browser(&self, id: u64, cx: &mut Context<Self>) {
        let was = std::mem::replace(&mut self.browser_streams.borrow_mut().entry(id).or_default().pause, Pause::warm());
        if was.paused == Some(true) {
            // What shows it may have drawn the gray veil already.
            let window = self.host_window;
            cx.defer(move |cx| {
                pane_drag::window_drop::refresh_receiver(window, cx);
                tab_preview::refresh(cx);
            });
        }
    }

    /// The pane's last pause decision, for its gray veil.
    pub(super) fn browser_paused(&self, id: u64) -> bool {
        self.browser_streams.borrow().get(&id).is_some_and(|s| s.pause.paused == Some(true))
    }

    /// Stabilized video rendition height for browser `id` (`RemoteClient.chromium_stream_height`).
    /// Call after [`Self::browser_stream_paused`] in the same frame.
    pub(crate) fn browser_stream_height(&self, id: u64, height: f32, cx: &mut Context<Self>) -> u32 {
        let (resolved, started_timer) = self.browser_streams.borrow_mut()
            .entry(id).or_default().step_height(height, Instant::now());
        if started_timer {
            wake_after_pause(cx);
        }
        self.browser_resolution.get(&id).copied().unwrap_or(resolved)
    }

    /// The part of browser `id`'s page worth streaming sharply, given its page
    /// `area` on the sheet and the whole page's stream `height`.
    pub(crate) fn browser_visible_part(&self, id: u64, area: Bounds<Pixels>, height: u32, window: &Window) -> Option<PagePart> {
        let state = &self.metadata.get(&id)?["state"];
        let page = [state["previewSize"][0].as_f64()? as f32, state["previewSize"][1].as_f64()? as f32];
        let page = page_bounds(area, page)?;
        // A leaning or curved sheet shows a different part than a flat one.
        let view = pane_view(window.viewport_size(), self.tab_bar_height());
        let (mut from, mut to) = (point(px(f32::MAX), px(f32::MAX)), point(px(f32::MIN), px(f32::MIN)));
        for (x, y) in [(0., 0.), (0.5, 0.), (1., 0.), (0., 0.5), (1., 0.5), (0., 1.), (0.5, 1.), (1., 1.)] {
            let at = self.unproject_wall(view.origin + point(view.size.width * x, view.size.height * y));
            from = point(from.x.min(at.x), from.y.min(at.y));
            to = point(to.x.max(at.x), to.y.max(at.y));
        }
        let density = window.scale_factor();
        let pixels = |bounds: Bounds<Pixels>| [bounds.origin.x, bounds.origin.y, bounds.size.width, bounds.size.height]
            .map(|side| f32::from(side) * density);
        self.browser_streams.borrow_mut().entry(id).or_default().part
            .step(pixels(page), pixels(Bounds::from_corners(from, to)), height as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::{Duration, HeightHysteresis, Instant, Pause, RESUME_EXTENT, Stream, pane_view, readable_extent};
    use gpui::{Bounds, point, px, size};

    #[test]
    fn independent_panes_settle_downscales_but_restore_detail_immediately() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut small = HeightHysteresis::default();
        let mut large = HeightHysteresis::default();
        assert_eq!(small.step(100., start), (144, false));
        assert_eq!(large.step(1000., start), (1080, false));
        assert_eq!(large.step(200., at(100)), (1080, true));
        assert_eq!(small.step(350., at(300)), (360, false));
        assert_eq!(large.step(200., at(599)), (1080, false));
        assert_eq!(large.step(200., at(600)), (240, false));
        assert_eq!(large.step(1000., at(601)), (1080, false));
    }

    #[test]
    fn motion_near_a_rendition_boundary_cancels_a_pending_downscale() {
        let start = Instant::now();
        let mut tier = HeightHysteresis::default();
        let mut step = |height, ms| tier.step(height, start + Duration::from_millis(ms));
        assert_eq!(step(550., 0), (720, false));
        assert_eq!(step(480., 50), (720, true));
        assert_eq!(step(535., 100), (720, false));
        assert_eq!(step(535., 1000), (720, false));
        assert_eq!(step(480., 1100), (720, true));
        assert_eq!(step(480., 1599), (720, false));
        assert_eq!(step(480., 1600), (540, false));
    }

    #[test]
    fn an_arriving_pane_streams_through_its_session_flight() {
        let start = Instant::now();
        let mut stream = Stream::default();
        assert!(!stream.pause.step(0., start, true), "still off-screen mid-flight");
        assert!(!stream.pause.step(20., start + Duration::from_secs(2), true));
        // Landed small: the half second a shown pane gets, then the pause.
        assert!(!stream.pause.step(20., start + Duration::from_millis(2100), false));
        assert!(stream.pause.step(20., start + Duration::from_millis(2700), false));
    }

    /// r68-78 F4: a warming pane keeps its arrival tier through a long
    /// flight, then settles like any shown pane once it lands.
    #[test]
    fn a_warming_pane_keeps_its_arrival_tier_until_its_flight_lands() {
        let start = Instant::now();
        let mut stream = Stream::default();
        let mut frame = |at: Duration, transitioning: bool| {
            assert!(!stream.pause.step(300., start + at, transitioning));
            stream.step_height(300., start + at).0
        };
        assert_eq!(frame(Duration::ZERO, true), 720);
        assert_eq!(frame(Duration::from_millis(600), true), 720, "no shrink mid-flight");
        assert_eq!(frame(Duration::from_millis(1200), true), 720);
        // Landed: the half second starts now, then the smaller tier.
        assert_eq!(frame(Duration::from_millis(1300), false), 720);
        assert_eq!(frame(Duration::from_millis(1700), false), 720);
        assert_eq!(frame(Duration::from_millis(1850), false), 360);
        // A larger target still restores at once while warming.
        let mut stream = Stream::default();
        assert!(!stream.pause.step(300., start, true));
        assert_eq!(stream.step_height(1500., start).0, 2160);
    }

    #[test]
    fn a_tab_arrival_gets_the_shown_grace_instead_of_pausing_at_once() {
        let start = Instant::now();
        // Without warming a new pane pauses at once and needs 128 to resume.
        assert!(Pause::default().step(50., start, false));
        let mut stream = Stream::default();
        assert!(!stream.pause.step(50., start, false), "zooming in from small");
        assert!(!stream.pause.step(110., start + Duration::from_millis(300), false));
        assert!(!stream.pause.step(110., start + Duration::from_millis(900), false));
    }

    #[test]
    fn a_pane_shown_again_drops_its_old_pause_and_tier() {
        let start = Instant::now();
        let mut streams = std::collections::BTreeMap::<u64, Stream>::new();
        let stream = streams.entry(7).or_default();
        stream.height.step(2000., start);
        assert!(!stream.pause.step(50., start, false));
        assert!(stream.pause.step(50., start + Duration::from_secs(1), false));
        assert!(stream.pause.step(110., start + Duration::from_secs(2), false));
        // Back from another tab: warmed, 110 streams.
        streams.retain(|&pane, _| pane != 7);
        let stream = streams.entry(7).or_default();
        assert!(!stream.pause.step(110., start, false));
        let mut height = |h, at| stream.height.step(h, at).0;
        assert_eq!(height(400., start), 720, "not the 2160 tier from before, at least 720 while arriving");
        assert_eq!(height(400., start + Duration::from_millis(600)), 540, "shrinks after the half second");
        assert_eq!(HeightHysteresis::warm().step(1500., start).0, 2160, "a larger target restores at once");
    }

    #[test]
    fn only_the_window_viewport_decides_readability() {
        let view = Bounds::new(point(px(0.), px(0.)), size(px(800.), px(600.)));
        let page = |x: f32| Bounds::new(point(px(x), px(10.)), size(px(300.), px(200.)));
        assert_eq!(readable_extent(page(100.), view, true), 200.);
        assert_eq!(readable_extent(page(700.), view, true), 200., "partly shown still counts");
        assert_eq!(readable_extent(page(900.), view, true), 0., "off the window pauses");
        let tiny = Bounds::new(point(px(10.), px(10.)), size(px(20.), px(20.)));
        assert_eq!(readable_extent(tiny, view, false), RESUME_EXTENT, "streams until its first frame");
        assert_eq!(readable_extent(tiny, view, true), 20.);
    }

    #[test]
    fn a_sliver_of_a_zoomed_page_pauses_but_a_readable_strip_streams() {
        let view = pane_view(size(px(800.), px(600.)), 42.);
        let page = |x: f32, y: f32| Bounds::new(point(px(x), px(y)), size(px(3000.), px(2000.)));
        let start = Instant::now();
        let mut pause = Pause::default();
        let mut step = |x: f32, ms| {
            pause.step(readable_extent(page(x, 100.), view, true), start + Duration::from_millis(ms), false)
        };
        assert!(!step(100., 0), "zoomed in past the window");
        assert!(!step(780., 100), "a sliver gets the half second");
        assert!(step(780., 600));
        assert!(step(772., 700), "28 pt is inside the margin");
        assert!(!step(760., 800), "40 pt resumes at once");
        assert!(!step(772., 2000), "28 pt keeps streaming");
        assert_eq!(readable_extent(page(0., -1960.), view, true), 0., "only behind the tab bar");
        assert_eq!(readable_extent(page(800., 100.), view, false), 0., "touching the edge is hidden, picture or not");
        assert_eq!(readable_extent(Bounds::default(), view, false), 0., "camera culled");
    }

    #[test]
    fn a_shown_pane_pauses_after_half_a_second_and_resumes_above_the_margin() {
        let start = Instant::now();
        assert!(Pause::default().step(50., start, false), "a newly reported small pane pauses at once");
        let mut pause = Pause::default();
        assert!(!pause.step(300., start, false));
        assert!(!pause.step(90., start + Duration::from_millis(100), false));
        assert!(!pause.step(90., start + Duration::from_millis(500), false));
        assert!(pause.step(90., start + Duration::from_millis(600), false));
        assert!(pause.step(120., start + Duration::from_millis(700), false), "resumes only above 128");
        assert!(!pause.step(130., start + Duration::from_millis(800), false));
        // Growing back above the threshold restarts the half second.
        assert!(!pause.step(90., start + Duration::from_millis(900), false));
        assert!(!pause.step(100., start + Duration::from_millis(1000), false));
        assert!(!pause.step(90., start + Duration::from_millis(1450), false));
    }
}
