//! Cmd+B workspace motion.
//!
//! The workspace takes its final, reflowed layout at 1x from the toggle on:
//! glyphs never squeeze or re-expand. Its top-left rides the docks' moving
//! inner corner, so the panes beside the docks glide rather than jump. Only
//! the final dock reservation reaches the server.
//!
//! A half-updated workspace never reaches the screen. The toggle's first
//! frame still lays out what the screen shows and keeps an image of it. The
//! new reservation then applies and that image stays, docks included, until
//! the server's `layout_applied` for this window's area edit arrives: the
//! stream is ordered, so the reflowed terminals are already here. Each
//! tile independently keeps its last complete frame until its program
//! repaints. A quiet shell shows its reflow immediately.
use super::*;
use graffitty_workspace_core::motion::{self, Framing, Placement};
use graffitty_workspace_core::slide_content::{self, Content, Drawn, Grid};
use graffitty_workspace_core::tile_slide::{TileSlide, sliding_area};
use std::collections::{BTreeMap, BTreeSet};
use std::{cell::RefCell, panic::Location, time::{Duration, Instant}};

/// Longest hold for the server's `layout_applied` before the docks move
/// anyway. Each expiry is counted and logged.
const HOLD_LIMIT: Duration = Duration::from_millis(100);
/// Keep the separate fit and after-landing repaint deadlines unchanged.
pub(super) const FIT_LIMIT: Duration = Duration::from_millis(300);
const REPAINT_LIMIT: Duration = Duration::from_millis(300);
/// The longest a sidebar drag's reflow step keeps a pane's content: the
/// server's resize and the program's repaint for it (`HeldPanes::capture_step`).
pub(super) const STEP_LIMIT: Duration = Duration::from_millis(300);

/// Holds that ended on `HOLD_LIMIT` rather than on `layout_applied`.
static HOLD_TIMEOUTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// One frame of the workspace's slide, in window points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Scaling {
    /// The workspace below the tab bar.
    pub frame: [f32; 4],
    /// The main area the workspace is laid out for: what it shows.
    pub source: [f32; 4],
    /// The main area at the moving insets: where it is drawn.
    pub dest: [f32; 4],
}

/// `DockVisibilityTransition._main_rect`: `frame` less `[left, right, top, bottom]`.
pub(super) fn main_rect(frame: [f32; 4], [left, right, top, bottom]: [f32; 4]) -> [f32; 4] {
    [
        frame[0] + left,
        frame[1] + top,
        (frame[2] - left - right).max(1.),
        (frame[3] - top - bottom).max(1.),
    ]
}

/// Frames over which the zooms a held frame kept replay once it lets go.
pub(super) const REPLAY_FRAMES: usize = 3;

/// A 120 Hz refresh as NSScreen reports it (8.333291 ms).
const REFRESH_120_HZ_NS: u64 = 8_333_291;
/// How much sooner than a refresh a render may run: the display link's
/// callback and the work before the replay vary by up to this much.
const RENDER_JITTER_NS: u64 = 1_000_000;
/// The least time between two replayed batches in a window: a 120 Hz
/// refresh less render jitter (7.33 ms). Renders closer together (gpjump18:
/// two 6.945 ms apart) can reach the screen as one refresh, which would show
/// two batches as one step.
pub(super) const REPLAY_MIN_GAP: Duration = Duration::from_nanos(REFRESH_120_HZ_NS - RENDER_JITTER_NS);

/// Zooms caught while a dock slide held its frame (`slide_scroll`), per
/// window, then replayed there once the frame shows live. Every zoom applies
/// once, in order, with its own factor and pointer: the total zoom and its
/// anchors are as the input made them. The backlog spreads over at most
/// `REPLAY_FRAMES` frames, at most one batch per `REPLAY_MIN_GAP`, so a fast
/// trackpad's steps neither land on one refresh nor fall behind; fresh
/// input first applies what is left.
pub(super) struct HeldZooms<W, E> {
    /// Kept while held: window, the tab shown, the zoom.
    kept: Vec<(W, u64, E)>,
    /// Per window, the tab they were kept for and the batches still to
    /// replay there, one per frame.
    replaying: Vec<(W, u64, std::collections::VecDeque<Vec<E>>)>,
    /// Per window, when it last replayed a batch, while that is under
    /// `REPLAY_MIN_GAP` ago (`paced_frame`).
    replayed: Vec<(W, Instant)>,
}

impl<W, E> Default for HeldZooms<W, E> {
    fn default() -> Self {
        Self { kept: Vec::new(), replaying: Vec::new(), replayed: Vec::new() }
    }
}

impl<W: PartialEq + Copy, E> HeldZooms<W, E> {
    pub fn keep(&mut self, window: W, tab: u64, zoom: E) {
        self.kept.push((window, tab, zoom));
    }

    /// Every zoom kept or still to replay, in all windows and tabs.
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.kept.len() + self.replaying.iter().flat_map(|(_, _, batches)| batches).map(Vec::len).sum::<usize>()
    }

    /// The zooms `window` has kept or still to replay for `tab`, the tab it
    /// shows: what will still apply there. Another tab's never will.
    #[cfg(any(test, all(target_os = "macos", feature = "terminal-bench")))]
    pub fn pending_count(&self, window: W, tab: Option<u64>) -> usize {
        let mine = |at: &W, shown: &u64| *at == window && Some(*shown) == tab;
        self.kept.iter().filter(|(at, shown, _)| mine(at, shown)).count()
            + self.replaying.iter().filter(|(at, shown, _)| mine(at, shown))
                .flat_map(|(_, _, batches)| batches).map(Vec::len).sum::<usize>()
    }

    /// Whether `window` has zooms kept or still replaying.
    pub fn pending(&self, window: W) -> bool {
        self.kept.iter().any(|(at, _, _)| *at == window) || self.replaying.iter().any(|(at, _, _)| *at == window)
    }

    /// The zooms `window` replays this frame: none while `held`. Once it
    /// lets go, what `window` kept for `tab` splits, in order, into at most
    /// `REPLAY_FRAMES` batches, and each frame takes the next. Zooms kept or
    /// replaying for another tab are dropped: they never land on `tab`.
    pub fn frame(&mut self, held: bool, window: W, tab: Option<u64>) -> Vec<E> {
        if held {
            return Vec::new();
        }
        self.drop_other_tabs(window, tab);
        let kept = self.take_kept(window, tab);
        if let (false, Some(tab)) = (kept.is_empty(), tab) {
            let size = kept.len().div_ceil(REPLAY_FRAMES);
            let mut batches = std::collections::VecDeque::new();
            let mut kept = kept.into_iter().peekable();
            while kept.peek().is_some() {
                batches.push_back(kept.by_ref().take(size).collect::<Vec<_>>());
            }
            // Kept behind an unfinished replay: after its batches.
            match self.replaying.iter_mut().find(|(at, _, _)| *at == window) {
                Some((_, _, queued)) => queued.extend(batches),
                None => self.replaying.push((window, tab, batches)),
            }
        }
        let Some(at) = self.replaying.iter().position(|(at, _, _)| *at == window) else { return Vec::new() };
        let batch = self.replaying[at].2.pop_front().unwrap_or_default();
        if self.replaying[at].2.is_empty() {
            self.replaying.remove(at);
        }
        batch
    }

    /// Everything `window` has left to replay on `tab`, in order and at
    /// once: fresh input applies it first, so the input after it is never
    /// late. Another tab's are dropped.
    pub fn flush(&mut self, window: W, tab: Option<u64>) -> Vec<E> {
        self.drop_other_tabs(window, tab);
        let mut zooms: Vec<E> = match self.replaying.iter().position(|(at, _, _)| *at == window) {
            Some(at) => self.replaying.remove(at).2.into_iter().flatten().collect(),
            None => Vec::new(),
        };
        zooms.extend(self.take_kept(window, tab));
        zooms
    }

    /// `frame` for a render of `window` at `now`, at most one batch per
    /// `REPLAY_MIN_GAP`: a render sooner after the window's last batch takes
    /// none and leaves the queue as it is, so the caller asks for another
    /// frame while `pending`. Fresh input is never paced (`flush`).
    pub fn paced_frame(&mut self, held: bool, window: W, tab: Option<u64>, now: Instant) -> Vec<E> {
        // Only a batch under the gap ago can delay one: older ones go, so this
        // holds no more than the windows replaying right now.
        self.replayed.retain(|(_, last)| now.saturating_duration_since(*last) < REPLAY_MIN_GAP);
        let soon = self.replayed.iter().any(|(at, _)| *at == window);
        if held || soon {
            return Vec::new();
        }
        let batch = self.frame(false, window, tab);
        if !batch.is_empty() {
            self.replayed.retain(|(at, _)| *at != window);
            self.replayed.push((window, now));
        }
        batch
    }

    /// Fresh `zoom` in `window` on `tab`: queued behind what that window still
    /// replays there when `continues(last, &zoom)` says it carries on the
    /// latest zoom queued, so a continuous stream keeps its pace instead of
    /// landing on one frame with the backlog. Returns `zoom` otherwise: the
    /// caller then applies the backlog and `zoom` at once (`flush`). Never
    /// more than `REPLAY_FRAMES` batches wait, so the stream trails its
    /// input by at most that many frames.
    pub fn follow(&mut self, window: W, tab: Option<u64>, zoom: E, continues: impl FnOnce(&E, &E) -> bool) -> Option<E> {
        let Some(tab) = tab else { return Some(zoom) };
        let mine = |at: &W, shown: &u64| *at == window && *shown == tab;
        // Kept zooms are newer than any replay, so the fresh one goes after
        // them; `frame` paces them all once the hold lets go.
        if let Some((_, _, last)) = self.kept.iter().rev().find(|(at, shown, _)| mine(at, shown)) {
            if !continues(last, &zoom) {
                return Some(zoom);
            }
            self.kept.push((window, tab, zoom));
            return None;
        }
        let Some((_, _, batches)) = self.replaying.iter_mut().find(|(at, shown, _)| mine(at, shown)) else { return Some(zoom) };
        let Some(last) = batches.back().and_then(|batch| batch.last()) else { return Some(zoom) };
        if !continues(last, &zoom) {
            return Some(zoom);
        }
        if batches.len() < REPLAY_FRAMES {
            batches.push_back(vec![zoom]);
        } else if let Some(batch) = batches.back_mut() {
            batch.push(zoom);
        }
        None
    }

    /// Nothing kept, replaying or pacing in any window.
    pub fn is_empty(&self) -> bool {
        self.kept.is_empty() && self.replaying.is_empty() && self.replayed.is_empty()
    }

    /// Forgets every window for which `open` is false: a closed window
    /// never renders again, so what it kept would never replay or free.
    pub fn retain_windows(&mut self, open: impl Fn(&W) -> bool) {
        self.kept.retain(|(at, _, _)| open(at));
        self.replaying.retain(|(at, _, _)| open(at));
        self.replayed.retain(|(at, _)| open(at));
    }

    /// Drops `window`'s replay for a tab other than `tab`.
    fn drop_other_tabs(&mut self, window: W, tab: Option<u64>) {
        self.replaying.retain(|(at, shown, _)| *at != window || Some(*shown) == tab);
    }

    fn take_kept(&mut self, window: W, tab: Option<u64>) -> Vec<E> {
        let (mine, others): (Vec<_>, Vec<_>) = std::mem::take(&mut self.kept).into_iter().partition(|(at, _, _)| *at == window);
        self.kept = others;
        mine.into_iter().filter(|(_, shown, _)| Some(*shown) == tab).map(|(_, _, zoom)| zoom).collect()
    }
}

/// Whether fresh `next` carries on the Cmd+trackpad zoom `last` that a held
/// frame kept: the same phased gesture (not yet ended), still zooming the
/// same way. A wheel notch, a new gesture, a reversal or another device
/// does not, and applies at once.
pub(super) fn continues_zoom(last: &ScrollEvent, next: &ScrollEvent) -> bool {
    let dy = |event: &ScrollEvent| match event.delta {
        ScrollDelta::Pixels(delta) => Some(f32::from(delta.y)),
        ScrollDelta::Lines(_) => None,
    };
    matches!(last.touch_phase, TouchPhase::Started | TouchPhase::Moved)
        && matches!(next.touch_phase, TouchPhase::Moved | TouchPhase::Ended)
        && framing::zoom_modifier(last)
        && framing::zoom_modifier(next)
        && last.source == next.source
        && matches!((dy(last), dy(next)), (Some(a), Some(b)) if a * b >= 0.)
}

/// What the slide's mouse stop does with a scroll.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SlideScroll {
    /// Not a zoom of the workspace between the docks: nothing gets it.
    Stop,
    /// Zoom the live workspace now.
    Zoom,
    /// A held frame shows: zoom once the live workspace does.
    Defer,
}

/// `DockVisibilityTransition.forward_navigation`: a Cmd scroll or wheel
/// (Ctrl off macOS) between the docks' edges on screen (`visual`) zooms the
/// workspace; any other scroll stays stopped. Behind a held frame the zoom
/// waits: applied now, it would show only when the hold lets go, as a jump.
/// `canvas_scroll` applies the rest of `navigation_gesture`, such as a
/// terminal taking the modified wheel.
pub(super) fn slide_scroll(event: &ScrollEvent, held: bool, frame: [f32; 4], visual: [f32; 4]) -> SlideScroll {
    let [x, y, w, h] = main_rect(frame, visual);
    let (px, py) = (f32::from(event.position.x), f32::from(event.position.y));
    if !framing::zoom_modifier(event) || px < x || px >= x + w || py < y || py >= y + h {
        SlideScroll::Stop
    } else if held {
        SlideScroll::Defer
    } else {
        SlideScroll::Zoom
    }
}

impl Scaling {
    /// The live workspace laid out for `target`, drawn at `visual`.
    pub fn new(frame: [f32; 4], target: [f32; 4], visual: [f32; 4]) -> Self {
        Self { frame, source: main_rect(frame, target), dest: main_rect(frame, visual) }
    }

    /// The window point a workspace pixel at `p` shows, or `None` where it
    /// shows the backdrop: outside the moving main area, or beyond the
    /// workspace (a fit's stretch can reach past it). `dock_slide.metal`
    /// does the same per fragment.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn sample_point(&self, p: [f32; 2]) -> Option<[f32; 2]> {
        let [dx, dy, dw, dh] = self.dest;
        if p[0] < dx || p[1] < dy || p[0] >= dx + dw || p[1] >= dy + dh {
            return None;
        }
        let [sx, sy, sw, sh] = self.source;
        let q = [sx + (p[0] - dx) / dw * sw, sy + (p[1] - dy) / dh * sh];
        let [fx, fy, fw, fh] = self.frame;
        (q[0] >= fx && q[1] >= fy && q[0] < fx + fw && q[1] < fy + fh).then_some(q)
    }
}

#[cfg(native_metal)]
type Texture = metal::Texture;
/// wgpu: each filtered layer is a fresh texture, kept as it is, with its encoding.
#[cfg(not(native_metal))]
type Texture = wgpu_render::Kept;

/// The held workspace image, shared with the element that paints it.
pub(super) type Image = Rc<RefCell<Option<Texture>>>;

/// What the workspace layer draws during a hold.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Step {
    /// The live workspace, as on screen; the layer keeps a copy.
    Capture(Scaling),
    /// The kept image, exactly as it was on screen.
    Held(Scaling),
    /// The server applied the layout: the docks move over the live workspace.
    Applied,
    /// No acknowledgement within `HOLD_LIMIT`, or the image no longer fits.
    TimedOut,
}

/// The frame a toggle keeps on screen while the workspace reflows.
#[derive(Default)]
pub(super) struct Freeze {
    image: Image,
    taken: Option<([f32; 4], Scaling)>,
    since: Option<Instant>,
}

impl Freeze {
    /// The kept image, once the capture frame painted it.
    pub fn image(&self) -> Image {
        self.image.clone()
    }

    /// The capture frame has been laid out.
    pub fn taken(&self) -> bool {
        self.taken.is_some()
    }

    /// The frame the image shows.
    pub fn frame(&self) -> Option<[f32; 4]> {
        self.taken.map(|(frame, _)| frame)
    }

    /// The reservation changed again: wait for its reflow from now.
    fn restart(&mut self, now: Instant) {
        self.since = Some(now);
    }

    /// A keyboard resize invalidates the captured texture while a fit is
    /// waiting. Redraw the held geometry without extending its deadline.
    pub(super) fn step_fit(&mut self, frame: [f32; 4], capture: bool, now: Instant, applied: bool) -> Step {
        let identity = Scaling { frame, source: frame, dest: frame };
        if capture {
            self.taken = Some((frame, identity));
            self.since = None;
            return Step::Capture(identity);
        }
        let Some((previous, _)) = self.taken.filter(|(old, _)| *old != frame) else {
            return self.wait(frame, now, FIT_LIMIT, || applied);
        };
        match self.wait(previous, now, FIT_LIMIT, || applied) {
            Step::Held(_) => {
                self.taken = Some((frame, identity));
                self.image.borrow_mut().take();
                Step::Capture(identity)
            }
            end => end,
        }
    }

    /// Advances one frame. `capture`: the toggle's first frame, which shows
    /// `on_screen`, the workspace as the last frame drew it. `applied` (the
    /// server's acknowledgement is in) is asked from the frame after. After
    /// `Applied` or `TimedOut` the caller drops the freeze.
    pub fn step(&mut self, frame: [f32; 4], capture: bool, on_screen: Scaling, now: Instant, applied: impl FnOnce() -> bool) -> Step {
        if capture {
            self.taken = Some((frame, on_screen));
            self.restart(now);
            return Step::Capture(on_screen);
        }
        self.wait(frame, now, HOLD_LIMIT, applied)
    }

    fn wait(&mut self, frame: [f32; 4], now: Instant, limit: Duration, applied: impl FnOnce() -> bool) -> Step {
        // A resize invalidates the image.
        let Some((_, scaling)) = self.taken.filter(|(taken, _)| *taken == frame) else { return Step::TimedOut };
        if applied() {
            return Step::Applied;
        }
        let since = *self.since.get_or_insert(now);
        if now.duration_since(since) >= limit {
            return Step::TimedOut;
        }
        Step::Held(scaling)
    }
}

/// How the workspace layer draws this frame.
#[derive(Clone)]
pub(super) enum Shown {
    /// The live workspace, stretched.
    Live(Scaling),
    /// The live workspace, stretched, kept in `Image`.
    Capture(Scaling, Image),
    /// The kept image instead of the live workspace.
    Held(Scaling, Image),
    /// The live workspace, with the kept image over it at this opacity.
    Fading(Scaling, Image, f32),
}

/// Whether `shown` runs the stretch/freeze filter pass this frame.
pub(super) fn is_scaled(shown: Option<&Shown>) -> bool {
    matches!(shown, Some(Shown::Capture(..) | Shown::Held(..) | Shown::Fading(..)))
        || matches!(shown, Some(Shown::Live(scaling)) if scaling.source != scaling.dest)
}

/// Shows `child`, the whole workspace layer, as this frame's slide or hold
/// draws it, if either does. Outside the main area the layer holds
/// `backdrop`, the fill the world paints under its gaps at rest.
pub(super) fn scaled(shown: Option<Shown>, backdrop: Rgba, child: impl IntoElement) -> AnyElement {
    match shown {
        Some(Shown::Live(scaling)) if scaling.source == scaling.dest => child.into_any_element(),
        Some(shown) => Scaled { child: child.into_any_element(), shown, backdrop: premultiplied(backdrop) }.into_any_element(),
        None => child.into_any_element(),
    }
}

/// A straight fill as GPUI's quad pipeline stores it in a cleared layer:
/// colour scaled by alpha, alpha unchanged.
fn premultiplied(fill: Rgba) -> [f32; 4] {
    [fill.r * fill.a, fill.g * fill.a, fill.b * fill.a, fill.a]
}

struct Scaled {
    child: AnyElement,
    shown: Shown,
    backdrop: [f32; 4],
}

impl IntoElement for Scaled {
    type Element = Self;
    fn into_element(self) -> Self {
        self
    }
}

impl Element for Scaled {
    type RequestLayoutState = ();
    type PrepaintState = ();
    fn id(&self) -> Option<ElementId> {
        None
    }
    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }
    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, w: &mut Window, cx: &mut App) -> (LayoutId, ()) {
        (self.child.request_layout(w, cx), ())
    }
    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), w: &mut Window, cx: &mut App) {
        self.child.prepaint(w, cx);
    }
    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, _: Bounds<Pixels>, _: &mut (), _: &mut (), w: &mut Window, cx: &mut App) {
        #[cfg(native_metal)]
        {
            let backdrop = self.backdrop;
            let backing = w.scale_factor();
            let bounds = |[x, y, width, height]: [f32; 4]| Bounds::new(point(px(x), px(y)), size(px(width), px(height)));
            match &self.shown {
                Shown::Live(scaling) => {
                    let scaling = *scaling;
                    w.paint_filtered_layer(
                        bounds(scaling.frame),
                        None,
                        |_, w| self.child.paint(w, cx),
                        crate::objc2_bridge::filter(|source, commands| render::stretch(source, commands, scaling, backdrop, backing)),
                    );
                    return;
                }
                Shown::Capture(scaling, image) => {
                    // The first frame draws the live workspace and keeps a
                    // copy, so no frame lacks content.
                    let (scaling, image) = (*scaling, image.clone());
                    w.paint_filtered_layer(
                        bounds(scaling.frame),
                        None,
                        |_, w| self.child.paint(w, cx),
                        crate::objc2_bridge::filter(|source, commands| {
                            let copy = render::copy(source, commands);
                            let output = render::stretch(&copy, commands, scaling, backdrop, backing);
                            *image.borrow_mut() = Some(copy);
                            output
                        }),
                    );
                    return;
                }
                Shown::Held(scaling, image) => {
                    let scaling = *scaling;
                    let image = image.borrow().clone();
                    if let Some(image) = image {
                        // The half-updated live workspace stays off screen.
                        w.paint_filtered_layer(bounds(scaling.frame), None, |_, _| {}, crate::objc2_bridge::filter(|_, commands| render::stretch(&image, commands, scaling, backdrop, backing)));
                        return;
                    }
                }
                Shown::Fading(scaling, image, opacity) => {
                    let scaling = *scaling;
                    self.child.paint(w, cx);
                    if let Some(image) = image.borrow().clone() {
                        w.with_element_opacity(Some(*opacity), |w| {
                            w.paint_filtered_layer(bounds(scaling.frame), None, |_, _| {}, crate::objc2_bridge::filter(|_, commands| render::stretch(&image, commands, scaling, [0.; 4], backing)));
                        });
                    }
                    return;
                }
            }
        }
        #[cfg(not(native_metal))]
        {
            let backdrop = self.backdrop;
            let backing = w.scale_factor();
            let bounds = |[x, y, width, height]: [f32; 4]| Bounds::new(point(px(x), px(y)), size(px(width), px(height)));
            match &self.shown {
                Shown::Live(scaling) => {
                    let scaling = *scaling;
                    w.paint_filtered_layer(bounds(scaling.frame), None, |_, w| self.child.paint(w, cx), |source, c| {
                        let c = commands(c)?;
                        wgpu_render::stretch(c, &wgpu_render::Kept::of(c, source)?, scaling, backdrop, backing)
                    });
                    return;
                }
                Shown::Capture(scaling, image) => {
                    let (scaling, image) = (*scaling, image.clone());
                    w.paint_filtered_layer(bounds(scaling.frame), None, |_, w| self.child.paint(w, cx), |source, c| {
                        let c = commands(c)?;
                        let copy = wgpu_render::Kept::of(c, source)?;
                        let output = wgpu_render::stretch(c, &copy, scaling, backdrop, backing);
                        *image.borrow_mut() = Some(copy);
                        output
                    });
                    return;
                }
                Shown::Held(scaling, image) => {
                    let scaling = *scaling;
                    let image = image.borrow().clone();
                    if let Some(image) = image {
                        // The half-updated live workspace stays off screen.
                        w.paint_filtered_layer(bounds(scaling.frame), None, |_, _| {}, |_, c| wgpu_render::stretch(commands(c)?, &image, scaling, backdrop, backing));
                        return;
                    }
                }
                Shown::Fading(scaling, image, opacity) => {
                    let scaling = *scaling;
                    self.child.paint(w, cx);
                    if let Some(image) = image.borrow().clone() {
                        w.with_element_opacity(Some(*opacity), |w| {
                            w.paint_filtered_layer(bounds(scaling.frame), None, |_, _| {}, |_, c| wgpu_render::stretch(commands(c)?, &image, scaling, [0.; 4], backing));
                        });
                    }
                    return;
                }
            }
        }
        self.child.paint(w, cx);
    }
}

