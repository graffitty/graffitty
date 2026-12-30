"""Add a server, meet its errors and remove it again with the keyboard alone, and time each answer.

GPUI only: it has no shared scenario.

Not covered: passwords in the system's vault, SSH servers."""
import json
import runpy
import time
from pathlib import Path

stay = runpy.run_path(str(Path(__file__).with_name("servers-stay-connected.py")))
SETUP = stay["SETUP"]


def play(t):
    bravo = stay["Computer"](t, "Bravo")
    try:
        keyboard(t, bravo)
    finally:
        bravo.close()
        bravo.server.__exit__(None, None, None)


def keyboard(t, bravo):
    slowest = {}

    def answer(name, key, done):
        """Presses `key` and waits for its answer on screen."""
        started = time.monotonic()
        t.keys(key)
        while not done() and time.monotonic() - started < 5:
            pass
        took = (time.monotonic() - started) * 1000
        slowest[name] = max(took, slowest.get(name, 0))
        t.check(done(), f"{name} ({took:.0f} ms)")

    def saved():
        files = list(t.home.rglob("remote-connections.json"))
        return json.loads(files[0].read_text()) if files else []

    t.say("The empty list opens the form")
    stay["first_page"](t)
    t.shot("empty")
    t.keys("tab")
    answer("Enter on Add server opens the form", "enter", lambda: t.has("server-field-3"))

    t.say("A wrong address, then no password")
    t.type("not an address")
    answer("A wrong address says so", "enter", lambda: t.has("server-status"))
    t.shot("wrong-address")
    t.check(t.has("server-field-3") and not saved(), "The form stays open and nothing is saved")
    t.keys("cmd+a")
    t.type(bravo.url)
    t.keys("enter")
    time.sleep(.2)
    t.shot("no-password")
    t.check(t.has("server-field-3") and not saved(), "It asks for the password")

    t.say("Every control takes the keyboard")
    t.keys("tab")
    t.type(bravo.token)
    t.keys("tab")
    t.keys("space")
    t.keys("tab")
    answer("Space opens the resolution list", "space", lambda: t.has("server-stream-options-0"))
    t.keys("down")
    t.keys("down")
    t.shot("resolution")
    answer("Escape closes only the list", "escape", lambda: not t.has("server-stream-options-0") and t.has("server-field-3"))
    for _ in range(4):
        t.keys("tab")
    t.shot("save")
    t.keys("enter")
    stay["workspace"](t, "Enter on Save connects")
    entry = saved()[0]
    t.check(entry["remember"] is False, "Space turned off remembering the password")
    t.check(entry["chromium_stream"]["max_height"] == 540, "The arrows chose 540p")

    t.say("Remove it")
    stay["servers_page"](t)
    t.keys("tab")
    t.keys("tab")
    answer("Enter opens its menu", "enter", lambda: t.has("server-edit"))
    t.keys("up")
    answer("Enter on Remove asks first", "enter", lambda: t.has("server-dialog"))
    t.keys("tab")
    answer("Enter removes it at once", "enter", lambda: not t.has("server-dialog") and not saved())
    t.check(t.has("server-card-0"), "The connected server stays listed until it is disconnected")
    t.check(max(slowest.values()) < 100, f"Each answer is on screen within 100 ms (slowest {max(slowest.values()):.0f} ms)")
    t.keys("escape")
    stay["workspace"](t, "Escape closes the page")
