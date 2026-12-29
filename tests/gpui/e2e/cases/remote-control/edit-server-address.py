"""A saved server keeps its password when you change its address.

GPUI only: it has no shared scenario.

Not covered: the phone's form, passwords kept in the system's vault."""
import runpy
from pathlib import Path

stay = runpy.run_path(str(Path(__file__).with_name("servers-stay-connected.py")))
SETUP = stay["SETUP"]


def play(t):
    bravo = stay["Computer"](t, "Bravo")
    moved = stay["Relay"](bravo.target[1])
    try:
        edit(t, bravo, f"ws://127.0.0.1:{moved.port}", moved)
    finally:
        moved.close()
        bravo.close()
        bravo.server.__exit__(None, None, None)


def edit(t, bravo, address, moved):
    home = stay["shell"](t)
    t.say("Add a server with a password")
    stay["add"](t, bravo, 0)
    t.wait(lambda: t.state()["ready"] and stay["shell"](t) != home, "The window shows Bravo's terminal", 20)
    away = stay["shell"](t)

    t.say("The same computer gets another address")
    stay["servers_page"](t)
    t.keys("tab")
    t.keys("tab")
    t.keys("enter")
    t.wait(lambda: t.has("server-edit"), "Tab reaches the card and its action menu")
    t.keys("escape")
    t.wait(lambda: not t.has("server-edit"), "Escape closes the menu")
    t.keys("space")
    t.wait(lambda: t.has("server-edit"), "Its menu opens", quiet=True)
    t.keys("down")
    t.keys("down")
    t.shot("keyboard-edit")
    t.keys("enter")
    t.wait(lambda: t.has("server-field-3"), "The form opens", quiet=True)
    t.click("server-field-2")
    t.keys("cmd+a")
    t.type(address)
    t.shot("changed-address")
    t.click("server-save")
    stay["workspace"](t, "It signs in without asking for the password again")
    t.wait(lambda: moved.bytes > 0, "The connection uses the new address")
    t.wait(lambda: t.state()["ready"] and stay["shell"](t) == away, "The window shows the same terminal", 20)
