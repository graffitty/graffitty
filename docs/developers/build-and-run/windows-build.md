# Windows builds

## Requirements

- x64 Windows.
- MSVC C++ build tools and a Windows SDK.
- Rust 1.96.0 or later and Zig 0.17.1 on PATH.
- A normal, **non-elevated desktop terminal launched by Explorer** for GUI and live-agent tests.

SSH service launches do not reproduce desktop input or GPU behavior. A working terminal or agent badge alone does not verify Ctrl+C or graph delivery.

## Build and launch

From PowerShell in the repository root:

```powershell
rustup toolchain install 1.96.0
mise run windows:build
mise run dev
```

For subsequent changes:

| Change | Command |
| --- | --- |
| CLI/server | `mise run core:build` |
| App, CLI and native dependencies | `mise run windows:build` |
| Build and launch | `mise run dev` |

See [development launches](development-launches.md) for restart choices and [Windows Chromium](../internals/windows-chromium.md) for browser builds.

## Release archive

Requires the Chromium runtime. This builds the app and the bundle first:

```powershell
mise run windows:archive
```

To pack an already prepared bundle:

```powershell
uv run packaging/windows/build_archive.py --bundle dist/windows
```

- Output: `dist/installers/graffitty-windows-x64.zip` and its `SHA256SUMS` line.
- `packaging/install.ps1` installs versioned releases under `%USERPROFILE%\.graffitty\packages\standalone\releases\<version>-<unique>` and points both `standalone\current` and the stable path `%LOCALAPPDATA%\Programs\Graffitty` to the active release.
- Signing is not configured; the executables are unsigned.
- See [Windows packaging](packaging-windows.md) for checksums and publication.

`mise run windows:installer -- --version 0.1.0` still compiles an Inno Setup
installer from the same bundle (requires Inno Setup 6). Releases do not publish
it.

### Validate the packaged app

1. Unpack `dist/installers/graffitty-windows-x64.zip` into an empty folder.
2. On the logged-in desktop, open `Graffitty.exe` and type in a pane.

SSH sessions and headless compilation do not verify the window frame or the
Direct3D swap chain.

See [test isolation, runtime limits, and recordings](windows-testing.md).
