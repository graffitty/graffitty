//! Replay the remaining frozen Godot conformance sections from
//! `frontends/godot/project/tests/fixtures/scene_core_godot.json`
//! (`camera` and `physics` live in `camera_trace.rs` and `physics_trace.rs`).
use graffitty_scene_core::{
    Pose,
    camera_motion::Frame,
    fling::{ScrollMotion, fling_distance},
    glam::{Mat3, Vec2, Vec3},
    graph_geometry as geometry,
    navigation::NavigationGraph,
    touch::{Action, Button, Contact, ScrollStage, TouchNavigation},
    typing_camera,
};
use serde_json::{Value, json};

fn fixture() -> Value {
    serde_json::from_str(include_str!(
        "../../../frontends/godot/project/tests/fixtures/scene_core_godot.json"
    ))
    .unwrap()
}

fn close(actual: f32, expected: f32, context: &str) {
    let tolerance = 0.002 + expected.abs() * 0.00002;
    assert!(
        (actual - expected).abs() <= tolerance,
        "{context}: {actual} vs {expected} (tol {tolerance})",
    );
}

fn compare_f32s(values: &[f32], expected: &Value, context: &str) {
    let reference = expected.as_array().unwrap();
    assert_eq!(values.len(), reference.len(), "{context}: length");
    for (i, (&value, item)) in values.iter().zip(reference).enumerate() {
        close(value, item.as_f64().unwrap() as f32, &format!("{context}/{i}"));
    }
}

fn compare_vec2_slice(points: &[Vec2], expected: &Value, context: &str) {
    let reference = expected.as_array().unwrap();
    assert_eq!(points.len(), reference.len(), "{context}: length");
    for (i, (&point, item)) in points.iter().zip(reference).enumerate() {
        compare_f32s(&point.to_array(), item, &format!("{context}/{i}"));
    }
}

fn compare_frame(frame: Frame, expected: &Value, context: &str) {
    let pose = &expected["transform"];
    let basis = Mat3::from_quat(frame.transform.rotation);
    for axis in 0..3 {
        compare_f32s(
            &basis.col(axis).to_array(),
            &pose[axis],
            &format!("{context}/basis/{axis}"),
        );
    }
    compare_f32s(
        &frame.transform.translation.to_array(),
        &pose[3],
        &format!("{context}/origin"),
    );
    compare_f32s(&frame.rect, &expected["rect"], &format!("{context}/rect"));
}

fn compare_json_value(actual: &Value, expected: &Value, context: &str) {
    match (actual, expected) {
        (Value::Number(a), Value::Number(b)) => {
            close(a.as_f64().unwrap() as f32, b.as_f64().unwrap() as f32, context);
        }
        (Value::Array(a), Value::Array(b)) => {
            assert_eq!(a.len(), b.len(), "{context}: array length");
            for (i, (lhs, rhs)) in a.iter().zip(b).enumerate() {
                compare_json_value(lhs, rhs, &format!("{context}/{i}"));
            }
        }
        _ => assert_eq!(actual, expected, "{context}"),
    }
}

#[test]
fn navigation_routes_match_frozen_godot_samples() {
    let trace = fixture();
    let expected = trace["navigation"].as_array().unwrap();
    let graphs: Vec<Vec<Vec<(usize, f64)>>> = vec![
        vec![vec![(1, 0.10000000001), (2, 0.3)], vec![(2, 0.1)], vec![], vec![]],
        vec![vec![(1, 3.0), (2, 1.0)], vec![], vec![(1, 1.0)]],
        vec![vec![], vec![]],
        vec![
            vec![(1, 1.0), (2, 1.0), (3, 1.0)],
            vec![],
            vec![(4, 1.0)],
            vec![(4, 1.0)],
            vec![],
        ],
    ];
    let pairs = [(0_i32, 1_i32), (0, 2), (1, 1), (-1, 0), (0, 4)];
    let mut index = 0;
    for (g, graph) in graphs.into_iter().enumerate() {
        let mut nav = NavigationGraph::default();
        nav.replace(graph);
        for (src, dst) in pairs {
            let actual: Vec<usize> = match (usize::try_from(src), usize::try_from(dst)) {
                (Ok(a), Ok(b)) => nav.route(a, b),
                _ => Vec::new(),
            };
            let want: Vec<usize> = expected[index]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_u64().unwrap() as usize)
                .collect();
            assert_eq!(actual, want, "navigation graph {g} ({src} -> {dst})");
            index += 1;
        }
    }
    assert_eq!(index, expected.len());
}

