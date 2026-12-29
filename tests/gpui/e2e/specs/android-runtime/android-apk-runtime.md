# android-apk-runtime

Run `mise run gpui:e2e android-runtime/android-apk-runtime`.
[The case](../../cases/android-runtime/android-apk-runtime.py) says at its top what it does not cover.

Runtime: Android emulator or device.

After connecting, enter the workspace through the logo's Touch to start target. A connected server card stays on the connection page; connecting alone does not enter the workspace. Repeat the start action when returning from the connection page or relaunching.

Open the floating menu, then Sessions → Servers to return to connections. Target
the rendered menu rows by their canonical entry IDs, not a fixed number of arrow
keys or translated labels. Diagnostic-window buttons belong to the root window,
and must remain reachable when the panel is docked or floating.

Start the test app with a private server. Its icons and dialogs must load. Deliver actual Android taps to Dismiss, Connections, OK, Fit pane and the Lucide keyboard icon. Assert every target is within the Android SurfaceView, including system-bar offsets. Use real Gboard keys to type, backspace, replace a character and commit to the authoritative terminal; the active client reflows rows above the keyboard, and Back hides the keyboard and restores the original grid. An unexpected dialog fails the case.

Related cases cover Unicode/image rendering (`android-remote-state`, `android-images`), portrait menus/dialogs (`android-touch-ui`) and restart/update (`android-lifecycle`).

While a server is ready, tap the blank left margin of the header in portrait and landscape. The list stays open. Tap the logo to enter the workspace.

Inspect `font-cache-hint` before clearing anything. Settings explains that
downloaded fonts are removed and installed and bundled fonts survive.
