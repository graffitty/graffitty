# Test a Godot world pack

Use these fixtures only with **Graffitty Godot** for regression tests.
For Graffitty 0.0.16, [publish a Lua world](publishing-a-world.md).

## Prepare the pack

1. Start with an existing Godot 4.8 world scene.
2. Configure [compressed textures](texture-import.md) before importing assets.
3. In Godot, create an export preset named **World Pack**. Select your world's
   scene and dependencies; keep resources under `res://worlds/<id>/`.
4. Export the pack from the project that contains that preset:

   ```sh
   godot --headless --path /path/to/world-project --import
   godot --headless --path /path/to/world-project \
     --export-pack "World Pack" /path/to/output/my-world/my-world.pck
   ```

Use the same Godot 4.8 build as the regression app. Keep host resources out of the pack.

## Add the manifest

Save `my-world.json` beside `my-world.pck`:

```json
{
  "api": 1,
  "id": "my-world",
  "name": "My World",
  "engine": "4.8",
  "entry": "res://worlds/my-world/world.tscn"
}
```

The basename must match. `api` must match the host's plugin API and `entry` must
start with `res://worlds/`. If imported resources require UID registration,
include a `resource_uids` object mapping UID strings to packed resource paths.
See the loader in `frontends/godot/project/scenes/TerminalHost.gd`.

## Check nested scenes

Use a second fixture to exercise a scene below the world root. Save this as
`harbor.json` alongside `harbor.pck`.

```json
{
  "api": 1,
  "id": "harbor",
  "name": "Harbor",
  "engine": "4.8",
  "entry": "res://worlds/harbor/scenes/main.tscn"
}
```

Open both fixtures in Graffitty Godot. Verify switching, framing and terminal
input. Change the second entry to point into the first world and verify that
the loader rejects it.
