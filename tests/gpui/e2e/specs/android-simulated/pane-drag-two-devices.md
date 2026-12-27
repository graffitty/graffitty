# Pane drag with a computer and a phone

Run `mise run gpui:e2e android-simulated/pane-drag-two-devices`.

A computer and a phone-size window show the same tab. Main View takes the size of the device in use.

1. After three quiet seconds, the phone's first touch drags a title. The panes keep their places, and the pane stays under the finger.
2. Lift. The pane drops there first. Then Main View takes the phone's size.
3. Drag again, and click on the computer before lifting. Main View takes the computer's size. The held title stays under the finger, and the other pane gets its new size.
