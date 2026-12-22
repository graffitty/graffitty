// SPDX-FileCopyrightText: 2005 Blender Authors
// SPDX-FileCopyrightText: 2018-2023 Blender Authors
// SPDX-License-Identifier: GPL-2.0-or-later
//! Portable geometry matching Godot's GraphLinkGeometry and GraphWorkspaceTools.
//! The Blender controls and Vue Flow/n8n routing provenance and notices are in
//! docs/developers/automation-and-extensions/blender-node-links.md, docs/developers/automation-and-extensions/n8n-link-routing.md and licenses/vue-flow-MIT.txt.
use glam::Vec2;

use crate::return_lanes::Lanes;

pub type Control = [Vec2; 4];

/// Pick a drag target within 24 screen points. The first eligible socket
/// wins exact ties, including coincident compact ports.
pub fn nearest_socket<T>(at: Vec2, candidates: impl IntoIterator<Item = (T, Vec2)>) -> Option<T> {
    let mut best = None;
    let mut limit = 24.0 * 24.0;
    for (id, center) in candidates {
        let distance = at.distance_squared(center);
        if distance < limit {
            best = Some(id);
            limit = distance;
        }
    }
    best
}

/// Canvas-space row pitch with non-overlapping screen-space hit targets.
/// Only the visible dots must stay inside the pane; invisible end targets may
/// extend past its top/bottom. `None` means this bank needs a compact connector.
pub fn port_row_pitch(canvas_height: f32, screen_height: f32, count: usize, hit_pitch: f32) -> Option<f32> {
    if count <= 1 { return Some(0.); }
    if !canvas_height.is_finite() || canvas_height <= 0. { return None; }
    if !port_bank_fits(screen_height, count, hit_pitch, 0.) { return None; }
    let available = screen_height - 8.;
    let intervals = (count - 1) as f32;
    let scale = screen_height / canvas_height;
    Some((hit_pitch * scale).max(hit_pitch).min(available / intervals) / scale)
}

/// Extra screen points a compact bank needs before it expands again, so zoom
/// jitter at the fit threshold does not flip it every frame.
pub const PORT_BANK_EXPAND_MARGIN: f32 = 4.;

/// Reopen only after a further 10% of the bank height, with a four-point
/// minimum for small banks. Pinch jitter grows with the bank's height.
pub const PORT_BANK_EXPAND_FRACTION: f32 = 0.1;

/// The spare screen height a compact bank of `count` rows at `hit_pitch`
/// needs before it expands again ([`port_bank_compact`]).
pub fn port_bank_expand_margin(count: usize, hit_pitch: f32) -> f32 {
    let needed = if count <= 1 { 0. } else { (count - 1) as f32 * hit_pitch + 8. };
    (needed * PORT_BANK_EXPAND_FRACTION).max(PORT_BANK_EXPAND_MARGIN)
}

/// Whether `count` rows of separate `hit_pitch` targets fit `screen_height`
/// with `margin` screen points to spare (the rule behind [`port_row_pitch`]).
fn port_bank_fits(screen_height: f32, count: usize, hit_pitch: f32, margin: f32) -> bool {
    if count <= 1 { return true; }
    if !screen_height.is_finite() || !hit_pitch.is_finite() || screen_height <= 0. || hit_pitch <= 0. {
        return false;
    }
    screen_height >= (count - 1) as f32 * hit_pitch + 8. + margin
}

/// Whether a bank of `count` ports is compact at `screen_height`. It
/// collapses as soon as its rows stop fitting, exactly where
/// [`port_row_pitch`] returns `None`. A bank that `was_compact` on the last
/// presented frame expands only with [`port_bank_expand_margin`] to spare.
/// Pass `false` when there is no presented frame yet.
pub fn port_bank_compact(screen_height: f32, count: usize, hit_pitch: f32, was_compact: bool) -> bool {
    let margin = if was_compact { port_bank_expand_margin(count, hit_pitch) } else { 0. };
    !port_bank_fits(screen_height, count, hit_pitch, margin)
}

/// Offset from a port bank's centre. Draw compact sockets at the centre.
/// Plan lanes from their expanded resting positions so zoom never reorders them.
pub fn port_offset(index: usize, count: usize, pitch: f32, compact: bool) -> f32 {
    if compact || count <= 1 { return 0.; }
    (index as f32 - (count as f32 - 1.) / 2.) * pitch
}

/// Canonical routing offset at rest, independent of zoom and compact state.
pub fn resting_port_offset(index: usize, count: usize, hit_pitch: f32, height: f32) -> f32 {
    port_offset(index, count, hit_pitch.min(height / count.max(1) as f32), false)
}

/// Classify on resting socket positions so animation never changes topology.
pub fn is_return(source: Vec2, target: Vec2) -> bool {
    source.x - 20. > target.x
}

/// One compact wire occupies 32 by 8 texels in the repeating ribbon.
pub const RIBBON_WIDTH: usize = 32;
pub const RIBBON_HEIGHT: usize = 8;
const DOT_RADIUS: f32 = 2.5;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WirePattern {
    Solid,
    Dashed,
    Dotted,
}

impl WirePattern {
    /// Half-open ink spans in one tile. Equal endpoints denote a dot center.
    fn spans(self) -> &'static [(f32, f32)] {
        match self {
            Self::Solid => &[(0., RIBBON_WIDTH as f32)],
            Self::Dashed => &[(0., 10.), (16., 26.)],
            Self::Dotted => &[(4., 4.), (12., 12.), (20., 20.), (28., 28.)],
        }
    }
}

/// Row-major RGBA8, sampled at texel centers as in Godot's GraphWireLayer.
/// The adapter supplies already quantized colors and caches the resulting texture.
pub fn ribbon_rgba8(styles: &[([u8; 4], WirePattern)]) -> Vec<u8> {
    let width = styles.len() * RIBBON_WIDTH;
    let mut pixels = vec![0; width * RIBBON_HEIGHT * 4];
    for (member, &(rgba, pattern)) in styles.iter().enumerate() {
        for y in 0..RIBBON_HEIGHT {
            let dy = y as f32 + 0.5 - RIBBON_HEIGHT as f32 * 0.5;
            for x in 0..RIBBON_WIDTH {
                let u = x as f32 + 0.5;
                let ink = pattern.spans().iter().any(|&(a, b)| {
                    if pattern == WirePattern::Dotted {
                        (u - a).powi(2) + dy * dy < DOT_RADIUS * DOT_RADIUS
                    } else {
                        a <= u && u < b
                    }
                });
                // Godot's Color.TRANSPARENT is white at zero alpha. Filtering
                // blends its RGB into the edges before the shader applies alpha.
                let pixel = if ink { rgba } else { [255, 255, 255, 0] };
                let offset = (y * width + member * RIBBON_WIDTH + x) * 4;
                pixels[offset..offset + 4].copy_from_slice(&pixel);
            }
        }
    }
    pixels
}

/// Fit a full repeat onto a short wire. Godot computes its UVs in double precision.
pub fn ribbon_period(length: f64, members: usize, unit: f64) -> f64 {
    length.min(members as f64 * RIBBON_WIDTH as f64 * unit).max(0.001)
}

#[derive(Clone, Copy)]
pub struct RibbonScale {
    total: f32,
    period: f32,
    texel: f32,
}

impl RibbonScale {
    pub fn new(length: f32, members: usize, unit: f32) -> Self {
        let period = if unit.is_finite() && unit > 0. && members > 0 {
            ribbon_period(length.into(), members, unit.into()) as f32
        } else {
            0.
        };
        let texels = RIBBON_WIDTH as f32 * members.max(1) as f32;
        Self { total: length, period, texel: period / texels }
    }

    /// Along-wire and across-wire radii of a 2.5-texel dot.
    pub fn dot_radii(self, width: f32) -> Vec2 {
        Vec2::new(self.texel, width / RIBBON_HEIGHT as f32) * DOT_RADIUS
    }

    /// Return the color, start, end and dot flag for each mark on the projected path.
    /// Keep adapter colors opaque to the geometry calculation.
    pub fn marks<C: Copy + PartialEq>(self, styles: &[(C, WirePattern)]) -> Vec<(C, f32, f32, bool)> {
        // Separate butt caps leave hairlines when their antialiased edges are
        // composited. A uniform solid bundle needs just one continuous stroke.
        let Self { period, texel, total } = self;
        let Some(&(first, _)) = styles.first() else { return Vec::new() };
        if !total.is_finite() || total <= 0. { return Vec::new(); }
        if styles.iter().all(|&(color, pattern)| color == first && pattern == WirePattern::Solid) {
            return vec![(first, 0., total, false)];
        }
        let mut marks: Vec<(C, f32, f32, bool)> = Vec::new();
        // Bound work on corrupt geometry or near-zero projected periods.
        // Index repeats directly so rounding cannot stall the cursor.
        if !period.is_finite() || period <= 0. { return marks; }
        let repeats = (total / period).ceil() as usize;
        if repeats.saturating_mul(styles.len()) > 65_536 { return marks; }
        for repeat in 0..repeats {
            let start = repeat as f32 * period;
            for (member, &(color, pattern)) in styles.iter().enumerate() {
                let base = start + member as f32 * RIBBON_WIDTH as f32 * texel;
                for &(a, b) in pattern.spans() {
                    let (from, to) = (base + a * texel, (base + b * texel).min(total));
                    if from >= total { continue; }
                    let dot = pattern == WirePattern::Dotted;
                    if !dot && let Some((previous, _, end, false)) = marks.last_mut()
                        && *previous == color && (from - *end).abs() < 0.001
                    {
                        *end = to;
                    } else {
                        marks.push((color, from, to, dot));
                    }
                }
            }
        }
        marks
    }
}

/// Batched dashed line segments, with continuous arc-length phase through bends.
/// Linear in sampled points plus dash count; callers submit one multiline draw.
pub fn dashed_segments(points: &[Vec2], dash: f32, gap: f32) -> Vec<Vec2> {
    let mut result = Vec::new();
    for_each_dash(points, dash, gap, |i, start, end| {
        let a = points[i];
        let delta = points[i + 1] - a;
        result.extend([a + delta * start, a + delta * end]);
    });
    result
}

/// Emit each dash segment with its start and end fractions on edge i.
/// Clip the emitted segments afterwards to preserve phase across pane edges.
pub fn for_each_dash(points: &[Vec2], dash: f32, gap: f32, mut emit: impl FnMut(usize, f32, f32)) {
    if dash <= 0. || gap < 0. || !dash.is_finite() || !gap.is_finite() { return; }
    // Accumulate phase in f64: a tiny remainder near a dash boundary can
    // otherwise round `at + remaining` back to `at`, losing a long segment.
    let period = f64::from(dash) + f64::from(gap);
    let dash = f64::from(dash);
    let mut phase = 0.0_f64;
    for (i, pair) in points.windows(2).enumerate() {
        let delta = pair[1] - pair[0];
        let length = f64::from(delta.length());
        if !length.is_finite() || length <= f64::EPSILON { continue; }
        let mut at = 0.0;
        while at < length {
            let drawing = phase < dash;
            let remaining = (if drawing { dash } else { period }) - phase;
            let end = (at + remaining).min(length);
            if end <= at { break; }
            if drawing {
                emit(i, (at / length) as f32, (end / length) as f32);
            }
            phase += end - at;
            if phase >= period - 1e-9 { phase = 0.; }
            else if (phase - dash).abs() < 1e-9 { phase = dash; }
            at = end;
        }
    }
}

#[cfg(test)]
mod dash_tests {
    use super::*;
    #[test]
    fn marker_coverage_matches_pixel_counts_across_overlaps_and_gaps() {
        let panes = [
            [-4., -1., 6., 5.], [0., -3., 4., 5.], [-4., -1., 6., 5.],
            [4., 0., 3., 1.], [-2., 5., 4., 4.],
        ];
        for n in 0..=panes.len() {
            let rects = &panes[..n];
            for x in -8..=8 {
                for y in -8..=8 {
                    let mut count = 0;
                    for i in x - 3..x + 3 {
                        for j in y - 3..y + 3 {
                            let (u, v) = (i as f32 + 0.5, j as f32 + 0.5);
                            count += i32::from(rects.iter().any(|&[l, t, w, h]| {
                                u >= l && u < l + w && v >= t && v < t + h
                            }));
                        }
                    }
                    assert_eq!(marker_coverage(x as f32, y as f32, 3., rects), count as f32 / 36.);
                }
            }
        }
    }

    #[test]
    fn covered_ranges_merge_overlaps_and_preserve_bends_and_reentry() {
        let points = [Vec2::ZERO, Vec2::X * 20., Vec2::X * 20., Vec2::new(20., 10.), Vec2::Y * 10.];
        let ranges = |rects: &[[f32; 4]]| covered_ranges(&points, &distances(&points), |p| *p, rects);
        assert_eq!(ranges(&[[5., 0., 10., 10.], [10., 0., 12., 5.]]), [(5., 25.)]);
        assert_eq!(ranges(&[[5., 0., 10., 11.]]), [(5., 15.), (35., 45.)]);
        assert!(ranges(&[[0., -2., 20., 2.]]).is_empty());
    }

    #[test]
    fn ribbon_marks_bound_invalid_or_subpixel_repetition() {
        let styles = [(1, WirePattern::Dotted)];
        for unit in [0., -1., f32::NAN, f32::INFINITY, f32::MIN_POSITIVE] {
            assert!(RibbonScale::new(1000., 1, unit).marks(&styles).is_empty());
        }
        assert!(RibbonScale::new(f32::MAX, 1, 1.).marks(&styles).is_empty());
        assert_eq!(RibbonScale::new(32., 1, 0.5).marks(&styles).len(), 8);
    }

    #[test]
    fn ribbon_tile_matches_the_original_rgba8_raster_at_every_texel() {
        let colors = [[9, 21, 44, 173], [120, 42, 201, 255], [7, 8, 9, 81]];
        let pixels = ribbon_rgba8(&[
            (colors[0], WirePattern::Solid),
            (colors[1], WirePattern::Dashed),
            (colors[2], WirePattern::Dotted),
        ]);
        assert_eq!(pixels.len(), 96 * 8 * 4);
        for y in 0..8 {
            for x in 0..96 {
                let ink = match x / 32 {
                    0 => true,
                    1 => x % 16 < 10,
                    _ => Vec2::new((x % 8) as f32 - 3.5, y as f32 - 3.5).length() < 2.5,
                };
                let expected = if ink { colors[x / 32] } else { [255, 255, 255, 0] };
                let offset = (y * 96 + x) * 4;
                assert_eq!(pixels[offset..offset + 4], expected, "texel ({x}, {y})");
            }
        }
    }

