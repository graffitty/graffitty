//! Compact bundle ribbons as retained triangles for the GPU wire pass.
//!
//! The CPU ribbon (`diagram::paint_ribbon`) tessellates every mark with lyon
//! through GPUI's `PathBuilder` on every frame. A [`RibbonMesh`] holds the
//! same tessellation once, in sheet units: the same marks
//! (`RibbonScale::marks`), lyon's same stroke and fill options, and each
//! mark's triangles in painter order. A camera maps it to the screen, so
//! pans and Push/Pull at one zoom reuse it. A new zoom rebuilds it: lyon
//! flattens dots to 0.1 screen pixels, as the CPU ribbon does.
//!
//! A partly drawn wire (`connected`) keeps its whole marks and
//! tessellates the one dash crossing the drawn length as the CPU ribbon
//! trims it ([`RibbonMesh::revealed`]).
//!
//! Each mark is tessellated alone, like separate GPUI paths: overlapping
//! marks (dots or dashes across a tight U-turn) blend over each other in
//! painter order instead of merging into one shape.
//!
//! Round dots are GPUI quads on the CPU (`disc`), not paths. With
//! [`RibbonShape::discs`] each is two triangles over its box plus its
//! center and radius, which the pass snaps and shades as GPUI's LinearLight
//! quad does (`ribbon.wgsl`).

use graffitty_scene_core::{glam::Vec2, graph_geometry as geo};
use lyon::math::point as lyon_point;
use lyon::path::Path as LyonPath;
use lyon::tessellation::{
    BuffersBuilder, FillOptions, FillTessellator, FillVertex, StrokeOptions, StrokeTessellator,
    StrokeVertex, VertexBuffers,
};

/// A ribbon triangle vertex: sheet position, distance along the wire from
/// its output (sheet units), straight RGBA, and for a round dot's box its
/// sheet center and radius (`[x, y, r, 1]`; zero for path triangles).
/// Three `vec4`s on the GPU.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
// The GPU reads every field; Rust code only some.
#[allow(dead_code)]
pub(super) struct RibbonVertex {
    pub position: [f32; 2],
    pub distance: f32,
    pub pad: f32,
    pub color: [f32; 4],
    pub disc: [f32; 4],
}

/// A compact bundle ribbon's screen measures in sheet units: GPUI's values
/// divided by the sheet scale they were drawn at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct RibbonShape {
    /// `WirePaint::Bundle::unit`: one ribbon texel per unit of a full period.
    pub unit: f32,
    /// `Wire::width`: the stroke width and the dots' height.
    pub width: f32,
    /// Curve flattening tolerance: lyon's default 0.1 px, so dots flatten as
    /// the CPU ribbon's do at that scale.
    pub tolerance: f32,
    /// Dots are round on screen (`diagram::ribbon_disc`): GPUI quads, not
    /// fills. The caller decides from the screen radii, as the CPU ribbon.
    pub discs: bool,
}

impl RibbonShape {
    /// The shape of a ribbon GPUI draws `unit` and `width` wide at `scale`
    /// screen pixels per sheet unit.
    pub(super) fn at_scale(unit: f32, width: f32, scale: f32) -> Option<Self> {
        let valid = |v: f32| v.is_finite() && v > 0.;
        (valid(unit) && valid(width) && valid(scale)).then(|| Self {
            unit: unit / scale,
            width: width / scale,
            tolerance: FillOptions::DEFAULT_TOLERANCE / scale,
            discs: false,
        })
    }

    #[cfg(test)]
    pub(super) fn with_discs(self, discs: bool) -> Self {
        Self { discs, ..self }
    }
}

/// One mark's place in [`RibbonMesh::vertices`].
#[derive(Clone, Copy, Debug, PartialEq)]
struct Mark {
    start: f32,
    end: f32,
    color: [f32; 4],
    /// One past its last vertex.
    last: usize,
}

/// Part of a revealed ribbon, in painter order.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Piece {
    /// Whole marks: this range of [`RibbonMesh::vertices`].
    Whole(std::ops::Range<usize>),
    /// A mark cut at the drawn length: this range of the `cut` vertices
    /// [`RibbonMesh::revealed`] fills.
    Cut(std::ops::Range<usize>),
}

