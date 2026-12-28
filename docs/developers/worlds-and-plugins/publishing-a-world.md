# Publish a personal world

Share **one ZIP or tar.zst archive** with one folder inside. That folder holds `world.json`,
the script you [authored in Lua](authoring-a-world.md) and a GFT1 landscape mesh.

For a password, use an AES-encrypted ZIP. Use one password for all encrypted
files. Share it separately. File names and any published preview remain visible.
The app asks for the password at install time and stores the extracted files
in its private world folder without encryption from the ZIP.

For tar.zst, put the same folder in a tar archive and compress it with Zstandard.
Use regular files and folders only. Neither tar nor Zstandard has a password field.

```sh
tar -cf - harbor-1.0.0 | zstd -o harbor.tar.zst
```

The packer creates a plain ZIP by default. Use Python 3.14 or newer and
`--archive-name harbor.tar.zst` to generate tar.zst and its published manifest. If you publish a different archive, set
`dist.url`, `dist.size` and `dist.sha256` from the final file.

## 1. Check the folder

```text
harbor-1.0.0/
├── world.json
├── init.lua
├── harbor.mesh
└── thumbnail.jpg      (optional)
```

`world.json` names the world:

```json
{
  "id": "harbor",
  "name": "Harbor",
  "version": "1.0.0",
  "engines": { "graffitty": ">=0.0.16 <0.1.0" },
  "thumbnail": "thumbnail.jpg",
  "presets": [
    { "id": "night", "name": "Night", "entry": "init.lua" },
    { "id": "day", "name": "Day", "entry": "day.lua" }
  ]
}
```

| Field | Rule |
| --- | --- |
| `id` | Install key. Use 1–48 lowercase ASCII letters, digits or interior hyphens. `bistro`, `flat-2d` and `flat-3d` are reserved. |
| `name` | Display text in Settings and View (<img class="menu-icon" src="../../images/menu/eye.svg" alt="" width="18" height="18">) → World. |
| `version` | The world's own version, such as `1.0.0`. |
| `engines.graffitty` | An npm-style version range for Graffitty, such as `*`, `>=0.0.16` or `^0.0.16`. |
| `thumbnail` | Optional. A JPG, PNG or WebP file beside `world.json`. Defaults to `thumbnail.jpg`. The app skips missing files and images over 4 MiB or 16,777,216 pixels. |
| `presets` | Optional. Up to 32 variants, each with `id`, `name` and `entry`. The first is the default. A submenu appears only for two or more presets. |
| `settings` | Optional. Up to 64 settings people can change. See [the format](authoring-a-world.md#5-let-people-change-your-world). Needs Graffitty 0.0.20. |

- Choose the version range carefully. `^0.0.16` excludes `0.0.17`.
  Use `>=0.0.16 <0.1.0` to accept later patches in the 0.0 series.
- Use any plain folder name. Graffitty installs the world under `id`
  and shows `name` in menus.
- Name the landscape `<id>.mesh`, here `harbor.mesh`.
- Keep `init.lua` in the folder even when presets point elsewhere.

<details>
<summary>Preset rules</summary>

- `id`: unique within the list; same rules as the world `id`.
- `name`: display text.
- `entry`: a lowercase `.lua` file directly in the world folder, such as
  `day.lua`. No folders, no `..`. The file must exist in the ZIP.
- The example's `day.lua` is hypothetical: `Night` runs today's `init.lua`,
  and a `Day` preset would add its own script.

</details>
- Include every file the script uses, including all detail levels.
  Other JSON files are needed only if the script reads them.
- Include the licenses for assets you have permission to share.

## 2. Zip the folder

Run this from the directory **containing** `harbor-1.0.0/`. Start with a new archive.

```sh
zip -r -X harbor.zip harbor-1.0.0 -x '*/.DS_Store'
unzip -Z1 harbor.zip
```

Every entry should start with `harbor-1.0.0/`. Keep `world.json` and
`init.lua` directly inside that one folder, not at the top of the ZIP or one
folder deeper. Leave out symlinks, caches and source exports.

## 3. Pack and publish

Run the packer on the folder. It checks `world.json`, writes the ZIP and
writes a public `world.json` that points at it.

```sh
uv run tools/pack_world.py harbor-1.0.0 --output dist \
  --base-url https://example.com/worlds/harbor/
```

- `--base-url` makes the ZIP and thumbnail links absolute. Leave it out to
  keep them relative to the public `world.json`.
- `--archive-name harbor.zip` sets the ZIP's file name.
- `--archive-url URL` sets `dist.url` exactly, for a ZIP hosted somewhere
  other than beside the public `world.json`.

Upload everything in `dist/` to one public HTTPS folder. Share the link to
the public `world.json`, or the direct ZIP link.

<details>
<summary>Public world.json fields</summary>

It repeats the fields inside the ZIP and adds `dist`:

```json
{
  "id": "harbor",
  "name": "Harbor",
  "version": "1.0.0",
  "engines": { "graffitty": ">=0.0.16 <0.1.0" },
  "thumbnail": "thumbnail.jpg",
  "dist": {
    "url": "harbor.zip",
    "size": 52428800,
    "sha256": "<64 hex digits>"
  }
}
```

| Field | Rule |
| --- | --- |
| `thumbnail` | Optional. A relative or absolute HTTPS URL. Defaults to `thumbnail.jpg` beside the public `world.json`. |
| `dist.url` | The ZIP, as a relative or absolute HTTPS URL. |
| `dist.size` | The ZIP's size in bytes. |
| `dist.sha256` | The ZIP's SHA-256. |

Relative URLs resolve against the public `world.json`'s own address.
The ZIP still carries its own `world.json` and thumbnail filename.

</details>

## 4. Test every import

Open **View (<img class="menu-icon" src="../../images/menu/eye.svg" alt="" width="18" height="18">) → World → Install…** on desktop or **Settings (<img class="menu-icon" src="../../images/menu/settings.svg" alt="" width="18" height="18">) → Install Worlds** on mobile and find **Personal worlds**.

1. **Offline ZIP:** choose **Import ZIP / tar.zst** and select the archive. Check that
   the list shows `name`, `version` and any thumbnail you included.
2. **world.json link:** choose **Import URL** and enter the public
   `world.json` link. A preview shows the name, version, download size and
   thumbnail before anything else downloads. Confirm, then check the world installs.
3. **ZIP link:** choose **Import URL** and enter the direct ZIP link.
4. Open the world and check camera movement, tab changes and typing.

Test each link on a device where this world is not installed.

The URL importer accepts downloads up to 4 GiB. Every import method reads the
world from `world.json` and refuses to overwrite an installed world with the
same `id`. To publish an update, raise `version`, pack again and ask users to
remove the old world before importing the new one.
