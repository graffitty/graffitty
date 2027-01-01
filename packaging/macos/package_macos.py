#!/usr/bin/env python3
"""Assemble the app from built Graffitty artifacts and the prebuilt CEF host."""

import argparse
import json
import os
import pathlib
import plistlib
import re
import shutil
import subprocess
import sys

from bundle_dylibs import bundle as bundle_dylibs, macho
from sign_gpui import sign

ROOT = pathlib.Path(__file__).resolve().parents[2]


def verify_mach_objects(output: pathlib.Path) -> None:
    # `--deep` verification skips code under Contents/Resources: check every
    # Mach-O file on its own, as macOS does when it maps one.
    broken = [path for path in output.rglob("*")
              if path.is_file() and not path.is_symlink() and macho(path)
              and subprocess.run(["codesign", "--verify", "--strict", str(path)],
                                 stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode]
    if broken:
        raise SystemExit("Invalid code signatures:\n" + "\n".join(str(path) for path in broken))


def bundle_version(reported: str) -> dict[str, str]:
    """The Info.plist versions for what `gft --version` reports, such as
    `gft 0.0.20`. The bundle number grows with every release."""
    found = re.search(r"\bv?(\d+)\.(\d+)\.(\d+)", reported)
    if not found:
        raise SystemExit(f"gft reports no version: {reported!r}")
    major, minor, patch = map(int, found.groups())
    return {
        "CFBundleShortVersionString": f"{major}.{minor}.{patch}",
        "CFBundleVersion": str(major * 1_000_000 + minor * 1_000 + patch),
    }


def ensure_chromium_executables(staged_host: pathlib.Path) -> None:
    # Copies from build caches may lack execute permission. Only change staged binaries.
    for bundle in [staged_host, *(staged_host / "Contents/Frameworks").glob("*Helper*.app")]:
        name = plistlib.loads((bundle / "Contents/Info.plist").read_bytes())["CFBundleExecutable"]
        binary = bundle / "Contents/MacOS" / name
        if not binary.is_file() or binary.is_symlink() or binary.parent != bundle / "Contents/MacOS":
            raise SystemExit(f"Invalid Chromium executable: {binary}")
        binary.chmod(binary.stat().st_mode | 0o100)


def assemble(output: pathlib.Path) -> None:
    dist = ROOT / "dist"
    host_relative = pathlib.Path((dist / "chromium-host-path.txt").read_text().strip())
    if host_relative.is_absolute() or ".." in host_relative.parts:
        raise SystemExit("Invalid chromium host path")
    host = dist / host_relative.parents[2]
    gpui = ROOT / "target/release/graffitty-gpui"
    for path in [
        gpui,
        dist / "tools/gft",
        dist / "filetree/manifest.json",
        host / "Contents/MacOS/probe",
        host / "Contents/Resources/custom-cef-source.txt",
        ROOT / "assets/branding/exports/graffitty.icns",
    ]:
        if not path.is_file():
            raise SystemExit(f"Missing built input: {path}")
    if output.exists():
        raise SystemExit(f"Refusing to overwrite {output}")
    if not json.loads((dist / "filetree/manifest.json").read_text())["platform"].startswith("macos-"):
        raise SystemExit("Build dist/filetree for macOS with tools/build_filetree_runtime.py")
    # A prebuilt host must include current CEF sources, even when packaging
    # without rebuilding the host. Check before creating the output bundle.
    subprocess.run([
        sys.executable, str(ROOT / "apps/server/chromium/install_framework.py"),
        "--check", str(host),
    ], check=True)
    macos = output / "Contents/MacOS"
    resources = output / "Contents/Resources"
    runtime = resources / "graffitty"
    macos.mkdir(parents=True)
    runtime.mkdir(parents=True)
    shutil.copy2(gpui, macos / "Graffitty")
    (macos / "gft").symlink_to("../Resources/graffitty/tools/gft")
    shutil.copy2(ROOT / "assets/branding/exports/graffitty.icns", resources / "Graffitty.icns")
    tools = runtime / "tools"
    tools.mkdir()
    for name in ["gft", "install_shell_integration.py"]:
        shutil.copy2(dist / "tools" / name, tools / name)
    # gft-gui is gft under another name, never a second copy of it.
    (tools / "gft-gui").symlink_to("gft")
    shutil.copytree(dist / "tools/shell-integration", tools / "shell-integration", symlinks=True)
    shutil.copytree(dist / "skills", runtime / "skills", symlinks=True)
    # Read-only bundled filetree (tools/build_filetree_runtime.py), found beside tools/gft.
    shutil.copytree(dist / "filetree", runtime / "filetree", symlinks=True)
    staged_host = runtime / "Chromium GPU Host.app"
    shutil.copytree(host, staged_host, symlinks=True)
    ensure_chromium_executables(staged_host)
    (runtime / "chromium-host-path.txt").write_text(
        "Chromium GPU Host.app/Contents/MacOS/probe\n"
    )
    info = {
        "CFBundleExecutable": "Graffitty",
        "CFBundleIdentifier": "com.graffitty.app",
        "CFBundleName": "Graffitty",
        "CFBundleDisplayName": "Graffitty",
        "CFBundleIconFile": "Graffitty.icns",
        "CFBundlePackageType": "APPL",
        **bundle_version(subprocess.check_output([tools / "gft", "--version"], text=True)),
        "LSMinimumSystemVersion": "12.0",
        "NSHighResolutionCapable": True,
        "NSServices": [{
            "NSMenuItem": {"default": "Open in Graffitty"},
            "NSMessage": "openFolders",
            "NSPortName": "Graffitty",
            "NSSendTypes": ["NSFilenamesPboardType"],
            "NSSendFileTypes": ["public.folder"],
            "NSRequiredContext": {"NSApplicationIdentifier": "com.apple.finder"},
        }],
        "NSMicrophoneUsageDescription": "Graffitty uses the microphone when you dictate text into a pane.",
        # Same text as frontends/gpui/build.rs. Hand gestures are experimental.
        "NSCameraUsageDescription": "Graffitty uses the camera when you turn on hand gestures.",
    }
    (output / "Contents/Info.plist").write_bytes(plistlib.dumps(info))
    licenses = resources / "Licenses"
    licenses.mkdir()
    for path in [
        ROOT / "fork/cef/artifacts/macos-arm64/sdk/LICENSE.txt",
        ROOT / "licenses/godotty-MIT.txt",
        # Hand tracking links ONNX Runtime. The hand model is a separate download with its own notice.
        ROOT / "licenses/onnxruntime-MIT.txt",
        ROOT / "fork/portable-pty/LICENSE",
        ROOT / ".cache/chromium-video/aarch64-apple-darwin/COPYING.LGPLv2.1",
    ]:
        if path.is_file():
            shutil.copy2(path, licenses / (path.parent.name + "-" + path.name))
    for path in sorted((dist / "filetree/licenses").iterdir()):
        shutil.copy2(path, licenses / ("filetree-" + path.name))
    # Graffitty's own license and notice (godotty's MIT notice is copied above).
    for name in ("LICENSE", "NOTICE"):
        shutil.copy2(ROOT / name, licenses / f"Graffitty-{name}.txt")
    # Resolve developer-installed dylibs on staged copies before signing.
    bundle_dylibs(output)
    sign(output, os.environ["GRAFFITTY_MACOS_SIGN_IDENTITY"])
    verify_mach_objects(output)
    print(output)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", required=True, type=pathlib.Path)
    args = parser.parse_args()
    assemble(args.output.resolve())
