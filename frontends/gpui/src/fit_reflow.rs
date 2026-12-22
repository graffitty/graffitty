//! Fit to Pane / Fit to Main View that lands on Main View and makes this
//! window claim a new main area: one smooth change, no flicker.
//!
//! The Cmd+B model (`dock_slide`): the fit's first frame still shows the
//! view on screen and keeps an image of it. The claim goes out that frame;
//! the image stays until the server's `layout_applied` for that edit (or
//! `HOLD_LIMIT`). Then the camera animates as Godot's `_animate_inspection`
//! over the live, reflowed workspace, which is stretched per axis so the new
//! main area starts exactly where the old one was on screen and grows or
//! shrinks into its fitted rectangle.
use super::dock_slide::{Freeze, HOLD_LIMIT, Scaling, Shown, Step};
use super::*;
use std::time::Instant;

/// Holds that ended on `HOLD_LIMIT` rather than on `layout_applied`.
static HOLD_TIMEOUTS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A fit waiting for its main-area claim to reflow.
pub(super) struct Hold {
    /// The tab's main area the screen shows.
    pub area: [f32; 4],
    freeze: Freeze,
    /// The next frame is the capture frame.
    capture: bool,
    /// This window's area edit for the fit, once sent.
    edit: Option<u64>,
    target: Option<(u64, [f32; 4])>,
    /// That edit's `layout_applied` arrived.
    acknowledged: bool,
    /// The claim may still go out: an edit in flight delays it, or the
    /// server refused a stale one and it is offered again.
    waiting: bool,
}

impl Hold {
    pub fn new(area: [f32; 4]) -> Self {
        Self { area, freeze: Freeze::default(), capture: true, edit: None, target: None, acknowledged: false, waiting: true }
    }

    /// Keep the original capture and timeout while the keyboard changes height.
    fn retarget(&mut self, tab: u64, area: [f32; 4]) {
        if self.target.is_some_and(|(old_tab, old_area)| {
            old_tab == tab && graffitty_scene_core::main_follow::same_area(old_area, area)
        }) {
            return;
        }
        self.target = Some((tab, area));
        self.edit = None;
        self.acknowledged = false;
        self.waiting = true;
    }

    /// The server's `layout_applied` for `edit`. Only this fit's own edit
    /// releases the hold.
    pub fn applied(&mut self, edit: u64) {
        if self.edit == Some(edit) {
            self.acknowledged = true;
        }
    }

    /// The server refused `edit` (a stale revision): the claim is offered
    /// again, and the hold waits for that one.
    pub fn refused(&mut self, edit: u64) {
        if self.edit == Some(edit) {
            self.edit = None;
            self.acknowledged = false;
            self.waiting = true;
        }
    }

    /// Advances one frame. `sent`: this window's pending area edit after
    /// this frame's `sync_main_size`. `due`: the claim has yet to go out (an
    /// edit in flight delays it). With none sent and none due there is
    /// nothing to wait for.
    pub fn step(&mut self, frame: [f32; 4], sent: Option<u64>, due: bool, now: Instant) -> Step {
        let capture = std::mem::take(&mut self.capture);
        if self.edit.is_none() && self.waiting {
            self.edit = sent;
        }
        if self.edit.is_none() && !due {
            self.waiting = false;
        }
        let acknowledged = if self.edit.is_some() { self.acknowledged } else { !self.waiting };
        self.freeze.step_fit(frame, capture, now, acknowledged)
    }

    pub fn image_kept(&self) -> bool {
        self.freeze.image().borrow().is_some()
    }
}

/// The uniform projection that starts the camera over the reflowed area
/// `new`, and the per-axis stretch that puts it exactly where `old` was on
/// screen under `start`. The two areas share their on-screen centre and mean
/// scale, so the stretch only corrects the aspect.
pub fn reflowed_start(start: (f32, f32, f32), old: [f32; 4], new: [f32; 4]) -> ((f32, f32, f32), [f32; 2]) {
    let (scale, x, y) = start;
    let (ow, oh, nw, nh) = (old[2].max(1.), old[3].max(1.), new[2].max(1.), new[3].max(1.));
    let mean = scale * ((ow * oh) / (nw * nh)).sqrt();
    let center = [x + ow * scale * 0.5, y + oh * scale * 0.5];
    let projection = (mean, center[0] - nw * mean * 0.5, center[1] - nh * mean * 0.5);
    (projection, [ow * scale / (nw * mean), oh * scale / (nh * mean)])
}

/// The stretch at eased `weight`: `factor` at 0, none at 1.
pub fn factor_at(factor: [f32; 2], weight: f32) -> [f32; 2] {
    factor.map(|f| f.powf(1. - weight.clamp(0., 1.)))
}

/// The whole workspace `frame` scaled per axis by `factor` about the centre
/// of `area`, the main area on screen: what each window point shows.
pub fn stretch(frame: [f32; 4], area: [f32; 4], factor: [f32; 2]) -> Scaling {
    let center = [area[0] + area[2] * 0.5, area[1] + area[3] * 0.5];
    let source = [
        center[0] + (frame[0] - center[0]) / factor[0],
        center[1] + (frame[1] - center[1]) / factor[1],
        frame[2] / factor[0],
        frame[3] / factor[1],
    ];
    Scaling { frame, source, dest: frame }
}

