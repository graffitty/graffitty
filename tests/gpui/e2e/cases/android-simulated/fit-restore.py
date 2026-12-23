from _touch import TOUCH, double_tap, grid, inside, pan, released, same_view, view_text, zoom

SETUP = TOUCH


def play(t):
    pane = t.state()["pane"]
    title = lambda: t.find(f"pane-header-{pane}").at(.3)
    t.say("Pinch out and pan, then double-tap the title to fit")
    zoom(t, .5)
    pan(t, 60, 40)
    original = t.settle()
    rects, size = original["rects"], grid(t)
    double_tap(t, title())
    seen = [t.state()]
    while len(seen) < 8 or seen[-1]["moving"]:
        seen.append(t.state())
    fitted = t.settle()
    between = [s for s in seen if not same_view(s, original) and not same_view(s, fitted)]
    whole = fitted["view"]["scale"] - original["view"]["scale"]
    t.check(whole > .1 and seen[0]["view"]["scale"] - original["view"]["scale"] < whole / 2, "Fit starts without snapping")
    t.check(len(between) >= 3, f"Fit glides through {len(between)} intermediate views")
    # GPUI has no canvas of its own to resize; the terminal's size is what could change.
    t.check(all(s["panes"][str(pane)]["columns"] == size[0] and s["panes"][str(pane)]["rows"] == size[1] for s in seen),
            "The terminal keeps its size during the fit")
    t.say("Double-tap again to go back")
    double_tap(t, title())
    now = t.settle()
    t.check(same_view(now, original), f"It returns to the exact pan and zoom ({view_text(now)}; was {view_text(original)})")
    t.say("Reverse a fit halfway")
    t.action("FitToPane")
    t.wait(lambda: original["view"]["scale"] + .02 < t.state()["view"]["scale"], "The fit is under way", 2)
    middle = t.state()["view"]["scale"]
    t.action("FitToPane")
    after = t.state()["view"]["scale"]
    t.check(abs(after - middle) < whole / 2, f"It turns back without snapping ({middle:.3f} to {after:.3f})")
    now = t.settle()
    t.check(same_view(now, original), f"It returns to the saved view ({view_text(now)})")
    t.say("Pinch while it fits")
    t.action("FitToPane")
    t.wait(lambda: original["view"]["scale"] + .02 < t.state()["view"]["scale"], "The fit is under way again", 2)
    zoom(t, .8)
    manual = t.state()
    t.check(not same_view(manual, fitted) and not same_view(manual, original), "The pinch leaves a view of its own")
    now = t.settle()
    t.check(same_view(now, manual) and not now["moving"], "The pinch ends the fit for good")
    t.check(now["rects"] == rects and grid(t) == size, "Fit keeps the layout and the terminal's size")
    t.say("Fit to Pane shows the whole pane")
    t.action("FitToPane")
    state = t.settle()
    t.check(inside(state["area"], t.box(pane)), "The complete pane is on screen")
    released(t, pane)
