"""Three servers at once: three fingers go from one to the next, each keeps its own
terminals, and a picture, history and a browser page outlive a lost connection.

Every server has a workspace of its own with its own tab bar.

Not covered: that a closed browser's process ends, which the server suites cover; and
several sessions on one server."""
import json
import re
import runpy
import time
from pathlib import Path
from urllib.parse import urlsplit

import _browser  # Makes the server write down its video. Import before the server starts.
from _agents import Graph, tell
from _dock import panel, row, widen
from _images import CYAN, MAGENTA, delete, from_file, gone, inline, sees
from _phone import SERVERS, choose
from _touch import Finger, Relay, calm, close, main_view, middle, new_tab, no_physics, released, straight, together
from e2e_server import PrivateServer
from phone import adb

lifecycle = runpy.run_path(str(Path(__file__).parent / "android-lifecycle.py"))
form, green, desktops = lifecycle["form"], lifecycle["green"], lifecycle["desktops"]
SETUP = {"connect": False}
TIMEOUT = 900


class Computer:
    """One more private server, with a home of its own, or the test's own server."""
    def __init__(self, t, name, server=None):
        self.t, self.name, self.own = t, name, server is None
        if self.own:
            home = t.home / name.lower()
            home.mkdir()
            env = dict(t.env, HOME=str(t.home / "home"), **{f"XDG_{kind}_HOME": str(home / kind.lower()) for kind in ("CONFIG", "STATE", "DATA", "CACHE")})
            server = PrivateServer(env, home / "s", t.shell, listen="127.0.0.1:0").__enter__()
        self.server = server
        self.remote = json.loads(server.descriptor.read_text())["remote"]
        self.relay = Relay(urlsplit(self.remote["url"]).port)
        adb("reverse", f"tcp:{self.relay.port}", f"tcp:{self.relay.port}")
        self.url = f"ws://127.0.0.1:{self.relay.port}"

    def close(self):
        adb("reverse", "--remove", f"tcp:{self.relay.port}", check=False)
        self.relay.close()
        if self.own:
            self.server.__exit__(None, None, None)


def play(t):
    computers = [Computer(t, "Alpha", t.server)]
    try:
        computers += [Computer(t, "Bravo"), Computer(t, "Charlie")]
        t.sign_in("Alpha", url=computers[0].url)
        three(t, computers)
    finally:
        for computer in computers:
            computer.close()


def here(t):
    """The shell in front: every server's first terminal has another one."""
    return t.pid(t.state()["pane"])


def swipe(t, dx, pause=0):
    """Three fingers, one above the other, go sideways together."""
    x, y = middle(t)
    fingers = [Finger(t, (x, y + (n - 1) * 60), n + 1) for n in range(3)]
    for _ in range(10):
        together(t, *((finger, dx / 10, 0) for finger in fingers))
        time.sleep(.025)
    time.sleep(pause)
    return fingers


def lift(t, fingers):
    for finger in fingers:
        finger.lift()
    time.sleep(.5)
    t.settle(30)


def three(t, computers):
    t.say("Add two more servers")
    shells, numbers = [here(t)], [t.state()["pane"]]
    for computer in computers[1:]:
        # A server without a terminal does not open by itself: a computer makes its first one.
        with t.guest(computer.name.lower() + "-first", computer.remote["url"], computer.remote["token"]) as first:
            first.wait(lambda: first.state()["ready"], f"{computer.name} has its first terminal", 30)
        choose(t, SERVERS)
        t.wait(lambda: t.has("add-server"), "The server list opens", quiet=True)
        t.settle_page()
        t.tap("add-server")
        form(t, {0: computer.name, 2: computer.url, 3: computer.remote["token"]})
        count = len(shells) + 1
        t.wait(lambda: desktops(t) == count and not t.has("server-card-0") and t.state()["ready"], f"{computer.name} connects and its workspace opens", 60)
        t.settle(30)
        shells.append(here(t))
        numbers.append(t.state()["pane"])
    t.check(len(set(shells)) == 3 and len(set(numbers)) == 1, "All three have a first terminal with the same number, and each is another shell")

    def go(index):
        """Three-finger swipes to a server. Their order is that of connecting, which a new
        start can change: look to the left, then to the right."""
        for way in (1, 1, -1, -1):
            if here(t) == shells[index]:
                return
            lift(t, swipe(t, way * .35 * t.state()["size"][0]))
        t.need(here(t) == shells[index], f"{computers[index].name} is in front")

    swipes(t, shells, go)
    sessions(t, computers, shells)
    separate(t, computers, shells, go)
    lost(t, computers, shells, go)
    browser(t, computers, shells, go)
    go(0)
    t.check(here(t) == shells[0], "The first shell lives on")
    released(t, t.state()["pane"])


