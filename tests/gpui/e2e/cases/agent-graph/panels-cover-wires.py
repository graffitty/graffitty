"""A panel or dialog over a wire takes the pointer, at every zoom where wires can be edited: a click does not
reach the wire, and a wire let go over a panel is not connected.

GPUI only: it has no shared scenario."""
import sys
from pathlib import Path

from _graph import Graph

sys.path[:0] = [str(Path(__file__).parents[1] / name) for name in ("android-runtime", "android-simulated")]
from _dock import carry, panel, place, widen  # noqa: E402
from _touch import under  # noqa: E402

CLIENT = '[effects]\nprofile = "off"\n[terminal]\ncursor_blink = "off"\n'
SETUP = {"client": CLIENT, "args": ["--touch-controls"]}  # Then panels float inside the window.


def play(t):
    graph, a = Graph(t), t.state()["pane"]
    b = t.split(a)
    t.set_tiling(False)
    for pane in (a, b):
        graph.node(pane)
    t.set_physics(False)
    t.place(a, -1600, 0, 640, 400)
    t.place(b, 1800, 0, 640, 400)
    t.need("error" not in graph.connect(a, b, asker=a, send=True), "The panes are connected")
    name = f"t{a}/out>t{b}/in"
    menu = lambda: [e for e in t.elements() if e.name.startswith("wire-menu-") and e.shown]

    t.action("FitToAllPanes")
    t.settle()
    # Where the wire's ends are in the layout: zoomed in, they leave the window.
    ends = [under(t, graph.socket(a, "out", True).at()), under(t, graph.socket(b, "in").at())]

    def between(share):
        (x, y), (x2, y2) = (t.on_sheet(*end) for end in ends)
        return x + (x2 - x) * share, y + (y2 - y) * share

    def wire_at(x):
        """The wire's point at this place across the window."""
        (left, y), (right, _) = between(0), between(1)
        return graph.wire_near(x, y - 40, y + 40) if left < x < right else None

    def blocked(at, label):
        for button in ("left", "right"):
            t.click(at, button=button)
            t.settle()
            t.check(not menu(), f"{label}: a {button} click does not reach the wire")
        t.check(list(graph.edges(a)) == [name], f"{label}: the wire stays connected")

    if not t.has(f"dock-title-{panel(t, 'agents')}"):
        widen(t, 200)
    for zoom in (.25, .45, .85, 1.):
        t.action("FitToMainView")
        t.settle()
        width, height = t.state()["size"]
        left, top, w, h = t.state()["area"]
        t.move((left + w / 2, top + h / 2))
        if zoom != 1:
            t.pinch(zoom)
            t.settle()
        t.say(f"At {t.state()['view']['scale']:.2f}x")

        def bring(to):
            """Pan until the middle of the wire is at this place."""
            for _ in range(12):
                x, y = between(.5)
                dx, dy = to[0] - x, to[1] - y
                if abs(dx) + abs(dy) < 4:
                    return
                t.pan(max(-300, min(300, dx)), max(-150, min(150, dy)), start=(left + w * .5, top + h * .75))
                t.settle()
            t.need(False, "The wire can be brought there")

        bring((left + w / 2, top + h * .35))
        middle = wire_at(left + w / 2)
        if zoom == 1:
            t.click(middle, button="right")
            t.settle()
            t.check(not menu(), "At Main View size the wires are only drawn, and do not answer")
            break
        t.click(middle, button="right")
        t.wait(menu, "In the open, a right click opens the wire's menu")
        t.keys("escape")
        t.wait(lambda: not menu(), "It closes", quiet=True)

        t.say("Under a docked panel")
        x, y, pw, ph = place(t, "agents")[1:]
        bring((x + pw / 2, y + ph * .6))
        blocked(between(.5), "Docked")
        bring(middle)

        t.say("Under a floating panel")
        carry(t, "agents", (left + w / 2, middle[1] - 40))
        _, x, y, pw, ph = place(t, "agents")
        t.need(place(t, "agents")[0] == "floating" and x < middle[0] < x + pw and y + 30 < middle[1] < y + ph, "The floating panel covers the wire")
        blocked(middle, "Floating")
        t.shot(f"floating-{zoom}")

        t.say("Let a wire go over the panel")
        out = between(0)
        if out[0] > left + 10:
            t.drag(out, (middle[0], middle[1] + 30), seconds=.5)
            t.settle()
            t.check(list(graph.edges(a)) == [name] and "drag" not in t.state()["moving"], "Nothing is connected, and nothing is still held")
        t.say("Under a dialog")
        t.action("CloseTab")
        t.wait(lambda: t.has("close-dialog"), "A dialog opens", quiet=True)
        t.click((middle[0], t.find("close-dialog").bounds[1] - 12), button="right")
        t.check(not menu(), "The wire does not answer")
        t.keys("escape")
        t.wait(lambda: not t.has("close-dialog"), "It closes", quiet=True)
        carry(t, "agents", (6, top + 40))
        t.need(place(t, "agents")[0] == "docked", "The panel is docked again")
