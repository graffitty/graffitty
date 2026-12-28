# Windows packaging and install script

Windows releases are one archive, installed by a PowerShell script. Build the
archive, validate it, then publish the download command.

## Build a release

Build the Chromium host and file tree runtime first. In a PowerShell session with Zig and the Windows build tools on PATH, stage the release app and pack it.

```powershell
$env:GRAFFITTY_BUILD_VERSION = '0.0.16'
$env:RUSTFLAGS = "--remap-path-prefix=$env:USERPROFILE=~"  # keeps your home folder out of the app
. ./tools/prepare-windows-video.ps1
cargo build --locked --release -p graffitty-gpui --bin graffitty-gpui
./tools/build-cli.ps1
python packaging/windows/prepare_bundle.py
python packaging/windows/build_archive.py
```

This produces `dist/installers/graffitty-windows-x64.zip`, with every file under
a `Graffitty` folder, and adds its SHA-256 checksum to `SHA256SUMS` in the same
directory. Existing entries for other release assets are retained. Build assets
sequentially when sharing that directory.

Publish it as described in [Publish a release](packaging.md#publish-a-release).
A missing, duplicate or mismatched checksum in the release listing stops the
script before it unpacks anything. Use `GRAFFITTY_VERSION` to select a tag;
otherwise it reads the latest tag from the listing once. `GRAFFITTY_RELEASES`
names another listing, such as a local directory holding an archive you built.

```powershell
$env:GRAFFITTY_VERSION = 'v0.1.0'
powershell -NoProfile -ExecutionPolicy Bypass -File packaging/install.ps1
```

The script requires PowerShell 5.1 or later and x64 Windows 10 1809 or later.
It needs no administrator access, never closes running applications on its own
and never reboots.

## What the script does

1. Downloads the release listing and archive, and verifies the archive SHA-256
   against the listing.
2. Unpacks the release into
   `%USERPROFILE%\.graffitty\packages\standalone\releases\<version>-<unique>`
   and checks that the app and CLI are present.
3. If an older fixed real directory exists at `%LOCALAPPDATA%\Programs\Graffitty`,
   migrates it into `%USERPROFILE%\.graffitty\packages\standalone\releases` as
   the previous version when safe, never deleting user files. If it is locked,
   stops safely with guidance.
4. Points both `%USERPROFILE%\.graffitty\packages\standalone\current` and the
   stable path `%LOCALAPPDATA%\Programs\Graffitty` as directory junctions to
   the active release. The Windows GUI location, Start menu shortcut, and
   `PATH` tools path stay unchanged at `%LOCALAPPDATA%\Programs\Graffitty`.
5. Keeps the current, previous, and any in-use release versions. Settings,
   sessions, passwords, and worlds stay untouched.
6. Grants Chromium's app containers read access to `chromium-windows`.
7. Creates the Start menu shortcut, registers **Open in Graffitty** in File
   Explorer with the bundle's `install-context-menu.ps1`, and adds
   `%LOCALAPPDATA%\Programs\Graffitty\tools` to the user `PATH` without
   replacing existing entries.
8. By default (`GRAFFITTY_HANDOFF=0`), leaves any running server and open
   windows untouched and prints advice to run `gft server restart --relaunch`.
   When `GRAFFITTY_HANDOFF=1` (set by `gft self update`), runs
   `gft internal update finish` after installing, even on checksum match.

`gft self update` runs the script in a hidden process that outlives the terminal.
The script writes to `%TEMP%\graffitty-update-*.log`, and `gft` copies that into
the terminal. The log stays only when the update fails or nobody watched it end.
A gft in the older fixed folder names the log and exits, so the folder can move.

Keep `packaging/install.ps1` ASCII only. Windows PowerShell 5.1 reads a script
file without a byte order mark in the system code page, and a byte order mark
breaks the piped download command. The shortcut's localized description is
therefore stored encoded.

There is no uninstaller. To remove Graffitty: close it, run the bundle's
`install-context-menu.ps1 -Uninstall` to remove the File Explorer entry, then
delete the `%LOCALAPPDATA%\Programs\Graffitty` junction,
`%USERPROFILE%\.graffitty\packages\standalone`, and the Start menu shortcut.
The `tools` entry stays in the user `PATH` until removed by hand.

## Publish the download command

The website serves the script itself at `https://graffitty.com/install.ps1`, as it
does `install.sh`, so the command does not depend on this repository being public.
The script still downloads the archive and `SHA256SUMS` from the GitHub release.

- This checkout owns `packaging/install.ps1` and tests it.
- After changing it, copy it into the website checkout with that checkout's
  `bun run sync-install`, then deploy the website.
- Verify that the URL returns the PowerShell script as plain text, not a redirect,
  before publishing the command to users.

## Validate

```powershell
pwsh -NoProfile -File packaging/windows/test_install.ps1
python -m unittest discover -s tests/platform/windows -p "test_windows_*.py" -v
```

The PowerShell checks need Windows. They mock downloads, `gft`, `icacls`, the
shortcut, the File Explorer entry and persistent PATH writes, and install only
under a temporary folder. They do not establish a physical Windows install or
upgrade pass.
Validate a real archive and the one-line download separately on Windows before
publishing a release.

## Inno Setup installer

`packaging/windows/build_installer.py --version 0.1.0` still compiles a per-user
Inno Setup installer (`Graffitty-0.1.0-windows-x64-setup.exe`) from the same
bundle. It is kept for a later release channel and is **not published**:
`install.ps1` does not download it.

See [Windows builds](windows-build.md) for runtime development and platform checks.

The Start menu opens `Graffitty.exe`, which starts without a console window.
