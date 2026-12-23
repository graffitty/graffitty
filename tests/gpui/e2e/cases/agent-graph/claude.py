"""A real Claude answers over the graph, keeps a draft, and stays the same
session when its wire is paused, cut and connected again.

Needs GRAFFITTY_E2E_CLAUDE_CONFIG (README.md); uses 3 short turns of Haiku."""
from _agents import SETUP, Agents  # noqa: F401 - run.py reads SETUP

TIMEOUT = 480


def play(t):
    with Agents(t, "claude") as agents:
        agents.arrange()
        agents.launch("claude")
        agents.delivery("claude")
        agents.reconnect("claude")
