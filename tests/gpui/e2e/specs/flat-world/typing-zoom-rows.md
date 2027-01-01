# Rows move together in a typing zoom

Rows that round to whole pixels one by one shake during a zoom. Korean from a system font and box lines show it best.

1. In Flat 2D, fill a terminal with 18 rows of the same Korean text.
2. Type, with sparks and a typing zoom of 1.35. The view zooms in, then back.
3. In every frame, compare each row with the two rows around it. The typical change from frame to frame stays under 0.35 device pixels.
4. Repeat with box lines, then both in Flat 3D.