/// One compact bundle ribbon as sheet-space triangles (three vertices each)
/// in the CPU ribbon's painter order.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct RibbonMesh {
    vertices: Vec<RibbonVertex>,
    marks: Vec<Mark>,
    total: f32,
    /// The sheet route and its distances, to tessellate a cut dash.
    points: Vec<Vec2>,
    lengths: Vec<f32>,
    width: f32,
}

impl RibbonMesh {
    /// The ribbon of `styles` (straight RGBA and pattern per member) along
    /// the sheet polyline `points`.
    pub(super) fn new(points: &[Vec2], styles: &[([f32; 4], geo::WirePattern)], shape: RibbonShape) -> Self {
        let mut mesh = Self::default();
        let lengths = geo::distances(points);
        let total = lengths.last().copied().unwrap_or(0.);
        if points.len() < 2 || !(total.is_finite() && total > 0.) {
            return mesh;
        }
        mesh.total = total;
        mesh.width = shape.width;
        mesh.points = points.to_vec();
        mesh.lengths = lengths;
        let scale = geo::RibbonScale::new(total, styles.len(), shape.unit);
        let radii = scale.dot_radii(shape.width);
        let fill_options = FillOptions::default().with_tolerance(shape.tolerance);
        let (mut stroke, mut fill) = (StrokeTessellator::new(), FillTessellator::new());
        let mut buffers: VertexBuffers<[f32; 3], u32> = VertexBuffers::new();
        let mut vertices = Vec::new();
        for (color, start, end, dot) in scale.marks(styles) {
            if dot && shape.discs {
                let c = geo::at_distance(&mesh.points, &mesh.lengths, start);
                vertices.extend(disc_box(c, radii.x, start, color));
            } else if dot {
                buffers.vertices.clear();
                buffers.indices.clear();
                let built = dot_path(&mesh.points, &mesh.lengths, start, radii).is_some_and(|path| {
                    let mut out = BuffersBuilder::new(&mut buffers, |v: FillVertex| {
                        let p = v.position();
                        [p.x, p.y, start]
                    });
                    fill.tessellate_path(&path, &fill_options, &mut out).is_ok()
                });
                // A mark that fails to tessellate paints nothing, as its GPUI path would not build.
                if built {
                    vertices.extend(triangles(&buffers, color));
                }
            } else {
                mesh.stroke_span(&mut stroke, &mut buffers, start, end, color, &mut vertices);
            }
            let end = if dot { start } else { end };
            mesh.marks.push(Mark { start, end, color, last: vertices.len() });
        }
        mesh.vertices = vertices;
        mesh
    }

    /// Appends the stroke of `start..end` along the route to `out`, as the
    /// CPU ribbon strokes that span; nothing when it fails to tessellate.
    fn stroke_span(
        &self,
        stroke: &mut StrokeTessellator,
        buffers: &mut VertexBuffers<[f32; 3], u32>,
        start: f32,
        end: f32,
        color: [f32; 4],
        out: &mut Vec<RibbonVertex>,
    ) {
        buffers.vertices.clear();
        buffers.indices.clear();
        let path = span_path(&self.points, &self.lengths, start, end);
        let options = StrokeOptions::default().with_line_width(self.width);
        let built = {
            let mut sink = BuffersBuilder::new(&mut *buffers, |v: StrokeVertex| {
                let p = v.position();
                [p.x, p.y, start + v.advancement()]
            });
            stroke.tessellate_path(&path, &options, &mut sink).is_ok()
        };
        if built {
            out.extend(triangles(buffers, color));
        }
    }

    /// Every triangle vertex, in painter order.
    pub(super) fn vertices(&self) -> &[RibbonVertex] {
        &self.vertices
    }

    /// The wire's length in sheet units.
    #[cfg(test)]
    pub(super) fn total(&self) -> f32 {
        self.total
    }

    /// Each mark's triangle vertices, in painter order.
    #[cfg(test)]
    pub(super) fn mark_vertices(&self) -> impl Iterator<Item = &[RibbonVertex]> {
        let mut first = 0;
        self.marks.iter().map(move |mark| {
            let range = first..mark.last;
            first = mark.last;
            &self.vertices[range]
        })
    }

