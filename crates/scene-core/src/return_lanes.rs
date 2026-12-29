//! Lanes for return wires, so parallel runs of different wires usually draw
//! apart. Best effort: crowded layouts can still share a line.
//!
//! A return wire (input left of its output) has three straight runs: **down**
//! right of its source, **across** under both panes, and **up** left of its
//! target. [`plan`] gives each run its own lane offset in steps of
//! [`LANE_STEP`]. Wires sharing one output socket keep one identical trunk.
//!
//! Wires into one input also **arrive** at their own heights: one level with
//! the socket, half of the others above it and half below. The wire that rises
//! farthest out arrives highest, so they never cross on the way in. A single
//! return wire arrives level, even beside a forward wire.
//!
//! - Bounded: at most [`LANE_TRIES`] offsets per run, each reading at most
//!   [`PROBE_BUDGET`] bucket entries. A lane that hits the budget counts as
//!   full. When every offset is taken, the least-overlapping one wins
//!   (counted in [`PlanStats::cramped`]).
//! - No all-pairs scan: occupied runs live in buckets by line coordinate and
//!   by span chunk, so a lookup only reads nearby runs.
//! - Deterministic, in sheet units, independent of the camera. Plan from
//!   resting sockets; [`ReturnLanePlan`] reuses a plan while inputs jitter.
use std::collections::{BTreeMap, HashMap};

use glam::Vec2;

use crate::graph_geometry::is_return;

/// Gap between neighbouring lanes, in sheet units.
pub const LANE_STEP: f32 = 18.;
/// Lane 0's distance from the sockets and the lower pane edge.
pub const CLEARANCE: f32 = 40.;
/// Gap between wires arriving at one input, in sheet units.
pub const ARRIVAL_STEP: f32 = 12.;
/// The farthest a wire arrives above or below its input. More wires share it.
pub const ARRIVAL_SPREAD: f32 = 48.;
/// Outputs this near an input's height face it. Zoomed out, a pane draws all
/// its outputs at one point, often level with the next pane's input.
const FACING: f32 = 60.;
/// Offsets tried per run before falling back to the least-overlapping one.
pub const LANE_TRIES: u8 = 16;
/// Input movement a cached plan absorbs, in sheet units.
pub const JITTER: f32 = 0.5;
/// Parallel runs closer than this read as one line.
const SEPARATION: f32 = LANE_STEP / 2.;
/// Shorter shared lengths are corner touches, not overlaps.
const MIN_OVERLAP: f32 = 2.;
/// Bucket entries (chunks and runs, repeats included) one lane check reads.
pub const PROBE_BUDGET: usize = 64;
/// Score of a lane whose check ran out of budget: busier than any measured one.
const SATURATED: f32 = f32::MAX;
/// Span chunk for the occupancy buckets.
const CHUNK: f32 = 256.;
/// Runs covering more chunks than this go to their line's wide list.
const MAX_CHUNKS: i32 = 32;

/// Lane offsets of one return wire's three runs. Lane 0 is closest to the panes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Lanes {
    pub down: u8,
    pub across: u8,
    pub up: u8,
    /// How far below its input the wire arrives, in sheet units. Negative: above.
    pub arrival: i8,
}

impl Lanes {
    /// How far right of its source the wire runs down.
    pub fn down_clearance(self) -> f32 {
        CLEARANCE + LANE_STEP * f32::from(self.down)
    }
    /// How far left of its target the wire runs up.
    pub fn up_clearance(self) -> f32 {
        CLEARANCE + LANE_STEP * f32::from(self.up)
    }
    /// Where the wire runs across, below `bottom` and both sockets.
    pub fn return_y(self, source: Vec2, target: Vec2, bottom: f32) -> f32 {
        bottom.max(source.y).max(target.y) + CLEARANCE + LANE_STEP * f32::from(self.across)
    }
}

