#!/usr/bin/env python3
# /// script
# dependencies = ["Pillow>=12,<13", "numpy>=2", "websocket-client"]
# ///
"""While the docks slide, and Main View with them, the mouse stops
(Godot's DockVisibilityTransition): a pane title pressed then starts nothing.
A drag that does start aims where the screen shows it, as one at rest does.

Quiet: a private server, the workspace bench's hidden window and offscreen
GPU readback. Nothing is shown or focused. Build first (release):

    cargo build --release -p graffitty-gpui --features terminal-bench
    uv run tests/gpui/dock_slide_hit_probe.py --evidence <new directory>

Exit 0: every press does what the screen shows. Exit 1: one does not.
Exit 2: the run cannot be judged.

How it judges (frames from terminal_bench/workspace/dock_slide_hit.rs; each
case starts in Main View with the docks shown; frame 1 presses Cmd+B, but
for `rest-press`):

1. Control (`rest-press`, no slide): the press must start a drag on the
   title it was placed on, else the probe does not press a title as the app
   hit-tests it (invalid). Rules 4 to 6 then apply.
2. Valid only mid-slide: the frame drawn before the press shows the slide
   (`held-press`: the toggle's held frame; `half-*`: the edge past half way).
   The slide edge the press reads is the drawn frame's (`Slide::current`
   reads the clock the last frame ticked), so no step is required.
3. Stopped: a press mid-slide starts no drag and leaves Main View sliding
   with the docks to the end. That passes.
4. Aim: a drag that starts grabs the pane (its start point less the pane's
   top-left, in canvas px) where the press sits on the title on screen,
   within AIM.
5. Drop: once the drag moved, the drop aims at the canvas point under the
   pointer, within DROP canvas px.
6. Follow: with the pane at rest while held, the cyan block keeps the
   offset from the pointer it had on screen at the press, within FOLLOW
   device px.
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


def run(binary, folder, world):
    folder.mkdir(parents=True, exist_ok=False)
    env = checks.isolated_env(folder)
    # The isolated client.toml ends in [terminal].
    with (folder / "config/graffitty/client.toml").open("a") as config:
        config.write('cursor_blink="off"\n')
    with checks.PrivateServer(env, folder, "/bin/sh") as private:
        local = json.loads(private.descriptor.read_text())["local"]
        prepare_beta(local)
        env.update(GRAFFITTY_TEST_DOCK_SLIDE_HIT="1", GRAFFITTY_TEST_PANES="1", GRAFFITTY_TEST_GRID_DIR=str(folder))
        with (folder / "app.log").open("w") as log:
            subprocess.run([binary, "--workspace=Beta", f"--plugin={world}", "--bench-workspace",
                            f"--session-connection={private.descriptor}"],
                           env=env, timeout=150, stdout=log, stderr=subprocess.STDOUT, check=False)


def gap(a, b):
    if a is None or b is None:
        return math.inf
    return math.hypot(a[0] - b[0], a[1] - b[1])


def grab(point, rect):
    if point is None or rect is None:
        return None
    return [point[0] - rect[0], point[1] - rect[1]]


def stopped(rows, pressed):
    """(problem, metrics) for a press the slide's mouse stop took."""
    after = rows[pressed + 1:]
    if any(row.get("drag") for row in after):
        return dict(frame=after[0]["frame"], rule="stop", reason="a drag appeared after the stopped press"), {}
    for row in after:
        if row.get("sliding") and not (row.get("frames_main") and row.get("moves_workspace")):
            return dict(frame=row["frame"], rule="stop", reason="the stopped press took Main View off the slide"), {}
    return None, dict(stopped=True)


