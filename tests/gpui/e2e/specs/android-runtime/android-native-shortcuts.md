# Native Android Ctrl shortcuts

Run `mise run gpui:e2e android-runtime/android-native-shortcuts`.
[The case](../../cases/android-runtime/android-native-shortcuts.py) says at its top what it does not cover.

Use an emulator or phone with English Gboard. This case taps the
actual installed keyboard and Graffitty's accessory Ctrl button, and sends Android key
chords through ADB. It does not inject Graffitty input events.

1. Connect the test app to a private server and focus its terminal.
2. Tap accessory Ctrl and Gboard's equals, plus, minus, and zero keys. Verify
   font changes and one-shot modifier release, including after typing a word
   and switching to the symbol keyboard.
3. Verify Android Ctrl+=, Ctrl+Shift+=, Ctrl++, Ctrl+-, and Ctrl+0.
4. Read three raw PTY bytes from accessory Ctrl+U, plain u, and Android Ctrl+U.
   Require exactly `15 75 15`; a visual pressed state alone is insufficient.
5. Tap Esc and Tab, arm Ctrl/Alt/Shift together for one input, then tap each
   modifier twice to lock it. Type repeatedly, tap each again to release, and
   type plain text. Require the exact PTY bytes, and look at the key row in its
   normal, one-shot, locked, and released state.
6. An unexpected message or a replaced shell fails the case.

Use `android-text-size` for floating-button targeting and Chrome zoom coverage. This
case uses Android's own keys, which the simulated cases cannot.
