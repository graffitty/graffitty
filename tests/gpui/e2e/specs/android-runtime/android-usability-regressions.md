# Android usability regressions

Run `mise run gpui:e2e android-runtime/android-usability-regressions`.
[The case](../../cases/android-runtime/android-usability-regressions.py) says at its top what it does not cover.

Inspect actual rendered glyphs after fitting, including Hangul, rather than only terminal text state. Check live CPU/memory from the standalone server. On Android open the real IME and verify cursor, credentials and Connect stay visible while the active client reflows terminal rows into the space above the keyboard. Detach the last connection, dismiss/cancel dialogs, and reconnect through the landing control. Unexpected errors or diagnostics fail.

After reconnect, verify the original shell PID and a shell variable set before
disconnecting, then produce fresh output from that variable. IME reflow can
scroll old glyph output out of the replicated viewport; it is not a stable
identity probe.
