"""Configure a Metal source substitution using the frozen flat viewport geometry."""
import json
import struct


def configure(env, reference, capture, use_saved):
    draw = json.loads((reference / "draw.json").read_text())
    world_w, world_h, root_w, root_h, *_ = json.loads((capture / "viewport-geometry.json").read_text())
    assert [world_w, world_h] == draw["world_size"]
    x, y = 0, 0
    for stage in ("pane", "sheet", "root_container"):
        a, b, c, d, tx, ty = draw[stage]
        x, y = a * x + c * y + tx, b * x + d * y + ty
    trace = json.loads((reference / "root-replay.json").read_text())
    wx, wy = trace["world_taps"][0]["world_texel"]
    bg = (reference / "world-background.rgba16f").read_bytes()
    background = struct.unpack_from("<4e", bg, (wy * world_w + wx) * 8)
    if use_saved:
        env["GRAFFITTY_TEST_SAVED_INK"] = str((reference / "terminal.rgba16f").resolve())
    settings = [draw["terminal_size"], [*background, x, y, int(use_saved), 1]]
    env["GRAFFITTY_TEST_SAVED_INK_PARAMS"] = json.dumps(settings)
    (capture / "input-settings.json").write_text(json.dumps(settings) + "\n")


def compare(reference, capture):
    from math import ceil, floor
    from PIL import Image, ImageChops
    from same_frame import stroke

    trace = json.loads((reference / "root-replay.json").read_text())
    origin = [p - c for p, c in zip(trace["root_pixel"], trace["cell_pixel"])]
    left, top = origin[0] - 4, origin[1]
    size, own_size, u = json.loads((capture / "metal-geometry.json").read_text())
    draw = json.loads((reference / "draw.json").read_text())
    world_width = draw["world_size"][0]
    world = (capture / "world-metal.rgba16f").read_bytes()
    replay = (reference / "world-replay.rgba16f").read_bytes()
    def rgba(raw, width, x, y):
        return struct.unpack_from("<4e", raw, (y * width + x) * 8)

    def encoded(light):
        return round(255 * (12.92 * light if light <= .0031308 else 1.055 * light ** (1 / 2.4) - .055))

    # Include exactly the bilinear world support of the 16 x 22 root crop.
    xs = range(floor((left + .5) * u[0] - .5), ceil((left + 15.5) * u[0] - .5) + 1)
    ys = range(floor((top + .5) * u[1] - .5), ceil((top + 21.5) * u[1] - .5) + 1)
    bg = (reference / "world-background.rgba16f").read_bytes()
    assert len({rgba(bg, world_width, x, y) for y in ys for x in xs}) == 1, "Backing varies across the glyph"
    differences = []
    for y in ys:
        for x in xs:
            a, b = [rgba(buf, world_width, x, y) for buf in (world, replay)]
            differences.append((max(abs(encoded(i) - encoded(j)) for i, j in zip(a[:3], b[:3])), x, y,
                                max(abs(i - j) for i, j in zip(a, b))))
    worst = max(differences)

    output = Image.frombytes("RGBA", tuple(size), (capture / "root-metal.bgra8").read_bytes(), "raw", "BGRA")
    root = Image.open(reference / "root-replay.png").convert("RGB").crop((left, top, left+16, top+22))
    x0 = round((left + u[4] - u[6]) * u[2])
    y0 = round((top + u[5] - u[7]) * u[2])
    result = output.crop((x0, y0, x0 + round(16*u[2]), y0 + round(22*u[2]))).convert("RGB").resize((16,22), Image.Resampling.BOX)
    diff = ImageChops.difference(stroke(result), stroke(root))
    taps = []
    own = (capture / "own-ink.bgra8").read_bytes()
    saved = (reference / "terminal.rgba16f").read_bytes()
    for tap in trace["world_taps"]:
        wx, wy = tap["world_texel"]
        tx, ty = tap["terminal_edge"]
        sx, sy = [(p + .5) / density * u[2] + offset * u[2] for p, density, offset in zip((wx, wy), u[:2], u[4:6])]
        samples = []
        for j in (0, 1):
            for i in (0, 1):
                ix, iy = floor(tx - .5) + i, floor(ty - .5) + j
                gx, gy = floor(sx - .5) + i, floor(sy - .5) + j
                own_offset = (gy * own_size[0] + gx) * 4
                bgra = own[own_offset:own_offset + 4]
                samples.append(dict(saved_xy=[ix, iy], own_xy=[gx, gy], saved_linear_rgba=rgba(saved, draw["terminal_size"][0], ix, iy),
                                    own_bgra8=list(bgra), own_alpha=bgra[3]/255))
        taps.append(dict(**tap, metal=rgba(world, world_width, wx, wy), godot=rgba(replay, world_width, wx, wy), samples=samples))
    report = dict(world_pixels=len(differences), world_over_8=sum(v[0] > 8 for v in differences),
                  world_exact_rgba=sum(v[3] == 0 for v in differences), max_world_encoded_rgb_delta=worst[0],
                  worst_world_xy=worst[1:3], world_max_linear_delta=max(v[3] for v in differences),
                  root_over_8=sum(diff.histogram()[9:]), root_max_rgb_delta=max(hi for _, hi in ImageChops.difference(result, root).getextrema()),
                  metal_rgb=result.getpixel((10,12)), godot_rgb=root.getpixel((10,12)), taps=taps)
    (capture / "input-trace.json").write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps({k:v for k,v in report.items() if k != "taps"}))


def compare_glyph_mask(reference, capture):
    """Compare pre-composite alpha over the complete 10 x 22 logical fixture cell."""
    from math import floor

    ref = json.loads((reference / "godot-trace.json").read_text())
    run = json.loads((capture / "same-frame.json").read_text())
    gx, gy = map(round, ref["geometry"]["target"]["origin"])
    px, py = map(round, run["cell_origins"]["drawable"])
    scale = run["backing_scale"]
    assert ref["geometry"]["target"]["scale"] == [scale, scale]
    _, own_size, _ = json.loads((capture / "metal-geometry.json").read_text())
    own = (capture / "own-ink.bgra8").read_bytes()
    godot = (reference / "terminal.rgba16f").read_bytes()
    bx, by, mag, ax, ay, mw, mh = map(float, (capture / "glyph-mask-layout.txt").read_text().split())
    raw = (capture / "glyph-mask.alpha8").read_bytes()
    assert len(raw) == int(mw * mh)

    deltas = []
    pair = []
    for y in range(round(22 * scale)):
        for x in range(round(10 * scale)):
            saved_alpha = struct.unpack_from("<e", godot, ((gy+y)*ref["width"]+gx+x)*8+6)[0]
            actual = own[((py+y)*own_size[0]+px+x)*4+3]
            deltas.append(abs(actual - round(saved_alpha * 255)))
            if (gx+x, gy+y) in ((336,350), (337,350)):
                u, v = (px+x+.5-bx)/mag, (py+y+.5-by)/mag
                raw_alpha = raw[floor(v)*int(mw)+floor(u)]
                assert actual == raw_alpha
                pair.append(dict(texel=[gx+x, gy+y], mask_xy=[u,v], atlas_xy=[ax+u,ay+v],
                                 mask_alpha=raw_alpha, drawn_alpha=actual, godot_alpha=round(saved_alpha*255)))
    report = dict(pixels=len(deltas), over_8=sum(v > 8 for v in deltas),
                  max_delta=max(deltas), absolute_error=sum(deltas), pair=pair)
    (capture / "glyph-mask-trace.json").write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps(report))
