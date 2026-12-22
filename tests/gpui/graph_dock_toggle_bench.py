"""Opt-in GPUI benchmark: Cmd+B over a 300-edge agent graph (macOS).

Exit 0: every toggle passed the limits below. Exit 1: a limit failed.
Exit 2: the run cannot be judged.

Build release binaries once, then run:

    cargo build --release -p graffitty-gpui --features terminal-bench -p graffitty-cli
    uv run --no-project --with websocket-client --with pillow python tests/gpui/graph_dock_toggle_bench.py --evidence <new-dir>

Add `--features macos-wgpu` to the build for the wgpu renderer's counts.

What it runs (frontends/gpui/src/terminal_bench/workspace/graph_dock_toggle.rs):
a private server with graph_tab_push_bench.py's fixture, tiled. Then a quiet
baseline in Main View, then per round Cmd+B to hide and show the docks in Main
View (the tiles slide) and zoomed out (the docks slide over a fixed workspace).
Hidden window, offscreen draws; the user's session is never touched.

<details><summary>Limits per toggle</summary>

1. Routes rebuild on at most ROUTE_FRAMES frames: Main View's new layout,
   once. Zoomed out, and at rest, on none.
2. Marker route sets are replaced on at most as many frames as routes.
3. Sockets stay within PORT_PT of their pane as drawn and wires within
   PORT_PT of their sockets, on every frame, mid-slide included.
4. Every frame draws the graph (`graph_painted`, wires > 0) and builds it
   with its wires at most WIRED_PER_FRAME times.
5. The mid-slide captures show wires (graph_tab_push_bench's classifier).

CPU, draw time and the GPU path (GPU strokes, CPU wires, wgpu counts) are
reported in `summary.json`, quiet vs. each toggle, not judged.
</details>
"""
import argparse
import json
import os
from pathlib import Path
import statistics
import subprocess
import sys

import screen_checks as checks
from graph_tab_push_bench import count_wire_pixels, metric_stats, prepare_graph_workspace, verify_wire_classifier

DEFAULT_EDGES = 300
DEFAULT_PANES = 12
DEFAULT_ROUNDS = 2
ROUTE_FRAMES = {"quiet": 0, "main-hide": 1, "main-show": 1, "overview-hide": 0, "overview-show": 0}
PORT_PT = 1.0
# The live tab's transition snapshot reuses the frame's drawn diagram.
WIRED_PER_FRAME = 1
MIN_WIRE_PIXELS = 20
RUN_CAP = 300
COUNTS = ("wired_diagrams", "routes", "marker_routes", "marker_plans", "ribbon_meshes", "gpu_strokes", "cpu_wires")


def toggles(frames):
    """Rows grouped by (phase, round), in run order."""
    groups = {}
    for row in frames:
        groups.setdefault((row["phase"], row["round"]), []).append(row)
    return groups


def check_contacts(rows):
    """Require real motion before the toggle and after the hold."""
    if not rows or not all(r["free_physics"] and r["steps_before"] and r["moved_before"] for r in rows):
        return ["Floating panes did not move before Cmd+B"]
    held = [i for i, r in enumerate(rows) if r["sliding"]]
    if len(held) < 2 or any(r["steps_after"] or r["moved_after"] for r in rows[:held[-1] + 1]):
        return ["Expected stationary floating panes throughout the dock slide"]
    if not any(r["steps_after"] and r["moved_after"] for r in rows[held[-1] + 1:]):
        return ["Floating panes never resumed after landing"]
    return []


