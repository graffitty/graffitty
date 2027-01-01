# Keep a wire visible at the edge of tilted Main View

Run [tilted-wire](../../cases/agent-graph/tilted-wire.py) in the offscreen
desktop harness. Use Flat 3D, typing zoom 1 and three tiled terminals.

1. Register the first and third terminals as graph nodes. Give the first
   a solid green output.
2. In Overview, drag the third terminal 50 points beyond the right edge
   of Main View. Verify that the layout marks it as stashed.
3. Fit Main View and type in the first terminal. While the fitted scale
   is between 0.8 and 0.99, verify the effective capture scale is 1.
4. Connect the output to the stashed terminal. Check the tilted capture
   scale again, allowing an absolute error below 0.00001.
5. Inspect the tilted-wire screenshot. Each of the last eight device
   columns must contain green wire pixels in the middle half of the image.

The scale check uses the wall's computed source transform. The screenshot
checks the visible edge independently.
