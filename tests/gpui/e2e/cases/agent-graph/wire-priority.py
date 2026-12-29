"""A wire behind the user's next action must stay put."""
import time
from _graph import Graph

SETUP = {"client": '[effects]\nprofile = "off"\n[world]\npath = "flat-2d"\n'}


def play(t):
    graph, a = Graph(t), t.state()["pane"]
    b = t.split(a)
    graph.ask(a, "agent.event", {"provider": "adapter", "event": "SessionStart"})
    graph.ask(a, "agent.register", {
        "name": "Source",
        "inputs": [{"id": "in"}],
        "outputs": [{"id": "out", "name": "A descriptive output name that wraps into several lines in a narrow wire hint"}],
    })
    graph.node(b)
    t.type_into(b, "i=0; while [ $i -lt 80 ]; do i=$((i+1)); echo 'WIRE SELECTION WIRE SELECTION WIRE SELECTION'; done")
    t.wait(lambda: t.text(b).count("WIRE SELECTION") > 9, "The destination contains selectable text")
    t.need("result" in graph.connect(a, b, send=True), "The wire connects")
    t.settle()
    # Keep both terminal content and graph input active.
    t.move((600, 350))
    t.pinch(.5)
    t.settle()
    socket = graph.socket(b, "in")
    end = socket.at()
    left, top, width, height = t.find(f"terminal-surface-{b}").bounds
    sx, _, sw, _ = socket.bounds
    start = (left + 1, end[1])
    t.need(sx <= start[0] < min(sx + sw, left + width) and top <= start[1] < top + height,
           "Selection starts inside both the socket and the terminal")
    t.ask("clipboard", text="EMPTY")
    t.mods = ["shift"]
    t.drag(start, (left + 165, end[1] + 35))
    t.mods = []
    t.settle()
    t.need(len(graph.edges(a)) == 1, "Shift drag in the terminal keeps its connection")
    t.shot("selection")
    t.keys("cmd+c")
    t.need("WIRE SELECTION" in t.ask("clipboard")["text"], "The terminal actually selected text")
    t.set_physics(False)
    t.set_tiling(False)
    for pane, x in ((a, -1000), (b, 1200)):
        t.place(pane, x, 0, 640, 400)
    t.action("Overview")
    t.settle()
    end = graph.socket(b, "in").at()
    t.mods = ["shift"]
    t.drag((end[0] + 4, end[1]), (end[0] + 65, end[1] + 35))
    t.mods = []
    t.settle()
    t.need(len(graph.edges(a)) == 1, "Shift drag four points from the Overview socket keeps the wire")
    start, end = graph.socket(a, "out", True).at(), graph.socket(b, "in").at()
    x, y = graph.wire_near((start[0]+end[0])/2, min(start[1],end[1])-45, max(start[1],end[1])+45)
    t.move(x, y)
    t.wait(lambda: t.has("graph-edge-hint"), "Resting on a wire shows a hint")
    hx, hy, hw, hh = t.find("graph-edge-hint").bounds
    width, height = t.state()["size"]
    t.check(hx >= 0 and hy >= 0 and hx+hw <= width and hy+hh <= height, "The wrapped hint fits the window")
    t.shot("hint")
    t.send({"type": "exit", "x": x, "y": y})
    t.wait(lambda: not t.has("graph-edge-hint"), "Leaving the window clears hover without a move")
    t.move(x, y+24)
    t.move(x, y)
    t.send({"type": "exit", "x": x, "y": y})
    time.sleep(.75)
    t.check(not t.has("graph-edge-hint"), "An expired hover timer cannot revive the hint")
    for action in ("excursion", "key", "modified"):
        t.move(x,y)
        t.mods = ["shift"] if action == "modified" else []
        t.press()
        if action == "excursion":
            t.move(x,y+20)
            t.move(x,y)
        t.release()
        t.mods = []
        if action == "key":
            t.keys("escape")
        time.sleep(.75)
        t.check(not t.has("history-settings"), f"No delayed inspector after {action}")
    t.click((x, y))
    t.scroll(-1, lines=True)
    time.sleep(.8)
    t.need(not t.has("history-settings"), "A wheel event cancels the pending inspector")
    t.settle()
    start, end = graph.socket(a, "out", True).at(), graph.socket(b, "in").at()
    x, y = graph.wire_near((start[0]+end[0])/2, min(start[1],end[1])-45, max(start[1],end[1])+45)
    t.click((x,y))
    t.wait(lambda: t.has("history-settings"), "A stationary click still opens history")
    t.shot("history")
