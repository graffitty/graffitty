//! Scaling regression baseline for GPUI graph marker refresh (`refresh_waiting`)
//! and partial-path zoom animation (`zoomed` + `reveal::strokes` + `indicators_on`),
//! plus the live `MarkerPlans` path: first solve, blink frames, and zoom steps.
//!
//! Run: `cargo test --release -p graffitty-gpui --bin graffitty-gpui graph::diagram::marker_bench -- --ignored --nocapture`

// Not `super::*`: that brings in `gpui::test`.
use super::{
    MarkerPlans, Pattern, Pos, Rgba, TransitionSnapshot, Vec2, Wire, WirePaint, geo, place_marker,
    point, queue_marker, reveal, rgb, route, vec2, wire_lanes,
};
use graffitty_client_core::graph_flow::Waiting;
use graffitty_scene_core::wire_gpu::{self, Stroke};
use std::collections::BTreeSet;
use std::hint::black_box;
use std::rc::Rc;
use std::time::Instant;

const WIRE_COUNTS: [usize; 3] = [10, 100, 300];
const ANIM_FRAMES: usize = 60;

fn make_wire(key: String, points: Vec<Pos>, hops: Vec<usize>, paint: WirePaint, reveal_span: [f32; 2], color: Rgba) -> Wire {
    let stem = key.is_empty();
    Wire {
        key, revision: (!stem).then_some(1), points, color, source: color,
        pattern: Pattern::Solid, width: 1.5, unit: 1., arrow: (!stem).then_some(1.),
        hops, bundle: None, paint, dim_offscreen: stem, reveal_span,
    }
}

