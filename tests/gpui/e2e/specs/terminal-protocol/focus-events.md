# Programs hear focus changes

Run a program that turns on focus events (`CSI ? 1004 h`) in one of two panes.

- Click the other pane. The program gets `ESC [ O` once.
- Click back. It gets `ESC [ I` once.
- Open another window, then return. It gets `ESC [ O`, then `ESC [ I`.
- With effects off, open another tab and return. It gets one more `ESC [ O` and `ESC [ I` pair.

A program that did not turn them on gets nothing.