/// One wire to plan, in sheet units. `bottom` is the lower edge of both panes.
#[derive(Clone, Debug, PartialEq)]
pub struct Wire {
    pub key: String,
    pub source: Vec2,
    pub target: Vec2,
    pub bottom: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlanStats {
    /// Runs whose every offset overlapped another wire.
    pub cramped: usize,
    /// Bucket entries read while planning: at most
    /// `3 * LANE_TRIES * PROBE_BUDGET` per wire.
    pub probes: usize,
}

/// Lanes per wire, aligned with `wires`; `None` for forward wires.
pub fn plan(wires: &[Wire]) -> (Vec<Option<Lanes>>, PlanStats) {
    let mut lanes: Vec<Option<Lanes>> = wires.iter().map(|w| {
        is_return(w.source, w.target).then_some(Lanes::default())
    }).collect();
    let returns: Vec<usize> = (0..wires.len()).filter(|&i| {
        let w = &wires[i];
        lanes[i].is_some() && w.source.is_finite() && w.target.is_finite() && w.bottom.is_finite()
    }).collect();
    let mut stats = PlanStats::default();
    if returns.is_empty() {
        return (lanes, stats);
    }
    // Wires from one socket form one family: their runs may coincide.
    let mut families = HashMap::new();
    let family: Vec<u32> = wires.iter().map(|w| {
        let next = families.len() as u32;
        *families.entry(w.source.to_array().map(f32::to_bits)).or_insert(next)
    }).collect();
    let solo = |i: usize| families.len() as u32 + i as u32;
    let base_y = |i: usize| Lanes::default().return_y(wires[i].source, wires[i].target, wires[i].bottom);

    // Across: one unit per family and base line. Shorter spans go inside, so
    // the longer wire's down and up runs pass outside it instead of crossing.
    let mut units: BTreeMap<(u32, u32), Vec<usize>> = BTreeMap::new();
    for &i in &returns {
        units.entry((family[i], base_y(i).to_bits())).or_default().push(i);
    }
    let mut across: Vec<_> = units.into_iter().map(|((f, _), members)| {
        let lo = members.iter().map(|&i| wires[i].target.x - CLEARANCE).fold(f32::INFINITY, f32::min);
        let hi = members.iter().map(|&i| wires[i].source.x + CLEARANCE).fold(f32::NEG_INFINITY, f32::max);
        (f, base_y(members[0]), lo, hi, members)
    }).collect();
    across.sort_by(|a, b| (a.3 - a.2).total_cmp(&(b.3 - b.2))
        .then_with(|| first_key(wires, &a.4).cmp(first_key(wires, &b.4))));
    let mut horizontal = Index::default();
    for (f, y, lo, hi, members) in across {
        let lane = horizontal.claim(f, |lane| (y + LANE_STEP * f32::from(lane), lo, hi), &mut stats);
        for i in members {
            lanes[i].as_mut().unwrap().across = lane;
        }
    }
    let return_y = |i: usize, lanes: &[Option<Lanes>]| {
        lanes[i].unwrap().return_y(wires[i].source, wires[i].target, wires[i].bottom)
    };

    // Down, then up, share one index: any two vertical runs may collide.
    // Lower sources go inside, so higher sources' stubs pass over them.
    let mut down: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
    for &i in &returns {
        down.entry(family[i]).or_default().push(i);
    }
    let mut down: Vec<_> = down.into_iter().map(|(f, members)| {
        let source = wires[members[0]].source;
        let hi = members.iter().map(|&i| return_y(i, &lanes)).fold(f32::NEG_INFINITY, f32::max);
        (f, source, hi, members)
    }).collect();
    down.sort_by(|a, b| b.1.y.total_cmp(&a.1.y).then_with(|| first_key(wires, &a.3).cmp(first_key(wires, &b.3))));
    let mut vertical = Index::default();
    for (f, source, hi, members) in down {
        let x = |lane: u8| source.x + Lanes { down: lane, ..Lanes::default() }.down_clearance();
        let lane = vertical.claim(f, |lane| (x(lane), source.y, hi), &mut stats);
        for i in members {
            lanes[i].as_mut().unwrap().down = lane;
        }
    }
    let arrivals = Arrivals::new(wires, &returns);
    // Inner returns rise inside, so outer returns pass beneath their up runs.
    let mut up = returns.clone();
    up.sort_by(|&a, &b| return_y(a, &lanes).total_cmp(&return_y(b, &lanes)).then_with(|| wires[a].key.cmp(&wires[b].key)));
    for i in up {
        let (target, hi) = (wires[i].target, return_y(i, &lanes));
        // Any wire into this input may turn out to be the highest.
        let top = target.y + arrivals.highest(i);
        let run = |lane: u8| (target.x - Lanes { up: lane, ..Lanes::default() }.up_clearance(), top.min(hi), hi);
        let lane = vertical.claim(solo(i), run, &mut stats);
        lanes[i].as_mut().unwrap().up = lane;
    }
    arrivals.assign(wires, &mut lanes);
    (lanes, stats)
}

fn socket_key(at: Vec2) -> (u32, u32) {
    // `+ 0.` folds -0 into 0.
    ((at.x + 0.).to_bits(), (at.y + 0.).to_bits())
}

/// The return wires into one input.
struct Fan {
    members: Vec<usize>,
    step: f32,
    /// Another wire already runs level with the socket: a forward wire into
    /// it, which a single return wire may join, or one leaving a neighbour's
    /// output right in front of it.
    taken: bool,
}

impl Fan {
    /// Offset of the wire at `rank`, counted from the one that rises closest
    /// to the pane and so arrives lowest.
    fn offset(&self, rank: usize) -> f32 {
        let below = (self.members.len() + usize::from(self.taken)) / 2;
        let slot = below as f32 - rank as f32;
        // Without the level slot, those above move up one.
        self.step * if self.taken && slot <= 0. { slot - 1. } else { slot }
    }
}

struct Arrivals {
    fans: Vec<Fan>,
    of: HashMap<usize, usize>,
}

impl Arrivals {
    fn new(wires: &[Wire], returns: &[usize]) -> Self {
        let mut inputs: BTreeMap<(u32, u32), Vec<usize>> = BTreeMap::new();
        for &i in returns {
            inputs.entry(socket_key(wires[i].target)).or_default().push(i);
        }
        let forward: std::collections::HashSet<_> = wires.iter()
            .filter(|w| !is_return(w.source, w.target))
            .map(|w| socket_key(w.target))
            .collect();
        // Where return wires leave their outputs, by height, sorted across.
        let mut stubs: HashMap<i32, Vec<Vec2>> = HashMap::new();
        for &i in returns {
            stubs.entry(line(wires[i].source.y)).or_default().push(wires[i].source);
        }
        for stubs in stubs.values_mut() {
            stubs.sort_by(|a, b| a.x.total_cmp(&b.x));
        }
        let faced = |target: Vec2| {
            (line(target.y - FACING)..=line(target.y + FACING)).filter_map(|key| stubs.get(&key)).any(|stubs| {
                stubs[stubs.partition_point(|s| s.x < target.x - 2. * CLEARANCE)..].iter()
                    .take_while(|s| s.x < target.x)
                    .any(|s| (s.y - target.y).abs() <= FACING)
            })
        };
        // Inputs of one pane share an x: each fan keeps to its half of the gap.
        let mut columns: HashMap<u32, Vec<f32>> = HashMap::new();
        for members in inputs.values() {
            let target = wires[members[0]].target;
            columns.entry(socket_key(target).0).or_default().push(target.y);
        }
        for column in columns.values_mut() {
            column.sort_by(f32::total_cmp);
        }
        let mut of = HashMap::new();
        let fans = inputs.into_iter().enumerate().map(|(index, (key, members))| {
            let target = wires[members[0]].target;
            let y = target.y;
            let column = &columns[&key.0];
            let at = column.partition_point(|&other| other < y);
            let gap = [at.checked_sub(1).map(|i| y - column[i]), column.get(at + 1).map(|next| next - y)]
                .into_iter().flatten().fold(f32::INFINITY, f32::min);
            of.extend(members.iter().map(|&i| (i, index)));
            let taken = members.len() > 1 && forward.contains(&key) || faced(target);
            let mut fan = Fan { members, step: 1., taken };
            let slots = fan.offset(0).abs().max(fan.offset(fan.members.len() - 1).abs());
            fan.step = ARRIVAL_STEP.min(ARRIVAL_SPREAD / slots.max(1.)).min(gap / (2. * slots + 1.));
            fan
        }).collect();
        Self { fans, of }
    }

