"""`gft remote connect` opens an SSH server that has a password of its own.
Run without a terminal, as an agent does, it cannot ask: the app has to.

SSH goes to this Mac. The app gets the file that `gft remote connect` writes."""
import json
import time

from _ssh import OWN, URL, Computer

SETUP = {"client": '[effects]\nprofile = "off"\n'}


def play(t):
    with Computer(t) as far:
        t.need(far.set_password(), "The far computer's server gets a password")
        handoff = t.home / "handoff.json"
        handoff.write_text(json.dumps({"connections": [{"name": "fixture", "alias": "", "credential_id": URL.replace("ssh://", "ssh:"),
                                                        "transient": True, "url": "ws://127.0.0.1:9", "token": "", "initial_session": ""}]}))
        here = t.pid(t.state()["pane"])
        t.args = (*t.args, f"--remote-connections={handoff}")

        t.say("Open the server as gft remote connect does")
        t.relaunch()
        t.wait(lambda: any(not w["desktop"] for w in t.windows()), "Servers opens to ask for the password", 40)
        t.check(not any("Enter a password" in m["text"] for m in t.state()["messages"]), "No error says to enter a password")
        t.window = next(w["id"] for w in t.windows() if not w["desktop"])
        time.sleep(.5)  # The page has drawn its form.
        t.shot("question")

        t.say("Type it")
        t.type(OWN, enter=True)
        t.wait(lambda: all(w["desktop"] for w in t.windows()), "Typing it, without a click first, connects and closes the page", 40)
        t.window = None
        t.wait(lambda: t.state()["ready"] and t.pid(t.state()["pane"]) != here, "The window shows the far computer's terminal", 20)
        t.run("echo FAR-$((40+2))", expect="FAR-42")
        t.shot("connected")
