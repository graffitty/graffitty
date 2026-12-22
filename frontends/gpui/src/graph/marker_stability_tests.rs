//! Regression tests for zoom/pan-stable queue/receipt markers and resting-height
//! port compact/pitch decisions in `graph::diagram`.

// Not `super::*`: that brings in `gpui::test`.
use super::{
    Diagram, MarkerPlans, MeasuredPath, PLAN_MIN_SCALE, Pattern, Pos, TransitionSnapshot, Vec2, Wire,
    WirePaint, arrival_marker, disc_quad, geo, handle_sheet, place_marker, point, port_bank_layout, queue_marker,
    reveal, rgb, socket_anchor, wire_lanes,
};
use gpui::px;
use graffitty_client_core::graph_flow::Waiting;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

fn project(p: Vec2, origin: [f32; 2], scale: f32) -> Pos {
    point((p.x - origin[0]) * scale, (p.y - origin[1]) * scale)
}

fn unproject(p: Pos, origin: [f32; 2], scale: f32) -> Vec2 {
    Vec2::new(p.x / scale + origin[0], p.y / scale + origin[1])
}

fn make_wire(key: &str, sheet: &[Vec2], origin: [f32; 2], scale: f32) -> Wire {
    Wire {
        key: key.into(),
        revision: Some(1),
        points: sheet.iter().map(|&p| project(p, origin, scale)).collect(),
        color: rgb(0x89ddbd),
        source: rgb(0x89ddbd),
        pattern: Pattern::Solid,
        width: 1.5,
        unit: scale.max(1.),
        arrow: Some(scale),
        hops: vec![0],
        bundle: None,
        paint: WirePaint::Line,
        dim_offscreen: false,
        reveal_span: [0., 1.],
    }
}

fn make_waiting(key: &str, received: bool) -> Waiting {
    Waiting {
        edge: key.into(),
        edge_revision: 1,
        received,
        failed: false,
        ids: BTreeSet::from(["q1".into()]),
    }
}

/// Run on each frame of the Flat 2D and 3D camera sweep.
pub(super) fn check_projected_return_markers(
    origin: [f32; 2],
    scale: f32,
    screen: impl Fn(Pos) -> Vec2,
) {
    let route = geo::automatic_route(
        Vec2::new(820., 420.), Vec2::new(620., 420.), 480., Default::default(),
    );
    let wire = make_wire("t1/out>t0/in", &route.points, origin, scale);
    let projected: Vec<_> = wire.points.iter().copied().map(&screen).collect();
    let mut snapshot = TransitionSnapshot {
        stroke_origin: origin,
        stroke_zoom: scale,
        wires: Rc::new(vec![wire]),
        ..Default::default()
    };
    for received in [false, true] {
        snapshot.refresh_waiting(&[make_waiting("t1/out>t0/in", received)], 0.3);
        assert_eq!(snapshot.indicators_on(1.).count(), 1);
        let (at, waiting, fraction) = &snapshot.indicators[0];
        assert_eq!(waiting.received, received);
        let marker = screen(*at);
        let gap = projected.windows(2)
            .map(|pair| geo::distance_to_segment(marker, pair[0], pair[1]))
            .fold(f32::INFINITY, f32::min);
        assert!(gap <= 2., "zoom {scale}, received {received}: off wire by {gap} pt");

        // Cross the reveal boundary in both directions, including the exact landing.
        assert!(*fraction > 0. && *fraction <= 1.);
        let before = (*fraction - 0.001).max(0.);
        let after = (*fraction + 0.001).min(1.);
        let mut drawn = Vec::new();
        for (connected, visible) in [(before, false), (*fraction, true), (after, true),
            (*fraction, true), (before, false)]
        {
            let mut shown = snapshot.indicators_on(connected);
            let indicator = shown.next();
            assert_eq!(indicator.is_some(), visible, "received {received}, reveal {connected}");
            assert!(shown.next().is_none());
            if let Some((point, _)) = indicator {
                // Allow the same 1% arc-length tolerance as the queue trace.
                reveal::trim(&route.points, (connected + 0.01).min(1.), &mut drawn);
                let sheet = unproject(*point, origin, scale);
                assert!(drawn.windows(2).any(|pair| {
                    geo::distance_to_segment(sheet, pair[0], pair[1]) < 0.01
                }), "marker appeared ahead of its wire at {connected}");
            }
        }
    }
}

fn parallel_return_sheet_routes() -> (Vec<Vec2>, Vec<Vec2>, Vec2, Vec2) {
    let source_a = Vec2::new(620., 120.);
    let source_b = Vec2::new(620., 160.);
    let target = Vec2::new(140., 120.);
    let bottom = 320.;
    let lane_a = wire_lanes::Lanes { up: 0, ..Default::default() };
    let lane_b = wire_lanes::Lanes { up: 1, ..Default::default() };
    let route_a = geo::automatic_route(source_a, target, bottom, lane_a).points;
    let route_b = geo::automatic_route(source_b, target, bottom, lane_b).points;
    (route_a, route_b, source_a, target)
}

