import time

from _touch import TOUCH, Finger, calm, grid, middle, released, still, together

SETUP = TOUCH


def play(t):
    pane = t.state()["pane"]
    columns, rows = size = grid(t)
    places = [1, columns // 2 - 2, columns - 6]
    row = min(9, rows - 2)
    cells = "".join(f"\\033[{row + 1};{place + 1}H\\033[48;2;{colour}m     " for place, colour in zip(places, ("255;0;0", "0;255;0", "0;0;255")))
    t.type(f"printf '{cells}\\033[0m\\033[1;1HPAN_PATTERN_%s' READY", enter=True)
    t.wait(lambda: "PAN_PATTERN_READY" in t.text(pane), "The coloured cells arrive")
    calm(t)
    start = t.state()["view"]
    metrics = t.state()["metadata"][str(pane)]["font_metrics"]
    seen = [0, 0, 0]
    # A real screen rounds each finger to a pixel, which moves their distance of 120 points a little.
    slack = 1 / (120 * t.scale) if hasattr(t, "rotate") else 1e-4
    # Two fingers stay down: five steps past the left edge, then five back.
    # Lifting near Main View would let its magnet pull the view home.
    x, y = middle(t)
    fingers = [Finger(t, (x - 60, y), 1), Finger(t, (x + 60, y), 2)]
    time.sleep(.15)
    for step in range(10):
        way = -1 if step < 5 else 1
        # Main View's magnet takes back a short pan after a pause: leave it in one go.
        for _ in range(12 if step in (0, 9) else 4):
            together(t, *((finger, 5 * way, 8 / 6 * way) for finger in fingers))
            time.sleep(.02)
        still(t)
        state = t.state()
        picture = t.capture(draw=True).convert("RGB")
        scale = picture.width / state["size"][0]
        x, y = t.find(f"terminal-surface-{pane}").bounds[:2]
        left, top, width, height = state["area"]
        shown = 0
        for index, place in enumerate(places):
            px, py = x + (place + 2) * metrics["width"], y + (row + .5) * metrics["height"]
            if not (left + 4 < px < left + width - 4 and top + 4 < py < top + height - 4):
                continue
            colour = picture.getpixel((int(px * scale), int(py * scale)))
            others = max(value for i, value in enumerate(colour) if i != index)
            t.check(colour[index] > 76 and colour[index] > others * 2, f"Step {step}: cell {index} is drawn where the view puts it {colour}")
            seen[index] += 1
            shown += 1
        t.check(shown > 0, f"Step {step}: a test cell is on screen")
        t.check(abs(state["view"]["scale"] - start["scale"]) < slack and grid(t) == size, f"Step {step}: zoom ({state["view"]["scale"]:.6f}) and terminal size {grid(t)} stay the same")
        if step == 4:
            t.shot("panned")
            t.check(abs(state["view"]["x"] - start["x"]) > 60, "The view has moved past the edge")
    for finger in fingers:
        finger.lift()
    t.check(seen[1] == 10 and seen[0] < 10, "The first cell went behind the edge and came back")
    released(t, pane)