/// `render::stretch` for other modules' render tests.
#[cfg(all(test, native_metal))]
pub(super) fn render_stretch_for_tests(source: &metal::TextureRef, commands: &metal::CommandBufferRef, scaling: Scaling, backdrop: [f32; 4]) -> metal::Texture {
    render::stretch(source, commands, scaling, backdrop, 1.).expect("pipeline")
}

#[cfg(not(native_metal))]
#[path = "dock_slide_wgpu.rs"]
mod wgpu_render;

#[cfg(all(wgpu_renderer, not(any(target_os = "android", target_os = "ios"))))]
pub(crate) use wgpu_render::sweep_targets;

#[cfg(not(native_metal))]
pub(crate) fn clear_wgpu_cache() {
    wgpu_render::clear_cache();
}

#[cfg(not(native_metal))]
pub(crate) fn clear_wgpu_targets() {
    wgpu_render::clear_targets();
}

#[cfg(not(native_metal))]
fn commands(commands: &mut dyn std::any::Any) -> Option<&mut gpui_wgpu::LayerCommands> {
    commands.downcast_mut::<gpui_wgpu::LayerCommands>()
}

#[cfg(native_metal)]
mod render {
    use super::Scaling;
    use metal::{CommandBufferRef, RenderPipelineState, Texture, TextureRef};
    use std::{cell::RefCell, collections::BTreeMap};

    fn pipeline(device: &metal::DeviceRef) -> Result<RenderPipelineState, String> {
        let library = device.new_library_with_source(include_str!("dock_slide.metal"), &metal::CompileOptions::new())?;
        let descriptor = metal::RenderPipelineDescriptor::new();
        descriptor.set_vertex_function(Some(library.get_function("slide_vertex", None)?.as_ref()));
        descriptor.set_fragment_function(Some(library.get_function("slide_ink", None)?.as_ref()));
        descriptor.color_attachments().object_at(0).unwrap().set_pixel_format(metal::MTLPixelFormat::BGRA8Unorm);
        device.new_render_pipeline_state(&descriptor)
    }

    /// A copy of `source` that outlives this frame's layer texture.
    pub fn copy(source: &TextureRef, commands: &CommandBufferRef) -> Texture {
        let desc = metal::TextureDescriptor::new();
        desc.set_pixel_format(source.pixel_format());
        desc.set_width(source.width());
        desc.set_height(source.height());
        desc.set_storage_mode(metal::MTLStorageMode::Private);
        desc.set_usage(metal::MTLTextureUsage::ShaderRead);
        let texture = source.device().new_texture(&desc);
        let origin = metal::MTLOrigin { x: 0, y: 0, z: 0 };
        let extent = metal::MTLSize { width: source.width(), height: source.height(), depth: 1 };
        let blit = commands.new_blit_command_encoder();
        blit.set_label("Dock slide hold");
        blit.copy_from_texture(source, 0, 0, origin, extent, &texture, 0, 0, origin);
        blit.end_encoding();
        texture
    }

    /// The workspace with the source rectangle stretched into dest, and
    /// the premultiplied `backdrop` around it. Like
    /// `dock_workspace_scale` and `dock_backdrop`, it replaces the
    /// pixels it covers, alpha included.
    pub fn stretch(source: &TextureRef, commands: &CommandBufferRef, scaling: Scaling, backdrop: [f32; 4], backing: f32) -> Option<Texture> {
        thread_local! {
            static PIPELINES: RefCell<BTreeMap<u64, Option<RenderPipelineState>>> = RefCell::default();
        }
        let device = source.device();
        let pipeline = PIPELINES.with_borrow_mut(|cache| {
            cache.entry(device.registry_id())
                .or_insert_with(|| pipeline(device).inspect_err(|e| eprintln!("Dock slide pipeline: {e}")).ok())
                .clone()
        })?;
        let target = metal::TextureDescriptor::new();
        target.set_pixel_format(metal::MTLPixelFormat::BGRA8Unorm);
        target.set_width((scaling.frame[2] * backing).round().max(1.) as u64);
        target.set_height((scaling.frame[3] * backing).round().max(1.) as u64);
        target.set_storage_mode(metal::MTLStorageMode::Private);
        target.set_usage(metal::MTLTextureUsage::RenderTarget | metal::MTLTextureUsage::ShaderRead);
        let texture = device.new_texture(&target);
        let pass = metal::RenderPassDescriptor::new();
        let color = pass.color_attachments().object_at(0)?;
        color.set_texture(Some(&texture));
        color.set_load_action(metal::MTLLoadAction::Clear);
        color.set_clear_color(metal::MTLClearColor::new(0., 0., 0., 0.));
        color.set_store_action(metal::MTLStoreAction::Store);
        let encoder = commands.new_render_command_encoder(pass);
        encoder.set_label("Dock slide workspace");
        encoder.set_render_pipeline_state(&pipeline);
        // frame, source, dest, [backing, 0, 0, 0], then the backdrop.
        let uniforms: [[f32; 4]; 5] = [scaling.frame, scaling.source, scaling.dest, [backing, 0., 0., 0.], backdrop];
        encoder.set_fragment_bytes(0, std::mem::size_of_val(&uniforms) as u64, uniforms.as_ptr().cast());
        encoder.set_fragment_texture(0, Some(source));
        encoder.draw_primitives(metal::MTLPrimitiveType::TriangleStrip, 0, 4);
        encoder.end_encoding();
        Some(texture)
    }
}

/// GPUI's projection `(scale, ox, oy)` of `area` (screen = o + (sheet -
/// area.xy) * scale) as a camera on `viewport`.
fn framing_of((scale, ox, oy): (f32, f32, f32), area: [f32; 4], viewport: [f32; 2]) -> Framing {
    Framing {
        center: [area[0] + (viewport[0] * 0.5 - ox) / scale, area[1] + (viewport[1] * 0.5 - oy) / scale],
        zoom: scale,
    }
}

fn projection_of(framing: Framing, area: [f32; 4], viewport: [f32; 2]) -> (f32, f32, f32) {
    let corner: [f32; 2] =
        std::array::from_fn(|i| viewport[i] * 0.5 - (framing.center[i] - area[i]) * framing.zoom);
    (framing.zoom, corner[0], corner[1])
}

/// `Desktop::live_dock_view`: a 3D world or pane glass (a glass blur behind
/// translucent panes) samples the live window, so a slide must not capture it.
pub(super) fn live_world(world: framing::World, glass_blur: f32, pane_alpha: f32) -> bool {
    world != framing::World::Flat2D || (glass_blur > 0. && pane_alpha < 1.)
}

/// How a workspace slide (Cmd+B or a sidebar fold) starts, and the image
/// it keeps. `resting`: the slide moves the workspace in a flat world, so
/// the frame on screen holds until the reflow is in. A live world (3D,
/// glass: `Desktop::live_dock_view`) or a fixed workspace moves the docks at
/// once and keeps no image; its panes keep their content (`HeldPanes`).
/// Again while an image shows, that image stays and the wait restarts.
pub(super) fn slide_hold(resting: bool, freeze: &mut Option<Freeze>) -> dock::SlideHold {
    use dock::SlideHold;
    if !resting {
        *freeze = None;
        return SlideHold::Off;
    }
    if let Some(shown) = freeze.as_mut().filter(|shown| shown.taken()) {
        shown.restart(Instant::now());
        return SlideHold::Wait;
    }
    *freeze = Some(Freeze::default());
    SlideHold::Capture
}

/// A tab or session change mid-slide (`Desktop::select`): the docks
/// finish, but the workspace they moved and the image held for it belong to
/// the tab that left. The docks move from now (no wait for that tab's
/// `layout_applied`, no capture shown over the new tab). The new tab's Main
/// area is offered when it presents (`sync_main_size`), and the old tab's
/// again when it returns, for the docks as they are then.
pub(super) fn leave_workspace(slide: Option<&mut dock::Slide>, freeze: &mut Option<Freeze>) {
    if let Some(slide) = slide {
        slide.release_workspace();
        slide.set_hold(dock::SlideHold::Off);
    }
    *freeze = None;
}

/// Whether a dock slide still owns Main View's transition (holding a freeze
/// frame or moving the workspace with the docks).
pub(super) fn owns_workspace_reflow(slide: Option<&dock::Slide>) -> bool {
    slide.is_some_and(|slide| slide.moves_workspace() || slide.hold() != dock::SlideHold::Off)
}

/// Releases a workspace-owning dock slide when a fit leaves Main View.
/// Returns true when workspace ownership or a freeze image was cleared.
pub(super) fn release_for_fit(
    frames_main: bool,
    slide: Option<&mut dock::Slide>,
    freeze: &mut Option<Freeze>,
) -> bool {
    if frames_main {
        return false;
    }
    let owned = owns_workspace_reflow(slide.as_deref()) || freeze.is_some();
    if owned {
        leave_workspace(slide, freeze);
    }
    owned
}

/// Whether `dock_slide_projection` should slide `mode`'s projection with the
/// moving docks: only while the slide owns workspace motion, the current view
/// frames Main View, and `mode` itself frames Main View (`FrameMode::Main` or
/// a Main-spanning `FrameMode::Pane`).
pub(super) fn slides_main_projection(
    slide: Option<&dock::Slide>,
    frames_main: bool,
    mode_frames_main: bool,
) -> bool {
    slide.is_some_and(dock::Slide::moves_workspace) && frames_main && mode_frames_main
}

/// Whether `commit_dock_reservation` should run its pre-first-frame rebase
/// fallback for a panel-only toggle that arrived before `resize_anchor` was
/// recorded. A slide that originally owned Main View and was released by a
/// fit or gesture (`workspace_released`) must never rebase the new view back
/// onto pre-toggle dock insets.
pub(super) fn should_fallback_rebase_dock_toggle(
    slide: &dock::Slide,
    frames_main: bool,
    fit_motion: bool,
    fit_requested: bool,
    has_resize_anchor: bool,
) -> bool {
    slide.fresh()
        && !slide.is_fold()
        && slide.hold() == dock::SlideHold::Off
        && !slide.moves_workspace()
        && !slide.workspace_released()
        && !frames_main
        && !fit_motion
        && !fit_requested
        && !has_resize_anchor
}

/// Continue edge backgrounds into the temporary gap between the grid and
/// its tile. Draw only the gutter, never stretch text or repeat stale cells.
pub(super) fn edge_fill(frame: Rc<Frame>, cell: [f32; 2], scale: f32, shift: f32, extent: [f32; 2]) -> impl IntoElement {
    gpui::canvas(|_, _, _| (), move |bounds, _, window, _| {
        let [cw, ch] = cell.map(|v| v * scale);
        let right = f32::from(frame.columns) * cw;
        let bottom = (f32::from(frame.rows) + shift) * ch;
        let width = f32::from(bounds.size.width).min(right.max(extent[0] * scale));
        let height = f32::from(bounds.size.height).min(bottom.max(extent[1] * scale));
        if right >= width && bottom >= height { return; }
        let mut paint = |x: f32, y: f32, end: f32, base: f32, bg: &str| {
            let (x, y) = (x.max(0.), y.max(0.));
            let (w, h) = (end.min(width) - x, base.min(height) - y);
            if w > 0. && h > 0. && bg != frame.background {
                let rect = gpui::Bounds::new(bounds.origin + gpui::point(px(x), px(y)), gpui::size(px(w), px(h)));
                window.paint_quad(gpui::fill(rect, terminal::color(bg)));
            }
        };
        if right < width {
            for (row, cells) in frame.lines.iter().take(frame.rows as usize).enumerate() {
                if let Some(edge) = cells.last().filter(|c| c.0 + c.1 == frame.columns) {
                    let y = (row as f32 + shift) * ch;
                    paint(right, y, width, y + ch, &edge.4);
                }
            }
        }
        if bottom < height && let Some(last) = frame.lines.get(usize::from(frame.rows).saturating_sub(1)) {
            for c in last {
                let end = c.0 + c.1;
                let x = if end == frame.columns { width } else { f32::from(end) * cw };
                paint(f32::from(c.0) * cw, bottom, x, height, &c.4);
            }
        }
    }).absolute().size_full()
}

/// A pane's live grid and output, from its mirror (`slide_content`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct LiveGrid {
    pub grid: Grid,
    pub resizes: u64,
    pub drawn_since_resize: bool,
    /// Only the program's own repaint shows the new size: a full-screen
    /// program, or a primary screen the resize emptied (terminal-core
    /// `repaint`). A shell, `cat` or a log pane shows the terminal's reflow
    /// at once.
    pub needs_repaint: bool,
}

pub(super) fn live_grid(mirror: Option<&Mirror>) -> Option<LiveGrid> {
    mirror.map(|m| LiveGrid {
        grid: Grid { columns: m.columns, rows: m.rows },
        resizes: m.resizes(),
        drawn_since_resize: m.drawn_since_resize(),
        needs_repaint: m.needs_repaint(),
    })
}

type Decorations = Rc<graffitty_terminal_core::screen::Decorations>;

struct HeldPane {
    frame: Rc<Frame>,
    decorations: Option<Decorations>,
    /// The grid `frame` shows, and the mirror's resizes as the slide began.
    grid: Grid,
    resizes: u64,
    /// When this content was first kept (a reflow step's bound).
    since: Instant,
}

impl HeldPane {
    fn drawn(&self, live: LiveGrid) -> Drawn {
        Drawn { resized: live.resizes > self.resizes || live.grid != self.grid, since_resize: live.drawn_since_resize, redraws: live.needs_repaint }
    }
}

/// Keep a fallback for each pane independently. A shell can clear its
/// prompt after its reflow showed. Keep covering that clear until the
/// prompt returns or the after-landing repaint deadline expires.
#[derive(Default)]
pub(super) struct HeldPanes {
    tab: Option<u64>,
    panes: BTreeMap<u64, HeldPane>,
    /// The panes showing their kept content this frame.
    showing: BTreeSet<u64>,
    /// The first frame the docks were at rest again.
    landed: Option<Instant>,
    /// Kept for a sidebar drag's reflow step (`capture_step`), not a slide.
    step: bool,
}

impl HeldPanes {
    /// A slide of `tab` begins over `panes` (id, live frame, decorations,
    /// grid). A pane still showing kept content keeps it: that is what the
    /// screen shows.
    pub fn capture(&mut self, tab: u64, panes: impl IntoIterator<Item = (u64, Rc<Frame>, Option<Decorations>, LiveGrid)>) {
        self.capture_at(tab, panes, Instant::now(), false);
    }

    /// A sidebar drag reflows Main to a new width while the tile already
    /// has it. A pane whose program must repaint (a full-screen app or
    /// TUI) keeps this content from the server's resize until its repaint,
    /// at most `STEP_LIMIT` from when it was kept. A shell's reflow is its
    /// content at the new size: it shows live as soon as it arrives, and
    /// the kept content covers only a clear that empties it before the
    /// shell's redraw (`advance_step`).
    pub fn capture_step(&mut self, tab: u64, panes: impl IntoIterator<Item = (u64, Rc<Frame>, Option<Decorations>, LiveGrid)>, now: Instant) {
        self.capture_at(tab, panes, now, true);
    }

    /// Carry a pending repaint across reversal, even at the same grid size.
    fn capture_at(&mut self, tab: u64, panes: impl IntoIterator<Item = (u64, Rc<Frame>, Option<Decorations>, LiveGrid)>, now: Instant, step: bool) {
        let mut kept = std::mem::take(&mut self.panes);
        let showing = std::mem::take(&mut self.showing);
        let same_tab = self.tab == Some(tab);
        self.panes = panes
            .into_iter()
            .map(|(id, frame, decorations, live)| {
                let held = match kept.remove(&id) {
                    Some(held) if same_tab && showing.contains(&id) => held,
                    _ => HeldPane { frame, decorations, grid: live.grid, resizes: live.resizes, since: now },
                };
                (id, held)
            })
            .collect();
        self.tab = Some(tab);
        self.landed = None;
        self.step = step;
    }

    /// If a shell clears after reflow, fall back to the already wrapped
    /// prompt at this size. Keep counting resizes from the original capture.
    pub fn remember_reflow(&mut self, id: u64, frame: &Rc<Frame>, decorations: &Decorations, live: impl FnOnce() -> Option<LiveGrid>) {
        if let Some(held) = self.panes.get_mut(&id)
            && let Some(live) = live()
            && held.drawn(live).at_new_size()
        {
            held.frame = frame.clone();
            held.decorations = Some(decorations.clone());
            held.grid = live.grid;
        }
    }

    /// Decides this frame's content. `sliding`: the docks still move (or
    /// hold) for `tab`. Returns whether a landed pane still waits for its
    /// program, so the caller keeps drawing until the wait ends.
    pub fn advance(&mut self, tab: Option<u64>, sliding: bool, now: Instant, live: impl Fn(u64) -> Option<LiveGrid>) -> bool {
        if tab.is_none() || self.tab != tab {
            *self = Self::default();
            return false;
        }
        if self.step && !sliding {
            return self.advance_step(now, live);
        }
        let landed = if sliding { self.landed = None; None } else { Some(*self.landed.get_or_insert(now)) };
        let expired = landed.is_some_and(|at| now.duration_since(at) >= REPAINT_LIMIT);
        let mut waiting = false;
        self.showing.clear();
        self.panes.retain(|&id, held| {
            let Some(live) = live(id) else { return false };
            let drawn = held.drawn(live);
            if slide_content::discard_snapshot(landed.is_some(), drawn, expired) {
                return false;
            }
            // A quiet shell's next output wakes the window. Retaining its
            // fallback alone must not request another animation frame.
            waiting |= landed.is_some() && !drawn.at_new_size();
            if slide_content::shown(drawn) == Content::Held {
                self.showing.insert(id);
            }
            true
        });
        if self.panes.is_empty() {
            *self = Self::default();
            return false;
        }
        waiting
    }

    /// A reflow step: kept content shows only once the resize is in and
    /// until the program has drawn at the new size, or `STEP_LIMIT`. Returns
    /// whether a pane still waits, so the caller keeps drawing to the limit.
    ///
    /// A shell's reflow shows live at once, but its pane stays kept until
    /// the shell writes at the new size: zsh answers SIGWINCH by clearing
    /// its prompt, then drawing it again. A primary screen that clear
    /// empties waits for the redraw (terminal-core `repaint`), so the kept
    /// content covers that frame instead of a blank grid with a cursor.
    /// Content shows live again as soon as any arrives, and a clear that
    /// stays shows at `STEP_LIMIT`.
    fn advance_step(&mut self, now: Instant, live: impl Fn(u64) -> Option<LiveGrid>) -> bool {
        self.panes.retain(|&id, held| {
            live(id).is_some_and(|live| {
                let drawn = held.drawn(live);
                !(drawn.resized && drawn.since_resize) && now.duration_since(held.since) < STEP_LIMIT
            })
        });
        self.showing = self.panes.iter()
            .filter(|&(&id, held)| live(id).is_some_and(|live| {
                let drawn = held.drawn(live);
                slide_content::shown(drawn) == Content::Held
            }))
            .map(|(&id, _)| id)
            .collect();
        if self.panes.is_empty() {
            *self = Self::default();
            return false;
        }
        // A reflowed shell only waits for a clear that may not come: its
        // output redraws the frame anyway.
        self.panes.iter().any(|(&id, held)| live(id).is_some_and(|live| !held.drawn(live).at_new_size()))
    }

    /// A late program can still show a smaller grid after the tile lands.
    pub fn fill_edges(&self, id: u64, sliding: bool) -> bool {
        sliding || (!self.step && self.showing.contains(&id))
    }

    /// The kept content `id` shows this frame instead of its live one.
    pub fn shown(&self, id: u64) -> Option<(&Rc<Frame>, Option<&Decorations>)> {
        self.showing.contains(&id).then(|| self.panes.get(&id)).flatten().map(|held| (&held.frame, held.decorations.as_ref()))
    }

    /// Bench evidence: the panes showing kept content.
    #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
    pub fn showing(&self) -> impl Iterator<Item = u64> + '_ {
        self.showing.iter().copied()
    }
}

/// The top-left of the area docks at `insets` (`[l, r, t, b]`) leave.
fn region(insets: [f32; 4]) -> [f32; 2] {
    [insets[0], insets[2]]
}