#[test]
fn zoom_in_pins_arrival_marker_and_outgoing_keeps_screen_offset() {
    let (route_a, route_b, _source_a, _target) = parallel_return_sheet_routes();
    let origin = [40., 25.];
    let wires_1x = vec![
        make_wire("a", &route_a, origin, 1.),
        make_wire("b", &route_b, origin, 1.),
    ];
    let arrival_1x = unproject(
        arrival_marker(&wires_1x, "a", &wires_1x[0].points, 1.),
        origin,
        1.,
    );

    // Zooming in (`scale >= 1`) uses the 1x decision in sheet space.
    for scale in [1.0_f32, 1.5, 2.25, 3.5] {
        let wires = vec![
            make_wire("a", &route_a, origin, scale),
            make_wire("b", &route_b, origin, scale),
        ];
        let mark_sheet = unproject(
            arrival_marker(&wires, "a", &wires[0].points, scale),
            origin,
            scale,
        );
        assert!(
            mark_sheet.distance(arrival_1x) < 1e-3,
            "zoom-in {scale}x shifted arrival marker: {mark_sheet:?} vs {arrival_1x:?}"
        );
    }

    // Outgoing queue markers sit 12 screen points (at most 20% of projected
    // length) from the output, matching Godot's `queue_indicator_position`.
    for scale in [0.45_f32, 1.0, 2.5] {
        let wire = make_wire("a", &route_a, origin, scale);
        let (screen_pos, fraction) = queue_marker(std::slice::from_ref(&wire), &wire, false, scale);
        let path = MeasuredPath::new(&wire.points);
        let expected_pos = path.at(12.0_f32.min(path.total() * 0.2));
        let expected_fraction = reveal::queue(false, path.total());
        assert!(
            (screen_pos.x - expected_pos.x).abs() < 1e-4
                && (screen_pos.y - expected_pos.y).abs() < 1e-4,
            "outgoing marker at {scale}x: {screen_pos:?} vs {expected_pos:?}"
        );
        assert!((fraction - expected_fraction).abs() < 1e-5);
    }
}

#[test]
fn zoom_out_arrival_markers_stay_on_their_rising_lanes_and_match_sheet_solver() {
    let (route_a, route_b, _source_a, target) = parallel_return_sheet_routes();
    let origin = [-120., 80.];
    let lane_a_x = target.x - wire_lanes::Lanes { up: 0, ..Default::default() }.up_clearance();
    let lane_b_x = target.x - wire_lanes::Lanes { up: 1, ..Default::default() }.up_clearance();

    for scale in [1.0_f32, 0.85, 0.7, 0.55, 0.4] {
        let wires = vec![
            make_wire("a", &route_a, origin, scale),
            make_wire("b", &route_b, origin, scale),
        ];
        for (idx, (key, route, lane_x)) in [
            ("a", &route_a, lane_a_x),
            ("b", &route_b, lane_b_x),
        ]
        .into_iter()
        .enumerate()
        {
            let other = if idx == 0 {
                ("b", route_b.as_slice())
            } else {
                ("a", route_a.as_slice())
            };
            let direct = geo::arrival_marker_at_scale(key, route, [other], |p| *p, scale);
            let via_diagram = unproject(
                arrival_marker(&wires, key, &wires[idx].points, scale),
                origin,
                scale,
            );
            assert!(
                via_diagram.distance(direct) < 1e-3,
                "key {key} at {scale}x diverged from direct sheet solver: {via_diagram:?} vs {direct:?}"
            );
            assert!(
                (via_diagram.x - lane_x).abs() < 0.05 && via_diagram.y > target.y,
                "key {key} at {scale}x left its rising lane x={lane_x}: {via_diagram:?}"
            );
        }
    }
}

#[test]
fn large_pan_origin_causes_no_precision_jitter() {
    let (route_a, route_b, _source_a, _target) = parallel_return_sheet_routes();
    let near_origin = [0., 0.];
    let far_origin = [25_000., -18_000.];

    for scale in [0.45_f32, 1.0, 2.5] {
        let near = vec![
            make_wire("a", &route_a, near_origin, scale),
            make_wire("b", &route_b, near_origin, scale),
        ];
        let far = vec![
            make_wire("a", &route_a, far_origin, scale),
            make_wire("b", &route_b, far_origin, scale),
        ];
        let (near_pos, near_frac) = queue_marker(&near, &near[0], true, scale);
        let (far_pos, far_frac) = queue_marker(&far, &far[0], true, scale);
        let near_sheet = unproject(near_pos, near_origin, scale);
        let far_sheet = unproject(far_pos, far_origin, scale);
        assert!(
            near_sheet.distance(far_sheet) < 1e-3,
            "scale={scale}: far origin drifted {near_sheet:?} vs {far_sheet:?}"
        );
        assert!((near_frac - far_frac).abs() < 1e-5);
    }
}

#[test]
fn live_diagram_hit_test_transition_refresh_and_receipt_tick_agree() {
    let (route_a, route_b, _source_a, _target) = parallel_return_sheet_routes();
    let origin = [75., -30.];
    let waiting = vec![make_waiting("a", true), make_waiting("b", false)];

    for scale in [0.45_f32, 1.0, 2.25] {
        let wires = vec![
            make_wire("a", &route_a, origin, scale),
            make_wire("b", &route_b, origin, scale),
        ];
        let indicators: Vec<(String, Pos, Waiting)> = waiting
            .iter()
            .map(|w| {
                let wire = wires.iter().find(|wire| wire.key == w.edge).unwrap();
                let (at, _) = queue_marker(&wires, wire, w.received, scale);
                (w.edge.clone(), at, w.clone())
            })
            .collect();
        let diagram = Diagram {
            strokes: vec![],
            sockets: vec![],
            compact: BTreeSet::new(),
            wires: wires.clone(),
            previews: vec![],
            hops: vec![],
            handles: BTreeMap::new(),
            indicators: indicators.clone(),
            ring: None,
            origin: point(origin[0], origin[1]),
            scale: point(scale, scale),
        };
        let mut snap = TransitionSnapshot {
            stroke_origin: origin,
            stroke_zoom: scale,
            wires: Rc::new(wires.clone()),
            ..Default::default()
        };
        snap.refresh_waiting(&waiting, 0.3);

        assert_eq!(snap.indicators.len(), 2);
        for (i, (key, live_at, w)) in indicators.iter().enumerate() {
            let snap_at = snap.indicators[i].0;
            assert!(
                (live_at.x - snap_at.x).abs() < 1e-4 && (live_at.y - snap_at.y).abs() < 1e-4,
                "scale={scale} key={key}: live {live_at:?} vs snapshot {snap_at:?}"
            );
            // Hit testing hits the exact marker position.
            assert_eq!(diagram.indicator(*live_at), Some(key.as_str()));
            if w.received {
                // Receipt tick calls `arrival_marker` directly with the same scale.
                let tick_at = arrival_marker(&wires, key, &wires[0].points, scale);
                assert!(
                    (live_at.x - tick_at.x).abs() < 1e-4 && (live_at.y - tick_at.y).abs() < 1e-4,
                    "scale={scale}: receipt tick {tick_at:?} vs indicator {live_at:?}"
                );
            }
        }

        // Zooming a snapshot in (`scale >= 1`) and refreshing keeps received markers pinned.
        if scale >= 1.0 {
            let mut zoomed = snap.zoomed([400., 300.], 1.5);
            let received_before = zoomed.indicators[0].0;
            zoomed.refresh_waiting(&waiting, 0.5);
            let received_after = zoomed.indicators[0].0;
            assert!(
                (received_after.x - received_before.x).abs() < 1e-2
                    && (received_after.y - received_before.y).abs() < 1e-2,
                "zoomed refresh jumped received marker at {scale}x: {received_after:?} vs {received_before:?}"
            );
            assert_eq!(zoomed.indicators[0].2, reveal::INPUT);
        }
    }
}

