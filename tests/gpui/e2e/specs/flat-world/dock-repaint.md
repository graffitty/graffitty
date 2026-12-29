# Terminals repaint before the sidebar lands

1. In Flat 2D, open a wide sidebar and split the terminal horizontally.
   The upper shell prints a magenta line that wraps at the narrower width
   and then stays quiet.
2. Run a full-screen program below. On resize it hides its cursor,
   resets the character set and style, clears scrollback and waits 15 ms.
   In one synchronized update it clears the screen, waits 20 ms and writes
   two full-width bands 20 ms apart. The bands are red in the narrow terminal and green in the
   wide one.
3. Hide and show the panels with Cmd+B. Fold and unfold the sidebar by
   double-clicking the edge. Capture from input until after landing each time.
4. Record the first observed grid change, new line wrapping, new band colour
   and landing in milliseconds. Both panes must switch during motion, at least
   two 20 ms steps before landing with more than the final 3 points left
   to travel. Neither should switch back.
   Every picture must show the line and both bands in one colour, with
   no blank strip at the right edge of the moving tile.
5. Hide the sidebar once more, blocking the program until landing. The
   red bands must still cover the wider tile at landing. Release the program
   and check that the bands turn green.
