"""Steps shared by the cases about fake agents and the Agents list."""
import sys
from pathlib import Path

sys.path.append(str(Path(__file__).parents[1] / "agent-graph"))
from _dock import panel, row
from _graph import Graph  # noqa: F401  (for the cases)


def tell(graph, pane, event, session):
    """What an agent's hook reports to the server."""
    graph.ask(pane, "agent.event", {"provider": "pi", "event": event, "session_id": session, "prompt": "fixture", "integrated": True})


def agent(t, pane):
    """The server's word on the agent in a pane, or an empty dict."""
    return next((a for s in t.state()["sessions"] for a in s.get("agents") or [] if a["pane"] == pane), {})


def agent_row(t, pane, part="ag"):
    """Where the row of an agent is, or its `status` mark at the right end."""
    drawn = t.state()["hits"]["panels"][f"script-panel-{panel(t, 'agents')}"]["hits"]
    return row(t, "agents", next(key for key, _ in drawn if key.startswith(f"{part}-") and key.endswith(f"/t{pane}")))


def unread(t, pane):
    """Whether its mark is the filled dot of a finished turn, not the grey ring."""
    part = t.pixels(t.capture(), agent_row(t, pane, "status")).convert("RGB")
    return sum(max(p) - min(p) > 90 for p in part.get_flattened_data()) > 20


def section(t):
    """The headings the Agents list shows, such as `Needs you`. The list must be wide."""
    drawn = t.state()["hits"]["panels"][f"script-panel-{panel(t, 'agents')}"]["hits"]
    return {key.removeprefix("sec-") for key, _ in drawn if key.startswith("sec-")}


def dot(t, tab):
    """Whether a tab carries a coloured dot. Its text is grey."""
    part = t.pixels(t.capture(), t.find(f"tab-{tab}").visible).convert("RGB")
    return sum(max(p) - min(p) > 90 for p in part.get_flattened_data()) > 20