#[test]
fn degenerate_scales_and_short_routes_stay_finite() {
    let empty = make_wire("e", &[], [0., 0.], 1.);
    let single = make_wire("s", &[Vec2::new(10., 20.)], [0., 0.], 1.);
    for scale in [0., -1., f32::NAN, f32::INFINITY] {
        for wire in [&empty, &single] {
            for received in [false, true] {
                let (pos, frac) = queue_marker(std::slice::from_ref(wire), wire, received, scale);
                assert!(pos.x.is_finite() && pos.y.is_finite() && frac.is_finite());
            }
        }
    }
}

#[test]
fn resting_height_locks_compact_mode_and_pitch_during_typing_pulse_without_affecting_expand() {
    // 5 output ports with 28 px hit pitch: threshold is 120 screen px (4 * 28 + 8 = 120).
    let counts = [1, 5];
    let hit = 28.;
    let scale = 1.0;
    let resting_height = 118.; // just below threshold -> compact at rest
    let pulsing_height = 132.; // typing zoom pulse pushes rendered height above threshold
    let expanded_height = 680.; // expanded pane's resting base[3] is full inner area

    let (rest_pitches, rest_compact, rest_stack) =
        port_bank_layout(resting_height, scale, counts, hit, false);
    assert!(rest_compact, "resting pane below 120px must be compact");
    assert!(rest_pitches[1].is_none());

    // Passing the pulsing rendered height would have flipped compact off; using
    // resting `base[3]` keeps compact mode, pitches and stack_pitch unchanged.
    let (_pulse_pitches, pulse_compact, _pulse_stack) =
        port_bank_layout(pulsing_height, scale, counts, hit, false);
    assert!(!pulse_compact, "sanity: pulsing height alone crosses threshold");
    let (same_pitches, same_compact, same_stack) =
        port_bank_layout(resting_height, scale, counts, hit, false);
    assert_eq!(
        (same_pitches, same_compact, same_stack),
        (rest_pitches, rest_compact, rest_stack)
    );

    // Expanded pane updates resting `base[3]` to the expanded area -> expands ports normally.
    let (exp_pitches, exp_compact, _exp_stack) =
        port_bank_layout(expanded_height, scale, counts, hit, false);
    assert!(!exp_compact, "expanded pane must leave compact mode");
    assert!(exp_pitches[1].is_some_and(|p| p >= hit));
}

#[test]
fn refresh_waiting_reuses_positions_across_blink_and_metadata_updates() {
    let (route_a, route_b, _source_a, _target) = parallel_return_sheet_routes();
    let origin = [30., -15.];
    let scale = 0.65_f32; // below 1x: exercises zoomed-out scale too
    let wires = vec![
        make_wire("a", &route_a, origin, scale),
        make_wire("b", &route_b, origin, scale),
    ];
    let mut snap = TransitionSnapshot {
        stroke_origin: origin,
        stroke_zoom: scale,
        wires: Rc::new(wires),
        ..Default::default()
    };
    let initial = vec![make_waiting("a", true), make_waiting("b", false)];
    snap.refresh_waiting(&initial, 0.1);
    assert_eq!(snap.indicators.len(), 2);

    let id = snap.indicators[0].1.ids.first().unwrap().as_ptr();
    let mut failed = initial.clone();
    failed[0].failed = true;
    snap.refresh_waiting(&failed, 0.4);
    assert!(snap.indicators[0].1.failed);
    assert_eq!(snap.indicators[0].1.ids.first().unwrap().as_ptr(), id);
    snap.refresh_waiting(&initial, 0.5);
    assert!(!snap.indicators[0].1.failed);
    assert_eq!(snap.indicators[0].1.ids.first().unwrap().as_ptr(), id);

    // Plant sentinel positions to prove the next call takes the reuse path
    // without recomputing marker geometry.
    let sentinel_a = point(-999., -888.);
    let sentinel_b = point(-777., -666.);
    snap.indicators[0].0 = sentinel_a;
    snap.indicators[1].0 = sentinel_b;

    let mut updated = initial.clone();
    updated[0].failed = true;
    updated[0].ids.insert("q2".into());
    updated[1].ids.insert("q3".into());
    snap.refresh_waiting(&updated, 0.85);

    assert_eq!(snap.blink, 0.85, "blink must always refresh on reuse");
    assert_eq!(snap.indicators[0].0, sentinel_a, "unchanged received marker must reuse position");
    assert_eq!(snap.indicators[1].0, sentinel_b, "unchanged outgoing marker must reuse position");
    assert!(snap.indicators[0].1.failed, "failed flag must refresh on reuse");
    assert!(snap.indicators[0].1.ids.contains("q2"), "waiting ids must refresh on reuse");
    assert!(snap.indicators[1].1.ids.contains("q3"), "waiting ids must refresh on reuse");
}

