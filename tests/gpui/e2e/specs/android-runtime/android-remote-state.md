# android-remote-state

Run `mise run gpui:e2e android-runtime/android-remote-state`.
[The case](../../cases/android-runtime/android-remote-state.py) says at its top what it does not cover.

A phone and a computer look at the same server and must agree: Unicode, ANSI, graph and StatusStrip, shared resize, reconnect, latency and authentication.

Fingers go through Android to the test app, which reaches a private server on this Mac.
An unexpected message, a change of focus on the server or a replaced shell fails the case.
