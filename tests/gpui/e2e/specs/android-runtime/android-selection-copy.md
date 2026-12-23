# Android selection copy

Run `mise run gpui:e2e android-runtime/android-selection-copy`.

Use Android double-tap-and-drag to select multiline Korean and emoji in a streamed terminal, then copy the actual selection.

Copy must put the complete Unicode text on Android's clipboard. A selection that is only
painted is a failure.

A fresh standalone server owns every terminal,
chromium and graph in this case.

Every check must pass, no finger may stay held, and the first terminal must keep its shell. An unexpected message fails the case.