    #[test]
    fn ribbon_marks_join_touching_ink_but_keep_pattern_gaps() {
        use WirePattern::{Dashed, Dotted, Solid};
        for unit in [0.5, 0.83, 1., 2.] {
            for count in [1, 2, 4] {
                let scale = RibbonScale::new(865., count, unit);
                assert_eq!(scale.marks(&vec![(1, Solid); count]), [(1, 0., 865., false)]);
            }
        }
        let joined = RibbonScale::new(865., 3, 1.).marks(&[(1, Solid), (1, Dashed), (2, Solid)]);
        assert_eq!(&joined[..4], &[(1, 0., 42., false), (1, 48., 58., false),
            (2, 64., 96., false), (1, 96., 138., false)]);
        let long = RibbonScale::new(200., 2, 1.).marks(&[(1, Solid), (2, Dashed)]);
        assert_eq!(&long[..4], &[(1, 0., 32., false), (2, 32., 42., false),
            (2, 48., 58., false), (1, 64., 96., false)]);
        assert_eq!(long.last(), Some(&(1, 192., 200., false)));
        let short = RibbonScale::new(32., 1, 2.).marks(&[(1, Dotted)]);
        assert_eq!(short, [4., 12., 20., 28.].map(|x| (1, x, x, true)));
        assert!(RibbonScale::new(10., 0, 1.).marks::<u8>(&[]).is_empty());
    }

    #[test]
    fn compact_dots_keep_three_texels_clear_even_when_hovered_or_compressed() {
        for (length, members, unit, texel) in [
            (32., 1, 2., 1.), (32., 2, 1., 0.5), (128., 1, 2., 2.),
        ] {
            let scale = RibbonScale::new(length, members, unit);
            for width in [8. * unit, 10. * unit] {
                let radii = scale.dot_radii(width);
                assert_eq!(8. * scale.texel - 2. * radii.x, 3. * texel);
                assert_eq!(radii.y, 2.5 * width / 8.);
            }
        }
    }

    #[test]
    fn phase_survives_bends_and_duplicate_points() {
        let p = [Vec2::ZERO, Vec2::new(6., 0.), Vec2::new(6., 0.), Vec2::new(6., 14.)];
        assert_eq!(dashed_segments(&p, 10., 6.), vec![Vec2::ZERO, p[1], p[1], Vec2::new(6., 4.), Vec2::new(6., 10.), p[3]]);
    }
    #[test]
    fn long_fractional_segments_do_not_drop_dashes() {
        let route = feedback_route(Vec2::new(980., 480.), Vec2::new(80., 350.), 620., 58., true);
        let segments = dashed_segments(&route.points, 10., 6.);
        let painted: f32 = segments.chunks_exact(2).map(|p| p[0].distance(p[1])).sum();
        let total = *distances(&route.points).last().unwrap();
        assert!((painted - total * 10. / 16.).abs() < 10., "painted {painted} / {total}");
    }
    #[test]
    fn empty_and_invalid_patterns_are_safe() {
        assert!(dashed_segments(&[], 10., 6.).is_empty());
        assert!(dashed_segments(&[Vec2::ZERO, Vec2::ONE], 0., 6.).is_empty());
        assert!(dashed_segments(&[Vec2::ZERO, Vec2::ONE], f32::NAN, 6.).is_empty());
    }

    #[test]
    fn coincident_endpoints_emit_no_dashes_and_short_drag_emits_even_pairs() {
        let start = Vec2::new(100., 200.);
        assert!(dashed_segments(&[start, start], 10., 6.).is_empty());
        assert!(crate::wire_gpu::pack(&[start, start], None, [1.; 4], 3., 1).is_empty());

        let end = start + Vec2::new(40., 0.);
        let segments = dashed_segments(&[start, end], 10., 6.);
        assert!(segments.len() >= 2 && segments.len() % 2 == 0);
        assert_eq!(
            segments,
            vec![
                Vec2::new(100., 200.),
                Vec2::new(110., 200.),
                Vec2::new(116., 200.),
                Vec2::new(126., 200.),
                Vec2::new(132., 200.),
                Vec2::new(140., 200.),
            ]
        );
        let packed = crate::wire_gpu::pack(&[start, end], None, [1.; 4], 3., 1);
        assert_eq!(packed.len(), 1);
        assert_eq!(packed[0][3][3], -40.);
    }

    #[test]
    fn ribbon_period_clamps_short_repeating_and_minimum() {
        assert_eq!(ribbon_period(31.25, 2, 1.0), 31.25);
        assert_eq!(ribbon_period(300.0, 2, 1.5), 96.0);
        assert_eq!(ribbon_period(0.0, 2, 1.0), 0.001);
        assert_eq!(ribbon_period(-5.0, 2, 1.0), 0.001);
        assert_eq!(ribbon_period(100.0, 0, 1.0), 0.001);
    }
}

pub fn controls(a: Vec2, b: Vec2, curving: f32) -> Control {
    if curving == 0. {
        return [a, a.lerp(b, 1. / 3.), a.lerp(b, 2. / 3.), b];
    }
    let delta = (b - a).abs();
    let slope = if delta.x != 0. { delta.y / delta.x } else { 0. };
    let offset = curving * 0.1 * delta.x * (slope * (4.5 - 0.25 * curving)).min(1.);
    [a, a + Vec2::X * offset, b - Vec2::X * offset, b]
}
pub fn evaluate(c: Control, t: f32) -> Vec2 {
    let u = 1. - t;
    c[0] * u.powi(3) + c[1] * (3. * u * u * t) + c[2] * (3. * u * t * t) + c[3] * t.powi(3)
}
pub fn tangent(c: Control, t: f32) -> Vec2 {
    let u = 1. - t;
    let direction =
        (c[1] - c[0]) * (3. * u * u) + (c[2] - c[1]) * (6. * t * u) + (c[3] - c[2]) * (3. * t * t);
    (if direction == Vec2::ZERO {
        c[3] - c[0]
    } else {
        direction
    })
    .normalize_or_zero()
}
pub fn distance_to_segment(point: Vec2, a: Vec2, b: Vec2) -> f32 {
    segment_distance_squared(point, a, b).sqrt()
}

fn segment_distance_squared(point: Vec2, a: Vec2, b: Vec2) -> f32 {
    let delta = b - a;
    let t = if delta.length_squared() > 0. {
        ((point - a).dot(delta) / delta.length_squared()).clamp(0., 1.)
    } else {
        0.
    };
    point.distance_squared(a + delta * t)
}
/// Intersection of two finite segments. Parallel/collinear paths do not cut.
pub fn intersection(a: Vec2, b: Vec2, c: Vec2, d: Vec2) -> Option<Vec2> {
    let r = (b - a).as_dvec2();
    let s = (d - c).as_dvec2();
    let offset = (c - a).as_dvec2();
    let denominator = r.perp_dot(s);
    if denominator == 0. {
        return None;
    }
    let t = offset.perp_dot(s) / denominator;
    let u = offset.perp_dot(r) / denominator;
    ((0. ..=1.).contains(&t) && (0. ..=1.).contains(&u)).then(|| a + (b - a) * t as f32)
}
pub fn sample(c: Control) -> Vec<Vec2> {
    fn subdivide(c: Control, out: &mut Vec<Vec2>, depth: u8) {
        let error =
            distance_to_segment(c[1], c[0], c[3]).max(distance_to_segment(c[2], c[0], c[3]));
        if error <= 0.05 || depth >= 12 {
            out.push(c[3]);
            return;
        }
        let a = c[0].lerp(c[1], 0.5);
        let b = c[1].lerp(c[2], 0.5);
        let d = c[2].lerp(c[3], 0.5);
        let e = a.lerp(b, 0.5);
        let f = b.lerp(d, 0.5);
        let middle = e.lerp(f, 0.5);
        subdivide([c[0], a, e, middle], out, depth + 1);
        subdivide([middle, f, d, c[3]], out, depth + 1);
    }
    let mut out = vec![c[0]];
    subdivide(c, &mut out, 0);
    out
}
pub fn arrival_direction(a: Vec2, b: Vec2) -> Vec2 {
    let delta = b - a;
    let direction = Vec2::new(delta.x.max(0.), delta.y);
    if direction.length_squared() > 0.000001 {
        direction.normalize()
    } else {
        Vec2::X
    }
}
pub fn arrival_controls(a: Vec2, b: Vec2) -> Control {
    let mut c = controls(a, b, 4.);
    c[2] = b - arrival_direction(a, b) * a.distance(b) / 3.;
    c
}
pub fn directed_controls(a: Vec2, b: Vec2, outgoing: Vec2, incoming: Vec2) -> Control {
    let distance = a.distance(b) / 3.;
    [a, a + outgoing * distance, b - incoming * distance, b]
}
pub fn reroute_direction(previous: Vec2, at: Vec2, next: Vec2) -> Vec2 {
    let incoming = (at - previous).normalize_or_zero();
    let outgoing = (next - at).normalize_or_zero();
    let mut direction = incoming + outgoing;
    if direction.length_squared() < 0.000001 {
        direction = if outgoing != Vec2::ZERO {
            outgoing
        } else {
            incoming
        };
    }
    if direction == Vec2::ZERO {
        Vec2::X
    } else {
        direction.normalize()
    }
}

// Vue Flow portions copyright 2019-2025 webkid GmbH, 2021-2025 Burak Cakmakoglu.
// MIT notice: licenses/vue-flow-MIT.txt.
pub fn rounded_steps(vertices: &[Vec2], radius: f32) -> Vec<Vec2> {
    let Some(first) = vertices.first() else {
        return vec![];
    };
    let mut out = vec![*first];
    for triple in vertices.windows(3) {
        let [a, b, c] = [triple[0], triple[1], triple[2]];
        if (a.x == b.x && b.x == c.x) || (a.y == b.y && b.y == c.y) {
            out.push(b);
            continue;
        }
        let bend = radius.min(a.distance(b).min(b.distance(c)) * 0.5);
        let (entry, leave) = if a.y == b.y {
            (
                b + Vec2::X * if a.x < c.x { -bend } else { bend },
                b + Vec2::Y * if a.y < c.y { bend } else { -bend },
            )
        } else {
            (
                b + Vec2::Y * if a.y < c.y { -bend } else { bend },
                b + Vec2::X * if a.x < c.x { bend } else { -bend },
            )
        };
        out.push(entry);
        out.extend(
            sample([entry, entry.lerp(b, 2. / 3.), leave.lerp(b, 2. / 3.), leave])
                .into_iter()
                .skip(1),
        );
    }
    if vertices.len() > 1 {
        out.push(*vertices.last().unwrap());
    }
    out
}
pub fn smooth_step_same_side(a: Vec2, b: Vec2, side: f32, clearance: f32) -> Vec<Vec2> {
    let mut ag = a + Vec2::X * side * clearance;
    let mut bg = b + Vec2::X * side * clearance;
    let direction = if ag.x < bg.x { 1. } else { -1. };
    let corner = if side == direction {
        Vec2::new(bg.x, ag.y)
    } else {
        Vec2::new(ag.x, bg.y)
    };
    let difference = (a.x - b.x).abs();
    if difference <= 40. {
        let adjustment = (40. - difference).min(39.);
        if side == direction {
            ag.x -= side * adjustment;
        } else {
            bg.x -= side * adjustment;
        }
    }
    rounded_steps(&[a, ag, corner, bg, b], 16.)
}
pub fn feedback(a: Vec2, b: Vec2, return_y: f32, clearance: f32) -> Vec<Vec2> {
    feedback_route(a, b, return_y, clearance, true).points
}
#[derive(Clone, Debug, PartialEq)]
pub struct Route {
    pub points: Vec<Vec2>,
    pub first: Control,
    pub last: Control,
}
pub fn feedback_route(a: Vec2, b: Vec2, return_y: f32, clearance: f32, natural_end: bool) -> Route {
    if natural_end {
        return return_route(a, b, return_y, clearance, clearance);
    }
    let join = feedback_join(a, b, return_y);
    let mut points = smooth_step_same_side(a, join, 1., clearance);
    points.extend(smooth_step_same_side(join, b, -1., clearance).into_iter().skip(1));
    Route { points, first: controls(a, join, 4.), last: controls(join, b, 4.) }
}
/// Corner radius of a return wire's across-to-up turn.
const RETURN_BEND: f32 = 16.;

/// Where the final curve of a return wire leaves its up run, given how far
/// that run rises. A full run leaves straight up; with no run left it leaves
/// along the across run. The turn eases over one bend radius, as the rounded
/// corner shrinks. A hard switch moved the curve's control point about a
/// third of its length at once: a socket near its pane's bottom edge, whose
/// shown height follows the zoom (`port_row_pitch`), flipped the wire's
/// shape back and forth while zooming.
fn return_outgoing(rise: f32) -> Vec2 {
    // `rise > 0.` also sends a NaN rise along the across run, as before.
    let t = if rise > 0. { (rise / RETURN_BEND).min(1.) } else { 0. };
    (-Vec2::X).lerp(-Vec2::Y, t).normalize()
}

fn feedback_join(a: Vec2, b: Vec2, return_y: f32) -> Vec2 {
    Vec2::new((a.x + b.x) * 0.5, if return_y.is_nan() { a.y + 130. } else { return_y })
}
/// A return wire: right of `a` by `down`, across at `return_y`, up left of
/// `b` by `up`, then a curve into `b`. Lanes move these runs, not the sockets.
pub fn return_route(a: Vec2, b: Vec2, return_y: f32, down: f32, up: f32) -> Route {
    let join = feedback_join(a, b, return_y);
    let mut points = smooth_step_same_side(a, join, 1., down);
    let left = join.x.min(b.x) - up;
    let anchor = Vec2::new(left, join.y.min(b.y + 56_f32.max(up)));
    points.extend(rounded_steps(&[join, Vec2::new(left, join.y), anchor], RETURN_BEND).into_iter().skip(1));
    let last = directed_controls(anchor, b, return_outgoing(join.y - anchor.y), arrival_direction(anchor, b));
    points.extend(sample(last).into_iter().skip(1));
    Route { points, first: controls(a, join, 4.), last }
}
/// The automatic wire from an output at `a` to an input at `b`. A wire whose
/// input lies left of its output returns underneath both nodes: `bottom` is
/// the lower edge of the two nodes, and `lanes` (from
/// [`crate::return_lanes::plan`]) keep its runs off other wires' runs.
pub fn automatic_route(a: Vec2, b: Vec2, bottom: f32, lanes: Lanes) -> Route {
    AutomaticRoute { rest: [a, b], shown: [a, b], bottom, lanes }.build()
}

/// Sheet coordinates only. Keep the original inputs while reusing a route
/// so repeated subpixel movements eventually exceed the tolerance.
#[derive(Clone, Copy, Debug)]
pub struct AutomaticRoute {
    pub rest: [Vec2; 2],
    pub shown: [Vec2; 2],
    pub bottom: f32,
    /// Ignored by forward wires.
    pub lanes: Lanes,
}

impl AutomaticRoute {
    pub fn reusable_for(self, next: Self) -> bool {
        const EPSILON: f32 = 0.001;
        let close = |a: [Vec2; 2], b: [Vec2; 2]| {
            a.into_iter().zip(b).all(|(x, y)| x.distance_squared(y) < EPSILON * EPSILON)
        };
        let returning = is_return(self.rest[0], self.rest[1]);
        self.lanes == next.lanes
            && returning == is_return(next.rest[0], next.rest[1])
            && (!returning || (self.bottom - next.bottom).abs() < EPSILON)
            && close(self.rest, next.rest)
            && close(self.shown, next.shown)
    }

