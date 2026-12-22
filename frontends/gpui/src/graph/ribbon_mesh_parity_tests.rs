//! The GPU ribbon mesh (`graph::ribbon_mesh`) against the CPU ribbon
//! (`paint_ribbon`'s runs and paths): the same triangles in the same place
//! and order, fully and partly drawn.

// Not `super::*`: that brings in gpui's `test` macro.
use super::{
    MeasuredPath, PathBuilder, Pattern, Pos, RIBBON_DOT_VERTICES, RIBBON_RUN_VERTICES, Rgba, Vec2, geo, point, rgb,
    ribbon_dot, ribbon_run_shapes, ribbon_runs, ribbon_stroke_vertices,
};
use crate::graph::ribbon_mesh::{Piece, RibbonMesh, RibbonShape, RibbonVertex};

const ORIGIN: [f32; 2] = [-40., 25.];

fn screen(sheet: &[Vec2], scale: f32) -> Vec<Pos> {
    sheet.iter().map(|p| point((p.x - ORIGIN[0]) * scale, (p.y - ORIGIN[1]) * scale)).collect()
}

fn on_screen(v: &RibbonVertex, scale: f32) -> [f32; 2] {
    [(v.position[0] - ORIGIN[0]) * scale, (v.position[1] - ORIGIN[1]) * scale]
}

fn straight(color: Rgba) -> [f32; 4] {
    [color.r, color.g, color.b, color.a]
}

/// The CPU ribbon's triangles (screen points, three per triangle) for its
/// stroke runs and its dot runs, drawn up to `connected`.
fn cpu_triangles(points: &[Pos], styles: &[(Rgba, Pattern)], unit: f32, width: f32, connected: f32) -> (Vec<[f32; 2]>, Vec<[f32; 2]>) {
    let path = MeasuredPath::new(points);
    let scale = geo::RibbonScale::new(path.total(), styles.len(), unit);
    let radii = scale.dot_radii(width);
    let drawn = path.total() * connected.min(1.);
    let weight = |dot: bool, start: f32, end: f32| {
        if dot { RIBBON_DOT_VERTICES } else { ribbon_stroke_vertices(path.stretch(start, end).count()) }
    };
    let (mut strokes, mut dots) = (Vec::new(), Vec::new());
    for run in ribbon_runs(&scale.marks(styles), drawn, RIBBON_RUN_VERTICES, weight) {
        let out = if run.dot { &mut dots } else { &mut strokes };
        ribbon_run_shapes(&run, Default::default(), &path, width, radii, |shape| {
            out.extend(shape.vertices.iter().map(|v| [f32::from(v.xy_position.x), f32::from(v.xy_position.y)]));
        });
    }
    (strokes, dots)
}

fn area(triangles: &[[f32; 2]]) -> f32 {
    triangles
        .chunks_exact(3)
        .map(|t| {
            let [a, b, c] = [t[0], t[1], t[2]].map(Vec2::from);
            ((b - a).perp_dot(c - a) / 2.).abs()
        })
        .sum()
}

fn assert_same(gpu: &[[f32; 2]], cpu: &[[f32; 2]], what: &str) {
    assert_eq!(gpu.len(), cpu.len(), "{what}: vertex count");
    for (i, (g, c)) in gpu.iter().zip(cpu).enumerate() {
        assert!((g[0] - c[0]).abs() < 2e-3 && (g[1] - c[1]).abs() < 2e-3, "{what}: vertex {i}: gpu {g:?} cpu {c:?}");
    }
}

/// A route with a diagonal, right-angle corners and a tight U-turn whose
/// legs are closer than the ribbon is wide.
fn route() -> Vec<Vec2> {
    [[0., 0.], [180., 0.], [260., 80.], [260., 200.], [120., 200.], [120., 206.], [300., 206.]]
        .map(Vec2::from)
        .to_vec()
}

