//! Main View's tiles as shown while the docks slide (Cmd+B, sidebar folds).
//!
//! The workspace is laid out once, for the docks' final reservation (the
//! `target` area). While the docks' edges move, Main View's area on screen
//! is `current`. A [`TileSlide`] maps the target layout into it so the tiles'
//! outer edges follow `current` instead of the whole layout being shifted
//! (which left an empty strip, or cut tiles off, at the far side).
//!
//! Per axis the map is piecewise linear and the same for every tile, so
//! edges that line up in the target line up on screen:
//! - padding (target area edge to the nearest tile) and gaps between tiles
//!   keep their width in every row, also where two rows' gaps overlap or
//!   touch (those segments stay rigid for both);
//! - the tiles' own spans share the rest in proportion, so inner splits
//!   glide;
//! - it is exact at both ends: `current == target` shows the target rects.
//!
//! Contents stay at 1x: a frontend keeps each tile's content at its target
//! size, anchored at the shown tile's top-left corner and clipped to the
//! shown tile; extra space shows the tile's background. Floating windows keep
//! their size and move with the area's origin. Outside Main View (a navigated
//! view that does not follow the docks) use [`TileSlide::none`].
use crate::tiling::Rect;
use std::collections::BTreeMap;

/// Edges closer than this are the same edge.
const SAME_EDGE: f32 = 1e-3;
/// Space between neighbouring tiles in one row (or column) up to this wide
/// is a gap or padding and keeps its width; wider space that another row's
/// tile covers is that tile's own and scales with it.
const MAX_GAP: f32 = 64.0;

/// One axis: ascending `(target, shown)` stops, linear between them and a
/// plain shift beyond them; no stops is the identity.
#[derive(Clone, Debug, Default, PartialEq)]
struct AxisMap {
    stops: Vec<(f32, f32)>,
}

impl AxisMap {
    /// Maps the span `target` (start, length) onto `current` along `axis`
    /// (0: x, 1: y) of the tiles' rects.
    fn new(target: [f32; 2], current: [f32; 2], tiles: &[Rect], axis: usize) -> Self {
        let (a0, a1) = (target[0], target[0] + target[1]);
        let (b0, b1) = (current[0], current[0] + current[1].max(0.0));
        if !(a1 > a0) || !a0.is_finite() || !a1.is_finite() || !b0.is_finite() || !b1.is_finite() {
            return Self::default();
        }
        if (a0 - b0).abs() <= f32::EPSILON && (a1 - b1).abs() <= f32::EPSILON {
            return Self::default();
        }
        let tiles: Vec<Rect> = tiles
            .iter()
            .copied()
            .filter(|r| r.iter().all(|v| v.is_finite()) && r[2] > 0.0 && r[3] > 0.0)
            .collect();
        let spans: Vec<(f32, f32)> = tiles
            .iter()
            .map(|r| (r[axis], r[axis] + r[axis + 2]))
            .collect();
        let rigid = rigid_spans(&tiles, axis, a0, a1);
        let mut cuts = vec![a0, a1];
        for &(start, end) in &spans {
            for edge in [start, end] {
                if edge > a0 && edge < a1 {
                    cuts.push(edge);
                }
            }
        }
        cuts.sort_by(f32::total_cmp);
        cuts.dedup_by(|b, a| (*b - *a).abs() <= SAME_EDGE);
        if let Some(last) = cuts.last_mut() {
            *last = a1;
        }
        // A segment keeps its width when no tile covers it (padding, an empty
        // area) or it lies in a row's gap or padding: each row's gaps then
        // keep their width even where two rows' gaps overlap or touch.
        let fixed: Vec<bool> = cuts
            .windows(2)
            .map(|w| {
                let mid = (w[0] + w[1]) * 0.5;
                let inside = |&(s, e): &(f32, f32)| s < mid && mid < e;
                !spans.iter().any(inside) || rigid.iter().any(inside)
            })
            .collect();
        let length = |keep: bool| -> f32 {
            cuts.windows(2)
                .zip(&fixed)
                .filter(|(_, f)| **f == keep)
                .map(|(w, _)| w[1] - w[0])
                .sum()
        };
        let (kept, shared) = (length(true), length(false));
        let width = b1 - b0;
        // Too narrow for the padding and gaps: the tiles have no width and
        // the gaps share what there is (continuous with the wider case).
        let (tile_scale, gap_scale) = if shared > 0.0 && width >= kept {
            ((width - kept) / shared, 1.0)
        } else if kept > 0.0 {
            (0.0, width / kept)
        } else {
            let scale = width / (a1 - a0);
            (scale, scale)
        };
        let mut stops = Vec::with_capacity(cuts.len());
        let mut shown = b0;
        stops.push((a0, b0));
        for (w, &keep) in cuts.windows(2).zip(&fixed) {
            shown += (w[1] - w[0]) * if keep { gap_scale } else { tile_scale };
            stops.push((w[1], shown));
        }
        if let Some(last) = stops.last_mut() {
            last.1 = b1;
        }
        Self { stops }
    }

    fn map(&self, x: f32) -> f32 {
        let (Some(&first), Some(&last)) = (self.stops.first(), self.stops.last()) else {
            return x;
        };
        if x <= first.0 {
            return x - first.0 + first.1;
        }
        if x >= last.0 {
            return x - last.0 + last.1;
        }
        let i = self.stops.partition_point(|&(t, _)| t <= x).max(1);
        let ((t0, s0), (t1, s1)) = (self.stops[i - 1], self.stops[i]);
        if t1 - t0 <= f32::EPSILON {
            return s0;
        }
        s0 + (x - t0) * (s1 - s0) / (t1 - t0)
    }

    /// The inverse of [`Self::map`]: the target coordinate shown at `x`.
    /// Shown coordinates never decrease along the target, so it is unique
    /// except over a segment squeezed to no width (an area too narrow for its
    /// gaps), which maps back to that segment's end.
    fn unmap(&self, x: f32) -> f32 {
        let (Some(&first), Some(&last)) = (self.stops.first(), self.stops.last()) else {
            return x;
        };
        if x <= first.1 {
            return x - first.1 + first.0;
        }
        if x >= last.1 {
            return x - last.1 + last.0;
        }
        // The first stop shown past `x`; the one before shows at or before it.
        let i = self.stops.partition_point(|&(_, s)| s <= x).clamp(1, self.stops.len() - 1);
        let ((t0, s0), (t1, s1)) = (self.stops[i - 1], self.stops[i]);
        if s1 - s0 <= f32::EPSILON {
            return t1;
        }
        t0 + (x - s0) * (t1 - t0) / (s1 - s0)
    }

    /// The shift of the area's start.
    fn shift(&self) -> f32 {
        self.stops.first().map_or(0.0, |&(t, s)| s - t)
    }
}

/// The spans along `axis` that keep their width: each tile's gap to its
/// nearest neighbour after it in the same row (sharing some of the other
/// axis), and its padding to the area's edge where no tile is beyond it.
/// O(n²) in the tiles; Main View holds tens.
fn rigid_spans(tiles: &[Rect], axis: usize, a0: f32, a1: f32) -> Vec<(f32, f32)> {
    let other = 1 - axis;
    let same_row = |p: &Rect, q: &Rect| {
        (p[other] + p[other + 2]).min(q[other] + q[other + 2]) - p[other].max(q[other]) > SAME_EDGE
    };
    let mut rigid = Vec::new();
    for (i, p) in tiles.iter().enumerate() {
        let (start, end) = (p[axis], p[axis] + p[axis + 2]);
        let mut next = a1;
        let mut before = false;
        for (j, q) in tiles.iter().enumerate() {
            if j == i || !same_row(p, q) {
                continue;
            }
            if q[axis] >= end - SAME_EDGE {
                next = next.min(q[axis]);
            }
            before |= q[axis] + q[axis + 2] <= start + SAME_EDGE;
        }
        if next - end > SAME_EDGE && next - end <= MAX_GAP {
            rigid.push((end, next));
        }
        if !before && start - a0 > SAME_EDGE && start - a0 <= MAX_GAP {
            rigid.push((a0, start));
        }
    }
    rigid
}

