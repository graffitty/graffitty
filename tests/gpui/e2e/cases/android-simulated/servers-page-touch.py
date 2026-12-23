"""A finger that slides off a button of the Servers page no longer presses it,
and never highlights or presses what it slides over.

GPUI only: it has no shared scenario. Its Settings tab exists only on phones;
here the finger goes to Connect all and Done."""
import time

from _touch import Finger, page_picture, phone, remote_server, servers_page, workspace

SETUP = {"server_config": remote_server()}


def play(t):
    with phone(t) as p:
        p.settle()
        servers_page(p)
        looks = lambda: {name: page_picture(p, name).tobytes() for name in ("connect-all", "done")}
        rest = looks()
        closed = lambda: not p.has("server-save") and all(p.has(n) for n in ("add-server", "server-card-0", "done"))
        for start, name in (("add-server", "Add server"), ("server-select-0", "a server")):
            for over in ("connect-all", "done"):
                p.say(f"Press {name}, slide to {over} and back, and let go")
                finger = Finger(p, start)
                time.sleep(.1)
                finger.to(over)
                time.sleep(.1)
                p.check(looks()[over] == rest[over], "What it slides over is not highlighted")
                p.shot(f"{start}-{over}")
                finger.to(start).lift()
                time.sleep(.4)  # Long enough for a press to open something.
                p.check(closed(), "Nothing opens and the page stays")
                p.check(not p.has("server-dialog"), "Nothing is asked")

                p.say(f"Slide from {name} to {over} and let go there")
                finger = Finger(p, start).to(over)
                finger.lift()
                time.sleep(.4)
                p.check(closed(), "It presses neither")

        p.say("Plain taps still work")
        p.tap("add-server")
        p.wait(lambda: p.has("server-save"), "Add server opens the form")
        p.tap("server-back")
        p.wait(closed, "Back leaves it")
        p.tap("server-select-0")
        workspace(p, "A tap on the connected server shows its workspace")
        servers_page(p)
        p.tap("done")
        workspace(p, "A tap on Done closes the page")
