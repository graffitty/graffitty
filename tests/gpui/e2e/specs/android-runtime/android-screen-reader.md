# Names for a screen reader

Run `mise run gpui:e2e android-runtime/android-screen-reader`.
[The case](../../cases/android-runtime/android-screen-reader.py) says at its top what it does not cover.

UI Automator asks Android the same questions as TalkBack.

1. On the server list, Android must list **Add server**, with the box where it is drawn.
2. Tap the middle of that box. The connection form must open.
3. Close the form, leave the app and come back. Android must still get the names.
4. Let UI Automator connect and leave ten times. The app must stay open.

A pass does not cover TalkBack's own gestures or speech. Check those by hand on a phone.