def lists(t, window):
    """The rows in the Agents and Sessions lists of one workspace, also of one that is not in front."""
    drawn = t.link.ask("state", window=window)["hits"]["panels"]
    return [sorted(key for key, _ in drawn[f"script-panel-{panel(t, name)}"]["hits"]) for name in ("agents", "sessions")]


def swipes(t, shells, go):
    t.say("Three fingers go through the servers")
    width = t.state()["size"][0]
    go(0)
    pane = t.state()["pane"]
    tell(Graph(t), pane, "SessionStart", "multiserver")  # So the Agents list has a row of the server that is left.
    t.settle(30)
    at = lambda name: min(e.bounds[0] for e in t.elements() if e.name == name)  # Both workspaces are drawn in a swipe.
    edge, button = at("dock-sidebar-edge-0"), at("floating-control-0")
    left, top, wide, high = t.find(f"script-panel-{panel(t, 'sessions')}").bounds
    high *= .6  # A floating button is over the rest.
    fingers = swipe(t, -.35 * width, .3)
    t.shot("swiping")
    waiting = {w["id"]: lists(t, w["id"]) for w in t.windows() if w["desktop"]}
    moved = edge - at("dock-sidebar-edge-0")  # A little less than the fingers: the swipe starts after some travel.
    beside = t.pixels(t.capture(), [left + width - moved, top, wide, high])
    t.check(at("dock-sidebar-edge-0") < edge - 60 and abs(at("floating-control-0") - button) < 1,
            "The side list goes along with the fingers, the floating buttons stay")
    lift(t, fingers)
    t.check(here(t) == shells[1], "To the left: the next server")
    t.check(abs(at("dock-sidebar-edge-0") - edge) < 1, "Everything is back in its place")
    landed = t.pixels(t.capture(), [left, top, wide, high])
    for name, picture in (("list-in-swipe", beside), ("list-landed", landed)):
        picture.save(t.folder / f"{name}.png")
        t.shots.append(f"{name}.png")
    other = sum(max(abs(a - b) for a, b in zip(p, q)) > 60 for p, q in zip(beside.get_flattened_data(), landed.get_flattened_data()))
    t.check(other < 40, f"The next server's side list was right during the swipe already ({other} pixels differ)")
    front = next(w["id"] for w in t.windows() if w["active"])
    agents, servers = lists(t, front)
    t.check(any(f"/t{pane}" in key for key in agents) and waiting[front] == [agents, servers],
            "So were the rows of its Agents list, with the agent on the server that was left")
    lift(t, swipe(t, .35 * width))
    t.check(here(t) == shells[0], "To the right: the one before")
    lift(t, swipe(t, -.04 * width, .3))
    t.check(here(t) == shells[0] and abs(at("dock-sidebar-edge-0") - edge) < 1, "A short swipe goes back")
    go(2)
    fingers = swipe(t, -.35 * width, .3)
    moved = edge - at("dock-sidebar-edge-0")
    t.check(0 < moved < 45, f"Behind the last one the workspace only gives a little ({moved:.0f} points)")
    lift(t, fingers)
    t.check(here(t) == shells[2] and abs(at("dock-sidebar-edge-0") - edge) < 1, "It springs back and does not start over at the first")