#[test]
fn refresh_waiting_invalidates_on_revision_direction_order_geometry_zoom_and_pan_changes() {
    let (route_a, route_b, _source_a, _target) = parallel_return_sheet_routes();
    let origin = [20., 10.];
    let scale = 0.7_f32;
    let base_wires = || {
        vec![
            make_wire("a", &route_a, origin, scale),
            make_wire("b", &route_b, origin, scale),
        ]
    };
    let waiting = vec![make_waiting("a", true), make_waiting("b", false)];
    let sentinel = point(-999., -999.);

    let fresh_with_sentinel = || {
        let mut snap = TransitionSnapshot {
            stroke_origin: origin,
            stroke_zoom: scale,
            wires: Rc::new(base_wires()),
            ..Default::default()
        };
        snap.refresh_waiting(&waiting, 0.1);
        snap.indicators[0].0 = sentinel;
        snap.indicators[1].0 = sentinel;
        snap
    };

    // 1. Waiting revision change -> recomputes (unmatched edge dropped).
    {
        let mut snap = fresh_with_sentinel();
        let mut changed = waiting.clone();
        changed[0].edge_revision = 2;
        snap.refresh_waiting(&changed, 0.2);
        assert_eq!(snap.indicators.len(), 1);
        assert_eq!(snap.indicators[0].1.edge, "b");
        assert_ne!(snap.indicators[0].0, sentinel);
    }

    // 2. Waiting direction (`received`) flip -> recomputes.
    {
        let mut snap = fresh_with_sentinel();
        let mut flipped = waiting.clone();
        flipped[0].received = false;
        snap.refresh_waiting(&flipped, 0.2);
        assert_ne!(snap.indicators[0].0, sentinel);
        let (expected, expected_frac) = queue_marker(&snap.wires, &snap.wires[0], false, scale);
        assert_eq!(snap.indicators[0].0, expected);
        assert_eq!(snap.indicators[0].2, expected_frac);
    }

    // 3. Waiting ordering change -> recomputes in new order.
    {
        let mut snap = fresh_with_sentinel();
        let reordered = vec![waiting[1].clone(), waiting[0].clone()];
        snap.refresh_waiting(&reordered, 0.2);
        assert_eq!(snap.indicators[0].1.edge, "b");
        assert_eq!(snap.indicators[1].1.edge, "a");
        assert_ne!(snap.indicators[0].0, sentinel);
        assert_ne!(snap.indicators[1].0, sentinel);
    }

    // 4. Wire geometry point move -> recomputes.
    {
        let mut snap = fresh_with_sentinel();
        Rc::make_mut(&mut snap.wires)[0].points[0].x += 12.;
        snap.refresh_waiting(&waiting, 0.2);
        assert_ne!(snap.indicators[0].0, sentinel);
    }

    // 5. Wire ordering swap -> recomputes.
    {
        let mut snap = fresh_with_sentinel();
        Rc::make_mut(&mut snap.wires).swap(0, 1);
        snap.refresh_waiting(&waiting, 0.2);
        assert_ne!(snap.indicators[0].0, sentinel);
    }

    // 6. Wire revision change -> recomputes.
    {
        let mut snap = fresh_with_sentinel();
        Rc::make_mut(&mut snap.wires)[0].revision = Some(9);
        snap.refresh_waiting(&waiting, 0.2);
        assert_eq!(snap.indicators.len(), 1);
        assert_eq!(snap.indicators[0].1.edge, "b");
    }

    // 7. Zoom change below 1x (`0.7 -> 0.45`) and via `zoomed()` -> recomputes at real scale.
    {
        let mut snap = fresh_with_sentinel();
        let new_scale = 0.45_f32;
        snap.stroke_zoom = new_scale;
        snap.wires = Rc::new(vec![
            make_wire("a", &route_a, origin, new_scale),
            make_wire("b", &route_b, origin, new_scale),
        ]);
        snap.refresh_waiting(&waiting, 0.2);
        assert_ne!(snap.indicators[0].0, sentinel);
        let (expected, _) = queue_marker(&snap.wires, &snap.wires[0], true, new_scale);
        assert_eq!(snap.indicators[0].0, expected);

        let mut zoomed = snap.zoomed([300., 200.], 0.8);
        assert!((zoomed.stroke_zoom - new_scale * 0.8).abs() < 1e-6);
        zoomed.indicators[0].0 = sentinel;
        zoomed.refresh_waiting(&waiting, 0.3);
        assert_ne!(zoomed.indicators[0].0, sentinel);
        let (expected_zoomed, _) =
            queue_marker(&zoomed.wires, &zoomed.wires[0], true, zoomed.stroke_zoom);
        assert_eq!(zoomed.indicators[0].0, expected_zoomed);
    }

    // 8. Pan (`stroke_origin`) change -> recomputes.
    {
        let mut snap = fresh_with_sentinel();
        snap.stroke_origin = [origin[0] + 150., origin[1] - 40.];
        snap.refresh_waiting(&waiting, 0.2);
        assert_ne!(snap.indicators[0].0, sentinel);
    }

    // 9. Empty waiting list clears indicators and updates blink.
    {
        let mut snap = fresh_with_sentinel();
        snap.refresh_waiting(&[], 0.9);
        assert!(snap.indicators.is_empty());
        assert_eq!(snap.blink, 0.9);
    }
}

