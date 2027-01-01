"""The strips beside zoomed-out panes: title, CPU, memory and agent badge.
Ported from Windows replays: Windows itself is not covered.

The shared spec lets the pointer through a strip. GPUI differs on
purpose: a strip is a handle of its pane, so a click selects the pane and a
drag moves it."""
import re
import runpy
import signal
from pathlib import Path

from harness import address, number

Graph = runpy.run_path(str(Path(__file__).parents[1] / "agent-graph/_graph.py"))["Graph"]
SETUP = {"client": '[effects]\nprofile = "off"\n'}


def apart(a, b):
    return a[0] + a[2] <= b[0] or b[0] + b[2] <= a[0] or a[1] + a[3] <= b[1] or b[1] + b[3] <= a[1]


def play(t):
    t.set_physics(False)
    first = t.state()["pane"]
    second = t.split(first)
    panes, graph = [first, second], Graph(t)
    graph.node(first, ("in",), ("out",), "Status Adapter")
    pids = [t.pid(pane) for pane in panes]
    t.check(pids[0] != pids[1], "Each pane has its own shell")
    t.settle()

    def strips():
        state = t.state()
        return {number(s["pane"]): {**s, "box": [s["box"][0], s["box"][1] + state["area"][1], *s["box"][2:]]}
                for s in state["strips"] if s["alpha"] > .5}

    def boxes():
        found = {}
        for pane in panes:
            x, y, w, h = t.rect(pane)
            (left, top), (right, bottom) = t.on_sheet(x, y), t.on_sheet(x + w, y + h)
            found[pane] = left, top, right - left, bottom - top
        return found
    live = lambda pane: re.search(r"\d+%.*\d[MG]", strips().get(pane, {"text": ""})["text"])
    x, y, w, h = t.state()["area"]
    middle = x + w / 2, y + h / 2

    def overview(factor=.45):
        t.move(middle)
        t.pinch(factor)
        t.settle()

    def inspect(name):
        shown, places = strips(), boxes()
        if not t.check(set(shown) == set(panes), f"{name}: both panes have a strip"):
            return shown
        ports = [e.bounds for e in t.elements() if e.name.startswith("socket-") and e.shown]
        for index, pane in enumerate(panes, 1):
            strip = shown[pane]
            t.check(strip["text"].startswith(f".{index} ({address(pane)})"), f"{name}: the strip names its pane by place and ID ({strip['text']})")
            others = [s["box"] for key, s in shown.items() if key != pane]
            t.check(all(apart(strip["box"], box) for box in [*places.values(), *others]), f"{name}: it covers no pane and no other strip")
            t.check(all(apart(strip["box"], port) for port in ports), f"{name}: it covers no port")
        t.check(len(ports) >= 2, f"{name}: the adapter shows its ports ({len(ports)})")
        t.shot(name)
        return shown

    t.check(not strips(), "Main View has no strips")
    t.say("Zoom out")
    overview()
    t.wait(lambda: live(first) and live(second), "Both strips show the server's CPU and memory", 20)
    shown = inspect("overview")

    t.check("Status Adapter" in shown[first]["text"] and "Status Adapter" not in shown[second]["text"], "Only the adapter's strip has an agent badge")

    t.say("Click the strips, then pan and zoom a little")
    for pane in (first, second, first):
        box = strips()[pane]["box"]
        t.click((box[0] + box[2] / 2, box[1] + box[3] / 2))
        t.wait(lambda: t.state()["pane"] == pane, f"A click on t{pane}'s strip selects the pane")
        t.settle()
    old_boxes, old = boxes(), strips()
    t.pan(80, -30, middle)
    t.settle()
    new_boxes, new = boxes(), strips()
    for pane in panes:
        moved = [round(b - a) for a, b in zip(old_boxes[pane][:2], new_boxes[pane][:2])]
        way = [round(b - a) for a, b in zip(old[pane]["box"][:2], new[pane]["box"][:2])]
        t.check(moved == [80, -30] and max(abs(a - b) for a, b in zip(moved, way)) <= 2, f"The strip moves with its pane ({way}, {moved})")
        t.check(new[pane]["box"][2:] == old[pane]["box"][2:], "It keeps its readable size")
    t.move(middle)
    t.pinch(1.05)
    t.settle()
    inspect("panned")

    t.say("Zoom in past full size and pan to free space")
    t.action("FitToMainView")
    t.settle()
    t.move(middle)
    t.pinch(1.6)
    t.settle()
    t.check(t.state()["view"]["scale"] > 1.2 and not strips(), "Zoomed in on the panes, no strip has room")
    for _ in range(3):
        left, top, width, height = boxes()[second]
        t.pan(x + w * .45 - left - width, 0, middle)
        t.settle()
    shown, places = strips(), boxes()
    t.check(t.state()["view"]["scale"] > 1.2 and second in shown, "Beside free space, the zoomed-in pane has a strip")
    t.check(all(apart(s["box"], box) for s in shown.values() for box in places.values()), "It covers no pane")
    t.wait(lambda: live(second), "It shows the server's CPU and memory", 20)
    t.shot("zoomed-in")
    t.action("FitToMainView")
    t.settle()
    overview()

    t.say("Drag a strip")
    moved, stays = address(first), address(second)
    left, top, width, height = t.rect(first)
    t.set_tiling(False)
    t.place(first, left, top, width, height * .6)
    t.place(second, left + width + 20, top, width - 20, height * .6)
    t.settle()
    before, box = t.state()["rects"], strips()[first]["box"]
    grip = box[0] + box[2] / 2, box[1] + box[3] / 2
    aim = -330, 430  # Out of the Main View, which would fit the pane to itself.
    t.drag(grip, (grip[0] + aim[0], grip[1] + aim[1]))
    t.settle()
    now, scale = t.state()["rects"], t.state()["view"]["scale"]
    way = [(b - a) * scale for a, b in zip(before[moved][:2], now[moved][:2])]
    t.check(max(abs(a - b) for a, b in zip(way, aim)) < 3, f"Its pane moves as far as the pointer ({[round(n) for n in way]})")
    t.check(now[moved][2:] == before[moved][2:] and now[stays] == before[stays], "Its size and the other pane stay the same")
    t.shot("dragged")
    t.place(first, *before[moved])
    t.set_tiling(True)
    t.settle()

    t.say("When there is no strip")
    t.action("FitToMainView")
    t.settle()
    t.check(not strips(), "Main View hides the strips")
    overview()
    t.check(set(strips()) == set(panes), "Zooming out brings them back")
    for _ in range(4):
        t.pan(w * .8, 0, (x + w * .1, y + h * .9))
    t.settle()
    gone = [pane for pane, box in boxes().items() if box[0] > x + w]
    t.check(gone == panes, "Both panes are out of view")
    t.check(not strips(), "They leave no strip behind")
    t.action("FitToMainView")
    t.settle()
    overview()
    home = t.state()["tab"]
    t.keys("cmd+t")
    t.wait(lambda: t.state()["tab"] != home, "Another tab opens")
    t.settle()
    t.check(not set(strips()) & set(panes), "The first tab's strips are gone")
    t.select_tab(0)
    t.settle()
    if not strips():
        overview()
    t.wait(lambda: live(first) and live(second), "Back in the tab they show again", 20)

    t.say("The server stops answering")
    t.shot("live")
    server = t.server.process
    server.send_signal(signal.SIGSTOP)
    try:
        t.wait(lambda: all("—" in s["text"] and "%" not in s["text"] for s in strips().values()) and set(strips()) == set(panes),
               "Old numbers turn into dashes, never into zero", 30)
        t.shot("stale")
    finally:
        server.send_signal(signal.SIGCONT)
    t.wait(lambda: live(first) and live(second), "When it answers again, the numbers come back", 30)
    t.check([t.pid(pane) for pane in panes] == pids, "The shells are the same throughout")
