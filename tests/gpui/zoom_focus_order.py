#!/usr/bin/env python3
# /// script
# dependencies = ["Pillow>=12,<13", "numpy>=2", "websocket-client"]
# ///
"""Typing pane zoom in GPUI: the focused pane's blue selection glow stays
above the neighbouring terminal that the enlarged pane overlaps.

Quiet: a private server, the workspace bench's hidden window and offscreen
GPU readback. No display link, presentation or Screen Recording; nothing is
shown or focused. Build first (terminal-bench feature, release):

    cargo build --release -p graffitty-gpui --features terminal-bench   # wgpu
    uv run tests/gpui/zoom_focus_order.py --evidence <new directory>

Exit 0: the glow shows over the neighbour. Exit 1: the neighbour hides it.
Exit 2: the run cannot be judged.

How it judges (frames from terminal_bench/workspace/pane_zoom.rs):

1. `settled`: left pane focused, camera zoomed out, no zoom. The glow lies
   in the gap between the panes. This control proves the glow is measurable.
2. `zoomed`: the left pane's typing zoom (scale 1.4) has landed. It now
   overlaps the right pane, so the glow beyond its right edge lies on the
   right terminal's empty rows.
3. Each band's blue excess, B - (R + G) / 2, is compared with a reference
   band of the same rows just beyond the glow.
"""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import time

import numpy as np
from PIL import Image

sys.path.insert(0, str(Path(__file__).resolve().parent))
import screen_checks as checks

# Two panes in Beta. The gap (30) exceeds the glow (9) but not the zoom's
# growth: at 1.4 the left pane grows 100 sheet points to each side.
RECTS = [[100, 100, 500, 300], [630, 100, 500, 300]]
ZOOM = 1.4
# Blue excess the settled glow must add for the run to count.
CONTROL_MIN = 12.
# Share of the control's blue excess the zoomed glow must keep.
KEEP = .4


def prepare_beta(local):
    """Two free-floating panes at RECTS; returns Beta's workspace ID."""
    client = checks.PrivateClient(local, "Beta", timeout=30)
    try:
        if len(client.topology["panes"]) < 2:
            reply = client.action("create", client.topology["panes"][0]["id"], kind="pane")
            if "created" not in reply:
                raise RuntimeError(reply)
    finally:
        client.socket.close()
    time.sleep(.8)
    client = checks.PrivateClient(local, "Beta", timeout=30)
    try:
        state = client.topology["workspace_state"]
        (tab_id, tab), = state["layout"]["tabs"].items()
        tab.update(enabled=False, physics=False)
        if len(tab["windows"]) != 2:
            raise RuntimeError(f"Expected 2 Beta panes, got {len(tab['windows'])}")
        for pane, rect in zip(tab["windows"], RECTS):
            pane["rect"] = rect
        edit = dict(op="tab", tab=int(tab_id), layout=tab, settings=None)
        reply = client.action("workspace_edit", client.topology["panes"][0]["id"],
                              expected_revision=state["revision"], edit=edit)
        if "error" in reply:
            raise RuntimeError(reply)
        workspace = client.topology["workspace"]
    finally:
        client.socket.close()
    deadline = time.monotonic() + 10
    while True:
        client = checks.PrivateClient(local, "Beta", timeout=30)
        try:
            tab, = client.topology["workspace_state"]["layout"]["tabs"].values()
            if sorted(w["rect"] for w in tab["windows"]) == sorted(RECTS):
                return workspace
        finally:
            client.socket.close()
        if time.monotonic() > deadline:
            raise RuntimeError(f"Beta rectangles never applied: {tab['windows']}")
        time.sleep(.2)


def run(binary, folder, world="flat-2d"):
    folder.mkdir(parents=True, exist_ok=False)
    env = checks.isolated_env(folder)
    # The isolated client.toml ends in [terminal]; both lines belong to it.
    with (folder / "config/graffitty/client.toml").open("a") as config:
        config.write(f'cursor_blink="off"\n[effects.terminal.typing_pane_zoom]\nscale = {ZOOM}\n')
    with checks.PrivateServer(env, folder, "/bin/sh") as private:
        local = json.loads(private.descriptor.read_text())["local"]
        prepare_beta(local)
        env.update(GRAFFITTY_TEST_PANE_ZOOM="1", GRAFFITTY_TEST_PANES="2", GRAFFITTY_TEST_GRID_DIR=str(folder))
        with (folder / "app.log").open("w") as log:
            subprocess.run([binary, "--workspace=Beta", f"--plugin={world}", "--bench-workspace",
                            f"--session-connection={private.descriptor}"],
                           env=env, timeout=120, stdout=log, stderr=subprocess.STDOUT, check=True)


def blue_excess(frame, box):
    """Mean B - (R + G) / 2 over box = (x0, x1, y0, y1)."""
    x0, x1, y0, y1 = box
    pixels = frame[y0:y1, x0:x1].astype(np.float64)
    return float((pixels[..., 2] - (pixels[..., 0] + pixels[..., 1]) / 2).mean())


