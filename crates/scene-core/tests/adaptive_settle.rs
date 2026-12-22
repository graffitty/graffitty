//! The adaptive projection reaches its goal exactly, in bounded time, at any
//! frame rate, and then stops: an exact camera write makes every residual
//! step redraw the scenery.
use glam::{Quat, Vec2, Vec3};
use graffitty_scene_core::Pose;
use graffitty_scene_core::adaptive_projection::{
    AdaptiveProjection, FLAT_CANVAS_ENTER_PX, FLAT_CANVAS_EXIT_PX, Flat3dTarget,
    FlatAdaptiveProjection, FlatCanvasPose, flat_screen_point,
};
use graffitty_scene_core::camera_motion::Frame;
use graffitty_scene_core::sheet_projection::{flat_base_frame, lean_frame_shifted};

const ZOOM_IN: f32 = 10.0;
const ZOOM_OUT: f32 = 1.5;
const SETTLE: f32 = 1e-6;
const RATES: [&[f32]; 6] = [
    &[1. / 30.],
    &[1. / 60.],
    &[1. / 120.],
    &[1. / 144.],
    &[1. / 240.],
    // Uneven frames, as a busy main thread delivers them.
    &[
        1. / 60.,
        1. / 57.,
        1. / 62.,
        1. / 120.,
        1. / 30.,
        1. / 90.,
        1. / 240.,
    ],
];

fn base() -> Frame {
    Frame {
        transform: Pose::from_xyz(0.0, 0.0, 4.0),
        rect: [-0.5, -0.5, 1.0, 1.0],
    }
}

/// A goal the typing camera fits: moved, leaned by `lean` radians, and with
/// a `scale` lens.
fn fitted(shift: Vec3, scale: f32, lean: f32) -> Frame {
    Frame {
        transform: Pose::from_translation(Vec3::new(0.0, 0.0, 4.0) + shift)
            .with_rotation(Quat::from_rotation_x(lean)),
        rect: [-0.5 * scale - 0.1, -0.5 * scale - 0.05, scale, scale * 0.98],
    }
}

/// The largest change between two frames: a lens component, the eye, or the
/// rotation angle.
fn change(a: Frame, b: Frame) -> f32 {
    let rect = (0..4)
        .map(|i| (a.rect[i] - b.rect[i]).abs())
        .fold(0.0, f32::max);
    let eye = a.transform.translation.distance(b.transform.translation);
    rect.max(eye).max(
        a.transform
            .rotation
            .angle_between(b.transform.rotation)
            .abs(),
    )
}

/// Seconds the exact 2^(-10 t / decay) ease needs to bring `distance` under
/// `remaining`. Only elapsed time matters, not how frames split it.
fn ease_seconds(distance: f32, remaining: f32, decay: f32) -> f32 {
    decay / 10.0 * (distance / remaining).log2()
}

/// One frame's step fraction, as the filter computes it.
fn weight(dt: f32, decay: f32) -> f32 {
    1.0 - (-10.0 * dt / decay).exp2()
}

/// The latest a lens component `distance` from its target can rest, in f32.
///
/// Each step rounds to the nearest f32, at most `half_ulp` near the target,
/// so the f32 remainder trails the exact ease by at most half_ulp / w (a
/// geometric sum). If that lag is under SETTLE, the remainder is under SETTLE
/// once the exact ease is under SETTLE - lag, plus the frame that crosses it.
/// Otherwise the stall rule ends it: by the time the exact ease is under the
/// lag, the remainder is under twice the lag; it drops at least one ulp a
/// frame until a step rounds away, at most 1 / (2w) frames, plus the frame
/// that stalls.
fn rest_bound(distance: f32, decay: f32, dts: &[f32], half_ulp: f32) -> f32 {
    let slowest = dts
        .iter()
        .map(|&dt| weight(dt, decay))
        .fold(f32::INFINITY, f32::min);
    let longest = dts.iter().copied().fold(0.0, f32::max);
    let lag = half_ulp / slowest;
    if lag < SETTLE {
        ease_seconds(distance, SETTLE - lag, decay) + longest
    } else {
        ease_seconds(distance, lag, decay) + (1.0 / (2.0 * slowest) + 1.0) * longest
    }
}

