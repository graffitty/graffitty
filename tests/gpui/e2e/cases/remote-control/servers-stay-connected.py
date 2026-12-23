"""Connect to two servers from one window, and go between them and this computer:
every server stays connected behind the window.

GPUI only: it has no shared scenario.

Not covered: SSH servers, whose tunnel this Mac cannot open to itself."""
import json
import runpy
import time
from pathlib import Path
from urllib.parse import urlsplit

from harness import PrivateServer

touch = runpy.run_path(str(Path(__file__).parents[1] / "android-simulated/_touch.py"))
Relay, servers_page, workspace, dot = (touch[k] for k in ("Relay", "servers_page", "workspace", "dot"))
LOCAL = "shared://local"
SETUP = {"client": '[effects]\nprofile = "off"\n'}


class Computer(Relay):
    """A private server with a home of its own, reached over a counted connection."""
    def __init__(self, t, name):
        home = t.home / name.lower()
        home.mkdir()
        env = dict(t.env, HOME=str(t.home / "home"), **{f"XDG_{kind}_HOME": str(home / kind.lower()) for kind in ("CONFIG", "STATE", "DATA", "CACHE")})
        self.server = PrivateServer(env, home / "s", t.shell, listen="127.0.0.1:0").__enter__()
        remote = json.loads(self.server.descriptor.read_text())["remote"]
        self.name, self.token, self.ended = name, remote["token"], 0
        self.started = 0
        super().__init__(urlsplit(remote["url"]).port)
        self.url = f"ws://127.0.0.1:{self.port}"

    def carry(self, source, target):
        self.started += 1
        super().carry(source, target)
        self.ended += 1

    @property
    def lines(self):
        """Connections ever made, and those still open."""
        return self.started // 2, (self.started - self.ended) // 2


def play(t):
    computers = []
    try:
        for name in ("Bravo", "Charlie"):
            computers.append(Computer(t, name))
        servers(t, *computers)
    finally:
        for computer in computers:
            computer.close()
            computer.server.__exit__(None, None, None)


def shell(t):
    return t.pid(t.state()["pane"])


def add(t, computer, index):
    servers_page(t) if index else first_page(t)
    t.click("add-server")
    t.wait(lambda: t.has("server-field-3"), "The form opens", quiet=True)
    t.click("server-field-1")
    t.type(computer.name)
    t.click("server-field-2")
    t.type(computer.url)
    t.click("server-field-3")
    t.type(computer.token)
    t.click("server-save")
    workspace(t, f"{computer.name} connects")


def first_page(t):
    t.action("Servers")
    t.window = t.wait(lambda: next((w["id"] for w in t.windows() if not w["desktop"]), None), "The Servers page opens")
    t.wait(lambda: t.has("add-server"), "It can add a server", quiet=True)


def sessions(t):
    """Each server's rows in the Sessions panel."""
    return next(name for name, panel in t.state()["hits"]["panels"].items() if panel["name"] == "sessions")


def choose(t, url, session="$1"):
    row = f"session-{url}-{session}"
    t.wait(lambda: any(name == row for name, _ in t.state()["hits"]["panels"][sessions(t)]["hits"]), "The Sessions panel lists the session", quiet=True)
    t.click(t.button(sessions(t), row))


def listed(t, group):
    """What the Sessions panel has for a server."""
    return next(server for server in t.state()["servers"] if server["id"] == group)


def shows(t, text):
    """The terminal shows `text`. Right after a switch it may not be there yet."""
    try:
        return text in t.text()
    except RuntimeError:
        return False


def arrives(t, pid, name):
    t.wait(lambda: t.state()["ready"] and shell(t) == pid, f"The window shows {name}'s terminal", 15)


