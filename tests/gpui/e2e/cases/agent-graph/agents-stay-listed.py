"""The Agents list through a session switch."""
import time

from _graph import Graph

SETUP = {"client": '[effects]\nprofile = "off"\n[world]\npath = "flat-2d"\n'}
AGENTS = 16


def play(t):
    graph = Graph(t)
    for tabs in range(1, AGENTS + 1):
        before = t.state()["pane"]
        if tabs > 1:
            t.open_tabs(tabs)
            t.wait(lambda: t.state()["pane"] not in (None, before) and t.state()["ready"], "The next tab is shown", quiet=True)
        pane = t.state()["pane"]
        graph.ask(pane, "agent.event", {"provider": "pi", "event": "SessionStart", "session_id": f"made-up-{pane}", "integrated": True})
    t.gft("session", "new", "-d", "-s", "beta")
    home = t.state()["workspace"]
    beta = t.wait(lambda: next((s["id"] for s in t.state()["sessions"] if s["name"] == "beta"), None), "The second session is listed")
    if not any(p["name"] == "agents" for p in t.state()["hits"]["panels"].values()):
        t.action("Agents")
    t.settle()

    def rows():
        """Each agent's height in the panel."""
        hits = next(p["hits"] for p in t.state()["hits"]["panels"].values() if p["name"] == "agents")
        return {key: box[1] for key, box in hits if key.startswith("ag-") and key != "ag-list"}

    panel = next(n for n, p in t.state()["hits"]["panels"].items() if p["name"] == "agents")
    t.wait(rows, "The agents are listed")
    t.move(t.find(panel))
    top = rows()
    t.scroll(-200)
    # The list springs back from its end after the layout has settled.
    t.wait(lambda: (seen := rows()) != top and (time.sleep(.3) or rows() == seen), "The list stands still")
    before = rows()
    t.need(before and before != top, "The list is scrolled")
    t.shot("before")
    for session, name in ((beta, "beta"), (home, "home")):
        with t.hold_load("layout"):
            sessions = next(n for n, p in t.state()["hits"]["panels"].items() if p["name"] == "sessions")
            t.click(t.button(sessions, f"session-shared://local-{session}"))
            t.wait(lambda: t.state()["workspace"] == session and not t.state()["ready"], f"The window waits for {name}'s layout")
            t.check(rows() == before, f"The same agents stay in place on the way to {name}")
            t.shot(f"to-{name}")
        t.wait(lambda: t.state()["ready"], f"{name} opens")
        t.settle()
        t.check(rows() == before, f"The same agents stay in place in {name}")
