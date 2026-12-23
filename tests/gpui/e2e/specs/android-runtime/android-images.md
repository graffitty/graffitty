# Android images and history

Run `mise run gpui:e2e android-runtime/android-images`.

Start with a pre-existing image; receive raw and server-file images live; discard client
VT state before reconnect; verify both placements return and original image IDs can be
deleted; emit 180 Unicode lines and verify history outside the viewport. Unexpected
diagnostics and server PTY/focus changes fail.
