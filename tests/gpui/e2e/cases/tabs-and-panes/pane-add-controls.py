import math

SETUP = {"client": '[effects]\nprofile = "off"\n'}


def play(t):
    first, rect = t.state()["pane"], t.rect
    pid = t.pid(first)
    t.set_tiling(False)
    t.check(t.tab_layout()["physics"], "Floating pane physics is on")
    t.place(first, 268, 200, 460, 300)
    t.settle()

    def controls(pane):
        t.move(t.find(f"pane-header-{pane}").at(.6))
        names = lambda: [n for n, _ in t.state()["hits"]["headers"].get(f"pane-header-{pane}", [])]
        t.wait(lambda: {"split_right", "split_down"} <= set(names()), f"t{pane} offers a pane to the right and below")

    t.say("Floating: split right")
    controls(first)
    source, before = rect(first), t.tab_panes()
    t.click(t.button(f"pane-header-{first}", "split_right"))
    t.wait(lambda: len(t.tab_panes()) == 2, "A pane opens in this tab")
    second = next(p for p in t.tab_panes() if p not in before)
    start = t.wait(lambda: rect(second), "It is placed", quiet=True)
    t.check(start[0] > source[0], "It starts to the right of its source")
    t.settle()
    t.check(t.state()["pane"] == second, "It has the keyboard")
    t.check(not t.tab_layout()["enabled"], "The tab keeps floating")
    t.check(math.dist(rect(second)[:2], start[:2]) > 5 or math.dist(rect(first)[:2], source[:2]) > 5, "Physics pushes the panes apart")
    t.check(rect(first) == source, "The source stays put")
    t.check(rect(second)[0] >= source[0] + source[2] - .5, "The panes no longer overlap")
    t.shot("floating")
    controls(second)

    t.say("Tiled: split the second pane down")
    t.set_tiling(True)
    t.settle()
    controls(first)
    controls(second)
    third = t.split(second, "split_down")
    t.check(t.state()["pane"] == third, "The new tile has the keyboard")
    t.check_tiles(first, second, third)

    t.say("Outside Main View: split a stashed pane down")
    left, top, width, height = t.state()["area"]
    t.place(third, round(left + width + 100), 180, 460, 300)
    t.gft("pane", "select", "-t", f"t{third}")
    t.wait(lambda: t.state()["pane"] == third, "The stashed pane has the keyboard", quiet=True)
    t.settle()
    controls(third)
    window = lambda p: next(w for w in t.tab_layout()["windows"] if w["key"] == f"t{p}")
    t.check(window(third)["stashed"], "The third pane is outside the tiles")
    tiles, stash = t.tab_layout()["tiles"], rect(third)
    fourth = t.split(third, "split_down")
    t.check(t.state()["pane"] == fourth, "The new pane has the keyboard")
    t.check(window(fourth)["stashed"], "The new pane stays outside the tiles")
    t.check(t.tab_layout()["enabled"] and t.tab_layout()["tiles"] == tiles, "Every tile is unchanged")
    t.check(rect(fourth)[1] > stash[1], "It opens below the stashed pane")
    t.gft("pane", "select", "-t", f"t{fourth}")
    t.settle()
    controls(fourth)
    t.shot("stash")
    t.check(t.pid(first) == pid, "The first shell is the same process")

    t.say("Prefix backslash and minus, Cmd+T and Cmd+N")
    t.action("FitToMainView")
    t.settle()
    for key, axis in (("\\", 0), ("-", 1)):
        t.click(t.find(f"terminal-surface-{first}"))
        t.wait(lambda: t.state()["pane"] == first, "The first pane has the keyboard", quiet=True)
        panes = t.tab_panes()
        t.keys("ctrl+a")
        t.keys(key)
        t.wait(lambda: len(t.tab_panes()) == len(panes) + 1, f"Prefix {key} opens a pane")
        t.settle()
        added = next(p for p in t.tab_panes() if p not in panes)
        t.check(rect(added)[axis] > rect(first)[axis], f"It is {'below' if axis else 'to the right'}")
    t.keys("cmd+t")
    t.wait(lambda: len(t.order()) == 2, "Cmd+T opens a tab")
    t.settle()
    t.keys("cmd+n")
    t.wait(lambda: len(t.windows()) == 2, "Cmd+N opens a window")
