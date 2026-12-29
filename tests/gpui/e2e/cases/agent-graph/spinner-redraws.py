"""A running agent's icon turns without redrawing the window for each step."""
import time

from _graph import Graph

SETUP = {"client": '[effects]\nprofile = "off"\n[world]\npath = "flat-2d"\n[terminal]\ncursor_blink = "off"\n'}


def play(t):
    graph, agent = Graph(t), t.state()["pane"]
    graph.ask(agent, "graph.list")
    t.settle()

    def rate(seconds=3.):
        """Whole-window redraws a second."""
        first, began = t.state()["frames"], time.monotonic()
        time.sleep(seconds)
        return (t.state()["frames"] - first) / (time.monotonic() - began)

    t.wait(lambda: rate(1) < 1, "The window rests once it has started", seconds=20)
    t.say("The agent starts working")
    for event in ("SessionStart", "UserPromptSubmit"):
        graph.ask(agent, "agent.event", {"provider": "pi", "event": event,
                  "session_id": "spinner", "prompt": "fixture", "integrated": True})
    time.sleep(1)
    busy = rate()
    t.check(.3 < busy < 4, f"Its icon does not redraw the window at each step ({busy:.1f} a second)")

    def turned():
        """Two pictures of one drawn frame differ where the icon turned."""
        frames, before = t.state()["frames"], t.capture()
        time.sleep(.15)
        after = t.capture()
        width, height = t.state()["size"]
        return t.state()["frames"] == frames and t.changed(before, (0, 0, width, height), after) > 0

    t.wait(turned, "The icon turns inside one drawn frame", seconds=6)
    t.shot("running")
    graph.ask(agent, "agent.event", {"provider": "pi", "event": "Stop", "session_id": "spinner", "integrated": True})
    time.sleep(2)
    after = rate()
    t.check(after < 1, f"The window rests again when the agent stops ({after:.1f} a second)")
