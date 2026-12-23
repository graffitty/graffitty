# Android mouse reporting

Run `mise run gpui:e2e android-runtime/android-mouse-reporting`.

Observe actual SGR mouse bytes from the server PTY: plain pan is not selection, double tap clicks, held double tap right-clicks, and drag reports motion.

A fresh standalone server owns every terminal,
chromium and graph in this case.

Every check must pass, no finger may stay held, and the first terminal must keep its shell. An unexpected message fails the case.
