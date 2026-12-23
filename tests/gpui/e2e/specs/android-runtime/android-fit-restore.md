# Android fit restore

Run `mise run gpui:e2e android-runtime/android-fit-restore`.

Fit and restore the exact saved view, reverse an in-flight fit without a jump, interrupt with pinch, and use the Android Fit toolbar.

A fresh standalone server owns every terminal, chromium and
graph in this case.

Every check must pass, no finger may stay held, and the first terminal must keep its shell. An unexpected message fails the case.