#[test]
fn four_feedback_lanes_keep_received_markers_on_their_lanes_and_hit_their_own_queue() {
    // Four returns into one input, all with a received queue.
    let target = Vec2::new(140., 120.);
    let origin = [-120., 80.];
    let keys = ["a", "b", "c", "d"];
    let routes: Vec<Vec<Vec2>> = (0..4u8)
        .map(|up| {
            let source = Vec2::new(620., 120. + 40. * f32::from(up));
            geo::automatic_route(source, target, 320., wire_lanes::Lanes { up, ..Default::default() }).points
        })
        .collect();
    let wires_at = |scale| -> Vec<Wire> {
        keys.iter().zip(&routes).map(|(key, route)| make_wire(key, route, origin, scale)).collect()
    };
    let at_1x = wires_at(1.);
    let anchors: Vec<Vec2> = at_1x
        .iter()
        .map(|w| unproject(arrival_marker(&at_1x, &w.key, &w.points, 1.), origin, 1.))
        .collect();
    for scale in [0.45_f32, 4.6] {
        let wires = wires_at(scale);
        let indicators: Vec<(String, Pos, Waiting)> = wires
            .iter()
            .map(|w| (w.key.clone(), queue_marker(&wires, w, true, scale).0, make_waiting(&w.key, true)))
            .collect();
        let diagram = Diagram {
            strokes: vec![], sockets: vec![], compact: BTreeSet::new(), wires: wires.clone(),
            previews: vec![], hops: vec![], handles: BTreeMap::new(), indicators: indicators.clone(),
            ring: None, origin: point(origin[0], origin[1]), scale: point(scale, scale),
        };
        for (i, (key, at, _)) in indicators.iter().enumerate() {
            let sheet = unproject(*at, origin, scale);
            let lane_x = target.x - wire_lanes::Lanes { up: i as u8, ..Default::default() }.up_clearance();
            assert!(
                (sheet.x - lane_x).abs() < 0.05 && sheet.y > target.y,
                "{key} left its lane x={lane_x} at {scale}x: {sheet:?}"
            );
            if scale > 1. {
                assert!(sheet.distance(anchors[i]) < 1e-2, "{key} left its 1x anchor at {scale}x: {sheet:?}");
            }
            for (other, other_at, _) in &indicators[..i] {
                let apart = (at.x - other_at.x).hypot(at.y - other_at.y);
                assert!(apart >= 15.9, "{key} and {other} overlap at {scale}x: {apart}");
            }
            // The marker and a near-miss both open this lane's queue.
            for probe in [*at, point(at.x + 4., at.y - 4.)] {
                assert_eq!(diagram.indicator(probe), Some(key.as_str()), "{key} hit at {scale}x");
            }
        }
    }
}

/// ID619: received markers must not pile up where wires bundle. In a 2x2
/// grid the top-left output sits just right of the bottom-right input, so
/// `is_return` keeps each wire forward and it hooks back down into the input.
#[test]
fn sharp_hairpins_into_one_input_keep_received_markers_apart_and_near_the_input() {
    let target = Vec2::new(500., 200.);
    let origin = [380., 20.];
    let keys = ["a", "b", "c", "d"];
    let sources = [Vec2::new(512., 120.), Vec2::new(516., 60.), Vec2::new(519., 150.), Vec2::new(100., 200.)];
    let routes: Vec<Vec<Vec2>> = sources
        .iter()
        .map(|&source| {
            assert!(!geo::is_return(source, target), "{source:?} must stay a forward hairpin");
            geo::automatic_route(source, target, 320., wire_lanes::Lanes::default()).points
        })
        .collect();
    let wires_at = |scale| -> Vec<Wire> {
        keys.iter().zip(&routes).map(|(key, route)| make_wire(key, route, origin, scale)).collect()
    };
    let at_1x = wires_at(1.);
    let anchors: Vec<Vec2> =
        at_1x.iter().map(|w| unproject(queue_marker(&at_1x, w, true, 1.).0, origin, 1.)).collect();
    for scale in [0.45_f32, 1., 2.5] {
        let wires = wires_at(scale);
        let marks: Vec<Pos> = wires.iter().map(|w| queue_marker(&wires, w, true, scale).0).collect();
        for (i, at) in marks.iter().enumerate() {
            let key = keys[i];
            let sheet = unproject(*at, origin, scale);
            assert!(sheet.is_finite(), "{key} at {scale}x: {sheet:?}");
            assert!(sheet.distance(target) <= 144.01, "{key} left the input's approach at {scale}x: {sheet:?}");
            if scale > 1. {
                assert!(sheet.distance(anchors[i]) < 1e-2, "{key} left its 1x anchor at {scale}x: {sheet:?}");
            }
            for (j, other) in marks[..i].iter().enumerate() {
                let apart = (at.x - other.x).hypot(at.y - other.y);
                assert!(apart >= 15.9, "{key} and {} overlap at {scale}x: {apart}", keys[j]);
            }
        }
        // The wire from the left never bundles with the hairpins: its marker clears them.
        let d = unproject(marks[3], origin, scale);
        for route in &routes[..3] {
            let clear = route.windows(2).map(|s| geo::distance_to_segment(d, s[0], s[1])).fold(f32::INFINITY, f32::min);
            assert!(clear * scale >= 15.5, "d sits on a hairpin at {scale}x: {clear}");
        }
    }
}

fn sheet_routes(routes: &[&[Vec2]]) -> Vec<Rc<[Vec2]>> {
    routes.iter().map(|route| Rc::from(*route)).collect()
}

#[test]
fn live_marker_plans_survive_pan_and_zoom_and_match_the_sheet_solver() {
    let (route_a, route_b, _source_a, _target) = parallel_return_sheet_routes();
    let sheet = sheet_routes(&[route_a.as_slice(), route_b.as_slice()]);
    let paths = [("a", route_a.as_slice()), ("b", route_b.as_slice())];
    let mut plans = MarkerPlans::default();
    for (origin, scale) in [([40., 25.], 1.), ([-300., 80.], 0.55), ([25_000., -18_000.], 2.5), ([10., 10.], 0.4)] {
        let wires = vec![make_wire("a", &route_a, origin, scale), make_wire("b", &route_b, origin, scale)];
        plans.sync(&wires, &sheet);
        assert!(plans.covers(&wires));
        let (at, fraction) = place_marker(&mut plans, true, &wires, &wires[0], true, origin, scale);
        let direct = geo::arrival_marker_at_scale("a", &route_a, paths, |p| *p, scale);
        let placed = unproject(at, origin, scale);
        assert!(placed.distance(direct) < 1e-2, "{scale}x at {origin:?}: {placed:?} vs {direct:?}");
        assert_eq!(fraction, reveal::INPUT);
        assert_eq!(plans.plans.len(), 1, "one plan, kept across pans and zooms");
    }

    // The kept plan is used as is: placing never rescans the wires.
    let wires = vec![make_wire("a", &route_a, [0., 0.], 1.), make_wire("b", &route_b, [0., 0.], 1.)];
    let decoy = geo::ArrivalMarkerPlan::new("a", &[Vec2::ZERO, Vec2::new(100., 0.)], std::iter::empty::<(&str, &[Vec2])>(), |p| *p);
    let expected = decoy.at_scale(1.);
    plans.plans.insert("a".into(), (1, decoy));
    assert_eq!(plans.arrival("a", 2, 1.), None, "a stale revision cannot use the cached plan");
    let (at, _) = place_marker(&mut plans, true, &wires, &wires[0], true, [0., 0.], 1.);
    assert_eq!((at.x, at.y), (expected.x, expected.y));
}

