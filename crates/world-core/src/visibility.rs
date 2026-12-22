//! Conservative landscape visibility and distance-based residency.
use serde::Deserialize;
use std::ops::Range;

type Point = [f32; 3];
const STRIDE: usize = super::landscape::VERTEX_BYTES as usize;
const INDICES: usize = 512 * 3;

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bounds {
    pub min: Point,
    pub max: Point,
}

impl Bounds {
    fn ordered(self) -> bool {
        (0..3).all(|i| self.min[i].is_finite() && self.max[i].is_finite() && self.min[i] < self.max[i])
    }

    fn contains(self, p: Point) -> bool {
        (0..3).all(|i| p[i] >= self.min[i] && p[i] <= self.max[i])
    }

    fn nearest(self, p: Point) -> Point {
        std::array::from_fn(|i| p[i].clamp(self.min[i], self.max[i]))
    }

    fn grown(self, by: f32) -> Self {
        Self {
            min: std::array::from_fn(|i| self.min[i] - by),
            max: std::array::from_fn(|i| self.max[i] + by),
        }
    }

    fn corner(self, bits: usize) -> Point {
        std::array::from_fn(|i| {
            if bits & (1 << i) == 0 {
                self.min[i]
            } else {
                self.max[i]
            }
        })
    }

    // Every ray must cross the interior before reaching its corner. The
    // shadow of a convex solid seen from one point is itself convex.
    fn hides(self, eye: Point, target: Bounds) -> bool {
        if (0..3).all(|i| eye[i] >= self.min[i] && eye[i] <= self.max[i]) {
            return false;
        }
        (0..8).all(|bits| {
            let p = target.corner(bits);
            let (mut near, mut far) = (0f64, 1f64);
            for i in 0..3 {
                let d = p[i] as f64 - eye[i] as f64;
                let a = self.min[i] as f64 - eye[i] as f64;
                let b = self.max[i] as f64 - eye[i] as f64;
                if d == 0. {
                    if a >= 0. || b <= 0. {
                        return false;
                    }
                } else {
                    near = near.max((a / d).min(b / d));
                    far = far.min((a / d).max(b / d));
                }
            }
            near + 1e-6 < far
        })
    }
}

#[derive(Default)]
pub struct Clusters(Vec<Bounds>);

impl Clusters {
    /// The GFT1 reader has already checked each index and vertex.
    pub fn build(vertices: &[u8], indices: &[u8]) -> Self {
        Self(
            indices
                .chunks(INDICES * 4)
                .map(|chunk| {
                    let mut b = Bounds {
                        min: [f32::INFINITY; 3],
                        max: [f32::NEG_INFINITY; 3],
                    };
                    for idx in chunk.chunks_exact(4) {
                        let start = u32::from_le_bytes(idx.try_into().unwrap()) as usize * STRIDE;
                        let Some(pos) = vertices.get(start..start + 12) else {
                            return Bounds {
                                min: [f32::MIN; 3],
                                max: [f32::MAX; 3],
                            };
                        };
                        for (i, c) in pos.chunks_exact(4).enumerate() {
                            let v = f32::from_le_bytes(c.try_into().unwrap());
                            b.min[i] = b.min[i].min(v);
                            b.max[i] = b.max[i].max(v);
                        }
                    }
                    b
                })
                .collect(),
        )
    }

    pub fn ranges(&self, n: u32, view: &View, mut draw: impl FnMut(Range<u32>)) {
        if self.0.is_empty() {
            draw(0..n);
            return;
        }
        let mut start = None;
        for (i, b) in self.0.iter().enumerate() {
            let index = (i * INDICES) as u32;
            if view.visible(*b) {
                start.get_or_insert(index);
            } else if let Some(first) = start.take() {
                draw(first..index);
            }
        }
        if let Some(first) = start {
            draw(first..n);
        }
    }
}

pub struct View<'a> {
    planes: [[f32; 4]; 6],
    eye: Option<Point>,
    policy: &'a Terrain,
}

