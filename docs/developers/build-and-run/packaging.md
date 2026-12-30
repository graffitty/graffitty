# Packaging and releases

| Platform | Release guide | Bundle |
| --- | --- | --- |
| macOS | [Build the app](packaging-macos.md) | Apple Silicon DMG and `tar.gz` update archive |
| Linux | [Build release archives](packaging-linux.md) | One tarball per CPU |
| Windows | [Build the release archive](packaging-windows.md) | x64 `zip`, installed by `install.ps1` |
| Android | [GPUI mobile](gpui-mobile.md) | Signed Graffitty APK or Play bundle |
| iOS | [GPUI mobile](gpui-mobile.md) | Graffitty device release |

## Prepare

- Build Graffitty in release mode for the target platform.
- Restore the required DVC assets, or unpack the release's [build assets](build-assets.md).
- On macOS and Windows, run `python3 tools/build_filetree_runtime.py` to stage Neovim and plugins. The Linux container does this itself.
- The build exports the pinned filetree plugins and generates Neovim's package lockfile. The bundled filetree loads those packages offline with `vim.pack`.
- Keep the build computer's home folder out of the programs. Mobile release builds do this themselves; on macOS and Windows set the flags their guides show.
- Include licenses and source notices for bundled dependencies.

## Release checks

- Validate the complete bundle, including companion libraries and resources.
- Test an extracted or installed build on a clean target machine.
- Check terminal input, browser runtime, desktop integration, and signing where applicable.
- Publish checksums with the release assets.

## Publish a release

Installing and updating read one release listing, served by the website at
`https://graffitty.com/releases`:

| File | Holds |
| --- | --- |
| `latest.txt` | The latest release tag. A plain install and `gft self update` get this one. |
| `<tag>.txt` | One line per archive of that release: `<sha256>  <name>  <address>`. |

- `<name>` is the file an installer asks for, such as `graffitty-macos-arm64.tar.gz`.
- `<address>` is exactly where that file is: an https URL. Releases are published on this repository's GitHub releases, so it is `https://github.com/graffitty/graffitty/releases/download/<tag>/<name>`, which the tool fills in.

1. Set `GRAFFITTY_BUILD_VERSION` to the tag without its `v`. Where the source has no Git, also set `GRAFFITTY_BUILD_REVISION` to the full commit id. For mobile, also set `GRAFFITTY_ANDROID_VERSION_CODE` and `GRAFFITTY_IOS_BUILD_NUMBER` as described in [mobile builds](gpui-mobile.md).
2. Build all archives with that version. Verify each `gft --version` and the app metadata before uploading. A build without an explicit version can include commits since the last tag.
3. Create the GitHub release tagged `v<version>` on this repository and upload the archives, the APK and the IPA to it. The website cannot hold them: its host limits a file to 25 MiB.
4. Write the listing entry into the website checkout, then deploy the website:

```sh
python3 tools/release_listing.py --version v0.1.0 --latest \
  --output ../graffitty.com/public/releases \
  dist/graffitty-macos-arm64.tar.gz dist/graffitty-linux-*.tar.gz dist/installers/graffitty-windows-x64.zip
```

- The installers trust the checksums in the listing, so an archive can be stored anywhere, under any name, and moved by editing its address. `--archives <https folder>` names another folder for all of them, and `NAME=ADDRESS` after the files gives one archive its own address.
- GitHub serves release files publicly only from a public repository; until this one is public, the install commands cannot download them.
- A release is public once its file is deployed. Leave out `--latest` to publish a version only people who ask for it get.
- `GRAFFITTY_RELEASES` points the install scripts and `gft self update` at another listing: an https URL, or a local directory with the same layout, where an address may also be a path relative to that directory. Use it to install an archive you built.

### One installer for every version

`install.sh` and `install.ps1` are served by the website, and `gft self update`
runs that same current script. No release carries its own copy.

