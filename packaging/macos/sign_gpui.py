#!/usr/bin/env python3
"""Sign a staged GPUI release with microphone access for dictation and camera access for hand gestures."""

import argparse
import os
from pathlib import Path
import plistlib
import subprocess
import tempfile

from check_update_signing import AUDIO_INPUT, CAMERA, check_microphone


def sign(app, identity):
    contents = app / "Contents"
    info = plistlib.loads((contents / "Info.plist").read_bytes())
    if info.get("CFBundleIdentifier") != "com.graffitty.app" or not info.get("NSMicrophoneUsageDescription", "").strip():
        raise ValueError("Expected a GPUI bundle with a microphone usage description")
    command = ["codesign", "--force", "--sign", identity, "--timestamp", "--options", "runtime"]
    # The outer signature seals Resources as data. Sign embedded code first.
    runtime = contents / "Resources/graffitty"
    nvim = runtime / "filetree/nvim"
    if nvim.exists():
        for binary in [*sorted(nvim.rglob("*.so")), nvim / "bin/nvim"]:
            subprocess.run([*command, binary], check=True)
    host = runtime / "Chromium GPU Host.app"
    if host.exists():
        frameworks = host / "Contents/Frameworks"
        cef = frameworks / "Chromium Embedded Framework.framework"
        for library in sorted((cef / "Versions/A/Libraries").glob("*.dylib")):
            subprocess.run([*command, library], check=True)
        subprocess.run([*command, cef], check=True)
        with tempfile.TemporaryDirectory() as folder:
            jit = Path(folder) / "renderer.plist"
            jit.write_bytes(plistlib.dumps({"com.apple.security.cs.allow-jit": True}))
            for helper in sorted(frameworks.glob("*Helper*.app")):
                flags = ["--entitlements", jit] if "(Renderer)" in helper.name else []
                subprocess.run([*command, *flags, helper], check=True)
        subprocess.run([*command, host], check=True)
    for library in sorted((contents / "Frameworks/Libraries").glob("*.dylib")):
        subprocess.run([*command, library], check=True)
    subprocess.run([*command, "-i", "com.graffitty.app.gft", contents / "Resources/graffitty/tools/gft"], check=True)
    with tempfile.TemporaryDirectory() as folder:
        permissions = Path(folder) / "gpui.plist"
        permissions.write_bytes(plistlib.dumps({AUDIO_INPUT: True, CAMERA: True}))
        subprocess.run([*command, "--entitlements", permissions, app], check=True)
    subprocess.run(["codesign", "--verify", "--deep", "--strict", app], check=True)
    check_microphone(app)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("app", type=Path)
    parser.add_argument("--identity", default=os.environ.get("GRAFFITTY_MACOS_SIGN_IDENTITY"))
    args = parser.parse_args()
    if not args.identity:
        parser.error("Supply --identity or GRAFFITTY_MACOS_SIGN_IDENTITY")
    sign(args.app.resolve(), args.identity)
