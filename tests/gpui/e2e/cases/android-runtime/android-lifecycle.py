"""Leaving, ending and updating the app, and losing the network: the same tab, pane
and view come back, output goes on meanwhile, and no key or finger stays held.
Not covered: a VPN route, and Android ending the app for lack of memory."""
import os
import signal
import time
from urllib.parse import urlsplit

from _phone import SERVERS, Gboard, back, choose, leave, pid
from _touch import Finger, Relay, calm, cell, main_view, pan, released, same_view, split, straight, view_text, zoom
from phone import APK, PACKAGE, adb

from _tty import Tty

SETUP = {"connect": False}
TIMEOUT = 600


class Route(Relay):
    """A network that can go silent: nothing arrives, and nobody is told."""
    silent = False

    def carry(self, source, target):
        try:
            while data := source.recv(65536):
                if self.silent:
                    return time.sleep(600)  # This connection stays open and mute for good.
                target.sendall(data)
        except OSError:
            pass
        for link in (source, target):
            try:
                link.shutdown(2)
            except OSError:
                pass


def play(t):
    route = Route(urlsplit(t.remote()["url"]).port)
    adb("reverse", f"tcp:{route.port}", f"tcp:{route.port}")
    try:
        t.sign_in(url=f"ws://127.0.0.1:{route.port}")
        lifecycle(t, route)
    finally:
        adb("reverse", "--remove", f"tcp:{route.port}", check=False)
        route.close()


def lifecycle(t, route):
    first = t.state()["pane"]
    shells = {first: t.pid(first)}
    t.say("Setup: a second tab with two panes, seen from closer by")
    t.open_tabs(2)
    top = t.state()["pane"]
    lower = split(t, top, "split_down")
    shells |= {top: t.pid(top), lower: t.pid(lower)}
    t.check(t.state()["pane"] == lower, "The second pane has the focus")
    calm(t)
    main_view(t)
    zoom(t, 1.4)
    pan(t, 40, -60)
    view = t.settle(30)
    t.check(abs(view["view"]["scale"] - 1) > .1, f"The view is away from Main View ({view_text(view)})")

    t.say("Home for 11 seconds, with a finger holding a selection")
    straight(t, "sleep 3; printf '%s_%s\\n' BG OUTPUT")
    at = cell(t, lower, 3, 0)
    t.tap(at)
    time.sleep(.06)
    finger = Finger(t, at)
    finger.by(30, 0)
    before = pid()
    leave(t)
    finger.lift()
    time.sleep(11)
    back(t)
    t.wait(lambda: "BG_OUTPUT" in shown(t, lower), "Output printed meanwhile is there", 30)
    t.check(pid() == before, "It is the same process")
    calm(t)
    same(t, view, "after Home")
    released(t, first)

    t.say("Through the server list")
    choose(t, SERVERS)
    t.wait(lambda: t.has("home-start"), "The list opens")
    t.settle_page()
    t.enter()
    same(t, view, "after the server list")

    t.say("Disconnect and connect again")
    choose(t, SERVERS)
    t.wait(lambda: t.has("server-more-0"), "The list opens", quiet=True)
    t.settle_page()
    t.tap("server-more-0")
    t.wait(lambda: t.has("server-disconnect"), "Its menu opens", quiet=True)
    t.tap("server-disconnect")
    t.wait(lambda: not t.window_kind(), "The server disconnects")
    t.settle_page()
    t.tap("server-select-0")
    t.enter()
    same(t, view, "after reconnecting")

    t.say("Home, then Android ends the app")
    leave(t)
    restart(t, before)
    t.check("BG_OUTPUT" in t.text(lower), "The terminal has its text")
    same(t, view, "in a new process")
    t.shot("restarted")

    t.say("The same from Main View")
    main_view(t)
    fitted = t.settle(30)
    leave(t)
    restart(t, pid())
    same(t, fitted, "in Main View")

    t.say("Install the app again, as an update")
    before = pid()
    t.process.terminate()
    adb("install", "--no-incremental", "-r", APK, timeout=180)
    restart(t, before)
    same(t, fitted, "after the update")
    t.check(all(t.pid(pane) == shell for pane, shell in shells.items()) and len(t.tab_panes()) == 2, "Every shell lives on, and no pane is double")
    released(t, first)

    outage(t, route, lower)
    two_servers(t, route)

    t.say("The remembered pane closes while the app is away")
    leave(t)
    t.process.terminate()
    os.kill(shells[lower], signal.SIGHUP)  # This case's own shell, on the Mac.
    restart(t, before)
    t.wait(lambda: t.state()["pane"] == top and t.tab_panes() == [top], "Its neighbour has the focus")
    t.type("echo HERE-$((40+2))", enter=True)
    t.wait(lambda: "HERE-42" in t.text(top), "It takes typing")
    released(t, first)


