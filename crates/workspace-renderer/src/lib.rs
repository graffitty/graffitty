//! Retain pane-local resources independently of the camera and graphics API.
use std::{collections::HashMap, hash::Hash};

mod title;
pub use title::{BudgetBounds, FittedTitle, TitleTrim, fit_path_title, fit_title, pane_title_offset, shorten_title};

pub fn display_title(title: &str) -> &str {
    title
        .split_once(':')
        .filter(|(host, path)| host.contains('@') && path.starts_with(['/', '~']))
        .map_or(title, |(_, path)| path)
}

/// Placement and tint are draw parameters. Include tint in the backend key
/// only when the stored pixels are already tinted.
#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub struct LabelKey {
    text: String,
    pixels: u32,
    weight: u16,
    width: u32,
}

impl LabelKey {
    pub fn new(text: &str, pixels: f32, weight: u16, width: f32) -> Self {
        Self {
            text: text.into(),
            pixels: pixels.to_bits(),
            weight,
            width: width.to_bits(),
        }
    }
}

/// Eviction returns the retired handles so adapters can release atlas entries.
pub struct Cache<K, V> {
    entries: HashMap<K, (V, usize, u64)>,
    tick: u64,
    bytes: usize,
    limit: usize,
    capacity: usize,
}

impl<K: Eq + Hash + Clone, V> Cache<K, V> {
    pub fn new(capacity: usize, limit: usize) -> Self {
        Self {
            entries: HashMap::new(),
            tick: 0,
            bytes: 0,
            limit,
            capacity,
        }
    }
    pub fn get(&mut self, key: &K) -> Option<&V> {
        self.get_mut(key).map(|v| &*v)
    }
    pub fn get_mut(&mut self, key: &K) -> Option<&mut V> {
        let (value, _, used) = self.entries.get_mut(key)?;
        self.tick += 1;
        *used = self.tick;
        Some(value)
    }
    /// Return expired resources so the renderer can release them after painting.
    pub fn remove_if(&mut self, expired: impl Fn(&V) -> bool) -> Vec<V> {
        self.entries
            .extract_if(|_, (value, _, _)| expired(value))
            .map(|(_, (value, cost, _))| {
                self.bytes -= cost;
                value
            })
            .collect()
    }
    pub fn insert(&mut self, key: K, value: V, bytes: usize) -> Vec<V> {
        let mut retired = Vec::new();
        if let Some((old, cost, _)) = self.entries.remove(&key) {
            self.bytes -= cost;
            retired.push(old);
        }
        if self.capacity == 0 || bytes > self.limit {
            retired.push(value);
            return retired;
        }
        while self.entries.len() >= self.capacity || self.bytes > self.limit - bytes {
            let victim = self
                .entries
                .iter()
                .min_by_key(|(_, (_, _, used))| *used)
                .unwrap()
                .0
                .clone();
            let (old, cost, _) = self.entries.remove(&victim).unwrap();
            self.bytes -= cost;
            retired.push(old);
        }
        self.tick += 1;
        self.entries.insert(key, (value, bytes, self.tick));
        self.bytes += bytes;
        retired
    }
}

pub fn visible([x, y, w, h]: [f32; 4], [width, height]: [f32; 2], margin: f32) -> bool {
    x + w >= -margin && y + h >= -margin && x <= width + margin && y <= height + margin
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recency_and_memory_are_bounded() {
        let mut c = Cache::new(2, 8);
        c.insert(1, 'a', 4);
        c.insert(2, 'b', 4);
        assert_eq!(c.get(&1), Some(&'a'));
        assert_eq!(c.insert(3, 'c', 4), vec!['b']);
        assert_eq!(c.insert(3, 'd', 7), vec!['c', 'a']);
        assert_eq!(c.insert(4, 'e', 10), vec!['e']);
        assert_eq!(c.get(&3), Some(&'d'));
    }
    #[test]
    fn removing_expired_resources_reclaims_their_bytes_and_preserves_recency() {
        let mut cache = Cache::new(3, 12);
        for key in 0..3 {
            cache.insert(key, key, 4);
        }
        *cache.get_mut(&0).unwrap() = 4;
        assert_eq!(cache.remove_if(|&value| value == 1), vec![1]);
        assert!(cache.insert(3, 3, 4).is_empty());
        assert_eq!(cache.insert(5, 5, 4), vec![2]);
        assert_eq!(cache.get(&0), Some(&4));
        assert_eq!(cache.remove_if(|_| true).len(), 3);
        assert!(cache.insert(6, 6, 12).is_empty());
    }

    #[test]
    fn labels_invalidate_on_content_or_style() {
        let k = LabelKey::new("abc", 16., 600, 90.);
        for other in [
            LabelKey::new("ab", 16., 600, 90.),
            LabelKey::new("abc", 15., 600, 90.),
            LabelKey::new("abc", 16., 400, 90.),
            LabelKey::new("abc", 16., 600, 89.),
        ] {
            assert_ne!(k, other);
        }
        assert_eq!(display_title("a@b:~/folder"), "~/folder");
    }
    #[test]
    fn keeps_partial_panes_and_edge_bleed() {
        assert!(visible([-11., 0., 10., 20.], [100.; 2], 2.));
        assert!(!visible([103., 0., 10., 20.], [100.; 2], 2.));
    }
}