/// Whether a Main View fit should defer to an active workspace-owning dock
/// slide instead of starting a competing `FitMotion` (whose `Hold::Capture`
/// would be shadowed by `dock_slide_frame` or whose plain motion would hide
/// `main_presented` before the slide's area offer).
pub(super) fn deferred_to_dock_slide(frames_main: bool, slide: Option<&dock::Slide>) -> bool {
    frames_main && dock_slide::owns_workspace_reflow(slide)
}

impl Desktop {
    /// Starts the animation of the fit the last action requested, from the
    /// view painted last. A fit onto Main View that makes this window claim
    /// a new main area holds the frame on screen first.
    pub(super) fn begin_requested_fit(&mut self, window: &Window, owner_window: bool, cx: &App) {
        let fallback = self.fit_fallback.take();
        if !std::mem::take(&mut self.fit_requested) {
            return;
        }
        let (Some(tab), Some((painted, shown))) = (self.tab, self.painted_tab) else { return };
        let Some(area) = self.tab_area(tab) else { return };
        if let Some(id) = fallback.filter(|id| self.framing == framing::FrameMode::Pane(*id)) {
            // The deliberate view before the fit, as Godot's navigation camera.
            let (scale, x, y) = self.fit_projection(window, area, self.previous_framing);
            let stable = self.previous_navigation.project(scale, x, y);
            self.pane_fit_fallback(id, window, area, stable);
            if dock_slide::release_for_fit(
                self.frames_main(),
                self.docks.slide.as_mut(),
                &mut self.docks.freeze,
            ) {
                self.record_resize_anchor(window);
            }
        }
        if painted != tab || self.fit_motion.is_some() {
            return;
        }
        if deferred_to_dock_slide(self.frames_main(), self.docks.slide.as_ref()) {
            return;
        }
        let start = shown;
        let end = self.sheet_projection(window, area);
        // A keyboard resize can change the main rectangle without moving the camera.
        let reflows = owner_window && self.main_area_claim(window, cx).is_some();
        if !reflows && (start.0 - end.0).abs() < 1e-4 && (start.1 - end.1).abs() < 0.5 && (start.2 - end.2).abs() < 0.5 {
            return;
        }
        self.fit_motion = Some(if reflows { framing::FitMotion::held(start, self.painted_area) } else { framing::FitMotion::new(start) });
    }

    /// How the workspace layer shows this frame while a reflowing fit holds
    /// or animates.
    pub(super) fn fit_reflow_frame(&mut self, window: &mut Window, cx: &App) -> Option<Shown> {
        let viewport = window.viewport_size();
        let frame = [0., self.tab_bar_height(), f32::from(viewport.width), f32::from(viewport.height) - self.chrome_height()];
        let tab = self.tab?;
        let area = self.landing_tab_area(tab)?;
        let target = self.main_area(window);
        let sent = self.main_size.layout_for_fit(tab, target);
        let due = self.fit_motion.as_ref()?.reflows() && self.main_area_claim(window, cx).is_some();
        let motion = self.fit_motion.as_mut()?;
        if let Some(hold) = motion.hold_mut() {
            hold.retarget(tab, target);
            let image = hold.freeze.image();
            match hold.step(frame, sent, due, Instant::now()) {
                Step::Capture(scaling) => {
                    window.request_animation_frame();
                    return Some(Shown::Capture(scaling, image));
                }
                Step::Held(scaling) if hold.image_kept() => {
                    window.request_animation_frame();
                    return Some(Shown::Held(scaling, image));
                }
                Step::TimedOut => {
                    let count = HOLD_TIMEOUTS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                    eprintln!("Fit: no layout_applied within {} ms; animating anyway ({count} so far)", HOLD_LIMIT.as_millis());
                }
                // Applied, or the capture failed: animate now.
                Step::Held(_) | Step::Applied => {}
            }
            motion.release(area);
            self.sync_driven_layout();
        }
        let motion = self.fit_motion.as_ref()?;
        let factor = motion.stretch()?;
        let weight = motion.weight();
        window.request_animation_frame();
        let (scale, x, y) = self.sheet_projection(window, area);
        let shown = [x, y + self.tab_bar_height(), area[2] * scale, area[3] * scale];
        Some(Shown::Live(stretch(frame, shown, factor_at(factor, weight))))
    }
}

#[cfg(test)]
mod tests {
    use super::{Hold, factor_at, reflowed_start, stretch};
    use crate::dock_slide::{HOLD_LIMIT, Scaling, Step};
    use crate::framing::FitMotion;
    use std::time::{Duration, Instant};

    const FRAME: [f32; 4] = [0., 32., 1000., 600.];
    const STEP: Duration = Duration::from_millis(16);

    fn rect((scale, x, y): (f32, f32, f32), area: [f32; 4]) -> [f32; 4] {
        [x, y, area[2] * scale, area[3] * scale]
    }

