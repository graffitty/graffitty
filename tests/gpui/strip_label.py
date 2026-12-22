"""Compare glyph coverage on a two-samples-per-point grid relative to the card."""
import json
from math import ceil, floor
from PIL import Image, ImageChops, ImageDraw


def coverage_grid(source, scale, origin):
    # Integrate source pixels over each half-point square. Include the fractional
    # card origin so the resampling itself introduces no baseline adjustment.
    grid = Image.new("L", (78, 36))
    for y in range(grid.height):
        for x in range(grid.width):
            left = origin[0] + (4 + x / 2) * scale
            top = origin[1] + (2 + y / 2) * scale
            right, bottom = left + scale / 2, top + scale / 2
            ink = 0.
            for j in range(floor(top), ceil(bottom)):
                for i in range(floor(left), ceil(right)):
                    weight = (min(right, i + 1) - max(left, i)) * (min(bottom, j + 1) - max(top, j))
                    ink += source.getpixel((i, j)) * weight
            grid.putpixel((x, y), round(ink / (scale / 2) ** 2))
    return grid


def production_counts(directory, reference):
    trace = json.loads((directory / "strip-ink.json").read_text())
    coverage = Image.frombytes("L", tuple(trace["size"]), (directory / "strip-ink.alpha8").read_bytes())
    alpha = Image.open(directory / "godot-strip-source.png").getchannel("A")
    background = alpha.getpixel((4, 12))
    gold = alpha.point(lambda value: round(255 * max(0, value-background) / (255-background)))
    source = Image.new("L", gold.size)
    source.paste(coverage, tuple(a-b for a,b in zip(trace["origin"], reference["crop_origin"])))
    scale = reference["scale"]
    box = tuple(round(v * scale) for v in (3, 2, 41, 20))
    delta = ImageChops.difference(gold, source).crop(box)
    report = dict(workspace_over_8=sum(delta.histogram()[9:]), workspace_peak=delta.getextrema()[1])
    predicted = native_workspace(directory, dict(reference, source_phase=reference["ink_phase"]), "native-replay", gold.size)
    numeral = reference["glyphs"][1]
    left = round(numeral["x"] * scale)
    right = round((numeral["x"] + numeral["advance"]) * scale)
    numeral_box = (left, 0, right, round(19 * scale))
    live_row, predicted_row = (mask.crop(numeral_box).getbbox()[1] for mask in (gold, predicted))
    assert live_row == predicted_row, (live_row, predicted_row)
    report.update(live_row=live_row, predicted_row=predicted_row, **displayed_counts(directory))
    for name, rect in reference.get("icons", {}).items():
        prefix = directory / (name + "-ink")
        if not prefix.with_suffix(".json").is_file():
            continue
        info = json.loads(prefix.with_suffix(".json").read_text())
        coverage = Image.frombytes("L", tuple(info["size"]), prefix.with_suffix(".alpha8").read_bytes())
        source = Image.new("L", gold.size)
        source.paste(coverage, tuple(a-b for a,b in zip(info["origin"], reference["crop_origin"])))
        x, y, w, h = rect
        ox, oy = reference["ink_phase"]
        box = (floor(ox+x*scale)-1, floor(oy+y*scale)-1,
               ceil(ox+(x+w)*scale)+1, ceil(oy+(y+h)*scale)+1)
        delta = ImageChops.difference(source, gold).crop(box)
        report[name + "_workspace_over_8"] = sum(delta.histogram()[9:])
        report[name + "_workspace_peak"] = delta.getextrema()[1]
    (directory / "production-label.json").write_text(json.dumps(report, indent=2))
    return report


