"""`gft remote connect`, run in a terminal, asks there for the password of an SSH
server that has its own. The app then connects without asking again.

SSH goes to this Mac. `--no-gui` keeps gft from starting an app of its own: this
app gets the file that gft writes."""
from _ssh import OWN, Computer, Typed
from harness import GFT

SETUP = {"client": '[effects]\nprofile = "off"\n'}
PROMPT, WRONG = "Graffitty password for fixture: ", "not-the-password"


def play(t):
    with Computer(t) as far:
        t.need(far.set_password(), "The far computer's server gets a password")
        here = t.pid(t.state()["pane"])
        connect = [str(GFT), "remote", "connect", "--no-gui", "fixture"]

        t.say("Cancel the question")
        with Typed(connect, t.env) as gft:
            gft.answer(PROMPT, "\x03")
            t.check(gft.wait() not in (0, None), f"Ctrl+C ends the command ({gft.code})")

        t.say("Give a wrong password, then the right one")
        with Typed(connect, t.env) as gft:
            gft.answer(PROMPT, WRONG)
            gft.until("Wrong password. Try again.")
            t.check(True, "gft says the password is wrong")
            gft.answer(PROMPT, OWN)
            gft.until("connections.json")
            t.check(OWN not in gft.shown and WRONG not in gft.shown, "The terminal never shows what was typed")
            handoff = next(line.strip() for line in gft.shown.splitlines() if line.strip().endswith("connections.json"))

            t.say("Open it in the app")
            t.args = (*t.args, f"--remote-connections={handoff}")
            t.relaunch()
            t.wait(lambda: t.state()["ready"] and t.pid(t.state()["pane"]) != here, "The window shows the far computer's terminal", 30)
            t.check(all(w["desktop"] for w in t.windows()), "The app asked for nothing")
            t.run("echo FAR-$((40+2))", expect="FAR-42")
            t.shot("connected")