def judge(frames, settling=False, active_marker=False, warmup_marker_plans=0):
    """Problems, one line each, over every toggle's rows."""
    problems = []
    groups = toggles(frames)
    if active_marker:
        if warmup_marker_plans <= 0:
            problems.append("No received marker plan solved during warmup")
        if not any(phase == "main-hide" for phase, _ in groups):
            problems.append("No active marker toggle trial")
        if not all(row.get("marker_present") for row in frames):
            problems.append("Received marker missing during measurement")
    if settling and not any(phase == "main-hide" for phase, _ in groups):
        problems.append("No Main View hide trial")
    for (phase, rnd), rows in groups.items():
        label = f"{phase} round {rnd}"
        # Check drawing on every frame. Only moving contacts may rebuild routes.
        stable = rows
        limit = ROUTE_FRAMES[phase]
        if settling and phase in ("main-hide", "main-show"):
            problems.extend(check_contacts(rows))
            stable = [r for r in rows if not r["steps_after"]]
            limit = 0
        route_frames = [r["frame"] for r in stable if r["graph"]["routes"]]
        marker_frames = [r["frame"] for r in stable if r["graph"]["marker_routes"]]
        marker_plan_frames = [r["frame"] for r in stable if r["graph"]["marker_plans"]]
        if len(route_frames) > limit:
            problems.append(f"{label}: routes rebuilt on {len(route_frames)} frames {route_frames} (limit {limit})")
        if len(marker_frames) > max(limit, len(route_frames)):
            problems.append(f"{label}: marker routes replaced on frames {marker_frames}")
        if len(marker_plan_frames) > max(limit, len(route_frames)):
            problems.append(f"{label}: marker plans solved on frames {marker_plan_frames}")
        for r in rows:
            ports = r["ports"] or {}
            worst = max(ports.get("socket_x", 0), ports.get("socket_y", 0), ports.get("wire_gap", 0))
            if worst > PORT_PT:
                problems.append(f"{label} frame {r['frame']}: port off by {worst:.2f} pt {ports}")
            if not r["graph_painted"] or not ports.get("wires"):
                problems.append(f"{label} frame {r['frame']}: no graph drawn")
            if r["graph"]["wired_diagrams"] > WIRED_PER_FRAME:
                problems.append(f"{label} frame {r['frame']}: {r['graph']['wired_diagrams']} wired diagrams (limit {WIRED_PER_FRAME})")
        if phase != "quiet" and (rows[0]["frame"] != 0 or rows[0]["ms"] is None):
            problems.append(f"{label}: Cmd+B was not sent on its first frame")
        if phase != "quiet" and not any(r["sliding"] for r in rows):
            problems.append(f"{label}: the docks never slid")
        if not settling and phase.startswith("main") and not any(r["tile_slide"] for r in rows):
            problems.append(f"{label}: Main View's tiles never slid")
    return problems


def summarize(frames):
    """Per phase (all rounds), the cost and rebuilds of its frames; captured rows are left out of timing."""
    out = {}
    by_phase = {}
    for row in frames:
        by_phase.setdefault(row["phase"], []).append(row)
    for phase, rows in by_phase.items():
        timed = [r for r in rows if not r["captured"]]
        moving = [r for r in timed if r["sliding"]]
        entry = {
            "frames": len(rows),
            "sliding_frames": len(moving),
            "cpu_ms": metric_stats([r["cpu_ms"] for r in timed]),
            "cpu_ms_sliding": metric_stats([r["cpu_ms"] for r in moving]),
            "step_cpu_ms": metric_stats([r["step_cpu_ms"] for r in timed]),
            "draw_ms": metric_stats([r["draw_ms"] for r in timed]),
            "graph_totals": {name: sum(r["graph"][name] for r in rows) for name in COUNTS},
            "graph_frames": {name: sum(1 for r in rows if r["graph"][name]) for name in COUNTS},
            "worst_port_pt": max(
                (max(r["ports"]["socket_x"], r["ports"]["socket_y"], r["ports"]["wire_gap"]) for r in rows if r["ports"]),
                default=None,
            ),
        }
        for key in ("wgpu_paint", "wgpu_submit", "wgpu_passes_paint", "wgpu_passes_submit"):
            if timed and key in timed[0]:
                entry[key] = {k: round(statistics.median(r[key][k] for r in timed), 3) for k in timed[0][key]}
        out[phase] = entry
    return out


def check_captures(folder, settling=False):
    verify_wire_classifier()
    found = {}
    for name in (("main-hide-mid",) if settling else ("main-hide-mid", "overview-hide-mid")):
        image = folder / f"{name}.png"
        if not image.exists():
            raise checks.Invalid(f"missing {image}")
        found[name] = count_wire_pixels(image)
    return found


