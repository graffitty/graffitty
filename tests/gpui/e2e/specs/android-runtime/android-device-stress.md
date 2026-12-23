# Device Stress

Run `mise run gpui:e2e android-runtime/android-device-stress`.
[The case](../../cases/android-runtime/android-device-stress.py) says at its top what it does not cover.

Runtime: Android. Physical device required.

Report PASS, FAIL, or BLOCKED with evidence. The case runs twelve rounds of the steps an emulator can do. The rest needs a phone and a person.

Without a phone, report the full procedure as BLOCKED, even when the case passes.

1. Record model, Android version, GPU/renderer, screen density, and app build. Connect to a private server containing several panes, graphs, and terminal images.
2. Repeatedly pinch, pan, fit panes, switch tabs, and show/hide the keyboard. Measure application/graphics memory and capture crash/exit reasons. Memory must settle instead of growing each round.
3. Background/foreground and lock/unlock repeatedly. On foldables, fold/unfold with a connection and keyboard active.
4. Verify actual multitouch cancellation, OEM keyboard behavior, small-text appearance, and controls near gesture-navigation edges.
5. Look for GPU fence failures, low-memory kills, stale surfaces, or stuck input. Preserve logs and screenshots with the result.

An emulator can detect some rendering/lifecycle failures, but cannot certify the phone's GPU driver, memory pressure, touch hardware, thermal behavior, or OEM integration.
