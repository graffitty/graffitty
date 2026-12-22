//! Compact bundle ribbons through the GPU ribbon pass, in painter order with
//! the CPU wires around them (`paint_routes`).
//!
//! - Retained: one mesh per ribbon, reused while its sheet route, members,
//!   and sheet unit and width stay the same ([`MeshCache`]). Those are fixed
//!   when the diagram is built ([`SheetRibbon`]), so a captured tab zoomed
//!   by a transition (`TransitionSnapshot::zoomed`) reuses its meshes. Only
//!   elliptic dots depend on the zoom, per doubling ([`tolerance`]).
//! - Opacity zero: an invisible ribbon is skipped, as its CPU paths would
//!   paint nothing visible.
//! - Ordered: consecutive ribbons share one layer. A CPU wire that overlaps
//!   a waiting ribbon paints after that ribbon's layer; one that cannot
//!   touch it paints the same pixels in either order, so it does not split
//!   the layer. At most [`MAX_LAYERS`] layers per canvas.
//! - Opacity: each ribbon's dimming and the element opacity multiply its
//!   triangles, as they multiply each GPUI path; the layer composites at 1.
//! - CPU fallback (`paint_wire`): other renderers, a declined pass (retried
//!   after [`RETRY`]), layers past the cap, and meshes past the limits.
//! - Released: meshes and the pass's buffers after 2 s unused.

// Explicit: a glob would bring gpui's `test` macro over the built-in one.
use super::{MeasuredPath, Pattern, Pos, Rgba, Vec2, Wire, WirePaint, geo, paint_wire, ribbon_disc};
use crate::graph::ribbon_mesh::{RibbonMesh, RibbonShape};
use gpui::{Bounds, Pixels, Window};
use lyon::tessellation::FillOptions;
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    hash::{Hash, Hasher},
    rc::Rc,
    time::{Duration, Instant},
};

/// Only the wgpu renderer has the pass; others paint every ribbon on the CPU.
const GPU: bool = cfg!(wgpu_renderer);
/// Ribbon layers per canvas; later ribbons paint on the CPU.
const MAX_LAYERS: usize = 4;
/// A ribbon with more vertices paints on the CPU (12 MB of vertices).
const MESH_VERTICES: usize = 1 << 18;
/// All cached meshes' vertices (48 MB); the least recently used go first.
const CACHE_VERTICES: usize = 1 << 20;
/// Meshes unused this long are released.
const IDLE: Duration = Duration::from_secs(2);
/// After the pass declines, ribbons paint on the CPU this long before the
/// pass is tried again.
const RETRY: Duration = Duration::from_secs(1);
/// Below this element opacity a ribbon paints nothing visible.
const VISIBLE: f32 = 1e-6;

/// A compact bundle ribbon in sheet units, fixed when the diagram is built:
/// a transition that zooms the captured screen points leaves it alone.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct SheetRibbon {
    /// The route that the wire's screen points project.
    pub points: Rc<[Vec2]>,
    /// `WirePaint::Bundle::unit` and `Wire::width` divided by the zoom.
    pub unit: f32,
    pub width: f32,
    /// Dots are round on screen (`ribbon_disc`), so GPUI quads.
    pub discs: bool,
}

impl SheetRibbon {
    /// The ribbon of `styles` drawn `unit` and `width` screen points wide
    /// along `screen`, which projects `points` at `scale`.
    pub(super) fn new(points: Rc<[Vec2]>, screen: &[Pos], styles: &[(Rgba, Pattern)], unit: f32, width: f32, scale: f32) -> Option<Self> {
        let shape = RibbonShape::at_scale(unit, width, scale)?;
        // As `paint_ribbon` decides, from the screen radii.
        let discs = styles.iter().any(|&(_, pattern)| pattern == Pattern::Dotted) && {
            let total = MeasuredPath::new(screen).total();
            ribbon_disc(geo::RibbonScale::new(total, styles.len(), unit).dot_radii(width)).is_some()
        };
        Some(Self { points, unit: shape.unit, width: shape.width, discs })
    }
}

/// lyon's 0.1 px flattening at `zoom`, for elliptic dots, rounded up to the
/// next power of two of the zoom: at most 0.1 px on screen, at most twice as
/// fine as the CPU ribbon, and the same over each doubling of the zoom.
/// Strokes are polylines with miter joins, so they do not flatten at all.
fn tolerance(zoom: f32, elliptic: bool) -> f32 {
    if elliptic { FillOptions::DEFAULT_TOLERANCE / zoom.log2().ceil().exp2() } else { FillOptions::DEFAULT_TOLERANCE }
}