/// Main View's target layout mapped into its area on screen; see the module.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TileSlide {
    x: AxisMap,
    y: AxisMap,
}

impl TileSlide {
    /// Shows every rect as laid out: Main View at rest, or a view that does
    /// not follow the docks.
    pub fn none() -> Self {
        Self::default()
    }

    /// Maps `target` (Main View's area the layout is for) onto `current`
    /// (its area on screen now), given the tiled windows' target rects.
    /// Floating windows are not tiles; leave them out.
    pub fn new(target: Rect, current: Rect, tiles: impl IntoIterator<Item = Rect>) -> Self {
        let tiles: Vec<Rect> = tiles.into_iter().collect();
        Self {
            x: AxisMap::new([target[0], target[2]], [current[0], current[2]], &tiles, 0),
            y: AxisMap::new([target[1], target[3]], [current[1], current[3]], &tiles, 1),
        }
    }

    /// Whether every rect shows as laid out.
    pub fn is_identity(&self) -> bool {
        self.x.stops.is_empty() && self.y.stops.is_empty()
    }

    /// A tiled window's rect on screen: its edges mapped.
    pub fn tile(&self, r: Rect) -> Rect {
        if self.is_identity() {
            return r;
        }
        let (left, top) = (self.x.map(r[0]), self.y.map(r[1]));
        let (right, bottom) = (self.x.map(r[0] + r[2]), self.y.map(r[1] + r[3]));
        [left, top, (right - left).max(0.0), (bottom - top).max(0.0)]
    }

    /// A floating window's rect on screen: its size, moved with the area's
    /// origin.
    pub fn floating(&self, r: Rect) -> Rect {
        [r[0] + self.x.shift(), r[1] + self.y.shift(), r[2], r[3]]
    }

    /// A point inside the tiles (a graph bend, a port) on screen; the same
    /// map as the tiles' edges.
    pub fn point(&self, p: [f32; 2]) -> [f32; 2] {
        [self.x.map(p[0]), self.y.map(p[1])]
    }

    /// The laid-out point shown at `p` (a pointer or pinch point on screen):
    /// the inverse of [`Self::point`], also beyond the area (a plain shift).
    /// Only where the area is too narrow for the gaps, so tiles show with no
    /// width, do several laid-out points share one on screen; that one maps
    /// back to the end of the squeezed span.
    pub fn laid_point(&self, p: [f32; 2]) -> [f32; 2] {
        [self.x.unmap(p[0]), self.y.unmap(p[1])]
    }

    /// The laid-out point shown at `p` on a floating window: the inverse of
    /// [`Self::floating`], the area's shift taken off. Inside Main View it
    /// differs from [`Self::laid_point`]; beyond it they agree.
    pub fn laid_floating(&self, p: [f32; 2]) -> [f32; 2] {
        [p[0] - self.x.shift(), p[1] - self.y.shift()]
    }

    /// [`Self::point`] for a whole path in place; an axis the slide leaves
    /// alone is not touched.
    pub fn points(&self, points: &mut [[f32; 2]]) {
        for (axis, map) in [(0, &self.x), (1, &self.y)] {
            if map.stops.is_empty() {
                continue;
            }
            for p in points.iter_mut() {
                p[axis] = map.map(p[axis]);
            }
        }
    }

    /// A route laid out between two windows (a graph wire), mapped in place
    /// to how it is drawn: every point maps with the tiles ([`Self::point`]),
    /// then each end moves onto `ends`, where its window draws it. A slid
    /// tile keeps its ports' row offsets in points (the tile map would scale
    /// them); a floating window only moves with the area. The two moves blend
    /// smoothly along the laid-out route, so a bend near one end follows that
    /// end and the far end stays. A route without length blends by point
    /// index, so both ends still land on `ends`.
    ///
    /// Generic over the frontend's point type (`[f32; 2]`, glam's `Vec2`),
    /// so a path maps without a copy.
    pub fn route<P: Copy + Into<[f32; 2]> + From<[f32; 2]>>(&self, points: &mut [P], ends: [[f32; 2]; 2]) {
        let (Some(&first), Some(&last)) = (points.first(), points.last()) else { return };
        let lifts = self.lifts(first.into(), last.into(), ends);
        let blend = Blend::new(points);
        let (mut previous, mut along) = (first.into(), 0.0);
        for (i, p) in points.iter_mut().enumerate() {
            let laid: [f32; 2] = (*p).into();
            along += distance(previous, laid);
            previous = laid;
            *p = P::from(lifted(self.point(laid), lifts, blend.weight(i as f32, along)));
        }
    }

