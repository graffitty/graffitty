//! LinearLight pass grouping for the main pass.
//!
//! LinearLight quads draw through the target's sRGB view, and every switch
//! between that view and the normal one begins a render pass. `frame_steps`
//! reorders a frame's steps so LinearLight runs share passes, moving a step
//! only past steps whose pixels it cannot touch.

use super::{PassCount, count_pass};
use gpui::{Bounds, PrimitiveBatch, QuadComposite, ScaledPixels, Scene};
use std::ops::Range;

/// One step of the main pass. Quad batches become runs of one composite so
/// LinearLight runs can share render passes (`frame_steps`).
/// No `Debug`: gpui's `QuadComposite` has none.
#[derive(Clone, PartialEq)]
pub(super) enum Step {
    /// A batch other than quads, by index into the frame's batches.
    Batch(usize),
    /// Consecutive quads drawn with one composite.
    Quads {
        range: Range<usize>,
        composite: QuadComposite,
    },
}

/// How a step may move when LinearLight runs are grouped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StepClass {
    /// Draws on the target's normal view.
    Normal,
    /// A LinearLight run, drawn through the target's sRGB view.
    Linear,
    /// Reads the target (backdrop blur, alpha fringes) or is not modeled:
    /// nothing moves across it.
    Barrier,
}

/// Whether LinearLight runs are grouped: always, except in `render-counts`
/// builds run with `GPUI_WGPU_LINEAR_SCHEDULE=0` (bench baseline).
pub(super) fn linear_grouping() -> bool {
    #[cfg(feature = "render-counts")]
    {
        static GROUPING: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *GROUPING.get_or_init(|| {
            std::env::var("GPUI_WGPU_LINEAR_SCHEDULE").map_or(true, |value| value != "0")
        })
    }
    #[cfg(not(feature = "render-counts"))]
    true
}

/// Grouping the whole window gives up after this many area comparisons,
/// about a quarter millisecond. The chunked fallback then spends at most
/// this much again (`chunked_order_into`).
const GROUP_WORK_BUDGET: usize = 1 << 18;
/// ... or this many ordering edges (512 KiB).
const GROUP_EDGE_BUDGET: usize = 1 << 16;
/// Steps per chunk the fallback groups on its own: at most 496 pairs and
/// edges each, so the pair count alone never spends a chunk's share.
const CHUNK_STEPS: usize = 32;

/// A frame's batches as main-pass steps, written to `steps`.
///
/// With `linear` (an sRGB view and pipeline exist) and `grouping`, steps
/// from just before the first LinearLight run to the last one are reordered
/// only where it cannot change a pixel, so the runs share render passes
/// (`linear_order_into`). Steps outside that window never move. Grouping
/// is skipped when it cannot save a pass: fewer than two runs, or no
/// normal step between them. When the whole window exceeds the budget
/// (a dense graph over many panes), its chunks are grouped one by one
/// (`chunked_order_into`) instead of drawing every run in its own pass.
///
/// Otherwise the steps are the batches in scene order.
pub(super) fn frame_steps(
    scene: &Scene,
    batches: &[PrimitiveBatch],
    linear: bool,
    grouping: bool,
    scratch: &mut GroupScratch,
    steps: &mut Vec<Step>,
) {
    steps.clear();
    for (index, batch) in batches.iter().enumerate() {
        let PrimitiveBatch::Quads(range) = batch else {
            steps.push(Step::Batch(index));
            continue;
        };
        let quads = &scene.quads[range.clone()];
        let mut start = range.start;
        for run in quads.chunk_by(|a, b| a.background.composite == b.background.composite) {
            steps.push(Step::Quads {
                range: start..start + run.len(),
                composite: run[0].background.composite,
            });
            start += run.len();
        }
    }
    if !linear {
        return;
    }
    let is_linear = |step: &Step| step_class(step) == StepClass::Linear;
    let runs = steps.iter().filter(|step| is_linear(*step)).count();
    count_pass(PassCount::LinearRun, runs as u64);
    let (Some(first), Some(last)) = (
        steps.iter().position(is_linear),
        steps.iter().rposition(is_linear),
    ) else {
        return;
    };
    if !grouping
        || runs < 2
        || !steps[first..last]
            .iter()
            .any(|step| step_class(step) == StepClass::Normal)
    {
        return;
    }
    // One step before the first run: the scheduler then opens in the normal
    // lane the pass is already in, so later normal steps join it before the
    // first sRGB-view pass.
    let window = first.saturating_sub(1)..last + 1;
    #[cfg(feature = "render-counts")]
    let started = std::time::Instant::now();
    let grouped = {
        let GroupScratch {
            classes,
            areas,
            order,
            chunked,
            reordered,
        } = scratch;
        let window_steps = &steps[window.clone()];
        classes.clear();
        classes.extend(window_steps.iter().map(step_class));
        areas.fill(scene, batches, window_steps);
        let mut work = 0;
        let whole = linear_order_into(
            classes,
            lane(classes[0]),
            |a, b| areas.overlap(a, b, &mut work, GROUP_WORK_BUDGET),
            order,
        );
        if !whole {
            // Counted as before: the whole window was over budget.
            count_pass(PassCount::GroupSkipped, 1);
            chunked_order_into(
                classes,
                |a, b, work, budget| areas.overlap(a, b, work, budget),
                order,
                chunked,
            );
        }
        let drawn = if whole { &order.order } else { &*chunked };
        let moved = drawn
            .iter()
            .enumerate()
            .any(|(at, &index)| at != index as usize);
        if moved {
            reordered.clear();
            reordered.extend(
                drawn
                    .iter()
                    .map(|&index| window_steps[index as usize].clone()),
            );
        }
        moved
    };
    if grouped {
        steps[window].clone_from_slice(&scratch.reordered);
    }
    #[cfg(feature = "render-counts")]
    let _ = count_pass(PassCount::GroupNanos, started.elapsed().as_nanos() as u64);
}