    /// The highest offset any wire into this wire's input can get.
    fn highest(&self, wire: usize) -> f32 {
        let fan = &self.fans[self.of[&wire]];
        fan.offset(fan.members.len() - 1)
    }

    fn assign(mut self, wires: &[Wire], lanes: &mut [Option<Lanes>]) {
        for fan in &mut self.fans {
            fan.members.sort_by(|&a, &b| {
                let lane = |i: usize| lanes[i].unwrap();
                lane(a).up.cmp(&lane(b).up)
                    .then(lane(a).across.cmp(&lane(b).across))
                    .then_with(|| wires[a].key.cmp(&wires[b].key))
            });
            for (rank, &i) in fan.members.iter().enumerate() {
                lanes[i].as_mut().unwrap().arrival = fan.offset(rank).round() as i8;
            }
        }
    }
}

fn first_key<'a>(wires: &'a [Wire], members: &[usize]) -> &'a str {
    members.iter().map(|&i| wires[i].key.as_str()).min().unwrap_or("")
}

#[derive(Clone, Copy)]
struct Run {
    family: u32,
    at: f32,
    lo: f32,
    hi: f32,
}

#[derive(Default)]
struct Line {
    chunks: BTreeMap<i32, Vec<u32>>,
    wide: Vec<u32>,
}

