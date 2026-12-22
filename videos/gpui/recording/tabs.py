"""Build a local Push/Pull gallery from saved world_tab_probe.py evidence."""
import argparse
import json
from pathlib import Path
import sys
import tomllib

ROOT = Path(__file__).resolve().parents[3]
sys.path[:0] = [str(ROOT / "videos/shared"), str(ROOT / "tests/gpui"), str(Path(__file__).resolve().parent)]
from gpui_movie import encode, tab_sequence
from gallery import WORLD_ID, gallery
from video_artifacts import artifact_root, export_path
from world_tab_probe import verify


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("takes", type=Path, nargs="+", help="one evidence folder per world and direction")
    parser.add_argument("--output", type=Path, default=artifact_root() / "gpui/tabs")
    args = parser.parse_args()
    takes = {}
    for folder in args.takes:
        config = tomllib.loads((folder / "config/graffitty/client.toml").read_text())
        worlds = set(config["worlds"])
        if len(worlds) != 1 or not WORLD_ID.fullmatch(next(iter(worlds))):
            parser.error(f"Expected one valid world ID in {folder}")
        world = worlds.pop()
        record = json.loads((folder / "world-tab.json").read_text())
        direction = "pull" if record["reverse"] else "push"
        target = export_path(args.output / direction / f"{world}.mp4")
        if target in takes:
            parser.error(f"Duplicate take for {target.name} ({direction})")
        names = tab_sequence(record)
        verify(folder)
        takes[target] = folder, names
    for target, (folder, names) in takes.items():
        print(encode(folder, target, names))
    for folder in sorted({target.parent for target in takes}):
        print(gallery(folder, title=f"Tab switch · {folder.name.title()}", effect="Camera and terminal motion"))


if __name__ == "__main__":
    main()
