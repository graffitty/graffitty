# A world's own settings

Run `mise run gpui:e2e configuration/world-declared-settings`.

Use a disposable home. Add a Lua world `garden` whose `world.json` declares
`camera.distance` (number, default 4, 2 to 9) and `side` (`middle` or `left`).
Its script places the camera from both, shows a model behind a translucent terminal, and defines `settings_changed`.

1. Open the world. The camera stands at the default distance.
2. Choose `SetWorldSetting` menu items for the distance and the side. The camera
   moves at once each time, the model looks smaller from farther away, and the
   other setting stays.
3. Choose an item with distance 50. A message names the limits; nothing moves.
4. Restart. Both choices are remembered.
5. Set the distance in `[worlds.garden.camera]` and restart. It wins over the
   remembered one.
6. Misspell the key and restart. A message names it, and the world uses its defaults.
