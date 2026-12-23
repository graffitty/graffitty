# Android terminal throughput

Run `mise run gpui:e2e android-runtime/android-terminal-throughput`.
[The case](../../cases/android-runtime/android-terminal-throughput.py) says at its top what it does not cover.

Print coloured Korean and Latin text from six terminals on a private server. Require at least
40 frames, every pane moving at each look, and the complete output in every terminal.

A phone must also keep 95% of its frames within 50 ms and never stall for half a second.
Measure that on the server's own network route. The emulator's times are only printed, and
a pause of two seconds fails. The case always records, which costs some speed.

An unexpected message or a crash fails the case.
