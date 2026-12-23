"""A real Codex without a daemon takes messages through its own queue, and tells
a real Claude when it completes a turn.

Needs GRAFFITTY_E2E_CLAUDE_CONFIG and GRAFFITTY_E2E_CODEX_HOME (README.md);
uses 4 short turns of Codex and 3 of Claude.

Not covered: an agent deciding to send by itself (the
agents have no tools, so the case sends for them, with their pane's own token),
and reconnecting Claude, which `claude` does."""
from _agents import SETUP, Agents  # noqa: F401 - run.py reads SETUP

TIMEOUT = 480


def play(t):
    with Agents(t, "codex", "claude", daemon=False) as agents:
        agents.arrange()
        agents.launch("codex")
        agents.launch("claude")
        agents.delivery("codex")
        agents.reconnect("codex")
        t.say("Codex sends Claude a message")
        agents.wire(agents.panes["codex"], agents.panes["claude"], "send")
        agents.send(agents.panes["codex"], "claude", f"CROSS_claude_{agents.nonce}")
        agents.completion()
