# Android agent title streaming

Run `mise run gpui:e2e android-runtime/android-agent-title-stream`.

Animate six remote terminal titles while each prints coloured Unicode. This is what busy
agents send, without their cost. Require several title changes and at least 20 moves of
the text in every pane, the complete output, 95% of the app's answers within 50 ms and no
stall of half a second.

An unexpected message or a lost connection fails the case. On a connected phone the idle
delay of its adb link is subtracted.
