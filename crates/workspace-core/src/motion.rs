//! Sample workspace motion by elapsed seconds. A late frame skips missed samples.
const STEP: f32 = 0.020;
const REMAINING: f32 = 0.75;

/// A dock slide takes this long for a long edge travel (a full sidebar)...
const SLIDE_SECONDS: f32 = 0.200;
/// ...and a short one (a fold to the rail) less: this plus [`SLIDE_PER_PX`].
const SLIDE_BASE: f32 = 0.120;
const SLIDE_PER_PX: f32 = 0.0004;

/// Dock reservations in the client’s four-edge order, showing or hiding.
///
/// Eases in and out (cubic smoothstep) over at most [`SLIDE_SECONDS`]. Every
/// edge moves by the same fraction, so they leave and arrive together, and
/// the fastest step is 1.5× the average. Hiding used to double its step every frame (1, 2, 4…
/// 128 px) and showing to start with a quarter of the travel (117 px in one
/// 30 fps frame).
pub struct DockSlide {
    start: [f32; 4],
    target: [f32; 4],
    seconds: f32,
}

impl DockSlide {
    pub fn new(start: [f32; 4], target: [f32; 4]) -> Self {
        let travel = (0..4)
            .map(|i| (target[i] - start[i]).abs())
            .fold(0.0_f32, f32::max);
        // Malformed or out-of-range geometry lands at once.
        let finite = start.iter().chain(&target).all(|v| v.is_finite());
        let seconds = if finite && travel.is_finite() && travel > 0.0 {
            (SLIDE_BASE + travel * SLIDE_PER_PX).min(SLIDE_SECONDS)
        } else {
            0.0
        };
        Self {
            start,
            target,
            seconds,
        }
    }

    pub fn sample(&self, seconds: f32) -> [f32; 4] {
        if self.finished(seconds) {
            return self.target;
        }
        let t = (seconds / self.seconds).clamp(0.0, 1.0);
        let eased = t * t * (3.0 - 2.0 * t);
        std::array::from_fn(|i| self.start[i] + (self.target[i] - self.start[i]) * eased)
    }

    pub fn finished(&self, seconds: f32) -> bool {
        self.seconds <= 0.0 || seconds >= self.seconds
    }
}

/// A late frame advances a dock slide by at most this...
const SLIDE_MAX_FRAME: f64 = 0.040;
/// ...until the slide is this far behind the wall clock; later frames catch up.
const SLIDE_MAX_LAG: f64 = 0.120;
/// Once this many frames set the pace, a late frame advances at most twice
/// the median of the last [`SLIDE_PACE_FRAMES`]. Never below a 60 Hz frame,
/// unless the median runs faster than [`SLIDE_PACE_EARLY`] of a 120 Hz frame:
/// then never below a missed vsync of frames that came that early.
const SLIDE_PACE_MIN_FRAMES: usize = 4;
const SLIDE_PACE_FRAMES: usize = 5;
const SLIDE_PACE_FLOOR: f64 = 1.0 / 60.0;
/// Frames may come this fraction of their vsync early (jitter) and a missed
/// vsync still samples the wall clock. Up to 133 Hz (a 7.5 ms median) the
/// floor stays the 60 Hz frame; above, it follows the median, so a hitch at
/// 144, 165 or 240 Hz advances 2.2 frames, not 2.4 to 4.
const SLIDE_PACE_EARLY: f64 = 0.9;
/// The floor follows the median up to this frame rate's frames: bursts of
/// renders closer together never cap an ordinary 120 Hz frame.
const SLIDE_PACE_FASTEST: f64 = 1.0 / 240.0;

/// The time a dock slide samples at: wall time since it began, except that a
/// late frame (a hitch) advances it by at most twice the recent frame time
/// (the median of the last 5 frames, from the 4th frame on), within 40 ms
/// and a floor: a 60 Hz frame, or from 133 to 240 Hz 2.2 recent frames. The rest
/// is dropped, never replayed, until the slide runs 120 ms behind; from then
/// on it keeps pace with the wall clock, so a stall cannot hold it back
/// further.
///
/// Steady frames (30 to 240 Hz) and a missed vsync sample exactly the wall
/// time. At 120 Hz a 53 ms hitch advances 17 ms instead of 40 (a 37 px edge
/// step instead of 90 on a full sidebar); at 240 Hz a 15 ms frame advances
/// 9.3 ms, not 15. At 30 Hz and below the cap stays 40 ms.
/// Wall times are seconds from any monotonic origin.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SlideClock {
    start: f64,
    last: f64,
    dropped: f64,
    elapsed: f32,
    /// The last frame intervals, oldest first; `paced` of them are set.
    recent: [f64; SLIDE_PACE_FRAMES],
    paced: usize,
}

impl SlideClock {
    /// A clock that began at `wall`.
    pub fn new(wall: f64) -> Self {
        Self {
            start: wall,
            last: wall,
            ..Self::default()
        }
    }

    /// Advances to the frame drawn at `wall` and returns the time to sample.
    /// A wall time that does not move forward leaves the clock as it is.
    pub fn tick(&mut self, wall: f64) -> f32 {
        let frame = wall - self.last;
        if !(frame > 0.0) || !wall.is_finite() {
            return self.elapsed;
        }
        self.last = wall;
        self.dropped = (self.dropped + (frame - self.frame_cap()).max(0.0)).min(SLIDE_MAX_LAG);
        self.note_frame(frame);
        self.elapsed = (wall - self.start - self.dropped) as f32;
        self.elapsed
    }

