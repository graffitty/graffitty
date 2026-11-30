# Author a world

Start with the shared 3D kit. It supplies terminals, input, tabs, tiling, effects,
and camera movement; you add the scenery and viewpoints.

## Build the scene

1. Inherit `res://scenes/TerminalWorld3D.tscn` and save it under `res://worlds/my-world/`.
2. Add scenery and lights as ordinary Godot nodes.
3. Move or duplicate `TerminalSpace3D.tscn` instances to create terminal destinations.
4. Adjust each destination's **ViewPose** camera and `visit_order`.
5. Point `plugin.json` at your scene, [pack it](publishing-a-world.md), and
   launch the pack:

   ```sh
   mise run dev -- --plugin=/path/to/my-world.pck
   ```

   Graffitty loads worlds only from packs. Edit the scene in the Godot editor;
   rebuild the pack to run your changes.

Use `tests/fixtures/StarterWorld.tscn` for a two-destination example.
Live shells and layouts survive world switches.

## The shape of a world scene

```text
MyWorld                 TerminalWorld3D
├── Scenery             Node3D
└── Spaces              Node3D
    ├── Destination0    TerminalSpace3D
    │   └── ViewPose    Camera3D
    └── Destination1    TerminalSpace3D
        └── ViewPose    Camera3D
```

Prefer a scene entry in the manifest:

```json
{"api": 1, "id": "my-world", "entry": "res://worlds/my-world/world.tscn"}
```

A world can live in its own repository. Its scenes still use `res://worlds/<id>/`
paths and the shared kit, so its Godot steps run in a Graffitty checkout's
project. While those steps run, the world's pipeline links the repository at
`frontends/godot/project/worlds/<id>` (ignored by Git) and removes the link
afterwards. Bistro works this way:

```sh
python3 pipeline.py pack --graffitty <checkout>             # dist/bistro.pck, bistro.json
python3 pipeline.py run --graffitty <checkout> -- --editor  # the editor, with Bistro linked
```

Edit its entry, `world.tscn`; it loads the baked scenery from
`generated/preview/`. Graffitty's own tests load Bistro by id, from the
installed pack.

## Where a terminal goes

A `TerminalSurface3D` is a place for a tab. Move and rotate it like other geometry.

| Property | Purpose |
| --- | --- |
| `canvas` | Screen size and aspect ratio in world units |
| `visit_order` | Destination order; ties follow scene-tree order |
| `surface_id` | Stable name; defaults to the node name |
| `surface_lift` | Offset from backing geometry to avoid z-fighting; default `0.06`. The camera fit and input use this drawn plane |

Tabs occupy destinations in order. Extra tabs share destinations after all places
are used. Each surface needs a `Camera3D` child such as **ViewPose**.
Its `fov` is horizontal under `KEEP_WIDTH`; use the editor's Preview to check framing.

The terminal mesh stays a flat quad. The sheet shader handles curvature and ripple.

## World data

Set these on the world's root node. The kit loads them; a world script needs no loader.

| Property | Purpose |
| --- | --- |
| `asset_directory` | Folder with `navgraph.json` and optional `camera_routes.json`. Leave empty for straight flights unless you specify a separate graph |
| `navigation_graph` | A graph file kept elsewhere; its folder holds its `camera_routes.json` |
| `front_facing_views` | On by default: each **ViewPose** moves onto its screen's normal, facing the page, and keeps its depth along that normal (a pose 4 to the side and 3 in front ends 3 in front). Turn off to keep oblique poses |

### What a pack may contain

A world pack holds only files under its own `res://worlds/<id>/` (the manifest
`id`) and their imported resources under `res://.godot/imported/`. Graffitty
refuses a pack that:

- holds any other path, or a host file with different content (it would
  shadow host files). An identical copy of a host file is fine, in any
  number of packs: the host keeps providing it;
- holds a file another loaded pack already provides;
- provides a world already loaded from another pack path;
- changed on disk after it was loaded, by any byte (restart Graffitty to use
  the new copy). Graffitty mounts its own copy of the pack in its cache
  folder (a copy-on-write clone where the file system has one, else a full
  copy made in the background while the world waits), so neither a
  reinstall nor an in-place write changes a loaded world. The check hashes
  in the background, so it may first answer "being checked". A removed
  pack's loaded world keeps working until restart.

### Upgrading a world to this kit

Rebuild every world pack for this Graffitty version. A pack built against the
older kit no longer compiles and fails with "rebuild this world pack for this
Graffitty version".

1. Delete the world script's own `asset_directory` and `navigation_graph`
   exports; set the kit's on the root node instead (same names).
2. Delete loader code the kit now runs: adopting `Surfaces`, `use_navgraph = true`, `default_config`, and front-facing
   view placement.
3. Callers and overrides of `_load_navgraph()` pass the graph file:
   `_load_navgraph(graph_file: String)`.
4. To add to loading, override `_load_world()` and call `super._load_world()`
   first. Use scene lights or load your world’s own lighting settings here.
   A world script can set `wall_shade` and return light levels for `_build_environment()`.

## Test and package

Launch your pack, check framing at several window sizes, then follow
[Publishing a world](publishing-a-world.md). Packs contain authored assets;
the shared kit ships with the host.

See [scripted scene serialization](scene-serialization.md).

## Optional customization

Finish and test the basic scene before changing these hooks.

### Camera movement and optional replacements

Straight flights between ViewPose cameras work automatically.
For a route around scenery, add a `Path3D` and assign it as the destination's
**Approach Path**. Leave obstacle clearance; routes do not perform collision avoidance.

| Setting | Replace it to customize… |
| --- | --- |
| **Terminal Space Scene** | Tabs, buttons, status strip, and workspace UI |
| **Effects Preset** | The world's effect defaults |
| `WorldEnvironment` | Lighting and environment; otherwise the kit provides defaults |
| `_navigation_route()` | Procedural camera routes |

Use [CameraMotion](camera-motion.md) rather than a second camera controller.
For a custom renderer, see [World UI API](world-ui-api.md) and
[plugin design](design-plugins.md).

### World-owned settings

Read your `[worlds.<id>]` table from `client.toml`:

```gdscript
const WorldConfig := preload("res://graffitty/world_config.gd")

func _ready() -> void:
    var mine: Dictionary = WorldConfig.table("my-world")
```

The world owns its schema and defaults. Override `read_settings(user)` to use
`WorldConfig.load_settings(settings_script, user, ["my-world"])` for typed validation.
Unknown keys, invalid types, and failed validation skip that table with a warning.

Tables apply in order; later tables override only their supplied keys.

Users can change a setting from the menu with a
[`SetWorldSetting` entry](../../customize/world-settings.md#change-a-world-setting-from-the-menu).
The host sets and validates the value, then calls `settings_changed(setting)` on your
world scene if it has one. Implement it to apply settings live:

```gdscript
func settings_changed(setting: String) -> void:
    if setting.begins_with("weather."): apply_weather()
```

Without it, a changed setting takes effect the next time the world loads.
New windows load changes without changing existing windows.

| World | Tables, in order |
| --- | --- |
| Bistro | `[worlds.bistro]` |

Bistro uses the shared `WorldSettings.gd`. Keep scenery and lighting in authored nodes;
use code for navigation data, camera interpolation, and computed settings.
