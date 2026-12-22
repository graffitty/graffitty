//! Compare the portable router with fixtures exported by the actual Godot code.
use glam::Vec2;
use graffitty_scene_core::graph_geometry as geometry;
use serde_json::Value;

#[test]
fn port_rows_use_screen_hit_targets_and_only_collapse_when_they_do_not_fit() {
    // Five touch targets fit in a 200px pane; the old five-row threshold
    // required 220px even though only four gaps separate their centres.
    let pitch = geometry::port_row_pitch(800., 200., 5, 44.).unwrap();
    assert!((pitch * 0.25 - 44.).abs() < 0.001);
    assert!(geometry::port_row_pitch(800., 183., 5, 44.).is_none());
    assert!(geometry::port_row_pitch(800., 184., 5, 44.).is_some());
    assert!(geometry::port_row_pitch(800., 120., 5, 28.).is_some());
    assert!(geometry::port_row_pitch(800., 119., 5, 28.).is_none());
}

#[test]
fn port_rows_respect_zoom_theme_size_and_visible_dot_bounds() {
    for (canvas, screen, count, hit) in [(800., 200., 5, 44.), (60., 240., 5, 44.), (800., 600., 9, 52.)] {
        let pitch = geometry::port_row_pitch(canvas, screen, count, hit).unwrap() * screen / canvas;
        assert!(pitch >= hit - 0.001, "separate hit targets: {pitch} < {hit}");
        assert!((count - 1) as f32 * pitch + 8. <= screen + 0.001, "dots fit the pane");
    }
    assert!(geometry::port_row_pitch(800., 200., 5, 52.).is_none());
    assert_eq!(geometry::port_row_pitch(0., 0., 1, 44.), Some(0.));
    assert_eq!(geometry::port_row_pitch(0., 0., 0, 44.), Some(0.));
    for height in [0., -1., f32::NAN, f32::INFINITY] {
        assert!(geometry::port_row_pitch(800., height, 5, 44.).is_none());
    }
}

#[test]
fn port_banks_collapse_at_the_fit_and_expand_only_with_margin_under_zoom_jitter() {
    for (count, hit) in [(5, 28.), (5, 44.), (3, 44.), (9, 28.)] {
        let fit = (count - 1) as f32 * hit + 8.;
        // Without history it is exactly the pitch rule.
        for step in -40..=40 {
            let screen = fit + step as f32 * 0.25;
            assert_eq!(
                geometry::port_bank_compact(screen, count, hit, false),
                geometry::port_row_pitch(screen, screen, count, hit).is_none(),
                "{count} x {hit} at {screen}"
            );
        }
        // Collapse at the same fit, however it got there.
        assert!(geometry::port_bank_compact(fit - 0.01, count, hit, false));
        assert!(geometry::port_bank_compact(fit - 0.01, count, hit, true));
        // Re-expand only with the margin to spare.
        assert!(geometry::port_bank_compact(fit + geometry::port_bank_expand_margin(count, hit) - 0.01, count, hit, true));
        assert!(!geometry::port_bank_compact(fit + geometry::port_bank_expand_margin(count, hit), count, hit, true));

        // Pinch jitter of +-1.5 points around the fit and around the
        // expand line flips at most once, and an expanded bank always has a pitch.
        for centre in [fit, fit + geometry::port_bank_expand_margin(count, hit)] {
            for start in [false, true] {
                let (mut compact, mut flips) = (start, 0);
                for frame in 0..200 {
                    let screen = centre + 1.5 * (frame as f32 * 0.7).sin();
                    let next = geometry::port_bank_compact(screen, count, hit, compact);
                    flips += usize::from(next != compact);
                    compact = next;
                    if !compact {
                        assert!(geometry::port_row_pitch(screen, screen, count, hit).is_some());
                    }
                }
                assert!(flips <= 1, "{count} x {hit} around {centre} from {start}: {flips} flips");
            }
        }
    }
    // One port never collapses; invalid heights always do.
    assert!(!geometry::port_bank_compact(0., 1, 44., true));
    for height in [0., -1., f32::NAN, f32::INFINITY] {
        assert!(geometry::port_bank_compact(height, 5, 44., false));
    }
}