thread_local! {
    static MESHES: RefCell<MeshCache> = RefCell::new(MeshCache::default());
    static RETRY_AT: Cell<Option<Instant>> = const { Cell::new(None) };
}

type Styles = Vec<([f32; 4], Pattern)>;

struct Entry {
    sheet: Rc<[Vec2]>,
    styles: Styles,
    shape: RibbonShape,
    /// `None`: past [`MESH_VERTICES`], kept so it is not tessellated again.
    mesh: Option<Rc<RibbonMesh>>,
    vertices: usize,
    used: Instant,
}

impl Entry {
    fn matches(&self, sheet: &Rc<[Vec2]>, styles: &[([f32; 4], Pattern)], shape: RibbonShape) -> bool {
        self.shape == shape && self.styles == styles && (Rc::ptr_eq(&self.sheet, sheet) || *self.sheet == **sheet)
    }
}

/// Retained ribbon meshes, keyed by what they are built from.
#[derive(Default)]
struct MeshCache {
    entries: HashMap<u64, Vec<Entry>>,
    vertices: usize,
    swept: Option<Instant>,
}

fn key(sheet: &[Vec2], styles: &[([f32; 4], Pattern)], shape: RibbonShape) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    sheet.len().hash(&mut h);
    for p in sheet.first().into_iter().chain(sheet.last()) {
        p.to_array().map(f32::to_bits).hash(&mut h);
    }
    for (color, pattern) in styles {
        color.map(f32::to_bits).hash(&mut h);
        (*pattern as u8).hash(&mut h);
    }
    [shape.unit, shape.width, shape.tolerance].map(f32::to_bits).hash(&mut h);
    shape.discs.hash(&mut h);
    h.finish()
}

impl MeshCache {
    /// The mesh for these inputs, tessellated on first use. `None` when it
    /// is past [`MESH_VERTICES`] or the cache cannot hold it.
    fn get(&mut self, sheet: &Rc<[Vec2]>, styles: &[([f32; 4], Pattern)], shape: RibbonShape, now: Instant) -> Option<Rc<RibbonMesh>> {
        self.release_idle(now);
        let key = key(sheet, styles, shape);
        if let Some(entry) = self.entries.get_mut(&key).and_then(|b| b.iter_mut().find(|e| e.matches(sheet, styles, shape))) {
            entry.used = now;
            // Share the caller's route so the next frame compares pointers.
            entry.sheet = sheet.clone();
            return entry.mesh.clone();
        }
        super::bench_count(super::BenchCount::RibbonMesh);
        let mesh = RibbonMesh::new(sheet, styles, shape);
        let n = mesh.vertices().len();
        let mesh = (n <= MESH_VERTICES).then(|| Rc::new(mesh));
        let vertices = if mesh.is_some() { n } else { 0 };
        if !self.make_room(vertices, now) {
            return None;
        }
        self.vertices += vertices;
        let entry = Entry { sheet: sheet.clone(), styles: styles.to_vec(), shape, mesh: mesh.clone(), vertices, used: now };
        self.entries.entry(key).or_default().push(entry);
        mesh
    }

    /// Evicts the least recently used meshes, but none used at `now` (this
    /// canvas's frame), in one pass, until `vertices` more fit. False, and
    /// nothing evicted, when even that is not enough.
    fn make_room(&mut self, vertices: usize, now: Instant) -> bool {
        let Some(mut need) = (self.vertices + vertices).checked_sub(CACHE_VERTICES).filter(|&n| n > 0) else {
            return true;
        };
        let mut ages: Vec<(Instant, usize)> =
            self.entries.values().flatten().filter(|e| e.used < now).map(|e| (e.used, e.vertices)).collect();
        ages.sort_unstable_by_key(|&(used, _)| used);
        let mut cutoff = None;
        for (used, n) in ages {
            if need == 0 {
                break;
            }
            cutoff = Some(used);
            need = need.saturating_sub(n);
        }
        let (0, Some(cutoff)) = (need, cutoff) else { return false };
        let mut released = 0;
        self.entries.retain(|_, bucket| {
            bucket.retain(|e| {
                let keep = e.used > cutoff;
                if !keep {
                    released += e.vertices;
                }
                keep
            });
            !bucket.is_empty()
        });
        self.vertices -= released;
        true
    }

