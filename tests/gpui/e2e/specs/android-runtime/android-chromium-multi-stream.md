# Concurrent browser streams

Run `mise run gpui:e2e android-runtime/android-chromium-multi-stream`.
[The case](../../cases/android-runtime/android-chromium-multi-stream.py) says at its top what it does not cover.

Open three server browsers from the Android client as floating panes stacked
down the view, each tall enough that its page stays readable (a phone's title
and browser toolbar take about 114 of a pane's height; tiled slivers pause by
design), and animate each page at display cadence. Every browser must be
streaming, not paused, before measuring for fifteen seconds.

Each page draws full-frame noise, so the streams need real bandwidth. Every
stream must keep its hardware decoder (no restart) and none may freeze: each
presents at least 60% of the client's main-loop frame rate, capped at 20 fps.
No main-loop interval may exceed 250 ms. Record the P95 interval; the
absolute frame-time gate belongs to the single-stream hardware case. When the
link cannot carry every stream at full quality, the server lowers each
viewer's bitrate tier (`chromium flow bitrate share=` in the trace) instead of
freezing a stream; a frame lost beyond datagram repair is acknowledged by the
client and the next frame restarts the stream at a keyframe. Record each stream's presented and received frame rate,
delivered kbps and decoded size, plus render statistics.

Set `RUST_LOG=graffitty_video` on the server to see its flow traces. Measure a phone on
the server's own network route, not through adb. Closing the browsers must preserve the server terminal.
