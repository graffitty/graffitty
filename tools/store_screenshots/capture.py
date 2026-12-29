#!/usr/bin/env -S uv run
# /// script
# requires-python = ">=3.12"
# dependencies = ["pillow>=11"]
# ///
"""Take the store screenshots on the devices of config.toml.

    uv run tools/store_screenshots/capture.py [DEVICE…] [--scene NAME]…

Pictures go to pictures/raw/DEVICE/ beside this file, logs to build/store-screenshots/. See README.md."""
import argparse
import os
from pathlib import Path
import subprocess
import sys
import tomllib

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
OUTPUT = ROOT / "build/store-screenshots"
PICTURES = HERE / "pictures"  # In DVC.
sys.path[:0] = [str(HERE), str(ROOT / "tests/gpui/e2e")]


def devices():
    path = HERE / "config.toml"
    if not path.is_file():
        path = HERE / "config.example.toml"
    return {device["name"]: device for device in tomllib.loads(path.read_text())["device"]}


def take(device, names):
    """One device in this process."""
    from scenes import SCENES, Stage
    from stage import Container
    import tempfile
    folder = PICTURES / "raw" / device["name"]
    folder.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="gft-store-", dir="/tmp") as work:
        with Container(Path(work).resolve()) as container:
            client = '[terminal]\ncursor_blink = "off"\n[world]\npath = "flat-2d"\n'
            if device["kind"] == "simulator":
                from simulator import Simulator
                test = Simulator("store", OUTPUT / "log" / device["name"], device=device["simulator"],
                                 sideways=device.get("sideways", False), opened=device.get("open"), client=client, shell=container.shell)
            else:
                if "serial" in device:
                    os.environ["GRAFFITTY_E2E_ADB"] = device["serial"]
                else:
                    os.environ["GRAFFITTY_E2E_PHONE"] = "5584"  # The port of an emulator for this only.
                from android import Android
                test = Android("store", OUTPUT / "log" / device["name"], sideways=device.get("sideways", False), screen=device.get("screen"), client=client, shell=container.shell)
            with test as t:
                def shoot(name):
                    getattr(t, "app_picture", t.picture)().convert("RGB").save(folder / f"{name}.png")
                    t.check(True, f"Took {name}")
                with Stage(t, container, not device.get("sideways", False), shoot) as stage:
                    for name in names or device.get("scenes") or SCENES:
                        if stage.phone or name in device.get("scenes", ()) or name not in ("agents", "terminal"):  # A tablet shows both in every scene.
                            t.say(SCENES[name].__doc__)
                            SCENES[name](stage)
    return 0 if test.passed else 1


def main():
    known = devices()
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("device", nargs="*", help=f"one of {', '.join(known)}; all without a name")
    parser.add_argument("--scene", action="append", help="only this scene; repeat for more")
    args = parser.parse_args()
    if missing := set(args.device) - set(known):
        parser.error(f"config.toml has no device named {', '.join(sorted(missing))}")
    chosen = args.device or list(known)
    if len(chosen) == 1:
        return take(known[chosen[0]], args.scene)
    # The test driver keeps one device per process.
    return max(subprocess.call([sys.executable, __file__, name, *(f"--scene={s}" for s in args.scene or ())]) for name in chosen)


if __name__ == "__main__":
    sys.exit(main())