impl<'a> View<'a> {
    /// Column-major wgpu clip volume, -w <= x,y <= w and 0 <= z <= w.
    pub fn new(m: [f32; 16], eye: Option<Point>, policy: &'a Terrain) -> Self {
        let planes = std::array::from_fn(|j| {
            std::array::from_fn(|i| {
                let x = m[i * 4 + j / 2];
                if j == 4 {
                    x
                } else if j % 2 == 0 {
                    m[i * 4 + 3] + x
                } else {
                    m[i * 4 + 3] - x
                }
            })
        });
        Self {
            planes,
            eye,
            policy,
        }
    }
    fn visible(&self, b: Bounds) -> bool {
        if self.policy.culling
            && self.planes.iter().any(|p| {
                let mut d = p[3];
                let mut scale = p[3].abs() + 1.;
                for i in 0..3 {
                    let t = p[i] * if p[i] < 0. { b.min[i] } else { b.max[i] };
                    d += t;
                    scale += t.abs();
                }
                d < -1e-5 * scale
            })
        {
            return false;
        }
        if let Some(eye) = self.eye {
            if let Some(limit) = self.policy.max_distance {
                let nearest = std::array::from_fn(|i| eye[i].clamp(b.min[i], b.max[i]));
                if distance(eye, nearest) > limit {
                    return false;
                }
            }
            if self.policy.occluders.iter().any(|o| o.hides(eye, b)) {
                return false;
            }
        }
        true
    }
}

fn distance(a: Point, b: Point) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Level {
    pub mesh: String,
    pub distance: f32,
}
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Zone {
    pub center: Point,
    pub lod: Vec<Level>,
    /// Optional box around every level's geometry. With it, selection skips
    /// the zone while the view that draws it could not show any of it.
    #[serde(default)]
    pub bounds: Option<Bounds>,
}

