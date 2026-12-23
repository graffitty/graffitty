# Workspace controls

The case runs on macOS; Windows is not covered. Compact
Overview titles intentionally mask covered top rows without shifting the terminal grid;
bottom content remains anchored.

Do not take focus, use the OS clipboard, or attach personal sessions.

The fixture sends native file-drop events to a real raw PTY and compares every received byte, including quoting, Unicode and separator bytes. The path batch ends with one space inside the bracketed paste. The command-like filename is literal data; it must not execute or add a submitting newline. Modal and chromium focus must suppress terminal drops.

Look at `workspace-overview` and `workspace-fit`: the actual Sessions controls change the view, and repeated Fit restores the exact saved view. Also check for unchanged pane IDs and raw input; an attractive screenshot cannot replace those checks.

Look at `monitor` and `monitor-busy`: the monitor is an independent readable panel at the
dragged position. It must show the correct live terminal process identity and peak
memory, and keep following owner samples. The monitor is a mod
(docs/developers/automation-and-extensions/mods.md): it omits the interval and Select
all / Copy selection / Resume updates buttons, and its text cannot be selected or
copied. The monitor must block terminal wheel/native gestures only in its actual
rectangle.

Look at `messages-error` and `messages-log`: the rejected Unicode font path is readable in bounded retained history, selectable/copyable, and present in the actual private frontend log. The Open log button stays within the application. No unreadable labels, clipped controls, missing Unicode, or terminal input leaking from the dialog is acceptable.

Look at `monitor-chromium`: the focused Chromium has its own measured resource identity and a real running sample rather than the owner's shell values. Require the actual decoded chromium and RPC assertions as well as the image.

This does not cover physical Finder drag-and-drop or native macOS clipboard integration. Do not mark unavailable resource data as measured zero.