    /// Drops meshes unused for [`IDLE`], checking at most once per second.
    fn release_idle(&mut self, now: Instant) {
        if self.swept.is_some_and(|t| now.saturating_duration_since(t) < Duration::from_secs(1)) {
            return;
        }
        self.swept = Some(now);
        let mut released = 0;
        self.entries.retain(|_, bucket| {
            bucket.retain(|e| {
                let keep = now.saturating_duration_since(e.used) < IDLE;
                if !keep {
                    released += e.vertices;
                }
                keep
            });
            !bucket.is_empty()
        });
        self.vertices -= released;
    }
}

/// A screen rectangle `[min x, min y, max x, max y]` around `points`,
/// grown by `margin`.
fn reach(points: &[Pos], margin: f32) -> [f32; 4] {
    let mut r = [f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY];
    for p in points {
        r = [r[0].min(p.x), r[1].min(p.y), r[2].max(p.x), r[3].max(p.y)];
    }
    [r[0] - margin, r[1] - margin, r[2] + margin, r[3] + margin]
}

fn overlap(a: [f32; 4], b: [f32; 4]) -> bool {
    a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3]
}

/// Everything a CPU wire paints: its line or dots, underlay, joins and
/// arrow head lie within this of its points.
fn cpu_reach(wire: &Wire) -> [f32; 4] {
    let line = wire.width.max(4. * wire.unit);
    reach(&wire.points, 4. * line + 16. * wire.arrow.unwrap_or(0.) + 2.)
}

/// The ribbons waiting for one layer, for one `paint_routes` call.
pub(super) struct RibbonLayers<'a> {
    cover: &'a super::Cover,
    connected: f32,
    /// The element opacity the CPU ribbon's paths would be multiplied by.
    opacity: f32,
    now: Instant,
    enabled: bool,
    layers: usize,
    pending: Vec<(&'a Wire, f32, Rc<RibbonMesh>)>,
    /// Where the waiting ribbons can paint.
    reach: Option<[f32; 4]>,
}

impl<'a> RibbonLayers<'a> {
    pub(super) fn new(window: &Window, connected: f32, cover: &'a super::Cover) -> Self {
        let now = Instant::now();
        #[cfg(wgpu_renderer)]
        crate::graph::ribbon_pass::release_idle(now);
        MESHES.with_borrow_mut(|cache| cache.release_idle(now));
        let enabled = GPU && RETRY_AT.get().is_none_or(|at| now >= at);
        Self::with(window.element_opacity(), connected, now, enabled, cover)
    }

    fn with(opacity: f32, connected: f32, now: Instant, enabled: bool, cover: &'a super::Cover) -> Self {
        Self { cover, connected, opacity, now, enabled, layers: 0, pending: Vec::new(), reach: None }
    }

    /// Takes a compact bundle ribbon for the next layer at `dim` (offscreen
    /// dimming); false when it paints on the CPU instead.
    pub(super) fn take(&mut self, wire: &'a Wire, dim: f32, zoom: f32) -> bool {
        if !self.enabled || self.layers >= MAX_LAYERS {
            return false;
        }
        let WirePaint::Bundle { styles, sheet: Some(sheet), .. } = &wire.paint else { return false };
        // `paint_wire` paints nothing for these.
        if wire.points.len() < 2 || dim <= 0. || self.connected <= 0. || !(zoom.is_finite() && zoom > 0.) {
            return false;
        }
        // Nothing visible to paint: taken, and dropped.
        if self.opacity < VISIBLE {
            return true;
        }
        let elliptic = !sheet.discs && styles.iter().any(|&(_, pattern)| pattern == Pattern::Dotted);
        let shape = RibbonShape { unit: sheet.unit, width: sheet.width, tolerance: tolerance(zoom, elliptic), discs: sheet.discs };
        let styles: Styles = styles.iter().map(|&(c, pattern)| ([c.r, c.g, c.b, c.a], pattern)).collect();
        let Some(mesh) = MESHES.with_borrow_mut(|cache| cache.get(&sheet.points, &styles, shape, self.now)) else {
            return false;
        };
        let r = reach(&wire.points, 2. * wire.width + 2.);
        self.reach = Some(match self.reach {
            Some(a) => [a[0].min(r[0]), a[1].min(r[1]), a[2].max(r[2]), a[3].max(r[3])],
            None => r,
        });
        self.pending.push((wire, dim, mesh));
        true
    }

