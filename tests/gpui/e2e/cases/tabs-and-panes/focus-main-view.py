"""Move among three tiles with the real directional shortcuts."""
SETUP = {"client": '[effects]\nprofile = "off"\n'}


def play(t):
    left = t.state()["pane"]
    right = t.split(left)
    lower = t.split(left, "split_down")
    t.click(t.find(f"pane-{right}"))
    t.settle()
    for world in ("flat-2d", "flat-3d"):
        t.set_world(world)
        main = t.settle()
        x, y, w, h = main["area"]
        centre = x + w / 2, y + h / 2
        for zoom in (.97, .80):
            for key, pane in zip("hjkl", (left, lower, left, right)):
                label = f"{world}-{round(100 * zoom)}-{key}"
                # Move beyond the gesture magnet's position band before pinching.
                t.pan(60, 0, centre)
                t.settle()
                t.move(centre)
                t.pinch(zoom)
                start = t.settle()
                t.need(abs(start["view"]["scale"] / main["view"]["scale"] - zoom) < .001,
                       f"{label} starts at {zoom:.0%}")
                t.check(start["indicators"], "The blue Main View outline is visible before the shortcut")
                t.shot(f"{label}-before")
                t.keys(f"cmd+ctrl+{key}")
                t.wait(lambda: t.state()["pane"] == pane, f"Cmd+Ctrl+{key.upper()} focuses pane {pane}")
                end = t.settle()
                t.shot(f"{label}-after")
                if zoom == .97:
                    t.need(end["framing"] == "Main" and end["navigation"] == main["navigation"]
                           and end["view"] == main["view"], f"{label} lands exactly on Main View")
                    t.check(not end["indicators"], "The blue Main View outline disappears")
                else:
                    t.check(abs(end["view"]["scale"] - start["view"]["scale"]) < .001
                            and end["indicators"], f"{label} keeps the chosen zoom and blue outline")
                    t.action("FitToMainView")
                    t.settle()
