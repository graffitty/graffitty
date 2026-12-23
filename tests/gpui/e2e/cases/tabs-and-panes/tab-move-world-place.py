SETUP = {"client": '[effects]\nprofile = "off"\n'}  # A still camera.


def scenery(t):
    """The part of the picture with no text: the world through the empty half of the pane."""
    x, y, w, h = t.state()["area"]
    return x + w * .3, y + h * .3, w * .65, h * .6


def play(t):
    t.open_tabs(5)
    t.open_bistro()
    t.say("Select the second tab")
    t.select_tab(1)
    moved, pane = t.state()["tab"], t.state()["pane"]
    t.type('"$GRAFFITTY_BIN" pane rename BRAVO; clear', enter=True)
    t.wait(lambda: t.titles()[1] == "BRAVO", "The second tab reads BRAVO", quiet=True)
    shell = t.pid(pane)
    t.settle(30)
    home, view, columns = t.capture(), t.state()["view"], t.state()["panes"][str(pane)]
    t.select_tab(3)
    # A session has one place in the world, whatever tab is shown.
    t.check(t.changed(home, scenery(t)) < .02, "Another tab shows the same place")
    t.select_tab(1)

    t.say("Drag the second tab to the fourth position")
    t.move(t.find(f"tab-{moved}").at(.3))
    t.press()
    t.move(t.find(f"tab-{t.order()[3]}").at(.9), seconds=1.6)
    held = t.changed(home, scenery(t))
    t.release()
    worst = 0
    t.wait(lambda: t.order()[3] == moved, "The tab bar shows it fourth")
    while t.state()["moving"]:
        worst = max(worst, t.changed(home, scenery(t)))
    t.settle(30)
    t.check(t.state()["tab"] == moved and t.titles()[3] == "BRAVO", "BRAVO is still selected")
    t.check(max(worst, held) < .02, f"The view of the world never jumps ({max(worst, held):.1%} changed)")
    t.check(t.changed(home, scenery(t)) < .02, "It ends in the same place")
    now = t.state()
    t.check(now["view"]["scale"] == view["scale"] and now["view"]["x"] == view["x"] and now["view"]["y"] == view["y"],
            "The camera is where it was")
    t.check((now["panes"][str(pane)]["columns"], now["panes"][str(pane)]["rows"]) == (columns["columns"], columns["rows"]),
            "The terminal keeps its size, so its text is not squeezed")
    t.check(t.pid(pane) == shell, "BRAVO keeps its shell")
    t.shot("moved")
    t.say("Visit the second tab, then BRAVO again")
    for index in (1, 3):
        t.select_tab(index)
        t.check(t.changed(home, scenery(t)) < .02, "It is at the same place")
    t.run("echo $$", pane, str(shell))

    t.say("Another session is somewhere else, so the comparison can tell places apart")
    before = t.state()["workspace"]
    t.action("NewSession")
    t.wait(lambda: t.state()["workspace"] != before and t.state()["ready"], "A new session opens")
    t.settle(60)
    far = t.changed(home, scenery(t))
    t.check(far > .1, f"Its place looks different ({far:.0%} changed)")
    t.shot("another-session")
