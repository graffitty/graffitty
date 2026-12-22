"""Trace one frozen Godot terminal from its linear ink texture to its displayed window."""
import json
import struct
from PIL import Image, ImageChops, ImageDraw
from same_frame import magenta_box, read_marker, read_srgb, stroke


def registration(image, nonce):
    x, y, right, bottom = magenta_box(image, (0, 0, *image.size))
    # Use both ends of the 34-block barcode to measure scale after window tiling.
    red, green, blue = image.crop((x, y, image.width, bottom)).split()
    yellow = ImageChops.subtract(ImageChops.darker(red, green), blue)
    guess = (right - x + bottom - y) / 2
    lo = max(0, int(25 * guess))
    hi = min(yellow.width, int(43 * guess))
    box = yellow.crop((lo, 0, hi, yellow.height)).point(lambda v: 255 if v > 160 else 0).getbbox()
    assert box, "Missing yellow end marker"
    start_center = (x + right) / 2
    end_center = x + lo + (box[0] + box[2]) / 2
    step = (end_center - start_center) / 33
    scale = step / 8
    marker = (start_center - step / 2, (y + bottom - step) / 2)
    read_marker(image, marker, step, nonce)
    # A lower fiducial independently measures the vertical scale.
    region = (x - 2, bottom + round(60*scale), right + 2, bottom + round(130*scale))
    r, g, b = image.crop(region).split()
    red_box = ImageChops.subtract(r, ImageChops.lighter(g, b)).point(lambda v: 255 if v > 160 else 0).getbbox()
    assert red_box, "Missing vertical alignment marker"
    cy = (y + bottom) / 2
    sy = (region[1] + (red_box[1] + red_box[3]) / 2 - cy) / 96
    return (start_center + 12 * scale, cy + 20 * sy), (scale, sy)


def physical_cell(root, window, root_cell, scale):
    assert (root.width * scale, root.height * scale) == window.size
    root_marker = magenta_box(root, (0, 0, *root.size))
    win_marker = magenta_box(window, (0, 0, *window.size))
    offset = [b - a * scale for a, b in zip(root_marker, win_marker)]
    assert offset[:2] == offset[2:], "Barcode extent differs from measured backing scale"
    return tuple(c * scale + off for c, off in zip(root_cell, offset))


def compare(directory):
    meta = json.loads((directory / "godot-frame.json").read_text())
    control, profile = read_srgb(directory / "control.png")
    crops = {"control": control.crop((60, 32, 76, 54))}
    geometry = {"control": dict(origin=(64, 32), scale=(1, 1), profile=profile)}
    for name, source in (("target", "terminal-marked"), ("root", "root-marked"), ("window", "godot-window-marked")):
        image, profile = read_srgb(directory / (source + ".png"))
        origin, scale = registration(image, meta["nonce"])
        spec = directory / "godot-window-marked.png.json"
        if spec.exists() and name == "root":
            origin, scale = meta["root_cell"], (1, 1)
        if spec.exists() and name == "window":
            backing = json.loads(spec.read_text())["pixels_per_point"]
            root, _ = read_srgb(directory / "root-marked.png")
            origin = physical_cell(root, image, meta["root_cell"], backing)
            scale = (backing, backing)
        x, y = origin
        sx, sy = scale
        bounds = (x - 4 * sx, y, x + 12 * sx, y + 22 * sy)
        if name == "target":
            # Match the controlled reference's opaque backing in linear light.
            # Use the original half floats. The PNG preview only locates the marker.
            raw = (directory / "terminal.rgba16f").read_bytes()
            assert len(raw) == image.width * image.height * 8
            bg = [((v / 255 + .055) / 1.055) ** 2.4 for v in (39, 43, 51)]
            left, top = int(bounds[0]), int(bounds[1])
            local = Image.new("RGB", (round(16 * sx) + 2, round(22 * sy) + 2))
            for j in range(local.height):
                for i in range(local.width):
                    rgba = struct.unpack_from("<4e", raw, ((top + j) * image.width + left + i) * 8)
                    light = [max(0, rgba[k] + bg[k] * (1 - rgba[3])) for k in range(3)]
                    local.putpixel((i, j), tuple(round(255 * min(1, 12.92 * v if v <= .0031308 else 1.055 * v ** (1/2.4) - .055)) for v in light))
            image = local
            bounds = (bounds[0]-left, bounds[1]-top, bounds[2]-left, bounds[3]-top)
            profile = "Linear sRGB premultiplied RGBA16F, composited over #272b33 and encoded to sRGB"
        crops[name] = image.resize((16, 22), Image.Resampling.BOX, box=bounds)
        geometry[name] = dict(origin=origin, scale=scale, profile=profile)
    strokes = {name: stroke(image) for name, image in crops.items()}
    counts = {f"{a}_vs_{b}": sum(ImageChops.difference(strokes[a], strokes[b]).histogram()[9:])
              for a, b in (("control", "target"), ("target", "window"), ("control", "window"),
                           ("target", "root"), ("root", "window"))}
    mask = Image.open(directory / "control-mask.png").convert("L")
    points = [(x, y) for y in range(22) for x in range(16) if mask.getpixel((x, y)) > 0]
    assert points and all(4 <= x < 14 for x, _ in points)
    def channel_span(point):
        colors = [crops[key].getpixel(point) for key in ("control", "target", "window")]
        return max(max(channel) - min(channel) for channel in zip(*colors))

    point = max(points, key=channel_span)
    rgb = {name: image.getpixel(point) for name, image in crops.items()}
    result = dict(meta, geometry=geometry, pixels_over_8=counts, cell_pixel=(point[0]-4, point[1]),
                  coverage=mask.getpixel(point), rgb=rgb)
    (directory / "godot-trace.json").write_text(json.dumps(result, indent=2) + "\n")
    strip = Image.new("RGB", (512, 198))
    for i, (name, crop) in enumerate(crops.items()):
        strip.paste(crop.resize((128, 176), Image.Resampling.NEAREST), (128*i, 22))
        ImageDraw.Draw(strip).text((128*i+4, 4), name, fill="white")
    strip.save(directory / "godot-trace.png")
    print(json.dumps(result))