    pub fn build(self) -> Route {
        let Self { rest, shown: [a, b], bottom, lanes } = self;
        if is_return(rest[0], rest[1]) {
            return return_route(a, b, lanes.return_y(a, b, bottom), lanes.down_clearance(), lanes.up_clearance());
        }
        let [start, out, incoming, end] = arrival_controls(rest[0], rest[1]);
        let plain = [a, out + (a - start), incoming + (b - end), b];
        Route { points: sample(plain), first: plain, last: plain }
    }
}

#[test]
fn cached_routes_tolerate_projection_noise_without_masking_lane_changes() {
    let rest = [Vec2::new(120., 40.), Vec2::new(100., 60.)];
    let key = AutomaticRoute { rest, shown: rest, bottom: 80., lanes: Lanes::default() };
    let shifted = |dx| rest.map(|p| p + Vec2::new(dx, 0.));
    assert!(key.reusable_for(AutomaticRoute { rest: shifted(0.0001), bottom: 400., ..key }));
    assert!(!key.reusable_for(AutomaticRoute { rest: shifted(0.002), ..key }));
    let back = AutomaticRoute { rest: [shifted(0.0001)[0], rest[1]], ..key };
    assert!(!key.reusable_for(back));
    assert!(!back.reusable_for(AutomaticRoute { bottom: 81., ..back }));
    assert!(!back.reusable_for(AutomaticRoute { lanes: Lanes { up: 1, ..Lanes::default() }, ..back }));
}

#[test]
fn route_and_lanes_agree_at_the_return_threshold() {
    let target = Vec2::new(100., 50.);
    let wires = [Vec2::new(120., 50.), Vec2::new(120.01, 50.)].map(|source| crate::return_lanes::Wire {
        key: format!("{source}"), source, target, bottom: 200.,
    });
    let (lanes, _) = crate::return_lanes::plan(&wires);
    assert_eq!(lanes.iter().map(Option::is_some).collect::<Vec<_>>(), [false, true]);
    for (wire, lanes) in wires.iter().zip(lanes) {
        let route = automatic_route(wire.source, target, 200., lanes.unwrap_or_default());
        assert_eq!(route.first != route.last, lanes.is_some());
    }
}

#[test]
fn pane_zoom_keeps_resting_topology_and_moves_both_sockets() {
    let rest = [Vec2::new(100., 50.), Vec2::new(110., 80.)];
    let zoom = [Vec2::new(140., 50.), Vec2::new(90., 80.)];
    let forward = AutomaticRoute { rest, shown: zoom, bottom: 200., lanes: Lanes::default() }.build();
    assert_eq!(forward.first, forward.last);
    assert_eq!(forward.points.first(), Some(&zoom[0]));
    assert_eq!(forward.points.last(), Some(&zoom[1]));
    assert!(forward.points.iter().all(|p| p.y < 200.));
    let back = AutomaticRoute { rest: zoom, shown: rest, bottom: 200., lanes: Lanes { across: 1, ..Lanes::default() } }.build();
    assert!(back.points.iter().any(|p| p.y >= 258.));
}

/// Preserve resting route topology while presentation effects move socket endpoints.
pub fn deform_endpoints(route: &Route, source: Vec2, target: Vec2) -> Route {
    let mut out = route.clone();
    // Adaptive sampling packs points into bends and leaves straight runs as
    // one segment. Index-based weights therefore pull tight corners much more
    // sharply than straight runs, creating hooks when zoom spreads the ports.
    //
    // Blend by traveled distance so the deformation has a bounded local slope
    // and does not depend on how finely any bend was sampled.
    let length: f32 = if source == target { 0. } else {
        route.points.windows(2).map(|p| p[0].distance(p[1])).sum()
    };
    let mut traveled = 0.;
    let last = out.points.len().saturating_sub(1);
    for (i, point) in out.points.iter_mut().enumerate() {
        let t = if i == 0 {
            0.
        } else if i == last {
            1.
        } else if length > 0. {
            traveled += route.points[i - 1].distance(route.points[i]);
            traveled / length
        } else {
            // A coincident pair can still separate into two moved sockets.
            i as f32 / last.max(1) as f32
        };
        *point += source.lerp(target, t * t * (3. - 2. * t));
    }
    for point in &mut out.first {
        *point += source;
    }
    for point in &mut out.last {
        *point += target;
    }
    if route.first == route.last {
        out.first[2] = out.last[2];
        out.first[3] = out.last[3];
        out.last = out.first;
    }
    out
}
pub fn parameter_at_distance(lengths: &[f32], distance: f32) -> f32 {
    if lengths.len() < 2 || *lengths.last().unwrap() <= 0. {
        return 0.;
    }
    for i in 1..lengths.len() {
        if distance <= lengths[i] {
            let span = lengths[i] - lengths[i - 1];
            let fraction = if span > 0. {
                ((distance - lengths[i - 1]) / span).clamp(0., 1.)
            } else {
                0.
            };
            return (i as f32 - 1. + fraction) / (lengths.len() - 1) as f32;
        }
    }
    1.
}
pub fn interaction_curve(a: Vec2, b: Vec2) -> Vec<Vec2> {
    let c = controls(a, b, 4.);
    (0..=24).map(|i| evaluate(c, i as f32 / 24.)).collect()
}
pub fn arrow(c: Control, reverse: bool) -> Vec<Vec2> {
    let samples: Vec<_> = (0..24).map(|i| evaluate(c, i as f32 / 23.)).collect();
    let lengths = distances(&samples);
    let total = *lengths.last().unwrap();
    if total <= 0.001 {
        return vec![];
    }
    let inset = 10_f32.min(total * 0.2);
    let t = parameter_at_distance(&lengths, if reverse { inset } else { total - inset });
    let tip = evaluate(c, t);
    let direction = tangent(c, t) * if reverse { -1. } else { 1. };
    if direction == Vec2::ZERO {
        return vec![];
    }
    let normal = Vec2::new(-direction.y, direction.x);
    let length = 8_f32.min(total * 0.35);
    vec![
        tip,
        tip - direction * length + normal * length * 0.5,
        tip - direction * length - normal * length * 0.5,
    ]
}
pub fn distances(points: &[Vec2]) -> Vec<f32> {
    distances_mapped(points, |p| *p)
}

/// Build cumulative distances directly from frontend coordinates.
pub fn distances_mapped<T>(points: &[T], convert: impl Fn(&T) -> Vec2) -> Vec<f32> {
    let Some(first) = points.first() else { return Vec::new() };
    let mut previous = convert(first);
    let mut lengths = Vec::with_capacity(points.len());
    let mut total = 0.;
    lengths.push(total);
    for point in &points[1..] {
        let next = convert(point);
        total += previous.distance(next);
        lengths.push(total);
        previous = next;
    }
    lengths
}

/// Fraction of a square marker covered by the union of pane rectangles
/// given as [left, top, width, height]. A shared edge leaves no bright seam.
pub fn marker_coverage(x: f32, y: f32, radius: f32, rects: &[[f32; 4]]) -> f32 {
    let r = radius.max(0.01);
    let area = 4. * r * r;
    let mut hits = rects.iter().filter_map(|&[left, top, w, h]| {
        let x0 = (left - x).max(-r);
        let x1 = (left + w - x).min(r);
        if x0 >= x1 {
            return None;
        }
        let y0 = (top - y).max(-r);
        let y1 = (top + h - y).min(r);
        (y0 < y1).then_some([x0, y0, x1, y1])
    });
    // Most markers touch at most one pane. Keep that path allocation-free.
    let Some(first) = hits.next() else { return 0. };
    if first == [-r, -r, r, r] {
        return 1.;
    }
    let size = |[l, t, right, bottom]: [f32; 4]| (right - l) * (bottom - t);
    let Some(second) = hits.next() else { return size(first) / area; };
    // Two adjoining panes are the common case at a seam.
    let Some(third) = hits.next() else {
        let dx = first[2].min(second[2]) - first[0].max(second[0]);
        let dy = first[3].min(second[3]) - first[1].max(second[1]);
        let union = size(first) + size(second) - dx.max(0.) * dy.max(0.);
        return (union / area).min(1.);
    };
    // Each vertical strip has a constant set of panes. Merge their spans
    // from top to bottom so overlapping panes count just once.
    let mut panes = vec![first, second, third];
    panes.extend(hits);
    panes.sort_unstable_by(|a, b| a[1].total_cmp(&b[1]));
    let mut covered = 0.;
    let mut left = -r;
    while left < r {
        let mut right = r;
        let mut bottom = -r;
        let mut height = 0.;
        for &[x0, y0, x1, y1] in &panes {
            if x0 > left {
                right = right.min(x0);
            } else if x1 > left {
                right = right.min(x1);
                height += (y1 - bottom.max(y0)).max(0.);
                bottom = bottom.max(y1);
            }
        }
        covered += (right - left) * height;
        left = right;
    }
    (covered / area).min(1.)
}

/// Arc-length ranges where a polyline lies inside any [x, y, width, height]
/// rectangle. Overlaps count once. The right and bottom edges are exclusive.
pub fn covered_ranges<T>(
    points: &[T],
    lengths: &[f32],
    convert: impl Fn(&T) -> Vec2,
    rects: &[[f32; 4]],
) -> Vec<(f32, f32)> {
    assert_eq!(points.len(), lengths.len());
    let mut spans = Vec::new();
    for (segment, distances) in points.windows(2).zip(lengths.windows(2)) {
        let a = convert(&segment[0]);
        let delta = convert(&segment[1]) - a;
        let distance = distances[1] - distances[0];
        if distance <= 0. {
            continue;
        }
        'rect: for &[x, y, w, h] in rects {
            let (mut lo, mut hi) = (0_f32, 1_f32);
            for (p, d, min, max) in [(a.x, delta.x, x, x + w), (a.y, delta.y, y, y + h)] {
                if d == 0. {
                    if p < min || p >= max {
                        continue 'rect;
                    }
                    continue;
                }
                let (u, v) = ((min - p) / d, (max - p) / d);
                lo = lo.max(u.min(v));
                hi = hi.min(u.max(v));
                if lo >= hi {
                    continue 'rect;
                }
            }
            let start = distances[0] + distance * lo;
            let end = if hi == 1. { distances[1] } else { distances[0] + distance * hi };
            spans.push((start, end));
        }
    }
    spans.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    let mut merged: Vec<(f32, f32)> = Vec::new();
    for (start, end) in spans {
        if let Some(last) = merged.last_mut() && last.1 >= start {
            last.1 = last.1.max(end);
        } else {
            merged.push((start, end));
        }
    }
    merged
}

/// Minimum opacity for a link whose endpoints are both far offscreen
/// (Blender's `node_link_dim_factor`).
pub const SEGMENT_DIM_MIN: f32 = 0.05;
/// Cut gestures ignore segments dimmed below this visibility threshold.
pub const SEGMENT_DIM_ACTIVE_THRESHOLD: f32 = 0.5;

/// Fade links whose endpoints are both offscreen (Blender's `node_link_dim_factor`).
///
/// `a`, `b`, and `viewport` are in the same screen/canvas coordinates with
/// viewport origin `(0, 0)` (after zoom, pan, and projection).
/// Any endpoint inside `[0, viewport]` yields `1.0`; otherwise the factor
/// drops linearly with the nearer endpoint's Chebyshev distance outside the
/// viewport (`10 * nearest / max(viewport.x, 1)`) down to [`SEGMENT_DIM_MIN`].
pub fn segment_dim(a: Vec2, b: Vec2, viewport: Vec2) -> f32 {
    if !viewport.is_finite() {
        return 1.;
    }
    let viewport = viewport.max(Vec2::ZERO);
    let outside = |p: Vec2| {
        if !p.is_finite() {
            return f32::INFINITY;
        }
        let dx = (-p.x).max(p.x - viewport.x).max(0.);
        let dy = (-p.y).max(p.y - viewport.y).max(0.);
        dx.max(dy)
    };
    let nearest = outside(a).min(outside(b));
    if !nearest.is_finite() {
        return SEGMENT_DIM_MIN;
    }
    (1. - nearest / viewport.x.max(1.) * 10.).clamp(SEGMENT_DIM_MIN, 1.)
}

const MARKER_GAP: f32 = 16.;
// Base sheet-space reach around the input port (covers 4 standard lanes and bounds detours/bundles).
const MARKER_RADIUS: f32 = 144.;
// Sheet-space reach for the nearest vertical return lane (rejects distant detours).
const MARKER_RISING_RADIUS: f32 = 256.;
// Farther lanes join a fan while each top lies within two lane steps of the last.
const MARKER_LANE_LINK: f32 = 2. * crate::return_lanes::LANE_STEP * std::f32::consts::SQRT_2;
// Clearance margin around a marker's search corridor: exceeds
// marker_gap(MARKER_DESIGN_SCALE) + 0.5 (~40.52) with headroom.
const MARKER_OBSTACLE_MARGIN: f32 = 64.;
// Segments farther than this from the input never affect a non-fan marker, in sheet units.
const MARKER_REACH: f32 = MARKER_RISING_RADIUS + MARKER_OBSTACLE_MARGIN;
// Bounded lower-left single-pass scan reach kept before the exact fan corridor
// is known (covers dense 64+ lane return fans while keeping huge graphs local).
const MARKER_FAN_SCAN_REACH: f32 = 1536.;
// Endpoints within this sheet distance share an input socket (absorbs
// 0.1..=1.0 sheet-unit rounding/unprojection/slide diffs while staying well
// below distinct port pitch).
const MARKER_SAME_END_TOLERANCE: f32 = 1.5;
const MARKER_MAX_VERTICAL_STAGGER_SCREEN: f32 = 120.;
const MARKER_MIN_SCALE: f32 = 0.1;
// Markers pick their side of every crossing at this zoom and keep it above it.
const MARKER_DESIGN_SCALE: f32 = 0.4;
// A slide continues toward the input only while clearance falls at least this
// fast per sheet unit, so it moves at most 1/slope units per unit of gap.
const MARKER_MIN_SLIDE_SLOPE: f32 = 0.25;

fn same_input_end(a: Vec2, b: Vec2) -> bool {
    a.distance_squared(b) <= MARKER_SAME_END_TOLERANCE * MARKER_SAME_END_TOLERANCE
}

/// Sheet-space bounding region containing every obstacle segment that can
/// affect a wire's arrival marker.
///
/// Conservative and inclusive, so callers may drop wires whose sheet bounds do
/// not intersect this region before [`ArrivalMarkerPlan::new`] without changing
/// any marker.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MarkerRegion {
    pub min: Vec2,
    pub max: Vec2,
}

impl MarkerRegion {
    /// Base obstacle region around an input socket (`input ± MARKER_REACH`).
    pub fn for_input(input: Vec2) -> Self {
        Self { min: input - MARKER_REACH, max: input + MARKER_REACH }
    }