/// Advance toward `goal` (the base frame or one aligned with it) until the
/// frame shown is exactly `goal`; returns
/// the seconds taken, or panics past `cap` seconds.
fn settle(filter: &mut AdaptiveProjection, goal: Frame, dts: &[f32], cap: f32, label: &str) -> f32 {
    // Summed in f64: thousands of f32 frame times drift by milliseconds.
    let mut elapsed = 0.0_f64;
    let mut frame = 0;
    filter.target(base(), goal, Vec3::ZERO);
    while filter.apply(base(), Vec3::ZERO) != goal {
        assert!(
            elapsed < f64::from(cap),
            "{label}: still moving after {elapsed:.1} s"
        );
        let dt = dts[frame % dts.len()];
        filter.target(base(), goal, Vec3::ZERO);
        filter.advance(dt, ZOOM_IN, ZOOM_OUT);
        elapsed += f64::from(dt);
        frame += 1;
    }
    elapsed as f32
}

/// After reaching the goal, `seconds` more frames change nothing.
fn stays_still(
    filter: &mut AdaptiveProjection,
    goal: Frame,
    dts: &[f32],
    seconds: f32,
    label: &str,
) {
    let rest = filter.apply(base(), Vec3::ZERO);
    let mut elapsed = 0.0_f32;
    let mut frame = 0;
    while elapsed < seconds {
        let dt = dts[frame % dts.len()];
        filter.target(base(), goal, Vec3::ZERO);
        filter.advance(dt, ZOOM_IN, ZOOM_OUT);
        assert_eq!(
            filter.apply(base(), Vec3::ZERO),
            rest,
            "{label}: moved again {elapsed:.2} s after resting"
        );
        elapsed += dt;
        frame += 1;
    }
}

#[test]
fn a_return_to_rest_finishes_exactly_on_time_at_every_frame_rate() {
    // Zooming back out after typing (a narrower lens returns: 10 s timing)
    // and in (a wider one returns: 1.5 s), from the residual shapes seen after typing.
    for (scale, decay) in [(1.2_f32, ZOOM_IN), (0.8, ZOOM_OUT)] {
        for dts in RATES {
            let label = format!("lens {scale} at {:.0} Hz", 1.0 / dts[0]);
            let mut filter = AdaptiveProjection::default();
            filter.target(
                base(),
                fitted(Vec3::new(0.006, 0.04, 0.0), scale, 0.0008),
                Vec3::ZERO,
            );
            for _ in 0..1800 {
                filter.advance(1. / 60., ZOOM_IN, ZOOM_OUT);
            }
            assert!(
                filter.is_settled(),
                "{label}: reaches the fitted goal first"
            );
            let took = settle(&mut filter, base(), dts, 3.0 * ZOOM_IN, &label);
            // No tail beyond the ease itself and f32 rounding, for the
            // slowest component. The width and height (0.98 of it) ease to 1:
            // from below, f32 values there are 2^-24 apart, from above 2^-23.
            // The lens offsets ease to 0, where rounding is relative and only
            // the crossing frame adds; the focus shift (about 0.011) is nearer.
            let widest = (1.0 - scale).abs().max((1.0 - 0.98 * scale).abs());
            let half_ulp = if scale < 1.0 {
                f32::EPSILON / 4.0
            } else {
                f32::EPSILON / 2.0
            };
            let offset = (0.5 - 0.5 * scale - 0.1)
                .abs()
                .max((0.5 - 0.5 * scale - 0.05).abs());
            let longest = dts.iter().copied().fold(0.0, f32::max);
            let bound = rest_bound(widest, decay, dts, half_ulp)
                .max(ease_seconds(offset, SETTLE, decay) + longest);
            assert!(
                took <= bound,
                "{label}: rests after {took:.2} s, the ease allows {bound:.2} s"
            );
            stays_still(&mut filter, base(), dts, 10.0, &label);
        }
    }
}

