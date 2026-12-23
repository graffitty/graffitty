# Latest-state terminal presentation

Recorded evidence; these results apply to the named runs and artifacts.

## Recorded outcome

Fifteen targeted tests passed. A broader client-core copy-mode color assertion
remained failed. This is not a 60 FPS or transport-latency claim.

## Boundaries

| Stage | Contract |
| --- | --- |
| Owner | Parse PTY bytes in order; projected backlog >64 KiB selects checkpoint at a valid control boundary |
| Transaction | May supersede obsolete unfinished delta; allow an in-progress snapshot to finish |
| Worker mailbox | Replace unconsumed pane commits with complete snapshot; fold safe same-size/limit deltas on worker |
| Credit | Preparation AND presentation delivery must finish; ≤128 KiB /8 packets outstanding |
| UI | ≤8 prepared items/poll; WebSocket yields after32 packets or2 ms |

No arbitrary packet drops, invalid delta bases, or truncated snapshots.
Resize/limit changes stay ordered when folding is unsafe. Assets/errors are
retained; errors force resynchronization. Mailbox capacity 32 uses producer
backpressure/shutdown wakeup; UI never waits on its lock.
Budgets are cooperative, not preemption of a large callback. Full-history
checkpoint cost still depends on scrollback; profile each stage independently.

## Tests

Mailbox cases collapse1000 revisions/pane to latest states, verify folded text,
independent assets/error boundaries, and shutdown unblock. Replay checks final
text plus separately delivered notifications/replies, not every transient frame.

## Android measurement

Use a disposable APK and dedicated owner, never active user sessions.
Profiler records scheduling/CPU/thermals without screen recording and restores
perf_harden. Foreground/PID changes invalidate intervals. Empty FrameTimeline
is not zero jank or measurable FPS.

## Commands and examples

### Tests

```sh
mise exec -- cargo test -p graffitty-client-core scene_mailbox --lib
mise exec -- cargo test -p graffitty-client-core scene_worker --lib
mise exec -- cargo test -p graffitty-client-core --test private_replay
mise exec -- cargo test -p graffitty-server terminal_scene::tests --lib
```

### Android measurement

```sh
python3 tools/profile_android_terminal.py --serial SERIAL --seconds 20 \
  --cpu --output build/android-profile-before
# Repeat the same workload, foreground state, geometry, effects and connection
# after updating both test server and client, using a different output directory.
```

#### Measure Push/Pull tab transitions

Use a release build. Omit `--cpu` for a regular install. Switch between
the same two populated tabs repeatedly during the 20-second capture.
With `trace_processor_shell` on PATH, run this offline.

```sh
python3 tools/profile_android_terminal.py \
  --analyze-trace build/android-profile-before/trace.pftrace
```

Each `Graffitty.TabTransition` slice measures elapsed time to construct
the layers for one render, including interrupted transitions. Compare
the median, p95 and worst duration. Keep the capture's `report.json`
beside the trace so the analyzer can check the foreground app and duration.
Pass `--package` for a different application ID. Record a fresh trace if
the analyzer reports lost events, incomplete slices or a process restart.
Check SurfaceFlinger separately for presented frames. Rendering and GPU
presentation can lag even when layer construction is fast.

### Isolate graph copying

```sh
cargo test --release -p graffitty-gpui --bin graffitty-gpui \
  transition_snapshot_zoomed_cost -- --ignored --nocapture
```

Compare the same wire count and ratio across runs. At 1.0 the snapshot
shares its routes. At 0.85 the renderer computes new screen coordinates.
The reported microseconds cover one snapshot on the CPU, excluding paint
and presentation.

### Compare text paths during tab switches

Run `tests/gpui/graph_tab_push_bench.py` with
`--direct-text off,motion,static` and a fresh evidence folder. Check
the paint counters before comparing the per-frame CPU medians.

| Wires | Retained | Direct, moving density | Direct, fixed density |
| --- | ---: | ---: | ---: |
| 25 | 3.45 ms | 6.18 ms | 9.60 ms |
| 300 | 4.72 ms | 6.94 ms | 10.63 ms |

These macOS release results cover 12 panes and 12 switches per cell.
They isolate the cost of direct painting with the Mac text system.
Android uses a different font backend. Measure presented frames on
the phone before drawing conclusions about device FPS.

### Measure shaping with distinct rows

Run the ignored release test `terminal_zoom_unique_rows_benchmark` in
`fork/gpui-wgpu`. It checks glyph positions against uncached layout and
measures 1,440 distinct runs per frame. The scrolling case replaces
one row per pane on each frame.

| Text | Rows | Previous cache | Current cache | Current hit rate |
| --- | --- | ---: | ---: | ---: |
| ASCII | Still | 16.37 ms | 4.35 ms | 82.0% |
| ASCII | Scrolling | 16.70 ms | 5.91 ms | 72.1% |
| Mixed scripts | Still | 16.72 ms | 4.08 ms | 83.8% |
| Mixed scripts | Scrolling | 16.90 ms | 6.01 ms | 72.4% |

These are macOS host medians for the Android text backend on 2026-12-20.
The 512 sets each hold up to four runs sharing 128 bytes of source text.
The 64 KiB limit applies to text alone. Shaped glyphs and cache metadata
use additional memory. The memory pressure test verifies cache release.