    /// Paints the waiting ribbons first when `wire`, about to paint on the
    /// CPU, could touch them.
    pub(super) fn before_cpu(&mut self, window: &mut Window, wire: &Wire, bounds: Bounds<Pixels>, origin: [f32; 2], zoom: f32) {
        if wire.paint != WirePaint::Hidden && self.reach.is_some_and(|r| overlap(r, cpu_reach(wire))) {
            self.flush(window, bounds, origin, zoom);
        }
    }

    /// Paints the waiting ribbons as one layer, or on the CPU if the pass
    /// declines.
    pub(super) fn flush(&mut self, window: &mut Window, bounds: Bounds<Pixels>, origin: [f32; 2], zoom: f32) {
        self.reach = None;
        if self.pending.is_empty() {
            return;
        }
        let pending = std::mem::take(&mut self.pending);
        // Pending ribbons are visible (`take`), so `1 / opacity` is finite.
        if self.gpu(window, bounds, &pending, origin, zoom) {
            self.layers += 1;
            return;
        }
        RETRY_AT.set(Some(self.now + RETRY));
        self.enabled = false;
        for (wire, dim, _) in pending {
            paint_wire(window, bounds.origin, wire, dim, self.connected, self.cover);
        }
    }

    #[cfg(wgpu_renderer)]
    fn gpu(&self, window: &mut Window, bounds: Bounds<Pixels>, pending: &[(&Wire, f32, Rc<RibbonMesh>)], origin: [f32; 2], zoom: f32) -> bool {
        use crate::graph::ribbon_pass::{RibbonDraw, paint};
        let draws: Vec<RibbonDraw> = pending
            .iter()
            .map(|(_, dim, mesh)| RibbonDraw { mesh: mesh.clone(), opacity: dim * self.opacity, connected: self.connected })
            .collect();
        // The triangles carry the element opacity; composite the layer at 1.
        window.with_element_opacity(Some(1. / self.opacity), |window| paint(window, bounds, &draws, origin, zoom, self.cover))
    }

    #[cfg(not(wgpu_renderer))]
    fn gpu(&self, _: &mut Window, _: Bounds<Pixels>, _: &[(&Wire, f32, Rc<RibbonMesh>)], _: [f32; 2], _: f32) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::super::TransitionSnapshot;
    use super::*;
    use gpui::{point, rgb};

    const BLUE: [f32; 4] = [0.56, 0.79, 1., 1.];

    fn wire(points: Vec<Pos>, width: f32, unit: f32, arrow: Option<f32>, paint: WirePaint) -> Wire {
        Wire {
            key: "a".into(),
            revision: None,
            points,
            color: rgb(0x80bdff),
            source: rgb(0x80bdff),
            pattern: Pattern::Solid,
            width,
            unit,
            arrow,
            hops: vec![0],
            bundle: None,
            paint,
            dim_offscreen: false,
            reveal_span: [0., 1.],
        }
    }

    /// A dashed and dotted bundle at zoom 0.36 (the 17-pane grid), as
    /// `build_diagram` makes it: 4 points wide, or 5 hovered.
    fn bundle(hover: bool) -> Wire {
        let zoom = 0.36;
        let points: Rc<[Vec2]> = Rc::from([Vec2::ZERO, Vec2::new(400., 0.), Vec2::new(400., 120.)].as_slice());
        let screen: Vec<Pos> = points.iter().map(|p| point(p.x * zoom, p.y * zoom)).collect();
        let styles = vec![(rgb(0x80bdff), Pattern::Dashed), (rgb(0x80bdff), Pattern::Dotted)];
        let ribbon = 0.5f32;
        let width = if hover { 10. } else { 8. } * ribbon;
        let sheet = SheetRibbon::new(points, &screen, &styles, ribbon, width, zoom);
        wire(screen, width, ribbon, None, WirePaint::Bundle { styles, unit: ribbon, sheet })
    }

    fn snapshot(wire: Wire) -> TransitionSnapshot {
        TransitionSnapshot { wires: std::rc::Rc::new(vec![wire]), stroke_origin: [0., 0.], stroke_zoom: 0.36, ..Default::default() }
    }