#[test]
fn a_retarget_mid_ease_settles_on_the_last_goal_without_reversing_or_jumping() {
    for dts in RATES.iter().take(5) {
        let dt = dts[0];
        let label = format!("{:.0} Hz", 1.0 / dt);
        let mut filter = AdaptiveProjection::default();
        let run = |goal: Frame, seconds: f32, filter: &mut AdaptiveProjection| {
            let mut t = 0.0_f32;
            while t < seconds {
                filter.target(base(), goal, Vec3::ZERO);
                filter.advance(dt, ZOOM_IN, ZOOM_OUT);
                t += dt;
            }
        };
        // Unleaned goals: the rotation snap is checked on its own (see the
        // report on angle_between precision).
        run(
            fitted(Vec3::new(0.3, 0.1, -0.5), 0.7, 0.0),
            1.0,
            &mut filter,
        );
        run(
            fitted(Vec3::new(-0.2, 0.05, 0.2), 1.3, 0.0),
            1.5,
            &mut filter,
        );
        // Back to rest: at a steady frame rate each step is no larger than the
        // one before; only the final snap may exceed it, and only by f32's
        // stall distance.
        let mut last = filter.apply(base(), Vec3::ZERO);
        let mut last_step = f32::INFINITY;
        let mut elapsed = 0.0_f32;
        loop {
            filter.target(base(), base(), Vec3::ZERO);
            filter.advance(dt, ZOOM_IN, ZOOM_OUT);
            elapsed += dt;
            let shown = filter.apply(base(), Vec3::ZERO);
            let step = change(last, shown);
            if shown == base() {
                assert!(step <= 1e-4, "{label}: the final snap jumps {step}");
                break;
            }
            assert!(
                step <= last_step * 1.0001 + 1e-6,
                "{label}: a step grew from {last_step} to {step} at {elapsed:.2} s"
            );
            assert!(
                elapsed < 3.0 * ZOOM_IN,
                "{label}: still moving after {elapsed:.1} s"
            );
            last_step = step;
            last = shown;
        }
        stays_still(&mut filter, base(), dts, 5.0, &label);
    }
}

#[test]
fn a_goal_that_follows_typing_then_stops_comes_to_rest_and_stays() {
    for dts in RATES {
        let label = format!("{:.0} Hz", 1.0 / dts[0]);
        let mut filter = AdaptiveProjection::default();
        // Typing: the fitted goal follows the cursor and drifts every frame.
        let mut t = 0.0_f32;
        let mut frame = 0;
        while t < 3.0 {
            let dt = dts[frame % dts.len()];
            let drift = Vec3::new(0.02 * (t * 3.0).sin(), 0.04 + 0.01 * (t * 2.0).cos(), 0.0);
            let goal = fitted(drift, 1.1 + 0.02 * (t * 1.7).sin(), drift.y * 0.02);
            filter.target(base(), goal, Vec3::ZERO);
            filter.advance(dt, ZOOM_IN, ZOOM_OUT);
            t += dt;
            frame += 1;
        }
        // Typing stops: the camera returns to rest and stays there.
        settle(&mut filter, base(), dts, 3.0 * ZOOM_IN, &label);
        stays_still(&mut filter, base(), dts, 10.0, &label);
    }
}

/// Where sheet points land on screen through `frame`, for a flat window.
fn screen_points(frame: Frame, size: Vec2) -> Vec<Vec2> {
    let mut points = Vec::new();
    for y in 0..3 {
        for x in 0..3 {
            let sheet = size * Vec2::new(x as f32, y as f32) / 2.0;
            points.push(
                flat_screen_point(frame, size, sheet, 0.001)
                    .expect("the sheet is in front of the camera"),
            );
        }
    }
    points
}

/// The reported jump: the rotation settles once glam's f32
/// `angle_between` reads 0, which it does for any angle under about
/// 4.9e-4 rad. Measured in projected pixels and quaternion components, not
/// with that angle.
#[test]
fn a_lean_returns_to_rest_without_a_pixel_jump() {
    let size = Vec2::new(1600.0, 958.0);
    let base = flat_base_frame(size, Vec2::ZERO);
    // A typing lean: the camera turns a little about its own axes.
    let leaned = Frame {
        transform: base.transform.with_rotation(
            base.transform.rotation * Quat::from_rotation_x(0.01) * Quat::from_rotation_y(-0.006),
        ),
        ..base
    };
    for hz in [60.0_f32, 120.0] {
        let dt = 1.0 / hz;
        let mut filter = AdaptiveProjection::default();
        for _ in 0..(hz * 40.0) as usize {
            filter.target(base, leaned, Vec3::ZERO);
            filter.advance(dt, ZOOM_IN, ZOOM_OUT);
        }
        assert!(filter.is_settled(), "{hz} Hz: leans fully first");
        let mut last = screen_points(filter.apply(base, Vec3::ZERO), size);
        let mut last_rotation = filter.apply(base, Vec3::ZERO).transform.rotation;
        let mut last_step = f32::INFINITY;
        let mut frame = 0;
        loop {
            filter.target(base, base, Vec3::ZERO);
            filter.advance(dt, ZOOM_IN, ZOOM_OUT);
            frame += 1;
            let shown = filter.apply(base, Vec3::ZERO);
            let points = screen_points(shown, size);
            let step = points
                .iter()
                .zip(&last)
                .map(|(a, b)| a.distance(*b))
                .fold(0.0_f32, f32::max);
            let turn = (shown.transform.rotation - last_rotation).length();
            if shown == base {
                assert!(
                    step <= 0.05,
                    "{hz} Hz: the final snap moves the sheet {step} px"
                );
                break;
            }
            // At a steady rate every point slows down each frame; a snap of
            // one part of the pose shows as a step larger than the last.
            assert!(
                step <= last_step * 1.0001 + 0.01,
                "{hz} Hz: frame {frame} moves the sheet {step} px after {last_step} px \
                 (quaternion change {turn:e}, rotation now {:?}, rest {:?})",
                shown.transform.rotation,
                base.transform.rotation,
            );
            assert!(
                frame < (hz * 3.0 * ZOOM_IN) as usize,
                "{hz} Hz: still moving after {frame} frames"
            );
            last = points;
            last_rotation = shown.transform.rotation;
            last_step = step;
        }
    }
}

