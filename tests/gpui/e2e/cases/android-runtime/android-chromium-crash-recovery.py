"""A stopped browser, a crashed page and a stuck page each say so on the phone, and
one tap brings the picture back. The case ends only its own guarded browser on the
Mac, with SIGKILL, so macOS makes no crash report.
Not covered: a narrow pane, where the message wraps, and servers on Windows and Linux."""
import os
import signal
import subprocess
import time

from _browser import Page, calm, near, serve
from _touch import released

PLAIN = "<!doctype html><title>Plain</title><body style='background:rgb(20,80,160)'>"


def play(t):
    owner, shell = t.state()["pane"], t.pid(t.state()["pane"])
    page = Page.open(t, owner, serve(t, plain=PLAIN) + "/plain.html")
    page.shows((20, 80, 160), "The page is on the phone")

    t.say("The whole browser stops")
    old = page.host()["pid"]
    os.kill(own(t, old), signal.SIGKILL)
    recover(t, page, "restart", "stopped", 1)
    t.wait(lambda: page.host().get("pid") not in (0, None, old) and page.pages(), "It is a new browser in the same pane", 45)
    page.ready()
    paint(t, page, (160, 80, 20))

    t.say("Only the page's process stops")
    host = own(t, page.host()["pid"])
    for line in subprocess.run(["ps", "-axo", "pid=,ppid=,command="], capture_output=True, text=True).stdout.splitlines():
        pid, parent, command = line.split(None, 2)
        if int(parent) == host and "--type=renderer" in command and "--extension-process" not in command:
            os.kill(int(pid), signal.SIGKILL)
    recover(t, page, "reload", "crashed", 1)
    t.check(page.host()["pid"] == host, "The browser itself went on")
    paint(t, page, (40, 120, 90))

    t.say("A page stuck in a script")
    page.eval("setTimeout(()=>{while(true){}},50);1")
    recover(t, page, "reload", "stuck", 0)
    paint(t, page, (120, 40, 140))
    t.check(t.pid(owner) == shell, "The terminal never noticed")
    page.close()
    released(t, owner)


def own(t, pid):
    """Only ever a browser of this case is ended: its parent is the case's own server."""
    ps = lambda what, of: subprocess.run(["ps", "-o", what + "=", "-p", str(of)], capture_output=True, text=True).stdout.strip()
    t.need("Chromium GPU Host" in ps("command", pid) and str(t.home / "s") in ps("command", ps("ppid", pid)), "The process is this test's own browser")
    return pid


def toasts(t):
    return {e.name for e in t.elements() if e.name.startswith("toast-") and e.shown}


def recover(t, page, button, name, notices):
    """The pane offers one way out; tap it."""
    for toast in toasts(t):
        t.tap(toast.replace("toast", "dismiss-notice"))
        t.wait(lambda: toast not in toasts(t), "The old notice leaves", quiet=True)
        time.sleep(1)  # A keyboard would come now.
        t.check(not t.keyboard() and not t.has("touch-keys"), "Dismissing a notice opens no keyboard")
    names = {kind: f"chromium-{kind}-{page.pane}" for kind in ("restart", "reload")}
    t.wait(lambda: t.has(names[button]), f"The pane offers to {button}", 40)
    t.check(not t.has(names["reload" if button == "restart" else "restart"]), "It offers only that")
    if notices:
        t.wait(lambda: toasts(t), "A notice appears", 5, quiet=True)
    calm(t)
    t.check(len(toasts(t)) == notices, f"{notices or 'No'} notice about it ({len(toasts(t))})")
    x, y, w, h = t.find(names[button]).bounds
    left, top, width, height = t.box(page.pane)
    t.check(x >= left and x + w <= left + width and y + h <= top + height, "The button is whole inside the pane")
    t.shot(name)
    t.tap(names[button])
    t.wait(lambda: not t.has(names[button]), f"A tap on {button} takes the message away", 45)


def paint(t, page, color):
    """The page's next picture reaches the phone."""
    t.wait(lambda: page.pages() and not page.page()["loading"], "The page is loaded", 20, quiet=True)
    page.eval(f"document.body.style.background='rgb{color}';1")
    page.shows(color, "New pictures arrive", seconds=20)