def compare(directory):
    reference = json.loads((directory / "godot-label.json").read_text())
    if (directory / "strip-ink.json").exists():
        return production_counts(directory, reference)
    alpha = Image.open(directory / "godot-strip-source.png").getchannel("A")
    background = alpha.getpixel((4, 12))
    alpha = alpha.point(lambda a: round(255 * max(0, a - background) / (255 - background)))
    godot = coverage_grid(alpha, reference["scale"], reference["source_phase"])

    card = json.loads((directory / "gpui-label-card.json").read_text())
    source = None
    glyphs = sorted(directory.glob("label-glyph-*.txt"))
    assert glyphs, "GPUI glyph masks missing"
    baselines = set()
    for glyph in glyphs:
        face, _, baseline, x, y, w, h, font_size, scale = map(float, glyph.read_text().split())
        baselines.add(baseline - card[1])
        mask = Image.frombytes("L", (int(w), int(h)), glyph.with_suffix(".mask").read_bytes())
        if source is None:
            source = Image.new("L", (ceil(50 * scale), ceil(25 * scale)))
        at = (round(x) - floor(card[0] * scale), round(y) - floor(card[1] * scale))
        source.paste(ImageChops.lighter(source.crop((*at, at[0]+int(w), at[1]+int(h))), mask), at)
    assert len(baselines) == 1
    gpui = coverage_grid(source, scale, [v * scale % 1 for v in card])
    diff = ImageChops.difference(godot, gpui)
    report = {"godot_face": reference["face"], "godot_baseline": reference["baseline"],
              "gpui_face": (directory / f"label-face-{int(face)}.txt").read_text(),
              "gpui_baseline": baselines.pop(), "gpui_size": font_size, "gpui_raster_scale": scale,
              "samples": diff.width * diff.height, "coverage_delta_over_8": sum(diff.histogram()[9:])}
    report.update(displayed_counts(directory))
    canvas = Image.new("RGB", (3*78*3, 36*3+22))
    for i, (name, grid) in enumerate((("Godot", godot), ("GPUI", gpui), ("Absolute difference", diff))):
        canvas.paste(grid.resize((234,108), Image.Resampling.NEAREST), (234*i,22))
        ImageDraw.Draw(canvas).text((234*i+4,3), name, fill="white")
    canvas.save(directory / "strip-label-coverage.png")
    (directory / "strip-label-coverage.json").write_text(json.dumps(report, indent=2))
    return report

def native_workspace(directory, ref, mode, dimensions):
    from pathlib import Path
    atlas = Image.open(directory / "godot-native-label.png").getchannel("A")
    density = ref["mask_pixels_per_point"]
    result = Image.new("L", dimensions)
    if mode.startswith("freetype"):
        import freetype
        face = freetype.Face(str(Path(__file__).resolve().parents[2] / "frontends/gpui/fonts/GodotOpenSansSemiBold.ttf"))
        face.set_char_size(round(ref["size"] * floor(ref["viewport_oversampling"] * 64)))
    for index, glyph in enumerate(ref["glyphs"]):
        mask = atlas.crop((64 * index, 0, 64 * (index + 1), 64))
        if mode.startswith("freetype"):
            face.load_glyph(glyph["id"], freetype.FT_LOAD_RENDER | freetype.FT_LOAD_TARGET_LIGHT)
            slot = face.glyph
            bitmap = slot.bitmap
            saved_mask = mask
            mask = Image.new("L", (64, 64))
            if bitmap.width:
                ink = Image.frombytes("L", (bitmap.width, bitmap.rows), bytes(bitmap.buffer))
                mask.paste(ink, (12 + slot.bitmap_left, 40 - slot.bitmap_top))
            assert not ImageChops.difference(mask, saved_mask).getbbox(), glyph
        # Map native texel centers to the same fractional card-space pen used in Godot.
        ratio = density / ref["scale"]
        x = 12 - density * glyph["x"] - ratio * ref["source_phase"][0]
        phase_y = 0 if mode == "freetype-aligned" else ref["source_phase"][1]
        y = 40 - density * ref["baseline"] - ratio * phase_y
        sampled = mask.transform(dimensions, Image.Transform.AFFINE, (ratio, 0, x, 0, ratio, y), Image.Resampling.BILINEAR)
        result = ImageChops.screen(result, sampled)
    return result


