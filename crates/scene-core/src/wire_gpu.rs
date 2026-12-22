//! Five RGBA32F texels per stroke, also used as instanced vertex attributes.
use crate::graph_geometry::{Control, evaluate};
use glam::Vec2;

pub type Stroke = [[f32; 4]; 5];

/// Preserve sampled compound routes exactly. A single cubic uses one instance.
/// Distances are sheet units, independent of camera position and zoom.
pub fn pack(
    path: &[Vec2],
    cubic: Option<Control>,
    color: [f32; 4],
    width: f32,
    pattern: u8,
) -> Vec<Stroke> {
    let mut out = Vec::new();
    let mut start = 0.;
    let mut add = |c: Control, arc: [f32; 5]| {
        let [a, b, d, e] = c;
        if arc[4] > 0. && arc[4].is_finite() {
            out.push([
                [a.x, a.y, b.x, b.y],
                [d.x, d.y, e.x, e.y],
                color,
                [width, pattern as f32, start, arc[4]],
                [arc[0], arc[1], arc[2], arc[3]],
            ]);
            start += arc[4];
        }
    };
    // A horizontal automatic curve has a nonuniform parameterization even
    // though its geometry is straight. Use actual distance along that line.
    let straight =
        cubic.filter(|c| c.iter().all(|p| p.y == c[0].y) && c.windows(2).all(|w| w[0].x <= w[1].x));
    let line;
    let path = if let Some(c) = straight {
        line = [c[0], c[3]];
        &line[..]
    } else {
        path
    };
    if let Some(c) = cubic.filter(|_| straight.is_none()) {
        let mut prev = c[0];
        let mut length = 0.;
        let mut arc = [0.; 5];
        for i in 1..=30 {
            let p = evaluate(c, i as f32 / 30.);
            length += p.distance(prev);
            prev = p;
            if i % 6 == 0 {
                arc[i / 6 - 1] = length;
            }
        }
        add(c, arc);
    } else {
        // Negative length selects the four-vertex strip. Store shared miter
        // normals in the arc slots so adjacent segments meet at the same edge.
        let mut segments = path
            .windows(2)
            .filter_map(|p| {
                let delta = p[1] - p[0];
                let len = delta.length();
                (len > 0. && len.is_finite()).then(|| (p[0], p[1], len, delta.perp() / len))
            })
            .peekable();
        let mut previous = None;
        while let Some((a, b, len, normal)) = segments.next() {
            let start_normal = previous.unwrap_or(normal);
            let end_normal = segments.peek().map_or(normal, |&(_, _, _, next)| {
                let sum = normal + next;
                if sum.length_squared() < 0.00001 {
                    normal
                } else {
                    (sum / (1. + normal.dot(next))).clamp_length_max(3.)
                }
            });
            out.push([
                [a.x, a.y, a.x, a.y],
                [b.x, b.y, b.x, b.y],
                color,
                [width, pattern as f32, start, -len],
                [start_normal.x, start_normal.y, end_normal.x, end_normal.y],
            ]);
            previous = Some(end_normal);
            start += len;
        }
    }
    out
}

#[test]
fn continuous_phase_and_cubic_layout() {
    let path = [Vec2::ZERO, Vec2::X, Vec2::X, Vec2::ONE];
    let lines = pack(&path, None, [1.; 4], 1.5, 2);
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[1][3], [1.5, 2., 1., -1.]);
    assert_eq!(lines[0][4][2..], lines[1][4][..2]);
    assert_eq!(lines[0][4][2..], [-1., 1.]);
    let c = crate::graph_geometry::arrival_controls(path[0], path[3]);
    let curve = pack(&path, Some(c), [1.; 4], 1.5, 1);
    assert_eq!(curve.len(), 1);
    assert!(curve[0][4].windows(2).all(|v| v[0] < v[1]));
    assert!(curve[0][4][3] < curve[0][3][3]);
}

#[test]
fn horizontal_dashes_use_the_actual_distance() {
    let c = crate::graph_geometry::arrival_controls(Vec2::ZERO, Vec2::new(1000., 0.));
    let records = pack(&[], Some(c), [1.; 4], 1.5, 1);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0][3][3], -1000.);
    assert_eq!(records[0][4], [0., 1., 0., 1.]);
}
