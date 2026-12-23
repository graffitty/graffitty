# Visual preferences

Run `mise run gpui:e2e android-runtime/android-visual-preferences`.
[The case](../../cases/android-runtime/android-visual-preferences.py) says at its top what it does not cover.

Change the focused remote pane font independently and select every cursor trail style, including Off, while terminal output continues.

Repeat this in the Android app. Check per-pane font isolation, exclusive checked menu state, terminal output after each style change, no unexpected diagnostics and no stuck contacts. This validates configuration and continued rendering, not the artistic appearance of each shader.