/// The reported zoom-out flicker: pinch jitter of +-3% around the zoom where a
/// five-port bank stops fitting. Deciding on the fit alone (release Godot's
/// `port_row_pitch < 0`) flips compact every few frames, and every flip moves
/// the bank's displayed sockets between spread rows and a single point.
/// With the expand margin the bank flips at most once.
#[test]
fn zoom_jitter_at_the_fit_threshold_flips_a_bank_at_most_once() {
    for (count, hit) in [(5_usize, 44_f32), (5, 28.), (3, 44.), (9, 28.)] {
        let fit = (count - 1) as f32 * hit + 8.;
        let margin = geometry::port_bank_expand_margin(count, hit);
        assert!(margin >= 0.1 * fit - 1e-3 && margin >= geometry::PORT_BANK_EXPAND_MARGIN, "{count} x {hit}: {margin}");
        assert!(geometry::port_bank_compact(fit - 0.01, count, hit, false), "collapses where rows stop fitting");
        assert!(!geometry::port_bank_compact(fit, count, hit, false));
        assert!(geometry::port_bank_compact(fit + margin - 0.01, count, hit, true), "expands only with the margin");
        assert!(!geometry::port_bank_compact(fit + margin, count, hit, true));
        for centre in [fit, fit + margin] {
            let screen = |frame: i32| centre * (1. + 0.03 * (frame as f32 * 0.7).sin());
            let (mut threshold_flips, mut was) = (0, None);
            let (mut flips, mut compact) = (0, false);
            for frame in 0..200 {
                let fits_only = geometry::port_row_pitch(500., screen(frame), count, hit).is_none();
                if was.is_some_and(|w| w != fits_only) { threshold_flips += 1; }
                was = Some(fits_only);
                let next = geometry::port_bank_compact(screen(frame), count, hit, compact);
                if frame > 0 && next != compact { flips += 1; }
                compact = next;
                if !compact {
                    assert!(geometry::port_row_pitch(500., screen(frame), count, hit).is_some(), "an expanded bank always has a pitch");
                }
            }
            if centre == fit {
                assert!(threshold_flips > 10, "the fixture reproduces the flicker: {threshold_flips}");
            }
            assert!(flips <= 1, "{count} x {hit} at {centre}: {flips} flips");
        }
    }
    assert_eq!(geometry::port_bank_expand_margin(1, 44.), geometry::PORT_BANK_EXPAND_MARGIN);
}

/// Routing uses resting rows. Compact sockets draw at the bank centre.
#[test]
fn resting_port_offsets_spread_or_collapse() {
    assert_eq!(geometry::resting_port_offset(0, 5, 44., 500.), -88.);
    assert_eq!(geometry::resting_port_offset(4, 5, 44., 120.), 48.);
    assert_eq!(geometry::resting_port_offset(2, 5, 44., 500.), 0.);
    for i in 0..5 {
        assert_eq!(geometry::port_offset(i, 5, 44., true), 0.);
    }
    assert_eq!(geometry::resting_port_offset(0, 1, 44., 500.), 0.);
}