/// Main View's placement as a slide starts without one carried over: as
/// Main View framed the workspace for `framed` (the previous toggle's
/// target), against the docks' `start` edges. From rest the two match. After
/// a gesture released a slide, Main View rests at the old target while the
/// docks are mid-way, and the new slide starts from that view.
///
/// An area laid out for the new docks (`reflowed`) was laid out for
/// `framed` too, at 1x with its corner on that reservation's. A fixed area
/// shows as Main View framed it (`fit_at_framed`).
pub(super) fn resting_placement(
    reflowed: bool,
    fit: (f32, f32, f32),
    area: [f32; 4],
    viewport: [f32; 2],
    [framed, start]: [[f32; 4]; 2],
    fit_at_framed: impl FnOnce() -> (f32, f32, f32),
) -> Placement {
    if reflowed {
        let (corner, edge) = (region(framed), region(start));
        return Placement { slack: [corner[0] - edge[0], corner[1] - edge[1]], zoom: fit.0 };
    }
    motion::placement(framing_of(fit_at_framed(), area, viewport), [area[0], area[1]], viewport, region(start))
}

/// Main View's projection on this frame of a dock slide from `start` to
/// `target`, the docks' edges now at `edges`, and its placement against
/// them. `fit` frames `area` beside the target docks; `from` is the
/// placement the slide began from. Shared with Graffitty through
/// `motion::dock_slide_framing`.
pub(super) fn sliding_main_projection(
    fit: (f32, f32, f32),
    area: [f32; 4],
    viewport: [f32; 2],
    [start, target, edges]: [[f32; 4]; 3],
    from: Placement,
) -> ((f32, f32, f32), Placement) {
    let content = [area[0], area[1]];
    let visual = region(edges);
    let shown = motion::dock_slide_framing(
        from,
        framing_of(fit, area, viewport),
        content,
        viewport,
        region(target),
        visual,
        motion::dock_slide_progress(start, target, edges),
    );
    (projection_of(shown, area, viewport), motion::placement(shown, content, viewport, visual))
}

impl Desktop {
    /// Before a sidebar drag offers its next width in `sync_main_size`,
    /// keep each terminal's content for the step ([`HeldPanes::capture_step`]).
    pub(super) fn capture_reflow_step(&mut self, now: Instant) {
        let Some(tab) = self.tab else { return };
        let panes: Vec<_> = self.frames.iter()
            .filter(|(id, _)| self.pane_rects.contains_key(&pane_id::address(**id)))
            .filter_map(|(&id, frame)| Some((
                id,
                frame.clone(),
                self.terminal_decorations.get(&id).cloned(),
                live_grid(self.mirrors.get(&id))?,
            )))
            .collect();
        self.held_panes.capture_step(tab, panes, now);
    }

    /// The slide's mouse stop caught `event`; `held`, `frame` and `visual`
    /// are what the frame under the pointer showed.
    pub(super) fn on_slide_scroll(&mut self, event: &ScrollEvent, held: bool, frame: [f32; 4], visual: [f32; 4], win: &mut Window, cx: &mut Context<Self>) {
        match slide_scroll(event, held, frame, visual) {
            SlideScroll::Stop => {}
            SlideScroll::Zoom => self.canvas_scroll(event, win, cx),
            SlideScroll::Defer => {
                self.keep_held_zoom(event, win);
                cx.stop_propagation();
            }
        }
    }

    /// Keeps `event` for `win` and the tab shown, behind any it kept already.
    pub(super) fn keep_held_zoom(&mut self, event: &ScrollEvent, win: &Window) {
        if let Some(tab) = self.tab {
            self.held_zooms.keep(win.window_handle().window_id(), tab, event.clone());
        }
    }

    /// Queues fresh `event` behind the zooms `win` still replays when it
    /// continues their trackpad stream (`HeldZooms::follow`); true if queued.
    /// Its frame then comes as for the replay.
    pub(super) fn follow_held_zooms(&mut self, event: &ScrollEvent, win: &mut Window) -> bool {
        let id = win.window_handle().window_id();
        let queued = self.held_zooms.follow(id, self.tab, event.clone(), continues_zoom).is_none();
        if queued {
            win.request_animation_frame();
        }
        #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
        if queued && replay_trace::on() {
            replay_trace::followed(id.as_u64(), self.tab, self.held_zooms.pending_count(id, self.tab));
        }
        queued
    }

    /// Applies, at once, every zoom `win` still has to replay: before fresh
    /// zoom input there, which then lands in order and on time (`canvas_scroll`).
    pub(super) fn flush_held_zooms(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        let id = win.window_handle().window_id();
        let zooms = self.held_zooms.flush(id, self.tab);
        #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
        let traced = (replay_trace::on() && !zooms.is_empty()).then(|| (zooms.len(), replay_trace::view(self, win)));
        for event in zooms {
            self.scroll_canvas(&event, win, cx);
        }
        #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
        if let Some((count, before)) = traced {
            replay_trace::applied("flush", id.as_u64(), self.tab, count, before, replay_trace::view(self, win), None);
        }
    }

    /// Once no frame is held, replays this frame's batch of the zooms this
    /// window kept (`HeldZooms::paced_frame`), each at the pointer where it came.
    /// The live slide starts from the frame that was on screen, so the zoom
    /// starts from it too.
    pub(super) fn replay_held_zoom(&mut self, held: bool, window: &mut Window, cx: &mut Context<Self>) {
        let id = window.window_handle().window_id();
        // A window closed with zooms kept or replaying never renders again:
        // forget it. Only checked while anything is queued.
        if !self.held_zooms.is_empty() {
            let open: Vec<WindowId> = cx.windows().iter().map(|handle| handle.window_id()).collect();
            self.held_zooms.retain_windows(|at| open.contains(at));
        }
        let batch = self.held_zooms.paced_frame(held, id, self.tab, Instant::now());
        #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
        let rendered = replay_trace::on().then(|| {
            replay_trace::render(id.as_u64(), self.tab, held, batch.len(), self.held_zooms.pending_count(id, self.tab))
        });
        // The next batch, or this one when the render came too soon, waits
        // for a later frame: ask for it. A held frame asks for its own.
        if !held && self.held_zooms.pending(id) {
            window.request_animation_frame();
        }
        if batch.is_empty() {
            return;
        }
        // Applied after this frame: only if the tab it was kept for still shows.
        let tab = self.tab;
        cx.defer_in(window, move |ui, win, cx| {
            #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
            let before = rendered.map(|at| (at, replay_trace::view(ui, win)));
            if ui.tab != tab {
                #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
                if let Some((at, view)) = before {
                    replay_trace::applied("dropped", id.as_u64(), tab, batch.len(), view, view, Some(at));
                }
                return;
            }
            for event in &batch {
                ui.scroll_canvas(event, win, cx);
            }
            #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
            if let Some((at, view)) = before {
                replay_trace::applied("apply", id.as_u64(), tab, batch.len(), view, replay_trace::view(ui, win), Some(at));
            }
        });
    }

    // Keep backdrop sampling on the live window. Capturing a second copy
    // flattens the glass and scales the scenery along with the panes.
    pub(super) fn live_dock_view(&self) -> bool {
        live_world(self.world, self.world_settings.blur_radius, self.pane_fill.a)
    }

    /// Insets `fit_projection` fits for: the docks' target reservation,
    /// during a slide too, so the final area shows at 1x.
    /// `dock_slide_projection` then moves it with the docks.
    pub(super) fn dock_view_insets(&self, width: f32, height: f32) -> [f32; 4] {
        self.docks.insets(width, height)
    }

    /// `fit`, Main View for `insets` (the docks' target), as this frame of a
    /// running dock slide shows it. Navigated views and other framings keep
    /// `fit`. A hold keeps the docks at the slide's start, so it shows the
    /// placement on screen: a reversal's capture frame keeps the panes where
    /// the slide left them.
    pub(super) fn dock_slide_projection(
        &self,
        window: &Window,
        area: [f32; 4],
        mode: framing::FrameMode,
        viewport: [f32; 2],
        insets: [f32; 4],
        fit: (f32, f32, f32),
    ) -> (f32, f32, f32) {
        let Some(slide) = self.docks.slide.as_ref() else { return fit };
        if !slides_main_projection(
            Some(slide),
            self.frames_main(),
            mode.frames_main(area, || self.frame_target(mode, area)),
        ) {
            return fit;
        }
        let shown = self.docks.shown_insets(viewport[0], viewport[1]);
        let start = slide.start_insets(shown);
        let framed = slide.on_screen_layout(shown);
        // The edges last drawn (`dock_slide_frame` runs first), so the panes
        // meet the docks exactly.
        let edges = slide.current().insets(shown);
        let from = slide.placement_from(|| {
            // Laid out for the target docks: driven by this window from the
            // toggle, or the server's reflow after a hold.
            let laid_out = self.main_area(window);
            let reflowed = (0..4).all(|i| (laid_out[i] - area[i]).abs() <= 0.5);
            resting_placement(reflowed, fit, area, viewport, [framed, start], || {
                self.fit_projection_with_insets(window, area, mode, framed)
            })
        });
        let (projection, placement) = sliding_main_projection(fit, area, viewport, [start, insets, edges], from);
        slide.showed(placement);
        projection
    }

    /// Main View's tiles on this frame of a dock slide (workspace-core
    /// `TileSlide`): their far (right, bottom) edges follow the docks' edges
    /// now, so the narrower final layout fills the area the docks still leave
    /// instead of jumping inward. The top-left stays where
    /// `dock_slide_projection` put it. `projection` is the frame's
    /// `sheet_projection` of `area`. Identity at rest, while held and off
    /// Main View. Pure geometry: every renderer draws the pane at the mapped
    /// rect (Metal and wgpu as a panel quad, DirectX 11 as the pane's own
    /// background).
    ///
    /// Same space as the projection: the workspace below the tab bar and
    /// above any bottom chrome (`chrome_height`, which includes the mobile
    /// bars), in this window's points.
    pub(super) fn dock_tile_slide(&self, window: &Window, area: [f32; 4], (scale, ox, oy): (f32, f32, f32)) -> TileSlide {
        let Some(slide) = self.docks.slide.as_ref() else { return TileSlide::none() };
        if !slide.moves_workspace() || slide.holding() || !self.frames_main() || !(scale > 0.) {
            return TileSlide::none();
        }
        let Some(layout) = self.tab.and_then(|tab| self.state.layout.tabs.get(&tab)).filter(|layout| layout.enabled) else {
            return TileSlide::none();
        };
        let viewport = window.viewport_size();
        let (w, h) = (f32::from(viewport.width).max(1.), (f32::from(viewport.height) - self.chrome_height()).max(1.));
        // The edges last drawn (`dock_slide_frame` runs first), as the projection.
        let edges = slide.current().insets(self.docks.shown_insets(w, h));
        let on_screen = main_rect([0., 0., w, h], edges);
        // Another window's area (or one not reflowed yet) keeps its tiles
        // and letterbox: only the camera scales it (`dock_slide_projection`).
        let current = sliding_area(area, (scale, ox, oy), on_screen, self.main_area(window));
        let tiles = self.pane_rects.iter()
            .filter(|(key, _)| layout.window(key).is_some_and(|w| w.in_main()))
            .map(|(_, &rect)| rect);
        TileSlide::new(area, current, tiles)
    }

    /// A pan or zoom while the docks slide in Main View: the view on screen,
    /// slide offset included, becomes a pan-only navigation, and the slide
    /// stops moving the workspace. The gesture starts where the panes are,
    /// and the offset is never applied twice (navigation, then slide).
    /// Call before a gesture reads or replaces `navigation`.
    pub(super) fn take_over_dock_slide(&mut self, win: &Window) {
        if !self.docks.slide.as_ref().is_some_and(dock::Slide::moves_workspace) {
            return;
        }
        let shown = (self.frames_main())
            .then(|| self.tab.and_then(|tab| self.tab_area(tab)))
            .flatten()
            .map(|area| (area, self.fit_projection(win, area, self.framing)));
        leave_workspace(self.docks.slide.as_mut(), &mut self.docks.freeze);
        // Off Main View the slide never moved the workspace.
        let Some((area, shown)) = shown else { return };
        let plain = self.resting_fit_projection(win, area, self.framing);
        self.navigation = self.navigation.rebased(self.framing, shown, plain).as_pan_only();
        // Ending `SlideHold::Capture` flips `docks.insets()` immediately; keep
        // `resize_anchor` on the post-takeover insets/view so the next input or
        // frame rebase does not overwrite the gesture with the pre-toggle view.
        self.record_resize_anchor(win);
    }

    /// DockVisibilityTransition for this frame: the docks' visual insets
    /// and how the workspace layer shows, while a slide lasts. `shown` is
    /// the docks' reservation while shown. `now` is the frame's time,
    /// shared with its fit.
    pub(super) fn dock_slide_frame(&mut self, window: &mut Window, shown: [f32; 4], now: Instant) -> Option<([f32; 4], Option<Shown>)> {
        let hold = self.docks.slide.as_ref().map_or(dock::SlideHold::Off, dock::Slide::hold);
        let mut visual = if shown == [0.; 4] { None } else {
            self.docks.slide.as_mut().and_then(|slide| slide.visual(shown, now))
        };
        let viewport = window.viewport_size();
        let frame = [0., self.tab_bar_height(), f32::from(viewport.width), f32::from(viewport.height) - self.chrome_height()];
        let mut held = None;
        match (visual, self.docks.freeze.take()) {
            (Some(start), Some(mut freeze)) if hold != dock::SlideHold::Off => {
                // The capture frame keeps the frame on screen, unscaled: the
                // reservation it lays out for, placed beside the docks where
                // they are (`dock_slide_projection`), also mid-slide.
                let on_screen = Scaling::new(frame, start, start);
                let capture = hold == dock::SlideHold::Capture;
                // A slow program keeps only its own tile. Ready panes and
                // the dock may move as soon as the server reflows the layout.
                let applied = || self.main_size.settled(self.main_area(window));
                match freeze.step(frame, capture, on_screen, now, applied) {
                    Step::Capture(scaling) => held = Some(Shown::Capture(scaling, freeze.image.clone())),
                    Step::Held(scaling) if freeze.image.borrow().is_some() => held = Some(Shown::Held(scaling, freeze.image.clone())),
                    Step::TimedOut => {
                        let count = HOLD_TIMEOUTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                        eprintln!("Dock slide: no layout_applied within {} ms; sliding anyway ({count} so far)", HOLD_LIMIT.as_millis());
                    }
                    // Applied, or the capture failed: move now.
                    Step::Held(_) | Step::Applied => {}
                }
                if held.is_some() {
                    self.docks.freeze = Some(freeze);
                } else if let Some(slide) = self.docks.slide.as_mut() {
                    slide.set_hold(dock::SlideHold::Off);
                    visual = slide.visual(shown, now);
                }
            }
            _ => {
                if let Some(slide) = self.docks.slide.as_mut() {
                    slide.set_hold(dock::SlideHold::Off);
                }
            }
        }
        let Some(visual) = visual else {
            self.docks.slide = None;
            return None;
        };
        window.request_animation_frame();
        // After the hold the live workspace shows unscaled: no stretch pass.
        Some((visual, held))
    }

    /// Ends a toggle's capture frame, before anything projects the sheet:
    /// the final reservation applies from here. Navigated views preserve
    /// their exact screen projection through `anchor_navigation_on_resize`,
    /// with a fallback here if a toggle arrived before the first rendered frame.
    pub(super) fn commit_dock_reservation(&mut self, window: &Window) {
        let Some(slide) = self.docks.slide.as_mut() else { return };
        if slide.holding() {
            if self.docks.freeze.as_ref().is_some_and(Freeze::taken) {
                slide.set_hold(dock::SlideHold::Wait);
            }
            return;
        }
        let frames_main = self.frames_main();
        let Some(slide) = self.docks.slide.as_ref() else { return };
        if !should_fallback_rebase_dock_toggle(
            slide,
            frames_main,
            self.fit_motion.is_some(),
            self.fit_requested,
            self.resize_anchor.is_some(),
        ) {
            return;
        }
        let Some(area) = self.tab.and_then(|t| self.tab_area(t)) else { return };
        let viewport = window.viewport_size();
        let w = f32::from(viewport.width).max(1.);
        let h = (f32::from(viewport.height) - self.chrome_height()).max(1.);
        let new_insets = self.docks.insets(w, h);
        let old_insets = if self.docks.hidden { self.docks.shown_insets(w, h) } else { [0.; 4] };
        if old_insets == new_insets {
            return;
        }
        let old_fit = self.fit_projection_with_insets(window, area, self.framing, old_insets);
        let old_view = self.navigation.project(old_fit.0, old_fit.1, old_fit.2);
        let new_fit = self.fit_projection_with_insets(window, area, self.framing, new_insets);
        self.navigation = self.navigation.rebased(self.framing, old_view, new_fit);
        self.magnet.release();
        if let Some(tab) = self.tab {
            self.adaptive.hold_docks(tab, old_view, old_insets);
            self.main_size.hold_layout(true, old_insets, Some(tab));
        }
    }
}

/// Test-only trace of the held-zoom replay for `tests/gpui/dock_toggle_probe.py`
/// (`GRAFFITTY_TEST_DOCK_TOGGLE`), to stderr (`app.log`). Lines start
/// `DOCK_REPLAY` and carry ids, counts, times in ms from the first traced
/// render, and the sheet projection `(scale, x, y)`: no names, paths or text.
///
/// - `render`: every render of a window with zooms kept or replaying, or
///   taking a batch: `held`, `batch` taken, `pending` after it, and the time
///   since that window's previous render and previous batch.
/// - `apply` / `dropped`: a batch applied after its render (or dropped for
///   another tab), the view before and after, and `after_render`.
/// - `flush`: fresh zoom input applied the rest at once.
/// - `follow`: fresh input queued behind the replay.
#[cfg(all(target_os = "macos", feature = "terminal-bench"))]
mod replay_trace {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::sync::OnceLock;
    use std::time::Instant;

    fn epoch() -> Option<Instant> {
        static EPOCH: OnceLock<Option<Instant>> = OnceLock::new();
        *EPOCH.get_or_init(|| std::env::var_os("GRAFFITTY_TEST_DOCK_TOGGLE").is_some().then(Instant::now))
    }

    /// Tracing is on for this process; checked once.
    pub(super) fn on() -> bool {
        epoch().is_some()
    }

    fn ms(at: Instant) -> f64 {
        epoch().map_or(0., |epoch| at.saturating_duration_since(epoch).as_secs_f64() * 1000.)
    }

    fn gap(gap: Option<f64>) -> String {
        gap.map_or_else(|| "-".into(), |ms| format!("{ms:.3}"))
    }

    fn tab(tab: Option<u64>) -> String {
        tab.map_or_else(|| "-".into(), |tab| tab.to_string())
    }

    thread_local! {
        /// Per window id: its previous render and the render of its previous batch.
        static LAST: RefCell<HashMap<u64, (Option<Instant>, Option<Instant>)>> = RefCell::new(HashMap::new());
    }

    /// One render of `window`; prints only when zooms are kept, replaying
    /// or taken. Returns the render's time for its `apply` line.
    pub(super) fn render(window: u64, shown: Option<u64>, held: bool, batch: usize, pending: usize) -> Instant {
        let now = Instant::now();
        let since = |at: Option<Instant>| at.map(|at| now.saturating_duration_since(at).as_secs_f64() * 1000.);
        let (render, last_batch) = LAST.with_borrow_mut(|last| {
            let entry = last.entry(window).or_default();
            let gaps = (since(entry.0), since(entry.1));
            entry.0 = Some(now);
            if batch > 0 {
                entry.1 = Some(now);
            }
            gaps
        });
        if batch > 0 || pending > 0 {
            eprintln!(
                "DOCK_REPLAY render t={:.3} window={window} tab={} held={held} batch={batch} pending={pending} since_render={} since_batch={}",
                ms(now),
                tab(shown),
                gap(render),
                gap(last_batch),
            );
        }
        now
    }

    /// The sheet projection shown for the active tab.
    pub(super) fn view(ui: &crate::Desktop, win: &gpui::Window) -> Option<(f32, f32, f32)> {
        ui.tab.and_then(|tab| ui.tab_area(tab)).map(|area| ui.sheet_projection(win, area))
    }

    pub(super) fn applied(
        what: &str,
        window: u64,
        shown: Option<u64>,
        events: usize,
        before: Option<(f32, f32, f32)>,
        after: Option<(f32, f32, f32)>,
        rendered: Option<Instant>,
    ) {
        let now = Instant::now();
        let view = |view: Option<(f32, f32, f32)>| view.map_or_else(|| "-".into(), |(s, x, y)| format!("{s:.5},{x:.2},{y:.2}"));
        let after_render = rendered.map(|at| now.saturating_duration_since(at).as_secs_f64() * 1000.);
        eprintln!(
            "DOCK_REPLAY {what} t={:.3} window={window} tab={} events={events} view={}->{} after_render={}",
            ms(now),
            tab(shown),
            view(before),
            view(after),
            gap(after_render),
        );
    }

    pub(super) fn followed(window: u64, shown: Option<u64>, pending: usize) {
        eprintln!("DOCK_REPLAY follow t={:.3} window={window} tab={} pending={pending}", ms(Instant::now()), tab(shown));
    }
}

#[cfg(test)]
mod tests {
    use super::{leave_workspace, main_rect, premultiplied, sliding_area, Freeze, HeldPanes, LiveGrid, Scaling, Step, HOLD_LIMIT, REPAINT_LIMIT, STEP_LIMIT};
    use graffitty_protocol::Frame;
    use graffitty_workspace_core::slide_content::Grid;
    use std::rc::Rc;
    use std::time::{Duration, Instant};

    const FRAME: [f32; 4] = [0., 32., 1000., 600.];
    const SHOWN: [f32; 4] = [200., 0., 0., 100.];
    const STEP: Duration = Duration::from_millis(16);

