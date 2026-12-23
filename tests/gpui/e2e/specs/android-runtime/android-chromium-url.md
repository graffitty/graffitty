# Chromium address bar freshness

Run `mise run gpui:e2e android-runtime/android-chromium-url`.
[The case](../../cases/android-runtime/android-chromium-url.py) says at its top what it does not cover.

Open a Chromium pane while a busy terminal shares the connection. Change its address in
the page, through `history.pushState` and by loading. Each new address must reach the
pane's address bar within 3 seconds, and the bar must be drawn anew. The case prints
every delay.
