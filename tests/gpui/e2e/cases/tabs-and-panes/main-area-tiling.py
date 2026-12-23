SETUP = {"client": '[effects]\nprofile = "off"\n'}  # Typing would move the camera.


def play(t):
    t.labelled_tabs("ALPHA")
    # Physics is tested by pane-repulsion; this case compares exact places.
    t.set_physics(False)
    alpha = t.state()["pane"]
    t.gft("tiling", "status")  # Reads ALPHA's environment for the command line below.
    t.check(t.tab_layout()["enabled"], "Tiling is on from the start")
    t.say("Split ALPHA to the right, then split BETA down")
    beta = t.split(alpha)
    gamma = t.split(beta, "split_down")
    panes = alpha, beta, gamma
    pids = {p: t.pid(p) for p in panes}
    rect = t.rect
    t.check_tiles(*panes)
    t.check(rect(alpha)[3] > rect(beta)[3] * 1.9, "ALPHA keeps the full height")
    t.check(rect(beta)[1] + rect(beta)[3] < rect(gamma)[1], "BETA and GAMMA stack on the right")
    for name, pane in zip(("alpha", "beta", "gamma"), panes):
        t.click(t.find(f"terminal-surface-{pane}"))
        t.wait(lambda: t.state()["pane"] == pane, "The pane has the keyboard", quiet=True)
        t.run(f"echo own-{name}-$((1+1))", pane, f"own-{name}-2")
    t.check(all(f"own-{other}" not in t.text(pane) for name, pane in zip(("alpha", "beta", "gamma"), panes)
                for other in ("alpha", "beta", "gamma") if other != name), "Each shell gets only its own input")
    t.settle()

    column = lambda: (rect(alpha)[0] + rect(alpha)[2] + 4, rect(alpha)[1] + rect(alpha)[3] * .25)
    row = lambda: (rect(beta)[0] + rect(beta)[2] / 2, rect(beta)[1] + rect(beta)[3] + 4)
    grid = lambda pane: t.state()["panes"][str(pane)]

    t.say("Drag the gap beside ALPHA to give it more width")
    width, columns = rect(alpha)[2], grid(alpha)["columns"]
    x, y = column()
    t.move(x, y)
    t.press()
    t.move(x + 130, y, seconds=.5)
    t.wait(lambda: rect(alpha)[2] > width + 80, "ALPHA grows while the button is held")
    t.release()
    t.settle()
    t.check(rect(alpha)[2] > width + 80, "ALPHA is wider")
    t.wait(lambda: grid(alpha)["columns"] > columns, "Its terminal has more columns")
    t.check_tiles(*panes)

    t.say("Drag the gap between BETA and GAMMA down")
    before, x, y = {p: rect(p) for p in panes}, *row()
    t.drag((x, y), (x, y + 100))
    t.settle()
    t.check(rect(beta)[3] > before[beta][3] + 60 and rect(gamma)[3] < before[gamma][3] - 60, "BETA is taller and GAMMA shorter")
    t.check(rect(alpha) == before[alpha], "ALPHA is unchanged")
    t.check_tiles(*panes)
    t.shot("resized")

    t.say("Drag far past the edge, then press Escape")
    sized, before = t.tab_layout()["tiles"], t.state()["rects"]
    x, y = column()
    t.move(x, y)
    t.press()
    t.move(x - 3000, y, seconds=.5)
    t.wait(lambda: rect(alpha)[2] < width - 80, "ALPHA shrinks while the button is held")
    t.check(rect(alpha)[2] >= 159.9, f"It stops at the smallest width ({rect(alpha)[2]:.0f})")
    t.check_tiles(*panes)
    t.keys("escape")
    t.release()
    t.settle()
    t.check(t.tab_layout()["tiles"] == sized and t.state()["rects"] == before, "Escape brings back the exact sizes")

    wide = lambda: rect(alpha)[2] / rect(beta)[2]
    tall = lambda: rect(beta)[3] / rect(gamma)[3]
    ratios = wide(), tall()
    kept = lambda: abs(wide() - ratios[0]) < .01 and abs(tall() - ratios[1]) < .01
    size = t.state()["size"]
    edges = lambda: [round(t.state()["size"][i] - t.state()["area"][i] - t.state()["area"][i + 2], 1) for i in (0, 1)]
    margins = edges()

    def resize(width, height):
        t.ask("resize", width=width, height=height)
        t.wait(lambda: t.state()["size"] == [width, height] and edges() == margins, f"Main View follows the window to {width:g} by {height:g}")
        t.settle()

    t.say("Make the window tall, then wide again")
    resize(900., 1100.)
    t.check_tiles(*panes)
    t.check(kept(), "The columns and rows keep their proportions")
    t.shot("tall")
    t.check(not border(t), "Main View shows no border at rest")
    t.action("Overview")
    t.settle()
    t.check(border(t), "Overview shows the border of Main View")
    t.shot("overview")
    # Away from Main View the window stops sizing it, until Fit to Main View
    # (docs/everyday-use/workspaces.md, "Main View and Overview").
    area = t.state()["area"]
    t.ask("resize", width=size[0], height=size[1])
    t.wait(lambda: t.state()["size"] == size, "The window is wide again", quiet=True)
    t.settle()
    t.check(t.state()["area"] == area, "Main View keeps its size while Overview shows")
    t.action("FitToMainView")
    t.wait(lambda: edges() == margins, "Fit to Main View fits the wide window")
    t.settle()
    t.check(kept(), "The proportions are kept again")
    t.check_tiles(*panes)

    t.say("Float the panes, then tile them again")
    before = {p: rect(p) for p in panes}
    t.set_tiling(False)
    t.settle()
    t.check(all(abs(a - b) < .1 for p in panes for a, b in zip(rect(p), before[p])), "Floating keeps every pane where it was")
    t.set_tiling(True)
    t.settle()
    t.check_tiles(*panes)
    t.check(all(t.pid(p) == pid for p, pid in pids.items()), "Every shell is the same process")
    t.check(len(t.order()) == 1 and len(t.tab_panes()) == 3, "Three panes remain in one tab")

    t.say("Switch tabs and return")
    t.open_tabs(2)
    t.check(t.tab_layout()["enabled"] == t.state()["layout"]["layout"]["default_enabled"], "A new tab tiles as the setting says")
    t.select_tab(0)
    t.check(t.tab_layout()["enabled"] and kept(), "The first tab keeps its tiling and sizes")
    t.check_tiles(*panes)
    t.check(all(f"own-{name}-2" in t.text(p) for name, p in zip(("alpha", "beta", "gamma"), panes)), "Every terminal keeps its text")

    t.say("gft tiling balance-sizes makes siblings equal")
    t.gft("tiling", "balance-sizes")
    t.wait(lambda: abs(wide() - 1) < .001 and abs(tall() - 1) < .001, "Columns and rows are equal again")
    t.settle()
    t.check_tiles(*panes)


def border(t):
    """Whether the blue outline is painted around Main View."""
    state, picture = t.state(), t.capture()
    left, top, width, height = state["area"]
    view = state["view"]
    x, y = view["x"], view["y"] + top
    w, h = width * view["scale"], height * view["scale"]
    if w > width * .99:
        x, y = left, top
    sides = [(x - 4, y + h * .4, 8, 4), (x + w - 4, y + h * .4, 8, 4), (x + w * .45, y - 4, 4, 8), (x + w * .45, y + h - 4, 4, 8)]
    blue = [any(b > 180 and b > r + 50 for r, _, b in t.pixels(picture, side).getdata()) for side in sides]
    return all(blue)
