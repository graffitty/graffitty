Run `mise run gpui:e2e tabs-and-panes/pane-repulsion`. The setting is **View → Floating Pane
Physics**. Look at `off`, `apart`, `typing`, `typing-ended` and `tiled` beside the video:
numbers alone cannot prove that a pane moves smoothly. Input
must pin the active pane even when visual typing effects are disabled.

The disabled frame must show two close floating terminals. The timed repulsion frames must keep the latest placed terminal still while its neighbour moves away smoothly. The distant terminal must not move. Verify the terminal header and content move together and that neither PTY grid nor process changes.

Settled panes stay where they are when another tab or session is shown and the first one comes back. `back` must match `apart`.

Typing temporarily pins the active pane, and movement resumes when typing ends. Tiled leaves remain still. Verify the actual Effects dialog contains a readable Floating pane physics checkbox with the current tab's disabled state. A new tab must independently default to enabled. Do not mistake a disabled geometry-isolation fixture for evidence of the physics feature itself.

Report clipping, content squeeze, sudden jumps, unexpected movement or unreadable controls as failures even if assertions pass.
