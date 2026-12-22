"""Compare the outer two physical pixels along the measured rounded card."""
import json
from math import hypot
from PIL import Image, ImageChops


def compare(directory, mode):
    results = {}
    for stage in ("visible", "wide"):
        ref = directory / f"godot-strip-{stage}-window.png"
        actual = directory / f"gpui-strip-{stage}.png"
        info = json.loads((directory / f"gpui-strip-{stage}.json").read_text())
        retina = json.loads((directory / (actual.name + ".json")).read_text())
        reference_grid = json.loads((directory / (ref.name + ".json")).read_text())
        assert retina == reference_grid, (retina, reference_grid)
        scale = retina["pixels_per_point"]
        x, y, w, h = [round(v * scale) for v in info["strip"]]
        radius = 3 * scale
        a, b = (Image.open(p).convert("RGB") for p in (ref, actual))
        assert a.getpixel((x-6, y-6)) == b.getpixel((x-6, y-6)), "Backing colors differ"
        diff = ImageChops.difference(a, b)
        peaks = dict.fromkeys(("top", "bottom", "left", "right", "corners"), 0)
        for j in range(-2, h+2):
            for i in range(-2, w+2):
                dx = abs(i+.5-w/2) - w/2 + radius
                dy = abs(j+.5-h/2) - h/2 + radius
                distance = hypot(max(dx, 0), max(dy, 0)) + min(max(dx, dy), 0) - radius
                if 0 <= distance < 2:
                    if dx > 0 and dy > 0:
                        edge = "corners"
                    elif dx > dy:
                        edge = "left" if i < w/2 else "right"
                    else:
                        edge = "top" if j < h/2 else "bottom"
                    peaks[edge] = max(peaks[edge], max(diff.getpixel((x+i, y+j))))
        results[info["texts"][-1]] = peaks
        print(mode, info["texts"][-1], "maximum outer-band RGB difference", peaks)
        if mode == "filtered":
            assert max(peaks.values()) <= 8, peaks
    (directory / "strip-edge.json").write_text(json.dumps(results, indent=2) + "\n")


def compare_crossing(directory):
    """Compare both cards where their bottom edge crosses the blue indicator."""
    wide = json.loads((directory / "gpui-strip-wide.json").read_text())
    x, y, width, height = (round(2 * v) for v in wide["strip"])
    crop = (x - 2, y + height - 10, x + width + 2, y + height + 2)
    for stage in ("visible", "wide"):
        names = (f"godot-strip-{stage}-window.png", f"gpui-strip-{stage}.png")
        a, b = (Image.open(directory / name).convert("RGB").crop(crop) for name in names)
        delta = ImageChops.difference(a, b)
        channels = delta.split()
        peak = ImageChops.lighter(ImageChops.lighter(*channels[:2]), channels[2])
        above = sum(peak.histogram()[9:])
        print(stage, "crossing maximum RGB difference", peak.getextrema()[1], "pixels above 8", above)
        assert above == 0, (stage, crop, peak.getextrema()[1], above)
