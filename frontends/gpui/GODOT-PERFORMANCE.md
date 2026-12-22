# Flat 2D resize profiling

Profiled on macOS with Godot 4.7.2 and an Apple M1 Max. Sixteen programmatic window resizes, four backing pixels apart and 100 ms between steps, emitted 32 world viewport size signals and 16 root window size signals. At every step, the last two signals saw identical window and viewport sizes. Startup and restoration are excluded.

Both signals call `Flat2DWorld._on_window_size_changed`. Each call synchronizes the workspace canvas, reapplies the camera, and updates the raster region.

Try skipping a repeated geometry and backing scale within a frame. Check pane alignment during continuous resize and when moving between Retina and non-Retina displays.

## Long pane titles

With a 279-character ASCII path and 32 distinct label widths from 231 to 262 pixels, a call to `WorkspacePane.title_for_label` took a median of 6.98 ms and a maximum of 7.45 ms. The first measurement at 230 pixels took 7.93 ms and was excluded from the median. These timings cover title fitting alone.

`WorkspacePane.title_for_label` measures a path again after removing each leading character. Every width change during a drag misses its layout cache. Compare its call count with the binary search already in `TerminalTabBar._fit_title` using the same long path, font, and label width. Preserve the longest fitting suffix and the ellipsis when testing a shared implementation.

## Resource Monitor on a connected graph

Build a pane-to-neighbors index once per Resource Monitor update. In `ModService.gd`, `_publish_pane_resources` calls `_pane_input` for every visible pane, and each call scans every graph edge. For 100 panes and 200 edges that makes 20,000 edge visits per update. This is a count from the loops. Frame time has not been measured.

Time `_publish_pane_resources` with the monitor open and a populated graph. Compare the existing scan with indexing both endpoints once. Verify that duplicate views of a pane still count once and that graph, filetree, and Chromium connections retain their groups.
