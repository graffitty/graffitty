# Workspace appearance

Choose a world and adjust spacing or motion. Saved settings go in `client.toml`;
see [Configuration](configuration.md) for its location.

## Choose a world

Pick a world under **View (<img class="menu-icon" src="../images/menu/eye.svg" alt="" width="18" height="18">) → World**. Flat 2D and Flat 3D come with the app.
The menu also lists installed worlds, including
[Bistro](#install-the-bistro-world) and [other downloaded worlds](#add-a-downloaded-world). To open
one every time, [set the default world](#set-the-default-world).

> [!NOTE]
> **Changed in 0.0.16:** worlds are Lua folders with an `init.lua`. Worlds
> made for earlier releases (a `.pck` and a `.json`) no longer load. Install
> the world's 0.0.16 release instead.

## Install the Bistro world

[Bistro](https://github.com/graffitty/bistro-world) is an official world made
by the Graffitty project: a night-time Paris street and café with your panes
placed through the scene. The download size appears on the installation card.

Open **View (<img class="menu-icon" src="../images/menu/eye.svg" alt="" width="18" height="18">) → World → Install…** on macOS, Windows or Linux, or
**Settings (<img class="menu-icon" src="../images/menu/settings.svg" alt="" width="18" height="18">) → Install Worlds** on Android or iOS. Choose **Install** next
to Bistro. **Remove** deletes it again. The card reads Bistro's
published `world.json` at `https://cdn.graffitty.com/worlds/bistro/world.json`
for its version, download and thumbnail. The card shows the available version
before download and the installed version afterward. The thumbnail is kept on the device,
so the card still shows it offline after one visit online.

Choose **View (<img class="menu-icon" src="../images/menu/eye.svg" alt="" width="18" height="18">) → World → Bistro** to open Night directly. Worlds with two or
more presets show a submenu. All presets share one installation. On any installed card, tap **world.json** to read the file
inside the installed archive. Tap again to collapse it.

On supported GPUs, Graffitty converts world textures to BC or ETC2 on first
use. It keeps up to 1 GiB of converted textures in the app cache across
worlds. Clearing the cache makes the next load rebuild them from the installed
files. No download is needed.

**Desktop command line:** to manage a separate folder installation, run

```sh
gft world install bistro
```

This installs the current release into the `worlds` folder (see
[Add a downloaded world](#add-a-downloaded-world)). It reads the same
`world.json` as the card and checks the download's size and SHA-256 against it.
Restart Graffitty and choose **View (<img class="menu-icon" src="../images/menu/eye.svg" alt="" width="18" height="18">) → World → Bistro**.

On desktop, `gft self update` and the installer check for a newer Bistro
release even when the app is current. They only update an installed copy
with a known version. Personal worlds stay untouched.

If the version is unknown, back up any local changes before running
`gft world install bistro`. It replaces the entire `bistro` folder.

## Add a downloaded world

A downloaded world is a folder named after the world's id, holding an
`init.lua` script. Most worlds also bring their scenery, such as `<id>.mesh`,
and any other files the script reads. On desktop, Graffitty lists every world
folder with an `init.lua` in the `worlds` folder of its data directory:

```text
~/.local/share/graffitty/worlds/
└── <id>/
    ├── init.lua
    └── <id>.mesh
```

If `XDG_DATA_HOME` is set, use `$XDG_DATA_HOME/graffitty/worlds` instead
(see [Desktop file locations](configuration.md#desktop-file-locations)).

1. Download the world's ZIP. Pick the release made for your Graffitty version.
2. Extract it into the `worlds` folder, so its script sits at `worlds/<id>/init.lua`.
3. Restart Graffitty and choose the world under **View (<img class="menu-icon" src="../images/menu/eye.svg" alt="" width="18" height="18">) → World**.

Only install worlds from sources you trust. On desktop, a world's `init.lua`
runs with the same trust as your own files.

App updates don't update downloaded worlds. To update one, delete its folder,
extract the new ZIP, and restart. Replace the whole folder, never single files.

To remove a world, delete its folder and any `path` line naming it (see
[Set the default world](#set-the-default-world)). If a world fails to load,
Graffitty falls back to its built-in world.

### Import a world

The installer opens personal worlds from ZIP or tar.zst files, offline or by link. Scripts imported through the dialog run in a sandbox. If a configured desktop folder uses the same ID, that folder takes precedence.

1. Open **View (<img class="menu-icon" src="../images/menu/eye.svg" alt="" width="18" height="18">) → World → Install…** on desktop or **Settings (<img class="menu-icon" src="../images/menu/settings.svg" alt="" width="18" height="18">) → Install Worlds** on mobile. Find **Personal worlds**.
2. Pick one:
   - **Import ZIP / tar.zst**, then the archive. Works offline.
   - **Import URL**, then the `https://` link to a world's published
     `world.json`. A preview shows its name, version, download size and
     thumbnail. Confirm to download the archive.
   - **Import URL**, then the `https://` link to the ZIP or tar.zst itself.

   For an encrypted ZIP, enter its password and tap **Install**. You can
   retry without downloading again. **Cancel** discards the temporary copy.
   The app does not save the password. Use a ZIP when you need a password.
3. Choose the world under **View (<img class="menu-icon" src="../images/menu/eye.svg" alt="" width="18" height="18">) → World**.

- The archive holds one top folder with `world.json`, `init.lua` and a GFT1
  landscape named `<id>.mesh`. The folder's own name does not matter.
- `world.json` sets `id`, `name`, `version` and `engines.graffitty`:

  ```json
  {"id": "harbor", "name": "Harbor", "version": "1.0.0", "engines": {"graffitty": "*"}}
  ```

  - `id` is the install key: 1–48 lowercase letters, digits or inner
    hyphens. `bistro`, `flat-2d` and `flat-3d` are taken. The app never asks for an id.
  - `name` is the text the menus show.
  - `engines.graffitty` is an npm-style range, such as `*` or `>=0.0.16`.
  - An optional `thumbnail` names a JPG, PNG or WebP file beside
    `world.json`. It defaults to `thumbnail.jpg`, and a missing file is skipped.
  - An optional `presets` list offers variants of the world, such as
    `{"id": "night", "name": "Night", "entry": "init.lua"}`. The first is the
    default. Each `entry` is a `.lua` file in the same folder; `init.lua`
    stays required.
- The script runs in a restricted Lua environment. An import never replaces
  an installed world: remove the old one first.

To make one, see [Author a world in Lua](../developers/worlds-and-plugins/authoring-a-world.md)
and [Publish a personal world](../developers/worlds-and-plugins/publishing-a-world.md).

### Keep worlds in other folders

Add trusted search directories to `client.toml`. Worlds can run scripts when opened.

```toml
[world]
runtime_dirs = ["%(data)/custom-worlds", "~/worlds"]
```

- Each entry is a root folder. Graffitty checks only direct subfolders named
  `<root>/<id>/` holding an `init.lua`. Listing a world never runs its script.
- Roots are searched in the order listed, then the standard `worlds` folder.
  If two folders hold the same id, the first one found wins.
- Worlds found this way appear under **View (<img class="menu-icon" src="../images/menu/eye.svg" alt="" width="18" height="18">) → World** and can be named by id
  (see [World values](#world-values)).
- Entries may start with `~/` or `%(data)`. A relative entry resolves beside
  the `client.toml` that sets it. An empty entry or a `.pck` path is a
  configuration error.
- A later `--config` file that sets `runtime_dirs` replaces the whole list.
  Repeat any earlier roots you still want.

## Set the default world

Graffitty remembers the last world and preset you chose on this device.
If an update removes that preset, Graffitty opens the same world's default
preset. A world that gains presets opens its first one.
An explicit `[world] path` in `client.toml` takes priority over that choice.
Remove the key to resume following the menu. Automatic power switches do
not change the saved choice.

If loading the same world is interrupted twice in a row, Graffitty starts
in Flat 2D. Select the world manually to retry. Your files stay intact.

To always start in Flat 2D, set this in `client.toml` and restart:

```toml
[world]
path = "flat-2d"
```

A fresh install opens in Flat 2D. Choose **View (<img class="menu-icon" src="../images/menu/eye.svg" alt="" width="18" height="18">) → World → Flat 3D** for depth effects, or set `path = "flat-3d"` to start there each time.

For an installed world, use its id. For example, to start in Bistro:

```toml
[world]
path = "bistro"
```

To load a world from somewhere else, give its folder instead. Tune a world's
panes under `[worlds.<id>]` in [World settings](world-settings.md).

### World values

`[world] path`, `[power] battery_world` and `external_world`, and `SwitchWorld`
menu items all name a world the same way:

| Value | Example | Loads |
| --- | --- | --- |
| Built-in world | `"flat-2d"`, `"flat-3d"` | Flat 2D or Flat 3D |
| Installed world id | `"bistro"` | The first `bistro/` folder found in [`runtime_dirs`](#keep-worlds-in-other-folders), then in `worlds/` |
| World preset | `"bistro/night"` | That preset of the installed world (when no folder with that relative path exists beside `client.toml`) |
| World folder | `"~/worlds/my-world"` | `init.lua` inside that folder |

- A bare value without `/` or `\` is a world id. A two-segment `<world>/<preset>` value selects a preset unless that relative folder exists beside `client.toml`.
- Other values with `/` (or `\` on Windows), including `./`, `../`, `~/`, `%(data)/` and trailing `/`, are folder paths.
- The folder's name is the world id. It must hold an `init.lua`.
- A world folder you name this way keeps its id ahead of any folder found in
  [`runtime_dirs`](#keep-worlds-in-other-folders) or `worlds/`.
- Folder paths may use `~/` and `%(data)`. A relative folder such as
  `"./worlds/my-world"` (or an existing `"worlds/my-world"`) resolves beside the `client.toml` that sets it (see
  [Paths in client.toml](configuration.md#paths-in-clienttoml)).
- A path ending in `.pck` is a configuration error: Graffitty reports it and
  does not start. Use the world's folder instead.

## Adjust pane spacing

```toml
[tiling]
gap = 8

[worlds.flat-2d.terminal_window]
padding = [8, 8, 8, 8]
corner_radius = 12
```

Padding runs left, top, right, bottom. Use `worlds.flat-3d` for Flat 3D.
Set gap or corner radius to `0` for no gap or square corners.

## Zoom and pan

- Pinch, or **Cmd+scroll** on macOS / **Ctrl+scroll** elsewhere, to zoom.
- Right-button drag to pan.
- Choose **View (<img class="menu-icon" src="../images/menu/eye.svg" alt="" width="18" height="18">) → Fit to Main View** to reset framing.

Each tab remembers its view. Rename panes and tabs with `gft pane rename`
and `gft tab rename`; omit the name to resume automatic titles.

## Desktop UI scale

Graffitty follows the display scale by default. Tabs, menus, dialogs and
terminal cells grow together. Moving a native window to another monitor
updates its scale on Windows and Wayland. On macOS, automatic scaling uses
the display's Retina backing scale.

To use a fixed scale on every desktop monitor, set `ui_scale` in
`client.toml` and reopen the frontend.

```toml
[window]
ui_scale = 1.5
```

Use `1.5` for 150%, another positive number for a different scale, or
`"auto"` to follow the desktop again.

On X11, Graffitty reads desktop-wide `Xft/DPI` from XSettings, then the
XSettings window scale, then the `Xft.dpi` X resource. For example, 192 DPI gives
200% with the default text size. The fallback is GNOME's window scale or
100%. `QT_SCALE_FACTOR` multiplies this result. `GDK_SCALE` alone replaces
it. With `GDK_DPI_SCALE`, the scale is `GDK_SCALE` × `GDK_DPI_SCALE` × the
desktop's, as in GTK apps: 2 × 0.5 × 200% is 200%.

GNOME's text scaling preference applies separately to interface fonts on
X11 and Wayland, including with a fixed window scale. Shared terminals use
the session's font size and cell metrics.

## Reduce motion or frame rate

Choose **View (<img class="menu-icon" src="../images/menu/eye.svg" alt="" width="18" height="18">) → Tab Transition / Session Transition → None** to stop transition motion.
See the [effects gallery](effects.md) for other choices.

```toml
[window]
max_fps = 60
inactive_max_fps = 30
```

The defaults are 120 FPS while active and 30 FPS while inactive.
Both caps accept 1–240; the inactive cap cannot exceed the active cap.
Display refresh and VSync can limit the actual rate.

See [World settings](world-settings.md) for per-world overrides, backdrop blur,
and transition configuration. Use [letter and dust settings](session-flight-settings.md)
for session-flight tuning.