#[test]
fn gpu_ribbon_strokes_are_the_cpu_ribbon_s_triangles_at_every_zoom() {
    let styles = [(rgb(0x8ecaff), Pattern::Dashed), (rgb(0x7bd88f), Pattern::Solid), (rgb(0x89ddbd), Pattern::Dashed)];
    let colors = styles.map(|(color, pattern)| (straight(color), pattern));
    let sheet = route();
    for scale in [0.36_f32, 0.45, 1., 2.5] {
        let unit = scale.max(0.5);
        let width = 8. * unit;
        let mesh = RibbonMesh::new(&sheet, &colors, RibbonShape::at_scale(unit, width, scale).unwrap());
        let gpu: Vec<_> = mesh.vertices().iter().map(|v| on_screen(v, scale)).collect();
        let (cpu, dots) = cpu_triangles(&screen(&sheet, scale), &styles, unit, width, 1.);
        assert!(dots.is_empty());
        assert_same(&gpu, &cpu, &format!("zoom {scale}"));
        // Painter order and colors: each mark's triangles carry its member's color.
        let marks = geo::RibbonScale::new(mesh.total(), styles.len(), unit / scale).marks(&colors);
        for (triangles, &(color, ..)) in mesh.mark_vertices().zip(&marks) {
            assert!(triangles.iter().all(|v| v.color == color));
        }
    }
}

#[test]
fn gpu_ribbon_dots_are_the_cpu_ribbon_s_dots() {
    let styles = [(rgb(0x89ddbd), Pattern::Dotted), (rgb(0x8ecaff), Pattern::Dashed)];
    let colors = styles.map(|(color, pattern)| (straight(color), pattern));
    let sheet = route();
    let scale = 0.36;
    // Half-unit texels: 1.25 along, 2.5 across an 8-wide ribbon.
    let (unit, width) = (0.5, 8.);
    let mesh = RibbonMesh::new(&sheet, &colors, RibbonShape::at_scale(unit, width, scale).unwrap());
    let points = screen(&sheet, scale);
    let path = MeasuredPath::new(&points);
    let ribbon = geo::RibbonScale::new(path.total(), styles.len(), unit);
    let radii = ribbon.dot_radii(width);
    assert_ne!(radii.x, radii.y, "elliptic dots");
    let mut checked = 0;
    for (triangles, (_, start, _, dot)) in mesh.mark_vertices().zip(ribbon.marks(&styles)) {
        if !dot {
            continue;
        }
        // Each dot alone, as GPUI tessellates a dot path at this zoom.
        let mut one = PathBuilder::fill();
        assert!(ribbon_dot(&mut one, Default::default(), &path, start, radii));
        let cpu: Vec<_> = one.build().unwrap().vertices.iter().map(|v| [f32::from(v.xy_position.x), f32::from(v.xy_position.y)]).collect();
        let gpu: Vec<_> = triangles.iter().map(|v| on_screen(v, scale)).collect();
        assert_same(&gpu, &cpu, &format!("dot at {start}"));
        checked += 1;
    }
    assert!(checked > 20, "{checked}");
}

#[test]
fn a_partly_drawn_gpu_ribbon_is_what_the_cpu_ribbon_draws() {
    let styles = [(rgb(0x8ecaff), Pattern::Dashed), (rgb(0x7bd88f), Pattern::Solid)];
    let colors = styles.map(|(color, pattern)| (straight(color), pattern));
    let sheet = route();
    let scale = 0.45;
    let (unit, width) = (0.5, 4.);
    let mesh = RibbonMesh::new(&sheet, &colors, RibbonShape::at_scale(unit, width, scale).unwrap());
    let mut cut = Vec::new();
    // Just before the first corner (180 along): the crossing mark ends
    // inside the corner's miter, which must not reach past the drawn length.
    let corner = (180. - 0.5) / mesh.total();
    for connected in [0.05, 0.3, 0.5, 0.77, 0.999, corner] {
        let mut gpu = Vec::new();
        for piece in mesh.revealed(connected, &mut cut) {
            let part = match piece {
                Piece::Whole(range) => &mesh.vertices()[range],
                Piece::Cut(range) => &cut[range],
            };
            gpu.extend(part.iter().map(|v| on_screen(v, scale)));
        }
        let (cpu, _) = cpu_triangles(&screen(&sheet, scale), &styles, unit, width, connected);
        // The dash crossing the drawn length is stroked to there, as the CPU trims it.
        assert_same(&gpu, &cpu, &format!("connected {connected}"));
        assert!(area(&gpu) > 0.);
    }
}
