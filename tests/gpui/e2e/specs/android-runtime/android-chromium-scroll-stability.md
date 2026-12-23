# Chromium scroll stability

Run `mise run gpui:e2e android-runtime/android-chromium-scroll-stability`.
[The case](../../cases/android-runtime/android-chromium-scroll-stability.py) says at its top what it does not cover.

Load a tall coloured page. Go to its end and back three times with a finger and three
times with a mouse wheel. Every trip must reach the true top and bottom, show that end's
own colour on the phone in time, and leave no black strip along the page's top edge. A
stale picture has the wrong colour and fails.

A phone that can decode video must keep the same video codec throughout; falling back to
PNG fails the case. Closing the browser must leave the first terminal alive.

The edge is checked at rest. A black strip that shows only while the page moves needs a
look at the video.
