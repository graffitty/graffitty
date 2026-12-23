"""Drop a tab or a pane on a row of the Sessions panel: it moves to that session
with its shells. On a remote server's row it goes back to where it was.

GPUI only: it has no shared scenario."""
import runpy
from pathlib import Path

from _apps import new_session

remote = runpy.run_path(str(Path(__file__).parents[1] / "remote-control/servers-stay-connected.py"))
Computer, add, choose, sessions, LOCAL = (remote[k] for k in ("Computer", "add", "choose", "sessions", "LOCAL"))
SETUP = {"client": '[effects]\nprofile = "off"\n'}
TIMEOUT = 300


def row(t, server, session):
    name = f"session-{server}-{session}"
    t.wait(lambda: any(n == name for n, _ in t.state()["hits"]["panels"][sessions(t)]["hits"]), f"The panel lists {session}", quiet=True)
    return t.button(sessions(t), name).at()


def play(t):
    far = Computer(t, "Bravo")
    try:
        drops(t, far)
    finally:
        far.close()
        far.server.__exit__(None, None, None)


def drops(t, far):
    home, stay = t.state()["workspace"], t.state()["pane"]
    new_session(t, "Work")
    t.wait(lambda: len(t.state()["sessions"]) == 2, "Another session exists", quiet=True)
    work = next(s["id"] for s in t.state()["sessions"] if s["name"] == "Work")
    t.open_tabs(2)
    tab = t.order()[1]
    one = t.tab_panes(tab)[0]
    two = t.split(one)
    pids = {p: t.pid(p) for p in (stay, one, two)}
    t.click(t.find(f"pane-header-{one}").at(.2))
    t.run("echo TAB-$((40+2))", one, "TAB-42")

    def arrived(session, panes, label):
        if t.state()["workspace"] != session:
            choose(t, LOCAL, session)
        t.wait(lambda: t.state()["workspace"] == session and t.state()["ready"], f"The window shows {label}", 15)
        t.wait(lambda: all(str(p) in t.state()["metadata"] for p in panes), f"{label} has it", 15)
        t.settle()
        t.check(all(t.pid(p) == pids[p] for p in panes), "Its shells are the same")

    t.say("Drop a tab with two panes on Work's row")
    t.drag(t.find(f"tab-{tab}").at(.3), row(t, LOCAL, work), seconds=.35)
    arrived(work, (one, two), "Work")
    t.check(sorted(t.tab_panes(t.state()["tab"])) == sorted((one, two)) and "TAB-42" in t.text(one), "They are still one tab, with its text")
    t.click(t.find(f"pane-header-{two}").at(.2))
    t.run("echo THERE-$((40+2))", two, "THERE-42")
    t.shot("tab-moved")

    t.say("Drop one of its panes on the first session's row")
    t.drag(t.find(f"pane-header-{two}").at(.3), row(t, LOCAL, home), seconds=.35)
    arrived(home, (two,), "The first session")
    t.check(t.pid(stay) == pids[stay], "What was there stays")
    t.click(t.find(f"pane-header-{two}").at(.2))
    t.run("echo HOME-$((40+2))", two, "HOME-42")
    t.shot("pane-moved")

    t.say("Connect to Bravo, and come back")
    add(t, far, 0)
    t.wait(lambda: t.state()["ready"] and t.pid(t.state()["pane"]) not in pids.values(), "The window shows Bravo", 20)
    there = set(t.state()["metadata"])
    choose(t, LOCAL, home)
    t.wait(lambda: t.state()["ready"] and str(two) in t.state()["metadata"], "The window shows this computer again", 15)
    t.settle()
    order, panes = t.order(), {n: t.tab_panes(n) for n in t.order()}
    kept = next(n for n in order if two in panes[n])
    if t.state()["tab"] != kept:
        t.select_tab(order.index(kept))
    for what, grip in (("tab", f"tab-{kept}"), ("pane", f"pane-header-{two}")):
        t.say(f"Drop a {what} on Bravo's row")
        t.drag(t.find(grip).at(.3), row(t, far.url, "$1"), seconds=.35)
        t.settle()
        t.check(t.state()["workspace"] == home and t.order() == order and {n: t.tab_panes(n) for n in order} == panes, f"The {what} goes back to where it was")
        t.check(t.pid(two) == pids[two] and "HOME-42" in t.text(two), "Its shell and text live on")
    t.shot("refused")
    choose(t, far.url)
    t.wait(lambda: t.state()["ready"] and set(t.state()["metadata"]) == there, "Bravo has only its own terminal", 15)
