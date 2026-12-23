"""Pinch with one finger on a docked sidebar and one on the workspace.

The Sessions list stands for the sidebar: it can scroll, while Agents is empty here.
Not covered: which touch events the list is sent. A person sees their result instead:
the list scrolls, or a session opens, or neither."""
import time

from _dock import panel, pinch, row, sessions, widen
from _touch import Finger, apart, main_view, no_physics, released, same_view, under


def play(t):
    pane = t.state()["pane"]
    no_physics(t)
    t.say("Setup: a wide sidebar with a list to scroll")
    sessions(t, 12)
    agents, listed = panel(t, "agents"), panel(t, "sessions")
    t.check(t.has("agents") and t.find("agents").bounds[0] < 20, "Agents is docked in the left sidebar")
    t.check(widen(t, 150) > 100, "Dragging its edge widens the sidebar")
    home = t.state()["workspace"]
    left, top, width, height = t.state()["area"]
    main = left + width * .4, top + height * .55
    side = tuple(row(t, "sessions", "-$4")[i] + (40, 16)[i] for i in (0, 1))
    # Along the line through both fingers, a pinch keeps the resting one exactly in place.
    spread = main[0] + 75, main[1] + (main[1] - side[1]) / (main[0] - side[0]) * 75
    rows = lambda: row(t, "sessions", "-$4")
    scale = lambda: t.state()["view"]["scale"]

    def away():
        """Off the fitted view, whose magnet would pull a small pinch back."""
        main_view(t)
        pinch(t, main, 340, 240)  # Beside the sidebar there is only room for fingers above each other.
        return t.settle()["view"]["scale"]

    def untouched(message):
        t.settle()
        t.check(rows() == resting and t.state()["workspace"] == home, message)

    t.say("Sidebar first, then the workspace: both pinch")
    before, resting = away(), rows()
    anchor = under(t, side)
    first = Finger(t, side)
    time.sleep(.1)
    second = Finger(t, main, 2)
    time.sleep(.15)
    second.to(spread)
    t.wait(lambda: scale() > before * 1.05, "Spreading across the sidebar zooms in", 2)
    t.shot("pinch")
    t.check(apart(t.on_sheet(*anchor), side) < 3, "The point under the sidebar finger stays there")
    first.by(0, 40)
    second.lift()
    first.lift()
    untouched("The list neither scrolled nor opened a session")

    t.say("Workspace first, then the sidebar")
    before = away()
    first = Finger(t, main)
    time.sleep(.2)
    second = Finger(t, side, 2)
    time.sleep(.15)
    first.to(spread)
    t.wait(lambda: scale() > before * 1.05, "The pinch works in this order too", 2)
    first.lift()
    second.lift()
    untouched("Lifting leaves no tap or scroll in the list")

    t.say("Hold a pane by its title and scroll the list")
    main_view(t)
    title = t.find(f"pane-header-{pane}").at(.3)
    first = Finger(t, title).by(30, 30)
    t.wait(lambda: "drag" in t.state()["moving"], "The title drag starts", 2)
    # At once: a finger that rests on a list for half a second holds the row instead.
    second = Finger(t, side, 2).by(0, -40, .2)
    t.soon(lambda: rows() is None or rows()[1] < resting[1] - 10, "The list scrolls under the second finger")
    t.check("drag" in t.state()["moving"], "The pane is still held")
    t.shot("drag-and-scroll")
    box = t.box(pane)
    first.by(15, 10)
    t.soon(lambda: apart(t.box(pane)[:2], (box[0] + 15, box[1] + 10)) < 6, "It still follows its finger")
    second.by(0, 60).lift()
    first.to(title).lift()
    t.settle(30)
    t.check(t.state()["workspace"] == home, "No session opened")

    t.say("A list that scrolls, or a long press on it, keeps its finger")
    away()
    view, resting = t.state(), rows()
    first = Finger(t, side).by(0, -30)
    t.wait(lambda: rows() != resting, "The list scrolls", 2)
    second = Finger(t, main, 2)
    place = rows()
    first.by(0, -30)
    t.soon(lambda: rows() != place, "It goes on scrolling with a finger on the workspace")
    second.lift()
    first.by(0, 90).lift()
    t.settle()
    first = Finger(t, side)
    time.sleep(.5)  # Longer than the time a resting finger can still join.
    second = Finger(t, main, 2)
    time.sleep(.15)
    second.by(60, 0)
    t.shot("long-press")
    second.lift()
    t.touch("ended", *first.at, 1)
    t.settle()
    t.check(same_view(view, t.state()), "Neither changes the view")
    if t.state()["workspace"] != home:
        t.check(False, "A long press opens no session")

    t.say("The sidebar's edge and titles never join")
    away()
    view, edge = t.state(), t.find("dock-sidebar-edge-0").bounds
    for name, at in (("edge", t.find("dock-sidebar-edge-0").at(.5, .4)), ("title", t.find(f"dock-title-{agents}").at(.6))):
        first = Finger(t, main)
        time.sleep(.2)
        second = Finger(t, at, 2)
        time.sleep(.15)
        t.shot(name)
        first.lift()
        second.lift()
        t.settle(30)
        t.check(same_view(view, t.state()), f"A finger on the {name} starts no pinch")
        t.check(t.find("dock-sidebar-edge-0").bounds == edge and t.has(f"dock-title-{listed}"), "The sidebar keeps its width and place")
    released(t, pane)