    /// Bounded lower-left single-pass scan region for a rising return fan
    /// ending at `input`, retaining candidate obstacles past [`MARKER_REACH`]
    /// until the exact fan corridor is known.
    fn for_fan_scan(input: Vec2) -> Self {
        Self {
            min: Vec2::new(input.x - MARKER_FAN_SCAN_REACH, input.y - MARKER_REACH),
            max: Vec2::new(input.x + MARKER_REACH, input.y + MARKER_FAN_SCAN_REACH),
        }
    }

    fn include_region(&mut self, other: Self) {
        self.min = self.min.min(other.min);
        self.max = self.max.max(other.max);
    }

    /// Expand this region to include the rising-lane slide corridor of `route`
    /// when it rises into `input` (including near-coincident sibling endpoints).
    pub fn include_route(&mut self, input: Vec2, route: &[Vec2]) {
        if let Some(&last) = route.last()
            && same_input_end(last, input)
            && let Some(lane) = rising_lane(route, last)
        {
            self.include_region(lane.corridor());
        }
    }

    /// Whether a wire or segment with sheet bounds `min..=max` may affect a
    /// marker in this region.
    pub fn may_intersect(self, min: Vec2, max: Vec2) -> bool {
        min.cmple(self.max).all() && max.cmpge(self.min).all()
    }
}

/// Whether a wire with sheet bounds `min..=max` can affect the marker of the
/// input at `input`. Conservative and inclusive, so callers may drop wires that
/// fail before [`ArrivalMarkerPlan::new`] without changing any marker. Wires
/// ending at the input always pass, which keeps edge rank and sibling lanes.
///
/// For dense rising return fans extending past [`MARKER_REACH`], build a
/// [`MarkerRegion`] via [`MarkerRegion::for_input`] and
/// [`MarkerRegion::include_route`] for sibling routes.
pub fn marker_may_intersect(input: Vec2, min: Vec2, max: Vec2) -> bool {
    MarkerRegion::for_input(input).may_intersect(min, max)
}

fn effective_marker_scale(scale: f32) -> f32 {
    if scale.is_finite() && scale > 0. { scale.clamp(MARKER_MIN_SCALE, 1.) } else { 1. }
}

/// Sheet distance that shows as [`MARKER_GAP`] screen points at `eff`.
fn marker_gap(eff: f32) -> f32 {
    MARKER_GAP / eff + 0.02
}

/// Spacing between markers on neighbouring rising lanes. Spreading starts
/// right below 1x (17.5 < the 18-unit lane step keeps 1x in place), so coarse
/// zoom steps never jump far.
fn lane_gap(eff: f32) -> f32 {
    marker_gap(eff).max(17.5 + 26. * (1. - eff))
}

fn strict_rises(end: Vec2, a: Vec2, b: Vec2) -> bool {
    b.x < end.x && b.y > end.y && (a.x - b.x).abs() < 0.01 && a.y - b.y > 0.01
}

fn tilted_rises(end: Vec2, a: Vec2, b: Vec2) -> bool {
    let dy = a.y - b.y;
    b.x < end.x && b.y > end.y && dy > 0.01 && (a.x - b.x).abs() <= dy * 0.25
}

#[derive(Clone, Copy, Debug)]
struct RisingLane {
    top: Vec2,
    down_dir: Vec2,
    preferred: Vec2,
    avail_drop: f32,
}

impl RisingLane {
    fn from_segment(bottom: Vec2, top: Vec2) -> Self {
        let delta = bottom - top;
        let run = delta.length();
        let down_dir = if run > 0. { delta / run } else { Vec2::Y };
        let pad = 12.0_f32.min(run * 0.5);
        Self {
            top,
            down_dir,
            preferred: top + down_dir * pad,
            avail_drop: (run - 2. * pad).max(0.),
        }
    }

    fn at_drop(self, drop: f32) -> Vec2 {
        self.preferred + self.down_dir * drop.clamp(0., self.avail_drop)
    }

    /// Sheet-space obstacle region covering every segment that can affect
    /// [`Slide::new`] along this lane's stagger span.
    fn corridor(self) -> MarkerRegion {
        let end = self.at_drop(self.avail_drop.min(MARKER_MAX_VERTICAL_STAGGER_SCREEN));
        MarkerRegion {
            min: self.preferred.min(end) - MARKER_OBSTACLE_MARGIN,
            max: self.preferred.max(end) + MARKER_OBSTACLE_MARGIN,
        }
    }
}

fn fan_corridor(end: Vec2, lanes: impl IntoIterator<Item = RisingLane>) -> MarkerRegion {
    let mut region = MarkerRegion::for_input(end);
    for lane in lanes {
        region.include_region(lane.corridor());
    }
    region
}

/// The run that rises into `end` from its lower left: the last vertical one,
/// else (under tilt) the longest nearly vertical one. Rejected when the path
/// strays from the input after it; the fan decides how far its top may be.
fn rising_lane(path: &[Vec2], end: Vec2) -> Option<RisingLane> {
    if path.first()?.x <= end.x {
        return None;
    }
    let mut strict = None;
    let mut tilted: Option<(f32, usize)> = None;
    for (i, pair) in path.windows(2).enumerate() {
        if strict_rises(end, pair[0], pair[1]) {
            strict = Some(i);
        } else if tilted_rises(end, pair[0], pair[1]) {
            let d2 = pair[0].distance_squared(pair[1]);
            if tilted.is_none_or(|(best, _)| d2 >= best) {
                tilted = Some((d2, i));
            }
        }
    }
    let i = strict.or(tilted.map(|(_, i)| i))?;
    let reach = path[i + 1].distance(end);
    let cap = reach.max(MARKER_RADIUS) + 16.;
    path[i + 1..].iter().all(|p| p.distance(end) <= cap).then(|| RisingLane::from_segment(path[i], path[i + 1]))
}

fn segments_in_region(points: &[Vec2], region: MarkerRegion) -> impl Iterator<Item = (Vec2, Vec2)> + '_ {
    points.windows(2).map(|s| (s[0], s[1])).filter(move |s| region.may_intersect(s.0.min(s.1), s.0.max(s.1)))
}

fn clearance(p: Vec2, obstacles: &[(Vec2, Vec2)]) -> f32 {
    obstacles.iter().map(|&(a, b)| segment_distance_squared(p, a, b)).fold(f32::INFINITY, f32::min).sqrt()
}

/// Where a marker sits along a track `t` in `0..=span` (0 = preferred) for
/// every gap up to the design gap.
///
/// At [`MARKER_DESIGN_SCALE`] the marker walks to the first clear spot (else
/// the clearest one), which fixes its side of every crossing. Zooming in slides
/// it back toward 0 while clear, but never into the nearest dip in clearance.
/// A flat or nearly flat stretch (a parallel wire) counts as the dip, so the
/// marker keeps its side of it instead of sweeping across at one zoom.
/// Samples are `(t, clearance)` with clearance rising at least
/// [`MARKER_MIN_SLIDE_SLOPE`] per unit `t`, so the position is continuous and
/// moves at a bounded rate.
#[derive(Clone, Debug)]
struct Slide(Vec<(f32, f32)>);

impl Slide {
    fn new(clear: impl Fn(f32) -> f32, span: f32) -> Self {
        let design = marker_gap(MARKER_DESIGN_SCALE);
        // Distance changes no faster than the walk, so stepping by the
        // shortfall never skips a clear spot.
        let (mut best, mut t) = ((0., f32::NEG_INFINITY), 0.);
        let far = loop {
            let c = clear(t);
            if c >= design {
                break (t, c);
            }
            if c > best.1 {
                best = (t, c);
            }
            if t >= span {
                break best;
            }
            t = (t + (design - c).clamp(0.5, 4.)).min(span);
        };
        let mut samples = vec![far];
        let mut t = far.0;
        while t > 0. {
            let (prev_t, prev_c) = samples[samples.len() - 1];
            t = (t - 1.).max(0.);
            let c = clear(t);
            if c > prev_c - MARKER_MIN_SLIDE_SLOPE * (prev_t - t) {
                break;
            }
            samples.push((t, c));
        }
        samples.reverse();
        Self(samples)
    }

    fn at_gap(&self, gap: f32) -> f32 {
        let s = &self.0;
        // Clearance strictly rises along the samples (see `new`), so the
        // first sample that clears `gap` is a binary search away.
        match s.partition_point(|&(_, c)| c < gap) {
            i if i == s.len() => s[i - 1].0,
            0 => s[0].0,
            i => {
                let ((t0, c0), (t1, c1)) = (s[i - 1], s[i]);
                t0 + (t1 - t0) * ((gap - c0) / (c1 - c0))
            }
        }
    }

    fn clears(&self, gap: f32) -> bool {
        self.0[self.0.len() - 1].1 >= gap
    }
}

#[derive(Clone, Debug)]
enum Placement {
    Fixed,
    /// The approach from `preferred` back toward the input circle. `stack`
    /// holds the edge rank when no spot clears other wires at 1x.
    General { points: Vec<Vec2>, lengths: Vec<f32>, preferred: f32, span: f32, slide: Slide, stack: Option<usize> },
    /// Rising lanes into this input in stagger order; ours is last. Below
    /// zoom `fit` the fan keeps its layout there (see [`fan_fit_scale`]).
    Rising { lanes: Vec<(RisingLane, Slide)>, fit: f32 },
}

/// Precomputed sheet-space marker placement for [`arrival_marker_at_scale`].
///
/// Build once per wire geometry; [`Self::at_scale`] never scans wires again.
/// Every placement is continuous in zoom and fixed at and above 1x.
#[derive(Clone, Debug)]
pub struct ArrivalMarkerPlan {
    anchor_1x: Vec2,
    placement: Placement,
}

impl ArrivalMarkerPlan {
    pub fn new<'a, T: 'a>(
        key: &str,
        route: &[Vec2],
        wires: impl IntoIterator<Item = (&'a str, &'a [T])>,
        project: impl Fn(&T) -> Vec2,
    ) -> Self {
        let Some(&end) = route.last() else {
            return Self { anchor_1x: Vec2::ZERO, placement: Placement::Fixed };
        };
        let lengths = distances(route);
        if route.len() < 2 || lengths[route.len() - 1] <= 0. {
            return Self { anchor_1x: end, placement: Placement::Fixed };
        }
        let own_lane = rising_lane(route, end);
        // For ordinary routes the walk is already known. Keep sibling rank
        // independent of the obstacle filter, even on short final segments.
        let approach = own_lane.is_none().then(|| Approach::new(route, &lengths));
        let base_region = approach.as_ref().map_or_else(|| MarkerRegion::for_input(end), |a| a.region);
        let fan_scan = own_lane.map(|_| MarkerRegion::for_fan_scan(end));
        let mut rank = 0usize;
        let mut obstacles = Vec::new();
        let mut far_obstacles = Vec::new();
        let mut siblings: Vec<(&str, Vec<Vec2>)> = Vec::new();
        for (other, path) in wires {
            if other.is_empty() || other == key || path.len() < 2 {
                continue;
            }
            let first = project(&path[0]);
            let last = project(&path[path.len() - 1]);
            let same_end = same_input_end(last, end);
            if same_end && other < key {
                rank += 1;
            }
            let inner = path[1..path.len() - 1].iter().map(&project).chain([last]);
            if own_lane.is_some() && same_end && first.x > last.x {
                siblings.push((other, std::iter::once(first).chain(inner).collect()));
                continue;
            }
            let mut prev = first;
            for next in inner {
                let (lo, hi) = (prev.min(next), prev.max(next));
                if base_region.may_intersect(lo, hi) {
                    obstacles.push((prev, next));
                } else if fan_scan.is_some_and(|scan| scan.may_intersect(lo, hi)) {
                    far_obstacles.push((prev, next));
                }
                prev = next;
            }
        }

        let placement = 'place: {
            let Some(own_lane) = own_lane else {
                break 'place approach.expect("ordinary route").place(rank, &obstacles);
            };
            let mut lanes = vec![(key, own_lane, route)];
            let mut non_fan_siblings = Vec::new();
            for (other, points) in &siblings {
                let sibling_end = points[points.len() - 1];
                match rising_lane(points, sibling_end) {
                    Some(lane) => lanes.push((*other, lane, points.as_slice())),
                    None => non_fan_siblings.push(points.as_slice()),
                }
            }
            // A fan starts within the base radius and grows lane by lane, so
            // dense parallel returns all stagger while a lone distant bend or
            // a distant bundle falls back to the approach near the input.
            lanes.sort_by(|a, b| a.1.top.distance(end).total_cmp(&b.1.top.distance(end)).then(a.0.cmp(b.0)));
            let (mut joined, mut limit) = (0, MARKER_RISING_RADIUS);
            for (_, lane, _) in &lanes {
                let reach = lane.top.distance(end);
                if reach > limit {
                    break;
                }
                limit = limit.max(reach + MARKER_LANE_LINK);
                joined += 1;
            }
            let own_joined = lanes[..joined].iter().any(|l| l.0 == key);
            let (fan, rest) = lanes.split_at(if own_joined { joined } else { 0 });
            if !own_joined {
                for points in non_fan_siblings {
                    obstacles.extend(segments_in_region(points, base_region));
                }
                for &(name, _, path) in rest {
                    if name != key {
                        obstacles.extend(segments_in_region(path, base_region));
                    }
                }
                let approach = Approach::new(route, &lengths);
                obstacles.retain(|&(a, b)| approach.region.may_intersect(a.min(b), a.max(b)));
                break 'place approach.place(rank, &obstacles);
            }
            let corridor = fan_corridor(end, fan.iter().map(|&(_, lane, _)| lane));
            obstacles.extend(
                far_obstacles
                    .into_iter()
                    .filter(|&(a, b)| corridor.may_intersect(a.min(b), a.max(b))),
            );
            for points in non_fan_siblings {
                obstacles.extend(segments_in_region(points, corridor));
            }
            // Lanes outside our fan are ordinary wires.
            for &(name, _, path) in rest {
                if name != key {
                    obstacles.extend(segments_in_region(path, corridor));
                }
            }
            // Sibling lanes stagger instead of blocking each other.
            let mut lane_obstacles = Vec::new();
            let gap_1x = marker_gap(1.);
            let mut lanes: Vec<(f32, &str, RisingLane, Slide)> = fan.iter().map(|&(name, lane, _)| {
                let span = lane.avail_drop.min(MARKER_MAX_VERTICAL_STAGGER_SCREEN);
                let lane_region = lane.corridor();
                lane_obstacles.clear();
                lane_obstacles.extend(
                    obstacles.iter().copied().filter(|&(a, b)| lane_region.may_intersect(a.min(b), a.max(b))),
                );
                let slide = Slide::new(|d| clearance(lane.at_drop(d), &lane_obstacles), span);
                (lane.at_drop(slide.at_gap(gap_1x)).y, name, lane, slide)
            }).collect();
            lanes.sort_by(|a, b| a.0.total_cmp(&b.0).then(b.2.top.x.total_cmp(&a.2.top.x)).then(a.1.cmp(b.1)));
            let own = lanes.iter().position(|l| l.1 == key).unwrap_or(0);
            let mut lanes: Vec<(RisingLane, Slide)> = lanes.into_iter().map(|(_, _, lane, slide)| (lane, slide)).collect();
            // The whole fan, so every lane's plan agrees on it.
            let fit = fan_fit_scale(&lanes);
            lanes.truncate(own + 1);
            Placement::Rising { lanes, fit }
        };
        let mut plan = Self { anchor_1x: end, placement };
        plan.anchor_1x = plan.solve(1.);
        plan
    }

    /// The sheet-space anchor at zoom `scale`; the 1x anchor for `scale >= 1`.
    pub fn at_scale(&self, scale: f32) -> Vec2 {
        let eff = effective_marker_scale(scale);
        if eff >= 1. { self.anchor_1x } else { self.solve(eff) }
    }

    fn solve(&self, eff: f32) -> Vec2 {
        match &self.placement {
            Placement::Fixed => self.anchor_1x,
            Placement::General { points, lengths, preferred, span, slide, stack } => {
                let back = match stack {
                    // Wires that never separate: stack by edge order from the input circle.
                    Some(rank) => (span - *rank as f32 * marker_gap(eff)).max(0.),
                    None => slide.at_gap(marker_gap(eff)),
                };
                at_distance(points, lengths, preferred - back)
            }
            Placement::Rising { lanes, fit } => stagger(lanes, eff.max(*fit)),
        }
    }
}