/// The zoom-out report at its threshold: the camera zoom jitters +-2% around
/// the zoom where a bank stops fitting (and around the zoom where it may expand
/// again). The compact state changes at most once, and so do the bank's displayed
/// sockets at a fixed pitch. Deciding on the fit alone changes both many times.
#[test]
fn two_percent_zoom_jitter_keeps_compact_state_and_socket_offsets_stable() {
    let (count, hit, sheet_height) = (5_usize, 44_f32, 300_f32);
    let fit = (count - 1) as f32 * hit + 8.;
    let margin = geometry::port_bank_expand_margin(count, hit);
    // Camera zooms at which the bank's screen height is the fit and the expand line.
    for (label, threshold) in [("collapse", fit / sheet_height), ("expand", (fit + margin) / sheet_height)] {
        for start_compact in [false, true] {
            let anchors = |compact: bool| -> Vec<f32> {
                (0..count).map(|i| geometry::port_offset(i, count, hit.min(sheet_height / count as f32), compact)).collect()
            };
            let (mut compact, mut fit_only) = (start_compact, start_compact);
            let (mut state_changes, mut anchor_changes, mut fit_only_changes) = (0, 0, 0);
            let mut shown = anchors(compact);
            for frame in 0..240 {
                let zoom = threshold * (1. + 0.02 * (frame as f32 * 0.9).sin());
                let screen = sheet_height * zoom;
                let next = geometry::port_bank_compact(screen, count, hit, compact);
                if next != compact { state_changes += 1; }
                compact = next;
                let now = anchors(compact);
                if now != shown { anchor_changes += 1; }
                shown = now;
                let next_fit_only = geometry::port_row_pitch(sheet_height, screen, count, hit).is_none();
                if next_fit_only != fit_only { fit_only_changes += 1; }
                fit_only = next_fit_only;
            }
            assert!(state_changes <= 1, "{label}, start compact {start_compact}: {state_changes} compact changes");
            assert!(anchor_changes <= 1, "{label}, start compact {start_compact}: {anchor_changes} anchor changes");
            assert_eq!(anchor_changes, state_changes, "anchors move only with the compact state");
            if label == "collapse" {
                assert!(fit_only_changes > 20, "the fixture sits on the threshold: fit-only changes {fit_only_changes}");
            }
        }
    }
}

/// Nine tiled panes send to their left neighbours. Return runs across
/// different destinations must stay apart regardless of input order.
#[test]
fn return_wires_into_different_inputs_get_distinct_lanes() {
    use graffitty_scene_core::return_lanes::{Wire, plan};
    let mut wires: Vec<Wire> = (1..9).map(|i| Wire {
        key: format!("t{}>t{}", i + 1, i),
        source: Vec2::new(i as f32 * 170. + 156., 80.),
        target: Vec2::new((i - 1) as f32 * 170. - 6., 80.),
        bottom: 160.,
    }).collect();
    let (lanes, stats) = plan(&wires);
    assert_eq!(stats.cramped, 0);
    let routes: Vec<_> = wires.iter().zip(&lanes).map(|(w, lane)| {
        geometry::automatic_route(w.source, w.target, w.bottom, lane.unwrap()).points
    }).collect();
    // No two routes share a horizontal run closer than 6 units.
    let runs = |p: &[Vec2]| -> Vec<(f32, f32, f32)> {
        p.windows(2).filter(|s| (s[0].y - s[1].y).abs() < 0.01 && (s[0].x - s[1].x).abs() >= 4.)
            .map(|s| (s[0].y, s[0].x.min(s[1].x), s[0].x.max(s[1].x))).collect()
    };
    for i in 0..routes.len() {
        for j in i + 1..routes.len() {
            for a in runs(&routes[i]) {
                for b in runs(&routes[j]) {
                    let shared = (a.2.min(b.2) - a.1.max(b.1)).max(0.);
                    assert!((a.0 - b.0).abs() >= 6. || shared == 0., "{} and {} share {shared} at y {} / {}", wires[i].key, wires[j].key, a.0, b.0);
                }
            }
        }
    }
    wires.reverse();
    let (mut reversed, _) = plan(&wires);
    reversed.reverse();
    assert_eq!(lanes, reversed);
}

fn point(value: &Value) -> Vec2 {
    Vec2::new(
        value[0].as_f64().unwrap() as f32,
        value[1].as_f64().unwrap() as f32,
    )
}

