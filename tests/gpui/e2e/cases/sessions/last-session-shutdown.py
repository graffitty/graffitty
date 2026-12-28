"""Closing the last pane ends its session, and the last session ends the server.
Every way to close it runs on a fresh app and server. Kill Server and Detach are
in tabs-and-panes/window-close-policy. The Windows case of the same name watches
process handles and PowerShell: this one runs on the Mac, with /bin/sh."""
import json

from _apps import App, Peer, alive, end_video, new_session, outside, quits, server_ends, sessions

CALM = '[effects]\nprofile = "off"\n'
SETUP = {"client": CALM}


def ended(t):
    return t.process.poll() is not None


def closed(t, gone):
    """An idle pane may close at once; answer the question when one comes."""
    def step():
        if ended(t):
            return True
        try:
            return t.state()["closing"] or gone()
        except (RuntimeError, OSError):  # It quit between the two requests.
            return ended(t)
    t.wait(step, "The close is under way", quiet=True)
    if not ended(t):
        try:
            if t.state()["closing"]:
                t.shot("asks")
                t.keys("enter")
        except (RuntimeError, OSError):
            pass


def session_a(t, tabs=2):
    """Session main: two panes in its first tab, and another tab."""
    first = t.state()["pane"]
    second = t.split(first)
    if tabs == 2:
        t.open_tabs(2)
        t.select_tab(0)
    return [first, second, *(t.tab_panes(t.order()[1]) if tabs == 2 else [])]


def pane_route(t, close):
    """Close one pane after another; only the last one ends the session."""
    panes = session_a(t)
    pids = {p: t.pid(p) for p in panes}
    watcher = Peer(t)  # Another client must not keep the server alive.
    heard = watcher.listen()
    for left, pane in zip((2, 1), panes[:2][::-1]):
        if t.state()["pane"] != pane:
            t.click(t.find(f"pane-header-{pane}").at(.2))
        close(t, pane)
        closed(t, lambda: str(pane) not in t.state()["metadata"])
        t.wait(lambda: str(pane) not in t.state()["metadata"], f"t{pane} is gone, {left} left")
        t.soon(lambda: not alive(pids[pane]), "Its shell has ended")
        t.check(all(t.pid(p) == pids[p] and alive(pids[p]) for p in panes if str(p) in t.state()["metadata"]), "The other shells run on")
        t.check(t.server.process.poll() is None and list(sessions(t)) == ["main"], "The session and its server stay")
        t.settle()
    last = panes[2]
    t.run("echo STILL_$((40+2))", last, "STILL_42")
    close(t, last)
    closed(t, lambda: False)
    quits(t)
    server_ends(t, pids.values())
    t.soon(lambda: any(m.get("type") == "session_closed" and m["workspace"] == watcher.workspace for m in list(heard)),
           "The other client hears that the session closed")
    watcher.close()


def tab_route(t, close):
    """The last tab, with two panes in it."""
    pids = [t.pid(p) for p in session_a(t, tabs=1)]
    close(t, t.state()["tab"])
    closed(t, lambda: False)
    quits(t)
    server_ends(t, pids)


ROUTES = {
    "pane-control": (pane_route, lambda t, pane: t.header(pane, "close")),
    "pane-shortcut": (pane_route, lambda t, pane: t.keys("cmd+w")),
    "shell-exit": (pane_route, lambda t, pane: t.type("exit", enter=True)),
    "end-of-input": (pane_route, lambda t, pane: t.keys("ctrl+d")),
    "tab-control": (tab_route, lambda t, tab: t.click(f"close-tab-{tab}")),
    "tab-shortcut": (tab_route, lambda t, tab: t.keys("cmd+alt+w")),
}


def other_sessions(t):
    """Session main ends while session B lives on."""
    first = t.state()["pane"]
    shell = t.pid(first)
    t.say("Close session main while B is detached")
    window = t.windows()[0]["id"]
    new_session(t, "B")
    b = Peer(t, "B")
    kept = b.topology["panes"][0]
    b.close()
    t.run("exit", first)
    t.wait(lambda: t.state()["workspace"] != "$1" and t.state()["ready"], "The window goes to session B")
    t.settle()
    t.check([w["id"] for w in t.windows()] == [window], "It is the same window")
    t.check(t.state()["pane"] == kept["id"] and t.pid(kept["id"]) == kept["pid"], "It shows B's own shell")
    t.check(list(sessions(t)) == ["B"] and not alive(shell), "Session main and its shell are gone")
    refused = outside(t, "session", "has", "-t", "main", ok=False)
    t.check(refused.returncode != 0, "`gft session has` cannot find it")
    t.shot("goes-to-b")
    t.run("echo B-$((40+2))", kept["id"], "B-42")

    t.say("Close a session while B has a window of its own")
    t.action("NewWindow")
    t.wait(lambda: len([w for w in t.windows() if w["desktop"]]) == 2, "Another window opens")
    new = next(w["id"] for w in t.windows() if w["id"] != window and w["desktop"])
    t.window = new
    t.wait(lambda: t.state()["ready"], "It has a terminal", quiet=True)
    its = t.pid(t.state()["pane"])
    t.type("exit", enter=True)
    t.soon(lambda: [w["id"] for w in t.windows() if w["desktop"]] == [window], "Its window closes: no other session is left to show", 5)
    t.window = window
    t.soon(lambda: not alive(its), "Its shell has ended")
    t.check(t.pid(kept["id"]) == kept["pid"] and t.state()["workspace"] != "", "B's window goes on")

    t.say("Kill sessions from another program")
    new_session(t, "C")
    c = Peer(t, "C")
    c.send(type="create", kind="pane", session=c.topology["panes"][0]["id"], request=1)
    pids = [p["pid"] for p in c.until(lambda m: m.get("type") == "topology" and len(m["panes"]) == 2)["panes"]]
    c.close()
    outside(t, "session", "kill", "-t", "C")
    t.soon(lambda: not any(map(alive, pids)), "Killing C ends both its shells")
    t.check(list(sessions(t)) == ["B"] and alive(kept["pid"]), "B stays")
    end_video(t)
    outside(t, "session", "kill", "-t", "B")
    t.check(True, "Killing the last session succeeds")
    quits(t)
    server_ends(t, [kept["pid"]])


