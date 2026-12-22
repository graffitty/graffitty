//! Ownership links keep their attachment side as panes magnify.
use glam::Vec2;

type Rect = [f32; 4];

#[derive(Default)]
pub struct Route {
    owner: String,
    resting: [Rect; 2],
    path: Vec<Vec2>,
    visual: [Rect; 2],
    sheet: Vec<Vec2>,
}

impl Route {
    pub fn sample(
        &mut self,
        owner: &str,
        resting: [Rect; 2],
        visual: [Rect; 2],
        visible: Rect,
    ) -> &[Vec2] {
        if self.path.is_empty() || self.owner != owner || self.resting != resting {
            self.owner = owner.to_owned();
            self.resting = resting;
            self.path = ownership_path(resting[0], resting[1], visible);
        } else if self.visual == visual {
            return &self.sheet;
        }
        self.visual = visual;
        let delta = |i: usize, p: Vec2| {
            if resting[i] == visual[i] {
                return Vec2::ZERO;
            }
            let [x, y, w, h] = resting[i];
            let [vx, vy, vw, vh] = visual[i];
            let uv = (p - Vec2::new(x, y)) / Vec2::new(w, h).max(Vec2::splat(0.001));
            Vec2::new(vx, vy) + uv * Vec2::new(vw, vh) - p
        };
        let a = delta(0, self.path[0]);
        let b = delta(1, *self.path.last().unwrap());
        let count = (self.path.len() - 1) * 8;
        self.sheet.clear();
        self.sheet.extend((0..=count).map(|i| {
            let segment = (i / 8).min(self.path.len() - 2);
            let p = self.path[segment].lerp(self.path[segment + 1], (i - segment * 8) as f32 / 8.);
            let t = i as f32 / count as f32;
            p + a.lerp(b, t * t * (3. - 2. * t))
        }));
        &self.sheet
    }
}

/// Connect the nearest facing sides. When panes overlap, take the detour
/// with the most visible samples, as in Godot's WorkspaceChromiumLinks.
pub fn ownership_path(a: [f32; 4], b: [f32; 4], visible: [f32; 4]) -> Vec<Vec2> {
    let origin = |r: [f32; 4]| Vec2::new(r[0], r[1]);
    let size = |r: [f32; 4]| Vec2::new(r[2], r[3]);
    let (a0, b0) = (origin(a), origin(b));
    let (a1, b1) = (a0 + size(a), b0 + size(b));
    if !(a0 - 4.).cmplt(b1).all() || !(b0 - 4.).cmplt(a1).all() {
        let ac = (a0 + a1) * 0.5;
        let bc = (b0 + b1) * 0.5;
        let perimeter = |center: Vec2, half: Vec2, toward: Vec2| {
            let direction = toward - center;
            let ratio = direction.abs() / half.max(Vec2::splat(0.001));
            center + direction / ratio.max_element().max(0.001)
        };
        return vec![
            perimeter(ac, size(a) * 0.5, bc),
            perimeter(bc, size(b) * 0.5, ac),
        ];
    }
    let mut best = Vec::new();
    let mut best_score = None;
    let view_min = origin(visible);
    let view_max = view_min + size(visible);
    for (axis, far) in [(1, false), (1, true), (0, false), (0, true)] {
        let mut start = a0 + size(a) * 0.35;
        let mut end = b0 + size(b) * 0.65;
        start[axis] = if far { a1[axis] } else { a0[axis] };
        end[axis] = if far { b1[axis] } else { b0[axis] };
        let outside = if far {
            start[axis].max(end[axis]) + 24.
        } else {
            start[axis].min(end[axis]) - 24.
        };
        let (mut c1, mut c2) = (start, end);
        c1[axis] = outside;
        c2[axis] = outside;
        let path = [start, c1, c2, end];
        let score = path
            .windows(2)
            .flat_map(|pair| (0..=8).map(move |i| pair[0].lerp(pair[1], i as f32 / 8.)))
            .filter(|p| p.cmpge(view_min).all() && p.cmplt(view_max).all())
            .count();
        if best_score.is_none_or(|old| score > old) {
            best_score = Some(score);
            best = path.to_vec();
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_zoom_keeps_ownership_route_and_attachment_side() {
        let mut route = Route::default();
        let resting = [[0., 0., 200., 100.], [220., 0., 200., 100.]];
        let view = [0., 0., 500., 300.];
        let original = route.sample("t1", resting, resting, view).to_vec();
        assert_eq!(original.len(), 9);
        let mut previous = original.clone();
        for i in (1..=40).chain((0..40).rev()) {
            let step = i as f32;
            let visual = [
                [-step, -step, 200. + step * 4., 100. + step * 2.],
                resting[1],
            ];
            let path = route.sample("t1", resting, visual, view);
            assert_eq!(path.len(), original.len());
            assert_eq!(path[0], Vec2::new(200. + step * 3., 50.));
            assert_eq!(path.last(), original.last());
            assert!(path.iter().zip(previous).all(|(p, q)| p.distance(q) < 4.));
            previous = path.to_vec();
        }
        assert_eq!(previous, original);
    }

    #[test]
    fn overlap_keeps_detour_until_resting_layout_changes() {
        let mut route = Route::default();
        let resting = [[0., 0., 200., 100.], [120., 0., 200., 100.]];
        let top = [0., -100., 400., 200.];
        let bottom = [0., 0., 400., 200.];
        let original = route.sample("t1", resting, resting, top).to_vec();
        assert_eq!(original.len(), 25);
        assert_eq!(route.sample("t1", resting, resting, bottom), original);
        assert_ne!(route.sample("t2", resting, resting, bottom), original);
        let separate = [resting[0], [220., 0., 200., 100.]];
        assert_eq!(route.sample("t2", separate, separate, bottom).len(), 9);
    }
}