    /// A mark beside or on the laid-out `route` (a received marker), as
    /// [`Self::route`] draws that route to `ends`: it moves as the route's
    /// nearest point does.
    pub fn route_mark<P: Copy + Into<[f32; 2]>>(&self, route: &[P], ends: [[f32; 2]; 2], mark: [f32; 2]) -> [f32; 2] {
        let (Some(&first), Some(&last)) = (route.first(), route.last()) else { return self.point(mark) };
        let lifts = self.lifts(first.into(), last.into(), ends);
        if lifts == [[0.0; 2]; 2] {
            return self.point(mark);
        }
        let (mut best, mut at) = (f32::INFINITY, (0.0, 0.0));
        let mut along = 0.0;
        for (i, pair) in route.windows(2).enumerate() {
            let pair: [[f32; 2]; 2] = [pair[0].into(), pair[1].into()];
            let segment = [pair[1][0] - pair[0][0], pair[1][1] - pair[0][1]];
            let squared = segment[0] * segment[0] + segment[1] * segment[1];
            let t = if squared > 0.0 {
                (((mark[0] - pair[0][0]) * segment[0] + (mark[1] - pair[0][1]) * segment[1]) / squared).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let near = [pair[0][0] + segment[0] * t, pair[0][1] + segment[1] * t];
            let gap = distance(near, mark);
            let length = squared.sqrt();
            if gap < best {
                (best, at) = (gap, (i as f32 + t, along + length * t));
            }
            along += length;
        }
        lifted(self.point(mark), lifts, Blend::new(route).weight(at.0, at.1))
    }

    /// The point `along` (laid-out length, clamped) on `route` as
    /// [`Self::route`] draws it to `ends` (a queue indicator): on the drawn
    /// segment between its two drawn points, as far along it as on the
    /// laid-out one, so it stays on the line drawn.
    pub fn route_at<P: Copy + Into<[f32; 2]>>(&self, route: &[P], ends: [[f32; 2]; 2], along: f32) -> [f32; 2] {
        let (Some(&first), Some(&last)) = (route.first(), route.last()) else { return [0.0; 2] };
        let lifts = self.lifts(first.into(), last.into(), ends);
        let blend = Blend::new(route);
        let along = along.clamp(0.0, blend.total);
        let drawn = |index: usize, at: f32| lifted(self.point(route[index].into()), lifts, blend.weight(index as f32, at));
        let mut walked = 0.0;
        for (i, pair) in route.windows(2).enumerate() {
            let length = distance(pair[0].into(), pair[1].into());
            if length > 0.0 && walked + length >= along {
                let (a, b) = (drawn(i, walked), drawn(i + 1, walked + length));
                let t = (along - walked) / length;
                return [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
            }
            walked += length;
        }
        // No length to walk: the route's start, as drawn.
        drawn(0, 0.0)
    }

    /// How far each end of a route from `first` to `last` moves past the
    /// tile map to land on `ends`.
    fn lifts(&self, first: [f32; 2], last: [f32; 2], ends: [[f32; 2]; 2]) -> [[f32; 2]; 2] {
        let (from, to) = (self.point(first), self.point(last));
        [[ends[0][0] - from[0], ends[0][1] - from[1]], [ends[1][0] - to[0], ends[1][1] - to[1]]]
    }
}

fn distance(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// `p` moved by the start's lift, fading out, and the end's, fading in, at `w`.
fn lifted(p: [f32; 2], [start, end]: [[f32; 2]; 2], w: f32) -> [f32; 2] {
    std::array::from_fn(|axis| p[axis] + start[axis] * (1.0 - w) + end[axis] * w)
}

/// How far along a laid-out route a point is, for [`TileSlide::route`]'s
/// blend: by length, or by point index when the route has none.
struct Blend {
    total: f32,
    last: f32,
}

impl Blend {
    fn new<P: Copy + Into<[f32; 2]>>(route: &[P]) -> Self {
        let total = route.windows(2).map(|pair| distance(pair[0].into(), pair[1].into())).sum();
        Self { total, last: route.len().saturating_sub(1) as f32 }
    }

    /// The blend weight (smoothstep) at point `index` (fractional between
    /// points), `along` the route.
    fn weight(&self, index: f32, along: f32) -> f32 {
        let t = if self.total > SAME_EDGE {
            along / self.total
        } else if self.last > 0.0 {
            index / self.last
        } else {
            0.0
        };
        let t = t.clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    }
}

/// Main View's area as a dock slide shows its tiles: the `current` that
/// [`TileSlide::new`] maps `area` onto, in canvas units.
///
/// - `area` laid out for this window's target docks (`laid_out`, within
///   half a point): its top-left stays where `projection` (`(scale, ox, oy)`,
///   `screen = (ox, oy) + (canvas - area.xy) * scale`) draws it and its far
///   edges are those of `on_screen`, the area the docks leave now, in the
///   projection's screen space. The tiles ride the docks' edges.
/// - Any other area (another window's size, or one not reflowed yet) is
///   fixed: `area` itself, the identity. Main View's camera scales it
///   (`motion::dock_slide_framing`) and its letterbox stays; stretching its
///   tiles to the docks' edges would jump back as the slide lands.
pub fn sliding_area(area: Rect, (scale, ox, oy): (f32, f32, f32), on_screen: Rect, laid_out: Rect) -> Rect {
    let local = (0..4).all(|i| (area[i] - laid_out[i]).abs() <= 0.5);
    if !local || !(scale > 0.0) {
        return area;
    }
    let right = area[0] + (on_screen[0] + on_screen[2] - ox) / scale;
    let bottom = area[1] + (on_screen[1] + on_screen[3] - oy) / scale;
    [area[0], area[1], right - area[0], bottom - area[1]]
}

/// Every window's rect on screen while Main View shows `current` instead of
/// `target`: `tiled` are mapped as tiles, `floating` move with the origin.
pub fn slide_tiles(
    target: Rect,
    current: Rect,
    tiled: &BTreeMap<String, Rect>,
    floating: &BTreeMap<String, Rect>,
) -> BTreeMap<String, Rect> {
    let slide = TileSlide::new(target, current, tiled.values().copied());
    let mut out: BTreeMap<String, Rect> = tiled
        .iter()
        .map(|(k, &r)| (k.clone(), slide.tile(r)))
        .collect();
    out.extend(
        floating
            .iter()
            .map(|(k, &r)| (k.clone(), slide.floating(r))),
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAD: f32 = 4.0;
    const GAP: f32 = 8.0;

    fn close(a: Rect, b: Rect) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() <= 1e-3)
    }

    /// Two columns over Main View's `area`, `PAD` inside it, `GAP` apart;
    /// the right column split in two rows.
    fn layout(area: Rect) -> BTreeMap<String, Rect> {
        let [x, y, w, h] = area;
        let column = (w - 2.0 * PAD - GAP) * 0.5;
        let row = (h - 2.0 * PAD - GAP) * 0.5;
        let right = x + PAD + column + GAP;
        BTreeMap::from([
            ("t1".to_string(), [x + PAD, y + PAD, column, h - 2.0 * PAD]),
            ("t2".to_string(), [right, y + PAD, column, row]),
            ("t3".to_string(), [right, y + PAD + row + GAP, column, row]),
        ])
    }

    // Left sidebar shown: Main View starts right of it.
    const SHOWN: Rect = [316.0, 50.0, 908.0, 738.0];
    const HIDDEN: Rect = [8.0, 50.0, 1264.0, 738.0];

    #[test]
    fn at_rest_every_rect_shows_as_laid_out() {
        let tiles = layout(SHOWN);
        let slide = TileSlide::new(SHOWN, SHOWN, tiles.values().copied());
        assert!(slide.is_identity());
        assert_eq!(slide_tiles(SHOWN, SHOWN, &tiles, &BTreeMap::new()), tiles);
        assert!(TileSlide::none().is_identity());
        assert_eq!(TileSlide::none().tile(tiles["t1"]), tiles["t1"]);
    }

    /// Showing the sidebar: the narrower final layout fills the wider area
    /// the docks leave at first, edge to edge, instead of leaving a strip.
    #[test]
    fn tiles_fill_the_area_on_screen_with_padding_and_gaps_kept() {
        for (target, current) in [(SHOWN, HIDDEN), (HIDDEN, SHOWN)] {
            let tiles = layout(target);
            let shown = slide_tiles(target, current, &tiles, &BTreeMap::new());
            let (t1, t2, t3) = (shown["t1"], shown["t2"], shown["t3"]);
            assert!(
                (t1[0] - (current[0] + PAD)).abs() < 1e-3,
                "left padding kept: {t1:?}"
            );
            assert!(
                (t2[0] + t2[2] - (current[0] + current[2] - PAD)).abs() < 1e-3,
                "right edge follows the area: {t2:?}"
            );
            assert!(
                (t2[0] - (t1[0] + t1[2]) - GAP).abs() < 1e-3,
                "column gap kept"
            );
            assert!((t3[1] - (t2[1] + t2[3]) - GAP).abs() < 1e-3, "row gap kept");
            assert!((t1[2] - t2[2]).abs() < 1e-3, "an even split stays even");
            assert!(
                close(
                    [t1[1], t1[3], 0.0, 0.0],
                    [tiles["t1"][1], tiles["t1"][3], 0.0, 0.0]
                ),
                "a horizontal slide keeps rows"
            );
            assert!(
                close(t2, [t3[0], t2[1], t3[2], t2[3]]),
                "stacked tiles keep one column"
            );
        }
    }

    #[test]
    fn landing_four_thousandths_past_the_last_slide_frame_restores_both_edges() {
        let rest = [0., 0., 784., 474.];
        let previous = [0., 0., 783.996, 473.996];
        let sliding = TileSlide::new(rest, previous, [rest]);
        let shown = sliding.tile(rest);
        assert_eq!([shown[2].floor(), shown[3].floor()], [783., 473.]);
        let landed = TileSlide::new(rest, rest, [rest]);
        assert_eq!(landed.tile(rest), rest);
        assert_eq!(landed.point([784., 474.]), [784., 474.]);
        assert_eq!(landed.tile(landed.tile(rest)), rest);
    }

    /// Along a slide the edges glide: each moves one way, from where the
    /// start area puts it to its layout edge, which it ends on exactly.
    #[test]
    fn edges_glide_and_land_on_the_layout() {
        let tiles = layout(SHOWN);
        let edges = |r: Rect| [r[0], r[1], r[0] + r[2], r[1] + r[3]];
        let frames: Vec<BTreeMap<String, Rect>> = (0..=20)
            .map(|step| {
                let f = step as f32 / 20.0;
                let current: Rect = std::array::from_fn(|i| HIDDEN[i] + (SHOWN[i] - HIDDEN[i]) * f);
                slide_tiles(SHOWN, current, &tiles, &BTreeMap::new())
            })
            .collect();
        for key in tiles.keys() {
            let (first, last) = (edges(frames[0][key]), edges(frames[20][key]));
            for pair in frames.windows(2) {
                let (a, b) = (edges(pair[0][key]), edges(pair[1][key]));
                for i in 0..4 {
                    assert!(
                        (b[i] - a[i]) * (last[i] - first[i]) >= -1e-3,
                        "{key} edge {i} moves one way"
                    );
                }
            }
            assert!(
                close(frames[20][key], tiles[key]),
                "{key} lands on its layout rect"
            );
        }
    }

    #[test]
    fn floating_windows_keep_their_size_and_move_with_the_origin() {
        let tiles = layout(SHOWN);
        let floating = BTreeMap::from([("t9".to_string(), [600.0, 200.0, 320.0, 240.0])]);
        let shown = slide_tiles(SHOWN, HIDDEN, &tiles, &floating);
        assert_eq!(shown["t9"], [600.0 - 308.0, 200.0, 320.0, 240.0]);
    }

    #[test]
    fn points_follow_the_tile_edges() {
        let tiles = layout(SHOWN);
        let slide = TileSlide::new(SHOWN, HIDDEN, tiles.values().copied());
        let t2 = tiles["t2"];
        let shown = slide.tile(t2);
        assert_eq!(slide.point([t2[0], t2[1]]), [shown[0], shown[1]]);
        let end = slide.point([t2[0] + t2[2], t2[1] + t2[3]]);
        assert!(
            (end[0] - (shown[0] + shown[2])).abs() < 1e-3
                && (end[1] - (shown[1] + shown[3])).abs() < 1e-3
        );
    }

    /// An area narrower than the padding and gaps scales everything alike
    /// and still ends at its edges.
    #[test]
    fn a_tiny_area_scales_everything() {
        let tiles = layout(SHOWN);
        let current = [316.0, 50.0, 12.0, 738.0];
        let shown = slide_tiles(SHOWN, current, &tiles, &BTreeMap::new());
        for r in shown.values() {
            assert!(
                r[0] >= current[0] - 1e-3 && r[0] + r[2] <= current[0] + current[2] + 1e-3,
                "{r:?} stays inside"
            );
        }
    }

    #[test]
    fn no_tiles_moves_with_the_area() {
        let slide = TileSlide::new(SHOWN, HIDDEN, []);
        let shown = slide.tile([316.0, 50.0, 908.0, 738.0]);
        assert!(
            close(shown, HIDDEN),
            "the area itself maps onto the area: {shown:?}"
        );
    }

    fn right(r: Rect) -> f32 {
        r[0] + r[2]
    }

    fn bottom(r: Rect) -> f32 {
        r[1] + r[3]
    }

    /// The area between `from` and `to`, `f` of the way.
    fn between(from: Rect, to: Rect, f: f32) -> Rect {
        std::array::from_fn(|i| from[i] + (to[i] - from[i]) * f)
    }

    /// Two rows split at slightly different points; `offset` moves the
    /// lower split: 4 makes the rows' 8 px gaps overlap by half, 8 makes
    /// them touch.
    fn staggered(offset: f32) -> Vec<Rect> {
        let (top, row) = (SHOWN[1] + PAD, 361.0);
        let lower = top + row + GAP;
        vec![
            [320.0, top, 446.0, row],
            [774.0, top, 446.0, row],
            [320.0, lower, 446.0 + offset, row],
            [774.0 + offset, lower, 446.0 - offset, row],
        ]
    }

    /// Each row keeps its own 8 px gap, also where two rows' gaps overlap or
    /// touch (scaling the overlap once widened both to 9.6 px), and the
    /// lower split stays the same distance right of the upper one.
    #[test]
    fn overlapping_and_touching_row_gaps_keep_their_width() {
        for offset in [4.0, 8.0, 2.0] {
            let tiles = staggered(offset);
            for current in [
                HIDDEN,
                between(HIDDEN, SHOWN, 0.5),
                [160.0, 50.0, 700.0, 738.0],
            ] {
                let slide = TileSlide::new(SHOWN, current, tiles.iter().copied());
                let s: Vec<Rect> = tiles.iter().map(|&r| slide.tile(r)).collect();
                for (a, b) in [(0, 1), (2, 3)] {
                    let gap = s[b][0] - right(s[a]);
                    assert!(
                        (gap - GAP).abs() < 1e-3,
                        "offset {offset}, {current:?}: row gap {gap}"
                    );
                }
                let stagger = right(s[2]) - right(s[0]);
                assert!(
                    (stagger - offset).abs() < 1e-3,
                    "offset {offset}: the splits keep {stagger} apart"
                );
                assert!(
                    (right(s[1]) - (right(current) - PAD)).abs() < 1e-3
                        && (s[0][0] - (current[0] + PAD)).abs() < 1e-3
                );
            }
        }
    }

    /// A T junction (two tiles over one full-width tile) keeps both gaps
    /// and the padding while the docks slide on both axes.
    #[test]
    fn t_junctions_keep_gaps_in_both_axes() {
        let (top, row) = (SHOWN[1] + PAD, 361.0);
        let tiles = [
            [320.0, top, 446.0, row],
            [774.0, top, 446.0, row],
            [320.0, top + row + GAP, 900.0, row],
        ];
        let current = [8.0, 8.0, 1264.0, 780.0];
        let slide = TileSlide::new(SHOWN, current, tiles);
        let s: Vec<Rect> = tiles.iter().map(|&r| slide.tile(r)).collect();
        assert!((s[1][0] - right(s[0]) - GAP).abs() < 1e-3, "column gap");
        for upper in [0, 1] {
            assert!(
                (s[2][1] - bottom(s[upper]) - GAP).abs() < 1e-3,
                "row gap under tile {upper}"
            );
        }
        assert!(
            (s[0][1] - (current[1] + PAD)).abs() < 1e-3
                && (bottom(s[2]) - (bottom(current) - PAD)).abs() < 1e-3,
            "top and bottom padding"
        );
        assert!(
            (right(s[2]) - right(s[1])).abs() < 1e-3,
            "the full-width tile ends with the row above"
        );
    }

    /// Past the point where only padding and gaps fit, tiles stay at no
    /// width and the gaps shrink: no frame jumps (it once snapped to an even
    /// scale, 0 to 7.6 px wide in half a pixel of area) or inverts.
    #[test]
    fn a_too_narrow_area_shrinks_continuously() {
        let tiles = layout(SHOWN);
        let shown =
            |width: f32| slide_tiles(SHOWN, [316.0, 50.0, width, 738.0], &tiles, &BTreeMap::new());
        let kept = 2.0 * PAD + GAP;
        for (a, b) in [(kept + 0.5, kept), (kept, kept - 0.5), (kept - 0.5, 1.0)] {
            let (wide, narrow) = (shown(a), shown(b));
            for key in tiles.keys() {
                for i in 0..4 {
                    assert!(
                        (wide[key][i] - narrow[key][i]).abs() <= (a - b) + 1e-3,
                        "{key} moves at most as the area at {a} -> {b}"
                    );
                }
                assert!(narrow[key][2] >= 0.0 && narrow[key][3] >= 0.0);
            }
        }
    }

    #[test]
    fn a_path_maps_in_one_call_like_its_points() {
        let tiles = staggered(4.0);
        let slide = TileSlide::new(SHOWN, HIDDEN, tiles.iter().copied());
        let path = [[300.0, 60.0], [770.0, 415.0], [1230.0, 790.0]];
        let mut mapped = path;
        slide.points(&mut mapped);
        for (p, m) in path.iter().zip(mapped) {
            assert_eq!(slide.point(*p), m);
        }
        let mut still = path;
        TileSlide::none().points(&mut still);
        assert_eq!(still, path);
    }

    /// Laid-out samples on both axes of `tiles` in `target`: every tile edge,
    /// a point just inside each, the gaps' and paddings' middles, tile
    /// centres, and points beyond the area on each side.
    fn samples(target: Rect, tiles: &[Rect]) -> Vec<[f32; 2]> {
        let mut out = vec![
            [target[0] - 120.0, target[1] - 90.0],
            [target[0], target[1]],
            [right(target), bottom(target)],
            [right(target) + 75.0, bottom(target) + 40.0],
        ];
        for r in tiles {
            let (l, t, rr, b) = (r[0], r[1], right(*r), bottom(*r));
            for p in [
                [l, t], [rr, b], [l + 0.25, t + 0.25], [rr - 0.25, b - 0.25],
                [(l + rr) * 0.5, (t + b) * 0.5], [l - GAP * 0.5, t - GAP * 0.5],
                [rr + GAP * 0.5, b + GAP * 0.5], [l - PAD * 0.5, b + PAD * 0.5],
            ] {
                out.push(p);
            }
        }
        out
    }

    fn near_within(a: [f32; 2], b: [f32; 2], tolerance: f32) -> bool {
        (a[0] - b[0]).abs() <= tolerance && (a[1] - b[1]).abs() <= tolerance
    }

    /// A pointer on a shown tile, gap, padding or outside the area maps back
    /// to the laid-out point that shows there, and forward again, both ways
    /// of the slide and mid-slide; at rest it is the identity.
    #[test]
    fn laid_point_inverts_point_at_edges_gaps_and_outside() {
        for (target, start) in [(SHOWN, HIDDEN), (HIDDEN, SHOWN)] {
            let tiles: Vec<Rect> = layout(target).into_values().collect();
            for f in [0.0, 0.3, 0.7] {
                let current = between(start, target, f);
                let slide = TileSlide::new(target, current, tiles.iter().copied());
                assert!(!slide.is_identity());
                for p in samples(target, &tiles) {
                    let back = slide.laid_point(slide.point(p));
                    assert!(near_within(back, p, 1e-2), "{f}: {p:?} -> {:?} -> {back:?}", slide.point(p));
                }
                // Shown points across the window, also between stops.
                for i in 0..=80 {
                    let s = [current[0] - 60.0 + i as f32 * (current[2] + 120.0) / 80.0, current[1] + i as f32 * 9.5 - 30.0];
                    let again = slide.point(slide.laid_point(s));
                    assert!(near_within(again, s, 1e-2), "{f}: shown {s:?} -> {again:?}");
                }
            }
            let rest = TileSlide::new(target, target, tiles.iter().copied());
            for p in samples(target, &tiles) {
                assert_eq!(rest.laid_point(p), p, "at rest");
                assert_eq!(TileSlide::none().laid_point(p), p);
            }
        }
    }

    /// The area beyond the tiles (and the tiles' outer edges) shifts with
    /// the area exactly, so a pointer outside Main View maps by the shift.
    #[test]
    fn laid_point_outside_the_area_is_the_shift() {
        let tiles: Vec<Rect> = layout(SHOWN).into_values().collect();
        let slide = TileSlide::new(SHOWN, HIDDEN, tiles.iter().copied());
        assert_eq!(slide.laid_point([HIDDEN[0] - 50.0, HIDDEN[1] - 20.0]), [SHOWN[0] - 50.0, SHOWN[1] - 20.0]);
        assert_eq!(slide.laid_point([right(HIDDEN) + 30.0, 400.0])[0], right(SHOWN) + 30.0);
        assert_eq!(slide.laid_point([HIDDEN[0], HIDDEN[1]]), [SHOWN[0], SHOWN[1]]);
    }

    /// A pointer on a floating window maps back by the area's shift alone,
    /// so the window's grab point stays put mid-slide; inside the tiles that
    /// is not the tile inverse.
    #[test]
    fn laid_floating_inverts_floating() {
        let tiles: Vec<Rect> = layout(SHOWN).into_values().collect();
        for f in [0.0, 0.4, 0.9] {
            let slide = TileSlide::new(SHOWN, between(HIDDEN, SHOWN, f), tiles.iter().copied());
            let window = [700.0, 300.0, 320.0, 200.0];
            let shown = slide.floating(window);
            for grab in [[0.0, 0.0], [160.0, 19.0], [320.0, 200.0]] {
                let at = [shown[0] + grab[0], shown[1] + grab[1]];
                assert!(near_within(slide.laid_floating(at), [window[0] + grab[0], window[1] + grab[1]], 1e-3), "{f}: {grab:?}");
            }
            let outside = [HIDDEN[0] - 40.0, HIDDEN[1] - 10.0];
            assert!(near_within(slide.laid_floating(outside), slide.laid_point(outside), 1e-3), "{f}: outside");
        }
        let slide = TileSlide::new(SHOWN, HIDDEN, tiles.iter().copied());
        let inside = [900.0, 400.0];
        assert!((slide.laid_floating(inside)[0] - slide.laid_point(inside)[0]).abs() > 1.0, "tile inverse differs inside");
        assert_eq!(TileSlide::none().laid_floating(inside), inside);
    }

    /// Too narrow for the gaps: tiles show with no width, so their laid-out
    /// span shares one shown point. Every shown point still maps back to a
    /// laid-out point that shows there, and the inverse never goes back.
    #[test]
    fn laid_point_stays_consistent_where_tiles_have_no_width() {
        let tiles: Vec<Rect> = layout(SHOWN).into_values().collect();
        for width in [16.0, 10.0, 3.0] {
            let current = [316.0, 50.0, width, 738.0];
            let slide = TileSlide::new(SHOWN, current, tiles.iter().copied());
            let mut previous = f32::NEG_INFINITY;
            for i in 0..=200 {
                let x = current[0] - 20.0 + i as f32 * (width + 40.0) / 200.0;
                let laid = slide.laid_point([x, 300.0]);
                assert!((slide.point(laid)[0] - x).abs() <= 1e-3, "{width}: {x} -> {laid:?}");
                assert!(laid[0] >= previous - 1e-3, "{width}: monotone at {x}");
                previous = laid[0];
            }
        }
    }

    /// Generated nested layouts: every tile corner and centre, and its
    /// neighbouring gaps, round-trip mid-slide on both axes.
    #[test]
    fn laid_point_round_trips_generated_layouts() {
        let mut rng = Rng(0x2545_f491_4f6c_dd1d);
        for _ in 0..150 {
            let width = rng.pick(&[400.0, 908.0, 1264.0, 1920.0]);
            let height = rng.pick(&[300.0, 738.0, 1000.0]);
            let target = [rng.pick(&[0.0, 48.0, 316.0]), 50.0, width, height];
            let mut tiles = Vec::new();
            split([target[0] + PAD, target[1] + PAD, width - 2.0 * PAD, height - 2.0 * PAD], rng.pick(&[2, 3, 4]), &mut rng, &mut tiles);
            tiles.retain(|r| r[2] > 0.0 && r[3] > 0.0);
            let start = [target[0] - rng.pick(&[308.0, -308.0, 600.0]), target[1] - rng.pick(&[0.0, 42.0]), (width + rng.pick(&[356.0, -200.0])).max(240.0), height];
            let current = between(start, target, rng.pick(&[0.0, 0.4, 0.8]));
            let slide = TileSlide::new(target, current, tiles.iter().copied());
            for p in samples(target, &tiles) {
                let shown = slide.point(p);
                let back = slide.laid_point(shown);
                // Exact where the span has width; else it shows at the same point.
                assert!(near_within(back, p, 0.05) || near_within(slide.point(back), shown, 1e-3), "{p:?} -> {shown:?} -> {back:?}");
            }
        }
    }

    /// Deterministic xorshift for the generated layouts.
    struct Rng(u64);
    impl Rng {
        fn unit(&mut self) -> f32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 40) as f32 / (1u64 << 24) as f32
        }
        fn pick<T: Copy>(&mut self, from: &[T]) -> T {
            from[((self.unit() * from.len() as f32) as usize).min(from.len() - 1)]
        }
    }