/// The view a step draws through: 1 for LinearLight runs, else 0.
fn lane(class: StepClass) -> usize {
    usize::from(class == StepClass::Linear)
}

/// View switches drawing `lanes` after a step of lane `previous`.
fn switches(previous: Option<usize>, lanes: impl Iterator<Item = usize>) -> usize {
    let mut last = previous;
    let mut count = 0;
    for lane in lanes {
        count += usize::from(last.is_some_and(|last| last != lane));
        last = Some(lane);
    }
    count
}

fn step_class(step: &Step) -> StepClass {
    match step {
        Step::Batch(_) => StepClass::Normal,
        Step::Quads {
            composite: QuadComposite::LinearLight,
            ..
        } => StepClass::Linear,
        Step::Quads {
            composite: QuadComposite::Normal | QuadComposite::SourceOver,
            ..
        } => StepClass::Normal,
        Step::Quads { .. } => StepClass::Barrier,
    }
}

/// Splits LinearLight run `range` for the sampled fallback
/// (`fs_linear_quad_sampled`), which blends over a copy of the target taken
/// before each part. A quad overlapping an earlier quad of its part would
/// read pixels from before that quad, so it starts the next part. Each part
/// comes with the whole pixels it may write (scene coordinates), which
/// bounds its copy. `parts` and `areas` are cleared and reused.
pub(super) fn sampled_parts(
    scene: &Scene,
    range: Range<usize>,
    parts: &mut Vec<(Range<usize>, [f32; 4])>,
    areas: &mut Vec<[f32; 4]>,
) {
    let start = range.start;
    let quads = scene.quads[range].iter().map(|quad| masked(rect(&quad.bounds, 0.), &quad.content_mask));
    split_parts(quads, start, parts, areas);
}

/// `sampled_parts` for a LinearLight path group's composite sprites
/// (`fs_path_linear_sampled`), by sprite index. Sprites are clipped
/// bounds already. Overlapping sprites each composite the whole
/// intermediate there, so the later one reads the earlier one's result.
pub(super) fn sampled_sprite_parts<'a>(
    sprites: impl Iterator<Item = &'a Bounds<ScaledPixels>>,
    parts: &mut Vec<(Range<usize>, [f32; 4])>,
    areas: &mut Vec<[f32; 4]>,
) {
    split_parts(sprites.map(|bounds| covered(rect(bounds, 0.))), 0, parts, areas);
}

fn split_parts(
    quads: impl Iterator<Item = Area>,
    start: usize,
    parts: &mut Vec<(Range<usize>, Area)>,
    areas: &mut Vec<Area>,
) {
    parts.clear();
    areas.clear();
    let mut part = (start..start, NOWHERE);
    for (index, area) in (start..).zip(quads) {
        // Fully masked quads write nothing and overlap nothing.
        let empty = area[0] >= area[2] || area[1] >= area[3];
        // Rows of disjoint cells extend the union in constant time. Bound
        // scans inside it so a large grid cannot force quadratic work.
        if !empty
            && areas_overlap(&part.1, &area)
            && (areas.len() >= 512 || areas.iter().any(|earlier| areas_overlap(earlier, &area)))
        {
            parts.push(std::mem::replace(&mut part, (index..index, NOWHERE)));
            areas.clear();
        }
        part.0.end = index + 1;
        if !empty {
            part.1 = area_union(part.1, area);
            areas.push(area);
        }
    }
    if !part.0.is_empty() {
        parts.push(part);
    }
}

/// Buffers for grouping, reused across frames.
#[derive(Default)]
pub(super) struct GroupScratch {
    classes: Vec<StepClass>,
    areas: StepAreas,
    order: OrderScratch,
    /// `chunked_order_into`'s result: step indices in drawing order.
    chunked: Vec<u32>,
    reordered: Vec<Step>,
}

/// `linear_order_into`'s edges (compressed rows) and queues.
#[derive(Default)]
struct OrderScratch {
    edges: Vec<(u32, u32)>,
    offsets: Vec<u32>,
    targets: Vec<u32>,
    waiting: Vec<u32>,
    ready: [std::collections::BinaryHeap<std::cmp::Reverse<u32>>; 2],
    /// The result: step indices in drawing order.
    order: Vec<u32>,
}

