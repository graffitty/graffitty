# Simulated Android mouse-reporting

Follow the same assertions and pass/fail rules as [the Android case](../android-runtime/android-mouse-reporting.md). This case uses a private server. It validates shared UI and protocol behavior; Android system services remain in the APK suite.

Taps on text size and the pane header preserve armed Ctrl. The content press spends
it immediately and every drag packet through release reports Ctrl. Hiding
the strip clears an unused Ctrl before the next click.
