import time

from _touch import TOUCH, Finger, beside, main_view, middle, no_physics, released, split, tiling, together

SETUP = TOUCH
INCOMING, TILE = (0x80, 0xbd, 0xff), (0xa5, 0xd9, 0xc5)


def play(t):
    first = t.state()["pane"]
    layout = lambda: t.tab_layout()
    no_physics(t)
    outer = beside(t)
    second = split(t, first, outer)
    third = split(t, second, "split_down" if outer == "split_right" else "split_right")
    panes = [first, second, third]
    if not layout()["enabled"]:
        tiling(t, True)
    state = t.settle(30)
    rects = {pane: state["rects"][f"t{pane}"] for pane in panes}
    left, top, width, height = state["area"]
    t.check(sorted(t.tab_panes()) == panes, "The nested split holds all three tiles")
    t.check(all(x >= left - 2 and y >= top - 2 and x + w <= left + width + 2 and y + h <= top + height + 2 for x, y, w, h in rects.values()),
            "Every tile stays in the main area")
    apart = lambda a, b: a[0] + a[2] <= b[0] or b[0] + b[2] <= a[0] or a[1] + a[3] <= b[1] or b[1] + b[3] <= a[1]
    t.check(all(apart(rects[a], rects[b]) for a in panes for b in panes if a < b), "Tiles never overlap")
    side, words = (3, "left tile keeps its full height") if outer == "split_right" else (2, "top tile keeps its full width")
    t.check(rects[first][side] > rects[second][side] * 1.8, f"The {words} beside the nested split")

    t.say("Pinch out and in without lifting: every step is drawn")
    t.action("Overview")
    t.settle()
    x, y = middle(t)
    fingers = [Finger(t, (x - 100, y), 1), Finger(t, (x + 100, y), 2)]
    time.sleep(.15)
    start = t.state()["view"]["scale"]
    scales, times = [], []
    for step in range(90):
        spread = 1 if step < 45 else -1
        before, began = t.state(), time.monotonic()
        together(t, *((finger, side * spread, 0) for finger, side in zip(fingers, (-1, 1))))
        # The first 16 points of a pinch only tell it from a tap: 8 steps.
        if step >= 8:
            t.wait(lambda: t.state()["view"]["scale"] != before["view"]["scale"] and t.state()["frames"] > before["frames"],
                   f"Step {step} is drawn", 2, quiet=True)
        times.append(time.monotonic() - began)
        scales.append(t.state()["view"]["scale"])
    for finger in fingers:
        finger.lift()
    times.sort()
    t.say(f"Input to drawn frame: median {times[45] * 1000:.0f} ms, 95% {times[85] * 1000:.0f} ms")
    t.check(max(scales) > start * 1.2 and abs(scales[-1] / start - 1) < .02, f"The zoom follows the fingers out and back ({start:.3f}, {max(scales):.3f}, {scales[-1]:.3f})")
    # The first 16 points of a pinch only tell it from a tap: 8 steps.
    t.check(all(p < q for p, q in zip(scales[8:44], scales[9:45])) and all(p > q for p, q in zip(scales[45:], scales[46:])),
            "Every step moves the view, the same way as the fingers")

    t.say("Drag a tile by its title over another tile")
    t.action("Overview")
    before = t.settle(30)
    x, y, w, h = before["rects"][f"t{first}"]
    # Across the outer split: along it, the three tiles would share the space evenly.
    drop = t.on_sheet(*((x + w / 2, y + h - 60) if outer == "split_right" else (x + w - 40, y + h / 2)))
    finger = Finger(t, t.find(f"pane-header-{second}").at(.2)).to(drop, .6)
    if outer == "split_right":
        target, kept = [x, y + (h + 8) / 2, w, (h - 8) / 2], [x, y, w, (h - 8) / 2]
    else:
        target, kept = [x + (w + 8) / 2, y, (w - 8) / 2, h], [x, y, (w - 8) / 2, h]
    t.soon(lambda: t.outlined(t.capture(), target, INCOMING) > .6, "A blue outline shows where the tile will go")
    t.shot("preview")
    picture = t.capture()
    t.check(t.outlined(picture, kept, TILE) > .6, "A green outline shows the tile that makes room")
    t.check(layout()["tiles"] == before["layout"]["layout"]["tabs"][str(before["tab"])]["tiles"], "Nothing moves before the release")
    finger.lift()
    t.wait(lambda: t.state()["rects"][f"t{second}"] != before["rects"][f"t{second}"], "The release places the tile")
    after = t.settle(30)
    t.check(all(abs(a - b) < 3 for a, b in zip(after["rects"][f"t{second}"], target)), "It lands where the outline was")
    # From afar the Main View has a blue frame of its own.
    main_view(t)
    t.settle(30)
    t.shot("dropped")
    now = t.capture()
    t.check(all(t.outlined(now, rect, colour) < .1 for rect in (target, kept) for colour in (INCOMING, TILE)), "The outlines are gone")

    t.say("Turn tiling off and on")
    t.keys("ctrl+a")
    t.type(":tiling")
    t.wait(lambda: t.state()["command"]["text"] == "tiling", "The command line takes the name", quiet=True)
    t.settle()
    menu = [row["title"] for row in t.state()["command"]["rows"] if row["tier"] == 1]
    t.check("Tiling" not in menu, f"Tiling has no menu switch ({menu})")
    t.keys("escape")
    pids = {pane: t.pid(pane) for pane in panes}
    tiling(t, False)
    t.check(not layout()["enabled"], "The toggle switches to floating panes")
    tiling(t, True)
    t.check(layout()["enabled"] and {pane: t.pid(pane) for pane in panes} == pids, "Tiling again keeps every shell")
    released(t, first)