/// Writes to `scratch.order` an order of the steps that keeps
/// every overlapping pair (and everything around a barrier) in scene order
/// and draws as many steps of one view as possible before switching.
///
/// Each phase drains every ready step of its view, starting with view
/// `start` (the first step's view, or the view a previous chunk ended in).
/// From the first step's view, after k phases this has drawn at least what
/// scene order draws in its first k runs of one view, so it never switches
/// more often.
///
/// `overlap` returns `None` once its budget is spent. Returns false, with
/// no order, then or past `GROUP_EDGE_BUDGET` edges.
fn linear_order_into(
    classes: &[StepClass],
    start: usize,
    mut overlap: impl FnMut(usize, usize) -> Option<bool>,
    scratch: &mut OrderScratch,
) -> bool {
    use std::cmp::Reverse;

    let count = classes.len();
    let lane = |index: usize| lane(classes[index]);
    let OrderScratch {
        edges,
        offsets,
        targets,
        waiting,
        ready,
        order,
    } = scratch;
    edges.clear();
    // Steps before the latest barrier already precede it.
    let mut barrier = 0;
    for later in 0..count {
        for earlier in barrier..later {
            let ordered = classes[earlier] == StepClass::Barrier
                || classes[later] == StepClass::Barrier
                || match overlap(earlier, later) {
                    Some(overlaps) => overlaps,
                    None => return false,
                };
            if ordered {
                if edges.len() == GROUP_EDGE_BUDGET {
                    return false;
                }
                edges.push((earlier as u32, later as u32));
            }
        }
        if classes[later] == StepClass::Barrier {
            barrier = later;
        }
    }

    // Successors as compressed rows; `order` is the fill cursor for now.
    offsets.clear();
    offsets.resize(count + 1, 0);
    waiting.clear();
    waiting.resize(count, 0);
    for &(earlier, later) in edges.iter() {
        offsets[earlier as usize + 1] += 1;
        waiting[later as usize] += 1;
    }
    for index in 0..count {
        offsets[index + 1] += offsets[index];
    }
    targets.clear();
    targets.resize(edges.len(), 0);
    order.clear();
    order.extend_from_slice(&offsets[..count]);
    for &(earlier, later) in edges.iter() {
        let at = &mut order[earlier as usize];
        targets[*at as usize] = later;
        *at += 1;
    }

    for queue in ready.iter_mut() {
        queue.clear();
    }
    for index in (0..count).filter(|&index| waiting[index] == 0) {
        ready[lane(index)].push(Reverse(index as u32));
    }
    let mut current = start;
    order.clear();
    while order.len() < count {
        if ready[current].is_empty() {
            current ^= 1;
        }
        // Unreachable when empty: edges only point forward.
        let Some(Reverse(index)) = ready[current].pop() else {
            return false;
        };
        order.push(index);
        let row = offsets[index as usize] as usize..offsets[index as usize + 1] as usize;
        for &next in &targets[row] {
            let next = next as usize;
            waiting[next] -= 1;
            if waiting[next] == 0 {
                ready[lane(next)].push(Reverse(next as u32));
            }
        }
    }
    true
}

/// The bounded fallback when the whole window exceeds the budget: chunks
/// of `CHUNK_STEPS` consecutive steps, each grouped on its own
/// (`linear_order_into`) and drawn in chunk order. No step leaves its
/// chunk, so every pair across chunks keeps scene order, as every
/// overlapping pair inside one does: no pixel changes.
///
/// Bounded: no retries. The chunks share one `GROUP_WORK_BUDGET`, each
/// getting a fair share of what earlier chunks left (`overlap(a, b, work,
/// budget)` returns `None` past `budget`). A chunk over its share, with
/// fewer than two LinearLight runs, or whose grouping would not switch
/// views less often, stays in scene order.
///
/// Never switches views more often than scene order: a grouped chunk is
/// taken only when its switches, plus one if it ends in another view than
/// scene order's chunk does, are fewer than scene order's from the same
/// point. Each chunk starts in the view the previous one ended in. Writes
/// step indices into `chunked`.
fn chunked_order_into(
    classes: &[StepClass],
    mut overlap: impl FnMut(usize, usize, &mut usize, usize) -> Option<bool>,
    scratch: &mut OrderScratch,
    chunked: &mut Vec<u32>,
) {
    chunked.clear();
    let chunks = classes.len().div_ceil(CHUNK_STEPS);
    let mut remaining = GROUP_WORK_BUDGET;
    // The view of the last step drawn so far.
    let mut previous: Option<usize> = None;
    for (done, first) in (0..classes.len()).step_by(CHUNK_STEPS).enumerate() {
        let end = (first + CHUNK_STEPS).min(classes.len());
        let part = &classes[first..end];
        let share = remaining / (chunks - done);
        let mut work = 0;
        let runs = part
            .iter()
            .filter(|&&class| class == StepClass::Linear)
            .count();
        let grouped = runs >= 2
            && linear_order_into(
                part,
                previous.unwrap_or(lane(part[0])),
                |a, b| overlap(first + a, first + b, &mut work, share),
                scratch,
            );
        remaining -= work.min(remaining);
        let scene_switches = switches(previous, part.iter().map(|&class| lane(class)));
        let better = grouped && {
            let order = &scratch.order;
            let ended_elsewhere = order
                .last()
                .is_some_and(|&last| lane(part[last as usize]) != lane(part[part.len() - 1]));
            switches(
                previous,
                order.iter().map(|&index| lane(part[index as usize])),
            ) + usize::from(ended_elsewhere)
                < scene_switches
        };
        if better {
            chunked.extend(scratch.order.iter().map(|&index| first as u32 + index));
        } else {
            chunked.extend(first as u32..end as u32);
        }
        previous = chunked.last().map(|&index| lane(classes[index as usize]));
    }
}

