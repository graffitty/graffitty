#!/usr/bin/env python3
# /// script
# dependencies = ["Pillow>=12,<13", "numpy>=2", "websocket-client"]
# ///
"""Cmd+B while a pane title is held in Main View: the drag keeps the pane
under the pointer, aims its drop under the pointer, and ends on the release,
while the docks slide.

Quiet: a private server, the workspace bench's hidden window and offscreen
GPU readback. Nothing is shown or focused. Build first (release):

    cargo build --release -p graffitty-gpui --features terminal-bench
    uv run tests/gpui/dock_drag_toggle_probe.py --evidence <new directory>

Exit 0: every drag holds through Cmd+B. Exit 1: one does not. Exit 2: the
run cannot be judged.

How it judges (frames from terminal_bench/workspace/dock_drag_toggle.rs;
each case starts in Main View with the docks shown; frame 1 presses the
title, frame 2 presses Cmd+B with the button held):

1. Valid only as planned: the press started a drag on the title it was
   placed on; `drag-then-toggle` and `release-mid-slide` had moved past the
   slop before Cmd+B; Cmd+B started a slide; `release-mid-slide` released
   while it ran.
2. Drop: wherever the drag reads the pointer (each input as sent, each
   frame as drawn), its drop aims at the canvas point under the pointer in
   the view on screen, within DROP canvas px.
3. Follow (moving cases): with the pane at rest before the release, the
   cyan block keeps the offset from the pointer it had at the press, within
   FOLLOW device px.
4. Glide: while the press is held and has not moved, the cyan block moves
   one way only as Main View slides (within GLIDE device px a frame): a
   jump against the slide fails.
5. Release: the drag and its drop end. A drag or drop still held after the
   release fails (stuck).

`moves_workspace` in the result: whether Cmd+B's slide moved Main View
under the drag. A held drag keeps the view on screen, so the docks slide over
a fixed workspace (false); the rules above judge either way.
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

DROP = 1.
FOLLOW = 3.
GLIDE = 2.


def run(binary, folder, world):
    folder.mkdir(parents=True, exist_ok=False)
    env = checks.isolated_env(folder)
    # The isolated client.toml ends in [terminal].
    with (folder / "config/graffitty/client.toml").open("a") as config:
        config.write('cursor_blink="off"\n')
    with checks.PrivateServer(env, folder, "/bin/sh") as private:
        local = json.loads(private.descriptor.read_text())["local"]
        prepare_beta(local)
        env.update(GRAFFITTY_TEST_DOCK_DRAG_TOGGLE="1", GRAFFITTY_TEST_PANES="1", GRAFFITTY_TEST_GRID_DIR=str(folder))
        with (folder / "app.log").open("w") as log:
            subprocess.run([binary, "--workspace=Beta", f"--plugin={world}", "--bench-workspace",
                            f"--session-connection={private.descriptor}"],
                           env=env, timeout=150, stdout=log, stderr=subprocess.STDOUT, check=False)


def gap(a, b):
    if a is None or b is None:
        return math.inf
    return math.hypot(a[0] - b[0], a[1] - b[1])


def judge(case, rows, folder):
    """(problem, metrics). A str problem means the run cannot be judged."""
    plan = rows[1].get("plan") if len(rows) > 1 else None
    if not plan:
        return "no plan on frame 1", {}
    sent = rows[1].get("dispatch") or []
    first = (sent[0].get("drag") or {}) if sent else {}
    if first.get("key") != plan["key"]:
        return f"the press started no drag on the title: {first}", {}
    toggle = next((row for row in rows if row.get("toggle")), None)
    if not toggle or not toggle["toggle"]["after"].get("sliding"):
        return "Cmd+B started no slide", {}
    metrics = dict(moves_workspace=toggle["toggle"]["after"].get("moves_workspace"),
                   frames_main=toggle["toggle"]["before"].get("frames_main"))
    if case != "press-then-toggle" and not (toggle["toggle"].get("drag") or {}).get("moved"):
        return "the drag had not moved before Cmd+B", metrics
    released = next((i for i, row in enumerate(rows) if any(s.get("input") == "up1" for s in row.get("dispatch") or [])),
                    None)
    if released is None:
        return "never released", metrics
    if case == "release-mid-slide" and not rows[released].get("released_sliding"):
        return "the release came after the slide", metrics
    metrics["released_sliding"] = rows[released].get("released_sliding")
    samples = []
    for row in rows:
        for s in row.get("dispatch") or []:
            if (s.get("drag") or {}).get("moved"):
                samples.append((row["frame"], s["input"], s["drag"]))
        # As the frame drew it: the row's own `drag` is read before the frame.
        drawn = row.get("drawn_drag") or {}
        if drawn.get("moved") and "drop" in drawn:
            samples.append((row["frame"], "frame", drawn))
    distances = [(frame, where, gap(d.get("drop"), d.get("pointer_canvas"))) for frame, where, d in samples]
    metrics["drop"] = max((d for _, _, d in distances), default=0.)
    for frame, where, distance in distances:
        if distance > DROP:
            return dict(frame=frame, rule="drop", reason=f"the drop aims {distance:.1f} canvas px off the point under "
                        f"the pointer ({where})"), metrics
    first_moved = min((frame for frame, _, _ in samples), default=released)
    held = [row for row in rows[1:min(first_moved, released) + 1]]
    xs = [(row["frame"], (block(folder, row["image"], cyan=True) or [None])[0]) for row in held]
    xs = [(frame, x) for frame, x in xs if x is not None]
    steps = [(b[0], b[1] - a[1]) for a, b in zip(xs, xs[1:]) if abs(b[1] - a[1]) > GLIDE]
    metrics["glide"] = [x for _, x in xs]
    if any((dx > 0) != (steps[0][1] > 0) for _, dx in steps):
        frame = next(frame for frame, dx in steps if (dx > 0) != (steps[0][1] > 0))
        return dict(frame=frame, rule="glide", reason="the held pane jumps against the slide: block x "
                    f"{metrics['glide']} device px"), metrics
    if case != "release-mid-slide":
        rest = rows[released - 1]
        start, end = block(folder, rows[0]["image"], cyan=True), block(folder, rest["image"], cyan=True)
        if start is None or end is None:
            return f"no cyan block in {rows[0]['image'] if start is None else rest['image']}", metrics
        device = rows[0]["device"]
        pointer = rest.get("pointer_drawn") or rest.get("pointer")
        offset = lambda box, p: (box[0] - p[0] * device, box[1] - p[1] * device)
        metrics["follow"] = gap(offset(start, plan["at"]), offset(end, pointer))
        if metrics["follow"] > FOLLOW:
            return dict(frame=rest["frame"], rule="follow", reason=f"the pane rests {metrics['follow']:.1f} device px "
                        "off its grab under the pointer"), metrics
    last = rows[-1]
    if last.get("geometry") or last.get("pending_drop"):
        return dict(frame=last["frame"], rule="release", reason=f"stuck after the release: drag {last.get('geometry')}, "
                    f"drop {last.get('pending_drop')}"), metrics
    return None, metrics


def verify(folder, renderer=None):
    record = json.loads((folder / "dock-drag-toggle.json").read_text())
    summary = dict(renderer=record.get("renderer"), cases={})
    status = "pass"
    error = record.get("error") or ""
    if renderer and record.get("renderer") != renderer:
        status = f"invalid: built for {record.get('renderer')}, expected {renderer}"
    elif error.startswith("stuck"):
        status = "fail"
        summary["stuck"] = error
    elif error:
        status = f"invalid: the probe stopped: {error}"
    for case in record["cases"]:
        rows = [f for f in record["frames"] if f["case"] == case]
        problem, metrics = judge(case, rows, folder) if len(rows) > 1 else ("recorded no frames", {})
        summary["cases"][case] = dict(problem=problem, **metrics)
        if status != "pass":
            continue
        if isinstance(problem, str):
            status = f"invalid: {case}: {problem}"
        elif problem:
            status = "fail"
    summary["status"] = status
    (folder / "dock-drag-toggle-result.json").write_text(json.dumps(summary, indent=2) + "\n")
    for case, result in summary["cases"].items():
        problem = result["problem"]
        line = "ok" if problem is None else problem if isinstance(problem, str) else \
            f"frame {problem['frame']} ({problem['rule']}): {problem['reason']}"
        print(f"{case}: {line} (Main View slid under the drag: {result.get('moves_workspace')})")
    if summary.get("stuck"):
        print(summary["stuck"])
    if status == "pass":
        print("PASS every drag holds through Cmd+B")
        return 0
    if status == "fail":
        print("FAIL a drag does not hold through Cmd+B; see dock-drag-toggle-result.json")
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
