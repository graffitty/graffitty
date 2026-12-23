# Chromium touch

Run `mise run gpui:e2e android-runtime/android-chromium-touch`.
[The case](../../cases/android-runtime/android-chromium-touch.py) says at its top what it does not cover.

Fit a Chromium pane and load a tall page that counts clicks. Use fingers:

- One finger drags the page upward and holds still before lifting, so no fling adds distance. The page must scroll as far as the finger moved, measured in page pixels from the pane's displayed size, within 25%.
- The drag must neither click nor select text. Chromium pages always scroll with one finger; the terminal's scroll-finger preference does not apply to them.
- A quick tap at the pane's center must click the page exactly once, near the center of its viewport.
