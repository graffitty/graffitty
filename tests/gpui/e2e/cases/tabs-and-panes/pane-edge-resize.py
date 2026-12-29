SETUP = {"client": '[effects]\nprofile = "off"\n'}  # Typing would move the camera.


def play(t):
    t.labelled_tabs("ALPHA")
    # Physics is tested by pane-repulsion; this case compares exact places.
    t.set_physics(False)
    t.settle()
    alpha, rect = t.state()["pane"], t.rect
    t.say("One tile fills Main View")
    left, top, width, height = t.state()["area"]
    gap = t.tab_layout()["gap"]
    want = [left + gap, top + gap, width - 2 * gap, height - 2 * gap]
    t.check(all(abs(a - b) < .1 for a, b in zip(rect(alpha), want)), f"ALPHA fills Main View, {gap:g} px from every edge")
    t.move(t.find(f"pane-header-{alpha}").at(.6))
    t.wait(lambda: any(n == "chromium" for n, _ in t.state()["hits"]["headers"].get(f"pane-header-{alpha}", [])), "Its title bar has a Chromium icon")
    icon = t.pixels(t.capture(), t.button(f"pane-header-{alpha}", "chromium").bounds)
    t.check(len(icon.getcolors(4096) or range(99)) > 8, "The icon is painted")
    beta = t.split(alpha)
    gamma = t.split(alpha, "split_down")
    panes = alpha, beta, gamma
    pids = {p: t.pid(p) for p in panes}

    t.say("Drag BETA's left border, inside the pane")
    before = {p: rect(p) for p in panes}
    x, y = before[beta][0] + 2, before[beta][1] + before[beta][3] * .25
    t.drag((x, y), (x - 100, y))
    t.settle()
    t.check(rect(beta)[2] > before[beta][2] + 60, "BETA grows")
    t.check(rect(alpha)[2] < before[alpha][2] - 60, "Both left panes shrink")
    t.check(abs(rect(alpha)[2] - rect(gamma)[2]) < .1, "The left panes stay aligned")
    t.check_tiles(*panes)

    corner = lambda: (rect(alpha)[0] + rect(alpha)[2] - 10, rect(alpha)[1] + rect(alpha)[3] - 10)
    t.say("Drag ALPHA's bottom right corner")
    before, (x, y) = {p: rect(p) for p in panes}, corner()
    t.drag((x, y), (x + 90, y + 60))
    t.settle()
    t.check(rect(alpha)[2] > before[alpha][2] + 50 and rect(alpha)[3] > before[alpha][3] + 30, "ALPHA grows both ways")
    t.check(rect(beta)[2] < before[beta][2] - 50 and rect(gamma)[3] < before[gamma][3] - 30, "Its neighbours shrink")
    t.check_tiles(*panes)
    t.shot("tiled-corner")

    t.say("Drag the corner again, but press Escape")
    saved, before, (x, y) = t.tab_layout()["tiles"], t.state()["rects"], corner()
    t.move(x, y)
    t.press()
    t.move(x - 70, y - 50, seconds=.5)
    t.wait(lambda: rect(alpha)[2] < before[f"t{alpha}"][2] - 40, "ALPHA shrinks while the button is held")
    t.action("ResizePaneToFitMainView")
    t.keys("escape")
    t.release()
    t.settle()
    t.check(t.tab_layout()["tiles"] == saved and t.state()["rects"] == before, "Escape brings back the exact sizes")

    t.say("At the outside edge there is nothing to resize")
    x, y = rect(beta)[0] + rect(beta)[2] - 2, rect(beta)[1] + rect(beta)[3] * .4
    t.drag((x, y), (x - 80, y))
    t.settle()
    t.check(t.tab_layout()["tiles"] == saved and t.state()["rects"] == before, "The outer edge does not resize Main View")

    t.say("Float the panes: the corner resizes ALPHA alone")
    t.set_tiling(False)
    t.settle()
    t.click(t.find(f"terminal-surface-{alpha}"))
    t.settle()
    before, (x, y) = {p: rect(p) for p in panes}, corner()
    t.drag((x, y), (x + 70, y + 50))
    t.settle()
    t.check(rect(alpha)[2] > before[alpha][2] + 40 and rect(alpha)[3] > before[alpha][3] + 25, "ALPHA grows both ways")
    t.check(rect(beta) == before[beta] and rect(gamma) == before[gamma], "The other panes do not move")
    t.shot("floating-corner")
    t.set_tiling(True)
    t.settle()
    t.check(t.tab_layout()["tiles"] == saved, "Tiling again brings back the earlier proportions")
    t.check_tiles(*panes)
    t.check(all(t.pid(p) == pid for p, pid in pids.items()), "Every shell is the same process")
