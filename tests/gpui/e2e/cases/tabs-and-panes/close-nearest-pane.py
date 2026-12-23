def play(t):
    far = t.state()["pane"]
    t.set_physics(False)
    t.set_tiling(False)
    near = split(t, far)
    pid = t.pid(near)
    t.gft("tab", "list")  # Reads the shell's environment before any pane moves.
    for world in ("flat-3d", "flat-2d"):
        t.set_world(world)
        for zoom in (.4, 1.4):
            closes(t, far, near, world, zoom)
            t.check(t.pid(near) == pid, "The surviving terminal is not restarted")


def split(t, pane):
    before = t.tab_panes()
    t.action("FitToMainView")
    t.settle()
    t.click(t.find(f"terminal-surface-{pane}").at(.5, .5))
    t.wait(lambda: t.state()["pane"] == pane, "The source pane has focus", quiet=True)
    t.action("NewPaneRight")
    t.wait(lambda: len(t.tab_panes()) == len(before) + 1, "A pane opens", quiet=True)
    t.settle()
    return next(p for p in t.tab_panes() if p not in before)


def closes(t, far, near, world, zoom):
    t.say(f"{world}: three panes, seen at zoom {zoom}")
    closing = split(t, near)
    t.place(far, -1600, 150, 400, 300)
    t.place(near, 650, 150, 400, 300)
    t.place(closing, 1100, 150, 400, 300)
    t.settle()
    centre(t, closing)
    t.move(t.find(f"pane-{closing}"))
    t.pinch(zoom)
    t.settle()
    t.check(t.state()["pane"] == closing, "The pane to close has the keyboard")
    view = t.settle()["view"]
    t.check(abs(view["scale"] - zoom) < .02, f"The view is zoomed to {zoom} ({view['scale']:.3f})")
    before = t.box(near)
    left, top, width, height = t.state()["area"]
    # A pane already in full view stays put and any other is
    # centred (`reveal_delta` in crates/workspace-core/src/navigation.rs).
    whole = left <= before[0] and before[0] + before[2] <= left + width and top <= before[1] and before[1] + before[3] <= top + height
    want = [0, 0] if whole else [left + width / 2 - before[0] - before[2] / 2, top + height / 2 - before[1] - before[3] / 2]
    t.check(whole == (zoom < 1), "The nearest pane is in full view only when zoomed out")
    t.say("Close the focused pane with its close button")
    t.header(closing, "close")
    pointer = t.at
    t.wait(lambda: t.state()["closing"] or closing not in t.tab_panes(), "Close acts", quiet=True)
    if t.state()["closing"]:
        t.keys("enter")
    t.wait(lambda: closing not in t.tab_panes(), "Close removes the requested pane")
    zooms, raised, frames = [], [], 0
    while frames < 40 or t.state()["moving"]:
        now = t.state()
        zooms.append(now["view"]["scale"])
        raised.append(now["raised"])
        frames += 1
    t.settle()
    t.check(t.state()["pane"] == near, "Focus goes to the nearest pane, not the first in layout order")
    drift = max(abs(z - view["scale"]) for z in zooms)
    t.check(drift < .001, f"The zoom stays the same through the whole move (off by {drift:.4f})")
    t.check(not any(raised), "Closing starts no typing effect")
    after = t.box(near)
    moved = [after[i] - before[i] for i in (0, 1)]
    t.check(all(abs(a - b) < 3 for a, b in zip(moved, want)),
            f"The view moves only to reveal that pane ({moved[0]:.0f}, {moved[1]:.0f}; expected {want[0]:.0f}, {want[1]:.0f})")
    t.check(t.at == pointer, "The pointer stays where it was")
    t.shot(f"{world}-{zoom}")


def centre(t, pane):
    """Right-drag the view until a pane is in the middle."""
    x, y, w, h = t.box(pane)
    left, top, width, height = t.state()["area"]
    dx, dy = left + width / 2 - x - w / 2, top + height / 2 - y - h / 2
    t.drag((640, 700), (640 + dx, 700 + dy), button="right")
    t.settle()