fn build_fixture(wire_count: usize) -> (TransitionSnapshot, Vec<Waiting>, usize, usize) {
    let cols = if wire_count <= 20 { 4 } else { 8 };
    let rows = (wire_count / 3).max(cols * 2).div_ceil(cols);
    let nodes = rows * cols;
    let pane = |n: usize| (40. + (n % cols) as f32 * 320., 40. + (n / cols) as f32 * 220.);
    let sock = |n: usize, out: bool, slot: usize| {
        let (x, y) = pane(n);
        point(if out { x + 220. } else { x }, y + 28. + (slot % 4) as f32 * 24.)
    };

    let color = rgb(0x89ddbd);
    let (mut strokes, mut wires, mut stems) = (Vec::<Stroke>::new(), Vec::with_capacity(wire_count * 2), Vec::new());
    let (mut seen_stems, mut waiting) = (BTreeSet::<(usize, usize)>::new(), Vec::with_capacity(wire_count / 2));
    let (mut outgoing, mut reroutes) = (0usize, 0usize);

    for i in 0..wire_count {
        let kind = i % 5;
        let (src, dst) = match kind {
            4 => {
                let (sc, sr) = (1 + i % (cols - 1), (i / (cols - 1)) % rows);
                (sr * cols + sc, ((sr + i / 10) % rows) * cols + ((i / 5) % sc))
            }
            2 | 3 => {
                let (sc, sr) = (i % (cols - 1), (i / (cols - 1)) % rows);
                (sr * cols + sc, ((sr + i / 10) % rows) * cols + sc + 1 + (i / 5) % (cols - 1 - sc))
            }
            _ => {
                let src = ((i / cols) % rows) * cols + (i % cols);
                let mut dst = ((i / cols + i / 7) % rows) * cols + ((i + 1 + i % 3) % cols);
                if dst == src { dst = (dst + 1) % nodes; }
                (src, dst)
            }
        };

        let (a, b) = (sock(src, true, i % 4), sock(dst, false, (i / 3) % 2));
        let bottom = (pane(src).1 + 140.).max(pane(dst).1 + 140.);
        let key = format!("t{src}/o{}>t{dst}/i{}#{i}", i % 4, (i / 3) % 2);

        if kind < 2 {
            reroutes += 1;
            let (hx, hy) = pane((src / 2) * 2);
            let mut handles = vec![point(hx + 270., hy + 70.)];
            let mut dirs = vec![Vec2::X];
            if kind == 1 {
                let (bx, by) = pane((dst / 2) * 2);
                handles.push(point(bx + 270., by + 118.));
                dirs.push(Vec2::X);
            }
            let (points, hops) = route(a, &handles, &dirs, b, bottom, wire_lanes::Lanes::default());
            let lengths = geo::distances_mapped(&points, |p| vec2(*p));
            let total = lengths.last().copied().unwrap_or(0.).max(1e-3);
            for (h, &start) in hops.iter().enumerate() {
                let end = hops.get(h + 1).copied().unwrap_or(points.len() - 1);
                if seen_stems.insert((src / 2 * 4 + h, dst / 2 * 4 + h)) {
                    stems.push(make_wire(
                        String::new(), points[start..=end].to_vec(), vec![0],
                        WirePaint::Line, [lengths[start] / total, lengths[end] / total], color,
                    ));
                }
            }
            wires.push(make_wire(key.clone(), points, hops, WirePaint::ArrowOnly, [0., 1.], color));
        } else {
            let auto = geo::automatic_route(vec2(a), vec2(b), bottom, wire_lanes::Lanes::default());
            let cubic = (auto.first == auto.last).then_some(auto.first);
            strokes.extend(wire_gpu::pack(&auto.points, cubic, [color.r, color.g, color.b, 1.], 1.5, 0));
            let pts = auto.points.into_iter().map(|v| point(v.x, v.y)).collect();
            wires.push(make_wire(key.clone(), pts, vec![0], WirePaint::Line, [0., 1.], color));
        }

        if i % 2 == 0 {
            let received = (i / 2) % 2 == 0;
            if !received { outgoing += 1; }
            waiting.push(Waiting {
                edge: key, edge_revision: 1, received, failed: false,
                ids: BTreeSet::from([format!("q-{i}")]),
            });
        }
    }

    wires.splice(0..0, stems);
    let sockets = (0..nodes)
        .flat_map(|n| [(sock(n, true, 0), color), (sock(n, false, 0), rgb(0x80bdff))])
        .collect();
    let mut snap = TransitionSnapshot {
        strokes: Rc::from(strokes), stroke_origin: [0., 0.], stroke_zoom: 1.,
        wires: Rc::new(wires), sockets, socket_radius: 4., ..Default::default()
    };
    snap.refresh_waiting(&waiting, 0.);
    (snap, waiting, outgoing, reroutes)
}

