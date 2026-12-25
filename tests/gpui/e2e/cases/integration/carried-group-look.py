"""Carry two connected panes to another window. Before the drop that window
draws them as they look at home: the wire keeps its colour, pattern and
arrowhead and ends on port sockets. It takes over the panes only at the drop.
Outside every window a preview carries them. Their own window shows them no more.

GPUI only: it has no shared scenario."""
import sys
from pathlib import Path

from _windows import Desk

sys.path.append(str(Path(__file__).parents[1] / "agent-graph"))
from _graph import Graph

from harness import address

SETUP = {"client": '[effects]\nprofile = "off"\n[terminal]\ncursor_blink = "off"\n'}


def amber(t, window):
    """What a window draws in the wire's colour, bright or behind a pane: its
    area in square points, and the most separate stretches of it in one row."""
    t.window = window
    picture = t.capture(draw=True).convert("RGB")
    scale = picture.width / next(w["bounds"][2] for w in t.windows() if w["id"] == window)
    pixels = picture.load()
    hits = {(x, y) for y in range(picture.height) for x in range(picture.width)
            if (c := pixels[x, y])[0] - c[2] > 40 and c[1] - c[2] > 15 and c[0] > c[1]}
    if not hits:
        return 0, 0
    rows = {}
    for x, y in hits:
        rows.setdefault(y, set()).add(x)
    stretches = max(sum(x - 1 not in row for x in row) for row in rows.values())
    return len(hits) / scale ** 2, stretches


def play(t):
    desk, graph = Desk(t), Graph(t)
    first, kept = t.windows()[0]["id"], t.state()["pane"]
    left = t.split(kept)
    right = t.split(left)
    for pane in (left, right):
        graph.node(pane, color="#ffaa28", line_style="dashed")
    # Back to the left: the wire runs below both panes, in sight zoomed out.
    graph.connect(right, left, read=True)
    t.wait(lambda: graph.edges(left), "The two panes are connected", quiet=True)
    t.settle()
    second = desk.new()
    for window, width, height in ((second, 1250, 800), (first, 760, 520)):
        desk.use(window)
        t.ask("resize", width=width, height=height)
        t.wait(lambda: t.state()["size"] == [width, height], "The window has its size", quiet=True)
        t.settle()
        t.action("Overview")
        t.settle()
    home, _ = amber(t, first)
    t.check(home > 20, f"The wire is drawn at home ({home:.0f} square points)")
    t.need(amber(t, second)[0] == 0, "The other window has none of it")
    own = desk.state(second)["pane"]

    t.say("Carry them over the other window")
    t.window = first
    # Zoomed out, a strip stands in for the title bar and is a handle too.
    strip = next(s["box"] for s in t.state()["strips"] if s["pane"] == address(left))
    t.move((strip[0] + 20, strip[1] + t.state()["area"][1] + 12))
    t.press()
    desk.point = x, y = desk.on_screen(first, t.at)
    ax, ay, aw, ah = desk.state(second)["area"]
    spots = [desk.on_screen(second, (ax + aw * i / 20, ay + ah * j / 20)) for i in range(4, 14) for j in range(5, 13)]
    wx, wy, wide, high = desk.windows()[first]
    there = next((s for s in spots if not (wx - 20 < s[0] < wx + wide + 20 and wy - 20 < s[1] < wy + high + 20)), None)
    t.need(there, "Some of the other window is in sight")
    desk.to(x + 40, y + 30, .3, follows=False)

    def gone_from_home():
        area, _ = amber(t, first)
        t.check(area == 0, f"Their own window draws no wire of theirs ({area:.0f} square points)")
        strips = {s["pane"] for s in desk.state(first)["strips"] if s["alpha"] > 0}
        t.check(strips == {address(kept)}, f"Nor their strips ({', '.join(sorted(strips))})")

    t.say("First outside every window")
    ox, oy, ow, oh = desk.windows()[second]
    desk.to(ox + ow + 80, oy + oh + 60, .6, follows=False)
    preview = t.wait(lambda: next((w["id"] for w in t.windows() if not w["desktop"]), None), "A preview follows the pointer", 5)
    t.wait(lambda: amber(t, preview)[0] > 20, "It shows the wire", 5)
    desk.shot("preview")
    gone_from_home()
    desk.shot("source-of-preview")

    t.say("Then over the other window")
    desk.to(*there, 1., follows=False)
    t.wait(lambda: amber(t, second)[0] > 20, "The other window shows the wire before the drop", 5)
    area, stretches = amber(t, second)
    t.check(stretches >= 3, f"It is dashed ({stretches} stretches in one row)")
    t.check(area > home * .3, f"With its sockets and arrowhead ({area:.0f} of {home:.0f} square points)")
    desk.shot("carried")
    gone_from_home()
    desk.shot("source")
    t.check(desk.state(second)["pane"] == own, "That window keeps its own pane in use")
    t.check(not {str(left), str(right)} & set(desk.state(second)["metadata"]), "It does not have the panes yet")

    t.say("Drop them")
    t.window = first
    t.release()
    t.wait(lambda: {left, right} <= {int(p) for p in desk.state(second)["metadata"]}, "Both panes move there", 15)
    desk.use(second)
    t.soon(lambda: amber(t, second)[0] > 20, "The wire is drawn after the drop")
    t.check(f"t{right}/out>t{left}/in" in graph.edges(left), "They are still connected")
    desk.shot("dropped")
