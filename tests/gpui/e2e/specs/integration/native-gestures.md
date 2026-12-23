# Pinch and pan intent

Never inject OS mouse or
keyboard events, take focus, or attach to a personal session.

For zoom-only intent, look at `zoom-only`. The original off-center canvas point must remain under the starting
cursor within two projected pixels, even when the cursor position changes during
the pinch. Magnification must be applied exactly once (1.2 × 1.1 = 1.32).

For simultaneous zoom and pan, look at `zoom-and-pan`.
A wheel translation of (12, −5) must move the remembered zoom point by (36, −15),
using the configured 3× pan speed. The following pinch must stay attached to that
moved point within two projected pixels. Compare the actual world and pane edges
between captures; no unexpected reset or loss of the terminal is acceptable.

After pinch end, a normal wheel event must leave the gesture controller and return
to ordinary terminal scrolling (`wheel`). A numeric zoom value alone is insufficient.
The case sends gesture events to the app. It does not
prove that the OS delivers physical trackpad events to an inactive window; that
remains a separate device check.
