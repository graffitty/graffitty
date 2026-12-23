"""Cells stay in place while a pinch crops the pane; text is sharp again afterwards.

Not covered: texture allocations, which the test connection does not report."""
from _pinch import SETUP, Pinch, centre, magenta, world  # noqa: F401  SETUP is for the runner


def sharpness(t, box):
    """The steepest step between neighbouring pixels of some text."""
    picture = t.capture().convert("L")
    scale = picture.width / t.state()["size"][0]
    text = picture.crop([int(n * scale) for n in box])
    data, width = text.tobytes(), text.width
    steps = sorted((abs(a - b) for i, (a, b) in enumerate(zip(data, data[1:])) if (i + 1) % width), reverse=True)
    return sum(steps[:200]) / 200


def play(t):
    pane = t.state()["pane"]
    for path, name in (("flat-3d", "WorldFlat3D"), ("flat-2d", "WorldFlat2D")):
        world(t, path, name)
        t.type("clear; i=0; while [ $i -lt 24 ]; do echo \"$i ABCDEFGHIJ 0123456789 ABCDEFGHIJ 0123456789\"; i=$((i+1)); done; "
               "printf '\\033[10;61H\\033[48;2;255;0;255m     \\033[0m\\033[27;1H'", enter=True)
        t.wait(lambda: magenta(t), "The coloured cells are painted")
        t.settle()
        t.move(900, 560)
        t.pinch(.8)
        t.settle()
        size = t.state()["panes"][str(pane)]
        surface = t.find(f"terminal-surface-{pane}")
        fingers = Pinch(t, centre(magenta(t)))
        t.say(f"{path}: pinch and pan until the pane is partly off screen")
        for _ in range(31):
            fingers.step(1.025, -5, -2)
        box = t.find(f"terminal-surface-{pane}").bounds
        t.check(box[0] < 0 or box[0] + box[2] > t.state()["size"][0], f"The pane is cropped (was {surface.bounds[2]:.0f} points wide, now {box[2]:.0f})")
        t.check(fingers.samples >= 30, f"The cells are visible in every frame ({fingers.samples} of 31)")
        fingers.steady(path)
        now = t.state()["panes"][str(pane)]
        t.check((now["columns"], now["rows"]) == (size["columns"], size["rows"]), "Zooming leaves the terminal's size alone")
        t.say("Lift both fingers: the text regains full resolution")
        left, top, right, bottom = magenta(t)
        text = [left - 400, top - 60, left - 20, bottom + 60]
        moving = sharpness(t, text)
        t.settle()
        fingers.watch()
        fingers.steady(f"{path}, at rest")
        rest = sharpness(t, text)
        t.check(rest > 60 and rest >= moving * .98, f"Text at rest is sharp ({rest:.0f}, {moving:.0f} during the pinch)")
        t.shot(f"{path}-rest")
        t.action("FitToMainView")
        t.settle()
