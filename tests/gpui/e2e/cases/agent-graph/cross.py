"""A real Codex and a real Claude answer each other's messages, and one completed
Codex turn reaches Claude once.

Needs GRAFFITTY_E2E_CLAUDE_CONFIG and GRAFFITTY_E2E_CODEX_HOME (README.md);
uses 3 short turns of Codex and 3 of Claude.

Not covered: an agent deciding to send by itself (the
agents have no tools, so the case sends for them, with their pane's own token),
and pausing and reconnecting, which `claude` and `codex-daemon` do."""
from _agents import SETUP, Agents  # noqa: F401 - run.py reads SETUP

TIMEOUT = 480


def play(t):
    with Agents(t, "codex", "claude") as agents:
        agents.arrange()
        agents.launch("codex")
        agents.launch("claude")
        codex, claude = agents.panes["codex"], agents.panes["claude"]
        t.say("Codex sends Claude a message past a draft")
        agents.wire(codex, claude, "send")
        agents.draft("claude")
        agents.send(codex, "claude", f"CROSS_claude_{agents.nonce}")
        agents.keeps_draft("claude")
        agents.clear_draft("claude")
        t.say("Claude sends Codex a message past a draft")
        agents.wire(claude, codex, "send")
        agents.draft("codex")
        agents.send(claude, "codex", f"CROSS_codex_{agents.nonce}")
        agents.keeps_draft("codex")
        agents.clear_draft("codex")
        agents.completion()
