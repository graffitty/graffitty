# Android messages copy

Run `mise run gpui:e2e android-runtime/android-messages-copy`.
[The case](../../cases/android-runtime/android-messages-copy.py) says at its top what it does not cover.

Raise a warning with Korean text. Hold the message and check the keyboard stays closed. In the Android system toolbar choose **Select All** and **Copy**: the
complete text must reach Android's clipboard. **Open log** opens a viewer inside the app;
copy from it in the same way. Close it and dismiss the messages. Afterwards the copy
shortcut must no longer take the message, and typing must reach the terminal.

The viewer's title and buttons must be translated and fit the screen. Opening and closing
it must add no message.

A fresh private server owns every terminal in this case. No finger may stay held, and the
first terminal must keep its shell.
