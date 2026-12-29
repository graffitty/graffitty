import time


def play(t):
    # A closing tab's own slot has no element name, so its place is read from
    # the gap it keeps between its neighbours and the plus button.
    def bar():
        found = {e.name: e.bounds for e in t.elements() if e.shown}
        return {"tabs": {int(n[9:]): b for n, b in found.items() if n.startswith("tab-slot-")}, "plus": found["new"][0], "at": time.monotonic()}

    def watch(ready):
        """Every frame's bounds until the strip rests after `ready()`."""
        frames, since, done = [], time.monotonic(), False
        while time.monotonic() - since < .3 or not done:
            frames.append(bar())
            if len(frames) % 4:  # Mostly look at the strip: the motion is short, and each question takes time.
                continue
            done = ready() or done
            if not done or "tabs" in t.state()["moving"]:
                since = time.monotonic()
                if len(frames) > 5000:
                    t.need(False, "The strip comes to rest")
        return frames

    def close(tab):
        t.move(t.find(f"tab-{tab}").at(.3))
        t.move(t.find(f"close-tab-{tab}"))
        t.click(t.find(f"close-tab-{tab}"))

    def fit(width):
        """Size the window so that every tab is `width` wide."""
        t.ask("resize", width=len(t.order()) * (width + 3) + 161, height=800)
        t.wait(lambda: abs(bar()["tabs"][t.order()[0]][2] - min(width, 240)) < 1, f"Tabs are {width} pt wide", 5, quiet=True)
        t.settle()

    ink = lambda picture: sum(picture.histogram()[150:])  # Bright text and icons.
    width = lambda tab: bar()["tabs"][tab][2]
    widths = lambda frames, tab: [f["tabs"][tab][2] for f in frames if tab in f["tabs"]]
    between = lambda values, a, b: len({round(v, 1) for v in values if min(a, b) + .2 < v < max(a, b) - .2})

    def smooth(frames, tab, start, finish):
        """One way from start to finish, with no jump of over 60% between two frames."""
        seen = [(f["at"], f["tabs"][tab][2]) for f in frames]
        steps = list(zip([(seen[0][0], start), *seen], seen))
        return (all((abs(b - a) <= abs(finish - start) * .6 or late - early > .06) and (b - a) * (finish - start) >= -.6
                    for (early, a), (late, b) in steps) and abs(seen[-1][1] - finish) < .6)

    def apart(frames, before, after):
        both = [f["tabs"] for f in frames if before in f["tabs"] and after in f["tabs"]]
        return both and all(f[after][0] >= f[before][0] + f[before][2] + 2.4 for f in both)

    t.gft("tab", "list")  # Speak from the first tab, which stays open.
    t.say("With room, the new tab opens entirely to the right")
    first = t.order()[0]
    rest = bar()["tabs"][first]
    t.click("new")
    frames = watch(lambda: len(t.order()) == 2)
    second = t.order()[1]
    t.check(len(t.order()) == 2, "Plus adds a second tab")
    t.check(apart(frames, first, second), "The new tab never overlaps the first or its close button")
    t.check(all(f["tabs"][first] == rest for f in frames), "The first tab stays fixed")
    t.check(all(f["plus"] >= f["tabs"][second][0] + f["tabs"][second][2] for f in frames if second in f["tabs"]), "Plus stays right of the new tab")
    t.check(between(widths(frames, second), 16, 240) >= 3, "The new tab grows through several widths")

    t.say("Closing stays outside the first tab and remains visible as it shrinks")
    t.gft("tab", "rename", "--tab-id", str(second), "CLOSING")
    t.wait(lambda: t.titles()[1] == "CLOSING", "The second tab has a name", quiet=True)
    t.move(t.find(f"tab-{second}").at(.3))
    button = t.find(f"close-tab-{second}").at()
    t.move(button)
    t.press()
    t.move((button[0] - 40, button[1]))
    t.move(button)
    t.release()
    t.settle()
    t.need(second in t.order() and not t.state()["closing"], "Leaving the close button permanently disarms that press")
    wide = bar()
    close(second)
    names, end = [], rest[0] + rest[2]
    def closed():
        plus = bar()["plus"]
        if not names and plus < wide["plus"] - 30 and plus > end + 60:  # Halfway: its name is still beside the first tab.
            whole = t.capture()
            names.append(t.pixels(whole, (end + 3, 12, plus - end - 10, 24)).convert("L"))
        return len(t.order()) == 1
    frames = watch(closed)
    t.check(len(t.order()) == 1, "Closing removes only the second tab")
    t.check(all(f["tabs"][first] == rest for f in frames), "The first tab stays fixed")
    t.check(any(ink(picture) > 5 for picture in names), "Its name stays on it while it shrinks")
    end += 7
    plus = [f["plus"] for f in frames]
    t.check(between(plus, end, wide["plus"]) >= 3 and all(p >= end - 1 for p in plus), "The closing tab shrinks beside the first one, before plus")

    t.say("Add a tab to a crowded bar: it grows while its neighbours shrink")
    t.open_tabs(6)
    fit(110)
    t.move((400, 300))
    start, last = width(first), t.order()[-1]
    t.click("new")
    frames = watch(lambda: len(t.order()) == 7)
    t.need(len(t.order()) == 7, "Plus creates exactly one tab")
    added = t.order()[-1]
    t.check(apart(frames, last, added), "It stays outside the preceding tab")
    t.check(between(widths(frames, first), start, width(first)) >= 3, "Existing tabs shrink through several widths")
    t.check(smooth(frames, first, start, width(first)), "They never jump or turn back")
    t.check(between(widths(frames, added), 16, width(added)) >= 3, "The new tab grows through several widths")
    at = [f["tabs"][added][0] for f in frames if added in f["tabs"]]
    t.check(at[0] > at[-1] + 20, f"It opens toward the left ({at[0]:.0f} to {at[-1]:.0f})")
    t.check(len({round(b[2]) for b in bar()["tabs"].values()}) == 1, "Every tab ends equally wide")

    t.say("Close the last tab: it shrinks while the others grow")
    start, edge = width(first), bar()["tabs"][last]
    close(added)
    frames = watch(lambda: len(t.order()) == 6)
    t.check(len(t.order()) == 6 and added not in t.order(), "Closing removes exactly the last tab")
    t.check(between(widths(frames, first), start, width(first)) >= 3, "The others grow through several widths")
    t.check(smooth(frames, first, start, width(first)), "They never jump or turn back")
    now = bar()["tabs"][last]
    t.check(now[0] + now[2] > edge[0] + edge[2] + 20, "They expand from left to right")
    gaps = [f["plus"] - f["tabs"][last][0] - f["tabs"][last][2] for f in frames if added not in f["tabs"]]
    t.check(between(gaps, 7, start) >= 3 and min(gaps) >= 6.4 and abs(gaps[-1] - 7) < 1, "The closing tab stays beside them until it has shrunk away")

    t.say("Repeated mouse closes keep the next close button under the pointer")
    t.select_tab(1)
    start, target = width(first), t.find(f"close-tab-{t.order()[1]}").at()
    t.move(target)
    for left in (5, 4):
        t.press()
        t.release()
        t.wait(lambda: len(t.order()) == left, f"The pointer closes the next tab: {left} left", quiet=True)
        watch(lambda: True)
        t.check(len(t.order()) == left and abs(width(first) - start) < .6, f"One tab closes and the others keep their widths ({left} left)")
        t.move((target[0] + .5, target[1]))
        beneath = [e for e in t.elements("close-tab-%d" % t.order()[1])]
        t.check(beneath and abs(beneath[0].at()[0] - target[0]) < 1.5, "The next close button is under the pointer")
    strip = t.find("tab-strip").bounds
    foot = strip[1] + strip[3]

    def keeps(seconds):
        until = time.monotonic() + seconds
        while time.monotonic() < until:
            if abs(width(first) - start) > .6:
                return False
        return True
    t.move((target[0], foot + 25))
    t.check(keeps(.45), "Within 40 pt below the bar, the widths stay")
    t.move((target[0], foot + 65), seconds=.05)
    t.check(keeps(.1), "Farther away, they wait before growing")
    t.move(target, seconds=.05)
    t.check(keeps(.45), "Coming back in time cancels it")
    t.move((target[0], foot + 65), seconds=.05)
    left = time.monotonic()
    frames = []
    while time.monotonic() - left < 1 or "tabs" in t.state()["moving"]:
        frames.append(bar())
    t.check(width(first) > start + 10, "Leaving lets the tabs grow")
    t.check(between(widths(frames, first), start, width(first)) >= 3, "They grow through several widths")
    t.select_tab(1)
    start = width(first)
    t.keys("cmd+w")
    watch(lambda: len(t.order()) == 3)
    t.check(len(t.order()) == 3 and width(first) > start, "Closing with the keyboard widens the tabs at once")

    t.say("Add again during an unfinished animation")
    t.open_tabs(6)
    t.move((400, 300))
    fit(110)
    start = width(first)
    t.click("new")
    t.wait(lambda: len(t.order()) == 7, "The first one opens", quiet=True)
    seen = [bar()]
    t.check("tabs" in t.state()["moving"], "The second starts while the first still moves")
    t.keys("cmd+t")
    seen += watch(lambda: len(t.order()) == 8)
    t.check(len(t.order()) == 8, "Both tabs open")
    t.check(smooth(seen, first, widths(seen, first)[0], width(first)) and widths(seen, first)[0] <= start, "Widths continue from where they were")

    t.say("At full width, plus follows smoothly")
    fit(300)
    t.ask("resize", width=2600, height=800)
    t.wait(lambda: abs(width(first) - 240) < 1, "Tabs are at their widest", quiet=True)
    t.settle()
    start = bar()["plus"]
    t.click("new")
    frames = watch(lambda: len(t.order()) == 9)
    finish = bar()["plus"]
    t.check(finish > start + 100 and between([f["plus"] for f in frames], start, finish) >= 3, "Plus moves through several places")

    t.say("Crowded tabs keep their numbers")
    t.open_tabs(12)
    for tab in t.order():
        t.gft("tab", "rename", "--tab-id", str(tab), "Workspace with a long title")
    t.wait(lambda: set(t.titles()) == {"Workspace with a long title"}, "Every tab has a long title", quiet=True)
    t.select_tab(0)
    first, second = t.order()[:2]
    away = (300, 300)

    def look(tab, x=0., w=1.):
        """Bright ink in part of a tab: text and icons, without its hover fill."""
        left, top, wide, high = t.find(f"tab-slot-{tab}").bounds
        return t.pixels(t.capture(), (left + wide * x, top + 5, wide * w, high - 10)).convert("L").point(lambda v: 255 * (v > 150))

    fit(60)
    t.move(away)
    t.settle()
    t.check(t.has(f"close-tab-{first}") and ink(look(first, 0, .45)) > 20 and ink(look(first, .5, .5)) > 20, "With two slots, the active tab shows its number and close")
    t.shot("number-and-close")
    t.check(not t.has(f"close-tab-{second}"), "The next one shows its number only")
    t.move(t.find(f"tab-slot-{second}").at())
    t.wait(lambda: t.has(f"close-tab-{second}"), "Hovering it shows its close button")
    t.check(ink(look(second, 0, .45)) > 20, "It stays beside its number")
    t.gft("tab", "rename", "--tab-id", str(first), "A")
    t.wait(lambda: t.titles()[0] == "A", "One title has one letter", quiet=True)
    fit(33)
    t.move(away)
    t.settle()
    number, other = look(first), look(second)
    t.check(ink(number) > 10, "With one slot, a one-letter title still shows its number")
    t.shot("number-only")
    t.move(t.find(f"tab-slot-{first}").at(.04))
    t.settle()
    t.check(list(look(first).getdata()) == list(number.getdata()), "Hovering beside the active number keeps it")
    t.move(t.find(f"tab-slot-{first}").at())
    t.settle()
    left, top, wide, high = t.find(f"close-tab-{first}").bounds
    bright = lambda *box: ink(t.pixels(t.capture(), box).convert("L"))
    t.check(bright(left + 6, top + 6, 12, 12) > 20, "Hovering the active number shows close")
    t.check(bright(left - 4, top, 9, 24) == 0 and bright(left + 19, top, 5, 12) == 0, "Close replaces the number instead of joining it")
    t.shot("number-hover-close")
    t.move(t.find(f"tab-slot-{second}").at())
    t.settle()
    t.check(list(look(first).getdata()) == list(number.getdata()), "Leaving restores the active number")
    t.check(not t.has(f"close-tab-{second}") and list(look(second).getdata()) == list(other.getdata()), "Hovering an inactive number keeps it")
    t.press()
    t.release()
    t.wait(lambda: t.state()["tab"] == second, "Clicking it selects that tab")
    t.check(len(t.order()) == 12, "It closes nothing")