def bands(shot, limit):
    """The glow band just right of the left pane and a reference band beyond
    the glow, on the middle rows both panes share. `limit` is the reference's
    right bound. Returns (glow, reference) boxes or a reason."""
    lx, ly, lw, lh = shot["left"]["rect"]
    rx, ry, rw, rh = shot["right"]["rect"]
    glow = shot["left"]["glow_px"]
    edge = lx + lw
    top, bottom = max(ly, ry), min(ly + lh, ry + rh)
    if bottom - top < 40:
        return f"the panes share only {bottom - top:.0f} rows"
    y0, y1 = int(top + (bottom - top) * .3), int(top + (bottom - top) * .7)
    width = max(2, int(glow * .4))
    inner = (int(edge) + 1, int(edge) + 1 + width, y0, y1)
    start = int(edge + glow) + 4
    reference = (start, start + width, y0, y1)
    if reference[1] > limit - 2:
        return f"no room for a reference band (glow {glow:.1f} px, edge {edge:.0f}, limit {limit:.0f})"
    return inner, reference


def judge(record, settled, zoomed, renderer=None):
    """(status, metrics): status is 'pass', 'fail' or 'invalid: reason'."""
    if renderer and record.get("renderer") != renderer:
        return f"invalid: built for {record.get('renderer')}, expected {renderer}", {}
    s, z = record["settled"], record["zoomed"]
    for name, shot in (("settled", s), ("zoomed", z)):
        if shot["focused"] != shot["left"]["id"]:
            return f"invalid: {name}: the left pane is not focused: {shot}", {}
        if not shot["indicators"]:
            return f"invalid: {name}: Main View indicators were hidden", {}
    if s["raised"] is not None and s["zoom_weight"] > .01:
        return f"invalid: settled frame was already zoomed: {s}", {}
    if z["raised"] != z["left"]["id"] or z["zoom_weight"] < .99 or z["left"]["magnification"] < ZOOM - .05:
        return f"invalid: the typing zoom did not land on the left pane: {z}", {}
    right_x = z["right"]["rect"][0]
    edge = z["left"]["rect"][0] + z["left"]["rect"][2]
    if edge < right_x + 2:
        return f"invalid: the zoomed pane does not overlap its neighbour (edge {edge:.0f}, neighbour {right_x:.0f})", {}
    # Settled: the glow and its reference both lie in the gap.
    control = bands(s, s["right"]["rect"][0])
    if isinstance(control, str):
        return f"invalid: settled: {control}", {}
    # Zoomed: both bands lie on the right terminal.
    over = bands(z, z["right"]["rect"][0] + z["right"]["rect"][2])
    if isinstance(over, str):
        return f"invalid: zoomed: {over}", {}
    metrics = dict(
        control=blue_excess(settled, control[0]) - blue_excess(settled, control[1]),
        over_neighbour=blue_excess(zoomed, over[0]) - blue_excess(zoomed, over[1]),
        control_bands=control, zoomed_bands=over,
    )
    if metrics["control"] < CONTROL_MIN:
        return f"invalid: the settled glow added only {metrics['control']:.1f} blue", metrics
    return ("pass" if metrics["over_neighbour"] >= KEEP * metrics["control"] else "fail"), metrics


def load(folder, name):
    with Image.open(folder / f"{name}.png") as image:
        return np.asarray(image.convert("RGB")).astype(np.int16)


def verify(folder, renderer=None):
    record = json.loads((folder / "pane-zoom.json").read_text())
    status, metrics = judge(record, load(folder, "settled"), load(folder, "zoomed"), renderer)
    summary = dict(status=status, metrics=metrics, record=record)
    (folder / "zoom-focus-order-result.json").write_text(json.dumps(summary, indent=2) + "\n")
    print(json.dumps(summary, indent=2))
    if status == "pass":
        print(f"PASS focus glow over the neighbour: {metrics['over_neighbour']:.1f} blue "
              f"(settled control {metrics['control']:.1f})")
        return 0
    if status == "fail":
        print(f"FAIL the neighbour hides the focus glow: {metrics['over_neighbour']:.1f} blue "
              f"(settled control {metrics['control']:.1f})")
        return 1
    print(f"INVALID {status}")
    return 2


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--world", choices=("flat-2d", "flat-3d"), default="flat-2d")
    parser.add_argument("--gpui", type=Path, default=checks.ROOT / "target/release/graffitty-gpui")
    parser.add_argument("--evidence", type=Path, required=True)
    parser.add_argument("--renderer", choices=("wgpu", "metal"), default="wgpu", help="renderer the binary must report")
    parser.add_argument("--verify-only", action="store_true", help="re-check an existing evidence directory")
    args = parser.parse_args()
    os.environ.setdefault("GRAFFITTY_TEST_SERVER", str(checks.ROOT / "target/release/gft"))
    if not args.verify_only:
        run(args.gpui.resolve(), args.evidence.resolve(), args.world)
    raise SystemExit(verify(args.evidence.resolve(), args.renderer))


if __name__ == "__main__":
    main()
