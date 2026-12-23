from _graph import Graph, wire


def play(t):
    t.say("Setup: Source connects to Review and Check, spread out in Overview")
    source = t.state()["pane"]
    review = t.split(source)
    other = t.split(review, "split_down")
    graph, panes = Graph(t), (source, review, other)
    shells = [t.pid(pane) for pane in panes]
    for pane, name in zip(panes, ("Source", "Review", "Check")):
        graph.node(pane, ("receive",), ("send",), name)
    t.set_physics(False)
    t.set_tiling(False)
    for pane, x, y in ((source, -1000, 250), (review, 1200, -500), (other, 1200, 1000)):
        t.place(pane, x, y, 480, 320)
    t.action("Overview")
    t.settle()
    empty = {"routes": {}, "reroutes": {}}
    names = {pane: f"t{source}/send>t{pane}/receive" for pane in (review, other)}

    def join(target):
        reply = graph.connect(source, target, "send", "receive", send=True)
        t.need("result" in reply, "The wire connects")
        t.check((reply["result"]["from"], reply["result"]["to"]) == (f"t{source}", f"t{target}"), "Its ends are named by pane")
        t.wait(lambda: names[target] in graph.edges(source), "It is named by pane and port", quiet=True)
        t.settle()
        t.wait(lambda: painted(target), "The wire is painted")
        return names[target]

    def painted(target):
        """Wire pixels just left of the target's input."""
        x, y = graph.socket(target, "receive").at()
        area = t.pixels(t.capture(), (x - 60, y - 60, 52, 120))
        return sum(map(wire, area.get_flattened_data())) > 20

    def dots():
        return {name: tuple(dot["position"]) for name, dot in graph.visual()["reroutes"].items()}

    def add_dot(at, offset):
        """Double-click a wire, then drag the new dot away from it."""
        before = dots()
        t.double_click(at)
        t.wait(lambda: len(dots()) == len(before) + 1, "Double-clicking a wire adds a dot")
        t.settle()
        dot = next(name for name in dots() if name not in before)
        start, origin = t.on_sheet(*dots()[dot]), dots()[dot]
        t.drag(start, (start[0] + offset[0], start[1] + offset[1]))
        t.wait(lambda: dots()[dot] != origin, "The dot moves", quiet=True)
        t.settle()
        seen = t.on_sheet(*dots()[dot])
        t.check(max(abs(seen[i] - start[i] - offset[i]) for i in (0, 1)) < 3, "The dot stays where it was dropped")
        return dot

    def on_wire(target, share):
        """A painted point on the wire to `target`, `share` of the way there."""
        (x1, y1), (x2, y2) = graph.socket(source, "send", True).at(), graph.socket(target, "receive").at()
        return graph.wire_near(x1 + (x2 - x1) * share, min(y1, y2) - 20, max(y1, y2) + 20)

    def pull_off(target):
        """Drag the wire out of the input into empty space."""
        x, y = graph.socket(target, "receive").at()
        t.move((x, y))
        t.press()
        t.move((x - 55, y - 65), seconds=.4)
        t.release()
        t.wait(lambda: names[target] not in graph.edges(source), "Dropping the wire on empty space disconnects it")
        t.settle()
        t.wait(lambda: not painted(target), "The wire disappears", quiet=True)

    def nothing_left(places=()):
        t.wait(lambda: graph.visual() == empty, "No route or dot is left")
        t.settle()
        for place in places:
            t.click(place)
            t.move((place[0] + 12, place[1] + 9))
            t.settle()
        t.check(graph.visual() == empty and all(
            not any(map(wire, t.pixels(t.capture(), (x - 8, y - 8, 16, 16)).get_flattened_data())) for x, y in places),
            "Clicking where the dots were shows and selects nothing")

    t.say("Single connection: disconnecting removes both dots")
    key = join(review)
    add_dot(on_wire(review, .35), (-10, -70))
    add_dot(on_wire(review, .75), (20, 80))
    original, places = graph.visual(), [t.on_sheet(*spot) for spot in dots().values()]
    t.check(list(original["routes"]) == [key] and len(original["routes"][key]) == 2, "The wire runs through both dots")
    t.shot("two-dots")
    pull_off(review)
    nothing_left(places)
    t.shot("disconnected")
    t.say("Undo restores the same dots; redo removes them")
    t.keys("cmd+z")
    t.wait(lambda: key in graph.edges(source) and graph.visual() == original, "Undo restores the wire and both dots exactly")
    t.wait(lambda: painted(review), "The wire is painted again")
    t.shot("undone")
    t.keys("cmd+shift+z")
    t.wait(lambda: key not in graph.edges(source), "Redo disconnects again")
    nothing_left(places)
    join(review)
    t.check(graph.visual() == empty, "Reconnecting does not bring back old dots")
    pull_off(review)

    t.say("Shared branches: keep the dot still in use, remove the private one")
    key, other_key = join(review), join(other)
    t.settle()
    x, y = graph.socket(source, "send", True).at()
    t.move((x + 70, y - 110))
    t.mods = ["shift"]
    t.press("right")
    t.move((x + 70, y + 110), seconds=.5)
    t.release()
    t.mods = []
    t.wait(lambda: len(dots()) == 1, "Shift-right-dragging across both wires adds one dot")
    t.settle()
    shared = next(iter(dots()))
    t.check(graph.visual()["routes"] == {key: [shared], other_key: [shared]}, "Both wires share it")
    private = add_dot(on_wire(review, .65), (20, 60))
    t.check(graph.visual()["routes"] == {key: [shared, private], other_key: [shared]}, "The second dot belongs to Review's branch only")
    t.shot("shared")
    pull_off(review)
    t.wait(lambda: private not in dots(), "Review's own dot goes")
    t.check(graph.visual()["routes"] == {other_key: [shared]} and list(dots()) == [shared] and other_key in graph.edges(source) and painted(other),
            "The shared dot and Check's wire stay")
    t.shot("shared-remaining")
    before = graph.visual()
    pull_off(other)
    nothing_left()
    t.keys("cmd+z")
    t.wait(lambda: other_key in graph.edges(source) and graph.visual() == before, "Undo restores only the remaining route")
    t.keys("cmd+shift+z")
    t.wait(lambda: other_key not in graph.edges(source), "Redo disconnects it")
    nothing_left()

    t.say("Disconnecting from the command line also removes dots")
    key = join(review)
    dot = add_dot(on_wire(review, .5), (0, -65))
    place = t.on_sheet(*dots()[dot])
    t.gft("graph", "disconnect", "--from", f"t{source}", "--to", f"t{review}", "--from-port", "send", "--to-port", "receive")
    t.wait(lambda: key not in graph.edges(source), "The wire is gone")
    nothing_left([place])
    join(review)
    t.check(graph.visual() == empty, "Reconnecting at once does not bring the path back")
    pull_off(review)
    nothing_left()
    t.check([t.pid(pane) for pane in panes] == shells, "Every shell keeps running")
