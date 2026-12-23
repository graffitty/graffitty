SETUP = {"client": '[effects]\nprofile = "off"\n'}


def play(t):
    pane = t.state()["pane"]
    t.set_tiling(False)
    pid, rects = t.pid(pane), t.state()["rects"]
    t.open_tabs(2)
    t.select_tab(0)
    main = t.settle()["view"]
    for world in ("flat-3d", "flat-2d"):
        t.set_world(world)
        t.settle()
        gestures(t, world, main)
    t.check(t.state()["rects"] == rects, "The panes are where they were")
    t.check(t.pid(pane) == pid, "The shell is the same process")


def gestures(t, world, main):
    view = lambda: t.state()["view"]
    left, top, width, height = t.state()["area"]
    middle = left + width / 2, top + height / 2

    def pinch(factor, at=middle, by=(0, 0)):
        """One update of a held pinch: scale about `at`, which moves by `by`."""
        t.at = at
        t.send(dict(type="pinch", x=at[0], y=at[1], delta=factor - 1, dx=by[0], dy=by[1], phase="moved"))

    def at_main(message):
        state = t.state()
        now, main_navigation = state["view"], "Navigation { scale: 1.0, offset: [0.0, 0.0], departure_scale: None }"
        t.check(all(abs(now[k] - main[k]) < .1 for k in "xy") and abs(now["scale"] - main["scale"]) < 1e-4,
                f"{message}: exactly Main View ({now['scale']:.4f}, {now['x']:.1f}, {now['y']:.1f})")
        t.check(state["framing"] == "Main" and state["navigation"] == main_navigation, f"{message}: Main View is the saved view")

    def show_main():
        # The command returns to the earlier view when Main View already shows.
        if abs(view()["scale"] - 1) > 1e-4 or abs(view()["x"] - main["x"]) > .1 or abs(view()["y"] - main["y"]) > .1:
            t.action("FitToMainView")
        t.settle()

    def return_trip():
        t.select_tab(1)
        t.select_tab(0)
        t.settle()

    t.say(f"{world}: pinch out, then back close to Main View")
    show_main()
    pinch(.8)
    t.wait(lambda: view()["scale"] < .9, "A clearly different size is not pulled to Main View")
    pinch(.98 / .8)
    t.wait(lambda: abs(view()["scale"] - 1) < 1e-4, "It snaps while the fingers still move")
    at_main("After the snap")
    t.say("Keep pinching: Main View holds, then lets go")
    scale = .98
    pinch(1.015)
    scale *= 1.015
    t.capture(draw=True)
    at_main("After a small further pinch")
    for _ in range(14):
        pinch(1.015)
        scale *= 1.015
    t.wait(lambda: abs(view()["scale"] - scale) < 1e-3, f"Small steps add up and escape to {scale:.3f}")
    stopped = t.settle()["view"]
    t.check(abs(stopped["scale"] - scale) < 1e-3, "Stopping causes no late correction")
    return_trip()
    t.check(abs(view()["scale"] - scale) < 1e-3, "The tab remembers the escaped view")

    t.say("Near Main View's size but away from its centre")
    show_main()
    pinch(.8, middle, (200, 0))
    t.wait(lambda: abs(view()["scale"] - .8) < 1e-3, "The view zooms out and moves", quiet=True)
    before, held = view(), (middle[0] + 200, middle[1])
    spot = [(held[0] - before["x"]) / before["scale"], (held[1] - top - before["y"]) / before["scale"]]
    pinch(.98 / .8, held, (12, -8))
    t.wait(lambda: abs(view()["scale"] - .98) < 1e-3, "It does not snap")
    now = t.settle()["view"]
    shown = [now["x"] + spot[0] * now["scale"], top + now["y"] + spot[1] * now["scale"]]
    off = max(abs(shown[0] - held[0] - 12), abs(shown[1] - held[1] + 8))
    t.check(off < 2, f"The point between the fingers stays between them ({off:.2f} px off)")

    t.say("Zoom and move together near Main View")
    show_main()
    pinch(.8)
    pinch(.98 / .8, middle, (6, 4))
    t.wait(lambda: abs(view()["scale"] - 1) < 1e-4, "It snaps when both size and place are near")
    at_main("After zooming and moving")
    for _ in range(20):
        pinch(1, middle, (5, 0))
    t.wait(lambda: abs(view()["x"] - main["x"]) > 50, "Moving alone, in the same pinch, pulls free")

    t.say("Drag the view away with the right button, then back near Main View")
    show_main()
    t.pan(100, 0, middle)
    t.settle()
    t.check(abs(view()["x"] - main["x"]) > 50, "A deliberate drag leaves Main View")
    t.pan(-90, 0, middle)
    t.settle()
    at_main("Dragging back near it")
    return_trip()
    at_main("After visiting another tab")

    t.say("Main View and Overview by command")
    t.pan(150, 60, middle)
    t.settle()
    show_main()
    at_main("Fit to Main View")
    t.action("Overview")
    t.settle()
    t.check(view()["scale"] < .5, "Overview is not pulled back to Main View")
    t.shot(world)
    show_main()
