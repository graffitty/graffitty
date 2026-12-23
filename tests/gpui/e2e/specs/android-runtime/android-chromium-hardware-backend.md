# Hardware browser backends on Android

Run `mise run gpui:e2e android-runtime/android-chromium-hardware-backend`.
[The case](../../cases/android-runtime/android-chromium-hardware-backend.py) says at its top what it does not cover.

Require Android's hardware decoder; PNG cannot satisfy this case. Check that a moving page
keeps moving, that its layout stays the same when it is drawn at another size, and that
its last still picture arrives. Then use native tabs, pop-ups, titles, addresses and page
colours.

On a phone the page warms up for two seconds, then must show at least 30 new pictures a
second for ten seconds while it draws at least 55 itself. Use the server's own network
route for this: adb adds another hop. The emulator's speed is only printed.

For Windows with NVIDIA, set `RUST_LOG=graffitty_video` on the server. Its `D3D11` lines
must show GPU input, encoded and scaled frames, and no CPU readbacks for a video-only
client. Disconnect any PNG viewer first: it asks for readbacks.
