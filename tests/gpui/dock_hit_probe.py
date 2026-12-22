#!/usr/bin/env python3
# /// script
# dependencies = ["Pillow>=12,<13", "numpy>=2", "websocket-client"]
# ///
"""A pane header pressed right after a navigated Cmd+B, before that frame
draws, aims where the screen shows it.

Quiet: a private server, the workspace bench's hidden window and offscreen
GPU readback. Nothing is shown or focused. Build first (release):

    cargo build --release -p graffitty-gpui --features terminal-bench
    uv run tests/gpui/dock_hit_probe.py --evidence <new directory>

Exit 0: every press aims at the drawn frame. Exit 1: one aims elsewhere.
Exit 2: the run cannot be judged.

How it judges (frames from terminal_bench/workspace/dock_hit.rs; each case
starts zoomed out to 0.6 with the docks shown; frame 1 presses Cmd+B, then
the input, then draws):

1. The press must land on the drawn header (the drag's pane is the plan's),
   and a double-click must start a fit. Otherwise the run is invalid.
2. Aim (`press`, `press-move`): the canvas point the drag aims from is the
   one under the press in the drawn frame, within AIM canvas px.
3. Drop: wherever the pointer is while held, the drop aims at the canvas
   point under it: the drawn frame's before any later draw, the view's after.
4. Follow: with the pane at rest while held, the cyan block keeps the offset
   from the pointer it had in frame 0, within FOLLOW device px.
5. Fit (`fit`): the fit starts from the view on screen: frame 0's
   projection, within FIT_SCALE (relative) and FIT_PX.

`blip` in the result: how far the app's view moved off the drawn one between
Cmd+B and its frame. The press is judged against the drawn frame only.
"""
import argparse
import json
import math
import os
from pathlib import Path
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
import screen_checks as checks
from dock_toggle_probe import block, prepare_beta

AIM = .5
DROP = 1.
FOLLOW = 3.
FIT_SCALE = .001
FIT_PX = .5


def run(binary, folder, world):
    folder.mkdir(parents=True, exist_ok=False)
    env = checks.isolated_env(folder)
    # The isolated client.toml ends in [terminal].
    with (folder / "config/graffitty/client.toml").open("a") as config:
        config.write('cursor_blink="off"\n')
    with checks.PrivateServer(env, folder, "/bin/sh") as private:
        local = json.loads(private.descriptor.read_text())["local"]
        prepare_beta(local)
        env.update(GRAFFITTY_TEST_DOCK_HIT="1", GRAFFITTY_TEST_PANES="1", GRAFFITTY_TEST_GRID_DIR=str(folder))
        with (folder / "app.log").open("w") as log:
            subprocess.run([binary, "--workspace=Beta", f"--plugin={world}", "--bench-workspace",
                            f"--session-connection={private.descriptor}"],
                           env=env, timeout=150, stdout=log, stderr=subprocess.STDOUT, check=False)


def gap(a, b):
    if a is None or b is None:
        return math.inf
    return math.hypot(a[0] - b[0], a[1] - b[1])


def first_press(row):
    """The drag right after the first press."""
    for sent in row.get("dispatch") or []:
        if sent["input"] == "down1":
            return sent.get("drag")
    return None


def judge_drag(case, rows, folder):
    """(problem, metrics). A str problem means the run cannot be judged."""
    plan = rows[1].get("plan") if len(rows) > 1 else None
    if not plan:
        return "no plan on frame 1", {}
    metrics = dict(blip=gap(plan["blip"]["canvas"], plan["drawn"]["canvas"]))
    pressed = first_press(rows[1])
    if not pressed or pressed.get("key") != plan["key"]:
        return f"the press missed the drawn header: {pressed}", metrics
    aimed = pressed["sheet_origin"]
    metrics.update(aim=gap(aimed, plan["drawn"]["canvas"]), aim_blip=gap(aimed, plan["blip"]["canvas"]))
    if metrics["aim"] > AIM:
        return dict(frame=1, rule="aim", reason=f"the drag aims {metrics['aim']:.1f} canvas px off the drawn "
                    f"point ({metrics['aim_blip']:.1f} off the undrawn view's)"), metrics
    # Before frame 1 draws, the drawn frame is still frame 0's.
    drops = []
    for sent in rows[1].get("dispatch") or []:
        if sent["input"] == "move" and sent.get("drag"):
            drops.append((1, gap(sent["drag"]["drop"], plan["drawn_to"]["canvas"])))
    for row in rows[2:]:
        held = row.get("drag")
        if held and "drop" in held:
            drops.append((row["frame"], gap(held["drop"], held["pointer_canvas"])))
    metrics["drop"] = max((d for _, d in drops), default=0.)
    for frame, distance in drops:
        if distance > DROP:
            return dict(frame=frame, rule="drop", reason=f"the drop aims {distance:.1f} canvas px off the "
                        "point under the pointer"), metrics
    released = next((i for i, row in enumerate(rows) if any(s["input"] == "up1" for s in row.get("dispatch") or [])
                     and i > 1), None)
    if released is None:
        return "the drag was never released", metrics
    rest = rows[released - 1]
    start, end = block(folder, rows[0]["image"], cyan=True), block(folder, rest["image"], cyan=True)
    if start is None or end is None:
        return f"no cyan block in {rows[0]['image'] if start is None else rest['image']}", metrics
    device = rows[0]["device"]
    at, to = plan["at"], rest["drag"]["pointer"] if rest.get("drag") else plan["to"]
    offset = lambda box, p: (box[0] - p[0] * device, box[1] - p[1] * device)
    metrics["follow"] = gap(offset(start, at), offset(end, to))
    if metrics["follow"] > FOLLOW:
        return dict(frame=rest["frame"], rule="follow", reason=f"the pane rests {metrics['follow']:.1f} device px "
                    "off its grab under the pointer"), metrics
    return None, metrics