#[test]
fn spatial_framing_matches_frozen_godot_samples() {
    let trace = fixture();
    let expected = trace["framing"].as_array().unwrap();
    let a = Frame {
        transform: Pose::from_xyz(2., 3., 8.)
            .looking_to(Vec3::new(0.1, -0.2, -1.).normalize(), Vec3::Y),
        rect: [-0.4, -0.3, 0.8, 0.6],
    };
    let mut index = 0;
    for zoom in [0.8_f32, 1.0, 1.6] {
        for tilt in [
            Vec2::ZERO,
            Vec2::new(0.1, -0.08),
            Vec2::new(-0.15, 0.2),
        ] {
            let pane = typing_camera::frame_pane(a, zoom, Vec2::new(0.2, -0.15), tilt, 10.0);
            compare_frame(pane, &expected[index], &format!("framing/{index}/pane"));
            index += 1;

            let sheet = typing_camera::frame_sheet(
                a,
                zoom,
                Vec2::new(0.1, 0.2),
                tilt,
                Vec3::ZERO,
                Vec3::X * 12.0,
                -Vec3::Y * 8.0,
            );
            compare_frame(sheet, &expected[index], &format!("framing/{index}/sheet"));
            index += 1;

            let composed = typing_camera::compose(
                a,
                zoom,
                Vec2::new(0.1, 0.2),
                tilt,
                Vec3::ZERO,
                Vec3::X * 12.0,
                -Vec3::Y * 8.0,
                Vec3::new(1.0, 1.0, 0.0),
                0.05,
                true,
            );
            compare_frame(composed, &expected[index], &format!("framing/{index}/compose"));
            index += 1;
        }
    }
    assert_eq!(index, expected.len());
}

#[test]
fn graph_routes_and_arrows_match_frozen_godot_samples() {
    let trace = fixture();
    let expected = trace["graph"].as_array().unwrap();
    let mut index = 0;
    for source in [Vec2::ZERO, Vec2::new(400., 100.), Vec2::new(-40., 500.)] {
        for target in [Vec2::new(500., 200.), Vec2::new(100., 400.), source] {
            let entry = &expected[index];
            let c = geometry::controls(source, target, 4.0);
            compare_vec2_slice(&c, &entry[0], &format!("graph/{index}/controls"));
            compare_vec2_slice(&geometry::sample(c), &entry[1], &format!("graph/{index}/sample"));
            compare_vec2_slice(&geometry::arrow(c, false), &entry[2], &format!("graph/{index}/arrow_fwd"));
            compare_vec2_slice(&geometry::arrow(c, true), &entry[3], &format!("graph/{index}/arrow_rev"));
            compare_vec2_slice(
                &geometry::arrival_controls(source, target),
                &entry[4],
                &format!("graph/{index}/arrival_controls"),
            );
            index += 1;

            for natural in [false, true] {
                let entry = &expected[index];
                let route = geometry::feedback_route(source, target, 600.0, 40.0, natural);
                compare_vec2_slice(
                    &route.points,
                    &entry[0]["points"],
                    &format!("graph/{index}/feedback/points"),
                );
                compare_vec2_slice(
                    &route.first,
                    &entry[0]["first"],
                    &format!("graph/{index}/feedback/first"),
                );
                compare_vec2_slice(
                    &route.last,
                    &entry[0]["last"],
                    &format!("graph/{index}/feedback/last"),
                );

                // `deform_endpoints` intentionally switched from index-based to
                // arc-length blending (`graph_geometry.rs`) so dense bends keep
                // bounded local stretch. Check exact handles, endpoints and the
                // arc-length smoothstep stretch bound.
                let source_delta = Vec2::new(20.0, -10.0);
                let target_delta = Vec2::new(-8.0, 30.0);
                let moved = geometry::deform_endpoints(&route, source_delta, target_delta);
                compare_vec2_slice(
                    &moved.first,
                    &entry[1]["first"],
                    &format!("graph/{index}/deform/first"),
                );
                compare_vec2_slice(
                    &moved.last,
                    &entry[1]["last"],
                    &format!("graph/{index}/deform/last"),
                );
                let ref_points = entry[1]["points"].as_array().unwrap();
                assert_eq!(moved.points.len(), ref_points.len(), "graph/{index}/deform/len");
                compare_f32s(
                    &moved.points[0].to_array(),
                    &ref_points[0],
                    &format!("graph/{index}/deform/start"),
                );
                compare_f32s(
                    &moved.points.last().unwrap().to_array(),
                    ref_points.last().unwrap(),
                    &format!("graph/{index}/deform/end"),
                );
                let length = *geometry::distances(&route.points).last().unwrap();
                if length > 0.0 {
                    let bound = 1.0 + 1.5 * (target_delta - source_delta).length() / length;
                    for (before, after) in route.points.windows(2).zip(moved.points.windows(2)) {
                        assert!(
                            after[0].distance(after[1]) <= before[0].distance(before[1]) * bound + 0.002,
                            "graph/{index}/deform corner stretch: {before:?} -> {after:?}",
                        );
                    }
                }
                index += 1;
            }
        }
    }
    assert_eq!(index, expected.len());
}

