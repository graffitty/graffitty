import re

from harness import number


def apart(a, b):
    return a[0] + a[2] <= b[0] or b[0] + b[2] <= a[0] or a[1] + a[3] <= b[1] or b[1] + b[3] <= a[1]


def play(t):
    t.open_bistro()
    t.set_physics(False)
    first = t.state()["pane"]
    second = t.split(first)
    third = t.split(second)
    panes = [first, second, third]
    t.settle(40)
    pids, rects = [t.pid(p) for p in panes], [t.rect(p) for p in panes]
    t.shot("full-size")

    def strips():
        """The strips in view, by pane. Their boxes start below the tab bar."""
        state = t.state()
        return {number(s["pane"]): {**s, "box": [s["box"][0], s["box"][1] + state["area"][1], *s["box"][2:]]}
                for s in state["strips"] if s["alpha"] > .5}

    def buttons(pane):
        t.move(t.find(f"pane-header-{pane}").at(.3))
        return {name for name, _ in t.state()["hits"]["headers"].get(f"pane-header-{pane}", [])}

    def boxes():
        """The panes on the flat sheet, where the strips' boxes are too."""
        found = []
        for pane in panes:
            x, y, w, h = t.rect(pane)
            (left, top), (right, bottom) = t.on_sheet(x, y), t.on_sheet(x + w, y + h)
            found.append((left, top, right - left, bottom - top))
        return found

    t.check(not strips() and "split_right" in buttons(first), "At full size there are title buttons and no strips")
    t.say("Zoom out: the strips replace the title bar's buttons")
    x, y, w, h = t.state()["area"]
    middle = x + w / 2, y + h / 2
    t.move(middle)
    t.pinch(.4)
    t.settle(40)
    t.wait(lambda: set(strips()) == set(panes) and all(re.search(r"\d+%.*\d[MG]", s["text"]) for s in strips().values()), "Each pane shows its use", 20)
    shown, places = strips(), boxes()
    for n, pane in enumerate(panes):
        strip = shown[pane]
        t.check(re.search(rf"\bt{pane}\b", strip["text"]), f"Pane {n + 1}'s strip names it ({strip['text']})")
        t.check(all(apart(strip["box"], box) for box in places), "It covers no pane")
        t.check(all(apart(strip["box"], other["box"]) for key, other in shown.items() if key != pane), "It covers no other strip")
        t.check("split_right" not in buttons(pane), "The small buttons are gone")
    t.shot("overview")

    t.say("Pan the panes to the top edge")
    t.move(middle)
    t.pan(0, -(places[0][1] - y) + 4)
    t.settle(40)
    t.soon(lambda: len(strips()) == 3 and all(apart(s["box"], box) for s in strips().values() for box in boxes()), "The strips move beside and below, and cover no pane", 5)
    shown = strips()
    t.check(all(s["box"][1] >= y - 1 and s["box"][0] >= x - 1 for s in shown.values()), "They stay in view")
    t.shot("at-the-top")
    t.pan(0, places[0][3] / 2)
    t.settle(40)

    t.say("A busy shell shows in its own strip")
    use = lambda pane: int((re.search(r"(\d+)%", strips().get(pane, {"text": ""})["text"]) or [0, "0"])[1])
    t.click(t.find(f"pane-header-{first}").at(.3))
    t.type("while :; do :; done", enter=True)
    # A share of the whole computer: at most one core of many.
    t.wait(lambda: use(first) >= 3, "Its CPU use rises", 25)
    t.check(use(second) <= 1 and use(third) <= 1, "The others stay idle")
    t.keys("ctrl+c")
    t.settle(40)
    t.say("Zoom in and out again")
    t.move(middle)
    t.pinch(2.5)
    t.settle(40)
    t.check(not strips(), "Zooming in hides the strips")
    t.check([t.pid(p) for p in panes] == pids and [t.rect(p) for p in panes] == rects, "Shells and sizes are kept")
    t.pinch(.4)
    t.settle(40)
    t.wait(lambda: set(strips()) == set(panes), "They come back")
