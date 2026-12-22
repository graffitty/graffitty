#!/usr/bin/env python3
"""Cmd+B in Flat 3D Main View on an owned private server with a real GPU:
camera, lens and scenery stay put while the pane rides the docks' edge, and a
point on the pane hit-tests back to itself every frame.
Lighting, exposure, lens focus and sheet glass stay put, and the 3D render's
stable pixels outside the panes keep their colors.

Build the Godot extension first. GRAFFITTY_TEST_SERVER selects the fixture gft;
GODOT selects the renderer. No live user sessions are attached or restarted.

    GRAFFITTY_TEST_SERVER="$PWD/target/release/gft" uv run tests/godot/test_dock_slide_3d.py --evidence <new dir>

Opt-in (the default run is unchanged): --window wide|tall|WxH sizes the
window (wide 1500x620, tall 900x1260, output pixels: at 2x that is 450x630
logical, wide enough for a sidebar beside the 320 px center); --typing adds
typing-hide/show, judged against a typing run without Cmd+B once two such
runs repeat; --fixed adds fixed-hide/show under a
second client's Main View of the other orientation; --handoff (implies
--fixed) then leaves the held Main View and returns: Cmd+B, Fit To All Panes,
Cmd+B while zoomed out, Fit To Main View, with no jump at any frame. Every
case judges that fixed world points stay on their pixel (the world camera is
fixed); pane motion from refitting Main View is reported, not judged.
--replay <evidence dir> (implies --handoff) replays that run's claimed Fit To
Main View: each frame shows the next zoom it recorded (its
dock-slide-3d.json); --fixed-fps N also fixes Godot's frame time (timers then
run on frames, not the clock); --navigated-typing then zooms out (Fit To
All Panes) and types, Cmd+B: the user's view holds through the slide against
a typing run without it, and the next key releases the hold
(flat_3d_dock_slide_navigated_smoke.gd); --interrupt then zooms out, Cmd+B,
and interrupts Fit To Main View with a second Cmd+B, a pan or a pinch: the
rendered world never jumps and Main View lands where the uninterrupted
return does (flat_3d_dock_slide_interrupt_smoke.gd; not with
--navigated-typing); --interrupt-graph (implies --interrupt) first wires
three terminals to each other with a queued receipt, then also interrupts
late (the slide outlasts the zoom): ports stay on their projected anchors,
wire ends on their ports, and the graph reroutes, rebuilds wires or solves
receipts only as the uninterrupted return does (graph_wire_probe.gd).
--normal-render-loop (macOS) keeps the hidden-window guard but lets Godot's
render loop draw once per frame, as the app does; by default the guard
disables the loop and draws itself, and frames with pending GPU resources
then draw twice (tests/llm-e2e/replay/background.gd).

Exit 0 pass, 1 fail, 2 cannot judge (no left/top dock, not Main View, scaled
layout). Evidence: flat_3d_dock_slide_smoke/{godot.log, dock-slide-3d.json,
hide-NNN.png, show-NNN.png}.
"""
import argparse
import json
from contextlib import nullcontext
import os
from pathlib import Path
import subprocess
import sys
import tempfile

