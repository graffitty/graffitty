//! Frontend-independent status placement and navigation animation geometry.
//! Solve only settled endpoints. A Motion follows its owner's outside edges;
//! neighboring panes may be crossed in transit, but never at final placement.
use crate::tiling::Rect;
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Edge {
    Top,
    Right,
    Bottom,
    Left,
}

fn valid(r: Rect) -> bool {
    r.iter().all(|n| n.is_finite() && n.abs() <= 100_000_000.) && r[2] > 0. && r[3] > 0.
}
fn end(r: Rect, axis: usize) -> f32 {
    r[axis] + r[axis + 2]
}
fn intersects(a: Rect, b: Rect) -> bool {
    (0..2).all(|axis| a[axis] < end(b, axis) && end(a, axis) > b[axis])
}
fn encloses(a: Rect, b: Rect) -> bool {
    (0..2).all(|axis| a[axis] <= b[axis] && end(a, axis) >= end(b, axis))
}
fn grow(r: Rect, by: f32) -> Rect {
    [r[0] - by, r[1] - by, r[2] + by * 2., r[3] + by * 2.]
}
fn area(r: Rect) -> f64 {
    r[2] as f64 * r[3] as f64
}
fn overlap(a: Rect, b: Rect, axis: usize) -> f32 {
    (end(a, axis).min(end(b, axis)) - a[axis].max(b[axis])).max(0.)
}
fn side(r: Rect, owner: Rect) -> Edge {
    if end(r, 1) <= owner[1] {
        Edge::Top
    } else if r[1] >= end(owner, 1) {
        Edge::Bottom
    } else if end(r, 0) <= owner[0] {
        Edge::Left
    } else {
        Edge::Right
    }
}
fn axis(edge: Edge) -> usize {
    if matches!(edge, Edge::Top | Edge::Bottom) {
        0
    } else {
        1
    }
}
fn approx(a: f64, b: f64) -> bool {
    a == b || (a - b).abs() < (a.abs() * 0.00001).max(0.00001)
}

#[derive(Clone, Copy, Debug)]
pub struct Strip {
    pub owner: Rect,
    pub desired: Rect,
    pub previous: Option<Rect>,
}

fn usable(rect: Rect, owner: Rect, bounds: Rect, occupied: &[Rect], ports: &[Rect]) -> bool {
    if !valid(rect)
        || !encloses(bounds, rect)
        || occupied.iter().any(|&r| intersects(grow(rect, 1.), r))
        || ports.iter().any(|&r| intersects(rect, r))
    {
        return false;
    }
    let a = axis(side(rect, owner));
    overlap(rect, owner, a) >= 24f32.min(rect[a + 2].min(owner[a + 2]))
}

fn rect_bits(r: Rect) -> [u32; 4] {
    r.map(f32::to_bits)
}

fn push_unique_f32(list: &mut Vec<f32>, value: f32) {
    let bits = value.to_bits();
    if !list.iter().any(|v| v.to_bits() == bits) {
        list.push(value);
    }
}

fn record_span(
    spans: &mut Vec<[f32; 2]>,
    seen: &mut HashSet<[u32; 2]>,
    start: f32,
    stop: f32,
) {
    if seen.insert([start.to_bits(), stop.to_bits()]) {
        spans.push([start, stop]);
    }
}

/// Preserve first-seen order for ties, with one candidate span per distinct edge pair.
#[derive(Default)]
struct Obstacles {
    rects: Vec<Rect>,
    seen: HashSet<[u32; 4]>,
    spans: [Vec<[f32; 2]>; 2],
    seen_spans: [HashSet<[u32; 2]>; 2],
}

impl Obstacles {
    fn insert(&mut self, rect: Rect) {
        if valid(rect) && self.seen.insert(rect_bits(rect)) {
            self.rects.push(rect);
            for axis in 0..2 {
                record_span(&mut self.spans[axis], &mut self.seen_spans[axis], rect[axis], end(rect, axis));
            }
        }
    }
}

