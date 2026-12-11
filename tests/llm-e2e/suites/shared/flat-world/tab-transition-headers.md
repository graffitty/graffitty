# Tab switches keep pane titles as they were

A zoomed-out pane shows only its title. On touch it hides every header icon,
and on desktop the focused one keeps just its close button. A tab switch must
not change that while it animates.

## Zoom both tabs out

1. Launch Flat 2D with two tabs: `mise run dev -- --world=flat-2d --tabs=2`.
2. In each tab, zoom out until the pane title loses its icons.
3. Repeat on Android, or with `--touch-controls`, where a pane title at normal
   zoom shows its icons without hovering.

## Switch tabs

1. Start a screen recording.
2. Click the other tab and let the animation finish.
3. Switch back and let it finish.

## Compare titles before, during and after

1. Review the recording frame by frame.
2. The leaving tab's titles look the same from the last frame before the click
   until they leave: no icon appears, and the desktop close button does not
   disappear.
3. The arriving tab's titles look the same while they arrive as after landing.