#[test]
fn marker_plans_drop_on_route_revision_and_grouping_changes_only() {
    let (route_a, route_b, _source_a, _target) = parallel_return_sheet_routes();
    let sheet = sheet_routes(&[route_a.as_slice(), route_b.as_slice()]);
    let mut wires = vec![make_wire("a", &route_a, [0., 0.], 1.), make_wire("b", &route_b, [0., 0.], 1.)];
    let mut plans = MarkerPlans::default();
    let fill = |plans: &mut MarkerPlans, wires: &[Wire]| {
        place_marker(plans, true, wires, &wires[0], true, [0., 0.], 1.);
        assert_eq!(plans.plans.len(), 1);
    };
    plans.sync(&wires, &sheet);
    fill(&mut plans, &wires);

    // The same routes in new allocations keep the plan.
    plans.sync(&wires, &sheet_routes(&[route_a.as_slice(), route_b.as_slice()]));
    assert_eq!(plans.plans.len(), 1);

    // A mid-wire edit or compact sockets move a route.
    let mut moved = route_b.clone();
    moved[1].y += 4.;
    plans.sync(&wires, &sheet_routes(&[route_a.as_slice(), moved.as_slice()]));
    assert!(plans.plans.is_empty(), "a moved route drops the plans");

    // A compact bundle member takes its leader's route.
    fill(&mut plans, &wires);
    plans.sync(&wires, &sheet_routes(&[route_a.as_slice(), route_a.as_slice()]));
    assert!(plans.plans.is_empty(), "regrouped routes drop the plans");

    // A new edge revision.
    plans.sync(&wires, &sheet);
    fill(&mut plans, &wires);
    wires[1].revision = Some(2);
    plans.sync(&wires, &sheet);
    assert!(plans.plans.is_empty(), "a revision change drops the plans");

    // A replaced wire can occupy the same slot with the same revision and geometry.
    fill(&mut plans, &wires);
    wires[0].key = "replacement".into();
    assert!(!plans.covers(&wires));
    plans.sync(&wires, &sheet);
    assert!(plans.plans.is_empty());
    assert!(plans.covers(&wires));
    assert_eq!(plans.routes[0].key, "replacement");
}

#[test]
fn markers_below_the_plan_range_or_without_every_route_solve_directly() {
    let (route_a, route_b, _source_a, _target) = parallel_return_sheet_routes();
    let origin = [20., -10.];

    let scale = PLAN_MIN_SCALE * 0.6;
    let wires = vec![make_wire("a", &route_a, origin, scale), make_wire("b", &route_b, origin, scale)];
    let mut plans = MarkerPlans::default();
    plans.sync(&wires, &sheet_routes(&[route_a.as_slice(), route_b.as_slice()]));
    let (at, _) = place_marker(&mut plans, true, &wires, &wires[0], true, origin, scale);
    let paths = [("a", route_a.as_slice()), ("b", route_b.as_slice())];
    let direct = geo::arrival_marker_at_scale("a", &route_a, paths, |p| *p, scale);
    assert!(unproject(at, origin, scale).distance(direct) < 1e-2);
    assert!(plans.plans.is_empty(), "no plan below its zoom range");

    // Routes that miss a keyed wire would miss its obstacles.
    let mut partial = MarkerPlans::default();
    partial.sync(&wires[..1], &sheet_routes(&[route_a.as_slice()]));
    assert!(!partial.covers(&wires));
    let (at, _) = place_marker(&mut partial, false, &wires, &wires[0], true, origin, scale);
    assert_eq!(at, queue_marker(&wires, &wires[0], true, scale).0);
}

#[test]
fn snapshot_places_like_the_live_diagram_and_reuses_past_an_absent_wire() {
    let (route_a, route_b, _source_a, _target) = parallel_return_sheet_routes();
    let (origin, scale) = ([30., -15.], 0.7_f32);
    let wires = vec![make_wire("a", &route_a, origin, scale), make_wire("b", &route_b, origin, scale)];
    let mut live = MarkerPlans::default();
    live.sync(&wires, &sheet_routes(&[route_a.as_slice(), route_b.as_slice()]));
    let (live_at, _) = place_marker(&mut live, true, &wires, &wires[0], true, origin, scale);

    let mut snap = TransitionSnapshot {
        stroke_origin: origin,
        stroke_zoom: scale,
        wires: Rc::new(wires),
        plans: Rc::new(RefCell::new(MarkerPlans { routes: live.routes.clone(), plans: BTreeMap::new() })),
        ..Default::default()
    };
    // "elsewhere" waits on a wire this tab does not draw.
    let waiting = vec![make_waiting("a", true), make_waiting("elsewhere", true), make_waiting("b", false)];
    snap.refresh_waiting(&waiting, 0.1);
    assert_eq!(snap.indicators.len(), 2);
    assert_eq!(snap.indicators[0].0, live_at, "snapshot and live diagram place alike");

    let sentinel = [point(-999., -888.), point(-777., -666.)];
    snap.indicators[0].0 = sentinel[0];
    snap.indicators[1].0 = sentinel[1];
    let mut updated = waiting.clone();
    updated[2].ids.insert("q9".into());
    snap.refresh_waiting(&updated, 0.2);
    assert_eq!([snap.indicators[0].0, snap.indicators[1].0], sentinel, "an absent wire must not defeat reuse");
    assert!(snap.indicators[1].1.ids.contains("q9"));
}

