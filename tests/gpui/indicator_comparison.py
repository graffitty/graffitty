"""Compare straight indicator edges on the original physical grid."""
import json

from PIL import Image, ImageChops


def compare(directory):
    apps = ("godot", "gpui")
    stages = ("pan", "fit", "return")
    capture = json.loads((directory / "godot-pan.png.json").read_text())
    images = {}
    for stage in stages:
        for app in apps:
            file = directory / f"{app}-{stage}.png"
            assert json.loads(file.with_suffix(".png.json").read_text()) == capture
            images[app, stage] = Image.open(file).convert("RGB")
    scale = capture["pixels_per_point"]
    width, height = capture["pixels"]
    y = height // 2
    reference = images["godot", "pan"]
    main = next(x for x in range(width) if reference.getpixel((x, y)) == (142, 202, 255))
    focus = main + int(36 * scale)
    spans = {"main": (main - 12*scale, main + 12*scale),
             "focused": (focus - 12*scale, focus + 12*scale)}
    report = {}
    for stage in ("pan", "return"):
        for name, (left, right) in spans.items():
            box = (left, y-64, right, y+64)
            a, b = [images[app, stage].crop(box) for app in apps]
            difference = ImageChops.difference(a, b)
            r, g, blue = difference.split()
            histogram = ImageChops.lighter(ImageChops.lighter(r, g), blue).histogram()
            report[f"{stage}_{name}"] = {"pixels": a.width*a.height,
                                        "over_8": sum(histogram[9:]),
                                        "max_channel_error": max(i for i,n in enumerate(histogram) if n)}
    # At Main both edges have moved back 120 points. Include the gutter and
    # adjoining pane in the strip. Ordinary backgrounds have low blue chroma.
    first_frames = {"godot": "godot-first-fit.png", "gpui": "drawable-marked.png"}
    for app in apps:
        for frame, image in (("first", Image.open(directory / first_frames[app]).convert("RGB")),
                             ("displayed", images[app, "fit"])):
            density = image.width / width
            assert image.height == round(height * density)
            box = tuple(round(v*density) for v in (main-120*scale, y-64, focus-116*scale, y+64))
            # Both sides of each former edge must have their flat interior color
            # on the first settled frame, even for a faint one-channel remnant.
            split = round((focus - 120 * scale) * density)
            residual = 0
            for left, right in [(box[0], split), (split, box[2])]:
                strip = image.crop((left, box[1], right, box[3]))
                sample = strip.getpixel((strip.width // 2, strip.height // 2))
                delta = ImageChops.difference(strip, Image.new("RGB", strip.size, sample))
                channels = delta.split()
                peak = ImageChops.lighter(channels[0], ImageChops.lighter(*channels[1:]))
                residual += sum(peak.histogram()[1:])
            report[f"fit_{app}_{frame}"] = {"nonuniform_pixels": residual}
    (directory/"indicator-profiles.json").write_text(json.dumps(report, indent=2))
    print(json.dumps(report))
    assert all(v.get("over_8", 0) == 0 and v.get("nonuniform_pixels", 0) == 0 for v in report.values())
