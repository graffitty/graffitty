"""A server behind another in the same window is still in use: `gft` reaches it by
its alias, checkpoints list it, its programs know they lost the keyboard, and a
finished agent there stays unread until you go back.

GPUI only: it has no shared scenario.

Not covered: SSH servers, restoring a checkpoint on a hidden server."""
import json
import runpy
import sys
from pathlib import Path

sys.path[:0] = [str(Path(__file__).parents[1] / name) for name in ("sessions", "agent-graph", "integration")]
from _apps import outside  # noqa: E402
from _graph import Graph  # noqa: E402
from _tty import Tty  # noqa: E402

stay = runpy.run_path(str(Path(__file__).with_name("servers-stay-connected.py")))
SETUP = stay["SETUP"]
LOCAL, choose, arrives, shell = (stay[k] for k in ("LOCAL", "choose", "arrives", "shell"))


def play(t):
    bravo = stay["Computer"](t, "Bravo")
    try:
        hidden(t, bravo)
    finally:
        bravo.close()
        bravo.server.__exit__(None, None, None)


def hidden(t, bravo):
    here, home = t.state()["pane"], shell(t)
    graph = Graph(t)
    tell = lambda event: graph.ask(here, "agent.event", {"provider": "pi", "event": event, "session_id": "hidden", "prompt": "fixture", "integrated": True})

    def seen():
        """Whether this computer's server was told that the turn was seen."""
        rows = json.loads(outside(t, "session", "list", "--json"))
        agent = next(a for s in rows for a in s.get("agents") or [] if a["pane"] in (here, f"t{here}"))
        return (agent.get("attention") or {}).get("seen")

    t.say("An agent works on this computer")
    tell("SessionStart")
    tell("UserPromptSubmit")
    tty = Tty(t)
    tty.send("\x1b[?1004h")
    t.wait(lambda: tty.title().startswith("write 1,"), "Its program asks for focus events", quiet=True)

    t.say("Go to Bravo, which hides this computer")
    stay["add"](t, bravo, 0)
    t.wait(lambda: t.state()["ready"] and shell(t) != home, "The window shows Bravo's terminal", 20)
    t.wait(lambda: (tty.folder / "received").read_bytes() == b"\x1b[O", "The program behind it hears that it lost the keyboard")
    tell("Stop")
    t.wait(lambda: seen() is False, "Its agent finishes unread")
    away = shell(t)
    t.run("echo HERE-$((40+2))", expect="HERE-42")
    t.settle()
    t.check(seen() is False, "It stays unread while Bravo is shown")

    saved = json.loads((t.home / "state/graffitty/remote-connections.json").read_text())
    alias = next(entry["alias"] for entry in saved if entry["url"] == bravo.url)
    panes = lambda: outside(t, "pane", "list", "-t", f"{alias}/", ok=False)
    t.need(alias, "The saved server has an alias")
    t.wait(lambda: panes().returncode == 0, f"gft reaches Bravo by its alias {panes().stderr.strip()}")

    t.say("Go back to this computer, which hides Bravo")
    choose(t, LOCAL)
    arrives(t, home, "this computer")
    t.wait(seen, "The finished turn counts as seen now")
    t.wait(lambda: (tty.folder / "received").read_bytes() == b"\x1b[O\x1b[I", "The program hears that the keyboard is back")
    t.need(panes().returncode == 0, f"gft still reaches Bravo {panes().stderr.strip()}")
    outside(t, "terminal", "send-text", "-t", f"{alias}/t1", "--text", "echo ALIAS-$((40+2))\r")
    (tty.folder / "finish").touch()

    t.say("Save a checkpoint of the hidden server")
    t.action("SaveCheckpoint")
    t.window = t.wait(lambda: next((w["id"] for w in t.windows() if not w["desktop"]), None), "The dialog opens")
    t.wait(lambda: t.has("checkpoint-machine"), "It offers a choice of servers")
    t.click("checkpoint-machine")
    t.wait(lambda: len([e for e in t.elements() if e.path[-1].startswith("checkpoint-machine-choice-")]) == 2, "It lists this computer and Bravo")
    t.shot("checkpoint")
    t.click("checkpoint-machine-choice-1")
    kept = lambda: [p for p in (t.home / "bravo").rglob("*.json") if "checkpoint" in str(p)]
    before = len(kept())
    def saves():  # The button works once the dialog has counted what it saves.
        t.click("save-checkpoint")
        return len(kept()) > before
    t.wait(saves, "Bravo's server saves it", 20)
    t.click("dismiss-checkpoints")
    t.wait(lambda: all(w["desktop"] for w in t.windows()), "The dialog closes", quiet=True)
    t.window = None

    choose(t, bravo.url)
    arrives(t, away, "Bravo")
    t.wait(lambda: "ALIAS-42" in t.text(), "It ran what gft sent while it was hidden")
