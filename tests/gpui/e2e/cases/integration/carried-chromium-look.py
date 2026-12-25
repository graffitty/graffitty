"""Carry a Chromium pane out of its window. The page and its toolbar look as they
do at home, over another window and in the preview outside every window. The
page's stream does not pause, which would turn it gray.

GPUI only: it has no shared scenario."""
import sys
import time
from pathlib import Path

from _windows import Desk

sys.path.append(str(Path(__file__).parents[1] / "chromium"))
from _page import Browser, serve

SETUP = {"client": '[effects]\nprofile = "off"\n[terminal]\ncursor_blink = "off"\n'}
PAGE = "<!doctype html><title>Carried</title><body style='background:#c81e78'>"
PINK = 200, 30, 120


def pink(t, window):
    """How much of the page a window draws in its own colour, in square points."""
    t.window = window
    picture = t.capture(draw=True).convert("RGB")
    scale = picture.width / next(w["bounds"][2] for w in t.windows() if w["id"] == window)
    small = picture.resize((picture.width // 3, picture.height // 3), 0)
    return sum(all(abs(a - b) < 16 for a, b in zip(p, PINK)) for p in small.getdata()) * 9 / scale ** 2


def play(t):
    desk = Desk(t)
    first, kept = t.windows()[0]["id"], t.state()["pane"]
    browser = Browser.open(t, kept, serve(t, page=PAGE) + "/page.html")
    second = desk.new()
    for window, width, height in ((second, 1250, 800), (first, 900, 520)):
        desk.use(window)
        t.ask("resize", width=width, height=height)
        t.wait(lambda: t.state()["size"] == [width, height], "The window has its size", quiet=True)
        t.settle()
    t.wait(lambda: pink(t, first) > 5000, "The page is drawn at home")
    home = pink(t, first)

    t.window = first
    t.move(t.find(f"pane-header-{browser.pane}").at(.3))
    t.press()
    desk.point = x, y = desk.on_screen(first, t.at)
    desk.to(x + 40, y + 30, .3, follows=False)

    t.say("Outside every window")
    ox, oy, ow, oh = desk.windows()[second]
    desk.to(ox + ow + 80, oy + oh + 60, .8, follows=False)
    preview = t.wait(lambda: next((w["id"] for w in t.windows() if not w["desktop"]), None), "A preview follows the pointer", 5)
    time.sleep(1.2)  # A page off screen pauses after half a second.
    shown = pink(t, preview)
    desk.shot("preview")
    t.check(shown > home * .3, f"It keeps the page's colour ({shown:.0f} of {home:.0f} square points)")
    t.check(pink(t, first) == 0, "Its own window draws the page no more")

    t.say("Over the other window")
    t.window = first
    desk.to(ox + 200, oy + oh - 260, .8, follows=False)
    time.sleep(1.2)
    t.window = second
    desk.shot("over")
    # The blue of the drop place tints it, which keeps more red than the gray of a pause.
    picture = t.capture(draw=True).convert("RGB")
    vivid = sum(p[0] - p[1] > 100 for p in picture.resize((picture.width // 3, picture.height // 3), 0).getdata())
    t.check(vivid > 3000, f"The page is vivid there ({vivid} points)")

    t.say("Escape brings it back")
    t.window = first
    t.keys("escape")
    t.release()
    t.soon(lambda: pink(t, first) > home * .9, "The page is drawn at home again")
