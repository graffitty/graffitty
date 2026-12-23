# Graph editing and transport contracts

Validate graph wiring, reroutes, mute/cut, undo/redo, direction-aware curves, delivery animations and graph read permissions.

Run from the repository root:

```sh
mise run gpui:e2e agent-graph/graph
```

## Graph editing

Require create/reconnect/preview, reroute, cut/mute, undo/redo, selection, permission
changes, geometry cache and terminal-key preservation checks to pass.

## Wire geometry and animation

Check both directions, reroute tangents, feedback clearance and the queued/sent/failed
animation lifecycle. Look at the video for smoothness.

Every visible port must stay within 1 px of its pane on every frame of eased
mouse-wheel, pinch and direct zoom; a port that trails the camera by one frame fails.

A newly pressed dashed output with zero drag distance must draw without an
empty-multiline error. On touch UI, drag a compact output bundle to an input, choose the
named output from the shared touch menu, and verify the resulting edge uses that exact
port. Repeat with touch controls. A projected 200px pane at quarter zoom
must expose five separate outputs with non-overlapping 44px touch targets; mouse targets
keep at least 28px spacing. An 80px pane must compact. Verify wire endpoints, unchanged
graph data, and route-cache reuse as the expanded ports spread during zoom.

## Graph authority

Check read permissions, file references, completion deduplication and
disconnect/reconnect. The nodes are shells with made-up identities: no agent runs
here. Real agents are in the other cases of this suite.

## Result

The run's report has its checks, video and logs. A delivered message shows the transport
works, not that an agent answered.
