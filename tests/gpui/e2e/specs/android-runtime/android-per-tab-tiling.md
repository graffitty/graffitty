# Android per tab tiling

Run `mise run gpui:e2e android-runtime/android-per-tab-tiling`.

Switch repeatedly between independently tiled and floating tabs, preserving each layout and its live terminals.

A fresh standalone server owns every terminal, chromium
and graph in this case.

Every check must pass, no finger may stay held, and the first terminal must keep its shell. An unexpected message fails the case.
