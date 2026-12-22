#!/usr/bin/env python3
"""Check the installed app's layout and native chromium provenance."""

import os
import pathlib
import plistlib
import subprocess
import sys

app = pathlib.Path(sys.argv[1]).resolve()
info = plistlib.loads((app / "Contents/Info.plist").read_bytes())
assert info["CFBundleExecutable"] == "Graffitty"
identifier = info["CFBundleIdentifier"]
assert identifier in {"com.graffitty.app", "com.graffitty.app.godot"}
godot = identifier.endswith(".godot")
name = "Graffitty Godot" if godot else "Graffitty"
assert info["CFBundleName"] == info["CFBundleDisplayName"] == name
assert info["NSServices"] == [{
    "NSMenuItem": {"default": f"Open in {name}"},
    "NSMessage": "openFolders",
    "NSPortName": name,
    "NSSendTypes": ["NSFilenamesPboardType"],
    "NSSendFileTypes": ["public.folder"],
    "NSRequiredContext": {"NSApplicationIdentifier": "com.apple.finder"},
}], "Missing or incorrect Finder Service declaration"
root = app / "Contents/Resources/graffitty"
if godot:
    assert (app / "Contents/Resources/GraffittyRuntime.pck").resolve() == root / "terminal.pck"
    assert (app / "Contents/Frameworks/addons").resolve() == root / "addons"
else:
    assert (app / "Contents/MacOS/gft").resolve() == root / "tools/gft"
    assert not (app / "Contents/MacOS/GraffittyRuntime").exists()
    assert not (root / "terminal.pck").exists()


# A valid ad hoc signature on the server still loses Keychain grants on rebuild.
def requirement(binary):
    result = subprocess.run(["codesign", "-dr-", str(binary)], check=True,
                            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    return next(line for line in result.stdout.splitlines() if "designated =>" in line)


app_rule = requirement(app)
if not app_rule.startswith("#"):
    server_rule = requirement(root / "tools/gft")
    assert not server_rule.startswith("#"), "Bundled gft needs a stable signing identity"
    expected = app_rule.split("=> ", 1)[1].replace(
        f'"{identifier}"', f'"{identifier}.gft"'
    )
    subprocess.run(["codesign", "--verify", "--strict", "-R=" + expected,
                    str(root / "tools/gft")], check=True)

for name in [
    *(["terminal.pck", "addons/graffitty/bin/libgraffitty.macos.dylib"] if godot else []),
    "tools/gft-gui",
    "tools/gft",
    "skills/terminal-chromium/SKILL.md",
    "skills/graffitty/SKILL.md",
]:
    assert (root / name).is_file(), name
assert os.readlink(root / "tools/gft-gui") == "gft", "gft-gui must be a link to gft, not a copy"
assert not (root / "worlds").exists(), "Worlds are external resources selected by user config"
host = root / "Chromium GPU Host.app"
assert (host / "Contents/MacOS/probe").is_file()
helpers = list((host / "Contents/Frameworks").glob("*Helper*.app"))
assert len(helpers) == 5, "Missing Chromium subprocess bundles"
for bundle in [host, *helpers]:
    name = plistlib.loads((bundle / "Contents/Info.plist").read_bytes())["CFBundleExecutable"]
    binary = bundle / "Contents/MacOS" / name
    assert binary.is_file() and os.access(binary, os.X_OK), f"Cannot execute {binary}"
assert (
    host
    / "Contents/Frameworks/Chromium Embedded Framework.framework/Versions/A/Chromium Embedded Framework"
).is_file()
assert "sha256=" in (host / "Contents/Resources/custom-cef-source.txt").read_text()
assert (
    root / "chromium-host-path.txt"
).read_text().strip() == "Chromium GPU Host.app/Contents/MacOS/probe"
assert (app / "Contents/Resources/Graffitty.icns").read_bytes()[:4] == b"icns"
if godot:
    subprocess.run(
        [str(app / "Contents/MacOS/Graffitty"), "--help"],
        check=True,
        stdout=subprocess.DEVNULL,
    )
    subprocess.run([str(app / "Contents/MacOS/GraffittyRuntime"), "--version"], check=True)
subprocess.run([str(root / "tools/gft"), "node", "parallel", "--help"], check=True, stdout=subprocess.DEVNULL)
subprocess.run([str(root / "tools/gft-gui"), "--help"], check=True, stdout=subprocess.DEVNULL)
subprocess.run([str(root / "tools/gft"), "server", "--help"], check=True, stdout=subprocess.DEVNULL)
subprocess.run([
    sys.executable,
    str(pathlib.Path(__file__).resolve().parents[2] / "tests/chromium/chromium_nested_bundle_e2e.py"),
    str(host), "--select-menu",
], check=True)
print("GRAFFITTY_PACKAGE_PASS")
