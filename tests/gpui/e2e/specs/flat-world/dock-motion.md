# Cmd+B keeps terminal text readable throughout the slide

1. In Flat 2D open a wide sidebar and paint a line of colored terminal text.
2. Hide the panels with Cmd+B. The terminal gains columns. Show them again
   and check that the initial column count returns.
3. Measure the ink on each captured frame. The line stays visible, keeps
   its width and height and follows the sidebar without reversing.
4. Watch the slower end of showing. For a 308 point sidebar the last 40%
   of travel takes over 140 ms. The full opening takes 380 ms.
5. Double-click the edge to fold. Delay the private server's reply while
   unfolding. The line must stay in place during the hold, then move on
   timeout. Resume the server and check the final terminal width.
   If fewer than two frames were sampled during the hold, try up to
   twice more. Any observed movement during the hold fails immediately.
