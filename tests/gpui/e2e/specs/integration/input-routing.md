# Keys and wheel turns

Run `mise run gpui:e2e integration/input-routing`. It runs on macOS; Windows is not covered.

Shortcuts come only from `[bindings]` in `client.toml`. An empty array unbinds an action, so
its key reaches the terminal. `SendText = [{ key = "F6", text = "…" }]` sends exactly that
text, and `Ignore = ["F7"]` sends nothing. **Edit → Input Settings** has Apply, Cancel, mouse
bindings and scroll speed. Refused settings must not restart a shell.

Look at `search`, `half-row-16`, `half-row-24`, `half-row-32`, `invalid-speed` and
`new-binding` in the report.

Verify actual accumulated PTY bytes, including key releases. A custom Unicode text binding must send only its configured text; ignored keys send nothing; a removed default binding reaches the terminal normally. Leader sequences and multi-key sequences consume constituent keys, one-shot tables pop, expired tables pass the ordinary key, and the configured workspace prefix consumes its prefix keys. Open real terminal search through a configured key, type the query through the frontend's keyboard route, and cancel using a remapped modal key. These local keys must not enter the raw PTY.

At font sizes 16, 24 and 32, two 7.5 px wheel motions must produce one row of history scrolling, with the first preserving a half-row. A discrete wheel notch scrolls three rows. Check a multiplier of 2 and a disabled multiplier of 0. In the actual alternate screen, no arrow bytes may be sent when ALT_SCROLL is disabled; with ALT_SCROLL enabled, two fractional events send exactly one arrow. In SGR tracking mode, require the exact wheel packet at the projected cell, and three packets for a discrete notch.

Inspect the search, wheel and Input Settings captures. Search must show the literal query with real matches. Fractional content must remain legible without squeezing or dropped rows. The actual Input dialog must be contained and readable, with the configured bindings and speed visible. Invalid typed settings must preserve the working config and original PTY process. Report unexpected bytes or clipped UI as failures; do not substitute state-only telemetry for image inspection.

This does not cover a physical trackpad or the system's own shortcuts.

In Graffitty, open Edit → Input Settings with enough mouse bindings to
scroll. Click Add mouse binding. The new row must be visible without a
manual scroll. Edit its modifiers, apply and reopen. Remove the row, then
cancel and confirm the saved binding still works.
