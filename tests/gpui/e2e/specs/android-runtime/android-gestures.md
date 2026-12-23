# android-gestures

Run `mise run gpui:e2e android-runtime/android-gestures`.

Repeat every direct-touch step in the Android app: exact pinch anchors, direct pane and wire dragging, title double-tap, and released contacts.

Open Android's own keyboard. The key strip must sit on top of it, and the typing zoom must
keep the text above both. Then close it with Back.

Fingers go through Android to the test app, which reaches a private server on this Mac.
An unexpected message, a change of focus on the server or a replaced shell fails the case.
