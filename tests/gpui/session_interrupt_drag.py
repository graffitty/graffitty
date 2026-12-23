"""Check terminal ink during a drag just after interrupted session flights.

Run once per world with a fresh evidence directory. Use --verify-only to
judge the PNGs again without starting the application or a server.
"""
import argparse
import json
import math
import os
from pathlib import Path
import subprocess
import sys
import time

import numpy as np
from PIL import Image

ROOT = Path(__file__).resolve().parents[2]
RECT = [140, 140, 640, 400]
COLORS = {"alpha": "255;0;255", "beta": "0;255;255"}
MODES = ("fly-away-and-in", "fly-away")
STAGES = ("landed", *(f"drag-{i}" for i in range(10)), "dropped")


def prepare(checks, local, name):
    client = checks.PrivateClient(local, name.title(), timeout=30)
    try:
        pane, = client.topology["panes"]
        state = client.topology["workspace_state"]
        (tab_id, tab), = state["layout"]["tabs"].items()
        window, = tab["windows"]
        tab.update(enabled=False, physics=False)
        window.update(rect=RECT, stashed=False, shown=True)
        edit = dict(op="tab", tab=int(tab_id), layout=tab, settings=None)
        reply = client.action("workspace_edit", pane["id"], expected_revision=state["revision"], edit=edit)
        if "error" in reply or reply.get("type") == "error":
            raise RuntimeError(reply)
        applied = client.action("workspace_get")["workspace_state"]["layout"]["tabs"][tab_id]
        live, = applied["windows"]
        if applied["enabled"] or applied["physics"] or live["rect"] != RECT or live["stashed"] or not live["shown"]:
            raise RuntimeError(f"{name} did not get the floating pane at {RECT}")
        # Match the four 20-cell rows in session_interrupt_drag_smoke.gd.
        block = "".join(fr"\033[{row};6H" + " " * 20 for row in range(4, 8))
        command = (r"PS1=; printf '\033[2J\033[H\033[?25l"
                   fr"\033[48;2;{COLORS[name]}m{block}\033[0m\033[12;1HMARK_{name}'")
        reply = client.action("rpc", pane["id"], method="pane.send",
                              params=dict(target=window["key"], text=command, enter=True))
        if "error" in reply or reply.get("type") == "error":
            raise RuntimeError(reply)
        return client.topology["workspace"]
    finally:
        client.socket.close()


def run(binary, folder, world):
    sys.path.insert(0, str(Path(__file__).resolve().parent))
    import quiet_server as checks

    folder.mkdir(parents=True, exist_ok=False)
    env = checks.isolated_env(folder)
    with (folder / "config/graffitty/client.toml").open("a") as config:
        config.write('cursor_blink="off"\n')
    with checks.PrivateServer(env, folder, "/bin/sh") as private:
        local = json.loads(private.descriptor.read_text())["local"]
        home = prepare(checks, local, "alpha")
        away = prepare(checks, local, "beta")
        if not home or not away or home == away:
            raise RuntimeError("Expected separate Alpha and Beta sessions")
        env.update(GRAFFITTY_TEST_INTERRUPT_DRAG="1", GRAFFITTY_TEST_PANES="1",
                   GRAFFITTY_TEST_HOME=home, GRAFFITTY_TEST_AWAY=away,
                   GRAFFITTY_TEST_GRID_DIR=str(folder))
        time.sleep(1)  # Let both shells render after the initial PTY resize.
        with (folder / "app.log").open("w") as log:
            subprocess.run([binary, "--workspace=Alpha", f"--plugin={world}", "--bench-workspace",
                            "--bench-fly-away-order", f"--session-connection={private.descriptor}"],
                           env=env, timeout=180, stdout=log, stderr=subprocess.STDOUT, check=True)
    (folder / "world.txt").write_text(world + "\n")


