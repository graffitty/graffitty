import time

from _touch import TOUCH, Finger, calm, cell, clipboard, released

SETUP = TOUCH


def play(t):
    pane, pid = t.state()["pane"], t.pid(t.state()["pane"])
    t.type("printf '\\033[2J\\033[5;5HSELECT_한글_😀_ONE\\033[6;5HSELECT_TWO\\n'", enter=True)
    t.wait(lambda: "SELECT_TWO\n" in t.text(pane) + "\n" and "%s" not in t.text(pane), "The Unicode lines arrive")
    calm(t)
    t.say("Double-tap and drag across both lines")
    clipboard(t, "BEFORE")
    start = cell(t, pane, 4, 4)
    t.tap(start)
    time.sleep(.06)
    finger = Finger(t, start).to(cell(t, pane, 16, 5), .4)
    t.shot("selecting")
    finger.lift()
    t.wait(lambda: t.has("touch-selection-copy"), "Lifting shows the copy pill")
    t.settle()
    t.shot("selected")
    t.tap("touch-selection-copy")
    t.wait(lambda: clipboard(t) != "BEFORE", "The pill copies", 3)
    copied = clipboard(t)
    t.check("SELECT_한글_😀_ONE" in copied and "SELECT_TWO" in copied, f"Both lines are copied, Korean and emoji intact ({copied!r})")
    t.check(t.pid(pane) == pid and len(t.state()["metadata"]) == 1, "Selecting starts no new terminal")
    released(t, pane)