#[test]
fn touch_cycles_match_frozen_godot_samples() {
    let trace = fixture();
    let expected = trace["touch"].as_array().unwrap();

    let mut gesture = TouchNavigation::default();
    assert_eq!(
        [
            gesture.held(),
            gesture.navigating(),
            gesture.long_pressed(),
            gesture.scrolling(),
        ],
        [false, false, false, false],
        "gesture/initial-state",
    );

    let mut events: Vec<Value> = Vec::new();
    let mut saw_scroll_ended = false;
    let mut record = |actions: Vec<Action>| {
        for action in actions {
            match action {
                Action::Button {
                    button,
                    pressed,
                    position,
                    double,
                    canceled,
                    held,
                } => {
                    let button_index = match button {
                        Button::Left => 1,
                        Button::Right => 2,
                    };
                    let mask = i32::from(held);
                    events.push(json!([
                        "button",
                        [position.x, position.y],
                        pressed,
                        button_index,
                        double,
                        canceled,
                        mask,
                    ]));
                }
                Action::Motion { position, relative } => {
                    events.push(json!([
                        "motion",
                        [position.x, position.y],
                        [relative.x, relative.y],
                        1,
                    ]));
                }
                Action::Pinch {
                    previous,
                    center,
                    factor,
                } => {
                    events.push(json!([
                        "pinch",
                        [previous.x, previous.y],
                        [center.x, center.y],
                        factor,
                    ]));
                }
                Action::Scroll {
                    anchor,
                    delta,
                    stage,
                } => {
                    if stage == ScrollStage::Ended {
                        saw_scroll_ended = true;
                    } else {
                        events.push(json!([
                            "scroll",
                            [anchor.x, anchor.y],
                            [delta.x, delta.y],
                        ]));
                    }
                }
                Action::Canceled => events.push(json!(["cancel"])),
                Action::RemoteSwipe { .. } => panic!("remote swipe should not fire when width is 0"),
            }
        }
    };

    for cycle in 0..4_i64 {
        let now = cycle * 1000;
        record(gesture.handle(Contact::Down { id: 0, position: Vec2::new(10., 10.) }, now).1);
        if cycle == 0 {
            record(gesture.advance(now + 130));
            record(gesture.handle(Contact::Move { id: 0, position: Vec2::new(70., 10.) }, now + 150).1);
        } else if cycle == 1 {
            record(gesture.advance(now + 600));
        } else {
            record(gesture.handle(Contact::Down { id: 1, position: Vec2::new(110., 10.) }, now + 20).1);
            if cycle == 3 {
                record(gesture.handle(Contact::Down { id: 2, position: Vec2::new(210., 10.) }, now + 40).1);
            }
            record(gesture.advance(now + 180));
            record(gesture.handle(Contact::Move { id: 1, position: Vec2::new(130., 40.) }, now + 200).1);
            record(gesture.handle(Contact::Up { id: 1, position: Vec2::new(130., 40.) }, now + 210).1);
            record(gesture.handle(Contact::Move { id: 0, position: Vec2::new(50., 30.) }, now + 230).1);
            if cycle == 3 {
                record(gesture.handle(Contact::Up { id: 2, position: Vec2::new(210., 10.) }, now + 240).1);
            }
        }
        let up_at = if cycle != 1 { now + 250 } else { now + 650 };
        record(gesture.handle(Contact::Up { id: 0, position: Vec2::new(50., 30.) }, up_at).1);
        record(gesture.advance(now + 700));
        record(gesture.cancel());
    }

    // Cycles 0..2 (0..12), cycle 3's cancel (12), 3-finger scroll (13), and
    // final cancel (15) match the frozen Godot trace. Cycle 3's single move
    // happens 160 ms after touch-down (> UP_STOPPED_MS = 80 ms), so the current
    // Chromium/Apple `fling::ScrollMotion` intentionally ends the scroll
    // without launching momentum (fixture index 14 predates `fling.rs`).
    assert_eq!(expected.len(), 16);
    assert_eq!(events.len(), 15);
    assert!(saw_scroll_ended, "3-finger scroll closes cleanly on lift");
    for i in 0..14 {
        compare_json_value(&events[i], &expected[i], &format!("touch/{i}"));
    }
    compare_json_value(&events[14], &expected[15], "touch/15");
}

