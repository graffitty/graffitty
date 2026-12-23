from _pinch import SETUP, Pinch, centre, magenta, mark, world, zoom


def play(t):
    pane = t.state()["pane"]
    for path, name in (("flat-3d", "WorldFlat3D"), ("flat-2d", "WorldFlat2D")):
        world(t, path, name)
        grid, shell = t.state()["panes"][str(pane)]["columns"], t.pid(pane)
        t.say(f"{path}: pinch out, then in, with the pointer still")
        mark(t)
        # Away from Main View, which holds a zoom that passes it.
        t.move(300, 250)
        t.pinch(.7)
        t.settle()
        fingers = Pinch(t, centre(magenta(t)))
        start = zoom(t)
        for _ in range(18):
            fingers.step(1.025)
        t.check(zoom(t) > start * 1.5, f"Pinching out magnifies ({start:.2f} to {zoom(t):.2f})")
        t.shot(f"{path}-zoomed")
        for _ in range(18):
            fingers.step(1 / 1.025)
        t.check(abs(zoom(t) - start) < .001, f"Pinching back restores the scale ({zoom(t):.4f}, was {start:.4f})")
        fingers.steady(path)
        t.settle()
        fingers.watch()
        fingers.steady(f"{path}, after the fingers lift")
        t.check(t.state()["panes"][str(pane)]["columns"] == grid and t.pid(pane) == shell, "The terminal keeps its size and shell")
        t.action("FitToMainView")
        t.settle()