/// Occupied parallel runs, bucketed by line coordinate and span chunk.
#[derive(Default)]
struct Index {
    lines: HashMap<i32, Line>,
    runs: Vec<Run>,
    seen: Vec<u32>,
    generation: u32,
}

fn line(at: f32) -> i32 {
    (at / SEPARATION).floor() as i32
}

fn chunk(at: f32) -> i32 {
    (at / CHUNK).floor() as i32
}

impl Index {
    /// The first free lane, or the least-overlapping one, and occupy it.
    fn claim(&mut self, family: u32, run: impl Fn(u8) -> (f32, f32, f32), stats: &mut PlanStats) -> u8 {
        // Ties, including every lane saturated, keep the lowest lane.
        let mut best = (f32::INFINITY, 0);
        for lane in 0..LANE_TRIES {
            let (at, lo, hi) = run(lane);
            let overlap = self.overlap(family, at, lo, hi, stats);
            if lane == 0 || overlap < best.0 {
                best = (overlap, lane);
            }
            if overlap == 0. {
                break;
            }
        }
        if best.0 > 0. {
            stats.cramped += 1;
        }
        let (at, lo, hi) = run(best.1);
        self.insert(Run { family, at, lo: lo.min(hi), hi: lo.max(hi) });
        best.1
    }

    fn insert(&mut self, run: Run) {
        let id = self.runs.len() as u32;
        self.runs.push(run);
        self.seen.push(0);
        if run.hi - run.lo < MIN_OVERLAP {
            return;
        }
        let line = self.lines.entry(line(run.at)).or_default();
        let (first, last) = (chunk(run.lo), chunk(run.hi));
        if last.saturating_sub(first) > MAX_CHUNKS {
            line.wide.push(id);
        } else {
            for c in first..=last {
                line.chunks.entry(c).or_default().push(id);
            }
        }
    }

    /// Total length other families already occupy along this run, or
    /// [`SATURATED`] once the check reads [`PROBE_BUDGET`] entries.
    fn overlap(&mut self, family: u32, at: f32, lo: f32, hi: f32, stats: &mut PlanStats) -> f32 {
        let (lo, hi) = (lo.min(hi), lo.max(hi));
        if hi - lo < MIN_OVERLAP {
            return 0.;
        }
        self.generation = self.generation.wrapping_add(1);
        if self.generation == 0 {
            self.seen.fill(0);
            self.generation = 1;
        }
        let mut budget = PROBE_BUDGET;
        let mut total = 0.;
        for key in line(at - SEPARATION)..=line(at + SEPARATION) {
            let Some(line) = self.lines.get(&key) else { continue };
            let chunks = line.chunks.range(chunk(lo)..=chunk(hi)).flat_map(|(_, ids)| {
                // Visiting a chunk costs one probe even when it is empty.
                std::iter::once(None).chain(ids.iter().map(Some))
            });
            for id in line.wide.iter().map(Some).chain(chunks) {
                if budget == 0 {
                    return SATURATED;
                }
                budget -= 1;
                stats.probes += 1;
                let Some(&id) = id else { continue };
                if self.seen[id as usize] == self.generation {
                    continue;
                }
                self.seen[id as usize] = self.generation;
                let other = self.runs[id as usize];
                let shared = hi.min(other.hi) - lo.max(other.lo);
                if other.family != family && (other.at - at).abs() < SEPARATION && shared > MIN_OVERLAP {
                    total += shared;
                }
            }
        }
        total
    }
}