    /// A nested split of `area` with uneven, whole-pixel weights and
    /// `GAP` gaps, as Main View's tiling lays them out.
    fn split(area: Rect, depth: u32, rng: &mut Rng, out: &mut Vec<Rect>) {
        let [x, y, w, h] = area;
        if depth == 0 || (w < 120.0 && h < 120.0) || rng.unit() < 0.25 {
            out.push(area);
            return;
        }
        let axis = if (w >= h) == (rng.unit() < 0.7) { 0 } else { 1 };
        let n = rng.pick(&[2usize, 2, 3]);
        let weights: Vec<f32> = (0..n).map(|_| 0.2 + 0.8 * rng.unit()).collect();
        let total: f32 = weights.iter().sum();
        let (start, length) = if axis == 0 { (x, w) } else { (y, h) };
        let available = length - GAP * (n - 1) as f32;
        if available < 24.0 * n as f32 {
            out.push(area);
            return;
        }
        let mut at = start;
        for (i, weight) in weights.iter().enumerate() {
            let size = if i + 1 < n {
                (available * weight / total).round()
            } else {
                start + length - at
            };
            let child = if axis == 0 {
                [at, y, size, h]
            } else {
                [x, at, w, size]
            };
            split(child, depth - 1, rng, out);
            at += size + GAP;
        }
    }