#[derive(Default)]
pub struct Motion {
    last: Option<[f32; 3]>,
    changed: Option<std::time::Instant>,
}
impl Motion {
    pub fn observe(&mut self, view: [f32; 3]) {
        if self.last.replace(view).is_some_and(|p| p != view) {
            self.changed = Some(std::time::Instant::now());
        }
    }
    pub fn active(&self) -> bool {
        self.changed
            .is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(120))
    }
}

/// Camera in window points, with the workspace origin below the tab bar.
/// During transitions the caller retains off-screen layers for the compositor.
#[derive(Clone, Copy, Debug)]
pub struct Camera {
    pub offset: [f32; 2],
    pub area: [f32; 2],
    pub scale: f32,
    pub top: f32,
    pub viewport: Option<[f32; 2]>,
    pub radius: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct Projection {
    pub offset: [f32; 2],
    pub sheet_origin: [f32; 2],
    pub scale: f32,
}

impl Camera {
    /// Scale a pane about its animated position before testing viewport coverage.
    pub fn project(&self, rect: [f32; 4], position: [f32; 2], factor: f32) -> Option<Projection> {
        let scale = self.scale * factor;
        let offset: [f32; 2] = std::array::from_fn(|i| {
            self.offset[i]
                + (position[i] - self.area[i] - (rect[i] - self.area[i]) * factor) * self.scale
        });
        if let Some(view) = self.viewport {
            let projected = [
                offset[0] + (rect[0] - self.area[0]) * scale,
                offset[1] + (rect[1] - self.area[1]) * scale,
                rect[2] * scale,
                rect[3] * scale,
            ];
            if !visible(projected, view, 16. + self.radius * scale) {
                return None;
            }
        }
        Some(Projection {
            offset,
            scale,
            sheet_origin: [
                offset[0] - self.area[0] * scale,
                self.top + offset[1] - self.area[1] * scale,
            ],
        })
    }
}

/// Map the workspace raster into the cached ink texture. Coincident grids
/// need a single bilinear lookup even when the camera has moved.
pub fn ink_grid(
    origin: [f32; 2],
    raster: [f32; 2],
    source_density: f32,
    offset: [f32; 2],
) -> Option<[f32; 4]> {
    let phase: [f32; 2] = std::array::from_fn(|i| origin[i] * source_density + offset[i]);
    let aligned = (0..2).all(|i| {
        (raster[i] - source_density).abs() < 1e-5 && (phase[i] - phase[i].round()).abs() < 1e-4
    });
    (!aligned).then(|| [phase[0], phase[1], source_density / raster[0], source_density / raster[1]])
}

/// The root can sample terminal ink directly if its pixel centers coincide
/// with the world grid. A fractional translation still needs the second filter.
pub fn coincident_grids(world: [f32; 2], backing: f32, origin: [f32; 2], target: [f32; 2]) -> bool {
    backing > 0.
        && world == [backing; 2]
        && origin == [0.; 2]
        && target.into_iter().all(|v| {
            let p = v * backing;
            (p - p.round()).abs() <= 0.0001
        })
}

#[cfg(test)]
mod projection_tests {
    use super::*;
    #[test]
    fn ink_grid_tracks_phase_and_independent_axis_density() {
        assert_eq!(ink_grid([-10., 8.], [2.; 2], 2., [1., 0.]), None);
        assert_eq!(ink_grid([-10., 8.], [2.; 2], 2., [1.25, 0.]), Some([-18.75, 16., 1., 1.]));
        assert_eq!(ink_grid([0.; 2], [1., 4.], 2., [0.; 2]), Some([0., 0., 2., 0.5]));
    }

    #[test]
    fn raised_pane_and_transition_keep_their_visual_origin() {
        let mut camera = Camera {
            offset: [10., 20.],
            area: [40., 30.],
            scale: 0.5,
            top: 42.,
            viewport: Some([640., 480.]),
            radius: 6.,
        };
        let rect = [100., 200., 300., 160.];
        let p = camera.project(rect, [80., 90.], 1.5).unwrap();
        assert_eq!(p.scale, 0.75);
        assert_eq!(
            [
                p.sheet_origin[0] + rect[0] * p.scale,
                p.sheet_origin[1] + rect[1] * p.scale
            ],
            [30., 92.]
        );
        assert!(camera.project(rect, [1600., 0.], 1.).is_none());
        camera.viewport = None;
        assert!(camera.project(rect, [1600., 0.], 1.).is_some());
    }
    #[test]
    fn fractional_pixel_phases_keep_both_filters() {
        assert!(coincident_grids([2.; 2], 2., [0.; 2], [10.5, -4.]));
        assert!(!coincident_grids([2.; 2], 2., [0.; 2], [10.25, 0.]));
        assert!(!coincident_grids([1., 2.], 2., [0.; 2], [0.; 2]));
        assert!(!coincident_grids([2.; 2], 2., [0., 1.], [0.; 2]));
    }
}
