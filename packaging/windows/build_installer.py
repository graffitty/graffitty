#!/usr/bin/env python3
"""Compile a per-user Windows installer from an exported Graffitty bundle."""

import argparse
import hashlib
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess

from stage_onnx import CRT, FILES

ROOT = Path(__file__).resolve().parents[2]
REQUIRED = (
    "Graffitty.exe",
    *FILES.values(),
    *CRT,
    "tools/gft.exe",
    "tools/gft-gui.cmd",
    "tools/conpty.dll",
    "tools/OpenConsole.exe",
    "licenses/conpty-LICENSE.txt",
    "licenses/FFmpeg-COPYING.LGPLv2.1",
    "chromium-windows/graffitty_chromium.exe",
    "chromium-windows/graffitty_chromium.dll",
    "chromium-windows/libcef.dll",
    "chromium-windows/icudtl.dat",
    "chromium-host-path.txt",
)


def validate_bundle(bundle: Path) -> None:
    missing = [name for name in REQUIRED if not (bundle / name).is_file()]
    if missing:
        raise ValueError("Incomplete Windows bundle: " + ", ".join(missing))
    if (
        bundle / "chromium-host-path.txt"
    ).read_text().strip() != "chromium-windows/graffitty_chromium.exe":
        raise ValueError(
            "Chromium host pointer must be relative to the installed bundle"
        )
    for name in REQUIRED:
        path = bundle / name
        if path.suffix in (".exe", ".dll"):
            with path.open("rb") as file:
                if file.read(2) != b"MZ":
                    raise ValueError(f"Not a Windows executable: {name}")
    for path in bundle.rglob("*"):
        if path.name == "worlds":
            raise ValueError(f"External worlds must not be bundled: {path}")
        if path.is_symlink():
            raise ValueError(f"Installer payload must not contain symlinks: {path}")
        if path.name in {
            ".git",
            ".dvc",
            "target",
            "node_modules",
            "auth.json",
            "remote-auth.json",  # Old private files must not enter installer payloads.
            "server.json",
        }:
            raise ValueError(
                f"Unexpected development or private file in payload: {path}"
            )


def check_app(app: bytes) -> None:
    """The app must open without a terminal window, and carry its icon."""
    pe = struct.unpack_from("<I", app, 0x3C)[0]
    sections, optional_size = struct.unpack_from("<H12xH", app, pe + 6)
    optional = pe + 24
    if struct.unpack_from("<H", app, optional + 68)[0] != 2:
        raise ValueError("Graffitty.exe is a console program: it would open a terminal window")
    resources = struct.unpack_from("<I", app, optional + 112 + 2 * 8)[0]
    for index in range(sections):
        size, address, _, start = struct.unpack_from("<4I", app, optional + optional_size + 40 * index + 8)
        if resources and address <= resources < address + size:
            root = start + resources - address
            named, numbered = struct.unpack_from("<2H", app, root + 12)
            types = [struct.unpack_from("<I", app, root + 16 + 8 * entry)[0] for entry in range(named + numbered)]
            if 14 in types:  # RT_GROUP_ICON
                return
    raise ValueError("Graffitty.exe has no icon")


def find_compiler() -> str:
    if compiler := shutil.which("ISCC.exe"):
        return compiler
    for variable, suffix in (
        ("LOCALAPPDATA", "Programs/Inno Setup 6/ISCC.exe"),
        ("ProgramFiles(x86)", "Inno Setup 6/ISCC.exe"),
        ("ProgramFiles", "Inno Setup 6/ISCC.exe"),
    ):
        if base := os.environ.get(variable):
            candidate = Path(base) / suffix
            if candidate.is_file():
                return str(candidate)
    raise FileNotFoundError("Install Inno Setup 6 or pass --iscc /path/to/ISCC.exe")


def write_release_checksum(installer: Path) -> Path:
    """Update this asset's entry while retaining other release assets."""
    manifest = installer.parent / "SHA256SUMS"
    with installer.open("rb") as source:
        digest = hashlib.sha256()
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(chunk)
    lines = manifest.read_text().splitlines() if manifest.exists() else []
    lines = [line for line in lines
             if not (len(line.split()) == 2
                     and line.split()[1].removeprefix("*").removeprefix("./") == installer.name)]
    lines.append(f"{digest.hexdigest()}  {installer.name}")
    temporary = manifest.with_suffix(".tmp")
    temporary.write_text("\n".join(lines) + "\n")
    temporary.replace(manifest)
    return manifest


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bundle", type=Path, default=ROOT / "dist/windows")
    parser.add_argument("--version", required=True)
    parser.add_argument("--output", type=Path, default=ROOT / "dist/installers")
    parser.add_argument("--iscc")
    args = parser.parse_args()
    if not re.fullmatch(r"\d+\.\d+\.\d+(?:[.-][A-Za-z0-9.-]+)?", args.version):
        parser.error("--version must be a filename-safe version such as 0.1.0")
    bundle = args.bundle.resolve()
    validate_bundle(bundle)
    args.output.mkdir(parents=True, exist_ok=True)
    subprocess.run(
        [
            args.iscc or find_compiler(),
            f"/DPayloadDir={bundle}",
            f"/DAppVersion={args.version}",
            f"/DOutputDir={args.output.resolve()}",
            str(Path(__file__).with_name("graffitty.iss")),
        ],
        check=True,
    )
    installer = args.output / f"Graffitty-{args.version}-windows-x64-setup.exe"
    if not installer.is_file():
        raise RuntimeError(
            "Compiler returned successfully without producing the installer"
        )
    print(installer)
    print(write_release_checksum(installer))


if __name__ == "__main__":
    main()
