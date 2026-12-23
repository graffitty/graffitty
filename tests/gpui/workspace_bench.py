"""Measure GPUI Flat 3D draw and submission time without a display link on macOS.

Build graffitty-gpui with --features terminal-bench for the default wgpu
renderer. Add --no-default-features to compare native Metal. Pass the
matching gft via GRAFFITTY_TEST_SERVER. The private workspace produces two GPU
captures and 60 timed frames.

The wgpu build records renderer calls during child painting and final composition
separately. The counts exclude direct GPU calls by custom effects. Check both
ink_captures and ink_patches before treating a frame as unchanged.

--verify-grouping runs the same binary twice, with LinearLight pass grouping off
(GPUI_WGPU_LINEAR_SCHEDULE=0, evidence/baseline) and on (=1, evidence/optimized).
It fails unless both ticks' captures are byte-identical RGBA and the median
render passes per frame drop. Needs a macos-wgpu terminal-bench build.
"""
import argparse
import json
import math
import os
from pathlib import Path
import statistics
import subprocess
import time

from PIL import Image

import quiet_server as checks
from grouping_check import PASS_PHASES, grouping_failures, pass_medians, rgba_difference


# Panes: columns of their grid.
GRIDS = {16: 4, 32: 6, 100: 10}
ZOOM_TEXT = r"""PS1=''; printf '\033[?25l'; clear; awk 'BEGIN{for(i=0;i<18;i++){for(j=0;j<6;j++)printf "\033[3%dm%07d ",1+(i+j)%7,i*53+j;print "\033[0m"}}'"""


