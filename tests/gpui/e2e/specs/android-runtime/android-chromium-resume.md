# Browser video after Android resumes

Run `mise run gpui:e2e android-runtime/android-chromium-resume`.
[The case](../../cases/android-runtime/android-chromium-resume.py) says at its top what it does not cover.

Run on a physical Android device against each browser backend with hardware video.
The case sends the app to the background for eleven seconds, returns it to
the foreground, and repeats. Check that the browser PID and JavaScript document
survive, the connection recovers, and fresh hardware-decoded frames arrive without
browser or decoder errors. An emulator covers only its own decoder.
