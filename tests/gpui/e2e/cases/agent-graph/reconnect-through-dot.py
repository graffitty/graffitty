"""Move each end of a wire that runs through a reroute dot: the dot stays in its
path. Its menu then removes the dot and keeps the connection."""
from _graph import Graph

SETUP = {"client": '[effects]\nprofile = "off"\n'}


def play(t):
    graph, a = Graph(t), t.state()["pane"]
    b = t.split(a)
    c = t.split(b, "split_down")
    t.set_tiling(False)
    graph.node(a, outputs=("one", "two"))
    for pane in (b, c):
        graph.node(pane)
    t.set_physics(False)
    for pane, x, y in ((a, -1000, 200), (b, 1200, -300), (c, 1200, 900)):
        t.place(pane, x, y, 640, 400)
    t.need("error" not in graph.connect(a, b, "one", send=True), "Two panes are connected")
    t.action("FitToAllPanes")
    t.settle()
    key = lambda output, target: f"t{a}/{output}>t{target}/in"
    edges, visual = lambda: graph.edges(a), graph.visual
    dots = lambda: {name: tuple(dot["position"]) for name, dot in visual()["reroutes"].items()}

    t.say("Put a dot on the wire and drag it clear")
    start, end = graph.socket(a, "one", True).at(), graph.socket(b, "in").at()
    t.double_click(graph.wire_near((start[0] + end[0]) / 2, min(start[1], end[1]) - 40, max(start[1], end[1]) + 40))
    t.wait(lambda: len(dots()) == 1, "Double-clicking the wire adds a dot")
    t.settle()
    dot, = dots()
    first = dots()[dot]
    x, y = t.on_sheet(*first)
    t.drag((x, y), (x - 20, y + 110))
    t.wait(lambda: dots()[dot] != first, "The dot moves", quiet=True)
    t.settle()
    place = dots()[dot]

    def runs(output, target, message):
        """The one connection runs through the dot, in the layout and on screen."""
        wanted = key(output, target)
        t.wait(lambda: list(edges()) == [wanted] and visual()["routes"] == {wanted: [dot]}, message)
        t.check(dots() == {dot: place} and edges()[wanted]["send"], "The dot stays where it was, and the wire still sends")
        t.settle()
        at = t.on_sheet(*place)
        t.move((at[0] + 200, at[1] + 200))
        for name, side in (("before", -40), ("after", 12)):
            graph.wire_near(at[0] + side, at[1] - 60, at[1] + 60)
            t.check(True, f"The wire is painted just {name} the dot")

    def move_output(old, new):
        t.mods = ["alt"]
        t.drag(graph.socket(a, old, True).at(), graph.socket(a, new, True).at())
        t.mods = []

    t.say("Alt-drag its start to the other output, and back")
    move_output("one", "two")
    runs("two", b, "It starts at the second output")
    t.shot("second-output")
    move_output("two", "one")
    runs("one", b, "It starts at the first output again")

    t.say("Drag its end to another pane, undo and redo")
    t.drag(graph.socket(b, "in").at(), graph.socket(c, "in").at())
    runs("one", c, "It ends at the other pane")
    t.shot("other-pane")
    t.keys("cmd+z")
    runs("one", b, "Undo brings its end back")
    t.keys("cmd+shift+z")
    runs("one", c, "Redo moves it again")

    t.say("Remove the dot from its menu")
    rows = lambda: [e for e in t.elements() if e.name.startswith("reroute-menu-")]
    before = edges()
    t.click(t.on_sheet(*place), button="right")
    t.wait(rows, "Right-clicking the dot opens its menu")
    t.settle()
    t.shot("menu")
    t.check(len(rows()) == 1 and not any(e.name.startswith("wire-menu-") for e in t.elements()), "It has one row, and the wire's menu stays closed")
    t.click(rows()[0])
    t.wait(lambda: not dots() and not any(visual()["routes"].values()), "The dot is gone")
    t.wait(lambda: not rows(), "The menu closes")
    t.check(edges() == before, "The connection is exactly the same")
    t.settle()
    x, y = t.on_sheet(*place)
    t.check(not t.has("reroute-menu") and len(set(t.pixels(t.capture(), (x - 4, y - 4, 8, 8)).get_flattened_data())) == 1, "Nothing is painted where the dot was")
    t.shot("removed")
    t.keys("cmd+z")
    runs("one", c, "Undo puts the dot back")
