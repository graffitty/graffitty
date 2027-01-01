# Go to another server on a phone

Run `mise run gpui:e2e android-runtime/android-server-switch`.
[The case](../../cases/android-runtime/android-server-switch.py) says at its top what it does not cover.

1. Connect two servers. Widen the side list on one, then tap the other
   server's session in the Sessions list.
2. The session transition plays, and the side list keeps its width. The same
   holds for a three-finger swipe.
3. Raise a warning. Its text is drawn at once, on both servers. Make the
   Messages panel taller: it is as tall on the other server.
4. Dismiss it on one server. It does not come back on the other.
