//! A tab switch glides the canvas camera from the pose on screen, keeping its
//! velocity, to the arriving tab's view. A layout change mid-flight keeps the
//! deadline (`retarget_remaining`).
use super::*;
use graffitty_scene_core::{Pose, camera_motion::{CameraMotion, Frame}};
use std::time::Instant;

/// TerminalWorld.tab_transition_duration: FLY_TIME + TAB_FX_SETTLE, the
/// camera flight of a switch without Push/Pull.
const FLIGHT_SECONDS: f32 = 1.6 + 0.5;

pub(super) struct Glide {
    motion: Option<CameraMotion>,
    /// The departing view: its projection and the area it projected.
    from: Option<((f32, f32, f32), [f32; 4])>,
    /// A new flight's length, taken on the next frame.
    seconds: Option<f32>,
    last: Instant,
    /// The projection drawn this frame, and the area it projects.
    shown: Option<((f32, f32, f32), [f32; 4])>,
    /// The canvas camera where the current flight (re)started, and when:
    /// the 3D world reads the flight's progress from it (`progress`).
    start: Option<(graffitty_scene_core::glam::Vec3, Instant)>,
}

impl Glide {
    /// The flight's view of `area`, the shown tab's.
    pub(super) fn shown(&self, area: [f32; 4]) -> Option<(f32, f32, f32)> {
        self.shown.filter(|(_, at)| *at == area).map(|(view, _)| view)
    }

    /// How far the flight shown for `area` has come, `(started, 0..1)`, as
    /// measured on its own camera: the world follows the deliberate change
    /// on this clock, never the typing zoom the flight also carries.
    pub(super) fn progress(&self, area: [f32; 4]) -> Option<(Instant, f32)> {
        self.shown(area)?;
        let motion = self.motion.as_ref()?;
        let (start, began) = self.start?;
        let at = motion.frame().transform.translation;
        Some((began, graffitty_scene_core::world_follow::progress_along(start, motion.target().transform.translation, at)))
    }
}

/// Flat2DWorld._canvas_camera_frame: the canvas point at `centre` (screen)
/// with reciprocal zoom as depth.
fn frame((scale, x, y): (f32, f32, f32), area: [f32; 4], centre: [f32; 2]) -> Frame {
    let scale = scale.max(1e-4);
    Frame {
        transform: Pose::from_xyz(area[0] + (centre[0] - x) / scale, area[1] + (centre[1] - y) / scale, 1. / scale),
        rect: [-0.5, -0.5, 1., 1.],
    }
}

/// Flat2DWorld._display_canvas_camera_frame, back to a projection of `area`.
fn projection(frame: Frame, area: [f32; 4], centre: [f32; 2]) -> (f32, f32, f32) {
    let eye = frame.transform.translation;
    let scale = 1. / (frame.rect[2] * eye.z.max(1e-4));
    (scale, centre[0] - (eye.x - area[0]) * scale, centre[1] - (eye.y - area[1]) * scale)
}

impl Desktop {
    /// Flat2DWorld._goto: leaving the tab painted at `from` for another.
    pub(super) fn begin_glide(&mut self, from: Option<((f32, f32, f32), [f32; 4])>) {
        let effects_on = self.settings.settings.effects.as_ref().is_none_or(|e| e.profile.as_deref() != Some("off"));
        if !effects_on {
            self.glide = None;
            self.flat_lens.drop_carry();
            return;
        }
        // _navigation_duration: Push/Pull lands with its arrival.
        let seconds = if self.tab_effect == tab_transition::Mode::PushPull { tab_transition::DURATION } else { FLIGHT_SECONDS };
        match &mut self.glide {
            // An interrupted flight retargets from its displayed pose and velocity.
            Some(glide) if glide.motion.as_ref().is_some_and(CameraMotion::moving) => glide.seconds = Some(seconds),
            _ if from.is_some() => {
                self.glide = Some(Glide { motion: None, from, seconds: Some(seconds), last: session_transition::frame_instant(), shown: None, start: None });
            }
            _ => self.glide = None,
        }
        // The 3D wall leaves the typing lean on the same clock.
        if self.glide.is_some() && self.terminal_world().has_3d_wall() {
            self.flat_lens.carry_pose(session_transition::frame_instant(), seconds);
        } else {
            self.flat_lens.drop_carry();
        }
    }