/// Place lanes in order; return the last mark. Each lane drops no higher
/// than any earlier mark (so marks descend in order) and below every earlier
/// mark closer than [`lane_gap`] across. Every term is continuous in `eff`,
/// and while no lane falls short (see [`place`]), ordered marks keep the gap
/// pairwise.
fn stagger(lanes: &[(RisingLane, Slide)], eff: f32) -> Vec2 {
    let mut placed = Vec::with_capacity(lanes.len());
    place(lanes, eff, &mut placed, false);
    placed.last().copied().unwrap_or_default()
}

/// [`stagger`] into `placed`. Returns whether a lane lacked the drop its mark
/// needed (past its end or [`MARKER_MAX_VERTICAL_STAGGER_SCREEN`]); with
/// `until_short`, stops at the first such lane.
fn place(lanes: &[(RisingLane, Slide)], eff: f32, placed: &mut Vec<Vec2>, until_short: bool) -> bool {
    let (r, gap) = (lane_gap(eff), marker_gap(eff));
    let max_drop = MARKER_MAX_VERTICAL_STAGGER_SCREEN / eff;
    let mut short = false;
    placed.clear();
    for (lane, slide) in lanes {
        let drop = placed.iter().fold(slide.at_gap(gap), |drop, &p| {
            let u = lane.preferred - p;
            let along = u.dot(lane.down_dir);
            let across2 = (u.length_squared() - along * along).max(0.);
            drop.max((r * r - across2).max(0.).sqrt() - along)
        });
        if drop > lane.avail_drop.min(max_drop) + 1e-3 {
            if until_short {
                return true;
            }
            short = true;
        }
        placed.push(lane.at_drop(drop.min(max_drop)));
    }
    short
}

/// Fans whose fit scale was found last, by [`fan_key`]. Every lane's plan in
/// a fan searches the same fan; all but the first reuse the result.
const FAN_FITS_KEPT: usize = 8;

thread_local! {
    static FAN_FITS: std::cell::RefCell<std::collections::VecDeque<(Vec<u32>, f32)>> =
        const { std::cell::RefCell::new(std::collections::VecDeque::new()) };
}

/// Every input of [`search_fan_fit`], bit for bit.
fn fan_key(lanes: &[(RisingLane, Slide)]) -> Vec<u32> {
    let mut key = Vec::with_capacity(lanes.iter().map(|(_, slide)| 6 + 2 * slide.0.len()).sum());
    for (lane, slide) in lanes {
        key.extend([lane.down_dir.x, lane.down_dir.y, lane.preferred.x, lane.preferred.y, lane.avail_drop].map(f32::to_bits));
        key.push(slide.0.len() as u32);
        key.extend(slide.0.iter().flat_map(|&(t, c)| [t.to_bits(), c.to_bits()]));
    }
    key
}

/// The zoom below which a fan keeps its layout and shrinks with the zoom
/// instead of spreading further: the first one, coming from 1x, at which a
/// lane falls short of the drop its mark needs. A mark held at its lane's
/// end would let marks on longer lanes pass it, so receipts would swap order
/// and close in faster than the zoom.
fn fan_fit_scale(lanes: &[(RisingLane, Slide)]) -> f32 {
    // The first lane never falls short: with no earlier mark its drop is its
    // slide's, at most min(avail_drop, MARKER_MAX_VERTICAL_STAGGER_SCREEN),
    // and eff <= 1. A lone lane would walk the whole search to the minimum.
    if lanes.len() < 2 {
        return MARKER_MIN_SCALE;
    }
    let key = fan_key(lanes);
    if let Some(fit) = FAN_FITS.with_borrow(|fits| fits.iter().find(|(k, _)| *k == key).map(|&(_, fit)| fit)) {
        return fit;
    }
    let fit = search_fan_fit(lanes);
    FAN_FITS.with_borrow_mut(|fits| {
        if fits.len() == FAN_FITS_KEPT {
            fits.pop_front();
        }
        fits.push_back((key, fit));
    });
    fit
}

/// [`fan_fit_scale`] without its shortcuts: 5% steps from 1x find the first
/// shortfall, then bisection pins it. At most about 60 placements.
fn search_fan_fit(lanes: &[(RisingLane, Slide)]) -> f32 {
    let mut placed = Vec::with_capacity(lanes.len());
    let mut short = |eff: f32| place(lanes, eff, &mut placed, true);
    let mut fits = 1_f32;
    if short(fits) {
        return fits;
    }
    let mut falls_short = loop {
        let next = (fits * 0.95).max(MARKER_MIN_SCALE);
        if short(next) {
            break next;
        }
        if next <= MARKER_MIN_SCALE {
            return MARKER_MIN_SCALE;
        }
        fits = next;
    };
    for _ in 0..16 {
        let mid = 0.5 * (falls_short + fits);
        if short(mid) {
            falls_short = mid;
        } else {
            fits = mid;
        }
    }
    fits
}

/// The final walk before an input and the region that can affect it.
struct Approach {
    points: Vec<Vec2>,
    lengths: Vec<f32>,
    preferred: f32,
    span: f32,
    region: MarkerRegion,
}

impl Approach {
    fn new(route: &[Vec2], lengths: &[f32]) -> Self {
        let end = route[route.len() - 1];
        let total = lengths[route.len() - 1];
        let inset = 18.0_f32.min(total * 0.5);
        // Stay on the final approach. Stop at the first exit from the input
        // circle, even if a long detour later passes close to the port again.
        let mut limit = (total - MARKER_RADIUS * 1.5).max(inset);
        for (i, &point) in route.iter().enumerate().rev() {
            if lengths[i] <= limit && point.distance(end) <= MARKER_RADIUS {
                break;
            }
            if point.distance(end) > MARKER_RADIUS {
                let a = route[i + 1] - end;
                let v = (point - route[i + 1]).normalize_or_zero();
                let dot = a.dot(v);
                let inside = (dot * dot + MARKER_RADIUS * MARKER_RADIUS - a.length_squared()).max(0.).sqrt() - dot;
                limit = limit.max(lengths[i + 1] - inside + 0.01);
                break;
            }
        }
        let preferred = total - inset;
        let start = limit.min(preferred);
        let first = lengths.partition_point(|&d| d < start).saturating_sub(1);
        let last = lengths.partition_point(|&d| d < preferred).min(route.len() - 1);
        let base = lengths[first];
        let points = route[first..=last].to_vec();
        let lengths: Vec<f32> = lengths[first..=last].iter().map(|&d| d - base).collect();
        let (preferred, span) = (preferred - base, preferred - start);
        let at = |back| at_distance(&points, &lengths, preferred - back);
        // Once the final approach is known, only obstacles near that walk can
        // affect a slide. Clip its two end segments at the actual walk limits.
        // Include every interior bend and the same margin as a rising lane.
        let (a, b) = (at(0.), at(span));
        let mut region = MarkerRegion { min: a.min(b), max: a.max(b) };
        for &point in points.iter().skip(1).take(points.len().saturating_sub(2)) {
            region.min = region.min.min(point);
            region.max = region.max.max(point);
        }
        region.min -= Vec2::splat(MARKER_OBSTACLE_MARGIN);
        region.max += Vec2::splat(MARKER_OBSTACLE_MARGIN);
        Self { points, lengths, preferred, span, region }
    }

    fn place(self, rank: usize, obstacles: &[(Vec2, Vec2)]) -> Placement {
        let Self { points, lengths, preferred, span, .. } = self;
        let slide = Slide::new(
            |back| clearance(at_distance(&points, &lengths, preferred - back), obstacles),
            span,
        );
        let stack = (!slide.clears(marker_gap(1.))).then_some(rank);
        Placement::General { points, lengths, preferred, span, slide, stack }
    }
}

/// Pick one 1x sheet-space anchor for the received dot, queue hit and receipt tick.
/// Callers supply the 1x polylines, including wires to unrelated ports.
pub fn arrival_marker<'a, T: 'a>(
    key: &str,
    route: &[Vec2],
    wires: impl IntoIterator<Item = (&'a str, &'a [T])>,
    project: impl Fn(&T) -> Vec2,
) -> Vec2 {
    arrival_marker_at_scale(key, route, wires, project, 1.)
}

/// Pick one sheet-space anchor for the received dot, queue hit and receipt tick
/// at zoom `scale` (screen points per sheet unit).
///
/// Callers supply unprojected sheet-space polylines. At and above 1x the
/// anchor is fixed in sheet space. Below 1x it keeps [`MARKER_GAP`] screen
/// points from other wires down to [`MARKER_DESIGN_SCALE`], on the side of each
/// crossing chosen there, and parallel rising lanes spread continuously until
/// one runs out of room; below that zoom the fan keeps its sheet layout.
pub fn arrival_marker_at_scale<'a, T: 'a>(
    key: &str,
    route: &[Vec2],
    wires: impl IntoIterator<Item = (&'a str, &'a [T])>,
    project: impl Fn(&T) -> Vec2,
    scale: f32,
) -> Vec2 {
    ArrivalMarkerPlan::new(key, route, wires, project).at_scale(scale)
}

pub fn at_distance(points: &[Vec2], lengths: &[f32], distance: f32) -> Vec2 {
    at_distance_mapped(points, lengths, distance, |p| *p)
}

/// Sample frontend-owned points without copying the whole curve across an adapter.
/// Only the one or two points needed for interpolation are converted.
pub fn at_distance_mapped<T>(
    points: &[T],
    lengths: &[f32],
    distance: f32,
    convert: impl Fn(&T) -> Vec2,
) -> Vec2 {
    let Some(first) = points.first() else {
        return Vec2::ZERO;
    };
    if distance <= 0. || points.len() == 1 || lengths.len() != points.len() {
        return convert(first);
    }
    if distance >= *lengths.last().unwrap() {
        return convert(points.last().unwrap());
    }
    let index = lengths
        .partition_point(|length| *length < distance)
        .max(1)
        .min(points.len() - 1);
    let span = lengths[index] - lengths[index - 1];
    convert(&points[index - 1]).lerp(
        convert(&points[index]),
        if span > 0. {
            (distance - lengths[index - 1]) / span
        } else {
            0.
        },
    )
}

pub fn path_arrow(points: &[Vec2], fraction: f32) -> Vec<Vec2> {
    let lengths = distances(points);
    let total = *lengths.last().unwrap_or(&0.);
    if points.len() < 2 || total < 1. {
        return vec![];
    }
    let distance = total * fraction;
    let tip = at_distance(points, &lengths, distance);
    let direction = (at_distance(points, &lengths, (distance + 2.).min(total))
        - at_distance(points, &lengths, (distance - 2.).max(0.)))
    .normalize_or_zero();
    let normal = Vec2::new(-direction.y, direction.x);
    vec![
        tip + direction * 5.,
        tip - direction * 5. + normal * 4.,
        tip - direction * 5. - normal * 4.,
    ]
}

#[cfg(test)]
mod adapter_tests {
    use super::*;
    #[test]
    fn nearest_socket_resolves_overlapping_rows_with_a_strict_radius_and_stable_ties() {
        let rows = [("send", Vec2::ZERO), ("turn_completed", Vec2::new(0., 28.))];
        assert_eq!(nearest_socket(Vec2::new(0., 18.), rows), Some("turn_completed"));
        assert_eq!(nearest_socket(Vec2::new(0., 10.), rows), Some("send"));
        assert_eq!(nearest_socket(Vec2::new(0., 14.), rows), Some("send"));
        assert_eq!(nearest_socket(Vec2::new(0., 14.), rows.into_iter().rev()), Some("turn_completed"));
        assert_eq!(nearest_socket(Vec2::new(24., 0.), rows), None);
        assert_eq!(nearest_socket(Vec2::ZERO, [(1, Vec2::NAN), (2, Vec2::X)]), Some(2));
        assert_eq!(nearest_socket::<usize>(Vec2::ZERO, []), None);
    }

    #[test]
    fn clipped_marker_corridors_match_a_full_obstacle_scan_at_every_zoom_step() {
        let v = Vec2::new;
        let routes = [
            vec![v(-900., 0.), Vec2::ZERO],
            vec![v(-500., 0.), v(-95., 0.), v(-95., 82.), v(-20., 82.), v(-20., 0.), Vec2::ZERO],
            vec![v(-80., 65.), v(-80., 65.), v(-10., 0.), Vec2::ZERO],
            vec![v(-5., 0.), Vec2::ZERO],
        ];
        for route in routes {
            for offset in [-320., -170., -104., -82., -41., -18., 0., 23., 48., 85., 250.] {
                let obstacles = vec![
                    (v(offset, -800.), v(offset, 800.)),
                    (v(450., 90.), v(-400., 90.)),
                    (v(0., -170.), v(0., -170.)),
                    (v(70., 0.), Vec2::ZERO),
                    (v(0., -70.), Vec2::ZERO),
                ];
                let paths: Vec<_> = obstacles.iter().map(|&(a, b)| [a, b]).collect();
                let wires = ["a", "b", "c", "d", "e"].into_iter()
                    .zip(paths.iter().map(|path| path.as_slice()));
                let plan = ArrivalMarkerPlan::new("main", &route, wires, |p| *p);
                let Placement::General { points, lengths, preferred, span, slide, stack } = plan.placement
                else { unreachable!() };
                let full = Slide::new(
                    |back| clearance(at_distance(&points, &lengths, preferred - back), &obstacles),
                    span,
                );
                assert_eq!(stack, (!full.clears(marker_gap(1.))).then_some(2));
                for step in 10..=100 {
                    let gap = marker_gap(step as f32 / 100.);
                    assert_eq!(slide.at_gap(gap), full.at_gap(gap), "{route:?}, {offset}, {step}");
                }
            }
        }
    }

