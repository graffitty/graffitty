from _graph import Carry, Graph


def play(t):
    t.say("Setup: ALPHA and CHARLIE connect to BRAVO; UNRELATED and TARGET stay apart")
    source, alpha = t.state()["tab"], t.state()["pane"]
    bravo = t.split(alpha)
    charlie = t.split(bravo, "split_down")
    unrelated = t.split(alpha, "split_down")
    graph, group = Graph(t), [alpha, bravo, charlie]
    names = dict(zip((alpha, bravo, charlie, unrelated), ("ALPHA", "BRAVO", "CHARLIE", "UNRELATED")))
    for pane, name in names.items():
        graph.node(pane, name=name)
    t.set_physics(False)
    t.set_tiling(False)
    for pane, spot in ((alpha, (-450, 240, 360, 240)), (bravo, (490, 140, 400, 260)), (charlie, (-340, 680, 380, 280)), (unrelated, (950, 450, 360, 240))):
        t.place(pane, *spot)
    t.keys("cmd+t")
    t.wait(lambda: len(t.order()) == 2 and t.state()["tab"] != source, "TARGET's tab opens")
    t.settle()
    destination, target = t.state()["tab"], t.state()["pane"]
    graph.node(target, name="TARGET")
    everyone = [*names, target]
    shells = [t.pid(pane) for pane in everyone]
    t.need("result" in graph.connect(alpha, bravo), "ALPHA connects to BRAVO")
    t.need("result" in graph.connect(charlie, bravo, muted=True), "CHARLIE's paused connection reaches BRAVO")
    edges = graph.edges(alpha)

    t.say("Connections across tabs are refused")
    for a, b in ((alpha, target), (target, alpha)):
        for muted in (False, True):
            reply = graph.connect(a, b, muted=muted, asker=alpha)
            t.check("one tab" in str(reply.get("error")), f"t{a} to t{b}{', paused,' if muted else ''} is refused, saying why")
    t.check(graph.edges(alpha) == edges, "The refused requests change no connection")

    t.say("Carry BRAVO, and so its group, into TARGET")
    t.check(t.tab_layout()["enabled"] and t.tab_layout()["physics"], "TARGET is tiled, with floating pane physics")
    t.action("Overview")
    t.settle()
    t.select_tab(t.order().index(source))
    t.settle()
    t.action("Overview")
    t.settle()
    t.shot("before")
    carry = Carry(t, bravo, group)
    carry.into(destination)
    carry.check("Preview in TARGET", wires=((alpha, "out", False), (charlie, "out", True)))
    t.check(f"t{unrelated}" not in t.state()["rects"], "UNRELATED is not carried")
    t.shot("preview")
    tile = t.rect(target)
    t.release()
    t.wait(lambda: set(t.tab_panes(destination)) == {*group, target}, "The connected panes join TARGET's tab")
    t.settle()
    t.shot("dropped")
    landed = t.rect(bravo)
    share = carry.outlined(landed)
    t.check(share > .9, f"BRAVO lands where the preview outlined it ({share:.0%} of its edge)")
    left, top = t.state()["area"][:2]
    for pane in (alpha, charlie):
        old, new = carry.before[pane], t.rect(pane)
        t.check(abs(new[2] - old[2]) < .1 and abs(new[3] - old[3]) < .1, f"{names[pane]} keeps its size")
        # It starts at its old distance from BRAVO, then yields to TARGET's tile as
        # far as its title bar stays in reach: 80 points of it, less 180 for buttons.
        planned = [landed[0] + old[0] - carry.before[bravo][0], landed[1] + old[1] - carry.before[bravo][1], old[2], old[3]]
        held = new[0] <= left + 80 - (new[2] - 180) + .1 and new[1] <= top + .1
        t.check(overlap(new, tile) == 0 or overlap(new, tile) < overlap(planned, tile) or held,
                f"{names[pane]} gives way to TARGET's tile" + (", as far as its title bar stays in reach" if held else ""))
    t.check(t.tab_panes(source) == [unrelated], "UNRELATED stays behind")
    t.check(graph.edges(alpha) == edges, "Both connections survive, the paused one still paused")
    t.check("error" in graph.connect(alpha, unrelated), "The moved group cannot connect back to UNRELATED")
    t.check([t.pid(pane) for pane in everyone] == shells, "Every pane keeps its shell")

    t.say("Drop the group on empty tab bar space: it gets its own tab")
    baseline = {pane: t.rect(pane) for pane in group}
    carry = Carry(t, bravo, group)
    end = t.find("new").at(1)
    t.move((end[0] + 90, end[1]), seconds=.8)
    t.wait(lambda: any(e.name.startswith("tab-slot-") for e in t.elements()), "The tab bar opens a place", quiet=True)
    # "Move connected group (3 panes)" is far wider than the title of any tab
    # here ("2: ~"). See placeholder.png for the words.
    t.soon(lambda: words(t) > 150, "The placeholder has the connected group's long title")
    t.shot("placeholder")
    t.release()
    t.wait(lambda: len(t.order()) == 3, "One new tab opens")
    t.settle()
    new = next(tab for tab in t.order() if tab not in (source, destination))
    t.check(set(t.tab_panes(new)) == set(group), "It has all three connected panes")
    t.check(same(t, baseline), f"They keep their positions and sizes ({ {p: t.rect(p) for p in group} }, before {baseline})")
    t.check(t.tab_panes(destination) == [target] and t.tab_panes(source) == [unrelated], "TARGET and UNRELATED stay behind")
    t.shot("new-tab")

    t.say("Start another move, then press Escape")
    baseline = {pane: t.rect(pane) for pane in group}
    carry = Carry(t, bravo, group)
    carry.into(source, .5)
    # Floating pane physics lets the group push each other on the way here.
    carry.check("Preview in the first tab", geometry=False)
    t.shot("cancel-preview")
    t.keys("escape")
    t.wait(lambda: "drag" not in t.state()["moving"], "Escape ends the drag")
    t.release()
    t.settle()
    t.select_tab(t.order().index(new))
    t.settle()
    t.check(set(t.tab_panes(new)) == set(group) and t.tab_panes(source) == [unrelated], "Every pane stays in its tab")
    t.check(same(t, baseline), "Positions and sizes are unchanged")
    t.check(graph.edges(alpha) == edges, "Both connections are unchanged")
    t.check([t.pid(pane) for pane in everyone] == shells, "No shell restarted")


def overlap(a, b):
    return max(0, min(a[0] + a[2], b[0] + b[2]) - max(a[0], b[0])) * max(0, min(a[1] + a[3], b[1] + b[3]) - max(a[1], b[1]))


def same(t, rects):
    return all(abs(a - b) < .5 for pane, rect in rects.items() for a, b in zip(t.rect(pane) or [1e9] * 4, rect))


def words(t):
    """How wide the title is on the place the tab bar opened."""
    slot = [e for e in t.elements() if e.name.startswith("tab-slot-")][-1].bounds
    end = slot[0] + slot[2], t.find("new").bounds[0]
    picture = t.capture().convert("L")
    scale = picture.width / t.state()["size"][0]
    bar = picture.crop([int(n * scale) for n in (end[0] + 6, 16, end[1] - 14, 34)])
    columns = [x for x in range(bar.width) if max(bar.crop((x, 0, x + 1, bar.height)).tobytes()) > 170]
    return (columns[-1] - columns[0]) / scale if columns else 0
