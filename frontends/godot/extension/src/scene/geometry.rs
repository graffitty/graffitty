use super::*;
use godot::classes::{IRefCounted, RefCounted};
use graffitty_scene_core::{graph_geometry as geo, return_lanes as wire_lanes};
#[derive(GodotClass)]
#[class(base=RefCounted)]
struct SceneGeometry {
    base: Base<RefCounted>,
}
#[godot_api]
impl IRefCounted for SceneGeometry {
    fn init(base: Base<RefCounted>) -> Self {
        Self { base }
    }
}
/// Return-wire lanes kept across geometry rebuilds (one per graph view), so
/// sub-JITTER layout noise reuses the last plan.
#[derive(GodotClass)]
#[class(base=RefCounted)]
struct ReturnLanePlanner {
    base: Base<RefCounted>,
    plan: wire_lanes::ReturnLanePlan,
}
#[godot_api]
impl IRefCounted for ReturnLanePlanner {
    fn init(base: Base<RefCounted>) -> Self {
        Self { base, plan: Default::default() }
    }
}
#[godot_api]
impl ReturnLanePlanner {
    /// Down, across and up lanes per wire (three ints each), in sheet units.
    /// Forward wires get zeros.
    #[func]
    fn plan(&mut self, keys: PackedStringArray, sources: PackedVector2Array, targets: PackedVector2Array, bottoms: PackedFloat32Array) -> PackedInt32Array {
        let n = keys.len();
        if sources.len() != n || targets.len() != n || bottoms.len() != n {
            godot_error!("ReturnLanePlanner.plan: arrays differ in length");
            return PackedInt32Array::new();
        }
        let (sources, targets, bottoms) = (sources.as_slice(), targets.as_slice(), bottoms.as_slice());
        let wires = keys.as_slice().iter().enumerate().map(|(i, key)| wire_lanes::Wire {
            key: key.to_string(),
            source: v2(sources[i]),
            target: v2(targets[i]),
            bottom: bottoms[i],
        }).collect();
        self.plan.update(wires).iter().flat_map(|l| {
            let l = l.unwrap_or_default();
            [l.down, l.across, l.up].map(i32::from)
        }).collect::<Vec<_>>().as_slice().into()
    }
    /// Plans computed so far; repeats with unchanged inputs do not count.
    #[func]
    fn builds(&self) -> i64 {
        self.plan.builds as i64
    }
}
/// Received-queue markers for one retained sheet geometry.
///
/// Takes every wire once per geometry. Each key asked about gets one
/// zoom-independent plan, so a zoom only re-solves it; wires are never scanned
/// again. Callers key marker results on the geometry and scale they asked for.
#[derive(GodotClass)]
#[class(base=RefCounted)]
struct ArrivalMarkers {
    base: Base<RefCounted>,
    wires: MarkerWires<PackedVector2Array>,
    plans: PlanCache<PackedVector2Array>,
}
#[godot_api]
impl IRefCounted for ArrivalMarkers {
    fn init(base: Base<RefCounted>) -> Self {
        Self {
            base,
            wires: MarkerWires {
                names: String::new(),
                wires: Vec::new(),
            },
            plans: PlanCache::default(),
        }
    }
}
#[godot_api]
impl ArrivalMarkers {
    /// Replace the wires (wire key to unprojected sheet points) and drop every plan.
    #[func]
    fn track(&mut self, paths: VarDictionary) {
        self.wires = MarkerWires::new(&paths);
        self.plans.clear();
    }
    /// Sheet-space anchor for `key`'s `route` at zoom `scale`, avoiding the tracked wires.
    /// A plan is kept only when `route` is the key's tracked path.
    #[func]
    fn at_scale(&mut self, key: GString, route: PackedVector2Array, scale: f32) -> Vector2 {
        let key = key.to_string();
        let Self { wires, plans, .. } = self;
        g2(plans.at_scale(
            &key,
            route,
            wires.path(&key),
            same_route,
            |route| {
                geo::ArrivalMarkerPlan::new(&key, &points(route.clone()), wires.iter(), |p| v2(*p))
            },
            scale,
        ))
    }
    /// Plans built since the last `track`.
    #[func]
    fn builds(&self) -> i64 {
        self.plans.builds as i64
    }
}
/// Whether two routes hold the same points. A shared Godot buffer answers
/// without reading the points.
fn same_route(a: &PackedVector2Array, b: &PackedVector2Array) -> bool {
    let (a, b) = (a.as_slice(), b.as_slice());
    a.len() == b.len() && (std::ptr::eq(a.as_ptr(), b.as_ptr()) || a == b)
}
/// Marker plans for the keys asked about, each built from its key's
/// retained route. Another route is solved once and never kept.
struct PlanCache<P> {
    plans: std::collections::HashMap<String, (P, geo::ArrivalMarkerPlan)>,
    builds: u64,
}
impl<P> Default for PlanCache<P> {
    fn default() -> Self {
        Self {
            plans: Default::default(),
            builds: 0,
        }
    }
}
impl<P> PlanCache<P> {
    fn clear(&mut self) {
        self.plans.clear();
        self.builds = 0;
    }
    fn at_scale(
        &mut self,
        key: &str,
        route: P,
        retained: Option<&P>,
        same: impl Fn(&P, &P) -> bool,
        build: impl FnOnce(&P) -> geo::ArrivalMarkerPlan,
        scale: f32,
    ) -> Vec2 {
        if let Some((kept, plan)) = self.plans.get(key)
            && same(kept, &route)
        {
            return plan.at_scale(scale);
        }
        self.builds += 1;
        let plan = build(&route);
        let mark = plan.at_scale(scale);
        if retained.is_some_and(|retained| same(retained, &route)) {
            self.plans.insert(key.to_owned(), (route, plan));
        }
        mark
    }
}
/// Every wire a marker must look at, named once per call.
///
/// Names share one buffer, so a marker costs one string allocation instead of
/// one per visible wire. Paths stay shared Godot arrays; the core projects each
/// vertex lazily.
struct MarkerWires<P> {
    names: String,
    wires: Vec<(std::ops::Range<usize>, P)>,
}
impl MarkerWires<PackedVector2Array> {
    fn new(paths: &VarDictionary) -> Self {
        Self::pack(paths.iter_shared().map(|(k, v)| (k.to::<GString>(), v.to::<PackedVector2Array>())))
    }
    fn iter(&self) -> impl Iterator<Item = (&str, &[Vector2])> {
        self.wires.iter().map(|(name, path)| (&self.names[name.clone()], path.as_slice()))
    }
}
impl<P> MarkerWires<P> {
    /// The tracked path of wire `key`.
    fn path(&self, key: &str) -> Option<&P> {
        self.wires
            .iter()
            .find(|(name, _)| &self.names[name.clone()] == key)
            .map(|(_, path)| path)
    }
    fn pack<K: std::fmt::Display>(items: impl Iterator<Item = (K, P)>) -> Self {
        use std::fmt::Write;
        let mut names = String::with_capacity(items.size_hint().0 * 24);
        let wires = items.map(|(name, path)| {
            let start = names.len();
            write!(names, "{name}").expect("writing to a String cannot fail");
            (start..names.len(), path)
        }).collect();
        Self { names, wires }
    }
}
fn lanes_from(v: Vector3i) -> wire_lanes::Lanes {
    let lane = |x: i32| x.clamp(0, i32::from(u8::MAX)) as u8;
    wire_lanes::Lanes { down: lane(v.x), across: lane(v.y), up: lane(v.z) }
}
fn control(p: PackedVector2Array) -> geo::Control {
    let p = p.as_slice();
    assert_eq!(p.len(), 4, "a cubic curve requires four control points");
    [v2(p[0]), v2(p[1]), v2(p[2]), v2(p[3])]
}
fn route(d: VarDictionary) -> geo::Route {
    geo::Route {
        points: points(d.get("points").unwrap().to()),
        first: control(d.get("first").unwrap().to()),
        last: control(d.get("last").unwrap().to()),
    }
}
fn gdroute(r: geo::Route) -> VarDictionary {
    let mut d = VarDictionary::new();
    d.set("points", &gdpoints(r.points));
    d.set("first", &gdpoints(r.first));
    d.set("last", &gdpoints(r.last));
    d
}
#[godot_api]
impl SceneGeometry {
    #[func]
    fn revealed_path(path: PackedVector2Array, connected: f32) -> PackedVector2Array {
        let mut shown = Vec::new();
        graffitty_scene_core::graph_reveal::trim(&points(path), connected, &mut shown);
        gdpoints(shown)
    }


