from _touch import TOUCH, Finger, middle, new_tab, released, split, tap_tab

SETUP = TOUCH


def play(t):
    original, source = t.state()["pane"], t.state()["tab"]
    moved = split(t, original)
    target, sole_tab = new_tab(t), new_tab(t)
    tap_tab(t, source)
    t.say("Hold a pane over another tab until it opens, then drop it inside")
    finger = Finger(t, t.find(f"pane-header-{moved}").at(.3)).to(t.find(f"tab-{target}").at(.5), .5)
    t.wait(lambda: t.state()["tab"] == target, "Holding a dragged pane over another tab opens it", 3)
    finger.to(middle(t), .5)
    t.shot("move-preview")
    finger.lift()
    t.wait(lambda: moved in t.tab_panes(target), "Releasing moves the pane into the other tab")
    t.settle()
    t.check(len(t.order()) == 3 and len(t.state()["metadata"]) == 4, "Moving a pane creates no tab and keeps every terminal")

    t.say("A tab's only pane, dropped on the tab bar, stays put")
    tap_tab(t, sole_tab)
    sole = t.tab_panes()[0]
    before = t.shot("sole-before")
    last = t.find(f"tab-{t.order()[-1]}")
    end = last.bounds[0] + last.bounds[2] * 1.2, last.at()[1]
    finger = Finger(t, t.find(f"pane-header-{sole}").at(.3)).to(end, .5)
    slots = [e.name for e in t.elements() if e.name.startswith("tab-slot-")]
    after = t.shot("sole-held")
    scale = before.width / t.state()["size"][0]
    width = t.state()["size"][0]
    # Past the last tab, or what a narrow bar shows of that.
    strip = tuple(int(v * scale) for v in (min(last.bounds[0] + last.bounds[2] + 60, width - 40), 4, width, 38))
    t.check(len(slots) == 3 and before.crop(strip).tobytes() == after.crop(strip).tobytes(),
            "The tab bar offers no new tab for it")
    finger.lift()
    t.settle()
    t.check(len(t.order()) == 3 and t.tab_panes(sole_tab) == [sole], "The tab and its pane are unchanged")

    t.say("Tabs still reorder")
    a, b, c = t.order()
    Finger(t, t.find(f"tab-{a}").at(.4)).to(t.find(f"tab-{c}").at(.9), .5).lift()
    t.wait(lambda: t.order() == [b, c, a], "A tab drag still reorders after the pane drags")
    t.settle()
    t.say("A tab dropped onto its own content moves nothing")
    active, windows = t.state()["tab"], len(t.windows())
    before = t.shot("own-content-before")
    finger = Finger(t, t.find(f"tab-{active}").at(.4)).to(middle(t), .5)
    after = t.shot("own-content")
    t.check(t.has("tab-drag-label"), "The tab's name follows above the finger")
    left, top, wide, high = t.find("tab-drag-label").bounds
    scale = after.width / t.state()["size"][0]
    # A phone's picture starts at the edge of the screen, above the app's own origin.
    x, y = getattr(t, "insets", (0, 0))[:2]
    box = [round(n * scale + o) for n, o in ((left - 30, x), (top - 30, y), (left + wide + 30, x), (top + high + 30, y))]
    for picture in (before, after):
        picture.paste((0, 0, 0), box)
    content = lambda p: p.crop((p.width // 8, p.height // 4, p.width, p.height * 7 // 8)).tobytes()
    t.check(content(after) == content(before) and len(t.windows()) == windows, "No drop or new-window preview is shown")
    finger.lift()
    t.settle()
    t.check(len(t.order()) == 3 and len(t.windows()) == windows and t.state()["tab"] == active, "It creates no tab or window")

    tap_tab(t, target)
    if t.state()["pane"] != moved:
        t.tap(t.find(f"pane-header-{moved}").at(.3))
        t.wait(lambda: t.state()["pane"] == moved, "Tapping the moved pane focuses it")
    t.run("printf 'MOVED_%s\\n' ALIVE", moved, "MOVED_ALIVE")
    t.say("Choose a tab while another one is being created")
    # Both taps land before the server can confirm the first, as on a slow connection.
    taps = [t.find("new").at(), t.find(f"tab-{source}").at(.3)]
    t.send(*(dict(type="touch", id=1, phase=phase, x=x, y=y) for x, y in taps for phase in ("started", "ended")))
    t.wait(lambda: len(t.order()) == 4, "The new tab arrives")
    t.settle()
    t.check(t.state()["tab"] == source, "The new tab does not take the selection back")
    released(t, original)
