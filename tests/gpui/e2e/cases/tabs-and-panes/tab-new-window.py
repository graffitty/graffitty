import re


def play(t):
    t.labelled_tabs("ALPHA", "BRAVO", "CHARLIE")
    first = t.windows()[0]["id"]
    state = lambda window: t.ask("state", window=window)

    def titles(window):
        """The tabs its bar shows."""
        shown = [e[0][-1] for e in t.ask("elements", window=window)["elements"]]
        return [state(window)["titles"].get(n[4:]) for n in shown if re.fullmatch(r"tab-\d+", n)]

    others = lambda known: [w for w in t.windows() if w["id"] not in known and w["desktop"] and w["shown"]]
    sessions = [state(first)["workspace"]]
    x, y, w, h = t.state()["area"]

    def tear(name, known, to):
        """Drag a tab off the bar; the window it becomes follows the pointer."""
        t.window = first
        tab = next(n for n in t.order() if t.state()["titles"][str(n)] == name)
        t.move(t.find(f"tab-{tab}").at(.3))
        t.press()
        t.move((to[0] - 60, to[1]), seconds=1)
        carried = t.wait(lambda: others(known), f"A window with {name} follows the pointer")[0]
        t.move(to, seconds=.4)
        origin = next(n for n in t.windows() if n["id"] == first)["bounds"]
        def beneath():
            left, top, width, _ = others(known)[0]["bounds"]
            return left <= origin[0] + to[0] <= left + width and abs(origin[1] + to[1] - top - 25) < 25
        t.soon(beneath, "Its tab stays under the pointer")
        t.wait(lambda: titles(carried["id"]) == [name], f"{name} is selected in it", quiet=True)
        t.shot(f"{name.lower()}-carried")
        before = others(known)[0]
        t.release()
        t.wait(lambda: name not in titles(first), f"{name} leaves the first window", 15)
        t.settle()
        mine = others(known)
        t.need(len(mine) == 1 and mine[0]["id"] == carried["id"], f"The same window keeps {name}: no replacement")
        gap = max(abs(a - b) for a, b in zip(mine[0]["bounds"], before["bounds"]))
        t.check(gap <= 1, f"It stays where it was dropped (moved {gap:g} pt)")
        t.wait(lambda: state(mine[0]["id"])["ready"] and titles(mine[0]["id"]) == [name], f"It holds only {name}", 15)
        now, pane = state(mine[0]["id"]), next(p for p, pid in t.shells.items() if pid == before_pid[name])
        t.check(now["metadata"][str(pane)]["pid"] == before_pid[name], f"It is {name}'s same shell")
        t.check(re.fullmatch(r"\$\d+", now["workspace"]) and now["workspace"] not in sessions,
                f"Its window owns a new numbered session ({now['workspace']})")
        sessions.append(now["workspace"])
        return mine[0]["id"], pane

    before_pid = dict(zip(("ALPHA", "BRAVO", "CHARLIE"), t.shells.values()))
    t.say("Drag BRAVO's tab straight down into its own content and release")
    bravo, bravo_pane = tear("BRAVO", {first}, (x + w * .5, y + h * .55))
    t.check(titles(first) == ["ALPHA", "CHARLIE"], f"The first window keeps ALPHA and CHARLIE ({titles(first)})")
    t.say("Drag CHARLIE's tab out past every window's edge and release")
    mine = next(n for n in t.windows() if n["id"] == first)["bounds"]
    right = max(n["bounds"][0] + n["bounds"][2] for n in t.windows())
    charlie, charlie_pane = tear("CHARLIE", {first, bravo}, (right - mine[0] + 160, 200))
    t.check(titles(first) == ["ALPHA"], f"The first window keeps only ALPHA ({titles(first)})")
    t.check(len([n for n in t.windows() if n["desktop"]]) == 3, "Three windows exist")
    t.say("Type in each window: output appears only there")
    panes = {first: next(iter(t.shells)), bravo: bravo_pane, charlie: charlie_pane}
    for window, name in ((first, "ALPHA"), (bravo, "BRAVO"), (charlie, "CHARLIE")):
        t.window = window
        t.ask("activate")
        t.run(f"echo typed-{name.lower()}-$((1+1))", panes[window], f"typed-{name.lower()}-2")
    for window, pane in panes.items():
        text = t.link.ask("text", window=window, pane=pane, scrollback=False)["text"]
        t.check(len(re.findall(r"typed-\w+-2", text)) == 1, "Only its own output is in it")
    t.window = first