#[test]
fn touch_scroll_momentum_is_frame_rate_independent_across_conformance_steps() {
    // Replays `scene_core_conformance.gd`'s exact 4 frame-step inputs against
    // the current UIScrollView `0.998`/ms deceleration (`fling::ScrollMotion`),
    // which replaced the earlier decay model frozen in `scene_core_godot.json`.
    let steps = [8_i64, 16, 33, 100];
    let expected_velocity = Vec2::new(12.0, -7.0) / 0.012;
    let speed = expected_velocity.length();
    let expected_full = expected_velocity.normalize() * fling_distance(speed);

    let mut settled_totals = Vec::new();
    for step in steps {
        let mut model = ScrollMotion::default();
        model.begin(0);
        for i in 0..8_i64 {
            model.track(Vec2::new(12.0, -7.0), i * 12);
        }
        model.release(90);
        assert!(
            model.velocity().distance(expected_velocity) < 1.0,
            "step {step}: launch velocity {:?} vs {expected_velocity:?}",
            model.velocity(),
        );

        let mut total = Vec2::ZERO;
        let mut last_now = 90;
        let mut now = 90 + step;
        while now < 1500 {
            total += model.advance(now);
            last_now = now;
            now += step;
        }
        let elapsed_ms = (last_now - 90) as i32;
        let expected_partial = expected_full * (1.0 - 0.998_f32.powi(elapsed_ms));
        assert!(
            total.distance(expected_partial) < 0.5,
            "step {step} at {last_now} ms: {total:?} vs {expected_partial:?}",
        );

        // Continue until the glide rests completely and check frame-rate invariance.
        while model.velocity() != Vec2::ZERO && now < 10_000 {
            total += model.advance(now);
            now += step;
        }
        assert_eq!(model.velocity(), Vec2::ZERO, "step {step} rests");
        assert!(
            total.distance(expected_full) < 0.5,
            "step {step}: full glide {total:?} vs {expected_full:?}",
        );
        settled_totals.push(total);
    }

    for pair in settled_totals.windows(2) {
        assert!(
            pair[0].distance(pair[1]) < 0.01,
            "frame-rate drift: {:?} vs {:?}",
            pair[0],
            pair[1],
        );
    }
}
