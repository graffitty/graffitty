//! Black-box zoom-stability fixture for `graph_geometry::arrival_marker_at_scale`.
use glam::Vec2;
use graffitty_scene_core::graph_geometry::{
    arrival_marker_at_scale, automatic_route, distance_to_segment, return_route,
};
use graffitty_scene_core::return_lanes::Lanes;

const KEYS: [&str; 4] = ["a", "b", "c", "d"];
const CLEARANCES: [f32; 4] = [40., 58., 76., 94.];
const TARGET: Vec2 = Vec2::new(100., 50.);
const SOURCE: Vec2 = Vec2::new(600., 50.);

fn feedback_routes() -> [Vec<Vec2>; 4] {
    CLEARANCES.map(|up| return_route(SOURCE, TARGET, 300. + up, 40., up, 0.).points)
}

fn polyline_distance(point: Vec2, path: &[Vec2]) -> f32 {
    path.windows(2).map(|s| distance_to_segment(point, s[0], s[1])).fold(f32::INFINITY, f32::min)
}

fn solve_all(routes: &[Vec<Vec2>; 4], extra: &[(&str, &[Vec2])], order: [usize; 4], scale: f32) -> [Vec2; 4] {
    let mut wires: Vec<(&str, &[Vec2])> = order.into_iter().map(|i| (KEYS[i], routes[i].as_slice())).collect();
    wires.extend_from_slice(extra);
    std::array::from_fn(|i| arrival_marker_at_scale(KEYS[i], &routes[i], wires.iter().copied(), |p: &Vec2| *p, scale))
}

fn assert_on_distinct_vertical_runs(marks: &[Vec2; 4], routes: &[Vec<Vec2>; 4], scale: f32, tol_x: f32) {
    for (i, (&mark, &up)) in marks.iter().zip(&CLEARANCES).enumerate() {
        let (lane_x, bend_y, bottom_y) = (TARGET.x - up, TARGET.y + up.max(56.), 300. + up - 16.);
        assert!((mark.x - lane_x).abs() <= tol_x, "lane {i} at {scale}x left vertical x={lane_x}: {mark:?}");
        assert!((bend_y - 0.5..=bottom_y + 0.5).contains(&mark.y), "lane {i} at {scale}x left vertical span {bend_y}..={bottom_y}: {mark:?}");
        for j in (0..4).filter(|&j| j != i) {
            assert!(polyline_distance(mark, &routes[j]) >= 15.5, "lane {i} at {scale}x overlapped wire {j}: {mark:?}");
            assert!(mark.distance(marks[j]) >= 15.5, "lanes {i}/{j} collided at {scale}x: {marks:?}");
        }
    }
}

#[test]
fn four_feedback_lanes_stay_on_distinct_vertical_runs_across_zoom_sweep_and_reverse() {
    let routes = feedback_routes();
    let zooms = [0.45_f32, 0.5, 0.75, 1.0, 1.5, 2.2, 3.2, 4.6, 5.3, 6.0];
    let forward: Vec<_> = zooms.iter().map(|&z| solve_all(&routes, &[], [0, 1, 2, 3], z)).collect();
    let mut reverse: Vec<_> = zooms.iter().rev().map(|&z| solve_all(&routes, &[], [0, 1, 2, 3], z)).collect();
    reverse.reverse();
    assert_eq!(forward, reverse, "forward and reverse zoom sweeps must match");
    for (&scale, marks) in zooms.iter().zip(&forward) {
        assert_on_distinct_vertical_runs(marks, &routes, scale, 0.05);
    }
    for pair in forward.windows(2) {
        for i in 0..4 {
            assert!((pair[1][i].y - pair[0][i].y).abs() <= 40., "lane {i} jumped: {:?} -> {:?}", pair[0][i], pair[1][i]);
        }
    }
}