/// Pixels a primitive may write, as whole-pixel
/// [left, top, right, bottom) in scene pixels.
type Area = [f32; 4];
pub(super) const NOWHERE: Area = [
    f32::INFINITY,
    f32::INFINITY,
    f32::NEG_INFINITY,
    f32::NEG_INFINITY,
];
const ANYWHERE: Area = [
    f32::NEG_INFINITY,
    f32::NEG_INFINITY,
    f32::INFINITY,
    f32::INFINITY,
];

/// A rectangle as [left, top, right, bottom], flipped sizes included
/// (rasterizers draw flipped quads too), grown by `grow`.
fn rect(bounds: &Bounds<ScaledPixels>, grow: f32) -> [f32; 4] {
    let [x, y, width, height] = [
        bounds.origin.x.0,
        bounds.origin.y.0,
        bounds.size.width.0,
        bounds.size.height.0,
    ];
    [
        x.min(x + width) - grow,
        y.min(y + height) - grow,
        x.max(x + width) + grow,
        y.max(y + height) + grow,
    ]
}

/// Every whole pixel `rect` touches, edges included. Rasterization writes
/// a pixel only when its centre is inside the geometry, and every main-pass
/// pipeline discards fragments outside the content mask (`clip_distances`
/// or `mask_distances`; path composites draw clipped bounds), so this
/// contains every written pixel. Pixels shared by fractional edges count
/// for both sides (`shared_clip_pixel_keeps_original_blend_order`); rects
/// meeting on a whole-pixel edge stay disjoint.
fn covered([left, top, right, bottom]: [f32; 4]) -> Area {
    let area = [left.floor(), top.floor(), right.ceil(), bottom.ceil()];
    if area.iter().any(|value| value.is_nan()) {
        ANYWHERE
    } else {
        area
    }
}

pub(super) fn area_union(a: Area, b: Area) -> Area {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
}

fn areas_overlap(a: &Area, b: &Area) -> bool {
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}

/// `geometry`'s pixels that survive the content mask.
fn masked(geometry: [f32; 4], mask: &gpui::ContentMask<ScaledPixels>) -> Area {
    let (area, mask) = (covered(geometry), covered(rect(&mask.bounds, 0.)));
    [
        area[0].max(mask[0]),
        area[1].max(mask[1]),
        area[2].min(mask[2]),
        area[3].min(mask[3]),
    ]
}

/// Sprite geometry after `transformation`, under either matrix layout.
fn transformed(
    bounds: &Bounds<ScaledPixels>,
    transformation: &gpui::TransformationMatrix,
) -> [f32; 4] {
    let [left, top, right, bottom] = rect(bounds, 0.);
    if *transformation == gpui::TransformationMatrix::unit() {
        return [left, top, right, bottom];
    }
    let [[a, b], [c, d]] = transformation.rotation_scale;
    let [tx, ty] = transformation.translation;
    let mut area = NOWHERE;
    for [x, y] in [[left, top], [right, top], [left, bottom], [right, bottom]] {
        for [px, py] in [
            [a * x + b * y + tx, c * x + d * y + ty],
            [a * x + c * y + tx, b * x + d * y + ty],
        ] {
            area = area_union(area, [px, py, px, py]);
        }
    }
    area
}

fn for_each_area(
    scene: &Scene,
    batches: &[PrimitiveBatch],
    step: &Step,
    mut each: impl FnMut(Area),
) {
    let quads = |range: &Range<usize>, each: &mut dyn FnMut(Area)| {
        for quad in &scene.quads[range.clone()] {
            each(masked(rect(&quad.bounds, 0.), &quad.content_mask));
        }
    };
    let batch = match step {
        Step::Quads { range, .. } => return quads(range, &mut each),
        Step::Batch(index) => &batches[*index],
    };
    match batch {
        PrimitiveBatch::Quads(range) => quads(range, &mut each),
        PrimitiveBatch::Shadows(range) => {
            for shadow in &scene.shadows[range.clone()] {
                // `vs_shadow` leaves three blur radii for the tail; inset
                // shadows draw over the element.
                let tail = rect(&shadow.bounds, 3.0 * shadow.blur_radius.0.abs());
                let element = rect(&shadow.element_bounds, 0.);
                let [l, t, r, b] = area_union(tail, element);
                each(masked([l, t, r, b], &shadow.content_mask));
            }
        }
        PrimitiveBatch::Paths(range) => {
            for path in &scene.paths[range.clone()] {
                each(masked(rect(&path.bounds, 0.), &path.content_mask));
            }
        }
        PrimitiveBatch::Underlines(range) => {
            for underline in &scene.underlines[range.clone()] {
                each(masked(rect(&underline.bounds, 0.), &underline.content_mask));
            }
        }
        PrimitiveBatch::MonochromeSprites { range, .. } => {
            for sprite in &scene.monochrome_sprites[range.clone()] {
                each(masked(
                    transformed(&sprite.bounds, &sprite.transformation),
                    &sprite.content_mask,
                ));
            }
        }
        PrimitiveBatch::SubpixelSprites { range, .. } => {
            for sprite in &scene.subpixel_sprites[range.clone()] {
                each(masked(
                    transformed(&sprite.bounds, &sprite.transformation),
                    &sprite.content_mask,
                ));
            }
        }
        PrimitiveBatch::PolychromeSprites { range, .. } => {
            for sprite in &scene.polychrome_sprites[range.clone()] {
                each(masked(rect(&sprite.bounds, 0.), &sprite.content_mask));
            }
        }
        PrimitiveBatch::Surfaces(range) => {
            for surface in &scene.surfaces[range.clone()] {
                each(masked(rect(&surface.bounds, 0.), &surface.content_mask));
            }
        }
    }
}

