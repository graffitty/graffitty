"""Connect to a saved SSH server from the Sessions panel. Without a question the
Servers page never opens; with one it opens on the question, with the keyboard in it.

GPUI only: it has no shared scenario. SSH goes to this Mac, not to a second computer."""
import runpy
import time
from pathlib import Path

from _ssh import PASSWORD, URL, Computer

stay = runpy.run_path(str(Path(__file__).with_name("servers-stay-connected.py")))
sessions, listed, choose, LOCAL = (stay[k] for k in ("sessions", "listed", "choose", "LOCAL"))
SETUP = {"client": '[effects]\nprofile = "off"\n'}
FIELD = "server-ssh-answer-0"


def shell(state):
    # A switch can replace the pane between two state queries.
    if state["ready"]:
        return state["metadata"].get(str(state["pane"]), {}).get("pid")


def play(t):
    with Computer(t) as far:
        far.save("Development server")
        t.relaunch()
        here = t.pid(t.state()["pane"])

        t.say("Connect without a question")
        connect(t)
        shown, pages = set(), 0
        def arrives():
            nonlocal pages
            now = t.state()
            shown.add(str(listed(t, URL).get("progress") or ""))
            pages += any(not w["desktop"] for w in t.windows())
            return shell(now) not in (None, here)
        t.wait(arrives, "The window shows the far computer's terminal", 45)
        t.check(shown - {""}, f"The panel showed the progress {sorted(shown - {''})}")
        t.check(not pages and not far.asked(), "The Servers page never opened, and SSH asked nothing")
        group = listed(t, URL)
        t.check(group["name"] == "Development server" and group["connected"] and group["sessions"], "The panel lists the server by its saved name, with its session")
        t.settle()
        t.run("echo FAR-$((40+2))", expect="FAR-42")
        t.shot("connected")

        t.say("Start the app again, now with a password")
        choose(t, LOCAL)
        t.wait(lambda: shell(t.state()) == here, "This computer's terminal is shown", 15, quiet=True)
        t.settle()
        far.password.touch()
        time.sleep(11)  # SSH keeps a finished connection for 10 s, and would not ask again.
        t.relaunch()
        if not listed(t, URL)["connected"] and not far.asked():
            connect(t)
        t.wait(lambda: any(not w["desktop"] for w in t.windows()), "The Servers page opens for the question", 40)
        t.window = next(w["id"] for w in t.windows() if not w["desktop"])
        t.wait(lambda: t.has(FIELD), "It shows the question", quiet=True)
        t.check(far.asked()[-1].strip() == "fixture account password:", "SSH asks for the account's password")
        t.shot("question")
        t.type(PASSWORD, enter=True)
        t.wait(lambda: all(w["desktop"] for w in t.windows()), "Typing it, without a click first, connects and closes the page", 40)
        t.window = None
        t.wait(lambda: t.state()["ready"] and "FAR-42" in t.text(), "The same far terminal is back, with its text", 20)


def connect(t):
    key = f"connect-{URL}"
    x, y = t.find("dock-sidebar-edge-0").at()
    if x < 200:  # A narrow panel has no room for the button.
        t.drag((x, y), (x + 230, y))
        t.settle()
    t.wait(lambda: any(n == key for n, _ in t.state()["hits"]["panels"][sessions(t)]["hits"]), "The Sessions panel offers Connect")
    t.click(t.button(sessions(t), key))