    /// The mesh `take` picks for a captured tab zoomed by `ratio`.
    fn taken(snap: &TransitionSnapshot, ratio: f32) -> Rc<RibbonMesh> {
        let zoomed = snap.zoomed([300., 200.], ratio);
        let cover = crate::graph::stroke::Cover::default();
        let mut layers = RibbonLayers::with(1., 1., Instant::now(), true, &cover);
        assert!(layers.take(&zoomed.wires[0], 1., zoomed.stroke_zoom));
        layers.pending.pop().unwrap().2
    }

    #[test]
    fn bundles_keep_sheet_units_and_the_screen_dot_shape() {
        let WirePaint::Bundle { sheet: Some(sheet), .. } = bundle(false).paint else { panic!() };
        assert!((sheet.unit - 0.5 / 0.36).abs() < 1e-5 && (sheet.width - 4. / 0.36).abs() < 1e-5);
        assert!(sheet.discs, "8 texels wide at one texel per unit: round");
        let WirePaint::Bundle { sheet: Some(hovered), .. } = bundle(true).paint else { panic!() };
        assert!(!hovered.discs, "10 wide: elliptic");
    }

    #[test]
    fn a_zoomed_captured_tab_reuses_its_ribbon_meshes() {
        // Round dots and dashes: the same mesh at every Push/Pull ratio.
        let snap = snapshot(bundle(false));
        let first = taken(&snap, 1.);
        for ratio in [0.95, 0.8, 0.55, 1.7, 3.] {
            assert!(Rc::ptr_eq(&first, &taken(&snap, ratio)), "ratio {ratio}");
        }
        // Elliptic dots flatten per doubling of the zoom: 0.36 to 0.5 share
        // one mesh, 0.72 is the next.
        let snap = snapshot(bundle(true));
        let first = taken(&snap, 1.);
        for ratio in [0.95, 0.8, 1.3] {
            assert!(Rc::ptr_eq(&first, &taken(&snap, ratio)), "ratio {ratio}");
        }
        assert!(!Rc::ptr_eq(&first, &taken(&snap, 2.)));
    }

    #[test]
    fn elliptic_dots_flatten_within_lyon_s_tolerance_on_screen() {
        for zoom in [0.25, 0.36, 0.5, 0.51, 1., 1.7, 4.] {
            let t = tolerance(zoom, true);
            assert!(t * zoom <= FillOptions::DEFAULT_TOLERANCE + 1e-7 && t * zoom > FillOptions::DEFAULT_TOLERANCE / 2., "{zoom}: {t}");
        }
        assert_eq!(tolerance(0.36, true), tolerance(0.5, true));
        assert_eq!(tolerance(0.36, false), tolerance(4., false));
    }

    #[test]
    fn an_invisible_ribbon_is_taken_and_dropped() {
        let ribbon = bundle(false);
        for opacity in [0., 1e-40, VISIBLE / 2.] {
            let cover = crate::graph::stroke::Cover::default();
            let mut layers = RibbonLayers::with(opacity, 1., Instant::now(), true, &cover);
            assert!(layers.take(&ribbon, 1., 0.36), "{opacity}");
            assert!(layers.pending.is_empty() && layers.reach.is_none());
        }
        let cover = crate::graph::stroke::Cover::default();
        let mut layers = RibbonLayers::with(0.5, 1., Instant::now(), true, &cover);
        assert!(layers.take(&ribbon, 1., 0.36));
        assert_eq!(layers.pending.len(), 1);
        // Without the pass, or nothing drawn yet: the CPU paints it.
        assert!(!RibbonLayers::with(1., 1., Instant::now(), false, &cover).take(&ribbon, 1., 0.36));
        assert!(!RibbonLayers::with(1., 0., Instant::now(), true, &cover).take(&ribbon, 1., 0.36));
        assert!(!RibbonLayers::with(1., 1., Instant::now(), true, &cover).take(&ribbon, 0., 0.36));
    }

    fn shape(unit: f32) -> RibbonShape {
        RibbonShape::at_scale(unit, 8. * unit, 1.).unwrap()
    }

    fn route(y: f32) -> Rc<[Vec2]> {
        Rc::from([Vec2::new(0., y), Vec2::new(200., y)].as_slice())
    }

