"""Setup shared by the cases that drag a pane out of a two-pane tab."""


def two_floating_panes(t):
    """ALPHA and BRAVO float in one tab, CHARLIE in the next. Returns BRAVO's pane."""
    t.labelled_tabs("ALPHA", "BRAVO", "CHARLIE")
    for index in range(3):
        if t.state()["tab"] != t.order()[index]:
            t.select_tab(index)
        t.set_tiling(False)
        t.settle()
    alpha, bravo, charlie = t.order()
    pane = t.tab_panes(bravo)[0]
    t.say("Merge BRAVO into ALPHA: drag its tab onto ALPHA, hold, drop into the content")
    t.move(t.find(f"tab-{bravo}").at(.3))
    t.press()
    t.move(t.find(f"tab-slot-{alpha}").at(), seconds=.8)
    t.wait(lambda: t.state()["tab"] == alpha, "Holding over ALPHA opens it", 3)
    t.move(content(t, .5, .5), seconds=.6)
    t.release()
    t.wait(lambda: len(t.order()) == 2 and len(t.tab_panes(alpha)) == 2, "ALPHA's tab holds two panes")
    t.settle()
    t.check(t.titles() == ["BRAVO", "CHARLIE"], f"The merged tab is named after focused BRAVO ({t.titles()})")
    first = next(p for p in t.tab_panes(alpha) if p != pane)
    x, y, w, h = t.state()["area"]
    t.place(first, round(x + 20), round(y + 30), 420, 300)
    t.place(pane, round(x + 120), round(y + 250), 420, 300)
    t.settle()
    t.say("Move the BRAVO pane by its title bar so both panes show")
    t.drag(t.find(f"pane-header-{pane}").at(.2), content(t, .62, .5), seconds=1)
    t.settle()
    return pane


def content(t, across, down):
    x, y, w, h = t.state()["area"]
    return x + w * across, y + h * down


def same(a, b, by=.6):
    return a is not None and b is not None and all(abs(m - n) < by for m, n in zip(a, b))


def shown(t):
    return t.titles()[t.order().index(t.state()["tab"])]