/// Reserve usable previous positions first. If a strip is blocked, look
/// along the same edge before trying other edges.
///
/// Return `None` when there is no onscreen space clear of panes.
pub fn place(
    strips: &[Strip],
    bounds: Rect,
    obstacles: &[Rect],
    ports: &[Rect],
) -> Vec<Option<Rect>> {
    let mut placed = vec![None; strips.len()];
    if !valid(bounds) {
        return placed;
    }
    let mut occupied = Obstacles::default();
    for rect in strips.iter().map(|s| s.owner).chain(obstacles.iter().copied()) {
        occupied.insert(rect);
    }
    let mut port_obstacles = Obstacles::default();
    for &rect in ports {
        port_obstacles.insert(rect);
    }
    let ports = port_obstacles.rects;
    for (i, strip) in strips.iter().enumerate() {
        if !valid(strip.owner) || !valid(strip.desired) {
            continue;
        }
        if let Some(prior) = strip
            .previous
            .filter(|&r| usable(r, strip.owner, bounds, &occupied.rects, &ports))
        {
            placed[i] = Some(prior);
            occupied.insert(prior);
        }
    }
    let mut near_owners = Vec::new();
    let mut near_ports = Vec::new();
    let mut xs = Vec::new();
    let mut ys = Vec::new();
    let bounds_right = end(bounds, 0);
    let bounds_bottom = end(bounds, 1);
    for (i, strip) in strips.iter().enumerate() {
        if placed[i].is_some() || !valid(strip.owner) || !valid(strip.desired) {
            continue;
        }
        let owner = strip.owner;
        let extent = [strip.desired[2], strip.desired[3]];
        if extent[0] > bounds[2] || extent[1] > bounds[3] {
            continue;
        }
        let owner_right = end(owner, 0);
        let owner_bottom = end(owner, 1);
        let top_y = owner[1] - extent[1] - 3.;
        let bot_y = owner_bottom + 3.;
        let left_x = owner[0] - extent[0] - 3.;
        let right_x = owner_right + 3.;
        let top_ok = bounds[1] <= top_y && bounds_bottom >= top_y + extent[1];
        let bot_ok = bounds[1] <= bot_y && bounds_bottom >= bot_y + extent[1];
        let left_ok = bounds[0] <= left_x && bounds_right >= left_x + extent[0];
        let right_ok = bounds[0] <= right_x && bounds_right >= right_x + extent[0];
        if !top_ok && !bot_ok && !left_ok && !right_ok {
            continue;
        }
        let prior = strip.previous.filter(|r| valid(*r));
        let anchor = prior.unwrap_or(strip.desired);
        // All four edges fit between the left/top and right/bottom
        // placements. Keep the collision padding in the same arithmetic
        // as the final test so fractional camera positions stay stable.
        let min = grow([left_x, top_y, extent[0], extent[1]], 1.);
        let max = grow([right_x, bot_y, extent[0], extent[1]], 1.);
        let nearby = |r: &Rect| {
            r[0] < end(max, 0) && end(*r, 0) > min[0] && r[1] < end(max, 1) && end(*r, 1) > min[1]
        };
        near_owners.clear();
        near_ports.clear();
        near_owners.extend(occupied.rects.iter().copied().filter(nearby));
        near_ports.extend(ports.iter().copied().filter(nearby));

        let (mut least_penalty, mut nearest) = (f64::INFINITY, f64::INFINITY);
        let mut best: Option<Rect> = None;
        let mut consider = |candidate: Rect| {
            let padded = grow(candidate, 1.);
            if near_owners.iter().any(|&r| intersects(padded, r)) {
                return;
            }
            let a = axis(side(candidate, owner));
            let mut penalty =
                1. - (overlap(candidate, owner, a) / extent[a].min(owner[a + 2]).max(1.)) as f64;
            for &port in &near_ports {
                penalty += overlap(candidate, port, 0) as f64 * overlap(candidate, port, 1) as f64
                    / area(candidate).min(area(port)).max(1.);
            }
            let mut distance = (candidate[0] as f64 - anchor[0] as f64).powi(2)
                + (candidate[1] as f64 - anchor[1] as f64).powi(2);
            if prior.is_some_and(|p| side(candidate, owner) != side(p, owner)) {
                distance += (bounds[2] as f64).powi(2) + (bounds[3] as f64).powi(2) + 1.;
            }
            if (penalty < least_penalty && !approx(penalty, least_penalty))
                || (approx(penalty, least_penalty) && distance < nearest)
            {
                best = Some(candidate);
                least_penalty = penalty;
                nearest = distance;
            }
        };

        if top_ok || bot_ok {
            xs.clear();
            let mut push_x = |x: f32| {
                if x + extent[0] > owner[0]
                    && x < owner_right
                    && bounds[0] <= x
                    && bounds_right >= x + extent[0]
                {
                    push_unique_f32(&mut xs, x);
                }
            };
            for x in [
                owner[0],
                owner_right - extent[0],
                bounds[0],
                bounds_right - extent[0],
            ] {
                push_x(x);
            }
            // A distant obstacle can still supply an aligned edge coordinate.
            for &[r0, r_end] in occupied.spans[0].iter().chain(&port_obstacles.spans[0]) {
                push_x(r_end + 3.);
                push_x(r0 - extent[0] - 3.);
            }
            if let Some(p) = prior {
                push_x(p[0].clamp(bounds[0], (bounds_right - extent[0]).max(bounds[0])));
            }
            for &x in &xs {
                if top_ok {
                    consider([x, top_y, extent[0], extent[1]]);
                }
                if bot_ok {
                    consider([x, bot_y, extent[0], extent[1]]);
                }
            }
        }
        if left_ok || right_ok {
            ys.clear();
            let mut push_y = |y: f32| {
                if y + extent[1] > owner[1]
                    && y < owner_bottom
                    && bounds[1] <= y
                    && bounds_bottom >= y + extent[1]
                {
                    push_unique_f32(&mut ys, y);
                }
            };
            for y in [
                owner[1],
                owner_bottom - extent[1],
                bounds[1],
                bounds_bottom - extent[1],
            ] {
                push_y(y);
            }
            for &[r1, r_end] in occupied.spans[1].iter().chain(&port_obstacles.spans[1]) {
                push_y(r_end + 3.);
                push_y(r1 - extent[1] - 3.);
            }
            if let Some(p) = prior {
                push_y(p[1].clamp(bounds[1], (bounds_bottom - extent[1]).max(bounds[1])));
            }
            for &y in &ys {
                if left_ok {
                    consider([left_x, y, extent[0], extent[1]]);
                }
                if right_ok {
                    consider([right_x, y, extent[0], extent[1]]);
                }
            }
        }
        placed[i] = best;
        if let Some(r) = best {
            occupied.insert(r);
        }
    }
    placed
}

