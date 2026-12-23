# Trails, particles and the typing camera

Run `mise run gpui:e2e integration/effects`. It runs on macOS; Windows is not covered.

Change every setting through the **Effects** dialog. A real program in the terminal moves
the cursor and reads each key. No particle or trail may reach another pane or window, and
the terminal's pixels must be the same again after an effect ends.

## Inspect cursor trails from terminal output

Compare the smear, blaze and lightning trails while they move and after they end. The program moves its cursor by escape codes while the typing camera is disabled. Require visibly different trail styles at the projected terminal cell, a stable terminal sheet/camera, and a clean final image after decay. Hiding the application cursor must remove the trail, and no trail may jump between unrelated panes or windows.

## Inspect particle presets and configured typing camera

Compare dots, fireworks, flames, glitter and sparks with particles off. The preset must contribute visible pixels at the actual caret and removing it must remove only those pixels. Check that the particle count remains bounded and switching preset does not restart the PTY.

Compare `camera-rest` and `camera-after` with the video between them. With 50%
intensity and a configured 2× maximum, the live camera reaches 1.5×. The follow, lean
and drift may move the caret on screen, but it must keep its place in the text within 0.75
points in every picture. The terminal title and content move
together, and configured hold/decay restore the original view. Verify saved controls and
rejected out-of-range values in the same dialog.

## Inspect Effects controls

Look at `dialog-top`, `refused` and `dialog-bottom`. Presets, trail style, intensity, parameter editor and Apply/Cancel must be readable and fit without overlap. The existing Input, Selection and Notifications controls must remain in their prior positions.