#[test]
#[ignore = "manual scaling baseline for GPUI graph refresh_waiting and zoomed partial-path reveal"]
fn graph_marker_scaling_baseline() {
    let mut rows = Vec::with_capacity(WIRE_COUNTS.len());
    for wire_count in WIRE_COUNTS {
        let (mut snap, waiting, outgoing, reroutes) = build_fixture(wire_count);
        assert_eq!(waiting.len(), wire_count / 2);
        assert!(reroutes > 0);
        assert_eq!(snap.indicators.len(), waiting.len());
        assert_eq!(snap.visible_indicator_count(0.0), 0);
        assert_eq!(snap.visible_indicator_count(0.25), outgoing);
        assert_eq!(snap.visible_indicator_count(1.0), waiting.len());

        let refresh_iters = match wire_count { 0..=20 => 80, 21..=150 => 20, _ => 8 };
        let t0 = Instant::now();
        for step in 0..refresh_iters {
            snap.refresh_waiting(black_box(&waiting), black_box((step as f32 + 1.) * 0.016));
            black_box(snap.indicators.len());
        }
        let refresh_us = t0.elapsed().as_secs_f64() * 1e6 / refresh_iters as f64;
        assert_eq!(snap.indicators.len(), waiting.len());

        let anim_passes = match wire_count { 0..=20 => 10, 21..=150 => 4, _ => 2 };
        let mut prepared: Vec<Stroke> = Vec::with_capacity(snap.strokes.len());
        let mut visible_sum = 0usize;
        let t1 = Instant::now();
        for _ in 0..anim_passes {
            for f in 0..ANIM_FRAMES {
                let connected = f as f32 / (ANIM_FRAMES - 1) as f32;
                let z = snap.zoomed(black_box([640., 400.]), black_box(0.55 + 0.45 * connected));
                reveal::strokes(black_box(z.strokes.as_ref()), black_box(connected), &mut prepared);
                visible_sum += z.indicators_on(black_box(connected)).count();
                black_box(prepared.len());
            }
        }
        let zoomed_us = t1.elapsed().as_secs_f64() * 1e6 / (anim_passes * ANIM_FRAMES) as f64;
        assert!(black_box(visible_sum) > 0);
        rows.push((wire_count, waiting.len(), reroutes, refresh_us, zoomed_us));
    }

    eprintln!("\nwires | queued | reroutes | refresh_waiting us | zoomed+reveal us/frame");
    for (w, q, rr, r_us, z_us) in &rows {
        eprintln!("{w:>5} | {q:>6} | {rr:>8} | {r_us:>18.1} | {z_us:>22.1}");
    }
    if let [r10, r100, r300] = rows.as_slice() {
        eprintln!(
            "scaling 100/10 | 300/100 | 300/10 -> refresh: {:.2}x | {:.2}x | {:.2}x ; zoomed+reveal: {:.2}x | {:.2}x | {:.2}x",
            r100.3 / r10.3.max(1e-9), r300.3 / r100.3.max(1e-9), r300.3 / r10.3.max(1e-9),
            r100.4 / r10.4.max(1e-9), r300.4 / r100.4.max(1e-9), r300.4 / r10.4.max(1e-9),
        );
    }
}

/// The fixture's wires are routed at 1x from origin 0, so their points are the
/// sheet routes the live diagram keeps: one per keyed wire, in wire order.
fn sheet_routes(wires: &[Wire]) -> Vec<Rc<[Vec2]>> {
    wires.iter().filter(|w| !w.key.is_empty()).map(|w| w.points.iter().map(|&p| vec2(p)).collect()).collect()
}

fn project_wires(wires: &[Wire], origin: [f32; 2], scale: f32) -> Vec<Wire> {
    wires.iter().map(|w| {
        let mut wire = w.clone();
        wire.points = w.points.iter().map(|p| point((p.x - origin[0]) * scale, (p.y - origin[1]) * scale)).collect();
        wire
    }).collect()
}

/// One live frame's marker work in `build_diagram`: sync, cover check, place.
fn place_all(plans: &mut MarkerPlans, wires: &[Wire], sheet: &[Rc<[Vec2]>], waiting: &[Waiting], origin: [f32; 2], scale: f32, out: &mut Vec<Pos>) {
    plans.sync(wires, sheet);
    let covered = plans.covers(wires);
    out.clear();
    for (w, _, wire) in super::waiting_wires(wires, waiting) {
        out.push(place_marker(plans, covered, wires, wire, w.received, origin, scale).0);
    }
}

