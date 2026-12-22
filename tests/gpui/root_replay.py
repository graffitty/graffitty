"""Measure the replay at the root's native resolution, before desktop presentation."""
import json
from math import floor
from PIL import Image, ImageChops
from same_frame import stroke


def inverse(point, matrix):
    xx, xy, yx, yy, dx, dy = matrix
    x, y = point[0] - dx, point[1] - dy
    det = xx * yy - xy * yx
    return ((yy * x - yx * y) / det, (xx * y - xy * x) / det)


def compare(directory):
    draw = json.loads((directory / "draw.json").read_text())
    trace = json.loads((directory / "godot-trace.json").read_text())
    left, top = map(round, trace["geometry"]["root"]["origin"])
    bounds = (left - 4, top, left + 12, top + 22)
    images = {name: Image.open(directory / f"root-{name}.png").convert("RGB").crop(bounds)
              for name in ("background", "replay", "marked")}
    point = (10, 12)  # Crop starts four pixels to the left of the cell.
    rgb = {name: image.getpixel(point) for name, image in images.items()}
    assert rgb["background"] != rgb["marked"], "Terminal ink still present in backing capture"
    delta = ImageChops.difference(stroke(images["replay"]), stroke(images["marked"]))
    world = inverse((left + 6.5, top + 12.5), draw["root_container"])

    def terminal_edge(world_point):
        local = inverse(inverse(world_point, draw["sheet"]), draw["pane"])
        return [v * tex / size for v, tex, size in zip(local, draw["terminal_size"], draw["pane_size"])]

    taps = []
    for y in (floor(world[1] - .5), floor(world[1] - .5) + 1):
        for x in (floor(world[0] - .5), floor(world[0] - .5) + 1):
            center = (x + .5, y + .5)
            weight = (1 - abs(world[0] - center[0])) * (1 - abs(world[1] - center[1]))
            taps.append(dict(world_texel=[x, y], weight=weight, terminal_edge=terminal_edge(center)))
    result = dict(cell_pixel=[6, 12], root_pixel=[left + 6, top + 12], world_edge=world,
                  terminal_edge=terminal_edge(world), world_taps=taps, rgb=rgb,
                  pixels_over_8=sum(delta.histogram()[9:]), crop_pixels=delta.width * delta.height,
                  max_rgb_difference=max(hi for _, hi in ImageChops.difference(
                      images["replay"], images["marked"]).getextrema()))
    (directory / "root-replay.json").write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps(result))
