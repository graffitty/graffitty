# android-touch-ui

Run `mise run gpui:e2e android-runtime/android-touch-ui`.
[The case](../../cases/android-runtime/android-touch-ui.py) says at its top what it does not cover.

Everything around the terminal must answer to a finger: tabs, messages, embedded menus, toolbar, portrait layout and pane fit.

Fingers go through Android to the test app, which reaches a private server on this Mac.
An unexpected message, a change of focus on the server or a replaced shell fails the case.
