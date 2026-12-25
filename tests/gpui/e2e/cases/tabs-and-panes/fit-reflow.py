"""Fit to Main View after the window changed: the panes reflow into a new main
area. A coloured block in a pane shows whether the picture is stretched."""
import sys
import time
from pathlib import Path

sys.path.append(str(Path(__file__).parents[1] / "flat-world"))
from _camera import STILL
from _pictures import MAGENTA, Spot, block

SETUP = {"client": STILL}
MOMENTS = [i * .03 for i in range(14)]


def play(t):
    pane = t.state()["pane"]
    pid = t.pid(pane)
    t.type(block(6, 4, 8, 24, MAGENTA), enter=True)
    t.settle()
    size = t.state()["size"]
    for name, width in (("narrow", size[0] - 340), ("wide", size[0])):
        t.say(f"Zoomed out, a {name} window leaves the panes alone")
        x, y, w, h = t.state()["area"]
        t.move(x + w / 2, y + h / 2)
        t.pinch(.55)
        t.settle()
        t.ask("resize", width=width, height=size[1])
        t.wait(lambda: t.state()["size"][0] == width, "The window has its new size", quiet=True)
        before = t.settle()
        still = Spot(t, t.capture(draw=True).convert("RGB"), MAGENTA, whole(t))
        t.say("Fit to Main View gives them the new area")
        pictures, states = [], []
        with t.slow_motion() as slow:
            t.action("FitToMainView")
            begun = time.monotonic()
            for moment in MOMENTS:
                time.sleep(max(0, begun + moment * slow - time.monotonic()))
                pictures.append(t.capture(draw=True).convert("RGB"))
                states.append(t.state())
        after = t.settle(20)
        t.need(abs(after["area"][2] - before["area"][2]) > 60, f"The main area changes ({before['area']} -> {after['area']})")
        spots = [Spot(t, p, MAGENTA, whole(t)) for p in pictures]
        t.need(all(s.box for s in spots), "The block shows in every picture")
        landed = Spot(t, t.capture(draw=True).convert("RGB"), MAGENTA, whole(t))
        for i in (0, 4, 7):
            pictures[i].save(t.folder / f"{name}-{i}.png")
            t.shots.append(f"{name}-{i}.png")
        t.check(sum(s["view"] != after["view"] for s in states) > 3, "The view glides")
        shape = max(abs(s.width / s.height / (landed.width / landed.height) - 1) for s in spots)
        t.check(shape < .03, f"The text is never squashed or stretched ({shape:.1%} at most)")
        first = spots[0]
        jump = max(abs(first.x - still.x), abs(first.y - still.y))
        t.check(jump < 3, f"The fit starts where the text was ({jump:.1f} points off)")
        steps = [abs(b.width - a.width) for a, b in zip(spots, spots[1:])]
        t.check(max(steps) < .45 * abs(landed.width - still.width), "It grows without a jump")
    t.check(t.pid(pane) == pid, "The shell is the same process")


def whole(t):
    w, h = t.state()["size"]
    return 0, t.bar(), w, h - t.bar()