    #[func]
    fn ribbon_period(&self, length: f64, members: i32, unit: f64) -> f64 {
        geo::ribbon_period(length, members.max(0) as usize, unit)
    }

    #[func]
    fn ribbon_image(&self, palette: PackedByteArray, patterns: PackedByteArray) -> Option<Gd<godot::classes::Image>> {
        use godot::classes::{Image, image::Format};
        let count = patterns.len();
        if count == 0 || palette.len() != count * 4 {
            return None;
        }
        let styles: Vec<_> = palette.as_slice().chunks_exact(4).zip(patterns.as_slice())
            .map(|(rgba, &code)| {
                let pattern = match code {
                    2 => geo::WirePattern::Dotted,
                    1 => geo::WirePattern::Dashed,
                    _ => geo::WirePattern::Solid,
                };
                ([rgba[0], rgba[1], rgba[2], rgba[3]], pattern)
            }).collect();
        let pixels = geo::ribbon_rgba8(&styles);
        Image::create_from_data(
            (count * geo::RIBBON_WIDTH).try_into().ok()?,
            geo::RIBBON_HEIGHT as i32,
            false,
            Format::RGBA8,
            &PackedByteArray::from(pixels.as_slice()),
        )
    }

    #[func]
    fn wire_instances(&self, path: PackedVector2Array, curve: PackedVector2Array, color: Color, width: f32, pattern: u8) -> PackedFloat32Array {
        let cubic = (curve.len() == 4).then(|| control(curve));
        let strokes = graffitty_scene_core::wire_gpu::pack(&points(path), cubic, [color.r, color.g, color.b, color.a], width, pattern);
        strokes.as_slice().as_flattened().as_flattened().into()
    }

