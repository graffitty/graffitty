"""Measure a fixed-time eight-column jump using registered physical window captures."""
import json
import re
import sys
from pathlib import Path

from PIL import Image, ImageChops, ImageDraw
from same_frame import read_srgb


def compare(directory):
    reference = json.loads((directory / "godot-ripple.json").read_text())
    log = (directory / "gpui.log").read_text()
    age_ms = round(1000 * reference["age"])
    assert f"Frozen trail {age_ms} ms" in log
    assert reference["seed"] == 1 and reference["duration"] == .14
    origins = re.findall(r"^Trail cell (\S+) (\S+)$", log, re.M)
    files = [("godot-ripple-window.png", reference["cell"]),
             ("gpui-1100.png", list(map(float, origins[-1])))]
    specs = [json.loads((directory / (name + ".json")).read_text()) for name, _ in files]
    assert specs[0] == specs[1] and specs[0]["pixels_per_point"] == 2
    crops = []
    for name, origin in files:
        image, _ = read_srgb(directory / name)
        x, y = (n * 2 for n in origin)
        assert max(abs(v - round(v)) for v in (x, y)) < .001
        x, y = round(x), round(y)
        # Include both 10 x 22 cells and the full shader margin on all sides.
        # ceil(80 * (.085 + .1) + 5.5 * 4 + 4) = 41 logical pixels.
        pad = 42 * 2
        crops.append(image.crop((x-pad, y-pad, x+180+pad, y+44+pad)))
    a, b = crops
    red, green, blue = ImageChops.difference(a, b).split()
    difference = ImageChops.lighter(red, ImageChops.lighter(green, blue))
    result = dict(age_ms=age_ms, physical_pixels=a.width*a.height,
                  full_over_8=sum(difference.histogram()[9:]))
    if (directory / "trail-world.json").exists() and result["full_over_8"]:
        marked = a.copy()
        peak, worst = -1, (0, 0)
        for y in range(difference.height):
            for x in range(difference.width):
                delta = difference.getpixel((x, y))
                if delta > 8:
                    marked.putpixel((x, y), (255, 0, 255))
                    if (delta, (x, y)) > (peak, worst):
                        peak, worst = delta, (x, y)
        result["worst_pixel"] = dict(crop=worst, godot=a.getpixel(worst), gpui=b.getpixel(worst))
        marked = marked.resize((2*a.width, 2*a.height), Image.Resampling.NEAREST)
        x, y = (2*n for n in worst)
        ImageDraw.Draw(marked).ellipse((x-10, y-10, x+10, y+10), outline="yellow")
        marked.save(directory / "trail-outliers.png")
    caret = (pad+160, pad, pad+180, pad+44)
    result["inside_caret_over_8"] = sum(difference.crop(caret).histogram()[9:])
    result["caret_samples"] = {
        name: dict(center=image.getpixel((pad+170, pad+22)), right_edge=image.getpixel((pad+179, pad+22)))
        for name, image in zip(("godot", "gpui"), crops)
    }
    if age_ms == 140:
        for name, image in zip(("godot", "gpui"), crops):
            red = image.getchannel("R")
            mid = (red.getpixel((pad+170, pad+22)) + red.getpixel((pad+150, pad+22))) / 2
            region = red.crop((caret[0]-6, pad-6, caret[2]+6, caret[3]+6))
            box = region.point(lambda v: 255 if v >= mid else 0).getbbox()
            assert box, "Expected a visible steady block"
            result["caret_samples"][name]["half_contrast_bounds_in_cell"] = [v-6 for v in box]
    # Godot explicitly masks the destination caret out of the trail shader.
    difference.paste(0, caret)
    result["outside_caret_over_8"] = sum(difference.histogram()[9:])
    (directory / "lightning.json").write_text(json.dumps(result, indent=2) + "\n")
    return result


if __name__ == "__main__":
    for path in sys.argv[1:]:
        print(compare(Path(path)))