def prepare_workspace(directory, saved, mode):
    """Build both variants on the Godot workspace texel grid before GPUI starts."""
    ref = json.loads((saved / "godot-label.json").read_text())
    current = json.loads((directory / "godot-label.json").read_text())
    for key in ("text", "memory", "baseline", "scale", "source_phase", "card"):
        assert ref[key] == current[key], (key, ref[key], current[key])
    assert ref["memory"] == "7M" and ref["baseline"] == 16
    alpha = Image.open(saved / "godot-strip-source.png").getchannel("A")
    live = Image.open(directory / "godot-strip-source.png").getchannel("A")
    region = (4, 5, 110, 52)  # Contains the complete label, clear of other rows.
    assert ImageChops.difference(alpha.crop(region), live.crop(region)).getbbox() is None
    background = alpha.getpixel((4, 12))
    reference = Image.new("L", alpha.size)
    reference.paste(alpha.crop(region).point(lambda a: round(255 * max(0, a-background)/(255-background))), region[:2])
    result = reference.copy()
    scale = ref["scale"]
    phase = ref["source_phase"]
    if mode == "combined":
        result = Image.new("L", alpha.size)
        card = json.loads((saved / "gpui-label-card.json").read_text())
        masks = sorted(saved.glob("label-glyph-*.txt"))
        assert len(masks) == 6
        for glyph in masks:
            face, _, baseline, x, y, w, h, size, density = map(float, glyph.read_text().split())
            assert (baseline - card[1], size, density) == (16, 12, 2.8)
            mask = Image.frombytes("L", (int(w), int(h)), glyph.with_suffix(".mask").read_bytes())
            # Sample the saved glyph at each workspace texel center. The bounds
            # already include the original CoreGraphics subpixel variant.
            for j in range(region[1], region[3]):
                v = (card[1] + (j+.5-phase[1])/scale)*density - y - .5
                for i in range(region[0], region[2]):
                    u = (card[0] + (i+.5-phase[0])/scale)*density - x - .5
                    ink = 0.
                    for row in (floor(v), floor(v)+1):
                        for col in (floor(u), floor(u)+1):
                            if 0 <= row < h and 0 <= col < w:
                                ink += mask.getpixel((col,row)) * (1-abs(u-col)) * (1-abs(v-row))
                    old = result.getpixel((i,j))
                    result.putpixel((i,j), round(old + ink*(1-old/255)))
    if mode in ("native-replay", "freetype", "freetype-aligned"):
        result = native_workspace(directory, current, mode, alpha.size)
    result.save(directory / "workspace-label.png")
    (directory / "workspace-label.alpha8").write_bytes(result.tobytes())
    grid_diff = ImageChops.difference(coverage_grid(result, scale, phase), coverage_grid(reference, scale, phase))
    report = {"mode": mode, "size": list(result.size), "phase": phase,
              "workspace_delta_over_8": sum(ImageChops.difference(reference,result).histogram()[9:]),
              "common_grid_delta_over_8": sum(grid_diff.histogram()[9:])}
    if mode == "native-replay":
        godot_replay = Image.open(directory / "godot-native-replay.png").getchannel("A")
        delta = ImageChops.difference(result, godot_replay)
        report.update(replay_delta_over_8=sum(delta.histogram()[9:]), replay_peak=delta.getextrema()[1])
    (directory / "workspace-label.json").write_text(json.dumps(report))
    return report


