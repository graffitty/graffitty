# Android chromium navigation

Run `mise run gpui:e2e android-runtime/android-chromium-navigation`.
[The case](../../cases/android-runtime/android-chromium-navigation.py) says at its top what it does not cover.

Create a real server chromium and receive frames. Aim the centered cursor at its unobstructed address field, double tap, edit with Cmd/Ctrl+A, and press Enter to navigate. Focus must survive the Android keyboard shrinking the workspace. Also verify Unicode DOM input, Back/Forward, and closing only the chromium. Open a second tab and drag the first tab past it with a touch: within three seconds the pane's tab strip must show the order the server confirms, rather than the previous order until the strip's timeout.

A fresh standalone server owns every terminal,
chromium and graph in this case.

Fit the browser in the available workspace before checking hardware video negotiation. Tiny overview panes intentionally pause video and show a PNG preview; that preview alone cannot establish decoder failure or a hardware-streaming pass.

Every check must pass, no finger may stay held, and the first terminal must keep its shell. An unexpected message fails the case.
