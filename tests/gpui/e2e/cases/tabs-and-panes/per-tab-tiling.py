def play(t):
    settle = lambda: t.settle(30)  # The camera eases back slowly after a layout change.
    t.labelled_tabs("ALPHA", "BETA")
    t.check(all(t.tab_layout(tab)["enabled"] for tab in t.order()), "New tabs start tiled")
    t.keys("ctrl+a")
    t.type(":Tiling")
    t.wait(lambda: t.state()["command"]["text"].endswith("Tiling"), "The command line has the search", quiet=True)
    names = {row[key] for row in t.state()["command"]["rows"] for key in ("title", "label")}
    t.check("Toggle Tiling" in names, "The search finds the bindable action")
    t.check(not names & {"Tiling", "Tiling for New Tabs", "View::Tiling", "View::Tiling for New Tabs"},
            f"No menu entry switches tiling ({sorted(names)[:6]})")
    t.keys("escape")
    t.wait(lambda: not t.state()["command"]["open"], "The command line closes", quiet=True)
    expected, layouts, pids = {}, {}, {}

    def go(index):  # Clicking the shown tab would arm the prefix instead.
        if t.state()["tab"] != t.order()[index]:
            t.select_tab(index)

    def rects():
        state = settle()
        return {p: state["rects"][f"t{p}"] for p in t.tab_panes()}

    def close(a, b):
        return a.keys() == b.keys() and all(abs(m - n) < .6 for p in a for m, n in zip(a[p], b[p]))

    def verify():
        for i, (tab, tiled) in enumerate(expected.items()):
            go(t.order().index(tab))
            now = rects()
            t.check(t.tab_layout()["enabled"] == tiled, f"Tab {i + 1} keeps {'tiling' if tiled else 'floating'}")
            if tiled:
                t.check_tiles(*now)
            if tab in layouts:
                t.check(close(now, layouts[tab]), f"Tab {i + 1} keeps every pane in place")

    def new_tab(tiled):
        t.open_tabs(len(t.order()) + 1)
        tab = t.state()["tab"]
        expected[tab] = tiled
        t.check(t.tab_layout()["enabled"] == tiled, f"The new tab {'tiles' if tiled else 'floats'}, as the default says")
        t.split(t.state()["pane"])
        settle()
        t.check(t.tab_layout()["enabled"] == tiled, "Adding a pane keeps that mode")
        if tiled:
            t.check_tiles(*t.tab_panes())
        return tab

    def toggle(tab):
        t.set_tiling(not expected[tab])
        expected[tab] = not expected[tab]

    def default(on):
        """`[tiling] enabled` in client.toml is GPUI's only setting for later tabs."""
        t.relaunch(f"[tiling]\nenabled = {str(on).lower()}\n")
        t.wait(lambda: t.state()["layout"]["layout"]["default_enabled"] == on, f"New tabs will {'tile' if on else 'float'}")

    t.say("Prepare two tabs with different splits")
    for i, tab in enumerate(t.order()):
        go(i)
        t.set_physics(False)
        first = t.state()["pane"]
        t.run(f"echo space-{i}-$((1+1))", first, f"space-{i}-2")
        second = t.split(first, "split_down" if i else "split_right")
        t.run(f"echo second-{i}-$((1+1))", second, f"second-{i}-2")
        settle()
        x, y, w, h = t.rect(first)
        start = (x + w / 2, y + h + 4) if i else (x + w + 4, y + h / 2)
        t.drag(start, (start[0], start[1] - 90) if i else (start[0] + 100, start[1]))
        layouts[tab], expected[tab] = rects(), True
        moved = layouts[tab][first][3] < h - 60 if i else layouts[tab][first][2] > w + 60
        t.check(moved, "Dragging the divider resizes the tiles")
        pids.update({p: t.pid(p) for p in t.tab_panes()})
    alpha, beta = t.order()

    t.say("Toggle each tab by itself")
    for tab in (alpha, beta, alpha, alpha, beta, alpha, beta):
        go(t.order().index(tab))
        toggle(tab)
        settle()
        if tab == alpha and not expected[tab]:
            pane = t.state()["pane"]
            before = t.rect(pane)
            grab = t.find(f"pane-header-{pane}").at(.2)
            t.drag(grab, (grab[0] + 45, grab[1] + 35))
            t.check(rects()[pane] != before, "A floating pane can be moved")
        layouts[tab] = rects()
        verify()
    t.shot("mixed-tabs")

    t.say("Change the default for later tabs")
    default(False)
    verify()
    default(True)
    verify()
    third = new_tab(True)
    toggle(third)
    new_tab(True)
    default(False)
    new = new_tab(False)
    toggle(new)
    new_tab(False)
    t.say("Everything is still as it was left")
    verify()
    for pane, pid in pids.items():
        t.check(t.pid(pane) == pid, f"t{pane} keeps its shell")
    for i, tab in enumerate((alpha, beta)):
        go(t.order().index(tab))
        for pane in t.tab_panes():
            others = [t.find(f"pane-{p}").bounds for p in t.tab_panes() if p != pane]
            spots = [t.find(f"terminal-surface-{pane}").at(x, y) for x in (.02, .5, .98) for y in (.03, .5, .97)]
            t.click(next(s for s in spots if not any(x <= s[0] <= x + w and y <= s[1] <= y + h for x, y, w, h in others)))
            t.wait(lambda: t.state()["pane"] == pane, "The pane has the keyboard", quiet=True)
            t.run(f"echo alive-{pane}-$((1+1))", pane, f"alive-{pane}-2")
    t.shot("end")
