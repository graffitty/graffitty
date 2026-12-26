# Fit to Main View with a new main area

Run `mise run gpui:e2e tabs-and-panes/fit-reflow`.

Zoom out, then make the window narrower. The panes keep their size. Fit to Main
View now gives them the new area, so the terminals reflow during the fit.

- The view on screen stays until the terminals have reflowed.
- The camera then starts with the focused pane where it was, at the same scale.
- The old picture fades out early. Text keeps its shape in every frame.
- Making the window wide again does the same in the other direction.
