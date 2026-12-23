from _touch import TOUCH, new_tab, no_physics, released, split, tap_tab, tiling

SETUP = TOUCH


def play(t):
    first, pane = t.state()["tab"], t.state()["pane"]
    t.say("A tiled tab and a floating tab")
    tiling(t, True)
    split(t, pane)
    tiled = t.settle()["rects"]
    second = new_tab(t)
    no_physics(t)
    split(t, t.state()["pane"], "split_down")
    tiling(t, False)
    floating = t.settle()["rects"]
    pids = {p: t.pid(p) for tab in (first, second) for p in t.tab_panes(tab)}
    for turn in range(1, 4):
        t.say(f"Tap between them: turn {turn}")
        state = tap_tab(t, first)
        t.check(t.tab_layout()["enabled"] and state["rects"] == tiled, "The first tab keeps its tile layout")
        state = tap_tab(t, second)
        t.check(not t.tab_layout()["enabled"] and state["rects"] == floating, "The second tab keeps its floating panes in place")
    t.check(all(t.pid(p) == pid for p, pid in pids.items()), "Every terminal is still alive")
    released(t, pane)
