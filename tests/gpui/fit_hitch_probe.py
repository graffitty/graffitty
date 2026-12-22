#!/usr/bin/env python3
# /// script
# dependencies = ["Pillow>=12,<13", "numpy>=2", "websocket-client"]
# ///
"""Fit to Main View in GPUI with late frames: every surface shows one time
per frame, a late frame advances the fit at most as the shared SlideClock
allows, and the fit lands on Main View without a jump. Opt-in.

Quiet: a private server, the workspace bench's hidden window and offscreen
GPU readback, as tests/gpui/dock_toggle_probe.py. Build first (release):

    cargo build --release -p graffitty-gpui --features terminal-bench
    uv run tests/gpui/fit_hitch_probe.py --evidence <new directory>

Exit 0: pass. Exit 1: a check failed. Exit 2: the run cannot be judged.

Cases (terminal_bench/workspace/fit_hitch.rs): from zoomed out (0.6), Fit to
Main View, alone or with Cmd+B on the same frame, its frames on time or one
late by 80 ms, 120 ms, or both (before the fit's 3rd and 6th moving frames).
Each row is read after its frame drew.

1. Clock: each frame's sampled fit time matches workspace-core's SlideClock
   fed every frame the fit ticked (`ticks_ms`), renders the bench did not
   draw included; the row's own render ticked within CLOCK_MS of its draw,
   except the frame whose render began the fit after its tick (time 0).
   Steady frames sample the wall time; a late frame advances at most twice
   the recent frame time, capped at 40 ms until accumulated lag reaches
   120 ms. Later frames catch up. The time it does not advance
   is reported as absorbed, the renders between rows as unrecorded.
2. Finish: the final step follows the same clock, including catch-up, and the
   first row without the fit shows Main View as it rests (`main_fit`).
3. Status: the header's zoom as drawn equals the fit's deliberate zoom read
   after the frame, and the sheet's zoom. Status strips that fade during the
   fit have alpha affine in the frame's fit weight (within STRIP_ALPHA).
4. Terminal: the pane's magenta block, as the PNG shows it (to a fraction
   of a pixel, `subpixel_block`), sits where the no-hitch control of the
   same family shows it at that zoom, and is as wide as the control's
   width per zoom says (within BLOCK_PX), so the terminal drew at the
   recorded projection. Frames with a
   reflow stretch are reported, not judged.
5. Graph: shares the panes' projection sample (`live_projection`); measured
   only when the workspace has a graph (Beta has none: reported as such).

A case that did not start as it should is invalid, not failed: its first row
zoomed out to OVERVIEW_ZOOM, docks shown, no slide or fit running; a Cmd+B
case hides the docks on frame 1, the others never do. `launch.json` records
the world the app was launched with.
"""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys

import numpy as np
from PIL import Image

sys.path.insert(0, str(Path(__file__).resolve().parent))
import dock_toggle_probe as toggle
import screen_checks as checks

# workspace-core motion::SlideClock.
SLIDE_MAX_FRAME = .040
SLIDE_MAX_LAG = .120
SLIDE_PACE_MIN_FRAMES = 4
SLIDE_PACE_FRAMES = 5
SLIDE_PACE_FLOOR = 1. / 60
SLIDE_PACE_EARLY = .9
SLIDE_PACE_FASTEST = 1. / 240
# A frame's draw time (read before the draw) and the time its render reads.
CLOCK_MS = 3.
# Header zoom against the fit's deliberate zoom.
ZOOM_EPS = 1e-5
STRIP_ALPHA = .01
BLOCK_PX = 1.5
# Below this green the pane is too dark to read the block's coverage from.
SUBPIXEL_GREEN = 15.
# The resting Main View after the fit.
MAIN_ZOOM_EPS = 1e-3
MAIN_PX = .5
RUN_CAP = toggle.RUN_CAP
# terminal_bench/workspace/fit_hitch.rs OVERVIEW_ZOOM.
OVERVIEW_ZOOM = .6