/// Each step's outline and its primitives' areas, refilled every
/// frame into reused buffers.
#[derive(Default)]
struct StepAreas {
    outlines: Vec<Area>,
    parts: Vec<Range<usize>>,
    areas: Vec<Area>,
}

impl StepAreas {
    fn fill(&mut self, scene: &Scene, batches: &[PrimitiveBatch], steps: &[Step]) {
        self.outlines.clear();
        self.parts.clear();
        self.areas.clear();
        for step in steps {
            let start = self.areas.len();
            let mut outline = NOWHERE;
            let areas = &mut self.areas;
            for_each_area(scene, batches, step, |area| {
                // Empty: no pixel centre survives, nothing is written.
                if area[0] < area[2] && area[1] < area[3] {
                    outline = area_union(outline, area);
                    areas.push(area);
                }
            });
            self.parts.push(start..self.areas.len());
            self.outlines.push(outline);
        }
    }

    /// `Some(false)` only when no pixel can be written by both steps; `None`
    /// once `work` (comparisons so far) passes `budget`.
    ///
    /// Outlines first. When they meet, only the primitives inside the other
    /// step's outline are compared, so a large step (a pane's text, its
    /// panel spans) is not judged by its outline alone.
    fn overlap(&self, a: usize, b: usize, work: &mut usize, budget: usize) -> Option<bool> {
        *work += 1;
        let (outline_a, outline_b) = (&self.outlines[a], &self.outlines[b]);
        if !areas_overlap(outline_a, outline_b) {
            return (*work <= budget).then_some(false);
        }
        let (parts_a, parts_b) = (
            &self.areas[self.parts[a].clone()],
            &self.areas[self.parts[b].clone()],
        );
        *work += parts_a.len();
        for area in parts_a.iter().filter(|area| areas_overlap(area, outline_b)) {
            *work += parts_b.len();
            if *work > budget {
                return None;
            }
            if parts_b.iter().any(|other| areas_overlap(area, other)) {
                return Some(true);
            }
        }
        (*work <= budget).then_some(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{ContentMask, Point, Size};

    fn linear_order(classes: &[StepClass], overlap: impl Fn(usize, usize) -> bool) -> Vec<usize> {
        let mut scratch = OrderScratch::default();
        assert!(linear_order_into(
            classes,
            classes.first().map_or(0, |&class| lane(class)),
            |a, b| Some(overlap(a, b)),
            &mut scratch
        ));
        scratch.order.iter().map(|&index| index as usize).collect()
    }

    #[test]
    fn sampled_parts_keep_long_rows_together_and_bound_interior_scans() {
        let row = (0..4096).map(|i| [2. * i as f32, 0., 2. * i as f32 + 1., 1.]);
        let hole = [1., 0., 2., 1.];
        let (mut parts, mut areas) = (Vec::new(), Vec::new());
        split_parts(row.chain([hole, hole]), 0, &mut parts, &mut areas);
        assert_eq!(parts, [(0..4096, [0., 0., 8191., 1.]), (4096..4097, hole), (4097..4098, hole)]);
    }

    #[test]
    fn sampled_parts_split_only_at_overlaps_and_bound_each_copy() {
        let split = |quads: &[Area]| {
            let (mut parts, mut areas) = (Vec::new(), Vec::new());
            split_parts(quads.iter().copied(), 10, &mut parts, &mut areas);
            parts
        };
        // Disjoint panes share one part; the copy is their union.
        assert_eq!(split(&[[0., 0., 4., 4.], [8., 0., 12., 4.]]), vec![(10..12, [0., 0., 12., 4.])]);
        // Meeting on a whole-pixel edge is not an overlap.
        assert_eq!(split(&[[0., 0., 4., 4.], [4., 0., 8., 4.]]).len(), 1);
        // The second quad reads the first one's pixels: a new part and copy.
        assert_eq!(
            split(&[[0., 0., 4., 4.], [8., 0., 12., 4.], [2., 2., 6., 6.]]),
            vec![(10..12, [0., 0., 12., 4.]), (12..13, [2., 2., 6., 6.])],
        );
        // A fully masked quad joins the part without widening its copy.
        assert_eq!(split(&[[0., 0., 4., 4.], [9., 9., 9., 9.]]), vec![(10..12, [0., 0., 4., 4.])]);
        assert!(split(&[]).is_empty());
    }

    #[test]
    fn sampled_sprite_parts_count_sprites_and_cover_fractional_edges() {
        let sprite = |x: f32, y: f32, w: f32, h: f32| Bounds {
            origin: Point { x: ScaledPixels(x), y: ScaledPixels(y) },
            size: Size { width: ScaledPixels(w), height: ScaledPixels(h) },
        };
        let (mut parts, mut areas) = (Vec::new(), Vec::new());
        // Layered paths: one sprite each. The third overlaps the first.
        let sprites = [sprite(0.5, 0., 3., 4.), sprite(8., 0., 4., 4.), sprite(2., 2., 4., 4.)];
        sampled_sprite_parts(sprites.iter(), &mut parts, &mut areas);
        assert_eq!(parts, vec![(0..2, [0., 0., 12., 4.]), (2..3, [2., 2., 6., 6.])]);
        // A run's union sprite: one part, one copy.
        sampled_sprite_parts([sprite(0., 0., 16., 16.)].iter(), &mut parts, &mut areas);
        assert_eq!(parts, vec![(0..1, [0., 0., 16., 16.])]);
    }

    #[test]
    fn grouping_gives_up_on_its_budget_and_reuses_buffers() {
        use StepClass::{Linear as L, Normal as N};
        let classes = [L, N, L];
        let mut scratch = OrderScratch::default();
        assert!(
            !linear_order_into(&classes, 1, |_, _| None, &mut scratch),
            "spent budget: scene order"
        );
        assert!(linear_order_into(
            &classes,
            1,
            |_, _| Some(false),
            &mut scratch
        ));
        assert_eq!(scratch.order, [0, 2, 1]);
        assert!(linear_order_into(
            &classes,
            1,
            |a, b| Some((a, b) == (1, 2)),
            &mut scratch
        ));
        assert_eq!(
            scratch.order,
            [0, 1, 2],
            "a reused scratch keeps no stale edges"
        );
        let mut parts = vec![[1., 1., 2., 2.]; 64];
        parts.extend([[3., 3., 4., 4.]; 64]);
        let areas = StepAreas {
            outlines: vec![[0., 0., 10., 10.]; 2],
            parts: vec![0..64, 64..128],
            areas: parts,
        };
        let mut work = GROUP_WORK_BUDGET - 10;
        assert_eq!(
            areas.overlap(0, 1, &mut work, GROUP_WORK_BUDGET),
            None,
            "64 x 64 refinement exceeds the rest"
        );
        let mut work = 0;
        assert_eq!(
            areas.overlap(0, 1, &mut work, GROUP_WORK_BUDGET),
            Some(false),
            "within budget: every pair compared"
        );
        assert_eq!(work, 1 + 64 + 64 * 64);
    }

    fn view_switches(order: &[usize], classes: &[StepClass]) -> usize {
        let linear = |index: &usize| classes[*index] == StepClass::Linear;
        order
            .windows(2)
            .filter(|pair| linear(&pair[0]) != linear(&pair[1]))
            .count()
    }

    #[test]
    fn linear_runs_of_disjoint_panes_share_one_pass() {
        use StepClass::{Linear as L, Normal as N};
        // Three panes: glow, LinearLight panel, text. Only a pane's own steps overlap.
        let classes = [N, L, N, N, L, N, N, L, N];
        let order = linear_order(&classes, |a, b| a / 3 == b / 3);
        assert_eq!(order, [0, 3, 6, 1, 4, 7, 2, 5, 8]);
        assert_eq!(view_switches(&order, &classes), 2);
        assert_eq!(
            view_switches(&(0..classes.len()).collect::<Vec<_>>(), &classes),
            6
        );
        // Text 0 overlapping panel 1 keeps panel 1 after it.
        let order = linear_order(&classes, |a, b| a / 3 == b / 3 || (a, b) == (2, 4));
        let at = |step| order.iter().position(|&index| index == step).unwrap();
        assert!(at(2) < at(4), "{order:?}");
    }

    #[test]
    fn nothing_moves_across_a_barrier() {
        use StepClass::{Barrier as B, Linear as L, Normal as N};
        let classes = [L, N, B, L, N, L];
        let order = linear_order(&classes, |_, _| false);
        // The normal phase that reached the barrier continues past it.
        assert_eq!(order, [0, 1, 2, 4, 3, 5]);
    }

    /// Random classes and overlaps: a valid order that keeps every
    /// overlapping or barrier pair and never switches views more often.
    #[test]
    fn linear_order_keeps_overlaps_and_never_adds_switches() {
        use StepClass::{Barrier as B, Linear as L, Normal as N};
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = move |below: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % below
        };
        for case in 0..4000 {
            let count = 1 + next(40) as usize;
            let kinds: &[StepClass] = if case % 2 == 0 {
                &[N, L]
            } else {
                &[N, N, N, L, L, L, B]
            };
            let classes: Vec<StepClass> = (0..count)
                .map(|_| kinds[next(kinds.len() as u64) as usize])
                .collect();
            let density = next(100);
            let overlaps: Vec<bool> = (0..count * count).map(|_| next(100) < density).collect();
            let overlap = |a: usize, b: usize| overlaps[a.min(b) * count + a.max(b)];
            let order = linear_order(&classes, overlap);
            let mut at = vec![usize::MAX; count];
            for (position, &step) in order.iter().enumerate() {
                assert_eq!(at[step], usize::MAX, "step {step} twice");
                at[step] = position;
            }
            for a in 0..count {
                for b in a + 1..count {
                    if classes[a] == B || classes[b] == B || overlap(a, b) {
                        assert!(at[a] < at[b], "case {case}: {a} must precede {b}");
                    }
                }
            }
            let scene_order: Vec<usize> = (0..count).collect();
            assert!(
                view_switches(&order, &classes) <= view_switches(&scene_order, &classes),
                "case {case}"
            );
        }
    }

    /// `chunked_order_into` where each comparison costs `cost(a, b)`
    /// work: the order and all the work spent.
    fn chunked_order(
        classes: &[StepClass],
        overlap: impl Fn(usize, usize) -> bool,
        cost: impl Fn(usize, usize) -> usize,
    ) -> (Vec<usize>, usize) {
        let (mut scratch, mut chunked, mut spent) = (OrderScratch::default(), Vec::new(), 0);
        chunked_order_into(
            classes,
            |a, b, work, budget| {
                *work += cost(a, b);
                spent += cost(a, b);
                (*work <= budget).then(|| overlap(a, b))
            },
            &mut scratch,
            &mut chunked,
        );
        (chunked.iter().map(|&index| index as usize).collect(), spent)
    }

    /// Every step once; overlapping, barrier and cross-chunk pairs in
    /// scene order.
    fn assert_keeps_order(
        order: &[usize],
        classes: &[StepClass],
        overlap: impl Fn(usize, usize) -> bool,
    ) {
        let mut at = vec![usize::MAX; classes.len()];
        for (position, &step) in order.iter().enumerate() {
            assert_eq!(at[step], usize::MAX, "step {step} twice");
            at[step] = position;
        }
        assert!(
            at.iter().all(|&position| position != usize::MAX),
            "a step is missing"
        );
        for a in 0..classes.len() {
            for b in a + 1..classes.len() {
                if classes[a] == StepClass::Barrier
                    || classes[b] == StepClass::Barrier
                    || overlap(a, b)
                    || a / CHUNK_STEPS != b / CHUNK_STEPS
                {
                    assert!(at[a] < at[b], "{a} must precede {b}");
                }
            }
        }
    }

    /// The midgrid17 shape: so many panes that grouping the whole window
    /// runs out of budget. Before, every run then took its own pass.
    #[test]
    fn a_dense_window_over_budget_groups_in_bounded_chunks() {
        use StepClass::{Linear as L, Normal as N};
        // 100 panes: glow, LinearLight panel, text. Only a pane's own steps overlap.
        let classes: Vec<StepClass> = (0..100).flat_map(|_| [N, L, N]).collect();
        let overlap = |a: usize, b: usize| a / 3 == b / 3;
        // Each comparison costs what refining a dense pane's glyphs does.
        let mut work = 0;
        assert!(
            !linear_order_into(
                &classes,
                0,
                |a, b| {
                    work += 40;
                    (work <= GROUP_WORK_BUDGET).then(|| overlap(a, b))
                },
                &mut OrderScratch::default(),
            ),
            "the whole window is over budget"
        );
        let (order, spent) = chunked_order(&classes, overlap, |_, _| 40);
        assert_keeps_order(&order, &classes, overlap);
        let scene: Vec<usize> = (0..classes.len()).collect();
        let chunks = classes.len().div_ceil(CHUNK_STEPS);
        assert_eq!(view_switches(&scene, &classes), 200);
        let switched = view_switches(&order, &classes);
        assert!(
            switched <= 2 * chunks,
            "{switched} switches over {chunks} chunks"
        );
        assert!(spent <= GROUP_WORK_BUDGET, "{spent}");
    }

    #[test]
    fn a_chunk_over_its_share_stays_in_scene_order_and_the_rest_still_group() {
        use StepClass::{Linear as L, Normal as N};
        let classes: Vec<StepClass> = (0..100).flat_map(|_| [N, L, N]).collect();
        let overlap = |a: usize, b: usize| a / 3 == b / 3;
        // The first chunk's pairs are far too costly for its share.
        let cost = |a: usize, b: usize| {
            if a < CHUNK_STEPS && b < CHUNK_STEPS {
                10_000
            } else {
                40
            }
        };
        let (order, spent) = chunked_order(&classes, overlap, cost);
        assert_keeps_order(&order, &classes, overlap);
        assert_eq!(
            order[..CHUNK_STEPS],
            (0..CHUNK_STEPS).collect::<Vec<_>>(),
            "no retry: scene order"
        );
        assert_ne!(
            order[CHUNK_STEPS..],
            (CHUNK_STEPS..classes.len()).collect::<Vec<_>>()
        );
        let scene: Vec<usize> = (0..classes.len()).collect();
        assert!(view_switches(&order, &classes) < view_switches(&scene, &classes) / 4);
        // One comparison past its share at most.
        assert!(spent <= GROUP_WORK_BUDGET + 10_000, "{spent}");
    }

    /// Random classes, overlaps and comparison costs, many windows longer
    /// than a chunk: a valid order (`assert_keeps_order`) that never
    /// switches views more often than scene order, within the budget plus
    /// one comparison per chunk.
    #[test]
    fn chunked_order_keeps_overlaps_never_adds_switches_and_stays_bounded() {
        use StepClass::{Barrier as B, Linear as L, Normal as N};
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = move |below: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % below
        };
        for case in 0..1500 {
            let count = 1 + next(140) as usize;
            let kinds: &[StepClass] = if case % 2 == 0 {
                &[N, L]
            } else {
                &[N, N, N, L, L, L, B]
            };
            let classes: Vec<StepClass> = (0..count)
                .map(|_| kinds[next(kinds.len() as u64) as usize])
                .collect();
            let density = next(100);
            let overlaps: Vec<bool> = (0..count * count).map(|_| next(100) < density).collect();
            let overlap = |a: usize, b: usize| overlaps[a.min(b) * count + a.max(b)];
            // Up to 400 per comparison: some chunks run out of their share.
            let scale = 1 + next(400);
            let costs: Vec<usize> = (0..count * count)
                .map(|_| 1 + next(scale) as usize)
                .collect();
            let cost = |a: usize, b: usize| costs[a.min(b) * count + a.max(b)];
            let (order, spent) = chunked_order(&classes, overlap, cost);
            assert_keeps_order(&order, &classes, overlap);
            let scene: Vec<usize> = (0..count).collect();
            assert!(
                view_switches(&order, &classes) <= view_switches(&scene, &classes),
                "case {case}"
            );
            assert!(
                spent <= GROUP_WORK_BUDGET + 400 * count.div_ceil(CHUNK_STEPS),
                "case {case}: {spent}"
            );
        }
    }

