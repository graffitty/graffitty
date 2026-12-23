import runpy
from pathlib import Path

from PIL import ImageChops

Graph = runpy.run_path(str(Path(__file__).parents[1] / "agent-graph/_graph.py"))["Graph"]
SETUP = {"client": '[effects]\nprofile = "off"\n'}
# The strip's exact texts, its delay after an event, controlled samples, hidden strips and replaced publishers
# are not reachable from here: the unit test
# `pane_strip_and_pane_status_sync_resources_agent_lifecycle_detach_and_hidden_updates` has them.


def play(t):
    pane = t.state()["pane"]
    pid, graph = t.pid(pane), Graph(t)
    graph.rpc(pane, "graph.list")  # Reads the pane's token while the shell is free.
    t.say("Show the strip in Overview, and the pane status panel")
    t.action("PaneStatus")
    t.action("Overview")
    t.settle(30)
    panels = lambda: {p["name"]: (name, dict(p["hits"])) for name, p in t.state()["hits"]["panels"].items()}
    t.wait(lambda: panels().get("pane-status", (0, {}))[1], "The pane status panel is open")
    box = t.find(f"pane-{pane}").bounds
    strip = box[0], box[1] - 90, box[2], 84  # Above the pane's blue border.
    monitor = t.find(panels()["pane-status"][0]).bounds
    colors = {"done": (137, 221, 189), "running": (138, 180, 248), "waiting": (255, 208, 120), "Claude": (217, 119, 87)}

    def picture():
        whole = t.capture()
        return t.pixels(whole, strip).convert("RGB"), t.pixels(whole, monitor).convert("RGB")

    def signs(part):
        """What a badge says: its status colour, and Claude's orange icon."""
        data = list(part.getdata())
        return {name for name, color in colors.items() if sum(all(abs(a - b) < 26 for a, b in zip(p, color)) for p in data) > 40}

    def differs(a, b):
        return ImageChops.difference(a.convert("L"), b.convert("L")).point(lambda v: 255 * (v > 24)).histogram()[255] > 8

    def event(provider, name, expected, message):
        """Send a lifecycle event, and see it in both the strip and the panel."""
        reply = graph.rpc(pane, "agent.event", {"provider": provider, "event": name, "session_id": f"{provider}-1"})
        t.need("error" not in reply, f"{provider} reports {name}")
        t.soon(lambda: [signs(part) for part in picture()] == [expected] * 2, f"{message}: {', '.join(sorted(expected)) or 'no colour'}", 2)

    t.check([signs(part) for part in picture()] == [set()] * 2, "Neither shows an agent")
    t.say("Agent events change the strip and the open panel")
    event("codex", "SessionStart", {"done"}, "Both show Codex at rest")
    event("codex", "UserPromptSubmit", {"running"}, "Both show it running")
    t.shot("running")
    event("codex", "Stop", {"done"}, "Both show it done")
    event("claude", "SessionStart", {"done", "Claude"}, "Claude replaces it in both")
    event("claude", "UserPromptSubmit", {"running", "Claude"}, "Both show it running")
    event("claude", "PermissionRequest", {"waiting", "Claude"}, "Both show it waiting")
    t.shot("waiting")
    event("codex", "UserPromptSubmit", {"running"}, "Codex runs again in both")
    event("codex", "SessionEnd", set(), "When it ends, both turn its badge grey")

    t.say("A busy program changes the resource numbers")
    before = picture()
    t.type("while :; do :; done", enter=True)
    t.soon(lambda: all(differs(a, b) for a, b in zip(before, picture())), "Both show new CPU use", 10)
    t.shot("busy")
    t.keys("ctrl+c")
    t.check(t.pid(pane) == pid, "The shell is the same throughout")
