"""What closing a window does: the last one asks, the others detach.
The window's red button runs the same code as the Close Window action used here."""
import sys
from pathlib import Path

from harness import free_port

sys.path.insert(0, str(Path(__file__).parents[1] / "sessions"))
from _apps import App, Peer, alive, end_video, new_session, quits, server_ends, sessions  # noqa: E402

REMOTE = f'[remote]\nenabled = true\nbind_address = "127.0.0.1"\nport = {free_port()}\n'
SETUP = {"server_config": REMOTE}
BUTTONS = "cancel-close", "kill-server", "confirm-close"


def asks(t, buttons=BUTTONS):
    t.action("CloseWindow")
    t.wait(lambda: t.has("close-dialog"), "Closing the last window asks first")
    shown = [name for name in BUTTONS if t.has(name)]
    t.check(shown == list(buttons), f"It offers {', '.join(buttons)} ({', '.join(shown)})")


def play(t):
    desks = lambda: {w["id"] for w in t.windows() if w["desktop"]}
    first = t.windows()[0]["id"]
    home, shell = t.state()["workspace"], t.pid(t.state()["pane"])

    def another():
        known = desks()
        t.action("NewWindow")
        t.wait(lambda: desks() - known, "Another window opens")
        new = (desks() - known).pop()
        t.window = new
        t.wait(lambda: t.state()["ready"], "It has a terminal", quiet=True)
        return new, t.state()["workspace"], t.pid(t.state()["pane"])

    def detaches(window, label):
        """It closes at once: no dialog is ever painted in it."""
        t.window, asked = window, False
        t.action("CloseWindow")
        def gone():
            nonlocal asked
            try:
                asked |= window in desks() and t.has("close-dialog")
            except RuntimeError:  # It closed between the two requests.
                pass
            return window not in desks()
        t.wait(gone, f"{label} closes")
        t.window = None
        t.check(not asked, "It does not ask while another window is open")

    ids = lambda: {row["id"] for row in sessions(t).values()}
    t.say("Close a second, idle window")
    second, its_session, its_shell = another()
    detaches(second, "The second window")
    t.check(its_session in ids() and alive(its_shell), "Its session and shell stay")
    t.check(alive(shell), "The other session is untouched")

    t.say("Close the first window while another stays")
    t.window = first
    t.split(t.state()["pane"])
    last, last_session, last_shell = another()
    detaches(first, "The first window")
    t.check(home in ids() and alive(shell), "Its session and shell stay")
    t.window = last
    t.wait(lambda: t.state()["ready"], "The other window goes on", quiet=True)

    t.say("The last window asks. Look at the dialog")
    asks(t)
    t.shot("close-dialog")
    panel, buttons = t.find("close-dialog").bounds, [t.find(name).bounds for name in BUTTONS]
    t.check(all(b[0] >= panel[0] and b[1] >= panel[1] and b[0] + b[2] <= panel[0] + panel[2] and b[1] + b[3] <= panel[1] + panel[3] for b in buttons),
            "Every button is inside the dialog")
    t.check(all(a[0] + a[2] < b[0] for a, b in zip(buttons, buttons[1:])), "Cancel, Kill Server and Detach are apart, in this order")
    t.check(panel[3] < 260, f"It is no taller than its text needs ({panel[3]:.0f} pt)")
    t.say("Escape, Cancel by mouse, and Cancel by keyboard")
    closed = lambda: not t.has("close-dialog")
    t.keys("escape")
    t.wait(closed, "Escape cancels")
    asks(t)
    t.click("cancel-close")
    t.wait(closed, "A click on Cancel cancels")
    asks(t)
    t.keys("tab")
    t.shot("cancel-selected")
    t.keys("enter")
    t.wait(closed, "Tab goes from Detach to Cancel, and Return presses it")
    t.check(desks() == {last} and alive(last_shell), "The window and its shell stay")

    if sys.platform == "darwin":
        t.say("Repeat Close while the last window is asking")
        asks(t)
        t.action("CloseWindow")
        # The native guard answers the AppKit sheet with Escape.
        t.wait(closed, "Cancelling the native sheet clears the original question")
        alerts = [entry for entry in t.ask("guard")["blocked"] if entry.startswith("alert ")]
        t.check(alerts == ["alert Close window?"], f"AppKit received one question ({alerts})")
        t.check(desks() == {last} and alive(last_shell), "The last window and shell stay")

    t.say("A client on the network may not end the server")
    peer = Peer(t, last_session, url=t.remote()["url"])
    reply = peer.ask("close_server")
    peer.close()
    t.check(reply.get("error", {}).get("code") == "forbidden", f"The server refuses it ({reply.get('error')})")

    t.say("A window on another server cannot end that server")
    with t.guest("remote", t.remote()["url"], t.remote()["token"]) as away:
        away.wait(lambda: away.state()["workspace"] and away.state()["ready"], "It shows the remote session", 20)
        asks(away, ("cancel-close", "confirm-close"))
        away.shot("remote-dialog")
        away.keys("escape")
        away.wait(lambda: not away.has("close-dialog"), "Escape cancels", quiet=True)

    t.say("In the last window, press Return: Detach")
    asks(t)
    end_video(t)
    t.keys("enter")
    quits(t, "The app quits with its last window")
    t.check(t.server.process.poll() is None and {home, its_session, last_session} <= ids(), "The server keeps every session")
    t.check(all(map(alive, (shell, its_shell, last_shell))), "Every shell runs on")

    if sys.platform == "darwin":
        with App(t, "native-detach") as other:
            other.say("Choose Detach in the native sheet")
            shell = other.pid(other.state()["pane"])
            asks(other)
            other.ask("choose-detach")
            other.action("CloseWindow")
            quits(other)
            other.check(other.server.process.poll() is None and alive(shell), "Native Detach keeps the server and shell")

    with App(t, "kill-server") as other:
        other.say("In a fresh app with a detached session, choose Kill Server")
        shown = other.pid(other.state()["pane"])
        new_session(other, "BEHIND")
        behind = Peer(other, "BEHIND")
        shells = [shown, *(pane["pid"] for pane in behind.topology["panes"])]
        behind.close()
        other.check(len(set(shells)) == 2, "Two sessions run, one of them detached")
        asks(other)
        other.keys("tab")
        other.keys("tab")
        other.shot("kill-selected")
        other.keys("enter")
        quits(other)
        server_ends(other, shells)
