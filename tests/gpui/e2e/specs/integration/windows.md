# Separate windows

The case uses windows of its own and private local and remote servers. It runs on macOS;
Windows is not covered.

Look at the two `window-…` screenshots: each whole UI must show only its owned terminal and distinct completed output, with a separately rendered red or blue screen. Typing, zoom, pan and fit in one window must preserve the sibling's state. A new window starts a new real PTY; moving a tab and detaching it must preserve the original session ID, PID and text. Explicitly detaching a sibling window rehomes its tabs exactly once; this is separate from closing its sessions. An emptied window must draw no stale terminal pixels at either opacity control.

Resize both windows, then undo in each separately: the other window’s pane geometry, font, process and view must remain unchanged. Connect only the second window to an isolated real remote server. Continue typing into the first local window and the remote window; verify completed output at each correct PTY with no cross-routing. The second window must retain a local return context. Disconnect must return the same window ID, local tab IDs, processes and saved view. Explicitly detaching it must consolidate all surviving local tabs without restarting either shell. The separate close-policy fixture covers confirmation and terminating only owned sessions.

Look at `detached`, `remote` and `consolidated` too. The system's own window focus and a physical display are not covered.