/// GPUI's Flat 3D after typing: the crisp 2D canvas (`wall_frame` None) or
/// the residual 3D wall, and how both draw the sheet while a lean returns.
///
/// Product timing: 60 Hz, the default 10 s / 1.5 s adaptive timings, and
/// the lean on the lens weight unless `camera.decay` is set (GPUI passes it
/// as `tilt_decay`; unset by default). A lean's wider frustum returns on the
/// 10 s timing, so the default rest comes about 15.8 s after typing:
/// log2(0.058 rad / 1e-6) halvings of one second.
///
/// While the 3D wall is drawn, GPUI's canvas plus residual wall is the
/// projection exactly in real numbers; its f32 rounding must stay under
/// FLAT_CANVAS_ENTER_PX, the gap at which the product calls the frames the
/// same. Once crisp, the canvas may stay until the corners are
/// FLAT_CANVAS_EXIT_PX apart, plus the rounding of the two screen positions
/// (one ulp of the window width each). The wall must
/// switch to the crisp canvas once, and neither the switch nor the rest may
/// step more than `snap` past both neighbours. On the lens weight every step
/// is no larger than the last, plus `snap`; with its own decay the lean and
/// the focus shift ease at different rates and the sheet may speed up
/// smoothly, so only the switch and the rest are judged there.
///
/// `snap` is the larger of FLAT_MATCH_PX and the one snap f32 forces: the
/// lens width and height ease to 1, where a step rounds away once the
/// remainder is under half an ulp over the weight (half_ulp / w of the width,
/// about 0.008 px at 60 Hz on the 10 s timing). The stall rule finishes them
/// there in one frame; any larger step is a real jump.
///
/// Run with `--nocapture` for the counts.
#[test]
fn a_flat_3d_lean_return_switches_to_the_crisp_canvas_once_without_a_jump() {
    const FLAT_MATCH_PX: f32 = FLAT_CANVAS_ENTER_PX;
    const NEAR: f32 = 0.05;
    const HZ: f32 = 60.0;
    let size = Vec2::new(1600.0, 958.0);
    let dt = 1.0 / HZ;
    let sheet: Vec<Vec2> = (0..9)
        .map(|i| size * Vec2::new((i % 3) as f32, (i / 3) as f32) / 2.0)
        .collect();
    let rounding = 2.0 * size.x * f32::EPSILON;
    let snap = FLAT_MATCH_PX.max(size.x * (f32::EPSILON / 2.0) / weight(dt, ZOOM_IN.max(ZOOM_OUT)));
    for (name, tilt_decay) in [
        ("product default", None),
        ("camera.decay 0.8 s", Some(0.8_f32)),
        ("camera.decay 20 s", Some(20.0_f32)),
    ] {
        // `dock_shift` is a fraction of half the sheet (Sheet::camera moves the
        // eye by width * shift / 2), not pixels: a 240 px left dock in this
        // 1600 px window centres the view 120 px right, 0.15.
        for dock_shift in [Vec2::ZERO, Vec2::new(0.15, 0.0)] {
            let label = format!("{name}, dock shift {dock_shift}");
            let base = graffitty_scene_core::sheet_projection::flat_base_frame(size, dock_shift);
            let mut camera = FlatAdaptiveProjection::default();
            // What GPUI draws: the sheet through the canvas pose, then the
            // residual wall, or once the wall is gone GPUI's own fallback, a
            // lean of the pose's tilt (`flat_world.rs`).
            let drawn = |camera: &FlatAdaptiveProjection, pose: FlatCanvasPose| -> Vec<Vec2> {
                let frame = camera
                    .wall_frame(size, dock_shift)
                    .unwrap_or_else(|| lean_frame_shifted(size, pose.tilt, dock_shift));
                sheet
                    .iter()
                    .map(|&p| {
                        flat_screen_point(frame, size, p * pose.zoom + pose.offset, NEAR)
                            .unwrap_or_else(|| {
                                panic!("{label}: GPUI draws sheet point {p} behind its camera")
                            })
                    })
                    .collect()
            };
            // Where the shared projection shows it (Godot's camera).
            let shown = |camera: &FlatAdaptiveProjection| -> Vec<Vec2> {
                let frame = camera.displayed_frame(size, dock_shift).unwrap_or(base);
                sheet
                    .iter()
                    .map(|&p| {
                        flat_screen_point(frame, size, p, NEAR).unwrap_or_else(|| {
                            panic!("{label}: sheet point {p} is behind the projection's camera")
                        })
                    })
                    .collect()
            };
            let step_of = |a: &[Vec2], b: &[Vec2]| {
                a.iter()
                    .zip(b)
                    .map(|(a, b)| a.distance(*b))
                    .fold(0.0_f32, f32::max)
            };
            // Typing: lean toward the cursor until the lean has landed.
            let mut typing_frames = 0;
            for _ in 0..(HZ * 30.0) as usize {
                let target = Flat3dTarget {
                    center: size * 0.5,
                    zoom: 1.0,
                    tilt: Vec2::new(0.05, -0.03),
                    content_points: &[],
                    visible: [0.0, 0.0, 1.0, 1.0],
                    near: NEAR,
                };
                camera.project_3d(
                    size,
                    dock_shift,
                    1.0,
                    Vec2::ZERO,
                    Some(target),
                    dt,
                    ZOOM_IN,
                    ZOOM_OUT,
                    tilt_decay,
                );
                typing_frames += 1;
            }
            assert!(
                camera.wall_frame(size, dock_shift).is_some(),
                "{label}: the typing lean draws the 3D wall"
            );
            // Typing stops: the lean returns.
            let mut last = shown(&camera);
            let mut steps: Vec<f32> = Vec::new();
            let mut walls: Vec<bool> = Vec::new();
            // Worst GPUI/projection mismatch while the wall is drawn, and once crisp.
            let mut worst_wall = (0.0_f32, 0_usize);
            let mut worst_crisp = (0.0_f32, 0_usize);
            let mut rest_frame = None;
            for frame in 0..(HZ * 60.0) as usize {
                let pose = camera.project_3d(
                    size,
                    dock_shift,
                    1.0,
                    Vec2::ZERO,
                    None,
                    dt,
                    ZOOM_IN,
                    ZOOM_OUT,
                    tilt_decay,
                );
                let now = shown(&camera);
                let mismatch = step_of(&drawn(&camera, pose), &now);
                let wall = camera.wall_frame(size, dock_shift).is_some();
                // GPUI leaves the 3D pass only once the tilt is zero too.
                assert!(
                    wall || pose.tilt == Vec2::ZERO,
                    "{label}: frame {frame} drops the wall but keeps tilt {}",
                    pose.tilt
                );
                let worst = if wall {
                    &mut worst_wall
                } else {
                    &mut worst_crisp
                };
                if mismatch > worst.0 {
                    *worst = (mismatch, frame);
                }
                steps.push(step_of(&last, &now));
                walls.push(wall);
                last = now;
                if camera.is_at_rest() {
                    rest_frame = Some(frame);
                    break;
                }
            }
            let rest = rest_frame.unwrap_or(steps.len() - 1);
            let switches: Vec<usize> = (1..walls.len())
                .filter(|&i| walls[i] != walls[i - 1])
                .collect();
            let crisp = walls.iter().position(|&wall| !wall);
            // The largest step past the one before it, and where.
            let growth = (1..steps.len()).map(|i| (steps[i] - steps[i - 1], i)).fold(
                (0.0_f32, 0_usize),
                |worst, step| {
                    if step.0 > worst.0 { step } else { worst }
                },
            );
            println!(
                "{label}: typing {typing_frames} frames; wall until frame {crisp:?}, rest at frame {rest} ({:.2} s); \
                 switches {switches:?}; GPUI/projection mismatch worst {:.2e} px (frame {}) with the wall, \
                 {:.2e} px (frame {}) crisp; \
                 step at switch {:?} px (before {:?}), at rest {:.2e} px (before {:?}); \
                 largest step growth {:.2e} px at frame {} (snap allowance {snap:.2e} px)",
                rest as f32 / HZ,
                worst_wall.0,
                worst_wall.1,
                worst_crisp.0,
                worst_crisp.1,
                crisp.map(|i| steps[i]),
                crisp.and_then(|i| i.checked_sub(1)).map(|i| steps[i]),
                steps[rest],
                rest.checked_sub(1).map(|i| steps[i]),
                growth.0,
                growth.1,
            );
            assert!(rest_frame.is_some(), "{label}: no rest within 60 s");
            assert!(
                worst_wall.0 <= FLAT_MATCH_PX,
                "{label}: frame {} draws the wall {} px off the projection",
                worst_wall.1,
                worst_wall.0
            );
            assert!(
                worst_crisp.0 <= FLAT_CANVAS_EXIT_PX + rounding,
                "{label}: frame {} draws the crisp canvas {} px off the projection (allowed {})",
                worst_crisp.1,
                worst_crisp.0,
                FLAT_CANVAS_EXIT_PX + rounding
            );
            // Still at rest afterwards: nothing drawn moves. GPUI's resting
            // frame is its own unleaned lean, the same frame as the
            // projection's base to within FLAT_MATCH_PX.
            let mut rested: Option<Vec<Vec2>> = None;
            for frame in 0..(HZ * 5.0) as usize {
                let pose = camera.project_3d(
                    size,
                    dock_shift,
                    1.0,
                    Vec2::ZERO,
                    None,
                    dt,
                    ZOOM_IN,
                    ZOOM_OUT,
                    tilt_decay,
                );
                assert!(
                    camera.is_at_rest() && camera.wall_frame(size, dock_shift).is_none(),
                    "{label}: woke {frame} frames after rest"
                );
                let now = drawn(&camera, pose);
                match &rested {
                    None => {
                        let off = step_of(&now, &last);
                        assert!(
                            off <= FLAT_MATCH_PX,
                            "{label}: GPUI rests {off} px off the projection"
                        );
                        rested = Some(now);
                    }
                    Some(rested) => assert_eq!(
                        &now, rested,
                        "{label}: the sheet moved {frame} frames after rest"
                    ),
                }
            }
            let crisp = crisp.unwrap_or_else(|| panic!("{label}: the wall stays to the rest"));
            assert!(
                walls[..crisp].iter().all(|&w| w) && walls[crisp..].iter().all(|&w| !w),
                "{label}: the wall switches to the crisp canvas once (switches at {switches:?})"
            );
            // A jump is a step larger than both neighbours'.
            let jumped = |i: usize| {
                let before = if i > 0 { steps[i - 1] } else { f32::INFINITY };
                let after = steps.get(i + 1).copied().unwrap_or(0.0);
                steps[i] > before.max(after) + snap
            };
            assert!(
                !jumped(crisp),
                "{label}: the switch jumps {} px (before {:?})",
                steps[crisp],
                steps.get(crisp.wrapping_sub(1))
            );
            assert!(
                !jumped(rest),
                "{label}: the rest jumps {} px (before {:?})",
                steps[rest],
                steps.get(rest.wrapping_sub(1))
            );
            if tilt_decay.is_none() {
                for i in 1..steps.len() {
                    assert!(
                        steps[i] <= steps[i - 1] * 1.0001 + snap,
                        "{label}: frame {i} moves {} px after {} px",
                        steps[i],
                        steps[i - 1]
                    );
                }
            }
        }
    }
}