sys.path[:0] = [str(Path(__file__).resolve().parents[2] / d) for d in ("tests/support",)]
from e2e_server import PrivateServer
from e2e_background import prepare_background, background_failures

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = "flat_3d_dock_slide_smoke.gd"


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--evidence", type=Path)
    parser.add_argument("--window", help="wide, tall or WxH (default: the project's window size)")
    parser.add_argument("--typing", action="store_true", help="also type, then Cmd+B")
    parser.add_argument("--type-lead-ms", type=int, help="ms from the last key to Cmd+B (default 120)")
    parser.add_argument("--fixed", action="store_true", help="also Cmd+B under another client's fixed Main View")
    parser.add_argument("--handoff", action="store_true",
                        help="also leave the held fixed Main View and return, Cmd+B while zoomed out (implies --fixed)")
    parser.add_argument("--replay", type=Path,
                        help="replay the claimed Fit To Main View's zooms from this evidence directory (implies --handoff)")
    parser.add_argument("--fixed-fps", type=int, help="Godot --fixed-fps: every frame advances 1/N s")
    parser.add_argument("--navigated-typing", action="store_true",
                        help="then zoom out, type and Cmd+B: the view holds until the next key")
    parser.add_argument("--interrupt", action="store_true",
                        help="then Cmd+B while zoomed out and interrupt Fit To Main View (second Cmd+B, pan, pinch)")
    parser.add_argument("--interrupt-graph", action="store_true",
                        help="--interrupt over dense graph wires: ports, wire ends and routing through early and late second Cmd+B")
    parser.add_argument("--normal-render-loop", action="store_true",
                        help="macOS: Godot's render loop draws each frame once under the hidden-window guard")
    args = parser.parse_args()
    if args.normal_render_loop and sys.platform != "darwin":
        parser.error("--normal-render-loop changes the macOS hidden-window renderer only")
    if args.interrupt_graph:
        args.interrupt = True
    if args.interrupt and args.navigated_typing:
        parser.error("--interrupt and --navigated-typing run different scripts; pick one")
    if args.replay:
        args.handoff = True
    if args.evidence:
        args.evidence.mkdir(parents=True, exist_ok=False)
    # macOS's default temporary path can exceed Unix socket path limits.
    folder = nullcontext(args.evidence) if args.evidence else tempfile.TemporaryDirectory(prefix="gfx-", dir="/tmp" if os.name != "nt" else None)
    with folder as temporary:
        directory = Path(temporary)
        env = {k: v for k, v in os.environ.items() if not k.startswith(("GRAFFITTY_", "GFT_", "CODEX_"))}
        env["GRAFFITTY_EFFECT_FIXTURE"] = "1"
        if args.window:
            env["DOCK_SLIDE_WINDOW"] = {"wide": "1500x620", "tall": "900x1260"}.get(args.window, args.window)
        if args.typing:
            env["DOCK_SLIDE_TYPING"] = "1"
        if args.type_lead_ms is not None:
            env["DOCK_SLIDE_TYPE_LEAD_MS"] = str(args.type_lead_ms)
        if args.fixed or args.handoff:
            env["DOCK_SLIDE_FIXED"] = "1"
        if args.handoff:
            env["DOCK_SLIDE_HANDOFF"] = "1"
        script = "flat_3d_dock_slide_navigated_smoke.gd" if args.navigated_typing else SCRIPT
        if args.navigated_typing:
            env["DOCK_SLIDE_NAVIGATED_TYPING"] = "1"
        if args.interrupt:
            script = "flat_3d_dock_slide_interrupt_smoke.gd"
            env["DOCK_SLIDE_INTERRUPT"] = "1"
        if args.interrupt_graph:
            env["DOCK_SLIDE_INTERRUPT_GRAPH"] = "1"
        if args.replay:
            env["DOCK_SLIDE_REPLAY_ZOOMS"] = ",".join(replay_zooms(args.replay))
        for kind in ("CONFIG", "STATE", "CACHE", "DATA"):
            env[f"XDG_{kind}_HOME"] = str(directory / kind.lower())
        with PrivateServer(env, directory, "pwsh.exe" if os.name == "nt" else "/bin/sh") as owner:
            subprocess.run([str(owner.binary), "session", "new", "-d", "-s", "alpha"], env=env, check=True, timeout=20)
            evidence = directory / Path(script).stem
            evidence.mkdir()
            env["GRAFFITTY_TEST_EVIDENCE"] = str(evidence)
            graphics = prepare_background(env, evidence / "guard") if sys.platform == "darwin" else []
            if args.normal_render_loop:
                env["GRAFFITTY_E2E_NORMAL_RENDER_LOOP"] = "1"
                graphics = [argument for argument in graphics if argument != "--disable-render-loop"]
            with (evidence / "godot.log").open("w") as log:
                fixed_fps = ["--fixed-fps", str(args.fixed_fps)] if args.fixed_fps else []
                result = subprocess.run([os.environ.get("GODOT", "godot"), *graphics, *fixed_fps,
                                             "--path", str(ROOT / "frontends/godot/project"),
                                             "--script", "tests/" + script],
                                            env=env, stdout=log, stderr=subprocess.STDOUT, timeout=150 + 90 * args.typing + 60 * (args.fixed or args.handoff) + 60 * args.handoff + 120 * args.navigated_typing + 120 * args.interrupt + 60 * args.interrupt_graph)
            output = (evidence / "godot.log").read_text()
            print(output)
            if graphics and background_failures(evidence / "guard"):
                print(f"INVALID background guard: {background_failures(evidence / 'guard')}")
                raise SystemExit(2)
            if result.returncode == 2:
                print(f"INVALID cannot judge; see {evidence}")
                raise SystemExit(2)
            if result.returncode != 0 or "ERROR:" in output:
                print(f"FAIL see {evidence}")
                raise SystemExit(1)
            print(f"PASS Flat 3D Cmd+B; evidence {evidence}")


def replay_zooms(directory: Path) -> list:
    """The zooms a recorded run's claimed Fit To Main View showed, in order:
    its visible frames while zoomed out (flat_3d_dock_slide_smoke.gd trace)."""
    path = directory / "dock-slide-3d.json" if (directory / "dock-slide-3d.json").exists() else directory / "flat_3d_dock_slide_smoke" / "dock-slide-3d.json"
    rows = [row for row in json.loads(path.read_text()) if isinstance(row, dict) and row.get("case") == "handoff-main-claim"]
    zooms = [repr(row["inputs"]["navigation"][2]) for row in rows if row.get("overview") and not row.get("holding")]
    # The first visible frame is the tween's own first step, before the replay
    # can pause it; replaying it would add a frame the run did not have.
    zooms = zooms[1:]
    if not zooms:
        raise SystemExit(f"no claimed Fit To Main View frames in {path}")
    print(f"replaying {len(zooms)} zooms from {path}: {', '.join(zooms)}")
    return zooms


if __name__ == "__main__":
    main()