def outage(t, route, pane):
    """The workspace says nothing while it retries; the server list tells."""
    t.say("The network goes silent while the app is away")
    program = Tty(t)
    links = len(route.links)
    leave(t)
    route.silent = True
    time.sleep(2)
    back(t)
    t.wait(lambda: len(route.links) > links, "The app notices that nothing answers, and tries again by itself", 60)
    t.type("lost")
    choose(t, SERVERS)
    t.wait(lambda: t.has("server-card-0"), "The list opens", quiet=True)
    t.settle_page()
    t.check(not green(t), "The server is no longer shown as connected")
    t.shot("offline")
    route.silent = False
    t.wait(lambda: green(t), "The network is back: it connects without a tap", 90)
    t.enter()
    calm(t)
    time.sleep(1)
    t.check(program.received == "", f"Typing from the outage is not sent later ({program.received!r})")
    board = Gboard(t).open()
    board.tap("ok")
    program.got("ok", "New typing arrives once")
    board.close()
    program.finish()
    t.wait(lambda: t.text(pane).strip(), "The shell is back", quiet=True)


def two_servers(t, route):
    """The same server under a second address, which the app keeps apart."""
    t.say("A second server, first with a wrong password")
    main_view(t)
    view = t.settle(30)
    choose(t, SERVERS)
    t.wait(lambda: t.has("add-server"), "The list opens", quiet=True)
    t.settle_page()
    t.tap("add-server")
    form(t, {0: "Second", 2: f"ws://127.0.0.1:{route.port}/second", 3: "wrong"})
    t.wait(lambda: t.has("server-card-1") and not green(t, 1), "Its card is there, not connected", 30)
    t.check(green(t), "The first server stays connected")
    t.shot("wrong-password")
    t.tap("server-more-1")
    t.wait(lambda: t.has("server-edit"), "Its menu opens", quiet=True)
    t.tap("server-edit")
    form(t, {3: t.remote()["token"]})
    opened(t, "The corrected password connects it, and the workspace opens on its own", 2)

    t.say("Back to the list; it stays open")
    t.key("BACK")
    t.wait(lambda: t.has("server-card-1"), "Back shows the server list")
    t.settle_page()
    t.wait(lambda: green(t) and green(t, 1), "Both servers are connected")
    time.sleep(5)
    t.check(t.has("server-card-1"), "The list is still open 5 seconds later")
    t.tap("server-more-1")
    t.wait(lambda: t.has("server-disconnect"), "Its menu opens", quiet=True)
    t.tap("server-disconnect")
    t.wait(lambda: not green(t, 1), "One server disconnects")
    t.check(t.has("server-card-1") and green(t), "The list stays, with the other connected")
    t.settle_page()
    t.tap("server-select-1")
    opened(t, "Connected again, all servers are up, and the workspace opens on its own", 2)

    t.say("Start the app again with both saved")
    leave(t)
    restart(t, pid())
    t.wait(lambda: desktops(t) == 2, "Both servers connect", 30)
    t.check(t.state()["tab"] == view["tab"] and t.state()["pane"] == view["pane"], "The remembered workspace is the one in front")


def form(t, fields):
    """Fill the server form and save it."""
    t.wait(lambda: t.has("server-field-2"), "The form opens", quiet=True)
    t.settle_page()
    for index, text in fields.items():
        t.reveal(f"server-field-{index}", "server-form")
        t.fill(f"server-field-{index}", text, clear=True)
    t.tap("server-save")
    t.wait(lambda: not t.has("server-form"), "The form closes", quiet=True)


def desktops(t):
    return sum(w["desktop"] for w in t.windows())


def opened(t, message, servers=1):
    t.wait(lambda: desktops(t) == servers and not t.has("server-card-0") and t.state()["ready"], message, 40)
    t.settle(30)


def green(t, index=0):
    """Whether a server's card has the green dot of a connected one."""
    card = t.pixels(t.capture(), t.find(f"server-card-{index}").bounds)
    return sum(g > 180 and r < 140 and b < 190 for r, g, b in card.get_flattened_data()) > 20


def shown(t, pane):
    """The terminal's text; none yet while the app connects again after a pause."""
    try:
        return t.text(pane)
    except RuntimeError as error:
        if "has no terminal" not in str(error):
            raise
        return ""


def restart(t, old):
    """Start the app again; it must open the workspace on its own."""
    t.relaunch()
    t.wait(lambda: t.window_kind() and not t.has("home-start") and t.state()["ready"], "The new process signs in and opens the workspace on its own", 40)
    t.check(pid() != old, "It is a new process")
    calm(t)


def same(t, view, when):
    now = t.settle(30)
    t.check(now["tab"] == view["tab"] and now["pane"] == view["pane"], f"Same tab and pane {when}")
    t.check(same_view(now, view), f"Same view {when} ({view_text(view)}, now {view_text(now)})")