    /// For each tile, its gap to the nearest tile after it in the same row
    /// along `axis`: (tile, neighbour, gap).
    fn row_gaps(tiles: &[Rect], axis: usize) -> Vec<(usize, usize, f32)> {
        let other = 1 - axis;
        let mut gaps = Vec::new();
        for (i, p) in tiles.iter().enumerate() {
            let end = p[axis] + p[axis + 2];
            let next = tiles
                .iter()
                .enumerate()
                .filter(|&(j, q)| {
                    j != i
                        && q[axis] >= end - 1e-3
                        && (p[other] + p[other + 2]).min(q[other] + q[other + 2])
                            - p[other].max(q[other])
                            > 1e-3
                })
                .min_by(|a, b| a.1[axis].total_cmp(&b.1[axis]));
            if let Some((j, q)) = next {
                gaps.push((i, j, q[axis] - end));
            }
        }
        gaps
    }

    /// Generated nested layouts from 400 px to 4K, sliding on both axes:
    /// every row keeps its gaps and padding, outer tiles follow the area,
    /// edges move one way, nothing inverts, and the last frame is the
    /// layout exactly (nothing jumps on landing).
    #[test]
    fn generated_layouts_keep_gaps_and_land_exactly() {
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        let mut largest = 0;
        for _ in 0..300 {
            let width = rng.pick(&[400.0, 908.0, 1264.0, 1920.0, 3840.0]);
            let height = rng.pick(&[300.0, 738.0, 1000.0, 2100.0]);
            let target = [rng.pick(&[0.0, 48.0, 316.0]), 50.0, width, height];
            let mut tiles = Vec::new();
            let inner = [
                target[0] + PAD,
                target[1] + PAD,
                width - 2.0 * PAD,
                height - 2.0 * PAD,
            ];
            split(inner, rng.pick(&[2, 3, 4]), &mut rng, &mut tiles);
            tiles.retain(|r| r[2] > 0.0 && r[3] > 0.0);
            largest = largest.max(tiles.len());
            let dx = rng.pick(&[308.0, -308.0, 600.0, -120.0]);
            let dw = rng.pick(&[356.0, -356.0, 700.0, -200.0]);
            let dy = rng.pick(&[0.0, 42.0, -42.0]);
            let start = [
                target[0] - dx,
                target[1] - dy,
                (width + dw).max(240.0),
                height + dy,
            ];
            let gaps = [row_gaps(&tiles, 0), row_gaps(&tiles, 1)];
            let frames: Vec<Vec<Rect>> = (0..=30)
                .map(|step| {
                    let slide = TileSlide::new(
                        target,
                        between(start, target, step as f32 / 30.0),
                        tiles.iter().copied(),
                    );
                    tiles.iter().map(|&r| slide.tile(r)).collect()
                })
                .collect();
            for (step, frame) in frames.iter().enumerate() {
                let current = between(start, target, step as f32 / 30.0);
                for r in frame {
                    assert!(r[2] >= 0.0 && r[3] >= 0.0, "no inverted tile: {r:?}");
                }
                for axis in 0..2 {
                    for &(i, j, gap) in gaps[axis].iter().filter(|g| g.2 <= MAX_GAP) {
                        let shown = frame[j][axis] - (frame[i][axis] + frame[i][axis + 2]);
                        assert!(
                            (shown - gap).abs() < 0.01,
                            "a {gap} px row gap shows {shown} px at step {step}"
                        );
                    }
                    let near = frame.iter().map(|r| r[axis]).fold(f32::INFINITY, f32::min);
                    let far = frame
                        .iter()
                        .map(|r| r[axis] + r[axis + 2])
                        .fold(f32::NEG_INFINITY, f32::max);
                    assert!(
                        (near - (current[axis] + PAD)).abs() < 0.01
                            && (far - (current[axis] + current[axis + 2] - PAD)).abs() < 0.01,
                        "outer tiles follow the area at step {step}"
                    );
                }
            }
            let edges = |r: Rect| [r[0], r[1], right(r), bottom(r)];
            for k in 0..tiles.len() {
                let (first, last) = (edges(frames[0][k]), edges(frames[30][k]));
                for pair in frames.windows(2) {
                    let (a, b) = (edges(pair[0][k]), edges(pair[1][k]));
                    for i in 0..4 {
                        assert!(
                            (b[i] - a[i]) * (last[i] - first[i]) >= -1e-2,
                            "tile {k} edge {i} moves one way"
                        );
                    }
                }
                assert_eq!(frames[30][k], tiles[k], "tile {k} lands exactly");
            }
        }
        assert!(
            largest >= 30,
            "the generator reaches realistic tile counts ({largest})"
        );
    }

