//! A graph overview with selectable sockets and workspace-coordinate waypoints.
//! Wires, previews and message markers follow AgentGraphOverlay.
use super::*;
use graffitty_client_core::graph_flow::{Pulse, PulseFrame, Waiting, wire_paused, wire_style};
use graffitty_protocol::graph::{Edge, INPUT_COLOR, LineStyle, Node, OUTPUT_COLOR, Port, PortMode};
use super::{PulseRoutes, topology::{self, Segment}};
use crate::pane_carry::Carried;
use graffitty_workspace_core::{checkpoint_preview, tile_slide::TileSlide, tiling::GraphVisual};

type Pos = Point<f32>;

/// The grey of a paused wire.
const PAUSED: u32 = 0x80909e;
/// UNCHOSEN_WIRE: neutral preview from a collapsed compact node.
const UNCHOSEN_WIRE: u32 = 0x8b949c;
const AMBER: u32 = 0xffd47a;
const VALID: u32 = 0xc5f5e4;
const INK: u32 = 0x14212a;
/// Wire hit reach, in screen points.
const WIRE_REACH: f32 = 9.;

#[derive(Clone)]
struct Socket {
    node: String,
    port: String,
    label: String,
    output: bool,
    center: Pos,
    color: Rgba,
    line_style: Option<LineStyle>,
    mode: Option<PortMode>,
    /// A compact node shows only its first socket on each side.
    shown: bool,
    covered: bool,
    /// The first socket of a compact side stacks every port's color.
    stack: Vec<Rgba>,
    stack_pitch: f32,
    /// AgentGraphOverlay's socket button: 44 points square under touch
    /// controls, else 24.
    hit: f32,
}

impl Socket {
    fn for_each_dot(&self, mut draw: impl FnMut(Pos, Rgba)) {
        if self.stack.is_empty() {
            draw(self.center, self.color);
        } else {
            for (i, &color) in self.stack.iter().enumerate() {
                let dy = (i as f32 - (self.stack.len() - 1) as f32 * 0.5) * self.stack_pitch;
                draw(point(self.center.x, self.center.y + dy), color);
            }
        }
    }

    /// The socket button height: room for a compact stack.
    fn height(&self) -> f32 {
        self.hit.max(8. + self.stack_pitch * self.stack.len().saturating_sub(1) as f32)
    }

    /// Whether `p` is on the socket's button.
    fn contains(&self, p: Pos) -> bool {
        (p.x - self.center.x).abs() <= self.hit / 2. && (p.y - self.center.y).abs() <= self.height() / 2.
    }

    /// Map the finger or mouse to the closest dot in the displayed port stack.
    fn pressed_port<'a>(&'a self, sockets: &'a [Socket], y: f32) -> &'a Socket {
        if self.stack.len() < 2 || self.stack_pitch <= 0. { return self; }
        let last = self.stack.len() - 1;
        let index = ((y - self.center.y) / self.stack_pitch + last as f32 / 2.)
            .round().clamp(0., last as f32) as usize;
        sockets.iter().filter(|s| s.node == self.node && s.output == self.output).nth(index).unwrap_or(self)
    }

    fn matches(&self, edge: &Edge) -> bool {
        if self.output {
            self.node == edge.from && self.port == edge.from_port
        } else {
            self.node == edge.to && self.port == edge.to_port
        }
    }
}

#[derive(Clone)]
pub(crate) enum Drag {
    Inspect {
        key: String,
        start: Pos,
    },
    Wire {
        node: String,
        port: String,
        output: bool,
        tip: Pos,
    },
    Reconnect {
        wires: Vec<Edge>,
        output: bool,
        pressed: Pos,
        /// The socket the drag left; the wires detach 12 points from it.
        start: Pos,
        tip: Pos,
        revision: u64,
        /// `pick_input`: last candidate wire touched inside the socket,
        /// remembered across gaps until the pointer leaves 12 points.
        picked: Option<String>,
    },
    Waypoint {
        id: String,
        start: Pos,
        grab_offset: Pos,
        tip: Pos,
    },
}

fn waypoint_drop(start: Pos, release: Pos, grab_offset: Pos) -> Option<Pos> {
    (release != start).then(|| release + grab_offset)
}

/// What a right-drag across wires does: Ctrl cuts, Ctrl+Alt pauses or
/// resumes, Shift inserts reroutes.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum PathAction {
    Cut,
    Mute,
    Reroute,
}

impl PathAction {
    fn of(m: &Modifiers) -> Option<Self> {
        (m.control || m.shift || m.alt).then(|| {
            if m.control && m.alt {
                Self::Mute
            } else if m.shift {
                Self::Reroute
            } else {
                Self::Cut
            }
        })
    }
}

/// Graffitty caps a gesture path at 256 points.
const CUT_POINTS: usize = 256;

pub(crate) struct CutGesture {
    pub(crate) tab: u64,
    action: PathAction,
    points: Vec<Pos>,
    /// A Mac Control-click still belongs to the underlying menu until it moves.
    click: Option<MouseDownEvent>,
}

impl CutGesture {
    fn begin(tab: u64, e: &MouseDownEvent, control_click: bool, at: Pos) -> Option<Self> {
        if e.button != MouseButton::Right { return None; }
        let mut modifiers = e.modifiers;
        modifiers.control |= control_click;
        Some(Self {
            tab,
            action: PathAction::of(&modifiers)?,
            points: vec![at],
            click: (control_click && e.modifiers == Modifiers::default()).then(|| e.clone()),
        })
    }

    fn output<'a>(&self, diagram: &'a Diagram) -> Option<&'a Socket> {
        // A Control-left press can start a reconnect. A hardware right
        // button always draws a path, including over a socket.
        self.click.as_ref()?;
        diagram.pressed_socket(self.points[0]).filter(|s| s.output)
    }

    fn extend(&mut self, at: Point<Pixels>, p: Pos) {
        if self.click.as_ref().is_some_and(|down| !pointer::moved(down.position, at)) {
            return;
        }
        self.click = None;
        if self.points.len() < CUT_POINTS && self.points.last() != Some(&p) {
            self.points.push(p);
        }
    }
}

type GraphHit = Rc<std::cell::Cell<Option<gpui::HitboxId>>>;

use graffitty_scene_core::graph_geometry::WirePattern as Pattern;

fn pattern(style: Option<LineStyle>) -> Pattern {
    match style {
        Some(LineStyle::Solid) => Pattern::Solid,
        Some(LineStyle::Dashed) => Pattern::Dashed,
        None => Pattern::Dotted,
    }
}

fn wire_pattern(edge: &Edge, style: Option<LineStyle>, now: f64) -> Pattern {
    pattern(wire_style(edge, style, None, now))
}

fn preview_pattern(source: Option<&Socket>, previous: Option<&Edge>, now: f64) -> Pattern {
    pattern(wire_style(
        previous.unwrap_or(&Edge::default()),
        source.and_then(|s| s.line_style),
        source.and_then(|s| s.mode),
        now,
    ))
}

/// `draw_preview_wire` for a brand-new wire: a collapsed compact node has not
/// chosen an output port yet, so it draws solid neutral `#8b949c`.
fn preview_wire_style(
    source: Option<&Socket>,
    compact: &std::collections::BTreeSet<String>,
    now: f64,
) -> (Pattern, Rgba) {
    if source.is_some_and(|s| compact.contains(&s.node)) {
        return (Pattern::Solid, rgb(UNCHOSEN_WIRE));
    }
    let pattern = preview_pattern(source, None, now);
    let color = match (pattern, source) {
        (Pattern::Dotted, _) => rgb(PAUSED),
        (_, Some(s)) => s.color,
        (_, None) => rgb(AMBER),
    };
    (pattern, color)
}

/// `_draw_sheet_links` shared stem style: dotted only when every edge on the
/// stem is paused/expired; dashed only when every edge is non-solid.
fn stem_pattern_and_color(
    edges: &[&Edge],
    sockets: &[Socket],
    source_color: Rgba,
    now: f64,
) -> (Pattern, Rgba) {
    let all_paused = edges.iter().all(|e| wire_paused(e.muted, e.stop_at, now));
    if all_paused {
        return (Pattern::Dotted, rgb(PAUSED));
    }
    let all_non_solid = edges.iter().all(|e| {
        let style = sockets
            .iter()
            .find(|s| s.output && s.node == e.from && s.port == e.from_port)
            .and_then(|s| s.line_style);
        wire_pattern(e, style, now) != Pattern::Solid
    });
    let pattern = if all_non_solid { Pattern::Dashed } else { Pattern::Solid };
    (pattern, source_color)
}

#[derive(Clone)]
struct Wire {
    key: String,
    revision: Option<u64>,
    points: Vec<Pos>,
    color: Rgba,
    /// The output socket's color: message pulses use it undimmed.
    source: Rgba,
    pattern: Pattern,
    /// Stroke width in screen points.
    width: f32,
    /// Screen points per pattern unit: the underlay, dashes and dots scale
    /// with it.
    unit: f32,
    /// Arrow size relative to the 10x8 sheet-unit arrow.
    arrow: Option<f32>,
    /// The index in `points` where each hop between reroute handles starts.
    hops: Vec<usize>,
    /// Wires from a compact node to one target share a bundle ribbon.
    bundle: Option<String>,
    paint: WirePaint,
    /// Shared reroute stems fade when both endpoints are offscreen.
    dim_offscreen: bool,
    /// Normalized `[start, end]` share along the owning wire's full route
    /// (`[0.0, 1.0]` for single-hop wires; sub-interval for reroute stems)
    /// so session transitions trim multi-hop paths continuously.
    reveal_span: [f32; 2],
}

impl Wire {
    fn preview(points: Vec<Pos>, hops: Vec<usize>, pattern: Pattern, color: Rgba) -> Self {
        Self {
            key: String::new(), revision: None, points, color, source: color, pattern,
            width: 3., unit: 1., arrow: None, hops, bundle: None, paint: WirePaint::Line,
            dim_offscreen: false, reveal_span: [0., 1.],
        }
    }

    /// Hide the established ink and queue indicator while retaining geometry for in-flight pulses.
    fn reconnect_preview(
        &mut self, points: Vec<Pos>, hops: Vec<usize>, source: &Socket,
        edge: &Edge, unchosen: bool, now: f64,
    ) -> Self {
        self.paint = WirePaint::Hidden;
        self.bundle = None;
        let pattern = preview_pattern(Some(source), Some(edge), now);
        if unchosen && pattern != Pattern::Dotted {
            return Self::preview(points, hops, Pattern::Solid, rgb(UNCHOSEN_WIRE));
        }
        Self::preview(points, hops, pattern, wire_color(source.color, pattern))
    }

    /// True only for a wire lifted by [`Self::reconnect_preview`]; compact
    /// bundle members stay `Hidden` with `bundle.is_some()`.
    fn is_reconnect_lifted(&self) -> bool {
        matches!(self.paint, WirePaint::Hidden) && self.bundle.is_none()
    }
}

#[derive(Clone, PartialEq, Debug)]
enum WirePaint {
    Line,
    /// Path is drawn by shared reroute stems; this wire draws only its arrow.
    ArrowOnly,
    /// `patterned_ribbon`: each member's color and pattern in turn, in
    /// texels of `unit` screen points. `sheet`: the same ribbon in sheet
    /// units, for the GPU ribbon pass (`ribbon_layer`).
    Bundle { styles: Vec<(Rgba, Pattern)>, unit: f32, sheet: Option<ribbon_layer::SheetRibbon> },
    /// A bundle member or the committed route behind a reconnect preview.
    Hidden,
}

use graffitty_scene_core::{glam::Vec2, graph_geometry as geo, graph_reveal as reveal, return_lanes as wire_lanes};

fn vec2(p: Pos) -> Vec2 {
    Vec2::new(p.x, p.y)
}

fn pos(v: Vec2) -> Pos {
    point(v.x, v.y)
}

/// The wire from output `a` through the reroute handles to input `b`
/// (GraphWorkspaceTools.route_points): an automatic route without handles,
/// otherwise one directed curve per hop, leaving each handle along its
/// direction. Also returns where each hop starts.
fn route(a: Pos, handles: &[Pos], directions: &[Vec2], b: Pos, bottom: f32, lane: wire_lanes::Lanes) -> (Vec<Pos>, Vec<usize>) {
    if handles.is_empty() {
        let points = geo::automatic_route(vec2(a), vec2(b), bottom, lane).points;
        return (points.into_iter().map(pos).collect(), vec![0]);
    }
    let anchors: Vec<Vec2> = std::iter::once(a).chain(handles.iter().copied()).chain([b]).map(vec2).collect();
    let mut points = vec![anchors[0]];
    let mut hops = Vec::new();
    for i in 1..anchors.len() {
        hops.push(points.len() - 1);
        let (from, to) = (anchors[i - 1], anchors[i]);
        // `reroute_controls`: a reroute leaves and is entered along its
        // direction over all the segments it joins.
        let outgoing = if i == 1 { Vec2::X } else { directions[i - 2] };
        let incoming = if i + 1 == anchors.len() {
            geo::arrival_direction(from, to)
        } else {
            directions[i - 1]
        };
        points.extend(geo::sample(geo::directed_controls(from, to, outgoing, incoming)).into_iter().skip(1));
    }
    (points.into_iter().map(pos).collect(), hops)
}

fn length(points: &[Pos]) -> f32 {
    points.windows(2).map(|p| vec2(p[0]).distance(vec2(p[1]))).sum()
}

/// Measure a projected path once for all the marks painted along it.
struct MeasuredPath<'a> {
    points: &'a [Pos],
    lengths: Vec<f32>,
}

impl<'a> MeasuredPath<'a> {
    fn new(points: &'a [Pos]) -> Self {
        let lengths = geo::distances_mapped(points, |p| vec2(*p));
        Self { points, lengths }
    }

    fn total(&self) -> f32 {
        self.lengths.last().copied().unwrap_or(0.)
    }

    fn at(&self, distance: f32) -> Pos {
        pos(geo::at_distance_mapped(self.points, &self.lengths, distance, |p| vec2(*p)))
    }

    fn stretch(&self, start: f32, end: f32) -> impl Iterator<Item = Pos> + '_ {
        let first = self.lengths.partition_point(|&d| d <= start);
        let last = self.lengths.partition_point(|&d| d < end).max(first);
        std::iter::once(self.at(start))
            .chain(self.points[first..last].iter().copied())
            .chain(std::iter::once(self.at(end)))
    }
}

thread_local! {
    /// Reusable target-anchored unprojected sheet route for `arrival_marker`.
    static MARKER_ROUTE: std::cell::RefCell<Vec<Vec2>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn marker_scale(scale: f32) -> f32 {
    if scale.is_finite() && scale > 0. { scale } else { 1. }
}

/// Solve the arrival/receipt anchor in target-anchored unprojected sheet
/// coordinates via `geo::arrival_marker_at_scale`, then project back at `scale`.
///
/// Anchoring at the target endpoint (`points.last()`) keeps coordinates near
/// zero regardless of pan/origin, eliminating precision jitter across zoom and
/// pan while borrowing `wires` lazily without per-wire allocations.
fn arrival_marker(wires: &[Wire], key: &str, points: &[Pos], scale: f32) -> Pos {
    let Some(&anchor) = points.last() else {
        return point(0., 0.);
    };
    let scale = marker_scale(scale);
    let inv = 1. / scale;
    let to_sheet = |p: &Pos| Vec2::new((p.x - anchor.x) * inv, (p.y - anchor.y) * inv);
    let mut route = MARKER_ROUTE.take();
    route.clear();
    route.extend(points.iter().map(&to_sheet));
    let paths = wires
        .iter()
        .filter(|w| !w.key.is_empty() && w.key != key)
        .map(|w| (w.key.as_str(), w.points.as_slice()));
    let mark = geo::arrival_marker_at_scale(key, &route, paths, to_sheet, scale);
    MARKER_ROUTE.set(route);
    point(anchor.x + mark.x * scale, anchor.y + mark.y * scale)
}

/// Unified queue-indicator placement shared by live `Diagram` (paint and hit
/// testing) and `TransitionSnapshot::refresh_waiting`.
///
/// Received indicators solve in target-anchored unprojected sheet coordinates
/// via `arrival_marker`; outgoing indicators sit 12 screen points (at most 20%
/// of the projected wire) from the output.
fn queue_marker(wires: &[Wire], wire: &Wire, received: bool, scale: f32) -> (Pos, f32) {
    if received {
        (arrival_marker(wires, &wire.key, &wire.points, scale), reveal::INPUT)
    } else {
        let path = MeasuredPath::new(&wire.points);
        let total = path.total();
        (path.at(12.0_f32.min(total * 0.2)), reveal::queue(false, total))
    }
}

/// Compute port row pitches, compact collapse state, and compact stack pitch
/// from a pane's resting height (`base_height`) at `scale`. A node that
/// `was_compact` on the last presented frame stays compact until both banks
/// expand with margin ([`geo::port_bank_compact`]).
fn port_bank_layout(
    base_height: f32,
    scale: f32,
    counts: [usize; 2],
    hit: f32,
    was_compact: bool,
) -> ([Option<f32>; 2], bool, [f32; 2]) {
    let resting_screen = base_height * scale;
    let pitches = counts.map(|count| geo::port_row_pitch(base_height, resting_screen, count, hit));
    let compact = pitches.iter().any(Option::is_none)
        || counts.iter().any(|&count| geo::port_bank_compact(resting_screen, count, hit, was_compact));
    let stack_pitches = counts.map(|count| {
        6.0_f32.min((resting_screen - 8.).max(0.) / (count as f32 - 1.).max(1.))
    });
    (pitches, compact, stack_pitches)
}

/// A drawn hop between sockets or reroutes, shared by the wires through it.
struct Hop {
    segment: Segment,
    points: Vec<Pos>,
    reveal_span: [f32; 2],
}

use graffitty_scene_core::wire_gpu::{self, Stroke};
pub(crate) use super::stroke::Cover;

/// What the graph rebuilt, for terminal-bench trials (`graph_dock_toggle`):
/// indexes into [`take_bench_counts`].
#[derive(Clone, Copy)]
pub(crate) enum BenchCount {
    /// A diagram built with its wires (`build_diagram`).
    WiredDiagram,
    /// An automatic route planned (`CachedRoute::new`).
    Route,
    /// Marker routes taken anew, dropping every plan (`MarkerPlans::sync`).
    MarkerRoutes,
    /// A received-marker plan solved (`MarkerPlans::arrival`).
    MarkerPlan,
    /// A bundle ribbon tessellated (`MeshCache::get`).
    RibbonMesh,
    /// Wire strokes drawn by the GPU stroke pass (`paint_routes`).
    GpuStrokes,
    /// Wires painted on the CPU instead (`paint_routes`).
    CpuWires,
}

#[cfg(all(target_os = "macos", feature = "terminal-bench"))]
thread_local! {
    static BENCH_COUNTS: std::cell::Cell<[u64; 7]> = const { std::cell::Cell::new([0; 7]) };
}

/// Counts one `kind` for a terminal-bench trial; nothing otherwise.
#[inline]
pub(crate) fn bench_count(kind: BenchCount) {
    bench_add(kind, 1);
}

#[inline]
fn bench_add(kind: BenchCount, n: u64) {
    #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
    BENCH_COUNTS.with(|counts| {
        let mut all = counts.get();
        all[kind as usize] += n;
        counts.set(all);
    });
    #[cfg(not(all(target_os = "macos", feature = "terminal-bench")))]
    let _ = (kind, n);
}

/// The counts since the last take, in [`BenchCount`] order.
#[cfg(all(target_os = "macos", feature = "terminal-bench"))]
pub(crate) fn take_bench_counts() -> [u64; 7] {
    BENCH_COUNTS.take()
}

pub(super) struct CachedRoute {
    inputs: geo::AutomaticRoute,
    /// Sheet points, shared with [`MarkerPlans`] while the route is reused.
    points: Rc<[Vec2]>,
    strokes: Vec<Stroke>,
}

impl CachedRoute {
    fn matches(&self, rest: [Vec2; 2], endpoints: [Vec2; 2], bottom: f32, lanes: wire_lanes::Lanes) -> bool {
        self.inputs.reusable_for(geo::AutomaticRoute { rest, shown: endpoints, bottom, lanes })
    }

    fn new(rest: [Vec2; 2], endpoints: [Vec2; 2], bottom: f32, lanes: wire_lanes::Lanes) -> Self {
        bench_count(BenchCount::Route);
        let inputs = geo::AutomaticRoute { rest, shown: endpoints, bottom, lanes };
        let route = inputs.build();
        let cubic = (route.first == route.last).then_some(route.first);
        let strokes = wire_gpu::pack(&route.points, cubic, [1.; 4], 1.5, 0);
        Self { inputs, points: route.points.into(), strokes }
    }
}

/// Queue-indicator plans cover zooms from here up (`ArrivalMarkerPlan::new`);
/// below it, received markers are solved directly on the sheet routes.
const PLAN_MIN_SCALE: f32 = 0.25;

/// Sheet-unit noise a route may carry and still count as unchanged: reroute
/// routes read socket ends, floors and turns back from the screen.
/// `AutomaticRoute::reusable_for` absorbs the same for automatic routes.
const ROUTE_JITTER: f32 = 0.001;

/// Whether `next` is `seed` up to [`ROUTE_JITTER`] at every point. Callers
/// keep comparing against the seed, so slow drift still adds up to a change.
fn same_route(seed: &[Vec2], next: &[Vec2]) -> bool {
    seed.len() == next.len()
        && seed.iter().zip(next).all(|(a, b)| a.distance_squared(*b) < ROUTE_JITTER * ROUTE_JITTER)
}

/// One keyed wire's route in sheet units, as routed before projection.
#[derive(Clone)]
struct SheetRoute {
    key: String,
    revision: Option<u64>,
    points: Rc<[Vec2]>,
    /// `[min, max]` of `points`, for [`geo::MarkerRegion`].
    bounds: [Vec2; 2],
}

impl SheetRoute {
    fn new(key: String, revision: Option<u64>, points: Rc<[Vec2]>) -> Self {
        let bounds = points.iter().fold([Vec2::splat(f32::INFINITY), Vec2::splat(f32::NEG_INFINITY)], |[lo, hi], &p| {
            [lo.min(p), hi.max(p)]
        });
        Self { key, revision, points, bounds }
    }
}

/// Received-marker plans ([`geo::ArrivalMarkerPlan`]) for one tab's sheet
/// routes. While no route changes, blink frames, pans and zooms only
/// evaluate `at_scale`. Any change drops every plan: a reroute edit, sockets
/// moving as a node turns compact, a bundle forming or splitting, a lane or
/// revision change.
#[derive(Clone, Default)]
pub(crate) struct MarkerPlans {
    /// Every keyed wire's sheet route, in wire order.
    routes: Vec<SheetRoute>,
    plans: BTreeMap<String, (u64, geo::ArrivalMarkerPlan)>,
}

impl MarkerPlans {
    /// Keep the plans while `sheet`, the routes of `wires`' keyed wires in
    /// order, matches the kept routes: same keys, order and revisions, and
    /// each route within [`ROUTE_JITTER`] of the kept one, which stays the
    /// seed. Otherwise take the new routes and drop every plan.
    fn sync(&mut self, wires: &[Wire], sheet: &[Rc<[Vec2]>]) {
        let keyed = || wires.iter().filter(|w| !w.key.is_empty()).zip(sheet);
        let same = self.routes.len() == sheet.len()
            && keyed().zip(&self.routes).all(|((wire, points), old)| {
                old.key == wire.key
                    && old.revision == wire.revision
                    && (Rc::ptr_eq(&old.points, points) || same_route(&old.points, points))
            });
        if !same {
            bench_count(BenchCount::MarkerRoutes);
            self.routes = keyed()
                .map(|(wire, points)| SheetRoute::new(wire.key.clone(), wire.revision, points.clone()))
                .collect();
            self.plans.clear();
        }
    }

    /// Whether these routes are exactly `wires`' keyed wires: only then do
    /// they hold every obstacle a received marker must avoid.
    fn covers(&self, wires: &[Wire]) -> bool {
        let mut keyed = wires.iter().filter(|w| !w.key.is_empty());
        self.routes.iter().all(|r| keyed.next().is_some_and(|w| w.key == r.key && w.revision == r.revision))
            && keyed.next().is_none()
    }

    /// The sheet-space received marker for `key` at `scale`. A new plan
    /// reads only the routes whose bounds may reach this input
    /// ([`geo::MarkerRegion`]); the direct solve below the plan
    /// range reads them all.
    fn arrival(&mut self, key: &str, revision: u64, scale: f32) -> Option<Vec2> {
        // sync drops all plans on a route change. A hit needs no route scan.
        if scale >= PLAN_MIN_SCALE
            && let Some((saved, plan)) = self.plans.get(key)
            && *saved == revision
        {
            return Some(plan.at_scale(scale));
        }
        let route = self.routes.iter().find(|r| r.key == key && r.revision == Some(revision))?;
        fn path(r: &SheetRoute) -> (&str, &[Vec2]) {
            (r.key.as_str(), &r.points)
        }
        if scale < PLAN_MIN_SCALE {
            let paths = self.routes.iter().map(path);
            return Some(geo::arrival_marker_at_scale(key, &route.points, paths, |p: &Vec2| *p, scale));
        }
        bench_count(BenchCount::MarkerPlan);
        let region = route.points.last().map(|&input| {
            let mut region = geo::MarkerRegion::for_input(input);
            for sibling in &self.routes {
                region.include_route(input, &sibling.points);
            }
            region
        });
        let near = self.routes.iter().filter(|r| {
            region.is_none_or(|area| area.may_intersect(r.bounds[0], r.bounds[1]))
        });
        let plan = geo::ArrivalMarkerPlan::new(key, &route.points, near.map(path), |p: &Vec2| *p);
        let at = plan.at_scale(scale);
        self.plans.insert(key.to_owned(), (revision, plan));
        Some(at)
    }
}

/// Match waiting groups in display order. The route index excludes unkeyed
/// stems, just like the sheet geometry used while sliding. Large queues reuse
/// one lookup table across the frame instead of walking every wire per group.
fn waiting_wires<'a>(
    wires: &'a [Wire],
    groups: &'a [Waiting],
) -> impl Iterator<Item = (&'a Waiting, usize, &'a Wire)> {
    let keyed = move || wires.iter().filter(|wire| !wire.key.is_empty()).enumerate();
    // At 100 wires / 50 groups the scan still wins the release benchmark.
    let index = (groups.len() >= 64 && wires.len() >= 128).then(|| {
        let mut index = std::collections::HashMap::with_capacity(wires.len());
        for (slot, wire) in keyed() {
            if !wire.is_reconnect_lifted()
                && let Some(revision) = wire.revision
            {
                index.entry((wire.key.as_str(), revision)).or_insert((slot, wire));
            }
        }
        index
    });
    groups.iter().filter_map(move |group| {
        let (slot, wire) = match &index {
            Some(index) => *index.get(&(group.edge.as_str(), group.edge_revision))?,
            None => keyed().find(|(_, wire)| {
                !wire.is_reconnect_lifted()
                    && wire.key == group.edge
                    && wire.revision == Some(group.edge_revision)
            })?,
        };
        Some((group, slot, wire))
    })
}

/// Queue-indicator placement shared by the live [`Diagram`] and
/// [`TransitionSnapshot`]: a received marker comes from `plans` when they
/// cover `wires`, projected through `origin` and `scale` as the wires were;
/// otherwise [`queue_marker`] solves it on the projected wires.
fn place_marker(plans: &mut MarkerPlans, covered: bool, wires: &[Wire], wire: &Wire, received: bool, origin: [f32; 2], scale: f32) -> (Pos, f32) {
    if received
        && covered
        && scale.is_finite()
        && scale > 0.
        && let Some(revision) = wire.revision
        && let Some(at) = plans.arrival(&wire.key, revision, scale)
    {
        return (point((at.x - origin[0]) * scale, (at.y - origin[1]) * scale), reveal::INPUT);
    }
    queue_marker(wires, wire, received, scale)
}

/// `points`, a route laid out between two panes, as drawn while the tiles
/// slide: ending on `ends`, where its sockets are drawn.
fn shown_route(slide: &TileSlide, points: &[Vec2], ends: [Vec2; 2]) -> Rc<[Vec2]> {
    let mut shown: Rc<[Vec2]> = points.into();
    slide.route(Rc::get_mut(&mut shown).expect("a new route"), ends.map(|end| end.to_array()));
    shown
}

/// A mark on the laid-out `route`, as [`shown_route`] draws that route
/// ([`TileSlide::route_mark`]).
fn shown_mark(slide: &TileSlide, route: &[Vec2], ends: [Vec2; 2], mark: Vec2) -> Vec2 {
    Vec2::from(slide.route_mark(route, ends.map(|end| end.to_array()), mark.to_array()))
}

/// A reroute handle's sheet position for routing. At rest it is the stored
/// point (with any shared-move offset), so pans and zooms never send it
/// through the screen and back; the dragged handle follows the finger.
fn handle_sheet(stored: [f32; 2], dragged: Option<Pos>, workspace: impl Fn(Pos) -> [f32; 2]) -> Pos {
    let [x, y] = dragged.map_or(stored, workspace);
    point(x, y)
}

/// A socket's sheet-space center on `rect`, avoiding a `project -> workspace`
/// round-trip whose `f32` error exceeds `AutomaticRoute`'s tolerance at low zoom.
fn socket_sheet(rect: [f32; 4], output: bool, index: usize, count: usize, sheet_pitch: f32, compact: bool) -> Vec2 {
    let [x, y] = socket_anchor(rect, output);
    Vec2::new(x, y + geo::port_offset(index, count, sheet_pitch, compact))
}

/// Sheet-space route endpoints and return-wire floor for one edge. Compact
/// bundles end at the target pane's midpoint regardless of target port.
fn route_sheet_bounds(
    from: Vec2,
    to: Vec2,
    bundled: bool,
    from_rect: Option<[f32; 4]>,
    to_rect: Option<[f32; 4]>,
) -> ([Vec2; 2], f32) {
    let to = if bundled && let Some(laid) = to_rect {
        Vec2::from(socket_anchor(laid, false))
    } else {
        to
    };
    let floor = [from_rect, to_rect]
        .into_iter()
        .flatten()
        .map(|rect| rect[1] + rect[3])
        .fold(from.y.max(to.y), f32::max);
    ([from, to], floor)
}

/// Collect live edge keys (for `auto_routes` retention) and lane-planner inputs
/// (edges without authored reroutes) for the current tab.
///
/// Compact nodes hide authored reroutes and cache an automatic bundle route
/// under the edge key, so cache retention tracks every live edge rather than
/// only keys sent to `ReturnLanePlan`.
fn prepare_automatic_wires(
    edges: &[Edge],
    routes: &BTreeMap<String, Vec<String>>,
    endpoints: impl Fn(&Edge) -> Option<(usize, usize)>,
    resting: &[Vec2],
    resting_bottom: impl Fn(&str) -> f32,
) -> (std::collections::BTreeSet<String>, Vec<wire_lanes::Wire>) {
    let mut live = std::collections::BTreeSet::new();
    let wires = edges
        .iter()
        .filter_map(|e| {
            let (a, b) = endpoints(e)?;
            let key = e.key();
            live.insert(key.clone());
            routes.get(&key).is_none_or(|r| r.is_empty()).then(|| wire_lanes::Wire {
                key,
                source: resting[a],
                target: resting[b],
                bottom: resting_bottom(&e.from)
                    .max(resting_bottom(&e.to))
                    .max(resting[a].y)
                    .max(resting[b].y),
            })
        })
        .collect();
    (live, wires)
}

pub(crate) struct Diagram {
    strokes: Vec<Stroke>,
    sockets: Vec<Socket>,
    /// Nodes whose ports do not fit their pane at this zoom.
    compact: std::collections::BTreeSet<String>,
    wires: Vec<Wire>,
    /// Screen-space drag overlays never participate in delivery or route history.
    previews: Vec<Wire>,
    /// `visual_segments`: what cut gestures cross.
    hops: Vec<Hop>,
    handles: BTreeMap<String, Pos>,
    /// Queue indicators: edge key, position, the group.
    indicators: Vec<(String, Pos, Waiting)>,
    /// The drag target ring: center, color, stroke width.
    ring: Option<(Pos, Rgba, f32)>,
    origin: Pos,
    scale: Pos,
}

impl Diagram {
    fn empty(area: [f32; 4], (scale, x, y): (f32, f32, f32)) -> Self {
        Self {
            strokes: vec![],
            sockets: vec![],
            compact: Default::default(),
            wires: vec![],
            hops: vec![],
            handles: BTreeMap::new(),
            indicators: vec![],
            previews: vec![], ring: None,
            origin: point(area[0] - x / scale, area[1] - y / scale),
            scale: point(scale, scale),
        }
    }

    fn project(&self, p: [f32; 2]) -> Pos {
        point(
            (p[0] - self.origin.x) * self.scale.x,
            (p[1] - self.origin.y) * self.scale.y,
        )
    }
    fn workspace(&self, p: Pos) -> [f32; 2] {
        [
            p.x / self.scale.x + self.origin.x,
            p.y / self.scale.y + self.origin.y,
        ]
    }
    /// Enlarged touch targets can overlap. Pick the closest visible socket.
    fn pressed_socket(&self, p: Pos) -> Option<&Socket> {
        self.sockets.iter()
            .filter(|s| s.shown && !s.covered && s.contains(p))
            .min_by(|a, b| distance(a.center, p).total_cmp(&distance(b.center, p)))
            .map(|s| s.pressed_port(&self.sockets, p.y))
    }

    /// The nearest socket of one direction within reach of `p`.
    fn socket(&self, p: Pos, output: bool, exclude_node: Option<&str>) -> Option<&Socket> {
        let candidates = self.sockets.iter()
            .filter(|s| s.shown && !s.covered && s.output == output && Some(s.node.as_str()) != exclude_node)
            .map(|s| (s, vec2(s.center)));
        geo::nearest_socket(vec2(p), candidates)
    }
    fn wire(&self, key: &str) -> Option<&Wire> {
        self.wires.iter().find(|w| w.key == key)
    }
    /// Both the live canvas and transition snapshot must follow the original
    /// wire. Only a rejection can use its last painted path after disconnect.
    fn pulse_route(&self, pulse: &Pulse, tab: u64, routes: &PulseRoutes) -> Option<(Vec<Pos>, Rgba, bool)> {
        if let Some(wire) = self.wire(&pulse.edge).filter(|w| w.revision == Some(pulse.edge_revision)) {
            return Some((wire.points.clone(), wire.source, false));
        }
        if !pulse.failed {
            return None;
        }
        let (owner, route) = routes.get(&(pulse.edge.clone(), pulse.edge_revision))?;
        (*owner == tab).then(|| (route.iter().map(|&p| self.project(p)).collect(), default_color(true), true))
    }

    fn indicator(&self, p: Pos) -> Option<&str> {
        self.indicators
            .iter()
            .filter(|(_, at, _)| distance(*at, p) < 10.)
            .min_by(|a, b| distance(a.1, p).total_cmp(&distance(b.1, p)))
            .map(|(key, _, _)| key.as_str())
    }

    /// Queue indicator hit for a left press at `p`. Indicators paint behind
    /// panes, so a press over a pane belongs to the pane instead.
    fn clicked_indicator(&self, p: Pos, modifiers: &Modifiers, over_pane: bool) -> Option<&str> {
        (!over_pane && opens_queue_indicator(modifiers))
            .then(|| self.indicator(p))
            .flatten()
    }

    /// Wire key to highlight and hint for a pointer at `p`. Wires and queue
    /// indicators paint behind panes, so panes and active drags suppress them;
    /// unobstructed indicators still take priority over overlapping socket hit boxes.
    fn hovered_wire(&self, p: Pos, pressed: bool, over_pane: bool) -> Option<&str> {
        if pressed || over_pane {
            None
        } else if let Some(key) = self.indicator(p) {
            Some(key)
        } else if self.sockets.iter().any(|s| s.shown && !s.covered && s.contains(p)) {
            None
        } else {
            self.nearest_segment(p).map(|(key, _)| key)
        }
    }
    /// `cut_links` intersections, collected before any change: the first
    /// crossing of each on-screen segment, in workspace coordinates.
    fn crossings(&self, path: &[Pos], size: Pos) -> Vec<topology::Cut> {
        let mut cuts = Vec::new();
        for hop in &self.hops {
            let (Some(first), Some(last)) = (hop.points.first(), hop.points.last()) else { continue };
            if topology::segment_dim(vec2(*first), vec2(*last), vec2(size)) < geo::SEGMENT_DIM_ACTIVE_THRESHOLD {
                continue;
            }
            let crossing = path.windows(2).take(CUT_POINTS - 1).find_map(|cut| {
                hop.points.windows(2).find_map(|wire| {
                    geo::intersection(vec2(cut[0]), vec2(cut[1]), vec2(wire[0]), vec2(wire[1]))
                })
            });
            if let Some(at) = crossing {
                cuts.push(topology::Cut { segment: hop.segment.clone(), position: self.workspace(pos(at)) });
            }
        }
        cuts
    }

    /// `pick_input`: the last candidate wire whose polyline passes within
    /// `sqrt(12.5)` screen points of `p`.
    fn pick_candidate(&self, wires: &[Edge], p: Pos) -> Option<String> {
        let mut found = None;
        for edge in wires {
            let key = edge.key();
            if let Some(wire) = self.wire(&key)
                && wire.points.windows(2).any(|s| {
                    let d = geo::distance_to_segment(vec2(p), vec2(s[0]), vec2(s[1]));
                    d * d < 12.5
                })
            {
                found = Some(key);
            }
        }
        found
    }

    /// The wire under `p` and the hop (between reroute handles) it hit.
    fn nearest_segment(&self, p: Pos) -> Option<(&str, usize)> {
        self.nearest_segment_within(p, WIRE_REACH)
    }

    fn menu_segment(&self, p: Pos, touch: bool) -> Option<(&str, usize)> {
        self.nearest_segment_within(p, if touch { 24. } else { WIRE_REACH })
    }

    /// The wire within `reach` of `p` (GraphWorkspaceTools.hit_wire).
    fn nearest_segment_within(&self, p: Pos, reach: f32) -> Option<(&str, usize)> {
        self.wires
            .iter()
            .filter(|w| !w.key.is_empty())
            .flat_map(|w| {
                w.points.windows(2).enumerate().map(move |(i, s)| {
                    (
                        w.key.as_str(),
                        w.hops.partition_point(|&start| start <= i).saturating_sub(1),
                        geo::distance_to_segment(vec2(p), vec2(s[0]), vec2(s[1])),
                    )
                })
            })
            .filter(|(_, _, d)| *d < reach)
            .min_by(|a, b| a.2.total_cmp(&b.2))
            .map(|(k, i, _)| (k, i))
    }
}
/// GraphWorkspaceTools._input: only a plain left press opens a queue
/// indicator's inspector. Ctrl or Alt over its socket reconnects the wires,
/// and Shift selects.
fn opens_queue_indicator(m: &Modifiers) -> bool {
    !(m.shift || m.control || m.alt || m.platform)
}

fn segment_available(p: Pos, mods: Modifiers, touch: bool, bands: &[[f32; 4]]) -> bool {
    mods == Modifiers::default() && (touch || !bands.iter().any(|&[x, y, w, h]| {
        p.x >= x && p.x < x + w && p.y >= y && p.y < y + h
    }))
}

fn distance(a: Pos, b: Pos) -> f32 {
    (a.x - b.x).hypot(a.y - b.y)
}
/// A wire between the two panes, either way, stands in for their ownership
/// link. A muted wire is still drawn, so it counts.
fn wired(edges: &[Edge], owner: &str, child: &str) -> bool {
    edges.iter().any(|e| (e.from == owner && e.to == child) || (e.to == owner && e.from == child))
}

/// The server's default socket colors, which Graffitty reads the same
/// way.
fn default_color(output: bool) -> Rgba {
    Rgba::try_from(if output { OUTPUT_COLOR } else { INPUT_COLOR }).expect("static socket color")
}
fn color(p: &Port, output: bool) -> Rgba {
    Rgba::try_from(p.color.as_str()).unwrap_or_else(|_| default_color(output))
}
/// A wire's color: its output socket's, grey when paused.
fn wire_color(source: Rgba, pattern: Pattern) -> Rgba {
    if pattern == Pattern::Dotted { rgb(PAUSED) } else { source }
}
/// Same line style and ink as the canvas, at the size of a panel swatch.
pub(super) fn panel_wire_sample(edge: &Edge, port: Option<&Port>, now: f64) -> (Rgba, usize, f32) {
    let pattern = wire_pattern(edge, port.and_then(|p| p.line_style), now);
    let source = port.map_or_else(|| default_color(true), |p| color(p, true));
    let (count, length) = match pattern {
        Pattern::Dotted => (9, 2.),
        Pattern::Dashed => (4, 7.),
        Pattern::Solid => (1, 40.),
    };
    (wire_color(source, pattern), count, length)
}

fn alpha(color: Rgba, a: f32) -> Rgba {
    Rgba { a: color.a * a, ..color }
}
/// The key the shared inspector uses for hints.
fn hint_key(edge: &Edge) -> String {
    format!("{}/{}>{}/{}", edge.from, edge.from_port, edge.to, edge.to_port)
}

thread_local! {
    /// Keep the resting route across camera moves and typing zoom.
    static ROUTES: std::cell::RefCell<BTreeMap<(u64, String), graffitty_scene_core::ownership::Route>> = Default::default();
}

fn ownership_points(
    window_id: u64,
    child: &str,
    owner: &str,
    resting: [[f32; 4]; 2],
    visual: [[f32; 4]; 2],
    visible: [f32; 4],
    scale: f32,
) -> Vec<Pos> {
    ROUTES.with_borrow_mut(|routes| {
        routes.entry((window_id, child.to_owned())).or_default()
            .sample(owner, resting, visual, visible)
            .iter()
            .map(|p| point((p.x - visible[0]) * scale, (p.y - visible[1]) * scale))
            .collect()
    })
}

#[cfg(test)]
use graffitty_scene_core::ownership::ownership_path;

/// Affine screen-space zoom (`offset + p * scale`) accumulated by
/// `TransitionSnapshot::zoomed` so `Rc`-shared sockets, pulses and ownership
/// paths avoid per-frame clones and vector reallocations.
#[derive(Clone, Copy, Debug, PartialEq)]
struct ZoomTransform {
    offset: [f32; 2],
    scale: f32,
}

impl Default for ZoomTransform {
    fn default() -> Self {
        Self { offset: [0., 0.], scale: 1. }
    }
}

impl ZoomTransform {
    #[inline]
    fn is_identity(self) -> bool {
        self.scale == 1. && self.offset == [0., 0.]
    }

    #[inline]
    fn compose(self, center: [f32; 2], ratio: f32) -> Self {
        if ratio == 1. {
            return self;
        }
        Self {
            offset: [
                center[0] + (self.offset[0] - center[0]) * ratio,
                center[1] + (self.offset[1] - center[1]) * ratio,
            ],
            scale: self.scale * ratio,
        }
    }

    #[inline]
    fn apply(self, p: Pos) -> Pos {
        if self.is_identity() {
            return p;
        }
        point(self.offset[0] + p.x * self.scale, self.offset[1] + p.y * self.scale)
    }
}

/// Copy a drawn diagram's `Wire` for a `TransitionSnapshot`, dropping `hops` and compacting
/// `bundle` strings (snapshots never hit-test hops or read bundle names, only
/// `bundle.is_none()`).
fn clone_wire_for_snapshot(w: &Wire) -> Wire {
    Wire {
        key: w.key.clone(),
        revision: w.revision,
        points: w.points.clone(),
        color: w.color,
        source: w.source,
        pattern: w.pattern,
        width: w.width,
        unit: w.unit,
        arrow: w.arrow,
        hops: Vec::new(),
        bundle: w.bundle.as_ref().map(|_| String::new()),
        paint: w.paint.clone(),
        dim_offscreen: w.dim_offscreen,
        reveal_span: w.reveal_span,
    }
}

/// Project one snapshot `Wire` through `place` and `ratio` without an
/// intermediate `Wire::clone` of `points`, `hops` or `bundle`.
fn zoomed_wire(w: &Wire, place: impl Fn(Pos) -> Pos, ratio: f32) -> Wire {
    let paint = match &w.paint {
        WirePaint::Line => WirePaint::Line,
        WirePaint::ArrowOnly => WirePaint::ArrowOnly,
        WirePaint::Hidden => WirePaint::Hidden,
        WirePaint::Bundle { styles, unit, sheet } => WirePaint::Bundle {
            styles: styles.clone(),
            unit: unit * ratio,
            sheet: sheet.clone(),
        },
    };
    Wire {
        key: w.key.clone(),
        revision: w.revision,
        points: w.points.iter().map(|&p| place(p)).collect(),
        color: w.color,
        source: w.source,
        pattern: w.pattern,
        width: w.width * ratio,
        unit: w.unit * ratio,
        arrow: w.arrow.map(|a| a * ratio),
        hops: Vec::new(),
        bundle: w.bundle.as_ref().map(|_| String::new()),
        paint,
        dim_offscreen: w.dim_offscreen,
        reveal_span: w.reveal_span,
    }
}

/// Static snapshot of a tab's graph wires, message markers, ownership links and
/// visible sockets for Push/Pull tab transitions.
#[derive(Default)]
pub(crate) struct TransitionSnapshot {
    strokes: Rc<[Stroke]>,
    stroke_origin: [f32; 2],
    stroke_zoom: f32,
    /// Captured once by `snapshot_wires` and shared by clones and ratio-1
    /// zooms; a real zoom collects its own copy (`zoomed_wire`) into a new
    /// `Rc` without reallocating the `Vec`.
    wires: Rc<Vec<Wire>>,
    /// Queue indicators and their share of the wire from its output.
    indicators: Vec<(Pos, Rc<Waiting>, f32)>,
    /// Geometry/zoom/pan and waiting-list fingerprint when `indicators` was
    /// last computed.
    indicator_stamp: Option<u64>,
    /// The tab's marker plans at capture, shared by `zoomed` copies.
    plans: Rc<std::cell::RefCell<MarkerPlans>>,
    blink: f32,
    pulses: Rc<[(Vec<Pos>, f32, PulseMarker, Rgba, bool, f32)]>,
    ownership: Rc<[Vec<Pos>]>,
    ownership_scale: f32,
    sockets: Rc<[(Pos, Rgba)]>,
    socket_radius: f32,
    /// Accumulated zoom for `Rc`-shared sockets, pulses and ownership paths.
    view_zoom: ZoomTransform,
}

impl Clone for TransitionSnapshot {
    fn clone(&self) -> Self {
        Self {
            strokes: self.strokes.clone(),
            stroke_origin: self.stroke_origin,
            stroke_zoom: self.stroke_zoom,
            wires: Rc::clone(&self.wires),
            indicators: self.indicators.clone(),
            indicator_stamp: self.indicator_stamp,
            plans: self.plans.clone(),
            blink: self.blink,
            pulses: self.pulses.clone(),
            ownership: self.ownership.clone(),
            ownership_scale: self.ownership_scale,
            sockets: self.sockets.clone(),
            socket_radius: self.socket_radius,
            view_zoom: self.view_zoom,
        }
    }
}

impl TransitionSnapshot {
    #[cfg(test)]
    pub(crate) fn fixture_socket(at: [f32; 2]) -> Self {
        Self {
            sockets: Rc::from([(point(at[0], at[1]), rgb(0x80bdff))]),
            socket_radius: 4.,
            ..Default::default()
        }
    }

    #[cfg(test)]
    pub(crate) fn fixture_indicator(at: [f32; 2], received: bool) -> Self {
        Self {
            indicators: vec![(
                point(at[0], at[1]),
                Rc::new(Waiting {
                    edge: "t1>t2".into(),
                    edge_revision: 1,
                    received,
                    failed: false,
                    ids: std::collections::BTreeSet::new(),
                }),
                reveal::queue(received, 100.),
            )],
            ..Default::default()
        }
    }

    #[cfg(test)]
    pub(crate) fn fixture_route(
        origin: [f32; 2],
        zoom: f32,
        sheet_endpoints: [[f32; 2]; 2],
        waiting: Option<bool>,
    ) -> Self {
        let project = |p: [f32; 2]| point((p[0] - origin[0]) * zoom, (p[1] - origin[1]) * zoom);
        let [a, b] = sheet_endpoints;
        let strokes = wire_gpu::pack(
            &[Vec2::from(a), Vec2::from(b)],
            None,
            [0.54, 0.87, 0.74, 1.],
            1.5,
            0,
        );
        let p0 = project(a);
        let p1 = project(b);
        let length = Vec2::new(p1.x - p0.x, p1.y - p0.y).length();
        let indicators = waiting
            .map(|received| {
                let at = if received { p1 } else { p0 };
                (
                    at,
                    Rc::new(Waiting {
                        edge: "t1>t2".into(),
                        edge_revision: 1,
                        received,
                        failed: false,
                        ids: std::collections::BTreeSet::new(),
                    }),
                    reveal::queue(received, length),
                )
            })
            .into_iter()
            .collect();
        Self {
            strokes: strokes.into(),
            stroke_origin: origin,
            stroke_zoom: zoom,
            wires: Rc::new(vec![Wire {
                key: "t1>t2".into(),
                revision: Some(1),
                points: vec![p0, p1],
                color: rgb(0x89ddbd),
                source: rgb(0x89ddbd),
                pattern: Pattern::Solid,
                width: 1.5,
                unit: zoom.max(1.),
                arrow: Some(1.),
                hops: vec![0],
                bundle: None,
                paint: WirePaint::Line,
                dim_offscreen: false,
                reveal_span: [0., 1.],
            }]),
            indicators,
            ..Default::default()
        }
    }

    #[cfg(test)]
    pub(crate) fn wire_endpoints(&self) -> Option<([f32; 2], [f32; 2])> {
        let wire = self.wires.first()?;
        let (&first, &last) = (wire.points.first()?, wire.points.last()?);
        Some(([first.x, first.y], [last.x, last.y]))
    }

    #[cfg(test)]
    pub(crate) fn stroke_screen_point(&self, sheet: [f32; 2]) -> [f32; 2] {
        [
            (sheet[0] - self.stroke_origin[0]) * self.stroke_zoom,
            (sheet[1] - self.stroke_origin[1]) * self.stroke_zoom,
        ]
    }

    #[cfg(test)]
    pub(crate) fn visible_indicator_count(&self, connected: f32) -> usize {
        self.indicators_on(connected).count()
    }


    #[cfg(test)]
    pub(crate) fn strokes_ptr(&self) -> *const Stroke {
        self.strokes.as_ptr()
    }

    /// Fingerprint of the retained wire geometry, zoom and pan that place
    /// queue indicators, and of each waiting group's `(edge, edge_revision,
    /// received)` in order (zero allocations, no global cache).
    fn indicator_geometry_stamp(&self, waiting_list: &[Waiting]) -> u64 {
        const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
        const PRIME: u64 = 0x0000_0100_0000_01b3;
        let mut hash = OFFSET;
        let mut mix = |value: u64| {
            hash ^= value;
            hash = hash.wrapping_mul(PRIME);
        };
        fn mix_key(mix: &mut impl FnMut(u64), key: &str) {
            mix(key.len() as u64);
            for chunk in key.as_bytes().chunks(8) {
                let mut buf = [0u8; 8];
                buf[..chunk.len()].copy_from_slice(chunk);
                mix(u64::from_le_bytes(buf));
            }
        }
        mix(self.stroke_origin[0].to_bits() as u64);
        mix(self.stroke_origin[1].to_bits() as u64);
        mix(self.stroke_zoom.to_bits() as u64);
        mix(waiting_list.len() as u64);
        for waiting in waiting_list {
            mix_key(&mut mix, &waiting.edge);
            mix(waiting.edge_revision);
            mix(u64::from(waiting.received));
        }
        mix(self.wires.len() as u64);
        for wire in self.wires.iter() {
            mix_key(&mut mix, &wire.key);
            mix(u64::from(wire.revision.is_some()));
            mix(wire.revision.unwrap_or(0));
            mix(wire.points.len() as u64);
            for p in &wire.points {
                mix((p.x.to_bits() as u64) | ((p.y.to_bits() as u64) << 32));
            }
        }
        hash
    }

    /// Recompute only dynamic queue-indicator markers and blink phase against
    /// this snapshot's retained wire geometry (never rebuilding routes/strokes).
    ///
    /// Reuses retained `(Pos, reveal_fraction)` entries across blink/progress
    /// frames when wire geometry, zoom/pan and the waiting `(edge,
    /// edge_revision, received)` sequence are unchanged, while always
    /// refreshing `blink` and `Waiting` metadata (`failed`, `ids`). A waiting
    /// group whose wire is not in this snapshot keeps reuse working.
    pub(crate) fn refresh_waiting(&mut self, waiting_list: &[Waiting], blink: f32) {
        self.blink = blink;
        if waiting_list.is_empty() {
            self.indicators.clear();
            self.indicator_stamp = None;
            return;
        }
        let stamp = self.indicator_geometry_stamp(waiting_list);
        if self.indicator_stamp == Some(stamp) {
            // `indicators` holds the placed groups in waiting order.
            let mut placed = self.indicators.iter_mut().peekable();
            for incoming in waiting_list {
                if let Some((_, stored, _)) = placed.next_if(|(_, old, _)| {
                    old.edge == incoming.edge
                        && old.edge_revision == incoming.edge_revision
                        && old.received == incoming.received
                }) {
                    // Blink updates usually leave the event set untouched.
                    if stored.failed != incoming.failed || stored.ids != incoming.ids {
                        let stored = Rc::make_mut(stored);
                        stored.failed = incoming.failed;
                        if stored.ids != incoming.ids {
                            stored.ids.clone_from(&incoming.ids);
                        }
                    }
                }
            }
            return;
        }
        self.indicators.clear();
        let scale = marker_scale(self.stroke_zoom);
        let mut plans = self.plans.borrow_mut();
        let covered = plans.covers(&self.wires);
        for (waiting, _, w) in waiting_wires(&self.wires, waiting_list) {
            let (at, fraction) = place_marker(&mut plans, covered, &self.wires, w, waiting.received, self.stroke_origin, scale);
            self.indicators.push((at, Rc::new(waiting.clone()), fraction));
        }
        drop(plans);
        self.indicator_stamp = Some(stamp);
    }

    /// Queue indicators on the drawn part of their wires.
    fn indicators_on(&self, connected: f32) -> impl Iterator<Item = (&Pos, &Waiting)> {
        self.indicators.iter().filter(move |i| reveal::shows(i.2, connected)).map(|(at, w, _)| (at, w.as_ref()))
    }

    /// Visible socket dots placed through the snapshot's accumulated zoom.
    fn socket_dots(&self) -> impl Iterator<Item = (Pos, Rgba)> + '_ {
        let zoom = self.view_zoom;
        self.sockets.iter().map(move |&(center, color)| (zoom.apply(center), color))
    }

    #[cfg(test)]
    fn zoomed_pulse(&self, index: usize) -> Option<(Vec<Pos>, f32, &PulseMarker, Rgba, bool, f32)> {
        let (points, total, marker, color, detached, unit) = self.pulses.get(index)?;
        let zoom = self.view_zoom;
        Some((
            points.iter().map(|&p| zoom.apply(p)).collect(),
            *total * zoom.scale,
            marker,
            *color,
            *detached,
            *unit * zoom.scale,
        ))
    }

    /// terminal-bench: one identity for a tab's graph and its zoomed copies
    /// (they share the stroke geometry), to match its paint with its layer.
    #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
    pub(crate) fn bench_id(&self) -> usize {
        Rc::as_ptr(&self.strokes) as *const () as usize
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.wires.is_empty()
            && self.indicators.is_empty()
            && self.pulses.is_empty()
            && self.ownership.is_empty()
            && self.sockets.is_empty()
    }

    /// Screen-space bounding boxes of captured visible sockets in window pixels,
    /// used during Fly Away departure capture so socket quads are excluded from
    /// shrinking pane crops and painted separately at `z = +1`.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn socket_bounds(&self, origin: [f32; 2]) -> Vec<[f32; 4]> {
        let r = (self.socket_radius + 3.).max(6.);
        self.socket_dots()
            .map(|(center, _)| [origin[0] + center.x - r, origin[1] + center.y - r, r * 2., r * 2.])
            .collect()
    }

    /// Screen-space bounding boxes (window pixels) of every non-Path graph quad
    /// (sockets, queue indicators, pulse trail/icon marks, ownership link dots)
    /// so Fly Away departure excludes them from frozen pane/border crops and
    /// clips/fades them strictly through `TransitionSnapshot`.
    pub(crate) fn chrome_excluded_bounds(&self, origin: [f32; 2]) -> Vec<[f32; 4]> {
        let mut out = self.socket_bounds(origin);
        let box_at = |at: Pos, r: f32| [origin[0] + at.x - r, origin[1] + at.y - r, r * 2., r * 2.];
        // Queue indicator disc (r 6.5) + 1px ring outer radius 7.0 -> 9.0 margin.
        for (at, _, _) in &self.indicators {
            out.push(box_at(*at, 9.));
        }
        // Pulse trail discs (max r 3.2) and head icons.
        let zoom = self.view_zoom;
        let mut zoomed_points = Vec::new();
        for (points, total, marker, _, _, _) in self.pulses.iter() {
            let total = *total * zoom.scale;
            if points.len() < 2 || total <= 0. {
                continue;
            }
            let frame = marker.pulse.paint_frame(total);
            let pts: &[Pos] = if zoom.is_identity() {
                points
            } else {
                zoomed_points.clear();
                zoomed_points.extend(points.iter().map(|&p| zoom.apply(p)));
                &zoomed_points
            };
            let path = MeasuredPath::new(pts);
            if marker.symbol(frame).is_some() && frame.distance <= total {
                let r = (12. * self.stroke_zoom.max(1.)).max(10.);
                out.push(box_at(path.at(frame.distance), r));
            } else if !frame.receipt && !marker.pulse.failed {
                for i in 0..4 {
                    let distance = frame.distance - i as f32 * 7.;
                    if (0. ..=total).contains(&distance) {
                        out.push(box_at(path.at(distance), 5.));
                    }
                }
            }
        }
        // Ownership link endpoint discs (outer r 4 * scale).
        let owner_r = (4. * self.ownership_scale.max(0.01) + 2.).max(6.);
        for path in self.ownership.iter() {
            if let (Some(&first), Some(&last)) = (path.first(), path.last()) {
                out.push(box_at(zoom.apply(first), owner_r));
                out.push(box_at(zoom.apply(last), owner_r));
            }
        }
        out
    }

    /// Scales every captured screen point around `center` by `ratio` (macOS
    /// Push/Pull, which zooms projections directly instead of a layer texture).
    pub(crate) fn zoomed(&self, center: [f32; 2], ratio: f32) -> Self {
        if ratio == 1. {
            return self.clone();
        }
        let place = |p: Pos| point(center[0] + (p.x - center[0]) * ratio, center[1] + (p.y - center[1]) * ratio);
        Self {
            strokes: self.strokes.clone(),
            // Keep (world - origin) * zoom aligned with the pane transform.
            stroke_origin: if self.stroke_zoom > 0. && ratio > 0. {
                std::array::from_fn(|i| self.stroke_origin[i] + center[i] * (1. - 1. / ratio) / self.stroke_zoom)
            } else { self.stroke_origin },
            stroke_zoom: self.stroke_zoom * ratio,
            wires: Rc::new(self.wires.iter().map(|w| zoomed_wire(w, place, ratio)).collect()),
            indicators: self.indicators.iter().map(|(at, w, f)| (place(*at), Rc::clone(w), *f)).collect(),
            indicator_stamp: None,
            plans: self.plans.clone(),
            blink: self.blink,
            pulses: self.pulses.clone(),
            ownership: self.ownership.clone(),
            ownership_scale: self.ownership_scale * ratio,
            sockets: self.sockets.clone(),
            socket_radius: self.socket_radius * ratio,
            view_zoom: self.view_zoom.compose(center, ratio),
        }
    }
}

/// `d`'s shown sockets as a transition snapshot draws them.
fn snapshot_sockets(snapshot: &mut TransitionSnapshot, d: &Diagram) {
    let mut sockets = Vec::with_capacity(d.sockets.iter().filter(|s| s.shown).count());
    for s in d.sockets.iter().filter(|s| s.shown) {
        s.for_each_dot(|at, color| sockets.push((at, color)));
    }
    snapshot.sockets = sockets.into();
}

/// `d`'s queue markers and moving messages, as a transition snapshot draws them.
fn snapshot_flow(
    snapshot: &mut TransitionSnapshot, d: &Diagram, flow: &graffitty_client_core::graph_flow::Flow,
    graph: Option<&graffitty_protocol::graph::Snapshot>, tab: u64, routes: &PulseRoutes,
) {
    snapshot.blink = flow.blink;
    snapshot.indicators = d.indicators.iter().map(|(key, at, w)| {
        let fraction = if w.received {
            reveal::INPUT
        } else {
            reveal::queue(false, d.wire(key).map_or(0., |wire| length(&wire.points)))
        };
        (*at, Rc::new(w.clone()), fraction)
    }).collect();
    let unit = d.wires.first().map_or(2. * d.scale.x.max(0.25), |w| w.unit);
    let mut pulses = Vec::new();
    for pulse in &flow.pulses {
        let Some((points, source, detached)) = d.pulse_route(pulse, tab, routes) else { continue };
        let total = length(&points);
        if total > 0. {
            pulses.push((points, total, PulseMarker::capture(graph, pulse), source, detached, unit));
        }
    }
    if !pulses.is_empty() {
        snapshot.pulses = pulses.into();
    }
}

/// `d`'s GPU strokes and their projection, as a transition snapshot draws them.
fn snapshot_strokes(snapshot: &mut TransitionSnapshot, d: &Diagram) {
    snapshot.strokes = d.strokes.as_slice().into();
    snapshot.stroke_origin = [d.origin.x, d.origin.y];
    snapshot.stroke_zoom = d.scale.x;
}

/// A diagram's `wires` as a transition snapshot draws them: offscreen-dimmed
/// stems take their dim on this canvas.
fn snapshot_wires(snapshot: &mut TransitionSnapshot, mut wires: Vec<Wire>, canvas_size: Vec2) {
    for wire in &mut wires {
        wire.hops = Vec::new();
        if wire.bundle.is_some() {
            wire.bundle = Some(String::new());
        }
        if wire.dim_offscreen
            && let (Some(&first), Some(&last)) = (wire.points.first(), wire.points.last())
        {
            let dim = topology::segment_dim(vec2(first), vec2(last), canvas_size);
            wire.color = alpha(wire.color, dim);
            wire.dim_offscreen = false;
        }
    }
    snapshot.wires = Rc::new(wires);
}

fn skip_cpu_wire(gpu: bool, wire: &Wire) -> bool {
    gpu && wire.paint == WirePaint::Line && wire.arrow.is_some() && wire.bundle.is_none()
}

thread_local! {
    /// The drawn part of a transition's strokes, reused across frames.
    static REVEALED: std::cell::RefCell<Vec<Stroke>> = const { std::cell::RefCell::new(Vec::new()) };
    /// Scratch polyline points reused across wires in `paint_routes` and `paint_wire`.
    static PAINT_POINTS: std::cell::RefCell<Vec<Vec2>> = const { std::cell::RefCell::new(Vec::new()) };
    /// Scratch trimmed polyline points reused across CPU wires in `paint_wire`.
    static PAINT_SHOWN: std::cell::RefCell<Vec<Vec2>> = const { std::cell::RefCell::new(Vec::new()) };
    /// Scratch screen polyline points reused across covered CPU wires in `paint_line`.
    static PAINT_LINE: std::cell::RefCell<Vec<Pos>> = const { std::cell::RefCell::new(Vec::new()) };
    /// Scratch zoomed pulse polyline points reused across pulses in `paint_covered_wires`.
    static PULSE_POINTS: std::cell::RefCell<Vec<Pos>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn with_vec2_points<R>(src: &[Pos], f: impl FnOnce(&[Vec2]) -> R) -> R {
    let mut buf = PAINT_POINTS.take();
    buf.clear();
    buf.extend(src.iter().copied().map(vec2));
    let result = f(&buf);
    PAINT_POINTS.set(buf);
    result
}

/// `connected`: the share of each wire drawn from its output (`graph_reveal`).
/// Returns `(gpu_used, gpu_drawn_length)` where `gpu_drawn_length` is the total
/// sheet-unit arc length of the strokes submitted to the GPU wire pass.
/// `cover`: the panes painted over these strokes as they fade (`Cover`).
fn paint_routes(window: &mut Window, bounds: Bounds<Pixels>, strokes: &[Stroke],
    origin: [f32; 2], zoom: f32, wires: &[Wire], connected: f32, cover: &Cover) {
    let o = bounds.origin;
    let canvas_size = Vec2::new(
        f32::from(bounds.size.width),
        f32::from(bounds.size.height),
    );
    let gpu = {
        let mut prepared = REVEALED.take();
        if connected < 1. {
            reveal::strokes(strokes, connected, &mut prepared);
        } else {
            prepared.clear();
            prepared.extend_from_slice(strokes);
        }
        // Keep wire-contiguous order in `Diagram`/`TransitionSnapshot` for
        // `reveal::strokes`, and partition curves before straights for the GPU pass.
        prepared.sort_by_key(|stroke| stroke[3][3] < 0.);
        let gpu = super::stroke::paint(window, bounds, &prepared, origin, zoom, cover);
        if gpu {
            bench_add(BenchCount::GpuStrokes, prepared.len() as u64);
        }
        REVEALED.set(prepared);
        gpu
    };
    // Compact bundle ribbons go to GPU layers in painter order
    // (`ribbon_layer`); everything else paints here on the CPU.
    let mut ribbons = ribbon_layer::RibbonLayers::new(window, connected, cover);
    for wire in wires {
        if skip_cpu_wire(gpu, wire) {
            if reveal::shows(reveal::ARROW, connected) {
                ribbons.before_cpu(window, wire, bounds, origin, zoom);
                with_vec2_points(&wire.points, |points| {
                    paint_arrow(window, o, points, wire.arrow, wire.color, cover);
                });
            }
            continue;
        }
        let dim = if wire.dim_offscreen
            && let (Some(&first), Some(&last)) = (wire.points.first(), wire.points.last())
        {
            topology::segment_dim(vec2(first), vec2(last), canvas_size)
        } else {
            1.
        };
        if ribbons.take(wire, dim, zoom) {
            continue;
        }
        ribbons.before_cpu(window, wire, bounds, origin, zoom);
        bench_count(BenchCount::CpuWires);
        paint_wire(window, o, wire, dim, connected, cover);
    }
    ribbons.flush(window, bounds, origin, zoom);
}

/// Paints captured graph wires, message markers, and Chromium/filetree
/// ownership links at `opacity` directly into `window` (used by both Push/Pull
/// and Fly Away departure, behind panes at `z = -1`).
///
/// Wires are drawn from their outputs for `connected` of their length; arrows,
/// queue indicators and pulses show only on that part. Ownership links and
/// sockets stay whole.
pub(crate) fn paint_wires_with_alpha(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    snapshot: &TransitionSnapshot,
    opacity: f32,
    connected: f32,
    cx: &mut App,
) {
    paint_covered_wires(window, bounds, snapshot, opacity, connected, &Cover::default(), cx);
}

/// [`paint_wires_with_alpha`] beneath the panes of `cover`, which fade with
/// it: its GPU strokes under them show what one faded image would.
fn paint_covered_wires(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    snapshot: &TransitionSnapshot,
    opacity: f32,
    connected: f32,
    cover: &Cover,
    cx: &mut App,
) {
    if opacity <= 0. || snapshot.is_empty() {
        return;
    }
    #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
    crate::terminal_bench::note_graph_paint(snapshot.bench_id(), snapshot.wires.len());
    let origin = bounds.origin;
    window.with_element_opacity(Some(opacity), |window| {
        paint_routes(window, bounds, &snapshot.strokes, snapshot.stroke_origin, snapshot.stroke_zoom, &snapshot.wires, connected, cover)
    });
    for (at, waiting) in snapshot.indicators_on(connected) {
        paint_indicator(window, origin, *at, waiting, snapshot.blink, opacity * cover.marker_alpha(at.x, at.y, 6.));
    }
    let zoom = snapshot.view_zoom;
    if !snapshot.pulses.is_empty() {
        let mut scratch = if zoom.is_identity() { Vec::new() } else { PULSE_POINTS.take() };
        for (points, total, pulse, color, detached, unit) in snapshot.pulses.iter() {
            let pts: &[Pos] = if zoom.is_identity() {
                points
            } else {
                scratch.clear();
                scratch.extend(points.iter().map(|&p| zoom.apply(p)));
                &scratch
            };
            paint_pulse(
                window, cx, origin, &snapshot.wires, pts, *total * zoom.scale, pulse,
                *color, *detached, *unit * zoom.scale, snapshot.stroke_zoom, opacity, connected, cover,
            );
        }
        if !zoom.is_identity() {
            PULSE_POINTS.set(scratch);
        }
    }
    let scale = snapshot.ownership_scale.max(0.01);
    let dark = alpha(rgb(0x182536), opacity);
    let blue = alpha(default_color(false), opacity);
    for path in snapshot.ownership.iter() {
        if path.len() < 2 {
            continue;
        }
        stroke_points(window, origin, path.iter().map(|&p| zoom.apply(p)), 5. * scale, dark);
        stroke_points(window, origin, path.iter().map(|&p| zoom.apply(p)), 2. * scale, blue);
        for endpoint in [zoom.apply(path[0]), zoom.apply(path[path.len() - 1])] {
            disc(window, origin, endpoint, 4. * scale, dark);
            disc(window, origin, endpoint, 2.5 * scale, blue);
        }
    }
}

/// Paints captured visible graph sockets at `opacity` directly into `window`,
/// behind panes (`TabTransition2D` `z_index = -1`).
pub(crate) fn paint_sockets_with_alpha(
    window: &mut Window,
    origin: Point<Pixels>,
    snapshot: &TransitionSnapshot,
    opacity: f32,
) {
    if opacity <= 0. || snapshot.sockets.is_empty() {
        return;
    }
    let radius = snapshot.socket_radius.max(0.5);
    for (center, color) in snapshot.socket_dots() {
        socket_dot(window, origin, center, radius, alpha(color, opacity));
    }
}

/// Paints captured graph wires, message markers, and Chromium/filetree
/// ownership links inside a Push/Pull or Fly Away transition layer, behind panes,
/// at `opacity` and drawn from their outputs for `connected` of their length.
/// `cover`: the layer's panes, which fade over them (Push/Pull).
/// `snapshot` is shared with the layer's socket pass: one copy per frame.
pub(crate) fn paint_transition_wires(snapshot: Rc<TransitionSnapshot>, opacity: f32, connected: f32, cover: Cover) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, cx| {
            paint_covered_wires(window, bounds, &snapshot, opacity, connected, &cover, cx);
        },
    )
    .absolute()
    .size_full()
}

/// Paints captured visible graph sockets inside a Push/Pull or Fly Away
/// transition layer, behind panes (`TabTransition2D` `z_index = -1`).
pub(crate) fn paint_transition_sockets(snapshot: Rc<TransitionSnapshot>, opacity: f32) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            paint_sockets_with_alpha(window, bounds.origin, &snapshot, opacity);
        },
    )
    .absolute()
    .size_full()
}

impl Desktop {
    /// Bench evidence: stroke zoom and each painted queue indicator's edge,
    /// direction and window position (through the Flat 3D wall).
    #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
    pub(crate) fn painted_indicator_windows(&self) -> (f32, Vec<(String, bool, [f32; 2])>) {
        let origin = self.graph.diagram_origin.get();
        let snapshot = &self.painted_graph;
        let markers = snapshot.indicators.iter().map(|(at, w, _)| {
            let local = Bounds::new(origin + point(px(at.x), px(at.y)), size(px(0.), px(0.)));
            let at = self.project_wall_bounds(local).origin;
            (w.edge.clone(), w.received, [f32::from(at.x), f32::from(at.y)])
        });
        (snapshot.stroke_zoom, markers.collect())
    }

    /// Captures wires, ownership links and visible sockets for `tab` at
    /// `projection`.
    pub(crate) fn graph_transition_snapshot(
        &self,
        win: &Window,
        tab: u64,
        area: [f32; 4],
        projection: (f32, f32, f32),
    ) -> TransitionSnapshot {
        self.graph_snapshot(win, tab, area, projection, None)
    }

    /// [`Self::graph_transition_snapshot`] from `drawn`, this frame's
    /// [`Self::present_diagram`] of `tab` at `area` and `projection`,
    /// instead of building the same diagram again.
    pub(crate) fn graph_transition_snapshot_of(
        &self,
        win: &Window,
        tab: u64,
        area: [f32; 4],
        projection: (f32, f32, f32),
        drawn: &Diagram,
    ) -> TransitionSnapshot {
        self.graph_snapshot(win, tab, area, projection, Some(drawn))
    }

    fn graph_snapshot(
        &self,
        win: &Window,
        tab: u64,
        area: [f32; 4],
        projection: (f32, f32, f32),
        drawn: Option<&Diagram>,
    ) -> TransitionSnapshot {
        let mut snapshot = TransitionSnapshot {
            stroke_zoom: projection.0,
            ownership_scale: projection.0,
            socket_radius: 4.,
            ..Default::default()
        };
        let (scale, x, y) = projection;
        let view = win.viewport_size();
        let visible = [
            area[0] - x / scale,
            area[1] - y / scale,
            f32::from(view.width) / scale,
            (f32::from(view.height) - self.chrome_height()) / scale,
        ];
        let window_id = win.window_handle().window_id().as_u64();
        let graph = self.connection.client.graph();
        let pose = |key: &str, rect| {
            if Some(tab) == self.tab { self.displayed_pane_rect(key, rect, area) }
            else { self.shared_move_rect(key, rect) }
        };
        let mut ownership = Vec::new();
        for (child, rect) in &self.pane_rects {
            let Some(meta) = pane_id::parse(child).and_then(|id| self.metadata.get(&id)) else {
                continue;
            };
            let owner = link_owner(child, meta);
            let Some(owner) = owner.map(pane_id::address) else { continue };
            let Some(&parent) = self.pane_rects.get(&owner) else { continue };
            if owner == *child || graph.is_some_and(|g| wired(&g.edges, &owner, child)) {
                continue;
            }
            let resting = [self.shared_move_rect(&owner, parent), self.shared_move_rect(child, *rect)];
            let visual = [pose(&owner, parent), pose(child, *rect)];
            ownership.push(ownership_points(window_id, child, &owner, resting, visual, visible, scale));
        }
        if !ownership.is_empty() {
            snapshot.ownership = ownership.into();
        }
        if self.state.layout.tabs.contains_key(&tab) && graph.is_some() {
            let built = drawn.is_none().then(|| self.diagram_at(tab, area, projection));
            let d = drawn.or(built.as_ref()).expect("a drawn or built diagram");
            snapshot_flow(&mut snapshot, d, &self.graph.live.flow, graph, tab, &self.graph.live.routes.borrow());
            let canvas_size = Vec2::new(
                f32::from(view.width),
                (f32::from(view.height) - self.chrome_height()).max(1.),
            );
            snapshot_sockets(&mut snapshot, d);
            snapshot_strokes(&mut snapshot, d);
            // A built diagram gives up its wires; a drawn one keeps its own.
            let wires = match (built, drawn) {
                (Some(built), _) => built.wires,
                (None, Some(drawn)) => drawn.wires.iter().map(clone_wire_for_snapshot).collect(),
                (None, None) => Vec::new(),
            };
            snapshot_wires(&mut snapshot, wires, canvas_size);
            let waiting = &self.graph.live.flow.waiting;
            snapshot.indicator_stamp = (!waiting.is_empty()).then(|| snapshot.indicator_geometry_stamp(waiting));
            // Freeze the solved markers with their routes. The first dock
            // frame can then reproject them without scanning the graph again.
            let plans = self.graph.marker_plans.borrow().get(&tab).cloned().unwrap_or_default();
            snapshot.plans = Rc::new(std::cell::RefCell::new(plans));
        }
        snapshot
    }

    /// Refresh only dynamic flow markers (queue indicators, blink, active pulses)
    /// on the retained `self.painted_graph` without recomputing graph geometry.
    pub(crate) fn refresh_painted_graph_markers(&mut self, tab: u64) {
        let snapshot = &mut self.painted_graph;
        snapshot.refresh_waiting(&self.graph.live.flow.waiting, self.graph.live.flow.blink);
        if self.graph.live.flow.pulses.is_empty() {
            if !snapshot.pulses.is_empty() {
                snapshot.pulses = Rc::default();
            }
            return;
        }
        let graph = self.connection.client.graph();
        let routes = self.graph.live.routes.borrow();
        let scale = snapshot.stroke_zoom.max(0.01);
        let unit = snapshot.wires.first().map_or(2. * scale.max(0.25), |w| w.unit);
        let mut pulses = Vec::with_capacity(self.graph.live.flow.pulses.len());
        for pulse in &self.graph.live.flow.pulses {
            let route = snapshot
                .wires
                .iter()
                .find(|w| w.key == pulse.edge && w.revision == Some(pulse.edge_revision))
                .map(|w| (w.points.clone(), w.source, false))
                .or_else(|| {
                    if !pulse.failed {
                        return None;
                    }
                    let (owner, saved) = routes.get(&(pulse.edge.clone(), pulse.edge_revision))?;
                    (*owner == tab).then(|| {
                        (
                            saved
                                .iter()
                                .map(|&[wx, wy]| {
                                    point(
                                        (wx - snapshot.stroke_origin[0]) * snapshot.stroke_zoom,
                                        (wy - snapshot.stroke_origin[1]) * snapshot.stroke_zoom,
                                    )
                                })
                                .collect(),
                            rgb(0xef6a6a),
                            true,
                        )
                    })
                });
            let Some((points, source, detached)) = route else { continue };
            let total = length(&points);
            if total > 0. {
                pulses.push((
                    points,
                    total,
                    PulseMarker::capture(graph, pulse),
                    source,
                    detached,
                    unit,
                ));
            }
        }
        snapshot.pulses = pulses.into();
    }

    pub(crate) fn ownership_links(&self, win: &Window, area: [f32; 4], (scale, x, y): (f32, f32, f32)) -> Option<impl IntoElement> {
        let view = win.viewport_size();
        let visible = [
            area[0] - x / scale,
            area[1] - y / scale,
            f32::from(view.width) / scale,
            (f32::from(view.height) - self.chrome_height()) / scale,
        ];
        let graph = self.connection.client.graph();
        let mut paths = Vec::new();
        let mut routed = Vec::new();
        let window_id = win.window_handle().window_id().as_u64();
        for (child, rect) in &self.pane_rects {
            let Some(meta) = pane_id::parse(child).and_then(|id| self.metadata.get(&id)) else {
                continue;
            };
            let owner = link_owner(child, meta);
            let Some(owner) = owner.map(pane_id::address) else {
                continue;
            };
            let Some(&parent) = self.pane_rects.get(&owner) else { continue };
            if owner == *child || graph.is_some_and(|g| wired(&g.edges, &owner, child))
                || self.carried_out.contains(child) || self.carried_out.contains(&owner)
            {
                continue;
            }
            let resting = [self.shared_move_rect(&owner, parent), self.shared_move_rect(child, *rect)];
            let visual = [self.displayed_pane_rect(&owner, parent, area), self.displayed_pane_rect(child, *rect, area)];
            routed.push(child.clone());
            paths.push(ownership_points(window_id, child, &owner, resting, visual, visible, scale));
        }
        ROUTES.with_borrow_mut(|routes| routes.retain(|(window, child), _| *window != window_id || routed.contains(child)));
        if paths.is_empty() {
            return None;
        }
        Some(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    for path in &paths {
                        let dark = rgb(0x182536);
                        let blue = default_color(false);
                        polyline(window, bounds.origin, path, 5. * scale, dark);
                        polyline(window, bounds.origin, path, 2. * scale, blue);
                        for endpoint in [path[0], path[path.len() - 1]] {
                            disc(window, bounds.origin, endpoint, 4. * scale, dark);
                            disc(window, bounds.origin, endpoint, 2.5 * scale, blue);
                        }
                    }
                },
            )
            .absolute()
            .size_full(),
        )
    }

    pub(crate) fn diagram_at(&self, tab: u64, area: [f32; 4], projection: (f32, f32, f32)) -> Diagram {
        self.build_diagram(tab, area, projection, true)
    }

    /// [`Self::diagram_at`] for the frame actually drawn: its compact nodes
    /// become the tab's history. Hit tests and snapshots only read it.
    pub(crate) fn present_diagram(&self, tab: u64, area: [f32; 4], projection: (f32, f32, f32)) -> Diagram {
        let d = self.diagram_at(tab, area, projection);
        self.graph.compact_nodes.borrow_mut().insert(tab, d.compact.clone());
        d
    }

    fn build_diagram(&self, tab: u64, area: [f32; 4], projection: (f32, f32, f32), include_wires: bool) -> Diagram {
        let (Some(layout), Some(graph)) = (self.state.layout.tabs.get(&tab), self.connection.client.graph()) else {
            return Diagram::empty(area, projection);
        };
        // Only shown panes in this tab get sockets/wires; hidden/stashed
        // windows are excluded, and displayed typing/shared-move transforms
        // match the exact drawn pane edges.
        let layout_rect = |node: &str| {
            if self.carried_out.iter().any(|key| key == node) {
                return None;
            }
            self.pane_rects.get(node).copied().or_else(|| {
                layout
                    .windows
                    .iter()
                    .find(|w| w.key == node && w.shown)
                    .map(|w| w.rect)
            })
        };
        let pane_rect = |node: &str| {
            let rect = layout_rect(node)?;
            Some(if Some(tab) == self.tab {
                self.displayed_pane_rect(node, rect, area)
            } else {
                self.shared_move_rect(node, rect)
            })
        };
        // A dock slide in Main View maps the tiles each frame (`tile_slide`).
        // Sockets show on the panes as drawn (`pane_rect`); routes, lanes and
        // marker plans stay on the panes as laid out (`route_rect`), and the
        // drawn wires map through the slide: it never reroutes.
        let slide = self.tile_slide(area).filter(|_| Some(tab) == self.tab);
        let route_rect = |node: &str| match slide {
            Some(_) => Some(self.laid_out_pane_rect(node, layout_rect(node)?, area)),
            None => pane_rect(node),
        };
        Source {
            editor: &self.graph,
            tab,
            nodes: &graph.nodes,
            edges: &graph.edges,
            visual: &layout.graph_visual,
            touch: self.touch.enabled,
            slide,
            layout_rect: &layout_rect,
            pane_rect: &pane_rect,
            route_rect: &route_rect,
            covered: &|node| self.tab == Some(tab) && self.covered_tile(node),
            bend: &|id, at| self.shared_move_bend(id, at),
            label: &|name| self.label(name),
        }
        .build(area, projection, include_wires)
    }
}

/// What a tab's diagram is built from: the live workspace, or a checkpoint.
struct Source<'a> {
    /// Its caches, drag and hover.
    editor: &'a Editor,
    tab: u64,
    nodes: &'a [Node],
    edges: &'a [Edge],
    visual: &'a GraphVisual,
    touch: bool,
    slide: Option<&'a TileSlide>,
    /// Where a pane rests, is drawn, and has its wires routed.
    layout_rect: &'a dyn Fn(&str) -> Option<[f32; 4]>,
    pane_rect: &'a dyn Fn(&str) -> Option<[f32; 4]>,
    route_rect: &'a dyn Fn(&str) -> Option<[f32; 4]>,
    covered: &'a dyn Fn(&str) -> bool,
    /// Where a reroute is drawn, by its ID and stored position.
    bend: &'a dyn Fn(&str, [f32; 2]) -> [f32; 2],
    label: &'a dyn Fn(&str) -> String,
}

impl Source<'_> {
    fn build(self, area: [f32; 4], projection: (f32, f32, f32), include_wires: bool) -> Diagram {
        let Self { editor, tab, nodes, edges, visual, touch, slide, layout_rect, pane_rect, route_rect, covered, bend, label } = self;
        let scale = projection.0;
        let mut d = Diagram::empty(area, projection);
        // Each socket's sheet-space centre on its laid-out and drawn panes, in `d.sockets` order.
        let mut route_sheets: Vec<Vec2> = Vec::new();
        let mut drawn_sheets: Vec<Vec2> = Vec::new();
        let mut resting = Vec::new();
        // Read only: `present_diagram` alone records what was drawn.
        let compact_before = editor.compact_nodes.borrow().get(&tab).cloned().unwrap_or_default();
        for n in nodes {
            let Some(base) = layout_rect(&n.node) else { continue };
            let r = pane_rect(&n.node).unwrap();
            let laid = route_rect(&n.node).unwrap();
            let covered = covered(&n.node);
            let hit = if touch { 44. } else { 28. };
            // Decide compact mode, row pitch and stack pitch from resting
            // `base[3]` so typing pane pulses never flip compact mode or shift
            // rows, while keeping the drawn anchor on rendered `r`.
            let (pitches, compact, stack_pitches) = port_bank_layout(
                base[3],
                scale,
                [n.ports(false).len(), n.ports(true).len()],
                hit,
                compact_before.contains(&n.node),
            );
            if compact {
                d.compact.insert(n.node.clone());
            }
            let manifest = n.manifest.is_some();
            let name = |p: &Port| if manifest || p.name.is_empty() { p.name.clone() } else { label(&p.name) };
            for output in [false, true] {
                let ports = n.ports(output);
                let anchor = d.project(socket_anchor(r, output));
                let sheet_pitch = pitches[output as usize].unwrap_or(0.);
                let pitch = sheet_pitch * scale;
                let stack_pitch = stack_pitches[output as usize];
                let names = ports.iter().map(name).collect::<Vec<_>>().join(" · ");
                let colors: Vec<Rgba> = ports.iter().map(|p| color(p, output)).collect();
                for (i, p) in ports.iter().enumerate() {
                    let first = compact && i == 0;
                    resting.push(Vec2::new(
                        if output { base[0] + base[2] + 6. } else { base[0] - 6. },
                        base[1] + base[3] / 2. + geo::resting_port_offset(i, ports.len(), hit, base[3]),
                    ));
                    let offset = geo::port_offset(i, ports.len(), pitch, compact);
                    route_sheets.push(socket_sheet(laid, output, i, ports.len(), sheet_pitch, compact));
                    drawn_sheets.push(socket_sheet(r, output, i, ports.len(), sheet_pitch, compact));
                    d.sockets.push(Socket {
                        node: n.node.clone(),
                        port: p.id.clone(),
                        label: if first { names.clone() } else { name(p) },
                        output,
                        center: point(anchor.x, anchor.y + offset),
                        color: color(p, output),
                        line_style: p.line_style,
                        mode: p.mode,
                        shown: !compact || i == 0,
                        covered,
                        stack: if first { colors.clone() } else { vec![] },
                        stack_pitch,
                        hit: if touch { 44. } else { 24. },
                    });
                }
            }
        }
        // Status-strip collision tests and socket queries never need routed paths.
        if !include_wires {
            return d;
        }
        bench_count(BenchCount::WiredDiagram);
        let segments = if visual.reroutes.is_empty() {
            Vec::new()
        } else {
            visual.segments(edges)
        };
        let endpoints: std::collections::BTreeSet<&str> = segments.iter()
            .flat_map(|seg| [seg.from.as_str(), seg.to.as_str()]).collect();
        // Routes and reroute turns read each handle in sheet units (`handle_sheet`).
        let mut handle_sheets = BTreeMap::<String, Pos>::new();
        for (id, waypoint) in &visual.reroutes {
            if !endpoints.contains(id.as_str()) { continue; }
            let dragged = match &editor.drag {
                Some(Drag::Waypoint { id: active, tip, grab_offset, .. }) if active == id => Some(*tip + *grab_offset),
                _ => None,
            };
            let stored = bend(id, waypoint.position);
            let screen = dragged.unwrap_or_else(|| d.project(slide.map_or(stored, |slide| slide.point(stored))));
            d.handles.insert(id.clone(), screen);
            // A handle dragged mid-slide routes from where it is laid out, so
            // the drawn wire (mapped by the slide) passes the drawn handle.
            let laid = |p: Pos| {
                let at = d.workspace(p);
                slide.map_or(at, |slide| slide.laid_point(at))
            };
            handle_sheets.insert(id.clone(), handle_sheet(stored, dragged, laid));
        }
        let now = std::time::UNIX_EPOCH
            .elapsed()
            .unwrap_or_default()
            .as_secs_f64();
        let place = |id: &str, output: bool| {
            handle_sheets.get(id).copied().map(vec2).or_else(|| {
                d.sockets
                    .iter()
                    .position(|s| s.output == output && graffitty_protocol::graph::socket(&s.node, &s.port) == id)
                    .map(|i| route_sheets[i])
            })
        };
        let directions: BTreeMap<String, Vec2> = d
            .handles
            .keys()
            .map(|id| (id.clone(), topology::reroute_direction(id, &segments, place)))
            .collect();
        let hovered = match &editor.drag {
            Some(Drag::Reconnect {
                output: false,
                wires,
                picked: Some(key),
                ..
            }) if wires.len() > 1 => Some(key.as_str()),
            _ => editor.hovered.as_ref().map(|(key, _, _)| key.as_str()),
        };
        // Established wires keep a constant screen width zoomed out and grow
        // zoomed in.
        let unit = scale.max(1.);
        // Wires from a compact node to one target share one route.
        let mut bundle_routes: BTreeMap<String, (Vec<Pos>, Vec<usize>, Rc<[Vec2]>, Rc<[Vec2]>)> = BTreeMap::new();
        // Each committed wire's sheet route, in `d.wires` order, for `MarkerPlans`.
        let mut sheet_routes: Vec<Rc<[Vec2]>> = Vec::new();
        // Where each of those routes' ends are drawn (`shown_route`).
        let mut route_ends: Vec<[Vec2; 2]> = Vec::new();
        // The same routes as drawn (`shown_route`), for bundle ribbons.
        let mut shown_routes: Vec<Rc<[Vec2]>> = Vec::new();
        // Group once per input. Lane thresholds and cached routes use sheet units.
        let sockets: BTreeMap<_, _> = d.sockets.iter().enumerate()
            .map(|(i, s)| ((s.output, s.node.as_str(), s.port.as_str()), i)).collect();
        let endpoints = |e: &Edge| Some((
            *sockets.get(&(true, e.from.as_str(), e.from_port.as_str()))?,
            *sockets.get(&(false, e.to.as_str(), e.to_port.as_str()))?,
        ));
        // Plan return lanes across all automatic wires from resting sheet
        // geometry: camera moves and zoom effects never replan, and the
        // cached plan absorbs sub-JITTER layout noise.
        let resting_bottom = |node: &str| layout_rect(node).map_or(f32::NEG_INFINITY, |r| r[1] + r[3]);
        // Like the drawn route's `floor`: both panes and both sockets.
        let (live_edges, wires) = prepare_automatic_wires(
            edges,
            &visual.routes,
            &endpoints,
            &resting,
            resting_bottom,
        );
        let lanes: BTreeMap<String, wire_lanes::Lanes> = {
            let mut plans = editor.return_lanes.borrow_mut();
            let keys: Vec<String> = wires.iter().map(|w| w.key.clone()).collect();
            let planned = plans.entry(tab).or_default().update(wires);
            keys.into_iter().zip(planned.iter().map(|l| l.unwrap_or_default())).collect()
        };
        let mut cache = editor.auto_routes.borrow_mut();
        cache.retain(|key, _| live_edges.contains(key));
        let mut hop_index = BTreeMap::<(String, String), usize>::new();
        for e in edges {
            let Some((a, b)) = endpoints(e) else { continue };
            let rest = [resting[a], resting[b]];
            let (end_indices, (a, b)) = ([a, b], (&d.sockets[a], &d.sockets[b]));
            let key = e.key();
            let bundle = d.compact.contains(&e.from).then(|| format!("{}>{}", e.from, e.to));
            // Compact bundles show node-to-node connectivity: authored
            // reroutes stay stored and reappear in the expanded view.
            let route_ids = if bundle.is_some() {
                vec![]
            } else {
                visual.routes.get(&key).cloned().unwrap_or_default()
            };
            let route_ids: Vec<String> = route_ids.into_iter().filter(|id| d.handles.contains_key(id)).collect();
            let handles: Vec<Pos> = route_ids.iter().map(|id| d.handles[id]).collect();
            let turns: Vec<Vec2> = route_ids.iter().map(|id| directions[id]).collect();
            // A return wire passes under both nodes, its down, across and
            // up runs in the lanes planned above.
            let (route_ends_sheet, floor) = route_sheet_bounds(
                route_sheets[end_indices[0]],
                route_sheets[end_indices[1]],
                bundle.is_some(),
                route_rect(&e.from),
                route_rect(&e.to),
            );
            // Where this wire's ends are drawn: each laid-out end moved as
            // its socket is drawn (`shown_route`).
            let drawn_ends = [(route_ends_sheet[0], end_indices[0]), (route_ends_sheet[1], end_indices[1])]
                .map(|(laid, i)| laid + (drawn_sheets[i] - route_sheets[i]));
            let dragged = match &editor.drag {
                Some(Drag::Reconnect { wires, output, tip, .. }) if *output || wires.len() == 1 => {
                    wires.iter().find(|old| old.key() == key).map(|old| (old, *output, *tip))
                }
                _ => None,
            };
            let lane = lanes.get(&key).copied().unwrap_or_default();
            // Graffitty routes on the layout sheet and then projects it, so
            // the return clearances shrink with the zoom like the panes do.
            let sheet_handles: Vec<Pos> = route_ids.iter().map(|id| handle_sheets[id]).collect();
            let shared = bundle.as_ref().filter(|_| dragged.is_none()).and_then(|b| bundle_routes.get(b)).cloned();
            let shown_of = |sheet: &Rc<[Vec2]>| -> Rc<[Vec2]> {
                slide.map_or_else(|| sheet.clone(), |slide| shown_route(slide, sheet, drawn_ends))
            };
            let (points, hops, sheet_points, shown_points) = if let Some(shared) = shared {
                shared
            } else if handles.is_empty() {
                let cached = cache.entry(key.clone()).or_insert_with(|| CachedRoute::new(rest, route_ends_sheet, floor, lane));
                if !cached.matches(rest, route_ends_sheet, floor, lane) {
                    *cached = CachedRoute::new(rest, route_ends_sheet, floor, lane);
                }
                let shown = shown_of(&cached.points);
                let pattern = wire_pattern(e, a.line_style, now);
                let color = wire_color(a.color, pattern);
                // Mid-slide the drawn route is new each frame: packed from it,
                // never the cached route's strokes.
                let packed = slide.filter(|_| dragged.is_none() && bundle.is_none())
                    .map(|_| wire_gpu::pack(&shown, None, [1.; 4], 1.5, 0));
                let strokes = match &packed {
                    Some(packed) => packed.as_slice(),
                    None if dragged.is_none() && bundle.is_none() => cached.strokes.as_slice(),
                    None => &[],
                };
                for mut stroke in strokes.iter().copied() {
                    stroke[2] = [color.r, color.g, color.b, color.a];
                    stroke[3][0] = if hovered == Some(key.as_str()) { 2.5 } else { 1.5 };
                    stroke[3][1] = match pattern { Pattern::Solid => 0., Pattern::Dashed => 1., Pattern::Dotted => 2. };
                    d.strokes.push(stroke);
                }
                (shown.iter().map(|p| d.project(p.to_array())).collect(), vec![0], cached.points.clone(), shown)
            } else {
                let (points, hops) = route(pos(route_ends_sheet[0]), &sheet_handles, &turns, pos(route_ends_sheet[1]), floor, lane);
                let sheet_points: Rc<[Vec2]> = points.iter().map(|p| Vec2::new(p.x, p.y)).collect();
                let shown = shown_of(&sheet_points);
                (shown.iter().map(|p| d.project(p.to_array())).collect(), hops, sheet_points, shown)
            };
            if let Some(b) = bundle.as_ref().filter(|_| dragged.is_none()) {
                bundle_routes.entry(b.clone()).or_insert_with(|| (points.clone(), hops.clone(), sheet_points.clone(), shown_points.clone()));
            }
            if dragged.is_none() {
                let chain: Vec<String> = std::iter::once(topology::endpoint(e, true))
                    .chain(route_ids.iter().cloned())
                    .chain([topology::endpoint(e, false)])
                    .collect();
                let lengths = geo::distances_mapped(&points, |p| vec2(*p));
                let total = lengths.last().copied().unwrap_or(0.);
                for (i, pair) in chain.windows(2).enumerate() {
                    let start_idx = hops[i];
                    let end = hops.get(i + 1).copied().unwrap_or(points.len() - 1);
                    let start_frac = if total > 0. { (lengths[start_idx] / total).clamp(0., 1.) } else { 0. };
                    let end_frac = if total > 0. { (lengths[end] / total).clamp(start_frac, 1.) } else { 1. };
                    let id = (pair[0].clone(), pair[1].clone());
                    match hop_index.get(&id).map(|&i| &mut d.hops[i]) {
                        Some(hop) => {
                            hop.segment.edges.push(key.clone());
                            hop.segment.muted &= e.muted;
                            // Shared fan-out/fan-in stems finish reaching their
                            // waypoint before the earliest downstream branch begins.
                            let s = hop.reveal_span[0].min(start_frac);
                            let e_end = hop.reveal_span[1].min(end_frac).max(s);
                            hop.reveal_span = [s, e_end];
                        }
                        None => {
                            hop_index.insert(id, d.hops.len());
                            d.hops.push(Hop {
                                segment: Segment { from: pair[0].clone(), to: pair[1].clone(), edges: vec![key.clone()], muted: e.muted },
                                points: points[start_idx..=end].to_vec(),
                                reveal_span: [start_frac, end_frac],
                            });
                        }
                    }
                }
            }
            let pattern = wire_pattern(e, a.line_style, now);
            let hover = hovered == Some(key.as_str());
            let has_reroutes = !route_ids.is_empty();
            let mut committed = Wire {
                key,
                revision: e.revision,
                points,
                // A bundle paints each member's pattern, dots included, in its
                // socket color.
                color: if bundle.is_some() { a.color } else { wire_color(a.color, pattern) },
                source: a.color,
                pattern,
                width: if hover { 2.5 } else { 1.5 } * unit,
                unit,
                arrow: Some(scale),
                hops,
                bundle,
                paint: if has_reroutes { WirePaint::ArrowOnly } else { WirePaint::Line },
                dim_offscreen: false,
                reveal_span: [0., 1.],
            };
            if let Some((old, output, tip)) = dragged {
                // Route the proposed endpoints independently, retaining authored bends.
                let snapped = d.socket(tip, output, None);
                let target = snapped.map_or(tip, |s| s.center);
                let (start, end) = if output { (target, b.center) } else { (a.center, target) };
                let fixed = if output { b } else { a };
                let bottom = [Some(fixed), snapped].into_iter().flatten()
                    .filter_map(|s| pane_rect(&s.node))
                    .map(|r| d.project([r[0], r[1] + r[3]]).y)
                    .fold(start.y.max(end.y), f32::max);
                let lane = snapped.and_then(|s| {
                    let (src, dst) = if output { (s, b) } else { (a, s) };
                    let socket = graffitty_protocol::graph::socket;
                    lanes.get(&format!("{}>{}", socket(&src.node, &src.port), socket(&dst.node, &dst.port)))
                }).copied().unwrap_or_default();
                let sheet = |p: Pos| pos(Vec2::from(d.workspace(p)));
                // The preview is drawn unmapped: mid-slide it passes the
                // handles as drawn, not as laid out.
                let preview_handles: Vec<Pos> = match slide {
                    Some(_) => handles.iter().map(|&h| sheet(h)).collect(),
                    None => sheet_handles.clone(),
                };
                let (points, hops) = route(sheet(start), &preview_handles, &turns, sheet(end), d.workspace(point(0., bottom))[1], lane);
                let points = points.into_iter().map(|p| d.project([p.x, p.y])).collect();
                let retarget = snapped.filter(|_| output);
                let unchosen = retarget.is_some_and(|s| d.compact.contains(&s.node) && s.stack.len() > 1);
                let preview = committed.reconnect_preview(points, hops, retarget.unwrap_or(a), old, unchosen, now);
                d.previews.push(preview);
                d.ring = Some((target, rgb(AMBER), 1.5));
            }
            d.wires.push(committed);
            sheet_routes.push(sheet_points);
            route_ends.push(drawn_ends);
            shown_routes.push(shown_points);
        }
        // `_draw_compact_bundle`: the first member paints every member's
        // color and pattern on one ribbon, 8 sheet units wide (10 hovered)
        // and never thinner than 4 points.
        let ribbon = scale.max(0.5);
        let mut bundles = BTreeMap::<String, Vec<usize>>::new();
        for (i, wire) in d.wires.iter_mut().enumerate() {
            let Some(bundle) = &wire.bundle else { continue };
            bundles.entry(bundle.clone()).or_default().push(i);
            wire.paint = WirePaint::Hidden;
        }
        for members in bundles.values() {
            let styles: Vec<(Rgba, Pattern)> = members.iter().map(|&i| (d.wires[i].color, d.wires[i].pattern)).collect();
            let hover = members.iter().any(|&i| hovered == Some(d.wires[i].key.as_str()));
            let route = shown_routes.get(members[0]).cloned();
            let wire = &mut d.wires[members[0]];
            wire.width = if hover { 10. } else { 8. } * ribbon;
            let sheet = route.and_then(|points| ribbon_layer::SheetRibbon::new(points, &wire.points, &styles, ribbon, wire.width, scale));
            wire.paint = WirePaint::Bundle { styles, unit: ribbon, sheet };
            wire.arrow = None;
        }
        // `_draw_sheet_links`: draw shared reroute stems once using visual
        // segment semantics (dotted only if all edges on the stem are
        // paused/expired, dashed only if all are non-solid).
        if !d.handles.is_empty() {
            let mut stems = Vec::new();
            for hop in &d.hops {
                if !d.handles.contains_key(&hop.segment.from)
                    && !d.handles.contains_key(&hop.segment.to)
                {
                    continue;
                }
                if hop.points.len() < 2 {
                    continue;
                }
                let stem_edges: Vec<&Edge> = hop
                    .segment
                    .edges
                    .iter()
                    .filter_map(|key| edges.iter().find(|e| e.key() == *key))
                    .filter(|e| !d.compact.contains(&e.from))
                    .collect();
                let Some(&first_edge) = stem_edges.first() else {
                    continue;
                };
                let source_color = d
                    .sockets
                    .iter()
                    .find(|s| s.output && s.node == first_edge.from && s.port == first_edge.from_port)
                    .map_or_else(|| default_color(true), |s| s.color);
                let stem_style = stem_pattern_and_color(&stem_edges, &d.sockets, source_color, now);
                let hover = hovered.is_some_and(|h| stem_edges.iter().any(|e| e.key() == h));
                stems.push(Wire {
                    revision: None,
                    key: String::new(),
                    points: hop.points.clone(),
                    color: stem_style.1,
                    source: source_color,
                    pattern: stem_style.0,
                    width: if hover { 2.5 } else { 1.5 } * unit,
                    unit,
                    arrow: None,
                    hops: vec![0],
                    bundle: None,
                    paint: WirePaint::Line,
                    dim_offscreen: true,
                    reveal_span: hop.reveal_span,
                });
            }
            d.wires.splice(0..0, stems);
        }
        if let Some(Drag::Wire {
            node,
            port,
            output,
            tip,
        }) = &editor.drag
            && let Some(a) = d
                .sockets
                .iter()
                .find(|s| s.output == *output && &s.node == node && &s.port == port)
                .cloned()
        {
            // The drag preview: the tip snaps to a socket of another node
            // within reach; a ring shows whether the drop connects.
            let snap = d.socket(*tip, !*output, Some(&a.node)).cloned();
            let target = snap.as_ref().map_or(*tip, |s| s.center);
            let source = if *output { Some(&a) } else { snap.as_ref() };
            let (pattern, color) = preview_wire_style(source, &d.compact, now);
            let (from, to) = if *output { (a.center, target) } else { (target, a.center) };
            // Graffitty routes the preview like the wire it would make: a
            // return passes under the panes at both ends, on the layout
            // sheet.
            let bottom = [Some(&a.node), snap.as_ref().map(|s| &s.node)].into_iter().flatten()
                .filter_map(|node| pane_rect(node))
                .map(|rect| d.project([rect[0], rect[1] + rect[3]]).y)
                .fold(from.y.max(to.y), f32::max);
            let sheet = |p: Pos| { let [x, y] = d.workspace(p); point(x, y) };
            let (points, hops) = route(sheet(from), &[], &[], sheet(to), d.workspace(point(0., bottom))[1], Default::default());
            let points: Vec<Pos> = points.into_iter().map(|p| d.project([p.x, p.y])).collect();
            d.previews.push(Wire::preview(points, hops, pattern, color));
            d.ring = Some(if *output {
                (target, rgb(if snap.is_some() { VALID } else { AMBER }), 2.)
            } else {
                (target, rgb(AMBER), 1.5)
            });
        }
        // Synced on every wired build, so a snapshot taken from this diagram
        // copies routes that match it.
        let mut plans = editor.marker_plans.borrow_mut();
        let plans = plans.entry(tab).or_default();
        plans.sync(&d.wires, &sheet_routes);
        let covered = plans.covers(&d.wires);
        let origin = [d.origin.x, d.origin.y];
        for (waiting, index, w) in waiting_wires(&d.wires, &editor.live.flow.waiting) {
            // Mid-slide a received mark is solved on the laid-out route,
            // then drawn with the route.
            let slid = if let Some(slide) = slide
                && waiting.received && covered && d.scale.x > 0.
                && let Some(revision) = w.revision
                && let Some(mark) = plans.arrival(&w.key, revision, d.scale.x)
            {
                Some(d.project(shown_mark(slide, &sheet_routes[index], route_ends[index], mark).to_array()))
            } else {
                None
            };
            let at = slid.unwrap_or_else(|| place_marker(plans, covered, &d.wires, w, waiting.received, origin, d.scale.x).0);
            d.indicators.push((waiting.edge.clone(), at, waiting.clone()));
        }
        // Keep each wire's strokes contiguous in `d.strokes` so
        // `reveal::strokes` trims multi-segment return wires independently;
        // `paint_routes` partitions curves before straights right before GPU draw.
        d
    }
}

/// A checkpoint's tab, built as the live workspace is. `editor` keeps its
/// routes between frames.
fn saved_diagram(editor: &Editor, tab: &checkpoint_preview::Tab, projection: (f32, f32, f32)) -> Diagram {
    let rects: BTreeMap<&str, [f32; 4]> = tab.panes.iter().map(|pane| (pane.key.as_str(), pane.rect)).collect();
    let rect = |node: &str| rects.get(node).copied();
    let d = Source {
        editor,
        tab: tab.id,
        nodes: &tab.nodes,
        edges: &tab.wires,
        visual: &tab.visual,
        // Nothing presses these ports: no room for fingers.
        touch: false,
        slide: None,
        layout_rect: &rect,
        pane_rect: &rect,
        route_rect: &rect,
        covered: &|_| false,
        bend: &|_, at| at,
        label: &str::to_owned,
    }
    .build(tab.area, projection, true);
    editor.compact_nodes.borrow_mut().insert(tab.id, d.compact.clone());
    d
}

/// Where the wires of a checkpoint's tab run, in canvas units.
pub(crate) fn saved_wires(tab: &checkpoint_preview::Tab) -> Vec<Vec2> {
    let d = saved_diagram(&Editor::default(), tab, (1., 0., 0.));
    d.wires.iter().flat_map(|wire| &wire.points).map(|&p| d.workspace(p).into()).collect()
}

/// The graph of a checkpoint's tab: what goes under its panes, and over them.
/// `shrink`: a picture this much smaller than the workspace that shows as much.
pub(crate) fn saved_tab(editor: &Editor, tab: &checkpoint_preview::Tab, (scale, x, y): (f32, f32, f32), shrink: f32) -> [AnyElement; 2] {
    let d = saved_diagram(editor, tab, (scale / shrink, x / shrink, y / shrink));
    // Main View has room for a detour below its panes, not above.
    let [left, top, width, height] = tab.area;
    let visible = [left, top, width, height + 48.];
    let links = tab.panes.iter().filter_map(|pane| {
        let owner = pane.owner.as_deref().filter(|owner| *owner != pane.key && !wired(&tab.wires, owner, &pane.key))?;
        let ends = [tab.panes.iter().find(|p| p.key == owner)?.rect, pane.rect];
        let mut route = graffitty_scene_core::ownership::Route::default();
        Some(route.sample(owner, ends, ends, visible).iter().map(|p| d.project(p.to_array())).collect())
    });
    let mut snapshot = TransitionSnapshot { ownership: links.collect(), ownership_scale: d.scale.x, socket_radius: 4., ..Default::default() };
    snapshot_sockets(&mut snapshot, &d);
    snapshot_strokes(&mut snapshot, &d);
    let handles = div().absolute().inset_0().children(d.handles.values().map(|&at| reroute_dot(at * shrink, shrink, default_color(true))));
    let wires = d.wires;
    let under = canvas(|_, _, _| (), move |bounds, _, window, cx| {
        snapshot_wires(&mut snapshot, wires, Vec2::new(bounds.size.width.into(), bounds.size.height.into()) / shrink);
        let snapshot = snapshot.zoomed([0.; 2], shrink);
        paint_wires_with_alpha(window, bounds, &snapshot, 1., 1., cx);
        paint_sockets_with_alpha(window, bounds.origin, &snapshot, 1.);
    });
    [under.absolute().size_full().into_any_element(), handles.into_any_element()]
}

/// The graph among carried panes, as the drag's own workspace has it.
#[derive(Clone, Default)]
pub(crate) struct CarriedGraph {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    /// Each pane drawn with a link to its owner: `(child, owner)`.
    pub owners: Vec<(String, String)>,
    pub visual: GraphVisual,
}

impl CarriedGraph {
    /// The wires, ownership links and reroutes among `keys` alone.
    pub(crate) fn among(keys: &[String], nodes: &[Node], edges: &[Edge], metadata: &BTreeMap<u64, Value>, visual: &GraphVisual) -> Self {
        let has = |key: &str| keys.iter().any(|k| k == key);
        let edges: Vec<Edge> = edges.iter().filter(|e| has(&e.from) && has(&e.to)).cloned().collect();
        let owners = keys.iter().filter_map(|child| {
            let owner = pane_id::address(link_owner(child, metadata.get(&pane_id::parse(child)?)?)?);
            (owner != *child && has(&owner) && !wired(&edges, &owner, child)).then(|| (child.clone(), owner))
        }).collect();
        let routes: BTreeMap<_, _> = edges.iter().filter_map(|e| visual.routes.get_key_value(&e.key()))
            .map(|(key, route)| (key.clone(), route.clone())).collect();
        let reroutes = visual.reroutes.iter().filter(|(id, _)| routes.values().flatten().any(|used| used == *id))
            .map(|(id, reroute)| (id.clone(), reroute.clone())).collect();
        Self { nodes: nodes.iter().filter(|n| has(&n.node)).cloned().collect(), edges, owners, visual: GraphVisual { routes, reroutes } }
    }
}

/// The pane a Chromium, filetree or spawned pane hangs from.
fn link_owner(child: &str, meta: &Value) -> Option<u64> {
    if child.starts_with('c') {
        meta["owner"].as_u64()
    } else {
        meta["filetree_owner"].as_u64().or_else(|| meta["spawned_by"].as_u64())
    }
}

/// Carried panes' diagram, built as the live workspace's is. `editor` keeps
/// its routes between frames.
fn carried_diagram(editor: &Editor, carried: &Carried, label: &dyn Fn(&str) -> String) -> Diagram {
    let rects: BTreeMap<&str, [f32; 4]> = carried.panes.iter().map(|(key, rect)| (key.as_str(), *rect)).collect();
    let rect = |node: &str| rects.get(node).copied();
    let d = Source {
        editor,
        tab: carried.tab,
        nodes: &carried.graph.nodes,
        edges: &carried.graph.edges,
        visual: &carried.graph.visual,
        touch: false,
        slide: None,
        layout_rect: &rect,
        pane_rect: &rect,
        route_rect: &rect,
        covered: &|_| false,
        bend: &|_, [x, y]| [x + carried.shift[0], y + carried.shift[1]],
        label,
    }
    .build(carried.area, carried.projection, true);
    editor.compact_nodes.borrow_mut().insert(carried.tab, d.compact.clone());
    d
}

/// Carried panes' links to their owners, in canvas points, routed inside `visible`.
fn carried_links(carried: &Carried, d: &Diagram, visible: [f32; 4]) -> Vec<Vec<Pos>> {
    let rect = |key: &str| carried.panes.iter().find(|(k, _)| k == key).map(|(_, rect)| *rect);
    carried.graph.owners.iter().filter_map(|(child, owner)| {
        let ends = [rect(owner)?, rect(child)?];
        let mut route = graffitty_scene_core::ownership::Route::default();
        Some(route.sample(owner, ends, ends, visible).iter().map(|p| d.project(p.to_array())).collect())
    }).collect()
}

impl Desktop {
    /// The live graph among carried panes: what goes under them, and over them.
    pub(crate) fn carried_wires(&mut self, carried: &Carried, win: &Window) -> [AnyElement; 2] {
        let mut editor = self.graph.carried.take().unwrap_or_default();
        editor.live.flow.waiting.clone_from(&self.graph.live.flow.waiting);
        let d = carried_diagram(&editor, carried, &|name| self.label(name));
        self.graph.carried = Some(editor);
        let view = win.viewport_size();
        let canvas_size = Vec2::new(f32::from(view.width), (f32::from(view.height) - self.tab_bar_height()).max(1.));
        let (scale, x, y) = carried.projection;
        let visible = [carried.area[0] - x / scale, carried.area[1] - y / scale, canvas_size.x / scale, canvas_size.y / scale];
        let mut snapshot = TransitionSnapshot {
            ownership: carried_links(carried, &d, visible).into(),
            ownership_scale: scale,
            socket_radius: 4.,
            ..Default::default()
        };
        // A wire cut mid-drag fails on its path in the source window only.
        snapshot_flow(&mut snapshot, &d, &self.graph.live.flow, self.connection.client.graph(), carried.tab, &PulseRoutes::new());
        snapshot_sockets(&mut snapshot, &d);
        snapshot_strokes(&mut snapshot, &d);
        let handles = div().absolute().inset_0().children(d.handles.values().map(|&at| reroute_dot(at, 1., default_color(true))));
        snapshot_wires(&mut snapshot, d.wires, canvas_size);
        let snapshot = Rc::new(snapshot);
        let under = div().absolute().inset_0()
            .child(paint_transition_wires(snapshot.clone(), 1., 1., Cover::default()))
            .child(paint_transition_sockets(snapshot, 1.));
        [under.into_any_element(), handles.into_any_element()]
    }
}

/// A reroute: an r5 dark disc with a 1.5 point ring, times `scale`.
fn reroute_dot(at: Pos, scale: f32, ring: Rgba) -> Div {
    div()
        .absolute()
        .left(px(at.x - 5.75 * scale))
        .top(px(at.y - 5.75 * scale))
        .size(px(11.5 * scale))
        .rounded_full()
        .bg(rgb(INK))
        .border(px(1.5 * scale))
        .border_color(ring)
}

impl Desktop {
    /// Apply a finished right-drag as one undo step.
    fn cut_links(&mut self, d: &Diagram, path: &[Pos], action: PathAction, win: &Window, cx: &mut Context<Self>) -> Result<()> {
        let view = win.viewport_size();
        let size = point(f32::from(view.width), f32::from(view.height) - self.chrome_height());
        let mut cuts = d.crossings(path, size);
        // Crossed on the wires as drawn; reroutes are laid out.
        for cut in &mut cuts {
            cut.position = self.laid_tile_point(cut.position);
        }
        let (Some(tab), Some(graph)) = (self.tab, self.connection.client.graph()) else { return Ok(()) };
        if cuts.is_empty() {
            return Ok(());
        }
        let edges = graph.edges.clone();
        self.begin_graph_edit();
        let result = (|| {
            if action == PathAction::Reroute {
                let Some(mut layout) = self.state.layout.tabs.get(&tab).cloned() else { return Ok(()) };
                let ids = layout.graph_visual.insert_reroutes(&edges, &cuts);
                self.graph.selected_reroutes = Some((tab, ids.into_iter().collect()));
                return self.request_graph_visual(tab, layout.graph_visual);
            }
            // A shared stem pauses every wire through it; a stem is paused
            // only when all of them are, so crossing it toggles them together.
            let mut affected: Vec<(String, bool)> = Vec::new();
            for hit in &cuts {
                for key in &hit.segment.edges {
                    match affected.iter_mut().find(|(k, _)| k == key) {
                        Some(entry) => entry.1 = !hit.segment.muted,
                        None => affected.push((key.clone(), !hit.segment.muted)),
                    }
                }
            }
            let wires: Vec<(Edge, bool)> = affected
                .into_iter()
                .filter_map(|(key, muted)| edges.iter().find(|e| e.key() == key).map(|e| (e.clone(), muted)))
                .collect();
            if action == PathAction::Mute {
                for (mut edge, muted) in wires {
                    edge.muted = muted;
                    self.graph_edit("graph.connect", super::connect_params(&edge))?;
                }
                Ok(())
            } else {
                let wires: Vec<Edge> = wires.into_iter().map(|(e, _)| e).collect();
                self.remove_wires(&wires)
            }
        })();
        self.finish_graph_edit(cx);
        result
    }

    /// `delete_visual_selection`: the wires keep their connections.
    pub fn delete_selected_reroutes(&mut self) -> Result<()> {
        let Some((tab, ids)) = self.graph.selected_reroutes.take() else {
            return Ok(());
        };
        if self.tab != Some(tab) {
            return Ok(());
        }
        let Some(mut layout) = self.state.layout.tabs.get(&tab).cloned() else { return Ok(()) };
        let before = layout.graph_visual.clone();
        for id in &ids {
            layout.graph_visual.remove_reroute(id);
        }
        if layout.graph_visual == before {
            return Ok(());
        }
        self.request_graph_visual(tab, layout.graph_visual)
    }

    /// GraphWorkspaceTools.add_reroute: a double-click on a wire inserts one
    /// reroute into the drawn segment nearest the click (a shared fan-out
    /// stem gets one shared reroute) and selects it.
    fn add_reroute(&mut self, d: &Diagram, key: &str, p: Pos) -> Result<()> {
        let (Some(tab), Some(graph)) = (self.tab, self.connection.client.graph()) else { return Ok(()) };
        let nearest = d
            .hops
            .iter()
            .filter(|hop| hop.segment.edges.iter().any(|k| k == key))
            .flat_map(|hop| hop.points.windows(2).map(move |s| (hop, geo::distance_to_segment(vec2(p), vec2(s[0]), vec2(s[1])))))
            .min_by(|a, b| a.1.total_cmp(&b.1));
        let Some((hop, _)) = nearest else { return Ok(()) };
        let edges = graph.edges.clone();
        let cut = topology::Cut { segment: hop.segment.clone(), position: self.laid_tile_point(d.workspace(p)) };
        let Some(mut layout) = self.state.layout.tabs.get(&tab).cloned() else { return Ok(()) };
        let ids = layout.graph_visual.insert_reroutes(&edges, &[cut]);
        self.graph.selected_reroutes = Some((tab, ids.into_iter().collect()));
        self.request_graph_visual(tab, layout.graph_visual)
    }

    /// Move a reroute; new reroutes come from `GraphVisual::insert_reroutes`.
    fn waypoint_edit(&mut self, id: &str, position: [f32; 2]) -> Result<()> {
        let tab = self
            .tab
            .ok_or_else(|| anyhow::anyhow!("Missing graph tab"))?;
        let Some(mut layout) = self.state.layout.tabs.get(&tab).cloned() else { return Ok(()) };
        let Some(waypoint) = layout.graph_visual.reroutes.get_mut(id) else { return Ok(()) };
        waypoint.position = position;
        self.request_graph_visual(tab, layout.graph_visual)
    }

    pub(crate) fn socket_bounds_at(
        &self,
        area: [f32; 4],
        projection: (f32, f32, f32),
    ) -> Vec<[f32; 4]> {
        let Some(tab) = self.tab else {
            return Vec::new();
        };
        self.build_diagram(tab, area, projection, false)
            .sockets
            .iter()
            .filter(|s| s.shown)
            .map(|s| {
                let half_w = s.hit / 2. + 4.;
                let half_h = s.height() / 2. + 4.;
                [s.center.x - half_w, s.center.y - half_h, half_w * 2., half_h * 2.]
            })
            .collect()
    }

    #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
    pub(crate) fn graph_socket_position(
        &self,
        win: &Window,
        node: &str,
        port: &str,
        output: bool,
    ) -> Option<Point<Pixels>> {
        let tab = self.tab?;
        let area = self.tab_area(tab)?;
        let d = self.build_diagram(tab, area, self.sheet_projection(win, area), false);
        let s = d
            .sockets
            .iter()
            .find(|s| s.node == node && s.port == port && s.output == output)?;
        Some(self.graph.diagram_origin.get() + point(px(s.center.x), px(s.center.y)))
    }

    /// For terminal-bench trials: this frame's shown sockets (node, output,
    /// centre in diagram points) and the worst gap between a keyed wire's
    /// ends and its two sockets, over that many wires. Builds a wired
    /// diagram, so a trial takes its [`take_bench_counts`] first.
    #[cfg(all(target_os = "macos", feature = "terminal-bench"))]
    pub(crate) fn port_probe(&self, tab: u64, area: [f32; 4], projection: (f32, f32, f32))
        -> (Vec<(String, bool, [f32; 2])>, f32, usize) {
        let d = self.build_diagram(tab, area, projection, true);
        let sockets = d.sockets.iter().filter(|s| s.shown).map(|s| (s.node.clone(), s.output, [s.center.x, s.center.y])).collect();
        let edges = self.connection.client.graph().map(|g| g.edges.as_slice()).unwrap_or_default();
        let center = |node: &str, port: &str, output: bool| {
            d.sockets.iter().find(|s| s.node == node && s.port == port && s.output == output).map(|s| s.center)
        };
        let gap = |a: Pos, b: Pos| (a.x - b.x).hypot(a.y - b.y);
        let (mut worst, mut wires) = (0f32, 0);
        for w in d.wires.iter().filter(|w| !w.key.is_empty()) {
            let Some(e) = edges.iter().find(|e| e.key() == w.key) else { continue };
            let (Some(a), Some(b), Some(&first), Some(&last)) =
                (center(&e.from, &e.from_port, true), center(&e.to, &e.to_port, false), w.points.first(), w.points.last())
            else { continue };
            worst = worst.max(gap(first, a)).max(gap(last, b));
            wires += 1;
        }
        (sockets, worst, wires)
    }

    /// The wires, as the workspace's bottom layer:, they pass behind panes,
    /// which are translucent. Message markers are drawn on top of them.
    pub(crate) fn graph_wires(&self, paint: Rc<Diagram>) -> impl IntoElement {
        let tab = self.tab.unwrap();
        let origin = self.graph.diagram_origin.clone();
        let live = &self.graph.live;
        let graph = self.connection.client.graph();
        let pulses: Vec<_> = live.flow.pulses.iter().map(|p| PulseMarker::capture(graph, p)).collect();
        let keep: std::collections::BTreeSet<_> = live.flow.queued_routes()
            .map(|(edge, revision)| (edge.to_owned(), revision))
            .chain(live.flow.pulses.iter().filter(|p| p.failed).map(|p| (p.edge.clone(), p.edge_revision)))
            .collect();
        let blink = live.flow.blink;
        let routes = live.routes.clone();
        canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                origin.set(bounds.origin);
                let o = bounds.origin;
                paint_routes(window, bounds, &paint.strokes, [paint.origin.x, paint.origin.y], paint.scale.x, &paint.wires, 1., &Cover::default());
                // Cache painted routes for failures after a disconnect.
                let mut routes = routes.borrow_mut();
                routes.retain(|key, _| keep.contains(key));
                for wire in &paint.wires {
                    let Some(revision) = wire.revision else { continue };
                    routes.insert((wire.key.clone(), revision), (tab, wire.points.iter().map(|&p| paint.workspace(p)).collect()));
                }
                for (_, at, waiting) in &paint.indicators {
                    paint_indicator(window, o, *at, waiting, blink, 1.);
                }
                for marker in &pulses {
                    let pulse = &marker.pulse;
                    let Some((points, source, detached)) = paint.pulse_route(pulse, tab, &routes) else {
                        pulse.route_missing();
                        continue;
                    };
                    let total = length(&points);
                    if !total.is_finite() || total <= 0. {
                        pulse.route_missing();
                        continue;
                    }
                    paint_pulse(window, cx, o, &paint.wires, &points, total, marker, source, detached, paint.scale.x.max(1.), paint.scale.x, 1., 1., &Cover::default());
                }
                // Keep hit targets in the input overlay and ink under the sheet.
                for socket in paint.sockets.iter().filter(|s| s.shown) {
                    socket.for_each_dot(|at, color| socket_dot(window, o, at, 4., color));
                }
            },
        )
        .absolute()
        .size_full()
    }

    pub(crate) fn graph_handles(&self, d: &Diagram, opacity: f32) -> impl IntoElement {
        let mut view = div().absolute().inset_0().overflow_hidden().opacity(opacity);
        for (id, pos) in &d.handles {
            let selected = self
                .graph
                .selected_reroutes
                .as_ref()
                .is_some_and(|(tab, ids)| Some(*tab) == self.tab && ids.contains(id));
            view = view.child(reroute_dot(*pos, 1., if selected { rgb(AMBER) } else { default_color(true) }));
        }
        view
    }

    fn socket_drag(&self, start: &Diagram, s: &Socket, p: Pos, move_output: bool) -> Drag {
        let mut wires = Vec::new();
        if (!s.output || move_output)
            && let Some(graph) = self.connection.client.graph()
        {
            wires = graph.edges.iter().filter(|edge| s.matches(edge)).cloned().collect();
        }
        if wires.is_empty() {
            Drag::Wire { node: s.node.clone(), port: s.port.clone(), output: s.output, tip: p }
        } else {
            let mut picked = None;
            if !s.output && wires.len() > 1 {
                picked = start.pick_candidate(&wires, p);
                if let Some(key) = picked.clone()
                    && distance(s.center, p) >= 12.
                {
                    wires.retain(|e| e.key() == key);
                    picked = None;
                }
            }
            Drag::Reconnect {
                wires,
                output: s.output,
                pressed: p,
                start: s.center,
                tip: p,
                revision: self.state.revision,
                picked,
            }
        }
    }

    fn drop_graph_drag(&mut self, d: &Diagram, tab: u64, p: Pos, e: &MouseUpEvent, win: &Window, cx: &mut Context<Self>) {
        let drag = self.graph.drag.take();
        if !self.on_canvas(e.position, win) || self.tab != Some(tab) {
            if drag.is_some() {
                cx.notify();
            }
            return;
        }
        let result = match drag {
            Some(Drag::Wire { node, port, output, .. }) => {
                if let Some(target) = d.socket(p, !output, Some(&node)) {
                    let (from, from_port, to, to_port) = if output {
                        (&node, &port, &target.node, &target.port)
                    } else {
                        (&target.node, &target.port, &node, &port)
                    };
                    let (source, target) = ((from.clone(), from_port.clone()), (to.clone(), to_port.clone()));
                    self.connect_compact(super::wire_menu::PortChoice::new(source, target, &d.compact, e.position));
                    Ok(())
                } else {
                    Ok(())
                }
            }
            Some(Drag::Reconnect { wires, output, start, pressed, revision, .. }) => {
                if let Some(target) = d.socket(p, output, None) {
                    let compact = d.compact.contains(&target.node);
                    if (output || wires.len() == 1)
                        && distance(pressed, p) >= 1.
                        && let Some(choice) = super::wire_menu::PortChoice::reconnect(
                            wires,
                            output,
                            (target.node.clone(), target.port.clone()),
                            compact,
                            tab,
                            revision,
                            e.position,
                        )
                    {
                        self.connect_compact(choice);
                    }
                    Ok(())
                } else if distance(start, p) >= 12. && (output || wires.len() == 1) {
                    // Blender's rule: dropping dragged wires on empty space
                    // disconnects them. Several wires on an input wait until the
                    // pointer picks one (pick_input).
                    self.graph_step(cx, |ui| ui.remove_wires(&wires))
                } else {
                    Ok(())
                }
            }
            Some(Drag::Inspect { key, start }) => {
                if distance(start, p) < 6. {
                    self.schedule_history(key, win, cx);
                }
                Ok(())
            }
            Some(Drag::Waypoint { id, start, grab_offset, .. }) => match waypoint_drop(start, p, grab_offset) {
                Some(center) => self.graph_step(cx, |ui| {
                    let at = ui.laid_tile_point(d.workspace(center));
                    ui.waypoint_edit(&id, at)
                }),
                None => Ok(()),
            },
            None => Ok(()),
        };
        self.result(result, cx);
        cx.notify();
    }

    pub(crate) fn clear_wire_hover(&mut self, cx: &mut Context<Self>) {
        if self.graph.hovered.take().is_some() {
            cx.notify();
        }
    }

    pub(crate) fn graph_input_tab(&mut self, tab: Option<u64>) {
        if self.graph.input_tab != tab {
            self.graph.input_tab = tab;
            self.cancel_history_click();
            self.graph.hovered = None;
        }
    }

    pub(crate) fn graph_paths(&self, diagram: Rc<Diagram>, hit: GraphHit, cx: &Context<Self>) -> impl IntoElement {
        let ui = cx.weak_entity();
        let tab = self.tab.unwrap();
        let local = |ui: &Desktop, at| {
            let v = ui.unproject_wall(at) - ui.graph.diagram_origin.get();
            point(f32::from(v.x), f32::from(v.y))
        };
        canvas(|_, _, _| (), move |_, _, win, _| {
            let wheel = ui.clone();
            win.on_mouse_event(move |_: &ScrollEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture {
                    let _ = wheel.update(cx, |ui, cx| {
                        ui.cancel_history_click();
                        ui.clear_wire_hover(cx);
                    });
                }
            });
            let exit = ui.clone();
            win.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture {
                    let _ = exit.update(cx, |ui, cx| ui.clear_wire_hover(cx));
                }
            });
            let press = ui.clone();
            let paths = diagram.clone();
            win.on_mouse_event(move |e: &MouseDownEvent, phase, win, cx| {
                if phase != DispatchPhase::Capture { return; }
                let _ = press.update(cx, |ui, cx| {
                    ui.cancel_history_click();
                    ui.clear_wire_hover(cx);
                });
                if e.button != MouseButton::Right
                    || !hit.get().is_some_and(|id| id.is_hovered(win)) { return; }
                let _ = press.update(cx, |ui, cx| {
                    if ui.tab != Some(tab) || !ui.on_canvas(e.position, win) || ui.graph.drag.is_some() { return; }
                    let p = local(ui, e.position);
                    let native = win.is_control_click();
                    let Some(cut) = CutGesture::begin(tab, e, native, p) else { return };
                    // Control-left on an output moves its wires just like Alt-left.
                    if let Some(s) = cut.output(&paths)
                        && let drag @ Drag::Reconnect { .. } = ui.socket_drag(&paths, s, p, true)
                    {
                        ui.graph.drag = Some(drag);
                    }
                    ui.cancel_history_click();
                    ui.graph.wire_press = None;
                    ui.graph.hovered = None;
                    ui.graph.cut = Some(cut);
                    cx.stop_propagation();
                    cx.notify();
                });
            });
            let motion = ui.clone();
            win.on_mouse_event(move |e: &MouseMoveEvent, phase, win, cx| {
                if phase != DispatchPhase::Capture { return; }
                let _ = motion.update(cx, |ui, cx| {
                    if matches!(&ui.graph.drag, Some(Drag::Inspect { start, .. })
                        if distance(*start, local(ui, e.position)) >= 6. || e.pressed_button != Some(MouseButton::Left))
                    {
                        ui.cancel_history_click();
                        cx.notify();
                    }
                    if !ui.graph.hit.get().is_some_and(|id| id.is_hovered(win)) {
                        ui.clear_wire_hover(cx);
                    }
                    let Some(cut) = &ui.graph.cut else { return };
                    if e.pressed_button != Some(MouseButton::Right) || ui.tab != Some(cut.tab) {
                        ui.graph.cut = None;
                        ui.graph.drag = None;
                    } else {
                        let p = local(ui, e.position);
                        ui.graph.cut.as_mut().unwrap().extend(e.position, p);
                        if let Some(Drag::Reconnect { tip, .. }) = &mut ui.graph.drag { *tip = p; }
                    }
                    cx.stop_propagation();
                    cx.notify();
                });
            });
            win.on_mouse_event(move |e: &MouseUpEvent, phase, win, cx| {
                if phase != DispatchPhase::Capture || e.button != MouseButton::Right { return; }
                let _ = ui.update(cx, |ui, cx| {
                    let Some(mut cut) = ui.graph.cut.take() else { return };
                    cx.stop_propagation();
                    cx.notify();
                    if e.click_count == 0 || ui.tab != Some(cut.tab) {
                        ui.graph.drag = None;
                        return;
                    }
                    let p = local(ui, e.position);
                    cut.extend(e.position, p);
                    if let Some(down) = cut.click {
                        // Replay after GPUI restores its listeners, with the physical
                        // Control-left release already accounted for.
                        ui.graph.drag = None;
                        let mut up = e.clone();
                        up.modifiers = down.modifiers;
                        win.defer(cx, move |win, cx| {
                            win.dispatch_event(gpui::PlatformInput::MouseDown(down), cx);
                            win.dispatch_event(gpui::PlatformInput::MouseUp(up), cx);
                        });
                    } else if ui.graph.drag.is_some() {
                        ui.drop_graph_drag(&diagram, tab, p, e, win, cx);
                    } else {
                        let result = ui.cut_links(&diagram, &cut.points, cut.action, win, cx);
                        ui.result(result, cx);
                    }
                });
            });
        }).absolute().size_full()
    }

    pub(crate) fn graph_diagram(&self, win: &Window, d: Rc<Diagram>, hit: GraphHit, cx: &mut Context<Self>) -> impl IntoElement {
        let tab = self.tab.unwrap();
        let editable = self.graph_editable(win);
        let bounds = self.graph.diagram_origin.clone();
        let mut view = div()
            .id("graph-diagram")
            .absolute()
            .inset_0()
            .when(self.graph.open, |view| view.occlude())
            .child(canvas(move |bounds, win, _| {
                hit.set(Some(win.insert_hitbox(bounds, gpui::HitboxBehavior::Normal).id));
            }, |_, _, _, _| {}).absolute().size_full())
            .when(self.graph.cut.is_some(), |v| v.cursor(CursorStyle::Crosshair))
            .overflow_hidden();
        for s in d.sockets.iter().filter(|s| s.shown && !s.covered) {
            let tip = s.label.clone();
            let height = s.height();
            view = view.child(
                div()
                    .id(SharedString::from(format!(
                        "socket-{}-{}-{}",
                        s.node, s.output, s.port
                    )))
                    .absolute()
                    .left(px(s.center.x - s.hit / 2.))
                    .top(px(s.center.y - height / 2.))
                    .w(px(s.hit))
                    .h(px(height))
                    .cursor(CursorStyle::Crosshair)
                    // Half of a port lies over its pane. A finger there draws
                    // a wire instead of scrolling the terminal or page.
                    .when(self.touch.enabled && editable, |socket| {
                        socket.child(self.touch_control_surface())
                    })
                    .when(!tip.is_empty(), |socket| {
                        socket.tooltip(move |_, cx| cx.new(|_| status::Hint(tip.clone())).into())
                    }),
            );
        }
        if !d.previews.is_empty() {
            let overlay = d.clone();
            view = view.child(
                canvas(|_, _, _| (), move |bounds, _, window, _| {
                    for preview in &overlay.previews {
                        paint_wire(window, bounds.origin, preview, 1., 1., &Cover::default());
                    }
                    if let Some((center, color, width)) = overlay.ring {
                        ring(window, bounds.origin, center, 9., width, color);
                    }
                })
                .absolute()
                .size_full(),
            );
        }
        if let Some(cut) = self.graph.cut.as_ref().filter(|c| c.points.len() > 1 && self.graph.drag.is_none()) {
            // Graffitty draws the gesture path in its overlay, over the
            // panes.
            let points = cut.points.clone();
            view = view.child(
                canvas(|_, _, _| (), move |bounds, _, window, _| {
                    polyline(window, bounds.origin, &points, 2., rgb(0xff8585));
                })
                .absolute()
                .size_full(),
            );
        }
        if let Some(hint) = self.edge_hint_view(win) {
            view = view.child(hint);
        }
        let local = move |ui: &Desktop, p: Point<Pixels>| {
            let v = ui.unproject_wall(p) - bounds.get();
            point(f32::from(v.x), f32::from(v.y))
        };
        let start = d.clone();
        let down = local.clone();
        if self.graph.open {
            view = view.on_scroll(cx.listener(Self::canvas_scroll));
        }
        for button in [MouseButton::Middle, MouseButton::Right] {
            let paths = d.clone();
            let local = local.clone();
            view = view.on_mouse_down(button, cx.listener(move |ui, e: &MouseDownEvent, win, cx| {
                ui.cancel_history_click();
                ui.graph.wire_press = None;
                ui.graph.hovered = None;
                // Graffitty checks reroutes first: a plain right-click on one
                // opens its menu, keeping a selection that includes it.
                if button == MouseButton::Right && e.modifiers == Modifiers::default()
                    && ui.graph.drag.is_none() && ui.graph.cut.is_none() && ui.on_canvas(e.position, win)
                    && let Some(tab) = ui.tab
                    && let Some((id, _)) = paths.handles.iter().find(|(_, v)| distance(**v, local(ui, e.position)) < 10.)
                {
                    ui.graph.selected_reroutes = Some(super::wire_menu::menu_selection(ui.graph.selected_reroutes.take(), tab, id));
                    ui.open_reroute_menu(e.position, win, cx);
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if button == MouseButton::Right && e.modifiers == Modifiers::default()
                    && ui.on_canvas(e.position, win) && ui.pane_at(e.position, win, cx).is_none()
                    // A touch hold (delivered as right-click) reaches 24 points.
                    && let Some((key, _)) = paths.menu_segment(local(ui, e.position), ui.touch.enabled)
                {
                    ui.graph.wire_press = Some((key.to_owned(), e.position));
                }
                if !ui.graph.open && ui.graph.wire_press.is_none() { return; }
                if ui.switching_camera() {
                    ui.graph.wire_press = None;
                    cx.stop_propagation();
                    return;
                }
                ui.pan = Some((button, e.position));
                cx.stop_propagation();
            }));
        }
        let paths = d.clone();
        let up = local.clone();
        view = view.on_mouse_up(MouseButton::Right, cx.listener(move |ui, e: &MouseUpEvent, win, cx| {
            if let Some((key, _)) = ui.graph.wire_press.take()
                && ui.on_canvas(e.position, win) && ui.pane_at(e.position, win, cx).is_none()
                && paths.menu_segment(up(ui, e.position), ui.touch.enabled).is_some_and(|(hit, _)| hit == key)
            {
                ui.graph.wire_menu = Some((key, e.position));
                cx.stop_propagation();
                cx.notify();
            }
        })).on_mouse_up_out(MouseButton::Right, cx.listener(move |ui, _, _, _| {
            ui.graph.wire_press = None;
        }));
        let view = view.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |ui, e: &MouseDownEvent, win, cx| {
                if !ui.on_canvas(e.position, win) || ui.tab != Some(tab) { return; }
                let p = down(ui, e.position);
                ui.cancel_history_click();
                ui.graph.hovered = None;
                let over_pane = ui.pane_at(e.position, win, cx);
                // Shift selects text even where a socket overlaps the terminal.
                if (e.modifiers.shift || (crate::direct_touch::is_synthesizing() && ui.touch.shift_drag_selects())) && !ui.graph.open
                    && let Some(key) = over_pane.as_deref()
                    && pane_id::parse(key).is_some_and(|id| id < pane_id::CHROMIUM_BASE)
                    && let Some((area, rect)) = ui.tab_area(tab).zip(ui.pane_rects.get(key))
                    && let Some([_, y]) = ui.canvas_point(e.position, win)
                    && y >= ui.displayed_pane_rect(key, *rect, area)[1] + pane_header::HEIGHT
                {
                    return;
                }
                // Graffitty keeps the selection on empty canvas; a plain click
                // on a reroute or a pane replaces it, Shift adds to it.
                let on_handle = start.handles.iter().any(|(_, v)| distance(*v, p) < 10.);
                if !e.modifiers.shift && (on_handle || over_pane.is_some()) {
                    ui.graph.selected_reroutes = None;
                }
                if let Some(key) = start.clicked_indicator(p, &e.modifiers, over_pane.is_some()) {
                    // Graffitty checks queue indicators before sockets and opens
                    // the inspector at once; the indicator sits within a socket's
                    // reach of its source.
                    ui.inspect_wire(key.to_owned());
                } else if let Some((id, center)) = start.handles.iter().find(|(_, v)| distance(**v, p) < 10.) {
                    if let Some(tab) = ui.tab {
                        let selection = ui.graph.selected_reroutes.get_or_insert_with(|| (tab, Default::default()));
                        if selection.0 != tab {
                            *selection = (tab, Default::default());
                        }
                        selection.1.insert(id.clone());
                    }
                    ui.graph.drag = Some(Drag::Waypoint {
                        id: id.clone(),
                        start: p,
                        grab_offset: *center - p,
                        tip: p,
                    });
                } else if let Some(s) = start.pressed_socket(p) {
                    ui.graph.drag = Some(ui.socket_drag(&start, s, p, e.modifiers.control || e.modifiers.alt));
                } else if over_pane.is_none()
                    && segment_available(p, e.modifiers, direct_touch::is_synthesizing(), &ui.graph.resize_regions)
                    && let Some(segment) = start.nearest_segment(p)
                {
                    // Wires pass behind panes; a click on a pane is the pane's.
                    if e.click_count == 2 {
                        let key = segment.0.to_owned();
                        let result = ui.graph_step(cx, |ui| ui.add_reroute(&start, &key, p));
                        ui.result(result, cx);
                    } else {
                        ui.graph.drag = Some(Drag::Inspect {
                            key: segment.0.to_owned(),
                            start: p,
                        });
                    }
                } else if e.modifiers.shift
                    && editable
                    && !ui.graph.open
                    && let Some(tab) = ui.tab
                    && let Some(key) = over_pane.clone()
                    && ui.connection.client.graph().is_some_and(|g| g.nodes.iter().any(|n| n.node == key))
                    // GraphWorkspaceTools._input: Shift over a terminal's
                    // content selects text; graph selection is on headers.
                    && ui.canvas_point(e.position, win).zip(ui.shown_pane_rect(&key)).is_some_and(|([_, y], r)| y < r[1] + 38.)
                {
                    // Shift-click toggles a graph node in Overview's selection.
                    let selection = ui.graph.selected_reroutes.get_or_insert_with(|| (tab, Default::default()));
                    if selection.0 != tab {
                        *selection = (tab, Default::default());
                    }
                    if !selection.1.remove(&key) {
                        selection.1.insert(key);
                    }
                } else if !ui.graph.open {
                    return;
                } else if let Some(key) = over_pane {
                    if e.modifiers.shift
                        && let Some(tab) = ui.tab
                        && ui.connection.client.graph().is_some_and(|g| g.nodes.iter().any(|n| n.node == key))
                    {
                        // Graffitty: Shift-click toggles a graph node in the
                        // selection.
                        let selection = ui.graph.selected_reroutes.get_or_insert_with(|| (tab, Default::default()));
                        if selection.0 != tab {
                            *selection = (tab, Default::default());
                        }
                        if !selection.1.remove(&key) {
                            selection.1.insert(key);
                        }
                    } else if e.click_count == 2
                        && let Some(id) = pane_id::parse(&key)
                    {
                        ui.pane = Some(id);
                        let result = ui.animate_pane_fit(id, win, cx);
                        ui.result(result, cx);
                    } else {
                        ui.start_geometry(
                            pane_drag::Handle::Position(key),
                            e.position,
                            start.scale.x,
                            win,
                        );
                    }
                } else if cfg!(any(target_os = "android", target_os = "ios")) {
                    ui.pan = Some((MouseButton::Left, e.position));
                }
                cx.stop_propagation();
                cx.notify();
            }),
        );
        let motion = local.clone();
        let paths = d.clone();
        let view = view.on_mouse_move(cx.listener(move |ui, e: &MouseMoveEvent, win, cx| {
            let p = motion(ui, e.position);
            // `pick_input`: track the last candidate wire touched while inside
            // the socket, remember it across gaps, and detach it once the
            // pointer leaves the 12-point hit radius.
            if let Some(Drag::Reconnect {
                wires,
                output: false,
                start,
                picked,
                ..
            }) = &mut ui.graph.drag
                && wires.len() > 1
            {
                if let Some(key) = paths.pick_candidate(wires, p) {
                    *picked = Some(key);
                }
                if let Some(key) = picked.clone()
                    && distance(*start, p) >= 12.
                {
                    wires.retain(|e| e.key() == key);
                    *picked = None;
                }
            }
            if let Some(
                Drag::Wire { tip, .. } | Drag::Waypoint { tip, .. } | Drag::Reconnect { tip, .. },
            ) = &mut ui.graph.drag
            {
                if e.dragging() {
                    *tip = p;
                } else {
                    ui.graph.drag = None;
                }
                cx.notify();
                return;
            }
            ui.hover_wire(&paths, p, e.position, e.pressed_button.is_some(), win, cx);
        }));
        let view=view.on_mouse_up(MouseButton::Left,cx.listener(move|ui,e:&MouseUpEvent,win,cx|{
            let p=local(ui, e.position);
            ui.drop_graph_drag(&d, tab, p, e, win, cx);
        }));
        view.on_mouse_up_out(
            MouseButton::Left,
            cx.listener(|ui, _, _, cx| {
                if ui.graph.drag.take().is_some() {
                    cx.notify();
                }
            }),
        )
    }

    /// Track the wire (or queue indicator) under the pointer. Its hint shows
    /// after 0.5 s; sockets, panes and drags suppress it.
    fn hover_wire(&mut self, d: &Diagram, p: Pos, at: Point<Pixels>, pressed: bool, win: &Window, cx: &mut Context<Self>) {
        let pressed = pressed || self.touch.floating_pressed() || self.graph.cut.is_some();
        let over_pane = !pressed && self.pane_at(at, win, cx).is_some();
        let key = d.hovered_wire(p, pressed, over_pane).map(str::to_owned);
        match (&mut self.graph.hovered, key) {
            (Some((old, position, _)), Some(key)) if *old == key => *position = at,
            (hovered, Some(key)) => {
                let since = std::time::Instant::now();
                *hovered = Some((key, at, since));
                cx.spawn_in(win, async move |ui, cx| {
                    cx.background_executor().timer(std::time::Duration::from_millis(500)).await;
                    let _ = ui.update_in(cx, |ui, win, cx| {
                        if ui.graph.hovered.as_ref().is_some_and(|(_, _, t)| *t == since) {
                            if ui.touch.floating_pressed() || !ui.graph.hit.get().is_some_and(|id| id.is_hovered(win))
                                || !ui.graph_editable(win) || ui.graph.drag.is_some() {
                                ui.graph.hovered = None;
                            }
                            cx.notify();
                        }
                    });
                })
                .detach();
                cx.notify();
            }
            (hovered @ Some(_), None) => {
                *hovered = None;
                cx.notify();
            }
            (None, None) => {}
        }
    }

    /// The edge hint panel, beside the pointer and kept on screen.
    fn edge_hint_view(&self, win: &Window) -> Option<impl IntoElement + use<>> {
        let (key, at, since) = self.graph.hovered.as_ref()?;
        if since.elapsed() < std::time::Duration::from_millis(500) || self.graph.drag.is_some() {
            return None;
        }
        let graph = self.connection.client.graph()?;
        let edge = graph.edges.iter().find(|e| &e.key() == key)?;
        let language = graffitty_client_core::localization::effective(
            None,
            self.settings.settings.language.as_deref().unwrap_or("auto"),
        );
        let text = graffitty_client_core::graph_inspector::edge_hint(&self.graph.live.raw, &hint_key(edge), language);
        if text.is_empty() {
            return None;
        }
        let size = win.viewport_size();
        let origin = self.graph.diagram_origin.get();
        let width = (size.width - origin.x - px(8.)).clamp(px(1.), px(380.));
        let height = (size.height - origin.y - px(8.)).max(px(1.));
        let margin = Edges { left: origin.x + px(4.), top: origin.y + px(4.), right: px(4.), bottom: px(4.) };
        Some(anchored().position(*at + point(px(16.), px(20.))).snap_to_window_with_margin(margin).child(
            div()
                .id("graph-edge-hint")
                .w(width)
                .max_h(height)
                .overflow_hidden()
                .px(px(10.))
                .py(px(8.))
                .rounded(px(8.))
                .bg(rgb(INK))
                .border_1()
                .border_color(rgb(0x436878))
                .text_color(rgb(0xd7e3ea))
                .text_size(px(13.))
                .children(text.lines().map(|line| div().child(line.to_owned()))),
        ))
    }
}

fn at(origin: Point<Pixels>, p: Pos) -> Point<Pixels> {
    origin + point(px(p.x), px(p.y))
}

/// Graffitty draws the graph on its Flat 2D canvas, which blends in linear
/// light (`use_hdr_2d`). An sRGB blend darkens a dimmed or antialiased wire.
fn ink(color: Rgba) -> Background {
    gpui::linear_light_fill(color)
}

fn polyline(window: &mut Window, origin: Point<Pixels>, points: &[Pos], width: f32, color: Rgba) {
    stroke_points(window, origin, points.iter().copied(), width, color);
}

fn stroke_points(window: &mut Window, origin: Point<Pixels>, points: impl Iterator<Item = Pos>, width: f32, color: Rgba) {
    let mut path = PathBuilder::stroke(px(width));
    for (i, p) in points.enumerate() {
        if i == 0 {
            path.move_to(at(origin, p));
        } else {
            path.line_to(at(origin, p));
        }
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, ink(color));
    }
}

fn disc(window: &mut Window, origin: Point<Pixels>, center: Pos, radius: f32, color: Rgba) {
    window.paint_quad(disc_quad(origin, center, radius, color));
}

fn disc_quad(origin: Point<Pixels>, center: Pos, radius: f32, color: Rgba) -> gpui::PaintQuad {
    quad(
        Bounds::new(at(origin, point(center.x - radius, center.y - radius)), size(px(radius * 2.), px(radius * 2.))),
        px(radius),
        ink(color),
        px(0.),
        transparent_black(),
        BorderStyle::Solid,
    )
}

/// Where a pane side's socket column is centred, 6 sheet units outside it.
fn socket_anchor(r: [f32; 4], output: bool) -> [f32; 2] {
    [if output { r[0] + r[2] + 6. } else { r[0] - 6. }, r[1] + r[3] / 2.]
}

/// Paint a socket dot at its exact fractional position.
///
/// Both renderers paint the pane edge unsnapped (`framing::PaneSurface`).
/// A device-pixel-snapped dot moved up to 1 device pixel against that edge
/// whenever zoom or pan slid the pane across a pixel boundary.
fn socket_dot(window: &mut Window, origin: Point<Pixels>, center: Pos, radius: f32, color: Rgba) {
    window.paint_transformed_quad(disc_quad(origin, center, radius, color));
}

/// Adds a ribbon dot to `dot` as one closed subpath; false (nothing added)
/// on a degenerate segment. The ribbon texture stretches independently along
/// and across its local segment.
fn ribbon_dot(dot: &mut PathBuilder, origin: Point<Pixels>, path: &MeasuredPath<'_>, distance: f32, radii: Vec2) -> bool {
    let Some(frame) = ribbon_dot_frame(path, distance) else {
        return false;
    };
    add_ribbon_dot(dot, origin, frame, radii);
    true
}

/// A ribbon dot's center and its local segment's direction; `None` on a
/// degenerate segment.
fn ribbon_dot_frame(path: &MeasuredPath<'_>, distance: f32) -> Option<(Vec2, Vec2)> {
    let i = path.lengths.partition_point(|&d| d < distance).max(1);
    let tangent = path.points.get(i).and_then(|&next| (vec2(next) - vec2(path.points[i - 1])).try_normalize())?;
    Some((vec2(path.at(distance)), tangent))
}

fn add_ribbon_dot(dot: &mut PathBuilder, origin: Point<Pixels>, (center, tangent): (Vec2, Vec2), radii: Vec2) {
    let along = tangent * radii.x;
    let across = tangent.perp() * radii.y;
    let p = |v| at(origin, pos(center + v));
    dot.move_to(p(along));
    // Cubic quarter arcs keep the cardinal points on both radii.
    let k = 0.552_284_8_f32;
    for (a, b) in [(along, across), (across, -along), (-along, -across), (-across, along)] {
        dot.cubic_bezier_to(p(b), p(a + k * b), p(b + k * a));
    }
    dot.close();
}

/// Whether two ribbon dots (`(center, direction)`, `radii` along and across
/// it) certainly do not overlap: the line between their centers or one of
/// their axes separates them. The margin covers the cubic arcs' outward error.
fn ribbon_dots_apart(a: (Vec2, Vec2), b: (Vec2, Vec2), radii: Vec2) -> bool {
    let reach = |n: Vec2, t: Vec2| (radii.x * n.dot(t)).hypot(radii.y * n.dot(t.perp()));
    let margin = 1e-3 * radii.max_element();
    let d = b.0 - a.0;
    [d.normalize_or_zero(), a.1, a.1.perp(), b.1, b.1.perp()]
        .into_iter()
        .any(|n| n != Vec2::ZERO && d.dot(n).abs() > reach(n, a.1) + reach(n, b.1) + margin)
}

/// Vertices one merged ribbon path may reach. GPUI tessellates a path into
/// 16-bit indices, so past 65,535 vertices it fails to build and paints
/// nothing; half of that leaves room for the estimates below.
const RIBBON_RUN_VERTICES: usize = 1 << 15;
/// A ribbon dot's four cubic quarter arcs once flattened, rounded up.
const RIBBON_DOT_VERTICES: usize = 128;

/// Stroke vertices for a subpath of `points` points, rounded up: two per
/// point for the sides plus room for each join and both caps.
fn ribbon_stroke_vertices(points: usize) -> usize {
    4 * points + 4
}

/// Consecutive marks of a compact bundle ribbon painted together.
#[derive(Clone, Debug, PartialEq)]
struct RibbonRun<C> {
    color: C,
    dot: bool,
    /// Each mark's start and its end trimmed to the drawn length. A dot is
    /// centered on its start.
    spans: Vec<(f32, f32)>,
}

/// The drawn `marks` (`geo::RibbonScale::marks`) of a compact bundle ribbon,
/// grouped into runs of consecutive marks with one color and kind, in
/// painter order. Each run is painted as one path of subpaths (rarely a few;
/// see [`ribbon_run_shapes`]), so
/// the scene inserts one bounds per run instead of one per dash: per-dash
/// `paint_path` spent most of a 300-wire compact graph's paint in
/// `BoundsTree::insert`.
///
/// Only neighbours in painter order merge. Marks of another color or kind
/// are never moved across, so overlapping marks keep their order. Marks
/// past `drawn` are skipped. A run closes before its `weight` (estimated
/// vertices) would pass `budget`.
fn ribbon_runs<C: Copy + PartialEq>(
    marks: &[(C, f32, f32, bool)],
    drawn: f32,
    budget: usize,
    weight: impl Fn(bool, f32, f32) -> usize,
) -> Vec<RibbonRun<C>> {
    let mut runs: Vec<RibbonRun<C>> = Vec::new();
    let mut load = 0;
    for &(color, start, end, dot) in marks {
        if start > drawn {
            continue;
        }
        let span = (start, end.min(drawn));
        let cost = weight(dot, span.0, span.1);
        match runs.last_mut() {
            Some(run) if run.color == color && run.dot == dot && load + cost <= budget => {
                run.spans.push(span);
                load += cost;
            }
            _ => {
                runs.push(RibbonRun { color, dot, spans: vec![span] });
                load = cost;
            }
        }
    }
    runs
}

/// The CPU fallback batches marks by color. Apply pane coverage before
/// batching so a run crossing a pane edge can have different alphas.
fn cover_ribbon_marks(
    marks: &mut Vec<(Rgba, f32, f32, bool)>,
    path: &MeasuredPath<'_>,
    drawn: f32,
    radii: Vec2,
    cover: &Cover,
) {
    if cover.rectangles().is_empty() {
        return;
    }
    let spans = geo::covered_ranges(path.points, &path.lengths, |p| vec2(*p), cover.rectangles());
    let mut out = Vec::with_capacity(marks.len());
    for &(color, mut start, end, dot) in marks.iter() {
        if start > drawn {
            continue;
        }
        if dot {
            let center = path.at(start);
            let share = cover.marker_alpha(center.x, center.y, radii.max_element());
            out.push((alpha(color, share), start, end, true));
            continue;
        }
        let end = end.min(drawn);
        let first = spans.partition_point(|&(_, hi)| hi <= start);
        for &(lo, hi) in &spans[first..] {
            if lo >= end {
                break;
            }
            if start < lo {
                out.push((color, start, lo, false));
            }
            out.push((alpha(color, cover.stroke_alpha()), start.max(lo), end.min(hi), false));
            start = hi;
        }
        if start < end {
            out.push((color, start, end, false));
        }
    }
    *marks = out;
}

/// Paints a compact bundle ribbon (`WirePaint::Bundle`): the paths of each
/// [`ribbon_runs`] run ([`ribbon_run_shapes`]). Round dots stay quads, one
/// per dot.
fn paint_ribbon(window: &mut Window, origin: Point<Pixels>, wire: &Wire, styles: &[(Rgba, Pattern)], unit: f32, opacity: f32, connected: f32, cover: &Cover) {
    let path = MeasuredPath::new(&wire.points);
    let scale = geo::RibbonScale::new(path.total(), styles.len(), unit);
    let radii = scale.dot_radii(wire.width);
    let drawn = path.total() * connected.min(1.);
    let mut marks = scale.marks(styles);
    cover_ribbon_marks(&mut marks, &path, drawn, radii, cover);
    paint_marks(window, origin, &path, &marks, drawn, wire.width, radii, opacity);
}

fn paint_marks(
    window: &mut Window, origin: Point<Pixels>, path: &MeasuredPath<'_>,
    marks: &[(Rgba, f32, f32, bool)], drawn: f32, width: f32, radii: Vec2, opacity: f32,
) {
    let weight = |dot: bool, start: f32, end: f32| {
        if dot { RIBBON_DOT_VERTICES } else { ribbon_stroke_vertices(path.stretch(start, end).count()) }
    };
    for run in ribbon_runs(marks, drawn, RIBBON_RUN_VERTICES, weight) {
        let color = alpha(run.color, opacity);
        if run.dot && let Some(radius) = ribbon_disc(radii) {
            for &(start, _) in &run.spans {
                disc(window, origin, path.at(start), radius, color);
            }
            continue;
        }
        ribbon_run_shapes(&run, origin, path, width, radii, |shape| window.paint_path(shape, ink(color)));
    }
}

/// A round ribbon dot's radius: it is drawn as a quad, one per dot. An
/// elliptic dot (`None`) is a subpath of its run's fill path.
fn ribbon_disc(radii: Vec2) -> Option<f32> {
    (radii.x == radii.y).then_some(radii.x)
}

/// `run` as few paths as keep its look, each passed to `emit`: a fill of its
/// dots or a stroke of its spans, each mark a separate subpath.
///
/// Overlapping strokes blend the same in one path or several. Overlapping
/// dots would not: a fill counts their overlap once. A dot that may overlap
/// an earlier dot within reach along the wire starts a new path, so they
/// blend as separate dots did; a wire that loops back onto itself is filled
/// as their union. A path that fails to build is painted mark by mark.
fn ribbon_run_shapes<C>(
    run: &RibbonRun<C>,
    origin: Point<Pixels>,
    path: &MeasuredPath<'_>,
    width: f32,
    radii: Vec2,
    mut emit: impl FnMut(gpui::Path<Pixels>),
) {
    let builder = || {
        if run.dot {
            PathBuilder::fill().with_style(gpui::PathStyle::Fill(gpui::FillOptions::non_zero()))
        } else {
            PathBuilder::stroke(px(width))
        }
    };
    let add = |shape: &mut PathBuilder, (start, end): (f32, f32)| {
        if run.dot {
            ribbon_dot(shape, origin, path, start, radii)
        } else {
            for (i, p) in path.stretch(start, end).enumerate() {
                if i == 0 {
                    shape.move_to(at(origin, p));
                } else {
                    shape.line_to(at(origin, p));
                }
            }
            true
        }
    };
    let mut flush = |shape: PathBuilder, spans: &[(f32, f32)]| match shape.build() {
        Ok(built) => emit(built),
        Err(_) if spans.len() > 1 => {
            for &span in spans {
                let mut one = builder();
                if add(&mut one, span)
                    && let Ok(built) = one.build()
                {
                    emit(built);
                }
            }
        }
        Err(_) => {}
    };
    // Dots this far apart along the wire overlap only where it loops back.
    let reach = 2. * radii.max_element() + 1e-3;
    let mut recent: Vec<(f32, (Vec2, Vec2))> = Vec::new();
    let (mut shape, mut first, mut any) = (builder(), 0, false);
    for (i, &(start, end)) in run.spans.iter().enumerate() {
        if run.dot {
            let Some(frame) = ribbon_dot_frame(path, start) else { continue };
            recent.retain(|&(from, _)| start - from < reach);
            if recent.iter().any(|&(_, other)| !ribbon_dots_apart(other, frame, radii)) {
                flush(std::mem::replace(&mut shape, builder()), &run.spans[first..i]);
                first = i;
                recent.clear();
            }
            recent.push((start, frame));
            add_ribbon_dot(&mut shape, origin, frame, radii);
        } else {
            add(&mut shape, (start, end));
        }
        any = true;
    }
    if any {
        flush(shape, &run.spans[first..]);
    }
}

/// A circle outline whose stroke is centered on `radius`.
fn ring(window: &mut Window, origin: Point<Pixels>, center: Pos, radius: f32, width: f32, color: Rgba) {
    let outer = radius + width / 2.;
    window.paint_quad(quad(
        Bounds::new(at(origin, point(center.x - outer, center.y - outer)), size(px(outer * 2.), px(outer * 2.))),
        px(outer),
        ink(transparent_black().into()),
        px(width),
        color,
        BorderStyle::Solid,
    ));
}

/// `draw_wire`: dots for a paused wire; otherwise a dark underlay with a
/// solid or dashed (10/6) stroke; then the middle arrow. Only the
/// `connected` share from the output is drawn, and the arrow once it is.
fn paint_wire(window: &mut Window, origin: Point<Pixels>, wire: &Wire, opacity: f32, connected: f32, cover: &Cover) {
    if wire.points.len() < 2 || opacity <= 0. || connected <= 0. {
        return;
    }
    let arrow = if reveal::shows(reveal::ARROW, connected) { wire.arrow } else { None };
    match &wire.paint {
        WirePaint::Hidden => return,
        WirePaint::ArrowOnly => {
            if arrow.is_some() {
                let color = alpha(wire.color, opacity);
                with_vec2_points(&wire.points, |points| {
                    paint_arrow(window, origin, points, arrow, color, cover);
                });
            }
            return;
        }
        WirePaint::Bundle { styles, unit, .. } => {
            paint_ribbon(window, origin, wire, styles, *unit, opacity, connected, cover);
            return;
        }
        WirePaint::Line => {}
    }
    let color = alpha(wire.color, opacity);
    let local_connected = reveal::span(wire.reveal_span[0], wire.reveal_span[1], connected);
    if local_connected <= 0. && arrow.is_none() {
        return;
    }
    with_vec2_points(&wire.points, |points| {
        if local_connected >= 1. {
            paint_line(window, origin, wire, points, color, cover);
        } else if local_connected > 0. {
            let mut shown = PAINT_SHOWN.take();
            reveal::trim(points, local_connected, &mut shown);
            if shown.len() >= 2 {
                paint_line(window, origin, wire, &shown, color, cover);
            }
            PAINT_SHOWN.set(shown);
        }
        paint_arrow(window, origin, points, arrow, color, cover);
    });
}

fn solid_marks(path: &MeasuredPath<'_>, color: Rgba, connected: f32, cover: &Cover)
    -> Vec<(Rgba, f32, f32, bool)>
{
    let drawn = path.total() * connected.clamp(0., 1.);
    let mut marks = vec![(color, 0., drawn, false)];
    cover_ribbon_marks(&mut marks, path, drawn, Vec2::ZERO, cover);
    marks
}

/// CPU reroute stems and fallback strokes use the same painted spans as
/// bundles. The dark backing line stays continuous through the dash gaps.
fn line_marks(points: &[Vec2], path: &MeasuredPath<'_>, color: Rgba, dash_unit: Option<f32>, cover: &Cover)
    -> Vec<(Rgba, f32, f32, bool)>
{
    let mut marks = Vec::new();
    if let Some(unit) = dash_unit {
        geo::for_each_dash(points, 10. * unit, 6. * unit, |i, start, end| {
            let a = path.lengths[i];
            let length = path.lengths[i + 1] - a;
            marks.push((color, a + length * start, a + length * end, false));
        });
    } else {
        return solid_marks(path, color, 1., cover);
    }
    cover_ribbon_marks(&mut marks, path, path.total(), Vec2::ZERO, cover);
    marks
}

fn paint_line(window: &mut Window, origin: Point<Pixels>, wire: &Wire, points: &[Vec2], color: Rgba, cover: &Cover) {
    match wire.pattern {
        Pattern::Dotted => {
            let lengths = geo::distances(points);
            let total = lengths.last().copied().unwrap_or(0.);
            let mut distance = 0.;
            while distance < total {
                let center = geo::at_distance(points, &lengths, distance);
                let radius = wire.width * 0.65;
                let share = cover.marker_alpha(center.x, center.y, radius);
                disc(window, origin, pos(center), radius, alpha(color, share));
                distance += 7. * wire.unit;
            }
        }
        Pattern::Solid | Pattern::Dashed => {
            let under = Rgba { r: 0.08, g: 0.13, b: 0.16, a: color.a };
            if !cover.rectangles().is_empty() {
                let mut line = PAINT_LINE.take();
                line.clear();
                line.extend(points.iter().map(|&p| pos(p)));
                let path = MeasuredPath::new(&line);
                let dash = (wire.pattern == Pattern::Dashed).then_some(wire.unit);
                for (ink, width, unit) in [(under, 4. * wire.unit, None), (color, wire.width, dash)] {
                    let marks = line_marks(points, &path, ink, unit, cover);
                    paint_marks(window, origin, &path, &marks, path.total(), width, Vec2::ZERO, 1.);
                }
                PAINT_LINE.set(line);
                return;
            }
            stroke_points(window, origin, points.iter().map(|&p| pos(p)), 4. * wire.unit, under);
            if wire.pattern == Pattern::Solid {
                stroke_points(window, origin, points.iter().map(|&p| pos(p)), wire.width, color);
            } else {
                let mut path = PathBuilder::stroke(px(wire.width));
                geo::for_each_dash(points, 10. * wire.unit, 6. * wire.unit, |i, start, end| {
                    let a = points[i];
                    let delta = points[i + 1] - a;
                    path.move_to(at(origin, pos(a + delta * start)));
                    path.line_to(at(origin, pos(a + delta * end)));
                });
                if let Ok(path) = path.build() {
                    window.paint_path(path, ink(color));
                }
            }
        }
    }
}

fn paint_arrow(window: &mut Window, origin: Point<Pixels>, points: &[Vec2], arrow: Option<f32>, color: Rgba, cover: &Cover) {
    let Some(scale) = arrow else { return };
    if let [tip, left, right] = geo::path_arrow(points, 0.5)[..] {
        // The arrow is 10x8 in sheet units, so it scales with zoom.
        let center = (tip + (left + right) / 2.) / 2.;
        let color = alpha(color, cover.marker_alpha(center.x, center.y, 5. * scale));
        let scaled = |v: Vec2| at(origin, pos(center + (v - center) * scale));
        let mut head = PathBuilder::fill();
        head.move_to(scaled(tip));
        head.line_to(scaled(left));
        head.line_to(scaled(right));
        head.close();
        if let Ok(head) = head.build() {
            window.paint_path(head, ink(color));
        }
    }
}

/// The queue indicator: a clock while the message waits at the source, a
/// dot once the receiver holds it; amber, or red when it failed.
fn paint_indicator(window: &mut Window, origin: Point<Pixels>, center: Pos, waiting: &Waiting, blink: f32, opacity: f32) {
    let a = (0.35 + 0.65 * (0.5 + 0.5 * (blink / 1.2 * std::f32::consts::TAU).cos())) * opacity;
    let mut color = if waiting.failed {
        Rgba { r: 1., g: 0.3, b: 0.3, a }
    } else {
        Rgba { r: 1., g: 0.76, b: 0.35, a }
    };
    if waiting.received {
        disc(window, origin, center, 4., color);
        color.a *= 0.4;
    } else {
        disc(window, origin, center, 6.5, alpha(rgb(INK), opacity));
        polyline(window, origin, &[point(center.x, center.y - 4.), center, point(center.x + 3., center.y + 2.)], 1.5, color);
    }
    ring(window, origin, center, 6.5, 1., color);
}

/// Keep the outgoing tab's icon even after another session replaces the graph.
#[derive(Clone)]
struct PulseMarker {
    pulse: Pulse,
    icon: Option<Rc<graffitty_protocol::graph::Icon>>,
}

impl PulseMarker {
    fn capture(graph: Option<&graffitty_protocol::graph::Snapshot>, pulse: &Pulse) -> Self {
        let icon = graph.filter(|_| !pulse.failed).and_then(|g| pulse_icon(g, &pulse.edge));
        Self { pulse: pulse.clone(), icon: icon.map(Rc::new) }
    }

    fn symbol(&self, frame: PulseFrame) -> Option<&graffitty_protocol::graph::Icon> {
        self.icon.as_deref().filter(|_| !frame.receipt)
    }
}

/// The icon of the output port edge `edge` ("from>to") leaves, if it has one.
fn pulse_icon(graph: &graffitty_protocol::graph::Snapshot, edge: &str) -> Option<graffitty_protocol::graph::Icon> {
    let socket = edge.split('>').next()?;
    let (node, port) = socket.split_once('/').unwrap_or((socket, ""));
    let node = graph.nodes.iter().find(|n| n.node == node)?;
    if let Some(manifest) = &node.manifest {
        return manifest.outputs.iter().find(|p| p.id == port)?.icon.clone();
    }
    node.ports(true).into_iter().find(|p| p.id == port)?.icon
}

/// GraphWireLayer.symbol at the pulse's head: an SVG 20 sheet units square,
/// else its text 18 units tall in the port colour with a 3 px #14212a outline.
#[allow(clippy::too_many_arguments)]
fn paint_pulse_icon(window: &mut Window, cx: &mut App, origin: Point<Pixels>, points: &[Pos], total: f32, head: f32,
    color: Rgba, icon: &graffitty_protocol::graph::Icon, scale: f32) {
    if head > total {
        return;
    }
    let at = MeasuredPath::new(points).at(head);
    let at = origin + point(px(at.x), px(at.y));
    match icon {
        graffitty_protocol::graph::Icon::Svg { svg } => {
            let side = 20. * scale;
            let white = graffitty_mods::Color { r: 1., g: 1., b: 1., a: 1. };
            let Some(image) = mod_panel::svg_icon(svg, white, [side, side], window.scale_factor(), false, cx) else { return };
            let bounds = Bounds::new(at - point(px(side / 2.), px(side / 2.)), size(px(side), px(side)));
            let _ = window.paint_image(bounds, bounds, Corners::default(), image, 0, false);
        }
        graffitty_protocol::graph::Icon::Text { text, font: family } => {
            let size = (18. * scale).round().max(1.);
            let mut style = window.text_style();
            if !family.is_empty() {
                style.font_family = family.clone().into();
            }
            let text: SharedString = text.clone().into();
            let shape = |color: Rgba, window: &mut Window| {
                let run = TextRun { len: text.len(), font: style.font(), color: color.into(), background_color: None, underline: None, strikethrough: None };
                window.text_system().shape_line(text.clone(), px(size), &[run], None)
            };
            let line = shape(color, window);
            let outline = shape(rgb(INK), window);
            let top_left = at - point(line.width / 2., px(size * 0.6));
            for (dx, dy) in [(-1.5, 0.), (1.5, 0.), (0., -1.5), (0., 1.5), (-1., -1.), (1., -1.), (-1., 1.), (1., 1.)] {
                let _ = outline.paint(top_left + point(px(dx), px(dy)), px(size * 1.2), TextAlign::Left, None, window, cx);
            }
            let _ = line.paint(top_left, px(size * 1.2), TextAlign::Left, None, window, cx);
        }
    }
}

/// Draw the same icon, trail, failure cross or receipt on live and captured wires.
#[allow(clippy::too_many_arguments)]
/// `connected`: a pulse shows only where its wire is drawn (`graph_reveal`).
fn paint_pulse(window: &mut Window, cx: &mut App, origin: Point<Pixels>, wires: &[Wire], points: &[Pos], total: f32,
    marker: &PulseMarker, color: Rgba, detached: bool, unit: f32, scale: f32, opacity: f32, connected: f32, cover: &Cover) {
    let pulse = &marker.pulse;
    let frame = pulse.paint_frame(total);
    let shows = |distance: f32| reveal::shows(reveal::along(distance, total), connected);
    // Receipts sit at the input; icons and failures at the head; a trail by dot.
    let placed = reveal::shows(reveal::pulse(frame.receipt, frame.distance, total), connected);
    if !placed && (frame.receipt || pulse.failed || marker.symbol(frame).is_some()) {
        return;
    }
    if let Some(icon) = marker.symbol(frame) {
        let center = MeasuredPath::new(points).at(frame.distance.min(total));
        let opacity = opacity * cover.marker_alpha(center.x, center.y, 10. * scale);
        window.with_element_opacity(Some(opacity), |window| {
            paint_pulse_icon(window, cx, origin, points, total, frame.distance, color, icon, scale);
        });
        return;
    }
    if frame.receipt {
        let center = arrival_marker(wires, &pulse.edge, points, scale);
        let a = frame.opacity * opacity * cover.marker_alpha(center.x, center.y, 6.);
        let tick = [point(center.x - 5., center.y), point(center.x - 1., center.y + 4.), point(center.x + 6., center.y - 5.)];
        polyline(window, origin, &tick, 5., alpha(rgb(INK), a));
        polyline(window, origin, &tick, 2.5, alpha(default_color(true), a));
        return;
    }
    if pulse.failed {
        let a = frame.opacity * opacity;
        let path = MeasuredPath::new(points);
        if detached {
            let trail = Rgba { r: 1., g: 0.45, b: 0.45, a: 0.15 * a };
            if connected >= 1. && cover.rectangles().is_empty() {
                polyline(window, origin, points, unit, trail);
            } else {
                let marks = solid_marks(&path, trail, connected, cover);
                paint_marks(window, origin, &path, &marks, path.total(), unit, Vec2::ZERO, 1.);
            }
        }
        let center = path.at(frame.distance.min(total));
        let a = a * cover.marker_alpha(center.x, center.y, 5.);
        for (dx, dy) in [(4., 4.), (4., -4.)] {
            let line = [point(center.x - dx, center.y - dy), point(center.x + dx, center.y + dy)];
            polyline(window, origin, &line, 4.5, alpha(rgb(INK), a));
            polyline(window, origin, &line, 2., Rgba { r: 1., g: 0x85 as f32 / 255., b: 0x85 as f32 / 255., a });
        }
        return;
    }
    let head = frame.distance;
    let path = MeasuredPath::new(points);
    for i in (0..4).rev() {
        let distance = head - i as f32 * 7.;
        if !(0. ..=total).contains(&distance) || !shows(distance) {
            continue;
        }
        let radius = 3.2 - i as f32 * 0.55;
        let center = path.at(distance);
        let a = (1. - i as f32 * 0.23) * opacity * cover.marker_alpha(center.x, center.y, radius);
        disc(window, origin, center, radius, Rgba { a, ..color });
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: that brings in gpui's `test` macro.
    use super::{
        color, cover_ribbon_marks, Cover, point, preview_pattern, preview_wire_style, rgb, route,
        stem_pattern_and_color, MeasuredPath, wire_color, wire_pattern, Diagram, Hop, PathAction,
        CachedRoute, Pattern, Rgba, Segment, Socket, Vec2, Wire, WirePaint, UNCHOSEN_WIRE,
    };
    use graffitty_protocol::graph::{builtin_ports, Edge, Manifest};

    #[test]
    fn a_bare_wire_yields_only_to_enabled_mouse_bands_and_modifiers() {
        use gpui::{Modifiers, point};
        let plain = Modifiers::default();
        let bands = [[1., 2., 3., 4.], [6., 2., 3., 4.]];
        let p = point(2., 3.);
        assert!(!super::segment_available(p, plain, false, &bands));
        assert!(super::segment_available(p, plain, false, &[]));
        assert!(super::segment_available(p, plain, true, &bands));
        assert!(super::segment_available(point(5., 3.), plain, false, &bands));
        for mods in [
            Modifiers { control: true, ..plain },
            Modifiers { alt: true, ..plain },
            Modifiers { platform: true, ..plain },
            Modifiers { shift: true, ..plain },
        ] {
            assert!(!super::segment_available(p, mods, false, &[]));
        }
    }

    #[test]
    fn only_a_plain_press_opens_a_queue_indicator() {
        use gpui::Modifiers;
        assert!(super::opens_queue_indicator(&Modifiers::default()));
        // Ctrl or Alt over the source socket reconnects its wires; Shift selects.
        for held in [
            Modifiers { control: true, ..Default::default() },
            Modifiers { alt: true, ..Default::default() },
            Modifiers { shift: true, ..Default::default() },
            Modifiers { platform: true, ..Default::default() },
            Modifiers { control: true, alt: true, ..Default::default() },
        ] {
            assert!(!super::opens_queue_indicator(&held), "{held:?}");
        }
    }

    #[test]
    fn pane_occlusion_suppresses_queue_indicator_clicks_and_hover() {
        use gpui::Modifiers;
        use graffitty_client_core::graph_flow::Waiting;
        use std::collections::{BTreeMap, BTreeSet};

        let edge_key = "t1/out>t2/in".to_owned();
        let indicator_pos = point(112., 40.);
        let socket = Socket {
            node: "t1".into(),
            port: "out".into(),
            label: String::new(),
            output: true,
            center: point(104., 40.),
            color: rgb(0x7bd88f),
            line_style: None,
            mode: None,
            shown: true,
            covered: false,
            stack: vec![],
            stack_pitch: 0.,
            hit: 24.,
        };
        let wire = Wire {
            key: edge_key.clone(),
            revision: Some(1),
            points: vec![point(104., 40.), point(220., 40.)],
            color: rgb(0x7bd88f),
            source: rgb(0x7bd88f),
            pattern: Pattern::Solid,
            width: 1.5,
            unit: 1.,
            arrow: Some(1.),
            hops: vec![0],
            bundle: None,
            paint: WirePaint::Line,
            dim_offscreen: false,
            reveal_span: [0., 1.],
        };
        let waiting = Waiting {
            edge: edge_key.clone(),
            edge_revision: 1,
            received: false,
            failed: false,
            ids: BTreeSet::from(["q1".into()]),
        };
        let diagram = Diagram {
            strokes: vec![],
            sockets: vec![socket],
            compact: Default::default(),
            wires: vec![wire],
            previews: vec![],
            hops: vec![],
            handles: BTreeMap::new(),
            indicators: vec![(edge_key.clone(), indicator_pos, waiting)],
            ring: None,
            origin: point(0., 0.),
            scale: point(1., 1.),
        };

        let plain = Modifiers::default();
        // A pane covering the indicator suppresses both click and hover.
        assert_eq!(diagram.clicked_indicator(indicator_pos, &plain, true), None);
        assert_eq!(diagram.hovered_wire(indicator_pos, false, true), None);

        // Unobstructed indicator still wins over its overlapping source socket hit box.
        assert!(diagram.sockets[0].contains(indicator_pos));
        assert_eq!(diagram.clicked_indicator(indicator_pos, &plain, false), Some(edge_key.as_str()));
        assert_eq!(diagram.hovered_wire(indicator_pos, false, false), Some(edge_key.as_str()));
        // Active drags and modifier clicks still suppress indicator hover/click.
        assert_eq!(diagram.hovered_wire(indicator_pos, true, false), None);
        assert_eq!(
            diagram.clicked_indicator(indicator_pos, &Modifiers { control: true, ..Default::default() }, false),
            None,
        );
        // Socket outside the indicator's reach still suppresses plain wire hover.
        assert_eq!(diagram.hovered_wire(point(100., 40.), false, false), None);
        // Wire segment clear of sockets and panes hovers normally, unless covered by a pane.
        assert_eq!(diagram.hovered_wire(point(160., 40.), false, false), Some(edge_key.as_str()));
        assert_eq!(diagram.hovered_wire(point(160., 40.), false, true), None);
    }

    /// Fly Away's sharp graph zooms its vectors (`zoomed`) while the panes
    /// zoom as a texture (`ArrivalZoom::place`): both must land together.
    #[test]
    fn zoomed_graph_lands_where_the_tab_layer_zoom_places_it() {
        use super::TransitionSnapshot;
        use crate::session_transition::ArrivalZoom;
        let at = [[40_f32, 60.], [640., 360.], [1210., 700.5]];
        let snap = TransitionSnapshot {
            sockets: at.iter().map(|&[x, y]| (point(x, y), rgb(0xffffff))).collect(),
            socket_radius: 5.,
            ..Default::default()
        };
        let center = [640_f32, 360.];
        for ratio in [0.5_f32, 0.73, 1.0] {
            let zoom = ArrivalZoom { ratio, opacity: 0.5, center: Some(center), blur: 0. };
            let zoomed = snap.zoomed(center, ratio);
            for ((p, _), &[x, y]) in zoomed.socket_dots().zip(&at) {
                let want = zoom.place([x, y]);
                assert!((p.x - want[0]).abs() < 1e-3 && (p.y - want[1]).abs() < 1e-3, "ratio {ratio}: {p:?} vs {want:?}");
            }
            assert!((zoomed.socket_radius - 5. * ratio).abs() < 1e-5, "sockets shrink with the panes");
        }
        // A Push/Pull ratio inside the layer, then Fly Away's: one combined zoom.
        let twice = snap.zoomed(center, 0.8).zoomed(center, 0.5);
        let once = snap.zoomed(center, 0.4);
        for (a, b) in twice.socket_dots().zip(once.socket_dots()) {
            assert!((a.0.x - b.0.x).abs() < 1e-3 && (a.0.y - b.0.y).abs() < 1e-3);
        }
    }

    fn close(a: Rgba, b: Rgba) -> bool {
        [(a.r, b.r), (a.g, b.g), (a.b, b.b), (a.a, b.a)].iter().all(|(x, y)| (x - y).abs() < 1e-4)
    }

    #[test]
    fn off_center_waypoint_click_selects_and_drag_preserves_grab_offset() {
        let center = point(60., 80.);
        let press = point(66., 78.);
        let offset = center - press;
        assert_eq!(super::waypoint_drop(press, press, offset), None);
        let movement = point(-11., 29.);
        assert_eq!(super::waypoint_drop(press, press + movement, offset), Some(center + movement));
    }

    /// AgentGraphOverlay.draw_markers: the pulse looks up its output port's icon.
    #[test]
    fn a_pulse_finds_its_output_ports_icon() {
        let node: graffitty_protocol::graph::Node = serde_json::from_value(serde_json::json!({
            "node": "t1",
            "manifest": {"name": "n", "inputs": [], "outputs": [
                {"id": "out", "name": "Out", "color": "#ffffff", "icon": {"text": "★"}},
                {"id": "plain", "name": "Plain", "color": "#ffffff"}
            ]}
        })).unwrap();
        let graph = graffitty_protocol::graph::Snapshot { nodes: vec![node], ..Default::default() };
        assert!(matches!(super::pulse_icon(&graph, "t1/out>t2/in"), Some(graffitty_protocol::graph::Icon::Text { .. })));
        assert!(super::pulse_icon(&graph, "t1/plain>t2/in").is_none());
        assert!(super::pulse_icon(&graph, "t9/out>t2/in").is_none());
    }

    #[test]
    fn zoomed_transition_keeps_the_outgoing_pulse_symbol_until_receipt_or_failure() {
        use super::{Pulse, PulseMarker, TransitionSnapshot};
        use graffitty_protocol::graph::{Icon, Snapshot};
        for icon in [
            Icon::Text { text: "★".into(), font: "Symbols".into() },
            Icon::Svg { svg: "<svg><circle r='4'/></svg>".into() },
        ] {
            let node = serde_json::from_value(serde_json::json!({
                "node": "t1", "manifest": {"inputs": [], "outputs": [{"id": "out", "icon": icon}]}
            })).unwrap();
            let graph = Snapshot { nodes: vec![node], ..Default::default() };
            let mut pulse = Pulse {
                event_id: "e".into(), edge: "t1/out>t2/in".into(), edge_revision: 1,
                failed: false, confirmed: true, age: 0.6, clock: Default::default(),
            };
            let marker = PulseMarker::capture(Some(&graph), &pulse);
            let snap = TransitionSnapshot {
                stroke_zoom: 2.,
                pulses: std::rc::Rc::from([(vec![point(0., 0.), point(100., 0.)], 100., marker, rgb(0xffffff), false, 2.)]),
                ..Default::default()
            };
            pulse.age = 1.3;
            let receipt = PulseMarker::capture(Some(&graph), &pulse);
            assert!(receipt.symbol(receipt.pulse.paint_frame(100.)).is_none());
            pulse.confirmed = false;
            pulse.failed = true;
            let failed = PulseMarker::capture(Some(&graph), &pulse);
            assert!(failed.symbol(failed.pulse.paint_frame(100.)).is_none());
            drop(graph);

            let moved = snap.zoomed([0., 0.], 0.75);
            let (points, total, marker, ..) = moved.zoomed_pulse(0).unwrap();
            let frame = marker.pulse.paint_frame(total);
            assert_eq!(marker.symbol(frame), Some(&icon));
            assert_eq!(MeasuredPath::new(&points).at(frame.distance), point(37.5, 0.));
            assert_eq!(moved.stroke_zoom, 1.5);
        }
    }

    /// `_draw_sheet_links`: a wire takes its output socket's color from
    /// the server's ports, grey `#80909e` when paused.
    #[test]
    fn wire_colors_match_reference_per_kind() {
        let ports = builtin_ports("codex", true);
        let cases: [(&str, fn(&mut Edge), u32, Pattern); 5] = [
            ("read", |e| e.read = true, 0x8ecaff, Pattern::Dashed),
            ("send", |e| e.send = true, 0x89ddbd, Pattern::Dashed),
            ("turn_completed", |e| e.turn_completed = true, 0x7bd88f, Pattern::Solid),
            ("waiting", |e| e.send = true, 0xffd47a, Pattern::Solid),
            ("error", |e| e.send = true, 0xff6b6b, Pattern::Solid),
        ];
        for (id, flags, hex, expected) in cases {
            let port = ports.iter().find(|p| p.id == id).unwrap();
            let mut edge = Edge { from: "t1".into(), to: "t2".into(), from_port: id.into(), to_port: "in".into(), ..Default::default() };
            flags(&mut edge);
            let pattern = wire_pattern(&edge, port.line_style, 10.);
            assert_eq!(pattern, expected, "{id}");
            assert!(close(wire_color(color(port, true), pattern), rgb(hex)), "{id}");
            // Muted and expired wires are dotted grey, whatever their port.
            for paused in [Edge { muted: true, ..edge.clone() }, Edge { stop_at: Some(5.), ..edge.clone() }] {
                let pattern = wire_pattern(&paused, port.line_style, 10.);
                assert_eq!(pattern, Pattern::Dotted, "{id}");
                assert!(close(wire_color(color(port, true), pattern), rgb(0x80909e)), "{id}");
                let (ink, marks, length) = super::panel_wire_sample(&paused, Some(port), 10.);
                assert!(close(ink, rgb(0x80909e)), "{id}");
                assert_eq!((marks, length), (9, 2.));
            }
            // The drag and reconnect previews use the same pattern.
            let socket = Socket {
                node: "t1".into(), port: id.into(), label: String::new(), output: true,
                center: point(0., 0.), color: color(port, true), line_style: port.line_style,
                mode: port.mode, shown: true, covered: false, stack: vec![], stack_pitch: 0., hit: 24.,
            };
            assert_eq!(preview_pattern(Some(&socket), None, 10.), expected, "{id}");
        }
        // Ports that declare no color (SystemOne, Parallel, custom nodes)
        // take the server's defaults.
        let manifest = Manifest::decode(serde_json::json!({"inputs":[{"id":"in"}],"outputs":[{"id":"out","line_style":"solid"}]})).unwrap();
        assert!(close(color(&manifest.outputs[0], true), rgb(0x89ddbd)));
        assert!(close(color(&manifest.inputs[0], false), rgb(0x8ecaff)));
    }

    #[test]
    fn compressed_ribbon_dot_paths_leave_gaps_on_both_axes() {
        let styles = [(rgb(0x89ddbd), Pattern::Dotted)];
        for vertical in [false, true] {
            let end = if vertical { point(0., 32.) } else { point(32., 0.) };
            let points = [point(0., 0.), point(0., 0.), end];
            let path = MeasuredPath::new(&points);
            let scale = super::geo::RibbonScale::new(path.total(), styles.len(), 2.);
            for width in [16., 20.] {
                let radii = scale.dot_radii(width);
                let marks = scale.marks(&styles);
                assert_eq!(marks.len(), 4);
                for (i, (_, center, _, dot)) in marks.into_iter().enumerate() {
                    assert!(dot);
                    let mut dot = super::PathBuilder::fill();
                    assert!(super::ribbon_dot(&mut dot, Default::default(), &path, center, radii));
                    let shape = dot.build().unwrap();
                    let bounds = shape.bounds;
                    let (start, length, thickness) = if vertical {
                        (bounds.origin.y, bounds.size.height, bounds.size.width)
                    } else {
                        (bounds.origin.x, bounds.size.width, bounds.size.height)
                    };
                    assert!((f32::from(start) - (8. * i as f32 + 1.5)).abs() < 0.01);
                    assert!((f32::from(length) - 5.).abs() < 0.01);
                    assert!((f32::from(thickness) - width * 5. / 8.).abs() < 0.01);
                }
            }
        }
    }

    fn ribbon_mark(color: u32, start: f32, end: f32, dot: bool) -> (Rgba, f32, f32, bool) {
        (rgb(color), start, end, dot)
    }

    #[test]
    fn detached_failure_trail_stops_at_the_reveal_and_fades_under_panes() {
        let points = [point(0., 0.), point(10., 0.), point(10., 30.)];
        let path = MeasuredPath::new(&points);
        let spans = |cover| super::solid_marks(&path, rgb(1), 0.5, &cover)
            .into_iter().map(|(c, a, b, _)| (a, b, c.a)).collect::<Vec<_>>();
        assert_eq!(spans(Cover::default()), [(0., 20., 1.)]);
        let pane = Cover::under_panes(0.5, 1., [[5., -5., 10., 30.]]);
        assert_eq!(spans(pane), [(0., 5., 1.), (5., 20., 0.)]);
    }

    #[test]
    fn live_wire_arrows_and_mid_arrival_routes_follow_the_halfway_reveal_threshold() {
        use graffitty_scene_core::{graph_geometry as geo, graph_reveal as reveal, wire_gpu};

        let first = [Vec2::ZERO, Vec2::new(100., 0.)];
        let second = [Vec2::ZERO, Vec2::new(0., 100.)];
        let mut strokes = wire_gpu::pack(&first, None, [1.; 4], 1.5, 0);
        let mut drawn = Vec::new();

        // At 0.25, the initial wire draws a quarter of its length and hides its mid-path arrow.
        reveal::strokes(&strokes, 0.25, &mut drawn);
        assert_eq!(drawn.len(), 1);
        assert_eq!(drawn[0][3][3], -25.);
        assert_eq!(geo::path_arrow(&first, reveal::ARROW).len(), 3);
        assert!(!reveal::shows(reveal::ARROW, 0.25));

        // A second wire routed mid-arrival shares the exact same reveal fraction and arrow threshold.
        strokes.extend(wire_gpu::pack(&second, None, [1.; 4], 1.5, 0));
        assert_eq!(geo::path_arrow(&second, reveal::ARROW).len(), 3);
        for (connected, expected_len, arrow_visible) in [
            (0.25_f32, -25.0_f32, false),
            (0.5, -50.0, true),
            (0.75, -75.0, true),
            (1.0, -100.0, true),
        ] {
            reveal::strokes(&strokes, connected, &mut drawn);
            assert_eq!(drawn.len(), 2, "connected={connected}");
            assert_eq!(drawn[0][3][3], expected_len, "first wire at connected={connected}");
            assert_eq!(drawn[1][3][3], expected_len, "mid-arrival wire at connected={connected}");
            assert_eq!(reveal::shows(reveal::ARROW, connected), arrow_visible, "arrow at connected={connected}");
        }
    }

    #[test]
    fn detached_failure_trail_waits_for_marker_threshold_then_grows_around_bend() {
        use graffitty_scene_core::graph_reveal as reveal;

        let points = [point(0., 0.), point(10., 0.), point(10., 30.)];
        let path = MeasuredPath::new(&points);
        let marker_fraction = 0.2_f32;
        assert!(!reveal::shows(marker_fraction, 0.1));
        assert!(!reveal::shows(marker_fraction, 0.15));
        assert!(reveal::shows(marker_fraction, 0.4));
        assert!(reveal::shows(marker_fraction, 0.5));

        let at_40 = super::solid_marks(&path, rgb(1), 0.4, &Cover::default());
        let at_50 = super::solid_marks(&path, rgb(1), 0.5, &Cover::default());
        assert_eq!(at_40.iter().map(|&(_, a, b, _)| (a, b)).collect::<Vec<_>>(), [(0., 16.)]);
        assert_eq!(at_50.iter().map(|&(_, a, b, _)| (a, b)).collect::<Vec<_>>(), [(0., 20.)]);

        let mut trimmed = Vec::new();
        reveal::trim(&[Vec2::ZERO, Vec2::new(10., 0.), Vec2::new(10., 30.)], 0.5, &mut trimmed);
        assert_eq!(trimmed, [Vec2::ZERO, Vec2::new(10., 0.), Vec2::new(10., 10.)]);
    }

    #[test]
    fn faded_reroute_stems_keep_dash_phase_after_crossing_a_pane() {
        let points = [Vec2::ZERO, Vec2::new(40., 0.)];
        let line = points.map(super::pos);
        let path = MeasuredPath::new(&line);
        let cover = Cover::under_panes(0.5, 1., [[5., -5., 15., 10.]]);
        let ranges = |unit| super::line_marks(&points, &path, rgb(1), unit, &cover)
            .into_iter().map(|(c, a, b, _)| (a, b, c.a)).collect::<Vec<_>>();
        assert_eq!(ranges(None), [(0., 5., 1.), (5., 20., 0.), (20., 40., 1.)]);
        assert_eq!(ranges(Some(1.)), [
            (0., 5., 1.), (5., 10., 0.), (16., 20., 0.), (20., 26., 1.), (32., 40., 1.),
        ]);
    }

    #[test]
    fn fallback_ribbon_marks_keep_their_own_pane_coverage() {
        let points = [point(0., 10.), point(60., 10.)];
        let path = MeasuredPath::new(&points);
        let mut marks = vec![
            ribbon_mark(1, 5., 15., false),
            ribbon_mark(1, 20., 24., true),
            ribbon_mark(1, 25., 35., false),
        ];
        let original = marks.clone();
        let apply = |marks: &mut Vec<_>, cover: &Cover| {
            cover_ribbon_marks(marks, &path, 60., Vec2::splat(2.), cover);
        };
        apply(&mut marks, &Cover::default());
        assert_eq!(marks, original);
        apply(&mut marks, &Cover::under_panes(0.5, 1., [[0., 0., 20., 20.]]));
        assert_eq!(marks.iter().map(|m| m.0.a).collect::<Vec<_>>(), [0., 0.5, 1.]);

        let mut merged = vec![ribbon_mark(1, 0., 60., false)];
        apply(&mut merged, &Cover::under_panes(0.5, 1., [[10., 0., 20., 20.]]));
        assert_eq!(merged.iter().map(|m| (m.1, m.2, m.0.a)).collect::<Vec<_>>(),
            [(0., 10., 1.), (10., 30., 0.), (30., 60., 1.)]);
    }

    #[test]
    fn ribbon_runs_merge_only_painter_order_neighbours_of_one_color_and_kind() {
        let (a, b) = (0x8ecaff, 0x89ddbd);
        let marks = [
            ribbon_mark(a, 0., 10., false),
            ribbon_mark(a, 16., 26., false),
            ribbon_mark(b, 32., 42., false),
            ribbon_mark(b, 48., 58., false),
            ribbon_mark(a, 64., 74., false),
            ribbon_mark(a, 80., 84., true),
            ribbon_mark(a, 88., 92., true),
        ];
        let runs = super::ribbon_runs(&marks, f32::INFINITY, usize::MAX, |_, _, _| 1);
        let shape: Vec<_> = runs.iter().map(|r| (r.color, r.dot, r.spans.clone())).collect();
        // A's later dash never moves before B's: colors keep scene order.
        assert_eq!(shape, [
            (rgb(a), false, vec![(0., 10.), (16., 26.)]),
            (rgb(b), false, vec![(32., 42.), (48., 58.)]),
            (rgb(a), false, vec![(64., 74.)]),
            (rgb(a), true, vec![(80., 84.), (88., 92.)]),
        ]);
    }

    #[test]
    fn ribbon_runs_stop_at_the_drawn_length_and_at_the_vertex_budget() {
        let marks: Vec<_> = (0..7).map(|i| ribbon_mark(0x8ecaff, 16. * i as f32, 16. * i as f32 + 10., false)).collect();
        let drawn = super::ribbon_runs(&marks, 37., usize::MAX, |_, _, _| 1);
        assert_eq!(drawn.len(), 1);
        // The dash at 32 is cut at 37; later dashes are not drawn.
        assert_eq!(drawn[0].spans, [(0., 10.), (16., 26.), (32., 37.)]);
        let budgeted = super::ribbon_runs(&marks, f32::INFINITY, 3, |_, _, _| 1);
        assert_eq!(budgeted.iter().map(|r| r.spans.len()).collect::<Vec<_>>(), [3, 3, 1]);
        assert!(budgeted.iter().all(|r| r.color == rgb(0x8ecaff) && !r.dot));
    }

    /// A one-member dashed bundle (the common compact wire) becomes one path
    /// per budget instead of one per dash, every mark included once.
    #[test]
    fn a_dashed_ribbon_paints_every_dash_in_a_few_paths() {
        let styles = [(rgb(0x8ecaff), Pattern::Dashed)];
        let points = [point(0., 0.), point(600., 0.), point(600., 400.), point(1200., 400.)];
        let path = MeasuredPath::new(&points);
        let scale = super::geo::RibbonScale::new(path.total(), styles.len(), 1.);
        let marks = scale.marks(&styles);
        assert!(marks.len() > 40, "{}", marks.len());
        let weight = |dot: bool, start: f32, end: f32| {
            if dot { super::RIBBON_DOT_VERTICES } else { super::ribbon_stroke_vertices(path.stretch(start, end).count()) }
        };
        let runs = super::ribbon_runs(&marks, f32::INFINITY, super::RIBBON_RUN_VERTICES, weight);
        assert_eq!(runs.len(), 1);
        let spans: Vec<_> = marks.iter().map(|&(_, start, end, _)| (start, end)).collect();
        assert_eq!(runs[0].spans, spans);
        let shapes = shapes(&runs[0], &path, 3., Vec2::ONE);
        assert_eq!(shapes.len(), 1, "one stroke path");
        let bounds = shapes[0].bounds;
        // From the first dash at 0 past the last leg's start, across both legs.
        assert!(f32::from(bounds.size.width) > 1150. && f32::from(bounds.size.height) > 400.);
    }

    /// GPUI tessellates a path into 16-bit indices: one path for every dash
    /// of a very long ribbon fails to build, the budgeted runs all build.
    #[test]
    fn ribbon_runs_split_before_a_path_outgrows_16_bit_indices() {
        let styles = [(rgb(0x8ecaff), Pattern::Dashed)];
        let points = [point(0., 0.), point(400_000., 0.)];
        let path = MeasuredPath::new(&points);
        let scale = super::geo::RibbonScale::new(path.total(), styles.len(), 1.);
        let marks = scale.marks(&styles);
        assert!(marks.len() > 20_000, "{}", marks.len());
        let weight = |dot: bool, start: f32, end: f32| {
            if dot { super::RIBBON_DOT_VERTICES } else { super::ribbon_stroke_vertices(path.stretch(start, end).count()) }
        };
        let one = super::ribbon_runs(&marks, f32::INFINITY, usize::MAX, weight);
        assert_eq!(one.len(), 1);
        let mut merged = super::PathBuilder::stroke(super::px(3.));
        for &(start, end) in &one[0].spans {
            merged.move_to(super::at(Default::default(), path.at(start)));
            merged.line_to(super::at(Default::default(), path.at(end)));
        }
        assert!(merged.build().is_err(), "one path for every dash outgrows its indices");
        // Should a merged path still fail, its dashes are painted one by one.
        assert_eq!(shapes(&one[0], &path, 3., Vec2::ONE).len(), marks.len());
        let runs = super::ribbon_runs(&marks, f32::INFINITY, super::RIBBON_RUN_VERTICES, weight);
        assert!(runs.len() > 1);
        assert_eq!(runs.iter().map(|r| r.spans.len()).sum::<usize>(), marks.len());
        for run in &runs {
            assert_eq!(shapes(run, &path, 3., Vec2::ONE).len(), 1);
        }
    }

    /// The paths `ribbon_run_shapes` paints for `run`.
    fn shapes<C>(run: &super::RibbonRun<C>, path: &MeasuredPath<'_>, width: f32, radii: Vec2) -> Vec<gpui::Path<gpui::Pixels>> {
        let mut shapes = Vec::new();
        super::ribbon_run_shapes(run, Default::default(), path, width, radii, |shape| shapes.push(shape));
        shapes
    }

    /// Whether any of `shape`'s triangles covers `p`.
    fn covers(shape: &gpui::Path<gpui::Pixels>, p: Vec2) -> bool {
        shape.vertices.chunks(3).any(|t| {
            let [a, b, c] = [0, 1, 2].map(|i| Vec2::new(f32::from(t[i].xy_position.x), f32::from(t[i].xy_position.y)));
            let side = |u: Vec2, v: Vec2| (v - u).perp_dot(p - u);
            let s = [side(a, b), side(b, c), side(c, a)];
            s.iter().all(|&x| x >= 0.) || s.iter().all(|&x| x <= 0.)
        })
    }

    /// Dots on a tight turn overlap. One fill used to cut their overlap out
    /// (even-odd); each is painted whole, in its own path, so a translucent
    /// overlap blends twice as separate dots did. Disjoint dots still share.
    #[test]
    fn overlapping_ribbon_dots_paint_whole_in_separate_paths() {
        let styles = [(rgb(0x89ddbd), Pattern::Dotted)];
        let points = [point(0., 0.), point(12., 0.), point(12., 2.), point(0., 2.)];
        let path = MeasuredPath::new(&points);
        let scale = super::geo::RibbonScale::new(path.total(), styles.len(), 1.);
        let radii = scale.dot_radii(16.);
        assert_eq!(super::ribbon_disc(radii), None, "elliptic dots are paths: {radii:?}");
        let marks = scale.marks(&styles);
        let centers: Vec<f32> = marks.iter().map(|&(_, start, _, _)| start).collect();
        assert_eq!(centers, [3.25, 9.75, 16.25, 22.75]);
        let runs = super::ribbon_runs(&marks, f32::INFINITY, super::RIBBON_RUN_VERTICES, |_, _, _| super::RIBBON_DOT_VERTICES);
        assert_eq!(runs.len(), 1);
        // The dots at 9.75 (on the first leg) and 16.25 (on the way back)
        // sit 2 apart, 5 across: both cover the point between them.
        let overlap = Vec2::new(9.75, 1.);
        let painted = shapes(&runs[0], &path, 16., radii);
        let mut one = super::PathBuilder::fill();
        for &start in &centers {
            assert!(super::ribbon_dot(&mut one, Default::default(), &path, start, radii));
        }
        assert!(!covers(&one.build().unwrap(), overlap), "fixture: one even-odd fill leaves the overlap out");
        let covering = painted.iter().filter(|shape| covers(shape, overlap)).count();
        assert_eq!(covering, 2, "both dots paint the overlap, each in its own path ({} paths)", painted.len());
        assert!(painted.len() < centers.len(), "dots apart from each other share a path: {} paths", painted.len());
        let apart = |a: f32, b: f32| {
            super::ribbon_dots_apart(super::ribbon_dot_frame(&path, a).unwrap(), super::ribbon_dot_frame(&path, b).unwrap(), radii)
        };
        assert!(apart(3.25, 9.75) && apart(16.25, 22.75) && !apart(9.75, 16.25));
    }

    /// Dots merged into one fill keep each dot's own outline: no dot is lost
    /// or joined to its neighbour, and a large dot stays within its estimate.
    #[test]
    fn merged_ribbon_dots_keep_every_dot_and_their_vertex_estimate() {
        let styles = [(rgb(0x89ddbd), Pattern::Dotted)];
        let points = [point(0., 0.), point(320., 0.)];
        let path = MeasuredPath::new(&points);
        // A 32-unit period on a 320 wire: one-unit texels, so 16-wide dots
        // are 2.5 along and 5 across, 8 apart.
        let scale = super::geo::RibbonScale::new(path.total(), styles.len(), 1.);
        let radii = scale.dot_radii(16.);
        assert_eq!(radii, Vec2::new(2.5, 5.));
        assert_eq!(super::ribbon_disc(radii), None, "elliptic dots are paths");
        // Two-unit texels make the same dots round: quads, one per dot.
        let round = super::geo::RibbonScale::new(path.total(), styles.len(), 2.).dot_radii(16.);
        assert_eq!(round, Vec2::splat(5.));
        assert_eq!(super::ribbon_disc(round), Some(5.));
        let marks = scale.marks(&styles);
        assert_eq!(marks.len(), 40);
        let runs = super::ribbon_runs(&marks, f32::INFINITY, super::RIBBON_RUN_VERTICES, |_, _, _| super::RIBBON_DOT_VERTICES);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].spans.len(), marks.len());
        let merged = shapes(&runs[0], &path, 16., radii);
        assert_eq!(merged.len(), 1, "disjoint dots share one path");
        let merged = &merged[0];
        let single: usize = marks.iter().map(|&(_, start, _, _)| {
            let mut dot = super::PathBuilder::fill();
            assert!(super::ribbon_dot(&mut dot, Default::default(), &path, start, radii));
            dot.build().unwrap().vertices.len()
        }).sum();
        // Disjoint dots tessellate alone: the same triangles, merged or not.
        assert_eq!(merged.vertices.len(), single);
        // Every dot is there, each an ellipse: first at 4, last at 316.
        let bounds = merged.bounds;
        assert!((f32::from(bounds.origin.x) - 1.5).abs() < 0.01, "{bounds:?}");
        assert!((f32::from(bounds.size.width) - 317.).abs() < 0.01, "{bounds:?}");
        assert!((f32::from(bounds.size.height) - 10.).abs() < 0.01, "{bounds:?}");
        let mut big = super::PathBuilder::fill();
        assert!(super::ribbon_dot(&mut big, Default::default(), &path, 160., Vec2::splat(40.)));
        // A convex fill of n vertices has n - 2 triangles.
        assert!(big.build().unwrap().vertices.len() / 3 + 2 <= super::RIBBON_DOT_VERTICES);
    }

    #[test]
    fn ribbon_spans_keep_corners_and_skip_duplicate_endpoints() {
        let points = [point(0., 0.), point(10., 0.), point(10., 0.), point(10., 10.)];
        let path = MeasuredPath::new(&points);
        assert_eq!(path.total(), 20.);
        assert_eq!(path.stretch(5., 10.).collect::<Vec<_>>(), [point(5., 0.), point(10., 0.)]);
        assert_eq!(path.stretch(10., 15.).collect::<Vec<_>>(), [point(10., 0.), point(10., 5.)]);
        assert_eq!(path.stretch(0., 20.).collect::<Vec<_>>(), points);
        assert_eq!(path.at(25.), points[3]);
    }
    use gpui::Modifiers;
    use std::collections::BTreeMap;

    #[test]
    fn control_click_preserves_menus_until_a_real_drag_and_latches_the_action() {
        use super::CutGesture;
        use gpui::{Modifiers, MouseButton, MouseDownEvent, px};
        let down = MouseDownEvent { button: MouseButton::Right, ..Default::default() };
        let start = point(0., 0.);
        assert!(CutGesture::begin(1, &down, false, start).is_none());
        let mut cut = CutGesture::begin(1, &down, true, start).unwrap();
        cut.extend(point(px(2.), px(1.)), point(2., 1.));
        assert!(cut.click.is_some());
        assert_eq!(cut.points, [start]);
        cut.extend(point(px(5.), px(0.)), point(5., 0.));
        cut.extend(point(px(5.), px(0.)), point(5., 0.));
        cut.extend(down.position, start);
        assert!(cut.click.is_none());
        assert_eq!(cut.points, [start, point(5., 0.), start]);
        assert_eq!(cut.action, PathAction::Cut);
        let option = MouseDownEvent { modifiers: Modifiers { alt: true, ..Default::default() }, ..down };
        assert_eq!(CutGesture::begin(1, &option, true, start).unwrap().action, PathAction::Mute);
        assert_eq!(CutGesture::begin(1, &option, false, start).unwrap().action, PathAction::Cut);
        let shift = MouseDownEvent { modifiers: Modifiers { shift: true, ..Default::default() }, ..option };
        assert_eq!(CutGesture::begin(1, &shift, true, start).unwrap().action, PathAction::Reroute);
    }

    #[test]
    fn right_drag_modifiers_follow_blenders_keymap() {
        let m = |control, alt, shift| Modifiers { control, alt, shift, ..Default::default() };
        assert_eq!(PathAction::of(&m(true, false, false)), Some(PathAction::Cut));
        assert_eq!(PathAction::of(&m(false, true, false)), Some(PathAction::Cut));
        assert_eq!(PathAction::of(&m(true, true, false)), Some(PathAction::Mute));
        assert_eq!(PathAction::of(&m(true, true, true)), Some(PathAction::Mute));
        assert_eq!(PathAction::of(&m(false, false, true)), Some(PathAction::Reroute));
        assert_eq!(PathAction::of(&m(false, false, false)), None);
    }

    #[test]
    fn a_cut_finds_each_crossed_segment_once_in_workspace_coordinates() {
        let hop = |from: &str, y: f32| Hop {
            segment: Segment { from: from.into(), to: "t2/in".into(), edges: vec![format!("{from}>t2/in")], muted: false },
            points: vec![point(0., y), point(50., y), point(100., y)],
            reveal_span: [0., 1.],
        };
        let d = Diagram {
            strokes: vec![],
            sockets: vec![], compact: Default::default(), wires: vec![], hops: vec![hop("t1/send", 10.), hop("t1/read", 40.), hop("t3/send", 90.)],
            handles: BTreeMap::new(), indicators: vec![], previews: vec![], ring: None,
            origin: point(1000., 0.), scale: point(2., 2.),
        };
        let path = [point(25., 0.), point(25., 20.), point(26., 0.), point(30., 60.)];
        let cuts = d.crossings(&path, point(800., 600.));
        assert_eq!(cuts.len(), 2, "the third wire is not crossed; the first is crossed twice but cut once");
        assert_eq!(cuts[0].position, [1012.5, 5.]);
        // Segments with both ends far off screen are skipped.
        let far = Diagram { origin: point(0., 0.), ..d };
        assert!(far.crossings(&path, point(5., 5.)).is_empty());
    }

    #[test]
    fn departing_markers_cross_two_thresholds_and_do_not_flash_after_zero() {
        use graffitty_client_core::graph_flow::Waiting;
        let snapshot = super::TransitionSnapshot {
            indicators: [0.5, 0.1].map(|at| {
                let waiting = Waiting {
                    edge: "t1/send>t2/in".into(), edge_revision: 1, received: false,
                    failed: false, ids: Default::default(),
                };
                (point(at * 200., 0.), std::rc::Rc::new(waiting), at)
            }).into(),
            ..Default::default()
        };
        let mut previous = snapshot.visible_indicator_count(1.);
        assert_eq!(previous, 2);
        let mut changes = 0;
        for frame in 1..=40 {
            let t = frame as f32 / 40.;
            let connected = 1. - graffitty_scene_core::transition_fade::departure_backing(t);
            let shown = snapshot.visible_indicator_count(connected);
            assert_eq!(shown, if connected >= 0.5 { 2 } else if connected >= 0.1 { 1 } else { 0 });
            if shown != previous {
                assert_eq!(previous, shown + 1, "unexpected marker change at frame {frame}");
                changes += 1;
            }
            previous = shown;
        }
        assert_eq!(changes, 2);
        for (connected, count) in [(1., 2), (0., 0), (0.05, 0), (0.1, 1)] {
            assert_eq!(snapshot.visible_indicator_count(connected), count);
        }
    }

    #[test]
    fn transition_queue_indicators_wait_for_their_wire_to_be_drawn() {
        use graffitty_client_core::graph_flow::Waiting;
        let waiting = |received| std::rc::Rc::new(Waiting { edge: "t1/send>t2/in".into(), edge_revision: 1, received, failed: false, ids: Default::default() });
        let reveal = graffitty_scene_core::graph_reveal::queue;
        let snapshot = super::TransitionSnapshot {
            indicators: vec![(point(12., 0.), waiting(false), reveal(false, 100.)), (point(100., 0.), waiting(true), reveal(true, 100.))],
            ..Default::default()
        };
        let shown = |s: &super::TransitionSnapshot, connected| s.indicators_on(connected).map(|(at, _)| at.x).collect::<Vec<_>>();
        assert_eq!(shown(&snapshot, 0.1), Vec::<f32>::new(), "the output's indicator waits for its 12 units");
        assert_eq!(shown(&snapshot, 0.5), [12.]);
        assert_eq!(shown(&snapshot, 1.), [12., 100.], "a received message waits for the input");
        // Push/Pull zooms keep where each sits on its wire.
        assert_eq!(snapshot.zoomed([0., 0.], 2.).indicators_on(0.5).count(), 1);
    }

    #[test]
    fn transition_strokes_stay_on_the_socket_as_the_sheet_recedes() {
        let snapshot = super::TransitionSnapshot {
            stroke_origin: [-30., 19.],
            stroke_zoom: 0.73,
            sockets: std::rc::Rc::from([(point(157., 94.), gpui::rgb(0xffffff))]),
            ..Default::default()
        };
        for ratio in [0.67, 0.92, 1., 1.35] {
            let moved = snapshot.zoomed([650., 340.], ratio);
            let (p, q) = (snapshot.socket_dots().next().unwrap().0, moved.socket_dots().next().unwrap().0);
            for (i, (before, after)) in [(p.x, q.x), (p.y, q.y)].into_iter().enumerate() {
                let world = snapshot.stroke_origin[i] + before / snapshot.stroke_zoom;
                assert!(((world - moved.stroke_origin[i]) * moved.stroke_zoom - after).abs() < 0.001);
            }
        }
    }

    #[test]
    fn gpu_routes_ignore_projection_noise_but_track_real_moves() {
        let ends = [Vec2::ZERO, Vec2::new(800., 300.)];
        let rest = ends;
        let cached = CachedRoute::new(rest, ends, 400., Default::default());
        assert_eq!(cached.strokes.len(), 1);
        assert!(cached.matches(rest, ends.map(|v| v + Vec2::splat(0.0001)), 400.0001, Default::default()));
        assert!(!cached.matches(rest, ends.map(|v| v + Vec2::X), 400., Default::default()));
        assert!(!cached.matches(rest, ends, 400., super::wire_lanes::Lanes { up: 1, ..Default::default() }));
    }

    #[test]
    fn routes_match_reference_and_report_hops() {
        let (a, b) = (point(0., 0.), point(200., 80.));
        let (points, hops) = route(a, &[], &[], b, 80., Default::default());
        assert_eq!((points[0], *points.last().unwrap(), hops), (a, b, vec![0]));
        assert!(points.len() > 2, "a curve, not a straight segment");

        // A return wire leaves rightward and passes 40 points under the nodes.
        let (points, _) = route(b, &[], &[], a, 120., Default::default());
        assert!(points.iter().any(|p| (p.y - 160.).abs() < 0.01));

        let handle = point(100., 200.);
        let (points, hops) = route(a, &[handle], &[super::Vec2::X], b, 80., Default::default());
        assert_eq!(hops.len(), 2);
        assert_eq!(points[hops[1]], handle);
        assert_eq!(*points.last().unwrap(), b);
    }

    #[test]
    fn shared_stems_follow_reference_paused_and_non_solid_semantics() {
        let mut a = Edge { from: "t1".into(), from_port: "send".into(), to: "t2".into(), to_port: "in".into(), send: true, ..Default::default() };
        let mut b = Edge { from: "t1".into(), from_port: "turn_completed".into(), to: "t3".into(), to_port: "in".into(), turn_completed: true, ..Default::default() };
        let source_color = rgb(0x89ddbd);
        // Mixed dashed + solid -> solid.
        assert_eq!(stem_pattern_and_color(&[&a, &b], &[], source_color, 10.), (Pattern::Solid, source_color));
        // One paused + one dashed -> dashed (not all paused, all non-solid).
        b.muted = true;
        assert_eq!(stem_pattern_and_color(&[&a, &b], &[], source_color, 10.), (Pattern::Dashed, source_color));
        // Both paused (one muted, one expired) -> dotted grey.
        a.stop_at = Some(5.);
        assert_eq!(stem_pattern_and_color(&[&a, &b], &[], source_color, 10.), (Pattern::Dotted, rgb(0x80909e)));
    }

    #[test]
    fn socket_excludes_ineligible_nearer_targets_before_snapping() {
        let socket = |node: &str, x: f32, shown, covered, output| Socket {
            node: node.into(), port: "in".into(), label: String::new(), output,
            center: point(x, 0.), color: rgb(0x8ecaff), line_style: None, mode: None,
            shown, covered, stack: vec![], stack_pitch: 0., hit: 24.,
        };
        let d = Diagram {
            sockets: vec![
                socket("self", 0., true, false, false),
                socket("hidden", 1., false, false, false),
                socket("covered", 2., true, true, false),
                socket("output", 3., true, false, true),
                socket("eligible", 18., true, false, false),
            ],
            strokes: vec![], compact: Default::default(), wires: vec![], hops: vec![],
            handles: BTreeMap::new(), indicators: vec![], previews: vec![], ring: None,
            origin: point(0., 0.), scale: point(1., 1.),
        };
        assert_eq!(d.socket(point(0., 0.), false, Some("self")).unwrap().node, "eligible");
        assert_eq!(d.socket(point(0., 0.), false, None).unwrap().node, "self");
        let mut e = gpui::MouseDownEvent { button: gpui::MouseButton::Right, ..Default::default() };
        let press = |e: &gpui::MouseDownEvent, native, x| super::CutGesture::begin(1, e, native, point(x, 0.)).unwrap();
        assert_eq!(press(&e, true, 2.).output(&d).unwrap().node, "output");
        assert!(press(&e, true, 0.).output(&d).is_none());
        e.modifiers.control = true;
        assert!(press(&e, false, 3.).output(&d).is_none());
    }

    #[test]
    fn compact_node_preview_is_solid_neutral_grey() {
        let socket = Socket {
            node: "t1".into(), port: "read".into(), label: String::new(), output: true,
            center: point(0., 0.), color: rgb(0x8ecaff), line_style: Some(graffitty_protocol::graph::LineStyle::Dashed),
            mode: Some(graffitty_protocol::graph::PortMode::Read), shown: true, covered: false, stack: vec![], stack_pitch: 0., hit: 24.,
        };
        let mut compact = std::collections::BTreeSet::new();
        assert_eq!(preview_wire_style(Some(&socket), &compact, 10.), (Pattern::Dashed, rgb(0x8ecaff)));
        compact.insert("t1".into());
        assert_eq!(preview_wire_style(Some(&socket), &compact, 10.), (Pattern::Solid, rgb(UNCHOSEN_WIRE)));
    }

    #[test]
    fn reconnect_preview_does_not_redirect_delivery_or_override_pause() {
        let edge = Edge { from: "t1".into(), from_port: "send".into(), to: "t2".into(),
            to_port: "in".into(), send: true, revision: Some(2), ..Default::default() };
        let source = Socket {
            node: "t3".into(), port: "turn_completed".into(), label: String::new(), output: true,
            center: point(60., 40.), color: rgb(0x7bd88f), line_style: Some(super::LineStyle::Solid),
            mode: Some(super::PortMode::TurnCompleted), shown: true, covered: false,
            stack: vec![], stack_pitch: 0., hit: 28.,
        };
        let original = vec![point(10., 20.), point(30., 20.)];
        let proposed = vec![source.center, original[1]];
        let mut committed = Wire {
            key: edge.key(), revision: edge.revision, points: original.clone(),
            color: rgb(0x89ddbd), source: rgb(0x89ddbd), pattern: Pattern::Dashed,
            width: 1.5, unit: 1., arrow: Some(1.), hops: vec![0], bundle: None,
            paint: WirePaint::ArrowOnly, dim_offscreen: false, reveal_span: [0., 1.],
        };
        let preview = committed.reconnect_preview(proposed.clone(), vec![0], &source, &edge, false, 10.);
        assert_eq!(committed.paint, WirePaint::Hidden);
        assert!(preview.key.is_empty() && preview.revision.is_none() && preview.arrow.is_none());
        assert_eq!(preview.points, proposed);
        assert_eq!((preview.pattern, preview.color), (Pattern::Solid, source.color));
        let d = Diagram {
            strokes: vec![], sockets: vec![], compact: Default::default(), wires: vec![committed],
            hops: vec![], handles: BTreeMap::new(), indicators: vec![], previews: vec![preview],
            ring: None, origin: point(0., 0.), scale: point(1., 1.),
        };
        let pulse = super::Pulse {
            event_id: "e1".into(), edge: edge.key(), edge_revision: 2, failed: false,
            confirmed: false, age: 0., clock: Default::default(),
        };
        let wire = d.wire(&edge.key()).unwrap();
        assert_eq!(wire.points, original);
        assert_eq!(d.pulse_route(&pulse, 7, &Default::default()).unwrap(), (original, wire.source, false));
        for paused in [Edge { muted: true, ..edge.clone() }, Edge { stop_at: Some(10.), ..edge }] {
            let preview = wire.clone().reconnect_preview(proposed.clone(), vec![0], &source, &paused, false, 10.);
            assert_eq!((preview.pattern, preview.color), (Pattern::Dotted, rgb(super::PAUSED)));
        }
    }

    #[test]
    fn direct_output_line_style_and_reconnect_preview_follow_port_metadata() {
        let manifest = Manifest::decode(serde_json::json!({
            "name": "My renamed composer",
            "inputs": [],
            "outputs": [{"id": "out", "line_style": "solid"}]
        }))
        .unwrap();
        let port = &manifest.outputs[0];
        assert_eq!(port.mode, Some(super::PortMode::Send));
        assert_eq!(port.line_style, Some(super::LineStyle::Solid));
        let direct_socket = Socket {
            node: "t1".into(),
            port: port.id.clone(),
            label: port.name.clone(),
            output: true,
            center: point(60., 40.),
            color: color(port, true),
            line_style: port.line_style,
            mode: port.mode,
            shown: true,
            covered: false,
            stack: vec![],
            stack_pitch: 0.,
            hit: 24.,
        };

        // Renamed direct output draws solid unless muted or expired.
        let mut direct_edge = Edge {
            from: "t1".into(),
            from_port: "out".into(),
            to: "t2".into(),
            to_port: "in".into(),
            send: true,
            revision: Some(1),
            ..Default::default()
        };
        assert_eq!(wire_pattern(&direct_edge, direct_socket.line_style, 10.), Pattern::Solid);
        direct_edge.muted = true;
        assert_eq!(wire_pattern(&direct_edge, direct_socket.line_style, 10.), Pattern::Dotted);
        direct_edge.muted = false;
        direct_edge.stop_at = Some(1.);
        assert_eq!(wire_pattern(&direct_edge, direct_socket.line_style, 10.), Pattern::Dotted);

        // New drag from the renamed direct output previews solid.
        assert_eq!(preview_pattern(Some(&direct_socket), None, 10.), Pattern::Solid);

        // Reconnecting an existing dashed Send wire onto the direct output previews solid,
        // while muted or expired previous wires stay dotted grey.
        let mut previous = Edge {
            from: "t2".into(),
            from_port: "send".into(),
            to: "t3".into(),
            to_port: "in".into(),
            send: true,
            revision: Some(2),
            ..Default::default()
        };
        let proposed = vec![direct_socket.center, point(200., 40.)];
        let committed = Wire {
            key: previous.key(),
            revision: previous.revision,
            points: vec![point(10., 20.), point(200., 40.)],
            color: rgb(0x89ddbd),
            source: rgb(0x89ddbd),
            pattern: Pattern::Dashed,
            width: 1.5,
            unit: 1.,
            arrow: Some(1.),
            hops: vec![0],
            bundle: None,
            paint: WirePaint::Line,
            dim_offscreen: false,
            reveal_span: [0., 1.],
        };
        let preview = committed
            .clone()
            .reconnect_preview(proposed.clone(), vec![0], &direct_socket, &previous, false, 10.);
        assert_eq!((preview.pattern, preview.color), (Pattern::Solid, direct_socket.color));
        assert_eq!(preview_pattern(Some(&direct_socket), Some(&previous), 10.), Pattern::Solid);

        previous.muted = true;
        let muted_preview = committed
            .clone()
            .reconnect_preview(proposed.clone(), vec![0], &direct_socket, &previous, false, 10.);
        assert_eq!((muted_preview.pattern, muted_preview.color), (Pattern::Dotted, rgb(super::PAUSED)));
        assert_eq!(preview_pattern(Some(&direct_socket), Some(&previous), 10.), Pattern::Dotted);

        previous.muted = false;
        previous.stop_at = Some(1.);
        let expired_preview = committed
            .clone()
            .reconnect_preview(proposed.clone(), vec![0], &direct_socket, &previous, false, 10.);
        assert_eq!((expired_preview.pattern, expired_preview.color), (Pattern::Dotted, rgb(super::PAUSED)));
        assert_eq!(preview_pattern(Some(&direct_socket), Some(&previous), 10.), Pattern::Dotted);

        // stop_at == 0 clears expiry, and proposed TurnCompleted overrides the old Send flag.
        previous.stop_at = Some(0.);
        let turn_socket = Socket {
            node: "t2".into(),
            port: "turn_completed".into(),
            label: String::new(),
            output: true,
            center: point(80., 80.),
            color: rgb(0x7bd88f),
            line_style: None,
            mode: Some(super::PortMode::TurnCompleted),
            shown: true,
            covered: false,
            stack: vec![],
            stack_pitch: 0.,
            hit: 24.,
        };
        let auto_preview = committed
            .clone()
            .reconnect_preview(proposed, vec![0], &turn_socket, &previous, false, 10.);
        assert_eq!((auto_preview.pattern, auto_preview.color), (Pattern::Solid, turn_socket.color));

        // Explicit dashed line_style on an output overrides turn_completed on both wire and preview.
        let dashed_manifest = Manifest::decode(serde_json::json!({
            "name": "Conditional auto",
            "inputs": [],
            "outputs": [{"id": "out", "mode": "turn_completed", "line_style": "dashed"}]
        }))
        .unwrap();
        let dashed_port = &dashed_manifest.outputs[0];
        assert_eq!(dashed_port.mode, Some(super::PortMode::TurnCompleted));
        assert_eq!(dashed_port.line_style, Some(super::LineStyle::Dashed));
        let dashed_socket = Socket {
            node: "t1".into(),
            port: dashed_port.id.clone(),
            label: String::new(),
            output: true,
            center: point(60., 40.),
            color: color(dashed_port, true),
            line_style: dashed_port.line_style,
            mode: dashed_port.mode,
            shown: true,
            covered: false,
            stack: vec![],
            stack_pitch: 0.,
            hit: 24.,
        };
        let turn_edge = Edge {
            from: "t1".into(),
            from_port: "out".into(),
            to: "t2".into(),
            to_port: "in".into(),
            turn_completed: true,
            ..Default::default()
        };
        assert_eq!(wire_pattern(&turn_edge, dashed_socket.line_style, 10.), Pattern::Dashed);
        assert_eq!(preview_pattern(Some(&dashed_socket), None, 10.), Pattern::Dashed);
        assert_eq!(preview_pattern(Some(&dashed_socket), Some(&turn_edge), 10.), Pattern::Dashed);
    }

    #[test]
    fn reconnect_lifted_wire_hides_queue_indicator_but_keeps_bundle_members_and_slots() {
        use graffitty_client_core::graph_flow::Waiting;
        use std::collections::BTreeSet;

        let edge = Edge {
            from: "t1".into(), from_port: "send".into(), to: "t2".into(),
            to_port: "in".into(), send: true, revision: Some(2), ..Default::default()
        };
        let bundle_edge = Edge {
            from: "t1".into(), from_port: "read".into(), to: "t2".into(),
            to_port: "in".into(), revision: Some(3), ..Default::default()
        };
        let source = Socket {
            node: "t3".into(), port: "turn_completed".into(), label: String::new(), output: true,
            center: point(60., 40.), color: rgb(0x7bd88f), line_style: Some(super::LineStyle::Solid),
            mode: Some(super::PortMode::TurnCompleted), shown: true, covered: false,
            stack: vec![], stack_pitch: 0., hit: 28.,
        };
        let make_waiting = |e: &Edge| Waiting {
            edge: e.key(),
            edge_revision: e.revision.unwrap(),
            received: true,
            failed: false,
            ids: BTreeSet::from(["q1".into()]),
        };
        let mut lifted = Wire {
            key: edge.key(), revision: edge.revision, points: vec![point(10., 20.), point(90., 20.)],
            color: rgb(0x89ddbd), source: rgb(0x89ddbd), pattern: Pattern::Dashed,
            width: 1.5, unit: 1., arrow: Some(1.), hops: vec![0], bundle: None,
            paint: WirePaint::Line, dim_offscreen: false, reveal_span: [0., 1.],
        };
        let bundle_hidden = Wire {
            key: bundle_edge.key(), revision: bundle_edge.revision, points: vec![point(10., 40.), point(90., 40.)],
            color: rgb(0x89ddbd), source: rgb(0x89ddbd), pattern: Pattern::Solid,
            width: 1.5, unit: 1., arrow: None, hops: vec![0], bundle: Some("t1>t2".into()),
            paint: WirePaint::Hidden, dim_offscreen: false, reveal_span: [0., 1.],
        };

        let build_diagram = |wires: Vec<Wire>, waiting: &[Waiting]| {
            let mut plans = super::MarkerPlans::default();
            let indicators = super::waiting_wires(&wires, waiting)
                .map(|(w, _, wire)| {
                    let (at, _) = super::place_marker(&mut plans, false, &wires, wire, w.received, [0., 0.], 1.);
                    (w.edge.clone(), at, w.clone())
                })
                .collect();
            Diagram {
                strokes: vec![], sockets: vec![], compact: Default::default(), wires,
                hops: vec![], handles: BTreeMap::new(), indicators, previews: vec![],
                ring: None, origin: point(0., 0.), scale: point(1., 1.),
            }
        };

        let waiting = vec![make_waiting(&edge), make_waiting(&bundle_edge)];
        let resting = build_diagram(vec![lifted.clone(), bundle_hidden.clone()], &waiting);
        let lifted_dot = resting.indicators.iter().find(|(k, _, _)| k == &edge.key()).unwrap().1;
        assert_eq!(resting.indicator(lifted_dot), Some(edge.key().as_str()));

        // Lifting the wire via reconnect_preview hides its queue marker and click target,
        // while keeping the compact bundle's hidden member and its sheet slot (index 1).
        let _preview = lifted.reconnect_preview(vec![source.center, point(90., 20.)], vec![0], &source, &edge, false, 10.);
        let during_drag = build_diagram(vec![lifted.clone(), bundle_hidden.clone()], &waiting);
        let slots: Vec<_> = super::waiting_wires(&during_drag.wires, &waiting)
            .map(|(w, slot, _)| (w.edge.as_str(), slot))
            .collect();
        assert_eq!(slots, vec![(bundle_edge.key().as_str(), 1)]);
        assert_eq!(during_drag.indicator(lifted_dot), None);

        // Large-queue indexed lookup path (>= 64 waiting, >= 128 wires) also skips lifted wires
        // without shifting later sheet slots.
        let mut many_wires = vec![lifted.clone(), bundle_hidden.clone()];
        let mut many_waiting = waiting.clone();
        for i in 0..130 {
            let key = format!("t{i}/send>t999/in");
            many_wires.push(Wire {
                key: key.clone(), revision: Some(1), points: vec![point(0., 0.), point(10., 0.)],
                color: rgb(0x89ddbd), source: rgb(0x89ddbd), pattern: Pattern::Solid,
                width: 1.5, unit: 1., arrow: None, hops: vec![0], bundle: None,
                paint: WirePaint::Line, dim_offscreen: false, reveal_span: [0., 1.],
            });
            if i < 70 {
                many_waiting.push(Waiting {
                    edge: key, edge_revision: 1, received: true, failed: false,
                    ids: BTreeSet::from(["q".into()]),
                });
            }
        }
        let indexed: Vec<_> = super::waiting_wires(&many_wires, &many_waiting)
            .map(|(w, slot, _)| (w.edge.as_str(), slot))
            .collect();
        assert!(!indexed.iter().any(|(k, _)| *k == edge.key()));
        assert_eq!(indexed[0], (bundle_edge.key().as_str(), 1));
        assert_eq!(indexed[1].1, 2);

        // Ending the drag restores normal WirePaint and brings back the queue indicator and hit.
        lifted.paint = WirePaint::Line;
        let restored = build_diagram(vec![lifted, bundle_hidden], &waiting);
        assert_eq!(restored.indicator(lifted_dot), Some(edge.key().as_str()));
    }

    #[test]
    fn detached_failure_uses_its_original_path_only_in_the_original_tab() {
        let edge = Edge { from: "t1".into(), to: "t2".into(), ..Default::default() };
        let wire = Wire {
            key: edge.key(), revision: Some(2), points: vec![point(10., 20.), point(30., 20.)],
            color: rgb(0x89ddbd), source: rgb(0x89ddbd), pattern: Pattern::Solid, width: 1.5,
            unit: 1., arrow: None, hops: vec![0], bundle: None, paint: WirePaint::Line, dim_offscreen: false,
            reveal_span: [0., 1.],
        };
        let d = Diagram {
            strokes: vec![], sockets: vec![], compact: Default::default(), wires: vec![wire],
            hops: vec![], handles: BTreeMap::new(), indicators: vec![], previews: vec![], ring: None,
            origin: point(0., 0.), scale: point(1., 1.),
        };
        let mut pulse = super::Pulse {
            event_id: "e1".into(), edge: edge.key(), edge_revision: 1, failed: false, confirmed: false, age: 0., clock: Default::default(),
        };
        let routes = super::PulseRoutes::from([((edge.key(), 1), (7, vec![[10., 5.], [30., 5.]]))]);
        assert!(d.pulse_route(&pulse, 7, &routes).is_none());
        pulse.failed = true;
        assert!(d.pulse_route(&pulse, 8, &routes).is_none());
        let (path, _, detached) = d.pulse_route(&pulse, 7, &routes).unwrap();
        assert!(detached);
        assert_eq!(path, vec![point(10., 5.), point(30., 5.)]);
        pulse.edge_revision = 2;
        assert!(!d.pulse_route(&pulse, 7, &routes).unwrap().2);
    }

    #[test]
    fn pick_candidate_tracks_multi_wire_input_hits() {
        let e1 = Edge { from: "t1".into(), from_port: "send".into(), to: "t3".into(), to_port: "in".into(), ..Default::default() };
        let e2 = Edge { from: "t2".into(), from_port: "send".into(), to: "t3".into(), to_port: "in".into(), ..Default::default() };
        let wire = |e: &Edge, y: f32| Wire {
            revision: e.revision, key: e.key(), points: vec![point(0., y), point(100., 50.)], color: rgb(0x89ddbd),
            source: rgb(0x89ddbd), pattern: Pattern::Solid, width: 1.5, unit: 1., arrow: None,
            hops: vec![0], bundle: None, paint: WirePaint::Line, dim_offscreen: false, reveal_span: [0., 1.],
        };
        let d = Diagram {
            strokes: vec![],
            sockets: vec![], compact: Default::default(), wires: vec![wire(&e1, 0.), wire(&e2, 100.)],
            hops: vec![], handles: BTreeMap::new(), indicators: vec![], previews: vec![], ring: None,
            origin: point(0., 0.), scale: point(1., 1.),
        };
        assert_eq!(d.pick_candidate(&[e1.clone(), e2.clone()], point(92., 46.)), Some(e1.key()));
        assert_eq!(d.pick_candidate(&[e1.clone(), e2.clone()], point(92., 54.)), Some(e2.key()));
        // Gap far from both wires returns None so caller keeps the previously picked wire.
        assert_eq!(d.pick_candidate(&[e1, e2], point(50., 50.)), None);
    }

    #[test]
    fn gpu_stroke_fallback_paints_ordinary_solid_dashed_and_paused_wires_on_cpu() {
        for pattern in [Pattern::Solid, Pattern::Dashed, Pattern::Dotted] {
            let wire = Wire {
                revision: Some(1), key: "t1>t2".into(),
                points: vec![point(0., 16.), point(128., 16.)],
                color: rgb(0x8ecaff), source: rgb(0x8ecaff), pattern,
                width: 1.5, unit: 1., arrow: Some(1.), hops: vec![0],
                bundle: None, paint: WirePaint::Line, dim_offscreen: false, reveal_span: [0., 1.],
            };
            assert!(super::skip_cpu_wire(true, &wire), "GPU path draws ordinary {pattern:?} wire");
            assert!(!super::skip_cpu_wire(false, &wire), "CPU fallback must draw ordinary {pattern:?} wire");
        }
    }

    #[test]
    fn chrome_excluded_bounds_covers_queue_indicators_even_without_sockets() {
        let snap = super::TransitionSnapshot::fixture_indicator([120., 80.], true);
        assert!(snap.socket_bounds([0., 40.]).is_empty(), "non-editing view has no sockets");
        let excluded = snap.chrome_excluded_bounds([0., 40.]);
        assert_eq!(excluded, vec![[111., 111., 18., 18.]]);
    }

    #[test]
    fn wire_contiguous_strokes_trim_mixed_curves_and_straights_independently() {
        use graffitty_scene_core::{glam::Vec2, graph_reveal as reveal, wire_gpu};
        let forward_pts = [Vec2::new(0., 0.), Vec2::new(40., 0.), Vec2::new(60., 40.), Vec2::new(100., 40.)];
        let forward = wire_gpu::pack(
            &forward_pts,
            Some(forward_pts),
            [1.; 4],
            1.5,
            0,
        );
        let returned = wire_gpu::pack(
            &[
                Vec2::new(200., 100.),
                Vec2::new(220., 100.),
                Vec2::new(220., 160.),
                Vec2::new(80., 160.),
                Vec2::new(80., 100.),
            ],
            None,
            [1.; 4],
            1.5,
            0,
        );
        let mut combined = Vec::new();
        combined.extend_from_slice(&forward);
        combined.extend_from_slice(&returned);

        let mut trimmed_combined = Vec::new();
        reveal::strokes(&combined, 0.5, &mut trimmed_combined);
        let mut trimmed_forward = Vec::new();
        reveal::strokes(&forward, 0.5, &mut trimmed_forward);
        let mut trimmed_returned = Vec::new();
        reveal::strokes(&returned, 0.5, &mut trimmed_returned);
        let mut expected = Vec::new();
        expected.extend_from_slice(&trimmed_forward);
        expected.extend_from_slice(&trimmed_returned);
        assert_eq!(trimmed_combined, expected, "unpartitioned per-wire records trim independently");

        trimmed_combined.sort_by_key(|s| s[3][3] < 0.);
        let split = trimmed_combined.partition_point(|s| s[3][3] >= 0.);
        assert!(trimmed_combined[..split].iter().all(|s| s[3][3] >= 0.));
        assert!(trimmed_combined[split..].iter().all(|s| s[3][3] < 0.));
    }

    #[test]
    fn typing_zoom_returns_below_both_displayed_panes() {
        use super::{geo, route_sheet_bounds, socket_anchor};
        let resting = [700., 0., 400., 800.];
        let displayed = [900., 500., 500., 1100.];
        let target = [0., 0., 400., 800.];
        let rest = [Vec2::from(socket_anchor(resting, true)), Vec2::from(socket_anchor(target, false))];
        let (ends, floor) = route_sheet_bounds(
            Vec2::from(socket_anchor(displayed, true)), rest[1], false, Some(displayed), Some(target),
        );
        let route = CachedRoute::new(rest, ends, floor, Default::default());
        assert!(route.points.windows(2).any(|s| {
            s[0].x - s[1].x > 100. && (s[0].y - s[1].y).abs() < 0.01 && s[0].y > 1600.
        }));
        for [x, y, w, h] in [displayed, target] {
            let border = [[x, y], [x+w, y], [x+w, y+h], [x, y+h], [x, y]].map(Vec2::from);
            for segment in route.points.windows(2) {
                assert!(border.windows(2).all(|side| {
                    geo::intersection(segment[0], segment[1], side[0], side[1]).is_none()
                }), "feedback crosses pane at {segment:?}");
            }
        }
    }

    #[test]
    fn three_return_wires_into_one_input_arrive_at_their_own_heights_in_cached_routes() {
        use super::wire_lanes::{ReturnLanePlan, Wire as LaneWire};

        let target = Vec2::new(550. - 6., 50. + 75.);
        let sources = [
            ("t2/out>t1/in", 820_f32, 450_f32),
            ("t3/out>t1/in", 830., 350.),
            ("t4/out>t1/in", 840., 10.),
        ];
        let wires: Vec<LaneWire> = sources
            .iter()
            .map(|&(key, x, y)| LaneWire {
                key: key.into(),
                source: Vec2::new(x + 150. + 6., y + 50.),
                target,
                bottom: 200_f32.max(y + 100.),
            })
            .collect();
        let mut plan = ReturnLanePlan::default();
        let planned = plan.update(wires.clone()).to_vec();
        assert_eq!(plan.stats.cramped, 0);

        let (mut rising_xs, mut arrivals) = (Vec::new(), Vec::new());
        for (wire, lane) in wires.iter().zip(planned) {
            let lane = lane.expect("return wire should receive a lane");
            let ends = [wire.source, wire.target];
            let cached = CachedRoute::new(ends, ends, wire.bottom, lane);
            assert!(cached.points.len() >= 3 && !cached.strokes.is_empty());
            assert_eq!(cached.points[0], wire.source);
            assert_eq!(*cached.points.last().unwrap(), wire.target);
            let n = cached.points.len();
            let approach = (cached.points[n - 1] - cached.points[n - 2]).normalize();
            // Lean in from the wire's own height: up from below, down from above.
            assert!(approach.x > 0. && approach.y * f32::from(lane.arrival) <= 0., "{}: {approach:?}", wire.key);
            arrivals.push(lane.arrival);
            let lane_x = wire.target.x - lane.up_clearance();
            assert!(
                cached.points.iter().any(|p| (p.x - lane_x).abs() < 0.05 && p.y > wire.target.y),
                "{} missing rising lane x={lane_x}",
                wire.key
            );
            rising_xs.push(lane_x);
            assert!(cached.matches(ends, ends.map(|v| v + Vec2::splat(0.0001)), wire.bottom, lane));
        }
        arrivals.sort();
        assert_eq!(arrivals, [-12, 0, 12]);
        for i in 0..rising_xs.len() {
            for j in i + 1..rising_xs.len() {
                assert!(
                    (rising_xs[i] - rising_xs[j]).abs() >= 1.,
                    "return lanes {i} and {j} collapsed: {:?}",
                    rising_xs
                );
            }
        }
    }

    #[test]
    fn compact_ports_stack_geometry_bundle_styles_and_minimum_ribbon_width() {
        use super::{geo, port_bank_layout, ribbon_layer};
        use graffitty_protocol::graph::{LineStyle, PortMode};

        // Short 120x60 node with five styled outputs collapses at 1x.
        let (pitches, compact, stack_pitches) = port_bank_layout(60., 1., [1, 5], 28., false);
        assert!(compact && pitches[1].is_none());
        assert_eq!(stack_pitches[1], 6.0);

        let colors = [0xff0000, 0x00ff00, 0x0000ff, 0xffff00, 0xff00ff].map(rgb);
        let connector = Socket {
            node: "t1".into(),
            port: "out0".into(),
            label: "Output 0".into(),
            output: true,
            center: point(126., 30.),
            color: colors[0],
            line_style: Some(LineStyle::Dashed),
            mode: Some(PortMode::Send),
            shown: true,
            covered: false,
            stack: colors.to_vec(),
            stack_pitch: stack_pitches[1],
            hit: 24.,
        };
        assert!(connector.height() >= 32., "compact hit target covers the full five-dot stack");
        let mut dots = Vec::new();
        connector.for_each_dot(|at, ink| dots.push((at, ink)));
        assert_eq!(dots.len(), 5);
        for i in 0..5 {
            assert_eq!(dots[i].1, colors[i]);
            if i > 0 {
                assert!((dots[i].0.y - dots[i - 1].0.y - 6.0).abs() < 1e-4);
            }
        }

        // Five bundle members retain individual colors and solid/dashed/muted-dotted patterns.
        let mut styles = Vec::new();
        for i in 0..5 {
            let line_style = Some(if i % 2 == 1 { LineStyle::Solid } else { LineStyle::Dashed });
            let edge = Edge {
                from: "t1".into(),
                from_port: format!("out{i}"),
                to: "t2".into(),
                to_port: "in".into(),
                send: true,
                muted: i == 4,
                ..Default::default()
            };
            let pat = wire_pattern(&edge, line_style, 10.);
            let expected = match i {
                4 => Pattern::Dotted,
                1 | 3 => Pattern::Solid,
                _ => Pattern::Dashed,
            };
            assert_eq!(pat, expected);
            styles.push((colors[i], pat));
        }
        let marks = geo::RibbonScale::new(320., styles.len(), 1.).marks(&styles);
        let red_spans: Vec<(f32, f32)> = marks
            .iter()
            .filter(|&&(c, _, _, _)| c == colors[0])
            .map(|&(_, from, to, dot)| {
                assert!(!dot, "red dashed member must not emit dots");
                (from, to)
            })
            .collect();
        assert_eq!(
            red_spans,
            vec![(0., 10.), (16., 26.), (160., 170.), (176., 186.)],
            "red dashed member must keep two separated dashes per repeat"
        );
        assert!(red_spans[1].0 > red_spans[0].1 && red_spans[3].0 > red_spans[2].1);

        let green_spans: Vec<(f32, f32)> = marks
            .iter()
            .filter(|&&(c, _, _, _)| c == colors[1])
            .map(|&(_, from, to, dot)| {
                assert!(!dot, "green solid member must not emit dots");
                (from, to)
            })
            .collect();
        assert_eq!(
            green_spans,
            vec![(32., 64.), (192., 224.)],
            "green solid member must remain one continuous 32-unit span per repeat"
        );

        let muted_dots: Vec<(f32, f32)> = marks
            .iter()
            .filter(|&&(c, _, _, _)| c == colors[4])
            .map(|&(_, from, to, dot)| {
                assert!(dot, "muted magenta member must emit dot marks");
                (from, to)
            })
            .collect();
        assert_eq!(
            muted_dots,
            vec![
                (132., 132.), (140., 140.), (148., 148.), (156., 156.),
                (292., 292.), (300., 300.), (308., 308.), (316., 316.),
            ],
            "muted magenta member must emit 4 dots per repeat while retaining its color"
        );

        // Pan +(10, 10) and zoom 0.1x / 0.02x round-trip through Diagram::project ->
        // Diagram::workspace and reuse the cached route; SheetRibbon scales a 4 pt
        // ribbon into sheet units. Desktop::build_diagram's 4 pt floor (`scale.max(0.5)`)
        // and muted-bundle color wiring remain covered by a full build_diagram integration test.
        let ends = [Vec2::new(126., 30.), Vec2::new(294., 30.)];
        let cached = CachedRoute::new(ends, ends, 60., Default::default());
        for (origin, scale) in [(point(-10., -10.), 1.0_f32), (point(0., 0.), 0.1), (point(0., 0.), 0.02)] {
            let d = Diagram {
                strokes: vec![],
                sockets: vec![],
                compact: Default::default(),
                wires: vec![],
                hops: vec![],
                handles: BTreeMap::new(),
                indicators: vec![],
                previews: vec![],
                ring: None,
                origin,
                scale: point(scale, scale),
            };
            let projected_ends = ends.map(|p| d.project(p.to_array()));
            let roundtrip_ends = projected_ends.map(|p| Vec2::from(d.workspace(p)));
            let bottom = d.project([0., 60.]).y.max(projected_ends[0].y).max(projected_ends[1].y);
            let floor = d.workspace(point(0., bottom))[1];
            assert!(
                cached.matches(ends, roundtrip_ends, floor, Default::default()),
                "cached route must survive Diagram project/workspace at origin={origin:?} scale={scale}"
            );
            if scale < 1.0 {
                let screen: Vec<_> = cached.points.iter().map(|p| d.project(p.to_array())).collect();
                let sheet = ribbon_layer::SheetRibbon::new(
                    cached.points.clone(),
                    &screen,
                    &styles,
                    0.5,
                    4.0,
                    scale,
                )
                .expect("SheetRibbon accepts 4 pt ribbon at low zoom");
                assert!((sheet.unit * scale - 0.5).abs() < 1e-5, "unit={}", sheet.unit);
                assert!((sheet.width * scale - 4.0).abs() < 1e-5, "width={}", sheet.width);
            }
        }

        // Zooming in to 4x restores separate ports inside [0, 240].
        let (pitches_in, compact_in, _) = port_bank_layout(60., 4.0, [1, 5], 28., true);
        assert!(!compact_in);
        let pitch_screen = pitches_in[1].unwrap() * 4.0;
        for i in 0..5 {
            let cy = 30. * 4.0 + geo::port_offset(i, 5, pitch_screen, false);
            assert!((0.0..=240.0).contains(&cy), "expanded port {i} outside [0, 240]: {cy}");
        }

        // Expanded preview keeps red dashed; compact preview uses neutral gray solid.
        let empty = std::collections::BTreeSet::new();
        assert_eq!(preview_wire_style(Some(&connector), &empty, 10.), (Pattern::Dashed, colors[0]));
        let compact_nodes = std::collections::BTreeSet::from(["t1".to_owned()]);
        assert_eq!(preview_wire_style(Some(&connector), &compact_nodes, 10.), (Pattern::Solid, rgb(UNCHOSEN_WIRE)));
    }

    #[test]
    fn quarter_zoom_200px_pane_spreads_five_non_overlapping_targets_and_recompacts_at_tenth_zoom() {
        use super::{geo, port_bank_layout};

        for (min_pitch, button_hit) in [(28.0_f32, 24.0_f32), (44.0_f32, 44.0_f32)] {
            let scale = 0.25_f32;
            let (pitches, compact, _) = port_bank_layout(800., scale, [1, 5], min_pitch, false);
            assert!(!compact, "200px projected pane spreads 5 ports at 0.25x (min_pitch {min_pitch})");
            let pitch_sheet = pitches[1].unwrap();
            let sockets: Vec<Socket> = (0..5)
                .map(|i| {
                    let sheet_y = 400. + geo::port_offset(i, 5, pitch_sheet, false);
                    Socket {
                        node: "t1".into(),
                        port: format!("out{i}"),
                        label: format!("Output {i}"),
                        output: true,
                        center: point((400. + 6.) * scale, sheet_y * scale),
                        color: rgb(0x89ddbd),
                        line_style: None,
                        mode: None,
                        shown: true,
                        covered: false,
                        stack: vec![],
                        stack_pitch: 0.,
                        hit: button_hit,
                    }
                })
                .collect();
            let d = Diagram {
                strokes: vec![],
                sockets: sockets.clone(),
                compact: Default::default(),
                wires: vec![],
                hops: vec![],
                handles: BTreeMap::new(),
                indicators: vec![],
                previews: vec![],
                ring: None,
                origin: point(0., 0.),
                scale: point(scale, scale),
            };
            let mut prev_bottom = f32::NEG_INFINITY;
            for (i, s) in sockets.iter().enumerate() {
                assert!(s.center.y >= 4.0 && s.center.y <= 196.0, "port {i} y={} outside [4, 196]", s.center.y);
                let top = s.center.y - s.height() * 0.5;
                assert!(top >= prev_bottom - 0.01, "port {i} overlaps previous target: {top} < {prev_bottom}");
                prev_bottom = s.center.y + s.height() * 0.5;
                assert_eq!(d.socket(s.center, true, None).unwrap().port, format!("out{i}"));
                if i > 0 {
                    assert!(s.center.y - sockets[i - 1].center.y >= min_pitch - 0.01);
                }
                let rest_a = Vec2::new(406., 400. + geo::resting_port_offset(i, 5, min_pitch, 800.));
                let shown_a = Vec2::new(406., 400. + geo::port_offset(i, 5, pitch_sheet, false));
                let target = Vec2::new(700. - 6., 400.);
                let cached = CachedRoute::new([rest_a, target], [shown_a, target], 800., Default::default());
                let start = point(cached.points[0].x * scale, cached.points[0].y * scale);
                assert!((start.x - s.center.x).hypot(start.y - s.center.y) < 0.01);
            }
            assert!(
                port_bank_layout(800., 0.10, [1, 5], min_pitch, false).1,
                "80px projected pane re-compacts at 0.10x (min_pitch {min_pitch})"
            );
        }
    }

    #[test]
    fn feedback_and_unsnapped_backward_previews_clear_endpoint_panes_by_40() {
        use super::socket_anchor;

        let t0 = [60_f32, 200., 220., 160.];
        let t2 = [760_f32, 420., 220., 160.];
        let source = {
            let [x, y] = socket_anchor(t2, true);
            point(x, y)
        };
        let target = {
            let [x, y] = socket_anchor(t0, false);
            point(x, y)
        };

        // Feedback preview clears both endpoint panes by 40 sheet units.
        let both_bottom = (t0[1] + t0[3]).max(t2[1] + t2[3]).max(source.y).max(target.y);
        let (feedback_points, _) = route(source, &[], &[], target, both_bottom, Default::default());
        assert_eq!(feedback_points[0], source);
        assert_eq!(*feedback_points.last().unwrap(), target);
        assert!(
            feedback_points.iter().any(|p| (p.y - (both_bottom + 40.)).abs() < 0.01),
            "feedback preview must pass at y={}: {feedback_points:?}",
            both_bottom + 40.
        );

        // Unsnapped backward preview clears max(cursor.y, source_pane.bottom) by 40 sheet units.
        for cursor in [point(120., 280.), point(120., 650.)] {
            let source_bottom = (t2[1] + t2[3]).max(source.y).max(cursor.y);
            let (free_points, _) = route(source, &[], &[], cursor, source_bottom, Default::default());
            assert_eq!(free_points[0], source);
            assert_eq!(*free_points.last().unwrap(), cursor);
            assert!(
                free_points.iter().any(|p| (p.y - (source_bottom + 40.)).abs() < 0.01),
                "unsnapped backward preview to {cursor:?} must pass at y={}",
                source_bottom + 40.
            );
        }
    }

    #[test]
    fn bidirectional_wires_have_distinct_paths_and_forward_cut_preserves_feedback() {
        use super::socket_anchor;

        let t0 = [60_f32, 200., 220., 160.];
        let t1 = [410_f32, 310., 220., 160.];
        let bottom = (t0[1] + t0[3]).max(t1[1] + t1[3]);
        let pt = |[x, y]: [f32; 2]| point(x, y);

        let (fwd_pts, fwd_hops) = route(pt(socket_anchor(t0, true)), &[], &[], pt(socket_anchor(t1, false)), bottom, Default::default());
        let (rev_pts, rev_hops) = route(pt(socket_anchor(t1, true)), &[], &[], pt(socket_anchor(t0, false)), bottom, Default::default());
        assert_ne!(fwd_pts, rev_pts, "forward and feedback directions must use distinct routes");

        let make_wire = |key: &str, pts: &[super::Pos], hops: Vec<usize>| Wire {
            key: key.into(),
            revision: Some(1),
            points: pts.to_vec(),
            color: rgb(0x89ddbd),
            source: rgb(0x89ddbd),
            pattern: Pattern::Solid,
            width: 1.5,
            unit: 1.,
            arrow: Some(1.),
            hops,
            bundle: None,
            paint: WirePaint::Line,
            dim_offscreen: false,
            reveal_span: [0., 1.],
        };
        let make_hop = |from: &str, to: &str, pts: &[super::Pos]| Hop {
            segment: Segment {
                from: from.into(),
                to: to.into(),
                edges: vec![format!("{from}>{to}")],
                muted: false,
            },
            points: pts.to_vec(),
            reveal_span: [0., 1.],
        };
        let d = Diagram {
            strokes: vec![],
            sockets: vec![],
            compact: Default::default(),
            wires: vec![
                make_wire("t0/out>t1/in", &fwd_pts, fwd_hops),
                make_wire("t1/out>t0/in", &rev_pts, rev_hops),
            ],
            hops: vec![
                make_hop("t0/out", "t1/in", &fwd_pts),
                make_hop("t1/out", "t0/in", &rev_pts),
            ],
            handles: BTreeMap::new(),
            indicators: vec![],
            previews: vec![],
            ring: None,
            origin: point(0., 0.),
            scale: point(1., 1.),
        };

        let fwd_path = MeasuredPath::new(&fwd_pts);
        let fwd_mid = fwd_path.at(fwd_path.total() * 0.5);
        let rev_path = MeasuredPath::new(&rev_pts);
        let rev_mid = rev_path.at(rev_path.total() * 0.5);
        assert_eq!(d.nearest_segment(fwd_mid).map(|(k, _)| k), Some("t0/out>t1/in"));
        assert_eq!(d.nearest_segment(rev_mid).map(|(k, _)| k), Some("t1/out>t0/in"));

        // Cutting across only the forward midpoint intersects the forward wire and preserves feedback.
        let cut_path = [point(fwd_mid.x, fwd_mid.y - 40.), point(fwd_mid.x, fwd_mid.y + 40.)];
        let cuts = d.crossings(&cut_path, point(1100., 800.));
        assert_eq!(cuts.len(), 1);
        assert_eq!(cuts[0].segment.edges, vec!["t0/out>t1/in".to_string()]);
    }

    #[test]
    fn chain_and_fan_in_return_lanes_stay_readable_and_stable_under_zoom_jitter() {
        use super::{geo, port_bank_layout, socket_anchor, wire_lanes::{ReturnLanePlan, Wire as LaneWire}};

        const SEPARATION: f32 = 6.0;
        let runs = |points: &[Vec2]| -> Vec<(bool, f32, f32, f32)> {
            let mut out = Vec::new();
            for s in points.windows(2) {
                let (a, b) = (s[0], s[1]);
                if (a.y - b.y).abs() < 0.01 && (a.x - b.x).abs() >= 4.0 {
                    out.push((true, a.y, a.x.min(b.x), a.x.max(b.x)));
                } else if (a.x - b.x).abs() < 0.01 && (a.y - b.y).abs() >= 4.0 {
                    out.push((false, a.x, a.y.min(b.y), a.y.max(b.y)));
                }
            }
            out
        };
        let metrics = |routes: &[std::rc::Rc<[Vec2]>], scale: f32| -> (f32, f32, usize) {
            let per: Vec<_> = routes.iter().map(|pts| runs(pts)).collect();
            let mut total_px = 0.0_f32;
            let mut min_gap_px = f32::INFINITY;
            for i in 0..per.len() {
                for j in (i + 1)..per.len() {
                    for &(hi, ci, lo_i, hi_i) in &per[i] {
                        for &(hj, cj, lo_j, hi_j) in &per[j] {
                            if hi != hj || (ci - cj).abs() * scale >= SEPARATION {
                                continue;
                            }
                            total_px += (hi_i.min(hi_j) - lo_i.max(lo_j)).max(0.0) * scale;
                            let between = lo_i.max(lo_j) - hi_i.min(hi_j);
                            if between > 0.0 {
                                min_gap_px = min_gap_px.min(between * scale);
                            }
                        }
                    }
                }
            }
            let mut crossings = 0usize;
            for i in 0..per.len() {
                for j in 0..per.len() {
                    if i == j {
                        continue;
                    }
                    for &(hv, x, y_lo, y_hi) in &per[i] {
                        if hv {
                            continue;
                        }
                        for &(hh, y, x_lo, x_hi) in &per[j] {
                            if !hh {
                                continue;
                            }
                            if x > x_lo + 0.5 && x < x_hi - 0.5 && y > y_lo + 0.5 && y < y_hi - 0.5 {
                                crossings += 1;
                            }
                        }
                    }
                }
            }
            (total_px, min_gap_px, crossings)
        };

        let find_threshold = |base_height: f32, counts: [usize; 2], hit: f32| -> f32 {
            let (mut high, mut low) = (1.5_f32, 0.05_f32);
            for _ in 0..24 {
                let mid = (high + low) * 0.5;
                if !port_bank_layout(base_height, mid, counts, hit, false).1 {
                    high = mid;
                } else {
                    low = mid;
                }
            }
            (high + low) * 0.5
        };

        // 1. Nine-pane chain (8 return wires).
        let chain_rects: Vec<[f32; 4]> = (0..9).map(|i| [i as f32 * 170., 0., 150., 160.]).collect();
        let chain_edges: Vec<(usize, usize)> = (1..9).map(|i| (i, i - 1)).collect();
        let counts = [1_usize, 5]; // codex: 1 input, 5 outputs ("send" is index 1)
        let hit = 28.0_f32;
        let threshold = find_threshold(160., counts, hit);
        assert!((threshold - 0.75).abs() < 1e-3, "unexpected compact threshold {threshold}");

        let make_lane_wires = |rects: &[[f32; 4]], edges: &[(usize, usize)], hit_pitch: f32| -> Vec<LaneWire> {
            edges
                .iter()
                .map(|&(from, to)| {
                    let rf = rects[from];
                    let rt = rects[to];
                    let [fx, fy] = socket_anchor(rf, true);
                    let [tx, ty] = socket_anchor(rt, false);
                    let source = Vec2::new(fx, fy + geo::resting_port_offset(1, counts[1], hit_pitch, rf[3]));
                    let target = Vec2::new(tx, ty + geo::resting_port_offset(0, counts[0], hit_pitch, rt[3]));
                    let bottom = (rf[1] + rf[3]).max(rt[1] + rt[3]).max(source.y).max(target.y);
                    LaneWire {
                        key: format!("t{}/send>t{}/in", from + 1, to + 1),
                        source,
                        target,
                        bottom,
                    }
                })
                .collect()
        };

        let chain_lane_wires = make_lane_wires(&chain_rects, &chain_edges, hit);
        let mut plan = ReturnLanePlan::default();
        let planned = plan.update(chain_lane_wires.clone()).to_vec();
        assert_eq!(plan.stats.cramped, 0);
        assert_eq!(plan.builds, 1);

        let build_routes = |rects: &[[f32; 4]],
                            edges: &[(usize, usize)],
                            lane_wires: &[LaneWire],
                            lanes: &[Option<super::wire_lanes::Lanes>],
                            scale: f32,
                            hit_pitch: f32,
                            was_compact: bool|
         -> (bool, Vec<CachedRoute>) {
            let (pitches, compact, _) = port_bank_layout(160., scale, counts, hit_pitch, was_compact);
            let out_pitch = pitches[1].unwrap_or(0.);
            let routes = edges
                .iter()
                .enumerate()
                .map(|(idx, &(from, to))| {
                    let [fx, fy] = socket_anchor(rects[from], true);
                    let [tx, ty] = socket_anchor(rects[to], false);
                    let shown_a = Vec2::new(fx, fy + geo::port_offset(1, counts[1], out_pitch, compact));
                    let shown_b = Vec2::new(tx, ty);
                    let lw = &lane_wires[idx];
                    CachedRoute::new(
                        [lw.source, lw.target],
                        [shown_a, shown_b],
                        lw.bottom,
                        lanes[idx].unwrap_or_default(),
                    )
                })
                .collect();
            (compact, routes)
        };

        for (label, zoom) in [("1x", 1.0_f32), ("above", threshold * 1.03), ("below", threshold * 0.97)] {
            let (_, cached) = build_routes(&chain_rects, &chain_edges, &chain_lane_wires, &planned, zoom, hit, false);
            let sheet_routes: Vec<_> = cached.iter().map(|c| c.points.clone()).collect();
            for (idx, c) in cached.iter().enumerate() {
                assert!(
                    c.points[0].distance(c.inputs.shown[0]) <= 0.5
                        && c.points.last().unwrap().distance(c.inputs.shown[1]) <= 0.5,
                    "chain {label} wire {idx} missed its own sockets"
                );
            }
            if label != "1x" {
                let (total_px, min_gap_px, crossings) = metrics(&sheet_routes, zoom);
                assert_eq!(total_px, 0.0, "chain {label}: collinear overlap {total_px} px");
                assert!(min_gap_px >= 24.0, "chain {label}: same-line gap {min_gap_px} px < 24");
                assert!(crossings <= 13, "chain {label}: crossings {crossings} > 13");
            }
        }

        // +-2% zoom jitter around threshold for 60 frames: at most 1 compact flip, zero lane replans,
        // and zero post-collapse route rebuilds or non-zoom screen jumps.
        let origin = Vec2::new(60., 120.);
        let mut compact = port_bank_layout(160., threshold * 1.15, counts, hit, false).1;
        let (_, mut cached) = build_routes(&chain_rects, &chain_edges, &chain_lane_wires, &planned, threshold * 1.15, hit, false);
        let mut prev_zoom = threshold * 1.15;
        let mut prev_screen: Vec<Vec<Vec2>> = cached
            .iter()
            .map(|c| c.points.iter().map(|&p| origin + p * prev_zoom).collect())
            .collect();
        let mut compact_flips = 0usize;
        let mut post_collapse_frames = 0usize;
        let mut post_collapse_rebuilds = 0usize;
        let mut worst_post_collapse_jump = 0.0_f32;
        for frame in 0..60 {
            let zoom = threshold * (1.0 + 0.02 * (frame as f32 * 0.9).sin());
            let _ = plan.update(chain_lane_wires.clone());
            let (pitches, next_compact, _) = port_bank_layout(160., zoom, counts, hit, compact);
            let flipped = next_compact != compact;
            if flipped {
                compact_flips += 1;
            }
            compact = next_compact;
            let out_pitch = pitches[1].unwrap_or(0.);
            let mut rebuilt = false;
            for (idx, &(from, to)) in chain_edges.iter().enumerate() {
                let [fx, fy] = socket_anchor(chain_rects[from], true);
                let [tx, ty] = socket_anchor(chain_rects[to], false);
                let shown = [
                    Vec2::new(fx, fy + geo::port_offset(1, counts[1], out_pitch, compact)),
                    Vec2::new(tx, ty),
                ];
                let lw = &chain_lane_wires[idx];
                let lane = planned[idx].unwrap_or_default();
                if !cached[idx].matches([lw.source, lw.target], shown, lw.bottom, lane) {
                    cached[idx] = CachedRoute::new([lw.source, lw.target], shown, lw.bottom, lane);
                    rebuilt = true;
                }
            }
            let screen: Vec<Vec<Vec2>> = cached
                .iter()
                .map(|c| c.points.iter().map(|&p| origin + p * zoom).collect())
                .collect();
            if compact && !flipped {
                post_collapse_frames += 1;
                if rebuilt {
                    post_collapse_rebuilds += 1;
                }
                for (a, b) in prev_screen.iter().zip(&screen) {
                    assert_eq!(a.len(), b.len());
                    for (&pa, &pb) in a.iter().zip(b) {
                        let expected = origin + (pa - origin) * (zoom / prev_zoom);
                        worst_post_collapse_jump = worst_post_collapse_jump.max(pb.distance(expected));
                    }
                }
            }
            prev_screen = screen;
            prev_zoom = zoom;
        }
        assert!(compact && post_collapse_frames > 0, "chain jitter never entered compact mode");
        assert!(compact_flips <= 1, "chain compact flipped {compact_flips} times");
        assert_eq!(plan.builds, 1, "zoom jitter must never replan return lanes");
        assert_eq!(post_collapse_rebuilds, 0, "compact jitter must reuse every cached route");
        assert!(worst_post_collapse_jump < 1e-2, "unexpected screen jump {worst_post_collapse_jump}");

        // Center port (index 2 of 5) stays at offset 0 across compact collapse and zoom, so
        // CachedRoute::matches succeeds on every single jitter frame with 0 rebuilds.
        let center_wires: Vec<LaneWire> = chain_edges
            .iter()
            .map(|&(from, to)| {
                let rf = chain_rects[from];
                let rt = chain_rects[to];
                let source = Vec2::from(socket_anchor(rf, true));
                let target = Vec2::from(socket_anchor(rt, false));
                let bottom = (rf[1] + rf[3]).max(rt[1] + rt[3]).max(source.y).max(target.y);
                LaneWire {
                    key: format!("t{}/turn_completed>t{}/in", from + 1, to + 1),
                    source,
                    target,
                    bottom,
                }
            })
            .collect();
        let mut center_plan = ReturnLanePlan::default();
        let center_planned = center_plan.update(center_wires.clone()).to_vec();
        let mut center_cached: Vec<CachedRoute> = center_wires
            .iter()
            .zip(&center_planned)
            .map(|(lw, lane)| CachedRoute::new([lw.source, lw.target], [lw.source, lw.target], lw.bottom, lane.unwrap_or_default()))
            .collect();
        let mut center_compact = port_bank_layout(160., threshold * 1.15, counts, hit, false).1;
        let mut center_flips = 0usize;
        let mut center_rebuilds = 0usize;
        for frame in 0..60 {
            let zoom = threshold * (1.0 + 0.02 * (frame as f32 * 0.9).sin());
            let (pitches, next_compact, _) = port_bank_layout(160., zoom, counts, hit, center_compact);
            if next_compact != center_compact {
                center_flips += 1;
            }
            center_compact = next_compact;
            let out_pitch = pitches[1].unwrap_or(0.);
            let mut any_rebuilt = false;
            for (idx, &(from, to)) in chain_edges.iter().enumerate() {
                let [fx, fy] = socket_anchor(chain_rects[from], true);
                let [tx, ty] = socket_anchor(chain_rects[to], false);
                let shown = [
                    Vec2::new(fx, fy + geo::port_offset(2, counts[1], out_pitch, center_compact)),
                    Vec2::new(tx, ty),
                ];
                let lw = &center_wires[idx];
                let lane = center_planned[idx].unwrap_or_default();
                if !center_cached[idx].matches([lw.source, lw.target], shown, lw.bottom, lane) {
                    center_cached[idx] = CachedRoute::new([lw.source, lw.target], shown, lw.bottom, lane);
                    any_rebuilt = true;
                }
            }
            if any_rebuilt {
                center_rebuilds += 1;
            }
        }
        assert!(center_flips <= 1, "center-port chain compact flipped {center_flips} times");
        assert_eq!(center_rebuilds, 0, "center-port chain jitter rebuilt routes {center_rebuilds} times");

        // Check both sides of the compact threshold with a shared input.
        let mut fan_rects = vec![[0_f32, 0., 150., 160.]];
        for i in 0..8 {
            fan_rects.push([220. + i as f32 * 170., 0., 150., 160.]);
        }
        let fan4_edges: Vec<(usize, usize)> = (1..=4).map(|i| (i, 0)).collect();
        let fan4_wires = make_lane_wires(&fan_rects, &fan4_edges, hit);
        let mut fan4_plan = ReturnLanePlan::default();
        let fan4_planned = fan4_plan.update(fan4_wires.clone()).to_vec();
        assert_eq!(fan4_plan.stats.cramped, 0);
        for zoom in [threshold * 1.03, threshold * 0.97] {
            let (_, cached) = build_routes(&fan_rects, &fan4_edges, &fan4_wires, &fan4_planned, zoom, hit, false);
            let sheet_routes: Vec<_> = cached.iter().map(|c| c.points.clone()).collect();
            let (total_px, min_gap_px, crossings) = metrics(&sheet_routes, zoom);
            assert_eq!(total_px, 0.0, "4-wire fan-in overlap {total_px} px at zoom {zoom}");
            assert!(min_gap_px >= 24.0, "4-wire fan-in same-line gap {min_gap_px} px < 24 at zoom {zoom}");
            assert_eq!(crossings, 0, "4-wire fan-in crossings {crossings} at zoom {zoom}");
        }

        let fan8_edges: Vec<(usize, usize)> = (1..=8).map(|i| (i, 0)).collect();
        let fan8_wires = make_lane_wires(&fan_rects, &fan8_edges, hit);
        let mut fan8_plan = ReturnLanePlan::default();
        let fan8_planned = fan8_plan.update(fan8_wires.clone()).to_vec();
        assert_eq!(fan8_plan.stats.cramped, 0);
        for zoom in [1.0_f32, threshold * 1.03, threshold * 0.97] {
            let (_, cached) = build_routes(&fan_rects, &fan8_edges, &fan8_wires, &fan8_planned, zoom, hit, false);
            let routes: Vec<_> = cached.iter().map(|c| c.points.clone()).collect();
            let (shared, _, crossings) = metrics(&routes, zoom);
            assert_eq!(shared, 0., "8-wire fan-in overlap at zoom {zoom}");
            assert_eq!(crossings, 0, "8-wire fan-in crossings at zoom {zoom}");
            for c in &cached {
                assert!(
                    c.points[0].distance(c.inputs.shown[0]) <= 0.5
                        && c.points.last().unwrap().distance(c.inputs.shown[1]) <= 0.5
                );
            }
        }
        let mut fan8_compact = port_bank_layout(160., threshold * 1.15, counts, hit, false).1;
        let (_, mut fan8_cached) = build_routes(&fan_rects, &fan8_edges, &fan8_wires, &fan8_planned, threshold * 1.15, hit, false);
        let mut fan8_prev_zoom = threshold * 1.15;
        let mut fan8_prev_screen: Vec<Vec<Vec2>> = fan8_cached
            .iter()
            .map(|c| c.points.iter().map(|&p| origin + p * fan8_prev_zoom).collect())
            .collect();
        let mut fan8_flips = 0usize;
        let mut fan8_post_collapse_frames = 0usize;
        let mut fan8_post_collapse_rebuilds = 0usize;
        let mut fan8_worst_post_collapse_jump = 0.0_f32;
        for frame in 0..60 {
            let zoom = threshold * (1.0 + 0.02 * (frame as f32 * 0.9).sin());
            let _ = fan8_plan.update(fan8_wires.clone());
            let (pitches, next_compact, _) = port_bank_layout(160., zoom, counts, hit, fan8_compact);
            let flipped = next_compact != fan8_compact;
            if flipped {
                fan8_flips += 1;
            }
            fan8_compact = next_compact;
            let out_pitch = pitches[1].unwrap_or(0.);
            let mut rebuilt = false;
            for (idx, &(from, to)) in fan8_edges.iter().enumerate() {
                let [fx, fy] = socket_anchor(fan_rects[from], true);
                let [tx, ty] = socket_anchor(fan_rects[to], false);
                let shown = [
                    Vec2::new(fx, fy + geo::port_offset(1, counts[1], out_pitch, fan8_compact)),
                    Vec2::new(tx, ty),
                ];
                let lw = &fan8_wires[idx];
                let lane = fan8_planned[idx].unwrap_or_default();
                if !fan8_cached[idx].matches([lw.source, lw.target], shown, lw.bottom, lane) {
                    fan8_cached[idx] = CachedRoute::new([lw.source, lw.target], shown, lw.bottom, lane);
                    rebuilt = true;
                }
            }
            let screen: Vec<Vec<Vec2>> = fan8_cached
                .iter()
                .map(|c| c.points.iter().map(|&p| origin + p * zoom).collect())
                .collect();
            if fan8_compact && !flipped {
                fan8_post_collapse_frames += 1;
                if rebuilt {
                    fan8_post_collapse_rebuilds += 1;
                }
                for (a, b) in fan8_prev_screen.iter().zip(&screen) {
                    assert_eq!(a.len(), b.len());
                    for (&pa, &pb) in a.iter().zip(b) {
                        let expected = origin + (pa - origin) * (zoom / fan8_prev_zoom);
                        fan8_worst_post_collapse_jump = fan8_worst_post_collapse_jump.max(pb.distance(expected));
                    }
                }
            }
            fan8_prev_screen = screen;
            fan8_prev_zoom = zoom;
        }
        assert!(fan8_compact && fan8_post_collapse_frames > 0, "8-wire fan-in jitter never entered compact mode");
        assert!(fan8_flips <= 1, "8-wire fan-in compact flipped {fan8_flips} times");
        assert_eq!(fan8_plan.builds, 1);
        assert_eq!(fan8_post_collapse_rebuilds, 0, "8-wire fan-in compact jitter must reuse every cached route");
        assert!(fan8_worst_post_collapse_jump < 1e-2, "8-wire fan-in unexpected screen jump {fan8_worst_post_collapse_jump}");
    }

    #[test]
    fn failed_pulse_tracks_live_and_detached_wire_across_zoom_and_pan() {
        use super::{Pulse, PulseRoutes, socket_anchor};

        let t1 = [0_f32, 30., 200., 200.];
        let t2 = [400_f32, 180., 200., 200.];
        let ends = [Vec2::from(socket_anchor(t1, true)), Vec2::from(socket_anchor(t2, false))];
        let bottom = (t1[1] + t1[3]).max(t2[1] + t2[3]);
        let cached = CachedRoute::new(ends, ends, bottom, Default::default());
        let sheet_pts: Vec<super::Pos> = cached.points.iter().map(|p| point(p.x, p.y)).collect();
        let sheet_path = MeasuredPath::new(&sheet_pts);
        let sheet_at_45 = sheet_path.at(sheet_path.total() * 0.45);

        let edge = Edge {
            from: "t1".into(),
            from_port: "send".into(),
            to: "t2".into(),
            to_port: "in".into(),
            send: true,
            revision: Some(1),
            ..Default::default()
        };
        let pulse = Pulse {
            event_id: "fail-zoom".into(),
            edge: edge.key(),
            edge_revision: 1,
            failed: true,
            confirmed: false,
            age: graffitty_client_core::graph_flow::pulse_duration(sheet_path.total()) * 0.45,
            clock: Default::default(),
        };
        // First paint at 1x locks `PulseClock` duration before zooming/panning.
        let initial = pulse.paint_frame(sheet_path.total());
        assert!(!initial.receipt && !initial.finished && initial.opacity > 0.);
        assert!((initial.distance - sheet_path.total() * 0.45).abs() < 1e-3);
        let mut routes = PulseRoutes::new();
        let tab = 7_u64;

        for (step, zoom) in [0.4_f32, 2.5, 0.65, 1.8].into_iter().enumerate() {
            let offset = [250. * step as f32, -120. * step as f32];
            // d.project(p) = (p - origin) * scale == p * zoom + offset
            let origin = point(-offset[0] / zoom, -offset[1] / zoom);
            let mut d = Diagram {
                strokes: vec![],
                sockets: vec![],
                compact: Default::default(),
                wires: vec![],
                hops: vec![],
                handles: BTreeMap::new(),
                indicators: vec![],
                previews: vec![],
                ring: None,
                origin,
                scale: point(zoom, zoom),
            };
            if step < 2 {
                let projected: Vec<super::Pos> = cached.points.iter().map(|p| d.project(p.to_array())).collect();
                // Mirror graph_wires: cache last painted route in sheet coordinates.
                routes.insert(
                    (edge.key(), 1),
                    (tab, projected.iter().map(|&p| d.workspace(p)).collect()),
                );
                d.wires.push(Wire {
                    key: edge.key(),
                    revision: Some(1),
                    points: projected,
                    color: rgb(0x89ddbd),
                    source: rgb(0x89ddbd),
                    pattern: Pattern::Dashed,
                    width: 1.5,
                    unit: zoom.max(1.),
                    arrow: Some(zoom),
                    hops: vec![0],
                    bundle: None,
                    paint: WirePaint::Line,
                    dim_offscreen: false,
                    reveal_span: [0., 1.],
                });
            }

            let (points, _, detached) = d
                .pulse_route(&pulse, tab, &routes)
                .expect("failed pulse must keep a route before and after disconnect");
            assert_eq!(detached, step >= 2, "step {step}");
            let measured = MeasuredPath::new(&points);
            let frame = pulse.paint_frame(measured.total());
            assert!(!frame.receipt && !frame.finished && frame.opacity > 0., "step {step}");
            let center = measured.at(frame.distance);
            let expected = d.project([sheet_at_45.x, sheet_at_45.y]);
            assert!(
                (center.x - expected.x).hypot(center.y - expected.y) < 1e-2,
                "step {step} zoom {zoom}: cross at {center:?} != {expected:?}"
            );
            if step >= 2 {
                let unprojected: Vec<[f32; 2]> = points.iter().map(|&p| d.workspace(p)).collect();
                assert_eq!(unprojected.len(), cached.points.len());
                for (u, s) in unprojected.iter().zip(cached.points.iter()) {
                    assert!(
                        (u[0] - s.x).hypot(u[1] - s.y) < 1e-2,
                        "step {step}: detached trail diverged from sheet route"
                    );
                }
            }
        }
    }

    #[test]
    fn receipt_waits_for_traversal_then_lands_within_25pt_of_target_and_hint_formats_pending() {
        use super::{Pulse, arrival_marker, hint_key, socket_anchor};

        let t1 = [0_f32, 0., 200., 200.];
        let t2 = [600_f32, 250., 200., 200.];
        let ends = [Vec2::from(socket_anchor(t1, true)), Vec2::from(socket_anchor(t2, false))];
        let cached = CachedRoute::new(ends, ends, 450., Default::default());
        let points: Vec<super::Pos> = cached.points.iter().map(|p| point(p.x, p.y)).collect();
        let total = MeasuredPath::new(&points).total();

        let edge = Edge {
            from: "t1".into(),
            from_port: "send".into(),
            to: "t2".into(),
            to_port: "in".into(),
            send: true,
            revision: Some(2),
            ..Default::default()
        };
        let wire = Wire {
            key: edge.key(),
            revision: Some(2),
            points: points.clone(),
            color: rgb(0x89ddbd),
            source: rgb(0x89ddbd),
            pattern: Pattern::Dashed,
            width: 1.5,
            unit: 1.,
            arrow: Some(1.),
            hops: vec![0],
            bundle: None,
            paint: WirePaint::Line,
            dim_offscreen: false,
            reveal_span: [0., 1.],
        };
        let mut pulse = Pulse {
            event_id: "fresh".into(),
            edge: edge.key(),
            edge_revision: 2,
            failed: false,
            confirmed: true,
            age: 0.3,
            clock: Default::default(),
        };

        // Mid-flight: receipt checkmark waits for traversal and 3x zoom preserves fractional handoff distance.
        let in_flight = pulse.paint_frame(total);
        assert!(!in_flight.receipt && in_flight.distance > 0.);
        let zoomed = pulse.paint_frame(total * 3.0);
        assert!(!zoomed.receipt);
        assert!((zoomed.distance - in_flight.distance * 3.0).abs() < 1e-3);

        // After arrival: paint_pulse switches to receipt mode and places the checkmark within 25 pt of the target socket.
        pulse.age = graffitty_client_core::graph_flow::pulse_duration(total) + 0.01;
        let arrived = pulse.paint_frame(total);
        assert!(arrived.receipt && arrived.opacity > 0. && !arrived.finished);
        let check_center = arrival_marker(std::slice::from_ref(&wire), &pulse.edge, &points, 1.0);
        let tip = *points.last().unwrap();
        let dist = (check_center.x - tip.x).hypot(check_center.y - tip.y);
        assert!(dist < 25.0, "receipt checkmark landed {dist} pt from receiving port (limit 25)");

        // Hover tooltip path (`hint_key` + `edge_hint`) surfaces pending count and progress detail.
        let raw = serde_json::json!({
            "nodes": [
                {"node": "t1", "provider": "codex"},
                {"node": "t2", "provider": "codex"}
            ],
            "edges": [{"from": "t1", "from_port": "send", "to": "t2", "to_port": "in", "revision": 2, "created_revision": 2}],
            "journal": {"by_edge": {"t1/send>t2/in": {"pending": 1, "total": 1, "by_revision": {"2": {"pending": 1, "total": 1}}}}},
            "receipts": [{"edge": "t1/send>t2/in", "edge_revision": 2, "status": "pending", "message": "Waiting for another branch"}]
        });
        let hint = graffitty_client_core::graph_inspector::edge_hint(&raw, &hint_key(&edge), "en-US");
        assert!(hint.contains("pending"), "missing pending in hint: {hint}");
        assert!(hint.contains("Waiting for another branch"), "missing progress message in hint: {hint}");
    }

    #[test]
    fn wheel_pinch_and_direct_zoom_keep_port_anchors_aligned_for_120_frames() {
        use crate::flat_world::Wall;
        use crate::framing::{
            FrameMode, Navigation, WheelZoom, wall_continuous_position, wall_gesture_anchor_and_delta,
        };
        use gpui::{Bounds, Pixels, Point, px, size};
        use graffitty_scene_core::main_detent::{fit_in_insets, zoom_offset_about};
        use std::time::{Duration, Instant};
        use super::{geo, port_bank_layout, socket_anchor, socket_sheet};

        let tab_bar = 40_f32;
        let area = [40_f32, 20., 1160., 760.];
        let fit = fit_in_insets([1600., 900.], [0.; 4], area, area, 0.65);
        let bounds = Bounds::new(point(px(0.), px(tab_bar)), size(px(1600.), px(900.)));
        let center = point(px(800.), px(tab_bar + 450.));
        let panes = [
            ("t0", [540_f32, 340., 220., 160.], [1_usize, 1]),
            ("t1", [840_f32, 340., 220., 160.], [1_usize, 5]),
        ];
        let hit = 28.0_f32;
        let frame_dt = Duration::from_nanos(16_666_667);

        // Production `Desktop::flat_wall` binds `Wall.zoom`/`Wall.offset` to
        // `self.adaptive` (1.0 / ZERO during manual zoom), not `self.navigation`.
        let surfaces: [(&str, Option<(Bounds<Pixels>, Wall)>); 2] = [
            ("flat-2d", None),
            (
                "flat-3d",
                Some((
                    bounds,
                    Wall {
                        edge_margin: 70.,
                        tilt: Vec2::new(6f32.to_radians(), -4f32.to_radians()),
                        curvature: 10f32.to_radians(),
                        ..Wall::default()
                    },
                )),
            ),
        ];

        for (surface_name, surface) in surfaces {
            let initial_sheet = wall_continuous_position(surface, center);
            let canvas_under_center = [
                area[0] + (f32::from(initial_sheet.x) - fit.1) / fit.0,
                area[1] + (f32::from(initial_sheet.y) - tab_bar - fit.2) / fit.0,
            ];

            let camera_canvas = |(scale, x, y): (f32, f32, f32), sheet: [f32; 2]| -> [f32; 2] {
                [x + (sheet[0] - area[0]) * scale, y + (sheet[1] - area[1]) * scale]
            };
            let project_window = |canvas: [f32; 2]| -> Point<Pixels> {
                let p = point(px(canvas[0]), px(tab_bar + canvas[1]));
                match surface {
                    Some((b, wall)) => wall.project(b, p).expect("visible zoomed sheet point"),
                    None => p,
                }
            };
            let apply_zoom = |nav: &mut Navigation, factor: f32, at: Point<Pixels>| {
                let (anchor, delta) = wall_gesture_anchor_and_delta(surface, tab_bar, at, [0., 0.]);
                let (next_scale, next_offset) =
                    zoom_offset_about(nav.scale(), Vec2::from(nav.offset()), factor, anchor, delta);
                *nav = nav.transformed(FrameMode::Overview, factor, next_scale, [next_offset.x, next_offset.y]);
            };

            let check_ports = |nav: Navigation, was_compact: &mut [bool; 2], samples: &mut usize, lagging: &mut usize| {
                let proj @ (scale, x, y) = nav.project(fit.0, fit.1, fit.2);
                // Anchor under the zoom center must stay pinned on every frame.
                let projected_center = project_window(camera_canvas(proj, canvas_under_center));
                let anchor_err = (f32::from(projected_center.x) - f32::from(center.x))
                    .hypot(f32::from(projected_center.y) - f32::from(center.y));
                assert!(anchor_err <= 0.5, "{surface_name}: zoom anchor drifted by {anchor_err} pt");

                // Build Diagram with the same origin/scale and port placement as Desktop::build_diagram.
                let mut d = Diagram {
                    strokes: vec![],
                    sockets: vec![],
                    compact: Default::default(),
                    wires: vec![],
                    hops: vec![],
                    handles: BTreeMap::new(),
                    indicators: vec![],
                    previews: vec![],
                    ring: None,
                    origin: point(area[0] - x / scale, area[1] - y / scale),
                    scale: point(scale, scale),
                };
                let mut expected_sheets = Vec::new();
                for (pane_idx, (node, rect, counts)) in panes.iter().enumerate() {
                    let (pitches, compact, stack_pitches) =
                        port_bank_layout(rect[3], scale, *counts, hit, was_compact[pane_idx]);
                    was_compact[pane_idx] = compact;
                    if compact {
                        d.compact.insert((*node).into());
                    }
                    for output in [false, true] {
                        let count = counts[output as usize];
                        let anchor = d.project(socket_anchor(*rect, output));
                        let sheet_pitch = pitches[output as usize].unwrap_or(0.);
                        let pitch = sheet_pitch * scale;
                        let stack_pitch = stack_pitches[output as usize];
                        for i in 0..count {
                            let port_id = if output { format!("out{i}") } else { format!("in{i}") };
                            let offset_y = geo::port_offset(i, count, pitch, compact);
                            let shown = !compact || i == 0;
                            d.sockets.push(Socket {
                                node: (*node).into(),
                                port: port_id.clone(),
                                label: port_id.clone(),
                                output,
                                center: point(anchor.x, anchor.y + offset_y),
                                color: rgb(0x89ddbd),
                                line_style: None,
                                mode: None,
                                shown,
                                covered: false,
                                stack: if compact && i == 0 { vec![rgb(0x89ddbd); count] } else { vec![] },
                                stack_pitch,
                                hit: 24.,
                            });
                            if shown {
                                expected_sheets.push((
                                    (*node).to_string(),
                                    port_id,
                                    output,
                                    *rect,
                                    socket_sheet(*rect, output, i, count, sheet_pitch, compact),
                                ));
                            }
                        }
                    }
                }

                super::marker_stability_tests::check_projected_return_markers(
                    [d.origin.x, d.origin.y], scale, |p| {
                        let screen = project_window([p.x, p.y]);
                        Vec2::new(f32::from(screen.x), f32::from(screen.y))
                    },
                );
                let mut frame_lag = false;
                for (node, port_id, output, rect, sheet_pos) in expected_sheets {
                    let sock = d
                        .sockets
                        .iter()
                        .find(|s| s.node == node && s.port == port_id && s.output == output)
                        .expect("shown socket");
                    let drawn_win = project_window([sock.center.x, sock.center.y]);
                    let expected_win = project_window(camera_canvas(proj, sheet_pos.to_array()));
                    let err = (f32::from(drawn_win.x) - f32::from(expected_win.x))
                        .hypot(f32::from(drawn_win.y) - f32::from(expected_win.y));
                    *samples += 1;
                    if !err.is_finite() || err > 1.0 {
                        frame_lag = true;
                    }
                    let recovered = d.workspace(sock.center);
                    assert!(
                        (recovered[0] - sheet_pos.x).hypot(recovered[1] - sheet_pos.y) < 1e-2,
                        "{surface_name}: socket workspace round-trip drifted for {node}/{port_id}"
                    );
                    let hit_canvas = wall_continuous_position(surface, drawn_win);
                    let hit_pos = point(f32::from(hit_canvas.x), f32::from(hit_canvas.y) - tab_bar);
                    let picked = d.socket(hit_pos, output, None).expect("socket hit-test");
                    assert_eq!(
                        (picked.node.as_str(), picked.port.as_str()),
                        (node.as_str(), port_id.as_str()),
                        "{surface_name}: hit-test missed projected socket"
                    );
                    let edge_win = project_window(camera_canvas(
                        proj,
                        [if output { rect[0] + rect[2] } else { rect[0] }, sheet_pos.y],
                    ));
                    if output {
                        assert!(f32::from(drawn_win.x) > f32::from(edge_win.x), "{surface_name}: output crossed inside pane");
                    } else {
                        assert!(f32::from(drawn_win.x) < f32::from(edge_win.x), "{surface_name}: input crossed inside pane");
                    }
                }
                if frame_lag {
                    *lagging += 1;
                }
            };

            // 1. Eased mouse wheel (120 frames, notches every 10 frames alternating in/out).
            let mut nav = Navigation::default();
            let mut wheel = WheelZoom::default();
            let mut now = Instant::now();
            let mut was_compact = [false; 2];
            let (mut samples, mut lagging) = (0usize, 0usize);
            for i in 0..120 {
                if i % 10 == 0 {
                    let notches = if (i / 40) % 2 == 0 { 1.0 } else { -1.0 };
                    let step = wheel.add_toward(notches, center, now, None);
                    apply_zoom(&mut nav, step.exp(), center);
                }
                now += frame_dt;
                let step = wheel.advance(now);
                if step != 0. {
                    apply_zoom(&mut nav, step.exp(), wheel.at());
                }
                check_ports(nav, &mut was_compact, &mut samples, &mut lagging);
            }
            assert!(samples >= 120 * 4 && lagging == 0, "{surface_name} mouse wheel: samples={samples}, lagging={lagging}");

            // 2. Pinch zoom (120 frames, alternating 1.03 / 0.97 every 30 frames).
            let mut nav = Navigation::default();
            let mut was_compact = [false; 2];
            let (mut samples, mut lagging) = (0usize, 0usize);
            for i in 0..120 {
                let factor = if (i / 30) % 2 == 0 { 1.03_f32 } else { 0.97_f32 };
                apply_zoom(&mut nav, factor, center);
                check_ports(nav, &mut was_compact, &mut samples, &mut lagging);
            }
            assert!(was_compact[1], "{surface_name} pinch should cross multi-port compact threshold");
            assert!(samples >= 120 * 4 && lagging == 0, "{surface_name} pinch: samples={samples}, lagging={lagging}");

            // 3. Direct zoom (120 frames, alternating 1.02 / 0.98 every 30 frames).
            let mut nav = Navigation::default();
            let mut was_compact = [false; 2];
            let (mut samples, mut lagging) = (0usize, 0usize);
            for i in 0..120 {
                let factor = if (i / 30) % 2 == 0 { 1.02_f32 } else { 0.98_f32 };
                apply_zoom(&mut nav, factor, center);
                check_ports(nav, &mut was_compact, &mut samples, &mut lagging);
            }
            assert!(samples >= 120 * 4 && lagging == 0, "{surface_name} direct zoom: samples={samples}, lagging={lagging}");
        }
    }

    #[test]
    fn provider_detection_adds_and_removes_a_wire_without_changing_layout() {
        use graffitty_protocol::graph::builtin_ports;

        let edge = Edge {
            from: "t1".into(), from_port: "send".into(), to: "t2".into(),
            to_port: "in".into(), send: true, ..Default::default()
        };
        let resting = [Vec2::new(100., 40.), Vec2::new(300., 60.)];
        let inputs = builtin_ports("codex", false);
        for (provider, present) in [("shell", false), ("codex", true), ("shell", false)] {
            let outputs = builtin_ports(provider, true);
            assert_eq!(builtin_ports(provider, false).iter().any(|p| p.id == "in"), present);
            let (live, wires) = super::prepare_automatic_wires(
                std::slice::from_ref(&edge), &BTreeMap::new(),
                |e| (outputs.iter().any(|p| p.id == e.from_port)
                    && inputs.iter().any(|p| p.id == e.to_port)).then_some((0, 1)),
                &resting, |_| 80.,
            );
            assert_eq!(live.contains(&edge.key()), present);
            assert_eq!(wires.len(), usize::from(present));
            if present {
                assert_eq!([wires[0].source, wires[0].target], resting);
            }
        }
    }

    #[test]
    fn compact_bundle_with_authored_reroute_retains_cached_route_across_frames() {
        use super::prepare_automatic_wires;

        let rerouted = Edge {
            from: "t1".into(),
            from_port: "out0".into(),
            to: "t2".into(),
            to_port: "in".into(),
            ..Default::default()
        };
        let plain = Edge {
            from: "t1".into(),
            from_port: "out1".into(),
            to: "t2".into(),
            to_port: "in".into(),
            ..Default::default()
        };
        let off_tab = Edge {
            from: "t9".into(),
            from_port: "out0".into(),
            to: "t2".into(),
            to_port: "in".into(),
            ..Default::default()
        };
        let edges = vec![rerouted.clone(), plain.clone(), off_tab.clone()];
        let routes = BTreeMap::from([(rerouted.key(), vec!["r1".to_owned()])]);
        let resting = [
            Vec2::new(126., 10.),
            Vec2::new(126., 50.),
            Vec2::new(294., 30.),
        ];
        let endpoints = |e: &Edge| match (e.from.as_str(), e.from_port.as_str(), e.to.as_str()) {
            ("t1", "out0", "t2") => Some((0, 2)),
            ("t1", "out1", "t2") => Some((1, 2)),
            _ => None,
        };
        let resting_bottom = |_: &str| 60_f32;

        let (live, wires) = prepare_automatic_wires(&edges, &routes, endpoints, &resting, resting_bottom);
        assert!(live.contains(&rerouted.key()));
        assert!(live.contains(&plain.key()));
        assert!(!live.contains(&off_tab.key()));
        // Return-lane planning still excludes edges with authored reroutes so lane geometry is unchanged.
        assert_eq!(wires.len(), 1);
        assert_eq!(wires[0].key, plain.key());

        let rest = [resting[0], resting[2]];
        let compact_ends = [Vec2::new(126., 30.), Vec2::new(294., 30.)];
        let mut cache = BTreeMap::new();
        cache.insert(rerouted.key(), CachedRoute::new(rest, compact_ends, 60., Default::default()));
        cache.insert(plain.key(), CachedRoute::new([resting[1], resting[2]], compact_ends, 60., Default::default()));
        cache.insert("stale/out>t2/in".into(), CachedRoute::new(rest, compact_ends, 60., Default::default()));

        cache.retain(|key, _| live.contains(key));
        assert!(cache.contains_key(&rerouted.key()), "compact bundle with authored reroute must stay cached");
        assert!(cache.contains_key(&plain.key()));
        assert!(!cache.contains_key("stale/out>t2/in"), "disconnected edge must be evicted");
        assert!(cache[&rerouted.key()].matches(rest, compact_ends, 60., Default::default()));

        // Disconnecting the rerouted edge drops it from `live` and evicts its cache entry.
        let (after_live, _) = prepare_automatic_wires(&[plain], &routes, endpoints, &resting, resting_bottom);
        cache.retain(|key, _| after_live.contains(key));
        assert!(!cache.contains_key(&rerouted.key()));
    }

    #[test]
    fn low_zoom_panned_sheet_route_bounds_reuse_cached_route_without_roundtrip_drift() {
        use super::{route_sheet_bounds, socket_sheet, wire_lanes::Lanes};

        let from_rect = [0_f32, 0., 120., 60.];
        let to_rect = [300_f32, 0., 120., 60.];
        let from_sheet = socket_sheet(from_rect, true, 0, 5, 0., true);
        let to_port_sheet = socket_sheet(to_rect, false, 0, 3, 20., false);
        assert_eq!(from_sheet, Vec2::new(126., 30.));
        assert_eq!(to_port_sheet, Vec2::new(294., 10.));

        // Non-bundled wire keeps its port offset; compact bundle terminates at target midpoint.
        let (plain_ends, plain_floor) = route_sheet_bounds(from_sheet, to_port_sheet, false, Some(from_rect), Some(to_rect));
        assert_eq!(plain_ends, [Vec2::new(126., 30.), Vec2::new(294., 10.)]);
        assert_eq!(plain_floor, 60.);

        let (bundle_ends, bundle_floor) = route_sheet_bounds(from_sheet, to_port_sheet, true, Some(from_rect), Some(to_rect));
        assert_eq!(bundle_ends, [Vec2::new(126., 30.), Vec2::new(294., 30.)]);
        assert_eq!(bundle_floor, 60.);

        // Return wire computes its floor in sheet space from both panes and endpoints.
        let ret_from = socket_sheet(to_rect, true, 0, 5, 0., true);
        let ret_to = socket_sheet(from_rect, false, 0, 1, 0., true);
        let (ret_ends, ret_floor) = route_sheet_bounds(ret_from, ret_to, true, Some(to_rect), Some(from_rect));
        assert_eq!(ret_ends, [Vec2::new(426., 30.), Vec2::new(-6., 30.)]);
        assert_eq!(ret_floor, 60.);

        let cached_fwd = CachedRoute::new(bundle_ends, bundle_ends, bundle_floor, Lanes::default());
        let ret_lane = Lanes { across: 1, ..Lanes::default() };
        let cached_ret = CachedRoute::new(ret_ends, ret_ends, ret_floor, ret_lane);

        // Low-zoom panned views where `project -> workspace` f32 round-trip exceeds EPSILON (0.001).
        for (origin, scale) in [(point(-20400_f32, -10000.), 0.05_f32), (point(-51850., -25000.), 0.02)] {
            let d = Diagram {
                strokes: vec![],
                sockets: vec![],
                compact: Default::default(),
                wires: vec![],
                hops: vec![],
                handles: BTreeMap::new(),
                indicators: vec![],
                previews: vec![],
                ring: None,
                origin,
                scale: point(scale, scale),
            };
            let roundtrip_ends = bundle_ends.map(|p| Vec2::from(d.workspace(d.project(p.to_array()))));
            assert!(
                !cached_fwd.matches(bundle_ends, roundtrip_ends, bundle_floor, Lanes::default()),
                "screen round-trip at origin={origin:?} scale={scale} must exceed EPSILON"
            );

            let (direct_fwd_ends, direct_fwd_floor) =
                route_sheet_bounds(from_sheet, to_port_sheet, true, Some(from_rect), Some(to_rect));
            assert!(
                cached_fwd.matches(bundle_ends, direct_fwd_ends, direct_fwd_floor, Lanes::default()),
                "direct sheet bounds must reuse cached forward route at origin={origin:?} scale={scale}"
            );

            let (direct_ret_ends, direct_ret_floor) =
                route_sheet_bounds(ret_from, ret_to, true, Some(to_rect), Some(from_rect));
            assert!(
                cached_ret.matches(ret_ends, direct_ret_ends, direct_ret_floor, ret_lane),
                "direct sheet bounds must reuse cached return route at origin={origin:?} scale={scale}"
            );
        }

        // Mid-slide displacement preserves the target pane midpoint for compact bundles.
        let slid_to_rect = [340_f32, 25., 120., 60.];
        let drawn_to_port = socket_sheet(slid_to_rect, false, 0, 3, 20., false);
        let slid_bundle_end = bundle_ends[1] + (drawn_to_port - to_port_sheet);
        assert_eq!(slid_bundle_end, Vec2::new(334., 55.));
    }

    #[test]
    fn far_fractional_camera_shifts_keep_codex_sheet_sockets_and_zero_route_rebuilds() {
        use super::{
            MarkerPlans, geo, place_marker, port_bank_layout, prepare_automatic_wires,
            route_sheet_bounds, socket_sheet, wire_lanes::ReturnLanePlan,
        };
        use std::rc::Rc;

        // Graph_socket_rounding_test: two Codex panes, t1 compact (h=100), t2 expanded (h=200).
        let rects: [(&str, [f32; 4]); 2] = [
            ("t1", [8., 237., 200., 100.]),
            ("t2", [400., 0., 200., 200.]),
        ];
        let inputs = builtin_ports("codex", false);
        let outputs = builtin_ports("codex", true);
        let in_idx = inputs.iter().position(|p| p.id == "in").expect("codex input");
        let send_idx = outputs.iter().position(|p| p.id == "send").expect("codex send output");
        let counts = [inputs.len(), outputs.len()];
        let hit = 28_f32;
        let edges = [
            Edge {
                from: "t1".into(), from_port: "send".into(), to: "t2".into(), to_port: "in".into(),
                send: true, revision: Some(1), ..Default::default()
            },
            Edge {
                from: "t2".into(), from_port: "send".into(), to: "t1".into(), to_port: "in".into(),
                send: true, revision: Some(1), ..Default::default()
            },
        ];

        let build_sheet_sockets = || {
            let mut resting = Vec::new();
            let mut sheet = BTreeMap::<(bool, &'static str, String), Vec2>::new();
            let mut indices = BTreeMap::<(bool, &'static str, String), usize>::new();
            let mut compact_nodes = std::collections::BTreeSet::new();
            for &(node, rect) in &rects {
                let (pitches, compact, _) = port_bank_layout(rect[3], 1.0, counts, hit, false);
                if compact {
                    compact_nodes.insert(node);
                }
                for (output, ports) in [(false, &inputs), (true, &outputs)] {
                    let sheet_pitch = pitches[output as usize].unwrap_or(0.);
                    for (i, port) in ports.iter().enumerate() {
                        let idx = resting.len();
                        resting.push(Vec2::new(
                            if output { rect[0] + rect[2] + 6. } else { rect[0] - 6. },
                            rect[1] + rect[3] / 2. + geo::resting_port_offset(i, ports.len(), hit, rect[3]),
                        ));
                        let s = socket_sheet(rect, output, i, ports.len(), sheet_pitch, compact);
                        sheet.insert((output, node, port.id.clone()), s);
                        indices.insert((output, node, port.id.clone()), idx);
                    }
                }
            }
            (resting, sheet, indices, compact_nodes)
        };

        let (_, base_sockets, _, base_compact) = build_sheet_sockets();
        assert!(base_compact.contains("t1") && !base_compact.contains("t2"));
        assert!(base_sockets.contains_key(&(false, "t1", "in".into())));
        assert!(base_sockets.contains_key(&(false, "t2", "in".into())));
        assert_eq!(base_sockets[&(false, "t1", "in".into())], socket_sheet(rects[0].1, false, in_idx, inputs.len(), 0., true));
        assert_eq!(base_sockets[&(true, "t2", "send".into())], socket_sheet(rects[1].1, true, send_idx, outputs.len(), 28., false));

        let rect_of = |node: &str| rects.iter().find(|(n, _)| *n == node).map(|(_, r)| *r);
        let bottom_of = |node: &str| rect_of(node).map_or(f32::NEG_INFINITY, |r| r[1] + r[3]);
        let mut lane_plan = ReturnLanePlan::default();
        let mut route_cache = BTreeMap::<String, CachedRoute>::new();
        let mut plans = MarkerPlans::default();
        let mut route_rebuilds = 0usize;

        let sync_at_shift = |shift: Vec2,
                             lane_plan: &mut ReturnLanePlan,
                             route_cache: &mut BTreeMap<String, CachedRoute>,
                             plans: &mut MarkerPlans,
                             route_rebuilds: &mut usize|
         -> (Diagram, BTreeMap<(bool, &'static str, String), Vec2>) {
            let (resting, sockets, indices, compact) = build_sheet_sockets();
            let endpoints = |e: &Edge| {
                Some((
                    *indices.get(&(true, if e.from == "t1" { "t1" } else { "t2" }, e.from_port.clone()))?,
                    *indices.get(&(false, if e.to == "t1" { "t1" } else { "t2" }, e.to_port.clone()))?,
                ))
            };
            let (_, lane_wires) = prepare_automatic_wires(&edges, &BTreeMap::new(), endpoints, &resting, bottom_of);
            let planned = lane_plan.update(lane_wires).to_vec();
            let d = Diagram {
                strokes: vec![],
                sockets: vec![],
                compact: compact.iter().map(|&n| n.to_owned()).collect(),
                wires: vec![],
                hops: vec![],
                handles: BTreeMap::new(),
                indicators: vec![],
                previews: vec![],
                ring: None,
                origin: point(-shift.x, -shift.y),
                scale: point(1., 1.),
            };
            let mut wires = Vec::new();
            let mut sheet_routes = Vec::new();
            for (i, edge) in edges.iter().enumerate() {
                let (a, b) = endpoints(edge).unwrap();
                let from_node = if edge.from == "t1" { "t1" } else { "t2" };
                let to_node = if edge.to == "t1" { "t1" } else { "t2" };
                let (ends, floor) = route_sheet_bounds(
                    sockets[&(true, from_node, edge.from_port.clone())],
                    sockets[&(false, to_node, edge.to_port.clone())],
                    compact.contains(from_node),
                    rect_of(from_node),
                    rect_of(to_node),
                );
                let rest = [resting[a], resting[b]];
                let lane = planned[i].unwrap_or_default();
                let key = edge.key();
                let cached = match route_cache.get_mut(&key) {
                    Some(existing) if existing.matches(rest, ends, floor, lane) => existing,
                    _ => {
                        *route_rebuilds += 1;
                        route_cache.insert(key.clone(), CachedRoute::new(rest, ends, floor, lane));
                        route_cache.get_mut(&key).unwrap()
                    }
                };
                wires.push(Wire {
                    key,
                    revision: edge.revision,
                    points: cached.points.iter().map(|p| d.project(p.to_array())).collect(),
                    color: rgb(0x89ddbd),
                    source: rgb(0x89ddbd),
                    pattern: Pattern::Dashed,
                    width: 1.5,
                    unit: 1.,
                    arrow: Some(1.),
                    hops: vec![0],
                    bundle: None,
                    paint: WirePaint::Line,
                    dim_offscreen: false,
                    reveal_span: [0., 1.],
                });
                sheet_routes.push(Rc::clone(&cached.points));
            }
            plans.sync(&wires, &sheet_routes);
            (Diagram { wires, ..d }, sockets)
        };

        let (_, initial_sockets) = sync_at_shift(
            Vec2::ZERO,
            &mut lane_plan,
            &mut route_cache,
            &mut plans,
            &mut route_rebuilds,
        );
        assert_eq!(initial_sockets, base_sockets);
        assert_eq!(route_rebuilds, 2);
        assert_eq!(lane_plan.builds, 1);
        let base_mark = plans.arrival(&edges[1].key(), 1, 1.0).unwrap();
        assert_eq!(plans.plans.len(), 1);

        for shift in [
            Vec2::new(12345.678, 9876.543),
            Vec2::new(23456.789, 8765.4321),
            Vec2::new(-3333.3337, 77777.77),
            Vec2::new(0.4, 0.6),
        ] {
            let (d, sockets) = sync_at_shift(
                shift,
                &mut lane_plan,
                &mut route_cache,
                &mut plans,
                &mut route_rebuilds,
            );
            for (key, expected) in &base_sockets {
                assert_eq!(
                    sockets.get(key),
                    Some(expected),
                    "socket {key:?} drifted at shift {shift:?}"
                );
            }
            assert_eq!(plans.plans.len(), 1, "camera shift {shift:?} must not drop marker plan");
            let covered = plans.covers(&d.wires);
            assert!(covered);
            let (placed, _) = place_marker(&mut plans, covered, &d.wires, &d.wires[1], true, [d.origin.x, d.origin.y], 1.0);
            assert_eq!(placed, d.project(base_mark.to_array()));
        }
        assert_eq!(route_rebuilds, 2, "far fractional camera translations must trigger 0 route rebuilds");
        assert_eq!(lane_plan.builds, 1, "far fractional camera translations must trigger 0 lane replans");
    }

    #[test]
    fn projection_change_reuses_sheet_routes_while_layout_change_rebuilds_and_updates_screen() {
        use super::{
            MarkerPlans, place_marker, prepare_automatic_wires, route_sheet_bounds, socket_sheet,
            wire_lanes::ReturnLanePlan,
        };
        use std::rc::Rc;

        let edges = [
            Edge {
                from: "t1".into(), from_port: "send".into(), to: "t2".into(), to_port: "in".into(),
                send: true, revision: Some(1), ..Default::default()
            },
            Edge {
                from: "t2".into(), from_port: "send".into(), to: "t1".into(), to_port: "in".into(),
                send: true, revision: Some(1), ..Default::default()
            },
        ];

        let mut lane_plan = ReturnLanePlan::default();
        let mut cache = BTreeMap::<String, CachedRoute>::new();
        let mut plans = MarkerPlans::default();
        let mut rebuilds = 0usize;

        let apply = |rects: [[f32; 4]; 2],
                     origin: [f32; 2],
                     scale: f32,
                     lane_plan: &mut ReturnLanePlan,
                     cache: &mut BTreeMap<String, CachedRoute>,
                     plans: &mut MarkerPlans,
                     rebuilds: &mut usize|
         -> (Diagram, Vec<Rc<[Vec2]>>) {
            let resting = [
                socket_sheet(rects[0], true, 0, 1, 0., false),
                socket_sheet(rects[1], false, 0, 1, 0., false),
                socket_sheet(rects[1], true, 0, 1, 0., false),
                socket_sheet(rects[0], false, 0, 1, 0., false),
            ];
            let endpoints = |e: &Edge| match (e.from.as_str(), e.to.as_str()) {
                ("t1", "t2") => Some((0, 1)),
                ("t2", "t1") => Some((2, 3)),
                _ => None,
            };
            let rect_of = |node: &str| if node == "t1" { rects[0] } else { rects[1] };
            let (_, lane_wires) = prepare_automatic_wires(&edges, &BTreeMap::new(), endpoints, &resting, |n| {
                let r = rect_of(n);
                r[1] + r[3]
            });
            let planned = lane_plan.update(lane_wires).to_vec();
            let d = Diagram {
                strokes: vec![],
                sockets: vec![],
                compact: Default::default(),
                wires: vec![],
                hops: vec![],
                handles: BTreeMap::new(),
                indicators: vec![],
                previews: vec![],
                ring: None,
                origin: point(origin[0], origin[1]),
                scale: point(scale, scale),
            };
            let mut wires = Vec::new();
            let mut sheet_routes = Vec::new();
            for (i, edge) in edges.iter().enumerate() {
                let (a, b) = endpoints(edge).unwrap();
                let (ends, floor) = route_sheet_bounds(
                    resting[a],
                    resting[b],
                    false,
                    Some(rect_of(&edge.from)),
                    Some(rect_of(&edge.to)),
                );
                let rest = [resting[a], resting[b]];
                let lane = planned[i].unwrap_or_default();
                let key = edge.key();
                let cached = match cache.get_mut(&key) {
                    Some(existing) if existing.matches(rest, ends, floor, lane) => existing,
                    _ => {
                        *rebuilds += 1;
                        cache.insert(key.clone(), CachedRoute::new(rest, ends, floor, lane));
                        cache.get_mut(&key).unwrap()
                    }
                };
                wires.push(Wire {
                    key,
                    revision: edge.revision,
                    points: cached.points.iter().map(|p| d.project(p.to_array())).collect(),
                    color: rgb(0x89ddbd),
                    source: rgb(0x89ddbd),
                    pattern: Pattern::Dashed,
                    width: 1.5,
                    unit: scale.max(1.),
                    arrow: Some(scale),
                    hops: vec![0],
                    bundle: None,
                    paint: WirePaint::Line,
                    dim_offscreen: false,
                    reveal_span: [0., 1.],
                });
                sheet_routes.push(Rc::clone(&cached.points));
            }
            plans.sync(&wires, &sheet_routes);
            (Diagram { wires, ..d }, sheet_routes)
        };

        let layout_a = [[0_f32, 40., 200., 160.], [400., 40., 200., 160.]];
        let layout_b = [[30_f32, 70., 200., 160.], [460., 95., 200., 160.]];

        // 1. Baseline layout + projection.
        let (d0, routes0) = apply(layout_a, [0., 0.], 1.0, &mut lane_plan, &mut cache, &mut plans, &mut rebuilds);
        let covered = plans.covers(&d0.wires);
        let mark0 = place_marker(&mut plans, covered, &d0.wires, &d0.wires[1], true, [0., 0.], 1.0).0;
        assert_eq!(rebuilds, 2);
        assert_eq!(lane_plan.builds, 1);
        assert_eq!(plans.plans.len(), 1);

        // 2. Same layout + changed projection (pan & zoom): sheet routes/lanes/plans are reused, screen coords update.
        let (d1, routes1) = apply(layout_a, [120., -45.], 1.5, &mut lane_plan, &mut cache, &mut plans, &mut rebuilds);
        assert_eq!(rebuilds, 2, "projection change alone must reuse cached routes");
        assert_eq!(lane_plan.builds, 1, "projection change alone must reuse return-lane plan");
        assert_eq!(plans.plans.len(), 1, "projection change alone must keep cached marker plan");
        assert!(Rc::ptr_eq(&routes0[0], &routes1[0]) && Rc::ptr_eq(&routes0[1], &routes1[1]));
        assert_ne!(d1.wires[0].points[0], d0.wires[0].points[0], "screen coordinates must update for new projection");
        assert_eq!(d1.wires[0].points[0], d1.project(routes1[0][0].to_array()));
        let covered = plans.covers(&d1.wires);
        let mark1 = place_marker(&mut plans, covered, &d1.wires, &d1.wires[1], true, [120., -45.], 1.5).0;
        assert_ne!(mark1, mark0);

        // 3. Same projection + changed layout: routes, lanes and marker plans all invalidate and rebuild.
        let (d2, routes2) = apply(layout_b, [120., -45.], 1.5, &mut lane_plan, &mut cache, &mut plans, &mut rebuilds);
        assert_eq!(rebuilds, 4, "layout move must rebuild both affected routes");
        assert_eq!(lane_plan.builds, 2, "layout move must replan return lanes");
        assert!(plans.plans.is_empty(), "layout move must drop stale marker plans");
        assert!(!Rc::ptr_eq(&routes1[0], &routes2[0]) && !Rc::ptr_eq(&routes1[1], &routes2[1]));
        assert_ne!(d2.wires[0].points.last(), d1.wires[0].points.last());
        let covered = plans.covers(&d2.wires);
        let mark2 = place_marker(&mut plans, covered, &d2.wires, &d2.wires[1], true, [120., -45.], 1.5).0;
        assert_eq!(plans.plans.len(), 1);
        assert_ne!(mark2, mark1);
    }

    #[test]
    fn combined_remote_topology_and_shared_move_recomputes_each_wire_once_per_frame() {
        use super::{
            MarkerPlans, prepare_automatic_wires, route_sheet_bounds, socket_sheet,
            wire_lanes::ReturnLanePlan,
        };
        use std::rc::Rc;

        let edge = Edge {
            from: "t2".into(), from_port: "send".into(), to: "t1".into(), to_port: "in".into(),
            send: true, revision: Some(1), ..Default::default()
        };
        let mut lane_plan = ReturnLanePlan::default();
        let mut cache = BTreeMap::<String, CachedRoute>::new();
        let mut plans = MarkerPlans::default();
        let mut rebuilds = 0usize;

        // One GPUI render frame combines resting topology (`base`) with that frame's shared-move pose (`shown`).
        let frame = |base: [[f32; 4]; 2],
                     shown: [[f32; 4]; 2],
                     lane_plan: &mut ReturnLanePlan,
                     cache: &mut BTreeMap<String, CachedRoute>,
                     plans: &mut MarkerPlans,
                     rebuilds: &mut usize|
         -> (Vec<super::Pos>, usize) {
            let before = *rebuilds;
            let resting = [
                socket_sheet(base[1], true, 0, 1, 0., false),
                socket_sheet(base[0], false, 0, 1, 0., false),
            ];
            let shown_ends = [
                socket_sheet(shown[1], true, 0, 1, 0., false),
                socket_sheet(shown[0], false, 0, 1, 0., false),
            ];
            let endpoints = |_: &Edge| Some((0, 1));
            let (_, lane_wires) = prepare_automatic_wires(
                std::slice::from_ref(&edge),
                &BTreeMap::new(),
                endpoints,
                &resting,
                |n| if n == "t1" { base[0][1] + base[0][3] } else { base[1][1] + base[1][3] },
            );
            let planned = lane_plan.update(lane_wires).to_vec();
            let (ends, floor) = route_sheet_bounds(shown_ends[0], shown_ends[1], false, Some(shown[1]), Some(shown[0]));
            let lane = planned[0].unwrap_or_default();
            let key = edge.key();
            let cached = match cache.get_mut(&key) {
                Some(existing) if existing.matches(resting, ends, floor, lane) => existing,
                _ => {
                    *rebuilds += 1;
                    cache.insert(key.clone(), CachedRoute::new(resting, ends, floor, lane));
                    cache.get_mut(&key).unwrap()
                }
            };
            let points: Vec<_> = cached.points.iter().map(|p| point(p.x, p.y)).collect();
            let wire = Wire {
                key,
                revision: edge.revision,
                points: points.clone(),
                color: rgb(0x89ddbd),
                source: rgb(0x89ddbd),
                pattern: Pattern::Dashed,
                width: 1.5,
                unit: 1.,
                arrow: Some(1.),
                hops: vec![0],
                bundle: None,
                paint: WirePaint::Line,
                dim_offscreen: false,
                reveal_span: [0., 1.],
            };
            plans.sync(std::slice::from_ref(&wire), &[Rc::clone(&cached.points)]);
            (points, *rebuilds - before)
        };

        let old = [[0_f32, 40., 200., 160.], [400., 40., 200., 160.]];
        let moved = [[0_f32, 40., 200., 160.], [520., 100., 200., 160.]];
        let mid_ease = [[0_f32, 40., 200., 160.], [505., 92.5, 200., 160.]];
        let followup = [[0_f32, 40., 200., 160.], [580., 140., 200., 160.]];

        // Initial frame builds once.
        let (pts0, count0) = frame(old, old, &mut lane_plan, &mut cache, &mut plans, &mut rebuilds);
        assert_eq!((count0, lane_plan.builds), (1, 1));
        assert!(plans.arrival(&edge.key(), 1, 1.0).is_some());

        // Remote topology moves t2 while shared move begins at old pose (weight 1.0): 1 rebuild, not 2.
        let (pts1, count1) = frame(moved, old, &mut lane_plan, &mut cache, &mut plans, &mut rebuilds);
        assert_eq!(count1, 1, "combined topology + remote shared-move start must rebuild once");
        assert_eq!(lane_plan.builds, 2);
        assert_eq!(pts1[0], pts0[0], "first frame of shared move keeps the outgoing socket at its old pose");

        // Unchanged frame with same topology and pose triggers 0 rebuilds.
        let (_, count_idle) = frame(moved, old, &mut lane_plan, &mut cache, &mut plans, &mut rebuilds);
        assert_eq!(count_idle, 0);
        assert_eq!(lane_plan.builds, 2);

        // Next ease step updates the wire once without replanning resting lanes.
        let (pts2, count2) = frame(moved, mid_ease, &mut lane_plan, &mut cache, &mut plans, &mut rebuilds);
        assert_eq!(count2, 1);
        assert_eq!(lane_plan.builds, 2, "easing shown pose keeps resting lane plan");
        assert_ne!(pts2[0], pts1[0]);

        // Follow-up layout change is reflected on the next frame with one rebuild and one lane replan.
        let (pts3, count3) = frame(followup, followup, &mut lane_plan, &mut cache, &mut plans, &mut rebuilds);
        assert_eq!(count3, 1);
        assert_eq!(lane_plan.builds, 3);
        assert_eq!(pts3[0], point(followup[1][0] + followup[1][2] + 6., followup[1][1] + followup[1][3] / 2.));
    }

    /// On GPUI's production `FitMotion` + `CachedRoute` + `ReturnLanePlan` +
    /// `MarkerPlans` path: mid-zoom dock inset projection updates reuse cached
    /// routes (0 rebuilds), simultaneous zoom + server layout arrival rebuilds
    /// each wire once (not twice), and the landing frame has zero stale `old_area` coordinate residue.
    #[test]
    fn fit_zoom_step_with_dock_or_layout_update_syncs_routes_once_and_lands_cleanly() {
        use super::{
            MarkerPlans, place_marker, prepare_automatic_wires, route_sheet_bounds, socket_sheet,
            wire_lanes::ReturnLanePlan,
        };
        use crate::framing::FitMotion;
        use std::{rc::Rc, time::Duration};

        const FRAME: [f32; 4] = [0., 32., 1280., 648.];
        let old_area = [0., 32., 800., 600.];
        let new_area = [220., 32., 1060., 648.];
        let centre = [FRAME[0] + FRAME[2] * 0.5, FRAME[1] + FRAME[3] * 0.5];
        let start = (0.45_f32, 120., 80.);
        let target_shown = (1.0_f32, 220., 32.);
        let target_dock_shifted = (1.0_f32, 110., 32.);

        let edges = [
            Edge {
                from: "t1".into(), from_port: "send".into(), to: "t2".into(), to_port: "in".into(),
                send: true, revision: Some(1), ..Default::default()
            },
            Edge {
                from: "t2".into(), from_port: "send".into(), to: "t1".into(), to_port: "in".into(),
                send: true, revision: Some(1), ..Default::default()
            },
        ];

        let mut lane_plan = ReturnLanePlan::default();
        let mut cache = BTreeMap::<String, CachedRoute>::new();
        let mut plans = MarkerPlans::default();
        let mut rebuilds = 0usize;

        let sync_frame = |rects: [[f32; 4]; 2],
                          area: [f32; 4],
                          (scale, x, y): (f32, f32, f32),
                          lane_plan: &mut ReturnLanePlan,
                          cache: &mut BTreeMap<String, CachedRoute>,
                          plans: &mut MarkerPlans,
                          rebuilds: &mut usize|
         -> (Diagram, usize) {
            let before = *rebuilds;
            let origin = [area[0] - x / scale, area[1] - y / scale];
            let resting = [
                socket_sheet(rects[0], true, 0, 1, 0., false),
                socket_sheet(rects[1], false, 0, 1, 0., false),
                socket_sheet(rects[1], true, 0, 1, 0., false),
                socket_sheet(rects[0], false, 0, 1, 0., false),
            ];
            let endpoints = |e: &Edge| match (e.from.as_str(), e.to.as_str()) {
                ("t1", "t2") => Some((0, 1)),
                ("t2", "t1") => Some((2, 3)),
                _ => None,
            };
            let rect_of = |node: &str| if node == "t1" { rects[0] } else { rects[1] };
            let (_, lane_wires) = prepare_automatic_wires(&edges, &BTreeMap::new(), endpoints, &resting, |n| {
                let r = rect_of(n);
                r[1] + r[3]
            });
            let planned = lane_plan.update(lane_wires).to_vec();
            let d = Diagram {
                strokes: vec![],
                sockets: vec![],
                compact: Default::default(),
                wires: vec![],
                hops: vec![],
                handles: BTreeMap::new(),
                indicators: vec![],
                previews: vec![],
                ring: None,
                origin: point(origin[0], origin[1]),
                scale: point(scale, scale),
            };
            let mut wires = Vec::new();
            let mut sheet_routes = Vec::new();
            for (i, edge) in edges.iter().enumerate() {
                let (a, b) = endpoints(edge).unwrap();
                let (ends, floor) = route_sheet_bounds(
                    resting[a],
                    resting[b],
                    false,
                    Some(rect_of(&edge.from)),
                    Some(rect_of(&edge.to)),
                );
                let rest = [resting[a], resting[b]];
                let lane = planned[i].unwrap_or_default();
                let key = edge.key();
                let cached = match cache.get_mut(&key) {
                    Some(existing) if existing.matches(rest, ends, floor, lane) => existing,
                    _ => {
                        *rebuilds += 1;
                        cache.insert(key.clone(), CachedRoute::new(rest, ends, floor, lane));
                        cache.get_mut(&key).unwrap()
                    }
                };
                wires.push(Wire {
                    key,
                    revision: edge.revision,
                    points: cached.points.iter().map(|p| d.project(p.to_array())).collect(),
                    color: rgb(0x89ddbd),
                    source: rgb(0x89ddbd),
                    pattern: Pattern::Dashed,
                    width: 1.5,
                    unit: scale.max(1.),
                    arrow: Some(scale),
                    hops: vec![0],
                    bundle: None,
                    paint: WirePaint::Line,
                    dim_offscreen: false,
                    reveal_span: [0., 1.],
                });
                sheet_routes.push(Rc::clone(&cached.points));
            }
            plans.sync(&wires, &sheet_routes);
            (Diagram { wires, ..d }, *rebuilds - before)
        };

        let layout_a = [[240_f32, 80., 200., 160.], [640., 80., 200., 160.]];
        let layout_b = [[260_f32, 96., 220., 160.], [700., 112., 220., 160.]];

        let mut motion = FitMotion::held(start, old_area);
        motion.release(new_area, |_| None);
        let began = motion.began();

        // Release frame (weight == 0): initial build once per wire.
        let proj0 = motion.project(target_shown, centre);
        let (d0, built0) = sync_frame(layout_a, new_area, proj0, &mut lane_plan, &mut cache, &mut plans, &mut rebuilds);
        assert_eq!((built0, lane_plan.builds), (2, 1));
        let covered0 = plans.covers(&d0.wires);
        let _ = place_marker(&mut plans, covered0, &d0.wires, &d0.wires[1], true, [d0.origin.x, d0.origin.y], proj0.0);
        assert_eq!(plans.plans.len(), 1);

        // Mid-zoom frame A: zoom step + dock inset target shift on same layout -> 0 route rebuilds.
        for step in 1..=4u64 {
            motion.tick(began + Duration::from_millis(step * 16));
        }
        assert!(motion.weight() > 0. && motion.weight() < 1. && !motion.finished());
        let proj_dock = motion.project(target_dock_shifted, centre);
        let (d_dock, built_dock) =
            sync_frame(layout_a, new_area, proj_dock, &mut lane_plan, &mut cache, &mut plans, &mut rebuilds);
        assert_eq!(built_dock, 0, "zoom step + dock inset update without layout change must reuse routes");
        assert_eq!(lane_plan.builds, 1);
        assert_eq!(plans.plans.len(), 1);
        assert_ne!(d_dock.wires[0].points[0], d0.wires[0].points[0]);

        // Mid-zoom frame B: zoom step + server layout arrival in the same frame -> 1 rebuild per wire.
        for step in 5..=8u64 {
            motion.tick(began + Duration::from_millis(step * 16));
        }
        assert!(motion.weight() > 0. && motion.weight() < 1. && !motion.finished());
        let proj_layout = motion.project(target_dock_shifted, centre);
        let (d_layout, built_layout) =
            sync_frame(layout_b, new_area, proj_layout, &mut lane_plan, &mut cache, &mut plans, &mut rebuilds);
        assert_eq!(built_layout, 2, "zoom step + server layout arrival must rebuild each wire once");
        assert_eq!(lane_plan.builds, 2);
        assert!(plans.plans.is_empty(), "server layout change must clear stale marker plan");
        assert_ne!(d_layout.wires[0].points[0], d_dock.wires[0].points[0]);

        // Next zoom-only step on layout_b -> 0 rebuilds.
        for step in 9..=12u64 {
            motion.tick(began + Duration::from_millis(step * 16));
        }
        let proj_mid = motion.project(target_dock_shifted, centre);
        let (_, built_mid) =
            sync_frame(layout_b, new_area, proj_mid, &mut lane_plan, &mut cache, &mut plans, &mut rebuilds);
        assert_eq!(built_mid, 0, "subsequent zoom-only frame must reuse cached routes");
        assert_eq!(lane_plan.builds, 2);

        // Landing frame: projection snaps to target, 0 extra rebuilds,
        // and projected sockets match resting Main View on new_area within < 0.01 px.
        for step in 13..=25u64 {
            motion.tick(began + Duration::from_millis(step * 16));
        }
        assert!(motion.finished());
        assert_eq!(motion.weight(), 1.0);
        let landed_proj = motion.project(target_dock_shifted, centre);
        assert_eq!(landed_proj, target_dock_shifted);

        let (d_landed, built_landed) =
            sync_frame(layout_b, new_area, landed_proj, &mut lane_plan, &mut cache, &mut plans, &mut rebuilds);
        assert_eq!(built_landed, 0, "landing frame reuses layout_b routes without extra rebuild");
        let expected_origin = [new_area[0] - target_dock_shifted.1, new_area[1] - target_dock_shifted.2];
        let expected_start = socket_sheet(layout_b[0], true, 0, 1, 0., false);
        let expected_screen = point(expected_start.x - expected_origin[0], expected_start.y - expected_origin[1]);
        let landed_screen = d_landed.wires[0].points[0];
        assert!(
            (landed_screen.x - expected_screen.x).abs() < 0.01 && (landed_screen.y - expected_screen.y).abs() < 0.01,
            "landing socket {landed_screen:?} drifted from resting Main View {expected_screen:?}",
        );
        // Control: projecting with stale old_area would shift the socket far from resting Main View.
        let stale_origin = [old_area[0] - target_dock_shifted.1, old_area[1] - target_dock_shifted.2];
        let stale_x = expected_start.x - stale_origin[0];
        assert!((stale_x - expected_screen.x).abs() > 10.0);
    }
}

#[cfg(test)]
#[path = "marker_bench.rs"]
mod marker_bench;

#[cfg(test)]
#[path = "marker_stability_tests.rs"]
mod marker_stability_tests;

#[cfg(test)]
#[path = "ribbon_mesh_parity_tests.rs"]
mod ribbon_mesh_parity_tests;

#[path = "ribbon_layer.rs"]
mod ribbon_layer;

#[cfg(test)]
mod tile_slide_tests {
    use super::{TileSlide, Vec2, shown_mark, shown_route};

    /// Main View laid out for the docks hidden, shown in the area the docks
    /// still leave (a Cmd+B slide's first frames), 40 pt shorter: two
    /// side-by-side tiles.
    fn slide() -> TileSlide {
        TileSlide::new([8., 50., 1264., 738.], [316., 70., 908., 698.], [[12., 54., 626., 730.], [646., 54., 622., 730.]])
    }

    /// From t1's output a row below its middle, past the gap, into t2's
    /// input a row above: bends inside both tiles.
    fn route() -> Vec<Vec2> {
        [[644., 431.], [660., 431.], [700., 300.], [640., 407.]].map(Vec2::from).to_vec()
    }

    /// Where those sockets are drawn on the slid tiles: their 12 pt row
    /// offsets stay in points, which the tile map alone would scale.
    fn sockets(slide: &TileSlide) -> [Vec2; 2] {
        let (from, to) = (slide.tile([12., 54., 626., 730.]), slide.tile([646., 54., 622., 730.]));
        [Vec2::new(from[0] + from[2] + 6., from[1] + from[3] / 2. + 12.), Vec2::new(to[0] - 6., to[1] + to[3] / 2. - 12.)]
    }

    fn near(a: Vec2, b: Vec2) -> bool {
        a.distance(b) < 1e-3
    }

    /// dg2: mid-slide the wires left their sockets by up to 2.85 pt.
    #[test]
    fn a_drawn_wire_ends_on_its_drawn_sockets() {
        let (slide, route) = (slide(), route());
        let ends = sockets(&slide);
        assert!((slide.point(route[0].to_array())[1] - ends[0].y).abs() > 0.5, "the tile map alone misses the socket");
        let shown = shown_route(&slide, &route, ends);
        assert_eq!(shown.len(), route.len(), "the same bends: nothing reroutes");
        assert!(near(shown[0], ends[0]) && near(shown[3], ends[1]), "{shown:?} ends on {ends:?}");
        let rest = shown_route(&TileSlide::none(), &route, [route[0], route[3]]);
        assert_eq!(&rest[..], &route[..], "at rest: as laid out");
    }

    #[test]
    fn an_end_on_a_floating_pane_moves_with_it() {
        let (slide, route) = (slide(), route());
        let shift = Vec2::from_slice(&slide.floating([0.; 4])[..2]);
        let ends = [sockets(&slide)[0], route[3] + shift];
        let shown = shown_route(&slide, &route, ends);
        assert!(near(shown[3], route[3] + shift), "the floating pane's end moves with it");
    }

    /// A reroute dragged mid-slide routes from its laid-out point
    /// (`laid_point`), so its drawn wire passes the handle under the pointer;
    /// routed from the pointer's point, the slide maps it a second time.
    #[test]
    fn a_dragged_handle_stays_on_its_drawn_wire() {
        let slide = slide();
        let ends = sockets(&slide);
        let drawn = Vec2::new(900., 300.);
        let through = |handle: Vec2| vec![Vec2::new(644., 431.), handle, Vec2::new(640., 407.)];
        let laid = Vec2::from(slide.laid_point(drawn.to_array()));
        let shown = shown_route(&slide, &through(laid), ends);
        assert!(shown[1].distance(drawn) < 1., "{} misses the handle at {drawn}", shown[1]);
        let twice = shown_route(&slide, &through(drawn), ends);
        assert!(twice[1].distance(drawn) > 20., "mapped twice: {}", twice[1]);
    }

    #[test]
    fn a_mark_follows_its_drawn_route() {
        let (slide, route) = (slide(), route());
        let ends = sockets(&slide);
        let shown = shown_route(&slide, &route, ends);
        for (p, q) in route.iter().zip(shown.iter()) {
            let mark = shown_mark(&slide, &route, ends, *p);
            assert!(mark.distance(*q) < 0.01, "a mark at {p} shows at {mark}, the route at {q}");
        }
    }

    #[test]
    fn held_pane_wire_end_tracks_pointer_while_tiles_slide_and_marker_plans_stay_cached() {
        use super::{CachedRoute, MarkerPlans, Pattern, Wire, WirePaint, geo, point, rgb};
        use std::rc::Rc;

        let laid_ends = [Vec2::new(644., 431.), Vec2::new(640., 407.)];
        let cached = CachedRoute::new(laid_ends, laid_ends, 784., Default::default());
        let sheet: Rc<[Vec2]> = Rc::clone(&cached.points);
        let wire = Wire {
            key: "t1/out>t2/in".into(),
            revision: Some(1),
            points: sheet.iter().map(|p| point(p.x, p.y)).collect(),
            color: rgb(0x89ddbd),
            source: rgb(0x89ddbd),
            pattern: Pattern::Solid,
            width: 1.5,
            unit: 1.,
            arrow: Some(1.),
            hops: vec![0],
            bundle: None,
            paint: WirePaint::Line,
            dim_offscreen: false,
            reveal_span: [0., 1.],
        };
        let mut plans = MarkerPlans::default();
        plans.sync(std::slice::from_ref(&wire), std::slice::from_ref(&sheet));
        let mark = plans.arrival("t1/out>t2/in", 1, 1.0).unwrap();
        assert_eq!(plans.plans.len(), 1);

        // t2 is held by a header drag under the pointer while t1 slides with the docks.
        let held_end = laid_ends[1] + Vec2::new(12., -12.);
        for remaining in [1.; 5].into_iter().chain([0.8, 0.5, 0.2, 0.]) {
            let slide = TileSlide::new(
                [8., 50., 1264., 738.],
                [8. + 308. * remaining, 50. + 20. * remaining, 1264. - 356. * remaining, 738. - 40. * remaining],
                [[12., 54., 626., 730.], [646., 54., 622., 730.]],
            );
            let ends = [sockets(&slide)[0], held_end];
            plans.sync(std::slice::from_ref(&wire), std::slice::from_ref(&sheet));
            assert_eq!(plans.plans.len(), 1, "sliding with a held pane must keep the marker plan");
            let shown = shown_route(&slide, &sheet, ends);
            assert_eq!(shown.len(), sheet.len(), "no reroute while sliding");
            assert!(near(shown[0], ends[0]) && near(*shown.last().unwrap(), held_end));
            let slid_mark = shown_mark(&slide, &sheet, ends, mark);
            let dist = shown
                .windows(2)
                .map(|s| geo::distance_to_segment(slid_mark, s[0], s[1]))
                .fold(f32::INFINITY, f32::min);
            assert!(dist <= 1.0, "received marker drifted off slid wire: {dist}");
        }
    }

    #[test]
    fn floating_panes_without_tile_slide_keep_cached_routes_and_marker_plans_across_camera_shift() {
        use super::{CachedRoute, Diagram, MarkerPlans, Pattern, Wire, WirePaint, place_marker, point, rgb};
        use std::collections::BTreeMap;
        use std::rc::Rc;

        let forward_ends = [Vec2::new(406., 200.), Vec2::new(594., 200.)];
        let return_ends = [Vec2::new(906., 200.), Vec2::new(94., 200.)];
        let forward = CachedRoute::new(forward_ends, forward_ends, 360., Default::default());
        let returned = CachedRoute::new(return_ends, return_ends, 360., Default::default());
        let make_diagram = |origin: [f32; 2]| Diagram {
            strokes: vec![],
            sockets: vec![],
            compact: Default::default(),
            wires: vec![],
            hops: vec![],
            handles: BTreeMap::new(),
            indicators: vec![],
            previews: vec![],
            ring: None,
            origin: point(origin[0], origin[1]),
            scale: point(1., 1.),
        };
        let make_wire = |key: &str, pts: &[Vec2], d: &Diagram| Wire {
            key: key.into(),
            revision: Some(1),
            points: pts.iter().map(|p| d.project(p.to_array())).collect(),
            color: rgb(0x89ddbd),
            source: rgb(0x89ddbd),
            pattern: Pattern::Solid,
            width: 1.5,
            unit: 1.,
            arrow: Some(1.),
            hops: vec![0],
            bundle: None,
            paint: WirePaint::Line,
            dim_offscreen: false,
            reveal_span: [0., 1.],
        };
        let sheet_routes = [Rc::clone(&forward.points), Rc::clone(&returned.points)];
        let mut plans = MarkerPlans::default();
        let initial_diagram = make_diagram([0., 0.]);
        let initial = [
            make_wire("t1/out>t2/in", &forward.points, &initial_diagram),
            make_wire("t2/out>t1/in", &returned.points, &initial_diagram),
        ];
        plans.sync(&initial, &sheet_routes);
        let base_mark = plans.arrival("t2/out>t1/in", 1, 1.0).unwrap();
        assert_eq!(plans.plans.len(), 1);

        // Tiling OFF uses TileSlide::none() while dock slide shifts camera origin.
        for (step, origin) in [[0., 0.], [-75., -5.], [-150., -10.], [-308., -20.]].into_iter().enumerate() {
            let d = make_diagram(origin);
            let roundtrip = |ends: [Vec2; 2]| {
                let projected = ends.map(|p| d.project(p.to_array()));
                let sheet_ends = projected.map(|p| Vec2::from(d.workspace(p)));
                let bottom = d.project([0., 360.]).y.max(projected[0].y).max(projected[1].y);
                let floor = d.workspace(point(0., bottom))[1];
                (sheet_ends, floor)
            };
            let (fwd_ends, fwd_floor) = roundtrip(forward_ends);
            let (ret_ends, ret_floor) = roundtrip(return_ends);
            assert!(forward.matches(forward_ends, fwd_ends, fwd_floor, Default::default()));
            assert!(returned.matches(return_ends, ret_ends, ret_floor, Default::default()));

            let shown_forward = shown_route(&TileSlide::none(), &forward.points, fwd_ends);
            let shown_return = shown_route(&TileSlide::none(), &returned.points, ret_ends);
            assert_eq!(&shown_forward[..], &forward.points[..]);
            assert_eq!(&shown_return[..], &returned.points[..]);

            let wires = [
                make_wire("t1/out>t2/in", &shown_forward, &d),
                make_wire("t2/out>t1/in", &shown_return, &d),
            ];
            let step_routes = if step % 2 == 0 {
                [Rc::clone(&sheet_routes[0]), Rc::clone(&sheet_routes[1])]
            } else {
                // Distinct Rc allocations exercise `same_route` rather than `Rc::ptr_eq`.
                assert!(!Rc::ptr_eq(&sheet_routes[0], &shown_forward));
                assert!(!Rc::ptr_eq(&sheet_routes[1], &shown_return));
                [Rc::clone(&shown_forward), Rc::clone(&shown_return)]
            };
            plans.sync(&wires, &step_routes);
            assert_eq!(plans.plans.len(), 1, "camera shift must not re-solve marker plans");
            let shifted_mark = plans.arrival("t2/out>t1/in", 1, 1.0).unwrap();
            assert_eq!(shifted_mark, base_mark, "camera shift must keep identical sheet-space marker coordinates");
            assert_eq!(plans.plans.len(), 1, "marker evaluation must keep one cached plan");
            let covered = plans.covers(&wires);
            assert!(covered);
            let (placed, _) = place_marker(&mut plans, covered, &wires, &wires[1], true, origin, 1.0);
            assert_eq!(placed, d.project(base_mark.to_array()));

            for (wire, ends) in wires.iter().zip([forward_ends, return_ends]) {
                let expected_start = d.project(ends[0].to_array());
                let expected_end = d.project(ends[1].to_array());
                assert!((wire.points[0].x - expected_start.x).hypot(wire.points[0].y - expected_start.y) < 0.01);
                let last = *wire.points.last().unwrap();
                assert!((last.x - expected_end.x).hypot(last.y - expected_end.y) < 0.01);
            }
        }
    }

    #[test]
    fn tile_slide_keeps_cached_routes_across_weights_and_maps_mid_slide_additions() {
        use super::{
            CachedRoute, Edge, prepare_automatic_wires, route_sheet_bounds, socket_sheet,
            wire_lanes::ReturnLanePlan,
        };
        use std::collections::BTreeMap;
        use std::rc::Rc;

        const TARGET: [f32; 4] = [8., 50., 1264., 738.];
        const SHOWN: [f32; 4] = [316., 50., 908., 738.];
        const TILED: [[f32; 4]; 2] = [[12., 54., 626., 730.], [646., 54., 622., 730.]];

        let forward = Edge {
            from: "t1".into(),
            from_port: "send".into(),
            to: "t2".into(),
            to_port: "in".into(),
            send: true,
            revision: Some(1),
            ..Default::default()
        };
        let reverse = Edge {
            from: "t2".into(),
            from_port: "send".into(),
            to: "t1".into(),
            to_port: "in".into(),
            send: true,
            revision: Some(2),
            ..Default::default()
        };

        // Laid-out sockets: 0=t1/out, 1=t2/in, 2=t2/out, 3=t1/in.
        let laid_sockets = [
            socket_sheet(TILED[0], true, 0, 1, 0., false),
            socket_sheet(TILED[1], false, 0, 1, 0., false),
            socket_sheet(TILED[1], true, 0, 1, 0., false),
            socket_sheet(TILED[0], false, 0, 1, 0., false),
        ];
        let endpoints = |e: &Edge| match (e.from.as_str(), e.to.as_str()) {
            ("t1", "t2") => Some((0, 1)),
            ("t2", "t1") => Some((2, 3)),
            _ => None,
        };
        let rect_of = |node: &str| match node {
            "t1" => Some(TILED[0]),
            "t2" => Some(TILED[1]),
            _ => None,
        };
        let bottom_of = |node: &str| rect_of(node).map_or(f32::NEG_INFINITY, |r| r[1] + r[3]);

        let mut lane_plan = ReturnLanePlan::default();
        let mut cache = BTreeMap::<String, CachedRoute>::new();
        let mut rebuilds = 0usize;

        let sync_edges = |edges: &[Edge],
                          slide: &TileSlide,
                          lane_plan: &mut ReturnLanePlan,
                          cache: &mut BTreeMap<String, CachedRoute>,
                          rebuilds: &mut usize|
         -> Vec<(String, Rc<[Vec2]>, Rc<[Vec2]>, [Vec2; 2])> {
            let (live, lane_wires) =
                prepare_automatic_wires(edges, &BTreeMap::new(), endpoints, &laid_sockets, bottom_of);
            let keys: Vec<String> = lane_wires.iter().map(|w| w.key.clone()).collect();
            let planned = lane_plan.update(lane_wires).to_vec();
            let lanes: BTreeMap<String, super::wire_lanes::Lanes> = keys
                .into_iter()
                .zip(planned.iter().map(|l| l.unwrap_or_default()))
                .collect();
            cache.retain(|k, _| live.contains(k));

            let shown_t1 = slide.tile(TILED[0]);
            let shown_t2 = slide.tile(TILED[1]);
            let drawn_sockets = [
                socket_sheet(shown_t1, true, 0, 1, 0., false),
                socket_sheet(shown_t2, false, 0, 1, 0., false),
                socket_sheet(shown_t2, true, 0, 1, 0., false),
                socket_sheet(shown_t1, false, 0, 1, 0., false),
            ];

            edges
                .iter()
                .map(|e| {
                    let (a, b) = endpoints(e).unwrap();
                    let key = e.key();
                    let rest = [laid_sockets[a], laid_sockets[b]];
                    let (route_ends, floor) =
                        route_sheet_bounds(laid_sockets[a], laid_sockets[b], false, rect_of(&e.from), rect_of(&e.to));
                    let lane = lanes.get(&key).copied().unwrap_or_default();
                    let cached = match cache.get_mut(&key) {
                        Some(existing) if existing.matches(rest, route_ends, floor, lane) => existing,
                        _ => {
                            *rebuilds += 1;
                            cache.insert(key.clone(), CachedRoute::new(rest, route_ends, floor, lane));
                            cache.get_mut(&key).unwrap()
                        }
                    };
                    let drawn_ends = [drawn_sockets[a], drawn_sockets[b]];
                    let shown = shown_route(slide, &cached.points, drawn_ends);
                    (key, Rc::clone(&cached.points), shown, drawn_ends)
                })
                .collect()
        };

        // Initial resting build caches t1 -> t2 once.
        let rest_slide = TileSlide::new(TARGET, TARGET, TILED);
        assert!(rest_slide.is_identity());
        let initial = sync_edges(
            std::slice::from_ref(&forward),
            &rest_slide,
            &mut lane_plan,
            &mut cache,
            &mut rebuilds,
        );
        assert_eq!(rebuilds, 1);
        let initial_pts = Rc::clone(&initial[0].1);
        assert_eq!(&initial[0].2[..], &initial_pts[..]);

        // Across the dock slide, the cached route never rebuilds and stays pinned to the slid tiles.
        let mut active_edges = vec![forward.clone()];
        let mut reverse_pts: Option<Rc<[Vec2]>> = None;
        for weight in [0.0_f32, 0.25, 0.5, 0.75] {
            let current = [0, 1, 2, 3].map(|i| SHOWN[i] + (TARGET[i] - SHOWN[i]) * weight);
            let slide = TileSlide::new(TARGET, current, TILED);
            assert!(!slide.is_identity());

            if weight == 0.5 {
                // Mid-slide graph change adds a reverse return wire without invalidating the existing edge.
                active_edges.push(reverse.clone());
            }

            let synced = sync_edges(&active_edges, &slide, &mut lane_plan, &mut cache, &mut rebuilds);
            let expected_rebuilds = if weight < 0.5 { 1 } else { 2 };
            assert_eq!(rebuilds, expected_rebuilds, "weight={weight}: unexpected reroute");
            assert!(Rc::ptr_eq(&synced[0].1, &initial_pts), "weight={weight}: existing route was rebuilt");

            let shown_t1 = slide.tile(TILED[0]);
            assert!(
                (synced[0].2[0].x - (shown_t1[0] + shown_t1[2] + 6.)).abs() < 0.01,
                "weight={weight}: output port drifted off slid tile edge"
            );

            for (key, cached_pts, shown_pts, drawn_ends) in &synced {
                assert_eq!(shown_pts.len(), cached_pts.len(), "{key} at {weight}: bend count changed");
                for (i, (cached_pt, shown_pt)) in cached_pts.iter().zip(shown_pts.iter()).enumerate() {
                    let expected = Vec2::from(slide.point(cached_pt.to_array()));
                    assert!(
                        shown_pt.distance(expected) < 0.01,
                        "{key} at {weight}: bend {i} missed slide.point ({shown_pt} vs {expected})"
                    );
                }
                assert!(
                    shown_pts[0].distance(drawn_ends[0]) < 0.01,
                    "{key} at {weight}: start missed drawn socket"
                );
                assert!(
                    shown_pts.last().unwrap().distance(drawn_ends[1]) < 0.01,
                    "{key} at {weight}: end missed drawn socket"
                );
            }

            if weight == 0.5 {
                let (_, rev_cached, rev_shown, _) = &synced[1];
                assert!(
                    rev_shown[0].distance(rev_cached[0]) > 1.0,
                    "mid-slide added wire must immediately map through the active slide"
                );
                reverse_pts = Some(Rc::clone(rev_cached));
            } else if weight > 0.5 {
                assert!(
                    Rc::ptr_eq(&synced[1].1, reverse_pts.as_ref().unwrap()),
                    "weight={weight}: mid-slide added wire stayed cached"
                );
            }
        }

        // At rest (identity slide), both wires return to their laid-out cached routes without rebuilding.
        let final_rest = sync_edges(&active_edges, &rest_slide, &mut lane_plan, &mut cache, &mut rebuilds);
        assert_eq!(rebuilds, 2);
        assert!(Rc::ptr_eq(&final_rest[0].1, &initial_pts));
        assert!(Rc::ptr_eq(&final_rest[1].1, reverse_pts.as_ref().unwrap()));
        for (key, cached_pts, shown_pts, _) in &final_rest {
            assert_eq!(&shown_pts[..], &cached_pts[..], "{key}: resting wire must equal cached route");
        }
    }

    #[test]
    fn status_strip_port_anchors_follow_tiled_floating_held_and_rest_panes() {
        use super::{socket_anchor, socket_sheet};

        let s = slide();
        let tiled = [12., 54., 626., 730.];
        let slid_tile = s.tile(tiled);
        let tile_rest = Vec2::from(socket_anchor(tiled, true));
        let tile_shown = Vec2::from(socket_anchor(slid_tile, true));
        assert!(tile_shown.distance(tile_rest) > 1.0, "slid tile port moves from laid-out anchor");
        assert!(near(tile_shown, Vec2::from(s.point(socket_anchor(tiled, true)))));
        assert!(near(
            Vec2::from(socket_anchor(slid_tile, false)),
            Vec2::from(s.point(socket_anchor(tiled, false))),
        ));
        let row0 = socket_sheet(slid_tile, true, 0, 3, 28., false);
        let row1 = socket_sheet(slid_tile, true, 1, 3, 28., false);
        let row2 = socket_sheet(slid_tile, true, 2, 3, 28., false);
        assert!(near(row1, tile_shown));
        assert!((row1.y - row0.y - 28.).abs() < 1e-3 && (row2.y - row1.y - 28.).abs() < 1e-3);

        let floating = [212., 174., 320., 240.];
        let shift = Vec2::from_slice(&s.floating([0.; 4])[..2]);
        assert!(shift.length() > 1.0, "fixture shifts floating panes with the area");
        for output in [false, true] {
            let rest_anchor = Vec2::from(socket_anchor(floating, output));
            let shown_anchor = Vec2::from(socket_anchor(s.floating(floating), output));
            assert!(near(shown_anchor, rest_anchor + shift), "floating output={output}");
        }

        // A held/dragged floating pane stores its laid-out origin without the slide's
        // area shift, so projecting it through the active slide keeps its port anchors
        // fixed where the pane is held under the pointer.
        let held = [512., 354., 320., 200.];
        let laid_origin = s.laid_floating([held[0], held[1]]);
        let laid_held = [laid_origin[0], laid_origin[1], held[2], held[3]];
        assert!(
            Vec2::from(laid_origin).distance(Vec2::new(held[0], held[1])) > 1.0,
            "fixture strips active slide shift from held pane's laid-out origin"
        );
        for output in [false, true] {
            assert!(
                near(
                    Vec2::from(socket_anchor(s.floating(laid_held), output)),
                    Vec2::from(socket_anchor(held, output)),
                ),
                "held output={output}"
            );
        }

        // At rest (identity slide), tiled and floating ports sit at their laid-out anchors.
        let rest = TileSlide::none();
        assert_eq!(socket_anchor(rest.tile(tiled), true), socket_anchor(tiled, true));
        assert_eq!(socket_anchor(rest.floating(floating), true), socket_anchor(floating, true));
        assert_eq!(rest.laid_floating([held[0], held[1]]), [held[0], held[1]]);
    }
}

#[cfg(test)]
mod snapshot_reuse_tests {
    // Not `super::*`: that brings in `gpui::test`.
    use super::{
        Cover, Diagram, Pattern, Pos, Socket, TransitionSnapshot, Vec2, Wire, WirePaint, paint_transition_sockets,
        paint_transition_wires, point, rgb, snapshot_sockets, snapshot_strokes, snapshot_wires, wire_gpu,
    };
    use std::collections::BTreeMap;
    use std::rc::Rc;

    /// A Push/Pull or Fly Away layer's wire and socket passes hold the one
    /// zoomed snapshot of the frame: no second deep copy of its wires.
    #[test]
    fn a_transition_layers_two_passes_share_one_snapshot() {
        let snap = Rc::new(TransitionSnapshot::fixture_socket([40., 60.]));
        let wires = paint_transition_wires(snap.clone(), 0.5, 1., Cover::default());
        let sockets = paint_transition_sockets(snap.clone(), 0.5);
        assert_eq!(Rc::strong_count(&snap), 3, "both passes hold this snapshot, not copies");
        drop((wires, sockets));
        assert_eq!(Rc::strong_count(&snap), 1, "the frame's elements own nothing else");
    }

    /// Push/Pull at rest and every handoff copy of the captured graph share
    /// its wires; a real zoom owns new wires at the zoomed geometry and
    /// leaves the capture as it was.
    #[test]
    fn clones_share_the_captured_wires_and_a_zoom_places_its_own() {
        let mut snap = TransitionSnapshot::default();
        snapshot_wires(&mut snap, vec![wire("t1>t2", vec![point(20., 40.), point(180., 120.)], false)], Vec2::new(1280., 720.));
        let center = [640., 360.];
        assert!(Rc::ptr_eq(&snap.wires, &snap.clone().wires), "a clone shares the wires");
        assert!(Rc::ptr_eq(&snap.wires, &snap.zoomed(center, 1.).wires), "so does a ratio-1 pass");
        let zoomed = snap.zoomed(center, 0.5);
        assert!(!Rc::ptr_eq(&snap.wires, &zoomed.wires));
        assert_eq!(zoomed.wires[0].points, vec![point(330., 200.), point(410., 240.)], "scaled around the center");
        assert_eq!((zoomed.wires[0].width, zoomed.wires[0].unit, zoomed.wires[0].arrow), (0.75, 0.5, Some(0.5)));
        assert_eq!(snap.wires[0].points, vec![point(20., 40.), point(180., 120.)], "the capture is untouched");
        assert_eq!(snap.wires[0].width, 1.5);
        let chained = zoomed.zoomed(center, 1.);
        assert!(Rc::ptr_eq(&zoomed.wires, &chained.wires), "a zoomed copy shares on with its own clones");
    }

    fn wire(key: &str, points: Vec<Pos>, dim_offscreen: bool) -> Wire {
        Wire {
            key: key.into(), revision: Some(1), points, color: rgb(0x89ddbd), source: rgb(0x89ddbd),
            pattern: Pattern::Solid, width: 1.5, unit: 1., arrow: Some(1.), hops: vec![0], bundle: None,
            paint: WirePaint::Line, dim_offscreen, reveal_span: [0., 1.],
        }
    }

    fn socket(node: &str, shown: bool) -> Socket {
        Socket {
            node: node.into(), port: "in".into(), label: "in".into(), output: false, center: point(10., 10.),
            color: rgb(0x80bdff), line_style: None, mode: None, shown, covered: false, stack: vec![],
            stack_pitch: 0., hit: 24.,
        }
    }

    /// A frame's drawn diagram: one wire on the canvas, one shared stem
    /// far off it, and a shown and a compact-hidden socket.
    fn drawn() -> Diagram {
        Diagram {
            strokes: wire_gpu::pack(&[Vec2::new(0., 0.), Vec2::new(100., 0.)], None, [1.; 4], 1.5, 0),
            sockets: vec![socket("t1", true), socket("t2", false)],
            compact: Default::default(),
            wires: vec![
                wire("t1>t2", vec![point(10., 10.), point(90., 10.)], false),
                wire("stem", vec![point(-900., 10.), point(-800., 10.)], true),
            ],
            previews: vec![], hops: vec![], handles: BTreeMap::new(), indicators: vec![], ring: None,
            origin: point(3., 4.), scale: point(2., 2.),
        }
    }

    #[test]
    fn wire_eighteen_points_away_is_in_touch_reach_only() {
        let diagram = drawn();
        let at = point(50., 28.);
        assert_eq!(diagram.nearest_segment(at), None);
        assert_eq!(diagram.menu_segment(at, false), None);
        assert_eq!(diagram.menu_segment(at, true), Some(("t1>t2", 0)));
        assert_eq!(diagram.menu_segment(point(50., 35.), true), None);
    }

    /// The live tab's snapshot reuses the diagram its frame drew instead of
    /// building it again: the same geometry, and the drawn one stays whole.
    #[test]
    fn a_snapshot_of_the_drawn_diagram_matches_one_built_from_it() {
        let d = drawn();
        let canvas = Vec2::new(800., 600.);
        let mut reused = TransitionSnapshot::default();
        snapshot_sockets(&mut reused, &d);
        snapshot_strokes(&mut reused, &d);
        snapshot_wires(&mut reused, d.wires.clone(), canvas);
        let mut built = TransitionSnapshot::default();
        let owned = drawn();
        snapshot_sockets(&mut built, &owned);
        snapshot_strokes(&mut built, &owned);
        snapshot_wires(&mut built, owned.wires, canvas);
        assert_eq!(&reused.strokes[..], &built.strokes[..]);
        assert_eq!((reused.stroke_origin, reused.stroke_zoom), ([3., 4.], 2.));
        assert_eq!(reused.sockets, built.sockets);
        assert!(!reused.sockets.is_empty(), "the shown socket");
        let keys = |s: &TransitionSnapshot| s.wires.iter().map(|w| (w.key.clone(), w.color, w.dim_offscreen)).collect::<Vec<_>>();
        assert_eq!(keys(&reused), keys(&built));
        assert!(reused.wires.iter().all(|w| !w.dim_offscreen), "stems take their dim in the snapshot");
        assert!(d.wires[1].dim_offscreen && d.wires[1].color == rgb(0x89ddbd), "the drawn diagram keeps its own stem");
    }

    /// Zooming a transition snapshot shares `Rc`-backed sockets, pulses,
    /// ownership routes, strokes and waiting payloads, and drops snapshot-unused
    /// wire metadata (`hops`, `bundle` names) while keeping exact composed
    /// geometry across single and chained zooms.
    #[test]
    fn zoomed_snapshot_shares_immutable_geometry_and_preserves_composed_positions() {
        use super::{Pulse, PulseMarker, reveal};
        use graffitty_client_core::graph_flow::Waiting;
        use std::collections::BTreeSet;

        let pulse = Pulse {
            event_id: "e1".into(),
            edge: "t1>t2".into(),
            edge_revision: 1,
            failed: false,
            confirmed: true,
            age: 0.4,
            clock: Default::default(),
        };
        let marker = PulseMarker::capture(None, &pulse);
        let waiting = Rc::new(Waiting {
            edge: "t1>t2".into(),
            edge_revision: 1,
            received: true,
            failed: false,
            ids: BTreeSet::from(["q1".into(), "q2".into()]),
        });
        let mut bundled = wire("t1>t2", vec![point(20., 40.), point(180., 120.)], false);
        bundled.hops = vec![0, 1];
        bundled.bundle = Some("t1>t2".into());

        let mut snap = TransitionSnapshot {
            strokes: wire_gpu::pack(&[Vec2::new(20., 40.), Vec2::new(180., 120.)], None, [1.; 4], 1.5, 0).into(),
            stroke_origin: [0., 0.],
            stroke_zoom: 1.,
            indicators: vec![(point(180., 120.), waiting, reveal::INPUT)],
            pulses: Rc::from([(vec![point(20., 40.), point(180., 120.)], 178.885, marker, rgb(0x89ddbd), false, 1.5)]),
            ownership: Rc::from([vec![point(30., 50.), point(190., 130.)]]),
            ownership_scale: 1.,
            sockets: Rc::from([(point(20., 40.), rgb(0x89ddbd)), (point(180., 120.), rgb(0x80bdff))]),
            socket_radius: 4.,
            ..Default::default()
        };

        // Captured as `graph_snapshot` does: clones then share what it compacted.
        snapshot_wires(&mut snap, vec![bundled], Vec2::new(1280., 720.));

        let center = [640., 360.];
        let same = snap.zoomed(center, 1.);
        let z1 = snap.zoomed(center, 0.8);
        let z2 = z1.zoomed(center, 0.5);
        let once = snap.zoomed(center, 0.4);

        for copy in [&same, &z1, &z2, &once] {
            assert!(Rc::ptr_eq(&snap.strokes, &copy.strokes));
            assert!(Rc::ptr_eq(&snap.sockets, &copy.sockets));
            assert!(Rc::ptr_eq(&snap.pulses, &copy.pulses));
            assert!(Rc::ptr_eq(&snap.ownership, &copy.ownership));
            assert!(Rc::ptr_eq(&snap.indicators[0].1, &copy.indicators[0].1));
            assert_eq!(copy.wires[0].hops.capacity(), 0, "snapshot wires omit unused hops");
            assert!(copy.wires[0].bundle.is_some(), "bundle membership flag preserved");
            assert_eq!(copy.wires[0].bundle.as_ref().unwrap().capacity(), 0, "snapshot wires omit unused bundle strings");
        }
        assert!(Rc::ptr_eq(&snap.wires, &same.wires), "a ratio-1 zoom shares the captured wires");
        assert!(same.view_zoom.is_identity());
        assert_eq!(same.socket_dots().collect::<Vec<_>>(), snap.socket_dots().collect::<Vec<_>>());
        assert_eq!(same.wires[0].points, snap.wires[0].points);

        // Chained zoom (0.8 then 0.5) lands identically to a single 0.4 zoom across every layer.
        for ((a, ca), (b, cb)) in z2.socket_dots().zip(once.socket_dots()) {
            assert!((a.x - b.x).abs() < 1e-3 && (a.y - b.y).abs() < 1e-3);
            assert_eq!(ca, cb);
        }
        for (a, b) in z2.socket_bounds([12., 34.]).iter().zip(once.socket_bounds([12., 34.]).iter()) {
            for i in 0..4 {
                assert!((a[i] - b[i]).abs() < 1e-3);
            }
        }
        for (a, b) in z2.chrome_excluded_bounds([12., 34.]).iter().zip(once.chrome_excluded_bounds([12., 34.]).iter()) {
            for i in 0..4 {
                assert!((a[i] - b[i]).abs() < 1e-3);
            }
        }
        let (p_z2, t_z2, _, _, _, u_z2) = z2.zoomed_pulse(0).unwrap();
        let (p_once, t_once, _, _, _, u_once) = once.zoomed_pulse(0).unwrap();
        assert!((t_z2 - t_once).abs() < 1e-3 && (u_z2 - u_once).abs() < 1e-5);
        for (a, b) in p_z2.iter().zip(&p_once) {
            assert!((a.x - b.x).abs() < 1e-3 && (a.y - b.y).abs() < 1e-3);
        }
        for (a, b) in z2.wires[0].points.iter().zip(&once.wires[0].points) {
            assert!((a.x - b.x).abs() < 1e-3 && (a.y - b.y).abs() < 1e-3);
        }
        assert!((z2.indicators[0].0.x - once.indicators[0].0.x).abs() < 1e-3);
        assert!((z2.indicators[0].0.y - once.indicators[0].0.y).abs() < 1e-3);
    }

    #[test]
    fn blinking_and_zooming_a_busy_snapshot_keeps_routes_and_marker_thresholds() {
        use graffitty_client_core::graph_flow::Waiting;
        let mut snap = TransitionSnapshot { stroke_zoom: 1., ..Default::default() };
        let mut waiting = Vec::new();
        let mut wires = Vec::new();
        for i in 0..42 {
            let edge = format!("t1>t{}", i + 2);
            let y = 10. + i as f32 * 12.;
            wires.push(wire(&edge, vec![point(10., y), point(310., y)], false));
            waiting.push(Waiting {
                edge, edge_revision: 1, received: i % 2 == 0, failed: false,
                ids: [format!("event-{i}")].into(),
            });
        }
        snapshot_wires(&mut snap, wires, Vec2::new(1280., 720.));
        snap.refresh_waiting(&waiting, 0.);
        let retained = snap.clone();
        for frame in 1..=40 {
            let progress = frame as f32 / 40.;
            snap.refresh_waiting(&waiting, progress);
            assert!(Rc::ptr_eq(&snap.wires, &retained.wires));
            assert_eq!(snap.indicators.len(), 42);
            for (now, original) in snap.indicators.iter().zip(&retained.indicators) {
                assert!(Rc::ptr_eq(&now.1, &original.1));
                assert_eq!(now.0, original.0);
            }
            let zoomed = snap.zoomed([0., 0.], 1. + progress);
            assert_eq!(zoomed.wires.len(), 42);
            assert_eq!(zoomed.indicators_on(0.039).count(), 0);
            assert_eq!(zoomed.indicators_on(0.04).count(), 21);
            assert_eq!(zoomed.indicators_on(0.999).count(), 21);
            assert!(zoomed.indicators_on(0.999).all(|(_, w)| !w.received));
            assert_eq!(zoomed.indicators_on(1.).count(), 42);
        }
    }

    /// `Rc::make_mut` in `refresh_waiting` isolates zoomed snapshots from
    /// subsequent metadata updates while mutating in place once unshared.
    #[test]
    fn refresh_waiting_copy_on_write_isolates_zoomed_snapshots() {
        use graffitty_client_core::graph_flow::Waiting;
        use std::collections::BTreeSet;

        let initial = vec![Waiting {
            edge: "t1>t2".into(),
            edge_revision: 1,
            received: false,
            failed: false,
            ids: BTreeSet::from(["q1".into()]),
        }];
        let mut snap = TransitionSnapshot {
            stroke_origin: [0., 0.],
            stroke_zoom: 1.,
            wires: Rc::new(vec![wire("t1>t2", vec![point(0., 0.), point(100., 0.)], false)]),
            ..Default::default()
        };
        snap.refresh_waiting(&initial, 0.1);
        let zoomed = snap.zoomed([50., 50.], 0.8);
        assert!(Rc::ptr_eq(&snap.indicators[0].1, &zoomed.indicators[0].1));

        let mut updated = initial.clone();
        updated[0].failed = true;
        updated[0].ids.insert("q2".into());
        snap.refresh_waiting(&updated, 0.2);

        assert!(snap.indicators[0].1.failed && snap.indicators[0].1.ids.contains("q2"));
        assert!(!zoomed.indicators[0].1.failed && !zoomed.indicators[0].1.ids.contains("q2"));
        drop(zoomed);

        // Once exclusively owned again, flag-only changes update in place.
        let id_ptr = snap.indicators[0].1.ids.first().unwrap().as_ptr();
        let mut recovered = updated;
        recovered[0].failed = false;
        snap.refresh_waiting(&recovered, 0.3);
        assert!(!snap.indicators[0].1.failed);
        assert_eq!(snap.indicators[0].1.ids.first().unwrap().as_ptr(), id_ptr);
    }

    /// `with_vec2_points` reuses its thread-local scratch buffer across wires
    /// instead of allocating a fresh `Vec<Vec2>` per wire on every frame.
    #[test]
    fn paint_points_scratch_buffer_is_reused_across_wires() {
        let first: Vec<Pos> = (0..32).map(|i| point(i as f32 * 4., i as f32)).collect();
        let second: Vec<Pos> = (0..16).map(|i| point(i as f32 * 2., -10.)).collect();
        let first_ptr = super::with_vec2_points(&first, |pts| {
            assert_eq!(pts.len(), 32);
            assert_eq!(pts[31], Vec2::new(124., 31.));
            pts.as_ptr()
        });
        let second_ptr = super::with_vec2_points(&second, |pts| {
            assert_eq!(pts.len(), 16);
            assert_eq!(pts[15], Vec2::new(30., -10.));
            pts.as_ptr()
        });
        assert_eq!(first_ptr, second_ptr, "scratch Vec<Vec2> must be reused without reallocating");
    }
}

#[cfg(test)]
mod ownership_path_tests {
    // Not `super::*`: that brings in `gpui::test`.
    use super::{Diagram, Vec2, default_color, ownership_path, ownership_points, wired};
    use gpui::point;

    #[test]
    fn a_wire_replaces_the_ownership_link_until_it_is_removed() {
        let edge = |from: &str, to: &str, muted: bool| -> graffitty_protocol::graph::Edge {
            graffitty_protocol::graph::Edge { from: from.into(), to: to.into(), muted, ..Default::default() }
        };
        for (from, to) in [("t1", "c1"), ("c1", "t1")] {
            for muted in [false, true] {
                let mut edges = vec![edge("t2", "c1", false), edge(from, to, muted)];
                assert!(wired(&edges, "t1", "c1"), "{from} -> {to}, muted {muted}");
                edges.pop();
                assert!(!wired(&edges, "t1", "c1"), "removing the wire brings the link back");
            }
        }
        assert!(!wired(&[], "t1", "c1"));
        // Both ends count: a wire of the owner to another pane is not this one.
        assert!(!wired(&[edge("t1", "c2", false), edge("t2", "c1", false)], "t1", "c1"));
    }

    fn inside(p: Vec2, rect: [f32; 4]) -> bool {
        p.x >= rect[0] && p.x < rect[0] + rect[2] && p.y >= rect[1] && p.y < rect[1] + rect[3]
    }

    #[test]
    fn ownership_path_connects_facing_sides_for_separated_panes() {
        let visible = [0., 0., 1280., 760.];
        let center = Vec2::new(640., 380.);
        let terminal = [center.x - 310., center.y - 110., 250., 220.];
        let browsers = [
            [center.x + 100., center.y - 270., 280., 220.],
            [center.x + 100., center.y + 30., 280., 220.],
        ];

        for browser in browsers {
            let path = ownership_path(terminal, browser, visible);
            assert_eq!(path.len(), 2, "separated panes connect directly");
            assert!((path[0].x - (terminal[0] + terminal[2])).abs() < 1e-3);
            assert!(path[0].y >= terminal[1] && path[0].y <= terminal[1] + terminal[3]);
            assert!((path[1].x - browser[0]).abs() < 1e-3);
            assert!(path[1].y >= browser[1] && path[1].y <= browser[1] + browser[3]);
        }

        // Vertical separation connects the bottom edge of the upper pane to the top edge below.
        let top = [200., 100., 240., 160.];
        let bottom = [200., 360., 240., 160.];
        let vertical = ownership_path(top, bottom, visible);
        assert_eq!(vertical.len(), 2);
        assert!((vertical[0].y - (top[1] + top[3])).abs() < 1e-3);
        assert!((vertical[1].y - bottom[1]).abs() < 1e-3);

        // The 4 pt threshold keeps an exact 4 pt gap direct and detours once closer than 4 pt.
        let left = [100., 200., 200., 160.];
        let at_four = [304., 200., 200., 160.];
        let under_four = [303.5, 200., 200., 160.];
        assert_eq!(ownership_path(left, at_four, visible).len(), 2);
        assert_eq!(ownership_path(left, under_four, visible).len(), 4);
    }

    #[test]
    fn ownership_path_avoids_clipped_viewport_edges_when_panes_overlap() {
        let visible = [0., 0., 1280., 760.];

        // Centered overlap has space on every side and takes the top detour first.
        let mid_a = [460., 200., 360., 260.];
        let mid_b = [540., 220., 360., 260.];
        let top_detour = ownership_path(mid_a, mid_b, visible);
        assert_eq!(top_detour.len(), 4);
        assert!((top_detour[1].y - (mid_a[1] - 24.)).abs() < 1e-3);
        assert!((top_detour[2].y - top_detour[1].y).abs() < 1e-3);
        assert!(top_detour.iter().all(|&p| inside(p, visible)));

        // Overlap at the top viewport edge: the top detour is clipped, so routing picks the
        // visible bottom detour instead.
        let top_a = [460., visible[1] + 2., 360., 260.];
        let top_b = [top_a[0] + 80., top_a[1] + 20., 360., 260.];
        let bottom_detour = ownership_path(top_a, top_b, visible);
        assert_eq!(bottom_detour.len(), 4);
        assert!((bottom_detour[1].y - (top_b[1] + top_b[3] + 24.)).abs() < 1e-3);
        assert!((bottom_detour[2].y - bottom_detour[1].y).abs() < 1e-3);
        assert!(bottom_detour.iter().all(|&p| inside(p, visible)));

        // When both top and bottom detours clip outside a short viewport, route around the left.
        let short_view = [0., 0., 1280., 270.];
        let short_a = [460., 2., 360., 260.];
        let short_b = [540., 8., 360., 260.];
        let left_detour = ownership_path(short_a, short_b, short_view);
        assert_eq!(left_detour.len(), 4);
        assert!((left_detour[1].x - (short_a[0] - 24.)).abs() < 1e-3);
        assert!((left_detour[2].x - left_detour[1].x).abs() < 1e-3);
        assert!(left_detour.iter().all(|&p| inside(p, short_view)));

        // When top, bottom and left detours clip, route around the right side.
        let corner_a = [2., 2., 360., 260.];
        let corner_b = [40., 8., 360., 260.];
        let right_detour = ownership_path(corner_a, corner_b, short_view);
        assert_eq!(right_detour.len(), 4);
        assert!((right_detour[1].x - (corner_b[0] + corner_b[2] + 24.)).abs() < 1e-3);
        assert!((right_detour[2].x - right_detour[1].x).abs() < 1e-3);
        assert!(right_detour.iter().all(|&p| inside(p, short_view)));
    }

    #[test]
    fn ownership_link_color_matches_bright_cyan_blue_ink() {
        let color = default_color(false);
        assert!(
            color.b > 0.8 && color.g > 0.55 && color.r > 0.35 && color.b > color.r + 0.1,
            "unexpected ownership link color: {color:?}"
        );
    }

    #[test]
    fn ownership_points_and_diagram_projection_do_not_double_add_chrome_offset() {
        let chrome_height = 42.0_f32;
        let view = [1280.0_f32, 720.0_f32];
        let area = [0.0_f32, 0.0_f32, 1280.0_f32, 678.0_f32];
        let owner = [100.0_f32, 120.0_f32, 250.0_f32, 200.0_f32];
        let child = [460.0_f32, 140.0_f32, 280.0_f32, 200.0_f32];

        for (index, (scale, ox, oy)) in [(1.0_f32, 0.0_f32, 0.0_f32), (0.75_f32, 18.0_f32, 12.0_f32)]
            .into_iter()
            .enumerate()
        {
            // Same visible-rect formula as `Desktop::ownership_links`: chrome_height only clips height.
            let visible = [
                area[0] - ox / scale,
                area[1] - oy / scale,
                view[0] / scale,
                (view[1] - chrome_height) / scale,
            ];

            let diagram = Diagram {
                strokes: vec![],
                sockets: vec![],
                compact: Default::default(),
                wires: vec![],
                previews: vec![],
                hops: vec![],
                handles: Default::default(),
                indicators: vec![],
                ring: None,
                origin: point(area[0] - ox / scale, area[1] - oy / scale),
                scale: point(scale, scale),
            };
            let window_id = 0x5749_5245_0001_u64 + index as u64;
            let expected_sheet = ownership_path(owner, child, visible);
            assert_eq!(expected_sheet.len(), 2);

            let first = ownership_points(window_id, "c1", "t1", [owner, child], [owner, child], visible, scale);
            // Second call reuses the thread-local ROUTES entry and must remain idempotent.
            let second = ownership_points(window_id, "c1", "t1", [owner, child], [owner, child], visible, scale);
            assert_eq!(first, second, "repeated ownership_points call must not accumulate offset");
            assert_eq!(first.len(), 9, "Route::sample subdivides a 2-point path into 8 steps");

            for (i, pt) in first.iter().enumerate() {
                let sheet_pt = expected_sheet[0].lerp(expected_sheet[1], i as f32 / 8.0);
                let projected = diagram.project([sheet_pt.x, sheet_pt.y]);
                assert!(
                    (pt.x - projected.x).abs() < 1e-3 && (pt.y - projected.y).abs() < 1e-3,
                    "sample {i}: ownership_points {pt:?} must match Diagram::project {projected:?}"
                );
                let expected_local_y = oy + (sheet_pt.y - area[1]) * scale;
                assert!(
                    (pt.y - expected_local_y).abs() < 1e-3,
                    "sample {i}: canvas-local y {pt:?} must not bake in chrome_height {chrome_height}"
                );
            }
        }

        // Overlapping panes in a short viewport where subtracting chrome_height=42 clips the bottom detour.
        let short_view = [1280.0_f32, 312.0_f32];
        let short_visible = [0.0_f32, 0.0_f32, short_view[0], short_view[1] - chrome_height];
        let overlap_a = [460.0_f32, 2.0_f32, 360.0_f32, 260.0_f32];
        let overlap_b = [540.0_f32, 8.0_f32, 360.0_f32, 260.0_f32];
        let detour_1 = ownership_points(0x5749_5245_0010, "c2", "t2", [overlap_a, overlap_b], [overlap_a, overlap_b], short_visible, 1.0);
        let detour_2 = ownership_points(0x5749_5245_0010, "c2", "t2", [overlap_a, overlap_b], [overlap_a, overlap_b], short_visible, 1.0);
        assert_eq!(detour_1, detour_2);
        assert_eq!(detour_1.len(), 25, "Route::sample subdivides a 4-point detour into 24 steps");
        assert!(
            detour_1[8..=16].iter().all(|p| (p.x - (overlap_a[0] - 24.0)).abs() < 1e-3),
            "chrome-reduced height forces left detour: {detour_1:?}"
        );
        assert!(
            detour_1.iter().all(|p| p.x >= 0.0 && p.x < short_view[0] && p.y >= 0.0 && p.y < short_view[1] - chrome_height),
            "every canvas-local detour point stays inside the chrome-reduced canvas: {detour_1:?}"
        );

        // Without subtracting chrome_height, the same panes fit the bottom detour instead.
        let unclipped_visible = [0.0_f32, 0.0_f32, short_view[0], short_view[1]];
        let unclipped_detour = ownership_points(
            0x5749_5245_0011,
            "c2",
            "t2",
            [overlap_a, overlap_b],
            [overlap_a, overlap_b],
            unclipped_visible,
            1.0,
        );
        assert_eq!(unclipped_detour.len(), 25);
        assert!(
            unclipped_detour[8..=16]
                .iter()
                .all(|p| (p.y - (overlap_b[1] + overlap_b[3] + 24.0)).abs() < 1e-3),
            "unclipped height keeps bottom detour: {unclipped_detour:?}"
        );
    }
}

#[cfg(test)]
#[path = "zoom_cost_bench.rs"]
mod zoom_cost_bench;

#[cfg(test)]
mod saved_tab_tests {
    use super::{Editor, INPUT_COLOR, OUTPUT_COLOR, PAUSED, Pattern, rgb, saved_diagram, vec2};
    use gpui::Rgba;
    use graffitty_workspace_core::checkpoint_preview::Preview;
    use serde_json::json;

    /// Ports, wire styles, colours and bends all come from the saved file.
    #[test]
    fn a_saved_tab_draws_its_ports_and_wires_as_the_workspace_does() {
        let ports = json!({"inputs": [{"id": "in"}], "outputs": [{"id": "a"}, {"id": "b", "color": "#ffd47a", "line_style": "solid"}]});
        let node = |key: &str| json!({"node": key, "manifest": ports});
        let wire = |from: &str, port: &str, to: &str, muted: bool| {
            json!({"from": from, "from_port": port, "to": to, "to_port": "in", "read": true, "muted": muted})
        };
        let leaf = |key: &str, x: f32| json!({"pane": key, "rect": {"rect2": [x, 0, 400, 300]}});
        let document = json!({"windows": [{
            "panes": [{"id": 1, "cwd": "/a"}, {"id": 2, "cwd": "/b"}],
            "graph": {"nodes": [node("t1"), node("t2")],
                "edges": [wire("t1", "a", "t2", false), wire("t1", "b", "t2", false), wire("t2", "a", "t1", true)]},
            "tabs": [{"id": 5, "area": [0, 0, 1000, 600], "tree": {"windows": [leaf("t1", 0.), leaf("t2", 600.)]},
                "graph_visual": {"reroutes": {"r": {"position": {"vec2": [500, 400]}}}, "routes": {"t1/b>t2/in": ["r"]}}}],
        }]});
        let preview = Preview::from_document(&document);
        let d = saved_diagram(&Editor::default(), &preview.sessions[0].tabs[0], (0.5, 20., 10.));

        let sockets: Vec<_> = d.sockets.iter().filter(|s| s.node == "t1").map(|s| (s.port.as_str(), s.center.x, s.color)).collect();
        let color = |hex: &str| Rgba::try_from(hex).unwrap();
        assert_eq!(sockets, [("in", 17., color(INPUT_COLOR)), ("a", 223., color(OUTPUT_COLOR)), ("b", 223., rgb(0xffd47a))]);
        let wire = |key: &str| d.wires.iter().find(|w| w.key == key).unwrap();
        let (dashed, solid, paused) = (wire("t1/a>t2/in"), wire("t1/b>t2/in"), wire("t2/a>t1/in"));
        assert_eq!([dashed.pattern, solid.pattern, paused.pattern], [Pattern::Dashed, Pattern::Solid, Pattern::Dotted]);
        assert_eq!((dashed.color, solid.color, paused.color), (color(OUTPUT_COLOR), rgb(0xffd47a), rgb(PAUSED)));
        let bend = d.handles["r"];
        assert_eq!((bend.x, bend.y), (270., 210.));
        assert!(solid.points.iter().any(|p| vec2(*p).distance(vec2(bend)) < 0.5), "it passes its reroute");
    }
}

#[cfg(test)]
mod carried_tests {
    use super::{CarriedGraph, Editor, INPUT_COLOR, OUTPUT_COLOR, PAUSED, Pattern, carried_diagram, carried_links, rgb, vec2};
    use crate::pane_carry::Carried;
    use gpui::Rgba;
    use graffitty_protocol::graph::{Edge, Node};
    use graffitty_workspace_core::tiling::{GraphVisual, Reroute};
    use serde_json::json;
    use std::{collections::BTreeMap, rc::Rc};

    fn graph(keys: &[&str]) -> CarriedGraph {
        let ports = json!({"inputs": [{"id": "in"}], "outputs": [{"id": "a"}, {"id": "b", "color": "#ffd47a", "line_style": "solid"}]});
        let nodes: Vec<Node> = ["t1", "t2", "t9"].iter()
            .map(|key| serde_json::from_value(json!({"node": key, "manifest": ports})).unwrap()).collect();
        let edges: Vec<Edge> = [("t1", "a", "t2", false), ("t1", "b", "t2", false), ("t2", "a", "t1", true), ("t1", "a", "t9", false)].iter()
            .map(|(from, port, to, muted)| serde_json::from_value(json!({"from": from, "from_port": port, "to": to, "to_port": "in", "read": true, "muted": muted})).unwrap())
            .collect();
        let visual = GraphVisual {
            routes: BTreeMap::from([("t1/b>t2/in".into(), vec!["r".into()]), ("t1/a>t9/in".into(), vec!["far".into()])]),
            reroutes: ["r", "far"].map(|id| (id.into(), Reroute { position: [500., 400.] })).into(),
        };
        let metadata = BTreeMap::from([(1, json!({"spawned_by": 9})), (2, json!({"spawned_by": 1})), (3, json!({"spawned_by": 1}))]);
        CarriedGraph::among(&keys.iter().map(|k| k.to_string()).collect::<Vec<_>>(), &nodes, &edges, &metadata, &visual)
    }

    fn carried(shift: [f32; 2]) -> Carried {
        let at = |x: f32, y: f32| [x + shift[0], y + shift[1], 400., 300.];
        Carried {
            tab: 5,
            panes: vec![("t1".into(), at(0., 0.)), ("t2".into(), at(600., 0.)), ("t3".into(), at(0., 500.))],
            tiles: None,
            area: [0., 0., 1000., 600.],
            projection: (0.5, 20., 10.),
            navigation_zoom: 0.5,
            graph: Rc::new(graph(&["t1", "t2", "t3"])),
            wall: false,
            shift,
        }
    }

    #[test]
    fn only_the_graph_among_carried_panes_goes_along() {
        let graph = graph(&["t1", "t2", "t3"]);
        assert_eq!(graph.nodes.iter().map(|n| n.node.as_str()).collect::<Vec<_>>(), ["t1", "t2"]);
        assert_eq!(graph.edges.iter().map(Edge::key).collect::<Vec<_>>(), ["t1/a>t2/in", "t1/b>t2/in", "t2/a>t1/in"]);
        assert_eq!(graph.visual.routes.keys().collect::<Vec<_>>(), ["t1/b>t2/in"]);
        assert_eq!(graph.visual.reroutes.keys().collect::<Vec<_>>(), ["r"]);
        // A wire stands in for t2's link to its parent, and t1's stayed behind.
        assert_eq!(graph.owners, [("t3".to_owned(), "t1".to_owned())]);
    }

    /// Away from home they keep their ports, colours, patterns and bends.
    #[test]
    fn carried_wires_are_the_workspace_wires_moved() {
        let label = |name: &str| name.to_owned();
        let home = carried_diagram(&Editor::default(), &carried([0., 0.]), &label);
        let away = carried_diagram(&Editor::default(), &carried([240., 80.]), &label);
        let color = |hex: &str| Rgba::try_from(hex).unwrap();
        let ports: Vec<_> = home.sockets.iter().filter(|s| s.node == "t1").map(|s| (s.port.as_str(), s.color)).collect();
        assert_eq!(ports, [("in", color(INPUT_COLOR)), ("a", color(OUTPUT_COLOR)), ("b", rgb(0xffd47a))]);
        let look = |key: &str| { let w = home.wires.iter().find(|w| w.key == key).unwrap(); (w.pattern, w.color) };
        assert_eq!(look("t1/a>t2/in"), (Pattern::Dashed, color(OUTPUT_COLOR)));
        assert_eq!(look("t1/b>t2/in"), (Pattern::Solid, rgb(0xffd47a)));
        assert_eq!(look("t2/a>t1/in"), (Pattern::Dotted, rgb(PAUSED)));
        let bend = home.handles["r"];
        assert_eq!((bend.x, bend.y), (270., 210.));

        assert_eq!(home.wires.len(), away.wires.len());
        for (a, b) in home.wires.iter().zip(&away.wires) {
            assert_eq!((&a.key, a.pattern, a.color, a.points.len()), (&b.key, b.pattern, b.color, b.points.len()));
            for (p, q) in a.points.iter().zip(&b.points) {
                assert!((vec2(*q) - vec2(*p) - super::Vec2::new(120., 40.)).length() < 0.05, "{} moved by the drag", a.key);
            }
        }
    }

    #[test]
    fn an_owner_link_joins_the_panes_as_carried() {
        let carried = carried([240., 80.]);
        let d = carried_diagram(&Editor::default(), &carried, &|name| name.to_owned());
        let links = carried_links(&carried, &d, [-40., -20., 2000., 1400.]);
        let [link] = &links[..] else { panic!("one link, not {}", links.len()) };
        // t1 above, t3 below: both 200 x 150 points on screen, t1 at (140, 50).
        let on = |p: &super::Pos, y: f32| p.x > 130. && p.x < 350. && p.y > y - 10. && p.y < y + 160.;
        assert!(on(&link[0], 50.), "from its owner: {:?}", link[0]);
        assert!(on(&link[link.len() - 1], 300.), "to the pane: {:?}", link[link.len() - 1]);
    }
}