    #[test]
    fn step_areas_compare_primitives_only_when_outlines_meet() {
        let areas = StepAreas {
            outlines: vec![
                [0., 0., 20., 20.],
                [10., 10., 30., 30.],
                [40., 0., 50., 10.],
                [0., 0., 30., 30.],
            ],
            parts: vec![0..2, 2..3, 3..4, 4..6],
            areas: vec![
                [0., 0., 5., 5.],
                [15., 15., 20., 20.],
                [10., 10., 14., 14.],
                [40., 0., 50., 10.],
                [0., 0., 30., 1.],
                [29., 0., 30., 30.],
            ],
        };
        let mut work = 0;
        assert_eq!(
            areas.overlap(0, 1, &mut work, GROUP_WORK_BUDGET),
            Some(false),
            "outlines meet, primitives do not"
        );
        assert_eq!(
            areas.overlap(0, 2, &mut work, GROUP_WORK_BUDGET),
            Some(false),
            "outlines apart"
        );
        assert_eq!(
            areas.overlap(0, 3, &mut work, GROUP_WORK_BUDGET),
            Some(true),
            "[0, 0, 5, 5] meets the top edge"
        );
        assert_eq!(
            areas.overlap(1, 3, &mut work, GROUP_WORK_BUDGET),
            Some(false),
            "an L-shaped step is judged by its primitives, not its outline"
        );
    }