def sessions(t, computers, shells):
    t.say("The Sessions list goes to any server")
    widen(t, 150)
    number = panel(t, "sessions")
    keys = lambda: [key for key, _ in t.state()["hits"]["panels"][f"script-panel-{number}"]["hits"]]
    rows = lambda kind: {key for key in keys() if re.fullmatch(rf"{kind}-ws://[\d.:]+(\x1f?-?\$\d+)?", key)}
    t.check(len(rows("server")) == 3, "It lists three servers")
    t.shot("sessions")
    for index in (1, 2, 0):
        port = str(computers[index].relay.port)
        key = next((k for k in keys() if k.startswith("session-") and port in k), None)
        t.need(key, f"{computers[index].name} has a session in the list")
        x, y, w, h = row(t, "sessions", key)
        t.tap((x + w * .4, y + h / 2))
        t.wait(lambda: here(t) == shells[index], f"A tap opens {computers[index].name}")
        t.settle(30)
        t.check(t.has(f"script-panel-{number}") and len(rows("server")) == len(rows("session")) == 3, "The list stays, with a session of every server")
    widen(t, -300)


def separate(t, computers, shells, go):
    t.say("Each server has its own typing, tabs and sizes")
    for index, computer in enumerate(computers):
        go(index)
        straight(t, f"clear; KEPT={computer.name}; echo SAID_$((40+{index}))_한글")
        t.wait(lambda: f"SAID_{40 + index}_한글" in t.text(t.state()["pane"]), f"{computer.name} answers")
    grids = []
    for index in range(3):
        go(index)
        text = t.text(t.state()["pane"])
        t.check([f"SAID_{40 + n}" in text for n in range(3)] == [n == index for n in range(3)], f"{computers[index].name} has only its own")
        grids.append(size(t))
    go(0)
    new_tab(t)
    counts = [len(t.order())]
    for index in (1, 2):
        go_from_new(t, index, shells)
        counts.append(len(t.order()))
    t.check(counts == [2, 1, 1], f"A new tab is on its own server only ({counts})")
    lift(t, swipe(t, .35 * t.state()["size"][0]))
    lift(t, swipe(t, .35 * t.state()["size"][0]))
    t.check(len(t.order()) == 2 and here(t) not in shells, "Coming back shows the tab that was open")
    calm(t)
    main_view(t)
    close(t, t.state()["pane"])
    t.wait(lambda: len(t.order()) == 1 and here(t) == shells[0], "It closes, and the first tab is left")
    calm(t)
    main_view(t)
    no_physics(t)
    t.set_tiling(False)
    t.settle(30)
    x, y, w, h = t.box(t.state()["pane"])
    finger = Finger(t, (x + 60, y + h - 2)).by(0, -250, .8)
    time.sleep(.2)
    finger.lift()
    t.wait(lambda: size(t)[1] < grids[0][1], "Its terminal is made shorter")
    t.settle(30)
    for index in (1, 2):
        go(index)
        t.check(size(t) == grids[index], f"{computers[index].name} keeps its size")


def go_from_new(t, index, shells):
    lift(t, swipe(t, -.35 * t.state()["size"][0]))
    t.need(here(t) == shells[index], "The next server is in front")


def size(t):
    look = t.state()["panes"][str(t.state()["pane"])]
    return look["columns"], look["rows"]


