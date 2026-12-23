# Rich clipboard

Programs move text, a picture and private data through the clipboard with OSC 5522. The app
under test has a private clipboard, never the person's. The case runs on macOS, which has no
primary selection: require the reported capability and exact `ENOSYS` replies for it.

Windows is not covered by the case. `tests/platform/windows/windows_clipboard_native.rs`
checks its native Unicode and PNG formats. `tests/server/clipboard_owner_e2e.py` checks
exclusive routing, stale replies, disconnect and reconnect without any clipboard.

User-initiated image paste is separate from the OSC clipboard protocol below.
It uploads bounded image bytes to the pane's Graffitty server and pastes the
completed path. See `tests/e2e/input.md` IN-09 and the existing
`android-bracketed-paste` scenario for mobile and remote acceptance.

Require exact live raw-PTY bytes for Unicode, a PNG larger than 128 KiB, aliases,
independent primary selection, format enumeration, permission denials and stale
consent after a VT checkpoint. Retain failures; state alone is not transfer proof.

Look at the question in the video. It must name the asking terminal, and its Deny and Allow
once buttons must be readable, whole and pressed with the pointer.

A private clipboard does not prove that other apps can read these formats.
