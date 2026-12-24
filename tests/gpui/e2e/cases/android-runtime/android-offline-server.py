"""A server that never answers does not hold back the others: Touch to start opens a
connected one, and a new start opens the one viewed last.

Not covered: a server whose network fails at once, and an empty server beside a silent one."""
import runpy
import socket
import time
from pathlib import Path

from _phone import SERVERS, choose
from phone import adb

folder = Path(__file__).parent
lifecycle = runpy.run_path(str(folder / "android-lifecycle.py"))
form, desktops = lifecycle["form"], lifecycle["desktops"]
multiserver = runpy.run_path(str(folder / "android-multiserver.py"))
Computer, here, lift, swipe = (multiserver[name] for name in ("Computer", "here", "lift", "swipe"))
SETUP = {"connect": False}
TIMEOUT = 400


class Silent:
    """A server that takes a connection and says nothing, like a computer that sleeps."""
    def __init__(self):
        self.socket = socket.create_server(("127.0.0.1", 0))
        self.port = self.socket.getsockname()[1]
        adb("reverse", f"tcp:{self.port}", f"tcp:{self.port}")
        self.url = f"ws://127.0.0.1:{self.port}"

    def close(self):
        adb("reverse", "--remove", f"tcp:{self.port}", check=False)
        self.socket.close()


def play(t):
    parts = [Computer(t, "Alpha", t.server)]
    try:
        parts += [Computer(t, "Bravo"), Silent()]
        steps(t, *parts)
    finally:
        for part in parts:
            part.close()


def servers(t):
    choose(t, SERVERS)
    t.wait(lambda: t.has("add-server"), "The server list opens", quiet=True)
    t.settle_page()


def steps(t, alpha, bravo, silent):
    t.sign_in("Alpha", url=alpha.url)
    first = here(t)

    t.say("Add a server that never answers")
    servers(t)
    t.tap("add-server")
    form(t, {0: "Silent", 2: silent.url, 3: "no-password"})
    t.wait(lambda: t.has("server-card-1"), "Its card is in the list")
    t.settle_page()
    t.shot("start-beside-silent")
    began = time.monotonic()
    t.tap("home-start")
    t.wait(lambda: not t.has("server-card-0") and t.state()["ready"], "Touch to start opens the connected server", 5)
    t.check(here(t) == first, f"It is Alpha, {time.monotonic() - began:.1f} s after the tap")

    t.say("Open another server, then go back to the first with three fingers")
    with t.guest("bravo-first", bravo.remote["url"], bravo.remote["token"]) as guest:
        guest.wait(lambda: guest.state()["ready"], "Bravo has its first terminal", 30)
    servers(t)
    t.tap("add-server")
    form(t, {0: "Bravo", 2: bravo.url, 3: bravo.remote["token"]})
    t.wait(lambda: desktops(t) == 2 and not t.has("server-card-0") and t.state()["ready"], "Bravo connects and opens", 60)
    t.settle(30)
    second = here(t)
    t.check(second != first, "It is another shell")
    for way in (1, -1):
        if here(t) != first:
            lift(t, swipe(t, way * .35 * t.state()["size"][0]))
    t.need(here(t) == first, "Alpha is in front again")
    time.sleep(2)  # Long enough to count as viewed.

    t.say("Start the app again: the silent server is still there")
    t.relaunch()
    t.wait(lambda: not t.has("home-start") and t.state()["ready"], "A workspace opens by itself", 30)
    t.check(here(t) == first, "It is Alpha, the server viewed last")
    t.shot("again")