    /// gpworld7 main-show (dock-toggle.json frame 2, points): the layout is
    /// for the shown sidebar ([308, 42, 973, 723] beside 308 px of docks)
    /// while the docks' edges are only 42 px in. Its top-left rides the
    /// docks' corner; the tile's right edge stayed at 42 + 965 = 1007 of a
    /// 1281 px window (the 616 device-px jump inward). Mapped, it stays 8 px
    /// (the layout's padding) inside the window's edge and its left is kept.
    #[test]
    fn sliding_tiles_keep_the_far_edges_at_the_docks() {
        use graffitty_workspace_core::tile_slide::TileSlide;
        let (area, window) = ([308., 42., 973., 723.], [0., 0., 1281., 759.]);
        let tile = [316., 50., 957., 707.];
        // At rest the projection draws `area` where the docks leave it.
        let rest = (1., 308., 0.);
        let at_rest = sliding_area(area, rest, main_rect(window, [308., 0., 0., 36.]), area);
        assert!(at_rest.iter().zip(area).all(|(a, b)| (a - b).abs() < 1e-3), "{at_rest:?}");
        assert!(TileSlide::new(area, at_rest, [tile]).tile(tile).iter().zip(tile).all(|(a, b)| (a - b).abs() < 1e-3));
        // Two frames into the slide: drawn from the docks' corner (42, 0).
        let moving = (1., 42., 0.);
        let edges = [42., 0., 0., 4.909];
        let current = sliding_area(area, moving, main_rect(window, edges), area);
        let shown = TileSlide::new(area, current, [tile]).tile(tile);
        let screen = |x: f32| moving.1 + (x - area[0]) * moving.0;
        assert!((screen(shown[0]) - (42. + 8.)).abs() < 1e-3, "left kept at the docks' corner: {shown:?}");
        assert!((screen(shown[0] + shown[2]) - (1281. - 8.)).abs() < 1e-3, "right edge at the window's: {shown:?}");
        let bottom = moving.2 + (shown[1] + shown[3] - area[1]) * moving.0;
        assert!((bottom - (759. - 4.909 - 8.)).abs() < 1e-3, "bottom edge at the band's: {shown:?}");
        // Zoomed (a scaled Main View), the same edges in canvas units.
        let zoomed = (0.5, 42., 10.);
        let current = sliding_area(area, zoomed, main_rect(window, edges), area);
        let shown = TileSlide::new(area, current, [tile]).tile(tile);
        let right = zoomed.1 + (shown[0] + shown[2] - area[0]) * zoomed.0;
        assert!((right - (1281. - 8. * zoomed.0)).abs() < 1e-3, "{right}");
    }

    /// t286: a tab switch while Cmd+B held its capture left the hold and the
    /// old tab's image alive: the new tab waited for the old tab's
    /// `layout_applied` (or HOLD_LIMIT) under that image.
    fn grid_frame(columns: u16, rows: u16) -> Rc<Frame> {
        Rc::new(Frame {
            columns, rows, foreground: "#ffffff".into(), background: "#000000".into(), title: String::new(),
            exited: false, font_size: 16, cursor: vec![], cursor_color: None, cursor_style: 0,
            input_modes: vec![], kitty_keys: 0, lines: vec![],
        })
    }

    /// A full-screen program's grid, as the TUI fixture's.
    fn live(columns: u16, rows: u16, resizes: u64, drawn_since_resize: bool) -> LiveGrid {
        LiveGrid { grid: Grid { columns, rows }, resizes, drawn_since_resize, needs_repaint: true }
    }

    /// A silent pane on the primary screen (`sleep`, `cat`, a log): it
    /// never writes after a resize, and needs not: the terminal reflowed it.
    #[test]
    fn a_silent_shell_never_holds_the_slide_or_its_landing() {
        let silent = |columns, rows, resizes| LiveGrid { needs_repaint: false, ..live(columns, rows, resizes, false) };
        let mut held = HeldPanes::default();
        held.capture(7, [(1, grid_frame(93, 29), None, silent(93, 29, 2)), (2, grid_frame(124, 31), None, silent(124, 31, 4))]);
        let resized = |id: u64| Some(if id == 1 { silent(124, 31, 3) } else { silent(93, 29, 5) });
        let now = Instant::now();
        held.advance(Some(7), true, now, resized);
        assert!(held.shown(1).is_none() && held.shown(2).is_none(), "both live during motion");
        assert!(!held.advance(Some(7), false, now + Duration::from_millis(16), resized), "landed: nothing waits");
        assert!(held.shown(2).is_none());
    }

    #[test]
    fn a_shrinking_grid_shows_its_first_complete_repaint_mid_slide() {
        let mut held = HeldPanes::default();
        let shown = grid_frame(124, 31);
        held.capture(7, [(1, shown.clone(), None, live(124, 31, 3, true))]);
        let now = Instant::now();
        let step = Duration::from_millis(16);
        // The hold: the server's resize has not arrived.
        assert!(!held.advance(Some(7), true, now, |_| Some(live(124, 31, 3, true))));
        assert!(held.shown(1).is_none(), "nothing shrank yet: the live grid is the one shown");
        // The resize is in; the repaint follows mid-slide.
        let resized = live(93, 29, 4, false);
        held.advance(Some(7), true, now + step, |_| Some(resized));
        assert!(held.shown(1).is_some_and(|(frame, _)| Rc::ptr_eq(frame, &shown)));
        let repainted = live(93, 29, 4, true);
        held.advance(Some(7), true, now + step * 2, |_| Some(repainted));
        assert!(held.shown(1).is_none(), "the 93-column repaint is ready before landing");
        // Landed and repainted: the live grid from this frame.
        assert!(!held.advance(Some(7), false, now + step * 3, |_| Some(repainted)));
        assert!(held.shown(1).is_none());
    }

    /// A sidebar drag reflows mid-drag (`capture_reflow_step`). The TUI's
    /// server resize alone would show blank or garbled rows until its
    /// SIGWINCH repaint: it keeps its content until then. The shell's
    /// reflow is final and shows at once; nothing shows before a resize.
    #[test]
    fn a_reflow_step_keeps_a_tui_until_it_repaints_and_a_shell_live() {
        let shell = |columns, rows, resizes| LiveGrid { needs_repaint: false, ..live(columns, rows, resizes, false) };
        let mut held = HeldPanes::default();
        let tui = grid_frame(124, 31);
        let now = Instant::now();
        held.capture_step(7, [(1, tui.clone(), None, live(124, 31, 3, true)), (2, grid_frame(124, 31), None, shell(124, 31, 5))], now);
        let before = |id: u64| Some(if id == 1 { live(124, 31, 3, true) } else { shell(124, 31, 5) });
        assert!(held.advance(Some(7), false, now, before), "the step's resize is awaited");
        assert!(held.shown(1).is_none() && held.shown(2).is_none(), "before the resize the live grid is the same content");
        let resized = |id: u64| Some(if id == 1 { live(100, 31, 4, false) } else { shell(100, 31, 6) });
        assert!(held.advance(Some(7), false, now + STEP, resized));
        assert!(held.shown(1).is_some_and(|(frame, _)| Rc::ptr_eq(frame, &tui)), "the TUI waits for its repaint");
        assert!(held.shown(2).is_none(), "the shell's reflow shows live");
        let repainted = |id: u64| Some(if id == 1 { live(100, 31, 4, true) } else { shell(100, 31, 6) });
        assert!(!held.advance(Some(7), false, now + STEP * 2, repainted), "nothing waits");
        assert!(held.shown(1).is_none());
    }

    /// A TUI that has not repainted by the next step keeps the content it
    /// showed (never its half-resized grid in between), and the hold ends
    /// `STEP_LIMIT` after it began, however many steps follow.
    #[test]
    fn a_reflow_step_hold_carries_across_steps_and_is_bounded() {
        let mut held = HeldPanes::default();
        let first = grid_frame(124, 31);
        let now = Instant::now();
        held.capture_step(7, [(1, first.clone(), None, live(124, 31, 3, true))], now);
        held.advance(Some(7), false, now + STEP, |_| Some(live(100, 31, 4, false)));
        assert!(held.shown(1).is_some());
        let later = now + STEP_LIMIT / 2;
        held.capture_step(7, [(1, grid_frame(100, 31), None, live(100, 31, 4, false))], later);
        assert!(held.advance(Some(7), false, later, |_| Some(live(100, 31, 4, false))));
        assert!(held.shown(1).is_some_and(|(frame, _)| Rc::ptr_eq(frame, &first)), "the next step keeps what shows");
        assert!(held.advance(Some(7), false, later + STEP, |_| Some(live(80, 31, 5, false))));
        assert!(held.shown(1).is_some_and(|(frame, _)| Rc::ptr_eq(frame, &first)));
        assert!(!held.advance(Some(7), false, now + STEP_LIMIT, |_| Some(live(80, 31, 5, false))), "bounded from the first step");
        assert!(held.shown(1).is_none(), "a program that never repaints shows its live grid");
        // A Cmd+B slide's capture after a step uses the slide's rules again.
        held.capture_step(7, [(1, grid_frame(80, 31), None, live(80, 31, 5, true))], now);
        held.capture(7, [(1, grid_frame(80, 31), None, live(80, 31, 5, true))]);
        held.advance(Some(7), true, now, |_| Some(live(60, 31, 6, false)));
        assert!(held.shown(1).is_some(), "a shrinking slide holds while it moves");
    }

    #[test]
    fn a_reflow_step_covers_a_shell_s_clear_until_its_prompt_returns() {
        // The mirror's primary screen: reflowed (no repaint needed), emptied
        // by the clear (repaint needed, not drawn), drawn again.
        let reflowed = |columns, resizes| LiveGrid { needs_repaint: false, ..live(columns, 31, resizes, false) };
        let cleared = |columns, resizes| live(columns, 31, resizes, false);
        let redrawn = |columns, resizes| LiveGrid { needs_repaint: false, ..live(columns, 31, resizes, true) };
        let mut held = HeldPanes::default();
        let prompt = grid_frame(124, 31);
        let now = Instant::now();
        held.capture_step(7, [(1, prompt.clone(), None, redrawn(124, 5))], now);
        assert!(!held.advance(Some(7), false, now + STEP, |_| Some(reflowed(100, 6))), "a reflow needs no wait");
        assert!(held.shown(1).is_none(), "the reflow shows live at the new width");
        assert!(held.advance(Some(7), false, now + STEP * 2, |_| Some(cleared(100, 6))), "draw to the limit");
        assert!(held.shown(1).is_some_and(|(frame, _)| Rc::ptr_eq(frame, &prompt)), "the clear never shows blank");
        assert!(!held.advance(Some(7), false, now + STEP * 3, |_| Some(redrawn(100, 6))));
        assert!(held.shown(1).is_none(), "the redrawn prompt shows at once");
        // Once drawn, a later clear at the same size is the shell's own.
        assert!(!held.advance(Some(7), false, now + STEP * 4, |_| Some(cleared(100, 6))));
        assert!(held.shown(1).is_none());
    }

    /// The next drag step during the clear keeps the prompt, not the blank
    /// grid; a clear that stays (`clear` typed mid-drag, or no redraw)
    /// shows `STEP_LIMIT` after the hold began. A clear without a resize
    /// never holds.
    #[test]
    fn a_shell_s_clear_hold_carries_across_steps_and_is_bounded() {
        let cleared = |columns, resizes| live(columns, 31, resizes, false);
        let redrawn = |columns, resizes| LiveGrid { needs_repaint: false, ..live(columns, 31, resizes, true) };
        let mut held = HeldPanes::default();
        let prompt = grid_frame(124, 31);
        let now = Instant::now();
        held.capture_step(7, [(1, prompt.clone(), None, redrawn(124, 5))], now);
        held.advance(Some(7), false, now + STEP, |_| Some(cleared(100, 6)));
        assert!(held.shown(1).is_some());
        let later = now + STEP_LIMIT / 2;
        held.capture_step(7, [(1, grid_frame(100, 31), None, cleared(100, 6))], later);
        assert!(held.advance(Some(7), false, later + STEP, |_| Some(cleared(90, 7))));
        assert!(held.shown(1).is_some_and(|(frame, _)| Rc::ptr_eq(frame, &prompt)), "the next step keeps the prompt");
        assert!(!held.advance(Some(7), false, now + STEP_LIMIT, |_| Some(cleared(90, 7))), "bounded from the first step");
        assert!(held.shown(1).is_none(), "a clear that stays shows");
        // No resize: the screen the shell cleared is its own content.
        held.capture_step(7, [(1, prompt.clone(), None, redrawn(90, 7))], now);
        held.advance(Some(7), false, now + STEP, |_| Some(cleared(90, 7)));
        assert!(held.shown(1).is_none());
    }

    #[test]
    fn a_landed_pane_waits_for_its_program_at_most_the_hold_limit() {
        let mut held = HeldPanes::default();
        held.capture(7, [(1, grid_frame(124, 31), None, live(124, 31, 0, true))]);
        let now = Instant::now();
        let resized = live(93, 29, 1, false);
        assert!(held.advance(Some(7), false, now, |_| Some(resized)), "landed, waiting: keep drawing");
        assert!(held.shown(1).is_some());
        assert!(held.advance(Some(7), false, now + REPAINT_LIMIT / 2, |_| Some(resized)));
        assert!(!held.advance(Some(7), false, now + REPAINT_LIMIT, |_| Some(resized)));
        assert!(held.shown(1).is_none(), "a program that never repaints shows the reflowed grid");
    }

    #[test]
    fn a_slow_growing_terminal_does_not_delay_another_pane() {
        let mut held = HeldPanes::default();
        held.capture(7, [(1, grid_frame(93, 29), None, live(93, 29, 5, true)), (2, grid_frame(40, 29), None, live(40, 29, 2, true))]);
        held.advance(Some(7), true, Instant::now(), |id| Some(if id == 1 {
            live(124, 31, 6, false)
        } else {
            live(60, 31, 3, true)
        }));
        assert!(held.shown(1).is_some() && held.shown(2).is_none());
        let now = Instant::now();
        held.advance(Some(7), false, now, |_| Some(live(124, 31, 6, false)));
        assert!(held.fill_edges(1, false), "fill the wider tile through the landed hold");
        held.advance(Some(7), false, now + STEP, |_| Some(live(124, 31, 6, true)));
        assert!(!held.fill_edges(1, false));
    }

    /// Cmd+B twice quickly: the grid goes 124 -> 93 -> 124 columns. Back at
    /// its captured size, the live grid is the 93-column repaint until the
    /// program repaints again, so the pane keeps the 124-column content. An
    /// idle program never repaints: landed, the wait still ends at REPAINT_LIMIT
    /// with frames requested until then.
    #[test]
    fn a_grid_resized_away_and_back_keeps_its_content_until_repainted() {
        let mut held = HeldPanes::default();
        let wide = grid_frame(124, 31);
        let now = Instant::now();
        let step = Duration::from_millis(16);
        held.capture(7, [(1, wide.clone(), None, live(124, 31, 3, true))]);
        held.advance(Some(7), true, now, |_| Some(live(93, 29, 4, false)));
        assert!(held.shown(1).is_some_and(|(frame, _)| Rc::ptr_eq(frame, &wide)));
        // Reversed: the screen shows the kept 124-column content.
        held.capture(7, [(1, grid_frame(93, 29), None, live(93, 29, 4, false))]);
        let back = live(124, 31, 5, false);
        held.advance(Some(7), true, now + step, |_| Some(back));
        assert!(held.shown(1).is_some_and(|(frame, _)| Rc::ptr_eq(frame, &wide)), "never the 93-column repaint");
        assert!(held.advance(Some(7), false, now + step * 2, |_| Some(back)), "landed, waiting: keep drawing");
        assert!(held.shown(1).is_some());
        assert!(!held.advance(Some(7), false, now + step * 2 + REPAINT_LIMIT, |_| Some(back)), "no frame requested after");
        assert!(held.shown(1).is_none(), "the idle program's grid shows once the wait ends");
        // A repaint ends it at once, also before landing.
        let mut held = HeldPanes::default();
        held.capture(7, [(1, wide.clone(), None, live(124, 31, 3, true))]);
        held.advance(Some(7), true, now, |_| Some(live(124, 31, 5, false)));
        assert!(held.shown(1).is_some(), "resized away and back before a frame drew the size in between");
        held.advance(Some(7), true, now + step, |_| Some(live(124, 31, 5, true)));
        assert!(held.shown(1).is_none());
    }

    /// A pane closed, or another tab or session presented, drops its kept
    /// content; nothing stays to draw over a pane that comes back.
    #[test]
    fn kept_content_goes_with_its_pane_and_tab() {
        let mut held = HeldPanes::default();
        let now = Instant::now();
        held.capture(7, [(1, grid_frame(124, 31), None, live(124, 31, 0, true)), (2, grid_frame(124, 31), None, live(124, 31, 0, true))]);
        held.advance(Some(7), true, now, |id| (id == 1).then(|| live(93, 29, 1, false)));
        assert!(held.shown(1).is_some() && held.shown(2).is_none(), "pane 2 closed mid-slide");
        held.advance(Some(7), true, now, |_| Some(live(93, 29, 1, false)));
        assert!(held.shown(2).is_none(), "a pane back under the same id shows live");
        assert!(!held.advance(None, false, now, |_| Some(live(93, 29, 1, false))), "no tab presented");
        held.advance(Some(7), true, now, |_| Some(live(93, 29, 1, false)));
        assert!(held.shown(1).is_none(), "the session left: the content went with it");
    }

    /// 3D or glass (`live_dock_view`): the slide never holds the world, so a
    /// growing grid moves before its program repaints. The pane keeps the
    /// content it showed, never the cleared or half-drawn grid (tui10's
    /// delayed clear), and shows live from the program's repaint.
    #[test]
    fn a_live_world_keeps_a_growing_grid_content_until_its_program_draws() {
        let mut held = HeldPanes::default();
        let narrow = grid_frame(93, 29);
        held.capture(7, [(1, narrow.clone(), None, live(93, 29, 5, true))]);
        let now = Instant::now();
        let step = Duration::from_millis(16);
        // No hold: the docks move from the first frame, the resize still due.
        held.advance(Some(7), true, now, |_| Some(live(93, 29, 5, true)));
        assert!(held.shown(1).is_none(), "nothing resized: the live grid is the content");
        held.advance(Some(7), true, now + step, |_| Some(live(124, 31, 6, false)));
        assert!(held.shown(1).is_some_and(|(frame, _)| Rc::ptr_eq(frame, &narrow)), "resized, not repainted");
        held.advance(Some(7), true, now + step * 2, |_| Some(live(124, 31, 6, true)));
        assert!(held.shown(1).is_none(), "the repaint shows while the tile still grows");
        // Landing before the repaint keeps the content at most REPAINT_LIMIT.
        let mut held = HeldPanes::default();
        held.capture(7, [(1, narrow.clone(), None, live(93, 29, 5, true))]);
        assert!(held.advance(Some(7), false, now, |_| Some(live(124, 31, 6, false))));
        assert!(held.shown(1).is_some());
        assert!(!held.advance(Some(7), false, now + REPAINT_LIMIT, |_| Some(live(124, 31, 6, false))));
        assert!(held.shown(1).is_none(), "a program that never repaints shows its resized grid");
    }

    #[test]
    fn kept_content_belongs_to_its_tab() {
        let mut held = HeldPanes::default();
        held.capture(7, [(1, grid_frame(124, 31), None, live(124, 31, 0, true))]);
        held.advance(Some(8), true, Instant::now(), |_| Some(live(93, 29, 1, false)));
        held.advance(Some(7), true, Instant::now(), |_| Some(live(93, 29, 1, false)));
        assert!(held.shown(1).is_none(), "another tab presented: the kept content is gone");
    }

    #[test]
    fn a_reversal_keeps_the_last_complete_repaint() {
        for painted in [false, true] {
            let mut held = HeldPanes::default();
            let wide = grid_frame(124, 31);
            let narrow = grid_frame(93, 29);
            held.capture(7, [(1, wide.clone(), None, live(124, 31, 0, true))]);
            let between = live(93, 29, 1, painted);
            held.advance(Some(7), true, Instant::now(), |_| Some(between));
            held.capture(7, [(1, narrow.clone(), None, between)]);
            held.advance(Some(7), true, Instant::now(), |_| Some(live(124, 31, 2, false)));
            let expected = if painted { &narrow } else { &wide };
            assert!(held.shown(1).is_some_and(|(frame, _)| Rc::ptr_eq(frame, expected)));
        }
    }

    #[test]
    fn leaving_the_workspace_ends_its_hold_and_image() {
        use crate::dock::{Slide, SlideHold, SlideStart};
        let now = Instant::now();
        for hold in [SlideHold::Capture, SlideHold::Wait] {
            let mut slide = Slide::new(false, SlideStart::Collapsed, hold, true);
            let mut freeze = Some(Freeze::default());
            assert_eq!(slide.visual(SHOWN, now), Some([0.; 4]), "held at the start");
            leave_workspace(Some(&mut slide), &mut freeze);
            assert!(freeze.is_none(), "no image of the old tab is kept");
            assert_eq!(slide.hold(), SlideHold::Off);
            assert!(!slide.moves_workspace(), "the new tab keeps its own view");
            assert_eq!(slide.visual(SHOWN, now), Some([0.; 4]), "the docks start from where they are");
            let later = slide.visual(SHOWN, now + STEP * 4).expect("still sliding");
            assert!(later[0] > 0., "the docks move without the old tab's layout_applied: {later:?}");
        }
        let mut freeze = Some(Freeze::default());
        leave_workspace(None, &mut freeze);
        assert!(freeze.is_none(), "a capture without a slide goes too");
    }

    #[test]
    fn release_for_fit_clears_dock_hold_only_when_leaving_main_view() {
        use super::{owns_workspace_reflow, release_for_fit};
        use crate::dock::{Slide, SlideHold, SlideStart};
        let now = Instant::now();
        for hold in [SlideHold::Capture, SlideHold::Wait, SlideHold::Off] {
            let mut slide = Slide::new(true, SlideStart::Shown, hold, true);
            let mut freeze = (hold != SlideHold::Off).then(Freeze::default);
            assert!(owns_workspace_reflow(Some(&slide)));
            // Staying in Main View preserves the active dock slide and freeze.
            assert!(!release_for_fit(true, Some(&mut slide), &mut freeze));
            assert_eq!(slide.hold(), hold);
            assert!(slide.moves_workspace());
            assert_eq!(freeze.is_some(), hold != SlideHold::Off);

            // Leaving Main View clears the freeze, hold, and workspace ownership immediately.
            assert!(release_for_fit(false, Some(&mut slide), &mut freeze));
            assert!(freeze.is_none());
            assert_eq!(slide.hold(), SlideHold::Off);
            assert!(!slide.moves_workspace());
            assert!(!owns_workspace_reflow(Some(&slide)));
            assert_eq!(slide.visual(SHOWN, now), Some(SHOWN));
            let moved = slide.visual(SHOWN, now + STEP * 4).expect("docks still slide");
            assert!(moved[0] < SHOWN[0], "docks slide on their own after fit leaves Main: {moved:?}");
        }
        let mut panel_only = Slide::new(true, SlideStart::Shown, SlideHold::Off, false);
        let mut freeze = None;
        assert!(!owns_workspace_reflow(Some(&panel_only)));
        assert!(!release_for_fit(false, Some(&mut panel_only), &mut freeze));
        assert!(!owns_workspace_reflow(None));
    }

