"""Command-] and Command-[ go through the agents in the Agents panel's order,
round and round, also with keys of your own.

GPUI only: it has no shared scenario. The agents are shells with a made-up identity."""
import re

from _graph import Graph

CLIENT = '[effects]\nprofile = "off"\n[terminal]\ncursor_blink = "off"\n'
OWN = CLIENT + '[bindings]\nNextAgent = ["Ctrl+Shift+J"]\nPreviousAgent = ["Ctrl+Shift+K"]\n'
SETUP = {"client": CLIENT}


def body(t):
    return next(p["hits"] for p in t.state()["hits"]["panels"].values() if p["name"] == "agents")


def listed(t):
    """The agents' panes from the top of the panel down."""
    rows = [(box[1], int(re.search(r"[/|]t(\d+)$", key)[1])) for key, box in body(t) if re.search(r"[/|]t\d+$", key)]
    return [pane for _, pane in sorted(rows)]


def walk(t, order, forward, back):
    for key, way, name in ((forward, 1, "Next"), (back, -1, "Previous")):
        for _ in range(len(order) + 1):  # Past the end, and around.
            at = order.index(t.state()["pane"])
            t.keys(key)
            want = order[(at + way) % len(order)]
            t.wait(lambda: t.state()["pane"] == want, f"{name} goes from t{order[at]} to t{want}", 5)


def play(t):
    graph, first = Graph(t), t.state()["pane"]
    second = t.split(first)
    # The first agent starts another: the panel lists that one below it.
    t.type_into(first, "true")
    known = t.tab_panes()
    t.gft("pane", "run", "--", "/bin/sh")
    t.wait(lambda: len(t.tab_panes()) == 3, "The first agent starts another", quiet=True)
    third = next(p for p in t.tab_panes() if p not in known)
    t.settle()
    for pane in (second, first, third):  # The last to report is on top.
        graph.ask(pane, "agent.event", {"provider": "claude", "event": "SessionStart", "session_id": f"made-up-{pane}"})
    agents = lambda: next(s for s in t.state()["sessions"] if s["id"] == t.state()["workspace"])["agents"]
    t.wait(lambda: len(agents()) == 3 and len(listed(t)) == 3, "The panel lists three agents")
    order = listed(t)
    t.need(sorted(order) == sorted((first, second, third)) and abs(order.index(third) - order.index(first)) == 1 and order.index(third) == 1, f"The started agent stands between the other two ({order})")
    t.shot("agents")
    walk(t, order, "cmd+]", "cmd+[")
    t.say("Keys of your own")
    t.relaunch(OWN)
    t.wait(lambda: len(agents()) == 3, "The agents are still listed", quiet=True)
    walk(t, order, "ctrl+shift+j", "ctrl+shift+k")
    at = t.state()["pane"]
    t.keys("cmd+]")
    t.run("echo HERE-$((40+2))", at, "HERE-42")
    t.check(t.state()["pane"] == at, "The usual key does nothing now")
