# Korean completion with SwiftKey

Select SwiftKey Polyglot’s Korean layout with Programming Mode enabled. Set `GRAFFITTY_TEST_ZSH_AUTOSUGGESTIONS` to the installed plugin script on the test server.

Run `uv run tests/android/test_android_runtime.py android-swiftkey-completion --serial <device>`. The fixture seeds an isolated zsh history with `한글잘됨`, taps SwiftKey to compose `한글`, and immediately presses its Right Arrow. The captured ZLE buffer must equal `한글잘됨`.
