"""Panels by finger: float, fold, resize, dock, stack and hide them.

A floating panel stays inside the window at the bottom and sides
only as far as its title needs; the sizes here are GPUI's own.
Not covered: a 1.5x interface scale, selecting and copying a readout, a lost connection's
effect on the panels, and changing the status line's height, which is fixed here."""
import time

from _dock import carry, drawn, panel, place, side_of, title, widen
from _touch import Finger, no_physics, released


def play(t):
    pane = t.state()["pane"]
    no_physics(t)
    width, height = t.state()["size"]
    top = t.state()["area"][1]
    agents = panel(t, "agents")
    at = lambda name="agents": place(t, name)
    near = lambda a, b, slack=1.5: all(abs(p - q) <= slack for p, q in zip(a, b))

    t.say("Agents starts docked on the left, as a narrow rail")
    t.check(side_of(t, "agents") == side_of(t, "sessions") == "left" and at()[3] <= 44, "Both lists are docked left, 40 points wide")
    t.check(not t.has(f"dock-title-{agents}") and not t.has(f"close-docked-{agents}"), "A rail has no title or buttons")
    widen(t, 150)
    t.check(at()[3] > 150 and t.has(f"dock-title-{agents}"), "Dragging its inner edge opens it")

    t.say("Drag Agents out by its title")
    target = width * .55, top + 60
    finger = Finger(t, title(t, "agents")).to(target, .6)
    t.soon(lambda: at()[0] == "floating", "It floats before the finger lifts")
    # Android smooths a moving finger: one that stops dead stays a little behind.
    arrive = lambda: finger.by(2, 2, .4).by(-2, -2, .4)
    arrive()
    time.sleep(1)  # A busy phone takes the last movement late.
    grabbed = at()
    finger.by(-20, 30)
    arrive()
    t.soon(lambda: near(at()[1:3], (grabbed[1] - 20, grabbed[2] + 30)), "It follows the finger one to one")
    t.shot("undocking")
    finger.lift()
    t.settle(30)
    t.check(at()[0] == "floating" and side_of(t, "sessions") == "left", "Letting go leaves it floating, and Sessions docked")
    widen(t, -300, at=.04)  # Room: a panel dropped on the dock would dock again.

    def drag(start, dx, dy):
        Finger(t, start).by(dx, dy).lift()
        t.settle(30)
        return at()

    t.say("Tap the floating title to fold it")
    open_ = at()
    t.tap(title(t, "agents", .3))
    t.wait(lambda: at()[4] < 40, "Only the title row stays")
    t.check(near(at()[1:4], open_[1:4]), "The title does not move")
    t.shot("floating-folded")
    t.tap(title(t, "agents", .3))
    t.wait(lambda: near(at()[1:], open_[1:]), "A second tap restores its size")
    finger = Finger(t, title(t, "agents", .3)).by(30, 30).by(-30, -30)
    finger.lift()
    t.settle(30)
    t.check(near(at()[1:], open_[1:]), f"A drag that comes back to its start does not fold it ({at()})")

    t.say("Resize the floating panel at its edges")
    _, x, y, w, h = at()
    drag((x + w / 2, min(y + h, height - 6)), 0, 260 - h)
    _, x, y, w, h = at()
    drag((x, y + h / 2), w - 200, 0)
    # Away from the screen's sides, where Android takes a swipe as Back.
    carry(t, "agents", (width / 2 + 25, top + 80))
    for name, fx, fy in (("left", 0, .6), ("right", 1, .6), ("bottom", .5, 1), ("bottom left", 0, 1), ("bottom right", 1, 1)):
        _, x, y, w, h = before = at()
        way = -1 if fx == 0 else (1 if fx == 1 else 0), 1 if fy == 1 else 0
        for sign in (1, -1):  # Out, then back.
            _, x, y, w, h = here = at()
            now = drag((x + w * fx + way[0] * 3, y + h * fy + way[1] * 3), way[0] * 20 * sign, way[1] * 20 * sign)
            grew = now[3] - here[3], now[4] - here[4]
            t.check(near(grew, (abs(way[0]) * 20 * sign, way[1] * 20 * sign), 2), f"The {name} edge resizes only what it should ({grew[0]:.0f}, {grew[1]:.0f})")
        t.check(now[0] == "floating" and near(now[1:], before[1:], 2), "The other edges stay put and it does not dock")
    for fx, name in ((.02, "left end"), (.5, "middle"), (.85, "right part")):
        before = at()
        now = drag((before[1] + before[3] * fx, before[2] + 6), 10, 24)
        t.check(near(now[3:], before[3:]) and now[0] == "floating", f"The {name} of its top edge moves it and never resizes")
        drag((now[1] + now[3] * fx, now[2] + 6), -10, -24)
    picture = t.shot("floating")
    _, x, y, w, h = at()
    scale = picture.width / width
    row = [picture.convert("RGB").getpixel((round((x + w / 2 + n) * scale), round((y + h - 3) * scale))) for n in range(0, 60, 3)]
    t.check(max(max(p[i] for p in row) - min(p[i] for p in row) for i in range(3)) < 40, "No resize handle is painted on its lower edge")

    t.say("Move it near the edges")
    # The title is held at its left end, so most of the panel hangs off the screen.
    carry(t, "agents", (width - 80, y + 12), .06)
    now = at()
    t.check(now[0] == "floating" and now[1] + now[3] > width + 40, f"It can hang off the right edge ({now[1]:.0f} + {now[3]:.0f})")
    t.check(now[1] <= width - 44, "A finger's width of its title stays on screen")
    carry(t, "agents", (width * .5, y + 12), .06)
    t.check(at()[0] == "floating" and at()[1] < width - 100, "It comes back by that title")
    start = at()
    carry(t, "agents", (start[1] + start[3] * .5 + 40, start[2] + 40))
    t.check(at()[0] == "floating", "A drag that ends in the middle only moves it")

    t.say("Dock it again, above Sessions")
    widen(t, 150, at=.95)
    finger = Finger(t, title(t, "agents")).to((30, top + 40), .6)
    t.soon(lambda: at()[0] == "docked", "The dock shows it in place before the finger lifts")
    t.shot("docking")
    finger.lift()
    t.settle(30)
    t.check(side_of(t, "agents") == "left" and at()[2] < at("sessions")[2], "It is docked above Sessions")

    t.say("Fold a docked panel by its title")
    before, other = at(), at("sessions")
    t.tap(title(t, "agents", .75))
    t.wait(lambda: at()[4] < 44, "Only its title row stays")
    t.settle(30)
    t.check(at("sessions")[4] > other[4] + 100, "Sessions takes the room")
    t.shot("docked-folded")
    t.tap(f"close-docked-{agents}")
    t.wait(lambda: at() is None, "Its close button closes it")
    t.action("Agents")
    t.wait(lambda: at() is not None, "The command opens it again")
    t.settle(30)
    t.check(at()[4] < 44, "It is still folded")
    t.tap(title(t, "agents", .75))
    t.wait(lambda: near(at()[1:], before[1:], 2), "A second tap restores its share")
    finger = Finger(t, title(t, "agents", .75))
    second = Finger(t, (width * .75, top + 300), 2)  # Takes the gesture away.
    finger.lift()
    second.lift()
    t.settle(30)
    t.check(at()[4] > 44, "A second finger cancels the tap: it does not fold")

    t.say("Resize the dock by its edges")
    for where in (.2, .5, .8):
        before = at()
        Finger(t, t.find(f"dock-divider-{agents}").at(.5, where)).by(0, 35).lift()
        t.settle(30)
        t.check(abs(at()[4] - before[4] - 35) < 3, f"The gap between the lists drags from {where:.0%} of its height")
    wide = at()[3]
    t.check(abs(widen(t, -35) + 35) < 3 and abs(at()[3] - wide + 35) < 3, "The inner edge changes the width")
    widen(t, -300)
    t.check(at()[3] <= 41 and not t.has(f"dock-title-{agents}"), "It shrinks to a 40-point rail without titles")
    t.shot("rail")
    t.tap("expand-menu")
    t.wait(lambda: t.has("menu-group-3"), "The ⋯ menu opens above the dock")
    t.shot("menu")
    t.tap("collapse-menu")
    t.wait(lambda: t.has("expand-menu"), "It closes", quiet=True)
    widen(t, 150)
    t.check(at()[3] > 150 and t.has(f"dock-title-{agents}"), "Dragging the edge opens it again")

    t.say("Pane Status joins the stack")
    t.action("PaneStatus")
    t.wait(lambda: place(t, "pane-status"), "Pane Status opens")
    t.settle(30)
    carry(t, "pane-status", (width * .6, top + 200))
    t.check(at("pane-status")[0] == "floating", "Its title drags it out")
    carry(t, "pane-status", (30, top + 30))
    t.check(side_of(t, "pane-status") == side_of(t, "agents") == side_of(t, "sessions") == "left", "All three share the left dock")
    readout = t.state()["hits"]["panels"][drawn(t, "pane-status")]
    t.check("readout" in dict(readout["hits"]) and f"t{pane} " in readout["tips"]["pane"], f"Its readout names the focused pane ({readout['tips']['pane']})")
    places = [at(name) for name in ("agents", "sessions", "pane-status")]
    end = time.monotonic() + 3
    moved = False
    while time.monotonic() < end:
        moved = moved or [at(name) for name in ("agents", "sessions", "pane-status")] != places
        time.sleep(.1)
    t.check(not moved, "New samples move nothing")
    t.shot("three")

    t.say("The status line is a bar of its own")
    bar = panel(t, "status-line")
    line = lambda: t.find(f"script-panel-{bar}").bounds
    low = line()
    chrome = [e.name for e in t.elements() if e.name.startswith(("dock-title", "close-docked")) and e.bounds[0] > low[0] - 10 and e.bounds[1] > low[1] - 30]
    t.check(not chrome, "It has no title or close button")
    t.check(low[1] > height - 80, "It starts at the bottom")
    # Between the floating text-size and microphone buttons, which lie over it.
    left, right = (t.find(f"floating-control-{n}").bounds for n in (1, 2))
    grip = lambda: ((left[0] + left[2] + right[0]) / 2, line()[1] + line()[3] / 2)
    drag(grip(), 0, -250)
    t.check(near(line(), low), "Dropped away from both edges, it stays")
    Finger(t, grip()).to((width * .75, top + 10), .6).lift()
    t.settle(30)
    t.check(line()[1] < top + 40, "Dragged up, it moves to the top")
    t.shot("status-top")
    Finger(t, grip()).to((width * .75, height - 12), .6).lift()
    t.settle(30)
    t.check(near(line(), low), "Dragged down, it is back at the bottom")

    t.menu("Status Line")
    t.wait(lambda: not t.has(f"script-panel-{bar}"), "View > Status Line hides it")
    t.menu("Status Line")
    t.wait(lambda: t.has(f"script-panel-{bar}") and near(line(), low), "Chosen again, it is back in its place")

    t.say("The server list hides every panel")
    carry(t, "sessions", (width * .6, top + 120))
    t.check(at("sessions")[0] == "floating" and side_of(t, "agents") == "left", "One panel floats and one is docked")
    before = at("sessions"), at("agents")
    t.action("Servers")
    t.wait(lambda: t.has("server-rows"), "The server list opens")
    t.settle_page()
    t.check(not any(e.name.startswith(("inline-", "dock-", "script-panel", "pane-")) for e in t.elements()), "No panel or pane shows there")
    t.shot("servers")
    t.enter()
    t.check(near(at("sessions")[1:], before[0][1:]) and near(at("agents")[1:], before[1][1:]), "Both panels are back in place")
    for name, close in (("sessions", "inline-close"), ("agents", "close-docked"), ("pane-status", "close-docked")):
        t.tap(f"{close}-{panel(t, name)}")
        t.wait(lambda: at(name) is None, f"{name} closes")
    released(t, pane)
