# Android view per tab

Run `mise run gpui:e2e android-runtime/android-view-per-tab`.

Keep distinct pan/zoom values in two tabs across repeated touch switches and topology updates, without creating duplicate PTYs.

A fresh standalone server owns every terminal, chromium
and graph in this case.

Every check must pass, no finger may stay held, and the first terminal must keep its shell. An unexpected message fails the case.
