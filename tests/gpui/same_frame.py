"""Compare a frozen Metal drawable, its displayed window, and the Godot terminal cell."""
import io
import json
import re

from PIL import Image, ImageChops, ImageCms, ImageDraw


def read_srgb(path):
    image = Image.open(path)
    rgb = image.convert("RGB")
    if profile := image.info.get("icc_profile"):
        source = ImageCms.ImageCmsProfile(io.BytesIO(profile))
        return ImageCms.profileToProfile(rgb, source, ImageCms.createProfile("sRGB")), ImageCms.getProfileDescription(source).strip()
    if "srgb" in image.info:
        return rgb, "sRGB (PNG sRGB chunk)"
    raise ValueError(f"Missing color profile in {path.name}")


def magenta_box(image, region):
    red, green, blue = image.crop(region).split()
    mask = ImageChops.subtract(ImageChops.darker(red, blue), green)
    box = mask.point(lambda v: 255 if v > 150 else 0).getbbox()
    if not box:
        raise ValueError("Missing alignment marker")
    return tuple(value + region[i % 2] for i, value in enumerate(box))


def read_marker(image, origin, step, nonce):
    ox, oy = origin
    for i in range(34):
        rgb = image.getpixel((round(ox + (i + 0.5) * step), round(oy + step / 2)))
        expected = ((255, 0, 255) if i == 0 else (255, 255, 0) if i == 33
                    else (255,) * 3 if (nonce >> (i - 1)) & 1 else (0,) * 3)
        if max(abs(a - b) for a, b in zip(rgb, expected)) > 60:
            raise ValueError(f"Frame marker mismatch in block {i}")


def stroke(crop):
    red, green, blue = crop.split()
    ink = ImageChops.darker(ImageChops.subtract(green, red), ImageChops.subtract(blue, red))
    bg = ink.getpixel((0, 0))
    return ink.point(lambda value: max(0, value - bg))


def compare(directory, glyph_mode, root_reference=None):
    meta = json.loads((directory / "frame.json").read_text())
    images, profiles = {}, {}
    for key, filename in (("drawable", "drawable-marked"), ("window", "window-marked"), ("godot", "godot-4300")):
        images[key], profiles[key] = read_srgb(directory / (filename + ".png"))
    matches = re.findall(r"^Same-frame cell (.*)$", (directory / "gpui.log").read_text(), re.M)
    x, y, scale, zoom, baseline = map(float, matches[-1].split())
    assert zoom == 1 and baseline == 17
    d = images["drawable"]
    assert list(d.size) == meta["drawable_size"]
    step = meta["block_device_pixels"]
    mx, my = meta["marker_device_origin"]
    read_marker(d, (mx, my), step, meta["nonce"])
    # Locate the mark at the requested capture density independently
    # to account for any content offset within the captured NSWindow.
    w = images["window"]
    wx, wy, _, _ = magenta_box(w, (0, 0, 80, 120))
    physical = directory / "window-marked.png.json"
    capture_scale = json.loads(physical.read_text())["pixels_per_point"] if physical.exists() else 1
    read_marker(w, (wx, wy), step * capture_scale / scale, meta["nonce"])
    gx, gy, gr, gb = magenta_box(images["godot"], (100, 90, 950, 650))
    assert (gr - gx, gb - gy) == (8, 8)
    origins = {"godot": (gx + 16, gy + 8), "window": (x * capture_scale + wx - mx * capture_scale / scale, y * capture_scale + wy - my * capture_scale / scale),
               "drawable": (x * scale, y * scale)}
    crops = {}
    drawable_crop = None
    strip = Image.new("RGB", (16 * 8 * 3, 22 * 8 + 22))
    labels = ImageDraw.Draw(strip)
    for i, (key, origin) in enumerate(origins.items()):
        factor = scale if key == "drawable" else capture_scale if key == "window" else 1
        # Include four pixels left of the cell and two on its right.
        left, top = round(origin[0] - 4 * factor), round(origin[1])
        crop = images[key].crop((left, top, left + round(16 * factor), top + round(22 * factor)))
        crop = crop.resize((16, 22), Image.Resampling.BOX)
        if key == "drawable":
            drawable_crop = crop
        crops[key] = stroke(crop)
        assert crops[key].getextrema()[1] > 100, f"Missing x in {key}"
        strip.paste(crop.resize((128, 176), Image.Resampling.NEAREST), (128 * i, 22))
        labels.text((128 * i + 4, 4), key, fill="white")
    counts = {f"{a}_vs_{b}": sum(ImageChops.difference(crops[a], crops[b]).histogram()[9:])
              for a, b in (("drawable", "godot"), ("window", "godot"), ("drawable", "window"))}
    strip.save(directory / "same-frame-crops.png")
    result = dict(meta, glyph_mode=glyph_mode, source_profiles=profiles, comparison_profile="sRGB", cell_origins=origins,
                  backing_scale=scale, baseline=baseline, zoom=zoom, pixels_over_8=counts)
    if root_reference:
        root, _ = read_srgb(root_reference / "root-marked.png")
        trace = json.loads((root_reference / "godot-trace.json").read_text())
        origin = trace.get("root_cell", trace["geometry"]["root"]["origin"])
        rx, ry = map(round, origin)
        reference = root.crop((rx - 4, ry, rx + 12, ry + 22))
        diff = ImageChops.difference(crops["drawable"], stroke(reference))
        counts["drawable_vs_saved_root"] = sum(diff.histogram()[9:])
        result["cell_6_12_rgb"] = {"drawable": drawable_crop.getpixel((10, 12)),
                                   "saved_root": reference.getpixel((10, 12))}
        print(json.dumps(result["cell_6_12_rgb"]))
    if physical.exists() and root_reference:
        from physical_window import compare as compare_windows
        compare_windows(directory, root_reference, w, origins["window"], (x, y))
    (directory / "same-frame.json").write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps(counts))
