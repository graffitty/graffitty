# Author a world in Lua

> [!NOTE]
> **Breaking change in 0.0.16** — Worlds now use Lua. Worlds made for earlier releases no longer load.

## 1. Create a local world

Save this as `worlds/garden/init.lua` beside `client.toml`. For local desktop
development, the folder name `garden` is the world ID. You can try this
example without assets. For installer imports, [add world.json](#4-import-a-personal-world).

```lua
function update(frame, scene)
    local distance = 4 + 2 * (1 - frame.flight)
    scene:camera({
        eye = {0, 1, distance},
        target = {0, 1, 0},
        fov_y = 1.0,
    })
end
```

Graffitty calls `update` every frame. As `frame.flight` goes from 0 to 1,
the camera moves from 6 units away to 4. The target stays fixed.
`fov_y` sets the vertical field of view in radians.

## 2. Open the world

Set these keys in the `[world]` section of `client.toml`.

```toml
[world]
runtime_dirs = ["worlds"]
path = "garden"
```

Restart Graffitty. To make the camera land closer, change `4` to `3`
in `init.lua` and reopen the world.

## 3. Add scenery when ready

If you have an exported `garden.mesh`, put it beside `init.lua` and add
`scene:load("landscape", "garden.mesh")` inside `update`, before `scene:camera`.

## 4. Import a personal world

### Add world.json

Save this as `worlds/garden/world.json` beside `init.lua`. Installer imports
require this file. The ZIP can wrap the files in a folder named `Garden 1.0`
and Graffitty will still install the world as `garden`.

```json
{
  "id": "garden",
  "name": "Garden",
  "version": "1.0.0",
  "engines": { "graffitty": ">=0.0.16 <0.1.0" },
  "thumbnail": "thumbnail.jpg",
  "presets": [
    { "id": "night", "name": "Night", "entry": "init.lua" },
    { "id": "day", "name": "Day", "entry": "day.lua" }
  ]
}
```

| Field | What to put here |
| --- | --- |
| `id` | Stable install key. Use 1–48 lowercase ASCII letters, digits or interior hyphens. Name the landscape `<id>.mesh`. |
| `name` | Display name in Settings and the World menu. |
| `version` | The world's own version. Increase it when publishing a new release. |
| `engines.graffitty` | Supported app versions in npm range syntax. This example accepts 0.0.16 and later 0.0.x releases. |
| `thumbnail` | Optional JPG, PNG or WebP filename in the same folder. If omitted, Graffitty looks for `thumbnail.jpg`. Without an image the card shows text only. |
| `presets` | Optional variants of the world, up to 32. Each has an `id` (world `id` rules, unique), a `name` and an `entry`: a lowercase `.lua` file in the same folder. The first preset is the default. A submenu appears only for two or more presets. `init.lua` stays required. |
| `settings` | Optional values people set in `[worlds.garden]`. See [Let people change your world](#5-let-people-change-your-world). |

`Night` runs the `init.lua` you already have. `Day` is a hypothetical
`day.lua` you would add beside it. Leave `presets` out for a single script.

### Import an archive

Create a ZIP or tar.zst with one folder containing `world.json`, `init.lua`, `garden.mesh` and any
thumbnail. Open **View (<img class="menu-icon" src="../../images/menu/eye.svg" alt="" width="18" height="18">) → World → Install…** on desktop or **Settings (<img class="menu-icon" src="../../images/menu/settings.svg" alt="" width="18" height="18">) → Install Worlds** on mobile and find **Personal worlds**.

- **Import ZIP / tar.zst** reads the manifest directly from the archive before extraction.
- **Import URL** takes a public HTTPS link to a published `world.json` or
  directly to the archive.
  - A `world.json` link shows a preview first: name, version, download size
    and thumbnail. The archive downloads only after you confirm.
  - A ZIP link downloads the archive before reading the manifest. You can
    host the same ZIP at multiple addresses without editing `world.json`.

Make the public `world.json` with `uv run tools/pack_world.py`; see
[Pack and publish](publishing-a-world.md#3-pack-and-publish).

Graffitty checks compatibility before running `init.lua` in a restricted Lua
environment. See [Publish a personal world](publishing-a-world.md) for the
folder layout, validation rules and update steps.

### Optional scene data

If you keep data in `garden/data/views.json`, read it once
above `update` with `local views = world.read_json("data/views.json")`.
Paths stay inside the world folder.

For multiple tab destinations, call `world.configure` with a Lua table
once above `update`. Put camera positions in `views` and optional paths in `routes`.

## 5. Let people change your world

> Needs Graffitty 0.0.20.

### Declare the settings

Add `settings` to `world.json` beside `init.lua`, and set
`engines.graffitty` to `>=0.0.20 <0.1.0`: earlier versions ignore them.

```json
{
  "id": "garden",
  "name": "Garden",
  "version": "1.1.0",
  "engines": { "graffitty": ">=0.0.20 <0.1.0" },
  "settings": {
    "camera.distance": { "type": "number", "default": 4, "min": 2, "max": 9 },
    "time": { "type": "string", "default": "day", "choices": ["day", "night"] }
  }
}
```

| Field | What to put here |
| --- | --- |
| `type` | `boolean`, `integer`, `number` or `string`. |
| `default` | The value until someone picks another. |
| `min`, `max` | Optional limits of an `integer` or `number`. |
| `choices` | Optional list of the only values allowed. |

- **Names** use lowercase letters, digits and `_`. A dot makes a table:
  `camera.distance` is `distance` in `[worlds.garden.camera]`.
- **Names Graffitty reads itself** cannot be declared: `terminal`, `terminal_window`,
  `tab_switch`, `session_switch`, `backdrop`, `backdrop_dof`, `render_scale`,
  `motion_render_scale`, `sheet`, `window`, `weather`, `lighting` and `surface_order`.
- A world can declare up to 64 settings.

### Read them in Lua

`world.settings` always holds every declared setting. This `init.lua` replaces
the one from step 1.

```lua
local settings = world.settings
local distance = settings.camera.distance

function settings_changed(key)
    if key == "camera.distance" then
        distance = settings.camera.distance
    end
end

function update(frame, scene)
    scene:camera({
        eye = {0, 1, distance + 2 * (1 - frame.flight)},
        target = {0, 1, 0},
        fov_y = 1.0,
    })
end
```

Graffitty calls the optional `settings_changed(key)` once for each changed setting,
before the next `update`. The table already holds the new value.

A value read only at the top of the file, such as one passed to `world.configure`,
takes effect the next time the world loads.

### Set them

```toml
[worlds.garden.camera]
distance = 6

[[menu.items]]
label = "View::Distance::Far"
action = "SetWorldSetting"
world = "garden"
setting = "camera.distance"
value = 9
```

The menu entry changes the open world at once, and the choice is remembered.
An undeclared key, a wrong type or a value outside the limits shows a warning.
A wrong value in `client.toml` makes Graffitty ignore the whole `[worlds.garden]` table.

## 6. Keep large worlds light

### Choose a terminal and texture budget by device

Read `world.device` at the top of `init.lua`, before calling `world.configure`.
This example keeps the 3D scenery everywhere. It draws terminals as a flat
overlay on phones and tablets and projects them onto a 3D wall on desktop.

```lua
local device = world.device
local config = world.read_json("camera.json") -- use {} for a world without camera data
config.terminal = device.mobile and "2d" or "3d"
config.terrain = config.terrain or {}
config.terrain.mobile_texture_size = 256
config.terrain.texture_compression = true
world.configure(config)
```

- `device.mobile` is true on Android and iOS. Both support `"2d"` and `"3d"`.
  Omit `terminal` for the default 3D wall. To flatten only on Android, use
  `config.terminal = device.platform == "android" and "2d" or "3d"`.
- `device.platform` is the target OS (`android`, `ios`, `macos`, `windows`, or
  `linux`). `device.arch` is the CPU architecture, such as `aarch64` or `x86_64`.
  Architecture alone does not tell you the available GPU memory.
- Try 256 pixels on mobile for distant scenery. Compared with 512, a square
  texture then has one quarter as many pixels. Keep signs and other close-up
  details legible when choosing the limit.

### Adapt to a phone, tablet or smaller window

Use `device.form_factor` for layout and the available pixels for detail.
This example replaces the texture limit line above, before `world.configure`.

```lua
local view = device.viewport
local large = view and math.min(view.width, view.height) >= 1440
local tablet = device.form_factor == "tablet"
config.terrain.mobile_texture_size = (tablet and large) and 512 or 256
```

| Field | Meaning at startup |
| --- | --- |
| `form_factor` | `desktop`, `phone`, `tablet` or `mobile` when unknown. Android uses a smallest width of at least 600 dp for tablets. iOS distinguishes iPad from iPhone. |
| `model` | Android product model or iOS machine identifier. May be `nil`, including on desktop. Avoid assuming GPU capability from a model name. |
| `viewport.width`, `viewport.height` | Window rendering area in physical pixels. Prefer this for split screen. |
| `display.width`, `display.height` | Current display bounds in pixels at the window scale. The panel's native resolution can differ. |
| `scale` | Physical pixels per logical window unit. |

Guard optional fields. Import validation can run without a window, so
`viewport`, `display` and `scale` can be `nil`. The values are a snapshot.
Rotating or resizing the window does not rerun `world.configure`.

**Lua sets the budget.** Graffitty handles PNG decoding, resizing, mipmaps and
GPU texture compression. Where supported, it prepares BC or ETC2 blocks on a
worker and reuses cached blocks on later loads. A smaller limit saves GPU memory
but leaves the download and initial source image decode unchanged. Export
smaller source textures to reduce those costs too.

### Load detail by distance

**Existing landscapes get automatic camera culling.** Graffitty skips groups of
triangles outside the view. The GPU samples smaller texture levels in the distance.

Add `zones` to the same `terrain` table before calling `world.configure` once.
The following example shows a complete alternative configuration. Keep the main `garden.mesh` small. Put optional scenery in separate
GFT1 meshes beside it, all in the same coordinates.

```lua
world.configure({
    terrain = {
        mobile_texture_size = 256,
        zones = {
            {
                center = {12, 0, 7},
                bounds = {min = {8, -1, 3}, max = {16, 6, 11}},
                lod = {
                    {distance = 30, mesh = "market-near.mesh"},
                    {distance = 90, mesh = "market-far.mesh"},
                },
            },
        },
    },
})
```

1. Within 30 units, load the detailed market.
2. Out to 90 units, use the simpler model you exported.
3. Beyond 90 units, leave the market out.

**Optional** `bounds` lets Graffitty skip loading a zone outside the camera view.
Use a box that encloses every detail level. Each minimum must be smaller than
its matching maximum. Leave it out to load by distance alone.

The camera measures distance to `center`. A small margin prevents flicker at
boundaries. Retained scenes keep the old model until the replacement is ready.
Low-memory devices pick detail when drawing each fixed view.

<details>
<summary>Optional controls and limits</summary>

| Field | Effect |
| --- | --- |
| `texture_size` | Limit the longest side of diffuse and emission textures before making mipmaps. Use 1–8192 pixels. |
| `texture_compression` | Defaults to `true`. Set to `false` to skip block encoding and its cache for sharper details at higher GPU memory cost. Use `device.mobile` to allow compression only on mobile. |
| `mobile_texture_size` | Override that limit on mobile. Retained and streamed mobile textures are capped at 512 pixels. Device limits may lower the cap. |
| `max_distance` | Skip groups whose nearest bounding-box point is farther than this distance. This affects the base mesh too. |
| `occluders` | Supply up to 32 solid boxes, e.g. `{{min={1,0,2}, max={3,4,5}}}`. Keep each inside a permanent opaque wall. Avoid windows, doors and removable models. |
| `culling = false` | Disable automatic view culling for visual comparison. |

Use up to 64 zones and 8 increasing distances per zone. Give each model a
unique filename such as `tree-low.mesh`. Include every model in the ZIP.
The script chooses the files and distances. Graffitty handles loading and removal.

</details>

## Scene post-processing

Add `post = "filmic"` to the table you already pass to `world.configure`.
To keep a specific view ungraded, set `post = false` in that view's table.
A view without a setting inherits the world setting. Personal worlds without
either setting keep the original image. Other presets include `"aces"` and
`"agx"`. Compare a bright view and a dark view before publishing.
