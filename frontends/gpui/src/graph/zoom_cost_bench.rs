//! CPU cost of one `TransitionSnapshot::zoomed` call: the per-frame copy a
//! Push/Pull or Fly Away transition makes of a tab's graph. Ratio 1 is the
//! plain clone path; 0.85 projects every wire point.
//!
//! Run: `cargo test --release -p graffitty-gpui --bin graffitty-gpui graph::diagram::zoom_cost_bench -- --ignored --nocapture`
//!
//! The fixture follows `marker_bench`'s layout (its builder is private there):
//! production `route` with reroute handles and stems for every third wire,
//! automatic routes packed as GPU strokes for the rest, a bundle ribbon on every
//! seventh, queue markers on every other wire, and two sockets per pane.

// Not `super::*`: that brings in `gpui::test`.
use super::{Pattern, Pos, Rgba, TransitionSnapshot, Vec2, Wire, WirePaint, point, rgb, route, vec2, wire_lanes};
use graffitty_client_core::graph_flow::Waiting;
use graffitty_scene_core::wire_gpu::{self, Stroke};
use std::collections::BTreeSet;
use std::hint::black_box;
use std::rc::Rc;
use std::time::Instant;

const WIRE_COUNTS: [usize; 3] = [25, 100, 300];
const RATIOS: [f32; 2] = [1., 0.85];
const CENTER: [f32; 2] = [640., 400.];
const WARMUP: usize = 200;
const SAMPLES: usize = 41;
/// Calls timed together per sample, so one sample is well above timer resolution.
const BATCH: usize = 16;

fn wire(key: String, points: Vec<Pos>, hops: Vec<usize>, paint: WirePaint, span: [f32; 2], color: Rgba) -> Wire {
    let stem = key.is_empty();
    Wire {
        key, revision: (!stem).then_some(1), points, color, source: color, pattern: Pattern::Solid,
        width: 1.5, unit: 1., arrow: (!stem).then_some(1.), hops, bundle: None, paint,
        dim_offscreen: stem, reveal_span: span,
    }
}

/// `count` routed wires between panes on an 8-column grid, as a captured snapshot.
fn snapshot(count: usize) -> TransitionSnapshot {
    const COLS: usize = 8;
    let nodes = (count / 3).max(COLS * 2).div_ceil(COLS) * COLS;
    let pane = |n: usize| (40. + (n % COLS) as f32 * 320., 40. + (n / COLS) as f32 * 220.);
    let sock = |n: usize, out: bool, slot: usize| {
        let (x, y) = pane(n);
        point(if out { x + 220. } else { x }, y + 28. + (slot % 4) as f32 * 24.)
    };
    let color = rgb(0x89ddbd);
    let (mut strokes, mut wires, mut stems, mut waiting) = (Vec::<Stroke>::new(), Vec::new(), Vec::new(), Vec::new());
    for i in 0..count {
        let (src, dst) = (i % nodes, (i * 7 + 3 + i / nodes) % nodes);
        let dst = if dst == src { (dst + 1) % nodes } else { dst };
        let (a, b) = (sock(src, true, i), sock(dst, false, i / 3));
        let bottom = pane(src).1.max(pane(dst).1) + 140.;
        let key = format!("t{src}/o{}>t{dst}/i{}#{i}", i % 4, (i / 3) % 2);
        if i % 3 == 0 {
            let (hx, hy) = pane(src);
            let (points, hops) = route(a, &[point(hx + 270., hy + 70.)], &[Vec2::X], b, bottom, wire_lanes::Lanes::default());
            for (h, &start) in hops.iter().enumerate() {
                let end = hops.get(h + 1).copied().unwrap_or(points.len() - 1);
                stems.push(wire(String::new(), points[start..=end].to_vec(), vec![0], WirePaint::Line, [0., 1.], color));
            }
            wires.push(wire(key.clone(), points, hops, WirePaint::ArrowOnly, [0., 1.], color));
        } else {
            let (points, hops) = route(a, &[], &[], b, bottom, wire_lanes::Lanes::default());
            let path: Vec<Vec2> = points.iter().map(|&p| vec2(p)).collect();
            strokes.extend(wire_gpu::pack(&path, None, [color.r, color.g, color.b, 1.], 1.5, 0));
            let paint = if i % 7 == 1 {
                WirePaint::Bundle { styles: vec![(color, Pattern::Solid), (rgb(0x80bdff), Pattern::Dashed)], unit: 1., sheet: None }
            } else {
                WirePaint::Line
            };
            let mut routed = wire(key.clone(), points, hops, paint, [0., 1.], color);
            routed.bundle = (i % 7 == 1).then(String::new);
            wires.push(routed);
        }
        if i % 2 == 0 {
            waiting.push(Waiting { edge: key, edge_revision: 1, received: i % 4 == 0, failed: false, ids: BTreeSet::from([format!("q-{i}")]) });
        }
    }
    wires.splice(0..0, stems);
    let sockets = (0..nodes).flat_map(|n| [(sock(n, true, 0), color), (sock(n, false, 0), rgb(0x80bdff))]).collect();
    let mut snap = TransitionSnapshot {
        strokes: Rc::from(strokes), stroke_origin: [0., 0.], stroke_zoom: 1., ownership_scale: 1.,
        wires: Rc::new(wires), sockets, socket_radius: 4., ..Default::default()
    };
    snap.refresh_waiting(&waiting, 0.);
    snap
}