    fn close(a: [f32; 4], b: [f32; 4]) -> bool {
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-3)
    }

    /// The fit's first frame keeps the view on screen; that image stays until
    /// this window's own edit is acknowledged; then the animation starts once.
    #[test]
    fn holds_until_its_own_layout_applied() {
        let t = Instant::now();
        let mut hold = Hold::new([0., 32., 800., 600.]);
        let identity = Scaling { frame: FRAME, source: FRAME, dest: FRAME };
        assert_eq!(hold.step(FRAME, Some(7), false, t), Step::Capture(identity));
        assert_eq!(hold.step(FRAME, Some(7), false, t + STEP), Step::Held(identity));
        hold.applied(6);
        hold.applied(8);
        assert_eq!(hold.step(FRAME, Some(8), false, t + 2 * STEP), Step::Held(identity), "other edits never release it");
        hold.applied(7);
        assert_eq!(hold.step(FRAME, Some(8), false, t + 3 * STEP), Step::Applied);
    }

    #[test]
    fn keyboard_retarget_keeps_the_capture_and_waits_for_the_latest_edit() {
        let t = Instant::now();
        let mut hold = Hold::new(FRAME);
        hold.retarget(1, [0., 32., 800., 360.]);
        assert!(matches!(hold.step(FRAME, Some(7), true, t), Step::Capture(_)));
        hold.applied(7);
        hold.retarget(1, [0., 32., 800., 480.]);
        let taller = [0., 32., 1000., 720.];
        assert!(matches!(hold.step(taller, None, true, t + STEP), Step::Capture(_)));
        assert!(matches!(hold.step(taller, Some(8), false, t + 2 * STEP), Step::Held(_)));
        hold.applied(8);
        assert_eq!(hold.step(taller, None, false, t + 3 * STEP), Step::Applied);
    }

    #[test]
    fn repeated_keyboard_resizes_do_not_extend_the_fit_timeout() {
        let t = Instant::now();
        let mut hold = Hold::new(FRAME);
        hold.step(FRAME, Some(7), false, t);
        let first = t + STEP;
        let resized = [0., 32., 1000., 720.];
        assert!(matches!(hold.step(resized, Some(7), false, first), Step::Capture(_)));
        assert_eq!(hold.step(FRAME, Some(7), false, first + HOLD_LIMIT), Step::TimedOut);
    }

    /// A silent server holds the frame for at most HOLD_LIMIT.
    #[test]
    fn an_unresponsive_server_holds_briefly() {
        let t = Instant::now();
        let mut hold = Hold::new([0., 32., 800., 600.]);
        hold.step(FRAME, Some(3), false, t);
        let first = t + STEP;
        assert!(matches!(hold.step(FRAME, Some(3), false, first), Step::Held(_)));
        assert!(matches!(hold.step(FRAME, Some(3), false, first + HOLD_LIMIT - STEP), Step::Held(_)));
        assert_eq!(hold.step(FRAME, Some(3), false, first + HOLD_LIMIT), Step::TimedOut);
    }

    /// No claim went out and none is due: nothing to wait for, and a later
    /// edit is not this fit's.
    #[test]
    fn no_edit_releases_at_once() {
        let t = Instant::now();
        let mut hold = Hold::new([0., 32., 800., 600.]);
        assert!(matches!(hold.step(FRAME, None, false, t), Step::Capture(_)));
        assert_eq!(hold.step(FRAME, Some(9), false, t + STEP), Step::Applied);
    }

    /// A title click's focus edit is in flight: the claim waits for it, and
    /// the hold waits for the claim, then for that claim's acknowledgement.
    #[test]
    fn a_delayed_claim_is_still_waited_for() {
        let t = Instant::now();
        let mut hold = Hold::new([0., 32., 800., 600.]);
        assert!(matches!(hold.step(FRAME, None, true, t), Step::Capture(_)));
        assert!(matches!(hold.step(FRAME, None, true, t + STEP), Step::Held(_)), "the claim has not gone out yet");
        assert!(matches!(hold.step(FRAME, Some(12), false, t + 2 * STEP), Step::Held(_)), "it went out");
        hold.applied(12);
        assert_eq!(hold.step(FRAME, None, false, t + 3 * STEP), Step::Applied);
    }

    /// The server refused the claim's stale revision: the hold waits for the
    /// claim offered again, never releasing on the refusal itself.
    #[test]
    fn a_refused_claim_waits_for_its_retry() {
        let t = Instant::now();
        let mut hold = Hold::new([0., 32., 800., 600.]);
        hold.step(FRAME, Some(4), false, t);
        hold.refused(3);
        assert!(matches!(hold.step(FRAME, Some(4), false, t + STEP), Step::Held(_)), "another edit's refusal changes nothing");
        hold.refused(4);
        assert!(matches!(hold.step(FRAME, None, true, t + 2 * STEP), Step::Held(_)), "refused: waiting for the retry");
        hold.applied(4);
        assert!(matches!(hold.step(FRAME, Some(5), false, t + 3 * STEP), Step::Held(_)), "the retry is the one to acknowledge");
        hold.applied(5);
        assert_eq!(hold.step(FRAME, None, false, t + 4 * STEP), Step::Applied);
    }

    #[test]
    fn keyboard_fit_keeps_the_painted_aspect_until_release() {
        let wide = [0., 0., 800., 360.];
        let square = [0., 0., 800., 800.];
        let start = (0.45, 10., 20.);
        let mut motion = FitMotion::held(start, wide);
        assert_eq!(motion.held_area().unwrap_or(square), wide);
        motion.release(square);
        assert_eq!(motion.held_area(), None);
        let (scale, _, _) = motion.start();
        let [x, y] = motion.stretch().unwrap();
        assert!((scale * square[2] * x - start.0 * wide[2]).abs() < 0.001);
        assert!((scale * square[3] * y - start.0 * wide[3]).abs() < 0.001);
    }

    /// One swap: a held motion projects its start, then animates from the
    /// reflowed start once released, and is never held again.
    #[test]
    fn a_held_fit_animates_once_released() {
        let start = (0.5, 100., 80.);
        let (old, new) = ([0., 32., 800., 600.], [0., 32., 1000., 600.]);
        let mut motion = FitMotion::held(start, old);
        let target = (1., 0., 0.);
        assert!(motion.reflows() && !motion.finished());
        assert_eq!(motion.project(target, [500., 300.]), start, "the view on screen while held");
        motion.release(new);
        assert!(motion.hold_mut().is_none() && motion.stretch().is_some());
        let (reflowed, _) = reflowed_start(start, old, new);
        let near = |(a, b, c): (f32, f32, f32), (x, y, z): (f32, f32, f32)| (a - x).abs() < 1e-4 && (b - y).abs() < 0.01 && (c - z).abs() < 0.01;
        assert!(near(motion.project(target, [500., 300.]), reflowed), "the animation starts from the reflowed start");
        motion.release(new);
        assert!(near(motion.project(target, [500., 300.]), reflowed), "releasing twice changes nothing");
        assert!(motion.weight() < 0.01 && !motion.finished());
    }

    /// The Metal pass shows the backdrop where a shrinking stretch reaches
    /// past the workspace, and the stretched content inside.
    #[cfg(native_metal)]
    #[test]
    fn metal_stretch_beyond_the_workspace_shows_the_backdrop() {
        let Some(device) = metal::Device::system_default() else { return };
        let desc = metal::TextureDescriptor::new();
        desc.set_pixel_format(metal::MTLPixelFormat::BGRA8Unorm);
        desc.set_width(8);
        desc.set_height(2);
        desc.set_storage_mode(metal::MTLStorageMode::Shared);
        desc.set_usage(metal::MTLTextureUsage::ShaderRead);
        let source = device.new_texture(&desc);
        let pixels: Vec<u8> = (0..2).flat_map(|_| (0..8u8).flat_map(|x| [20 + 30 * x, 0, 0, 255])).collect();
        source.replace_region(metal::MTLRegion::new_2d(0, 0, 8, 2), 0, pixels.as_ptr().cast(), 8 * 4);
        let frame = [0., 0., 8., 2.];
        // Half width about the centre: columns 2..6 show the whole workspace.
        let scaling = stretch(frame, frame, [0.5, 1.]);
        let queue = device.new_command_queue();
        let commands = queue.new_command_buffer();
        let output = crate::dock_slide::render_stretch_for_tests(&source, commands, scaling, [0., 0., 0.5, 0.5]);
        let read = device.new_texture(&desc);
        let origin = metal::MTLOrigin { x: 0, y: 0, z: 0 };
        let blit = commands.new_blit_command_encoder();
        blit.copy_from_texture(&output, 0, 0, origin, metal::MTLSize { width: 8, height: 2, depth: 1 }, &read, 0, 0, origin);
        blit.end_encoding();
        commands.commit();
        commands.wait_until_completed();
        let mut out = vec![0u8; 8 * 2 * 4];
        read.get_bytes(out.as_mut_ptr().cast(), 8 * 4, metal::MTLRegion::new_2d(0, 0, 8, 2), 0);
        for x in 0..8usize {
            let px = &out[x * 4..x * 4 + 4];
            match scaling.sample_point([x as f32 + 0.5, 0.5]) {
                None => assert_eq!(px, [128, 0, 0, 128], "x={x} shows the backdrop"),
                Some([sx, _]) => {
                    let expected = 20. + 30. * (sx - 0.5).clamp(0., 7.);
                    assert!((px[0] as f32 - expected).abs() <= 1.5 && px[3] == 255, "x={x}: {px:?} vs {expected}");
                }
            }
        }
        assert!(scaling.sample_point([0.5, 0.5]).is_none() && scaling.sample_point([7.5, 0.5]).is_none());
    }

    /// At the first animated frame the reflowed area, stretched, covers
    /// exactly the old area's rectangle on screen; at the end nothing is
    /// stretched.
    #[test]
    fn the_stretch_starts_on_the_old_rect_and_ends_at_the_fit() {
        let start = (0.4, 120., 60.);
        let (old, new) = ([0., 32., 800., 600.], [228., 32., 1052., 652.]);
        let (projection, factor) = reflowed_start(start, old, new);
        let shown = rect(projection, new);
        let scaling = stretch(FRAME, shown, factor_at(factor, 0.));
        // Where the reflowed area's corners land after the stretch.
        let to_screen = |p: [f32; 2]| {
            let [sx, sy, sw, sh] = scaling.source;
            [scaling.dest[0] + (p[0] - sx) / sw * scaling.dest[2], scaling.dest[1] + (p[1] - sy) / sh * scaling.dest[3]]
        };
        let a = to_screen([shown[0], shown[1]]);
        let b = to_screen([shown[0] + shown[2], shown[1] + shown[3]]);
        assert!(close([a[0], a[1], b[0] - a[0], b[1] - a[1]], rect(start, old)), "{a:?} {b:?} vs {:?}", rect(start, old));
        assert_eq!(factor_at(factor, 1.), [1., 1.]);
        let end = stretch(FRAME, shown, [1., 1.]);
        assert_eq!(end.source, end.dest);
        // Midway the stretch is between the two.
        let middle = factor_at(factor, 0.5);
        for axis in 0..2 {
            let (lo, hi) = (factor[axis].min(1.), factor[axis].max(1.));
            assert!(middle[axis] >= lo && middle[axis] <= hi);
        }
    }

    /// The area grows wider than it was: at the start the reflowed panes are
    /// squeezed horizontally, never vertically beyond the mean.
    #[test]
    fn growing_wider_squeezes_then_relaxes() {
        let (_, factor) = reflowed_start((1., 0., 0.), [0., 0., 800., 600.], [0., 0., 1000., 600.]);
        assert!(factor[0] < 1. && factor[1] > 1.);
        assert!((factor[0] * factor[1] - 1.).abs() < 1e-5, "mean scale preserved");
        let same = reflowed_start((0.7, 5., 9.), [0., 0., 800., 600.], [0., 0., 800., 600.]);
        assert_eq!(same, ((0.7, 5., 9.), [1., 1.]));
    }

    /// Outside the window's workspace the stretch shows the backdrop.
    #[test]
    fn content_beyond_the_workspace_is_backdrop() {
        let scaling = stretch(FRAME, [400., 232., 200., 200.], [0.5, 0.5]);
        assert_eq!(scaling.sample_point([500., 332.]), Some([500., 332.]));
        assert_eq!(scaling.sample_point([1., 33.]), None);
    }

    /// Mirrors Godot `flat_3d_dock_slide_smoke.gd` (`DOCK_SLIDE_HANDOFF=1`):
    /// with a remote client owning an opposite-aspect Main area (`REMOTE_AREA`),
    /// zoomed-out Cmd+B keeps the camera pinned and holds layout; `FitToMainView`
    /// while the owner is active has its claim refused and returns to the exact
    /// starting letterboxed Main View with unit stretch; once the owner goes quiet,
    /// `FitToMainView` holds the captured frame (`identity` scaling) until
    /// `layout_applied` arrives and then releases with zero corner jump onto the
    /// local Main area.
    #[test]
    fn remote_owner_handoff_refused_then_accepted_keeps_corners_continuous_and_holds_frame() {
        use crate::framing::{FrameMode, MainSize, Navigation, SizeOwner, rebase_navigation_for_frame};
        use graffitty_scene_core::main_detent::fit_in_insets;

        const TAB: u64 = 1;
        const TOP: f32 = 32.;
        let body = [FRAME[2], FRAME[3]];
        let shown = [220., 0., 0., 0.];
        let hidden = [0.; 4];
        // Opposite aspect ratio owned by another client vs this window's local area.
        let remote_area = [0., TOP, 1600., 480.];
        let local_area = [shown[0], TOP, body[0] - shown[0], body[1]];
        let identity = Scaling { frame: FRAME, source: FRAME, dest: FRAME };

        let mut main_size = MainSize::default();
        main_size.set_size_owner(TAB, SizeOwner::Other);
        assert_eq!(main_size.size_owner(TAB), SizeOwner::Other);

        // 1. handoff-fit-all -> handoff-show-zoomed-out: zoomed-out Cmd+B moves nothing
        //    and holds pre-toggle layout insets without altering the remote area.
        let fit_hidden = fit_in_insets(body, hidden, remote_area, remote_area, 1.);
        let fit_shown = fit_in_insets(body, shown, remote_area, remote_area, 1.);
        let zoomed_view = (0.35_f32, 240., 180.);
        let zoomed_nav = Navigation::default().rebased(FrameMode::All, zoomed_view, fit_hidden);
        let rebased = rebase_navigation_for_frame(
            FrameMode::All,
            zoomed_nav,
            false,
            body,
            body,
            TOP,
            TOP,
            remote_area,
            remote_area,
            zoomed_view,
            hidden,
            shown,
            fit_shown,
        )
        .expect("zoomed-out Cmd+B rebases");
        let after_toggle = rebased.project(fit_shown.0, fit_shown.1, fit_shown.2);
        assert!(
            (after_toggle.0 - zoomed_view.0).abs() < 1e-4
                && (after_toggle.1 - zoomed_view.1).abs() < 0.01
                && (after_toggle.2 - zoomed_view.2).abs() < 0.01,
            "zoomed-out Cmd+B drifted view: {after_toggle:?} vs {zoomed_view:?}"
        );
        main_size.hold_layout(true, hidden, Some(TAB));
        assert_eq!(main_size.peek_layout_insets(shown, true, Some(TAB)), hidden);

        // 2. handoff-main (owner still active): claim refused -> remote area kept,
        //    fit returns to the exact starting letterboxed Main View with no stretch.
        main_size.release_layout();
        main_size.request_claim(Some(TAB));
        main_size.record_offer(TAB, local_area, 41);
        assert_eq!(
            main_size.tab_area(TAB, Some(remote_area)),
            Some(remote_area),
            "in-flight claim on another owner's tab keeps server area"
        );
        // Server refuses claim; owner stays Other and area stays remote_area.
        main_size.ticket = None;
        main_size.acknowledge_offer(10);
        main_size.set_size_owner(TAB, SizeOwner::Other);
        assert_eq!(main_size.tab_area(TAB, Some(remote_area)), Some(remote_area));

        let mut refused_motion = FitMotion::held(after_toggle, remote_area);
        refused_motion.release(remote_area);
        assert_eq!(refused_motion.stretch(), None, "unchanged area needs no stretch");
        assert_eq!(refused_motion.start(), after_toggle);
        let centre = [shown[0] + (body[0] - shown[0]) * 0.5, body[1] * 0.5];
        let refused_start = refused_motion.project(fit_shown, centre);
        assert_eq!(refused_start, after_toggle, "refused fit starts continuously from after_toggle");
        let began = refused_motion.began();
        for step in 1..=25u64 {
            refused_motion.tick(began + Duration::from_millis(step * 16));
        }
        assert!(refused_motion.finished());
        assert_eq!(
            refused_motion.project(fit_shown, centre),
            fit_shown,
            "refused claim lands back on the remote owner's letterboxed Main View"
        );

        // 3. handoff-main-claim (owner quiet): Hold keeps identical capture scaling
        //    until layout_applied(42) arrives, then releases with zero corner jump.
        let t = Instant::now();
        let mut hold = Hold::new(remote_area);
        assert_eq!(hold.step(FRAME, Some(42), true, t), Step::Capture(identity));
        assert_eq!(hold.step(FRAME, Some(42), true, t + STEP), Step::Held(identity));
        hold.applied(42);
        assert_eq!(hold.step(FRAME, None, false, t + 2 * STEP), Step::Applied);

        main_size.set_size_owner(TAB, SizeOwner::SelfOwned);
        main_size.driven = Some((TAB, local_area));
        assert_eq!(main_size.tab_area(TAB, Some(local_area)), Some(local_area));

        let mut accepted_motion = FitMotion::held(after_toggle, remote_area);
        assert!(accepted_motion.is_held());
        assert_eq!(accepted_motion.project(fit_in_insets(body, shown, local_area, local_area, 1.), centre), after_toggle);
        accepted_motion.release(local_area);
        assert!(!accepted_motion.is_held());
        let factor = accepted_motion.stretch().expect("aspect change produces stretch");
        let shown_rect = rect(accepted_motion.start(), local_area);
        let scaling = stretch(FRAME, shown_rect, factor_at(factor, 0.));
        let to_screen = |p: [f32; 2]| {
            let [sx, sy, sw, sh] = scaling.source;
            [
                scaling.dest[0] + (p[0] - sx) / sw * scaling.dest[2],
                scaling.dest[1] + (p[1] - sy) / sh * scaling.dest[3],
            ]
        };
        let tl = to_screen([shown_rect[0], shown_rect[1]]);
        let br = to_screen([shown_rect[0] + shown_rect[2], shown_rect[1] + shown_rect[3]]);
        assert!(
            close([tl[0], tl[1], br[0] - tl[0], br[1] - tl[1]], rect(after_toggle, remote_area)),
            "released reflowed corners must match held remote rect: {tl:?}..{br:?} vs {:?}",
            rect(after_toggle, remote_area)
        );
        assert_eq!(factor_at(factor, 1.), [1., 1.], "stretch relaxes completely at landing");
    }

    /// Mirrors `fit_reflow_smoke.gd` workspace bounds below the tab bar:
    /// hold capture and stretch stay within `[0, 40, 800, 460]`, never sample
    /// tab-bar chrome (`y < 40`), and register `NEW` corners onto `OLD`.
    #[test]
    fn fit_reflow_frame_stays_below_tab_bar_and_never_samples_chrome() {
        const BOUNDS: [f32; 4] = [0., 40., 800., 460.];
        const OLD: [f32; 4] = [200., 140., 400., 300.];
        const NEW: [f32; 4] = [150., 140., 500., 300.];

        let t = Instant::now();
        let mut hold = Hold::new(OLD);
        let identity = Scaling { frame: BOUNDS, source: BOUNDS, dest: BOUNDS };
        assert_eq!(hold.step(BOUNDS, Some(1), false, t), Step::Capture(identity));
        assert_eq!(hold.step(BOUNDS, Some(1), false, t + STEP), Step::Held(identity));
        assert_eq!(identity.sample_point([400., 20.]), None, "tab bar is outside the hold overlay");
        assert_eq!(identity.sample_point([400., 290.]), Some([400., 290.]));

        let (projection, factor) = reflowed_start((1., OLD[0], OLD[1]), OLD, NEW);
        let shown = rect(projection, NEW);
        let scaling = stretch(BOUNDS, shown, factor_at(factor, 0.));
        assert_eq!(scaling.frame, BOUNDS);
        assert_eq!(scaling.dest, BOUNDS);
        assert_eq!(scaling.sample_point([400., 20.]), None, "tab bar is outside the stretched overlay");
        let to_screen = |p: [f32; 2]| {
            let [sx, sy, sw, sh] = scaling.source;
            [scaling.dest[0] + (p[0] - sx) / sw * scaling.dest[2], scaling.dest[1] + (p[1] - sy) / sh * scaling.dest[3]]
        };
        let tl = to_screen([shown[0], shown[1]]);
        let br = to_screen([shown[0] + shown[2], shown[1] + shown[3]]);
        assert!(close([tl[0], tl[1], br[0] - tl[0], br[1] - tl[1]], OLD), "{tl:?}..{br:?} vs {OLD:?}");
    }

    /// `FitToMainView` during `SlideHold::Wait`/`Capture` defers to the active
    /// dock slide instead of starting a `FitMotion::held` whose `Shown::Capture`
    /// would be shadowed by `dock_slide_frame`. Once a fit leaves Main View (or
    /// the slide is panel-only), fits proceed without deferring.
    #[test]
    fn main_view_fit_defers_to_workspace_dock_slide_and_not_panel_only_slide() {
        use super::deferred_to_dock_slide;
        use crate::dock::{Slide, SlideHold, SlideStart};
        use crate::dock_slide::{Freeze, release_for_fit};

        for hold in [SlideHold::Capture, SlideHold::Wait, SlideHold::Off] {
            let mut slide = Slide::new(true, SlideStart::Shown, hold, true);
            let mut freeze = (hold != SlideHold::Off).then(Freeze::default);
            assert!(deferred_to_dock_slide(true, Some(&slide)));
            assert!(!deferred_to_dock_slide(false, Some(&slide)));

            assert!(release_for_fit(false, Some(&mut slide), &mut freeze));
            assert!(freeze.is_none());
            assert_eq!(slide.hold(), SlideHold::Off);
            assert!(!deferred_to_dock_slide(true, Some(&slide)));
            assert!(!deferred_to_dock_slide(false, Some(&slide)));
        }

        let panel_only = Slide::new(true, SlideStart::Shown, SlideHold::Off, false);
        assert!(!deferred_to_dock_slide(true, Some(&panel_only)));
        assert!(!deferred_to_dock_slide(true, None));
    }

    /// Single-pane `FitToPane` (`Cmd+Enter`) during `SlideHold::Capture`,
    /// `SlideHold::Wait`, or mid-slide in either hide or show direction:
    /// `previous_framing` (`Main`) and `framing` (`Pane(id)` spanning Main)
    /// both frame Main View, so `slides_main_projection` slides both identically,
    /// `already_fitted` triggers the `PaneOverview` fallback, and
    /// `release_for_fit` immediately releases the dock hold so the fit animates
    /// live instead of deferring to the dock slide.
    #[test]
    fn single_pane_fit_fallback_matches_during_dock_slide_and_releases_hold() {
        use super::deferred_to_dock_slide;
        use crate::dock::{Slide, SlideHold, SlideStart};
        use crate::dock_slide::{
            Freeze, release_for_fit, resting_placement, slides_main_projection,
            sliding_main_projection,
        };
        use crate::framing::{FrameMode, Framed, Navigation, already_fitted, fit_endpoints, pane_fit_target};
        use graffitty_scene_core::main_detent::fit_in_insets;

        let viewport = [1280., 728.];
        let shown = [200., 0., 0., 0.];
        let hidden = [0.; 4];
        let mid = [100., 0., 0., 0.];

        let cases = [
            // (hide, area, start_insets, target_insets, edges, hold)
            (true, [200., 32., 1080., 728.], shown, hidden, shown, SlideHold::Wait),
            (true, [200., 32., 1080., 728.], shown, hidden, mid, SlideHold::Off),
            (true, [200., 32., 1080., 728.], shown, hidden, shown, SlideHold::Capture),
            (false, [0., 32., 1280., 728.], hidden, shown, hidden, SlideHold::Wait),
            (false, [0., 32., 1280., 728.], hidden, shown, mid, SlideHold::Off),
            (false, [0., 32., 1280., 728.], hidden, shown, hidden, SlideHold::Capture),
        ];

        for (hide, area, start, target, edges, hold) in cases {
            let start_kind = if hide { SlideStart::Shown } else { SlideStart::Collapsed };
            let mut slide = Slide::new(hide, start_kind, hold, true);
            let mut freeze = (hold != SlideHold::Off).then(Freeze::default);
            let fit_insets = if hold == SlideHold::Capture { start } else { target };
            let fit_at = |insets| fit_in_insets(viewport, insets, area, area, 1.);
            let resting = fit_at(fit_insets);
            let framed = slide.on_screen_layout(shown);
            let from = slide.placement_from(|| {
                resting_placement(false, resting, area, viewport, [framed, start], || fit_at(framed))
            });
            let (sliding, _) =
                sliding_main_projection(resting, area, viewport, [start, fit_insets, edges], from);

            // Control: when `edges != fit_insets` (`Wait` and mid-slide), comparing an
            // unslid `previous_framing` against the slid `Pane(id)` base projection fails.
            if edges != fit_insets {
                assert!(
                    !already_fitted(resting, sliding),
                    "control: unslid {resting:?} vs slid {sliding:?} diverges (hide={hide}, hold={hold:?})"
                );
            }

            // Both `previous_framing` (`Main`) and `framing` (`Pane(id)` spanning Main)
            // frame Main View, so both receive the sliding projection; non-Main modes do not.
            assert!(slides_main_projection(Some(&slide), true, true));
            assert!(!slides_main_projection(Some(&slide), true, false));
            assert!(!slides_main_projection(Some(&slide), false, true));

            let main = Framed { mode: FrameMode::Main, navigation: Navigation::default() };
            let (current, previous) = fit_endpoints(main, main, FrameMode::Pane(7));
            let spans = |mode: FrameMode| mode.frames_main(area, || pane_fit_target(area, area, area));
            let project = |view: Framed| {
                let fit = if slides_main_projection(Some(&slide), spans(current.mode), spans(view.mode)) {
                    sliding
                } else {
                    resting
                };
                view.navigation.project(fit.0, fit.1, fit.2)
            };
            let stable = project(previous);
            let base = project(current);
            assert_eq!(stable, sliding);
            assert_eq!(base, sliding);
            let half = [area[0], area[1], area[2] / 2., area[3]];
            // A full-height split still spans Main on the vertical axis.
            assert!(current.mode.frames_main(area, || pane_fit_target(half, area, area)));
            let quarter = [half[0], half[1], half[2], half[3] / 2.];
            assert!(!current.mode.frames_main(area, || pane_fit_target(quarter, area, area)));
            assert!(
                already_fitted(stable, base),
                "single-pane Cmd+Enter must trigger PaneOverview fallback (hide={hide}, hold={hold:?})"
            );

            // Fallback switches to `PaneOverview` (`frames_main = false`) and releases the dock hold.
            let fallback = FrameMode::PaneOverview(7);
            assert!(release_for_fit(spans(fallback), Some(&mut slide), &mut freeze));
            assert!(freeze.is_none());
            assert_eq!(slide.hold(), SlideHold::Off);
            assert!(!slide.moves_workspace());
            assert!(slide.workspace_released());
            assert!(!deferred_to_dock_slide(false, Some(&slide)));
        }
    }

    /// While a reflowing fit is held, the graph projection stays pinned to the
    /// held `old_area` and `start` view; on the exact frame `layout_applied`
    /// releases the hold, `held_area()` clears to `None` and the reflowed
    /// projection + initial stretch place sockets of `new_area` onto the held
    /// frame's screen coordinates with zero 1-frame lag.
    #[test]
    fn held_fit_release_updates_graph_projection_on_the_same_frame() {
        let old_area = [0., 32., 800., 600.];
        let new_area = [228., 32., 1052., 652.];
        let start = (0.5_f32, 100., 80.);
        let target = (1.0_f32, 0., 0.);
        let centre = [FRAME[0] + FRAME[2] * 0.5, FRAME[1] + FRAME[3] * 0.5];
        let diagram_project = |area: [f32; 4], (scale, x, y): (f32, f32, f32), sheet: [f32; 2]| -> [f32; 2] {
            let origin = [area[0] - x / scale, area[1] - y / scale];
            [(sheet[0] - origin[0]) * scale, (sheet[1] - origin[1]) * scale]
        };

        let t = Instant::now();
        let mut motion = FitMotion::held(start, old_area);
        let identity = Scaling { frame: FRAME, source: FRAME, dest: FRAME };

        // Capture and held frames keep the graph projected on old_area at start.
        {
            let hold = motion.hold_mut().expect("held fit owns hold");
            assert_eq!(hold.step(FRAME, Some(7), false, t), Step::Capture(identity));
            assert_eq!(hold.step(FRAME, Some(7), false, t + STEP), Step::Held(identity));
        }
        assert_eq!(motion.held_area(), Some(old_area));
        let held_area = motion.held_area().unwrap_or(new_area);
        assert_eq!(held_area, old_area);
        assert_eq!(motion.project(target, centre), start);
        let held_socket = |u: f32, v: f32| {
            diagram_project(held_area, start, [old_area[0] + u * old_area[2], old_area[1] + v * old_area[3]])
        };

        // Once layout_applied acknowledges edit 7, releasing on the same frame
        // switches immediately to new_area and its reflowed projection + stretch.
        {
            let hold = motion.hold_mut().expect("held fit owns hold");
            hold.applied(7);
            assert_eq!(hold.step(FRAME, None, false, t + 2 * STEP), Step::Applied);
        }
        motion.release(new_area);
        assert_eq!(motion.held_area(), None);
        assert!(motion.hold_mut().is_none());

        let live_area = motion.held_area().unwrap_or(new_area);
        assert_eq!(live_area, new_area);
        let (expected_start, expected_factor) = reflowed_start(start, old_area, new_area);
        let released = motion.project(target, centre);
        assert_eq!(released, motion.start());
        assert_eq!(motion.weight(), 0.);
        assert!(
            (released.0 - expected_start.0).abs() < 1e-4
                && (released.1 - expected_start.1).abs() < 1e-3
                && (released.2 - expected_start.2).abs() < 1e-3,
            "released projection {released:?} != expected {expected_start:?}"
        );
        let factor = motion.stretch().expect("aspect change produces stretch");
        assert!(
            (factor[0] - expected_factor[0]).abs() < 1e-4 && (factor[1] - expected_factor[1]).abs() < 1e-4,
            "stretch {factor:?} != expected {expected_factor:?}"
        );

        let shown = rect(released, live_area);
        let scaling = stretch(FRAME, shown, factor_at(factor, motion.weight()));
        let to_screen = |p: [f32; 2]| {
            let [sx, sy, sw, sh] = scaling.source;
            [
                scaling.dest[0] + (p[0] - sx) / sw * scaling.dest[2],
                scaling.dest[1] + (p[1] - sy) / sh * scaling.dest[3],
            ]
        };
        for (u, v) in [(0.0_f32, 0.5_f32), (1.0, 0.5), (0.5, 0.0), (0.5, 1.0)] {
            let before = held_socket(u, v);
            let after_raw = diagram_project(live_area, released, [new_area[0] + u * new_area[2], new_area[1] + v * new_area[3]]);
            let after = to_screen(after_raw);
            assert!(
                (after[0] - before[0]).abs() < 0.01 && (after[1] - before[1]).abs() < 0.01,
                "socket ({u}, {v}) jumped on release frame: {before:?} -> {after:?}"
            );
        }

        // Control: keeping stale old_area on the release frame would misplace the new_area socket.
        let stale_raw = diagram_project(old_area, released, [new_area[0] + new_area[2], new_area[1] + new_area[3] * 0.5]);
        assert!((to_screen(stale_raw)[0] - held_socket(1.0, 0.5)[0]).abs() > 10.0);
    }
}
