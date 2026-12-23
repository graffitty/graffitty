import time

from _touch import TOUCH, released, tap_tab

SETUP = TOUCH


def play(t):
    pane = t.state()["pane"]
    width = lambda tab: t.find(f"tab-slot-{tab}").bounds[2]
    t.say("Fill the bar until its tabs shrink")
    t.open_tabs(9)
    order = t.order()
    tap_tab(t, order[1])
    before = width(order[0])
    t.check(before < 200, f"The tabs are narrower than their full width ({before:.0f})")
    t.say("Tap the second tab's close button")
    t.tap(f"close-tab-{order[1]}")
    t.wait(lambda: len(t.order()) == 8, "The touch closes one tab")
    closed = time.monotonic()
    t.settle()
    held = []
    while time.monotonic() - closed < 1.6:
        held.append(width(order[0]))
    t.check(all(abs(w - before) < 1 for w in held), "The other tabs keep their widths for now")
    t.wait(lambda: width(order[0]) > before + 1, "They widen after about two seconds", 3)
    waited = time.monotonic() - closed
    t.check(1.7 < waited < 2.8, f"The wait is two seconds ({waited:.1f} s)")
    seen = [width(order[0])]
    while len(seen) < 6 or t.state()["moving"]:
        seen.append(width(order[0]))
    t.settle()
    end = width(order[0])
    t.check(end > before + 10, f"The tabs end wider ({before:.0f} to {end:.0f})")
    between = {round(w, 1) for w in seen if before + .5 < w < end - .5}
    t.check(len(between) >= 3, f"They widen smoothly, through {len(between)} widths")
    released(t, pane)
