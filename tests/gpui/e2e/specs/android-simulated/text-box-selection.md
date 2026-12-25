# Select text in a box of several lines by touch

Run `mise run gpui:e2e android-simulated/text-box-selection`.

Open Session Defaults with touch controls and go to Environment.

1. Hold the empty box. The pill has only Paste, and it pastes both lines.
2. Tap past the first line's end. The caret goes there.
3. Hold a word. It is selected, with a handle at each end and Cut, Copy, Paste and Select All. Copy closes the pill and the handles.
4. Drag the end handle to the second line and cut. Both lines go to the clipboard.
5. Select All keeps the pill without Select All. Typing replaces the text and closes the pill.

The dictation draft uses the same code. This case sends simulated touches: it does not cover a phone's keyboard or real fingers.
