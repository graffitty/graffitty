# Android tab titles

Run `mise run gpui:e2e android-runtime/android-tab-titles`.

Rename a tab using the real server CLI; preserve that name across OSC program titles and tab switching.

A fresh standalone server owns every terminal, chromium and
graph in this case.

Every check must pass, no finger may stay held, and the first terminal must keep its shell. An unexpected message fails the case.
