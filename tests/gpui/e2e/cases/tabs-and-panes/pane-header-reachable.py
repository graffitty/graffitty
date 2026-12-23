import time

from _merge import content, same

SETUP = {"client": '[effects]\nprofile = "off"\n[tiling]\nenabled = false\n'}


def play(t):
    t.labelled_tabs("ALPHA")
    pane = t.state()["pane"]
    t.set_tiling(False)
    t.settle()
    # The panels take dropped panes; without them every edge is the view's own.
    t.keys("cmd+b")
    t.wait(lambda: t.state()["area"][0] < 20, "The side panels hide", quiet=True)
    t.settle()
    home = [t.state()["view"][k] for k in ("x", "y", "scale")]
    size = t.state()["size"]
    left, top, width, height = t.state()["area"]
    middle = left + width / 2, top + height / 2
    start = [round(middle[0] - 240), round(middle[1] - 150), 480, 300]
    t.place(pane, *start)
    t.settle()

    def handle():
        """The part of the title bar that can be dragged and is in view."""
        x, y, w, h = t.find(f"pane-header-{pane}").bounds
        wide = w - 180 if w > 260 else w  # The buttons are at the right.
        right, low = min(x + wide, size[0]), min(y + h, size[1])
        x, y = max(x, 0), max(y, top - 1)
        return x, y, right - x, low - y

    def grab():
        x, y, w, h = handle()
        t.need(w >= 20 and h > 0, "Some of the title bar can be grabbed")
        t.move((x + w / 2, y + h / 2))
        t.press()

    view = lambda: (lambda v: [v["x"], v["y"], v["scale"]])(t.state()["view"])

    t.say("Drag the title bar up to just below the tab bar")
    grab()
    t.move((t.at[0], top + 4), seconds=1)
    t.release()
    t.settle()
    t.check(abs(t.box(pane)[1] - top) < 1, f"The pane stops at the tab bar, its title bar whole ({t.box(pane)[1]:.1f}, {top:g})")

    t.say("Drag it onto the tab bar, then back down without releasing")
    grab()
    new = t.find("new").at(1)
    t.move((new[0] + 90, new[1]), seconds=.9)
    t.move(content(t, .4, .35), seconds=.9)
    t.release()
    t.settle()
    t.check(len(t.order()) == 1, "Coming back from the bar adds no tab")

    for edge, to in (("left", (4, size[1] / 2)), ("right", (size[0] - 4, size[1] / 2)), ("bottom", (size[0] / 2, size[1] - 4))):
        t.say(f"Drag the pane to the {edge} edge and let go")
        grab()
        t.move(to, seconds=1)
        t.release()
        t.settle()
        x, y, w, h = handle()
        t.check(w >= 20 and h > 0, f"At the {edge} edge {w:.0f} px of the title bar stay in view")
        t.shot(f"edge-{edge}")
        t.say("Grab what shows of it and bring the pane back")
        grab()
        t.move(content(t, .35, .3), seconds=1)
        t.release()
        t.settle()
        x, y, w, h = t.box(pane)
        t.check(abs(x + w / 2 - middle[0]) < width * .4 and abs(y + h / 2 - middle[1]) < height * .4, "The pane follows the title bar back")

    def reset(factor=1.):
        if t.state()["framing"] != "Main" or view()[2] != 1 or not same(view(), home, .1):
            t.action("FitToMainView")
        t.wait(lambda: same(view(), home, .1), "Main View shows", quiet=True)
        t.place(pane, *start)
        t.settle()
        if factor != 1:
            t.move(middle)
            t.pinch(factor)
            t.wait(lambda: abs(view()[2] - factor) < .05, "The view is zoomed", quiet=True)
            t.settle()

    t.say("A pane larger than the view does not scroll it while the pointer is inside")
    t.place(pane, round(middle[0] - 200), round(middle[1] - 150), round(width), round(height))
    t.settle()
    still = view()
    x, y, w, h = t.box(pane)
    t.move((x + 80, y + 15))
    t.press()
    t.move(middle, seconds=.3)
    hold(t, .8)
    x, y, w, h = t.box(pane)
    t.check(x + w > left + width, "The dragged pane reaches past the right edge")
    t.check(view() == still, "The view does not move")
    t.keys("escape")
    t.release()
    t.settle()

    bottom = lambda: size[1] - 4
    edges = (("right", (size[0] - 4, middle[1]), 0, -1, 1.), ("left", (4, middle[1]), 0, 1, 1.),
             ("bottom", (middle[0], bottom()), 1, -1, 1.5), ("top", (middle[0], top + 4), 1, 1, .7))
    for edge, to, axis, sign, factor in edges:
        t.say(f"Hold the dragged pane at the {edge} edge" + (f", zoomed to {factor}" if factor != 1 else ""))
        reset(factor)
        before = view()
        grab()
        t.move(to, seconds=.6)
        arrived = time.monotonic()
        moves = [(arrived, view())]
        # A quarter-second dwell, then an ease of 0.8 s up to full speed.
        while time.monotonic() - arrived < 2.2:
            moves.append((time.monotonic(), view()))
        travel = [(when - arrived, (v[axis] - before[axis]) * sign) for when, v in moves]
        at = lambda second: max((gone for when, gone in travel if when <= second), default=0)
        t.check(at(.12) < 1, f"A brief visit does not scroll ({at(.12):.1f} px)")
        t.check(0 < at(.7) and at(1.2) - at(.7) > at(.7) * 1.5, f"Scrolling starts gently and speeds up ({at(.7):.0f}, {at(1.2):.0f}, {at(2.1):.0f} px)")
        t.check(at(2.2) > 200, "It goes on while the pointer is still")
        t.soon(lambda: (view()[axis] - before[axis]) * sign > 1400, "It goes on far past the panes", 8)
        t.check(abs(view()[2] - before[2]) < 1e-4, "The zoom stays the same")
        x, y, w, h = handle()
        t.check(w >= 20 and h > 20, "The title bar is still in view")
        t.shot(f"scroll-{edge}")
        t.release()
        stopped = t.settle()["view"]
        hold(t, .4)
        t.check(t.state()["view"] == stopped, "Letting go stops the scrolling")
    t.check(len(t.order()) == 1, "Scrolling at the edges adds no tab")

    t.say("Leave the edge, visit the tab bar, press Escape: each stops the scrolling")
    reset()
    original, right = t.rect(pane), (size[0] - 4, middle[1])
    scrolls = lambda message: (lambda x: t.soon(lambda: view()[0] < x - 5, message, 4))(view()[0])

    def rests(message):
        # One frame may still be on its way when the pointer leaves.
        hold(t, .1)
        x = view()[0]
        hold(t, .5)
        t.check(abs(view()[0] - x) < .1, message)

    grab()
    t.move(right, seconds=.6)
    scrolls("The view scrolls at the right edge")
    t.move(middle, seconds=.2)
    rests("Moving inside stops it, with the button still down")
    t.move((new[0] + 90, new[1]), seconds=.2)
    rests("Over the tab bar it does not scroll")
    x = view()[0]
    t.move(right, seconds=.2)
    t.check(abs(view()[0] - x) < 1, "Back at the edge, it waits again")
    scrolls("Then it scrolls again")
    t.keys("escape")
    rests("Escape stops it")
    t.release()
    t.settle()
    t.check(same(t.rect(pane), original), "Escape puts the pane back")

    t.say("Drag a tiled pane past Main View")
    reset()
    t.set_tiling(True)
    t.settle()
    grab()
    t.move(right, seconds=.6)
    t.soon(lambda: t.rect(pane)[0] > left + width, "The view carries it outside Main View", 12)
    t.check(abs(view()[2] - 1) < 1e-4, "The zoom stays the same")
    t.shot("tiled-outside")
    t.release()
    t.settle()
    t.check(t.tab_layout()["windows"][0]["stashed"], "Letting go leaves it outside the tiles")
    t.same_shells()


def hold(t, seconds):
    """Keep the pointer still, as a person holding the button does."""
    until = time.monotonic() + seconds
    while time.monotonic() < until:
        t.state()