    /// A wire from t1's output port (6 px right of it, a row below its
    /// middle) into t3's input port (a row above), with bends of uneven
    /// lengths: a long run near the start, short ones near the end.
    fn wire(tiles: &BTreeMap<String, Rect>) -> (Vec<[f32; 2]>, [Rect; 2]) {
        let (from, to) = (tiles["t1"], tiles["t3"]);
        let start = [right(from) + 6.0, from[1] + from[3] * 0.5 + 12.0];
        let end = [to[0] - 6.0, to[1] + to[3] * 0.5 - 12.0];
        let route = vec![start, [start[0] + 1.0, start[1]], [start[0] + 1.0, end[1] - 200.0], [end[0] - 2.0, end[1]], end];
        (route, [from, to])
    }

    /// Where a port `offset` from a pane's side middle is drawn on its shown
    /// rect: the row offset stays in points.
    fn port(shown: Rect, output: bool, offset: f32) -> [f32; 2] {
        [if output { right(shown) + 6.0 } else { shown[0] - 6.0 }, shown[1] + shown[3] * 0.5 + offset]
    }

    fn near(a: [f32; 2], b: [f32; 2]) -> bool {
        distance(a, b) <= 1e-3
    }

    /// dg2: mid-slide the wires' ends left their ports by up to 2.85 pt,
    /// as the tile map scaled the ports' row offsets.
    #[test]
    fn a_route_ends_on_its_ports_as_drawn_and_its_bends_blend() {
        let tiles = layout(HIDDEN);
        let current = [SHOWN[0], SHOWN[1] + 40.0, SHOWN[2], SHOWN[3] - 80.0];
        let slide = TileSlide::new(HIDDEN, current, tiles.values().copied());
        let (route, [from, to]) = wire(&tiles);
        let ends = [port(slide.tile(from), true, 12.0), port(slide.tile(to), false, -12.0)];
        assert!(!near(slide.point(route[0]), ends[0]), "the fixture scales the row offset");
        let mut drawn = route.clone();
        slide.route(&mut drawn, ends);
        assert!(near(drawn[0], ends[0]) && near(drawn[4], ends[1]), "both ends on their ports: {drawn:?}");
        // Each bend: the tile map plus both lifts, weighted by laid-out length.
        let lifts = slide.lifts(route[0], route[4], ends);
        let total: f32 = route.windows(2).map(|p| distance(p[0], p[1])).sum();
        let mut along = 0.0;
        for i in 0..route.len() {
            if i > 0 {
                along += distance(route[i - 1], route[i]);
            }
            let t = along / total;
            let w = t * t * (3.0 - 2.0 * t);
            let expected = lifted(slide.point(route[i]), lifts, w);
            assert!(near(drawn[i], expected), "bend {i}: {:?} vs {expected:?}", drawn[i]);
        }
        // Farther along, less of the start's lift remains.
        assert!(distance(drawn[2], slide.point(route[2])) < distance(drawn[1], slide.point(route[1])));
    }