    /// The most the next frame advances the slide.
    fn frame_cap(&self) -> f64 {
        if self.paced < SLIDE_PACE_MIN_FRAMES {
            return SLIDE_MAX_FRAME;
        }
        let mut frames = self.recent;
        let frames = &mut frames[SLIDE_PACE_FRAMES - self.paced..];
        frames.sort_by(f64::total_cmp);
        let n = frames.len();
        let median = if n % 2 == 1 {
            frames[n / 2]
        } else {
            (frames[n / 2 - 1] + frames[n / 2]) * 0.5
        };
        let floor = (2.0 * median.max(SLIDE_PACE_FASTEST) / SLIDE_PACE_EARLY).min(SLIDE_PACE_FLOOR);
        (2.0 * median).clamp(floor, SLIDE_MAX_FRAME)
    }

    fn note_frame(&mut self, frame: f64) {
        self.recent.rotate_left(1);
        self.recent[SLIDE_PACE_FRAMES - 1] = frame;
        self.paced = (self.paced + 1).min(SLIDE_PACE_FRAMES);
    }

    /// The time the last frame sampled; queries never advance the clock.
    pub fn elapsed(&self) -> f32 {
        self.elapsed
    }
}

/// When rewrapping empties the bottom rows, do not uncover the new grid
/// on a cursor-only write. A quiet shell may never repaint. Limit the wait
/// to three 60 Hz frames from the start of the motion.
pub fn hold_expansion_reflow(seconds: f32, lost_rows: bool) -> bool {
    seconds == 0. || (lost_rows && seconds < 0.05)
}

/// Leave the edges where they are while the content catches up. Repeated
/// draws at the same instant must not accumulate extra time.
#[derive(Default)]
pub struct ExpansionClock {
    last: f32,
    paused: f32,
}

impl ExpansionClock {
    pub fn progress(&mut self, elapsed: f32, waiting: bool) -> f32 {
        let elapsed = self.last.max(elapsed);
        if waiting {
            self.paused += elapsed - self.last;
        }
        self.last = elapsed;
        expansion_progress(elapsed - self.paused)
    }
}

/// Use the sidebar opening rate in either direction. Pane edges share one
/// fraction so the opposite edge stays fixed. Ease the last 1% to rest.
pub fn expansion_progress(seconds: f32) -> f32 {
    let steps = seconds.max(0.0) / STEP;
    if steps >= 16.0 {
        return 1.0;
    }
    let tail = ((steps - 12.0) / 4.0).max(0.0);
    let remaining = REMAINING.powf(steps) * (1.0 - tail * tail * (3.0 - 2.0 * tail));
    1.0 - remaining
}

/// A Main View camera: the sheet point at the viewport centre, and its scale.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Framing {
    pub center: [f32; 2],
    pub zoom: f32,
}

/// Where Main View shows the content: its scale, and the screen offset of the
/// content's top-left corner from the top-left of the area the docks leave
/// (`slack`; 0 for a workspace laid out to fill that area).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub slack: [f32; 2],
    pub zoom: f32,
}

/// `framing`'s placement of content whose top-left is `content` (sheet), in a
/// `viewport`, beside docks whose area starts at `region` (screen).
pub fn placement(
    framing: Framing,
    content: [f32; 2],
    viewport: [f32; 2],
    region: [f32; 2],
) -> Placement {
    Placement {
        slack: std::array::from_fn(|i| {
            (content[i] - framing.center[i]) * framing.zoom + viewport[i] * 0.5 - region[i]
        }),
        zoom: framing.zoom,
    }
}

/// How far the docks' edges went from `start` toward `target`, 0 to 1.
/// Edges that do not move (or malformed input) count as arrived.
pub fn dock_slide_progress(start: [f32; 4], target: [f32; 4], edges: [f32; 4]) -> f32 {
    let span: [f32; 4] = std::array::from_fn(|i| target[i] - start[i]);
    let length: f32 = span.iter().map(|v| v * v).sum();
    if !(length >= 1e-4) {
        return 1.0;
    }
    let along: f32 = (0..4).map(|i| (edges[i] - start[i]) * span[i]).sum();
    let progress = along / length;
    if progress.is_finite() {
        progress.clamp(0.0, 1.0)
    } else {
        1.0
    }
}