    /// Flat2DWorld.finish_session_transition: once the arriving session can
    /// draw, the camera leaves the departing session's view at rest and lands
    /// with the switch (SwitchTimeline.landing).
    pub(super) fn begin_session_glide(&mut self, from: ((f32, f32, f32), [f32; 4]), seconds: f32, start: Instant) {
        let effects_on = self.settings.settings.effects.as_ref().is_none_or(|e| e.profile.as_deref() != Some("off"));
        self.glide = effects_on.then(|| Glide { motion: None, from: Some(from), seconds: Some(seconds), last: start, shown: None, start: None });
    }

    /// One frame of the flight toward `target`, the view without it; false once landed.
    pub(super) fn advance_camera_glide(&mut self, target: (f32, f32, f32), area: [f32; 4], centre: [f32; 2], now: Instant) -> bool {
        let Some(glide) = &mut self.glide else { return false };
        if glide.advance(target, area, centre, now) {
            return true;
        }
        self.glide = None;
        false
    }
}

impl Glide {
    /// Push/Pull waits for terminal frames. That time belongs to neither flight.
    pub(super) fn hold(&mut self, now: Instant) {
        self.last = now;
    }

    fn advance(&mut self, target: (f32, f32, f32), area: [f32; 4], centre: [f32; 2], now: Instant) -> bool {
        let dt = now.saturating_duration_since(self.last).as_secs_f64();
        self.last = now;
        let destination = frame(target, area, centre);
        let motion = self.motion.get_or_insert_with(|| {
            let (from, from_area) = self.from.unwrap_or((target, area));
            CameraMotion::new(frame(from, from_area, centre))
        });
        if let Some(seconds) = self.seconds.take() {
            // A new or interrupted flight starts from the pose displayed now.
            self.start = Some((motion.frame().transform.translation, now));
            motion.retarget(destination, seconds, &[]);
        } else if motion.target() != destination {
            motion.retarget_remaining(destination);
        }
        let shown = motion.advance_seconds(dt);
        if !motion.moving() {
            return false;
        }
        self.shown = Some((projection(shown, area, centre), area));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{frame, projection};
    use graffitty_scene_core::camera_motion::CameraMotion;

    #[test]
    fn waiting_for_tab_frames_does_not_consume_the_camera_glide() {
        use super::{Glide, Instant, tab_transition};
        use std::time::Duration;
        let request = Instant::now();
        let ready = request + Duration::from_millis(700);
        let area = [0., 0., 800., 600.];
        let centre = [400., 300.];
        let target = (1., 0., 0.);
        let mut glide = Glide {
            motion: None,
            from: Some(((2., 0., 0.), area)),
            seconds: Some(tab_transition::DURATION),
            last: request,
            shown: None,
            start: None,
        };
        glide.hold(ready);
        assert!(glide.advance(target, area, centre, ready + Duration::from_millis(16)));
        assert!((glide.motion.as_ref().unwrap().elapsed() - 0.016).abs() < 1e-6);
        assert!(glide.advance(target, area, centre, ready + Duration::from_millis(419)));
        assert!(!glide.advance(target, area, centre, ready + Duration::from_millis(420)));
    }

    #[test]
    fn a_projection_round_trips_through_the_canvas_camera() {
        let (area, centre) = ([100., 50., 800., 600.], [640., 360.]);
        let view = (0.75, 40., -20.);
        let back = projection(frame(view, area, centre), area, centre);
        assert!((back.0 - view.0).abs() < 1e-5 && (back.1 - view.1).abs() < 1e-3 && (back.2 - view.2).abs() < 1e-3);
    }

    #[test]
    fn the_flight_lands_on_the_arriving_view_by_its_deadline() {
        let (area, centre) = ([0., 0., 800., 600.], [400., 300.]);
        let (from, to) = ((2., -400., -300.), (1., 0., 0.));
        let mut motion = CameraMotion::new(frame(from, area, centre));
        motion.retarget(frame(to, area, centre), 0.42, &[]);
        let mid = projection(motion.advance(0.21), area, centre);
        assert!(mid.0 < 2. && mid.0 > 1., "halfway zoom {mid:?}");
        let end = projection(motion.advance(0.21), area, centre);
        assert!(!motion.moving());
        assert!((end.0 - 1.).abs() < 1e-4 && end.1.abs() < 1e-2 && end.2.abs() < 1e-2);
    }

    /// Quarter-sample, deceleration and Push/Pull deadline assertions on
    /// `Glide::advance`: at `0.25 * landing`, reciprocal zoom (`1/scale`) and
    /// canvas pan follow the 3D dolly quintic value `0.103515625`, camera
    /// motion continues across `0.75 -> 0.875`, and `Glide` lands with
    /// `tab_transition::Departure` at `0.42` s.
    #[test]
    fn glide_follows_3d_dolly_quintic_at_quarter_and_decelerates_to_push_pull_deadline() {
        use super::{Glide, Instant, tab_transition};
        use std::time::Duration;

        let t0 = Instant::now();
        let landing = tab_transition::DURATION;
        let area = [0., 0., 800., 600.];
        let centre = [400., 300.];
        let from = (0.6, 200., 80.);
        let to = (1.0, 0., 0.);
        let from_eye = frame(from, area, centre).transform.translation;
        let to_eye = frame(to, area, centre).transform.translation;

        let dep = tab_transition::Departure::arrival_only(1, area, 1.);
        dep.prepare(true, t0);
        let mut glide = Glide {
            motion: None,
            from: Some((from, area)),
            seconds: Some(landing),
            last: t0,
            shown: None,
            start: None,
        };

        let t25 = t0 + Duration::from_secs_f64(f64::from(landing) * 0.25);
        assert!(glide.advance(to, area, centre, t25));
        let shown25 = glide.shown(area).unwrap();
        let q = 0.103515625_f32;
        let expected_scale = 1. / ((1. / from.0) + ((1. / to.0) - (1. / from.0)) * q);
        assert!(
            (shown25.0 - expected_scale).abs() < 1e-4,
            "2D zoom follows 3D dolly reciprocal-depth curve ({} vs {expected_scale})",
            shown25.0
        );
        let eye25 = frame(shown25, area, centre).transform.translation;
        let expected_cx = from_eye.x + (to_eye.x - from_eye.x) * q;
        let expected_cy = from_eye.y + (to_eye.y - from_eye.y) * q;
        assert!(
            (eye25.x - expected_cx).abs() < 1e-2 && (eye25.y - expected_cy).abs() < 1e-2,
            "2D pan and depth share one quintic speed ramp ({eye25:?} vs ({expected_cx}, {expected_cy}))"
        );

        let t75 = t0 + Duration::from_secs_f64(f64::from(landing) * 0.75);
        assert!(glide.advance(to, area, centre, t75));
        assert!(glide.motion.as_ref().unwrap().moving());
        assert!(dep.phase_at(t75) < 1.);
        let shown75 = glide.shown(area).unwrap();

        let t875 = t0 + Duration::from_secs_f64(f64::from(landing) * 0.875);
        assert!(glide.advance(to, area, centre, t875));
        assert!(glide.motion.as_ref().unwrap().moving());
        assert!(dep.phase_at(t875) < 1.);
        let shown875 = glide.shown(area).unwrap();
        assert_ne!(shown875, shown75, "camera continues moving through the landing interval");

        let t100 = t0 + Duration::from_secs_f64(f64::from(landing));
        assert!(!glide.advance(to, area, centre, t100));
        assert!(!glide.motion.as_ref().unwrap().moving());
        assert!((dep.phase_at(t100) - 1.).abs() < 1e-6, "tab effect and camera share the 0.42 s deadline");
    }

    /// Interrupting at `landing / 3` preserves displayed pose and velocity; a
    /// late destination change mid-flight (`retarget_remaining`) preserves pose,
    /// velocity and the original landing deadline; handoff to the live target has
    /// no second jump.
    #[test]
    fn interrupted_glide_and_late_destination_change_preserve_pose_velocity_and_deadline() {
        use super::{Glide, Instant, tab_transition};
        use std::time::Duration;

        let t0 = Instant::now();
        let landing = tab_transition::DURATION;
        let area = [0., 0., 800., 600.];
        let centre = [400., 300.];
        let tab0 = (0.6, 200., 80.);
        let tab1 = (1.0, 0., 0.);

        let mut glide = Glide {
            motion: None,
            from: Some((tab0, area)),
            seconds: Some(landing),
            last: t0,
            shown: None,
            start: None,
        };

        let t1 = t0 + Duration::from_secs_f64(f64::from(landing) / 3.0);
        assert!(glide.advance(tab1, area, centre, t1));
        let pose1 = glide.shown(area).unwrap();
        let vel1 = glide.motion.as_ref().unwrap().velocity();
        assert!(vel1.length() > 1., "flight is moving before interruption");

        // Interrupt toward tab0 (`Desktop::begin_glide` sets `glide.seconds = Some(landing)`).
        glide.seconds = Some(landing);
        assert!(glide.advance(tab0, area, centre, t1));
        let pose_after = glide.shown(area).unwrap();
        assert!(
            (pose_after.0 - pose1.0).abs() < 1e-5
                && (pose_after.1 - pose1.1).abs() < 1e-3
                && (pose_after.2 - pose1.2).abs() < 1e-3,
            "interrupted glide keeps displayed pan and zoom"
        );
        let t2 = t1 + Duration::from_secs_f64(0.0001);
        assert!(glide.advance(tab0, area, centre, t2));
        let vel_after = glide.motion.as_ref().unwrap().velocity();
        assert!(
            vel_after.distance(vel1) < 1e-2,
            "interrupted glide preserves incoming velocity instead of restarting at rest ({vel1:?} -> {vel_after:?})"
        );

        // Late destination change mid-flight triggers `retarget_remaining`.
        let t3 = t2 + Duration::from_secs_f64(f64::from(landing) * 0.2);
        assert!(glide.advance(tab0, area, centre, t3));
        let pose2 = glide.shown(area).unwrap();
        let vel2 = glide.motion.as_ref().unwrap().velocity();
        let remaining = glide.motion.as_ref().unwrap().duration_seconds()
            - glide.motion.as_ref().unwrap().elapsed_seconds();

        let late_target = (tab0.0 * 0.8, tab0.1 + 30., tab0.2 - 15.);
        let eye2 = glide.motion.as_ref().unwrap().frame().transform.translation;
        let t4 = t3 + Duration::from_secs_f64(0.0001);
        assert!(glide.advance(late_target, area, centre, t4));
        let pose_late = glide.shown(area).unwrap();
        let eye_late = glide.motion.as_ref().unwrap().frame().transform.translation;
        let vel_late = glide.motion.as_ref().unwrap().velocity();
        let rem_late = glide.motion.as_ref().unwrap().duration_seconds()
            - glide.motion.as_ref().unwrap().elapsed_seconds();
        assert!(
            graffitty_scene_core::glam::Vec2::splat(pose_late.0 - pose2.0).length() < 1e-4
                && eye_late.truncate().distance(eye2.truncate()) < 0.1
                && (pose_late.1 - pose2.1).abs() < 0.1
                && (pose_late.2 - pose2.2).abs() < 0.1
                && eye_late.distance(eye2 + vel2 * 0.0001) < 1e-2,
            "late destination change does not jump displayed pan/zoom ({pose2:?} -> {pose_late:?})"
        );
        assert!(
            vel_late.distance(vel2) < 1e-2,
            "late destination change preserves camera velocity ({vel2:?} -> {vel_late:?})"
        );
        assert!(
            (rem_late - (remaining - 0.0001)).abs() < 1e-5,
            "late destination change preserves original landing deadline ({rem_late} vs {})",
            remaining - 0.0001
        );

        let t_end = t4 + Duration::from_secs_f64(rem_late) + Duration::from_nanos(1);
        assert!(!glide.advance(late_target, area, centre, t_end));
        assert!(!glide.motion.as_ref().unwrap().moving());
        let landed = projection(glide.motion.as_ref().unwrap().frame(), area, centre);
        assert!(
            (landed.0 - late_target.0).abs() < 1e-5
                && (landed.1 - late_target.1).abs() < 1e-3
                && (landed.2 - late_target.2).abs() < 1e-3,
            "landing hands off to live target without a second pan or zoom ({landed:?} vs {late_target:?})"
        );
    }
}
