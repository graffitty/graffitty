#!/usr/bin/env python3
"""Record a 60 fps GPUI session switch with a private server and local world."""
import argparse
from contextlib import chdir
import os
from pathlib import Path
import shlex
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[3]
sys.path[:0] = [str(ROOT / "videos/shared"), str(ROOT / "tests/gpui")]
import world_flight_probe as flight
from gpui_movie import export
from gallery import gallery
from video_artifacts import artifact_root, export_path


def fixture(title, lines):
    # Set the terminal title before clearing the shell prompt.
    header = rf"\033]2;{title}\007\033[2J\033[H\033[?25l\033[1;36m  {title}\033[0m"
    text = header + r"\r\n  " + r"\r\n  ".join(lines)
    return "stty -echo; printf '%b' " + shlex.quote(text) + "; sleep 600"


def commands(world):
    if world == "bistro":
        return (fixture("BISTRO   /   SERVICE", ["$ orders --open", "", "04   Mushroom risotto", "08   Lemon tart", "12   Espresso"]),
                fixture("BISTRO   /   KITCHEN", ["$ orders --ready", "", "04   Ready for pickup", "08   Plating", "12   Brewing"]))
    return (fixture("LANDSCAPE   /   ROUTE", ["$ walk --plan", "", "01   Trailhead", "02   Ridge", "03   Lookout"]),
            fixture("LANDSCAPE   /   FIELD NOTES", ["$ walk --status", "", "Trailhead  visited", "Ridge      visited", "Lookout next"]))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--plugin", type=flight.world_folder)
    mode.add_argument("--gallery", action="store_true", help="rebuild the local gallery without launching GPUI")
    parser.add_argument("--gpui", type=Path, default=ROOT / "target/release/graffitty-gpui")
    parser.add_argument("--server", type=Path, default=ROOT / "target/release/gft")
    parser.add_argument("--output", type=Path, default=artifact_root() / "gpui")
    args = parser.parse_args()
    if args.gallery:
        print(gallery(export_path(args.output / "index.html").parent))
        return
    target = export_path(args.output / (args.plugin.name + ".mp4"))
    os.environ["GRAFFITTY_TEST_SERVER"] = str(args.server.resolve(strict=True))
    before = flight.checks.live_layout_hash()
    with tempfile.TemporaryDirectory(prefix="gpui-movie-") as scratch:
        take = Path(scratch) / "take"
        binary = args.gpui.resolve(strict=True)
        project = Path(scratch) / args.plugin.name
        project.mkdir()
        try:
            with chdir(project):
                flight.run(binary, args.plugin, take, "simulated", commands=commands(args.plugin.name))
        finally:
            if before != flight.checks.live_layout_hash():
                raise RuntimeError("The live layout changed during recording")
        export(take, target)
        print(target)
    print(gallery(target.parent))


if __name__ == "__main__":
    main()
