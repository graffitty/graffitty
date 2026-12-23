# Korean completion with SwiftKey

Run `mise run gpui:e2e android-runtime/android-swiftkey-completion`.
[The case](../../cases/android-runtime/android-swiftkey-completion.py) says at its top what it does not cover.

Start zsh with zsh-autosuggestions and `한글잘됨` in its private history. Compose `한글` on the
keyboard and press Right Arrow while the last syllable is still open. The command line must
read `한글잘됨`.

The case runs this with Gboard. SwiftKey sends its text in another way, so its own pass
needs a phone: enable Korean and Programming Mode in SwiftKey Polyglot, choose the Korean
layout with the space bar, and repeat the steps by hand.