    #[test]
    fn meshes_are_reused_for_the_same_inputs_and_rebuilt_for_new_ones() {
        let mut cache = MeshCache::default();
        let now = Instant::now();
        let styles = vec![(BLUE, Pattern::Dashed)];
        let sheet = route(0.);
        let first = cache.get(&sheet, &styles, shape(1.), now).unwrap();
        // The same route (another Rc with equal points) reuses the mesh.
        let again = cache.get(&route(0.), &styles, shape(1.), now).unwrap();
        assert!(Rc::ptr_eq(&first, &again));
        assert_eq!(cache.vertices, first.vertices().len());
        // A new zoom, member, pattern or route builds another.
        for (sheet, styles, shape) in [
            (route(0.), styles.clone(), shape(0.5)),
            (route(0.), vec![(BLUE, Pattern::Dotted)], shape(1.)),
            (route(0.), vec![(BLUE, Pattern::Dashed), (BLUE, Pattern::Solid)], shape(1.)),
            (route(1.), styles.clone(), shape(1.)),
            (route(0.), styles.clone(), shape(1.).with_discs(true)),
        ] {
            let other = cache.get(&sheet, &styles, shape, now).unwrap();
            assert!(!Rc::ptr_eq(&first, &other));
        }
        assert_eq!(cache.entries.values().map(Vec::len).sum::<usize>(), 6);
    }

    #[test]
    fn idle_meshes_are_released() {
        let mut cache = MeshCache::default();
        let start = Instant::now();
        let styles = vec![(BLUE, Pattern::Solid)];
        cache.get(&route(0.), &styles, shape(1.), start).unwrap();
        cache.get(&route(5.), &styles, shape(1.), start + Duration::from_secs(1)).unwrap();
        // The first is 2 s old at 2 s; the second stays.
        cache.release_idle(start + IDLE);
        assert_eq!(cache.entries.values().map(Vec::len).sum::<usize>(), 1);
        assert_eq!(cache.vertices, cache.entries.values().flatten().map(|e| e.vertices).sum::<usize>());
        cache.release_idle(start + 2 * IDLE);
        assert!(cache.entries.is_empty() && cache.vertices == 0);
    }

    #[test]
    fn the_cache_evicts_older_meshes_and_refuses_what_this_frame_cannot_fit() {
        let mut cache = MeshCache::default();
        let start = Instant::now();
        let styles = vec![(BLUE, Pattern::Solid)];
        let old = cache.get(&route(0.), &styles, shape(1.), start).unwrap();
        // Fill the cache with this frame's meshes, pretending they are large.
        cache.vertices = CACHE_VERTICES - old.vertices().len() / 2;
        let now = start + Duration::from_millis(16);
        assert!(cache.get(&route(9.), &styles, shape(1.), now).is_some(), "the older mesh made room");
        assert!(cache.entries.values().flatten().all(|e| e.used == now));
        cache.vertices = CACHE_VERTICES;
        assert!(cache.get(&route(18.), &styles, shape(1.), now).is_none(), "nothing older to evict");
    }

    #[test]
    fn a_ribbon_past_the_vertex_limit_paints_on_the_cpu_and_is_not_rebuilt() {
        let mut cache = MeshCache::default();
        let now = Instant::now();
        // 60,000 periods of two dashes at a tiny unit: 720,000 vertices.
        let styles = vec![(BLUE, Pattern::Dashed)];
        let long: Rc<[Vec2]> = Rc::from([Vec2::ZERO, Vec2::new(60_000. * 32. * 0.01, 0.)].as_slice());
        let tiny = RibbonShape::at_scale(0.01, 0.08, 1.).unwrap();
        assert!(cache.get(&long, &styles, tiny, now).is_none());
        let entry = cache.entries.values().flatten().next().unwrap();
        assert!(entry.mesh.is_none() && entry.vertices == 0 && cache.vertices == 0);
        assert!(cache.get(&long, &styles, tiny, now).is_none());
        assert_eq!(cache.entries.values().map(Vec::len).sum::<usize>(), 1);
    }

    #[test]
    fn only_a_cpu_wire_that_can_touch_waiting_ribbons_splits_the_layer() {
        let ribbon = reach(&[point(0., 0.), point(100., 0.)], 2. * 8. + 2.);
        let wire = |y: f32| wire(vec![point(0., y), point(100., y)], 1.5, 1., Some(1.), WirePaint::Line);
        assert!(overlap(ribbon, cpu_reach(&wire(30.))));
        assert!(!overlap(ribbon, cpu_reach(&wire(80.))));
        // Arrow heads reach further.
        let mut arrow = wire(80.);
        arrow.arrow = Some(4.);
        assert!(overlap(ribbon, cpu_reach(&arrow)));
    }
}
