import sys
import time
from pathlib import Path

from _touch import TOUCH, Finger, drag_a_wire, released

SETUP = TOUCH


def play(t):
    first = t.state()["pane"]
    second = drag_a_wire(t)
    sys.path.append(str(Path(__file__).parents[1] / "agent-graph"))
    from _graph import Graph
    graph = Graph(t)
    t.say("Start a wire from the half of the port that lies over the terminal")
    # An inner edge can be resized and never scrolls. The outer edge has only the port.
    last = max((first, second), key=lambda pane: t.rect(pane)[0])
    other = first if last == second else second
    x, y, w, h = graph.socket(last, "out", True).bounds
    pane = t.find(f"terminal-surface-{last}").bounds
    right = pane[0] + pane[2]
    t.need(x + 2 < right, f"The port reaches over the terminal ({x:.0f} to {x + w:.0f}, edge {right:.0f})")
    finger = Finger(t, (x + 2, y + h / 2))
    time.sleep(.13)
    end = graph.socket(other, "in").at()
    finger.by(0, 30).to((end[0], end[1] + 30), .4).to(end, .2).lift()
    t.wait(lambda: list(graph.edges(first)) == [f"t{last}/out>t{other}/in"], "The wire connects from there too")
    t.settle(30)
    released(t, first)