#[test]
fn culled_marker_plans_match_plans_over_every_route() {
    let (route_a, route_b, _source_a, target) = parallel_return_sheet_routes();
    // One wire crossing the approach, and far wires that cannot reach it.
    let crossing = vec![Vec2::new(60., 200.), Vec2::new(60., 40.)];
    let far: Vec<Vec<Vec2>> = (0..6)
        .map(|i| {
            let y = 4000. + i as f32 * 60.;
            vec![Vec2::new(3000., y), Vec2::new(3300., y + 40.), Vec2::new(3600., y)]
        })
        .collect();
    let far_keys: Vec<String> = (0..far.len()).map(|i| format!("f{i}")).collect();
    let mut routes: Vec<(&str, &[Vec2])> = vec![("a", route_a.as_slice()), ("b", route_b.as_slice()), ("x", crossing.as_slice())];
    routes.extend(far_keys.iter().map(String::as_str).zip(far.iter().map(Vec::as_slice)));
    for route in &far {
        let lo = route.iter().fold(Vec2::splat(f32::INFINITY), |lo, &p| lo.min(p));
        let hi = route.iter().fold(Vec2::splat(f32::NEG_INFINITY), |hi, &p| hi.max(p));
        assert!(!geo::marker_may_intersect(target, lo, hi), "the fixture must cull its far wires");
    }

    let wires: Vec<Wire> = routes.iter().map(|(key, route)| make_wire(key, route, [0., 0.], 1.)).collect();
    let mut plans = MarkerPlans::default();
    plans.sync(&wires, &routes.iter().map(|(_, route)| Rc::from(*route)).collect::<Vec<_>>());
    for (key, route) in &routes[..2] {
        let full = geo::ArrivalMarkerPlan::new(key, route, routes.iter().copied(), |p| *p);
        for scale in [PLAN_MIN_SCALE, 0.4, 0.7, 1., 2.5, 4.6] {
            assert_eq!(plans.arrival(key, 1, scale), Some(full.at_scale(scale)), "{key} at {scale}x");
        }
    }
}

#[test]
fn resting_reroutes_route_from_their_stored_point_and_drags_follow_the_finger() {
    let stored = [1234.567_f32, -891.011];
    let mut drifted = false;
    for (origin, scale) in [([0., 0.], 1.), ([25_000.3, -18_000.7], 0.37), ([-512.25, 77.5], 2.3), ([9_999.9, 3.3], 0.61)] {
        let workspace = |p: Pos| [p.x / scale + origin[0], p.y / scale + origin[1]];
        let screen = point((stored[0] - origin[0]) * scale, (stored[1] - origin[1]) * scale);
        drifted |= workspace(screen) != stored;
        // At rest: the stored point itself, however the camera moved.
        assert_eq!(handle_sheet(stored, None, workspace), point(stored[0], stored[1]));
        // A live drag follows the finger's screen point.
        let tip = point(300.5, -42.25);
        let dragged = handle_sheet(stored, Some(tip), workspace);
        assert_eq!([dragged.x, dragged.y], workspace(tip));
    }
    assert!(drifted, "the screen round trip this replaces is not exact");
}

#[test]
fn marker_plans_absorb_route_jitter_but_not_drift_reorder_or_compact_moves() {
    let (route_a, route_b, _source_a, _target) = parallel_return_sheet_routes();
    let wires = vec![make_wire("a", &route_a, [0., 0.], 1.), make_wire("b", &route_b, [0., 0.], 1.)];
    let shifted = |route: &[Vec2], by: f32| route.iter().map(|&p| p + Vec2::new(by, -by) * std::f32::consts::FRAC_1_SQRT_2).collect::<Vec<_>>();
    let fill = |plans: &mut MarkerPlans, wires: &[Wire]| {
        place_marker(plans, true, wires, &wires[0], true, [0., 0.], 1.);
        assert_eq!(plans.plans.len(), 1);
    };
    let mut plans = MarkerPlans::default();
    plans.sync(&wires, &sheet_routes(&[route_a.as_slice(), route_b.as_slice()]));
    fill(&mut plans, &wires);

    // Each frame drifts 0.0004 further from the seed: the first two stay
    // within the 0.001 jitter, the third has moved too far in total.
    for (step, kept) in [(1., true), (2., true), (3., false)] {
        let drifted = shifted(&route_b, 0.0004 * step);
        plans.sync(&wires, &sheet_routes(&[route_a.as_slice(), drifted.as_slice()]));
        assert_eq!(!plans.plans.is_empty(), kept, "drift step {step}");
    }

    // Exact changes still drop the plans: order, revision, point count, and
    // a compact node moving its socket.
    let swapped = vec![wires[1].clone(), wires[0].clone()];
    let mut revised = wires.clone();
    revised[1].revision = Some(2);
    let mut extra = route_b.clone();
    extra.push(*extra.last().unwrap());
    let compact = shifted(&route_b, 4.);
    let cases: [(&[Wire], Vec<Rc<[Vec2]>>, &str); 4] = [
        (&swapped, sheet_routes(&[route_b.as_slice(), route_a.as_slice()]), "order"),
        (&revised, sheet_routes(&[route_a.as_slice(), route_b.as_slice()]), "revision"),
        (&wires, sheet_routes(&[route_a.as_slice(), extra.as_slice()]), "point count"),
        (&wires, sheet_routes(&[route_a.as_slice(), compact.as_slice()]), "compact move"),
    ];
    for (case_wires, sheet, what) in cases {
        plans.sync(&wires, &sheet_routes(&[route_a.as_slice(), route_b.as_slice()]));
        fill(&mut plans, &wires);
        plans.sync(case_wires, &sheet);
        assert!(plans.plans.is_empty(), "{what} must drop the plans");
    }
}

