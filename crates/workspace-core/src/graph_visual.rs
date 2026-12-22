// SPDX-License-Identifier: GPL-2.0-or-later
//! Reroute topology of [`GraphVisual`]: visual-only waypoints on the server's
//! wires. Godot (through its extension) and GPUI edit routes only here.
//!
//! Adapted from Blender node_add.cc and node_relationships.cc (see
//! docs/developers/automation-and-extensions/blender-node-links.md).
use crate::tiling::{GraphVisual, Reroute};
use graffitty_protocol::graph::{Edge, socket};
use std::collections::BTreeSet;

/// One drawn hop between two sockets or reroutes, with every wire through it.
#[derive(Clone, Debug, PartialEq)]
pub struct Segment {
    pub from: String,
    pub to: String,
    pub edges: Vec<String>,
    /// Every wire through it is paused.
    pub muted: bool,
}

/// Where a cut gesture crossed a segment, in workspace coordinates.
#[derive(Clone, Debug, PartialEq)]
pub struct Cut {
    pub segment: Segment,
    pub position: [f32; 2],
}

/// A wire's output or input socket id.
pub fn endpoint(edge: &Edge, output: bool) -> String {
    if output {
        socket(&edge.from, &edge.from_port)
    } else {
        socket(&edge.to, &edge.to_port)
    }
}

/// A new reroute id. Random, so concurrent editors never collide.
pub fn new_reroute_id() -> String {
    format!("reroute:{}", uuid::Uuid::new_v4().simple())
}

impl GraphVisual {
    /// Unique segments in first-seen order. A stem shared by several wires
    /// is one segment, muted only when every wire through it is.
    pub fn segments(&self, edges: &[Edge]) -> Vec<Segment> {
        let mut unique: Vec<Segment> = Vec::new();
        for edge in edges {
            let key = edge.key();
            let mut chain = vec![endpoint(edge, true)];
            chain.extend(self.routes.get(&key).into_iter().flatten()
                .filter(|id| self.reroutes.contains_key(*id)).cloned());
            chain.push(endpoint(edge, false));
            for pair in chain.windows(2) {
                let index = match unique.iter().position(|s| s.from == pair[0] && s.to == pair[1]) {
                    Some(i) => i,
                    None => {
                        unique.push(Segment { from: pair[0].clone(), to: pair[1].clone(), edges: vec![], muted: true });
                        unique.len() - 1
                    }
                };
                let segment = &mut unique[index];
                segment.edges.push(key.clone());
                segment.muted &= edge.muted;
            }
        }
        unique
    }

    /// Drop routes of wires that are gone and route entries naming missing
    /// reroutes, then reroutes no route uses. Returns whether anything changed.
    pub fn prune(&mut self, live: impl Fn(&str) -> bool) -> bool {
        let mut changed = false;
        let reroutes = &self.reroutes;
        self.routes.retain(|key, route| {
            if !live(key) {
                changed = true;
                return false;
            }
            let before = route.len();
            route.retain(|id| reroutes.contains_key(id));
            changed |= route.len() != before;
            true
        });
        let used: BTreeSet<&String> = self.routes.values().flatten().collect();
        let before = self.reroutes.len();
        self.reroutes.retain(|id, _| used.contains(id));
        changed || before != self.reroutes.len()
    }

    /// [`Self::prune`] against the current wires.
    pub fn prune_to(&mut self, edges: &[Edge]) -> bool {
        let keys: BTreeSet<String> = edges.iter().map(Edge::key).collect();
        self.prune(|key| keys.contains(key))
    }

    /// Remove a reroute; its wires keep their connections.
    pub fn remove_reroute(&mut self, id: &str) -> bool {
        for route in self.routes.values_mut() {
            route.retain(|r| r != id);
        }
        self.reroutes.remove(id).is_some()
    }

