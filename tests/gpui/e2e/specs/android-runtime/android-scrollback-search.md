# Android scrollback search

Run `mise run gpui:e2e android-runtime/android-scrollback-search`.

Stream 180 Unicode lines, find an off-screen match, copy it, scroll to retained history and return to the live bottom.

A fresh standalone server owns every terminal,
chromium and graph in this case.

Every check must pass, no finger may stay held, and the first terminal must keep its shell. An unexpected message fails the case.