def judge(case, rows, folder, half):
    """(problem, metrics). A str problem means the run cannot be judged."""
    pressed = next((i for i, row in enumerate(rows) if row.get("press")), None)
    if pressed is None:
        return "no press", {}
    press = rows[pressed]["press"]
    planned = case in ("rest-press", "held-press")
    plan = rows[1].get("plan") if planned and len(rows) > 1 else None
    if planned and not plan:
        return "no plan on frame 1", {}
    # Where the title is on screen: frame 0 (the held frame keeps it), or the frame drawn before the press.
    drawn = plan["drawn"] if planned else press["drawn"]
    at_press = press["at_press"]
    metrics = dict(ms_since_draw=at_press.get("ms_since_draw"), slid_drawn=press["drawn"].get("slid"),
                   sliding=press["drawn"].get("sliding"), holding=press["drawn"].get("holding"))
    if case != "rest-press":
        if not press["drawn"].get("sliding"):
            return "the frame drawn before the press shows no slide", metrics
        if case != "held-press" and (press["drawn"].get("slid") or 0.) < half:
            return f"the frame drawn before the press shows the edge at {press['drawn'].get('slid')}", metrics
    first = (press.get("dispatch") or [{}])[0]
    hit = (first.get("drag") or {}).get("key")
    if case != "rest-press" and not any(s.get("drag") for s in press.get("dispatch") or []):
        problem, more = stopped(rows, pressed)
        return problem, dict(metrics, **more)
    if case == "half-click":
        return stopped(rows, pressed)[0], metrics
    if hit != press["key"]:
        if case == "rest-press":
            return f"the control press missed the title: {first.get('drag')}", metrics
        return dict(frame=rows[pressed]["frame"], rule="hit", reason=f"the press mid-slide started {first.get('drag')}"), \
            metrics
    want = grab(drawn.get("canvas"), drawn.get("rect"))
    got = grab(first["drag"]["sheet_origin"], first.get("rect"))
    metrics["aim"] = gap(want, got)
    if metrics["aim"] > AIM:
        return dict(frame=rows[pressed]["frame"], rule="aim", reason=f"the drag grabs the pane {metrics['aim']:.1f} "
                    f"canvas px off where the press sits on screen ({want} vs {got})"), metrics
    drops = [(rows[pressed]["frame"], s["drag"]) for s in press.get("dispatch") or [] if (s.get("drag") or {}).get("moved")]
    drops += [(row["frame"], row["drag"]) for row in rows[pressed + 1:] if (row.get("drag") or {}).get("moved")]
    metrics["drop"] = max((gap(d.get("drop"), d.get("pointer_canvas")) for _, d in drops), default=0.)
    for frame, d in drops:
        distance = gap(d.get("drop"), d.get("pointer_canvas"))
        if distance > DROP:
            return dict(frame=frame, rule="drop", reason=f"the drop aims {distance:.1f} canvas px off the point "
                        "under the pointer"), metrics
    released = next((i for i, row in enumerate(rows) if i > pressed and any(
        s.get("input") == "up1" for s in row.get("dispatch") or [])), None)
    if released is None:
        return "the drag was never released", metrics
    rest = rows[released - 1]
    shown = rows[0] if planned else rows[pressed]
    start, end = block(folder, shown["image"], cyan=True), block(folder, rest["image"], cyan=True)
    if start is None or end is None:
        return f"no cyan block in {shown['image'] if start is None else rest['image']}", metrics
    device = rows[0]["device"]
    pointer = (rest.get("drag") or {}).get("pointer") or press["to"]
    offset = lambda box, p: (box[0] - p[0] * device, box[1] - p[1] * device)
    metrics["follow"] = gap(offset(start, press["at"]), offset(end, pointer))
    if metrics["follow"] > FOLLOW:
        return dict(frame=rest["frame"], rule="follow", reason=f"the pane rests {metrics['follow']:.1f} device px "
                    "off its grab under the pointer"), metrics
    return None, metrics


def verify(folder, renderer=None):
    record = json.loads((folder / "dock-slide-hit.json").read_text())
    summary = dict(renderer=record.get("renderer"), cases={})
    status = "pass"
    if renderer and record.get("renderer") != renderer:
        status = f"invalid: built for {record.get('renderer')}, expected {renderer}"
    elif record.get("error"):
        status = f"invalid: the probe stopped: {record['error']}"
    for case in record["cases"]:
        rows = [f for f in record["frames"] if f["case"] == case]
        problem, metrics = judge(case, rows, folder, record.get("half", .5)) if rows else ("recorded no frames", {})
        summary["cases"][case] = dict(problem=problem, **metrics)
        if status != "pass":
            continue
        if isinstance(problem, str):
            status = f"invalid: {case}: {problem}"
        elif problem:
            status = "fail"
    summary["status"] = status
    (folder / "dock-slide-hit-result.json").write_text(json.dumps(summary, indent=2) + "\n")
    for case, result in summary["cases"].items():
        problem = result["problem"]
        line = "ok" if problem is None else problem if isinstance(problem, str) else \
            f"frame {problem['frame']} ({problem['rule']}): {problem['reason']}"
        print(f"{case}: {line}{' (stopped, as designed)' if result.get('stopped') else ''}")
    if status == "pass":
        print("PASS every press does what the screen shows")
        return 0
    if status == "fail":
        print("FAIL a press does not do what the screen shows; see dock-slide-hit-result.json")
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
