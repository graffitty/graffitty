"""Two opaque floating panes jointly hide a completed agent."""
import time

from _graph import Graph

SETUP = {"client": '[effects]\nprofile = "off"\n[world]\npath = "flat-2d"\n'}


def play(t):
    graph, agent = Graph(t), t.state()["pane"]
    # Cache the pane token before it becomes impossible to click.
    graph.ask(agent, "graph.list")
    left = t.split(agent)
    right = t.split(left)
    t.set_physics(False)
    t.set_tiling(False)
    t.place(agent, 0, 0, 800, 400)
    t.place(left, -50, -50, 500, 500)
    t.place(right, 400, -50, 500, 500)
    t.action("Overview")
    t.settle()

    def seen():
        rows = (a for s in t.state()["sessions"] for a in s.get("agents") or [])
        return next(((a.get("attention") or {}).get("seen") for a in rows if a["pane"] == agent), None)

    for event in ("SessionStart", "UserPromptSubmit", "Stop"):
        graph.ask(agent, "agent.event", {"provider": "pi", "event": event,
                  "session_id": "covered", "prompt": "fixture", "integrated": True})
    t.wait(lambda: seen() is False, "The covered agent finishes unread")
    time.sleep(1.4)
    t.shot("covered")
    t.need(seen() is False, "The union of two higher panes prevents a read receipt")
    t.place(right, 470, -50, 500, 500)
    t.wait(lambda: seen() is True, "Exposing a strip marks the same turn read")
    t.shot("exposed")