#[test]
fn blender_handles_points_and_tangents_match_the_compiled_reference() {
    let reference: Value = serde_json::from_str(include_str!(
        "../../../tests/fixtures/blender_link_reference.json"
    )).unwrap();
    let cases = reference["cases"].as_array().unwrap();
    assert!(!cases.is_empty());
    for case in cases {
        let controls = &case["controls"];
        let curve = geometry::controls(
            point(&controls[0]), point(&controls[3]), case["curving"].as_f64().unwrap() as f32,
        );
        for (i, handle) in curve.iter().enumerate() {
            assert!(handle.distance(point(&controls[i])) < 0.001, "{case}");
        }
        for i in 0..5 {
            let t = i as f32 / 4.;
            let sample = &case["samples"][i];
            let tangent = Vec2::new(sample[2].as_f64().unwrap() as f32, sample[3].as_f64().unwrap() as f32);
            assert!(geometry::evaluate(curve, t).distance(point(sample)) < 0.001, "{case} t={t}");
            assert!(geometry::tangent(curve, t).distance(tangent) < 0.0001, "{case} t={t}");
        }
    }
}

#[test]
fn steep_forward_and_reverse_arrows_follow_the_visible_wire_clear_of_the_socket() {
    assert!(geometry::arrow(geometry::controls(Vec2::ZERO, Vec2::ZERO, 4.), false).is_empty());
    for end in [Vec2::new(12., 300.), Vec2::new(12., -300.), Vec2::new(-12., 300.)] {
        let curve = geometry::controls(Vec2::ZERO, end, 4.);
        let samples: Vec<_> = (0..24).map(|i| geometry::evaluate(curve, i as f32 / 23.)).collect();
        let lengths = geometry::distances(&samples);
        for reverse in [false, true] {
            let arrow = geometry::arrow(curve, reverse);
            let direction = (arrow[0] - (arrow[1] + arrow[2]) * 0.5).normalize();
            let distance = if reverse { 10. } else { lengths[23] - 10. };
            let t = geometry::parameter_at_distance(&lengths, distance);
            let expected = geometry::tangent(curve, t) * if reverse { -1. } else { 1. };
            assert!(arrow[0].distance(if reverse { Vec2::ZERO } else { end }) > 8.);
            assert!(direction.y.abs() > 0.9 && direction.dot(expected) > 0.999);
        }
    }
}

#[test]
fn displayed_links_bound_cubic_error_and_keep_even_motion_around_bends() {
    for end in [Vec2::new(2000., 1400.), Vec2::new(-1800., 900.), Vec2::new(20., 1800.)] {
        let curve = geometry::controls(Vec2::ZERO, end, 4.);
        let path = geometry::sample(curve);
        for i in 0..=1000 {
            let exact = geometry::evaluate(curve, i as f32 / 1000.);
            let error = path.windows(2).map(|p| geometry::distance_to_segment(exact, p[0], p[1]))
                .fold(f32::INFINITY, f32::min);
            assert!(error <= 0.21, "{end:?} sample {i}: {error}");
        }
    }
    assert_eq!(geometry::sample(geometry::controls(Vec2::ZERO, Vec2::X * 2000., 4.)).len(), 2);
    for end in [Vec2::new(500., 300.), Vec2::new(-300., 0.)] {
        let path = geometry::sample(geometry::controls(Vec2::ZERO, end, 4.));
        let lengths = geometry::distances(&path);
        let mut previous = path[0];
        for distance in (2..*lengths.last().unwrap() as usize).step_by(2) {
            let next = geometry::at_distance(&path, &lengths, distance as f32);
            assert!((previous.distance(next) - 2.).abs() < 0.15);
            previous = next;
        }
    }
}

