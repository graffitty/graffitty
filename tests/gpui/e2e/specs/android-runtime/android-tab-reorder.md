# Android tab reorder

Run `mise run gpui:e2e android-runtime/android-tab-reorder`.

Drag a tab with one finger to the end, preserve its selected state and order through server updates, and send input afterward.

A fresh standalone server owns every terminal, chromium and
graph in this case.

Every check must pass, no finger may stay held, and the first terminal must keep its shell. An unexpected message fails the case.
