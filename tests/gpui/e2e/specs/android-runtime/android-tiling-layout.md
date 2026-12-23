# Android tiling layout

Run `mise run gpui:e2e android-runtime/android-tiling-layout`.

Create nested horizontal/vertical splits in tiled mode; verify bounds, non-overlap and split proportions, then float and retile.

A fresh standalone server owns every terminal, chromium
and graph in this case.

Every check must pass, no finger may stay held, and the first terminal must keep its shell. An unexpected message fails the case.