/// A plan kept across frames. It is rebuilt only when a wire is added,
/// removed or reordered, changes direction, or moves more than [`JITTER`]
/// from the inputs it was planned with.
#[derive(Default)]
pub struct ReturnLanePlan {
    wires: Vec<Wire>,
    lanes: Vec<Option<Lanes>>,
    pub builds: usize,
    pub stats: PlanStats,
}

impl ReturnLanePlan {
    pub fn update(&mut self, wires: Vec<Wire>) -> &[Option<Lanes>] {
        if !self.reusable(&wires) {
            let (lanes, stats) = plan(&wires);
            (self.wires, self.lanes, self.stats) = (wires, lanes, stats);
            self.builds += 1;
        }
        &self.lanes
    }

    fn reusable(&self, wires: &[Wire]) -> bool {
        let near = |a: f32, b: f32| (a - b).abs() < JITTER || a.to_bits() == b.to_bits();
        let close = |a: Vec2, b: Vec2| near(a.x, b.x) && near(a.y, b.y);
        self.builds > 0 && self.wires.len() == wires.len() && self.wires.iter().zip(wires).all(|(old, new)| {
            old.key == new.key && close(old.source, new.source) && close(old.target, new.target)
                && near(old.bottom, new.bottom)
                && is_return(old.source, old.target) == is_return(new.source, new.target)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph_geometry::{automatic_route, Route};

    fn wire(key: &str, source: [f32; 2], target: [f32; 2], bottom: f32) -> Wire {
        Wire { key: key.into(), source: Vec2::from(source), target: Vec2::from(target), bottom }
    }

    /// Axis-aligned runs of a drawn route at least `min` long.
    fn runs(route: &Route, min: f32) -> Vec<(bool, f32, f32, f32)> {
        route.points.windows(2).filter_map(|p| {
            let d = p[1] - p[0];
            if d.x.abs() < 0.01 && d.y.abs() >= min {
                Some((true, p[0].x, p[0].y.min(p[1].y), p[0].y.max(p[1].y)))
            } else if d.y.abs() < 0.01 && d.x.abs() >= min {
                Some((false, p[0].y, p[0].x.min(p[1].x), p[0].x.max(p[1].x)))
            } else {
                None
            }
        }).collect()
    }

    /// Total parallel length two drawn routes share within [`SEPARATION`].
    fn shared(a: &Route, b: &Route) -> f32 {
        let mut total = 0.;
        for (va, at, lo, hi) in runs(a, 4.) {
            for (vb, bt, blo, bhi) in runs(b, 4.) {
                if va == vb && (at - bt).abs() < SEPARATION {
                    total += (hi.min(bhi) - lo.max(blo)).max(0.);
                }
            }
        }
        total
    }

    fn draw(wires: &[Wire]) -> Vec<Route> {
        let (lanes, _) = plan(wires);
        wires.iter().zip(lanes).map(|(w, l)| automatic_route(w.source, w.target, w.bottom, l.unwrap_or_default())).collect()
    }

    /// The live report: t264 sits above t249 and each sends to the other.
    /// Both are return wires into different inputs, so per-input lanes put
    /// both across runs on y = 1015.
    fn live() -> Vec<Wire> {
        let (t249, t264): ([f32; 4], [f32; 4]) = ([149., 50., 784., 925.], [112.7, -571.9, 780., 550.]);
        let out = |r: [f32; 4]| [r[0] + r[2] + 6., r[1] + r[3] / 2.];
        let input = |r: [f32; 4]| [r[0] - 6., r[1] + r[3] / 2.];
        let bottom = (t249[1] + t249[3]).max(t264[1] + t264[3]);
        vec![
            wire("t249/send>t264/in", out(t249), input(t264), bottom),
            wire("t264/turn_completed>t249/in", out(t264), input(t249), bottom),
        ]
    }

    #[test]
    fn crossed_pair_returns_on_separate_lines() {
        let wires = live();
        let routes = draw(&wires);
        let before: Vec<_> = wires.iter().map(|w| automatic_route(w.source, w.target, w.bottom, Lanes::default())).collect();
        assert!(shared(&before[0], &before[1]) > 700., "the reported overlap: {}", shared(&before[0], &before[1]));
        assert!(shared(&routes[0], &routes[1]) < MIN_OVERLAP, "{}", shared(&routes[0], &routes[1]));
        let (lanes, stats) = plan(&wires);
        // The shorter span nests inside; nothing else moves.
        assert_eq!(lanes, [Some(Lanes { across: 1, ..Lanes::default() }), Some(Lanes::default())]);
        assert_eq!(stats.cramped, 0);
        for (w, r) in wires.iter().zip(&routes) {
            assert!(r.points[0].distance(w.source) < 0.01 && r.points.last().unwrap().distance(w.target) < 0.01);
        }
    }

    #[test]
    fn one_socket_fanning_out_keeps_one_trunk() {
        let wires = [wire("a>x", [900., 100.], [100., 300.], 400.), wire("a>y", [900., 100.], [-500., 300.], 400.)];
        let (lanes, _) = plan(&wires);
        assert_eq!(lanes, [Some(Lanes::default()); 2], "identical down and across runs stay shared");
        let routes = draw(&wires);
        assert!(shared(&routes[0], &routes[1]) > 700.);
    }

    #[test]
    fn returns_into_one_input_still_rise_apart() {
        let wires = [wire("high>t", [700., 50.], [-6., 50.], 100.), wire("low>t", [700., 170.], [-6., 50.], 220.)];
        let (lanes, _) = plan(&wires);
        let routes = draw(&wires);
        assert!(shared(&routes[0], &routes[1]) < MIN_OVERLAP);
        // The inner (higher) return rises inside the outer one.
        assert_eq!(lanes[0].unwrap().up, 0);
        assert_eq!(lanes[1].unwrap().up, 1);
        // Down runs do not overlap here, so neither moves.
        assert_eq!((lanes[0].unwrap().down, lanes[1].unwrap().down), (0, 0));
    }

    #[test]
    fn two_outputs_of_one_pane_descend_apart() {
        // Same right edge, different targets far apart: only the down runs collide.
        let wires = [wire("p/a>x", [900., 100.], [100., 120.], 300.), wire("p/b>y", [900., 140.], [-400., 900.], 1000.)];
        let routes = draw(&wires);
        assert!(shared(&routes[0], &routes[1]) < MIN_OVERLAP, "{}", shared(&routes[0], &routes[1]));
        let (lanes, _) = plan(&wires);
        assert_eq!(lanes[1].unwrap().down, 0, "the lower source keeps the inner lane");
        assert_eq!(lanes[0].unwrap().down, 1);
    }

    #[test]
    fn forward_and_non_finite_wires_are_left_alone() {
        let wires = [wire("f", [0., 0.], [100., 0.], 50.), wire("n", [f32::NAN, 0.], [-100., 0.], 50.), wire("r", [200., 0.], [0., 0.], f32::INFINITY)];
        let (lanes, stats) = plan(&wires);
        assert_eq!(lanes, [None, None, Some(Lanes::default())]);
        assert_eq!(stats, PlanStats::default());
    }

    #[test]
    fn seven_returns_to_one_input_have_distinct_drawn_runs() {
        let wires: Vec<_> = (0..7).map(|i| {
            wire(&format!("w{i}"), [1200. + i as f32 * 240., 150.], [200., 20.], 680.)
        }).collect();
        let routes = draw(&wires);
        for (i, route) in routes.iter().enumerate() {
            assert_eq!(route.points.last(), Some(&wires[i].target));
            for other in &routes[..i] {
                assert!(shared(route, other) < MIN_OVERLAP, "wire {i} shares {} units", shared(route, other));
            }
        }
    }

    #[test]
    fn cramped_lines_fall_back_to_the_least_overlap() {
        // Fill every lane before exercising the bounded fallback.
        let wires: Vec<_> = (0..LANE_TRIES + 2).map(|i| {
            wire(&format!("w{i}"), [900. + i as f32, 0.], [0., i as f32 * 30.], 800.)
        }).collect();
        let (lanes, stats) = plan(&wires);
        assert!(stats.cramped > 0);
        let across: Vec<u8> = lanes.iter().map(|l| l.unwrap().across).collect();
        assert!(across.iter().all(|&l| l < LANE_TRIES));
        for lane in 0..LANE_TRIES {
            assert!(across.contains(&lane), "every lane is used before any is shared: {across:?}");
        }
    }

    #[test]
    fn plans_are_deterministic_and_order_independent() {
        let mut wires = live();
        let (t249_out, t249_in) = (wires[0].source, wires[1].target);
        wires.push(wire("t261/turn_completed>t249/in", [2118.2, 487.7], t249_in.into(), 975.));
        wires.push(wire("t249/send>t263/in", t249_out.into(), [-745.3, 126.1], 975.));
        let (lanes, _) = plan(&wires);
        let mut reversed = wires.clone();
        reversed.reverse();
        let (mut again, _) = plan(&reversed);
        again.reverse();
        assert_eq!(lanes, again);
        let routes = draw(&wires);
        for i in 0..routes.len() {
            for j in i + 1..routes.len() {
                let fan_out = wires[i].source == wires[j].source;
                if !fan_out {
                    assert!(shared(&routes[i], &routes[j]) < MIN_OVERLAP, "{} / {}", wires[i].key, wires[j].key);
                }
            }
        }
    }

    #[test]
    fn small_jitter_keeps_the_cached_plan() {
        let mut cache = ReturnLanePlan::default();
        let first = cache.update(live()).to_vec();
        for step in 0..20 {
            let noise = (step as f32 * 0.7).sin() * 0.4;
            let mut wires = live();
            for w in &mut wires {
                w.source += Vec2::splat(noise);
                w.target -= Vec2::splat(noise);
                w.bottom += noise;
            }
            assert_eq!(cache.update(wires), first.as_slice());
        }
        assert_eq!(cache.builds, 1);
        let mut moved = live();
        moved[1].source.y += 3.;
        cache.update(moved);
        assert_eq!(cache.builds, 2, "real movement replans");
        cache.update(live().into_iter().rev().collect());
        assert_eq!(cache.builds, 3, "reordered wires replan");
    }

    /// A `columns` x `rows` grid of panes, each sending back to its left
    /// neighbour and, with `climb`, to the pane two rows up and one left.
    fn grid(columns: i32, rows: i32, climb: bool) -> Vec<Wire> {
        let rect = |c: i32, r: i32| [c as f32 * 900., r as f32 * 700., 780., 550.];
        let out = |r: [f32; 4]| [r[0] + r[2] + 6., r[1] + r[3] / 2.];
        let input = |r: [f32; 4], k: f32| [r[0] - 6., r[1] + r[3] / 2. + k];
        let mut wires = Vec::new();
        for r in 0..rows {
            for c in 1..columns {
                let (a, b) = (rect(c, r), rect(c - 1, r));
                wires.push(wire(&format!("{c}.{r}>left"), out(a), input(b, 0.), (a[1] + a[3]).max(b[1] + b[3])));
                if climb && r >= 2 {
                    let b = rect(c - 1, r - 2);
                    wires.push(wire(&format!("{c}.{r}>up"), out(a), input(b, 20.), (a[1] + a[3]).max(b[1] + b[3])));
                }
            }
        }
        wires
    }

    #[test]
    fn dense_coincident_runs_stay_linear() {
        // 3000 wires from distinct sockets along one line, all into one
        // column: every run of every wire overlaps every other.
        let wires: Vec<_> = (0..3000).map(|i| {
            let i = i as f32;
            wire(&format!("w{i}"), [900. + i * 0.001, 100.], [0., 100. + i * 0.001], 400.)
        }).collect();
        let (lanes, stats) = plan(&wires);
        assert!(lanes.iter().all(|l| l.is_some_and(|l| l.across < LANE_TRIES && l.down < LANE_TRIES && l.up < LANE_TRIES)));
        let bound = wires.len() * 3 * usize::from(LANE_TRIES) * PROBE_BUDGET;
        assert!(stats.probes <= bound, "{} > {bound}", stats.probes);
        assert!(stats.cramped > 0);
    }

    #[test]
    fn large_graphs_probe_locally() {
        // All-pairs would read ~n²/2 ≈ 1.8M runs per kind.
        for climb in [false, true] {
            let wires = grid(40, 25, climb);
            let started = std::time::Instant::now();
            let (lanes, stats) = plan(&wires);
            let elapsed = started.elapsed();
            eprintln!("planned {} wires in {elapsed:?}: {stats:?}", wires.len());
            assert!(lanes.iter().all(Option::is_some));
            assert!(stats.probes < wires.len() * 40, "{} probes for {} wires", stats.probes, wires.len());
            // Neighbouring returns alternate between two lanes. Wires
            // climbing two rows need five distinct up runs per column.
            assert_eq!(stats.cramped, 0, "{stats:?}");
        }
        let routes = draw(&grid(6, 2, false));
        for pair in routes.windows(2) {
            assert!(shared(&pair[0], &pair[1]) < MIN_OVERLAP);
        }
    }

    /// Drawn wires into one input neither share a line nor cross near it.
    #[test]
    fn wires_into_one_input_arrive_at_their_own_heights_without_crossing() {
        for n in 1..=9 {
            let wires: Vec<_> = (0..n).map(|i| {
                wire(&format!("w{i}"), [1200. + i as f32 * 240., 150.], [200., 20.], 680.)
            }).collect();
            let (lanes, stats) = plan(&wires);
            assert_eq!(stats.cramped, 0);
            let mut arrivals: Vec<i8> = lanes.iter().map(|l| l.unwrap().arrival).collect();
            arrivals.sort();
            arrivals.dedup();
            assert_eq!(arrivals.len(), n, "{n} wires share a height");
            assert!(arrivals.contains(&0), "one is level with the input: {arrivals:?}");
            let (above, below) = (arrivals.iter().filter(|a| **a < 0).count(), arrivals.iter().filter(|a| **a > 0).count());
            assert!(above.abs_diff(below) <= 1, "{arrivals:?}");
            assert!(arrivals.iter().all(|a| f32::from(a.abs()) <= ARRIVAL_SPREAD));
            // From the across runs to the input, only the socket is shared.
            let ends: Vec<Vec<Vec2>> = draw(&wires).into_iter()
                .map(|r| r.points.into_iter().filter(|p| p.x < 199.).collect()).collect();
            for i in 0..n {
                for j in i + 1..n {
                    let crossed = ends[i].windows(2).any(|a| ends[j].windows(2)
                        .any(|b| crate::graph_geometry::intersection(a[0], a[1], b[0], b[1]).is_some()));
                    assert!(!crossed, "{n} wires: {i} crosses {j}");
                }
            }
        }
    }

    #[test]
    fn a_forward_wire_keeps_the_level_arrival_and_near_ports_share_the_room() {
        let input = [200., 20.];
        let returning = |i: usize, to: [f32; 2]| wire(&format!("w{i}{}", to[1]), [1200. + i as f32 * 240., 150.], to, 680.);
        let mut wires: Vec<_> = (0..3).map(|i| returning(i, input)).collect();
        wires.push(wire("forward", [0., 20.], input, 680.));
        let (lanes, _) = plan(&wires);
        let mut arrivals: Vec<i8> = lanes.iter().flatten().map(|l| l.arrival).collect();
        arrivals.sort();
        assert_eq!(arrivals, [-12, 12, 24]);
        // A single return wire is level, also beside a forward wire.
        let wires = [returning(0, input), wire("forward", [0., 200.], input, 680.)];
        let (lanes, _) = plan(&wires);
        assert_eq!(lanes[0].unwrap().arrival, 0);
        let end: Vec<_> = draw(&wires)[0].points.iter().rev().take_while(|p| p.x > 175.).map(|p| p.y).collect();
        assert!(end.len() > 1 && end.iter().all(|y| (y - input[1]).abs() < 0.01), "{end:?}");
        // In front of a neighbour's output it steps aside: both would read as one line.
        let (lanes, _) = plan(&[returning(0, input), wire("facing", [160., 30.], [-700., 20.], 680.)]);
        assert_ne!(lanes[0].unwrap().arrival, 0);
        // Two inputs 28 units apart: neither fan reaches into the other's half.
        let below = [200., 48.];
        let wires: Vec<_> = (0..3).map(|i| returning(i, input)).chain((3..6).map(|i| returning(i, below))).collect();
        let (lanes, _) = plan(&wires);
        assert!(lanes.iter().flatten().all(|l| l.arrival.abs() < 14), "{lanes:?}");
    }
}
