# Restore after the server stopped

Use a private server and private history. The case runs on macOS; Windows is not covered.

Restore the two-session fixture and verify the first session has a desktop window while the other runs detached. Save through both entry points. The CLI checkpoint must contain all six shells. The desktop menu checkpoint must record the shown window’s camera, position, size and installed world. Verify the private history ACL and that an invalid caller capability writes no history. Ordinary `session.capture` must still return terminal text.

Stop the isolated owner and verify that the original shell processes exit. Restore the desktop checkpoint into a frontend with an independent live shell. Verify that shell survives, the restored panes have new processes, and the saved split, fonts, pinned titles, window geometry and camera match. Check each presented shell’s directory, grid and parent PID using its child-written receipt. Verify the opted-in node receives its saved arguments and state.

Compare `before` with `after` and `after-detached`: the split, terminal content, titles and world must match. Look at the independent `window` separately.
