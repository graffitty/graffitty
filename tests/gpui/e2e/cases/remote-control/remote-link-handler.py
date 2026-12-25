"""A web link in a remote session starts the configured handler on this computer.
A link with another scheme does not.

GPUI only: it has no shared scenario."""
import json
import runpy
import sys
import time
from pathlib import Path

sys.path.append(str(Path(__file__).parents[1] / "integration"))
from _tty import Tty, held  # noqa: E402

stay = runpy.run_path(str(Path(__file__).with_name("servers-stay-connected.py")))
links = runpy.run_path(str(Path(__file__).parents[1] / "terminal-tools/configured-select-and-links.py"))
LITERAL = links["LITERAL"]
SETUP = {"client": links["SETUP"]["client"].replace("https://allowed", "(?:https|gopher)://allowed")}


def play(t):
    bravo = stay["Computer"](t, "Bravo")
    try:
        here = stay["shell"](t)
        stay["add"](t, bravo, 0)
        t.wait(lambda: t.state()["ready"] and stay["shell"](t) != here, "The window shows Bravo's terminal", 20)
        tty = Tty(t)
        tty.write("\x1b[2J\x1b[4;1Hgopher://allowed.test/no\x1b[5;1Hhttps://allowed.test/a;$x`y\x1b[8;1H", "allowed.test/a")
        t.settle()
        t.say("Ctrl+click both links")
        opened = t.home / "home/opened.jsonl"
        with held(t, "ctrl"):
            t.click(tty.cell(5.5, 3.5))
            time.sleep(.5)
            t.click(tty.cell(5.5, 4.5))
        t.wait(opened.exists, "The web link starts the handler")
        t.wait(lambda: opened.read_text().endswith("\n"), "The handler ends", quiet=True)
        t.check([json.loads(line) for line in opened.read_text().splitlines()] == [[LITERAL, "https://allowed.test/a;$x`y"]],
                "It gets the exact address, and only the web link")
        tty.finish()
    finally:
        bravo.close()
        bravo.server.__exit__(None, None, None)
