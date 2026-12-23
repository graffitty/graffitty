from PIL import Image

SETUP = {"client": '[effects.camera]\nzoom_mode = "typing"\nzoom = 1.15\n[effects.terminal.typing_particles]\npreset = "none"\n'}


def sharpness(picture, box, scale):
    """How suddenly text turns into background: 0 is a smooth ramp."""
    x, y, w, h = (round(v * scale) for v in box)
    x, y = max(x, 0), max(y, 0)
    patch = picture.convert("L").crop((x, y, min(x + w, picture.width), min(y + h, picture.height)))
    w, h = patch.size
    luma = [v / 255 for v in patch.getdata()]
    steep = []
    for row in range(1, h - 1):
        for column in range(1, w - 1):
            i = row * w + column
            slope = ((luma[i + 1] - luma[i - 1]) ** 2 + (luma[i + w] - luma[i - w]) ** 2) ** .5 / 2
            if slope > .02:
                steep.append(slope)
    if len(steep) < 20:
        return 0.
    luma.sort()
    # Relative to its contrast: dim text is not blurred text.
    contrast = luma[int(len(luma) * .99)] - luma[len(luma) // 2]
    return sorted(steep)[int(len(steep) * .9)] / max(contrast, .01)


def inspect(t, world):
    pane = t.state()["pane"]
    settle = lambda: t.settle(60)

    def cells(row, column, columns):
        """A row of the terminal in the window, and the pixels per point."""
        box, grid = t.find(f"terminal-surface-{pane}").bounds, t.state()["panes"][str(pane)]
        w, h = box[2] / grid["columns"], box[3] / grid["rows"]
        return box[0] + column * w, box[1] + row * h, columns * w, h

    def measure(name, box):
        picture = t.shot(f"{world}-{name}") or Image.open(t.folder / f"{world}-{name}.png")
        return sharpness(picture, box, picture.width / t.state()["size"][0]), picture

    t.say(f"{world}: print a line and wait for the view to rest")
    t.action("FitToMainView")
    t.type("clear; echo The quick brown fox jumps over 0123456789", enter=True)
    t.wait(lambda: t.text(pane).strip().startswith("The quick"), "The line is printed", quiet=True)
    settle()
    line = cells(0, 0, 42)
    rest, picture = measure("rest", line)
    small = picture.resize((picture.width // 5, picture.height // 5), Image.BILINEAR).resize(picture.size, Image.BILINEAR)
    blurred = sharpness(small, line, picture.width / t.state()["size"][0])
    t.check(rest > .1, f"The text has crisp edges ({rest:.2f})")
    t.check(blurred < rest * .75, f"The measure tells an enlarged small picture apart ({blurred:.2f})")
    for zoom in (3, 5):
        t.say(f"{world}: pinch to {zoom}x over the line")
        x, y, w, h = cells(0, 0, 42)
        # Near the line's start, so that it stays in view.
        t.move((max(x, 48) + 60, y + h / 2))
        t.pinch(zoom / t.state()["zoom"])
        settle()
        t.check(abs(t.state()["zoom"] - zoom) < .05, f"The view is at {t.state()['zoom']:.2f}x")
        now, _ = measure(f"{zoom}x", cells(0, 0, 42))
        t.check(now >= rest * .75, f"Its edges are as crisp ({now / rest:.2f} of rest)")
    t.say(f"{world}: type, so the typing zoom engages")
    t.action("FitToMainView")
    settle()
    near = lambda: cells(0, 0, 10)
    rest, _ = measure("cursor-rest", near())
    scales = [t.state()["view"]["scale"]]
    t.type("abc")

    def zoomed_in():  # The most it zooms, before it eases back. Bistro's camera also tilts, so its scale is smaller.
        scales.append(t.state()["view"]["scale"])
        return scales[-1] > scales[0] * 1.05 and scales[-1] - scales[-2] < .002
    t.wait(zoomed_in, "The view zooms in while typing")
    # The 3D camera sways while it holds the zoom, so letters keep crossing
    # pixel edges and one picture is luck. Compare the middle of many.
    held = [measure("typing", near())[0]]
    while len(held) < 15 and t.state()["view"]["scale"] > scales[0] * 1.05:
        picture = t.capture()
        held.append(sharpness(picture, near(), picture.width / t.state()["size"][0]))
    now = sorted(held)[len(held) // 2]
    t.need(len(held) >= 8, f"The zoom holds long enough to measure ({len(held)} pictures)")
    t.check(now >= rest * .8, f"The text by the cursor is as crisp ({now / rest:.2f} of rest)")
    for _ in range(3):
        t.keys("backspace")
    settle()


def play(t):
    inspect(t, "flat")
    t.open_bistro()
    inspect(t, "bistro")
