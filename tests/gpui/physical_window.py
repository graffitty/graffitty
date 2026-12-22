"""Register physical ScreenCaptureKit samples before reducing either glyph crop."""
import json
from math import floor
from PIL import Image, ImageChops
from same_frame import read_srgb, stroke
from godot_frame import physical_cell, registration


def probe(image, origin, scale):
    center = [o + c * scale for o, c in zip(origin, (6.5, 12.5))]
    base = [floor(c - .5) for c in center]
    taps = []
    for y in (base[1], base[1] + 1):
        for x in (base[0], base[0] + 1):
            weight = (1 - abs(x + .5 - center[0])) * (1 - abs(y + .5 - center[1]))
            taps.append(dict(xy=[x, y], weight=weight, rgb=image.getpixel((x, y))))
    return dict(center=center, taps=taps, rgb=[sum(t["weight"] * t["rgb"][i] for t in taps) for i in range(3)])


def compare(directory, reference, gpui, gpui_origin, logical_cell):
    godot, _ = read_srgb(reference / "godot-window-marked.png")
    root, _ = read_srgb(reference / "root-marked.png")
    meta = json.loads((reference / "godot-frame.json").read_text())
    specs = [json.loads((d / name).read_text()) for d, name in (
        (reference, "godot-window-marked.png.json"), (directory, "window-marked.png.json"))]
    assert specs[0] == specs[1], f"Different display or capture geometry: {specs}"
    spec = specs[0]
    assert godot.size == gpui.size == tuple(spec["pixels"])
    scale = spec["pixels_per_point"]
    assert (root.width * scale, root.height * scale) == godot.size
    # The barcode is part of the terminal at every stage. Check the nonce and
    # measure its displacement independently of the glyph.
    registration(godot, meta["nonce"])
    godot_origin = physical_cell(root, godot, meta["root_cell"], scale)
    report = dict(capture=spec, windows={})
    crops = []
    for name, image, logical, origin in (
        ("godot", godot, meta["root_cell"], godot_origin), ("gpui", gpui, logical_cell, gpui_origin)):
        report["windows"][name] = dict(root_to_window_scale=scale, root_cell=logical,
            translation=[b - a * scale for a, b in zip(logical, origin)],
            physical_cell=origin, probe=probe(image, origin, scale))
        # Fail explicitly if extracting an integer crop would lose subpixel phase.
        assert max(abs(v - round(v)) for v in origin) < .001, f"Fractional {name} cell: {origin}"
        x, y = map(round, origin)
        crops.append(image.crop((x - 4*scale, y, x + 12*scale, y + 22*scale)))
    def count(a, b):
        return sum(ImageChops.difference(stroke(a), stroke(b)).histogram()[9:])
    report["physical"] = dict(over_8=count(*crops), pixels=crops[0].width*crops[0].height)
    logical = [im.resize((16, 22), Image.Resampling.BOX) for im in crops]
    report["logical"] = dict(over_8=count(*logical), pixels=352)
    (directory / "physical-window.json").write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps({key:report[key] for key in ("physical", "logical")}))


def compare_ripple(directory):
    import re
    ref = json.loads((directory / "godot-ripple.json").read_text())
    matches = re.findall(r"^Same-frame cell (.*)$", (directory / "gpui.log").read_text(), re.M)
    x, y, backing, zoom, baseline = map(float, matches[-1].split())
    assert zoom == 1 and baseline == 17
    crops = []
    specs = []
    for filename, origin in (("godot-ripple-window.png", ref["cell"]), ("gpui-1100.png", (x, y))):
        specs.append(json.loads((directory / (filename + ".json")).read_text()))
        image, _ = read_srgb(directory / filename)
        sx, sy = (round(v * backing) for v in origin)
        box = (sx-round(4*backing), sy, sx+round(12*backing), sy+round(22*backing))
        crops.append(image.crop(box))
    assert specs[0] == specs[1] and specs[0]["pixels_per_point"] == backing
    def count(images):
        masks = [stroke(image) for image in images]
        assert all(m.getextrema()[1] > 50 for m in masks), "Animated ink outside registered cell"
        return sum(ImageChops.difference(*masks).histogram()[9:])
    phase = re.search(r"^Frozen ripple 1100 ms, phase ([^,]+), amplitude (.+)$", (directory / "gpui.log").read_text(), re.M)
    assert phase and float(phase[2]) > 0, "GPUI did not render the fixed active ripple"
    assert abs(float(phase[1]) - ref["phase"]) < .0001
    assert abs(float(phase[2]) - ref["amplitude"]) < .0001
    masks = [stroke(image) for image in crops]
    delta = ImageChops.difference(*masks)
    peak = delta.getextrema()[1]
    index = delta.tobytes().index(peak)
    row, col = divmod(index, delta.width)
    worst = dict(cell_pixel=[col - round(4*backing), row], delta=peak,
                 godot=masks[0].getpixel((col, row)), gpui=masks[1].getpixel((col, row)))
    report = dict(worst_stroke=worst, seconds=ref["seconds"], gpui_phase=float(phase[1]), gpui_amplitude=float(phase[2]), godot_phase=ref["phase"], godot_amplitude=ref["amplitude"],
                  physical_over_8=count(crops), pixels=crops[0].width*crops[0].height,
                  logical_over_8=count([im.resize((16,22), Image.Resampling.BOX) for im in crops]))
    (directory / "physical-ripple.json").write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps(report))
