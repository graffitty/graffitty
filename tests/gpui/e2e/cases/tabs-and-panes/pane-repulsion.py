import math

SETUP = {"client": '[effects]\nprofile = "off"\n'}


def play(t):
    first = t.state()["pane"]
    second = t.split(first)
    far = t.split(first)  # The pane split last is the one physics holds in place.
    panes, rect = (first, second, far), t.rect
    t.set_tiling(False)
    t.set_physics(False)
    left, top = t.state()["area"][:2]
    x, y, size = left + 300, top + 60, (360, 240)

    t.place(first, x, y, *size)
    t.place(second, x + 280, y, *size)
    t.place(far, x + 540, y + 400, *size)
    t.settle()
    t.check(t.tab_layout()["physics_anchor"] == f"t{first}", "The first pane is the one held in place")

    grid = lambda p: [t.state()["panes"][str(p)][k] for k in ("columns", "rows")]
    moved = lambda p, start: math.dist(rect(p)[:2], start[p][:2])
    apart = lambda: rect(first)[0] + rect(first)[2] <= rect(second)[0] + .5

    t.say("Physics off: overlapping panes stay where they are")
    pids, grids = {p: t.pid(p) for p in panes}, {p: grid(p) for p in panes}
    start = {p: rect(p) for p in panes}
    t.shot("off")
    t.keys("ctrl+a")
    t.keys("escape")
    t.settle()
    t.check({p: rect(p) for p in panes} == start, "Nothing moves")

    t.say("Turn on View > Floating Pane Physics")
    t.set_physics(True)
    path = []
    while not path or not apart() or path[-1] != path[-2]:
        path.append(rect(second)[0])
        together = all(max(abs(a - b) for a, b in zip(t.box(p)[:2], rect(p)[:2])) < 30 for p in panes)
        t.need(len(path) < 4000 and together, "The panes settle, with the title bar and content together")
        if len(path) < 3:
            continue
    t.settle()
    t.shot("apart")
    t.check(rect(first) == start[first], "The held pane stays put")
    t.check(moved(second, start) > 20, f"The overlapping pane moves away ({moved(second, start):.0f} px)")
    t.check(rect(far) == start[far], "The distant pane stays put")
    t.check(all(rect(p)[2:] == start[p][2:] for p in panes), "Every pane keeps its size")
    # The title bar and the terminal are painted at the pane's new place.
    for pane in panes:
        px, py = rect(pane)[:2]
        header, surface = t.find(f"pane-header-{pane}").bounds, t.find(f"terminal-surface-{pane}").bounds
        t.check(abs(header[0] - px) < 1 and abs(header[1] - py) < 1 and 0 < surface[0] - px < 20 and 30 < surface[1] - py < 50,
                f"The title bar and content of t{pane} are painted together")
    t.check(all(t.pid(p) == pids[p] and grid(p) == grids[p] for p in panes), "Every shell and its columns and rows stay the same")

    def still(what, frames=30):
        """The panes are where they settled in every frame from the first."""
        settled = {p: rest[p] for p in panes}
        seen = [{p: rect(p) for p in panes} for _ in range(frames)]
        off = max(math.dist(s[p][:2], settled[p][:2]) for s in seen for p in panes)
        t.check(off < 1, f"{what} ({off:.1f} px)")

    t.say("Show another tab and come back")
    rest, home = {p: rect(p) for p in panes}, t.state()["tab"]
    t.open_tabs(2)
    t.wait(lambda: t.state()["tab"] != home, "The second tab is shown", quiet=True)
    t.settle()
    t.select_tab(0)
    t.wait(lambda: t.state()["tab"] == home, "The first tab is shown", quiet=True)
    still("The panes stay where they settled")

    t.say("Show another session and come back")
    session = t.state()["workspace"]
    t.action("NewSession")
    t.wait(lambda: t.state()["workspace"] != session and t.state()["ready"], "A new session opens", quiet=True)
    t.settle()
    t.type('"$GRAFFITTY_BIN" session attach -t main', enter=True)
    t.wait(lambda: t.state()["workspace"] == session and t.state()["ready"] and "session" not in t.state()["moving"],
           "The first session is back", 10)
    t.check(t.state()["tab"] == home, "It shows the same tab")
    still("The panes stay where they settled")
    t.shot("back")

    t.say("Type in the second pane while the held one lands on it")
    t.click(t.find(f"terminal-surface-{second}"))
    t.wait(lambda: t.state()["pane"] == second, "The second pane has the keyboard")
    pinned = rect(second)
    t.type(" ")
    t.gft("pane", "place", "--target", f"t{first}", f"--at={pinned[0] - 280:g},{pinned[1]:g}")
    seen = []
    while len(seen) < 12 or rect(first)[0] < pinned[0] - 281:
        t.type(" ")
        seen.append(rect(second))
        t.need(len(seen) < 400, "The held pane lands on the typing pane")
    seen.append(rect(second))
    t.check(rect(first)[0] + rect(first)[2] > pinned[0] + 60, "The panes overlap")
    t.check(all(r == pinned for r in seen), "Typing holds its pane in place")
    t.shot("typing")
    t.wait(lambda: moved(second, {second: pinned}) > 1, "It moves away once typing ends", 5)
    t.settle()
    t.check(apart(), "The panes no longer overlap")
    t.shot("typing-ended")

    t.say("Tiles do not move")
    t.set_tiling(True)
    t.settle()
    tiled = {p: rect(p) for p in panes}
    t.keys("ctrl+a")
    t.keys("escape")
    t.settle()
    t.check({p: rect(p) for p in panes} == tiled, "Tiled panes stay put")
    t.check_tiles(*panes)
    t.shot("tiled")

    t.say("The setting belongs to the tab")
    checked = lambda: t.tab_layout()["physics"]
    t.set_physics(False)
    t.open_tabs(3)
    t.check(checked(), "A new tab starts with physics on")
    t.select_tab(0)
    t.check(not checked(), "The first tab keeps it off")
    t.keys("ctrl+a")
    t.type(":Floating Pane Physics")
    t.wait(lambda: t.state()["command"]["rows"], "The command is listed")
    t.shot("setting-off")
    t.keys("escape")
