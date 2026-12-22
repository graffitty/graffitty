# macOS packaging

Build one signed **Apple Silicon, macOS 12+** app. Use the DMG for drag-and-drop installation and the tarball for command-line installs and updates.

## Install from the disk image

1. Open `graffitty-macos-arm64.dmg` and drag Graffitty onto Applications.
2. Eject the disk image and open Graffitty from Applications.
3. To update from Terminal, run the bundled command. It works even if `gft` is missing from your shell’s search path.

```sh
/Applications/Graffitty.app/Contents/MacOS/gft self update
```

The command checks the published release listing, verifies the archive checksum and app signature, and replaces `/Applications/Graffitty.app` in place (layout unchanged). It then runs the [session handoff](packaging.md#upgrades-keep-terminals-running), even on a checksum match. Use `--install-only` to defer the switch. Updates are manual. A local tester build becomes available through this command only after its archive is published.

## Preparing a release

Fetch the pinned DVC assets. Start with a clean staging directory.

```sh
export GRAFFITTY_BUILD_VERSION=0.0.16
export GRAFFITTY_MACOS_SIGN_IDENTITY="Developer ID Application"
python3 tools/build_chromium_video.py
export GRAFFITTY_VIDEO_REQUIRED=1
python3 tools/build_filetree_runtime.py
cargo build --release --locked -p graffitty-gpui --bin graffitty-gpui --features macos-wgpu,gpui_macos/runtime_shaders
cargo build --release --locked -p graffitty-cli --bin gft
mkdir -p dist/tools
cp target/release/gft tools/install_shell_integration.py dist/tools/
cp -R apps/server/shell-integration dist/tools/
cp -R skills dist/
bash apps/server/chromium/build.sh
package_dir=$(mktemp -d -t graffitty-package)
python3 packaging/macos/package_macos.py --output "$package_dir/Graffitty.app"
python3 packaging/macos/check-package.py "$package_dir/Graffitty.app"
python3 packaging/macos/archive.py "$package_dir/Graffitty.app" "$package_dir/Graffitty.xcarchive"
xcodebuild -exportArchive -archivePath "$package_dir/Graffitty.xcarchive" \
  -exportOptionsPlist "$package_dir/Graffitty.export.plist" \
  -exportPath "$package_dir/upload" -allowProvisioningUpdates
```

Sign in to the developer team in Xcode before uploading. Once Apple approves the app, export the stapled copy. If Xcode reports that processing is still in progress, retry the export later.

```sh
xcodebuild -exportNotarizedApp -archivePath "$package_dir/Graffitty.xcarchive" \
  -exportPath "$package_dir/notarized"
app="$package_dir/notarized/Graffitty.app"
xcrun stapler validate "$app"
spctl --assess --type execute --verbose=2 "$app"
python3 packaging/macos/check-package.py "$app"
dmg=dist/graffitty-macos-arm64.dmg
bash packaging/macos/build-dmg.sh "$app" "$dmg"
COPYFILE_DISABLE=1 tar -czf dist/graffitty-macos-arm64.tar.gz -C "$package_dir/notarized" Graffitty.app
```

The disk image has its own signature. Before public distribution, submit it with a configured notary profile. Generate release checksums after stapling.

```sh
xcrun notarytool submit "$dmg" --keychain-profile "$NOTARY_PROFILE" --wait
xcrun stapler staple "$dmg"
xcrun stapler validate "$dmg"
spctl --assess --type open --context context:primary-signature --verbose=2 "$dmg"
```

- Stage outside the repository so Spotlight does not index a second app.
- Use a new output path.
- The archive must contain `Graffitty.app` at its root.
- `COPYFILE_DISABLE=1` keeps Finder metadata (`._*` files) out of the archive; the signature needs none of it.
- The main package requires a signing identity. `install.sh` downloads with `curl`, which leaves no quarantine flag, and clears one if present.
- **Keep a stable identity across rebuilds.** Set `GRAFFITTY_MACOS_SIGN_IDENTITY` to the same code-signing certificate for every build. Find its hash or name with `security find-identity -v -p codesigning`. The packager signs the bundled `gft` server separately before sealing the app. Both need a stable identity for macOS to recognize prior grants.
- **Check repeated Keychain prompts.** Before replacing a certificate-signed installation, compare the installed and staged signing requirements. The check covers the app, bundled server and any Godot runtime without opening any Keychain items. It also checks the microphone entitlement on the staged app and its Godot runtime.

  ```sh
  python3 packaging/macos/check_update_signing.py /Applications/Graffitty.app "$package_dir/Graffitty.app"
  ```

  Ad hoc builds can lose access when the code hash changes. A matching signature alone does not grant access to an item.

## Graffitty Godot for regression tests

Keep this bundle separate from the release archive.

```sh
python3 packaging/macos/package_macos.py --template "$HOME/Library/Application Support/Godot/export_templates/4.8.stable/macos.zip" --output "$package_dir/Graffitty Godot.app"
python3 packaging/macos/check-package.py "$package_dir/Graffitty Godot.app"
```

## Check the desktop identity change

Graffitty uses `com.graffitty.app` and its bundled CLI uses `com.graffitty.app.gft`.
Keep the installation path unchanged. The installer verifies the incoming
bundle and CLI independently of the installed ID. Compare signing requirements
with `check_update_signing.py` only for updates within one identity. During
the cutover, test an earlier signed app in an isolated directory with
`--previous-app /Applications/Graffitty.app` on the install test below.
Check microphone and Keychain access separately after switching identities.

## Validate and install locally

```sh
python3 tests/platform/macos/macos_bundle_replacement_e2e.py "/path/to/Graffitty Godot.app" --evidence /path/to/new-evidence
python3 tests/platform/macos/macos_install_script_e2e.py --archive dist/graffitty-macos-arm64.tar.gz
```

The second runs `install.sh` against the archive into a private folder. It opens a
Graffitty window and checks that a running terminal survives a same-tag replacement.

Before moving the staged bundle into `/Applications/Graffitty.app`:

1. Unregister the staged copy with `lsregister -u`.
2. Replace the installed copy in place; do not keep a second app.
3. To switch live sessions and open windows onto the new build, run `gft server restart --relaunch` (or the installed `gft internal update finish`, which saves a checkpoint, restarts the server as the new build and reopens open windows). `install.sh` does steps 1–2 by default and runs `gft internal update finish` when `GRAFFITTY_HANDOFF=1` (for example via `gft self update`).
4. Verify sessions survived and new panes can open.

**Recovering corrupted icons after an upgrade:** if a local window stayed open across a bundle replacement (for example after an install-only update or a plain `gft server restart`), it still reads the replaced `.pck` using its old file offsets, which causes corrupted icons. Run `gft server restart --relaunch` to restart the server without closing terminals and reopen local windows against the new `.pck`.

`check-package.py` also verifies the Finder **Open in Graffitty** service declaration.

## Publish

Follow [Publish a release](packaging.md#publish-a-release): upload
`graffitty-macos-arm64.tar.gz` with the other platforms' archives and write the
release's entry in the listing.

- `install.sh` reads the archive's checksum from the listing and refuses an archive without a matching entry.
- The app's `gft --version` must equal the tag without its `v`. The installer records the verified archive hash in the app directory's `com.graffitty.archive-sha256` extended attribute so it can recognize the installed build without changing the signed contents.

## External worlds

World packs are distributed separately from app updates. Each world repository
builds and releases its own pack; `tools/build_packs.gd` builds only the host.
For Bistro, see the [bistro-world README](https://github.com/graffitty/bistro-world#build-the-pack).

Keep each `.pck` and matching `.json` together. See [Add a downloaded world](../../customize/configuration-workspace.md#add-a-downloaded-world) for installation.