    /// Releasing a workspace-owning dock hold (`Capture` or `Wait`, where
    /// `Slide::visual` has not started `began` so `slide.fresh()` stays true)
    /// via a fit that leaves Main View without setting `fit_requested` (e.g.
    /// `pane.inspect` on a non-Main pane or `Overview`, which drops
    /// `resize_anchor`) must never trigger `commit_dock_reservation`'s
    /// pre-first-frame rebase fallback.
    #[test]
    fn released_dock_hold_never_triggers_commit_dock_reservation_fallback() {
        use super::{release_for_fit, should_fallback_rebase_dock_toggle};
        use crate::dock::{Slide, SlideHold, SlideStart};

        let now = Instant::now();
        for (hidden, start) in [(true, SlideStart::Shown), (false, SlideStart::Collapsed)] {
            for hold in [SlideHold::Capture, SlideHold::Wait] {
                let mut slide = Slide::new(hidden, start, hold, true);
                let mut freeze = Some(Freeze::default());
                // While held, `visual` returns the start insets without setting `began`.
                assert_eq!(slide.visual(SHOWN, now), Some(start.insets(SHOWN)));
                assert!(slide.fresh());

                // Non-Main `fit_view` releases workspace ownership and clears `resize_anchor`.
                assert!(release_for_fit(false, Some(&mut slide), &mut freeze));
                assert!(freeze.is_none());
                assert_eq!(slide.hold(), SlideHold::Off);
                assert!(!slide.moves_workspace());
                assert!(slide.fresh());
                assert!(slide.workspace_released());

                // Even with `fit_requested == false` and `resize_anchor == None`,
                // `commit_dock_reservation` must not rebase onto pre-toggle insets.
                assert!(!should_fallback_rebase_dock_toggle(&slide, false, false, false, false));

                // Docks still slide smoothly on their own afterward.
                assert_eq!(slide.visual(SHOWN, now), Some(start.insets(SHOWN)));
                assert!(!slide.fresh());
                let moved = slide.visual(SHOWN, now + STEP * 4).expect("docks still slide");
                if hidden {
                    assert!(moved[0] < SHOWN[0], "docks finish hiding: {moved:?}");
                } else {
                    assert!(moved[0] > 0., "docks finish showing: {moved:?}");
                }
            }

            // Control: a genuine panel-only toggle before the first rendered frame still rebases.
            let mut panel_only = Slide::new(hidden, start, SlideHold::Off, false);
            assert!(!panel_only.workspace_released());
            assert!(should_fallback_rebase_dock_toggle(&panel_only, false, false, false, false));
            assert!(!should_fallback_rebase_dock_toggle(&panel_only, true, false, false, false));
            assert!(!should_fallback_rebase_dock_toggle(&panel_only, false, true, false, false));
            assert!(!should_fallback_rebase_dock_toggle(&panel_only, false, false, true, false));
            assert!(!should_fallback_rebase_dock_toggle(&panel_only, false, false, false, true));
            let _ = panel_only.visual(SHOWN, now);
            assert!(!should_fallback_rebase_dock_toggle(&panel_only, false, false, false, false));
        }
    }

    /// Cmd+B and a sidebar fold choose alike: a live world never holds or
    /// keeps an image, even over one a flat world took; a flat one captures,
    /// and again while held keeps that image.
    #[test]
    fn a_live_world_slide_never_holds_the_world() {
        use crate::dock::SlideHold;
        let mut freeze = None;
        assert_eq!(super::slide_hold(false, &mut freeze), SlideHold::Off);
        assert!(freeze.is_none());
        assert_eq!(super::slide_hold(true, &mut freeze), SlideHold::Capture);
        assert!(freeze.as_ref().is_some_and(|f| !f.taken()));
        assert_eq!(super::slide_hold(true, &mut freeze), SlideHold::Capture, "not taken yet: capture again");
        let t = Instant::now();
        let on_screen = Scaling::new(FRAME, SHOWN, SHOWN);
        freeze.as_mut().unwrap().step(FRAME, true, on_screen, t, never);
        assert!(freeze.as_ref().is_some_and(Freeze::taken));
        assert_eq!(super::slide_hold(true, &mut freeze), SlideHold::Wait, "the image on screen stays");
        assert_eq!(super::slide_hold(false, &mut freeze), SlideHold::Off);
        assert!(freeze.is_none(), "no image over a live world");
    }

    /// Prompt 357: Cmd+B must not flatten pane glass or freeze a 3D world
    /// into a captured image. Only an opaque or unblurred flat world captures.
    #[test]
    fn glass_and_3d_worlds_slide_live() {
        use crate::framing::World;
        assert!(super::live_world(World::Flat3D, 0., 1.), "a 3D world stays live");
        assert!(super::live_world(World::Flat2D, 12., 0.8), "pane glass stays live");
        assert!(!super::live_world(World::Flat2D, 12., 1.), "opaque panes show no glass");
        assert!(!super::live_world(World::Flat2D, 0., 0.8), "no blur: nothing samples the window");
        let mut freeze = None;
        let resting = !super::live_world(World::Flat2D, 12., 0.8);
        assert_eq!(super::slide_hold(resting, &mut freeze), crate::dock::SlideHold::Off);
        assert!(freeze.is_none(), "no capture over glass");
    }

    #[test]
    fn main_rect_matches_reference() {
        assert_eq!(main_rect([0., 32., 1280., 688.], [228., 0., 0., 36.]), [228., 32., 1052., 652.]);
        // Never collapses below one point.
        assert_eq!(main_rect([0., 0., 100., 100.], [80., 40., 0., 0.]), [80., 0., 1., 100.]);
    }

    /// dock_slide_gesture_test: mid-slide, a zoom over the workspace between
    /// the moving docks passes the mouse stop; a plain scroll and one over
    /// the moving docks do not. Behind a held frame the zoom waits instead of
    /// being lost, and only a zoom waits.
    #[test]
    fn a_zoom_between_the_moving_docks_passes_the_slide_s_mouse_stop() {
        use super::SlideScroll::{Defer, Stop, Zoom};
        use gpui::{point, px, Modifiers, ScrollDelta, ScrollEvent, ScrollSource, TouchPhase};
        let command = Modifiers { platform: cfg!(target_os = "macos"), control: !cfg!(target_os = "macos"), ..Default::default() };
        let scroll = |x: f32, modifiers: Modifiers, touch_phase: TouchPhase| ScrollEvent {
            position: point(px(x), px(300.)),
            delta: ScrollDelta::Lines(point(0., 1.)),
            modifiers,
            touch_phase,
            source: ScrollSource::Pointer,
        };
        // The sidebar's edge on screen, halfway out.
        let visual = [100., 0., 0., 50.];
        let action = |event: &ScrollEvent, held| super::slide_scroll(event, held, FRAME, visual);
        for phase in [TouchPhase::Unphased, TouchPhase::Moved] {
            for held in [false, true] {
                let insets = [100., 75., 0., 50.];
                let hit = |x| super::slide_scroll(&scroll(x, command, phase), held, FRAME, insets);
                assert_eq!(hit(99.), Stop);
                assert_eq!(hit(100.), if held { Defer } else { Zoom });
                assert_eq!(hit(924.), if held { Defer } else { Zoom });
                assert_eq!(hit(925.), Stop);
            }
        }
        let wheel = scroll(600., command, TouchPhase::Unphased);
        assert_eq!(action(&wheel, false), Zoom, "Cmd+wheel over the workspace");
        assert_eq!(action(&scroll(600., command, TouchPhase::Moved), false), Zoom, "Cmd+trackpad scroll over the workspace");
        assert_eq!(action(&scroll(100., command, TouchPhase::Unphased), false), Zoom, "at the docks' edge on screen");
        assert_eq!(action(&scroll(99., command, TouchPhase::Unphased), false), Stop, "over the moving sidebar");
        assert_eq!(action(&scroll(600., Modifiers::default(), TouchPhase::Unphased), false), Stop, "a plain wheel");
        let below = ScrollEvent { position: point(px(600.), px(FRAME[1] + FRAME[3] - visual[3])), ..wheel.clone() };
        assert_eq!(action(&below, false), Stop, "over the moving status bar");
        // A held frame: the same zoom waits; what stops still stops.
        assert_eq!(action(&wheel, true), Defer, "Cmd+wheel behind a held frame");
        assert_eq!(action(&scroll(600., command, TouchPhase::Moved), true), Defer, "Cmd+trackpad scroll behind a held frame");
        assert_eq!(action(&scroll(99., command, TouchPhase::Unphased), true), Stop, "over the docks behind a held frame");
        assert_eq!(action(&scroll(600., Modifiers::default(), TouchPhase::Unphased), true), Stop, "a plain wheel behind a held frame");
    }

    /// A 120 Hz trackpad over a 100 ms hold keeps 12 steps; at 30 fps they
    /// must neither land on one frame nor trail the input for seconds.
    #[test]
    fn held_zooms_replay_over_a_few_frames_and_never_delay_fresh_input() {
        use super::{HeldZooms, REPLAY_FRAMES};
        let a = "window a";
        let mut zooms = HeldZooms::default();
        // Twelve trackpad steps, the last two reversing direction.
        let steps: Vec<f32> = (0..12).map(|i| if i < 10 { 1.02 } else { 1. / 1.02 }).collect();
        for step in &steps {
            zooms.keep(a, 7, *step);
        }
        assert!(zooms.frame(true, a, Some(7)).is_empty(), "nothing replays while the frame is held");
        let mut replayed = Vec::new();
        let mut frames = 0;
        while zooms.pending(a) {
            let batch = zooms.frame(false, a, Some(7));
            assert!(!batch.is_empty() && batch.len() < steps.len(), "frame {frames}: {} steps", batch.len());
            replayed.extend(batch);
            frames += 1;
        }
        assert!(frames <= REPLAY_FRAMES, "the backlog clears within {REPLAY_FRAMES} frames, not {frames}");
        assert_eq!(replayed, steps, "every step once, in order: the same total zoom and direction");
        let total: f32 = replayed.iter().product();
        assert!((total - steps.iter().product::<f32>()).abs() < 1e-6);
        // Fresh input mid-replay first applies the rest, so it is never late.
        for step in &steps {
            zooms.keep(a, 7, *step);
        }
        let first = zooms.frame(false, a, Some(7));
        let rest = zooms.flush(a, Some(7));
        assert_eq!([first, rest].concat(), steps, "the rest, in order, before the fresh step");
        assert!(!zooms.pending(a), "the fresh step then applies at once");
        assert!(zooms.frame(false, a, Some(7)).is_empty(), "nothing replays twice");
    }

    /// gpjump18 Flat 2D: two renders 6.945 ms apart each took a batch, and
    /// the screen showed both as one 84 px step. A batch per refresh at most.
    #[test]
    fn held_zooms_replay_at_most_one_batch_per_refresh() {
        use super::{HeldZooms, REPLAY_MIN_GAP};
        use std::time::{Duration, Instant};
        let ms = |ms: f64| Duration::from_secs_f64(ms / 1000.);
        let (a, b) = ("window a", "window b");
        let t0 = Instant::now();
        let mut zooms = HeldZooms::default();
        for step in 0..4 {
            zooms.keep(a, 7, step);
            zooms.keep(b, 7, 10 + step);
        }
        assert!(zooms.paced_frame(true, a, Some(7), t0).is_empty(), "held");
        assert_eq!(zooms.paced_frame(false, a, Some(7), t0), vec![0, 1], "the hold lets go: the first batch at once");
        // The next render came 6.945 ms later: too soon, and nothing is lost.
        assert!(zooms.paced_frame(false, a, Some(7), t0 + ms(6.945)).is_empty());
        assert!(zooms.pending(a), "the caller asks for another frame");
        assert_eq!(zooms.pending_count(a, Some(7)), 2);
        // Another window keeps its own pace.
        assert_eq!(zooms.paced_frame(false, b, Some(7), t0 + ms(6.945)), vec![10, 11]);
        // The next refresh, 120 Hz less jitter, takes the rest; then it settles.
        assert_eq!(zooms.paced_frame(false, a, Some(7), t0 + REPLAY_MIN_GAP), vec![2, 3]);
        assert!(!zooms.pending(a), "settled: no more frames asked for");
        assert!(zooms.paced_frame(false, a, Some(7), t0 + ms(100.)).is_empty());
    }

    /// NSScreen's 120 Hz refresh, renders up to 1 ms early or late around it,
    /// replay a batch on each; gpjump18's 6.945 ms pair does not.
    #[test]
    fn the_pace_takes_a_real_120_hz_refresh_and_its_jitter() {
        use super::{HeldZooms, REPLAY_MIN_GAP};
        use std::time::{Duration, Instant};
        let refresh = Duration::from_nanos(8_333_291);
        let ms = |ms: f64| Duration::from_secs_f64(ms / 1000.);
        assert!(REPLAY_MIN_GAP < refresh - ms(0.99) && REPLAY_MIN_GAP > ms(6.945));
        let a = "window a";
        let t0 = Instant::now();
        for gap in [refresh, refresh - ms(0.99), refresh + ms(1.), refresh * 2] {
            let mut zooms = HeldZooms::default();
            for step in 0..6 {
                zooms.keep(a, 7, step);
            }
            assert_eq!(zooms.paced_frame(false, a, Some(7), t0).len(), 2);
            assert_eq!(zooms.paced_frame(false, a, Some(7), t0 + gap).len(), 2, "{gap:?} apart");
        }
        let mut zooms = HeldZooms::default();
        for step in 0..6 {
            zooms.keep(a, 7, step);
        }
        assert_eq!(zooms.paced_frame(false, a, Some(7), t0).len(), 2);
        assert!(zooms.paced_frame(false, a, Some(7), t0 + ms(6.945)).is_empty());
    }

    #[test]
    fn held_zooms_forget_stale_pacing_and_closed_windows() {
        use super::{HeldZooms, REPLAY_MIN_GAP};
        use std::time::{Duration, Instant};
        let (a, b, c) = ("window a", "window b", "window c");
        let t0 = Instant::now();
        let mut zooms = HeldZooms::default();
        // Pacing entries last only as long as they can delay a batch.
        zooms.keep(a, 7, 0);
        zooms.keep(b, 7, 10);
        assert_eq!(zooms.paced_frame(false, a, Some(7), t0), vec![0]);
        assert_eq!(zooms.paced_frame(false, b, Some(7), t0), vec![10]);
        assert_eq!(zooms.replayed.len(), 2);
        assert!(zooms.paced_frame(false, a, Some(7), t0 + REPLAY_MIN_GAP).is_empty());
        assert!(zooms.replayed.is_empty() && zooms.is_empty(), "nothing left: no per-render check");
        // Window c closes holding a zoom and mid-replay; a stays.
        for step in 0..6 {
            zooms.keep(c, 7, 20 + step);
        }
        assert_eq!(zooms.paced_frame(false, c, Some(7), t0 + Duration::from_secs(1)), vec![20, 21]);
        zooms.keep(c, 7, 30);
        zooms.keep(a, 7, 1);
        zooms.retain_windows(|at| *at != c);
        assert!(!zooms.pending(c) && zooms.pending_count(c, Some(7)) == 0, "c is forgotten");
        assert!(zooms.replayed.iter().all(|(at, _)| *at != c));
        assert_eq!(zooms.pending_count(a, Some(7)), 1, "a keeps its zoom");
        assert_eq!(zooms.paced_frame(false, a, Some(7), t0 + Duration::from_secs(1)), vec![1]);
    }

    #[test]
    fn paced_replay_keeps_the_pace_of_120_and_60_hz_and_never_delays_input() {
        use super::{HeldZooms, REPLAY_FRAMES};
        use std::time::{Duration, Instant};
        let ms = |ms: f64| Duration::from_secs_f64(ms / 1000.);
        let a = "window a";
        let t0 = Instant::now();
        // 120 Hz with render jitter (8.0 and 8.7 ms gaps) and 60 Hz: one
        // batch on every render, the backlog clear in REPLAY_FRAMES renders.
        for renders in [[0., 8.0, 16.7], [0., 16.7, 33.3]] {
            let mut zooms = HeldZooms::default();
            for step in 0..6 {
                zooms.keep(a, 7, step);
            }
            let mut replayed = Vec::new();
            for (i, at) in renders.into_iter().enumerate() {
                let batch = zooms.paced_frame(false, a, Some(7), t0 + ms(at));
                assert_eq!(batch.len(), 2, "render {i} at {at} ms");
                replayed.extend(batch);
            }
            assert_eq!(replayed, (0..6).collect::<Vec<_>>(), "each once, in order");
            assert!(!zooms.pending(a) && renders.len() == REPLAY_FRAMES);
        }
        // Fresh input right after a batch is never paced: it applies the
        // rest at once (`flush`).
        let mut zooms = HeldZooms::default();
        for step in 0..6 {
            zooms.keep(a, 7, step);
        }
        assert_eq!(zooms.paced_frame(false, a, Some(7), t0), vec![0, 1]);
        assert_eq!(zooms.flush(a, Some(7)), vec![2, 3, 4, 5]);
        assert!(!zooms.pending(a));
        // A new hold right after: its first batch waits only for the next refresh.
        zooms.keep(a, 7, 9);
        assert!(zooms.paced_frame(false, a, Some(7), t0 + ms(1.)).is_empty());
        assert!(zooms.pending(a));
        assert_eq!(zooms.paced_frame(false, a, Some(7), t0 + ms(8.4)), vec![9]);
    }

    #[test]
    fn held_zooms_replay_in_their_own_window_and_tab() {
        use super::HeldZooms;
        let (a, b) = ("window a", "window b");
        let mut zooms = HeldZooms::default();
        zooms.keep(a, 7, 'a');
        zooms.keep(b, 7, 'x');
        zooms.keep(a, 8, 'y');
        zooms.keep(a, 7, 'b');
        assert_eq!(zooms.frame(false, a, Some(7)), vec!['a'], "window a's first batch");
        assert_eq!(zooms.frame(false, a, Some(7)), vec!['b'], "in order; another tab's zoom is dropped");
        assert!(!zooms.pending(a));
        assert!(zooms.pending(b), "window b's zoom waits for b's own frame");
        assert_eq!(zooms.flush(a, Some(7)), Vec::<char>::new(), "a never takes b's");
        assert_eq!(zooms.frame(false, b, Some(7)), vec!['x']);
        assert!(!zooms.pending(b));
    }

    /// A tab switch mid-replay drops the rest: it never zooms the new tab.
    #[test]
    fn held_zooms_never_replay_into_another_tab() {
        use super::HeldZooms;
        let a = "window a";
        let mut zooms = HeldZooms::default();
        for step in 0..6 {
            zooms.keep(a, 7, step);
        }
        assert_eq!(zooms.len(), 6);
        assert_eq!(zooms.frame(false, a, Some(7)), vec![0, 1], "tab 7's first batch");
        assert_eq!(zooms.len(), 4, "the rest still to replay");
        assert_eq!(zooms.pending_count(a, Some(7)), 4, "all of it for tab 7");
        assert_eq!(zooms.pending_count(a, Some(8)), 0, "none of it applies on tab 8");
        assert_eq!(zooms.pending_count("window b", Some(7)), 0, "nor in another window");
        assert!(zooms.frame(false, a, Some(8)).is_empty(), "after switching to tab 8, the rest does not replay");
        assert!(!zooms.pending(a) && zooms.len() == 0, "and is dropped");
        assert!(zooms.frame(false, a, Some(7)).is_empty(), "nor on switching back");
        // The same through fresh input's flush.
        for step in 0..6 {
            zooms.keep(a, 7, step);
        }
        assert_eq!(zooms.frame(false, a, Some(7)), vec![0, 1]);
        assert!(zooms.flush(a, Some(8)).is_empty(), "fresh input on tab 8 applies none of tab 7's");
        assert!(!zooms.pending(a));
        // Kept for tab 7 behind tab 7's replay, then shown on tab 7: replays.
        zooms.keep(a, 7, 10);
        zooms.keep(a, 8, 11);
        assert_eq!(zooms.flush(a, Some(7)), vec![10], "only the shown tab's");
    }

    /// A zoom over the workspace while docks slide in reaches it up to their
    /// edges on screen, not their final reservation (`on_shown_canvas`).
    #[test]
    fn the_canvas_ends_at_the_docks_edges_on_screen() {
        use crate::dock::{Slide, SlideHold, SlideStart};
        let mut docks = docks();
        let [w, h] = [FRAME[2], FRAME[3]];
        let shown = docks.shown_insets(w, h);
        assert_eq!(docks.on_screen_insets(w, h), docks.insets(w, h), "at rest, the reservation");
        // Cmd+B shows the hidden docks.
        docks.hidden = false;
        docks.slide = Some(Slide::new(false, SlideStart::Collapsed, SlideHold::Off, true));
        assert_eq!(docks.insets(w, h), shown, "the final reservation applies at once");
        assert_eq!(docks.on_screen_insets(w, h), [0.; 4], "before the first frame the docks are off screen");
        let began = Instant::now();
        let slide = docks.slide.as_mut().unwrap();
        assert_eq!(slide.visual(shown, began), Some([0.; 4]));
        let edge = slide.visual(shown, began + 5 * STEP).unwrap();
        assert!(edge[0] > 0. && edge[0] < shown[0], "mid-slide: {edge:?}");
        assert_eq!(docks.on_screen_insets(w, h), edge, "the edges last drawn");
        // A frame not yet drawn moves nothing.
        assert_eq!(docks.on_screen_insets(w, h), edge);
    }

    fn never() -> bool {
        panic!("the capture frame never asks for the reflow")
    }

    /// Hiding: the reflowed full-width workspace is squeezed into the old
    /// main area, then grows with the docks' visible edge.
    #[test]
    fn hiding_stretches_the_final_workspace_into_the_moving_area() {
        let start = Scaling::new(FRAME, [0.; 4], SHOWN);
        assert_eq!(start.source, [0., 32., 1000., 600.]);
        assert_eq!(start.dest, [200., 32., 800., 500.]);
        assert_eq!(start.sample_point([200., 32.]), Some([0., 32.]));
        assert_eq!(start.sample_point([600., 282.]), Some([500., 332.]));
        let end = Scaling::new(FRAME, [0.; 4], [0.; 4]);
        assert_eq!(end.source, end.dest);
    }

    /// Mid-slide, every point outside the moving main area is backdrop.
    #[test]
    fn gaps_outside_the_moving_main_area_show_the_backdrop() {
        let middle = Scaling::new(FRAME, [0.; 4], [100., 0., 0., 50.]);
        assert_eq!(middle.dest, [100., 32., 900., 550.]);
        for p in [[50., 300.], [99., 300.], [500., 600.], [500., 620.], [99.5, 590.], [50., 620.]] {
            assert_eq!(middle.sample_point(p), None, "{p:?}");
        }
        assert!(middle.sample_point([100., 32.]).is_some());
        let start = Scaling::new(FRAME, SHOWN, [0.; 4]);
        assert!(start.sample_point([0.5, 32.5]).is_some() && start.sample_point([999.5, 631.5]).is_some());
    }