    /// The ribbon drawn from its output for `connected` of its length, as
    /// the CPU ribbon draws it: marks that start past the drawn length are
    /// left out, a dot shows whole once its center is drawn, and a dash that
    /// crosses the drawn length is stroked from its start to there, butt end
    /// and all. Its triangles are written to `cut` (cleared first).
    pub(super) fn revealed(&self, connected: f32, cut: &mut Vec<RibbonVertex>) -> Vec<Piece> {
        cut.clear();
        if connected >= 1. {
            return if self.vertices.is_empty() { Vec::new() } else { vec![Piece::Whole(0..self.vertices.len())] };
        }
        let drawn = self.total * connected.max(0.);
        let mut pieces: Vec<Piece> = Vec::new();
        let mut first = 0;
        for mark in &self.marks {
            let range = first..mark.last;
            first = mark.last;
            if mark.start > drawn || range.is_empty() {
                continue;
            }
            if mark.end <= drawn {
                match pieces.last_mut() {
                    Some(Piece::Whole(whole)) if whole.end == range.start => whole.end = range.end,
                    _ => pieces.push(Piece::Whole(range)),
                }
                continue;
            }
            let from = cut.len();
            let mut buffers = VertexBuffers::new();
            self.stroke_span(&mut StrokeTessellator::new(), &mut buffers, mark.start, drawn, mark.color, cut);
            if cut.len() > from {
                pieces.push(Piece::Cut(from..cut.len()));
            }
        }
        pieces
    }
}

/// The sheet polyline from `start` to `end` along `points`, as the CPU
/// ribbon's `MeasuredPath::stretch`: both ends and every corner between.
fn span_path(points: &[Vec2], lengths: &[f32], start: f32, end: f32) -> LyonPath {
    let first = lengths.partition_point(|&d| d <= start);
    let last = lengths.partition_point(|&d| d < end).max(first);
    let at = |d: f32| geo::at_distance(points, lengths, d);
    let mut path = LyonPath::builder();
    let p = at(start);
    path.begin(lyon_point(p.x, p.y));
    for p in points[first..last].iter().copied().chain(std::iter::once(at(end))) {
        path.line_to(lyon_point(p.x, p.y));
    }
    path.end(false);
    path.build()
}

/// The CPU ribbon's dot (`diagram::ribbon_dot`): an ellipse centered
/// `distance` along `points`, `radii.x` along its segment and `radii.y`
/// across, of four cubic quarter arcs. `None` on a degenerate segment.
fn dot_path(points: &[Vec2], lengths: &[f32], distance: f32, radii: Vec2) -> Option<LyonPath> {
    let i = lengths.partition_point(|&d| d < distance).max(1);
    let tangent = (*points.get(i)? - points[i - 1]).try_normalize()?;
    let center = geo::at_distance(points, lengths, distance);
    let along = tangent * radii.x;
    let across = tangent.perp() * radii.y;
    let p = |v: Vec2| {
        let q = center + v;
        lyon_point(q.x, q.y)
    };
    let mut path = LyonPath::builder();
    path.begin(p(along));
    // Cubic quarter arcs keep the cardinal points on both radii.
    let k = 0.552_284_8_f32;
    for (a, b) in [(along, across), (across, -along), (-along, -across), (-across, along)] {
        path.cubic_bezier_to(p(a + k * b), p(b + k * a), p(b));
    }
    path.end(true);
    Some(path.build())
}

/// A round dot's box (`center` ± `radius`) as two triangles that carry the
/// circle, as `diagram::disc` paints its GPUI quad.
fn disc_box(center: Vec2, radius: f32, distance: f32, color: [f32; 4]) -> [RibbonVertex; 6] {
    let disc = [center.x, center.y, radius, 1.];
    let v = |sx: f32, sy: f32| RibbonVertex {
        position: [center.x + sx * radius, center.y + sy * radius],
        distance,
        pad: 0.,
        color,
        disc,
    };
    [v(-1., -1.), v(1., -1.), v(-1., 1.), v(1., -1.), v(1., 1.), v(-1., 1.)]
}

