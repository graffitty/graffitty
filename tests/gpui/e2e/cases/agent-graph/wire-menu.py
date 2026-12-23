"""The menu of a wire: pause and resume it, look at its queue, limit it and
remove it. Another wire stays as it is."""
import time

from _graph import Graph

SETUP = {"client": '[effects]\nprofile = "off"\n'}


def limits(t, graph, asker, edge):
    """Type a message limit and a stop time in the open Queue Inspector."""
    def settle():
        """The inspector is no workspace window: wait for the one it belongs to."""
        inspector, t.window = t.window, None
        t.settle()
        t.window = inspector

    def fill(field, text, button):
        t.click(field)
        t.keys("cmd+a")
        t.type(text)
        settle()
        t.click(button)

    def stop(row):
        rows = lambda: [e for e in t.elements() if e.name.startswith("history-choice-")]

        def opens():
            """The button is off until the server answers the last change."""
            if not rows():
                t.click("history-stop-mode")
                settle()
            return len(rows()) == 3
        t.wait(opens, "The ways to stop are listed", quiet=True)
        t.click(rows()[row])
        t.wait(lambda: not rows(), "One is chosen", quiet=True)
        settle()

    t.say("Type a message limit")
    if not t.has("limit"):
        t.click("history-settings")
        t.wait(lambda: t.has("limit"), "The connection settings open")
    limit = lambda: graph.ask(asker, "graph.list")["limits"]["run_messages"]
    before = limit()
    t.check(before != 37, f"New runs have another limit ({before})")
    fill("limit", "37", "history-apply-")
    t.wait(lambda: limit() == 37, "The server has the typed limit")
    fill("limit", "0", "history-apply-")
    settle()
    t.check(limit() == 37, "It cannot be set to nothing")
    t.shot("limit")

    t.say("Type how long the wire lives, then a date")
    t.check(not edge().get("stop_at"), "The wire has no stop time")
    stop(1)
    fill("stop-duration", "2h", "history-stop-apply-")
    t.wait(lambda: abs((edge().get("stop_at") or 0) - time.time() - 7200) < 20, "It stops two hours from now")
    stop(2)
    fill("stop-time", "2099-01-02 03:04", "history-stop-apply-")
    t.wait(lambda: edge().get("stop_at") == time.mktime((2099, 1, 2, 3, 4, 0, 0, 0, -1)), "It stops at that local time")
    t.shot("stop-time")
    stop(0)
    t.click("history-stop-apply-")
    t.wait(lambda: not edge().get("stop_at"), "It never stops again")


def play(t):
    graph, a = Graph(t), t.state()["pane"]
    b = t.split(a)
    c = t.split(b, "split_down")
    t.set_tiling(False)
    for pane in (a, b, c):
        graph.node(pane)
    t.set_physics(False)
    for pane, x, y in ((a, -1000, 0), (b, 1200, 0), (c, 1200, 900)):
        t.place(pane, x, y, 640, 400)
    for target in (b, c):
        t.need("error" not in graph.connect(a, target, asker=a, send=True), "The panes are connected")
    one, other = (f"t{a}/out>t{p}/in" for p in (b, c))
    edges = lambda: graph.edges(a)
    kept = edges()[other]
    t.action("FitToAllPanes")
    t.settle()
    start, end = graph.socket(a, "out", True).at(), graph.socket(b, "in").at()
    x = (start[0] + end[0]) / 2
    wire = graph.wire_near(x, min(start[1], end[1]) - 40, max(start[1], end[1]) + 40)
    rows = lambda: [e for e in t.elements() if e.name.startswith("wire-menu-")]

    def choose(row, message):
        t.click(wire, button="right")
        t.wait(lambda: len(rows()) > 2, "The wire's menu opens", quiet=True)
        t.click(rows()[row])
        t.wait(lambda: not rows(), message)

    t.say("Right-click the wire")
    t.click(wire, button="right")
    t.wait(rows, "Its menu opens")
    t.settle()
    t.shot("menu")
    t.keys("escape")
    t.wait(lambda: not rows(), "Escape closes it")
    t.check(edges().keys() == {one, other}, "Nothing changes")

    t.say("Pause it, then resume it")
    choose(1, "The menu closes")
    t.wait(lambda: edges()[one]["muted"], "The connection is paused")
    t.check(edges()[other] == kept, "The other one is not")
    choose(1, "The menu closes again")
    t.wait(lambda: not edges()[one]["muted"], "It runs again")

    t.say("Look at its queue")
    choose(0, "The menu closes for the queue")
    t.wait(lambda: t.has("queue-inspector") or len(t.windows()) > 1, "The Queue Inspector opens")
    t.shot("queue")
    if len(t.windows()) > 1:
        t.window = next(w["id"] for w in t.windows() if not w["desktop"])
    limits(t, graph, a, lambda: edges()[one])
    t.check(edges()[other] == kept, "The other wire has none of this")
    if t.window:
        t.keys("escape")
        t.window = next(w["id"] for w in t.windows() if w["desktop"])
    else:
        t.keys("escape")
    t.wait(lambda: not t.has("queue-inspector") and len(t.windows()) == 1, "Escape closes it")

    t.say("Remove it, undo and redo")
    choose(2, "The menu closes for good")
    t.wait(lambda: one not in edges(), "The connection is gone")
    t.check(edges()[other] == kept, "The other one keeps every setting")
    t.keys("cmd+z")
    t.wait(lambda: one in edges(), "Undo restores it")
    t.settle()
    t.keys("cmd+shift+z")
    t.wait(lambda: one not in edges(), "Redo removes it again")
    t.check(edges()[other] == kept, "The other one is still the same")

    t.say("Pan with the right button from a wire")
    t.keys("cmd+z")
    t.wait(lambda: one in edges(), "It is back", quiet=True)
    t.settle()
    before = t.state()["view"]
    t.pan(60, 40, wire)
    t.settle()
    now = t.state()["view"]
    t.check(abs(now["x"] - before["x"] - 60) < 6 and abs(now["y"] - before["y"] - 40) < 6, "The view follows the pointer")
    t.check(not rows(), "No menu opens")