    /// Drives `step` as `dock_slide_frame` does: `Live` ends the freeze.
    fn run(slot: &mut Option<Freeze>, capture: bool, on_screen: Scaling, at: Instant, applied: bool) -> Step {
        let freeze = slot.as_mut().expect("hold ended");
        let step = freeze.step(FRAME, capture, on_screen, at, || applied);
        if matches!(step, Step::Applied | Step::TimedOut) {
            *slot = None;
        }
        step
    }

    /// The toggle's first frame shows the workspace as on screen and keeps
    /// it; until `layout_applied` that image stays, not the half-updated
    /// live workspace; then the slide starts with the live workspace and
    /// the hold never returns.
    #[test]
    fn holds_the_frame_on_screen_until_layout_applied() {
        let t = Instant::now();
        let on_screen = Scaling::new(FRAME, SHOWN, SHOWN);
        let mut slot = Some(Freeze::default());
        assert_eq!(slot.as_mut().unwrap().step(FRAME, true, on_screen, t, never), Step::Capture(on_screen));
        assert!(slot.as_ref().unwrap().taken());
        assert_eq!(run(&mut slot, false, on_screen, t + STEP, false), Step::Held(on_screen));
        assert_eq!(run(&mut slot, false, on_screen, t + 3 * STEP, false), Step::Held(on_screen));
        assert_eq!(run(&mut slot, false, on_screen, t + 4 * STEP, true), Step::Applied);
        assert!(slot.is_none(), "one swap: the hold is gone");
    }

    /// A silent server holds the frame for at most HOLD_LIMIT; then the
    /// docks move anyway.
    #[test]
    fn an_unresponsive_server_holds_briefly() {
        let t = Instant::now();
        let on_screen = Scaling::new(FRAME, SHOWN, SHOWN);
        let mut freeze = Freeze::default();
        freeze.step(FRAME, true, on_screen, t, never);
        let first = t + STEP;
        assert_eq!(freeze.step(FRAME, false, on_screen, first, || false), Step::Held(on_screen));
        assert_eq!(freeze.step(FRAME, false, on_screen, t + HOLD_LIMIT - STEP, || false), Step::Held(on_screen));
        assert_eq!(freeze.step(FRAME, false, on_screen, t + HOLD_LIMIT, || false), Step::TimedOut);
        assert_eq!(HOLD_LIMIT, Duration::from_millis(100));
    }

    #[test]
    fn measured_layout_replies_release_the_hold_on_readiness_or_timeout() {
        let shown = Scaling::new(FRAME, SHOWN, SHOWN);
        let start = Instant::now();
        for answer in [0_u64, 62, 83, 88, 93, 99, 105, 149, 151, 161, 166, 171, 181, 199, 215, 219, 227] {
            let mut freeze = Freeze::default();
            assert_eq!(freeze.step(FRAME, true, shown, start, never), Step::Capture(shown));
            let first_ready = answer.div_ceil(16).max(1) * 16;
            // The first 16 ms tick past the deadline is at 112 ms.
            for ms in (16..=first_ready.min(112)).step_by(16) {
                let step = freeze.step(FRAME, false, shown, start + Duration::from_millis(ms), || ms >= answer);
                let expected = if ms == first_ready {
                    Step::Applied
                } else if ms == 112 {
                    Step::TimedOut
                } else {
                    Step::Held(shown)
                };
                assert_eq!(step, expected, "answer at {answer} ms, frame at {ms} ms");
            }
        }
    }

    #[test]
    fn a_delayed_remote_layout_releases_the_held_frame_on_ack() {
        let t = Instant::now();
        let shown = Scaling::new(FRAME, SHOWN, SHOWN);
        let mut freeze = Freeze::default();
        freeze.step(FRAME, true, shown, t, never);
        let first = t;
        for ms in [16, 50, 90, 98] {
            let now = first + Duration::from_millis(ms);
            assert_eq!(freeze.step(FRAME, false, shown, now, || false), Step::Held(shown));
        }
        let ack = first + Duration::from_millis(99);
        assert_eq!(freeze.step(FRAME, false, shown, ack, || true), Step::Applied);
    }

    /// Cmd+B again while held keeps the same image; the wait restarts for
    /// the new reservation's acknowledgement.
    #[test]
    fn reversal_while_held_keeps_the_image() {
        let t = Instant::now();
        let on_screen = Scaling::new(FRAME, SHOWN, SHOWN);
        let mut freeze = Freeze::default();
        freeze.step(FRAME, true, on_screen, t, never);
        freeze.step(FRAME, false, on_screen, t + STEP, || false);
        let later = t + HOLD_LIMIT;
        freeze.restart(later - STEP);
        assert_eq!(freeze.step(FRAME, false, Scaling::new(FRAME, [0.; 4], SHOWN), later, || false), Step::Held(on_screen));
        assert_eq!(freeze.step(FRAME, false, on_screen, later + STEP, || true), Step::Applied);
    }

    /// Cmd+B mid-slide captures the slide frame on screen: the workspace
    /// laid out for the previous target, at the docks' current position.
    #[test]
    fn reversal_mid_slide_holds_the_current_slide_frame() {
        let t = Instant::now();
        let middle = [100., 0., 0., 50.];
        let on_screen = Scaling::new(FRAME, [0.; 4], middle);
        let mut freeze = Freeze::default();
        assert_eq!(freeze.step(FRAME, true, on_screen, t, never), Step::Capture(on_screen));
        assert_eq!(freeze.step(FRAME, false, on_screen, t + STEP, || false), Step::Held(on_screen));
    }

    #[test]
    fn a_resize_ends_the_hold() {
        let t = Instant::now();
        let on_screen = Scaling::new(FRAME, SHOWN, SHOWN);
        let mut freeze = Freeze::default();
        freeze.step(FRAME, true, on_screen, t, never);
        assert_eq!(freeze.step([0., 32., 900., 600.], false, on_screen, t + STEP, || false), Step::TimedOut);
    }

    #[test]
    fn backdrop_is_stored_like_a_gpui_quad() {
        let fill = gpui::Rgba { r: 0.5, g: 0.25, b: 1., a: 0.4 };
        assert_eq!(premultiplied(fill), [0.2, 0.1, 0.4, 0.4]);
        assert_eq!(premultiplied(gpui::Rgba { r: 0.2, g: 0.3, b: 0.4, a: 1. }), [0.2, 0.3, 0.4, 1.]);
    }

    #[cfg(native_metal)]
    const WIDTH: u64 = 8;
    #[cfg(native_metal)]
    const HEIGHT: u64 = 2;

    #[cfg(native_metal)]
    fn texture(device: &metal::DeviceRef, usage: metal::MTLTextureUsage) -> metal::Texture {
        sized_texture(device, usage, WIDTH, HEIGHT)
    }

    #[cfg(native_metal)]
    fn sized_texture(device: &metal::DeviceRef, usage: metal::MTLTextureUsage, width: u64, height: u64) -> metal::Texture {
        let desc = metal::TextureDescriptor::new();
        desc.set_pixel_format(metal::MTLPixelFormat::BGRA8Unorm);
        desc.set_width(width);
        desc.set_height(height);
        desc.set_storage_mode(metal::MTLStorageMode::Shared);
        desc.set_usage(usage);
        device.new_texture(&desc)
    }

    #[cfg(native_metal)]
    #[test]
    fn frozen_and_presented_dock_textures_match_the_drawn_pixels_at_each_density() {
        let Some(device) = metal::Device::system_default() else { return };
        let queue = device.new_command_queue();
        for (width, height, backing) in [
            (30, 14, 1_f32), (30, 14, 2.), (40, 20, 2.), (45, 21, 3.), (15, 7, 0.7), (31, 14, 2.),
        ] {
            let live = sized_texture(&device, metal::MTLTextureUsage::ShaderRead, width, height);
            let frame = [0., 0., width as f32 / backing, height as f32 / backing];
            let scaling = Scaling { frame, source: frame, dest: frame };
            let commands = queue.new_command_buffer();
            let held = super::render::copy(&live, commands);
            let shown = super::render::stretch(&held, commands, scaling, [0.; 4], backing).unwrap();
            commands.commit();
            commands.wait_until_completed();
            for image in [&held, &shown] {
                assert_eq!((image.width(), image.height()), (width, height), "backing {backing}");
            }
        }
    }

    /// An 8×2 workspace whose column x has blue = 30 * x + `base`, opaque.
    #[cfg(native_metal)]
    fn fill(texture: &metal::TextureRef, base: u8) {
        let pixels: Vec<u8> = (0..HEIGHT).flat_map(|_| (0..WIDTH).flat_map(|x| [base + 30 * x as u8, 0, 0, 255])).collect();
        texture.replace_region(metal::MTLRegion::new_2d(0, 0, WIDTH, HEIGHT), 0, pixels.as_ptr().cast(), WIDTH * 4);
    }

    /// Stretches `image` (backing 1) and returns the output's BGRA bytes.
    #[cfg(native_metal)]
    fn metal_pass(queue: &metal::CommandQueueRef, image: &metal::TextureRef, scaling: Scaling, backdrop: [f32; 4]) -> Vec<u8> {
        let device = queue.device();
        let commands = queue.new_command_buffer();
        let output = super::render::stretch(image, commands, scaling, backdrop, 1.).expect("pipeline");
        let read = texture(device, metal::MTLTextureUsage::ShaderRead);
        let origin = metal::MTLOrigin { x: 0, y: 0, z: 0 };
        let blit = commands.new_blit_command_encoder();
        blit.copy_from_texture(&output, 0, 0, origin, metal::MTLSize { width: WIDTH, height: HEIGHT, depth: 1 }, &read, 0, 0, origin);
        blit.end_encoding();
        commands.commit();
        commands.wait_until_completed();
        let mut out = vec![0u8; (WIDTH * HEIGHT * 4) as usize];
        read.get_bytes(out.as_mut_ptr().cast(), WIDTH * 4, metal::MTLRegion::new_2d(0, 0, WIDTH, HEIGHT), 0);
        out
    }

    /// The Metal pass agrees with `sample_point`: the right half of the
    /// image stretched over the whole width.
    #[cfg(native_metal)]
    #[test]
    fn metal_pass_stretches_the_source_rect() {
        let Some(device) = metal::Device::system_default() else { return };
        let source = texture(&device, metal::MTLTextureUsage::ShaderRead);
        fill(&source, 0);
        let scaling = Scaling { frame: [0., 0., 8., 2.], source: [4., 0., 4., 2.], dest: [0., 0., 8., 2.] };
        let out = metal_pass(&device.new_command_queue(), &source, scaling, [0.; 4]);
        for x in 0..8 {
            let [sx, _] = scaling.sample_point([x as f32 + 0.5, 0.5]).expect("all main area");
            // Linear filtering between texel centres.
            let expected = 30. * (sx - 0.5).clamp(0., 7.);
            assert!((out[x * 4] as f32 - expected).abs() <= 1.5, "x={x}: {} vs {expected}", out[x * 4]);
            assert_eq!(out[x * 4 + 3], 255);
        }
    }

    /// The first slide frame shows the pre-slide content, not an empty
    /// layer; later frames show that copy even after the live workspace
    /// changed; the gaps hold the backdrop, partial alpha included.
    #[cfg(native_metal)]
    #[test]
    fn metal_capture_shows_and_keeps_the_pre_slide_content() {
        let Some(device) = metal::Device::system_default() else { return };
        let queue = device.new_command_queue();
        let live = texture(&device, metal::MTLTextureUsage::ShaderRead);
        fill(&live, 10);
        let before: Vec<u8> = (0..HEIGHT).flat_map(|_| (0..WIDTH).flat_map(|x| [10 + 30 * x as u8, 0, 0, 255])).collect();
        // Capture frame: identity over the old main area, columns 2..6.
        let old = [2., 0., 4., 2.];
        let commands = queue.new_command_buffer();
        let frozen = super::render::copy(&live, commands);
        commands.commit();
        let backdrop = premultiplied(gpui::Rgba { r: 0.8, g: 0.4, b: 0.2, a: 0.5 });
        let bgra = [backdrop[2], backdrop[1], backdrop[0], backdrop[3]].map(|c| (c * 255.).round() as u8);
        let first = metal_pass(&queue, &frozen, Scaling { frame: [0., 0., 8., 2.], source: old, dest: old }, backdrop);
        for y in 0..2 {
            for x in 0..8 {
                let i = (y * 8 + x) * 4;
                if (2..6).contains(&x) {
                    assert_eq!(&first[i..i + 4], &before[i..i + 4], "({x}, {y}) shows the pre-slide pixel");
                } else {
                    assert_eq!(&first[i..i + 4], bgra, "gap ({x}, {y}) shows the backdrop");
                }
            }
        }
        // The live workspace reflows; the slide still shows the copy, now
        // stretched over the whole width.
        fill(&live, 0);
        let live_pixels = metal_pass(&queue, &live, Scaling { frame: [0., 0., 8., 2.], source: old, dest: [0., 0., 8., 2.] }, backdrop);
        let later = metal_pass(&queue, &frozen, Scaling { frame: [0., 0., 8., 2.], source: old, dest: [0., 0., 8., 2.] }, backdrop);
        assert_ne!(later, live_pixels, "mid-slide frames never show live content");
        for x in 0..8usize {
            let sx = 2. + (x as f32 + 0.5) / 2.;
            let expected = 10. + 30. * (sx - 0.5).clamp(0., 7.);
            assert!((later[x * 4] as f32 - expected).abs() <= 1.5, "x={x}: {} vs {expected}", later[x * 4]);
            assert_eq!(later[x * 4 + 3], 255);
        }
    }

    #[cfg(not(native_metal))]
    #[test]
    fn is_scaled_matches_filter_activation() {
        let identity = Scaling::new(FRAME, SHOWN, SHOWN);
        let stretched = Scaling::new(FRAME, [0.; 4], SHOWN);
        let image = super::Image::default();
        assert!(!super::is_scaled(None));
        assert!(!super::is_scaled(Some(&super::Shown::Live(identity))));
        assert!(super::is_scaled(Some(&super::Shown::Live(stretched))));
        assert!(super::is_scaled(Some(&super::Shown::Capture(identity, image.clone()))));
        assert!(super::is_scaled(Some(&super::Shown::Held(identity, image))));
    }

    /// Cmd+B in Main View plays every frame through the shared
    /// `motion::dock_slide_framing`; `fit_at` is Main View beside docks at
    /// those insets. Returns each frame's projection and the docks' edges.
    fn play(
        docks: &mut crate::dock::DockLayout,
        hidden: bool,
        area: [f32; 4],
        fit_at: impl Fn([f32; 4]) -> (f32, f32, f32),
        reflowed: bool,
    ) -> Vec<((f32, f32, f32), [f32; 4])> {
        use crate::dock::{Slide, SlideHold, SlideStart};
        let viewport = [FRAME[2], FRAME[3]];
        let shown = docks.shown_insets(viewport[0], viewport[1]);
        let start = docks.slide.as_ref().map_or(
            if hidden { SlideStart::Shown } else { SlideStart::Collapsed },
            |slide| slide.current(),
        );
        docks.hidden = hidden;
        docks.slide = Some(Slide::new(hidden, start, SlideHold::Off, true).after(docks.slide.as_ref()));
        let target = docks.insets(viewport[0], viewport[1]);
        let fit = fit_at(target);
        let began = Instant::now();
        let mut frames = Vec::new();
        for frame in 0..=60 {
            let slide = docks.slide.as_mut().unwrap();
            let Some(edges) = slide.visual(shown, began + STEP * frame) else { break };
            let start = slide.start_insets(shown);
            let framed = slide.on_screen_layout(shown);
            let from = slide.placement_from(|| {
                super::resting_placement(reflowed, fit, area, viewport, [framed, start], || fit_at(framed))
            });
            let (projection, placement) =
                super::sliding_main_projection(fit, area, viewport, [start, target, edges], from);
            slide.showed(placement);
            frames.push((projection, edges));
        }
        frames
    }

    fn docks() -> crate::dock::DockLayout {
        use graffitty_client_config::{bindings::Platform, config::resolve_documents};
        let config = resolve_documents(Vec::new(), Platform::Macos).unwrap();
        let mut docks = crate::dock::DockLayout::new(&config, false);
        docks.push_panel(0, 0);
        // A new layout keeps its sidebars at the rail; unfold the left one so
        // the docks move far enough to change a fixed area's fit.
        if docks.shown_insets(FRAME[2], FRAME[3])[0] < 200. {
            docks.toggle_width(0);
        }
        let left = docks.shown_insets(FRAME[2], FRAME[3])[0];
        assert!(left >= 200., "a full left sidebar: {left}");
        docks
    }

    #[test]
    fn flat_main_fold_waits_for_reflow_and_reversal_keeps_the_capture() {
        use crate::dock::SlideHold;
        let mut layout = docks();
        let (w, h) = (FRAME[2], FRAME[3]);
        let wide = layout.shown_insets(w, h);
        layout.start_fold(0, wide, true, false);
        let rail = layout.shown_insets(w, h);
        let now = Instant::now();
        assert!(wide[0] > rail[0]);
        assert_eq!(layout.insets(w, h), wide);
        let slide = layout.slide.as_mut().unwrap();
        assert_eq!(slide.hold(), SlideHold::Capture);
        assert_eq!(slide.visual(rail, now), Some(wide));
        let image = Scaling::new(FRAME, wide, wide);
        let freeze = layout.freeze.as_mut().unwrap();
        assert_eq!(freeze.step(FRAME, true, image, now, never), Step::Capture(image));
        slide.set_hold(SlideHold::Wait);
        assert_eq!(freeze.step(FRAME, false, image, now + STEP * 4, || false), Step::Held(image));
        assert_eq!(slide.visual(rail, now + STEP * 4), Some(wide));
        assert_eq!(layout.insets(w, h), rail);

        layout.start_fold(0, rail, true, false);
        let slide = layout.slide.as_mut().unwrap();
        assert_eq!(slide.hold(), SlideHold::Wait);
        let freeze = layout.freeze.as_mut().unwrap();
        assert_eq!(freeze.step(FRAME, false, image, now + STEP * 5, || false), Step::Held(image));
        assert_eq!(slide.visual(wide, now + STEP * 5), Some(wide));
        assert_eq!(freeze.step(FRAME, false, image, now + STEP * 6, || true), Step::Applied);
        slide.set_hold(SlideHold::Off);
        assert_eq!(slide.visual(wide, now + STEP * 6), None);

        for (moves, live) in [(true, true), (false, false)] {
            let mut layout = docks();
            layout.start_fold(0, wide, moves, live);
            assert!(layout.freeze.is_none());
            assert_eq!(layout.slide.unwrap().hold(), SlideHold::Off);
        }
    }

    /// Cmd+B in Main View with the area laid out for the new docks: glyphs
    /// stay at 1x and the panes beside the docks ride their edge, frame by
    /// frame, instead of jumping to their new place. The flat path's held
    /// image shows unscaled.
    #[test]
    fn reflowed_main_view_rides_the_docks_edge_at_one_to_one() {
        use crate::dock::{Slide, SlideHold, SlideStart};
        use graffitty_scene_core::main_detent::fit_in_insets;
        let mut docks = docks();
        let viewport = [FRAME[2], FRAME[3]];
        for hidden in [true, false] {
            let target = if hidden { [0.; 4] } else { docks.shown_insets(viewport[0], viewport[1]) };
            let area = main_rect([0., 0., viewport[0], viewport[1]], target);
            let fit_at = |insets| fit_in_insets(viewport, insets, area, area, 1.);
            docks.slide = None;
            let frames = play(&mut docks, hidden, area, fit_at, true);
            assert!(frames.len() > 2, "the docks slide over several frames");
            for ((scale, ox, oy), edges) in &frames {
                assert!((scale - 1.).abs() < 1e-5, "glyph scale {scale}");
                assert!((ox - edges[0]).abs() < 1e-3 && (oy - edges[2]).abs() < 1e-3, "pane corner {ox},{oy} vs dock {edges:?}");
            }
            for pair in frames.windows(2) {
                let dock = (pair[1].1[0] - pair[0].1[0]).abs();
                assert!((pair[1].0 .1 - pair[0].0 .1).abs() <= dock + 1e-3, "a pane step beyond the docks'");
            }
            // Flat 2D: the capture frame lays out what the docks show and
            // keeps it unscaled; the hold shows that image until the reflow.
            let shown = docks.shown_insets(viewport[0], viewport[1]);
            let start = if hidden { SlideStart::Shown } else { SlideStart::Collapsed };
            docks.slide = Some(Slide::new(hidden, start, SlideHold::Capture, true));
            let now = Instant::now();
            let visual = docks.slide.as_mut().unwrap().visual(shown, now).unwrap();
            assert_eq!(docks.insets(viewport[0], viewport[1]), visual, "hidden={hidden}");
            let scaling = Scaling::new(FRAME, visual, visual);
            let mut freeze = Freeze::default();
            assert_eq!(freeze.step(FRAME, true, scaling, now, never), Step::Capture(scaling));
            assert_eq!(freeze.step(FRAME, false, scaling, now + STEP, || false), Step::Held(scaling));
        }
    }

