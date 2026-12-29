from _bistro import enter, same


def play(t):
    t.labelled_tabs("ALPHA", "BRAVO", "CHARLIE", "DELTA")
    alpha, bravo, charlie, delta = t.order()
    keep, moved = t.tab_panes(alpha)[0], t.tab_panes(bravo)[0]
    t.say("Merge BRAVO into ALPHA, name it PAIR and put DELTA first")
    merge(t, bravo, alpha)
    t.gft("tab", "rename", "PAIR")
    t.wait(lambda: any("PAIR" in n for n in t.titles()), "The tab is named")
    t.settle(40)
    t.drag(t.find(f"tab-{delta}").at(.3), t.find(f"tab-{alpha}").at(.05))
    t.wait(lambda: t.order() == [delta, alpha, charlie], "DELTA is first")
    t.settle(40)  # Aim at the tab once it stops sliding.
    t.select_tab(1) if t.state()["tab"] != alpha else None
    t.click(t.find(f"pane-header-{moved}").at(.3))
    t.wait(lambda: t.state()["pane"] == moved, "BRAVO has the keyboard")
    t.settle(40)
    shells = [t.pid(p) for tab in t.order() for p in t.tab_panes(tab)]
    arranged = lambda: (t.order(), t.titles(), {tab: sorted(t.tab_panes(tab)) for tab in t.order()}, t.state()["tab"], t.state()["pane"], [t.rect(p) for p in (keep, moved)])
    before = arranged()

    enter(t)
    t.check(arranged() == before, "In Bistro: tabs, names, panes, places and the keyboard are as before")
    t.check([t.pid(p) for tab in t.order() for p in t.tab_panes(tab)] == shells, "Every shell runs on")
    t.say("A new tab, and BRAVO in a tab of its own")
    here = t.state()
    t.click("new")
    t.wait(lambda: len(t.order()) == 4, "A new tab opens")
    # GPUI gives a session one place, which its tabs share.
    t.check(same(t.settle(40), here), "It opens at the place in view")
    t.select_tab(1)
    t.check(same(t.settle(40), here), "PAIR is at the same place")
    # In GPUI a title dropped on the tab bar gets a tab (docs/everyday-use/workspaces.md).
    t.move(t.find(f"pane-header-{moved}").at(.2))
    t.press()
    t.move((t.at[0] + 30, t.at[1] + 20), seconds=.3)
    t.move(t.find("new").at(), seconds=.6)
    t.release()
    t.wait(lambda: len(t.order()) == 5, "BRAVO gets a tab")
    t.check(same(t.settle(40), here), "It is at the place in view")
    t.shot("bistro")
    t.say("Back to the flat world")
    later = t.order(), t.titles(), t.state()["pane"]
    t.set_world("flat-3d")
    t.settle(40)
    t.check((t.order(), t.titles(), t.state()["pane"]) == later, "The same tabs, names and keyboard, and no more tabs")
    t.check(set(shells) <= {t.pid(p) for tab in t.order() for p in t.tab_panes(tab)}, "Every shell still runs")


def merge(t, source, target):
    t.select_tab(t.order().index(source)) if t.state()["tab"] != source else None
    t.move(t.find(f"tab-{source}").at(.3))
    t.press()
    t.move(t.find(f"tab-{target}").at(.5), seconds=.4)
    t.wait(lambda: (t.state()["view"] or {}).get("tab") == target, "The other tab opens under the pointer")
    x, y, w, h = t.state()["area"]
    t.move((x + w * .75, y + h * .5), seconds=.4)
    t.settle(40)
    t.release()
    t.wait(lambda: source not in t.order() and len(t.tab_panes(target)) == 2, "Its pane is there too")
    t.settle(40)