    #[test]
    fn floating_ends_move_with_the_area_and_rest_changes_nothing() {
        let tiles = layout(HIDDEN);
        let slide = TileSlide::new(HIDDEN, SHOWN, tiles.values().copied());
        let (route, [from, _]) = wire(&tiles);
        let shift = slide.floating([0.0; 4]);
        let floating_end = [route[4][0] + shift[0], route[4][1] + shift[1]];
        let ends = [port(slide.tile(from), true, 12.0), floating_end];
        let mut drawn = route.clone();
        slide.route(&mut drawn, ends);
        assert!(near(drawn[4], floating_end), "the floating window's port");
        let mut still = route.clone();
        TileSlide::none().route(&mut still, [route[0], route[4]]);
        assert_eq!(still, route, "at rest the route is as laid out");
        let mut mapped = route.clone();
        slide.route(&mut mapped, [slide.point(route[0]), slide.point(route[4])]);
        let mut points = route.clone();
        slide.points(&mut points);
        assert_eq!(mapped, points, "ends the tile map already puts there: just the map");
    }

    #[test]
    fn degenerate_routes_still_land_on_their_ends() {
        let slide = TileSlide::new(HIDDEN, SHOWN, layout(HIDDEN).values().copied());
        let ends = [[400.0, 300.0], [410.0, 320.0]];
        let mut empty: [[f32; 2]; 0] = [];
        slide.route(&mut empty, ends);
        let mut one = [[500.0, 400.0]];
        slide.route(&mut one, ends);
        assert!(near(one[0], ends[0]), "a single point is the route's start");
        let mut flat = [[500.0, 400.0]; 3];
        slide.route(&mut flat, ends);
        assert!(near(flat[0], ends[0]) && near(flat[2], ends[1]), "no length: by index {flat:?}");
        assert!(near(flat[1], [405.0, 310.0]), "the middle point between: {flat:?}");
        assert_eq!(slide.route_mark::<[f32; 2]>(&[], ends, [1.0, 2.0]), slide.point([1.0, 2.0]));
        assert_eq!(slide.route_at::<[f32; 2]>(&[], ends, 3.0), [0.0; 2]);
        assert!(near(slide.route_at(&flat_route(), ends, 5.0), ends[0]));
    }

    fn flat_route() -> Vec<[f32; 2]> {
        vec![[500.0, 400.0]; 3]
    }

    #[test]
    fn marks_and_distances_follow_the_drawn_route() {
        let tiles = layout(HIDDEN);
        let slide = TileSlide::new(HIDDEN, SHOWN, tiles.values().copied());
        let (route, [from, to]) = wire(&tiles);
        let ends = [port(slide.tile(from), true, 12.0), port(slide.tile(to), false, -12.0)];
        let mut drawn = route.clone();
        slide.route(&mut drawn, ends);
        let mut along = 0.0;
        for i in 0..route.len() {
            if i > 0 {
                along += distance(route[i - 1], route[i]);
            }
            let mark = slide.route_mark(&route, ends, route[i]);
            let at = slide.route_at(&route, ends, along);
            assert!(distance(mark, drawn[i]) < 0.01 && distance(at, drawn[i]) < 0.01, "point {i}: {mark:?} {at:?} vs {:?}", drawn[i]);
        }
        assert!(near(slide.route_at(&route, ends, along + 50.0), ends[1]), "past the end: clamped");
        assert!(near(slide.route_at(&route, ends, -5.0), ends[0]), "before the start: clamped");
        // A mark beside the long run moves as its nearest route point does.
        let beside = [route[1][0] + 3.0, (route[1][1] + route[2][1]) * 0.5];
        let on = [route[1][0], beside[1]];
        let (mark, near_point) = (slide.route_mark(&route, ends, beside), slide.route_mark(&route, ends, on));
        let moved = |shown: [f32; 2], laid: [f32; 2]| { let p = slide.point(laid); [shown[0] - p[0], shown[1] - p[1]] };
        assert!(distance(moved(mark, beside), moved(near_point, on)) < 1e-3, "the same lift as its nearest point");
    }


    /// A long two-point wire across uneven tiles, its ends lifted by
    /// visibly different amounts: a queue point stays on the drawn line.
    #[test]
    fn a_point_along_a_route_stays_on_its_drawn_segment() {
        let tiles = staggered(4.0);
        let slide = TileSlide::new(SHOWN, HIDDEN, tiles.iter().copied());
        let route = [[330.0, 100.0], [1210.0, 780.0]];
        let ends = [[slide.point(route[0])[0] + 30.0, slide.point(route[0])[1] - 4.0], [slide.point(route[1])[0] - 2.0, slide.point(route[1])[1] + 25.0]];
        let mut drawn = route;
        slide.route(&mut drawn, ends);
        let length = distance(route[0], route[1]);
        for f in [0.0, 0.25, 0.5, 0.8, 1.0] {
            let at = slide.route_at(&route, ends, length * f);
            let line = [drawn[0][0] + (drawn[1][0] - drawn[0][0]) * f, drawn[0][1] + (drawn[1][1] - drawn[0][1]) * f];
            assert!(distance(at, line) < 1e-2, "{f}: {at:?} off the drawn line at {line:?}");
        }
        // Mapping the laid-out quarter point instead blends the lifts by
        // smoothstep (0.16), not along the line (0.25): 4 px off here.
        let quarter = [route[0][0] + (route[1][0] - route[0][0]) * 0.25, route[0][1] + (route[1][1] - route[0][1]) * 0.25];
        let mapped = lifted(slide.point(quarter), slide.lifts(route[0], route[1], ends), 0.15625);
        assert!(distance(slide.route_at(&route, ends, length * 0.25), mapped) > 2.0,
                "the fixture tells the drawn line from the mapped layout point");
    }

    #[test]
    fn tile_landing_within_subpixel_tolerance_settles_to_exact_rest_rect() {
        let laid = [8.0, 50.0, 784.0, 474.0];
        let near = [8.0, 50.0, 783.996, 473.996];
        let almost = TileSlide::new(laid, near, [laid]);
        let shown = almost.tile(laid);
        for i in 0..4 {
            assert!(
                (shown[i] - near[i]).abs() < 1e-4,
                "near-rest slide frame must not truncate by 1 px: {shown:?}",
            );
        }
        let landed = TileSlide::new(laid, laid, [laid]);
        assert!(landed.is_identity());
        assert_eq!(landed.tile(laid), laid);
        let rest = TileSlide::none();
        assert!(rest.is_identity());
        assert_eq!(rest.tile(laid), laid);
        assert_eq!(rest.tile(laid), laid);
    }

    /// `sliding_area` while a 200 px left dock slides in a 1000 x 1000 view.
    mod sliding {
        use super::super::{Rect, TileSlide, sliding_area};
        use super::layout;
        use crate::motion::{Framing, dock_slide_framing, placement};

        const VIEW: [f32; 2] = [1000.0, 1000.0];
        const DOCK: [f32; 4] = [200.0, 0.0, 0.0, 0.0];
        const NONE: [f32; 4] = [0.0; 4];
        type Projection = (f32, f32, f32);

        /// The area docks at `insets` (`[left, right, top, bottom]`) leave.
        fn region(insets: [f32; 4]) -> Rect {
            [insets[0], insets[2], VIEW[0] - insets[0] - insets[1], VIEW[1] - insets[2] - insets[3]]
        }

