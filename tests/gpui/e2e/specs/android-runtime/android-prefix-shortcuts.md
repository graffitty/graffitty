# Android prefix shortcuts

Run `mise run gpui:e2e android-runtime/android-prefix-shortcuts`.

Verify the default Ctrl+A prefix with an external keyboard and with the on-screen
Ctrl button followed by IME text events. The next unmodified IME C must create a
remote tab. Also test a configured external-keyboard prefix, numeric navigation,
cancellation, invalid targets and focus loss.

A fresh standalone server owns every terminal, chromium
and graph in this case.

Every check must pass, no finger may stay held, and the first terminal must keep its shell. An unexpected message fails the case.