#[test]
fn cuts_require_finite_crossings_and_include_endpoint_contacts() {
    let a = Vec2::new(0., 0.);
    let b = Vec2::new(10., 0.);
    assert_eq!(
        geometry::intersection(a, b, Vec2::new(4., -3.), Vec2::new(4., 3.)),
        Some(Vec2::new(4., 0.))
    );
    assert_eq!(geometry::intersection(a, b, b, Vec2::new(10., 5.)), Some(b));
    for (c, d) in [
        (Vec2::new(11., -3.), Vec2::new(11., 3.)),
        (Vec2::new(1., 1.), Vec2::new(9., 1.)),
        (a, b),
        (a, a),
    ] {
        assert!(geometry::intersection(a, b, c, d).is_none());
    }
}
fn compare(actual: &[Vec2], expected: &Value, label: &str) {
    let expected = expected.as_array().unwrap();
    assert_eq!(actual.len(), expected.len(), "{label}: sample count");
    for (index, (actual, expected)) in actual.iter().zip(expected).enumerate() {
        let expected = point(expected);
        assert!(
            actual.distance(expected) < 0.003,
            "{label}[{index}]: {actual:?} != {expected:?}"
        );
    }
}

#[test]
fn godot_controls_feedback_sampling_arc_lengths_and_arrows() {
    let reference: Value =
        serde_json::from_str(include_str!("fixtures/graph-geometry-godot.json")).unwrap();
    for (index, fixture) in reference["fixtures"].as_array().unwrap().iter().enumerate() {
        let a = point(&fixture["a"]);
        let b = point(&fixture["b"]);
        let mode = fixture["mode"].as_str().unwrap();
        let label = format!("{index}/{mode}");
        let control = match mode {
            "arrival" => geometry::arrival_controls(a, b),
            "directed" => {
                geometry::directed_controls(a, b, Vec2::new(0.6, 0.8), Vec2::new(-0.8, 0.6))
            }
            _ => geometry::controls(a, b, 4.),
        };
        compare(&control, &fixture["control"], &label);
        let points = if mode == "feedback" {
            geometry::feedback(a, b, fixture["return_y"].as_f64().unwrap() as f32, 58.)
        } else {
            geometry::sample(control)
        };
        compare(&points, &fixture["points"], &label);
        let lengths = geometry::distances(&points);
        for (actual, expected) in lengths.iter().zip(fixture["lengths"].as_array().unwrap()) {
            assert!(
                (actual - expected.as_f64().unwrap() as f32).abs() < 0.003,
                "{label}: arc length"
            );
        }
        compare(
            &geometry::path_arrow(&points, 0.5),
            &fixture["arrow"],
            &format!("{label}/arrow"),
        );
        compare(
            &[geometry::at_distance(
                &points,
                &lengths,
                lengths.last().unwrap() * 0.371,
            )],
            &fixture["sample"],
            &format!("{label}/arc sample"),
        );
    }
}

#[test]
fn collinear_reversals_are_not_flattened_to_the_endpoint_chord() {
    let points = geometry::sample([Vec2::ZERO, Vec2::X * 400., Vec2::X * -400., Vec2::X * 20.]);
    assert!(points.iter().any(|p| p.x > 100.));
    assert!(points.iter().any(|p| p.x < -80.));
    assert!(geometry::distances(&points).last().unwrap() > &400.);
}

#[test]
fn spreading_ports_does_not_stretch_dense_return_corners_into_spikes() {
    let route = geometry::feedback_route(Vec2::new(400., 200.), Vec2::new(0., 200.), 600., 40., true);
    let length = *geometry::distances(&route.points).last().unwrap();
    // Zoom spreads the bottom output down while the receiver stays centered.
    // Smoothstep's maximum slope is 1.5, so local stretch must be bounded by
    // physical distance along the wire, even in densely sampled bends.
    for shift in [-300., 0., 300.] {
        let moved = geometry::deform_endpoints(&route, Vec2::Y * shift, Vec2::ZERO);
        assert_eq!(moved.points[0], route.points[0] + Vec2::Y * shift);
        assert_eq!(moved.points.last(), route.points.last());
        let bound = 1. + 1.5 * shift.abs() / length;
        for (before, after) in route.points.windows(2).zip(moved.points.windows(2)) {
            assert!(after[0].distance(after[1]) <= before[0].distance(before[1]) * bound + 0.001,
                "corner stretched from {before:?} to {after:?}");
        }
    }
}

