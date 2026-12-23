"""The trackpad pinch still zooms after the window shows another server, and
after it returns to this computer.

GPUI only: it has no shared scenario. The pinch enters at the app's own macOS
event monitors. Real fingers are not covered."""
import runpy
from pathlib import Path

stay = runpy.run_path(str(Path(__file__).with_name("servers-stay-connected.py")))
Computer, add, choose, shell, LOCAL = (stay[k] for k in ("Computer", "add", "choose", "shell", "LOCAL"))


def zooms(t, where):
    t.settle()
    size = t.state()["size"]
    t.move((size[0] / 2, size[1] / 2), seconds=.2)
    before = t.state()["zoom"]
    t.pinch(.6)
    t.settle()
    after = t.state()["zoom"]
    t.check(after < before * .9, f"A pinch zooms out on {where} ({before:.2f} to {after:.2f})")
    t.pinch(1 / .6)
    t.settle()


def play(t):
    bravo = Computer(t, "Bravo")
    try:
        here = shell(t)
        zooms(t, "this computer")
        t.say("Connect to Bravo")
        add(t, bravo, 0)
        t.wait(lambda: t.state()["ready"] and shell(t) != here, "The window shows Bravo's terminal", 20)
        zooms(t, "Bravo")
        t.say("Go back to this computer")
        choose(t, LOCAL)
        t.wait(lambda: t.state()["ready"] and shell(t) == here, "The window shows this computer's terminal", 10)
        zooms(t, "this computer again")
        t.say("Go to Bravo again")
        choose(t, bravo.url)
        t.wait(lambda: t.state()["ready"] and shell(t) != here, "The window shows Bravo's terminal again", 10)
        zooms(t, "Bravo again")
    finally:
        bravo.close()
        bravo.server.__exit__(None, None, None)
