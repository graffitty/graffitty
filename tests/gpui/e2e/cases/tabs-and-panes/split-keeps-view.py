"""A split leaves the camera where the user put it: zoomed, panned, or fitted to a pane.

The panes themselves tile again in the same Main View. A split from Main View stays there."""
SETUP = {"client": '[effects]\nprofile = "off"\n'}


def play(t):
    def view():
        return {k: round(v, 2) for k, v in t.settle()["view"].items()}

    def middle(x=.5):
        left, top, width, height = t.state()["area"]
        t.move((left + width * x, top + height / 2))

    def zoom(factor, x=.5):
        middle(x)
        t.pinch(factor)

    def pan():
        middle()
        t.pan(120, 60)

    main = view()
    t.split(t.state()["pane"])
    t.check(view() == main, "A split in Main View stays in Main View")
    ways = {
        "zoomed out": (lambda: zoom(.6), "button"),
        "zoomed in": (lambda: zoom(1.5, .8), "shortcut"),
        "panned": (pan, "shortcut"),
        "every pane fitted": (lambda: t.action("FitToAllPanes"), "button"),
        "one pane fitted": (lambda: t.action("FitToPane"), "shortcut"),
        "overview": (lambda: t.action("Overview"), "shortcut"),
    }
    for name, (go, how) in ways.items():
        t.say(f"Split while {name}")
        go()
        before, panes, pane = view(), len(t.tab_panes()), t.state()["pane"]
        t.check(before != main, "This is not Main View")
        if how == "button":
            t.split(pane, "split_down")
        else:
            t.action("NewPaneBelow")
            t.wait(lambda: len(t.tab_panes()) == panes + 1, "A pane opens", quiet=True)
        t.check(view() == before, f"The view stays ({before} -> {view()})")
        t.check(t.state()["pane"] != pane, "The new pane has the keyboard")
        t.shot(name.replace(" ", "-"))
        t.action("ClosePane")
        t.wait(lambda: len(t.tab_panes()) == panes, "The pane closes", quiet=True)
        if view() != main:  # From Main View it would go back to the view before.
            t.action("FitToMainView")
        t.wait(lambda: view() == main, f"Back in Main View ({view()}, was {main})", quiet=True)