#[test]
fn endpoint_motion_is_independent_of_straight_segment_subdivision() {
    let route = geometry::feedback_route(Vec2::new(400., 200.), Vec2::new(0., 200.), 600., 40., true);
    let mut denser = route.clone();
    denser.points.insert(1, route.points[0].lerp(route.points[1], 0.5));
    let source = Vec2::new(15., 300.);
    let target = Vec2::new(-20., -40.);
    let moved = geometry::deform_endpoints(&route, source, target);
    let mut dense_moved = geometry::deform_endpoints(&denser, source, target);
    dense_moved.points.remove(1);
    for (a, b) in moved.points.iter().zip(&dense_moved.points) {
        assert!(a.distance(*b) < 0.001, "sample density changed the visible wire: {a:?} vs {b:?}");
    }
    let coincident = geometry::Route { points: vec![Vec2::ZERO; 2], first: [Vec2::ZERO; 4], last: [Vec2::ZERO; 4] };
    assert_eq!(geometry::deform_endpoints(&coincident, source, target).points, vec![source, target]);
}

#[test]
fn natural_arrivals_preserve_source_side_and_distinct_return_approaches() {
    use graffitty_scene_core::return_lanes::{Lanes, Wire, plan};

    let target_rect = [550_f32, 50., 200., 150.];
    let target = Vec2::new(target_rect[0] - 6., target_rect[1] + target_rect[3] * 0.5);
    let target_bottom = target_rect[1] + target_rect[3];
    let forward_sources = [
        ("t2", [60_f32, 450., 150., 100.]),
        ("t3", [250., 350., 150., 100.]),
        ("t4", [300., 10., 150., 100.]),
    ];
    for (id, rect) in forward_sources {
        let source = Vec2::new(rect[0] + rect[2] + 6., rect[1] + rect[3] * 0.5);
        let bottom = target_bottom.max(rect[1] + rect[3]);
        let route = geometry::automatic_route(source, target, bottom, Lanes::default());
        assert_eq!(route.first, route.last, "{id} should be a forward route");
        let tangent = (route.last[3] - route.last[2]).normalize();
        if id == "t4" {
            assert!(tangent.y > 0., "upper source {id} approaches from above: {tangent:?}");
        } else {
            assert!(tangent.y < 0., "lower source {id} approaches from below: {tangent:?}");
        }
    }

    // Move all three sources right of t1 so they return into the same input.
    let return_wires: Vec<Wire> = forward_sources
        .iter()
        .enumerate()
        .map(|(idx, (id, rect))| {
            let x = 800. + (idx + 2) as f32 * 10.;
            let source = Vec2::new(x + rect[2] + 6., rect[1] + rect[3] * 0.5);
            Wire {
                key: format!("{id}/out>t1/in"),
                source,
                target,
                bottom: target_bottom.max(rect[1] + rect[3]),
            }
        })
        .collect();
    let (lanes, stats) = plan(&return_wires);
    assert_eq!(stats.cramped, 0);
    let mut approaches = Vec::new();
    let mut up_lanes = std::collections::BTreeSet::new();
    for (wire, lane) in return_wires.iter().zip(lanes) {
        let lane = lane.expect("return wire should receive a lane");
        up_lanes.insert(lane.up);
        let route = geometry::automatic_route(wire.source, wire.target, wire.bottom, lane);
        let tangent = (route.last[3] - route.last[2]).normalize();
        assert!(
            tangent.y < -0.5,
            "{} return route must approach steeply from below: {tangent:?}",
            wire.key
        );
        approaches.push(route.last[2]);
    }
    assert_eq!(up_lanes.len(), 3, "distinct sources must use distinct up lanes");
    for i in 0..approaches.len() {
        for j in i + 1..approaches.len() {
            assert!(
                approaches[i].distance(approaches[j]) > 1.,
                "sources {i} and {j} collapsed onto the same return approach: {:?} vs {:?}",
                approaches[i],
                approaches[j]
            );
        }
    }
}