#[test]
fn near_coincident_crossing_unordered_inputs_and_subpixel_jitter_stay_stable() {
    let routes = feedback_routes();
    // Near-coincident crossing across lane 0's anchor must clear the crossing while staying on its vertical run.
    for scale in [0.45_f32, 1.0, 4.6, 6.0] {
        let base = solve_all(&routes, &[], [0, 1, 2, 3], scale);
        let cross_y = base[0].y + 0.25;
        let crossing = [Vec2::new(0., cross_y), Vec2::new(120., cross_y)];
        let extra = [("cross", crossing.as_slice())];
        let canonical = solve_all(&routes, &extra, [0, 1, 2, 3], scale);
        assert_on_distinct_vertical_runs(&canonical, &routes, scale, 0.05);
        assert!(distance_to_segment(canonical[0], crossing[0], crossing[1]) * scale.max(1.) >= 15.5, "lane 0 at {scale}x hit crossing y={cross_y}: {:?}", canonical[0]);
        for order in [[3, 2, 1, 0], [2, 0, 3, 1]] {
            assert_eq!(solve_all(&routes, &extra, order, scale), canonical, "order {order:?} changed anchor at {scale}x");
        }
    }
    // Subpixel perturbation keeps anchors stable on their vertical runs and off shared overlap.
    let jittered: [Vec<Vec2>; 4] = std::array::from_fn(|i| {
        let last = routes[i].len() - 1;
        routes[i].iter().enumerate().map(|(k, &p)| {
            let s = if (i + k) % 2 == 0 { 1. } else { -1. };
            p + Vec2::new(s * 0.004, -s * if k == last { 0.02 } else { 0.06 })
        }).collect()
    });
    for scale in [1.0_f32, 4.6] {
        let base = solve_all(&routes, &[], [0, 1, 2, 3], scale);
        let moved = solve_all(&jittered, &[], [0, 1, 2, 3], scale);
        assert_on_distinct_vertical_runs(&moved, &jittered, scale, 0.25);
        for i in 0..4 {
            assert!(moved[i].distance(base[i]) < 2.0, "subpixel jitter moved lane {i} at {scale}x: {:?} vs {:?}", base[i], moved[i]);
        }
    }
}

fn zoom_sweep() -> Vec<f32> {
    let mut scales = Vec::new();
    let mut s = 0.40_f32;
    while s < 6.0 {
        scales.push(s);
        s *= 1.05;
    }
    scales.push(6.0);
    scales
}

fn assert_projected_continuity(label: &str, scales: &[f32], marks: &[Vec2]) {
    for i in 1..scales.len() {
        let projected_step = marks[i].distance(marks[i - 1]) * scales[i - 1].min(scales[i]);
        assert!(
            projected_step <= 8.0,
            "{label} jumped {projected_step:.2}px between {:.3}x and {:.3}x: {:?} -> {:?}",
            scales[i - 1],
            scales[i],
            marks[i - 1],
            marks[i]
        );
    }
}

#[test]
fn forward_crossing_stays_clear_and_continuous_across_zoom() {
    let fwd = automatic_route(Vec2::new(100., 200.), Vec2::new(400., 200.), 300., Lanes::default()).points;
    let cross = [Vec2::new(365., 100.), Vec2::new(365., 300.)];
    let wires = [("fwd", fwd.as_slice()), ("cross", cross.as_slice())];
    let scales = zoom_sweep();
    let solve = |scale| arrival_marker_at_scale("fwd", &fwd, wires, |p: &Vec2| *p, scale);

    let forward: Vec<Vec2> = scales.iter().map(|&s| solve(s)).collect();
    let mut reverse: Vec<Vec2> = scales.iter().rev().map(|&s| solve(s)).collect();
    reverse.reverse();
    assert_eq!(forward, reverse, "forward and reverse zoom sweeps must match");

    for (&scale, &mark) in scales.iter().zip(&forward) {
        assert!(polyline_distance(mark, &fwd) <= 0.5, "fwd marker left path at {scale:.3}x: {mark:?}");
        assert!(
            distance_to_segment(mark, cross[0], cross[1]) * scale >= 15.5,
            "fwd marker overlapped crossing at {scale:.3}x: {mark:?}"
        );
    }
    assert_projected_continuity("forward crossing", &scales, &forward);
}

