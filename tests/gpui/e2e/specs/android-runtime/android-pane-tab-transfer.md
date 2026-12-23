# Android pane tab transfer

Run `mise run gpui:e2e android-runtime/android-pane-tab-transfer`.

Move a pane to another tab by touch, refuse redundant or new-window moves without misleading previews, reorder tabs, send input, and keep a tab selected while another is being created.

A fresh standalone server owns every terminal,
chromium and graph in this case.

Every check must pass, no finger may stay held, and the first terminal must keep its shell. An unexpected message fails the case.
