# Android working directory

Run `mise run gpui:e2e android-runtime/android-working-directory`.

Split from a shell in /tmp, change another pane to /, and split the unfocused original; each child inherits its source shell directory.

A fresh standalone server owns every terminal,
chromium and graph in this case.

Every check must pass, no finger may stay held, and the first terminal must keep its shell. An unexpected message fails the case.
