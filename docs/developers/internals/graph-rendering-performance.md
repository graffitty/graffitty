# Graph routing

`crates/scene-core/src/graph_geometry.rs` computes routes in sheet coordinates.
They do not depend on the camera, so panning and zooming reuse them.

## Rules

- **Pane movement:** moving a pane rebuilds its incident routes. Other automatic
  wires sharing an input rebuild only when their assigned lane changes.
- **Resting sockets** decide whether a wire returns underneath the panes.
  Automatic feedback wires keep the return lane level below both panes.
- **Socket motion** deforms a cached route by traveled distance, not by
  sampled-point index. Adaptive sampling puts many points in a corner and few on a
  straight run, so index-based deformation creates hooks.
- **Ownership links** hide when an explicit graph connection joins the same panes
  in either direction. The ownership data stays.

Run `cargo test -p graffitty-scene-core --test graph_geometry` after a change.

## Process discovery is separate from graph rendering

The server refreshes foreground apps on a group change and every 400 ms. A background
thread reads the pane processes in the server. The periodic read detects an exec or a
new integration within the same foreground group.

Provider discovery runs in a separate helper every two seconds while there are panes.
A manager thread launches, times out and reaps helpers. The input thread queues requests
and collects completed results.

- macOS reads foreground group members and their parent chains back to the pane shell.
- Linux and Android walk the shell’s descendants using each thread’s `children` file.
  Kernels without this procfs interface use a process table.
- Windows uses a Toolhelp parent snapshot and opens processes in the pane trees for
  executable names and creation times. Job Objects provide terminal resource accounting.

An agent registered in a pane may keep running in the background. Its PID and start
time can be checked directly. Checkpoint capture and hook ancestry still use process
tables. Resource Monitor has its own sampling worker and native backends.

Run `python3 tests/server/private_session_latency.py` for private-server key-to-echo
and provider scan timings. Set `GRAFFITTY_TEST_SERVER` to compare binaries built with
the same profile. The probe measures a complete scene update for each numbered echo.

Shut down test servers after replay tests. Abandoned servers repeat this inventory
work even when no client is attached.