#[test]
fn a_compact_node_holds_through_zoom_jitter_and_expands_with_margin() {
    // Five outputs at 28 px fit from 120 screen points (4 * 28 + 8).
    let (counts, hit, base) = ([1, 5], 28., 200.);
    let fit = 120. / base;
    let margin = (120. + geo::port_bank_expand_margin(counts[1], hit) + 0.01) / base;
    let layout = |scale: f32, was: bool| port_bank_layout(base, scale, counts, hit, was);

    // First load: exactly the fit.
    assert!(!layout(fit, false).1);
    assert!(layout(fit * 0.999, false).1);
    // Presented compact: jitter just above the fit keeps it compact.
    let mut compact = true;
    for frame in 0..120 {
        let scale = fit * (1. + 0.01 * (frame as f32 * 0.9).sin());
        compact = layout(scale, compact).1;
        assert!(compact, "frame {frame} at {scale} re-expanded inside the margin");
    }
    // Past the margin it expands with a pitch for every bank.
    let (pitches, expanded_compact, _) = layout(margin, true);
    assert!(!expanded_compact && pitches.iter().all(Option::is_some));
    // A presented expanded node collapses at the fit, as before.
    assert!(layout(fit * 0.999, false).1);
}

#[test]
fn dense_fan_keeps_crossings_outside_the_base_marker_region() {
    let routes: Vec<_> = (0..17).map(|i| {
        let up = 40. + 18. * i as f32;
        let path = geo::return_route(Vec2::new(600. + up, 0.), Vec2::ZERO, 700. + up, 40., up);
        (format!("f{i:02}"), path.points)
    }).chain(std::iter::once(("cross".into(), vec![Vec2::new(-380., 340.), Vec2::new(-322., 340.)]))).collect();
    let wires: Vec<_> = routes.iter().map(|(k, r)| make_wire(k, r, [0., 0.], 1.)).collect();
    let mut plans = MarkerPlans::default();
    plans.sync(&wires, &routes.iter().map(|(_, r)| Rc::from(r.as_slice())).collect::<Vec<_>>());
    let paths = routes.iter().map(|(k, r)| (k.as_str(), r.as_slice()));
    let full = geo::ArrivalMarkerPlan::new("f16", &routes[16].1, paths.clone(), |p| *p);
    let omitted = geo::ArrivalMarkerPlan::new("f16", &routes[16].1, paths.take(17), |p| *p);
    assert_ne!(full.at_scale(1.), omitted.at_scale(1.));
    for scale in [PLAN_MIN_SCALE, 0.45, 1., 4.6] {
        assert_eq!(plans.arrival("f16", 1, scale), Some(full.at_scale(scale)));
    }
}

#[test]
fn waiting_wires_preserve_queue_order_and_sheet_slots_across_stems() {
    for count in [3, 80] {
        let mut wires = Vec::new();
        let mut waiting = Vec::new();
        for i in 0..count {
            let key = format!("wire-{i}");
            wires.push(make_wire("", &[], [0.; 2], 1.));
            wires.push(make_wire(&key, &[], [0.; 2], 1.));
            waiting.push(make_waiting(&key, true));
        }
        waiting.reverse();
        let mut stale = make_waiting("wire-0", false);
        stale.edge_revision = 2;
        waiting.insert(1, stale);
        waiting.push(make_waiting("missing", true));
        waiting.push(make_waiting("wire-0", false));
        let slots: Vec<_> = super::waiting_wires(&wires, &waiting).map(|(group, slot, wire)| {
            assert_eq!(group.edge, wire.key);
            assert_eq!(Some(group.edge_revision), wire.revision);
            slot
        }).collect();
        assert_eq!(slots, (0..count).rev().chain([0]).collect::<Vec<_>>());
    }
}

/// GPUI's `round_to_device_pixel`, which `paint_quad` applies to each edge.
fn device_snap(v: f32) -> f32 {
    (v.abs() - 0.5).ceil().copysign(v)
}

/// #8: `PaneSurface` paints the pane edge at its fractional position, so the
/// socket dot keeps fractional bounds too (`socket_dot`). Pan by 1/32 point
/// at several zooms and display scales: the dot-to-edge gap stays put. The
/// old device-snapped dot moved by about one device pixel.
#[test]
fn socket_dots_keep_their_gap_to_the_pane_edge_under_subpixel_pan_and_zoom() {
    let pane = [40.25, 30.5, 320., 180.];
    let spread = |v: &[f32]| v.iter().copied().fold(f32::MIN, f32::max) - v.iter().copied().fold(f32::MAX, f32::min);
    for sf in [1., 1.25, 1.5, 2.] {
        for scale in [0.61, 1., 1.43] {
            // Input side, output side, input top; then the snapped input side.
            let mut gaps: [Vec<f32>; 4] = Default::default();
            for step in 0..96 {
                let origin = [step as f32 / 32., -0.7 * step as f32 / 32.];
                // The pane's unsnapped edges in device pixels, as `PaneSurface` paints them.
                let edge = |sheet: f32, axis: usize| (sheet - origin[axis]) * scale * sf;
                let (left, right, top) = (edge(pane[0], 0), edge(pane[0] + pane[2], 0), edge(pane[1], 1));
                let dot = |output: bool| {
                    let [x, y] = socket_anchor(pane, output);
                    let at = project(Vec2::new(x, y), origin, scale);
                    let b = disc_quad(point(px(0.), px(0.)), at, 4., rgb(0x80bdff)).bounds;
                    [b.left(), b.right(), b.top()].map(|v| f32::from(v) * sf)
                };
                let [_, input_right, input_top] = dot(false);
                let [output_left, _, _] = dot(true);
                gaps[0].push(left - input_right);
                gaps[1].push(output_left - right);
                gaps[2].push(input_top - top);
                gaps[3].push(left - device_snap(input_right));
            }
            let side = (6. * scale - 4.) * sf;
            let expected = [side, side, (pane[3] / 2. * scale - 4.) * sf];
            for (gap, want) in gaps.iter().zip(expected) {
                assert!(spread(gap) < 2e-3, "sf {sf} zoom {scale}: dot-to-edge gap moved {}", spread(gap));
                assert!((gap[0] - want).abs() < 2e-3, "sf {sf} zoom {scale}: gap {} != {want}", gap[0]);
            }
            assert!(spread(&gaps[3]) > 0.9, "sf {sf} zoom {scale}: snapping moved the dot {}", spread(&gaps[3]));
        }
    }
}
