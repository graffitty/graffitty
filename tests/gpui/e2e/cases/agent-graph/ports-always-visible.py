"""A graph node's ports are painted at every zoom, Main View included."""
from _graph import Graph


def play(t):
    t.say("Setup: two terminals side by side, both graph nodes")
    first = t.state()["pane"]
    second = t.split(first)
    graph = Graph(t)
    for pane in (first, second):
        graph.node(pane)
    t.settle(30)

    def painted():
        """Which sides of each pane have a port: a dot unlike the sheet around it."""
        t.settle(30)
        picture = t.capture().convert("RGB")
        density = picture.width / t.state()["size"][0]
        zoom = t.state()["view"]["scale"]
        boxes = {e.name: e.bounds for e in t.elements()}
        found = {}
        for pane in (first, second):
            x, y, width, height = boxes[f"pane-{pane}"]
            for side, at in (("in", x - 6 * zoom), ("out", x + width + 6 * zoom)):
                pixel = lambda dy: picture.getpixel((round(at * density), round((y + height / 2 + dy) * density)))
                found[f"t{pane} {side}"] = max(abs(a - b) for a, b in zip(pixel(0), pixel(24))) > 60
        return found

    t.shot("tiled-main-view")
    t.say("Spread the terminals out")
    t.set_physics(False)
    t.set_tiling(False)
    for pane, x in ((first, 100), (second, 700)):
        t.place(pane, x, 150, 420, 400)
    for action, name in (("Overview", "Overview"), ("FitToMainView", "Main View")):
        t.say(f"Look at the ports in {name}")
        t.action(action)
        t.settle(30)
        found = painted()
        t.shot(name.lower().replace(" ", "-"))
        t.check(all(found.values()), f"{name} shows every port ({found})")

    t.say("Connect them in Main View")
    graph.connect(first, second)
    t.wait(lambda: graph.edges(first), "The panes are connected")
    found = painted()
    t.shot("connected")
    t.check(all(found.values()), f"Both ends of the wire show a port ({found})")

    t.say("The terminals keep their clicks in Main View")
    t.check(not any(e.name.startswith("socket-") for e in t.elements()), "No port button lies over the terminals")
    t.set_tiling(True)
    t.settle(30)
    t.shot("tiled-connected")
