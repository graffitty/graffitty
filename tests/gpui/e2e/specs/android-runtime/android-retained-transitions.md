# Retained tab transitions

Run `mise run gpui:e2e android-runtime/android-retained-transitions`.
[The case](../../cases/android-runtime/android-retained-transitions.py) says at its top what it does not cover.

Connect the app to a private server. In Flat 2D and in Flat 3D, open a second tab, print
coloured text and press Ctrl+D in its terminal, with the Push/Pull tab effect.

The shell must end at once while the leaving tab keeps its coloured, sharp text until it
is gone. No empty or stretched picture may show on the way. The first terminal must keep
its shell and accept typing.

Android starts in Flat 2D and lists both built-in worlds in the World menu. Choosing Flat
3D and then Flat 2D again must keep the first terminal.

Look at the motion in the video: the checks do not cover frame pacing. The desktop
app's tab effect is in [flat-world/tab-transition](../flat-world/tab-transition.md).