    /// An area this window does not lay out starts where Main View framed it
    /// beside the old docks, changes scale once and lands on the new fit.
    #[test]
    fn a_fixed_main_area_scales_once_from_the_frame_on_screen() {
        use graffitty_scene_core::main_detent::fit_in_insets;
        let mut docks = docks();
        let viewport = [FRAME[2], FRAME[3]];
        let area = [0., 0., 1600., 900.];
        let fit_at = |insets| fit_in_insets(viewport, insets, area, area, 1.);
        for hidden in [true, false] {
            docks.slide = None;
            let shown = docks.shown_insets(viewport[0], viewport[1]);
            let (start, target) = if hidden { (shown, [0.; 4]) } else { ([0.; 4], shown) };
            let frames = play(&mut docks, hidden, area, fit_at, false);
            let near = |a: (f32, f32, f32), b: (f32, f32, f32)| {
                (a.0 - b.0).abs() < 1e-5 && (a.1 - b.1).abs() < 1e-2 && (a.2 - b.2).abs() < 1e-2
            };
            assert!(near(frames[0].0, fit_at(start)), "starts on screen: {:?} vs {:?}", frames[0].0, fit_at(start));
            // The live fit is stationary after landing, so the only nonzero
            // neighbouring step is between the final two animated frames.
            let pair = frames.windows(2).next_back().expect("two animated frames");
            let distance = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).hypot(a[1] - b[1]);
            for [dx, dy] in [[0., 0.], [area[2], area[3]]] {
                let corner = |(scale, x, y): (f32, f32, f32)| [x + dx * scale, y + dy * scale];
                let previous = distance(corner(pair[0].0), corner(pair[1].0));
                let landing = distance(corner(pair[1].0), corner(fit_at(target)));
                assert!(landing <= 1.5 * previous + 1.,
                    "hidden={hidden}, corner ({dx}, {dy}) moved {landing} px after {previous} px");
            }
            let (first, last) = (fit_at(start).0, fit_at(target).0);
            assert!((first - last).abs() > 0.05, "the docks change the fit: {first} -> {last}");
            for pair in frames.windows(2) {
                let step = pair[1].0 .0 - pair[0].0 .0;
                assert!(step == 0. || (step > 0.) == (last > first), "scale reverses: {step}");
            }
        }
    }

    /// t310: another window's area, letterboxed here, keeps its tiles as
    /// laid out while the docks slide, both ways and on both axes. Each
    /// frame `dock_tile_slide` maps the tiles onto `sliding_area` of that
    /// frame's projection; this window's own area for the target docks is
    /// another, so that is the area itself. Before, the tiles stretched
    /// into the bands and jumped back as the slide landed.
    #[test]
    fn a_remote_letterboxed_area_keeps_its_tiles_while_the_docks_slide() {
        use graffitty_scene_core::main_detent::fit_in_insets;
        use graffitty_workspace_core::tile_slide::TileSlide;
        let mut docks = docks();
        let viewport = [FRAME[2], FRAME[3]];
        let window = [0., 0., viewport[0], viewport[1]];
        // Wide: bands above and below. Tall: bands left and right.
        for area in [[0., 0., 2400., 600.], [0., 0., 300., 900.]] {
            let fit_at = |insets| fit_in_insets(viewport, insets, area, area, 1.);
            let tiles = [[8., 8., area[2] - 16., area[3] - 16.]];
            for hidden in [true, false] {
                docks.slide = None;
                let shown = docks.shown_insets(viewport[0], viewport[1]);
                let laid_out = main_rect(window, if hidden { [0.; 4] } else { shown });
                let frames = play(&mut docks, hidden, area, fit_at, false);
                assert!(frames.len() > 2, "the docks slide over several frames");
                let ((scale, ox, oy), edges) = frames[0];
                let band = main_rect(window, edges);
                assert!(ox - band[0] > 1. || oy - band[1] > 1., "letterboxed: {:?} in {band:?}", (scale, ox, oy));
                for (projection, edges) in &frames {
                    let current = sliding_area(area, *projection, main_rect(window, *edges), laid_out);
                    assert_eq!(current, area, "{projection:?} at {edges:?}");
                    assert!(TileSlide::new(area, current, tiles).is_identity());
                }
            }
        }
    }

    /// Cmd+B again mid-slide starts from the edges the last frame drew,
    /// however long after that frame the press lands: the slide's clock
    /// advances only when a frame is drawn.
    #[test]
    fn a_reversal_starts_at_the_edges_last_drawn() {
        use crate::dock::{Slide, SlideHold, SlideStart};
        let t = Instant::now();
        let play = |frames: &[u32]| {
            let mut slide = Slide::new(true, SlideStart::Shown, SlideHold::Off, true);
            let edges = frames.iter().map(|&f| slide.visual(SHOWN, t + STEP * f).unwrap()).last().unwrap();
            (slide, edges)
        };
        let (hide, drawn) = play(&[0, 3]);
        assert_ne!(drawn, SHOWN, "the docks moved");
        // The same slide one more frame on: where the clock would read at
        // the press, two frames past the last one drawn.
        let (_, undrawn) = play(&[0, 3, 5]);
        assert_ne!(undrawn, drawn, "the press lands past the rendered sample");
        let press = hide.current();
        assert_eq!(press, SlideStart::At(drawn), "not {undrawn:?}");
        let mut show = Slide::new(false, press, SlideHold::Capture, true).after(Some(&hide));
        assert_eq!(show.visual(SHOWN, t + STEP * 5), Some(drawn), "the held frame keeps the docks where they were drawn");
        assert_eq!(show.current(), SlideStart::At(drawn));
    }

    /// The first pan or zoom while the docks slide in Main View starts from
    /// the panes on screen. Navigation is relative to the fit, and leaving
    /// Main View drops the slide's offset from it, so the view on screen is
    /// kept in navigation once and the slide stops moving the workspace.
    #[test]
    fn a_gesture_mid_slide_starts_from_the_panes_on_screen() {
        use crate::framing::{FrameMode, Navigation};
        use graffitty_scene_core::main_detent::fit_in_insets;
        let mut docks = docks();
        let viewport = [FRAME[2], FRAME[3]];
        let area = main_rect([0., 0., viewport[0], viewport[1]], [0.; 4]);
        let fit_at = |insets| fit_in_insets(viewport, insets, area, area, 1.);
        let frames = play(&mut docks, true, area, fit_at, true);
        let (shown, edges) = frames[frames.len() / 2];
        let plain = fit_at([0.; 4]);
        assert!(shown.1 - plain.1 > 50., "mid-slide the panes still ride the docks at {edges:?}");
        let project = |nav: Navigation| nav.project(plain.0, plain.1, plain.2);
        let near = |a: (f32, f32, f32), b: (f32, f32, f32)| {
            (a.0 - b.0).abs() < 1e-5 && (a.1 - b.1).abs() < 1e-2 && (a.2 - b.2).abs() < 1e-2
        };
        let dragged = (shown.0, shown.1 + 12., shown.2 - 8.);
        // A pan from the default navigation lands on the plain fit: it
        // jumps back by the slide's offset.
        let naive = Navigation::default().panned(FrameMode::Main, 1., [12., -8.]);
        assert!(!near(project(naive), dragged), "the risk this guards against");
        // Taken over, the view on screen stays, typing still returns to Main.
        let kept = Navigation::default().rebased(FrameMode::Main, shown, plain).as_pan_only();
        assert!(near(project(kept), shown));
        assert!(kept.is_pan_only());
        // A pan then moves by its delta alone,
        let [x, y] = kept.offset();
        let panned = kept.panned(FrameMode::Main, kept.scale(), [x + 12., y - 8.]);
        assert!(near(project(panned), dragged), "{:?} vs {dragged:?}", project(panned));
        assert!(panned.is_pan_only());
        // and a zoom about the window corner scales the view on screen.
        let zoomed = kept.transformed(FrameMode::Main, 2., kept.scale() * 2., [x * 2., y * 2.]);
        assert!(near(project(zoomed), (shown.0 * 2., shown.1 * 2., shown.2 * 2.)));
        assert!(!zoomed.is_pan_only(), "a zoom is the user's choice");
        // The slide no longer moves the workspace: returning to Main View
        // mid-slide shows the plain fit, never the offset a second time.
        let slide = docks.slide.as_mut().unwrap();
        assert!(slide.moves_workspace());
        slide.release_workspace();
        assert!(!slide.moves_workspace());
    }

    /// Cmd+B after a gesture released a slide mid-way: Main View rests at
    /// the old target while the docks are mid-way, and the new slide starts
    /// from that view, not from the placement shown before the gesture.
    #[test]
    fn cmd_b_after_a_gesture_mid_slide_starts_from_main_view_on_screen() {
        use crate::dock::{Slide, SlideHold, SlideStart};
        use graffitty_scene_core::main_detent::fit_in_insets;
        use graffitty_workspace_core::motion::Placement;
        let viewport = [FRAME[2], FRAME[3]];
        let full = main_rect([0., 0., viewport[0], viewport[1]], [0.; 4]);
        for reflowed in [false, true] {
            let docks = docks();
            let shown = docks.shown_insets(viewport[0], viewport[1]);
            let t = Instant::now();
            let mut hide = Slide::new(true, SlideStart::Shown, SlideHold::Off, true);
            hide.visual(shown, t);
            let mid = hide.visual(shown, t + STEP * 3).unwrap();
            assert!(mid[0] > 50. && mid[0] < shown[0], "mid-way: {mid:?}");
            // Riding the docks, then a pan takes the camera and the magnet
            // returns to Main View: the plain fit beside the hidden docks.
            hide.showed(Placement { slack: [0.; 2], zoom: 1. });
            hide.release_workspace();
            let on_screen = fit_in_insets(viewport, [0.; 4], full, full, 1.);
            // Cmd+B again: the docks show from where they were drawn.
            let show = Slide::new(false, hide.current(), SlideHold::Off, true).after(Some(&hide));
            let start = show.start_insets(shown);
            assert_eq!(start, mid);
            let framed = show.on_screen_layout(shown);
            assert_eq!(framed, [0.; 4], "Main View is framed for the hidden docks");
            // Laid out for the shown docks already, or not yet.
            let area = if reflowed { main_rect([0., 0., viewport[0], viewport[1]], shown) } else { full };
            let fit_at = |insets| fit_in_insets(viewport, insets, area, area, 1.);
            let fit = fit_at(shown);
            let from = show.placement_from(|| {
                super::resting_placement(reflowed, fit, area, viewport, [framed, start], || fit_at(framed))
            });
            let (first, _) = super::sliding_main_projection(fit, area, viewport, [start, shown, start], from);
            assert!(
                (first.0 - on_screen.0).abs() < 1e-5 && (first.1 - on_screen.1).abs() < 1e-2 && (first.2 - on_screen.2).abs() < 1e-2,
                "reflowed={reflowed}: first frame {first:?} vs Main View on screen {on_screen:?} (stale: corner at {})",
                mid[0]
            );
            // It still lands on Main View beside the shown docks.
            let (last, _) = super::sliding_main_projection(fit, area, viewport, [start, shown, shown], from);
            assert!((last.0 - fit.0).abs() < 1e-5 && (last.1 - fit.1).abs() < 1e-2 && (last.2 - fit.2).abs() < 1e-2, "{last:?} vs {fit:?}");
        }
    }

    #[test]
    fn a_reversal_samples_the_new_docks_once_per_timestamp_without_advancing_on_queries() {
        use crate::dock::{Slide, SlideHold, SlideStart};
        let shown = [308., 48., 0., 36.];
        let start = Instant::now();
        for hidden in [false, true] {
            let mut previous = Slide::new(!hidden, if hidden { SlideStart::Collapsed } else { SlideStart::Shown }, SlideHold::Off, true);
            previous.visual(shown, start).unwrap();
            let reverse = start + Duration::from_millis(32);
            let displayed = previous.visual(shown, reverse).unwrap();
            let mut back = Slide::new(hidden, previous.current(), SlideHold::Off, true).after(Some(&previous));
            assert_eq!(back.visual(shown, reverse), Some(displayed));
            let target = if hidden { [0.; 4] } else { shown };
            let path = graffitty_workspace_core::motion::DockSlide::new(displayed, target);
            for millis in [2, 15] {
                let now = reverse + Duration::from_millis(millis);
                let current = back.visual(shown, now).unwrap();
                assert_eq!(current, path.sample(millis as f32 / 1000.));
                assert_ne!(current, displayed);
                assert_eq!(back.current().insets(shown), current);
                assert_eq!(back.visual(shown, now), Some(current));
            }
        }
    }

    /// Cmd+B again mid-slide continues from the placement on screen.
    #[test]
    fn a_reversed_dock_slide_continues_from_the_frame_on_screen() {
        use graffitty_scene_core::main_detent::fit_in_insets;
        let viewport = [FRAME[2], FRAME[3]];
        for reflowed in [true, false] {
            let mut docks = docks();
            let area = if reflowed { main_rect([0., 0., viewport[0], viewport[1]], [0.; 4]) } else { [0., 0., 1600., 900.] };
            let fit_at = |insets| fit_in_insets(viewport, insets, area, area, 1.);
            let hiding = play(&mut docks, true, area, fit_at, reflowed);
            // Stop half-way: the slide's clock reads the wall clock, so
            // rebuild it at a fixed midpoint instead.
            let (shown_mid, edges_mid) = hiding[hiding.len() / 2];
            let slide = docks.slide.as_ref().unwrap();
            let shown = docks.shown_insets(viewport[0], viewport[1]);
            let start = slide.start_insets(shown);
            let from = slide.placement_from(|| unreachable!());
            let (mid, placement) =
                super::sliding_main_projection(fit_at([0.; 4]), area, viewport, [start, [0.; 4], edges_mid], from);
            assert_eq!(mid, shown_mid);
            slide.showed(placement);
            // Showing again from `edges_mid`, with the area as it is now.
            let back = crate::dock::Slide::new(false, crate::dock::SlideStart::At(edges_mid), crate::dock::SlideHold::Off, true)
                .after(docks.slide.as_ref());
            let from = back.placement_from(|| unreachable!("carried over"));
            let (first, _) = super::sliding_main_projection(fit_at(shown), area, viewport, [edges_mid, shown, edges_mid], from);
            let near = |a: (f32, f32, f32)| {
                (a.0 - mid.0).abs() < 1e-5 && (a.1 - mid.1).abs() < 1e-2 && (a.2 - mid.2).abs() < 1e-2
            };
            assert!(near(first), "reflowed={reflowed}: {first:?} vs {mid:?}");
            // Flat 2D reverses through a held frame: the docks wait at
            // `edges_mid`, the workspace keeps the layout on screen, and the
            // capture keeps the panes where the slide left them (it used to
            // drop to the resting fit and squeeze, a 115 px jump).
            docks.hidden = false;
            docks.slide = Some(
                crate::dock::Slide::new(false, crate::dock::SlideStart::At(edges_mid), crate::dock::SlideHold::Capture, true)
                    .after(docks.slide.as_ref()),
            );
            let held = docks.slide.as_ref().unwrap();
            assert_eq!(held.current().insets(shown), edges_mid, "the docks wait where they are");
            let laid_out = docks.insets(viewport[0], viewport[1]);
            assert_eq!(laid_out, [0.; 4], "the capture frame keeps the hidden layout");
            let from = held.placement_from(|| unreachable!("carried over"));
            let (captured, _) =
                super::sliding_main_projection(fit_at(laid_out), area, viewport, [edges_mid, laid_out, edges_mid], from);
            assert!(near(captured), "reflowed={reflowed}: captured {captured:?} vs {mid:?}");
        }
    }

    /// A held trackpad zoom, then the same gesture live: the fresh steps
    /// queue behind the replay at its pace, in order, instead of landing on
    /// one frame with the backlog (gpjump15's 84 px step). Each step trails
    /// its own input by at most `REPLAY_FRAMES` frames: never more batches
    /// wait than that, however long the gesture goes on.
    #[test]
    fn a_continuing_zoom_stream_follows_the_held_replay() {
        use super::{HeldZooms, REPLAY_FRAMES};
        let a = "window a";
        let same = |last: &i32, next: &i32| last.signum() * next.signum() >= 0;
        let waiting = |zooms: &HeldZooms<&str, i32>| zooms.replaying.iter().map(|(_, _, batches)| batches.len()).sum::<usize>();
        let mut zooms = HeldZooms::default();
        for step in [-1, -2, -3, -4] {
            zooms.keep(a, 7, step);
        }
        let mut replayed = zooms.frame(false, a, Some(7));
        assert_eq!(replayed, vec![-1, -2], "the hold lets go: the first batch");
        // Two fresh steps of the same gesture before the next frame.
        assert_eq!(zooms.follow(a, Some(7), -5, same), None);
        assert_eq!(zooms.follow(a, Some(7), -6, same), None);
        assert!(waiting(&zooms) <= REPLAY_FRAMES);
        let mut frames = 0;
        let mut since_input = 0;
        let mut largest = 0;
        while zooms.pending(a) {
            let batch = zooms.frame(false, a, Some(7));
            largest = largest.max(batch.len());
            replayed.extend(batch);
            frames += 1;
            since_input += 1;
            // The gesture goes on while it replays.
            if frames == 1 {
                assert_eq!(zooms.follow(a, Some(7), -7, same), None);
                assert!(waiting(&zooms) <= REPLAY_FRAMES);
                since_input = 0;
            }
        }
        assert_eq!(replayed, vec![-1, -2, -3, -4, -5, -6, -7], "every step once, in order");
        assert!(largest <= 2, "no frame takes more than the input's own pace: {largest}");
        assert!(since_input <= REPLAY_FRAMES, "the last step trails its input by {since_input} frames");
        // A flood of the same gesture never queues more than REPLAY_FRAMES frames.
        for step in [-1, -2, -3, -4] {
            zooms.keep(a, 7, step);
        }
        let _ = zooms.frame(false, a, Some(7));
        for step in -20..-8 {
            assert_eq!(zooms.follow(a, Some(7), step, same), None);
            assert!(waiting(&zooms) <= REPLAY_FRAMES, "the lag stays capped");
        }
        let mut frames = 0;
        while zooms.pending(a) {
            let _ = zooms.frame(false, a, Some(7));
            frames += 1;
        }
        assert!(frames <= REPLAY_FRAMES, "the lag stays capped: {frames} frames");
    }

    /// What does not continue the stream is never delayed: the caller gets
    /// it back and applies the backlog, then it, at once. So do other tabs
    /// and windows, and input with nothing kept.
    #[test]
    fn other_zoom_input_is_never_queued_behind_a_replay() {
        use super::HeldZooms;
        let (a, b) = ("window a", "window b");
        let same = |last: &i32, next: &i32| last.signum() * next.signum() >= 0;
        let mut zooms = HeldZooms::default();
        assert_eq!(zooms.follow(a, Some(7), -1, same), Some(-1), "nothing kept: at once");
        for step in [-1, -2, -3, -4] {
            zooms.keep(a, 7, step);
        }
        assert_eq!(zooms.follow(a, Some(7), 5, same), Some(5), "a reversal while still kept");
        assert_eq!(zooms.frame(false, a, Some(7)), vec![-1, -2]);
        assert_eq!(zooms.follow(a, Some(7), 5, same), Some(5), "a reversal mid-replay");
        assert_eq!(zooms.follow(a, Some(8), -5, same), Some(-5), "another tab");
        assert_eq!(zooms.follow(b, Some(7), -5, same), Some(-5), "another window");
        assert_eq!(zooms.follow(a, None, -5, same), Some(-5), "no tab shown");
        assert_eq!(zooms.flush(a, Some(7)), vec![-3, -4], "the caller applies the rest first, in order");
        assert!(!zooms.pending(a));
    }

    /// `continues_zoom`: only the same phased Cmd+trackpad gesture, the same
    /// way, carries on.
    #[test]
    fn only_the_same_trackpad_zoom_gesture_continues() {
        use super::continues_zoom;
        use gpui::{point, px, Modifiers, ScrollDelta, ScrollEvent, ScrollSource, TouchPhase};
        let command = Modifiers { platform: cfg!(target_os = "macos"), control: !cfg!(target_os = "macos"), ..Default::default() };
        let pad = |dy: f32, touch_phase: TouchPhase| ScrollEvent {
            position: point(px(600.), px(300.)),
            delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
            modifiers: command,
            touch_phase,
            source: ScrollSource::Pointer,
        };
        let moved = pad(-12., TouchPhase::Moved);
        assert!(continues_zoom(&pad(-6., TouchPhase::Started), &moved));
        assert!(continues_zoom(&moved, &moved));
        assert!(continues_zoom(&moved, &pad(0., TouchPhase::Ended)), "the gesture's end");
        assert!(continues_zoom(&pad(0., TouchPhase::Started), &moved), "a still start, then a direction");
        assert!(!continues_zoom(&moved, &pad(12., TouchPhase::Moved)), "a reversal");
        assert!(!continues_zoom(&pad(0., TouchPhase::Ended), &moved), "after it ended");
        assert!(!continues_zoom(&moved, &pad(-12., TouchPhase::Started)), "a new gesture");
        let wheel = ScrollEvent { delta: ScrollDelta::Lines(point(0., -1.)), touch_phase: TouchPhase::Unphased, ..moved.clone() };
        assert!(!continues_zoom(&moved, &wheel) && !continues_zoom(&wheel, &wheel), "a wheel notch");
        let plain = ScrollEvent { modifiers: Modifiers::default(), ..moved.clone() };
        assert!(!continues_zoom(&moved, &plain), "without Cmd");
        let finger = ScrollEvent { source: ScrollSource::Touch, ..moved.clone() };
        assert!(!continues_zoom(&moved, &finger), "another device");
    }

    /// Overview: toggling docks outside Main
    /// View (or while dragging a pane) never freezes or captures the
    /// workspace; only the docks slide.
    #[test]
    fn overview_slide_never_freezes_or_captures() {
        use crate::dock::{Slide, SlideHold, SlideStart};
        use crate::framing::World;
        use graffitty_scene_core::main_detent::dock_transition_moves_workspace;

        let opaque_flat_live = super::live_world(World::Flat2D, 0., 1.);
        assert!(!opaque_flat_live);

        for (label, frames_main, dragging) in [("overview", false, false), ("pane drag", true, true)] {
            let moves_workspace = dock_transition_moves_workspace(frames_main, dragging);
            assert!(!moves_workspace, "{label}: docks alone move");
            let mut freeze = Some(Freeze::default());
            let resting = moves_workspace && !opaque_flat_live;
            let hold = super::slide_hold(resting, &mut freeze);
            assert_eq!(hold, SlideHold::Off, "{label}: never captures");
            assert!(freeze.is_none(), "{label}: clears any freeze");
            let mut slide = Slide::new(true, SlideStart::Shown, hold, moves_workspace);
            assert!(!slide.moves_workspace() && !slide.holding(), "{label}: slides live");
            let t = Instant::now();
            assert_eq!(slide.visual(SHOWN, t), Some(SHOWN));
            assert!(slide.visual(SHOWN, t + STEP).unwrap()[0] < SHOWN[0], "{label}: docks move on the next step");
        }

        // Control: opaque Flat 2D in Main View captures and holds.
        let moves_workspace = dock_transition_moves_workspace(true, false);
        assert!(moves_workspace);
        let mut freeze = None;
        let hold = super::slide_hold(moves_workspace && !opaque_flat_live, &mut freeze);
        assert_eq!(hold, SlideHold::Capture);
        assert!(freeze.is_some());
        let slide = Slide::new(true, SlideStart::Shown, hold, moves_workspace);
        assert!(slide.moves_workspace() && slide.holding());
    }

    /// Primary screen: on the Cmd+B `capture` path, a
    /// primary-screen shell's `reflowed -> cleared -> redrawn` sequence during
    /// a slide stays covered across clears through landing until the prompt
    /// returns, and a stuck clear expires at `REPAINT_LIMIT`.
    #[test]
    fn cmd_b_slide_covers_primary_screen_clear_until_prompt_returns() {
        let reflowed = |columns, resizes| LiveGrid { needs_repaint: false, ..live(columns, 31, resizes, false) };
        let cleared = |columns, resizes| live(columns, 31, resizes, false);
        let redrawn = |columns, resizes| LiveGrid { needs_repaint: false, ..live(columns, 31, resizes, true) };
        let prompt = grid_frame(124, 31);
        let now = Instant::now();

        // Shrinking tile (docks show): mid-slide reflow then SIGWINCH clear stay covered through landing.
        let mut held = HeldPanes::default();
        held.capture(7, [(1, prompt.clone(), None, redrawn(124, 5))]);
        assert!(!held.advance(Some(7), false, now, |_| Some(reflowed(93, 6))));
        assert!(held.shown(1).is_none(), "landed reflow is live without a redraw loop");
        assert!(held.advance(Some(7), false, now + STEP, |_| Some(cleared(93, 6))));
        assert!(held.shown(1).is_some_and(|(frame, _)| Rc::ptr_eq(frame, &prompt)));
        assert!(!held.advance(Some(7), false, now + STEP * 2, |_| Some(redrawn(93, 6))));
        assert!(held.shown(1).is_none());

        held.capture(7, [(1, prompt.clone(), None, redrawn(124, 5))]);
        assert!(!held.advance(Some(7), true, now, |_| Some(reflowed(93, 6))));
        assert!(held.shown(1).is_none(), "mid-slide shrinking shows the reflow");
        let wrapped = grid_frame(93, 31);
        held.remember_reflow(1, &wrapped, &Default::default(), || Some(reflowed(93, 6)));
        held.remember_reflow(1, &grid_frame(93, 31), &Default::default(), || Some(cleared(93, 6)));
        assert!(!held.advance(Some(7), true, now + STEP, |_| Some(cleared(93, 6))));
        assert!(held.shown(1).is_some_and(|(frame, _)| Rc::ptr_eq(frame, &wrapped)), "mid-slide covers clear at the new width");
        assert!(held.advance(Some(7), false, now + STEP * 2, |_| Some(cleared(93, 6))), "landed waits for prompt redraw");
        assert!(held.shown(1).is_some_and(|(frame, _)| Rc::ptr_eq(frame, &wrapped)), "never hands off onto cleared snapshot");
        assert!(!held.advance(Some(7), false, now + STEP * 3, |_| Some(redrawn(93, 6))));
        assert!(held.shown(1).is_none(), "hands off once the prompt redraws");

        // Growing tile (docks hide): reflow is ready immediately and shows live mid-slide,
        // then a mid-slide clear is covered through landing until the prompt returns.
        let mut held = HeldPanes::default();
        held.capture(7, [(1, prompt.clone(), None, redrawn(93, 6))]);
        assert!(!held.advance(Some(7), true, now, |_| Some(reflowed(124, 7))));
        assert!(held.shown(1).is_none(), "growing tile shows reflow live");
        assert!(!held.advance(Some(7), true, now + STEP, |_| Some(cleared(124, 7))));
        assert!(held.shown(1).is_some_and(|(frame, _)| Rc::ptr_eq(frame, &prompt)), "live slide covers clear");
        assert!(held.advance(Some(7), false, now + STEP * 2, |_| Some(cleared(124, 7))), "landed waits for prompt redraw");
        assert!(held.shown(1).is_some_and(|(frame, _)| Rc::ptr_eq(frame, &prompt)), "landed growing tile covers clear");
        assert!(!held.advance(Some(7), false, now + STEP * 3, |_| Some(redrawn(124, 7))));
        assert!(held.shown(1).is_none(), "shows redrawn prompt live");

        // A clear that never redraws expires at `REPAINT_LIMIT` after landing.
        let mut held = HeldPanes::default();
        held.capture(7, [(1, prompt.clone(), None, redrawn(124, 5))]);
        let landed_at = now + STEP;
        assert!(held.advance(Some(7), false, landed_at, |_| Some(cleared(93, 6))));
        assert!(held.shown(1).is_some_and(|(frame, _)| Rc::ptr_eq(frame, &prompt)));
        assert!(held.advance(Some(7), false, landed_at + REPAINT_LIMIT - STEP, |_| Some(cleared(93, 6))));
        assert!(held.shown(1).is_some_and(|(frame, _)| Rc::ptr_eq(frame, &prompt)));
        assert!(!held.advance(Some(7), false, landed_at + REPAINT_LIMIT, |_| Some(cleared(93, 6))));
        assert!(held.shown(1).is_none(), "stuck clear hands off at REPAINT_LIMIT");
    }

    /// At 50% progress of a live Cmd+B hide slide (`held == false`), 6 consecutive
    /// Cmd+trackpad pixel zoom events (`delta = -50`) each pass `slide_scroll` as
    /// `Zoom`, apply `exp(-50 * 0.0024)` exactly once (±0.5%), shrink total scale
    /// `<= 0.9x`, keep content under the pointer within `<= 2.0 px` on every
    /// gesture and remaining slide frame, and leave the pane corner settled within
    /// `<= 1.0 px`.
    #[test]
    fn mid_slide_trackpad_zoom_applies_each_step_once_and_pins_content_under_pointer() {
        use super::{SlideScroll, main_rect, slide_scroll};
        use crate::dock::{Slide, SlideHold, SlideStart};
        use crate::framing::{FrameMode, Navigation, scroll_zoom};
        use gpui::{Modifiers, ScrollDelta, ScrollEvent, ScrollSource, TouchPhase, point, px};
        use graffitty_scene_core::{glam::Vec2, main_detent::{fit_in_insets, zoom_offset_about}};

        const GESTURE_STEPS: usize = 6;
        const GESTURE_DELTA: f32 = 50.0;
        let step_ratio = (-GESTURE_DELTA * 0.0024_f32).exp();
        const STEP_TOLERANCE: f32 = 0.005;
        const ANCHOR_TOLERANCE: f32 = 2.0;
        const REST_TOLERANCE: f32 = 1.0;

        let mut docks = docks();
        let viewport = [FRAME[2], FRAME[3]];
        let shown_insets = docks.shown_insets(viewport[0], viewport[1]);
        let target = [0.; 4];
        let area = main_rect([0., 0., viewport[0], viewport[1]], target);
        let fit_at = |insets| fit_in_insets(viewport, insets, area, area, 1.);
        let plain = fit_at(target);
        let pane = [8., 8., area[2] - 16., area[3] - 16.];

        let progress_of = |edges: [f32; 4]| -> f32 {
            let span: [f32; 4] = std::array::from_fn(|i| target[i] - shown_insets[i]);
            let denom: f32 = span.iter().map(|v| v * v).sum();
            let numer: f32 = (0..4).map(|i| (edges[i] - shown_insets[i]) * span[i]).sum();
            (numer / denom).clamp(0., 1.)
        };
        let screen_of = |proj: (f32, f32, f32), p: [f32; 2]| -> [f32; 2] {
            [proj.1 + (p[0] - area[0]) * proj.0, proj.2 + (p[1] - area[1]) * proj.0]
        };

        docks.hidden = true;
        docks.slide = Some(Slide::new(true, SlideStart::Shown, SlideHold::Off, true));
        let began = Instant::now();
        let frame_dt = Duration::from_millis(8);
        let mut tick = 0_u32;
        let (first_proj, first_edges, first_progress) = loop {
            let slide = docks.slide.as_mut().unwrap();
            let edges = slide.visual(shown_insets, began + frame_dt * tick).expect("reaches halfway before landing");
            let start = slide.start_insets(shown_insets);
            let framed = slide.on_screen_layout(shown_insets);
            let from = slide.placement_from(|| {
                super::resting_placement(true, plain, area, viewport, [framed, start], || fit_at(framed))
            });
            let (proj, placement) =
                super::sliding_main_projection(plain, area, viewport, [start, target, edges], from);
            slide.showed(placement);
            let progress = progress_of(edges);
            if progress >= 0.5 {
                break (proj, edges, progress);
            }
            tick += 1;
            assert!(tick < 120, "slide reaches 50%");
        };
        assert!((0.5..0.8).contains(&first_progress), "started halfway: {first_progress}");
        assert!(first_edges[0] > 0., "still sliding at gesture start: {first_edges:?}");

        // Pointer sits over the focused pane's shown center (clamped inside workspace).
        let pane_corner = screen_of(first_proj, [pane[0], pane[1]]);
        let at_canvas = [
            (pane_corner[0] + pane[2] * first_proj.0 * 0.5).min(viewport[0] - 10.),
            (pane_corner[1] + pane[3] * first_proj.0 * 0.5).min(viewport[1] - 10.),
        ];
        let at_window = point(px(at_canvas[0]), px(FRAME[1] + at_canvas[1]));
        let content_offset = [
            (at_canvas[0] - pane_corner[0]) / first_proj.0,
            (at_canvas[1] - pane_corner[1]) / first_proj.0,
        ];
        let content_point = [pane[0] + content_offset[0], pane[1] + content_offset[1]];

        let command = Modifiers {
            platform: cfg!(target_os = "macos"),
            control: !cfg!(target_os = "macos"),
            ..Default::default()
        };
        let zoom_event = |phase: TouchPhase| ScrollEvent {
            position: at_window,
            delta: ScrollDelta::Pixels(point(px(0.), px(-GESTURE_DELTA))),
            modifiers: command,
            touch_phase: phase,
            source: ScrollSource::Pointer,
        };

        let mut nav = Navigation::default().rebased(FrameMode::Main, first_proj, plain);
        let slide = docks.slide.as_mut().unwrap();
        assert!(slide.moves_workspace());
        slide.release_workspace();
        assert!(!slide.moves_workspace());

        let mut once = 0usize;
        let mut worst_anchor_drift = 0.0_f32;
        let mut current_edges = first_edges;
        for step in 0..GESTURE_STEPS {
            let phase = if step == 0 { TouchPhase::Started } else { TouchPhase::Moved };
            let ev = zoom_event(phase);
            assert_eq!(slide_scroll(&ev, false, FRAME, current_edges), SlideScroll::Zoom, "step {step} passes overlay");
            let (factor, notches) = scroll_zoom(&ev);
            assert_eq!(notches, 0., "phased trackpad scroll never emits wheel notches");

            let before = nav.project(plain.0, plain.1, plain.2);
            let (next_scale, next_off) = zoom_offset_about(
                nav.scale(),
                Vec2::new(nav.offset()[0], nav.offset()[1]),
                factor,
                Vec2::new(at_canvas[0], at_canvas[1]),
                Vec2::ZERO,
            );
            nav = nav.transformed(FrameMode::Main, factor, next_scale, [next_off.x, next_off.y]);
            assert!(!nav.is_pan_only(), "zoom clears pan-only state");
            let after = nav.project(plain.0, plain.1, plain.2);

            let ratio = after.0 / before.0;
            assert!(
                (ratio / step_ratio - 1.).abs() <= STEP_TOLERANCE,
                "step {step} applied ratio {ratio} vs {step_ratio}"
            );
            once += 1;

            let under = screen_of(after, content_point);
            let drift = (under[0] - at_canvas[0]).hypot(under[1] - at_canvas[1]);
            worst_anchor_drift = worst_anchor_drift.max(drift);
            assert!(drift <= ANCHOR_TOLERANCE, "step {step} anchor drift {drift}");

            tick += 1;
            let next_edges = docks.slide.as_mut().unwrap().visual(shown_insets, began + frame_dt * tick);
            if step == 0 {
                assert!(next_edges.is_some(), "docks are still sliding right after first gesture step");
            }
            current_edges = next_edges.unwrap_or(target);
        }
        assert_eq!(once, GESTURE_STEPS, "every zoom event applied exactly once");

        // Remaining dock slide frames after the gesture: projection and pane corner stay put.
        let end_proj = nav.project(plain.0, plain.1, plain.2);
        let end_corner = screen_of(end_proj, [pane[0], pane[1]]);
        assert!(end_proj.0 / first_proj.0 <= 0.9, "gesture zoomed out: {}", end_proj.0 / first_proj.0);
        let mut landed = false;
        for _ in 0..120 {
            tick += 1;
            if docks.slide.as_mut().unwrap().visual(shown_insets, began + frame_dt * tick).is_none() {
                landed = true;
                break;
            }
            assert!(!docks.slide.as_ref().unwrap().moves_workspace());
            let proj = nav.project(plain.0, plain.1, plain.2);
            let under = screen_of(proj, content_point);
            worst_anchor_drift = worst_anchor_drift.max((under[0] - at_canvas[0]).hypot(under[1] - at_canvas[1]));
            let corner = screen_of(proj, [pane[0], pane[1]]);
            assert!(
                (corner[0] - end_corner[0]).hypot(corner[1] - end_corner[1]) <= REST_TOLERANCE,
                "pane corner drifted while docks finished hiding"
            );
        }
        assert!(landed, "dock slide finishes cleanly");
        assert!(worst_anchor_drift <= ANCHOR_TOLERANCE, "anchor drift {worst_anchor_drift}");

        // Control at rest: the same event still passes and zooms by one step.
        let control = zoom_event(TouchPhase::Moved);
        assert_eq!(slide_scroll(&control, false, FRAME, target), SlideScroll::Zoom);
        let (factor, notches) = scroll_zoom(&control);
        assert_eq!(notches, 0.);
        assert!((factor / step_ratio - 1.).abs() <= STEP_TOLERANCE);
    }

    /// And `sidebar_slide_curve`: straight Cmd+B `hide` and `show` under 120 Hz
    /// pacing with a 53 ms hitch keep both top-left and bottom-right pane
    /// corners within `1.0 px` of the per-edge `DockSlide` curve at
    /// every frame's `SlideClock` time, move monotonically on both axes,
    /// preserve 1× horizontal and vertical terminal scale (`<= 1.0 px` per 100
    /// px), keep Main View's drawn area synced to the docks' visual edges
    /// (`area_error <= 1.0 px`), bound clock lag within `160 ms`, and show zero
    /// `settle_drift` once the slide ends.
    #[test]
    fn straight_cmd_b_slide_follows_per_edge_curve_with_bounded_clock_and_area_sync() {
        use crate::dock::{Slide, SlideHold, SlideStart};
        use graffitty_scene_core::main_detent::fit_in_insets;
        use graffitty_workspace_core::motion::{DockSlide, SlideClock};
        use graffitty_workspace_core::tile_slide::TileSlide;

        const CURVE_TOLERANCE: f32 = 1.0;
        const SCALE_TOLERANCE: f32 = 1.0;
        const AREA_TOLERANCE: f32 = 1.0;
        const SETTLE_TOLERANCE: f32 = 1.0;
        const MAX_LAG_S: f64 = 0.160; // MAX_LAG_MS (120) + MAX_FRAME_MS (40)

        let viewport = [FRAME[2], FRAME[3]];
        let window = [0., 0., viewport[0], viewport[1]];
        // 120 Hz frames (8.33 ms) with a 53 ms hitch on frame 6, then steady frames past landing.
        let mut wall_ms = vec![0.0_f64];
        for i in 1..=60 {
            let dt = if i == 6 { 53.0 } else { 1000.0 / 120.0 };
            wall_ms.push(wall_ms[i - 1] + dt);
        }

        for hidden in [true, false] {
            let mut docks = docks();
            let shown = docks.shown_insets(viewport[0], viewport[1]);
            let (start_insets, target_insets) = if hidden { (shown, [0.; 4]) } else { ([0.; 4], shown) };
            let target_area = main_rect(window, target_insets);
            let fit_at = |insets| fit_in_insets(viewport, insets, target_area, target_area, 1.);
            let fit = fit_at(target_insets);
            let tile = [
                target_area[0] + 8.,
                target_area[1] + 8.,
                target_area[2] - 16.,
                target_area[3] - 16.,
            ];

            docks.hidden = hidden;
            let start_mode = if hidden { SlideStart::Shown } else { SlideStart::Collapsed };
            let mut slide = Slide::new(hidden, start_mode, SlideHold::Off, true);
            let path = DockSlide::new(start_insets, target_insets);
            let mut clock = SlideClock::new(0.0);
            let began = Instant::now();

            struct Sample {
                sliding: bool,
                visual: [f32; 4],
                near: [f32; 2],
                far: [f32; 2],
                scale: [f32; 2],
                area_near: [f32; 2],
                area_far: [f32; 2],
                clock_s: f32,
                wall_s: f64,
            }

            let screen_of = |proj: (f32, f32, f32), p: [f32; 2]| -> [f32; 2] {
                [proj.1 + (p[0] - target_area[0]) * proj.0, proj.2 + (p[1] - target_area[1]) * proj.0]
            };

            let mut samples = Vec::new();
            let mut slid = false;
            let mut stopped = false;
            for &ms in &wall_ms {
                let wall_s = ms / 1000.0;
                let now = began + Duration::from_secs_f64(wall_s);
                let sampled_s = clock.tick(wall_s);
                let visual_opt = slide.visual(shown, now);
                let sliding = visual_opt.is_some();
                slid |= sliding;
                if slid && !sliding {
                    stopped = true;
                }
                let visual = visual_opt.unwrap_or(target_insets);
                if sliding {
                    let expected_visual = path.sample(sampled_s);
                    for i in 0..4 {
                        assert!(
                            (visual[i] - expected_visual[i]).abs() < 1e-3,
                            "hidden={hidden} wall={ms:.1}ms edge {i}: {visual:?} vs {expected_visual:?}",
                        );
                    }
                    // Clock never runs ahead of wall time and stays within MAX_LAG_S behind it.
                    let clock_s = f64::from(sampled_s);
                    assert!(clock_s <= wall_s + 1e-3, "hidden={hidden}: slide clock ran ahead ({clock_s} > {wall_s})");
                    assert!(wall_s - clock_s <= MAX_LAG_S + 1e-3, "hidden={hidden}: slide clock lagged too far");
                }
                let projection = if sliding {
                    let start = slide.start_insets(shown);
                    let framed = slide.on_screen_layout(shown);
                    let from = slide.placement_from(|| {
                        super::resting_placement(true, fit, target_area, viewport, [framed, start], || fit_at(framed))
                    });
                    let (proj, placement) =
                        super::sliding_main_projection(fit, target_area, viewport, [start, target_insets, visual], from);
                    slide.showed(placement);
                    proj
                } else {
                    fit
                };
                let current_area = sliding_area(target_area, projection, main_rect(window, visual), target_area);
                let mapped_tile = TileSlide::new(target_area, current_area, [tile]).tile(tile);
                let near = screen_of(projection, [mapped_tile[0], mapped_tile[1]]);
                let far = screen_of(projection, [mapped_tile[0] + mapped_tile[2], mapped_tile[1] + mapped_tile[3]]);
                let sx = screen_of(projection, [mapped_tile[0] + 100., mapped_tile[1]]);
                let sy = screen_of(projection, [mapped_tile[0], mapped_tile[1] + 100.]);
                let scale = [(sx[0] - near[0]).hypot(sx[1] - near[1]), (sy[0] - near[0]).hypot(sy[1] - near[1])];
                let area_near = screen_of(projection, [current_area[0], current_area[1]]);
                let area_far = screen_of(projection, [current_area[0] + current_area[2], current_area[1] + current_area[3]]);
                samples.push(Sample { sliding, visual, near, far, scale, area_near, area_far, clock_s: sampled_s, wall_s });
            }
            assert!(slid && stopped, "hidden={hidden}: slide starts and settles within window");

            let first = &samples[0];
            let last = samples.last().unwrap();
            let mut settle_seen = false;
            for (i, s) in samples.iter().enumerate() {
                // 1) Horizontal and vertical 100 px terminal scale stay within 1 px.
                assert!(
                    (s.scale[0] - first.scale[0]).abs() <= SCALE_TOLERANCE
                        && (s.scale[1] - first.scale[1]).abs() <= SCALE_TOLERANCE,
                    "hidden={hidden} frame {i}: scale drift {:?} vs {:?}",
                    s.scale,
                    first.scale,
                );
                // 2) Each corner follows its two edges independently.
                let edges = path.sample(s.clock_s);
                let delta = std::array::from_fn::<_, 4, _>(|i| edges[i] - target_insets[i]);
                for (label, got, expect) in [
                    ("near", s.near, [last.near[0] + delta[0], last.near[1] + delta[2]]),
                    ("far", s.far, [last.far[0] - delta[1], last.far[1] - delta[3]]),
                ] {
                    let err = (got[0] - expect[0]).hypot(got[1] - expect[1]);
                    assert!(
                        err <= CURVE_TOLERANCE,
                        "hidden={hidden} frame {i} (wall {:.1}ms) {label}: {got:?} vs {expect:?} ({err:.2} px)",
                        s.wall_s * 1000.0,
                    );
                }
                // 3) Both corners move monotonically on X and Y inside their start..end span.
                if i > 0 {
                    let prev = &samples[i - 1];
                    for (label, curr, before, start_pt, end_pt) in [
                        ("near", s.near, prev.near, first.near, last.near),
                        ("far", s.far, prev.far, first.far, last.far),
                    ] {
                        for axis in 0..2 {
                            let lo = start_pt[axis].min(end_pt[axis]);
                            let hi = start_pt[axis].max(end_pt[axis]);
                            assert!(
                                curr[axis] >= lo - SCALE_TOLERANCE && curr[axis] <= hi + SCALE_TOLERANCE,
                                "hidden={hidden} frame {i} {label} axis {axis}: {} outside {lo}..{hi}",
                                curr[axis],
                            );
                            let span = end_pt[axis] - start_pt[axis];
                            if span.abs() > 0.25 {
                                let dir = span.signum();
                                assert!(
                                    (curr[axis] - before[axis]) * dir >= -0.25,
                                    "hidden={hidden} frame {i} {label} axis {axis} turned back",
                                );
                            }
                        }
                    }
                    // 4) Once docks stop sliding, settle_drift stays within 1 px.
                    if prev.sliding && !s.sliding {
                        settle_seen = true;
                    }
                    if settle_seen {
                        let drift = (s.near[0] - last.near[0]).hypot(s.near[1] - last.near[1]);
                        assert!(drift <= SETTLE_TOLERANCE, "hidden={hidden} frame {i}: settle_drift {drift}");
                    }
                }
                // 5) Drawn Main View area tracks the docks' visual edges (area_error <= 1 px).
                let moved = std::array::from_fn::<f32, 4, _>(|a| s.visual[a] - last.visual[a]);
                let want_near = [last.area_near[0] + moved[0], last.area_near[1] + moved[2]];
                let want_far = [last.area_far[0] - moved[1], last.area_far[1] - moved[3]];
                let area_off = (s.area_near[0] - want_near[0])
                    .hypot(s.area_near[1] - want_near[1])
                    .max((s.area_far[0] - want_far[0]).hypot(s.area_far[1] - want_far[1]));
                assert!(area_off <= AREA_TOLERANCE, "hidden={hidden} frame {i}: area_error {area_off:.2} px");
            }
            assert!(settle_seen, "hidden={hidden}: observed post-slide settled frames");
        }
    }
}