        /// Main View at rest beside `insets`: `area` fitted whole and centred
        /// (`main_detent::fit_in_insets` at coverage 1).
        fn fit(area: Rect, insets: [f32; 4]) -> Projection {
            let [x, y, w, h] = region(insets);
            let scale = (w / area[2]).min(h / area[3]);
            (scale, x + (w - area[2] * scale) * 0.5, y + (h - area[3] * scale) * 0.5)
        }

        fn framing((scale, ox, oy): Projection, area: Rect) -> Framing {
            Framing { center: [area[0] + (VIEW[0] * 0.5 - ox) / scale, area[1] + (VIEW[1] * 0.5 - oy) / scale], zoom: scale }
        }

        /// Each tenth of a slide of a fixed `area` that starts on screen at
        /// `from` beside docks at `start` and rests beside `target`, as Main
        /// View draws it (`dock_slide_framing`): the projection and the area
        /// the docks leave.
        fn slide(area: Rect, from: Projection, [start, target]: [[f32; 4]; 2]) -> Vec<(Projection, Rect)> {
            let content = [area[0], area[1]];
            let from = placement(framing(from, area), content, VIEW, [start[0], start[2]]);
            let to = framing(fit(area, target), area);
            (0..=10).map(|i| {
                let t = i as f32 / 10.0;
                let edges: [f32; 4] = std::array::from_fn(|k| start[k] + (target[k] - start[k]) * t);
                let shown = dock_slide_framing(from, to, content, VIEW, [target[0], target[2]], [edges[0], edges[2]], t);
                let corner: [f32; 2] = std::array::from_fn(|k| VIEW[k] * 0.5 - (shown.center[k] - area[k]) * shown.zoom);
                ((shown.zoom, corner[0], corner[1]), region(edges))
            }).collect()
        }

        fn near(a: Projection, b: Projection) -> bool {
            (a.0 - b.0).abs() < 1e-5 && (a.1 - b.1).abs() < 1e-3 && (a.2 - b.2).abs() < 1e-3
        }

        /// Every frame shows `area`'s tiles as laid out, and the slide lands
        /// exactly on the fit for its target docks.
        fn unstretched(area: Rect, laid_out: Rect, frames: &[(Projection, Rect)], target: [f32; 4]) {
            let tiles = layout(area);
            for (i, &(projection, on_screen)) in frames.iter().enumerate() {
                let current = sliding_area(area, projection, on_screen, laid_out);
                assert_eq!(current, area, "frame {i}: {projection:?}");
                assert!(TileSlide::new(area, current, tiles.values().copied()).is_identity(), "frame {i}");
            }
            let last = frames.last().unwrap().0;
            assert!(near(last, fit(area, target)), "lands on the fit: {last:?} vs {:?}", fit(area, target));
        }

        /// t310: another window owns a 1200 x 600 area. This window shows it
        /// at 2/3 with 300 px bands above and below, then hides its 200 px
        /// dock. The camera zooms to 5/6 and the bands stay (250 px); no tile
        /// stretches into them. Before, the first frame mapped the area onto
        /// 1050 canvas px of height and the last back onto 600.
        #[test]
        fn a_letterboxed_remote_area_slides_unstretched() {
            let area = [0.0, 40.0, 1200.0, 600.0];
            let laid_out = region(NONE);
            let frames = slide(area, fit(area, DOCK), [DOCK, NONE]);
            assert!(near(frames[0].0, (2.0 / 3.0, 200.0, 300.0)), "{:?}", frames[0].0);
            let stretched = sliding_area(area, frames[0].0, frames[0].1, area);
            assert!((stretched[3] - 1050.0).abs() < 1e-2, "a local layout's rule fills the bands: {stretched:?}");
            unstretched(area, laid_out, &frames, NONE);
            let (scale, _, oy) = frames.last().unwrap().0;
            assert!((scale - 5.0 / 6.0).abs() < 1e-5 && (oy - 250.0).abs() < 1e-3, "bands kept: {scale} {oy}");
            // Shown again: back to 2/3 and 300 px bands.
            let frames = slide(area, fit(area, NONE), [NONE, DOCK]);
            unstretched(area, region(DOCK), &frames, DOCK);
        }

        /// A tall remote area letterboxes the other axis: bands left and
        /// right, at scale 1 throughout.
        #[test]
        fn a_pillarboxed_remote_area_slides_unstretched() {
            let area = [0.0, 40.0, 500.0, 1000.0];
            for (start, target) in [(DOCK, NONE), (NONE, DOCK)] {
                let frames = slide(area, fit(area, start), [start, target]);
                unstretched(area, region(target), &frames, target);
                assert!(frames.iter().all(|((scale, ..), _)| (scale - 1.0).abs() < 1e-5), "no zoom");
            }
        }

        /// Cmd+B again mid-slide: the reversed slide starts from the frame on
        /// screen and still shows the area as laid out.
        #[test]
        fn a_reversed_remote_slide_stays_unstretched() {
            let area = [0.0, 40.0, 1200.0, 600.0];
            let hide = slide(area, fit(area, DOCK), [DOCK, NONE]);
            let (projection, on_screen) = hide[4];
            let edges = [on_screen[0], 0.0, 0.0, 0.0];
            let back = slide(area, projection, [edges, DOCK]);
            assert!(near(back[0].0, projection), "no jump at the reversal: {:?} vs {projection:?}", back[0].0);
            unstretched(area, region(DOCK), &back, DOCK);
        }

        /// The same aspect as the window's area without the dock, at another
        /// size: a fractional zoom fills it at rest, with no band, and the
        /// tiles still keep their layout while the camera zooms.
        #[test]
        fn a_remote_area_of_the_same_aspect_zooms_without_stretching() {
            let area = [0.0, 40.0, 1250.0, 1250.0];
            let frames = slide(area, fit(area, DOCK), [DOCK, NONE]);
            unstretched(area, region(NONE), &frames, NONE);
            assert!(near(frames.last().unwrap().0, (0.8, 0.0, 0.0)), "fills the view: {:?}", frames.last().unwrap().0);
        }

        /// A layout for this window's target docks rides their edges: the
        /// tiles' far edges keep the layout's padding from the edges the
        /// docks leave, at 1x and at a fractional Main View zoom. Within half
        /// a point the area still counts as laid out here; 2 px off it is
        /// another window's, and its 2 px band stays.
        #[test]
        fn a_local_layout_rides_the_docks_and_a_mismatch_stays_fixed() {
            const PAD: f32 = 4.0;
            let laid_out = region(NONE);
            let edges = region([120.0, 0.0, 0.0, 0.0]);
            for (scale, oy) in [(1.0, 0.0), (0.8, 30.0)] {
                for slack in [0.0, 0.4] {
                    let area = [laid_out[0], laid_out[1], laid_out[2] - slack, laid_out[3]];
                    let projection = (scale, edges[0], oy);
                    let current = sliding_area(area, projection, edges, laid_out);
                    let tiles = layout(area);
                    let slide = TileSlide::new(area, current, tiles.values().copied());
                    let right = tiles.values().map(|&r| { let s = slide.tile(r); s[0] + s[2] }).fold(f32::MIN, f32::max);
                    let bottom = tiles.values().map(|&r| { let s = slide.tile(r); s[1] + s[3] }).fold(f32::MIN, f32::max);
                    let screen = |canvas: f32, axis: usize| [projection.1, projection.2][axis] + (canvas - area[axis]) * scale;
                    assert!((screen(right, 0) - (VIEW[0] - PAD * scale)).abs() < 1e-3, "right at {scale}/{slack}: {}", screen(right, 0));
                    assert!((screen(bottom, 1) - (VIEW[1] - PAD * scale)).abs() < 1e-3, "bottom at {scale}/{slack}: {}", screen(bottom, 1));
                }
            }
            let area = [laid_out[0], laid_out[1], laid_out[2] - 2.0, laid_out[3]];
            assert_eq!(sliding_area(area, (1.0, edges[0], 0.0), edges, laid_out), area, "another window's area");
        }
    }

}
