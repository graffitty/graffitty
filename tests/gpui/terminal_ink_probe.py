"""Compare changing and retained terminal pixels on the macOS Metal or wgpu release bench."""

import argparse
import os
from pathlib import Path
import subprocess
import tempfile

from PIL import Image, ImageChops


def capture(binary, directory, *options):
    directory.mkdir()
    subprocess.run(
        [binary, "--bench-terminal", "--offscreen", "--progress-panes=100", *options],
        env=dict(os.environ, GRAFFITTY_TEST_GRID_DIR=str(directory)),
        check=True, timeout=120,
    )


def compare(root):
    for name in ("static-8.png", "progress-8.png", "zoom-8.png", "zoom-9.png"):
        with Image.open(root / "retained" / name) as reference:
            if all(lo == hi for lo, hi in reference.convert("RGB").getextrema()):
                raise ValueError(f"{name} has no visible ink")
            for variant in ("transient", "redrawn"):
                with Image.open(root / variant / name) as actual:
                    if reference.size != actual.size:
                        raise ValueError(f"{name} changed size in {variant}")
                    diff = ImageChops.difference(reference.convert("RGBA"), actual.convert("RGBA"))
                    peak = max(hi for _, hi in diff.getextrema())
                    if peak:
                        raise ValueError(f"{name} differs in {variant} by up to {peak}/255")
        print(f"{name} matches both redraw paths")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        capture(args.binary, root / "retained")
        capture(args.binary, root / "transient", "--transient-ink")
        capture(args.binary, root / "redrawn", "--full-redraw")
        compare(root)
