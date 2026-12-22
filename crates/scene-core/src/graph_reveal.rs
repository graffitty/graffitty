//! Session transitions draw each graph wire from its output toward its input
//! and retract it toward the output (Godot's `GraphStroke` `connected`).
//!
//! `connected` is the drawn share of every wire, `0..=1`. Markers keep the
//! share of the wire where they sit and show only once that much is drawn
//! (Godot's `GraphWireLayer.marker_fraction`).
use crate::wire_gpu::Stroke;
use glam::Vec2;

/// A wire's arrow sits halfway along it.
pub const ARROW: f32 = 0.5;
/// Receipt ticks and messages the receiver holds sit at the input.
pub const INPUT: f32 = 1.;

/// Where a queue indicator sits: at the input once received, otherwise
/// 12 units (at most a fifth of the wire) from the output.
pub fn queue(received: bool, length: f32) -> f32 {
    if received {
        INPUT
    } else {
        (12. / length.max(0.001)).min(0.2)
    }
}

/// Where a message pulse's marker sits: a receipt tick at the input,
/// otherwise its head `distance` along a wire `total` long.
pub fn pulse(receipt: bool, distance: f32, total: f32) -> f32 {
    if receipt {
        INPUT
    } else {
        along(distance, total)
    }
}

/// The share of a wire `distance` from its output.
pub fn along(distance: f32, total: f32) -> f32 {
    (distance / total.max(0.001)).clamp(0., 1.)
}

/// Whether a marker at `fraction` sits on the drawn part.
pub fn shows(fraction: f32, connected: f32) -> bool {
    fraction <= connected
}

/// The drawn share (`0..=1`) of a sub-segment occupying `[start, end]` of a
/// multi-hop wire when the wire as a whole is `connected` drawn from its output.
pub fn span(start: f32, end: f32, connected: f32) -> f32 {
    if connected >= end {
        1.
    } else if connected <= start || end <= start {
        0.
    } else {
        ((connected - start) / (end - start)).clamp(0., 1.)
    }
}

/// The drawn share (`0..=1`) of arriving session wires:
/// - `scatter_arrival = true` (`FlyAwayAndIn`): grows `0 -> 1` over the arrival's
///   last 30% in lockstep with `transition_fade::graph_alpha`.
/// - `scatter_arrival = false` (`FlyAway` depth zoom): grows `0 -> 1` in lockstep
///   with the arriving graph's `depth_opacity` fade (`0` before showing, `1` once landed).
pub fn arrival_connected(scatter_arrival: bool, arrive: f32, depth_opacity: f32) -> f32 {
    if scatter_arrival {
        crate::transition_fade::graph_alpha(crate::transition_fade::arrival_progress(arrive))
    } else {
        depth_opacity.clamp(0., 1.)
    }
}

/// The drawn part of `points`, from the first point.
pub fn trim(points: &[Vec2], connected: f32, out: &mut Vec<Vec2>) {
    out.clear();
    if connected >= 1. {
        out.extend_from_slice(points);
        return;
    }
    if connected <= 0. || points.len() < 2 {
        return;
    }
    let total: f32 = points.windows(2).map(|p| p[0].distance(p[1])).sum();
    let mut left = total * connected;
    out.push(points[0]);
    for pair in points.windows(2) {
        let length = pair[0].distance(pair[1]);
        if length >= left {
            if length > 0. {
                out.push(pair[0].lerp(pair[1], left / length));
            }
            return;
        }
        left -= length;
        out.push(pair[1]);
    }
}

