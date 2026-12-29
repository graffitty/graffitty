"""Edit a wire with physical left and right button sequences, without an agent."""
from _graph import Graph

SETUP = {"macos_control_click": True, "client": '[effects]\nprofile = "off"\n[world]\npath = "flat-2d"\n'}


def play(t):
    graph, a = Graph(t), t.state()["pane"]
    b = t.split(a)
    graph.node(a, outputs=("one", "two"))
    graph.node(b)
    t.set_physics(False)
    t.set_tiling(False)
    for pane, x in ((a, -1000), (b, 1200)):
        t.place(pane, x, 0, 640, 400)
    t.need("result" in graph.connect(a, b, "one", send=True), "One wire connects the terminals")
    t.action("Overview")
    t.settle()
    output = lambda name: graph.socket(a, name, True).at()
    start, end = output("one"), graph.socket(b, "in").at()
    x, y = graph.wire_near((start[0] + end[0]) / 2, min(start[1], end[1]) - 45, max(start[1], end[1]) + 45)
    above, below = (x, y - 65), (x, y + 65)
    edges = lambda: graph.edges(a)
    dots = lambda: graph.visual()["reroutes"]
    one, two = (f"t{a}/{port}>t{b}/in" for port in ("one", "two"))
    title = t.find(f"pane-header-{a}").at(.3)
    terminal = t.find(f"terminal-surface-{a}").at()

    def stroke(button, *mods, origin=above, cancel=False):
        t.move(origin)
        t.mods = list(mods)
        t.press(button)
        t.mods = []  # Release the keys first.
        t.move(above)
        t.move(below)
        if cancel:
            def painted():
                pixels = t.pixels(t.capture().convert("RGB"), (x - 4, y - 52, 8, 30))
                return sum(r > 200 and r - g > 60 and abs(g - b) < 25 for r, g, b in pixels.get_flattened_data()) > 12
            t.wait(painted, "A red stroke lies over the canvas")
            t.shot("stroke")
            t.keys("escape")
            t.wait(lambda: not painted(), "Escape removes it before release")
        t.release()
        t.settle()

    def menu(at, prefix):
        visible = lambda: any(e.name.startswith(prefix) for e in t.elements())
        t.mods = ["ctrl"]
        t.click(at)
        t.mods = []
        t.wait(visible, f"Control-click opens {prefix}")
        t.keys("escape")
        t.wait(lambda: not visible(), "Escape closes the menu")
        t.settle()

    t.say("Start a Control-drag in a terminal, then cancel")
    view = t.state()["view"]
    stroke("left", "ctrl", origin=terminal, cancel=True)
    t.check(list(edges()) == [one] and t.state()["view"] == view, "The wire survives and the view stays still")
    menu((x, y), "wire-menu-")
    menu(title, "title-context-menu-")
    menu(t.find(f"tab-{t.state()['tab']}").at(.3), "title-context-menu-")

    t.say("Pause from the title and resume from the terminal")
    stroke("left", "ctrl", "alt", origin=title)
    t.wait(lambda: edges()[one]["muted"], "Control-Option pauses")
    t.shot("paused")
    stroke("right", "ctrl", "alt", origin=terminal)
    t.wait(lambda: not edges()[one]["muted"], "Control-Alt-right resumes")

    t.say("Insert a reroute and undo")
    stroke("right", "shift", origin=title)
    t.wait(lambda: len(dots()) == 1, "Shift-right adds a dot")
    t.shot("rerouted")
    menu(t.on_sheet(*next(iter(dots().values()))["position"]), "reroute-menu-")
    t.keys("cmd+z")
    t.wait(lambda: not dots(), "One undo removes it")
    t.settle()

    for button, key in (("left", "ctrl"), ("right", "alt"), ("right", "ctrl")):
        stroke(button, key)
        t.wait(lambda: not edges(), f"{key} with {button} cuts")
        t.shot(f"cut-{key}-{button}")
        t.keys("cmd+z")
        t.wait(lambda: list(edges()) == [one], "One undo restores the wire")
        t.settle()

    for old, new, key, wanted in (("one", "two", "ctrl", two), ("two", "one", "alt", one)):
        t.move(output(old))
        t.mods = [key]
        t.press()
        t.mods = []
        t.move(output(new))
        t.release()
        t.wait(lambda: list(edges()) == [wanted], f"{key} moves the output")
        t.settle()

    t.say("Cut two wires with one stroke")
    t.need("result" in graph.connect(a, b, "two", send=True), "Both outputs connect")
    t.wait(lambda: set(edges()) == {one, two}, "Two wires are present")
    t.settle()
    stroke("left", "ctrl")
    t.wait(lambda: not edges(), "Both wires disappear")
    t.keys("cmd+z")
    t.wait(lambda: set(edges()) == {one, two}, "One undo restores both")
    t.settle()
    t.shot("both-restored")

    for button in ("right", "middle"):
        before = t.state()["view"]
        t.drag(above, (x + 40, y - 65), button=button)
        t.settle()
        t.check(abs(t.state()["view"]["x"] - before["x"] - 40) < 6, f"Plain {button} drag pans")

    t.place(a, 120, 120, 640, 400)
    t.action("FitToMainView")
    t.settle()
    t.check(not t.has("graph-diagram"), "Main View gives presses to panes")
    menu(t.find(f"pane-header-{a}").at(.3), "title-context-menu-")
