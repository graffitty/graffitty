"""Showing another server plays the session transition: the text on
screen flies away and the other server's workspace arrives, both ways.

GPUI only: it has no shared scenario."""
import runpy
import time
from pathlib import Path

stay = runpy.run_path(str(Path(__file__).with_name("servers-stay-connected.py")))
Computer, add, choose, shell, shows, LOCAL = (stay[k] for k in ("Computer", "add", "choose", "shell", "shows", "LOCAL"))
SETUP = {"client": '[effects]\nprofile = "world"\n'}


def flies(t, act, pid, name):
    """The switch `act` starts flies, and ends on the terminal `pid`."""
    act()
    t.wait(lambda: "session" in t.state()["moving"], f"The screen flies away on the way to {name}", 5)
    time.sleep(.25)
    t.shot(f"to-{name.lower().replace(' ', '-')}")
    t.wait(lambda: t.state()["ready"] and "session" not in t.state()["moving"], f"{name} has arrived", 10)
    t.check(pid is None or shell(t) == pid, f"The window shows {name}'s terminal")


def play(t):
    bravo = Computer(t, "Bravo")
    try:
        here = shell(t)
        t.run("for i in 1 2 3 4 5 6 7 8; do echo this computer line $i; done", expect="line 8")
        t.say("Connect to Bravo")
        add(t, bravo, 0)
        t.wait(lambda: t.state()["ready"] and shell(t) != here, "The window shows Bravo's terminal", 20)
        there = shell(t)
        t.settle()
        t.run("for i in 1 2 3 4 5 6 7 8; do echo the other server $i; done", expect="server 8")
        t.say("Go back to this computer")
        flies(t, lambda: choose(t, LOCAL), here, "This computer")
        t.check(shows(t, "line 8"), "With its text")
        t.say("Go to Bravo again")
        flies(t, lambda: choose(t, bravo.url), there, "Bravo")
        t.check(shows(t, "server 8"), "With its text")
        t.settle()
        t.shot("rest")
    finally:
        bravo.close()
        bravo.server.__exit__(None, None, None)