/// The drawn part of packed wires. A wire's records are contiguous and its
/// first starts at phase 0 ([`crate::wire_gpu::pack`]), so cut records keep
/// their dash phase.
pub fn strokes(records: &[Stroke], connected: f32, out: &mut Vec<Stroke>) {
    out.clear();
    if connected >= 1. {
        out.extend_from_slice(records);
        return;
    }
    if connected <= 0. {
        return;
    }
    let mut start = 0;
    while start < records.len() {
        let end = records[start + 1..]
            .iter()
            .position(|r| r[3][2] == 0.)
            .map_or(records.len(), |i| start + 1 + i);
        let last = records[end - 1][3];
        let limit = connected * (last[2] + last[3].abs());
        for record in &records[start..end] {
            let reach = limit - record[3][2];
            if reach <= 0. {
                break;
            }
            out.push(if reach >= record[3][3].abs() {
                *record
            } else {
                cut(*record, reach)
            });
        }
        start = end;
    }
}

/// `record` up to `reach` units from its start.
fn cut(mut r: Stroke, reach: f32) -> Stroke {
    let length = r[3][3];
    if length < 0. {
        // A straight strip: shorten it and blend the miter normal to match.
        let f = reach / -length;
        let a = Vec2::new(r[0][0], r[0][1]);
        let end = a.lerp(Vec2::new(r[1][2], r[1][3]), f);
        let normal = Vec2::new(r[4][0], r[4][1]).lerp(Vec2::new(r[4][2], r[4][3]), f);
        r[1] = [end.x, end.y, end.x, end.y];
        r[4][2] = normal.x;
        r[4][3] = normal.y;
        r[3][3] = -reach;
        return r;
    }
    // A cubic: split it where its arc table reaches `reach`.
    let table = [0., r[4][0], r[4][1], r[4][2], r[4][3], length];
    let i = (1..6).find(|&i| table[i] >= reach).unwrap_or(5);
    let span = table[i] - table[i - 1];
    let s = (i - 1) as f32
        + if span > 0. {
            (reach - table[i - 1]) / span
        } else {
            1.
        };
    let t = s / 5.;
    let [a, b, c, d] = [
        Vec2::new(r[0][0], r[0][1]),
        Vec2::new(r[0][2], r[0][3]),
        Vec2::new(r[1][0], r[1][1]),
        Vec2::new(r[1][2], r[1][3]),
    ];
    let (ab, bc, cd) = (a.lerp(b, t), b.lerp(c, t), c.lerp(d, t));
    let (abc, bcd) = (ab.lerp(bc, t), bc.lerp(cd, t));
    let e = abc.lerp(bcd, t);
    r[0] = [a.x, a.y, ab.x, ab.y];
    r[1] = [abc.x, abc.y, e.x, e.y];
    let at = |s: f32| {
        let i = (s as usize).min(4);
        table[i] + (table[i + 1] - table[i]) * (s - i as f32)
    };
    r[4] = [1., 2., 3., 4.].map(|k| at(s * k / 5.));
    r[3][3] = reach;
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{graph_geometry, wire_gpu};

    fn line(points: &[Vec2]) -> Vec<Stroke> {
        wire_gpu::pack(points, None, [1.; 4], 1.5, 1)
    }

    #[test]
    fn fully_connected_and_disconnected_wires_are_whole_or_absent() {
        let records = line(&[Vec2::ZERO, Vec2::X * 10., Vec2::new(10., 10.)]);
        let mut out = vec![];
        strokes(&records, 1., &mut out);
        assert_eq!(out, records);
        strokes(&records, 0., &mut out);
        assert!(out.is_empty());
        let mut path = vec![];
        trim(&[Vec2::ZERO, Vec2::X], 0., &mut path);
        assert!(path.is_empty());
    }

    #[test]
    fn a_straight_route_draws_from_its_output_and_keeps_its_phase() {
        let records = line(&[Vec2::ZERO, Vec2::X * 10., Vec2::new(10., 10.)]);
        let mut out = vec![];
        strokes(&records, 0.5, &mut out);
        assert_eq!(out, records[..1], "the input half is not drawn yet");
        strokes(&records, 0.75, &mut out);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0], records[0]);
        let cut = out[1];
        assert_eq!(cut[0], records[1][0], "still starts at the bend");
        assert_eq!([cut[1][2], cut[1][3]], [10., 5.]);
        assert_eq!(cut[3], [1.5, 1., 10., -5.], "same width, pattern and phase");
        let normal = Vec2::new(cut[4][2], cut[4][3]);
        // Halfway from the bend's miter (-1, 1) to the end's (-1, 0), as the strip blends.
        assert!((normal - Vec2::new(-1., 0.5)).length() < 1e-5, "{normal}");
    }

    #[test]
    fn transition_batches_reveal_and_retract_every_strip_without_stale_tails() {
        let mut out = Vec::new();
        for count in [1000, 300, 100, 30] {
            let mut records = Vec::new();
            for i in 0..count {
                let start = Vec2::new(20., i as f32 * 2.);
                let length = if i % 2 == 0 { 300. } else { 400. };
                records.extend(line(&[start, start + Vec2::X * length]));
            }
            assert_eq!(records.len(), count);
            for fraction in [0., 0.5, 1., 0.5, 0.] {
                strokes(&records, fraction, &mut out);
                if fraction == 0. {
                    assert!(out.is_empty());
                    continue;
                }
                assert_eq!(out.len(), count);
                for (i, stroke) in out.iter().enumerate() {
                    let length = if i % 2 == 0 { 300. } else { 400. };
                    assert_eq!(stroke[0], records[i][0]);
                    assert_eq!(stroke[3][3], -length * fraction);
                    assert_eq!([stroke[1][2], stroke[1][3]], [20. + length * fraction, i as f32 * 2.]);
                }
            }
        }
    }

    #[test]
    fn each_wire_draws_its_own_share() {
        let mut records = line(&[Vec2::ZERO, Vec2::X * 10.]);
        records.extend(line(&[Vec2::Y * 50., Vec2::new(100., 50.)]));
        let mut out = vec![];
        strokes(&records, 0.4, &mut out);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0][3][3], -4.);
        assert_eq!(out[1][3][3], -40.);
        assert_eq!([out[1][1][2], out[1][1][3]], [40., 50.]);
    }

    #[test]
    fn a_curve_is_cut_on_its_own_path_at_the_drawn_length() {
        let (a, b) = (Vec2::ZERO, Vec2::new(300., 120.));
        let c = graph_geometry::arrival_controls(a, b);
        let records = wire_gpu::pack(&[a, b], Some(c), [1.; 4], 1.5, 1);
        assert_eq!(records.len(), 1);
        let total = records[0][3][3];
        for connected in [0.1, 0.33, 0.5, 0.9] {
            let mut out = vec![];
            strokes(&records, connected, &mut out);
            let r = out[0];
            assert_eq!(r[3][2], 0.);
            assert!((r[3][3] - total * connected).abs() < 1e-3);
            assert!(
                r[4].windows(2).all(|v| v[0] <= v[1]) && r[4][3] <= r[3][3],
                "{:?}",
                r[4]
            );
            let part = [
                Vec2::new(r[0][0], r[0][1]),
                Vec2::new(r[0][2], r[0][3]),
                Vec2::new(r[1][0], r[1][1]),
                Vec2::new(r[1][2], r[1][3]),
            ];
            assert_eq!(part[0], a);
            // The cut end lies on the original curve, as far along as drawn.
            let length = |c: graph_geometry::Control, upto: f32| {
                (1..=300)
                    .map(|i| {
                        graph_geometry::evaluate(c, upto * i as f32 / 300.)
                            .distance(graph_geometry::evaluate(c, upto * (i - 1) as f32 / 300.))
                    })
                    .sum::<f32>()
            };
            let drawn = length(part, 1.);
            assert!(
                (drawn - total * connected).abs() < total * 0.02,
                "{connected}: {drawn} of {total}"
            );
            let end = part[3];
            let on_curve = (0..=1000)
                .map(|i| graph_geometry::evaluate(c, i as f32 / 1000.).distance(end))
                .fold(f32::MAX, f32::min);
            assert!(on_curve < 0.5, "{connected}: {on_curve}");
        }
    }

    #[test]
    fn reversing_the_wire_keeps_both_markers_on_the_drawn_prefix() {
        let path = [20., 70., 220.].map(|x| Vec2::new(x, 32.));
        let mut drawn = vec![];
        for fraction in [1., 0.5, 0., 0.5, 1.] {
            trim(&path, fraction, &mut drawn);
            for x in [45., 95., 145., 195.] {
                let covered = drawn.windows(2).any(|p| p[0].x <= x && x <= p[1].x);
                assert_eq!(covered, x < 20. + 200. * fraction);
            }
            for (x, at) in [(70., 0.25), (170., 0.75)] {
                assert_eq!(shows(at, fraction), drawn.last().is_some_and(|p| p.x >= x));
            }
        }
    }

    #[test]
    fn trimmed_paths_end_at_the_drawn_length() {
        let points = [Vec2::ZERO, Vec2::X * 10., Vec2::new(10., 10.)];
        let mut out = vec![];
        trim(&points, 0.25, &mut out);
        assert_eq!(out, [Vec2::ZERO, Vec2::new(5., 0.)]);
        trim(&points, 0.75, &mut out);
        assert_eq!(out, [Vec2::ZERO, Vec2::X * 10., Vec2::new(10., 5.)]);
        trim(&points, 1., &mut out);
        assert_eq!(out, points);
    }

    #[test]
    fn markers_wait_for_the_wire_to_reach_them() {
        assert!(!shows(ARROW, 0.49) && shows(ARROW, 0.5));
        assert_eq!(queue(true, 100.), INPUT);
        assert_eq!(queue(false, 100.), 0.12, "12 units from the output");
        assert_eq!(queue(false, 30.), 0.2, "at most a fifth of a short wire");
        assert!(shows(queue(false, 100.), 0.2) && !shows(queue(true, 100.), 0.99));
        assert_eq!(along(25., 100.), 0.25);
        assert_eq!(
            pulse(true, 10., 100.),
            INPUT,
            "a receipt waits for the input"
        );
        assert_eq!(pulse(false, 10., 100.), 0.1);
        assert_eq!(along(120., 100.), 1.);
    }

    #[test]
    fn multi_hop_spans_trim_continuously_across_reroutes() {
        // Two hops: [0.0, 0.4] and [0.4, 1.0].
        assert_eq!((span(0., 0.4, 0.), span(0.4, 1., 0.)), (0., 0.));
        assert!((span(0., 0.4, 0.2) - 0.5).abs() < 1e-6);
        assert_eq!(span(0.4, 1., 0.2), 0., "second hop waits until wire reaches waypoint");
        assert_eq!((span(0., 0.4, 0.4), span(0.4, 1., 0.4)), (1., 0.));
        assert_eq!(span(0., 0.4, 0.7), 1., "first hop stays whole while second hop draws");
        assert!((span(0.4, 1., 0.7) - 0.5).abs() < 1e-6);
        assert_eq!((span(0., 0.4, 1.), span(0.4, 1., 1.)), (1., 1.));
        // Degenerate zero-length hop never produces NaN.
        assert_eq!(span(0.5, 0.5, 0.4), 0.);
        assert_eq!(span(0.5, 0.5, 0.5), 1.);
    }

    #[test]
    fn arrival_connected_drives_both_fly_away_and_fly_away_and_in() {
        // Fly Away and In: hidden until arrive > 0.7, then grows 0 -> 1 over the last 30%.
        assert_eq!(arrival_connected(true, 0.5, 1.), 0.);
        assert!((arrival_connected(true, 0.85, 1.) - 0.5).abs() < 1e-5);
        assert_eq!(arrival_connected(true, 1., 1.), 1.);
        // Fly Away: grows 0 -> 1 in lockstep with the depth arrival's opacity.
        assert_eq!(arrival_connected(false, 0., 0.), 0.);
        assert_eq!(arrival_connected(false, 0.5, 0.5), 0.5);
        assert_eq!(arrival_connected(false, 1., 1.), 1.);
    }
}