/// Carry a settled placement with its owner, retaining its edge and relative
/// along-edge position. Sizes and the three-pixel gap are in destination units.
pub fn carry(rect: Rect, old_owner: Rect, owner: Rect, extent: [f32; 2]) -> Option<Rect> {
    if !valid(rect) || !valid(old_owner) || !valid(owner) || !valid([0., 0., extent[0], extent[1]])
    {
        return None;
    }
    let mut result = [
        owner[0] + (rect[0] - old_owner[0]) / old_owner[2] * owner[2],
        owner[1] + (rect[1] - old_owner[1]) / old_owner[3] * owner[3],
        extent[0],
        extent[1],
    ];
    match side(rect, old_owner) {
        Edge::Top => result[1] = owner[1] - extent[1] - 3.,
        Edge::Bottom => result[1] = end(owner, 1) + 3.,
        Edge::Left => result[0] = owner[0] - extent[0] - 3.,
        Edge::Right => result[0] = end(owner, 0) + 3.,
    }
    valid(result).then_some(result)
}

fn gap(r: Rect, owner: Rect) -> f32 {
    match side(r, owner) {
        Edge::Top => owner[1] - end(r, 1),
        Edge::Right => r[0] - end(owner, 0),
        Edge::Bottom => r[1] - end(owner, 1),
        Edge::Left => owner[0] - end(r, 0),
    }
}
fn track(owner: Rect, extent: [f32; 2], margin: f32) -> Rect {
    [
        owner[0] - extent[0] - margin,
        owner[1] - extent[1] - margin,
        owner[2] + extent[0] + margin * 2.,
        owner[3] + extent[1] + margin * 2.,
    ]
}
fn anchor(r: Rect, owner: Rect) -> f32 {
    let t = track(owner, [r[2], r[3]], gap(r, owner));
    match side(r, owner) {
        Edge::Top => (r[0] - t[0]) / t[2],
        Edge::Right => 1. + (r[1] - t[1]) / t[3],
        Edge::Bottom => 2. + (end(t, 0) - r[0]) / t[2],
        Edge::Left => 3. + (end(t, 1) - r[1]) / t[3],
    }
}
fn point(owner: Rect, extent: [f32; 2], margin: f32, at: f32) -> Rect {
    let t = track(owner, extent, margin);
    let at = at.rem_euclid(4.);
    let f = at.fract();
    let p = match at as u8 {
        0 => [t[0] + t[2] * f, t[1]],
        1 => [end(t, 0), t[1] + t[3] * f],
        2 => [end(t, 0) - t[2] * f, end(t, 1)],
        _ => [t[0], end(t, 1) - t[3] * f],
    };
    [p[0], p[1], extent[0], extent[1]]
}