#[test]
fn rising_return_crossing_stays_clear_and_continuous_across_zoom() {
    let ret = return_route(SOURCE, TARGET, 340., 40., 40., 0.).points;
    let hcross = [Vec2::new(0., 138.), Vec2::new(200., 138.)];
    let wires = [("ret", ret.as_slice()), ("hcross", hcross.as_slice())];
    let scales = zoom_sweep();
    let solve = |scale| arrival_marker_at_scale("ret", &ret, wires, |p: &Vec2| *p, scale);

    let forward: Vec<Vec2> = scales.iter().map(|&s| solve(s)).collect();
    let mut reverse: Vec<Vec2> = scales.iter().rev().map(|&s| solve(s)).collect();
    reverse.reverse();
    assert_eq!(forward, reverse, "forward and reverse zoom sweeps must match");

    let (lane_x, bend_y, bottom_y) = (TARGET.x - 40., TARGET.y + 56., 340. - 16.);
    for (&scale, &mark) in scales.iter().zip(&forward) {
        assert!((mark.x - lane_x).abs() <= 0.5, "rising marker left vertical x={lane_x} at {scale:.3}x: {mark:?}");
        assert!(
            (bend_y - 0.5..=bottom_y + 0.5).contains(&mark.y),
            "rising marker left vertical span {bend_y}..={bottom_y} at {scale:.3}x: {mark:?}"
        );
        assert!(
            distance_to_segment(mark, hcross[0], hcross[1]) * scale >= 15.5,
            "rising marker overlapped crossing at {scale:.3}x: {mark:?}"
        );
    }
    assert_projected_continuity("rising crossing", &scales, &forward);
}

#[test]
fn near_shared_forward_trunk_separates_without_cliff_or_overlap() {
    let dst = Vec2::new(400., 200.);
    let wa = automatic_route(Vec2::new(100., 200.), dst, 300., Lanes::default()).points;
    let scales = zoom_sweep();

    let solve_pair = |wb: &[Vec2], scale: f32| -> (Vec2, Vec2) {
        let ab = [("a", wa.as_slice()), ("b", wb)];
        let ma = arrival_marker_at_scale("a", &wa, ab, |p: &Vec2| *p, scale);
        let mb = arrival_marker_at_scale("b", wb, ab, |p: &Vec2| *p, scale);
        (ma, mb)
    };

    for &dy in &[0.0_f32, 0.025, 1.0, 10.0] {
        let wb = automatic_route(Vec2::new(100., 200. + dy), dst, 300., Lanes::default()).points;
        let mut marks_a = Vec::with_capacity(scales.len());
        let mut marks_b = Vec::with_capacity(scales.len());
        for &scale in &scales {
            let (ma, mb) = solve_pair(&wb, scale);
            assert!(polyline_distance(ma, &wa) <= 0.5, "dy={dy} a left path at {scale:.3}x: {ma:?}");
            assert!(polyline_distance(mb, &wb) <= 0.5, "dy={dy} b left path at {scale:.3}x: {mb:?}");
            assert!(
                ma.distance(mb) * scale >= 15.5,
                "dy={dy} markers overlapped at {scale:.3}x: {ma:?} vs {mb:?}"
            );
            marks_a.push(ma);
            marks_b.push(mb);
        }
        assert_projected_continuity(&format!("near trunk dy={dy} a"), &scales, &marks_a);
        assert_projected_continuity(&format!("near trunk dy={dy} b"), &scales, &marks_b);

        for scale in [0.45_f32, 1.0, 4.6] {
            let (ma, mb) = solve_pair(&wb, scale);
            let ba = [("b", wb.as_slice()), ("a", wa.as_slice())];
            assert_eq!(arrival_marker_at_scale("a", &wa, ba, |p: &Vec2| *p, scale), ma, "order changed a at dy={dy} {scale}x");
            assert_eq!(arrival_marker_at_scale("b", &wb, ba, |p: &Vec2| *p, scale), mb, "order changed b at dy={dy} {scale}x");
        }
    }

    // Tiny perturbation across the near-coincident boundary must not cause a cliff jump.
    let wb_zero = wa.clone();
    let wb_tiny = automatic_route(Vec2::new(100., 200.025), dst, 300., Lanes::default()).points;
    for scale in [0.45_f32, 1.0, 4.6] {
        let (a0, b0) = solve_pair(&wb_zero, scale);
        let (a1, b1) = solve_pair(&wb_tiny, scale);
        assert!(a1.distance(a0) * scale.min(1.) <= 4.0, "cliff jump on a at {scale}x: {a0:?} -> {a1:?}");
        assert!(b1.distance(b0) * scale.min(1.) <= 4.0, "cliff jump on b at {scale}x: {b0:?} -> {b1:?}");
    }
}