    /// A cut on a node's output stem applies to each wire from that output on
    /// its own. Blender's `insert_cuts` then adds one reroute per source at
    /// the mean crossing. Returns the new reroutes in source order.
    pub fn insert_reroutes(&mut self, edges: &[Edge], cuts: &[Cut]) -> Vec<String> {
        let mut directed: Vec<Cut> = Vec::new();
        for hit in cuts {
            let mut forward = hit.clone();
            forward.segment.edges.clear();
            for key in &hit.segment.edges {
                let Some(edge) = edges.iter().find(|e| e.key() == *key) else { continue };
                if !self.reroutes.contains_key(&hit.segment.from) && endpoint(edge, true) != hit.segment.from {
                    directed.push(Cut {
                        segment: Segment {
                            from: endpoint(edge, true),
                            to: endpoint(edge, false),
                            edges: vec![key.clone()],
                            muted: edge.muted,
                        },
                        position: hit.position,
                    });
                } else {
                    forward.segment.edges.push(key.clone());
                }
            }
            if !forward.segment.edges.is_empty() {
                directed.push(forward);
            }
        }
        self.insert_cuts(&directed)
    }

    fn insert_cuts(&mut self, cuts: &[Cut]) -> Vec<String> {
        let mut sources: Vec<(&str, Vec<&Cut>)> = Vec::new();
        for cut in cuts {
            match sources.iter_mut().find(|(from, _)| *from == cut.segment.from) {
                Some((_, group)) => group.push(cut),
                None => sources.push((&cut.segment.from, vec![cut])),
            }
        }
        let mut inserted = Vec::new();
        for (source, group) in sources {
            let mut position = [0., 0.];
            let mut keys: Vec<&String> = Vec::new();
            for cut in &group {
                position[0] += cut.position[0];
                position[1] += cut.position[1];
                for key in &cut.segment.edges {
                    if !keys.contains(&key) {
                        keys.push(key);
                    }
                }
            }
            position = [position[0] / group.len() as f32, position[1] / group.len() as f32];
            let id = new_reroute_id();
            let after_reroute = self.reroutes.contains_key(source);
            self.reroutes.insert(id.clone(), Reroute { position });
            for key in keys {
                let route = self.routes.entry(key.clone()).or_default();
                let index = if after_reroute {
                    route.iter().position(|r| r == source).map_or(0, |i| i + 1)
                } else {
                    0
                };
                route.insert(index, id.clone());
            }
            inserted.push(id);
        }
        inserted
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edge(from: &str, port: &str, to: &str) -> Edge {
        Edge { from: from.into(), from_port: port.into(), to: to.into(), ..Default::default() }
    }

    fn reroute(x: f32) -> Reroute {
        Reroute { position: [x, 0.] }
    }

    #[test]
    fn separate_outputs_keep_distinct_stems_to_the_same_input() {
        let edges = [edge("t1", "yes", "t2"), edge("t1", "no", "t2")];
        let segments = GraphVisual::default().segments(&edges);
        assert_eq!(segments.len(), 2);
        for edge in &edges {
            let stem = segments.iter().find(|s| s.from == format!("t1/{}", edge.from_port)).unwrap();
            assert_eq!(stem.to, "t2");
            assert_eq!(stem.edges, vec![edge.key()]);
        }
    }

    #[test]
    fn shared_stems_are_one_segment_and_muted_only_when_every_wire_is() {
        let mut edges = vec![edge("t1", "send", "t2"), edge("t1", "send", "t3")];
        edges[0].muted = true;
        let mut visual = GraphVisual::default();
        visual.reroutes.insert("r".into(), reroute(0.));
        for e in &edges {
            visual.routes.insert(e.key(), vec!["r".into()]);
        }
        let segments = visual.segments(&edges);
        assert_eq!(segments.len(), 3);
        assert_eq!((segments[0].from.as_str(), segments[0].to.as_str()), ("t1/send", "r"));
        assert_eq!(segments[0].edges, vec![edges[0].key(), edges[1].key()]);
        assert!(!segments[0].muted);
        assert!(segments[1].muted);
    }

    #[test]
    fn a_cut_across_a_shared_stem_adds_one_reroute_to_every_wire() {
        let edges = vec![edge("t1", "send", "t2"), edge("t1", "send", "t3"), edge("t1", "send", "t4")];
        let mut visual = GraphVisual::default();
        // One gesture crosses all three wires leaving the same output socket.
        let cuts: Vec<Cut> = visual.segments(&edges).into_iter().zip(1..)
            .map(|(segment, n)| Cut { segment, position: [2. * n as f32, 4. * n as f32] })
            .collect();
        let ids = visual.insert_reroutes(&edges, &cuts);
        assert_eq!(ids.len(), 1);
        assert!(ids[0].starts_with("reroute:"));
        assert_eq!(visual.reroutes[&ids[0]].position, [4., 8.]);
        for e in &edges {
            assert_eq!(visual.routes[&e.key()], vec![ids[0].clone()]);
        }
    }

    #[test]
    fn a_cut_after_a_reroute_lands_after_it() {
        let edges = vec![edge("t1", "send", "t2")];
        let mut visual = GraphVisual::default();
        visual.reroutes.insert("a".into(), reroute(0.));
        visual.routes.insert(edges[0].key(), vec!["a".into()]);
        let tail = visual.segments(&edges).remove(1);
        assert_eq!(tail.from, "a");
        let ids = visual.insert_reroutes(&edges, &[Cut { segment: tail, position: [5., 0.] }]);
        assert_eq!(visual.routes[&edges[0].key()], vec!["a".to_string(), ids[0].clone()]);
    }

    #[test]
    fn prune_drops_routes_of_removed_wires_and_only_unused_reroutes() {
        let edges = vec![edge("t1", "send", "t2"), edge("t1", "send", "t3")];
        let mut visual = GraphVisual::default();
        for id in ["shared", "own", "orphan"] {
            visual.reroutes.insert(id.into(), reroute(0.));
        }
        visual.routes.insert(edges[0].key(), vec!["shared".into(), "own".into()]);
        visual.routes.insert(edges[1].key(), vec!["missing".into(), "shared".into()]);
        visual.routes.insert("t9>t8".into(), vec!["own".into()]);
        assert!(visual.prune_to(&edges[1..]));
        assert_eq!(visual.routes.keys().collect::<Vec<_>>(), vec![&edges[1].key()]);
        assert_eq!(visual.routes[&edges[1].key()], vec!["shared".to_string()], "dangling entries go");
        assert_eq!(visual.reroutes.keys().collect::<Vec<_>>(), vec!["shared"]);
        assert!(visual.validate().is_ok());
        assert!(!visual.prune_to(&edges[1..]), "a pruned visual is stable");
    }

    #[test]
    fn removing_a_reroute_keeps_the_wire_and_its_other_reroutes() {
        let edges = vec![edge("t1", "", "t2")];
        let mut visual = GraphVisual::default();
        visual.reroutes.insert("a".into(), reroute(0.));
        visual.reroutes.insert("b".into(), reroute(1.));
        visual.routes.insert(edges[0].key(), vec!["a".into(), "b".into()]);
        assert!(visual.remove_reroute("a"));
        assert!(!visual.remove_reroute("a"));
        assert_eq!(visual.routes[&edges[0].key()], vec!["b".to_string()]);
        assert!(visual.validate().is_ok());
    }

    #[test]
    fn dangling_route_entries_are_skipped_without_breaking_neighbors() {
        let edges = vec![edge("t1", "send", "t2")];
        let mut visual = GraphVisual::default();
        visual.reroutes.insert("keep".into(), reroute(1.));
        visual.routes.insert(edges[0].key(), vec!["gone".into(), "keep".into()]);
        let hops: Vec<_> = visual.segments(&edges).into_iter().map(|s| (s.from, s.to)).collect();
        assert_eq!(hops, vec![("t1/send".into(), "keep".into()), ("keep".into(), "t2".into())]);
    }

    #[test]
    fn the_serialized_visual_has_only_routes_and_reroutes() {
        let edges = vec![edge("t1", "send", "t2")];
        let mut visual = GraphVisual::default();
        let stem = visual.segments(&edges).remove(0);
        visual.insert_reroutes(&edges, &[Cut { segment: stem, position: [1., 2.] }]);
        let json = serde_json::to_value(&visual).unwrap();
        let keys: BTreeSet<&str> = json.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, BTreeSet::from(["reroutes", "routes"]));
    }
}