/// Same outside anchor at a new size/margin, useful when fading into/out of a
/// view with no visible status. Margins are supplied per axis by the frontend.
pub fn reanchor(rect: Rect, owner: Rect, extent: [f32; 2], margin: [f32; 2]) -> Option<Rect> {
    if !valid(rect)
        || !valid(owner)
        || intersects(rect, owner)
        || !valid([0., 0., extent[0], extent[1]])
        || !margin
            .iter()
            .all(|v| v.is_finite() && *v >= 0. && *v <= 100_000_000.)
    {
        return None;
    }
    let result = point(
        owner,
        extent,
        margin[1 - axis(side(rect, owner))],
        anchor(rect, owner),
    );
    valid(result).then_some(result)
}

/// A checked immutable route. Sampling does not rerun placement or learn from
/// transient positions. Restart from the displayed rectangle when interrupted.
#[derive(Clone, Debug)]
pub struct Motion {
    owner: Rect,
    start: Rect,
    end: Rect,
    from: f32,
    distance: f32,
    start_gap: f32,
    end_gap: f32,
}
impl Motion {
    pub fn new(owner: Rect, start: Rect, end: Rect) -> Option<Self> {
        if !valid(owner)
            || !valid(start)
            || !valid(end)
            || intersects(start, owner)
            || intersects(end, owner)
        {
            return None;
        }
        let from = anchor(start, owner);
        let to = anchor(end, owner);
        if !(0. ..=4.).contains(&from) || !(0. ..=4.).contains(&to) {
            return None;
        }
        Some(Self {
            owner,
            start,
            end,
            from,
            distance: (to - from + 2.).rem_euclid(4.) - 2.,
            start_gap: gap(start, owner),
            end_gap: gap(end, owner),
        })
    }
    pub fn sample(&self, weight: f32) -> Option<Rect> {
        if !weight.is_finite() {
            return None;
        }
        if weight <= 0. {
            return Some(self.start);
        }
        if weight >= 1. {
            return Some(self.end);
        }
        let extent = [
            self.start[2] + (self.end[2] - self.start[2]) * weight,
            self.start[3] + (self.end[3] - self.start[3]) * weight,
        ];
        Some(point(
            self.owner,
            extent,
            self.start_gap + (self.end_gap - self.start_gap) * weight,
            self.from + self.distance * weight,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const OWNER: Rect = [200., 200., 300., 200.];
    #[test]
    fn full_extent_at_a_fractional_origin_keeps_the_clamp_range_valid() {
        let bounds = [0.1, 0.1, 1281., 1281.];
        for desired in [[0.1, 80., 1281., 24.], [80., 0.1, 24., 1281.]] {
            let strip = Strip {
                owner: [110., 110., 100., 100.],
                desired,
                previous: Some([150., 150., 24., 24.]),
            };
            let result = place(&[strip], bounds, &[], &[])[0].expect("room beside the pane");
            assert!(encloses(bounds, result));
        }
    }

    #[test]
    fn routes_stay_outside_owner_with_changing_sizes_and_allow_reversal() {
        let starts = [
            [230., 133., 108., 64.],
            [503., 230., 108., 64.],
            [230., 403., 108., 64.],
            [89., 230., 108., 64.],
        ];
        for start in starts {
            for original_end in starts {
                let end = reanchor(original_end, OWNER, [216., 128.], [6., 6.]).unwrap();
                let motion = Motion::new(OWNER, start, end).unwrap();
                assert_eq!(motion.sample(0.), Some(start));
                assert_eq!(motion.sample(1.), Some(end));
                let mut previous = start;
                for frame in 1..=1000 {
                    let next = motion.sample(frame as f32 / 1000.).unwrap();
                    assert!(!intersects(next, OWNER));
                    assert!((next[0] - previous[0]).hypot(next[1] - previous[1]) < 3.);
                    previous = next;
                }
                let shown = motion.sample(0.37).unwrap();
                let reverse = Motion::new(OWNER, shown, start).unwrap();
                assert_eq!(reverse.sample(0.), Some(shown));
                assert_eq!(reverse.sample(1.), Some(start));
            }
        }
    }
    #[test]
    fn placement_retains_good_locations_and_rejects_overlapping_endpoints() {
        let prior = [230., 403., 108., 64.];
        let strip = Strip {
            owner: OWNER,
            desired: [200., 133., 108., 64.],
            previous: Some(prior),
        };
        let bounds = [0., 0., 900., 700.];
        assert_eq!(place(&[strip], bounds, &[], &[]), [Some(prior)]);
        let result = place(&[strip], bounds, &[prior], &[])[0].unwrap();
        assert!(!intersects(result, OWNER) && !intersects(result, prior));
        assert_eq!(place(&[strip], OWNER, &[], &[]), [None]);
    }
    #[test]
    fn distant_obstacle_still_supplies_an_aligned_candidate() {
        let strip = Strip {
            owner: OWNER,
            desired: [250., 133., 108., 64.],
            previous: None,
        };
        let bounds = [0., 0., 900., 900.];
        let far = [227., 840., 20., 20.];
        assert_eq!(place(&[strip], bounds, &[far], &[]), [Some(strip.desired)]);
        assert_eq!(place(&[strip], bounds, &[], &[far]), [Some(strip.desired)]);
        let adjacent = [250., 123., 108., 9.5];
        let chosen = place(&[strip], bounds, &[far, adjacent], &[])[0].unwrap();
        assert!(!intersects(grow(chosen, 1.), adjacent));
    }

    #[test]
    fn invalid_geometry_is_rejected_without_panics_or_nan_output() {
        for bad in [
            [f32::NAN, 0., 10., 10.],
            [0., 0., -1., 10.],
            [0., 0., f32::INFINITY, 10.],
        ] {
            assert!(Motion::new(OWNER, bad, [230., 133., 108., 64.]).is_none());
            assert!(carry(bad, OWNER, OWNER, [108., 64.]).is_none());
            assert_eq!(
                place(
                    &[Strip {
                        owner: OWNER,
                        desired: bad,
                        previous: None
                    }],
                    [0., 0., 900., 700.],
                    &[],
                    &[]
                ),
                [None]
            );
        }
        assert!(Motion::new(OWNER, OWNER, OWNER).is_none());
        let motion = Motion::new(OWNER, [200., 133., 108., 64.], [200., 403., 108., 64.]).unwrap();
        assert!(motion.sample(f32::NAN).is_none());
    }

    /// Unoptimized reference implementation of `place` for bit-exact differential tests.
    fn place_reference(
        strips: &[Strip],
        bounds: Rect,
        obstacles: &[Rect],
        ports: &[Rect],
    ) -> Vec<Option<Rect>> {
        let mut placed = vec![None; strips.len()];
        if !valid(bounds) {
            return placed;
        }
        let mut occupied: Vec<Rect> = strips
            .iter()
            .map(|s| s.owner)
            .chain(obstacles.iter().copied())
            .filter(|r| valid(*r))
            .collect();
        let ports: Vec<Rect> = ports.iter().copied().filter(|r| valid(*r)).collect();
        for (i, strip) in strips.iter().enumerate() {
            if !valid(strip.owner) || !valid(strip.desired) {
                continue;
            }
            if let Some(prior) = strip
                .previous
                .filter(|&r| usable(r, strip.owner, bounds, &occupied, &ports))
            {
                placed[i] = Some(prior);
                occupied.push(prior);
            }
        }
        let mut near_owners = Vec::new();
        let mut near_ports = Vec::new();
        let mut xs = Vec::new();
        let mut ys = Vec::new();
        let mut candidates = Vec::new();
        for (i, strip) in strips.iter().enumerate() {
            if placed[i].is_some() || !valid(strip.owner) || !valid(strip.desired) {
                continue;
            }
            let owner = strip.owner;
            let extent = [strip.desired[2], strip.desired[3]];
            if extent[0] > bounds[2] || extent[1] > bounds[3] {
                continue;
            }
            let prior = strip.previous.filter(|r| valid(*r));
            let anchor = prior.unwrap_or(strip.desired);
            let min = grow(
                [owner[0] - extent[0] - 3., owner[1] - extent[1] - 3., extent[0], extent[1]],
                1.,
            );
            let max = grow(
                [end(owner, 0) + 3., end(owner, 1) + 3., extent[0], extent[1]],
                1.,
            );
            let nearby = |r: &Rect| {
                r[0] < end(max, 0) && end(*r, 0) > min[0] && r[1] < end(max, 1) && end(*r, 1) > min[1]
            };
            near_owners.clear();
            near_ports.clear();
            near_owners.extend(occupied.iter().copied().filter(nearby));
            near_ports.extend(ports.iter().copied().filter(nearby));
            xs.clear();
            ys.clear();
            candidates.clear();
            xs.extend([owner[0], end(owner, 0) - extent[0], bounds[0], end(bounds, 0) - extent[0]]);
            ys.extend([owner[1], end(owner, 1) - extent[1], bounds[1], end(bounds, 1) - extent[1]]);
            for &r in occupied.iter().chain(&ports) {
                xs.extend([end(r, 0) + 3., r[0] - extent[0] - 3.]);
                ys.extend([end(r, 1) + 3., r[1] - extent[1] - 3.]);
            }
            if let Some(p) = prior {
                xs.push(p[0].clamp(bounds[0], (end(bounds, 0) - extent[0]).max(bounds[0])));
                ys.push(p[1].clamp(bounds[1], (end(bounds, 1) - extent[1]).max(bounds[1])));
            }
            for &x in &xs {
                if x + extent[0] <= owner[0] || x >= end(owner, 0) {
                    continue;
                }
                candidates.extend([
                    [x, owner[1] - extent[1] - 3., extent[0], extent[1]],
                    [x, end(owner, 1) + 3., extent[0], extent[1]],
                ]);
            }
            for &y in &ys {
                if y + extent[1] <= owner[1] || y >= end(owner, 1) {
                    continue;
                }
                candidates.extend([
                    [owner[0] - extent[0] - 3., y, extent[0], extent[1]],
                    [end(owner, 0) + 3., y, extent[0], extent[1]],
                ]);
            }
            let (mut least_penalty, mut nearest) = (f64::INFINITY, f64::INFINITY);
            for &candidate in &candidates {
                let padded = grow(candidate, 1.);
                if !encloses(bounds, candidate) || near_owners.iter().any(|&r| intersects(padded, r)) {
                    continue;
                }
                let a = axis(side(candidate, owner));
                let mut penalty =
                    1. - (overlap(candidate, owner, a) / extent[a].min(owner[a + 2]).max(1.)) as f64;
                for &port in &near_ports {
                    penalty += overlap(candidate, port, 0) as f64 * overlap(candidate, port, 1) as f64
                        / area(candidate).min(area(port)).max(1.);
                }
                let mut distance = (candidate[0] as f64 - anchor[0] as f64).powi(2)
                    + (candidate[1] as f64 - anchor[1] as f64).powi(2);
                if prior.is_some_and(|p| side(candidate, owner) != side(p, owner)) {
                    distance += (bounds[2] as f64).powi(2) + (bounds[3] as f64).powi(2) + 1.;
                }
                if (penalty < least_penalty && !approx(penalty, least_penalty))
                    || (approx(penalty, least_penalty) && distance < nearest)
                {
                    placed[i] = Some(candidate);
                    least_penalty = penalty;
                    nearest = distance;
                }
            }
            if let Some(r) = placed[i] {
                occupied.push(r);
            }
        }
        placed
    }

    #[test]
    fn place_matches_reference_across_dense_grids_ports_and_ties() {
        let bounds = [0., 0., 1281., 760.];
        for (cols, count, scales) in [
            (4usize, 16usize, [0.38_f32, 0.34, 0.31]),
            (6, 32, [0.30, 0.27, 0.24]),
            (10, 100, [0.18, 0.162, 0.144]),
        ] {
            let rows = count.div_ceil(cols);
            let mut prev_owners: Vec<Rect> = Vec::new();
            let mut prev_placed: Vec<Option<Rect>> = vec![None; count];
            for scale in scales {
                let mut obstacles = Vec::with_capacity(count);
                let mut strips = Vec::with_capacity(count);
                for i in 0..count {
                    let cx = 640. + ((i % cols) as f32 - cols as f32 / 2.) * 568. * scale;
                    let cy = 380. + ((i / cols) as f32 - rows as f32 / 2.) * 334. * scale;
                    let owner = [cx, cy, 530. * scale, 292. * scale];
                    obstacles.push(owner);
                    let previous = prev_placed[i]
                        .zip(prev_owners.get(i).copied())
                        .and_then(|(r, old)| carry(r, old, owner, [64., 62.]));
                    strips.push(Strip {
                        owner,
                        desired: [owner[0], owner[1] - 62. - 3., 64., 62.],
                        previous,
                    });
                }
                let ports = if count == 16 {
                    vec![
                        [strips[0].owner[0] + 10., strips[0].owner[1] - 20., 16., 16.],
                        [strips[5].owner[0] + 40., strips[5].owner[1] - 40., 22., 22.],
                        [227., 730., 20., 20.],
                    ]
                } else {
                    Vec::new()
                };
                let expected = place_reference(&strips, bounds, &obstacles, &ports);
                let actual = place(&strips, bounds, &obstacles, &ports);
                assert_eq!(actual, expected, "count={count} scale={scale}");
                prev_owners = obstacles;
                prev_placed = actual;
            }
        }

        // Irregular layout with distant aligned obstacles, ports, and overlapping candidates.
        let irregular = vec![
            Strip { owner: [100., 120., 180., 90.], desired: [100., 55., 68., 62.], previous: None },
            Strip { owner: [290., 120., 180., 90.], desired: [290., 55., 68., 62.], previous: Some([290., 213., 68., 62.]) },
            Strip { owner: [100., 225., 180., 90.], desired: [100., 160., 68., 62.], previous: None },
            Strip { owner: [480., 180., 140., 80.], desired: [480., 115., 68., 62.], previous: None },
        ];
        let obstacles = vec![
            [100., 120., 180., 90.],
            [290., 120., 180., 90.],
            [100., 225., 180., 90.],
            [480., 180., 140., 80.],
            [150., 680., 24., 24.],
            [50., 50., 60., 30.],
        ];
        let ports = vec![[115., 70., 18., 18.], [495., 125., 18., 18.], [230., 700., 12., 12.]];
        assert_eq!(
            place(&irregular, [0., 0., 700., 750.], &obstacles, &ports),
            place_reference(&irregular, [0., 0., 700., 750.], &obstacles, &ports),
        );
    }

    #[test]
    fn status_strips_stay_in_bounds_outside_owners_and_other_strips() {
        let owners = [[130., 120., 240., 180.], [380., 40., 180., 160.]];
        let desired = [[130., 53., 108., 64.], [380., -27., 108., 64.]];
        let bounds = [0., 36., 700., 400.];
        let strips = [
            Strip { owner: owners[0], desired: desired[0], previous: None },
            Strip { owner: owners[1], desired: desired[1], previous: None },
        ];
        let placed = place(&strips, bounds, &[], &[]);
        assert_eq!(placed[0], Some(desired[0]), "top-left above the pane is preferred");
        assert!(placed[1].is_some(), "a pane near the top edge moves to another edge");
        for i in 0..placed.len() {
            let rect = placed[i].expect("placed strip");
            assert!(encloses(bounds, rect), "strip {i} stays inside bounds: {rect:?}");
            for owner in owners {
                assert!(!intersects(rect, owner), "strip {i} must not cover terminal {owner:?}");
            }
            for j in 0..i {
                assert!(!intersects(rect, placed[j].unwrap()), "strips {i} and {j} must not overlap");
            }
        }
    }

    #[test]
    fn status_strip_avoids_larger_background_obstacle() {
        let owner = [150., 150., 200., 150.];
        let obstacles = [owner, [100., 36., 400., 110.]];
        let bounds = [0., 36., 700., 400.];
        let strip = Strip { owner, desired: [150., 83., 108., 64.], previous: None };
        let rect = place(&[strip], bounds, &obstacles, &[])[0].expect("free space along another edge");
        assert!(encloses(bounds, rect));
        for obstacle in obstacles {
            assert!(!intersects(rect, obstacle), "background obstacle {obstacle:?} must stay unobscured");
        }
    }

    #[test]
    fn status_strip_prefers_clear_ports_and_allows_port_overlap_as_last_resort() {
        let owner = [130., 120., 240., 180.];
        let desired = [130., 53., 108., 64.];
        let strip = Strip { owner, desired, previous: None };
        let ports = [desired];
        let clear = place(&[strip], [0., 36., 700., 400.], &[], &ports)[0].expect("clear edge");
        assert!(!intersects(clear, ports[0]), "another edge beats covering a port");

        let tight = [130., 53., 108., 67.];
        let last_resort = place(&[strip], tight, &[], &ports)[0];
        assert_eq!(last_resort, Some(desired), "port overlap is allowed when no clear placement fits");
    }

    #[test]
    fn status_strip_prefers_bottom_edge_over_neighbor_corner_and_side_port() {
        let owner = [190., 220., 190., 110.];
        let obstacles = [owner, [190., 107., 190., 110.], [383., 107., 190., 223.]];
        let ports = [[179., 268., 12., 14.]];
        let strip = Strip { owner, desired: [190., 133., 108., 84.], previous: None };
        let placed = place(&[strip], [0., 0., 700., 450.], &obstacles, &ports);
        assert_eq!(placed, [Some([190., 333., 108., 84.])]);
    }

    #[test]
    fn status_strip_corner_remains_available_when_edges_are_blocked() {
        let owner = [190., 220., 190., 110.];
        let obstacles = [owner, [190., 107., 190., 110.]];
        let ports = [[179., 268., 12., 14.]];
        let strip = Strip { owner, desired: [190., 133., 108., 84.], previous: None };
        let bounds = [0., 0., 380., 330.];
        let rect = place(&[strip], bounds, &obstacles, &ports)[0]
            .expect("corner fallback remains available when full edges are blocked");
        assert!(encloses(bounds, rect));
        assert!(
            rect[0] < owner[0] && rect[1] < owner[1],
            "fallback extends outside the owner's upper-left corner: {rect:?}"
        );
        for obstacle in obstacles {
            assert!(!intersects(rect, obstacle));
        }
    }
}
