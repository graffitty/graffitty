# Android pane controls

Run `mise run gpui:e2e android-runtime/android-pane-controls`.

Tap right/below split buttons with the centered pointer, split an unfocused pane, verify input isolation, close only the new pane.

A fresh standalone server owns every terminal,
chromium and graph in this case.

Every check must pass, no finger may stay held, and the first terminal must keep its shell. An unexpected message fails the case.
