//! Reroute drawing geometry. Topology (segments, cuts, pruning, ids) lives in
//! `graffitty_workspace_core::graph_visual`, shared with Godot's extension.
use graffitty_scene_core::glam;
pub(crate) use graffitty_workspace_core::graph_visual::{Cut, Segment, endpoint};

/// Godot's `reroute_direction`: the mean of the reroute's incoming and
/// outgoing hops over every unique segment, so a shared stem leaves its
/// reroute once for all its branches. `position` places a socket or reroute.
pub(crate) fn reroute_direction(
    id: &str,
    segments: &[Segment],
    position: impl Fn(&str, bool) -> Option<glam::Vec2>,
) -> glam::Vec2 {
    use glam::Vec2;
    let Some(at) = position(id, true) else { return Vec2::X };
    let (mut incoming, mut outgoing) = (Vec2::ZERO, Vec2::ZERO);
    for segment in segments {
        if segment.to == id && let Some(from) = position(&segment.from, true) {
            incoming += (at - from).normalize_or_zero();
        }
        if segment.from == id && let Some(to) = position(&segment.to, false) {
            outgoing += (to - at).normalize_or_zero();
        }
    }
    let mut direction = incoming.normalize_or_zero() + outgoing.normalize_or_zero();
    if direction.length_squared() < 0.000001 {
        direction = if outgoing != Vec2::ZERO { outgoing } else { incoming };
    }
    if direction == Vec2::ZERO { Vec2::X } else { direction.normalize() }
}

/// Shared offscreen link dim factor (`graffitty_scene_core::graph_geometry::segment_dim`).
pub(crate) use graffitty_scene_core::graph_geometry::segment_dim;

#[cfg(test)]
mod tests {
    use super::*;
    use graffitty_protocol::graph::Edge;
    use graffitty_workspace_core::tiling::{GraphVisual, Reroute};

    fn edge(from: &str, port: &str, to: &str) -> Edge {
        Edge { from: from.into(), from_port: port.into(), to: to.into(), to_port: "in".into(), ..Default::default() }
    }

    #[test]
    fn dangling_reroutes_preserve_live_neighbors_and_tangents() {
        use glam::Vec2;
        let edges = [edge("t1", "send", "t2")];
        let mut visual = GraphVisual::default();
        visual.reroutes.insert("keep".into(), Reroute { position: [1., 0.] });
        visual.routes.insert(edges[0].key(), vec!["gone".into(), "keep".into(), "missing".into()]);
        let hops = visual.segments(&edges);
        let tangent = reroute_direction("keep", &hops, |id, _| match id {
            "t1/send" => Some(Vec2::ZERO),
            "keep" => Some(Vec2::X),
            "t2/in" => Some(Vec2::ONE),
            _ => None,
        });
        assert!(tangent.abs_diff_eq(Vec2::ONE.normalize(), 1e-6));
    }

    #[test]
    fn a_shared_reroute_leaves_once_and_offscreen_segments_dim() {
        let shared = vec![edge("t1", "send", "t2"), edge("t1", "send", "t3")];
        let mut visual = GraphVisual::default();
        visual.reroutes.insert("r".into(), Reroute { position: [0., 0.] });
        visual.routes.insert(shared[0].key(), vec!["r".into()]);
        visual.routes.insert(shared[1].key(), vec!["r".into()]);
        let place = |id: &str, _: bool| Some(match id {
            "r" => glam::Vec2::ZERO,
            "t1/send" => glam::Vec2::new(-10., 0.),
            "t2/in" => glam::Vec2::new(10., 10.),
            "t3/in" => glam::Vec2::new(10., -10.),
            _ => glam::Vec2::new(20., 0.),
        });
        assert_eq!(reroute_direction("r", &visual.segments(&shared), place), glam::Vec2::X);
        let viewport = glam::Vec2::new(1000., 800.);
        assert_eq!(segment_dim(glam::Vec2::new(0., 0.), glam::Vec2::new(-100., 0.), viewport), 1.);
        assert!((segment_dim(glam::Vec2::new(-50., 0.), glam::Vec2::new(-100., 0.), viewport) - 0.5).abs() < 1e-6);
        assert_eq!(segment_dim(glam::Vec2::new(-200., 0.), glam::Vec2::new(-400., 0.), viewport), 0.05);
        assert_eq!(segment_dim(glam::Vec2::new(-500., 0.), glam::Vec2::new(40., 0.), viewport), 1.);
    }
}