    #[test]
    fn primitive_areas_contain_what_shaders_draw() {
        let bounds = |x: f32, y: f32, w: f32, h: f32| Bounds {
            origin: Point {
                x: ScaledPixels(x),
                y: ScaledPixels(y),
            },
            size: Size {
                width: ScaledPixels(w),
                height: ScaledPixels(h),
            },
        };
        assert_eq!(
            covered(rect(&bounds(10., 10., -4., 6.), 0.)),
            [6., 10., 10., 16.],
            "flipped quads draw too"
        );
        assert_eq!(covered(rect(&bounds(f32::NAN, 0., 1., 1.), 0.)), ANYWHERE);
        assert_eq!(
            covered([15.5, 0., 16.5, 1.]),
            [15., 0., 17., 1.],
            "fractional edges keep shared pixels"
        );
        let mask = ContentMask {
            bounds: bounds(0., 0., 15.5, 16.),
        };
        let clipped = masked(rect(&bounds(0., 0., 32., 16.), 0.), &mask);
        assert!(
            areas_overlap(&clipped, &covered([15.5, 0., 16.5, 16.])),
            "{clipped:?}"
        );
        let left = masked(
            rect(&bounds(0., 0., 32., 16.), 0.),
            &ContentMask {
                bounds: bounds(0., 0., 32., 16.),
            },
        );
        assert!(
            !areas_overlap(&left, &covered(rect(&bounds(32., 0., 32., 16.), 0.))),
            "whole-pixel neighbours"
        );
        let rotated = gpui::TransformationMatrix {
            rotation_scale: [[0., -1.], [1., 0.]],
            translation: [100., 0.],
        };
        let area = transformed(&bounds(0., 0., 10., 2.), &rotated);
        for corner in [[100., 0.], [98., 10.], [102., -10.]] {
            assert!(
                area[0] <= corner[0]
                    && corner[0] <= area[2]
                    && area[1] <= corner[1]
                    && corner[1] <= area[3],
                "{area:?}"
            );
        }
    }
}
