#!/usr/bin/env python3
"""Check a staged Mac update against the installed app's signing requirements."""

import argparse
from pathlib import Path
import plistlib
import subprocess

# Each process can request its own Keychain access.
CLIENTS = {
    "com.graffitty.app.godot": (".", "Contents/MacOS/GraffittyRuntime", "Contents/Resources/graffitty/tools/gft"),
    "com.graffitty.app": (".", "Contents/Resources/graffitty/tools/gft"),
}


def codesign(path, *options):
    return subprocess.run(
        ["codesign", *options, str(path)], check=True, text=True,
        stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
    ).stdout


def requirement(path):
    output = codesign(path, "--display", "-r-")
    for line in output.splitlines():
        if line.startswith("designated => "):
            return line.removeprefix("designated => ")
    # codesign comments out the implicit code-hash rule of an ad hoc binary.
    raise ValueError(f"{path} has no stable designated requirement")


def bundle_id(app):
    with (app / "Contents/Info.plist").open("rb") as stream:
        return plistlib.load(stream)["CFBundleIdentifier"]


AUDIO_INPUT = "com.apple.security.device.audio-input"


def check_microphone(app):
    data = subprocess.check_output(["codesign", "--display", "--entitlements", "-", "--xml", str(app)])
    if not data or plistlib.loads(data).get(AUDIO_INPUT) is not True:
        raise ValueError(f"{app} lacks the microphone entitlement required for dictation")


def check_update(installed, staged):
    identifier = bundle_id(installed)
    if identifier not in CLIENTS or bundle_id(staged) != identifier:
        raise ValueError("Choose two builds of the same Graffitty app")
    for app in (installed, staged):
        codesign(app, "--verify", "--deep", "--strict")
    check_microphone(staged)
    if identifier == "com.graffitty.app.godot":
        check_microphone(staged / "Contents/MacOS/GraffittyRuntime")
    for relative in CLIENTS[identifier]:
        before, after = installed / relative, staged / relative
        # Check both directions so a grant made after updating will also
        # recognize the previous build if it is restored.
        for source, target in ((before, after), (after, before)):
            rule = requirement(source)
            codesign(target, "--verify", "--strict", "-R=" + rule)
    return CLIENTS[identifier]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("installed", type=Path)
    parser.add_argument("staged", type=Path)
    args = parser.parse_args()
    try:
        checked = check_update(args.installed.resolve(), args.staged.resolve())
    except subprocess.CalledProcessError as error:
        parser.error(f"Signing check failed for {error.cmd[-1]} — {(error.stdout or "").strip()}")
    except (OSError, ValueError, KeyError) as error:
        parser.error(str(error))
    for relative in checked:
        print(f"Signing requirements match for {args.staged / relative}")


if __name__ == "__main__":
    main()