def judge_fit(rows):
    plan = rows[1].get("plan") if len(rows) > 1 else None
    if not plan:
        return "no plan on frame 1", {}
    metrics = dict(blip=gap(plan["blip"]["canvas"], plan["drawn"]["canvas"]))
    fitted = [s for s in rows[1].get("dispatch") or [] if s["input"] == "down2"]
    if not fitted or not fitted[0]["fit_motion"]:
        return "the double-click started no fit", metrics
    start, drawn = fitted[0]["fit_start"], plan["drawn"]["fit_start"]
    scale = abs(start[0] / drawn[0] - 1.)
    offset = max(abs(start[1] - drawn[1]), abs(start[2] - drawn[2]))
    metrics.update(fit_scale=scale, fit_px=offset)
    if scale > FIT_SCALE or offset > FIT_PX:
        blip = plan["blip"]["fit_start"]
        return dict(frame=1, rule="fit", reason=f"the fit starts at {start}, not the drawn {drawn} "
                    f"(undrawn view {blip})"), metrics
    return None, metrics


def verify(folder, renderer=None):
    record = json.loads((folder / "dock-hit.json").read_text())
    summary = dict(renderer=record.get("renderer"), cases={})
    status = "pass"
    if renderer and record.get("renderer") != renderer:
        status = f"invalid: built for {record.get('renderer')}, expected {renderer}"
    elif record.get("error"):
        status = f"invalid: the probe stopped: {record['error']}"
    for case in record["cases"]:
        rows = [f for f in record["frames"] if f["case"] == case]
        if not rows:
            problem, metrics = "recorded no frames", {}
        elif case == "fit":
            problem, metrics = judge_fit(rows)
        else:
            problem, metrics = judge_drag(case, rows, folder)
        summary["cases"][case] = dict(problem=problem, **metrics)
        if status != "pass":
            continue
        if isinstance(problem, str):
            status = f"invalid: {case}: {problem}"
        elif problem:
            status = "fail"
    summary["status"] = status
    (folder / "dock-hit-result.json").write_text(json.dumps(summary, indent=2) + "\n")
    for case, result in summary["cases"].items():
        problem = result["problem"]
        line = "ok" if problem is None else problem if isinstance(problem, str) else \
            f"frame {problem['frame']} ({problem['rule']}): {problem['reason']}"
        print(f"{case}: {line} (undrawn view off by {result.get('blip', 0.):.1f} canvas px)")
    if status == "pass":
        print("PASS every press right after Cmd+B aims at the drawn frame")
        return 0
    if status == "fail":
        print("FAIL a press right after Cmd+B aims off the drawn frame; see dock-hit-result.json")
        return 1
    print(f"INVALID {status}")
    return 2


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--world", choices=("flat-2d", "flat-3d"), default="flat-2d")
    parser.add_argument("--gpui", type=Path, default=checks.ROOT / "target/release/graffitty-gpui")
    parser.add_argument("--evidence", type=Path, required=True)
    parser.add_argument("--renderer", choices=("wgpu", "metal"), help="renderer the binary must report")
    parser.add_argument("--verify-only", action="store_true", help="re-check an existing evidence directory")
    args = parser.parse_args()
    os.environ.setdefault("GRAFFITTY_TEST_SERVER", str(checks.ROOT / "target/release/gft"))
    if not args.verify_only:
        run(args.gpui.resolve(), args.evidence.resolve(), args.world)
    raise SystemExit(verify(args.evidence.resolve(), args.renderer))


if __name__ == "__main__":
    main()