def measure(path, name):
    with Image.open(path) as image:
        rgba = np.asarray(image.convert("RGBA"))
    r, g, b, a = rgba.transpose(2, 0, 1)
    high, low = (r, g) if name == "alpha" else (g, r)
    blue = (b > .63 * 255) & (a > .63 * 255)
    mask = blue & (high > .63 * 255) & (low < .4 * 255)
    opposite = blue & (low > .63 * 255) & (high < .4 * 255)
    # Every fourth pixel finds the marker; all of them measure sub-grid motion.
    samples = int(mask[::4, ::4].sum())
    if not samples or mask.sum() > mask.size / 2:
        raise ValueError(f"{path.name}: missing or screen-filling {name} marker")
    y, x = np.nonzero(mask)
    return dict(samples=samples, opposite=int(opposite[::4, ::4].sum()),
                center=[float(np.median(x)), float(np.median(y))], size=list(mask.shape))


def check_motion(label, frames):
    start, end = frames["drag-0"]["center"], frames["drag-9"]["center"]
    dx, dy = end[0] - start[0], end[1] - start[1]
    distance = math.hypot(dx, dy)
    # The fixture moves down and right by (4, 2) logical pixels per step.
    # A different device scale changes the observed travel in the PNG.
    if dx <= 0 or dy <= 0 or distance < 8:
        raise ValueError(f"{label}: no down-right drag ({dx:g}, {dy:g})")
    tolerance = max(4., distance * .15)
    positions = set()
    for i in range(10):
        positions.add(tuple(frames[f"drag-{i}"]["center"]))
        expected = (start[0] + dx * i / 9, start[1] + dy * i / 9)
        if math.dist(frames[f"drag-{i}"]["center"], expected) > tolerance:
            raise ValueError(f"{label}-drag-{i}: marker did not follow the drag")
    if len(positions) < 5:
        raise ValueError(f"{label}: too few distinct drag positions")
    if math.dist(frames["dropped"]["center"], end) > tolerance:
        raise ValueError(f"{label}-dropped: marker left the drop position")
    return [dx, dy]


def verify(folder):
    references = {name: measure(folder / f"reference-{name}.png", name) for name in COLORS}
    for name, ref in references.items():
        if ref["samples"] <= 40 or ref["opposite"] > .05 * ref["samples"]:
            raise ValueError(f"reference-{name}: insufficient or mixed marker {ref}")
    trials = {}
    for mode in MODES:
        for name in ("beta", "alpha"):
            label = f"{mode}-{name}"
            ref = references[name]
            frames = {}
            for stage in STAGES:
                path = folder / f"{label}-{stage}.png"
                frame = measure(path, name)
                minimum = .60 if stage == "landed" else .85
                if frame["size"] != ref["size"]:
                    raise ValueError(f"{path.name}: capture dimensions changed")
                if frame["samples"] < minimum * ref["samples"]:
                    raise ValueError(f"{path.name}: retained {frame['samples']}/{ref['samples']} marker samples")
                if frame["opposite"] > .05 * ref["samples"]:
                    raise ValueError(f"{path.name}: previous session marker still visible")
                frames[stage] = frame
            trials[label] = dict(travel=check_motion(label, frames), frames=frames)
    return dict(references=references, trials=trials)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--world", choices=("flat-2d", "flat-3d"), default="flat-2d")
    parser.add_argument("--gpui", type=Path, default=ROOT / "target/release/graffitty-gpui")
    parser.add_argument("--evidence", type=Path, required=True)
    parser.add_argument("--verify-only", action="store_true")
    args = parser.parse_args()
    folder = args.evidence.resolve()
    if not args.verify_only:
        os.environ.setdefault("GRAFFITTY_TEST_SERVER", str(ROOT / "target/release/gft"))
        run(args.gpui.resolve(), folder, args.world)
    world = folder / "world.txt"
    if world.exists() and world.read_text().strip() != args.world:
        parser.error("Evidence belongs to a different world")
    summary = verify(folder)
    if not args.verify_only:
        (folder / "interrupt-drag.json").write_text(json.dumps(summary, indent=2) + "\n")
    for label, trial in summary["trials"].items():
        print(f"PASS {label} marker travel {trial['travel']} px")


if __name__ == "__main__":
    main()
