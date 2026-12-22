use glam::Vec2;
use graffitty_scene_core::typing_camera::TypingCamera;

#[test]
fn typing_return_reaches_rest_at_native_viewport_sizes() {
    for viewport in [Vec2::new(1200., 800.), Vec2::new(3840., 2160.)] {
        for fps in [30, 60, 120] {
            let mut camera = TypingCamera::default();
            camera.unbounded_pan = true;
            camera.follow_rect = Some([8., 42., viewport.x - 16., viewport.y - 50.]);
            camera.follow_top_inset = 38.;
            camera.configure(Vec2::splat(0.7), 1.);
            let cursor = Vec2::new(80., 95.);
            for frame in 0..fps * 9 {
                let typing = frame < fps * 3 / 2;
                camera.advance(
                    1. / fps as f32,
                    cursor,
                    viewport,
                    Vec2::new(10., 20.),
                    if typing { 2. } else { 1. },
                    if typing { 18_f32.to_radians() } else { 0. },
                    if typing { 20. } else { 0. },
                    2.,
                    typing,
                    if typing { 0.8 } else { 2.5 },
                    true,
                );
            }
            assert!(
                !camera.framing_returning,
                "Typing leaves a permanent animation deadline at {viewport:?}/{fps} FPS: {camera:?}"
            );
            assert!((camera.zoom - 1.).abs() < 1e-5);
            assert_eq!(
                camera.tilt,
                Vec2::ZERO,
                "Invisible residual tilt keeps invalidating scenery at {viewport:?}/{fps} FPS"
            );
        }
    }
}

/// `idle_after` (Godot's and GPUI's default).
const IDLE_AFTER: f64 = 1.5;

/// GPUI's adaptive camera from 1.3 s after a key over `steps`: the lens
/// weight (in over 0.8 s, out over 2.5 s) and a Flat 2D pose easing toward
/// the typing frame or rest. `split`: the frame's steps as GPUI takes them
/// (`typing_steps`); otherwise a crossing step idles whole, as before.
fn ease_across_idle(steps: &[f64], split: bool) -> (f32, f32, Vec2) {
    use graffitty_scene_core::{
        adaptive_projection::FlatAdaptiveProjection,
        typing_camera::{decay_step, typing_steps},
    };
    let size = Vec2::new(1280., 760.);
    let typed = (1.1, Vec2::new(-40., -20.));
    let mut projection = FlatAdaptiveProjection::default();
    let mut pose = projection.project_2d(size, typed.0, typed.1, 0.3, 10., 1.5);
    let (mut since, mut lens) = (1.3, 0.9_f32);
    for &step in steps {
        let portions: Vec<(f64, bool)> = if split {
            typing_steps(since, step, IDLE_AFTER).collect()
        } else {
            vec![(step, since + step < IDLE_AFTER)]
        };
        since += step;
        for (dt, typing) in portions {
            lens = decay_step(lens, if typing { 1. } else { 0. }, dt as f32, if typing { 0.8 } else { 2.5 });
            let (zoom, offset) = if typing { typed } else { (1., Vec2::ZERO) };
            pose = projection.project_2d(size, zoom, offset, dt as f32, 10., 1.5);
        }
    }
    (lens, pose.zoom, pose.offset)
}

/// navlive3d198: at a variable frame rate the frame that crossed
/// `idle_after` eased its whole step toward rest, so runs drifted apart by
/// up to 10.7 px at 1519 ms. Split at the crossing, 20 ms, uneven 33 ms and
/// fixed 50 ms frames land on the same camera 0.4 s on.
#[test]
fn the_step_crossing_idle_after_eases_the_same_at_any_frame_rate() {
    let cadences: [Vec<f64>; 3] = [vec![0.02; 20], [vec![0.033; 12], vec![0.004]].concat(), vec![0.05; 8]];
    let spread = |split: bool| {
        let runs: Vec<_> = cadences.iter().map(|steps| ease_across_idle(steps, split)).collect();
        runs.iter().fold((0_f32, 0_f32, 0_f32), |worst, run| {
            (
                worst.0.max((run.0 - runs[0].0).abs()),
                worst.1.max((run.1 - runs[0].1).abs()),
                worst.2.max(run.2.distance(runs[0].2)),
            )
        })
    };
    let (lens, zoom, offset) = spread(true);
    assert!(lens < 1e-4 && zoom < 1e-4 && offset < 0.01, "split: lens {lens}, zoom {zoom}, offset {offset} px");
    let (lens, _, _) = spread(false);
    assert!(lens > 1e-3, "a whole idle crossing step differs by only {lens}");
}

#[test]
fn typing_portions_split_only_the_step_that_crosses_idle_after() {
    use graffitty_scene_core::typing_camera::typing_portions;
    assert_eq!(typing_portions(1.0, 0.02, IDLE_AFTER), (0.02, 0.));
    assert_eq!(typing_portions(1.6, 0.02, IDLE_AFTER), (0., 0.02));
    assert_eq!(typing_portions(IDLE_AFTER, 0.02, IDLE_AFTER), (0., 0.02), "idle from idle_after on");
    let (typing, idle) = typing_portions(1.49, 0.04, IDLE_AFTER);
    assert!((typing - 0.01).abs() < 1e-12 && (idle - 0.03).abs() < 1e-12);
    assert_eq!(typing_portions(1e9, 0.05, IDLE_AFTER), (0., 0.05), "cancelled typing");
    assert_eq!(typing_portions(1.0, f64::NAN, IDLE_AFTER), (0., 0.));
    assert_eq!(typing_portions(1.0, -0.01, IDLE_AFTER), (0., 0.));
}

/// The steps GPUI's `advance_typing` takes. A redraw with no time while
/// typing used to idle for that frame, ending a typing frame hold (and
/// resetting a resting Flat 2D camera); it types. Each boundary is as
/// `typing_portions`: idle from `idle_after` on, a step landing on it types.
#[test]
fn typing_steps_type_until_idle_after_even_for_a_frame_with_no_time() {
    use graffitty_scene_core::typing_camera::typing_steps;
    let steps = |since: f64, step: f64| typing_steps(since, step, IDLE_AFTER).collect::<Vec<_>>();
    assert_eq!(steps(1.0, 0.), [(0., true)], "a redraw while typing");
    assert_eq!(steps(IDLE_AFTER, 0.), [(0., false)], "a redraw once idle");
    assert_eq!(steps(1e9, 0.), [(0., false)], "a redraw after cancelled typing");
    assert_eq!(steps(1.0, 0.02), [(0.02, true)]);
    assert_eq!(steps(1.48, 0.02), [(0.02, true)], "landing on idle_after types");
    assert_eq!(steps(IDLE_AFTER, 0.02), [(0.02, false)]);
    let crossing = steps(1.49, 0.04);
    assert_eq!(crossing.len(), 2);
    assert!(crossing[0].1 && !crossing[1].1, "typing first: {crossing:?}");
    assert!((crossing[0].0 - 0.01).abs() < 1e-12 && (crossing[1].0 - 0.03).abs() < 1e-12, "{crossing:?}");
    assert_eq!(steps(1.0, f64::NAN), [(0., true)], "no usable time is no time");
}
