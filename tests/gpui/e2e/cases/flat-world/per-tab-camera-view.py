
from _camera import STILL, apart, watch

SETUP = {"client": STILL}


def play(t):
    t.labelled_tabs("ALPHA", "BETA", "GAMMA")
    tabs, views, layouts = t.order(), {}, {}

    def area_middle():
        x, y, w, h = t.state()["area"]
        return x + w / 2, y + h / 2

    def go(index):
        # A click on the open tab opens the prefix menu instead.
        if t.state()["tab"] != t.order()[index]:
            t.select_tab(index)

    def places(state, index):
        saved = state["layout"]["layout"]["tabs"][str(tabs[index])]
        return {key: value for key, value in saved.items() if key != "focused"}

    def matches(index, label=""):
        state = t.state()
        off = apart(state, views[index])
        t.check(state["tab"] == tabs[index] and off <= 2, f"{label}Tab {index + 1} shows its own view ({off:.2f} points off)")
        t.check(places(state, index) == layouts[index], f"{label}Tab {index + 1} keeps its panes' places")

    def visit(index):
        origin = t.order().index(t.state()["tab"])
        if origin == index:
            return matches(index)
        flight = watch(t, lambda: t.click(t.find(f"tab-{tabs[index]}").at(.3)), lambda: t.select_tab(origin))
        t.check(flight.animated, f"Tab {index + 1}: the switch is animated")
        flight.smooth(f"To tab {index + 1}")
        t.settle()
        matches(index)

    def customize(factor, dx, dy):
        t.move(area_middle())
        t.pan(dx, dy)
        t.settle()
        before = t.state()["view"]["scale"]
        t.pinch(factor)
        after = t.settle()["view"]["scale"]
        t.check(abs(after / before - factor) < .02, f"Pinching zooms by {factor} ({after / before:.3f})")

    def keep(index):
        views[index] = t.settle()
        layouts[index] = places(views[index], index)

    t.set_physics(False)
    t.say("Give each tab its own view")
    for index in range(3):
        go(index)
        t.action("FitToMainView")
        t.settle()
        t.type(f"echo CAMERA_{index} $$", enter=True)
        t.set_tiling(False)
        pane = t.split(t.state()["pane"])
        t.type(f"echo SECOND_{index} $$", enter=True)
        t.action("Overview")  # The new pane opens beyond the window's edge.
        t.settle()
        header = t.find(f"pane-header-{pane}").at(.3)
        t.drag(header, (header[0] + 70 * (index + 1), header[1] + 30 * (index + 1)))
        t.settle()
        if index < 2:
            customize(*((1.4, 180, -90) if index == 0 else (.65, -160, 110)))
        keep(index)
        t.shot(f"view-{index + 1}")
    t.check(all(apart(views[a], views[b]) > 30 for a, b in ((0, 1), (0, 2), (1, 2))), "The three views differ")
    pids = {pane: t.pid(int(pane)) for pane in t.state()["metadata"]}

    t.say("Each switch lands on that tab's own view")
    for index in (0, 1, 2, 0, 2, 1, 0):
        visit(index)
    t.say("Change the second tab's view; only that one changes")
    go(1)
    customize(1.3, 90, 60)
    keep(1)
    for index in (0, 2, 1, 0, 2, 1):
        visit(index)

    t.say("Interrupt a switch")
    for origin, passing, target in ((0, 1, 2), (1, 0, 1)):
        if t.state()["tab"] != tabs[origin]:
            go(origin)
        points = [t.find(f"tab-{tabs[i]}").at(.3) for i in (passing, target)]
        caught = []

        def act():
            t.click(points[0])
            t.wait(lambda: t.state()["tab"] == tabs[passing], "The switch starts", quiet=True)
            caught.append("tab" in t.state()["moving"])
            t.click(points[1])

        flight = watch(t, act, lambda: go(origin) if t.state()["tab"] != tabs[origin] else None)
        t.check(caught[-1], f"Tab {target + 1} is clicked while the view still moves")
        flight.smooth(f"Tab {origin + 1} to {passing + 1}, then {target + 1}")
        t.settle()
        matches(target, "Interrupted: ")
    for index in range(3):
        visit(index)

    t.say("Fit the second tab to Main View; only that one resets")
    go(1)
    t.action("FitToMainView")
    keep(1)
    for index in (0, 1):
        visit(index)
        # The view may show only one of the two panes.
        surface = max((e for e in t.elements() if e.name.startswith("terminal-surface-")), key=lambda e: e.visible[2] * e.visible[3])
        x, y, w, h = surface.visible
        t.need(w > 40 and h > 40, "A terminal can be clicked in this view")
        t.click((x + w / 2, y + h / 2))
        t.type(f"echo STILL_HERE $((40+{index}))", enter=True)
        t.wait(lambda: f"STILL_HERE {40 + index}" in t.text(t.state()["pane"]), "It takes typed text")
        # While typing, the view may move to keep the cursor on screen.
        t.wait(lambda: apart(t.state(), views[index]) <= 2, "The view returns when typing ends", 20)
        matches(index, "After typing: ")
    t.check(all(t.pid(int(p)) == pid for p, pid in pids.items()), "Every shell is the same process")
