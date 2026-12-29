# Android offline server

Run `mise run gpui:e2e android-runtime/android-offline-server`.
[The case](../../cases/android-runtime/android-offline-server.py) says at its top what it does not cover.

One saved server accepts connections and never answers. Touch to start must open a
connected server right away. After a switch with three fingers and a new start, the
server viewed last must open by itself, without waiting for the silent one.

During automatic reconnect, check the spinner on the connecting cover.
With a debugger, pause the workspace render thread for one second after
the cover appears. The Android activity must keep spinning. The first
workspace frame removes the spinner. Repeat on iOS with Core Animation.