def servers(t, bravo, charlie):
    alive = lambda: [c.lines for c in (bravo, charlie)]
    here = shell(t)
    t.say("Name this computer's session and add another")
    t.gft("session", "rename", "-t", "$1", "Home")
    t.gft("session", "new", "-d", "-s", "Work")
    names = lambda: [s["name"] for s in listed(t, LOCAL)["sessions"]]
    t.wait(lambda: names() == ["Home", "Work"], "The Sessions panel lists Home and Work")
    t.run("echo LOCAL-$((40+2))", expect="LOCAL-42")

    t.say("Connect to Bravo in this window")
    add(t, bravo, 0)
    t.wait(lambda: t.state()["ready"] and shell(t) != here, "The window shows Bravo's terminal", 20)
    b = shell(t)
    t.run("(sleep 6; echo LATER-$((40+2))) &")
    t.need(alive()[0] == (1, 1), "One connection to Bravo is open")

    t.check(names() == ["Home", "Work"], f"This computer still lists both sessions by name {names()}")
    measured = lambda group: (listed(t, group)["system_usage"] or {}).get("system_memory_total")
    t.wait(lambda: measured(LOCAL) and measured(bravo.url), "Both computers show what they use", 15)
    # Signing in again must keep the system's icon beside a saved server.
    t.check(listed(t, bravo.url)["platform"] == listed(t, LOCAL)["platform"] != "", "Bravo keeps its system's icon")
    t.shot("sessions")

    t.say("Connect to Charlie in the same window")
    add(t, charlie, 1)
    t.wait(lambda: t.state()["ready"] and shell(t) not in (here, b), "The window shows Charlie's terminal", 20)
    c = shell(t)
    t.run("echo CHARLIE-$((40+2))", expect="CHARLIE-42")
    time.sleep(1)
    t.check(alive() == [(1, 1), (1, 1)], f"Bravo is still connected, and so is Charlie {alive()}")
    t.check(len([w for w in t.windows() if w["desktop"]]) == 1, "There is still one window")
    servers_page(t)
    t.wait(lambda: t.has("server-card-1"), "The Servers page lists both", quiet=True)
    t.check([dot(t, 0), dot(t, 1)] == ["green", "green"], "Both cards say Connected")
    t.shot("servers")
    t.keys("escape")
    workspace(t)

    t.say("Go back to this computer")
    choose(t, LOCAL)
    arrives(t, here, "this computer")
    t.wait(lambda: shows(t, "LOCAL-42"), "With its text", quiet=True)
    time.sleep(1)
    t.check(alive() == [(1, 1), (1, 1)], f"Both servers are still connected {alive()}")
    t.shot("local")

    t.say("Go to Bravo and Charlie again")
    time.sleep(3)
    choose(t, bravo.url)
    arrives(t, b, "Bravo")
    t.wait(lambda: shows(t, "LATER-42"), "It has what the terminal printed meanwhile")
    t.run("echo AGAIN-$((40+2))", expect="AGAIN-42")
    choose(t, charlie.url)
    arrives(t, c, "Charlie")
    t.check("CHARLIE-42" in t.text(), "It kept its text")
    t.check(alive() == [(1, 1), (1, 1)], f"Nothing signed in again {alive()}")

    t.say("Bravo drops out and returns while Charlie is shown")
    bravo.cut()
    t.wait(lambda: alive()[0][1] == 0, "Bravo's connection is gone", quiet=True)
    t.run("echo CALM-$((40+2))", expect="CALM-42")
    bravo.open = True
    t.wait(lambda: alive()[0][1] == 1, "Bravo connects again by itself", 40)
    t.check(shell(t) == c, "The window stays on Charlie")
    choose(t, bravo.url)
    arrives(t, b, "Bravo")

    t.say("Disconnect ends only the server it is used on")
    servers_page(t)
    t.click("server-more-1")
    t.wait(lambda: t.has("server-disconnect"), "Charlie's menu opens", quiet=True)
    t.shot("disconnect")
    t.click("server-disconnect")
    t.wait(lambda: alive()[1][1] == 0, "Charlie is disconnected")
    t.check(alive()[0][1] == 1, "Bravo is not")
    if not all(w["desktop"] for w in t.windows()):
        t.keys("escape")
    workspace(t)
    t.check(shell(t) == b, "The window still shows Bravo")
