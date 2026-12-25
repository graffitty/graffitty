import time

from _merge import content, two_floating_panes

SETUP = {"client": '[effects]\nprofile = "off"\n[tiling]\nenabled = false\n'}


def play(t):
    bravo = two_floating_panes(t)
    alpha, charlie = t.order()

    def lefts(tab, seconds=.6):
        """Where the tab's slot starts, frame by frame."""
        seen, until = [], time.monotonic() + seconds
        while time.monotonic() < until or "tabs" in t.state()["moving"]:
            for e in t.elements(f"tab-slot-{tab}"):
                seen.append(e.bounds[0])
            if time.monotonic() > until + 5:
                t.need(False, "The strip comes to rest")
        return seen

    between = lambda seen, a, b: len({round(v, 1) for v in seen if min(a, b) + 2 < v < max(a, b) - 2})

    t.say("Carry BRAVO's pane over the gap between two tabs")
    first, last = t.find(f"tab-slot-{alpha}").bounds, t.find(f"tab-slot-{charlie}").bounds
    stride = last[0] - first[0]
    t.move(t.find(f"pane-header-{bravo}").at(.2))
    t.press()
    t.move(content(t, .3, .3), seconds=.4)
    t.move((first[0] + first[2], first[1] + first[3] / 2), seconds=.05)
    seen = lefts(charlie)
    t.check(between(seen, last[0], last[0] + stride) >= 2, f"CHARLIE slides right through several places {sorted(set(map(round, seen)))}")
    t.check(abs(seen[-1] - last[0] - stride) < 1, "It makes room for one whole tab")
    t.shot("room")
    t.move(content(t, .3, .3), seconds=.05)
    seen = lefts(charlie)
    t.check(between(seen, last[0], last[0] + stride) >= 2 and abs(seen[-1] - last[0]) < 1, "The drag leaves: it slides back")
    t.release()
    t.settle()

    t.say("Drag ALPHA's tab off the bar and back")
    grip, away = t.find(f"tab-{alpha}").at(.3), content(t, .5, .6)
    t.move(grip)
    t.press()
    t.move((grip[0] + 12, grip[1]), seconds=.1)
    t.move(away, seconds=.05)
    seen = lefts(charlie)
    t.check(between(seen, first[0], last[0]) >= 2 and abs(seen[-1] - first[0]) < 1, f"CHARLIE slides into its slot {sorted(set(map(round, seen)))}")
    t.shot("slot-closed")
    t.move(grip, seconds=.05)
    seen = lefts(charlie)
    t.check(between(seen, first[0], last[0]) >= 2 and abs(seen[-1] - last[0]) < 1, "Back on the bar, it makes room again")
    t.move(away, seconds=.05)
    lefts(charlie)
    t.say("Release it there: it becomes a window")
    t.release()
    seen, until = [], time.monotonic() + 15
    while alpha in t.order() or "tabs" in t.state()["moving"]:
        seen += [e.bounds[0] for e in t.elements(f"tab-slot-{charlie}")]
        if time.monotonic() > until:
            t.need(False, "ALPHA leaves this window")
    t.check(max(seen or [first[0]]) < first[0] + 2, "Its slot never opens again")
    t.settle()

    t.say("Close tabs with long titles")
    title = "A long title which cannot fit inside of its tab at all"
    t.ask("activate")  # The torn-off window has the keyboard.
    t.ask("resize", width=2000, height=800)  # Room for whole tabs: plus follows the closing one.
    t.open_tabs(6)
    for tab in t.order():
        t.gft("tab", "rename", "--tab-id", str(tab), title)
    t.wait(lambda: set(t.titles()) == {title}, "Every tab has a long title", quiet=True)
    t.move(content(t, .5, .5))
    alike = []
    # The motion is short: each close may give a picture halfway.
    while len(t.order()) > 1 and len(alike) < 2:
        if t.state()["tab"] != t.order()[-1]:  # Clicking the selected tab would arm the prefix.
            t.select_tab(len(t.order()) - 1)
        t.settle()
        x, y, w, h = t.find(f"tab-slot-{t.order()[-1]}").bounds
        # The label's start: it stays in place while the slot shrinks from the right.
        label = lambda picture: list(t.pixels(picture, (x + 6, y + 6, 50, h - 12)).convert("L").point(lambda v: 255 * (v > 120)).getdata())
        plus = lambda: t.find("new").bounds[0]
        before, left = label(t.capture()), len(t.order()) - 1
        t.need(sum(map(bool, before)) > 40, "The label is legible")
        t.keys("cmd+w")
        until = time.monotonic() + 5
        while plus() > x + w and time.monotonic() < until:
            pass
        picture = t.capture()
        if plus() > x + 64:  # Still wider than the compared part.
            alike.append(sum(p == q for p, q in zip(before, label(picture))) / len(before))
        t.wait(lambda: len(t.order()) == left, "The tab is gone", quiet=True)
    t.need(alike, "A picture shows a closing tab")
    t.check(min(alike) > .93, f"Its label stays as it was ({min(alike):.2f})")
