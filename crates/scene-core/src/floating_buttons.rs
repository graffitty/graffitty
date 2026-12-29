//! Place floating controls around the keyboard and other window obstructions.
//!
//! Preferred spots belong to a reference canvas, never the area the keyboard
//! leaves. Nearby buttons on the same edge travel together as one group;
//! separate edge groups spread apart when the canvas grows. A group breaks
//! apart only when it cannot fit whole.

/// Space kept between placed groups.
const GAP: f32 = 12.;
/// Buttons this close (on the same edge) form one group.
const NEAR: f32 = 40.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn new(origin: [f32; 2], size: [f32; 2]) -> Self {
        Self { x: origin[0], y: origin[1], w: size[0], h: size[1] }
    }
    pub fn origin(&self) -> [f32; 2] {
        [self.x, self.y]
    }
    fn end(&self) -> [f32; 2] {
        [self.x + self.w, self.y + self.h]
    }
    fn center(&self) -> [f32; 2] {
        [self.x + self.w / 2., self.y + self.h / 2.]
    }
    fn has_area(&self) -> bool {
        self.w > 0. && self.h > 0.
    }
    fn grow(&self, by: f32) -> Self {
        Self { x: self.x - by, y: self.y - by, w: self.w + 2. * by, h: self.h + 2. * by }
    }
    /// Rect2.intersects: touching edges do not count.
    fn intersects(&self, other: &Self) -> bool {
        self.x < other.end()[0] && other.x < self.end()[0] && self.y < other.end()[1] && other.y < self.end()[1]
    }
    fn encloses(&self, other: &Self) -> bool {
        other.x >= self.x && other.y >= self.y && other.end()[0] <= self.end()[0] && other.end()[1] <= self.end()[1]
    }
    fn merge(&self, other: &Self) -> Self {
        let (x, y) = (self.x.min(other.x), self.y.min(other.y));
        let end = [self.end()[0].max(other.end()[0]), self.end()[1].max(other.end()[1])];
        Self { x, y, w: end[0] - x, h: end[1] - y }
    }
    fn moved(&self, to: [f32; 2]) -> Self {
        Self { x: to[0], y: to[1], ..*self }
    }
}

/// Which third of the canvas a coordinate is in: start, middle or end edge.
fn attachment(value: f32) -> f32 {
    if value < 1. / 3. {
        0.
    } else if value > 2. / 3. {
        1.
    } else {
        0.5
    }
}

fn edge(center: [f32; 2], canvas: [f32; 2]) -> [f32; 2] {
    [attachment(center[0] / canvas[0].max(1.)), attachment(center[1] / canvas[1].max(1.))]
}

/// The free spot nearest `rect` inside `bounds`, clear of `occupied`.
fn fit(rect: Rect, bounds: Rect, occupied: &[Rect]) -> Option<Rect> {
    let mut xs = vec![rect.x.clamp(bounds.x, bounds.x.max(bounds.end()[0] - rect.w))];
    let mut ys = vec![rect.y.clamp(bounds.y, bounds.y.max(bounds.end()[1] - rect.h))];
    for other in occupied {
        xs.push(other.end()[0] + GAP);
        xs.push(other.x - GAP - rect.w);
        ys.push(other.end()[1] + GAP);
        ys.push(other.y - GAP - rect.h);
    }
    let mut best = None;
    let mut cost = f32::INFINITY;
    for &x in &xs {
        for &y in &ys {
            let candidate = rect.moved([x, y]);
            if !bounds.encloses(&candidate) {
                continue;
            }
            let clear = occupied.iter().all(|other| !candidate.grow(GAP * 0.5).intersects(&other.grow(GAP * 0.5)));
            let distance = (x - rect.x).powi(2) + (y - rect.y).powi(2);
            if clear && distance < cost {
                best = Some(candidate);
                cost = distance;
            }
        }
    }
    best
}

struct Group {
    members: Vec<usize>,
    bounds: Rect,
    affinity: [f32; 2],
}