def run(binary, folder, panes, edges, rounds, settling=False, active_marker=False, world="flat-3d"):
    folder.mkdir(parents=True, exist_ok=False)
    env = checks.isolated_env(folder)
    with (folder / "config/graffitty/client.toml").open("a") as config:
        config.write('cursor_blink="off"\n')
    with checks.PrivateServer(env, folder, "/bin/sh") as private:
        prepare_graph_workspace(private, panes, edges, tiled=not settling, overlap=settling)
        env["GRAFFITTY_TEST_ACTIVE_MARKER"] = str(int(active_marker))
        env["GRAFFITTY_TEST_SETTLING"] = str(int(settling))
        env.update(
            GRAFFITTY_TEST_GRAPH_DOCK_TOGGLE="1",
            GRAFFITTY_TEST_GRID_DIR=str(folder),
            GRAFFITTY_TEST_PANES=str(panes),
            GRAFFITTY_TEST_EDGES=str(edges),
            GRAFFITTY_TEST_ROUNDS=str(rounds),
        )
        with (folder / "app.log").open("w") as log:
            subprocess.run(
                [str(binary), "--workspace=Alpha", f"--plugin={world}", "--bench-workspace",
                 f"--session-connection={private.descriptor}"],
                env=env, timeout=RUN_CAP, stdout=log, stderr=subprocess.STDOUT, check=True,
            )
    record = json.loads((folder / "graph-dock-toggle.json").read_text())
    if record["error"]:
        raise checks.Invalid(record["error"])
    return record


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--gpui", type=Path, default=checks.ROOT / "target/release/graffitty-gpui",
                        help="release graffitty-gpui built with --features terminal-bench")
    parser.add_argument("--server", type=Path,
                        default=Path(os.environ.get("GRAFFITTY_TEST_SERVER", checks.ROOT / "target/release/gft")))
    parser.add_argument("--evidence", type=Path, required=True, help="new output directory")
    parser.add_argument("--world", choices=("flat-2d", "flat-3d"), default="flat-3d",
                        help="world plugin to benchmark (default: flat-3d)")
    parser.add_argument("--edges", type=int, default=DEFAULT_EDGES)
    parser.add_argument("--panes", type=int, default=DEFAULT_PANES)
    parser.add_argument("--rounds", type=int, default=DEFAULT_ROUNDS)
    parser.add_argument("--settling", action="store_true", help="run one Main View hide with overlapping free panes")
    parser.add_argument("--active-marker", action="store_true",
                        help="seed a local received marker and require a plan solve during warmup")
    args = parser.parse_args()

    os.environ["GRAFFITTY_TEST_SERVER"] = str(args.server.resolve())
    evidence = args.evidence.resolve()
    evidence.mkdir(parents=True, exist_ok=False)
    layout_before = checks.live_layout_hash()
    folder = evidence / f"edges-{args.edges}"
    try:
        record = run(
            args.gpui.resolve(),
            folder,
            args.panes,
            args.edges,
            1 if args.settling else args.rounds,
            args.settling,
            args.active_marker,
            args.world,
        )
        wire_pixels = check_captures(folder, args.settling)
    except (checks.Invalid, subprocess.SubprocessError, FileNotFoundError, json.JSONDecodeError) as problem:
        print(f"INVALID: {problem}")
        return 2
    finally:
        if checks.live_layout_hash() != layout_before:
            raise RuntimeError(f"User layout file {checks.LIVE_LAYOUT} changed during benchmark")

    frames = record["frames"]
    warmup = record.get("warmup_marker_plans", 0)
    problems = judge(frames, args.settling, args.active_marker, warmup)
    problems += [f"{name}: {px} wire pixels (min {MIN_WIRE_PIXELS})" for name, px in wire_pixels.items() if px < MIN_WIRE_PIXELS]
    summary = {"renderer": record["renderer"], "world": args.world, "panes": record["panes"], "edges": record["edges"],
               "rounds": record["rounds"], "wire_pixels": wire_pixels, "phases": summarize(frames),
               "active_marker": args.active_marker, "warmup_marker_plans": warmup,
               "problems": problems}
    (evidence / "summary.json").write_text(json.dumps(summary, indent=2))

    print(f"{'phase':>14} {'frames':>6} {'cpu_p50':>8} {'cpu_p95':>8} {'slide_p95':>9} {'routes':>6} {'wired/f':>7} {'gpu_str':>8} {'cpu_wire':>8} {'port_pt':>7}")
    for phase, row in summary["phases"].items():
        cpu, slide = row["cpu_ms"] or {}, row["cpu_ms_sliding"] or {}
        print(f"{phase:>14} {row['frames']:>6} {cpu.get('median', 0):>8.2f} {cpu.get('p95', 0):>8.2f} "
              f"{slide.get('p95', 0):>9.2f} {row['graph_frames']['routes']:>6} "
              f"{row['graph_totals']['wired_diagrams'] / max(row['frames'], 1):>7.2f} "
              f"{row['graph_totals']['gpu_strokes']:>8} {row['graph_totals']['cpu_wires']:>8} "
              f"{row['worst_port_pt'] or 0:>7.2f}")
    for problem in problems:
        print(f"FAIL {problem}")
    print("PASS" if not problems else f"{len(problems)} problems; evidence {evidence}")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