/// One Flat 3D frame as GPUI draws it, against the shared projection.
struct Drawn {
    crisp: bool,
    /// The largest distance between where GPUI draws a window-grid canvas
    /// point and where the projection shows the same sheet point, in px.
    mismatch: f32,
}

#[allow(clippy::too_many_arguments)]
fn draw_flat_3d(
    camera: &mut FlatAdaptiveProjection,
    size: Vec2,
    dock_shift: Vec2,
    nav_scale: f32,
    nav_offset: Vec2,
    tilt: Option<Vec2>,
    dt: f32,
    tilt_decay: Option<f32>,
    near: f32,
    label: &str,
) -> Option<Drawn> {
    let target = tilt.map(|tilt| Flat3dTarget {
        center: size * 0.5,
        zoom: 1.0,
        tilt,
        content_points: &[],
        visible: [0.0, 0.0, 1.0, 1.0],
        near,
    });
    let pose = camera.project_3d(
        size, dock_shift, nav_scale, nav_offset, target, dt, ZOOM_IN, ZOOM_OUT, tilt_decay,
    );
    let displayed = camera.displayed_frame(size, dock_shift)?;
    let wall = camera.wall_frame(size, dock_shift);
    // GPUI's fallback once the wall is gone (`flat_world.rs`), which leaves
    // the 3D pass only at zero tilt.
    assert!(
        wall.is_some() || pose.tilt == Vec2::ZERO,
        "{label}: the wall is gone but the pose keeps tilt {}",
        pose.tilt
    );
    let frame = wall.unwrap_or_else(|| lean_frame_shifted(size, pose.tilt, dock_shift));
    let canvas_scale = nav_scale * pose.zoom;
    let canvas_offset = nav_offset * pose.zoom + pose.offset;
    let mut mismatch = 0.0_f32;
    for i in 0..9 {
        let canvas = size * Vec2::new((i % 3) as f32, (i / 3) as f32) / 2.0;
        let sheet = (canvas - canvas_offset) / canvas_scale;
        let drawn = flat_screen_point(frame, size, canvas, near).unwrap_or_else(|| {
            panic!("{label}: GPUI draws canvas point {canvas} behind its camera")
        });
        let shown = flat_screen_point(displayed, size, sheet, near).unwrap_or_else(|| {
            panic!("{label}: sheet point {sheet} is behind the projection's camera")
        });
        mismatch = mismatch.max(drawn.distance(shown));
    }
    Some(Drawn {
        crisp: wall.is_none(),
        mismatch,
    })
}