/// Indexed lyon output as a triangle list of `color`.
fn triangles(buffers: &VertexBuffers<[f32; 3], u32>, color: [f32; 4]) -> impl Iterator<Item = RibbonVertex> + '_ {
    buffers.indices.iter().map(move |&i| {
        let [x, y, distance] = buffers.vertices[i as usize];
        RibbonVertex { position: [x, y], distance, pad: 0., color, disc: [0.; 4] }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use geo::WirePattern as Pattern;

    const BLUE: [f32; 4] = [0.56, 0.79, 1., 1.];
    const GREEN: [f32; 4] = [0.54, 0.87, 0.74, 1.];

    fn shape(width: f32) -> RibbonShape {
        RibbonShape { unit: 1., width, tolerance: 0.1, discs: false }
    }

    fn area(vertices: &[RibbonVertex]) -> f32 {
        vertices
            .chunks_exact(3)
            .map(|t| {
                let [a, b, c] = [t[0], t[1], t[2]].map(|v| Vec2::from(v.position));
                ((b - a).perp_dot(c - a) / 2.).abs()
            })
            .sum()
    }

    fn bounds(vertices: &[RibbonVertex]) -> [f32; 4] {
        vertices.iter().fold([f32::MAX, f32::MAX, f32::MIN, f32::MIN], |b, v| {
            [b[0].min(v.position[0]), b[1].min(v.position[1]), b[2].max(v.position[0]), b[3].max(v.position[1])]
        })
    }

    #[test]
    fn a_dashed_ribbon_keeps_each_dash_with_its_distance_and_color() {
        let points = [Vec2::ZERO, Vec2::new(320., 0.)];
        let mesh = RibbonMesh::new(&points, &[(BLUE, Pattern::Dashed)], shape(4.));
        // Ten 32-unit periods of two 10-unit dashes, 4 wide.
        assert_eq!(mesh.marks.len(), 20);
        assert!((area(mesh.vertices()) - 20. * 10. * 4.).abs() < 0.01);
        let mut first = 0;
        for mark in &mesh.marks {
            let triangles = &mesh.vertices[first..mark.last];
            first = mark.last;
            assert!(!triangles.is_empty());
            for v in triangles {
                assert!(v.distance >= mark.start - 1e-3 && v.distance <= mark.end + 1e-3, "{v:?} {mark:?}");
                assert!((v.distance - v.position[0]).abs() < 1e-3, "distance follows the wire");
                assert_eq!(v.color, BLUE);
            }
        }
    }

    #[test]
    fn members_keep_painter_order_and_dots_their_center_distance() {
        let points = [Vec2::ZERO, Vec2::new(64., 0.)];
        let styles = [(BLUE, Pattern::Solid), (GREEN, Pattern::Dotted)];
        let mesh = RibbonMesh::new(&points, &styles, shape(8.));
        let marks = geo::RibbonScale::new(64., 2, 1.).marks(&styles);
        assert_eq!(mesh.marks.iter().map(|m| m.start).collect::<Vec<_>>(), marks.iter().map(|m| m.1).collect::<Vec<_>>());
        let mut first = 0;
        for (mark, &(color, start, _, dot)) in mesh.marks.iter().zip(&marks) {
            for v in &mesh.vertices[first..mark.last] {
                assert_eq!(v.color, color);
                if dot {
                    assert_eq!(v.distance, start, "a dot shows whole once its center is drawn");
                }
            }
            first = mark.last;
        }
    }

    #[test]
    fn reveal_drops_later_marks_cuts_the_crossing_dash_and_keeps_whole_dots() {
        let points = [Vec2::ZERO, Vec2::new(320., 0.)];
        let mesh = RibbonMesh::new(&points, &[(BLUE, Pattern::Dashed)], shape(4.));
        let mut cut = Vec::new();
        // 101 of 320: dashes at 0, 16, ..., 96 (cut at 101); the dash at 112 is not drawn.
        let pieces = mesh.revealed(101. / 320., &mut cut);
        let whole = match &pieces[..] {
            [Piece::Whole(whole), Piece::Cut(part)] => {
                assert_eq!(part, &(0..cut.len()));
                whole.clone()
            }
            other => panic!("{other:?}"),
        };
        assert!((area(&mesh.vertices[whole]) - 6. * 10. * 4.).abs() < 0.01);
        assert!((area(&cut) - 5. * 4.).abs() < 0.01, "{}", area(&cut));
        let near = |a: [f32; 4], b: [f32; 4]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-3);
        assert!(near(bounds(&cut), [96., -2., 101., 2.]), "{:?}", bounds(&cut));
        assert!(cut.iter().all(|v| v.distance <= 101. + 1e-3));
        // Fully drawn is the whole mesh; nothing drawn is nothing.
        assert_eq!(mesh.revealed(1., &mut cut), [Piece::Whole(0..mesh.vertices.len())]);
        let none = mesh.revealed(0., &mut cut);
        assert!(none.iter().all(|piece| matches!(piece, Piece::Cut(_))), "{none:?}");
        assert!(area(&cut) < 1e-4, "the first dash starts at 0 and is cut to nothing");

        let dots = RibbonMesh::new(&points, &[(GREEN, Pattern::Dotted)], shape(16.));
        // Dots at 4, 12, 20, ...: 13 has two whole dots, the one at 20 waits.
        let pieces = dots.revealed(13. / 320., &mut cut);
        assert!(cut.is_empty());
        let [Piece::Whole(whole)] = &pieces[..] else { panic!("{pieces:?}") };
        assert_eq!(whole.end, dots.marks[1].last);
    }

    /// A dash across a tight U-turn keeps both legs: its triangles overlap
    /// where the legs meet, as the CPU stroke's do, and its distance still
    /// runs along the wire, so a cut stays on the first leg.
    #[test]
    fn a_tight_u_turn_keeps_both_legs_and_cuts_along_the_wire() {
        let points = [Vec2::ZERO, Vec2::new(10., 0.), Vec2::new(10., 2.), Vec2::new(0., 2.)];
        let mesh = RibbonMesh::new(&points, &[(BLUE, Pattern::Solid)], shape(4.));
        assert_eq!(mesh.marks.len(), 1);
        let b = bounds(mesh.vertices());
        assert!(b[0] <= -1e-3 + 0.01 && b[1] <= -2. + 0.01 && b[3] >= 4. - 0.01, "{b:?}");
        let mut cut = Vec::new();
        mesh.revealed(5. / 22., &mut cut);
        let c = bounds(&cut);
        // A butt end at exactly 5: the corner's miter tip is not cut along.
        let near = |a: [f32; 4], b: [f32; 4]| a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-3);
        assert!(near(c, [0., -2., 5., 2.]), "only the first leg up to 5: {c:?}");
        assert!((area(&cut) - 5. * 4.).abs() < 1e-3);
    }

    #[test]
    fn shapes_scale_with_the_sheet() {
        let s = RibbonShape::at_scale(0.5, 4., 0.25).unwrap();
        assert_eq!((s.unit, s.width), (2., 16.));
        assert!((s.tolerance - 0.4).abs() < 1e-6);
        assert!(RibbonShape::at_scale(0.5, 4., 0.).is_none());
        assert!(RibbonMesh::new(&[Vec2::ZERO], &[(BLUE, Pattern::Solid)], shape(4.)).vertices().is_empty());
        assert!(!s.discs && s.with_discs(true).discs);
    }

    /// Round dots are boxes carrying their circle, for the pass to shade as
    /// GPUI's quads; they reveal whole by their center like filled dots.
    #[test]
    fn round_dots_are_boxes_around_their_circle() {
        let points = [Vec2::ZERO, Vec2::new(64., 0.)];
        let mesh = RibbonMesh::new(&points, &[(GREEN, Pattern::Dotted)], shape(8.).with_discs(true));
        // Dots at 4, 12, ..., 60; 8 wide at unit 1: round, radius 2.5.
        assert_eq!(mesh.marks.len(), 8);
        for (k, dot) in mesh.mark_vertices().enumerate() {
            let x = 4. + 8. * k as f32;
            assert_eq!(dot.len(), 6);
            assert!((area(dot) - 25.).abs() < 1e-3);
            assert_eq!(bounds(dot), [x - 2.5, -2.5, x + 2.5, 2.5]);
            assert!(dot.iter().all(|v| v.disc == [x, 0., 2.5, 1.] && v.distance == x && v.color == GREEN));
        }
        assert!(RibbonMesh::new(&points, &[(GREEN, Pattern::Dotted)], shape(8.)).vertices().iter().all(|v| v.disc == [0.; 4]));
        let mut cut = Vec::new();
        let [Piece::Whole(whole)] = &mesh.revealed(13. / 64., &mut cut)[..] else { panic!() };
        assert_eq!(whole, &(0..12));
    }
}