    #[test]
    fn arrival_markers_follow_the_bend_until_incoming_wires_separate() {
        let a = vec![Vec2::new(-40., 100.), Vec2::new(-40., 40.), Vec2::ZERO];
        let b = vec![Vec2::new(-80., 100.), Vec2::new(-80., 60.), a[1], Vec2::ZERO];
        let paths = [("a", a.as_slice()), ("b", b.as_slice())];
        let dot = arrival_marker("a", &a, paths, |p| *p);
        let tick = arrival_marker("b", &b, paths, |p| *p);
        assert!(dot.distance(tick) >= 16.);
        assert!(b.windows(2).all(|p| distance_to_segment(dot, p[0], p[1]) >= 16.));
        assert!(a.windows(2).all(|p| distance_to_segment(tick, p[0], p[1]) >= 16.));
        let bundled = [("a", a.as_slice()), ("b", a.as_slice())];
        assert_ne!(arrival_marker("a", &a, bundled, |p| *p), arrival_marker("b", &a, bundled, |p| *p));
        assert_eq!(arrival_marker("x", &[Vec2::ZERO, Vec2::X], [], |p: &Vec2| *p), Vec2::X * 0.5);
    }

    #[test]
    fn a_return_wire_bends_continuously_as_its_input_nears_the_across_run() {
        // Zooming moves a low input socket of a short pane (`port_row_pitch`)
        // through the height where its up run vanishes: 300 - 56 = 244.
        let wire = |y: f32| return_route(Vec2::new(600., 50.), Vec2::new(100., y), 300., 40., 40.);
        let mut previous = wire(230.).last;
        for step in 1..=160 {
            let y = 230. + step as f32 * 0.125;
            let last = wire(y).last;
            for (was, now) in previous.iter().zip(&last) {
                assert!(was.distance(*now) < 1., "the curve jumped at y = {y}: {previous:?} -> {last:?}");
            }
            previous = last;
        }
        // A full up run still leaves straight up; none leaves along the across run.
        let full = wire(100.).last;
        assert!((full[1].x - full[0].x).abs() < 0.001 && full[1].y < full[0].y);
        let none = wire(260.).last;
        assert!((none[1].y - none[0].y).abs() < 0.001 && none[1].x < none[0].x);
    }

    #[test]
    fn arrival_marker_precedes_the_feedback_curve_and_avoids_unrelated_paths() {
        let wire = return_route(Vec2::new(300., 50.), Vec2::new(100., 50.), 250., 40., 40.);
        let mark = arrival_marker("loop", &wire.points, [], |p: &Vec2| *p);
        assert!(mark.distance(Vec2::new(60., 118.)) < 0.01);
        let crossing = [mark - Vec2::X * 40., mark + Vec2::X * 40.];
        let moved = arrival_marker("loop", &wire.points, [("other", crossing.as_slice())], |p| *p);
        assert!(distance_to_segment(moved, crossing[0], crossing[1]) >= 16.);
        let straight = [Vec2::ZERO, Vec2::X * 100.];
        assert_eq!(arrival_marker("a", &straight, [], |p: &Vec2| *p), Vec2::X * 82.);
    }

    #[test]
    fn tight_feedback_lanes_keep_marks_near_the_final_bend_at_half_zoom() {
        let routes = [40., 58., 76., 94.].map(|up| {
            let wire = return_route(Vec2::new(600., 50.), Vec2::new(100., 50.), 300. + up, 40., up);
            let points = wire.points.iter().map(|p| *p * 0.5).collect::<Vec<_>>();
            (points, Vec2::new(100. - up, 50. + up.max(56.)) * 0.5)
        });
        let keys = ["a", "b", "c", "d"];
        let mut marks = Vec::new();
        for (key, (route, bend)) in keys.into_iter().zip(&routes) {
            let paths = keys.into_iter().zip(routes.iter().map(|(p, _)| p.as_slice()));
            let mark = arrival_marker(key, route, paths, |p| *p);
            assert!(marks.iter().all(|&other| mark.distance(other) >= 16.), "{marks:?} {mark:?}");
            marks.push(mark);
            assert!((mark.x - bend.x).abs() < 0.01, "{key} {mark:?}");
            assert!((11.99..=48.01).contains(&(mark.y - bend.y)), "{key} {mark:?}");
        }
    }

    #[test]
    fn flat_and_nearly_flat_parallel_wires_keep_one_side_across_zoom() {
        let path = [Vec2::new(-500., 0.), Vec2::ZERO];
        let flat = [Vec2::new(-100., 22.), Vec2::new(0., 22.)];
        let noisy = [Vec2::new(-100., 22.01), Vec2::new(0., 21.99)];
        let mut scales = vec![0.4_f32];
        while scales[scales.len() - 1] < 6. {
            scales.push(scales[scales.len() - 1] * 1.05);
        }
        for other in [flat, noisy] {
            let marks: Vec<Vec2> = scales.iter()
                .map(|&s| arrival_marker_at_scale("a", &path, [("b", other.as_slice())], |p| *p, s))
                .collect();
            for (i, (&s, &m)) in scales.iter().zip(&marks).enumerate() {
                assert!(m.x <= -100., "{s}x entered the parallel stretch: {m:?}");
                assert!(distance_to_segment(m, other[0], other[1]) * s >= 15.5, "{s}x overlapped: {m:?}");
                if i > 0 {
                    let step = m.distance(marks[i - 1]) * scales[i - 1];
                    assert!(step <= 8., "{s}x jumped {step}px: {:?} -> {m:?}", marks[i - 1]);
                }
            }
        }
    }

    #[test]
    fn marker_bounds_filter_is_inclusive_and_never_changes_the_marker() {
        let input = Vec2::new(100., 50.);
        let reach = Vec2::splat(MARKER_REACH);
        assert!(marker_may_intersect(input, input + reach, input + reach * 2.));
        assert!(marker_may_intersect(input, input - reach * 2., input - reach));
        assert!(!marker_may_intersect(input, input + reach + Vec2::X * 0.01, input + reach * 2.));
        assert!(!marker_may_intersect(input, input - reach * 2., input - reach - Vec2::Y * 0.01));
        // A long crossing has distant endpoints but bounds spanning the input.
        let crossing = [Vec2::new(-2000., 60.), Vec2::new(2000., 60.)];
        assert!(marker_may_intersect(input, crossing[0].min(crossing[1]), crossing[0].max(crossing[1])));

        let route = automatic_route(Vec2::new(-200., 50.), input, 200., Lanes::default()).points;
        let sibling = automatic_route(Vec2::new(-200., 58.), input, 200., Lanes::default()).points;
        let far = [Vec2::new(1000., 1000.), Vec2::new(1200., 1000.)];
        let wires = [("b", sibling.as_slice()), ("c", crossing.as_slice()), ("d", far.as_slice())];
        let bounds = |p: &[Vec2]| p.iter().fold((Vec2::INFINITY, Vec2::NEG_INFINITY), |(lo, hi), &q| (lo.min(q), hi.max(q)));
        let kept: Vec<(&str, &[Vec2])> = wires.iter().copied().filter(|(_, p)| {
            let (lo, hi) = bounds(p);
            marker_may_intersect(input, lo, hi)
        }).collect();
        assert_eq!(kept.iter().map(|w| w.0).collect::<Vec<_>>(), ["b", "c"]);
        for scale in [0.4, 1., 4.6] {
            let all = arrival_marker_at_scale("a", &route, wires, |p| *p, scale);
            assert_eq!(arrival_marker_at_scale("a", &route, kept.iter().copied(), |p| *p, scale), all, "{scale}x");
        }
    }

    #[test]
    fn dense_return_fans_keep_every_lane_past_the_base_radius() {
        for n in [9_usize, 10, 12] {
            let ups: Vec<f32> = (0..n).map(|i| 40. + 18. * i as f32).collect();
            let keys: Vec<String> = (0..n).map(|i| format!("w{i:02}")).collect();
            let routes: Vec<Vec<Vec2>> = ups.iter()
                .map(|&up| return_route(Vec2::new(500. + up, 0.), Vec2::ZERO, 400. + up, 40., up).points)
                .collect();
            let (mut scale, mut prev) = (0.45_f32, None::<Vec<Vec2>>);
            while scale <= 6. {
                let marks: Vec<Vec2> = (0..n).map(|i| {
                    let wires = keys.iter().map(String::as_str).zip(routes.iter().map(Vec::as_slice));
                    arrival_marker_at_scale(&keys[i], &routes[i], wires, |p| *p, scale)
                }).collect();
                for i in 0..n {
                    assert!((marks[i].x + ups[i]).abs() < 0.05, "n={n} lane {i} left its run at {scale}x: {:?}", marks[i]);
                    for j in i + 1..n {
                        let gap = marks[i].distance(marks[j]) * scale;
                        assert!(gap >= 15.5, "n={n} lanes {i}/{j} {gap}px apart at {scale}x");
                    }
                    // Outer lanes carry the spacing of every inner lane, so a
                    // 5% zoom step may move them a little more than 8 px.
                    if let Some(prev) = &prev {
                        let step = prev[i].distance(marks[i]) * scale / 1.05;
                        assert!(step <= 12., "n={n} lane {i} jumped {step}px at {scale}x");
                    }
                }
                prev = Some(marks);
                scale *= 1.05;
            }
        }
    }

    /// Lanes run out of room as a fan spreads below 1x. A mark used to stop at
    /// its lane's end while marks on longer lanes passed it, so receipts swapped
    /// order (return depths need not follow lane order) and closed in faster
    /// than the zoom. Below the zoom where the first lane runs out, the fan
    /// keeps its sheet layout down to 0.05x.
    #[test]
    fn short_return_lanes_keep_their_order_and_layout_down_to_a_twentieth() {
        let ups = [40., 58., 76., 94., 112.];
        let keys = ["a", "b", "c", "d", "e"];
        let fans = [
            ("out of order", [3., 0., 4., 1., 2.].map(|k| 250. + 18. * k)),
            ("in order", [0., 1., 2., 3., 4.].map(|k| 250. + 18. * k)),
            ("long", ups.map(|up| 410. + up)),
        ];
        let mut scales = vec![1.2_f32];
        while scales[scales.len() - 1] > 0.05 {
            scales.push((scales[scales.len() - 1] / 1.05).max(0.05));
        }
        for (name, depths) in fans {
            // Each route with its lane's first and last mark positions.
            let routes: Vec<(Vec<Vec2>, Vec2, f32)> = ups.iter().zip(depths).map(|(&up, depth)| {
                let wire = return_route(Vec2::new(600., 50.), Vec2::new(100., 50.), depth, 40., up);
                (wire.points, Vec2::new(100. - up, 50. + up.max(56.) + 12.), depth - 16. - 12.)
            }).collect();
            let plans: Vec<ArrivalMarkerPlan> = keys.iter().zip(&routes).map(|(&key, (route, _, _))| {
                let paths = keys.into_iter().zip(routes.iter().map(|(p, _, _)| p.as_slice()));
                ArrivalMarkerPlan::new(key, route, paths, |p| *p)
            }).collect();
            let mut prev: Option<(f32, Vec<Vec2>, f32)> = None;
            for &scale in &scales {
                let marks: Vec<Vec2> = plans.iter().map(|plan| plan.at_scale(scale)).collect();
                for (i, (&m, (_, first, last))) in marks.iter().zip(&routes).enumerate() {
                    assert!(
                        (m.x - first.x).abs() < 0.01 && m.y >= first.y - 0.01 && m.y <= last + 0.01,
                        "{name}: lane {i} left its run at {scale}x: {m:?} ({first:?}..{last})"
                    );
                }
                assert!(marks.windows(2).all(|w| w[0].y <= w[1].y + 1e-3), "{name}: receipts swapped order at {scale}x: {marks:?}");
                let gap = (0..marks.len())
                    .flat_map(|i| (i + 1..marks.len()).map(move |j| (i, j)))
                    .map(|(i, j)| marks[i].distance(marks[j]))
                    .fold(f32::INFINITY, f32::min);
                if scale >= 0.45 {
                    assert!(gap * scale >= 15.5, "{name}: marks {}px apart at {scale}x", gap * scale);
                }
                if let Some((prev_scale, prev_marks, prev_gap)) = &prev {
                    // On the sheet, marks never close in as the zoom falls, so
                    // on screen they close in no faster than the zoom.
                    assert!(gap >= prev_gap - 1e-3, "{name}: marks closed in on the sheet at {scale}x: {gap} < {prev_gap}");
                    let jump = prev_marks.iter().zip(&marks).map(|(p, m)| p.distance(*m)).fold(0., f32::max) * prev_scale;
                    assert!(jump <= 12., "{name}: a mark jumped {jump}px at {scale}x");
                }
                prev = Some((scale, marks, gap));
            }
        }
    }

    /// The plan-time shortcuts return what the full search does: the slide's
    /// binary search, a lone lane, and fits reused across a fan's plans,
    /// including after other fans and evictions.
    #[test]
    fn fan_fit_shortcuts_and_the_slide_lookup_match_the_full_search() {
        let slide = Slide::new(|t| (t - 10.).abs(), 120.);
        assert!(slide.0.len() > 20 && slide.0.windows(2).all(|w| w[0].1 < w[1].1), "{slide:?}");
        let linear = |gap: f32| {
            let s = &slide.0;
            match s.iter().position(|&(_, c)| c >= gap) {
                None => s[s.len() - 1].0,
                Some(0) => s[0].0,
                Some(i) => {
                    let ((t0, c0), (t1, c1)) = (s[i - 1], s[i]);
                    t0 + (t1 - t0) * ((gap - c0) / (c1 - c0))
                }
            }
        };
        for k in 0..200 {
            let gap = k as f32 * 0.37;
            assert_eq!(slide.at_gap(gap).to_bits(), linear(gap).to_bits(), "gap {gap}");
        }

        let ups = [40., 58., 76., 94., 112.];
        let keys = ["a", "b", "c", "d", "e"];
        // Every plan of a fan, by its depths; the plan with the whole fan
        // checks the search.
        let fan = |depths: [f32; 5], count: usize| -> Vec<(f32, f32)> {
            let routes: Vec<Vec<Vec2>> = ups.iter().zip(depths).take(count)
                .map(|(&up, depth)| return_route(Vec2::new(600., 50.), Vec2::new(100., 50.), depth, 40., up).points)
                .collect();
            let plans: Vec<ArrivalMarkerPlan> = keys.iter().zip(&routes).map(|(&key, route)| {
                ArrivalMarkerPlan::new(key, route, keys.into_iter().zip(routes.iter().map(Vec::as_slice)), |p| *p)
            }).collect();
            let full = plans.iter().find_map(|plan| match &plan.placement {
                Placement::Rising { lanes, .. } if lanes.len() == count => Some(search_fan_fit(lanes)),
                _ => None,
            }).expect("one plan holds the whole fan");
            plans.iter().map(|plan| match &plan.placement {
                Placement::Rising { fit, .. } => (*fit, full),
                other => panic!("not a rising lane: {other:?}"),
            }).collect()
        };
        let out_of_order = [3., 0., 4., 1., 2.].map(|k| 250. + 18. * k);
        let fits = fan(out_of_order, 5);
        assert!(fits[0].1 > MARKER_MIN_SCALE, "the fixture's lanes fall short: {fits:?}");
        let mut fans: Vec<[f32; 5]> = (0..10).map(|k| out_of_order.map(|d| d + 6. * k as f32)).collect();
        fans.push(out_of_order);
        for depths in fans {
            for (fit, full) in fan(depths, 5) {
                assert_eq!(fit.to_bits(), full.to_bits(), "{depths:?}: a plan's fit {fit} differs from the search {full}");
            }
            assert_eq!(fan(depths, 1), [(MARKER_MIN_SCALE, MARKER_MIN_SCALE)], "{depths:?}: a lone lane never falls short");
        }
    }

