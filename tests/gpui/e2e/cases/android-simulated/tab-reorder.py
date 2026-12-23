from _touch import TOUCH, Finger, middle, new_tab, released, tap_tab

SETUP = TOUCH


def play(t):
    pane, windows = t.state()["pane"], len(t.windows())
    new_tab(t)
    new_tab(t)
    a, b, c = t.order()
    tap_tab(t, a)
    t.say("Drag the first tab to the end with one finger")
    Finger(t, t.find(f"tab-{a}").at(.4)).to(t.find(f"tab-{c}").at(.9), .5).lift()
    t.wait(lambda: t.order() == [b, c, a], "The finger drag moves the tab to the end")
    t.settle()
    t.check(t.state()["tab"] == a, "The dragged tab stays selected")
    t.check(len(t.state()["metadata"]) == 3 and len(t.windows()) == windows, "Reordering creates no panes or windows")
    t.run("printf 'ORDER_%s\\n' SURVIVES", pane, "ORDER_SURVIVES")
    t.say("Hold the tab over another one until that opens")
    finger = Finger(t, t.find(f"tab-{a}").at(.4)).to(t.find(f"tab-{b}").at(.5), .5)
    t.wait(lambda: t.state()["tab"] == b, "Holding a dragged tab over another tab opens it", 3)
    t.say("Carry it into the workspace and let go")
    finger.to(middle(t), .5)
    t.shot("merge-preview")
    finger.lift()
    t.wait(lambda: len(t.order()) == 2, "Releasing merges the dragged tab")
    t.settle()
    t.check(len(t.tab_panes(b)) == 2 and pane in t.tab_panes(b) and len(t.state()["metadata"]) == 3,
            "The merged tab holds both panes and every terminal")
    released(t, pane)