/// Median microseconds per `zoomed` call, and the fastest sample.
fn time_zoomed(snap: &TransitionSnapshot, ratio: f32) -> (f64, f64) {
    for _ in 0..WARMUP {
        black_box(snap.zoomed(black_box(CENTER), black_box(ratio)));
    }
    let mut samples: Vec<f64> = (0..SAMPLES)
        .map(|_| {
            let started = Instant::now();
            for _ in 0..BATCH {
                // The result drops inside the sample, as each transition frame's copy does.
                black_box(black_box(snap).zoomed(black_box(CENTER), black_box(ratio)));
            }
            started.elapsed().as_secs_f64() * 1e6 / BATCH as f64
        })
        .collect();
    samples.sort_by(f64::total_cmp);
    (samples[SAMPLES / 2], samples[0])
}

#[test]
#[ignore = "manual release CPU baseline for TransitionSnapshot::zoomed"]
fn transition_snapshot_zoomed_cost() {
    let mut rows = Vec::new();
    for count in WIRE_COUNTS {
        let snap = snapshot(count);
        let keyed = snap.wires.iter().filter(|w| !w.key.is_empty()).count();
        let points: usize = snap.wires.iter().map(|w| w.points.len()).sum();
        assert_eq!(keyed, count);
        assert!(points >= snap.wires.len() * 2, "every wire has a routed path");
        assert_eq!(snap.indicators.len(), count.div_ceil(2));
        for ratio in RATIOS {
            // The copy is complete and placed around CENTER.
            let zoomed = snap.zoomed(CENTER, ratio);
            assert_eq!(zoomed.wires.len(), snap.wires.len());
            let (p, q) = (snap.wires[0].points[0], zoomed.wires[0].points[0]);
            let want = point(CENTER[0] + (p.x - CENTER[0]) * ratio, CENTER[1] + (p.y - CENTER[1]) * ratio);
            assert!((q.x - want.x).abs() < 1e-3 && (q.y - want.y).abs() < 1e-3, "{q:?} vs {want:?}");
            let (median, best) = time_zoomed(&snap, ratio);
            rows.push((count, snap.wires.len(), points, snap.strokes.len(), ratio, median, best));
        }
    }
    eprintln!("\nrouted | wires+stems | points | strokes | ratio | median us | best us");
    for (count, wires, points, strokes, ratio, median, best) in &rows {
        eprintln!("{count:>6} | {wires:>11} | {points:>6} | {strokes:>7} | {ratio:>5.2} | {median:>9.2} | {best:>7.2}");
    }
}
