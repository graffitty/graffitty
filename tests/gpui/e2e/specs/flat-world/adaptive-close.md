# Continue adaptive zoom across Ctrl+D

1. In Flat 2D, enable adaptive zoom with Main View grouping off. Split right.
2. Exit the new shell at rest, while zooming in and while returning to idle.
   Repeat the split before each exit.
3. Track painted scale and both origin coordinates across the exit. The
   survivor receives focus and a fresh interval of adaptive framing without
   a cut. The camera then returns to Main View. Repeat from a pinched view
   with a floating survivor offscreen. After the pan, the deliberate scale
   must match the one before typing.
4. Close a second tab's only shell while zoomed. Track the departing marker's
   size and position through the start of the flight. The original tab keeps
   its own view.
5. With effects off, repeat the split and exit. The view stays fixed.
