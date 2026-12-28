# Android entry smoke

Run `mise run gpui:e2e android-runtime/android-entry-smoke`.

The case uses the test app `com.graffitty.client.e2e` with its data cleared. It does not
touch an installed Graffitty.

1. A fresh start shows the Connection page with **Add server**.
2. Press Home and return. The process stays the same, a tap opens the form with the
   keyboard, and Back hides the keyboard.
3. Close the app and open it again at once. The closed process ends without an error, and
   the first start works.
4. Save a server, stop the app by force and start it again. It is a new process, and the
   server connects without its password.
5. Install the app again over itself without clearing data. The server connects again.

This is narrower than [android-apk-runtime](android-apk-runtime.md) and
[android-lifecycle](android-lifecycle.md): it does not cover typing in a terminal,
rotation, lock and unlock, or a phone's memory and GPU. An emulator that does not start
is BLOCKED, not PASS.
