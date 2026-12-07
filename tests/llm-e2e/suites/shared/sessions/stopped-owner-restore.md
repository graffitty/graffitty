For the Godot Windows adapter, set `GRAFFITTY_TEST_SERVER` to the built native
CLI and run `python tests/platform/windows/windows_restore_e2e.py --godot <Godot-exe> --shell
powershell.exe --evidence <new-directory>`. Repeat with `--shell pwsh.exe` and a
fresh directory. This uses real native windows, private owners and history;
review all `before/window-*.png` and `after/window-*.png` separately and retain
the report's binary hashes. `geometry.json` records the rendered usable areas.

Restore the two-session fixture and verify the first session has a desktop window while the other runs detached. Save through both entry points. The CLI checkpoint must contain all six shells. The desktop menu checkpoint must record the shown window’s camera, position, size and installed world. Verify the private history ACL and that an invalid caller capability writes no history. Ordinary `session.capture` must still return terminal text.

Stop the isolated owner and verify that the original shell processes exit. Restore the desktop checkpoint into a frontend with an independent live shell. Verify that shell survives, the restored panes have new processes, and the saved split, fonts, pinned titles, window geometry and camera match. Check each presented shell’s directory, grid and parent PID using its child-written receipt. Verify the opted-in node receives its saved arguments and state.

Inspect every `before/window-*.png` and `after/window-*.png` from both PowerShell versions. Record their hashes and observations in `visual-review.json`. Check the restored split, terminal content, titles and authored world against the original capture, and inspect the independent window separately.
