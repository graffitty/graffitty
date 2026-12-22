"""Compare a Read wire's rendered color in Godot and GPUI on macOS.

Each app gets its own private server. The fixture shell registers three codex
agents (t1, t2, t3), wires t1 Read -> t2, then focuses t3 so the wire is
unrelated to the selection. Both stages keep the Read stroke on screen.
The second stage must also show a new Send wire from t2 to t3.

    cargo build --release -p graffitty-gpui -p graffitty-cli
    python3 tests/gpui/graph_wire_colors.py --evidence <new directory>

Each fixture captures its own window with the Flat comparison helper.
Nothing is typed into either app.
"""
import argparse
from collections import Counter
import os
from pathlib import Path
import subprocess
import sys
import time

from PIL import Image, ImageChops

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tests/support"))
from e2e_server import PrivateServer

READ = (0x8e, 0xca, 0xff)
SEND = (0x89, 0xdd, 0xbd)
# Per-channel tolerance for antialiasing and pane-gap differences.
TOLERANCE = 4

FIXTURE = r"""#!/bin/bash
# Roles by launch order: a registers, opens b and c, wires a Read -> b.
G="$GRAFFITTY_BIN"
LOG="$WIRE_DIR/fixture.log"
role=x
for r in a b c; do
  if mkdir "$WIRE_DIR/role-$r" 2>/dev/null; then role=$r; break; fi
done
if [ "$role" != x ]; then
  "$G" rpc agent.event --params "{\"provider\":\"codex\",\"event\":\"SessionStart\",\"session_id\":\"wire-$role-$$\",\"integrated\":true}" >> "$LOG" 2>&1
fi
if [ "$role" = a ]; then
  "$G" pane run --side right >> "$LOG" 2>&1
  sleep 2
  "$G" pane run --side below >> "$LOG" 2>&1
  sleep 3
  "$G" graph connect --from t1 --to t2 --from-port read --to-port in --read >> "$LOG" 2>&1
  touch "$WIRE_DIR/related.ready"
  until test -f "$WIRE_DIR/related.png"; do sleep 0.1; done
  "$G" pane select -t t3 >> "$LOG" 2>&1
  "$G" graph connect --from t2 --to t3 --from-port send --to-port in --send >> "$LOG" 2>&1
  touch "$WIRE_DIR/unrelated.ready"
fi
printf 'Wire fixture %s\r\n' "$role"
exec sleep 100000
"""

def wait_for(path, process, seconds=40):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        if path.exists():
            return
        if process.poll() is not None:
            break
        time.sleep(0.2)
    raise RuntimeError(f"Missing {path}; inspect {path.parent}")


def stroke_mask(frame, color):
    delta = ImageChops.difference(frame, Image.new("RGB", frame.size, color))
    r, g, b = delta.split()
    return ImageChops.lighter(r, ImageChops.lighter(g, b)).point(
        lambda value: 255 if value <= TOLERANCE else 0
    )


def wire_column(frame):
    """Find a vertical Read stroke long enough to exclude isolated blue dots."""
    mask = stroke_mask(frame, READ)
    counts = mask.resize((mask.width, 1), Image.Resampling.BOX)
    peak = counts.getextrema()[1]
    assert peak > 0, "No Read wire"
    return counts.tobytes().index(peak)


def wire_core(frame, column):
    """Sample the same Read stroke before and after selecting the third pane."""
    mask = stroke_mask(frame, READ)
    band = mask.crop((column - 3, 0, column + 4, frame.height))
    assert band.histogram()[255] >= 20, "Read stroke disappeared"
    pixels = [frame.getpixel((x, y)) for x in range(column - 3, column + 4) for y in range(frame.height)]
    blue = lambda p: 2 * p[2] - p[0] - p[1]
    peak = max(map(blue, pixels))
    return Counter(p for p in pixels if blue(p) >= peak * 0.7).most_common(1)[0][0]


def capture(app, directory, helper):
    directory.mkdir()
    env = {k: v for k, v in os.environ.items() if not k.startswith("GRAFFITTY_")}
    env.update({f"XDG_{kind}_HOME": str(directory / kind.lower()) for kind in ("CONFIG", "CACHE", "DATA", "STATE")})
    env["WIRE_DIR"] = str(directory)
    shell = directory / "fixture.sh"
    shell.write_text(FIXTURE)
    shell.chmod(0o700)
    command = ([os.environ.get("GRAFFITTY_TEST_GPUI", str(ROOT / "target/release/graffitty-gpui")), "--no-config"] if app == "gpui"
               else ["godot", "--path", str(ROOT / "frontends/godot/project")])
    shots = {}
    with PrivateServer(env, directory, str(shell)), (directory / f"{app}.log").open("wb") as log:
        fixture = dict(env, DYLD_INSERT_LIBRARIES=str(helper), GRAFFITTY_TEST_WIRE_COLORS="1",
                       GRAFFITTY_TEST_PHYSICAL_WINDOW="1", GRAFFITTY_TEST_EVIDENCE=str(directory))
        process = subprocess.Popen(command, env=fixture, stdout=log, stderr=subprocess.STDOUT)
        try:
            for stage in ("related", "unrelated"):
                wait_for(directory / f"{stage}.ready", process)
                shot = directory / f"{stage}.png"
                wait_for(shot, process)
                frame = Image.open(shot).convert("RGB")
                send_ink = stroke_mask(frame, SEND).histogram()[255]
                if stage == "related":
                    assert send_ink < 20, f"Send wire already visible in {shot}"
                    column = wire_column(frame)
                else:
                    assert send_ink >= 20, f"Second wire missing in {shot}"
                shots[stage] = wire_core(frame, column)
        finally:
            process.terminate()
            process.wait(timeout=15)
    return shots


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--evidence", required=True, type=Path)
    args = parser.parse_args()
    directory = args.evidence.resolve()
    directory.mkdir(parents=True, exist_ok=False)
    os.environ.setdefault("GRAFFITTY_TEST_SERVER", str(ROOT / "target/release/gft"))
    helper = directory / "capture.dylib"
    subprocess.run(["godot", "--headless", "--dump-gdextension-interface"], cwd=directory, check=True,
                   stdout=subprocess.DEVNULL)
    subprocess.run(["xcrun", "clang", "-I", str(directory), "-dynamiclib", "-fobjc-arc", "-framework", "AppKit",
                    "-framework", "Metal", "-framework", "QuartzCore", "-framework", "ScreenCaptureKit", str(Path(__file__).with_name("capture_window.m")),
                    "-o", str(helper)], check=True)
    godot = capture("godot", directory / "godot", helper)
    gpui = capture("gpui", directory / "gpui", helper)
    for stage in ("related", "unrelated"):
        print(f"{stage}: Godot {godot[stage]}, GPUI {gpui[stage]}")
    assert all(abs(a - b) <= 2 for a, b in zip(godot["related"], READ)), godot
    for stage in ("related", "unrelated"):
        assert all(abs(a - b) <= TOLERANCE for a, b in zip(godot[stage], gpui[stage])), (stage, godot, gpui)
    print("Read wire colors match")


if __name__ == "__main__":
    main()
