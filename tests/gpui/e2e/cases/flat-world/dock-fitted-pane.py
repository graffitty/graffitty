"""Cmd+B resizes a pane that Cmd+Enter fitted to Main View."""

SETUP = {"client": '[effects]\nprofile = "off"\n[terminal]\ncursor_blink = "off"\n'}


def play(t):
    for world in ("flat-2d", "flat-3d"):
        t.set_world(world)
        t.action("FitToMainView") if t.settle()["framing"] != "Main" else None
        start = t.settle()
        pane = str(start["pane"])
        columns = start["panes"][pane]["columns"]
        t.say(f"{world}: zoom out, then fit the pane with Cmd+Enter")
        t.move(t.find(f"terminal-surface-{pane}").at())
        t.pinch(.5)
        t.check(t.settle()["view"]["scale"] < .9, "The view is zoomed out")
        t.keys("cmd+enter")
        fitted = t.settle()
        t.need(fitted["framing"] == f"Pane({pane})", "Cmd+Enter fits the pane")
        t.need(abs(fitted["view"]["scale"] - 1) < .001, "The pane fills Main View")
        for action in ("hide", "show", "hide", "show"):
            t.say(f"Cmd+B to {action} the panels")
            t.keys("cmd+b")
            end = t.settle()
            view = end["view"]
            t.check(abs(view["scale"] - 1) < .001 and abs(view["x"] - end["area"][0]) < 1 and abs(view["y"]) < 1,
                    f"Main View stays in place at full size: {view}")
            t.check((end["area"][0] == 0) == (action == "hide"), f"Main View takes the free width: {end['area']}")
            now = end["panes"][pane]["columns"]
            t.check(now > columns if action == "hide" else now == columns, f"The terminal reflows to {now} columns")
