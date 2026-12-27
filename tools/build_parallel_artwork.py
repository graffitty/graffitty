# /// script
# requires-python = ">=3.11"
# dependencies = ["pillow==12.3.0"]
# ///
"""Rebuild the Parallel node's artwork from its original picture.

    uv run tools/build_parallel_artwork.py          # write luminance.bin
    uv run tools/build_parallel_artwork.py --check  # only compare with it

Reads `apps/cli/assets/parallel/reference.png`: crops it to the metal, adds a
black border and shrinks it to the 224x126 grayscale map that the CLI embeds.
"""
import argparse
from pathlib import Path
import sys

from PIL import Image, ImageOps

FOLDER = Path(__file__).resolve().parent.parent / "apps/cli/assets/parallel"
SIZE = (224, 126)  # IMAGE_WIDTH and IMAGE_HEIGHT in apps/cli/src/parallel_display.rs
BACKGROUND = 16  # Pixels this dark or darker are not metal.
BORDER = 16


def luminance() -> bytes:
    gray = Image.open(FOLDER / "reference.png").convert("L")
    metal = gray.point(lambda value: 255 if value > BACKGROUND else 0).getbbox()
    framed = ImageOps.expand(gray.crop(metal), BORDER, fill=0)
    return framed.resize(SIZE, Image.Resampling.LANCZOS).tobytes()


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--check", action="store_true", help="compare without writing")
    output, built = FOLDER / "luminance.bin", luminance()
    if parser.parse_args().check:
        if output.read_bytes() != built:
            sys.exit("luminance.bin differs from reference.png. Run this without --check.")
        print("luminance.bin matches reference.png")
    else:
        output.write_bytes(built)
        print(f"Wrote {output}")


if __name__ == "__main__":
    main()