/// Angular slack (about 8.5 degrees) a bounded zone needs inside the view
/// before it starts loading, so it is resident before it is drawn.
const ENTER_SLACK: f32 = 0.15;
/// The wider slack (about 17 degrees) a resident zone keeps, so a camera
/// resting at its edge does not unload and reload it.
const KEEP_SLACK: f32 = 0.3;
#[derive(Clone, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Terrain {
    pub culling: bool,
    pub max_distance: Option<f32>,
    pub texture_size: Option<u32>,
    pub mobile_texture_size: Option<u32>,
    /// Allow the renderer to use hardware-supported texture blocks.
    pub texture_compression: bool,
    pub occluders: Vec<Bounds>,
    pub zones: Vec<Zone>,
}
impl Default for Terrain {
    fn default() -> Self {
        Self {
            culling: true,
            max_distance: None,
            texture_size: None,
            mobile_texture_size: None,
            texture_compression: true,
            occluders: vec![],
            zones: vec![],
        }
    }
}
impl Terrain {
    pub fn validate(&self, base: &str) -> Result<(), &'static str> {
        if self.max_distance.is_some_and(|x| !x.is_finite() || x <= 0.)
            || [self.texture_size, self.mobile_texture_size]
                .into_iter()
                .flatten()
                .any(|n| !(1..=8192).contains(&n))
        {
            return Err("invalid terrain distance or texture size");
        }
        if self.occluders.len() > 32 || self.occluders.iter().any(|b| !b.ordered()) {
            return Err("invalid terrain occluders");
        }
        if self.zones.len() > 64 {
            return Err("too many terrain zones");
        }
        let mut seen = std::collections::BTreeSet::new();
        for zone in &self.zones {
            if !zone.center.iter().all(|x| x.is_finite()) || !(1..=8).contains(&zone.lod.len()) {
                return Err("invalid terrain zone");
            }
            if zone.bounds.is_some_and(|b| !b.ordered()) {
                return Err("invalid terrain zone bounds");
            }
            let mut last = 0.;
            for l in &zone.lod {
                if !l.distance.is_finite() || l.distance <= last {
                    return Err("terrain distances must increase");
                }
                let name = l.mesh.to_ascii_lowercase();
                if !name
                    .strip_suffix(".mesh")
                    .is_some_and(|s| super::valid_id(s) && !s.starts_with('.') && !s.contains(".."))
                    || name == base.to_ascii_lowercase()
                    || !seen.insert(name)
                {
                    return Err("invalid or duplicate terrain mesh");
                }
                last = l.distance;
            }
        }
        Ok(())
    }

    /// Keep the current level within a narrow band around each boundary.
    pub fn select(&self, eye: Point, previous: &[String]) -> Vec<String> {
        self.zones
            .iter()
            .filter_map(|z| Self::level(z, eye, previous).map(|(mesh, _)| mesh.clone()))
            .collect()
    }

    /// [`select`](Self::select), without bounded zones `view` cannot draw.
    /// `view` must be the view that draws the selection: a fixed view, or
    /// one the caller selects again after every change. A zone without
    /// `bounds`, or with the eye inside them, is selected as before.
    pub fn select_visible(&self, eye: Point, previous: &[String], view: &View) -> Vec<String> {
        self.zones
            .iter()
            .filter_map(|z| {
                let (mesh, resident) = Self::level(z, eye, previous)?;
                let Some(b) = z.bounds else { return Some(mesh) };
                if b.contains(eye) {
                    return Some(mesh);
                }
                let slack = if resident { KEEP_SLACK } else { ENTER_SLACK };
                let margin = slack * (distance(eye, b.nearest(eye)) + distance(b.min, b.max));
                view.visible(b.grown(margin)).then_some(mesh)
            })
            .cloned()
            .collect()
    }

    // Borrow until the visibility test passes. Hidden zones need no string allocation.
    fn level<'a>(z: &'a Zone, eye: Point, previous: &[String]) -> Option<(&'a String, bool)> {
        let d = distance(eye, z.center);
        let old = z
            .lod
            .iter()
            .position(|l| previous.contains(&l.mesh))
            .unwrap_or(z.lod.len());
        z.lod
            .iter()
            .enumerate()
            .find(|(i, l)| {
                d <= l.distance
                    * if *i < old && !previous.is_empty() {
                        0.97
                    } else if *i == old {
                        1.03
                    } else {
                        1.
                    }
            })
            .map(|(_, l)| (&l.mesh, old < z.lod.len()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const ID: [f32; 16] = [
        1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.,
    ];
    fn cube(x: f32, z: f32) -> Bounds {
        Bounds {
            min: [x, -0.1, z],
            max: [x + 0.2, 0.1, z + 0.2],
        }
    }
    #[test]
    fn clip_preserves_straddlers_and_merges_neighbors() {
        let t = Terrain::default();
        let view = View::new(ID, None, &t);
        let c = Clusters(vec![
            cube(0., -1.),
            cube(0., -0.1),
            cube(0.9, 0.5),
            cube(0., 1.1),
            cube(-1., 0.),
        ]);
        let k = INDICES as u32;
        let mut r = vec![];
        c.ranges(k * 4 + 3, &view, |v| r.push(v));
        assert_eq!(r, [k..k * 3, k * 4..k * 4 + 3]);
    }
    #[test]
    fn wall_must_hide_every_corner() {
        let mut t = Terrain {
            culling: false,
            ..Default::default()
        };
        t.occluders.push(Bounds {
            min: [-1., -1., 1.],
            max: [1., 1., 2.],
        });
        let view = View::new(ID, Some([0.; 3]), &t);
        assert!(!view.visible(cube(0., 3.)));
        assert!(view.visible(cube(3., 3.)));
        assert!(view.visible(cube(0., 0.)));
        assert!(View::new(ID, Some([0., 0., 1.5]), &t).visible(cube(0., 3.)));
    }
    #[test]
    fn distance_uses_nearest_point() {
        let t = Terrain {
            culling: false,
            max_distance: Some(5.),
            ..Default::default()
        };
        let v = View::new(ID, Some([0.; 3]), &t);
        assert!(v.visible(cube(0., 5.)));
        assert!(!v.visible(cube(0., 5.1)));
    }
    #[test]
    fn zones_change_detail_without_chatter_and_reject_paths() {
        let mut t = Terrain::default();
        t.zones.push(Zone {
            center: [0.; 3],
            lod: vec![
                Level {
                    mesh: "a.mesh".into(),
                    distance: 10.,
                },
                Level {
                    mesh: "b.mesh".into(),
                    distance: 20.,
                },
            ],
            bounds: None,
        });
        assert!(t.validate("base.mesh").is_ok());
        let a = t.select([9., 0., 0.], &[]);
        assert_eq!(a, ["a.mesh"]);
        assert_eq!(t.select([10.2, 0., 0.], &a), a);
        let b = t.select([11., 0., 0.], &a);
        assert_eq!(b, ["b.mesh"]);
        assert!(t.select([21., 0., 0.], &b).is_empty());
        t.zones[0].lod[0].mesh = "../a.mesh".into();
        assert!(t.validate("base.mesh").is_err());
    }

    /// The identity clip volume shifted by `-x`: it shows `-1-x..=1-x` on x.
    fn looking(x: f32) -> [f32; 16] {
        let mut m = ID;
        m[12] = -x;
        m
    }

    fn bounded(min_x: f32, bounds: bool) -> Terrain {
        let mut t = Terrain::default();
        t.zones.push(Zone {
            center: [min_x + 0.5, 0., 0.5],
            lod: vec![Level {
                mesh: "z.mesh".into(),
                distance: 100.,
            }],
            bounds: bounds.then_some(Bounds {
                min: [min_x, -0.5, 0.2],
                max: [min_x + 1., 0.5, 0.8],
            }),
        });
        t
    }

    const EYE: Point = [0., 0., -10.];

    #[test]
    fn bounded_zones_outside_the_view_wait_and_load_once_seen() {
        let t = bounded(3., true);
        assert!(t.validate("base.mesh").is_ok());
        // Outside the view: not loaded yet; distance alone still selects it.
        let away = View::new(looking(0.), Some(EYE), &t);
        assert!(t.select_visible(EYE, &[], &away).is_empty());
        assert_eq!(t.select(EYE, &[]), ["z.mesh"]);
        // Re-entering: the next selection for a view that shows it loads it.
        let toward = View::new(looking(3.5), Some(EYE), &t);
        let shown = t.select_visible(EYE, &[], &toward);
        assert_eq!(shown, ["z.mesh"]);
        // Far beyond the keep slack, a resident zone is released.
        let t = bounded(10., true);
        let away = View::new(looking(0.), Some(EYE), &t);
        assert!(t.select_visible(EYE, &shown, &away).is_empty());
        // The eye inside the bounds always keeps the zone.
        let t = bounded(3., true);
        let inside = [3.5, 0., 0.5];
        assert_eq!(t.select_visible(inside, &[], &View::new(looking(-50.), Some(inside), &t)), ["z.mesh"]);
    }

    #[test]
    fn a_bounded_zone_at_the_view_edge_does_not_reload() {
        let t = bounded(3., true);
        let edge = View::new(looking(0.), Some(EYE), &t);
        // Inside the keep slack but outside the enter slack: a resident zone
        // stays, a new one waits, so a resting camera never flips it.
        assert_eq!(t.select_visible(EYE, &["z.mesh".into()], &edge), ["z.mesh"]);
        assert!(t.select_visible(EYE, &[], &edge).is_empty());
    }

    #[test]
    fn unbounded_zones_and_distance_policy_keep_their_behavior() {
        // Default: no bounds selects exactly as before, even out of view.
        let t = bounded(3., false);
        let away = View::new(looking(0.), Some(EYE), &t);
        assert_eq!(t.select_visible(EYE, &[], &away), t.select(EYE, &[]));
        // With culling off, only the draw distance can skip a bounded zone.
        let mut t = bounded(30., true);
        t.culling = false;
        t.max_distance = Some(20.);
        let view = View::new(ID, Some(EYE), &t);
        assert!(t.select_visible(EYE, &[], &view).is_empty());
        t.max_distance = None;
        let view = View::new(ID, Some(EYE), &t);
        assert_eq!(t.select_visible(EYE, &[], &view), ["z.mesh"]);
    }

    #[test]
    fn zone_bounds_must_be_finite_and_ordered() {
        for (min, max) in [
            ([0., 0., 0.], [1., 1., 1.]),
            ([1., 0., 0.], [0., 1., 1.]),
            ([0., 0., 0.], [0., 1., 1.]),
            ([f32::NAN, 0., 0.], [1., 1., 1.]),
            ([0., 0., 0.], [f32::INFINITY, 1., 1.]),
        ] {
            let mut t = bounded(0., true);
            t.zones[0].bounds = Some(Bounds { min, max });
            assert_eq!(t.validate("base.mesh").is_ok(), min == [0.; 3] && max == [1.; 3], "{min:?} {max:?}");
        }
    }
}
