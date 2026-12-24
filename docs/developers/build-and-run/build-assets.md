# Build assets

Unpack the release's `graffitty-build-assets.zip` at the repository root, then
build. You do not need DVC access.

```sh
git checkout v0.0.17
unzip graffitty-build-assets.zip
```

| Folder | Holds |
| --- | --- |
| `assets/`, `fonts/`, `apps/cli/assets/parallel/` | Icons, branding, fonts and CLI artwork |
| `fork/cef/artifacts/<platform>/` | Chromium for macOS, Windows and Linux desktop builds |
| `crates/terminal-core/tests/copy-mode/neovim.json` | Recorded Neovim answers for the copy mode test |

- On Windows, the build also needs the [public CEF SDK](cef-artifacts.md).
- `build-assets-manifest.json` records the release commit and every file's path,
  size, MD5 (as DVC records it) and SHA-256.

## Make the zip

1. Restore the DVC files listed in `tools/build_assets_zip.py`.
2. Run the tool. It stops if any file differs from the tag's `.dvc` files:

```sh
python3 tools/build_assets_zip.py --version v0.0.17
```

3. Check the printed folders, then upload `dist/graffitty-build-assets.zip` to the
   GitHub release.

Use `--data DIR` when the files are restored outside this checkout. Demo videos
and documentation media are not included.
