from _touch import TOUCH, new_tab, pan, released, same_view, tap_tab, view_text, zoom

SETUP = TOUCH


def play(t):
    first, pane = t.state()["tab"], t.state()["pane"]
    t.say("Pinch and pan the first tab")
    zoom(t, .5)
    pan(t, 70, 40)
    one = t.settle()
    second = new_tab(t)
    t.say("Give the second tab another view")
    zoom(t, .75)
    pan(t, -60, 30)
    two = t.settle()
    t.check(abs(one["view"]["scale"] - two["view"]["scale"]) > .1, f"The views differ ({view_text(one)}; {view_text(two)})")
    for turn in range(1, 4):
        t.say(f"Tap between the tabs: turn {turn}")
        now = tap_tab(t, first)
        t.check(same_view(now, one), f"The first tab remembers its pan and zoom ({view_text(now)})")
        now = tap_tab(t, second)
        t.check(same_view(now, two), f"The second tab remembers its own ({view_text(now)})")
    t.check(len(t.state()["metadata"]) == 2, "Switching creates no terminals")
    released(t, pane)
