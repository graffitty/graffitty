# Android checkpoint dialog

Run `mise run gpui:e2e android-runtime/android-checkpoint-dialog`.
[The case](../../cases/android-runtime/android-checkpoint-dialog.py) says at its top what it does not cover.

Save a named checkpoint from the phone. Zoom its preview with two fingers and fit it again. Rename it
from its row, over the keyboard; Back ends only the edit. Turn the
phone sideways. Restore the checkpoint.

The preview and the buttons must stay on the screen both ways. The restored session must be listed.
Every check must pass and no finger may stay held.