    #[func]
    fn nearest_socket_index(&self, at: Vector2, centers: PackedVector2Array) -> i64 {
        let candidates = centers.as_slice().iter().copied().map(v2).enumerate();
        geo::nearest_socket(v2(at), candidates).map_or(-1, |i| i as i64)
    }

    #[func]
    fn port_row_pitch(&self, canvas_height: f32, screen_height: f32, count: i32, hit_pitch: f32) -> f32 {
        geo::port_row_pitch(canvas_height, screen_height, count.max(0) as usize, hit_pitch).unwrap_or(-1.)
    }
    /// Whether a port bank collapses to one compact connector. `was_compact`
    /// adds the shared re-expansion margin so threshold jitter never flips it.
    #[func]
    fn port_bank_compact(&self, screen_height: f32, count: i32, hit_pitch: f32, was_compact: bool) -> bool {
        geo::port_bank_compact(screen_height, count.max(0) as usize, hit_pitch, was_compact)
    }
    #[func]
    fn port_offset(&self, index: i32, count: i32, pitch: f32, compact: bool) -> f32 {
        geo::port_offset(index.max(0) as usize, count.max(0) as usize, pitch, compact)
    }
    #[func]
    fn resting_port_offset(&self, index: i32, count: i32, hit_pitch: f32, height: f32) -> f32 {
        geo::resting_port_offset(index.max(0) as usize, count.max(0) as usize, hit_pitch, height)
    }
    #[func]
    fn dashed_segments(&self, p: PackedVector2Array, dash: f32, gap: f32) -> PackedVector2Array {
        gdpoints(geo::dashed_segments(&points(p), dash, gap))
    }
    #[func]
    fn controls(&self, a: Vector2, b: Vector2, curving: f32) -> PackedVector2Array {
        gdpoints(geo::controls(v2(a), v2(b), curving))
    }
    #[func]
    fn evaluate(&self, c: PackedVector2Array, t: f32) -> Vector2 {
        g2(geo::evaluate(control(c), t))
    }
    #[func]
    fn tangent(&self, c: PackedVector2Array, t: f32) -> Vector2 {
        g2(geo::tangent(control(c), t))
    }
    #[func]
    fn curve(&self, a: Vector2, b: Vector2, curving: f32) -> PackedVector2Array {
        gdpoints(geo::sample(geo::controls(v2(a), v2(b), curving)))
    }
    #[func]
    fn sample_controls(&self, c: PackedVector2Array) -> PackedVector2Array {
        gdpoints(geo::sample(control(c)))
    }
    #[func]
    fn distances(&self, p: PackedVector2Array) -> PackedFloat32Array {
        geo::distances(&points(p)).as_slice().into()
    }
    #[func]
    fn at_distance(
        &self,
        p: PackedVector2Array,
        lengths: PackedFloat32Array,
        distance: f32,
    ) -> Vector2 {
        g2(geo::at_distance_mapped(p.as_slice(), lengths.as_slice(), distance, |p| v2(*p)))
    }
    #[func]
    fn segment_dim(&self, a: Vector2, b: Vector2, viewport: Vector2) -> f32 {
        geo::segment_dim(v2(a), v2(b), v2(viewport))
    }
    #[func]
    fn arrival_marker(&self, key: GString, route: PackedVector2Array, paths: VarDictionary) -> Vector2 {
        let wires = MarkerWires::new(&paths);
        g2(geo::arrival_marker(&key.to_string(), &points(route), wires.iter(), |p| v2(*p)))
    }
    #[func]
    fn arrival_marker_at_scale(
        &self,
        key: GString,
        route: PackedVector2Array,
        paths: VarDictionary,
        scale: f32,
    ) -> Vector2 {
        let wires = MarkerWires::new(&paths);
        g2(geo::arrival_marker_at_scale(&key.to_string(), &points(route), wires.iter(), |p| v2(*p), scale))
    }
    #[func]
    fn parameter_at_distance(&self, lengths: PackedFloat32Array, distance: f32) -> f32 {
        geo::parameter_at_distance(lengths.as_slice(), distance)
    }
    #[func]
    fn arrow(&self, c: PackedVector2Array, reverse: bool) -> PackedVector2Array {
        gdpoints(geo::arrow(control(c), reverse))
    }
    #[func]
    fn deform_endpoints(
        &self,
        r: VarDictionary,
        source: Vector2,
        target: Vector2,
    ) -> VarDictionary {
        if source == Vector2::ZERO && target == Vector2::ZERO {
            r
        } else {
            gdroute(geo::deform_endpoints(&route(r), v2(source), v2(target)))
        }
    }
    #[func]
    fn interaction_curve(&self, a: Vector2, b: Vector2) -> PackedVector2Array {
        gdpoints(geo::interaction_curve(v2(a), v2(b)))
    }
    #[func]
    fn is_return_wire(&self, source: Vector2, target: Vector2) -> bool {
        geo::is_return(v2(source), v2(target))
    }
    #[func]
    fn presented_route(
        &self,
        source: Vector2,
        target: Vector2,
        a: Vector2,
        b: Vector2,
        bottom: f32,
        lanes: Vector3i,
    ) -> VarDictionary {
        gdroute(geo::AutomaticRoute {
            rest: [v2(source), v2(target)],
            shown: [v2(a), v2(b)],
            bottom,
            lanes: lanes_from(lanes),
        }.build())
    }
    #[func]
    fn feedback_curve(
        &self,
        a: Vector2,
        b: Vector2,
        return_y: f32,
        clearance: f32,
        natural_end: bool,
    ) -> VarDictionary {
        gdroute(geo::feedback_route(
            v2(a),
            v2(b),
            return_y,
            clearance,
            natural_end,
        ))
    }
    #[func]
    fn smooth_step_same_side(
        &self,
        a: Vector2,
        b: Vector2,
        side: f32,
        clearance: f32,
    ) -> PackedVector2Array {
        gdpoints(geo::smooth_step_same_side(v2(a), v2(b), side, clearance))
    }
    #[func]
    fn rounded_steps(&self, p: PackedVector2Array, radius: f32) -> PackedVector2Array {
        gdpoints(geo::rounded_steps(&points(p), radius))
    }
    #[func]
    fn directed_controls(
        &self,
        a: Vector2,
        b: Vector2,
        outgoing: Vector2,
        incoming: Vector2,
    ) -> PackedVector2Array {
        gdpoints(geo::directed_controls(
            v2(a),
            v2(b),
            v2(outgoing),
            v2(incoming),
        ))
    }
    #[func]
    fn path_arrow(&self, p: PackedVector2Array, fraction: f32) -> PackedVector2Array {
        gdpoints(geo::path_arrow(&points(p), fraction))
    }
    #[func]
    fn arrival_direction(&self, a: Vector2, b: Vector2) -> Vector2 {
        g2(geo::arrival_direction(v2(a), v2(b)))
    }
    #[func]
    fn arrival_controls(&self, a: Vector2, b: Vector2) -> PackedVector2Array {
        gdpoints(geo::arrival_controls(v2(a), v2(b)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named<P: AsRef<[Vec2]>>(wires: &MarkerWires<P>) -> Vec<(&str, &[Vec2])> {
        wires.wires.iter().map(|(name, path)| (&wires.names[name.clone()], path.as_ref())).collect()
    }

    #[test]
    fn packed_names_keep_every_wire_in_order_including_empty_and_unicode_names() {
        let a = vec![Vec2::ZERO, Vec2::X];
        let b = vec![Vec2::Y];
        let names = ["t1:send->t2:in", "", "t3:결과->t2:in", "t1:send->t2:in"];
        let wires = MarkerWires::pack(names.iter().zip([&a, &b, &a, &b]).map(|(n, p)| (*n, p.clone())));
        let got = named(&wires);
        assert_eq!(got.iter().map(|(n, _)| *n).collect::<Vec<_>>(), names);
        assert_eq!(got.iter().map(|(_, p)| p.len()).collect::<Vec<_>>(), [2, 1, 2, 1]);
    }

    #[test]
    fn plans_are_built_once_per_observed_key_and_only_from_the_retained_route() {
        let target = Vec2::ZERO;
        let lane = |x: f32| {
            vec![
                Vec2::new(200., 80. + x),
                Vec2::new(x, 80. + x),
                Vec2::new(x, 0.),
                target,
            ]
        };
        let all = [("a", lane(-40.)), ("b", lane(-58.)), ("c", lane(-76.))];
        let wires = MarkerWires::pack(all.iter().map(|(n, p)| (*n, p.clone())));
        let same = |a: &Vec<Vec2>, b: &Vec<Vec2>| a == b;
        let mut plans = PlanCache::default();
        let solve = |plans: &mut PlanCache<Vec<Vec2>>, key: &str, route: &Vec<Vec2>, scale: f32| {
            plans.at_scale(
                key,
                route.clone(),
                wires.path(key),
                same,
                |route| geo::ArrivalMarkerPlan::new(key, route, named(&wires), |p| *p),
                scale,
            )
        };
        // Zooming reuses the one plan and matches the one-off solver.
        for scale in [1., 0.45, 4.6, 0.25] {
            let fresh = geo::arrival_marker_at_scale("a", &all[0].1, named(&wires), |p| *p, scale);
            assert_eq!(
                solve(&mut plans, "a", &all[0].1, scale),
                fresh,
                "scale {scale}"
            );
        }
        assert_eq!(
            (plans.builds, plans.plans.len()),
            (1, 1),
            "only the observed key is planned"
        );

        // A route that is not the key's retained path is solved but never kept,
        // and never replaces the retained plan.
        let moved: Vec<Vec2> = all[0].1.iter().map(|p| *p + Vec2::new(0., 30.)).collect();
        let fresh = geo::arrival_marker_at_scale("a", &moved, named(&wires), |p| *p, 0.5);
        assert_eq!(solve(&mut plans, "a", &moved, 0.5), fresh);
        assert_eq!(solve(&mut plans, "a", &moved, 0.5), fresh);
        assert_eq!(plans.builds, 3);
        solve(&mut plans, "a", &all[0].1, 0.5);
        assert_eq!(plans.builds, 3, "the retained plan survives");

        // An untracked key is never kept; clearing drops every plan.
        solve(&mut plans, "z", &all[1].1, 1.);
        solve(&mut plans, "z", &all[1].1, 1.);
        assert_eq!((plans.builds, plans.plans.len()), (5, 1));
        plans.clear();
        solve(&mut plans, "a", &all[0].1, 1.);
        assert_eq!(plans.builds, 1);
    }

    #[test]
    fn markers_from_packed_names_match_one_string_per_wire() {
        // Two returns share the input; one unrelated wire crosses the approach.
        let end = Vec2::new(0., 0.);
        let route = vec![Vec2::new(200., 80.), Vec2::new(-20., 80.), Vec2::new(-20., 0.), end];
        let sibling = vec![Vec2::new(220., 90.), Vec2::new(-24., 90.), Vec2::new(-24., 0.), end];
        let crossing = vec![Vec2::new(-60., 10.), Vec2::new(60., 10.)];
        let all = [("b", &route), ("a", &sibling), ("z", &crossing), ("", &crossing)];
        let owned: Vec<(String, &Vec<Vec2>)> = all.iter().map(|(n, p)| (n.to_string(), *p)).collect();
        let wires = MarkerWires::pack(all.iter().map(|(n, p)| (*n, (*p).clone())));
        for scale in [0.25, 0.5, 1., 2.] {
            let packed = geo::arrival_marker_at_scale("b", &route, named(&wires), |p| *p, scale);
            let plain = geo::arrival_marker_at_scale(
                "b", &route, owned.iter().map(|(n, p)| (n.as_str(), p.as_slice())), |p| *p, scale,
            );
            assert_eq!(packed, plain, "scale {scale}");
        }
    }
}
