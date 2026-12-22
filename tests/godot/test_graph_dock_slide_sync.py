#!/usr/bin/env python3
"""Cmd+B over a graph on an owned private server: each frame syncs the graph
at most once, and the slide never reroutes, rebuilds wire geometry or
re-solves a receipt after the reflow. Ports stay on their projected anchors.

Build the Godot extension first. GRAFFITTY_TEST_SERVER selects the fixture gft;
GODOT selects the renderer. No live user sessions are attached or restarted.

    GRAFFITTY_TEST_SERVER="$PWD/target/release/gft" uv run tests/godot/test_graph_dock_slide_sync.py [--world flat-3d] [--smoke pane-drag] [--evidence <new dir>]

--smoke pane-drag runs pane_drag_dock_slide_smoke.gd instead: Cmd+B during a
pane header drag keeps the pane under the pointer and the release ends the
drag (pane-drag-dock-slide.json). --smoke edges runs dock_slide_edges_smoke.gd:
the tiles' outer edges ride the docks' moving edges, content stays 1x and the
camera stays put (dock-slide-edges.json).

Exit 0 pass, 1 fail, 2 cannot judge. Evidence: graph_dock_slide_sync_smoke/
{godot.log, graph-dock-slide-sync.json}; the JSON has per-frame sync, route,
geometry and receipt counts for each case.
"""
import argparse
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
SMOKES = {"graph": "graph_dock_slide_sync_smoke.gd", "pane-drag": "pane_drag_dock_slide_smoke.gd",
          "edges": "dock_slide_edges_smoke.gd"}


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--world", default="", help="world plugin, for example flat-3d (default: the app's)")
    parser.add_argument("--smoke", choices=sorted(SMOKES), default="graph")
    parser.add_argument("--evidence", type=Path)
    args = parser.parse_args()
    script = SMOKES[args.smoke]
    if args.evidence:
        args.evidence.mkdir(parents=True, exist_ok=False)
    # macOS's default temporary path can exceed Unix socket path limits.
    folder = nullcontext(args.evidence) if args.evidence else tempfile.TemporaryDirectory(prefix="gfx-", dir="/tmp" if os.name != "nt" else None)
    with folder as temporary:
        directory = Path(temporary)
        env = {k: v for k, v in os.environ.items() if not k.startswith(("GRAFFITTY_", "GFT_", "CODEX_"))}
        env["GRAFFITTY_EFFECT_FIXTURE"] = "1"
        if args.world:
            env["GRAFFITTY_GRAPH_SLIDE_PLUGIN"] = args.world
        for kind in ("CONFIG", "STATE", "CACHE", "DATA"):
            env[f"XDG_{kind}_HOME"] = str(directory / kind.lower())
        with PrivateServer(env, directory, "pwsh.exe" if os.name == "nt" else "/bin/sh") as owner:
            subprocess.run([str(owner.binary), "session", "new", "-d", "-s", "alpha"], env=env, check=True, timeout=20)
            evidence = directory / Path(script).stem
            evidence.mkdir()
            env["GRAFFITTY_TEST_EVIDENCE"] = str(evidence)
            graphics = prepare_background(env, evidence / "guard") if sys.platform == "darwin" else []
            with (evidence / "godot.log").open("w") as log:
                result = subprocess.run([os.environ.get("GODOT", "godot"), *graphics,
                                         "--path", str(ROOT / "frontends/godot/project"),
                                         "--script", "tests/" + script],
                                        env=env, stdout=log, stderr=subprocess.STDOUT, timeout=240)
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
            print(f"PASS {args.smoke} during Cmd+B; evidence {evidence}")


if __name__ == "__main__":
    main()