#[test]
#[ignore = "manual scaling baseline for the live MarkerPlans path"]
fn graph_marker_plan_path() {
    const ORIGIN: [f32; 2] = [-120., 60.];
    let zooms: Vec<f32> = (0..=21).map(|k| 0.4 + 0.2 * k as f32).collect(); // 0.4..=4.6
    let mut rows = Vec::with_capacity(WIRE_COUNTS.len());
    for wire_count in WIRE_COUNTS {
        let (snap, waiting, outgoing, _) = build_fixture(wire_count);
        let received = waiting.len() - outgoing;
        let sheet = sheet_routes(&snap.wires);
        let paths: Vec<(&str, &[Vec2])> = snap.wires.iter().filter(|w| !w.key.is_empty())
            .zip(&sheet).map(|(w, r)| (w.key.as_str(), &r[..])).collect();
        let frames: Vec<Vec<Wire>> = zooms.iter().map(|&z| project_wires(&snap.wires, ORIGIN, z)).collect();
        let base = project_wires(&snap.wires, ORIGIN, 1.);
        let mut out = Vec::with_capacity(waiting.len());

        // First solve: fresh plans, every received marker scans the wires once.
        let first_iters = match wire_count { 0..=20 => 20, 21..=150 => 5, _ => 2 };
        let t0 = Instant::now();
        for _ in 0..first_iters {
            let mut fresh = MarkerPlans::default();
            place_all(&mut fresh, &base, &sheet, black_box(&waiting), ORIGIN, 1., &mut out);
            black_box(out.len());
        }
        let first_us = t0.elapsed().as_secs_f64() * 1e6 / first_iters as f64;

        let mut plans = MarkerPlans::default();
        place_all(&mut plans, &base, &sheet, &waiting, ORIGIN, 1., &mut out);
        assert_eq!(out.len(), waiting.len());
        assert_eq!(plans.plans.len(), received, "one plan per received marker");

        // Blink frames: same routes and projection.
        let blink_iters = match wire_count { 0..=20 => 2000, 21..=150 => 300, _ => 100 };
        let t1 = Instant::now();
        for _ in 0..blink_iters {
            place_all(&mut plans, &base, &sheet, black_box(&waiting), ORIGIN, 1., &mut out);
            black_box(out.len());
        }
        let blink_us = t1.elapsed().as_secs_f64() * 1e6 / blink_iters as f64;

        // Zoom steps 0.4..=4.6 on the existing plans.
        let zoom_passes = match wire_count { 0..=20 => 20, 21..=150 => 5, _ => 3 };
        let t2 = Instant::now();
        for _ in 0..zoom_passes {
            for (wires, &z) in frames.iter().zip(&zooms) {
                place_all(&mut plans, wires, &sheet, black_box(&waiting), ORIGIN, z, &mut out);
                black_box(out.len());
            }
        }
        let zoom_us = t2.elapsed().as_secs_f64() * 1e6 / (zoom_passes * zooms.len()) as f64;
        assert_eq!(plans.plans.len(), received, "blink and zoom frames reuse the plans");

        // Every step lands where the direct solvers put it.
        let mut worst = 0f32;
        for (wires, &z) in frames.iter().zip(&zooms) {
            place_all(&mut plans, wires, &sheet, &waiting, ORIGIN, z, &mut out);
            let mut placed = out.iter();
            for w in &waiting {
                let Some(wire) = wires.iter().find(|x| x.key == w.edge) else { continue };
                let at = *placed.next().unwrap();
                let expected = if w.received {
                    let route = &sheet[paths.iter().position(|(key, _)| *key == w.edge).unwrap()];
                    let mark = geo::arrival_marker_at_scale(&w.edge, route, paths.iter().copied(), |p| *p, z);
                    point((mark.x - ORIGIN[0]) * z, (mark.y - ORIGIN[1]) * z)
                } else {
                    queue_marker(wires, wire, false, z).0
                };
                worst = worst.max((at.x - expected.x).hypot(at.y - expected.y));
            }
        }
        assert!(worst < 0.05, "{wire_count} wires: a plan marker strayed {worst} px from the direct solve");
        rows.push((wire_count, received, first_us, blink_us, zoom_us, worst));
    }

    eprintln!("\nwires | received | first solve us | blink us/frame | zoom us/step | max px off");
    for (w, r, first, blink, zoom, worst) in &rows {
        eprintln!("{w:>5} | {r:>8} | {first:>14.1} | {blink:>14.1} | {zoom:>12.1} | {worst:>10.4}");
    }
}
