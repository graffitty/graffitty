# Tabs between windows

The case uses windows of its own and private local and remote servers. It runs on macOS;
Windows is not covered.

Move tabs individually into the destination window, then select its original tab through the All chooser. Require its original focused pane/camera, all tab IDs and all real shell PIDs. Create enough tabs for overflow, then use real Previous/Next and All-list controls to select stable tabs. Look at `tab-list`, `bar-start` and `bar-end` for readable labels, a visible active tab, working controls and an unclipped list.

Connect an isolated sibling window to a private host, create a remote child and move its tabs back before returning to the local workspace. Also move the original remote tab into the child and verify its inherited local return. Returning must restore the original live local shell and view; unrelated local windows must keep all PIDs. Do not treat a metadata-only transfer as sufficient; look at `remote-child` and `returned`.
