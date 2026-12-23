# Fractional remote terminal scrolling

Run `mise run gpui:e2e android-runtime/android-fractional-scroll`.
[The case](../../cases/android-runtime/android-fractional-scroll.py) says at its top what it does not cover.

Populate scrollback with coloured rows. Precision scrolling should move on the
first small input, stop between rows and reverse without a dead zone. Inspect
the partially visible bottom row for blank space. The server grid stays fixed;
typing returns to the live prompt. App-controlled scrolling remains discrete.

The case scrolls a terminal on a private server and samples its painted bottom edge.