def monitor_group(t):
    """The same, for a session shown in two Multi-Monitor windows on one display."""
    first, shell = t.windows()[0]["id"], t.pid(t.state()["pane"])
    desks = lambda: {w["id"] for w in t.windows() if w["desktop"]}
    t.action("NewWindow")
    t.wait(lambda: len(desks()) == 2, "Session B has a window of its own")
    b = (desks() - {first}).pop()
    t.wait(lambda: t.link.ask("state", window=b)["ready"], "It has a terminal", quiet=True)
    kept = t.link.ask("state", window=b)
    t.window = first
    t.ask("activate")
    t.menu("Multi-Monitor")
    t.wait(lambda: any(not w["desktop"] for w in t.windows()), "The Multi-Monitor dialog opens", quiet=True)
    t.window = next(w["id"] for w in t.windows() if not w["desktop"])
    t.click(t.find("monitor-enabled").at(.05))
    # It suggests one window for each display of this computer.
    t.click("monitor-count")
    t.keys("end")
    t.keys("backspace")
    t.keys("backspace")
    t.type("2")
    t.shot("multi-monitor")
    t.click("monitor-apply")
    t.window = first
    t.wait(lambda: len(desks()) == 3, "The first session has two windows")
    t.ask("activate")
    t.type("exit", enter=True)
    t.wait(lambda: desks() == {b}, "Both of its windows close, and only B's is left")
    t.soon(lambda: not alive(shell), "Its shell has ended")
    t.window = b
    now = t.state()
    t.check(now["workspace"] == kept["workspace"] and now["pane"] == kept["pane"] and t.pid(now["pane"]) == kept["metadata"][str(kept["pane"])]["pid"],
            "B's window shows the same shell")
    t.run("echo B-$((40+2))", now["pane"], "B-42")


def detached(t):
    """The last shell exits after its window was detached, then start again."""
    pane, go = t.state()["pane"], t.home / "go"
    old, shell = t.server.process.pid, t.pid(pane)
    t.type(f"while [ ! -e {go} ]; do sleep .1; done; exit", enter=True)
    t.action("CloseWindow")
    t.wait(lambda: t.has("confirm-close"), "The window asks", quiet=True)
    t.keys("enter")
    quits(t, "Detaching the last window quits the app")
    t.check(t.server.process.poll() is None and alive(shell) and list(sessions(t)) == ["main"], "The session runs without a window")
    go.touch()
    server_ends(t, [shell])

    t.say("Start the app again: it starts a server by itself")
    t.session = ""
    try:
        t.launch()
        now = json.loads(t.server.descriptor.read_text())
        t.check(now["pid"] != old, "It is a new server")
        t.check(len(sessions(t)) == 1 and len(t.state()["metadata"]) == 1, "It has one session with one pane")
        fresh = t.pid(t.state()["pane"])
        t.check(fresh != shell, "The shell is a new one")
        t.run("echo AGAIN-$((40+2))", expect="AGAIN-42")
        t.check("while [" not in t.text(scrollback=True), "Nothing of the closed pane comes back")
        t.shot("again")
        t.type("exit", enter=True)
        quits(t)
        t.soon(lambda: not alive(now["pid"]) and not alive(fresh) and not t.server.descriptor.exists(), "That server ends as well", 5)
    finally:
        if t.server.descriptor.exists():
            outside(t, "server", "stop", "--kill-sessions", ok=False)


def play(t):
    for name, (route, close) in ROUTES.items():
        t.say(f"Close the last pane by {name.replace('-', ' ')}")
        with App(t, name, client=CALM) as app:
            route(app, close)
    t.say("The last shell exits with no window open")
    with App(t, "detached", client=CALM) as app:
        detached(app)
    t.say("End a session shown in a Multi-Monitor group, while B has a window")
    with App(t, "multi-monitor", client=CALM) as app:
        monitor_group(app)
    other_sessions(t)