class SlideClock:
    """workspace-core motion::SlideClock, step for step."""

    def __init__(self):
        self.last = 0.
        self.dropped = 0.
        self.elapsed = 0.
        self.recent = []

    def cap(self):
        if len(self.recent) < SLIDE_PACE_MIN_FRAMES:
            return SLIDE_MAX_FRAME
        frames = sorted(self.recent[-SLIDE_PACE_FRAMES:])
        n = len(frames)
        median = frames[n // 2] if n % 2 else (frames[n // 2 - 1] + frames[n // 2]) * .5
        floor = min(2. * max(median, SLIDE_PACE_FASTEST) / SLIDE_PACE_EARLY, SLIDE_PACE_FLOOR)
        return min(max(2. * median, floor), SLIDE_MAX_FRAME)

    def tick(self, wall):
        frame = wall - self.last
        if not frame > 0.:
            return self.elapsed
        cap = self.cap()
        self.last = wall
        self.dropped = min(self.dropped + max(frame - cap, 0.), SLIDE_MAX_LAG)
        self.recent = (self.recent + [frame])[-SLIDE_PACE_FRAMES:]
        self.elapsed = wall - self.dropped
        return self.elapsed


def run(binary, folder, world):
    folder.mkdir(parents=True, exist_ok=False)
    (folder / "launch.json").write_text(json.dumps(dict(world=world, binary=str(binary))) + "\n")
    env = checks.isolated_env(folder)
    with (folder / "config/graffitty/client.toml").open("a") as config:
        config.write('cursor_blink="off"\n')
    with checks.PrivateServer(env, folder, "/bin/sh") as private:
        local = json.loads(private.descriptor.read_text())["local"]
        toggle.prepare_beta(local)
        env.update(GRAFFITTY_TEST_FIT_HITCH="1", GRAFFITTY_TEST_PANES="1", GRAFFITTY_TEST_GRID_DIR=str(folder))
        with (folder / "app.log").open("w") as log:
            subprocess.run([binary, "--workspace=Beta", f"--plugin={world}", "--bench-workspace",
                            f"--session-connection={private.descriptor}"],
                           env=env, timeout=RUN_CAP, stdout=log, stderr=subprocess.STDOUT, check=False)


def moving(row):
    fit = row.get("fit")
    return bool(fit) and not fit["held"]


def judge_clock(rows, seconds):
    """Rule 1 and 2. Returns (problem, metrics)."""
    clock, began, previous = None, None, None
    worst, steps, absorbed, last_moving, unrecorded = 0., [], [], None, []
    for index, row in enumerate(rows):
        fit = row.get("fit")
        if not moving(row) or row["ms"] is None:
            continue
        if began != fit["began_ms"]:
            clock, began = SlideClock(), fit["began_ms"]
            previous = None
        ticks = fit.get("ticks_ms")
        if ticks is None:
            return "no ticks_ms in the record: rebuild the bench", {}
        # A fit that begins inside this draw's render, after its tick (Fit
        # to Main View requested on frame 1), shows its start: no tick yet.
        begins_here = not ticks and fit["began_ms"] >= row["ms"] and fit["seconds"] == 0.
        if not begins_here and (not ticks or abs(ticks[-1] - row["ms"]) > CLOCK_MS):
            last = f"{ticks[-1]:.1f} ms" if ticks else "never"
            return dict(frame=row["frame"], reason=f"drawn at {row['ms']:.1f} ms, its render ticked {last}"), {}
        expected = clock.elapsed
        for tick in ticks:
            expected = clock.tick((tick - fit["began_ms"]) / 1000.)
        if len(ticks) > 1:
            unrecorded.append(dict(frame=row["frame"], ms=ticks[:-1]))
        off = abs(expected - fit["seconds"]) * 1000.
        worst = max(worst, off)
        if off > CLOCK_MS:
            return dict(frame=row["frame"], reason=f"sampled {fit['seconds'] * 1000:.1f} ms, SlideClock {expected * 1000:.1f} ms"), {}
        if previous is not None:
            step = (fit["seconds"] - previous[0]) * 1000.
            gap = row["ms"] - previous[1]
            steps.append(step)
            if row.get("late_ms"):
                absorbed.append(dict(frame=row["frame"], late_ms=row["late_ms"], gap_ms=gap, advanced_ms=step,
                                     absorbed_ms=gap - step))
        previous = (fit["seconds"], row["ms"])
        last_moving = index
    metrics = dict(clock_off_ms=worst, largest_step_ms=max(steps, default=0.), late=absorbed,
                   unrecorded=unrecorded)
    if last_moving is None:
        return "the fit never moved", metrics
    end = next((r for r in rows[last_moving + 1:] if not r.get("fit")), None)
    if end is None:
        return "no row after the fit", metrics
    final_step = (seconds - rows[last_moving]["fit"]["seconds"]) * 1000.
    metrics["final_step_ms"] = final_step
    if end.get("ms") is None:
        return "no timestamp on the landing frame", metrics
    before = clock.elapsed
    allowed = (clock.tick((end["ms"] - began) / 1000.) - before) * 1000.
    metrics["allowed_final_step_ms"] = allowed
    if final_step > allowed + CLOCK_MS:
        return dict(frame=end["frame"], reason=f"the last step covers {final_step:.1f} ms, clock allows {allowed:.1f} ms"), metrics
    shown, main = end.get("projection"), end.get("main_fit")
    if not shown or not main:
        return "no projection after the fit", metrics
    if abs(shown[0] - main[0]) > MAIN_ZOOM_EPS or max(abs(shown[1] - main[1]), abs(shown[2] - main[2])) > MAIN_PX:
        return dict(frame=end["frame"], reason=f"ends at {shown}, Main View rests at {main}"), metrics
    return None, metrics


def judge_status(rows):
    """Rule 3."""
    metrics = dict(header_off=0., strips="not measured: no strip faded")
    for row in rows:
        if not row.get("fit") or row.get("deliberate_zoom") is None:
            continue
        off = max(abs(row["header_zoom"] - row["deliberate_zoom"]),
                  abs(row["projection"][0] - row["deliberate_zoom"]) if row.get("projection") else 0.)
        metrics["header_off"] = max(metrics["header_off"], off)
        if off > ZOOM_EPS * max(1., row["deliberate_zoom"]):
            return dict(frame=row["frame"], reason=f"header {row['header_zoom']}, fit {row['deliberate_zoom']}, "
                                                   f"sheet {row['projection'][0]}"), metrics
    keys = {strip["key"] for row in rows if moving(row) for strip in row["strips"]}
    worst = None
    for key in sorted(keys):
        pairs = [(row["fit"]["weight"], strip["alpha"]) for row in rows if moving(row)
                 for strip in row["strips"] if strip["key"] == key]
        alphas = [a for _, a in pairs]
        if len(pairs) < 3 or max(alphas) - min(alphas) < .05:
            continue
        w, a = np.array(pairs).T
        fit = np.polyfit(w, a, 1)
        residual = float(np.max(np.abs(np.polyval(fit, w) - a)))
        worst = residual if worst is None else max(worst, residual)
        if residual > STRIP_ALPHA:
            return f"strip {key}: alpha off its weight line by {residual:.3f}", metrics
    if worst is not None:
        metrics["strips"] = worst
    return None, metrics


def subpixel_block(folder, image, box):
    """The block's [left, top, width] to a fraction of a pixel: magenta keeps
    red and drops green, so each pixel's coverage is how far its green fell
    from the pane's around the box. The thresholded box (`toggle.block`)
    rounds each anti-aliased side to a whole pixel: fitstall3 read 142 px
    for both 142.7 and 140.8. None where the pane's green is too dark."""
    with Image.open(folder / image) as shot:
        pixels = np.asarray(shot.convert("RGB")).astype(float)
    x, y, w, h = box
    x0, y0 = max(int(x) - 4, 0), max(int(y) - 4, 0)
    patch = pixels[y0:int(y + h) + 4, x0:int(x + w) + 4]
    green, red = patch[..., 1], patch[..., 0]
    ground = float(np.median(np.concatenate([green[:, :2].ravel(), green[:, -2:].ravel()])))
    if ground < SUBPIXEL_GREEN:
        return None
    cover = np.clip((ground - green) / ground, 0., 1.) * (red > 100)
    rows = cover[int(y - y0 + h * .3):int(y - y0 + h * .7)]
    columns = cover[:, int(x - x0 + w * .3):int(x - x0 + w * .7)]
    left = x0 + float((1. - rows[:, :int(x - x0 + w * .5)]).sum(axis=1).mean())
    top = y0 + float((1. - columns[:int(y - y0 + h * .5)]).sum(axis=0).mean())
    return [left, top, float(rows.sum(axis=1).mean())]


def relative(folder, row):
    """The block's left and top from the pane's, and its width, in device
    px: subpixel where the pane allows, else the thresholded box."""
    box, pane = toggle.block(folder, row["image"]), row.get("pane")
    if box is None or not pane:
        return None
    left, top, width = subpixel_block(folder, row["image"], box) or box[:3]
    return [left - pane[0], top - pane[1], width]


def judge_start(rows, toggles):
    """The case's launch conditions. Returns a problem or None."""
    first = rows[0]
    if first["frame"] != 0:
        return f"its first row is frame {first['frame']}, not the zoomed-out frame 0"
    zoom = (first.get("projection") or [None])[0]
    if zoom is None or abs(zoom - OVERVIEW_ZOOM) > MAIN_ZOOM_EPS or first.get("frames_main"):
        return f"it started at zoom {zoom}, not zoomed out to {OVERVIEW_ZOOM}"
    if first.get("hidden") or first.get("slide") or first.get("fit_motion"):
        return "it started with docks hidden, sliding, or a fit running"
    second = next((r for r in rows if r["frame"] == 1), None)
    if second is None:
        return "no frame 1"
    if toggles != bool(second.get("hidden")):
        return "Cmd+B did not hide the docks on frame 1" if toggles else "the docks hid without Cmd+B"
    if not toggles and any(r.get("hidden") for r in rows):
        return "the docks hid without Cmd+B"
    return None


def judge_hold(folder, rows):
    """Held reflow frames keep the pre-fit frame 0 workspace on screen without
    exposing the reflowed layout before layout_applied releases the hold."""
    held = [r for r in rows if r.get("fit") and r["fit"].get("held")]
    if not held:
        return None, dict(held_frames=0)
    box0 = toggle.block(folder, rows[0]["image"])
    if box0 is None:
        return None, dict(held_frames=len(held), hold_off_px="not measured: no frame 0 block")
    ref = (subpixel_block(folder, rows[0]["image"], box0) or box0[:3]) + [box0[3]]
    worst = 0.
    for row in held:
        box = toggle.block(folder, row["image"])
        if box is None:
            return dict(frame=row["frame"], reason="held frame lost the pre-fit magenta block"), dict(held_frames=len(held))
        got = (subpixel_block(folder, row["image"], box) or box[:3]) + [box[3]]
        off = max(abs(a - b) for a, b in zip(got, ref))
        worst = max(worst, off)
        if off > BLOCK_PX:
            return dict(frame=row["frame"], reason=f"held block {got} drifted from frame 0 {ref}"), dict(
                held_frames=len(held), hold_off_px=worst
            )
    return None, dict(held_frames=len(held), hold_off_px=worst)


def judge_terminal(folder, rows, control):
    """Rule 4: against `control`, the same family's no-hitch rows."""
    if not control:
        return None, dict(terminal="control")
    usable = [r for r in control if moving(r) and not r["fit"].get("stretch") and r.get("projection")]
    reference = [(r["projection"][0], relative(folder, r)) for r in usable]
    reference = sorted((s, rel) for s, rel in reference if rel is not None)
    if len(reference) < 2:
        return None, dict(terminal="not measured: the control shows no block")
    scales = np.array([s for s, _ in reference])
    # The block's width is its cells at the zoom: one ratio from the control,
    # not an interpolation between frames far apart (fitstall3 frames 5 and 6).
    per_zoom = float(np.median([ref[2] / s for s, ref in reference]))
    worst, judged, stretched = 0., 0, 0
    for row in rows:
        if not moving(row) or not row.get("projection"):
            continue
        if row["fit"].get("stretch"):
            stretched += 1
            continue
        rel = relative(folder, row)
        scale = row["projection"][0]
        if rel is None or not scales[0] <= scale <= scales[-1]:
            continue
        want = [float(np.interp(scale, scales, [ref[i] for _, ref in reference])) for i in range(2)] + [per_zoom * scale]
        off = max(abs(a - b) for a, b in zip(rel, want))
        worst, judged = max(worst, off), judged + 1
        if off > BLOCK_PX:
            return dict(frame=row["frame"], reason=f"block {rel} at zoom {scale:.4f}, control {want}"), {}
    return None, dict(terminal_off_px=worst, terminal_frames=judged, stretched_frames=stretched,
                      block_px_per_zoom=per_zoom)


def verify(folder, renderer=None):
    record = json.loads((folder / "fit-hitch.json").read_text())
    launch = folder / "launch.json"
    summary = dict(renderer=record.get("renderer"),
                   world=json.loads(launch.read_text())["world"] if launch.exists() else None, cases={})
    status = "pass"
    if renderer and record.get("renderer") != renderer:
        status = f"invalid: built for {record.get('renderer')}, expected {renderer}"
    elif record.get("error"):
        status = f"invalid: the probe stopped: {record['error']}"
    by_case = {case["name"]: [f for f in record["frames"] if f["case"] == case["name"]] for case in record["cases"]}
    for case in record["cases"]:
        name, rows = case["name"], by_case[case["name"]]
        if not rows:
            if status == "pass":
                status = f"invalid: {name} recorded no frames"
            continue
        start = judge_start(rows, case["toggle"])
        if start:
            summary["cases"][name] = dict(problem=f"launch: {start}", frames=len(rows))
            if status == "pass":
                status = f"invalid: {name}: {start}"
            continue
        family = "toggle-fit" if case["toggle"] else "fit"
        control = by_case.get(family) if name != family else None
        problems, metrics = [], dict(frames=len(rows), graph="measured" if any(r["graph_nodes"] for r in rows)
                                     else "not measured: no graph in this workspace")
        for judge in (lambda: judge_clock(rows, record["seconds"]), lambda: judge_status(rows),
                      lambda: judge_hold(folder, rows), lambda: judge_terminal(folder, rows, control)):
            problem, found = judge()
            metrics.update(found)
            if problem:
                problems.append(problem)
        late = [r for r in rows if r.get("late_ms")]
        if len(late) != len(case["hitches"]) and status == "pass":
            status = f"invalid: {name}: {len(late)} late frames, wanted {len(case['hitches'])}"
        problem = problems[0] if problems else None
        summary["cases"][name] = dict(problem=problem, **metrics)
        if status != "pass":
            continue
        if isinstance(problem, str):
            status = f"invalid: {name}: {problem}" if "never" in problem or "no " in problem else "fail"
        elif problem:
            status = "fail"
    summary["status"] = status
    (folder / "fit-hitch-result.json").write_text(json.dumps(summary, indent=2) + "\n")
    for name, case in summary["cases"].items():
        problem = case["problem"]
        line = "ok" if problem is None else problem if isinstance(problem, str) else \
            f"frame {problem['frame']}: {problem['reason']}"
        late = "; ".join(f"+{l['late_ms']} ms late: advanced {l['advanced_ms']:.1f} of {l['gap_ms']:.1f} ms"
                         for l in case.get("late", []))
        unrecorded = "; ".join(f"frame {u['frame']}: {len(u['ms'])} render(s) since the last row"
                               for u in case.get("unrecorded", []))
        print(f"{name}: {line} (largest step {case.get('largest_step_ms', 0.):.1f} ms, "
              f"clock off {case.get('clock_off_ms', 0.):.2f} ms{'; ' + late if late else ''}"
              f"{'; unrecorded ' + unrecorded if unrecorded else ''})")
    if status == "pass":
        print("PASS every surface shows one time per frame; late frames stay within the clock's cap")
        return 0
    if status == "fail":
        print("FAIL see fit-hitch-result.json and the named PNG")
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
