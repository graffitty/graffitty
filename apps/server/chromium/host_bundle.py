#!/usr/bin/env python3
"""Lay out the macOS Chromium host app: its folders and Info.plist files.

    python3 apps/server/chromium/host_bundle.py "dist/Chromium GPU Host.app"

`build.sh` adds the framework and the programs. Running this again on a finished
bundle only rewrites the Info.plist files.
"""
import pathlib
import plistlib
import sys

IDENTIFIER = "dev.graffitty.chromium-gpu"
# Chromium finds the variants from host.mm's browser_subprocess_path. macOS shows
# these names in notification and privacy prompts and in Activity Monitor.
HELPERS = ("", " (Alerts)", " (GPU)", " (Plugin)", " (Renderer)")


def info(executable: str, name: str, identifier: str, **extra) -> dict:
    return {
        "CFBundleExecutable": executable,
        "CFBundleIdentifier": identifier,
        "CFBundleName": name,
        "CFBundlePackageType": "APPL",
        "LSMinimumSystemVersion": "12.0",
        "NSCameraUsageDescription": "Allow browser pages you approve to use the camera.",
        "NSHighResolutionCapable": True,
        "NSMicrophoneUsageDescription": "Allow browser pages you approve to use the microphone.",
        **extra,
    }


def lay_out(app: pathlib.Path, plist: dict) -> None:
    (app / "Contents/MacOS").mkdir(parents=True, exist_ok=True)
    (app / "Contents/Info.plist").write_bytes(plistlib.dumps(plist))


def write_host(app: pathlib.Path) -> None:
    # Chromium uses LSUIElement to infer helper framework paths, so only the
    # helpers may set it. The host hides itself with
    # NSApplicationActivationPolicyAccessory; LSBackgroundOnly also keeps it out
    # of the Dock before main() runs.
    lay_out(app, info("probe", "Chromium GPU Host", IDENTIFIER, LSBackgroundOnly=True))
    (app / "Contents/Resources").mkdir(exist_ok=True)
    for suffix in HELPERS:
        name = "Graffitty Helper" + suffix
        variant = suffix.strip(" ()").lower()
        identifier = ".".join(filter(None, (IDENTIFIER, "helper", variant)))
        lay_out(app / "Contents/Frameworks" / (name + ".app"), info(name, name, identifier, LSUIElement=True))


if __name__ == "__main__":
    write_host(pathlib.Path(sys.argv[1]))
