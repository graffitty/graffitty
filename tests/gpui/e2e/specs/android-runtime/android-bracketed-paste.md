# Android bracketed paste

Run `mise run gpui:e2e android-runtime/android-bracketed-paste`.
[The case](../../cases/android-runtime/android-bracketed-paste.py) says at its top what it does not cover.

Paste Unicode and newlines into a real raw PTY; require exact bracketed-paste markers and payload with no duplicated bytes.

Also paste a PNG larger than one command packet. The program in the terminal reads the completed file and verifies
its SHA-256, one quoted path, and no synthesized Enter. This covers shared
image validation, chunking and terminal delivery; it does not exercise an OS
clipboard or establish that an agent recognized the image. Physical clipboard
and keyboard acceptance is specified in `tests/e2e/input.md` (IN-09).

Drop two files as well.
Both files must arrive byte-for-byte before one combined path paste with a
trailing space; typing queued during the batch follows that paste.

A fresh standalone server owns every terminal, chromium
and graph in this case.

Every check must pass, no finger may stay held, and the first terminal must keep its shell. An unexpected message fails the case.