def displayed_counts(directory):
    displayed = []
    for renderer in ("godot", "gpui"):
        frame = Image.open(directory / f"{renderer}.png").convert("RGBA")
        displayed.append(Image.alpha_composite(Image.new("RGBA", frame.size, "#20242c"), frame).convert("RGB"))
    r, g, b = ImageChops.difference(*displayed).split()
    screen_delta = ImageChops.lighter(r, ImageChops.lighter(g, b))
    counts = {}
    card = json.loads((directory / "godot-label.json").read_text())["card"]
    dx, dy = floor(card[0]) - 643, floor(card[1]) - 55
    for region, box in (("display_label", (647, 58, 686, 76)),
                        ("cpu_icon", (647, 77, 667, 96)), ("memory_icon", (647, 97, 667, 114)),
                        ("cpu_text", (669, 77, 692, 96)), ("memory_text", (669, 97, 692, 114)),
                        ("strip", (642, 66, 698, 119)),
                        ("crop", (642, 66, 802, 166))):
        box = tuple(value + (dx, dy)[index % 2] for index, value in enumerate(box))
        counts[f"{region}_delta_over_8"] = sum(screen_delta.crop(box).histogram()[9:])
    camera = directory / "gpui-camera.json"
    if screen_delta.size == (1280, 800) and camera.is_file() and abs(json.loads(camera.read_text())["zoom"][0] - 0.79) < 0.0001:
        for name, left, right in (("keycap", 1120, 1224), ("zoom_icon", 1224, 1259),
                                  ("rounded_edge", 1259, 1280), ("crop", 1120, 1280)):
            band = screen_delta.crop((left, 700, right, 800))
            counts[f"status_bar_{name}_over_8"] = sum(band.histogram()[9:])
    if (directory / "gpui-first-cell.json").is_file():
        trace = json.loads((directory / "gpui-first-cell.json").read_text())
        if abs(trace["scale"] - 0.79) < 0.0001:
            reference_cell = json.loads((directory / "godot-first-cell.json").read_text())
            assert max(abs(a-b) for a,b in zip(reference_cell["cell"], trace["cell"])) < 0.01
            assert abs(reference_cell["baseline"][1] - trace["baseline"]) < 0.01
            counts["first_line_delta_over_8"] = sum(screen_delta.crop((648,150,779,166)).histogram()[9:])
            # Pixel centers partition the full line crop, including both outer gaps.
            text = "Flat 2D fixture"
            cells = [0] * (len(text) + 2)
            for x in range(648, 779):
                col = floor((x + 0.5 - trace["cell"][0]) / (trace["pitch"][0] * trace["scale"]))
                bucket = min(max(col + 1, 0), len(cells) - 1)
                cells[bucket] += sum(screen_delta.crop((x, 150, x + 1, 166)).histogram()[9:])
            assert sum(cells) == counts["first_line_delta_over_8"]
            counts["first_line_cells_with_outer_gaps"] = cells
            counts["pane_top_rows_over_8"] = [
                sum(screen_delta.crop((642, row, 802, row + 1)).histogram()[9:]) for row in (121, 122)
            ]
            title_delta = screen_delta.crop((648, 124, 730, 149))
            counts["header_title_delta_over_8"] = sum(title_delta.histogram()[9:])
            counts["header_title_peak"] = title_delta.getextrema()[1]
            metrics_path = directory / "title-first-glyph.json"
            if metrics_path.exists():
                left, top, width, height = json.loads(metrics_path.read_text())
                mask = Image.frombytes("L", (width, height), (directory / "title-first-glyph.alpha8").read_bytes())
                reference = Image.open(directory / "godot-title-F.png").getchannel("A")
                aligned = Image.new("L", reference.size)
                aligned.paste(mask, (16 + left, 64 + top))
                counts["native_title_F_peak"] = ImageChops.difference(reference, aligned).getextrema()[1]
            counts["crop_remainder_delta_over_8"] = counts["crop_delta_over_8"] - (
                counts["header_title_delta_over_8"] + counts["first_line_delta_over_8"] + counts["strip_delta_over_8"]
            )
            counts["whole_card_delta_over_8"] = sum(screen_delta.crop((642,54,698,119)).histogram()[9:])
            counts["first_F_delta_over_8"] = sum(screen_delta.crop((652, 150, 660, 166)).histogram()[9:])
            for name, frame in zip(("godot", "gpui"), displayed):
                ink = frame.crop((648,150,661,168)).convert("L").point(lambda v: 255 if v >= 160 else 0)
                luminance = frame.convert("L")
                counts[name + "_F_luminance"] = [
                    [luminance.getpixel((x, y)) for x in range(653, 659)] for y in (163, 164)
                ]
                left, top, right, bottom = ink.getbbox()
                counts[name + "_F_inclusive_bounds"] = [648+left, 150+top, 647+right, 149+bottom]
    counts["display_label_peak"] = screen_delta.crop((647 + dx, 58 + dy, 686 + dx, 76 + dy)).getextrema()[1]
    return counts


def displayed_workspace(directory):
    report = json.loads((directory / "workspace-label.json").read_text())
    report.update(displayed_counts(directory))
    (directory / "workspace-label.json").write_text(json.dumps(report, indent=2))
    return report