def lost(t, computers, shells, go):
    t.say("Pictures and history on the first server, then its network is cut")
    go(0)
    pane = t.state()["pane"]
    t.gft("pane", "list")  # Its first use types `clear`, which would drop the history.
    straight(t, "clear; i=0; while [ $i -lt 180 ]; do printf 'HISTORY_%03d 한글\\n' $i; i=$((i+1)); done; i=0; while [ $i -lt 50 ]; do echo; i=$((i+1)); done; printf '\\033[H\\033[2J'")
    t.wait(lambda: "HISTORY_179" in t.text(pane, scrollback=True) and "HISTORY" not in t.text(pane), "180 lines go by", 20)
    command, file = from_file(MAGENTA, 9001, 3)
    straight(t, command)
    sees(t, MAGENTA, "A picture from a file on the server is drawn")
    t.check(not file.exists(), "The server read the file, which the phone cannot")
    straight(t, inline(CYAN, 9002, 9))
    sees(t, CYAN, "A picture sent through the terminal is drawn")
    t.shot("pictures")
    go(1)  # Three fingers do nothing on a server that is itself cut off.
    computers[0].relay.cut()
    other = t.state()["pane"]
    straight(t, "echo STILL_$((40+2))")
    t.wait(lambda: "STILL_42" in t.text(other), "The second server goes on meanwhile")
    computers[0].relay.open = True
    time.sleep(1)
    choose(t, SERVERS)
    t.wait(lambda: t.has("server-card-0"), "The server list opens", quiet=True)
    t.settle_page()
    t.wait(lambda: green(t, 0), "The first server connects again by itself", 60)

    t.say("Start the app again: nothing is left in its memory")
    t.relaunch()
    t.wait(lambda: desktops(t) == 3 and not t.has("home-start") and t.state()["ready"], "All three servers connect again", 60)
    t.settle(30)
    go(0)
    calm(t)
    main_view(t)
    for color, name in ((MAGENTA, "file's"), (CYAN, "other")):
        sees(t, color, f"The {name} picture is back")
    t.shot("again")
    straight(t, delete(9002))
    gone(t, CYAN, "Its old number still deletes it")
    straight(t, "echo KEPT_IS_$KEPT")
    t.wait(lambda: "KEPT_IS_Alpha" in t.text(pane), "The shell kept its variable and takes typing")
    history = t.text(pane, scrollback=True)
    t.check(all(f"HISTORY_{n:03} 한글" in history for n in range(180)), "All 180 lines are in the history")


def browser(t, computers, shells, go):
    t.say("A browser on the first server")
    from _graph import Graph
    go(0)
    pane = t.state()["pane"]
    x, y, w, h = t.state()["area"]
    page = _browser.Page.open(t, pane, _browser.serve(t, multiserver="<meta charset=utf-8><title>Remote</title><body style='margin:0;background:#0ff'><h1>Remote 한글</h1>") + "/multiserver.html", (x + 4, y + 4, w - 8, 520))
    page.eval("window.remoteState = 42; 1")
    t.check(page.eval("document.querySelector('h1').textContent") == "Remote 한글", "Its page is loaded on the server")
    t.wait(lambda: covered(t, page.pane) > .5, "The phone shows it", 20)
    t.shot("browser")
    graph = Graph(t)
    names = lambda: json.dumps(graph.rpc(pane, "graph.list")["result"])
    graph.node(pane, name="Remote test node")
    t.wait(lambda: "Remote test node" in names(), "A terminal becomes a graph node")
    denied = graph.connect(pane, 999)
    t.check("error" in denied, "It cannot be wired to a terminal that this server does not have")

    t.say("Disconnect the first server, and connect again")
    choose(t, SERVERS)
    t.wait(lambda: t.has("server-more-0"), "The server list opens", quiet=True)
    t.settle_page()
    t.tap("server-more-0")
    t.wait(lambda: t.has("server-disconnect"), "Its menu opens", quiet=True)
    t.tap("server-disconnect")
    t.wait(lambda: desktops(t) == 2, "Only its workspace goes")
    t.settle_page()
    t.tap("server-select-0")
    t.wait(lambda: desktops(t) == 3 and not t.has("server-card-0"), "It opens again", 40)
    t.settle(30)
    t.wait(lambda: str(page.pane) in t.state()["metadata"], "It is the first server, with its browser")
    t.check(page.eval("window.remoteState") == 42, "The page never noticed")
    t.wait(lambda: covered(t, page.pane) > .5, "Its picture is back", 20)
    t.check("HISTORY_000" in t.text(pane, scrollback=True), "The terminal has its history")
    page.close()
    t.check(t.pid(pane) == shells[0], "The terminal beside it has its shell")


def covered(t, pane):
    """The share of the browser pane that has the page's cyan."""
    data = t.pixels(t.capture(), t.box(pane)).get_flattened_data()
    return sum(all(abs(a - b) < 40 for a, b in zip(p, CYAN)) for p in data) / len(data)