- A mistake in the installer is fixed for every user by publishing the script again.
- The script must therefore upgrade from every version ever released: keep each older layout's handling (such as migrating an older fixed Windows folder when safe) until no supported version needs it, and cover it in the script's tests.
- After changing a script, copy it into the website checkout with `bun run sync-install` there, then deploy.

## Upgrades keep terminals running

`gft self update` sets `GRAFFITTY_HANDOFF=1` so the installer runs the
installed `gft internal update finish` after the files are ready, even if
the archive checksum already matches. Direct script installs and
`gft self update --install-only` defer that step. A parked Windows update
from an older installer still resumes to recover its sessions.

| Step | macOS and Linux | Windows |
| --- | --- | --- |
| Install files | Layouts unchanged. macOS: `Graffitty.app` renamed into place. Linux: a new version directory under `~/.local/share/graffitty/installs/` and the `current` link. | Unpacks into `%USERPROFILE%\.graffitty\packages\standalone\releases\<version>-<unique>` and points junctions `standalone\current` and `%LOCALAPPDATA%\Programs\Graffitty` to the active release (`%LOCALAPPDATA%\Programs\Graffitty` remains the stable GUI/shortcut/`PATH` location). Migrates an older fixed real `%LOCALAPPDATA%\Programs\Graffitty` folder into `releases` as the previous version when safe without deleting user files; fails safely with guidance if locked. Keeps current, previous, and in-use versions. |
| Install only (`GRAFFITTY_HANDOFF=0`) | Running server and open windows stay untouched; prints advice to run `gft server restart --relaunch`. | Running server and open windows stay untouched; prints advice to run `gft server restart --relaunch`. |
| Self-update (`gft self update` / `GRAFFITTY_HANDOFF=1`) | Runs installed `gft internal update finish` after installing (even on checksum match): saves a checkpoint, restarts the server as the installed version, and reopens open windows. | Runs installed `gft internal update finish` after installing (even on checksum match): saves a checkpoint, restarts the server as the installed version while holders keep terminals alive, and reopens open windows. |

- `finish` does nothing when no server runs or the server already runs the installed build, so it is safe to run twice.
- A holder from the previous version keeps its terminals until they end, then exits; new terminals use the installed version's holder.
- Holder sockets (`server.holder.<id>.sock`) and logs sit beside the server descriptor in the state directory. A Unix socket path is limited to about 104 bytes (macOS) or 108 (Linux, Windows), so a state directory deeper than about 75 bytes cannot start a holder; the server reports the path instead of moving the sockets elsewhere.
- **systemd service:** systemd ends a service's whole process group with the server, holders included. So holders move to their own scope, `finish` first moves out what an older server left in the group, and systemd starts the next server. If the terminals cannot be moved, such as in a system service, the update stops before it touches the server. See `crates/platform/src/service.rs`.
- Linux (`current`) and Windows (`%LOCALAPPDATA%\Programs\Graffitty`) address the active release through stable links so shortcuts, `PATH` tools, and new launches follow upgrades.

| Test | Covers |
| --- | --- |
| `tests/server/test_terminal_holder.py` | macOS and Linux: restart, park and resume, versioned directories, and `install.sh` upgrading a running server twice. |
| `tests/server/test_systemd_service.py` | Linux user service: update from an older release, restart, stop, crash. |
| `tests/platform/windows/windows_terminal_holder.py` | Windows: restart, park, replacing a locked executable, resume. |
| `tests/platform/macos/macos_install_script_e2e.py` | `install.sh` on macOS: install, then upgrade a running packaged app. |
| `packaging/windows/test_install.ps1` | `install.ps1` on Windows with downloads and `gft` mocked: install, upgrade a running app, failed hand-over, a file in use. |
| `tests/platform/windows/windows_installer_upgrade.py` | The unpublished Inno Setup installer upgrading a running installed app. Needs the desktop and a test-identity installer. |
| `packaging/linux/test_installer.py` | The Linux installer against fixtures. |

Bundles depend on the operating system's libc, graphics drivers, and desktop
services. Unit tests do not replace testing on the supported OS baseline.

See [file-manager integration](../../customize/file-manager.md) for folder actions.
