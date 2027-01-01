#!/usr/bin/env python3
"""Stage the CPU inference runtime beside a Windows x64 executable."""

import argparse
import hashlib
import io
import os
from pathlib import Path
import shutil
import subprocess
import urllib.request
import zipfile

VERSION = "1.24.4"
NAME = f"onnxruntime-win-x64-{VERSION}"
SHA256 = "d2319fddfb6ea4db99ccc4b60c85c517bcd855721f5daa6a06d40d7cb2ee2357"
FILES = {
    "lib/onnxruntime.dll": "onnxruntime.dll",
    "lib/onnxruntime_providers_shared.dll": "onnxruntime_providers_shared.dll",
    "LICENSE": "licenses/onnxruntime-LICENSE.txt",
    "ThirdPartyNotices.txt": "licenses/onnxruntime-ThirdPartyNotices.txt",
}
CRT = ("msvcp140.dll", "msvcp140_1.dll", "vcruntime140.dll", "vcruntime140_1.dll")


def redist() -> Path:
    """Find the app-local VC runtime from the build toolchain."""
    if root := os.environ.get("VCToolsRedistDir"):
        roots = [Path(root)]
    else:
        vswhere = Path(os.environ["ProgramFiles(x86)"]) / "Microsoft Visual Studio/Installer/vswhere.exe"
        install = subprocess.check_output([
            str(vswhere), "-latest", "-products", "*", "-requires",
            "Microsoft.VisualStudio.Component.VC.Tools.x86.x64", "-property", "installationPath", "-utf8",
        ]).decode("utf-8-sig").strip()
        if not install:
            raise RuntimeError("Missing Visual Studio C++ build tools")
        roots = sorted(
            (Path(install) / "VC/Redist/MSVC").glob("14.*"),
            key=lambda p: tuple(int(x) for x in p.name.split(".") if x.isdigit()),
            reverse=True,
        )
    for root in roots:
        for directory in root.glob("x64/Microsoft.VC14*.CRT"):
            if all((directory / dll).is_file() for dll in CRT):
                return directory
    raise RuntimeError("Missing x64 Visual C++ redistributable. Check VCToolsRedistDir.")


def stage_onnx(destination: Path) -> None:
    runtime = redist()
    package = Path(__file__).resolve().parents[2] / ".cache/onnxruntime" / f"{NAME}.zip"
    if package.is_file():
        data = package.read_bytes()
    else:
        url = f"https://github.com/microsoft/onnxruntime/releases/download/v{VERSION}/{NAME}.zip"
        with urllib.request.urlopen(url, timeout=120) as response:
            data = response.read()
    if hashlib.sha256(data).hexdigest() != SHA256:
        raise RuntimeError(f"ONNX Runtime checksum mismatch. Check {package}")
    if not package.exists():
        package.parent.mkdir(parents=True, exist_ok=True)
        package.write_bytes(data)
    (destination / "licenses").mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        for member, name in FILES.items():
            (destination / name).write_bytes(archive.read(f"{NAME}/{member}"))
    for dll in CRT:
        shutil.copy2(runtime / dll, destination / dll)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("destination", type=Path)
    stage_onnx(parser.parse_args().destination)