def prepare_grid(server, count):
    columns = GRIDS[count]
    client = server.client()
    try:
        for _ in range(count - len(client.topology["panes"])):
            reply = client.action("create", 1, kind="pane")
            if "created" not in reply:
                raise RuntimeError(reply)
    finally:
        client.socket.close()
    time.sleep(.8)
    client = server.client()
    try:
        state = client.topology["workspace_state"]
        tab = state["layout"]["tabs"]["1"]
        tab.update(enabled=False, physics=False)
        if len(tab["windows"]) != count:
            raise RuntimeError(f"Expected {count} panes")
        rows = math.ceil(count / columns)
        for i, pane in enumerate(tab["windows"]):
            pane["rect"] = [454 + (i % columns - columns / 2) * 568,
                            231 + (i // columns - rows / 2) * 334, 530, 292]
        edit = dict(op="tab", tab=1, layout=tab, settings=None)
        reply = client.action("workspace_edit", 1, expected_revision=state["revision"], edit=edit)
        if "error" in reply:
            raise RuntimeError(reply)
        time.sleep(1.3)
    finally:
        client.socket.close()


def fill_grid(server):
    client = server.client()
    try:
        for pane in client.topology["panes"]:
            params = dict(target=f"t{pane['id']}", text=ZOOM_TEXT, enter=True)
            reply = client.action("rpc", 1, method="pane.send", params=params)
            if "error" in reply:
                raise RuntimeError(reply)
    finally:
        client.socket.close()


def check_capture(folder, tick, count):
    name = folder / f"workspace-{tick}"
    rects = json.loads(name.with_suffix(".json").read_text())
    if len(rects) != count or len(set(map(tuple, rects))) != count:
        raise RuntimeError(f"Expected {count} distinct panes, got {len(rects)}")
    with Image.open(name.with_suffix(".png")) as image:
        pixels = image.convert("RGB")
    for x, y, w, h in rects:
        box = (round(x + w * .12), round(y + h * .42), round(x + w * .88), round(y + h * .85))
        if box[0] < 0 or box[1] < 0 or box[2] > pixels.width or box[3] > pixels.height:
            raise RuntimeError(f"Cropped terminal {box} in {name}")
        region = pixels.crop(box)
        colors = region.getcolors(region.width * region.height)
        if sum(n for n, (r, g, b) in colors if r > b + 8 and g > b) < 3:
            raise RuntimeError(f"Missing terminal ink at {box} in {name}")


TICKS = (18, 50)
SCHEDULE = "GPUI_WGPU_LINEAR_SCHEDULE"


def run(binary, folder, count, overrides=None, still_cursor=False):
    folder.mkdir(parents=True, exist_ok=False)
    env = checks.isolated_env(folder)
    env.update(overrides or {})
    if still_cursor:
        # The blink phase follows wall time, which differs between two runs.
        with (folder / "config/graffitty/client.toml").open("a") as config:
            config.write('cursor_blink="off"\n')
    with checks.PrivateServer(env, folder, "/bin/sh") as private:
        local = json.loads(private.descriptor.read_text())["local"]
        client = checks.PrivateClient(local, "Alpha", timeout=30)
        client.socket.close()
        server = checks.Server(private)
        server.set_area()
        prepare_grid(server, count)
        fill_grid(server)
        time.sleep(.6)
        env.update(GRAFFITTY_TEST_PANES=str(count), GRAFFITTY_TEST_GRID_DIR=str(folder))
        with (folder / "app.log").open("w") as log:
            subprocess.run([binary, "--workspace=Alpha", "--plugin=flat-3d", "--bench-workspace",
                            f"--session-connection={private.descriptor}"], env=env, timeout=120,
                           stdout=log, stderr=subprocess.STDOUT, check=True)
    for tick in TICKS:
        check_capture(folder, tick, count)
    frames = json.loads((folder / "frames.json").read_text())
    if len(frames) != 60:
        raise RuntimeError(f"Expected 60 samples in {folder}")
    result = {}
    for key in ("draw_ms", "cpu_ms", "paint_ms", "submit_ms", "ink_captures", "ink_patches"):
        values = sorted(f[key] for f in frames)
        result[key] = dict(median=statistics.median(values), p95=values[math.ceil(.95 * len(values)) - 1])
    for phase in ("wgpu_paint", "wgpu_submit", "wgpu_profile_paint", "wgpu_profile_submit", *PASS_PHASES):
        if phase in frames[0]:
            result[phase] = {
                key: statistics.median(f[phase][key] for f in frames) for key in frames[0][phase]
            }
    if all(phase in frames[0] for phase in PASS_PHASES):
        result["passes_per_frame"] = pass_medians(frames)
    return result


def verify_grouping(binary, evidence, count):
    """Grouping off and on with the same binary: same pixels, fewer passes."""
    evidence.mkdir(parents=True, exist_ok=False)
    runs = {}
    for name, schedule in (("baseline", "0"), ("optimized", "1")):
        result = run(binary, evidence / name, count, {SCHEDULE: schedule}, still_cursor=True)
        (evidence / name / "results.json").write_text(json.dumps(result, indent=2))
        frames = json.loads((evidence / name / "frames.json").read_text())
        runs[name] = dict(result=result, passes=pass_medians(frames))
    differences = {}
    for tick in TICKS:
        capture = f"workspace-{tick}.png"
        difference = rgba_difference(evidence / "baseline" / capture, evidence / "optimized" / capture)
        if difference and "mask" in difference:
            difference.pop("mask").point(lambda v: 255 if v else 0).save(evidence / f"difference-{tick}.png")
        differences[tick] = difference
    failures = grouping_failures(runs["baseline"]["passes"], runs["optimized"]["passes"], differences)
    summary = dict(
        panes=count,
        passes_per_frame={name: trial["passes"] for name, trial in runs.items()},
        pixels={str(tick): "identical" if d is None else d for tick, d in differences.items()},
        submit_ms={name: trial["result"]["submit_ms"]["median"] for name, trial in runs.items()},
        failures=failures,
    )
    (evidence / "verify-grouping.json").write_text(json.dumps(summary, indent=2))
    print(json.dumps(summary, indent=2))
    if failures:
        raise SystemExit("grouping verification failed:\n" + "\n".join(failures))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--gpui", type=Path, default=checks.ROOT / "target/release/graffitty-gpui")
    parser.add_argument("--evidence", type=Path, required=True)
    parser.add_argument("--panes", type=int, choices=GRIDS, default=16)
    parser.add_argument("--verify-grouping", action="store_true",
                        help="compare LinearLight pass grouping off and on; see the module docstring")
    args = parser.parse_args()
    os.environ.setdefault("GRAFFITTY_TEST_SERVER", str(checks.ROOT / "target/release/gft"))
    if args.verify_grouping:
        verify_grouping(args.gpui.resolve(), args.evidence.resolve(), args.panes)
        return
    result = run(args.gpui.resolve(), args.evidence.resolve(), args.panes)
    print(json.dumps(result, indent=2))
    (args.evidence / "results.json").write_text(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
