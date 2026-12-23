# Android compact touch menus — UI-05

Run `mise run gpui:e2e android-runtime/android-touch-menus`.
[The case](../../cases/android-runtime/android-touch-menus.py) says at its top what it does not cover.

Use the test app and a private server.
Open the floating menu and View using touchscreen events. The menu must stay
at most 320 logical pixels wide and tall enough for its rows within the
keyboard-safe viewport. A four-action tab menu fits without scrolling when space permits.
Repeat with the keyboard reducing the available height to exercise overflow. Scroll across rows repeatedly: content
must move, all pressed highlights must clear, and release must neither execute
a command nor dismiss the menu. Reach the final item, dismiss via the shared
Android Back policy, reopen, toggle the opener, and enter/leave a real submenu.
A flick keeps the rows gliding after the finger
lifts; touching the gliding menu stops it without running a command (GE-09).
The original server terminal must survive and no workspace contacts may remain.

Unchecked options must show a legible empty outline on the dark menu, including
before touch or keyboard focus. Radio choices use circles, checkbox options use
squares, and checked/disabled states remain distinct. Toggle an option in a menu
that stays open: its indicator must update without shifting the label or replacing
the command icon. Ordinary commands must not gain checkbox indicators.

The case uses automated fingers. How smooth it feels, the Back gesture of a hand, and a
turned or folded phone need a person. There, repeat with physical scrolling,
cancellation, long translated labels, keyboard open/close, context menus and selecting
the final command.
