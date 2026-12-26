# A mouse on Android

Run `mise run gpui:e2e android-runtime/android-usb-mouse`.
[The case](../../cases/android-runtime/android-usb-mouse.py) says at its top what it does not cover.

Android's `uinput` adds a USB mouse. A terminal program prints every mouse report it gets.

1. Move the pointer over the terminal. Only motion without a button may arrive.
2. Click the left, middle and right buttons. Each click must arrive exactly once.
3. Drag with the left button. A press comes first, motion with the button held follows, a release ends it.
4. Turn the wheel one step up, then one step down. Each must scroll only its own way.

Pass only on real Android input. A click made by a simulated touch does not count.
