"""A real Codex with its own daemon answers over the graph, keeps a draft, and
stays the same session when its wire is paused, cut and connected again.

Needs GRAFFITTY_E2E_CODEX_HOME (README.md); uses 3 short turns of the smallest model."""
from _agents import SETUP, Agents  # noqa: F401 - run.py reads SETUP

TIMEOUT = 480


def play(t):
    with Agents(t, "codex") as agents:
        agents.arrange()
        agents.launch("codex")
        agents.delivery("codex")
        agents.reconnect("codex")
