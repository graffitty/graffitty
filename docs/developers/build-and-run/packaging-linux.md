# Linux desktop packaging

Build one bundle per CPU, **ARM64** and **x86_64**. Linux bundles need glibc 2.35 or later; musl is not supported, because CEF (Chromium) has no musl build and the session server needs Chromium.

## Requirements

- Docker or a compatible engine.
- Required DVC inputs: assets, CLI assets, extension fonts and the CEF SDK for the CPU (`fork/cef/artifacts/linux-x64` or `linux-arm64`).
- Prefer a native runner for each architecture. Emulation needs host binfmt support.

The build image is Ubuntu 22.04, so bundles require glibc 2.35 or later. Keep this baseline unless deliberately raising the supported minimum.
Bundles use the system's C++ runtime (`libstdc++`, `libgcc_s`) and never ship their own: the system's GPU drivers load into Graffitty's processes and need the system's copy. `abi.py` caps what the bundle requires at Ubuntu 22.04's `GLIBCXX_3.4.30` and `CXXABI_1.3.13`.

## Build

```sh
python3 packaging/linux/build_container.py --arch arm64
```

Repeat with `--arch x86_64` on an x86_64 runner.

- Output folder: `dist/linux-<arch>/`.
- Release archive: `dist/graffitty-linux-<arch>.tar.gz`.
- Dependency and ABI audit: `build.json` and `DEPENDENCIES.txt`.
- Bundles include the Chromium runtime (`chromium-linux/`): the pinned CEF SDK, checked against `SHA256SUMS-sdk-files`, and the Graffitty host built against it. It takes Google Chrome's usual libraries (NSS, glib, ATK, cairo, pango, cups, ALSA) from the system, as Chrome does; `DEPENDENCIES.txt` marks them.
- Builds use an isolated source snapshot, including current edits.
- `--resume build/linux-containers/<workspace>` reuses that snapshot; later checkout edits are **not** copied in.
- A build cache per CPU makes repeat builds much faster. It keeps the Rust toolchain and Cargo downloads, Cargo's build output, Zig, and the pinned Godot, AccessKit and Neovim checkouts with their compiled objects. The source still comes from a fresh snapshot every time. Default location: `~/.cache/graffitty/linux-build/linux-<arch>` (`~/Library/Caches/...` on macOS); `--cache DIR` picks another.
- `--fresh` builds everything from scratch without the cache, and leaves the cache untouched. Delete the cache folder to reclaim its space (several GB per CPU).
- Builds sharing one cache cannot run at the same time; the second one stops with a message.

### Prepared native environment

The container handles staging. To export manually:

```sh
python3 packaging/linux/prepare_bundle.py \
  --gpui target/aarch64-unknown-linux-gnu/release/graffitty-gpui \
  --server target/aarch64-unknown-linux-gnu/release/gft \
  --chromium-runtime /path/to/complete/runtime
```

First build the release desktop binary and CLI for the same CPU, build the filetree runtime with `tools/build_filetree_runtime.py --neovim-prefix ...`, and build the Chromium host with `apps/server/chromium/build-linux.sh`.

## Chromium runtime

Every bundle includes CEF; the exporter requires `--chromium-runtime`. The folder must hold `graffitty_chromium`, `libcef.so`, resources and runtime licences. The exporter also rejects any ELF that links musl.

- [Cached Linux CEF artifacts](cef-artifacts.md) exist for x64 and ARM64.
- ARM64 is build verified; application acceptance remains pending.

See [release validation, publication, and install layout](linux-release-checks.md).

## Godot regression builds

Use `--godot-regression` only for comparisons. Keep the resulting
`dist/godot-linux-<arch>/` and `graffitty-godot-linux-<arch>.tar.gz`
separate from the public release. Stage the matching Godot extension
before a manual export.

Regression bundles use the Godot release pinned in `mise.toml` (`4.8-stable`). The
build checks out that tag and builds the editor and export template with two
patches:

- `frontends/godot/modules/graffitty_wayland_frame/wayland-decorations.patch`
- `packaging/linux/godot-linux-ime.patch`: input methods keep working across
  window focus changes on X11 and Wayland, and Wayland reports window focus from
  the keyboard rather than the pointer. See [Korean input](../internals/korean-input.md#linux).

The Linux editor and export template include the `graffitty_wayland_frame`
Godot module from `frontends/godot/modules`. It reads the tiled edges that
Godot receives from xdg-shell or libdecor and sets the corresponding Wayland
surface input region. A stock 4.8 editor can preview the corner shader but
does not expose these two Wayland operations.
