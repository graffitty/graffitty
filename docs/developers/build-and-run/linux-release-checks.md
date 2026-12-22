# Linux release checks

Use this after [building a Linux bundle](packaging-linux.md). Build checks alone do not establish desktop or GPU acceptance.

## Validate

```sh
python3 packaging/linux/build_container.py --check
python3 packaging/linux/check_bundle.py dist/graffitty-linux-arm64.tar.gz
```

Repeat with the x86_64 archive. Verify the desktop menu opens the app,
then run `gft-gui --version` in a terminal. It should print the version
without opening a window. Run `gft-gui --new-session` from a project folder
and check that the first terminal opens there.

On 2026-12-20, 57 packaging tests passed on macOS using fixtures. The
current Linux binaries still need a build and a desktop run on both CPUs.

### Previous regression builds

| Check | Recorded status |
| --- | --- |
| ARM64 image, 17 packaging tests and relocation fixture | Passed on Ubuntu 22.04 |
| ARM64 CLI/server, extension and AccessKit compilation | Passed |
| Seven headless terminal-scene tests | Passed against the CLI |
| ABI checks | CLI requires glibc ≤2.35 |
| Complete exports and desktop acceptance | Unverified |
| x86_64 | Not yet exercised |

Earlier Colima relocation and cached-binary checks validate the layout approach, not current-source releases. Container checks do not establish GPU-driver or minimum-kernel support.

## Publish

1. Test the extracted bundle on a clean target desktop.
2. Verify launch, terminal input/IME, dock grouping and browser panes (Chromium).
3. Include licences and required redistribution notices.
4. Upload archives with a top-level `SHA256SUMS` covering **every release asset**.
5. Follow the [Linux installation guide](../../start-here/install.md#linux-and-macos) to test the public installer.

Do not overwrite checksum entries for Windows or macOS when adding Linux assets.

## Install layout

- Versions live under `~/.local/share/graffitty/installs/`.
- The `current` symlink changes only after verification, so running apps keep their current files.
- Both commands in `~/.local/bin/` link to `current/tools/gft`. The CLI recognizes the name `gft-gui` and passes the working directory to the app.
- The desktop menu opens `current/gft-gui` directly. Its sibling `gft` link points to `tools/gft`.
- User data stays outside version directories.
- The installer registers desktop and file-manager entries without root access. The application menu resolves `Icon=graffitty` from the per-user hicolor theme under `$XDG_DATA_HOME/icons` (default `~/.local/share/icons`).

### Uninstall

```sh
python3 ~/.local/share/graffitty/installs/current/install.py --uninstall
rm -rf ~/.local/share/graffitty/installs
rm -f ~/.local/share/applications/com.graffitty.app.desktop ~/.local/bin/gft ~/.local/bin/gft-gui
find "${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor" -type l -path '*/apps/graffitty.png' -delete
```