    #[test]
    fn nearest_sufficient_gap_wins_even_if_the_route_opens_up_later() {
        let straight = [Vec2::new(-1000., 0.), Vec2::ZERO];
        let crossing = [Vec2::new(-19., -80.), Vec2::new(-19., 80.)];
        let mark = arrival_marker("a", &straight, [("b", crossing.as_slice())], |p| *p);
        assert!((35.0..=35.5).contains(&mark.length()), "{mark:?}");
        let wire = return_route(Vec2::new(300., 50.), Vec2::new(100., 50.), 250., 40., 40.);
        let crossing = [Vec2::new(30., 119.), Vec2::new(90., 119.)];
        let mark = arrival_marker("a", &wire.points, [("b", crossing.as_slice())], |p| *p);
        assert!((135.0..=135.5).contains(&mark.y), "{mark:?}");
    }

    #[test]
    fn distant_bends_and_long_shared_trunks_never_take_receipts_away_from_the_input() {
        let wire = return_route(Vec2::new(800., 50.), Vec2::ZERO, 1500., 80., 400.);
        let straight = [Vec2::new(-2000., 0.), Vec2::ZERO];
        for path in [wire.points.as_slice(), straight.as_slice()] {
            let bundled = [("a", path); 30];
            let mark = arrival_marker("z", path, bundled, |p| *p);
            assert!(mark.length() <= 144., "{mark:?}");
        }
        // A parallel wire peels away gradually. The clearest permitted
        // position is at the boundary, well before full separation.
        let other = [Vec2::new(-2000., 100.), Vec2::ZERO];
        let mark = arrival_marker("x", &straight, [("y", other.as_slice())], |p| *p);
        assert!((143.9..=144.).contains(&mark.length()), "{mark:?}");
    }

    #[test]
    fn arrival_marker_at_scale_pins_vertical_lanes_at_high_zoom_including_fifth_plus() {
        let ups = [40., 58., 76., 94., 112., 130.];
        let keys = ["a", "b", "c", "d", "e", "f"];
        let routes = ups.map(|up| {
            let wire = return_route(Vec2::new(600., 50.), Vec2::new(100., 50.), 320. + up, 40., up);
            let bend = Vec2::new(100. - up, 50. + up.max(56.));
            (wire.points, bend)
        });
        let base: Vec<Vec2> = keys.iter().zip(&routes).map(|(&key, (route, bend))| {
            let paths = keys.into_iter().zip(routes.iter().map(|(p, _)| p.as_slice()));
            let mark = arrival_marker_at_scale(key, route, paths, |p| *p, 1.0);
            assert!((mark.x - bend.x).abs() < 0.01, "{key} left vertical lane: {mark:?} vs {bend:?}");
            assert!((mark.y - (bend.y + 12.)).abs() < 0.01, "{key} unexpected 1x drop: {mark:?}");
            mark
        }).collect();

        for scale in [1.0, 1.5, 2.5, 4.6, 6.0] {
            let marks: Vec<Vec2> = keys.iter().zip(&routes).map(|(&key, (route, _))| {
                let paths = keys.into_iter().zip(routes.iter().map(|(p, _)| p.as_slice()));
                arrival_marker_at_scale(key, route, paths, |p| *p, scale)
            }).collect();
            assert_eq!(marks, base, "zoom {scale} must keep exact 1x sheet anchor");
            for i in 0..marks.len() {
                for j in (i + 1)..marks.len() {
                    let screen_sep = marks[i].distance(marks[j]) * scale;
                    assert!(screen_sep >= 16., "overlap at {scale}x: {i} vs {j} = {screen_sep}");
                }
            }
        }
    }

    #[test]
    fn arrival_marker_at_scale_zoom_sweep_is_continuous_separated_and_rank_stable() {
        let ups = [40., 58., 76., 94., 112.];
        let keys = ["a", "b", "c", "d", "e"];
        let routes = ups.map(|up| {
            let wire = return_route(Vec2::new(600., 50.), Vec2::new(100., 50.), 360. + up, 40., up);
            let bend = Vec2::new(100. - up, 50. + up.max(56.));
            let bottom_y = 360. + up - 16.;
            (wire.points, bend, bottom_y)
        });
        let plans: Vec<ArrivalMarkerPlan> = keys.iter().zip(&routes).map(|(&key, (route, _, _))| {
            let paths = keys.into_iter().zip(routes.iter().map(|(p, _, _)| p.as_slice()));
            ArrivalMarkerPlan::new(key, route, paths, |p| *p)
        }).collect();

        let mut scales: Vec<f32> = (8..=24).map(|k| k as f32 * 0.05).collect(); // 0.40..=1.20
        scales.extend([1.5, 2.5, 4.6, 6.0]);
        let mut prev: Option<(f32, Vec<Vec2>)> = None;
        for scale in scales {
            let marks: Vec<Vec2> = plans.iter().enumerate().map(|(idx, plan)| {
                let m = plan.at_scale(scale);
                let paths = keys.into_iter().zip(routes.iter().map(|(p, _, _)| p.as_slice()));
                let direct = arrival_marker_at_scale(keys[idx], &routes[idx].0, paths, |p| *p, scale);
                assert_eq!(m, direct, "plan mismatch at {scale}x for lane {idx}");
                let (_, bend, bottom_y) = &routes[idx];
                assert!((m.x - bend.x).abs() < 0.01, "lane {idx} off vertical at {scale}x: {m:?}");
                assert!(
                    m.y >= bend.y + 11.99 && m.y <= bottom_y - 11.99,
                    "lane {idx} left vertical bounds at {scale}x: {m:?} ({}..{})", bend.y, bottom_y
                );
                m
            }).collect();

            // Zero screen overlap & stable deterministic inner-to-outer rank across all zooms.
            for i in 0..marks.len() {
                if i + 1 < marks.len() {
                    assert!(marks[i].x > marks[i + 1].x, "x order flipped at {scale}x");
                    assert!(marks[i].y <= marks[i + 1].y + 1e-3, "y rank flipped at {scale}x: {marks:?}");
                }
                for j in (i + 1)..marks.len() {
                    let screen_sep = marks[i].distance(marks[j]) * scale;
                    assert!(screen_sep >= 15.99, "overlap at {scale}x: ({i},{j}) = {screen_sep}");
                }
            }
            if let Some((prev_scale, prev_marks)) = &prev {
                for (i, (&p, &m)) in prev_marks.iter().zip(&marks).enumerate() {
                    // As zoom increases, y glides monotonically upward toward 1x anchor (no snap/jump).
                    assert!(m.y <= p.y + 1e-3, "non-monotonic y at {prev_scale}->{scale} lane {i}");
                    if scale - prev_scale <= 0.06 {
                        let screen_jump = p.distance(m) * scale;
                        assert!(
                            screen_jump <= 10.0,
                            "jump at {prev_scale}->{scale} lane {i}: {screen_jump}px ({p:?} -> {m:?})"
                        );
                    }
                }
            }
            prev = Some((scale, marks));
        }
    }

    #[test]
    fn arrival_marker_at_scale_avoids_crossings_bounds_detours_and_avoids_rescanning() {
        let wire = return_route(Vec2::new(600., 50.), Vec2::new(100., 50.), 340., 40., 40.);
        let crossing = [Vec2::new(20., 118.), Vec2::new(90., 118.)];
        for scale in [0.5, 1.0, 4.6] {
            let mark = arrival_marker_at_scale("loop", &wire.points, [("c", crossing.as_slice())], |p| *p, scale);
            let screen_gap = distance_to_segment(mark, crossing[0], crossing[1]) * scale;
            assert!(screen_gap >= 15.99, "crossing overlap at {scale}x: {screen_gap} ({mark:?})");
        }

        // Distant bend & bundled trunks remain bounded within 144 sheet units at every zoom.
        let distant = return_route(Vec2::new(800., 50.), Vec2::ZERO, 1500., 80., 400.);
        let bundled = [("a", distant.points.as_slice()); 30];
        for scale in [0.4, 1.0, 4.6, 0.0, -1.0, f32::NAN, f32::INFINITY] {
            let mark = arrival_marker_at_scale("z", &distant.points, bundled, |p| *p, scale);
            assert!(mark.is_finite() && mark.length() <= 144., "scale {scale}: {mark:?}");
        }

        // Single-pass scan on plan build; zero vertex conversions across zoom sweep.
        let other = return_route(Vec2::new(600., 50.), Vec2::new(100., 50.), 358., 40., 58.);
        let conversions = std::cell::Cell::new(0usize);
        let plan = ArrivalMarkerPlan::new("a", &wire.points, [("b", other.points.as_slice())], |p| {
            conversions.set(conversions.get() + 1);
            *p
        });
        assert!(conversions.get() <= other.points.len() + 2, "scanned more than once: {}", conversions.get());
        let after_build = conversions.get();
        for scale in [0.4, 0.5, 0.75, 1.0, 2.0, 4.6, 6.0] {
            assert!(plan.at_scale(scale).is_finite());
        }
        assert_eq!(conversions.get(), after_build, "at_scale must not re-scan wire vertices");
    }

    #[test]
    fn automatic_routes_join_the_sockets_and_return_below_both_nodes() {
        let (a, b) = (Vec2::new(100., 50.), Vec2::new(300., 120.));
        let forward = automatic_route(a, b, 200., Lanes::default());
        assert_eq!((forward.points[0], *forward.points.last().unwrap()), (a, b));
        assert_eq!(forward.first, arrival_controls(a, b));

        // The input lies left of the output: the wire dips under both nodes.
        let (a, b) = (Vec2::new(300., 50.), Vec2::new(100., 120.));
        let lowest = |across| automatic_route(a, b, 200., Lanes { across, ..Lanes::default() })
            .points.iter().map(|p| p.y).fold(f32::MIN, f32::max);
        let back = automatic_route(a, b, 200., Lanes::default());
        assert!(back.points[0].distance(a) < 0.01, "{:?}", back.points[0]);
        assert!(back.points.last().unwrap().distance(b) < 0.01, "{:?}", back.points.last());
        assert!((lowest(0) - 240.).abs() < 0.01, "{}", lowest(0));
        assert!((lowest(1) - 258.).abs() < 0.01, "{}", lowest(1));
        // A node taller than `bottom` cannot pull the lane above its sockets.
        assert!(automatic_route(a, b, 0., Lanes::default()).points.iter().all(|p| p.y <= 160.01));
    }
    #[test]
    fn path_arrow_points_along_the_wire_at_its_middle() {
        let arrow = path_arrow(&[Vec2::ZERO, Vec2::new(100., 0.)], 0.5);
        assert_eq!(arrow, vec![Vec2::new(55., 0.), Vec2::new(45., 4.), Vec2::new(45., -4.)]);
        assert!(path_arrow(&[Vec2::ZERO], 0.5).is_empty());
    }
    #[test]
    fn sampling_converts_only_the_interpolated_endpoints() {
        let points: Vec<_> = (0..1000).map(|i| Vec2::new(i as f32, 0.)).collect();
        let lengths = distances(&points);
        let conversions = std::cell::Cell::new(0);
        let result = at_distance_mapped(&points, &lengths, 456.25, |p| {
            conversions.set(conversions.get() + 1);
            *p
        });
        assert_eq!(result, Vec2::new(456.25, 0.));
        assert_eq!(conversions.get(), 2);
        assert_eq!(at_distance(&points[..1], &[0.], 2.), points[0]);
        assert_eq!(at_distance(&points, &[], 2.), points[0]);
    }
    #[test]
    fn segment_dim_fades_offscreen_endpoints_and_preserves_visible_and_inactive_thresholds() {
        let viewport = Vec2::new(1000., 800.);
        // Both endpoints offscreen by 0%, 5% and 20% of viewport width -> 1.0, 0.5, 0.05.
        assert_eq!(segment_dim(Vec2::new(0., 200.), Vec2::new(-120., 200.), viewport), 1.0);
        assert!((segment_dim(Vec2::new(-50., 200.), Vec2::new(-120., 200.), viewport) - 0.5).abs() < 1e-6);
        assert_eq!(segment_dim(Vec2::new(-200., 200.), Vec2::new(-300., 200.), viewport), SEGMENT_DIM_MIN);

        // Active vs inactive cut threshold (0.5): 4.9% stays active, 5.1% becomes inactive.
        assert!(segment_dim(Vec2::new(-49., 200.), Vec2::new(-100., 200.), viewport) > SEGMENT_DIM_ACTIVE_THRESHOLD);
        assert!(segment_dim(Vec2::new(-51., 200.), Vec2::new(-100., 200.), viewport) < SEGMENT_DIM_ACTIVE_THRESHOLD);

        // Any visible endpoint keeps the link fully active (1.0), even when the other end is far offscreen.
        assert_eq!(segment_dim(Vec2::new(-500., 0.), Vec2::new(40., 0.), viewport), 1.0);
        assert_eq!(segment_dim(Vec2::new(999., 799.), Vec2::new(2000., 1500.), viewport), 1.0);

        // Right, top, bottom and diagonal Chebyshev overshoot normalize by viewport width.
        assert!((segment_dim(Vec2::new(1050., 200.), Vec2::new(1200., 200.), viewport) - 0.5).abs() < 1e-6);
        assert!((segment_dim(Vec2::new(200., -50.), Vec2::new(200., -150.), viewport) - 0.5).abs() < 1e-6);
        assert!((segment_dim(Vec2::new(200., 850.), Vec2::new(200., 950.), viewport) - 0.5).abs() < 1e-6);
        assert!((segment_dim(Vec2::new(-30., -50.), Vec2::new(-100., -100.), viewport) - 0.5).abs() < 1e-6);

        // Zoom/canvas projection check: screen-space transform brings distant sheet links in/out of active range.
        let project = |sheet: Vec2, zoom: f32, pan: Vec2| viewport * 0.5 + (sheet - pan) * zoom;
        let (sheet_a, sheet_b) = (Vec2::new(-100., 400.), Vec2::new(-200., 400.));
        let pan = Vec2::new(500., 400.);
        assert_eq!(segment_dim(project(sheet_a, 0.5, pan), project(sheet_b, 0.5, pan), viewport), 1.0);
        assert_eq!(segment_dim(project(sheet_a, 2.0, pan), project(sheet_b, 2.0, pan), viewport), SEGMENT_DIM_MIN);

        // Non-finite inputs never produce NaN.
        assert_eq!(segment_dim(Vec2::NAN, Vec2::NAN, viewport), SEGMENT_DIM_MIN);
        assert_eq!(segment_dim(Vec2::NAN, Vec2::new(100., 100.), viewport), 1.0);
        assert_eq!(segment_dim(Vec2::ZERO, Vec2::ONE, Vec2::NAN), 1.0);
    }