/// Places each button's `homes` rect (laid out on `reference`) on `canvas`,
/// inside `bounds`. Returns each button's top-left.
pub fn solve<Id: Clone>(homes: &[(Id, Rect)], reference: [f32; 2], canvas: [f32; 2], bounds: Rect) -> Vec<(Id, [f32; 2])> {
    let mut groups: Vec<Group> = Vec::new();
    for (index, (_, rect)) in homes.iter().enumerate() {
        let mut members = vec![index];
        let mut merged = *rect;
        let affinity = edge(rect.center(), reference);
        let mut changed = true;
        while changed {
            changed = false;
            for i in (0..groups.len()).rev() {
                if affinity == groups[i].affinity && merged.grow(NEAR).intersects(&groups[i].bounds) {
                    let group = groups.remove(i);
                    members.extend(group.members);
                    merged = merged.merge(&group.bounds);
                    changed = true;
                }
            }
        }
        groups.push(Group { members, bounds: merged, affinity });
    }
    // A centered group has room on both sides, so it makes way for the ones at an edge.
    groups.sort_by_key(|group| edge(group.bounds.center(), reference)[0] == 0.5);
    let mut result = Vec::with_capacity(homes.len());
    let mut occupied = Vec::new();
    let mut pending = Vec::new();
    for group in &groups {
        let side = edge(group.bounds.center(), reference);
        let wanted = group.bounds.moved([
            group.bounds.x + (canvas[0] - reference[0]) * side[0],
            group.bounds.y + (canvas[1] - reference[1]) * side[1],
        ]);
        let shift = [wanted.x - group.bounds.x, wanted.y - group.bounds.y];
        let Some(placed) = fit(wanted, bounds, &occupied).filter(Rect::has_area) else {
            for &index in &group.members {
                let rect = homes[index].1;
                pending.push((index, rect.moved([rect.x + shift[0], rect.y + shift[1]])));
            }
            continue;
        };
        occupied.push(placed);
        for &index in &group.members {
            let (id, rect) = &homes[index];
            result.push((id.clone(), [rect.x + placed.x - group.bounds.x, rect.y + placed.y - group.bounds.y]));
        }
    }
    // Only break a group apart when preserving it cannot fit in the free area.
    for (index, rect) in pending {
        let placed = fit(rect, bounds, &occupied).filter(Rect::has_area).unwrap_or_else(|| {
            // A physically undersized window cannot hold every full-size
            // button; keep each reachable inside the bounds anyway.
            let end = bounds.end();
            rect.moved([
                rect.x.clamp(bounds.x, (end[0] - rect.w).max(bounds.x)),
                rect.y.clamp(bounds.y, (end[1] - rect.h).max(bounds.y)),
            ])
        });
        occupied.push(placed);
        result.push((homes[index].0.clone(), placed.origin()));
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }

    fn clear(placed: &BTreeMap<usize, [f32; 2]>, sizes: &[(usize, [f32; 2])]) -> bool {
        let rects: Vec<Rect> = sizes.iter().map(|(id, size)| Rect::new(placed[id], *size)).collect();
        rects.iter().enumerate().all(|(i, a)| rects[i + 1..].iter().all(|b| !a.intersects(b)))
    }

    #[test]
    fn an_unchanged_canvas_keeps_every_home() {
        let homes = [(0, rect(330., 780., 52., 52.)), (1, rect(143., 780., 104., 52.))];
        let placed: BTreeMap<_, _> = solve(&homes, [390., 840.], [390., 840.], rect(8., 8., 374., 824.)).into_iter().collect();
        assert_eq!(placed[&0], [330., 780.]);
        assert_eq!(placed[&1], [143., 780.]);
    }

    #[test]
    fn a_narrow_phone_keeps_every_default_button_on_the_bottom_row() {
        // 360 wide: the centered pair is 9.6 from the microphone, less than the gap.
        let homes = [(0, rect(300., 640., 52., 52.)), (1, rect(128., 640., 104., 52.)), (2, rect(241.6, 640., 52., 52.))];
        let placed: BTreeMap<_, _> = solve(&homes, [360., 700.], [360., 700.], rect(8., 8., 344., 684.)).into_iter().collect();
        assert!(placed.values().all(|at| at[1] == 640.), "{placed:?}");
        for (id, x) in [(0, 300.), (2, 241.6), (1, 125.6)] {
            assert!((placed[&id][0] - x).abs() < 0.01, "The corner stays and the middle moves over: {placed:?}");
        }
    }

    #[test]
    fn a_near_pair_moves_together_above_the_keyboard() {
        // Keyboard and microphone sit 12 px apart in the bottom-right corner.
        let homes = [(0, rect(330., 780., 52., 52.)), (2, rect(266., 780., 52., 52.))];
        let placed: BTreeMap<_, _> = solve(&homes, [390., 840.], [390., 840.], rect(8., 8., 374., 500.)).into_iter().collect();
        assert_eq!(placed[&0], [330., 456.], "Pushed just above the keyboard");
        assert_eq!(placed[&2][0] - placed[&0][0], -64., "The pair keeps its spacing");
        assert_eq!(placed[&2][1], placed[&0][1]);
    }

    #[test]
    fn edge_groups_spread_with_a_wider_canvas() {
        let homes = [(0, rect(330., 780., 52., 52.)), (3, rect(165., 8., 60., 44.))];
        let placed: BTreeMap<_, _> = solve(&homes, [390., 840.], [844., 840.], rect(8., 8., 828., 824.)).into_iter().collect();
        assert_eq!(placed[&0], [784., 780.], "Right edge follows the right edge");
        assert_eq!(placed[&3], [392., 8.], "Centered stays centered");
    }

    #[test]
    fn overlapping_homes_are_separated_by_the_gap() {
        // Two buttons on different edges dragged on top of each other.
        let homes = [(0, rect(100., 100., 52., 52.)), (1, rect(120., 120., 104., 52.))];
        let placed: BTreeMap<_, _> = solve(&homes, [390., 840.], [390., 840.], rect(8., 8., 374., 824.)).into_iter().collect();
        assert!(clear(&placed, &[(0, [52., 52.]), (1, [104., 52.])]), "{placed:?}");
    }

    #[test]
    fn a_group_too_big_for_the_area_splits_but_stays_inside() {
        let homes = [(0, rect(8., 200., 52., 52.)), (1, rect(72., 200., 104., 52.)), (2, rect(188., 200., 52., 52.))];
        let bounds = rect(8., 8., 120., 130.);
        let placed: BTreeMap<_, _> = solve(&homes, [390., 840.], [390., 840.], bounds).into_iter().collect();
        let sizes = [(0, [52., 52.]), (1, [104., 52.]), (2, [52., 52.])];
        for (id, size) in sizes {
            let r = Rect::new(placed[&id], size);
            assert!(bounds.encloses(&r), "{id} {r:?} outside {bounds:?}");
        }
        assert!(clear(&placed, &sizes), "{placed:?}");
    }

    #[test]
    fn small_window_keeps_buttons_enclosed_separated_and_restores_without_drift() {
        let reference = [800., 900.];
        let homes = [
            (0, rect(8., 780., 52., 52.)),
            (1, rect(740., 780., 52., 52.)),
            (2, rect(740., 716., 52., 52.)),
        ];
        let sizes = [(0, [52., 52.]), (1, [52., 52.]), (2, [52., 52.])];
        let full_bounds = rect(8., 8., 784., 884.);
        let full: BTreeMap<_, _> = solve(&homes, reference, reference, full_bounds).into_iter().collect();
        let reduced: BTreeMap<_, _> = solve(&homes, reference, reference, rect(8., 8., 784., 584.)).into_iter().collect();
        assert_eq!(reduced[&1][0] - reduced[&2][0], full[&1][0] - full[&2][0]);
        assert_eq!(reduced[&1][1] - reduced[&2][1], full[&1][1] - full[&2][1]);
        let wide: BTreeMap<_, _> = solve(&homes, reference, [1200., 900.], rect(8., 8., 1184., 884.)).into_iter().collect();
        assert_eq!(wide[&0], full[&0]);
        assert_eq!(wide[&1][0], full[&1][0] + 400.);
        let tiny_bounds = rect(8., 8., 170., 150.);
        let tiny: BTreeMap<_, _> = solve(&homes, reference, [186., 166.], tiny_bounds).into_iter().collect();
        for (id, size) in sizes {
            let r = Rect::new(tiny[&id], size);
            assert!(tiny_bounds.encloses(&r), "small window keeps {id} in bounds: {r:?} vs {tiny_bounds:?}");
        }
        assert!(clear(&tiny, &sizes), "small window separates buttons: {tiny:?}");
        let restored: BTreeMap<_, _> = solve(&homes, reference, reference, full_bounds).into_iter().collect();
        assert_eq!(restored, full, "restoring bounds returns exact homes without accumulated movement");
    }

    #[test]
    fn fit_finds_the_nearest_clear_spot() {
        let occupied = [rect(100., 100., 52., 52.)];
        let placed = fit(rect(110., 100., 52., 52.), rect(0., 0., 400., 400.), &occupied).unwrap();
        assert_eq!(placed, rect(164., 100., 52., 52.));
        assert!(fit(rect(0., 0., 52., 52.), rect(0., 0., 40., 40.), &[]).is_none(), "Too small");
    }
}