/// The crisp canvas is chosen afresh from each frame's geometry, so no
/// earlier frame can keep it while the projection moves away: a lean that
/// reverses through flat, a first frame with almost no time, and a resize,
/// dock or navigation change during the return. Whenever the canvas is
/// drawn it is within FLAT_CANVAS_EXIT_PX (plus the rounding of two screen
/// positions) of the projection, the 3D wall is within FLAT_CANVAS_ENTER_PX,
/// and a held lean ends on the wall.
#[test]
fn the_crisp_canvas_follows_the_projection_through_reversals_and_resizes() {
    const NEAR: f32 = 0.05;
    const DT: f32 = 1.0 / 60.0;
    const LEAN: Vec2 = Vec2::new(0.05, -0.03);
    let size = Vec2::new(1600.0, 958.0);
    // One frame of the given inputs; `None` once the projection rests.
    struct Inputs {
        size: Vec2,
        dock_shift: Vec2,
        nav_scale: f32,
        nav_offset: Vec2,
        tilt: Option<Vec2>,
        dt: f32,
    }
    let plain = |tilt: Option<Vec2>| Inputs {
        size,
        dock_shift: Vec2::ZERO,
        nav_scale: 1.0,
        nav_offset: Vec2::ZERO,
        tilt,
        dt: DT,
    };
    type Schedule<'a> = Box<dyn Fn(usize, bool) -> Inputs + 'a>;
    // Each frame's inputs from its index and whether the crisp canvas has
    // appeared yet; the last frames hold the final inputs.
    let scenarios: Vec<(&str, usize, Schedule, bool)> = vec![
        (
            "reverse lean",
            60 * 40,
            Box::new(|frame: usize, _: bool| {
                plain(Some(if frame < 60 * 10 { LEAN } else { -LEAN }))
            }),
            true,
        ),
        (
            "reverse lean slowly",
            60 * 40,
            Box::new(|frame: usize, _: bool| {
                // The goal sweeps through flat over 10 s.
                let t = (frame as f32 / 600.0 - 1.0).clamp(-1.0, 1.0);
                plain(Some(-LEAN * t))
            }),
            true,
        ),
        (
            "first frame almost no time",
            60 * 30,
            Box::new(|frame: usize, _: bool| Inputs {
                dt: if frame == 0 { 1e-7 } else { DT },
                ..plain(Some(LEAN))
            }),
            true,
        ),
        (
            "resize during the return",
            60 * 40,
            Box::new(|frame: usize, crisp: bool| {
                let mut inputs = plain((frame < 60 * 30).then_some(LEAN));
                if crisp {
                    inputs.size = Vec2::new(1200.0, 958.0);
                }
                inputs
            }),
            false,
        ),
        // 3 px a frame from 11.7 s into the return, across the default switch
        // at about 14 s.
        (
            "live resize during the return",
            60 * 50,
            Box::new(|frame: usize, _: bool| {
                let mut inputs = plain((frame < 60 * 30).then_some(LEAN));
                let shrink = frame.saturating_sub(60 * 30 + 700) as f32 * 3.0;
                inputs.size = Vec2::new((1600.0 - shrink).max(900.0), 958.0);
                inputs
            }),
            false,
        ),
        (
            "dock opens during the return",
            60 * 40,
            Box::new(|frame: usize, crisp: bool| Inputs {
                dock_shift: if crisp {
                    Vec2::new(0.15, 0.0)
                } else {
                    Vec2::ZERO
                },
                ..plain((frame < 60 * 30).then_some(LEAN))
            }),
            false,
        ),
        (
            "pinch zoom during the return",
            60 * 40,
            Box::new(|frame: usize, crisp: bool| Inputs {
                nav_scale: if crisp { 1.5 } else { 1.0 },
                nav_offset: if crisp {
                    Vec2::new(-400.0, -240.0)
                } else {
                    Vec2::ZERO
                },
                ..plain((frame < 60 * 30).then_some(LEAN))
            }),
            false,
        ),
    ];
    for tilt_decay in [None, Some(0.8_f32), Some(20.0_f32)] {
        for (name, frames, schedule, held) in &scenarios {
            let label = format!("{name}, tilt decay {tilt_decay:?}");
            let mut camera = FlatAdaptiveProjection::default();
            let rounding = 2.0 * size.x * f32::EPSILON;
            let (mut worst_wall, mut worst_crisp, mut crisp_frames) = (0.0_f32, 0.0_f32, 0_usize);
            let mut seen_crisp = false;
            let mut last = None;
            // A held lean ends with its schedule; a return gets a minute to rest.
            let end = if *held { *frames } else { frames + 60 * 60 };
            for frame in 0..end {
                let inputs = schedule(frame.min(*frames), seen_crisp);
                let Some(drawn) = draw_flat_3d(
                    &mut camera,
                    inputs.size,
                    inputs.dock_shift,
                    inputs.nav_scale,
                    inputs.nav_offset,
                    inputs.tilt,
                    inputs.dt,
                    tilt_decay,
                    NEAR,
                    &label,
                ) else {
                    assert!(
                        inputs.tilt.is_none() || inputs.tilt == Some(Vec2::ZERO),
                        "{label}: frame {frame} rests while the goal leans"
                    );
                    last = None;
                    if frame >= *frames {
                        break;
                    }
                    continue;
                };
                let allowed = if drawn.crisp {
                    FLAT_CANVAS_EXIT_PX + rounding
                } else {
                    FLAT_CANVAS_ENTER_PX
                };
                assert!(
                    drawn.mismatch <= allowed,
                    "{label}: frame {frame} draws the {} {} px off the projection (allowed {allowed})",
                    if drawn.crisp { "crisp canvas" } else { "wall" },
                    drawn.mismatch
                );
                if drawn.crisp {
                    worst_crisp = worst_crisp.max(drawn.mismatch);
                    crisp_frames += 1;
                    seen_crisp = true;
                } else {
                    worst_wall = worst_wall.max(drawn.mismatch);
                }
                last = Some(drawn.crisp);
            }
            println!(
                "{label}: {crisp_frames} crisp frames; worst {worst_crisp:.2e} px crisp, {worst_wall:.2e} px wall; last {last:?}"
            );
            if *held {
                assert_eq!(
                    last,
                    Some(false),
                    "{label}: a held lean ends on the 3D wall"
                );
            } else {
                assert!(
                    seen_crisp,
                    "{label}: the return never reaches the crisp canvas"
                );
                assert!(
                    camera.is_at_rest(),
                    "{label}: no rest within a minute of the return"
                );
            }
        }
    }
}
