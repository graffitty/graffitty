"""Quit Graffitty with Cmd+Q: it asks once, over every window, and keeps every session.
The Dock's Quit, a logout and a restart ask the same way, and macOS waits for the answer.

Not covered: a real logout. The case sends the same quit request."""
import subprocess
import sys
from pathlib import Path

from harness import free_port

sys.path[:0] = [str(Path(__file__).parents[1] / name) for name in ("sessions", "android-simulated")]
from _apps import App, alive, end_video, quits, sessions  # noqa: E402
from _touch import Relay  # noqa: E402

PORT = free_port()
REMOTE = f'[remote]\nenabled = true\nbind_address = "127.0.0.1"\nport = {PORT}\n'
SETUP = {"server_config": REMOTE}
BUTTONS = "cancel-close", "kill-server", "confirm-close"


def system_quits(t):
    """Ask as the Dock and a logout do."""
    script = f"ObjC.import('AppKit'); $.NSRunningApplication.runningApplicationWithProcessIdentifier({t.process.pid}).terminate"
    done = subprocess.run(["osascript", "-l", "JavaScript", "-e", script], capture_output=True, text=True, timeout=20)
    t.need(done.stdout.strip() == "true", f"macOS asks the app to quit {done.stdout.strip()} {done.stderr.strip()}")


def play(t):
    desks = lambda: [w["id"] for w in t.windows() if w["desktop"]]
    asking = lambda: [w for w in desks() if t.link.ask("state", window=w)["closing"]]

    def focus(window):
        t.window = window
        t.ask("activate")
        t.wait(lambda: t.state()["ready"], "The window has a terminal", quiet=True)
        t.settle()

    def buttons(app=t):
        return [name for name in BUTTONS if app.has(name)]

    first = desks()[0]
    t.action("NewWindow")
    t.wait(lambda: len(desks()) == 2, "Another window opens")
    second = next(w for w in desks() if w != first)
    shells = []
    t.say("Both windows ask about a pane that is still busy")
    for window in (first, second):
        focus(window)
        shells.append(t.pid(t.state()["pane"]))
        t.type("echo BUSY; sleep 600", enter=True)
        t.wait(lambda: "\nBUSY" in t.text(), "A program runs", quiet=True)
        t.keys("cmd+w")
        t.wait(lambda: t.has("close-dialog"), "Closing a busy pane asks first")
        t.check("kill-server" not in buttons(), "This question is about the pane alone")
    t.need(set(asking()) == {first, second}, "Both windows show a question")
    t.shot("pane-dialog")

    t.say("Cmd+Q asks once, in place of both questions")
    t.keys("cmd+q")
    t.wait(lambda: buttons() == list(BUTTONS), "The window in front asks to quit")
    t.wait(lambda: asking() == [second], "The other window's question is gone")
    red = lambda: t.pixels(t.capture(), (*t.find("kill-server").at(.04, .5), 2, 2)).getpixel((1, 1))
    t.wait(lambda: red()[0] > red()[1] + 40, "The question fades in", 3)
    last = []
    t.wait(lambda: last.append(red()) or len(last) > 5 and len(set(last[-5:])) == 1, "The fade ends", 3, quiet=True)
    t.shot("quit-dialog")
    before = t.find("close-dialog").bounds
    t.keys("cmd+q")
    t.settle()
    t.check(asking() == [second] and len(t.elements("close-dialog")) == 1, "A second Cmd+Q shows no second question")
    t.check(t.find("close-dialog").bounds == before and t.process.poll() is None, "The question stays as it was")

    t.say("Cancel")
    t.click("cancel-close")
    t.wait(lambda: not asking(), "Cancel closes the question")
    t.check(sorted(desks()) == sorted((first, second)) and all(map(alive, shells)), "Both windows and both shells stay")
    t.keys("cmd+q")
    t.wait(lambda: asking() == [second], "Cmd+Q asks again")
    t.keys("escape")
    t.wait(lambda: not asking(), "Escape cancels as well")

    t.say("macOS asks it to quit")
    system_quits(t)
    t.wait(lambda: asking() == [second], "The same question opens")
    t.shot("system-quit")
    t.click("cancel-close")
    t.wait(lambda: not asking(), "Cancel closes it")
    system_quits(t)
    t.wait(lambda: asking() == [second], "macOS can request Quit again")
    t.action("CloseWindow")
    t.wait(lambda: not asking(), "Cancelling the native sheet cancels Quit")
    alerts = [entry for entry in t.ask("guard")["blocked"] if entry.startswith("alert ")]
    t.check(alerts == ["alert Quit Graffitty?"], f"AppKit received one Quit question ({alerts})")
    t.check(len(desks()) == 2 and all(map(alive, shells)), "Both windows and shells stay")
    t.keys("ctrl+c")
    t.run("echo STILL-$((40+2))", expect="STILL-42")

    t.say("An app with only a remote session cannot end that server")
    with t.guest("remote", t.remote()["url"], t.remote()["token"]) as away:
        away.wait(lambda: away.state()["workspace"] and away.state()["ready"], "It shows the remote session", 20)
        away.keys("cmd+q")
        away.wait(lambda: away.has("close-dialog"), "Cmd+Q asks")
        away.check(buttons(away) == ["cancel-close", "confirm-close"], f"It offers no Kill Server ({', '.join(buttons(away))})")
        away.shot("remote-dialog")
        away.keys("enter")
        quits(away)
    t.check(all(map(alive, shells)), "The remote session's shells run on")

    t.say("With no session there is nothing to ask about")
    link = Relay(PORT)
    with t.guest("no-session", f"ws://127.0.0.1:{link.port}", t.remote()["token"]) as away:
        away.wait(lambda: away.state()["workspace"] and away.state()["ready"], "It shows the remote session", 20)
        link.cut()
        away.wait(lambda: not any(s["connected"] for s in away.state()["servers"] if not s["local"]), "It loses the server", 20)
        away.keys("cmd+q")
        quits(away, "It quits at once")
    link.close()
    t.check(all(map(alive, shells)), "The shells run on")

    t.say("Detach and Quit when macOS asks again")
    kept = {row["id"] for row in sessions(t).values()}
    system_quits(t)
    t.wait(lambda: asking() == [second], "It asks again after the earlier Cancel")
    end_video(t)
    t.wait(lambda: t.has("confirm-close"), "The question is painted", quiet=True)
    t.click("confirm-close")
    quits(t, "The app quits with both its windows")
    t.check(t.server.process.poll() is None and {row["id"] for row in sessions(t).values()} == kept, "The server keeps every session")
    t.check(all(map(alive, shells)), "Every shell runs on")

    with App(t, "native-quit") as other:
        other.say("Choose Detach and Quit in the native sheet")
        shell = other.pid(other.state()["pane"])
        system_quits(other)
        other.wait(lambda: other.state()["closing"], "The app is waiting for confirmation")
        other.ask("choose-detach")
        other.action("CloseWindow")
        quits(other)
        other.check(other.server.process.poll() is None and alive(shell), "Native Quit keeps the server and shell")
