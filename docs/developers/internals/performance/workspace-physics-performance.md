# Workspace physics measurements

Recorded on an M1 Max as one-core CPU estimates.

## Current local-collision solver

A persistent512 px grid propagates contact chains; no browser springs/global attraction.
Idle disables physics callbacks until an edit. Sparse runs move one anchor against
one neighbor (others1000 px apart); dense runs overlap panes and move an anchor.
At128 panes, dense work averaged2272 pair checks/step.

| Panes | Sparse local drag, solver CPU | Dense cluster, solver CPU |
|---|---:|---:|
| 4 | 0.09% of one core | 0.15% |
| 12 | 0.13% | 0.49% |
| 24 | 0.18% | 1.79% |
| 64 | 0.39% | 7.17% |
| 128 | 0.69% | 29.16% |
| 512 | 2.80% | Not measured |

Values estimate solver CPU at 60 steps/s, excluding UI/rendering. Active index sync
still scans all rectangles; dense contact can approach quadratic work.

Keep the Floating Pane Physics opt-out for large/dense layouts.
Check the solver with `cargo test -p graffitty-scene-core --test physics_trace`.
