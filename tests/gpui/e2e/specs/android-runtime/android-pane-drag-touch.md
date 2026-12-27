# Android pane drag

Run `mise run gpui:e2e android-runtime/android-pane-drag-touch`.

Drag a pane's title with one finger. The point you grabbed stays under the finger, and the pane lands where it is shown.

1. A narrow pane follows to both edges of the screen.
2. Press a title, then open Overview before moving. The pane still follows.
3. Type in a pane, which enlarges it, and drag it at once.
4. Hold a pane over another tab until it opens, then drop the pane there.

Allow 8 points for the last sample of a quick move, which Android hands over a step late. In Overview allow 16, because a title keeps its height there.