/// Main View while the docks slide (Cmd+B, sidebar folds).
///
/// The content's top-left corner rides the docks' moving inner corner
/// (`visual`, screen), offset by a slack and scale that go from the placement
/// on screen when the slide began or reversed (`from`) to Main View at rest
/// for the new docks (`to`, whose area starts at `rest`), by `progress`.
/// `content` is the top-left of the content as laid out now (sheet).
///
/// - A workspace laid out to its area has no slack and keeps scale 1: its
///   panes move with the docks' edges, whenever the reflow lands.
/// - A fixed area changes scale once, monotonically.
///
/// Both ends are exact, so nothing jumps when the slide starts, reverses or
/// lands.
pub fn dock_slide_framing(
    from: Placement,
    to: Framing,
    content: [f32; 2],
    viewport: [f32; 2],
    rest: [f32; 2],
    visual: [f32; 2],
    progress: f32,
) -> Framing {
    if !(progress < 1.0) || !(from.zoom > 0.0) || !(to.zoom > 0.0) {
        return to;
    }
    let t = progress.max(0.0);
    let end = placement(to, content, viewport, rest);
    let zoom = from.zoom + (to.zoom - from.zoom) * t;
    let center = std::array::from_fn(|i| {
        let corner = visual[i] + from.slack[i] + (end.slack[i] - from.slack[i]) * t;
        content[i] - (corner - viewport[i] * 0.5) / zoom
    });
    Framing { center, zoom }
}

