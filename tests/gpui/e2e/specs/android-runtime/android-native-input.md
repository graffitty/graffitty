# Native Android input

Run `mise run gpui:e2e android-runtime/android-native-input`.
[The case](../../cases/android-runtime/android-native-input.py) says at its top what it does not cover.

1. Open the connection form with a tap. Android's keyboard must open with it.
2. Tap a, b and c on the installed keyboard. The field must read `abc`.
3. Press Android's Back. The keyboard closes and the form stays.
4. Tap the field again, select all and copy. It must still hold exactly `abc`.

The taps go to the keyboard's own keys, never `adb input text`. The emulator needs an
English keyboard whose keys UI Automator can find; its Google APIs image has Gboard.
[android-ime](android-ime.md) covers Korean, emoji and typing in a terminal.
