"""Connect over real SSH from a server's card: the card asks SSH's questions in
masked fields. Cancel and a wrong password end the attempt and can be repeated;
right answers open the far computer's terminal.

GPUI only: it has no shared scenario. SSH goes to this Mac, not to a second computer."""
import runpy
import time
from pathlib import Path

from _ssh import PASSPHRASE, PASSWORD, Computer

touch = runpy.run_path(str(Path(__file__).parents[1] / "android-simulated/_touch.py"))
page_picture, servers_page, dot = (touch[k] for k in ("page_picture", "servers_page", "dot"))
SETUP = {"client": '[effects]\nprofile = "off"\n'}
FIELD, EYE, CANCEL, SUBMIT = (f"server-ssh-{part}-0" for part in ("answer", "eye", "cancel", "submit"))


def play(t):
    t.allow_message("SSH connection")
    with Computer(t, ask=True, log_lines=60) as far:
        far.save("Far")
        t.relaunch()
        card(t, far)


def question(t, far, known):
    """Wait for the next question in the card; returns it."""
    t.wait(lambda: len(far.asked()) > known and t.has(FIELD), "The card asks", 40, quiet=True)
    return far.asked()[-1].lower()


def card(t, far):
    here = t.pid(t.state()["pane"])
    servers_page(t)

    t.say("Connect, and cancel at the first question")
    t.click("server-select-0")
    t.check("password" in question(t, far, 0), "It shows SSH's question")
    t.need(all(t.has(n) for n in (EYE, CANCEL, SUBMIT)), "With a field, an eye, Cancel and Continue")
    a, b = t.find(CANCEL).bounds, t.find(SUBMIT).bounds
    t.check(a[2:] == b[2:] and a[2] >= 44, f"Both buttons are {a[2]:g} points wide")
    top, _, wide, _ = t.find("server-card-0").bounds
    t.check(top <= t.find(FIELD).bounds[0] and b[0] + b[2] <= top + wide, "They are inside the card")
    t.shot("question")
    t.keys("tab")
    t.keys("enter")
    t.wait(lambda: t.has("server-edit"), "Tab leaves the SSH answer and Enter opens More")
    t.shot("keyboard-actions")
    t.keys("escape")
    t.keys("shift+tab")
    t.wait(lambda: t.has(FIELD) and not t.has("server-edit"), "Shift-Tab returns to the answer")
    t.type("draft")
    t.shot("keyboard-answer")
    t.ask("activate")
    t.click("server-ssh-log-0")
    body, text = "server-ssh-log-body-0", "server-ssh-log-text-0"
    t.wait(lambda: t.has(body) and t.find(text).bounds[3] > 400, "The inner log overflows")
    t.move(t.find("server-ssh-log-0"))
    t.scroll(-5, lines=True)
    time.sleep(.5)
    x, y, w, h = t.find(body).bounds
    t.shot("inner-scrollbar")
    before = t.find(text).bounds[1]
    t.move(x + 30, y + h / 2)
    t.press()
    try:
        t.move(x + 30, y - 35, seconds=.05)
        t.wait(lambda: t.find(text).bounds[1] > before + 150, "A stationary drag scrolls up inside the log")
        t.check(t.find(body).bounds[1] == y, "The outer list stays still")
        t.shot("drag-scroll")
    finally:
        t.release()
    t.click("server-ssh-log-0")
    t.wait(lambda: not t.has(body), "The log folds")
    t.click(CANCEL)
    t.wait(lambda: not t.has(FIELD), "Cancel takes the question away")
    t.check(dot(t, 0) != "green", "The server is not connected")
    t.shot("canceled")

    def masked(name):
        """The typed answer shows as dots until the eye is clicked."""
        dots = page_picture(t, FIELD).tobytes()
        t.click(EYE)
        t.soon(lambda: page_picture(t, FIELD).tobytes() != dots, "The eye shows what was typed")
        t.click("server-more-0")
        t.wait(lambda: t.has("server-edit"), "A menu covers the answer")
        t.keys("escape")
        t.wait(lambda: not t.has("server-edit"), "Return to the prompt")
        t.click(FIELD)
        t.soon(lambda: page_picture(t, FIELD).tobytes() == dots, "The draft returns masked")
        t.shot(name)

    t.say("Connect again, and give a wrong password")
    known = len(far.asked())
    t.click("server-select-0")
    t.check("password" in question(t, far, known), "The same question comes again")
    t.type("wrong")
    masked("password-wrong")
    t.click(SUBMIT)
    t.wait(lambda: not t.has(FIELD), "The question goes away")
    t.wait(lambda: dot(t, 0) != "green" and t.has("server-select-0"), "The card can be used again", 20)
    t.check(any(not w["desktop"] for w in t.windows()), "The Servers page stays open")
    t.shot("wrong")

    t.say("Give the right answers")
    kinds, known = [], len(far.asked())
    open_ = lambda: any(not w["desktop"] for w in t.windows())
    t.click("server-select-0")
    while True:
        def more():
            return not open_() or (len(far.asked()) > known and t.has(FIELD))
        t.wait(more, "SSH asks the next question, or connects", 40, quiet=True)
        if not open_():
            break
        asked = far.asked()[known].lower()
        known += 1
        kind = next((k for k in ("fingerprint", "authenticity", "passphrase", "password") if k in asked), None)
        t.need(kind, f"SSH's question is known ({asked.strip()[:60]})")
        kinds.append("fingerprint" if kind == "authenticity" else kind)
        t.type({"passphrase": PASSPHRASE, "password": PASSWORD}.get(kind, "yes"))
        if kind == "passphrase" and kinds.count(kind) == 1:
            masked("passphrase")
        t.click(SUBMIT)
        t.wait(lambda: not open_() or not t.has(FIELD) or len(far.asked()) > known, "The answer is taken", 20, quiet=True)
    t.check(set(kinds) == {"fingerprint", "passphrase", "password"}, f"It asked about the computer, the key and the account {kinds}")
    workspace_opens(t, far, here)


def workspace_opens(t, far, here):
    t.wait(lambda: all(w["desktop"] for w in t.windows()), "The Servers page closes", 40)
    t.window = None
    t.wait(lambda: t.state()["ready"] and t.pid(t.state()["pane"]) != here, "The window shows the far computer's terminal", 30)
    t.settle()
    t.run('echo "HOME=$HOME" | tr / _', expect=str(far.home).replace("/", "_"))
    t.shot("connected")