/// The sheet's content under a camera held at `held` while Main View moves
/// to `shown` (a 3D world keeps its camera while the docks change around
/// another owner's fixed area). Returns `(offset, scale)`: content point `p`
/// draws at sheet point `p * scale + offset`, so the held camera shows it
/// where `shown` would. Malformed zooms leave the content as it is.
pub fn held_camera_content(held: Framing, shown: Framing) -> ([f32; 2], f32) {
    let scale = shown.zoom / held.zoom;
    if !(held.zoom > 0.0) || !(scale > 0.0) || !scale.is_finite() {
        return ([0.0; 2], 1.0);
    }
    (std::array::from_fn(|i| held.center[i] - shown.center[i] * scale), scale)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sheet point on screen under `framing`.
    fn on_screen(framing: Framing, point: [f32; 2]) -> [f32; 2] {
        std::array::from_fn(|i| (point[i] - framing.center[i]) * framing.zoom + VIEW[i] * 0.5)
    }

    #[test]
    fn a_held_camera_shows_the_content_where_main_view_would() {
        let held = Framing { center: [700., 420.], zoom: 0.72 };
        let shown = Framing { center: [612., 401.], zoom: 0.9 };
        let (offset, scale) = held_camera_content(held, shown);
        assert!((scale - 1.25).abs() < 1e-5);
        for point in [[0., 34.], [480., 894.], [240., 400.]] {
            let moved = [point[0] * scale + offset[0], point[1] * scale + offset[1]];
            let (a, b) = (on_screen(held, moved), on_screen(shown, point));
            assert!((a[0] - b[0]).abs() < 1e-3 && (a[1] - b[1]).abs() < 1e-3, "{point:?}: {a:?} vs {b:?}");
        }
        assert_eq!(held_camera_content(held, held), ([0., 0.], 1.), "nothing moved");
        assert_eq!(held_camera_content(Framing { zoom: 0., ..held }, shown), ([0., 0.], 1.));
    }

    const VIEW: [f32; 2] = [1280., 790.];
    const CHROME: f32 = 42.;

    /// The area docks leave, as WorkspaceRegion: origin and size.
    fn region(docks: [f32; 4], view: [f32; 2]) -> ([f32; 2], [f32; 2]) {
        let origin = [docks[0], CHROME + docks[2]];
        (
            origin,
            [
                view[0] - docks[0] - docks[1],
                view[1] - origin[1] - docks[3],
            ],
        )
    }

    /// WorkspaceRegion.fit of a content rect (origin, size).
    fn fit(content: ([f32; 2], [f32; 2]), area: ([f32; 2], [f32; 2]), view: [f32; 2]) -> Framing {
        let zoom = (area.1[0] / content.1[0]).min(area.1[1] / content.1[1]);
        Framing {
            center: std::array::from_fn(|i| {
                content.0[i]
                    + content.1[i] * 0.5
                    + (view[i] * 0.5 - area.0[i] - area.1[i] * 0.5) / zoom
            }),
            zoom,
        }
    }

    /// Screen position of a sheet point.
    fn screen(framing: Framing, point: [f32; 2], view: [f32; 2]) -> [f32; 2] {
        std::array::from_fn(|i| (point[i] - framing.center[i]) * framing.zoom + view[i] * 0.5)
    }

    fn near(a: [f32; 2], b: [f32; 2]) -> bool {
        (a[0] - b[0]).abs() < 1e-3 && (a[1] - b[1]).abs() < 1e-3
    }

    /// Plays a Cmd+B as the Godot adapter does: the reservation (and a local
    /// layout) changes first, then the docks slide from their old edges.
    /// Returns the content's screen top-left, the zoom and the docks' inner
    /// corner on every frame.
    fn toggle(
        start: [f32; 4],
        target: [f32; 4],
        fixed: Option<([f32; 2], [f32; 2])>,
        view: [f32; 2],
    ) -> Vec<([f32; 2], f32, [f32; 2])> {
        let laid_out = |docks| fixed.unwrap_or_else(|| region(docks, view));
        let shown = fit(laid_out(start), region(start, view), view);
        let from = placement(shown, laid_out(start).0, view, region(start, view).0);
        let (content, rest) = (
            laid_out(target),
            fit(laid_out(target), region(target, view), view),
        );
        let path = DockSlide::new(start, target);
        let mut frames = vec![(
            screen(shown, laid_out(start).0, view),
            shown.zoom,
            region(start, view).0,
        )];
        for ms in 0..=400 {
            let edges = path.sample(ms as f32 / 1000.);
            let progress = dock_slide_progress(start, target, edges);
            let visual = region(edges, view).0;
            let framing = dock_slide_framing(
                from,
                rest,
                content.0,
                view,
                region(target, view).0,
                visual,
                progress,
            );
            frames.push((screen(framing, content.0, view), framing.zoom, visual));
        }
        frames.push((
            screen(rest, content.0, view),
            rest.zoom,
            region(target, view).0,
        ));
        frames
    }

    #[test]
    fn local_panes_ride_the_docks_edge_at_scale_1() {
        let docks = [308., 48., 0., 36.];
        for (start, target) in [(docks, [0.; 4]), ([0.; 4], docks)] {
            let frames = toggle(start, target, None, VIEW);
            for (corner, zoom, visual) in &frames {
                assert!((zoom - 1.).abs() < 1e-6, "{zoom}");
                assert!(
                    near(*corner, *visual),
                    "{corner:?} vs dock corner {visual:?}"
                );
            }
            for pair in frames.windows(2) {
                // No step larger than the docks' own.
                let dock = (pair[1].2[0] - pair[0].2[0]).abs();
                assert!((pair[1].0[0] - pair[0].0[0]).abs() <= dock + 1e-3);
            }
        }
    }

    #[test]
    fn a_dock_round_trip_keeps_both_fixed_tiles_continuous_at_each_landing() {
        let docks = [308., 48., 0., 36.];
        for (start, target) in [(docks, [0.; 4]), ([0.; 4], docks)] {
            for scale in [0.85, 1.3] {
                let (origin, size) = region(start, VIEW);
                let [width, height] = size.map(|n| n / scale);
                let content = Some((origin, [width, height]));
                let mid = ((width - 8.) * 0.5).floor();
                let project = |([x, y], zoom, _): ([f32; 2], f32, [f32; 2])| {
                    [0., mid, mid + 8., width].map(|u| [[x + zoom * u, y], [x + zoom * u, y + zoom * height]])
                };
                let step = |a: &[[[f32; 2]; 2]; 4], b: &[[[f32; 2]; 2]; 4]| {
                    a.iter().flatten().zip(b.iter().flatten())
                        .map(|(p, q)| (p[0] - q[0]).hypot(p[1] - q[1]))
                        .fold(0., f32::max)
                };
                let mut corners = Vec::new();
                for (a, b) in [(start, target), (target, start)] {
                    let frames = toggle(a, b, content, VIEW);
                    let before = project(frames[0]);
                    let after = project(*frames.last().unwrap());
                    corners.push(before);
                    let first = corners.len();
                    for frame in 0..=12 {
                        corners.push(project(frames[1 + (frame * 1000 + 30) / 60]));
                    }
                    assert!(step(&before, &corners[first]) <= 0.25, "slide start {a:?} at {scale}");
                    assert!(step(corners.last().unwrap(), &after) <= 0.25, "slide landing {b:?} at {scale}");
                    corners.push(after);
                }
                assert!(step(&corners[0], corners.last().unwrap()) <= 0.25);
                let mut steps = vec![0.];
                steps.extend(corners.windows(2).map(|pair| step(&pair[0], &pair[1])));
                steps.push(0.);
                assert!(steps.iter().copied().fold(0., f32::max) > 1.);
                for s in steps.windows(3) {
                    assert!(s[1] <= 2.5 * s[0].max(s[2]) + 1., "{scale}: {s:?}");
                }
            }
        }
    }

    #[test]
    fn a_fixed_area_scales_once_monotonically_and_lands_exactly() {
        // 1600×600 owned elsewhere, in 1000 px with a 240 px left dock.
        let view = [1000., 742.];
        let area = ([0., 0.], [1600., 600.]);
        let dock = [240., 0., 0., 0.];
        for (start, target) in [(dock, [0.; 4]), ([0.; 4], dock)] {
            let frames = toggle(start, target, Some(area), view);
            let (first, last) = (frames[0].1, frames[frames.len() - 1].1);
            assert!((first - last).abs() > 0.1);
            assert!(
                near(frames[0].0, frames[1].0) && frames[0].1 == frames[1].1,
                "starts on screen"
            );
            let n = frames.len();
            assert!(
                near(frames[n - 2].0, frames[n - 1].0) && frames[n - 2].1 == frames[n - 1].1,
                "lands at rest"
            );
            for pair in frames.windows(2) {
                let step = pair[1].1 - pair[0].1;
                assert!(
                    step.abs() <= 1e-6 || (step > 0.) == (last > first),
                    "{step}"
                );
            }
        }
    }

    #[test]
    fn a_reversed_slide_continues_from_the_placement_on_screen() {
        let docks = [308., 48., 0., 36.];
        let mid = [154., 24., 0., 18.];
        for fixed in [None, Some(([0., 0.], [1600., 600.]))] {
            let laid_out = |d| fixed.unwrap_or_else(|| region(d, VIEW));
            // Hiding, at `mid`: the content is laid out for no docks.
            let hide_from = placement(
                fit(laid_out(docks), region(docks, VIEW), VIEW),
                laid_out(docks).0,
                VIEW,
                region(docks, VIEW).0,
            );
            let hidden = fit(laid_out([0.; 4]), region([0.; 4], VIEW), VIEW);
            let progress = dock_slide_progress(docks, [0.; 4], mid);
            let shown = dock_slide_framing(
                hide_from,
                hidden,
                laid_out([0.; 4]).0,
                VIEW,
                region([0.; 4], VIEW).0,
                region(mid, VIEW).0,
                progress,
            );
            let corner = screen(shown, laid_out([0.; 4]).0, VIEW);
            // Cmd+B again: the layout returns to the docks; the slide reverses.
            let from = placement(shown, laid_out([0.; 4]).0, VIEW, region(mid, VIEW).0);
            let rest = fit(laid_out(docks), region(docks, VIEW), VIEW);
            let at = |edges| {
                let p = dock_slide_progress(mid, docks, edges);
                dock_slide_framing(
                    from,
                    rest,
                    laid_out(docks).0,
                    VIEW,
                    region(docks, VIEW).0,
                    region(edges, VIEW).0,
                    p,
                )
            };
            let reversed = at(mid);
            assert!(
                near(screen(reversed, laid_out(docks).0, VIEW), corner),
                "{fixed:?}"
            );
            assert!((reversed.zoom - shown.zoom).abs() < 1e-6);
            assert_eq!(at(docks), rest);
        }
    }

    #[test]
    fn degenerate_slides_rest_at_the_target() {
        let to = Framing {
            center: [1., 2.],
            zoom: 0.5,
        };
        let from = Placement {
            slack: [3., 4.],
            zoom: 1.,
        };
        assert_eq!(dock_slide_progress([5.; 4], [5.; 4], [9.; 4]), 1.);
        assert_eq!(dock_slide_progress([0.; 4], [f32::NAN; 4], [1.; 4]), 1.);
        assert_eq!(
            dock_slide_progress([0.; 4], [10., 0., 0., 0.], [-4., 0., 0., 0.]),
            0.
        );
        assert_eq!(
            dock_slide_progress([0.; 4], [10., 0., 0., 0.], [14., 0., 0., 0.]),
            1.
        );
        assert_eq!(
            dock_slide_framing(from, to, [0.; 2], VIEW, [0.; 2], [9.; 2], 1.),
            to
        );
        assert_eq!(
            dock_slide_framing(from, to, [0.; 2], VIEW, [0.; 2], [9.; 2], f32::NAN),
            to
        );
        let collapsed = Placement {
            slack: [0.; 2],
            zoom: 0.,
        };
        assert_eq!(
            dock_slide_framing(collapsed, to, [0.; 2], VIEW, [0.; 2], [9.; 2], 0.5),
            to
        );
    }

    #[test]
    fn skipped_frames_interpolate_and_land_exactly() {
        let wide = [52., 0., 0., 36.];
        let hide = DockSlide::new(wide, [0.; 4]);
        assert_eq!(hide.sample(0.), wide);
        assert_eq!(hide.sample(-1.), wide);
        assert!(hide.finished(0.5));
        assert_eq!(hide.sample(0.5), [0.; 4]);
        let mid = hide.sample(0.09);
        let reverse = DockSlide::new(mid, wide);
        assert_eq!(reverse.sample(0.), mid);
        assert_eq!(reverse.sample(5.), wide);
        assert!(DockSlide::new(wide, wide).finished(0.));
    }

    /// The largest edge step between frames `hz` apart, and when it ends.
    fn largest_step(path: &DockSlide, hz: f32) -> (f32, f32) {
        let mut largest = (0.0_f32, 0.0);
        let mut frame = 1;
        loop {
            let (a, b) = ((frame - 1) as f32 / hz, frame as f32 / hz);
            let step = (0..4)
                .map(|i| (path.sample(b)[i] - path.sample(a)[i]).abs())
                .fold(0.0_f32, f32::max);
            if step > largest.0 {
                largest = (step, b);
            }
            if path.finished(a) {
                return largest;
            }
            frame += 1;
        }
    }

    #[test]
    fn showing_and_hiding_ease_in_and_out_with_bounded_frame_steps() {
        let docks = [308., 48., 0., 36.];
        for (start, target) in [(docks, [0.; 4]), ([0.; 4], docks)] {
            let path = DockSlide::new(start, target);
            assert!(
                !path.finished(0.199) && path.finished(0.200),
                "a full sidebar takes 200 ms"
            );
            assert_eq!(path.sample(0.), start);
            assert_eq!(path.sample(0.200), target);
            // 1.5× the average speed at most: 308 px in 200 ms is 1.54 px/ms.
            for (hz, bound) in [(30., 77.1), (60., 38.6), (120., 19.3)] {
                let (step, _) = largest_step(&path, hz);
                assert!(step <= bound, "{start:?}: {step} px per frame at {hz} Hz");
            }
            // Gentle at both ends: the first and last 60 Hz frames move less
            // than a quarter of the largest one.
            let (peak, _) = largest_step(&path, 60.);
            let first = (path.sample(1. / 60.)[0] - start[0]).abs();
            let last = (target[0] - path.sample(0.2 - 1. / 60.)[0]).abs();
            assert!(
                first < peak / 4. && last < peak / 4.,
                "{first} {last} {peak}"
            );
            // Every edge moves by the same fraction: they leave and land
            // together, and never turn back.
            for ms in 0..=200 {
                let (now, later) = (
                    path.sample(ms as f32 / 1000.),
                    path.sample((ms + 1) as f32 / 1000.),
                );
                let fraction = (now[0] - start[0]) / (target[0] - start[0]);
                for i in [1, 3] {
                    assert!(((now[i] - start[i]) / (target[i] - start[i]) - fraction).abs() < 1e-5);
                }
                assert!(
                    (0..4).all(|i| (later[i] - now[i]) * (target[i] - start[i]) >= 0.),
                    "monotonic"
                );
            }
        }
        // Opening mirrors closing over the same travel.
        let (open, close) = (
            DockSlide::new([0.; 4], docks),
            DockSlide::new(docks, [0.; 4]),
        );
        for ms in 0..=220 {
            let s = ms as f32 / 1000.;
            assert!((open.sample(s)[0] - (docks[0] - close.sample(s)[0])).abs() < 1e-3);
        }
        // A short fold (to a rail) is quicker; malformed geometry lands at once.
        let fold = DockSlide::new([228., 0., 0., 36.], [60., 0., 0., 36.]);
        assert!(fold.finished(0.188) && !fold.finished(0.186));
        let broken = DockSlide::new([f32::NAN, 0., 0., 0.], [0.; 4]);
        assert!(broken.finished(-1.) && broken.finished(0.));
        assert_eq!(broken.sample(-1.), [0.; 4]);
        assert_eq!(broken.sample(0.), [0.; 4]);
        let unreachable = DockSlide::new([0.; 4], [f32::INFINITY, 0., 0., 0.]);
        assert!(
            unreachable.finished(0.),
            "a non-finite target never animates"
        );
        assert!(DockSlide::new(docks, docks).finished(0.));
    }

    #[test]
    fn a_steady_frame_rate_samples_the_wall_clock_exactly() {
        for hz in [30., 60., 120.] {
            let origin = 1234.5_f64;
            let mut clock = SlideClock::new(origin);
            for frame in 1..=30 {
                let wall = origin + frame as f64 / hz;
                assert_eq!(
                    clock.tick(wall),
                    (wall - origin) as f32,
                    "{hz} Hz frame {frame}"
                );
            }
        }
    }

    #[test]
    fn a_hitch_advances_at_most_one_late_frame_and_the_lag_stays_bounded() {
        let mut clock = SlideClock::new(0.);
        assert_eq!(clock.tick(1. / 60.), (1. / 60.) as f32);
        // A 61 ms frame advances 40 ms; the next normal frames keep 21 ms lag.
        let late = 1. / 60. + 0.061;
        assert!((clock.tick(late) - (late - 0.021) as f32).abs() < 1e-6);
        assert!((clock.tick(late + 1. / 60.) - (late + 1. / 60. - 0.021) as f32).abs() < 1e-6);
        // The largest edge step a hitch makes on a full sidebar: 40 ms of the
        // steepest part, not 61.
        let path = DockSlide::new([308., 48., 0., 36.], [0.; 4]);
        let mut clock = SlideClock::new(0.);
        let mut previous = path.sample(clock.tick(0.07));
        let next = path.sample(clock.tick(0.131));
        assert!(
            previous[0] - next[0] <= 2.31 * 40. + 0.5,
            "{}",
            previous[0] - next[0]
        );
        // Sustained 15 fps, then a 500 ms stall: never more than 120 ms behind,
        // and time never runs backwards.
        let mut clock = SlideClock::new(0.);
        let mut wall = 0.;
        let mut last = 0.;
        for gap in [1. / 15.; 20].into_iter().chain([0.5, 1. / 60.]) {
            wall += gap;
            let elapsed = clock.tick(wall);
            assert!(
                elapsed >= last && wall - elapsed as f64 <= 0.120 + 1e-6,
                "{wall} {elapsed}"
            );
            last = elapsed;
        }
        previous = path.sample(last);
        assert_eq!(previous, [0.; 4], "a stalled slide still lands");
    }

    /// Godot's Flat 3D Cmd+B hide at 120 Hz (curvetest2-120): each frame's
    /// wall time in ms from the toggle, with one 53.5 ms hitch after 71.2.
    const HITCH_AT_120_HZ_MS: [f64; 20] = [
        4.6, 15.1, 30.8, 39.2, 49.2, 57.6, 64.6, 71.2, 124.7, 135.5, 141.8, 148.4, 154.4, 160.5,
        166.6, 176.6, 183.6, 192.6, 202.2, 208.2,
    ];

    #[test]
    fn a_hitch_at_120_hz_advances_twice_the_recent_frame_time() {
        let path = DockSlide::new([308., 48., 0., 36.], [0.; 4]);
        // A 40 ms cap moved the full sidebar's edge 90 px in that frame.
        assert!(path.sample(0.0712)[0] - path.sample(0.1112)[0] > 90.);
        let mut clock = SlideClock::new(0.);
        let mut edge = path.sample(0.)[0];
        let mut worst = 0_f32;
        let mut before = 0.;
        for (i, ms) in HITCH_AT_120_HZ_MS.into_iter().enumerate() {
            let wall = ms / 1000.;
            let elapsed = clock.tick(wall);
            if i < 8 {
                assert_eq!(
                    elapsed, wall as f32,
                    "frame {i} before the hitch is on time"
                );
                before = elapsed;
            }
            if i == 8 {
                // Twice 8.4 ms, the median of the five frames before it.
                assert!(
                    (elapsed - before - 0.0168).abs() < 1e-5,
                    "{}",
                    elapsed - before
                );
            }
            assert!(wall - elapsed as f64 <= SLIDE_MAX_LAG + 1e-6, "frame {i}");
            let next = path.sample(elapsed)[0];
            worst = worst.max(edge - next);
            edge = next;
        }
        assert!(worst <= 38.4, "largest edge step {worst} px");
    }

    #[test]
    fn a_missed_vsync_at_60_or_120_hz_samples_the_wall_clock() {
        for hz in [60., 120.] {
            let mut clock = SlideClock::new(0.);
            let mut wall = 0.;
            let gaps = [1. / hz; 6]
                .into_iter()
                .chain([2. / hz])
                .chain([1. / hz; 3]);
            for (i, gap) in gaps.enumerate() {
                wall += gap;
                assert!(
                    (clock.tick(wall) - wall as f32).abs() < 1e-6,
                    "{hz} Hz frame {i}"
                );
            }
        }
    }

    #[test]
    fn at_30_hz_and_below_a_hitch_still_advances_40_ms() {
        for hz in [30., 24., 20., 15.] {
            let gaps = [1. / hz; 8]
                .into_iter()
                .chain([0.1, 1. / hz, 1. / hz, 0.25, 1. / hz]);
            let mut clock = SlideClock::new(0.);
            let (mut wall, mut dropped) = (0_f64, 0_f64);
            for (i, gap) in gaps.enumerate() {
                wall += gap;
                dropped = (dropped + (gap - 0.040).max(0.)).min(0.120);
                let elapsed = clock.tick(wall);
                assert!(
                    (elapsed - (wall - dropped) as f32).abs() < 1e-6,
                    "{hz} Hz frame {i}: {elapsed}"
                );
            }
        }
    }

    #[test]
    fn above_120_hz_steady_frames_and_a_missed_vsync_sample_the_wall_clock() {
        for hz in [144., 165., 240.] {
            let origin = 1234.5_f64;
            let mut clock = SlideClock::new(origin);
            for frame in 1..=30 {
                let wall = origin + frame as f64 / hz;
                assert_eq!(
                    clock.tick(wall),
                    (wall - origin) as f32,
                    "{hz} Hz frame {frame}"
                );
            }
            let mut wall = origin + 30. / hz;
            for (i, gap) in [2. / hz, 1. / hz, 1. / hz, 1. / hz].into_iter().enumerate() {
                wall += gap;
                assert!(
                    (clock.tick(wall) - (wall - origin) as f32).abs() < 1e-6,
                    "{hz} Hz frame {i} after a missed vsync"
                );
            }
        }
    }

    #[test]
    fn above_120_hz_a_hitch_advances_a_paced_frame_and_the_lag_stays_bounded() {
        // Godot's no-jump rule (judge_handoff): a step over 2.5 times its
        // larger neighbour is a jump. The 60 Hz floor let 144 Hz advance 2.4
        // frames, 165 Hz 2.75 and 240 Hz 4.
        for hz in [144., 165., 240.] {
            let frame = 1. / hz;
            let mut clock = SlideClock::new(0.);
            let mut wall = 0.;
            for _ in 0..8 {
                wall += frame;
                assert_eq!(clock.tick(wall), wall as f32, "{hz} Hz before the hitch");
            }
            let before = clock.elapsed();
            wall += 0.050;
            let advance = (clock.tick(wall) - before) as f64;
            assert!(
                (advance - 2. * frame / SLIDE_PACE_EARLY).abs() < 1e-5,
                "{hz} Hz: a 50 ms hitch advances {advance}"
            );
            assert!(advance < 2.5 * frame, "{hz} Hz: {advance} s is a jump");
            // Then normal frames keep the lag; the hitch is not replayed.
            let lag = wall - clock.elapsed() as f64;
            for _ in 0..10 {
                wall += frame;
                let elapsed = clock.tick(wall) as f64;
                assert!((wall - elapsed - lag).abs() < 1e-5, "{hz} Hz keeps pace");
            }
            // A stall never puts it more than 120 ms behind.
            for gap in [0.5, frame, frame] {
                wall += gap;
                assert!(
                    wall - clock.tick(wall) as f64 <= SLIDE_MAX_LAG + 1e-6,
                    "{hz} Hz"
                );
            }
        }
    }

    #[test]
    fn at_120_hz_a_missed_vsync_after_early_frames_still_samples_the_wall_clock() {
        // Jittery 120 Hz frames with a 7.6 ms median: the 60 Hz floor holds.
        let mut clock = SlideClock::new(0.);
        let mut wall = 0.;
        let gaps = [
            0.0076,
            0.0090,
            0.0076,
            0.0090,
            0.0076,
            0.0076,
            1. / 60.,
            0.0083,
        ];
        for (i, gap) in gaps.into_iter().enumerate() {
            wall += gap;
            assert!((clock.tick(wall) - wall as f32).abs() < 1e-6, "frame {i}");
        }
    }

    #[test]
    fn bursts_of_renders_never_cap_an_ordinary_120_hz_frame() {
        let mut clock = SlideClock::new(0.);
        let mut wall = 0.;
        for (i, gap) in [0.0005; 6]
            .into_iter()
            .chain([1. / 120., 0.0005])
            .enumerate()
        {
            wall += gap;
            assert!((clock.tick(wall) - wall as f32).abs() < 1e-6, "frame {i}");
        }
    }

    /// Godot's Flat 3D interrupt smoke at 120 fps (interrupt177, the Cmd+B
    /// show after a pinch): the slide clock at each frame in ms. No frame was
    /// capped, so these are the wall times since the slide began. Frames came
    /// about 4.5 ms apart; one came 15.31 ms after 98.27.
    const PINCH_SHOW_FAST_MS: [f64; 20] = [
        2.32, 13.73, 19.01, 23.17, 38.2, 47.06, 53.99, 62.38, 67.04, 73.85, 78.42, 82.75, 89.54,
        94.08, 98.27, 113.58, 118.97, 123.62, 132.25, 137.61,
    ];

    #[test]
    fn a_late_frame_among_fast_frames_moves_no_more_than_the_no_jump_rule_allows() {
        // judge_handoff: a step over 2.5 times its larger neighbour, plus
        // 0.25 px of drift, is a jump.
        let (spike, drift) = (2.5_f32, 0.25_f32);
        let path = DockSlide::new([0.; 4], [48., 0., 0., 36.]);
        // The 60 Hz floor let the late frame through: 5.73 px between 1.85
        // and 1.53, the failure.
        let late = path.sample(0.11358)[0] - path.sample(0.09827)[0];
        assert!(late > spike * 1.85 + drift, "{late}");
        let mut clock = SlideClock::new(0.);
        let mut edges = vec![path.sample(0.)[0]];
        let mut before = 0.;
        for (i, ms) in PINCH_SHOW_FAST_MS.into_iter().enumerate() {
            let wall = ms / 1000.;
            let elapsed = clock.tick(wall);
            if i < 4 {
                assert_eq!(elapsed, wall as f32, "frame {i} sets the pace on time");
            }
            if i == 15 {
                // 2.2 times 4.54 ms, the median of the five frames before it.
                let advance = (elapsed - before) as f64;
                assert!(
                    (advance - 2. * 0.00454 / SLIDE_PACE_EARLY).abs() < 1e-5,
                    "{advance}"
                );
            }
            assert!(wall - elapsed as f64 <= SLIDE_MAX_LAG + 1e-6, "frame {i}");
            before = elapsed;
            edges.push(path.sample(elapsed)[0]);
        }
        let steps: Vec<f32> = edges.windows(2).map(|pair| pair[1] - pair[0]).collect();
        for (i, step) in steps.iter().enumerate() {
            let previous = if i > 0 { steps[i - 1] } else { 0. };
            let next = steps.get(i + 1).copied().unwrap_or(0.);
            assert!(
                *step <= spike * previous.max(next) + drift,
                "frame {} moves {step} px, its neighbours {previous} and {next}",
                i + 1
            );
        }
    }

    #[test]
    fn queries_and_stale_frames_never_advance_the_clock() {
        let mut clock = SlideClock::new(10.);
        let elapsed = clock.tick(10.02);
        assert_eq!(clock.elapsed(), elapsed);
        assert_eq!(clock.elapsed(), elapsed);
        assert_eq!(clock.tick(10.02), elapsed, "the same frame");
        assert_eq!(clock.tick(10.01), elapsed, "a wall clock that went back");
        assert_eq!(clock.tick(f64::NAN), elapsed);
        assert_eq!(SlideClock::new(3.).elapsed(), 0.);
    }

    #[test]
    fn expansion_waits_briefly_for_a_late_resize_without_delaying_new_output() {
        assert!(hold_expansion_reflow(0., true));
        assert!(hold_expansion_reflow(1. / 60., true));
        assert!(!hold_expansion_reflow(1. / 60., false));
        assert!(!hold_expansion_reflow(0.05, true));
        let mut clock = ExpansionClock::default();
        assert_eq!(clock.progress(0.01, true), 0.);
        assert_eq!(clock.progress(0.01, true), 0.);
        assert_eq!(clock.progress(0.02, false), expansion_progress(0.01));
        assert_eq!(clock.progress(0.03, true), expansion_progress(0.01));
        assert_eq!(clock.progress(0.4, false), 1.);
    }

    #[test]
    fn pane_reveals_a_quarter_then_lands_without_a_jump() {
        assert_eq!(expansion_progress(0.), 0.);
        assert_eq!(expansion_progress(STEP), 0.25);
        assert_eq!(expansion_progress(0.08), 1. - 0.75_f32.powi(4));
        assert!(expansion_progress(0.31) > 0.999);
        assert_eq!(expansion_progress(0.32), 1.);
        assert_eq!(expansion_progress(10.), 1.);
        for ms in 0..320 {
            assert!(
                expansion_progress(ms as f32 / 1000.)
                    <= expansion_progress((ms + 1) as f32 / 1000.)
            );
        }
    }
}
