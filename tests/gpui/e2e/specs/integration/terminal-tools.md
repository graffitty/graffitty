# Search, copy mode and Quick Select

A program in a private terminal reads raw input; do not type into the human's desktop window or read
their clipboard.

## Search and navigate

Look at `search`: the literal word must be highlighted in an actual historical terminal row, the footer must show the query and match count, and the scrollbar must reflect the revealed match. Confirm `copy` returned exactly `needle`, including after moving to a previous result.

## Select and copy

Look at `copy-mode`: the keyboard selection must cover exactly `TOOLS` in `TOOLS_READY`. It must not include the pane title or adjacent blank cells. Accepting it exits copy mode and copies those five characters.

Look at `quick-select`: a legible gold label must appear on the visible URL. Type that label through the frontend's keyboard route and check the exact copied URL. An uppercase label deliberately pastes the URL into the raw PTY.

Require the fixture's final `TOOLS_BYTES_...` response to contain only that explicitly pasted URL. Search text, arrow keys, escape, copy-mode movements and corresponding releases must not appear. The same shell PID must survive. Verify semantic copy-last-output returns the marked output and excludes prompt/command text.

State assertions and gold-pixel counts do not replace image inspection. Do not call a screenshot good before you looked at it.
