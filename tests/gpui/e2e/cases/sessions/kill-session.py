"""Kill Session in the Sessions panel's menu: it asks first, Cancel keeps the
session, and a refusal is shown where it was asked.

GPUI only: it has no shared scenario."""
from _apps import alive, new_session, outside, sessions

SETUP = {"client": '[effects]\nprofile = "off"\n[terminal]\ncursor_blink = "off"\n'}


def row(t, session):
    panel = next(n for n, p in t.state()["hits"]["panels"].items() if p["name"] == "sessions")
    return t.button(panel, f"session-shared://local-{session}")


def listed(t, session):
    t.wait(lambda: any(key.endswith(session) for p in t.state()["hits"]["panels"].values() if p["name"] == "sessions" for key, _ in p["hits"]),
           "The Sessions panel lists it", quiet=True)


def ask(t, session):
    """Choose Kill Session in the row's menu."""
    listed(t, session)
    t.click(row(t, session), button="right")
    items = lambda: [e for e in t.elements() if e.shown and "context-menu-" in e.name]
    t.wait(items, "Its menu opens", quiet=True)
    t.shot("menu")
    t.click(items()[-1])
    t.wait(lambda: t.has("close-dialog"), "Kill Session asks first")


def play(t):
    here = t.state()["workspace"]
    for name in ("work", "spare"):
        new_session(t, name)
    work, spare = (sessions(t)[name]["id"] for name in ("work", "spare"))
    pids = {}
    for name, session in (("work", work), ("spare", spare), (None, here)):
        listed(t, session)
        t.click(row(t, session))
        t.wait(lambda: t.state()["workspace"] == session and t.state()["ready"], "The session is shown", quiet=True)
        t.settle()
        pids[name] = t.pid(t.state()["pane"])

    t.say("Ask, then cancel")
    ask(t, work)
    t.shot("asks")
    t.check(alive(pids["work"]), "Its shell runs while it asks")
    t.click("cancel-close")
    t.wait(lambda: not t.has("close-dialog"), "Cancel closes the question")
    t.check("work" in sessions(t) and alive(pids["work"]), "The session and its shell are kept")
    ask(t, work)
    t.keys("escape")
    t.wait(lambda: not t.has("close-dialog"), "Escape closes it too")
    t.check("work" in sessions(t) and alive(pids["work"]), "The session is still kept")

    t.say("Kill it")
    ask(t, work)
    t.click("confirm-close")
    t.wait(lambda: "work" not in sessions(t), "The session is gone")
    t.wait(lambda: not t.has("close-dialog"), "The question closes by itself")
    t.wait(lambda: not alive(pids["work"]), "So is its shell")
    t.check(t.state()["workspace"] == here and alive(pids["spare"]), "This window and the other session stay")

    t.say("The session ends before the answer")
    ask(t, spare)
    outside(t, "session", "kill", "-t", spare)
    t.wait(lambda: all(s["id"] != spare for s in t.state()["sessions"]), "Someone else kills it first", quiet=True)
    t.settle()
    t.need(t.has("close-dialog"), "The question stays")
    plain = t.find("close-dialog").bounds[3]
    t.click("confirm-close")
    t.wait(lambda: t.has("close-dialog") and t.find("close-dialog").bounds[3] > plain + 10, "The refusal shows in the question")
    t.shot("refused")
    t.click("cancel-close")
    t.wait(lambda: not t.has("close-dialog"), "The question closes")
    t.run("echo STILL-$((40+2))", expect="STILL-42")
