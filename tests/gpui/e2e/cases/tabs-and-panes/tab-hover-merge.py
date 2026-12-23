import time


def play(t):
    t.labelled_tabs("ALPHA", "BRAVO", "CHARLIE")
    names = ["ALPHA", "BRAVO", "CHARLIE"]
    alpha, bravo, charlie = t.order()
    middle = lambda tab: t.find(f"tab-slot-{tab}").at()
    shown = lambda: t.titles()[t.order().index(t.state()["tab"])]

    def lift():
        t.move(t.find(f"tab-{alpha}").at(.3))
        t.press()

    def content(seconds=.6):
        x, y, w, h = t.state()["area"]
        t.move((x + w * .5, y + h * .45), seconds=seconds)

    t.say("Drag ALPHA onto the middle of CHARLIE and hold still")
    lift()
    t.move(middle(charlie), seconds=.8)
    outlined, slot = 0, t.find(f"tab-slot-{charlie}").bounds
    while not outlined and t.state()["tab"] != charlie:
        accent = t.pixels(t.capture(), slot).get_flattened_data()
        outlined = sum(abs(r - 0x8c) + abs(g - 0xae) + abs(b - 0xe8) < 24 for r, g, b in accent)
    t.check(outlined > 200, "CHARLIE gets an accent outline while it waits to open")
    t.wait(shown_is(t, charlie), "Holding over CHARLIE shows its content", 3)
    t.shot("hover-preview")
    t.say("Press Escape, then release")
    t.keys("escape")
    t.release()
    t.settle()
    t.check(t.titles() == names and shown() == "ALPHA", f"Escape restores ALPHA and the order; nothing merged ({t.titles()})")
    t.say("Drag ALPHA onto CHARLIE again, but move on before it opens")
    lift()
    t.move(middle(charlie), seconds=.3)
    beyond = t.find("new").at(1)
    t.move((beyond[0] + 80, beyond[1]), seconds=.15)
    left, early = time.monotonic(), False
    while time.monotonic() - left < 1:  # Twice the half second that opens a tab.
        early |= shown() == "CHARLIE"
    t.check(not early, "Moving on early does not open CHARLIE")
    t.say("Return to the middle of CHARLIE and hold until it opens")
    t.move(middle(charlie), seconds=.4)
    t.wait(shown_is(t, charlie), "Holding opens CHARLIE", 3)
    bar = t.at
    plain = t.capture()
    t.say("Move down into CHARLIE's content and release")
    content()
    covered = lambda by: t.changed(plain, t.state()["area"], by=by)
    t.soon(lambda: covered(12) > .2, "A blue preview covers CHARLIE's content")
    t.shot("merge-preview")
    t.move(bar, seconds=.4)
    t.soon(lambda: covered(1) < .02, "Moving back to the tab bar cancels the split preview")
    content(.4)
    t.soon(lambda: covered(1) > .2, "The merge preview returns")
    t.release()
    t.wait(lambda: len(t.order()) == 2 and len(t.tab_panes(charlie)) == 2, "ALPHA joins CHARLIE's tab")
    t.settle()
    t.check(t.titles() == ["BRAVO", "ALPHA"], f"Two tabs remain: BRAVO, and the merged tab following focused ALPHA ({t.titles()})")
    a, b = (t.find(f"pane-{pane}").visible for pane in t.tab_panes(charlie))
    t.check(min(a[2], a[3], b[2], b[3]) > 100, "CHARLIE's tab shows the ALPHA and CHARLIE panes")
    t.check(len(t.windows()) == 1, "Still one window")
    t.same_shells()


def shown_is(t, tab):
    return lambda: t.state()["tab"] == tab
