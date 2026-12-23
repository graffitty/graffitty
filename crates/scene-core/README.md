# Shared scene and interaction core

This crate owns deterministic algorithms and state. It depends on Rust data and
math libraries, not windowing or a renderer. `glam` is re-exported so
adapters use the same vector version. UI entities stay outside the
core; pane IDs are opaque strings and time is supplied explicitly by the caller.

| Module | Owns | Frontend supplies |
| --- | --- | --- |
| `camera_motion` | Flight clocks, interpolation, reversal, retargeting and derivatives | Displayed/destination `Frame`, elapsed time, route points |
| `typing_camera` | Framing, pan, zoom and lean math | Pane geometry, cursor and effect parameters |
| `graph_geometry` | Curves, arrows, feedback routes and endpoint deformation | Socket positions and resting route geometry |
| `navigation` | Owned graph and weighted shortest paths with a fixed equal-cost expansion order | Adjacency once on load, positions when changed, node IDs per query |
| `pane_physics` | Ordered spatial index, contacts, momentum and sleeping | Rectangles, movable/stashed membership and reachability constraint |
| `touch` | Contact ownership, grace periods, pointer/pinch/scroll recognition and fling integration | Contact events and monotonic milliseconds |

GPUI holds these core objects and applies the returned frames, rectangles and
semantic actions through its renderer. There is no fallback path.
The camera has f64 `*_seconds` APIs, so converting a deadline to f32 cannot leave
a flight moving for an extra frame.

## Frozen behavior and tests

Run `cargo test -p graffitty-scene-core`.

Pane insertion order, routing ties, gesture cancellation and camera derivatives
are observable, so frozen traces pin them in
`crates/scene-core/tests/fixtures/scene_core.json`. They cover routed reversals
and resize, framing, graph curves and arrows, collision chains, weighted paths
(including ties), touch transitions and momentum. Numbers may differ by 0.002 plus
0.002% of their size; discrete state and array shapes must match exactly.

Do not regenerate the fixture from the code under test to make a failure pass.