    #[test]
    fn deform_endpoints_pins_exact_target_and_arrival_marker_tolerates_subpixel_end_and_tilt() {
        let base = automatic_route(Vec2::new(100., 50.), Vec2::new(300., 120.), 200., Lanes::default());
        let shifted = deform_endpoints(&base, Vec2::new(13.3, -4.7), Vec2::new(-19.1, 7.9));
        assert_eq!(shifted.points[0], base.points[0] + Vec2::new(13.3, -4.7));
        assert_eq!(*shifted.points.last().unwrap(), *base.points.last().unwrap() + Vec2::new(-19.1, 7.9));

        // Sub-pixel endpoint jitter between two wires sharing a port keeps stagger rank intact.
        let a = vec![Vec2::new(-200., 0.), Vec2::ZERO];
        let b = vec![Vec2::new(-200., 0.), Vec2::new(1e-4, -1e-4)];
        let mark_a = arrival_marker("a", &a, [("b", b.as_slice())], |p| *p);
        let mark_b = arrival_marker("b", &b, [("a", a.as_slice())], |p| *p);
        assert!(mark_a.distance(mark_b) >= 16., "shared trunk marks collapsed: {mark_a:?} vs {mark_b:?}");

        // Perspective tilt slants the vertical return leg; marker stays on the rising run.
        let wire = return_route(Vec2::new(300., 50.), Vec2::new(100., 50.), 250., 40., 40.);
        let rest_mark = arrival_marker("loop", &wire.points, [], |p| *p);
        let tilt = |p: Vec2| Vec2::new(p.x + (p.y - 50.) * 0.06, p.y);
        let tilted: Vec<Vec2> = wire.points.iter().copied().map(tilt).collect();
        let tilted_mark = arrival_marker("loop", &tilted, [], |p| *p);
        assert!(
            tilted_mark.distance(tilt(rest_mark)) < 2.0,
            "tilted return wire jumped off rising lane: {tilted_mark:?} vs {:?}",
            tilt(rest_mark)
        );
    }

    #[test]
    fn dense_return_fans_avoid_crossing_obstacles_past_base_reach() {
        let bounds = |p: &[Vec2]| p.iter().fold((Vec2::INFINITY, Vec2::NEG_INFINITY), |(lo, hi), &q| (lo.min(q), hi.max(q)));

        // 12-lane fan: lane 11 (up=238, preferred.y=250) slides past c1 (y=285)
        // toward c2 (y=325 > MARKER_REACH=320). Without fan-corridor obstacle
        // bounds, c2 is dropped and lane 11 collides with it at low zoom.
        let n12 = 12_usize;
        let ups12: Vec<f32> = (0..n12).map(|i| 40. + 18. * i as f32).collect();
        let keys12: Vec<String> = (0..n12).map(|i| format!("w{i:02}")).collect();
        let routes12: Vec<Vec<Vec2>> = ups12.iter()
            .map(|&up| return_route(Vec2::new(500. + up, 0.), Vec2::ZERO, 520. + up, 40., up).points)
            .collect();
        let c1 = [Vec2::new(-280., 285.), Vec2::new(-234., 285.)];
        let c2 = [Vec2::new(-280., 325.), Vec2::new(-234., 325.)];
        let (c2_lo, c2_hi) = bounds(&c2);
        assert!(!marker_may_intersect(Vec2::ZERO, c2_lo, c2_hi), "c2 must lie past base MARKER_REACH");
        let mut wires12: Vec<(&str, &[Vec2])> = keys12.iter().map(String::as_str).zip(routes12.iter().map(Vec::as_slice)).collect();
        wires12.extend([("c1", c1.as_slice()), ("c2", c2.as_slice())]);
        let reversed12: Vec<(&str, &[Vec2])> = wires12.iter().copied().rev().collect();
        let plan11 = ArrivalMarkerPlan::new(&keys12[11], &routes12[11], wires12.iter().copied(), |p| *p);
        let plan11_rev = ArrivalMarkerPlan::new(&keys12[11], &routes12[11], reversed12.iter().copied(), |p| *p);
        let mut prev: Option<(f32, Vec2)> = None;
        for scale in [0.4_f32, 0.45, 0.5, 0.75, 1.0, 2.5, 4.6] {
            let mark = plan11.at_scale(scale);
            assert_eq!(mark, plan11_rev.at_scale(scale), "order changed lane 11 at {scale}x");
            assert!((mark.x + ups12[11]).abs() < 0.05, "lane 11 left vertical run at {scale}x: {mark:?}");
            let gap_c2 = distance_to_segment(mark, c2[0], c2[1]) * scale;
            assert!(gap_c2 >= 15.99, "lane 11 overlapped c2 past MARKER_REACH at {scale}x: {gap_c2}px ({mark:?})");
            if let Some((ps, pm)) = prev {
                assert!(mark.y <= pm.y + 1e-3, "non-monotonic y on lane 11: {ps}->{scale} ({pm:?} -> {mark:?})");
            }
            prev = Some((scale, mark));
        }

        // 17-lane fan: lane 16 sits at (-328, 340), outside MARKER_REACH on both axes.
        let n17 = 17_usize;
        let ups17: Vec<f32> = (0..n17).map(|i| 40. + 18. * i as f32).collect();
        let keys17: Vec<String> = (0..n17).map(|i| format!("f{i:02}")).collect();
        let routes17: Vec<Vec<Vec2>> = ups17.iter()
            .map(|&up| return_route(Vec2::new(600. + up, 0.), Vec2::ZERO, 700. + up, 40., up).points)
            .collect();
        let cross16 = [Vec2::new(-380., 340.), Vec2::new(-322., 340.)];
        let far = [Vec2::new(3000., 4000.), Vec2::new(3500., 4200.)];
        let (x16_lo, x16_hi) = bounds(&cross16);
        assert!(!marker_may_intersect(Vec2::ZERO, x16_lo, x16_hi), "cross16 must lie past base MARKER_REACH on both axes");
        let mut region = MarkerRegion::for_input(Vec2::ZERO);
        for route in &routes17 {
            region.include_route(Vec2::ZERO, route);
        }
        assert!(region.may_intersect(x16_lo, x16_hi), "MarkerRegion must keep outer-lane crossings");
        let (far_lo, far_hi) = bounds(&far);
        assert!(!region.may_intersect(far_lo, far_hi), "MarkerRegion must still cull far wires");

        let mut all17: Vec<(&str, &[Vec2])> = keys17.iter().map(String::as_str).zip(routes17.iter().map(Vec::as_slice)).collect();
        all17.extend([("x16", cross16.as_slice()), ("far", far.as_slice())]);
        let culled17: Vec<(&str, &[Vec2])> = all17.iter().copied().filter(|(_, p)| {
            let (lo, hi) = bounds(p);
            region.may_intersect(lo, hi)
        }).collect();
        assert!(!culled17.iter().any(|&(k, _)| k == "far"));
        let plans17: Vec<ArrivalMarkerPlan> = (0..n17)
            .map(|i| ArrivalMarkerPlan::new(&keys17[i], &routes17[i], all17.iter().copied(), |p| *p))
            .collect();
        let culled_plan16 = ArrivalMarkerPlan::new(&keys17[16], &routes17[16], culled17.iter().copied(), |p| *p);
        let fit0 = match &plans17[0].placement {
            Placement::Rising { fit, .. } => *fit,
            other => panic!("lane 0 not rising: {other:?}"),
        };
        for (i, plan) in plans17.iter().enumerate() {
            match &plan.placement {
                Placement::Rising { fit, .. } => {
                    assert_eq!(fit.to_bits(), fit0.to_bits(), "lane {i} fit {fit} diverged from lane 0 fit {fit0}");
                }
                other => panic!("lane {i} not rising: {other:?}"),
            }
        }
        for scale in [0.45_f32, 0.5, 1.0, 4.6] {
            let mark = plans17[16].at_scale(scale);
            assert_eq!(mark, culled_plan16.at_scale(scale), "MarkerRegion culling changed lane 16 at {scale}x");
            assert!((mark.x + ups17[16]).abs() < 0.05, "lane 16 left vertical run at {scale}x: {mark:?}");
            let gap = distance_to_segment(mark, cross16[0], cross16[1]) * scale;
            assert!(gap >= 15.99, "lane 16 overlapped cross16 at {scale}x: {gap}px ({mark:?})");
        }

        // Non-fan sibling ending at the same input (first.x > end.x, no rising run)
        // detouring past 320 units still counts as an obstacle for outer lanes.
        let non_fan_sibling = [Vec2::new(600., 340.), Vec2::new(-380., 340.), Vec2::new(-380., 0.), Vec2::ZERO];
        assert!(rising_lane(&non_fan_sibling, Vec2::ZERO).is_none());
        let mut with_sibling: Vec<(&str, &[Vec2])> = keys17.iter().map(String::as_str).zip(routes17.iter().map(Vec::as_slice)).collect();
        with_sibling.push(("detour", non_fan_sibling.as_slice()));
        for scale in [0.5_f32, 1.0, 4.6] {
            let mark = arrival_marker_at_scale(&keys17[16], &routes17[16], with_sibling.iter().copied(), |p| *p, scale);
            let gap = distance_to_segment(mark, non_fan_sibling[0], non_fan_sibling[1]) * scale;
            assert!(gap >= 15.99, "lane 16 overlapped non-fan sibling past 320 at {scale}x: {gap}px ({mark:?})");
        }
    }

    #[test]
    fn near_coincident_endpoints_preserve_sibling_grouping_without_merging_distinct_ports() {
        // 6-lane return fan with 0.1..=1.0 unit pairwise endpoint diffs keeps
        // rising-fan stagger and avoids pairwise overlap across zoom.
        let target = Vec2::new(100., 50.);
        let ups = [40_f32, 58., 76., 94., 112., 130.];
        let keys = ["a", "b", "c", "d", "e", "f"];
        let offsets = [
            Vec2::ZERO,
            Vec2::new(0.15, 0.),
            Vec2::new(0., 0.5),
            Vec2::new(-0.5, 0.4),
            Vec2::new(0.5, -0.5),
            Vec2::new(0.4, 0.5),
        ];
        let routes: Vec<Vec<Vec2>> = ups.iter().zip(offsets).map(|(&up, off)| {
            return_route(Vec2::new(600., 50.), target + off, 380. + up, 40., up).points
        }).collect();
        let wires: Vec<(&str, &[Vec2])> = keys.into_iter().zip(routes.iter().map(Vec::as_slice)).collect();
        let reversed: Vec<(&str, &[Vec2])> = wires.iter().copied().rev().collect();
        let plans: Vec<ArrivalMarkerPlan> = (0..keys.len())
            .map(|i| ArrivalMarkerPlan::new(keys[i], &routes[i], wires.iter().copied(), |p| *p))
            .collect();
        let plans_rev: Vec<ArrivalMarkerPlan> = (0..keys.len())
            .map(|i| ArrivalMarkerPlan::new(keys[i], &routes[i], reversed.iter().copied(), |p| *p))
            .collect();
        for scale in [0.45_f32, 0.5, 0.75, 1.0, 2.5, 4.6] {
            let marks: Vec<Vec2> = (0..keys.len()).map(|i| {
                let m = plans[i].at_scale(scale);
                assert_eq!(m, plans_rev[i].at_scale(scale), "order changed lane {i} at {scale}x");
                let lane_x = (target + offsets[i]).x - ups[i];
                assert!((m.x - lane_x).abs() < 0.05, "lane {i} left vertical run at {scale}x: {m:?}");
                m
            }).collect();
            for i in 0..marks.len() {
                for j in (i + 1)..marks.len() {
                    let gap = marks[i].distance(marks[j]) * scale;
                    assert!(gap >= 15.5, "near-coincident fan lanes {i}/{j} overlapped at {scale}x: {gap}px");
                }
            }
        }

        // Exact 0.1..=1.0 axial and (1.0, 1.0) diagonal endpoint diffs keep
        // sibling rank on shared forward trunks and stagger on rising pairs.
        for delta in [Vec2::new(0.15, 0.), Vec2::new(0., 0.5), Vec2::new(1.0, 0.), Vec2::new(1.0, -1.0)] {
            let fa = [Vec2::new(-220., 0.), Vec2::ZERO];
            let fb = [Vec2::new(-220., 0.), delta];
            for scale in [0.45_f32, 1.0, 4.6] {
                let ma = arrival_marker_at_scale("a", &fa, [("b", fb.as_slice())], |p| *p, scale);
                let mb = arrival_marker_at_scale("b", &fb, [("a", fa.as_slice())], |p| *p, scale);
                let gap = ma.distance(mb) * scale;
                assert!(gap >= 15.5, "forward trunk delta {delta:?} collapsed at {scale}x: {gap}px ({ma:?} vs {mb:?})");
            }
            let ra = return_route(Vec2::new(600., 50.), target, 340., 40., 40.).points;
            let rb = return_route(Vec2::new(600., 50.), target + delta, 358., 40., 58.).points;
            for scale in [0.45_f32, 1.0, 4.6] {
                let ma = arrival_marker_at_scale("a", &ra, [("b", rb.as_slice())], |p| *p, scale);
                let mb = arrival_marker_at_scale("b", &rb, [("a", ra.as_slice())], |p| *p, scale);
                let gap = ma.distance(mb) * scale;
                assert!(gap >= 15.5, "return pair delta {delta:?} overlapped at {scale}x: {gap}px ({ma:?} vs {mb:?})");
            }
        }

        // Genuinely distinct input ports stay separate (never merged into one sibling group).
        assert!(!same_input_end(Vec2::ZERO, Vec2::new(0., 6.)));
        assert!(!same_input_end(Vec2::ZERO, Vec2::new(0., 28.)));
        let pa = [Vec2::new(-220., 0.), Vec2::ZERO];
        let pb = [Vec2::new(-220., 28.), Vec2::new(0., 28.)];
        let ma = arrival_marker("a", &pa, [("b", pb.as_slice())], |p| *p);
        let mb = arrival_marker("b", &pb, [("a", pa.as_slice())], |p| *p);
        assert!(ma.distance(Vec2::new(-18., 0.)) < 1e-4, "distinct port a shifted: {ma:?}");
        assert!(mb.distance(Vec2::new(-18., 28.)) < 1e-4, "distinct port b shifted: {mb:?}");
        let distinct_a = return_route(Vec2::new(600., 50.), target, 340., 40., 40.).points;
        let distinct_b = return_route(Vec2::new(600., 50.), target + Vec2::new(0., 28.), 358., 40., 58.).points;
        let plan_a = ArrivalMarkerPlan::new("a", &distinct_a, [("b", distinct_b.as_slice())], |p| *p);
        let plan_b = ArrivalMarkerPlan::new("b", &distinct_b, [("a", distinct_a.as_slice())], |p| *p);
        assert!(matches!(&plan_a.placement, Placement::Rising { lanes, .. } if lanes.len() == 1), "distinct port a merged: {plan_a:?}");
        assert!(matches!(&plan_b.placement, Placement::Rising { lanes, .. } if lanes.len() == 1), "distinct port b merged: {plan_b:?}");
    }
}
